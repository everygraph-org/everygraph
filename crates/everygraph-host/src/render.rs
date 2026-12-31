// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The one text renderer of the command line and Python (`docs/ux-contract.md` H-0,
//! § 4.5): [`render`] turns the events of an operation into the text a person reads, for
//! a surface, in a rendering, within a width. It is a pure function: the times and
//! figures it prints are in its events, and it reads no clock and probes nothing.

use std::fmt::Write as _;
use std::path::Path;

use everygraph_engine::weights::Total;
use everygraph_ingest::build::{Duplicates, Report, SelfLoops};
use everygraph_ingest::ids;
use everygraph_ingest::parquet::Place;
use everygraph_ingest::text::{Comments, IdType, Layout, RowNames, TimeUnit, Times, TypesFrom};
use serde_json::Value;

use crate::build::{Asked, Prepared, missing_option, types_option};
use crate::message::{LastLine, Warning, Way};
use crate::progress::Reached;
use crate::reading::{Reading, weight_text};
use crate::text::{
    Style, command, converted, count, counted, cut, duration, printable, rough_count, rough_size,
    size, size_up, way_note, wrap, wrap_clauses,
};

/// Where the text is shown: what a way forward and a next step are written as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    /// The command line: options and commands.
    Command,
    /// Python: calls.
    Python,
}

/// What a read understood of its input before any work (§ 3.4, the headline and the
/// summary).
#[derive(Clone, Debug)]
pub struct Input {
    /// The file's name.
    pub name: String,
    /// Its size.
    pub bytes: u64,
    /// Its rows, and whether the count is exact (N-1).
    pub rows: (u64, bool),
    /// The kind of its identifiers, with what made it so when that is not plain.
    pub ids: String,
    /// The number of its files, when it is a dataset in Parquet and not one file.
    pub files: Option<u64>,
    /// The table of nodes that is read with it.
    pub node_table: Option<NodeTable>,
    /// The two types of node of its columns; or that they are one set, when they may be two
    /// types.
    pub nodes: Option<String>,
    /// The names that two types of node would have, when the columns may be them and nothing
    /// says so.
    pub types_to_name: Option<[String; 2]>,
    /// How its first line and its direction were read.
    pub reading: Reading,
    /// How its weights are written, when that is not as a program writes them.
    pub numbers: Option<Vec<String>>,
    /// What happens to repeated edges: `kept as events`, `collapsed`, `summed`.
    pub duplicates: &'static str,
    /// What happens to self-loops: `dropped`, `kept`; `None` where no row is one, for its two
    /// ends are of two types.
    pub self_loops: Option<&'static str>,
    /// Each column used, and its role.
    pub columns: Vec<(String, &'static str)>,
    /// How its times are read, when it has a column of them.
    pub times: Option<Times>,
    /// The columns that are not read.
    pub ignored: Vec<String>,
    /// That the source and the target may be other columns, by their names in the header:
    /// nothing says that those taken are the ones.
    pub to_choose: bool,
    /// The lines at its head that were passed over as comments.
    pub comments: Comments,
}

/// The table of nodes of a read, as its summary has it.
#[derive(Clone, Debug)]
pub struct NodeTable {
    /// Its name.
    pub name: String,
    /// Its rows.
    pub rows: u64,
    /// The column of the identifiers.
    pub column: String,
    /// The columns that are not read.
    pub ignored: Vec<String>,
}

impl Input {
    /// What a read of `input`, that was `asked` for, understood: its layout, its `rows` and
    /// whether they are exact, and the graph it makes, with where its direction came from.
    #[must_use]
    pub fn of(asked: &Asked, input: &Prepared, rows: (u64, bool)) -> Self {
        let (layout, graph) = (input.reader.layout(), &input.graph);
        let named = |path: &Path| {
            let name = path.file_name();
            name.map_or_else(
                || path.display().to_string(),
                |name| name.to_string_lossy().into_owned(),
            )
        };
        let place = Place::of(&asked.path);
        let name = match &place {
            // A pattern says more than its last part.
            Some(_) if asked.path != input.beside => asked.path.display().to_string(),
            _ => named(&asked.path),
        };
        let nodes = layout.nodes.as_ref().zip(asked.nodes.as_ref());
        let node_table = nodes.map(|(nodes, path)| NodeTable {
            name: named(path),
            rows: nodes.rows,
            column: cut(&printable(&nodes.columns[nodes.id]), 40),
            ignored: (nodes.columns.iter().enumerate())
                .filter(|&(at, _)| at != nodes.id)
                .map(|(_, name)| cut(&printable(name), 40))
                .collect(),
        });
        let types = layout.node_types.as_ref();
        let [ids, of_targets] = layout.ids.each_ref().map(|ids| {
            let kind = match ids.read {
                IdType::String => "text",
                IdType::Hex => "hex addresses",
                _ => "integers",
            };
            match ids.said() {
                Some(note) => format!("{kind} ({})", printable(&note)),
                None => kind.to_owned(),
            }
        });
        let ids = match types.map(|types| &types.names) {
            Some([source, target]) if ids != of_targets => {
                format!("{source}: {ids}; {target}: {of_targets}")
            }
            _ => ids,
        };
        let numbers = layout.numbers.as_ref().map(|numbers| {
            let example = numbers.example.as_ref();
            let example = example.map(|(text, value)| format!("{} is {value}", printable(text)));
            let sign = (numbers.currency.as_ref()).map(|sign| format!("{sign} is left out"));
            example.into_iter().chain(sign).collect::<Vec<_>>()
        });
        let one_set = layout.may_be_two_types.then(|| {
            // An identifier of each column, as the user would say it.
            let id = if layout.ids[0].read == IdType::String {
                "\"a\""
            } else {
                "1"
            };
            let [source, target] = [layout.source, layout.target].map(|at| {
                match (&layout.header, column(layout, at)) {
                    (Some(_), name) => format!("{name} {id}"),
                    (None, name) => format!("{id} in {name}"),
                }
            });
            format!("one set: {source} and {target} are the same node")
        });
        let two_types = types.map(|types| {
            let [source, target] = &types.names;
            let declared = match types.from {
                TypesFrom::Comment => " (the first line of the file says bip)",
                TypesFrom::Header => " (from the column names)",
                TypesFrom::Caller => "",
            };
            format!("two types: {source} and {target}{declared}")
        });
        let of_rows = layout.types.map(|types| {
            let [source, target] = types.map(|at| column(layout, at));
            match source == target {
                true => format!("types of node from {source}"),
                false => format!("types of node from {source} and {target}"),
            }
        });
        let types_to_name = layout.may_be_two_types.then(|| {
            let names = [layout.source, layout.target].map(|at| layout.column_name(at));
            match layout.header.is_some() && ids::are_types(&names) {
                true => names,
                false => ["NAME", "NAME"].map(str::to_owned),
            }
        });
        let roles = [
            ("source", Some(layout.source)),
            ("target", Some(layout.target)),
            ("weight", layout.weight),
            ("time", layout.time),
            ("type of the source", layout.types.map(|[of, _]| of)),
            ("type of the target", layout.types.map(|[_, of]| of)),
        ];
        let used: Vec<usize> = roles.iter().filter_map(|&(_, at)| at).collect();
        let ignored: Vec<String> = (0..layout.columns)
            .filter(|i| !used.contains(i))
            .map(|i| {
                // The edges may be in a column that is passed over: `anna -> bruno`.
                if let Some((_, arrow)) = layout.arrow.as_ref().filter(|(at, _)| *at == i) {
                    return format!("{} (each value has {arrow})", column(layout, i));
                }
                // Why a column without a name is passed over.
                let why = match (layout.row_names.filter(|_| i == 0), layout.is_nameless(i)) {
                    (Some(RowNames::Numbers), _) => " (it numbers the rows)",
                    (Some(RowNames::Words), _) => " (it names the rows)",
                    (None, true) if layout.empty.contains(&i) => " (it has no value)",
                    (None, true) => " (it has no name)",
                    (None, false) => "",
                };
                column(layout, i) + why
            })
            .collect();
        let free = |i| !used.contains(&i) && !layout.is_nameless(i);
        let to_choose = layout.header.is_some()
            && (asked.text.source.is_none() && asked.text.target.is_none())
            && !layout.names_direction()
            && (0..layout.columns).any(free);
        Self {
            name,
            bytes: input.edge_bytes(),
            files: input.reader.parquet_files().filter(|_| place.is_some()),
            rows,
            ids,
            node_table,
            nodes: two_types.or(of_rows).or(one_set),
            types_to_name,
            reading: input.reading.clone(),
            numbers: numbers.filter(|said| !said.is_empty()),
            duplicates: match graph.duplicates {
                Duplicates::Events => "kept as events",
                Duplicates::Collapse => "collapsed",
                Duplicates::Sum => "summed",
            },
            self_loops: types.is_none().then_some(match graph.self_loops {
                SelfLoops::Drop => "dropped",
                SelfLoops::Keep => "kept",
            }),
            columns: roles
                .iter()
                .filter_map(|&(role, at)| Some((column(layout, at?), role)))
                .collect(),
            times: layout.times,
            ignored,
            to_choose,
            comments: layout.comments.clone(),
        }
    }
}

/// The name of the column `at`, as a line of text shows it.
fn column(layout: &Layout, at: usize) -> String {
    cut(&printable(&layout.column_name(at)), 40)
}

/// An operation whose counted work reads at least this many bytes is long: it prints
/// its plan block and its progress lines (§ 1, `B_PLAN`, and P-3; a placeholder).
pub const B_PLAN: u64 = 1_000_000_000;

/// Whether the operation of the plan document `plan` (§ 3.6) is long (§ 1, P-3): its
/// counted work is the bytes of text a build reads (a compressed input counted as the
/// model's plain size; none when its graph file serves the read, every phase kept), or
/// for an operation on a graph the bytes of edges its phases read, a phase with no bound
/// on its passes counting one pass. One that reads its file again (P-23) is long whatever it
/// counts, for the disk gives it far more.
#[must_use]
pub fn long(plan: &Value) -> bool {
    if plan["regime"].get("read_again").is_some() {
        return true;
    }
    let bytes = |v: &Value| v.as_u64().unwrap_or(0);
    let input = &plan["input"];
    let phases = plan["phases"].as_array();
    let served = phases.is_some_and(|p| !p.is_empty() && p.iter().all(|p| p["kept"] == true));
    let work = if !input.is_null() && served {
        0
    } else if input.is_null() {
        let once = bytes(&plan["regime"]["working_bytes"]);
        plan["phases"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|p| match p.get("bytes_read") {
                Some(read) => bytes(&read["value"]),
                None => once,
            })
            .fold(0, u64::saturating_add)
    } else if input["compression"] == "none" {
        bytes(&input["bytes"])
    } else {
        bytes(&input["bytes"]).saturating_mul(crate::build::MODEL_COMPRESSION_RATIO)
    };
    work >= B_PLAN
}

/// One event of an operation, as the renderer reads it (§ 4.6).
#[derive(Clone, Copy, Debug)]
pub enum Event<'a> {
    /// What a read understood of its input.
    Input(&'a Input),
    /// A plan document (§ 3.6): for an operation on a graph its headline, and with
    /// `long` the plan block (P-3).
    Plan {
        /// The plan document.
        document: &'a Value,
        /// The operation is long: its plan block is shown.
        long: bool,
    },
    /// The plan document of a build planned again on the plain copy of its input: what it needs, in
    /// the place of the guess that its plan block said.
    Needs(&'a Value),
    /// A phase that ended (§ 4.2): done in `seconds`, or kept when `None` (G-3).
    Phase {
        /// The phase.
        name: &'a str,
        /// What it made.
        detail: &'a str,
        /// How long it took; `None` for a phase whose result already exists.
        seconds: Option<f64>,
    },
    /// A phase that runs (§ 4.4): its line, on a terminal, drawn over the one before it
    /// ([`Event::Redrawn`]); nothing in the piped form.
    Running {
        /// The phase.
        name: &'a str,
        /// How far it is.
        reached: Reached<'a>,
    },
    /// What comes next is drawn over the running line (G-10): it goes back to the start of
    /// the line and clears it. Nothing in the piped form.
    Redrawn,
    /// A stop (§ 5.4): the `stopped` object of the stop event, and what was written.
    Stopped {
        /// The `stopped` object (§ 4.6).
        stopped: &'a Value,
        /// The `written` line: what the files in the way hold now.
        written: &'a str,
    },
    /// An error (§ 6.1): its document, and the state it left things in (M-1).
    Error {
        /// The error document.
        document: &'a Value,
        /// The last line.
        left: &'a LastLine,
    },
    /// A warning (§ 6.2).
    Warning(&'a Warning),
    /// What an operation made (G-11): `✓`, the name, its facts and its time, then what
    /// was dropped or merged, and what comes next.
    Made(&'a MadeReport),
}

/// What an operation made (G-11 to G-13).
#[derive(Clone, Debug, Default)]
pub struct MadeReport {
    /// The name of what was made.
    pub name: String,
    /// Its facts, after the name: its size, its counts.
    pub facts: Vec<String>,
    /// How long it took.
    pub seconds: f64,
    /// What was dropped, each with its count.
    pub dropped: Vec<String>,
    /// What of a graph is not in the file made from it.
    pub left_out: Vec<String>,
    /// What the read changed or cannot show, a line each.
    pub notes: Vec<String>,
    /// Duplicates summed into their pairs.
    pub merged: u64,
    /// The graph file made, which the next line names.
    pub file: Option<String>,
    /// The graph file whose map was made: the next line opens it.
    pub map_of: Option<String>,
    /// The name of the graph's file that keeps the result too, said at the end of the line.
    pub kept_in: Option<String>,
    /// The command that reads what was made as the graph that it was made from, when one
    /// without options does not: the next line.
    pub read_again: Option<String>,
}

/// The option that names the types of the sources and of the targets, as `surface` takes it.
fn option_of_types(names: &[String; 2], surface: Surface) -> String {
    let (python, command) = types_option(names);
    match surface {
        Surface::Command => command,
        Surface::Python => python,
    }
}

/// What a build left out of its graph, each with its count: `rejected` rows, `self_loops`
/// and `duplicates`.
#[must_use]
pub fn dropped(rejected: u64, self_loops: u64, duplicates: u64) -> Vec<String> {
    let kinds = [
        (rejected, "invalid row", "invalid rows"),
        (self_loops, "self-loop", "self-loops"),
        (duplicates, "duplicate", "duplicates"),
    ];
    (kinds.into_iter().filter(|&(n, ..)| n > 0))
        .map(|(n, one, many)| counted(n, one, many))
        .collect()
}

/// What of a graph an export of its edges does not hold: the names of its `columns`, how
/// many of its `nodes` have no edge, and how many of its `rows` repeat a pair.
#[must_use]
pub fn left_out(columns: &[&str], nodes: u64, rows: u64) -> Vec<String> {
    let names: Vec<String> = columns.iter().map(|name| printable(name)).collect();
    let named = match names.len() {
        0 => None,
        1 => Some(format!("column {}", names[0])),
        _ => Some(format!("columns {}", names.join(", "))),
    };
    let nodes = (nodes > 0).then(|| format!("{} without an edge", counted(nodes, "node", "nodes")));
    let rows = (rows > 0).then(|| counted(rows, "repeated row", "repeated rows"));
    named.into_iter().chain(nodes).chain(rows).collect()
}

/// What is said of identifiers that are addresses or UUIDs, when some have uppercase letters.
const LOWERED: &str = "ids: read in lowercase: one address in two cases is one node";

/// What the build of `report` left out of the graph, each with its count, and what it read
/// otherwise than the input that was `asked` for, of `layout`, has it, after the weights of the
/// graph in figures: these are given last, when nothing of the input is held.
pub fn changes(
    report: &Report,
    layout: &Layout,
    asked: &Asked,
    surface: Surface,
) -> impl FnOnce(Option<&Total>) -> (Vec<String>, Vec<String>) + use<> {
    let dropped = dropped(
        report.rejected,
        report.dropped_self_loops,
        report.dropped_duplicates,
    );
    let remarks = &report.remarks;
    let of = |at: Option<usize>| at.map_or_else(String::new, |at| column(layout, at));
    let (weight, time) = (of(layout.weight), of(layout.time));
    // The line of a text, and the program that converts it.
    let [one, first] = remarks.not_utf8_line.map_or_else(Default::default, |line| {
        let file = asked.path.display().to_string();
        let convert = converted(&file, layout.compression, "iconv -f CP1252 -t UTF-8", "");
        [", at", ", the first at"]
            .map(|at| format!("{at} line {line}; to convert if they are in CP1252: {convert}"))
    });
    let unit = match layout.times {
        Some(Times::Since1970(TimeUnit::Nanoseconds)) => "nanosecond",
        _ => "microsecond",
    };
    let missing = remarks
        .first_missing
        .map_or_else(String::new, |word| word.as_str().to_owned());
    let given = asked.text.missing.values();
    let (python, command) = missing_option(&given.iter().chain([&missing]).cloned().collect());
    let left_out = match surface {
        Surface::Command => format!("{command} --skip-invalid"),
        Surface::Python => format!("{python}, skip_invalid=True"),
    };
    let left_out = format!("; if {missing} means that there is no value: {left_out}");
    // Said also where there is none: the value that was given may have a wrong letter.
    let empty = remarks.missing_cells.iter().map(|(value, cells)| {
        let value = printable(value);
        let option = match surface {
            Surface::Command => "--missing",
            Surface::Python => "missing=",
        };
        match cells {
            0 => {
                format!("cells: 0 are {value}, a value of {option}, in the columns that were read")
            }
            1 => format!("cells: 1 is {value} and was read as empty"),
            &n => format!("cells: {} are {value} and were read as empty", count(n)),
        }
    });
    let line = count(remarks.first_rule.unwrap_or_default());
    let notes = [
        (
            remarks.rules,
            format!("lines: 1 only draws a rule, line {line}, and was passed over"),
            format!("lines: N only draw a rule, the first at line {line}, and were passed over"),
        ),
        (
            remarks.missing_as_nodes,
            format!("ids: 1 is {missing} and was read as a node{left_out}"),
            format!("ids: N such as {missing} were read as nodes{left_out}"),
        ),
        (
            remarks.leading_zeros,
            "ids: 1 starts with a zero and was read as the integer without it".to_owned(),
            "ids: N start with a zero and were read as the integers without it".to_owned(),
        ),
        (
            remarks.rounded_weights,
            format!(
                "weights: 1 of {weight} has more digits than the graph keeps and was rounded to the \
                 nearest number"
            ),
            format!(
                "weights: N of {weight} have more digits than the graph keeps and were rounded to the \
                 nearest number"
            ),
        ),
        (
            remarks.truncated_times,
            format!("times: 1 of {time} has a digit beyond a {unit}, which was not kept"),
            format!("times: N of {time} have a digit beyond a {unit}, which was not kept"),
        ),
        (
            remarks.not_utf8,
            format!("names: 1 is not UTF-8{one}"),
            format!("names: N are not UTF-8{first}"),
        ),
    ];
    let notes = (notes.into_iter()).filter_map(|(n, one, many)| match n {
        0 => None,
        1 => Some(one),
        // The first `N` is the count: it comes before any name of a column.
        n => Some(many.replacen('N', &count(n), 1)),
    });
    let lowered = (remarks.lowered).then(|| LOWERED.to_owned());
    let types = report.types.iter();
    let types: Vec<String> = types
        .map(|(name, nodes)| format!("{} {name}", count(*nodes)))
        .collect();
    let nodes = (!types.is_empty()).then(|| format!("nodes: {}", types.join(", ")));
    let read: Vec<String> = empty.chain(lowered).chain(notes).collect();
    |weights| {
        let weights = weights.map(weight_text);
        let said = nodes.into_iter().chain(weights).chain(read);
        (dropped, said.collect())
    }
}

/// The text of `events` on `surface` in `style`, in lines of at most `width` columns
/// where the text can be broken.
#[must_use]
pub fn render(events: &[Event<'_>], surface: Surface, style: Style, width: usize) -> String {
    let mut out = String::new();
    for event in events {
        match *event {
            Event::Input(input) => input_text(&mut out, input, surface, style, width),
            Event::Plan { document, long } => {
                plan_text(&mut out, document, long, surface, style, width);
            }
            Event::Needs(document) => needs_text(&mut out, document, style),
            Event::Phase {
                name,
                detail,
                seconds,
            } => {
                let line = match seconds {
                    Some(s) => style.phase_done(name, detail, s),
                    None => style.phase_kept(name, detail),
                };
                let _ = writeln!(out, "{line}");
            }
            // A terminal narrower than the line cuts it: one that wraps cannot be drawn
            // over (W-2).
            Event::Running { name, reached } if !style.piped => {
                let line = style.phase_running(name, &reached);
                let _ = write!(out, "\u{1b}[?7l{line}\u{1b}[?7h");
            }
            Event::Redrawn if !style.piped => out.push_str("\r\u{1b}[K"),
            Event::Running { .. } | Event::Redrawn => {}
            Event::Stopped { stopped, written } => {
                stop_text(&mut out, stopped, written, surface, style);
            }
            Event::Error { document, left } => {
                error_text(&mut out, document, left, surface, style, width);
            }
            Event::Warning(warning) => warning_text(&mut out, warning, surface, style, width),
            Event::Made(made) => made_text(&mut out, made, surface, style, width),
        }
    }
    out
}

/// The headline and the summary of an input (§ 3.4).
fn input_text(out: &mut String, input: &Input, surface: Surface, style: Style, width: usize) {
    let dot = style.dot();
    let rows = match input.rows {
        (0, _) => "no valid row".to_owned(),
        (n, true) => counted(n, "row", "rows"),
        (n, false) => format!("~{} rows", rough_count(n)),
    };
    let files = input.files.map_or_else(String::new, |files| {
        format!("{}{dot}", counted(files, "Parquet file", "Parquet files"))
    });
    let _ = write!(
        out,
        "{}{dot}{files}{}{dot}{rows}\n\n",
        style.bold(&printable(&input.name)),
        size(input.bytes)
    );
    let under = format!("\n{}", " ".repeat(12));
    // Two columns for the mark of a cut in ASCII.
    if let Some((line, other)) = input.reading.header(surface, width - 14) {
        let other = other.map_or_else(String::new, |other| format!("{under}{other}"));
        let said = style.symbols(&format!("{line}{other}"));
        let _ = writeln!(out, "  {}    {said}", style.dim("header"));
    }
    let _ = writeln!(out, "  {}       {}", style.dim("ids"), input.ids);
    let ignored = |columns: &[String]| match columns.len() {
        0 => None,
        n @ 4.. => Some(format!("ignored: {n} columns")),
        _ => Some(format!("ignored: {}", columns.join(", "))),
    };
    let arrow = style.arrow();
    let node_table = input.node_table.as_ref().map(|nodes| {
        let line = format!(
            "{} of {}{dot}{} {arrow} identifier",
            counted(nodes.rows, "row", "rows"),
            printable(&nodes.name),
            nodes.column,
        );
        match ignored(&nodes.ignored) {
            Some(ignored) if 12 + format!("{line}{dot}{ignored}").chars().count() <= width => {
                format!("{line}{dot}{ignored}")
            }
            Some(ignored) => format!("{line}\n{}{ignored}", " ".repeat(12)),
            None => line,
        }
    });
    for nodes in [&node_table, &input.nodes].into_iter().flatten() {
        let _ = writeln!(out, "  {}     {nodes}", style.dim("nodes"));
    }
    if let Some(names) = &input.types_to_name {
        let option = option_of_types(names, surface);
        let _ = writeln!(out, "            if they are two types of node: {option}");
    }
    let loops = (input.self_loops).map_or_else(String::new, |are| format!("{dot}self-loops {are}"));
    let rows = format!("duplicates {}{loops}", input.duplicates);
    let direction = input.reading.direction(surface);
    let value = format!("{direction}{dot}{rows}");
    if 12 + value.chars().count() <= width {
        let _ = writeln!(out, "  {}     {value}", style.dim("edges"));
    } else {
        // A second line, aligned with the first value, when one does not fit.
        let _ = writeln!(out, "  {}     {direction}", style.dim("edges"));
        let _ = writeln!(out, "            {rows}");
    }
    let mut columns: Vec<String> = input
        .columns
        .iter()
        .map(|(name, role)| format!("{name} {arrow} {role}"))
        .collect();
    let option = |command, python| match surface {
        Surface::Command => command,
        Surface::Python => python,
    };
    // Without a valid row, no value has said how the times are read.
    let times = match input.times.filter(|_| input.rows.0 > 0) {
        Some(Times::Since1970(TimeUnit::Seconds)) => " (seconds)",
        Some(Times::Since1970(TimeUnit::Milliseconds)) => " (milliseconds)",
        Some(Times::Since1970(TimeUnit::Microseconds)) => " (microseconds)",
        Some(Times::Since1970(TimeUnit::Nanoseconds)) => " (nanoseconds)",
        Some(Times::Numbers) => option(
            " (whole numbers, as written; a unit: --time-unit ms)",
            " (whole numbers, as written; a unit: time_unit=\"ms\")",
        ),
        Some(Times::Dates | Times::As(_)) | None => "",
    };
    // The time is the last of the columns that are read.
    if let Some(time) = columns.last_mut() {
        time.push_str(times);
    }
    columns.extend(ignored(&input.ignored));
    // As many as fit on a line, the next under the first.
    let mut lines: Vec<String> = Vec::new();
    for column in columns {
        match lines.last_mut() {
            Some(line) if 12 + format!("{line}{dot}{column}").chars().count() <= width => {
                line.push_str(dot);
                line.push_str(&column);
            }
            _ => lines.push(column),
        }
    }
    if input.to_choose {
        let ends = option(
            "to choose: --source NAME --target NAME",
            "to choose: source=\"NAME\", target=\"NAME\"",
        );
        lines.push(ends.to_owned());
    }
    let _ = writeln!(out, "  {}   {}", style.dim("columns"), lines.join(&under));
    if let Some(numbers) = &input.numbers {
        let _ = writeln!(out, "  {}   {}", style.dim("numbers"), numbers.join(dot));
    }
    let Some(first) = &input.comments.first else {
        return;
    };
    let (lines, rows) = match input.comments.lines {
        1 => ("1 line at the head: ".to_owned(), "if it is a row"),
        n => {
            let lines = format!("{} lines at the head, the first: ", count(n));
            (lines, "if they are rows")
        }
    };
    let room = width.saturating_sub(12 + lines.len());
    let first = style.symbols(&cut(&printable(first), room - 2));
    let _ = writeln!(out, "  {}  {lines}{first}", style.dim("comments"));
    if input.comments.may_be_rows {
        let read = option("--no-comments", "comments=False");
        let _ = writeln!(out, "            {rows}: {read}");
    }
}

/// The headline of an operation on a graph and, when it is long, the plan block
/// (§ 3.4): `machine`, `budget`, `plan`, `needs`.
fn plan_text(
    out: &mut String,
    doc: &Value,
    long: bool,
    surface: Surface,
    style: Style,
    width: usize,
) {
    let dot = style.dot();
    let bytes = |v: &Value| v.as_u64().unwrap_or(0);
    let graph = &doc["graph"];
    let output = &doc["output"];
    let name = match graph["path"].as_str().or(output["path"].as_str()) {
        Some(path) => base_name(path).to_owned(),
        None => "the graph".to_owned(),
    };
    if !graph.is_null() {
        let _ = writeln!(
            out,
            "{}{dot}{}{dot}{}{dot}{}",
            style.bold(&name),
            size(bytes(&graph["bytes"])),
            counted(bytes(&graph["nodes"]), "node", "nodes"),
            counted(bytes(&graph["edges"]), "edge", "edges")
        );
    }
    let map = &doc["map"];
    if let Some(groups) = map["groups"].as_str() {
        let line = wrap_clauses("  groups    ", 12, &style.symbols(groups), width);
        let _ = writeln!(out, "\n  {}{}", style.dim("groups"), &line[8..]);
    }
    if !long {
        return;
    }
    out.push('\n');
    let machine = &doc["machine"];
    let mut line = format!("{} cores", bytes(&machine["cores"]));
    if let (Some(total), Some(free)) = (
        machine["memory_bytes"].as_u64(),
        machine["memory_free_bytes"].as_u64(),
    ) {
        let _ = write!(
            line,
            "{dot}{} RAM ({} free)",
            rough_size(total),
            rough_size(free)
        );
    }
    // The disk of the output, and that of the scratch where it is another one or there is no
    // output.
    let scratch = &doc["scratch"];
    let [disk, other] = [output, scratch].map(|at| at["free_bytes"].as_u64().map(rough_size));
    let _ = match (disk, other) {
        (Some(disk), Some(other)) if scratch["on_output_disk"] == false => write!(
            line,
            "{dot}{other} free for scratch, {disk} free for the output"
        ),
        (Some(disk), _) | (None, Some(disk)) => write!(line, "{dot}{disk} free on disk"),
        (None, None) => Ok(()),
    };
    let lines = wrap_clauses("  machine   ", 12, &line, width);
    let _ = writeln!(out, "  {}{}", style.dim("machine"), &lines[9..]);
    let budget = &doc["budget"];
    let from = budget["memory_from"].as_str().unwrap_or_default();
    let origin = match (from, surface) {
        ("argument", Surface::Command) => "--memory",
        ("argument", Surface::Python) => "memory=",
        ("environment", _) => "EVERYGRAPH_MEMORY",
        ("graph", _) => "set when the graph was opened",
        _ => "default",
    };
    let memory = bytes(&budget["memory_bytes"]);
    let _ = writeln!(
        out,
        "  {}    {} memory ({origin})",
        style.dim("budget"),
        size(memory)
    );
    let free = machine["memory_free_bytes"].as_u64();
    let note = match free {
        _ if budget["above_free"].as_bool() == Some(true) => free.map(|f| {
            format!(
                "more than the {} free now: the system may swap",
                rough_size(f)
            )
        }),
        // P-11: the default is 0 when less than the process's reserve is free.
        Some(f) if memory == 0 && from == "default" => Some(format!(
            "the {} free now is less than the process's reserve",
            rough_size(f)
        )),
        // A build finds what it needs as it reads its input.
        None if from == "default" => Some(format!(
            "{}: the system reports no memory figure",
            match doc["operation"].as_str() {
                Some("ingest") => "what it is found to need",
                _ => "the smallest that fits",
            }
        )),
        _ => None,
    };
    if let Some(note) = note {
        let _ = writeln!(out, "            {note}");
    }
    // Fewer threads than asked: what all of them need.
    if let Some(need) = budget["threads_asked_need_bytes"].as_u64() {
        let asked = bytes(&budget["threads_asked"]);
        let _ = writeln!(
            out,
            "  {}   {} of {asked}{dot}all {asked} need {}",
            style.dim("threads"),
            bytes(&budget["threads"]),
            size_up(need)
        );
    }
    let regime = &doc["regime"];
    let words = match (doc["operation"].as_str(), regime["name"].as_str()) {
        (Some("ingest"), Some("in_memory")) => "build in memory",
        (Some("ingest"), _) => "build on disk",
        (_, Some("in_memory")) => "in memory",
        (_, Some("mapped")) => "edges on disk, read as needed",
        _ => "edges on disk, read in passes",
    };
    let reason = regime["reason"].as_str().unwrap_or_default();
    let plan = style.symbols(&format!("{words} — {reason}"));
    // Broken at a clause, under its value (W-1); the label is coloured after the width is
    // counted.
    let lines = wrap_clauses("  plan      ", 12, &plan, width);
    let _ = writeln!(out, "  {}{}", style.dim("plan"), &lines[6..]);
    needs_text(out, doc, style);
}

/// The `needs` line of the plan document `doc`. What a build shows by its sample is `about` so
/// much, and a guess where its input was not read.
fn needs_text(out: &mut String, doc: &Value, style: Style) {
    let bytes = |v: &Value| v.as_u64().unwrap_or(0);
    let (dot, output) = (style.dot(), &doc["output"]);
    let build = doc["operation"] == "ingest";
    let of = |key: &str| {
        let estimate = &doc["estimate"][key];
        let shown = build && (estimate["basis"] == "sampled" || estimate["basis"] == "model");
        (bytes(&estimate["value"]), if shown { "about " } else { "" })
    };
    let (peak, known) = of("peak_memory_bytes");
    let phase = doc["map"]["planned"].as_str();
    let mut needs = format!("peak {known}{}", rough_size(peak));
    if let Some(phase) = phase {
        let _ = write!(needs, " for {phase}");
    }
    let _ = match of("scratch_bytes") {
        (0, _) => write!(needs, "{dot}no scratch"),
        (scratch, known) => write!(needs, "{dot}{known}{} scratch", rough_size(scratch)),
    };
    if let Some(unkept) = output["unkept"]["needs_bytes"].as_u64() {
        let _ = write!(needs, "{dot}result {}, not kept", rough_size(unkept));
    } else if let (result @ 1.., known) = of("output_bytes") {
        let _ = write!(needs, "{dot}result {known}{}", rough_size(result));
        if output["kind"].as_str() == Some("result") {
            let file = base_name(doc["graph"]["path"].as_str().unwrap_or_default());
            let _ = write!(needs, " in {file}");
        }
    }
    let _ = writeln!(out, "  {}     {needs}", style.dim("needs"));
    if build && doc["estimate"]["scratch_bytes"]["basis"] == "model" {
        let _ = writeln!(out, "            a guess until the input is decompressed");
    }
    if phase.is_some() {
        if let Some(grows @ 1..) = doc["map"]["grows_bytes"].as_u64() {
            let file = base_name(doc["graph"]["path"].as_str().unwrap_or_default());
            let grows = rough_size(grows);
            let _ = writeln!(out, "            {file} grows by up to about {grows}");
        }
        out.push_str(
            "            each later phase is checked when it starts, and may need scratch\n",
        );
    }
}

/// The last part of a path, whatever its separators.
pub(crate) fn base_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// The stop block (§ 5.4).
fn stop_text(out: &mut String, stopped: &Value, written: &str, surface: Surface, style: Style) {
    let during = stopped["during"].as_str().unwrap_or_default();
    let first = match stopped["reason"].as_str() {
        Some("interrupt") => "Stopped at your request",
        Some("terminate") => "Stopped by a signal",
        _ => "Stopped by an exception",
    };
    let names = |v: &Value| -> Vec<String> {
        v.as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| s.as_str().map(str::to_owned))
            .collect()
    };
    let kept = names(&stopped["kept"]);
    let mut kept_line = if kept.is_empty() {
        "nothing".to_owned()
    } else {
        kept.join(", ")
    };
    let scratch = &stopped["scratch"];
    if let Some(dir) = scratch["path"].as_str() {
        let bytes = scratch["bytes"].as_u64().unwrap_or(0);
        let _ = write!(
            kept_line,
            "{}{} of scratch in {dir}",
            style.dot(),
            size(bytes)
        );
    }
    let at = stopped["fraction"]
        .as_f64()
        .map_or_else(String::new, |f| format!(" at {}%", (f * 100.0).floor()));
    let again = match surface {
        Surface::Command => "run the same command",
        Surface::Python => "run the same call",
    };
    let again = match stopped["resume"]["without"].as_str() {
        None => format!("{again} again"),
        Some(option) => format!("{again} without {option}"),
    };
    // A stop that came while the phase kept its result dropped nothing.
    let dropped = if stopped["dropped"].as_array().is_some_and(Vec::is_empty) {
        "nothing".to_owned()
    } else {
        format!("{during}{at} — that phase starts again from its beginning")
    };
    let mut text = format!(
        "{first}, during {during}.\n\n  kept      {kept_line}\n  dropped   {dropped}\n  written   {written}\n\n  continue:  {again}\n"
    );
    let discard = names(&stopped["discard"]);
    let what = match discard.as_slice() {
        [] => None,
        [dir, partial] => Some(format!("the directory {dir} and {partial}")),
        [one] if !scratch.is_null() => Some(format!("the directory {one}")),
        [one, ..] => Some(one.clone()),
    };
    if let Some(what) = what {
        let _ = writeln!(text, "  discard:   delete {what}");
    }
    out.push_str(&style.symbols(&text));
}

/// An error (§ 6.1): on the command line, `✗` and the headline in bold, why indented,
/// and each way forward an option or a command (M-1, M-2); in Python, the text of the
/// exception, whose class stands for the headline, with each way forward a call (M-3).
fn error_text(
    out: &mut String,
    doc: &Value,
    left: &LastLine,
    surface: Surface,
    style: Style,
    width: usize,
) {
    let message = doc["message"].as_str().unwrap_or_default();
    let why = doc["why"].as_str().filter(|w| !w.is_empty());
    let key = match surface {
        Surface::Command => "command",
        Surface::Python => "python",
    };
    let ways: Vec<(&str, &str)> = doc["ways_forward"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|w| {
            (
                w[key].as_str().unwrap_or_default(),
                w["note"].as_str().unwrap_or_default(),
            )
        })
        .collect();
    let mut text = String::new();
    match surface {
        Surface::Command => {
            // With the room of the wider mark in both forms (W-3).
            let mark = "error: ";
            let headline = wrap(mark, 2, message, width);
            let headline = style.bold(&headline[mark.len()..]);
            let _ = writeln!(text, "{} {headline}", style.error());
            if let Some(why) = why {
                text.push('\n');
                for line in why.lines() {
                    let line = wrap("  ", 2, line, width);
                    let _ = writeln!(text, "{}", line.trim_end_matches(' '));
                }
            }
        }
        Surface::Python => {
            let _ = writeln!(text, "{}", wrap("", 0, message, width));
            for line in why.into_iter().flat_map(str::lines) {
                let body = line.trim_start_matches(' ');
                let indent = line.len() - body.len();
                let _ = writeln!(text, "{}", wrap(&" ".repeat(indent), indent, body, width));
            }
        }
    }
    text.push_str(&ways_text(WAYS_FORWARD, &ways, surface, style, width));
    let left = match left {
        LastLine::Written => "Nothing was written.",
        LastLine::Changed => "Nothing was changed.",
        LastLine::Kept(line) => &wrap("", 0, line, width),
    };
    let _ = writeln!(text, "\n{left}");
    out.push_str(&style.symbols(&text));
}

/// What stands over the ways of an error, and of a warning that does not say it.
const WAYS_FORWARD: &str = "Ways forward";

/// The `heading` and the ways (M-2): on the command line the note starts at column
/// 29; in Python, after a call of up to 32 columns (M-3). A note too long for its line
/// is broken at a clause and goes on under itself; after a long call it may start the
/// next line ([`way_note`]).
fn ways_text(
    heading: &str,
    ways: &[(&str, &str)],
    surface: Surface,
    style: Style,
    width: usize,
) -> String {
    let mut text = String::new();
    if ways.is_empty() {
        return text;
    }
    let _ = writeln!(text, "\n  {heading}:");
    for &(way, note) in ways {
        if note.is_empty() {
            let _ = writeln!(text, "    {}", style.bold(way));
            continue;
        }
        let column: usize = match surface {
            Surface::Command => 24,
            Surface::Python => 34,
        };
        let pad = column.saturating_sub(way.chars().count()).max(2);
        let start = 4 + way.chars().count() + pad;
        let note = way_note(start, 4 + column, note, width);
        let gap = if note.starts_with('\n') { 0 } else { pad };
        let _ = writeln!(text, "    {}{}{note}", style.bold(way), " ".repeat(gap));
    }
    text
}

/// A warning (M-8): on the command line, `!` and what in bold, its consequence, the
/// ways to avoid it, and what happens now; in Python, the text of the warning, all of it on
/// one line.
fn warning_text(out: &mut String, w: &Warning, surface: Surface, style: Style, width: usize) {
    let heading = Some(w.heading).filter(|h| !h.is_empty());
    let heading = heading.unwrap_or(WAYS_FORWARD);
    match surface {
        Surface::Command => {
            let mark = if style.unicode { "! " } else { "warning: " };
            let message = wrap(mark, 2, &w.message, width);
            let message = style.bold(&message[mark.len()..]);
            let mut text = format!("{} {message}\n", style.warning());
            if !w.why.is_empty() {
                let _ = write!(text, "\n{}\n", wrap("  ", 2, &w.why, width));
            }
            let ways: Vec<(&str, &str)> = w
                .ways
                .iter()
                .map(|w| (w.command.as_str(), w.note.as_str()))
                .collect();
            text.push_str(&ways_text(heading, &ways, surface, style, width));
            // A warning whose consequence fits its first sentence is that one line.
            if !w.continuing.is_empty() {
                let _ = write!(text, "\n  {}\n", w.continuing);
            }
            out.push_str(&style.symbols(&text));
        }
        Surface::Python => {
            let way = |w: &Way| match w.note.as_str() {
                "" => w.python.clone(),
                note => format!("{} ({note})", w.python),
            };
            let ways: Vec<String> = w.ways.iter().map(way).collect();
            let ways = match ways.as_slice() {
                [] => String::new(),
                ways => format!("{heading}: {}.", ways.join("; ")),
            };
            let parts = [&w.message, &w.why, &ways, &w.continuing];
            let said: Vec<&str> = (parts.into_iter().map(String::as_str))
                .filter(|part| !part.is_empty())
                .collect();
            let _ = writeln!(out, "{}", said.join(" "));
        }
    }
}

/// The line that says how the map of `graph` is opened.
pub(crate) fn opens(graph: &str, surface: Surface, style: Style) -> String {
    match surface {
        Surface::Command => format!("  open it:   {}", style.bold(&command("open", graph, &[]))),
        Surface::Python => "  see it     m.show()".to_owned(),
    }
}

/// What an operation made (G-11 to G-13).
fn made_text(out: &mut String, made: &MadeReport, surface: Surface, style: Style, width: usize) {
    let dot = style.dot();
    let _ = write!(out, "{} {}", style.ok(), style.bold(&made.name));
    for fact in made.facts.iter().chain([&duration(made.seconds)]) {
        let _ = write!(out, "{dot}{fact}");
    }
    if let Some(file) = &made.kept_in {
        let _ = write!(out, "{dot}also kept in {file}");
    }
    out.push('\n');
    if !made.dropped.is_empty() {
        let _ = writeln!(out, "  dropped: {}", made.dropped.join(dot));
    }
    if !made.left_out.is_empty() {
        let line = format!("left out: {}", made.left_out.join(dot));
        let _ = writeln!(out, "{}", wrap_clauses("  ", 4, &line, width));
    }
    if made.merged > 0 {
        let merged = counted(made.merged, "duplicate", "duplicates");
        let _ = writeln!(out, "  merged: {merged}, summed into their pairs");
    }
    for note in &made.notes {
        let _ = writeln!(out, "{}", wrap_clauses("  ", 4, note, width));
    }
    if let Some(file) = &made.file {
        let _ = match surface {
            Surface::Command => {
                writeln!(out, "  next: {}", style.bold(&command("map", file, &[])))
            }
            Surface::Python => writeln!(
                out,
                "  reopen later: eg.open({})",
                serde_json::to_string(file).unwrap_or_default()
            ),
        };
    }
    if let Some(graph) = &made.map_of {
        let _ = writeln!(out, "{}", opens(graph, surface, style));
    }
    if let Some(command) = &made.read_again {
        let _ = writeln!(out, "  next: {}", style.bold(command));
    }
}
