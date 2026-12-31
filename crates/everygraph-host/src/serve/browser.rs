// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The browser of this computer.

use std::env;
use std::io::Write as _;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// How long a program that opens a browser has to say that it cannot.
const SAYS_NO: Duration = Duration::from_millis(500);

/// Opens `url` in the browser of who uses this computer, `false` where there is none, as over SSH.
/// `BROWSER` names another one, as `xdg-open` reads it: a program, perhaps with arguments, one of
/// which may have `%s` for the address. macOS has no such custom.
#[must_use]
pub fn browse(url: &str) -> bool {
    let has = |name| env::var_os(name).is_some_and(|value| !value.is_empty());
    let screen = has("DISPLAY") || has("WAYLAND_DISPLAY");
    let is_far = has("SSH_CONNECTION") && !screen;
    if cfg!(target_os = "macos") {
        // All users can list the arguments of a program, and not what it reads.
        let script = format!("open location \"{url}\"\n");
        return !is_far && starts(&["osascript".to_owned()], &script);
    }
    match chosen(&env::var("BROWSER").unwrap_or_default(), url) {
        words if !words.is_empty() => starts(&words, ""),
        _ if is_far => false,
        _ if cfg!(windows) => starts(
            &["rundll32", "url.dll,FileProtocolHandler", url].map(str::to_owned),
            "",
        ),
        _ => screen && starts(&["xdg-open", url].map(str::to_owned), ""),
    }
}

/// The program that `browser`, the value of `BROWSER`, names, and its arguments with `url`; empty
/// where it names none.
fn chosen(browser: &str, url: &str) -> Vec<String> {
    let words: Vec<&str> = match cfg!(windows) {
        // A path there has colons and spaces of its own.
        true => Vec::from_iter((!browser.is_empty()).then_some(browser)),
        // By custom it is a list.
        false => (browser.split(':').next().unwrap_or_default())
            .split_ascii_whitespace()
            .collect(),
    };
    let mut with: Vec<String> = words.iter().map(|word| word.replace("%s", url)).collect();
    if !words.is_empty() && !words.iter().any(|word| word.contains("%s")) {
        with.push(url.to_owned());
    }
    with
}

/// Whether the program `with`, and its arguments, opens an address, which it may read in `input`: it
/// goes on, or ends well.
fn starts(with: &[String], input: &str) -> bool {
    let mut command = Command::new(&with[0]);
    command.args(&with[1..]);
    command.stdin(if input.is_empty() {
        Stdio::null()
    } else {
        Stdio::piped()
    });
    command.stdout(Stdio::null()).stderr(Stdio::null());
    // Ctrl-C stops the server, and not a browser that was started for it.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    command.spawn().is_ok_and(|mut program| {
        let wrote = program
            .stdin
            .take()
            .is_none_or(|mut to| to.write_all(input.as_bytes()).is_ok());
        goes_on(program) && wrote
    })
}

fn goes_on(mut program: Child) -> bool {
    let since = Instant::now();
    while since.elapsed() < SAYS_NO {
        match program.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => thread::sleep(Duration::from_millis(10)),
            Err(_) => return false,
        }
    }
    // It is waited for, so that it leaves nothing in the table of the system.
    let _ = thread::Builder::new()
        .name("browser".into())
        .spawn(move || program.wait());
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(unix)]
    fn the_browser_that_is_chosen_has_its_arguments_and_the_address_in_its_place() {
        for (browser, with) in [
            ("", &[][..]),
            (":firefox", &[]),
            ("firefox", &["firefox", "URL"]),
            ("firefox:lynx", &["firefox", "URL"]),
            ("firefox --new-window", &["firefox", "--new-window", "URL"]),
            ("firefox --app=%s -n", &["firefox", "--app=URL", "-n"]),
        ] {
            assert_eq!(chosen(browser, "URL"), with, "{browser}");
        }
    }
}
