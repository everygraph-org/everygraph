
#[test]
fn zz_crossings() {
    let of = |name: &str, graph: (u32, Pairs), seed: u64| {
        let mut o = MapOptions::default();
        o.leiden.seed = seed;
        let map = Map::with(name, graph, &o);
        (map.crossings(), map.read.parent.len())
    };
    let line = |name: &str, graphs: &dyn Fn(u32) -> (u32, Pairs), sizes: Vec<u32>| {
        for seed in 0..6 {
            let (mut all, mut some, mut regions, mut worst) = (0, 0, 0, 0);
            for &k in &sizes {
                let (c, r) = of(name, graphs(k), seed);
                all += c;
                some += u32::from(c > 0);
                worst = worst.max(c);
                regions += r;
            }
            eprintln!("ROW {name} seed {seed}: {some} of {} with crossings, {all} in all, worst {worst}, {regions} regions", sizes.len());
        }
    };
    let path = |n: u32| (n, (1..n).map(|v| (v - 1, v)).collect::<Pairs>());
    let cycle = |n: u32| (n, (1..n).map(|v| (v - 1, v)).chain([(n - 1, 0)]).collect::<Pairs>());
    line("grid", &grid, (12..=45).collect());
    line("caterpillar", &|k| caterpillar(k, 3), (15..=60).step_by(3).collect());
    line("path", &path, (50..=2000).step_by(150).collect());
    line("cycle", &cycle, (50..=2000).step_by(150).collect());
}
