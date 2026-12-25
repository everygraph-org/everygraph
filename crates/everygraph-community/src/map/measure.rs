// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The measures of a stored map tree: the exact amounts of every region and of every pair
//! of siblings (ADR 0037, `docs/spec/eg-communities.md` § 7).
//!
//! They are read from the graph's own lists and columns, in one pass over the
//! out-adjacency, and not from the weights that Leiden read, which are rounded to a fixed
//! point.

use std::fmt;
use std::ops::ControlFlow;

use everygraph_core::{ByteSink, ByteSource, Memory, NodeArray, index, widen};
use everygraph_format::adjacency::{Adjacency, AdjacencyEvents};
use everygraph_format::columns::SectionNames;
use everygraph_format::container::{
    Container, ContainerError, GraphIdentity, Input, Provenance, ResultKey, StoredResult, Writer,
};
use everygraph_kernels::edge_map::{Compressed, EdgeMap, Error, Settings, Source, all};

use super::amount::{AmountType, Cells, Numbers, Value};
use super::read::{Regions, StoredMap, column_input};
use super::store::{MEMBERSHIP, PARENT, SIBLINGS, invalid};
use crate::array::{Whole, array};
use crate::hierarchy::HierarchyError;
use crate::hierarchy::check::{OutLists, out_lists};
use crate::hierarchy::read::column;

/// The operation of the result (`results/measure/<key>`).
pub const OPERATION: &str = "measure";
/// The version of the layout and of the algorithm that fills it, in the key.
pub const VERSION: u32 = 1;

/// The scope of the per-pair columns of the out-adjacency.
const PAIR: &str = "adjacency.out.pair";
/// The per-pair column of the multiplicities when the build added up the repeated pairs.
const EDGES: &str = "edges";

/// What a measure adds up over the pairs of the graph (`docs/spec/egmap.md` § 5.3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Counted {
    /// Each pair counts 1.
    Pairs,
    /// Each pair counts its events, the rows behind it.
    Events,
    /// Each pair counts its sum of the weight column of this name.
    Sum(String),
}

impl Counted {
    fn name(&self) -> &'static str {
        match self {
            Self::Pairs => "pairs",
            Self::Events => "events",
            Self::Sum(_) => "sum",
        }
    }
}

impl fmt::Display for Counted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sum(column) => write!(f, "sum of {column}"),
            _ => f.write_str(self.name()),
        }
    }
}

/// The parts of a measure of an undirected graph, and of a directed one: those of the
/// regions, then those of the pairs of siblings.
const PARTS: [(&[&str], &[&str]); 2] = [
    (&["internal", "external"], &["matrix"]),
    (&["internal", "out", "in"], &["matrix.out", "matrix.in"]),
];

/// The exact amounts of one measure in every region of a map tree and between every pair
/// of siblings.
#[derive(Debug)]
#[non_exhaustive]
pub struct Measure {
    /// The type of the amounts.
    pub amount: AmountType,
    /// Whether the graph is directed: the names of the parts say what each is of.
    pub directed: bool,
    /// Each part by its name: `internal`, then `external`, or `out` and `in`, have an
    /// amount per region; `matrix`, or `matrix.out` and `matrix.in`, one per pair of
    /// siblings `a < b` that a pair of the graph joins, in increasing order, `out` being
    /// from `a` to `b`. An amount is [`AmountType::words`] words, the lowest first.
    pub parts: Vec<(&'static str, NodeArray<u64>)>,
    /// What it was computed from.
    inputs: Vec<Input>,
}

/// The key of the measure of `counted` on the map tree of `tree`.
///
/// # Errors
///
/// None in practice: the names are valid.
pub fn key(
    graph: GraphIdentity,
    tree: &ResultKey,
    counted: &Counted,
) -> Result<ResultKey, ContainerError> {
    let key = ResultKey::new(graph, OPERATION, VERSION, true)?
        .with("tree", &tree.section_name()?)?
        .with("counted", counted.name())?;
    match counted {
        Counted::Sum(column) => key.with("column", column),
        _ => Ok(key),
    }
}

/// The pairs `a < b` of siblings that the sibling graph joins, in increasing order: those
/// of `a` are `to[starts[a]..starts[a + 1]]`.
struct Pairs {
    starts: NodeArray<u64>,
    to: NodeArray<u32>,
}

impl Pairs {
    fn new<S: ByteSource>(
        tree: &StoredMap<'_, S>,
        memory: &Memory,
    ) -> Result<Self, HierarchyError> {
        let s = tree.siblings()?;
        let r = tree.regions() as usize;
        let mut offsets = array(memory, "map siblings", r + 1, |_| 0_u64)?;
        let mut all = array(memory, "map siblings", index(s.index().entries()), |_| {
            0_u32
        })?;
        s.adjacency()?
            .decode_all(offsets.whole_mut(), all.whole_mut())
            .map_err(Error::from)?;
        let after = |a: usize| {
            let list = &all.whole()[index(offsets[a])..index(offsets[a + 1])];
            &list[list.partition_point(|&b| b as usize <= a)..]
        };
        let mut starts = array(memory, "map siblings", r + 1, |_| 0_u64)?;
        for a in 0..r {
            starts[a + 1] = starts[a] + widen(after(a).len());
        }
        let mut to = array(memory, "map siblings", index(starts[r]), |_| 0_u32)?;
        for a in 0..r {
            to.whole_mut()[index(starts[a])..index(starts[a + 1])].copy_from_slice(after(a));
        }
        Ok(Self { starts, to })
    }

    /// The place of the pair `a < b`.
    fn find(&self, a: u32, b: u32) -> Option<usize> {
        let from = index(self.starts[a as usize]);
        let list = &self.to.whole()[from..index(self.starts[a as usize + 1])];
        list.binary_search(&b).ok().map(|i| from + i)
    }
}

/// Where the amount of each entry of the out-adjacency comes from.
enum Amounts<'f> {
    One,
    Events(AdjacencyEvents<'f>),
    Column(Numbers<'f>),
}

impl<'f> Amounts<'f> {
    /// Those of `counted`, and the columns that hold them.
    fn open<S: ByteSource>(
        file: &'f Container<S>,
        lists: &OutLists<'_>,
        counted: &Counted,
    ) -> Result<(Self, Option<String>), HierarchyError> {
        let record = file.provenance("adjacency.out.index")?.unwrap_or_default();
        let duplicates = record.parameters.get("duplicates").map(String::as_str);
        let column = |name: &str, summed| -> Result<_, HierarchyError> {
            let numbers = Numbers::open(file, PAIR, name, summed)?;
            if numbers.len() != lists.index.entries() {
                return Err(invalid("a column of another length than the pairs"));
            }
            let section = SectionNames::new(PAIR, name).column;
            Ok((Self::Column(numbers), Some(section)))
        };
        match counted {
            Counted::Pairs => Ok((Self::One, None)),
            Counted::Events if duplicates == Some("sum") => column(EDGES, false),
            Counted::Events => {
                let Some(e) = file.get("adjacency.out.events") else {
                    return Ok((Self::One, None));
                };
                let bytes = file
                    .source()
                    .slice(e.offset..e.offset + e.len)
                    .ok_or_else(|| invalid("the file is not in memory"))?;
                Ok((
                    Self::Events(AdjacencyEvents::parse(bytes, &lists.index)?),
                    None,
                ))
            }
            // Where repeated pairs are dropped, the column holds the kept row's value, and
            // not a sum.
            Counted::Sum(name) => column(name, duplicates != Some("collapse")),
        }
    }

    /// The type of their sums, the words of a cell that holds one, and the exponent of its
    /// unit.
    fn sums(&self, counted: &Counted) -> (AmountType, usize, i32) {
        match self {
            Self::One => (AmountType::Uint64, 1, 0),
            // The multiplicities of a file add up to its events, a `u64`; an undirected
            // graph's pairs are in it twice.
            Self::Events(_) => (AmountType::Uint64, 1, 0),
            Self::Column(n) if *counted == Counted::Events => (AmountType::Uint64, n.width, 0),
            Self::Column(n) => (n.ty, n.width, n.unit()),
        }
    }

    /// Calls `body` with the place in its list and the amount of each of the `len` entries
    /// from `first` on.
    fn each(
        &self,
        first: u64,
        len: usize,
        mut body: impl FnMut(usize, &Value) -> ControlFlow<Error>,
    ) -> ControlFlow<Error> {
        match self {
            Self::One => {
                let one = Value::count(1);
                (0..len).try_for_each(|i| body(i, &one))
            }
            Self::Events(e) => match e.multiplicities_from(first) {
                Ok(each) => (0..len)
                    .zip(each)
                    .try_for_each(|(i, m)| body(i, &Value::count(m))),
                Err(e) => ControlFlow::Break(Error::Format(e)),
            },
            Self::Column(n) => (0..len).try_for_each(|i| body(i, &n.get(first + widen(i)))),
        }
    }
}

/// The measure of `counted` on the map tree `tree` of the graph of `file`, which is held
/// in memory (a memory map). Every pair of the graph goes to the one leaf that holds both
/// its nodes, or to the two siblings that hold one each; the amounts of the regions with
/// children are those of their children and of the pairs between them. The sums are
/// integers, so they do not depend on the threads or on the settings.
///
/// # Errors
///
/// [`HierarchyError::Invalid`] for a file without its lists in memory or without the
/// column, a column that has no sum (one that is not of numbers, or holds a value that is
/// not finite), a sum past its type, or a tree of another graph; the errors of the lists,
/// the file and the budget.
pub fn measure<S: ByteSource + Sync>(
    file: &Container<S>,
    tree: &StoredMap<'_, S>,
    counted: &Counted,
    memory: &Memory,
    settings: Settings,
) -> Result<Measure, HierarchyError> {
    let lists = out_lists(file)?.ok_or_else(|| invalid("no adjacency.out in memory"))?;
    let source = Compressed::new(Adjacency::new(&lists.index, lists.data)?);
    if source.nodes() != tree.nodes() {
        return Err(invalid("a tree of another graph"));
    }
    let (amounts, read) = Amounts::open(file, &lists, counted)?;
    let (ty, width, unit) = amounts.sums(counted);
    let above = Regions::read(tree, memory)?;
    let pairs = Pairs::new(tree, memory)?;
    let (regions, siblings) = PARTS[usize::from(lists.directed)];
    let cells = |len: usize, names: &[&str]| {
        (0..names.len())
            .map(|_| Cells::new(memory, len, width))
            .collect::<Result<Vec<_>, _>>()
    };
    let of_regions = cells(above.parent.len(), regions)?;
    let of_pairs = cells(pairs.to.len(), siblings)?;
    let (from, to) = (&of_regions[1], &of_regions[of_regions.len() - 1]);
    let (up, down) = (&of_pairs[0], &of_pairs[of_pairs.len() - 1]);
    EdgeMap::with(&source, memory, settings, |plan| {
        plan.scan((), all, |(): &mut (), (), _, row, _| {
            let u = row.node.index();
            let lu = above.membership[u];
            amounts.each(row.first_entry, row.list.len(), |i, x| {
                let v = row.list[i].index();
                // Each pair once: an undirected one is in both lists.
                if !lists.directed && v < u {
                    return ControlFlow::Continue(());
                }
                let lv = above.membership[v];
                if lu == lv {
                    of_regions[0].add(lu as usize, x);
                    return ControlFlow::Continue(());
                }
                let (a, b) = above.siblings(lu, lv);
                let Some(at) = pairs.find(a.min(b), a.max(b)) else {
                    return ControlFlow::Break(Error::Invalid(
                        "a pair of siblings that the map's sibling graph does not hold",
                    ));
                };
                if a < b { up } else { down }.add(at, x);
                from.add(lu as usize, x);
                to.add(lv as usize, x);
                ControlFlow::Continue(())
            })
        })
    })?;
    let Regions { parent, .. } = above;
    let settled = |cells: Vec<Cells>| {
        cells
            .into_iter()
            .map(|c| c.sums(memory))
            .collect::<Result<Vec<_>, _>>()
    };
    let (mut of_regions, of_pairs) = (settled(of_regions)?, settled(of_pairs)?);
    // A pair between two siblings is inside their parent. It left one of them and entered
    // the other: an undirected graph counted both in `external`.
    let ends = if lists.directed { 1 } else { 2 };
    for a in 1..parent.len() {
        let p = parent[a] as usize;
        for at in index(pairs.starts[a])..index(pairs.starts[a + 1]) {
            for m in &of_pairs {
                let (inside, across) = of_regions.split_at_mut(1);
                inside[0].plus(p, m.get(at), false);
                for _ in 0..ends {
                    across.iter_mut().for_each(|s| s.plus(p, m.get(at), true));
                }
            }
        }
    }
    for x in (1..parent.len()).rev() {
        for s in &mut of_regions {
            s.lift(x, parent[x] as usize);
        }
    }
    let mut parts = Vec::new();
    let names = regions.iter().chain(siblings);
    for (name, sums) in names.zip(of_regions.into_iter().chain(of_pairs)) {
        let amounts = sums.amounts(memory, ty, unit)?.ok_or_else(|| {
            HierarchyError::Invalid(format!(
                "the {counted} of a region is past its type, {ty:?}"
            ))
        })?;
        parts.push((*name, amounts));
    }
    let mut inputs = tree.inputs(&[
        PARENT,
        MEMBERSHIP,
        &format!("{SIBLINGS}.index"),
        &format!("{SIBLINGS}.data"),
    ]);
    if let Some(column) = read {
        inputs.extend(column_input(file, &column)?);
    }
    Ok(Measure {
        amount: ty,
        directed: lists.directed,
        parts,
        inputs,
    })
}

impl Measure {
    /// The measure stored under `key` ([`key`]); `None` when there is none for this graph,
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
        let broken = || HierarchyError::Invalid("measure: a root that cannot be".into());
        if root.len() != 5 {
            return Err(broken());
        }
        let mut head = [0_u64; 5];
        root.read(0, &mut head)?;
        let [regions, siblings, directed, code, scale] = head;
        let amount = AmountType::decode([code, scale]).ok_or_else(broken)?;
        if directed > 1 {
            return Err(broken());
        }
        let (of_regions, of_pairs) = PARTS[index(directed)];
        let lengths = of_regions.iter().map(|name| (name, regions));
        let mut parts = Vec::new();
        for (name, len) in lengths.chain(of_pairs.iter().map(|name| (name, siblings))) {
            let amounts: NodeArray<u64> = column(file, root, memory, name)?;
            if len.checked_mul(widen(amount.words())) != Some(widen(amounts.len())) {
                return Err(HierarchyError::Invalid(format!(
                    "measure: the part {name} is of another length"
                )));
            }
            parts.push((*name, amounts));
        }
        Ok(Self {
            amount,
            directed: directed == 1,
            parts,
            inputs: Vec::new(),
        })
    }
}

/// Stores `measure`, computed from the file that `writer` updates, as the result of `key`
/// ([`key`]) with the record `about`, which gets what it was computed from as its inputs; a
/// measure stored under `key` is replaced. Nothing is stored until the writer commits.
///
/// # Errors
///
/// The errors of the writer, which refuses a measure of a map tree or of a column that the
/// file no longer holds.
pub fn store<K: ByteSink>(
    writer: &mut Writer<K>,
    key: &ResultKey,
    about: &Provenance,
    measure: &Measure,
) -> Result<(), HierarchyError> {
    let words = measure.amount.words();
    let len = |at: usize| widen(measure.parts[at].1.len() / words);
    let [code, scale] = measure.amount.code();
    let head = [
        len(0),
        len(measure.parts.len() - 1),
        u64::from(measure.directed),
        code,
        scale,
    ];
    let mut about = about.clone();
    about.inputs.extend(measure.inputs.iter().cloned());
    writer.add_result(key, &about, &head)?;
    for (name, amounts) in &measure.parts {
        if let Err(e) = writer.add_result_part(key, name, amounts.iter().copied()) {
            writer.poison();
            return Err(e.into());
        }
    }
    Ok(())
}

/// Checks a stored measure against the graph and the map tree of the file: it is computed
/// again. Returns whether the file has both in memory.
pub(crate) fn check<S: ByteSource + Sync>(
    file: &Container<S>,
    root: &StoredResult<'_, S>,
    record: &Provenance,
    memory: &Memory,
) -> Result<bool, HierarchyError> {
    let given = |name: &str| record.parameters.get(name).map(String::as_str);
    let counted = match (given("counted"), given("column")) {
        (Some("pairs"), None) => Counted::Pairs,
        (Some("events"), None) => Counted::Events,
        (Some("sum"), Some(column)) => Counted::Sum(column.to_owned()),
        _ => {
            return Err(HierarchyError::Invalid(
                "measure: no measure in its record".into(),
            ));
        }
    };
    let stored = Measure::of(file, root, memory)?;
    let tree = given("tree").map(|name| StoredMap::named(file, name));
    let Some(tree) = tree.transpose()?.flatten() else {
        return Ok(false);
    };
    if out_lists(file)?.is_none() {
        return Ok(false);
    }
    let made = measure(file, &tree, &counted, memory, Settings::default())?;
    let same = (stored.amount, stored.directed) == (made.amount, made.directed)
        && stored
            .parts
            .iter()
            .zip(&made.parts)
            .all(|(a, b)| a.1.whole() == b.1.whole());
    if same {
        Ok(true)
    } else {
        Err(HierarchyError::Invalid(
            "measure: amounts that are not those of the graph and its map tree".into(),
        ))
    }
}
