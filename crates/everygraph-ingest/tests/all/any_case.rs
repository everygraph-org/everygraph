// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Hexadecimal addresses and UUIDs in any case (`docs/api-sketch.md` § 2.2): one address in two
//! cases is one node, from a text and from Parquet, when every identifier of a column has that
//! form.

use std::sync::Arc;

use everygraph_core::{Budget, Memory, MemorySource};
use everygraph_format::container::{Container, Provenance};
use everygraph_ingest::build::{BuildOptions, GraphOptions, Report, Silent, build};
use everygraph_ingest::ids::{Dictionary, Key, KeyKind, MemoryScratch, OwnedKey};
use everygraph_ingest::parquet::{ParquetOptions, ParquetTable};
use everygraph_ingest::table::EdgeTable;
use everygraph_ingest::text::{IdType, OnInvalid, TextOptions, TextReader};
use parquet::basic::Encoding;
use parquet::data_type::{ByteArray, FixedLenByteArray, FixedLenByteArrayType};
use parquet::file::properties::WriterProperties;
use parquet::file::writer::SerializedFileWriter;
use parquet::schema::parser::parse_message_type;

use crate::support::build::read_back;
use crate::support::parquet::{Ids, Table, Writing};

const UUID: &str = "3F2504E0-4F89-11D3-9A0C-0305E82C3301";

/// The graph file of `table`, and its report.
fn graph<E: EdgeTable>(table: &E) -> (Vec<u8>, Report) {
    let options = BuildOptions::new(GraphOptions::default(), std::num::NonZeroUsize::MIN);
    let sink = MemorySource::new(Vec::new());
    let built = build(
        table,
        &options,
        &Memory::unlimited(),
        &MemoryScratch,
        sink,
        &Silent,
    );
    let (sink, report) = built.unwrap().commit(Provenance::default()).unwrap();
    (sink.into_inner(), report)
}

fn of_text(text: &str, options: &TextOptions) -> (Vec<u8>, Report) {
    graph(
        &TextReader::open_within(
            MemorySource::new(text.as_bytes()),
            options,
            &Memory::unlimited(),
        )
        .unwrap(),
    )
}

/// An address and a UUID of `n`, in lowercase.
fn address(n: u32) -> String {
    format!("0x{:040x}", u128::from(n) * 0xABCD_EF01_2345_6789)
}

fn uuid(n: u32) -> String {
    let hex = format!("{:032x}", u128::from(n) * 0xABCD_EF01_2345_6789_ABCD);
    let parts = [
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..],
    ];
    parts.join("-")
}

/// `rows` as they are, every second identifier in uppercase after its prefix.
fn mixed(rows: &[[String; 2]]) -> Vec<[String; 2]> {
    let upper = |id: &String| match id.strip_prefix("0x") {
        Some(digits) => format!("0x{}", digits.to_uppercase()),
        None => id.to_uppercase(),
    };
    (rows.iter().enumerate())
        .map(|(row, [s, t])| match row % 2 {
            0 => [upper(s), t.clone()],
            _ => [s.clone(), upper(t)],
        })
        .collect()
}

fn as_csv(rows: &[[String; 2]]) -> String {
    let rows = rows.iter().map(|[s, t]| format!("{s},{t}\n"));
    std::iter::once("from,to\n".to_owned())
        .chain(rows)
        .collect()
}

fn as_parquet(rows: &[[String; 2]]) -> ParquetTable<Vec<MemorySource<Vec<u8>>>> {
    let column = |k: usize| {
        rows.iter()
            .map(|row| Some(row[k].clone().into_bytes()))
            .collect()
    };
    let table = Table {
        ids: Ids::Strings(column(0), column(1)),
        weight: None,
        time: None,
        kind: None,
        optional: false,
    };
    open(table.write(&Writing::default()), &ParquetOptions::default())
}

fn open(bytes: Vec<u8>, options: &ParquetOptions) -> ParquetTable<Vec<MemorySource<Vec<u8>>>> {
    ParquetTable::open(
        vec![MemorySource::new(bytes)],
        options,
        &Memory::unlimited(),
    )
    .unwrap()
}

/// The rows in mixed case give the graph of those in lowercase: the same nodes, in lowercase, and
/// the same lists; each is looked up in any case; and the report says that a case was joined only
/// where there were two. So a text and a Parquet file.
#[test]
fn one_address_in_two_cases_is_one_node() {
    for id in [address, uuid] {
        let rows: Vec<_> = (0..300_u32).map(|n| [id(n % 40), id(n * 7 % 60)]).collect();
        let two_cases = mixed(&rows);
        let expected = read_back(&of_text(&as_csv(&rows), &TextOptions::default()).0);
        let built = [
            of_text(&as_csv(&rows), &TextOptions::default()),
            of_text(&as_csv(&two_cases), &TextOptions::default()),
            graph(&as_parquet(&rows)),
            graph(&as_parquet(&two_cases)),
        ];
        for (k, (bytes, report)) in built.iter().enumerate() {
            let stored = read_back(bytes);
            assert_eq!(stored.keys.len(), 60);
            assert_eq!(
                (&stored.keys, &stored.lists),
                (&expected.keys, &expected.lists),
                "{k}"
            );
            assert_eq!(report.remarks.lowered, k % 2 == 1, "{k}");
            let said = stored.parameters.get("ids_lowered").map(String::as_str);
            assert_eq!(said, report.remarks.lowered.then_some("true"));
            assert_eq!(stored.parameters["ids"], "string");
            let file = Container::open(MemorySource::new(&bytes[..])).unwrap();
            let budget = Budget::unlimited();
            let ids = Dictionary::open(&budget, |name| file.find(name)).unwrap();
            for given in &two_cases {
                let of = |id: &str| ids.lookup(Key::from(id)).unwrap().unwrap();
                let node = of(&given[0]);
                assert_eq!(node, of(&given[0].to_lowercase()));
                assert_eq!(
                    ids.key(node).unwrap(),
                    OwnedKey::Text(given[0].to_lowercase())
                );
            }
        }
    }
}

/// The nodes of `rows`, each in the case of `written`.
fn nodes(rows: &[[String; 2]], written: impl Fn(&String) -> String) -> Vec<String> {
    let nodes: std::collections::BTreeSet<_> = rows.iter().flatten().map(written).collect();
    nodes.into_iter().collect()
}

/// One identifier of another form in each column, wherever it is, leaves the addresses as they
/// are written: no row is refused or left out for it, and an address in two cases is then two
/// nodes. The same for a caller that asked for text.
#[test]
fn one_name_among_the_addresses_of_each_column_leaves_them_as_they_are_written() {
    let rows: Vec<_> = (0..6000_u32)
        .map(|n| [address(n), address(n + 1)])
        .collect();
    let rows = mixed(&rows);
    let as_text = TextOptions {
        ids: IdType::String,
        ..TextOptions::default()
    };
    let (bytes, report) = of_text(&as_csv(&rows), &as_text);
    let stored = read_back(&bytes);
    assert_eq!(stored.parameters["ids"], "as_written");
    assert_eq!(
        (stored.keys.len(), report.remarks.lowered),
        (nodes(&rows, String::clone).len(), false)
    );
    // Beyond the first keys, which say the form.
    for at in [[0, 0], [5999, 5999], [0, 5999]] {
        let mut rows = rows.clone();
        rows[at[0]][0] = "Exchange Wallet".to_owned();
        rows[at[1]][1] = "Exchange Wallet".to_owned();
        for on_invalid in [OnInvalid::Refuse, OnInvalid::Skip] {
            let options = TextOptions {
                on_invalid,
                ..TextOptions::default()
            };
            for (bytes, report) in [of_text(&as_csv(&rows), &options), graph(&as_parquet(&rows))] {
                let mut keys = read_back(&bytes).keys;
                keys.sort_unstable();
                assert_eq!(keys, nodes(&rows, String::clone), "{at:?}");
                assert_eq!(report.rejected, 0);
                assert!(!report.remarks.lowered);
            }
        }
    }
}

/// The form is that of a column: beside names, or addresses of another length, the addresses of a
/// column that has nothing else are in lowercase and looked up in any case. The other column keeps
/// its names as they are, and an address in it is the same node.
#[test]
fn a_column_of_addresses_is_one_beside_names_and_hashes() {
    let hash = |n: u32| format!("0x{:064X}", u128::from(n) * 0xABCD_EF01_2345_6789);
    let name =
        |n: u32| ["Binance".to_owned(), "KRAKEN".to_owned(), hash(n)][n as usize % 3].clone();
    let late = |n: u32| match n {
        5000.. => name(n),
        _ => address(n + 1),
    };
    let lower = |id: &String| match id.starts_with("0x") {
        true => id.to_lowercase(),
        false => id.clone(),
    };
    let as_is = |id: &String| match id.len() {
        66 => id.clone(),
        _ => lower(id),
    };
    type Of<'a> = &'a dyn Fn(u32) -> String;
    let cases: [(Of<'_>, Of<'_>, &dyn Fn(&String) -> String); 5] = [
        (&address, &name, &as_is),
        (&name, &address, &as_is),
        // Beyond the first keys.
        (&address, &late, &as_is),
        (&address, &hash, &lower),
        (&uuid, &address, &lower),
    ];
    for (at, (source, target, expected)) in cases.into_iter().enumerate() {
        let rows: Vec<_> = (0..6000_u32).map(|n| [source(n), target(n)]).collect();
        // Names in uppercase are other names.
        let two_cases: Vec<_> = (rows.iter().zip(mixed(&rows)))
            .map(|(row, upper)| {
                let of = |k: usize| match row[k].starts_with("0x") || row[k].len() == 36 {
                    true => upper[k].clone(),
                    false => row[k].clone(),
                };
                [of(0), of(1)]
            })
            .collect();
        let uuids = |id: &String| match id.len() {
            36 => id.to_lowercase(),
            _ => expected(id),
        };
        for (bytes, report) in [
            of_text(&as_csv(&two_cases), &TextOptions::default()),
            graph(&as_parquet(&two_cases)),
        ] {
            let mut keys = read_back(&bytes).keys;
            keys.sort_unstable();
            assert_eq!(keys, nodes(&two_cases, uuids), "{at}");
            assert!(report.remarks.lowered);
            let file = Container::open(MemorySource::new(&bytes[..])).unwrap();
            let budget = Budget::unlimited();
            let ids = Dictionary::open(&budget, |name| file.find(name)).unwrap();
            ids.verify().unwrap();
            let of = |id: &str| ids.lookup(Key::from(id)).unwrap();
            for [s, t] in &two_cases {
                assert!(of(s).is_some() && of(s) == of(&uuids(s)), "{at}: {s}");
                assert!(of(t).is_some() && of(t) == of(&uuids(t)), "{at}: {t}");
            }
            assert_eq!(of("BINANCE"), None);
        }
    }
}

/// A Parquet file of one row group with two columns of UUIDs, 16 bytes each, `None` for a null.
fn of_uuids(rows: &[[Option<u128>; 2]], encoding: Option<Encoding>) -> Vec<u8> {
    let schema = "message t { optional fixed_len_byte_array(16) from (UUID); \
                  optional fixed_len_byte_array(16) to (UUID); }";
    let schema = Arc::new(parse_message_type(schema).unwrap());
    let properties = WriterProperties::builder()
        .set_dictionary_enabled(encoding.is_none())
        .set_encoding(encoding.unwrap_or(Encoding::PLAIN))
        .set_data_page_row_count_limit(50)
        .set_write_batch_size(10);
    let properties = Arc::new(properties.build());
    let mut writer = SerializedFileWriter::new(Vec::new(), schema, properties).unwrap();
    let mut group = writer.next_row_group().unwrap();
    for k in 0..2 {
        let mut column = group.next_column().unwrap().unwrap();
        let values = rows.iter().filter_map(|row| row[k]);
        let values: Vec<FixedLenByteArray> = values
            .map(|id| ByteArray::from(id.to_be_bytes().to_vec()).into())
            .collect();
        let levels: Vec<i16> = rows.iter().map(|row| i16::from(row[k].is_some())).collect();
        (column.typed::<FixedLenByteArrayType>())
            .write_batch(&values, Some(&levels), None)
            .unwrap();
        column.close().unwrap();
    }
    group.close().unwrap();
    writer.into_inner().unwrap()
}

/// A column of UUIDs of 16 bytes gives the graph of the same UUIDs as text, in every encoding and
/// beside nulls, whose rows are invalid: its nodes are named by the text, and none is counted as
/// one that is not UTF-8.
#[test]
fn a_column_of_uuids_is_the_same_as_their_text() {
    let id = |n: u128| n * 0x0123_4567_89AB_CDEF_0123_4567;
    let rows: Vec<_> = (0..400_u128)
        .map(|n| [Some(id(n % 90)), (n % 31 != 5).then(|| id(n * 11 % 120))])
        .collect();
    let written = |id: u128| {
        let hex = format!("{id:032x}");
        [
            &hex[..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..],
        ]
        .join("-")
    };
    let text: Vec<_> = (rows.iter())
        .filter_map(|&[s, t]| Some([written(s?), written(t?)]))
        .collect();
    let expected = read_back(&of_text(&as_csv(&text), &TextOptions::default()).0);
    let skip = ParquetOptions {
        on_invalid: OnInvalid::Skip,
        ..ParquetOptions::default()
    };
    let encodings = [
        None,
        Some(Encoding::PLAIN),
        Some(Encoding::BYTE_STREAM_SPLIT),
        Some(Encoding::DELTA_BYTE_ARRAY),
    ];
    for encoding in encodings {
        let table = open(of_uuids(&rows, encoding), &skip);
        let (bytes, report) = graph(&table);
        let stored = read_back(&bytes);
        assert_eq!(
            (&stored.keys, &stored.lists),
            (&expected.keys, &expected.lists),
            "{encoding:?}"
        );
        assert_eq!(report.remarks.not_utf8, 0);
        assert_eq!(
            report.rejected,
            rows.iter().filter(|row| row[1].is_none()).count() as u64
        );
    }
    let kind = |bytes: &[u8]| {
        let file = Container::open(MemorySource::new(bytes)).unwrap();
        let form = Dictionary::form_of(|name| file.find(name)).unwrap();
        form.map(|form| form.kind)
    };
    let (bytes, _) = graph(&open(of_uuids(&rows, None), &skip));
    assert_eq!(kind(&bytes), Some(KeyKind::Uuid));
    assert_eq!(
        kind(&of_text(&format!("a,b\n{UUID},x\n"), &TextOptions::default()).0),
        Some(KeyKind::Bytes)
    );
}
