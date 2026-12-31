// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The levels of an iteration of Leiden, held in five bytes for each node of the graph, however
//! many levels there are.

use everygraph_core::{Memory, NodeArray, par};
use everygraph_kernels::edge_map::Error;

use crate::array::{Whole, array};

/// What a node has that is still the smallest of its group.
const LEADS: u8 = u8::MAX;

/// Nested partitions of the nodes of a graph. The groups of a level are the nodes of the next
/// one, and level 0 has the nodes of the graph. Each level numbers its groups from 0 in the
/// order of their smallest node, as [`Communities`](crate::Communities) does.
///
/// So a group is known by its smallest node of the graph, which is the smallest of its group at
/// each level below too. A node leads its group up to one level, where it goes into the group
/// that a smaller node leads: the number of that level and that of the group are all that is
/// held.
#[derive(Debug)]
pub struct Levels {
    /// The nodes of each level, and last the groups of the last one.
    counts: Vec<u32>,
    /// For each node, the first level where it does not lead its group; [`LEADS`] where it leads
    /// one at them all.
    until: NodeArray<u8>,
    /// Its group there.
    into: NodeArray<u32>,
}

impl Levels {
    /// The bytes for each node.
    pub(crate) const BYTES: u64 = 5;
    /// What they are held for.
    pub(crate) const PURPOSE: &'static str = "community levels";

    /// No level yet, of a graph of `nodes` nodes.
    pub(crate) fn new(nodes: u32, memory: &Memory) -> Result<Self, Error> {
        let n = nodes as usize;
        Ok(Self {
            counts: vec![nodes],
            until: array(memory, Self::PURPOSE, n, |_| LEADS)?,
            into: array(memory, Self::PURPOSE, n, |_| 0)?,
        })
    }

    /// The levels of `maps`: each has the group of each node of its level, the first of a graph of
    /// `nodes` nodes.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] for a map that has not one value for each node of its level, or whose
    /// groups are not numbered by their smallest node; [`Error::Memory`].
    pub fn of(nodes: u32, maps: &[&[u32]], memory: &Memory) -> Result<Self, Error> {
        let mut levels = Self::new(nodes, memory)?;
        for map in maps {
            levels.push(map)?;
        }
        Ok(levels)
    }

    /// Takes every level away.
    pub(crate) fn clear(&mut self) {
        self.counts.truncate(1);
        self.until.whole_mut().fill(LEADS);
    }

    /// Adds the level where the group of each node is that of `map`.
    pub(crate) fn push(&mut self, map: &[u32]) -> Result<(), Error> {
        let level = u8::try_from(self.len()).ok().filter(|&l| l < LEADS);
        let level = level.ok_or(Error::Invalid("communities: too many levels"))?;
        if map.len() != *self.counts.last().expect("the nodes") as usize {
            return Err(Error::Invalid(
                "communities: a level is not one value per node of the level below",
            ));
        }
        let (mut map, mut groups) = (par::watched(map), 0);
        let nodes = self.until.whole_mut().iter_mut();
        for (until, into) in nodes.zip(self.into.whole_mut()) {
            if *until != LEADS {
                continue;
            }
            let &group = map.next().expect("a node of the level");
            if group > groups {
                return Err(Error::Invalid(
                    "communities: a level is not numbered by smallest node",
                ));
            }
            if group == groups {
                groups += 1;
            } else {
                (*until, *into) = (level, group);
            }
        }
        self.counts.push(groups);
        Ok(())
    }

    /// How many there are.
    #[must_use]
    pub fn len(&self) -> usize {
        self.counts.len() - 1
    }

    /// Whether there is none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The number of groups of `level`, from 0 at the finest.
    ///
    /// # Panics
    ///
    /// There is no such level.
    #[must_use]
    pub fn groups(&self, level: usize) -> u32 {
        self.counts[level + 1]
    }

    /// The group of each node of `level`, from 0 at the finest.
    ///
    /// # Errors
    ///
    /// [`Error::Memory`]: the array does not fit `memory`.
    ///
    /// # Panics
    ///
    /// There is no such level.
    pub fn map(&self, level: usize, memory: &Memory) -> Result<NodeArray<u32>, Error> {
        assert!(level < self.len(), "a level that there is not");
        let mut out = array(memory, "a level", self.counts[level] as usize, |_| 0)?;
        let (mut at, mut groups) = (out.whole_mut().iter_mut(), 0);
        let nodes = self.until.whole().iter().zip(self.into.whole());
        for (&until, &into) in par::watched(nodes) {
            let until = usize::from(until);
            if until < level {
                continue;
            }
            *at.next().expect("a node of the level") = if until == level {
                into
            } else {
                groups += 1;
                groups - 1
            };
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 255 levels are held, and one more is refused: its number is the mark of a node that leads.
    /// Kills a run of levels whose last ones are taken for that mark or for the first ones.
    #[test]
    fn the_levels_are_at_most_255() {
        let memory = Memory::unlimited();
        // Each level joins the last node that is left to the first one.
        let maps: Vec<Vec<u32>> = (0..256_u32)
            .map(|level| (0..300 - level).map(|v| v % (299 - level)).collect())
            .collect();
        let of = |levels: usize| {
            let maps: Vec<&[u32]> = maps[..levels].iter().map(Vec::as_slice).collect();
            Levels::of(300, &maps, &memory)
        };
        let levels = of(255).unwrap();
        assert_eq!(levels.len(), 255);
        for (level, map) in maps[..255].iter().enumerate() {
            assert_eq!(levels.map(level, &memory).unwrap().whole(), &map[..]);
        }
        let refused = of(256).unwrap_err().to_string();
        assert!(refused.contains("too many levels"), "{refused}");
    }
}
