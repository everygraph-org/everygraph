// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a table may be: one [`Reading`] for each answer, with the call that asks for it and what is
//! true of the file then. A note, a refusal and an option all come from it, and a surface only puts
//! it into words.

use crate::text::{ColumnNames, Delimiter, FirstLine, Header, IdType, OnInvalid, TextOptions};

/// How a first column without a name names the rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowNames {
    /// By whole numbers that count by one from 0 or 1.
    Numbers,
    /// By words, or by other numbers.
    Words,
}

/// What a call says so that the input is one table: each is an option beside those that the call
/// has, or in the place of one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Call {
    /// The lines that are passed over.
    pub skip_lines: Option<u64>,
    /// The separator.
    pub delimiter: Option<Delimiter>,
    /// Whether the first line names the columns.
    pub header: Option<bool>,
    /// Whether the lines that start with `#` or `%` are comments.
    pub comments: Option<bool>,
    /// The source and the target, by their names or by their places from 1.
    pub ends: [Option<String>; 2],
    /// The weight.
    pub weight: Option<String>,
    /// The time.
    pub time: Option<String>,
    /// The columns of the types of the two ends.
    pub types: Option<[String; 2]>,
    /// The types of node of the two ends, in their order.
    pub node_types: Option<[String; 2]>,
    /// The type of the identifiers: text, where an end has only words for no value, which are its
    /// nodes then.
    pub ids: Option<IdType>,
    /// Whether the rows that are not valid are left out.
    pub skip_invalid: bool,
    /// The direction, where the input does not say it when it is read so.
    pub directed: Option<bool>,
}

impl Call {
    /// The options `given`, with what this call says. The direction is no option of a reader.
    #[must_use]
    pub fn on(&self, given: &TextOptions) -> TextOptions {
        let mut options = given.clone();
        let [source, target] = &self.ends;
        let columns = [
            (&mut options.source, source),
            (&mut options.target, target),
            (&mut options.weight, &self.weight),
            (&mut options.time, &self.time),
        ];
        for (option, said) in columns {
            if said.is_some() {
                option.clone_from(said);
            }
        }
        if self.types.is_some() {
            options.types.clone_from(&self.types);
        }
        if self.node_types.is_some() {
            options.node_types.clone_from(&self.node_types);
        }
        options.skip_lines = self.skip_lines.unwrap_or(given.skip_lines);
        options.delimiter = self.delimiter.unwrap_or(given.delimiter);
        options.comments = self.comments.unwrap_or(given.comments);
        options.ids = self.ids.unwrap_or(given.ids);
        if self.skip_invalid {
            options.on_invalid = OnInvalid::Skip;
        }
        options.header = match self.header {
            None => given.header,
            Some(true) => Header::Present,
            Some(false) => Header::Absent,
        };
        options
    }

    /// This call, which asks for the column at `position`, from 1, by the parameter `option` of a read,
    /// beside the options `given`; `None` where it has no such.
    #[must_use]
    pub fn asking(&self, given: &TextOptions, option: &str, position: usize) -> Option<Self> {
        let mut call = self.clone();
        let place = position.to_string();
        match option {
            "source" => call.ends[0] = Some(place),
            "target" => call.ends[1] = Some(place),
            "weight" => call.weight = Some(place),
            "time" => call.time = Some(place),
            "source_type" | "target_type" => {
                let mut types = call.types.or_else(|| given.types.clone())?;
                types[usize::from(option == "target_type")] = place;
                call.types = Some(types);
            }
            _ => return None,
        }
        Some(call)
    }

    /// What this call says, and what `other` says where it says nothing.
    #[must_use]
    pub(super) fn or(self, other: &Self) -> Self {
        let [source, target] = self.ends;
        let [of_source, of_target] = &other.ends;
        Self {
            skip_lines: self.skip_lines.or(other.skip_lines),
            delimiter: self.delimiter.or(other.delimiter),
            header: self.header.or(other.header),
            comments: self.comments.or(other.comments),
            ends: [
                source.or_else(|| of_source.clone()),
                target.or_else(|| of_target.clone()),
            ],
            weight: self.weight.or_else(|| other.weight.clone()),
            time: self.time.or_else(|| other.time.clone()),
            types: self.types.or_else(|| other.types.clone()),
            node_types: self.node_types.or_else(|| other.node_types.clone()),
            ids: self.ids.or(other.ids),
            skip_invalid: self.skip_invalid || other.skip_invalid,
            directed: self.directed.or(other.directed),
        }
    }
}

/// What is true of an input that is one table, where its bytes may be another too. A column is at
/// its place from 0. Of more than one claim the first says which table it is, by its mark or its
/// first line, and the others what this has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Claim {
    /// The first field of each row is its name: the first line has none for it. Or the first
    /// column, which has no name, numbers or names the rows (`has_cell`).
    NamesRows {
        /// Whether the first line has a cell for it.
        has_cell: bool,
    },
    /// The last column has no name.
    LastHasNoName,
    /// The first line is a title, or the last column has no name: the graph is the same.
    TitleOrNoName,
    /// These columns have nodes, and those have none.
    Nodes {
        /// Those that have.
        with: Vec<usize>,
        /// Those that have none.
        without: Vec<usize>,
    },
    /// The table has so many columns, the first of them with these names, by the mark that the call
    /// asks for.
    Columns(Vec<String>, usize),
    /// This mark separates its columns.
    Mark(Delimiter),
    /// The table starts on this line, from 1.
    StartsAt(u64),
    /// The lines above this one, from 1, are a title, though one of them has the form of a row.
    TitleAbove(u64),
    /// The first line of the table, this one from 1, names its columns.
    IsHeader(u64),
    /// It is an edge.
    IsEdge(u64),
    /// More than one column has the name that is looked for, and the call asks for this one. It comes
    /// after what says which table it is.
    OneOfName {
        /// The column.
        column: usize,
        /// Which one of those with the name it is, from 0.
        which: usize,
        /// The name.
        name: String,
    },
}

impl Claim {
    /// What is true of the columns in question, where those `with` nodes are ends and those
    /// `without` are none. A first column that `is_blank` and is the only one without names the rows.
    pub(crate) fn of_nodes(
        with: &[usize],
        without: &[usize],
        is_blank: impl Fn(usize) -> bool,
    ) -> Self {
        if with.is_empty() && without == [0] && is_blank(0) {
            return Self::NamesRows { has_cell: true };
        }
        Self::Nodes {
            with: with.to_vec(),
            without: without.to_vec(),
        }
    }
}

/// A table that an input may be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reading {
    /// What a call has to say to get it: opened so, the input is this table and no other.
    pub call: Call,
    /// The places of the source and the target.
    pub ends: [usize; 2],
    /// What it counts on: it is the right table where all of these are true.
    pub counts_on: Vec<Claim>,
    /// The first rows that are valid and those that are not, where the call leaves these out; `None`
    /// where all are valid.
    pub leaves_out: Option<[u64; 2]>,
    /// Whether the text does not say the form of its numbers or its times: the call is then asked for
    /// it.
    pub asks_form: bool,
}

/// The sign that a column is no end of the edges.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoEnd {
    /// It has no name, and is in no form of a column that is passed over.
    Blank,
    /// Its name, such as `id`, `rating` or `date`.
    Name,
    /// Its values are numbers with a fraction, dates, or marks alone: the first of them.
    Value(String),
    /// Each row has this arrow between the two nodes of an edge, or in the cell of both.
    Arrow {
        /// The arrow.
        text: String,
        /// Whether the arrows of the rows point in more than one direction.
        is_mixed: bool,
        /// Whether it is in the cell of both nodes.
        in_cell: bool,
    },
    /// No identifier has its type in Parquet, which is this one.
    Type(String),
}

/// A change of the file after which a call reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit {
    /// This byte is written in the place of each arrow.
    InPlaceOfArrow(u8),
    /// Each cell between quotes is two, with the mark between them: `"anna","bruno"` for
    /// `"anna -> bruno"`.
    CutCells {
        /// The arrow, with the blanks around it.
        arrow: String,
        /// The mark.
        mark: u8,
    },
    /// This mark is taken off after each value of this column, at its place from 0.
    TakeOff(u8, usize),
}

/// What an input leaves open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Question {
    /// Each of these marks can separate its columns.
    Separator(Vec<Delimiter>),
    /// The first line names few of its columns, and another every one: a title is above the table.
    Title {
        /// The columns that the first line names.
        named: usize,
        /// The columns.
        columns: usize,
        /// The line that names them all, from 1.
        line: u64,
    },
    /// The first line has one name fewer than each row has fields.
    Short {
        /// The names.
        names: usize,
    },
    /// A column has no name.
    NoName,
    /// So many columns have no name, or seldom have nodes: too many for an option each.
    TooMany(usize),
    /// This column is an end only by its place, and may be none, for this sign.
    End {
        /// Its name, or its place where it has none.
        column: String,
        /// The sign.
        sign: NoEnd,
    },
}

/// The tables that an input may be by a call or a change.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tables {
    /// The first of those that it is by a call.
    pub readings: Vec<Reading>,
    /// How many more there are.
    pub more: usize,
    /// The changes of the file, each with the call that reads it then.
    pub edits: Vec<(Edit, Call)>,
}

impl Tables {
    /// Those of which so many are shown as a refusal has room for.
    pub(super) fn shown(mut self) -> Self {
        self.more += self.readings.len().saturating_sub(SHOWN);
        self.readings.truncate(SHOWN);
        self
    }
}

/// What the first line of a table was taken for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Top {
    /// The line, from 1.
    pub line: u64,
    /// Whether it names the columns.
    pub is_header: bool,
    /// How that is known.
    pub known: FirstLine,
}

/// A question that an input leaves open, and the tables that it may be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Open {
    /// The question.
    pub question: Question,
    /// The first of the tables, those that have most of the names first.
    pub readings: Vec<Reading>,
    /// How many more there are, that are not among the `readings`.
    pub more: usize,
    /// The changes of the file, each with the call that reads it then.
    pub edits: Vec<(Edit, Call)>,
    /// The names of the columns that the readings count on, where each has one.
    pub names: ColumnNames,
    /// The first line of the table; `None` where that is a part of the question.
    pub top: Option<Top>,
}

impl Open {
    /// Whether nothing that it says reads the input.
    pub(super) fn has_no_table(&self) -> bool {
        self.readings.is_empty() && self.edits.is_empty()
    }
}

/// The most tables of which a refusal has the options.
pub(crate) const SHOWN: usize = 4;
