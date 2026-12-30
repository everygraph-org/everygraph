// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The plan of a build: what the map counts, the bytes of the stages, the scratch space and the
//! passes over the graph, counted from what is stored before anything is held.

use everygraph_community::hierarchy::HierarchyError;
use everygraph_community::map::measure::Counted;
use everygraph_core::{
    ByteSource, InsufficientBudget, Memory, MemoryError, index, usize_of, widen,
};
use everygraph_format::adjacency::{AdjacencyStats, MAX_SECTION_BYTES};
use everygraph_format::container::ContainerError;
use everygraph_kernels::edge_map::{Compressed, Settings, blocks};

use super::amounts::{Amounts, Known, repeats};
use super::frame::Shape;
use super::layers;
use super::links::{BATCH, VALUES, chunk, columns, record_bytes, rows_bytes};
use super::names::Names;
use super::outer::Outer;
use super::regions::{SIBLING_BATCH, StoredMeasure};
use super::runs::{LEAST_BUFFER, PIECE, Records};
use super::{
    Asked, BuildError, LeftOut, NOT_STORED, Request, Stored, given, invalid, labels, measures,
    metadata, tiles,
};
use crate::egmap::TABLE_ENTRIES;
use crate::egmap::write::{Spooled, array_bytes, directory_bytes};
use crate::egmap::{
    Element, Ends, KnownLayer, Level, MAX_DECODED_BYTES, Measure, RegionKind, Wide, check_types,
};

/// Bytes a region that every stage holds: its parent, its first child, its nodes, the first of
/// them, its place among the leaves and the regions that it stands for (4 each), its kind (2) and
/// its depth (1).
const REGION: u64 = 27;
const _: () = assert!(size_of::<RegionKind>() == 2);
/// More bytes a region in the stage of the map order: the next free position of each leaf.
const REGION_ORDER: u64 = 4;
/// In that of the links: the end of its outer row.
const REGION_LINKS: u64 = 8;
/// In that of the measures: the end of its part of the matrix (8) and its partner (4). Then, in
/// the room of these and of the sibling graph, the table of the tree.
const REGION_MEASURES: u64 = 12;
const REGION_TABLE: u64 = 20;
/// In that of the labels: its disc (12), the radius of its nodes (4), its zooms (3), its main
/// members (12), its colour (1), its place in the order and that of its main node (8), the widths
/// of what it says (8), its label (5), when that may be on its outline and when the name of its main
/// node goes below (2), and the next region in its cell of the table of the boxes and of that of
/// the main nodes (8).
const REGION_LABELS: u64 = 63;
/// In that of the tiles: its disc, the radius, the zooms, the main members, its colour, its
/// label and that of its main node.
const REGION_TILES: u64 = 38;

/// Bytes a node, in eighths, that every stage holds: the leaf of every 64th.
const NODE: u64 = 1;
/// More eighths of a byte a node in the stage of the map order: the order and its inverse (8).
const NODE_ORDER: u64 = 64;
/// In that of the links: these, its degree (4) and whether it has a loop (1/8).
const NODE_LINKS: u64 = 64 + 32 + 1;
/// In that of the measures: the order and the degree.
const NODE_MEASURES: u64 = 32 + 32 + 1;
/// In that of the labels: these, its centre (8), the width of its name (2), its place in the
/// order (4), its label (1), and the next node in its cell of the table of the boxes (4). Before
/// them, its place in the disc of its leaf (8) has the room of the last four.
const NODE_LABELS: u64 = NODE_MEASURES + 64 + 16 + 32 + 8 + 32;
/// In that of the tiles: the order, the degree, its centre and its label.
const NODE_TILES: u64 = NODE_MEASURES + 64 + 8;

/// What a thread holds beside the arrays: a compressor, and the values or the tile that it makes.
pub(super) const THREAD: u64 = 1 << 20;
/// What waits beside the arrays to be written: a batch of values, in vectors that double, and
/// again in the type of its array.
pub(super) const WAITING: u64 = widen(3 * BATCH);
/// What a byte of the text of the layers in the metadata takes while that is made, written as text
/// and read again to be checked, beside the room of a thread and of what waits, which nothing else
/// has then. The most is of kinds of one letter: each has 4 bytes of the text, and a string in each
/// of the forms.
const DESCRIBED: u64 = 8;
/// The most arrays of a layer (§ 5.6), of which a map has a table of so many.
const ARRAYS_OF_LAYER: usize = 9;
const LAYERS: usize = usize_of(TABLE_ENTRIES) / ARRAYS_OF_LAYER;
/// The window that the lists of the graph and the sibling graph are read in: what a drive reads
/// at once at its full speed on a few threads.
pub(super) const WINDOW: usize = 256 << 10;
/// The least that a range of rows gets is this share of the links: a smaller one would save
/// little beside the arrays of the nodes, and read back more runs.
const LEAST_SHARE: u64 = 16;
/// The arrays that a stage holds at once, at most, and those of a thread, each of which a page
/// backend rounds.
const ARRAYS: u64 = 48;
const THREAD_ARRAYS: u64 = 4;
/// The bytes of a cell of the table that sorts by buckets: a count and a slice; and of a block:
/// its further slices (`par::scatter`).
const CELL: u64 = widen(size_of::<usize>() + size_of::<&mut [u32]>());
const BLOCK: u64 = widen(4 * size_of::<&mut [u32]>());

/// A stage of a build and the bytes it holds at most.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stage {
    /// What it makes.
    pub name: &'static str,
    /// The bytes that grow with the regions, the nodes, the sibling graph and the tiles.
    pub state: u64,
    /// The bytes of the threads and of what waits to be written.
    pub workers: u64,
    /// The bytes for what the budget cuts into parts: the links of a range of rows, the tiles of
    /// a zoom with what they hold; or all names, where they do not go through the scratch space. 0
    /// for a stage without them.
    pub part: u64,
}

impl Stage {
    /// The bytes that it holds at most.
    #[must_use]
    pub fn bytes(&self) -> u64 {
        self.state
            .saturating_add(self.workers)
            .saturating_add(self.part)
    }
}

/// The memory, the scratch space and the passes of a build. [`build`](super::build) stays
/// within it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// The stages, in order.
    pub stages: [Stage; 8],
    /// The bytes of the search of the nodes in the map file, at most; 0 for a map without it.
    pub search: u64,
    /// The bytes of scratch space, 0 when the names and the links fit the memory.
    pub scratch: u64,
    /// The ranges of rows that the links are read back in from the scratch space, at most; 1 when
    /// they fit the memory.
    pub ranges: u32,
    /// The passes over the graph's lists: one, and one before it for a directed graph. A measure
    /// whose sums are past its type takes as many again, without it.
    pub passes: u32,
    /// The tiles of the map, at most.
    pub tiles: u64,
    /// What the map counts, the main measure first.
    pub(super) known: Vec<Known>,
    pub(super) layers: Vec<layers::Known>,
    /// The bytes that the metadata takes for the layers while it is made.
    pub(super) described: u64,
    pub(super) left_out: Vec<LeftOut>,
    /// The names of the nodes, for their search.
    pub(super) names: Option<Names>,
    /// Whether the metadata has the types of the nodes.
    pub(super) types: bool,
    /// The pairs of the graph, and its stored edges.
    pub(super) edges: [u64; 2],
    pub(super) shape: Shape,
    pub(super) workers: usize,
}

/// The places of the stages of the names, the links and the tiles.
pub(super) const NAMES: usize = 0;
pub(super) const LINKS: usize = 3;
pub(super) const TILES: usize = 6;

impl Plan {
    /// The plan of the map of `request` within the bytes that `memory` has left, on `workers`
    /// threads. The least that a refusal names depends on nothing else.
    ///
    /// # Errors
    ///
    /// A budget error whose `needed` is the least that the build runs in, before anything is
    /// held; the errors of the graph file; [`BuildError::Stopped`].
    pub fn new<S: ByteSource + Sync>(
        request: &Request<'_, S>,
        memory: &Memory,
        workers: usize,
    ) -> Result<Self, BuildError> {
        let (known, mut left_out, edges) = known(request)?;
        let stored = Stored::open(request)?;
        let mut shape = Shape::of(&stored.tree, &stored.layout)?;
        let pairs = StoredMeasure::open(request, &Counted::Pairs)?;
        shape.bound(|f| pairs.outside(f))?;
        let (layers, types, left, described) =
            described(request, &stored, (&known, edges[1]), &shape)?;
        left_out.extend(left);
        let regions = u64::from(stored.tree.regions()) + 1;
        let (given, found) = given::bytes(request, regions)?;
        let sizes = Sizes {
            nodes: stored.tree.nodes().into(),
            regions,
            named: given + layers.iter().map(layers::Known::held).sum::<u64>(),
            workers: widen(workers),
            values: request.lists.entries().saturating_mul(2),
            rounding: memory
                .pages()
                .rounding()
                .most(ARRAYS + THREAD_ARRAYS * widen(workers)),
        };
        let (siblings, reader) =
            (stored.tree).sibling_bytes(shape.widest(), WINDOW, SIBLING_BATCH)?;
        let links = sizes.links(request, &known, &shape, stored.directed)?;
        let [least_tiles, most_tiles] = tiles::room(regions + sizes.nodes);
        let of_layers = layers.iter();
        let of_layers = of_layers.map(|layer| layer.bytes(request, (sizes.nodes, regions)));
        let of_layers = of_layers.collect::<Result<Vec<_>, _>>()?;
        let names = searched(request, &sizes)?;
        let of_names = names.map_or([0; 3], |names| {
            names.bytes(sizes.workers, memory.pages().rounding())
        });
        let of_names = RunsOfNames::of(of_names, found);
        let mut stages = [
            of_names.stage(&sizes, of_names.least()),
            sizes.stage("order", REGION_ORDER, NODE_ORDER, 0, 0),
            sizes.stage(
                "layers",
                0,
                NODE_ORDER,
                of_layers.into_iter().max().unwrap_or(0),
                0,
            ),
            links.stage,
            sizes.measures(&shape, siblings, reader),
            sizes.labels(&shape),
            sizes.tiles(&shape),
            sizes.stage(
                "metadata",
                0,
                0,
                directory_bytes(shape.tiles) + described,
                0,
            ),
        ];
        let of_stages = stages.iter().map(Stage::bytes).max();
        let least = (of_stages.unwrap_or(0))
            .max(stages[TILES].bytes().saturating_add(least_tiles))
            .max(links.least());
        let available = memory.available();
        if available < least {
            let refused = InsufficientBudget::new("map", least, available);
            return Err(MemoryError::from(refused).into());
        }
        stages[TILES].part = (available - stages[TILES].bytes()).min(most_tiles);
        stages[NAMES] = of_names.within(&sizes, available);
        let spilled = names.filter(|names| stages[NAMES].part < names.runs);
        let ranges = links.within(&mut stages[LINKS], available);
        let of_links = if ranges > 1 { links.scratch } else { 0 };
        Ok(Self {
            stages,
            scratch: spilled.map_or(0, |names| names.runs).max(of_links),
            ranges,
            passes: 1 + u32::from(stored.directed),
            tiles: shape.tiles,
            known,
            layers,
            described,
            left_out,
            search: names.map_or(0, |names| names.file_bytes()),
            names,
            types,
            edges,
            shape,
            workers,
        })
    }

    /// The bytes that the build holds at most.
    #[must_use]
    pub fn peak(&self) -> u64 {
        self.stages.iter().map(Stage::bytes).max().unwrap_or(0)
    }
}

/// The names of the nodes for their search, counted; `None` for a map without it.
fn searched<S: ByteSource>(
    request: &Request<'_, S>,
    sizes: &Sizes,
) -> Result<Option<Names>, BuildError> {
    if !request.search || sizes.nodes == 0 {
        return Ok(None);
    }
    let nodes = index(sizes.nodes);
    Names::count(request.names, request.stop, nodes, sizes.workers).map(Some)
}

/// The stage of the names, by where its runs are.
struct RunsOfNames {
    /// The bytes of the runs in memory, and those beside them, and with them in the scratch space.
    runs: u64,
    held: u64,
    spilled: u64,
    /// What the names that a column gives to the regions take, which are found before.
    given: u64,
}

impl RunsOfNames {
    fn of([runs, held, spilled]: [u64; 3], given: u64) -> Self {
        Self {
            runs,
            held,
            spilled,
            given,
        }
    }

    fn stage(&self, sizes: &Sizes, state: u64) -> Stage {
        sizes.stage("names", 0, 0, state.max(self.given), 0)
    }

    fn least(&self) -> u64 {
        self.spilled.min(self.held + self.runs)
    }

    /// The stage within `available` bytes: the runs are its part where they fit.
    fn within(&self, sizes: &Sizes, available: u64) -> Stage {
        let mut stage = self.stage(sizes, self.held);
        if stage.bytes() + self.runs <= available {
            stage.part = self.runs;
            return stage;
        }
        self.stage(sizes, self.spilled)
    }
}

/// The bytes of the table of a sort of `items` items by `buckets` buckets, in blocks of `block`.
fn table(items: u64, block: usize, buckets: usize) -> u64 {
    items.div_ceil(widen(block)) * (widen(buckets) * CELL + BLOCK)
}

/// What the bytes of the stages follow from.
struct Sizes {
    nodes: u64,
    /// The regions, and one: some arrays have an end.
    regions: u64,
    /// The bytes of what the build knows of the layers, and of the names that a column gives to
    /// the regions.
    named: u64,
    workers: u64,
    /// The entries of the graph's lists, each pair from both its ends.
    values: u64,
    /// What a page backend adds to the arrays of a stage.
    rounding: u64,
}

/// The stage of the links.
struct Links {
    stage: Stage,
    /// Its bytes with all links in memory, and with a scratch space but for the links of a range.
    held: u64,
    spilled: u64,
    /// The bytes of all links in their rows, and the least for those of a range.
    all: u64,
    least: u64,
    /// The bytes of the scratch space.
    scratch: u64,
}

impl Links {
    fn least(&self) -> u64 {
        self.held.min(self.spilled + self.least)
    }

    /// Gives `stage`, which is theirs, its part of `available` bytes, and says how many ranges of
    /// rows that makes at most.
    fn within(&self, stage: &mut Stage, available: u64) -> u32 {
        if self.held <= available {
            stage.part = self.held - stage.bytes();
            return 1;
        }
        stage.workers += self.spilled - stage.bytes();
        stage.part = (available - stage.bytes()).min(self.all);
        // Two ranges that follow one another are more than one part.
        u32::try_from(2 * self.all / stage.part.max(1) + 1).unwrap_or(u32::MAX)
    }
}

impl Sizes {
    /// The stage `name`, with `region` bytes a region and `node` eighths of a byte a node beside
    /// what every stage has, `state` more bytes and `workers` more of the threads.
    fn stage(&self, name: &'static str, region: u64, node: u64, state: u64, workers: u64) -> Stage {
        // An array of blocks of 64 nodes, and one that ends with a part of one.
        let nodes = (self.nodes * (NODE + node)).div_ceil(8) + 16;
        let longest = self.values + 3 * (self.nodes + self.regions);
        let array = array_bytes(longest, 4, chunk(Element::U32));
        Stage {
            name,
            state: (REGION + region) * self.regions + self.named + nodes + state + self.rounding,
            workers: self.workers * THREAD + WAITING + array + workers,
            part: 0,
        }
    }

    /// The stage of the measures: `siblings` are the bytes of a table of the matrix, and `reader`
    /// those that read it.
    fn measures(&self, shape: &Shape, siblings: u64, reader: u64) -> Stage {
        let table = siblings + widen(size_of::<[Wide; 2]>()) * u64::from(shape.widest());
        self.stage(
            "measures",
            REGION_MEASURES,
            NODE_MEASURES,
            table.max((REGION_TABLE - REGION_MEASURES) * self.regions),
            reader + 2 * widen(8 * VALUES),
        )
    }

    /// The stage of the labels. The table is gone before the first of the others comes.
    fn labels(&self, shape: &Shape) -> Stage {
        let classes = labels::CLASSES * shape.levels.len();
        let table = table(self.nodes, labels::BLOCK, classes);
        let room = labels::room(index(self.nodes), index(self.regions));
        self.stage("labels", REGION_LABELS, NODE_LABELS, table.max(room), 0)
    }

    /// The stage of the tiles.
    fn tiles(&self, shape: &Shape) -> Stage {
        let things = self.nodes.max(self.regions);
        self.stage(
            "tiles",
            REGION_TILES,
            NODE_TILES,
            table(things, tiles::BLOCK, tiles::BUCKETS) + directory_bytes(shape.tiles),
            tiles::WINDOW + self.workers * widen(MAX_DECODED_BYTES),
        )
    }

    /// The stage of the links of the graph of `request`.
    fn links<S: ByteSource>(
        &self,
        request: &Request<'_, S>,
        known: &[Known],
        shape: &Shape,
        directed: bool,
    ) -> Result<Links, BuildError> {
        let lists = request.lists;
        let amounts = Amounts::open(request.file, lists, known)?;
        let ways = 1 + usize::from(directed);
        let longest = lists.degrees(0..lists.nodes()).max().unwrap_or(0);
        let entries = lists.entries().saturating_mul(widen(ways));
        let (record, spilled) = record_bytes(&amounts, directed);
        let all = rows_bytes(self.nodes, entries, record);
        let row = u64::from(longest) + longest_in(request, directed)?;
        let row = rows_bytes(1, row.min(entries), record);

        // The arrays of the links: one after another, or all at once.
        let arrays = columns(&amounts, directed).into_iter();
        let arrays: Vec<_> = arrays
            .map(|(_, c)| (c.element().width(), chunk(c.element())))
            .collect();
        let bytes = arrays
            .iter()
            .map(|&(width, chunk)| array_bytes(entries, width, chunk));
        let (one, together) = (bytes.clone().max().unwrap_or(0), bytes.sum::<u64>());
        // The outer rows.
        let outer = Outer::record(&amounts, ways);
        let levels = shape.levels.iter().map(|l| Records::bytes(outer, l.outer));
        let sum = |a: [u64; 2], b: [u64; 2]| [0, 1].map(|i| a[i].saturating_add(b[i]));
        let [gathered, held] = levels.fold([0; 2], sum);
        let (rows, room) = Outer::bytes(&amounts, ways, shape);

        let reader = Compressed::reader_bytes(
            lists.nodes(),
            lists.entries(),
            lists.data_bytes(),
            longest,
            WINDOW,
            Settings::default().batch_entries,
        );
        let stage = self.stage(
            "links",
            REGION_LINKS,
            NODE_LINKS,
            // Where the blocks of a pass start, and the end.
            amounts.events_bytes(request.file) + rows + 4 * (u64::from(blocks(lists.nodes())) + 1),
            self.workers * (reader + widen(8 * room)),
        );
        let fixed = stage.bytes();
        let least = row.max(all.div_ceil(LEAST_SHARE));
        // The buffers of the runs, of which there are at most two times the share, and one.
        let buffers = self.workers * (2 * LEAST_SHARE + 1) * widen(LEAST_BUFFER);
        let spools = arrays[1..].iter();
        let spools = spools.map(|&(width, chunk)| Spooled::scratch(entries, width, chunk));
        let outers = shape.levels.iter().map(|l| l.outer).sum::<u64>();
        Ok(Links {
            stage,
            held: fixed.saturating_add(all).saturating_add(held + one),
            spilled: fixed + gathered + together + widen(PIECE),
            all,
            least: least.max(buffers).min(all),
            scratch: entries * widen(spilled) + spools.sum::<u64>() + outers * widen(outer),
        })
    }
}

/// How many lists name the node that the most name, as the statistics of the lists say; without
/// them the nodes, and 0 for an undirected graph.
fn longest_in<S: ByteSource>(request: &Request<'_, S>, directed: bool) -> Result<u64, BuildError> {
    let (file, lists) = (request.file, request.lists);
    let entry = |name| file.get(&format!("adjacency.out.{name}"));
    let known = match entry("stats") {
        _ if !directed => return Ok(0),
        Some(stats) if stats.len <= widen(MAX_SECTION_BYTES) => {
            let mut bytes = [0; MAX_SECTION_BYTES];
            let bytes = &mut bytes[..index(stats.len)];
            let read = file.section(&stats.name)?.read_at(0, bytes);
            read.map_err(ContainerError::from)?;
            let hash = |name| entry(name).map_or([0; 32], |e| e.hash);
            let binding = AdjacencyStats::binding(&hash("index"), &hash("data"));
            AdjacencyStats::parse(bytes, lists, &binding).map_err(HierarchyError::from)?
        }
        _ => None,
    };
    let known = known.map(|stats| stats.in_lists().max_degree);
    Ok(known.unwrap_or(lists.nodes()).into())
}

type Counts = (Vec<Known>, Vec<LeftOut>, [u64; 2]);

/// What the map of `request` counts and what it leaves out, and the pairs and the stored edges
/// of its graph.
fn known<S: ByteSource>(request: &Request<'_, S>) -> Result<Counts, BuildError> {
    let needed = |of| StoredMeasure::open(request, &of)?.total();
    let pairs = needed(Counted::Pairs)?;
    let edges = if repeats(request.file)? {
        needed(Counted::Events)?
    } else {
        pairs
    };
    let (mut counted, mut left_out) = (Vec::new(), Vec::new());
    let events = (edges > pairs).then_some(Counted::Events);
    let asked = request.counted.iter();
    for of in asked.chain(&[Counted::Pairs]).chain(&events) {
        if counted.contains(of) {
            continue;
        }
        if StoredMeasure::find(request, of)?.is_some() {
            counted.push(of.clone());
        } else {
            left_out.push(LeftOut {
                what: Asked::Measure(of.clone()),
                why: NOT_STORED,
            });
        }
    }
    let known = counted.iter();
    let known = known.map(|of| Known::of(request.file, request.lists, of));
    Ok((known.collect::<Result<_, _>>()?, left_out, [pairs, edges]))
}

type Described = (Vec<layers::Known>, bool, Vec<LeftOut>, u64);

/// The layers that the metadata of the map of `request` describes, whether it has the types of
/// the nodes, what it leaves out, and the bytes that it takes for them while it is made. Its text
/// has 1 MiB (§ 2.2): what could make it longer is left out, whatever the numbers that only the
/// build knows.
fn described<S: ByteSource>(
    request: &Request<'_, S>,
    stored: &Stored<'_, S>,
    (known, edges): (&[Known], u64),
    shape: &Shape,
) -> Result<Described, BuildError> {
    let amounts = Amounts::open(request.file, request.lists, known)?;
    let longest = Longest::of((request, stored), edges, &amounts, shape);
    let bare = longest.len(Vec::new(), false)?;
    if bare > MAX_DECODED_BYTES {
        return Err(invalid(
            "the name, the description and the columns of the map are longer than 1 MiB",
        ));
    }
    let (mut len, mut left_out) = (bare, Vec::new());
    let mut types = !request.types.is_empty();
    if types {
        let right = check_types(request.types, stored.tree.nodes().into());
        right.map_err(|what| invalid(format!("the types of the nodes are not {what}")))?;
        let with = longest.len(Vec::new(), true)?;
        types = with <= MAX_DECODED_BYTES;
        if types {
            len = with;
        } else {
            let (what, why) = (Asked::Types, "a map has room for 1 MiB about itself");
            left_out.push(LeftOut { what, why });
        }
    }
    let mut layers = Vec::new();
    for place in 0..request.layers.len() {
        let why = match layers::Known::of(request, place)? {
            Err(why) => why,
            Ok(layer) => {
                // Its name is at most as long as that of the last, and a comma is before it.
                let own = longest.len(Vec::from([layer.describe(request)?]), false)? - bare;
                let own = own + layers::name(LAYERS).len();
                if layers.len() < LAYERS && len + own <= MAX_DECODED_BYTES {
                    len += own;
                    layers.push(layer);
                    continue;
                }
                layers::NO_ROOM
            }
        };
        let what = Asked::Layer(place);
        left_out.push(LeftOut { what, why });
    }
    layers.shrink_to_fit();
    Ok((layers, types, left_out, DESCRIBED * widen(len - bare)))
}

/// The metadata of a map with the longest text of each number that only the build knows.
struct Longest<'a, S> {
    of: (&'a Request<'a, S>, &'a Stored<'a, S>),
    edges: u64,
    levels: Vec<Level>,
    measures: Vec<Measure>,
}

impl<'a, S: ByteSource> Longest<'a, S> {
    fn of(
        of: (&'a Request<'a, S>, &'a Stored<'a, S>),
        edges: u64,
        amounts: &Amounts<'_>,
        shape: &Shape,
    ) -> Self {
        // The longest texts of a number, and of an amount: that of −2^255, and of a float.
        let longest = f64::MIN_POSITIVE;
        let level = Level {
            modularity: Some(-longest),
            baseline: None,
            weak: None,
        };
        let ends = amounts.kinds.iter().map(|kind| {
            let mut ends = Ends::default();
            ends.take(if kind.float() {
                Wide::of_float(-longest)
            } else {
                Wide::signed(&[&[0; 31][..], &[0x80]].concat())
            });
            (Some(ends), Some(ends))
        });
        Self {
            of,
            edges,
            levels: shape.levels.iter().skip(1).map(|_| level).collect(),
            measures: measures(&amounts.kinds, ends),
        }
    }

    /// The bytes of the text with `layers`, and with the types of the nodes if there are any.
    fn len(&self, layers: Vec<KnownLayer>, types: bool) -> Result<usize, BuildError> {
        let levels = (self.levels.clone(), u64::MAX);
        let measures = self.measures.clone();
        let made = metadata(self.of, self.edges, levels, measures, layers, types)?;
        Ok(made.to_text().len())
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroUsize;
    use std::sync::Arc;

    use everygraph_core::{Budget, par};

    use super::super::frame::id;
    use super::*;

    /// The table of a sort by buckets takes what the plan says, or a little less for each block.
    #[test]
    fn a_table_takes_what_the_plan_says() {
        for (items, block, buckets) in [(1_usize, 7, 1), (100, 7, 3), (70, 7, 65), (1000, 1, 9)] {
            let ledger = Arc::new(Budget::unlimited());
            let blocks = items.div_ceil(block);
            let mut out: Vec<u32> = (0..id(items)).collect();
            par::scatter(
                &Memory::from(ledger.clone()),
                "table",
                blocks,
                NonZeroUsize::new(buckets).unwrap(),
                |b, sink| {
                    for i in b * block..items.min((b + 1) * block) {
                        sink.push(i % buckets, id(i));
                    }
                    Ok::<_, BuildError>(())
                },
                [&mut out[..]],
            )
            .unwrap();
            let (peak, planned) = (ledger.peak(), table(widen(items), block, buckets));
            let spare = planned.checked_sub(peak).unwrap();
            assert!(spare <= 16 * widen(blocks), "{peak} of {planned}");
        }
    }
}
