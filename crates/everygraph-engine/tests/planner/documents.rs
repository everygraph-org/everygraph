use super::*;

// ---- Documents ----------------------------------------------------------------------

#[test]
fn plans_and_refusals_are_valid_against_the_closed_schemas() {
    let s = small();
    let mut m = machine();
    m.memory = Some(SystemMemory::new(
        64_000_000_000,
        16_000_000_000,
        Some(32_000_000_000),
        None,
    ));
    let mut directed = s.graph();
    directed.directed = true;
    let mut kept = s.graph();
    kept.kept = true;
    let raw = Force {
        tier: Some(Tier::Raw),
        ..Force::default()
    };
    for op in operations(7) {
        for (graph, budget, force) in [
            (s.graph(), PLENTY.min(1 << 30), Force::default()),
            (s.graph(), 1 << 30, raw),
            (s.graph(), 100, Force::default()),
            (directed.clone(), 1 << 30, Force::default()),
            (kept.clone(), 1 << 30, Force::default()),
        ] {
            let plan = planner::plan(&op, &graph, &m, &request(budget, force)).unwrap();
            let doc = json(&plan.to_json());
            let high = holders_add_up(&doc, plan.stages(), plan.refusal(), plan.fits());
            assert_eq!(high, plan.high_bytes(), "{doc}");
            let value = plan.peak_bytes();
            let capped = high.unwrap_or(u64::MAX).min(budget).max(value);
            assert_eq!(
                doc["estimate"]["peak_memory_bytes"]["high"], capped,
                "{doc}"
            );
        }
    }
    // The plan of a build, admitted or refused before any work, on integer and text
    // identifiers: its holders are its own, its basis is the sample's, and it reads no
    // graph file.
    for (directed, text_keys, budget) in [
        (false, false, 1 << 30),
        (true, true, 1 << 30),
        (true, false, 10 << 20),
        (false, true, 1 << 20),
    ] {
        use everygraph_ingest::build::DirectedFrom;
        use everygraph_ingest::hooks::open_with_chunk;
        use everygraph_ingest::text::TextOptions;
        let (text, input) = build_keys(5_000, 1_000, 4_096, directed, text_keys);
        let reader =
            open_with_chunk(MemorySource::new(&text[..]), &TextOptions::default(), 4_096).unwrap();
        let site = planner::BuildSite {
            python: "eg.read(\"e.txt\")",
            command: "everygraph ingest e.txt",
            input: std::path::Path::new("e.txt"),
            input_bytes: text.len() as u64,
            parquet_files: None,
            nodes: None,
            layout: reader.layout(),
            kept: &[],
            directed_from: DirectedFrom::Caller,
            scratch: std::path::Path::new("."),
            scratch_from: Origin::Default,
            scratch_storage: Some(Storage {
                memory_backed: false,
                free_bytes: Some(1 << 40),
            }),
            output: Some(std::path::Path::new("e.eg")),
            output_storage: None,
            one_disk: false,
        };
        let plan = planner::build(&input, &m, &request(budget, Force::default())).unwrap();
        let doc = json(&plan.to_json(&site));
        // The per-node state has no bound before the input is read. Admitted, only its budget
        // bounds the build until its cut; refused, it needs its largest stage at the least,
        // which is above the budget.
        let high = holders_add_up(&doc, plan.stages(), plan.refusal(), plan.fits());
        assert_eq!(high, None, "{doc}");
        let peak = &doc["estimate"]["peak_memory_bytes"];
        let least = largest_stage(&doc);
        if plan.fits() {
            assert!(least <= budget, "{doc}");
            assert_eq!(peak["high"], budget);
            let value = peak["value"].as_u64().unwrap();
            assert!((least..budget).contains(&value), "{doc}");
        } else {
            assert!(least > budget, "{doc}");
            assert_eq!(
                (&peak["value"], &peak["high"]),
                (&least.into(), &least.into())
            );
        }
        for e in ["peak_memory_bytes", "scratch_bytes", "output_bytes"] {
            assert_eq!(doc["estimate"][e]["basis"], "sampled", "{doc}");
        }
        let regime = &doc["regime"];
        assert!(regime["read_mode"].is_null() && regime["read_mode_because"].is_null());
        assert_eq!(regime["resident_share"], 0);
        assert_eq!(doc["detected"]["edges"]["directed"], directed);
        let kind = if text_keys { "text" } else { "integer" };
        assert_eq!(doc["detected"]["ids"]["kind"], kind);
        // Integers and text of two unnamed columns may be nodes of two types.
        let columns = serde_json::json!(["column 1", "column 2"]);
        assert_eq!(doc["detected"]["nodes"]["columns"], columns, "{doc}");
        assert_eq!(doc["fits"], budget == 1 << 30, "{doc}");
    }
}

/// The plan document of a build says what was understood of its text: why the identifiers
/// are what they are, where the direction comes from, the type of the times, the columns
/// that are not read, up to the first 100, and the comments at the head. A column named
/// `true` is a name.
#[test]
fn the_document_of_a_build_says_what_was_understood_of_its_text() {
    use everygraph_ingest::build::{BuildOptions, GraphOptions, Sample, infer_direction};
    use everygraph_ingest::hooks::open_with_chunk;
    use everygraph_ingest::text::{TextOptions, TimeUnit};

    let detected = |text: &str, options: &TextOptions| {
        let reader = open_with_chunk(MemorySource::new(text.as_bytes()), options, 1 << 16).unwrap();
        let (directed, from) = infer_direction(reader.layout(), None);
        let graph = GraphOptions {
            directed,
            ..GraphOptions::default()
        };
        let input = planner::BuildInput {
            sample: Sample::new(&reader, 2, 1),
            options: BuildOptions::new(graph, threads(1)),
        };
        let site = planner::BuildSite {
            python: "eg.read(\"e.txt\")",
            command: "everygraph ingest e.txt",
            input: std::path::Path::new("e.txt"),
            input_bytes: text.len() as u64,
            parquet_files: None,
            nodes: None,
            layout: reader.layout(),
            kept: &[],
            directed_from: from,
            scratch: std::path::Path::new("."),
            scratch_from: Origin::Default,
            scratch_storage: None,
            output: None,
            output_storage: None,
            one_disk: false,
        };
        let plan = planner::build(&input, &machine(), &request(1 << 30, Force::default())).unwrap();
        let doc = json(&plan.to_json(&site));
        check_schema("plan:1", &doc);
        (doc["detected"].clone(), doc["parameters"].clone())
    };
    let column = |name: &str, role: &str| serde_json::json!({"name": name, "role": role});
    let typed = |name: &str, role: &str, of: &str| serde_json::json!({"name": name, "role": role, "type": of});
    let asked = |unit| TextOptions {
        weight: Some("true".to_owned()),
        time: Some("4".to_owned()),
        time_unit: unit,
        ..TextOptions::default()
    };

    let text = "# Directed graph\n#1,2,3,4,5\nuser,film,true,at,note\n007,1,3,4,x\n1,2,3,4,x\n";
    for (unit, time) in [
        (None, "int64"),
        (Some(TimeUnit::Milliseconds), "timestamp[us]"),
        (Some(TimeUnit::Nanoseconds), "timestamp[ns]"),
    ] {
        let (doc, parameters) = detected(text, &asked(unit));
        let note = "007 starts with a zero: as an integer it would be 7";
        assert_eq!(doc["ids"]["note"], note, "{doc}");
        let nodes = serde_json::json!(
            {"types": null, "types_from": null, "columns": ["user", "film"]});
        assert_eq!(doc["nodes"], nodes);
        assert_eq!(doc["edges"]["directed_from"], "comment", "{doc}");
        let columns = serde_json::json!([
            column("user", "source"),
            column("film", "target"),
            typed("true", "weight", "float64"),
            typed("at", "time", time),
            column("note", "ignored"),
        ]);
        assert_eq!(doc["columns"], columns);
        let comments = serde_json::json!(
            {"lines": 2, "first": "# Directed graph", "may_be_rows": true});
        assert_eq!(doc["comments"], comments);
        assert_eq!(parameters["weight"], "true", "{parameters}");
        assert_eq!(parameters["comments"], true, "{parameters}");
    }

    let row = "1 ".repeat(1_000) + "\n";
    let (doc, _) = detected(&row, &TextOptions::default());
    assert_eq!(doc["columns"].as_array().unwrap().len(), 102);
    assert!(doc["ids"]["note"].is_null() && doc["comments"]["first"].is_null());
    let (doc, _) = detected("from,to\n1,2\n", &TextOptions::default());
    assert!(doc["nodes"].is_null() && doc["edges"]["directed_from"] == "column names");

    // Columns that give the types of the ends.
    let text = "to_type,to,from_type,from\nuser,1,film,1\n";
    let (doc, parameters) = detected(text, &TextOptions::default());
    let nodes = serde_json::json!(
        {"types": null, "types_from": ["from_type", "to_type"], "columns": ["from", "to"]});
    assert_eq!(doc["nodes"], nodes);
    let types = [
        column("from_type", "source_type"),
        column("to_type", "target_type"),
    ];
    let columns = doc["columns"].as_array().unwrap();
    assert!(types.iter().all(|of| columns.contains(of)), "{doc}");
    assert_eq!(
        [&parameters["source_type"], &parameters["target_type"]],
        ["from_type", "to_type"]
    );
}

/// The largest stage of the plan document `doc` at its least: its holders' least added up.
fn largest_stage(doc: &Value) -> u64 {
    let mut sums: BTreeMap<&str, u64> = BTreeMap::new();
    for h in doc["holders"].as_array().unwrap() {
        *sums.entry(h["stage"].as_str().unwrap()).or_default() +=
            h["least_bytes"].as_u64().unwrap();
    }
    sums.into_values().max().unwrap_or(0)
}

/// Checks the plan document `doc` of a plan of `stages`, refused as `refusal`, against
/// the closed plan schema and § 3.6: holders come stage by stage, each stage's name its
/// own; the least of the peak is its largest stage at the least; a refusal is the error
/// document. Returns the largest stage at the most, `None` without a bound.
fn holders_add_up(
    doc: &Value,
    stages: &[Stage],
    refusal: Option<&Refusal>,
    fits: bool,
) -> Option<u64> {
    check_schema("plan:1", doc);
    assert_eq!(doc["fits"], Value::Bool(fits));
    let mut sums: BTreeMap<&str, (u64, Option<u64>)> = BTreeMap::new();
    let mut order: Vec<&str> = doc["holders"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["stage"].as_str().unwrap())
        .collect();
    order.dedup();
    let ran: Vec<&str> = stages.iter().map(|s| s.name).collect();
    assert_eq!(order, ran, "{doc}");
    for h in doc["holders"].as_array().unwrap() {
        let (least, most) = sums
            .entry(h["stage"].as_str().unwrap())
            .or_insert((0, Some(0)));
        *least += h["least_bytes"].as_u64().unwrap();
        *most = most.zip(h["most_bytes"].as_u64()).map(|(a, b)| a + b);
    }
    let low = sums.values().map(|s| s.0).max();
    assert_eq!(
        low,
        doc["estimate"]["peak_memory_bytes"]["low"].as_u64(),
        "{doc}"
    );
    match refusal {
        Some(r) => {
            check_schema("error:1", &json(&r.to_json()));
            assert_eq!(doc["refusal"], json(&r.to_json()));
        }
        None => assert!(doc["refusal"].is_null()),
    }
    sums.values().try_fold(0, |high, s| Some(high.max(s.1?)))
}

#[test]
fn a_refusal_states_its_arithmetic() {
    let s = small();
    let op = declared::JOINING.call([]).unwrap();
    let plan = planner::plan(&op, &s.graph(), &machine(), &request(10, Force::default())).unwrap();
    let doc = json(&plan.refusal().unwrap().to_json());
    assert_eq!(doc["error"], "InsufficientBudget");
    assert_eq!(doc["arithmetic"]["count"], 7);
    // 7 × 12 bytes, the roots' offsets (24), one partial value (8) and the start and end
    // of the one reduction block (8): 124 bytes, 17 a node.
    assert_eq!(doc["arithmetic"]["bytes_each"], 17);
    assert_eq!(doc["smallest_budget_bytes"], plan.peak_bytes());
    assert_eq!(doc["changed"], Value::Bool(false));
}

/// The plan document, whole, of a plan that fits and of one refused, as data: the words
/// and the text of `explain` are `everygraph-host`'s (its `tests/explain.rs`). It
/// predicts no time (P-19), names no storage kind, and is valid against the closed plan
/// schema. Its figures are the same on a 32-bit target.
#[test]
fn the_plan_document_matches_the_contract_without_a_predicted_time() {
    // The index, which starts at a multiple of 4 KiB; the entries of a reader's batch, and where
    // each of 256 lists starts, ends and is.
    let (indexes, buffers) = (4095 + 248, 4 * (15 + 19) + 256 * 28);
    // The writer of the result holds two pages of values of blocks, in the place of the reader.
    let writer = 2 * 4096 - buffers;
    let least = indexes + 56 + 168;
    let most = least + 16 + buffers + writer;
    let outside = |ledger| reserve(1, FileBytes::mapped(14), ledger);
    let figures = [
        ("INDEXES", indexes),
        ("BUFFERS", buffers),
        ("WRITER", writer),
        ("OUTSIDE_LEAST", outside(least)),
        ("OUTSIDE_MOST", outside(most)),
        ("PEAK_LEAST", least + outside(least)),
        ("PEAK", most + outside(most)),
    ];
    assert_eq!(
        figures.map(|(_, bytes)| bytes),
        [
            4_343, 7_304, 888, 18_874_378, 18_874_395, 18_878_945, 18_887_170
        ]
    );
    let golden = |text: &str| {
        let filled = figures.iter().fold(text.to_owned(), |text, (name, bytes)| {
            text.replace(name, &bytes.to_string())
        });
        json(&filled)
    };
    let s = small();
    let mut m = machine();
    m.memory = Some(SystemMemory::new(
        64_000_000_000,
        16_000_000_000,
        Some(32_000_000_000),
        None,
    ));
    let one = Force {
        threads: Some(threads(1)),
        ..Force::default()
    };
    let plan = |op, budget| planner::plan(&op, &s.graph(), &m, &request(budget, one)).unwrap();
    let (fits, refused) = (
        plan(declared::RANKING.call([]).unwrap(), 1 << 30),
        plan(declared::JOINING.call([]).unwrap(), 100),
    );
    let doc = json(&fits.to_json());
    assert_eq!(
        doc,
        golden(
            r#"{"schema":1,"operation":"ranking",
            "parameters":{"damping":0.85,"max_iter":100},
            "given":[],"forced":["threads"],
            "input":null,
            "graph":{"path":"graphs/test.eg","bytes":14,"nodes":7,"edges":14,"directed":false,
                "hints":{"largest_component":null,"levels":null}},
            "detected":null,
            "machine":{"cores":16,"hardware_threads":32,"memory_bytes":32000000000,
                "memory_free_bytes":16000000000,"memory_limit_bytes":32000000000},
            "budget":{"memory_bytes":1073741824,"memory_from":"argument","above_free":false,
                "threads":1,"threads_from":"default"},
            "regime":{"name":"in_memory","because":{"code":"fits"},
                "working_bytes":14,"ratio":1.30385160446167e-8,"read_mode":"mapped",
                "read_mode_because":{"code":"map"},
                "resident_share":0,"resident":"budget","window_bytes":0},
            "holders":[
                {"name":"graph indexes","stage":"ranking","least_bytes":INDEXES,"most_bytes":INDEXES,
                    "elastic":false,"reclaimable":false,"counted":false},
                {"name":"strengths","stage":"ranking","least_bytes":56,"most_bytes":56,
                    "elastic":false,"reclaimable":false,"counted":false,"count":7,"each_bytes":8},
                {"name":"ranks","stage":"ranking","least_bytes":168,"most_bytes":168,
                    "elastic":false,"reclaimable":false,"counted":false,"count":7,
                    "each_bytes":24},
                {"name":"partial values","stage":"ranking","least_bytes":0,"most_bytes":16,
                    "elastic":false,"reclaimable":false,"counted":false},
                {"name":"read buffers","stage":"ranking","least_bytes":0,"most_bytes":BUFFERS,
                    "elastic":false,"reclaimable":false,"counted":false,"count":1,
                    "each_bytes":BUFFERS},
                {"name":"write buffers","stage":"ranking","least_bytes":0,"most_bytes":WRITER,
                    "elastic":false,"reclaimable":false,"counted":false},
                {"name":"memory outside the ledger","stage":"ranking",
                    "least_bytes":OUTSIDE_LEAST,"most_bytes":OUTSIDE_MOST,"elastic":false,"reclaimable":false,"counted":false}],
            "stages":[{"name":"ranking","bytes":PEAK,"counting_bytes":PEAK}],
            "state":{"bytes":240,"per_node":true},
            "steps":[
                {"step":"keep per-node state","where":"memory","memory_bytes":240,"how":null},
                {"step":"compute ranks","where":"memory","memory_bytes":BUFFERS,
                    "how":{"code":"passes","low":1,"high":101}},
                {"step":"write the result","where":"disk","memory_bytes":null,"how":null}],
            "phases":[{"name":"ranking","kept":false,"regime":"in_memory","advice":"will_need",
                "bytes_read":{"value":1414,"low":14,"high":1414,"basis":"model"}}],
            "estimate":{
                "peak_memory_bytes":{"value":PEAK,"low":PEAK_LEAST,"high":PEAK,"basis":"model"},
                "scratch_bytes":{"value":0,"low":0,"high":0,"basis":"exact"},
                "output_bytes":{"value":56,"low":56,"high":56,"basis":"model"}},
            "scratch":{"path":"graphs","from":"default","memory_backed":false,
                "free_bytes":1099511627776},
            "output":{"path":"graphs/test.eg","kind":"result","free_bytes":1099511627776},
            "fits":true,"refusal":null,"measured":null}"#
        )
    );
    for plan in [&fits, &refused] {
        let doc = json(&plan.to_json());
        check_schema("plan:1", &doc);
        if let Some(r) = plan.refusal() {
            check_schema("error:1", &doc["refusal"]);
            assert_eq!(doc["refusal"], json(&r.to_json()));
        }
        assert!(!doc.to_string().contains("seconds"), "{doc}");
    }
    // The closed schema refuses a predicted time.
    let mut timed = doc["estimate"].clone();
    timed["seconds"] = doc["estimate"]["scratch_bytes"].clone();
    assert!(!schema_errors("plan:1#/properties/estimate", &timed).is_empty());
}

/// The plan document says what each choice of a plan makes it hold and read (§ 3.6): the
/// per-node state is the kernel's, without the representations the run reads; a
/// representation that the run builds is a step of its own, and the refusal's arithmetic
/// names it (`with`); the edges stay on disk unless the run holds a raw copy or a
/// projection; the kernel's step reads the edges from disk only on the compressed lists
/// outside the in-memory regime; a phase says the advice forced on it. An entry whose
/// holders grow with the entries or the threads is not per node, and its refusal names
/// its largest holders; one whose holders are all upper bounds says so. An operation
/// that cannot run names itself, and the parameters its entry declares instead.
#[test]
fn the_plan_document_follows_the_representations_the_tier_and_the_holders() {
    let m = machine();
    let one = Force {
        threads: Some(threads(1)),
        ..Force::default()
    };
    let document = |op: &Call, graph: &GraphFacts, budget: u64, force: Force| {
        let plan = planner::plan(op, graph, &m, &request(budget, force)).unwrap();
        let doc = json(&plan.to_json());
        check_schema("plan:1", &doc);
        // A holder says a count and a size only when they multiply to its figure.
        for h in doc["holders"].as_array().unwrap() {
            if let (Some(count), Some(each)) = (h["count"].as_u64(), h["each_bytes"].as_u64()) {
                assert_eq!(Some(count * each), h["most_bytes"].as_u64(), "{h}");
                assert!(each > 0, "{h}");
            }
        }
        doc
    };
    // Each step: what it is for (`built` for a representation), where, and its bytes.
    let steps = |doc: &Value| -> Vec<(Option<String>, String, Option<u64>)> {
        let steps = doc["steps"].as_array().unwrap().iter();
        steps
            .map(|s| {
                let built = s["how"]["for"].as_str().map(str::to_owned);
                let place = s["where"].as_str().unwrap().to_owned();
                (built, place, s["memory_bytes"].as_u64())
            })
            .collect()
    };
    let holder = |doc: &Value, name: &str| {
        let mut holders = doc["holders"].as_array().unwrap().iter();
        let found = holders.rfind(|h| h["name"] == name);
        found.map(|h| h["most_bytes"].as_u64().unwrap())
    };
    let cause = |doc: &Value| doc["refusal"]["cause"].clone();
    let raw = Force {
        tier: Some(Tier::Raw),
        ..one
    };
    let ranking = declared::RANKING.call([]).unwrap();

    // An undirected graph: the compressed lists, then a raw copy.
    let s = path(300);
    let (plain, copied) = (
        document(&ranking, &s.graph(), PLENTY, one),
        document(&ranking, &s.graph(), PLENTY, raw),
    );
    let state = plain["state"]["bytes"].as_u64().unwrap();
    assert_eq!(plain["state"], json(r#"{"bytes":9676,"per_node":true}"#));
    assert_eq!(copied["state"], plain["state"]);
    let copy = holder(&copied, "raw copy of the edges").unwrap();
    let buffers = holder(&plain, "read buffers");
    let memory = || "memory".to_owned();
    let last = (None, "disk".to_owned(), None);
    assert_eq!(
        steps(&plain),
        [
            (None, memory(), Some(state)),
            (None, memory(), buffers),
            last.clone()
        ]
    );
    assert_eq!(
        steps(&copied),
        [
            (None, memory(), Some(state)),
            (Some("searches".to_owned()), memory(), Some(copy)),
            (None, memory(), Some(0)),
            last.clone()
        ]
    );
    // Refused: the arithmetic names the copy, and the edges are in memory with it.
    let (plain, copied) = (
        document(&ranking, &s.graph(), 100, one),
        document(&ranking, &s.graph(), 100, raw),
    );
    let parts = |state: u64, with: Value| serde_json::json!({"state_bytes": state, "with": with});
    assert_eq!(cause(&plain)["parts"], parts(state, Value::Null));
    assert_eq!(cause(&copied)["parts"], parts(state + copy, "raw".into()));
    assert_eq!(
        (&cause(&plain)["on_disk"], &cause(&copied)["on_disk"]),
        (&true.into(), &false.into())
    );
    assert!(!cause(&plain)["beyond_machine"].as_bool().unwrap());
    // The refused plans are mapped: only the compressed lists are read from disk.
    assert_eq!(steps(&plain)[1].1, "edges from disk");
    assert_eq!(steps(&copied)[2].1, "memory");
    // A budget refusal names no operation; its document is the call's.
    assert!(plain["refusal"].get("operation").is_none());

    // A directed graph whose file holds its in-lists, and one whose run builds them.
    let (held, built) = (directed(300, 900, 7), directed(300, 900, 7));
    let built = Stored { inn: None, ..built };
    let (in_file, turned) = (
        document(&ranking, &held.graph(), PLENTY, one),
        document(&ranking, &built.graph(), PLENTY, one),
    );
    assert_eq!(turned["state"], in_file["state"]);
    let state = in_file["state"]["bytes"].as_u64().unwrap();
    let in_lists = holder(&turned, "edges turned around").unwrap();
    assert_eq!(steps(&in_file).len(), 3);
    assert_eq!(
        steps(&turned)[1],
        (Some("calls".to_owned()), memory(), Some(in_lists))
    );
    let refused = document(&ranking, &built.graph(), 100, one);
    assert_eq!(
        cause(&refused)["parts"],
        parts(state + in_lists, "in_lists".into())
    );
    assert_eq!(cause(&refused)["on_disk"], true);
    // A run that holds the projection of a directed graph has the edges in memory. The
    // state of the arithmetic is the kernel's and the representations its stage holds,
    // those that a stage before it built.
    let refused = document(&kcore(), &built.graph(), 100, one);
    assert_eq!(cause(&refused)["parts"]["with"], "projection");
    assert_eq!(cause(&refused)["on_disk"], false);
    let holders = refused["holders"].as_array().unwrap();
    let last = holders.last().unwrap()["stage"].clone();
    let before: Vec<&Value> = holders.iter().filter(|h| h["stage"] != last).collect();
    let apart = ["graph indexes", "memory outside the ledger"];
    let represented: u64 = holders
        .iter()
        .filter(|h| h["stage"] == last && !apart.contains(&h["name"].as_str().unwrap()))
        .filter(|h| before.iter().any(|b| b["name"] == h["name"]))
        .map(|h| h["most_bytes"].as_u64().unwrap())
        .sum();
    assert!(represented > 0);
    assert_eq!(
        cause(&refused)["parts"]["state_bytes"].as_u64(),
        Some(refused["state"]["bytes"].as_u64().unwrap() + represented)
    );

    // The advice forced on the phases, and the regime forced on the compressed lists.
    for (advice, name) in [
        (AccessHint::Sequential, "sequential"),
        (AccessHint::Random, "random"),
        (AccessHint::Normal, "normal"),
    ] {
        let force = Force {
            regime: Some(Regime::Mapped),
            advice: Some(advice),
            ..one
        };
        let doc = document(&ranking, &s.graph(), PLENTY, force);
        assert_eq!(doc["phases"][0]["advice"], name);
        assert_eq!(steps(&doc)[1].1, "edges from disk");
    }

    // A stream: the readers' buffers are their windows too, not a count of one size.
    let stream = Force {
        regime: Some(Regime::Streamed),
        ..one
    };
    let joining = declared::JOINING.call([]).unwrap();
    let streamed = document(&joining, &s.graph(), PLENTY, stream);
    assert_eq!(streamed["regime"]["name"], "streamed");
    assert!(streamed["regime"]["window_bytes"].as_u64().unwrap() > 0);
    assert!(holder(&streamed, "read buffers") > holder(&plain, "read buffers"));

    // Holders that grow with the entries and the threads: not per node, and the refusal
    // names the two largest.
    let grouping = declared::GROUPING.call([]).unwrap();
    let doc = document(&grouping, &s.graph(), 100, one);
    assert_eq!(doc["state"]["per_node"], false);
    let named: Vec<&str> = doc["refusal"]["cause"]["parts"]["holders"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["name"].as_str().unwrap())
        .collect();
    assert_eq!(named, ["group tables", "read buffers"]);
    let counting = counting::COUNTING.variants(0).remove(0);
    let doc = document(&counting, &s.graph(), PLENTY, one);
    assert_eq!(doc["state"], json(r#"{"bytes":28860,"per_node":false}"#));

    // An operation that this graph cannot run: its name, and what to set instead.
    let strong = everygraph_engine::operation("components", [("strong", "true")]).unwrap();
    let strong = strong.call([]).unwrap();
    let plan = planner::plan(&strong, &path(9).graph(), &m, &request(PLENTY, one)).unwrap();
    let refusal = plan.refusal().unwrap();
    assert_eq!(refusal.error, "Unsupported");
    let doc = json(&refusal.to_json());
    check_schema("error:1", &doc);
    assert_eq!(doc["operation"], "components");
    let [way] = &refusal.ways_forward[..] else {
        panic!("one way: {doc}");
    };
    assert!(matches!(way.change, planner::Change::Parameters(ref set) if !set.is_empty()));
    assert!(doc.to_string().contains(r#""strong":false"#), "{doc}");
}

/// A plan document says where each choice came from and what the call gave: the
/// parameters set away from their defaults, the origin of the threads, and a forced
/// regime as its reason; a regime chosen because the edges are more than the budget says
/// so with no figure; a mapped run keeps no edges in the budget; a run on the projection
/// reads the lists its file holds, and one whose holder has no bound and no checkpoint
/// runs. A plan on a raw copy builds no in-lists nor projection, and each worker holds
/// the readers its entry declares. A result is written beside a graph file only when its operation's
/// results are kept, and a run on a raw copy it decodes first reads the edges once, in
/// order, and its kernel reads none.
#[test]
fn the_plan_document_says_where_each_choice_came_from() {
    let s = path(300);
    let doc = |op: &Call, budget: u64, r: Request| {
        let plan = planner::plan(
            op,
            &s.graph(),
            &machine(),
            &Request {
                memory: Some((budget, Origin::Argument)),
                ..r
            },
        )
        .unwrap();
        let doc = json(&plan.to_json());
        check_schema("plan:1", &doc);
        (plan, doc)
    };
    let asked = |force: Force| Request {
        threads: Some((threads(2), Origin::Environment)),
        force,
        ..Request::default()
    };
    let mapped = Force {
        regime: Some(Regime::Mapped),
        ..Force::default()
    };
    let (searched, d) = doc(&search(5, None, "in"), PLENTY, asked(mapped));
    assert_eq!(d["given"], serde_json::json!(["source", "direction"]));
    assert_eq!(d["budget"]["threads_from"], "environment");
    assert_eq!(
        d["regime"]["because"],
        serde_json::json!({"code": "forced"})
    );
    // A search's result is not kept: nothing is written.
    assert!(!searched.stored());
    assert_eq!(
        d["output"],
        serde_json::json!({"path": null, "kind": "none"})
    );
    assert!(
        d["steps"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["where"] != "disk")
    );
    let weighed = |weight| pagerank("full").with("weight", weight).unwrap();
    let (_, d) = doc(&pagerank("full"), PLENTY, Request::default());
    assert_eq!(d["given"], serde_json::json!(["weight"]));
    assert_eq!(d["parameters"]["weight"], "pairs");
    // The weight of a call that a user makes without one.
    let user = weighed(Arg::Choice("edges"));
    let (ranked, d) = doc(&user, PLENTY, Request::default());
    assert_eq!(d["given"], serde_json::json!([]));
    assert_eq!(d["budget"]["threads_from"], "default");
    assert!(ranked.stored());
    assert_eq!(d["output"]["kind"], "result");
    assert_eq!(
        d["steps"].as_array().unwrap().last().unwrap()["where"],
        "disk"
    );
    // A mapped run's edges are resident only in the budget, not in a page cache the plan
    // counts on, even with no room beside its plan.
    let figure = Machine {
        memory: Some(SystemMemory::new(1 << 40, 1 << 40, None, None)),
        ..machine()
    };
    let at = |budget| {
        let plan = planner::plan(
            &pagerank("full"),
            &s.graph(),
            &figure,
            &request(budget, mapped),
        );
        plan.unwrap()
    };
    let tight = at(at(PLENTY).peak_bytes());
    assert!(tight.fits() && tight.regime() == Regime::Mapped);
    assert_eq!(json(&tight.to_json())["regime"]["resident"], "budget");
    // Refused, the edges are more than the budget.
    let (refused, d) = doc(&pagerank("full"), 100, Request::default());
    assert!(!refused.fits() && refused.regime() != Regime::InMemory);
    assert_eq!(d["regime"]["because"], serde_json::json!({"code": "ratio"}));

    // The raw copy is decoded in one pass in order; the kernel then reads no edges.
    let raw = Force {
        tier: Some(Tier::Raw),
        ..Force::default()
    };
    let (copied, d) = doc(&pagerank("full"), PLENTY, asked(raw));
    assert!(copied.builds(Representation::Raw));
    let phases = d["phases"].as_array().unwrap();
    assert_eq!(phases.len(), 2);
    assert_eq!(phases[0]["advice"], "sequential");
    let data = s.graph().data_bytes;
    let exact =
        |value| serde_json::json!({"value": value, "low": value, "high": value, "basis": "exact"});
    assert_eq!(phases[0]["bytes_read"], exact(data));
    assert_eq!(phases[1]["bytes_read"], exact(0));
    // A run on the projection reads the out-lists of the file, and its in-lists where
    // it holds them.
    let held = directed(300, 900, 7);
    let file =
        |s: &Stored| s.out.index.data_bytes() + s.inn.as_ref().map_or(0, |i| i.index.data_bytes());
    let mut bare = directed(300, 900, 7);
    bare.inn = None;
    for s in [&held, &bare] {
        let plan = planner::plan(
            &kcore(),
            &s.graph(),
            &machine(),
            &request(PLENTY, Force::default()),
        );
        let plan = plan.unwrap();
        assert!(plan.supply(Representation::Projection).is_some());
        assert_eq!(json(&plan.to_json())["regime"]["working_bytes"], file(s));
    }
    // A holder that takes what the budget leaves, with no checkpoint: the plan runs, and
    // its peak is what it counts, below what the run can reach.
    let plan = planner::plan(
        &strong(),
        &held.graph(),
        &machine(),
        &request(PLENTY, Force::default()),
    );
    let plan = plan.unwrap();
    assert!(plan.high_bytes() > Some(plan.peak_bytes()));
    assert!(plan.call().entry().checkpoint.is_none());
    assert_eq!(plan.band(), planner::Band::Run);
    let peak = &json(&plan.to_json())["estimate"]["peak_memory_bytes"];
    assert_eq!(peak["value"], plan.peak_bytes());
    // A raw copy reads neither the in-lists nor the projection: a plan on it, refused,
    // names no step that builds them.
    for s in [&held, &bare] {
        for op in [kcore(), search(0, None, "both"), pagerank("full")] {
            let raw = Force {
                tier: Some(Tier::Raw),
                ..Force::default()
            };
            let plan = planner::plan(&op, &s.graph(), &machine(), &request(PLENTY, raw));
            let d = json(&plan.unwrap().to_json());
            let steps = d["steps"].as_array().unwrap();
            assert!(
                steps
                    .iter()
                    .all(|s| s["how"]["code"] != "built" || s["memory_bytes"] != 0),
                "{}: {steps:?}",
                op.name()
            );
        }
    }
    // Each worker holds the readers its entry declares: two for communities, and two for
    // a search both ways, which reads the projection bottom-up.
    let readers = |op: &Call, g: &GraphFacts, force: Force| {
        let plan = planner::plan(op, g, &machine(), &request(PLENTY, force)).unwrap();
        let d = json(&plan.to_json());
        let holders = d["holders"].as_array().unwrap();
        let buffers = holders
            .iter()
            .rfind(|h| h["name"] == "read buffers")
            .unwrap();
        (
            buffers["count"].as_u64().unwrap(),
            plan.threads().get() as u64,
        )
    };
    let streamed = Force {
        regime: Some(Regime::Streamed),
        threads: Some(threads(8)),
        ..Force::default()
    };
    let (count, workers) = readers(
        &call("communities", vec![]),
        &path(200_001).graph(),
        streamed,
    );
    assert_eq!(count, 2 * workers);
    let four = Force {
        threads: Some(threads(4)),
        ..Force::default()
    };
    let wide = directed(30_000, 200_000, 3);
    let (count, workers) = readers(&search(0, None, "both"), &wide.graph(), four);
    assert_eq!(count, 2 * workers);
    // In-lists a run builds are read with the advice of its phase.
    let mut built = directed(300, 900, 7);
    built.inn = None;
    let plan = planner::plan(
        &pagerank("full"),
        &built.graph(),
        &machine(),
        &request(PLENTY, Force::default()),
    )
    .unwrap();
    let d = json(&plan.to_json());
    let phases = d["phases"].as_array().unwrap();
    assert_eq!(phases[0]["name"], "transposing");
    assert_eq!(phases[0]["advice"], phases[1]["advice"]);
    assert_eq!(phases[0]["bytes_read"], exact(2 * built.graph().data_bytes));
}
