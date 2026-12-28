// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The `main` of a test binary whose one test must be the only thread of its process.
//! The counting allocator's counts are global, and libtest runs a test on a thread of
//! its own while its main thread records it: under load, 900 bytes of that record were
//! counted in the test's measure. Such a binary is a `[[test]]` with
//! `harness = false` in `Cargo.toml`, and its `main` calls [`main`], which runs the test
//! on the main thread and answers the part of libtest's command line that `cargo test`
//! and `cargo nextest` use.

/// Runs `test`, named `name`, as libtest would with these arguments: `--list` names it,
/// `--ignored` selects nothing (the test is not ignored), and the filters and `--skip`
/// match its name, in full with `--exact`. A failed test panics.
#[expect(
    clippy::print_stdout,
    reason = "a test binary's output, as libtest prints it"
)]
pub fn main(name: &str, test: fn()) {
    let mut args = std::env::args().skip(1);
    let (mut list, mut ignored, mut exact) = (false, false, false);
    let (mut filters, mut skips) = (Vec::new(), Vec::new());
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--list" => list = true,
            "--ignored" => ignored = true,
            "--exact" => exact = true,
            "--skip" => skips.extend(args.next()),
            "--color" | "--format" | "--logfile" | "--shuffle-seed" | "--test-threads" | "-Z" => {
                args.next();
            }
            flag if flag.starts_with('-') => {}
            _ => filters.push(arg),
        }
    }
    let matches = |f: &String| {
        if exact {
            f == name
        } else {
            name.contains(f.as_str())
        }
    };
    let selected = !ignored
        && (filters.is_empty() || filters.iter().any(matches))
        && !skips.iter().any(matches);
    if list {
        if selected {
            println!("{name}: test");
        }
    } else if selected {
        test();
        println!("test {name} ... ok");
    }
}
