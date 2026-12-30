// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The rows of `neighbors` and of `edges_between`: one for each pair, with the columns that
//! the graph has (`docs/api-sketch.md` § 3.4). All of them, or the first ones by a column.

use everygraph_core::{Memory, NodeArray, SegVec, widen};
use everygraph_kernels::edge_map::{Error, one_segment_mut};
use everygraph_kernels::operation::{self, Bytes, Column, First, Holder, Output, Shown, Truncated};
use everygraph_kernels::result::Validity;

use crate::graph::{Has, Value};

pub(crate) const ROWS: &str = "query rows";

/// The column of the number of edges.
pub(crate) const EDGES: &str = "edges";

/// The columns of a row at the most, two nodes, the edges, the weight and two times, and their
/// bytes.
const COLUMNS: u64 = 6;
const ROW_BYTES: u64 = 2 * 4 + 4 * 8;

/// Rows of pairs: the result of `neighbors`, whose columns are `node` (`source`) and
/// `neighbor` (`target`), and of `edges_between`.
#[derive(Debug)]
pub struct EdgeRows {
    /// The node asked about, or the pair's source.
    pub source: SegVec<u32>,
    /// The neighbour, or the pair's target.
    pub target: SegVec<u32>,
    /// The pair's edges, one at the least: 0 says that the row has no value, for a node that the
    /// graph does not have.
    pub edges: SegVec<u64>,
    /// The sum of the pair's weights, when the graph has a weight.
    pub weight: Option<SegVec<f64>>,
    /// The pair's first time, when the graph has a time.
    pub first: Option<SegVec<i64>>,
    /// The pair's last time.
    pub last: Option<SegVec<i64>>,
    /// Whether, and how, the result was cut short.
    pub truncated: Option<Truncated>,
    /// Whether a row has no value.
    nulls: bool,
    ranking: Ranking,
    memory: Memory,
}

/// Which rows an answer keeps, by the order that its operation declares or that its caller asks
/// for. An answer that has no more keeps them all, and ranks none.
#[derive(Clone, Copy, Debug)]
struct Ranking {
    by: Key,
    lowest: bool,
    /// Whether each row has one edge.
    alike: bool,
    limit: usize,
    shown: Option<usize>,
    /// The first row of the ones that compete: those of this part, or all of them.
    from: usize,
    /// The rows given of this part.
    part: u64,
    /// The rows given of the parts before it, and those of them that the limit leaves.
    before: Count,
    /// A row whose key is not above this one is not kept: enough are, and came before it.
    floor: Option<f64>,
}

/// The rows that there are, and those that the limit leaves.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Count {
    pub(crate) all: u64,
    pub(crate) left: u64,
}

/// The most rows of an answer: of all its parts, those that the limit leaves, and of the largest
/// part.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Most {
    pub(crate) all: u64,
    pub(crate) left: u64,
    pub(crate) part: u64,
}

/// The column that rows are ranked by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Key {
    Edges,
    Weight,
    First,
    Last,
}

/// How many rows are kept, and how many are held to find them: what a plan counts and a run holds.
#[derive(Clone, Copy, Debug)]
struct Kept {
    /// The first of each part, by the ranking.
    limit: usize,
    /// The first of all, where the caller shows no others and no part gives more of them than its
    /// limit: the rows of all the parts then compete at once.
    alone: Option<usize>,
    /// Whether they are the first that come, for no row ranks above another.
    ties: bool,
}

impl Kept {
    fn new(limit: usize, shown: Option<usize>, ties: bool) -> Self {
        Self {
            limit,
            alone: shown.filter(|&shown| shown <= limit),
            ties,
        }
    }

    /// The rows that are kept of those that compete.
    fn keep(self) -> usize {
        self.alone.unwrap_or(self.limit)
    }

    /// The rows that compete, before the first are told from the rest: twice what is kept, so
    /// that each row is looked at a few times at the most.
    fn room(self) -> usize {
        match self.ties {
            true => self.keep(),
            false => self.keep().saturating_mul(2).max(1024),
        }
    }

    /// The most rows that compete, of an answer of at most these: none where they are all kept, or
    /// are the first that come.
    fn competing(self, most: Most) -> u64 {
        let of = if self.alone.is_some() {
            most.all
        } else {
            most.part
        };
        if self.ties || of <= widen(self.keep()) {
            0
        } else {
            of.min(widen(self.room()))
        }
    }

    /// The most rows that such an answer holds at once.
    fn held(self, most: Most) -> u64 {
        match self.alone {
            Some(_) => most.all.min(widen(self.room())),
            // The parts before the last one are cut to their limit.
            None => {
                let beyond = self.competing(most).saturating_sub(widen(self.limit));
                most.left.saturating_add(beyond)
            }
        }
    }
}

impl Ranking {
    fn kept(&self) -> Kept {
        let ties = self.alike && self.by == Key::Edges;
        Kept::new(self.limit, self.shown, ties)
    }

    /// What `value` ranks by, the highest first (`Table::top`).
    #[expect(
        clippy::cast_precision_loss,
        reason = "an order; integers above 2^53 round, as in every ranking"
    )]
    fn key(&self, value: &Value) -> f64 {
        let key = match self.by {
            Key::Edges => value.edges as f64,
            Key::Weight => value.weight,
            Key::First => value.first as f64,
            Key::Last => value.last as f64,
        };
        if self.lowest { -key } else { key }
    }
}

impl EdgeRows {
    /// No rows, with the columns `has`, of which the highest weight comes first, and without one
    /// the most edges.
    pub(crate) fn empty(memory: &Memory, has: Has) -> Self {
        let by = if has.weight { Key::Weight } else { Key::Edges };
        Self {
            source: SegVec::new(memory, ROWS),
            target: SegVec::new(memory, ROWS),
            edges: SegVec::new(memory, ROWS),
            weight: has.weight.then(|| SegVec::new(memory, ROWS)),
            first: has.time.then(|| SegVec::new(memory, ROWS)),
            last: has.time.then(|| SegVec::new(memory, ROWS)),
            truncated: None,
            nulls: false,
            ranking: Ranking {
                by,
                lowest: false,
                alike: false,
                limit: usize::MAX,
                shown: None,
                from: 0,
                part: 0,
                before: Count::default(),
                floor: None,
            },
            memory: memory.clone(),
        }
    }

    /// The same, in the order of `shown`, and with the rows alone that its caller shows.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] for a column that they do not have.
    pub fn showing(self, shown: Shown) -> Result<Self, Error> {
        let by = match shown.by.column() {
            EDGES => Some(Key::Edges),
            "weight" => self.weight.is_some().then_some(Key::Weight),
            "first" => self.first.is_some().then_some(Key::First),
            "last" => self.last.is_some().then_some(Key::Last),
            _ => None,
        };
        Ok(Self {
            ranking: Ranking {
                by: by.ok_or(Error::Invalid("rows by a column that they do not have"))?,
                lowest: matches!(shown.by, First::Lowest(_)),
                shown: shown.rows,
                ..self.ranking
            },
            ..self
        })
    }

    /// What the rows of an answer of at most `most` hold, `limit` of each part, of which the caller
    /// shows the `shown` ones; `alike` as [`begin`](Self::begin) has it.
    pub(crate) fn holders(
        most: Most,
        (limit, alike): (u64, bool),
        shown: Option<Shown>,
    ) -> impl Iterator<Item = Holder> {
        let limit = usize::try_from(limit).unwrap_or(usize::MAX);
        let ties = alike && shown.is_some_and(|shown| shown.by.column() == EDGES);
        let kept = Kept::new(limit, shown.and_then(|shown| shown.rows), ties);
        let (held, competing) = (kept.held(most), kept.competing(most));
        // A bit of each column, in words; those that are shown alone have none without a value.
        let validity = match kept.alone {
            None => COLUMNS * 8 * held.div_ceil(64),
            Some(_) => 0,
        };
        let rows = held.saturating_mul(ROW_BYTES).saturating_add(validity);
        let order = (competing > 0)
            .then(|| Holder::upper("order of the rows", Bytes::fixed(8 * competing)));
        std::iter::once(Holder::upper(operation::ROWS, Bytes::fixed(rows))).chain(order)
    }

    pub(crate) fn has(&self) -> Has {
        Has {
            weight: self.weight.is_some(),
            time: self.first.is_some(),
        }
    }

    /// Empties the rows, and makes room for an answer of at most `most`, `limit` of each part;
    /// `alike` where each row has one edge. The memory is kept.
    pub(crate) fn begin(&mut self, most: Most, limit: usize, alike: bool) -> Result<(), Error> {
        self.ranking = Ranking {
            alike,
            limit,
            from: 0,
            part: 0,
            before: Count::default(),
            floor: None,
            ..self.ranking
        };
        let room = self.ranking.kept().held(most);
        let room = usize::try_from(room).unwrap_or(usize::MAX);
        empty(&mut self.source, room)?;
        empty(&mut self.target, room)?;
        empty(&mut self.edges, room)?;
        if let Some(c) = &mut self.weight {
            empty(c, room)?;
        }
        for c in [&mut self.first, &mut self.last].into_iter().flatten() {
            empty(c, room)?;
        }
        self.nulls = false;
        self.truncated = None;
        Ok(())
    }

    /// Rows.
    #[must_use]
    pub fn len(&self) -> usize {
        self.source.len()
    }

    /// Whether there are no rows.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.source.is_empty()
    }

    /// The entries of the lists of this part that are still looked at for its rows: all, or where
    /// none ranks above another as many as are kept, which are the first.
    pub(crate) fn wanted(&self) -> usize {
        let kept = self.ranking.kept();
        match kept.ties {
            true => kept.keep() - (self.len() - self.ranking.from),
            false => usize::MAX,
        }
    }

    /// This part has `rows` more, which were not looked at.
    pub(crate) fn pass(&mut self, rows: u64) {
        self.ranking.part += rows;
    }

    pub(crate) fn push(&mut self, source: u32, target: u32, v: Value) -> Result<(), Error> {
        self.ranking.part += 1;
        let Ranking { from, floor, .. } = self.ranking;
        if floor.is_some_and(|f| self.ranking.key(&v).total_cmp(&f).is_le()) {
            return Ok(());
        }
        let kept = self.ranking.kept();
        if self.len() - from == kept.room() {
            if kept.ties {
                return Ok(());
            }
            self.select()?;
        }
        self.source.try_push(source)?;
        self.target.try_push(target)?;
        self.edges.try_push(v.edges)?;
        if let Some(w) = &mut self.weight {
            w.try_push(v.weight)?;
        }
        if let (Some(f), Some(l)) = (&mut self.first, &mut self.last) {
            f.try_push(v.first)?;
            l.try_push(v.last)?;
        }
        Ok(())
    }

    /// A row without a value, a part of its own; the first ones by a ranking have none.
    pub(crate) fn push_null(&mut self) -> Result<(), Error> {
        if self.ranking.kept().alone.is_some() {
            self.ranking.part += 1;
        } else {
            self.nulls = true;
            self.push(0, 0, Value::default())?;
        }
        self.end_part().map(drop)
    }

    /// The part ends, whose limit is its own; returns whether it had more rows than that.
    pub(crate) fn end_part(&mut self) -> Result<bool, Error> {
        let alone = self.ranking.kept().alone.is_some();
        if !alone {
            self.select()?;
        }
        let (all, limit) = (self.ranking.part, widen(self.ranking.limit));
        let before = &mut self.ranking.before;
        before.all += all;
        before.left += all.min(limit);
        self.ranking.part = 0;
        if !alone {
            (self.ranking.from, self.ranking.floor) = (self.len(), None);
        }
        Ok(all > limit)
    }

    /// The rows are complete: how many there are, and how many the limit leaves.
    pub(crate) fn finish(&mut self) -> Result<Count, Error> {
        self.select()?;
        Ok(self.ranking.before)
    }

    /// The value of row `i`.
    fn value(&self, i: usize) -> Value {
        Value {
            edges: self.edges[i],
            weight: self.weight.as_ref().map_or(0.0, |c| c[i]),
            first: self.first.as_ref().map_or(0, |c| c[i]),
            last: self.last.as_ref().map_or(0, |c| c[i]),
        }
    }

    /// Keeps the first of the rows that compete, in the order that they came: where they are no
    /// more than those, all.
    fn select(&mut self) -> Result<(), Error> {
        let (from, keep) = (self.ranking.from, self.ranking.kept().keep());
        if self.len() - from <= keep {
            return Ok(());
        }
        let key = |row: usize| self.ranking.key(&self.value(row));
        // A tie is for the row that came first.
        let order = |a: &usize, b: &usize| key(*b).total_cmp(&key(*a)).then(a.cmp(b));
        let mut rows = SegVec::new(&self.memory, ROWS);
        rows.try_reserve(self.len() - from)?;
        for row in from..self.len() {
            rows.try_push(row)?;
        }
        let first = one_segment_mut(&mut rows)?;
        // As a caller that shows none asks for one row, there is a last one to keep.
        let (_, &mut last, _) = first.select_nth_unstable_by(keep.saturating_sub(1), order);
        let floor = Some(key(last));
        first[..keep].sort_unstable();
        rows.truncate(keep);
        self.ranking.floor = floor;
        let rows = (from, &rows);
        keep_rows(&mut self.source, rows);
        keep_rows(&mut self.target, rows);
        keep_rows(&mut self.edges, rows);
        if let Some(c) = &mut self.weight {
            keep_rows(c, rows);
        }
        for c in [&mut self.first, &mut self.last].into_iter().flatten() {
            keep_rows(c, rows);
        }
        Ok(())
    }

    /// The rows as a result, whose nodes are the columns `source`, when it has that one, and
    /// `target`.
    pub(crate) fn output(
        self,
        source: Option<&'static str>,
        target: &'static str,
    ) -> Result<Output, Error> {
        let ranked = self.ranking.kept().alone.map(|_| self.ranking.before.left);
        let mut columns = Vec::new();
        let nodes = |c: SegVec<u32>| Column::Node(NodeArray::from(c));
        columns.extend(source.map(|name| (name, nodes(self.source))));
        columns.push((target, nodes(self.target)));
        columns.push((EDGES, Column::U64(self.edges.into())));
        columns.extend(self.weight.map(|c| ("weight", Column::F64(c.into()))));
        columns.extend(self.first.map(|c| ("first", Column::I64(c.into()))));
        columns.extend(self.last.map(|c| ("last", Column::I64(c.into()))));
        let mut valid = Vec::new();
        let edges = columns.iter().find(|(name, _)| *name == EDGES);
        if let (true, Some((_, Column::U64(edges)))) = (self.nulls, edges) {
            for (name, _) in &columns {
                let nulls = (0..edges.len()).filter(|&row| edges[row] == 0);
                valid.push((*name, Validity::without(&self.memory, edges.len(), nulls)?));
            }
        }
        Ok(Output {
            truncated: self.truncated,
            ranked,
            ..Output::columns(columns).with_valid(valid)
        })
    }
}

/// Empties `column`, and makes room for `rows` rows in it.
fn empty<T: Copy>(column: &mut SegVec<T>, rows: usize) -> Result<(), Error> {
    column.clear();
    Ok(column.try_reserve(rows)?)
}

/// Keeps the rows of `column` before `from`, and of the others those with these numbers, which
/// rise.
fn keep_rows<T: Copy>(column: &mut SegVec<T>, (from, rows): (usize, &SegVec<usize>)) {
    for (to, &row) in (from..).zip(rows.iter()) {
        column[to] = column[row];
    }
    column.truncate(from + rows.len());
}
