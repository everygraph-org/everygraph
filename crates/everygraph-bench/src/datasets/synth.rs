// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Deterministic graphs generated locally: tiny ones for unit tests, larger ones for the
//! synthetic families of the validation matrix. Their output is pinned by SHA-256 in the
//! registry like any downloaded file, so a change to a generator shows up as a checksum
//! failure rather than as silently different inputs. Only integer arithmetic is used, so
//! the bytes are the same on every platform.
//!
//! Output format: two `#` comment lines, then one undirected edge per line as
//! `u<TAB>v`, nodes numbered from 0 — the layout of a SNAP edge list. The weighted
//! generator adds a third column, `u<TAB>v<TAB>w`, with `w >= 1`. Every generator but
//! R-MAT and the planted groups writes `u < v` and no pair twice.

use std::collections::HashSet;
use std::io::{self, Write};

use serde::Deserialize;

/// A deterministic generator of an undirected graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Generator {
    /// `0 - 1 - … - (n-1)`.
    Path {
        /// Number of nodes.
        n: u32,
    },
    /// A path closed into a ring (needs `n >= 3`).
    Cycle {
        /// Number of nodes.
        n: u32,
    },
    /// Node 0 joined to every other node.
    Star {
        /// Number of nodes, centre included.
        n: u32,
    },
    /// Every pair of nodes joined.
    Complete {
        /// Number of nodes.
        n: u32,
    },
    /// A `rows × cols` grid with 4-neighbourhoods; node `r * cols + c`.
    Grid {
        /// Number of rows.
        rows: u32,
        /// Number of columns.
        cols: u32,
    },
    /// Two cliques of `k` nodes joined by the single edge `(k-1, k)`: a graph with two
    /// obvious communities.
    Barbell {
        /// Size of each clique.
        k: u32,
    },
    /// `m` distinct edges drawn uniformly among `n` nodes without self-loops (G(n, m)),
    /// from a `SplitMix64` stream seeded with `seed`.
    Gnm {
        /// Number of nodes.
        n: u32,
        /// Number of edges; at most `n (n - 1) / 2`.
        m: u64,
        /// Seed of the random stream.
        seed: u64,
    },
    /// G(n, m) as in [`Generator::Gnm`], each edge with a positive integer weight drawn
    /// uniformly from `1..=max_weight` from the same stream. Lines are `u<TAB>v<TAB>w`.
    WeightedGnm {
        /// Number of nodes.
        n: u32,
        /// Number of edges; at most `n (n - 1) / 2`.
        m: u64,
        /// Largest weight; at least 1.
        max_weight: u32,
        /// Seed of the random stream.
        seed: u64,
    },
    /// A random bipartite graph: `m` distinct edges between the `left` nodes
    /// `0..left` and the `right` nodes `left..left + right`, drawn uniformly. Lines are
    /// `u<TAB>v` with `u` on the left.
    Bipartite {
        /// Nodes on the left side.
        left: u32,
        /// Nodes on the right side.
        right: u32,
        /// Number of edges; at most `left * right`.
        m: u64,
        /// Seed of the random stream.
        seed: u64,
    },
    /// R-MAT (Chakrabarti, Zhan, Faloutsos 2004) as in the Graph500 reference generator,
    /// without its per-level noise: `edge_factor * 2^scale` rows, each placed by `scale`
    /// choices of a quadrant with probabilities `a`, `b`, `c` and `1000 - a - b - c`
    /// thousandths. Rows may repeat and may be self-loops, as in Graph500. Node ids are
    /// scrambled by a bijection of `0..2^scale`, so id order carries no locality.
    /// Graph500 uses `a = 570, b = c = 190`; `a = b = c = 250` gives uniform random rows.
    Rmat {
        /// `log2` of the number of node ids.
        scale: u32,
        /// Rows per node id.
        edge_factor: u32,
        /// Probability of the top-left quadrant, in thousandths.
        a: u32,
        /// Probability of the top-right quadrant, in thousandths.
        b: u32,
        /// Probability of the bottom-left quadrant, in thousandths.
        c: u32,
        /// Seed of the random stream.
        seed: u64,
    },
    /// Many small components and no giant one. Component sizes follow a Pareto law
    /// (minimum 2, exponent 1.5) capped at `max_component`, drawn until the `2^scale`
    /// nodes are used up (the last component takes what is left). Each component is a
    /// random recursive tree plus `size / 2` more distinct pairs inside it, fewer when it
    /// is too small to hold them. Node ids are scrambled as in [`Generator::Rmat`].
    Forest {
        /// `log2` of the number of nodes.
        scale: u32,
        /// Largest component; at least 2.
        max_component: u32,
        /// Seed of the random stream.
        seed: u64,
    },
    /// Planted groups: `edge_factor * 2^scale` rows, each from a uniform node to a uniform
    /// node of its own group with probability `inside` thousandths, else to one of the whole
    /// graph. A group is `group` nodes with neighbouring ids. Rows may repeat and may be
    /// self-loops.
    Groups {
        /// `log2` of the number of nodes.
        scale: u32,
        /// Rows per node.
        edge_factor: u32,
        /// Nodes of a group; the size of the graph is a multiple of it.
        group: u32,
        /// Probability that a row stays in its group, in thousandths.
        inside: u32,
        /// Seed of the random stream.
        seed: u64,
    },
}

impl Generator {
    /// Number of nodes of the generated graph.
    #[must_use]
    pub fn nodes(self) -> u64 {
        match self {
            Generator::Path { n }
            | Generator::Cycle { n }
            | Generator::Star { n }
            | Generator::Complete { n }
            | Generator::Gnm { n, .. }
            | Generator::WeightedGnm { n, .. } => u64::from(n),
            Generator::Grid { rows, cols } => u64::from(rows) * u64::from(cols),
            Generator::Barbell { k } => 2 * u64::from(k),
            Generator::Bipartite { left, right, .. } => u64::from(left) + u64::from(right),
            Generator::Rmat { scale, .. }
            | Generator::Forest { scale, .. }
            | Generator::Groups { scale, .. } => 1 << scale,
        }
    }

    /// Number of edges of the generated graph.
    #[must_use]
    pub fn edges(self) -> u64 {
        let pairs = |n: u64| n * n.saturating_sub(1) / 2;
        match self {
            Generator::Path { n } | Generator::Star { n } => u64::from(n.saturating_sub(1)),
            Generator::Cycle { n } => u64::from(n),
            Generator::Complete { n } => pairs(u64::from(n)),
            Generator::Grid { rows, cols } => {
                let (r, c) = (u64::from(rows), u64::from(cols));
                r * c.saturating_sub(1) + c * r.saturating_sub(1)
            }
            Generator::Barbell { k } => 2 * pairs(u64::from(k)) + 1,
            Generator::Gnm { m, .. }
            | Generator::WeightedGnm { m, .. }
            | Generator::Bipartite { m, .. } => m,
            Generator::Rmat {
                scale, edge_factor, ..
            }
            | Generator::Groups {
                scale, edge_factor, ..
            } => u64::from(edge_factor) << scale,
            Generator::Forest {
                scale,
                max_component,
                seed,
            } => component_sizes(scale, max_component, seed)
                .map(|s| s - 1 + extra_pairs(s))
                .sum(),
        }
    }

    /// The generator and its parameters as written in the registry, for example
    /// `grid rows=30 cols=30`. Part of the pinned output, so spelled out here rather
    /// than left to `Debug`.
    #[must_use]
    pub fn describe(self) -> String {
        match self {
            Generator::Path { n } => format!("path n={n}"),
            Generator::Cycle { n } => format!("cycle n={n}"),
            Generator::Star { n } => format!("star n={n}"),
            Generator::Complete { n } => format!("complete n={n}"),
            Generator::Grid { rows, cols } => format!("grid rows={rows} cols={cols}"),
            Generator::Barbell { k } => format!("barbell k={k}"),
            Generator::Gnm { n, m, seed } => format!("gnm n={n} m={m} seed={seed}"),
            Generator::WeightedGnm {
                n,
                m,
                max_weight,
                seed,
            } => format!("weighted-gnm n={n} m={m} max_weight={max_weight} seed={seed}"),
            Generator::Bipartite {
                left,
                right,
                m,
                seed,
            } => format!("bipartite left={left} right={right} m={m} seed={seed}"),
            Generator::Rmat {
                scale,
                edge_factor,
                a,
                b,
                c,
                seed,
            } => format!(
                "rmat scale={scale} edge_factor={edge_factor} a={a} b={b} c={c} seed={seed}"
            ),
            Generator::Forest {
                scale,
                max_component,
                seed,
            } => format!("forest scale={scale} max_component={max_component} seed={seed}"),
            Generator::Groups {
                scale,
                edge_factor,
                group,
                inside,
                seed,
            } => format!(
                "groups scale={scale} edge_factor={edge_factor} group={group} inside={inside} seed={seed}"
            ),
        }
    }

    /// Writes the edge list.
    ///
    /// # Errors
    /// If the parameters describe no valid graph (a cycle of fewer than 3 nodes, more
    /// G(n, m) edges than node pairs, node ids beyond `u32`, R-MAT probabilities above
    /// 1000), or writing fails.
    pub fn write(self, out: &mut dyn Write) -> io::Result<()> {
        writeln!(out, "# everygraph synthetic graph: {}", self.describe())?;
        writeln!(out, "# nodes {} edges {}", self.nodes(), self.edges())?;
        let mut edge = |u: u32, v: u32| writeln!(out, "{}\t{}", u.min(v), u.max(v));
        match self {
            Generator::Path { n } => {
                for v in 1..n {
                    edge(v - 1, v)?;
                }
            }
            Generator::Cycle { n } => {
                if n < 3 {
                    return Err(invalid("a cycle needs at least 3 nodes"));
                }
                for v in 1..n {
                    edge(v - 1, v)?;
                }
                edge(0, n - 1)?;
            }
            Generator::Star { n } => {
                for v in 1..n {
                    edge(0, v)?;
                }
            }
            Generator::Complete { n } => clique(0, n, &mut edge)?,
            Generator::Grid { rows, cols } => {
                if u64::from(rows) * u64::from(cols) > u64::from(u32::MAX) {
                    return Err(invalid("grid too large for u32 node ids"));
                }
                for r in 0..rows {
                    for c in 0..cols {
                        let v = r * cols + c;
                        if c + 1 < cols {
                            edge(v, v + 1)?;
                        }
                        if r + 1 < rows {
                            edge(v, v + cols)?;
                        }
                    }
                }
            }
            Generator::Barbell { k } => {
                let end = k
                    .checked_mul(2)
                    .ok_or_else(|| invalid("barbell too large for u32 node ids"))?;
                clique(0, k, &mut edge)?;
                clique(k, end, &mut edge)?;
                if k > 0 {
                    edge(k - 1, k)?;
                }
            }
            Generator::Gnm { n, m, seed } => {
                if m > (Generator::Complete { n }).edges() {
                    return Err(invalid("more G(n, m) edges than node pairs"));
                }
                let mut rng = SplitMix64(seed);
                let mut seen = HashSet::new();
                while u64::try_from(seen.len()).unwrap_or(u64::MAX) < m {
                    let (u, v) = (rng.below(n), rng.below(n));
                    if u != v && seen.insert((u.min(v), u.max(v))) {
                        edge(u, v)?;
                    }
                }
            }
            Generator::WeightedGnm {
                n,
                m,
                max_weight,
                seed,
            } => {
                if m > (Generator::Complete { n }).edges() {
                    return Err(invalid("more G(n, m) edges than node pairs"));
                }
                if max_weight == 0 {
                    return Err(invalid("weights start at 1: max_weight must be at least 1"));
                }
                let mut rng = SplitMix64(seed);
                let mut seen = HashSet::new();
                while u64::try_from(seen.len()).unwrap_or(u64::MAX) < m {
                    let (u, v) = (rng.below(n), rng.below(n));
                    if u != v && seen.insert((u.min(v), u.max(v))) {
                        let w = rng.below(max_weight) + 1;
                        writeln!(out, "{}\t{}\t{w}", u.min(v), u.max(v))?;
                    }
                }
            }
            Generator::Bipartite {
                left,
                right,
                m,
                seed,
            } => {
                if left.checked_add(right).is_none() {
                    return Err(invalid("bipartite graph too large for u32 node ids"));
                }
                if m > u64::from(left) * u64::from(right) {
                    return Err(invalid("more bipartite edges than left-right pairs"));
                }
                let mut rng = SplitMix64(seed);
                let mut seen = HashSet::new();
                while u64::try_from(seen.len()).unwrap_or(u64::MAX) < m {
                    let (u, v) = (rng.below(left), left + rng.below(right));
                    if seen.insert((u, v)) {
                        edge(u, v)?;
                    }
                }
            }
            Generator::Rmat {
                scale,
                edge_factor,
                a,
                b,
                c,
                seed,
            } => {
                if scale > 32 || a + b + c > 1000 {
                    return Err(invalid(
                        "R-MAT needs scale <= 32 and a + b + c <= 1000 thousandths",
                    ));
                }
                // Thresholds on a uniform u64 for the first three quadrants.
                let cut = |t: u32| u64::try_from((u128::from(t) << 64) / 1000).unwrap_or(u64::MAX);
                let (ta, tb, tc) = (cut(a), cut(a + b), cut(a + b + c));
                let scramble = Scramble::new(scale, seed);
                let mut rng = SplitMix64(seed);
                for _ in 0..u64::from(edge_factor) << scale {
                    let (mut u, mut v) = (0u64, 0u64);
                    for _ in 0..scale {
                        let x = rng.next();
                        let (du, dv) = if x < ta {
                            (0, 0)
                        } else if x < tb {
                            (0, 1)
                        } else if x < tc {
                            (1, 0)
                        } else {
                            (1, 1)
                        };
                        u = u << 1 | du;
                        v = v << 1 | dv;
                    }
                    writeln!(out, "{}\t{}", scramble.apply(u), scramble.apply(v))?;
                }
            }
            Generator::Forest {
                scale,
                max_component,
                seed,
            } => {
                if scale > 32 || max_component < 2 {
                    return Err(invalid("a forest needs scale <= 32 and max_component >= 2"));
                }
                let scramble = Scramble::new(scale, seed);
                let mut rng = SplitMix64(seed ^ TREE_STREAM);
                let mut first = 0u64;
                for size in component_sizes(scale, max_component, seed) {
                    let mut seen = HashSet::new();
                    let mut pair = |i: u64, j: u64, out: &mut dyn Write| -> io::Result<bool> {
                        if !seen.insert((i.min(j), i.max(j))) {
                            return Ok(false);
                        }
                        let (u, v) = (scramble.apply(first + i), scramble.apply(first + j));
                        writeln!(out, "{}\t{}", u.min(v), u.max(v))?;
                        Ok(true)
                    };
                    for i in 1..size {
                        pair(rng.below64(i), i, out)?;
                    }
                    let mut extra = extra_pairs(size);
                    while extra > 0 {
                        let (i, j) = (rng.below64(size), rng.below64(size));
                        if i != j && pair(i, j, out)? {
                            extra -= 1;
                        }
                    }
                    first += size;
                }
            }
            Generator::Groups {
                scale,
                edge_factor,
                group,
                inside,
                seed,
            } => {
                let n = 1u64.checked_shl(scale).unwrap_or(0);
                let group = u64::from(group);
                if scale > 32 || group == 0 || !n.is_multiple_of(group) || inside > 1000 {
                    return Err(invalid(
                        "groups need scale <= 32, a size that divides 2^scale and inside <= 1000 thousandths",
                    ));
                }
                let mut rng = SplitMix64(seed);
                for _ in 0..u64::from(edge_factor) << scale {
                    let u = rng.below64(n);
                    let v = if rng.below(1000) < inside {
                        u / group * group + rng.below64(group)
                    } else {
                        rng.below64(n)
                    };
                    writeln!(out, "{u}\t{v}")?;
                }
            }
        }
        Ok(())
    }
}

/// Separates the stream of a forest's trees from the stream of its component sizes.
const TREE_STREAM: u64 = 0x5EED_7EE5;

/// The component sizes of [`Generator::Forest`], from their own random stream so that
/// [`Generator::edges`] can replay them without drawing the trees.
fn component_sizes(scale: u32, max_component: u32, seed: u64) -> impl Iterator<Item = u64> {
    let mut rng = SplitMix64(seed);
    let mut left = 1u64 << scale.min(32);
    let cap = u64::from(max_component.max(2));
    std::iter::from_fn(move || {
        if left == 0 {
            return None;
        }
        let size = pareto_size(rng.next(), cap).min(left);
        left -= size;
        Some(size)
    })
}

/// The largest `s` in `2..=cap` with `P(size >= s) = (2 / s)^1.5 >= u`, for `u` taken
/// from the top 32 bits of `x` and kept above 0. In integers: `s^3 * u^2 <= 8`, with
/// `u = y / 2^32`, is `s^3 * y^2 <= 2^67`.
fn pareto_size(x: u64, cap: u64) -> u64 {
    let y = u128::from((x >> 32) + 1);
    let fits = |s: u64| {
        u128::from(s)
            .checked_pow(3)
            .and_then(|c| c.checked_mul(y * y))
            .is_some_and(|p| p <= 1u128 << 67)
    };
    let (mut lo, mut hi) = (2, cap);
    while lo < hi {
        let mid = lo + (hi - lo).div_ceil(2);
        if fits(mid) {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    lo
}

/// The pairs a forest component of `size` nodes holds beyond its tree.
fn extra_pairs(size: u64) -> u64 {
    let pairs = size * size.saturating_sub(1) / 2;
    (size / 2).min(pairs - size.saturating_sub(1))
}

/// A bijection of `0..2^scale`: two rounds of an odd multiplier and an addition modulo
/// `2^scale`, each followed by a right xor-shift, which mixes the high bits into the low
/// ones (a multiplication alone leaves bit 0 in place).
struct Scramble {
    mask: u64,
    shift: u32,
    keys: [(u64, u64); 2],
}

impl Scramble {
    fn new(scale: u32, seed: u64) -> Self {
        let mut rng = SplitMix64(seed ^ 0x5C4A_3B1E);
        let keys = [(rng.next() | 1, rng.next()), (rng.next() | 1, rng.next())];
        Scramble {
            mask: if scale >= 64 {
                u64::MAX
            } else {
                (1 << scale) - 1
            },
            shift: scale.div_ceil(2).max(1),
            keys,
        }
    }

    fn apply(&self, mut x: u64) -> u64 {
        for (mul, add) in self.keys {
            x = x.wrapping_mul(mul).wrapping_add(add) & self.mask;
            x ^= x >> self.shift;
        }
        x
    }
}

fn clique(
    start: u32,
    end: u32,
    edge: &mut impl FnMut(u32, u32) -> io::Result<()>,
) -> io::Result<()> {
    for u in start..end {
        for v in u + 1..end {
            edge(u, v)?;
        }
    }
    Ok(())
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

/// `SplitMix64` (Steele, Lea, Flood 2014): tiny, fixed forever, good enough for test
/// graphs. Not `rand`, whose streams may change between releases.
struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A value in `0..n` (the modulo bias is irrelevant at test sizes). `n > 0`.
    fn below(&mut self, n: u32) -> u32 {
        u32::try_from(self.next() % u64::from(n.max(1))).unwrap_or(0)
    }

    /// [`SplitMix64::below`] for a `u64` bound.
    fn below64(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn generate(g: Generator) -> String {
        let mut out = Vec::new();
        g.write(&mut out).expect("generates");
        String::from_utf8(out).expect("utf-8")
    }

    fn edges(text: &str) -> Vec<(u32, u32)> {
        text.lines()
            .filter(|l| !l.starts_with('#'))
            .map(|l| {
                let mut f = l.split('\t');
                let u = f.next().expect("u").parse().expect("u");
                let v = f.next().expect("v").parse().expect("v");
                (u, v)
            })
            .collect()
    }

    const WEIGHTED: Generator = Generator::WeightedGnm {
        n: 50,
        m: 200,
        max_weight: 9,
        seed: 3,
    };
    const BIPARTITE: Generator = Generator::Bipartite {
        left: 20,
        right: 30,
        m: 300,
        seed: 5,
    };

    /// R-MAT on 256 ids with 2048 rows.
    const fn rmat(a: u32, b: u32, c: u32, seed: u64) -> Generator {
        Generator::Rmat {
            scale: 8,
            edge_factor: 8,
            a,
            b,
            c,
            seed,
        }
    }
    const RMAT: Generator = rmat(570, 190, 190, 1);
    const FOREST: Generator = Generator::Forest {
        scale: 10,
        max_component: 40,
        seed: 2,
    };

    /// 32 groups of 32 nodes, 9 rows of 10 inside a group.
    const GROUPS: Generator = Generator::Groups {
        scale: 10,
        edge_factor: 8,
        group: 32,
        inside: 900,
        seed: 3,
    };

    const ALL: [Generator; 10] = [
        Generator::Path { n: 10 },
        Generator::Cycle { n: 10 },
        Generator::Star { n: 10 },
        Generator::Complete { n: 10 },
        Generator::Grid { rows: 4, cols: 5 },
        Generator::Barbell { k: 5 },
        Generator::Gnm {
            n: 50,
            m: 200,
            seed: 7,
        },
        WEIGHTED,
        BIPARTITE,
        FOREST,
    ];

    /// Union-find roots over the nodes of `g`.
    fn components(g: Generator, e: &[(u32, u32)]) -> Vec<usize> {
        fn root(p: &mut [usize], mut x: usize) -> usize {
            while p[x] != x {
                p[x] = p[p[x]];
                x = p[x];
            }
            x
        }
        let n = usize::try_from(g.nodes()).expect("fits");
        let mut p: Vec<usize> = (0..n).collect();
        for &(u, v) in e {
            let (ru, rv) = (root(&mut p, u as usize), root(&mut p, v as usize));
            p[ru] = rv;
        }
        (0..n).map(|x| root(&mut p, x)).collect()
    }

    #[test]
    fn rmat_writes_its_rows_and_its_skew_shows_in_the_degrees() {
        let degrees = |g: Generator| {
            let mut d = vec![0u32; 256];
            let e = edges(&generate(g));
            assert_eq!(u64::try_from(e.len()).expect("fits"), g.edges());
            for (u, v) in e {
                d[u as usize] += 1;
                d[v as usize] += 1;
            }
            d.into_iter().max().expect("nodes")
        };
        let uniform = rmat(250, 250, 250, 1);
        // 4096 endpoints over 256 ids: about 16 each when uniform; Graph500's skew
        // gives hubs several times that.
        assert!(degrees(uniform) < 40, "{}", degrees(uniform));
        assert!(degrees(RMAT) > 100, "{}", degrees(RMAT));
    }

    #[test]
    fn groups_keep_the_share_of_their_rows_that_was_asked() {
        let e = edges(&generate(GROUPS));
        assert_eq!(u64::try_from(e.len()).expect("fits"), GROUPS.edges());
        assert!(e.iter().all(|&(u, v)| u < 1024 && v < 1024));
        let inside = e.iter().filter(|(u, v)| u / 32 == v / 32).count();
        // 900 thousandths, and one in 32 of the others by chance.
        let share = inside as f64 / e.len() as f64;
        assert!((share - 0.903).abs() < 0.01, "{share}");
        assert!(e.iter().any(|(u, v)| u > v), "rows of both directions");
    }

    #[test]
    fn scramble_is_a_bijection() {
        for scale in [0, 1, 5, 12] {
            let s = Scramble::new(scale, 9);
            let image: HashSet<u64> = (0..1u64 << scale).map(|x| s.apply(x)).collect();
            assert_eq!(image.len(), 1 << scale);
            assert!(image.iter().all(|&x| x < 1 << scale));
        }
    }

    #[test]
    fn forest_components_are_connected_and_capped() {
        let e = edges(&generate(FOREST));
        let roots = components(FOREST, &e);
        let mut sizes = std::collections::HashMap::new();
        for r in roots {
            *sizes.entry(r).or_insert(0u64) += 1;
        }
        let expected: Vec<u64> = component_sizes(10, 40, 2).collect();
        assert_eq!(sizes.len(), expected.len());
        let mut got: Vec<u64> = sizes.into_values().collect();
        let mut want = expected.clone();
        got.sort_unstable();
        want.sort_unstable();
        assert_eq!(got, want, "each drawn component is one connected component");
        assert!(want.iter().all(|&s| s <= 40) && want.contains(&2));
        assert_eq!(want.iter().sum::<u64>(), 1024);
    }

    #[test]
    fn pareto_sizes_follow_their_tail() {
        // P(size >= s) = (2 / s)^1.5: 1, 0.354, 0.125 for s = 2, 4, 8.
        let mut rng = SplitMix64(3);
        let draws: Vec<u64> = (0..100_000)
            .map(|_| pareto_size(rng.next(), 1 << 20))
            .collect();
        let share = |s: u64| draws.iter().filter(|&&d| d >= s).count() as f64 / 1e5;
        assert!((share(2) - 1.0).abs() < 1e-9);
        assert!((share(4) - 0.354).abs() < 0.01, "{}", share(4));
        assert!((share(8) - 0.125).abs() < 0.01, "{}", share(8));
        assert_eq!(pareto_size(u64::MAX, 1 << 20), 2);
        assert_eq!(pareto_size(0, 7), 7);
    }

    #[test]
    fn weights_are_positive_integers_in_range() {
        let text = generate(WEIGHTED);
        let weights: Vec<u32> = text
            .lines()
            .filter(|l| !l.starts_with('#'))
            .map(|l| l.split('\t').nth(2).expect("weight").parse().expect("int"))
            .collect();
        assert_eq!(weights.len(), 200);
        assert!(weights.iter().all(|w| (1..=9).contains(w)), "{weights:?}");
        assert!(
            weights.contains(&1) && weights.contains(&9),
            "both ends drawn"
        );
    }

    #[test]
    fn bipartite_edges_join_the_two_sides() {
        for (u, v) in edges(&generate(BIPARTITE)) {
            assert!(u < 20 && (20..50).contains(&v), "{u} {v}");
        }
    }

    #[test]
    fn each_generator_writes_the_edge_count_it_announces_without_loops_or_duplicates() {
        for g in ALL {
            let e = edges(&generate(g));
            assert_eq!(u64::try_from(e.len()).expect("fits"), g.edges(), "{g:?}");
            let distinct: HashSet<_> = e.iter().copied().collect();
            assert_eq!(distinct.len(), e.len(), "{g:?} repeats an edge");
            for (u, v) in e {
                assert!(u < v, "{g:?}: {u} {v}");
                assert!(u64::from(v) < g.nodes(), "{g:?}: node {v}");
            }
        }
    }

    #[test]
    fn generators_are_deterministic() {
        for g in ALL {
            assert_eq!(generate(g), generate(g));
        }
        let other = Generator::Gnm {
            n: 50,
            m: 200,
            seed: 8,
        };
        assert_ne!(generate(ALL[6]), generate(other));
        assert_eq!(generate(RMAT), generate(RMAT));
        assert_ne!(generate(RMAT), generate(rmat(570, 190, 190, 2)));
    }

    #[test]
    fn splitmix64_matches_its_reference_values() {
        // First outputs of the reference C implementation
        // (https://prng.di.unimi.it/splitmix64.c) for seeds 0 and 1234567.
        let mut r = SplitMix64(0);
        assert_eq!(r.next(), 0xE220_A839_7B1D_CDAF);
        assert_eq!(r.next(), 0x6E78_9E6A_A1B9_65F4);
        let mut r = SplitMix64(1_234_567);
        assert_eq!(r.next(), 6_457_827_717_110_365_317);
        assert_eq!(r.next(), 3_203_168_211_198_807_973);
    }

    #[test]
    fn impossible_parameters_are_errors() {
        let mut sink = Vec::new();
        assert!(Generator::Cycle { n: 2 }.write(&mut sink).is_err());
        assert!(
            Generator::Gnm {
                n: 4,
                m: 7,
                seed: 0
            }
            .write(&mut sink)
            .is_err()
        );
        let zero_weight = Generator::WeightedGnm {
            n: 10,
            m: 5,
            max_weight: 0,
            seed: 0,
        };
        assert!(zero_weight.write(&mut sink).is_err());
        let too_many = Generator::Bipartite {
            left: 2,
            right: 3,
            m: 7,
            seed: 0,
        };
        assert!(too_many.write(&mut sink).is_err());
        let heavy = rmat(900, 190, 190, 1);
        assert!(heavy.write(&mut sink).is_err());
        let tiny = Generator::Forest {
            scale: 10,
            max_component: 1,
            seed: 2,
        };
        assert!(tiny.write(&mut sink).is_err());
        let uneven = Generator::Groups {
            scale: 4,
            edge_factor: 1,
            group: 3,
            inside: 900,
            seed: 3,
        };
        assert!(uneven.write(&mut sink).is_err());
    }
}
