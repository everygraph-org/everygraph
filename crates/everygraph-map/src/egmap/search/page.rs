// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A page of the search of the nodes (§ 5.7): texts in order, each coded against the one before
//! it, with a node or a page below for each. It is read in place: a page can hold texts that are
//! a thousand times its bytes.

use std::cmp::Ordering;

use everygraph_core::{index, leb128, widen};

use super::super::{EgmapError, malformed};
use super::{LONGEST, WHOLE};

/// The most bytes before the texts of a page: five integers, of 5, 3, 5, 10 and 3 bytes.
const HEAD: usize = 26;
/// The bytes that a page has for one text more than those of the text, at most: its length and
/// what it shares, and a node; or the length and the names of a page.
pub(crate) const BESIDE: usize = 4 + 8;

/// The most bytes that a page takes for its head and a text of `longest` bytes, and so the most
/// that it leaves empty when the next one has no room.
pub(crate) const fn room(longest: usize) -> usize {
    HEAD + longest + BESIDE
}

/// The error of a page that breaks a rule.
pub(super) fn bad(what: &str) -> EgmapError {
    malformed(format!("a page of search.*: {what}"))
}

fn read(page: &[u8], at: &mut usize) -> Result<u64, EgmapError> {
    leb128::read(page, at).map_err(|_| bad("an integer past its end or 64 bits"))
}

/// What a page starts with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Head {
    /// The names before the first of the page, or before the first below it.
    pub(crate) before: u64,
    /// Its names, or the pages below it.
    pub(crate) count: u64,
    pub(crate) of: Of,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Of {
    /// Names; whether the last text goes on in the next page.
    Names { more: bool },
    /// Pages: the number of the first in its array, and where it starts there.
    Pages { child: u64, start: u64 },
}

/// The texts of a page, one after the other, and the integers beside each.
#[derive(Debug)]
pub(super) struct Rows<'p> {
    page: &'p [u8],
    /// Where the next of the three runs are.
    lengths: usize,
    texts: usize,
    values: usize,
    left: u64,
    /// The last text, and how much of it is that of the one before it.
    pub(super) text: Vec<u8>,
    shared: usize,
}

/// Opens a page of names, or of the index, and checks the lengths of its texts.
pub(super) fn open(page: &[u8], names: bool) -> Result<(Head, Rows<'_>), EgmapError> {
    let mut at = 0;
    let mut int = || read(page, &mut at);
    let (before, count) = (int()?, int()?);
    let of = if names {
        match int()? {
            more @ 0..=1 => Of::Names { more: more == 1 },
            _ => return Err(bad("a text goes on or not")),
        }
    } else {
        Of::Pages {
            child: int()?,
            start: int()?,
        }
    };
    let bytes = int()?;
    // Each text has three integers or more.
    if count == 0 || count > widen(page.len() / 3) {
        return Err(bad("no text, or more than it has room for"));
    }
    let lengths = at;
    let (mut last, mut sum) = (0, 0);
    for _ in 0..count {
        let (length, shared) = (read(page, &mut at)?, read(page, &mut at)?);
        if length > widen(LONGEST) || shared > length.min(last) {
            return Err(bad("a text is too long, or shares more than there is"));
        }
        last = length;
        sum += length - shared;
    }
    if sum != bytes || bytes > widen(page.len() - at) {
        return Err(bad("the texts do not have the bytes that it says"));
    }
    let rows = Rows {
        page,
        lengths,
        texts: at,
        values: at + index(bytes),
        left: count,
        text: Vec::new(),
        shared: 0,
    };
    Ok((Head { before, count, of }, rows))
}

impl Rows<'_> {
    /// Goes to the next text, and says how it compares with the last one, or with none; `None`
    /// at the end, after which there are only zeros.
    pub(super) fn next(&mut self) -> Result<Option<Ordering>, EgmapError> {
        let Some(left) = self.left.checked_sub(1) else {
            if self.page[self.values..].iter().any(|&b| b != 0) {
                return Err(bad("bytes after its content"));
            }
            return Ok(None);
        };
        self.left = left;
        // `open` read all of them.
        let length = index(read(self.page, &mut self.lengths)?);
        let shared = index(read(self.page, &mut self.lengths)?);
        let own = &self.page[self.texts..][..length - shared];
        self.texts += own.len();
        let order = own.cmp(&self.text[shared..]);
        self.text.truncate(shared);
        self.text.extend_from_slice(own);
        self.shared = shared;
        Ok(Some(order))
    }

    /// Checks the last text, where the one before it was checked: it is an identifier or as much of
    /// the beginning of one as the search has. Of what they share only the last character, which may
    /// end otherwise here, is read again.
    pub(super) fn check_text(&self) -> Result<(), EgmapError> {
        let shared = &self.text[..self.shared];
        let last = shared.iter().rposition(|&b| b & 0xC0 != 0x80);
        text(&self.text[last.unwrap_or(0)..])?;
        // The first byte of the last character.
        let last = self.text.iter().rposition(|&b| b & 0xC0 != 0x80);
        if last.is_some_and(|last| last > WHOLE) {
            return Err(bad("a beginning that is longer than the least"));
        }
        Ok(())
    }

    /// The next integer beside the texts.
    pub(super) fn value(&mut self) -> Result<u64, EgmapError> {
        read(self.page, &mut self.values)
    }
}

/// `text` as UTF-8.
pub(in crate::egmap) fn text(text: &[u8]) -> Result<&str, EgmapError> {
    std::str::from_utf8(text).map_err(|_| bad("a text that is not UTF-8"))
}

/// The step from node `last` to node `node`, as a zigzag integer.
fn step(last: u32, node: u32) -> u64 {
    let step = i64::from(node) - i64::from(last);
    ((step << 1) ^ (step >> 63)).cast_unsigned()
}

/// The node to which `step` goes from `last`, if it is below `nodes`.
pub(super) fn stepped(last: u32, step: u64, nodes: u64) -> Result<u32, EgmapError> {
    let step = (step >> 1).cast_signed() ^ -(step & 1).cast_signed();
    let node = i64::from(last).checked_add(step);
    node.and_then(|v| u32::try_from(v).ok())
        .filter(|&v| u64::from(v) < nodes)
        .ok_or_else(|| bad("a node that the map does not have"))
}

/// A page being filled.
#[derive(Debug, Default)]
pub(crate) struct Filling {
    /// The bytes that it may have.
    size: usize,
    count: u64,
    lengths: Vec<u8>,
    texts: Vec<u8>,
    values: Vec<u8>,
    /// The last text, and the last node.
    last: Vec<u8>,
    node: u32,
}

impl Filling {
    /// A page of `size` bytes, which has room for any text.
    pub(crate) fn new(size: u32) -> Self {
        Self {
            size: everygraph_core::usize_of(size),
            ..Self::default()
        }
    }

    /// Its last text.
    pub(crate) fn last(&self) -> &[u8] {
        &self.last
    }

    fn has_room(&self, text: &[u8]) -> bool {
        let used = self.lengths.len() + self.texts.len() + self.values.len();
        used + room(text.len()) <= self.size
    }

    /// Adds a name, which is after the last one; or gives false where it has no room for one of
    /// its length.
    pub(crate) fn name(&mut self, text: &[u8], node: u32) -> bool {
        let fits = self.has_room(text);
        if fits {
            leb128::write(&mut self.values, step(self.node, node));
            self.node = node;
            self.text(text);
        }
        fits
    }

    /// The same for a page below, of `len` bytes, with its bound and its names.
    pub(crate) fn page(&mut self, bound: &[u8], len: u64, names: u64) -> bool {
        let fits = self.has_room(bound);
        if fits {
            leb128::write(&mut self.values, len);
            leb128::write(&mut self.values, names);
            self.text(bound);
        }
        fits
    }

    fn text(&mut self, text: &[u8]) {
        let shared = shared(&self.last, text);
        for n in [text.len(), shared] {
            leb128::write(&mut self.lengths, widen(n));
        }
        self.texts.extend_from_slice(&text[shared..]);
        self.last.truncate(shared);
        self.last.extend_from_slice(&text[shared..]);
        self.count += 1;
    }

    /// Writes the page into `out`, with zeros to its end unless it is the `last` of its array,
    /// and empties it.
    pub(crate) fn take(&mut self, before: u64, of: Of, last: bool, out: &mut Vec<u8>) {
        out.clear();
        let count = std::mem::take(&mut self.count);
        let (a, b) = match of {
            Of::Names { more } => (more.into(), None),
            Of::Pages { child, start } => (child, Some(start)),
        };
        let head = [Some(before), Some(count), Some(a), b];
        for n in head.into_iter().flatten().chain([widen(self.texts.len())]) {
            leb128::write(out, n);
        }
        for run in [&mut self.lengths, &mut self.texts, &mut self.values] {
            out.append(run);
        }
        if !last {
            out.extend(std::iter::repeat_n(0, self.size - out.len()));
        }
        self.last.clear();
        self.node = 0;
    }
}

/// How many bytes at the start of `a` and `b` are the same.
pub(crate) fn shared(a: &[u8], b: &[u8]) -> usize {
    a.iter().zip(b).take_while(|(a, b)| a == b).count()
}

/// The shortest bound between a page whose last text is `last` and one whose first is `next`:
/// not below the one, and below the other unless they are equal (§ 5.7).
pub(crate) fn bound<'t>(last: &'t [u8], next: &'t [u8]) -> &'t [u8] {
    let short = shared(last, next) + 1;
    if last != next && short < next.len() {
        &next[..short]
    } else {
        last
    }
}
