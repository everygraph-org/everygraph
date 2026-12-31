// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Errors and refusals (`docs/ux-contract.md` § 6.1): the text on standard error, or
//! with `--json` the error document on standard output, and the exit status (§ 6.4);
//! and the failures built from what went wrong in the library crates.

use std::io::ErrorKind::{QuotaExceeded, ResourceBusy, StorageFull};
use std::io::{self, Write};
use std::path::Path;

use everygraph_core::par::ThreadsError;
use everygraph_core::{InsufficientBudget, MemoryError};
use everygraph_engine::planner::Refusal;
use everygraph_format::container::Container;
use everygraph_host::build::{Asked, unread};
use everygraph_host::disks::check_file;
use everygraph_host::message::{
    self, Call, Counted, LastLine, Message, NoRoom, PythonCall, Shortfall, Warning, Way, Written,
};
use everygraph_host::render::{Event, Surface, render};
use everygraph_host::text::Style;
use everygraph_ingest::build::BuildError;
use everygraph_ingest::text::TextError;
use everygraph_io::FileSource;
use everygraph_io::table::FileSize;
use serde_json::Value;

use crate::machine::Limits;
use crate::output;
use crate::render::WIDTH;

/// The exit statuses as the help of `ingest` and of `run` lists them (§ 6.4).
pub(crate) const EXIT_STATUSES: &str = "
Exit status
  0                     done, or a plan that fits
  1                     a file cannot be read or written, or is in the way
  2                     the command is wrong, or is not for this graph
  3                     the input is not valid: its rows, columns or weights
  4                     not enough memory or disk, or a plan that does not fit
  5                     a file is damaged, or is no graph file
  6                     no such node
  130                   stopped by Ctrl-C
  143                   stopped by SIGTERM
";

/// Exit status 1: failed for a reason not listed below (§ 6.4).
pub(crate) const FAILED: u8 = 1;
/// Exit status 2: the command line cannot be understood or honoured.
pub(crate) const USAGE: u8 = 2;
/// Exit status 3: the input is not valid.
pub(crate) const INVALID: u8 = 3;
/// Exit status 4: refused for lack of memory or disk.
pub(crate) const NO_MEMORY: u8 = 4;
/// Exit status 5: a graph file is damaged.
pub(crate) const DAMAGED: u8 = 5;
/// Exit status 6: no such node.
pub(crate) const UNKNOWN_NODE: u8 = 6;

/// An error, with its message (§ 6.1), the state it leaves things in and its exit
/// status.
#[derive(Debug)]
pub(crate) struct Failure(Box<Inner>);

#[derive(Debug)]
struct Inner {
    message: Message,
    status: u8,
    /// The last line (M-1, C-8).
    left: LastLine,
    /// A clean stop: its block is printed already, and it is not an error (§ 5.4).
    stopped: bool,
    /// The disk had no room.
    full: bool,
}

impl Failure {
    pub(crate) fn new(class: &'static str, headline: String, status: u8) -> Self {
        Self::of(Message::new(class, headline), status)
    }

    /// The failure of `message`, with exit status `status`.
    pub(crate) fn of(message: Message, status: u8) -> Self {
        Self(Box::new(Inner {
            message,
            status,
            left: LastLine::Written,
            stopped: false,
            full: false,
        }))
    }

    /// The failure of `message`, with the exit status of its class (`docs/api-sketch.md` § 5.4).
    pub(crate) fn of_class(message: Message) -> Self {
        let status = match message.class {
            "UsageError" | "Unsupported" => USAGE,
            "InvalidInput" => INVALID,
            "InsufficientBudget" | "InsufficientDisk" => NO_MEMORY,
            "CorruptFile" => DAMAGED,
            "UnknownNode" => UNKNOWN_NODE,
            _ => FAILED,
        };
        Self::of(message, status)
    }

    /// The error is about the file at `path`: the document says so, unless it names another.
    pub(crate) fn about(mut self, path: &Path) -> Self {
        let keys = &mut self.0.message.keys;
        keys.entry("path")
            .or_insert_with(|| path.display().to_string().into());
        self
    }

    /// A clean stop, whose block is printed already: nothing more is printed, and the
    /// exit status is `status` (C-7).
    pub(crate) fn stopped(status: u8) -> Self {
        let mut stop = Self::new("Stopped", String::new(), status);
        stop.0.stopped = true;
        stop
    }

    /// The last line says what was kept, instead of `Nothing was written.` (C-8).
    pub(crate) fn left(mut self, line: String) -> Self {
        self.0.left = LastLine::Kept(line);
        self
    }

    /// The failure of an output whose result `graph` keeps, by this run when `now`: the
    /// last line says so, instead of `Nothing was written.`
    pub(crate) fn kept_in(self, graph: &Path, now: bool) -> Self {
        let file = graph.file_name().unwrap_or_default().to_string_lossy();
        let then = if self.0.full {
            ": once there is room, run the same command again"
        } else {
            ""
        };
        self.left(format!("The result is kept in {file}{then}."))
            .key("changed", now)
    }

    /// The failure to print what a command did, whose output `out` is whole: the last line
    /// says so, instead of `Nothing was written.`
    pub(crate) fn written(self, out: &Path) -> Self {
        let file = out.file_name().unwrap_or_default().to_string_lossy();
        self.left(format!("{file} is written."))
            .key("changed", true)
    }

    /// The lines that say why.
    pub(crate) fn why(mut self, why: Vec<String>) -> Self {
        self.0.message.why = why;
        self
    }

    /// The ways forward: what can be typed, and what it does.
    pub(crate) fn ways(mut self, ways: Vec<(String, String)>) -> Self {
        self.0.message.ways = ways
            .into_iter()
            .map(|(command, note)| Way::new(&command, "", &note))
            .collect();
        self
    }

    /// A further key of the document (`path`, `holds`, `needs_bytes`, …).
    pub(crate) fn key(mut self, name: &str, value: impl Into<Value>) -> Self {
        self.0.message.keys.insert(name.to_owned(), value.into());
        self
    }

    /// The failure of a command whose budget only `EVERYGRAPH_MEMORY` sets (`info`,
    /// `verify`): its way forward types the variable (`Message::by_variable`).
    pub(crate) fn by_variable(mut self) -> Self {
        self.0.message = self.0.message.by_variable();
        self
    }

    /// The operation was on an existing file: the last line is `Nothing was changed.`
    pub(crate) fn on_existing_file(mut self) -> Self {
        if self.0.left == LastLine::Written {
            self.0.left = LastLine::Changed;
        }
        self
    }

    /// The exit status.
    pub(crate) fn status(&self) -> u8 {
        self.0.status
    }

    /// Prints the error, and with `json` its document, and returns the exit status.
    pub(crate) fn report(&self, json: bool) -> u8 {
        if self.0.stopped {
            return self.0.status;
        }
        self.print_text();
        if json {
            // The text has said it: a document that cannot be printed is not a second error.
            let _ = output::document(&self.document());
        }
        self.0.status
    }

    /// Prints the text form on standard error (M-1, M-2).
    pub(crate) fn print_text(&self) {
        let text = self.text(crate::render::stderr());
        let _ = io::stderr().write_all(text.as_bytes());
    }

    /// The text form, as a stream of `style` shows it.
    pub(crate) fn text(&self, style: Style) -> String {
        let document = self.document();
        let event = Event::Error {
            document: &document,
            left: &self.0.left,
        };
        render(&[event], Surface::Command, style, WIDTH)
    }

    /// The error document (M-5).
    pub(crate) fn document(&self) -> Value {
        self.0.message.document()
    }
}

/// Prints `warning` on standard error (M-8), in the place of the running line.
pub(crate) fn warning(warning: &Warning) {
    crate::progress::print(crate::render::stderr(), Event::Warning(warning));
}

/// A usage error, with the help of `command` as the way forward.
pub(crate) fn usage(what: String, command: &str) -> Failure {
    let help = if command.is_empty() {
        "everygraph --help".to_owned()
    } else {
        format!("everygraph {command} --help")
    };
    Failure::new("UsageError", what, USAGE).ways(vec![(help, String::new())])
}

/// The operating system's reason, without its error number and without the full stop that
/// Windows writes: the sentence around it has its own.
pub(crate) fn reason(e: &dyn std::fmt::Display) -> String {
    let text = e.to_string();
    let reason = text.split(" (os error").next().unwrap_or(&text);
    reason.trim_end_matches('.').to_owned()
}

/// The refusal of the file at `path`, to which another program writes, or `may` write; with the
/// `more` ways than to wait for it.
pub(crate) fn busy(path: &Path, may: &str, more: Vec<(String, String)>) -> Failure {
    let wait = "run the same command again once it has finished";
    Failure::new(
        "EverygraphError",
        format!("Another program {may} writing {}.", path.display()),
        FAILED,
    )
    .about(path)
    .ways([vec![(wait.into(), String::new())], more].concat())
    .on_existing_file()
}

/// An operating-system error on `path`; `verb` is `read` or `write`. Where another program writes the
/// file, that is what it says, whichever step found it.
pub(crate) fn io(verb: &str, path: &Path, e: &io::Error) -> Failure {
    if e.kind() == ResourceBusy {
        return busy(path, "is", Vec::new());
    }
    let way = if verb == "read" {
        message::unreadable(e)
    } else {
        "check that the directory exists, can be written and has room"
    };
    let mut failure = Failure::new(
        "IoError",
        format!("Cannot {verb} {}: {}.", path.display(), reason(e)),
        FAILED,
    )
    .key("path", path.display().to_string())
    .ways(vec![(way.into(), String::new())]);
    failure.0.full = matches!(e.kind(), StorageFull | QuotaExceeded);
    failure
}

/// An operating-system error on `path`, which `step` writes: the refusal of its disk when that is
/// full.
pub(crate) fn unwritten(step: &str, path: &Path, e: &io::Error) -> Failure {
    disk_full(step, Written::File(path), e).unwrap_or_else(|| io("write", path, e))
}

/// The refusal of a disk that filled while `step` wrote `what`, when `e` says that it did.
fn disk_full(step: &str, what: Written<'_>, e: &io::Error) -> Option<Failure> {
    let mut failure = Failure::of_class(message::disk_full(step, what, e)?);
    failure.0.full = true;
    Some(failure)
}

/// The refusal of `step` before its work, whose files have `no_room` on their disk (P-5). `asked`
/// is the same call in Python, where it has one, with the argument that names its file.
pub(crate) fn refused_room(
    step: &str,
    asked: Option<(PythonCall<'_>, &str)>,
    no_room: &NoRoom,
) -> Failure {
    let mut failure = Failure::of_class(no_room.refusal(step, asked));
    failure.0.full = true;
    failure
}

/// Checks, before the work, that the disk of the output `out` of `step` has room for it: it takes
/// from the least to the most of `bytes`. A disk that may not have says so.
pub(crate) fn room(step: &str, out: &Path, bytes: FileSize) -> Result<(), Failure> {
    let low = check_file(step, out, bytes).map_err(|e| refused_room(step, None, &e))?;
    low.iter().for_each(warning);
    Ok(())
}

/// Checks, before the work, that the output `path` of `step` can be created
/// ([`everygraph_io::can_create`]).
pub(crate) fn can_create(step: &str, path: &Path) -> Result<(), Failure> {
    everygraph_io::can_create(path).map_err(|e| unwritten(step, path, &e))
}

/// [`can_create`] of a result, and that no file is in its way without `overwrite`.
pub(crate) fn can_write(step: &str, path: &Path, overwrite: bool) -> Result<(), Failure> {
    can_create(step, path)?;
    if path.exists() && !overwrite {
        let message = message::result_exists(&path.display().to_string(), &Call::default());
        return Err(Failure::of(message, FAILED));
    }
    Ok(())
}

/// A graph file that is damaged or is not one.
pub(crate) fn corrupt(path: &Path, what: &dyn std::fmt::Display) -> Failure {
    let path = path.display().to_string();
    Failure::of(message::corrupt(&path, &what.to_string(), None), DAMAGED).on_existing_file()
}

/// An output in the way that `--overwrite` was not given for. `ours` says whether it
/// is a graph file.
pub(crate) fn output_exists(output: &Path, ours: bool) -> Failure {
    let path = output.display().to_string();
    Failure::of(
        message::output_exists(&path, ours, &Call::default()),
        FAILED,
    )
}

/// Checks, before the work, that the output `out` is not the file `input`, which the
/// command reads: no option replaces it (`docs/ux-contract.md` § 6.1).
pub(crate) fn over_input(input: &Path, out: &Path) -> Result<(), Failure> {
    match message::over_input(input, out, "") {
        Some(message) => Err(Failure::of(message, FAILED).on_existing_file()),
        None => Ok(()),
    }
}

/// Whether `path` is a graph file. Only a file is opened: to open a pipe waits for its
/// writer.
pub(crate) fn is_graph(path: &Path) -> bool {
    path.is_file() && FileSource::open(path).is_ok_and(|s| Container::open(s).is_ok())
}

/// A failure of the build that was `asked` for within `limits`. A reservation that the
/// ledger refused is a refusal at a checkpoint: the build has started (P-22). `scratch` is
/// the folder of its scratch files, and whether memory holds it (P-18); `None` before the job.
pub(crate) fn build(
    asked: &Asked,
    limits: Limits,
    scratch: Option<(&Path, bool)>,
    e: BuildError,
) -> Failure {
    if let Some(message) = message::invalid_input(&e, asked, limits.0) {
        return Failure::of_class(message);
    }
    let e = match unread(e, asked) {
        Ok((path, e)) => return io("read", &path, &e),
        Err(e) => e,
    };
    let in_memory = scratch.is_some_and(|(_, in_memory)| in_memory);
    match e {
        BuildError::Budget(refused) | BuildError::Text(TextError::Budget(refused)) => {
            overrun("ingest", limits, &refused, in_memory)
        }
        BuildError::Memory(e) => memory("ingest", limits, &e, in_memory),
        BuildError::Threads(e) => threads(&e),
        BuildError::Scratch(e) => io_of_scratch("write", scratch, &e),
        BuildError::ScratchRead(e) => io_of_scratch("read", scratch, &e),
        other => internal(&format!("The build failed: {other}.")),
    }
}

/// An operating-system error on the files of `scratch`, whose folder the document names: the
/// refusal of its disk when that is full.
fn io_of_scratch(verb: &str, scratch: Option<(&Path, bool)>, e: &io::Error) -> Failure {
    let full = scratch.and_then(|(at, _)| disk_full("ingest", Written::Scratch(at), e));
    if let Some(full) = full {
        return full;
    }
    let failure = io(verb, Path::new("the scratch files"), e);
    match scratch {
        Some((folder, _)) => failure.key("path", folder.display().to_string()),
        None => failure,
    }
}

/// An error of the engine that no other class describes.
pub(crate) fn internal(what: &str) -> Failure {
    Failure::of(message::internal(what), FAILED)
}

/// The threads of a call could not be started.
pub(crate) fn threads(e: &ThreadsError) -> Failure {
    internal(&format!("Cannot start the threads: {e}."))
}

/// Memory that the run of `operation` did not get within `limits`: from the ledger, past its
/// plan ([`overrun`]), or from the system.
pub(crate) fn memory(operation: &str, limits: Limits, e: &MemoryError, in_memory: bool) -> Failure {
    let (purpose, bytes) = match e {
        MemoryError::Budget(refused) => return overrun(operation, limits, refused, in_memory),
        MemoryError::AllocationFailed { purpose, bytes } => (purpose, *bytes),
        e => return internal(&format!("{operation} failed: {e}.")),
    };
    let asked = (operation, operation);
    let message = message::not_given(Surface::Command, asked, (purpose, bytes), limits.0);
    Failure::of(message, NO_MEMORY)
}

/// A reservation that the ledger refused during the run of `operation`, within the
/// budget of `limits` (P-22), which no plan with a bound counted; `in_memory` says that its
/// scratch is held there (P-18).
pub(crate) fn overrun(
    operation: &str,
    limits: Limits,
    refused: &InsufficientBudget,
    in_memory: bool,
) -> Failure {
    let shortfall = Shortfall {
        step: operation,
        scratch_in_memory: in_memory,
        ..shortfall(operation, limits, refused)
    };
    let message = message::overrun(Surface::Command, &shortfall, None, None, &Call::default());
    Failure::of(message, NO_MEMORY)
}

/// [`overrun`], of a run on the file `graph` whose plan `counted` that many bytes, if it has a
/// bound.
pub(crate) fn beyond_plan(
    operation: &str,
    limits: Limits,
    refused: &InsufficientBudget,
    counted: Option<Counted>,
    graph: &Path,
) -> Failure {
    let shortfall = Shortfall {
        step: operation,
        ..shortfall(operation, limits, refused)
    };
    let graph = graph.display().to_string();
    let (call, graph) = (Call::default(), Some(graph.as_str()));
    let message = message::overrun(Surface::Command, &shortfall, counted, graph, &call);
    Failure::of(message, NO_MEMORY)
}

/// What `refused` says of a step of `what` within the budget and the machine of the limits.
fn shortfall<'a>(
    what: &'a str,
    (budget, machine): Limits,
    refused: &InsufficientBudget,
) -> Shortfall<'a> {
    Shortfall {
        subject: what,
        step: refused.purpose,
        needs: refused.needed,
        available: refused.available,
        budget,
        machine,
        scratch_in_memory: false,
        when: None,
    }
}

/// The failure of an engine's refusal of a call asked as `asked` on `graph` (the input
/// of a build), with the exit status of its error. A refusal of a call on a graph file
/// says so with [`Failure::on_existing_file`].
pub(crate) fn refused(r: &Refusal, asked: PythonCall<'_>, graph: &Path) -> Failure {
    refusal(r, &message::refused_document(r, asked), graph)
}

/// [`refused`], with the error document of `r` as given.
pub(crate) fn refusal(r: &Refusal, document: &Value, graph: &Path) -> Failure {
    let path = graph.display().to_string();
    let refused = message::Refused {
        document,
        operation: r.operation,
        graph: &path,
    };
    let failure = Failure::of_class(message::refused(Surface::Command, &refused));
    match r.error {
        // Of what the graph has or lacks; the others are of the budget and the options.
        "InvalidInput" | "Unsupported" => failure.about(graph),
        _ => failure,
    }
}

#[cfg(test)]
mod tests {
    use everygraph_core::{InsufficientBudget, MemoryError};
    use everygraph_fixtures::schema;
    use everygraph_ingest::build::BuildError;
    use everygraph_ingest::text::TextError;

    use super::Style;

    /// Of a file that another program writes, each step says so, and how to go on: also the check
    /// before the work, which finds it on Windows alone.
    #[test]
    fn a_file_that_another_program_writes_is_waited_for() {
        let e = std::io::Error::new(
            std::io::ErrorKind::ResourceBusy,
            "another program writes it",
        );
        let text = super::unwritten("map", "g.egmap".as_ref(), &e).text(Style::PLAIN);
        let said = "Another program is writing g.egmap.\n\n  Ways forward:\n    \
                    run the same command again once it has finished\n";
        assert!(text.contains(said), "{text}");
    }

    /// Memory refused to an ingest is a refusal for memory (P-13: exit 4, with a budget
    /// that holds the step), not invalid input. To its build, in every error that carries it,
    /// it is the refusal at a checkpoint of P-22: the document with `when`, the operation and
    /// what the build held and asked for, and its words.
    #[test]
    fn memory_refused_to_an_ingest_has_the_document_of_a_refusal() {
        let refused = InsufficientBudget::new("layout sample", 3_000_000, 1_000_000);
        let limits = (20_000_000, Some(1 << 36));
        let input = &super::Asked {
            path: "edges.csv.zst".into(),
            ..super::Asked::default()
        };
        let checked = |failure: super::Failure| {
            let doc = failure.document();
            assert_eq!(schema::errors("error:1", &doc), [""; 0], "{doc}");
            assert_eq!(failure.status(), super::NO_MEMORY, "{doc}");
            assert!(doc["smallest_budget_bytes"].is_null(), "{doc}");
            assert!(
                doc["ways_forward"][0]["needs_bytes"].as_u64() > Some(20_000_000),
                "{doc}"
            );
            doc
        };
        for e in [
            BuildError::Budget(refused),
            BuildError::Text(TextError::Budget(refused)),
            BuildError::Memory(MemoryError::Budget(refused)),
        ] {
            let failure = super::build(input, limits, None, e);
            let text = failure.text(Style::PLAIN);
            let doc = checked(failure);
            assert_eq!(doc["when"], "checkpoint", "{doc}");
            assert_eq!(doc["step"], "ingest", "{doc}");
            assert_eq!(doc["needs_bytes"], 22_000_000, "{doc}");
            assert!(text.contains("Not enough memory to go on."), "{text}");
            let why = "ingest needs at least 22.0 MB. The budget is 20.0 MB.";
            assert!(text.contains(why), "{text}");
            assert!(text.trim_end().ends_with("Nothing was written."), "{text}");
        }
    }
}
