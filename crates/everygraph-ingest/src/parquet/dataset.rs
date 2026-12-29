// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The Parquet files of a dataset on a file system ([`Dataset`]): one file, those of a folder,
//! or those of a pattern.

use std::io;
use std::ops::Range;
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use everygraph_core::{ByteSource, Memory, MemoryKind, ReadError, Reservation, par, widen};
use everygraph_format::container::Input;
use everygraph_io::FileSource;

use super::{Files, ParquetError};
use crate::native::canonical;

/// The files of a table of edges and, before them, those of a table of nodes. Each is opened
/// as it is read, and refused when its size or its time is no longer what it was.
#[derive(Debug)]
pub struct Dataset {
    found: Vec<Found>,
    nodes: usize,
}

/// A file that was found.
#[derive(Debug)]
struct Found {
    path: PathBuf,
    /// Of the parts of its path, those before the folder or the pattern's first wildcard: the
    /// rest names it in the dataset.
    root: usize,
    bytes: u64,
    modified: Option<i64>,
}

/// Why the files of a dataset could not be found.
#[derive(Debug)]
pub enum FindError {
    /// A file or a folder cannot be read.
    Io {
        /// It.
        path: PathBuf,
        /// What the system said.
        error: io::Error,
    },
    /// The folder or the pattern has no Parquet file.
    Empty(PathBuf),
    /// The budget does not hold the list of the files.
    Budget(ParquetError),
}

/// What a path that is no file names: a folder, or a pattern.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    /// The folder, or the last one before the pattern's first wildcard.
    pub folder: PathBuf,
    /// The pattern of the names below it, a part for each folder and one for the file.
    parts: Vec<String>,
    /// Whether these are a pattern that was given: its files are Parquet by what it says.
    given: bool,
}

impl Place {
    /// What `path` names, when it is no file: a folder, or, where nothing has that very name, a
    /// pattern with `*`, `?` or `[a-z]` in a name, or `**` for folders at any depth.
    #[must_use]
    pub fn of(path: &Path) -> Option<Self> {
        if path.is_dir() {
            return Some(Self {
                folder: path.to_path_buf(),
                parts: vec!["**".into(), "*".into()],
                given: false,
            });
        }
        let wild = |part: &Component<'_>| {
            let part = part.as_os_str().to_string_lossy();
            part.contains(['*', '?', '['])
        };
        let parts: Vec<Component<'_>> = path.components().collect();
        let first = parts.iter().position(wild)?;
        if path.exists() {
            return None;
        }
        let part = |part: &Component<'_>| part.as_os_str().to_string_lossy().into_owned();
        Some(Self {
            folder: parts[..first].iter().collect(),
            parts: parts[first..].iter().map(part).collect(),
            given: true,
        })
    }

    /// The places in the pattern that the path of `name`, a file or a folder in one that is at
    /// `places`, comes to; none when it is not of the pattern.
    fn enter(&self, places: &[usize], name: &str) -> Vec<usize> {
        let mut next = Vec::new();
        for &at in places {
            match self.parts.get(at).map(String::as_str) {
                None => {}
                Some("**") if is_hidden(name) => {}
                Some("**") => self.reach(at, &mut next),
                Some(part) if matches(part, name) => self.reach(at + 1, &mut next),
                Some(_) => {}
            }
        }
        next
    }

    /// Adds place `at` to `places`, with those after it where `**` is no folder.
    fn reach(&self, mut at: usize, places: &mut Vec<usize>) {
        while !places.contains(&at) {
            places.push(at);
            if self.parts.get(at).is_none_or(|part| part != "**") {
                break;
            }
            at += 1;
        }
    }
}

/// Whether programs that write folders of Parquet keep notes of their own under `name`
/// (`_SUCCESS`, `.part-0.crc`), unless it is a column (`_day=1`).
fn is_hidden(name: &str) -> bool {
    name.starts_with('.') || name.starts_with('_') && !name.contains('=')
}

/// Whether `pattern` is the whole of `name`: `*` is any characters, `?` one, `[a-c]` one of a
/// set and `[!a-c]` one outside it.
fn matches(pattern: &str, name: &str) -> bool {
    if is_hidden(name) && !pattern.starts_with(['.', '_']) {
        return false;
    }
    let (pattern, name): (Vec<char>, Vec<char>) =
        (pattern.chars().collect(), name.chars().collect());
    let (mut p, mut n) = (0, 0);
    // Where the last `*` was, and what it has taken up to.
    let mut star = None;
    while n < name.len() {
        if pattern.get(p) == Some(&'*') {
            p += 1;
            star = Some((p, n));
        } else if let Some(after) = one(&pattern, p, name[n]) {
            (p, n) = (after, n + 1);
        } else if let Some((after, taken)) = &mut star {
            *taken += 1;
            (p, n) = (*after, *taken);
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

/// The place in `pattern` after what stands at `p` for one character, when `c` is it.
fn one(pattern: &[char], p: usize, c: char) -> Option<usize> {
    match *pattern.get(p)? {
        '?' => Some(p + 1),
        '[' => {
            let not = matches!(pattern.get(p + 1), Some('!' | '^'));
            let first = p + 1 + usize::from(not);
            // A `]` that comes first is one of the set. Without an end, `[` is itself.
            let after = pattern.get(first + 1..).unwrap_or_default();
            let Some(len) = after.iter().position(|&c| c == ']') else {
                return (c == '[').then_some(p + 1);
            };
            let set = &pattern[first..=first + len];
            let mut at = 0;
            let mut inside = false;
            while at < set.len() {
                if let [from, '-', to, ..] = set[at..] {
                    inside |= (from..=to).contains(&c);
                    at += 3;
                } else {
                    inside |= set[at] == c;
                    at += 1;
                }
            }
            (inside != not).then_some(first + len + 2)
        }
        other => (other == c).then_some(p + 1),
    }
}

/// What the ledger calls the list of the files.
const LIST: &str = "list of the files";

impl Dataset {
    /// The files at `edges`, and those at `nodes`: each a file, a folder, whose files are those
    /// in it at any depth whose name ends in `.parquet`, or a pattern ([`Place::of`]). They are
    /// in the order of their paths. A name that starts with `_` or `.` is passed over, unless
    /// the pattern says it. A link to a folder is followed, unless it leads to a folder that it is
    /// in, or to one that is read without it. A link to a file is a file of its own.
    ///
    /// The list is reserved in `memory` until the reservation is dropped: the table that is
    /// opened on it reserves it from its start.
    ///
    /// # Errors
    ///
    /// [`FindError`].
    pub fn find(
        edges: &Path,
        nodes: Option<&Path>,
        memory: &Memory,
    ) -> Result<(Self, Reservation), FindError> {
        let mut held = Reservation::empty(memory, LIST, MemoryKind::Anonymous);
        let mut found = Vec::new();
        if let Some(nodes) = nodes {
            find(nodes, &mut found, &mut held)?;
        }
        let of_nodes = found.len();
        find(edges, &mut found, &mut held)?;
        let dataset = Self {
            found,
            nodes: of_nodes,
        };
        Ok((dataset, held))
    }

    /// How many of the files, the first ones, are of nodes.
    #[must_use]
    pub fn node_files(&self) -> usize {
        self.nodes
    }

    /// The bytes of all the files.
    #[must_use]
    pub fn bytes(&self) -> u64 {
        self.found.iter().map(|file| file.bytes).sum()
    }

    /// The bytes of the files of edges.
    #[must_use]
    pub fn edge_bytes(&self) -> u64 {
        self.found[self.nodes..].iter().map(|file| file.bytes).sum()
    }

    /// What identifies the input `edges` that these files are of, with those of its nodes:
    /// their number, their names in the dataset, their sizes, their times, and the last 64 KiB
    /// of each, where a Parquet file says where everything is and how large; and the values of
    /// the columns `read` that the path of `edges` itself gives
    /// (`docs/spec/eg-container.md`, `inputs`).
    ///
    /// # Errors
    ///
    /// [`ParquetError`] of a file that cannot be read, or that has changed.
    pub fn identity(
        &self,
        edges: &Path,
        read: &[String],
        memory: &Memory,
    ) -> Result<Input, ParquetError> {
        let mut ends: Vec<Result<u128, ParquetError>> = Vec::new();
        let bytes = widen(self.found.len()) * widen(size_of::<Result<u128, ParquetError>>());
        let _held = memory.reserve(LIST, MemoryKind::Anonymous, bytes)?;
        ends.resize_with(self.found.len(), || Ok(0));
        par::for_each_chunk_mut(&mut ends, std::num::NonZeroUsize::MIN, |file, end| {
            end[0] = self.end(file, memory);
        });
        let mut all = xxhash_rust::xxh3::Xxh3::new();
        all.update(&widen(self.nodes).to_le_bytes());
        for (at, (file, end)) in self.found.iter().zip(ends).enumerate() {
            let end = end.map_err(|e| e.in_file(self, at))?;
            let name = file.name();
            all.update(&widen(name.len()).to_le_bytes());
            all.update(name.as_bytes());
            all.update(&file.bytes.to_le_bytes());
            all.update(&file.modified.unwrap_or(i64::MIN).to_le_bytes());
            all.update(&end.to_le_bytes());
        }
        // Those in the dataset are in the names of its files.
        let given = (self.found[self.nodes..].first()).map(|file| file.columns(0..file.root));
        for (name, value) in given
            .into_iter()
            .flatten()
            .filter(|(name, _)| read.contains(name))
        {
            for text in [name, value] {
                all.update(&widen(text.len()).to_le_bytes());
                all.update(text.as_bytes());
            }
        }
        // The last part alone: the graph file is shared, and says nothing of the folders of who
        // built it.
        let edges = match Place::of(edges) {
            Some(place) if place.given => edges.to_path_buf(),
            _ => canonical(edges),
        };
        let name = edges.file_name().unwrap_or_default();
        Ok(Input {
            name: name.to_string_lossy().into_owned(),
            bytes: self.bytes(),
            modified: self.found.iter().filter_map(|file| file.modified).max(),
            algorithm: "xxh3-128-parquet-files".into(),
            digest: all.digest128().to_le_bytes().to_vec(),
        })
    }
}

/// The bytes at the end of a file that its identity has.
const END: u64 = 64 << 10;

impl Dataset {
    /// XXH3-128 of the end of file `file`.
    fn end(&self, file: usize, memory: &Memory) -> Result<u128, ParquetError> {
        let source = self.open(file)?;
        let len = source.len().min(END);
        let _held = memory.reserve(LIST, MemoryKind::Anonymous, len)?;
        let mut bytes = vec![0_u8; usize::try_from(len).unwrap_or(0)];
        source.read_at(source.len() - len, &mut bytes)?;
        Ok(xxhash_rust::xxh3::xxh3_128(&bytes))
    }
}

impl Found {
    /// The parts of its path in the dataset.
    fn parts(&self) -> impl Iterator<Item = std::borrow::Cow<'_, str>> {
        let parts = self.path.components().skip(self.root);
        parts.map(|part| part.as_os_str().to_string_lossy())
    }

    fn name(&self) -> String {
        self.parts().collect::<Vec<_>>().join("/")
    }

    /// The columns that the folders at `parts` of its path give, those before the file.
    fn columns(&self, parts: Range<usize>) -> Vec<(String, String)> {
        let folders = self.path.parent().into_iter().flat_map(Path::components);
        (folders.skip(parts.start).take(parts.len()))
            .filter_map(|part| match part {
                Component::Normal(part) => Some(part.to_string_lossy()),
                _ => None,
            })
            .filter_map(|part| {
                let (name, value) = part.split_once('=')?;
                (!name.is_empty()).then(|| (decoded(name), decoded(value)))
            })
            .collect()
    }
}

impl Files for Dataset {
    type Source<'a> = FileSource;

    fn count(&self) -> usize {
        self.found.len()
    }

    fn open(&self, file: usize) -> Result<FileSource, ParquetError> {
        let found = &self.found[file];
        let failed = |e: io::Error| ParquetError::Read(ReadError::Backend(Box::new(e)));
        let source = FileSource::open(&found.path).map_err(failed)?;
        let modified = modified(&std::fs::metadata(&found.path).map_err(failed)?);
        if source.len() != found.bytes || modified != found.modified {
            return Err(ParquetError::Changed);
        }
        Ok(source)
    }

    fn name(&self, file: usize) -> String {
        self.found[file].path.display().to_string()
    }

    fn folders(&self, file: usize) -> Vec<(String, String)> {
        self.found[file].columns(0..usize::MAX)
    }

    fn holds(&self) -> u64 {
        let paths = self.found.iter().map(|file| file.path.capacity());
        widen(self.found.capacity() * size_of::<Found>() + paths.sum::<usize>())
    }
}

/// `text` with each `%3A` as the byte that it stands for, as Hive writes what a name of a
/// folder cannot hold.
fn decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let digit = |at: usize| char::from(*bytes.get(at)?).to_digit(16);
        let byte = (bytes[at] == b'%').then(|| Some(digit(at + 1)? * 16 + digit(at + 2)?));
        match byte.flatten().and_then(|byte| u8::try_from(byte).ok()) {
            Some(byte) => {
                out.push(byte);
                at += 3;
            }
            None => {
                out.push(bytes[at]);
                at += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_owned())
}

/// Nanoseconds since 1970 at which the file of `metadata` was last written.
fn modified(metadata: &std::fs::Metadata) -> Option<i64> {
    let since = metadata.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    i64::try_from(since.as_nanos()).ok()
}

/// A folder to look in.
struct Folder {
    path: PathBuf,
    /// Where in the pattern it is.
    places: Vec<usize>,
    /// The first folder, and those that the links on the way to it lead to, by their own names.
    links: Vec<PathBuf>,
}

/// Adds the files at `path` to `found`, in the order of their paths, in the ledger's `held`.
fn find(path: &Path, found: &mut Vec<Found>, held: &mut Reservation) -> Result<(), FindError> {
    let failed = |path: &Path| {
        let path = path.to_path_buf();
        move |error| FindError::Io { path, error }
    };
    let first = found.len();
    let mut add = |path: PathBuf, root: usize, metadata: &std::fs::Metadata| {
        // What a list that grows holds twice, and the path.
        let slot = if found.len() == found.capacity() {
            (found.capacity() * 2).max(4) * size_of::<Found>()
        } else {
            0
        };
        held.try_grow(widen(slot + path.capacity()))
            .map_err(|e| FindError::Budget(e.into()))?;
        found.push(Found {
            path,
            root,
            bytes: metadata.len(),
            modified: modified(metadata),
        });
        Ok(())
    };
    let Some(place) = Place::of(path) else {
        let metadata = std::fs::metadata(path).map_err(failed(path))?;
        return add(
            path.to_path_buf(),
            path.components().count().saturating_sub(1),
            &metadata,
        );
    };
    let root = place.folder.components().count();
    let whole = canonical(match place.folder.as_os_str().is_empty() {
        true => Path::new("."),
        false => &place.folder,
    });
    let mut places = Vec::new();
    place.reach(0, &mut places);
    let mut folders = vec![Folder {
        path: place.folder.clone(),
        places,
        links: vec![whole.clone()],
    }];
    while let Some(folder) = folders.pop() {
        let here = match folder.path.as_os_str().is_empty() {
            true => Path::new("."),
            false => &folder.path,
        };
        let entries = match std::fs::read_dir(here) {
            // What is before the first wildcard may not be there: then no file is.
            Err(e)
                if place.given
                    && folder.path == place.folder
                    && e.kind() == io::ErrorKind::NotFound =>
            {
                break;
            }
            entries => entries.map_err(failed(here))?,
        };
        for entry in entries {
            let name = entry.map_err(failed(here))?.file_name();
            let places = place.enter(&folder.places, &name.to_string_lossy());
            if places.is_empty() {
                continue;
            }
            let path = folder.path.join(&name);
            let is_link = path.is_symlink();
            let metadata = match std::fs::metadata(&path) {
                Ok(metadata) => metadata,
                // Removed since, or a link to nothing: it is no file of the dataset.
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(failed(&path)(e)),
            };
            if metadata.is_dir() {
                let mut links = folder.links.clone();
                if is_link {
                    let to = canonical(&path);
                    let above = |at: &PathBuf| at.starts_with(&to);
                    // What it leads to in the folder that is read is met there, unless it is in
                    // a folder that is passed over.
                    let within = (!place.given)
                        .then(|| to.strip_prefix(&whole).ok())
                        .flatten();
                    let is_met =
                        |to: &Path| !to.iter().any(|name| is_hidden(&name.to_string_lossy()));
                    if within.is_some_and(is_met)
                        || above(&canonical(here))
                        || links.iter().any(above)
                    {
                        continue;
                    }
                    links.push(to);
                }
                folders.push(Folder {
                    path,
                    places,
                    links,
                });
                continue;
            }
            let parquet = || {
                let end = path.extension();
                end.is_some_and(|end| end.eq_ignore_ascii_case("parquet"))
            };
            if metadata.is_file()
                && places.contains(&place.parts.len())
                && (place.given || parquet())
            {
                add(path, root, &metadata)?;
            }
        }
    }
    found[first..].sort_unstable_by(|a, b| a.path.cmp(&b.path));
    if found.len() == first {
        return Err(FindError::Empty(path.to_path_buf()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A name is of a pattern as a shell has it.
    #[test]
    fn a_name_is_matched_as_a_shell_does() {
        for (pattern, name, is) in [
            ("*.parquet", "a.parquet", true),
            ("*.parquet", "a.parquet.crc", false),
            ("*", "_SUCCESS", false),
            ("_*", "_SUCCESS", true),
            ("*", "_day=1", true),
            ("part-?-*.parquet", "part-1-ab-1.parquet", true),
            ("part-?.parquet", "part-10.parquet", false),
            ("day=2024-0[1-3]", "day=2024-02", true),
            ("day=2024-0[!1-3]", "day=2024-02", false),
            ("a[]x]", "a]", true),
            ("a[", "a[", true),
            ("*a*b*c", "xxaxxbxxbc", true),
            ("*a*b*c", "xxaxxcxxb", false),
        ] {
            assert_eq!(matches(pattern, name), is, "{pattern} {name}");
        }
    }

    /// A value that a folder cannot hold is read as it was.
    #[test]
    fn a_folder_gives_the_value_that_was_written() {
        assert_eq!(decoded("2024-03-01 10%3A00"), "2024-03-01 10:00");
        assert_eq!(decoded("100%"), "100%");
        assert_eq!(decoded("%zz%4"), "%zz%4");
    }
}
