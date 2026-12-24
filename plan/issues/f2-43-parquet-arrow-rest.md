---
title: Parquet datasets and Arrow batches reach the build as their writers make them
milestone: F2 · Engine on every machine
labels: type:feature, area:ingest, P1, risk:medium, size:M, later
---
**Goal.** Tabular input arrives in the forms production tools write: Arrow record batches from Python, node tables, dictionary-encoded keys, multi-file datasets, and the page codecs their writers use. Typed, edge-type and cold edge columns are {{#f2-55-property-columns-round-trip}}'s (split 2026-12-08: one lane each). Split out of {{#m2-06-parquet-reader}} on 2026-12-06; that issue keeps the build's Parquet path and the gap to DuckDB.

**Context.** The bounded Parquet reader (`everygraph_ingest::parquet`, PR #643) reads edge tables with row groups in parallel and column projection. The type and extra columns are read as bytes, other column types are refused, and LZ4 (`LZ4_RAW`) and Brotli pages are refused. Polars, pandas and DuckDB hand over Arrow batches with no copy.

**Acceptance criteria**
- [ ] Arrow record batches are accepted directly (the Python path)
- [ ] Node tables: an optional table of node ids with property columns, including isolates
- [ ] Dictionary pages map each distinct key once ({{#m2-07-id-mapping}})
- [ ] Multi-file datasets (globs, hive-style directories)
- [ ] LZ4 (`LZ4_RAW`) and Brotli pages are read, if a production writer's default needs them (DuckDB, Spark, pyarrow and Polars default to Snappy or zstd); otherwise the refusal stays and its reason is recorded

**Depends on** {{#m2-06-parquet-reader}}, {{#m2-10-property-columns}}
