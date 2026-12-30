#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# The Python package (crates/everygraph-py): builds the abi3 extension with maturin into a
# fresh virtual environment, and runs its tests with pytest (NetworkX as the oracle, and
# the user stories the package covers), after checking the stubs of the methods made from
# the registry, and beside the command (tests/test_surfaces.py). The versions are pinned,
# as every tool of CI is.
#
#   tools/check_python_package.sh        (needs uv; run under a hard memory limit locally)
set -euo pipefail
cd "$(dirname "$0")/.."
# On CI the venv goes under $RUNNER_TEMP: the Rust cache restores target/ only in part,
# and a half-restored venv breaks the install.
venv=${RUNNER_TEMP:-$PWD/target}/py-check
uv venv -q --clear "$venv"
export VIRTUAL_ENV=$venv
index=${UV_DEFAULT_INDEX:-${UV_INDEX_URL:-https://pypi.org/simple}}
install() {
  uv pip install -q maturin==1.16.0 pytest==9.2.0 networkx==3.7 scipy==1.18.1 pyarrow==26.0.1 \
    polars==2.2.0 pandas==3.1.1 duckdb==2.0.1 jsonschema==4.26.0 numpy==2.5.5 mypy==2.5.0
}
if ! install; then
  echo "uv pip install failed; trying once more in 10 s" >&2
  sleep 10
  install || { echo "FAILED: could not install the test packages from $index" >&2; exit 1; }
fi
"$venv/bin/maturin" develop --uv -q -m crates/everygraph-py/Cargo.toml
# The stubs of the methods made from the registry are those the registry gives now.
"$venv/bin/python" tools/python_stubs.py --check
# The package has py.typed: a program that uses it passes a type checker, with the types that it gives.
"$venv/bin/python" -m mypy --python-executable "$venv/bin/python" crates/everygraph-py/tests/typed.py
# The command, which tests/test_surfaces.py runs beside Python on the same files.
cargo build -q -p everygraph-cli --locked
export EVERYGRAPH_CLI=${CARGO_TARGET_DIR:-$PWD/target}/debug/everygraph
# On a disk: scratch in a /tmp that is held in memory counts against a test's budget (P-18).
export TMPDIR=$PWD/target/py-tmp
mkdir -p "$TMPDIR"
# SIGINT back to its default: a check started from a background shell ignores it, and the
# Ctrl-C tests then wait for a stop that never comes.
env --default-signal=INT RAYON_NUM_THREADS="${RAYON_NUM_THREADS:-8}" \
  "$venv/bin/python" -m pytest -q crates/everygraph-py/tests
