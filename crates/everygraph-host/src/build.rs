// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The build of a table of edges, a text or Parquet, into a graph, as both surfaces drive it
//! (`docs/api-sketch.md` § 3.1, § 5): [`prepare`] opens the input and reads what its
//! first lines or its footers say, [`plan`] plans the build with the input's
//! [`Prepared::options`] on its [`Prepared::sample`], [`Prepared::admit`] takes the plan's budget from a ledger, and
//! [`Prepared::spec`] names the job that `native::Job::open` opens. A compressed input is
//! planned on a guess; its plain copy is written and sampled in the budget admitted on that
//! ([`Prepared::copied`]), then the build is planned and admitted again, for as long as it is
//! [`Prepared::compressed`]. The input is opened and sampled in a budget of
//! [`opening`] bytes. Each surface calls these steps in its own order: that order is its
//! memory promise (ADR 0031, "The guarantee of memory").

use std::collections::BTreeMap;
use std::io;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use everygraph_core::{
    Budget, Claim, FileBytes, InsufficientBudget, Memory, MemoryAccountant, MemoryKind,
    PROCESS_RESERVE, SystemMemory,
};
use everygraph_engine::planner::{
    self, Before, BuildInput, BuildPlan, Fixed, Machine, Origin, Refusal, RefusedAt, Request,
};
use everygraph_format::container::{Input, Provenance};
use everygraph_ingest::build::{
    self, BuildError, BuildOptions, DirectedFrom, Duplicates, GraphOptions, Progress, Report,
    Sample, SelfLoops,
};
use everygraph_ingest::native::{
    self, Copied, Held, Job, Leftover, ReadBack, Restart, ResumePoint, Spec, WriteError,
};
use everygraph_ingest::parquet::{
    self, Dataset, Files as _, FindError, ParquetError, ParquetOptions, ParquetTable, Place,
};
use everygraph_ingest::table::{EdgeTable as _, Say};
use everygraph_ingest::text::{
    self, Failed, Header, IdType, Layout, Missing, OnInvalid, ReaderBytes, TextError, TextOptions,
    TextReader, TimeUnit,
};
use everygraph_io::FileSource;
use serde_json::Value;

use crate::message::{self, Message, PlainCopy, PythonCall};
use crate::reading::{Reading, header_option};
use crate::render::Surface;
use crate::text::{command, option, python_string};

/// A compressed edge list holds about this many times its size in text, in lines of
/// about this many bytes: placeholders until a compressed input is sampled before it is
/// decompressed.
pub const MODEL_COMPRESSION_RATIO: u64 = 4;
const MODEL_LINE_BYTES: u64 = 15;

/// What an input is opened and sampled in at the least: of a text, a header and a row of the
/// longest lines, a block of it and an identifier for each two bytes of that.
const OPENING_LEAST: u64 = 32 << 20;

/// The budget in which the input of a call of `budget` bytes is opened and sampled, before
/// its plan: all it has beside the process's part of the reserve. Where that does not hold
/// this, it is done in what any text takes, 32 MiB, for a refusal that names the least it
/// needs, which counts it.
#[must_use]
pub fn opening(budget: u64) -> u64 {
    budget.saturating_sub(PROCESS_RESERVE)
}

/// What `open` gives in `memory`, a budget of [`opening`] bytes; where `refused` says that it
/// does not hold that, what it gives in one of [`OPENING_LEAST`] bytes at the least.
fn opened<T, E>(
    memory: &Memory,
    open: impl Fn() -> Result<T, E>,
    refused: impl Fn(&E) -> bool,
) -> Result<T, E> {
    match open() {
        Err(e) if refused(&e) => {
            memory.accountant().raise_to(OPENING_LEAST);
            open()
        }
        opened => opened,
    }
}

/// The refusal of a read for `refused`: what opens and samples its input, in the budget `opened`
/// ([`opening`]), needs that beside what it holds. `request` has the budget of the read, and
/// `root` is the ledger of the process, when that has other calls: a budget there says what they
/// hold, where that is why.
///
/// # Panics
///
/// Never: what `opened` did not hold is more than the budget, with the reserve.
#[must_use]
pub fn not_opened(
    refused: &InsufficientBudget,
    opened: &Budget,
    (memory, from): (u64, Origin),
    root: Option<&Budget>,
    machine: Option<SystemMemory>,
) -> Refusal {
    let of_others = |root: &Budget| root.used().saturating_sub(opened.used());
    // The ledger refused it where the others leave less there than its own budget has.
    let ledger = root.filter(|root| opened.limit() > root.limit().saturating_sub(of_others(root)));
    let held = opened.limit().saturating_sub(refused.available);
    let (held, request) = match ledger {
        None => (held, Request::default()),
        Some(root) => {
            let others = of_others(root);
            let elsewhere = others.saturating_sub(PROCESS_RESERVE);
            let given = if from == Origin::Default { 0 } else { memory };
            let room = root.limit().max(given).saturating_sub(elsewhere);
            let request = Request {
                elsewhere,
                room: Some(room.min(memory)),
                ..Request::default()
            };
            // What the ledger held then beside the others.
            let left = refused.available.saturating_add(others);
            (root.limit().saturating_sub(left), request)
        }
    };
    let work = Fixed {
        operation: planner::INGEST,
        holds: vec![("input", held), (refused.purpose, refused.needed)],
        files: FileBytes::NONE,
        before: Some(Before::Input),
    };
    work.refusal((memory, from), &request, machine)
        .expect("what did not fit is more than the budget")
}

/// What a read of a file of edges is asked, as both surfaces take it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Asked {
    /// The file; or, of a dataset in Parquet, the folder or the pattern of its files.
    pub path: PathBuf,
    /// The table of nodes in Parquet, named in the same way, when there is one.
    pub nodes: Option<PathBuf>,
    /// Its column of identifiers, when that was said.
    pub node_id: Option<String>,
    /// Where the graph goes, when that was said.
    pub out: Option<PathBuf>,
    /// How its text is read.
    pub text: TextOptions,
    /// Whether the edges have a direction, when that was said.
    pub directed: Option<bool>,
    /// What happens to an edge from a node to itself.
    pub self_loops: SelfLoops,
    /// What happens to repeated edges.
    pub duplicates: Duplicates,
    /// How it runs, which does not name the job: the calls that its errors propose say it
    /// again.
    pub run: AskedRun,
}

/// How a read is asked to run, each `None` or `false` when that was not said.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AskedRun {
    /// The most threads.
    pub threads: Option<NonZeroUsize>,
    /// The memory budget, as Python takes it: `"8GB"` with its quotes, or a number.
    pub memory: Option<String>,
    /// Where the scratch goes.
    pub temp_dir: Option<PathBuf>,
    /// Whether a file in the way of the graph is replaced.
    pub overwrite: bool,
}

impl Asked {
    /// The options that are not the default, each as Python takes it and as the command does.
    fn options(&self) -> Vec<(String, String)> {
        let text = &self.text;
        let mut options = Vec::new();
        if let Some(nodes) = &self.nodes {
            let nodes = nodes.display().to_string();
            let python = format!("nodes={}", python_string(&nodes));
            options.push((python, option("nodes", &nodes)));
        }
        for (name, column) in [
            ("node_id", &self.node_id),
            ("source", &text.source),
            ("target", &text.target),
            ("weight", &text.weight),
            ("time", &text.time),
        ] {
            options.extend(column.as_ref().map(|column| column_option(name, column)));
        }
        let types = text
            .types
            .iter()
            .flatten()
            .zip(["source_type", "target_type"]);
        options.extend(types.map(|(column, name)| column_option(name, column)));
        options.extend(text.node_types.as_ref().map(types_option));
        let mut say = |asked: bool, python: String, command: &str| {
            if asked {
                options.push((python, command.to_owned()));
            }
        };
        for (python, command) in form_options(text) {
            say(true, python, &command);
        }
        say(
            self.directed == Some(true),
            "directed=True".into(),
            "--directed",
        );
        say(
            self.directed == Some(false),
            "directed=False".into(),
            "--undirected",
        );
        let keep = self.self_loops == SelfLoops::Keep;
        say(keep, "self_loops=\"keep\"".into(), "--self-loops keep");
        let duplicates = match self.duplicates {
            Duplicates::Events => None,
            Duplicates::Collapse => Some("collapse"),
            Duplicates::Sum => Some("sum"),
        };
        if let Some(name) = duplicates {
            let (python, command) = (
                format!("duplicates=\"{name}\""),
                format!("--duplicates {name}"),
            );
            say(true, python, &command);
        }
        let ids = text.ids.name();
        let (python, command) = (format!("ids=\"{ids}\""), format!("--ids {ids}"));
        say(text.ids != IdType::Auto, python, &command);
        say(text.one_set, "types=False".into(), "--no-types");
        say(!text.comments, "comments=False".into(), "--no-comments");
        let skip = text.on_invalid == OnInvalid::Skip;
        say(skip, "skip_invalid=True".into(), "--skip-invalid");
        if let Some(out) = &self.out {
            let out = out.display().to_string();
            let command = option("out", &out);
            say(true, format!("out={}", python_string(&out)), &command);
        }
        options
    }

    /// The call in Python that makes the same job.
    #[must_use]
    pub fn python(&self) -> String {
        let mut words = vec![python_string(&self.path.display().to_string())];
        words.extend(self.options().into_iter().map(|(python, _)| python));
        format!("eg.read({})", words.join(", "))
    }

    /// The call in Python that was made, how it runs included, as a way forward writes it
    /// again.
    #[must_use]
    pub fn again(&self) -> String {
        let AskedRun {
            threads,
            memory,
            temp_dir,
            overwrite,
        } = &self.run;
        let temp_dir = temp_dir.as_ref().map(|dir| dir.display().to_string());
        let run = [
            threads.map(|n| format!("threads={n}")),
            memory.as_ref().map(|memory| format!("memory={memory}")),
            temp_dir.map(|dir| format!("temp_dir={}", python_string(&dir))),
            overwrite.then(|| "overwrite=True".to_owned()),
        ];
        (run.into_iter().flatten()).fold(self.python(), |call, kw| message::Call(call).with(&kw))
    }

    /// The command that makes the same job.
    #[must_use]
    pub fn command(&self) -> String {
        let options = self.options();
        let options: Vec<&str> = options.iter().map(|(_, command)| &**command).collect();
        command("ingest", &self.path.display().to_string(), &options)
    }
}

/// The option `name` with the text `value`, as Python takes it and as the command does.
pub(crate) fn text_option(name: &str, value: &str) -> (String, String) {
    let python = format!("{name}={}", python_string(value));
    (python, option(&name.replace('_', "-"), value))
}

/// The options that give the `values` for a cell that has none, as Python takes them and as the
/// command does.
pub(crate) fn missing_option(values: &Missing) -> (String, String) {
    let of = |value: &String| text_option("missing", value);
    let command: Vec<String> = values.values().iter().map(|value| of(value).1).collect();
    let python = match values.values() {
        [value] => of(value).0,
        values => {
            let values: Vec<String> = values.iter().map(|value| python_string(value)).collect();
            format!("missing=[{}]", values.join(", "))
        }
    };
    (python, command.join(" "))
}

/// The options that say how a text is written, each as Python takes it and as the command does.
fn form_options(text: &TextOptions) -> Vec<(String, String)> {
    let header = match text.header {
        Header::Auto => None,
        Header::Present => Some(true),
        Header::Absent => Some(false),
    };
    let header = header.map(|is| {
        let of = |surface| header_option(is, surface).to_owned();
        (of(Surface::Python), of(Surface::Command))
    });
    let skip = (text.skip_lines > 0).then_some(text.skip_lines);
    let format = text.time_format.map(|format| format.to_string());
    [
        header,
        skip.map(|n| (format!("skip_lines={n}"), format!("--skip-lines {n}"))),
        (text.delimiter.name()).map(|separator| text_option("separator", &separator)),
        (text.decimal).map(|decimal| text_option("decimal", decimal.name())),
        (!text.missing.is_empty()).then(|| missing_option(&text.missing)),
        text.time_unit.map(unit_option),
        format.map(|format| text_option("time_format", &format)),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// The option that names the types of node of the sources and of the targets, as Python takes it
/// and as the command does.
pub(crate) fn types_option([source, target]: &[String; 2]) -> (String, String) {
    let of = |name| python_string(name);
    (
        format!("node_types=({}, {})", of(source), of(target)),
        option("node-types", &format!("{source},{target}")),
    )
}

/// The option that asks for times in `unit`, as Python takes it and as the command does.
pub(crate) fn unit_option(unit: TimeUnit) -> (String, String) {
    let unit = unit.name();
    (
        format!("time_unit=\"{unit}\""),
        format!("--time-unit {unit}"),
    )
}

/// How an input is read by its first lines or its footers.
#[derive(Clone, Debug)]
pub(crate) struct Settled {
    pub(crate) layout: Layout,
    /// Of the first rows, those that are valid and those that are not; `None` where they are not
    /// read.
    pub(crate) first_rows: Option<[u64; 2]>,
    /// Whether a file in Parquet, whose rows are of its form wherever they are, has more of them.
    has_more: bool,
}

impl Settled {
    /// What `e` says of a text whose columns were settled, and the form of whose values was not.
    pub(crate) fn of(e: &TextError) -> Option<Self> {
        let (TextError::FractionOfTime { layout, .. }
        | TextError::OtherDates { layout, .. }
        | TextError::UnclearNumbers { layout, .. }) = e
        else {
            return None;
        };
        Some(Self {
            layout: Layout::clone(layout),
            first_rows: None,
            has_more: false,
        })
    }

    /// Those of the first rows that are not valid.
    pub(crate) fn invalid(&self) -> u64 {
        self.first_rows.map_or(0, |[_, invalid]| invalid)
    }

    /// Whether one of the first rows is an edge, or there is no row that is not, or more rows are read
    /// after them.
    pub(crate) fn has_edge(&self) -> bool {
        let has_one = |[valid, invalid]: [u64; 2]| valid > 0 || invalid == 0;
        self.has_more || self.first_rows.is_none_or(has_one)
    }
}

/// How the input that is `asked` for, which a call of `budget` bytes opened before, is read;
/// `None` when it is refused, but for the form of its values. What that holds is given back
/// before it returns.
pub(crate) fn settled(asked: &Asked, budget: u64) -> Option<Settled> {
    let memory = Memory::from(Arc::new(Budget::new(opening(budget).max(OPENING_LEAST))));
    let of_files = || {
        let table = dataset(asked, &memory).ok()?;
        let first_rows = first_rows(&table, &memory);
        let has_more = |[valid, invalid]: [u64; 2]| table.rows() > Some(valid + invalid);
        Some(Settled {
            first_rows,
            has_more: first_rows.is_some_and(has_more),
            layout: table.into_layout(),
        })
    };
    if Place::of(&asked.path).is_some() {
        return of_files();
    }
    let (source, _) = native::open_input(&asked.path).ok()?;
    if parquet::is_parquet(&asked.path, &source) {
        return of_files();
    }
    match TextReader::open_again(ReadBack::Stream(source), &asked.text, &memory) {
        Ok(reader) => Some(Settled {
            first_rows: Some(reader.first_rows()),
            has_more: false,
            layout: reader.into_layout(),
        }),
        Err(e) => Settled::of(&e),
    }
}

/// Of the first rows of the edges of `table`, as many as are read at once, those that are valid and
/// those that are not; `None` where they cannot be read, or `memory` does not hold a block.
fn first_rows(table: &ParquetTable<Dataset>, memory: &Memory) -> Option<[u64; 2]> {
    /// Why the read of a block ends before its last row.
    enum Ended {
        Read,
        Refused,
    }
    impl From<BuildError> for Ended {
        fn from(_: BuildError) -> Self {
            Self::Refused
        }
    }
    let block = table.node_blocks();
    let mut rows = [0; 2];
    if block == table.blocks().ok()? {
        return Some(rows);
    }
    let _held = memory
        .reserve(
            "first rows",
            MemoryKind::Anonymous,
            table.block_sizes().memory,
        )
        .ok()?;
    let mut buffers = table.buffers(memory);
    let read = table.read_block(block, &mut buffers, Say::Nothing, |edges| {
        let all = edges.passed.rows.max(edges.len());
        rows = [edges.len(), all - edges.len()].map(|rows| rows as u64);
        Err(Ended::Read)
    });
    match read {
        Ok(_) | Err(Ended::Read) => Some(rows),
        Err(Ended::Refused) => None,
    }
}

/// The other tables that the text that is `asked` for may be, which a call of `budget` bytes opened
/// before, and which `failed` so; none of a table in Parquet, whose format has its columns.
pub(crate) fn others(asked: &Asked, budget: u64, failed: Failed) -> text::Tables {
    let memory = Memory::from(Arc::new(Budget::new(opening(budget).max(OPENING_LEAST))));
    let find = || {
        let is_text = Place::of(&asked.path).is_none();
        let (source, _) = is_text
            .then(|| native::open_input(&asked.path).ok())
            .flatten()?;
        if parquet::is_parquet(&asked.path, &source) {
            return None;
        }
        TextReader::others(&ReadBack::Stream(source), &asked.text, &memory, failed).ok()
    };
    find().unwrap_or_default()
}

/// The option that asks for the column `column`, a name or a position, as `name`: as Python
/// takes it, and as the command does.
pub(crate) fn column_option(name: &str, column: &str) -> (String, String) {
    // `03` is no number in Python.
    let number = column
        .parse::<usize>()
        .is_ok_and(|n| n.to_string() == column);
    let python = match number {
        true => column.to_owned(),
        false => python_string(column),
    };
    let command = option(&name.replace('_', "-"), column);
    (format!("{name}={python}"), command)
}

/// The input of a build, opened.
#[derive(Debug)]
pub enum Reader {
    /// A text; of a compressed one, the text is read from its plain copy once the job holds it
    /// ([`Prepared::copied`]).
    Text(Box<TextReader<ReadBack>>),
    /// One Parquet file or more, with those of a table of nodes.
    Parquet(Box<ParquetTable<Dataset>>),
}

impl Reader {
    /// How the edges are read.
    #[must_use]
    pub fn layout(&self) -> &Layout {
        match self {
            Self::Text(text) => text.layout(),
            Self::Parquet(table) => table.layout(),
        }
    }

    /// What it holds, which is of the build once that is admitted.
    #[must_use]
    pub fn holds(&self) -> ReaderBytes {
        match self {
            Self::Text(text) => text.holds(),
            Self::Parquet(table) => table.holds(),
        }
    }

    /// Gives back what it holds in the budget that it was opened in.
    pub fn release(&mut self) {
        match self {
            Self::Text(text) => text.release(),
            Self::Parquet(table) => table.release(),
        }
    }

    /// The text, of an input that is one.
    fn text(&mut self) -> &mut TextReader<ReadBack> {
        match self {
            Self::Text(text) => text,
            Self::Parquet(_) => panic!("a compressed input is a text"),
        }
    }

    /// How many files of edges a dataset in Parquet has; `None` of a text.
    #[must_use]
    pub fn parquet_files(&self) -> Option<u64> {
        match self {
            Self::Text(_) => None,
            Self::Parquet(table) => {
                let files = table.files();
                u64::try_from(files.count() - files.node_files()).ok()
            }
        }
    }
}

/// The input of a build, opened, and what follows from its first lines or its footers.
#[derive(Debug)]
pub struct Prepared {
    /// The input as a table of edges.
    pub reader: Reader,
    /// The input's canonical path, which names the job.
    path: String,
    /// The input's identity (R-6), taken once, when it was opened.
    pub identity: Input,
    /// The path that the graph's file goes beside, and takes its name from: the file, the
    /// folder of a dataset, or the last folder before the first wildcard of a pattern.
    pub beside: PathBuf,
    /// The graph the build makes.
    pub graph: GraphOptions,
    /// Where `graph.directed` came from.
    pub from: DirectedFrom,
    /// How its first line and its direction were read.
    pub reading: Reading,
    /// The parameters its build records: with the input's identity, the cache's key
    /// (`build::parameters`).
    pub parameters: BTreeMap<String, String>,
    /// What the plain copy of a compressed input showed ([`copied`](Self::copied)).
    copy: Option<PlainCopy>,
}

/// Why the input of a build could not be prepared.
#[derive(Debug)]
pub enum PrepareError {
    /// What is at the path cannot be opened or read.
    Open(PathBuf, io::Error),
    /// It is not a table of edges that can be read as was asked.
    Read(BuildError),
    /// What was asked for is refused before anything is read.
    Refused(Box<Message>),
}

impl From<ParquetError> for PrepareError {
    fn from(e: ParquetError) -> Self {
        Self::Read(e.into())
    }
}

/// The file of the input `asked` for that the system did not read, and why, when `e` is that; else
/// `e` as it is.
///
/// # Errors
///
/// `e` says something else.
pub fn unread(e: BuildError, asked: &Asked) -> Result<(PathBuf, io::Error), BuildError> {
    match e {
        BuildError::Text(TextError::Read(cause))
        | BuildError::Parquet(ParquetError::Read(cause)) => {
            Ok((asked.path.clone(), io::Error::other(cause)))
        }
        BuildError::Parquet(ParquetError::InFile { file, cause }) => match *cause {
            ParquetError::Read(cause) => Ok((file.into(), io::Error::other(cause))),
            cause => {
                let cause = Box::new(cause);
                Err(ParquetError::InFile { file, cause }.into())
            }
        },
        e => Err(e),
    }
}

/// The table of the Parquet files that are `asked` for, within `memory`.
fn dataset(asked: &Asked, memory: &Memory) -> Result<ParquetTable<Dataset>, PrepareError> {
    let found = Dataset::find(&asked.path, asked.nodes.as_deref(), memory);
    let (files, held) = found.map_err(|e| match e {
        FindError::Io { path, error } => PrepareError::Open(path, error),
        FindError::Empty(path) => PrepareError::Refused(Box::new(message::no_files(&path))),
        FindError::Budget(e) => e.into(),
    })?;
    let text = &asked.text;
    let options = ParquetOptions {
        source: text.source.clone(),
        target: text.target.clone(),
        weight: text.weight.clone(),
        time: text.time.clone(),
        time_unit: text.time_unit,
        ids: text.ids,
        node_types: text.node_types.clone(),
        types: text.types.clone(),
        one_set: text.one_set,
        node_files: files.node_files(),
        node_id: asked.node_id.clone(),
        missing: text.missing.clone(),
        on_invalid: text.on_invalid,
        max_problems: text.max_problems,
    };
    // The table counts the list of its files in what it holds.
    drop(held);
    Ok(ParquetTable::open(files, &options, memory)?)
}

/// Opens the input that is `asked` for and reads its first lines, or its footers: their layout
/// and, unless that was said, whether the graph is directed (`build::infer_direction`). What it
/// holds is reserved in `memory`, a budget of [`opening`] bytes.
///
/// # Errors
///
/// [`PrepareError::Open`] for an input that cannot be opened or read; [`PrepareError::Read`]
/// for one that is no table of edges; [`PrepareError::Refused`] for a table of nodes with a
/// text, and for a folder or a pattern without a Parquet file.
pub fn prepare(asked: &Asked, memory: &Memory) -> Result<Prepared, PrepareError> {
    opened(
        memory,
        || prepared(asked, memory),
        |e| matches!(e, PrepareError::Read(BuildError::Budget(_))),
    )
}

/// [`prepare`], in `memory` as it is.
fn prepared(asked: &Asked, memory: &Memory) -> Result<Prepared, PrepareError> {
    let open = |path: &Path| {
        (crate::no_file(path).and_then(|()| native::open_input(path)))
            .map_err(|e| PrepareError::Open(path.to_path_buf(), e))
    };
    let place = Place::of(&asked.path);
    let file = (place.is_none()).then(|| open(&asked.path)).transpose()?;
    if let Some(nodes) = &asked.nodes {
        let is_text = |file: Option<&(FileSource, Input)>, path| {
            file.is_some_and(|(source, _)| !parquet::is_parquet(path, source))
        };
        let of_nodes = (Place::of(nodes).is_none())
            .then(|| open(nodes))
            .transpose()?;
        if is_text(file.as_ref(), &asked.path) || is_text(of_nodes.as_ref(), nodes) {
            return Err(PrepareError::Refused(Box::new(message::nodes_of_text(
                nodes,
            ))));
        }
    }
    let (reader, identity) = match file {
        Some((source, identity)) if !parquet::is_parquet(&asked.path, &source) => {
            let source = ReadBack::Stream(source);
            let reader = TextReader::open_within(source, &asked.text, memory)
                .map_err(|e| PrepareError::Read(e.into()))?;
            (Reader::Text(Box::new(reader)), identity)
        }
        file => {
            let table = dataset(asked, memory)?;
            let of_folders: Vec<String> = table.read_of_folders().collect();
            let identity = match file {
                Some((_, identity)) if asked.nodes.is_none() && of_folders.is_empty() => identity,
                _ => (table.files()).identity(&asked.path, &of_folders, memory)?,
            };
            (Reader::Parquet(Box::new(table)), identity)
        }
    };
    let (directed, from) = build::infer_direction(reader.layout(), asked.directed);
    let graph = GraphOptions {
        directed,
        self_loops: asked.self_loops,
        duplicates: asked.duplicates,
    };
    let is_text = matches!(reader, Reader::Text(_));
    let reading = Reading::of(asked, reader.layout(), is_text, directed, from);
    let parameters = build::parameters(&graph, reader.layout());
    let beside = place.map_or_else(|| asked.path.clone(), |place| place.folder);
    Ok(Prepared {
        reader,
        path: native::canonical(&asked.path).display().to_string(),
        identity,
        beside: match beside.file_name() {
            Some(_) => beside,
            // `.`, `..`, or the working directory of a pattern.
            None => native::canonical(match beside.as_os_str().is_empty() {
                true => Path::new("."),
                false => &beside,
            }),
        },
        graph,
        from,
        reading,
        parameters,
        copy: None,
    })
}

impl Prepared {
    /// Whether the input is compressed and its plain copy is not written yet.
    #[must_use]
    pub fn compressed(&self) -> bool {
        matches!(&self.reader, Reader::Text(text) if text.compressed())
    }

    /// The bytes of the input's plain text, as they are guessed for a compressed one; those of
    /// the files of a dataset in Parquet.
    #[must_use]
    pub fn plain_bytes(&self) -> u64 {
        match &self.reader {
            Reader::Text(text) if text.compressed() => self.guess().0,
            Reader::Text(text) => text.text_len(),
            Reader::Parquet(_) => self.identity.bytes,
        }
    }

    /// The bytes and the rows of its plain text, as they are guessed of a compressed input.
    const fn guess(&self) -> (u64, u64) {
        let bytes = (self.identity.bytes).saturating_mul(MODEL_COMPRESSION_RATIO);
        (bytes, bytes / MODEL_LINE_BYTES)
    }

    /// The bytes of the input as it is on disk, without those of its table of nodes.
    #[must_use]
    pub fn edge_bytes(&self) -> u64 {
        match &self.reader {
            Reader::Text(_) => self.identity.bytes,
            Reader::Parquet(table) => table.files().edge_bytes(),
        }
    }

    /// The options of its build on `threads` threads.
    #[must_use]
    pub fn options(&self, threads: NonZeroUsize) -> BuildOptions {
        BuildOptions::new(self.graph, threads)
    }

    /// What the start of the input says about its rows: the build's sample, taken within
    /// `memory`, and whether its count of rows is exact (`docs/ux-contract.md` N-1). A
    /// compressed input, which has no blocks to sample, gets the model's guess, and one in Parquet
    /// whose pages are too large to be sampled in every budget what their headers say. `progress`
    /// is asked whether to stop.
    ///
    /// # Errors
    ///
    /// The start of the input cannot be read, `memory` does not hold the sample
    /// ([`BuildError::Budget`]), or `progress` asked to stop.
    pub fn sample(
        &self,
        memory: &Memory,
        progress: &dyn Progress,
    ) -> Result<(Sample, bool), BuildError> {
        opened(
            memory,
            || self.sampled(memory, progress),
            |e| matches!(e, BuildError::Budget(_)),
        )
    }

    /// [`sample`](Self::sample), in `memory` as it is.
    fn sampled(
        &self,
        memory: &Memory,
        progress: &dyn Progress,
    ) -> Result<(Sample, bool), BuildError> {
        let text = match &self.reader {
            Reader::Text(text) => text,
            Reader::Parquet(table) => {
                return Ok((table.sample(OPENING_LEAST, memory, progress)?, true));
            }
        };
        if let Some(sample) = Sample::within(&**text, memory, progress)? {
            let exact = sample.blocks <= 1;
            return Ok((sample, exact));
        }
        let block = u64::try_from(text.block_bytes()).unwrap_or(u64::MAX);
        let (bytes, rows) = self.guess();
        let sample = Sample::new(&**text, rows, bytes.div_ceil(block));
        Ok((sample.compressed(bytes), false))
    }

    /// Takes the budget of `plan` from `ledger` in one reservation (ADR 0031, "The guarantee of
    /// memory"; `BuildPlan::admit`), which it gives back when it is dropped. What the reader
    /// held is given back first: the build reserves that in its own budget, and so does the
    /// reader until a compressed input has its plain copy.
    ///
    /// # Errors
    ///
    /// [`NotAdmitted`] when the ledger cannot give the least the plan needs.
    ///
    /// # Panics
    ///
    /// Never: a plan that is not admitted carries its refusal, and one that is counts what
    /// the reader holds.
    pub fn admit(
        &mut self,
        plan: &BuildPlan,
        ledger: &Arc<Budget>,
    ) -> Result<Admitted, Box<NotAdmitted>> {
        self.reader.release();
        let (plan, budget) = plan.admit(ledger).map_err(|plan| {
            let refusal = plan
                .refusal()
                .expect("a plan that was not admitted")
                .clone();
            Box::new(NotAdmitted { plan, refusal })
        })?;
        if let Reader::Text(text) = &mut self.reader
            && text.compressed()
        {
            (text.hold_in(&Memory::from(Arc::clone(&budget))))
                .expect("a budget that holds what its plan counts");
        }
        Ok(Admitted { plan, budget })
    }

    /// Makes the plain copy of the compressed input in `job`, or finds the one it kept, in
    /// the budget `admitted` on the guess of its text; reads the text from it from here on;
    /// and samples it for the plan of its build. A copy in scratch that is held in memory is
    /// a holder of that budget, beside the sample (`docs/ux-contract.md` P-18), and of every
    /// stage of the plan made on the sample.
    ///
    /// Where the budget does not hold the two, no plan on that sample fits but one on fewer
    /// threads. The copy that was written for nothing is then given back, and the sample is
    /// the same, taken in the budget `opening` from the parts of the text it reads: the plan
    /// names the budget that works. The input stays [`compressed`](Self::compressed): a
    /// caller whose plan is admitted copies it again, in the room of that plan.
    ///
    /// # Errors
    ///
    /// As `Job::plain_copy`, and when the sample cannot be read, or `opening` does not hold
    /// it.
    ///
    /// # Panics
    ///
    /// The input is not [`compressed`](Self::compressed).
    pub fn copied(
        &mut self,
        job: &Job,
        admitted: &Admitted,
        opening: &Memory,
        progress: &dyn Progress,
    ) -> Result<Sample, WriteError> {
        let (guessed_bytes, guessed_rows) = self.guess();
        let sample = self.copy_sampled(job, admitted, opening, progress)?;
        self.copy = Some(PlainCopy {
            bytes: self.reader.text().text_len(),
            guessed_bytes,
            rows: sample.rows,
            guessed_rows,
        });
        Ok(sample)
    }

    fn copy_sampled(
        &mut self,
        job: &Job,
        admitted: &Admitted,
        opening: &Memory,
        progress: &dyn Progress,
    ) -> Result<Sample, WriteError> {
        let Admitted { plan, budget, .. } = admitted;
        let memory = Memory::from(Arc::clone(budget));
        // No thread of the build works yet: what the claim's reserve has for them is the
        // copy's, but for the one that writes it, and then the sample's.
        let reserve_only = |threads| {
            let reserve = everygraph_core::reserve(threads, FileBytes::NONE, 0);
            budget.trim_claim(Claim {
                ledger: u64::MAX,
                reserve: reserve - PROCESS_RESERVE,
            });
            budget.raise_to(plan.budget().saturating_sub(reserve));
        };
        reserve_only(1);
        let too_large = match job.plain_copy(self.reader.text(), &memory, progress)? {
            Copied::TooLarge(bytes) => Some(bytes),
            Copied::Whole(copy) => {
                self.reader.text().read_copy(copy);
                reserve_only(0);
                match self.sampled(&memory, progress) {
                    Err(BuildError::Budget(_)) => {}
                    taken => return Ok(taken?.0),
                }
                let bytes = self.reader.text().text_len();
                self.reader.release();
                job.give_up_copy()?.then_some(bytes)
            }
        };
        budget.trim_claim(Claim::from(0));
        if let Some(bytes) = too_large {
            let text = self.reader.text();
            let parts = native::sampled_copy(text, bytes, opening, progress)?;
            text.read_copy(parts);
        }
        Ok(self.sample(opening, progress)?.0)
    }

    /// The refusal of the build of `input`, which has its plain text, for a call asked as
    /// `asked`: at a checkpoint (`docs/ux-contract.md` P-22). Its document says what the plain
    /// copy of a compressed input showed, when the plan was made on a sample of that.
    #[must_use]
    pub fn refused(
        &self,
        refusal: Refusal,
        asked: PythonCall<'_>,
        input: &Path,
    ) -> (Refusal, Value) {
        let refusal = Refusal {
            when: RefusedAt::Checkpoint,
            ..refusal
        };
        // The plan of a sample names the parts of what it needs, and one of what was read none.
        let sampled = refusal
            .shortfall
            .as_ref()
            .is_some_and(|s| s.parts.is_some());
        let copy = self.copy.filter(|_| sampled);
        let copy = copy.map(|copy| (input.display().to_string(), copy));
        let document = message::refused_read(&refusal, asked, copy);
        (refusal, document)
    }

    /// Builds the graph in `job` as `plan` has it, within `memory`, and puts it at `output`
    /// (`native::write`), with how the table was read in its record.
    ///
    /// # Errors
    ///
    /// As `native::write`.
    #[expect(clippy::too_many_arguments, reason = "those of `native::write`")]
    pub fn write(
        &self,
        plan: &BuildPlan,
        memory: &Memory,
        job: &Job,
        output: native::Output<'_>,
        mut provenance: Provenance,
        progress: &dyn Progress,
        keep: &dyn Fn() -> bool,
    ) -> Result<(native::Written, Report), WriteError> {
        self.reading.record(&mut provenance.parameters);
        let (options, scratch) = (plan.options(), job.scratch());
        let written = match &self.reader {
            Reader::Text(text) => native::write(
                &**text, options, memory, scratch, job, output, provenance, progress, keep,
            ),
            Reader::Parquet(table) => native::write(
                &**table, options, memory, scratch, job, output, provenance, progress, keep,
            ),
        };
        written.map(|(written, report, _)| (written, report))
    }

    /// What the file at `out` holds for this build (`native::held`).
    #[must_use]
    pub fn held(&self, out: &Path) -> Held {
        native::held(out, &self.identity, &self.parameters)
    }

    /// The job of this build into `output`, a canonical path or `memory`: what names it
    /// (`Spec::fingerprint`). The caller adds the call, the budget and the threads.
    #[must_use]
    pub fn spec(&self, output: String) -> Spec {
        Spec {
            operation: "ingest",
            input: Input {
                name: self.path.clone(),
                ..self.identity.clone()
            },
            output,
            parameters: self.parameters.clone(),
            ..Spec::default()
        }
    }
}

/// The identifier of the job `spec` (`docs/ux-contract.md` R-4, G-19): the first 16
/// hexadecimal digits of its fingerprint.
#[must_use]
pub fn job_id(spec: &Spec) -> String {
    spec.job_id()
}

/// The directory a file goes in: its parent, or the working directory.
#[must_use]
pub fn directory(path: &Path) -> &Path {
    match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    }
}

/// The directory a build into the file `output` keeps its scratch in: `temp_dir`, else
/// the [`directory`] of `output`.
#[must_use]
pub fn scratch_root(temp_dir: Option<&Path>, output: &Path) -> PathBuf {
    temp_dir.unwrap_or_else(|| directory(output)).to_path_buf()
}

/// Checks, before the work, that a build can write its scratch files in the folder `root`
/// ([`everygraph_io::can_create`]).
///
/// # Errors
///
/// That of the write.
pub fn can_scratch(root: &Path) -> io::Result<()> {
    everygraph_io::can_create(&root.join(".everygraph"))
}

/// `sample`, of a build whose scratch root is `root`: on a file system held in memory, its
/// scratch counts against the budget (`docs/ux-contract.md` P-18).
#[must_use]
pub fn with_scratch(sample: Sample, root: &Path) -> Sample {
    if everygraph_io::memory_backed(root) {
        sample.scratch_in_memory()
    } else {
        sample
    }
}

/// The plan of the build with `options` of the plain text sampled as `sample`, on
/// `machine`, as `request` asks (`planner::build`).
///
/// # Errors
///
/// As `planner::build`: a budget asked for above the machine's memory (P-16).
pub fn plan(
    sample: Sample,
    options: BuildOptions,
    machine: &Machine,
    request: &Request,
) -> Result<BuildPlan, Box<Refusal>> {
    planner::build(&BuildInput { sample, options }, machine, request)
}

/// A build admitted ([`Prepared::admit`]).
#[derive(Debug)]
pub struct Admitted {
    /// The plan, as it was admitted.
    pub plan: BuildPlan,
    /// Its budget, which gives the ledger back what it took when it is dropped.
    pub budget: Arc<Budget>,
}

/// A plan that its ledger did not admit, and its refusal.
#[derive(Debug)]
pub struct NotAdmitted {
    /// The plan, as the ledger left it.
    pub plan: Box<BuildPlan>,
    /// Why it was not admitted.
    pub refusal: Refusal,
}

/// What a stopped or refused build left that the same call goes on from, in the words of
/// its last line and of its stop block: the plain copy of a compressed input, then the
/// phases.
#[must_use]
pub fn kept(left: &Leftover) -> Vec<&'static str> {
    let copy = left.copy.then_some("the plain copy");
    let phases = left.kept.iter().map(|phase| phase.name());
    copy.into_iter().chain(phases).collect()
}

/// The last line of a refusal that `left` work for the same call on `surface`
/// (`docs/ux-contract.md` C-8); `None` where nothing is kept.
#[must_use]
pub fn kept_line(left: &Leftover, surface: Surface) -> Option<String> {
    let again = match surface {
        Surface::Command => "run the same command again",
        Surface::Python => "make the same call again",
    };
    let dir = left.scratch.as_deref().map(shown)?;
    let kept = kept(left).join(", ");
    Some(format!(
        "Kept {kept} in {dir}: once there is room, {again}."
    ))
}

/// `path` relative to the working directory when it is inside it, absolute otherwise
/// (`docs/ux-contract.md` § 5.4, `discard:`).
#[must_use]
pub fn shown(path: &Path) -> String {
    let path = native::canonical(path);
    std::env::current_dir()
        .ok()
        .map(|cwd| native::canonical(&cwd))
        .and_then(|cwd| path.strip_prefix(cwd).ok().map(Path::to_path_buf))
        .unwrap_or(path)
        .display()
        .to_string()
}

/// The summary `summary` of a build's input (a headline, then its lines) as a build that
/// finds kept work prints it (`docs/ux-contract.md` § 5.4, "On continuing"): the headline
/// and the line that says it continues, in place of the rest; or for each piece of kept
/// work it cannot use, the line that says why it starts again, before the rest. A new job
/// prints the summary as it is. The lines are wrapped to `width`.
#[must_use]
pub fn resumed(summary: &str, found: &ResumePoint, width: usize) -> String {
    let (headline, rest) = summary.split_once('\n').unwrap_or((summary, ""));
    let ago = crate::text::age(found.stopped.map_or(0, seconds_since));
    let wrapped = |line: &str| crate::text::wrap("  ", 2, line, width);
    if !found.restarts.is_empty() {
        let lines: Vec<String> = found
            .restarts
            .iter()
            .map(|restart| wrapped(&restart_line(*restart, &ago)))
            .collect();
        return format!("{headline}\n{}\n{rest}", lines.join("\n"));
    }
    if found.kept.is_empty() {
        return summary.to_owned();
    }
    let line = format!("Continuing the run stopped {ago}: the input has not changed since.");
    format!("{headline}\n{}\n", wrapped(&line))
}

/// The seconds since `ns`, nanoseconds since 1970-01-01 UTC; 0 where the clock does
/// not say.
#[must_use]
pub fn seconds_since(ns: i64) -> u64 {
    let now = everygraph_io::now_ns().unwrap_or(ns);
    u64::try_from(now.saturating_sub(ns) / 1_000_000_000).unwrap_or(0)
}

/// The line of § 5.4 that says why kept work is not used.
fn restart_line(restart: Restart, ago: &str) -> String {
    match restart {
        Restart::InputChanged => {
            format!("The input has changed since the run stopped {ago}: starting again.")
        }
        Restart::Version(p) => format!(
            "Everygraph has changed since the run stopped {ago}: starting again from {}.",
            p.name()
        ),
        Restart::Layout(p) => format!(
            "The kept {} was laid out for a larger memory budget: starting again from {}.",
            p.name(),
            p.name()
        ),
        Restart::Missing(p) => format!(
            "Part of the scratch from the run stopped {ago} is missing: starting again \
             from {}.",
            p.name()
        ),
    }
}
