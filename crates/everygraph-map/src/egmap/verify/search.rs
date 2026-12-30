// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The search of the nodes (§ 5.7): every page once, what each level says of the one below it,
//! and that each node has one name, which is that of the tiles.

use everygraph_core::{ByteSource, NodeArray, usize_of};

use super::super::names;
use super::super::read::MapReader;
use super::super::search::page::text;
use super::super::search::{Search, Told, each_name, each_page};
use super::super::{EgmapError, malformed};
use super::tiles::name_digest;
use super::{Bits, Dense};

/// The names so far.
struct Names<'d> {
    /// The digests of the names of the nodes that the tiles have, less those that came.
    drawn: u64,
    /// The nodes that a tile has, by map position, and that position.
    bits: &'d Bits,
    position: &'d NodeArray<u32>,
    /// 1 for a node that has its name.
    named: &'d mut NodeArray<u64>,
    /// The last name of the page before, and whether that says that it goes on.
    last: Vec<u8>,
    more: bool,
}

impl Names<'_> {
    fn take(&mut self, name: &[u8], node: u32) -> Result<(), EgmapError> {
        let v = usize_of(node);
        if std::mem::replace(&mut self.named[v], 1) == 1 {
            return Err(malformed(format!("node {node} is twice in search.0")));
        }
        if self.bits.get(self.position[v].into()) {
            let mut name = text(name)?.to_owned();
            names::cut(&mut name);
            self.drawn = self.drawn.wrapping_sub(name_digest(node, &name));
        }
        Ok(())
    }
}

impl<S: ByteSource> MapReader<S> {
    /// Checks all of the search, when the map has one. `drawn` is the sum of the digests of the
    /// names of the nodes that a tile has, which are those of the bits of `dense`; its prints are
    /// room.
    pub(super) fn check_search(&self, dense: &mut Dense, drawn: u64) -> Result<(), EgmapError> {
        let Some(search) = self.search() else {
            return Ok(());
        };
        dense.prints.fill(0);
        let mut names = Names {
            drawn,
            bits: &dense.bits,
            position: &dense.position,
            named: &mut dense.prints,
            last: Vec::new(),
            more: false,
        };
        let top = search.levels() - 1;
        let mut next = Vec::new();
        next.extend(std::iter::repeat_n(0, search.levels()));
        self.check_pages(&search, top, &search.root(), &mut next, &mut names)?;
        // The table has as many names as the map has nodes, and no node twice.
        if names.drawn != 0 {
            return Err(malformed("a tile gives a node another name than search.0"));
        }
        Ok(())
    }

    /// Checks the page of level `k` that `told` is about, and all below it; `next` has the number
    /// of the next page of each level.
    fn check_pages(
        &self,
        search: &Search<'_, S>,
        k: usize,
        told: &Told,
        next: &mut [u64],
        names: &mut Names<'_>,
    ) -> Result<(), EgmapError> {
        let section = search.level(k);
        if told.number != next[k] || told.place != self.chunk_place(section, told.number)? {
            return Err(malformed(format!(
                "a page of {} is not what the level above says",
                section.name
            )));
        }
        next[k] += 1;
        let page = self.chunk_at(section, told.number, told.place.clone())?;
        let Some(below) = k.checked_sub(1) else {
            let (nodes, mut first, mut last) = (self.info().nodes, true, Vec::new());
            let more = each_name(&page, told, nodes, |name, node| {
                if first && (told.number > 0 && name == names.last) != names.more {
                    return Err(malformed(
                        "a page of search.0: whether its last text goes on is wrong",
                    ));
                }
                if first && !names.more && !told.starts_past(name) {
                    return Err(malformed(
                        "a page of search.*: a bound is the name after it",
                    ));
                }
                first = false;
                last.clear();
                last.extend_from_slice(name);
                names.take(name, node)
            })?;
            (names.last, names.more) = (last, more);
            return Ok(());
        };
        each_page(
            &page,
            told,
            self.info().nodes,
            search.level(below),
            |told| self.check_pages(search, below, told, next, names),
        )
    }
}
