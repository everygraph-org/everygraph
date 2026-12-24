#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# The baseline of one commit (docs/close.md, step 2): hashes that a change
# which must not change the product keeps equal. Two commits compare with `diff`.
#
#   tools/baseline.sh COMMIT      writes bench/results/close/<12-digit commit>.txt
#
# It builds the release command line and the oracle at COMMIT in a worktree of its own
# under the scratch area ($EVERYGRAPH_SCRATCH, default the `scratch` beside
# $EVERYGRAPH_DATA), then, under a memory scope (BASELINE_MEMORY, default 8G), on the
# oracle's CI corpus and four medium graphs of the registry:
#
#   eg       the built .eg at threads 1 and 4 and budgets 128MB and 1GB; the four builds
#            must be equal. The hash skips what the provenance records say of the host:
#            when the build started and finished, the input's modification time and the
#            directory of its path. Only these bytes change from build to build.
#   explain  `explain CALL --json` at 17MB, 24MB and 1GB, 4 threads, without what
#            describes the host (`machine`, `machine_memory_bytes`, a disk's
#            `free_bytes`, the free memory the page cache had); a plan that does not
#            fit is an `explain` line too
#   plan     `run CALL --dry-run --json`, the same way
#   result   `run CALL --out result.csv` at 24MB and 1GB, each budget on its own copy of
#            the graph
#   error    the error document in place of any of these. Only two are answers:
#            InsufficientBudget below 1GB, and Unsupported (a weight column, today)
#   corpus   the oracle's CI corpus itself, so a changed generator shows as itself
#   golden   each file of crates/*/tests/golden/ (the tests check the transcripts)
#
# A CALL is each operation of `everygraph --json-usage`, with a node argument when one is
# required (the first source of the input; none on a graph without edges), each of its
# flags that selects another entry on a directed graph, and its `--no-weight` on a graph
# with weights. A line is `kind name parameters hash` (the first 16 hex digits of a
# SHA-256). The script knows every line it must write before it runs anything, and fails
# unless it wrote exactly those. On a failure the worktree and the work directory stay,
# for a look; the next run reuses the worktree.
set -euo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"
[[ $# -eq 1 ]] || { echo "usage: tools/baseline.sh COMMIT" >&2; exit 2; }
: "${EVERYGRAPH_DATA:?set EVERYGRAPH_DATA to the dataset directory}"
commit=$(git -C "$repo" rev-parse --verify "$1^{commit}")
short=${commit:0:12}
scratch=${EVERYGRAPH_SCRATCH:-$(dirname "$EVERYGRAPH_DATA")/scratch}
wt=$scratch/baseline-$short
work=$scratch/baseline-work-$short
out=$repo/bench/results/close/$short.txt
start=$SECONDS

if [[ -d $wt ]]; then
  [[ $(git -C "$wt" rev-parse HEAD) == "$commit" ]] || { echo "$wt is not at $commit" >&2; exit 1; }
else
  git -C "$repo" worktree add -q --detach "$wt" "$commit"
fi
target=${CARGO_TARGET_DIR:-$wt/target}
(cd "$wt" && CARGO_TARGET_DIR=$target cargo build -q --release --locked -p everygraph-cli -p everygraph-oracle)
echo "baseline: built $short in $((SECONDS - start)) s"

rm -rf "$work"
mkdir -p "$work" "$(dirname "$out")"
scope=()
command -v systemd-run >/dev/null &&
  scope=(systemd-run --user --scope -q -p "MemoryMax=${BASELINE_MEMORY:-8G}" -p MemorySwapMax=0 -p OOMPolicy=continue)
"${scope[@]}" python3 -I - "$repo" "$wt" "$target/release" "$work" "$work/lines.txt" <<'PY'
import concurrent.futures, glob, gzip, hashlib, json, os, shutil, struct, subprocess, sys, tomllib

repo, wt, release, work, out = sys.argv[1:]
sys.path.insert(0, os.path.join(repo, "tools"))
import eg_container  # noqa: E402

CLI = os.path.join(release, "everygraph")
GRAPHS = ["soc-epinions1", "web-google", "roadnet-ca", "com-youtube"]
BUILDS = [(1, "128MB"), (4, "128MB"), (1, "1GB"), (4, "1GB")]
DOCS = ["17MB", "24MB", "1GB"]
RUNS = ["24MB", "1GB"]
LARGE = "1GB"


class Failed(Exception):
    pass


def digest(data):
    return hashlib.sha256(data).hexdigest()[:16]


def canonical(doc):
    return json.dumps(doc, sort_keys=True, separators=(",", ":")).encode()


def timeless(record):
    """A provenance record (docs/spec/eg-container.md § 6) without what changes from build
    to build: its times, each input's modification time and the directory of its path."""
    d = bytearray(record)
    d[16:32] = bytes(16)  # started, finished
    at = 32

    def skip():
        nonlocal at
        at += 4 + struct.unpack_from("<I", d, at)[0]

    skip(), skip()  # engine, operation
    inputs = struct.unpack_from("<I", d, at)[0]
    at += 4
    for _ in range(inputs):
        start = at
        skip()  # name
        name = os.path.basename(d[start + 4:at].decode()).encode()
        d[start:at] = struct.pack("<I", len(name)) + name
        at = start + 4 + len(name)
        d[at + 8:at + 16] = bytes(8)  # modified; the length stays
        at += 16
        skip(), skip()  # algorithm, digest
    return bytes(d)


def eg_hash(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        _, _, _, found = eg_container.open_container(f)
        for name, kind, codec, offset, length, _, prov in found:
            f.seek(offset)
            data = f.read(length)
            place = f"{offset}\0{length}"
            if kind == 1:
                data, place = timeless(data), ""  # a record's length follows its path
            h.update(f"{name}\0{kind}\0{codec}\0{place}\0{prov}\0".encode())
            h.update(hashlib.sha256(data).digest())
    return h.hexdigest()[:16]


def cli(args, cwd):
    p = subprocess.run([CLI, *args], cwd=cwd, capture_output=True)
    try:
        doc = json.loads(p.stdout)
    except ValueError:
        raise Failed(f"{' '.join(args)} in {cwd}: exit {p.returncode}, no JSON\n{p.stderr.decode()[-2000:]}")
    # A refusal exits non-zero with an error document, or with a plan that does not fit.
    if (p.returncode == 0) == ("error" in doc or bool(doc.get("refusal"))):
        raise Failed(f"{' '.join(args)} in {cwd}: exit {p.returncode} with {p.stdout[:300]!r}")
    return doc


def usage():
    doc = json.loads(subprocess.run([CLI, "--json-usage"], check=True, capture_output=True).stdout)
    ops = []
    for op in doc["operations"]:
        node = any(p["type"] == "node" and p["required"] for p in op["params"])
        off = [p["off"] for p in op["params"] if p["name"] == "weight" and "off" in p]
        ops.append((op["name"], node, [f["option"] for _, f in op["flags"]], off))
    return ops


def calls(ops, directed, weighted, node):
    out = []
    for name, needs_node, flags, off in ops:
        if needs_node and node is None:
            continue
        base = [name] + ([node] if needs_node else [])
        out.append((name + (f":{node}" if needs_node else ""), base, []))
        if directed:
            out += [(name + flag.replace("--", "+"), base, [flag]) for flag in flags]
        if weighted:
            out += [(name + flag.replace("--", "+"), base, [flag]) for flag in off]
    return out


def expected(name, cs):
    keys = [("eg", name, "threads=1,4;memory=128MB,1GB")]
    for label, _, _ in cs:
        for m in DOCS:
            keys += [("explain", name, f"call={label};memory={m}"), ("plan", name, f"call={label};memory={m}")]
        keys += [("result", name, f"call={label};memory={m}") for m in RUNS]
    return keys


def refused(doc, memory, what):
    """Only these refusals are the product's answer: a short budget below the large one,
    or an operation the graph does not support (a weight column, today)."""
    if not (doc["error"] == "Unsupported" or doc["error"] == "InsufficientBudget" and memory != LARGE):
        raise Failed(f"{what} at {memory}: {doc['error']}: {doc.get('message')}")


HOST = ("machine", "machine_memory_bytes", "free_bytes")


def strip(doc):
    """The document without what describes this host. A regime chosen because the page
    cache keeps the graph names the free memory it saw: the choice stays, its amount goes."""
    if isinstance(doc, dict):
        d = {k: strip(v) for k, v in doc.items() if k not in HOST}
        if isinstance(d.get("because"), dict) and d["because"].get("code") == "cache_keeps":
            d["because"] = {"code": "cache_keeps"}
            d.pop("reason", None)
        return d
    if isinstance(doc, list):
        return [strip(v) for v in doc]
    return doc


def line(kind, name, params, h):
    return f"{kind} {name} {params} {h}"


def graph(job):
    """Every line of one graph, keyed as `expected` keys them."""
    name, source, ingest, cs = job
    d = os.path.join(work, name)
    lines = {}
    hashes = set()
    for t, m in BUILDS:
        eg = f"t{t}-{m}.eg"
        cli(["ingest", source, *ingest, "--out", eg, "-t", str(t), "-m", m, "--json"], d)
        hashes.add(eg_hash(os.path.join(d, eg)))
    if len(hashes) != 1:
        raise Failed(f"{name}: the builds differ: {sorted(hashes)}")
    key = ("eg", name, "threads=1,4;memory=128MB,1GB")
    lines[key] = line(*key, hashes.pop())
    g = "g.eg"
    os.rename(os.path.join(d, f"t1-{BUILDS[0][1]}.eg"), os.path.join(d, g))
    for label, base, flags in cs:
        args = [base[0], g, *base[1:], *flags, "-t", "4", "--json"]
        for m in DOCS:
            for kind, extra in (("explain", []), ("plan", ["--dry-run"])):
                verb = "explain" if kind == "explain" else "run"
                doc = cli([verb, *args, "-m", m, *extra], d)
                key = (kind, name, f"call={label};memory={m}")
                shown = key
                if "error" in doc:
                    refused(doc, m, f"{name} {verb} {label}")
                    shown = ("error", name, f"call={label};memory={m};via={kind}")
                lines[key] = line(*shown, digest(canonical(strip(doc))))
    for m in RUNS:
        copy = f"r-{m}.eg"
        shutil.copyfile(os.path.join(d, g), os.path.join(d, copy))
        for label, base, flags in cs:
            doc = cli(["run", base[0], copy, *base[1:], *flags, "-t", "4", "-m", m,
                       "--out", "result.csv", "--overwrite", "--json"], d)
            key = ("result", name, f"call={label};memory={m}")
            if "error" in doc:
                refused(doc, m, f"{name} run {label}")
                lines[key] = line("error", name, f"call={label};memory={m};via=result", digest(canonical(strip(doc))))
                continue
            with open(os.path.join(d, "result.csv"), "rb") as f:
                lines[key] = line(*key, digest(f.read()))
    shutil.rmtree(d)
    return lines


def main():
    ops = usage()
    jobs = []
    with open(os.path.join(repo, "datasets", "datasets.toml"), "rb") as f:
        registry = {e["name"]: e for e in tomllib.load(f)["dataset"]}
    data = os.environ["EVERYGRAPH_DATA"]
    for name in GRAPHS:
        entry = registry[name]
        file = entry["file"][0]["name"]
        d = os.path.join(work, name)
        os.makedirs(d)
        os.symlink(os.path.join(data, name, file), os.path.join(d, file))
        with gzip.open(os.path.join(d, file), "rt") as f:
            node = next(line for line in f if not line.startswith("#")).split()[0]
        directed = entry["directed"]
        jobs.append((name, file, ["--directed" if directed else "--undirected"], calls(ops, directed, False, node)))

    corpus = os.path.join(work, "corpus")
    subprocess.run([os.path.join(release, "everygraph-oracle"), "corpus", "--tier", "ci", "--out", corpus],
                   check=True, capture_output=True)
    h = hashlib.sha256()
    for path in sorted(glob.glob(os.path.join(corpus, "*", "*"))):
        with open(path, "rb") as f:
            h.update(os.path.relpath(path, corpus).encode() + b"\0" + hashlib.sha256(f.read()).digest())
    lines = {("corpus", "ci", "-"): line("corpus", "ci", "-", h.hexdigest()[:16])}
    for spec in sorted(glob.glob(os.path.join(corpus, "*", "graph.json"))):
        g = json.load(open(spec))
        d = os.path.join(work, g["name"])
        os.makedirs(d)
        with open(os.path.join(os.path.dirname(spec), "edges.tsv")) as f:
            header, *rows = f.read().splitlines()
        # The oracle's header is a comment (`# src dst ...`); the command line reads names
        # from a plain first line.
        with open(os.path.join(d, "edges.tsv"), "w") as f:
            f.write("\n".join([header.removeprefix("# "), *rows]) + "\n")
        sem = g["semantics"]
        ingest = ["--directed" if g["directed"] else "--undirected",
                  "--self-loops", sem["self_loops"], "--duplicates", sem["duplicates"]]
        for column in ("weight", "time"):
            if column in g["columns"]:
                ingest += [f"--{column}", column]
        node = rows[0].split("\t")[0] if rows else None
        jobs.append((g["name"], "edges.tsv", ingest, calls(ops, g["directed"], "weight" in g["columns"], node)))

    want = {("corpus", "ci", "-")}
    for name, _, _, cs in jobs:
        want |= set(expected(name, cs))
    golden = sorted(glob.glob(os.path.join(wt, "crates", "*", "tests", "golden", "*")))
    for path in golden:
        key = ("golden", os.path.relpath(path, os.path.join(wt, "crates")).replace("/tests/golden/", "/"), "-")
        want.add(key)
        with open(path, "rb") as f:
            lines[key] = line(*key, digest(f.read()))

    failures = []
    with concurrent.futures.ThreadPoolExecutor(int(os.environ.get("BASELINE_JOBS", "8"))) as pool:
        for future in concurrent.futures.as_completed([pool.submit(graph, j) for j in jobs]):
            try:
                lines.update(future.result())
            except Failed as e:
                failures.append(str(e))
    for f in failures:
        print("FAILED:", f, file=sys.stderr)
    # Each line has its slot; an `error` line takes the slot of the call that refused.
    missing = want - set(lines)
    if missing or len(lines) != len(want):
        failures.append(f"{len(missing)} of {len(want)} lines missing, for example {sorted(missing)[:3]}")
        print("FAILED:", failures[-1], file=sys.stderr)
    with open(out, "w") as f:
        f.writelines(sorted(v + "\n" for v in lines.values()))
    errors = sum(v.startswith("error ") for v in lines.values())
    print(f"baseline: {len(lines)} lines ({errors} refusals) for {len(jobs)} graphs and {len(golden)} golden files")
    sys.exit(1 if failures else 0)


main()
PY
mv "$work/lines.txt" "$out"
rm -rf "$work"
git -C "$repo" worktree remove --force "$wt"
echo "baseline: wrote $out in $((SECONDS - start)) s"
