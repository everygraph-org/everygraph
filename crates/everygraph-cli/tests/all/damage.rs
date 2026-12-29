// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a person sees of a graph file that a copy or an old disk changed
//! (`docs/ux-contract.md`, "A damaged graph file"): each operation and the export give what
//! they give on the whole file, or end with exit status 5 and the name of the section.

#![forbid(unsafe_code)]

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use everygraph_core::MemorySource;
use everygraph_format::container::Container;
use everygraph_kernels::operation::Type;
use everygraph_oracle::rng::SplitMix64;

use crate::support::{dir, document, run, stderr};

const NODES: u32 = 4_000;

/// Runs `args` with a file `out` of rows, on `g.eg`, and returns the rows, or the damaged
/// section that the error names; `None` where the operation does not run on this graph.
fn rows(dir: &Path, args: &[String]) -> Option<Result<Vec<u8>, String>> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let ran = run(dir, &[&args[..], &["--out", "rows.csv", "--json"]].concat());
    let doc = document(&ran);
    let path = dir.join("rows.csv");
    if ran.status.success() {
        let rows = fs::read(&path).unwrap();
        fs::remove_file(&path).unwrap();
        return Some(Ok(rows));
    }
    if ran.status.code() == Some(2) {
        return None;
    }
    assert_eq!(ran.status.code(), Some(5), "{args:?}: {}", stderr(&ran));
    assert_eq!(doc["error"], "CorruptFile", "{args:?}: {doc}");
    assert!(
        doc["message"].as_str().unwrap().contains("g.eg is damaged"),
        "{doc}"
    );
    let way = &doc["ways_forward"][0]["command"];
    assert_eq!(way, "everygraph verify g.eg", "{doc}");
    assert!(!path.exists(), "{args:?} left rows");
    let section = doc["section"].as_str();
    let section = section.unwrap_or_else(|| panic!("{args:?}: {doc}"));
    Some(Err(section.to_owned()))
}

/// Fails if a command keeps a result, or leaves rows, that it computed from a file whose
/// damage it found, and if an error of a read ends with another exit status.
#[test]
fn a_command_on_a_damaged_file_ends_with_status_5_and_keeps_nothing() {
    let dir = dir("damage", "commands");
    let mut rng = SplitMix64::new(1141);
    let mut text = "from,to,cost,at\n".to_owned();
    for i in 0..3 * NODES {
        let (u, v) = (i % NODES, rng.below_u32(NODES));
        let (cost, at) = (f64::from(rng.below_u32(64)) / 16.0, rng.below(1 << 40));
        writeln!(text, "node-{u},node-{v},{cost},{at}").unwrap();
    }
    fs::write(dir.join("in.csv"), text).unwrap();
    let ingest = "ingest in.csv --out g.eg --directed --weight cost --time at";
    let made = run(&dir, &ingest.split(' ').collect::<Vec<_>>());
    assert!(made.status.success(), "{}", stderr(&made));

    let kept: Vec<String> = ["run", "pagerank", "g.eg", "--damping", "0.5"]
        .map(Into::into)
        .into();
    rows(&dir, &kept).unwrap().unwrap();
    let path = dir.join("g.eg");
    let whole = fs::read(&path).unwrap();
    // Each node, looked up by its identifier.
    let set: String = (0..NODES).map(|v| format!("node-{v}\n")).collect();
    fs::write(dir.join("set.txt"), set).unwrap();
    let looked_up = ["run", "pagerank", "g.eg", "--personalize", "set.txt"].map(Into::into);
    let export = vec!["export".into(), "g.eg".into()];
    let mut commands = vec![kept, looked_up.into(), export];
    for entry in everygraph_engine::operations() {
        let mut args = vec!["run".to_owned(), entry.name.to_owned(), "g.eg".to_owned()];
        args.extend(entry.flag.map(|flag| format!("--{flag}")));
        for p in entry
            .params
            .iter()
            .filter(|p| p.ty == Type::Node && p.default.is_none())
        {
            args.extend([format!("--{}", p.name), "node-7".into()]);
        }
        commands.push(args);
    }
    let commands: Vec<_> = (commands.into_iter())
        .filter_map(|args| {
            fs::write(&path, &whole).unwrap();
            let expected = rows(&dir, &args)?.unwrap();
            Some((args, expected))
        })
        .collect();

    let file = Container::open(MemorySource::new(&whole[..])).unwrap();
    for section in file.entries().iter().filter(|e| e.len > 0) {
        let at = usize::try_from(section.offset + rng.below(section.len)).unwrap();
        let mut damaged = whole.clone();
        damaged[at] ^= 1 << rng.below(8);
        let mut found = false;
        for (args, expected) in &commands {
            fs::write(&path, &damaged).unwrap();
            match rows(&dir, args).unwrap() {
                Ok(rows) => assert!(rows == *expected, "{args:?}: {}, byte {at}", section.name),
                Err(name) => {
                    assert_eq!(name, *section.name, "{args:?}, byte {at}");
                    assert!(
                        fs::read(&path).unwrap() == damaged,
                        "{args:?} wrote to the file"
                    );
                    found = true;
                }
            }
        }
        // One of them reads the whole of each of these.
        let read = [
            ".data",
            ".index",
            "out.events",
            "pair/arrow/cost",
            "ids.keys",
            "ids.slot_to_id",
            "arrow/pagerank",
        ];
        let read = read.iter().any(|part| section.name.ends_with(part));
        assert!(found || !read, "{} is not read", section.name);
    }
}
