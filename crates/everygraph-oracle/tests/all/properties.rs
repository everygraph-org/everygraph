// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Property-based tests of the oracle itself: generators, the exchange form, the
//! projection, the references and the invariants. An oracle that raises false alarms or
//! misses its own generators' graphs is worse than none.

#![forbid(unsafe_code)]

use everygraph_oracle::corpus::{Entry, Tier, entries, kernels_for};
use everygraph_oracle::exchange::{read_entry, write_entry};
use everygraph_oracle::generators::generate;
use everygraph_oracle::graph::{Duplicates, Graph, SelfLoops};
use everygraph_oracle::invariants;
use everygraph_oracle::plugin::{Check, Options, Prepared, Report, RustReference, run};
use everygraph_oracle::projection::Projection;
use everygraph_oracle::reference;
use everygraph_oracle::scratch::Dir;
use everygraph_oracle::strategies::{arb_graph, arb_spec, arb_undirected_graph};
use everygraph_oracle::tier::tier;
use everygraph_oracle::toy::Toy;
use everygraph_oracle::{Kernel, Output};
use proptest::prelude::*;

/// The cases of each property. A graph on which the oracle has no answer is replaced by
/// another; more than one in a hundred of them fail the property.
fn config() -> ProptestConfig {
    let cases: u32 = tier().pick(96, 96, 2000);
    ProptestConfig {
        max_global_rejects: cases.div_ceil(100),
        ..everygraph_oracle::strategies::config(cases)
    }
}

/// Fails on a finding; rejects a graph on which the oracle has no answer.
fn passes(report: &Report) -> Result<(), TestCaseError> {
    let (unanswered, found): (Vec<_>, Vec<_>) = report
        .findings
        .iter()
        .partition(|f| f.check == Check::NoAnswer);
    let shown: Vec<String> = found.iter().map(ToString::to_string).collect();
    prop_assert!(found.is_empty(), "{:#?}", shown);
    prop_assume!(unanswered.is_empty());
    Ok(())
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn generators_are_deterministic_and_valid(spec in arb_spec(60)) {
        let a = generate(&spec);
        prop_assert!(a.validate().is_ok());
        prop_assert_eq!(&a, &generate(&spec));
    }

    #[test]
    fn ingest_counts_add_up_to_the_rows(g in arb_graph(60)) {
        let c = Projection::new(&g).counts;
        prop_assert_eq!(c.self_loop_rows + c.duplicate_rows + c.pairs, c.rows);
    }

    #[test]
    fn exchange_form_round_trips(g in arb_graph(30)) {
        let p = Projection::new(&g);
        let e = Entry { kernels: kernels_for(&g, &p), graph: g };
        let dir = Dir::new(
            env!("CARGO_TARGET_TMPDIR"),
            &format!("oracle-prop-{}", e.graph.provenance["spec"]["seed"]),
        );
        write_entry(dir.path(), &e).expect("write");
        let back = read_entry(dir.path()).expect("read");
        prop_assert_eq!(back, e);
    }

    /// No false alarms: the references satisfy every invariant and every metamorphic
    /// relation on every graph.
    #[test]
    fn references_satisfy_every_invariant_and_relation(g in arb_graph(50)) {
        let p = Projection::new(&g);
        let e = Entry { kernels: kernels_for(&g, &p), graph: g };
        let report = run(&RustReference, &[Prepared::new(e)], Options { skip_rust_reference: true, ..Options::default() });
        passes(&report)?;
    }

    /// The toy kernel agrees with the references and with itself across configurations.
    #[test]
    fn toy_passes_on_arbitrary_undirected_graphs(g in arb_undirected_graph(50)) {
        let p = Projection::new(&g);
        let e = Entry { kernels: kernels_for(&g, &p), graph: g };
        let report = run(&Toy::default(), &[Prepared::new(e)], Options::default());
        passes(&report)?;
    }

    /// Metamorphic (S2–S4): core numbers, clustering and transitivity are the same with
    /// loops kept and dropped; and `duplicates = sum` analyses as `events` for every
    /// kernel but a path cost and the report (§ 2.4).
    #[test]
    fn loops_and_summing_change_only_what_the_spec_says(g in arb_graph(50)) {
        let answers = |g: &Graph, ks: &[Kernel]| -> Vec<Option<Output>> {
            let p = Projection::new(g);
            ks.iter().map(|k| reference::compute(g, &p, k)).collect()
        };
        let cohesion = [Kernel::CoreNumber, Kernel::Clustering, Kernel::Transitivity];
        let (mut kept, mut dropped) = (g.clone(), g.clone());
        kept.semantics.self_loops = SelfLoops::Keep;
        dropped.semantics.self_loops = SelfLoops::Drop;
        prop_assert_eq!(answers(&kept, &cohesion), answers(&dropped, &cohesion));
        let (mut events, mut summed) = (g.clone(), g);
        events.semantics.duplicates = Duplicates::Events;
        summed.semantics.duplicates = Duplicates::Sum;
        let p = Projection::new(&events);
        let pairs: Vec<Kernel> = kernels_for(&events, &p)
            .into_iter()
            .filter(|k| !matches!(k, Kernel::Sssp { .. } | Kernel::IngestReport))
            .collect();
        let answered = answers(&events, &pairs);
        prop_assert_eq!(&answered, &answers(&summed, &pairs));
        prop_assume!(answered.iter().all(Option::is_some));
    }
}

#[test]
fn invariants_reject_obviously_wrong_answers() {
    let spec = everygraph_oracle::corpus::specs(everygraph_oracle::corpus::Tier::Ci)
        .into_iter()
        .find(|s| s.name.contains("clique-u"))
        .expect("a clique in the corpus");
    let g = generate(&spec);
    let p = Projection::new(&g);
    let n = p.len();
    let wrong_degrees = Output::Ints(vec![Some(1); n]);
    assert!(!invariants::check(&Kernel::Degree, &p, None, &wrong_degrees).is_empty());
    let wrong_pr = Output::Reals(vec![Some(1.0); n]);
    let pr = Kernel::PageRank {
        damping: 0.85,
        weighted: false,
        personalize: Vec::new(),
    };
    assert!(!invariants::check(&pr, &p, None, &wrong_pr).is_empty());
    let split = Output::Labels((0..u32::try_from(n).expect("small")).collect());
    assert!(!invariants::check(&Kernel::Wcc, &p, None, &split).is_empty());
}

/// Every weighted graph of the CI corpus, of the first 25, reads back as it was written
/// in the exchange form.
#[test]
fn round_trip_of_every_ci_graph_with_weights() {
    let dir = Dir::new(env!("CARGO_TARGET_TMPDIR"), "oracle-round-trip");
    for e in entries(Tier::Ci)
        .into_iter()
        .filter(|e| e.graph.weight.is_some())
        .take(25)
    {
        let d = dir.path().join(&e.graph.name);
        write_entry(&d, &e).expect("write");
        assert_eq!(read_entry(&d).expect("read"), e, "{}", e.graph.name);
    }
}

/// The case that fails a run of `config_without_replay` is kept beside the source file, as
/// that of `config` is, and only `config` runs it again.
#[test]
fn a_run_without_replay_saves_the_case_that_fails() {
    use everygraph_oracle::strategies::{config, config_without_replay};

    let dir = Dir::new(env!("CARGO_TARGET_TMPDIR"), "oracle-without-replay");
    let source = dir.path().join("a.rs").display().to_string().leak();
    let runs = |of: fn(u32) -> ProptestConfig, passes: bool| {
        let ran = std::cell::Cell::new(0);
        let source_file = Some(&*source);
        let mut runner = proptest::test_runner::TestRunner::new(ProptestConfig {
            source_file,
            ..of(1)
        });
        let result = runner.run(&any::<bool>(), |_| {
            ran.set(ran.get() + 1);
            prop_assert!(passes);
            Ok(())
        });
        assert_eq!(result.is_ok(), passes);
        ran.get()
    };
    runs(config_without_replay, false);
    let saved = std::fs::read_to_string(dir.path().join("a.proptest-regressions")).expect("a file");
    assert_eq!(saved.lines().filter(|l| l.starts_with("cc ")).count(), 1);
    assert_eq!(
        (runs(config_without_replay, true), runs(config, true)),
        (1, 2)
    );
}
