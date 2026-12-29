// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Who receives most, and how much: `run degrees` on a table of payments, and the column
//! that ranks the rows shown (`docs/api-sketch.md` § 5.3).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::support::{dir, document, in_terminal, run, stderr, stdout};

/// A payment: who pays, who receives, and the amount in quarters, whose sums are exact.
type Payment = (u32, u32, u32);

/// 3,000 payments among 60 accounts, many of them between the same two, and some from an
/// account to itself; the first accounts receive the most.
fn payments() -> Vec<Payment> {
    let mut state = 1_178_u32;
    let mut next = |below: u32| {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 8) % below
    };
    (0..3_000)
        .map(|_| {
            let from = next(60);
            let to = next(60) * next(60) / 60;
            (from, to, 1 + next(400_000))
        })
        .collect()
}

/// The graph of `rows`, read from a CSV file with the options `more`.
fn graph(name: &str, rows: &[Payment], more: &[&str]) -> PathBuf {
    graph_of(name, rows, |account| account.to_string(), more)
}

/// The same, whose accounts have the identifiers of `id`.
fn graph_of(name: &str, rows: &[Payment], id: fn(u32) -> String, more: &[&str]) -> PathBuf {
    let dir = dir("degrees", name);
    let mut text = "sender,receiver,amount\n".to_owned();
    for &(from, to, quarters) in rows {
        let amount = f64::from(quarters) / 4.0;
        text.push_str(&format!("{},{},{amount}\n", id(from), id(to)));
    }
    fs::write(dir.join("payments.csv"), text).unwrap();
    let args = [&["ingest", "payments.csv", "--self-loops", "keep"], more].concat();
    let out = run(&dir, &args);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    dir
}

/// What a group-by of the rows gives for one account and one direction: the amount, the
/// number of payments, and the accounts on the other side.
#[derive(Default)]
struct Group {
    amount: f64,
    payments: u32,
    others: BTreeSet<u32>,
}

/// The group-by of `rows` by `of`, the account of a row, with the one on its other side.
fn grouped(rows: &[Payment], of: fn(Payment) -> (u32, u32)) -> BTreeMap<u32, Group> {
    let mut groups: BTreeMap<u32, Group> = BTreeMap::new();
    for &row in rows {
        let (account, other) = of(row);
        let group = groups.entry(account).or_default();
        group.amount += f64::from(row.2) / 4.0;
        group.payments += 1;
        group.others.insert(other);
    }
    groups
}

/// The columns and the rows of the document of `run degrees` with `args`.
fn result(dir: &Path, args: &[&str]) -> (Vec<String>, Vec<Vec<Value>>) {
    let doc = document(&run(
        dir,
        &[&["run", "degrees", "payments.eg", "--json"], args].concat(),
    ));
    let columns = serde_json::from_value(doc["columns"].clone())
        .unwrap_or_else(|e| panic!("{args:?}: {e}: {doc}"));
    (
        columns,
        serde_json::from_value(doc["rows"].clone()).unwrap(),
    )
}

/// On a table of payments the columns are a group-by of its rows, one for each direction: the
/// amount, the payments, and the accounts on the other side, those to oneself included.
///
/// It fails when a direction is taken for the other, when a pair counts once where it has
/// several edges, and when a payment to oneself counts twice in one direction.
#[test]
fn the_degrees_of_a_table_of_payments_are_its_group_by() {
    let rows = payments();
    let dir = graph("group-by", &rows, &["--directed", "--weight", "amount"]);
    let received = grouped(&rows, |(from, to, _)| (to, from));
    let paid = grouped(&rows, |(from, to, _)| (from, to));
    let (columns, table) = result(&dir, &["--top", "100"]);
    assert_eq!(
        columns,
        [
            "node",
            "in_weight",
            "in_edges",
            "in_degree",
            "out_weight",
            "out_edges",
            "out_degree",
            "degree",
            "rank"
        ]
    );
    assert_eq!(table.len(), 60);
    let none = Group::default();
    for row in &table {
        let account = u32::try_from(row[0].as_u64().unwrap()).unwrap();
        let received = received.get(&account).unwrap_or(&none);
        let paid = paid.get(&account).unwrap_or(&none);
        // An account that pays itself is on its own other side twice.
        let both = received.others.union(&paid.others).count();
        let itself = usize::from(paid.others.contains(&account));
        let want = json!([
            account,
            received.amount,
            received.payments,
            received.others.len(),
            paid.amount,
            paid.payments,
            paid.others.len(),
            both + itself,
        ]);
        assert_eq!(json!(row[..8]), want, "{account}");
    }
    // The first account is the one that received the most.
    let most = (received.iter())
        .max_by(|a, b| a.1.amount.total_cmp(&b.1.amount))
        .unwrap();
    assert_eq!(table[0][0], *most.0);
}

/// `--by` ranks by each column of the result, the highest first and equal values in the order
/// of the table, on a document and in a pipe; a pipe without `--top` has every row.
///
/// It fails when `--by` is not read, or ranks by the column that is first without it.
#[test]
fn each_column_ranks_the_rows() {
    let rows = payments();
    let directed = graph("by", &rows, &["--directed", "--weight", "amount"]);
    let undirected = graph("by-both", &rows, &["--undirected", "--weight", "amount"]);
    for (dir, count) in [(directed, 7), (undirected, 3)] {
        let plain = stdout(&run(&dir, &["run", "degrees", "payments.eg"]));
        let mut lines = plain.lines();
        let columns: Vec<&str> = lines.next().unwrap().split('\t').collect();
        assert_eq!(columns.len(), 1 + count);
        let table: Vec<Vec<f64>> = lines
            .map(|line| line.split('\t').map(|x| x.parse().unwrap()).collect())
            .collect();
        for (k, by) in columns.iter().enumerate().skip(1) {
            let mut want: Vec<&Vec<f64>> = table.iter().collect();
            want.sort_by(|a, b| b[k].total_cmp(&a[k]));
            let nodes = |n: usize| want[..n].iter().map(|row| row[0]).collect::<Vec<_>>();
            let (names, got) = result(&dir, &["--top", "7", "--by", by]);
            assert_eq!(names[1..=count], columns[1..], "{by}");
            let got: Vec<f64> = got.iter().map(|row| row[0].as_f64().unwrap()).collect();
            assert_eq!(got, nodes(7), "{by}");
            let piped = stdout(&run(&dir, &["run", "degrees", "payments.eg", "--by", by]));
            let got: Vec<f64> = (piped.lines().skip(1))
                .map(|line| line.split('\t').next().unwrap().parse().unwrap())
                .collect();
            assert_eq!(got, nodes(table.len()), "{by}");
        }
    }
}

/// A name that is no column to rank by is refused before any work, with those there are, by
/// `run` and by `explain`; so is a column of nodes.
#[test]
fn a_column_that_ranks_nothing_is_refused_with_those_that_do() {
    let dir = graph("no-by", &payments(), &["--directed", "--weight", "amount"]);
    for (verb, call, by, headline, command, note) in [
        (
            "run",
            &["degrees", "payments.eg"][..],
            "amount",
            "degrees has no column amount to rank by.",
            "--by in_weight",
            "or in_edges, in_degree, out_weight, out_edges, out_degree, degree",
        ),
        (
            "explain",
            &["bfs", "payments.eg", "1"],
            "parent",
            "bfs has no column parent to rank by.",
            "--by distance",
            "",
        ),
        (
            "run",
            &["components", "payments.eg"],
            "component",
            "components has no column component to rank by.",
            "--by nodes",
            "",
        ),
    ] {
        let out = run(&dir, &[&[verb], call, &["--by", by, "--json"]].concat());
        assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
        let doc = document(&out);
        assert_eq!(doc["error"], "UsageError");
        assert_eq!(doc["message"], headline);
        let way = &doc["ways_forward"][0];
        assert_eq!(
            (&way["command"], &way["note"]),
            (&json!(command), &json!(note))
        );
    }
}

/// Finite amounts whose total does not fit in a double are refused as `pagerank` refuses them,
/// and no row has an infinite sum or none: also when only the sum on the way does not fit, and
/// the exact one, -1.7e308, does. `--no-weight` runs.
#[test]
fn amounts_whose_total_does_not_fit_in_a_double_are_refused() {
    let dir = dir("degrees", "too-large");
    for rows in [
        "a,b,1.7e308\na,b,1.7e308\nc,b,1\n",
        "a,b,1.7e308\nc,b,1.7e308\nd,b,-1.7e308\nd,b,-1.7e308\nd,b,-1.7e308\n",
    ] {
        fs::write(dir.join("t.csv"), format!("sender,receiver,amount\n{rows}")).unwrap();
        let out = run(
            &dir,
            &["ingest", "t.csv", "--weight", "amount", "--overwrite"],
        );
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
        for name in ["degrees", "pagerank"] {
            let out = run(&dir, &["run", name, "t.eg"]);
            assert_eq!(out.status.code(), Some(3), "{name}: {}", stdout(&out));
            let said = "Cannot use amount as a weight: it has a total too large to sum.";
            assert!(stderr(&out).contains(said), "{name}: {}", stderr(&out));
            let out = run(&dir, &["run", name, "t.eg", "--no-weight"]);
            assert_eq!(out.status.code(), Some(0), "{name}: {}", stderr(&out));
        }
    }
}

/// A graph with no weight whose pairs have one edge each has no column that says the same as
/// another: the degrees alone.
#[test]
fn a_graph_of_single_edges_with_no_weight_has_the_degrees_alone() {
    let rows = [(1, 2, 4), (3, 2, 4), (2, 1, 4), (4, 1, 4)];
    let dir = graph("short", &rows, &["--directed"]);
    let (columns, rows) = result(&dir, &["--top", "2"]);
    assert_eq!(
        columns,
        ["node", "in_degree", "out_degree", "degree", "rank"]
    );
    assert_eq!(json!(rows), json!([[1, 2, 1, 2, 1], [2, 2, 1, 2, 2]]));
    let dir = graph(
        "short-undirected",
        &[(1, 2, 4), (3, 2, 4)],
        &["--undirected"],
    );
    let (columns, _) = result(&dir, &[]);
    assert_eq!(columns, ["node", "degree"]);
}

/// On a terminal the first rows are those that come first, in no more than 80 columns: the
/// column that ranks them is always there, and those that have no room are named under the
/// table, with what each word counts. The help says the same words.
///
/// It fails when the rows are those of the first nodes, when a line is wider than the
/// terminal, and when a column is left out in silence.
#[expect(clippy::print_stderr, reason = "a skipped test says so")]
#[test]
fn a_terminal_shows_who_comes_first_and_names_what_it_leaves_out() {
    // Identifiers as wide as those of an account of a chain.
    let more = ["--directed", "--weight", "amount"];
    let dir = graph_of("terminal", &payments(), |i| format!("0x{i:0>40}"), &more);
    let env = [("LANG", "C.UTF-8"), ("TERM", "dumb")];
    let shown = |more: &[&str]| {
        let args = [&["run", "degrees", "payments.eg"], more].concat();
        in_terminal(&dir, &args, &env).map(|text| text.replace('\r', ""))
    };
    let Some(first) = shown(&[]) else {
        eprintln!("no `script` here: the terminal was not checked");
        return;
    };
    let lines: Vec<&str> = first.lines().collect();
    assert!(lines.iter().all(|l| l.chars().count() <= 80), "{first}");
    let header: Vec<&str> = lines[0].split_whitespace().collect();
    assert_eq!(header[..2], ["node", "in_weight"]);
    assert_eq!(header.last(), Some(&"rank"));
    let (_, best) = result(&dir, &["--top", "1"]);
    let cells: Vec<&str> = lines[1].split_whitespace().collect();
    let amount = cells[1].replace(',', "").parse::<f64>().unwrap();
    assert!(
        (amount - best[0][1].as_f64().unwrap()).abs() <= 0.5,
        "{first}"
    );
    assert!(cells[0].contains('…'), "{first}");
    for said in [
        "10 of 60 rows shown, the highest in_weight first · weighted by amount\n",
        "degree: distinct neighbours · edges: each edge · weight: the sum of amount\n",
        "not shown: ",
        ", degree · all with --out degrees.parquet\n",
    ] {
        assert!(first.contains(said), "{said:?} in\n{first}");
    }
    let named = first.split("not shown: ").nth(1).unwrap();
    let named: Vec<&str> = named.split(" · ").next().unwrap().split(", ").collect();
    let mut all = [&header[1..header.len() - 1], &named[..]].concat();
    all.sort_unstable();
    let (mut columns, _) = result(&dir, &[]);
    columns.remove(0);
    columns.sort_unstable();
    assert_eq!(all, columns);
    let by = shown(&["--by", "degree", "--top", "3"]).unwrap();
    let header: Vec<&str> = by.lines().next().unwrap().split_whitespace().collect();
    assert_eq!(header[..3], ["node", "degree", "in_weight"]);
    assert!(
        by.contains("3 of 60 rows shown, the highest degree first"),
        "{by}"
    );
    // Without a weight, and with single edges, a word that names no column is not said.
    let bare = shown(&["--no-weight"]).unwrap();
    let words = "\ndegree: distinct neighbours · edges: each edge\n";
    assert!(bare.contains(words), "{bare}");
    let help = stdout(&run(&dir, &["run", "--help"]));
    let words = "\nIn the columns of degrees\n  degree                distinct neighbours\n  \
                 edges                 each edge\n  weight                the sum of the weight \
                 column\n";
    assert!(help.contains(words), "{help}");
}

/// The plan counts each column, and what ranks the rows: at the smallest budget that a refusal
/// names, and with one byte less, `degrees` with all its columns runs and is refused; and it runs
/// at the one that is typed when it prints every row, in a pipe, in the order of a column.
///
/// It fails when the plan leaves out a column of the result, what reads the number of edges of
/// each pair, or the order of rows that no `--top` cuts.
#[test]
fn the_smallest_budget_that_is_named_holds_every_column() {
    // Enough accounts that the order of the rows, 8 bytes each, is far more than the megabyte to
    // which a message rounds a budget up.
    let accounts = 500_000;
    let ring = (0..accounts).map(|i| (i, (i + 1) % accounts, 4));
    let twice: Vec<Payment> = ring.clone().chain(ring).collect();
    let dir = graph("budget", &twice, &["--directed", "--weight", "amount"]);
    let mut smallest = Vec::new();
    for more in [&[][..], &["--no-weight"]] {
        let at = |budget: &str| {
            let call = [
                "run",
                "degrees",
                "payments.eg",
                "--json",
                "--memory",
                budget,
            ];
            run(&dir, &[&call[..], more].concat())
        };
        let refused = document(&at("26MB"));
        let named = refused["smallest_budget_bytes"]
            .as_u64()
            .unwrap_or_else(|| panic!("{more:?}: {refused}"));
        let out = at(&named.to_string());
        assert_eq!(out.status.code(), Some(0), "{more:?}: {}", stderr(&out));
        let below = at(&(named - 1).to_string());
        assert_eq!(below.status.code(), Some(4), "{more:?}");
        assert_eq!(document(&below)["smallest_budget_bytes"], named, "{more:?}");
        smallest.push(named);
    }
    // The sums of the amounts in and out, 8 bytes each for a node.
    let sums = 2 * 8 * u64::from(accounts);
    assert!(smallest[0] >= smallest[1] + sums, "{smallest:?}");

    let at = |budget: &str| {
        let call = ["run", "degrees", "payments.eg", "--by", "out_degree"];
        run(&dir, &[&call[..], &["--memory", budget]].concat())
    };
    let refused = stderr(&at("26MB"));
    let mut words = refused.split_whitespace();
    words.find(|word| *word == "--memory").expect(&refused);
    let out = at(words.next().unwrap());
    assert_eq!(out.status.code(), Some(0), "{refused}{}", stderr(&out));
}
