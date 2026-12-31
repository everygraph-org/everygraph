// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The messages of a disk: files that have no room, and a result that its graph's file cannot
//! take.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::{fmt, io};

use everygraph_core::Sure;
use serde_json::Value;

use super::engine::{PythonCall, apart, figure};
use super::{Message, Warning, Way};
use crate::render::base_name;
use crate::text::{rough_size, size, size_up};

/// How an estimate is said.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Estimate {
    /// About so many bytes: a guess.
    About,
    /// No more bytes.
    UpTo,
}

/// Where a step writes on a disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Places {
    /// Its scratch, in this folder.
    Scratch(PathBuf),
    /// The file that it makes, at this path.
    File(PathBuf),
    /// The two on one disk, each with its own bytes.
    Both {
        /// The folder of the scratch.
        scratch: (PathBuf, u64),
        /// The file.
        file: (PathBuf, u64),
    },
}

/// Files that a step writes, and the free bytes of their disk, which are fewer (P-5). It is a
/// warning; only of what was counted it is a refusal ([`NoRoom`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shortage {
    /// The files.
    pub files: Places,
    /// The most bytes that they have at once.
    pub needs: u64,
    /// The free bytes of the disk.
    pub free: u64,
}

impl Shortage {
    /// What the files of `step` take, `how` many bytes, and what their disk has; a step that has
    /// begun `still` writes them.
    fn why(&self, step: &str, how: &str, still: bool) -> String {
        let (needed, free) = needed_and_free(self.needs, self.free);
        let writes = if still { "still writes" } else { "writes" };
        let name = |file: &Path| base_name(&file.display().to_string()).to_owned();
        match &self.files {
            Places::Scratch(folder) => format!(
                "{step} {writes} {how} {needed} of scratch in {}, and {free} are free there.",
                folder.display()
            ),
            Places::File(file) => format!(
                "{} takes {how} {needed}, and {free} are free on its disk.",
                name(file)
            ),
            Places::Both { file, .. } => format!(
                "{step} {writes} {how} {needed} of scratch and {} together, and {free} are free \
                 on their disk.",
                name(&file.0)
            ),
        }
    }

    /// The warning that the files of `step`, of which `known` says how their bytes are known, may
    /// have no room; a step that has begun `still` writes them.
    #[must_use]
    pub fn warning(&self, step: &str, known: Estimate, still: bool) -> Warning {
        let how = match known {
            Estimate::About => "about",
            Estimate::UpTo => "up to",
        };
        let goes = if still { "goes on" } else { "starts" };
        Warning {
            code: "low-disk",
            message: self.why(step, how, still),
            continuing: format!("The work {goes}, and stops if the disk fills."),
            ..Warning::default()
        }
    }
}

/// The file at `path` grows by about `most` bytes at the most, and its disk has `free`.
pub(crate) fn may_not_grow(path: &Path, most: u64, free: u64) -> Warning {
    let (most, free) = needed_and_free(most, free);
    let file = path.display().to_string();
    Warning {
        code: "low-disk",
        message: format!(
            "{} grows by up to about {most}, and {free} are free on its disk.",
            base_name(&file)
        ),
        continuing: "The work starts, and stops if the disk fills.".to_owned(),
        ..Warning::default()
    }
}

/// Files that surely have no room on their disk: made of what was counted alone, never of an
/// estimate. It refuses the step that writes them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoRoom(Shortage);

impl NoRoom {
    /// The first of `short`.
    #[must_use]
    pub fn of(short: Sure<impl IntoIterator<Item = Shortage>>) -> Option<Self> {
        short.get().into_iter().next().map(Self)
    }

    /// The error of `step`, which has begun or not, with `ways`.
    fn message(&self, headline: &str, step: &str, begun: bool, ways: Vec<Way>) -> Message {
        let short = &self.0;
        let (Places::Scratch(path)
        | Places::File(path)
        | Places::Both {
            scratch: (path, _), ..
        }) = &short.files;
        Message::new("InsufficientDisk", headline)
            .why(vec![short.why(step, "at least", begun)])
            .ways(ways)
            .key("step", step)
            .key("needs_bytes", short.needs)
            .key("available_bytes", short.free)
            .key("path", path.display().to_string())
    }

    /// The refusal of `step` before its work. `asked` is its call in Python, where it has one, with
    /// the argument that names the file.
    #[must_use]
    pub fn refusal(&self, step: &str, asked: Option<(PythonCall<'_>, &str)>) -> Message {
        let named = asked.map_or("out", |(_, file)| file);
        let temp_dir = ("--temp-dir DIR", "temp_dir=\"DIR\"".to_owned());
        let out = ("--out FILE", format!("{named}=\"FILE\""));
        let way = |options: &[&(&str, String)], what: &str, bytes| {
            let (commands, arguments): (Vec<_>, Vec<_>) =
                options.iter().map(|(a, b)| (*a, b.clone())).unzip();
            let python = asked.map(|(call, _)| call.with(&arguments));
            let note = format!("{what} with at least {} free", size_up(bytes));
            Way::new(&commands.join(" "), &python.unwrap_or_default(), &note)
        };
        let &Shortage {
            ref files,
            needs,
            free,
        } = &self.0;
        let ways = match files {
            Places::Scratch(_) => vec![way(&[&temp_dir], "a directory on a disk", needs)],
            Places::File(_) => vec![way(&[&out], "a file on a disk", needs)],
            // One of them goes where the other has room without it.
            &Places::Both {
                scratch: (_, scratch),
                file: (_, file),
            } => {
                let one = [
                    (file <= free)
                        .then(|| way(&[&temp_dir], "a directory on another disk,", scratch)),
                    (scratch <= free).then(|| way(&[&out], "a file on another disk,", file)),
                ];
                let one: Vec<_> = one.into_iter().flatten().collect();
                match one.is_empty() {
                    true => vec![way(&[&temp_dir, &out], "both on another disk,", needs)],
                    false => one,
                }
            }
        };
        self.message("Not enough disk space for this step.", step, false, ways)
    }

    /// The refusal of `step`, which has begun and keeps its work: what it writes from there on
    /// has no room.
    #[must_use]
    pub fn to_go_on(&self, step: &str) -> Message {
        let more = size_up(self.0.needs - self.0.free);
        let way = Way::phrase(&format!("free at least {more} there"), "to go on from here");
        (self.message("Not enough disk space to go on.", step, true, vec![way]))
            .key("when", "checkpoint")
    }
}

impl fmt::Display for NoRoom {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Shortage { needs, free, .. } = self.0;
        write!(f, "{free} bytes are free, and {needs} are needed")
    }
}

impl Error for NoRoom {}

/// What a step that has begun ends with: its disk is full, and what it finished is kept.
impl From<NoRoom> for io::Error {
    fn from(no_room: NoRoom) -> Self {
        Self::new(io::ErrorKind::StorageFull, no_room)
    }
}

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
/// up, or of the [`NoRoom`] that `step` found on its way; `None` when `e`, which failed the write,
/// says none of them.
#[must_use]
pub fn disk_full(step: &str, what: Written<'_>, e: &(dyn Error + 'static)) -> Option<Message> {
    let e = system(e)?;
    if let Some(no_room) = e.get_ref().and_then(|e| e.downcast_ref::<NoRoom>()) {
        return Some(no_room.to_go_on(step));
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

    /// The files of a step that writes `files[0]` bytes in `/data/tmp` and `files[1]` bytes of
    /// `/data/graph.eg`, `needs` at once, on a disk with `free` bytes.
    fn shortage(files: [u64; 2], needs: u64, free: u64) -> Shortage {
        let [tmp, graph] = ["/data/tmp", "/data/graph.eg"].map(PathBuf::from);
        let files = match files {
            [_, 0] => Places::Scratch(tmp),
            [0, _] => Places::File(graph),
            [scratch, file] => Places::Both {
                scratch: (tmp, scratch),
                file: (graph, file),
            },
        };
        Shortage { files, needs, free }
    }

    /// The refusal of a step for a disk with too little room: the bytes that it takes at the least,
    /// the place and what is free there; and as ways, other places with room enough, one file alone
    /// where the other then fits, else the two. The source of truth is the figures given, rounded
    /// by hand, up where they are needed and down where they are free. It fails when both figures
    /// come out as the same words, when the two files of one disk have a figure each, or when a way
    /// leaves on the disk what does not fit there.
    #[test]
    fn a_step_says_what_its_disk_has_no_room_for_and_where_there_would_be() {
        const GB: u64 = 1_000_000_000;
        let read = PythonCall::Written("eg.read(\"a.csv\")");
        let temp = "--temp-dir DIR | eg.read(\"a.csv\", temp_dir=\"DIR\") | a directory on";
        let out = "--out FILE | eg.read(\"a.csv\", out=\"FILE\") | a file on";
        let both = "--temp-dir DIR --out FILE | eg.read(\"a.csv\", temp_dir=\"DIR\", out=\"FILE\") \
                    | both on";
        let together = "ingest writes at least 5.0 GB of scratch and graph.eg together, and";
        for (files, needs, free, why, ways) in [
            (
                [32_400_000_001, 0],
                32_400_000_001,
                20 * GB,
                "ingest writes at least 32.5 GB of scratch in /data/tmp, and 20.0 GB are free there."
                    .to_owned(),
                vec![format!("{temp} a disk with at least 32.5 GB free")],
            ),
            (
                [0, 4_050_000_000],
                4_050_000_000,
                GB,
                "graph.eg takes at least 4.1 GB, and 1.0 GB are free on its disk.".to_owned(),
                vec![format!("{out} a disk with at least 4.1 GB free")],
            ),
            (
                [4 * GB, 2 * GB],
                5 * GB,
                4_500_000_000,
                format!("{together} 4.5 GB are free on their disk."),
                vec![
                    format!("{temp} another disk, with at least 4.0 GB free"),
                    format!("{out} another disk, with at least 2.0 GB free"),
                ],
            ),
            (
                [4 * GB, 2 * GB],
                5 * GB,
                3 * GB,
                format!("{together} 3.0 GB are free on their disk."),
                vec![format!("{temp} another disk, with at least 4.0 GB free")],
            ),
            (
                [4 * GB, 2 * GB],
                5 * GB,
                GB,
                format!("{together} 1.0 GB are free on their disk."),
                vec![format!("{both} another disk, with at least 5.0 GB free")],
            ),
            (
                [1_090_000_000, 0],
                1_090_000_000,
                1_060_000_000,
                "ingest writes at least 1.09 GB of scratch in /data/tmp, and 1.06 GB are free there."
                    .to_owned(),
                vec![format!("{temp} a disk with at least 1.1 GB free")],
            ),
        ] {
            let refusal =
                NoRoom(shortage(files, needs, free)).refusal("ingest", Some((read, "out")));
            assert_eq!(refusal.why, [why]);
            let said = |way: &Way| format!("{} | {} | {}", way.command, way.python, way.note);
            assert_eq!(refusal.ways.iter().map(said).collect::<Vec<_>>(), ways);
        }
        // Once the step has begun, what is missing: the bytes to free, not those to have.
        for (files, needs, why, way) in [
            (
                [8_100_000_000, 0],
                8_100_000_000,
                "ingest still writes at least 8.1 GB of scratch in /data/tmp, and 3.0 GB are free \
                 there.",
                "free at least 5.1 GB there",
            ),
            (
                [0, 4 * GB],
                4 * GB,
                "graph.eg takes at least 4.0 GB, and 3.0 GB are free on its disk.",
                "free at least 1.0 GB there",
            ),
            (
                [2 * GB, 2 * GB],
                4 * GB,
                "ingest still writes at least 4.0 GB of scratch and graph.eg together, and 3.0 GB \
                 are free on their disk.",
                "free at least 1.0 GB there",
            ),
        ] {
            let refusal = NoRoom(shortage(files, needs, 3 * GB)).to_go_on("ingest");
            assert_eq!(refusal.why, [why]);
            let ways: Vec<_> = refusal.ways.iter().map(|way| &way.command[..]).collect();
            assert_eq!(ways, [way]);
        }
    }

    /// The warning of files that may have no room says how their bytes are known, and what the step
    /// does. The source of truth is the words of `docs/ux-contract.md` § 6.2. It fails when an
    /// estimate is said as a least, or when a step that has begun is told as one that starts.
    #[test]
    fn a_warning_of_a_disk_says_that_its_figure_is_an_estimate() {
        const GB: u64 = 1_000_000_000;
        let scratch = shortage([60 * GB, 0], 60 * GB, 40 * GB);
        let file = shortage([0, 60 * GB], 60 * GB, 40 * GB);
        for (short, known, still, said, next) in [
            (
                &scratch,
                Estimate::About,
                false,
                "ingest writes about 60.0 GB of scratch in /data/tmp, and 40.0 GB are free there.",
                "The work starts, and stops if the disk fills.",
            ),
            (
                &scratch,
                Estimate::About,
                true,
                "ingest still writes about 60.0 GB of scratch in /data/tmp, and 40.0 GB are free \
                 there.",
                "The work goes on, and stops if the disk fills.",
            ),
            (
                &file,
                Estimate::UpTo,
                false,
                "graph.eg takes up to 60.0 GB, and 40.0 GB are free on its disk.",
                "The work starts, and stops if the disk fills.",
            ),
        ] {
            let warning = short.warning("ingest", known, still);
            assert_eq!(
                (warning.code, &*warning.message, &*warning.continuing),
                ("low-disk", said, next)
            );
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
