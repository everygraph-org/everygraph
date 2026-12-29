// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Where a disc is, from which zoom it is drawn, and how large it is at the quarters of a zoom
//! (§ 3.1, § 3.4, § 3.5): in binary64 from the stored `f32` values, so that every program gives
//! the same answer.

use std::ops::RangeInclusive;

use super::{CLOSER, MAX_ZOOM, TILE_PX};

/// A disc: its centre and its radius, in units of the map's width.
pub(crate) type Disc = (f32, f32, f32);

/// The disc of the root, the largest of the map (§ 5.3).
pub(crate) const ROOT: Disc = (0.5, 0.5, 0.5);

/// The zoom of what no zoom shows.
pub(crate) const NEVER: u8 = MAX_ZOOM + 1;

/// The least zoom at which a radius `r` has `px` pixels or more; [`NEVER`] when that is past
/// the deepest zoom of a file.
pub(crate) fn size(r: f32, px: f64) -> u8 {
    (0..=MAX_ZOOM)
        .find(|&z| f64::from(r) * f64::from(TILE_PX << z) >= px)
        .unwrap_or(NEVER)
}

/// The last quarter of a zoom: that of the closest view of the deepest map.
pub(crate) const LAST_QUARTER: u8 = 4 * (MAX_ZOOM + CLOSER);

/// `2^(k/4)`, rounded to binary64.
const STEPS: [f64; 4] = [
    1.0,
    f64::from_bits(0x3FF3_06FE_0A31_B715),
    std::f64::consts::SQRT_2,
    f64::from_bits(0x3FFA_E89F_995A_D3AD),
];

/// The pixels of a length `d` of the map at quarter `q` (§ 3.4). The product with the step is
/// the only one that rounds.
pub(crate) fn pixels(d: f64, q: u8) -> f64 {
    d * STEPS[usize::from(q % 4)] * f64::from(TILE_PX << (q / 4))
}

/// The least quarter at which a radius `r` has `px` pixels or more; one more than
/// [`LAST_QUARTER`] when none is.
pub(crate) fn quarter(r: f32, px: f64) -> u8 {
    (0..=LAST_QUARTER)
        .find(|&q| pixels(r.into(), q) >= px)
        .unwrap_or(LAST_QUARTER + 1)
}

/// Whether a region of radius `r` takes almost all of the drawn one of radius `around` that
/// holds it, so that the two would be one outline (§ 3.1).
pub(crate) fn fills(r: f32, around: f32) -> bool {
    10.0 * f64::from(r) > 9.0 * f64::from(around)
}

fn in_unit(v: f32) -> bool {
    (0.0..=1.0).contains(&v) && v.to_bits() != (-0.0_f32).to_bits()
}

/// Whether `disc` is one: its centre in the map, and a radius (§ 4.3).
pub(super) fn is_disc((x, y, r): Disc) -> bool {
    in_unit(x) && in_unit(y) && r > 0.0 && r <= 1.0
}

/// The square of tile `(z, tx, ty)` in binary64: `(x0, x1, y0, y1)`, exact.
fn square(z: u8, tx: u32, ty: u32) -> (f64, f64, f64, f64) {
    let w = 1.0 / f64::from(1_u32 << z);
    (
        f64::from(tx) * w,
        f64::from(tx + 1) * w,
        f64::from(ty) * w,
        f64::from(ty + 1) * w,
    )
}

/// Whether the disc has more than a point in common with the closed square of tile
/// `(z, tx, ty)`, and does not cover it (§ 3.5).
pub(crate) fn placed((x, y, r): Disc, z: u8, tx: u32, ty: u32) -> bool {
    let (x0, x1, y0, y1) = square(z, tx, ty);
    let (cx, cy, rr) = (f64::from(x), f64::from(y), f64::from(r));
    let (dx, dy) = (
        (x0 - cx).max(cx - x1).max(0.0),
        (y0 - cy).max(cy - y1).max(0.0),
    );
    dx * dx + dy * dy < rr * rr && !covers((x, y, r), z, tx, ty)
}

/// The columns of the tiles of zoom `z` that are nearer than `r` to `c`, by the arithmetic of
/// [`placed`]; or the rows.
pub(crate) fn near(c: f32, r: f32, z: u8) -> RangeInclusive<u32> {
    let (c, r) = (f64::from(c), f64::from(r));
    let (across, last) = (f64::from(1_u32 << z), (1_u32 << z) - 1);
    let meets = |d: f64| d * d < r * r;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let at = ((c * across) as u32).min(last);
    let (mut first, mut end) = (at, at);
    while first > 0 && meets(c - f64::from(first) / across) {
        first -= 1;
    }
    while end < last && meets(f64::from(end + 1) / across - c) {
        end += 1;
    }
    first..=end
}

/// Whether the disc holds every corner of tile `(z, tx, ty)` (§ 3.5).
pub(crate) fn covers((x, y, r): Disc, z: u8, tx: u32, ty: u32) -> bool {
    let (x0, x1, y0, y1) = square(z, tx, ty);
    let (cx, cy, r) = (f64::from(x), f64::from(y), f64::from(r));
    let (ex, ey) = ((cx - x0).max(x1 - cx), (cy - y0).max(y1 - cy));
    ex * ex + ey * ey <= r * r
}

/// Whether `disc` is inside `outer` (§ 3.5).
pub(crate) fn inside(disc: Disc, outer: Disc) -> bool {
    let (x, y, r) = (f64::from(disc.0), f64::from(disc.1), f64::from(disc.2));
    let (px, py, pr) = (f64::from(outer.0), f64::from(outer.1), f64::from(outer.2));
    let (dx, dy) = (x - px, y - py);
    r <= pr && dx * dx + dy * dy <= (pr - r) * (pr - r)
}

/// Whether two discs do not overlap; they may touch (§ 3.5).
pub(crate) fn apart(a: Disc, b: Disc) -> bool {
    let (dx, dy) = (
        f64::from(a.0) - f64::from(b.0),
        f64::from(a.1) - f64::from(b.1),
    );
    let both = f64::from(a.2) + f64::from(b.2);
    dx * dx + dy * dy >= both * both
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inside_is_closed_and_placed_is_open_at_the_boundary() {
        assert!(inside((0.5, 0.5, 0.25), (0.5, 0.5, 0.25)));
        assert!(inside((0.75, 0.5, 0.25), (0.5, 0.5, 0.5)));
        assert!(!inside((0.75, 0.5, 0.25), (0.5, 0.5, 0.4999)));
        assert!(!inside((0.5, 0.5, 0.3), (0.5, 0.5, 0.25)));
        // Tile 1/0/0 is [0, 0.5]²: a disc that touches its edge, or its corner, has nothing to
        // draw in it; one holding every corner covers it, so it is not placed there.
        assert!(!placed((0.75, 0.25, 0.25), 1, 0, 0));
        assert!(placed((0.75, 0.25, 0.25_f32.next_up()), 1, 0, 0));
        assert!(!placed((0.546_875, 0.5625, 0.078_125), 1, 0, 0));
        assert!(!placed((0.25, 0.25, 0.36), 1, 0, 0));
        assert!(placed((0.25, 0.25, 0.35), 1, 0, 0));
        // Off the axes: the distance is that of both coordinates.
        assert!(!inside((0.75, 0.75, 0.2), (0.5, 0.5, 0.5)));
        assert!(!placed((0.6, 0.6, 0.12), 1, 0, 0));
        assert!(in_unit(0.0) && in_unit(1.0) && !in_unit(-0.0));
        assert!(is_disc((0.0, 1.0, 1.0)) && is_disc((0.0, 1.0, f32::from_bits(1))));
        assert!(!is_disc((0.0, 1.0, 0.0)) && !is_disc((0.0, 1.0, 1.0_f32.next_up())));
    }

    /// Each side of each limit: a `>` for a `>=`, or a zoom more, fails here.
    #[test]
    fn a_disc_is_drawn_from_the_first_zoom_at_which_it_has_its_pixels() {
        assert_eq!(size(0.5, 128.0), 0);
        assert_eq!(size(0.5_f32.next_down(), 128.0), 1);
        assert_eq!(size(1.0 / 512.0, 128.0), 8);
        // 2^-23 of the map's width.
        assert_eq!(size(f32::EPSILON, 2.0), 16);
        assert_eq!(size(f32::EPSILON.next_down(), 2.0), 17);
        assert!(!fills(9.0, 10.0) && fills(9.0_f32.next_up(), 10.0));
    }

    /// The quarters of a zoom grow by the fourth root of 2 and meet the zooms exactly: a step in
    /// the wrong place, or a `>` for a `>=`, fails here.
    #[test]
    fn a_quarter_of_a_zoom_is_the_least_with_the_pixels() {
        for z in 0..=20 {
            assert_eq!(quarter(1.0 / 256.0, f64::from(1_u32 << z)), 4 * z);
        }
        let pixels: Vec<f64> = (0..=LAST_QUARTER).map(|q| pixels(1.0, q)).collect();
        for pair in pixels.windows(2) {
            let ratio = pair[1] / pair[0];
            assert!(
                (ratio * ratio * ratio * ratio - 2.0).abs() < 1e-14,
                "{ratio}"
            );
        }
        assert_eq!(quarter(1.0, 256.1), 1);
        assert_eq!(quarter(1.0, pixels[LAST_QUARTER as usize]), LAST_QUARTER);
        assert_eq!(quarter(1.0, 1e9), LAST_QUARTER + 1);
    }

    /// The tiles near a disc are all those that it meets, by the arithmetic of `placed`, also
    /// where it ends on an edge or past the map: a column too few on either side fails here.
    #[test]
    fn the_tiles_near_a_disc_are_those_that_it_meets() {
        for (c, r) in [
            (0.5_f32, 0.25_f32),
            (0.5, 0.25_f32.next_up()),
            (0.375, 0.001),
            (0.0, 0.3),
            (1.0, 0.1),
            (0.7, 0.9),
            (0.25_f32.next_down(), 1e-7),
        ] {
            for z in 0..6 {
                let meets = |x: &u32| {
                    let (x0, x1, ..) = square(z, *x, 0);
                    let d = (x0 - f64::from(c)).max(f64::from(c) - x1).max(0.0);
                    d * d < f64::from(r) * f64::from(r)
                };
                let all: Vec<u32> = (0..1 << z).filter(meets).collect();
                assert_eq!(near(c, r, z).collect::<Vec<_>>(), all, "{c}, {r}, {z}");
            }
        }
    }
}
