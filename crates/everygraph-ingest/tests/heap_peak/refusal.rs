// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a refused opening leaves on the heap.

use everygraph_core::{Memory, MemorySource};
use everygraph_ingest::parquet::{ParquetOptions, ParquetTable};
use everygraph_ingest::text::{TextOptions, TextReader, TimeUnit};

use crate::support::parquet::{Values, columns};
use crate::{alone, counting, scope};

/// The columns after the first two, and the length of the name of each but its number.
const COLUMNS: usize = 8_000;
const LONG: usize = 90;

/// The most that a refusal may keep of them, whose names are eight times this at the least: it is
/// some of the names, each twice at the most.
const KEPT: isize = 96 << 10;

/// A name with which the test's options ask for the same in a text and in a file in Parquet.
fn some(name: &str) -> Option<String> {
    Some(name.to_owned())
}

/// What `open` keeps on the heap: what it says is `said`, and it holds as little as a refusal may.
fn keeps_little<T>(said: &str, open: impl FnOnce() -> (T, String)) {
    let before = counting::live();
    let (kept, says) = open();
    let held = counting::live() - before;
    drop(kept);
    assert!(says.contains(said), "{said}: {says}");
    assert!(held < KEPT, "{said}: {held} B are kept");
}

/// A refusal keeps little of a table with thousands of long names, for its message opens the input
/// again within the same budget: that of a column that is not there, of ends that may be none, and
/// of a type with the name of a column, of a text and of a file in Parquet; and of a text that of a
/// column without a name, of a number and of times in more than one form, and of rows that are not
/// valid. So does the layout that the message keeps of a table that opens, and a refusal of a table
/// of a few names of megabytes. The truth is the counting allocator. It fails when one of them has
/// a copy of all the names, or a whole name to show.
#[test]
fn a_refusal_keeps_little_of_a_table_of_many_names() {
    let _alone = alone();
    if cfg!(miri) {
        return;
    }
    let long = "n".repeat(LONG);
    let names: Vec<String> = (0..COLUMNS).map(|i| format!("{long}{i}")).collect();
    let parquet = |[first, second]: [&str; 2]| {
        let of = |name: &str| format!("required int32 {name}; ");
        let fields: String = names.iter().map(|name| of(name)).collect();
        let row: Vec<_> = (0..COLUMNS + 2).map(|_| Values::Int32(vec![1])).collect();
        let schema = format!("message m {{ {}{}{fields} }}", of(first), of(second));
        columns(&schema, &row)
    };
    let text = |[first, second]: [&str; 2], row: &str| {
        let ones = ",1".repeat(COLUMNS);
        let rows = format!("{row}{ones}\n").repeat(12);
        format!("{first},{second},{}\n{rows}", names.join(",")).into_bytes()
    };
    let crossed = || Some(["b", "z"].map(str::to_owned));
    scope(|| {
        let options = ParquetOptions::default;
        let cases = [
            (
                "it has no column named nope",
                parquet(["a", "b"]),
                ParquetOptions {
                    source: some("nope"),
                    ..options()
                },
            ),
            (
                "rating may have the nodes",
                parquet(["rating", "score"]),
                options(),
            ),
            (
                "the type of the source is named b",
                parquet(["a", "b"]),
                ParquetOptions {
                    node_types: crossed(),
                    ..options()
                },
            ),
        ];
        let memory = Memory::unlimited();
        for (said, file, options) in &cases {
            keeps_little(said, || {
                let files = vec![MemorySource::new(&file[..])];
                let refused = ParquetTable::open(files, options, &memory).unwrap_err();
                let says = refused.to_string();
                (refused, says)
            });
        }
        // The first of them are shown, by their start.
        let huge: String = (0..8)
            .map(|i| format!("required int32 {}{i}; ", "n".repeat(1 << 20)))
            .collect();
        let row = [0; 8].map(|value| Values::Int32(vec![value]));
        let huge = columns(&format!("message m {{ {huge} }}"), &row);
        keeps_little("it has no column named nope", || {
            let files = vec![MemorySource::new(&huge[..])];
            let refused = ParquetTable::open(files, &cases[0].2, &memory).unwrap_err();
            let says = refused.to_string();
            (refused, says)
        });
        let of_table = parquet(["a", "b"]);
        keeps_little("a, b", || {
            let files = vec![MemorySource::new(&of_table[..])];
            let table = ParquetTable::open(files, &options(), &memory).unwrap();
            let layout = table.into_layout();
            let says = [0, 1].map(|at| layout.column_name(at)).join(", ");
            (layout, says)
        });

        let options = TextOptions::default;
        let weight = TextOptions {
            weight: Some(names[0].clone()),
            ..options()
        };
        let time = TextOptions {
            time: Some(names[0].clone()),
            ..options()
        };
        // The first of the ones is the weight or the time.
        let with = |value: &str| {
            let table = String::from_utf8(text(["a", "b"], "1,2")).unwrap();
            table
                .replace("\n1,2,1", &format!("\n1,2,{value}"))
                .into_bytes()
        };
        let cases = [
            (
                "it has no column named nope",
                text(["a", "b"], "1,2"),
                TextOptions {
                    source: some("nope"),
                    ..options()
                },
            ),
            (
                "rating may have the nodes",
                text(["rating", "score"], "1,2"),
                options(),
            ),
            (
                "the type of the source is named b",
                text(["a", "b"], "1,2"),
                TextOptions {
                    node_types: crossed(),
                    ..options()
                },
            ),
            ("a column without a name", text(["", "b"], "x,2"), options()),
            ("1.500", with("1.500"), weight),
            ("a fraction", with("1764547200.5"), time.clone()),
            ("03/04/2026", with("03/04/2026"), time.clone()),
            (
                "does not look like a table",
                text(["a", "b"], ",2"),
                options(),
            ),
        ];
        for (said, text, options) in &cases {
            keeps_little(said, || {
                let text = MemorySource::new(&text[..]);
                let refused = TextReader::open_within(text, options, &memory).unwrap_err();
                let says = refused.to_string();
                (refused, says)
            });
        }
        let of_table = text(["a", "b"], "1,2");
        let options = TextOptions {
            time_unit: Some(TimeUnit::Seconds),
            ..time
        };
        keeps_little("a, b", || {
            let text = MemorySource::new(&of_table[..]);
            let table = TextReader::open_within(text, &options, &memory).unwrap();
            let layout = table.into_layout();
            let says = [0, 1].map(|at| layout.column_name(at)).join(", ");
            (layout, says)
        });
    });
}
