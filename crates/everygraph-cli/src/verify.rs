// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `everygraph verify FILE [--quick | --deep] [--json]` (`docs/api-sketch.md` § 5.1). Only
//! a file whose every byte was read, that lost no commit and that nobody writes to, is said to
//! be intact.
//!
//! The report is the command's result, intact or not, so it goes to standard output;
//! a file that is damaged or that lost its newest commit exits with status 5. A file that
//! cannot be read at all is an `IoError` on standard error, status 1.

use std::fmt::Write as _;
use std::io;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};

use everygraph_community::hierarchy;
use everygraph_core::{FileBytes, InsufficientBudget, Memory, MemoryError, ReadError, par};
use everygraph_engine::planner::Fixed;
use everygraph_format::container::{Container, ContainerError};
use everygraph_format::verify::{Depth, Problem, Report, verify};
use everygraph_host::MapError;
use everygraph_host::message;
use everygraph_host::text::command;
use everygraph_ingest::graph::Opening;
use everygraph_ingest::ids::{Dictionary, DictionaryError, SETS};
use everygraph_io::MmapSource;
use everygraph_map::layout;
use serde_json::{Value, json};

use crate::failure::{self, Failure};
use crate::graph::{self, Newest, has_lost};
use crate::machine::Machine;
use crate::output;
use crate::render::{Style, WIDTH, count, counted, printable, size, wrap};

const HELP: &str = "\
Check that a graph file (.eg) is intact.

Usage
  everygraph verify FILE [--quick | --deep] [--json]

Every byte is read, and compared with what was written.

Options
  --quick               read the header and the table of contents only, as each
                        command does when it opens a file
  --deep                also check that the parts agree with each other: every
                        list, and every number that was counted
  --json                print the report as JSON, with nothing around it
  -h, --help            this text
  --                    what follows is the file, even if it starts with -

Exit status: 0 no damage was found; 5 the file is damaged, lost its newest
commit, or is of another version; 1 the file cannot be read; 2 a usage error;
4 not enough memory.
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
    // What the other commands say of a file that they cannot open.
    let (map, unopened) = match everygraph_host::map(path) {
        Err(MapError::Io(e)) => {
            return (failure::io("read", path, &e).on_existing_file()).report(options.json);
        }
        Err(MapError::Container(e)) => (None, message::not_opened(&shown, &e)),
        Ok((_, map)) => (Some(map), None),
    };
    let file = map.as_ref().and_then(|map| Container::open(map).ok());
    // The budget of the process, on one thread: `EVERYGRAPH_MEMORY`, else the default (P-11);
    // one above the machine is a usage error (P-16), as for the other commands.
    let given = crate::args::environment();
    let asked = given.and_then(|given| Machine::probe().budget(given.as_ref()));
    let budgeted = asked.and_then(|asked| {
        let ledger = asked.admit(&needs(path, file.as_ref(), depth), path)?;
        Ok((asked.limits(), Memory::from(ledger)))
    });
    let (limits, memory) = match budgeted {
        Ok(budgeted) => budgeted,
        Err(failure) => return failure.by_variable().report(options.json),
    };
    // The checks run on the one thread the budget counts, not on the global pool, whose
    // threads would each take a buffer the budget does not hold.
    let checked = par::with_threads(NonZeroUsize::MIN, || check(path, depth, &memory));
    let report = match checked {
        Err(e) => return failure::threads(&e).report(options.json),
        Ok(Ok(report)) => match settled(path, report) {
            Ok(report) => report,
            Err(failure) => return failure.report(options.json),
        },
        Ok(Err(Stop::Io(e))) => {
            return (failure::io("read", path, &e).on_existing_file()).report(options.json);
        }
        Ok(Err(Stop::Memory(e))) => {
            return failure::overrun("verify", limits, &e, None, false)
                .on_existing_file()
                .report(options.json);
        }
    };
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
    if report.intact() == Some(false) {
        failure::DAMAGED
    } else {
        0
    }
}

/// What the check of the file at `path` takes at `depth`: the deep one, what checks the blocks
/// of `file`, its graph, and the check of its identifiers. The other checks take what the budget
/// leaves them, and the report names the ones that it does not hold.
fn needs(path: &Path, file: Option<&Container<&MmapSource>>, depth: Depth) -> Fixed {
    let checked = file
        .filter(|_| depth == Depth::Deep)
        .map(|file| Opening::default().checks(file).checked_identifiers(file));
    Fixed {
        operation: "verify",
        holds: checked.map_or(Vec::new(), |checked| checked.most().to_vec()),
        files: FileBytes::mapped(path.metadata().map_or(0, |file| file.len())),
        opens: false,
    }
}

fn check(path: &Path, depth: Depth, memory: &Memory) -> Result<Report, Stop> {
    let io = |e: ReadError| Stop::Io(io::Error::other(e));
    let source = MmapSource::open(path).map_err(Stop::Io)?;
    let mut report = verify(&source, depth, memory).map_err(io)?;
    if depth == Depth::Deep {
        let file = match Container::open(&source).and_then(|file| file.within(memory)) {
            Ok(file) => file,
            Err(ContainerError::Memory(MemoryError::Budget(e))) => return Err(Stop::Memory(e)),
            // The report says so.
            Err(_) => return Ok(report),
        };
        check_dictionary(&file, memory, &mut report)?;
        hierarchy::check(&file, memory, &mut report).map_err(io)?;
        layout::check(&file, memory, &mut report).map_err(io)?;
    }
    Ok(report)
}

/// `report`, which says that the file at `path` lost its newest commit only where no commit was
/// being written.
fn settled(path: &Path, mut report: Report) -> Result<Report, Failure> {
    if report.notes.is_empty() {
        return Ok(report);
    }
    let newest = graph::newest(path, None)?;
    if matches!(newest, Newest::Lost(_)) {
        return Ok(report);
    }
    report.notes.clear();
    report.lost_generation = None;
    if newest == Newest::Unsettled {
        report.being_written = true;
        report.unchecked.push(graph::UNSETTLED.to_owned());
    }
    Ok(report)
}

/// The identifier dictionary, when the file has one whose sections are undamaged: ids
/// and keys a bijection, one key per node of every adjacency.
fn check_dictionary(
    file: &Container<&MmapSource>,
    memory: &Memory,
    report: &mut Report,
) -> Result<(), Stop> {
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
    let first = if file.find(SETS).is_ok_and(|sets| sets.is_some()) {
        SETS
    } else {
        "ids.header"
    };
    let damaged = |report: &mut Report, e: DictionaryError| match e {
        DictionaryError::Budget(e) => Err(Stop::Memory(e)),
        DictionaryError::Read(e @ ReadError::Backend(_)) => Err(Stop::Io(io::Error::other(e))),
        e => {
            report.problem(Some(first), e.to_string());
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
        report.problem(Some(first), what);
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

/// The text form of a check without a problem: a headline, then labels and values. A file that
/// lost its newest commit has nothing wrong in what it reads as, and is not intact.
fn right(path: &str, depth: Depth, report: &Report, style: Style) -> String {
    let label = |name: &str| style.dim(&format!("{name:<10}"));
    let (n, read) = (report.sections as u64, report.sections_read as u64);
    let path_shown = printable(path);
    let (whole, lost) = (report.bytes_unread == 0, !report.notes.is_empty());
    let mut facts = Vec::new();
    if whole {
        let every = format!("every byte of its {}", counted(n, "section", "sections"));
        let agree = match depth {
            Depth::Deep => ", and that they agree",
            _ => "; --deep also checks that they agree",
        };
        facts.push(("checked", every + agree));
        facts.push(("read", size(report.bytes_read)));
        if report.reclaimable_bytes > 0 {
            let left = format!("{} that no section holds", size(report.reclaimable_bytes));
            // To make the file smaller would remove what is left of a lost commit.
            let what = if lost {
                ", where the lost commit may be".to_owned()
            } else if report.being_written {
                String::new()
            } else {
                let compact = command("compact", path, &[]);
                format!(", and nothing reads; {compact} reclaims them")
            };
            facts.push(("not read", left + &what));
        }
    } else {
        let rest = format!(
            "{} in {} of its {}; {} reads them",
            size(report.bytes_unread),
            count(n - read),
            counted(n, "section", "sections"),
            command("verify", path, &[])
        );
        facts.push(("not read", rest));
    }
    let generation = report.generation.map(count).unwrap_or_default();
    let (mark, headline) = if lost {
        let lost = has_lost(report.lost_generation);
        let left = match whole {
            true => format!("generation {generation} is whole"),
            false => format!("it reads as generation {generation}"),
        };
        ("error: ", format!("{path_shown} {lost}: {left}."))
    } else if report.being_written && whole {
        let left = format!("Generation {generation} of {path_shown} is whole.");
        ("ok ", left)
    } else if whole {
        ("ok ", format!("{path_shown} is intact."))
    } else {
        let right = "are right. Its data was not read.";
        (
            "ok ",
            format!("The header and the table of contents of {path_shown} {right}"),
        )
    };
    facts.push(("commit", format!("generation {generation}")));
    facts.extend(report.unchecked.iter().map(|w| ("unchecked", printable(w))));
    facts.extend(report.notes.iter().map(|n| ("lost", line(n))));
    // With the room of the longer form of the mark (W-3).
    let headline = wrap(mark, 2, &headline, WIDTH)[mark.len()..].to_owned();
    let shown = if lost { style.error() } else { style.ok() };
    let mut t = format!("{shown} {}\n\n", style.bold(&headline));
    for (name, what) in facts {
        let line = wrap(&format!("  {}", label(name)), 12, &what, WIDTH);
        let _ = writeln!(t, "{line}");
    }
    if lost {
        t.push_str(
            "\n  Ways forward:\n    restore a copy of the file, to get the lost commit back\n",
        );
        t.push_str("\nNothing was changed.\n");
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use everygraph_core::Budget;
    use everygraph_format::container::CHECKS;

    use super::*;
    use crate::table::tests::{Scratch, cycle};

    /// The values of the blocks of the file are the first that the deep check holds beyond the
    /// report: a budget of no byte refuses them by their name, before any section is read.
    #[test]
    fn the_deep_check_holds_the_values_of_the_blocks_in_its_budget() {
        let dir = Scratch::new("verify");
        let path = cycle(&dir, "g", (3, false), |i| i.to_string());
        let nothing = Memory::new(Arc::new(Budget::new(0)));
        match check(&path, Depth::Deep, &nothing) {
            Err(Stop::Memory(refused)) => assert_eq!(refused.purpose, CHECKS),
            Err(Stop::Io(e)) => panic!("{e}"),
            Ok(report) => panic!("{report:?}"),
        }
    }
}
