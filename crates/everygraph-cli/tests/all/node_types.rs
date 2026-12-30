// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A table of two types of node, on the command line: the names that go in, and the names that
//! come out (`docs/api-sketch.md` § 2.2).

#![forbid(unsafe_code)]

use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use arrow_array::{ArrayRef, Int64Array, RecordBatch, StringArray};
use everygraph_core::{ByteSource, MemorySource};
use everygraph_fixtures::command::words;
use everygraph_format::container::{Container, Kind, Writer};
use everygraph_ingest::build::TYPE_COLUMNS;
use everygraph_kernels::operation::{Param, Shape, Type};
use everygraph_kernels::result::{Domain, ResultColumnType};
use flate2::Compression;
use flate2::write::GzEncoder;
use parquet::arrow::ArrowWriter;
use serde_json::{Value, json};

use crate::support::{dir, document, in_terminal, quoted, run, stderr, stdout};

const RATINGS: &str = "user,film\n1,1\n1,2\n2,2\n3,1\n";
const TYPES: [&str; 2] = ["--node-types", "user,film"];

/// The graph `g.eg` of `text`, read with `options`, in its own directory.
fn graph(name: &str, text: &str, options: &[&str]) -> PathBuf {
    let dir = dir("node-types", name);
    fs::write(dir.join("t.csv"), text).unwrap();
    let out = run(
        &dir,
        &[&["ingest", "t.csv", "--out", "g.eg"], options].concat(),
    );
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    dir
}

/// The edges of `g.eg` as an export writes them: the type and the name of each end.
fn edges(dir: &Path) -> Vec<String> {
    let out = run(dir, &["export", "g.eg", "--out", "e.csv", "--overwrite"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let text = fs::read_to_string(dir.join("e.csv")).unwrap();
    let mut rows: Vec<String> = text.lines().skip(1).map(str::to_owned).collect();
    rows.sort();
    rows
}

/// Users and films that both count from 1 are nodes of their own, and no row is a loop; from a
/// text and from the same text in gzip. `info` counts each type.
#[test]
fn two_types_that_share_their_numbers_are_two_sets_of_nodes() {
    let dir = graph("ratings", RATINGS, &TYPES);
    let expected = [
        "user,1,film,1",
        "user,1,film,2",
        "user,2,film,2",
        "user,3,film,1",
    ];
    assert_eq!(edges(&dir), expected);
    let info = document(&run(&dir, &["info", "g.eg", "--json"]));
    let graph = &info["graph"];
    assert_eq!((&graph["nodes"], &graph["edges"]), (&json!(5), &json!(4)));
    assert_eq!(info["build"]["dropped"]["self_loops"], 0);
    let types = graph["node_types"].as_array().unwrap();
    let types: Vec<_> = types.iter().map(|of| (&of["name"], &of["nodes"])).collect();
    assert_eq!(
        types,
        [(&json!("user"), &json!(3)), (&json!("film"), &json!(2))]
    );
    let said = stdout(&run(&dir, &["info", "g.eg"]));
    assert!(said.contains("5 | 3 user, 2 film"), "{said}");

    let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
    gz.write_all(RATINGS.as_bytes()).unwrap();
    fs::write(dir.join("t.csv.gz"), gz.finish().unwrap()).unwrap();
    let args = ["ingest", "t.csv.gz", "--out", "g.eg", "--overwrite"];
    let out = run(&dir, &[&args[..], &TYPES].concat());
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(edges(&dir), expected);
    // The one set of today, and what the summary says of it.
    let out = run(&dir, &["ingest", "t.csv", "--out", "one.eg"]);
    let said = stdout(&out) + &stderr(&out);
    let option = format!("--node-types {}", quoted("user,film"));
    assert!(said.contains(&option), "{said}");
}

/// A file of KONECT that says `% bip` has two types with no option: the 5 women and the 5 events
/// of this table keep their numbers. The option names them.
#[test]
fn a_file_of_konect_with_two_types_is_read_with_no_option() {
    let rows = "1 1\n1 2\n1 3\n2 1\n2 2\n2 4\n3 2\n3 3\n3 4\n4 1\n4 5\n5 3\n5 4\n5 5\n";
    let text = format!("% bip unweighted\n% 14 5 5\n{rows}");
    for (name, options, types) in [
        ("konect", &[][..], ["left", "right"]),
        (
            "konect-named",
            &["--node-types", "woman,event"],
            ["woman", "event"],
        ),
    ] {
        let dir = graph(name, &text, options);
        let info = document(&run(&dir, &["info", "g.eg", "--json"]));
        assert_eq!(
            (&info["graph"]["nodes"], &info["graph"]["edges"]),
            (&json!(10), &json!(14))
        );
        for (k, of) in types.iter().enumerate() {
            let found = &info["graph"]["node_types"][k];
            assert_eq!((&found["name"], &found["nodes"]), (&json!(of), &json!(5)));
        }
        let [left, right] = types;
        let mut expected: Vec<String> = (rows.lines())
            .map(|row| {
                let (a, b) = row.split_once(' ').unwrap();
                format!("{left},{a},{right},{b}")
            })
            .collect();
        expected.sort();
        assert_eq!(edges(&dir), expected);
    }
}

/// A table on a terminal is 80 columns wide at the most, also with a long name of a type.
#[test]
fn a_long_name_of_a_type_is_shortened_as_an_identifier_is() {
    let long = "member_of_the_national_library_of_the_city_of_rome";
    let types = format!("{long},film");
    let node = "0x28c6c06298d514db089934071355e5743bf21d60";
    let dir = graph("long", &format!("{node},1\n"), &["--node-types", &types]);
    for (asked, first) in [
        (&["run", "pagerank", "g.eg", "--top", "2"][..], "node_type"),
        // A row that names two nodes.
        (&["query", "edges-between", "g.eg", node, "1"], "source"),
    ] {
        let Some(shown) = in_terminal(&dir, asked, &[("TERM", "dumb")]) else {
            return;
        };
        let (_, table) = shown.split_once(first).expect(&shown);
        assert!(table.contains("member") && !table.contains(long), "{table}");
        assert!(table.contains("film") && table.contains("1d60"), "{table}");
        assert!(
            table.lines().all(|line| line.chars().count() <= 80),
            "{table}"
        );
    }
}

/// A header that a person wrote under `% bip` is no edge, and gives the types where they have its
/// names. Two types that are numbers are no names of the columns of a row.
#[test]
fn the_first_line_is_a_header_or_a_row_beside_two_types() {
    for (name, text, options, expected) in [
        (
            "bip-header",
            "% bip\nfilm user\n1 2\n2 3\n",
            &[][..],
            ["left,1,right,2", "left,2,right,3"],
        ),
        (
            "bip-types",
            "% bip\nfilm user\n1 2\n2 3\n",
            &["--node-types", "user,film"],
            ["user,2,film,1", "user,3,film,2"],
        ),
        (
            "numbers",
            "1,2,5\n3,4,6\n",
            &["--node-types", "1,2"],
            ["1,1,2,2", "1,3,2,4"],
        ),
    ] {
        assert_eq!(edges(&graph(name, text, options)), expected, "{name}");
    }
}

/// An identifier that two types have is refused with both ways, one that one type has is that
/// node, and a type or an identifier that is not there is an unknown node. Without types the
/// same text is an identifier.
#[test]
fn a_node_is_named_with_its_type_where_two_have_its_identifier() {
    let dir = graph("names", RATINGS, &TYPES);
    let bfs = |node: &str| run(&dir, &["run", "bfs", "g.eg", node, "--json"]);
    let start = |node: &str| {
        let out = bfs(node);
        assert_eq!(out.status.code(), Some(0), "{node}: {}", stderr(&out));
        let document = document(&out);
        let rows = document["rows"].as_array().unwrap().clone();
        rows.into_iter().find(|row| row[2] == 0).unwrap()
    };
    let out = run(&dir, &["run", "bfs", "g.eg", "1"]);
    let said = stderr(&out);
    assert_eq!(out.status.code(), Some(2), "{said}");
    for part in [
        "g.eg has a user 1 and a film 1.",
        "    everygraph run bfs g.eg user:1",
        "    everygraph run bfs g.eg film:1",
    ] {
        assert!(said.contains(part), "{said}");
    }
    // The graph file has the name of the node.
    std::fs::copy(dir.join("g.eg"), dir.join("1")).unwrap();
    let said = stderr(&run(&dir, &["run", "bfs", "1", "1"]));
    assert!(said.contains("    everygraph run bfs 1 film:1"), "{said}");
    // A film whose name has the form of a user.
    let other = graph("form", "user,film\nanna,user:7\nanna,Alien\n", &TYPES);
    let out = run(&other, &["run", "bfs", "g.eg", "user:7"]);
    let said = stderr(&out);
    assert_eq!(out.status.code(), Some(2), "{said}");
    for part in [
        "g.eg has a film user:7.",
        "    everygraph run bfs g.eg film:user:7",
    ] {
        assert!(said.contains(part), "{said}");
    }
    // With the options of the call, of which one has the same value.
    let asked = ["--top", "1", "--dry-run", "1", "--memory", "1GB"];
    let out = run(&dir, &[&["run", "bfs", "g.eg"][..], &asked].concat());
    let said = stderr(&out);
    let way = "    everygraph run bfs g.eg --top 1 --dry-run film:1 --memory 1GB";
    assert!(said.contains(way), "{said}");
    assert_eq!(
        start("film:1").as_array().unwrap()[..2],
        [json!("film"), json!(1)]
    );
    assert_eq!(
        start("user:1").as_array().unwrap()[..2],
        [json!("user"), json!(1)]
    );
    assert_eq!(
        start("3").as_array().unwrap()[..2],
        [json!("user"), json!(3)]
    );
    for unknown in ["film:9", "actor:1", "9"] {
        let out = bfs(unknown);
        assert_eq!(out.status.code(), Some(6), "{unknown}: {}", stderr(&out));
    }
    let plain = graph("plain", "a,b\nfilm:1,x\n", &[]);
    let out = run(&plain, &["run", "bfs", "g.eg", "film:1", "--json"]);
    let row = &document(&out)["rows"][0];
    assert_eq!(row[0], "film:1");
}

/// Of two types, one with integers and one with text, each keeps its own: `007` is a name and
/// not 7, and the column `node` is text.
#[test]
fn two_types_keep_identifiers_of_their_own_type() {
    let dir = graph("mixed", "user,film\n1,007\n2,7\n1,7\n", &TYPES);
    let info = document(&run(&dir, &["info", "g.eg", "--json"]));
    let types = &info["graph"]["node_types"];
    assert_ne!(types[0]["ids"], types[1]["ids"], "{types}");
    assert_eq!(
        edges(&dir),
        ["user,1,film,007", "user,1,film,7", "user,2,film,7"]
    );
    let out = run(&dir, &["run", "degrees", "g.eg", "--out", "d.json"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let rows: Vec<Value> = serde_json::from_slice(&fs::read(dir.join("d.json")).unwrap()).unwrap();
    assert_eq!(rows.len(), 4);
    assert!(rows.iter().all(|row| row["node"].is_string()), "{rows:?}");
}

/// Where both names are those of columns, these are the ends, in the order of the names, also
/// between blanks, where a line of words is else a row. A direction that the names of the header say
/// stays. A name of the other end's column is refused, with the option that is right.
#[test]
fn the_types_are_those_of_the_columns_of_their_names() {
    let ends = |name: &str, text: &str, options: &[&str]| {
        let dir = dir("node-types", name);
        fs::write(dir.join("t.csv"), text).unwrap();
        let out = run(
            &dir,
            &[&["ingest", "t.csv", "--out", "g.eg"], options].concat(),
        );
        let said = stderr(&out);
        if out.status.code() != Some(0) {
            assert_eq!(out.status.code(), Some(2), "{said}");
            let ways = said.split_once("Ways forward:\n").unwrap().1;
            return Err(ways.lines().next().unwrap().trim().to_owned());
        }
        let is_directed = said.contains("directed (from the column names");
        Ok((edges(&dir), is_directed))
    };
    let films = "film,user,rating\n1,7,5\n2,7,4\n";
    let from_user = vec!["user,7,film,1".to_owned(), "user,7,film,2".to_owned()];
    let from_film = vec!["film,1,user,7".to_owned(), "film,2,user,7".to_owned()];
    let types = |names| ["--node-types", names];
    let read = |name, text, names| ends(name, text, &types(names)).unwrap().0;
    assert_eq!(read("columns-0", films, "user,film"), from_user);
    assert_eq!(read("columns-1", films, "film,user"), from_film);
    let blanks = films.replace(',', " ");
    assert_eq!(read("columns-2", &blanks, "user,film"), from_user);
    // Neither, or one that is of its own end: by position.
    for (name, names) in [("columns-3", "person,item"), ("columns-4", "Film,item")] {
        let [source, target] = names.split_once(',').map(<[_; 2]>::from).unwrap();
        let expected = [1, 2].map(|film| format!("{source},{film},{target},7"));
        assert_eq!(read(name, films, names), expected);
    }
    assert_eq!(
        ends("columns-5", "payer,payee\n1,7\n", &types("payee,payer")).unwrap(),
        (vec!["payer,1,payee,7".to_owned()], true)
    );
    let given = |names, end| [&types(names)[..], end].concat();
    let source_film = given("film,user", &["--source", "film"]);
    assert_eq!(ends("columns-6", films, &source_film).unwrap().0, from_film);
    for (at, asked, way) in [
        (7, given("user,movie", &[]), "movie,user"),
        (8, given("movie,film", &[]), "film,movie"),
        (9, given("user,film", &["--source", "film"]), "film,user"),
        (10, given("user,film", &["--target", "user"]), "film,user"),
    ] {
        let refused = ends(&format!("columns-{at}"), films, &asked).unwrap_err();
        assert_eq!(refused, format!("--node-types {}", quoted(way)));
    }
    // The name of a column that is no end: that of another role is refused, and no way forward has
    // it.
    let other = |names: [&str; 2], role: [&str; 2]| {
        let text = "film,user,when,day\n1,7,5,2\n2,7,4,2\n";
        let options = ["--node-types", names[0], role[0], role[1]];
        let refused = ends(&format!("columns-{}-{}", role[0], names[0]), text, &options);
        assert_eq!(
            refused.unwrap_err(),
            format!("--node-types {}", quoted(names[1]))
        );
    };
    for role in ["--time", "--weight"] {
        other(["film,When", "film,user"], [role, "when"]);
        other(["movie,when", "movie,user"], [role, "when"]);
        other(["when,film", "film,user"], [role, "when"]);
    }
    other(["day,film", "film,user"], ["--source", "film"]);
}

/// A type with the name of a column that is no end is refused, unless its own end is asked for: that
/// column may be there by chance or be the type. Each way gives the types that it says.
#[test]
fn a_type_with_the_name_of_a_column_that_is_no_end_is_refused_with_both_ways() {
    let dir = dir("node-types", "no-end");
    let text = "film,user,day\n1,7,2\n2,7,3\n";
    fs::write(dir.join("t.csv"), text).unwrap();
    // The same table with the day in the names of its folders.
    for (film, day) in [(1, 2), (2, 3)] {
        let folder = dir.join(format!("t/day={day}"));
        fs::create_dir_all(&folder).unwrap();
        let id = |id: i64| Arc::new(Int64Array::from(vec![id])) as ArrayRef;
        let rows = RecordBatch::try_from_iter([("film", id(film)), ("user", id(7))]).unwrap();
        let file = fs::File::create(folder.join("part-0.parquet")).unwrap();
        let mut writer = ArrowWriter::try_new(file, rows.schema(), None).unwrap();
        writer.write(&rows).unwrap();
        writer.close().unwrap();
    }
    let read = |input: &str, options: &str| {
        let options = words(options);
        let options: Vec<_> = options.iter().map(String::as_str).collect();
        let given = ["ingest", input, "--out", "g.eg", "--overwrite"];
        let out = run(&dir, &[&given, &options[..]].concat());
        (out.status.code(), stderr(&out))
    };
    let is_read_with = |input: &str, options: &str, [film, user]: [&str; 2]| {
        let (status, said) = read(input, options);
        assert_eq!(status, Some(0), "{input} {options}: {said}");
        let expected = [1, 2].map(|at| format!("{film},{at},{user},7"));
        assert_eq!(edges(&dir), expected, "{input} {options}");
    };
    for input in ["t.csv", "t"] {
        // The types given and the end that is asked for; the types of the first way; and the end
        // whose type has the name of the column.
        for (given, asked, own, end) in [
            (["film", "day"], "", ["film", "user"], "user"),
            (["movie", "Day"], "", ["movie", "user"], "user"),
            (["day", "person"], "", ["film", "person"], "film"),
            (["film", "day"], "--source film", ["film", "user"], "user"),
        ] {
            let types = format!("--node-types {}", quoted(&given.join(",")));
            // Both types are then columns of the text, and these are the ends. A folder is none.
            if input == "t.csv" && given == ["film", "day"] && asked.is_empty() {
                continue;
            }
            let (status, said) = read(input, &format!("{types} {asked}"));
            assert_eq!(status, Some(2), "{input} {types}: {said}");
            assert!(said.contains("is no end of an edge"), "{said}");
            let (_, ways) = said.split_once("Ways forward:\n").unwrap();
            let ways: Vec<_> = ways.lines().take(4).map(str::trim).collect();
            let of_own = format!("--node-types {}", quoted(&own.join(",")));
            let of_type = given[usize::from(end == "user")];
            let has = |what: &str| format!("if {end} has {what} of type {of_type}");
            // The first way takes the place of the types; the other is added to them.
            let ends = "--source film --target user";
            let said_ways = ways.join(" ");
            for part in [&of_own, &has("no nodes"), ends, &has("nodes")] {
                assert!(said_ways.contains(part), "{part}: {said}");
            }
            is_read_with(input, &format!("{of_own} {asked}"), own);
            is_read_with(input, &format!("{types} {ends}"), given);
        }
        // Its own end is asked for.
        is_read_with(
            input,
            "--node-types film,day --target user",
            ["film", "day"],
        );
    }
}

/// An export has the type of each row, so types with the names of its own columns come back.
#[test]
fn types_with_the_names_of_the_columns_of_an_export_come_back() {
    for (at, names) in ["target,source", "source_type,target_type", "source,target"]
        .into_iter()
        .enumerate()
    {
        let types = ["--node-types", names];
        let dir = graph(
            &format!("export-{at}"),
            "user,film\n1,7\n2,7\n2,8\n",
            &types,
        );
        let first = edges(&dir);
        let [source, target] = names.split_once(',').map(<[_; 2]>::from).unwrap();
        assert_eq!(
            first,
            [(1, 7), (2, 7), (2, 8)].map(|(a, b)| format!("{source},{a},{target},{b}"))
        );
        let said = stderr(&run(&dir, &["export", "g.eg", "--out", "x.csv"]));
        let (_, next) = said.split_once("everygraph ingest x.csv").expect(&said);
        let options = words(next.lines().next().unwrap());
        let options: Vec<_> = options.iter().map(String::as_str).collect();
        let ingest = ["ingest", "x.csv", "--out", "g.eg", "--overwrite"];
        let out = run(&dir, &[&ingest, &options[..]].concat());
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
        // The types of the second are in the order of their names, and so are the ends of an edge.
        let sides = |edge: &String| {
            let fields: Vec<_> = edge.split(',').map(str::to_owned).collect();
            let mut sides = [fields[..2].to_vec(), fields[2..].to_vec()];
            sides.sort();
            sides
        };
        let sorted = |edges: &[String]| edges.iter().map(sides).collect::<BTreeSet<_>>();
        assert_eq!(sorted(&edges(&dir)), sorted(&first), "{names}");
    }
}

const LINKS: &str = "source_type,source,target_type,target\n\
    user,1,film,1\nuser,1,film,2\nactor,1,film,1\nuser,2,user,1\nuser,2,user,2\n";

/// The names of the types of `g.eg` and the nodes that each has.
fn types(dir: &Path) -> Vec<(String, u64)> {
    let info = document(&run(dir, &["info", "g.eg", "--json"]));
    let types = info["graph"]["node_types"].as_array().unwrap().clone();
    let types = types.iter();
    types
        .map(|of| {
            (
                of["name"].as_str().unwrap().to_owned(),
                of["nodes"].as_u64().unwrap(),
            )
        })
        .collect()
}

/// Two columns give the types of the ends of each row: each type has its own nodes, in both
/// columns, and a loop is an edge between one node and itself. Those of an export are found, and
/// their graph is that of the export.
#[test]
fn the_types_of_each_row_are_those_of_its_two_columns() {
    let expected = [
        "actor,1,film,1",
        "user,1,film,1",
        "user,1,film,2",
        "user,2,user,1",
    ]
    .map(str::to_owned);
    let counts = [("actor", 1), ("film", 2), ("user", 2)].map(|(name, n)| (name.to_owned(), n));
    let expected = (expected.to_vec(), counts.to_vec());
    let dir = graph("rows", LINKS, &[]);
    assert_eq!((edges(&dir), types(&dir)), expected);
    let info = document(&run(&dir, &["info", "g.eg", "--json"]));
    assert_eq!(info["build"]["dropped"]["self_loops"], 1);
    let out = run(&dir, &["verify", "g.eg", "--deep"]);
    assert_eq!(out.status.code(), Some(0), "{}", stdout(&out));
    let start = |node: &str| run(&dir, &["run", "bfs", "g.eg", node, "--json"]);
    assert_eq!(document(&start("actor:1"))["rows"][0][0], "actor");
    let said = stderr(&start("1"));
    for name in ["actor", "film", "user"] {
        let way = format!("    everygraph run bfs g.eg {name}:1");
        assert!(said.contains(&way), "{said}");
    }

    // The table that the export wrote, as text and in gzip.
    let exported = fs::read_to_string(dir.join("e.csv")).unwrap();
    let again = graph("rows-again", &exported, &[]);
    assert_eq!((edges(&again), types(&again)), expected);
    let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
    gz.write_all(LINKS.as_bytes()).unwrap();
    fs::write(dir.join("t.csv.gz"), gz.finish().unwrap()).unwrap();
    let out = run(
        &dir,
        &["ingest", "t.csv.gz", "--out", "g.eg", "--overwrite"],
    );
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!((edges(&dir), types(&dir)), expected);

    // Other names, in another order: only the options say what they are.
    let named = LINKS.replacen("source_type,source,target_type,target", "k,a,l,b", 1);
    let options = ["--directed", "--source-type", "k", "--target-type", "3"];
    let dir = graph("rows-named", &named, &options);
    assert_eq!((edges(&dir), types(&dir)), expected);
    let words = named.replace(',', " ");
    let options = [&options[..], &["--source", "2", "--target", "b"]].concat();
    let dir = graph("rows-words", &words, &options);
    assert_eq!((edges(&dir), types(&dir)), expected);
}

/// The columns of types are found right before both ends, by the names of these: one that is not
/// there, or is read as something else, leaves one set of nodes, and names of types for the two
/// ends leave the columns out.
#[test]
fn columns_of_types_are_found_by_both_names() {
    for (name, header, options, has_types) in [
        ("found-0", "FROM_type,from,to_Type,to", &[][..], true),
        ("found-1", "from_type,from,kind,to", &[], false),
        ("found-2", "from,from_type,to,to_type", &[], false),
        ("found-3", "source_type,from,target_type,to", &[], false),
        (
            "found-4",
            "from_type,from,to_type,to",
            &["--weight", "to_type"],
            false,
        ),
    ] {
        let dir = graph(name, &format!("{header}\n3,1,4,1\n3,2,4,1\n"), options);
        let info = document(&run(&dir, &["info", "g.eg", "--json"]));
        assert_eq!(
            info["graph"]["node_types"].is_array(),
            has_types,
            "{header}"
        );
    }
    let dir = graph("found-5", LINKS, &["--node-types", "a,b"]);
    let expected = [("a", 2), ("b", 2)].map(|(name, n)| (name.to_owned(), n));
    assert_eq!(types(&dir), expected);
}

/// A row whose type cannot be the name of one is not valid, and says why; without it the others
/// are the graph.
#[test]
fn a_row_with_no_type_is_not_valid() {
    let dir = dir("node-types", "no-type-of-row");
    let head = "source_type,source,target_type,target\nuser,1,film,1\n";
    let bad = "user,1,film:noir,2\nuser,1,,3\n user,5,film,1\n";
    fs::write(dir.join("t.csv"), format!("{head}{bad}")).unwrap();
    let args = ["ingest", "t.csv", "--out", "g.eg"];
    let out = run(&dir, &args);
    let said = stderr(&out);
    let words = said.split_whitespace().collect::<Vec<_>>().join(" ");
    assert_eq!(out.status.code(), Some(3), "{said}");
    for part in [
        "t.csv:3 target_type is no name of a type of node: a name has no `:`, no `,` and no blank",
        "t.csv:4 target_type is empty",
    ] {
        assert!(words.contains(part), "{said}");
    }
    let out = run(&dir, &[&args[..], &["--skip-invalid"]].concat());
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(edges(&dir)[0], "user,1,film,1");

    // The way that keeps the rows whose type is missing.
    let args = [&args[..], &["--overwrite"]].concat();
    let bad = "user,1,,3\n,5,film,1\n";
    fs::write(dir.join("t.csv"), format!("{head}{bad}")).unwrap();
    let said = stderr(&run(&dir, &args));
    let ways = said.split_once("Ways forward:\n").unwrap().1;
    let expected = "    correct those 2 lines, then run the same command again
    --no-types              one set: a name that two types have is then one node
    --skip-invalid          leave them out: the graph has 2 rows fewer
";
    assert!(ways.starts_with(expected), "{said}");
    let out = run(&dir, &[&args[..], &["--no-types"]].concat());
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("ignored: source_type, target_type"),
        "{}",
        stderr(&out)
    );
    // `1,1` is then a loop.
    assert_eq!(edges(&dir), ["1,3", "5,1"]);

    // Where the options name the columns, it is in their place.
    let table =
        format!("{head}{bad}").replacen("source_type,source,target_type,target", "k,a,l,b", 1);
    fs::write(dir.join("t.csv"), table).unwrap();
    let asked = [
        "--source-type",
        "k",
        "--target-type",
        "l",
        "--source",
        "2",
        "--target",
        "4",
    ];
    let said = stderr(&run(&dir, &[&args[..], &asked].concat()));
    let way = "    --no-types in place of --source-type k and --target-type l";
    assert!(said.contains(way), "{said}");
}

/// The same table in Parquet has the same way; and a table of nodes, which does not say the type of
/// each, is read with it.
#[test]
fn a_table_in_parquet_is_read_without_its_types() {
    let dir = dir("node-types", "one-set-parquet");
    let write = |name: &str, columns: Vec<(&str, ArrayRef)>| {
        let rows = RecordBatch::try_from_iter(columns).unwrap();
        let file = fs::File::create(dir.join(name)).unwrap();
        let mut writer = ArrowWriter::try_new(file, rows.schema(), None).unwrap();
        writer.write(&rows).unwrap();
        writer.close().unwrap();
    };
    let ids = |ids: [i64; 3]| Arc::new(Int64Array::from(ids.to_vec())) as ArrayRef;
    let names = |names: [&str; 3]| Arc::new(StringArray::from(names.to_vec())) as ArrayRef;
    let table = |types: [&str; 3]| {
        vec![
            ("source_type", names(["user"; 3])),
            ("source", ids([1, 1, 5])),
            ("target_type", names(types)),
            ("target", ids([1, 3, 1])),
        ]
    };
    write("t.parquet", table(["film", "", "film"]));
    write("whole.parquet", table(["film"; 3]));
    write("nodes.parquet", vec![("id", ids([1, 3, 9]))]);
    for (input, options, nodes) in [
        ("t.parquet", &[][..], 3),
        ("whole.parquet", &["--nodes", "nodes.parquet"], 4),
    ] {
        let args = [&["ingest", input, "--out", "g.eg", "--overwrite"], options].concat();
        let out = run(&dir, &args);
        let said = stderr(&out);
        assert_eq!(out.status.code(), Some(3), "{said}");
        let way = "\n    --no-types  ";
        assert!(said.contains(way), "{said}");
        let out = run(&dir, &[&args[..], &["--no-types"]].concat());
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
        assert_eq!(edges(&dir), ["1,3", "5,1"], "{input}");
        let info = document(&run(&dir, &["info", "g.eg", "--json"]));
        assert_eq!(info["graph"]["nodes"], nodes, "{input}");
    }
}

/// Integers of one type with a sign beside names of the other that start with a zero: as integers
/// `01` and `1` would be one node, so the way is text.
#[test]
fn a_late_sign_beside_names_with_zeros_is_read_as_text() {
    let rows: String = (1..=120).map(|i| format!("{i},0{i}\n")).collect();
    let dir = dir("node-types", "late-sign");
    fs::write(dir.join("t.csv"), format!("user,film\n{rows}-5,1\n")).unwrap();
    let args = [&["ingest", "t.csv", "--out", "g.eg"][..], &TYPES].concat();
    let said = stderr(&run(&dir, &args));
    assert!(said.contains("    --ids string "), "{said}");
    assert!(!said.contains("--ids int64"), "{said}");
    let out = run(&dir, &[&args[..], &["--ids", "string"]].concat());
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let expected = [("user", 121), ("film", 121)].map(|(name, n)| (name.to_owned(), n));
    assert_eq!(types(&dir), expected);
}

/// Whatever says the two types of node of a file, `--no-types` reads its nodes as one set.
#[test]
fn without_types_the_nodes_are_one_set() {
    for (name, text, expected) in [
        ("columns", LINKS, &["1,2", "2,1"][..]),
        (
            "groups",
            ":START_ID(User),:END_ID(Film)\n1,1\n1,2\n",
            &["1,2"],
        ),
        ("konect", "% bip unweighted\n1 1\n1 2\n", &["1,2"]),
    ] {
        let dir = graph(&format!("one-set-{name}"), text, &["--no-types"]);
        assert_eq!(edges(&dir), expected, "{name}");
        let info = document(&run(&dir, &["info", "g.eg", "--json"]));
        assert!(!info["graph"]["node_types"].is_array(), "{name}");
        let dir = graph(&format!("types-{name}"), text, &[]);
        assert!(edges(&dir).len() > expected.len(), "{name}");
    }
}

/// A table with 64 types is read, and one with 65 is refused with a way that reads it.
#[test]
fn a_column_of_more_than_64_types_is_refused() {
    let table = |header: &str, types: usize| {
        let rows = (1..types).map(|i| format!("t{i},{i},film,1\n"));
        format!("{header}\n{}", rows.collect::<String>())
    };
    let header = "source_type,source,target_type,target";
    let dir = graph("types-64", &table(header, 64), &[]);
    let found = types(&dir);
    assert_eq!((found.len(), &found[1]), (64, &("t1".to_owned(), 1)));
    let said = stdout(&run(&dir, &["info", "g.eg"]));
    assert!(said.contains("nodes     64 | 1 film, 1 t1, "), "{said}");
    assert!(said.lines().all(|line| line.len() <= 80), "{said}");
    let out = run(&dir, &["verify", "g.eg", "--deep"]);
    assert_eq!(out.status.code(), Some(0), "{}", stdout(&out));
    let asked = ["--source-type", "1", "--target-type", "3"];
    let instead = "--no-types in place of --source-type 1 and --target-type 3";
    for (header, options, way) in [
        (header, &[][..], "--no-types"),
        (header, &asked, instead),
        ("k,source,l,target", &asked, instead),
    ] {
        fs::write(dir.join("t.csv"), table(header, 65)).unwrap();
        let args = ["ingest", "t.csv", "--out", "many.eg"];
        let out = run(&dir, &[&args[..], options].concat());
        let said = stderr(&out);
        assert_eq!(out.status.code(), Some(3), "{said}");
        assert!(said.contains("more than 64 types"), "{said}");
        assert!(said.contains(&format!("    {way}")), "{said}");
        assert!(!dir.join("many.eg").exists());
    }
    fs::write(dir.join("t.csv"), table("k,source,l,target", 65)).unwrap();
    let out = run(&dir, &["ingest", "t.csv", "--out", "many.eg"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
}

/// The two columns are given together, and with neither the names of the types nor a table of
/// nodes.
#[test]
fn the_columns_of_types_are_given_both_and_alone() {
    let dir = dir("node-types", "types-alone");
    fs::write(dir.join("t.csv"), LINKS).unwrap();
    let both = ["--source-type", "1", "--target-type", "3"];
    for (options, part) in [
        (both[..2].to_vec(), "give both"),
        (both[2..].to_vec(), "give both"),
        ([&both[..], &TYPES].concat(), "give one of the two"),
        (
            [&both[..], &["--nodes", "n.parquet"]].concat(),
            "give one of them and --nodes",
        ),
        ([&both[..], &["--no-types"]].concat(), "give one of them"),
        ([&TYPES[..], &["--no-types"]].concat(), "give one of them"),
    ] {
        let out = run(&dir, &[&["ingest", "t.csv"], &options[..]].concat());
        let said = stderr(&out);
        assert_eq!(out.status.code(), Some(2), "{said}");
        let words = said.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(words.contains(part), "{said}");
    }
}

/// The headers of `neo4j-admin`: the ends are the columns of their roles, before a pair of names and
/// in any order, and two groups of identifiers are two types. A file of nodes is no table of edges.
#[test]
fn the_groups_of_a_header_of_neo4j_admin_are_types() {
    for (name, header, expected) in [
        (
            "groups",
            ":START_ID(User),since:int,:END_ID(Film),:TYPE",
            "User,1,Film,2",
        ),
        (
            "one-group",
            "a:START_ID(User),n,b:END_ID(User),:TYPE",
            "1,2",
        ),
        ("no-group", ":START_ID,n,:END_ID,:TYPE", "1,2"),
        (
            "no-first",
            ":START_ID,n,:END_ID(Film),:TYPE",
            "START_ID,1,Film,2",
        ),
        (
            "no-names",
            ":START_ID(a:b),n,:END_ID(),:TYPE",
            "START_ID,1,END_ID,2",
        ),
        (
            "options",
            ":start_id(User){label:User},from,:end_id(Film space){label:Film},to",
            "User,1,Film space,2",
        ),
        (
            "swapped",
            ":END_ID(Film),n,:START_ID(User),:TYPE",
            "User,2,Film,1",
        ),
    ] {
        let dir = graph(name, &format!("{header}\n1,7,2,9\n"), &[]);
        assert_eq!(edges(&dir), [expected], "{header}");
        let info = document(&run(&dir, &["info", "g.eg", "--json"]));
        assert_eq!(info["graph"]["directed"], true, "{header}");
    }
    let header = ":START_ID(User),:END_ID(Film)";
    let options = ["--node-types", "person,item"];
    let dir = graph("renamed", &format!("{header}\n1,2\n"), &options);
    assert_eq!(edges(&dir), ["person,1,item,2"]);

    let nodes = "userId:ID(User){label:User},name\n1,Ann\n2,Bo\n";
    fs::write(dir.join("nodes.csv"), nodes).unwrap();
    let args = ["ingest", "nodes.csv", "--out", "n.eg"];
    let out = run(&dir, &args);
    let said = stderr(&out);
    assert_eq!(out.status.code(), Some(3), "{said}");
    assert!(said.contains("it is a table of nodes"), "{said}");
    let asked = [&args[..], &["--source", "1", "--target", "2"]].concat();
    assert_eq!(run(&dir, &asked).status.code(), Some(0));
}

/// One address in two cases is one node of a type whose identifiers are all addresses, and two of
/// a type that has a name beside them.
#[test]
fn each_type_decides_the_case_of_its_addresses() {
    let upper = format!("0x{}", "AB12CD34".repeat(5));
    let lower = upper.to_lowercase();
    let text = format!("user,film\n{upper},{upper}\n{lower},{lower}\n{lower},Mint\n");
    let dir = graph("case", &text, &TYPES);
    let mut expected = [
        format!("user,{lower},film,{upper}"),
        format!("user,{lower},film,{lower}"),
        format!("user,{lower},film,Mint"),
    ];
    expected.sort();
    assert_eq!(edges(&dir), expected);
}

/// `--node-type` shows the first rows of one type: the scores of the whole graph, with a rank of
/// their own, and in a document how many rows the type has. Groups have no type.
#[test]
fn the_first_rows_are_those_of_one_type() {
    let dir = graph("one-type", RATINGS, &TYPES);
    let rows = |options: &[&str]| {
        let args = [&["run", "pagerank", "g.eg", "--json"], options].concat();
        let out = run(&dir, &args);
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
        document(&out)
    };
    let all = rows(&["--top", "5"]);
    let films: Vec<&Value> = (all["rows"].as_array().unwrap().iter())
        .filter(|row| row[0] == "film")
        .collect();
    let of_film = rows(&["--top", "10", "--node-type", "film"]);
    assert_eq!(of_film["rows_total"], 2);
    let shown = of_film["rows"].as_array().unwrap();
    assert_eq!((films.len(), shown.len()), (2, 2));
    for (at, (row, film)) in shown.iter().zip(films).enumerate() {
        // Its type, its name, its score and its rank.
        assert_eq!((0..3).find(|&column| row[column] != film[column]), None);
        assert_eq!(row[3], at + 1);
    }
    assert_eq!(
        rows(&["--top", "1", "--node-type", "user"])["rows"][0][0],
        "user"
    );
    // A pipe without `--top` has the rows of the type in graph order.
    let out = run(&dir, &["run", "degrees", "g.eg", "--node-type", "film"]);
    assert_eq!(stdout(&out).lines().count(), 3, "{}", stdout(&out));
    assert!(
        stdout(&out)
            .lines()
            .nth(1)
            .unwrap()
            .starts_with("film\t1\t")
    );
    let plain = graph("no-type", RATINGS, &[]);
    for (dir, operation, name, said) in [
        (&dir, "pagerank", "films", "--node-type user"),
        (&dir, "components", "film", "leave out --node-type film"),
        (
            &plain,
            "pagerank",
            "film",
            &*format!(
                "read its table again with --node-types {}",
                quoted("NAME,NAME")
            ),
        ),
    ] {
        for verb in ["run", "explain"] {
            let out = run(dir, &[verb, operation, "g.eg", "--node-type", name]);
            assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
            assert!(
                stderr(&out).contains(&format!("    {said}\n")),
                "{}",
                stderr(&out)
            );
        }
    }
}

/// Every operation of the registry and every query gives each of its columns of nodes the types of
/// these nodes before it, and none in a graph without types; and no column of the input may take such a
/// name.
#[test]
fn each_column_of_nodes_has_its_types_before_it() {
    let typed = graph("columns", RATINGS, &TYPES);
    let plain = graph("columns-plain", RATINGS, &[]);
    let runs = everygraph_engine::operations().into_iter();
    let queries = everygraph_engine::queries().into_iter();
    let all = (runs.map(|entry| ("run", entry))).chain(queries.map(|entry| ("query", entry)));
    for (verb, entry) in all {
        let name = &*entry.name.replace('_', "-");
        let schema = entry.variants(0)[0].result(Shape::default());
        let has_node = schema.domain == Domain::Nodes;
        let nodes = schema
            .columns
            .iter()
            .filter(|c| c.ty == ResultColumnType::Node);
        let nodes: Vec<&str> = (has_node.then_some("node").into_iter())
            .chain(nodes.map(|c| c.name))
            .collect();
        for (dir, node, has_types) in [(&typed, "user:1", true), (&plain, "1", false)] {
            let is_asked = |p: &&Param| p.default.is_none();
            let mut args = vec![verb, name, "g.eg"];
            for param in entry.params.iter().filter(is_asked) {
                match param.ty {
                    Type::Node | Type::Nodes => args.push(node),
                    _ => args.extend(["--k", "1"]),
                }
            }
            args.extend(["--out", "r.csv", "--overwrite"]);
            // The neighbours of several nodes have a column that says of which.
            let two = (name == "neighbors").then(|| [&args[..], &[node]].concat());
            for args in [Some(args), two].into_iter().flatten() {
                let out = run(dir, &args);
                assert_eq!(out.status.code(), Some(0), "{args:?}: {}", stderr(&out));
                let rows = fs::read_to_string(dir.join("r.csv")).unwrap();
                let columns: Vec<&str> = rows.lines().next().unwrap().split(',').collect();
                assert!(
                    nodes.iter().all(|node| columns.contains(node)),
                    "{name}: {columns:?}"
                );
                for (at, column) in columns.iter().enumerate() {
                    let of_type = format!("{column}_type");
                    let has_name = TYPE_COLUMNS.contains(&&*of_type);
                    assert!(has_name || !nodes.contains(column), "{of_type}");
                    let is_after = at > 0 && columns[at - 1] == of_type;
                    assert_eq!(is_after, has_name && has_types, "{name}: {columns:?}");
                }
            }
        }
    }
    let text = "user,film,node_type\n1,1,5\n1,2,6\n";
    let dir = dir("node-types", "clash");
    fs::write(dir.join("t.csv"), text).unwrap();
    let args = ["ingest", "t.csv", "--out", "g.eg", "--weight", "node_type"];
    let out = run(&dir, &[&args[..], &TYPES].concat());
    let said = stderr(&out);
    assert_eq!(out.status.code(), Some(3), "{said}");
    assert!(said.contains("rename the column in the header"), "{said}");
    assert!(!dir.join("g.eg").exists());
    assert_eq!(run(&dir, &args).status.code(), Some(0));
}

/// A result that is written to a file, or that a pipe gets, names the same nodes when it is given
/// back as a set.
#[test]
fn a_result_given_back_as_a_set_names_the_same_nodes() {
    let dir = graph("back", RATINGS, &TYPES);
    let ranks = |set: &str| {
        let args = ["run", "pagerank", "g.eg", "--personalize", set, "--json"];
        let out = run(&dir, &args);
        assert_eq!(out.status.code(), Some(0), "{set}: {}", stderr(&out));
        document(&out)["rows"].clone()
    };
    fs::write(dir.join("films.txt"), "film:1\nfilm:2\n").unwrap();
    let expected = ranks("films.txt");
    fs::write(
        dir.join("all.txt"),
        "user:1\nuser:2\nuser:3\nfilm:1\nfilm:2\n",
    )
    .unwrap();
    // A walk from one film reaches every node.
    let all = ranks("all.txt");
    let walk = ["run", "bfs", "g.eg", "film:1"];
    let out = run(&dir, &[&walk[..], &["--out", "walk.csv"]].concat());
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(ranks("walk.csv"), all);
    // And what a pipe gets.
    fs::write(dir.join("walk.tsv"), stdout(&run(&dir, &walk))).unwrap();
    assert_eq!(ranks("walk.tsv"), all);
    let table = "node_type,node\nfilm,1\nfilm,2\n";
    fs::write(dir.join("table.csv"), table).unwrap();
    assert_eq!(ranks("table.csv"), expected);
    // Without the types the names are of two nodes each.
    fs::write(dir.join("bare.txt"), "1\n2\n").unwrap();
    let out = run(
        &dir,
        &["run", "pagerank", "g.eg", "--personalize", "bare.txt"],
    );
    let said = stderr(&out);
    assert_eq!(out.status.code(), Some(2), "{said}");
    assert!(said.contains("on line 1 of bare.txt"), "{said}");
}

/// A pipe writes a backslash as two, and its table names the same films again.
#[test]
fn an_identifier_with_a_backslash_comes_back_with_its_type() {
    let text = "user,film\nc\\d,c\\d\nc\\\\d,c\\\\d\nc\\d,x\n";
    let dir = graph("escapes", text, &TYPES);
    let walk = ["run", "bfs", "g.eg", r"film:c\d"];
    let rows = |set: &str| {
        let args = ["run", "pagerank", "g.eg", "--personalize", set, "--json"];
        let out = run(&dir, &args);
        assert_eq!(out.status.code(), Some(0), "{set}: {}", stderr(&out));
        document(&out)["rows"].clone()
    };
    fs::write(dir.join("walk.tsv"), stdout(&run(&dir, &walk))).unwrap();
    let out = run(&dir, &[&walk[..], &["--out", "walk.csv"]].concat());
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(rows("walk.tsv"), rows("walk.csv"));
    assert_eq!(
        fs::read_to_string(dir.join("walk.csv"))
            .unwrap()
            .lines()
            .count(),
        6
    );
}

/// The names of two types are any text without a control character, `:` and `,`: every line and
/// every table has them as they are, each way that is printed can be followed in a shell, and
/// they name the same nodes when they come back.
#[test]
fn a_type_has_any_name() {
    let longest = "\u{e9}".repeat(127) + "x";
    let pairs = [
        ["Film noir", "person"],
        ["Citt\u{e0}", "\u{96fb}\u{5f71}"],
        [r#"the "best" of $HOME"#, r"it's c\n"],
        ["-n", &longest],
    ];
    for (at, [source, target]) in pairs.into_iter().enumerate() {
        let names = format!("{source},{target}");
        let option = format!("--node-types={names}");
        let dir = graph(&format!("any-name-{at}"), RATINGS, &[&option]);
        let info = document(&run(&dir, &["info", "g.eg", "--json"]));
        let types = &info["graph"]["node_types"];
        assert_eq!(types[0]["name"], source);
        assert_eq!(types[1]["name"], target);
        let text = stdout(&run(&dir, &["info", "g.eg"]));
        let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(words.contains(&format!("3 {source}, 2 {target}")), "{text}");
        // The refusal of a node of both gives a command for each.
        let bfs = |node: &str, more: &[&str]| {
            let args = [&["run", "bfs", "g.eg", node], more].concat();
            run(&dir, &args)
        };
        let out = bfs("1", &[]);
        let said = stderr(&out);
        assert_eq!(out.status.code(), Some(2), "{said}");
        for name in [source, target] {
            let start = format!("{name}:1");
            let way = format!("    everygraph run bfs g.eg {}", quoted(&start));
            assert!(said.contains(&way), "{way}\n{said}");
        }
        // The nodes of a walk come back from each form of its table.
        let start = format!("{target}:1");
        let out = bfs(&start, &["--out", "walk.csv"]);
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
        fs::write(dir.join("walk.tsv"), stdout(&bfs(&start, &[]))).unwrap();
        fs::write(
            dir.join("walk.txt"),
            format!("{source}:1\n{source}:2\n{source}:3\n{target}:1\n{target}:2\n"),
        )
        .unwrap();
        let ranks = |set: &str| {
            let args = ["run", "pagerank", "g.eg", "--personalize", set, "--json"];
            let out = run(&dir, &args);
            assert_eq!(out.status.code(), Some(0), "{set}: {}", stderr(&out));
            document(&out)["rows"].clone()
        };
        let expected = ranks("walk.txt");
        assert_eq!(ranks("walk.csv"), expected);
        assert_eq!(ranks("walk.tsv"), expected);
    }
}

/// What cannot name a type is refused before the table is read.
#[test]
fn a_name_that_parts_from_nothing_is_refused() {
    let dir = dir("node-types", "no-name");
    fs::write(dir.join("t.csv"), RATINGS).unwrap();
    let long = format!("user,{}", "x".repeat(256));
    for names in [
        "user",
        "user,",
        "a,b,c",
        "user,user",
        "a:b,film",
        "user, film",
        "a\tb,film",
        &long,
    ] {
        let out = run(&dir, &["ingest", "t.csv", "--node-types", names]);
        let said = stderr(&out);
        assert_eq!(out.status.code(), Some(2), "{names:?}: {said}");
        assert!(said.contains("two names, of the nodes"), "{said}");
    }
}

/// A check reads the sets of both types, and names the section that is damaged.
#[test]
fn a_check_reads_the_identifiers_of_each_type() {
    let dir = graph("damaged", "user,film\n1,a\n1,b\n2,b\n", &TYPES);
    let verify = || run(&dir, &["verify", "g.eg", "--deep"]);
    let out = verify();
    assert_eq!(out.status.code(), Some(0), "{}", stdout(&out));
    let path = dir.join("g.eg");
    let whole = fs::read(&path).unwrap();
    let sections = ["ids.sets", "ids.0.header", "ids.1.header", "ids.1.keys"];
    for section in sections {
        let at = {
            let file = Container::open(MemorySource::new(&whole[..])).unwrap();
            usize::try_from(file.get(section).unwrap().offset).unwrap()
        };
        let mut damaged = whole.clone();
        damaged[at] ^= 1;
        fs::write(&path, damaged).unwrap();
        let out = verify();
        assert_eq!(out.status.code(), Some(5), "{section}");
        let said = stdout(&out);
        assert!(said.contains(&format!("  {section}: ")), "{said}");
        let out = run(&dir, &["run", "bfs", "g.eg", "film:a"]);
        assert_eq!(out.status.code(), Some(5), "{section}: {}", stderr(&out));
    }
}

/// A deep check reads the identifiers of each type as a graph without types has them read: a
/// section that says what is not so, written with the hash of its bytes, is found, whichever it is.
#[test]
fn a_deep_check_finds_wrong_identifiers_whose_hashes_are_right() {
    let mut rows = String::from("user,film\n");
    // Users of names of several lengths, and enough of them for two buckets of their hash.
    for i in 1..=6 {
        rows += &format!("{},{i}\n", "ana".repeat(i));
    }
    let dir = graph("forged", &rows, &TYPES);
    let whole = fs::read(dir.join("g.eg")).unwrap();
    let file = Container::open(MemorySource::new(whole.clone())).unwrap();
    // The outcome of a check of the file with the bytes of `section` as `edit` leaves them.
    let check = |section: &str, edit: &dyn Fn(&mut [u8])| {
        let source = file.section(section).unwrap();
        let mut bytes = vec![0; usize::try_from(source.len()).unwrap()];
        source.read_at(0, &mut bytes).unwrap();
        edit(&mut bytes);
        let mut forged = Writer::update(MemorySource::new(whole.clone())).unwrap();
        forged.remove(section).unwrap();
        forged
            .add_section(section, Kind::ID_DICTIONARY, &bytes, None)
            .unwrap();
        forged.commit().unwrap();
        fs::write(dir.join("f.eg"), forged.into_sink().into_inner()).unwrap();
        let out = run(&dir, &["verify", "f.eg", "--deep"]);
        (out.status.code().unwrap(), stdout(&out))
    };
    let exchanged = |bytes: &mut [u8]| {
        let (first, second) = bytes.split_at_mut(4);
        first.swap_with_slice(&mut second[..4]);
    };
    let inverted = |bytes: &mut [u8]| bytes.iter_mut().for_each(|byte| *byte = !*byte);
    let sections: Vec<&str> = (file.entries().iter())
        .map(|entry| &*entry.name)
        .filter(|name| name.starts_with("ids."))
        .collect();
    for section in [
        "ids.sets",
        "ids.0.header",
        "ids.0.parts",
        "ids.0.pilots",
        "ids.0.remap",
        "ids.0.slot_to_id",
        "ids.0.keys",
        "ids.0.key_offsets",
        "ids.1.header",
        "ids.1.dense",
    ] {
        assert!(sections.contains(&section), "{sections:?}");
    }
    for section in sections {
        assert_eq!(check(section, &|_| ()).0, 0, "{section}");
        let (status, said) = check(section, &inverted);
        assert_eq!(status, 5, "{section}: {said}");
        assert!(said.contains("  ids.sets: "), "{section}: {said}");
    }
    // What opens, and is not so: two ids, a byte of a name, and a number of ids; and no list.
    for (section, edit) in [
        ("ids.0.slot_to_id", &exchanged as &dyn Fn(&mut [u8])),
        ("ids.0.keys", &|bytes| bytes[1] = b'x'),
        ("ids.sets", &|bytes| bytes[24] += 1),
        ("ids.sets", &|bytes| bytes[0] = b'x'),
    ] {
        let (status, said) = check(section, edit);
        assert_eq!(status, 5, "{section}: {said}");
    }
}

/// A name too long for an identifier leaves out its row alone, among the names of either type
/// beside the integers of the other.
#[test]
fn a_name_that_is_too_long_leaves_out_its_row_alone() {
    let long = "x".repeat(70_000);
    let skip = [&TYPES[..], &["--skip-invalid"]].concat();
    let films = format!("user,film\n1,m\n2,{long}\n3,n\n4,m\n");
    assert_eq!(
        edges(&graph("long-film", &films, &skip)),
        ["user,1,film,m", "user,3,film,n", "user,4,film,m"]
    );
    let users = format!("user,film\nm,1\n{long},2\nn,3\nm,4\n");
    assert_eq!(
        edges(&graph("long-user", &users, &skip)),
        ["user,m,film,1", "user,m,film,4", "user,n,film,3"]
    );
}

/// More than one column for one end is refused, asked for in one option or in two, and the
/// message says how to make one of them.
#[test]
fn an_end_of_two_columns_is_refused_with_the_way_around() {
    let dir = dir("node-types", "keys");
    let text = "chain,address,to\neth,0xa,b\nbnb,0xa,c\n";
    fs::write(dir.join("t.csv"), text).unwrap();
    for (options, status) in [
        (&["--source", "chain,address"][..], 3),
        (&["--source", "chain", "--source", "address"], 2),
    ] {
        let args = [
            &["ingest", "t.csv", "--target", "to", "--out", "g.eg"],
            options,
        ]
        .concat();
        let out = run(&dir, &args);
        let said = stderr(&out);
        assert_eq!(out.status.code(), Some(status), "{said}");
        assert!(
            said.contains("join them into one text column first"),
            "{said}"
        );
        assert!(said.contains("DuckDB") && said.contains("Polars"), "{said}");
        assert!(!dir.join("g.eg").exists());
    }
    let args = ["ingest", "t.csv", "--nodes", "n.parquet", "--out", "g.eg"];
    let out = run(&dir, &[&args[..], &TYPES].concat());
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
}
