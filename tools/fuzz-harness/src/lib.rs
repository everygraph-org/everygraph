// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What every fuzz target shares (CONTRIBUTING.md, "Fuzzing").
//!
//! A target is a function of the input bytes that panics when an oracle fails. Around it,
//! [`check`] adds two oracles that hold for every input:
//!
//! - **work**: the units of output the target counted (values decoded, lines read, bytes
//!   read back) stay within a linear bound of the input size, so a decoder cannot loop
//!   or spin on a short input (`docs/research/review-2026-12/r7-trust`, § 4.1). The
//!   bound is deterministic: it does not depend on the machine or on time.
//! - **heap**: the most bytes the program holds while the target runs stay within a
//!   linear bound of the input size and what the target's ledger counted. The counts are
//!   the sizes requested from the allocator ([`Counting`]), so they do not depend on the
//!   allocator either.
//!
//! The target also feeds what it saw into a digest. [`replay`] prints the digest of each
//! input of a corpus, so two builds can be compared input by input (`tools/fuzz.sh
//! compare`: a release build has no overflow checks, a fuzz build has).

use std::fmt::{self, Debug, Write as _};
use std::hash::{DefaultHasher, Hasher};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

mod counting;

pub use counting::Counting;

/// `per_byte × (input length + 1) + fixed`.
#[derive(Clone, Copy, Debug)]
pub struct Linear {
    pub per_byte: u64,
    pub fixed: u64,
}

impl Linear {
    fn cap(self, len: usize) -> u64 {
        self.per_byte
            .saturating_mul(len as u64 + 1)
            .saturating_add(self.fixed)
    }
}

/// One fuzz target.
#[derive(Clone, Copy)]
pub struct Target {
    pub name: &'static str,
    pub run: fn(&[u8], &mut Outcome),
    /// Units of [`Outcome::work`].
    pub work: Linear,
    /// Bytes held from the allocator, above what was held before and what
    /// [`Outcome::counted`] allows.
    pub heap: Linear,
    /// The whole file an input reaches, for the targets that read files: the readers of
    /// other languages read it too (`tools/check_fuzz_readers.py`).
    pub file: Option<fn(&[u8]) -> Option<Vec<u8>>>,
}

/// What a target saw on one input.
#[derive(Debug, Default)]
pub struct Outcome {
    digest: DefaultHasher,
    work: u64,
    counted: u64,
}

impl Outcome {
    /// Adds `x`, as `Debug` prints it, to the digest.
    pub fn see(&mut self, x: &dyn Debug) {
        struct Into<'a>(&'a mut DefaultHasher);
        impl fmt::Write for Into<'_> {
            fn write_str(&mut self, s: &str) -> fmt::Result {
                self.0.write(s.as_bytes());
                Ok(())
            }
        }
        let _ = write!(Into(&mut self.digest), "{x:?};");
    }

    /// Counts `units` of output.
    pub fn work(&mut self, units: usize) {
        self.work = self.work.saturating_add(units as u64);
    }

    /// Allows the heap `bytes` beside its bound: the peak of the ledger the target ran in.
    pub fn counted(&mut self, bytes: u64) {
        self.counted = self.counted.saturating_add(bytes);
    }
}

/// What [`check`] measured on one input.
#[derive(Clone, Copy, Debug)]
pub struct Run {
    pub digest: u64,
    pub work: u64,
    /// The most heap bytes held above what was held before, and how many of them the
    /// target's ledger counted at its peak.
    pub held: u64,
    pub counted: u64,
}

/// Runs `target` on `input` and checks its work and heap against their bounds.
///
/// # Panics
///
/// If the target panics, if a bound is exceeded, or if [`Counting`] is not the global
/// allocator.
pub fn check(target: &Target, input: &[u8]) -> Run {
    let run = measure(target, input);
    let work = target.work.cap(input.len());
    assert!(
        run.work <= work,
        "{} units of work on {} input bytes, above the bound of {work}",
        run.work,
        input.len()
    );
    let heap = target.heap.cap(input.len()).saturating_add(run.counted);
    assert!(
        run.held <= heap,
        "{} heap bytes held on {} input bytes, above the bound of {heap}",
        run.held,
        input.len()
    );
    run
}

fn measure(target: &Target, input: &[u8]) -> Run {
    assert!(counting::installed(), "the fuzz binary installs `Counting`");
    let before = counting::start();
    let mut outcome = Outcome::default();
    (target.run)(input, &mut outcome);
    let held = (counting::peak() - before) as u64;
    Run {
        digest: outcome.digest.finish(),
        work: outcome.work,
        held,
        counted: outcome.counted,
    }
}

/// The fuzz binary of a target: installs [`Counting`] and runs [`check`] on each input.
/// `init` runs once before the first input: what a target builds for all its inputs is not
/// in the time of one, which libFuzzer limits.
#[macro_export]
macro_rules! fuzz_main {
    ($target:expr) => {
        $crate::fuzz_main!($target, init: ());
    };
    ($target:expr, init: $init:expr) => {
        #[global_allocator]
        static HEAP: $crate::Counting = $crate::Counting;

        libfuzzer_sys::fuzz_target!(init: $init, |bytes: &[u8]| {
            $crate::check(&$target, bytes);
        });
    };
}

const USAGE: &str = "usage: replay [--files DIR] TARGET PATH...

Runs TARGET on each file of each PATH (a file or a directory) outside libFuzzer, with
the same checks, and prints one line per input: its file name, then its digest, length,
work and heap bytes held, or `panicked`. Prints the largest work and heap per input byte to stderr. With --files, also
writes the whole file each input reaches into DIR, for the targets that read files.
Exit status 1 if any input panicked.";

/// The replay of corpora (`examples/replay.rs` of a fuzz package). The binary installs
/// [`Counting`].
#[must_use]
pub fn replay(targets: &[Target]) -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let files = match args.iter().position(|a| a == "--files") {
        Some(i) if i + 1 < args.len() => {
            let dir = PathBuf::from(args.remove(i + 1));
            args.remove(i);
            Some(dir)
        }
        Some(_) => return usage(),
        None => None,
    };
    let Some((name, paths)) = args.split_first() else {
        return usage();
    };
    let Some(target) = targets.iter().find(|t| t.name == name) else {
        eprintln!("unknown target {name}");
        return usage();
    };
    let mut inputs = Vec::new();
    for path in paths.iter().map(Path::new) {
        if path.is_dir() {
            let mut entries: Vec<PathBuf> = std::fs::read_dir(path)
                .expect("a readable directory")
                .map(|e| e.expect("a directory entry").path())
                .collect();
            entries.sort();
            inputs.extend(entries);
        } else {
            inputs.push(path.to_path_buf());
        }
    }
    if let Some(dir) = &files {
        std::fs::create_dir_all(dir).expect("the --files directory");
    }
    std::panic::set_hook(Box::new(|info| eprintln!("{info}")));
    let (mut failed, mut work, mut heap) = (0, (0.0_f64, 0), (0.0_f64, 0));
    for path in &inputs {
        let input = std::fs::read(path).expect("a readable input");
        let file = path
            .file_name()
            .map_or_else(String::new, |f| f.to_string_lossy().into_owned());
        let checked = if std::env::var_os("FUZZ_UNBOUNDED").is_some() {
            measure
        } else {
            check
        };
        match catch_unwind(AssertUnwindSafe(|| checked(target, &input))) {
            Ok(run) => {
                println!(
                    "{file} {:016x} {} {} {}",
                    run.digest,
                    input.len(),
                    run.work,
                    run.held
                );
                let n = input.len() as f64 + 1.0;
                if run.work as f64 / n > work.0 {
                    work = (run.work as f64 / n, input.len());
                }
                if run.held as f64 / n > heap.0 {
                    heap = (run.held as f64 / n, input.len());
                }
            }
            Err(_) => {
                println!("{file} panicked");
                failed += 1;
            }
        }
        if let (Some(dir), Some(whole)) = (&files, target.file) {
            if let Some(bytes) = whole(&input) {
                std::fs::write(dir.join(&file), bytes).expect("a writable --files directory");
            }
        }
    }
    eprintln!(
        "{}: {} inputs, {failed} panicked; most work per input byte {:.1} (an input of {} bytes), most heap {:.1} (of {} bytes)",
        target.name,
        inputs.len(),
        work.0,
        work.1,
        heap.0,
        heap.1
    );
    if failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}
