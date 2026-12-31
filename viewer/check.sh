#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# The checks of the viewer (docs/adr/0041-viewer-package.md).
#
#   viewer/check.sh           types, the borders between modules, unit tests, the build and
#                             what is built, and the browser tests in Chromium
#   viewer/check.sh firefox   the browser tests in Firefox, with a display from Xvfb
#   viewer/check.sh page      builds the page and writes it where the program embeds it, so that
#                             `cargo build` needs no Node: the check above fails when that one is
#                             not what is built here
#   viewer/check.sh install   only what the two need from the network, which each of them
#                             does too: the development packages and the browsers
#   viewer/check.sh xvfb      the path of the Xvfb that `firefox` starts; fails without one
#
# The browsers are in $PLAYWRIGHT_BROWSERS_PATH, by default playwright/ in
# $EVERYGRAPH_SCRATCH, else viewer/.browsers/. Xvfb is that of the PATH, else the one of
# Debian's package `xvfb`, unpacked beside the browsers without root:
#
#   cd "$PLAYWRIGHT_BROWSERS_PATH" && apt-get download xvfb && dpkg-deb -x xvfb_*.deb xvfb
#
# The maps are the fixtures of crates/everygraph-map, written by its example `egmap_sample`
# to viewer/out/maps/; the tests in Chromium also run `everygraph` itself. A failed browser test
# leaves its trace in viewer/out/browser/: `cd viewer && npx playwright show-trace FILE`. The unit
# tests hold the reader to tools/egmap.py, item by item, on those fixtures and on copies with damage
# drawn from fixed seeds (viewer/tests/unit/expected.py). It needs Node 24.12 or later.
set -euo pipefail
cd "$(dirname "$0")"
if [ -z "${PLAYWRIGHT_BROWSERS_PATH:-}" ]; then
  export PLAYWRIGHT_BROWSERS_PATH=${EVERYGRAPH_SCRATCH:+$EVERYGRAPH_SCRATCH/playwright}
  export PLAYWRIGHT_BROWSERS_PATH=${PLAYWRIGHT_BROWSERS_PATH:-$PWD/.browsers}
fi

xvfb() { command -v Xvfb || ls "$PLAYWRIGHT_BROWSERS_PATH/xvfb/usr/bin/Xvfb" 2>/dev/null; }

# The page that `everygraph open` serves.
PAGE=../crates/everygraph-host/src/serve/viewer.html

packages() { npm ci --ignore-scripts --prefer-offline --no-audit --no-fund; }

install() {  # install BROWSER...
  packages
  node_modules/.bin/playwright install --only-shell "$@"
}

target() {
  cargo metadata --no-deps --format-version 1 --locked |
    node -p 'JSON.parse(fs.readFileSync(0, "utf8")).target_directory'
}

maps() {  # the maps, and what tools/egmap.py says of them, which the tests in each browser read too
  local target
  rm -rf out/maps
  mkdir -p out/maps
  cargo build --locked -p everygraph-map --example egmap_sample
  target=$(target)
  "$target/debug/examples/egmap_sample" fixtures "$PWD/out/maps"
  python3 -I tests/unit/expected.py ../tools/egmap.py out/maps >out/expected.jsonl
  python3 -I tests/unit/sums.py ../tools/egmap.py tests/shared/lines.py out/maps >out/sums.jsonl
}

case ${1:-} in
  "")
    install chromium
    node_modules/.bin/tsc -p .
    node scripts/check_borders.ts
    maps
    node --test "tests/unit/*.test.ts"
    node scripts/build.ts
    cmp dist/viewer.html "$PAGE" ||
      { echo "FAILED: crates/everygraph-host has another page than viewer/ builds: viewer/check.sh page" >&2; exit 1; }
    cargo build --locked -p everygraph-cli
    EVERYGRAPH_PROGRAM=$(target)/debug/everygraph node_modules/.bin/playwright test --project=chromium
    ;;
  firefox)
    display=$(xvfb) || { echo "no Xvfb: Firefox has WebGL only with a display" >&2; exit 1; }
    install firefox
    maps
    node scripts/build.ts
    # Xvfb takes a free display and writes its number; it listens on no network.
    coproc XVFB { exec "$display" -displayfd 1 -screen 0 1280x1024x24 -nolisten tcp 2>out/xvfb.log; }
    # shellcheck disable=SC2064  # the process of now
    trap "kill $XVFB_PID" EXIT
    read -r -t 60 number <&"${XVFB[0]}" || { cat out/xvfb.log >&2; exit 1; }
    DISPLAY=:$number node_modules/.bin/playwright test --project=firefox
    ;;
  page) packages; node scripts/build.ts; cp dist/viewer.html "$PAGE" ;;
  install) install chromium firefox ;;
  xvfb) xvfb ;;
  *) echo "usage: viewer/check.sh [firefox | page | install | xvfb]" >&2; exit 2 ;;
esac
