// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The messages of a disk: files that have no room, and a result that its graph's file cannot
//! take.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::{fmt, io};

use serde_json::Value;

use super::engine::{PythonCall, apart, figure};
use super::{Message, Warning, Way};
use crate::render::base_name;
use crate::text::{rough_size, size, size_up};

/// How well a figure of a [`Shortage`] is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Known {
    /// No fewer bytes.
    AtLeast,
    /// No more bytes.
    UpTo,
    /// About so many bytes: a guess.
    About,
    /// So many bytes of scratch, counted, and no fewer of a file.
    Counted,
}

impl Known {
    fn words(self) -> &'static str {
        match self {
            Self::AtLeast | Self::Counted => "at least",
            Self::UpTo => "up to",
            Self::About => "about",
        }
    }
}

/// Files that a step writes, on one disk that has no room for them (P-5): scratch, a file that it
/// makes, or both.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shortage {
    /// The folder of the scratch, and its bytes.
    pub scratch: Option<(PathBuf, u64)>,
    /// The file that is made, and its bytes.
    pub file: Option<(PathBuf, u64)>,
    /// The most bytes that they have at once.
    pub needs: u64,
    /// The free bytes of the disk.
    pub free: u64,
    /// How well their bytes are known.
    pub known: Known,
}

impl Shortage {
    /// Of the file at `path`, of `needs` bytes, on a disk with `free` bytes; `None` where it fits.
    #[must_use]
    pub fn of_file(path: &Path, needs: u64, free: u64, known: Known) -> Option<Self> {
        (needs > free).then(|| Self {
            scratch: None,
            file: Some((path.to_path_buf(), needs)),
            needs,
            free,
            known,
        })
    }

    /// Of `needs` bytes of scratch in `folder`, on a disk with `free` bytes; `None` where they fit.
    #[must_use]
    pub fn of_scratch(folder: &Path, needs: u64, free: u64, known: Known) -> Option<Self> {
        (needs > free).then(|| Self {
            scratch: Some((folder.to_path_buf(), needs)),
            file: None,
            needs,
            free,
            known,
        })
    }

    /// What the files of `step` take, and what their disk has: before the work, or, for a step
    /// that goes `on`, from there.
    fn why(&self, step: &str, on: bool) -> String {
        let how = self.known.words();
        let words = |&(_, bytes): &(PathBuf, u64)| needed_and_free(bytes, self.free);
        let of_file = |file: &(PathBuf, u64), needed: &str| {
            let name = base_name(&file.0.display().to_string()).to_owned();
            format!("{name} takes {how} {needed}")
        };
        let of_scratch = |needed: &str| match (on, self.known) {
            (false, _) => format!("{step} writes {how} {needed} of scratch"),
            (true, Known::Counted) => {
                format!("{step} needs {needed} more of scratch, now counted exactly")
            }
            (true, _) => format!("{step} needs {how} {needed} more of scratch"),
        };
        match (&self.scratch, &self.file) {
            (Some(scratch), Some(file)) => {
                let (of_scratch, of_file) =
                    (of_scratch(&words(scratch).0), of_file(file, &words(file).0));
                let free = size(self.free);
                format!("{of_scratch}, and {of_file}. They are on one disk, with {free} free.")
            }
            (Some(scratch), None) => {
                let ((needed, free), folder) = (words(scratch), scratch.0.display());
                match on {
                    true => format!("{}, and {free} are free in {folder}.", of_scratch(&needed)),
                    false => format!(
                        "{} in {folder}, and {free} are free there.",
                        of_scratch(&needed)
                    ),
                }
            }
            (None, Some(file)) => {
                let (needed, free) = words(file);
                format!(
                    "{}, and {free} are free on its disk.",
                    of_file(file, &needed)
                )
            }
            (None, None) => String::new(),
        }
    }

    /// The error of `step`, with `ways`.
    fn message(&self, headline: &str, step: &str, on: bool, ways: Vec<Way>) -> Message {
        let place = self.scratch.as_ref().or(self.file.as_ref());
        let path = place.map(|(path, _)| path.display().to_string());
        Message::new("InsufficientDisk", headline)
            .why(vec![self.why(step, on)])
            .ways(ways)
            .key("step", step)
            .key("needs_bytes", self.needs)
            .key("available_bytes", self.free)
            .key("path", path)
    }

    /// The refusal of `step` before its work. `asked` is its call in Python, where it has one, with
    /// the argument that names the file.
    #[must_use]
    pub fn refusal(&self, step: &str, asked: Option<(PythonCall<'_>, &str)>) -> Message {
        let other = match (&self.scratch, &self.file) {
            (Some(_), Some(_)) => "another disk,",
            _ => "a disk",
        };
        let named = asked.map_or("out", |(_, file)| file);
        let way = |(option, argument, place): (&str, &str, &str), what: &str, bytes| {
            let python = asked.map(|(call, _)| call.with(&[format!("{argument}=\"{place}\"")]));
            let note = format!("{what} on {other} with {} free", size_up(bytes));
            Way::new(option, &python.unwrap_or_default(), &note)
        };
        let scratch = (self.scratch.as_ref())
            .map(|&(_, bytes)| way(("--temp-dir DIR", "temp_dir", "DIR"), "a directory", bytes));
        let file = (self.file.as_ref())
            .map(|&(_, bytes)| way(("--out FILE", named, "FILE"), "a file", bytes));
        let ways = scratch.into_iter().chain(file).collect();
        self.message("Not enough disk space for this step.", step, false, ways)
    }

    /// The refusal of `step`, which has begun and keeps its work: what it writes from there on
    /// has no room.
    #[must_use]
    pub fn to_go_on(&self, step: &str) -> Message {
        let more = size_up(self.needs - self.free);
        let ways = vec![Way::phrase(
            &format!("free {more} there"),
            "to go on from here",
        )];
        (self.message("Not enough disk space to go on.", step, true, ways))
            .key("when", "checkpoint")
    }

    /// The warning, before the work of `step`, that its files may have no room; `next` says what
    /// it does then.
    #[must_use]
    pub fn warning(&self, step: &str, next: &str) -> Warning {
        Warning {
            code: "low-disk",
            message: self.why(step, false),
            continuing: next.to_owned(),
            ..Warning::default()
        }
    }
}

impl fmt::Display for Shortage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} bytes are free, and {} are needed",
            self.free, self.needs
        )
    }
}

impl Error for Shortage {}

/// The bytes `needs` and `free` in words that differ.
fn needed_and_free(needs: u64, free: u64) -> (String, String) {
    match (size_up(needs), size(free)) {
        (most, room) if most == room => apart(needs, free),
        words => words,
    }
}

/// What a call writes when its disk fills.
#[derive(Clone, Copy, Debug)]
pub enum Written<'a> {
    /// The file at this path.
    File(&'a Path),
    /// Its scratch files, in the folder at this path.
    Scratch(&'a Path),
}

/// The scratch folder of the job that has the file at `path`: the name of a file there says nothing
/// to a person.
fn of_job(path: &Path) -> Option<&Path> {
    let folder = path.parent()?;
    let name = folder.file_name()?.to_string_lossy();
    name.starts_with(".everygraph-").then_some(folder)
}

/// The refusal of a disk that filled while `step` wrote `what`, of a quota there that is used
/// up, or of a [`Shortage`] that `step` found on its way; `None` when `e`, which failed the write,
/// says none of them.
#[must_use]
pub fn disk_full(step: &str, what: Written<'_>, e: &(dyn Error + 'static)) -> Option<Message> {
    let e = system(e)?;
    if let Some(short) = e.get_ref().and_then(|e| e.downcast_ref::<Shortage>()) {
        return Some(short.to_go_on(step));
    }
    let why = match e.kind() {
        io::ErrorKind::StorageFull => "its disk is full",
        io::ErrorKind::QuotaExceeded => "your quota on its disk is used up",
        _ => return None,
    };
    let ways = [
        ("free some room", "on that disk"),
        ("write to another disk", ""),
    ];
    let (path, scratch) = match what {
        Written::File(path) => of_job(path).map_or((path, false), |folder| (folder, true)),
        Written::Scratch(folder) => (folder, true),
    };
    let path = path.display().to_string();
    let what = match scratch {
        true => format!("its scratch in {path}"),
        false => base_name(&path).to_owned(),
    };
    let message = Message::new("InsufficientDisk", "Not enough disk space to go on.")
        .why(vec![format!("{step} could not write {what}: {why}.")])
        .ways(ways.map(|(way, note)| Way::phrase(way, note)).to_vec())
        .key("step", step)
        .key("when", "checkpoint")
        .key("path", path);
    Some(message)
}

/// The first error in the chain of causes of `e` that has a kind of the system.
fn system<'e>(e: &'e (dyn Error + 'static)) -> Option<&'e io::Error> {
    let mut next = Some(e);
    while let Some(e) = next {
        next = match e.downcast_ref::<io::Error>() {
            Some(io) if io.kind() != io::ErrorKind::Other => return Some(io),
            Some(io) => io.get_ref().map(|inner| inner as &(dyn Error + 'static)),
            None => e.source(),
        };
    }
    None
}

/// The one line that says, before the work, that the run of the plan document `doc` cannot
/// keep its result in its graph's file (`output.unkept`); `None` when it keeps it or has
/// none to keep.
pub(crate) fn will_not_keep(doc: &Value) -> Option<String> {
    let unkept = doc["output"].get("unkept")?;
    let file = base_name(doc["graph"]["path"].as_str().unwrap_or_default());
    let why = if unkept["code"] == "read_only" {
        "the file cannot be written".to_owned()
    } else {
        let [needs, free] = ["needs_bytes", "available_bytes"].map(|key| figure(&unkept[key]));
        let (needs, free) = match (rough_size(needs), rough_size(free)) {
            (most, room) if most == room => apart(needs, free),
            words => words,
        };
        format!("it needs {needs}, and {free} are free")
    };
    Some(format!("The result will not be kept in {file}: {why}."))
}

#[cfg(test)]
mod tests {
    use everygraph_core::WriteError;

    use super::*;

    /// The files of a step that writes `scratch` bytes in `/data/tmp` and `file` bytes of
    /// `/data/graph.eg`, which have `needs` at once on a disk with `free` bytes.
    fn shortage(files: [u64; 2], needs: u64, free: u64, known: Known) -> Shortage {
        let named = |path: &str, bytes| (bytes > 0).then(|| (PathBuf::from(path), bytes));
        Shortage {
            scratch: named("/data/tmp", files[0]),
            file: named("/data/graph.eg", files[1]),
            needs,
            free,
            known,
        }
    }

    /// What a step says of a disk with too little room: its bytes, by how well they are known, the
    /// place and what is free there; and as ways, for each file that the disk has no room for,
    /// another place with room for that file alone. The source of truth is the figures given,
    /// rounded by hand, up where they are needed and down where they are free. It fails when both
    /// figures come out as the same words, when the two files of one disk are told as one, or when
    /// a way asks for the room of the two.
    #[test]
    fn a_step_says_what_its_disk_has_no_room_for_and_where_there_would_be() {
        const GB: u64 = 1_000_000_000;
        let read = PythonCall::Written("eg.read(\"a.csv\")");
        let temp = "--temp-dir DIR | eg.read(\"a.csv\", temp_dir=\"DIR\") | a directory on";
        let out = "--out FILE | eg.read(\"a.csv\", out=\"FILE\") | a file on";
        for (files, needs, free, known, why, ways) in [
            (
                [32_400_000_001, 0],
                32_400_000_001,
                20 * GB,
                Known::AtLeast,
                "ingest writes at least 32.5 GB of scratch in /data/tmp, and 20.0 GB are free there.",
                vec![format!("{temp} a disk with 32.5 GB free")],
            ),
            (
                [0, 4_050_000_000],
                4_050_000_000,
                GB,
                Known::AtLeast,
                "graph.eg takes at least 4.1 GB, and 1.0 GB are free on its disk.",
                vec![format!("{out} a disk with 4.1 GB free")],
            ),
            (
                [4 * GB, 2 * GB],
                5 * GB,
                4_500_000_000,
                Known::AtLeast,
                "ingest writes at least 4.0 GB of scratch, and graph.eg takes at least 2.0 GB. \
                 They are on one disk, with 4.5 GB free.",
                vec![
                    format!("{temp} another disk, with 4.0 GB free"),
                    format!("{out} another disk, with 2.0 GB free"),
                ],
            ),
            (
                [1_090_000_000, 0],
                1_090_000_000,
                1_060_000_000,
                Known::AtLeast,
                "ingest writes at least 1.09 GB of scratch in /data/tmp, and 1.06 GB are free there.",
                vec![format!("{temp} a disk with 1.1 GB free")],
            ),
        ] {
            let short = shortage(files, needs, free, known);
            let refusal = short.refusal("ingest", Some((read, "out")));
            assert_eq!(refusal.why, [why]);
            let said = |way: &Way| format!("{} | {} | {}", way.command, way.python, way.note);
            assert_eq!(refusal.ways.iter().map(said).collect::<Vec<_>>(), ways);
        }
        // What is not sure is a warning, and one that is a guess says so.
        for (known, how) in [(Known::UpTo, "up to"), (Known::About, "about")] {
            let warning =
                shortage([60 * GB, 0], 60 * GB, 40 * GB, known).warning("ingest", "Next.");
            let said = format!(
                "ingest writes {how} 60.0 GB of scratch in /data/tmp, and 40.0 GB are free there."
            );
            assert_eq!((warning.code, warning.message), ("low-disk", said));
            assert_eq!(warning.continuing, "Next.");
        }
        // Once the step has begun, what is missing: the bytes to free, not those to have.
        for (files, needs, known, why, way) in [
            (
                [8_100_000_000, 0],
                8_100_000_000,
                Known::Counted,
                "ingest needs 8.1 GB more of scratch, now counted exactly, and 3.0 GB are free in \
                 /data/tmp.",
                "free 5.1 GB there",
            ),
            (
                [0, 4 * GB],
                4 * GB,
                Known::Counted,
                "graph.eg takes at least 4.0 GB, and 3.0 GB are free on its disk.",
                "free 1.0 GB there",
            ),
            (
                [2 * GB, 2 * GB],
                4 * GB,
                Known::AtLeast,
                "ingest needs at least 2.0 GB more of scratch, and graph.eg takes at least 2.0 GB. \
                 They are on one disk, with 3.0 GB free.",
                "free 1.0 GB there",
            ),
        ] {
            let refusal = shortage(files, needs, 3 * GB, known).to_go_on("ingest");
            assert_eq!(refusal.why, [why]);
            let ways: Vec<_> = refusal.ways.iter().map(|way| &way.command[..]).collect();
            assert_eq!(ways, [way]);
        }
    }

    /// A disk with no room is found under what wraps the error of the system, and no other error is
    /// taken for one. A file in the scratch of a job is told by its folder. It fails when only the
    /// kind of the outer error is read, or when the manifest of a job is told by its name.
    #[test]
    fn a_full_disk_is_found_under_what_wraps_its_error() {
        let graph = Written::File(Path::new("/tmp/g.eg"));
        let said = |kind: io::ErrorKind| {
            let wrapped = io::Error::other(WriteError::Backend(Box::new(io::Error::from(kind))));
            let plain = io::Error::from(kind);
            let [a, b] = [&plain, &wrapped].map(|e| disk_full("ingest", graph, e).map(|m| m.why));
            assert_eq!(a, b, "{kind}");
            a
        };
        let full = said(io::ErrorKind::StorageFull).unwrap();
        assert_eq!(full, ["ingest could not write g.eg: its disk is full."]);
        let kept = Written::File(Path::new("/tmp/.everygraph-31a0/manifest.json.tmp"));
        let e = io::Error::from(io::ErrorKind::StorageFull);
        assert_eq!(
            disk_full("ingest", kept, &e).unwrap().why,
            ["ingest could not write its scratch in /tmp/.everygraph-31a0: its disk is full."]
        );
        let quota = said(io::ErrorKind::QuotaExceeded).unwrap();
        assert!(quota[0].ends_with(": your quota on its disk is used up."));
        assert_eq!(said(io::ErrorKind::PermissionDenied), None);
        assert!(disk_full("ingest", graph, &io::Error::other("No space left")).is_none());
    }
}
