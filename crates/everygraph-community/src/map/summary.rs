// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What is in the regions of a stored map tree (`docs/spec/eg-communities.md` § 8): the
//! most common categories of their nodes, or their nodes of highest score.
//!
//! They come from the tree and one node column alone, so a tree has them whatever made
//! its regions.
//!
//! - **Categories.** The categories of the nodes are laid out leaf by leaf in the order of
//!   the tree, so the nodes of every region are one run of them. From the deepest regions
//!   up, each run is sorted in place and its equal values are counted: exact counts without
//!   a table, whatever the number of categories. The sort gains nothing from the sorted runs
//!   of the children, so each level of the tree sorts all the nodes again, the root's in one
//!   task.
//! - **Nodes.** The highest nodes of a region are among the highest of its children.

use std::cmp::Reverse;
use std::num::NonZeroUsize;

use everygraph_core::{ByteSink, ByteSource, Memory, NodeArray, index, le, par, widen};
use everygraph_format::columns::{ColumnType, SectionNames};
use everygraph_format::container::{
    Container, ContainerError, GraphIdentity, Input, Provenance, ResultKey, StoredResult, Writer,
};

use super::read::{Regions, Rows, StoredMap, column_input, declared, same};
use super::store::{MEMBERSHIP, PARENT, invalid, store_parts};
use crate::array::{Whole, array};
use crate::hierarchy::HierarchyError;
use crate::hierarchy::read::column;

/// The operation of the result (`results/summary/<key>`).
pub const OPERATION: &str = "summary";
/// The version of the layout and of the algorithm that fills it, in the key.
pub const VERSION: u32 = 1;

/// What a summary keeps of each region: `k` values of a column with a row per node, which
/// is column `column` of `scope`: `nodes` for a property of the nodes, or a stored result's
/// name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Kept<'a> {
    /// What the values are.
    pub by: By,
    /// Where the column is.
    pub scope: &'a str,
    /// Its name.
    pub column: &'a str,
    /// How many are kept, 1 or more.
    pub k: u32,
}

/// What the values of a summary's column are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    /// Categories, of a text column: the most common are kept, those of equal counts by
    /// their text.
    Category,
    /// Scores, of a column of integers or floats: the nodes of highest score are kept,
    /// those of equal scores in graph order. A node without a value, or with a NaN, has no
    /// score.
    Score,
}

impl By {
    fn name(self) -> &'static str {
        match self {
            Self::Category => "category",
            Self::Score => "score",
        }
    }

    /// The parts of its summary: a value per region, then `k` per region.
    fn parts(self) -> &'static [&'static str] {
        match self {
            Self::Category => &["valued", "category", "count"],
            Self::Score => &["ranked", "node"],
        }
    }
}

/// The summary of every region of a map tree.
#[derive(Debug)]
#[non_exhaustive]
pub struct Summary {
    /// The values kept of each region.
    pub k: u32,
    /// Its parts by name. The first has a value per region, the others `k` per region, the
    /// values not used being 0.
    ///
    /// - By category: `valued`, the nodes of the region that have a value; `category`, the
    ///   smallest node of the graph with that category, in decreasing order of count; and
    ///   `count`, the region's nodes with it. The nodes of the other categories are what
    ///   `valued` has more than the counts.
    /// - By score: `ranked`, the nodes kept; and `node`, those nodes in decreasing order of
    ///   score.
    pub parts: Vec<(&'static str, NodeArray<u32>)>,
    /// What it was computed from.
    inputs: Vec<Input>,
}

/// The key of the summary `kept` on the map tree of `tree`.
///
/// # Errors
///
/// None in practice: the names are valid.
pub fn key(
    graph: GraphIdentity,
    tree: &ResultKey,
    kept: &Kept<'_>,
) -> Result<ResultKey, ContainerError> {
    ResultKey::new(graph, OPERATION, VERSION, true)?
        .with("tree", &tree.section_name()?)?
        .with("by", kept.by.name())?
        .with("scope", kept.scope)?
        .with("column", kept.column)?
        .with("k", &kept.k.to_string())
}

/// The categories of a text column of a file in memory, numbered by their text.
struct Categories<'f> {
    rows: Rows<'f>,
    /// The number of each code.
    of_code: NodeArray<u32>,
    /// How many there are.
    count: usize,
}

/// The text of code `code` of `rows`; `None` when its dictionary is broken.
fn text<'f>(rows: &Rows<'f>, code: usize) -> Option<&'f [u8]> {
    let d = rows.layout.dictionary()?;
    let data = rows.bytes.get(index(d.data.start)..index(d.data.end))?;
    let at = |i: usize| {
        let offset = le::array(rows.bytes, index(d.offsets.start) + 4 * i);
        u32::from_le_bytes(offset) as usize
    };
    data.get(at(code)..at(code + 1))
}

impl<'f> Categories<'f> {
    fn new(rows: Rows<'f>, memory: &Memory) -> Result<Self, HierarchyError> {
        let codes = rows.layout.dictionary().map(|d| index(d.values));
        let codes = codes.ok_or_else(|| invalid("a category column that is not of text"))?;
        if (0..codes).any(|c| text(&rows, c).is_none()) {
            return Err(invalid("a category column whose dictionary is broken"));
        }
        let mut by_text = array(memory, CATEGORIES, codes, |c| {
            u32::try_from(c).unwrap_or(u32::MAX)
        })?;
        let of = |c: u32| text(&rows, c as usize);
        by_text
            .whole_mut()
            .sort_unstable_by(|&a, &b| of(a).cmp(&of(b)));
        let mut of_code = array(memory, CATEGORIES, codes, |_| 0_u32)?;
        let mut count = 0;
        for (i, &c) in by_text.iter().enumerate() {
            count += u32::from(i == 0 || of(by_text[i - 1]) != of(c));
            of_code[c as usize] = count - 1;
        }
        Ok(Self {
            rows,
            of_code,
            count: count as usize,
        })
    }

    /// The category of node `v`; `None` when it has none.
    fn of(&self, v: usize) -> Result<Option<u32>, HierarchyError> {
        let v = widen(v);
        if !self.rows.valid(v) {
            return Ok(None);
        }
        let code = u32::from_le_bytes(self.rows.integer(v, false).0);
        match self.of_code.get(code as usize) {
            Some(&c) => Ok(Some(c)),
            None => Err(invalid("a code past the dictionary of its column")),
        }
    }
}

/// Whether a column of type `ty` holds scores: integers or floats of at most 8 bytes. A time
/// is no score.
fn scores(ty: ColumnType) -> bool {
    ty.is_numeric() && ty.width() <= 8 && !matches!(ty, ColumnType::Timestamp(_))
}

/// The score of node `v` as an integer of the same order; `None` when it has none.
fn score(rows: &Rows<'_>, v: u32) -> Option<u64> {
    const SIGN: u64 = 1 << 63;
    let v = u64::from(v);
    if !rows.valid(v) {
        return None;
    }
    if matches!(rows.layout.ty(), ColumnType::Float32 | ColumnType::Float64) {
        // A stored float is no negative zero, so the order of the bits is that of the values.
        let x = rows.float(v);
        let bits = x.to_bits();
        let ordered = if x.is_sign_negative() {
            !bits
        } else {
            bits | SIGN
        };
        return (!x.is_nan()).then_some(ordered);
    }
    let signed = !matches!(
        rows.layout.ty(),
        ColumnType::UInt8 | ColumnType::UInt16 | ColumnType::UInt32 | ColumnType::UInt64
    );
    let x = u64::from_le_bytes(rows.integer(v, signed).0);
    Some(if signed { x ^ SIGN } else { x })
}

/// The purposes of what a summary holds.
const CATEGORIES: &str = "summary categories";
const REGIONS: &str = "summary regions";

/// The most bytes that a summary of a tree of `regions` regions over `nodes` nodes
/// reserves, `codes` being the texts of its column's dictionary and `kept` the
/// places for values, `k` a region.
fn bytes(by: By, nodes: u64, regions: u64, codes: u64, kept: u64) -> u64 {
    // The tree: a leaf a node, and the parent, the depth and the children of each region.
    let tree = 4 * nodes + 12 * regions;
    match by {
        // Two numbers a text; the categories in tree order; for each region, the run and
        // the nodes with a value, and at most twice the ends of its level; and the
        // categories and the counts kept.
        By::Category => (tree + 8 * codes + 4 * nodes + 20 * regions + 12)
            .saturating_add(kept.saturating_mul(8)),
        By::Score => (tree + 4 * regions).saturating_add(kept.saturating_mul(4)),
    }
}

/// The summary `kept` of every region of the map tree `tree` of the graph of `file`, which
/// is held in memory (a memory map): one pass over the nodes, then one over them for each
/// level of the tree. It holds 4 bytes a node for the tree, by category 4 more a node and
/// 8 for each text of the column, and what it returns.
///
/// # Errors
///
/// [`Error::Memory`](everygraph_kernels::edge_map::Error::Memory) before any work when the
/// budget has not the bytes it needs, which the error says;
/// [`HierarchyError::Invalid`] for a column that is not there, has not a row per node or is
/// not of the type [`By`] says; [`HierarchyError::Argument`] for a `k` of 0; the errors of
/// the file.
pub fn summarize<S: ByteSource>(
    file: &Container<S>,
    tree: &StoredMap<'_, S>,
    kept: &Kept<'_>,
    memory: &Memory,
) -> Result<Summary, HierarchyError> {
    let k = kept.k as usize;
    if k == 0 {
        return Err(HierarchyError::Argument("a summary that keeps nothing"));
    }
    let rows = Rows::open(file, kept.scope, kept.column)?;
    if rows.layout.rows() != u64::from(tree.nodes()) {
        return Err(invalid("a column without a row per node"));
    }
    let codes = rows.layout.dictionary().map_or(0, |d| d.values);
    let places = (tree.regions() as usize)
        .checked_mul(k)
        .ok_or_else(|| invalid("more values kept than can be counted"))?;
    let (nodes, regions) = (tree.nodes().into(), tree.regions().into());
    let need = bytes(kept.by, nodes, regions, codes, widen(places));
    declared(memory, "summary", need)?;
    let values = match kept.by {
        By::Category => {
            let categories = Categories::new(rows, memory)?;
            common(&Regions::read(tree, memory)?, &categories, k, memory)?
        }
        By::Score if scores(rows.layout.ty()) => {
            highest(&Regions::read(tree, memory)?, &rows, k, memory)?
        }
        By::Score => {
            return Err(invalid(
                "a score column that is not of integers or floats of at most 8 bytes",
            ));
        }
    };
    let mut inputs = tree.inputs(&[PARENT, MEMBERSHIP]);
    let column = SectionNames::new(kept.scope, kept.column).column;
    inputs.extend(column_input(file, &column)?);
    Ok(Summary {
        k: kept.k,
        parts: kept.by.parts().iter().copied().zip(values).collect(),
        inputs,
    })
}

/// The parts of the summary by category.
fn common(
    t: &Regions,
    categories: &Categories<'_>,
    k: usize,
    memory: &Memory,
) -> Result<Vec<NodeArray<u32>>, HierarchyError> {
    let r = t.parent.len();
    let mut valued = array(memory, REGIONS, r, |_| 0_u32)?;
    let mut first = array(memory, CATEGORIES, categories.count, |_| u32::MAX)?;
    for (v, &leaf) in t.membership.iter().enumerate() {
        if let Some(c) = categories.of(v)? {
            valued[leaf as usize] += 1;
            let f = &mut first[c as usize];
            *f = (*f).min(u32::try_from(v).unwrap_or(u32::MAX));
        }
    }
    for x in (1..r).rev() {
        valued[t.parent[x] as usize] += valued[x];
    }
    // The run of a region starts where its parent's does, after those of the siblings
    // before it. `next` is where the run of its next child, or its next node, goes.
    let mut start = array(memory, REGIONS, r, |_| 0_u32)?;
    let mut next = array(memory, REGIONS, r, |_| 0_u32)?;
    for x in 1..r {
        let p = t.parent[x] as usize;
        start[x] = next[p];
        next[x] = next[p];
        next[p] += valued[x];
    }
    let mut runs = array(memory, CATEGORIES, valued[0] as usize, |_| 0_u32)?;
    for (v, &leaf) in t.membership.iter().enumerate() {
        if let Some(c) = categories.of(v)? {
            let at = &mut next[leaf as usize];
            runs[*at as usize] = c;
            *at += 1;
        }
    }
    drop(next);
    let mut category = array(memory, REGIONS, r * k, |_| 0_u32)?;
    let mut count = array(memory, REGIONS, r * k, |_| 0_u32)?;
    let mut end = r;
    while end > 0 {
        // The regions of one depth have consecutive ids and runs in their order.
        let from = t.depth.whole().partition_point(|&d| d < t.depth[end - 1]);
        let level = from..end;
        let cuts = array(memory, REGIONS, level.len() + 1, |i| {
            if i < level.len() {
                start[from + i]
            } else {
                start[end - 1] + valued[end - 1]
            }
        })?;
        par::for_each_range_mut(runs.whole_mut(), cuts.whole(), SOME, |i, run| {
            // What follows it before the next region's run is of a leaf nearer the root.
            run[..valued[from + i] as usize].sort_unstable();
        });
        let kept = (
            &mut category.whole_mut()[from * k..end * k],
            &mut count.whole_mut()[from * k..end * k],
        );
        let slots = array(memory, REGIONS, level.len() + 1, |i| widen(i * k))?;
        par::for_each_range_mut(kept, slots.whole(), SOME, |i, (category, count)| {
            let x = from + i;
            let run = &runs.whole()[start[x] as usize..][..valued[x] as usize];
            for same in run.chunk_by(|a, b| a == b) {
                let n = u32::try_from(same.len()).unwrap_or(u32::MAX);
                // The runs come by text, so of equal counts the first stays.
                let at = count.partition_point(|&c| c >= n);
                if at < k {
                    count[at..].rotate_right(1);
                    category[at..].rotate_right(1);
                    (category[at], count[at]) = (first[same[0] as usize], n);
                }
            }
        });
        end = from;
    }
    Ok(vec![valued, category, count])
}

/// The regions of a task.
const SOME: NonZeroUsize = NonZeroUsize::new(64).expect("non-zero");

/// The parts of the summary by score.
fn highest(
    t: &Regions,
    rows: &Rows<'_>,
    k: usize,
    memory: &Memory,
) -> Result<Vec<NodeArray<u32>>, HierarchyError> {
    let r = t.parent.len();
    let mut ranked = array(memory, REGIONS, r, |_| 0_u32)?;
    let mut node = array(memory, REGIONS, r * k, |_| 0_u32)?;
    let rank = |v: u32| (Reverse(score(rows, v)), v);
    // Puts `v` in its place among the nodes `kept`, of which `len` are used; false when
    // there is none for it.
    let put = |kept: &mut [u32], len: &mut u32, v: u32| {
        let used = *len as usize;
        if used == k && rank(kept[k - 1]) < rank(v) {
            return false;
        }
        let at = kept[..used].partition_point(|&w| rank(w) < rank(v));
        *len = (*len + 1).min(u32::try_from(k).unwrap_or(u32::MAX));
        kept[at..*len as usize].rotate_right(1);
        kept[at] = v;
        true
    };
    for (v, &leaf) in (0..).zip(t.membership.iter()) {
        if score(rows, v).is_some() {
            let x = leaf as usize;
            put(&mut node.whole_mut()[x * k..][..k], &mut ranked[x], v);
        }
    }
    for x in (1..r).rev() {
        let p = t.parent[x] as usize;
        let (above, own) = node.whole_mut().split_at_mut(x * k);
        let own = &own[..ranked[x] as usize];
        let kept = &mut above[p * k..][..k];
        let mut len = ranked[p];
        // They come from the highest down: once one has no place, no other has.
        let _ = own.iter().all(|&v| put(kept, &mut len, v));
        ranked[p] = len;
    }
    Ok(vec![ranked, node])
}

impl Summary {
    /// The summary stored under `key` ([`key`]); `None` when there is none for this graph,
    /// or it is stale.
    ///
    /// # Errors
    ///
    /// [`HierarchyError::Invalid`] for parts missing or of the wrong length; the errors of
    /// the file and the budget.
    pub fn find<S: ByteSource>(
        file: &Container<S>,
        key: &ResultKey,
        memory: &Memory,
    ) -> Result<Option<Self>, HierarchyError> {
        file.find_result(key)?
            .map(|root| Self::of(file, &root, memory))
            .transpose()
    }

    fn of<S: ByteSource>(
        file: &Container<S>,
        root: &StoredResult<'_, S>,
        memory: &Memory,
    ) -> Result<Self, HierarchyError> {
        let by = by(root.provenance())?;
        let broken = |what: &str| HierarchyError::Invalid(format!("summary: {what}"));
        if root.len() != 2 {
            return Err(broken("a root that cannot be"));
        }
        let mut head = [0_u64; 2];
        root.read(0, &mut head)?;
        let k = u32::try_from(head[1]).map_err(|_| broken("too many values a region"))?;
        let mut parts = Vec::new();
        for (i, name) in by.parts().iter().enumerate() {
            let values: NodeArray<u32> = column(file, root, memory, name)?;
            let each = if i == 0 { 1 } else { u64::from(k) };
            if head[0].checked_mul(each) != Some(widen(values.len())) {
                return Err(broken(&format!("the part {name} is of another length")));
            }
            parts.push((*name, values));
        }
        Ok(Self {
            k,
            parts,
            inputs: Vec::new(),
        })
    }
}

/// What the summary of `record` keeps.
fn by(record: &Provenance) -> Result<By, HierarchyError> {
    match record.parameters.get("by").map(String::as_str) {
        Some("category") => Ok(By::Category),
        Some("score") => Ok(By::Score),
        _ => Err(HierarchyError::Invalid(
            "summary: neither by category nor by score in its record".into(),
        )),
    }
}

/// Stores `summary`, computed from the file that `writer` updates, as the result of `key`
/// ([`key`]) with the record `about`, which gets what it was computed from as its inputs; a
/// summary stored under `key` is replaced. Nothing is stored until the writer commits.
///
/// # Errors
///
/// The errors of the writer, which refuses a summary of a map tree or of a column that the
/// file no longer holds.
pub fn store<K: ByteSink>(
    writer: &mut Writer<K>,
    key: &ResultKey,
    about: &Provenance,
    summary: &Summary,
) -> Result<(), HierarchyError> {
    let head = [widen(summary.parts[0].1.len()), summary.k.into()];
    store_parts(writer, key, about, &summary.inputs, &head, &summary.parts)
}

/// Checks a stored summary against its column and the map tree of the file: it is computed
/// again. Returns whether the file has that tree.
pub(crate) fn check<S: ByteSource>(
    file: &Container<S>,
    root: &StoredResult<'_, S>,
    record: &Provenance,
    memory: &Memory,
) -> Result<bool, HierarchyError> {
    let missing = || HierarchyError::Invalid("summary: no column or no k in its record".into());
    let given = |name: &str| record.parameters.get(name).map(String::as_str);
    let (Some(scope), Some(name), Some(k)) = (
        given("scope"),
        given("column"),
        given("k").and_then(|k| k.parse().ok()),
    ) else {
        return Err(missing());
    };
    let kept = Kept {
        by: by(record)?,
        scope,
        column: name,
        k,
    };
    let stored = Summary::of(file, root, memory)?;
    if stored.k != k {
        return Err(HierarchyError::Invalid(
            "summary: a root that holds another k than its record".into(),
        ));
    }
    let tree = given("tree").map(|name| StoredMap::named(file, name));
    let Some(tree) = tree.transpose()?.flatten() else {
        return Ok(false);
    };
    let made = summarize(file, &tree, &kept, memory)?;
    if same(&stored.parts, &made.parts) {
        Ok(true)
    } else {
        Err(HierarchyError::Invalid(
            "summary: values that are not those of its column and its map tree".into(),
        ))
    }
}
