// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Text for people (`docs/ux-contract.md` § 2), as both surfaces print it: the rendering
//! of a stream, symbols and their ASCII forms, numbers, sizes, times and dates (§ 2.6),
//! and the facts of a run in the words their entry gives them. Pure: what a stream is (a
//! terminal, its locale) is the caller's to find out.

pub use everygraph_core::to_f64;
use everygraph_engine::planner::rounded;
use everygraph_format::container::FORMAT;
use everygraph_ingest::text::Compression;
use everygraph_kernels::result::{Fact, FactSpec};

use crate::progress::{NO_BAR, Reached};

/// The width text is broken at (W-1).
pub const WIDTH: usize = 80;

/// The cells of a phase's bar (§ 4.2).
const BAR: u32 = 16;

/// How one stream is rendered (§ 2.2), chosen per stream (S-6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Style {
    /// Unicode symbols, or their ASCII forms.
    pub unicode: bool,
    /// Colour instructions (S-7).
    pub colour: bool,
    /// The stream is a terminal: tables are aligned, not tab-separated (§ 5.3).
    pub terminal: bool,
    /// Progress in the piped form: no bars, one line per finished phase (§ 4.5, S-10).
    pub piped: bool,
}

impl Style {
    /// The `plain` rendering: Unicode, no colour, aligned, with bars. Python's, which
    /// prints the same text on any stream.
    pub const PLAIN: Self = Self {
        unicode: true,
        colour: false,
        terminal: true,
        piped: false,
    };

    /// The style of progress lines: the piped form, in ASCII, with `--progress=plain`
    /// (S-10).
    pub fn progress(self, plain: bool) -> Self {
        if plain {
            Self {
                unicode: false,
                piped: true,
                ..self
            }
        } else {
            self
        }
    }

    fn pick(self, unicode: &'static str, ascii: &'static str) -> &'static str {
        if self.unicode { unicode } else { ascii }
    }

    /// `·`, separating facts on one line, with its spaces.
    pub fn dot(self) -> &'static str {
        self.pick(" · ", " | ")
    }

    /// `→`.
    pub fn arrow(self) -> &'static str {
        self.pick("→", "->")
    }

    /// `…`.
    pub fn ellipsis(self) -> &'static str {
        self.pick("…", "...")
    }

    /// `✓`, green.
    pub fn ok(self) -> String {
        self.paint("32", self.pick("✓", "ok"))
    }

    /// `✗`, red.
    pub fn error(self) -> String {
        self.paint("31", self.pick("✗", "error:"))
    }

    /// `!`, yellow.
    pub fn warning(self) -> String {
        self.paint("33", self.pick("!", "warning:"))
    }

    /// `text` in bold.
    pub fn bold(self, text: &str) -> String {
        self.paint("1", text)
    }

    /// `text` dim.
    pub fn dim(self, text: &str) -> String {
        self.paint("2", text)
    }

    fn paint(self, code: &str, text: &str) -> String {
        if self.colour {
            format!("\u{1b}[{code}m{text}\u{1b}[0m")
        } else {
            text.to_owned()
        }
    }

    /// `text` with the symbols of § 2.3 in their ASCII forms when the stream is not
    /// Unicode.
    pub fn symbols(self, text: &str) -> String {
        if self.unicode {
            return text.to_owned();
        }
        [
            ("—", "-"),
            ("·", "|"),
            ("→", "->"),
            ("…", "..."),
            ("×", "x"),
            ("≤", "<="),
        ]
        .into_iter()
        .fold(text.to_owned(), |t, (from, to)| t.replace(from, to))
    }

    /// The line of a finished phase (§ 4.2, § 4.5).
    pub(crate) fn phase_done(self, name: &str, detail: &str, seconds: f64) -> String {
        self.phase_line(name, detail, &duration(seconds))
    }

    /// The line of a phase whose result already exists (G-3).
    pub(crate) fn phase_kept(self, name: &str, detail: &str) -> String {
        self.phase_line(name, detail, "kept")
    }

    /// The line of a running phase (§ 4.2, § 4.3): the cells of its bar whose sixteenth is
    /// complete are filled, in the text colour. That of a run that reads its file again has
    /// no bar: what it has read takes its place (§ 4.4).
    pub(crate) fn phase_running(self, name: &str, reached: &Reached<'_>) -> String {
        let detail = reached.detail(self);
        let time = duration(reached.seconds);
        if reached.from_disk.is_some() {
            return format!("  {name:<13}{detail:<NO_BAR$}{time:>13}");
        }
        let done = reached.fraction().unwrap_or(0.0);
        let filled = (1..=BAR)
            .filter(|&cell| done * f64::from(BAR) >= f64::from(cell))
            .count();
        let empty = self.pick("░", ".").repeat(BAR as usize - filled);
        let bar = self.pick("█", "#").repeat(filled) + &self.dim(&empty);
        self.barred(name, &bar, &detail, &time)
    }

    fn phase_line(self, name: &str, detail: &str, time: &str) -> String {
        if self.piped {
            let width = 45_usize.saturating_sub(detail.chars().count());
            format!("  {name:<13}{detail}{time:>width$}")
        } else {
            let bar = self.dim(&self.pick("█", "#").repeat(BAR as usize));
            self.barred(name, &bar, detail, time)
        }
    }

    /// The columns of a line with a bar (§ 4.2).
    fn barred(self, name: &str, bar: &str, detail: &str, time: &str) -> String {
        format!("  {name:<13}{bar}  {detail:<32}{time:>13}")
    }
}

/// A count with thousands separators: `1,830,397,917`.
pub fn count(n: u64) -> String {
    separated(&n.to_string())
}

/// The decimal `number` with thousands separators in its whole part: `-16,612.35`.
#[must_use]
pub fn separated(number: &str) -> String {
    let start = usize::from(number.starts_with('-'));
    let digits = number[start..]
        .bytes()
        .take_while(u8::is_ascii_digit)
        .count();
    let mut out = String::with_capacity(number.len() + digits / 3);
    for (i, c) in number.chars().enumerate() {
        if i > start && i < start + digits && (start + digits - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `words` in a sentence: `a`, `a and b`, `a, b and c`.
pub(crate) fn listed(words: &[String]) -> String {
    match words.split_last() {
        Some((last, first)) if !first.is_empty() => format!("{} and {last}", first.join(", ")),
        _ => words.concat(),
    }
}

/// `n` and its noun, singular for one: `1 self-loop`, `4,201 self-loops`.
pub fn counted(n: u64, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{} {many}", count(n))
    }
}

/// An estimated count in a label-and-value line: three significant digits and a suffix
/// (`212 M`), the figure rounded before its suffix is chosen, so 999,960 is `1.00 M`.
pub fn rough_count(n: u64) -> String {
    suffixed(n, 3)
}

/// A count per second (§ 4.4): two significant digits and a suffix: `5.6 M`, `210 k`.
pub(crate) fn count_rate(n: u64) -> String {
    suffixed(n, 2)
}

/// `n` in at least `digits` significant digits, 2 or 3, and a suffix; the figure is
/// rounded before its suffix is chosen.
fn suffixed(n: u64, digits: u32) -> String {
    const SUFFIXES: [(u128, &str); 3] = [(1_000, "k"), (1_000_000, " M"), (1_000_000_000, " B")];
    if n < 1000 {
        return n.to_string();
    }
    let n = u128::from(n);
    let at = |step: u128| (n + step / 2) / step;
    let mut i = 0;
    while i < SUFFIXES.len() - 1 && at(SUFFIXES[i].0) >= 1000 {
        i += 1;
    }
    let (scale, suffix) = SUFFIXES[i];
    let hundredths = at(scale / 100);
    let tenths = at(scale / 10);
    if digits == 3 && hundredths < 1000 {
        format!("{}.{:02}{suffix}", hundredths / 100, hundredths % 100)
    } else if tenths < 10_u128.pow(digits) {
        format!("{}.{}{suffix}", tenths / 10, tenths % 10)
    } else {
        format!("{}{suffix}", at(scale))
    }
}

const UNITS: [&str; 5] = ["B", "kB", "MB", "GB", "TB"];

/// `bytes` in the smallest unit whose figure, rounded at its last digit, stays below
/// 1000: with one decimal below `decimal_below`, whole below `whole_below`, then in
/// tens. It is rounded half up, or up when `up`. The figure is rounded before its unit
/// is chosen, so 999.96 MB prints `1.0 GB`, not `1000 MB`. The last unit takes any
/// figure.
fn scaled(bytes: u64, decimal_below: u128, whole_below: u128, up: bool) -> String {
    let bytes = u128::from(bytes);
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let at = |step: u128| (bytes + if up { step - 1 } else { step / 2 }) / step;
    let mut scale = 1000;
    for (unit, name) in UNITS.iter().enumerate().skip(1) {
        let last = unit == UNITS.len() - 1;
        let tenths = at(scale / 10);
        if tenths < decimal_below * 10 {
            return format!("{}.{} {name}", tenths / 10, tenths % 10);
        }
        let whole = at(scale);
        if whole < whole_below {
            return format!("{whole} {name}");
        }
        let tens = at(scale * 10) * 10;
        if tens < 1000 {
            return format!("{tens} {name}");
        }
        if last {
            return format!("{whole} {name}");
        }
        scale *= 1000;
    }
    unreachable!("the last unit takes any figure")
}

/// An exact size or a budget: powers of 10, one decimal below 100 (§ 2.6).
#[must_use]
pub fn size(bytes: u64) -> String {
    scaled(bytes, 100, 1000, false)
}

/// What a budget lacks, in the digits of [`size`], rounded up as a budget is: `423 kB`
/// for 422,100 bytes.
pub(crate) fn size_up(bytes: u64) -> String {
    scaled(bytes, 100, 1000, true)
}

/// An estimate or what the machine reports: two significant digits (§ 2.6): `9.9 MB`,
/// `61 GB`, `610 MB`.
#[must_use]
pub fn rough_size(bytes: u64) -> String {
    scaled(bytes, 10, 100, false)
}

/// A duration (§ 2.6): `ms` below 1 s, whole seconds below 1 min, then `M min S s` and
/// `H h M min`, zero parts left out.
#[must_use]
pub fn duration(seconds: f64) -> String {
    if seconds < 1.0 {
        let ms = seconds * 1000.0;
        return if ms < 10.0 {
            format!("{ms:.1} ms")
        } else {
            format!("{ms:.0} ms")
        };
    }
    // A duration is finite and far below 2^53 seconds.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "rounded"
    )]
    let whole = seconds.round().max(0.0) as u64;
    let (h, m, s) = (whole / 3600, whole / 60 % 60, whole % 60);
    match (h, m, s) {
        (0, 0, s) => format!("{s} s"),
        (0, m, 0) => format!("{m} min"),
        (0, m, s) => format!("{m} min {s} s"),
        (h, 0, _) => format!("{h} h"),
        (h, m, _) => format!("{h} h {m} min"),
    }
}

/// A positive figure with no more digits than it needs to be read: whole from 10, one
/// decimal from 0.1, two significant digits below.
#[must_use]
pub fn figure(x: f64) -> String {
    if x >= 10.0 {
        return format!("{x:.0}");
    }
    if x >= 0.1 {
        return format!("{x:.1}");
    }
    let (mut decimals, mut scaled) = (1, x * 10.0);
    while scaled < 10.0 && scaled > 0.0 && decimals < 12 {
        scaled *= 10.0;
        decimals += 1;
    }
    format!("{x:.decimals$}")
}

/// A value of a column, to be recognized: its thousands apart, and two decimals, or three digits
/// of what is below 1.
#[must_use]
pub fn value(x: f64) -> String {
    let size = x.abs();
    if !size.is_finite() || size >= 1e15 || size > 0.0 && size < 1e-6 {
        return format!("{x:e}");
    }
    let mut decimals = 2;
    let mut scaled = size;
    while scaled < 1.0 && scaled > 0.0 {
        scaled *= 10.0;
        decimals += 1;
    }
    let text = format!("{size:.decimals$}");
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
    let fraction = match fraction.trim_end_matches('0') {
        "" => String::new(),
        digits => format!(".{digits}"),
    };
    let sign = if x < 0.0 { "-" } else { "" };
    let whole = count(whole.parse().unwrap_or(0));
    format!("{sign}{whole}{fraction}")
}

/// An age, in its largest unit only: `6 min ago`, `3 days ago` (§ 2.6).
pub fn age(seconds: u64) -> String {
    let (n, one, many) = match seconds {
        s if s < 60 => return "just now".to_owned(),
        s if s < 3600 => (s / 60, "min", "min"),
        s if s < 86_400 => (s / 3600, "h", "h"),
        s => (s / 86_400, "day", "days"),
    };
    format!("{n} {} ago", if n == 1 { one } else { many })
}

/// The date of `ns` nanoseconds after 1970-01-01 UTC, as `2026-11-24` (ISO 8601).
pub fn date(ns: i64) -> String {
    let days = ns.div_euclid(86_400_000_000_000);
    // Howard Hinnant's `civil_from_days`.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// The instant `ns` nanoseconds after 1970-01-01 UTC, to the second:
/// `2026-11-24T10:41:07Z`.
pub fn timestamp(ns: i64) -> String {
    let second = ns.div_euclid(1_000_000_000).rem_euclid(86_400);
    format!(
        "{}T{:02}:{:02}:{:02}Z",
        date(ns),
        second / 3600,
        second / 60 % 60,
        second % 60
    )
}

/// `8GB`, `512MB`, `1.5GB`, `6G`, `256MiB`, or bytes: powers of 10 for `kB`, `MB`,
/// `GB`, `TB` (§ 2.6) and of 2 for the `i` forms.
pub fn parse_size(text: &str) -> Option<u64> {
    let text = text.trim();
    let at = text
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(text.len());
    let (number, unit) = text.split_at(at);
    let number: f64 = number.parse().ok()?;
    let scale: f64 = match unit.trim().to_ascii_lowercase().as_str() {
        "" | "b" => 1.0,
        "k" | "kb" => 1e3,
        "m" | "mb" => 1e6,
        "g" | "gb" => 1e9,
        "t" | "tb" => 1e12,
        "kib" => 1024.0,
        "mib" => 1024.0 * 1024.0,
        "gib" => 1024.0 * 1024.0 * 1024.0,
        "tib" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    let bytes = (number * scale).round();
    // Finite, non-negative and below 2^63: exact enough for a budget.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "checked range"
    )]
    (bytes.is_finite() && (0.0..9.2e18).contains(&bytes)).then_some(bytes as u64)
}

/// A budget as it can be typed, rounded up as P-14 says
/// (`everygraph_engine::planner::rounded`): `6GB`, `1.5GB`, `300MB`, `2.9MB`, `64B`.
pub fn typed(bytes: u64) -> String {
    let up = rounded(bytes);
    if up < 100_000_000 {
        let (scale, unit) = match up {
            u if u < 1000 => (1, "B"),
            u if u < 1_000_000 => (1000, "kB"),
            _ => (1_000_000, "MB"),
        };
        let decimals = if scale == 1 || up / scale >= 10 { 0 } else { 1 };
        return format!("{:.decimals$}{unit}", to_f64(up) / to_f64(scale));
    }
    if up.is_multiple_of(1_000_000_000) {
        format!("{}GB", up / 1_000_000_000)
    } else if up >= 1_000_000_000 {
        format!("{:.1}GB", to_f64(up) / 1e9)
    } else {
        format!("{}MB", up / 1_000_000)
    }
}

/// `bytes` as a count of items of `each` bytes says it: `8 bytes`, `4.2 MB`.
pub(crate) fn each(bytes: u64) -> String {
    match bytes {
        1 => "1 byte".to_owned(),
        b if b < 1000 => format!("{b} bytes"),
        b => size(b),
    }
}

/// A figure that is one count times a size: `16 × 4.2 MB`.
pub(crate) fn times(count_of: u64, each_bytes: u64) -> String {
    format!("{} × {}", count(count_of), each(each_bytes))
}

/// What is said of the format of a graph file before anybody relies on the file.
pub const FORMAT_NOTE: &str = "a later version may not open this file; keep your data";

/// The format of a graph file that this version opened, with [`FORMAT_NOTE`].
#[must_use]
pub fn format_of_file() -> String {
    format!("{FORMAT}: {FORMAT_NOTE}")
}

/// The most columns of the detail of a phase line: `  NAME  BAR  DETAIL  TIME`, a name
/// of 13 columns, a bar of 16 and a time of 11, then fits 80 (`docs/ux-contract.md` W-1).
pub const PHASE_DETAIL: usize = 32;

/// Fact `fact` in the words of `spec`, its count with thousands separators. A fact of
/// the summary with no words of its own is its name and its value, a real number with
/// three decimals (`modularity 0.603`, `docs/ux-contract.md` § 4.1).
#[must_use]
pub fn phrase(spec: &FactSpec, fact: Fact) -> Option<String> {
    let (n, text) = match fact {
        Fact::Count(n) => (n, count(n)),
        Fact::Real(x) if spec.phrase.is_none() => (2, format!("{x:.3}")),
        Fact::Real(x) => (2, x.to_string()),
        Fact::Bool(_) => return None,
    };
    let (one, many) = match spec.phrase {
        Some(words) => words,
        None if spec.summary => return Some(format!("{} {text}", spec.name)),
        None => return None,
    };
    Some(if n == 1 { one } else { many }.replace("{}", &text))
}

/// What is said of a run whose values had not settled when it stopped.
const NOT_CONVERGED: &str = "not converged";
/// What is said of a run that its caller gave a number of iterations and no tolerance.
const AS_ASKED: &str = "as asked";

/// How the run of `facts`, within the tolerance `tol`, ended before its values settled:
/// `None` for one that converged, or that does not say. With a tolerance of 0 the call asks
/// for all its iterations, and that they ran is no fault of the result.
pub(crate) fn unsettled<'a>(
    facts: impl IntoIterator<Item = (&'a FactSpec, Fact)>,
    tol: Option<f64>,
) -> Option<&'static str> {
    (facts.into_iter())
        .any(|(spec, fact)| spec.name == "converged" && fact == Fact::Bool(false))
        .then_some(match tol {
            Some(0.0) => AS_ASKED,
            _ => NOT_CONVERGED,
        })
}

/// The facts that [`phrase`] says, in the order the entry declares them. A run within the
/// tolerance `tol` that did not converge says so with the first of them, `100 iterations,
/// not converged`, or alone; with a tolerance of 0 it is `100 iterations, as asked`
/// (`docs/ux-contract.md` § 4.1).
pub fn phrases<'a>(
    facts: impl IntoIterator<Item = (&'a FactSpec, Fact)>,
    tol: Option<f64>,
) -> Vec<String> {
    let facts: Vec<_> = facts.into_iter().collect();
    let mut out: Vec<String> = facts.iter().filter_map(|&(f, v)| phrase(f, v)).collect();
    match (unsettled(facts, tol), out.first_mut()) {
        (Some(how), Some(first)) => *first = format!("{first}, {how}"),
        (Some(NOT_CONVERGED), None) => out.push(NOT_CONVERGED.to_owned()),
        _ => {}
    }
    out
}

/// The detail of a phase line: the [`phrases`] of `facts` within the tolerance `tol`,
/// joined by `dot`; one that does not fit in [`PHASE_DETAIL`] columns is left out, and the
/// next ones are said where they fit (`docs/ux-contract.md` § 4.1). That a run did not
/// converge is never left out.
pub fn phase_detail<'a>(
    facts: impl IntoIterator<Item = (&'a FactSpec, Fact)>,
    tol: Option<f64>,
    dot: &str,
) -> String {
    let mut out = String::new();
    for mut text in phrases(facts, tol) {
        if text.chars().count() > PHASE_DETAIL {
            if text.ends_with(NOT_CONVERGED) {
                NOT_CONVERGED.clone_into(&mut text);
            } else if let Some(count) = text.strip_suffix(&format!(", {AS_ASKED}")) {
                text = count.to_owned();
            }
        }
        let dot = if out.is_empty() { "" } else { dot };
        if out.chars().count() + dot.chars().count() + text.chars().count() > PHASE_DETAIL {
            continue;
        }
        out.push_str(dot);
        out.push_str(&text);
    }
    out
}

/// `text` with control characters escaped, so that a name read from a file cannot
/// move the cursor or change the colours of the terminal.
pub fn printable(text: &str) -> String {
    text.chars()
        .flat_map(|c| {
            let escaped: Vec<char> = if c.is_control() {
                c.escape_default().collect()
            } else {
                vec![c]
            };
            escaped
        })
        .collect()
}

/// The first `width` columns of `text`, whose last says that there was more.
pub(crate) fn cut(text: &str, width: usize) -> String {
    match text.char_indices().nth(width) {
        None => text.to_owned(),
        Some(_) => text.chars().take(width - 1).chain(['…']).collect(),
    }
}

/// `word` of a command, quoted where it needs it for the shells of the system that this
/// program runs on: a POSIX shell, or PowerShell and `cmd.exe`.
#[must_use]
pub fn shell_word(word: &str) -> String {
    if cfg!(windows) {
        windows_word(word)
    } else {
        posix_word(word)
    }
}

/// Whether each character of `word` stands for itself in every shell; `also` are more that
/// do in this one.
fn is_plain(word: &str, also: &str) -> bool {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_./=:+".contains(c) || also.contains(c);
    !word.is_empty() && word.chars().all(plain)
}

/// `word` for PowerShell and for `cmd.exe`: in double quotes, the only ones that both read.
/// A double quote in it is written twice, a backslash before the closing quote too, or it
/// would escape the quote (`CommandLineToArgvW`), and a control character is left out: no
/// form of it is read by both. `cmd.exe` still reads `%NAME%` in them.
///
/// PowerShell runs `$(command)` and reads a backtick inside double quotes, and ends them at
/// a typographic one, so a file name could run what it holds when the command is pasted. A
/// word with one of these is in single quotes, in which PowerShell reads nothing; it takes a
/// typographic single quote for one too. `cmd.exe` knows no single quotes: there such a
/// command does not find its file, and an `&` in it still ends the command.
fn windows_word(word: &str) -> String {
    if is_plain(word, "\\") {
        return word.to_owned();
    }
    let word = word.replace(char::is_control, "");
    if word.contains(['$', '`', '\u{201c}', '\u{201d}', '\u{201e}']) {
        let twice = |c: char| match c {
            '\'' | '\u{2018}'..='\u{201b}' => [Some(c), Some(c)],
            c => [Some(c), None],
        };
        return format!(
            "'{}'",
            word.chars().flat_map(twice).flatten().collect::<String>()
        );
    }
    let word = word.replace('"', "\"\"");
    let trailing = &word[word.trim_end_matches('\\').len()..];
    format!("\"{word}{trailing}\"")
}

/// `word` for a shell of POSIX: with a control character as `$'…'`, which bash, zsh and ksh
/// read, so that it can be pasted and does nothing to the terminal.
fn posix_word(word: &str) -> String {
    if is_plain(word, ",@%") {
        return word.to_owned();
    }
    if !word.contains(char::is_control) {
        return format!("'{}'", word.replace('\'', "'\\''"));
    }
    let mut out = String::from("$'");
    for c in word.chars() {
        match c {
            '\'' | '\\' => out.extend(['\\', c]),
            c if c.is_control() => {
                for byte in c.encode_utf8(&mut [0; 4]).bytes() {
                    out.push_str(&format!("\\x{byte:02x}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

/// The path `file` as a word of a command: one that starts with `-` is no option.
fn file_word(file: &str) -> String {
    match file.starts_with('-') {
        true => shell_word(&format!("./{file}")),
        false => shell_word(file),
    }
}

/// The option `name` with `value`, as a command takes it: a value that starts with `-` is
/// written after `=`.
#[must_use]
pub fn option(name: &str, value: &str) -> String {
    let between = if value.starts_with('-') { '=' } else { ' ' };
    format!("--{name}{between}{}", shell_word(value))
}

/// The command of `operation` on `file`, a path as it is, with `options`, each as it is typed
/// ([`option`]): every command that a text suggests is one of these.
#[must_use]
pub fn command(operation: &str, file: &str, options: &[&str]) -> String {
    let file = file_word(file);
    let mut words = vec!["everygraph", operation, &file];
    words.extend(options);
    words.join(" ")
}

/// The command that writes the text of `file` through `program` to a new file; `plain` is how
/// the program takes a file that is not compressed. The programs that unpack one take it from
/// their standard input: they refuse a name without the ending that they know.
#[must_use]
pub(crate) fn converted(
    file: &str,
    compression: Compression,
    program: &str,
    plain: &str,
) -> String {
    let file = file_word(file);
    match compression {
        Compression::None => format!("{program} {plain}{file} > NEW"),
        Compression::Gzip => format!("gunzip -c < {file} | {program} > NEW"),
        Compression::Zstd => format!("zstd -d -c < {file} | {program} > NEW"),
    }
}

/// `text` as a string of Python, with no control character.
#[must_use]
pub fn python_string(text: &str) -> String {
    let mut out = String::from('"');
    for c in text.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            // Each is below U+0100.
            c if c.is_control() => out.push_str(&format!("\\x{:02x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// `text` broken at spaces into lines of at most `width` columns (W-1), the first
/// starting after `first`, the others indented by `indent` spaces. A figure keeps its
/// unit on its line: `8.5 MB` is never broken.
#[must_use]
pub fn wrap(first: &str, indent: usize, text: &str, width: usize) -> String {
    pack(first, indent, &words(text), width)
}

/// `parts` joined by `dot` in lines of at most `width` columns, broken between two parts,
/// and between the words of a part that is longer than a line.
#[must_use]
pub fn wrap_parts(parts: &[String], dot: &str, width: usize) -> String {
    let mut lines: Vec<String> = Vec::new();
    for part in parts {
        let line = lines.pop();
        let joined = line.as_ref().map(|line| format!("{line}{dot}{part}"));
        match joined.filter(|line| line.chars().count() <= width) {
            Some(joined) => lines.push(joined),
            None => lines.extend(line.into_iter().chain([wrap("", 0, part, width)])),
        }
    }
    lines.join("\n")
}

/// [`wrap`], broken between clauses, after a `,` or a `;`, when each clause fits a
/// line, so that a line ends where a reader pauses; otherwise broken between words, as
/// [`wrap`].
#[must_use]
pub(crate) fn wrap_clauses(first: &str, indent: usize, text: &str, width: usize) -> String {
    let words = words(text);
    let clauses: Vec<String> = words
        .split_inclusive(|w| w.ends_with([',', ';']))
        .map(|clause| clause.join(" "))
        .collect();
    let room = width.saturating_sub(indent.max(first.chars().count()));
    if clauses.iter().all(|c| c.chars().count() <= room) {
        pack(first, indent, &clauses, width)
    } else {
        pack(first, indent, &words, width)
    }
}

/// The note of a way forward whose way ends at column `start`, from there: broken at a
/// clause and going on under itself. After a call that passes the note column of its
/// surface, `column`, and leaves the note's first clause no room, the note starts the
/// next line at `column` instead.
pub(crate) fn way_note(start: usize, column: usize, note: &str, width: usize) -> String {
    let clause = note.split_inclusive([',', ';']).next().unwrap_or(note);
    if start > column && start + clause.trim_end().chars().count() > width {
        let lines = wrap_clauses(&" ".repeat(column), column, note, width);
        format!("\n{lines}")
    } else {
        wrap_clauses(&" ".repeat(start), start, note, width)[start..].to_owned()
    }
}

/// The words of `text`, a figure with its unit as one word.
fn words(text: &str) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    for word in text.split(' ') {
        match words.last_mut() {
            Some(figure) if figure.ends_with(|c: char| c.is_ascii_digit()) && is_unit(word) => {
                figure.push(' ');
                figure.push_str(word);
            }
            _ => words.push(word.to_owned()),
        }
    }
    words
}

/// `parts` joined by spaces in lines of at most `width` columns, as [`wrap`] says; a
/// part longer than a line has a line of its own.
fn pack(first: &str, indent: usize, parts: &[String], width: usize) -> String {
    let mut out = first.to_owned();
    let mut column = first.chars().count();
    let mut on_line = false;
    for part in parts {
        let len = part.chars().count();
        if on_line && column + 1 + len > width {
            out.push('\n');
            out.push_str(&" ".repeat(indent));
            column = indent;
            on_line = false;
        }
        if on_line {
            out.push(' ');
            column += 1;
        }
        out.push_str(part);
        column += len;
        on_line = true;
    }
    out
}

/// Whether `word` is a unit of § 2.6 (`MB`, `GB/s`, `min`, `M`), maybe followed by
/// punctuation.
fn is_unit(word: &str) -> bool {
    let word = word.trim_end_matches(|c: char| c.is_ascii_punctuation() && c != '/');
    let word = word.strip_suffix("/s").unwrap_or(word);
    UNITS.contains(&word) || ["k", "M", "ms", "s", "min", "h"].contains(&word)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A path of Windows in a suggested command is one that PowerShell and `cmd.exe` both
    /// read back: a single quote, which `cmd.exe` takes for a letter, is never around it.
    #[test]
    fn a_word_is_quoted_for_the_shells_of_its_system() {
        for (word, windows, posix) in [
            (r"C:\data\g.eg", r"C:\data\g.eg", r"'C:\data\g.eg'"),
            (
                r"C:\my data\g.eg",
                r#""C:\my data\g.eg""#,
                r"'C:\my data\g.eg'",
            ),
            (
                r"C:\PROGRA~1\g.eg",
                r#""C:\PROGRA~1\g.eg""#,
                r"'C:\PROGRA~1\g.eg'",
            ),
            ("C:\\my data\\", r#""C:\my data\\""#, r"'C:\my data\'"),
            ("it's", r#""it's""#, r"'it'\''s'"),
            (r#"a"b"#, r#""a""b""#, r#"'a"b'"#),
            ("", r#""""#, "''"),
            ("a\u{7}b", r#""ab""#, r"$'a\x07b'"),
            // What PowerShell runs or ends its double quotes at.
            (
                r"$(calc) it's.csv",
                r"'$(calc) it''s.csv'",
                r"'$(calc) it'\''s.csv'",
            ),
            ("a`nb", "'a`nb'", "'a`nb'"),
            (
                "a\u{201d}; calc \u{2019}",
                "'a\u{201d}; calc \u{2019}\u{2019}'",
                "'a\u{201d}; calc \u{2019}'",
            ),
        ] {
            assert_eq!(windows_word(word), windows);
            assert_eq!(posix_word(word), posix);
        }
    }

    #[test]
    fn a_command_that_converts_a_file_unpacks_it_first() {
        use Compression::{Gzip, None, Zstd};
        let iconv = |file: &str, packed| converted(file, packed, "iconv -f UTF-16 -t UTF-8", "");
        assert_eq!(
            iconv("a b.csv", None),
            format!("iconv -f UTF-16 -t UTF-8 {} > NEW", shell_word("a b.csv"))
        );
        // Its bytes say that it is compressed, whatever its name.
        assert_eq!(
            iconv("a b", Gzip),
            format!(
                "gunzip -c < {} | iconv -f UTF-16 -t UTF-8 > NEW",
                shell_word("a b")
            )
        );
        let tr = |file: &str, packed| converted(file, packed, "tr '\\r' '\\n'", "< ");
        assert_eq!(tr("-t", Zstd), "zstd -d -c < ./-t | tr '\\r' '\\n' > NEW");
        assert_eq!(tr("t.gz", None), "tr '\\r' '\\n' < t.gz > NEW");
    }

    #[test]
    fn plain_progress_has_no_bar_and_no_unicode() {
        let terminal = Style {
            unicode: true,
            colour: true,
            terminal: true,
            piped: false,
        };
        let line = terminal.phase_done("identifiers", "212,418,907 addresses", 38.0);
        assert!(line.contains('█'));
        let plain = terminal.progress(true);
        let line = plain.phase_done("reading", "1,830,402,118 rows", 101.0);
        assert_eq!(
            line,
            "  reading      1,830,402,118 rows                 1 min 41 s"
        );
        assert!(line.is_ascii());
        assert_eq!(plain.dot(), " | ");
        let unchanged = terminal.progress(false);
        assert!(unchanged.unicode && !unchanged.piped);
    }

    #[test]
    fn phase_lines_keep_their_columns() {
        let piped = Style {
            unicode: false,
            colour: false,
            terminal: false,
            piped: true,
        };
        let line = piped.phase_done("reading", "1,830,402,118 rows", 101.0);
        assert_eq!(line.len(), 60);
        let terminal = Style {
            piped: false,
            ..piped
        };
        let line = terminal.phase_done("identifiers", "212,418,907 addresses", 38.0);
        assert_eq!(line.len(), 78);
        assert!(line.ends_with("38 s"));
    }
}
