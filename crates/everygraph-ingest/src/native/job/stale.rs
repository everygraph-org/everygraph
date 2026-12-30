// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The scratch directories of runs that stopped: those that no run will find again (R-10), and
//! that of a job that runs again.

use std::fs::{File, Metadata};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use everygraph_io::partial;

use super::{Call, Disk, LOCK, MANIFEST, Manifest, Spec, Store as _, directories};
use crate::build::{BuildPhase, Files};

/// Scratch that no run will find again, or not soon (R-10): a `.everygraph-*`
/// directory of `root` other than `ours`, with no live owner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StaleScratch {
    /// The directory.
    pub dir: PathBuf,
    /// The bytes of its files.
    pub bytes: u64,
    /// When its run stopped, in nanoseconds since 1970-01-01 UTC, if known.
    pub stopped: Option<i64>,
    /// The command that made it, if its manifest says.
    pub call: Option<Call>,
}

/// The other scratch directories of `root` that no live run holds (R-10), by name.
/// None is changed.
#[must_use]
pub fn others(root: &Path, ours: &Path) -> Vec<StaleScratch> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let dir = entry.path();
        let name = entry.file_name();
        let ours_too = dir == ours || Some(name.as_os_str()) == ours.file_name();
        let scratch = name.to_string_lossy().starts_with(".everygraph-");
        // Another user's directory, or a link, is not opened: what it holds could be a
        // FIFO that blocks an open, or a link to anywhere.
        if ours_too || !scratch || !Disk.owned(&dir) {
            continue;
        }
        let live = regular(&dir.join(LOCK))
            && File::open(dir.join(LOCK)).is_ok_and(|f| match f.try_lock_shared() {
                Ok(()) => false,
                Err(std::fs::TryLockError::WouldBlock) => true,
                Err(std::fs::TryLockError::Error(_)) => false,
            });
        if live {
            continue;
        }
        let manifest = manifest(&dir);
        let modified = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .and_then(|d| i64::try_from(d.as_nanos()).ok());
        found.push(StaleScratch {
            bytes: bytes(&dir, Metadata::len),
            dir,
            stopped: manifest.as_ref().map(Manifest::stopped_at).or(modified),
            call: manifest.map(|m| m.call),
        });
    }
    found.sort_by(|a, b| a.dir.cmp(&b.dir));
    found
}

/// What a stopped run of the job `spec` left on its disks, its scratch in `root` and the graph
/// that it had begun, where that goes to the file `output`: the job uses them again or removes
/// them before it writes. `None` where it kept its identifiers: then the job writes fewer files
/// than a plan counts that begins at the input, and its cut comes first and counts those. Nothing
/// is changed.
#[must_use]
pub fn left(root: &Path, spec: &Spec, output: Option<&Path>) -> Option<Files> {
    let fingerprint = format!("{:032x}", spec.fingerprint());
    let ours = (directories(root, spec.fingerprint()).take_while(|dir| dir.exists()))
        .filter(|dir| Disk.owned(dir))
        .find_map(|dir| {
            let manifest = manifest(&dir).filter(|m| m.fingerprint == fingerprint)?;
            Some((dir, manifest))
        });
    let kept = |manifest: &Manifest, phase| manifest.done.iter().any(|d| d.phase == phase);
    if (ours.as_ref()).is_some_and(|(_, manifest)| kept(manifest, BuildPhase::Identifiers)) {
        return None;
    }
    let scratch = ours.map_or(0, |(dir, _)| bytes(&dir, on_disk));
    let begun = output.and_then(|path| std::fs::symlink_metadata(partial(path)).ok());
    Some(Files::of(scratch, begun.as_ref().map_or(0, on_disk)))
}

fn regular(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file())
}

/// The manifest in `dir`, if it has one.
fn manifest(dir: &Path) -> Option<Manifest> {
    let path = dir.join(MANIFEST);
    let bytes = regular(&path).then(|| std::fs::read(path).ok())??;
    Manifest::parse(&bytes)
}

/// The bytes of the files in `dir`, each as `of` counts them.
fn bytes(dir: &Path, of: fn(&Metadata) -> u64) -> u64 {
    let files = std::fs::read_dir(dir).into_iter().flatten().flatten();
    files
        .filter_map(|e| e.metadata().ok())
        .map(|m| of(&m))
        .sum()
}

/// The bytes that a disk gave to a file, which are whole blocks and none for a hole; its length
/// where the system does not say.
fn on_disk(file: &Metadata) -> u64 {
    #[cfg(unix)]
    {
        std::os::unix::fs::MetadataExt::blocks(file).saturating_mul(512)
    }
    #[cfg(not(unix))]
    {
        file.len()
    }
}
