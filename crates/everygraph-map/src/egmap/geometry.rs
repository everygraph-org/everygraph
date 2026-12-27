// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Where a disc is, and from which zoom it is drawn (§ 3.1, § 3.5): in binary64 from the
//! stored `f32` values, so that every program gives the same answer.

use super::{MAX_ZOOM, TILE_PX};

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
}
