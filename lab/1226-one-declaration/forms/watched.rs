// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The passes of the dictionary in the ledger of the tests: as they are, with a fault in each row
//! of their table, and with a fault in what they do.

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroUsize;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};

use everygraph_core::stage::{FAULT, How, Table};
use everygraph_core::{Budget, Rounding, par, widen};

use super::super::needs::{Form, Passes, task_bytes};
use super::super::{Collected, KeySource, build_set, lock};
use super::Held;
use super::ledger::{Fault, Ledger, Rooms, Seen, never};
use crate::ids::kind::{IdColumnType, Keys};
use crate::ids::lengths::KeyLengths;
use crate::ids::{Batches, BuildOptions, DictionaryError, MemoryScratch};

/// Keys of a text column, each once, in chunks of 1,000; what the read found is told to `told`.
struct Names<'a> {
    keys: u64,
    len: usize,
    told: &'a Mutex<Option<Collected>>,
}

impl KeySource for Names<'_> {
    fn column(&self) -> IdColumnType {
        IdColumnType::Utf8
    }

    fn chunks(&self) -> usize {
        usize::try_from(self.keys.div_ceil(1_000)).unwrap()
    }

    fn collected(&self, keys: &Collected) -> Result<(), DictionaryError> {
        *lock(self.told) = Some(*keys);
        Ok(())
    }

    fn read_chunk(&self, chunk: usize, f: &mut Batches<'_>) -> Result<(), DictionaryError> {
        let first = widen(chunk) * 1_000;
        let count = (self.keys - first).min(1_000);
        // The digits first, so that the keys differ early.
        let key = |i: u64| format!("{:x<len$}", format!("{:09}", first + i), len = self.len);
        let text: String = (0..count).map(key).collect();
        let count = usize::try_from(count).unwrap();
        let ends: Vec<_> = (1..=count).map(|i| self.len * i).collect();
        let bytes = text.as_bytes();
        let keys = Keys::Bytes {
            bytes,
            first: 0,
            ends: &ends,
        };
        f(first, &[keys])
    }
}

fn build(
    source: &Names<'_>,
    memory: &dyn everygraph_core::MemoryAccountant,
    threads: usize,
) -> Result<u64, String> {
    let options = BuildOptions::default();
    let threads = NonZeroUsize::new(threads).unwrap();
    let built = par::with_threads(threads, || {
        let built = build_set(source, &options, memory, &MemoryScratch);
        built
            .map(|built| u64::from(built.set.len()))
            .map_err(|e| e.to_string())
    });
    built.unwrap()
}

/// What the read finds of these keys, the least room of their passes, and their table in `room`
/// bytes or that room.
fn planned(keys: u64, len: usize, room: Option<u64>) -> (Table, u64) {
    let told = &Mutex::new(None);
    let source = Names { keys, len, told };
    assert_eq!(build(&source, &Budget::unlimited(), 1), Ok(keys));
    let told = lock(told).take().unwrap();
    let Form::Hashed { sample } = told.form else {
        panic!("text is hashed")
    };
    let lengths = KeyLengths::uniform(keys, widen(len));
    let passes = Passes::new(&lengths, sample, false, Rounding::NONE);
    let working = told.needs(Rounding::NONE).1;
    let room = room.unwrap_or(working.building.max(working.collecting));
    let split = passes.split(task_bytes(room.saturating_sub(passes.sample_bytes())));
    (Held::table(&passes, split), room)
}

/// How a build of the keys in `room` ends where `table` is its plan, and what it held.
fn run(
    (keys, len): (u64, usize),
    table: &Table,
    room: u64,
    exact: bool,
    threads: usize,
) -> (Result<u64, String>, Vec<Seen>) {
    let rooms = exact.then(Rooms::new);
    let ledger = Ledger::new(Arc::new(Budget::new(room)), rooms);
    ledger.declare(table.clone());
    let told = &Mutex::new(None);
    let ended = build(&Names { keys, len, told }, &ledger, threads);
    (ended, ledger.seen())
}

/// What is not as `table` says; of a build that did not end, not that it held less.
fn faults(table: &Table, seen: &[Seen], ended: bool) -> BTreeSet<(usize, &'static str, Fault)> {
    let of = |seen: &Seen| {
        let pass = seen.pass;
        let faults = seen.faults(table).into_iter();
        faults.map(move |(term, fault, ..)| (pass, term, fault))
    };
    let all = seen.iter().flat_map(of);
    all.filter(|f| ended || f.2 != Fault::Under).collect()
}

const INPUTS: [(u64, usize); 8] = [
    (1, 9),
    (100, 9),
    (100, 3_000),
    (1_000, 9),
    (1_000, 300),
    (4_000, 9),
    (4_000, 60),
    (4_000, 1_000),
];

/// The room of the builds: the least, exactly that of each pass, and ample.
const ROOMS: [(Option<u64>, bool); 3] = [(None, false), (None, true), (Some(1 << 30), false)];

/// As it is no pass is at fault, and every row is met.
#[test]
fn lab_1226_the_passes_hold_their_table() {
    let mut met = BTreeSet::new();
    let mut table = None;
    let mut slack: BTreeMap<(&str, usize), Vec<f64>> = BTreeMap::new();
    for input in INPUTS {
        for (room, exact) in ROOMS {
            for threads in [1, 4] {
                let (table, room) = planned(input.0, input.1, room);
                let (ended, seen) = run(input, &table, room, exact, threads);
                let faults = faults(&table, &seen, ended.is_ok());
                if ended.is_err() || !faults.is_empty() {
                    println!(
                        "{input:?} in {room} exact {exact} on {threads}: {ended:?} {faults:?}"
                    );
                }
                met.extend(seen.iter().flat_map(Seen::met));
                for (k, row) in table.rows.iter().enumerate() {
                    if row.bytes.how == How::AtMost {
                        let elastic = |pass| {
                            let rows = table.rows.iter();
                            let mut rows = rows.filter(|r| r.term == row.term && r.lives(pass));
                            rows.any(|r| r.bytes.how == How::Elastic)
                        };
                        let of = |s: &&Seen| row.lives(s.pass) && !elastic(s.pass);
                        let peaks = seen.iter().filter(of);
                        let peak = peaks.map(|s| s.peaks[row.term]).max().unwrap_or(0);
                        let slack = slack.entry((table.terms[row.term], k)).or_default();
                        slack.push(peak as f64 / row.bytes.most as f64);
                    }
                }
            }
        }
        table = Some(planned(input.0, input.1, None).0);
    }
    println!("never held: {:#?}", never(&table.unwrap(), &met));
    for (row, mut of) in slack {
        of.sort_by(f64::total_cmp);
        println!(
            "{row:?}: held {:.4} to {:.4} of the most",
            of[0],
            of[of.len() - 1]
        );
    }
}

/// A fault in each row of the table: in how many inputs the least changes, a build in a lower one
/// is refused, the ledger sees it in the least room and in ample room, and a build with exactly
/// the room of each pass is refused.
#[test]
fn lab_1226_who_sees_a_fault_in_a_row() {
    let mut rows: BTreeMap<(&str, usize), [u32; 7]> = BTreeMap::new();
    let mut names = BTreeMap::new();
    let mut count = 0;
    for input in INPUTS {
        let (table, room) = planned(input.0, input.1, None);
        let (ample, much) = planned(input.0, input.1, Some(1 << 30));
        let passes = table.passes.len();
        let (_, held) = run(input, &table, room, false, 1);
        let (_, held_ample) = run(input, &ample, much, false, 1);
        for k in 0..table.rows.len() {
            for how in [
                "left out",
                "half of it",
                "a tenth less",
                "a tenth more",
                "from a pass later",
                "to a pass sooner",
                "to a pass later",
            ] {
                let with = |table: &Table| {
                    let mut wrong = table.clone();
                    let row = &mut wrong.rows[k];
                    let bytes = row.bytes.least;
                    let less = |by: u64| match row.bytes.how {
                        How::Elastic => (bytes - by, row.bytes.most),
                        _ => (bytes - by, bytes - by),
                    };
                    match how {
                        "left out" => {
                            let _ = wrong.rows.remove(k);
                            return Some(wrong);
                        }
                        "half of it" => (row.bytes.least, row.bytes.most) = less(bytes / 2),
                        "a tenth less" => (row.bytes.least, row.bytes.most) = less(bytes / 10),
                        "a tenth more" => {
                            row.bytes.least += bytes / 10;
                            row.bytes.most = row.bytes.most.saturating_add(bytes / 10);
                        }
                        "from a pass later" => {
                            row.first += 1;
                            if row.last.is_some_and(|last| last < row.first) {
                                return None;
                            }
                        }
                        "to a pass sooner" => {
                            let last = row.last.unwrap_or(passes - 1).checked_sub(1)?;
                            if last < row.first {
                                return None;
                            }
                            row.last = Some(last);
                        }
                        _ => {
                            let last = row.last.filter(|&last| last + 1 < passes)?;
                            row.last = Some(last + 1);
                        }
                    }
                    Some(wrong)
                };
                if table.rows[k].bytes.least == 0 {
                    continue;
                }
                let (Some(wrong), Some(wrong_ample)) = (with(&table), with(&ample)) else {
                    continue;
                };
                count += 1;
                let bytes = table.rows[k].bytes;
                let name = format!(
                    "{} ({:?}, row {k})",
                    table.terms[table.rows[k].term], bytes.how
                );
                names.insert(k, name);
                let row = rows.entry((how, k)).or_default();
                let (least, lower) = (table.least(), wrong.least());
                let refused = |table: &Table, room, exact| run(input, table, room, exact, 1).0;
                row[0] += 1;
                row[1] += u32::from(lower != least);
                let named = lower.max(room - least);
                let in_the_run = lower < least && refused(&wrong, named, false).is_err();
                let found = [
                    !faults(&wrong, &held, true).is_empty(),
                    !faults(&wrong_ample, &held_ample, true).is_empty(),
                    refused(&wrong, room, true).is_err(),
                ];
                row[2] += u32::from(in_the_run);
                for (row, found) in row[3..].iter_mut().zip(found) {
                    *row += u32::from(found);
                }
                row[6] += u32::from(found.contains(&true));
                assert!(!in_the_run || found.contains(&true), "{how} {k} {input:?}");
            }
        }
    }
    println!("{count} faults");
    println!(
        "| fault | row | inputs | the least changes | refused at it | seen in the least room | \
         seen in ample room | refused in the room of its pass | one of the three |"
    );
    for ((how, k), [all, least, refused, seen, ample, exact, one]) in rows {
        let name = &names[&k];
        println!(
            "| {how} | {name} | {all} | {least} | {refused} | {seen} | {ample} | {exact} | {one} |"
        );
    }
}

/// A fault in what the passes do: in how many inputs each check sees it.
#[test]
fn lab_1226_who_sees_a_fault_in_the_run() {
    let faults_of_the_run = [
        "a unit takes twice its bytes",
        "1 MiB more in the memory of the hash function",
        "half of the lists of buckets reserved",
        "the merged samples never given back",
        "the lists of buckets held twice for a moment",
        "the third pass not said",
        "a range placed in the memory of a bucket",
        "a sketch reserved beside every term",
    ];
    println!(
        "| fault | inputs | refused at the least | seen in the least room | seen in ample room | \
         seen or refused in the room of its pass |"
    );
    for (k, name) in faults_of_the_run.iter().enumerate() {
        let mut row = [0_u32; 4];
        for input in INPUTS {
            let tables = ROOMS.map(|(room, _)| planned(input.0, input.1, room));
            FAULT.store(u8::try_from(k + 1).unwrap(), Relaxed);
            for (at, ((_, exact), (table, room))) in ROOMS.iter().zip(&tables).enumerate() {
                let (ended, seen) = run(input, table, *room, *exact, 1);
                let found = !faults(table, &seen, ended.is_ok()).is_empty();
                match at {
                    0 => {
                        row[0] += u32::from(ended.is_err());
                        row[1] += u32::from(found);
                    }
                    1 => row[3] += u32::from(found || ended.is_err()),
                    _ => row[2] += u32::from(found),
                }
            }
            FAULT.store(0, Relaxed);
        }
        let [refused, least, ample, exact] = row;
        let all = INPUTS.len();
        println!("| {name} | {all} | {refused} | {least} | {ample} | {exact} |");
    }
}

/// What the ledger finds in one key of 9 bytes; with `LAB_1226_AS_DEV`, in the order of `dev`.
#[test]
fn lab_1226_one_key_of_nine_bytes() {
    let (table, room) = planned(1, 9, None);
    let (ended, seen) = run((1, 9), &table, room, false, 1);
    for seen in &seen {
        println!("{}: {:?}", table.passes[seen.pass], seen.faults(&table));
    }
    println!("in {room}: {ended:?}");
}
