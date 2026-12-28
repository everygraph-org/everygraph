# Datasets

The graphs that Everygraph's benchmarks, quality gates and tests run on, registered by
name in [`datasets.toml`](datasets.toml) with where to get them, their size, SHA-256,
counts and terms of use.

**No dataset is redistributed in this repository.** Each entry points at the source that
publishes it; `everygraph-bench fetch` downloads it from there onto your machine. The
synthetic graphs are generated locally and are not data from anyone.

## Getting them

```sh
cargo build --release -p everygraph-bench
B=target/release/everygraph-bench

$B list                      # what is registered, and what is on disk and verified
$B fetch tier1               # the CI set: about 78 MB, plus the generated graphs
$B fetch com-livejournal     # one dataset by name
$B fetch tier2               # tiers 1 and 2: about 58 GB to download (mostly OpenAlex, Friendster, WDC and Twitter) and 1 GB generated
$B verify tier1              # re-read the files and check them again
$B path roadnet-ca           # where the files of a dataset are
```

- **Data root.** `--data DIR`, else `$EVERYGRAPH_DATA`, else `./data` in the working
  directory (ignored by git, so a fetch from the repository root never adds data to the
  repository). Files go to `<root>/<dataset>/<file>`.
- **Tiers.** 1 = continuous integration (small; every family that CI needs);
  2 = workstation; 3 = server, optional. `tierN` selects that tier and the ones below.
- **Generated graphs** are written by `fetch` from their generator and seed
  (`crates/everygraph-bench/src/datasets/synth.rs`) and checked against the pinned
  SHA-256 like a download. Tier 3 holds two of 1.4 and 9.3 GB.
- **Download.** Several ranged connections per file (`--connections`, default 8: SNAP
  serves about 0.7 MB/s per connection), resumed after an interruption from where each
  range stopped, checked against the size and SHA-256 in the registry (and against the MD5
  the source publishes, where it does), and moved into place only when it matches. A
  failed check deletes the download. A server that ignores `Range` gets one plain
  stream, refused up front if its declared length is wrong and cut one byte past the
  expected size. Placed files are made read-only.
- **A file that no longer matches** (the registry pinned a new version, or the file was
  edited) stops `fetch` with the path to delete; `fetch --replace` deletes it and fetches
  it again.
- **Local copies.** `--from-dir DIR` copies a file of the same name from `DIR` instead of
  downloading it, then checks it like a download. It is a copy, never a hard link, so
  the data root shares no inode with `DIR`; on file systems that support it the copy
  shares extents (a reflink, through `copy_file_range`). `DIR` is only read.
- **Unpinned files.** Tier 3 may hold files nobody has downloaded yet, so the registry
  has no SHA-256 for them. `fetch` refuses them unless given `--allow-unpinned`, and then
  reports the checksum to record in `datasets.toml`.

## Terms of use

Read the terms of each dataset before you use it; the table links them, and the sections
below quote them. The registry records what the source says, not legal advice.

The rule is: **the terms allow use by anyone.** A dataset whose terms meet it is marked
`open`. A dataset whose source states no terms is marked `local only`: each user
downloads it from the source for their own measurements, nothing derived from it is
published as data, and CI does not download it. The registry refuses an entry whose
licence is unverified and that is not `local only`.

- **Open:** dblp (CC0), Wikimedia clickstream (CC0), OpenAlex (CC0), the 9th DIMACS
  challenge road graphs (U.S. Census TIGER/Line data, public domain), `europe-osm` and
  `osm-italy-2026-01` (OpenStreetMap data, CC BY-SA 2.0 or ODbL: both allow use with
  attribution and share-alike), `sx-stackoverflow` (derived from the Stack Exchange Data
  Dump, CC BY-SA 4.0), and every generated graph.
- **Local only:** SNAP and LAW state no licence and ask to be cited or acknowledged; LDBC
  states none for its data sets. Absence of terms is not a licence. `wdc-host-2012` falls
  under the Common Crawl terms of use: a licence to use that cannot be passed on.
- MovieLens is not registered: its terms allow research use only, with no
  redistribution.

Fields that could not be checked against the source are listed as "not verified" in each
section and marked † in the table.

## Converting formats `everygraph ingest` does not read

`everygraph ingest` reads text edge lists. [`to_edge_list.py`](to_edge_list.py) turns the
other formats of the registry into one, on standard output: `dimacs-gr` (the DIMACS road
graphs, with their weights), `mtx` (`europe-osm`, a SuiteSparse Matrix Market archive),
`dblp` (the author-paper graph), `osm-pbf` (an OpenStreetMap extract: its roads, with
their lengths) and `openalex` (a directory of OpenAlex works: their citations).
Run it with `python3 -I`; it uses the standard library only. The LAW graphs (BVGraph) need a WebGraph reader (issue #720).

## Adding a dataset

Add an entry to `datasets.toml` (the header comment lists the fields), fetch it once with
`--allow-unpinned` against a registry where it is tier 3 to learn its SHA-256, pin it, and
regenerate the tables below with
`everygraph-bench list --write-readme datasets/README.md`. A test fails if this file and
the registry disagree, and another if a family loses its last dataset.

## The graphs of the validation matrix

Every family of the validation matrix (ADR 0030; `docs/research/review-2026-12/REPORT.md`
§ 8.1) has registered graphs at the sizes the questions need: tiny ones in tier 1 for CI,
medium ones in tier 2 for A/B runs during development, and large ones (10^9 edges, or
tens of millions of components) only for questions about scale.

Each graph below was ingested by `everygraph ingest` under
`systemd-run --user --scope -p MemoryMax=24G -p MemorySwapMax=0` with `--memory 20GB`,
then `everygraph run components` and `everygraph verify --deep` (exit 0 for every graph),
on 2026-12-01. The ingest options follow each entry's `to_edge_list`: `--directed` where
the table says so, `--weight` and `--time` on the named columns (headerless files got a
header line first), `--ids string` for the clickstream and dblp, and `--duplicates
collapse` for the R-MAT graphs and `roadnet-ca` (SNAP lists each road twice).

`osm-italy-2026-01`, `wdc-host-2012` and `openalex-2026-10-08` were ingested on
2026-12-07 the same way, under `MemoryMax=32G` with `--memory 28GB`: `osm-italy-2026-01`
with `--directed --weight metres` from the output of `to_edge_list.py osm-pbf`,
`wdc-host-2012` with `--directed` from `sd-arc.gz` itself, and `openalex-2026-10-08` with
`--directed` from the output of `to_edge_list.py openalex`.

- **Nodes** are nodes with at least one edge. **Edges** are the edges of the `.eg`:
  self-loops are dropped (the default), and repeated rows are kept as events except where
  collapsed. **Components** are weakly connected components, with the size of the
  largest.
- R-MAT graphs have fewer nodes than ids (2^20, 2^25): skewed draws leave ids unused.

| Family | Dataset | Tier | Nodes | Edges | Directed | Weighted | Components (largest) | `.eg` size |
|---|---|--:|--:|--:|---|---|--:|--:|
| social | `ego-facebook` | 1 | 4,039 | 88,234 | no | no | 1 (4,039) | 286.7 KB |
| social | `com-youtube` | 1 | 1,134,890 | 2,987,624 | no | no | 1 (1,134,890) | 20.2 MB |
| social | `com-livejournal` | 2 | 3,997,962 | 34,681,189 | no | no | 1 (3,997,962) | 172.5 MB |
| social | `com-orkut` | 2 | 3,072,441 | 117,185,083 | no | no | 1 (3,072,441) | 500.3 MB |
| social | `com-friendster` | 2 | 65,608,366 | 1,806,067,135 | no | no | 1 (65,608,366) | 10.7 GB |
| directed-social | `soc-sign-bitcoin-otc` | 1 | 5,881 | 35,592 | yes | yes (time) | 4 (5,875) | 2.0 MB |
| directed-social | `soc-epinions1` | 1 | 75,879 | 508,837 | yes | no | 2 (75,877) | 2.3 MB |
| directed-social | `twitter-2010` | 2 | 41,652,230 | 1,468,364,884 | yes | no | 1 (41,652,230) | 6.1 GB |
| web | `web-google` | 1 | 875,713 | 5,105,039 | yes | no | 2,746 (855,802) | 33.4 MB |
| web | `sk-2005` | 2 | 50,636,073 | 1,930,292,948 | yes | no | 45 (50,634,118) | 5.7 GB |
| web | `wdc-host-2012` | 2 | 89,247,739 | 2,043,203,933 | yes | no | 466,735 (88,145,163) | 10.5 GB |
| road | `usa-road-d-ny` | 1 | 264,346 | 733,846 | yes | yes | 1 (264,346) | 27.7 MB |
| road | `roadnet-ca` | 1 | 1,965,206 | 2,766,607 | no | no | 2,638 (1,957,027) | 18.9 MB |
| road | `europe-osm` | 2 | 50,912,018 | 54,054,660 | no | no | 1 (50,912,018) | 453.9 MB |
| road | `usa-road-d-usa` | 2 | 23,947,347 | 58,333,344 | yes | yes | 1 (23,947,347) | 2.3 GB |
| road | `osm-italy-2026-01` | 2 | 30,934,483 | 59,197,354 | yes | yes | 30,492 (26,814,104) | 2.7 GB |
| citation | `cit-patents` | 2 | 3,774,768 | 16,518,947 | yes | no | 3,627 (3,764,117) | 120.4 MB |
| citation | `openalex-2026-10-08` | 2 | 42,368,014 | 186,798,487 | yes | no | 30,032 (42,263,717) | 1.8 GB |
| bipartite | `synth-bipartite-300x200` | 1 | 500 | 3,000 | no | no | 1 (500) | 49.2 KB |
| bipartite | `dblp-author-paper` | 2 | 13,024,681 | 30,398,180 | no | no | 201,156 (12,399,465) | 705.8 MB |
| weighted | `synth-weighted-gnm-1000-5000` | 1 | 1,000 | 5,000 | no | yes | 1 (1,000) | 274.4 KB |
| weighted | `wiki-clickstream-ptwiki-2024-01` | 1 | 474,105 | 1,763,469 | yes | yes | 171 (473,710) | 82.1 MB |
| temporal | `college-msg` | 1 | 1,899 | 59,835 | yes | no (time) | 4 (1,893) | 1.1 MB |
| temporal | `sx-stackoverflow` | 2 | 2,601,977 | 47,903,266 | yes | no (time) | 23,580 (2,572,345) | 971.7 MB |
| kronecker | `synth-rmat-12` | 1 | 2,953 | 26,794 | no | no | 3 (2,949) | 131.1 KB |
| kronecker | `rmat-20-a700` | 2 | 343,246 | 10,171,416 | no | no | 318 (342,611) | 37.8 MB |
| kronecker | `rmat-20-a570` | 2 | 645,696 | 15,700,585 | no | no | 208 (645,282) | 66.4 MB |
| kronecker | `rmat-20-a450` | 2 | 968,406 | 16,756,717 | no | no | 90 (968,227) | 82.9 MB |
| kronecker | `kron-25` | 3 | 29,480,377 | 536,808,473 | no | no | 5,397 (29,469,557) | 3.3 GB |
| random | `synth-gnm-1000-5000` | 1 | 1,000 | 5,000 | no | no | 1 (1,000) | 57.3 KB |
| random | `rmat-20-a250` | 2 | 1,048,576 | 16,776,917 | no | no | 1 (1,048,576) | 87.1 MB |
| lattice | `synth-path-100` | 1 | 100 | 99 | no | no | 1 (100) | 45.1 KB |
| lattice | `synth-grid-30x30` | 1 | 900 | 1,740 | no | no | 1 (900) | 49.2 KB |
| lattice | `path-1m` | 2 | 1,048,576 | 1,048,575 | no | no | 1 (1,048,576) | 8.4 MB |
| lattice | `grid-1024x1024` | 2 | 1,048,576 | 2,095,104 | no | no | 1 (1,048,576) | 13.9 MB |
| forest | `synth-forest-12` | 1 | 4,096 | 4,880 | no | no | 787 (100) | 81.9 KB |
| forest | `forest-20` | 2 | 1,048,576 | 1,263,881 | no | no | 190,391 (9,270) | 13.8 MB |
| forest | `forest-26` | 3 | 67,108,863 | 80,801,161 | no | no | 12,233,681 (10,000) | 991.3 MB |
| synthetic | `synth-barbell-10` | 1 | 20 | 91 | no | no | 1 (20) | 45.1 KB |
| synthetic | `synth-star-100` | 1 | 100 | 99 | no | no | 1 (100) | 45.1 KB |
| synthetic | `synth-cycle-100` | 1 | 100 | 100 | no | no | 1 (100) | 45.1 KB |
| synthetic | `synth-complete-20` | 1 | 20 | 190 | no | no | 1 (20) | 45.1 KB |
| conformance | `ldbc-dota-league` | 2 | 61,170 | 50,870,313 | no | yes | 1 (61,170) | 1.8 GB |
| conformance | `ldbc-graph500-22` | 2 | 2,396,657 | 64,155,735 | no | no | 734 (2,395,190) | 291.8 MB |

Not ingested:

- `uk-2005` is fetched and verified, but the product has no BVGraph reader (#720). The
  rows of `sk-2005` and `twitter-2010` above were read from an arc list that a lab
  conversion of their BVGraph files wrote, not from the registered files.
- `ldbc-com-friendster` is the same graph as `com-friendster` (SNAP), ingested above.
- `gsh-2015` (tier 3, 34 billion arcs) is not fetched.

### Calibration and validation subsets

A constant or a model is fitted on the calibration subset and judged on the rest
(ADR 0030). The proposed split, for the subset file of the matrix harness:

- **Calibration:** `com-livejournal`, `web-google`, `roadnet-ca`, `cit-patents`,
  `rmat-20-a570`, `rmat-20-a250`, `grid-1024x1024`, `forest-20`: one medium graph per
  family, 1 to 35 million edges.
- **Validation:** every other graph of tiers 2 and 3: `com-orkut`, `twitter-2010`,
  `com-friendster`, `sk-2005`, `europe-osm`, `usa-road-d-usa`, `dblp-author-paper`,
  `sx-stackoverflow`, `rmat-20-a450`, `rmat-20-a700`, `path-1m`, `kron-25`, `forest-26`,
  `ldbc-graph500-22`, `ldbc-dota-league`, `osm-italy-2026-01`, `wdc-host-2012`,
  `openalex-2026-10-08`.
- **CI:** tier 1, every family but citation, at 10^2 to 6 x 10^6 edges.
- **Above 2^27 nodes:** no registered graph. A text edge list of an R-MAT graph at
  2^28 to 2^29 nodes would be hundreds of GB; it comes from a generator streamed into the
  ingest (#488), for the matrix harness.

## The registry

<!-- BEGIN GENERATED: everygraph-bench list --markdown -->

Values marked † are not verified against the source; see each dataset's notes.

| Name | Tier | Family | Dir. | Wt. | Time | Nodes | Edges | Download | Checksum | Use | Licence / terms |
|---|---|---|---|---|---|--:|--:|--:|---|---|---|
| [`ego-facebook`](https://snap.stanford.edu/data/ego-Facebook.html) | 1 | social | no | no | no | 4,039 | 88,234 | 218.5 kB | SHA-256 | local only | [No licence stated by SNAP](https://snap.stanford.edu/data/index.html) † |
| [`com-youtube`](https://snap.stanford.edu/data/com-Youtube.html) | 1 | social | no | no | no | 1,134,890 | 2,987,624 | 10.5 MB | SHA-256 | local only | [No licence stated by SNAP](https://snap.stanford.edu/data/index.html) † |
| [`roadnet-ca`](https://snap.stanford.edu/data/roadNet-CA.html) | 1 | road | no | no | no | 1,965,206 | 2,766,607 | 17.8 MB | SHA-256 | local only | [No licence stated by SNAP](https://snap.stanford.edu/data/index.html) † |
| [`web-google`](https://snap.stanford.edu/data/web-Google.html) | 1 | web | yes | no | no | 875,713 | 5,105,039 | 21.1 MB | SHA-256 | local only | [No licence stated by SNAP](https://snap.stanford.edu/data/index.html) † |
| [`soc-epinions1`](https://snap.stanford.edu/data/soc-Epinions1.html) | 1 | directed-social | yes | no | no | 75,879 | 508,837 | 1.6 MB | SHA-256 | local only | [No licence stated by SNAP](https://snap.stanford.edu/data/index.html) † |
| [`soc-sign-bitcoin-otc`](https://snap.stanford.edu/data/soc-sign-bitcoin-otc.html) | 1 | directed-social | yes | yes | yes | 5,881 | 35,592 | 397.2 kB | SHA-256 | local only | [No licence stated by SNAP](https://snap.stanford.edu/data/soc-sign-bitcoin-otc.html) † |
| [`college-msg`](https://snap.stanford.edu/data/CollegeMsg.html) | 1 | temporal | yes | no | yes | 1,899 | 59,835 | 345.3 kB | SHA-256 | local only | [No licence stated by SNAP](https://snap.stanford.edu/data/CollegeMsg.html) † |
| [`wiki-clickstream-ptwiki-2024-01`](https://meta.wikimedia.org/wiki/Research:Wikipedia_clickstream) | 1 | weighted | yes | yes | no | 288,605 † | 983,234 † | 22.1 MB | SHA-256 | open | [CC0 1.0 ("All Analytics datasets are available under the Creative Commons CC0 dedication", dumps.wikimedia.org)](https://dumps.wikimedia.org/other/clickstream/readme.html) |
| `synth-weighted-gnm-1000-5000` | 1 | weighted | no | yes | no | 1,000 | 5,000 | generated | SHA-256 | open | Generated by everygraph-bench; no third-party terms |
| `synth-bipartite-300x200` | 1 | bipartite | no | no | no | 500 | 3,000 | generated | SHA-256 | open | Generated by everygraph-bench; no third-party terms |
| `synth-path-100` | 1 | lattice | no | no | no | 100 | 99 | generated | SHA-256 | open | Generated by everygraph-bench; no third-party terms |
| `synth-cycle-100` | 1 | synthetic | no | no | no | 100 | 100 | generated | SHA-256 | open | Generated by everygraph-bench; no third-party terms |
| `synth-star-100` | 1 | synthetic | no | no | no | 100 | 99 | generated | SHA-256 | open | Generated by everygraph-bench; no third-party terms |
| `synth-complete-20` | 1 | synthetic | no | no | no | 20 | 190 | generated | SHA-256 | open | Generated by everygraph-bench; no third-party terms |
| `synth-grid-30x30` | 1 | lattice | no | no | no | 900 | 1,740 | generated | SHA-256 | open | Generated by everygraph-bench; no third-party terms |
| `synth-barbell-10` | 1 | synthetic | no | no | no | 20 | 91 | generated | SHA-256 | open | Generated by everygraph-bench; no third-party terms |
| `synth-gnm-1000-5000` | 1 | random | no | no | no | 1,000 | 5,000 | generated | SHA-256 | open | Generated by everygraph-bench; no third-party terms |
| [`usa-road-d-ny`](https://web.archive.org/web/2026/https://www.diag.uniroma1.it/challenge9/download.shtml) | 1 | road | yes | yes | no | 264,346 | 733,846 | 3.6 MB | SHA-256 | open | [Derived from the U.S](https://www.census.gov/programs-surveys/geography/technical-documentation/complete-technical-documentation/tiger-geo-line.html) |
| `synth-rmat-12` | 1 | kronecker | no | no | no | 4,096 | 32,768 | generated | SHA-256 | open | Generated by everygraph-bench; no third-party terms |
| `synth-forest-12` | 1 | forest | no | no | no | 4,096 | 4,880 | generated | SHA-256 | open | Generated by everygraph-bench; no third-party terms |
| [`com-livejournal`](https://snap.stanford.edu/data/com-LiveJournal.html) | 2 | social | no | no | no | 3,997,962 | 34,681,189 | 124.2 MB | SHA-256 | local only | [No licence stated by SNAP](https://snap.stanford.edu/data/index.html) † |
| [`com-orkut`](https://snap.stanford.edu/data/com-Orkut.html) | 2 | social | no | no | no | 3,072,441 | 117,185,083 | 447.2 MB | SHA-256 | local only | [No licence stated by SNAP](https://snap.stanford.edu/data/index.html) † |
| [`com-friendster`](https://snap.stanford.edu/data/com-Friendster.html) | 2 | social | no | no | no | 65,608,366 | 1,806,067,135 | 9.3 GB | SHA-256 | local only | [No licence stated by SNAP](https://snap.stanford.edu/data/index.html) † |
| [`twitter-2010`](https://law.di.unimi.it/webdata/twitter-2010/) | 2 | directed-social | yes | no | no | 41,652,230 | 1,468,365,182 | 2.5 GB | SHA-256 | local only | [No licence stated by LAW](https://law.di.unimi.it/datasets.php) † |
| [`uk-2005`](https://law.di.unimi.it/webdata/uk-2005/) | 2 | web | yes | no | no | 39,459,925 | 936,364,282 | 210.0 MB | SHA-256 | local only | [No licence stated by LAW](https://law.di.unimi.it/datasets.php) † |
| [`europe-osm`](https://sparse.tamu.edu/DIMACS10/europe_osm) | 2 | road | no | no | no | 50,912,018 | 54,054,660 | 543.6 MB | SHA-256 | open | [Derived from OpenStreetMap data (Geofabrik extract, March 2010)](https://www.openstreetmap.org/copyright) |
| [`sx-stackoverflow`](https://snap.stanford.edu/data/sx-stackoverflow.html) | 2 | temporal | yes | no | yes | 2,601,977 | 63,497,050 | 529.8 MB | SHA-256 | open | [No licence stated by SNAP for the graph](https://archive.org/details/stackexchange) |
| [`cit-patents`](https://snap.stanford.edu/data/cit-Patents.html) | 2 | citation | yes | no | no | 3,774,768 | 16,518,948 | 85.1 MB | SHA-256 | local only | [No licence stated by SNAP](https://snap.stanford.edu/data/index.html) † |
| [`usa-road-d-usa`](https://web.archive.org/web/2026/https://www.diag.uniroma1.it/challenge9/download.shtml) | 2 | road | yes | yes | no | 23,947,347 | 58,333,344 | 351.2 MB | SHA-256 | open | [Derived from the U.S](https://www.census.gov/programs-surveys/geography/technical-documentation/complete-technical-documentation/tiger-geo-line.html) |
| [`dblp-author-paper`](https://dblp.org/xml/release/) | 2 | bipartite | no | no | no | 13,024,681 † | 30,398,180 † | 1.1 GB | SHA-256 | open | [CC0 1.0: the dblp data is released under the Creative Commons CC0 1.0 Public Domain Dedication](https://dblp.org/db/about/copyright.html) |
| [`sk-2005`](https://law.di.unimi.it/webdata/sk-2005/) | 2 | web | yes | no | no | 50,636,154 | 1,949,412,601 | 518.0 MB | SHA-256 | local only | [No licence stated by LAW](https://law.di.unimi.it/datasets.php) † |
| `rmat-20-a250` | 2 | random | no | no | no | 1,048,576 | 16,777,216 | generated | SHA-256 | open | Generated by everygraph-bench; no third-party terms |
| `rmat-20-a450` | 2 | kronecker | no | no | no | 1,048,576 | 16,777,216 | generated | SHA-256 | open | Generated by everygraph-bench; no third-party terms |
| `rmat-20-a570` | 2 | kronecker | no | no | no | 1,048,576 | 16,777,216 | generated | SHA-256 | open | Generated by everygraph-bench; no third-party terms |
| `rmat-20-a700` | 2 | kronecker | no | no | no | 1,048,576 | 16,777,216 | generated | SHA-256 | open | Generated by everygraph-bench; no third-party terms |
| `grid-1024x1024` | 2 | lattice | no | no | no | 1,048,576 | 2,095,104 | generated | SHA-256 | open | Generated by everygraph-bench; no third-party terms |
| `path-1m` | 2 | lattice | no | no | no | 1,048,576 | 1,048,575 | generated | SHA-256 | open | Generated by everygraph-bench; no third-party terms |
| `forest-20` | 2 | forest | no | no | no | 1,048,576 | 1,263,881 | generated | SHA-256 | open | Generated by everygraph-bench; no third-party terms |
| [`osm-italy-2026-01`](https://download.geofabrik.de/europe/italy.html) | 2 | road | yes | yes | no | 30,934,483 | 59,197,354 | 2.1 GB | SHA-256 | open | [Open Database License (ODbL) 1.0: OpenStreetMap data, (c) OpenStreetMap contributors](https://www.openstreetmap.org/copyright) |
| [`wdc-host-2012`](http://webdatacommons.org/hyperlinkgraph/2012-08/download.html) | 2 | web | yes | no | no | 89,247,739 | 2,043,203,933 | 9.2 GB | SHA-256 | local only | [The page: 'The extracted data is provided according the same terms of use, disclaimer of warranties and limitation of liabilities that apply to the Common Crawl corpus.' The Common Crawl terms of use grant 'a limited, non-assignable, non-transferable, non-sublicensable, non-exclusive, limited license to access and use' the data: use, but no right to pass the data on](https://commoncrawl.org/terms-of-use) |
| [`openalex-2026-10-08`](https://help.openalex.org/access/snapshot/) | 2 | citation | yes | no | no | 42,368,014 | 186,798,487 | 23.2 GB | SHA-256 | open | [CC0 1.0 Universal: the snapshot bucket holds the CC0 legal code in LICENSE.txt, and OpenAlex states that its data is in the public domain](https://openalex.s3.amazonaws.com/LICENSE.txt) |
| [`ldbc-test`](https://ldbcouncil.org/benchmarks/graphalytics/datasets/) | 1 | conformance | yes | yes | no | 212 | 523 | 10.1 kB | SHA-256 | local only | [No licence stated by LDBC for the data sets (checked on the data-sets page, 2026-11-26)](https://ldbcouncil.org/benchmarks/fair-use-policies/) † |
| [`ldbc-graph500-22`](https://ldbcouncil.org/benchmarks/graphalytics/datasets/) | 2 | conformance | no | no | no | 2,396,657 | 64,155,735 | 212.2 MB | SHA-256 | local only | [No licence stated by LDBC for the data sets (checked on the data-sets page, 2026-11-26)](https://ldbcouncil.org/benchmarks/fair-use-policies/) † |
| [`ldbc-dota-league`](https://ldbcouncil.org/benchmarks/graphalytics/datasets/) | 2 | conformance | no | yes | no | 61,170 | 50,870,313 | 119.8 MB | SHA-256 | local only | [No licence stated by LDBC for the data sets (checked on the data-sets page, 2026-11-26)](https://ldbcouncil.org/benchmarks/fair-use-policies/) † |
| [`ldbc-com-friendster`](https://ldbcouncil.org/benchmarks/graphalytics/datasets/) | 2 | conformance | no | no | no | 65,608,366 | 1,806,067,135 | 7.2 GB | SHA-256 | local only | [No licence stated by LDBC for the data sets (checked on the data-sets page, 2026-11-26)](https://ldbcouncil.org/benchmarks/fair-use-policies/) † |
| [`gsh-2015`](https://law.di.unimi.it/webdata/gsh-2015/) | 3 | web | yes | no | no | 988,490,691 | 33,877,399,152 | 8.6 GB | MD5 (source) only † | local only | [No licence stated by LAW](https://law.di.unimi.it/datasets.php) † |
| `forest-26` | 3 | forest | no | no | no | 67,108,864 | 80,801,161 | generated | SHA-256 | open | Generated by everygraph-bench; no third-party terms |
| `kron-25` | 3 | kronecker | no | no | no | 33,554,432 | 536,870,912 | generated | SHA-256 | open | Generated by everygraph-bench; no third-party terms |
| `path-29` | 3 | lattice | no | no | no | 536,870,912 | 536,870,911 | generated | SHA-256 | open | Generated by everygraph-bench; no third-party terms |
| `uniform-29` | 3 | random | no | no | no | 536,870,912 | 1,610,612,736 | generated | SHA-256 | open | Generated by everygraph-bench; no third-party terms |
| `rmat-29` | 3 | kronecker | no | no | no | 536,870,912 | 4,294,967,296 | generated | SHA-256 | open | Generated by everygraph-bench; no third-party terms |

### `ego-facebook`

Facebook ego networks, all ten combined (SNAP ego-Facebook, facebook_combined)

- **Format:** Edge list, gzip: one 'u v' pair per line (space-separated), no header
- **To an edge list:** gunzip. Each line is one undirected edge, listed once. Ids are 0-based and contiguous.
- **Counts:** Undirected edges. Checked on the file: 88,234 lines, 4,039 distinct ids (0..4038).
- **Licence / terms:** No licence stated by SNAP. SNAP asks that the dataset be cited.
- **Use:** local only
- **Cite:** J. McAuley and J. Leskovec. Learning to Discover Social Circles in Ego Networks. NIPS, 2012.
- **Notes:** The smallest real graph of the registry; used by the ignored-by-default integration test.
- **Not verified:** licence
- **File:** [`facebook_combined.txt.gz`](https://snap.stanford.edu/data/facebook_combined.txt.gz), 218576 bytes, SHA-256 `125e84db872eeba443d270c70315c256b0af43a502fcfe51f50621166ad035d7`

### `com-youtube`

YouTube friendship network with ground-truth communities (SNAP com-Youtube)

- **Format:** SNAP edge list, gzip: '#' comment header, then 'u\tv' per line
- **To an edge list:** gunzip, drop lines starting with '#'. Each undirected edge is listed once. Ids are not contiguous (largest id 1,157,827 for 1,134,890 nodes): remap.
- **Counts:** Undirected edges. Checked on the file: 2,987,624 edge lines; the header repeats both counts.
- **Licence / terms:** No licence stated by SNAP. SNAP asks that the dataset be cited.
- **Use:** local only
- **Cite:** J. Yang and J. Leskovec. Defining and Evaluating Network Communities based on Ground-truth. ICDM, 2012.
- **Notes:** The tier-1 social graph at scale (3 M edges). Ground-truth communities are published separately on the same page (not registered).
- **Not verified:** licence
- **File:** [`com-youtube.ungraph.txt.gz`](https://snap.stanford.edu/data/bigdata/communities/com-youtube.ungraph.txt.gz), 10590328 bytes, SHA-256 `dff1b97ba7d2fa9c59884b67dcd2275e717ff9501f86ed82ce6582ed4971f3e0`

### `roadnet-ca`

California road network (SNAP roadNet-CA)

- **Format:** SNAP edge list, gzip, CRLF line endings: '#' header, then 'u\tv' per line
- **To an edge list:** gunzip, drop '#' lines, strip the trailing '\r'. Every undirected edge appears as u->v and v->u: keep u < v to get each once. Ids are not contiguous (largest 1,971,280): remap.
- **Counts:** The page counts 2,766,607 undirected edges; the file holds each in both directions: 5,533,214 lines, as its header says. 1,965,206 distinct ids, checked.
- **Licence / terms:** No licence stated by SNAP. SNAP asks that the dataset be cited.
- **Use:** local only
- **Cite:** J. Leskovec, K. Lang, A. Dasgupta, M. Mahoney. Community Structure in Large Networks: Natural Cluster Sizes and the Absence of Large Well-Defined Clusters. Internet Mathematics 6(1) 29-123, 2009.
- **Notes:** High diameter, degree about 2 to 3: the weak case of direction-optimizing BFS.
- **Not verified:** licence
- **File:** [`roadNet-CA.txt.gz`](https://snap.stanford.edu/data/roadNet-CA.txt.gz), 17892860 bytes, SHA-256 `383f7b14424530a9e25c392969a9c19dace32ebcfd141f0967a1433498c2acdd`

### `web-google`

Web graph from the Google programming contest, 2002 (SNAP web-Google)

- **Format:** SNAP edge list, gzip, CRLF line endings: '#' header, then 'from\tto' per line
- **To an edge list:** gunzip, drop '#' lines, strip the trailing '\r'. One directed hyperlink per line. Ids are not contiguous (largest 916,427): remap.
- **Counts:** Directed edges. Checked on the file: 5,105,039 edge lines, 875,713 distinct ids.
- **Licence / terms:** No licence stated by SNAP. SNAP asks that the dataset be cited.
- **Use:** local only
- **Cite:** J. Leskovec, K. Lang, A. Dasgupta, M. Mahoney. Community Structure in Large Networks: Natural Cluster Sizes and the Absence of Large Well-Defined Clusters. Internet Mathematics 6(1) 29-123, 2009.
- **Not verified:** licence
- **File:** [`web-Google.txt.gz`](https://snap.stanford.edu/data/web-Google.txt.gz), 21168784 bytes, SHA-256 `bcac0af0471d749f4a8c010bca92b61cf2868a0570741de06892fc062f265ea6`

### `soc-epinions1`

Epinions who-trusts-whom network (SNAP soc-Epinions1)

- **Format:** SNAP edge list, gzip, CRLF line endings: '#' header, then 'from\tto' per line
- **To an edge list:** gunzip, drop '#' lines, strip the trailing '\r'. One directed trust edge per line. Ids are 0-based with gaps (largest 75,887).
- **Counts:** Directed edges. Checked on the file: 508,837 edge lines, 75,879 distinct ids.
- **Licence / terms:** No licence stated by SNAP. SNAP asks that the dataset be cited.
- **Use:** local only
- **Cite:** M. Richardson, R. Agrawal and P. Domingos. Trust Management for the Semantic Web. ISWC, 2003.
- **Not verified:** licence
- **File:** [`soc-Epinions1.txt.gz`](https://snap.stanford.edu/data/soc-Epinions1.txt.gz), 1630437 bytes, SHA-256 `69a2dab71fa5e3a0715487599fc16ca17ddc847379325a6c765bbad6e3e36938`

### `soc-sign-bitcoin-otc`

Bitcoin OTC trust network, weighted and signed, with timestamps (SNAP soc-sign-bitcoin-otc)

- **Format:** CSV, gzip, no header: SOURCE,TARGET,RATING,TIME (TIME in seconds since the epoch, with a fraction)
- **To an edge list:** gunzip; columns 1 and 2 are the edge, column 3 the weight (an integer in -10..+10), column 4 the time.
- **Counts:** Directed rated edges. Checked on the file: 35,592 lines, 5,881 distinct ids, weights from -10 to +10.
- **Licence / terms:** No licence stated by SNAP. SNAP asks that the papers on the page be cited.
- **Use:** local only
- **Cite:** S. Kumar, F. Spezzano, V.S. Subrahmanian, C. Faloutsos. Edge Weight Prediction in Weighted Signed Networks. ICDM, 2016.
- **Notes:** Weights are signed (-10 to +10), so it does not stand for the weighted family: it is here to test how kernels that need positive weights (Leiden modularity, Dijkstra) refuse or handle negative ones. The weighted family is wiki-clickstream-ptwiki-2024-01 and the generated synth-weighted-gnm-1000-5000.
- **Not verified:** licence
- **File:** [`soc-sign-bitcoinotc.csv.gz`](https://snap.stanford.edu/data/soc-sign-bitcoinotc.csv.gz), 397258 bytes, SHA-256 `6424ac981dad3a019f697fc1b9fcd85c19d8d9f039797758e9ffb6fea100c373`

### `college-msg`

Private messages of a college online community, with timestamps (SNAP CollegeMsg)

- **Format:** Edge list, gzip, no header: 'SRC TGT UNIXTS' per line (space-separated)
- **To an edge list:** gunzip. Each line is one message u -> v at time t; parallel edges are real. Ids are 1-based and contiguous.
- **Counts:** Edges are temporal edges (messages), a multigraph; SNAP also lists 20,296 edges in the static graph. Checked on the file: 59,835 lines, 1,899 distinct ids (1..1899).
- **Licence / terms:** No licence stated by SNAP. SNAP asks that the dataset be cited.
- **Use:** local only
- **Cite:** P. Panzarasa, T. Opsahl, K. M. Carley. Patterns and dynamics of users' behavior and interaction: Network analysis of an online community. JASIST 60(5), 2009.
- **Not verified:** licence
- **File:** [`CollegeMsg.txt.gz`](https://snap.stanford.edu/data/CollegeMsg.txt.gz), 345339 bytes, SHA-256 `50ae2d98ed3bad9ddb18dbd495a89e5e10cfb8f7e86932827db29fc41b41f9fa`

### `wiki-clickstream-ptwiki-2024-01`

Portuguese Wikipedia clickstream, January 2024: article-to-article clicks with counts (Wikimedia clickstream-ptwiki-2024-01)

- **Format:** TSV, gzip, no header: 'prev\tcurr\ttype\tn' per line; prev and curr are article titles, type is link, external or other, n the number of clicks
- **To an edge list:** gunzip; keep rows whose type is 'link' (both ends are articles and prev links to curr); prev -> curr is the edge, n its positive integer weight. Titles are strings: build an id dictionary.
- **Counts:** Not published by the source: counted on the file, keeping only rows of type 'link' (983,234 of 1,763,469 rows, all distinct (prev, curr) pairs, 288,605 distinct titles). Weights are click counts, the smallest 10.
- **Licence / terms:** CC0 1.0 ("All Analytics datasets are available under the Creative Commons CC0 dedication", dumps.wikimedia.org).
- **Use:** open
- **Cite:** Wikimedia Foundation, Wikipedia clickstream (https://meta.wikimedia.org/wiki/Research:Wikipedia_clickstream). CC0 asks for no citation.
- **Notes:** The real positively weighted graph of tier 1: directed, weights are counts (a clicks-between-articles graph rather than a co-occurrence graph). The meta page says pairs with 10 or fewer observations are removed; the smallest count in this file is 10. The January 2024 file was still online on 2026-11-25; no promise of permanence was found.
- **Not verified:** nodes, edges
- **File:** [`clickstream-ptwiki-2024-01.tsv.gz`](https://dumps.wikimedia.org/other/clickstream/2024-01/clickstream-ptwiki-2024-01.tsv.gz), 22182571 bytes, SHA-256 `223441b104c0fd0488beaeaf73fc41dba4cbee3cf25052bac91d460a6d02b2fb`

### `synth-weighted-gnm-1000-5000`

Weighted G(n, m) random graph: 1,000 nodes, 5,000 distinct edges, integer weights 1..10, seed 7

- **Format:** Edge list: '#' header, then 'u\tv\tw' with u < v and w in 1..10
- **To an edge list:** Drop '#' lines; the third column is the weight.
- **Licence / terms:** Generated by everygraph-bench; no third-party terms.
- **Use:** open
- **Notes:** The weighted graph CI can always rely on: positive integer weights, no network, no terms.
- **File:** `weighted-gnm-1000-5000.txt` (generated), 49516 bytes, SHA-256 `982d40e2c157a55673978882050603a0a117bfab61c753d8720968c923f3db9c`

### `synth-bipartite-300x200`

Random bipartite graph: 300 + 200 nodes, 3,000 distinct edges, seed 11

- **Format:** Edge list: '#' header, then 'u\tv' with u in 0..300 (left) and v in 300..500 (right)
- **To an edge list:** Drop '#' lines. The two sides share one id space: left 0..299, right 300..499.
- **Licence / terms:** Generated by everygraph-bench; no third-party terms.
- **Use:** open
- **Notes:** The bipartite graph of tier 1. No real bipartite graph with permissive terms is registered yet (MovieLens 100K was removed: its terms forbid commercial use and redistribution).
- **File:** `bipartite-300x200.txt` (generated), 22996 bytes, SHA-256 `8f787a9414cd72ab030c20368ee91c73b903bf81712fa0b3a80358dd818ea2a3`

### `synth-path-100`

Path on 100 nodes

- **Format:** Edge list: '#' header, then 'u\tv' with u < v
- **To an edge list:** Drop '#' lines.
- **Licence / terms:** Generated by everygraph-bench; no third-party terms.
- **Use:** open
- **File:** `path-100.txt` (generated), 637 bytes, SHA-256 `98a28a9f363bb30939f32e608d0426eaf11258e2d5e13578e280c22f9aa0d75e`

### `synth-cycle-100`

Cycle on 100 nodes

- **Format:** Edge list: '#' header, then 'u\tv' with u < v
- **To an edge list:** Drop '#' lines.
- **Licence / terms:** Generated by everygraph-bench; no third-party terms.
- **Use:** open
- **File:** `cycle-100.txt` (generated), 644 bytes, SHA-256 `a207dea49f788c1fb9acdc7f5353bd0217731450b17a67cdf0503f956281721f`

### `synth-star-100`

Star with one centre and 99 leaves

- **Format:** Edge list: '#' header, then 'u\tv' with u < v
- **To an edge list:** Drop '#' lines.
- **Licence / terms:** Generated by everygraph-bench; no third-party terms.
- **Use:** open
- **File:** `star-100.txt` (generated), 548 bytes, SHA-256 `6afb08442ee28411b116d013a181e5963260727226717f820e80f404168d1e3b`

### `synth-complete-20`

Complete graph on 20 nodes

- **Format:** Edge list: '#' header, then 'u\tv' with u < v
- **To an edge list:** Drop '#' lines.
- **Licence / terms:** Generated by everygraph-bench; no third-party terms.
- **Use:** open
- **File:** `complete-20.txt` (generated), 1015 bytes, SHA-256 `f62b96e6ee17a065036e5b4ef5a814f85b60ef58ce899a86222e5fbce68b24bf`

### `synth-grid-30x30`

30 x 30 grid with 4-neighbourhoods

- **Format:** Edge list: '#' header, then 'u\tv' with u < v
- **To an edge list:** Drop '#' lines. Node r * 30 + c is row r, column c.
- **Licence / terms:** Generated by everygraph-bench; no third-party terms.
- **Use:** open
- **File:** `grid-30x30.txt` (generated), 13602 bytes, SHA-256 `c603a1dbf0b8ea11c281adc578ee0310cd06d3b3e04f80457ddb17ce4bf39232`

### `synth-barbell-10`

Two 10-cliques joined by one edge

- **Format:** Edge list: '#' header, then 'u\tv' with u < v
- **To an edge list:** Drop '#' lines. Nodes 0..9 and 10..19 are the cliques; 9-10 is the bridge.
- **Licence / terms:** Generated by everygraph-bench; no third-party terms.
- **Use:** open
- **Notes:** Two obvious communities: a sanity check for community detection.
- **File:** `barbell-10.txt` (generated), 518 bytes, SHA-256 `2e108e28fcb6b9a280b227b434caa62bd0a3700f905b6547203d1cf7b2102e34`

### `synth-gnm-1000-5000`

G(n, m) random graph: 1,000 nodes, 5,000 distinct edges, seed 42

- **Format:** Edge list: '#' header, then 'u\tv' with u < v
- **To an edge list:** Drop '#' lines. Edges are in generation order, not sorted.
- **Licence / terms:** Generated by everygraph-bench; no third-party terms.
- **Use:** open
- **Notes:** SplitMix64 stream, so the bytes do not depend on any crate's random-number implementation. Some nodes may be isolated.
- **File:** `gnm-1000-5000.txt` (generated), 38966 bytes, SHA-256 `cf084616d259d6c5ea6f47a075524e158edd058cc8208d4c6be747813680a020`

### `usa-road-d-ny`

New York City road network with distances (9th DIMACS challenge USA-road-d.NY)

- **Format:** DIMACS shortest-path graph, gzip: 'c' comment lines, 'p sp n m', then 'a u v w' per arc (ids from 1, w a distance)
- **To an edge list:** `python3 -I datasets/to_edge_list.py dimacs-gr USA-road-d.NY.gr.gz` writes 'from\tto\tweight'; ingest it with --directed --weight weight.
- **Counts:** Arcs, from the file's 'p sp' line and the challenge page; every road is listed in both directions. Checked on the file: 733,846 'a' lines.
- **Licence / terms:** Derived from the U.S. Census Bureau's TIGER/Line data, a work of the U.S. federal government and in the public domain in the United States (17 U.S.C. 105). The DIMACS challenge pages state no terms of their own.
- **Use:** open
- **Cite:** C. Demetrescu, A. V. Goldberg, D. S. Johnson (eds.). The Shortest Path Problem: Ninth DIMACS Implementation Challenge. DIMACS Series 74, AMS, 2009.
- **Notes:** The challenge site (www.diag.uniroma1.it/challenge9) answers 404 for its data since 2026; the URL is the Internet Archive's unmodified capture ('id_') of the original file. The weights are real road lengths: the natural-weights graph of the validation matrix.
- **File:** [`USA-road-d.NY.gr.gz`](http://web.archive.org/web/20260505164342id_/https://www.diag.uniroma1.it/challenge9/data/USA-road-d/USA-road-d.NY.gr.gz), 3667907 bytes, SHA-256 `7b2446c7ffe6179efbc42af6812448e8cb782f12968ca2bb1d50d979343056d4`

### `synth-rmat-12`

R-MAT with the Graph500 parameters: 2^12 ids, 32,768 rows, seed 1

- **Format:** Edge list: '#' header, then 'u\tv' per row; rows may repeat and may be loops
- **To an edge list:** Drop '#' lines. Rows are R-MAT draws in generation order: ingest with --duplicates collapse and the default --self-loops drop to get the simple graph Graph500 uses.
- **Licence / terms:** Generated by everygraph-bench; no third-party terms.
- **Use:** open
- **Notes:** Nodes counts ids, some of them isolated; edges counts rows, with repeats and loops.
- **File:** `rmat-12.txt` (generated), 311481 bytes, SHA-256 `cac07ecace9bb990b31b6ef0680335d89a7efbc898786167617931f57388ac14`

### `synth-forest-12`

Forest of small components: 2^12 nodes, components of at most 100 nodes, seed 1

- **Format:** Edge list: '#' header, then 'u\tv' with u < v
- **To an edge list:** Drop '#' lines.
- **Licence / terms:** Generated by everygraph-bench; no third-party terms.
- **Use:** open
- **Notes:** Many components and no giant one: the largest holds at most 100 nodes.
- **File:** `forest-12.txt` (generated), 46263 bytes, SHA-256 `cf7c3392947ed5c7d13557518c277264fea4660544936a539f2e5ea9a26b5473`

### `com-livejournal`

LiveJournal friendship network with ground-truth communities (SNAP com-LiveJournal)

- **Format:** SNAP edge list, gzip: '#' comment header, then 'u\tv' per line
- **To an edge list:** gunzip, drop '#' lines. Each undirected edge is listed once. Ids are not contiguous: remap.
- **Counts:** Undirected edges, as published on the page.
- **Licence / terms:** No licence stated by SNAP. SNAP asks that the dataset be cited.
- **Use:** local only
- **Cite:** J. Yang and J. Leskovec. Defining and Evaluating Network Communities based on Ground-truth. ICDM, 2012.
- **Notes:** The graph of the first lab's headline numbers (docs/FINDINGS.md). Issue #5 listed it in tier 1; it is tier 2 here because its 124 MB are twice the rest of tier 1 together and CI needs no graph this large.
- **Not verified:** licence
- **File:** [`com-lj.ungraph.txt.gz`](https://snap.stanford.edu/data/bigdata/communities/com-lj.ungraph.txt.gz), 124262769 bytes, SHA-256 `e0e8996341b963ecbe0a572c71446c03fd6e93a6c521578eaae7566c68ff608e`

### `com-orkut`

Orkut friendship network with ground-truth communities (SNAP com-Orkut)

- **Format:** SNAP edge list, gzip: '#' comment header, then 'u\tv' per line
- **To an edge list:** gunzip, drop '#' lines. Each undirected edge is listed once. Ids are not contiguous: remap.
- **Counts:** Undirected edges, as published on the page.
- **Licence / terms:** No licence stated by SNAP. SNAP asks that the dataset be cited.
- **Use:** local only
- **Cite:** J. Yang and J. Leskovec. Defining and Evaluating Network Communities based on Ground-truth. ICDM, 2012.
- **Notes:** SHA-256 computed from the lab's copy ($EVERYGRAPH_DATA/raw, downloaded 2026-11-24), whose size equals the server's Content-Length; SNAP publishes no checksum to compare with.
- **Not verified:** licence
- **File:** [`com-orkut.ungraph.txt.gz`](https://snap.stanford.edu/data/bigdata/communities/com-orkut.ungraph.txt.gz), 447251958 bytes, SHA-256 `f73e33fb685f411a10c952f2ba3ea788380b91a17bc636e38da1a23f6c6b2bc6`

### `com-friendster`

Friendster friendship network with ground-truth communities (SNAP com-Friendster)

- **Format:** SNAP edge list, gzip: '#' comment header, then 'u\tv' per line
- **To an edge list:** gunzip, drop '#' lines. Each undirected edge is listed once. Ids are not contiguous: remap.
- **Counts:** Undirected edges, as published on the page.
- **Licence / terms:** No licence stated by SNAP. SNAP asks that the dataset be cited.
- **Use:** local only
- **Cite:** J. Yang and J. Leskovec. Defining and Evaluating Network Communities based on Ground-truth. ICDM, 2012.
- **Notes:** 9.4 GB compressed; at SNAP's ~0.7 MB/s per connection a single stream takes hours. SHA-256 computed from the lab's copy ($EVERYGRAPH_DATA/raw, downloaded 2026-11-24), whose size equals the server's Content-Length; it was not downloaded again, and SNAP publishes no checksum to compare with.
- **Not verified:** licence
- **File:** [`com-friendster.ungraph.txt.gz`](https://snap.stanford.edu/data/bigdata/communities/com-friendster.ungraph.txt.gz), 9371322431 bytes, SHA-256 `2efc60acf958220467b0bfc4ffcd2be9f46804dbfd9899e9796204d0ee41a5c6`

### `twitter-2010`

Twitter follower graph, 2010 crawl (LAW twitter-2010)

- **Format:** WebGraph BVGraph (.graph + .properties); the .offsets file is not published and is rebuilt by WebGraph
- **To an edge list:** Needs a WebGraph reader: the optional webgraph feature of issue #720 (webgraph-rs), or the Java WebGraph tools (for example ArcListASCIIGraph) to write an arc list.
- **Counts:** nodes and arcs from twitter-2010.properties.
- **Licence / terms:** No licence stated by LAW. LAW asks to acknowledge WebGraph and LLP when publishing results; the crawl is by Kwak et al.
- **Use:** local only
- **Cite:** H. Kwak, C. Lee, H. Park, S. Moon. What is Twitter, a social network or a news media? WWW 2010. Plus WebGraph (Boldi, Vigna, WWW 2004) and LLP (Boldi, Rosa, Santini, Vigna, WWW 2011).
- **Notes:** Reading it needs the optional webgraph feature (issue #720). SHA-256 computed from the lab's copy ($EVERYGRAPH_DATA/raw); its MD5 equals the one LAW publishes in twitter-2010.md5sums, for both files. The direction of an arc (follower to followed or the reverse) is as described by LAW; not checked here.
- **Not verified:** licence
- **File:** [`twitter-2010.graph`](http://data.law.di.unimi.it/webdata/twitter-2010/twitter-2010.graph), 2591013817 bytes, SHA-256 `e29ef53ba00f9dd441e142454745f4bb1c4274d19815b2983b5d7e640f9e58bb`
- **File:** [`twitter-2010.properties`](http://data.law.di.unimi.it/webdata/twitter-2010/twitter-2010.properties), 1272 bytes, SHA-256 `79fa8752cc95cc1e9ae7aec455c0076d490d5e9f9b883262fa7d357e0076543c`

### `uk-2005`

Web crawl of the .uk domain, 2005 (LAW uk-2005)

- **Format:** WebGraph BVGraph (.graph + .properties); the .offsets file is not published and is rebuilt by WebGraph
- **To an edge list:** Needs a WebGraph reader: the optional webgraph feature of issue #720 (webgraph-rs), or the Java WebGraph tools to write an arc list.
- **Counts:** nodes and arcs from uk-2005.properties.
- **Licence / terms:** No licence stated by LAW. LAW asks to acknowledge WebGraph, LLP and UbiCrawler when publishing results.
- **Use:** local only
- **Cite:** WebGraph (Boldi, Vigna, WWW 2004), LLP (Boldi, Rosa, Santini, Vigna, WWW 2011), UbiCrawler (Boldi, Codenotti, Santini, Vigna, 2004).
- **Notes:** Reading it needs the optional webgraph feature (issue #720). Downloaded fresh; MD5 equals the one LAW publishes in uk-2005.md5sums, for both files.
- **Not verified:** licence
- **File:** [`uk-2005.graph`](http://data.law.di.unimi.it/webdata/uk-2005/uk-2005.graph), 209998792 bytes, SHA-256 `a73fff765e2bc1c34def5162a28831781a2c7bba7beb4472d54bd15a923b5fad`
- **File:** [`uk-2005.properties`](http://data.law.di.unimi.it/webdata/uk-2005/uk-2005.properties), 1211 bytes, SHA-256 `ff495767649fe1c00caeebca55eef506c7d6e94b4aa7aada7d7e400979c1a900`

### `europe-osm`

European road network from OpenStreetMap, largest strongly connected component (DIMACS10 europe.osm)

- **Format:** SuiteSparse Matrix Market archive, tar.gz: europe_osm/europe_osm.mtx is a symmetric pattern matrix, '%' comment lines, a line 'n n m', then 'i j' per undirected edge (ids from 1); europe_osm_coord.mtx holds the coordinates
- **To an edge list:** `python3 -I datasets/to_edge_list.py mtx europe_osm.tar.gz` writes 'source	target', one line per undirected edge.
- **Counts:** Undirected edges, from the DIMACS10 street-networks page; the Matrix Market header says 50912018 50912018 54054660 (rows, columns, entries).
- **Licence / terms:** Derived from OpenStreetMap data (Geofabrik extract, March 2010). OpenStreetMap data of that date was published under CC BY-SA 2.0 (OpenStreetMap moved to the ODbL 1.0 in 2012); the DIMACS10 page states no terms of its own.
- **Use:** open
- **Cite:** D. A. Bader, H. Meyerhenke, P. Sanders, D. Wagner (eds.). Graph Partitioning and Graph Clustering. 10th DIMACS Implementation Challenge, Contemporary Mathematics 588, 2013. Map data (c) OpenStreetMap contributors.
- **Notes:** The SuiteSparse copy of the DIMACS10 graph. The original METIS file at Georgia Tech (sites.cc.gatech.edu/dimacs10/archive/data/streets/europe.osm.graph.bz2) answered 403 on 2026-12-01; the SuiteSparse host answered 403 from mid-October to late November 2026. Use by anyone: CC BY-SA 2.0 and the ODbL both allow it, with attribution and share-alike; which of the two binds this 2010 extract today does not change that.
- **File:** [`europe_osm.tar.gz`](https://sparse.tamu.edu/MM/DIMACS10/europe_osm.tar.gz), 543648237 bytes, SHA-256 `22cfb3e6bf0c89193414c4310dbcf51266632c943c420728386d8ebaee1282af`

### `sx-stackoverflow`

Stack Overflow interactions (answers and comments) with timestamps (SNAP sx-stackoverflow)

- **Format:** Edge list, gzip, no header: 'SRC TGT UNIXTS' per line (space-separated)
- **To an edge list:** gunzip. Each line is one interaction u -> v at time t (u answered or commented on v's post); parallel edges are real. Ids are Stack Overflow user ids: remap.
- **Counts:** Edges are temporal edges; SNAP also lists 36,233,450 edges in the static graph, over 2,774 days. Checked on the file: 63,497,050 lines.
- **Licence / terms:** No licence stated by SNAP for the graph. It is derived from the Stack Exchange Data Dump, whose archive.org page gives the licence as CC BY-SA 4.0.
- **Use:** open
- **Cite:** A. Paranjape, A. R. Benson, J. Leskovec. Motifs in Temporal Networks. WSDM, 2017.
- **Notes:** The large transaction-style edge list of the registry: a timestamped interaction multigraph. Use by anyone: if CC BY-SA carries over to the derived graph, it allows use with attribution and share-alike; if it does not, the graph carries no terms of its own.
- **File:** [`sx-stackoverflow.txt.gz`](https://snap.stanford.edu/data/sx-stackoverflow.txt.gz), 529869668 bytes, SHA-256 `fc04264de1652bbf91c10eb8ec2465df082fc0aec2012e5f4a8edc6400f0d7a3`

### `cit-patents`

Citations between U.S. patents granted 1975-1999 (SNAP cit-Patents)

- **Format:** SNAP edge list, gzip: '#' comment header, then 'FromNodeId\tToNodeId' per line (citing -> cited)
- **To an edge list:** gunzip, drop '#' lines. Ids are patent numbers, not contiguous: remap. Ingest with --directed.
- **Counts:** Nodes and directed edges, as published on the page.
- **Licence / terms:** No licence stated by SNAP. SNAP asks that the dataset be cited.
- **Use:** local only
- **Cite:** J. Leskovec, J. Kleinberg, C. Faloutsos. Graphs over Time: Densification Laws, Shrinking Diameters and Possible Explanations. KDD, 2005. Data from the NBER (B. H. Hall, A. B. Jaffe, M. Trajtenberg).
- **Notes:** The citation/DAG graph of the validation matrix: a patent cites older patents, so the graph is nearly acyclic.
- **Not verified:** licence
- **File:** [`cit-Patents.txt.gz`](https://snap.stanford.edu/data/cit-Patents.txt.gz), 85139832 bytes, SHA-256 `9d05955aa997fbc84953c9eb7786675af80336a356404e75dc18aaa90d3553b0`

### `usa-road-d-usa`

Full U.S. road network with distances (9th DIMACS challenge USA-road-d.USA)

- **Format:** DIMACS shortest-path graph, gzip: 'c' comment lines, 'p sp n m', then 'a u v w' per arc (ids from 1, w a distance)
- **To an edge list:** `python3 -I datasets/to_edge_list.py dimacs-gr USA-road-d.USA.gr.gz` writes 'from\tto\tweight'; ingest it with --directed --weight weight.
- **Counts:** Arcs, from the file's 'p sp' line and the challenge page; every road is listed in both directions.
- **Licence / terms:** Derived from the U.S. Census Bureau's TIGER/Line data, a work of the U.S. federal government and in the public domain in the United States (17 U.S.C. 105). The DIMACS challenge pages state no terms of their own.
- **Use:** open
- **Cite:** C. Demetrescu, A. V. Goldberg, D. S. Johnson (eds.). The Shortest Path Problem: Ninth DIMACS Implementation Challenge. DIMACS Series 74, AMS, 2009.
- **Notes:** The challenge site (www.diag.uniroma1.it/challenge9) answers 404 for its data since 2026; the URL is the Internet Archive's unmodified capture ('id_') of the original file. The weights are real road lengths: the natural-weights graph of the validation matrix.
- **File:** [`USA-road-d.USA.gr.gz`](http://web.archive.org/web/20231119052609id_/http://www.diag.uniroma1.it/challenge9/data/USA-road-d/USA-road-d.USA.gr.gz), 351265214 bytes, SHA-256 `2b220d87d32171032d6afe6120c5ee05a5f7f82e36fc192b5108c281cb10a694`

### `dblp-author-paper`

Authors and their publications in the dblp computer science bibliography, release 2026-11-01

- **Format:** dblp XML, gzip: one record per publication with one <author> element per author
- **To an edge list:** `python3 -I datasets/to_edge_list.py dblp dblp-2026-11-01.xml.gz` writes 'author\tpaper', one line per author of each publication ('www' person records and 'data' records left out); ids are names and keys with an 'a:' or 'p:' prefix. Ingest with --ids string.
- **Counts:** Counted on the output of to_edge_list.py dblp, not published by dblp: 4,329,622 authors and 8,695,059 publications; 30,398,180 author-publication rows, 329 of them repeats (a name listed twice on one publication).
- **Licence / terms:** CC0 1.0: the dblp data is released under the Creative Commons CC0 1.0 Public Domain Dedication.
- **Use:** open
- **Cite:** dblp computer science bibliography, monthly snapshot release of November 2026. Schloss Dagstuhl, doi:10.4230/dblp.xml.2026-11-01.
- **Notes:** The real bipartite graph of the validation matrix (author - publication). A monthly release does not change after it is published; the live dblp.xml.gz does, daily.
- **Not verified:** nodes, edges
- **File:** [`dblp-2026-11-01.xml.gz`](https://drops.dagstuhl.de/storage/artifacts/dblp/xml/2026/dblp-2026-11-01.xml.gz), 1116142729 bytes, SHA-256 `0376ad019b216553faff0a14e1757b2d4c7a3b84c1beacf0511ef83695211b18`

### `sk-2005`

Web crawl of the .sk domain, 2005 (LAW sk-2005)

- **Format:** WebGraph BVGraph (.graph + .properties), nodes in crawl order; the .offsets file is not published and is rebuilt by WebGraph
- **To an edge list:** Needs a WebGraph reader: the optional webgraph feature of issue #720 (webgraph-rs), or the Java WebGraph tools (for example ArcListASCIIGraph) to write an arc list.
- **Counts:** nodes and arcs from sk-2005.properties.
- **Licence / terms:** No licence stated by LAW. LAW asks to acknowledge WebGraph, LLP and UbiCrawler when publishing results.
- **Use:** local only
- **Cite:** WebGraph (Boldi, Vigna, WWW 2004), LLP (Boldi, Rosa, Santini, Vigna, WWW 2011), UbiCrawler (Boldi, Codenotti, Santini, Vigna, 2004).
- **Notes:** The large web graph in crawl order of the validation matrix: 1.9 billion arcs, 19,119,653 of them loops. MD5 of both files equals the one LAW publishes in sk-2005.md5sums.
- **Not verified:** licence
- **File:** [`sk-2005.graph`](http://data.law.di.unimi.it/webdata/sk-2005/sk-2005.graph), 518037151 bytes, SHA-256 `099c4ba5abeb17a8f9d0bd8ecd5ae8eb012ad5e89f33aee8bf7ce280ed2b4d20`
- **File:** [`sk-2005.properties`](http://data.law.di.unimi.it/webdata/sk-2005/sk-2005.properties), 1247 bytes, SHA-256 `60552942d75a04a2a7c2514198a5210bf7d99699917843994390efc6d35c8cd0`

### `rmat-20-a250`

R-MAT, 2^20 ids, 16 rows per id, uniform random rows (a = b = c = d = 250): G(n, m) with repeats, seed 20261201

- **Format:** Edge list: '#' header, then 'u\tv' per row; rows may repeat and may be loops
- **To an edge list:** Drop '#' lines. Rows are R-MAT draws in generation order: ingest with --duplicates collapse and the default --self-loops drop to get the simple graph Graph500 uses.
- **Licence / terms:** Generated by everygraph-bench; no third-party terms.
- **Use:** open
- **Notes:** Nodes counts ids, some of them isolated; edges counts rows, with repeats and loops. One point of the skew sweep: the same size at a = 250, 450, 570 and 700.
- **File:** `rmat-20-a250.txt` (generated), 232882210 bytes, SHA-256 `8eb4bbd0c08a4e64338b403f1efc234068a4bb0034980d0e7965d8f0657d772a`

### `rmat-20-a450`

R-MAT, 2^20 ids, 16 rows per id, moderate skew (a = 450, b = c = 220), seed 20261201

- **Format:** Edge list: '#' header, then 'u\tv' per row; rows may repeat and may be loops
- **To an edge list:** Drop '#' lines. Rows are R-MAT draws in generation order: ingest with --duplicates collapse and the default --self-loops drop to get the simple graph Graph500 uses.
- **Licence / terms:** Generated by everygraph-bench; no third-party terms.
- **Use:** open
- **Notes:** Nodes counts ids, some of them isolated; edges counts rows, with repeats and loops. One point of the skew sweep: the same size at a = 250, 450, 570 and 700.
- **File:** `rmat-20-a450.txt` (generated), 232857799 bytes, SHA-256 `b342368f53a28c86d1291e9e401755a73b143a8df7b852702719a2fd79bb70bb`

### `rmat-20-a570`

R-MAT, 2^20 ids, 16 rows per id, the Graph500 parameters (a = 570, b = c = 190), seed 20261201

- **Format:** Edge list: '#' header, then 'u\tv' per row; rows may repeat and may be loops
- **To an edge list:** Drop '#' lines. Rows are R-MAT draws in generation order: ingest with --duplicates collapse and the default --self-loops drop to get the simple graph Graph500 uses.
- **Licence / terms:** Generated by everygraph-bench; no third-party terms.
- **Use:** open
- **Notes:** Nodes counts ids, some of them isolated; edges counts rows, with repeats and loops. One point of the skew sweep: the same size at a = 250, 450, 570 and 700.
- **File:** `rmat-20-a570.txt` (generated), 232847676 bytes, SHA-256 `57ae59eb57b6db6636e2f136550cf92a50759170c08fe91d29bff8cec9a13a4f`

### `rmat-20-a700`

R-MAT, 2^20 ids, 16 rows per id, strong skew (a = 700, b = c = 130), seed 20261201

- **Format:** Edge list: '#' header, then 'u\tv' per row; rows may repeat and may be loops
- **To an edge list:** Drop '#' lines. Rows are R-MAT draws in generation order: ingest with --duplicates collapse and the default --self-loops drop to get the simple graph Graph500 uses.
- **Licence / terms:** Generated by everygraph-bench; no third-party terms.
- **Use:** open
- **Notes:** Nodes counts ids, some of them isolated; edges counts rows, with repeats and loops. One point of the skew sweep: the same size at a = 250, 450, 570 and 700.
- **File:** `rmat-20-a700.txt` (generated), 232808446 bytes, SHA-256 `39ef5cc0bd85c76186e563a0bdd2bf18eb9164ad7b24f70f6d7caf16c2642ff2`

### `grid-1024x1024`

1024 x 1024 grid with 4-neighbourhoods

- **Format:** Edge list: '#' header, then 'u\tv' with u < v
- **To an edge list:** Drop '#' lines. Node r * 1024 + c is row r, column c.
- **Licence / terms:** Generated by everygraph-bench; no third-party terms.
- **Use:** open
- **File:** `grid-1024x1024.txt` (generated), 29083661 bytes, SHA-256 `8266bb0140ad949901df811db366100c807d2c5c4907b15192107a0f0a34cb57`

### `path-1m`

Path on 2^20 nodes

- **Format:** Edge list: '#' header, then 'u\tv' with u < v
- **To an edge list:** Drop '#' lines.
- **Licence / terms:** Generated by everygraph-bench; no third-party terms.
- **Use:** open
- **Notes:** Diameter 2^20 - 1: the worst case for level-synchronous traversals.
- **File:** `path-1048576.txt` (generated), 14555061 bytes, SHA-256 `99e2c626a6466e663f5f962b7a0331baf9764f65b0d0e2522cc945fb74ba225d`

### `forest-20`

Forest of small components: 2^20 nodes, components of at most 10,000 nodes, seed 20261201

- **Format:** Edge list: '#' header, then 'u\tv' with u < v
- **To an edge list:** Drop '#' lines.
- **Licence / terms:** Generated by everygraph-bench; no third-party terms.
- **Use:** open
- **Notes:** Many components and no giant one.
- **File:** `forest-20.txt` (generated), 17543695 bytes, SHA-256 `97255b8bf793d9b36d85ae9affe463afa62e8126e853be1eee86ed7e8183412b`

### `osm-italy-2026-01`

Italian road network with lengths, from the OpenStreetMap extract of Italy of 2026-01-01 (Geofabrik italy-260101)

- **Format:** OpenStreetMap PBF (protobuf blocks, zlib), dense nodes and ways
- **To an edge list:** `python3 -I datasets/to_edge_list.py osm-pbf italy-260101.osm.pbf` writes 'from\tto\tmetres': one arc per pair of consecutive nodes of each way whose highway tag is a road for cars (motorway to service, and their links), in each direction the oneway, junction and motorway tags allow, weighted by its great-circle length in metres. Ids are OpenStreetMap node ids (up to about 1.3 x 10^10). Ingest with --directed --weight metres.
- **Counts:** Arcs and the nodes they touch, counted by `everygraph ingest` on the converter's output (no self-loop; 91 arcs repeat because two ways share a segment, kept). OpenStreetMap publishes no graph counts. The arcs sum to 1.45 million km; 468 have length 0 (two nodes at one position).
- **Licence / terms:** Open Database License (ODbL) 1.0: OpenStreetMap data, (c) OpenStreetMap contributors. Use by anyone is allowed with attribution; a published derived database must be offered under the ODbL.
- **Use:** open
- **Cite:** Map data (c) OpenStreetMap contributors, https://www.openstreetmap.org/copyright. Extract by Geofabrik GmbH.
- **Notes:** The natural-weights road graph from OpenStreetMap of the validation matrix; usa-road-d-usa is the one from TIGER/Line. Geofabrik keeps the extract of each 1 January (italy-YYMMDD.osm.pbf) beside the daily one; the published MD5 is in italy-260101.osm.pbf.md5. Every node of a road way is a node of the graph, as in the DIMACS road graphs, so most nodes have degree 2. Fetched 2026-12-07.
- **File:** [`italy-260101.osm.pbf`](https://download.geofabrik.de/europe/italy/italy-260101.osm.pbf), 2144224195 bytes, SHA-256 `9d2b828fb2ae75c1bea253549a450e2dc4a42cb2abe20fcc9e13802458bf8d5b`

### `wdc-host-2012`

Host graph of the Web Data Commons hyperlink graph 2012, from the Common Crawl of 2012 (WDC sd-arc)

- **Format:** Arc file, gzip: 'u\tv' per line (host indices from 0, sorted), no header. The index file sd-index.gz (871,791,708 bytes) names each host; it is not needed for the graph and is not registered.
- **To an edge list:** None: `everygraph ingest sd-arc.gz --directed` reads it. Ingest reads gzip on one core; decompress once to read it faster.
- **Counts:** Arcs and the hosts they touch, counted by `everygraph ingest` on the arc file (it holds no self-loop; repeated arcs are kept). The page gives 101 million hosts and 2,043 million arcs: its host count includes the hosts of the index file that have no arc.
- **Licence / terms:** The page: 'The extracted data is provided according the same terms of use, disclaimer of warranties and limitation of liabilities that apply to the Common Crawl corpus.' The Common Crawl terms of use grant 'a limited, non-assignable, non-transferable, non-sublicensable, non-exclusive, limited license to access and use' the data: use, but no right to pass the data on.
- **Use:** local only
- **Cite:** R. Meusel, S. Vigna, O. Lehmberg, C. Bizer. Graph Structure in the Web - Revisited. WWW 2014 (Web Science Track).
- **Notes:** The web graph of REPORT section 8.1 at host level (each node a host, an arc when a page of one host links a page of another); the page graph (128 billion arcs) is not registered. Local only: the terms allow each user to use the data but not to sublicense it. Fetched 2026-12-07; the server sent Last-Modified 2014-05-20.
- **File:** [`sd-arc.gz`](https://data.dws.informatik.uni-mannheim.de/hyperlinkgraph/2012-08/sd-arc.gz), 9216059662 bytes, SHA-256 `75e42259997255927bdcd0967dbce915c2f57679f0b5297790dd8e82bd2e6863`

### `openalex-2026-10-08`

Citations made by the 8.46 million OpenAlex works of the snapshot partition updated_date=2026-10-08 (OpenAlex snapshot 2026-10-14)

- **Format:** OpenAlex works, gzipped JSON lines: one work per line, with 'id' (https://openalex.org/W...) and 'referenced_works' (the ids it cites)
- **To an edge list:** `python3 -I datasets/to_edge_list.py openalex DIR` reads every *.gz of DIR and writes 'from\tto', one arc per work and each of its referenced_works. Ids are the numbers of the OpenAlex ids (W2741809807 -> 2741809807). Ingest with --directed.
- **Counts:** Arcs (citing -> cited) and the works they touch, counted by `everygraph ingest` on the converter's output (52,225 self-citations dropped; no repeated arc). The snapshot manifest gives 8,460,979 works in the 25 files; the cited works are mostly outside them.
- **Licence / terms:** CC0 1.0 Universal: the snapshot bucket holds the CC0 legal code in LICENSE.txt, and OpenAlex states that its data is in the public domain.
- **Use:** open
- **Cite:** J. Priem, H. Piwowar, R. Orr. OpenAlex: A fully-open index of scholarly works, authors, venues, institutions, and concepts. arXiv:2205.01833, 2022.
- **Notes:** The OpenAlex citation graph of REPORT section 8.1. The whole snapshot is 675 GB of works (464.8 million), partitioned by the date OpenAlex last updated each work, not by field or year; any topical slice needs it all, which is over the 50 GB a dataset may download here. This slice is one whole partition (23.2 GB, 25 files) with the complete reference list of each of its works, so out-degrees are exact and in-degrees count only citations from the slice. Its works span all years and fields (a sample of 6,000 had 13 references per work on average, two thirds of works none). Chosen over larger partitions (2026-09-29: 34.9 GB, 17.9 million works, about 175 million arcs) to stay in tier-2 size. Snapshot files are replaced at each release: the URLs hold until the partition is rewritten; the Internet Archive does not keep them. Fetched 2026-12-07 over plain HTTPS from the public bucket, without an account.
- **File:** [`part_0000.gz`](https://openalex.s3.amazonaws.com/data/jsonl/works/updated_date=2026-10-08/part_0000.gz), 928439480 bytes, SHA-256 `6ec17852a9ae673c76cbaa19c5c758f82294bdc024b9a9adc0f5556ad32deff2`
- **File:** [`part_0001.gz`](https://openalex.s3.amazonaws.com/data/jsonl/works/updated_date=2026-10-08/part_0001.gz), 928346816 bytes, SHA-256 `156e9a515558a8a55d917c5a484c6fad82b679666bbfc259e545708d135fdc40`
- **File:** [`part_0002.gz`](https://openalex.s3.amazonaws.com/data/jsonl/works/updated_date=2026-10-08/part_0002.gz), 928120634 bytes, SHA-256 `37e6907fbf9adf5a6f4a7632434f39106859f565e813ca97f99aa17164044ccd`
- **File:** [`part_0003.gz`](https://openalex.s3.amazonaws.com/data/jsonl/works/updated_date=2026-10-08/part_0003.gz), 930604098 bytes, SHA-256 `2f731cfdce3d83e10a080d215bb8ec9e1ab498b5b15ed0537770a85cd31dae94`
- **File:** [`part_0004.gz`](https://openalex.s3.amazonaws.com/data/jsonl/works/updated_date=2026-10-08/part_0004.gz), 926534996 bytes, SHA-256 `6ac69bbd2980934c41f0069ec86d5e20be7067417e80a162f52b6a0ee548a106`
- **File:** [`part_0005.gz`](https://openalex.s3.amazonaws.com/data/jsonl/works/updated_date=2026-10-08/part_0005.gz), 936450501 bytes, SHA-256 `4952c0351d8cf910aec0ed81c65e5547df5d7899a6a2d7f4cea16bbc074fced0`
- **File:** [`part_0006.gz`](https://openalex.s3.amazonaws.com/data/jsonl/works/updated_date=2026-10-08/part_0006.gz), 934367137 bytes, SHA-256 `a8d57a474b6619db1d5a66225008d37069f4d956b162a0ae89fac6a1290a23de`
- **File:** [`part_0007.gz`](https://openalex.s3.amazonaws.com/data/jsonl/works/updated_date=2026-10-08/part_0007.gz), 923199171 bytes, SHA-256 `2550653c259a740da38fbee2a0ca85a502a35cc5a860b51039c6a7bac487f6b0`
- **File:** [`part_0008.gz`](https://openalex.s3.amazonaws.com/data/jsonl/works/updated_date=2026-10-08/part_0008.gz), 926053680 bytes, SHA-256 `05b6a40414ee3367a100bbd54ccf3498b7ff038e0e13493eaa6a8bff369dabcc`
- **File:** [`part_0009.gz`](https://openalex.s3.amazonaws.com/data/jsonl/works/updated_date=2026-10-08/part_0009.gz), 923318865 bytes, SHA-256 `0d8dd3ead8b2f2c46e05093c023ca0422a87f5f2b6fdeb581087e4ffd959181d`
- **File:** [`part_0010.gz`](https://openalex.s3.amazonaws.com/data/jsonl/works/updated_date=2026-10-08/part_0010.gz), 925103363 bytes, SHA-256 `e56545fe1adf0cce66254f79e0131f055e3bc6fafaaee05d8814a350a529c901`
- **File:** [`part_0011.gz`](https://openalex.s3.amazonaws.com/data/jsonl/works/updated_date=2026-10-08/part_0011.gz), 922991532 bytes, SHA-256 `c18074f600b85509298c9340eba7bfa619b0be853942824a6583bc915c05c0e6`
- **File:** [`part_0012.gz`](https://openalex.s3.amazonaws.com/data/jsonl/works/updated_date=2026-10-08/part_0012.gz), 928085638 bytes, SHA-256 `aa15020d066bdcb650ed259095ac85438bfed5e3737fc5419417c894a03507a7`
- **File:** [`part_0013.gz`](https://openalex.s3.amazonaws.com/data/jsonl/works/updated_date=2026-10-08/part_0013.gz), 936192771 bytes, SHA-256 `a5fb1c9cf8920a8b48dd597f2219811d24b156766c627cbd50a38a8cd6aa79db`
- **File:** [`part_0014.gz`](https://openalex.s3.amazonaws.com/data/jsonl/works/updated_date=2026-10-08/part_0014.gz), 923734900 bytes, SHA-256 `793f6b7469e1567fa86cf5e7e1fff801f5edb9dbdbe31c5901049451da37f2e5`
- **File:** [`part_0015.gz`](https://openalex.s3.amazonaws.com/data/jsonl/works/updated_date=2026-10-08/part_0015.gz), 932974006 bytes, SHA-256 `0a44fc119f5fc2b20abd11eb1fc52b55f3e77698bff0d4747a7227e1a06465f2`
- **File:** [`part_0016.gz`](https://openalex.s3.amazonaws.com/data/jsonl/works/updated_date=2026-10-08/part_0016.gz), 929572597 bytes, SHA-256 `20634781cdc8fcc7e765f92b86d4f3e03f4ff23bd90113d114d56cfaa6f2c2cb`
- **File:** [`part_0017.gz`](https://openalex.s3.amazonaws.com/data/jsonl/works/updated_date=2026-10-08/part_0017.gz), 923058337 bytes, SHA-256 `f43b9245f693a8dfc1eaed03a02cc2036ceede6051663d4a422cedd60ae118e3`
- **File:** [`part_0018.gz`](https://openalex.s3.amazonaws.com/data/jsonl/works/updated_date=2026-10-08/part_0018.gz), 929288422 bytes, SHA-256 `a73d2a43a4628d0b0c59196c760ce4c6e9be40f58b984d47f99ebd5b158d1762`
- **File:** [`part_0019.gz`](https://openalex.s3.amazonaws.com/data/jsonl/works/updated_date=2026-10-08/part_0019.gz), 931642811 bytes, SHA-256 `9e738ef8cbe2c8fffcae2241149f31750351f00509cb1c4b802d8d888a237c9a`
- **File:** [`part_0020.gz`](https://openalex.s3.amazonaws.com/data/jsonl/works/updated_date=2026-10-08/part_0020.gz), 932272617 bytes, SHA-256 `d4a09ad84588610c52e5429367b0e8111887e4da6348481d8622ff58c958a619`
- **File:** [`part_0021.gz`](https://openalex.s3.amazonaws.com/data/jsonl/works/updated_date=2026-10-08/part_0021.gz), 927262822 bytes, SHA-256 `95e3a455784c5c7a40bd818b76089401fedf7d162c296a768fc1f3c71f3610a0`
- **File:** [`part_0022.gz`](https://openalex.s3.amazonaws.com/data/jsonl/works/updated_date=2026-10-08/part_0022.gz), 922619069 bytes, SHA-256 `135f6a4273a79a9264b06f6d68fd3ac635b9dc49caa9604f1f20d99de0218927`
- **File:** [`part_0023.gz`](https://openalex.s3.amazonaws.com/data/jsonl/works/updated_date=2026-10-08/part_0023.gz), 928702080 bytes, SHA-256 `ea69208be53451ac3c65353c82ab6309325f8fa453b563d35bb03e857e63c32b`
- **File:** [`part_0024.gz`](https://openalex.s3.amazonaws.com/data/jsonl/works/updated_date=2026-10-08/part_0024.gz), 923330024 bytes, SHA-256 `b66e3f52e0fec2784468fd8d529099ba4ec1e1e1b265309824f1c83e9f93ddfb`

### `ldbc-test`

LDBC Graphalytics test graphs: example-directed, example-undirected and test-<algorithm>-<directed|undirected>

- **Format:** tar.zst per graph: <g>.properties, <g>.v (one vertex id per line), <g>.e ('u v' or 'u v w', space-separated), <g>-BFS, -CDLP, -LCC, -PR, -SSSP, -WCC ('id value' per line)
- **To an edge list:** unzstd, untar. <g>.e is the edge list; vertex ids are listed in <g>.v and are not contiguous. Undirected graphs list each edge once.
- **Counts:** Summed over the fourteen graphs (at most 50 vertices each), from their .properties files and equal to what the reader counted. directed and weighted are true for some of them: each graph's .properties file says which.
- **Licence / terms:** No licence stated by LDBC for the data sets (checked on the data-sets page, 2026-11-26). The LDBC fair-use policy applies to results: unaudited numbers must not be called LDBC Benchmark Results.
- **Use:** local only
- **Cite:** A. Iosup et al. The LDBC Graphalytics Benchmark. arXiv 2011.15028, v6, 2023.
- **Notes:** The test-* archives were updated on 2023-03-05 (Last-Modified), after the reference-output corrections of March 2023.
- **Not verified:** licence
- **File:** [`example-directed.tar.zst`](https://datasets.ldbcouncil.org/graphalytics/example-directed.tar.zst), 1104 bytes, SHA-256 `30e0dc9984fcd4334f88eef0f419c8f9d2ff3333403c0d49e2ea062f5c4891b4`
- **File:** [`example-undirected.tar.zst`](https://datasets.ldbcouncil.org/graphalytics/example-undirected.tar.zst), 1066 bytes, SHA-256 `69eb344d0d8438b6ee971378da3a2b3c623e0930393e2d5777e194091c3999ec`
- **File:** [`test-bfs-directed.tar.zst`](https://datasets.ldbcouncil.org/graphalytics/test-bfs-directed.tar.zst), 504 bytes, SHA-256 `70353ffe8aa953edf85d81e238089cfec808d1a2822a69293c7a7493f4c46916`
- **File:** [`test-bfs-undirected.tar.zst`](https://datasets.ldbcouncil.org/graphalytics/test-bfs-undirected.tar.zst), 504 bytes, SHA-256 `27c9748ab5c624c64aed3bf48fd937aaf67d480f676c6a4ff41b3822b0ed84f8`
- **File:** [`test-cdlp-directed.tar.zst`](https://datasets.ldbcouncil.org/graphalytics/test-cdlp-directed.tar.zst), 482 bytes, SHA-256 `d4d068edefa596dfd13074a8c15baa06d82009240ed42d9af5b260d88c1652d6`
- **File:** [`test-cdlp-undirected.tar.zst`](https://datasets.ldbcouncil.org/graphalytics/test-cdlp-undirected.tar.zst), 475 bytes, SHA-256 `0b8bdaed6bda7ecfa5c0d1018192e44dc7e1306f1c9bb20ffcd4a55ba57bc663`
- **File:** [`test-pr-directed.tar.zst`](https://datasets.ldbcouncil.org/graphalytics/test-pr-directed.tar.zst), 1635 bytes, SHA-256 `25dbd25c1bf0d9dc55ebdeb4d45299ccacc27c91feccc3e1d448ea8b82342374`
- **File:** [`test-pr-undirected.tar.zst`](https://datasets.ldbcouncil.org/graphalytics/test-pr-undirected.tar.zst), 1380 bytes, SHA-256 `49a67b0c1978f47f552f593d7ccc0b2e1bac383e29736efeb43d7e9aba74a9a0`
- **File:** [`test-lcc-directed.tar.zst`](https://datasets.ldbcouncil.org/graphalytics/test-lcc-directed.tar.zst), 490 bytes, SHA-256 `523ddca56a5d859c543e8f967c265b3b28637e8c86a0abb44a6a12bf8795a2c1`
- **File:** [`test-lcc-undirected.tar.zst`](https://datasets.ldbcouncil.org/graphalytics/test-lcc-undirected.tar.zst), 468 bytes, SHA-256 `c3b8ec5ea1a3f55382a10b23040d1dbf4e626cf8b96439f46d3d1d3f10a43710`
- **File:** [`test-wcc-directed.tar.zst`](https://datasets.ldbcouncil.org/graphalytics/test-wcc-directed.tar.zst), 433 bytes, SHA-256 `14d5f462fa9e77823756fc87f4fc85c3d906a4ebaa0ebecac0758ac07819541b`
- **File:** [`test-wcc-undirected.tar.zst`](https://datasets.ldbcouncil.org/graphalytics/test-wcc-undirected.tar.zst), 428 bytes, SHA-256 `c3d5f73b02a4a71db55ef0bedea9618dbb01f2429cf7068b1b7e741b00890d26`
- **File:** [`test-sssp-directed.tar.zst`](https://datasets.ldbcouncil.org/graphalytics/test-sssp-directed.tar.zst), 603 bytes, SHA-256 `97b6b72184e6137af271dd2f3088aa68452510e08b3cea98da860a378bfa9bb6`
- **File:** [`test-sssp-undirected.tar.zst`](https://datasets.ldbcouncil.org/graphalytics/test-sssp-undirected.tar.zst), 625 bytes, SHA-256 `908f7b9c12c4a7b3fb0836547b3cd49543448999ed450c575ede88f1149d7306`

### `ldbc-graph500-22`

LDBC Graphalytics graph500-22: Graph500 Kronecker generator, scale 22

- **Format:** tar.zst: graph500-22.properties, graph500-22.v (one vertex id per line), graph500-22.e ('u v' or 'u v w', space-separated), graph500-22-BFS, -CDLP, -LCC, -PR, -SSSP, -WCC ('id value' per line)
- **To an edge list:** unzstd, untar. graph500-22.e is the edge list, each undirected edge listed once; vertex ids are listed in graph500-22.v.
- **Counts:** From the .properties file (meta.vertices, meta.edges), and equal to what the oracle's LDBC reader counted on the .v and .e files.
- **Licence / terms:** No licence stated by LDBC for the data sets (checked on the data-sets page, 2026-11-26). The LDBC fair-use policy applies to results: unaudited numbers must not be called LDBC Benchmark Results.
- **Use:** local only
- **Cite:** A. Iosup et al. The LDBC Graphalytics Benchmark. arXiv 2011.15028, v6, 2023.
- **Notes:** Synthetic (Kronecker, Graph500 scale 22), generated by LDBC and published with reference outputs. Undirected. The .v file lists 2,396,657 of the 2^22 = 4,194,304 vertex ids of scale 22: vertices without edges are not in the data set.
- **Not verified:** licence
- **File:** [`graph500-22.tar.zst`](https://datasets.ldbcouncil.org/graphalytics/graph500-22.tar.zst), 212233822 bytes, SHA-256 `d88e1cb7ca83a2348a9a90d6796991c0a780ed1e3882bd85e36c50f3346ce074`

### `ldbc-dota-league`

LDBC Graphalytics dota-league: Dota 2 league players, edge weight = games played together

- **Format:** tar.zst: dota-league.properties, dota-league.v (one vertex id per line), dota-league.e ('u v' or 'u v w', space-separated), dota-league-BFS, -CDLP, -LCC, -PR, -SSSP, -WCC ('id value' per line)
- **To an edge list:** unzstd, untar. dota-league.e is the edge list, each undirected edge listed once; vertex ids are listed in dota-league.v.
- **Counts:** From the .properties file (meta.vertices, meta.edges), and equal to what the oracle's LDBC reader counted on the .v and .e files.
- **Licence / terms:** No licence stated by LDBC for the data sets (checked on the data-sets page, 2026-11-26). The LDBC fair-use policy applies to results: unaudited numbers must not be called LDBC Benchmark Results.
- **Use:** local only
- **Cite:** A. Iosup et al. The LDBC Graphalytics Benchmark. arXiv 2011.15028, v6, 2023.
- **Notes:** A real weighted graph from the Game Trace Archive, as packaged by LDBC with reference outputs.
- **Not verified:** licence
- **File:** [`dota-league.tar.zst`](https://datasets.ldbcouncil.org/graphalytics/dota-league.tar.zst), 119883349 bytes, SHA-256 `d83a92574e177b47fbcab951c8c0e1be3bb5674a18f3e7179f772bc60e72cb2d`

### `ldbc-com-friendster`

LDBC Graphalytics com-friendster: SNAP com-Friendster, as packaged by LDBC with reference outputs

- **Format:** tar.zst: com-friendster.properties, com-friendster.v (one vertex id per line), com-friendster.e ('u v' or 'u v w', space-separated), com-friendster-BFS, -CDLP, -LCC, -PR, -SSSP, -WCC ('id value' per line)
- **To an edge list:** unzstd, untar. com-friendster.e is the edge list, each undirected edge listed once; vertex ids are listed in com-friendster.v.
- **Counts:** From the .properties file (meta.vertices, meta.edges), and equal to what the oracle's LDBC reader counted on the .v and .e files.
- **Licence / terms:** No licence stated by LDBC for the data sets (checked on the data-sets page, 2026-11-26). The LDBC fair-use policy applies to results: unaudited numbers must not be called LDBC Benchmark Results.
- **Use:** local only
- **Cite:** A. Iosup et al. The LDBC Graphalytics Benchmark. arXiv 2011.15028, v6, 2023.
- **Notes:** The same graph as the `com-friendster` entry (SNAP), with LDBC's vertex file and reference outputs. SNAP terms also apply: SNAP asks that the dataset be cited.
- **Not verified:** licence
- **File:** [`com-friendster.tar.zst`](https://datasets.ldbcouncil.org/graphalytics/com-friendster.tar.zst), 7237160329 bytes, SHA-256 `f18cc17419453c68bac5174426ce5ab45c5d6973646c92651553c53b08638e03`

### `gsh-2015`

General host-level-sampled web crawl, 2015 (LAW gsh-2015)

- **Format:** WebGraph BVGraph (.graph + .properties); the .offsets file is not published and is rebuilt by WebGraph
- **To an edge list:** Needs a WebGraph reader: the optional webgraph feature of issue #720 (webgraph-rs). An arc list would be hundreds of GB: process it in BVGraph form.
- **Counts:** nodes and arcs from gsh-2015.properties: about 34 billion arcs.
- **Licence / terms:** No licence stated by LAW. LAW asks to acknowledge WebGraph, LLP and BUbiNG when publishing results.
- **Use:** local only
- **Cite:** WebGraph (Boldi, Vigna, WWW 2004), LLP (Boldi, Rosa, Santini, Vigna, WWW 2011), BUbiNG (Boldi, Marino, Santini, Vigna, 2018).
- **Notes:** Not downloaded (8.7 GB): SHA-256 is not pinned, so `fetch` needs --allow-unpinned and checks the MD5 that LAW publishes. Pin the SHA-256 it reports. LAW graphs above 10 billion arcs, as listed on 2026-11-25: uk-2014 (47.6 B arcs, 7.8 GB), gsh-2015 (33.9 B, 8.7 GB), clueweb12 (42.6 B, 11.9 GB), eu-2015 (91.8 B, 13.7 GB). gsh-2015 is chosen as a crawl not limited to one country domain; uk-2014 is the smaller download.
- **Not verified:** licence, sha256
- **File:** [`gsh-2015.graph`](http://data.law.di.unimi.it/webdata/gsh-2015/gsh-2015.graph), 8673000442 bytes, SHA-256 not pinned
- **File:** [`gsh-2015.properties`](http://data.law.di.unimi.it/webdata/gsh-2015/gsh-2015.properties), 1387 bytes, SHA-256 not pinned

### `forest-26`

Forest of small components: 2^26 nodes, components of at most 10,000 nodes, seed 20261130

- **Format:** Edge list: '#' header, then 'u\tv' with u < v
- **To an edge list:** Drop '#' lines.
- **Licence / terms:** Generated by everygraph-bench; no third-party terms.
- **Use:** open
- **Notes:** The scale graph without a giant component: about 12 million components. Same law as the lab's forest26 (g1tool), not the same bytes.
- **File:** `forest-26.txt` (generated), 1427663861 bytes, SHA-256 `432bd70e37d865a9f07b22359426f7fb85c71b5d3a42266743d680334e2cd2a4`

### `kron-25`

R-MAT, 2^25 ids, 16 rows per id, a = 450, b = c = 220, seed 20261130

- **Format:** Edge list: '#' header, then 'u\tv' per row; rows may repeat and may be loops
- **To an edge list:** Drop '#' lines. Rows are R-MAT draws in generation order: ingest with --duplicates collapse and the default --self-loops drop to get the simple graph Graph500 uses.
- **Licence / terms:** Generated by everygraph-bench; no third-party terms.
- **Use:** open
- **Notes:** Nodes counts ids, some of them isolated; edges counts rows, with repeats and loops. The skewed graph at scale: about 537 million rows. Same parameters as the lab's kron25 (g1tool), not the same bytes.
- **File:** `kron-25.txt` (generated), 9308377495 bytes, SHA-256 `91d96d159164fcd90af5b78c44d9634a4dc78819f30df37dfda590ef76aa89ec`

### `path-29`

Path on 2^29 nodes

- **Format:** Edge list: '#' header, then 'u\tv' with u < v
- **To an edge list:** Drop '#' lines.
- **Licence / terms:** Generated by everygraph-bench; no third-party terms.
- **Use:** open
- **Notes:** Above 2^27 nodes, with local access: the scale subset of the validation matrix. The path of the review's r8 E1, without its repeated pair.
- **File:** `path-536870912.txt` (generated), 10515196089 bytes, SHA-256 `3ce52fd080fa55abe2a9905718be5bb2e8e1a5ba3c3d4936cb4304824c8f1cb0`

### `uniform-29`

Uniform random graph: R-MAT, 2^29 ids, 3 rows per id, a = b = c = 250, seed 20261201

- **Format:** Edge list: '#' header, then 'u\tv' per row; rows may repeat and may be loops
- **To an edge list:** Drop '#' lines. Both ends of a row are uniform over the ids: ingest with --duplicates collapse and the default --self-loops drop.
- **Licence / terms:** Generated by everygraph-bench; no third-party terms.
- **Use:** open
- **Notes:** Nodes counts ids, about 0.25% of them never drawn; edges counts rows, with repeats and loops. Above 2^27 nodes, with random access: the scale subset of the validation matrix, as the uniform graph of the review's r8 E1 (6 entries per node).
- **File:** `uniform-29.txt` (generated), 31545586136 bytes, SHA-256 `2808e3923829f4195719efaa0623bc982a443683333c1e901b2e8ed9f3e855f8`

### `rmat-29`

R-MAT, 2^29 ids, 8 rows per id, the Graph500 parameters (a = 570, b = c = 190), seed 20261201

- **Format:** Edge list: '#' header, then 'u\tv' per row; rows may repeat and may be loops
- **To an edge list:** Drop '#' lines. Rows are R-MAT draws in generation order: ingest with --duplicates collapse and the default --self-loops drop to get the simple graph Graph500 uses.
- **Licence / terms:** Generated by everygraph-bench; no third-party terms.
- **Use:** open
- **Notes:** Nodes counts ids, of which about 191 million are drawn (expected from the parameters); edges counts rows, with repeats and loops. Above 2^27 nodes with Graph500 skew: the scale subset of the validation matrix. At 2^28 ids and 16 rows per id only about 121 million ids are drawn, below 2^27, hence 2^29 ids at 8 rows per id.
- **File:** `rmat-29.txt` (generated), 84121391321 bytes, SHA-256 `9a369f5dedfba9d137750c2594a59e8c0682fbb7bd94d26e0620105a867403ef`

<!-- END GENERATED -->
