// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The regression gate: `run --interleave --compare-by VAR=BASE` and
//! `report --compare VAR=BASE`.
//!
//! A and B are cases of one interleaved run that differ only in the matrix variable
//! `VAR` (two builds, two settings). Each round of the run measured both once, so each
//! round gives one paired ratio B / A of the primary metric: drift between rounds
//! (another process, the drive's state, the clock) weighs on both sides of a pair alike
//! (Bulej et al., "Duet benchmarking", 2020; Kalibera and Jones, ISMM'13: the ratio
//! with an interval). A comparison never reads a number of another run.
//!
//! The interval is the exact rank interval of the median of the paired ratios: the
//! sign-test interval, which holds for any continuous distribution of the ratios
//! (`stats::median_interval`). Its level is simultaneous over the pairs of the
//! comparison (Bonferroni: each at `1 - 0.05 / pairs`), so that a run of many unchanged
//! cases raises no alarm more often than 5% of the time. Three verdicts:
//!
//! - *slower*: the whole interval lies above `1 + δ`;
//! - *faster*: the whole interval lies below `1 - δ`;
//! - *no detectable change*: anything else.
//!
//! So a verdict is a minimum-effect test: a change of at most δ is reported in at most
//! 5% of runs, whatever the number of rounds. δ is the change that matters, chosen, not
//! fitted to noise (review r7 E5: a δ calibrated on one A/A run alarmed on 47% of
//! unchanged cases). More rounds narrow the interval and find smaller changes above δ
//! (`tests/all/compare.rs`). A pair with too few paired rounds for the simultaneous level
//! is *not comparable*, and says how many rounds it needs.
//!
//! A pooled variable (`--pool VAR`) joins the pairs that differ only in it into one,
//! whose paired ratios are those of all of them. The gate pools code layouts: the same
//! source linked with its functions in another order can be 3% slower or faster on one
//! case, steadily in every round (A/A runs of `gate.yml` 47530956445 and 47530961979 on
//! runners), so a pair measured on one layout of each side judges the layouts, not the
//! change (Mytkowicz et al., "Producing wrong data without doing anything obviously
//! wrong", ASPLOS'09: randomize the setup).

use std::fmt::Write as _;

use super::report::{CaseRows, RunRows, group};
use super::row::{Level, Row};
use super::stats::{self, CONFIDENCE, Interval};

/// The default δ: a verdict reports a change of the primary metric beyond it.
pub const DEFAULT_DELTA: f64 = 0.01;

/// What [`compare`] compares.
#[derive(Debug, Clone)]
pub struct CompareOptions {
    /// The matrix variable and its baseline value: the cases with `VAR = BASE` against
    /// the cases that differ from them only in `VAR`.
    pub by: (String, String),
    /// A matrix variable whose values are pooled: the cases that differ only in it form
    /// one pair, and each of its paired ratios pairs two cases of the same value.
    pub pool: Option<String>,
    /// δ: a verdict reports a relative change beyond it.
    pub delta: f64,
}

/// The verdict on one pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// The case is slower than its baseline by more than δ.
    Slower,
    /// The case is faster than its baseline by more than δ.
    Faster,
    /// Neither: the interval reaches into `[1 - δ, 1 + δ]`.
    NoChange,
    /// No interval at the simultaneous level: why.
    NotComparable(String),
}

impl Verdict {
    fn label(&self) -> String {
        match self {
            Self::Slower => "**slower**".into(),
            Self::Faster => "faster".into(),
            Self::NoChange => "no detectable change".into(),
            Self::NotComparable(why) => format!("not comparable: {why}"),
        }
    }
}

/// The paired ratios of one pair, judged.
#[derive(Debug, Clone, PartialEq)]
pub struct Judgement {
    /// The median of the paired ratios.
    pub ratio: f64,
    /// The rank interval of that median.
    pub interval: Interval,
    /// The verdict.
    pub verdict: Verdict,
}

/// The median of paired ratios and the rank interval of that median at `level`, or
/// `[min, max]` at its lower confidence when too few ratios reach `level`. Taken on the
/// logarithms, so that the median of `b / a` is the inverse of the median of `a / b`.
/// `None` without ratios.
#[must_use]
pub fn paired_median(ratios: &[f64], level: f64) -> Option<(f64, Interval)> {
    let logs: Vec<f64> = ratios.iter().map(|r| r.ln()).collect();
    let i = stats::median_interval(&logs, level)?;
    let interval = Interval {
        low: i.low.exp(),
        high: i.high.exp(),
        confidence: i.confidence,
    };
    Some((super::extract::median(&logs).exp(), interval))
}

/// Judges the paired ratios `other / base` of one pair at confidence `level`, against
/// δ. `None` without ratios.
#[must_use]
pub fn judge(ratios: &[f64], level: f64, delta: f64) -> Option<Judgement> {
    let (ratio, interval) = paired_median(ratios, level)?;
    let verdict = if interval.confidence < level - 1e-12 {
        Verdict::NotComparable(format!(
            "{} paired rounds; a {:.2}% interval needs {}",
            ratios.len(),
            level * 100.0,
            stats::min_repetitions(level)
        ))
    } else if interval.low > 1.0 + delta {
        Verdict::Slower
    } else if interval.high < 1.0 - delta {
        Verdict::Faster
    } else {
        Verdict::NoChange
    };
    Some(Judgement {
        ratio,
        interval,
        verdict,
    })
}

/// The level of each interval for a simultaneous [`CONFIDENCE`] over `pairs` pairs.
#[must_use]
pub fn simultaneous_level(pairs: usize) -> f64 {
    #[allow(clippy::cast_precision_loss, reason = "a count of cases")]
    let m = pairs.max(1) as f64;
    1.0 - (1.0 - CONFIDENCE) / m
}

/// One compared pair.
#[derive(Debug, Clone)]
pub struct PairOutcome {
    /// The case id.
    pub case: String,
    /// The baseline's case id.
    pub baseline: String,
    /// Paired rounds.
    pub rounds: usize,
    /// The judgement; `None` when no round paired.
    pub judgement: Option<Judgement>,
    /// The verdict (also in `judgement`).
    pub verdict: Verdict,
}

/// The result of [`compare`].
#[derive(Debug, Clone, Default)]
pub struct Comparison {
    /// The markdown table.
    pub text: String,
    /// Every pair, in order.
    pub pairs: Vec<PairOutcome>,
}

impl Comparison {
    /// The gate passes: at least one pair, none slower, none not comparable.
    #[must_use]
    pub fn passed(&self) -> bool {
        !self.pairs.is_empty()
            && self
                .pairs
                .iter()
                .all(|p| matches!(p.verdict, Verdict::NoChange | Verdict::Faster))
    }
}

/// Cases and their baselines, from one run: one, or one per value of the pooled
/// variable.
struct Pair<'r, 'a> {
    parts: Vec<(&'r CaseRows<'a>, &'r CaseRows<'a>)>,
}

impl Pair<'_, '_> {
    fn base(&self) -> &Row {
        self.parts[0].0.first()
    }

    fn other(&self) -> &Row {
        self.parts[0].1.first()
    }
}

/// A case id without the `VAR=value` part of the pooled variable.
fn pooled_id(row: &Row, pool: Option<&str>) -> String {
    let Some(v) = pool.and_then(|p| row.vars.get(p).map(|v| format!("{p}={v}"))) else {
        return row.case.clone();
    };
    row.case
        .split('/')
        .filter(|part| *part != v)
        .collect::<Vec<_>>()
        .join("/")
}

/// The pairs of one run by a matrix variable, pooled over `pool`.
fn pairs_by<'r, 'a>(
    run: &'r RunRows<'a>,
    var: &str,
    base: &str,
    pool: Option<&str>,
) -> Vec<Pair<'r, 'a>> {
    let mut out: Vec<Pair<'r, 'a>> = Vec::new();
    for (b, o) in partners(run, var, base) {
        let id = pooled_id(o.first(), pool);
        match out.iter_mut().find(|p| pooled_id(p.other(), pool) == id) {
            Some(p) if pool.is_some() => p.parts.push((b, o)),
            _ => out.push(Pair {
                parts: vec![(b, o)],
            }),
        }
    }
    out
}

/// Each case with `var = base` and each case that differs from it only in `var`.
fn partners<'r, 'a>(
    run: &'r RunRows<'a>,
    var: &str,
    base: &str,
) -> Vec<(&'r CaseRows<'a>, &'r CaseRows<'a>)> {
    let cases: Vec<&CaseRows<'a>> = run.cases().collect();
    let mut out = Vec::new();
    for b in cases
        .iter()
        .filter(|c| c.first().vars.get(var).map(String::as_str) == Some(base))
    {
        let fb = b.first();
        for o in &cases {
            let fo = o.first();
            let partner = fo.benchmark == fb.benchmark
                && fo.threads == fb.threads
                && fo.vars.len() == fb.vars.len()
                && fo.vars.get(var).is_some_and(|v| v != base)
                && fo
                    .vars
                    .iter()
                    .all(|(k, v)| k == var || fb.vars.get(k) == Some(v));
            if partner {
                out.push((*b, *o));
            }
        }
    }
    out
}

/// The ratios `other / base` of the primary metric, one per round in which both sides
/// counted, of every part of the pair. `Err` when the rows are not interleaved or a
/// baseline value is not positive.
fn paired_ratios(p: &Pair<'_, '_>, metric: &str) -> Result<Vec<f64>, String> {
    let by_round = |c: &CaseRows<'_>| -> Result<Vec<(u32, f64)>, String> {
        let mut v = Vec::new();
        for r in c.counted() {
            let round = r
                .round
                .ok_or("not interleaved (`run --interleave`): no rounds to pair")?;
            if let Some(x) = r.metric(metric) {
                v.push((round, x));
            }
        }
        Ok(v)
    };
    let mut ratios = Vec::new();
    for (base, other) in &p.parts {
        let (a, b) = (by_round(base)?, by_round(other)?);
        for (round, x) in &b {
            if let Some((_, y)) = a.iter().find(|(r, _)| r == round) {
                if *y <= 0.0 || *x <= 0.0 {
                    return Err(format!("a value of {metric} is not positive"));
                }
                ratios.push(x / y);
            }
        }
    }
    Ok(ratios)
}

/// Compares, within each run, the cases with [`CompareOptions::by`]'s baseline value
/// against their partners, round by round.
#[must_use]
pub fn compare(rows: &[Row], opts: &CompareOptions) -> Comparison {
    let (var, base) = &opts.by;
    let runs = group(rows);
    let pool = opts.pool.as_deref();
    let pairs: Vec<Pair<'_, '_>> = runs
        .iter()
        .flat_map(|r| pairs_by(r, var, base, pool))
        .collect();
    let mut out = String::new();
    if pairs.is_empty() {
        let _ = writeln!(
            out,
            "no case has {var}={base} and a partner that differs from it only in {var}"
        );
        return Comparison {
            text: out,
            pairs: Vec::new(),
        };
    }
    let level = simultaneous_level(pairs.len());
    let pooled = pool.map_or_else(String::new, |p| format!(", pooled over {p}"));
    let _ = writeln!(
        out,
        "## Paired rounds within each run: {var} against {var}={base}{pooled}\n"
    );
    let _ = writeln!(
        out,
        "Primary metric: the median of the per-round ratios case / baseline, with its rank (sign-test) interval at {:.2}% for each pair: 95% over the {} pairs together (Bonferroni). Slower or faster only when the whole interval lies beyond 1 ± δ, δ = {:.1}%.\n",
        level * 100.0,
        pairs.len(),
        opts.delta * 100.0
    );
    if pairs.iter().any(|p| !p.other().official) {
        let _ = writeln!(
            out,
            "Exploratory rows: quote the ratios, never the times (docs/WORKER.md § 1).\n"
        );
    }
    let _ = writeln!(
        out,
        "| case | against | conditions | threads | metric | rounds | ratio [interval] | verdict |"
    );
    let _ = writeln!(out, "|{}", "---|".repeat(8));
    let mut outcomes = Vec::new();
    for p in &pairs {
        let f = p.other();
        let metric = &p.base().primary;
        let (case, baseline) = (pooled_id(f, pool), pooled_id(p.base(), pool));
        let (rounds, judgement, verdict) = match paired_ratios(p, metric) {
            Err(why) => (0, None, Verdict::NotComparable(why)),
            Ok(ratios) => match judge(&ratios, level, opts.delta) {
                None => (
                    0,
                    None,
                    Verdict::NotComparable("no round in which both counted".into()),
                ),
                Some(j) => (ratios.len(), Some(j.clone()), j.verdict),
            },
        };
        let shown = judgement.as_ref().map_or_else(
            || "–".into(),
            |j| {
                format!(
                    "{:.3} [{:.3}, {:.3}]",
                    j.ratio, j.interval.low, j.interval.high
                )
            },
        );
        let _ = writeln!(
            out,
            "| `{case}` | `{baseline}` | {} | {} | {metric} ({}) | {rounds} | {shown} | {} |",
            p.parts[0].1.conditions(),
            f.threads,
            f.level(metric)
                .map_or_else(|| "level not recorded".into(), Level::label),
            verdict.label(),
        );
        outcomes.push(PairOutcome {
            case,
            baseline,
            rounds,
            judgement,
            verdict,
        });
    }
    let count = |want: fn(&Verdict) -> bool| outcomes.iter().filter(|o| want(&o.verdict)).count();
    let _ = writeln!(
        out,
        "\n{} slower, {} faster, {} no detectable change, {} not comparable.",
        count(|v| *v == Verdict::Slower),
        count(|v| *v == Verdict::Faster),
        count(|v| *v == Verdict::NoChange),
        count(|v| matches!(v, Verdict::NotComparable(_))),
    );
    Comparison {
        text: out,
        pairs: outcomes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::row::tests::{busy, sample_row};

    /// One interleaved run: `ab` with `build=old` and `build=new`, one row per round.
    fn run(old: &[f64], new: &[f64]) -> Vec<Row> {
        let mut rows = Vec::new();
        for (build, values) in [("old", old), ("new", new)] {
            for (i, v) in values.iter().enumerate() {
                let round = u32::try_from(i).expect("small") + 1;
                let mut r = sample_row(&format!("ab/build={build}/t1"), round, *v);
                r.benchmark = "ab".into();
                r.vars.insert("build".into(), build.into());
                r.round = Some(round);
                rows.push(r);
            }
        }
        rows
    }

    fn opts() -> CompareOptions {
        CompareOptions {
            by: ("build".into(), "old".into()),
            pool: None,
            delta: 0.02,
        }
    }

    /// One interleaved run over code layouts: `ab` with `build` and `layout`, where the
    /// new build is slower than the old by `shift[layout]` in every round.
    fn layouts(shift: &[f64], rounds: u32) -> Vec<Row> {
        let mut rows = Vec::new();
        for (l, s) in shift.iter().enumerate() {
            for (build, f) in [("old", 1.0), ("new", 1.0 + s)] {
                for round in 1..=rounds {
                    let noise = 1.0 + f64::from(round % 3) * 1e-4;
                    let id = format!("ab/build={build}/layout={l}/t1");
                    let mut r = sample_row(&id, round, f * noise);
                    r.benchmark = "ab".into();
                    r.vars.insert("build".into(), build.into());
                    r.vars.insert("layout".into(), l.to_string());
                    r.round = Some(round);
                    rows.push(r);
                }
            }
        }
        rows
    }

    #[test]
    fn a_pooled_pair_judges_the_change_not_one_layout() {
        let pooled = CompareOptions {
            pool: Some("layout".into()),
            delta: 0.01,
            ..opts()
        };
        // One layout of four 3% slower, as an A/A run on a runner gave: per layout, a
        // verdict; pooled, none.
        let rows = layouts(&[0.03, 0.0, -0.01, 0.005], 5);
        let apart = compare(
            &rows,
            &CompareOptions {
                delta: 0.01,
                ..opts()
            },
        );
        assert_eq!(apart.pairs.len(), 4);
        assert!(!apart.passed(), "{}", apart.text);
        let c = compare(&rows, &pooled);
        assert_eq!(c.pairs.len(), 1, "{}", c.text);
        assert_eq!(c.pairs[0].rounds, 20);
        assert_eq!(c.pairs[0].verdict, Verdict::NoChange, "{}", c.text);
        assert_eq!(c.pairs[0].case, "ab/build=new/t1");
        assert!(c.text.contains("pooled over layout"), "{}", c.text);
        // A change of 5% on every layout is found.
        let c = compare(&layouts(&[0.06, 0.04, 0.05, 0.055], 5), &pooled);
        assert_eq!(c.pairs[0].verdict, Verdict::Slower, "{}", c.text);
    }

    #[test]
    fn rounds_pair_by_number_and_skip_rounds_that_did_not_count() {
        // Round 2 drifts by 2x on both sides; the ratio stays 1.1 in every round.
        let old = [1.0, 2.0, 1.0, 1.0, 1.0, 1.0, 1.0];
        let new: Vec<f64> = old.iter().map(|x| x * 1.1).collect();
        let mut rows = run(&old, &new);
        let c = compare(&rows, &opts());
        assert_eq!(c.pairs[0].rounds, 7);
        assert_eq!(c.pairs[0].verdict, Verdict::Slower, "{}", c.text);
        assert!(!c.passed());
        // A disturbed baseline row leaves its round out; 6 rounds still reach 95%.
        rows[0].disturbance = busy();
        let c = compare(&rows, &opts());
        assert_eq!(c.pairs[0].rounds, 6, "{}", c.text);
        assert!(
            c.text.contains("| 6 | 1.100 [1.100, 1.100] | **slower** |"),
            "{}",
            c.text
        );
        // A second one leaves 5: no 95% interval.
        rows[1].disturbance = busy();
        let c = compare(&rows, &opts());
        assert!(
            matches!(&c.pairs[0].verdict, Verdict::NotComparable(w) if w.contains("needs 6")),
            "{}",
            c.text
        );
        assert!(!c.passed());
    }

    #[test]
    fn rows_without_rounds_are_not_compared() {
        let mut rows = run(&[1.0; 6], &[1.0; 6]);
        for r in &mut rows {
            r.round = None;
        }
        let c = compare(&rows, &opts());
        assert!(c.text.contains("not interleaved"), "{}", c.text);
        assert!(!c.passed());
    }

    #[test]
    fn a_case_is_never_paired_with_a_baseline_of_another_run() {
        let mut rows = run(&[1.0; 6], &[2.0; 6]);
        for r in rows.iter_mut().filter(|r| r.vars["build"] == "new") {
            r.run_id = "20261126T000000Z-5e4aad8d2f1c".into();
        }
        let c = compare(&rows, &opts());
        assert!(c.pairs.is_empty() && !c.passed(), "{}", c.text);
    }

    #[test]
    fn a_verdict_needs_the_whole_interval_beyond_delta() {
        let v = |r: &[f64]| judge(r, 0.95, 0.02).expect("ratios").verdict;
        assert_eq!(v(&[1.03; 6]), Verdict::Slower);
        assert_eq!(v(&[0.97; 6]), Verdict::Faster);
        // Excludes 1, but not 1 ± δ.
        assert_eq!(v(&[1.01; 6]), Verdict::NoChange);
        assert_eq!(v(&[0.99; 6]), Verdict::NoChange);
        assert_eq!(v(&[1.019, 1.1, 1.1, 1.1, 1.1, 1.1]), Verdict::NoChange);
        assert_eq!(v(&[0.981, 0.9, 0.9, 0.9, 0.9, 0.9]), Verdict::NoChange);
        let j = judge(&[1.021, 1.1, 1.1, 1.1, 1.1, 1.1], 0.95, 0.02).expect("ratios");
        assert!((j.ratio - 1.1).abs() < 1e-12);
        assert_eq!(j.verdict, Verdict::Slower);
        assert!(judge(&[], 0.95, 0.02).is_none());
    }

    #[test]
    fn the_level_is_simultaneous_over_the_pairs() {
        assert!((simultaneous_level(1) - 0.95).abs() < 1e-12);
        assert!((simultaneous_level(10) - 0.995).abs() < 1e-12);
        // 10 pairs: 8 rounds give 99.2%, below 99.5%; 9 give 99.6%.
        let eight = [1.1; 8];
        let nine = [1.1; 9];
        assert!(matches!(
            judge(&eight, simultaneous_level(10), 0.02)
                .expect("r")
                .verdict,
            Verdict::NotComparable(_)
        ));
        assert_eq!(
            judge(&nine, simultaneous_level(10), 0.02)
                .expect("r")
                .verdict,
            Verdict::Slower
        );
    }
}
