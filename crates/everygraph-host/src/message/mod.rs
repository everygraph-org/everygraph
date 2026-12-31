// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Errors as both surfaces report them (`docs/ux-contract.md` § 6.1): what, why, the
//! ways forward on each surface, the further keys of the error document, and the state
//! things were left in; and the catalogue of the messages both surfaces give, each in
//! one place with its words on each surface: the engine's refusals among them, worded
//! from the data of their documents ([`refusal`]).

use serde_json::{Map, Value, json};

mod disk;
mod engine;
mod input;
mod map;
mod memory;
mod plan;
mod query;
mod tables;
mod warning;

pub use disk::{Estimate, NoRoom, Places, Shortage, Written, disk_full};
pub(crate) use disk::{may_not_grow, will_not_keep};
pub use engine::{
    PlainCopy, PythonCall, Refused, because, call_error, cannot, opening, refusal, refused,
    refused_call, refused_document, refused_read, threads_note, unsupported,
};
pub use input::{
    OtherName, busy, corrupt, internal, invalid_input, names_not_utf8, names_with_nul, no_files,
    no_format, no_node_type, no_order, nodes_of_text, not_converged, not_opened, one_text_column,
    output_exists, over_input, result_exists, several_in_file, several_nodes, tolerance,
    two_names_in_file, unkept, unknown_in_file, unknown_node, unreadable,
};
pub(crate) use map::phases_unkept;
pub use map::{
    map_halted, map_is_current, map_kept, map_not_read, more_than_a_line, no_map, no_map_there,
    older_map, serving,
};
pub use memory::{
    Counted, Shortfall, budget, budget_above_machine, memory_note, not_given, overrun, process,
};
pub(crate) use plan::{read_because, regime_because, work};
pub use query::{cut_at, cut_short, truncated, unknown_nodes};
pub(crate) use tables::on_one_line;
pub(crate) use warning::read_again;
pub use warning::{AtCounts, Warning, of_plan};

/// One way forward (M-2, M-5): what the command line shows, the same for Python, its
/// consequence (possibly empty), and the bytes it needs when that is known.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Way {
    /// An option alone, a whole command, or a phrase.
    pub command: String,
    /// The same for Python: a call, or a phrase.
    pub python: String,
    /// Its consequence.
    pub note: String,
    /// The budget it needs.
    pub needs_bytes: Option<u64>,
}

impl Way {
    /// A way that is a phrase, the same on both surfaces.
    #[must_use]
    pub fn phrase(text: &str, note: &str) -> Self {
        Self::new(text, text, note)
    }

    /// A way with its command-line and its Python forms.
    #[must_use]
    pub fn new(command: &str, python: &str, note: &str) -> Self {
        Self {
            command: command.to_owned(),
            python: python.to_owned(),
            note: note.to_owned(),
            needs_bytes: None,
        }
    }

    /// The same way, with the budget it needs.
    #[must_use]
    pub fn needs(self, bytes: u64) -> Self {
        Self {
            needs_bytes: Some(bytes),
            ..self
        }
    }

    /// The way that `document`, one of [`Self::document`], is.
    fn of(document: &Value) -> Self {
        let text = |key: &str| document[key].as_str().unwrap_or_default().to_owned();
        Self {
            command: text("command"),
            python: text("python"),
            note: text("note"),
            needs_bytes: document["needs_bytes"].as_u64(),
        }
    }

    fn document(&self) -> Value {
        let mut way = json!({"command": self.command, "python": self.python, "note": self.note});
        if let Some(bytes) = self.needs_bytes {
            way["needs_bytes"] = bytes.into();
        }
        way
    }
}

/// The last line of an error (M-1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LastLine {
    /// A new file was to be made: `Nothing was written.`
    Written,
    /// An existing file was involved: `Nothing was changed.`
    Changed,
    /// What was kept, and how to continue (C-8).
    Kept(String),
}

/// An error: its class (§ 6.1), what, why, the ways forward and the further keys of its
/// document.
#[derive(Clone, Debug)]
pub struct Message {
    /// The class: `InsufficientBudget`, `InvalidInput`, ….
    pub class: &'static str,
    /// One sentence of what.
    pub headline: String,
    /// Why, a line each.
    pub why: Vec<String>,
    /// The ways forward.
    pub ways: Vec<Way>,
    /// Further keys of the document (`path`, `holds`, `needs_bytes`, …).
    pub keys: Map<String, Value>,
}

impl Message {
    /// An error of `class` that says `headline`.
    #[must_use]
    pub fn new(class: &'static str, headline: impl Into<String>) -> Self {
        Self {
            class,
            headline: headline.into(),
            why: Vec::new(),
            ways: Vec::new(),
            keys: Map::new(),
        }
    }

    /// The lines that say why.
    #[must_use]
    pub fn why(mut self, why: Vec<String>) -> Self {
        self.why = why;
        self
    }

    /// The ways forward.
    #[must_use]
    pub fn ways(mut self, ways: Vec<Way>) -> Self {
        self.ways = ways;
        self
    }

    /// A further key of the document.
    #[must_use]
    pub fn key(mut self, name: &str, value: impl Into<Value>) -> Self {
        self.keys.insert(name.to_owned(), value.into());
        self
    }

    /// The message of a command whose budget only [`MEMORY_VARIABLE`] sets (`info`,
    /// `verify`): a way forward that types a budget types the variable.
    #[must_use]
    pub fn by_variable(mut self) -> Self {
        for way in &mut self.ways {
            if let Some(typed) = way.command.strip_prefix("--memory ") {
                way.command = format!("{MEMORY_VARIABLE}={typed}");
            }
        }
        self
    }

    /// The error document (M-5).
    #[must_use]
    pub fn document(&self) -> Value {
        let mut map = Map::new();
        map.insert("schema".into(), 1.into());
        map.insert("error".into(), self.class.into());
        map.insert("message".into(), self.headline.clone().into());
        if !self.why.is_empty() {
            map.insert("why".into(), self.why.join("\n").into());
        }
        map.extend(self.keys.clone());
        let ways: Vec<Value> = self.ways.iter().map(Way::document).collect();
        map.insert("ways_forward".into(), ways.into());
        map.entry("changed").or_insert(false.into());
        Value::Object(map)
    }
}

/// A call in Python, which a way forward writes again with one argument more:
/// `g.pagerank()` gives `g.pagerank(memory="6GB")`. Empty where the command line does not
/// know the call: its ways then have no Python form.
#[derive(Clone, Debug, Default)]
pub struct Call(pub String);

impl Call {
    /// The call with the argument `kw`, `name=value`, in the place of the one with that name
    /// or as its last.
    #[must_use]
    pub fn with(&self, kw: &str) -> String {
        let Some((head, mut arguments)) = self.arguments() else {
            return self.0.clone();
        };
        let name = &kw[..=kw.find('=').unwrap_or(kw.len() - 1)];
        match arguments.iter().position(|given| given.starts_with(name)) {
            Some(at) => arguments[at] = kw,
            None => arguments.push(kw),
        }
        format!("{head}({})", arguments.join(", "))
    }

    /// The text before the brackets of the last call, and its arguments: at a comma that is
    /// in no string and in no other bracket one ends.
    fn arguments(&self) -> Option<(&str, Vec<&str>)> {
        let inside = self.0.strip_suffix(')')?;
        let (mut depth, mut open) = (0_usize, 0);
        let mut starts = Vec::new();
        let mut chars = inside.char_indices();
        while let Some((at, c)) = chars.next() {
            match c {
                '"' | '\'' => {
                    while let Some((_, inner)) = chars.next().filter(|&(_, inner)| inner != c) {
                        if inner == '\\' {
                            chars.next();
                        }
                    }
                }
                '(' | '[' | '{' => {
                    if depth == 0 {
                        open = at;
                        starts = vec![at + 1];
                    }
                    depth += 1;
                }
                ')' | ']' | '}' => depth = depth.saturating_sub(1),
                ',' if depth == 1 => starts.push(at + 1),
                _ => {}
            }
        }
        let ends = (starts.iter().skip(1).map(|start| start - 1)).chain([inside.len()]);
        let arguments = (starts.iter().zip(ends))
            .map(|(&start, end)| inside[start..end].trim())
            .filter(|argument| !argument.is_empty())
            .collect();
        (!starts.is_empty()).then_some((&inside[..open], arguments))
    }
}

/// The variable that gives the process's budget (`docs/api-sketch.md` § 2.4).
pub const MEMORY_VARIABLE: &str = "EVERYGRAPH_MEMORY";

/// The class of an error document, as one of the classes of § 6.1.
fn class(name: &str) -> &'static str {
    const CLASSES: [&str; 11] = [
        "InsufficientBudget",
        "InsufficientDisk",
        "InvalidInput",
        "InvalidExpression",
        "UnknownNode",
        "Unsupported",
        "OutputExists",
        "CorruptFile",
        "IoError",
        "UsageError",
        "EverygraphError",
    ];
    CLASSES
        .into_iter()
        .find(|&c| c == name)
        .unwrap_or("EverygraphError")
}
