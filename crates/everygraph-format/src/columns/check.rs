// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Reading every value of a column: what `verify --deep` checks beyond § 7 of
//! `docs/spec/eg-columns.md`, which leaves the values to the section hash.

use std::collections::BTreeMap;

use everygraph_core::le::array;
use everygraph_core::math::{canonical, canonical_f32};
use everygraph_core::{ByteSource, Memory, MemoryKind, ReadError, widen};

use super::layout::encode_type;
use super::read::NOT_UTF8;
use super::stats::{Accumulator, STATS_LEN, magnitude, pow10, widen as sign_extend};
use super::{
    ColumnError, ColumnLayout, ColumnReader, ColumnStats, ColumnType, MAX_LAYOUT_BYTES,
    SectionNames,
};
use crate::container::layout::small;
use crate::container::{
    ColumnDigest, Container, ContainerError, GRAPH_ADJACENCY, GRAPH_INDEX, IN_ADJACENCY, Kind,
    RESULTS,
};
use crate::identity::{ColumnHasher, digested_column, is_summed};
use crate::verify::{AdjacencyFacts, Report};

/// Rows read at a time: a multiple of 8, so that a piece of a bitmap is whole bytes.
const ROWS: u64 = 1 << 13;

/// The most bytes of values read at a time: [`ROWS`] rows of the widest numeric type.
const PIECE_BYTES: u64 = ROWS * 32;

/// Rows of values `width` bytes wide read at a time: [`ROWS`], or fewer when the values
/// are wider than 32 bytes, so that the values take at most [`PIECE_BYTES`]; a multiple
/// of 8, and at least 8 rows, so values wider than 32 KiB take up to 8 MiB.
fn piece_rows(width: u64) -> u64 {
    (PIECE_BYTES / width.max(1)).clamp(8, ROWS) & !7
}

/// Bytes of a dictionary string read at a time, on the stack.
const STRING_CHUNK: usize = 1 << 12;

impl<S: ByteSource> ColumnReader<'_, S> {
    /// The most heap [`check_values`](Self::check_values) holds: the values and the
    /// validity bits of [`piece_rows`] rows, or of a batch or every row when there are
    /// fewer, and 16
    /// bytes for the smallest blocks of these two buffers (8 bytes each). The strings of
    /// a dictionary and the digest's buffer are on the stack: the figure does not grow
    /// with the column.
    #[must_use]
    pub(crate) fn check_bytes(&self) -> u64 {
        let width = self.layout().ty().width();
        let rows = piece_rows(width)
            .min(self.layout().batch_rows())
            .min(self.layout().rows());
        rows * width.max(1) + rows.div_ceil(8) + 16
    }

    /// Reads every value and checks what [`open`](Self::open) does not: floats are
    /// canonical, null rows are zero, dictionary codes name a string, decimals fit
    /// their precision. Returns the statistics the values imply, for a numeric column,
    /// to compare with the stored ones; and the digest of the values
    /// (`docs/spec/eg-container.md` § 6, "Column digests").
    ///
    /// # Errors
    ///
    /// [`ColumnError::Invalid`] for a value that breaks one of these rules;
    /// [`ColumnError::Read`] when the source fails.
    pub fn check_values(&self) -> Result<(Option<ColumnStats>, ColumnDigest), ColumnError> {
        let layout = self.layout();
        let ty = layout.ty();
        let width = ty.width();
        let piece = piece_rows(width);
        let codes = layout.dictionary().map(|d| d.values);
        let mut stats = ty.is_numeric().then(|| Accumulator::new(ty));
        let (code, p1, p2) = encode_type(ty);
        // The width of a dictionary's codes is a choice of the encoding, not a value.
        let p1 = if codes.is_some() { 0 } else { p1 };
        let mut digest = ColumnHasher::new(code, p1, p2, layout.rows());
        let (mut values, mut validity) = (Vec::new(), Vec::new());
        let mut left = layout.rows();
        let mut row = 0;
        for batch in layout.batches() {
            let rows = left.min(layout.batch_rows());
            left -= rows;
            if let Some(s) = &mut stats {
                s.null(batch.null_count);
            }
            for first in (0..rows).step_by(small(piece)) {
                let n = piece.min(rows - first);
                validity.clear();
                if batch.null_count > 0 {
                    validity.resize(small(n.div_ceil(8)), 0);
                    self.source()
                        .read_at(batch.validity.start + first / 8, &mut validity)?;
                }
                let valid =
                    |i: u64| validity.is_empty() || validity[small(i / 8)] >> (i % 8) & 1 == 1;
                for i in (0..n).filter(|&i| !valid(i)) {
                    digest.null(row + i);
                }
                if ty == ColumnType::Bool {
                    values.resize(small(n.div_ceil(8)), 0);
                    self.source()
                        .read_at(batch.values.start + first / 8, &mut values)?;
                    let bit = |i: u64| values[small(i / 8)] >> (i % 8) & 1;
                    if (0..n).any(|i| !valid(i) && bit(i) == 1) {
                        return Err(ColumnError::Invalid("a null row that holds a value"));
                    }
                    for i in 0..n {
                        digest.values(&[bit(i)]);
                    }
                    row += n;
                    continue;
                }
                values.resize(small(n * width), 0);
                self.source()
                    .read_at(batch.values.start + first * width, &mut values)?;
                for (i, x) in (0..).zip(values.chunks_exact(small(width))) {
                    if !valid(i) {
                        if x.iter().any(|&b| b != 0) {
                            return Err(ColumnError::Invalid("a null row that holds a value"));
                        }
                        if codes.is_some() {
                            digest.values(&0u32.to_le_bytes());
                        }
                        continue;
                    }
                    check_value(ty, x, codes, stats.as_mut())?;
                    if codes.is_some() {
                        let mut wide = [0u8; 8];
                        wide[..x.len()].copy_from_slice(x);
                        self.hash_string(u64::from_le_bytes(wide), &mut digest)?;
                    }
                }
                if codes.is_none() {
                    digest.values(&values);
                }
                row += n;
            }
        }
        Ok((stats.map(Accumulator::finish), digest.finish()))
    }

    /// Adds the string of dictionary code `code` to `digest`: its length (`u32`), then
    /// its bytes, read [`STRING_CHUNK`] at a time and checked as UTF-8 on the way. A
    /// character cut at the end of a piece (at most 3 bytes) is checked with the next.
    fn hash_string(&self, code: u64, digest: &mut ColumnHasher) -> Result<(), ColumnError> {
        let range = self.dictionary_range(code)?;
        let len = u32::try_from(range.end - range.start)
            .map_err(|_| ColumnError::Invalid("a string of 4 GiB or more"))?;
        digest.values(&len.to_le_bytes());
        let mut buf = [0u8; 3 + STRING_CHUNK];
        let (mut at, mut cut) = (range.start, 0);
        while at < range.end {
            let n = small((range.end - at).min(widen(STRING_CHUNK)));
            self.source().read_at(at, &mut buf[cut..cut + n])?;
            digest.values(&buf[cut..cut + n]);
            let filled = cut + n;
            cut = match std::str::from_utf8(&buf[..filled]) {
                Ok(_) => 0,
                Err(e) if e.error_len().is_none() => {
                    buf.copy_within(e.valid_up_to()..filled, 0);
                    filled - e.valid_up_to()
                }
                Err(_) => return Err(NOT_UTF8),
            };
            at += widen(n);
        }
        if cut > 0 {
            return Err(NOT_UTF8);
        }
        Ok(())
    }
}

/// The scope of a column section's name and the rest: `<scope>/…`, where the scope of a
/// result's column is the result, `results/<operation>/<key>` (`eg-container.md` § 6).
fn scope_of(name: &str) -> Option<(&str, &str)> {
    if name.starts_with(RESULTS) {
        let at = name.match_indices('/').nth(2)?.0;
        return Some((&name[..at], &name[at + 1..]));
    }
    name.split_once('/')
}

/// Checks one stored value of `ty` and adds it to `stats`.
fn check_value(
    ty: ColumnType,
    x: &[u8],
    codes: Option<u64>,
    stats: Option<&mut Accumulator>,
) -> Result<(), ColumnError> {
    let wide = match ty {
        ColumnType::FixedSizeBinary(_) | ColumnType::Bool => return Ok(()),
        // Every other type is at most 32 bytes wide (`Decimal256`).
        _ => {
            let mut wide = [0u8; 32];
            wide[..x.len()].copy_from_slice(x);
            wide
        }
    };
    let fits = match ty {
        ColumnType::Float32 => {
            let v = f32::from_le_bytes(array(x, 0));
            if let Some(s) = stats {
                s.float(f64::from(v), wide);
            }
            canonical_f32(v).to_bits() == v.to_bits()
        }
        ColumnType::Float64 => {
            let v = f64::from_le_bytes(array(x, 0));
            if let Some(s) = stats {
                s.float(v, wide);
            }
            canonical(v).to_bits() == v.to_bits()
        }
        ColumnType::Dictionary(_) => {
            let code = u64::from_le_bytes(array(&wide, 0));
            codes.is_some_and(|values| code < values)
        }
        ColumnType::Decimal256 { precision, .. } => {
            if let Some(s) = stats {
                s.wide(wide);
            }
            magnitude(wide) < pow10(precision)
        }
        _ => {
            let v = i128::from_le_bytes(array(&sign_extend(wide, ty), 0));
            if let Some(s) = stats {
                s.int(v, wide);
            }
            match ty {
                ColumnType::Decimal128 { precision, .. } => {
                    v.unsigned_abs() < 10u128.pow(u32::from(precision))
                }
                _ => true,
            }
        }
    };
    if fits {
        Ok(())
    } else {
        Err(ColumnError::Invalid(
            "a float that is not canonical, a code that names no string, or a decimal \
             past its precision",
        ))
    }
}

/// The columns that the build of a graph with the record `parameters` stores for each
/// adjacency (`docs/spec/eg-columns.md` § 6): what their rows are, and their names.
fn declared(parameters: &BTreeMap<String, String>) -> Vec<(&'static str, &str)> {
    let given = |key: &str| parameters.get(key).map(String::as_str);
    let (weight, time) = (given("weight"), given("time"));
    let columns: &[(&'static str, Option<&str>)] = match given("duplicates") {
        Some("sum") => &[
            ("pair", weight),
            ("pair", Some("edges")),
            ("pair", time.and(Some("first"))),
            ("pair", time.and(Some("last"))),
        ],
        Some("collapse") => &[("pair", weight), ("pair", time)],
        _ => &[("event", weight), ("pair", weight), ("event", time)],
    };
    let named = columns
        .iter()
        .filter_map(|&(rows, name)| Some((rows, name?)));
    named.collect()
}

/// The columns that the record of the graph names against the sections of `file`: one that
/// is not there, under its name and of its kind, is a problem of the graph, which `info` and a
/// run would take from the record. So is a graph without a record. Reads the record alone.
pub(crate) fn check_declared<S: ByteSource>(
    file: &Container<S>,
    report: &mut Report,
) -> Result<(), ReadError> {
    let parameters = match file.graph_record() {
        Ok(record) => record.parameters,
        Err(ContainerError::Read(e @ ReadError::Backend(_))) => return Err(e),
        Err(ContainerError::NoIdentity) => {
            report.problem(Some(GRAPH_INDEX), "it refers to no provenance record");
            return Ok(());
        }
        // No graph, or a record that cannot be read, which other checks report.
        Err(_) => return Ok(()),
    };
    for adjacency in [GRAPH_ADJACENCY, IN_ADJACENCY.trim_end_matches('.')] {
        let index = format!("{adjacency}.index");
        if file.get(&index).is_none() {
            continue;
        }
        for (rows, column) in declared(&parameters) {
            let names = SectionNames::new(&format!("{adjacency}.{rows}"), column);
            let missing = [
                (names.column, Kind::COLUMN),
                (names.layout, Kind::COLUMN_LAYOUT),
                (names.stats, Kind::COLUMN_STATS),
            ]
            .into_iter()
            .find(|(name, kind)| file.get(name).is_none_or(|e| e.kind != *kind));
            if let Some((name, _)) = missing {
                let what = match file.get(&name) {
                    Some(_) => "has another kind",
                    None => "is missing",
                };
                report.problem(
                    Some(&index),
                    format!("its record names the column {column:?}, and {name} {what}"),
                );
            }
        }
    }
    Ok(())
}

/// The column sections of `file`, for `verify` (`docs/spec/eg-columns.md` § 6, § 7):
/// each column with its layout and, when numeric, its statistics, under the names of
/// § 6; the framing against the layout; every value read and the statistics recomputed
/// from them; the rows of a column of an adjacency's scope against the facts of that
/// adjacency; a column of an in-adjacency against the same column of its
/// out-adjacency (the same statistics); and what the build derives from the events,
/// against the columns and the adjacency (§ 6: `multiplicity.max`, and `edges`, `first`
/// and `last` under `duplicates="sum"`). The layout of one column at a time and the
/// buffers that read its values are held, reserved in `memory`.
pub(crate) fn verify_columns<S: ByteSource>(
    file: &Container<S>,
    adjacencies: &[AdjacencyFacts],
    memory: &Memory,
    report: &mut Report,
) -> Result<(), ReadError> {
    let has = |name: &str, kind: Kind| file.get(name).is_some_and(|e| e.kind == kind);
    let mut checked = BTreeMap::new();
    for e in file.entries() {
        let name = &*e.name;
        let role = match e.kind {
            Kind::COLUMN => "arrow",
            Kind::COLUMN_LAYOUT => "layout",
            Kind::COLUMN_STATS => "stats",
            _ => continue,
        };
        let Some((scope, column)) = scope_of(name)
            .and_then(|(scope, rest)| Some((scope, rest.strip_prefix(role)?.strip_prefix('/')?)))
            .filter(|(scope, column)| !scope.is_empty() && !column.is_empty())
        else {
            report.problem(
                Some(name),
                format!("a column section whose name is not <scope>/{role}/<column>"),
            );
            continue;
        };
        let names = SectionNames::new(scope, column);
        if e.kind != Kind::COLUMN {
            if !has(&names.column, Kind::COLUMN) {
                report.problem(Some(name), format!("there is no column {}", names.column));
            }
            continue;
        }
        if !has(&names.layout, Kind::COLUMN_LAYOUT) {
            report.problem(Some(name), format!("there is no layout {}", names.layout));
            continue;
        }
        let (rows, stats, digest) = match check_column(file, &names, column, memory) {
            Ok(Some(found)) => found,
            Ok(None) => {
                report.unchecked.push(format!(
                    "{name}: its values (not enough memory for its layout and buffers)"
                ));
                continue;
            }
            Err(ColumnError::Read(e @ ReadError::Backend(_))) => return Err(e),
            Err(e) => {
                report.problem(Some(name), e.to_string());
                continue;
            }
        };
        if digested_column(e).is_some() && e.provenance.is_none() {
            report
                .unchecked
                .push(format!("{name}: its digest (it has no provenance record)"));
        } else if digested_column(e).is_some() {
            match file.column_digest(name) {
                Ok(Some(stored)) if stored == digest => {}
                Ok(Some(stored)) => report.problem(
                    Some(name),
                    format!("its provenance gives the digest {stored}, its values {digest}"),
                ),
                Ok(None) => report.problem(
                    Some(name),
                    format!(
                        "its provenance holds no digest of these bytes ({})",
                        ColumnDigest::parameter(name)
                    ),
                ),
                Err(e) => report.problem(Some(name), e.to_string()),
            }
        }
        if let Some((adj, part @ ("pair" | "event"))) = scope
            .rsplit_once('.')
            .filter(|_| !scope.starts_with(RESULTS))
        {
            match adjacencies.iter().find(|a| a.name == adj) {
                Some(facts) => {
                    let expected = match part {
                        "pair" => facts.entries,
                        _ => facts.events.unwrap_or(facts.entries),
                    };
                    if rows != expected {
                        report.problem(
                            Some(name),
                            format!("{rows} rows, but its adjacency gives its scope {expected}"),
                        );
                    }
                }
                None if has(&format!("{adj}.index"), Kind::ADJACENCY_INDEX) => {
                    report.unchecked.push(format!(
                        "{name}: its rows (its adjacency {adj} was not checked)"
                    ));
                }
                None => report.problem(
                    Some(name),
                    format!("its scope names the adjacency {adj}, which the file does not hold"),
                ),
            }
        }
        checked.insert((scope.to_owned(), column.to_owned()), stats);
    }
    // A column of an in-adjacency holds the values of the same column of its
    // out-adjacency, in another order: the same statistics.
    for ((scope, column), stats) in &checked {
        let Some((base, part)) = scope
            .rsplit_once('.')
            .filter(|_| !scope.starts_with(RESULTS))
        else {
            continue;
        };
        let Some(base) = base.strip_suffix(".in") else {
            continue;
        };
        let out = (format!("{base}.out.{part}"), column.clone());
        let name = SectionNames::new(scope, column).column;
        match checked.get(&out) {
            None => report.problem(
                Some(&name),
                format!(
                    "its out-adjacency has no column {}",
                    SectionNames::new(&out.0, column).column
                ),
            ),
            Some(theirs) => {
                let encoded = |s: &Option<ColumnStats>| s.as_ref().map(ColumnStats::encode);
                if encoded(stats) != encoded(theirs) {
                    report.problem(
                        Some(&name),
                        "its values are not those of the same column of its out-adjacency",
                    );
                }
            }
        }
    }
    // Each provenance record is decoded once, however many adjacencies refer to it.
    let mut declared = BTreeMap::new();
    for facts in adjacencies {
        let index = format!("{}.index", facts.name);
        let Some(record) = file.get(&index).and_then(|e| e.provenance.clone()) else {
            continue;
        };
        let parameters = declared
            .entry(record)
            .or_insert_with_key(|record| file.read_provenance(record).ok().map(|p| p.parameters));
        if let Some(parameters) = parameters {
            check_derived(file, facts, parameters, &checked, memory, report)?;
        }
    }
    Ok(())
}

/// The statistics of each column that was checked, by scope and name.
type Checked = BTreeMap<(String, String), Option<ColumnStats>>;

/// `multiplicity.max` of `parameters`, the provenance of adjacency `facts`, and under
/// `duplicates="sum"` its `first` and `last` (never after).
fn check_derived<S: ByteSource>(
    file: &Container<S>,
    facts: &AdjacencyFacts,
    parameters: &BTreeMap<String, String>,
    checked: &Checked,
    memory: &Memory,
    report: &mut Report,
) -> Result<(), ReadError> {
    let index = format!("{}.index", facts.name);
    let Some(declared) = parameters.get("multiplicity.max") else {
        return Ok(());
    };
    let scope = format!("{}.pair", facts.name);
    let get = |column: &str| checked.get(&(scope.clone(), column.to_owned()));
    let as_u64 = |b: [u8; 32]| u64::from_le_bytes(array(&b, 0));
    let sum = is_summed(parameters);
    let expected = if sum {
        // The adjacency was checked with its `edges`; one that is damaged is reported.
        let Some(edges) = get("edges") else {
            return Ok(());
        };
        let range = edges.as_ref().and_then(|s| s.range);
        range.map_or(0, |(_, max)| as_u64(max))
    } else {
        facts.multiplicity_max
    };
    if declared.parse::<u64>().ok() != Some(expected) {
        report.problem(
            Some(&index),
            format!("its provenance gives multiplicity.max {declared}, its pairs {expected}"),
        );
    }
    if sum && get("first").is_some() && get("last").is_some() {
        let first = SectionNames::new(&scope, "first");
        match first_after_last(file, &first, &SectionNames::new(&scope, "last"), memory) {
            Ok(Some(Some(row))) => report.problem(
                Some(&first.column),
                format!("row {row}: the first time is after the last"),
            ),
            Ok(Some(None)) => {}
            Ok(None) => report.unchecked.push(format!(
                "{scope}: first and last (not enough memory for their layouts and buffers)"
            )),
            Err(ColumnError::Read(e @ ReadError::Backend(_))) => return Err(e),
            Err(e) => report.problem(Some(&first.column), e.to_string()),
        }
    }
    Ok(())
}

/// The first row at which column `first` holds a later time than column `last`, two
/// timestamp columns of the same rows without nulls, already checked; `None` when their
/// layouts and buffers do not fit `memory`.
fn first_after_last<S: ByteSource>(
    file: &Container<S>,
    first: &SectionNames,
    last: &SectionNames,
    memory: &Memory,
) -> Result<Option<Option<u64>>, ColumnError> {
    // The two layouts, already checked below 16 MiB, each read and parsed; then the
    // times of `ROWS` rows of each column, or of every row when there are fewer.
    let len = |names: &SectionNames| file.get(&names.layout).map_or(0, |e| e.len);
    let bytes = ColumnLayout::read_bytes(len(first).saturating_add(len(last)));
    let Ok(mut held) = memory.reserve("verify", MemoryKind::Anonymous, bytes) else {
        return Ok(None);
    };
    let layout = |names: &SectionNames| -> Result<ColumnLayout, ColumnError> {
        let section = file.unchecked(&names.layout)?;
        let mut bytes = vec![0; small(section.len())];
        section.read_at(0, &mut bytes)?;
        ColumnLayout::parse(&bytes)
    };
    let (a, b) = (layout(first)?, layout(last)?);
    let nulls = a
        .batches()
        .iter()
        .chain(b.batches())
        .any(|x| x.null_count > 0);
    if a.rows() != b.rows() || a.batch_rows() != b.batch_rows() || a.ty() != b.ty() || nulls {
        return Err(ColumnError::Invalid(
            "first and last are not timestamps of the same rows without nulls",
        ));
    }
    if held.try_grow(2 * ROWS.min(a.rows()) * 8).is_err() {
        return Ok(None);
    }
    let (sa, sb) = (
        file.unchecked(&first.column)?,
        file.unchecked(&last.column)?,
    );
    let (mut x, mut y) = (Vec::new(), Vec::new());
    let mut left = a.rows();
    let mut row = 0;
    for (ba, bb) in a.batches().iter().zip(b.batches()) {
        let rows = left.min(a.batch_rows());
        left -= rows;
        for start in (0..rows).step_by(small(ROWS)) {
            let n = ROWS.min(rows - start);
            x.resize(small(n * 8), 0);
            y.resize(small(n * 8), 0);
            sa.read_at(ba.values.start + start * 8, &mut x)?;
            sb.read_at(bb.values.start + start * 8, &mut y)?;
            let time = |c: &[u8]| i64::from_le_bytes(array(c, 0));
            let later = x
                .chunks_exact(8)
                .zip(y.chunks_exact(8))
                .position(|(p, q)| time(p) > time(q));
            if let Some(i) = later {
                return Ok(Some(Some(row + widen(i))));
            }
            row += n;
        }
    }
    Ok(Some(None))
}

/// Checks one column, its layout and its statistics; its rows and the statistics of its
/// values, or `None` when its layout and the buffers of its check do not fit `memory`.
fn check_column<S: ByteSource>(
    file: &Container<S>,
    names: &SectionNames,
    column: &str,
    memory: &Memory,
) -> Result<Option<(u64, Option<ColumnStats>, ColumnDigest)>, ColumnError> {
    let read = |name: &str| -> Result<Vec<u8>, ColumnError> {
        let section = file.unchecked(name)?;
        let mut bytes = vec![0; small(section.len())];
        section.read_at(0, &mut bytes)?;
        Ok(bytes)
    };
    let len = file.get(&names.layout).map_or(0, |e| e.len);
    if len > MAX_LAYOUT_BYTES {
        return Err(ColumnError::Invalid("a layout section over 16 MiB"));
    }
    let bytes = ColumnLayout::read_bytes(len);
    let Ok(mut held) = memory.reserve("verify", MemoryKind::Anonymous, bytes) else {
        return Ok(None);
    };
    let layout = ColumnLayout::parse(&read(&names.layout)?)?;
    if layout.name() != column {
        return Err(ColumnError::Invalid(
            "its layout names another column than its section",
        ));
    }
    let values = ColumnReader::open(&layout, file.unchecked(&names.column)?)?;
    if held.try_grow(values.check_bytes()).is_err() {
        return Ok(None);
    }
    let (stats, digest) = values.check_values()?;
    match (&stats, file.get(&names.stats)) {
        (None, None) => {}
        (Some(computed), Some(entry)) if entry.kind == Kind::COLUMN_STATS => {
            // Its length first: a reader allocates nothing larger than the record.
            if entry.len != widen(STATS_LEN) {
                return Err(ColumnError::Invalid(
                    "a statistics section that is not 112 bytes",
                ));
            }
            let stored = read(&names.stats)?;
            ColumnStats::parse(&stored, &layout)?;
            if computed.encode()[..] != stored[..] {
                return Err(ColumnError::Invalid(
                    "its statistics are not those of its values",
                ));
            }
        }
        (Some(_), _) => return Err(ColumnError::Invalid("a numeric column without statistics")),
        (None, Some(_)) => {
            return Err(ColumnError::Invalid(
                "statistics of a column that is not numeric",
            ));
        }
    }
    Ok(Some((layout.rows(), stats, digest)))
}
