// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The layers and the names of the regions that a map has from columns (§ 5.3 and § 5.6).

use std::num::NonZeroUsize;
use std::sync::Arc;

use everygraph_community::map::MapOptions;
use everygraph_community::map::summary::{By, Kept};
use everygraph_core::{Budget, ByteSource, Memory, MemorySource, par};
use everygraph_format::columns::{BatchLayout, ColumnLayout, ColumnType, SectionNames, TimeUnit};
use everygraph_format::container::{Container, Domain, ResultKey, Role, Writer};
use everygraph_map::builder::{Asked, Layer, LayerFrom, LeftOut, Plan, Request, build};
use everygraph_map::egmap::{KnownLayer, LayerType, MapReader, Metadata, Origin, RegionKind};
use everygraph_oracle::rng::SplitMix64;
use everygraph_oracle::tier::tier;

use crate::builder::{graphs, recounted, small};
use crate::graphs::about;
use crate::mapped::{Graph, Mapped, Rows, TEXT, by, least, random, tiles};
use crate::support::labels::short;
use crate::writer::digest;
use crate::{Mem, bounded, open, read_array};

/// A layer for each of the node columns `names`, with their names.
fn of_columns<'a>(names: &[&'a str]) -> Vec<Layer<'a>> {
    let layer = |&name| Layer {
        title: name,
        unit: None,
        from: LayerFrom::Column(name),
    };
    names.iter().map(layer).collect()
}

/// The map of `m` with `layers` and `label`, and what it has not.
fn made(m: &Mapped, layers: &[Layer<'_>], label: Option<&Kept<'_>>) -> (Vec<u8>, Vec<LeftOut>) {
    made_by(m, |request, memory| {
        let request = &Request {
            layers,
            label,
            ..*request
        };
        let plan = Plan::new(request, memory, 1).unwrap();
        let mut sink = Mem::new(Vec::new());
        let left = build(request, memory, &plan, &mut sink, None::<&mut Mem>).unwrap();
        (sink.into_inner(), left)
    })
}

fn made_by<R>(m: &Mapped, f: impl FnOnce(&Request<'_, &MemorySource<&[u8]>>, &Memory) -> R) -> R {
    m.asked(&[1], |request| f(request, &Memory::unlimited()))
}

/// What `metadata` says of its layer `name`.
fn layer<'m>(metadata: &'m Metadata, name: &str) -> &'m KnownLayer {
    match &metadata.layers[name] {
        everygraph_map::egmap::Layer::Known(known) => known,
        later => panic!("{later:?}"),
    }
}

fn u64s(map: &MapReader<Mem>, name: &str) -> Vec<u64> {
    let bytes = read_array(map, name);
    bytes
        .as_chunks()
        .0
        .iter()
        .map(|&b| u64::from_le_bytes(b))
        .collect()
}

const DECIMAL: ColumnType = ColumnType::Decimal128 {
    precision: 38,
    scale: 2,
};
const WIDE: ColumnType = ColumnType::Decimal256 {
    precision: 76,
    scale: -3,
};

/// The columns of [`columns`], of every type that a layer has.
const NAMES: [&str; 17] = [
    "int8", "int16", "int32", "int64", "uint8", "uint16", "uint32", "uint64", "float32", "float64",
    "decimal", "wide", "bool", "text", "whole", "nothing", "same",
];

/// Adds the columns [`NAMES`] of `n` nodes: values from all of the range of their type, a null in
/// seven or a NaN in eleven; and one each without a null, without a value and of one value.
fn columns(w: &mut Writer<Mem>, n: u32) {
    let mut rng = SplitMix64::new(3);
    // Bytes of any number, from numbers of few bits to those of all.
    let mut raw = move || {
        let some = rng.next_u64() >> (rng.next_u64() % 64);
        if rng.next_u64().is_multiple_of(2) {
            !some
        } else {
            some
        }
    };
    let mut any = |i: u32| (i % 7 != 3).then(&mut raw);
    macro_rules! ints {
        ($($name:literal $rows:ident $ty:ident $t:ty),*) => {$(
            let rows = (0..n).map(|i| any(i).map(|x| x as $t)).collect();
            Rows::$rows(rows).of_nodes(w, $name, ColumnType::$ty);
        )*};
    }
    ints!("int8" I8 Int8 i8, "int16" I16 Int16 i16, "int32" I32 Int32 i32, "int64" I64 Int64 i64);
    ints!("uint8" U8 UInt8 u8, "uint16" U16 UInt16 u16, "uint32" U32 UInt32 u32);
    ints!("uint64" U64 UInt64 u64);
    let rows = (0..n).map(|i| any(i).map(|x| (x as i64) as f32 / 1024.0));
    let rows = rows
        .zip(0..)
        .map(|(x, i)| if i % 11 == 5 { Some(f32::NAN) } else { x });
    Rows::F32(rows.collect()).of_nodes(w, "float32", ColumnType::Float32);
    // Of any exponent, but the largest of which no square is a float.
    let rows = (0..n).map(|i| any(i).map(f64::from_bits)).zip(0..);
    let rows = rows.map(|(x, i)| match x {
        Some(x) if i % 11 == 5 || !(x * x).is_finite() => Some(f64::NAN),
        Some(x) => Some(x * f64::from(2_u32).powi(-20)),
        None => None,
    });
    Rows::F64(rows.collect()).of_nodes(w, "float64", ColumnType::Float64);
    let ten = |digits| 10_i128.pow(digits);
    let rows = (0..n).map(|i| any(i).map(|x| i128::from(x as i64) * ten(19) + i128::from(i)));
    Rows::I128(rows.collect()).of_nodes(w, "decimal", DECIMAL);
    let rows = (0..n).map(|i| any(i).map(|x| crate::support::map::far(x as i64)));
    Rows::I256(rows.collect()).of_nodes(w, "wide", WIDE);
    let rows = (0..n).map(|i| any(i).map(|x| x % 3 == 0));
    Rows::Bool(rows.collect()).of_nodes(w, "bool", ColumnType::Bool);
    let words = ["bank", "exchange", "", "ß", "a", "z"].map(str::to_owned);
    let rows = (0..n).map(|i| any(i).map(|x| words[(x % 13 % 6) as usize].clone()));
    Rows::Text(rows.collect()).of_nodes(w, "text", TEXT);
    let rows = (0..n).map(|i| Some(i64::from(i) - 50));
    Rows::I64(rows.collect()).of_nodes(w, "whole", ColumnType::Int64);
    Rows::F64(vec![None; n as usize]).of_nodes(w, "nothing", ColumnType::Float64);
    let same = (0..n).map(|i| any(i).map(|_| 0.1));
    Rows::F64(same.collect()).of_nodes(w, "same", ColumnType::Float64);
}

/// The key of a result of `m` with a row for each node, and its column.
fn result(m: &Mapped, domain: Domain) -> ResultKey {
    m.asked(&[1], |request| {
        let key = ResultKey::new(request.tree.graph(), "score", 1, true).unwrap();
        key.describe(domain, [("of", Role::Value)]).unwrap()
    })
}

fn with_result(m: Mapped, key: &ResultKey, rows: Rows, ty: ColumnType) -> Mapped {
    m.with(|w| {
        w.begin_result(key, &about()).unwrap();
        rows.write(("of", ty), |spec| w.result_column(key, spec).unwrap());
    })
}

/// 4,000 nodes in communities of two: more regions, and floats of more exponents in them, than are
/// made at once.
fn pairs() -> (String, Mapped) {
    let n = 4_000;
    let partition = (0..n).map(|v| v / 2).collect();
    let m = Mapped::new(
        Graph::new(n, false, &random(n, n, 5)),
        Some(partition),
        &small(),
    );
    ("pairs".into(), m)
}

/// Every array of a layer is what a count from its column gives: each statistic of each region of
/// the exact numbers, rounded once. The program that counts has nothing of this crate.
#[test]
fn a_layer_is_what_its_column_gives() {
    let mut all = Vec::new();
    for (name, m) in graphs(false).into_iter().chain([pairs()]) {
        let n = m.graph.n;
        let m = m.with(|w| columns(w, n));
        let key = result(&m, Domain::Nodes);
        let rows = (0..n)
            .map(|v| (v % 5 > 0).then(|| f64::from(v) / 3.0))
            .collect();
        let m = with_result(m, &key, Rows::F64(rows), ColumnType::Float64);
        let mut layers = of_columns(&NAMES);
        layers.push(Layer {
            title: "a score",
            unit: Some("points"),
            from: LayerFrom::Result {
                key: &key,
                column: "of",
            },
        });
        let (file, left) = made(&m, &layers, None);
        assert_eq!(left, [], "{name}");
        let map = open(file.clone()).unwrap();
        map.verify(&bounded())
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(map.metadata().layers.len(), 18);
        let score = layer(map.metadata(), "l18");
        assert_eq!(
            (&score.title[..], score.unit.as_deref()),
            ("a score", Some("points"))
        );
        // Only the columns with a node without a value say which have one.
        for (i, name) in NAMES.iter().enumerate() {
            let there = map.section(&format!("layers.l{}.valid", i + 1)).is_some();
            assert!(n < 11 || there == (*name != "whole"), "{name}");
        }
        all.push((file, m.bytes));
    }
    let maps: Vec<_> = all
        .iter()
        .map(|(map, graph)| (map.clone(), &graph[..]))
        .collect();
    if let Some(found) = recounted("layers", &maps) {
        found.unwrap();
    }
}

/// The values of a layer that one can add up by hand.
#[test]
fn a_layer_of_a_few_numbers() {
    let graph = Graph::new(5, false, &[(0, 1, 1), (1, 2, 1), (3, 4, 1)]);
    let m = Mapped::new(graph, Some(vec![0; 5]), &small());
    let rows = vec![Some(1.5), None, Some(-2.0), Some(f64::NAN), Some(3.5)];
    let m = m.with(|w| Rows::F64(rows).of_nodes(w, "x", ColumnType::Float64));
    let map = open(made(&m, &of_columns(&["x"]), None).0).unwrap();
    let floats = |name: &str| -> Vec<f64> {
        let bits = u64s(&map, &format!("layers.l1.{name}"));
        bits.into_iter().map(f64::from_bits).collect()
    };
    // The root and its one community.
    assert_eq!(map.info().regions, 2);
    assert_eq!(u64s(&map, "layers.l1.region.count"), [3; 2]);
    assert_eq!(floats("region.sum"), [3.0; 2]);
    assert_eq!(floats("region.min"), [-2.0; 2]);
    assert_eq!(floats("region.max"), [3.5; 2]);
    // From the mean 1: 0.5², 3² and 2.5².
    assert_eq!(floats("region.m2"), [15.5; 2]);
    assert_eq!(floats("bins"), [-2.0, 1.5, 3.5]);
    assert_eq!(u64s(&map, "layers.l1.hist"), [1; 6]);
    let order = read_array(&map, "order.map");
    let valid = order
        .chunks(4)
        .zip(0..)
        .filter(|(v, _)| [0, 2, 4].contains(&v[0]));
    let valid = valid.map(|(_, p)| 1_u8 << p).sum::<u8>();
    assert_eq!(read_array(&map, "layers.l1.valid"), [valid]);
}

/// The bins of a layer have about as many nodes each, whatever the values are.
#[test]
fn the_bins_of_a_layer_share_its_nodes() {
    let n = 20_000;
    let m = Mapped::new(
        Graph::new(n, false, &random(n, n, 5)),
        None,
        &MapOptions::default(),
    );
    let mut rng = SplitMix64::new(9);
    let rows = (0..n)
        .map(|_| Some(((rng.next_u64() >> 32) as f64 / 1e8).exp()))
        .collect();
    let m = m.with(|w| Rows::F64(rows).of_nodes(w, "x", ColumnType::Float64));
    let map = open(made(&m, &of_columns(&["x"]), None).0).unwrap();
    let of_root = &u64s(&map, "layers.l1.hist")[..64];
    assert_eq!(of_root.iter().sum::<u64>(), u64::from(n));
    let [least, most] = [of_root.iter().min(), of_root.iter().max()].map(|x| *x.unwrap());
    assert!(least > 200 && most < 450, "{of_root:?}");
}

/// A column of few texts has its legend, the kind of the most nodes first and of equals the first
/// in byte order, whatever the dictionary is; and one that no legend holds is left out and named.
#[test]
fn a_category_has_at_most_256_kinds() {
    let n = 600;
    let m = Mapped::new(Graph::new(n, false, &random(n, n, 5)), None, &small());
    let text = |of: &dyn Fn(u32) -> String| Rows::Text((0..n).map(|v| Some(of(v))).collect());
    let seconds = ColumnType::Timestamp(TimeUnit::Second);
    let m = m.with(|w| {
        // b, a and c in 300, 150 and 150 rows, of which the dictionary has b twice, and one more.
        let words = ["c", "b", "unused", "a", "b"].map(str::to_owned).to_vec();
        let codes = (0..n).map(|v| Some([1, 0, 4, 3][v as usize % 4])).collect();
        Rows::Codes(codes, words).of_nodes(w, "twice", TEXT);
        let flags = (0..n).map(|v| (v % 3 > 0).then_some(v % 3 == 1)).collect();
        Rows::Bool(flags).of_nodes(w, "flag", ColumnType::Bool);
        text(&|v| format!("{}", v % 256)).of_nodes(w, "most", TEXT);
        text(&|v| format!("{}", v % 257)).of_nodes(w, "more", TEXT);
        text(&|v| "ß".repeat(512 - (v as usize % 2))).of_nodes(w, "long", TEXT);
        text(&|v| "ß".repeat(512) + ["", "x"][v as usize % 2]).of_nodes(w, "longer", TEXT);
        // More codes than a legend has kinds, of two texts.
        let codes = (0..n).map(|v| Some(v % 300)).collect();
        let texts = (0..300).map(|code| ["one", "two"][usize::from(code % 3 == 2)].to_owned());
        Rows::Codes(codes, texts.collect()).of_nodes(w, "codes", TEXT);
        let codes = (0..n).map(|v| Some(v % 2)).collect();
        Rows::Codes(codes, vec!["x".repeat(1 << 20); 2]).of_nodes(w, "one long", TEXT);
        let ids = (0..n).map(|v| Some(i64::from(v))).collect();
        Rows::I64(ids).of_nodes(w, "time", seconds);
        Rows::F64((0..n).map(|v| Some(1.0 / f64::from(v))).collect()).of_nodes(
            w,
            "infinite",
            ColumnType::Float64,
        );
    });
    let names = [
        "more", "twice", "longer", "flag", "most", "time", "long", "infinite", "codes", "one long",
    ];
    let (file, left) = made(&m, &of_columns(&names), None);
    let left: Vec<_> = left.into_iter().map(|l| (l.what, l.why)).collect();
    let expected = [
        (0, "it has more than 256 kinds"),
        (2, "one of its kinds has more than 1,024 bytes"),
        (5, "a map has colours for numbers, texts and booleans only"),
        (7, "it has an infinite value"),
        (9, "one of its kinds has more than 1,024 bytes"),
    ];
    assert_eq!(left, expected.map(|(at, why)| (Asked::Layer(at), why)));
    let map = open(file).unwrap();
    map.verify(&bounded()).unwrap();
    let titles = |name: &str| layer(map.metadata(), name).title.clone();
    assert_eq!(
        ["l1", "l2", "l3", "l4", "l5"].map(titles),
        ["twice", "flag", "most", "long", "codes"]
    );
    let legend = |name: &str| match &layer(map.metadata(), name).values {
        LayerType::Category(kinds) => kinds.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(legend("l1"), ["b", "a", "c"]);
    assert_eq!(legend("l2"), ["false", "true"]);
    assert_eq!((legend("l3").len(), &legend("l3")[0][..]), (256, "0"));
    assert_eq!(legend("l5"), ["one", "two"]);
    assert_eq!(u64s(&map, "layers.l5.hist")[..2], [400, 200]);
    assert_eq!(u64s(&map, "layers.l1.hist")[..3], [300, 150, 150]);
}

/// A layer with a statistic past its type is left out, and the map is that without it.
#[test]
fn a_layer_whose_statistics_have_no_room_is_left_out() {
    let n = 60;
    let m = Mapped::new(Graph::new(n, false, &random(n, n, 5)), None, &small());
    let (far, near) = (crate::support::map::far, |x: f64| {
        (0..n).map(|_| Some(x)).collect()
    });
    let m = m.with(|w| {
        // Their sum is past a float; no sum is, and that of the squares is; and neither.
        Rows::F64(near(1e308)).of_nodes(w, "sum", ColumnType::Float64);
        let ends = (0..n).map(|v| Some(if v % 2 == 0 { 1e200 } else { -1e200 }));
        Rows::F64(ends.collect()).of_nodes(w, "spread", ColumnType::Float64);
        Rows::F64(near(1e200)).of_nodes(w, "fits", ColumnType::Float64);
        Rows::I256((0..n).map(|_| Some(far(1 << 40))).collect()).of_nodes(w, "decimal", WIDE);
        // Of 76 digits, two of which have 77.
        let most = [[0; 31].as_slice(), &[0x15]].concat().try_into().unwrap();
        Rows::I256(vec![Some(most); n as usize]).of_nodes(w, "digits", WIDE);
    });
    let names = ["sum", "fits", "digits", "spread", "decimal"];
    let (file, mut left) = made(&m, &of_columns(&names), None);
    left.sort_by_key(|l| format!("{:?}", l.what));
    let past = |at| LeftOut {
        what: Asked::Layer(at),
        why: "a sum of it is past its type",
    };
    assert_eq!(left, [past(0), past(2), past(3)]);
    let (without, left) = made(&m, &of_columns(&["fits", "decimal"]), None);
    assert!(left.is_empty() && file == without);
    open(file).unwrap().verify(&bounded()).unwrap();
}

/// A layer says where its values come from: a column by its digest, a result by its key where the
/// graph is in a file, and none where it was in memory only.
#[test]
fn a_layer_says_where_it_comes_from() {
    let n = 40;
    let m = Mapped::new(Graph::new(n, false, &random(n, n, 5)), None, &small());
    let m = m.with(|w| columns(w, n));
    let key = result(&m, Domain::Nodes);
    let rows = Rows::U32((0..n).map(Some).collect());
    let m = with_result(m, &key, rows, ColumnType::UInt32);
    let mut layers = of_columns(&["int32"]);
    layers.push(Layer {
        title: "a score",
        unit: None,
        from: LayerFrom::Result {
            key: &key,
            column: "of",
        },
    });
    let digest = {
        let held = MemorySource::new(&m.bytes[..]);
        let file = Container::open(&held).unwrap();
        let names = SectionNames::new("nodes", "int32");
        *file
            .column_digest(&names.column)
            .unwrap()
            .unwrap()
            .as_bytes()
    };
    let hex = |key: [u8; 16]| key.map(|b| format!("{b:02x}")).concat();
    for stored in [true, false] {
        let file = made_by(&m, |request, memory| {
            let request = &Request {
                layers: &layers,
                stored,
                ..*request
            };
            let plan = Plan::new(request, memory, 1).unwrap();
            let mut sink = Mem::new(Vec::new());
            build(request, memory, &plan, &mut sink, None::<&mut Mem>).unwrap();
            sink.into_inner()
        });
        let map = open(file).unwrap();
        let column = Origin::Column {
            name: "int32".into(),
            digest: Some(digest),
        };
        assert_eq!(layer(map.metadata(), "l1").origin, column);
        let of = |origin: &Origin| match origin {
            Origin::Result {
                operation,
                column,
                key,
            } => (operation.clone(), column.clone(), key.map(hex)),
            other => panic!("{other:?}"),
        };
        let own = key.section_name().unwrap();
        let own = stored.then(|| own.rsplit('/').next().unwrap().to_owned());
        let score = of(&layer(map.metadata(), "l2").origin);
        assert_eq!(score, ("score".into(), Some("of".into()), own));
        assert_eq!(of(&map.metadata().source.hierarchy).2.is_some(), stored);
    }
}

/// A file may have a code that names no text: the build says so. Here the bytes after the ends of
/// the texts, a page with the first 0, are those of a length: a build that takes them for one
/// more end finds a text.
#[test]
fn a_code_without_a_text_is_an_error() {
    let n = 40;
    let m = Mapped::new(Graph::new(n, false, &random(n, n, 5)), None, &small()).with(|w| {
        let codes = vec![Some(0); n as usize];
        let mut texts = vec!["a".to_owned(); 1_023];
        texts[0] = String::from_utf8(1_026_u32.to_le_bytes().to_vec()).unwrap();
        Rows::Codes(codes, texts).of_nodes(w, "codes", TEXT);
    });
    let m = rewritten(m, &SectionNames::new("nodes", "codes"), |bytes, batch| {
        bytes[batch.values.start as usize..][..4].copy_from_slice(&1_023_u32.to_le_bytes());
    });
    let error = refused_by_the_plan(&m, &of_columns(&["codes"]));
    assert_eq!(
        error,
        "the column codes is damaged: its dictionary has not a text for \
         each code"
    );
}

/// The file of `m` whose column `names` is as `change` leaves its bytes, given its first batch.
fn rewritten(
    mut m: Mapped,
    names: &SectionNames,
    change: impl FnOnce(&mut [u8], &BatchLayout),
) -> Mapped {
    let [mut bytes, layout] = m.asked(&[1], |request| {
        [&names.column, &names.layout].map(|name| {
            let section = request.file.section(name).unwrap();
            section.in_memory().unwrap().unwrap().to_vec()
        })
    });
    change(
        &mut bytes,
        &ColumnLayout::parse(&layout).unwrap().batches()[0],
    );
    let mut w = Writer::update(MemorySource::new(m.bytes)).unwrap();
    let entry = w.remove(&names.column).unwrap();
    // A column of a result is none without its record.
    let record = entry.provenance.as_deref();
    let record = record.filter(|_| names.column.starts_with("results/"));
    w.add_section(&names.column, entry.kind, &bytes, record)
        .unwrap();
    w.commit().unwrap();
    m.bytes = w.into_sink().into_inner();
    m
}

fn refused_by_the_plan(m: &Mapped, layers: &[Layer<'_>]) -> String {
    made_by(m, |request, memory| {
        let request = &Request { layers, ..*request };
        Plan::new(request, memory, 1).unwrap_err().to_string()
    })
}

/// What a plan or a build says of a graph of `n` nodes whose stored result `rows` is as `change`
/// leaves its bytes, given its first batch: the map, or why there is none.
fn of_result(
    n: u32,
    (rows, ty): (Rows, ColumnType),
    change: impl FnOnce(&mut [u8], &BatchLayout),
) -> Result<Vec<u8>, String> {
    let m = Mapped::new(Graph::new(n, false, &random(n, n, 5)), None, &small());
    let key = result(&m, Domain::Nodes);
    let m = with_result(m, &key, rows, ty);
    let names = m.asked(&[1], |request| {
        let found = request.file.find_columns(&key).unwrap().unwrap();
        SectionNames::new(found.name(), "of")
    });
    let from = LayerFrom::Result {
        key: &key,
        column: "of",
    };
    let layers = [Layer {
        title: "it",
        unit: None,
        from,
    }];
    let made = made_by(&rewritten(m, &names, change), |request, memory| {
        let request = &Request {
            layers: &layers,
            ..*request
        };
        let plan = Plan::new(request, memory, 1)?;
        let mut sink = Mem::default();
        let left = build(request, memory, &plan, &mut sink, None::<&mut Mem>)?;
        assert_eq!(left, []);
        Ok::<_, everygraph_map::builder::BuildError>(sink.into_inner())
    });
    made.map_err(|e| e.to_string())
}

/// A column that says of another number of rows that they have no value than its bits do: which is
/// right, nothing says.
#[test]
fn a_column_whose_nulls_are_not_its_bits_is_an_error() {
    let n = 45;
    // In a whole byte of the bits, and past them.
    for row in [3, 41] {
        let some = |v: u32| v != row;
        let floats = (0..n).map(|v| some(v).then_some(1.5)).collect();
        let whole = (0..n).map(|v| some(v).then_some(7)).collect();
        let texts = (0..n).map(|v| some(v).then(|| "a".to_owned())).collect();
        for column in [
            (Rows::F64(floats), ColumnType::Float64),
            (Rows::I64(whole), ColumnType::Int64),
            (Rows::Text(texts), TEXT),
        ] {
            let error = of_result(n, column, |bytes, batch| {
                assert_eq!(batch.null_count, 1);
                bytes[(batch.validity.start + u64::from(row / 8)) as usize] |= 1 << (row % 8);
            });
            let error = error.unwrap_err();
            let says = "the column of is damaged: it says that 1 of its rows have no value";
            assert!(error.contains(says), "{error}");
        }
    }
}

/// What a damaged column holds in a row without a value is nothing; a value that no map has is an
/// error that names the column.
#[test]
fn a_damaged_value_is_an_error_where_there_is_a_value() {
    let n = 40;
    let first = |bytes: [u8; 16], len: usize| {
        move |all: &mut [u8], batch: &BatchLayout| {
            all[batch.values.start as usize..][..len].copy_from_slice(&bytes[..len]);
        }
    };
    let float = |x: f64| first(u128::from(x.to_bits()).to_le_bytes(), 8);
    let floats = |of| {
        let rows = (0..n).map(|v| if v == 0 { of } else { Some(2.0) });
        (Rows::F64(rows.collect()), ColumnType::Float64)
    };
    let null = of_result(n, floats(None), float(f64::INFINITY)).unwrap();
    assert!(null == of_result(n, floats(None), |_, _| ()).unwrap());
    let whole = (Rows::I128(vec![Some(1); n as usize]), DECIMAL);
    for (made, what) in [
        (of_result(n, floats(Some(1.0)), float(-0.0)), "or −0.0"),
        (
            of_result(n, whole, first(i128::MAX.to_le_bytes(), 16)),
            "a decimal of more digits than its type holds",
        ),
    ] {
        let error = made.unwrap_err();
        let named = error.contains("the column of is damaged");
        assert!(named && error.contains(what), "{error}");
    }
}

/// A column that was written again has no digest until a record gives one, and a map names a column
/// by its digest: the plan says so.
#[test]
fn a_column_without_a_digest_is_refused_by_the_plan() {
    let m = Mapped::new(Graph::new(40, false, &random(40, 40, 5)), None, &small());
    let m = m.with(|w| columns(w, 40));
    let m = rewritten(m, &SectionNames::new("nodes", "int32"), |_, _| ());
    let error = refused_by_the_plan(&m, &of_columns(&["int32"]));
    let says = "the column int32 has no digest since it was written again";
    assert!(error.contains(says), "{error}");
}

/// What is not there, or has no row for each node, is no layer and no name.
#[test]
fn what_is_not_there_is_an_error() {
    let n = 40;
    let m = Mapped::new(Graph::new(n, false, &random(n, n, 5)), None, &small());
    let m = m.with(|w| {
        columns(w, n);
        Rows::I64(vec![Some(1); 7]).of_nodes(w, "seven", ColumnType::Int64);
    });
    let (whole, other) = (result(&m, Domain::One), result(&m, Domain::Nodes));
    let one = Rows::U32(vec![Some(1)]);
    let m = with_result(m, &whole, one, ColumnType::UInt32).summed_up("text", 2);
    let refused = |layers: &[Layer<'_>], label: Option<&Kept<'_>>| {
        let error = made_by(&m, |request, memory| {
            let request = &Request {
                layers,
                label,
                ..*request
            };
            let made = Plan::new(request, memory, 1).and_then(|plan| {
                build(
                    request,
                    memory,
                    &plan,
                    &mut Mem::default(),
                    None::<&mut Mem>,
                )
            });
            made.unwrap_err()
        });
        error.to_string()
    };
    let of = |key, column| {
        [Layer {
            title: "it",
            unit: None,
            from: LayerFrom::Result { key, column },
        }]
    };
    for (layers, says) in [
        (
            of_columns(&["none"]),
            "the nodes of the graph have no column none",
        ),
        (of_columns(&["seven"]), "the column seven has 7 rows"),
        (of(&other, "of").to_vec(), "the result of it is not stored"),
        (
            of(&whole, "of").to_vec(),
            "the result of it has not a row for each node",
        ),
    ] {
        let error = refused(&layers, None);
        assert!(error.contains(says), "{error}");
    }
    let score = Kept {
        by: By::Score,
        ..by("int32", 2)
    };
    for (label, says) in [
        (by("text", 3), "are not stored for this map tree"),
        (by("text", 0), "are not stored for this map tree"),
        (by("bool", 2), "are not stored for this map tree"),
        (score, "from categories"),
    ] {
        let error = refused(&[], Some(&label));
        assert!(error.contains(says), "{error}");
    }
    // A stored summary whose values are those of no node: an error where a region has one.
    let label = by("text", 2);
    for count in [0, 1] {
        let of = |n| Mapped::new(Graph::new(n, false, &random(n, n, 5)), None, &small());
        let m = of(n).with(|w| columns(w, n)).summed_up_as("text", 2, |of| {
            for (part, value) in [(0, 40), (1, 40), (2, 0)] {
                of.parts[part].1.fill(value);
            }
            // The last value that is kept.
            let counts = &mut of.parts[2].1;
            let last = counts.len() - 1;
            counts[last] = count;
        });
        let made = made_by(&m, |request, memory| {
            let request = &Request {
                label: Some(&label),
                ..*request
            };
            let plan = Plan::new(request, memory, 1).unwrap();
            let none = None::<&mut Mem>;
            build(request, memory, &plan, &mut Mem::default(), none)
        });
        let error = made.err().map(|e| e.to_string());
        let says = "the most common value of a region is that of no node";
        assert_eq!(error.as_deref(), (count > 0).then_some(says));
    }
}

/// A region has the most common value of its nodes as its name, in the file whole and on its label
/// short. One of which more nodes have no value than the most common one, an aggregate, the root and
/// one of the empty text keep the names that they have without a column.
#[test]
fn the_names_of_the_regions_come_from_a_column() {
    let mut seen = [0; 5];
    for (graph, m) in graphs(false).into_iter().chain([pairs()]) {
        let n = m.graph.n;
        let long = "a name of very many words, ".repeat(60);
        let words = [
            Some("Bank of the North and of the South"),
            Some("Exchange"),
            None,
            Some(""),
            Some(&long),
        ];
        let of = |v: u32| words[(v / 7 % 5) as usize].map(str::to_owned);
        let m = m.with(|w| Rows::Text((0..n).map(of).collect()).of_nodes(w, "owner", TEXT));
        let m = m.summed_up("owner", 3);
        let (file, left) = made(&m, &[], Some(&by("owner", 3)));
        assert_eq!(left, []);
        let map = open(file).unwrap();
        map.verify(&bounded()).unwrap();
        let without = open(made(&m, &[], None).0).unwrap();
        if n == 0 {
            assert!(map.section("regions.name.bytes").is_none());
            continue;
        }
        let u32s = |name: &str| -> Vec<u32> {
            let bytes = read_array(&map, name);
            bytes
                .as_chunks()
                .0
                .iter()
                .map(|&b| u32::from_le_bytes(b))
                .collect()
        };
        let (order, first) = (u32s("order.map"), u64s(&map, "regions.first"));
        let (nodes, kinds) = (
            u64s(&map, "regions.nodes"),
            read_array(&map, "regions.kind"),
        );
        let named = map.section("regions.name.bytes").is_some();
        let (ends, bytes) = if named {
            (
                u64s(&map, "regions.name.offsets"),
                read_array(&map, "regions.name.bytes"),
            )
        } else {
            (vec![0; nodes.len() + 1], Vec::new())
        };
        let mut names = Vec::new();
        for r in 0..nodes.len() {
            let held = first[r] as usize..(first[r] + nodes[r]) as usize;
            let mut counts = std::collections::BTreeMap::new();
            for &v in &order[held] {
                *counts.entry(of(v)).or_insert(0) += 1;
            }
            let missing = counts.remove(&None).unwrap_or(0);
            // Of equals the first in byte order.
            let best = counts.iter().rev().max_by_key(|(_, count)| **count);
            let kind = RegionKind::from(kinds[r]);
            let own = match (kind, best) {
                (RegionKind::Root | RegionKind::Aggregate, _) => {
                    seen[0] += 1;
                    String::new()
                }
                (_, Some((Some(text), count))) if *count >= missing => {
                    seen[1] += 1;
                    if text.len() > 1024 {
                        seen[2] += 1;
                        let end = (0..=1021)
                            .rev()
                            .find(|&i| text.is_char_boundary(i))
                            .unwrap();
                        format!("{}…", &text[..end])
                    } else {
                        seen[3] += usize::from(text.is_empty());
                        text.clone()
                    }
                }
                _ => {
                    seen[4] += 1;
                    String::new()
                }
            };
            let stored = &bytes[ends[r] as usize..ends[r + 1] as usize];
            assert_eq!(String::from_utf8_lossy(stored), own, "{graph}: region {r}");
            names.push(own);
        }
        assert_eq!(named, names.iter().any(|name| !name.is_empty()), "{graph}");
        // The labels, and the names of the nodes as without the column.
        let of_regions = |map: &MapReader<Mem>| {
            let mut all = std::collections::BTreeMap::new();
            for t in tiles(map) {
                for g in t.regions.iter().filter(|g| g.z_on.is_some()) {
                    all.insert(g.id, t.strings[g.name as usize].clone());
                }
            }
            all
        };
        let automatic = of_regions(&without);
        for (r, label) in of_regions(&map) {
            if names[r as usize].is_empty() {
                assert!(
                    automatic.get(&r).is_none_or(|name| *name == label),
                    "{graph}: {r}"
                );
            } else {
                assert_eq!(label, short(&names[r as usize]), "{graph}: {r}");
            }
        }
    }
    assert!(seen.iter().all(|&n| n > 0), "{seen:?}");
}

/// The metadata of a map with five layers of 256 kinds of 1,024 bytes would be longer than 1 MiB:
/// the map has those that fit, in the order in which they were asked for, and names the others. A
/// kind may take six bytes of the text for one of its own.
#[test]
fn the_metadata_holds_as_many_layers_as_have_room() {
    let n = 256;
    let m = Mapped::new(Graph::new(n, false, &random(n, n, 5)), None, &small());
    let text = |fill: &str| {
        let of = |v: u32| format!("{v:04}{}", fill.repeat(1020));
        Rows::Text((0..n).map(|v| Some(of(v))).collect())
    };
    let m = m.with(|w| {
        text("a").of_nodes(w, "large", TEXT);
        text("\u{1}").of_nodes(w, "larger", TEXT);
        Rows::I64((0..n).map(|v| Some(v.into())).collect()).of_nodes(w, "small", ColumnType::Int64);
    });
    let names = [
        "larger", "large", "large", "large", "large", "large", "small",
    ];
    let (file, left) = made(&m, &of_columns(&names), None);
    let no_room = |at| LeftOut {
        what: Asked::Layer(at),
        why: "a map has room for 1 MiB about its layers, and for 1,820 of them",
    };
    assert_eq!(left, [0, 4, 5].map(no_room));
    let map = open(file).unwrap();
    map.verify(&bounded()).unwrap();
    let mut metadata = map.metadata().clone();
    let len = |metadata: &Metadata| metadata.to_text().len();
    let of_each = 256 * 1027;
    assert!((3 * of_each..1 << 20).contains(&len(&metadata)));
    let titles: Vec<_> = metadata
        .layers
        .keys()
        .map(|l| layer(&metadata, l).title.clone())
        .collect();
    assert_eq!(titles, ["large", "large", "large", "small"]);
    let one = metadata.layers["l1"].clone();
    metadata.layers.insert("l5".into(), one);
    assert!(len(&metadata) > 1 << 20);
    // Up to the last byte that is sure to be free: with one more of the name, the layer goes.
    let fits = |bytes: usize| {
        made_by(&m, |request, memory| {
            let request = &Request {
                layers: &of_columns(&["small"]),
                description: &"d".repeat(bytes),
                ..*request
            };
            let plan = Plan::new(request, memory, 1)?;
            let mut sink = Mem::default();
            let left = build(request, memory, &plan, &mut sink, None::<&mut Mem>)?;
            Ok::<_, everygraph_map::builder::BuildError>((left.is_empty(), sink.into_inner()))
        })
    };
    let (mut low, mut high) = (0, 1 << 20);
    while high - low > 1 {
        let middle = usize::midpoint(low, high);
        match fits(middle) {
            Ok((true, _)) => low = middle,
            _ => high = middle,
        }
    }
    let room = (1 << 20) - len(open(fits(low).unwrap().1).unwrap().metadata());
    // What the plan has for the numbers that it does not know yet.
    assert!(room < 1_000, "{room} bytes are left");
    assert!(!fits(high).unwrap().0);
    let error = fits(1 << 20).unwrap_err().to_string();
    assert!(error.contains("longer than 1 MiB"), "{error}");
}

/// The table of the arrays of the layers has 16,384 places, and each layer takes nine at most: the
/// map has as many as surely have one.
#[test]
fn a_map_has_as_many_layers_as_its_table_has_room_for() {
    let m = Mapped::new(Graph::new(2, false, &[(0, 1, 1)]), None, &small());
    let one = |v: u32| (v > 0).then_some(1);
    let one = |w: &mut Writer<Mem>| {
        Rows::U8((0..2).map(one).collect()).of_nodes(w, "one", ColumnType::UInt8);
    };
    let (file, left) = made(&m.with(one), &of_columns(&["one"; 1_821]), None);
    let what = left.iter().map(|l| (&l.what, l.why));
    let why = "a map has room for 1 MiB about its layers, and for 1,820 of them";
    assert_eq!(what.collect::<Vec<_>>(), [(&Asked::Layer(1_820), why)]);
    let map = open(file).unwrap();
    map.verify(&bounded()).unwrap();
    let arrays = map
        .sections()
        .iter()
        .filter(|s| s.name.starts_with("layers."));
    assert_eq!(
        (map.metadata().layers.len(), arrays.count()),
        (1_820, 9 * 1_820)
    );
}

/// One map, whatever the threads and the budget, within the bytes that its plan says.
#[test]
fn a_map_with_layers_and_names_has_one_hash() {
    let n = tier().pick(3_000, 20_000, 100_000);
    let rows = random(n, 30 * n, 11);
    let partition: Vec<_> = (0..n).map(|v| v % 40).collect();
    let m = Mapped::new(Graph::new(n, false, &rows), Some(partition), &small());
    let m = m.with(|w| columns(w, n)).summed_up("text", 2);
    let (layers, label) = (of_columns(&NAMES), by("text", 2));
    let first = made(&m, &layers, Some(&label)).0;
    let digest_of_first = digest(first.clone());
    for threads in [1, 4, 16] {
        made_by(&m, |request, _| {
            let request = &Request {
                layers: &layers,
                label: Some(&label),
                ..*request
            };
            for budget in [least(request, threads), u64::MAX] {
                let ledger = Arc::new(Budget::new(budget));
                let memory = Memory::from(ledger.clone());
                let plan = Plan::new(request, &memory, threads).unwrap();
                let [mut sink, mut scratch] = [Mem::default(), Mem::default()];
                let made = par::with_threads(NonZeroUsize::new(threads).unwrap(), || {
                    build(request, &memory, &plan, &mut sink, Some(&mut scratch))
                });
                assert_eq!(made.unwrap().unwrap(), []);
                let what = format!("{threads} threads, {budget} bytes: {plan:?}");
                // Each thread takes more of the stages without links, whose room then holds them.
                let spills = budget < u64::MAX && threads == 1;
                assert!(!spills || !ByteSource::is_empty(&scratch), "{what}");
                assert!(
                    ledger.peak() <= plan.peak() && plan.peak() <= budget,
                    "{what}"
                );
                assert!(sink.into_inner() == first, "{what}");
            }
        });
    }
    assert_eq!(digest_of_first, digest(first));
}
