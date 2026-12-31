// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The tables that a file may be, in the words of both surfaces: the options of the call that reads
//! one, and what is true of the file then. The reader of the file finds them, each with the call that
//! it tried ([`everygraph_ingest::text::Reading`]).

use everygraph_ingest::text::{
    self as file, Claim, ColumnNames, Delimiter, Edit, NoEnd, Open, Question,
};

use super::{Way, input};
use crate::build::{Asked, column_option, text_option, types_option};
use crate::reading::{direction_option, header_option};
use crate::render::Surface;
use crate::text::{WIDTH, count, counted, cut, printable};

/// An option as Python takes it, and as the command does.
type Written = (String, String);

/// The options that `call` adds to those that were `asked` for, or puts in their place.
pub(super) fn options(asked: &Asked, call: &file::Call) -> Vec<Written> {
    let both = |of: fn(bool, Surface) -> &'static str, is: bool| {
        [Surface::Python, Surface::Command].map(|surface| of(is, surface).to_owned())
    };
    let column = |name: &str, column: &Option<String>| Some(column_option(name, column.as_ref()?));
    let [source, target] = &call.ends;
    let of_types = |at: usize| call.types.as_ref().map(|types| types[at].clone());
    let directed = call.directed.filter(|_| asked.directed.is_none());
    [
        (call.skip_lines).map(|n| (format!("skip_lines={n}"), format!("--skip-lines {n}"))),
        (call.delimiter.and_then(file::Delimiter::name))
            .map(|mark| text_option("separator", &mark)),
        call.header.map(|is| both(header_option, is).into()),
        column("source", source),
        column("target", target),
        column("weight", &call.weight),
        column("time", &call.time),
        column("source_type", &of_types(0)),
        column("target_type", &of_types(1)),
        call.node_types.as_ref().map(types_option),
        (call.comments == Some(false))
            .then(|| ("comments=False".to_owned(), "--no-comments".to_owned())),
        (call.ids).map(|ids| text_option("ids", ids.name())),
        (call.skip_invalid).then(|| ("skip_invalid=True".to_owned(), "--skip-invalid".to_owned())),
        directed.map(|is| both(direction_option, is).into()),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// The options that `call` adds, on one line for each surface.
pub(crate) fn on_one_line(asked: &Asked, call: &file::Call) -> Written {
    let (python, command): (Vec<_>, Vec<_>) = options(asked, call).into_iter().unzip();
    (python.join(", "), command.join(" "))
}

/// The way that reads a file by the `call`, where the `note` holds.
pub(super) fn way(asked: &Asked, call: &file::Call, note: &str) -> Way {
    let (_, command) = on_one_line(asked, call);
    let mut then = asked.clone();
    then.text = call.on(&asked.text);
    then.directed = asked.directed.or(call.directed);
    Way::new(&command, &then.again(), note)
}

/// The way of each of `readings`, whose columns have these `names`, or none.
pub(super) fn ways(asked: &Asked, readings: &[file::Reading], names: &ColumnNames) -> Vec<Way> {
    let way = |reading: &file::Reading| way(asked, &reading.call, &condition(reading, names));
    readings.iter().map(way).collect()
}

/// The ways of the `edits` of a file.
pub(super) fn edits(asked: &Asked, edits: &[(Edit, file::Call)]) -> impl Iterator<Item = Way> {
    edits.iter().map(|(edit, call)| after(asked, edit, call))
}

/// The way that names the two ends, where so many `more` tables have no way of their own.
pub(super) fn name_ends(more: usize) -> Way {
    input::name_ends(&of_more(more))
}

fn of_more(more: usize) -> String {
    match more {
        0 => String::new(),
        1 => "for one more table".to_owned(),
        n => format!("for one of {n} more tables"),
    }
}

/// The ways of a question that a file leaves `open`, a text or one in Parquet: the changes of the file,
/// then its tables.
pub(super) fn of_open(asked: &Asked, open: &Open, is_text: bool) -> Vec<Way> {
    let edits = edits(asked, &open.edits);
    let tables = ways(asked, &open.readings, &open.names);
    let last = match &open.question {
        Question::Separator(_) => (tables.is_empty() || open.more > 0).then(|| {
            Way::new(
                "--separator MARK",
                "separator=\"MARK\"",
                "the mark between its columns",
            )
        }),
        Question::Title { .. } if tables.is_empty() => {
            Some(Way::phrase("remove the lines above the table", ""))
        }
        Question::Title { .. } => (open.more > 0).then(|| name_ends(open.more)),
        Question::Short { .. } => Some(input::place_ends(&of_more(open.more))),
        _ => Some(name_ends(open.more)),
    };
    // pandas writes the numbers of the rows in a first column without a name.
    let passes_first = |reading: &file::Reading| {
        reading.counts_on.iter().any(|claim| match claim {
            Claim::NamesRows { has_cell } => *has_cell,
            Claim::Nodes { without, .. } => without.contains(&0),
            _ => false,
        })
    };
    let index =
        (is_text && open.question == Question::NoName && open.readings.iter().any(passes_first))
            .then(|| {
                let note = "in pandas, when it writes the file";
                Way::phrase("df.to_csv(path, index=False)", note)
            });
    // What reads the file once its cells are other ones: integers that lack one, as pandas writes
    // them, have nodes.
    let of_cells = match &open.question {
        Question::End {
            column,
            sign: NoEnd::Type(of),
        } if of == "DOUBLE" => Some(input::as_integers(column)),
        // Some of the cells have quotes: no one mark makes two of each.
        Question::End {
            sign: NoEnd::Arrow { in_cell: true, .. },
            ..
        } if open.edits.is_empty() => Some(Way::phrase(
            "write the two nodes of each edge in two columns",
            "",
        )),
        _ => None,
    };
    (edits.chain(tables))
        .chain(index)
        .chain(last)
        .chain(of_cells)
        .collect()
}

/// What is true of the file where the table `reading` is the right one, and what its call leaves out or
/// asks then. What the file says by itself is no condition.
fn condition(reading: &file::Reading, names: &ColumnNames) -> String {
    let left_out = reading.leaves_out.map(|rows| left_out(rows, "the first"));
    let form = (reading.asks_form).then(|| "the form of its numbers or times is asked then".into());
    let is_of_name = |claim: &&Claim| matches!(claim, Claim::OneOfName { .. });
    let (columns, counts_on): (Vec<_>, Vec<_>) = reading.counts_on.iter().partition(is_of_name);
    let counts_on = Some(claims(&counts_on, names)).filter(|claims| !claims.is_empty());
    let columns = columns.into_iter().map(|claim| said(claim, names));
    let all: Vec<String> = (counts_on.into_iter())
        .chain(columns)
        .chain(left_out)
        .chain(form)
        .collect();
    all.join("; ")
}

/// What a call leaves out that passes over the rows that are not valid: `the first` rows, or `the` rows
/// of the file, are so many that are and that are not.
pub(super) fn left_out([valid, invalid]: [u64; 2], the: &str) -> String {
    let are = if invalid == 1 { "is" } else { "are" };
    let rows = counted(valid + invalid, "row", "rows");
    if valid == 0 {
        return format!("{the} {rows} have no edge, and are left out");
    }
    let what = count(invalid);
    format!("{what} of {the} {rows} {are} not valid, and left out")
}

/// The claims `counts_on` of a file whose columns have these `names`.
fn claims(counts_on: &[&Claim], names: &ColumnNames) -> String {
    match counts_on {
        [] => String::new(),
        [one] if matches!(one, Claim::Columns(..) | Claim::StartsAt(_)) => said(one, names),
        all => {
            let all: Vec<_> = all.iter().map(|claim| said(claim, names)).collect();
            format!("if {}", all.join(" and "))
        }
    }
}

/// The words of a `claim` of a file whose columns have these `names`.
fn said(claim: &Claim, names: &ColumnNames) -> String {
    let called = |at: usize| names.get(at).map(printable);
    match claim {
        Claim::NamesRows { has_cell: false } => "the first field of each row is its name".into(),
        Claim::NamesRows { has_cell: true } => "column 1 numbers or names the rows".into(),
        Claim::LastHasNoName => "the last column has no name".into(),
        Claim::TitleOrNoName => "it is a title, or the last column has no name".into(),
        Claim::Nodes { with, without } => {
            let none = if with.is_empty() { "no nodes" } else { "none" };
            let have = [
                input::have(with, called, "nodes"),
                input::have(without, called, none),
            ];
            have.into_iter().flatten().collect::<Vec<_>>().join(" and ")
        }
        Claim::Columns(names, columns) => {
            let columns = counted(*columns as u64, "column", "columns");
            match names[..] {
                [] => columns,
                _ => {
                    let named = format!("{columns}: {}", names.join(" | "));
                    cut(&printable(&named), WIDTH - 31)
                }
            }
        }
        Claim::Mark(Delimiter::Whitespace) => "blanks separate its columns".into(),
        Claim::Mark(mark) => {
            format!("{} separates its columns", mark.name().unwrap_or_default())
        }
        Claim::StartsAt(line) => format!("its table starts on line {line}"),
        Claim::TitleAbove(2) => "line 1 is a title".into(),
        Claim::TitleAbove(line) => format!("the lines above line {line} are a title"),
        Claim::IsHeader(line) => format!("line {line} names the columns"),
        Claim::IsEdge(line) => format!("line {line} is an edge"),
        Claim::OneOfName {
            column,
            which,
            name,
        } => {
            let which = ["first", "second"].get(*which).unwrap_or(&"third");
            let name = cut(&printable(name), 40);
            format!("column {} is the {which} named {name}", column + 1)
        }
    }
}

/// The way that changes the file by the `edit`, as in `Anna Rossi -> Bruno Verdi`, and gives the
/// options of the `call` that reads it then. The words are few, so that the options are on their
/// line.
fn after(asked: &Asked, edit: &Edit, call: &file::Call) -> Way {
    let named = |mark: u8| match mark {
        b'\t' => "a tab".to_owned(),
        _ => format!("'{}'", char::from(mark)),
    };
    let two_names = "if only the two names are around it";
    let (change, note) = match edit {
        Edit::InPlaceOfArrow(mark) => {
            let note = match mark {
                b' ' => "if no name has a blank",
                _ => two_names,
            };
            (
                format!("write {} for each arrow", named(*mark)),
                note.to_owned(),
            )
        }
        Edit::CutCells { arrow, mark } => {
            let mark = match mark {
                b'\t' => "\\t".to_owned(),
                _ => char::from(*mark).to_string(),
            };
            (
                format!("write '\"{mark}\"' for each '{}'", printable(arrow)),
                two_names.to_owned(),
            )
        }
        Edit::TakeOff(mark, at) => (
            format!("take the {} off", named(*mark)),
            format!("after each value of column {}", at + 1),
        ),
    };
    let (python, command) = on_one_line(asked, call);
    let with = |options: String| match options.is_empty() {
        true => change.clone(),
        false => format!("{change}: {options}"),
    };
    Way::new(&with(command), &with(python), &note)
}

/// What a call must say so that these are the source and the target.
pub(super) fn with_ends(ends: [String; 2]) -> file::Call {
    file::Call {
        ends: ends.map(Some),
        ..file::Call::default()
    }
}
