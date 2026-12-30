// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What the tests of the command share: running it, a directory per test, and the
//! closed checks of its JSON documents.

#![allow(dead_code, reason = "each test file uses part of it")]

pub mod schema;

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

/// A word as a suggested command writes it: in the quotes that the shells of the system read,
/// where it needs them.
pub use everygraph_host::text::shell_word as quoted;

/// Runs the command in `dir` with standard input closed (S-4), and no budget from the
/// environment.
pub fn run(dir: &Path, args: &[&str]) -> Output {
    run_with(dir, args, &[])
}

/// The same, with the variables `env` set.
pub fn run_with(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    command(dir, args, env).output().unwrap()
}

/// [`run`] of a call that reads `input` from its standard input.
pub fn run_reading(dir: &Path, args: &[&str], input: &[u8]) -> Output {
    let mut child = (command(dir, args, &[]).stdin(Stdio::piped()))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(input).unwrap();
    drop(stdin);
    child.wait_with_output().unwrap()
}

/// [`run`] of a call that says little and could wait for ever: one that has not ended after
/// a minute is killed, and fails the test.
pub fn run_to_its_end(dir: &Path, args: &[&str]) -> Output {
    let mut child = (command(dir, args, &[]).stdout(Stdio::piped()))
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let limit = Instant::now() + Duration::from_secs(60);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > limit {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("{args:?} still waits");
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    child.wait_with_output().unwrap()
}

/// The command that [`run`] runs, not started.
pub fn command(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_everygraph"));
    command
        .current_dir(dir)
        .args(args)
        .stdin(Stdio::null())
        .env_remove("NO_COLOR")
        .env_remove("EVERYGRAPH_MEMORY")
        .env("LANG", "C.UTF-8")
        .envs(env.iter().copied());
    command
}

/// A fresh directory for one test.
pub fn dir(group: &str, name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(group)
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

pub fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// Standard output as one JSON document, and nothing else (S-2).
pub fn document(out: &Output) -> serde_json::Value {
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}{}", stdout(out), stderr(out)))
}

/// The run facts `facts` name where the run ran (ADR 0035, decision 8): on Linux the
/// kernel's release as `/proc` gives it and the file system of the data, and where the
/// process is in a group of cgroup v2, what the kernel held for it at the run's start.
pub fn ran_on(facts: &serde_json::Value) {
    let system = &facts["system"];
    assert!(system["page_bytes"].as_u64().unwrap() > 0, "{facts}");
    if cfg!(target_os = "linux") {
        let release = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap();
        assert_eq!(system["kernel"], release.trim(), "{facts}");
        assert!(system["data_fs"].is_string(), "{facts}");
    }
    let start = &facts["kernel_start"];
    if system["cgroup"] == 2 {
        assert!(start["pagetables"].is_u64(), "{facts}");
    } else {
        assert!(start.is_null(), "{facts}");
    }
}

/// Runs `args` in a pseudo-terminal through util-linux `script`, with `env`; returns
/// what the terminal showed, or `None` where `script` is not there. The command succeeds.
pub fn in_terminal(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Option<String> {
    let command = std::iter::once(env!("CARGO_BIN_EXE_everygraph"))
        .chain(args.iter().copied())
        .collect::<Vec<_>>()
        .join(" ");
    let out = Command::new("script")
        .current_dir(dir)
        .args(["-q", "-e", "-c", &command, "/dev/null"])
        .envs(env.iter().copied())
        .output()
        .ok()?;
    let shown = String::from_utf8_lossy(&out.stdout).into_owned();
    // The `script` of another system than Linux has other options.
    if cfg!(not(target_os = "linux")) && !out.status.success() {
        return None;
    }
    assert!(out.status.success(), "{command}: {shown}");
    Some(shown)
}
