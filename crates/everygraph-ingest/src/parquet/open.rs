// SPDX-License-Identifier: Apache-2.0 OR MIT

//! How a table is opened: the footer of each file, the columns that the first one of a part
//! settles, and the walk over the headers of the pages, which cuts the blocks.

use std::mem;
use std::num::NonZeroUsize;
use std::ops::Range;
use std::sync::{Mutex, PoisonError};

use everygraph_core::{
    ByteSource, InsufficientBudget, Memory, MemoryKind, Reservation, par, widen,
};

use super::cells::Absent;
use super::column::held_alike;
use super::meta::{self, Columns, Footer, Lists, Sizes, Takes};
use super::pages::{Named, Start, Walk};
use super::select::{self, Asked, Picked, Table};
use super::{
    AGAIN, Block, File, Files, ParquetError, ParquetOptions, ParquetTable, Part, Room, Slot, TABLE,
    TUNING, Tuning, Value, invalid, unsupported,
};
use crate::table::EdgeTable as _;
use crate::text::{
    Comments, Compression, Delimiter, FirstLine, IdType, Layout, Missing, NodeTypes, NodesLayout,
    Times, TypesFrom, is_date, time_of, types_by_role, types_of_ends, weight_of,
};

const ONE: NonZeroUsize = NonZeroUsize::MIN;

/// The files that are open at once, or a thread each where these are fewer.
const AT_ONCE: usize = 256;

/// The parts of a file that are walked at once, at the most: more than most machines have threads,
/// and few enough that what each of them allocates is little, however many row groups there are.
const WALKS: usize = 256;

/// The reservations that a table has beside those of the lists of its files: its own, and those of
/// the names that the first file of each part gives.
const RESERVATIONS: usize = 3;

/// What a table has for `files` files beside the lists of each: that of the files, and that of its
/// reservations.
fn listed(files: usize) -> u64 {
    widen(files) * widen(size_of::<File>())
        + widen(files + RESERVATIONS) * widen(size_of::<Reservation>())
}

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
    /// asked for that does not exist; [`ParquetError::NameTwice`] for one found by a name that
    /// two have; [`ParquetError::NotAsFirst`] or [`ParquetError::OtherName`] for one of the first
    /// file that another does not have; [`ParquetError::SameColumn`] for one asked for as both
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
        let within = (options, tuning, memory);
        let mut held = Reservation::empty(memory, TABLE, MemoryKind::Anonymous);
        // The first file of each part settles the columns that the others have.
        let first = (held.try_grow(files.holds().saturating_add(listed(count))))
            .map_err(ParquetError::from)
            .and_then(|()| {
                let asked = Asked::first(&files, options);
                let open = |file| Opened::of(&files, file, &asked, within);
                let edges = open(of_nodes)?;
                let nodes = (of_nodes > 0).then(|| open(0)).transpose()?;
                Ok((edges, nodes))
            });
        let (mut edges, mut nodes) = match first {
            Ok(first) => first,
            Err(e) => {
                drop(held);
                return Err(for_all(e, &files, within));
            }
        };
        let names = edges.held.bytes() + nodes.as_ref().map_or(0, |nodes| nodes.held.bytes());
        let mut layout = layout(&mut edges, options)?;
        layout.nodes = nodes.as_mut().map(|nodes| NodesLayout {
            columns: mem::take(&mut nodes.names),
            id: nodes.picked.source,
            rows: 0,
        });
        let mut table = Self {
            layout,
            names,
            rows: 0,
            kept: Vec::with_capacity(count),
            edges: edges.part.clone(),
            nodes: nodes.as_ref().map(|nodes| nodes.part.clone()),
            blocks: 0,
            node_blocks: 0,
            batches: 0,
            most_rows: 0,
            named: Default::default(),
            held: Mutex::new(Vec::with_capacity(count + RESERVATIONS)),
            opening: 0,
            missing: options.missing.clone(),
            on_invalid: options.on_invalid,
            max_problems: options.max_problems,
            step: tuning.step,
            files,
        };
        match table.open_all((edges, nodes), &mut held, within) {
            Ok(()) => {
                table.reservations().push(held);
                Ok(table)
            }
            // All that was opened is given back, and then counted.
            Err(e) => {
                drop(held);
                Err(for_all(e, &table.into_files(), within))
            }
        }
    }

    fn reservations(&mut self) -> &mut Vec<Reservation> {
        self.held.get_mut().unwrap_or_else(PoisonError::into_inner)
    }

    /// Its files alone.
    fn into_files(self) -> F {
        self.files
    }

    /// Opens the files, of which the first of `edges` and that of `nodes` are opened. What the
    /// table keeps beside their lists is in `held`.
    fn open_all(
        &mut self,
        (edges, nodes): (Opened, Option<Opened>),
        held: &mut Reservation,
        within: Within<'_>,
    ) -> Result<(), ParquetError> {
        let (options, _, memory) = within;
        let (count, of_nodes) = (self.files.count(), options.node_files);
        let settled = asked_again(options, &self.layout, &self.files);
        if let Some(nodes) = &self.nodes {
            let edges = &self.edges;
            let types = [
                &nodes.slots[nodes.plan.source],
                &edges.slots[edges.plan.source],
            ];
            if nodes.plan.roles != edges.plan.roles || !types[0].leaf.is_of_type(types[1].leaf) {
                let typed = |slot: &Slot| (slot.name.clone(), select::describe(slot.leaf));
                return Err(ParquetError::TwoTypes(types.map(typed)).in_file(&self.files, 0));
            }
        }
        // The most that opening the files one after the other holds. The first file of edges is
        // opened before those of nodes, and waits for them.
        let waiting = edges.lists.bytes();
        let of_nodes_first =
            (nodes.as_ref()).map_or(0, |nodes| edges.held.bytes() + waiting + nodes.most);
        let mut most = held.bytes() + of_nodes_first.max(edges.most);
        // What it keeps, but for the names and the lists of the files, which have their own.
        held.try_resize(self.kept_bytes() - self.names)?;
        let mut firsts = [(of_nodes, Some(edges)), (0, nodes)];
        let mut opening = Reservation::empty(memory, TABLE, MemoryKind::Anonymous);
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
                    slot[0] = Some(Opened::of(&self.files, start + at, &settled, within));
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
                        Opened::of(&self.files, file, &settled, within)
                    }
                    Some(one) => one,
                };
                let one = one?;
                // The first of each part was opened before, and is counted.
                if !is_first(file, of_nodes) {
                    let waiting = if file < of_nodes { waiting } else { 0 };
                    most = most.max(waiting + self.kept_bytes() + one.most);
                }
                let added = self.add(file, one, of_nodes);
                added.map_err(|e| e.in_file(&self.files, file))?;
            }
        }
        self.opening = (most + opening.bytes()).saturating_sub(self.kept_bytes());
        // On a 32-bit target, a block may need more than an allocation can hold.
        if isize::try_from(self.block_sizes().memory).is_err() {
            return Err(unsupported("a page larger than this machine can address"));
        }
        Ok(())
    }

    /// Adds file `file`, the one after the last, among the first `of_nodes` or after them.
    fn add(&mut self, file: usize, opened: Opened, of_nodes: usize) -> Result<(), ParquetError> {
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
        let blocks = &opened.file.blocks;
        let most = blocks.iter().map(|block| block.rows).max();
        self.most_rows = self.most_rows.max(most.unwrap_or(0));
        self.node_blocks += if nodes { blocks.len() } else { 0 };
        self.batches = self.batches.max(opened.batches);
        self.named = most_named(self.named, opened.named);
        self.reservations().push(opened.lists);
        // Its names are those of the layout.
        if is_first(file, of_nodes) {
            self.reservations().push(opened.held);
        }
        let first_block = self.blocks;
        self.blocks += blocks.len();
        self.kept.push(File {
            first_row,
            first_block,
            ..opened.file
        });
        Ok(())
    }

    /// Rows of all the files.
    fn all_rows(&self) -> u64 {
        self.rows + self.layout.nodes.as_ref().map_or(0, |nodes| nodes.rows)
    }

    /// Bytes that the table keeps from [`open`](Self::open) on.
    pub(super) fn kept_bytes(&self) -> u64 {
        let slots = self
            .nodes
            .iter()
            .chain([&self.edges])
            .flat_map(|part| &part.slots);
        let slots = slots.map(Slot::bytes);
        let lists = self.kept.iter().map(File::bytes);
        listed(self.kept.capacity())
            + lists.sum::<u64>()
            + self.names
            + slots.sum::<u64>()
            + self.files.holds()
    }
}

impl File {
    /// The bytes of its lists.
    fn bytes(&self) -> u64 {
        list(&self.blocks) + list(&self.starts)
    }
}

/// The bytes that `list` holds.
fn list<T>(list: &Vec<T>) -> u64 {
    widen(list.capacity()) * widen(size_of::<T>())
}

/// The layout that the first file of `edges` settles, read as `options` ask. It takes the names of
/// the columns.
fn layout(edges: &mut Opened, options: &ParquetOptions) -> Result<Layout, ParquetError> {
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
        None if picked.types.is_some() || options.one_set => None,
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
        form: options.missing.form(),
        comments: Comments::default(),
        direction: None,
        header: None,
        first_line: FirstLine::Asked,
        first_row: None,
        rules: None,
        columns: edges.names.len(),
        source: picked.source,
        target: picked.target,
        weight: picked.weight,
        numbers: None,
        empty: Vec::new(),
        row_names: None,
        other: None,
        if_first: None,
        arrow: None,
        time: picked.time,
        times: picked.times,
        types: picked.types,
        extra: Vec::new(),
        ids: picked.plan.roles.map(|role| role.ids().into()),
        ids_asked: options.ids == IdType::String,
        codes: [None; 2],
        node_types,
        may_be_two_types: false,
        on_invalid: options.on_invalid,
        nodes: None,
    };
    layout.header = Some(mem::take(&mut edges.names));
    layout.may_be_two_types = !options.one_set
        && layout.node_types.is_none()
        && layout.types.is_none()
        && !layout.names_direction();
    Ok(layout)
}

/// What those of the `files` after the first are asked for, whose columns are `layout`.
fn asked_again(options: &ParquetOptions, layout: &Layout, files: &impl Files) -> Asked {
    // The names of the folders of a file come after those of its columns.
    let own = |names: &[String], file| names.len() - files.folders(file).len();
    let names = layout.header.as_deref().unwrap_or_default();
    let columns = (names, own(names, options.node_files));
    let again =
        |option, asked: &Option<String>, at| select::again((option, asked.as_ref()), at, columns);
    let nodes = layout.nodes.as_ref();
    Asked {
        source: Some(again("source", &options.source, layout.source)),
        target: Some(again("target", &options.target, layout.target)),
        weight: layout.weight.map(|at| again("weight", &options.weight, at)),
        time: layout.time.map(|at| again("time", &options.time, at)),
        types: layout.types.map(|[source, target]| {
            let asked = options.types.as_ref().map(<[String; 2]>::each_ref);
            let [of_source, of_target] = asked.map_or([None; 2], |asked| asked.map(Some));
            [
                select::again(("source_type", of_source), source, columns),
                select::again(("target_type", of_target), target, columns),
            ]
        }),
        node: nodes.map(|nodes| {
            let columns = (&nodes.columns[..], own(&nodes.columns, 0));
            select::again(("node_id", options.node_id.as_ref()), nodes.id, columns)
        }),
        dates: (layout.time.filter(|_| layout.times == Some(Times::Dates)))
            .map(|at| names[at].clone())
            .into_iter()
            .collect(),
    }
}

impl Asked {
    /// What `options` ask for of the first file of each part of `files`.
    fn first(files: &impl Files, options: &ParquetOptions) -> Self {
        let mut asked = Self::of(options);
        if !options.missing.is_empty() {
            // The first file of edges whose folder has a value says what its values are.
            let is_dates = |name: &String| {
                let mut folders =
                    (options.node_files..files.count()).flat_map(|f| files.folders(f));
                folders
                    .find(|(other, value)| other == name && options.missing.place(value).is_none())
                    .is_some_and(|(_, value)| is_date(value.as_bytes()))
            };
            let names = files.folders(options.node_files).into_iter();
            asked.dates = names.map(|(name, _)| name).filter(is_dates).collect();
        }
        asked
    }
}

/// Of what two row groups name, the one with the most values.
fn most_named(a: [Named; 2], b: [Named; 2]) -> [Named; 2] {
    std::cmp::max_by_key(a, b, |ends| ends[0].values + ends[1].values)
}

/// How a file is opened: as these options say, with these sizes, in this memory.
type Within<'a> = (&'a ParquetOptions, Tuning, &'a Memory);

/// The error `e` of a table of `files`, once all that was opened is given back: a refusal is for
/// all of them, beside what was held when it was refused, as far as their footers say, which are
/// read again one at a time. The table keeps the lists of each and the names of the first of each
/// part, and opening one takes the most beside what it keeps by then.
fn for_all<F: Files>(e: ParquetError, files: &F, within: Within<'_>) -> ParquetError {
    let ParquetError::Budget(refused) = e else {
        return e;
    };
    let (options, _, memory) = within;
    let held = (memory.accountant().available()).saturating_sub(refused.available);
    let (count, of_nodes) = (files.count(), options.node_files);
    let asked = Asked::first(files, options);
    let each = listed(count) + widen(size_of::<OpenedFile>() * count.min(AT_ONCE));
    let mut kept = files.holds().saturating_add(each);
    let mut most = held.saturating_add(refused.needed);
    // In the order that they are opened in.
    for file in [of_nodes]
        .into_iter()
        .chain((0..count).filter(|&file| file != of_nodes))
    {
        let mut takes = Takes::new(memory);
        // Another error of it is found when the budget holds those before it.
        drop(Read::of(files, file, &asked, within, &mut takes));
        most = most.max(kept.saturating_add(takes.bytes));
        kept = kept.saturating_add(takes.kept);
        if is_first(file, of_nodes) {
            kept = kept.saturating_add(takes.names);
        }
    }
    InsufficientBudget::new(meta::FOOTER, most - held, refused.available).into()
}

/// Whether file `file` is the first of the nodes, of which there are `of_nodes`, or of the edges:
/// it settles the columns of the others.
fn is_first(file: usize, of_nodes: usize) -> bool {
    file == 0 || file == of_nodes
}

/// The footer of a file that is opened, and what it settles.
struct Read<S> {
    source: S,
    folders: Vec<(String, String)>,
    picked: Picked,
    footer: Footer,
}

impl<S: ByteSource + Sync> Read<S> {
    /// Reads the footer of file `file` of `files`, and picks the columns that are `asked` for.
    /// What opening the file takes in all goes to `takes`, as far as it is known.
    fn of<'a, F: Files<Source<'a> = S> + 'a>(
        files: &'a F,
        file: usize,
        asked: &Asked,
        (options, tuning, _): Within<'_>,
        takes: &mut Takes<'_>,
    ) -> Result<Self, ParquetError> {
        let folders = files.folders(file);
        let source = files.open(file)?;
        let of_nodes = file < options.node_files;
        let walk = |sizes: &Sizes, slots| {
            // The most blocks that the rows are cut in: a block but the last of a row group has this
            // work at the least.
            let work = (sizes.decompressed).saturating_add(sizes.rows.saturating_mul(widen(slots)));
            let blocks = widen(sizes.groups).saturating_add(work / tuning.block.max(1));
            let kept = blocks.saturating_mul(block_bytes(slots));
            (kept, walk_bytes(sizes.groups, slots, blocks))
        };
        let select = |columns: &Columns| {
            let table = Table {
                columns,
                folders: &folders,
                of_nodes,
            };
            if of_nodes {
                select::nodes(table, asked.node.as_ref())
            } else {
                select::edges(table, asked, options)
            }
        };
        let (footer, picked) = meta::footer(&source, &folders, takes, select, walk)?;
        Ok(Self {
            source,
            folders,
            picked,
            footer,
        })
    }

    /// What the table keeps of it beside its lists.
    fn file(&self, missing: &Missing) -> Result<File, ParquetError> {
        let of_folder = |at: Option<usize>| {
            at.and_then(|at| at.checked_sub(self.footer.columns.leaves.len()))
                .map(|at| &self.folders[at])
        };
        let plan = &self.picked.plan;
        let mut file = File {
            len: self.source.len(),
            first_row: 0,
            first_block: 0,
            blocks: Vec::new(),
            starts: Vec::new(),
            weight: Ok((0.0, false)),
            time: Ok((0, false)),
        };
        if let (Some(Value::Folder(())), Some((name, value))) =
            (plan.weight, of_folder(self.picked.weight))
        {
            file.weight = match missing.place(value) {
                Some(place) => Err(place),
                None => Ok(weight_of(value.as_bytes())
                    .ok_or_else(|| select::folder(name, value, "weight"))?),
            };
        }
        if let (Some(Value::Folder(times)), Some((name, value))) =
            (plan.time, of_folder(self.picked.time))
        {
            file.time = match missing.place(value) {
                Some(place) => Err(place),
                None => Ok(time_of(value.as_bytes(), times)
                    .ok_or_else(|| select::folder(name, value, "time"))?),
            };
        }
        Ok(file)
    }
}

/// A file that was opened, whose rows are counted from 0.
struct Opened {
    picked: Picked,
    /// The names of its columns, and the ledger's count of them.
    names: Vec<String>,
    held: Reservation,
    part: Part,
    file: File,
    rows: u64,
    /// The most batches of a block.
    batches: u64,
    /// What the row group that names the most identifiers does.
    named: [Named; 2],
    /// The ledger's count of the lists of the file.
    lists: Reservation,
    /// The most that opening it takes, its row groups walked one after the other.
    most: u64,
}

impl Opened {
    /// Opens file `file` of `files`, and picks the columns that are `asked` for.
    fn of<F: Files>(
        files: &F,
        file: usize,
        asked: &Asked,
        within: Within<'_>,
    ) -> Result<Self, ParquetError> {
        Read::of(files, file, asked, within, &mut Takes::new(within.2))
            .and_then(|read| Self::walked(read, within))
            .map_err(|e| e.in_file(files, file))
    }

    /// The file that was `read`, once the pages of its row groups are walked.
    fn walked<S: ByteSource + Sync>(
        read: Read<S>,
        (options, tuning, memory): Within<'_>,
    ) -> Result<Self, ParquetError> {
        let missing = &options.missing;
        let mut file = read.file(missing)?;
        let Read {
            source,
            picked,
            footer,
            ..
        } = read;
        let rows = footer.sizes.rows;
        // The slots of the identifiers, of which nodes have one.
        let (source_ids, target_ids) = (picked.plan.source, picked.plan.target);
        let ends = [
            Some(source_ids),
            Some(target_ids).filter(|&slot| slot != source_ids),
        ];
        // Row groups that follow one another are walked together, those of each part in parallel.
        let groups = footer.row_groups.len();
        let each = NonZeroUsize::new(groups.div_ceil(WALKS)).unwrap_or(ONE);
        let given = widen(groups.div_ceil(each.get()) * size_of::<Result<Walked, ParquetError>>());
        let given = memory.reserve(TABLE, MemoryKind::Anonymous, given)?;
        let walked = par::map_ranges(groups, each, |range| {
            Walked::of(&source, &footer, (range, ends), tuning, memory)
        });
        let names = || footer.columns.names.iter().map(String::as_str);
        let slots = footer.read.iter().enumerate().map(|(slot, &column)| {
            let leaf = footer.leaf(slot);
            let values = missing.values().iter().enumerate();
            let absent = values.filter_map(|(at, value)| Some((at, Absent::of(value, leaf)?)));
            Slot {
                name: select::called(names(), column),
                leaf,
                room: Room::default(),
                absent: absent.collect(),
            }
        });
        let mut part = Part {
            plan: picked.plan,
            slots: slots.collect(),
        };
        // The lists of the file have room for those of all its row groups, beside them.
        let parts = || walked.iter().flatten();
        let lists: u64 = parts().map(|walked| walked.lists.held.bytes()).sum();
        let more = parts().map(|walked| walked.lists.most - walked.lists.held.bytes());
        let more = more.max().unwrap_or(0);
        let mut of_file = Lists::new(memory, TABLE);
        let blocks = parts().map(|walked| walked.blocks.len()).sum();
        of_file.make_room(&mut file.blocks, blocks)?;
        let starts = parts().map(|walked| walked.starts.len()).sum();
        of_file.make_room(&mut file.starts, starts)?;
        let more = more.max(of_file.most);
        let footers = footer.columns.held.bytes() + footer.held.bytes();
        let most = footers + given.bytes() + lists + more;
        let (mut batches, mut named, mut first_row) = (0, Default::default(), 0);
        for walked in walked {
            let walked = walked?;
            file.blocks.extend(walked.blocks.iter().map(|block| Block {
                first_row: first_row + block.first_row,
                ..*block
            }));
            file.starts.extend_from_slice(&walked.starts);
            batches = batches.max(walked.batches);
            named = most_named(named, walked.named);
            for (slot, room) in part.slots.iter_mut().zip(walked.rooms) {
                slot.room = slot.room.both(room);
            }
            first_row += walked.rows;
        }
        Ok(Self {
            picked,
            names: footer.columns.names,
            held: footer.columns.held,
            part,
            file,
            rows,
            batches,
            named,
            lists: of_file.held,
            most: footer.most.max(most),
        })
    }
}

/// The bytes of a block in the lists of a file whose blocks have `slots` columns.
fn block_bytes(slots: usize) -> u64 {
    widen(size_of::<Block>() + slots * size_of::<Start>())
}

/// What walking the pages of `groups` row groups takes, of `slots` columns each, whose rows are
/// `blocks` blocks: the lists of the parts that are walked at once, with room for a block of each
/// row group and more where these are more; what a part takes beside them; and the lists of the
/// file, which those of the parts are added to.
fn walk_bytes(groups: usize, slots: usize, blocks: u64) -> u64 {
    let parts = groups.min(WALKS);
    let each = widen(groups.div_ceil(WALKS));
    let part =
        size_of::<Result<Walked, ParquetError>>() + slots * (size_of::<Room>() + size_of::<At>());
    // The list of a part with more blocks than row groups grows, to less than twice the blocks that
    // it has in the end.
    let beyond = blocks.saturating_sub(widen(groups));
    let grown = beyond.min(widen(parts)) * each;
    let more = grown.saturating_add(beyond);
    let blocks = blocks.saturating_mul(2).saturating_add(more);
    (blocks.saturating_mul(block_bytes(slots))).saturating_add(widen(parts * part))
}

/// Row groups that follow one another, walked: their rows are counted from the first of them.
struct Walked {
    rows: u64,
    blocks: Vec<Block>,
    starts: Vec<Start>,
    rooms: Vec<Room>,
    /// What the row group that names the most identifiers does.
    named: [Named; 2],
    batches: u64,
    /// The ledger's count of the lists, and the most that it had with the columns that were walked.
    lists: Lists,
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
    fn advance<S: ByteSource>(&mut self, source: &S) -> Result<Option<u64>, ParquetError> {
        let page = self.walk.start();
        let walked = self.walk.next(source)?;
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
    /// Walks the row groups `groups` of `footer`, whose identifiers are in the slots `ends`. It
    /// keeps nothing of its own for each: the blocks of all of them are in one list.
    fn of<S: ByteSource>(
        source: &S,
        footer: &Footer,
        (groups, ends): (Range<usize>, [Option<usize>; 2]),
        tuning: Tuning,
        memory: &Memory,
    ) -> Result<Self, ParquetError> {
        let slots = footer.read.len();
        let mut walked = Self {
            rows: 0,
            blocks: Vec::new(),
            starts: Vec::new(),
            rooms: Vec::new(),
            named: Default::default(),
            batches: 0,
            lists: Lists::new(memory, TABLE),
        };
        walked.lists.make_room(&mut walked.rooms, slots)?;
        walked.rooms.resize(slots, Room::default());
        // Few have more blocks than row groups.
        (walked.lists).make_room(&mut walked.blocks, groups.len())?;
        (walked.lists).make_room(&mut walked.starts, groups.len() * slots)?;
        for group in groups {
            let columns = widen(slots * size_of::<At>());
            let of_columns = memory.reserve(TABLE, MemoryKind::Anonymous, columns)?;
            let columns = (0..slots).map(|slot| {
                let walk = Walk::new(footer.chunk(group, slot), footer.leaf(slot));
                At {
                    page: walk.start(),
                    walk,
                    first: 0,
                    next: 0,
                    pieces: 0,
                }
            });
            let mut columns: Vec<At> = columns.collect();
            let rows = footer.row_groups[group].rows;
            walked.group(source, rows, &mut columns, tuning)?;
            walked.rows += rows;
            let lists = &mut walked.lists;
            lists.most = lists.most.max(lists.held.bytes() + of_columns.bytes());
            let named = ends.map(|end| end.map(|slot| columns[slot].walk.named()));
            let named = named.map(Option::unwrap_or_default);
            walked.named = most_named(walked.named, named);
            for (room, column) in walked.rooms.iter_mut().zip(&columns) {
                *room = room.both(column.walk.room());
            }
        }
        Ok(walked)
    }

    /// Walks a row group of `rows` rows, its `columns` side by side, the one that is behind
    /// first: so where a page starts, a block can start, inside one page of each other column.
    fn group<S: ByteSource>(
        &mut self,
        source: &S,
        rows: u64,
        columns: &mut [At],
        tuning: Tuning,
    ) -> Result<(), ParquetError> {
        let before = self.starts.len();
        // The block that the walk is in: its first row, the bytes and values of its pages, and
        // the pieces that these may be decoded in.
        let (mut first, mut work, mut pieces) = (0, 0_u64, 0_u64);
        if rows > 0 {
            self.start(0, columns)?;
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
                self.end(row - first, pieces, tuning.step);
                first = row;
                work = 0;
                // The pages that the block starts inside are read by it too.
                let shared = columns.iter().filter(|column| column.next > row);
                pieces = shared.map(|column| column.pieces).sum();
                self.start(row, columns)?;
            }
            let behind = (columns.iter_mut().find(|column| column.next == row))
                .expect("it is the one that is behind");
            work += (behind.advance(source)?)
                .expect("a chunk has as many values as its row group has rows");
            pieces += behind.pieces;
        }
        if rows > 0 {
            self.end(rows - first, pieces, tuning.step);
        }
        // Where the dictionary of a chunk is, the walk learns after the first block started.
        for starts in self.starts[before..].chunks_exact_mut(columns.len()) {
            for (start, column) in starts.iter_mut().zip(&*columns) {
                start.dictionary = column.walk.dictionary();
            }
        }
        Ok(())
    }

    /// Starts a block at row `row` of the row group.
    fn start(&mut self, row: u64, columns: &[At]) -> Result<(), ParquetError> {
        self.lists.make_room(&mut self.blocks, 1)?;
        self.lists.make_room(&mut self.starts, columns.len())?;
        self.blocks.push(Block {
            first_row: self.rows + row,
            rows: 0,
        });
        self.starts
            .extend(columns.iter().map(|column| column.start(row)));
        Ok(())
    }

    /// Ends the block of `rows` rows, whose pages are decoded in `pieces` pieces: a batch ends
    /// where one of these does, or a step, and its rows may all be invalid but one.
    fn end(&mut self, rows: u64, pieces: u64, step: usize) {
        let block = self.blocks.last_mut().expect("it was started");
        block.rows = rows;
        self.batches = self.batches.max(pieces + 1 + rows / widen(step));
    }
}
