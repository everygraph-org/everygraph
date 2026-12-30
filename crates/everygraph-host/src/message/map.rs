// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The messages of a map: a phase that did not end, what the graph's file keeps of those before it,
//! and a file that cannot be shown.

use everygraph_core::ReadError;
use everygraph_engine::planner::Refusal;
use everygraph_map::egmap::{EgmapError, VERSION};
use serde_json::{Value, json};

use super::engine::{apart, refusal, refused};
use super::input::other_version;
use super::memory::{budget_way, for_a_step};
use super::{Call, Message, PythonCall, Refused, Warning, Way};
use crate::phases::{Halted, Phase, Short, Why};
use crate::render::{Surface, base_name, opens};
use crate::text::{Style, command, printable, python_string, size};

/// `phase` as the refusal of its work names it: `layout, the third phase of the map,`.
fn subject(phase: Phase) -> String {
    let nth = match phase {
        Phase::Communities => "first",
        Phase::Hierarchy => "second",
        Phase::Layout => "third",
        Phase::Tiles => "last",
    };
    format!("{}, the {nth} phase of the map,", phase.name())
}

/// The map of `graph` that has no memory or no disk for its next phase, on a machine of `machine`
/// bytes of memory; `call` is the call of its ways forward in Python. `None` where what stopped it
/// is not of a map, and has a message of its own.
#[must_use]
pub fn map_halted(
    halted: &Halted,
    graph: &str,
    machine: Option<u64>,
    call: &Call,
) -> Option<Message> {
    let message = match &halted.why {
        Why::Refused(r) => refused_call(r, halted, graph, call),
        Why::Short(short) => too_short(short, halted.phase, machine, call),
        Why::Full { path, needs } => full(&path.display().to_string(), *needs),
        _ => return None,
    };
    let step = halted.phase.map_or("opening", Phase::name);
    let message = message.key("operation", "map").key("step", step);
    let kept: Vec<&str> = halted.kept.iter().map(|phase| phase.name()).collect();
    Some(match kept.is_empty() {
        true => message,
        false => message
            .key("when", "checkpoint")
            .key("kept", json!({"phases": kept, "path": graph})),
    })
}

/// The refusal `r` of the call of a phase, in the name of the map, whose later phases may need more.
fn refused_call(r: &Refusal, halted: &Halted, graph: &str, call: &Call) -> Message {
    let mut engine: Value = serde_json::from_str(&r.to_json()).expect("a refusal document is JSON");
    let operation = halted.phase.map_or_else(|| "the map".to_owned(), subject);
    engine["operation"] = operation.into();
    let document = refusal(&engine, PythonCall::Written(&call.0));
    let words = Refused {
        document: &document,
        operation: "map",
        graph,
    };
    let mut message = refused(Surface::Command, &words);
    if message.class == "InsufficientBudget" {
        if !halted.kept.is_empty() {
            message.headline = TO_GO_ON.to_owned();
        }
        // The larger budgets come first; a smaller one says already that it may not do.
        if let Some(way) = message.ways.first_mut().filter(|w| w.needs_bytes.is_some()) {
            way.note += "; a later phase may need more";
        }
    }
    message
}

const TO_GO_ON: &str = "Not enough memory to go on.";

/// A `phase` that counted what it needs, or was stopped by the ledger where it cannot count it.
fn too_short(short: &Short, phase: Option<Phase>, machine: Option<u64>, call: &Call) -> Message {
    let subject = phase.map_or_else(|| "the map".to_owned(), subject);
    let (needs, budget) = apart(short.needs, short.budget);
    let (needs, note) = if short.exact {
        let of = phase.map_or("it", Phase::name);
        let later = match phase {
            Some(Phase::Tiles) => "",
            _ => "; a later phase may need more",
        };
        let note = format!("the smallest budget that works for {of}{later}");
        (format!("needs {needs} on 1 thread"), note)
    } else {
        (
            format!("needs at least {needs}: how much in all is not known before it ends"),
            "at least this; it may need more".to_owned(),
        )
    };
    let smallest = short.exact.then_some(short.needs);
    let budgets = match short.exact {
        true => [short.needs; 2],
        false => for_a_step(short.needs),
    };
    let way = budget_way(short.needs, budgets, machine, (call, &note));
    Message::new("InsufficientBudget", TO_GO_ON)
        .why(vec![format!("{subject} {needs}. The budget is {budget}.")])
        .ways(vec![way])
        .key("needs_bytes", short.needs)
        .key("budget_bytes", short.budget)
        .key("smallest_budget_bytes", smallest)
        .key("when", "checkpoint")
}

/// The disk of the file `path` has no room: `needs` is what it takes at least and what is free,
/// where that was known before.
fn full(path: &str, needs: Option<(u64, u64)>) -> Message {
    let file = base_name(path);
    let message =
        Message::new("InsufficientDisk", "Not enough disk space to go on.").key("path", path);
    let Some((needs, free)) = needs else {
        return message
            .why(vec![format!("The disk of {file} has no room left for it.")])
            .ways(vec![Way::phrase("free space there", "to go on from here")]);
    };
    let (least, room) = apart(needs, free);
    let more = size(needs.saturating_sub(free));
    message
        .why(vec![format!(
            "{file} takes at least {least}, and {room} are free on its disk."
        )])
        .ways(vec![Way::phrase(
            &format!("free {more} there"),
            "to go on from here",
        )])
        .key("needs_bytes", needs)
        .key("available_bytes", free)
}

/// The last line of a map that did not end (C-8): the phases that `graph` keeps, and how to go on
/// from them on `surface`; `None` where it keeps none.
#[must_use]
pub fn map_kept(halted: &Halted, graph: &str, surface: Surface) -> Option<String> {
    if halted.kept.is_empty() {
        return None;
    }
    let kept: Vec<&str> = halted.kept.iter().map(|phase| phase.name()).collect();
    let again = match surface {
        Surface::Command => "run the same command again",
        Surface::Python => "make the same call again",
    };
    let then = match &halted.why {
        Why::Refused(_) | Why::Short(_) => format!("{again} with more memory"),
        Why::Full { .. } => format!("once there is room, {again}"),
        _ => again.to_owned(),
    };
    Some(format!(
        "Kept {} in {}: {then}.",
        kept.join(", "),
        base_name(graph)
    ))
}

/// The phases of a map of `graph` are not kept: its file cannot be written.
#[must_use]
pub fn phases_unkept(graph: &str) -> Warning {
    let graph = printable(base_name(graph));
    Warning {
        code: "read-only",
        message: format!("The phases will not be kept in {graph}: the file cannot be written."),
        ..Warning::default()
    }
}

/// What a server of a map at `url`, on `port`, says at its start: where it is, and for whom. `opened`
/// says whether a browser shows it; `None` where none was asked for. Who has the address can read the
/// map, so it is in no other text.
#[must_use]
pub fn serving(url: &str, port: u16, opened: Option<bool>) -> String {
    let who = "For this computer only, and who has this address.";
    let then = match opened {
        None => String::new(),
        Some(true) => " Opening your browser.".to_owned(),
        Some(false) => format!(
            "\nNo browser opened here: open the address in one. From another computer, first:\n  \
             ssh -L {port}:127.0.0.1:{port} THIS_COMPUTER"
        ),
    };
    format!("Serving on {url}\n{who}{then}\n")
}

/// The map of `graph` that is served was made from the graph as it was before.
#[must_use]
pub fn older_map(graph: &str) -> String {
    format!(
        "The map was built before the last change to {}; to build it again:\n  {}\n",
        printable(base_name(graph)),
        command("map", graph, &[])
    )
}

/// The map at `map` is of the graph file `graph` as it is: nothing was built.
#[must_use]
pub fn map_is_current(map: &str, graph: &str, surface: Surface, style: Style) -> String {
    let [map, of] = [map, graph].map(|path| printable(base_name(path)));
    let opens = opens(graph, surface, style);
    format!("{map} is up to date with {of}: nothing was built.\n{opens}\n")
}

/// The graph file `graph` that has no map beside it, at `map`.
#[must_use]
pub fn no_map(graph: &str, map: &str) -> Message {
    let build = command("map", graph, &[]);
    let python = "g.map()";
    let headline = format!("{} has no map yet.", printable(graph));
    Message::new("IoError", headline)
        .key("path", map)
        .ways(vec![Way::new(
            &build,
            python,
            "builds it: communities, layout, tiles",
        )])
}

/// The file at `path` that `open` cannot show, as `e` says: it is no map, or a damaged one, or that of
/// another version. `graph` is the file of its graph, where that is known. `None` for an error of the
/// system or of the budget, which has a message of its own.
#[must_use]
pub fn map_not_read(path: &str, graph: Option<&str>, e: &EgmapError) -> Option<Message> {
    let build = |options: &[&str]| {
        let command = graph.map_or_else(
            || "everygraph map GRAPH".to_owned(),
            |graph| command("map", graph, options),
        );
        Way::new(&command, "g.map()", "builds it again")
    };
    let (headline, way) = match (e, graph) {
        (EgmapError::OtherVersion(found), _) => {
            let reads = format!("{}.{}", VERSION[0], VERSION[1]);
            let before = version(found) < Some(VERSION);
            let message = other_version(path, before, (found, &reads), build(&[]));
            return Some(message);
        }
        (EgmapError::Foreign(_), None) => (
            format!("{path} is not a graph file or a map."),
            Way::new(
                &command("ingest", path, &[]),
                &format!("eg.read({})", python_string(path)),
                "reads it as a table of edges",
            ),
        ),
        (EgmapError::Foreign(_), Some(_)) => {
            let way = build(&["--overwrite"]);
            (format!("{path} is not a map."), way)
        }
        (EgmapError::Malformed(what), _) => (format!("{path} is damaged: {what}."), build(&[])),
        (EgmapError::Read(e @ ReadError::OutOfBounds { .. }), _) => {
            (format!("{path} is damaged: {e}."), build(&[]))
        }
        _ => return None,
    };
    let message = Message::new("CorruptFile", printable(&headline)).key("path", path);
    Some(message.ways(vec![way]))
}

/// The numbers of the format `found`, as a map of another version names it.
fn version(found: &str) -> Option<[u16; 2]> {
    let (major, minor) = found.split_once('.')?;
    Some([major.parse().ok()?, minor.parse().ok()?])
}

/// The text of `option`, `--name`, `--description` or `--credit`, that has more than one line.
#[must_use]
pub fn more_than_a_line(option: &str) -> Message {
    let way = match option {
        "--name" => Way::new(
            "--description TEXT",
            "description=\"TEXT\"",
            "for a longer text; it is one line too",
        ),
        _ => Way::phrase("a text of one line", ""),
    };
    Message::new("UsageError", format!("{option} has more than one line.")).ways(vec![way])
}

/// The file at `path`, in the way of a map: it is none.
#[must_use]
pub fn no_map_there(path: &str, call: &Call) -> Message {
    let headline = format!("{} exists and is no map.", printable(path));
    Message::new("OutputExists", headline)
        .key("path", path)
        .key("holds", "not ours")
        .ways(vec![Way::new(
            "--overwrite",
            &call.with("overwrite=True"),
            "replace the file",
        )])
}
