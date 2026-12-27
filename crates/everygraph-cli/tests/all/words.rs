// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a new user is told (`design/preview/first-use.md`, U7): a refusal names the thing
//! that is wrong and a way that works.

#![forbid(unsafe_code)]

use std::fs;

use crate::support::{dir, run, stdout};

/// `info` says how many pairs the edges are between, where it is another number: the
/// degrees count the pairs. A line that does not fit goes on under its value.
#[test]
fn info_says_the_edges_and_their_pairs() {
    let dir = dir("words", "pairs");
    let shown = |text: &str, direction: &str| {
        fs::write(dir.join("in.txt"), text).unwrap();
        let read = ["ingest", "in.txt", direction, "--out", "g.eg", "--overwrite"];
        assert_eq!(run(&dir, &read).status.code(), Some(0));
        stdout(&run(&dir, &["info", "g.eg"]))
    };
    let text = shown("1,2\n2,3\n", "--undirected");
    let line = "  edges     2 | undirected | duplicates kept as events | self-loops dropped\n";
    assert!(text.contains(line), "{text}");
    let text = shown("1,2\n1,2\n2,1\n2,3\n", "--undirected");
    let line = "  edges     4 between 2 pairs | undirected\n            \
                duplicates kept as events | self-loops dropped\n";
    assert!(text.contains(line), "{text}");
    let text = shown("1,2\n1,2\n2,1\n2,3\n", "--directed");
    assert!(text.contains("4 between 3 pairs | directed"), "{text}");
}
