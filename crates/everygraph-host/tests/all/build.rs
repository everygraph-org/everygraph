// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The input of a build, opened and sampled in its budget ([`opening`]), which is of no
//! use to a caller unless every text fits it, and its plain copy, which holds the names of
//! its header there until the build is admitted. The source of truth is the ledger.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use everygraph_core::{Budget, Memory};
use everygraph_host::build::{Prepared, opening, prepare};
use everygraph_ingest::build::{Duplicates, SelfLoops};
use everygraph_ingest::native::{ReadBack, open_input};
use everygraph_ingest::text::{Header, TextOptions};

/// `text` in a file of its own.
fn file(name: &str, text: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("build");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    path
}

fn prepared(path: &Path, text: &TextOptions, memory: &Memory) -> Prepared {
    let (loops, duplicates) = (SelfLoops::Drop, Duplicates::Events);
    prepare(path, text, None, loops, duplicates, memory).unwrap()
}

/// The least [`opening`] holds the samples of the texts that take the most: blocks of the
/// shortest rows, whose identifiers it keeps, and a header and rows of the longest line.
#[test]
fn the_least_opening_holds_the_sample_of_any_text() {
    let wide = {
        let name = "n".repeat((1 << 19) - 8);
        let names = format!("source,target,{name}\n");
        names + &format!("1,2,{name}\n").repeat(24)
    };
    let short = "1 2\n".repeat(3 << 20);
    let many_names = "a,".repeat(1 << 18) + "b\n" + &("1,".repeat(1 << 18) + "2\n").repeat(24);
    for (name, text) in [("short", &short), ("wide", &wide), ("names", &many_names)] {
        let ledger = Arc::new(Budget::new(opening(0)));
        let memory = Memory::from(Arc::clone(&ledger));
        let input = prepared(&file(name, text), &TextOptions::default(), &memory);
        let (sample, exact) = input
            .sample(&memory)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(!exact && sample.rows > 0, "{name}");
    }
}

/// The plain copy is opened within the budget it is given, which holds the names of its
/// header until the build takes its own; the input it replaces gives back what it held.
#[test]
fn a_plain_copy_holds_its_header_in_the_budget_it_is_opened_within() {
    let text = TextOptions {
        header: Header::Present,
        ..TextOptions::default()
    };
    let path = file("copy", &format!("a,b,{}\n1,2,3\n", "n".repeat(10_000)));
    let ledger = Arc::new(Budget::new(opening(0)));
    let memory = Memory::from(Arc::clone(&ledger));
    let mut input = prepared(&path, &text, &memory);
    let names = input.reader.header_bytes();
    assert!(names > 10_000, "{names}");
    let other = Arc::new(Budget::new(opening(0)));
    let copy = ReadBack::Stream(open_input(&path).unwrap().0);
    (input.copied(copy, &text, &Memory::from(Arc::clone(&other)))).unwrap();
    assert_eq!((ledger.used(), other.used()), (0, names));
    input.reader.release();
    assert_eq!(other.used(), 0);
}
