// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The text reader: each input read plain, gzipped and in zstd frames, whole or block
//! by block, at sizes that put every boundary inside lines and fields, gives the same
//! layout, rows and problems.

use crate::support;

use everygraph_core::{Memory, MemorySource, Pages, widen};
use everygraph_ingest::hooks::{
    TEXT_TUNING, TextTuning, block_buffer_bytes, open_tuned, without_fast_rows,
};
use everygraph_ingest::table::EdgeTable as _;
use everygraph_ingest::text::*;
use ruzstd::encoding::{CompressionLevel, compress_to_vec};
use support::gzip;

/// One row, every column as comparable values.
pub(crate) type Row = (
    String,
    String,
    Option<u64>,
    Option<i64>,
    Option<[Vec<u8>; 2]>,
    Vec<Vec<u8>>,
);

fn id_text(ids: &Ids, i: usize) -> String {
    match ids {
        Ids::Integer(v) => format!("#{}", v[i]),
        Ids::Signed(v) => format!("#{}", v[i]),
        Ids::String(s) => String::from_utf8_lossy(s.get(i).unwrap()).into_owned(),
    }
}

fn flatten(batches: &[Batch]) -> Vec<Row> {
    let mut rows = Vec::new();
    for b in batches {
        assert!(b.weight.as_ref().is_none_or(|c| c.len() == b.len()));
        assert!(b.time.as_ref().is_none_or(|c| c.len() == b.len()));
        assert_eq!(b.target.len(), b.len());
        for i in 0..b.len() {
            rows.push((
                id_text(&b.source, i),
                id_text(&b.target, i),
                b.weight.as_ref().map(|w| w[i].to_bits()),
                b.time.as_ref().map(|t| t[i]),
                (b.types.as_ref()).map(|t| t.each_ref().map(|t| t.get(i).unwrap().to_vec())),
                b.extra.iter().map(|e| e.get(i).unwrap().to_vec()).collect(),
            ));
        }
    }
    rows
}

fn skip_all(mut options: TextOptions) -> TextOptions {
    options.on_invalid = OnInvalid::Skip;
    options.max_problems = usize::MAX;
    options
}

pub(crate) type Read = Result<(Layout, Vec<Row>, Summary), String>;

type Reader<'a> = TextReader<MemorySource<&'a [u8]>>;

/// What `bytes` read as. The rows read 8 bytes at a time are, in every test, those that the
/// general parser alone gives, with the same problems.
pub(crate) fn read_with(bytes: &[u8], options: &TextOptions, tuning: TextTuning) -> Read {
    let read = read_by(bytes, options, tuning, |reader| reader);
    let general = read_by(bytes, options, tuning, without_fast_rows);
    assert_eq!(
        read,
        general,
        "{options:?} of {:?}",
        String::from_utf8_lossy(bytes)
    );
    read
}

/// The error is kept as its message, so that results can be compared.
fn read_by<'a>(
    bytes: &'a [u8],
    options: &TextOptions,
    tuning: TextTuning,
    parser: impl Fn(Reader<'a>) -> Reader<'a>,
) -> Read {
    let reader =
        open_tuned(MemorySource::new(bytes), options, tuning).map_err(|e| e.to_string())?;
    let reader = parser(reader);
    let mut layout = reader.layout().clone();
    layout.compression = Compression::None;
    match reader.read(|b| b) {
        Ok(out) => Ok((layout, flatten(&out.batches), out.summary)),
        Err(e) => Ok((layout, Vec::new(), of_no_row(e, options)?)),
    }
}

/// The counts of a text that is refused only because none of its rows is valid.
fn of_no_row(error: TextError, options: &TextOptions) -> Result<Summary, String> {
    let skips = options.on_invalid == OnInvalid::Skip;
    match error {
        TextError::InvalidRows(summary) if skips && summary.rows == 0 => Ok(*summary),
        error => Err(error.to_string()),
    }
}

/// As [`read_with`] for plain text, block by block in one set of buffers, piece by
/// piece: the buffers hold [`TextReader::block_memory`] bytes, and never grow.
fn read_blocks(bytes: &[u8], options: &TextOptions, tuning: TextTuning) -> Read {
    let reader =
        open_tuned(MemorySource::new(bytes), options, tuning).map_err(|e| e.to_string())?;
    let blocks = reader.blocks().unwrap().expect("plain text");
    let mut buffers = reader.block_buffers(Pages::HEAP);
    let held = block_buffer_bytes;
    assert_eq!(held(&buffers), reader.block_memory());
    let mut rows = Vec::new();
    let mut tallies = Vec::new();
    for block in 0..blocks {
        let mut pieces = reader.read_block_into(block, &mut buffers).unwrap();
        let (mut count, mut valid) = (0, 0);
        while let Some(batch) = pieces.next() {
            assert!(batch.len() <= tuning.piece_rows);
            count += 1;
            valid += batch.len();
            rows.extend(flatten(std::slice::from_ref(batch)));
        }
        assert!(
            count <= valid / tuning.piece_rows + reader.block_pieces(),
            "block {block}: {valid} rows in {count} pieces"
        );
        tallies.push(pieces.tally());
        assert_eq!(held(&buffers), reader.block_memory(), "block {block}");
    }
    let summary = reader
        .summarize(tallies)
        .or_else(|e| of_no_row(e, options))?;
    Ok((reader.layout().clone(), rows, summary))
}

pub(crate) fn read(bytes: &[u8], options: &TextOptions) -> (Layout, Vec<Row>, Summary) {
    read_with(bytes, &skip_all(options.clone()), TEXT_TUNING).unwrap()
}

/// The question that `text` leaves open.
pub(crate) fn open_question(text: &str, options: &TextOptions) -> Open {
    let source = MemorySource::new(text.as_bytes());
    match TextReader::open_within(source, options, &Memory::unlimited()) {
        Err(TextError::Open(open)) => *open,
        other => panic!("{text}: {:?}", other.map(|reader| reader.layout().clone())),
    }
}

fn int(a: u64, b: u64) -> Row {
    (
        format!("#{a}"),
        format!("#{b}"),
        None,
        None,
        None,
        Vec::new(),
    )
}

/// A zstd frame of raw blocks that declares its content size (`declared`), as libzstd
/// writes it; ruzstd's encoder does not declare it.
fn raw_frame(content: &[u8], declared: u64) -> Vec<u8> {
    // Single segment, 8-byte content size, no checksum, no dictionary.
    let mut out = [0x28, 0xB5, 0x2F, 0xFD, 0xE0].to_vec();
    out.extend_from_slice(&declared.to_le_bytes());
    let blocks: Vec<&[u8]> = if content.is_empty() {
        vec![&[]]
    } else {
        content.chunks(1000).collect()
    };
    for (i, block) in blocks.iter().enumerate() {
        let last = u32::from(i + 1 == blocks.len());
        let header = (u32::try_from(block.len()).unwrap() << 3) | last;
        out.extend_from_slice(&header.to_le_bytes()[..3]);
        out.extend_from_slice(block);
    }
    out
}

/// zstd frames of `bytes` cut every `every` bytes, with a skippable frame among them;
/// frames alternate between declared sizes (decoded in parallel) and undeclared ones
/// (streamed).
pub(crate) fn zstd_frames(bytes: &[u8], every: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, part) in bytes.chunks(every.max(1)).enumerate() {
        if i == 1 {
            out.extend_from_slice(&0x184D_2A53_u32.to_le_bytes());
            out.extend_from_slice(&3_u32.to_le_bytes());
            out.extend_from_slice(b"abc");
        }
        if i % 2 == 0 {
            out.extend_from_slice(&raw_frame(part, widen(part.len())));
        } else {
            out.extend_from_slice(&compress_to_vec(part, CompressionLevel::Fastest));
        }
    }
    if bytes.is_empty() {
        out = compress_to_vec(bytes, CompressionLevel::Fastest);
    }
    out
}

/// Tunings small enough that every boundary falls inside lines, fields and line ends.
pub(crate) fn tunings() -> Vec<TextTuning> {
    let mut all = Vec::new();
    for (chunk, step) in [
        (1, 1),
        (2, 1),
        (3, 2),
        (5, 3),
        (7, 8),
        (16, 4),
        (64, 64),
        (4096, 4096),
    ] {
        all.push(TextTuning {
            chunk,
            step,
            window: chunk * 3,
            piece: chunk.div_ceil(2),
            max_line: 80,
            piece_rows: step,
            zstd_group: widen(chunk) * 8,
        });
    }
    all
}

/// Every source of the same text, at every tuning, gives the same layout, rows and
/// problems.
pub(crate) fn assert_same_everywhere(text: &[u8], options: &TextOptions) {
    let options = skip_all(options.clone());
    let whole = text.len() + 1;
    let one_chunk = TextTuning {
        chunk: whole,
        window: whole,
        piece: whole,
        ..tunings()[0]
    };
    let expected = read_with(text, &options, one_chunk);
    let encoded: Vec<(&str, Vec<u8>)> = vec![
        ("plain", text.to_vec()),
        ("gzip", gzip(text)),
        (
            "gzip, two members",
            [gzip(&text[..text.len() / 2]), gzip(&text[text.len() / 2..])].concat(),
        ),
        ("zstd", zstd_frames(text, usize::MAX)),
        ("zstd, frames", zstd_frames(text, 11)),
    ];
    for tuning in tunings() {
        let context = format!(
            "blocks, {tuning:?}, text {:?}",
            String::from_utf8_lossy(text)
        );
        assert_eq!(read_blocks(text, &options, tuning), expected, "{context}");
    }
    for (name, bytes) in &encoded {
        for tuning in tunings() {
            let context = format!(
                "{name}, {tuning:?}, text {:?}",
                String::from_utf8_lossy(text)
            );
            assert_eq!(read_with(bytes, &options, tuning), expected, "{context}");
        }
    }
}

/// Plain edge lists read alike from every source: comment lines, CRLF and blank
/// lines are skipped, a tab or runs of spaces delimit, the last line may lack its end.
#[test]
fn an_edge_list_reads_its_rows_whatever_its_line_ends_and_spacing() {
    for (text, delimiter, rows, lines) in [
        (
            &b"# Directed graph\r\n# FromNodeId\tToNodeId\r\n0\t1\r\n0\t2\r\n\r\n7\t18446744073709551615\r\n"[..],
            Delimiter::Byte(b'\t'),
            &[int(0, 1), int(0, 2), int(7, u64::MAX)][..],
            6,
        ),
        (
            b"1 2\n  3   4  \n5 6",
            Delimiter::Whitespace,
            &[int(1, 2), int(3, 4), int(5, 6)],
            3,
        ),
    ] {
        let (layout, got, summary) = read(text, &TextOptions::default());
        assert_eq!(layout.delimiter, delimiter);
        assert_eq!(layout.header, None);
        assert_eq!(layout.all_ids(), IdType::Integer);
        assert_eq!(got, rows);
        assert_eq!(
            (summary.lines, summary.rows, summary.invalid_rows),
            (lines, widen(rows.len()), 0)
        );
        assert_same_everywhere(text, &TextOptions::default());
    }
}

#[test]
fn a_csv_with_a_header_reads_quotes_weights_times_types_and_extra_columns() {
    let text = "\u{feff}from,to,value,ts,kind,note\n\
        0xAB,\"c,d\",1.5,2024-03-02T11:04:35Z,transfer,\"say \"\"hi\"\"\"\n \
        e , f ,-2e3,2023-11-14 22:13:20,  ,\n"
        .as_bytes();
    let options = TextOptions {
        weight: Some("value".into()),
        time: Some("TS".into()),
        extra: vec!["5".into(), "note".into()],
        ..TextOptions::default()
    };
    let (layout, rows, summary) = read(text, &options);
    assert_eq!(layout.delimiter, Delimiter::Byte(b','));
    assert_eq!(layout.header.as_ref().unwrap()[0], "from");
    assert_eq!((layout.source, layout.target, layout.time), (0, 1, Some(3)));
    assert_eq!(layout.all_ids(), IdType::String);
    let row = |s: &str, t: &str, w: f64, time: i64, kind: &str, note: &str| {
        (
            s.to_owned(),
            t.to_owned(),
            Some(w.to_bits()),
            Some(time),
            None,
            [kind, note].map(|text| text.as_bytes().to_vec()).to_vec(),
        )
    };
    assert_eq!(
        rows,
        [
            row(
                "0xAB",
                "c,d",
                1.5,
                1_709_377_475_000_000,
                "transfer",
                "say \"hi\""
            ),
            row("e", "f", -2000.0, 1_700_000_000_000_000, "", ""),
        ]
    );
    assert_eq!((summary.lines, summary.rows), (3, 2));
    assert_same_everywhere(text, &options);
}

/// The types of the ends are read as the other columns are, also where they are longer than all of
/// them.
#[test]
fn the_types_of_the_ends_are_read_in_every_block() {
    let of = |row: usize| ["a person", "of a film", "x"][row % 3];
    let rows = (0..40).map(|row| (row, of(row), of(row / 3)));
    let text = rows
        .clone()
        .map(|(row, a, b)| format!("{a},{row},{b},{}\n", row % 5));
    let text = format!(
        "source_type,source,target_type,target\n{}",
        text.collect::<String>()
    );
    let expected: Vec<Row> = rows
        .map(|(row, a, b)| {
            let types = [a, b].map(|name| name.as_bytes().to_vec());
            let (source, target) = (format!("#{row}"), format!("#{}", row % 5));
            (source, target, None, None, Some(types), Vec::new())
        })
        .collect();
    let options = TextOptions::default();
    assert_eq!(read(text.as_bytes(), &options).1, expected);
    assert_same_everywhere(text.as_bytes(), &options);
}

#[test]
fn source_and_target_default_to_named_columns() {
    let (layout, rows, _) = read(b"weight;target;source\n1;2;3\n", &TextOptions::default());
    assert_eq!(layout.delimiter, Delimiter::Byte(b';'));
    assert_eq!((layout.source, layout.target), (2, 1));
    assert_eq!(rows, [int(3, 2)]);
}

/// A column whose name is empty or blank, as the index that pandas and R write first, is no
/// end unless it is asked for by its position; a table that has fewer than two others is
/// refused. Its name in messages is its position.
#[test]
fn a_first_column_without_a_name_that_counts_is_an_end_only_when_asked_for() {
    let blank = "a column without a name may be an end of each edge, or not";
    for (header, source, target, found) in [
        (",a,b", None, None, Ok([1, 2])),
        ("\"\",a,b", None, None, Ok([1, 2])),
        (" ,a,b", None, None, Ok([1, 2])),
        ("a,,b", None, None, Err(blank)),
        ("a,,b", Some("a"), None, Err(blank)),
        ("a,,b", Some("a"), Some("2"), Ok([0, 1])),
        // Only the first is passed over for its count.
        (",,a,b", None, None, Err(blank)),
        (",,a,b", Some("3"), Some("4"), Ok([2, 3])),
        (",from,to", None, None, Ok([1, 2])),
        (",a,b", Some("1"), None, Ok([0, 1])),
        (",a,b", None, Some("1"), Ok([1, 0])),
        (",a,b", Some("1"), Some("3"), Ok([0, 2])),
        (",a,b", Some("b"), None, Ok([2, 1])),
        (",a", Some("1"), None, Ok([0, 1])),
        (",a", None, None, Err(blank)),
        ("a,", None, None, Ok([0, 1])),
        ("a,,", None, None, Err(blank)),
        (
            "a,b,c",
            Some("4"),
            None,
            Err("it has 3 columns, so there is no column 4"),
        ),
        ("a,,", Some("a"), Some("2"), Ok([0, 1])),
    ] {
        let row = vec!["1"; header.split(',').count()].join(",");
        let text = format!("{header}\n{row}\n");
        let options = TextOptions {
            source: source.map(str::to_owned),
            target: target.map(str::to_owned),
            header: Header::Present,
            ..TextOptions::default()
        };
        let read = open_tuned(MemorySource::new(text.as_bytes()), &options, TEXT_TUNING);
        let ends = (read.as_ref())
            .map(|r| [r.layout().source, r.layout().target])
            .map_err(ToString::to_string);
        assert_eq!(
            ends,
            found.map_err(str::to_owned),
            "{header} {source:?} {target:?}"
        );
        if let (Ok(read), true) = (&read, header.starts_with(',')) {
            assert_eq!(read.layout().column_name(0), "column 1");
        }
    }
}

/// The first line is a header by its words or when the options say so ([the
/// cases](super::header)); then a column can be named.
#[test]
fn a_first_line_is_a_header_when_it_names_the_columns() {
    let names = |n: &[&str]| Some(n.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>());
    let header = |header| TextOptions {
        header,
        ..TextOptions::default()
    };
    for (text, options, found) in [
        (
            &b"src dst\n1 2\n"[..],
            TextOptions::default(),
            names(&["src", "dst"]),
        ),
        (b"From,To\n", TextOptions::default(), names(&["From", "To"])),
        (
            b"a|b\n0xa1|0xb2\n",
            TextOptions::default(),
            names(&["a", "b"]),
        ),
        (b"1 2\n", TextOptions::default(), None),
        (b"x y\n1 2\n", header(Header::Present), names(&["x", "y"])),
        (b"from to\n1 2\n", header(Header::Absent), None),
    ] {
        let shown = String::from_utf8_lossy(text);
        assert_eq!(read(text, &options).0.header, found, "{shown}");
    }
    let absent = header(Header::Absent);
    assert_eq!(
        read(b"from to\n1 2\n", &absent).1,
        [
            ("from".into(), "to".into(), None, None, None, vec![]),
            ("1".into(), "2".into(), None, None, None, vec![])
        ]
    );
    let named = TextOptions {
        source: Some("y".into()),
        target: Some("x".into()),
        ..TextOptions::default()
    };
    assert_eq!(read(b"x y\n1 2\n", &named).1, [int(2, 1)]);
}

#[test]
fn a_header_alone_has_no_rows_and_a_text_without_one_is_refused() {
    for text in [
        &b""[..],
        b"\n\n",
        b"# only a comment\n",
        b"\xEF\xBB\xBF",
        b" \t\r\n ",
    ] {
        for header in [Header::Auto, Header::Present, Header::Absent] {
            let options = TextOptions {
                header,
                ..TextOptions::default()
            };
            assert_eq!(
                read_with(text, &options, TEXT_TUNING).unwrap_err(),
                "it is empty: there is no header and no row to read",
                "{text:?}"
            );
            assert_same_everywhere(text, &options);
        }
    }
    let (layout, rows, summary) = read(b"from,to\r\n", &TextOptions::default());
    assert_eq!(layout.header.unwrap().len(), 2);
    assert!(rows.is_empty());
    assert_eq!(summary.lines, 1);
    let (layout, rows, _) = read(b"source\ttarget", &TextOptions::default());
    assert!(layout.header.is_some() && rows.is_empty());
}

#[test]
fn integer_ids_reject_overflow_instead_of_wrapping() {
    let text = b"18446744073709551615 0\n18446744073709551616 0\n99999999999999999999x 0\n-1 0\n";
    let options = TextOptions {
        ids: IdType::Integer,
        ..TextOptions::default()
    };
    let (_, rows, summary) = read(text, &options);
    assert_eq!(rows, [int(u64::MAX, 0)]);
    let kinds: Vec<_> = summary.problems.iter().map(|p| (p.line, p.kind)).collect();
    assert_eq!(
        kinds,
        [
            (2, ProblemKind::TooLarge),
            (3, ProblemKind::NotAnInteger),
            (4, ProblemKind::Negative)
        ]
    );
    assert_eq!(
        summary.problems[2].to_string(),
        "column 1 is negative, in a column of unsigned integers"
    );
    assert_eq!(
        summary.problems[0].to_string(),
        "column 1 is larger than 18446744073709551615"
    );
    assert_eq!(summary.problems[0].span, Some(0..20));
}

#[test]
fn auto_ids_fall_back_to_strings() {
    let (layout, rows, _) = read(b"1 2\n3 x\n", &TextOptions::default());
    assert_eq!(layout.all_ids(), IdType::String);
    assert_eq!(rows[1].1, "x");
    // An id too large for 64 bits is a string to detection, not an error.
    assert_eq!(
        read(b"1 99999999999999999999\n", &TextOptions::default())
            .0
            .all_ids(),
        IdType::String
    );
}

#[test]
fn signed_ids_reject_values_outside_i64() {
    let text = b"9223372036854775807 0\n9223372036854775808 0\n-9223372036854775808 -0\n\
        -9223372036854775809 0\n- 0\n99999999999999999999 0\n";
    let options = TextOptions {
        ids: IdType::Signed,
        ..TextOptions::default()
    };
    let (_, rows, summary) = read(text, &options);
    let rows: Vec<_> = rows.iter().map(|r| (r.0.as_str(), r.1.as_str())).collect();
    assert_eq!(
        rows,
        [
            ("#9223372036854775807", "#0"),
            ("#-9223372036854775808", "#0")
        ]
    );
    let kinds: Vec<_> = summary.problems.iter().map(|p| (p.line, p.kind)).collect();
    assert_eq!(
        kinds,
        [
            (2, ProblemKind::OutsideI64),
            (4, ProblemKind::OutsideI64),
            (5, ProblemKind::NoValue),
            (6, ProblemKind::OutsideI64)
        ]
    );
    assert_eq!(
        summary.problems[0].to_string(),
        "column 1 is not between -9223372036854775808 and 9223372036854775807"
    );
}

/// A small unsigned value, one above `i64::MAX`, or a negative one.
fn decimal_id() -> impl proptest::strategy::Strategy<Value = i128> {
    proptest::prop_oneof![
        0_i128..1000,
        (1_i128 << 63)..(1_i128 << 64),
        i128::from(i64::MIN)..0,
    ]
}

proptest::proptest! {
    #![proptest_config(everygraph_oracle::strategies::config(64))]

    /// Auto detection of decimal identifiers: unsigned when none is negative, signed
    /// when some are and all fit in an `i64`, text that says why when they mix negative
    /// values with values above `i64::MAX`. Every row reads back as written.
    #[test]
    fn auto_ids_choose_the_integer_type_that_holds_every_value(
        rows in proptest::collection::vec([decimal_id(), decimal_id()], 1..30)
    ) {
        let text: String = rows.iter().map(|r| format!("{},{}\n", r[0], r[1])).collect();
        let (layout, read_rows, summary) = read(text.as_bytes(), &TextOptions::default());
        let values = || rows.iter().flatten();
        let negative = values().any(|&v| v < 0);
        let above_i64 = values().any(|&v| v > i128::from(i64::MAX));
        let (ids, mark) = match (negative, above_i64) {
            (false, _) => (IdType::Integer, "#"),
            (true, false) => (IdType::Signed, "#"),
            (true, true) => (IdType::String, ""),
        };
        proptest::prop_assert_eq!(layout.all_ids(), ids);
        proptest::prop_assert_eq!(layout.ids[0].note().is_some(), negative && above_i64);
        proptest::prop_assert_eq!(summary.invalid_rows, 0);
        let expected: Vec<_> = rows
            .iter()
            .map(|r| (format!("{mark}{}", r[0]), format!("{mark}{}", r[1])))
            .collect();
        let got: Vec<_> = read_rows.into_iter().map(|r| (r.0, r.1)).collect();
        proptest::prop_assert_eq!(got, expected);
    }
}

/// A decimal identifier as it is usually written, or with zeros first.
fn written_id() -> impl proptest::strategy::Strategy<Value = String> {
    use proptest::strategy::Strategy as _;
    proptest::prop_oneof![
        8 => decimal_id().prop_map(|v| v.to_string()),
        1 => "-?0{1,3}[0-9]{0,3}",
    ]
}

proptest::proptest! {
    #![proptest_config(everygraph_oracle::strategies::config(256))]

    /// Two identifiers that are written in two ways are never one, `-0` apart, which is 0:
    /// a row that is read gives back what is written in it, in the lines that choose the
    /// type and after them, in either column, quoted or not; and the only other rows are
    /// invalid ones.
    #[test]
    fn a_row_gives_back_its_identifiers_as_they_are_written(
        rows in proptest::collection::vec([written_id(), written_id()], 1..8),
        late in proptest::bool::ANY,
        quoted in proptest::bool::ANY,
    ) {
        let quote = if quoted { "\"" } else { "" };
        let before = if late { 100 } else { 0 };
        let first = [String::from("1"), String::from("2")];
        let rows: Vec<_> = std::iter::repeat_n(&first, before).chain(&rows).collect();
        let text: String = rows
            .iter()
            .enumerate()
            .map(|(i, [s, t])| format!("{quote}{s}{quote},{quote}{t}{quote},{i}\n"))
            .collect();
        let options = TextOptions {
            time: Some("3".into()),
            time_unit: Some(TimeUnit::Microseconds),
            ..TextOptions::default()
        };
        let (layout, read_rows, summary) = read(text.as_bytes(), &options);
        for (source, target, _, row, ..) in &read_rows {
            let row = rows[usize::try_from(row.unwrap()).unwrap()];
            for (id, written) in [source, target].into_iter().zip(row) {
                let id = id.trim_start_matches('#');
                proptest::prop_assert!(id == written || (id, written.as_str()) == ("0", "-0"));
            }
        }
        let invalid = usize::try_from(summary.invalid_rows).unwrap();
        proptest::prop_assert_eq!(read_rows.len() + invalid, rows.len());
        proptest::prop_assert!(layout.all_ids() != IdType::String || invalid == 0);
    }
}

/// A name that the reader may take for something else: blanks at its ends, quotes,
/// delimiters, the marks of a comment, a number, a word for a missing value.
fn odd_name() -> impl proptest::strategy::Strategy<Value = String> {
    use proptest::strategy::Strategy as _;
    let characters = proptest::sample::select(
        " \t\r\",;|#%'\\=aZ019.-+_\u{feff}\u{e9}\u{a0}"
            .chars()
            .collect::<Vec<_>>(),
    );
    let made = proptest::collection::vec(characters, 1..6).prop_map(String::from_iter);
    let known = proptest::sample::select(vec![
        "007",
        "1e3",
        "-0",
        "0x1F",
        "NA",
        "null",
        "nan",
        "source",
        "target",
        "c",
        "p",
        "#",
        "%%MatrixMarket",
        "\"\"",
        "550E8400-E29B-41D4-A716-446655440000",
    ]);
    proptest::prop_oneof![3 => made, 1 => known.prop_map(str::to_owned)]
}

/// The table of edges that an export writes as CSV, with the ends `rows`, by way of a file
/// that the test `test` alone writes.
fn written(test: &str, rows: &[[String; 2]]) -> Vec<u8> {
    use everygraph_io::table::{Format, TableWriter, Type, Values};
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("{test}-{}.csv", std::process::id()));
    let file = std::fs::File::create(&path).unwrap();
    let columns = [("source", Type::Text(false)), ("target", Type::Text(false))];
    let memory = Memory::unlimited();
    let mut table = TableWriter::create(file, Format::Csv, &columns, &[], &memory).unwrap();
    let ends = [0, 1].map(|at| -> Vec<_> { rows.iter().map(|r| Some(r[at].clone())).collect() });
    table
        .write(&[Values::Text(&ends[0]), Values::Text(&ends[1])])
        .unwrap();
    table.finish().unwrap();
    let text = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    text
}

proptest::proptest! {
    #![proptest_config(everygraph_oracle::strategies::config(256))]

    /// The table of edges that an export writes as CSV gives back every name as it is, in
    /// either column and in any row: the reader and the writer have one rule.
    #[test]
    fn a_written_table_of_edges_gives_back_its_names(
        rows in proptest::collection::vec([odd_name(), odd_name()], 1..20)
    ) {
        let options = TextOptions { ids: IdType::String, ..TextOptions::default() };
        let (_, read_rows, summary) = read(&written("names", &rows), &options);
        proptest::prop_assert_eq!(summary.invalid_rows, 0);
        let got: Vec<_> = read_rows.into_iter().map(|r| [r.0, r.1]).collect();
        proptest::prop_assert_eq!(got, rows);
    }
}

/// Two names that differ only in a zero at the start stay two when nothing says how the
/// written table is read.
#[test]
fn a_written_table_with_a_zero_first_is_read_as_text() {
    let rows = [["007", "7"], ["7", "8"]].map(|ends| ends.map(str::to_owned));
    let (layout, got, _) = read(&written("zero-first", &rows), &TextOptions::default());
    assert_eq!(layout.all_ids(), IdType::String);
    let got: Vec<_> = got.into_iter().map(|r| [r.0, r.1]).collect();
    assert_eq!(got, rows);
}

/// The first lines that hold an identifier with a zero first make both columns text, and
/// the note says which; after them its row is invalid, and says the same. `0` and `-0`
/// are integers, and `+1` and `00x` are text of their own.
#[test]
fn an_identifier_that_starts_with_a_zero_is_not_an_integer() {
    let says = |id: &str, integer: &str| {
        format!("{id} starts with a zero: as an integer it would be {integer}")
    };
    let long = format!("0{}", "1".repeat(200));
    for (id, note) in [
        ("0", None),
        ("-0", None),
        ("00", Some(says("00", "0"))),
        ("00100", Some(says("00100", "100"))),
        ("-01", Some(says("-01", "-1"))),
        ("-00", Some(says("-00", "0"))),
        (&*long, Some("an identifier starts with a zero".to_owned())),
        ("+1", None),
        ("00x", None),
    ] {
        for line in [format!("{id},7\n"), format!("7,\"{id}\"\n")] {
            for header in ["", "zip_from,zip_to\n"] {
                let text = format!("{header}20121,100\n{line}");
                let (layout, rows, summary) = read(text.as_bytes(), &TextOptions::default());
                assert_eq!(layout.ids[0].note(), note.as_deref(), "{text}");
                assert_eq!((rows.len(), summary.invalid_rows), (2, 0), "{text}");
                let integers = matches!(id, "0" | "-0");
                assert_eq!(layout.all_ids() != IdType::String, integers, "{text}");
            }
            let first = "20121,100\n".repeat(100);
            let text = format!("{first}{line}00,000\n1,x\n");
            let (layout, _, summary) = read(text.as_bytes(), &TextOptions::default());
            assert_eq!(
                (layout.all_ids(), layout.ids[0].note()),
                (IdType::Integer, None)
            );
            let problem = &summary.problems[0];
            let (rows, identifiers) = match &note {
                Some(note) => {
                    assert_eq!(problem.kind, ProblemKind::LeadingZero, "{id}");
                    assert_eq!((problem.line, &problem.to_string()), (101, note), "{id}");
                    (2, 3)
                }
                None => (1, 2),
            };
            let zeros = LeadingZeros { rows, identifiers };
            assert_eq!(summary.leading_zeros, zeros, "{id}");
            assert_same_everywhere(
                format!("1,2\n{line}00,000\n").as_bytes(),
                &TextOptions {
                    ids: IdType::Integer,
                    ..TextOptions::default()
                },
            );
        }
    }
    // Only the sources and the targets are identifiers.
    let (layout, rows, _) = read(b"1,2,007,x\n", &TextOptions::default());
    assert_eq!((layout.ids[0].note(), &rows[..]), (None, &[int(1, 2)][..]));
    // Asked for as text, every identifier is kept and there is nothing to say.
    let text = TextOptions {
        ids: IdType::String,
        ..TextOptions::default()
    };
    let (layout, rows, _) = read(b"00100,100\n", &text);
    assert_eq!(layout.ids[0].note(), None);
    assert_eq!((&*rows[0].0, &*rows[0].1), ("00100", "100"));
}

/// Of a file of two types of node each column is read by itself: its type, the words that say why
/// it is text, and a decimal that is an integer. One type for both is what the caller asks for.
#[test]
fn each_of_two_types_of_node_has_its_own_identifiers() {
    let read = |rows: &str, ids| {
        let text = format!("% bip unweighted\n{rows}");
        let options = TextOptions {
            ids,
            ..TextOptions::default()
        };
        read(text.as_bytes(), &options)
    };
    use IdType::{Auto, Integer, Signed, String as Text};
    let hash = "0x00112233445566778899aabbccddeeff00112233";
    for (rows, ids, notes, first) in [
        ("1 1\n1 2\n", [Integer, Integer], [None, None], ["#1", "#1"]),
        ("1 b\n2 c\n", [Integer, Text], [None, None], ["#1", "b"]),
        ("a -1\nb 2\n", [Text, Signed], [None, None], ["a", "#-1"]),
        (
            "007 1\n8 2\n",
            [Text, Integer],
            [
                Some("007 starts with a zero: as an integer it would be 7"),
                None,
            ],
            ["007", "#1"],
        ),
        // `10.0` is 10 in its column, whatever the other says.
        (
            "10.0 1.5\n2.0 2.5\n",
            [Integer, Text],
            [None, None],
            ["#10", "1.5"],
        ),
        (
            "1.5 10.0\n2.5 2.0\n",
            [Text, Integer],
            [None, None],
            ["1.5", "#10"],
        ),
        (
            &format!("{hash} 1\n"),
            [Text, Integer],
            [None, None],
            [hash, "#1"],
        ),
    ] {
        let (layout, got, summary) = read(rows, Auto);
        assert_eq!(layout.ids.each_ref().map(|of| of.read), ids, "{rows}");
        assert_eq!(layout.ids.each_ref().map(|of| of.note()), notes, "{rows}");
        assert_eq!([&*got[0].0, &*got[0].1], first, "{rows}");
        assert_eq!(summary.invalid_rows, 0, "{rows}");
        assert!(!layout.may_be_two_types, "{rows}");
        let (layout, got, _) = read("1 1\n1 2\n", Text);
        assert_eq!(layout.ids.map(|of| of.read), [Text, Text]);
        assert_eq!([&*got[0].0, &*got[0].1], ["1", "1"]);
    }
    // A row that does not fit the type of its column is invalid.
    let late = format!("{}x 1\n", "1 b\n".repeat(120));
    let (.., summary) = read(&late, Auto);
    let problem = &summary.problems[0];
    assert_eq!((summary.invalid_rows, problem.line), (1, 122));
    assert_eq!(problem.kind, ProblemKind::NotAnInteger);
    // A row that holds the words is a row.
    let rows = self::read(b"1 % bip\n1 1 1\n", &TextOptions::default()).1;
    assert_eq!(rows.len(), 2);
}

/// A first line that declares Matrix Market is refused when the text is opened, and one that
/// declares two types of node (KONECT's `% bip`) makes them two, whatever its case, its line end,
/// a byte order mark, its compression and what was asked of its columns. A comment that only
/// looks like one, and one that is not on the first line, is a comment.
#[test]
fn a_first_line_says_another_format_or_two_types_of_node() {
    let sizes = "4 9 3\n1 2 1\n2 3 1\n4 9 1\n";
    let bom = "\u{feff}";
    for (first, refused) in [
        (
            "%%MatrixMarket matrix coordinate real general\n",
            Some("market"),
        ),
        (
            "%%matrixmarket MATRIX coordinate pattern symmetric\r\n",
            Some("market"),
        ),
        ("%%MATRIXMARKET\n", Some("market")),
        (
            "%%MatrixMarket\tmatrix array real general\n",
            Some("market"),
        ),
        ("% bip unweighted\n", Some("types")),
        ("% BIP Weighted\r\n", Some("types")),
        ("%\tbip\n", Some("types")),
        ("%bip posweighted\n", Some("types")),
        ("% sym unweighted\n", None),
        ("% asym positive\n", None),
        ("% bipartite unweighted\n", None),
        ("% bip is the short name of the paper\n", None),
        ("% bip two words\n", None),
        ("# bip unweighted\n", None),
        ("% MatrixMarket matrix coordinate\n", None),
        ("%%MatrixMarketing data\n", None),
        ("% From SuiteSparse, once %%MatrixMarket\n", None),
        ("% sym unweighted\n% bip unweighted\n", None),
        ("", None),
    ] {
        for mark in ["", bom] {
            let text = format!("{mark}{first}{sizes}").into_bytes();
            let encoded = [gzip(&text), zstd_frames(&text, 11), text];
            let named = TextOptions {
                header: Header::Absent,
                comments: true,
                ids: IdType::String,
                ..TextOptions::default()
            };
            for bytes in &encoded {
                for options in [&TextOptions::default(), &named] {
                    let opened = TextReader::open_within(
                        MemorySource::new(&bytes[..]),
                        options,
                        &Memory::unlimited(),
                    );
                    let found = match opened {
                        Err(TextError::Format(Format::MatrixMarket, _)) => Some("market"),
                        opened => {
                            let reader = opened.unwrap();
                            let rows = reader.read(|b| b.len()).unwrap().summary.rows;
                            assert_eq!(rows, 4, "{first:?}");
                            let types = reader.layout().node_types.as_ref();
                            types.map(|types| {
                                assert_eq!(types.from, TypesFrom::Comment);
                                assert_eq!(types.names, ["left", "right"]);
                                "types"
                            })
                        }
                    };
                    assert_eq!(found, refused, "{first:?}");
                }
            }
        }
    }
}

#[test]
fn hex_ids_read_with_or_without_0x_and_refuse_what_is_not_64_bit_hex() {
    let options = TextOptions {
        ids: IdType::Hex,
        ..TextOptions::default()
    };
    let (_, rows, summary) = read(
        b"0x1f FF\n0Xffffffffffffffff 0\n0x 1\n0x10000000000000000 1\nzz 1\n",
        &options,
    );
    assert_eq!(rows, [int(31, 255), int(u64::MAX, 0)]);
    let kinds: Vec<_> = summary.problems.iter().map(|p| p.kind).collect();
    assert_eq!(
        kinds,
        [
            ProblemKind::NotHex,
            ProblemKind::TooLarge,
            ProblemKind::NotHex
        ]
    );
}

#[test]
fn refuse_reads_everything_then_refuses() {
    let text = b"a,b\n1,2\n3\n4,5,6\n7,8\n";
    let reader = TextReader::open_within(
        MemorySource::new(&text[..]),
        &TextOptions::default(),
        &Memory::unlimited(),
    )
    .unwrap();
    let Err(TextError::InvalidRows(summary)) = reader.read(|b| b.len()) else {
        panic!("expected InvalidRows");
    };
    assert_eq!(
        (summary.lines, summary.rows, summary.invalid_rows),
        (5, 2, 2)
    );
    assert_eq!(
        summary.problems[0].to_string(),
        "1 field where the header has 2"
    );
    assert_eq!(
        summary.problems[1].to_string(),
        "3 fields where the header has 2"
    );
    assert_eq!(
        TextError::InvalidRows(summary).to_string(),
        "2 lines are not valid rows"
    );
}

/// Every invalid row is counted and the first problems kept, in a whole read and in the
/// tallies of its blocks recorded in any order and more than once, which keep no more
/// than the first problems of the input across blocks.
#[test]
fn problems_are_capped_but_all_counted() {
    let text: Vec<u8> = (0..150)
        .flat_map(|i| if i % 3 == 1 { &b"x\n"[..] } else { b"1 2\n" })
        .copied()
        .collect();
    let options = TextOptions {
        on_invalid: OnInvalid::Skip,
        max_problems: 3,
        ..TextOptions::default()
    };
    let tuning = TextTuning {
        chunk: 7,
        ..tunings()[3]
    };
    let reader = open_tuned(MemorySource::new(text.as_slice()), &options, tuning).unwrap();
    let summary = reader.read(|_| ()).unwrap().summary;
    assert_eq!(summary.invalid_rows, 50);
    assert_eq!(
        summary.problems.iter().map(|p| p.line).collect::<Vec<_>>(),
        [2, 5, 8]
    );
    assert_eq!(
        summary.problems[0].to_string(),
        "1 field where the first row has 2"
    );
    let blocks = reader.blocks().unwrap().expect("plain text");
    let mut buffers = reader.block_buffers(Pages::HEAP);
    let mut tallies = reader.tallies(blocks);
    // Last to first, then again.
    for (i, block) in (0..blocks).rev().chain(0..blocks).enumerate() {
        let tally = reader.read_block_into(block, &mut buffers).unwrap().tally();
        assert_eq!(tallies.record(block, tally), i < blocks, "{block}");
    }
    assert_eq!(reader.summarize(tallies.into_tallies()).unwrap(), summary);
}

#[test]
fn columns_that_do_not_exist() {
    let open = |text: &'static [u8], options: TextOptions| {
        TextReader::open_within(MemorySource::new(text), &options, &Memory::unlimited()).map(|_| ())
    };
    let named = |n: &str| TextOptions {
        weight: Some(n.into()),
        ..TextOptions::default()
    };
    assert!(matches!(
        open(b"from,to\n", named("value")),
        Err(TextError::UnknownColumn { .. })
    ));
    assert!(matches!(
        open(
            b"1,2\n",
            TextOptions {
                header: Header::Absent,
                ..named("value")
            }
        ),
        Err(TextError::NoHeader { .. })
    ));
    // Under `Header::Auto` a name asked for does not make a first line of numbers a
    // header: it is data, unless it holds every name asked. A first line with text can
    // be a header, and is taken as one: a name it lacks is refused with the names it has.
    // A line whose fields are exactly the names asked (`2020,2021`) is a header. The only
    // line of a text is one when it holds a name asked for.
    for (text, name, header) in [
        (&b"1 2 5\n2 3 6\n"[..], "w", false),
        (b"1\t2\t-0.5e3\n", "w", false),
        (b"0x1f 0x2A 3\n", "w", false),
        (b"u v w\n1 2 3\n", "w", true),
        (b"id1,id2,w2\n1,2,0.5\n", "w", true),
        (b"a,b,W\nx,y,z\n", "w", true),
        (b"user_id,friend_id\nalice,bob\n", "user", true),
        (b"a,b,w", "w", true),
        (b"a,b,c\n", "w", false),
    ] {
        let found = open(text, named(name));
        let shown = String::from_utf8_lossy(text);
        if header {
            assert!(
                matches!(found, Ok(()) | Err(TextError::UnknownColumn { .. })),
                "{shown}: {found:?}"
            );
        } else {
            let error = found.unwrap_err();
            assert!(matches!(error, TextError::NoHeader { .. }), "{shown}");
            assert_eq!(
                error.to_string(),
                format!("it has no header, so there is no column named {name}")
            );
        }
    }
    let years = TextOptions {
        source: Some("2020".into()),
        target: Some("2021".into()),
        ..TextOptions::default()
    };
    assert!(open(b"2020,2021\n1,2\n", years).is_ok());
}

/// A number names the column that the header calls so, else the one at that position, from
/// 1; and asking for a position does not make the first row a header.
#[test]
fn a_column_is_found_by_its_name_and_else_by_its_position() {
    let found = |text: &str, [source, target, weight]: [&str; 3]| {
        let options = TextOptions {
            source: Some(source.into()),
            target: Some(target.into()),
            weight: Some(weight.into()),
            ..TextOptions::default()
        };
        let reader = open_tuned(MemorySource::new(text.as_bytes()), &options, TEXT_TUNING);
        let reader = reader.map_err(|e| e.to_string())?;
        let layout = reader.layout();
        let columns = [layout.source, layout.target, layout.weight.unwrap()];
        Ok((
            layout.header.is_some(),
            columns.map(|c| layout.column_name(c)),
        ))
    };
    let names = |names: [&str; 3]| names.map(str::to_owned);
    for (text, asked, said) in [
        (
            "1 2 3\n4 5 6\n",
            ["1", "2", "3"],
            Ok((false, names(["column 1", "column 2", "column 3"]))),
        ),
        (
            "3 2 1\n4 5 6\n",
            ["2", "3", "1"],
            Ok((false, names(["column 2", "column 3", "column 1"]))),
        ),
        (
            "a,b,1\nc,d,2\n",
            ["1", "2", "3"],
            Ok((false, names(["column 1", "column 2", "column 3"]))),
        ),
        (
            "from,to,3,w\n1,2,4,5\n",
            ["1", "2", "3"],
            Ok((true, names(["from", "to", "3"]))),
        ),
        (
            "from,to,x,3\n1,2,4,5\n",
            ["1", "TO", "3"],
            Ok((true, names(["from", "to", "3"]))),
        ),
        (
            "from,to,x,3\n1,2,4,5\n",
            ["from", "2", "4"],
            Ok((true, names(["from", "to", "3"]))),
        ),
        (
            "2020,2021,5\n1,2,3\n",
            ["2020", "2021", "5"],
            Ok((true, names(["2020", "2021", "5"]))),
        ),
        (
            "1 2 3\n",
            ["1", "2", "7"],
            Err("it has 3 columns, so there is no column 7".to_owned()),
        ),
        (
            "from,to\n1,2\n",
            ["1", "2", "3"],
            Err("it has 2 columns, so there is no column 3".to_owned()),
        ),
        (
            "from,to\n1,2\n",
            ["1", "2", "0"],
            Err("it has no column named 0".to_owned()),
        ),
        (
            "1,2\n",
            ["1", "2", "+1"],
            Err("it has no header, so there is no column named +1".to_owned()),
        ),
    ] {
        assert_eq!(found(text, asked), said, "{text} {asked:?}");
    }
    // The target is the second column when it is not asked for, and there must be one.
    let alone = read_with(b"1\n2\n", &TextOptions::default(), TEXT_TUNING);
    assert_eq!(
        alone.unwrap_err(),
        "it has 1 column, so there is no column 2"
    );
}

#[test]
fn lines_too_long_are_invalid_rows_and_do_not_shift_line_numbers() {
    let mut text = b"1 2\n".to_vec();
    text.extend(std::iter::repeat_n(b'9', 100));
    text.extend_from_slice(b" 1\n3 4\n");
    text.extend(std::iter::repeat_n(b'8', 100));
    let (_, _, summary) =
        read_with(&text, &skip_all(TextOptions::default()), tunings()[2]).unwrap();
    let kinds: Vec<_> = summary.problems.iter().map(|p| (p.line, p.kind)).collect();
    assert_eq!(
        kinds,
        [
            (2, ProblemKind::LineTooLong { limit: 80 }),
            (4, ProblemKind::LineTooLong { limit: 80 })
        ]
    );
    assert_eq!(summary.rows, 2);
    assert_same_everywhere(&text, &TextOptions::default());
}

/// A block is read in no more pieces than [`TextReader::block_pieces`] counts beyond one
/// for each `piece_rows` of its rows, and in far more than one beyond them: text
/// identifiers of every length up to the longest line, whose pieces end where the
/// strings have no room for one more line (a piece a line, for lines above half the
/// longest).
#[test]
fn a_block_of_strings_is_read_in_the_pieces_counted() {
    let tuning = TextTuning {
        chunk: 4096,
        step: 64,
        max_line: 80,
        piece_rows: 5,
        ..TEXT_TUNING
    };
    let options = TextOptions {
        header: Header::Absent,
        ids: IdType::String,
        ..TextOptions::default()
    };
    let mut most = 0;
    for len in 4..=80 {
        let line = format!("{} b\n", "a".repeat(len - 3));
        let text = line.repeat(3 * 4096 / len);
        let reader = open_tuned(MemorySource::new(text.as_bytes()), &options, tuning).unwrap();
        let mut buffers = reader.block_buffers(Pages::HEAP);
        for block in 0..reader.blocks().unwrap().unwrap() {
            let mut pieces = reader.read_block_into(block, &mut buffers).unwrap();
            let (mut count, mut rows) = (0, 0);
            while let Some(batch) = pieces.next() {
                count += 1;
                rows += batch.len();
            }
            let beyond = count - rows / tuning.piece_rows;
            assert!(beyond <= reader.block_pieces(), "lines of {len}: {beyond}");
            most = most.max(beyond);
        }
        assert_eq!(reader.block_pieces(), 107);
    }
    assert_eq!(most, 76);
    // Without a column of strings a piece ends at its rows alone.
    let integers = TextOptions {
        ids: IdType::Integer,
        ..options
    };
    let reader = open_tuned(MemorySource::new(b"1 2\n".as_slice()), &integers, tuning).unwrap();
    assert_eq!(reader.block_pieces(), 1);
}

#[test]
fn every_source_and_tuning_agree_on_generated_inputs() {
    const TOKENS: &[&str] = &[
        "1",
        "22",
        "x",
        " ",
        "\t",
        ",",
        "\"",
        "\"\"",
        "\r",
        "\n",
        "\n",
        "\n",
        "#",
        "%",
        "-",
        ".5",
        "1,2,3\n",
        "4\t\"5\"\t6\n",
        "7 \"8\" 9\n",
        "2024-01-02",
        "18446744073709551616",
        "-9223372036854775809",
        "-7",
        "aaaaaaaaaaaaaaaaaaaa",
    ];
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let csv = TextOptions {
        delimiter: Delimiter::Byte(b','),
        header: Header::Absent,
        weight: Some("3".into()),
        ..TextOptions::default()
    };
    let ws = TextOptions {
        delimiter: Delimiter::Whitespace,
        ids: IdType::Integer,
        time: Some("3".into()),
        ..TextOptions::default()
    };
    let strings = TextOptions {
        delimiter: Delimiter::Byte(b'\t'),
        ids: IdType::String,
        extra: vec!["3".into()],
        ..TextOptions::default()
    };
    let signed = TextOptions {
        delimiter: Delimiter::Byte(b','),
        header: Header::Absent,
        ids: IdType::Signed,
        ..TextOptions::default()
    };
    for case in 0..160 {
        let len = usize::try_from(next() % 60).unwrap();
        let text: String = (0..len)
            .map(|_| TOKENS[usize::try_from(next() % widen(TOKENS.len())).unwrap()])
            .collect();
        // Half of them start with a whole row, so that the others are of three fields.
        let first = ["1,2,3\n", "1 2 3\n", "1\t2\t3\n", "1,-2,3\n"][case % 4];
        let text = if case % 8 < 4 {
            text
        } else {
            format!("{first}{text}")
        };
        let options = [&csv, &ws, &strings, &signed][case % 4];
        assert_same_everywhere(text.as_bytes(), options);
    }
}

/// A field of a row of numbers: of every length, and now and then one that is no number.
fn field() -> impl proptest::strategy::Strategy<Value = String> {
    use proptest::strategy::Strategy as _;
    proptest::prop_oneof![
        8 => (proptest::num::u64::ANY, 0..64_u32).prop_map(|(v, s)| (v >> s).to_string()),
        2 => (proptest::num::i64::ANY, 0..64_u32).prop_map(|(v, s)| (v >> s).to_string()),
        1 => proptest::sample::select(vec![
            "", "0", "00", "-0", "-", "18446744073709551616", "1.5", "\"1\"", "\"", "x", "+1",
            "2024-01-02", "9007199254740993", "\u{e9}", "0x1f", "1 ",
        ])
        .prop_map(str::to_owned),
    ]
}

proptest::proptest! {
    #![proptest_config(everygraph_oracle::strategies::config(256))]

    /// Rows of every separator, line end and type of identifier, with a weight and a time or
    /// without, read 8 bytes at a time and by the general parser ([`read_with`]) alike.
    #[test]
    fn rows_read_8_bytes_at_a_time_are_those_of_the_general_parser(
        rows in proptest::collection::vec(
            (proptest::collection::vec(field(), 4), 0..12_usize, 0..12_usize), 1..12),
        separator in proptest::sample::select(vec![" ", "\t", ",", ", ", ";", "  ", "x", "T"]),
        ids in proptest::sample::select(vec![
            IdType::Auto, IdType::Integer, IdType::Signed, IdType::Hex, IdType::String,
        ]),
        columns in proptest::bool::ANY,
        bytes in proptest::sample::select(vec![7, 64, 4096_usize]),
    ) {
        let mut text = format!("1{separator}2{separator}3{separator}4\n");
        for (fields, length, end) in rows {
            // Most rows have the four fields of the first one.
            let length = if length < 3 { length + 1 } else { 4 };
            text += &fields[..length].join(separator);
            text += ["\r\n", " \n", "\r \n", "\n\n", "\t\n"].get(end).unwrap_or(&"\n");
        }
        let options = skip_all(TextOptions {
            header: Header::Absent,
            // A letter is a delimiter only where it is asked for.
            delimiter: match separator.as_bytes() {
                [letter] if letter.is_ascii_alphabetic() => Delimiter::Byte(*letter),
                _ => Delimiter::Auto,
            },
            ids,
            weight: columns.then(|| "3".to_owned()),
            time: columns.then(|| "4".to_owned()),
            extra: if columns { Vec::new() } else { vec!["4".to_owned()] },
            ..TextOptions::default()
        });
        let tuning = TextTuning { chunk: bytes, step: 8, max_line: 90, piece_rows: 3, ..TEXT_TUNING };
        let whole = read_with(text.as_bytes(), &options, TEXT_TUNING);
        let _ = read_with(text.as_bytes(), &options, tuning);
        proptest::prop_assert_eq!(read_blocks(text.as_bytes(), &options, TEXT_TUNING), whole);
    }
}

/// A byte order mark changes nothing of a text, whatever its length: also of one that ends
/// where the sample of its layout does, or goes on after it, and whose first row is longer.
/// It fails when the sample is taken to hold as much after the mark as without it.
#[test]
fn a_byte_order_mark_changes_nothing_of_a_long_text() {
    const SAMPLE: usize = 64 << 10;
    let long = format!("1,2,{}\n3,4,b\n", "a".repeat(SAMPLE)).repeat(2);
    let lengths = (SAMPLE - 8..=SAMPLE + 8).chain([5 * SAMPLE]);
    // The last row fills the length, with no end of its own.
    let texts =
        lengths.map(|n| format!("{}3,{}", "1,2\n".repeat(n / 4 - 3), "4".repeat(10 + n % 4)));
    for text in texts.chain([long]) {
        let options = skip_all(TextOptions::default());
        let marked = format!("\u{feff}{text}");
        let (layout, rows, summary) = read(text.as_bytes(), &options);
        for bytes in [marked.clone().into_bytes(), gzip(marked.as_bytes())] {
            let found = read(&bytes, &options);
            assert!(
                found == (layout.clone(), rows.clone(), summary.clone()),
                "{} bytes",
                text.len()
            );
        }
        let blocks = read_blocks(marked.as_bytes(), &options, TEXT_TUNING).unwrap();
        assert!(blocks == (layout, rows, summary), "{} bytes", text.len());
    }
}

/// A row is as long as a line may be, or it is refused, whichever parser reads it.
#[test]
fn a_row_longer_than_the_longest_line_is_refused_by_both_parsers() {
    let tuning = TextTuning {
        max_line: 300,
        ..TEXT_TUNING
    };
    let options = skip_all(TextOptions {
        ids: IdType::String,
        ..TextOptions::default()
    });
    for (length, invalid) in [(299, 0), (300, 0), (301, 1), (302, 1)] {
        let row = format!("{},b\n", "a".repeat(length - 2));
        let text = format!("{}{row}{}", "a,b\n".repeat(20), "a,b\n".repeat(20));
        let (_, rows, summary) = read_with(text.as_bytes(), &options, tuning).unwrap();
        assert_eq!(
            (rows.len(), summary.invalid_rows),
            (41 - usize::try_from(invalid).unwrap(), invalid),
            "{length} bytes"
        );
    }
}

#[test]
fn arbitrary_bytes_do_not_panic() {
    let mut state = 0x2545_F491_4F6C_DD1D_u64;
    for _ in 0..200 {
        let bytes: Vec<u8> = (0..64)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state.to_le_bytes()[0]
            })
            .collect();
        for tuning in tunings() {
            if let Ok(reader) = open_tuned(
                MemorySource::new(bytes.as_slice()),
                &skip_all(TextOptions::default()),
                tuning,
            ) {
                let _ = reader.read(|b| b.len());
                let _ = read_blocks(&bytes, &skip_all(TextOptions::default()), tuning);
            }
        }
    }
}

/// A zstd frame that declares a content of 2^64 − 1 bytes in one segment, or a window of
/// 2^41 bytes and more, and bytes after a skippable frame that are not a frame (read as
/// a header, they declare a window of 64 MiB), are refused as damaged data, with a
/// budget and without: the size they declare is not computed with, nor reserved.
#[test]
fn a_zstd_source_that_is_not_frames_or_declares_a_huge_window_is_refused() {
    use everygraph_core::Budget;
    let mut one_segment = vec![0x28, 0xb5, 0x2f, 0xfd, 0xe0];
    one_segment.extend_from_slice(&[0xff; 8]);
    one_segment.extend_from_slice(&[1, 0, 0]);
    let wide = vec![0x28, 0xb5, 0x2f, 0xfd, 0x00, 0xff, 1, 0, 0];
    // A window of 256 MiB, above what ruzstd decodes, and 100 raw blocks of 128 KiB.
    let mut above_ruzstd = vec![0x28, 0xb5, 0x2f, 0xfd, 0x00, 0x90];
    for last in (0..100).map(|i| u8::from(i == 99)) {
        above_ruzstd.extend_from_slice(&[last, 0, 0x10]);
        above_ruzstd.extend_from_slice(&[b'\n'; 128 << 10]);
    }
    let mut not_a_frame = vec![0x50, 0x2a, 0x4d, 0x18, 0, 0, 0, 0];
    not_a_frame.extend_from_slice(b"1 2\n\x00\x80 3\n");
    for frame in [one_segment, wide, above_ruzstd, not_a_frame] {
        let options = TextOptions::default();
        let opened = TextReader::open_within(
            MemorySource::new(frame.clone()),
            &options,
            &Memory::unlimited(),
        );
        assert!(
            matches!(opened, Err(TextError::Damaged { .. })),
            "{opened:?}"
        );
        let budget = std::sync::Arc::new(Budget::new(16 << 20));
        let memory = Memory::from(std::sync::Arc::clone(&budget));
        let opened = TextReader::open_within(MemorySource::new(frame), &options, &memory);
        assert!(
            matches!(opened, Err(TextError::Damaged { .. })),
            "{opened:?}"
        );
        assert!(budget.peak() < 4 << 20, "{} bytes reserved", budget.peak());
        assert_eq!(budget.used(), 0);
    }
}

/// The frames the zstd CLI writes at its levels and strategies (`tests/zstd/`), whose
/// blocks hold sequence tables of each mode, predefined, RLE and FSE-coded, and of other
/// modes for literal lengths than for offsets, are walked to their ends and read as
/// ruzstd decodes them alone.
#[test]
fn zstd_frames_of_every_level_and_strategy_are_read() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/zstd");
    let mut files = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "zst") {
            continue;
        }
        let frames = std::fs::read(&path).unwrap();
        let mut plain = Vec::new();
        let mut rest = frames.as_slice();
        while !rest.is_empty() {
            let mut decoder = ruzstd::decoding::StreamingDecoder::new(&mut rest).unwrap();
            std::io::Read::read_to_end(&mut decoder, &mut plain).unwrap();
        }
        // Some of its numbers start with a zero.
        let options = TextOptions {
            ids: IdType::String,
            ..TextOptions::default()
        };
        let read = read_with(&frames, &options, TEXT_TUNING);
        assert_eq!(read, read_with(&plain, &options, TEXT_TUNING), "{path:?}");
        assert!(
            read.is_ok_and(|(_, rows, _)| rows.len() > 10_000),
            "{path:?}"
        );
        files += 1;
    }
    assert_eq!(files, 10);
}

#[test]
fn damaged_compressed_data_is_an_error() {
    let text = b"1 2\n3 4\n".repeat(100);
    for bytes in [gzip(&text), zstd_frames(&text, 300)] {
        let truncated = &bytes[..bytes.len() - 5];
        let result = TextReader::open_within(
            MemorySource::new(truncated),
            &TextOptions::default(),
            &Memory::unlimited(),
        )
        .and_then(|r| r.read(|_| ()));
        assert!(
            matches!(result, Err(TextError::Damaged { .. })),
            "{result:?}"
        );
    }
    let mut corrupt = compress_to_vec(text.as_slice(), CompressionLevel::Fastest);
    let n = corrupt.len();
    corrupt[n - 2] ^= 0xff; // in the checksum
    let result = TextReader::open_within(
        MemorySource::new(corrupt.as_slice()),
        &TextOptions::default(),
        &Memory::unlimited(),
    )
    .and_then(|r| r.read(|_| ()));
    assert!(
        matches!(result, Err(TextError::Damaged { .. })),
        "{result:?}"
    );
}

#[test]
fn a_zstd_frame_that_expands_past_its_cap_is_streamed() {
    // Two RLE blocks, 4 bytes each, that decode to 100,000 line ends each.
    let mut bomb = [0x28, 0xB5, 0x2F, 0xFD, 0x00, 0x50].to_vec();
    for last in [0, 1] {
        bomb.extend_from_slice(&((100_000_u32 << 3) | (1 << 1) | last).to_le_bytes()[..3]);
        bomb.push(b'\n');
    }
    let text = b"1 2\n3 4\n";
    let bytes = [raw_frame(text, 8), bomb, raw_frame(text, 8)].concat();
    let (_, rows, summary) = read(&bytes, &TextOptions::default());
    assert_eq!(rows, [int(1, 2), int(3, 4), int(1, 2), int(3, 4)]);
    assert_eq!(summary.lines, 200_004);
}

/// Most bytes a zstd block may declare (RFC 8878 § 3.1.1.2.4).
const MAX_BLOCK: u64 = 128 << 10;

/// A zstd frame of one compressed block whose literals section (RFC 8878 § 3.1.1.3.1.1),
/// of type `kind` in size format `format`, declares `n` bytes, and whose sequences
/// section (§ 3.1.1.3.2.1) declares `sequences`: raw and RLE literals are line ends,
/// Huffman-coded ones and the sequences are 4 arbitrary bytes. With `declared`, the
/// frame declares its size and is decoded in a parallel group; without, it is streamed.
/// Returns the frame and its block's size.
fn literals_frame(kind: u8, format: u8, n: u64, sequences: u64, declared: bool) -> (Vec<u8>, u64) {
    let (len, shift) = match (kind, format) {
        (0 | 1, 0) => (1, 3),
        (0 | 1, 1) => (2, 4),
        (0 | 1, _) => (3, 4),
        (_, 0 | 1) => (3, 4),
        (_, 2) => (4, 4),
        _ => (5, 4),
    };
    let payload: Vec<u8> = match kind {
        0 => vec![b'\n'; usize::try_from(n).unwrap()],
        1 => vec![b'\n'],
        _ => vec![0; 4],
    };
    let mut header = u64::from(kind) | u64::from(format) << 2 | n << shift;
    if kind >= 2 {
        // The compressed size, in a field as wide as the regenerated size.
        let bits = 8 * len - 4;
        header |= widen(payload.len()) << (4 + bits / 2);
    }
    let mut block = header.to_le_bytes()[..len].to_vec();
    block.extend_from_slice(&payload);
    let count = |s: u64| u16::try_from(s).unwrap().to_le_bytes();
    match sequences {
        0..128 => block.push(count(sequences)[0]),
        128..0x7F00 => {
            let [low, high] = count(sequences);
            block.extend_from_slice(&[high + 128, low]);
        }
        _ => {
            block.push(255);
            block.extend_from_slice(&count(sequences - 0x7F00));
        }
    }
    if sequences > 0 {
        // Predefined codes, then a bit stream.
        block.extend_from_slice(&[0, 0x11, 0x22, 0x33, 0x44]);
    }
    let size = widen(block.len());
    let mut out = [0x28, 0xB5, 0x2F, 0xFD].to_vec();
    if declared {
        // Single segment, 4-byte content size.
        out.push(0xA0);
        out.extend_from_slice(&u32::try_from(n).unwrap().to_le_bytes());
    } else {
        out.extend_from_slice(&[0x00, 0x50]); // A window of 1 MiB.
    }
    let block_header = u32::try_from(size).unwrap() << 3 | 2 << 1 | 1;
    out.extend_from_slice(&block_header.to_le_bytes()[..3]);
    out.extend_from_slice(&block);
    (out, size)
}

#[test]
fn a_zstd_block_that_declares_more_than_128_kib_is_damaged() {
    let refused = |result: &Read| {
        result
            .as_ref()
            .is_err_and(|e| e.contains("a zstd block of more than 131072 bytes"))
    };
    let options = skip_all(TextOptions::default());
    // The input of nightly fuzz run 46724241426: RLE literals of 1,044,646 line ends.
    let found = read_with(b"(\xb5/\xfd\x01'\0-\0\0m\n\xff\n\0", &options, TEXT_TUNING);
    assert!(refused(&found), "{found:?}");
    let sizes = [
        0,
        1,
        31,
        1023,
        4095,
        16383,
        MAX_BLOCK - 4,
        MAX_BLOCK,
        MAX_BLOCK + 1,
    ];
    // Raw and RLE literals of size format 2 are those of format 0 with an odd size.
    let cases = (0..4)
        .flat_map(|kind| (0..4).map(move |format| (kind, format)))
        .filter(|&(kind, format)| kind >= 2 || format != 2)
        .flat_map(|(kind, format)| [(kind, format, false), (kind, format, true)]);
    // Each sequence decodes to 3 bytes or more: a block holds at most 43,690 beside no
    // literals. `ruzstd` takes room for as many as a block declares, up to 98,047.
    let sequences = [
        (0, 127),
        (0, 0x7EFF),
        (0, 43_690),
        (2, 43_690),
        (3, 43_690),
        (0, 43_691),
        (0, 98_047),
    ];
    for (kind, format, declared) in cases {
        let bits = match (kind, format) {
            (0 | 1, 0) => 5,
            (0 | 1, 1) => 12,
            (0 | 1, _) => 20,
            (_, 0 | 1) => 10,
            (_, 2) => 14,
            _ => 18,
        };
        let largest = (1 << bits) - 1;
        for n in sizes.into_iter().chain([largest]).filter(|&n| n <= largest) {
            let (bytes, size) = literals_frame(kind, format, n, 0, declared);
            // A row after the line ends: a text without one is refused.
            let bytes = [bytes, raw_frame(b"1 2", 3)].concat();
            let result = read_with(&bytes, &options, TEXT_TUNING);
            let case = format!("kind {kind}, format {format}, {n} bytes, declared {declared}");
            if n > MAX_BLOCK || size > MAX_BLOCK {
                assert!(refused(&result), "{case}: {result:?}");
            } else if kind <= 1 {
                assert_eq!(result.map(|r| r.2.lines), Ok(n + 1), "{case}");
            } else {
                assert!(result.is_err() && !refused(&result), "{case}: {result:?}");
            }
        }
        for (n, sequences) in sequences {
            let (bytes, _) = literals_frame(kind, format, n, sequences, declared);
            let result = read_with(&bytes, &options, TEXT_TUNING);
            let case = format!(
                "kind {kind}, format {format}, {n} literals, {sequences} sequences, \
                 declared {declared}"
            );
            if n + 3 * sequences > MAX_BLOCK {
                assert!(refused(&result), "{case}: {result:?}");
            } else {
                assert!(result.is_err() && !refused(&result), "{case}: {result:?}");
            }
        }
    }
    let found = b"\x28\xb5\x2f\xfd\x00\x38\x65\0\0\0\xff\xff\xff\0\x11\x22\x33\x44\x55\x66\x77";
    let found = read_with(found, &options, TEXT_TUNING);
    assert!(refused(&found), "{found:?}");
    // A block that ends inside its literals or before its sequences section, last or
    // followed by a raw block of 3 line ends.
    let blocks = [&[0x10][..], &[0x08, b'\n'][..]];
    for (block, last) in blocks.into_iter().flat_map(|b| [(b, 1), (b, 0)]) {
        let mut bytes = [0x28, 0xB5, 0x2F, 0xFD, 0x00, 0x50].to_vec();
        let header = u32::try_from(block.len()).unwrap() << 3 | 2 << 1 | last;
        bytes.extend_from_slice(&header.to_le_bytes()[..3]);
        bytes.extend_from_slice(block);
        if last == 0 {
            bytes.extend_from_slice(&[3 << 3 | 1, 0, 0, b'\n', b'\n', b'\n']);
        }
        let result = read_with(&bytes, &options, TEXT_TUNING);
        assert!(
            result
                .as_ref()
                .is_err_and(|e| e.contains("a zstd block ends inside its headers")),
            "{block:?}, last {last}: {result:?}"
        );
    }
    // RLE blocks, whose size is the size they decode to.
    for n in [MAX_BLOCK, MAX_BLOCK + 1] {
        let mut bytes = [0x28, 0xB5, 0x2F, 0xFD, 0x00, 0x50].to_vec();
        let header = u32::try_from(n).unwrap() << 3 | 1 << 1 | 1;
        bytes.extend_from_slice(&header.to_le_bytes()[..3]);
        bytes.push(b'\n');
        bytes.extend(raw_frame(b"1 2", 3));
        let result = read_with(&bytes, &options, TEXT_TUNING);
        if n > MAX_BLOCK {
            assert!(refused(&result), "{n}: {result:?}");
        } else {
            assert_eq!(result.map(|r| r.2.lines), Ok(n + 1));
        }
    }
}

#[test]
fn a_second_pass_gives_the_same_batches() {
    let text = b"1 2\n3 4\n5 6\n".repeat(1000);
    let reader = open_tuned(
        MemorySource::new(text.as_slice()),
        &TextOptions::default(),
        TextTuning {
            chunk: 4096,
            ..TEXT_TUNING
        },
    )
    .unwrap();
    let first = reader.read(|b| b).unwrap();
    let second = reader.read(|b| b).unwrap();
    assert!(first.batches.len() > 1);
    assert_eq!(first.batches, second.batches);
    assert_eq!(first.summary, second.summary);
}
