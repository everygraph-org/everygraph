// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Sizes keep the rules of `docs/ux-contract.md` § 2.6 at every boundary: the figure is
//! the value rounded half up to its last digit, in the smallest unit where that figure
//! stays below 1000; exact sizes have one decimal below 100 and three significant
//! digits, estimates one decimal below 10 and two significant digits; a larger value
//! never prints smaller. Estimated counts keep three significant digits the same way.
//! The source of truth is the printed text read back as an exact number, compared with
//! the input in integers. The line of a finished phase fits 80 columns for every
//! operation: a fact that does not fit is left out, and the next ones are said where
//! they fit. A fact of a summary is said even without words of its own. The examples of
//! the contract, dates, budgets as typed and the wrapping of text are tables of the
//! contract's own cases.

use everygraph_engine::Listed;
use everygraph_host::message::not_converged;
use everygraph_host::render::Surface;
use everygraph_host::text::{
    PHASE_DETAIL, age, count, counted, date, duration, figure, parse_size, phase_detail, phrase,
    printable, rough_count, rough_size, separated, size, timestamp, typed, wrap, wrap_parts,
};
use everygraph_kernels::operation::Value;
use everygraph_kernels::result::{Fact, FactSpec, FactType};

const UNITS: [&str; 5] = ["B", "kB", "MB", "GB", "TB"];

/// The bytes of a printed size, the bytes of one step of its last significant digit, and
/// its unit.
fn read(text: &str) -> (u128, u128, usize) {
    let (figure, unit) = text.split_once(' ').unwrap_or_else(|| panic!("{text:?}"));
    let unit = UNITS
        .iter()
        .position(|u| *u == unit)
        .unwrap_or_else(|| panic!("{text:?}"));
    let scale = 1000_u128.pow(u32::try_from(unit).unwrap());
    let (digits, decimals) = match figure.split_once('.') {
        Some((whole, tenth)) => {
            assert_eq!(tenth.len(), 1, "{text:?}");
            (format!("{whole}{tenth}"), 1)
        }
        None => (figure.to_owned(), 0),
    };
    let n: u128 = digits.parse().unwrap_or_else(|_| panic!("{text:?}"));
    let digit = scale / 10_u128.pow(decimals);
    // The 0 that ends a whole figure from 100 is not significant: its step is the tens.
    let step = if decimals == 0 && unit > 0 && n.is_multiple_of(10) && n >= 100 {
        digit * 10
    } else {
        digit
    };
    (n * digit, step, unit)
}

/// `bytes` rounded half up to a multiple of `step`.
fn round(bytes: u128, step: u128) -> u128 {
    (bytes + step / 2) / step * step
}

/// The significant digits of a figure of `printed` bytes, in steps of `step`.
fn significant(printed: u128, step: u128) -> u32 {
    (printed / step).max(1).ilog10() + 1
}

/// Checks the text of `bytes` for a size with one decimal below `decimal_below` and at
/// most `digits` significant digits, and returns the bytes it prints.
fn check(bytes: u64, text: &str, decimal_below: u128, digits: u32) -> u128 {
    let (printed, step, unit) = read(text);
    let bytes = u128::from(bytes);
    let scale = 1000_u128.pow(u32::try_from(unit).unwrap());
    let last = unit == UNITS.len() - 1;
    // The figure is the value rounded half up to its last digit.
    assert_eq!(printed, round(bytes, step), "{bytes} as {text:?}");
    if unit == 0 {
        assert!(bytes < 1000, "{bytes} as {text:?}");
        return printed;
    }
    // At most the significant digits of the format, the last unit aside.
    assert!(
        last || significant(printed, step) <= digits,
        "{bytes} as {text:?}"
    );
    // The figure stays below 1000 of its unit, and in the unit below, rounded at the
    // coarsest step a figure there has, it would not.
    assert!(last || printed < 1000 * scale, "{bytes} as {text:?}");
    let below = scale / 1000;
    let coarsest = below * 10_u128.pow(3 - digits);
    assert!(
        round(bytes, coarsest) >= 1000 * below,
        "{bytes} as {text:?}"
    );
    // One decimal exactly while the rounded figure stays below `decimal_below`.
    let decimal = round(bytes * 10, scale) < decimal_below * 10 * scale;
    assert_eq!(step * 10 == scale, decimal, "{bytes} as {text:?}");
    printed
}

/// Every half-up boundary of every step from 1 byte to 10^19 bytes, for figures up to
/// 1000 steps, one byte below, at and above it; and the ends of `u64`.
fn boundaries() -> Vec<u64> {
    let mut values = vec![0, 1, u64::MAX - 1, u64::MAX];
    for e in 0..=19 {
        let p = 10_u128.pow(e);
        for m in 1..=1000 {
            for centre in [m * p, m * p - p / 2] {
                for v in [centre.saturating_sub(1), centre, centre + 1] {
                    if let Ok(v) = u64::try_from(v) {
                        values.push(v);
                    }
                }
            }
        }
    }
    values
}

/// A dense sweep: log-uniform values from a fixed seed (splitmix64).
fn sweep() -> Vec<u64> {
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = move || {
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    };
    (0..1_000_000)
        .map(|_| {
            let x = next();
            x >> (x % 64)
        })
        .collect()
}

#[test]
fn sizes_keep_the_contract_at_every_boundary() {
    let mut values = boundaries();
    values.extend(sweep());
    values.sort_unstable();
    values.dedup();
    for (format, decimal_below, digits) in
        [(size as fn(u64) -> String, 100, 3), (rough_size, 10, 2)]
    {
        let mut last = 0;
        for &bytes in &values {
            let printed = check(bytes, &format(bytes), decimal_below, digits);
            assert!(
                printed >= last,
                "{bytes} prints {} below a smaller value",
                format(bytes)
            );
            last = printed;
        }
    }
}

#[test]
fn sizes_never_round_into_the_next_units_digits() {
    for (bytes, exact, rough) in [
        (999, "999 B", "999 B"),
        (999_600_000, "1.0 GB", "1.0 GB"),
        (99_960_000, "100 MB", "100 MB"),
        (99_940_000, "99.9 MB", "100 MB"),
        (9_960_000, "10.0 MB", "10 MB"),
        (9_940_000, "9.9 MB", "9.9 MB"),
        (999_500, "1.0 MB", "1.0 MB"),
        (999_499, "999 kB", "1.0 MB"),
        (994_999, "995 kB", "990 kB"),
        (1_050_000, "1.1 MB", "1.1 MB"),
        (u64::MAX, "18446744 TB", "18446744 TB"),
        (612_000_000, "612 MB", "610 MB"),
        (995_000_000, "995 MB", "1.0 GB"),
        (994_999_999, "995 MB", "990 MB"),
        (99_500_000, "99.5 MB", "100 MB"),
    ] {
        assert_eq!(
            (size(bytes), rough_size(bytes)),
            (exact.to_owned(), rough.to_owned())
        );
    }
}

/// An estimated count keeps three significant digits at every boundary, rounded before
/// its suffix is chosen, so it never prints one digit too many (`1000k`, `10.00 M`); a
/// larger count never prints smaller.
#[test]
fn rough_counts_never_round_into_the_next_suffixs_digits() {
    for (n, text) in [
        (999, "999"),
        (1_000, "1.00k"),
        (9_994, "9.99k"),
        (9_995, "10.0k"),
        (99_949, "99.9k"),
        (99_950, "100k"),
        (999_499, "999k"),
        (999_500, "1.00 M"),
        (999_960, "1.00 M"),
        (9_996_000, "10.0 M"),
        (45_400_000, "45.4 M"),
        (212_400_000, "212 M"),
        (999_500_000, "1.00 B"),
        (u64::MAX, "18446744074 B"),
    ] {
        assert_eq!(rough_count(n), text, "{n}");
    }
    let mut values = boundaries();
    values.extend(sweep());
    values.sort_unstable();
    values.dedup();
    let mut last = 0;
    for &n in &values {
        let text = rough_count(n);
        let (figure, scale) = match text.rsplit_once(|c: char| c.is_ascii_digit()) {
            Some((_, "k")) => (&text[..text.len() - 1], 1_000_u128),
            Some((_, " M")) => (&text[..text.len() - 2], 1_000_000),
            Some((_, " B")) => (&text[..text.len() - 2], 1_000_000_000),
            _ => (text.as_str(), 1),
        };
        let (digits, decimals) = match figure.split_once('.') {
            Some((whole, part)) => (format!("{whole}{part}"), u32::try_from(part.len()).unwrap()),
            None => (figure.to_owned(), 0),
        };
        let step = scale / 10_u128.pow(decimals);
        let printed = digits.parse::<u128>().unwrap() * step;
        assert_eq!(printed, round(u128::from(n), step), "{n} as {text:?}");
        if scale > 1 && scale < 1_000_000_000 {
            assert_eq!(digits.trim_start_matches('0').len(), 3, "{n} as {text:?}");
            assert!(printed < 1000 * scale, "{n} as {text:?}");
        }
        assert!(printed >= last, "{n} as {text:?}");
        last = printed;
    }
}

/// Durations and figures as § 2.6 writes them, also at the edges of their forms: 1 s is
/// not below 1 s, durations from 10 ms have no decimal, and a figure below 0.1 has two
/// significant digits, also when the second is a 0.
#[test]
fn durations_and_figures_are_written_as_the_contract_says() {
    assert_eq!(duration(0.0013), "1.3 ms");
    assert_eq!(duration(0.25), "250 ms");
    assert_eq!(duration(38.0), "38 s");
    assert_eq!(duration(101.0), "1 min 41 s");
    assert_eq!(duration(120.0), "2 min");
    assert_eq!(duration(7500.0), "2 h 5 min");
    assert_eq!(duration(1.0), "1 s");
    assert_eq!(duration(0.01), "10 ms");
    assert_eq!(figure(0.4), "0.4");
    assert_eq!(figure(0.043), "0.043");
    assert_eq!(figure(0.01), "0.010");
    assert_eq!(figure(3.26), "3.3");
    assert_eq!(figure(17.6), "18");
}

/// The line of a finished phase, as the command line and Python print it, fits 80
/// columns for every operation and any value of its facts (`docs/ux-contract.md` W-1),
/// and says at least one fact of a run of up to 2^32 of anything.
#[test]
fn the_phase_line_of_every_operation_fits_80_columns() {
    for listed in everygraph_engine::list(everygraph_engine::operations()) {
        for big in [0, 1, 999, u64::from(u32::MAX), u64::MAX] {
            let facts: Vec<Fact> = listed
                .facts
                .iter()
                .map(|f| match f.ty {
                    FactType::Count => Fact::Count(big),
                    #[expect(clippy::cast_precision_loss, reason = "a large value")]
                    FactType::Real => Fact::Real(big as f64 / 3.0),
                    FactType::Bool => Fact::Bool(true),
                })
                .collect();
            let detail = phase_detail(listed.facts.iter().zip(facts), None, " · ");
            let line = format!(
                "  {:<13}{}  {detail:<32}  {:>11}",
                listed.entry.name,
                "█".repeat(16),
                "59 min 59 s"
            );
            assert!(line.chars().count() <= 80, "{line}");
            let phrased = listed.facts.iter().any(|f| f.phrase.is_some());
            assert!(
                !phrased || big > u64::from(u32::MAX) || !detail.is_empty(),
                "{}",
                listed.entry.name
            );
        }
    }
}

/// Every operation that declares `converged` says that a run did not converge, in the line
/// of its phase, at any number of iterations, and in a warning that has an option with which
/// it converges and says the same on both surfaces: an operation with no parameter that its
/// iteration contracts by has none, and fails here; a run that converged, or whose operation
/// does not say, has neither (`docs/ux-contract.md` § 4.1, § 6.2).
#[test]
fn every_operation_that_declares_converged_says_when_it_did_not() {
    let listing = everygraph_engine::listing();
    let declares = |l: &Listed| l.facts.iter().any(|f| f.name == "converged");
    // A flag selects an entry of its own, which would need a call of its own here.
    let flags = listing.iter().flat_map(|l| &l.flags);
    assert_eq!(flags.filter(|(_, l)| declares(l)).count(), 0);
    let mut checked = 0;
    for listed in &listing {
        // One iteration is never enough for the default tolerance.
        let limit = listed.entry.params.iter().find(|p| p.name == "max_iter");
        let one = limit.map(|p| (p.name, Value::Count(1)));
        let call = everygraph_engine::call(listed.entry.name, one);
        let run = |converged, n| {
            listed.facts.iter().map(move |f| {
                let value = match f.ty {
                    FactType::Bool => Fact::Bool(converged),
                    FactType::Count => Fact::Count(n),
                    FactType::Real => Fact::Real(0.5),
                };
                (f, value)
            })
        };
        for n in [0, 1, 100, u64::from(u32::MAX), u64::MAX] {
            let tol = Some(1e-6);
            let detail = phase_detail(run(false, n), tol, " · ");
            assert_eq!(
                detail.contains("not converged"),
                declares(listed),
                "{detail}"
            );
            assert!(detail.chars().count() <= PHASE_DETAIL, "{detail}");
            assert!(!phase_detail(run(true, n), tol, " · ").contains("converged"));
            // A tolerance of 0 asks for a number of iterations.
            let detail = phase_detail(run(false, n), Some(0.0), " · ");
            assert!(!detail.contains("converged"), "{detail}");
            assert!(detail.chars().count() <= PHASE_DETAIL, "{detail}");
            // The words go where the count needs the room.
            assert_eq!(detail.contains("as asked"), n <= 100 && declares(listed));
        }
        for surface in [Surface::Command, Surface::Python] {
            // One that has no default call has nodes to give, and no `converged`.
            let Ok(call) = &call else {
                assert!(!declares(listed), "{}", listed.entry.name);
                continue;
            };
            assert!(not_converged(surface, call, run(true, 100)).is_none());
            let warning = not_converged(surface, call, run(false, 100));
            assert_eq!(warning.is_some(), declares(listed), "{}", listed.entry.name);
            let Some(warning) = warning else { continue };
            let what = format!("{}: 100 iterations, not converged.", listed.entry.name);
            assert!(warning.headline.starts_with(&what), "{}", warning.headline);
            match surface {
                Surface::Command => {
                    assert!(!warning.ways.is_empty() && !warning.why.is_empty());
                    for way in &warning.ways {
                        assert!(way.command.starts_with("--"), "{}", way.command);
                    }
                }
                Surface::Python => {
                    assert!(warning.headline.contains("Ways forward: max_iter="));
                    assert!(!warning.headline.contains("--"), "{}", warning.headline);
                }
            }
            checked += 1;
        }
    }
    assert!(checked >= 2, "no operation declares `converged`");
}

/// The way forward of a run that did not converge is one with which this call does: the
/// iterations that are enough for its damping and its tolerance, or the default damping where
/// no number that the option takes is enough; both in the state of 64 bits. For a
/// tolerance within the rounding of that state there is none, and the warning says so.
#[test]
fn the_way_to_converge_follows_the_call() {
    for (damping, max_iter, tol, precision, ways) in [
        (0.85, 3, 1e-6, "full", &["--max-iter 91"][..]),
        (0.85, 100, 1e-9, "full", &["--max-iter 140"]),
        (0.85, 100, 1e-9, "low", &["--precision full --max-iter 140"]),
        (0.85, 100, 1e-6, "low", &["--precision full"]),
        (0.85, 100, 1e-15, "full", &[]),
        (0.0, 1, 1e-6, "full", &["--max-iter 2"]),
        (0.99, 100, 1e-6, "full", &["--max-iter 1500"]),
        (0.99, 1, 3.0, "full", &["--max-iter 2"]),
        (1.0, 100, 1e-6, "full", &["--damping 0.85"]),
        (
            1.0,
            100,
            1e-9,
            "low",
            &["--damping 0.85 --precision full --max-iter 140"],
        ),
        (0.999_999_999_9, 100, 1e-6, "full", &["--damping 0.85"]),
    ] {
        let given = [
            ("precision", Value::Choice(precision)),
            ("damping", Value::Real(damping)),
            ("max_iter", Value::Count(max_iter)),
            ("tol", Value::Real(tol)),
        ];
        let call = everygraph_engine::call("pagerank", given).unwrap();
        let facts = [(
            &FactSpec::new("converged", FactType::Bool, ""),
            Fact::Bool(false),
        )];
        let warning = not_converged(Surface::Command, &call, facts).unwrap();
        assert_eq!(warning.headline, "pagerank: not converged.");
        let said: Vec<&str> = warning.ways.iter().map(|w| w.command.as_str()).collect();
        assert_eq!(said, ways, "{damping} {max_iter} {tol} {precision}");
        let never = "The tolerance is below what 64-bit numbers can reach here.";
        let says = warning.why.iter().any(|line| line == never);
        assert_eq!(says, ways.is_empty(), "{:?}", warning.why);
        let python = not_converged(Surface::Python, &call, facts)
            .unwrap()
            .headline;
        assert_eq!(python.ends_with(never), ways.is_empty(), "{python}");
    }
    // A tolerance of 0 asks for a number of iterations: they ran, and nothing is wrong.
    let call = everygraph_engine::call("pagerank", [("tol", Value::Real(0.0))]).unwrap();
    let spec = FactSpec::new("converged", FactType::Bool, "");
    for surface in [Surface::Command, Surface::Python] {
        assert!(not_converged(surface, &call, [(&spec, Fact::Bool(false))]).is_none());
    }
}

/// A fact of a result's summary is said even without words of its own, as its name and
/// value: the summary of communities reads as `docs/ux-contract.md` § 4.1 draws it. Its
/// phase line says each fact in turn that fits 32 columns, the modularity only beside
/// a short count, the iterations where they still fit.
#[test]
fn communities_say_their_modularity_and_what_fits_their_phase_line() {
    let listing = everygraph_engine::listing();
    let listed = listing
        .iter()
        .find(|l| l.entry.name == "communities")
        .unwrap();
    let facts = |communities, modularity, iterations| {
        listed.facts.iter().map(move |f| {
            let value = match f.name {
                "communities" => Fact::Count(communities),
                "modularity" => Fact::Real(modularity),
                "iterations" => Fact::Count(iterations),
                _ => Fact::Count(1),
            };
            (f, value)
        })
    };
    let summary: Vec<String> = facts(31_960, 0.6033, 3)
        .filter(|(f, _)| f.summary)
        .filter_map(|(f, v)| phrase(f, v))
        .collect();
    assert_eq!(summary, ["31,960 communities", "modularity 0.603"]);
    for (communities, modularity, detail) in [
        (31_960, 0.6033, "31,960 communities"),
        (17, 0.835, "17 communities · 3 iterations"),
        (5, 0.4, "5 communities · modularity 0.400"),
    ] {
        assert_eq!(
            phase_detail(facts(communities, modularity, 3), None, " · "),
            detail
        );
    }
}

/// The examples of `docs/ux-contract.md` § 2.6 and § 2.7, as printed.
#[test]
fn the_examples_of_the_contract() {
    let cases: [(String, &str); 17] = [
        (count(1_830_397_917), "1,830,397,917"),
        (count(999), "999"),
        (count(0), "0"),
        (size(28), "28 B"),
        (size(38_200_000_000), "38.2 GB"),
        (size(8_000_000_000), "8.0 GB"),
        (size(156_475_392), "156 MB"),
        (rough_size(61_000_000_000), "61 GB"),
        (rough_size(1_400_000_000_000), "1.4 TB"),
        (rough_size(512), "512 B"),
        (age(6 * 60 + 5), "6 min ago"),
        (age(3 * 86_400 + 7), "3 days ago"),
        (age(86_400), "1 day ago"),
        (counted(1, "self-loop", "self-loops"), "1 self-loop"),
        (counted(4201, "self-loop", "self-loops"), "4,201 self-loops"),
        (rough_count(212_400_000), "212 M"),
        (rough_count(45_400_000), "45.4 M"),
    ];
    for (printed, expected) in cases {
        assert_eq!(printed, expected);
    }
}

/// Dates and times are ISO 8601 in UTC, before 1970 and on a leap day too.
#[test]
fn dates_are_iso_and_utc() {
    let cases: [(String, &str); 6] = [
        (date(0), "1970-01-01"),
        (date(-1), "1969-12-31"),
        (date(1_795_564_799_000_000_000), "2026-11-24"),
        (date(951_782_400_000_000_000), "2000-02-29"),
        (timestamp(1_795_564_799_000_000_000), "2026-11-24T23:59:59Z"),
        (timestamp(-1), "1969-12-31T23:59:59Z"),
    ];
    for (printed, expected) in cases {
        assert_eq!(printed, expected);
    }
}

/// A size is read in the units the contract writes, decimal and binary, and a text
/// that is not a size is `None`.
#[test]
fn sizes_are_read_as_the_contract_writes_them() {
    let cases = [
        ("8GB", Some(8_000_000_000)),
        ("1.5GB", Some(1_500_000_000)),
        ("512MB", Some(512_000_000)),
        ("256MiB", Some(256 << 20)),
        ("6G", Some(6_000_000_000)),
        ("100", Some(100)),
        (" 2 TiB ", Some(2 << 40)),
        ("GB", None),
        ("8 parsecs", None),
    ];
    for (text, bytes) in cases {
        assert_eq!(parse_size(text), bytes, "{text:?}");
    }
}

/// A budget is rounded up to a value that can be typed, never below the bytes, and
/// reads back as at least them.
#[test]
fn budgets_are_rounded_up_to_a_value_that_can_be_typed() {
    let cases = [
        (5_598_053_768, "5.6GB"),
        (1_200_000_000, "1.2GB"),
        (230_000_001, "240MB"),
        (4_000_000_000, "4GB"),
        (1_200_000_001, "1.3GB"),
        (100_700_000, "110MB"),
        (99_000_001, "100MB"),
        (10_080_079_760, "11GB"),
        (2_860_001, "2.9MB"),
        (1_501, "1.6kB"),
        (64, "64B"),
        (0, "1B"),
    ];
    for (bytes, text) in cases {
        assert_eq!(typed(bytes), text, "{bytes}");
        assert!(parse_size(text).unwrap() >= bytes, "{text} holds {bytes}");
    }
}

/// Control characters are escaped; wrapped text keeps its label, its indent and its
/// width, and never breaks a figure from its unit.
#[test]
fn text_is_escaped_and_wrapped() {
    assert_eq!(printable("a\u{1b}[31mb\u{9b}é"), "a\\u{1b}[31mb\\u{9b}é");
    let long = "word ".repeat(30);
    let wrapped = wrap("  label     ", 12, long.trim(), 80);
    assert!(wrapped.lines().all(|l| l.chars().count() <= 80));
    assert!(wrapped.starts_with("  label     word word"));
    assert!(
        wrapped
            .lines()
            .skip(1)
            .all(|l| l.starts_with("            word"))
    );
    let refusal = "it needs 8.5 MB, 1.9 GB/s and 1 min 41 s.";
    for width in 1..=refusal.len() + 2 {
        let wrapped = wrap("", 0, refusal, width);
        for unit in ["8.5 MB,", "1.9 GB/s", "1 min", "41 s."] {
            assert!(wrapped.contains(unit), "{wrapped:?} at {width}");
        }
    }
}

/// Only the whole part of a number is separated, whatever its sign.
#[test]
fn a_number_has_separators_in_its_whole_part() {
    for (number, text) in [
        ("0", "0"),
        ("999", "999"),
        ("1000", "1,000"),
        ("-999.12345", "-999.12345"),
        ("-16612345.6789", "-16,612,345.6789"),
        ("inf", "inf"),
        ("NaN", "NaN"),
    ] {
        assert_eq!(separated(number), text);
    }
}

/// Parts are joined while they fit the line, and a part longer than a line is broken at its
/// words.
#[test]
fn parts_are_packed_in_lines() {
    let parts = ["one two".to_owned(), "three".into(), "four five six".into()];
    assert_eq!(
        wrap_parts(&parts, " · ", 15),
        "one two · three\nfour five six"
    );
    assert_eq!(
        wrap_parts(&parts, " · ", 9),
        "one two\nthree\nfour five\nsix"
    );
    assert_eq!(wrap_parts(&[], " · ", 9), "");
}
