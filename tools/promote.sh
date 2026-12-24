#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# Moves the branch `main` to the newest commit of dev whose ci.yml push run passed its job
# `ci-ok`: fast-forward only, never forced. A job that never got a runner (macOS, most
# often) makes GitHub call the whole run failed, but leaves `ci-ok` green, while a job that
# failed or hit its time limit makes it red: `main` waits for the second, not for the first.
# tools/merge.sh runs it first; nothing else pushes to `main` (tools/hooks/pre-push refuses
# a push to it without EVERYGRAPH_PROMOTE=1).
#
#   tools/promote.sh [--dry-run]
#
# The last line is `promote: main at SHA`, `promote: main SHA -> SHA` (or `would move`
# in a dry run), `promote: no main branch` or `promote: refused ...`.
set -euo pipefail
cd "$(dirname "$0")/.."
dry=0
case ${1:-} in --dry-run) dry=1 ;; "") ;; *) echo "usage: tools/promote.sh [--dry-run]" >&2; exit 2 ;; esac

git fetch -q origin dev
rc=0; git ls-remote -q --exit-code origin refs/heads/main >/dev/null || rc=$?
if [ $rc = 2 ]; then echo "promote: no main branch"; exit 0; fi
[ $rc = 0 ] || { echo "promote: refused: git ls-remote failed"; exit 1; }
git fetch -q origin main
verified=$(git rev-parse FETCH_HEAD)
green=""
while read -r id sha; do
  if [ "$(gh run view "$id" --json jobs -q '.jobs[] | select(.name == "ci-ok") | .conclusion')" = success ]; then
    green=$sha; break
  fi
done < <(gh run list --workflow ci.yml --branch dev --event push --status completed -L 20 \
  --json databaseId,headSha -q '.[] | "\(.databaseId) \(.headSha)"')
[ -n "$green" ] || { echo "promote: refused: no push run of ci.yml on dev with a green ci-ok in the last 20"; exit 1; }
git cat-file -e "$green^{commit}" 2>/dev/null || git fetch -q origin "$green"
if ! git merge-base --is-ancestor "$green" origin/dev; then
  echo "promote: refused: $green is not on dev"; exit 1
fi
if [ "$green" = "$verified" ] || git merge-base --is-ancestor "$green" "$verified"; then
  echo "promote: main at $verified"; exit 0
fi
if ! git merge-base --is-ancestor "$verified" "$green"; then
  echo "promote: refused: main $verified is not an ancestor of $green"; exit 1
fi
if [ $dry = 1 ]; then echo "promote: main would move $verified -> $green"; exit 0; fi
EVERYGRAPH_PROMOTE=1 git push -q origin "$green:refs/heads/main"
echo "promote: main $verified -> $green"
