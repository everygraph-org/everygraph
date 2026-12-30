// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `everygraph compact FILE [--drop-results] [--drop-lost] [--out NEW]` (`docs/api-sketch.md` § 5.1; ADR
//! 0027): a copy of the graph file that holds only what its newest commit uses, or of that
//! the graph alone.
//!
//! In place, the copy is written as `FILE.partial` and renamed over `FILE` once
//! durable; a `FileSink` on `FILE` is held from before the copy starts until the
//! rename is durable, so no other writer commits to the file that is being replaced,
//! and a stop at any moment leaves `FILE` as it was (C-1). With `--out NEW`, `FILE` is
//! not changed. A file that lost its newest commit is refused before anything is written, since
//! no copy holds what is left of that commit; `--drop-lost` goes on.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Instant;

use everygraph_core::{ByteSink, ByteSource, ReadError, WriteError};
use everygraph_format::container::{ContainerError, Entry, RESULTS, compact};
use everygraph_format::verify::Lost;
use everygraph_host::message::Known;
use everygraph_host::render::MadeReport;
use everygraph_io::FileSink;
use serde_json::json;

use crate::args::{Common, Progress};
use crate::failure::{self, Failure};
use crate::graph::{self, Newest};
use crate::output;
use crate::progress::{self, Lines, Phase};
use crate::render::{counted, printable, size};
use everygraph_host::table::Partial;
use everygraph_ingest::native;

const HELP: &str = "\
Write a copy of a graph file that holds only what its newest commit uses, and so
reclaim the bytes of replaced results.

Usage
  everygraph compact FILE [--drop-results] [--drop-lost] [--out NEW] [OPTIONS]

Options
  --drop-results        leave out every kept result: a copy of the graph alone, to
                        give away
  --drop-lost           of a file that lost its newest commit, copy the one that
                        is left, without what remains of the lost one
  --out NEW             write the copy to NEW and leave FILE as it is; without it,
                        the copy replaces FILE once it is complete
  --overwrite           replace NEW if it is in the way
  --json                print the file document, with nothing around it
  --progress plain      progress as one line per finished phase, never redrawn
  -h, --help            this text

Short form: -o for --out.
";

/// What the command was asked.
#[derive(Debug, clap::Args)]
#[command(override_help = HELP)]
pub(crate) struct Args {
    #[arg(value_name = "FILE")]
    file: PathBuf,
    #[arg(long)]
    drop_results: bool,
    #[arg(long)]
    drop_lost: bool,
    #[arg(long, short = 'o', value_name = "NEW")]
    out: Option<PathBuf>,
    #[arg(long)]
    overwrite: bool,
    #[arg(long)]
    json: bool,
    #[arg(long, value_enum, default_value_t)]
    progress: Progress,
}

/// Runs the command; returns the exit status.
pub(crate) fn main(args: &Args) -> u8 {
    let common = Common {
        out: args.out.clone(),
        overwrite: args.overwrite,
        json: args.json,
        progress: args.progress,
        ..Common::default()
    };
    run(&args.file, args, &common).unwrap_or_else(|failure| failure.report(args.json))
}

/// The copy as it is written, which tells `lines` its bytes.
struct Copied<'a> {
    sink: FileSink,
    lines: &'a Lines,
}

impl ByteSource for Copied<'_> {
    fn len(&self) -> u64 {
        self.sink.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        self.sink.read_at(offset, buf)
    }
}

impl ByteSink for Copied<'_> {
    fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<(), WriteError> {
        self.sink.write_at(offset, data)?;
        self.lines.advance(data.len() as u64);
        Ok(())
    }

    fn set_len(&mut self, len: u64) -> Result<(), WriteError> {
        self.sink.set_len(len)
    }

    fn sync(&mut self) -> Result<(), WriteError> {
        self.sink.sync()
    }
}

/// The refusal of the file at `path`, which lost its newest commit: a copy would hold nothing of
/// what is left of it, and in its place would remove it.
fn refused(path: &Path, lost: &Lost) -> Failure {
    let shown = path.display().to_string();
    let headline = format!(
        "{} {}: the copy would hold nothing of it.",
        printable(&shown),
        graph::has_lost(lost.generation)
    );
    let ways = [
        ("restore a copy", "of the file, to get the lost commit back"),
        ("--drop-lost", "copy what the file reads as, without it"),
    ];
    Failure::new("CorruptFile", headline, failure::DAMAGED)
        .about(path)
        .why(
            lost.notes
                .iter()
                .map(|note| format!("What says so: {note}."))
                .collect(),
        )
        .ways(ways.map(|(way, note)| (way.into(), note.into())).into())
        .on_existing_file()
}

/// The refusal of the file at `path`, to which another program writes, or `may` write; with the
/// `more` ways than to wait for it.
fn written(path: &Path, may: &str, more: Vec<(String, String)>) -> Failure {
    let wait = "run the same command again once it has finished";
    Failure::new(
        "EverygraphError",
        format!("Another program {may} writing {}.", path.display()),
        failure::FAILED,
    )
    .about(path)
    .ways([vec![(wait.into(), String::new())], more].concat())
    .on_existing_file()
}

fn run(path: &Path, args: &Args, common: &Common) -> Result<u8, Failure> {
    let drop_results = args.drop_results;
    let started = Instant::now();
    // `--out FILE` is in place.
    let out = common.out.as_ref().filter(|out| {
        let real = |p: &Path| std::fs::canonicalize(p).ok();
        real(out).is_none() || real(out) != real(path)
    });
    if let Some(out) = out {
        failure::over_input(path, out)?;
        failure::can_create("compact", out)?;
        if out.exists() && !common.overwrite {
            return Err(failure::output_exists(out, failure::is_graph(out)));
        }
    }
    everygraph_host::no_file(path).map_err(|e| failure::io("read", path, &e).on_existing_file())?;
    let busy = |e: io::Error| {
        if e.kind() == io::ErrorKind::ResourceBusy {
            written(path, "is", Vec::new())
        } else {
            failure::unwritten("compact", path, &e).on_existing_file()
        }
    };
    // Held until the copy has replaced the file: no other writer commits meanwhile.
    let held = match out {
        None => Some(FileSink::open(path).map_err(busy)?),
        Some(_) => None,
    };
    let (_, file) = graph::map(path)?;
    let newest = match args.drop_lost {
        true => Newest::Whole,
        false => graph::newest(path, held.as_ref())?,
    };
    match &newest {
        Newest::Lost(lost) => return Err(refused(path, lost)),
        // In place, the copy would remove what the other program writes.
        Newest::Unsettled if held.is_some() => {
            let left = "copy what the file reads as now, if no program writes it";
            let more = vec![("--drop-lost".into(), left.into())];
            return Err(written(path, "may be", more));
        }
        Newest::Unsettled | Newest::Whole => {}
    }
    let destination = out.cloned().unwrap_or_else(|| path.to_path_buf());
    let keep = |e: &Entry| !(drop_results && e.name.starts_with(RESULTS));
    let kept = || file.entries().iter().filter(|e| keep(e));
    let (copied, sections) = (kept().map(|e| e.len).sum(), kept().count() as u64);
    if let Some(refused) = failure::no_room("compact", &destination, copied, Known::AtLeast) {
        return Err(match out {
            Some(_) => refused,
            None => refused.on_existing_file(),
        });
    }
    let partial = everygraph_io::partial(&destination);
    let sink =
        FileSink::create(&partial).map_err(|e| failure::unwritten("compact", &partial, &e))?;
    let mut guard = Partial(Some(partial.clone()));
    let results = if drop_results {
        let results = file
            .results()
            .map_err(|e| graph::container_error(path, &e))?;
        results.len() as u64
    } else {
        0
    };
    let lines = Lines::of_bytes(common, copied);
    lines.start(Phase::told("copying", "bytes", Some(copied)));
    let sink = Copied {
        sink,
        lines: &lines,
    };
    let sink = compact(&file, sink, keep).map_err(|e| match e {
        ContainerError::Write(e) => failure::unwritten("compact", &partial, &io::Error::other(e)),
        e => graph::container_error(path, &e),
    })?;
    let bytes = sink.len();
    drop(sink);
    let before = file.source().len();
    drop(file);
    everygraph_io::persist(&partial, &destination)
        .map_err(|e| failure::unwritten("compact", &destination, &e))?;
    guard.0 = None;
    drop(held);
    let reclaimed = before.saturating_sub(bytes);
    lines.done("copying", &counted(sections, "section", "sections"));

    let seconds = started.elapsed().as_secs_f64();
    let mut facts = vec![
        size(bytes),
        if drop_results {
            let left_out = counted(results, "result", "results");
            format!("the graph alone: {left_out} left out")
        } else {
            format!("{} reclaimed", size(reclaimed))
        },
    ];
    if newest == Newest::Unsettled {
        facts.push("without what another program may be writing".to_owned());
    }
    let made = MadeReport {
        facts,
        seconds,
        ..MadeReport::default()
    };
    progress::made(&destination, made);
    if common.json {
        let job = native::job_id(&[
            "compact",
            &native::canonical(path).display().to_string(),
            &native::canonical(&destination).display().to_string(),
        ]);
        let doc = json!({
            "schema": 1,
            "job": job,
            "operation": "compact",
            "made": {"path": destination.display().to_string(), "kind": "graph", "bytes": bytes},
            "counts": {"sections": sections, "reclaimed_bytes": reclaimed},
            "dropped": if drop_results { json!({"results": results}) } else { json!({}) },
            "kept": [],
            "elapsed_seconds": seconds,
        });
        output::document(&doc).map_err(|failure| failure.written(&destination))?;
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use everygraph_format::container::compact;

    use super::*;
    use crate::progress::tests::{PIPED, done};
    use crate::render::to_f64;
    use crate::table::tests::{Scratch, cycle};

    /// The bytes of a copy reach its line as they are written: all of them at its end.
    #[test]
    fn a_copy_counts_the_bytes_that_it_writes() {
        let dir = Scratch::new("compact-bytes");
        let path = cycle(&dir, "g", (1_000, true), |i| i.to_string());
        let (_, file) = graph::map(&path).unwrap();
        let sections: u64 = file.entries().iter().map(|e| e.len).sum();
        let lines = Lines::new(PIPED, false);
        lines.start(Phase::told("copying", "bytes", Some(sections)));
        let mut sink = Copied {
            sink: FileSink::create(dir.join("copy.eg")).unwrap(),
            lines: &lines,
        };
        sink.write_at(0, &[0; 8]).unwrap();
        assert_eq!(done(&lines), Some(8.0));
        let copy = compact(&file, sink, |_| true).unwrap();
        // The sections, and what says where they are; the space between them is not
        // written.
        let written = done(&lines).unwrap() - 8.0;
        assert!(
            (to_f64(sections)..=to_f64(copy.len())).contains(&written),
            "{written} of {sections}"
        );
    }
}
