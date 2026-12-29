// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The hues of the children of the root (§ 3.2), step by step as the text has them: each score is
//! made from all pairs.

use super::Disc;

/// The colour of what has no hue.
pub const NEUTRAL: u8 = 9;
/// The children of the root that have a hue.
pub const COLOURED: usize = 256;
/// The margins of two different colours: each row has those with the colours before it.
const MARGINS: [&[u32]; 10] = [
    &[],
    &[19069],
    &[9667, 16391],
    &[10636, 11666, 23148],
    &[10232, 17510, 12176, 18655],
    &[9453, 16273, 11155, 9987, 9571],
    &[14006, 9220, 10184, 10146, 18356, 12822],
    &[9069, 10225, 11006, 9396, 9448, 11385, 8174],
    &[12429, 7688, 20128, 10012, 11203, 9867, 9821, 9116],
    &[7740, 10061, 10034, 13782, 9649, 10454, 9685, 10732, 9140],
];

fn margin(a: u8, b: u8) -> u32 {
    let row = MARGINS[usize::from(a.max(b))];
    row.get(usize::from(a.min(b))).copied().unwrap_or(0)
}

/// Whether less than the radius of the smaller one is between two discs.
pub fn touch(a: Disc, b: Disc) -> bool {
    let of = |d: Disc| [d.0, d.1, d.2].map(f64::from);
    let ([ax, ay, ar], [bx, by, br]) = (of(a), of(b));
    let (dx, dy, near) = (ax - bx, ay - by, (ar + br) + ar.min(br));
    dx * dx + dy * dy < near * near
}

/// The colours of `tops`: the disc of each, its nodes, and whether it is neutral.
pub fn hues(tops: &[(Disc, u64, bool)]) -> Vec<u8> {
    let count = tops.len();
    let near = |i: usize| (0..count).filter(move |&j| j != i && touch(tops[i].0, tops[j].0));
    let near: Vec<Vec<usize>> = (0..count).map(|i| near(i).collect()).collect();
    let live: Vec<usize> = (0..count).filter(|&i| !tops[i].2).collect();
    let score = |got: &[Option<u8>]| {
        let colour = |i: usize| got[i].unwrap();
        let mut all: Vec<u32> = Vec::new();
        for i in 0..count {
            let pairs = near[i]
                .iter()
                .filter(|&&j| i < j && !(tops[i].2 && tops[j].2));
            all.extend(pairs.map(|&j| margin(colour(i), colour(j))));
        }
        all.sort_unstable();
        let used: Vec<u8> = (0..9).filter(|&hue| got.contains(&Some(hue))).collect();
        let two = used.iter().flat_map(|&a| used.iter().map(move |&b| (a, b)));
        let two = two.filter(|(a, b)| a < b).map(|(a, b)| margin(a, b));
        let least = all.first().map_or(10_000, |&m| m.min(10_000));
        (least, used.len(), two.min().unwrap_or(u32::MAX), all)
    };
    let mut best = None;
    for run in 0..16_u32 {
        let mut s = (run + 1).wrapping_mul(2_654_435_769);
        let keys: Vec<u64> = (tops.iter())
            .map(|top| {
                s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                if run == 0 { top.1 } else { s.into() }
            })
            .collect();
        let mut got: Vec<Option<u8>> = tops.iter().map(|t| t.2.then_some(NEUTRAL)).collect();
        for _ in &live {
            let around = |i: usize| {
                let mut taken: Vec<u8> = near[i].iter().filter_map(|&j| got[j]).collect();
                taken.sort_unstable();
                taken.dedup();
                taken
            };
            let open = live.iter().copied().filter(|&i| got[i].is_none());
            let next = open.max_by_key(|&i| (around(i).len(), keys[i], std::cmp::Reverse(i)));
            let (i, taken) = (next.unwrap(), around(next.unwrap()));
            let used = |hue: u8| got.iter().filter(|&&c| c == Some(hue)).count();
            let apart = |hue: u8| {
                let least = taken.iter().map(|&c| margin(hue, c)).min();
                std::cmp::Reverse(least.map_or(10_000, |m| m.min(10_000)))
            };
            let free = (0..9).filter(|hue| !taken.contains(hue));
            let hue = free.min_by_key(|&hue| (apart(hue), used(hue), hue));
            let hue = hue.or_else(|| (0..9).min_by_key(|&hue| (used(hue), hue)));
            got[i] = hue;
        }
        let mut now = score(&got);
        for _ in 0..20 {
            let mut has_moved = false;
            for &i in &live {
                for hue in 0..9 {
                    let before = got[i].replace(hue);
                    let new = score(&got);
                    if new > now {
                        (now, has_moved) = (new, true);
                    } else {
                        got[i] = before;
                    }
                }
            }
            if !has_moved {
                break;
            }
        }
        if best.as_ref().is_none_or(|(least, _)| now > *least) {
            best = Some((now, got));
        }
    }
    let best = best.map_or_else(Vec::new, |b| b.1);
    best.into_iter().map(|c| c.unwrap_or(NEUTRAL)).collect()
}
