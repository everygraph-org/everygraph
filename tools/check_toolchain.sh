#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# rust-toolchain.toml alone names the Rust release (tools/nightly-toolchain the nightly):
# no workflow names one, and the minimum of Cargo.toml and README.md is that release.
set -euo pipefail
cd "$(dirname "$0")/.."
minor=$(sed -nE 's/^channel = "([0-9]+\.[0-9]+)\.[0-9]+"$/\1/p' rust-toolchain.toml)
status=0
fail() { echo "FAILED: $*" >&2; status=1; }
[ -n "$minor" ] || fail "rust-toolchain.toml names no release X.Y.Z"
grep -qxF "rust-version = \"$minor\"" Cargo.toml || fail "rust-version in Cargo.toml is not $minor"
grep -qF "Rust $minor or newer" README.md || fail "README.md does not say \"Rust $minor or newer\""
if grep -rnE '(toolchain install|rustup default|toolchain:|cargo|rustc|TOOLCHAIN[=:]) *[+"]*(stable|beta|nightly|[0-9]+\.[0-9])' .github; then
  fail "a workflow names a toolchain: take rust-toolchain.toml's or tools/nightly-toolchain's"
fi
[ $status != 0 ] || echo "OK: Rust $minor everywhere"
exit $status
