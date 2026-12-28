// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `everygraph verify FILE [--quick | --deep] [--strict] [--json]` (`docs/api-sketch.md`
//! § 5.1). Only a file whose every byte was read is said to be intact.
//!
//! The report is the command's result, intact or not, so it goes to standard output;
//! a damaged file exits with status 5. A file that cannot be read at all is an
//! `IoError` on standard error, status 1. A newest commit that cannot be read is a
//! warning on standard error, status 0, or 5 with `--strict` (`docs/api-sketch.md`
//! § 5.3).

use std::fmt::Write as _;
use std::io;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};

use everygraph_community::hierarchy;
use everygraph_core::{InsufficientBudget, Memory, ReadError, par};
use everygraph_format::container::Container;
use everygraph_format::verify::{Depth, Problem, Report, verify};
use everygraph_host::MapError;
use everygraph_host::message::{self, Warning, Way};
use everygraph_host::text::command;
use everygraph_ingest::ids::{Dictionary, DictionaryError};
use everygraph_io::MmapSource;
use everygraph_map::layout;
use serde_json::{Value, json};

use crate::args::Common;
use crate::failure::{self, Failure};
use crate::machine::Machine;
use crate::output;
use crate::render::{Style, WIDTH, count, counted, printable, size, wrap};

const HELP: &str = "\
Check that a graph file (.eg) is intact.

Usage
  everygraph verify FILE [--quick | --deep] [--strict] [--json]

Every byte is read, and compared with what was written.

Options
  --quick               read the header and the table of contents only, as each
                        command does when it opens a file
  --deep                also check that the parts agree with each other: every
                        list, and every number that was counted
  --strict              exit with status 5 also when the newest commit cannot
                        be read and the file reads as the one before
  --json                print the report as JSON, with nothing around it
  -h, --help            this text
  --                    what follows is the file, even if it starts with -

Exit status: 0 no damage was found, 5 damaged or of another version, 1 the file
cannot be read, 2 a usage error, 4 not enough memory.
";

/// What the command was asked.
#[derive(Debug, clap::Args)]
#[command(override_help = HELP)]
pub(crate) struct Args {
    #[arg(value_name = "FILE")]
    file: PathBuf,
    #[arg(long)]
    quick: bool,
    #[arg(long)]
    deep: bool,
    #[arg(long)]
    strict: bool,
    #[arg(long)]
    json: bool,
}

/// Why the check could not be finished.
enum Stop {
    Io(io::Error),
    Memory(InsufficientBudget),
}

/// Runs the command; returns the exit status.
pub(crate) fn main(args: &Args) -> u8 {
    run(&args.file, args)
}

fn run(path: &Path, options: &Args) -> u8 {
    let depth = match (options.quick, options.deep) {
        (true, true) => {
            let what = "Use --quick or --deep, not both.".to_owned();
            return (failure::usage(what, "verify").on_existing_file()).report(options.json);
        }
        (true, false) => Depth::Quick,
        (false, false) => Depth::Bytes,
        (false, true) => Depth::Deep,
    };
    let shown = path.display().to_string();
    // The structural check and the dictionary share the budget of the process, on one
    // thread: `EVERYGRAPH_MEMORY`, else the default (P-11); one above the machine is a
    // usage error (P-16), as for the other commands.
    let common = Common {
        threads: Some(NonZeroUsize::MIN),
        json: options.json,
        ..Common::default()
    };
    let machine = Machine::probe();
    let (free, memory) = match crate::args::environment().and_then(|memory| {
        let common = Common { memory, ..common };
        machine.accountant(&common, NonZeroUsize::MIN, path)
    }) {
        Ok(budgeted) => budgeted,
        Err(failure) => return failure.by_variable().report(options.json),
    };
    // The checks run on the one thread the budget counts, not on the global pool, whose
    // threads would each take a buffer the budget does not hold.
    // What the other commands say of a file that they cannot open.
    let unopened = match everygraph_host::map(path) {
        Err(MapError::Io(e)) => {
            return (failure::io("read", path, &e).on_existing_file()).report(options.json);
        }
        Err(MapError::Container(e)) => message::not_opened(&shown, &e),
        Ok(_) => None,
    };
    let checked = par::with_threads(NonZeroUsize::MIN, || check(path, depth, &memory));
    let report = match checked {
        Err(e) => return failure::threads(&e).report(options.json),
        Ok(Ok(report)) => report,
        Ok(Err(Stop::Io(e))) => {
            return (failure::io("read", path, &e).on_existing_file()).report(options.json);
        }
        Ok(Err(Stop::Memory(e))) => {
            return failure::memory("The check", (free, machine.total()), &e)
                .by_variable()
                .on_existing_file()
                .report(options.json);
        }
    };
    if let (Some(lost), Some(generation)) = (report.lost_generation, report.generation) {
        failure::warning(&Warning {
            message: format!("The newest commit, generation {lost}, could not be read."),
            why: format!(
                "The file reads as generation {generation}, which is whole. Generation {lost} \
                 is damaged, or its commit was cut short."
            ),
            ways: vec![Way::phrase("restore a copy of the file to get it back", "")],
            continuing: "Nothing was changed.".to_owned(),
            ..Warning::default()
        });
    }
    let printed = if options.json {
        output::document(&document(&shown, depth, &report))
    } else {
        let style = crate::render::stdout();
        output::print(&match unopened {
            Some(message) => {
                (Failure::of(message, failure::DAMAGED).on_existing_file()).text(style)
            }
            None => text(&shown, depth, &report, style),
        })
    };
    if let Err(failure) = printed {
        return failure.on_existing_file().report(options.json);
    }
    let lost = options.strict && report.lost_generation.is_some();
    if report.problems.is_empty() && !lost {
        0
    } else {
        failure::DAMAGED
    }
}

fn check(path: &Path, depth: Depth, memory: &Memory) -> Result<Report, Stop> {
    let io = |e: ReadError| Stop::Io(io::Error::other(e));
    let source = MmapSource::open(path).map_err(Stop::Io)?;
    let mut report = verify(&source, depth, memory).map_err(io)?;
    if depth == Depth::Deep {
        check_dictionary(&source, memory, &mut report)?;
        if let Ok(file) = Container::open(&source) {
            hierarchy::check(&file, memory, &mut report).map_err(io)?;
            layout::check(&file, memory, &mut report).map_err(io)?;
        }
    }
    Ok(report)
}

/// The identifier dictionary, when the file has one whose sections are undamaged: ids
/// and keys a bijection, one key per node of every adjacency.
fn check_dictionary(source: &MmapSource, memory: &Memory, report: &mut Report) -> Result<(), Stop> {
    let Ok(file) = Container::open(source) else {
        return Ok(());
    };
    if file.get("ids.header").is_none() {
        return Ok(());
    }
    if report
        .problems
        .iter()
        .any(|p| p.section.as_deref().is_none_or(|s| s.starts_with("ids.")))
    {
        report
            .unchecked
            .push("ids: the dictionary (a part it depends on is damaged)".to_owned());
        return Ok(());
    }
    let damaged = |report: &mut Report, e: DictionaryError| match e {
        DictionaryError::Budget(e) => Err(Stop::Memory(e)),
        DictionaryError::Read(e @ ReadError::Backend(_)) => Err(Stop::Io(io::Error::other(e))),
        e => {
            report.problem(Some("ids.header"), e.to_string());
            Ok(())
        }
    };
    let dictionary = match Dictionary::open(memory.accountant(), |name| file.find(name)) {
        Ok(d) => d,
        Err(e) => return damaged(report, e),
    };
    if let Err(e) = dictionary.verify() {
        return damaged(report, e);
    }
    let keys = dictionary.len();
    let mismatched: Vec<String> = report
        .adjacencies
        .iter()
        .filter(|a| a.nodes != keys)
        .map(|a| {
            format!(
                "the dictionary has {keys} keys, but {} has {} nodes",
                a.name, a.nodes
            )
        })
        .collect();
    for what in mismatched {
        report.problem(Some("ids.header"), what);
    }
    Ok(())
}

/// One problem or note as a line: the section, then what is wrong.
fn line(p: &Problem) -> String {
    printable(&match &p.section {
        Some(section) => format!("{section}: {}", p.what),
        None => p.what.clone(),
    })
}

/// The text form of a check without a problem: a headline, then labels and values.
fn right(path: &str, depth: Depth, report: &Report, style: Style) -> String {
    let label = |name: &str| style.dim(&format!("{name:<10}"));
    let (n, read) = (report.sections as u64, report.sections_read as u64);
    let path_shown = printable(path);
    let mut facts = Vec::new();
    let headline = if report.is_intact() {
        let every = format!("every byte of its {}", counted(n, "section", "sections"));
        let agree = match depth {
            Depth::Deep => ", and that they agree",
            _ => "; --deep also checks that they agree",
        };
        facts.push(("checked", every + agree));
        facts.push(("read", size(report.bytes_read)));
        if report.reclaimable_bytes > 0 {
            let left = format!(
                "{} that no section holds, and nothing reads; {} reclaims them",
                size(report.reclaimable_bytes),
                command("compact", path, &[])
            );
            facts.push(("not read", left));
        }
        format!("{path_shown} is intact.")
    } else {
        let rest = format!(
            "{} in {} of its {}; {} reads them",
            size(report.bytes_unread),
            count(n - read),
            counted(n, "section", "sections"),
            command("verify", path, &[])
        );
        facts.push(("not read", rest));
        let right = format!(
            "The header and the table of contents of {path_shown} are right. Its data was not read."
        );
        wrap("", 2, &right, WIDTH - 2)
    };
    if let Some(generation) = report.generation {
        facts.push(("commit", format!("generation {}", count(generation))));
    }
    facts.extend(report.unchecked.iter().map(|w| ("unchecked", printable(w))));
    facts.extend(report.notes.iter().map(|note| ("note", line(note))));
    let mut t = format!("{} {}\n\n", style.ok(), style.bold(&headline));
    for (name, what) in facts {
        let line = wrap(&format!("  {}", label(name)), 12, &what, WIDTH);
        let _ = writeln!(t, "{line}");
    }
    t
}

/// The text form: a headline, then what was checked, or the problems.
fn text(path: &str, depth: Depth, report: &Report, style: Style) -> String {
    if report.problems.is_empty() {
        return right(path, depth, report, style);
    }
    let path = printable(path);
    let mut t = String::new();
    if report.generation.is_none() {
        // Not a container at all: there is nothing to restore or rebuild.
        let headline = format!("{path} is not an Everygraph graph file.");
        let _ = write!(t, "{} {}\n\n", style.error(), style.bold(&headline));
        for p in &report.problems {
            let _ = writeln!(t, "{}", wrap("  ", 4, &line(p), WIDTH));
        }
        t.push_str("\nNothing was changed.\n");
        return t;
    }
    let n = report.problems.len();
    let headline = format!(
        "{path} is damaged: {} problem{}.",
        count(n as u64),
        if n == 1 { "" } else { "s" }
    );
    let _ = write!(t, "{} {}\n\n", style.error(), style.bold(&headline));
    for p in &report.problems {
        let _ = writeln!(t, "{}", wrap("  ", 4, &line(p), WIDTH));
    }
    for note in &report.notes {
        let _ = writeln!(t, "{}", wrap("  note: ", 4, &line(note), WIDTH));
    }
    let _ = write!(
        t,
        "\n  Ways forward:\n    restore a copy of the file, or build it again from its input\n\n\
         Nothing was changed.\n"
    );
    t
}

/// The verify document (`docs/api-sketch.md` § 5.3, `urn:everygraph:schema:verify:1`).
fn document(path: &str, depth: Depth, report: &Report) -> Value {
    let list = |problems: &[Problem]| -> Vec<Value> {
        problems
            .iter()
            .map(|p| json!({"section": p.section, "problem": p.what}))
            .collect()
    };
    json!({
        "schema": 1,
        "verify": path,
        "depth": match depth {
            Depth::Quick => "quick",
            Depth::Bytes => "bytes",
            Depth::Deep => "deep",
        },
        "intact": report.intact(),
        "generation": report.generation,
        "lost_generation": report.lost_generation,
        "sections": report.sections,
        "sections_read": report.sections_read,
        "bytes_read": report.bytes_read,
        "bytes_unread": report.bytes_unread,
        "reclaimable_bytes": report.reclaimable_bytes,
        "problems": list(&report.problems),
        "notes": list(&report.notes),
        "unchecked": report.unchecked,
    })
}
