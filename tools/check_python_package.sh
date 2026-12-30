#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# The tests of the Python package (crates/everygraph-py) with pytest, in a fresh virtual
# environment: NetworkX as the oracle, the user stories that the package covers, and the
# package beside the command (tests/test_surfaces.py). The versions are pinned, as every
# tool of CI is.
#
#   tools/check_python_package.sh                 builds the extension with maturin and the
#                                                 command, and checks the stubs of the methods
#                                                 made from the registry
#   tools/check_python_package.sh WHEELS PYTHON   takes both from the wheel in the directory
#                                                 WHEELS that serves PYTHON, such as 3.15t, on
#                                                 Linux, macOS or Windows (Git's bash)
#
# Needs uv; run it under a hard memory limit locally.
set -euo pipefail
cd "$(dirname "$0")/.."
wheels=${1:-} python=${2:-}
# On CI the venv goes under $RUNNER_TEMP: the Rust cache restores target/ only in part,
# and a half-restored venv breaks the install.
venv=${RUNNER_TEMP:-$PWD/target}/py-check
uv venv -q --clear ${python:+--python "$python"} "$venv"
export VIRTUAL_ENV=$venv
bin=$venv/bin
[ -d "$bin" ] || bin=$venv/Scripts
packages=(pytest==9.2.0 networkx==3.7 scipy==1.18.1 pyarrow==26.0.1 pandas==3.1.1 jsonschema==4.26.0 numpy==2.5.5)
# These have no wheel for a free-threaded Python: story 6 is skipped there.
[[ $python == *t ]] || packages+=(polars==2.2.0 duckdb==2.0.1)
[ -n "$wheels" ] || packages+=(maturin==1.16.0 mypy==2.5.0)
index=${UV_DEFAULT_INDEX:-${UV_INDEX_URL:-https://pypi.org/simple}}
install() { uv pip install -q --only-binary :all: "${packages[@]}"; }
if ! install; then
  echo "uv pip install failed; trying once more in 10 s" >&2
  sleep 10
  install || { echo "FAILED: could not install the test packages from $index" >&2; exit 1; }
fi
if [ -n "$wheels" ]; then
  # From the directory alone: an index may have a version that is published.
  uv pip install --no-index --find-links "$wheels" everygraph
  EVERYGRAPH_CLI=$("$bin/python" -c 'import shutil, sysconfig; print(shutil.which("everygraph", path=sysconfig.get_path("scripts")))')
else
  "$bin/maturin" develop --uv -q -m crates/everygraph-py/Cargo.toml
  # The stubs of the methods made from the registry are those the registry gives now.
  "$bin/python" tools/python_stubs.py --check
  # The package has py.typed: a program that uses it passes a type checker, with the types that it gives.
  "$bin/python" -m mypy --python-executable "$bin/python" crates/everygraph-py/tests/typed.py
  # The command, which tests/test_surfaces.py runs beside Python on the same files.
  cargo build -q -p everygraph-cli --locked
  EVERYGRAPH_CLI=${CARGO_TARGET_DIR:-$PWD/target}/debug/everygraph
fi
export EVERYGRAPH_CLI
# On a disk: scratch in a /tmp that is held in memory counts against a test's budget (P-18).
export TMPDIR=$PWD/target/py-tmp
mkdir -p "$TMPDIR"
# SIGINT back to its default, where `env` can: a check started from a background shell
# ignores it, and the Ctrl-C tests then wait for a stop that never comes.
run=(env RAYON_NUM_THREADS="${RAYON_NUM_THREADS:-8}")
if env --default-signal=INT true 2>/dev/null; then run=(env --default-signal=INT "${run[@]:1}"); fi
# A file or a pipe read as text without an encoding is an error: it would be read in that of
# the system, which on Windows is not UTF-8.
"${run[@]}" "$bin/python" -X warn_default_encoding -m pytest -q -W error::EncodingWarning crates/everygraph-py/tests
