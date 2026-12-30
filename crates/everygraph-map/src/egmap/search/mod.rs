// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The search of the nodes by their identifiers (§ 5.7): a sorted table in pages, with levels of
//! pages above it that say where each is. A look-up reads one page a level.

pub(crate) mod page;

use std::ops::Range;

use everygraph_core::{ByteSource, widen};

use super::read::MapReader;
use super::sections::Section;
use super::write::MapInfo;
use super::{EgmapError, Element, gzip, malformed};
use page::{Head, Of, bad, open, stepped};

/// The most bytes of a text that is a whole identifier; and of any text, which ends with the
/// character that passes them.
pub(crate) const WHOLE: usize = 1024;
pub(crate) const LONGEST: usize = WHOLE + 4;
/// The bytes of a page that the writer makes, and the least that a reader takes.
pub(crate) const PAGE: u32 = 16_384;
const LEAST_PAGE: u32 = 4096;
/// The most levels: each has at most a third of the pages of the one below it.
const LEVELS: usize = 16;
/// The most pages that a search keeps.
const KEPT: usize = 8;

/// What the search has of the identifier `name`: all of it, or as few of its first characters as
/// have more than [`WHOLE`] bytes.
pub(crate) fn cut(name: &str) -> &str {
    &name[..name.ceil_char_boundary(WHOLE + 1)]
}

/// The name of the array of level `k`.
pub(crate) fn level(k: usize) -> String {
    format!("search.{k}")
}

/// Checks the levels of a map of `info`, of which `find` gives the arrays by name, and `last` is
/// the largest number that one of them has.
pub(super) fn check<'s>(
    info: &MapInfo,
    find: impl Fn(&str) -> Option<&'s Section>,
    last: Option<usize>,
) -> Result<(), EgmapError> {
    let Some(last) = last else {
        return Ok(());
    };
    if info.nodes == 0 {
        return Err(malformed("a map without nodes has search.*"));
    }
    if last >= LEVELS {
        return Err(malformed("search.* has more than 16 levels"));
    }
    let mut below = info.nodes.saturating_add(1);
    for k in 0..=last {
        let name = level(k);
        let s = find(&name).ok_or_else(|| malformed(format!("the array {name} is missing")))?;
        if s.element != Element::U8 || s.chunk < LEAST_PAGE {
            return Err(malformed(format!("section {name} has no pages")));
        }
        // Each page has one below it, or a name.
        if s.chunks() >= below || (s.chunks() == 1) != (k == last) {
            return Err(malformed(format!("section {name} is no level of an index")));
        }
        below = s.chunks();
    }
    Ok(())
}

/// The identifier of a node, as the search of a map has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeName {
    /// Its text: as UTF-8, not cut as in a tile.
    pub text: String,
    /// The node.
    pub node: u32,
}

impl NodeName {
    /// Whether the text is all of the identifier; else it is its beginning, and other nodes may
    /// have the same one.
    #[must_use]
    pub fn is_whole(&self) -> bool {
        self.text.len() <= WHOLE
    }
}

/// What the index says of a page.
#[derive(Clone, Debug, Default)]
pub(super) struct Told {
    /// Its number in its array, and where it is there.
    pub(super) number: u64,
    pub(super) place: Range<u64>,
    /// The names before it, and those in it or below it.
    pub(super) before: u64,
    names: u64,
    /// The bounds of the page before it, and its own; `None` where nothing says it.
    above: Option<Vec<u8>>,
    bound: Option<Vec<u8>>,
}

impl Told {
    /// What is known of the root.
    fn root(root: &Section, nodes: u64) -> Self {
        Self {
            place: 0..root.index_start().unwrap_or(0),
            names: nodes,
            ..Self::default()
        }
    }

    /// The place after its last name.
    fn end(&self) -> u64 {
        self.before + self.names
    }

    /// Refuses a page whose head is another than this.
    fn has(&self, head: &Head, names: u64) -> Result<(), EgmapError> {
        if (head.before, names) == (self.before, self.names) {
            Ok(())
        } else {
            Err(bad("other names than the index says"))
        }
    }

    /// Whether `text` is past the bound of the page before it, as the first name of a page is
    /// where the last one of that page does not go on.
    pub(super) fn starts_past(&self, text: &[u8]) -> bool {
        self.above.as_ref().is_none_or(|above| above[..] < *text)
    }

    fn starts_after(&self, text: &[u8]) -> bool {
        self.above.as_ref().is_none_or(|above| above[..] <= *text)
    }
}

/// Calls `f` with each name of a page of a map of `nodes` nodes, of which the index says `told`: its
/// text, which is UTF-8, and its node.
/// Gives whether its last text goes on. What `f` has seen is right only if this has no error.
pub(super) fn each_name(
    page: &[u8],
    told: &Told,
    nodes: u64,
    mut f: impl FnMut(&[u8], u32) -> Result<(), EgmapError>,
) -> Result<bool, EgmapError> {
    let (head, mut rows) = open(page, true)?;
    told.has(&head, head.count)?;
    let (mut node, mut first) = (0, true);
    while let Some(order) = rows.next()? {
        let last = node;
        node = stepped(last, rows.value()?, nodes)?;
        let ordered = order.is_gt() || order.is_eq() && node > last;
        if !if first {
            told.starts_after(&rows.text)
        } else {
            ordered
        } {
            return Err(bad("the names are not in order"));
        }
        first = false;
        rows.check_text()?;
        f(&rows.text, node)?;
    }
    let more = head.of == Of::Names { more: true };
    let ends = told.end() == nodes;
    if more && ends {
        return Err(bad("its last text goes on, and no name follows"));
    }
    let right = told.bound.as_ref().is_none_or(|bound| {
        if more || ends {
            *bound == rows.text
        } else {
            *bound >= rows.text
        }
    });
    if !right {
        return Err(bad("its last name is not the one that the index says"));
    }
    Ok(more)
}

/// Calls `f` with what a page of the index says of each page below it, which are of `below`; `told`
/// is what is known of the page itself, in a map of `nodes` nodes.
pub(super) fn each_page(
    page: &[u8],
    told: &Told,
    nodes: u64,
    below: &Section,
    mut f: impl FnMut(&Told) -> Result<(), EgmapError>,
) -> Result<(), EgmapError> {
    let (head, mut rows) = open(page, false)?;
    let Of::Pages { child, start } = head.of else {
        return Err(bad("names in place of pages"));
    };
    let chunks_end = below.index_start().unwrap_or(0);
    let missing = || bad("the pages below it do not fill their array");
    let last = child.checked_add(head.count).ok_or_else(missing)?;
    if last > below.chunks() || (child == 0) != (start == 0) {
        return Err(missing());
    }
    let mut each = Told {
        number: child,
        place: start..start,
        before: head.before,
        above: told.above.clone(),
        ..Told::default()
    };
    let mut names = 0_u64;
    while let Some(order) = rows.next()? {
        let first = each.bound.is_none();
        if !if first {
            each.starts_after(&rows.text)
        } else {
            order.is_ge()
        } {
            return Err(bad("the bounds are not in order"));
        }
        let (len, count) = (rows.value()?, rows.value()?);
        let end = each.place.end.checked_add(len);
        let end = end.filter(|&end| len > 0 && end <= chunks_end);
        names = names.checked_add(count).ok_or_else(missing)?;
        if count == 0 || names > told.names {
            return Err(bad("other names than the index says"));
        }
        if !first {
            each.number += 1;
            each.before += each.names;
            std::mem::swap(&mut each.above, &mut each.bound);
        }
        each.place = each.place.end..end.ok_or_else(missing)?;
        each.names = count;
        let bound = each.bound.get_or_insert_default();
        bound.clear();
        bound.extend_from_slice(&rows.text);
        f(&each)?;
    }
    told.has(&head, names)?;
    // The last page below it is the last of its array, ends where that does, and has the last name.
    let ends = last == below.chunks();
    if [each.place.end == chunks_end, told.end() == nodes] != [ends; 2] {
        return Err(missing());
    }
    if told.bound.is_some() && told.bound != each.bound {
        return Err(bad("its bound is not that of the last page below it"));
    }
    Ok(())
}

/// What a look-up goes to.
enum Key<'k> {
    /// The first name whose text is not below this.
    Text(&'k [u8]),
    /// The name at this place of the table.
    Place(u64),
}

impl Key<'_> {
    /// Whether it is in the page of `told`, when it is in none before it.
    fn is_in(&self, told: &Told) -> bool {
        match self {
            Self::Text(text) => told.bound.as_ref().is_some_and(|b| b[..] >= **text),
            Self::Place(place) => told.end() > *place,
        }
    }
}

/// The search of the nodes of a map ([`MapReader::search`]), by the places of the names in their
/// order: that of the bytes of their texts, and of the nodes where texts are equal.
///
/// Each look-up reads one page for each level of the index, of [`levels`](Self::levels), but
/// those that it kept from the last ones. A page that breaks a rule of § 5.7 is an error; that a
/// name is that of its node in the graph, nothing in the file can say.
#[derive(Debug)]
pub struct Search<'r, S> {
    map: &'r MapReader<S>,
    levels: Vec<&'r Section>,
    /// The last pages, each with its level and its place there; the last one read first.
    kept: Vec<(usize, u64, Vec<u8>)>,
}

impl<S: ByteSource> MapReader<S> {
    /// The search of its nodes, when the map has one.
    #[must_use]
    pub fn search(&self) -> Option<Search<'_, S>> {
        let levels = (0..).map_while(|k| self.section(&level(k)));
        let levels: Vec<_> = levels.collect();
        (!levels.is_empty()).then_some(Search {
            map: self,
            levels,
            kept: Vec::new(),
        })
    }
}

impl<S: ByteSource> Search<'_, S> {
    /// The levels of the search: the pages of the names, and those of the index above them.
    #[must_use]
    pub fn levels(&self) -> usize {
        self.levels.len()
    }

    /// The array of level `k`, and what is known of the root.
    pub(super) fn level(&self, k: usize) -> &Section {
        self.levels[k]
    }

    pub(super) fn root(&self) -> Told {
        Told::root(self.levels[self.levels.len() - 1], self.map.info().nodes)
    }

    /// The places of the names that `text` finds as a whole identifier: those of the text, and
    /// where it is `T:rest`, with a type of node `T`, those of `rest` that have this type.
    ///
    /// More than one node can have a text: nodes of several types, and those whose identifiers
    /// have more than 1,024 bytes and begin alike ([`NodeName::is_whole`]). No name is in both:
    /// where `rest` begins as the text does, up to there, its names are those of the text.
    ///
    /// # Errors
    ///
    /// [`EgmapError::Malformed`] for a page that breaks a rule, [`EgmapError::Read`] if the
    /// source fails.
    pub fn exact(&mut self, text: &str) -> Result<[Range<u64>; 2], EgmapError> {
        let text = (text, cut(text));
        let all = self.equal(text.1)?;
        let typed = text.0.split_once(':');
        let typed = typed.and_then(|(name, rest)| {
            let nodes = self.map.metadata().nodes_of(name)?;
            Some((nodes, cut(rest)))
        });
        let typed = typed.filter(|(_, rest)| *rest != text.1);
        let of_type = match typed {
            None => 0..0,
            Some((nodes, rest)) => {
                let named = self.equal(rest)?;
                let first = self.first_node(named.clone(), nodes.start)?;
                first..self.first_node(first..named.end, nodes.end)?
            }
        };
        Ok([all, of_type])
    }

    /// The places of all names that begin with `text`.
    ///
    /// # Errors
    ///
    /// As [`exact`](Self::exact).
    pub fn beginning(&mut self, text: &str) -> Result<Range<u64>, EgmapError> {
        let text = cut(text).as_bytes();
        let first = self.first(text)?;
        let mut after = Vec::new();
        after.extend_from_slice(text);
        let Some(last) = after.last_mut() else {
            return Ok(first..self.map.info().nodes);
        };
        // No byte of UTF-8 is 255.
        *last += 1;
        Ok(first..self.first(&after)?)
    }

    /// The names at `places`, in their order, those after the last node left out; all of them are
    /// held, so the caller bounds how many.
    ///
    /// # Errors
    ///
    /// As [`exact`](Self::exact).
    pub fn names(&mut self, places: Range<u64>) -> Result<Vec<NodeName>, EgmapError> {
        let mut found = Vec::new();
        let places = places.start..places.end.min(self.map.info().nodes);
        let mut next = places.start;
        while next < places.end
            && let Some((page, told)) = self.find(&Key::Place(next))?
        {
            let mut place = told.before;
            each_name(&page, &told, self.map.info().nodes, |text, node| {
                if (next..places.end).contains(&place) {
                    let text = page::text(text)?.to_owned();
                    found.push(NodeName { text, node });
                }
                place += 1;
                Ok(())
            })?;
            next = told.end();
            self.keep(0, told.place.start, page);
        }
        Ok(found)
    }

    /// The places of the names whose text is `text`.
    fn equal(&mut self, text: &str) -> Result<Range<u64>, EgmapError> {
        let Some((page, told)) = self.find(&Key::Text(text.as_bytes()))? else {
            let nodes = self.map.info().nodes;
            return Ok(nodes..nodes);
        };
        let (mut below, mut equal) = (0, 0);
        let more = each_name(&page, &told, self.map.info().nodes, |own, _| {
            below += u64::from(own < text.as_bytes());
            equal += u64::from(own == text.as_bytes());
            Ok(())
        })?;
        let (first, end) = (told.before + below, told.end());
        self.keep(0, told.place.start, page);
        if equal > 0 && more && first + equal == end {
            let after = [text.as_bytes(), &[0]].concat();
            return Ok(first..self.first(&after)?);
        }
        Ok(first..first + equal)
    }

    /// The place of the first name whose text is not below `text`.
    fn first(&mut self, text: &[u8]) -> Result<u64, EgmapError> {
        let nodes = self.map.info().nodes;
        let Some((page, told)) = self.find(&Key::Text(text))? else {
            return Ok(nodes);
        };
        let mut below = 0;
        each_name(&page, &told, nodes, |own, _| {
            below += u64::from(own < text);
            Ok(())
        })?;
        self.keep(0, told.place.start, page);
        Ok(told.before + below)
    }

    /// The first of `places`, whose names have one text, where the node is not below `node`.
    fn first_node(&mut self, places: Range<u64>, node: u64) -> Result<u64, EgmapError> {
        let (mut from, mut end) = (places.start, places.end);
        while from < end
            && let Some((page, told)) = self.find(&Key::Place(u64::midpoint(from, end)))?
        {
            // All of them that are in this page, at once.
            let own = from.max(told.before)..end.min(told.end());
            let (mut place, mut below) = (told.before, 0);
            each_name(&page, &told, self.map.info().nodes, |_, of| {
                below += u64::from(own.contains(&place) && u64::from(of) < node);
                place += 1;
                Ok(())
            })?;
            self.keep(0, told.place.start, page);
            if below == own.end - own.start {
                from = own.end;
            } else if below > 0 {
                return Ok(own.start + below);
            } else {
                end = own.start;
            }
        }
        Ok(from)
    }

    /// The page of names that has `key`, and what the index says of it; `None` past the last name.
    fn find(&mut self, key: &Key<'_>) -> Result<Option<(Vec<u8>, Told)>, EgmapError> {
        let mut told = self.root();
        for k in (1..self.levels.len()).rev() {
            let page = self.page(k, &told)?;
            let mut found = None;
            each_page(
                &page,
                &told,
                self.map.info().nodes,
                self.levels[k - 1],
                |page| {
                    if found.is_none() && key.is_in(page) {
                        found = Some(page.clone());
                    }
                    Ok(())
                },
            )?;
            self.keep(k, told.place.start, page);
            match found {
                Some(page) => told = page,
                None => return Ok(None),
            }
        }
        Ok(Some((self.page(0, &told)?, told)))
    }

    /// The page of level `k` that `told` is about: one that it kept, or read.
    fn page(&mut self, k: usize, told: &Told) -> Result<Vec<u8>, EgmapError> {
        let kept = self.kept.iter();
        let mut kept = kept.map(|(level, place, _)| (*level, *place));
        if let Some(i) = kept.position(|of| of == (k, told.place.start)) {
            return Ok(self.kept.remove(i).2);
        }
        (self.map).chunk_at(self.levels[k], told.number, told.place.clone())
    }

    fn keep(&mut self, k: usize, place: u64, page: Vec<u8>) {
        self.kept.truncate(KEPT - 1);
        self.kept.insert(0, (k, place, page));
    }
}

/// The most pages of the names of a table of `names` names, and of all its levels, whose texts
/// have at most `longest` bytes. `bytes` bounds the bytes of all names in one page without end.
pub(crate) fn pages(names: u64, bytes: u64, longest: usize) -> [u64; 2] {
    // What a page has at least when the next text has no room in it.
    let page = u64::from(PAGE) - widen(page::room(longest));
    // The first text of a page shares nothing.
    let first = (bytes / (page - widen(longest)) + 1).min(names);
    let (mut last, mut all) = (first, first);
    while last > 1 {
        last = last * widen(longest + page::BESIDE) / page + 1;
        all += last;
    }
    [first, all]
}

/// The most bytes in the file of `pages` pages of all levels, with their chunk indexes: what the
/// bound of the compressed bytes has to spare for each page is more than its places there.
pub(crate) fn file_bytes(pages: u64) -> u64 {
    gzip::bound(pages * u64::from(PAGE), pages)
}
