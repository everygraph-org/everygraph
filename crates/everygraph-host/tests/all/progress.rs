// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The line of a running phase (`docs/ux-contract.md` § 4.2 – § 4.4), and what it may
//! claim (G-5 – G-8).

use everygraph_host::progress::{FromDisk, PASSES, Reached};
use everygraph_host::render::{Event, Surface, render};
use everygraph_host::text::{Style, WIDTH};

fn reached(unit: &str, done: f64, total: Option<f64>, items: f64, seconds: f64) -> Reached<'_> {
    Reached {
        unit,
        done,
        total,
        items,
        seconds,
        from_disk: None,
    }
}

fn drawn(name: &str, reached: Reached<'_>, style: Style) -> String {
    let events = [Event::Redrawn, Event::Running { name, reached }];
    render(&events, Surface::Command, style, WIDTH)
}

/// The line of § 4.2, in each rendering: drawn over the one before it, the terminal not
/// breaking it; nothing in the piped form.
#[test]
fn a_running_line_is_that_of_the_contract() {
    let identifiers = reached("identifiers", 61.0, Some(100.0), 5.6e6 * 23.0, 23.0);
    let line = "  identifiers  █████████░░░░░░░  61% · 5.6 M/s · about 15 s left          23 s";
    let on = |text: &str| format!("\r\u{1b}[K\u{1b}[?7l{text}\u{1b}[?7h");
    let ascii = Style {
        unicode: false,
        ..Style::PLAIN
    };
    let colour = Style {
        colour: true,
        ..Style::PLAIN
    };
    let piped = Style {
        piped: true,
        ..Style::PLAIN
    };
    assert_eq!(drawn("identifiers", identifiers, Style::PLAIN), on(line));
    assert_eq!(
        drawn("identifiers", identifiers, ascii),
        on("  identifiers  #########.......  61% | 5.6 M/s | about 15 s left          23 s")
    );
    // The filled cells in the text colour, the empty ones dim.
    let dim = line.replace("░░░░░░░", "\u{1b}[2m░░░░░░░\u{1b}[0m");
    assert_eq!(drawn("identifiers", identifiers, colour), on(&dim));
    assert_eq!(drawn("identifiers", identifiers, piped), "");
}

/// The line of a run that reads its graph file again has the bytes read from the disk in the
/// place of its bar, and how often they are the edges once that is twice or more: the figures
/// are those of the issue, k-core on forest-26. It is as wide as every other line.
#[test]
fn the_line_of_a_run_that_reads_its_file_again_says_the_bytes() {
    let again = |read, done, total| Reached {
        from_disk: Some(FromDisk {
            read,
            edges: 644_245_094,
        }),
        ..reached(PASSES, done, total, 1e9, 371.0)
    };
    let line = |r| {
        let drawn = drawn("kcore", r, Style::PLAIN);
        let line = drawn.strip_prefix("\r\u{1b}[K\u{1b}[?7l").unwrap();
        line.strip_suffix("\u{1b}[?7h").unwrap().to_owned()
    };
    let many = line(again(38_100_000_000, 11.3, None));
    assert_eq!(
        many,
        "  kcore        pass 12 · 38 GB read, 59 times the edges             6 min 11 s"
    );
    assert_eq!(many.chars().count(), 78);
    // Below twice the edges, their bytes alone; and with a known number of passes, the pass.
    let detail = |r: Reached<'_>| r.detail(Style::PLAIN);
    assert_eq!(
        detail(again(1_288_490_187, 0.2, None)),
        "pass 1 · 1.3 GB read"
    );
    assert_eq!(
        detail(again(1_288_490_188, 1.9, Some(12.0))),
        "pass 2 of 12 · 1.3 GB read, 2 times the edges"
    );
    // What does not fit in the 50 columns is left out from the end.
    let long = again(u64::MAX, 1e14, None);
    assert_eq!(detail(long), "pass 100000000000001 · 18446744 TB read");
}

/// What the detail claims, for each kind of phase.
#[test]
fn a_running_line_claims_what_is_known() {
    let detail = |r: Reached<'_>| r.detail(Style::PLAIN);
    // Of several passes, the pass; of one, the rate and the time left (§ 5.4, G-8).
    let read = 5.6e6 * 104.0;
    let of = |total, done| detail(reached(PASSES, done, total, read, 104.0));
    assert_eq!(of(Some(3.0), 1.46), "48% · pass 2 of 3");
    assert_eq!(of(Some(1.0), 0.01), "1% · 5.6 M/s");
    assert_eq!(of(None, 6.2), "pass 7 · 5.6 M/s");
    assert_eq!(
        detail(reached(PASSES, 0.5, Some(1.0), 1e9, 20.0)),
        "50% · 50 M/s · about 20 s left"
    );
    // Never at its end while it runs: not the last pass plus one, not 100 %.
    assert_eq!(of(Some(3.0), 3.0), "99% · pass 3 of 3");
    let over = reached("rows", 11.0, Some(10.0), 11.0, 1.0);
    assert!(over.fraction().is_some_and(|f| f < 1.0));
    // With no total: the count so far and the rate.
    assert_eq!(
        detail(reached("rows", 4e6, None, 4e6, 2.0)),
        "4,000,000 rows · 2.0 M/s"
    );
    assert_eq!(
        detail(reached("bytes", 38e9, None, 38e9, 20.0)),
        "38 GB · 1.9 GB/s"
    );
    // Before anything is read there is no rate.
    assert_eq!(detail(reached(PASSES, 0.0, None, 0.0, 0.0)), "pass 1");
    assert_eq!(detail(reached("rows", 0.0, Some(9.0), 0.0, 9.0)), "0%");
}

/// A time left is claimed from 3 s and 2 % on (G-7), rounded as § 2.6 says.
#[test]
fn a_time_left_waits_and_is_rounded() {
    // The passes of a phase do not cost the same: more than one gives no time left.
    let passes = |total| reached("passes", 0.5, total, 50.0, 10.0).seconds_left();
    assert_eq!(passes(Some(1.0)), Some(10.0));
    assert_eq!((passes(Some(2.0)), passes(None)), (None, None));
    let left = |done, seconds| reached("rows", done, Some(100.0), done, seconds).seconds_left();
    assert_eq!(left(50.0, 2.9), None);
    assert_eq!(left(50.0, 3.0), Some(5.0));
    assert_eq!(left(1.9, 60.0), None);
    assert_eq!(left(2.0, 3.0), Some(150.0));
    assert_eq!(left(50.0, 58.0), Some(60.0));
    assert_eq!(left(50.0, 124.0), Some(120.0));
    assert_eq!(left(50.0, 700.0), Some(720.0));
    assert_eq!(left(50.0, 4000.0), Some(3900.0));
    // Never none left while the phase runs.
    assert_eq!(left(99.9, 10.0), Some(5.0));
}

/// The detail keeps to its 32 columns: what does not fit is left out, the rate first.
#[test]
fn a_long_detail_leaves_out_the_rate() {
    let hours = reached("bytes", 30.0, Some(100.0), 1.9e9 * 9000.0, 9000.0);
    assert_eq!(hours.detail(Style::PLAIN), "30% · about 5 h 50 min left");
}
