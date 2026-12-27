// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Clean stops of the command (`docs/ux-contract.md` § 5.2): SIGINT and SIGTERM ask the
//! work to stop at its next check (C-4, C-7), or for work with no checks of its own (a
//! whole-graph algorithm) end the process once the stop block is printed ([`Watch`]); a
//! second signal while the first is handled ends the process at once, with no message
//! (C-5).

use std::io::{self, Write};
use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::Duration;

use everygraph_host::render::{Event, Surface, render};
use everygraph_host::text::shell_word;
use serde_json::{Value, json};
use signal_hook::consts::{SIGINT, SIGTERM};
use signal_hook::flag;

use crate::output;
use crate::render::{Style, WIDTH};

/// Why the command stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reason {
    /// SIGINT, `Ctrl-C`.
    Interrupt,
    /// SIGTERM.
    Terminate,
}

impl Reason {
    /// The exit status (C-7).
    pub(crate) fn status(self) -> u8 {
        match self {
            Self::Interrupt => 130,
            Self::Terminate => 143,
        }
    }

    /// The reason in the stop document (§ 5.4).
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Interrupt => "interrupt",
            Self::Terminate => "terminate",
        }
    }
}

/// The signal that came, as its exit status; 0 for none.
static SIGNAL: OnceLock<Arc<AtomicUsize>> = OnceLock::new();

/// Handles SIGINT and SIGTERM from now on, once in the process. Without it, they end
/// the process (a hard stop).
///
/// # Errors
///
/// A handler cannot be installed.
pub(crate) fn handle() -> std::io::Result<()> {
    if SIGNAL.get().is_some() {
        return Ok(());
    }
    let signal = Arc::new(AtomicUsize::new(0));
    let any = Arc::new(AtomicBool::new(false));
    for (sig, reason) in [(SIGINT, Reason::Interrupt), (SIGTERM, Reason::Terminate)] {
        let status = i32::from(reason.status());
        // Registered first, so it sees the flag as the earlier signal left it.
        flag::register_conditional_shutdown(sig, status, Arc::clone(&any))?;
        flag::register(sig, Arc::clone(&any))?;
        flag::register_usize(sig, Arc::clone(&signal), usize::from(reason.status()))?;
    }
    let _ = SIGNAL.set(signal);
    Ok(())
}

/// The signal that asked to stop, if one did.
pub(crate) fn requested() -> Option<Reason> {
    match SIGNAL.get()?.load(Ordering::Relaxed) {
        130 => Some(Reason::Interrupt),
        143 => Some(Reason::Terminate),
        _ => None,
    }
}

/// The command as it was typed, each word quoted for a shell where it needs it: what
/// the stop block's `resume` quotes (§ 5.4).
pub(crate) fn typed() -> String {
    command(&arguments())
}

/// The words typed after `everygraph`.
pub(crate) fn arguments() -> Vec<String> {
    std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

/// `everygraph` and `words`, each quoted for a shell where it needs it.
pub(crate) fn command(words: &[String]) -> String {
    let words: Vec<String> = words.iter().map(|word| shell_word(word)).collect();
    format!("everygraph {}", words.join(" "))
}

/// Prints the stop block of `stopped` (the stop object of § 5.4), whose `written` line
/// is `written`, on standard error in `style`; with `json`, the stop document of the
/// job `job` of `operation` on standard output.
pub(crate) fn report(
    stopped: &Value,
    written: &str,
    (operation, job): (&str, &str),
    json: bool,
    style: Style,
) {
    let event = Event::Stopped { stopped, written };
    let text = render(&[event], Surface::Command, style, WIDTH);
    crate::progress::leave();
    let mut err = io::stderr().lock();
    let _ = writeln!(err, "{text}");
    let _ = err.flush();
    if json {
        let document = json!({
            "schema": 1,
            "job": job,
            "operation": operation,
            "stopped": stopped,
        });
        // The block has said it, and the status is that of the signal.
        let _ = output::document(&document);
    }
}

/// How often a [`Watch`] looks for a signal: well within the 2 s of C-4.
const LOOK_EVERY: Duration = Duration::from_millis(50);

/// What a [`Watch`] does about a signal that came.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Act {
    /// End the process with the signal's status: what the work holds can be dropped.
    End,
    /// Look again later: the work writes a file that must be whole first.
    Wait,
}

/// Ends the process after a signal, while work that has no checks of its own runs (a
/// whole-graph algorithm, which keeps nothing until it ends: § 5.1). The caller says,
/// at each signal, whether the process can end now or must wait for a write to finish,
/// so that ending it leaves every file whole (C-1, C-2).
pub(crate) struct Watch {
    end: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Watch {
    /// Handles SIGINT and SIGTERM, and on the first one calls `stopped` with the reason
    /// until it says [`Act::End`] (it prints the stop block then); then ends the process
    /// with the signal's status (C-7).
    ///
    /// # Errors
    ///
    /// A handler cannot be installed, or the thread that watches cannot be started.
    pub(crate) fn start(stopped: impl Fn(Reason) -> Act + Send + 'static) -> io::Result<Self> {
        handle()?;
        let (end, ended) = mpsc::channel::<()>();
        let thread = std::thread::Builder::new()
            .name("everygraph-stop".into())
            .spawn(move || {
                loop {
                    if let Some(reason) = requested()
                        && stopped(reason) == Act::End
                    {
                        std::process::exit(i32::from(reason.status()));
                    }
                    match ended.recv_timeout(LOOK_EVERY) {
                        Err(RecvTimeoutError::Timeout) => {}
                        Ok(()) | Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
            })?;
        Ok(Self {
            end: Some(end),
            thread: Some(thread),
        })
    }

    /// The work has ended: returns the signal that came while the watch waited, if one
    /// did. A stop the watch already began ends the process before this returns.
    pub(crate) fn end(mut self) -> Option<Reason> {
        self.stop();
        requested()
    }

    fn stop(&mut self) {
        drop(self.end.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop();
    }
}
