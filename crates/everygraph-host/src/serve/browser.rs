// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The browser of this computer.

use std::env;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// How long a program that opens a browser has to say that it cannot.
const SAYS_NO: Duration = Duration::from_millis(500);

/// Opens `url` in the browser of who uses this computer, `BROWSER` where that is set; `false` where
/// there is none, as over SSH.
#[must_use]
pub fn browse(url: &str) -> bool {
    let has = |name| env::var_os(name).is_some_and(|value| !value.is_empty());
    let screen = has("DISPLAY") || has("WAYLAND_DISPLAY");
    let is_far = has("SSH_CONNECTION") && !screen;
    let chosen = env::var("BROWSER").unwrap_or_default();
    // By custom it is a list where a path has no colon of its own.
    let first = chosen.split(':').next().filter(|_| cfg!(unix));
    let chosen = first.unwrap_or(&chosen);
    let with: &[&str] = if cfg!(windows) {
        &["rundll32", "url.dll,FileProtocolHandler"]
    } else if cfg!(target_os = "macos") {
        &["open"]
    } else {
        &["xdg-open"]
    };
    let is_there = !is_far && (screen || cfg!(windows) || cfg!(target_os = "macos"));
    match chosen {
        "" => is_there && starts(with, url),
        program => starts(&[program], url),
    }
}

/// Whether the program `with`, and its arguments, opens `url`: it goes on, or ends well.
fn starts(with: &[&str], url: &str) -> bool {
    let mut command = Command::new(with[0]);
    command.args(&with[1..]).arg(url);
    command.stdin(Stdio::null());
    command.stdout(Stdio::null()).stderr(Stdio::null());
    // Ctrl-C stops the server, and not a browser that was started for it.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    command.spawn().is_ok_and(goes_on)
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
