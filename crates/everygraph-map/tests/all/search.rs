// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The search of the nodes by their identifiers (§ 5.7).

use std::collections::BTreeSet;
use std::num::NonZeroUsize;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use everygraph_community::map::MapOptions;
use everygraph_core::{Budget, ByteSource, Memory, MemorySource, ReadError, par};
use everygraph_map::builder::{Asked, BuildError, LeftOut, Plan, Request, build};
use everygraph_map::egmap::{EgmapError, MapReader, NodeName, NodeType, Search};
use everygraph_oracle::rng::SplitMix64;

use crate::mapped::{Graph, Mapped, least, random};
use crate::support::fixtures::{self, fixtures, numbers, titles};
use crate::support::search::{beginning, in_order};
use crate::support::{Mem, open};
use crate::{bounded, builder};

/// A file that counts what is read of it.
struct Counted {
    inner: Mem,
    requests: AtomicU64,
    bytes: AtomicU64,
}

impl Counted {
    fn new(file: Vec<u8>) -> Self {
        Self {
            inner: Mem::new(file),
            requests: AtomicU64::new(0),
            bytes: AtomicU64::new(0),
        }
    }

    /// The requests since the last call, and their bytes.
    fn taken(&self) -> (u64, u64) {
        (self.requests.swap(0, Relaxed), self.bytes.swap(0, Relaxed))
    }
}

impl ByteSource for &Counted {
    fn len(&self) -> u64 {
        self.inner.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
        self.requests.fetch_add(1, Relaxed);
        self.bytes.fetch_add(buf.len() as u64, Relaxed);
        self.inner.read_at(offset, buf)
    }
}

/// The map of `m` with what `edit` changes of its request.
fn made(
    m: &Mapped,
    names: &[String],
    edit: impl for<'a> Fn(Request<'a, &'a MemorySource<&'a [u8]>>) -> Vec<u8>,
) -> Vec<u8> {
    m.asked(&[1], |request| {
        edit(Request {
            names: &|v, out| {
                out.push_str(&names[v as usize]);
                Ok(())
            },
            ..*request
        })
    })
}

/// The map of `request` on `threads` threads within `budget`, whose plan and scratch space are
/// checked.
fn built<S: ByteSource + Sync>(request: &Request<'_, S>, threads: usize, budget: u64) -> Vec<u8> {
    let ledger = Arc::new(builder::Stages::default());
    let memory = Memory::from(Arc::new(Budget::new(budget)));
    let plan = Plan::new(request, &memory, threads).unwrap();
    let (mut sink, mut scratch) = (Mem::default(), Mem::default());
    let workers = NonZeroUsize::new(threads).unwrap();
    let left = par::with_threads(workers, || {
        let memory = Memory::new(ledger.clone());
        build(request, &memory, &plan, &mut sink, Some(&mut scratch))
    });
    assert_eq!(left.unwrap().unwrap(), []);
    let held = ledger.peaks()[0].iter().sum::<u64>();
    assert!(held <= plan.stages[0].bytes(), "{held} of {plan:?}");
    assert!(scratch.len() <= plan.scratch, "{plan:?}");
    let file = sink.into_inner();
    let reader = open(file.clone()).unwrap();
    let sections = reader.sections().iter();
    let of_search = sections.filter(|s| s.name.starts_with("search."));
    let bytes = of_search.map(|s| s.len).sum::<u64>();
    assert!(bytes <= plan.search, "{bytes} of {}", plan.search);
    file
}

type Found = Vec<(String, u32)>;

fn plain(names: Vec<NodeName>) -> Found {
    names.into_iter().map(|n| (n.text, n.node)).collect()
}

/// Checks each look-up of `texts` against the names in their order.
fn agrees<S: ByteSource>(search: &mut Search<'_, S>, names: &Found, texts: &[&str]) {
    for text in texts {
        let of = beginning(text);
        let equal: Found = names.iter().filter(|n| n.0 == of).cloned().collect();
        let [exact, typed] = search.exact(text).unwrap();
        assert_eq!(plain(search.names(exact).unwrap()), equal, "{text:?}");
        assert_eq!(typed, 0..0, "{text:?}");
        let begin: Found = names
            .iter()
            .filter(|n| n.0.starts_with(of))
            .cloned()
            .collect();
        let range = search.beginning(text).unwrap();
        assert_eq!(range.end - range.start, begin.len() as u64, "{text:?}");
        assert_eq!(plain(search.names(range).unwrap()), begin, "{text:?}");
    }
}

/// Every beginning of a text, and what is beside it in the order.
fn around(name: &str) -> Vec<String> {
    let mut out: Vec<String> = name.char_indices().map(|(i, _)| name[..i].into()).collect();
    out.extend(["", "\u{0}", "a", "\u{10_FFFF}"].map(|end| format!("{name}{end}")));
    out
}

/// Every name is found, by all of it and by each of its beginnings, in the files of the tests of
/// one level and of three, and what is not there is not found.
#[test]
fn every_node_is_found_by_its_name_and_by_its_first_letters() {
    let one = fixtures::typed(64).searched(&numbers(), 8, |_, _, _| ());
    let mut files = fixtures();
    files.push(("of one page", one.build()));
    for (fixture, names, levels) in [
        ("searched", titles(), 3),
        ("typed", numbers(), 3),
        ("of one page", numbers(), 1),
    ] {
        let (_, file) = files.iter().find(|f| f.0 == fixture).unwrap().clone();
        let reader = open(file).unwrap();
        let mut search = reader.search().unwrap();
        assert_eq!(search.levels(), levels, "{fixture}");
        let all = plain(search.names(0..u64::MAX).unwrap());
        assert_eq!(all, in_order(&names), "{fixture}");
        let texts: BTreeSet<String> = names.iter().flat_map(|name| around(name)).collect();
        let texts: Vec<&str> = texts.iter().map(|text| &text[..]).collect();
        agrees(&mut search, &in_order(&names), &texts);
    }
}

/// Two identifiers of 2,000 bytes that differ in the last one are found together, and the reader
/// says of each that it is no more than a beginning; one of 1,024 bytes is whole.
#[test]
fn a_cut_identifier_is_never_said_to_be_the_one() {
    let long = |end: &str| format!("{}{end}", "x".repeat(1999));
    let names = [long("a"), long("b"), "x".repeat(1024)].to_vec();
    let m = Mapped::new(Graph::new(3, false, &[]), None, &builder::small());
    let file = made(&m, &names, |request| built(&request, 1, u64::MAX));
    let reader = open(file).unwrap();
    reader.verify(&bounded()).unwrap();
    let mut search = reader.search().unwrap();
    for (text, nodes, whole) in [
        (&names[0], &[0, 1][..], false),
        (&long("c"), &[0, 1], false),
        (&names[2], &[2], true),
        (&"x".repeat(1023), &[], true),
    ] {
        let [found, _] = search.exact(text).unwrap();
        let found = search.names(found).unwrap();
        let of: Vec<u32> = found.iter().map(|n| n.node).collect();
        assert_eq!(of, nodes);
        assert!(found.iter().all(|n| n.is_whole() == whole), "{found:?}");
    }
}

/// A text and what follows a type in it can be one as far as the search has them: each name is
/// found once.
#[test]
fn a_text_that_is_the_same_after_its_type_finds_each_name_once() {
    let (_, file) = fixtures().into_iter().find(|f| f.0 == "alike").unwrap();
    let reader = open(file).unwrap();
    let mut search = reader.search().unwrap();
    let text = "a:".repeat(800);
    assert_eq!(search.exact(&text).unwrap(), [1..3, 0..0]);
    // The first name is `a`, and those of the text are of the nodes 0 and 2, which is an `A`.
    assert_eq!(search.exact(&format!("A:{text}")).unwrap(), [0..0, 2..3]);
    assert_eq!(search.exact("a:a").unwrap(), [1..1, 0..1]);
}

/// The borders of the pages where a bound is hardest: each text is all of the next one but its last
/// letter, and thousands of nodes have one beginning, over several pages.
#[test]
fn a_page_ends_right_between_texts_that_are_equal_or_begin_alike() {
    let runs = "abcdefgh".chars();
    let runs = runs.flat_map(|c| (1..=1000).map(move |n| c.to_string().repeat(n)));
    let long = "x".repeat(1100);
    let names: Vec<_> = runs
        .chain((0..9000).map(|n| format!("{long}{n}")))
        .collect();
    let m = Mapped::new(Graph::new(17_000, false, &[]), None, &builder::small());
    let file = made(&m, &names, |request| built(&request, 2, u64::MAX));
    let reader = open(file).unwrap();
    assert!(reader.section("search.0").unwrap().chunks() > 5);
    reader.verify(&bounded()).unwrap();
    let mut search = reader.search().unwrap();
    let all = in_order(&names);
    assert_eq!(plain(search.names(0..u64::MAX).unwrap()), all);
    assert_eq!(search.exact(&long).unwrap(), [8000..17_000, 0..0]);
    for (place, (name, _)) in (0..8000).zip(&all) {
        assert_eq!(search.exact(name).unwrap(), [place..place + 1, 0..0]);
    }
}

/// On a graph with a user 1 and a film 1, `film:1` finds the one, `1` both with their types, and a
/// search by first letters counts both.
#[test]
fn a_type_before_an_identifier_finds_the_nodes_of_that_type() {
    let types = [("user", 4), ("place", 0), ("film", 4)];
    let types = types.map(|(name, nodes)| NodeType {
        name: name.into(),
        nodes,
    });
    let m = Mapped::new(
        Graph::new(8, false, &random(8, 9, 1)),
        None,
        &builder::small(),
    );
    let file = made(&m, &numbers(), |request| {
        let request = Request {
            types: &types,
            ..request
        };
        built(&request, 1, u64::MAX)
    });
    let reader = open(file).unwrap();
    reader.verify(&bounded()).unwrap();
    let metadata = reader.metadata();
    assert_eq!(metadata.node_types, types);
    let mut search = reader.search().unwrap();
    let mut nodes = |text: &str| {
        search.exact(text).unwrap().map(|range| {
            let names = search.names(range).unwrap().into_iter();
            let typed = names.map(|n| (metadata.type_of(n.node).unwrap().name.clone(), n.node));
            typed.collect::<Vec<_>>()
        })
    };
    let (user, film) = ("user".to_owned(), "film".to_owned());
    assert_eq!(
        nodes("1"),
        [vec![(user.clone(), 0), (film.clone(), 4)], vec![]]
    );
    assert_eq!(nodes("film:1"), [vec![], vec![(film.clone(), 4)]]);
    assert_eq!(nodes("user:1"), [vec![], vec![(user.clone(), 0)]]);
    assert_eq!(nodes("user:10"), [vec![], vec![(user, 3)]]);
    assert_eq!(nodes("film:4"), [vec![], vec![(film, 7)]]);
    for none in [
        "place:1", "film:10", "user:4", "film:", ":1", "film", "book:1", "film:1:",
    ] {
        assert_eq!(nodes(none), [vec![], vec![]], "{none}");
    }
    assert_eq!(search.beginning("1").unwrap(), 0..3);
    assert_eq!(metadata.nodes_of("place"), Some(4..4));
    assert_eq!(metadata.type_of(8), None);
}

/// An identifier can look like a type and another identifier: both are found.
#[test]
fn an_identifier_with_a_colon_is_found_beside_a_typed_one() {
    let names = ["1", "film:1", "1"].map(str::to_owned);
    let types = [("user", 2), ("film", 1)].map(|(name, nodes)| NodeType {
        name: name.into(),
        nodes,
    });
    let m = Mapped::new(Graph::new(3, false, &[]), None, &builder::small());
    let file = made(&m, &names, |request| {
        let request = Request {
            types: &types,
            ..request
        };
        built(&request, 1, u64::MAX)
    });
    let reader = open(file).unwrap();
    let mut search = reader.search().unwrap();
    let found = search.exact("film:1").unwrap();
    let found = found.map(|range| search.names(range).unwrap()[0].node);
    assert_eq!(found, [1, 2]);
}

/// 150,000 names, so that several runs of each thread are merged: numbers, texts of 120 bytes that
/// share nothing, and paths that share most.
#[test]
fn the_search_of_many_nodes_is_the_same_within_any_budget() {
    let n = 150_000;
    // Few regions, so that the names are the most of the least budget.
    let groups = (0..n).map(|v| v / 1000).collect();
    let options = MapOptions {
        leaf: 1000,
        ..MapOptions::default()
    };
    let m = Mapped::new(Graph::new(n, false, &[]), Some(groups), &options);
    let mut rng = SplitMix64::new(7);
    let mut hex = || {
        let words = [(); 8].map(|()| format!("{:015x}", rng.next_u64() >> 4));
        words.concat()
    };
    let forms: [Vec<String>; 3] = [
        (0..n)
            .map(|v| (u64::from(v) * 7919 % 1_000_003).to_string())
            .collect(),
        (0..n).map(|_| hex()).collect(),
        (0..n)
            .map(|v| {
                format!(
                    "https://example.org/{}/page/{}",
                    "a".repeat((v % 300) as usize),
                    v / 3
                )
            })
            .collect(),
    ];
    // The numbers fit in less than the least of the other stages.
    let mut levels = [(0, false), (0, true), (0, true)];
    for (names, (levels, spills)) in forms.iter().zip(&mut levels) {
        let whole = made(&m, names, |request| built(&request, 1, u64::MAX));
        assert!(made(&m, names, |request| built(&request, 4, u64::MAX)) == whole);
        for threads in [1, 4] {
            made(&m, names, |request| {
                let least = least(&request, threads);
                let tight = Memory::from(Arc::new(Budget::new(least)));
                let plan = Plan::new(&request, &tight, threads).unwrap();
                assert_eq!(plan.scratch > 0, *spills, "{plan:?}");
                assert_eq!(plan.stages[0].part == 0, *spills, "{plan:?}");
                assert!(built(&request, threads, least) == whole);
                Vec::new()
            });
        }
        // From here a file that counts what is read.
        let file = Counted::new(whole);
        let reader = MapReader::open(&file).unwrap();
        let names = in_order(names);
        let mut search = reader.search().unwrap();
        *levels = search.levels();
        for at in [0, 1, 777, 74_999, 149_999] {
            let mut fresh = reader.search().unwrap();
            file.taken();
            let [found, _] = fresh.exact(&names[at].0).unwrap();
            let (requests, bytes) = file.taken();
            assert_eq!(requests, *levels as u64);
            assert!(bytes <= requests * 17_000, "{bytes}");
            assert!(found.contains(&(at as u64)));
            // The page of the names is still there.
            assert_eq!(
                fresh.names(at as u64..at as u64 + 1).unwrap()[0].text,
                names[at].0
            );
            assert_eq!(file.taken().0, 0);
        }
        let texts: Vec<&str> = names.iter().step_by(7_001).map(|n| &n.0[..]).collect();
        agrees(&mut search, &names, &texts);
        let found = search.names(0..n.into()).unwrap();
        assert!(plain(found) == names);
    }
    assert_eq!(levels.map(|of| of.0), [2, 2, 2]);
}

/// A page is read once for look-ups that follow one another, as those of a person who types.
#[test]
fn a_next_letter_reads_no_page_again() {
    let (_, file) = fixtures().into_iter().find(|f| f.0 == "searched").unwrap();
    let file = Counted::new(file);
    let reader = MapReader::open(&file).unwrap();
    let mut search = reader.search().unwrap();
    file.taken();
    search.beginning("Rom").unwrap();
    assert!(file.taken().0 <= 2 * 3);
    search.beginning("Roma").unwrap();
    assert_eq!(file.taken().0, 0);
}

/// A map without a search is whole, and says so; its plan counts nothing for one.
#[test]
fn a_map_can_be_made_without_a_search() {
    let m = Mapped::new(
        Graph::new(50, false, &random(50, 90, 2)),
        None,
        &builder::small(),
    );
    let names: Vec<String> = (0..50).map(|v| v.to_string()).collect();
    let file = made(&m, &names, |request| {
        let plan = |request| Plan::new(&request, &Memory::unlimited(), 1).unwrap();
        assert!(plan(Request { ..request }).search > 0);
        let request = Request {
            search: false,
            ..request
        };
        assert_eq!(plan(Request { ..request }).search, 0);
        built(&request, 1, u64::MAX)
    });
    let reader = open(file).unwrap();
    assert!(reader.search().is_none());
    reader.verify(&bounded()).unwrap();
}

/// Types that cannot be those of the nodes are refused before the build, and those that the
/// metadata has no room for are left out and named.
#[test]
fn types_that_do_not_fit_are_refused_or_left_out() {
    let m = Mapped::new(Graph::new(9, false, &[]), None, &builder::small());
    let of = |name: &str, nodes| NodeType {
        name: name.into(),
        nodes,
    };
    let plan = |types: &[NodeType]| -> Result<(Vec<LeftOut>, Vec<u8>), BuildError> {
        m.asked(&[1], |request| {
            let request = &Request { types, ..*request };
            let memory = Memory::unlimited();
            let plan = Plan::new(request, &memory, 1)?;
            let mut sink = Mem::default();
            let left = build(request, &memory, &plan, &mut sink, None::<&mut Mem>)?;
            Ok((left, sink.into_inner()))
        })
    };
    for (types, what) in [
        (vec![of("user", 8)], "types that have the nodes of the map"),
        (vec![of("user", 9), of("user", 0)], "types with a name each"),
        (vec![of("a:b", 9)], "names of types of nodes"),
    ] {
        let said = plan(&types).unwrap_err().to_string();
        assert!(said.contains(what), "{said}");
    }
    let many = (0..5_000).map(|i| of(&format!("{i:0250}"), if i == 0 { 9 } else { 0 }));
    let (left, file) = plan(&many.collect::<Vec<_>>()).unwrap();
    let left: Vec<Asked> = left.into_iter().map(|left| left.what).collect();
    assert_eq!(left, [Asked::Types]);
    let reader = open(file).unwrap();
    assert_eq!(reader.metadata().node_types, []);
    reader.verify(&bounded()).unwrap();
}

/// A look-up refuses each page that breaks a rule, and never gives another name or another node. It
/// does not see what only the check of the whole file does: a node in the place of another, the name
/// of a node in a tile, a bound that is the name after it, which hides that name, a page that no
/// other names, and the number of a page, which it finds by its place.
#[test]
fn a_look_up_refuses_a_wrong_page_and_shifts_no_name() {
    let good = in_order(&titles());
    let (mut refused, mut unseen) = (0, Vec::new());
    for (name, _, file) in fixtures::refused() {
        if !name.starts_with("whole-search-") {
            continue;
        }
        let reader = open(file).unwrap();
        let nodes = reader.info().nodes;
        let mut search = reader.search().unwrap();
        // All in one look-up, and each name in one of its own.
        let whole = search.names(0..nodes).map(plain);
        let each = good.iter().map(|(text, _)| {
            let mut search = reader.search().unwrap();
            let [found, _] = search.exact(text)?;
            Ok::<_, EgmapError>((text, plain(search.names(found)?)))
        });
        let each: Vec<_> = each.collect();
        match whole {
            Err(EgmapError::Malformed(_)) => {
                assert!(each.iter().any(Result::is_err), "{name}");
                refused += 1;
            }
            Err(e) => panic!("{name}: {e}"),
            Ok(_) => unseen.push(name.trim_start_matches("whole-search-").to_owned()),
        }
        if ["node-twice", "name-of-another", "bound-is-a-name"]
            .iter()
            .any(|own| name.ends_with(own))
        {
            continue;
        }
        for (text, found) in each.into_iter().flatten() {
            let own: Found = good.iter().filter(|n| n.0 == *text).cloned().collect();
            assert_eq!(found, own, "{name}: {text:?}");
        }
        for (place, own) in (0..).zip(&good) {
            let mut search = reader.search().unwrap();
            if let Ok(found) = search.names(place..place + 1) {
                assert_eq!(plain(found), std::slice::from_ref(own), "{name}: {place}");
            }
        }
    }
    unseen.sort_unstable();
    let of_the_file = [
        "index-bound-is-a-name",
        "index-child",
        "name-of-another",
        "node-twice",
        "unnamed-between",
    ];
    assert_eq!(unseen, of_the_file);
    assert!(refused >= 30, "{refused}");
}

/// A read that fails is the error of the look-up, and the next look-up reads again.
#[test]
fn a_look_up_after_a_read_that_failed_is_right() {
    struct Failing(Mem, Mutex<Option<Range<u64>>>);
    impl ByteSource for &Failing {
        fn len(&self) -> u64 {
            self.0.len()
        }
        fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadError> {
            let closed = self.1.lock().unwrap().clone();
            if closed.is_some_and(|closed| closed.contains(&offset)) {
                return self.0.read_at(u64::MAX - buf.len() as u64, buf);
            }
            self.0.read_at(offset, buf)
        }
    }
    let (_, file) = fixtures().into_iter().find(|f| f.0 == "typed").unwrap();
    let file = Failing(Mem::new(file), Mutex::new(None));
    let reader = MapReader::open(&file).unwrap();
    let mut search = reader.search().unwrap();
    for level in ["search.0", "search.1", "search.2"] {
        let section = reader.section(level).unwrap();
        let mut search = reader.search().unwrap();
        *file.1.lock().unwrap() = Some(section.offset..section.offset + section.len);
        assert!(
            matches!(search.exact("2"), Err(EgmapError::Read(_))),
            "{level}"
        );
        *file.1.lock().unwrap() = None;
        assert_eq!(search.exact("2").unwrap()[0], 3..5);
    }
    assert_eq!(search.exact("4").unwrap()[0], 7..8);
}
