// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The pages of the search of the nodes (§ 5.7), laid out from the text apart from the crate's
//! builder: with as many names and pages below in each as a test asks for, and with what a test
//! changes in one.

use super::raw::{Array, Raw, gzip};

/// The bytes of a page of these maps, the least that a reader takes.
pub const PAGE: usize = 4096;

/// What a page says, before it is bytes.
#[derive(Clone, Debug, Default)]
pub struct Page {
    /// The integers before its texts: `before`, `count`, `more` and `bytes`, or `before`, `count`,
    /// `child`, `start` and `bytes`.
    pub head: Vec<u64>,
    /// The length of each text, and what it shares with the one before it.
    pub parts: Vec<[u64; 2]>,
    /// The rest of each text, one after the other.
    pub texts: Vec<u8>,
    /// The integers beside each text.
    pub beside: Vec<u64>,
    /// What follows its content.
    pub after: Vec<u8>,
}

impl Page {
    /// One of `texts`, with `head` before the bytes of them.
    fn of(mut head: Vec<u64>, texts: &[&[u8]], beside: Vec<u64>) -> Self {
        let mut page = Self::default();
        let mut last: &[u8] = &[];
        for text in texts {
            let shared = last.iter().zip(*text).take_while(|(a, b)| a == b).count();
            page.parts.push([text.len() as u64, shared as u64]);
            page.texts.extend(&text[shared..]);
            last = text;
        }
        head.push(page.texts.len() as u64);
        Self {
            head,
            beside,
            ..page
        }
    }

    /// Its bytes, with zeros to the end of its chunk unless it is the `last` of its array.
    pub fn bytes(&self, last: bool) -> Vec<u8> {
        let mut out = Vec::new();
        let put = |n: u64, out: &mut Vec<u8>| {
            let mut n = n;
            while n >= 0x80 {
                out.push(n as u8 | 0x80);
                n >>= 7;
            }
            out.push(n as u8);
        };
        for &n in self.head.iter().chain(self.parts.as_flattened()) {
            put(n, &mut out);
        }
        out.extend(&self.texts);
        self.beside.iter().for_each(|&n| put(n, &mut out));
        out.extend(&self.after);
        if !last {
            assert!(out.len() <= PAGE, "{} bytes in a page", out.len());
            out.resize(PAGE, 0);
        }
        out
    }
}

/// What the search has of an identifier: as few of its first characters as have more than 1,024
/// bytes together, or all of it.
pub fn beginning(name: &str) -> &str {
    let mut ends = name.char_indices().map(|(at, c)| at + c.len_utf8());
    ends.find(|&end| end > 1024)
        .map_or(name, |end| &name[..end])
}

/// The names of the nodes in the order of the search, each with its node.
pub fn in_order(names: &[String]) -> Vec<(String, u32)> {
    let names = names.iter().map(|name| beginning(name).to_owned());
    let mut names: Vec<_> = names.zip(0..).collect();
    names.sort();
    names
}

/// The arrays `search.*` of a map whose nodes have `names`, with `per` texts in a page. `edit`
/// changes a page, given its level and its number there; the lengths that the page above it has
/// are of what it leaves.
pub fn arrays(
    names: &[String],
    per: usize,
    mut edit: impl FnMut(usize, usize, &mut Page),
) -> Vec<Array> {
    let names = in_order(names);
    // Of each page of the level: its last text, its names, and their bound.
    let mut below: Vec<(Vec<u8>, u64)> = Vec::new();
    let mut pages = Vec::new();
    let chunks: Vec<&[(String, u32)]> = names.chunks(per).collect();
    let mut before = 0;
    for (i, own) in chunks.iter().enumerate() {
        let last = own.last().unwrap().0.as_bytes();
        let next = chunks.get(i + 1).map(|next| next[0].0.as_bytes());
        let ids = [0].into_iter().chain(own.iter().map(|n| i64::from(n.1)));
        let steps = own.iter().zip(ids).map(|(name, last)| {
            let step = i64::from(name.1) - last;
            (if step < 0 { -2 * step - 1 } else { 2 * step }) as u64
        });
        let more = u64::from(next == Some(last));
        let texts: Vec<&[u8]> = own.iter().map(|n| n.0.as_bytes()).collect();
        let head = vec![before, own.len() as u64, more];
        pages.push(Page::of(head, &texts, steps.collect()));
        let bound = next.map_or(last, |next| {
            let short = last.iter().zip(next).take_while(|(a, b)| a == b).count() + 1;
            if last != next && short < next.len() {
                &next[..short]
            } else {
                last
            }
        });
        below.push((bound.to_vec(), own.len() as u64));
        before += own.len() as u64;
    }
    let mut out: Vec<Array> = Vec::new();
    loop {
        let (level, count) = (out.len(), pages.len());
        let mut bytes = Vec::new();
        for (i, page) in pages.iter_mut().enumerate() {
            edit(level, i, page);
            bytes.extend(page.bytes(i + 1 == count));
        }
        let mut lengths = bytes.chunks(PAGE).map(|page| gzip(page).len() as u64);
        out.push(Array {
            name: format!("search.{level}"),
            code: 1,
            width: 1,
            chunk: PAGE as u32,
            bytes: bytes.clone(),
            table: None,
        });
        if count == 1 {
            return out;
        }
        let (mut start, mut before) = (0, 0);
        let (mut above, mut next) = (Vec::new(), Vec::new());
        for (i, own) in below.chunks(per).enumerate() {
            let texts: Vec<&[u8]> = own.iter().map(|(bound, _)| &bound[..]).collect();
            let lengths: Vec<u64> = lengths.by_ref().take(own.len()).collect();
            let beside = own.iter().zip(&lengths);
            let beside = beside.flat_map(|((_, names), &length)| [length, *names]);
            let head = vec![before, own.len() as u64, (i * per) as u64, start];
            next.push(Page::of(head, &texts, beside.collect()));
            let names = own.iter().map(|(_, names)| names).sum::<u64>();
            above.push((own.last().unwrap().0.clone(), names));
            start += lengths.iter().sum::<u64>();
            before += names;
        }
        (below, pages) = (above, next);
    }
}

impl Raw {
    /// The same file with the search of its nodes, which have `names`, as [`arrays`] makes it.
    pub fn searched(
        mut self,
        names: &[String],
        per: usize,
        edit: impl FnMut(usize, usize, &mut Page),
    ) -> Self {
        self.arrays.extend(arrays(names, per, edit));
        self
    }
}
