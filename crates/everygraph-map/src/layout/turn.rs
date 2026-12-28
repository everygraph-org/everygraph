// SPDX-License-Identifier: Apache-2.0 OR MIT

//! [`Turn`]: how a group is turned, or mirrored and turned, toward the links that leave it.

/// Where the links of a member that leave its group go: the sum of their directions, each of
/// length 1.
pub(super) type Toward = [f64; 2];

/// A turn around the origin, after a mirror when `side` is −1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Turn {
    cos: f64,
    sin: f64,
    side: f64,
}

impl Turn {
    pub(super) const NONE: Self = Self {
        cos: 1.0,
        sin: 0.0,
        side: 1.0,
    };

    /// The turn at which the sum over `members`, each with its place and its links, of (place ·
    /// direction) is largest: with no angle, from two sums for the turn alone and two for the
    /// mirror. [`NONE`](Self::NONE) when every turn is as good.
    pub(super) fn toward(members: impl Iterator<Item = ([f64; 2], Toward)>) -> Self {
        let (mut plain, mut mirrored) = ([0.0; 2], [0.0; 2]);
        for ([x, y], [a, b]) in members {
            let [xa, yb, xb, ya] = [x * a, y * b, x * b, y * a];
            plain = [plain[0] + (xa + yb), plain[1] + (xb - ya)];
            mirrored = [mirrored[0] + (xa - yb), mirrored[1] + (xb + ya)];
        }
        let long = |[c, s]: [f64; 2]| c * c + s * s;
        let (sums, side) = if long(mirrored) > long(plain) {
            (mirrored, -1.0)
        } else {
            (plain, 1.0)
        };
        let len = long(sums).sqrt();
        if len > 1e-12 {
            let [cos, sin] = sums.map(|a| a / len);
            Self { cos, sin, side }
        } else {
            Self::NONE
        }
    }

    pub(super) fn of(self, [x, y]: [f64; 2]) -> [f64; 2] {
        let y = self.side * y;
        [self.cos * x - self.sin * y, self.sin * x + self.cos * y]
    }

    /// This turn after `first`.
    pub(super) fn after(self, first: Self) -> Self {
        let [cos, sin] = self.of([first.cos, first.sin]);
        Self {
            cos,
            sin,
            side: self.side * first.side,
        }
    }
}

#[cfg(test)]
mod tests {
    use everygraph_core::math::{cos, sin};
    use everygraph_oracle::rng::SplitMix64;

    use super::*;

    /// No other turn, with or without the mirror, gives a larger sum; and a turn after another
    /// is what the two do.
    #[test]
    fn a_turn_is_the_best_one() {
        let mut rng = SplitMix64::new(7);
        let mut one = || rng.next_u64() as f64 / u64::MAX as f64 * 2.0 - 1.0;
        let mut last = Turn::NONE;
        let mut sides = [0; 2];
        for _ in 0..200 {
            let members: Vec<_> = (0..5).map(|_| ([one(), one()], [one(), one()])).collect();
            let sum = |t: Turn| -> f64 {
                let of = members.iter().map(|&(p, [a, b])| (t.of(p), a, b));
                of.map(|([x, y], a, b)| x * a + y * b).sum()
            };
            let best = Turn::toward(members.iter().copied());
            for step in 0..360 {
                let angle = f64::from(step).to_radians();
                let (sin, cos) = (sin(angle), cos(angle));
                for side in [1.0, -1.0] {
                    assert!(sum(Turn { cos, sin, side }) <= sum(best) + 1e-12);
                }
            }
            let p = [one(), one()];
            let ([a, b], [c, d]) = (best.after(last).of(p), best.of(last.of(p)));
            assert!((a - c).abs().max((b - d).abs()) < 1e-12);
            sides[usize::from(best.side < 0.0)] += 1;
            last = best;
        }
        assert!(sides.iter().all(|&n| n > 50), "{sides:?}");
        assert_eq!(
            Turn::toward([([1.0, 0.0], [0.0; 2])].into_iter()),
            Turn::NONE
        );
    }
}
