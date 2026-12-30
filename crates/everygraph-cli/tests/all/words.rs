// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a new user is told: a refusal names the thing that is wrong and a way that works.

#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::json;

use crate::support::{dir, document, quoted, run, run_to_its_end, schema, stderr, stdout};

/// `info` says how many pairs the edges are between, where it is another number: the
/// degrees count the pairs. A line that does not fit goes on under its value.
#[test]
fn info_says_the_edges_and_their_pairs() {
    let dir = dir("words", "pairs");
    let shown = |text: &str, direction: &str| {
        fs::write(dir.join("in.txt"), text).unwrap();
        let read = [
            "ingest",
            "in.txt",
            direction,
            "--out",
            "g.eg",
            "--overwrite",
        ];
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

/// A directory with the table `in.txt` and its graph `g.eg`.
fn graph(name: &str) -> PathBuf {
    let dir = dir("words", name);
    fs::write(dir.join("in.txt"), "a b\nb c\nc a\nc d\n").unwrap();
    let out = run(&dir, &["ingest", "in.txt", "--undirected", "--out", "g.eg"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    dir
}

/// Every command that reads `file`, which is refused with `status`, says `text`, on
/// standard output for the report of `verify`, and its document has the class `error`.
fn each_says(
    dir: &Path,
    file: &str,
    commands: &[&[&str]],
    (status, error): (i32, &str),
    text: &str,
) {
    for command in commands {
        let args: Vec<&str> = (command.iter())
            .map(|word| if *word == "FILE" { file } else { word })
            .collect();
        let out = run_to_its_end(dir, &args);
        assert_eq!(out.status.code(), Some(status), "{args:?}");
        let said = stdout(&out) + &stderr(&out);
        let left = match args[0] {
            "ingest" => "\n\nNothing was written.\n",
            _ => "\n\nNothing was changed.\n",
        };
        assert_eq!(said, format!("{text}{left}"), "{args:?}");
        let out = document(&run_to_its_end(dir, &[&args[..], &["--json"]].concat()));
        match out.get("intact") {
            Some(intact) => assert_eq!(*intact, false, "{out}"),
            None => assert_eq!(out["error"], error, "{out}"),
        }
    }
}

const READS_A_GRAPH: [&[&str]; 6] = [
    &["info", "FILE"],
    &["verify", "FILE"],
    &["run", "pagerank", "FILE"],
    &["explain", "pagerank", "FILE"],
    &["export", "FILE", "--out", "x.csv"],
    &["compact", "FILE"],
];

/// A directory, a pipe and a device are named as what they are, before anything is read, by every
/// command that reads a file.
#[test]
fn what_is_no_file_is_named_as_what_it_is() {
    let dir = dir("words", "no-file");
    fs::create_dir(dir.join("d")).unwrap();
    let commands = [&READS_A_GRAPH[..], &[&["ingest", "FILE"]]].concat();
    // An ingest reads a folder of Parquet files.
    let text = "error: Cannot read d: it is a directory.\n\n  Ways forward:\n    \
                give the path of a file";
    each_says(&dir, "d", &READS_A_GRAPH, (1, "IoError"), text);
    let stream = |name: &str, what: &str| {
        format!(
            "error: Cannot read {name}: it is {what}, and only a file can be read.\n\n  \
             Ways forward:\n    write it to a file, then give the path of that file"
        )
    };
    each_says(&dir, "-", &commands, (1, "IoError"), &stream("-", "a pipe"));
    // A pipe without a writer: to open it would wait for ever.
    #[cfg(unix)]
    {
        use std::process::{Command, Stdio};
        let made = Command::new("mkfifo").arg(dir.join("p")).status();
        assert!(made.unwrap().success());
        each_says(&dir, "p", &commands, (1, "IoError"), &stream("p", "a pipe"));
        // Nor is it waited for as an output that is in the way.
        fs::write(dir.join("in.txt"), "a b\n").unwrap();
        let read = run(&dir, &["ingest", "in.txt", "--out", "g.eg"]);
        assert_eq!(read.status.code(), Some(0), "{}", stderr(&read));
        for write in [["ingest", "in.txt"], ["compact", "g.eg"]] {
            let out = run_to_its_end(&dir, &[&write[..], &["--out", "p"]].concat());
            assert_eq!(out.status.code(), Some(1), "{write:?}");
            let said = stderr(&out);
            assert!(said.starts_with("error: p "), "{said}");
            assert!(said.ends_with("Nothing was written.\n"), "{said}");
        }
        let null = "/dev/null";
        let text = stream(null, "a device");
        each_says(&dir, null, &commands, (1, "IoError"), &text);
        // A pipe as the standard input of a command that opens a graph.
        let mut child = Command::new(env!("CARGO_BIN_EXE_everygraph"))
            .args(["info", "/dev/stdin"])
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let writer = child.stdin.take();
        let out = child.wait_with_output().unwrap();
        drop(writer);
        assert!(
            stderr(&out).starts_with(&stream("/dev/stdin", "a pipe")),
            "{}",
            stderr(&out)
        );
    }
}

/// A graph file that was cut says where it ends and what it needs, the same on every
/// command; two sizes that print the same have as many digits as they need. One that ends
/// in its header, and a text, are not graph files, and a text has the command that reads it.
#[test]
fn a_cut_graph_and_a_text_say_the_same_on_every_command() {
    let dir = graph("cut");
    let whole = fs::read(dir.join("g.eg")).unwrap();
    let again = "\n\n  Ways forward:\n    read the input again";
    let commands = &READS_A_GRAPH;
    let damaged = (5, "CorruptFile");
    for (len, ends) in [(20_000, "20.0 kB"), (whole.len() / 2, "")] {
        fs::write(dir.join("cut.eg"), &whole[..len]).unwrap();
        let said = stderr(&run(&dir, &["info", "cut.eg"]));
        let first = said.lines().next().unwrap();
        let start = format!("error: cut.eg is damaged: it ends at {ends}");
        assert!(first.starts_with(&start), "{first}");
        assert!(first.contains(", and its contents need "), "{first}");
        each_says(
            &dir,
            "cut.eg",
            commands,
            damaged,
            &format!("{first}{again}"),
        );
    }
    fs::write(dir.join("cut.eg"), &whole[..whole.len() - 1]).unwrap();
    let said = stderr(&run(&dir, &["info", "cut.eg"]));
    let sizes: Vec<&str> = (said.split_whitespace())
        .filter(|word| word.starts_with(|c: char| c.is_ascii_digit()))
        .collect();
    assert!(sizes.len() == 2 && sizes[0] != sizes[1], "{said}");
    for (file, bytes) in [("new.eg", &whole[..100]), ("empty.eg", &[])] {
        fs::write(dir.join(file), bytes).unwrap();
        let text = format!("error: {file} is not a graph file.{again}");
        each_says(&dir, file, commands, damaged, &text);
    }
    let text = "error: in.txt is not a graph file.\n\n  Ways forward:\n    \
                everygraph ingest in.txt  read it as a file of edges";
    each_says(&dir, "in.txt", commands, damaged, text);
}

/// A file in the way of a result is said as a file, and its ways are of a result.
#[test]
fn a_file_in_the_way_of_a_result_is_not_called_a_graph() {
    let dir = graph("in-the-way");
    fs::write(dir.join("x.csv"), "mine\n").unwrap();
    let text = "error: x.csv exists.\n\n  Ways forward:\n    \
                --out FILE              write the result under another name\n    \
                --overwrite             replace it\n\nNothing was written.\n";
    for command in [
        &["run", "pagerank", "g.eg", "--out", "x.csv"][..],
        &["run", "pagerank", "g.eg", "--out", "x.csv", "--dry-run"],
        &["export", "g.eg", "--out", "x.csv"],
    ] {
        let out = run(&dir, command);
        assert_eq!(out.status.code(), Some(1), "{command:?}");
        assert_eq!(stderr(&out), text, "{command:?}");
        let refused = document(&run(&dir, &[command, &["--json"]].concat()));
        schema::check("error", &refused).unwrap_or_else(|e| panic!("{e}: {refused}"));
        assert_eq!(refused["holds"], "a file", "{refused}");
    }
    assert_eq!(fs::read_to_string(dir.join("x.csv")).unwrap(), "mine\n");
    // `explain` has no option that replaces it, and says what the run would do.
    let plan = run(&dir, &["explain", "pagerank", "g.eg", "--out", "x.csv"]);
    assert_eq!(plan.status.code(), Some(0), "{}", stderr(&plan));
}

/// A plan says of an output that cannot be created what the run says, and leaves nothing.
#[test]
fn a_plan_says_what_the_run_says_of_its_output() {
    let dir = graph("plan");
    let out = ["--out", "no-such-directory/x.csv"];
    let call = ["pagerank", "g.eg"];
    let said = |args: &[&str]| {
        let out = run(&dir, args);
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert_eq!(stdout(&out), "", "{args:?}");
        stderr(&out)
    };
    let refused = said(&[&["run"], &call[..], &out].concat());
    assert!(
        refused.contains("Cannot write no-such-directory/x.csv: "),
        "{refused}"
    );
    assert_eq!(said(&[&["explain"], &call[..], &out].concat()), refused);
    let dry = [&["run"], &call[..], &out, &["--dry-run"]].concat();
    assert_eq!(said(&dry), refused);
    let ingest = ["ingest", "in.txt", "--out", "no-such-directory/x.eg"];
    assert_eq!(said(&[&ingest[..], &["--dry-run"]].concat()), said(&ingest));
    let before = fs::read_dir(&dir).unwrap().count();
    let plan = run(&dir, &["explain", "pagerank", "g.eg", "--out", "x.csv"]);
    assert_eq!(plan.status.code(), Some(0), "{}", stderr(&plan));
    assert_eq!(fs::read_dir(&dir).unwrap().count(), before);
}

/// An ingest of `text` with `options`, which a dry run plans when it is `valid`: what it says.
fn read(name: &str, text: &str, options: &[&str], valid: bool) -> String {
    let dir = dir("words", name);
    fs::write(dir.join("t.csv"), text).unwrap();
    let out = run(&dir, &[&["ingest", "t.csv", "--dry-run"], options].concat());
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    if valid {
        return stdout(&out);
    }
    let out = run(&dir, &[&["ingest", "t.csv"], options].concat());
    assert_eq!(out.status.code(), Some(3), "{}", stderr(&out));
    stderr(&out)
}

/// Where the names of the columns do not say which are the ends and others are left, the
/// summary says how to choose them; not when they do, when no other is left, when one was
/// asked for, and for a table without names. `src` and `dst` are a known pair.
#[test]
fn the_plan_teaches_how_to_choose_the_columns() {
    let choose = "ignored: place_id\n            to choose: --source NAME --target NAME\n";
    let users = "user_id,friend_id,place_id\n1,2,3\n";
    assert!(read("choose", users, &[], true).contains(choose));
    for (n, (text, options)) in [
        (users, &["--source", "user_id"][..]),
        ("from,to,x\n1,2,3\n", &[]),
        ("a,b\n1,2\n", &[]),
        ("a,b,w\n1,2,3\n", &["--weight", "w"]),
        ("1,2,3\n", &[]),
    ]
    .into_iter()
    .enumerate()
    {
        let said = read(&format!("chosen-{n}"), text, options, true);
        assert!(!said.contains("to choose"), "{said}");
    }
    let said = read("src-dst", "id,SRC,dst\n1,2,3\n", &[], true);
    let edges = "directed (from the column names; to change: --undirected)";
    assert!(said.contains(edges), "{said}");
    assert!(said.contains("SRC -> source | dst -> target"), "{said}");
}

/// What the first line was taken for, and what said a direction, is in the summary, in the
/// document, and in the graph, where `info` has it; each option that they name for the opposite
/// is of the same table read so.
#[test]
fn a_summary_says_what_the_first_line_is_and_the_option_for_the_opposite() {
    let rows = "anna,bruno\nbruno,carla\n";
    let header = format!("sender,receiver\n{rows}");
    let of = |out: &str, name: &str| {
        let mut lines = out
            .lines()
            .skip_while(|l| !l.starts_with(&format!("  {name}")));
        let first = lines.next().unwrap_or_default().trim().to_owned();
        let more = lines.take_while(|l| l.starts_with("            "));
        more.fold(first, |text, line| format!("{text} {}", line.trim()))
    };
    for (n, (text, options, counts, first, edges, said)) in [
        (
            &*header,
            &[][..],
            [3, 2],
            "header    sender, receiver",
            "directed (from the column names; to change: --undirected)",
            json!([null, "words", true]),
        ),
        (
            rows,
            &[],
            [3, 2],
            "header    none: the first row is anna, bruno",
            "undirected (nothing says a direction; to change: --directed)",
            json!(["anna, bruno", "guess", false]),
        ),
        (
            rows,
            &["--header", "yes", "--directed"],
            [2, 1],
            "header    anna, bruno",
            "directed",
            json!([null, "caller", true]),
        ),
        (
            &header,
            &["--header", "no"],
            [5, 3],
            "header    none: the first row is sender, receiver",
            "undirected (nothing says a direction; to change: --directed)",
            json!(["sender, receiver", "caller", false]),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let dir = dir("words", &format!("first-line-{n}"));
        fs::write(dir.join("t.csv"), text).unwrap();
        let out = run(&dir, &[&["ingest", "t.csv"], options].concat());
        let summary = stderr(&out);
        assert_eq!(out.status.code(), Some(0), "{summary}");
        assert!(of(&summary, "header").starts_with(first), "{summary}");
        assert!(of(&summary, "edges").contains(edges), "{summary}");
        let args = ["ingest", "t.csv", "--overwrite", "--json"];
        let document = document(&run(&dir, &[&args, options].concat()));
        let read = &document["read"];
        let found = json!([
            read["first_row"],
            read["header_from"],
            read["header"].is_string()
        ]);
        assert_eq!(found, said, "{document}");
        let [nodes, rows] = ["nodes", "edges"].map(|name| document["counts"][name].as_u64());
        assert_eq!([nodes, rows], counts.map(Some), "{document}");
        // The graph keeps it.
        let info = self::document(&run(&dir, &["info", "t.eg", "--json"]));
        assert_eq!(info["build"]["read"], *read, "{info}");
        let info = stdout(&run(&dir, &["info", "t.eg"]));
        assert!(of(&info, "header").starts_with(first), "{info}");
    }
}

/// Rows that count under one name fewer than they have fields are numbered, or the last column has no
/// name: the ingest says what it took them for, on standard error and in its documents, the graph
/// keeps it, and the options that it gives read the other table.
#[test]
fn rows_that_may_be_numbered_are_read_with_the_command_of_the_other_table() {
    let dir = dir("words", "row-numbers");
    fs::write(
        dir.join("t.csv"),
        "source,target\n1,2,1217567877\n2,3,1217567878\n",
    )
    .unwrap();
    let said = "warning: Column 1 was taken for row numbers: the first line has one name fewer.\n\n  \
                Ways forward:\n    \
                --skip-lines 1 --header no --source 1 --target 2 --directed\n                            \
                if the last column has no name\n";
    let other = "--skip-lines 1 --header no --source 1 --target 2 --directed";
    let out = run(&dir, &["ingest", "t.csv"]);
    let summary = stderr(&out);
    assert_eq!(out.status.code(), Some(0), "{summary}");
    assert!(summary.starts_with(said), "{summary}");
    let plan = run(
        &dir,
        &["ingest", "t.csv", "--dry-run", "--json", "--overwrite"],
    );
    assert_eq!(stderr(&plan), "");
    let made = run(&dir, &["ingest", "t.csv", "--json", "--overwrite"]);
    let read = &document(&made)["read"];
    assert_eq!(
        read["note"],
        json!({
            "code": "row-numbers",
            "message": "Column 1 was taken for row numbers: the first line has one name fewer.",
            "why": null,
            "ways_forward": [{
                "command": other,
                "python": "skip_lines=1, header=False, source=1, target=2, directed=True",
                "note": "if the last column has no name",
            }],
            "continuing": null,
        })
    );
    assert_eq!(document(&plan)["detected"]["header"]["note"], read["note"]);
    let info = document(&run(&dir, &["info", "t.eg", "--json"]));
    assert_eq!(info["build"]["read"], *read);
    // Two edges and three nodes, and not two edges between four.
    let options: Vec<&str> = other.split(' ').collect();
    let args = ["ingest", "t.csv", "--json", "--overwrite"];
    let made = document(&run(&dir, &[&args[..], &options].concat()));
    assert_eq!(made["counts"]["nodes"], 3, "{made}");
    assert_eq!(made["read"]["note"], json!(null), "{made}");
}

/// The command that a summary gives for a file of Windows makes one that is read as its
/// program shows it, the characters that Latin-1 has not with the others.
#[cfg(unix)]
#[test]
fn the_advice_on_an_encoding_gives_the_names_back() {
    let dir = dir("words", "encoding");
    fs::write(
        dir.join("t.csv"),
        b"from,to\nL\x92Aquila,5 \x80\n5 \x80,Citt\xe0\n",
    )
    .unwrap();
    let out = run(&dir, &["ingest", "t.csv"]);
    let said = stderr(&out);
    let command = said.split_once("to convert: ").unwrap().1;
    let command = command.lines().next().unwrap().replace("NEW", "new.csv");
    let shell = std::process::Command::new("sh")
        .args(["-c", &command])
        .current_dir(&dir)
        .status();
    assert!(shell.unwrap().success(), "{command}");
    let expected = "from,to\nL\u{2019}Aquila,5 \u{20ac}\n5 \u{20ac},Citt\u{e0}\n";
    assert_eq!(fs::read_to_string(dir.join("new.csv")).unwrap(), expected);
}

/// A number or a time in a form that is not read says the form that is; a table without a
/// valid row does not say that it has 0 rows, nor how its times are read.
#[test]
fn a_number_or_a_time_in_another_form_says_the_form_that_is_read() {
    let number = "a number is read as 1.5\n";
    let said = read(
        "number",
        "from;to;w\n1;2;1,5\n2;3;1,200.00\n",
        &["--weight", "w"],
        false,
    );
    assert!(said.starts_with("t.csv | 31 B | 1 row\n"), "{said}");
    assert!(said.contains(number), "{said}");
    // The two numbers say two forms: no option reads both.
    assert!(!said.contains("--decimal"), "{said}");
    let said = read(
        "none",
        "from,to,w\n1,2,x\n2,3,y\n",
        &["--weight", "w"],
        false,
    );
    assert!(said.contains("| no valid row\n"), "{said}");
    let options = ["--weight", "w", "--decimal", ","];
    let said = read("comma", "from;to;w\n1;2;1,5\n2;3;x\n", &options, false);
    assert!(said.contains("a number is read as 1,5\n"), "{said}");
    let dates = "from,to,at\n1,2,2026-12-27\n2,3,soon\n";
    let said = read("time", dates, &["--time", "at"], false);
    assert!(said.contains(" at -> time\n"), "{said}");
    assert!(said.contains("a time is read as 2026-12-27\n"), "{said}");
    let options = ["--time", "at", "--time-unit", "s"];
    let said = read(
        "time-unit",
        "from,to,at\n1,2,7\n2,3,soon\n",
        &options,
        false,
    );
    assert!(
        said.contains("a time is read as a number, 1764547200\n"),
        "{said}"
    );
    // One valid row is enough to say both.
    let said = read(
        "one-row",
        "from,to,at\n1,2,7\n2,3,x\n",
        &["--time", "at"],
        false,
    );
    assert!(
        said.contains("| 1 row\n") && said.contains("(whole numbers"),
        "{said}"
    );
}

/// `info` offers to compact a file from a fifth of it that this frees, not for less: each
/// result that is replaced leaves its bytes in the file. The command can be pasted, whatever
/// the name.
#[test]
fn compact_is_offered_from_a_fifth_of_the_file() {
    let dir = graph("compact");
    fs::rename(dir.join("g.eg"), dir.join("my g.eg")).unwrap();
    let (mut without, mut with) = (0, 0);
    for damping in 10..60 {
        let info = document(&run(&dir, &["info", "my g.eg", "--json"]));
        let of = |key: &str| info[key].as_u64().unwrap();
        let (frees, bytes) = (of("reclaimable_bytes"), of("bytes"));
        let said = stdout(&run(&dir, &["info", "my g.eg"]));
        let offered = said.ends_with(&format!(
            "\n  next: everygraph compact {}\n",
            quoted("my g.eg")
        ));
        assert_eq!(offered, frees * 5 >= bytes, "{frees} of {bytes}: {said}");
        assert_eq!(said.contains("next:"), offered, "{said}");
        *(if offered { &mut with } else { &mut without }) += u32::from(frees > 0);
        if with > 0 {
            break;
        }
        let damping = format!("0.{damping}");
        let args = ["run", "pagerank", "my g.eg", "--damping", &damping];
        assert_eq!(run(&dir, &args).status.code(), Some(0));
    }
    assert!(without > 0 && with > 0, "{without} without, {with} with");
}
