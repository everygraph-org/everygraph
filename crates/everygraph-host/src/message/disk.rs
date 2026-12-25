// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The messages of a disk: an output that has no room, and a result that its graph's file
//! cannot take.

use serde_json::Value;

use super::engine::{apart, figure};
use super::{Message, Way};
use crate::render::base_name;
use crate::text::{rough_size, size, size_up};

/// The output `path` of `step`, which takes up to `needs` bytes, does not fit the `free`
/// bytes of its disk (P-5).
#[must_use]
pub fn no_room(step: &str, path: &str, needs: u64, free: u64) -> Message {
    let (most, free_words) = match (size_up(needs), size(free)) {
        (most, room) if most == room => apart(needs, free),
        words => words,
    };
    Message::new("InsufficientDisk", "Not enough disk space for this step.")
        .why(vec![format!(
            "{} takes up to {most}, and {free_words} are free on its disk.",
            base_name(path)
        )])
        .ways(vec![Way::new(
            "--out FILE",
            "",
            &format!("a file on a disk with {} free", size_up(needs)),
        )])
        .key("step", step)
        .key("needs_bytes", needs)
        .key("available_bytes", free)
        .key("path", path)
}

/// The one line that says, before the work, that the run of the plan document `doc` cannot
/// keep its result in its graph's file (`output.unkept`; U4 of
/// `design/preview/first-use.md`); `None` when it keeps it or has none to keep.
pub(crate) fn will_not_keep(doc: &Value) -> Option<String> {
    let unkept = doc["output"].get("unkept")?;
    let file = base_name(doc["graph"]["path"].as_str().unwrap_or_default());
    let why = if unkept["code"] == "read_only" {
        "the file cannot be written".to_owned()
    } else {
        let [needs, free] = [&unkept["needs_bytes"], &doc["output"]["free_bytes"]].map(figure);
        let (needs, free) = match (rough_size(needs), rough_size(free)) {
            (most, room) if most == room => apart(needs, free),
            words => words,
        };
        format!("it needs {needs}, and {free} are free")
    };
    Some(format!("The result will not be kept in {file}: {why}."))
}
