// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `everygraph map` and `everygraph open`, as a person runs them: what they print (`design/preview/
//! map.md`), a map that is stopped or killed and goes on, its budget in a control group of that size,
//! and the address that a browser is started with. The phases and the server have their own tests in
//! `everygraph-host`; the page in a browser, in `viewer/tests/browser/command.spec.ts`.

use std::fmt::Write as _;
use std::path::Path;
use std::process::Command;

use everygraph_io::FileSource;
use everygraph_map::egmap::{MapReader, Metadata};
use serde_json::json;

use crate::commands::{PAGE, golden, masked};
use crate::support::{dir, document, run, run_with, schema, stderr, stdout};

/// The rows of `groups` groups of `size` nodes, each with links to its own group and one to the next.
fn rows(groups: u32, size: u32) -> String {
    let mut text = "payer,payee,amount\n".to_owned();
    for v in 0..groups * size {
        let (group, at) = (v / size, v % size);
        for i in 1..=5 {
            let to = group * size + (at + i * i + v % 3) % size;
            let _ = writeln!(text, "p{v},p{to},{}", v % 7 + 1);
        }
        let _ = writeln!(text, "p{v},p{},1", (v + size + v % 11) % (groups * size));
    }
    text
}

/// Reads `text` into the graph `name`.eg of `dir`.
fn ingested(dir: &Path, name: &str, text: &str, more: &[&str]) {
    let file = format!("{name}.csv");
    std::fs::write(dir.join(&file), text).unwrap();
    let args = [&["ingest", &file, "--undirected", "--overwrite"], more].concat();
    let out = run(dir, &args);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
}

fn metadata(path: &Path) -> Metadata {
    let map = MapReader::open(FileSource::open(path).unwrap()).unwrap();
    map.metadata().clone()
}

/// One run of `everygraph map`, from its first plan to a map that is there and is served, and each
/// case where there is none.
#[test]
fn golden_transcripts_of_a_map() {
    let dir = dir("map", "golden");
    ingested(&dir, "pay", &rows(12, 30), &["--weight", "amount"]);
    ingested(&dir, "links", "a,b\nx,y\ny,z\nx,y\n", &[]);
    ingested(&dir, "empty", "a,b\n", &["--header", "yes"]);
    std::fs::write(dir.join("links.egmap"), "notes").unwrap();
    let mut md = "# Golden transcripts of the map\n\nWritten by `tests/all/map.rs` \
         (`EVERYGRAPH_BLESS=1` writes them again); checked by\n\
         `docs/tools/check_transcripts.py`. Times are masked.\n\n\
         Piped: standard output, then standard error.\n"
        .to_owned();
    let mut session = |args: &[&str], status: i32| {
        let out = run_with(&dir, args, &[PAGE]);
        let shown = masked(&stdout(&out)) + &masked(&stderr(&out));
        let shown = shown.lines().filter(|line| !of_the_machine(line));
        let shown: Vec<String> = shown.map(aligned).collect();
        let _ = write!(
            md,
            "\n```console\n$ everygraph {}\n{}\n$ echo $?\n{}\n```\n",
            args.join(" "),
            shown.join("\n"),
            out.status.code().unwrap()
        );
        assert_eq!(out.status.code(), Some(status), "{shown:?}");
    };
    session(&["open", "pay.eg"], 1);
    session(&["map", "pay.eg", "--memory", "1GB", "--dry-run"], 0);
    session(&["map", "pay.eg", "--memory", "1GB"], 0);
    session(&["map", "pay.eg"], 0);
    session(&["map", "pay.eg", "--name", "Payments"], 0);
    session(&["map", "pay.eg", "--no-weight", "--memory", "1MB"], 4);
    let other = ["map", "pay.eg", "--no-weight", "--memory", "1GB"];
    assert_eq!(run(&dir, &other).status.code(), Some(0));
    session(&["info", "pay.eg"], 0);
    session(&["map", "links.eg"], 1);
    session(&["map", "links.eg", "--memory", "1GB", "--overwrite"], 0);
    session(&["map", "empty.eg", "--memory", "1GB"], 0);
    session(&["map", "pay.csv"], 5);
    session(&["open", "pay.csv"], 5);
    golden("map.md", &md);
}

/// The refusals whose words are not the same on each system: what a shell quotes, and what the system
/// says of a file that is not there.
#[test]
fn a_name_of_two_lines_and_a_map_that_is_not_there_are_refused() {
    let dir = dir("map", "refused");
    ingested(&dir, "pay", &rows(4, 10), &[]);
    for (args, status, said, way) in [
        (
            &["map", "pay.eg", "--name", "one\ntwo"][..],
            2,
            "error: --name has more than one line.\n",
            "    --description TEXT      for a longer text; it is one line too\n",
        ),
        (
            &["open", "none.eg"],
            1,
            "error: Cannot read none.eg: ",
            "    check the path, and that the file can be read\n",
        ),
    ] {
        let out = run(&dir, args);
        let shown = stderr(&out);
        assert_eq!(out.status.code(), Some(status), "{shown}");
        assert!(shown.starts_with(said) && shown.contains(way), "{shown}");
        assert!(shown.ends_with("\nNothing was changed.\n"), "{shown}");
        assert_eq!(stdout(&out), "");
    }
}

/// The line of a plan that holds the figures of the machine.
fn of_the_machine(line: &str) -> bool {
    line.starts_with("  machine ")
}

/// The line of a phase whose time is masked: the spaces before it are as many as its digits leave.
fn aligned(line: &str) -> String {
    match line.strip_suffix("<time>") {
        Some(phase) if line.starts_with("  ") => format!("{:<52}<time>", phase.trim_end()),
        _ => line.to_owned(),
    }
}

/// While another program makes the map, or writes to the graph's file, the way on is to wait for it,
/// and the refusal names the file that the person knows. A smaller budget after `--recompute` says to
/// leave that out. Each leaves the files as they were.
#[test]
fn a_map_says_what_to_do_about_what_stops_it() {
    let dir = dir("map", "stops");
    ingested(&dir, "pay", &rows(4, 10), &[]);
    let refused = |args: &[&str], status| {
        let out = run(&dir, &[&["map", "pay.eg"], args].concat());
        assert_eq!(out.status.code(), Some(status), "{}", stderr(&out));
        stderr(&out)
    };
    let wait = "run the same command again once it has finished\n";
    for (held, file) in [("pay.egmap.partial", "pay.egmap"), ("pay.eg", "pay.eg")] {
        let other = everygraph_io::FileSink::open(dir.join(held));
        let other = other.or_else(|_| everygraph_io::FileSink::create(dir.join(held)));
        let said = refused(&["--memory", "1GB"], 1);
        assert!(
            said.contains(&format!("Another program is writing {file}.\n")),
            "{said}"
        );
        assert!(said.contains(wait) && !said.contains("partial"), "{said}");
        drop(other.unwrap());
    }
    assert_eq!(run(&dir, &["map", "pay.eg"]).status.code(), Some(0));
    // Enough for the first three phases, and not for the last.
    let said = refused(&["--recompute", "--memory", "22MB"], 4);
    let last = said.split_whitespace().collect::<Vec<_>>().join(" ");
    let way = "Kept communities, hierarchy, layout in pay.eg: run the same command without \
               --recompute and with more memory.";
    assert!(
        last.contains("Not enough memory to go on.") && last.ends_with(way),
        "{said}"
    );
}

/// The options that say what a map is, in the file, as two of its readers read them (the third, that
/// of the viewer: `viewer/tests/browser/command.spec.ts`). Without them, the names of the files; and
/// a map that is there keeps those that it has.
#[test]
#[expect(clippy::print_stderr, reason = "a test says what it could not check")]
fn a_map_says_its_name_and_its_source() {
    let dir = dir("map", "texts");
    ingested(&dir, "pay", &rows(4, 10), &["--weight", "amount"]);
    let map = dir.join("pay.egmap");
    let made = |args: &[&str]| {
        let out = run(&dir, &[&["map", "pay.eg", "--json"], args].concat());
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
        let document = document(&out);
        schema::check("file", &document).unwrap();
        let bytes = std::fs::metadata(&map).unwrap().len();
        let file = json!({"path": "pay.egmap", "kind": "map", "bytes": bytes});
        assert_eq!(document["made"], file, "{document}");
        let is = metadata(&map);
        let said = [&*is.name, &is.description, &is.attribution].map(str::to_owned);
        let mut shown = document["map"].clone();
        assert_eq!(shown["weight"].take(), "amount");
        let of = json!({
            "name": said[0], "description": said[1], "credit": said[2], "weight": null,
        });
        assert_eq!(shown, of);
        let tool = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tools/egmap.py");
        let python = Command::new("python3")
            .args(["-I", tool, "dump"])
            .arg(&map)
            .output();
        match python {
            Ok(python) => {
                let dump: serde_json::Value = serde_json::from_slice(&python.stdout).unwrap();
                let read = &dump["metadata"];
                let read = ["name", "description", "attribution"].map(|key| read[key].clone());
                assert_eq!(
                    read,
                    said.clone().map(serde_json::Value::from),
                    "{}",
                    dump["error"]
                );
            }
            Err(e) => eprintln!("no python3 here: {e}: the second reader was not asked"),
        }
        let kept = document["kept"].as_array().unwrap().len();
        (said, kept)
    };
    let said = |texts: [&str; 3]| texts.map(str::to_owned);
    let planned = |of: &str| {
        let out = run(
            &dir,
            &["map", "pay.eg", "--dry-run", "--json", "--name", of],
        );
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
        let plan = document(&out);
        schema::check("plan", &plan).unwrap();
        let mut map = plan["map"].clone();
        let grows = map.as_object_mut().unwrap().remove("grows_bytes").unwrap();
        assert_eq!(grows == 0, map["planned"].is_null(), "{grows}");
        map
    };
    let phases = ["communities", "hierarchy", "layout", "tiles"];
    let mut plan = json!({
        "planned": "communities", "kept": [], "to_run": phases, "can_keep": true,
        "weight": "amount", "groups": "by amount: each pair counts the sum of amount",
    });
    assert_eq!(planned("new"), plan);
    assert_eq!(made(&[]), (said(["pay.eg", "", "pay.csv"]), 0));
    let name = ["--name", "Who pays \"whom\" \u{1f642}"];
    plan["planned"] = json!(null);
    (plan["kept"], plan["to_run"]) = (json!(phases[..3]), json!(["tiles"]));
    assert_eq!(planned("new"), plan);
    assert_eq!(made(&name), (said([name[1], "", "pay.csv"]), 3));
    let others = ["--description", "One month", "--credit", "The bank"];
    assert_eq!(made(&others), (said([name[1], "One month", "The bank"]), 3));
    // Asked again, it is up to date, and keeps its texts when it is built again.
    assert_eq!(made(&[]), (said([name[1], "One month", "The bank"]), 4));
    assert_eq!(
        made(&["--recompute", "--credit", ""]).0,
        said([name[1], "One month", ""])
    );
}

#[cfg(unix)]
mod signals {
    use std::io::{BufRead, BufReader, Lines, Read};
    use std::os::unix::fs::PermissionsExt;
    use std::process::{Child, ChildStderr, Stdio};

    use super::*;
    use crate::support::{self, command};

    /// A command that runs, and the lines that it prints on standard error. It ends with the test,
    /// also with one that fails.
    struct Running(Child, Lines<BufReader<ChildStderr>>);

    impl Drop for Running {
        fn drop(&mut self) {
            // Both do nothing to one that has ended and was waited for.
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    impl Running {
        fn new(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Self {
            let mut command = command(dir, args, env);
            for screen in ["DISPLAY", "WAYLAND_DISPLAY", "SSH_CONNECTION"] {
                command.env_remove(screen);
            }
            let command = command.stdout(Stdio::piped()).stderr(Stdio::piped());
            let mut child = command.spawn().unwrap();
            let lines = BufReader::new(child.stderr.take().unwrap()).lines();
            Self(child, lines)
        }

        /// The lines up to the first that starts with `start`, that one too.
        fn until(&mut self, start: &str) -> Vec<String> {
            let mut said = Vec::new();
            for line in self.1.by_ref().map(Result::unwrap) {
                let is_it = line.starts_with(start);
                said.push(line);
                if is_it {
                    return said;
                }
            }
            panic!("no line {start:?}: {said:?}")
        }

        fn signal(&self, name: &str) {
            let id = self.0.id().to_string();
            let kill = Command::new("kill").args([name, &id]).status();
            assert!(kill.unwrap().success());
        }

        /// Its status, what else it said, and its standard output.
        fn end(mut self) -> (Option<i32>, String, String) {
            let rest: Vec<String> = self.1.by_ref().map(Result::unwrap).collect();
            let mut out = String::new();
            self.0
                .stdout
                .take()
                .unwrap()
                .read_to_string(&mut out)
                .unwrap();
            (self.0.wait().unwrap().code(), rest.join("\n"), out)
        }
    }

    /// `docs/ux-contract.md` § 5.2 and § 8 for a map: it is stopped after its first phase and killed
    /// after its second, and each time the next run has what ended as `kept`. The map of the last has
    /// the bytes of one that nothing stopped, and nothing is left beside it.
    #[test]
    fn a_map_that_is_stopped_and_killed_goes_on_from_what_ended() {
        let dir = support::dir("map", "stopped");
        let text = rows(400, 60);
        for name in ["whole", "cut"] {
            std::fs::create_dir(dir.join(name)).unwrap();
            ingested(&dir.join(name), "g", &text, &["--weight", "amount"]);
        }
        let [whole, cut] = ["whole", "cut"].map(|name| dir.join(name));
        let args = ["map", "g.eg", "--json", "--memory", "1GB", "--threads", "2"];
        let out = run(&whole, &args);
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));

        let mut first = Running::new(&cut, &args, &[]);
        let said = first.until("  communities ");
        assert!(!said.last().unwrap().ends_with(" kept"), "{said:?}");
        first.signal("-INT");
        let (status, block, out) = first.end();
        assert_eq!(status, Some(130), "{block}");
        assert!(
            block.contains("Stopped at your request, during "),
            "{block}"
        );
        assert!(block.contains(" kept in g.eg; no g.egmap yet\n"), "{block}");
        let stop: serde_json::Value = serde_json::from_str(&out).unwrap();
        schema::check("stop", &stop).unwrap();
        let kept = stop["stopped"]["kept"].as_array().unwrap().clone();
        // The next phases are short: the signal may find one of them ended.
        assert!(kept.len() < 4 && kept[0] == "communities", "{stop}");

        // To run each phase again would make a third time what ended: the way on leaves that out.
        let mut other = Running::new(&cut, &[&args[..], &["--recompute"]].concat(), &[]);
        other.until("  communities ");
        other.signal("-INT");
        let (_, block, out) = other.end();
        let without = "continue:  run the same command without --recompute\n";
        assert!(block.contains(without), "{block}");
        let stop: serde_json::Value = serde_json::from_str(&out).unwrap();
        schema::check("stop", &stop).unwrap();
        let resume = &stop["stopped"]["resume"];
        assert_eq!(resume["without"], "--recompute");
        let command = resume["command"].as_str().unwrap();
        assert!(!command.contains("--recompute"), "{command}");

        // In a file that cannot be written nothing more is kept, whatever ends.
        let graph = cut.join("g.eg");
        let mode = |mode| std::fs::set_permissions(&graph, std::fs::Permissions::from_mode(mode));
        mode(0o444).unwrap();
        // No permission stops root.
        if std::fs::File::options().append(true).open(&graph).is_err() {
            let mut other = Running::new(&cut, &[&args[..], &["--recompute"]].concat(), &[]);
            other.until("  communities ");
            other.signal("-INT");
            let (_, block, _) = other.end();
            let nothing = "nothing: g.eg is unchanged; no g.egmap yet\n";
            assert!(block.contains(nothing), "{block}");
        }
        mode(0o644).unwrap();

        // The hierarchy ends in this run, or ended in the one before.
        let mut second = Running::new(&cut, &args, &[]);
        let said = second.until("  hierarchy ");
        assert!(
            said.iter()
                .any(|line| line.starts_with("  communities ") && line.ends_with(" kept"))
        );
        second.signal("-KILL");
        assert_eq!(second.end().0, None);

        let last = run(&cut, &args);
        assert_eq!(last.status.code(), Some(0), "{}", stderr(&last));
        let kept = document(&last)["kept"].clone();
        let phases = ["communities", "hierarchy", "layout"];
        let had = kept.as_array().unwrap().len();
        assert!(had >= 2 && kept == json!(phases[..had]), "{kept}");
        for phase in &phases[..had] {
            let line = stderr(&last);
            let line = line
                .lines()
                .find(|line| line.starts_with(&format!("  {phase} ")));
            assert!(line.unwrap().ends_with(" kept"), "{line:?}");
        }
        let map = |dir: &Path| std::fs::read(dir.join("g.egmap")).unwrap();
        assert!(map(&whole) == map(&cut), "the maps differ");
        let files = std::fs::read_dir(&cut).unwrap();
        let mut files: Vec<_> = files.map(|file| file.unwrap().file_name()).collect();
        files.sort();
        assert_eq!(files, ["g.csv", "g.eg", "g.egmap"]);
    }

    /// Each phase has what the kernel counts of it within the budget: the command runs in a control
    /// group of that size, without swap, where one that passed it would be killed. A smaller budget
    /// ends a phase before it works, and says what is kept; the larger one goes on from there.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_map_stays_in_a_control_group_of_the_size_of_its_budget() {
        use everygraph_memtest::cgroup;
        if !cgroup::required() {
            return;
        }
        let dir = support::dir("map", "group");
        ingested(&dir, "g", &rows(1_000, 60), &["--weight", "amount"]);
        let within = |megabytes: u32, args: &[&str]| {
            let memory = format!("{megabytes}MB");
            let map = ["map", "g.eg", "--threads", "2", "--json", "--memory"];
            cgroup::scope(u64::from(megabytes) * 1_000_000)
                .current_dir(&dir)
                .args(["--", env!("CARGO_BIN_EXE_everygraph")])
                .args(map)
                .arg(memory)
                .args(args)
                .output()
        };
        // Each budget is the smallest that the refusal before it names: how the last run ended, its
        // budget, and the phase and what was kept at each refusal.
        let climb = |args: &[&str]| {
            let (mut megabytes, mut refusals) = (20, Vec::new());
            loop {
                let out = within(megabytes, args).unwrap();
                let said = document(&out);
                if out.status.code() == Some(0) {
                    return (said, megabytes, refusals);
                }
                assert_eq!(
                    out.status.code(),
                    Some(4),
                    "{megabytes} MB: {}",
                    stderr(&out)
                );
                schema::check("error", &said).unwrap();
                let kept = said["kept"]["phases"].as_array().map_or(0, Vec::len);
                let line = "Kept communities, hierarchy, layout in g.eg: run the same command again \
                            with more memory.";
                let said_all = stderr(&out)
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                assert_eq!(said_all.ends_with(line), kept == 3, "{said_all}");
                refusals.push((said["step"].as_str().unwrap().to_owned(), kept));
                let ways = said["ways_forward"].as_array().unwrap();
                let needs = ways
                    .iter()
                    .filter_map(|way| way["needs_bytes"].as_u64())
                    .min();
                // The group is the whole machine: past it, the way is a larger one.
                let needs = needs.or(said["needs_bytes"].as_u64()).unwrap();
                let next = u32::try_from(needs.div_ceil(1_000_000)).unwrap();
                assert!(next > megabytes, "{said}");
                megabytes = next;
            }
        };
        // The communities need the most here, and nothing is kept before them.
        let (made, megabytes, refusals) = climb(&[]);
        assert_eq!(made["kept"], json!([]));
        assert!(
            refusals.contains(&("communities".to_owned(), 0)),
            "{refusals:?}"
        );
        // Another name needs the tiles again, in less memory than the communities.
        let (made, least, refusals) = climb(&["--name", "Again"]);
        assert_eq!(made["kept"], json!(["communities", "hierarchy", "layout"]));
        assert!(refusals.contains(&("tiles".to_owned(), 3)), "{refusals:?}");
        assert!(least < megabytes, "{least} {megabytes}");
    }

    /// The answer of the server at `address` to a request for `path`: its status line and the rest.
    #[cfg(target_os = "linux")]
    fn ask(address: &str, path: &str) -> (String, String) {
        use std::io::Write as _;
        let mut stream = std::net::TcpStream::connect(address).unwrap();
        let request =
            format!("GET {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n");
        stream.write_all(request.as_bytes()).unwrap();
        let mut answer = Vec::new();
        stream.read_to_end(&mut answer).unwrap();
        let answer = String::from_utf8_lossy(&answer).into_owned();
        let (head, body) = answer.split_once("\r\n\r\n").unwrap();
        (head.to_owned(), body.to_owned())
    }

    /// The server and the path of an address.
    #[cfg(target_os = "linux")]
    fn parts(url: &str) -> (&str, String) {
        let (address, path) = (url.strip_prefix("http://").unwrap().split_once('/')).unwrap();
        (address, format!("/{path}"))
    }

    /// M5 and M11: the map of a graph and a map file are served until Ctrl-C, whose status is 0; an
    /// older map says so; a port that is taken gives the next; and the browser is started with an
    /// address that leads there once, for the others who use the computer see it. On Linux alone:
    /// macOS has no `BROWSER`, and would show the page to who sits there.
    #[test]
    #[cfg(target_os = "linux")]
    fn open_serves_a_map_until_it_is_stopped() {
        let dir = support::dir("map", "open");
        ingested(&dir, "pay", &rows(4, 10), &[]);
        let out = run(&dir, &["map", "pay.eg"]);
        assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
        let program = dir.join("browser.sh");
        std::fs::write(&program, "#!/bin/sh\necho \"$1\" > asked.txt\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let browser = [("BROWSER", program.to_str().unwrap())];

        let mut open = Running::new(&dir, &["open", "pay.eg"], &browser);
        let said = open.until("Ctrl-C to stop.");
        let url = said[0].strip_prefix("Serving on ").unwrap();
        let opening = "For this computer only, and who has this address. Opening your browser.";
        assert_eq!(said[1..], [opening, "Ctrl-C to stop."]);
        let asked = loop {
            // On a busy machine the program can be later than the line.
            match std::fs::read_to_string(dir.join("asked.txt")) {
                Ok(asked) if asked.ends_with('\n') => break asked,
                _ => std::thread::sleep(std::time::Duration::from_millis(10)),
            }
        };
        let (address, path) = parts(url);
        let (to, once) = parts(asked.trim());
        assert!(address == to && path != once, "{url} {asked}");
        let (head, _) = ask(address, &once);
        assert!(
            head.contains(&format!("\r\nLocation: {path}\r\n")),
            "{head}"
        );
        for path in [&*once, "/", "/pay.egmap", "/etc/passwd"] {
            assert!(ask(address, path).0.starts_with("HTTP/1.1 404 "), "{path}");
        }

        // Another at the same time, of the file itself, and with no browser here.
        let mut second = Running::new(&dir, &["open", "pay.egmap"], &[("BROWSER", "")]);
        let said = second.until("Ctrl-C to stop.");
        let other = said[0].strip_prefix("Serving on ").unwrap();
        let port = parts(other).0.rsplit_once(':').unwrap().1.to_owned();
        assert_ne!(parts(other).0, address);
        assert_eq!(
            said[1..4],
            [
                "For this computer only, and who has this address.".to_owned(),
                "No browser opened here: open the address in one. From another computer, first:"
                    .to_owned(),
                format!("  ssh -L {port}:127.0.0.1:{port} THIS_COMPUTER"),
            ]
        );
        second.signal("-TERM");
        assert_eq!(second.end().0, Some(143));
        open.signal("-INT");
        let (status, rest, out) = open.end();
        assert_eq!((status, &*rest, &*out), (Some(0), "Stopped serving.", ""));

        // The graph changes, and the map is that of before.
        ingested(&dir, "pay", &rows(4, 11), &[]);
        let mut open = Running::new(&dir, &["open", "pay.eg", "--json"], &browser);
        std::fs::remove_file(dir.join("asked.txt")).unwrap();
        let said = open.until("Ctrl-C to stop.");
        let url = said[0].strip_prefix("Serving on ").unwrap().to_owned();
        assert_eq!(
            said[2..4],
            [
                "The map was built before the last change to pay.eg; to build it again:",
                "  everygraph map pay.eg",
            ]
        );
        assert!(
            ask(parts(&url).0, &parts(&url).1)
                .0
                .starts_with("HTTP/1.1 302 ")
        );
        open.signal("-INT");
        let (status, _, out) = open.end();
        let document: serde_json::Value = serde_json::from_str(&out).unwrap();
        let expected = json!({
            "schema": 1, "operation": "open", "serving": url, "map": "pay.egmap", "current": false,
        });
        assert_eq!((status, document), (Some(0), expected));
        assert!(!dir.join("asked.txt").exists(), "a browser with --json");
    }
}
