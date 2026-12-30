// SPDX-License-Identifier: Apache-2.0 OR MIT

//! How a table is opened: the footer of each file, the columns that the first one of a part
//! settles, and the walk over the headers of the pages, which cuts the blocks.

use std::num::NonZeroUsize;

use everygraph_core::{ByteSource, Memory, MemoryKind, Reservation, par, widen};

use super::column::held_alike;
use super::meta::{self, Field, Footer, Takes};
use super::pages::{Named, Start, Walk};
use super::select::{self, Asked, Picked, Table};
use super::{
    AGAIN, Block, File, Files, ParquetError, ParquetOptions, ParquetTable, Part, Room, Slot,
    TUNING, Tuning, Value, invalid, unsupported,
};
use crate::table::EdgeTable as _;
use crate::text::{
    Comments, Compression, Delimiter, FirstLine, IdType, Layout, NodeTypes, NodesLayout, TypesFrom,
    time_of, types_by_role, types_of_ends, weight_of,
};

const ONE: NonZeroUsize = NonZeroUsize::MIN;

/// The files that are open at once, or a thread each where these are fewer.
const AT_ONCE: usize = 256;

/// The threads that a refusal counts, for the page headers that they read at once, and what one
/// takes with its buffer: few machines have more, and few headers.
const WALKERS: usize = 256;
const HEADER: usize = 256;

/// A file that is opened, or that was not yet.
type OpenedFile = Option<Result<Opened, ParquetError>>;

impl<F: Files> ParquetTable<F> {
    /// Reads the footers of `files`, in their order those of nodes
    /// ([`ParquetOptions::node_files`]) and then those of edges, settles their
    /// [`Layout`] and walks the pages of the columns read, within `memory`, which also
    /// holds what the table keeps.
    ///
    /// # Errors
    ///
    /// [`ParquetError::Read`] if a file cannot be read; [`ParquetError::InvalidInput`] if one
    /// is not valid Parquet or declares sizes its bytes do not justify;
    /// [`ParquetError::Unsupported`] for what this reader does not read;
    /// [`ParquetError::UnknownColumn`] or [`ParquetError::BeyondColumns`] for a column
    /// asked for that does not exist; [`ParquetError::NameTwice`] for one asked for by a name that
    /// two have; [`ParquetError::SameColumn`] for one asked for as both
    /// ends, and [`ParquetError::NoColumnLeft`] if other roles leave fewer than two;
    /// [`ParquetError::Budget`] if what it keeps does not fit. Where there are several files,
    /// each but the last is the cause of an [`ParquetError::InFile`].
    pub fn open(files: F, options: &ParquetOptions, memory: &Memory) -> Result<Self, ParquetError> {
        Self::open_tuned(files, options, TUNING, memory)
    }

    pub(crate) fn open_tuned(
        files: F,
        options: &ParquetOptions,
        tuning: Tuning,
        memory: &Memory,
    ) -> Result<Self, ParquetError> {
        let (count, of_nodes) = (files.count(), options.node_files);
        if of_nodes >= count {
            return Err(invalid("there is no file of edges"));
        }
        let open = |files: &F, file: usize, asked: &Asked| {
            Opened::of(files, file, asked, options, (tuning, memory))
                .map_err(|e| e.in_file(files, file))
        };
        let mut held = Reservation::empty(memory, "Parquet table", MemoryKind::Anonymous);
        held.try_grow(files.holds())?;
        // The first file of each part settles the columns that the others have.
        let first = Asked::of(options);
        let edges = open(&files, of_nodes, &first)?;
        let nodes = (of_nodes > 0)
            .then(|| open(&files, 0, &first))
            .transpose()?;
        let mut layout = layout(&edges, options)?;
        layout.nodes = nodes.as_ref().map(|nodes| NodesLayout {
            columns: nodes.names.clone(),
            id: nodes.picked.source,
            rows: 0,
        });
        let settled = asked_again(options, &layout);
        // The most that opening the files one after the other holds. The first file of edges is
        // opened before those of nodes, and waits for them.
        let waiting = nodes.as_ref().map_or(0, |_| edges.held.bytes());
        let of_nodes_first = nodes.as_ref().map_or(0, |nodes| waiting + nodes.most);
        let mut most = held.bytes() + of_nodes_first.max(edges.most);
        let parts = [nodes.as_ref(), Some(&edges)].map(|part| part.map(|part| part.part.clone()));
        let mut firsts = [(of_nodes, Some(edges)), (0, nodes)];
        let [nodes, edges] = parts;
        let mut table = Self {
            layout,
            rows: 0,
            kept: Vec::new(),
            edges: edges.expect("a file of edges was opened"),
            nodes,
            blocks: Vec::new(),
            node_blocks: 0,
            starts: Vec::new(),
            batches: 0,
            most_rows: 0,
            named: Default::default(),
            held,
            opening: 0,
            on_invalid: options.on_invalid,
            max_problems: options.max_problems,
            step: tuning.step,
            files,
        };
        if let Some(nodes) = &table.nodes {
            let edges = &table.edges;
            let types = [
                &nodes.slots[nodes.plan.source],
                &edges.slots[edges.plan.source],
            ];
            if nodes.plan.roles != edges.plan.roles || !types[0].leaf.is_of_type(types[1].leaf) {
                let typed = |slot: &Slot| (slot.name.clone(), select::describe(slot.leaf));
                return Err(ParquetError::TwoTypes(types.map(typed)).in_file(&table.files, 0));
            }
        }
        let mut opening = Reservation::empty(memory, "Parquet table", MemoryKind::Anonymous);
        opening.try_grow(widen(count.min(AT_ONCE) * size_of::<OpenedFile>()))?;
        let mut opened: Vec<OpenedFile> = Vec::with_capacity(count.min(AT_ONCE));
        for start in (0..count).step_by(AT_ONCE) {
            opened.resize_with(AT_ONCE.min(count - start), || None);
            for (file, first) in &mut firsts {
                if let Some(slot) = file.checked_sub(start).and_then(|at| opened.get_mut(at))
                    && first.is_some()
                {
                    *slot = first.take().map(Ok);
                }
            }
            par::for_each_chunk_mut(&mut opened, ONE, |at, slot| {
                if slot[0].is_none() {
                    slot[0] = Some(open(&table.files, start + at, &settled));
                }
            });
            // In their order, so that the error is that of the first file that has one.
            for at in 0..opened.len() {
                let file = start + at;
                let one = match opened[at].take() {
                    // It may fit alone, and so each of the next ones, beside the one that waits.
                    Some(Err(ParquetError::Budget(_))) | None => {
                        for (next, slot) in opened[at..].iter_mut().enumerate() {
                            slot.take_if(|_| file + next != of_nodes);
                        }
                        open(&table.files, file, &settled)
                    }
                    Some(one) => one,
                }?;
                // The first of each part was opened before, and is counted.
                let alone = if file == 0 || file == of_nodes {
                    0
                } else {
                    table.held.bytes() + one.most
                };
                let added = table.add(file, one, of_nodes);
                let added = added.map_err(|e| e.in_file(&table.files, file))?;
                let waiting = if file < of_nodes { waiting } else { 0 };
                most = most.max(waiting + alone.max(added));
            }
        }
        table.opening = (most + opening.bytes()).saturating_sub(table.kept_bytes());
        // On a 32-bit target, a block may need more than an allocation can hold.
        if isize::try_from(table.block_sizes().memory).is_err() {
            return Err(unsupported("a page larger than this machine can address"));
        }
        Ok(table)
    }

    /// Adds file `file`, the one after the last, among the first `of_nodes` or after them, and
    /// gives the most that the table and it held at once.
    fn add(&mut self, file: usize, opened: Opened, of_nodes: usize) -> Result<u64, ParquetError> {
        let nodes = file < of_nodes;
        let part = match &mut self.nodes {
            Some(part) if nodes => part,
            _ => &mut self.edges,
        };
        let other_type = |column: &str, of, first| ParquetError::OtherType {
            column: column.to_owned(),
            of,
            first,
        };
        if part.plan != opened.part.plan {
            let layout = &self.layout;
            let columns =
                [layout.weight, layout.time].map(|at| at.map(|at| layout.column_name(at)));
            let types = [&opened.part, part].map(select::described);
            let [of, first] = types;
            for ((column, of), first) in columns.into_iter().zip(of).zip(first) {
                if let (Some(column), Some(of), Some(first)) = (column, of, first)
                    && of != first
                {
                    return Err(other_type(&column, of, first));
                }
            }
        }
        for (slot, other) in part.slots.iter_mut().zip(&opened.part.slots) {
            if !held_alike(slot.leaf, other.leaf) {
                let types = [other.leaf, slot.leaf].map(select::describe);
                let [of, first] = types;
                return Err(other_type(&slot.name, of, first));
            }
            slot.room = slot.room.both(other.room);
        }
        if part.plan != opened.part.plan {
            // One column has two roles, by its name and by its position.
            return Err(unsupported(
                "another order of the columns than in the first file",
            ));
        }
        let first_row = self.all_rows();
        let rows = match &mut self.layout.nodes {
            Some(layout) if nodes => &mut layout.rows,
            _ => &mut self.rows,
        };
        *rows += opened.rows;
        // Positions are twice a row, and one more for its target.
        if self.all_rows() >= 1 << 63 {
            return Err(invalid("the files have more rows than a table can"));
        }
        // What the table keeps, while it grows and its lists are held twice.
        let (blocks, starts) = (opened.blocks.len(), opened.starts.len());
        let grown = [
            room_of(&self.kept, 1),
            room_of(&self.blocks, blocks),
            room_of(&self.starts, starts),
        ];
        let grown = self.kept_bytes() + grown.iter().sum::<u64>();
        self.held.try_resize(grown)?;
        grow(&mut self.kept, 1);
        grow(&mut self.blocks, blocks);
        grow(&mut self.starts, starts);
        self.held.try_resize(self.kept_bytes())?;
        self.kept.push(File {
            first_row,
            ..opened.file
        });
        self.blocks.extend(opened.blocks.iter().map(|block| Block {
            file,
            first_row: first_row + block.first_row,
            rows: block.rows,
        }));
        self.starts.extend_from_slice(&opened.starts);
        self.node_blocks += if nodes { blocks } else { 0 };
        self.batches = self.batches.max(opened.batches);
        let most = opened.blocks.iter().map(|block| block.rows).max();
        self.most_rows = self.most_rows.max(most.unwrap_or(0));
        self.named = most_named(self.named, opened.named);
        Ok(grown + opened.held.bytes())
    }

    /// Rows of all the files.
    fn all_rows(&self) -> u64 {
        self.rows + self.layout.nodes.as_ref().map_or(0, |nodes| nodes.rows)
    }

    /// Bytes that the table keeps from [`open`](Self::open) on.
    pub(super) fn kept_bytes(&self) -> u64 {
        fn list<T>(list: &Vec<T>) -> u64 {
            widen(list.capacity()) * widen(size_of::<T>())
        }
        let name = |name: &String| widen(name.len() + size_of::<String>());
        let nodes = self.layout.nodes.iter().flat_map(|nodes| &nodes.columns);
        let slots = self
            .nodes
            .iter()
            .chain([&self.edges])
            .flat_map(|part| &part.slots);
        let slots = slots.map(|slot| widen(slot.name.len() + size_of::<Slot>()));
        list(&self.kept)
            + list(&self.blocks)
            + list(&self.starts)
            + self
                .layout
                .header
                .iter()
                .flatten()
                .chain(nodes)
                .map(name)
                .sum::<u64>()
            + slots.sum::<u64>()
            + self.files.holds()
    }
}

/// The bytes of `v` once it has room for `more` items, or 0 when it has it.
fn room_of<T>(v: &Vec<T>, more: usize) -> u64 {
    let needed = v.len() + more;
    if needed <= v.capacity() {
        return 0;
    }
    widen(needed.max(2 * v.capacity())) * widen(size_of::<T>())
}

/// Makes the room that [`room_of`] counts.
fn grow<T>(v: &mut Vec<T>, more: usize) {
    let needed = v.len() + more;
    if needed > v.capacity() {
        v.reserve_exact(needed.max(2 * v.capacity()) - v.len());
    }
}

/// The layout that the first file of `edges` settles, read as `options` ask.
fn layout(edges: &Opened, options: &ParquetOptions) -> Result<Layout, ParquetError> {
    let picked = &edges.picked;
    let ends = [picked.source, picked.target].map(|at| edges.names[at].as_str());
    let is_asked = [options.source.is_some(), options.target.is_some()];
    let node_types = match &options.node_types {
        Some(types) => Some(NodeTypes {
            names: types_of_ends(
                types,
                ([picked.source, picked.target], [picked.weight, picked.time]),
                edges.names.iter().map(String::as_str),
                is_asked,
            )
            .map_err(ParquetError::CrossedType)?,
            from: TypesFrom::Caller,
        }),
        None if picked.types.is_some() => None,
        None => types_by_role(ends).map(|names| NodeTypes {
            names,
            from: TypesFrom::Header,
        }),
    };
    if (node_types.is_some() || picked.types.is_some()) && options.node_files > 0 {
        return Err(ParquetError::TypesAndNodes);
    }
    let mut layout = Layout {
        compression: Compression::None,
        delimiter: Delimiter::Auto,
        skipped: 0,
        form: None,
        comments: Comments::default(),
        direction: None,
        header: Some(edges.names.clone()),
        first_line: FirstLine::Asked,
        first_row: None,
        columns: edges.names.len(),
        source: picked.source,
        target: picked.target,
        weight: picked.weight,
        numbers: None,
        empty: Vec::new(),
        row_names: None,
        if_last: None,
        time: picked.time,
        times: picked.times,
        types: picked.types,
        extra: Vec::new(),
        ids: picked.plan.roles.map(|role| role.ids().into()),
        ids_asked: options.ids == IdType::String,
        node_types,
        one_set: false,
        on_invalid: options.on_invalid,
        nodes: None,
    };
    layout.one_set =
        layout.node_types.is_none() && layout.types.is_none() && !layout.names_direction();
    Ok(layout)
}

/// What the files after the first are asked for, whose columns are `layout`.
fn asked_again(options: &ParquetOptions, layout: &Layout) -> Asked {
    let names = layout.header.as_deref().unwrap_or_default();
    let again = |asked: &Option<String>, at| select::again(asked.as_ref(), at, names);
    let nodes = layout.nodes.as_ref();
    Asked {
        source: Some(again(&options.source, layout.source)),
        target: Some(again(&options.target, layout.target)),
        weight: layout.weight.map(|at| again(&options.weight, at)),
        time: layout.time.map(|at| again(&options.time, at)),
        types: layout.types.map(|types| {
            let asked = options.types.as_ref().map(<[String; 2]>::each_ref);
            [0, 1].map(|end| select::again(asked.map(|asked| asked[end]), types[end], names))
        }),
        node: nodes.map(|nodes| select::again(options.node_id.as_ref(), nodes.id, &nodes.columns)),
    }
}

/// Of what two row groups name, the one with the most values.
fn most_named(a: [Named; 2], b: [Named; 2]) -> [Named; 2] {
    std::cmp::max_by_key(a, b, |ends| ends[0].values + ends[1].values)
}

/// A file that was opened, whose rows are counted from 0.
struct Opened {
    picked: Picked,
    names: Vec<String>,
    part: Part,
    file: File,
    rows: u64,
    blocks: Vec<Block>,
    starts: Vec<Start>,
    /// The most batches of a block.
    batches: u64,
    /// What the row group that names the most identifiers does.
    named: [Named; 2],
    /// The ledger's count of the lists.
    held: Reservation,
    /// The most that opening it takes, with `held`, its row groups walked one after the other.
    most: u64,
}

impl Opened {
    /// Opens file `file` of `files`, and picks the columns that are `asked` for, read as
    /// `options` say. Where `memory` does not hold that, its error is for all that it takes.
    fn of<F: Files>(
        files: &F,
        file: usize,
        asked: &Asked,
        options: &ParquetOptions,
        (tuning, memory): (Tuning, &Memory),
    ) -> Result<Self, ParquetError> {
        let mut takes = Takes::new(memory);
        let opened = Self::within(files, file, asked, options, (tuning, memory), &mut takes);
        opened.map_err(|e| takes.failed(e))
    }

    /// As [`of`](Self::of), with what it `takes` as far as it goes.
    fn within<F: Files>(
        files: &F,
        file: usize,
        asked: &Asked,
        options: &ParquetOptions,
        (tuning, memory): (Tuning, &Memory),
        takes: &mut Takes<'_>,
    ) -> Result<Self, ParquetError> {
        let folders = files.folders(file);
        let source = files.open(file)?;
        let of_nodes = file < options.node_files;
        let walk = |groups, slots| walk_bytes(groups, slots, widen(groups));
        let select = |fields: &[Field]| {
            let table = Table {
                fields,
                folders: &folders,
                of_nodes,
            };
            let (picked, read) = if of_nodes {
                select::nodes(table, asked.node.as_ref())
            } else {
                select::edges(table, asked, options)
            }?;
            let names: Vec<String> = table.names().map(str::to_owned).collect();
            Ok(((picked, names), read))
        };
        let (footer, (picked, names)) = meta::footer(&source, takes, select, walk)?;
        let (groups, slots) = (footer.row_groups.len(), footer.read.len());
        let rows: u64 = footer.row_groups.iter().map(|group| group.rows).sum();
        // A block but the last of a row group has this work at the least.
        let work = footer
            .decompressed
            .saturating_add(rows.saturating_mul(widen(slots)));
        let blocks = widen(groups).saturating_add(work / tuning.block.max(1));
        // The names, while the columns of the schema hold theirs.
        let bytes = names
            .iter()
            .map(|name| widen(name.len() + size_of::<String>()));
        let held = memory.reserve("Parquet table", MemoryKind::Anonymous, bytes.sum())?;
        let of_folder = |at: Option<usize>| {
            at.and_then(|at| at.checked_sub(footer.fields.len()))
                .map(|at| &folders[at])
        };
        let mut kept = File {
            len: source.len(),
            first_row: 0,
            weight: 0.0,
            time: 0,
        };
        if let (Some(Value::Folder(())), Some((name, value))) =
            (picked.plan.weight, of_folder(picked.weight))
        {
            kept.weight =
                weight_of(value.as_bytes()).ok_or_else(|| select::folder(name, value, "weight"))?;
        }
        if let (Some(Value::Folder(times)), Some((name, value))) =
            (picked.plan.time, of_folder(picked.time))
        {
            kept.time = time_of(value.as_bytes(), times)
                .ok_or_else(|| select::folder(name, value, "time"))?;
        }
        takes.at_least(footer.held.bytes() + held.bytes() + walk_bytes(groups, slots, blocks));
        // Each row group is walked in parallel.
        let given = widen(groups) * widen(size_of::<Result<Walked, ParquetError>>());
        let given = memory.reserve("Parquet table", MemoryKind::Anonymous, given)?;
        let walked = par::map_ranges(groups, ONE, |range| {
            Walked::of(&source, &footer, range.start, tuning, memory)
        });
        let slots = footer.read.iter().enumerate().map(|(slot, &field)| Slot {
            name: select::called(names.iter().map(String::as_str), field),
            leaf: footer.leaf(slot),
            room: Room::default(),
        });
        let mut opened = Self {
            part: Part {
                plan: picked.plan,
                slots: slots.collect(),
            },
            picked,
            names,
            file: kept,
            rows,
            blocks: Vec::new(),
            starts: Vec::new(),
            batches: 0,
            named: Default::default(),
            held,
            most: footer.most,
        };
        // The slots of the identifiers, of which nodes have one.
        let (source, target) = (opened.part.plan.source, opened.part.plan.target);
        let target = Some(target).filter(|&target| target != source);
        // The lists of the file have room for those of all its row groups, beside them.
        let each = || walked.iter().flatten();
        let lists: u64 = each().map(|walked| walked.held.bytes()).sum();
        let headers = each().map(|walked| walked.headers).max().unwrap_or(0);
        let blocks = each().map(|walked| walked.blocks.len()).sum();
        let starts = each().map(|walked| walked.starts.len()).sum();
        let room = room_of(&opened.blocks, blocks) + room_of(&opened.starts, starts);
        let most = opened.held.bytes() + lists + headers.max(room);
        opened.held.try_grow(room)?;
        grow(&mut opened.blocks, blocks);
        grow(&mut opened.starts, starts);
        let mut first_row = 0;
        for (group, walked) in walked.into_iter().enumerate() {
            let walked = walked?;
            opened
                .blocks
                .extend(walked.blocks.iter().map(|block| Block {
                    first_row: first_row + block.first_row,
                    ..*block
                }));
            opened.starts.extend_from_slice(&walked.starts);
            opened.batches = opened.batches.max(walked.batches);
            let named = [Some(source), target].map(|slot| slot.map(|slot| walked.named[slot]));
            let named = named.map(Option::unwrap_or_default);
            opened.named = most_named(opened.named, named);
            for (slot, room) in opened.part.slots.iter_mut().zip(walked.rooms) {
                slot.room = slot.room.both(room);
            }
            first_row += footer.row_groups[group].rows;
        }
        opened.most = (opened.most).max(footer.held.bytes() + given.bytes() + most);
        Ok(opened)
    }
}

/// What walking the pages of `groups` row groups takes, of `slots` columns each, whose rows are
/// `blocks` blocks: what it gives of each group, whose lists of blocks grow as it goes, the headers,
/// and the lists of the file, which those of the groups are added to.
fn walk_bytes(groups: usize, slots: usize, blocks: u64) -> u64 {
    let block = widen(size_of::<Block>() + slots * size_of::<Start>());
    let group = size_of::<Result<Walked, ParquetError>>()
        + slots * (size_of::<Room>() + size_of::<Named>());
    let headers = groups.min(WALKERS) * slots * (size_of::<At>() + HEADER);
    let groups = widen(groups);
    // A list of n that grew one by one took less than 4 n in all. A file may declare any number.
    let grown = blocks.saturating_sub(groups).saturating_mul(4);
    let blocks = grown.saturating_add(groups).saturating_add(blocks);
    (blocks.saturating_mul(block)).saturating_add(groups * widen(group) + widen(headers))
}

/// A row group that was walked, whose rows are counted from 0.
struct Walked {
    blocks: Vec<Block>,
    starts: Vec<Start>,
    rooms: Vec<Room>,
    /// What each column names.
    named: Vec<Named>,
    batches: u64,
    /// The bytes that the headers of its pages were read in.
    headers: u64,
    /// The ledger's count of the lists.
    held: Reservation,
}

/// A column of a row group that is walked: the page that its last row is in.
struct At {
    walk: Walk,
    /// Where that page starts, its first row, and the one after its last.
    page: Start,
    first: u64,
    next: u64,
    /// The pieces that its values may be decoded in.
    pieces: u64,
}

impl At {
    /// Goes to the next page, and gives its bytes and its values: `None` past the last.
    fn advance<S: ByteSource>(
        &mut self,
        source: &S,
        headers: &mut Reservation,
    ) -> Result<Option<u64>, ParquetError> {
        let page = self.walk.start();
        let walked = self.walk.next(source, &mut |bytes| {
            // The buffer grows to twice its size: these are what it had and what it takes.
            Ok(headers.try_grow(widen(bytes))?)
        })?;
        Ok(walked.map(|walked| {
            (self.page, self.first) = (page, self.next);
            self.next += walked.rows;
            self.pieces = walked.pieces;
            walked.bytes + walked.rows
        }))
    }

    /// Where a block starts whose first row is `row`, in this page or the first of the next.
    fn start(&self, row: u64) -> Start {
        if row == self.next {
            return self.walk.start();
        }
        self.page.after(row - self.first)
    }
}

impl Walked {
    /// Walks row group `group` of `footer`, its columns side by side, the one that is behind
    /// first: so where a page starts, a block can start, inside one page of each other column.
    fn of<S: ByteSource>(
        source: &S,
        footer: &Footer,
        group: usize,
        tuning: Tuning,
        memory: &Memory,
    ) -> Result<Self, ParquetError> {
        let slots = footer.read.len();
        let rows = footer.row_groups[group].rows;
        let mut headers = Reservation::empty(memory, "Parquet page headers", MemoryKind::Anonymous);
        let mut held = Reservation::empty(memory, "Parquet table", MemoryKind::Anonymous);
        headers.try_grow(widen(slots * size_of::<At>()))?;
        held.try_grow(widen(slots * (size_of::<Room>() + size_of::<Named>())))?;
        let mut columns: Vec<At> = (0..slots)
            .map(|slot| {
                let walk = Walk::new(footer.chunk(group, slot), footer.leaf(slot));
                At {
                    page: walk.start(),
                    walk,
                    first: 0,
                    next: 0,
                    pieces: 0,
                }
            })
            .collect();
        let mut walked = Self {
            blocks: Vec::new(),
            starts: Vec::new(),
            rooms: Vec::new(),
            named: Vec::new(),
            batches: 0,
            headers: 0,
            held: Reservation::empty(memory, "Parquet table", MemoryKind::Anonymous),
        };
        // The block that the walk is in: its first row, the bytes and values of its pages, and
        // the pieces that these may be decoded in.
        let (mut first, mut work, mut pieces) = (0, 0_u64, 0_u64);
        if rows > 0 {
            walked.start(0, &columns, &mut held)?;
        }
        loop {
            let behind = (columns.iter_mut()).min_by_key(|column| column.next);
            let Some(behind) = behind.filter(|column| column.next < rows) else {
                break;
            };
            let row = behind.next;
            let again = columns.iter().map(|column| column.walk.again());
            let again = again.fold(0, u64::saturating_add);
            if row > first && work >= tuning.block.max(again.saturating_mul(AGAIN)) {
                walked.end(first, row, pieces, tuning.step);
                first = row;
                work = 0;
                // The pages that the block starts inside are read by it too.
                let shared = columns.iter().filter(|column| column.next > row);
                pieces = shared.map(|column| column.pieces).sum();
                walked.start(row, &columns, &mut held)?;
            }
            let behind = (columns.iter_mut().find(|column| column.next == row))
                .expect("it is the one that is behind");
            work += (behind.advance(source, &mut headers)?)
                .expect("a chunk has as many values as its row group has rows");
            pieces += behind.pieces;
        }
        if rows > 0 {
            walked.end(first, rows, pieces, tuning.step);
        }
        // Where the dictionary of a chunk is, the walk learns after the first block started.
        for starts in walked.starts.chunks_exact_mut(slots) {
            for (start, column) in starts.iter_mut().zip(&columns) {
                start.dictionary = column.walk.dictionary();
            }
        }
        let rooms = columns.iter().map(|column| column.walk.room());
        walked.rooms = rooms.collect();
        walked.named = columns.iter().map(|column| column.walk.named()).collect();
        walked.headers = headers.bytes();
        walked.held = held;
        Ok(walked)
    }

    /// Starts a block at row `row`.
    fn start(
        &mut self,
        row: u64,
        columns: &[At],
        held: &mut Reservation,
    ) -> Result<(), ParquetError> {
        held.try_grow(room_of(&self.blocks, 1) + room_of(&self.starts, columns.len()))?;
        grow(&mut self.blocks, 1);
        grow(&mut self.starts, columns.len());
        self.blocks.push(Block {
            file: 0,
            first_row: row,
            rows: 0,
        });
        self.starts
            .extend(columns.iter().map(|column| column.start(row)));
        Ok(())
    }

    /// Ends the block of rows `first..row`, whose pages are decoded in `pieces` pieces: a batch
    /// ends where one of these does, or a step, and its rows may all be invalid but one.
    fn end(&mut self, first: u64, row: u64, pieces: u64, step: usize) {
        let block = self.blocks.last_mut().expect("it was started");
        block.rows = row - first;
        self.batches = self.batches.max(pieces + 1 + block.rows / widen(step));
    }
}
