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

use everygraph_core::{ByteSink, ByteSource, ReadError, Sure, WriteError};
use everygraph_format::container::{Container, ContainerError, Entry, RESULTS, compact};
use everygraph_format::verify::Lost;
use everygraph_host::render::MadeReport;
use everygraph_io::{FileSink, MmapSource};
use serde_json::{Value, json};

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
    let started = Instant::now();
    let out = elsewhere(path, common)?;
    everygraph_host::no_file(path).map_err(|e| failure::io("read", path, &e).on_existing_file())?;
    // Held until the copy has replaced the file: no other writer commits meanwhile.
    let held = match out {
        None => Some(hold(path)?),
        Some(_) => None,
    };
    let (_, file) = graph::map(path)?;
    let unsettled = unsettled(path, args.drop_lost, held.as_ref())?;
    let kept = Kept::of(&file, args.drop_results).map_err(|e| graph::container_error(path, &e))?;
    let destination = out.unwrap_or(path);
    // What it copies is counted: no part of it is an estimate.
    let bytes = (Sure::counted(kept.bytes), kept.bytes);
    failure::room("compact", destination, bytes).map_err(|refused| match out {
        Some(_) => refused,
        None => refused.on_existing_file(),
    })?;
    let before = file.source().len();
    let bytes = copy(file, (path, destination), &kept, common)?;
    drop(held);
    let made = Made {
        path,
        destination,
        kept,
        bytes,
        reclaimed: before.saturating_sub(bytes),
        seconds: started.elapsed().as_secs_f64(),
    };
    progress::made(destination, made.report(unsettled));
    if common.json {
        output::document(&made.document()).map_err(|failure| failure.written(destination))?;
    }
    Ok(0)
}

/// The file of `--out`, which can be created and has nothing in its way; `None` when the copy of
/// `path` replaces it, also where `--out` names it again.
fn elsewhere<'a>(path: &Path, common: &'a Common) -> Result<Option<&'a Path>, Failure> {
    let out = common.out.as_deref().filter(|out| {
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
    Ok(out)
}

/// The file at `path`, to which no other program writes.
fn hold(path: &Path) -> Result<FileSink, Failure> {
    FileSink::open(path).map_err(|e| {
        if e.kind() == io::ErrorKind::ResourceBusy {
            written(path, "is", Vec::new())
        } else {
            failure::unwritten("compact", path, &e).on_existing_file()
        }
    })
}

/// Whether another program may be writing to the file at `path`, whose copy then has not what it
/// writes. Refused when the file lost its newest commit, or when the copy would replace the file,
/// which is `held`, before that program is done; not looked at with `drop_lost`.
fn unsettled(path: &Path, drop_lost: bool, held: Option<&FileSink>) -> Result<bool, Failure> {
    if drop_lost {
        return Ok(false);
    }
    match graph::newest(path, held)? {
        Newest::Lost(lost) => Err(refused(path, &lost)),
        Newest::Unsettled if held.is_some() => {
            let left = "copy what the file reads as now, if no program writes it";
            let more = vec![("--drop-lost".into(), left.into())];
            Err(written(path, "may be", more))
        }
        newest => Ok(newest == Newest::Unsettled),
    }
}

/// What a copy has of its file.
struct Kept {
    sections: u64,
    /// The bytes of its sections.
    bytes: u64,
    /// The results that it leaves out, where it was asked to.
    left_out: Option<u64>,
}

impl Kept {
    /// Of `file`, `without_results` or whole.
    fn of<S: ByteSource>(
        file: &Container<S>,
        without_results: bool,
    ) -> Result<Self, ContainerError> {
        let left_out = match without_results {
            true => Some(file.results()?.len() as u64),
            false => None,
        };
        let mut kept = Self {
            sections: 0,
            bytes: 0,
            left_out,
        };
        for entry in file.entries() {
            if kept.has(entry) {
                kept.sections += 1;
                kept.bytes += entry.len;
            }
        }
        Ok(kept)
    }

    /// Whether the copy has the section `entry`.
    fn has(&self, entry: &Entry) -> bool {
        self.left_out.is_none() || !entry.name.starts_with(RESULTS)
    }
}

/// Writes what is `kept` of `file`, which is at `path`, to `destination`, and returns its bytes.
fn copy(
    file: Container<MmapSource>,
    (path, destination): (&Path, &Path),
    kept: &Kept,
    common: &Common,
) -> Result<u64, Failure> {
    let partial = everygraph_io::partial(destination);
    let unwritten = |at: &Path, e: &io::Error| failure::unwritten("compact", at, e);
    let sink = FileSink::create(&partial).map_err(|e| unwritten(&partial, &e))?;
    let mut guard = Partial(Some(partial.clone()));
    let lines = Lines::of_bytes(common, kept.bytes);
    lines.start(Phase::told("copying", "bytes", Some(kept.bytes)));
    let sink = Copied {
        sink,
        lines: &lines,
    };
    let sink = compact(&file, sink, |entry| kept.has(entry)).map_err(|e| match e {
        ContainerError::Write(e) => unwritten(&partial, &io::Error::other(e)),
        e => graph::container_error(path, &e),
    })?;
    let bytes = sink.len();
    // Both are closed before the copy takes the name of its file.
    drop(sink);
    drop(file);
    everygraph_io::persist(&partial, destination).map_err(|e| unwritten(destination, &e))?;
    guard.0 = None;
    lines.done("copying", &counted(kept.sections, "section", "sections"));
    Ok(bytes)
}

/// The copy once it is made.
struct Made<'a> {
    path: &'a Path,
    destination: &'a Path,
    kept: Kept,
    bytes: u64,
    /// How many fewer than its file has.
    reclaimed: u64,
    seconds: f64,
}

impl Made<'_> {
    /// What the result block says of it; `unsettled` when another program may be writing to its
    /// file.
    fn report(&self, unsettled: bool) -> MadeReport {
        let what = match self.kept.left_out {
            Some(results) => {
                let left_out = counted(results, "result", "results");
                format!("the graph alone: {left_out} left out")
            }
            None => format!("{} reclaimed", size(self.reclaimed)),
        };
        let mut facts = vec![size(self.bytes), what];
        if unsettled {
            facts.push("without what another program may be writing".to_owned());
        }
        MadeReport {
            facts,
            seconds: self.seconds,
            ..MadeReport::default()
        }
    }

    /// The file document.
    fn document(&self) -> Value {
        let job = native::job_id(&[
            "compact",
            &native::canonical(self.path).display().to_string(),
            &native::canonical(self.destination).display().to_string(),
        ]);
        let made = self.destination.display().to_string();
        let dropped = match self.kept.left_out {
            Some(results) => json!({"results": results}),
            None => json!({}),
        };
        json!({
            "schema": 1,
            "job": job,
            "operation": "compact",
            "made": {"path": made, "kind": "graph", "bytes": self.bytes},
            "counts": {"sections": self.kept.sections, "reclaimed_bytes": self.reclaimed},
            "dropped": dropped,
            "kept": [],
            "elapsed_seconds": self.seconds,
        })
    }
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
