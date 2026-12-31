// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Tables of more columns than the layout looks at one by one: a role is found by a name or by a
//! place in any of them.

use everygraph_ingest::text::TextOptions;

use crate::text::read;

/// The columns of the table, and the places from 0 of those with a role: the type before the
/// source, the source, the type before the target, the target, the weight.
const COLUMNS: usize = 400;
const PLACES: [usize; 5] = [149, 150, 210, 211, 399];

/// A table of numbers between `mark`, with these `names` over the columns of [`PLACES`] and
/// `c1`, `c2` over the others.
fn table(names: [&str; 5], mark: &str) -> String {
    let row = |cell: &dyn Fn(usize) -> String| -> String {
        let cells: Vec<String> = (0..COLUMNS).map(cell).collect();
        cells.join(mark) + "\n"
    };
    let mut text = row(&|at| match PLACES.iter().position(|&place| place == at) {
        Some(role) => names[role].to_owned(),
        None => format!("c{}", at + 1),
    });
    for n in 0..120 {
        text += &row(&|at| match PLACES.iter().position(|&place| place == at) {
            Some(0) => "user".to_owned(),
            Some(1) => format!("anna{n}"),
            Some(2) => "film".to_owned(),
            Some(3) => format!("alien{}", n % 7),
            Some(4) => format!("0.{n}"),
            _ => format!("{}", 5 + (n * at) % 11),
        });
    }
    text
}

/// The roles by name, by a pair of names that says a direction, by place, and with the types of the
/// nodes: the layout is that of a narrow table, whatever separates the columns. A name that says
/// nothing leaves the first two columns, as in any table.
#[test]
fn a_role_is_found_in_any_column() {
    let ends = |source: &str, target: &str| TextOptions {
        source: Some(source.to_owned()),
        target: Some(target.to_owned()),
        ..TextOptions::default()
    };
    let known = ["from_type", "from", "to_type", "to", "weight"];
    let plain = ["k", "who", "l", "whom", "much"];
    for mark in [",", " ", "\t"] {
        for (names, options, expected) in [
            (
                known,
                TextOptions::default(),
                ([150, 211], Some([149, 210]), None),
            ),
            (
                known,
                TextOptions {
                    weight: Some("weight".to_owned()),
                    ..TextOptions::default()
                },
                ([150, 211], Some([149, 210]), Some(399)),
            ),
            (plain, ends("who", "whom"), ([150, 211], None, None)),
            (
                plain,
                TextOptions {
                    weight: Some("400".to_owned()),
                    types: Some(["k".to_owned(), "211".to_owned()]),
                    ..ends("151", "212")
                },
                ([150, 211], Some([149, 210]), Some(399)),
            ),
            (plain, TextOptions::default(), ([0, 1], None, None)),
        ] {
            let text = table(names, mark);
            let (layout, _, summary) = read(text.as_bytes(), &options);
            let found = ([layout.source, layout.target], layout.types, layout.weight);
            assert_eq!(found, expected, "{mark:?} {names:?}");
            assert_eq!(layout.columns, COLUMNS);
            assert!(layout.header.is_some(), "{mark:?} {names:?}");
            assert_eq!((summary.rows, summary.invalid_rows), (120, 0));
        }
    }
}
