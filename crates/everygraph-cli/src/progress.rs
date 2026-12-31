// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Progress lines on standard error (`docs/ux-contract.md` § 4): one line per finished
//! phase, with a full bar on a terminal and without one in the piped form, which
//! `TERM=dumb` and `--progress=plain` also give (S-10); and on a terminal the line of the
//! running phase, drawn over itself four times a second by a thread of its own (G-10).
//! A command has one such line: what else it prints takes its place ([`print()`]), but the
//! stop block, which leaves it above ([`leave`]).

use std::io::{self, Write};
use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use everygraph_core::par::Watch;
use everygraph_host::progress::{FromDisk, PASSES, Reached};
use everygraph_host::render::{B_PLAN, Event, MadeReport, Surface, render};
use everygraph_ingest::build::{BuildPhase, Progress};

use crate::args::Common;
use crate::render::{Style, WIDTH, counted, to_f64};

/// How often the running line is drawn (G-10).
const REDRAW: Duration = Duration::from_millis(250);

/// The line of the running phase, on the terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Drawn {
    /// It is not there.
    No,
    /// It is the last line.
    Yes,
    /// It stays as it is: the command stops.
    Left,
}

/// Held while anything is written over the line.
static DRAWN: Mutex<Drawn> = Mutex::new(Drawn::No);

/// Leaves the running line above what comes next, and draws no other.
pub(crate) fn leave() {
    let mut drawn = lock(&DRAWN);
    if *drawn == Drawn::Yes {
        let _ = writeln!(io::stderr());
    }
    *drawn = Drawn::Left;
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The first line of the result block (G-11), on standard error: `✓`, the name of the
/// file made, and the facts and the time of `made`.
pub(crate) fn made(path: &Path, made: MadeReport) {
    let made = MadeReport {
        name: file_name(path),
        ..made
    };
    print(crate::render::stderr(), Event::Made(&made));
}

/// The name of the file at `path`, without its directories.
pub(crate) fn file_name(path: &Path) -> String {
    path.file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
}

/// Prints the text of `event` on standard error, in `style`, in the place of the running
/// line.
pub(crate) fn print(style: Style, event: Event<'_>) {
    let mut drawn = lock(&DRAWN);
    let text = if *drawn == Drawn::Yes {
        *drawn = Drawn::No;
        render(&[Event::Redrawn, event], Surface::Command, style, WIDTH)
    } else {
        render(&[event], Surface::Command, style, WIDTH)
    };
    let _ = io::stderr().write_all(text.as_bytes());
}

/// A phase that runs.
#[derive(Debug)]
pub(crate) struct Phase {
    name: &'static str,
    unit: &'static str,
    /// How many of its unit it has, if known.
    total: Option<f64>,
    count: Count,
}

/// How a phase counts what is done.
#[derive(Debug)]
enum Count {
    /// It says so ([`Lines::advance`]).
    Told(u64),
    /// In passes over `pass` entries each, by what its call has read since it had read
    /// `from`.
    Read {
        watch: Arc<Watch>,
        from: u64,
        pass: u64,
    },
}

impl Phase {
    /// The phase `name` that counts `total` of its `unit`.
    pub(crate) fn told(name: &'static str, unit: &'static str, total: Option<u64>) -> Self {
        Self {
            name,
            unit,
            total: total.map(to_f64),
            count: Count::Told(0),
        }
    }

    /// The phase `name`, which does not say how far it is.
    pub(crate) fn alone(name: &'static str) -> Self {
        Self::told(name, "", None)
    }

    /// The phase `name` of a calculation that makes `passes`, if their number is set, each
    /// over `pass` entries that `watch` counts.
    pub(crate) fn read(
        name: &'static str,
        passes: Option<u64>,
        pass: u64,
        watch: &Arc<Watch>,
    ) -> Self {
        Self {
            name,
            unit: PASSES,
            total: passes.map(to_f64),
            count: Count::Read {
                watch: Arc::clone(watch),
                from: watch.read(),
                pass,
            },
        }
    }

    /// How far it is, `seconds` after it began.
    fn reached(&self, seconds: f64) -> Reached<'static> {
        let (done, items) = match &self.count {
            Count::Told(done) => (to_f64(*done), to_f64(*done)),
            Count::Read { watch, from, pass } => {
                let read = to_f64(watch.read() - from);
                (read / to_f64((*pass).max(1)), read)
            }
        };
        Reached {
            unit: self.unit,
            done,
            total: self.total,
            items,
            seconds,
            from_disk: None,
        }
    }
}

/// Where an operation is: its running phase, and where the time of that one began.
#[derive(Debug, Default)]
pub(crate) struct Now {
    since: Option<Instant>,
    phase: Option<Phase>,
    /// For a run that reads its file again: the bytes of its edges, and what the process had
    /// read from the disk when that was known.
    again: Option<(u64, u64)>,
}

impl Now {
    /// The phase that began and has not ended, and how far it is.
    fn reached(&self) -> Option<(&'static str, Reached<'static>)> {
        let phase = self.phase.as_ref()?;
        let seconds = self.since.map_or(0.0, |s| s.elapsed().as_secs_f64());
        let from_disk = self.again.and_then(|(edges, from)| {
            let read = everygraph_io::disk_read()?.saturating_sub(from);
            Some(FromDisk { read, edges })
        });
        let reached = phase.reached(seconds);
        Some((
            phase.name,
            Reached {
                from_disk,
                ..reached
            },
        ))
    }
}

/// [`Now`], as the operation and who looks at it share it.
pub(crate) type SharedNow = Arc<Mutex<Now>>;

/// The phase that runs `now`, and the part of it done, when its count is known.
pub(crate) fn running(now: &SharedNow) -> Option<(&'static str, Option<f64>)> {
    let (name, reached) = lock(now).reached()?;
    Some((name, reached.fraction()))
}

/// The phase lines of one operation. A phase's time runs from the end of the phase
/// before it, or from its own beginning for the first one run: so the work between two
/// phases (keeping what a phase made, committing the file) is in the time of the next
/// one, and the lines add up to the operation's work.
#[derive(Debug)]
pub(crate) struct Lines {
    style: Style,
    /// Whether its lines are printed (P-3).
    shown: bool,
    now: SharedNow,
    redraw: Option<Redraw>,
}

/// The thread that draws the running line, until this is dropped.
#[derive(Debug)]
struct Redraw {
    end: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Redraw {
    /// Draws the line of the phase that runs `now` in `style`; `None` if the system gives
    /// no thread for it: there is no running line then.
    fn start(now: SharedNow, style: Style) -> Option<Self> {
        let (end, ended) = mpsc::channel::<()>();
        let draw = move || {
            while ended.recv_timeout(REDRAW) == Err(RecvTimeoutError::Timeout) {
                // Held until the line is drawn: a phase that ends waits for it, and its
                // own line then takes the place of this one.
                let now = lock(&now);
                let mut drawn = lock(&DRAWN);
                if let Some((name, reached)) = now.reached()
                    && *drawn != Drawn::Left
                {
                    let events = [Event::Redrawn, Event::Running { name, reached }];
                    let text = render(&events, Surface::Command, style, WIDTH);
                    let mut err = io::stderr();
                    let _ = err.write_all(text.as_bytes()).and_then(|()| err.flush());
                    *drawn = Drawn::Yes;
                }
            }
        };
        let thread = std::thread::Builder::new()
            .name("everygraph-line".into())
            .spawn(draw)
            .ok()?;
        Some(Self {
            end: Some(end),
            thread: Some(thread),
        })
    }
}

impl Drop for Redraw {
    fn drop(&mut self) {
        drop(self.end.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Lines {
    /// The lines of an operation in `style`, `shown` or not.
    pub(crate) fn new(style: Style, shown: bool) -> Self {
        let now = SharedNow::default();
        let redraw = (shown && style.terminal && !style.piped)
            .then(|| Redraw::start(Arc::clone(&now), style))
            .flatten();
        Self {
            style,
            shown,
            now,
            redraw,
        }
    }

    /// The lines of an operation that is `long` or not (P-3), as `common` asks for them: of a
    /// short one they are shown with `--progress plain`.
    pub(crate) fn of(common: &Common, long: bool) -> Self {
        let plain = common.plain();
        Self::new(crate::render::stderr().progress(plain), long || plain)
    }

    /// [`Self::of`] an operation that reads `bytes`, by which it is long or not.
    pub(crate) fn of_bytes(common: &Common, bytes: u64) -> Self {
        Self::of(common, bytes >= B_PLAN)
    }

    /// Where the operation is.
    pub(crate) fn now(&self) -> &SharedNow {
        &self.now
    }

    /// `phase` begins: its time runs from now, unless the time of a phase already runs (a
    /// phase begun again, or one that follows another).
    pub(crate) fn start(&self, phase: Phase) {
        let mut now = lock(&self.now);
        now.since.get_or_insert_with(Instant::now);
        now.phase = Some(phase);
    }

    /// The operation reads the `edges` bytes of its graph file again and again: its line says
    /// what the process has read from the disk since, where the system does.
    pub(crate) fn reads_again(&self, edges: u64) {
        lock(&self.now).again = everygraph_io::disk_read().map(|from| (edges, from));
    }

    /// `done` more of the unit of the running phase.
    pub(crate) fn advance(&self, done: u64) {
        if let Some(Phase {
            count: Count::Told(told),
            ..
        }) = &mut lock(&self.now).phase
        {
            *told += done;
        }
    }

    /// Phase `name` ended with `detail`: prints its line, and returns its time in
    /// seconds.
    pub(crate) fn done(&self, name: &'static str, detail: &str) -> f64 {
        let at = Instant::now();
        let mut now = lock(&self.now);
        now.phase = None;
        let since = now.since.replace(at);
        drop(now);
        let seconds = since.map_or(0.0, |since| (at - since).as_secs_f64());
        if self.shown {
            self.line(name, detail, Some(seconds));
        }
        seconds
    }

    /// Phase `name` was not run: its result exists (G-3). Its line says so also in a short
    /// operation.
    pub(crate) fn kept(&self, name: &'static str, detail: &str) {
        self.line(name, detail, None);
    }

    /// The line of phase `name`: done in `seconds`, or kept.
    fn line(&self, name: &str, detail: &str, seconds: Option<f64>) {
        let event = Event::Phase {
            name,
            detail,
            seconds,
        };
        print(self.style, event);
    }
}

impl Drop for Lines {
    /// Clears the line of a phase that did not end: an error takes its place.
    fn drop(&mut self) {
        drop(self.redraw.take());
        let mut drawn = lock(&DRAWN);
        if *drawn == Drawn::Yes {
            let clear = render(&[Event::Redrawn], Surface::Command, self.style, WIDTH);
            let _ = io::stderr().write_all(clear.as_bytes());
            *drawn = Drawn::No;
        }
    }
}

impl Progress for Lines {
    fn begin(&self, phase: BuildPhase, total: Option<u64>) {
        let runs = |now: &mut Now| {
            let runs = now.phase.as_mut().filter(|runs| runs.name == phase.name());
            runs.map(|runs| runs.total = total.map(to_f64))
        };
        if runs(&mut lock(&self.now)).is_none() {
            self.start(Phase::told(phase.name(), unit(phase), total));
        }
    }

    fn advance(&self, _phase: BuildPhase, done: u64) {
        Lines::advance(self, done);
    }

    fn stopped(&self) -> bool {
        crate::stop::requested().is_some()
    }

    fn end(&self, phase: BuildPhase, done: u64) {
        let detail = match phase {
            BuildPhase::Reading => counted(done, "row", "rows"),
            BuildPhase::Identifiers => counted(done, "identifier", "identifiers"),
            BuildPhase::Building => counted(done, "part", "parts"),
            BuildPhase::Checking => format!("{} verified", counted(done, "section", "sections")),
        };
        self.done(phase.name(), &detail);
    }
}

/// What a phase of a build counts while it runs.
fn unit(phase: BuildPhase) -> &'static str {
    match phase {
        BuildPhase::Reading | BuildPhase::Checking => "bytes",
        BuildPhase::Identifiers => "identifiers",
        BuildPhase::Building => "parts",
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::num::NonZero;
    use std::sync::Arc;
    use std::time::Instant;

    use everygraph_core::par::{self, Watch};
    use everygraph_host::render::B_PLAN;
    use everygraph_ingest::build::{BuildPhase, Progress};

    use super::{Lines, Phase, running};
    use crate::args::{self, Common};
    use crate::render::Style;

    /// The style of a pipe: no thread draws.
    pub(crate) const PIPED: Style = Style {
        unicode: false,
        colour: false,
        terminal: false,
        piped: true,
    };

    /// How many of its unit the running phase of `lines` has done.
    pub(crate) fn done(lines: &Lines) -> Option<f64> {
        super::lock(lines.now()).reached().map(|(_, r)| r.done)
    }

    /// P-3: an operation is long from `B_PLAN` bytes on, by what it reads, and a short one says
    /// its phases where they are asked for.
    #[test]
    fn an_operation_is_long_by_the_bytes_that_it_reads() {
        let (unasked, asked) = (Common::default(), |progress| Common {
            progress,
            ..Common::default()
        });
        assert!(!Lines::of_bytes(&unasked, B_PLAN - 1).shown);
        assert!(Lines::of_bytes(&unasked, B_PLAN).shown);
        assert!(Lines::of_bytes(&asked(args::Progress::Plain), 0).shown);
    }

    /// A phase counts what it is told, or the passes that its call has read since it
    /// began; and an operation is in no phase between two of them.
    #[test]
    fn a_phase_counts_from_its_beginning() {
        let lines = Lines::new(PIPED, false);
        assert_eq!(running(lines.now()), None);
        lines.start(Phase::told("writing", "rows", Some(8)));
        lines.advance(2);
        lines.advance(4);
        assert_eq!(running(lines.now()), Some(("writing", Some(0.75))));
        lines.done("writing", "");
        assert_eq!(running(lines.now()), None);

        let watch = Arc::new(Watch::default());
        let read = |entries| {
            par::with_threads_until(NonZero::<usize>::MIN, &watch, || par::advance(entries))
                .unwrap()
                .unwrap();
        };
        read(100);
        lines.start(Phase::read("bfs", Some(4), 50, &watch));
        assert_eq!(running(lines.now()), Some(("bfs", Some(0.0))));
        read(150);
        assert_eq!(running(lines.now()), Some(("bfs", Some(0.75))));
        lines.start(Phase::read("pagerank", None, 50, &watch));
        assert_eq!(running(lines.now()), Some(("pagerank", None)));
    }

    fn since(lines: &Lines) -> Option<Instant> {
        super::lock(&lines.now).since
    }

    /// Each phase's time runs from the end of the phase before it, and a phase begun
    /// twice (`reading`, before and after the plain copy of a compressed input) keeps
    /// its first beginning and what it has done: so the times of the lines add up to the time
    /// from the first beginning to the last end, with no gap between phases left out.
    #[test]
    fn the_times_of_the_phases_add_up() {
        let lines = Lines::new(PIPED, true);
        assert_eq!(since(&lines), None);
        lines.begin(BuildPhase::Reading, None);
        let first = since(&lines).unwrap();
        Progress::advance(&lines, BuildPhase::Reading, 2);
        assert_eq!(running(lines.now()), Some(("reading", None)));
        lines.begin(BuildPhase::Reading, Some(8));
        assert_eq!(running(lines.now()), Some(("reading", Some(0.25))));
        assert_eq!(since(&lines), Some(first));
        let mut ends = vec![first];
        let mut seconds = Vec::new();
        for phase in [
            BuildPhase::Reading,
            BuildPhase::Identifiers,
            BuildPhase::Building,
        ] {
            if phase != BuildPhase::Reading {
                lines.begin(phase, None);
                assert_eq!(since(&lines), ends.last().copied(), "{phase:?}");
            }
            seconds.push(lines.done(phase.name(), ""));
            ends.push(since(&lines).unwrap());
        }
        for (i, s) in seconds.iter().enumerate() {
            assert_eq!(*s, (ends[i + 1] - ends[i]).as_secs_f64());
        }
    }
}
