// SPDX-License-Identifier: Apache-2.0 OR MIT

//! How far a running phase is, and what its line may claim of it (`docs/ux-contract.md`
//! § 4.4): the one source of the running line on both surfaces, and of the figures of a
//! `running` event (§ 4.6).

use crate::text::{Style, count, count_rate, duration, rough_size};

/// The unit of a phase made of passes over the edges (§ 4.1).
pub const PASSES: &str = "passes";

/// The time a phase has run, and the part of its work it has done, before a time left is
/// claimed (G-7; placeholders).
const CLAIM_AFTER: (f64, f64) = (3.0, 0.02);

/// The most columns of a line's detail (§ 4.2), after a bar and in its place.
const DETAIL: usize = 32;
pub(crate) const NO_BAR: usize = 50;

/// What the process has read from the disk while a run reads its graph file again (§ 4.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FromDisk {
    /// The bytes so far.
    pub read: u64,
    /// The bytes of the edges, which the run would read once if they stayed in memory.
    pub edges: u64,
}

/// How far a running phase is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reached<'a> {
    /// The unit of its counts (§ 4.1).
    pub unit: &'a str,
    /// What is done, in its unit.
    pub done: f64,
    /// All of it, if known.
    pub total: Option<f64>,
    /// What its rate counts: the entries read, for a phase made of passes; else `done`.
    pub items: f64,
    /// Seconds since it began.
    pub seconds: f64,
    /// What was read from the disk, when the run reads its file again and the system says.
    pub from_disk: Option<FromDisk>,
}

impl Reached<'_> {
    /// The part done, from 0 and below 1: a phase that runs is not at its end (G-5).
    #[must_use]
    pub fn fraction(&self) -> Option<f64> {
        let total = self.total.filter(|&t| t > 0.0)?;
        Some((self.done / total).clamp(0.0, 1.0 - f64::EPSILON))
    }

    /// The whole percentage done (G-5).
    fn percent(&self) -> Option<f64> {
        self.fraction().map(|f| (100.0 * f).floor())
    }

    /// The pass it is in, from 1, and how many there are when that is known; `None` for a
    /// phase that is not made of passes.
    #[must_use]
    pub fn pass(&self) -> Option<(f64, Option<f64>)> {
        (self.unit == PASSES).then(|| {
            let index = self.done.floor() + 1.0;
            (self.total.map_or(index, |of| index.min(of)), self.total)
        })
    }

    /// Whether it is made of more than one pass, which do not cost the same.
    fn several(&self) -> bool {
        self.unit == PASSES && self.total != Some(1.0)
    }

    /// Items per second (`items`); `None` before anything is measured.
    #[must_use]
    pub fn rate(&self) -> Option<f64> {
        (self.seconds > 0.0 && self.items > 0.0).then_some(self.items / self.seconds)
    }

    /// The seconds left at the rate so far, once a claim is allowed (G-7), rounded as a
    /// time left (§ 2.6). A phase of more than one pass claims none (§ 4.4).
    #[must_use]
    pub fn seconds_left(&self) -> Option<f64> {
        if self.several() {
            return None;
        }
        let fraction = self.fraction()?;
        if self.seconds < CLAIM_AFTER.0 || fraction < CLAIM_AFTER.1 {
            return None;
        }
        let left = self.seconds * (1.0 - fraction) / fraction;
        let step = match left {
            s if s < 60.0 => 5.0,
            s if s < 600.0 => 10.0,
            s if s < 3600.0 => 60.0,
            _ => 300.0,
        };
        Some((left / step).round().max(1.0) * step)
    }

    /// The detail of its line (§ 4.4), in at most 32 columns: the percentage, the rate and
    /// the time left, or the percentage and the pass; the count so far or the pass, and the
    /// rate, when its total is not known. For a run that reads its file again, in at most 50
    /// columns, in the place of the bar too: the pass, the bytes read from the disk, and how
    /// often that is the edges.
    #[must_use]
    pub fn detail(&self, style: Style) -> String {
        if self.unit.is_empty() {
            return String::new();
        }
        let rate = self.rate().map(|r| {
            if self.unit == "bytes" {
                format!("{}/s", rough_size(whole(r)))
            } else {
                format!("{}/s", count_rate(whole(r)))
            }
        });
        let pass = self.pass().map(|(index, of)| match of {
            Some(of) => format!("pass {index} of {of}"),
            None => format!("pass {index}"),
        });
        let so_far = || match self.unit {
            "bytes" => rough_size(whole(self.done)),
            unit => format!("{} {unit}", count(whole(self.done))),
        };
        let parts = match (self.percent(), self.from_disk) {
            (_, Some(disk)) => {
                let times = disk.read / disk.edges.max(1);
                let read = format!("{} read", rough_size(disk.read));
                let often =
                    (times > 1).then(|| format!("{read}, {} times the edges", count(times)));
                [Some(pass.unwrap_or_else(so_far)), Some(read), often]
            }
            (Some(percent), None) => {
                let left = (self.seconds_left()).map(|s| format!("about {} left", duration(s)));
                let second = pass.filter(|_| self.several()).or(rate);
                [Some(format!("{percent}%")), second, left]
            }
            (None, None) => [Some(pass.unwrap_or_else(so_far)), rate, None],
        };
        let joined = |parts: &[&Option<String>]| {
            let parts: Vec<&str> = parts.iter().filter_map(|p| p.as_deref()).collect();
            parts.join(style.dot())
        };
        let [first, second, third] = &parts;
        let (forms, columns) = match self.from_disk {
            // The third says what the second does, and more.
            Some(_) if third.is_some() => {
                ([&[first, third][..], &[first, second], &[first]], NO_BAR)
            }
            Some(_) => ([&[first, second][..], &[first], &[]], NO_BAR),
            None => (
                [&[first, second, third][..], &[first, third], &[first]],
                DETAIL,
            ),
        };
        let mut details = forms.into_iter().map(joined);
        let fits = details.find(|detail| detail.chars().count() <= columns);
        fits.unwrap_or_default()
    }
}

/// `x`, a count or a rate, as a whole number.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a figure that a person reads, never negative"
)]
fn whole(x: f64) -> u64 {
    x.round() as u64
}
