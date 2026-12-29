// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The graph of a file with the weights that Leiden read for a stored result: the same
//! integers, made again from the lists and the column that the result's record names.

use everygraph_core::{ByteSource, ExactSum, Held, Memory, MemoryKind, par};
use everygraph_format::adjacency::{Adjacency, AdjacencyEvents, AdjacencyIndex};
use everygraph_format::columns::{ColumnType, SectionNames};
use everygraph_format::container::{Container, Input, Provenance};
use everygraph_kernels::edge_map::{Compressed, Error, Settings, Source};

use super::read::{in_memory, parsed_bytes};
use super::{HierarchyError, PairWeight, WEIGHT, directed};
use crate::array::GRAIN;
use crate::map::read::{Rows, column_input};
use crate::weights::{power_of_two, quantize, scale_of};

/// The scope of the per-pair columns of the out-adjacency.
pub(crate) const PAIR: &str = "adjacency.out.pair";
/// The per-pair column of the multiplicities when the build added up the repeated pairs.
pub(crate) const EDGES: &str = "edges";

impl<'a> PairWeight<'a> {
    /// The column of the pairs that it is read from; `None` for the numbers of edges of a
    /// graph that keeps them as events.
    fn column<S: ByteSource>(self, file: &Container<S>) -> Result<Option<&'a str>, HierarchyError> {
        match self {
            Self::Column(name) => Ok(Some(name)),
            Self::Edges => {
                let record = file.provenance("adjacency.out.index")?.unwrap_or_default();
                let summed = record
                    .parameters
                    .get("duplicates")
                    .is_some_and(|d| d == "sum");
                Ok(summed.then_some(EDGES))
            }
        }
    }

    /// The column that it is read from in `file`, as an input of the record of a result
    /// (`docs/spec/eg-container.md` § 6); `None` for one that the graph's identity covers.
    ///
    /// # Errors
    ///
    /// [`HierarchyError::Invalid`] for a column that the file does not have; the file's
    /// errors.
    pub fn input<S: ByteSource>(
        self,
        file: &Container<S>,
    ) -> Result<Option<Input>, HierarchyError> {
        let Some(name) = self.column(file)? else {
            return Ok(None);
        };
        let input = column_input(file, &SectionNames::new(PAIR, name).column)?;
        let missing = || HierarchyError::Invalid(format!("no column {name} in {PAIR}"));
        input.map(Some).ok_or_else(missing)
    }
}

/// One adjacency of a file, in memory.
pub(crate) struct Lists<'f> {
    pub(crate) index: AdjacencyIndex,
    pub(crate) data: &'f [u8],
}

impl<'f> Lists<'f> {
    /// The adjacency `name` of `file`, its index held in `memory`; `None` when the file has
    /// none in memory.
    pub(crate) fn of<S: ByteSource>(
        file: &'f Container<S>,
        name: &str,
        memory: &Memory,
    ) -> Result<Option<Self>, HierarchyError> {
        let index = file.get(&format!("{name}.index"));
        let data = in_memory(file, &format!("{name}.data"))?;
        let (Some(index), Some(data)) = (index, data) else {
            return Ok(None);
        };
        let index = AdjacencyIndex::open(file.source(), index, memory)?;
        Ok(Some(Self { index, data }))
    }

    pub(crate) fn source(&self) -> Result<Compressed<'_>, HierarchyError> {
        Ok(Compressed::new(Adjacency::new(&self.index, self.data)?))
    }

    /// The events of the entries, held in `memory`; `None` when each has one.
    pub(crate) fn events<S: ByteSource>(
        &self,
        file: &'f Container<S>,
        name: &str,
        memory: &Memory,
    ) -> Result<Option<Held<AdjacencyEvents<'f>>>, HierarchyError> {
        let name = format!("{name}.events");
        let (Some(entry), Some(bytes)) = (file.get(&name), in_memory(file, &name)?) else {
            return Ok(None);
        };
        let room = memory
            .reserve("parsed events", MemoryKind::Anonymous, parsed_bytes(entry))
            .map_err(Error::from)?;
        let events = AdjacencyEvents::parse(bytes, &self.index)?;
        events.check()?;
        Ok(Some(Held::new(events, room)))
    }
}

/// Whether the graph of `file` is directed; `None` when the file has no `adjacency.out`.
pub(crate) fn is_directed<S: ByteSource>(
    file: &Container<S>,
) -> Result<Option<bool>, HierarchyError> {
    let record = file.provenance("adjacency.out.index")?;
    Ok(record.and_then(|r| r.parameters.get("directed").map(|d| d != "false")))
}

/// What the entries of an adjacency weigh.
enum Values<'f> {
    One,
    Events(Held<AdjacencyEvents<'f>>),
    Column(Rows<'f>),
}

impl Values<'_> {
    fn at(&self, entry: u64) -> f64 {
        #[expect(
            clippy::cast_precision_loss,
            reason = "exact below 2^53, else rounded once"
        )]
        let count = |x: u64| x as f64;
        match self {
            Self::One => 1.0,
            Self::Events(events) => {
                let range = events.event_range(entry).expect("the events were checked");
                count(range.end - range.start)
            }
            Self::Column(rows) if rows.layout.ty() == ColumnType::UInt64 => {
                count(u64::from_le_bytes(rows.integer(entry, false).0))
            }
            Self::Column(rows) => rows.float(entry),
        }
    }
}

/// The lists of one direction and their weights.
struct Side<'f> {
    lists: Lists<'f>,
    values: Values<'f>,
}

impl<'f> Side<'f> {
    fn of<S: ByteSource>(
        file: &'f Container<S>,
        name: &str,
        weight: Option<PairWeight<'_>>,
        memory: &Memory,
    ) -> Result<Option<Self>, HierarchyError> {
        let Some(lists) = Lists::of(file, name, memory)? else {
            return Ok(None);
        };
        let column = weight.map(|w| w.column(file)).transpose()?.flatten();
        let values = match (weight, column) {
            (None, _) => Values::One,
            (Some(_), None) => match lists.events(file, name, memory)? {
                Some(events) => Values::Events(events),
                None => Values::One,
            },
            (Some(_), Some(column)) => {
                let rows = Rows::open(file, &format!("{name}.pair"), column)?;
                let ty = rows.layout.ty();
                if ![ColumnType::UInt64, ColumnType::Float32, ColumnType::Float64].contains(&ty) {
                    return Err(invalid(&format!("no pair weighs the {ty:?} of {column}")));
                }
                if rows.layout.rows() != lists.index.entries() {
                    return Err(invalid("a column of another length than the pairs"));
                }
                Values::Column(rows)
            }
        };
        Ok(Some(Self { lists, values }))
    }
}

/// The undirected graph that Leiden read for a stored result: the graph of the file or its
/// projection, with integer weights in the units of the adjacency matrix `A`.
pub(crate) struct Graph<'f> {
    out: Side<'f>,
    /// Of a directed graph.
    inn: Option<Side<'f>>,
    /// Whether the two arcs of a pair were rounded apart, for a run that read directions.
    apart: bool,
    /// The scale of the weights; `None` when each pair weighs 1.
    pub(crate) weight_scale: Option<i32>,
}

impl<'f> Graph<'f> {
    /// The graph of `file` for the result of `record`; `None` when the file does not have all
    /// its lists in memory. The indexes are held in `memory`.
    pub(crate) fn of<S: ByteSource>(
        file: &'f Container<S>,
        record: &Provenance,
        memory: &Memory,
    ) -> Result<Option<Self>, HierarchyError> {
        let weight = record.parameters.get(WEIGHT);
        let weight = weight
            .map(|w| PairWeight::parse(w).ok_or_else(|| invalid(&format!("a weight {w}"))))
            .transpose()?;
        let Some(is_directed) = is_directed(file)? else {
            return Ok(None);
        };
        let Some(out) = Side::of(file, "adjacency.out", weight, memory)? else {
            return Ok(None);
        };
        let inn = if is_directed {
            let Some(inn) = Side::of(file, "adjacency.in", weight, memory)? else {
                return Ok(None);
            };
            if inn.lists.index.nodes() != out.lists.index.nodes() {
                return Err(invalid("in-lists of another graph than the out-lists"));
            }
            Some(inn)
        } else {
            None
        };
        let apart = weight.is_some() && directed(&record.parameters);
        if apart && !is_directed {
            return Err(invalid("directions of a graph that has none"));
        }
        let mut graph = Self {
            out,
            inn,
            apart,
            weight_scale: None,
        };
        if weight.is_some() {
            graph.weight_scale = Some(scale_of(graph.total(memory)?)?);
        }
        Ok(Some(graph))
    }

    pub(crate) fn nodes(&self) -> u32 {
        self.out.lists.index.nodes()
    }

    /// The total of the weights that the scale was chosen from.
    fn total(&self, memory: &Memory) -> Result<f64, HierarchyError> {
        let parts = self.scan(
            memory,
            || (ExactSum::new(), true),
            |(sum, good), (): &mut (), pair, arcs| {
                let read = if self.apart {
                    arcs
                } else {
                    [together(pair, arcs), 0.0]
                };
                for w in read {
                    if w >= 0.0 && w.is_finite() {
                        sum.add(w);
                    } else {
                        *good = false;
                    }
                }
            },
            |_, ()| {},
        )?;
        let mut total = ExactSum::new();
        for (sum, good) in &parts {
            if !good {
                return Err(invalid("a weight that is negative or not finite"));
            }
            total.merge(sum);
        }
        Ok(total.value())
    }

    /// For each node `u`, on several threads: calls `entry` with a state of its own for each
    /// `v` in its list, with `A[u][v]` and, where the run read directions, what the arc
    /// `(u, v)` weighs more than `(v, u)`; then `end` with `u` and the state.
    pub(crate) fn each<R: Default>(
        &self,
        memory: &Memory,
        entry: impl Fn(&mut R, (u32, u32), u64, i64) + Sync,
        end: impl Fn(u32, R) + Sync,
    ) -> Result<(), HierarchyError> {
        let unit = self.weight_scale.map_or(1.0, power_of_two);
        self.scan(
            memory,
            || (),
            |(), row, pair, arcs| {
                if self.apart {
                    let [out, inn] = arcs.map(|w| quantize(w, unit));
                    entry(row, pair, out + inn, out.cast_signed() - inn.cast_signed());
                } else {
                    let a = match self.weight_scale {
                        Some(_) => quantize(together(pair, arcs), unit),
                        None => 1,
                    };
                    entry(row, pair, if pair.0 == pair.1 { 2 * a } else { a }, 0);
                }
            },
            end,
        )
        .map(drop)
    }

    /// Calls `entry` for each `v` in the list of each node `u`, with the weights of the arcs
    /// `(u, v)` and `(v, u)`, a loop's in both, and 0 for one that the graph does not have;
    /// of an undirected graph, with that of the pair and 0. It gets the state of the task and
    /// that of the node, which `end` takes. Returns the states of the tasks.
    fn scan<T: Send, R: Default>(
        &self,
        memory: &Memory,
        start: impl Fn() -> T + Sync,
        entry: impl Fn(&mut T, &mut R, (u32, u32), [f64; 2]) + Sync,
        end: impl Fn(u32, R) + Sync,
    ) -> Result<Vec<T>, HierarchyError> {
        let out = self.out.lists.source()?;
        let inn = self.inn.as_ref().map(|s| s.lists.source()).transpose()?;
        let batch = Settings::default().batch_entries;
        let tasks = par::map_ranges(self.nodes() as usize, GRAIN, |nodes| {
            let mut state = start();
            let mut reader = out.reader(memory, batch, LISTS)?;
            let mut other = inn
                .as_ref()
                .map(|s| Ok::<_, Error>((s, s.reader(memory, batch, 1)?)))
                .transpose()?;
            let mut failed = None;
            let nodes = to_u32(nodes.start)..to_u32(nodes.end);
            for from in nodes.clone().step_by(LISTS) {
                let some = from..nodes.end.min(from.saturating_add(to_u32(LISTS)));
                let each = |u: u32, first: u64, list: &[u32]| {
                    let mut row = R::default();
                    let (first_in, list_in) = match &mut other {
                        Some((source, reader)) => match source.list(reader, u) {
                            Ok(found) => found,
                            Err(e) => return failed = Some(e),
                        },
                        None => (0, &[][..]),
                    };
                    let mut arcs = (first..).zip(list).peekable();
                    let mut back = (first_in..).zip(list_in).peekable();
                    while let Some(v) = least(arcs.peek(), back.peek()) {
                        let mut of = [0.0; 2];
                        if let Some((e, _)) = arcs.next_if(|&(_, &t)| t == v) {
                            of[0] = self.out.values.at(e);
                        }
                        if let Some((e, _)) = back.next_if(|&(_, &t)| t == v) {
                            of[1] = self.inn.as_ref().map_or(0.0, |s| s.values.at(e));
                        }
                        entry(&mut state, &mut row, (u, v), of);
                    }
                    end(u, row);
                };
                out.scan(&mut reader, some, |_| true, each)?;
                if let Some(e) = failed.take() {
                    return Err(e);
                }
            }
            Ok(state)
        });
        Ok(tasks.into_iter().collect::<Result<_, Error>>()?)
    }
}

/// Lists a call of a reader.
const LISTS: usize = 64;

/// What the pair weighs, as one: the weights of its arcs together, that of a loop once.
fn together((u, v): (u32, u32), [out, inn]: [f64; 2]) -> f64 {
    if u == v { out } else { out + inn }
}

/// The smaller of the next nodes of two lists.
fn least(a: Option<&(u64, &u32)>, b: Option<&(u64, &u32)>) -> Option<u32> {
    a.into_iter().chain(b).map(|&(_, &v)| v).min()
}

fn to_u32(x: usize) -> u32 {
    u32::try_from(x).expect("no more than the nodes")
}

fn invalid(what: &str) -> HierarchyError {
    HierarchyError::Invalid(format!("the graph's weights: {what}"))
}
