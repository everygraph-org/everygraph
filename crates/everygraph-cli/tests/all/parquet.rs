// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `everygraph ingest` of data in Parquet, as a user runs it (`docs/api-sketch.md` § 3.1.1): one
//! file, a folder and a pattern give the graph of the same rows as text, a table of nodes adds
//! those without an edge, and what cannot be read is refused in the words of the contract.

use std::path::Path;
use std::process::Output;
use std::sync::Arc;

use arrow_array::{
    ArrayRef, BinaryArray, Float64Array, Int64Array, NullArray, RecordBatch, StringArray,
    TimestampMicrosecondArray, TimestampMillisecondArray, UInt64Array,
};
use parquet::arrow::ArrowWriter;
use parquet::file::properties::{WriterProperties, WriterPropertiesBuilder};
use serde_json::{Value, json};

use everygraph_fixtures::command::words;

use crate::ingest::graph_sections;
use crate::support::{dir, document, run, schema, stderr};

/// A Parquet file of `columns`, in groups of `group` rows, at `path` and its folders.
fn table(path: &Path, group: usize, columns: Vec<(&str, ArrayRef)>) {
    let properties = WriterProperties::builder().set_max_row_group_row_count(Some(group));
    written(path, properties, columns);
}

/// A Parquet file of `columns`, written as `properties` say, at `path` and its folders.
fn written(path: &Path, properties: WriterPropertiesBuilder, columns: Vec<(&str, ArrayRef)>) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let batch = RecordBatch::try_from_iter(columns).unwrap();
    let file = std::fs::File::create(path).unwrap();
    let mut writer = ArrowWriter::try_new(file, batch.schema(), Some(properties.build())).unwrap();
    writer.write(&batch).unwrap();
    writer.close().unwrap();
}

fn strings(values: impl Iterator<Item = String>) -> ArrayRef {
    Arc::new(StringArray::from_iter_values(values))
}

/// The two ends and the weight of row `i`: a few hubs, loops and repeated pairs.
fn row(i: u64) -> (u64, u64, f64) {
    let x = i.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 20;
    let source = if i.is_multiple_of(5) {
        x % 7
    } else {
        x % 9_000
    };
    (source, (x >> 16) % 9_000, (x % 1_000) as f64 / 8.0)
}

const DAYS: [&str; 3] = ["2026-03-01", "2026-03-02", "2026-03-10"];
const ROWS: u64 = 60_000;

/// The day of row `i`: the files of a folder are in the order of their days.
fn day(i: u64) -> usize {
    usize::try_from(i * 3 / ROWS).unwrap()
}

/// The rows of `range`, with the ends that `end` writes.
fn columns(
    range: std::ops::Range<u64>,
    end: impl Fn(Vec<u64>) -> ArrayRef,
) -> Vec<(&'static str, ArrayRef)> {
    let rows: Vec<_> = range.map(row).collect();
    let ends = |of: fn(&(u64, u64, f64)) -> u64| end(rows.iter().map(of).collect());
    let weights: Float64Array = rows.iter().map(|&(.., w)| Some(w)).collect();
    vec![
        ("from", ends(|r| r.0)),
        ("to", ends(|r| r.1)),
        ("value", Arc::new(weights)),
    ]
}

fn text_ends(ends: Vec<u64>) -> ArrayRef {
    strings(ends.into_iter().map(|n| format!("user_{n}")))
}

fn done(dir: &Path, args: &[&str]) -> Value {
    let out = run(dir, &[args, &["--json"]].concat());
    assert_eq!(out.status.code(), Some(0), "{args:?}: {}", stderr(&out));
    document(&out)
}

/// A folder in the style of Hive of the rows of [`row`], with what the programs that write one
/// leave beside its files, in `dir`.
fn dataset(dir: &Path) {
    for (at, day_of) in DAYS.iter().enumerate() {
        let (at, third) = (at as u64, ROWS / 3);
        let file = dir.join(format!("moves/day={day_of}/part-0.parquet"));
        table(
            &file,
            7_000,
            columns(at * third..(at + 1) * third, text_ends),
        );
    }
    std::fs::write(dir.join("moves/_SUCCESS"), "").unwrap();
    std::fs::write(dir.join("moves/_metadata.parquet"), "no table").unwrap();
    std::fs::write(dir.join("moves/day=2026-03-01/.part-0.parquet.crc"), "crc").unwrap();
    std::fs::write(dir.join("moves/README.md"), "notes").unwrap();
}

/// The graph of a table does not depend on the form it is in: as text, as one file of one row
/// group or of many, as a folder, as a pattern; nor on the threads and the budget. Each of the
/// budgets that a refusal names completes. Integers that are signed, as pandas, Polars and
/// `DuckDB` write them, give the same graph too, and the file says that they are.
#[test]
fn a_table_in_parquet_is_the_graph_of_its_rows_as_text() {
    let dir = dir("parquet", "forms");
    let end = |n: u64, of: bool| {
        if of {
            format!("user_{n}")
        } else {
            n.to_string()
        }
    };
    type Ends = fn(Vec<u64>) -> ArrayRef;
    let unsigned: Ends = |ends| Arc::new(UInt64Array::from(ends));
    let signed: Ends = |ends| {
        let ends = ends.into_iter().map(|end| i64::try_from(end).unwrap());
        Arc::new(Int64Array::from_iter_values(ends))
    };
    let kinds: [(bool, bool, Ends); 3] = [
        (true, false, text_ends),
        (false, false, unsigned),
        (false, true, signed),
    ];
    for (of_text, signed, ends) in kinds {
        // The type of the identifiers is in the header of their section, and nowhere else.
        let sections = |path: &str| {
            let mut sections = graph_sections(&dir.join(path));
            sections.retain(|(name, ..)| !signed || name != "ids.header");
            sections
        };
        let mut text = String::from("from,to,value,day\n");
        for i in 0..ROWS {
            let (source, target, weight) = row(i);
            let (source, target) = (end(source, of_text), end(target, of_text));
            let day = DAYS[day(i)];
            text.push_str(&format!("{source},{target},{weight},{day}\n"));
        }
        std::fs::write(dir.join("t.csv"), text).unwrap();
        for (name, group) in [("one.parquet", usize::MAX), ("many.parquet", 1_024)] {
            let mut columns = columns(0..ROWS, ends);
            columns.push(("day", strings((0..ROWS).map(|i| DAYS[day(i)].to_owned()))));
            table(&dir.join(name), group, columns);
        }
        done(&dir, &["ingest", "t.csv", "--weight", "value"]);
        let want = sections("t.eg");
        for file in ["one.parquet", "many.parquet"] {
            let args = ["ingest", file, "--weight", "value", "--out", "p.eg"];
            for threads in ["1", "8"] {
                let least = named(&dir, &[&args[..], &["--threads", threads]].concat());
                for memory in least.iter().map(String::as_str).chain(["2GB"]) {
                    let made =
                        completed(&dir, &[&args[..], &["--threads", threads]].concat(), memory);
                    assert_eq!(made["counts"]["rows"], ROWS, "{made}");
                    assert!(sections("p.eg") == want, "{file} on {threads} at {memory}");
                    std::fs::remove_file(dir.join("p.eg")).unwrap();
                }
            }
        }
        std::fs::remove_file(dir.join("t.eg")).unwrap();
        if of_text {
            dataset(&dir);
            let args = ["--weight", "value", "--time", "day"];
            done(&dir, &[&["ingest", "t.csv"], &args[..]].concat());
            let want = graph_sections(&dir.join("t.eg"));
            for input in [
                "moves",
                "moves/",
                "moves/day=*/*.parquet",
                "moves/**/part-?.parquet",
            ] {
                done(&dir, &[&["ingest", input], &args[..]].concat());
                assert!(graph_sections(&dir.join("moves.eg")) == want, "{input}");
                std::fs::remove_file(dir.join("moves.eg")).unwrap();
            }
            std::fs::remove_file(dir.join("t.eg")).unwrap();
        }
    }
}

/// The plan of a build counts what the pages declare before it reads them: a dictionary of long
/// identifiers, that short codes repeat, is refused before any work and not as it is read. The
/// first budget named is right, also for a dictionary too large to be read for the plan.
#[test]
fn a_dictionary_of_long_identifiers_is_in_the_plan() {
    for (name, distinct) in [("long", 90), ("longer", 3_600)] {
        let dir = dir("parquet", name);
        dictionary_in_the_plan(&dir, distinct);
    }
}

/// Builds the table of `distinct` identifiers of 12,000 bytes in each of the budgets named.
fn dictionary_in_the_plan(dir: &Path, distinct: u64) {
    let long = |ends: Vec<u64>| {
        let mut row = 0;
        strings(ends.into_iter().map(move |_| {
            row += 7;
            format!("{:012000}", row % distinct)
        }))
    };
    let properties = WriterProperties::builder().set_dictionary_page_size_limit(1 << 30);
    written(&dir.join("t.parquet"), properties, columns(0..12_000, long));
    let args = ["ingest", "t.parquet", "--threads", "4", "--out", "t.eg"];
    let budgets = named(dir, &args);
    assert!(!budgets.is_empty(), "{budgets:?}");
    let refused = stderr(&run(dir, &[&args[..], &["--memory", "1MB"]].concat()));
    let words = refused.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        words.contains(" for the Parquet pages in flight, "),
        "{refused}"
    );
    let plan = done(dir, &[&args[..], &["--dry-run"]].concat());
    schema::check("plan", &plan).unwrap_or_else(|e| panic!("{e}: {plan}"));
    let planned = &plan["detected"]["ids"]["distinct"];
    assert!(planned["value"].as_f64() >= Some(distinct as f64), "{plan}");
    for memory in budgets {
        let made = completed(dir, &args, &memory);
        assert_eq!(made["counts"]["nodes"], distinct, "{made}");
        std::fs::remove_file(dir.join("t.eg")).unwrap();
    }
}

/// The plan counts the identifiers of a table of many nodes with few edges, also where the scratch
/// that they are sorted in is held in memory.
#[cfg(target_os = "linux")]
#[test]
fn a_table_of_many_nodes_is_in_the_plan() {
    let dir = dir("parquet", "many-nodes");
    table(
        &dir.join("moves.parquet"),
        7_000,
        columns(0..1_000, text_ends),
    );
    // Each of 150,000 names four times, far apart.
    let name = |n: u64| format!("{:016x}-{n:032}", n.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    let nodes = (0..600_000_u64).map(|n| name(n * 7_919 % 150_000));
    table(
        &dir.join("many.parquet"),
        50_000,
        vec![("id", strings(nodes))],
    );
    let held = crate::ingest::InMemory::new("many-nodes");
    let scratch = held
        .iter()
        .map(|held| vec!["--temp-dir", held.0.to_str().unwrap()]);
    for scratch in std::iter::once(Vec::new()).chain(scratch) {
        let args = [
            "ingest",
            "moves.parquet",
            "--nodes",
            "many.parquet",
            "--out",
            "g.eg",
        ];
        let args = [&args[..], &["--threads", "2"], &scratch].concat();
        for memory in named(&dir, &args) {
            let made = completed(&dir, &args, &memory);
            assert!(made["counts"]["nodes"].as_u64() > Some(150_000), "{made}");
            std::fs::remove_file(dir.join("g.eg")).unwrap();
        }
    }
}

/// Bytes that are not UTF-8 are kept and counted, so that an export of the graph is refused as it
/// is after a text: two such names could be written as one.
#[test]
fn names_that_are_not_utf8_are_said_and_not_exported() {
    let dir = dir("parquet", "bytes");
    let names = |of: [&[u8]; 2]| Arc::new(BinaryArray::from_vec(of.to_vec())) as ArrayRef;
    let ends = vec![
        ("a", names([b"\xe9a", b"\xe8a"])),
        ("b", names([b"b", b"b"])),
    ];
    table(&dir.join("t.parquet"), 10, ends);
    let out = run(&dir, &["ingest", "t.parquet", "--out", "t.eg"]);
    assert!(
        stderr(&out).contains("names: 2 are not UTF-8\n"),
        "{}",
        stderr(&out)
    );
    let out = run(&dir, &["export", "t.eg", "--out", "again.csv"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(!dir.join("again.csv").exists());
}

/// The budgets that the refusal of `args` before any work names, as they are typed.
fn named(dir: &Path, args: &[&str]) -> Vec<String> {
    ways(&run(dir, &[args, &["--memory", "1MB", "--json"]].concat()))
}

/// What `args` make within `memory`, a budget that was named: a build is refused at most once
/// more at each of its two checkpoints, and that names another (`docs/ux-contract.md` P-22).
fn completed(dir: &Path, args: &[&str], memory: &str) -> Value {
    let mut memory = memory.to_owned();
    for _ in 0..2 {
        let out = run(dir, &[args, &["--memory", &memory, "--json"]].concat());
        if out.status.code() == Some(0) {
            return document(&out);
        }
        let text = stderr(&out)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(document(&out)["when"], "checkpoint", "{text}");
        assert!(text.contains(", now its "), "{text}");
        memory = ways(&out).remove(0);
    }
    done(dir, &[args, &["--memory", &memory]].concat())
}

/// The budgets that a refusal names.
fn ways(out: &Output) -> Vec<String> {
    assert_eq!(out.status.code(), Some(4), "{}", stderr(out));
    let refusal = document(out);
    schema::check("error", &refusal).unwrap_or_else(|e| panic!("{e}: {refusal}"));
    let ways = refusal["ways_forward"].as_array().unwrap().iter();
    let typed = ways.filter_map(|w| w["command"].as_str()?.strip_prefix("--memory "));
    typed.map(str::to_owned).collect()
}

/// Each identifier of a table of nodes is a node, also with no edge, and one that it repeats or
/// that an edge has is one node. It is a file, a folder or a pattern, as the edges are.
#[test]
fn a_table_of_nodes_gives_the_nodes_without_an_edge_too() {
    let dir = dir("parquet", "nodes");
    table(
        &dir.join("moves.parquet"),
        7_000,
        columns(0..ROWS, text_ends),
    );
    let people = |ids: std::ops::Range<u64>| {
        let country = strings(ids.clone().map(|_| "it".to_owned()));
        // Each twice.
        let ids = strings(ids.map(|n| format!("user_{}", n / 2)));
        vec![("country", country), ("address", ids)]
    };
    table(&dir.join("people/a.parquet"), 5_000, people(16_000..18_000));
    table(&dir.join("people/b.parquet"), 5_000, people(18_000..20_006));
    let alone = done(&dir, &["ingest", "moves.parquet", "--out", "alone.eg"]);
    let nodes = |made: &Value| made["counts"]["nodes"].as_u64().unwrap();
    assert_eq!(nodes(&alone), 9_000, "{alone}");
    let args = |nodes| {
        [
            "ingest",
            "moves.parquet",
            "--nodes",
            nodes,
            "--node-id",
            "address",
        ]
    };
    let mut made = Vec::new();
    for people in ["people", "people/?.parquet"] {
        let of_all = done(
            &dir,
            &[&args(people)[..], &["--overwrite", "--out", "g.eg"]].concat(),
        );
        assert_eq!(nodes(&of_all), 10_003, "{of_all}");
        assert_eq!(of_all["counts"]["isolates"], 1_003, "{of_all}");
        assert_eq!(of_all["counts"]["edges"], alone["counts"]["edges"]);
        made.push(graph_sections(&dir.join("g.eg")));
    }
    assert!(made[0] == made[1]);
    // Half of them.
    let half = done(
        &dir,
        &[
            &args("people/a.parquet")[..],
            &["--overwrite", "--out", "g.eg"],
        ]
        .concat(),
    );
    assert_eq!(nodes(&half), 9_000, "{half}");
    // The nodes come first, in their order, then those that only an edge has.
    let ranks = done(&dir, &["run", "degrees", "g.eg", "--out", "d.csv"]);
    assert_eq!(ranks["error"], Value::Null, "{ranks}");
    let degrees = std::fs::read_to_string(dir.join("d.csv")).unwrap();
    let first = |line: &str| line.split(',').next().unwrap().to_owned();
    let order: Vec<String> = degrees.lines().skip(1).map(first).collect();
    assert_eq!(order.len(), 9_000);
    assert_eq!(order[..2], ["user_8000", "user_8001"]);
    assert_eq!(order[999], "user_8999");
    assert_eq!(order[1_000], format!("user_{}", row(0).0));

    let plan = done(
        &dir,
        &[&args("people")[..], &["--dry-run", "--out", "x.eg"]].concat(),
    );
    schema::check("plan", &plan).unwrap_or_else(|e| panic!("{e}: {plan}"));
    let input = &plan["input"];
    assert_eq!(input["format"], "parquet", "{plan}");
    assert_eq!(input["files"], 1, "{plan}");
    let bytes = std::fs::metadata(dir.join("moves.parquet")).unwrap().len();
    assert_eq!(input["bytes"], bytes, "without those of the nodes: {plan}");
    let people = json!({"path": "people", "rows": 4_006, "column": "address"});
    assert_eq!(input["nodes"], people, "{plan}");
    assert_eq!(input["rows"]["basis"], "exact", "{plan}");
    assert_eq!(plan["parameters"]["node_id"], "address", "{plan}");
}

/// A graph is that of the files it was read from: the same call opens it, and one with a file
/// more, a file changed or other nodes finds another graph in its place.
#[test]
fn a_dataset_with_other_files_is_another_input() {
    let dir = dir("parquet", "changed");
    dataset(&dir);
    let people = dir.join("people.parquet");
    table(&people, 100, vec![("id", text_ends(vec![1, 2, 3]))]);
    let ingest = |args: &[&str]| run(&dir, &[&["ingest", "moves"], args].concat());
    let nodes = ["--nodes", "people.parquet"];
    assert_eq!(ingest(&nodes).status.code(), Some(0));
    let again = ingest(&nodes);
    assert_eq!(again.status.code(), Some(0));
    assert!(
        stderr(&again).contains("moves.eg is up to date with moves"),
        "{}",
        stderr(&again)
    );

    let refused = |args: &[&str], what: &str| {
        let out = ingest(args);
        assert_eq!(out.status.code(), Some(1), "{what}: {}", stderr(&out));
    };
    refused(&[], "without the nodes");
    table(&people, 100, vec![("id", text_ends(vec![1, 2, 4]))]);
    refused(&nodes, "a node of another name");
    // Two columns of one name are told apart by their positions.
    let twice = dir.join("twice.parquet");
    let ids = |first: u64| ("id", text_ends(vec![first, first + 1]));
    table(&twice, 100, vec![ids(20_000), ids(30_000)]);
    let of = |column| {
        [
            "--nodes",
            "twice.parquet",
            "--node-id",
            column,
            "--out",
            "k.eg",
        ]
    };
    assert_eq!(ingest(&of("1")).status.code(), Some(0));
    assert_eq!(ingest(&of("1")).status.code(), Some(0));
    refused(&of("2"), "the other column of nodes");
    table(&people, 100, vec![("id", text_ends(vec![1, 2, 3]))]);
    // The same file in a folder of another day, which only a time that is read tells apart.
    let part = "part-0.parquet";
    let days = ["moves/day=2026-03-01", "apart/day=2026-03-05"].map(|day| dir.join(day));
    std::fs::create_dir_all(&days[1]).unwrap();
    std::fs::copy(days[0].join(part), days[1].join(part)).unwrap();
    let modified = std::fs::metadata(days[0].join(part)).unwrap().modified();
    let copy = std::fs::File::options()
        .write(true)
        .open(days[1].join(part));
    copy.unwrap().set_modified(modified.unwrap()).unwrap();
    for (time, status) in [(&[][..], 0), (&["--time", "day"], 1)] {
        let of = |day: &Path| {
            let out = format!("time{}.eg", time.len());
            let args = ["ingest", day.to_str().unwrap(), "--out", &out];
            run(&dir, &[&args[..], time].concat()).status.code()
        };
        let made = [&days[0], &days[0], &days[1]].map(|day| of(&day.join(part)));
        assert_eq!(made, [Some(0), Some(0), Some(status)], "{time:?}");
    }
    let more = dir.join("moves/day=2026-03-11/part-0.parquet");
    table(&more, 100, columns(0..10, text_ends));
    refused(&nodes, "a file more");
}

/// What cannot be read as a table is refused with the file and the column that are wrong and what
/// to do, on both streams, and nothing is written.
#[test]
fn what_is_no_table_of_edges_in_parquet_is_refused_with_its_way() {
    let dir = dir("parquet", "refused");
    let ints = |values: Vec<Option<i64>>| Arc::new(Int64Array::from(values)) as ArrayRef;
    let some = || ints(vec![Some(1), Some(2), Some(3)]);
    let of_text = || strings(["a", "b", "c"].map(str::to_owned).into_iter());
    let floats = || Arc::new(Float64Array::from(vec![1.5, 2.0, 3.0])) as ArrayRef;
    let file = |name: &str, columns| table(&dir.join(name), 2, columns);
    file("float.parquet", vec![("from", floats()), ("to", some())]);
    file(
        "null.parquet",
        vec![("from", some()), ("to", ints(vec![Some(1), None, None]))],
    );
    file("mixed.parquet", vec![("from", some()), ("to", of_text())]);
    file(
        "ints.parquet",
        vec![("from", some()), ("to", some()), ("at", floats())],
    );
    file("many/a.parquet", vec![("from", some()), ("to", some())]);
    file(
        "many/b.parquet",
        vec![("from", of_text()), ("to", of_text())],
    );
    file(
        "day=today/a.parquet",
        vec![("from", some()), ("to", some())],
    );
    file("names.parquet", vec![("name", of_text())]);
    file(
        "twice.parquet",
        vec![("a", some()), ("x", some()), ("x", some())],
    );
    let times: [ArrayRef; 2] = [
        Arc::new(TimestampMillisecondArray::from(vec![1, 2, 3])),
        Arc::new(TimestampMicrosecondArray::from(vec![1, 2, 3])),
    ];
    for (name, times) in ["times/a.parquet", "times/b.parquet"].iter().zip(times) {
        file(name, vec![("from", some()), ("to", some()), ("at", times)]);
    }
    file(
        "none.parquet",
        vec![("id", ints(vec![Some(1), None, None]))],
    );
    std::fs::create_dir(dir.join("empty")).unwrap();
    std::fs::write(dir.join("text.csv"), "from,to\n1,2\n").unwrap();
    std::fs::write(dir.join("cut.parquet"), "PAR1 no footer").unwrap();
    std::fs::write(dir.join("text.parquet"), "1 2\n2 3\n").unwrap();
    std::fs::create_dir(dir.join("texts")).unwrap();
    for name in ["a.csv", "b.csv"] {
        std::fs::write(dir.join("texts").join(name), "from,to\n1,2\n2,3\n").unwrap();
    }
    let before = std::fs::read_dir(&dir).unwrap().count();
    let cases: &[(&[&str], &str, &str)] = &[
        (
            &["float.parquet"],
            "from is DOUBLE, which cannot be a source",
            r#"df["from"] = df["from"].astype("Int64") in pandas"#,
        ),
        (&["null.parquet"], "2 rows are not valid", "--skip-invalid"),
        (
            &["mixed.parquet"],
            "identifiers have one type",
            "write the two columns with one type",
        ),
        (
            &["ints.parquet", "--ids", "string"],
            "from is INT64",
            "leave out --ids string",
        ),
        (
            &["ints.parquet", "--time", "at"],
            "at has numbers with a fraction",
            "--time-unit s",
        ),
        (
            &["ints.parquet", "--weight", "x"],
            "it has no column named x",
            "from, to, at",
        ),
        (
            &["ints.parquet", "--weight", "9"],
            "there is no column 9",
            "",
        ),
        (
            &["many"],
            "Cannot read many/b.parquet: ",
            "give that column one type in all the files",
        ),
        (
            &["times", "--time", "at"],
            "at is INT64 (timestamp in us), and INT64 (timestamp in ms) in the first file",
            "give that column one type in all the files",
        ),
        (
            &["twice.parquet", "--source", "x"],
            "it has more than one column named x",
            "Columns 2 and 3 have that name. Ways forward: --source 2 the first of them \
             --source 3 the second",
        ),
        (
            &["ints.parquet", "--nodes", "names.parquet", "--node-id", "5"],
            "Cannot read names.parquet: it has 1 column, so there is no column 5",
            "leave out --node-id 5",
        ),
        (
            &["ints.parquet", "--nodes", "none.parquet"],
            "Cannot read none.parquet: 2 rows are not valid",
            "--skip-invalid",
        ),
        (
            &["day=*/*", "--time", "day"],
            "the folder day=today is not a time",
            "that folder",
        ),
        (
            &["empty"],
            "Cannot read empty: it has no Parquet file",
            ".parquet",
        ),
        (
            &["no/*.parquet"],
            "No file matches no/*.parquet.",
            "check the pattern",
        ),
        (
            &["text.csv", "--nodes", "names.parquet"],
            "Cannot read names.parquet as a table",
            "Parquet",
        ),
        (
            &["ints.parquet", "--nodes", "text.csv"],
            "Cannot read text.csv as a table of",
            "Parquet",
        ),
        (
            &["ints.parquet", "--nodes", "names.parquet"],
            "identifiers have one type",
            "",
        ),
        (
            &["cut.parquet"],
            "it is not a valid Parquet file",
            "write it again",
        ),
        (
            &["text.parquet"],
            "Cannot read text.parquet: it is not a Parquet file",
            "write it as Parquet",
        ),
        // Two texts in a folder, whose files are read as Parquet.
        (
            &["texts/*"],
            "Cannot read texts/a.csv: it is not a Parquet file",
            "write it as Parquet",
        ),
    ];
    for &(args, what, way) in cases {
        let out = run(&dir, &[&["ingest"], args, &["--json"]].concat());
        let (status, class) = match what {
            "it is not a valid Parquet file" => (5, "CorruptFile"),
            _ => (3, "InvalidInput"),
        };
        assert_eq!(
            out.status.code(),
            Some(status),
            "{args:?}: {}",
            stderr(&out)
        );
        let refusal = document(&out);
        schema::check("error", &refusal).unwrap_or_else(|e| panic!("{e}: {refusal}"));
        assert_eq!(refusal["error"], class, "{refusal}");
        let message = refusal["message"].as_str().unwrap().replace('\\', "/");
        assert!(message.contains(what), "{args:?}: {message}");
        let text = stderr(&out)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        assert!(text.contains(way), "{args:?}: {text}");
        assert!(text.ends_with("Nothing was written."), "{text}");
    }
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), before);

    let refusal = document(&run(&dir, &["ingest", "null.parquet", "--json"]));
    let problem =
        |row| json!({"file": "null.parquet", "row": row, "problem": "to is null", "column": "to"});
    assert_eq!(
        refusal["problems"],
        json!([problem(2), problem(3)]),
        "{refusal}"
    );
    assert_eq!(refusal["rows_checked"], 3, "{refusal}");
    let skipped = done(
        &dir,
        &["ingest", "null.parquet", "--skip-invalid", "--out", "n.eg"],
    );
    assert_eq!(skipped["dropped"]["rejected"], 2, "{skipped}");
    // The rows are those of edges, whatever is left out of the nodes.
    let nodes = ["--nodes", "none.parquet", "--skip-invalid", "--out", "m.eg"];
    let skipped = done(&dir, &[&["ingest", "ints.parquet"], &nodes[..]].concat());
    assert_eq!(skipped["counts"]["rows"], 3, "{skipped}");
    assert_eq!(skipped["dropped"]["rejected"], 2, "{skipped}");

    // The first bytes say what a file is, whatever its name.
    std::fs::copy(dir.join("ints.parquet"), dir.join("edges.bin")).unwrap();
    done(&dir, &["ingest", "edges.bin"]);
    // A text whose first identifier starts with those bytes is text.
    std::fs::write(dir.join("par.txt"), "PAR1 b\nb c\n").unwrap();
    done(&dir, &["ingest", "par.txt"]);
}

/// The numbers of one type are integers in the table and those of the other are text: an export
/// to CSV names the option that reads both back.
#[test]
fn an_export_of_two_types_with_two_kinds_of_identifiers_reads_back() {
    let dir = dir("parquet", "two-types");
    let films = strings(["1", "2", "2"].map(str::to_owned).into_iter());
    let users: ArrayRef = Arc::new(Int64Array::from(vec![1, 1, 2]));
    table(
        &dir.join("t.parquet"),
        10,
        vec![("user", users), ("film", films)],
    );
    let ok = |args: &[&str]| {
        let out = run(&dir, args);
        assert_eq!(out.status.code(), Some(0), "{args:?}: {}", stderr(&out));
        stderr(&out)
    };
    let types = ["--node-types", "user,film"];
    ok(&[&["ingest", "t.parquet", "--out", "g.eg"][..], &types].concat());
    let said = ok(&["export", "g.eg", "--out", "e.csv"]);
    let (_, next) = said.split_once("everygraph ingest e.csv").expect(&said);
    let options = words(next.lines().next().unwrap());
    let options: Vec<&str> = options.iter().map(String::as_str).collect();
    assert_eq!(options, ["--undirected", "--ids", "string"]);
    ok(&[&["ingest", "e.csv", "--out", "again.eg"][..], &options].concat());
    ok(&["export", "again.eg", "--out", "again.csv"]);
    // The film comes first in the second: the types are in the order of their names.
    let read = |name: &str, [a, b]: [usize; 2]| {
        let text = std::fs::read_to_string(dir.join(name)).unwrap();
        let rows = text.lines().skip(1).map(|line| {
            let fields: Vec<_> = line.split(',').collect();
            [a, a + 1, b, b + 1].map(|at| fields[at].to_owned())
        });
        rows.collect::<std::collections::BTreeSet<_>>()
    };
    assert_eq!(read("again.csv", [2, 0]), read("e.csv", [0, 2]));
}

/// A column without a name is never passed over for its type: where it is before an end, the file
/// is refused with the option of each pair that the types make a graph of. It is an end only where
/// two columns are all that is left. Two names that say a direction decide before that. The source
/// of truth is the ends of each table.
#[test]
fn a_column_without_a_name_in_parquet_is_refused_with_the_pairs() {
    let dir = dir("parquet", "nameless");
    let names = |first: u64| text_ends(vec![first, first + 1]);
    let integers = |first: u64| -> ArrayRef { Arc::new(UInt64Array::from(vec![first, first + 1])) };
    let ends = |name: &str, columns, options: &[&str]| {
        table(&dir.join("t.parquet"), 100, columns);
        let args = [&["ingest", "t.parquet", "--out", name], options].concat();
        let out = run(&dir, &args);
        if out.status.code() != Some(0) {
            assert_eq!(out.status.code(), Some(3), "{}", stderr(&out));
            let said = stderr(&out);
            let ways = said.split_once("Ways forward:\n").unwrap().1;
            let ways = ways.lines().take_while(|line| !line.is_empty());
            return Err(ways.map(|way| way.trim().to_owned()).collect::<Vec<_>>());
        }
        let said = stderr(&out);
        let columns = said
            .split_once("  columns   ")
            .unwrap()
            .1
            .lines()
            .next()
            .unwrap();
        let ends: Vec<_> = columns.split(" | ").take(2).collect();
        Ok(ends
            .join(" ")
            .replace(" -> source", "")
            .replace(" -> target", ""))
    };
    let refused = |[no_end, end]: [&str; 2]| -> Vec<String> {
        let name = "name the two columns of an edge with --source and --target";
        [no_end, end, name].map(str::to_owned).into()
    };
    let [after, first] = ["--source 2 --target 3", "--source 1 --target 2"];
    let rows = format!("{after}   if column 1 numbers or names the rows");
    let first_end = format!("{first}   if column 1 has nodes");
    let index = || {
        vec![
            ("Unnamed: 0", integers(0)),
            ("who", names(3)),
            ("whom", names(5)),
        ]
    };
    // The index of pandas is of another type than the ends: one pair is left.
    let options: Vec<_> = after.split(' ').collect();
    assert_eq!(
        ends("index.eg", index(), &[]).unwrap_err(),
        [
            &rows,
            "name the two columns of an edge with --source and --target"
        ]
    );
    assert_eq!(ends("index.eg", index(), &options).unwrap(), "who whom");
    // Names in it, or integers before ends of integers: it may be an end.
    let texts = vec![
        ("Unnamed: 0", names(1)),
        ("friend", names(3)),
        ("note", names(5)),
    ];
    assert_eq!(
        ends("texts.eg", texts, &[]).unwrap_err(),
        refused([&rows, &first_end])
    );
    let all = || {
        vec![
            ("Unnamed: 0", integers(0)),
            ("who", integers(3)),
            ("whom", integers(5)),
        ]
    };
    assert_eq!(
        ends("all.eg", all(), &[]).unwrap_err(),
        refused([&rows, &first_end])
    );
    assert_eq!(ends("all.eg", all(), &options).unwrap(), "who whom");
    // After a name, its values say nothing. A pair of two types is no graph, and has no option.
    let between = |of: ArrayRef| vec![("who", names(1)), ("", of), ("whom", names(5))];
    let [no_end, end] = [
        "--source 1 --target 3   if column 2 has no nodes",
        "--source 1 --target 2   if column 2 has nodes",
    ];
    assert_eq!(
        ends("between.eg", between(names(3)), &[]).unwrap_err(),
        refused([no_end, end])
    );
    assert_eq!(
        ends("count.eg", between(integers(0)), &[]).unwrap_err(),
        [
            no_end,
            "name the two columns of an edge with --source and --target"
        ]
    );
    // So do those of a type that no identifier has: no value, or numbers with a fraction, which
    // pandas writes for integers when one is missing.
    let none: ArrayRef = Arc::new(NullArray::new(2));
    let fractions = || -> ArrayRef { Arc::new(Float64Array::from(vec![0.5, 1.5])) };
    for (n, of) in [none, fractions()].into_iter().enumerate() {
        assert_eq!(
            ends(&format!("passed{n}.eg"), between(of), &[]).unwrap_err(),
            [
                no_end,
                "name the two columns of an edge with --source and --target"
            ]
        );
    }
    let missing: ArrayRef = Arc::new(Float64Array::from(vec![Some(7.0), None]));
    let buyers = vec![
        ("buyer", integers(1)),
        ("Unnamed: 1", missing),
        ("amount", integers(5)),
    ];
    assert_eq!(
        ends("missing.eg", buyers, &[]).unwrap_err(),
        [
            "--source 1 --target 3   if column 3 has nodes and column 2 has none",
            "name the two columns of an edge with --source and --target"
        ]
    );
    // Two names that say a direction are the ends, whatever is before them.
    let directed = vec![
        ("Unnamed: 0", integers(7)),
        ("source", names(3)),
        ("target", names(5)),
    ];
    assert_eq!(ends("directed.eg", directed, &[]).unwrap(), "source target");
    // One that has a name is never passed over: the file is refused for the type of `score`, as
    // it is without the column that has no name.
    let scored = |index: Option<ArrayRef>| {
        let named = [
            ("who", names(1)),
            ("score", fractions()),
            ("whom", names(5)),
        ];
        let index = index.map(|index| ("Unnamed: 0", index));
        index.into_iter().chain(named).collect::<Vec<_>>()
    };
    let of_type = ends("named.eg", scored(None), &[]).unwrap_err();
    assert!(of_type[0].contains("score"), "{of_type:?}");
    assert_eq!(
        ends("scored.eg", scored(Some(integers(0))), &[]).unwrap_err(),
        of_type
    );
    // It is an end where the two are the only columns that are left. With one more, each pair of
    // the three may be the ends, and each option says all that it counts on.
    let only = vec![("Unnamed: 0", names(1)), ("friend", names(3))];
    assert_eq!(ends("only.eg", only, &[]).unwrap(), "Unnamed: 0 friend");
    let two = vec![
        ("Unnamed: 1", integers(0)),
        ("Unnamed: 0", integers(3)),
        ("whom", integers(5)),
    ];
    assert_eq!(
        ends("two.eg", two, &[]).unwrap_err(),
        [
            "--source 1 --target 3   if column 1 has nodes and column 2 has none",
            "--source 1 --target 2   if columns 1 and 2 have nodes",
            "--source 2 --target 3   if column 2 has nodes and column 1 has none",
            "name the two columns of an edge with --source and --target",
        ]
    );
}
