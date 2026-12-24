#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# rust-toolchain.toml alone names the Rust release (tools/nightly-toolchain the nightly):
# it is the one in use, no workflow or script names another, and the minimum of Cargo.toml
# and README.md is that release.
set -euo pipefail
cd "$(dirname "$0")/.."
release=$(sed -nE 's/^channel = "([0-9]+\.[0-9]+\.[0-9]+)"$/\1/p' rust-toolchain.toml)
minor=${release%.*}
status=0
fail() { echo "FAILED: $*" >&2; status=1; }
[ -n "$release" ] || fail "rust-toolchain.toml names no release X.Y.Z"
[[ $(rustc -V) == "rustc $release "* ]] || fail "rustc is $(rustc -V), not $release"
[ "$(git ls-files -co --exclude-standard '*rust-toolchain' '*rust-toolchain.toml')" = rust-toolchain.toml ] ||
  fail "a second toolchain file"
grep -qxF "rust-version = \"$minor\"" Cargo.toml || fail "rust-version in Cargo.toml is not $minor"
grep -qF "Rust $minor or newer" README.md || fail "README.md does not say \"Rust $minor or newer\""
if git grep -nE '(toolchain install|rustup default|toolchain:|cargo|rustc|TOOLCHAIN[=:]) *[+"]*(stable|beta|nightly|[0-9]+\.[0-9])' .github ||
  git grep -nE '\+(stable|beta|1\.[0-9])' tools oracle bench/specs; then
  fail "a workflow or a script names a toolchain: take rust-toolchain.toml's or tools/nightly-toolchain's"
fi
[ $status != 0 ] || echo "OK: Rust $minor everywhere"
exit $status
