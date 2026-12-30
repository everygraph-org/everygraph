// SPDX-License-Identifier: Apache-2.0 OR MIT

//! [`Slots`]: places for discs of radius 1 around one disc, or together as one, in a closed
//! form that no two of them overlap in: rings, or a spiral.

use everygraph_core::math::{cos, sin};

/// The most rings that are tried. More would win for no count: past about 90 discs a spiral
/// is narrower.
const RINGS: usize = 6;
/// How far the spiral goes from one disc to the next, as the root of the area: a disc takes
/// `STEP²` of the square of its radius.
const STEP: f64 = 1.21;
/// The free radius between the disc in the middle of a spiral and the first ones around it.
/// With [`STEP`], the least at which no two discs of the spiral overlap, whatever the radius in
/// the middle.
const START: f64 = 0.1;
/// The golden angle, as a share of the whole turn times `2^64`.
const GOLDEN: u64 = 0x61C8_8646_80B5_83EB;
/// What the comparison of two radii may lose to rounding.
const ROUNDED: f64 = 1e-9;

/// Places for `count` discs of radius 1, from the innermost to the outermost.
#[derive(Clone, Copy, Debug)]
pub(super) struct Slots {
    /// The radius of the disc around all of them, and around what is in the middle.
    pub(super) outer: f64,
    form: Form,
}

#[derive(Clone, Copy, Debug)]
enum Form {
    /// Rings 2 apart from the radius `first` on, with as many discs each, evenly spaced.
    Rings { first: f64, counts: [u32; RINGS] },
    /// `alone` discs in the middle (0 or 1), and the others on a spiral from the radius
    /// `start` on.
    Spiral { alone: u32, start: f64 },
}

/// The least radius of a ring of `count ≥ 2` discs of radius 1.
fn ring(count: u32) -> f64 {
    1.0 / sin(std::f64::consts::PI / f64::from(count))
}

/// The most discs of radius 1 on a ring of `radius`.
fn most(radius: f64) -> u32 {
    if radius < 1.0 - ROUNDED {
        return 1;
    }
    // An arc is longer than its chord.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let mut count = (std::f64::consts::PI * (radius + ROUNDED)) as u32;
    while ring(count) > radius + ROUNDED {
        count -= 1;
    }
    count
}

impl Slots {
    /// The narrowest places for `count ≥ 1` discs around a disc of radius `core`; around
    /// nothing when it is 0.
    pub(super) fn around(core: f64, count: u32) -> Self {
        let (alone, inner) = if core > 0.0 { (0, core) } else { (1, 1.0) };
        let start = inner + 1.0 + START;
        let mut best = Self {
            outer: 1.0,
            form: Form::Spiral { alone, start },
        };
        if count > alone {
            best.outer += best.radius(count - 1);
        }
        for rings in 1..=RINGS {
            best = Self::rings(core, count, rings, best.outer).unwrap_or(best);
        }
        best
    }

    /// Those on `rings` rings, when they are narrower than `than`.
    fn rings(core: f64, count: u32, rings: usize, than: f64) -> Option<Self> {
        #[allow(clippy::cast_precision_loss)]
        let after = |ring: usize| 2.0 * ring as f64;
        // A ring of radius `r` has at most `π · r` discs, or one in the middle, so no smaller
        // ring is enough.
        let (least, middle) = if core > 0.0 {
            (core + 1.0, 0)
        } else {
            (0.0, 1)
        };
        let all: f64 = f64::from(count - middle) / std::f64::consts::PI;
        let each = (all - after(rings - 1) * after(rings) / 4.0) * 2.0 / after(rings);
        let mut first = if each > least { each } else { least };
        loop {
            let outer = first + after(rings - 1) + 1.0;
            if outer >= than {
                return None;
            }
            let mut counts = [0; RINGS];
            let mut next = f64::INFINITY;
            for (ring_of, n) in counts.iter_mut().enumerate().take(rings) {
                *n = most(first + after(ring_of));
                let larger = ring(*n + 1) - after(ring_of);
                next = if larger < next { larger } else { next };
            }
            let room: u32 = counts.iter().sum();
            if room >= count {
                let last = &mut counts[rings - 1];
                *last = last.checked_sub(room - count).filter(|&n| n > 0)?;
                let form = Form::Rings { first, counts };
                return Some(Self { outer, form });
            }
            first = next;
        }
    }

    /// The distance of slot `i` from the middle; it grows with `i`.
    fn radius(&self, i: u32) -> f64 {
        match self.form {
            Form::Rings { first, .. } => first + 2.0 * f64::from(self.on_ring(i).0),
            Form::Spiral { alone, .. } if i < alone => 0.0,
            Form::Spiral { alone, start } => {
                (start * start + STEP * STEP * f64::from(i - alone)).sqrt()
            }
        }
    }

    /// The first of `count` slots that is less than a radius nearer to the middle than the last:
    /// on rings, the first of the last ring.
    pub(super) fn outermost(&self, count: u32) -> u32 {
        let last = self.radius(count - 1);
        let (mut low, mut high) = (0, count - 1);
        while low < high {
            let middle = low.midpoint(high);
            if self.radius(middle) > last - 1.0 {
                high = middle;
            } else {
                low = middle + 1;
            }
        }
        low
    }

    /// The direction of slot `i` from the middle, as a share of the whole turn times `2^64`.
    fn direction(&self, i: u32) -> u64 {
        match self.form {
            Form::Rings { .. } => {
                let (_, at, count) = self.on_ring(i);
                ((u64::from(at) << 32) / u64::from(count)) << 32
            }
            Form::Spiral { .. } => GOLDEN.wrapping_mul(i.into()),
        }
    }

    /// The ring of slot `i`, its place there, and the discs of that ring.
    fn on_ring(&self, i: u32) -> (u8, u32, u32) {
        let Form::Rings { counts, .. } = self.form else {
            return (0, 0, 1);
        };
        let mut at = i;
        for (ring, count) in (0..).zip(counts) {
            if at < count {
                return (ring, at, count);
            }
            at -= count;
        }
        (0, 0, 1)
    }

    /// The centre of slot `i` from the middle.
    pub(super) fn place(&self, i: u32) -> [f64; 2] {
        const WHOLE: f64 = 18_446_744_073_709_551_616.0;
        #[allow(clippy::cast_precision_loss)]
        let angle = std::f64::consts::TAU * (self.direction(i) as f64 / WHOLE);
        let radius = self.radius(i);
        [radius * cos(angle), radius * sin(angle)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No two discs overlap, none is on the disc in the middle or past the outer one, and the
    /// slots go outwards: at every count up to where the spiral repeats itself, around nothing,
    /// around one disc and around groups of them.
    #[test]
    fn slots_are_apart_and_go_outwards() {
        let cores = (0..40).map(|i| {
            if i == 0 {
                0.0
            } else {
                0.7 + 0.3 * f64::from(i)
            }
        });
        let length = |x: f64, y: f64| (x * x + y * y).sqrt();
        for core in cores {
            for count in (1..=130).chain([200, 400, 1000]) {
                let slots = Slots::around(core, count);
                let at: Vec<[f64; 2]> = (0..count).map(|i| slots.place(i)).collect();
                let what = format!("{count} around {core}: {slots:?}");
                let mut last = 0.0;
                for (i, a) in at.iter().enumerate() {
                    let from = length(a[0], a[1]);
                    assert!(
                        from >= last - 1e-9 && from + 1.0 <= slots.outer + 1e-9,
                        "{what}"
                    );
                    assert!(core == 0.0 || from >= core + 1.0 - 1e-9, "{what}");
                    last = from;
                    for b in &at[..i] {
                        let apart = length(a[0] - b[0], a[1] - b[1]);
                        assert!(apart >= 2.0 - 1e-7, "{what}: {i} at {apart}");
                    }
                }
            }
        }
    }

    /// The narrowest known packings of few discs, and the forms on both sides of the change.
    #[test]
    fn the_narrowest_form_is_taken() {
        let outer = |core, count| Slots::around(core, count).outer;
        for (count, packed) in [
            (1, 1.0),
            (2, 2.0),
            (3, 2.1547),
            (4, 2.4142),
            (7, 3.0),
            (19, 5.0),
        ] {
            assert!((outer(0.0, count) - packed).abs() < 1e-3, "{count}");
        }
        assert!((outer(1.0, 6) - 3.0).abs() < 1e-9);
        assert!((outer(1.0, 18) - 5.0).abs() < 1e-9);
        let spiral = |count| matches!(Slots::around(1.0, count).form, Form::Spiral { .. });
        assert!(!spiral(60) && spiral(1000));
        // The first count of a spiral, and none after it on rings.
        let first = (1..1000).find(|&n| spiral(n)).unwrap();
        assert!((first..1000).all(spiral), "{first}");
        // The first disc of a spiral around one is as near to it as START says.
        let around_one = Slots::around(0.0, 1000);
        assert!((around_one.radius(1) - 2.0 - START).abs() < 1e-9);
    }
}
