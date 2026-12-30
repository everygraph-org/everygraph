// SPDX-License-Identifier: Apache-2.0 OR MIT

//! How a long call runs (`docs/api-sketch.md` § 2.9): the engine works on a pool of its
//! own threads with the interpreter released, while the calling thread waits, hands
//! each progress event to the package on that thread, and asks Python every 100 ms
//! whether a signal has arrived.
//!
//! The first `KeyboardInterrupt`, or an exception of the progress function, is held and
//! the work is asked to stop through its [`Watch`]: a calculation stops at its next chunk,
//! a build at its next check ([`Events::stopped`]). The exception is raised once the work
//! has ended, so after its clean-up. Before it keeps a result a build waits until this
//! thread has taken every event it sent ([`Progress::settle`]): a stop asked for in answer
//! to an event is never late. A second signal while one is held ends the process at once
//! (`docs/ux-contract.md` C-5), which C-1 makes safe: no file is ever half-written.
//!
//! The calling thread also reads how far a calculation is, from the same [`Watch`], and
//! tells the package at each of those looks, so that the line of a phase goes on.

use std::num::NonZeroUsize;
use std::sync::mpsc::{self, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use everygraph_core::par::{self, Watch};
use everygraph_core::to_f64;
use everygraph_host::message::Warning;
use everygraph_ingest::build::{BuildPhase, Progress};
use pyo3::exceptions::PyKeyboardInterrupt;
use pyo3::prelude::*;

use crate::error::Failure;

/// How often a waiting thread asks Python for signals.
pub(crate) const TICK: Duration = Duration::from_millis(100);

/// The exit status of a process ended by a second `Ctrl-C` (128 + SIGINT).
const HARD_STOP: i32 = 130;

/// One progress event of the engine.
#[derive(Clone, Debug)]
pub(crate) enum Event {
    /// The headline and summary of a read's input, as text (`docs/ux-contract.md` § 3.4),
    /// and whether the read continues one that stopped, whose plan block is not printed
    /// again (§ 5.4): printed with `progress=True`, never sent to a progress function.
    Input(String, bool),
    /// The plan document of the run, admitted or refused (`docs/ux-contract.md` G-16).
    Plan(String),
    /// The plan document of the build made again on the plain copy of its input: its `needs` line
    /// is printed with `progress=True`, and nothing is sent to a progress function (G-16).
    Needs(String),
    /// A phase starts; its count, when known.
    Begin(&'static str, Option<u64>),
    /// A phase of a calculation starts, whose progress is what its [`Watch`] counts.
    Calculate(Calculating),
    /// More of a phase's count is done.
    Advance(&'static str, u64),
    /// A phase ended, having made this many of its unit.
    End(&'static str, u64),
    /// A phase is served by a kept result.
    Kept(&'static str),
    /// A warning: the document of its event, and its text.
    Warning(String, String),
}

/// A phase of a calculation.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Calculating {
    pub(crate) phase: &'static str,
    /// The passes it makes, when their number is set.
    pub(crate) passes: Option<u64>,
    /// The entries that one pass reads.
    pub(crate) pass: u64,
    /// What the call had read when it began ([`Watch::read`]).
    pub(crate) from: u64,
}

impl Calculating {
    /// The passes it has made, and the entries it has read, once the call has read `read`
    /// entries.
    fn done(&self, read: u64) -> (f64, u64) {
        let entries = read.saturating_sub(self.from);
        (to_f64(entries) / to_f64(self.pass.max(1)), entries)
    }
}

/// What the engine sends to the calling thread.
#[derive(Debug)]
enum Message {
    /// An event, and the seconds since the start.
    Event(Event, f64),
    /// Answered once every message before it is taken ([`Progress::settle`]).
    Settle(SyncSender<()>),
}

/// Where the engine sends its events, from any thread.
#[derive(Debug)]
pub(crate) struct Events {
    to: Sender<Message>,
    start: Instant,
    watch: Arc<Watch>,
}

impl Events {
    pub(crate) fn send(&self, event: Event) {
        let t = self.start.elapsed().as_secs_f64();
        let _ = self.to.send(Message::Event(event, t));
    }

    /// Sends the `warnings`, each with its document and its text.
    pub(crate) fn warn(&self, warnings: &[Warning]) {
        for warning in warnings {
            let (document, text) = crate::text::warning(warning);
            self.send(Event::Warning(document, text));
        }
    }

    /// Whether the caller asked to stop: the work drops its result.
    pub(crate) fn stopped(&self) -> bool {
        self.watch.stopped()
    }

    /// What stops a calculation, and counts what it reads.
    pub(crate) fn watch(&self) -> &Arc<Watch> {
        &self.watch
    }
}

impl Progress for Events {
    fn begin(&self, phase: BuildPhase, total: Option<u64>) {
        self.send(Event::Begin(phase.name(), total));
    }

    fn advance(&self, phase: BuildPhase, done: u64) {
        self.send(Event::Advance(phase.name(), done));
    }

    fn end(&self, phase: BuildPhase, made: u64) {
        self.send(Event::End(phase.name(), made));
    }

    fn stopped(&self) -> bool {
        Events::stopped(self)
    }

    fn settle(&self) {
        let (answer, answered) = mpsc::sync_channel(1);
        if self.to.send(Message::Settle(answer)).is_ok() {
            // An error means the calling thread dropped the question: it is past it.
            let _ = answered.recv();
        }
    }
}

/// What stops a call: the first exception, and how many signals came.
#[derive(Default)]
struct Stop {
    first: Option<PyErr>,
    signals: u32,
}

impl Stop {
    /// Takes `e`, raised by the progress function: a `KeyboardInterrupt` there is a
    /// signal that came while it ran.
    fn raised(&mut self, py: Python<'_>, e: PyErr) {
        if e.is_instance_of::<PyKeyboardInterrupt>(py) {
            self.signal(e);
        } else {
            self.first.get_or_insert(e);
        }
    }

    /// Takes a signal, if one came.
    fn signals(&mut self, py: Python<'_>) {
        if let Err(e) = py.check_signals() {
            self.signal(e);
        }
    }

    /// Takes the exception of a signal; a second signal ends the process at once.
    fn signal(&mut self, e: PyErr) {
        self.signals += 1;
        if self.signals > 1 {
            std::process::exit(HARD_STOP);
        }
        self.first.get_or_insert(e);
    }
}

/// Tells the package of one event: `on_event(kind, phase, value, t, peak)`.
type Tell<'a> = dyn Fn(&str, &str, Value, f64) -> PyResult<()> + 'a;

/// The value of an event, as the package takes it.
#[derive(IntoPyObject)]
enum Value {
    Count(Option<u64>),
    Passes((f64, u64)),
    Text(String),
}

/// The phase that runs, as the calling thread knows it.
enum Phase {
    /// Of a calculation: the thread reads how far it is.
    Calculating(Calculating),
    /// It says itself how far it is.
    Named(&'static str),
}

/// Tells the package how far `phase` is once the call has read `read` entries.
fn reached(tell: &Tell<'_>, phase: &Phase, read: u64, t: f64) -> PyResult<()> {
    match phase {
        Phase::Calculating(c) => tell("read", c.phase, Value::Passes(c.done(read)), t),
        Phase::Named(name) => tell("advance", name, Value::Count(Some(0)), t),
    }
}

/// Tells the package of `event`, and before the end of a phase of a calculation, how far
/// it came when the call had read `read` entries. `phase` becomes the one that runs.
fn told(
    tell: &Tell<'_>,
    phase: &mut Option<Phase>,
    event: &Event,
    (read, t): (u64, f64),
) -> PyResult<()> {
    if let (Some(ended @ Phase::Calculating(_)), Event::Calculate(_) | Event::End(..)) =
        (&*phase, event)
    {
        reached(tell, ended, read, t)?;
    }
    match event {
        Event::Input(text, continuing) => {
            tell("input", text, Value::Count(Some(u64::from(*continuing))), t)
        }
        Event::Plan(document) => tell("plan", document, Value::Count(None), t),
        Event::Needs(document) => tell("needs", document, Value::Count(None), t),
        Event::Begin(name, total) => {
            *phase = Some(Phase::Named(name));
            tell("begin", name, Value::Count(*total), t)
        }
        Event::Calculate(c) => {
            *phase = Some(Phase::Calculating(*c));
            tell("begin", c.phase, Value::Count(c.passes), t)
        }
        Event::Advance(name, done) => tell("advance", name, Value::Count(Some(*done)), t),
        Event::End(name, made) => {
            *phase = None;
            tell("end", name, Value::Count(Some(*made)), t)
        }
        Event::Kept(name) => tell("kept", name, Value::Count(None), t),
        Event::Warning(document, text) => tell("warning", document, Value::Text(text.clone()), t),
    }
}

/// Runs `work` on a pool of `threads` threads. `on_event(kind, phase, value, t, peak)`
/// is called on this thread for each event, `kind` being `input` (with the summary's
/// text in place of the phase), `plan` (with the plan document), `needs` (with that of a
/// build planned again), `warning` (with its document, and its text in place of the count),
/// `begin`, `advance`, `read` (how far a calculation is: its passes and the entries it
/// read), `end` or `kept`, `value` the count (or `None`), `t` the seconds since the start,
/// `peak` what `peak` gives: the most bytes the work's budget has held. While a phase runs
/// with no event of its own, `advance` or `read` comes at every look for a signal.
///
/// # Errors
///
/// `KeyboardInterrupt` or the exception of `on_event`, after the work has ended; an
/// engine error if the threads cannot be started.
pub(crate) fn run<T: Send>(
    py: Python<'_>,
    threads: NonZeroUsize,
    peak: impl Fn() -> u64,
    on_event: &Bound<'_, PyAny>,
    work: impl FnOnce(&Events) -> T + Send,
) -> PyResult<T> {
    let (tx, rx) = mpsc::channel();
    let rx = Mutex::new(rx);
    let recv = |wait| {
        rx.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .recv_timeout(wait)
    };
    let watch = Arc::new(Watch::default());
    let start = Instant::now();
    let events = Events {
        to: tx,
        start,
        watch: Arc::clone(&watch),
    };
    let tell = |kind: &str, phase: &str, value: Value, t: f64| {
        on_event.call1((kind, phase, value, t, peak())).map(drop)
    };
    let mut stop = Stop::default();
    let outcome = std::thread::scope(|s| {
        let worker = s.spawn(move || {
            let events = events;
            par::with_threads(threads, || work(&events))
        });
        let mut phase: Option<Phase> = None;
        loop {
            let mut message = py.detach(|| recv(TICK));
            let mut looked = None;
            if matches!(message, Err(RecvTimeoutError::Timeout)) {
                // What the call has read is of the phase that runs if no message waits:
                // a phase says that it starts before it reads.
                looked = Some(watch.read());
                message = recv(Duration::ZERO);
            }
            let mut answer = None;
            let told = match message {
                Ok(Message::Event(event, t)) if stop.first.is_none() => {
                    let read = match &event {
                        Event::Calculate(next) => next.from,
                        _ => watch.read(),
                    };
                    told(&tell, &mut phase, &event, (read, t))
                }
                Ok(Message::Event(..)) => Ok(()),
                Ok(Message::Settle(to)) => {
                    answer = Some(to);
                    Ok(())
                }
                Err(RecvTimeoutError::Timeout) => match (&phase, looked) {
                    (Some(phase), Some(read)) if stop.first.is_none() => {
                        reached(&tell, phase, read, start.elapsed().as_secs_f64())
                    }
                    _ => Ok(()),
                },
                Err(RecvTimeoutError::Disconnected) => break,
            };
            if let Err(e) = told {
                stop.raised(py, e);
            }
            stop.signals(py);
            if stop.first.is_some() {
                watch.stop();
            }
            if let Some(answer) = answer {
                let _ = answer.send(());
            }
        }
        py.detach(|| worker.join())
    });
    // A signal that came after the last check is taken here, not later in the caller's
    // own code.
    stop.signals(py);
    if let Some(e) = stop.first {
        return Err(e);
    }
    match outcome {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(e)) => Err(Failure::new("EverygraphError")
            .text("message", format!("Cannot start the threads: {e}."))
            .into_err(py)),
        Err(panic) => std::panic::resume_unwind(panic),
    }
}
