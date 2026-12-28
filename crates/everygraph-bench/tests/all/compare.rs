// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The regression gate's statistics on simulated interleaved runs: false alarms
//! on unchanged code, and the power to see a change of a given size.
//!
//! A simulated suite has 12 pairs and 20 rounds, as `bench/specs/gate.toml` runs. In
//! each round both sides of a pair share a drift factor (lognormal, σ = 0.15: another
//! process, the drive, the clock), and each measurement has its own noise (lognormal,
//! σ = 0.02) and, 3 times in 100, an outlier 1.3 times slower. Laaber et al. (EMSE 2019)
//! ask of a gate at most 5% false positives over repeated draws; here that bound is on
//! the whole suite.

use everygraph_bench::harness::compare::{Verdict, judge, simultaneous_level};
use everygraph_bench::harness::stats::Rng;

const PAIRS: usize = 12;
const ROUNDS: usize = 20;
const SUITES: usize = 400;
const DELTA: f64 = 0.01;

fn normal(rng: &mut Rng) -> f64 {
    let u = 1.0 - rng.unit();
    let v = rng.unit();
    (-2.0 * u.ln()).sqrt() * (std::f64::consts::TAU * v).cos()
}

fn measurement(rng: &mut Rng, drift: f64) -> f64 {
    let outlier = if rng.unit() < 0.03 { 1.3 } else { 1.0 };
    drift * (0.02 * normal(rng)).exp() * outlier
}

/// The verdicts of every pair of `SUITES` simulated suites, B `effect` times A.
fn suites(effect: f64, seed: u64) -> Vec<Vec<Verdict>> {
    let mut rng = Rng::new(seed);
    let level = simultaneous_level(PAIRS);
    (0..SUITES)
        .map(|_| {
            (0..PAIRS)
                .map(|_| {
                    let ratios: Vec<f64> = (0..ROUNDS)
                        .map(|_| {
                            let drift = (0.15 * normal(&mut rng)).exp();
                            let a = measurement(&mut rng, drift);
                            effect * measurement(&mut rng, drift) / a
                        })
                        .collect();
                    judge(&ratios, level, DELTA).expect("ratios").verdict
                })
                .collect()
        })
        .collect()
}

fn share(suites: &[Vec<Verdict>], bad: impl Fn(&Verdict) -> bool) -> f64 {
    #[allow(clippy::cast_precision_loss, reason = "small counts")]
    let n = suites.iter().filter(|s| s.iter().any(&bad)).count() as f64;
    n / SUITES as f64
}

#[test]
fn unchanged_code_gives_no_detectable_change_in_95_percent_of_suites() {
    for seed in [1, 2] {
        let aa = suites(1.0, seed);
        let alarms = share(&aa, |v| *v != Verdict::NoChange);
        assert!(alarms <= 0.05, "seed {seed}: {alarms} of suites alarm");
    }
    // Nor is a change of δ: the bound holds for every change up to δ.
    for effect in [1.0 + DELTA, 1.0 - DELTA] {
        let alarms = share(&suites(effect, 3), |v| *v != Verdict::NoChange);
        assert!(alarms <= 0.05, "{effect}: {alarms} of suites alarm");
    }
}

/// The share of all pairs whose verdict is `want`.
fn found(suites: &[Vec<Verdict>], want: &Verdict) -> f64 {
    #[allow(clippy::cast_precision_loss, reason = "small counts")]
    let n = suites.iter().flatten().filter(|v| *v == want).count() as f64;
    n / (SUITES * PAIRS) as f64
}

#[test]
fn changes_beyond_delta_are_found() {
    // 20 rounds find most 5% changes and every 10% change.
    for (effect, want, power) in [
        (1.05, Verdict::Slower, 0.75),
        (1.0 / 1.05, Verdict::Faster, 0.75),
        (1.10, Verdict::Slower, 0.99),
    ] {
        let got = found(&suites(effect, 4), &want);
        assert!(got >= power, "{effect}: {got} of pairs found");
    }
}
