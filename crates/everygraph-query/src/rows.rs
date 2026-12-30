// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The rows of `neighbors` and of `edges_between`: one for each pair, with the columns that
//! the graph has (`docs/api-sketch.md` § 3.4). All of them, or the first ones by a column.

use everygraph_core::{Memory, NodeArray, SegVec, usize_of, widen};
use everygraph_kernels::edge_map::{Error, one_segment_mut};
use everygraph_kernels::operation::{Bytes, Column, First, Holder, Output, Shown, Truncated};
use everygraph_kernels::result::Validity;

use crate::graph::{Has, Value};

pub(crate) const ROWS: &str = "query rows";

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
    ranking: Option<Ranking>,
    memory: Memory,
}

/// What keeps the first rows alone.
#[derive(Clone, Copy, Debug)]
struct Ranking {
    by: Key,
    lowest: bool,
    /// The rows to keep.
    keep: usize,
    /// The rows given so far.
    found: u64,
    /// A row whose key is not above this one is not among the first: as many are, and came
    /// before it.
    floor: Option<f64>,
}

/// The column that rows are ranked by.
#[derive(Clone, Copy, Debug)]
enum Key {
    Edges,
    Weight,
    First,
    Last,
}

impl Ranking {
    /// The rows held before the first are told from the rest: twice what is kept, so that each
    /// row is looked at a few times at the most.
    fn room(keep: usize) -> usize {
        keep.saturating_mul(2).max(1024)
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
    /// No rows, with the columns `has`.
    pub(crate) fn empty(memory: &Memory, has: Has) -> Self {
        Self {
            source: SegVec::new(memory, ROWS),
            target: SegVec::new(memory, ROWS),
            edges: SegVec::new(memory, ROWS),
            weight: has.weight.then(|| SegVec::new(memory, ROWS)),
            first: has.time.then(|| SegVec::new(memory, ROWS)),
            last: has.time.then(|| SegVec::new(memory, ROWS)),
            truncated: None,
            nulls: false,
            ranking: None,
            memory: memory.clone(),
        }
    }

    /// The same, which keeps the `shown` rows alone, in that order.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] for a column that they do not have.
    pub fn showing(self, shown: Shown) -> Result<Self, Error> {
        let by = match shown.by.column() {
            "edges" => Some(Key::Edges),
            "weight" => self.weight.is_some().then_some(Key::Weight),
            "first" => self.first.is_some().then_some(Key::First),
            "last" => self.last.is_some().then_some(Key::Last),
            _ => None,
        };
        Ok(Self {
            ranking: Some(Ranking {
                by: by.ok_or(Error::Invalid("rows by a column that they do not have"))?,
                lowest: matches!(shown.by, First::Lowest(_)),
                keep: shown.rows,
                found: 0,
                floor: None,
            }),
            ..self
        })
    }

    /// What the rows of an answer of at most `rows` rows hold, of which its caller shows the
    /// `shown` ones.
    pub(crate) fn holder(rows: u64, shown: Option<Shown>) -> Holder {
        let bytes = match shown {
            None => {
                // A bit of each column, in words.
                let validity = COLUMNS * 8 * rows.div_ceil(64);
                rows.saturating_mul(ROW_BYTES).saturating_add(validity)
            }
            Some(Shown { rows: keep, .. }) => {
                let held = rows.min(widen(Ranking::room(keep)));
                // The numbers of the rows held, and a second copy of a column of those kept.
                held.saturating_mul(ROW_BYTES + 4)
                    .saturating_add(8 * rows.min(widen(keep)))
            }
        };
        Holder::upper("rows", Bytes::fixed(bytes))
    }

    pub(crate) fn has(&self) -> Has {
        Has {
            weight: self.weight.is_some(),
            time: self.first.is_some(),
        }
    }

    /// Empties the rows, and makes room for the answer of at most `rows`; the memory is kept.
    pub(crate) fn begin(&mut self, rows: u64) -> Result<(), Error> {
        let rows = usize::try_from(rows).unwrap_or(usize::MAX);
        let room = match &mut self.ranking {
            Some(ranking) => {
                (ranking.found, ranking.floor) = (0, None);
                rows.min(Ranking::room(ranking.keep))
            }
            None => rows,
        };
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

    /// The rows that there were, also those that a ranking did not keep.
    pub(crate) fn found(&self) -> u64 {
        self.ranking.map_or(widen(self.len()), |r| r.found)
    }

    pub(crate) fn push(&mut self, source: u32, target: u32, v: Value) -> Result<(), Error> {
        if let Some(ranking) = &mut self.ranking {
            ranking.found += 1;
            let key = ranking.key(&v);
            if ranking.floor.is_some_and(|f| key.total_cmp(&f).is_le()) {
                return Ok(());
            }
            if self.source.len() == Ranking::room(ranking.keep) {
                self.select()?;
            }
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

    /// A row without a value. A ranking leaves it out, as every ranking does.
    pub(crate) fn push_null(&mut self) -> Result<(), Error> {
        if let Some(ranking) = &mut self.ranking {
            ranking.found += 1;
            return Ok(());
        }
        self.nulls = true;
        self.push(0, 0, Value::default())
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

    /// The numbers of the first rows by the ranking, the first one first, a tie in the order
    /// of the rows; and the key of the last of them.
    fn best(&self, ranking: &Ranking) -> Result<(SegVec<u32>, Option<f64>), Error> {
        let key = |row: u32| ranking.key(&self.value(usize_of(row)));
        let mut rows = SegVec::new(&self.memory, ROWS);
        rows.try_reserve(self.len())?;
        for row in 0..u32::try_from(self.len()).unwrap_or(u32::MAX) {
            rows.try_push(row)?;
        }
        let order = |a: &u32, b: &u32| key(*b).total_cmp(&key(*a)).then(a.cmp(b));
        if ranking.keep < rows.len() {
            one_segment_mut(&mut rows)?.select_nth_unstable_by(ranking.keep, order);
            rows.truncate(ranking.keep);
        }
        let first = one_segment_mut(&mut rows)?;
        first.sort_unstable_by(order);
        let last = first.last().map(|&row| key(row));
        Ok((rows, last))
    }

    /// Keeps the first rows alone, in the order that they came, which breaks the later ties.
    fn select(&mut self) -> Result<(), Error> {
        let Some(ranking) = self.ranking else {
            return Ok(());
        };
        let (mut rows, last) = self.best(&ranking)?;
        one_segment_mut(&mut rows)?.sort_unstable();
        let rows = &rows;
        keep(&mut self.source, rows);
        keep(&mut self.target, rows);
        keep(&mut self.edges, rows);
        if let Some(c) = &mut self.weight {
            keep(c, rows);
        }
        for c in [&mut self.first, &mut self.last].into_iter().flatten() {
            keep(c, rows);
        }
        self.ranking = Some(Ranking {
            floor: last,
            ..ranking
        });
        Ok(())
    }

    /// Puts the rows kept in the order of the ranking.
    pub(crate) fn finish(&mut self) -> Result<(), Error> {
        let Some(ranking) = self.ranking else {
            return Ok(());
        };
        let (rows, _) = self.best(&ranking)?;
        let memory = &self.memory;
        order(&mut self.source, &rows, memory)?;
        order(&mut self.target, &rows, memory)?;
        order(&mut self.edges, &rows, memory)?;
        if let Some(c) = &mut self.weight {
            order(c, &rows, memory)?;
        }
        for c in [&mut self.first, &mut self.last].into_iter().flatten() {
            order(c, &rows, memory)?;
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
        let ranked = self.ranking.map(|r| r.found);
        let mut columns = Vec::new();
        let nodes = |c: SegVec<u32>| Column::Node(NodeArray::from(c));
        columns.extend(source.map(|name| (name, nodes(self.source))));
        columns.push((target, nodes(self.target)));
        columns.push(("edges", Column::U64(self.edges.into())));
        columns.extend(self.weight.map(|c| ("weight", Column::F64(c.into()))));
        columns.extend(self.first.map(|c| ("first", Column::I64(c.into()))));
        columns.extend(self.last.map(|c| ("last", Column::I64(c.into()))));
        let mut valid = Vec::new();
        let edges = columns.iter().find(|(name, _)| *name == "edges");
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

/// Keeps the rows of `column` with these numbers alone, which rise.
fn keep<T: Copy>(column: &mut SegVec<T>, rows: &SegVec<u32>) {
    for (to, &from) in rows.iter().enumerate() {
        column[to] = column[usize_of(from)];
    }
    column.truncate(rows.len());
}

/// Puts the rows of `column` with these numbers in their order.
fn order<T: Copy>(
    column: &mut SegVec<T>,
    rows: &SegVec<u32>,
    memory: &Memory,
) -> Result<(), Error> {
    let mut ordered = SegVec::new(memory, ROWS);
    ordered.try_reserve(rows.len())?;
    for &row in rows.iter() {
        ordered.try_push(column[usize_of(row)])?;
    }
    *column = ordered;
    Ok(())
}
