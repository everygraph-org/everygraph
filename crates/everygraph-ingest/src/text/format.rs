// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Files that are not an edge list, told by their first bytes.

use std::fmt;

use super::find;

/// What a file is when it is no edge list, or one of a form that is not read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Format {
    /// A graph file of Everygraph (`.eg`).
    Graph,
    /// A map file (`.egmap`), as every `PMTiles` archive is.
    Map,
    /// A zip archive.
    Zip,
    /// A 7z archive.
    SevenZip,
    /// A tar archive.
    Tar,
    /// Compressed with bzip2.
    Bzip2,
    /// Compressed with xz.
    Xz,
    /// An Excel workbook (`.xlsx`).
    Excel,
    /// An `SQLite` database.
    Sqlite,
    /// An Arrow (Feather) file.
    Arrow,
    /// Text in UTF-16, by its byte-order mark.
    Utf16,
    /// GML.
    Gml,
    /// `GraphML`.
    GraphMl,
    /// GEXF.
    Gexf,
    /// JSON, or lines of JSON.
    Json,
    /// DIMACS, whose line of sizes would be read as an edge.
    Dimacs,
    /// Matrix Market, whose line of sizes would be read as an edge.
    MatrixMarket,
    /// Lines that end with `\r` alone.
    CarriageReturns,
    /// Other bytes that are not text.
    Binary,
}

impl fmt::Display for Format {
    /// The part of `Cannot read FILE: …` after the colon, without full stop.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Graph => "it is a graph file of Everygraph",
            Self::Map => "it is a map, a PMTiles file",
            Self::Zip => "it is a zip archive",
            Self::SevenZip => "it is a 7z archive",
            Self::Tar => "it is a tar archive",
            Self::Bzip2 => "it is compressed with bzip2, which is not read",
            Self::Xz => "it is compressed with xz, which is not read",
            Self::Excel => "it is an Excel workbook",
            Self::Sqlite => "it is an SQLite database",
            Self::Arrow => "it is an Arrow file",
            Self::Utf16 => "it is text in UTF-16",
            Self::Gml => "it is a GML file, which is not read yet",
            Self::GraphMl => "it is a GraphML file, which is not read yet",
            Self::Gexf => "it is a GEXF file, which is not read yet",
            Self::Json => "it is a JSON file, which is not read yet",
            Self::Dimacs => "it is a DIMACS file, which is not read yet",
            Self::MatrixMarket => "it is a Matrix Market file, which is not read yet",
            Self::CarriageReturns => "its lines end with \\r, which is not read",
            Self::Binary => "it is not a text file",
        })
    }
}

/// The byte-order mark of UTF-8.
pub(super) const BOM: &[u8] = b"\xEF\xBB\xBF";

/// The format of the file whose first bytes, decompressed, are `start`; `None` for one that
/// may be an edge list.
pub(super) fn of(start: &[u8]) -> Option<Format> {
    const FIRST: [(&[u8], Format); 11] = [
        // `docs/spec/eg-container.md` § 2, and `docs/spec/egmap.md` § 2.1.
        (b"\x89EGRAPH\n", Format::Graph),
        (b"PMTiles\x03", Format::Map),
        (b"PK\x05\x06", Format::Zip),
        (b"7z\xBC\xAF\x27\x1C", Format::SevenZip),
        (b"\xFD7zXZ\0", Format::Xz),
        (b"SQLite format 3\0", Format::Sqlite),
        // Zeros pad its magic, whose letters may start a name.
        (b"ARROW1\0\0", Format::Arrow),
        (b"FEA1\0\0\0\0", Format::Arrow),
        // UTF-32 starts as UTF-16 does: it is not text that a way for UTF-16 helps.
        (b"\xFF\xFE\0\0", Format::Binary),
        (b"\xFF\xFE", Format::Utf16),
        (b"\xFE\xFF", Format::Utf16),
    ];
    if start.starts_with(b"PK\x03\x04") {
        return Some(archive(start));
    }
    if bzip2(start) {
        return Some(Format::Bzip2);
    }
    let magic = start.get(257..).unwrap_or_default();
    if magic.starts_with(b"ustar\0") || magic.starts_with(b"ustar  \0") {
        return Some(Format::Tar);
    }
    let text = start.strip_prefix(BOM).unwrap_or(start).trim_ascii_start();
    let starts = |bytes: &[u8]| start.starts_with(bytes) || text.starts_with(bytes);
    if let Some((_, format)) = FIRST.into_iter().find(|&(bytes, _)| starts(bytes)) {
        return Some(format);
    }
    if start.contains(&0) {
        return Some(Format::Binary);
    }
    if json(text) {
        return Some(Format::Json);
    }
    let holds = |tag: &[u8]| text.windows(tag.len()).any(|w| w == tag);
    if text.starts_with(b"<") && holds(b"<graphml") {
        Some(Format::GraphMl)
    } else if text.starts_with(b"<") && holds(b"<gexf") {
        Some(Format::Gexf)
    } else if matrix_market(text) {
        Some(Format::MatrixMarket)
    } else {
        gml(text).then_some(Format::Gml)
    }
}

/// Whether `start` starts a stream of bzip2: its magic and block size, then the magic of a
/// block or of the end.
fn bzip2(start: &[u8]) -> bool {
    let magics: [&[u8]; 2] = [b"1AY&SY", b"\x17\x72\x45\x38\x50\x90"];
    match start.strip_prefix(b"BZh") {
        Some([b'1'..=b'9', rest @ ..]) => magics.iter().any(|m| rest.starts_with(m)),
        _ => false,
    }
}

/// Whether `text` starts a JSON object or array: a name may start with a bracket too
/// (`[deleted]`).
fn json(text: &[u8]) -> bool {
    let Some((&open, rest)) = text.split_first() else {
        return false;
    };
    match (open, rest.trim_ascii_start().first()) {
        (b'{', next) => matches!(next, Some(b'"' | b'}')),
        (b'[', next) => matches!(next, Some(b'{' | b'[' | b'"' | b']' | b'-' | b'0'..=b'9')),
        _ => false,
    }
}

/// What a zip archive holds: a workbook when a file of its first ones is in `xl/`.
fn archive(start: &[u8]) -> Format {
    // The header of a file: its magic, 22 bytes, the lengths of its name and of an extra
    // field, then its name.
    let mut headers = (start.windows(4).enumerate()).filter(|(_, w)| *w == b"PK\x03\x04");
    if headers.any(|(at, _)| start[at..].get(30..33) == Some(b"xl/")) {
        Format::Excel
    } else {
        Format::Zip
    }
}

/// The first line of `text`.
fn first_line(text: &[u8]) -> &[u8] {
    &text[..find(b'\n', text).unwrap_or(text.len())]
}

/// The words of a line, without the blanks and the line end around them.
fn words(line: &[u8]) -> impl Iterator<Item = &[u8]> {
    line.split(u8::is_ascii_whitespace)
        .filter(|word| !word.is_empty())
}

/// Whether the first line of `text` is the banner of a Matrix Market file: its first word is
/// `%%MatrixMarket`, in any case.
fn matrix_market(text: &[u8]) -> bool {
    let banner = |word: &[u8]| word.eq_ignore_ascii_case(b"%%MatrixMarket");
    words(first_line(text)).next().is_some_and(banner)
}

/// The names of the problems of DIMACS files: flows and assignment, cliques and colours,
/// shortest paths, satisfiability.
const PROBLEMS: [&[u8]; 7] = [b"max", b"min", b"asn", b"edge", b"col", b"sp", b"cnf"];

/// Whether `line`, the first of a text that is no comment, which starts with the word `c`, is
/// the one of a DIMACS challenge: `p WORD N M`, the name of a problem and its sizes. `None`
/// for a comment and for an empty line.
fn is_dimacs(line: &[u8]) -> Option<bool> {
    let mut words = words(line);
    let first = words.next().filter(|word| *word != b"c")?;
    let rest = [words.next(), words.next(), words.next(), words.next()];
    let number = |word: &[u8]| word.iter().all(u8::is_ascii_digit);
    Some(
        first == b"p"
            && matches!(rest, [Some(problem), Some(nodes), Some(edges), None]
            if PROBLEMS.contains(&problem) && number(nodes) && number(edges)),
    )
}

/// The start of a text, looked at up to its first line that is no comment of DIMACS, however
/// many there are.
#[derive(Debug, Default)]
pub(super) struct Dimacs {
    /// The start of the line whose end was not read yet.
    line: Vec<u8>,
}

impl Dimacs {
    /// The bytes of a line that are looked at: the names and the sizes of a problem.
    const LINE: usize = 256;

    /// Whether the text is one of a challenge, after `piece`, its next bytes, the last of them
    /// when it is `complete`; `None` while there were only comments.
    pub(super) fn read(&mut self, piece: &[u8], complete: bool) -> Option<bool> {
        let mut lines = piece.split(|&b| b == b'\n').peekable();
        while let Some(line) = lines.next() {
            let room = Self::LINE - self.line.len();
            self.line.extend_from_slice(&line[..line.len().min(room)]);
            if lines.peek().is_none() && !complete {
                return None;
            }
            if let Some(is_one) = is_dimacs(&self.line) {
                return Some(is_one);
            }
            self.line.clear();
        }
        Some(false)
    }
}

/// The keys that a graph of GML may start with.
const KEYS: [&[u8]; 8] = [
    b"node",
    b"edge",
    b"directed",
    b"multigraph",
    b"comment",
    b"id",
    b"label",
    b"name",
];

/// Whether `text` is GML: after comments, and the lines that name its maker and version,
/// `graph` and a bracket, with nothing or one of [`KEYS`] right after it.
fn gml(text: &[u8]) -> bool {
    let mut words = text
        .split(|&b| b == b'\n')
        .filter(|line| {
            !words(line).next().is_some_and(|word| {
                word[0] == b'#' || [&b"Creator"[..], b"Version"].contains(&word)
            })
        })
        .flat_map(words);
    let list = match words.next().and_then(|word| word.strip_prefix(b"graph")) {
        Some(b"") => words.next(),
        rest => rest,
    };
    list.and_then(|list| list.strip_prefix(b"["))
        .is_some_and(|key| key.is_empty() || KEYS.contains(&key))
}

/// The word that KONECT gives the first line of a file: `% WORD`, then at most a word, the
/// kind of its weights. With more words it is a comment.
pub(super) fn konect(text: &[u8]) -> Option<&[u8]> {
    let mut words = words(first_line(text).trim_ascii_start().strip_prefix(b"%")?);
    let word = words.next()?;
    (words.count() <= 1).then_some(word)
}

/// Whether the first line of `text` is the one that starts each file of KONECT, in any case.
pub(super) fn is_konect(text: &[u8]) -> bool {
    let kinds = [&b"sym"[..], b"asym", b"bip"];
    konect(text).is_some_and(|word| kinds.iter().any(|kind| word.eq_ignore_ascii_case(kind)))
}

/// Whether the first line of `text` says as KONECT does that its two columns are nodes of two
/// types: `% bip`, in any case.
pub(super) fn declares_types(text: &[u8]) -> bool {
    konect(text).is_some_and(|word| word.eq_ignore_ascii_case(b"bip"))
}
