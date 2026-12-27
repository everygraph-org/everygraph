// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The main members of a region (§ 5.3): its most connected nodes, as far as chance does
//! not explain their degree. The steps of [`stands_out`] are part of the format.

use everygraph_core::to_f64;

/// The most main members of a region.
pub(super) const MOST: usize = 3;
/// What `regions.main` has in the place of a member that is not there.
pub(super) const NONE: u32 = u32::MAX;

/// A node of a region.
#[derive(Clone, Copy, Debug)]
pub(super) struct Member {
    pub(super) degree: u64,
    pub(super) id: u32,
    /// Its map position.
    pub(super) position: u32,
}

/// What the choice of the main members needs of some nodes.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Standing {
    nodes: u64,
    /// The sum of their degrees.
    degrees: u64,
    /// The first of them: by degree, the highest first, then by id.
    first: [Option<Member>; MOST],
}

impl Standing {
    pub(super) fn add(&mut self, node: Member) {
        self.nodes += 1;
        self.degrees += node.degree;
        self.place(node);
    }

    /// Adds the nodes of `other`, none of which is here.
    pub(super) fn join(&mut self, other: &Self) {
        self.nodes += other.nodes;
        self.degrees += other.degrees;
        other.first.iter().flatten().for_each(|&m| self.place(m));
    }

    fn place(&mut self, node: Member) {
        let before = |m: &Option<Member>| {
            m.is_some_and(|m| (node.degree, m.id) < (m.degree, node.id))
        };
        let at = self.first.iter().take_while(|m| before(m)).count();
        if let Some(rest) = self.first.get_mut(at..).filter(|rest| !rest.is_empty()) {
            rest.rotate_right(1);
            rest[0] = Some(node);
        }
    }

    /// The map positions of the main members, and [`NONE`] after the last.
    pub(super) fn main(&self) -> [u32; MOST] {
        let most = self.first[0].map_or(0, |m| m.degree);
        let mut main = [NONE; MOST];
        let named = self.first.iter().flatten().take_while(|m| {
            m.degree.saturating_mul(10) >= most && stands_out(m.degree, self.nodes, self.degrees)
        });
        for (place, m) in main.iter_mut().zip(named) {
            *place = m.position;
        }
        main
    }
}

/// Whether fewer than one of `nodes` nodes would have the degree `degree` or more, if the
/// links that give them the degrees of the sum `degrees` fell on them at random (Poisson's
/// law with their mean): `(nodes − 1) · Σ_{i ≥ degree} t(i) < Σ_{i < degree} t(i)`, each term
/// divided by `t(degree)`.
fn stands_out(degree: u64, nodes: u64, degrees: u64) -> bool {
    if u128::from(degree) * u128::from(nodes) < u128::from(degrees) {
        return false;
    }
    let mean = to_f64(degrees) / to_f64(nodes);
    let (mut above, mut term) = (1.0, 1.0);
    for i in degree + 1.. {
        term = term * mean / to_f64(i);
        let more = above + term;
        if more <= above {
            break;
        }
        above = more;
    }
    let want = to_f64(nodes - 1) * above;
    let (mut below, mut term) = (0.0, 1.0);
    for i in (1..=degree).rev() {
        term = term * to_f64(i) / mean;
        let more = below + term;
        if more > want {
            return true;
        }
        if more <= below {
            break;
        }
        below = more;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The limits are those of a program with exact integers in the place of the binary64
    /// values, at means from 1/100 to 10^6: an overflow, a sum that stops too early or a term
    /// too many moves one.
    #[test]
    fn the_least_degree_that_stands_out_is_that_of_exact_sums() {
        for (nodes, degrees, least) in [
            (100, 1, 1),
            (10_000, 100, 2),
            (1000, 10, 2),
            (10, 5, 2),
            (64, 160, 7),
            (100, 200, 7),
            (5000, 14_000, 11),
            (100_000, 270_000, 13),
            (4_000_000, 68_000_000, 42),
            (1000, 100_000, 133),
            (1000, 1_000_000, 1100),
            (50, 50_000_000, 1_002_055),
            (1_000_000, 1_000_000_000_000, 1_004_758),
            (4_294_967_295, 171_798_691_800, 86),
        ] {
            assert!(stands_out(least, nodes, degrees), "{nodes} {degrees}");
            assert!(!stands_out(least - 1, nodes, degrees), "{nodes} {degrees}");
        }
    }

    #[test]
    fn a_node_alone_stands_out_when_it_has_a_link() {
        assert!(stands_out(1, 1, 1));
        assert!(!stands_out(0, 1, 0));
        // Equal nodes: none does, however few.
        assert!(!stands_out(4, 2, 8) && !stands_out(1_000_000, 3, 3_000_000));
        // Nor one below the mean.
        assert!(!stands_out(1, 1000, 1_000_000_000));
    }

    #[test]
    fn the_first_three_are_by_degree_then_by_id_and_have_a_tenth_of_the_first() {
        let node = |id: u32, degree| Member {
            degree,
            id,
            position: 100 + id,
        };
        let of = |nodes: &[(u32, u64)]| {
            // One by one, and as two parts that are joined.
            let mut all = Standing::default();
            nodes.iter().for_each(|&(id, d)| all.add(node(id, d)));
            let (left, right) = nodes.split_at(nodes.len() / 2);
            let [mut one, mut two] = [Standing::default(); 2];
            left.iter().for_each(|&(id, d)| one.add(node(id, d)));
            right.iter().for_each(|&(id, d)| two.add(node(id, d)));
            one.join(&two);
            assert_eq!(one.main(), all.main());
            all.main()
        };
        let small = (10..200).map(|id| (id, 1));
        let with = |hubs: &[(u32, u64)]| {
            let nodes: Vec<_> = small.clone().chain(hubs.iter().copied()).collect();
            of(&nodes)
        };
        assert_eq!(with(&[(7, 90), (5, 90), (6, 90), (4, 90)]), [104, 105, 106]);
        assert_eq!(with(&[(1, 30), (2, 200), (3, 40)]), [102, 103, 101]);
        // 20 is a tenth of 200, and 19 is less.
        assert_eq!(with(&[(1, 20), (2, 200)]), [102, 101, NONE]);
        assert_eq!(with(&[(1, 19), (2, 200)]), [102, NONE, NONE]);
        assert_eq!(with(&[]), [NONE; MOST]);
    }
}
