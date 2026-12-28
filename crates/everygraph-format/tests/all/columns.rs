// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Tests of property columns (`docs/spec/eg-columns.md`): golden bytes, round trips of
//! every type against values and statistics computed here independently, the exact
//! sum against exact integer arithmetic, and damage: every byte of a column section
//! outside its buffers is checked by the reader.
//!
//! What an Arrow reader makes of the same bytes is checked by
//! `tools/check_columns_python.py` (pyarrow and Polars).

#![forbid(unsafe_code)]
#![cfg(not(miri))]

use everygraph_core::{ByteSink, ByteSource, MemorySource, ReadError, WriteError};
use everygraph_format::columns::{
    Bits, CodeWidth, ColumnError, ColumnLayout, ColumnReader, ColumnSpec, ColumnStats, ColumnType,
    ColumnWriter, Dictionary, SectionNames, TimeUnit, Values, write_column,
};
use everygraph_format::container::{Container, ContainerError, Writer};
use everygraph_oracle::rng::SplitMix64;
use proptest::prelude::*;

type Mem = MemorySource<Vec<u8>>;

fn section(file: &Container<Mem>, name: &str) -> Option<Vec<u8>> {
    let s = file.section(name).ok()?;
    let mut buf = vec![0; usize::try_from(s.len()).unwrap()];
    s.read_at(0, &mut buf).unwrap();
    Some(buf)
}

/// The three sections of a column: Arrow file, layout, statistics.
fn sections(file: &Container<Mem>, scope: &str, name: &str) -> (Vec<u8>, Vec<u8>, Option<Vec<u8>>) {
    let n = SectionNames::new(scope, name);
    (
        section(file, &n.column).unwrap(),
        section(file, &n.layout).unwrap(),
        section(file, &n.stats),
    )
}

fn commit(w: Writer<Mem>) -> Container<Mem> {
    let mut w = w;
    w.commit().unwrap();
    Container::open(w.into_sink()).unwrap()
}

/// Each row's stored bytes as the layout places them (`None` when null): the value's
/// `width` bytes, or one byte 0/1 for `bool`.
fn stored_rows(layout: &ColumnLayout, column: &[u8]) -> Vec<Option<Vec<u8>>> {
    let at = |x: u64| usize::try_from(x).unwrap();
    let width = at(layout.ty().width());
    let mut out = Vec::new();
    for (i, b) in (0u64..).zip(layout.batches()) {
        let rows = layout
            .batch_rows()
            .min(layout.rows() - i * layout.batch_rows());
        let bit = |start: u64, r: u64| column[at(start + r / 8)] >> (r % 8) & 1 == 1;
        for r in 0..rows {
            if b.null_count > 0 && !bit(b.validity.start, r) {
                out.push(None);
            } else if width == 0 {
                out.push(Some(vec![u8::from(bit(b.values.start, r))]));
            } else {
                let s = at(b.values.start) + at(r) * width;
                out.push(Some(column[s..s + width].to_vec()));
            }
        }
    }
    out
}

/// Writes one column of `scope/name` and reads it back through the public reader.
fn round_trip(spec: &ColumnSpec<'_>, batches: &[(Vec<Values<'_>>, Vec<Bits<'_>>)]) -> Read {
    let mut w = Writer::create(Mem::new(Vec::new())).unwrap();
    let mut c = ColumnWriter::begin(&mut w, "t", spec, None).unwrap();
    for (values, validity) in batches {
        c.write_batch(values, validity).unwrap();
    }
    let returned = c.finish().unwrap();
    let file = commit(w);
    let (column, layout_bytes, stats_bytes) = sections(&file, "t", spec.name);
    let layout = ColumnLayout::parse(&layout_bytes).unwrap();
    let opened = ColumnReader::open(&layout, Mem::new(column.clone()));
    assert!(opened.is_ok(), "{opened:?}");
    let stats = stats_bytes.map(|b| ColumnStats::parse(&b, &layout).unwrap());
    assert_eq!(stats.as_ref().map(key), returned.as_ref().map(key));
    Read {
        rows: stored_rows(&layout, &column),
        layout,
        layout_bytes,
        column,
        stats,
    }
}

/// Statistics with the sum as bits, so that a NaN sum compares equal to itself.
type Key = (u64, u64, u64, u64, Option<([u8; 32], [u8; 32])>);

fn key(s: &ColumnStats) -> Key {
    (s.count, s.null_count, s.nan_count, s.sum.to_bits(), s.range)
}

struct Read {
    layout: ColumnLayout,
    layout_bytes: Vec<u8>,
    column: Vec<u8>,
    rows: Vec<Option<Vec<u8>>>,
    stats: Option<ColumnStats>,
}

// ---------------------------------------------------------------------------------------
// Golden bytes.

/// BLAKE3 of the column, layout and statistics sections of three small columns. A
/// change here changes the bytes of every graph file: it needs a new number of the format
/// (§ 8), and the pyarrow check must pass on the new bytes.
#[test]
fn golden_bytes() {
    let mut w = Writer::create(Mem::new(Vec::new())).unwrap();
    let spec = ColumnSpec::new("x", ColumnType::Int32, 3);
    write_column(&mut w, "nodes", &spec, &[1i32, -2, 3], None).unwrap();

    let spec = ColumnSpec {
        nullable: true,
        batch_rows: 2,
        ..ColumnSpec::new("weight", ColumnType::Float64, 3)
    };
    let mut c = ColumnWriter::begin(&mut w, "adjacency.out.pair", &spec, None).unwrap();
    let bits = Bits {
        bytes: &[0b01],
        offset: 0,
        len: 2,
    };
    c.write_batch(&[Values::F64(&[0.5, -0.0])], &[bits])
        .unwrap();
    c.write_batch(&[Values::F64(&[f64::NAN])], &[]).unwrap();
    c.finish().unwrap();

    let (offsets, bytes) = Dictionary::parts(&["swap", "mint"]);
    let spec = ColumnSpec {
        dictionary: Some(Dictionary {
            offsets: &offsets,
            bytes: &bytes,
        }),
        ..ColumnSpec::new("kind", ColumnType::Dictionary(CodeWidth::U16), 4)
    };
    write_column(&mut w, "edges", &spec, &[1u16, 0, 0, 1], None).unwrap();
    let file = commit(w);

    let hash = |b: &[u8]| blake3::hash(b).to_hex().to_string();
    let got: Vec<(String, String)> = file
        .entries()
        .iter()
        .map(|e| (e.name.to_string(), hash(&section(&file, &e.name).unwrap())))
        .collect();
    let want = [
        (
            "adjacency.out.pair/arrow/weight",
            "bca48b0ab4c08356945f0282ce30c692f8003ea534ec388895c25e6cd347288b",
        ),
        (
            "adjacency.out.pair/layout/weight",
            "d9311102373b6f0632e9d4e08da33e702e44a2c6e168707392652dd8baf9728d",
        ),
        (
            "adjacency.out.pair/stats/weight",
            "d794af388a3e86ca30c6888f0249206fc78ddbd781909051a27e9feeb54adbae",
        ),
        (
            "edges/arrow/kind",
            "1226ca6333d914f7175e5659629fba81fa5e20682587d3be3060771af04f4a3a",
        ),
        (
            "edges/layout/kind",
            "f03f63d7a6e863b86b511db1dd1332f4334053a99cbb9f047fe3c9aa3fbf7e64",
        ),
        (
            "nodes/arrow/x",
            "5c8ba0cc99315ade04470d149056abf7b7f2b2dff06b9d6d279711e5cbc5c4e2",
        ),
        (
            "nodes/layout/x",
            "913047af50e50c070b17c4ea656c93e00f70862a429da6067e5a9a092f4a645b",
        ),
        (
            "nodes/stats/x",
            "245a5c5e58bdd61900f0bf377c6b390d958a3104f566de854389d64c71f930d1",
        ),
    ];
    let want: Vec<(String, String)> = want
        .iter()
        .map(|(a, b)| ((*a).into(), (*b).into()))
        .collect();
    assert_eq!(got, want);

    // The layout and statistics of `nodes/x` in full (§ 4, § 5).
    let (column, layout, stats) = sections(&file, "nodes", "x");
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    assert_eq!(
        hex(&layout),
        concat!(
            "4547434f4c4c4159",
            "01000000",
            "00000000", // magic, version, flags
            "0300000000000000",
            "0000000400000000", // rows 3, batch rows 2^26
            "0100000000000000",
            "ca10000000000000", // 1 batch, column of 4,298 bytes
            "01",
            "00",
            "0000",
            "20000000",
            "01000000", // int32: int, not nullable, 32 bits, signed
            "01000000",
            "0000000000000000",
            "0000000000000000", // name length, no dictionary
            "7800000000000000", // "x", zero bytes to 8
            "0000000000000000", // batch 0: no null
            "0010000000000000",
            "0000000000000000", // validity: at 4096, empty
            "0010000000000000",
            "0c00000000000000", // values: at 4096, 12 bytes
        )
    );
    let zeros = |n| "00".repeat(n);
    assert_eq!(
        hex(&stats.unwrap()),
        [
            "4547434f4c535441",
            "01000000",
            "01000000", // magic, version, min and max present
            "0300000000000000",
            "0000000000000000",
            "0000000000000000", // 3 values, no null, no NaN
            "0000000000000040", // sum 2.0
            "feffffff",
            &zeros(28), // min −2
            "03000000",
            &zeros(28), // max 3
        ]
        .concat()
    );
    // The Arrow file starts with its magic and the schema message (§ 3.2), and its
    // only batch's values are at 4096.
    assert_eq!(hex(&column[..8]), "4152524f57310000");
    let layout = ColumnLayout::parse(&layout).unwrap();
    assert_eq!(layout.batches()[0].values, 4096..4108);
    assert_eq!(
        &column[4096..4108],
        &[1, 0, 0, 0, 0xFE, 0xFF, 0xFF, 0xFF, 3, 0, 0, 0]
    );
}

// ---------------------------------------------------------------------------------------
// Round trips of every type, against values and statistics computed here.

const TYPES: &[ColumnType] = &[
    ColumnType::Int8,
    ColumnType::Int16,
    ColumnType::Int32,
    ColumnType::Int64,
    ColumnType::UInt8,
    ColumnType::UInt16,
    ColumnType::UInt32,
    ColumnType::UInt64,
    ColumnType::Float32,
    ColumnType::Float64,
    ColumnType::Bool,
    ColumnType::Timestamp(TimeUnit::Second),
    ColumnType::Timestamp(TimeUnit::Millisecond),
    ColumnType::Timestamp(TimeUnit::Microsecond),
    ColumnType::Timestamp(TimeUnit::Nanosecond),
    ColumnType::FixedSizeBinary(5),
    ColumnType::Decimal128 {
        precision: 30,
        scale: 4,
    },
    ColumnType::Decimal128 {
        precision: 30,
        scale: -3,
    },
    ColumnType::Decimal256 {
        precision: 76,
        scale: 18,
    },
    // Wider than the widest number: the value check reads fewer rows at a time.
    ColumnType::FixedSizeBinary(33),
    ColumnType::FixedSizeBinary(64),
    ColumnType::Dictionary(CodeWidth::U8),
    ColumnType::Dictionary(CodeWidth::U16),
    ColumnType::Dictionary(CodeWidth::U32),
];

/// Values of one Rust type, as the writer takes them.
enum Owned {
    I8(Vec<i8>),
    I16(Vec<i16>),
    I32(Vec<i32>),
    I64(Vec<i64>),
    U8(Vec<u8>),
    U16(Vec<u16>),
    U32(Vec<u32>),
    U64(Vec<u64>),
    F32(Vec<f32>),
    F64(Vec<f64>),
    Bool(Vec<bool>),
    I128(Vec<i128>),
    Bytes(Vec<u8>, usize),
}

impl Owned {
    fn rows(&self, r: std::ops::Range<usize>) -> Values<'_> {
        match self {
            Self::I8(v) => Values::I8(&v[r]),
            Self::I16(v) => Values::I16(&v[r]),
            Self::I32(v) => Values::I32(&v[r]),
            Self::I64(v) => Values::I64(&v[r]),
            Self::U8(v) => Values::U8(&v[r]),
            Self::U16(v) => Values::U16(&v[r]),
            Self::U32(v) => Values::U32(&v[r]),
            Self::U64(v) => Values::U64(&v[r]),
            Self::F32(v) => Values::F32(&v[r]),
            Self::F64(v) => Values::F64(&v[r]),
            Self::Bool(v) => Values::Bool(&v[r]),
            Self::I128(v) => Values::I128(&v[r]),
            Self::Bytes(v, w) => Values::Bytes(&v[r.start * w..r.end * w]),
        }
    }
}

/// The number a stored value stands for, for the statistics.
#[derive(Clone, Copy)]
enum Number {
    Int(i128),
    /// A float that is exactly `units × 2^−20` (0 for NaN and infinities).
    Float(f64, i128),
    None,
}

/// A generated column: the values given to the writer, which rows are valid, the bytes
/// each row must be stored as, and what each stands for.
struct Case {
    values: Owned,
    valid: Vec<bool>,
    stored: Vec<Vec<u8>>,
    numbers: Vec<Number>,
    strings: Vec<String>,
}

/// Bytes, numbers and values of integers of one type.
macro_rules! ints {
    ($raw:expr, $t:ty, $variant:ident) => {{
        #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
        let v: Vec<$t> = $raw.iter().map(|&r| r as $t).collect();
        let s = v.iter().map(|x| x.to_le_bytes().to_vec()).collect();
        let n = v.iter().map(|&x| Number::Int(x.into())).collect();
        (Owned::$variant(v), s, n)
    }};
}

/// A float `m × 2^e`, `m` of `bits` bits and `e` in −20..=20, or (1 time in 32 each)
/// a NaN with a payload, −0.0, an infinity; with its value in units of 2^−20.
fn float(r: u64, bits: u32) -> (f64, i128) {
    match r % 32 {
        0 => (f64::from_bits(0x7FF0_0000_0000_0000 | (r >> 12 | 1)), 0),
        1 => (-0.0, 0),
        2 if r & 64 == 0 => (f64::INFINITY, 0),
        2 => (f64::NEG_INFINITY, 0),
        _ => {
            #[allow(clippy::cast_possible_wrap)]
            let m = (r as i64) >> (64 - bits);
            let e = i32::try_from((r >> 8) % 41).unwrap() - 20;
            #[allow(clippy::cast_precision_loss)]
            let x = m as f64 * pow2(e);
            (x, i128::from(m) << (e + 20))
        }
    }
}

/// 2^e, exactly, for a normal power of two.
fn pow2(e: i32) -> f64 {
    f64::from_bits(u64::try_from(e + 1023).unwrap() << 52)
}

fn canonical64(x: f64) -> f64 {
    if x.is_nan() {
        f64::from_bits(0x7FF8_0000_0000_0000)
    } else if x == 0.0 {
        0.0
    } else {
        x
    }
}

#[allow(clippy::cast_possible_truncation)]
fn generate(ty: ColumnType, rows: usize, seed: u64, nullable: bool) -> Case {
    let mut rng = SplitMix64::new(seed);
    let valid: Vec<bool> = (0..rows)
        .map(|_| !nullable || !rng.next_u64().is_multiple_of(4))
        .collect();
    let raw: Vec<u64> = (0..rows).map(|_| rng.next_u64()).collect();
    let strings: Vec<String> = (0..1 + seed % 7)
        .map(|i| {
            "αβc"
                .chars()
                .cycle()
                .take(usize::try_from((seed >> 8) % 5 + i).unwrap())
                .collect()
        })
        .collect();
    let k = strings.len() as u64;
    let none = vec![Number::None; rows];
    let (values, stored, numbers): (Owned, Vec<Vec<u8>>, Vec<Number>) = match ty {
        ColumnType::Int8 => ints!(raw, i8, I8),
        ColumnType::Int16 => ints!(raw, i16, I16),
        ColumnType::Int32 => ints!(raw, i32, I32),
        ColumnType::Int64 | ColumnType::Timestamp(_) => ints!(raw, i64, I64),
        ColumnType::UInt8 => ints!(raw, u8, U8),
        ColumnType::UInt16 => ints!(raw, u16, U16),
        ColumnType::UInt32 => ints!(raw, u32, U32),
        ColumnType::UInt64 => ints!(raw, u64, U64),
        ColumnType::Float32 => {
            let f: Vec<(f64, i128)> = raw.iter().map(|&r| float(r, 24)).collect();
            let v: Vec<f32> = f.iter().map(|&(x, _)| x as f32).collect();
            let s = f
                .iter()
                .map(|&(x, _)| {
                    let x = canonical64(x);
                    let bits = if x.is_nan() {
                        0x7FC0_0000
                    } else {
                        (x as f32).to_bits()
                    };
                    bits.to_le_bytes().to_vec()
                })
                .collect();
            let n = f.iter().map(|&(x, u)| Number::Float(x, u)).collect();
            (Owned::F32(v), s, n)
        }
        ColumnType::Float64 => {
            let f: Vec<(f64, i128)> = raw.iter().map(|&r| float(r, 40)).collect();
            let v: Vec<f64> = f.iter().map(|&(x, _)| x).collect();
            let s = v
                .iter()
                .map(|&x| canonical64(x).to_le_bytes().to_vec())
                .collect();
            let n = f.iter().map(|&(x, u)| Number::Float(x, u)).collect();
            (Owned::F64(v), s, n)
        }
        ColumnType::Bool => {
            let v: Vec<bool> = raw.iter().map(|&r| r & 1 == 1).collect();
            let s = v.iter().map(|&x| vec![u8::from(x)]).collect();
            (Owned::Bool(v), s, none)
        }
        ColumnType::FixedSizeBinary(w) => {
            let w = usize::try_from(w).unwrap();
            let v: Vec<u8> = raw
                .iter()
                .flat_map(|&r| {
                    let mut rng = SplitMix64::new(r);
                    (0..w).map(move |_| rng.next_u64() as u8)
                })
                .collect();
            let s = v.chunks(w).map(<[u8]>::to_vec).collect();
            (Owned::Bytes(v, w), s, none)
        }
        ColumnType::Decimal128 { .. } | ColumnType::Decimal256 { .. } => {
            let limit = 10i128.pow(30);
            let sign = |r: u64| if r & 1 == 0 { 1 } else { -1 };
            let v: Vec<i128> = raw
                .iter()
                .map(|&r| (i128::from(r) * i128::from(r >> 3) * sign(r)) % limit)
                .collect();
            let n = v.iter().map(|&x| Number::Int(x)).collect();
            if matches!(ty, ColumnType::Decimal128 { .. }) {
                let s = v.iter().map(|x| x.to_le_bytes().to_vec()).collect();
                (Owned::I128(v), s, n)
            } else {
                let s: Vec<Vec<u8>> = v
                    .iter()
                    .map(|&x| [x.to_le_bytes(), [if x < 0 { 0xFF } else { 0 }; 16]].concat())
                    .collect();
                (Owned::Bytes(s.concat(), 32), s, n)
            }
        }
        ColumnType::Dictionary(width) => {
            let codes: Vec<u64> = raw.iter().map(|&r| r % k).collect();
            let (v, s, _): (Owned, Vec<Vec<u8>>, Vec<Number>) = match width {
                CodeWidth::U8 => ints!(codes, u8, U8),
                CodeWidth::U16 => ints!(codes, u16, U16),
                CodeWidth::U32 => ints!(codes, u32, U32),
            };
            (v, s, none)
        }
        _ => unreachable!("every type of TYPES is generated"),
    };
    Case {
        values,
        valid,
        stored,
        numbers,
        strings,
    }
}

/// The statistics of § 5 from the generated numbers: an exact `i128` sum, rounded once
/// by Rust's correctly rounded conversions (`as f64`, and `parse` for a scale).
fn oracle(ty: ColumnType, case: &Case) -> Option<ColumnStats> {
    if !ty.is_numeric() {
        return None;
    }
    let mut nan_count = 0;
    let (mut pos, mut neg) = (false, false);
    let mut exact = 0i128;
    let mut ordered: Vec<(f64, i128, &Vec<u8>)> = Vec::new();
    let picked: Vec<_> = (0..case.valid.len()).filter(|&i| case.valid[i]).collect();
    for &i in &picked {
        match case.numbers[i] {
            Number::Float(x, _) if x.is_nan() => nan_count += 1,
            Number::Float(x, units) => {
                pos |= x == f64::INFINITY;
                neg |= x == f64::NEG_INFINITY;
                exact += units;
                ordered.push((x, 0, &case.stored[i]));
            }
            Number::Int(x) => {
                exact += x;
                ordered.push((0.0, x, &case.stored[i]));
            }
            Number::None => unreachable!("numeric types have numbers"),
        }
    }
    let scale = match ty {
        ColumnType::Decimal128 { scale, .. } | ColumnType::Decimal256 { scale, .. } => scale,
        _ => 0,
    };
    #[allow(clippy::cast_precision_loss)]
    let sum = match (pos, neg) {
        (true, true) => f64::NAN,
        (true, false) => f64::INFINITY,
        (false, true) => f64::NEG_INFINITY,
        _ if matches!(ty, ColumnType::Float32 | ColumnType::Float64) => exact as f64 * pow2(-20),
        _ => format!("{exact}e{}", -i32::from(scale))
            .parse::<f64>()
            .unwrap(),
    };
    ordered.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let pad = |s: &Vec<u8>| {
        let mut b = [0u8; 32];
        b[..s.len()].copy_from_slice(s);
        b
    };
    let count = picked.len() as u64;
    Some(ColumnStats {
        count,
        null_count: case.valid.len() as u64 - count,
        nan_count,
        sum: if sum == 0.0 { 0.0 } else { sum },
        range: ordered
            .first()
            .zip(ordered.last())
            .map(|(lo, hi)| (pad(lo.2), pad(hi.2))),
    })
}

/// Writes a generated column in batches of `batch_rows` (each given as two slices when
/// `split`) and reads it back.
fn run_case(
    ty: ColumnType,
    rows: usize,
    batch_rows: u64,
    nullable: bool,
    seed: u64,
    split: bool,
) -> (Case, Read) {
    let case = generate(ty, rows, seed, nullable);
    let strings: Vec<&str> = case.strings.iter().map(String::as_str).collect();
    let (offsets, bytes) = Dictionary::parts(&strings);
    let spec = ColumnSpec {
        nullable,
        batch_rows,
        dictionary: matches!(ty, ColumnType::Dictionary(_)).then_some(Dictionary {
            offsets: &offsets,
            bytes: &bytes,
        }),
        ..ColumnSpec::new("c", ty, rows as u64)
    };
    // One bitmap of the whole column; each batch's validity is cut from it at bit
    // offsets, in two pieces when `split`.
    let mut bitmap = vec![0u8; rows.div_ceil(8)];
    for (i, &v) in case.valid.iter().enumerate() {
        bitmap[i / 8] |= u8::from(v) << (i % 8);
    }
    let piece = |r: std::ops::Range<usize>| Bits {
        bytes: &bitmap,
        offset: r.start as u64,
        len: r.len() as u64,
    };
    let r = usize::try_from(batch_rows).unwrap();
    let batches: Vec<(Vec<Values<'_>>, Vec<Bits<'_>>)> = (0..rows.div_ceil(r))
        .map(|b| {
            let range = b * r..rows.min(b * r + r);
            let mid = range.start + range.len() / 2;
            let parts = if split {
                vec![range.start..mid, mid..range.end]
            } else {
                vec![range]
            };
            let values = parts.iter().map(|p| case.values.rows(p.clone())).collect();
            let bits = if nullable {
                parts.into_iter().map(piece).collect()
            } else {
                Vec::new()
            };
            (values, bits)
        })
        .collect();
    let read = round_trip(&spec, &batches);
    (case, read)
}

fn config() -> ProptestConfig {
    everygraph_oracle::strategies::config(512)
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn every_type_round_trips(
        t in 0..TYPES.len(),
        rows in 0usize..300,
        r in 0u32..7,
        nullable: bool,
        split: bool,
        seed: u64,
    ) {
        let ty = TYPES[t];
        let (case, read) = run_case(ty, rows, 1 << r, nullable, seed, split);
        let want: Vec<Option<Vec<u8>>> = case
            .valid
            .iter()
            .zip(&case.stored)
            .map(|(&v, s)| v.then(|| s.clone()))
            .collect();
        prop_assert_eq!(&read.rows, &want);
        prop_assert_eq!(read.layout.ty(), ty);
        prop_assert_eq!(read.layout.rows(), rows as u64);
        prop_assert_eq!(read.layout.batches().len(), rows.div_ceil(1 << r));
        for b in read.layout.batches() {
            prop_assert_eq!(b.values.start % 4096, 0);
            prop_assert_eq!(b.validity.start % 4096, 0);
            prop_assert_eq!(b.validity.is_empty(), b.null_count == 0);
        }
        prop_assert_eq!(read.stats.as_ref().map(key), oracle(ty, &case).as_ref().map(key));
        if let Some(d) = read.layout.dictionary() {
            let column = ColumnReader::open(&read.layout, Mem::new(read.column.clone())).unwrap();
            let mut buf = Vec::new();
            for (code, s) in (0..d.values).zip(&case.strings) {
                prop_assert_eq!(column.dictionary_entry(code, &mut buf).unwrap(), s.as_str());
            }
            prop_assert!(column.dictionary_entry(d.values, &mut buf).is_err());
        }
    }

    /// Every byte of a column section outside its buffers is checked: changing one
    /// makes the reader refuse the section; changing a byte of a buffer does not.
    #[test]
    fn every_framing_byte_is_checked(
        t in 0..TYPES.len(),
        rows in 1usize..40,
        r in 0u32..4,
        nullable: bool,
        seed: u64,
        at: prop::sample::Index,
        flip in 1u8..=255,
    ) {
        let (_, read) = run_case(TYPES[t], rows, 1 << r, nullable, seed, false);
        let mut column = read.column.clone();
        let i = at.index(column.len());
        column[i] ^= flip;
        let i = i as u64;
        let layout = &read.layout;
        let in_buffer = layout
            .batches()
            .iter()
            .flat_map(|b| [&b.validity, &b.values])
            .chain(layout.dictionary().iter().flat_map(|d| [&d.offsets, &d.data]))
            .any(|range| range.contains(&i));
        prop_assert_eq!(ColumnReader::open(layout, Mem::new(column)).is_ok(), in_buffer);
    }

    /// A damaged layout is refused by its parser or by the column check, or reads the
    /// same rows: the batch row count of a column of one batch is not in its Arrow file,
    /// and any power of two from its rows up describes the same bytes.
    #[test]
    fn a_damaged_layout_is_refused(
        t in 0..TYPES.len(),
        rows in 1usize..40,
        r in 0u32..4,
        seed: u64,
        at: prop::sample::Index,
        flip in 1u8..=255,
    ) {
        let (_, read) = run_case(TYPES[t], rows, 1 << r, true, seed, false);
        let mut bytes = read.layout_bytes.clone();
        let i = at.index(bytes.len());
        bytes[i] ^= flip;
        let refused = match ColumnLayout::parse(&bytes) {
            Err(_) => true,
            Ok(layout) => {
                let opened = ColumnReader::open(&layout, Mem::new(read.column.clone())).is_ok();
                let same = layout.batches().len() == 1
                    && layout.batches() == read.layout.batches()
                    && stored_rows(&layout, &read.column) == read.rows;
                !opened || same
            }
        };
        prop_assert!(refused);
    }

    /// The float sum, over the whole exponent range (subnormals, values near
    /// `f64::MAX` that overflow, exact cancellations), is the exact sum rounded once:
    /// the one an independent fixed-point reference computes, in any order.
    #[test]
    fn float_sums_are_exact(seed: u64, n in 0usize..300) {
        let mut rng = SplitMix64::new(seed);
        let mut xs: Vec<f64> = Vec::new();
        while xs.len() < n {
            let r = rng.next_u64();
            let x = match r % 8 {
                0 => f64::from_bits(r >> 12),                       // subnormal or tiny
                1 => f64::MAX * f64::from_bits(0x3FF0_0000_0000_0000 | (r >> 12)) / 2.0, // huge
                2 => xs.last().map_or(1.0, |y| -y),                   // cancels the last
                _ => f64::from_bits(r),
            };
            if x.is_finite() {
                xs.push(x);
            }
        }
        let want = reference::sum(&xs);
        prop_assert_eq!(float_sum(&xs).to_bits(), want.to_bits());
        xs.reverse();
        prop_assert_eq!(float_sum(&xs).to_bits(), want.to_bits());
    }

    /// Decimals: the sum is Rust's correctly rounded parse of the exact `i128` sum with
    /// the scale as exponent, over every scale the specification allows, as decimal128
    /// and as decimal256.
    #[test]
    fn decimal_sums_round_once(
        xs in prop::collection::vec(-(10i128.pow(36))..10i128.pow(36), 0..50),
        scale in -76i8..=76,
    ) {
        let total: i128 = xs.iter().sum();
        let want: f64 = format!("{total}e{}", -i32::from(scale)).parse().unwrap();
        let want = (want + 0.0).to_bits();
        prop_assert_eq!(decimal_sum(&xs, scale).to_bits(), want);
        prop_assert_eq!(decimal256_sum(&xs, scale).to_bits(), want);
    }
}

proptest! {
    #![proptest_config(everygraph_oracle::strategies::config(24))]

    /// What `verify --deep` reads of every value (`ColumnReader::check_values`) does not
    /// depend on how the rows are cut: in batches of 2^15 rows, read 2^13 rows at a
    /// time (fewer for values wider than 32 bytes), a column gives the statistics
    /// computed here and the digest of the same column in batches of 2^10.
    #[test]
    fn checked_values_do_not_depend_on_batches(
        t in 0..TYPES.len(),
        rows in 8_000usize..20_000,
        nullable: bool,
        seed: u64,
    ) {
        let ty = TYPES[t];
        let checked = |batch_rows| {
            let (case, read) = run_case(ty, rows, batch_rows, nullable, seed, false);
            let column = ColumnReader::open(&read.layout, Mem::new(read.column)).unwrap();
            let (stats, digest) = column.check_values().unwrap();
            (case, stats.as_ref().map(key), digest)
        };
        let (case, stats, digest) = checked(1 << 15);
        let (_, small_stats, small_digest) = checked(1 << 10);
        prop_assert_eq!(stats, oracle(ty, &case).as_ref().map(key));
        prop_assert_eq!(small_stats, stats);
        prop_assert_eq!(small_digest, digest);
    }

    /// A dictionary code that names no string, the first past the strings or any later
    /// one, in any valid row of a column of any code width, is the value check's
    /// refusal; the column as written passes it.
    #[test]
    fn a_code_that_names_no_string_is_refused(
        t in 0..3usize,
        rows in 1usize..40,
        r in 0u32..4,
        nullable: bool,
        seed: u64,
        at: prop::sample::Index,
        past in prop_oneof![0u64..2, 0u64..100_000],
    ) {
        let ty = TYPES[TYPES.len() - 3 + t];
        let (case, read) = run_case(ty, rows, 1 << r, nullable, seed, false);
        let check = |column: Vec<u8>| {
            ColumnReader::open(&read.layout, Mem::new(column)).unwrap().check_values().map(|_| ())
        };
        prop_assert!(check(read.column.clone()).is_ok());
        let valid: Vec<usize> = (0..rows).filter(|&i| case.valid[i]).collect();
        prop_assume!(!valid.is_empty());
        let row = valid[at.index(valid.len())];
        let width = usize::try_from(ty.width()).unwrap();
        let batch_rows = 1usize << r;
        let batch = &read.layout.batches()[row / batch_rows];
        let start = usize::try_from(batch.values.start).unwrap() + row % batch_rows * width;
        let strings = read.layout.dictionary().unwrap().values;
        let code = (strings + past).min((1u64 << (8 * width)) - 1);
        prop_assume!(code >= strings);
        let mut column = read.column.clone();
        column[start..start + width].copy_from_slice(&code.to_le_bytes()[..width]);
        prop_assert_eq!(
            check(column).unwrap_err().to_string(),
            ColumnError::Invalid(
                "a float that is not canonical, a code that names no string, or a decimal \
                 past its precision",
            )
            .to_string()
        );
    }
}

/// The statistics sum of a `float64` column of `xs`.
fn float_sum(xs: &[f64]) -> f64 {
    let mut w = Writer::create(Mem::new(Vec::new())).unwrap();
    let spec = ColumnSpec::new("s", ColumnType::Float64, xs.len() as u64);
    write_column(&mut w, "t", &spec, xs, None)
        .unwrap()
        .unwrap()
        .sum
}

/// The statistics sum of a `decimal128(38, scale)` column of `xs`.
fn decimal_sum(xs: &[i128], scale: i8) -> f64 {
    let mut w = Writer::create(Mem::new(Vec::new())).unwrap();
    let ty = ColumnType::Decimal128 {
        precision: 38,
        scale,
    };
    let spec = ColumnSpec::new("s", ty, xs.len() as u64);
    write_column(&mut w, "t", &spec, xs, None)
        .unwrap()
        .unwrap()
        .sum
}

/// The statistics sum of a `decimal256(76, scale)` column of `xs`, sign-extended.
fn decimal256_sum(xs: &[i128], scale: i8) -> f64 {
    let mut w = Writer::create(Mem::new(Vec::new())).unwrap();
    let ty = ColumnType::Decimal256 {
        precision: 76,
        scale,
    };
    let bytes: Vec<u8> = xs
        .iter()
        .flat_map(|x| [x.to_le_bytes(), [if *x < 0 { 0xFF } else { 0 }; 16]].concat())
        .collect();
    let spec = ColumnSpec::new("s", ty, xs.len() as u64);
    write_column(&mut w, "t", &spec, Values::Bytes(&bytes), None)
        .unwrap()
        .unwrap()
        .sum
}

/// An exact sum of finite `f64` by another method than the writer's: each value as an
/// integer multiple of 2^−1074 in a `Vec` of decimal digits of base 10^18, positive and
/// negative parts apart; the difference is printed in decimal and parsed by Rust's
/// correctly rounded `str::parse`, with the exponent −1074 applied as a power of 2
/// through an exact decimal expansion of 2^−1074.
mod reference {
    const BASE: u128 = 1_000_000_000_000_000_000;

    /// `a += b` for numbers of base-10^18 digits, least significant first.
    fn add(a: &mut Vec<u128>, b: &[u128]) {
        let mut carry = 0;
        for i in 0..a.len().max(b.len()) {
            if i == a.len() {
                a.push(0);
            }
            let x = a[i] + b.get(i).copied().unwrap_or(0) + carry;
            a[i] = x % BASE;
            carry = x / BASE;
        }
        if carry > 0 {
            a.push(carry);
        }
    }

    fn mul(a: &mut Vec<u128>, k: u128) {
        let mut carry = 0;
        for d in a.iter_mut() {
            let x = *d * k + carry;
            *d = x % BASE;
            carry = x / BASE;
        }
        while carry > 0 {
            a.push(carry % BASE);
            carry /= BASE;
        }
    }

    fn cmp(a: &[u128], b: &[u128]) -> std::cmp::Ordering {
        let trim = |x: &[u128]| x.len() - x.iter().rev().take_while(|&&d| d == 0).count();
        let (la, lb) = (trim(a), trim(b));
        la.cmp(&lb)
            .then_with(|| a[..la].iter().rev().cmp(b[..lb].iter().rev()))
    }

    /// `a − b` for `a ≥ b`.
    fn sub(a: &[u128], b: &[u128]) -> Vec<u128> {
        let mut out = Vec::with_capacity(a.len());
        let mut borrow = 0;
        for (i, &x) in a.iter().enumerate() {
            let y = b.get(i).copied().unwrap_or(0) + borrow;
            if x >= y {
                out.push(x - y);
                borrow = 0;
            } else {
                out.push(x + BASE - y);
                borrow = 1;
            }
        }
        out
    }

    fn decimal(a: &[u128]) -> String {
        let mut digits = a.iter().rev().skip_while(|&&d| d == 0);
        let Some(first) = digits.next() else {
            return "0".into();
        };
        let mut s = first.to_string();
        for d in digits {
            s.push_str(&format!("{d:018}"));
        }
        s
    }

    /// The exact sum of `xs`, all finite, rounded once to the nearest `f64`; +0.0 for
    /// zero, ±∞ past `f64::MAX` after rounding.
    pub(super) fn sum(xs: &[f64]) -> f64 {
        let (mut pos, mut neg) = (vec![0u128], vec![0u128]);
        for &x in xs {
            let bits = x.to_bits();
            let (exp, frac) = ((bits >> 52) & 0x7FF, bits & ((1 << 52) - 1));
            let (m, shift) = if exp == 0 {
                (frac, 0)
            } else {
                (frac | 1 << 52, exp - 1)
            };
            let mut v = vec![u128::from(m)];
            for _ in 0..shift {
                mul(&mut v, 2);
            }
            add(
                if x.is_sign_negative() {
                    &mut neg
                } else {
                    &mut pos
                },
                &v,
            );
        }
        let (negative, m) = match cmp(&pos, &neg) {
            std::cmp::Ordering::Equal => return 0.0,
            std::cmp::Ordering::Greater => (false, sub(&pos, &neg)),
            std::cmp::Ordering::Less => (true, sub(&neg, &pos)),
        };
        // m × 2^−1074 = m × 5^1074 × 10^−1074, an exact decimal.
        let mut d = m;
        for _ in 0..1074 {
            mul(&mut d, 5);
        }
        let x: f64 = format!("{}e-1074", decimal(&d)).parse().unwrap();
        if negative { -x } else { x + 0.0 }
    }
}

// ---------------------------------------------------------------------------------------
// The exact sum on the cases that defeat a running `f64` sum.

#[test]
fn hard_float_sums() {
    let exact = float_sum;
    let tiny = f64::from_bits(1);
    let ulp = f64::EPSILON;
    assert_eq!(exact(&[1e308, 1e308, -1e308]), 1e308);
    assert_eq!(exact(&[1e300, 1.0, -1e300]), 1.0);
    assert_eq!(exact(&[tiny, tiny, tiny]).to_bits(), 3);
    // Ties go to even; anything past the tie goes up.
    assert_eq!(exact(&[1.0, ulp / 2.0]), 1.0);
    assert_eq!(exact(&[1.0, ulp / 2.0, tiny]), 1.0 + ulp);
    assert_eq!(exact(&[1.0 + ulp, ulp / 2.0]), 1.0 + 2.0 * ulp);
    // Overflow, also by rounding up at the tie just past f64::MAX.
    assert_eq!(exact(&[f64::MAX, f64::MAX]), f64::INFINITY);
    assert_eq!(exact(&[-f64::MAX, -f64::MAX]), f64::NEG_INFINITY);
    assert_eq!(exact(&[f64::MAX, pow2(970)]), f64::INFINITY);
    assert_eq!(exact(&[f64::MAX, pow2(969)]), f64::MAX);
    // Subnormal results, and the carry into the smallest normal.
    assert_eq!(exact(&[f64::MIN_POSITIVE, -tiny]).to_bits(), (1 << 52) - 1);
    let half = f64::MIN_POSITIVE / 2.0;
    assert_eq!(exact(&[half, half]), f64::MIN_POSITIVE);
    // Zero is +0.0, never −0.0; infinities.
    assert_eq!(exact(&[-0.0]).to_bits(), 0);
    assert_eq!(exact(&[-tiny, tiny]).to_bits(), 0);
    assert_eq!(exact(&[]).to_bits(), 0);
    assert_eq!(exact(&[f64::INFINITY, 1.0]), f64::INFINITY);
    assert!(exact(&[f64::INFINITY, f64::NEG_INFINITY]).is_nan());
    // Ten times 0.1 is exactly 1.000000000000000055511151231257827…, which rounds to 1.
    assert_eq!(exact(&[0.1; 10]), 1.0);
    // The reference agrees on all of these.
    for xs in [
        &[1e308, 1e308, -1e308][..],
        &[1.0, ulp / 2.0, tiny],
        &[f64::MIN_POSITIVE, -tiny],
        &[0.1; 10],
    ] {
        assert_eq!(reference::sum(xs).to_bits(), exact(xs).to_bits());
    }
}

#[test]
fn decimal_sums() {
    assert_eq!(decimal_sum(&[1, 2], 1), 0.3);
    assert_eq!(decimal_sum(&[1, 2], -2), 300.0);
    // ±(10^76 − 1), the extremes of decimal256(76, s), at scale 18.
    let extreme = |negative: bool| {
        let (hi, lo) = (
            0x161b_cca7_1199_15b5_0764_b4ab_e865_2979_i128,
            0x7775_a5f1_7195_0fff_ffff_ffff_ffff_ffff_u128,
        );
        let (hi, lo) = if negative { (!hi, !lo + 1) } else { (hi, lo) };
        [lo.to_le_bytes(), hi.to_le_bytes()].concat()
    };
    let sum = |parts: &[Vec<u8>]| {
        let mut w = Writer::create(Mem::new(Vec::new())).unwrap();
        let ty = ColumnType::Decimal256 {
            precision: 76,
            scale: 18,
        };
        let bytes = parts.concat();
        let spec = ColumnSpec::new("s", ty, parts.len() as u64);
        write_column(&mut w, "t", &spec, Values::Bytes(&bytes), None)
            .unwrap()
            .unwrap()
            .sum
    };
    assert_eq!(sum(&[extreme(false)]), 1e58);
    assert_eq!(sum(&[extreme(false), extreme(true), extreme(true)]), -1e58);
    // Low halves whose sum carries into the high ones.
    assert_eq!(
        decimal256_sum(&[i128::MAX, i128::MAX, 2], 0),
        f64::from_bits(1151 << 52)
    );
    // −2^128: a negative value whose low half is zero.
    let low_zero = [0_u128.to_le_bytes(), (-1_i128).to_le_bytes()].concat();
    let want: f64 = "-340282366920938463463374607431768211456e-18"
        .parse()
        .unwrap();
    assert_eq!(sum(&[low_zero]), want);
}

/// Sums that round at a tie, just beside one, or up to the next power of two, where
/// random sums almost never land: the same correctly rounded parse as the property.
#[test]
fn decimal_sums_round_ties_to_even() {
    let p = |k: u32| 1_i128 << k;
    let totals = [
        p(53) + 1,
        p(53) + 3,
        p(54) - 1,
        p(64) - 1,
        p(64) + p(11),
        p(64) + p(11) + 1,
        p(100) + p(47),
        p(100) + 3 * p(47),
        p(100) + p(47) + 1,
        p(120) - 1,
    ];
    for total in totals {
        for scale in [0, 1, 2, -1, 20] {
            for xs in [
                vec![total],
                vec![-total],
                vec![total - 7, 7],
                vec![-1, total + 1],
            ] {
                let total: i128 = xs.iter().sum();
                let want: f64 = format!("{total}e{}", -i32::from(scale)).parse().unwrap();
                assert_eq!(decimal_sum(&xs, scale), want, "{xs:?} at scale {scale}");
                assert_eq!(decimal256_sum(&xs, scale), want, "{xs:?} at scale {scale}");
            }
        }
    }
    // A tie of the kept bits whose only excess is the remainder of the division by
    // 10^scale, in a sum of more bits than the division keeps: it rounds up, and with
    // no remainder to even.
    for scale in [1_i8, 2] {
        let shift = 14 + 4 * u32::from(scale.unsigned_abs());
        let tie = (p(53) + 1) << shift;
        for (remainder, up) in [(0, false), (1, true), (9, true)] {
            let total = tie * 10_i128.pow(u32::from(scale.unsigned_abs())) + remainder;
            let want: f64 = format!("{total}e{}", -i32::from(scale)).parse().unwrap();
            assert_eq!(want, ((p(53) + 2 * i128::from(up)) << shift) as f64);
            assert_eq!(
                decimal_sum(&[total], scale),
                want,
                "{total} at scale {scale}"
            );
            assert_eq!(
                decimal256_sum(&[total], scale),
                want,
                "{total} at scale {scale}"
            );
        }
    }
    // A tie past 2^128, whose bits below the kept ones fill whole zero limbs: (2^53 + 1)
    // × 2^80 rounds to even, down to 2^133.
    let mut bytes = [0_u8; 32];
    bytes[10..18].copy_from_slice(&((1_u64 << 53) + 1).to_le_bytes());
    let ty = ColumnType::Decimal256 {
        precision: 76,
        scale: 0,
    };
    let mut w = Writer::create(Mem::new(Vec::new())).unwrap();
    let spec = ColumnSpec::new("big", ty, 1);
    let stats = write_column(&mut w, "t", &spec, Values::Bytes(&bytes), None);
    assert_eq!(
        stats.unwrap().unwrap().sum,
        f64::from_bits((1023 + 133) << 52)
    );
}

// ---------------------------------------------------------------------------------------
// What the writer refuses; types and names.

fn input<T: std::fmt::Debug>(r: Result<T, ColumnError>) -> bool {
    matches!(r, Err(ColumnError::Input(_)))
}

#[test]
fn the_writer_refuses_what_breaks_the_spec() {
    let mut w = Writer::create(Mem::new(Vec::new())).unwrap();
    let spec = ColumnSpec {
        batch_rows: 2,
        ..ColumnSpec::new("a", ColumnType::Int32, 3)
    };
    let mut c = ColumnWriter::begin(&mut w, "nodes", &spec, None).unwrap();
    assert!(input(c.write_batch(&[Values::I64(&[1, 2])], &[])));
    assert!(input(c.write_batch(&[Values::I32(&[1])], &[])));
    let bits = Bits {
        bytes: &[3],
        offset: 0,
        len: 2,
    };
    assert!(input(c.write_batch(&[Values::I32(&[1, 2])], &[bits])));
    c.write_batch(&[Values::I32(&[1]), Values::I32(&[2])], &[])
        .unwrap();
    assert!(input(c.finish()));

    let base = ColumnSpec::new("b", ColumnType::Int32, 3);
    let begin = |spec: ColumnSpec<'_>, w: &mut Writer<Mem>| {
        ColumnWriter::begin(w, "nodes", &spec, None).map(|_| ())
    };
    assert!(input(begin(
        ColumnSpec {
            batch_rows: 3,
            ..base
        },
        &mut w
    )));
    assert!(input(begin(
        ColumnSpec {
            batch_rows: 1 << 31,
            ..base
        },
        &mut w
    )));
    assert!(input(begin(ColumnSpec { name: "", ..base }, &mut w)));
    let decimal = ColumnType::Decimal128 {
        precision: 39,
        scale: 0,
    };
    assert!(input(begin(
        ColumnSpec {
            ty: decimal,
            ..base
        },
        &mut w
    )));
    let codes = ColumnType::Dictionary(CodeWidth::U8);
    assert!(input(begin(ColumnSpec { ty: codes, ..base }, &mut w)));
    let (offsets, bytes) = Dictionary::parts(&vec!["x"; 257]);
    let many = Dictionary {
        offsets: &offsets,
        bytes: &bytes,
    };
    assert!(input(begin(
        ColumnSpec {
            ty: codes,
            dictionary: Some(many),
            ..base
        },
        &mut w
    )));
    assert!(input(begin(
        ColumnSpec {
            dictionary: Some(many),
            ..base
        },
        &mut w
    )));
    // One row per batch over 2^40 rows: a layout past 16 MiB.
    assert!(matches!(
        begin(
            ColumnSpec {
                rows: 1 << 40,
                batch_rows: 1,
                ..base
            },
            &mut w
        ),
        Err(ColumnError::TooLarge(_))
    ));

    let (offsets, bytes) = Dictionary::parts(&["a", "b"]);
    let ab = Dictionary {
        offsets: &offsets,
        bytes: &bytes,
    };
    let spec = ColumnSpec {
        dictionary: Some(ab),
        ..ColumnSpec::new("k", codes, 2)
    };
    assert!(input(write_column(&mut w, "edges", &spec, &[0u8, 2], None)));
    // Offsets that do not end at the bytes' length, or strings that are not UTF-8.
    for (offsets, bytes) in [
        (&[0u32, 1, 3][..], &b"abcd"[..]),
        (&[0, 1, 2], &[b'a', 0xFF]),
    ] {
        let spec = ColumnSpec {
            dictionary: Some(Dictionary { offsets, bytes }),
            ..ColumnSpec::new("k2", codes, 0)
        };
        assert!(input(write_column(&mut w, "edges", &spec, &[0u8; 0], None)));
    }
    // A scope that holds a '/', or validity past its bytes.
    let spec = ColumnSpec::new("p", ColumnType::Int32, 1);
    assert!(input(write_column(&mut w, "a/arrow", &spec, &[1i32], None)));
    let spec = ColumnSpec {
        nullable: true,
        ..ColumnSpec::new("q", ColumnType::Int32, 1)
    };
    let mut c = ColumnWriter::begin(&mut w, "nodes", &spec, None).unwrap();
    let past = Bits {
        bytes: &[1],
        offset: 8,
        len: 1,
    };
    assert!(input(c.write_batch(&[Values::I32(&[1])], &[past])));
    drop(c);
    let ty = ColumnType::Decimal128 {
        precision: 3,
        scale: 0,
    };
    let spec = ColumnSpec::new("d", ty, 2);
    assert!(input(write_column(
        &mut w,
        "edges",
        &spec,
        &[999i128, -1000],
        None
    )));
    let spec = ColumnSpec::new("e", ty, 2);
    write_column(&mut w, "edges", &spec, &[999i128, -999], None).unwrap();
    assert!(matches!(
        write_column(&mut w, "edges", &spec, &[1i128, 2], None),
        Err(ColumnError::Container(ContainerError::NameTaken(_)))
    ));
}

/// Each record batch message starts where the body before it ends: the continuation
/// marker, then the length up to its body, which starts at the first page after the
/// message's metadata (spec § 3), less than two pages after the message starts. Bodies
/// of every length up to a page, in steps of 8 bytes, end at every place a message can
/// start.
#[test]
fn each_batch_body_starts_at_the_first_page_after_its_metadata() {
    let mut w = Writer::create(Mem::new(Vec::new())).unwrap();
    let widths: Vec<u32> = (8..=4096).step_by(8).collect();
    for &width in &widths {
        let name = width.to_string();
        let spec = ColumnSpec {
            batch_rows: 1,
            ..ColumnSpec::new(&name, ColumnType::FixedSizeBinary(width), 2)
        };
        let bytes = vec![0xA5_u8; 2 * width as usize];
        write_column(&mut w, "t", &spec, Values::Bytes(&bytes), None).unwrap();
    }
    let file = commit(w);
    for width in widths {
        let (column, layout, _) = sections(&file, "t", &width.to_string());
        let layout = ColumnLayout::parse(&layout).unwrap();
        let batches = layout.batches();
        assert_eq!(batches.len(), 2);
        for pair in batches.windows(2) {
            let at = usize::try_from(pair[0].values.end.next_multiple_of(8)).unwrap();
            let body = pair[1].values.start;
            let length = i32::from_le_bytes(column[at + 4..at + 8].try_into().unwrap());
            assert_eq!(column[at..at + 4], [0xFF; 4], "width {width}");
            assert_eq!(
                at as u64 + 8 + u64::try_from(length).unwrap(),
                body,
                "width {width}"
            );
            assert!(
                body.is_multiple_of(4096) && body - (at as u64) < 8192,
                "width {width}"
            );
            // The first page at or after the metadata: its last non-zero byte is in the
            // page before the body.
            let body = usize::try_from(body).unwrap();
            let end = at + 8 + column[at + 8..body].iter().rposition(|&b| b != 0).unwrap() + 1;
            assert!(
                body - 4096 < end,
                "width {width}: metadata ends at {end}, body at {body}"
            );
        }
    }
}

/// A sink in memory that counts its writes and keeps the length of the longest.
#[derive(Default)]
struct Longest {
    image: Mem,
    writes: usize,
    longest: usize,
}

impl ByteSource for Longest {
    fn len(&self) -> u64 {
        self.image.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        self.image.read_at(offset, buf)
    }
}

impl ByteSink for Longest {
    fn write_at(&mut self, offset: u64, data: &[u8]) -> Result<(), WriteError> {
        self.writes += 1;
        self.longest = self.longest.max(data.len());
        self.image.write_at(offset, data)
    }

    fn set_len(&mut self, len: u64) -> Result<(), WriteError> {
        self.image.set_len(len)
    }

    fn sync(&mut self) -> Result<(), WriteError> {
        Ok(())
    }
}

/// The writer gathers the values of a column before it writes them, and hands them to
/// the sink as it goes, in pieces of about 64 KiB at most: far fewer writes than values,
/// and a column of many small batches never sits whole in its memory.
#[test]
fn a_column_reaches_the_sink_in_pieces() {
    let mut w = Writer::create(Longest::default()).unwrap();
    let values: Vec<i64> = (0..1 << 20).collect();
    let spec = ColumnSpec {
        batch_rows: 1 << 10,
        ..ColumnSpec::new("v", ColumnType::Int64, 1 << 20)
    };
    write_column(&mut w, "t", &spec, &values[..], None).unwrap();
    let sink = w.into_sink();
    assert!(sink.writes <= 1 << 14, "{} writes", sink.writes);
    assert!(
        sink.longest <= (1 << 16) + (1 << 13),
        "a write of {} bytes",
        sink.longest
    );
}

/// A dictionary string is read only between offsets in order and within the strings:
/// an offset moved past the next one, or the last moved past the strings' end, is
/// refused, not read.
#[test]
fn dictionary_offsets_out_of_order_or_past_the_strings_are_refused() {
    let mut w = Writer::create(Mem::new(Vec::new())).unwrap();
    let (offsets, bytes) = Dictionary::parts(&["ab", "cde", "f"]);
    let spec = ColumnSpec {
        dictionary: Some(Dictionary {
            offsets: &offsets,
            bytes: &bytes,
        }),
        ..ColumnSpec::new("k", ColumnType::Dictionary(CodeWidth::U8), 3)
    };
    write_column(&mut w, "edges", &spec, &[0_u8, 1, 2][..], None).unwrap();
    let (column, layout, _) = sections(&commit(w), "edges", "k");
    let layout = ColumnLayout::parse(&layout).unwrap();
    let at = usize::try_from(layout.dictionary().unwrap().offsets.start).unwrap();
    let mut buf = Vec::new();
    let sound = ColumnReader::open(&layout, Mem::new(column.clone())).unwrap();
    assert_eq!(sound.dictionary_entry(1, &mut buf).unwrap(), "cde");
    // Offsets 0, 2, 5, 6: the second becomes 6, past the third; the fourth 7.
    for (i, offset, code) in [(1, 6_i32, 1), (3, 7, 2)] {
        let mut damaged = column.clone();
        damaged[at + 4 * i..at + 4 * i + 4].copy_from_slice(&offset.to_le_bytes());
        let read = ColumnReader::open(&layout, Mem::new(damaged)).unwrap();
        assert!(
            matches!(
                read.dictionary_entry(code, &mut buf),
                Err(ColumnError::Invalid(_))
            ),
            "offset {i} at {offset}"
        );
    }
}

/// A statistics range is a pair of canonical values in order (§ 5): a minimum above the
/// maximum, a NaN or a −0.0 at either end is refused, the range as written is read.
#[test]
fn a_statistics_range_out_of_order_or_not_canonical_is_refused() {
    let floats = |min: f64, max: f64| {
        let mut r = [[0; 32]; 2];
        r[0][..8].copy_from_slice(&min.to_le_bytes());
        r[1][..8].copy_from_slice(&max.to_le_bytes());
        r
    };
    let ints = |min: i32, max: i32| {
        let mut r = [[0; 32]; 2];
        r[0][..4].copy_from_slice(&min.to_le_bytes());
        r[1][..4].copy_from_slice(&max.to_le_bytes());
        r
    };
    let nan = f64::NAN;
    let cases: [(ColumnType, Vec<[[u8; 32]; 2]>); 2] = [
        (
            ColumnType::Float64,
            vec![
                floats(nan, 1.0),
                floats(-1.0, nan),
                floats(-0.0, 1.0),
                floats(-1.0, -0.0),
                floats(2.0, 1.0),
            ],
        ),
        (ColumnType::Int32, vec![ints(1, -1), ints(3, 2)]),
    ];
    for (ty, bad) in cases {
        let mut w = Writer::create(Mem::new(Vec::new())).unwrap();
        let spec = ColumnSpec::new("s", ty, 2);
        match ty {
            ColumnType::Float64 => write_column(&mut w, "t", &spec, &[-1.0_f64, 1.0][..], None),
            _ => write_column(&mut w, "t", &spec, &[-1_i32, 1][..], None),
        }
        .unwrap();
        let (_, layout, stats) = sections(&commit(w), "t", "s");
        let (layout, stats) = (ColumnLayout::parse(&layout).unwrap(), stats.unwrap());
        ColumnStats::parse(&stats, &layout).unwrap();
        let mut magic = stats.clone();
        magic[0] ^= 1;
        assert!(matches!(
            ColumnStats::parse(&magic, &layout),
            Err(ColumnError::Invalid("not a column statistics record"))
        ));
        for [min, max] in bad {
            let mut b = stats.clone();
            b[48..80].copy_from_slice(&min);
            b[80..112].copy_from_slice(&max);
            assert!(
                matches!(
                    ColumnStats::parse(&b, &layout),
                    Err(ColumnError::Invalid(_))
                ),
                "{ty:?} {:?} {:?}",
                &min[..8],
                &max[..8]
            );
        }
    }
}

/// The writer checks each value against its column: a code of every width below the
/// dictionary's size, a decimal256 below 10^precision; it cuts values of several bytes
/// a row into batches of whole rows; and it refuses a count of values other than the
/// rows, and a column finished with batches missing.
#[test]
fn the_writer_checks_every_value_and_cuts_batches_by_rows() {
    let mut w = Writer::create(Mem::new(Vec::new())).unwrap();
    let (offsets, bytes) = Dictionary::parts(&["a", "b"]);
    let ab = Dictionary {
        offsets: &offsets,
        bytes: &bytes,
    };
    for (i, (width, ok, past)) in [
        (CodeWidth::U16, Values::U16(&[1, 0]), Values::U16(&[0, 2])),
        (CodeWidth::U32, Values::U32(&[1, 0]), Values::U32(&[2, 0])),
    ]
    .into_iter()
    .enumerate()
    {
        let spec = |name| ColumnSpec {
            dictionary: Some(ab),
            ..ColumnSpec::new(name, ColumnType::Dictionary(width), 2)
        };
        let (good, bad) = (format!("ok{i}"), format!("past{i}"));
        write_column(&mut w, "edges", &spec(&good), ok, None).unwrap();
        assert!(input(write_column(
            &mut w,
            "edges",
            &spec(&bad),
            past,
            None
        )));
    }
    let ty = ColumnType::Decimal256 {
        precision: 3,
        scale: 0,
    };
    let decimal = |x: u16| {
        let mut b = [0_u8; 32];
        b[..2].copy_from_slice(&x.to_le_bytes());
        b
    };
    let spec = |name| ColumnSpec::new(name, ty, 1);
    write_column(
        &mut w,
        "edges",
        &spec("d999"),
        Values::Bytes(&decimal(999)),
        None,
    )
    .unwrap();
    let past = decimal(1000);
    assert!(input(write_column(
        &mut w,
        "edges",
        &spec("d1000"),
        Values::Bytes(&past),
        None
    )));
    // Four rows of 4 bytes in batches of 2 rows.
    let spec = ColumnSpec {
        batch_rows: 2,
        ..ColumnSpec::new("f", ColumnType::FixedSizeBinary(4), 4)
    };
    let rows: Vec<u8> = (0..16).collect();
    write_column(&mut w, "nodes", &spec, Values::Bytes(&rows), None).unwrap();
    let spec = ColumnSpec {
        batch_rows: 2,
        ..ColumnSpec::new("n", ColumnType::Int32, 4)
    };
    // Refused before anything is written: no batch of a wrong row count is begun.
    let count = |r: Result<_, ColumnError>| matches!(r, Err(ColumnError::Input(m)) if m.contains("another type or count"));
    assert!(count(write_column(
        &mut w,
        "nodes",
        &spec,
        &[1_i32, 2, 3][..],
        None
    )));
    assert!(count(write_column(
        &mut w,
        "nodes",
        &spec,
        &[1_i32, 2, 3, 4, 5][..],
        None
    )));
    // A column finished with a batch missing leaves no section behind.
    let mut c = ColumnWriter::begin(&mut w, "nodes", &spec, None).unwrap();
    c.write_batch(&[Values::I32(&[1, 2])], &[]).unwrap();
    assert!(input(c.finish()));
    assert!(w.get(&SectionNames::new("nodes", "n").column).is_none());
    let file = commit(w);
    let (column, layout, _) = sections(&file, "nodes", "f");
    let layout = ColumnLayout::parse(&layout).unwrap();
    let got: Vec<u8> = stored_rows(&layout, &column)
        .into_iter()
        .flatten()
        .flatten()
        .collect();
    assert_eq!(got, rows);
}

/// Statistics whose counts do not fit the column are refused, each rule alone: counts
/// that do not add up to the rows, more NaNs than values, a NaN in an integer column,
/// a range without a value or a value without a range, a sum of −0.0, a sum of no value.
#[test]
fn statistics_that_do_not_fit_the_column_are_refused_rule_by_rule() {
    let mut w = Writer::create(Mem::new(Vec::new())).unwrap();
    let floats = ColumnSpec::new("f", ColumnType::Float64, 2);
    write_column(&mut w, "t", &floats, &[-1.0_f64, 1.0][..], None).unwrap();
    let nans = ColumnSpec::new("n", ColumnType::Float64, 2);
    write_column(&mut w, "t", &nans, &[f64::NAN, f64::NAN][..], None).unwrap();
    let ints = ColumnSpec::new("i", ColumnType::Int32, 2);
    write_column(&mut w, "t", &ints, &[-1_i32, 1][..], None).unwrap();
    let file = commit(w);
    let word =
        |at: usize, x: u64| move |b: &mut Vec<u8>| b[at..at + 8].copy_from_slice(&x.to_le_bytes());
    type Damage = Box<dyn Fn(&mut Vec<u8>)>;
    let cases: [(&str, Damage); 6] = [
        ("f", Box::new(word(16, 3))),                    // count + nulls != rows
        ("n", Box::new(word(32, 3))),                    // NaNs above the values
        ("i", Box::new(word(32, 1))),                    // a NaN of an integer
        ("f", Box::new(|b: &mut Vec<u8>| b[12] = 0)),    // values, and no range
        ("f", Box::new(word(40, (-0.0_f64).to_bits()))), // a sum of −0.0
        ("n", Box::new(word(40, 1.0_f64.to_bits()))),    // a sum of no value
    ];
    for (i, (name, damage)) in cases.into_iter().enumerate() {
        let (_, layout, stats) = sections(&file, "t", name);
        let layout = ColumnLayout::parse(&layout).unwrap();
        let mut stats = stats.unwrap();
        ColumnStats::parse(&stats, &layout).unwrap();
        damage(&mut stats);
        assert!(
            matches!(
                ColumnStats::parse(&stats, &layout),
                Err(ColumnError::Invalid("the statistics do not fit the column"))
            ),
            "case {i}"
        );
    }
}

/// Each limit of the writer is its last accepted value (spec § 2, § 3.1): a name of 512
/// bytes, 2^30 rows a batch, as many strings as the codes name. One past it is refused.
#[test]
fn each_limit_of_the_writer_is_accepted_and_one_past_it_refused() {
    let mut w = Writer::create(Mem::new(Vec::new())).unwrap();
    let begin = |spec: ColumnSpec<'_>, w: &mut Writer<Mem>| {
        ColumnWriter::begin(w, "nodes", &spec, None).map(|_| ())
    };
    let (at, past) = ("n".repeat(512), "m".repeat(513));
    let spec = ColumnSpec::new(&at, ColumnType::Int32, 1);
    write_column(&mut w, "nodes", &spec, &[1_i32][..], None).unwrap();
    assert!(input(begin(
        ColumnSpec::new(&past, ColumnType::Int32, 1),
        &mut w
    )));
    // Bits: a batch of 2^31 rows is well below 2 GiB, so only the row limit refuses it.
    let bools = ColumnSpec::new("b", ColumnType::Bool, 1 << 32);
    for (batch_rows, ok) in [(1 << 30, true), (1 << 31, false)] {
        let spec = ColumnSpec {
            batch_rows,
            ..bools
        };
        assert_eq!(begin(spec, &mut w).is_ok(), ok, "{batch_rows} rows a batch");
    }
    let codes = ColumnType::Dictionary(CodeWidth::U8);
    let names: Vec<String> = (0..256).map(|i| i.to_string()).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let (offsets, bytes) = Dictionary::parts(&names);
    let spec = ColumnSpec {
        dictionary: Some(Dictionary {
            offsets: &offsets,
            bytes: &bytes,
        }),
        ..ColumnSpec::new("k", codes, 1)
    };
    begin(spec, &mut w).unwrap();
    // The longest section name of a column, its layout's, at the container's limit.
    for (scope, ok) in [("s".repeat(1015), true), ("t".repeat(1016), false)] {
        let spec = ColumnSpec::new("c", ColumnType::Int32, 1);
        assert_eq!(SectionNames::new(&scope, "c").layout.len(), scope.len() + 9);
        let written = write_column(&mut w, &scope, &spec, &[7_i32][..], None);
        assert_eq!(written.is_ok(), ok, "{written:?}");
    }
    // A layout of exactly 16 MiB, with and without a dictionary (80 header bytes, the
    // name, 32 for a dictionary, 40 a batch): one batch more is too large.
    let (offsets, bytes) = Dictionary::parts(&["a"]);
    let one = Dictionary {
        offsets: &offsets,
        bytes: &bytes,
    };
    for (name, dictionary, batches) in [
        ("p".repeat(16), None, 419_428_u64),
        ("q".repeat(24), Some(one), 419_427),
    ] {
        let ty = match dictionary {
            Some(_) => ColumnType::Dictionary(CodeWidth::U8),
            None => ColumnType::Int32,
        };
        for (rows, ok) in [(batches, true), (batches + 1, false)] {
            let spec = ColumnSpec {
                batch_rows: 1,
                dictionary,
                ..ColumnSpec::new(&name, ty, rows)
            };
            let begun = begin(spec, &mut w);
            assert_eq!(begun.is_ok(), ok, "{rows} batches: {begun:?}");
            assert!(ok || matches!(begun, Err(ColumnError::TooLarge(_))));
        }
    }
    // The reader takes the name of 512 bytes, and refuses a batch row count that is
    // not a power of two even when the batch count fits it.
    let file = commit(w);
    let (_, layout, _) = sections(&file, "nodes", &at);
    let mut layout = layout;
    assert_eq!(ColumnLayout::parse(&layout).unwrap().name(), at);
    layout[24..32].copy_from_slice(&3_u64.to_le_bytes());
    assert!(matches!(
        ColumnLayout::parse(&layout),
        Err(ColumnError::Invalid(m)) if m.contains("batch count")
    ));
}

/// A dictionary layout whose string bytes, added up by the reader, would pass 2^64
/// is refused, not a panic or an inverted range.
/// A dictionary whose body would reach 2 GiB is refused, by its bytes or by its
/// strings' offsets alone.
#[test]
fn a_dictionary_past_two_gib_is_refused() {
    for (width, strings, string_bytes) in [(8u32, 1u64, u64::MAX - 4099), (32, 1 << 29, 1)] {
        let mut b = b"EGCOLLAY".to_vec();
        b.extend_from_slice(&1u32.to_le_bytes()); // version
        b.extend_from_slice(&0u32.to_le_bytes()); // flags
        for x in [0u64, 1, 0, 4330] {
            b.extend_from_slice(&x.to_le_bytes()); // rows, batch rows, batches, column bytes
        }
        b.extend_from_slice(&[8, 0, 0, 0]); // dictionary, not nullable
        for x in [width, 0, 1] {
            b.extend_from_slice(&x.to_le_bytes()); // code width, parameter 2, name length
        }
        b.extend_from_slice(&strings.to_le_bytes());
        b.extend_from_slice(&string_bytes.to_le_bytes());
        b.extend_from_slice(b"x\0\0\0\0\0\0\0");
        b.resize(120, 0);
        assert!(
            matches!(
                ColumnLayout::parse(&b),
                Err(ColumnError::Invalid(
                    "the dictionary body would reach 2 GiB"
                ))
            ),
            "{strings} strings of {string_bytes} bytes"
        );
    }
}

#[test]
fn types_and_names() {
    assert_eq!(ColumnType::edge_id((1 << 32) - 1), ColumnType::UInt32);
    assert_eq!(ColumnType::edge_id(1 << 32), ColumnType::UInt64);
    assert_eq!(ColumnType::Float32.default_batch_rows(), 1 << 26);
    assert_eq!(ColumnType::Bool.default_batch_rows(), 1 << 26);
    let wide = ColumnType::Decimal256 {
        precision: 76,
        scale: 0,
    };
    assert_eq!(wide.default_batch_rows(), 1 << 25);
    assert_eq!(
        ColumnType::FixedSizeBinary(1 << 20).default_batch_rows(),
        1 << 10
    );
    let n = SectionNames::new("adjacency.out.pair", "weight");
    assert_eq!(n.column, "adjacency.out.pair/arrow/weight");
    assert_eq!(n.layout, "adjacency.out.pair/layout/weight");
    assert_eq!(n.stats, "adjacency.out.pair/stats/weight");
}

/// A batch given in pieces through `begin_batch`, `push` and `end_batch` makes the bytes
/// of the same batch given whole, for any cut of the pieces; and the calls refuse what
/// breaks a batch, as `write_batch` does.
#[test]
fn a_batch_in_pieces_is_the_batch_given_whole() {
    let values: Vec<i64> = (0..2_500).map(|i| i * 7 - 3_000).collect();
    let spec = ColumnSpec {
        batch_rows: 1024,
        ..ColumnSpec::new("t", ColumnType::Timestamp(TimeUnit::Microsecond), 2_500)
    };
    let whole = {
        let mut w = Writer::create(Mem::default()).unwrap();
        write_column(&mut w, "s", &spec, &values[..], None).unwrap();
        sections(&commit(w), "s", "t")
    };
    for cut in [1, 7, 1000, 1024] {
        let mut w = Writer::create(Mem::default()).unwrap();
        let mut c = ColumnWriter::begin(&mut w, "s", &spec, None).unwrap();
        for batch in values.chunks(1024) {
            c.begin_batch().unwrap();
            for piece in batch.chunks(cut) {
                c.push(Values::I64(piece)).unwrap();
            }
            c.end_batch().unwrap();
        }
        c.finish().unwrap();
        assert!(sections(&commit(w), "s", "t") == whole, "pieces of {cut}");
    }

    let mut w = Writer::create(Mem::default()).unwrap();
    let mut c = ColumnWriter::begin(&mut w, "s", &spec, None).unwrap();
    assert!(
        input(c.push(Values::I64(&values[..1]))),
        "a push outside a batch"
    );
    assert!(input(c.end_batch()), "an end outside a batch");
    c.begin_batch().unwrap();
    assert!(input(c.begin_batch()), "a batch inside a batch");
    assert!(input(c.push(Values::U64(&[1]))), "values of another type");
    assert!(
        input(c.push(Values::I64(&values[..1025]))),
        "more rows than the batch"
    );
    c.push(Values::I64(&values[..1023])).unwrap();
    assert!(input(c.end_batch()), "an end before the batch's rows");
    assert!(
        input(c.write_batch(&[Values::I64(&values[..1024])], &[])),
        "a whole batch inside one"
    );
    assert!(input(c.finish()), "a finish inside a batch");
}

/// Values, validity and bits read back from any row: unaligned first rows, ranges of more
/// than one read buffer, and ranges across batches, of a nullable `bool` and `u32` column.
#[test]
fn values_read_back_from_any_row() {
    const ROWS: usize = (1 << 20) + 17;
    let mut rng = SplitMix64::new(11);
    let valid: Vec<bool> = (0..ROWS)
        .map(|_| !rng.next_u64().is_multiple_of(5))
        .collect();
    // A null row stores false (§ 3.3).
    let flags: Vec<bool> = (0..ROWS)
        .map(|i| valid[i] && rng.next_u64().is_multiple_of(3))
        .collect();
    let numbers: Vec<u32> = (0..ROWS)
        .map(|i| {
            if valid[i] {
                u32::try_from(i).unwrap()
            } else {
                0
            }
        })
        .collect();
    let bitmap: Vec<u8> = valid
        .chunks(8)
        .map(|c| {
            c.iter()
                .enumerate()
                .fold(0, |b, (i, &v)| b | (u8::from(v) << i))
        })
        .collect();
    let mut w = Writer::create(Mem::default()).unwrap();
    let per = 1 << 20;
    for (name, ty) in [("flag", ColumnType::Bool), ("number", ColumnType::UInt32)] {
        let spec = ColumnSpec {
            nullable: true,
            batch_rows: per as u64,
            ..ColumnSpec::new(name, ty, ROWS as u64)
        };
        let mut column = ColumnWriter::begin(&mut w, "nodes", &spec, None).unwrap();
        for start in (0..ROWS).step_by(per) {
            let end = ROWS.min(start + per);
            let values = match ty {
                ColumnType::Bool => Values::Bool(&flags[start..end]),
                _ => Values::U32(&numbers[start..end]),
            };
            let bits = Bits {
                bytes: &bitmap,
                offset: start as u64,
                len: (end - start) as u64,
            };
            column.write_batch(&[values], &[bits]).unwrap();
        }
        column.finish().unwrap();
    }
    let file = commit(w);
    let open = |name: &str| {
        let names = SectionNames::new("nodes", name);
        let layout = ColumnLayout::parse(&section(&file, &names.layout).unwrap()).unwrap();
        (layout, file.section(&names.column).unwrap())
    };
    let (flag_layout, flag_section) = open("flag");
    let (number_layout, number_section) = open("number");
    let flag = ColumnReader::open(&flag_layout, &flag_section).unwrap();
    let number = ColumnReader::open(&number_layout, &number_section).unwrap();
    for (first, len) in [
        (0, ROWS),
        (1, 600_000),
        (7, (1 << 19) + 9),
        (9, (1 << 20) - 9),
        (per - 3, 20),
        (ROWS - 5, 5),
        (3, 0),
    ] {
        let range = first..first + len;
        let mut got = vec![false; len];
        flag.read_bools(first as u64, &mut got).unwrap();
        assert!(got == flags[range.clone()], "bools {first} {len}");
        flag.read_valid(first as u64, &mut got).unwrap();
        assert!(got == valid[range.clone()], "validity {first} {len}");
        let mut values = vec![0_u32; len];
        number.read(first as u64, &mut values).unwrap();
        assert!(values == numbers[range], "values {first} {len}");
    }
    let mut past = [false; 2];
    assert!(flag.read_bools((ROWS - 1) as u64, &mut past).is_err());
    assert!(number.read(0, &mut [0_u64; 1]).is_err(), "another type");
}

/// The most strings each code width names (spec § 2): 2^8, 2^16, and 2^31 − 1, an Arrow
/// array's limit.
#[test]
fn code_widths_name_the_specified_number_of_strings() {
    let widths = [CodeWidth::U8, CodeWidth::U16, CodeWidth::U32];
    assert_eq!(
        widths.map(CodeWidth::most_values),
        [256, 65_536, (1 << 31) - 1]
    );
}

/// A type parameter out of range is refused before anything is written, each bound on
/// its own; the bounds themselves are accepted.
#[test]
fn type_parameters_out_of_range_are_refused() {
    let write = |ty: ColumnType, values: Values<'_>| {
        let mut w = Writer::create(Mem::new(Vec::new())).unwrap();
        write_column(&mut w, "t", &ColumnSpec::new("c", ty, 0), values, None).map(|_| ())
    };
    let refused = |r: Result<(), ColumnError>| matches!(r, Err(ColumnError::Input(_)));
    for (precision, scale, ok) in [
        (1, -76, true),
        (76, 76, true),
        (0, 0, false),
        (77, 0, false),
        (1, 77, false),
        (1, -77, false),
    ] {
        let ty = ColumnType::Decimal256 { precision, scale };
        assert_eq!(!refused(write(ty, Values::Bytes(&[]))), ok, "{ty:?}");
    }
    for (precision, scale, ok) in [(38, 0, true), (39, 0, false), (1, 77, false)] {
        let ty = ColumnType::Decimal128 { precision, scale };
        assert_eq!(!refused(write(ty, Values::I128(&[]))), ok, "{ty:?}");
    }
    for (width, ok) in [
        (1, true),
        (1 << 20, true),
        (0, false),
        ((1 << 20) + 1, false),
    ] {
        let ty = ColumnType::FixedSizeBinary(width);
        assert_eq!(!refused(write(ty, Values::Bytes(&[]))), ok, "{ty:?}");
    }
}
