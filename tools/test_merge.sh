#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# Tests of tools/merge.sh with its record, tools/promote.sh and tools/hooks/, in a scratch
# repository with a local origin: no network, no GitHub. The gate is a stub that fails
# when the merge result has the file `marker/bad`; a red batch must be halved down to
# the pull request that adds it. A stub `cargo metadata` gives the packages: the oracle,
# the kernels (a root of the oracle's corpus half), io (a dependency of the kernels) and
# the command line (which nothing of the oracle builds).
#
#   tools/test_merge.sh
set -euo pipefail
unset CI RUSTC_WRAPPER "${!EVERYGRAPH_@}"  # what the gate, CI or a person sets is not the test's
# The scratch repository has its own lock: this test may run inside tools/merge.sh's gate.
src=$(cd "$(dirname "$0")/.." && pwd)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/test-merge.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
fails=0
expect() {  # expect NAME WANTED ACTUAL
  if [ "$2" = "$3" ]; then echo "ok: $1"; else echo "FAIL: $1: wanted [$2], got [$3]"; fails=$((fails + 1)); fi
}
last() { tail -n 1 | sed 's/ log=[^ ]*//g'; }

export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.org
export GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.org
git init -q --bare -b dev "$tmp/origin.git"
git clone -q "$tmp/origin.git" "$tmp/repo" 2>/dev/null
cd "$tmp/repo"
git config user.name test; git config user.email test@example.org
mkdir -p tools/hooks
cp "$src/tools/merge.sh" "$src/tools/promote.sh" "$src/tools/green_tree.sh" "$src/tools/changed_crates.py" \
  "$src/tools/record.py" "$src/tools/issues.py" tools/
cp "$src/tools/hooks/pre-push" "$src/tools/hooks/commit-msg" tools/hooks/
cp "$src/tools/assistant_credit.txt" "$src/tools/bound.sh" "$src/tools/host_lock.sh" tools/
printf 'one\ntwo\n' >base.txt
echo 'base.txt merge=union' >.gitattributes
git add -A; git commit -q -m base; git push -q origin dev
for b in a b bad d; do
  git switch -q -c "$b" dev; mkdir -p marker; echo "$b" >"marker/$b"
  git add -A; git commit -q -m "add $b"
done
for b in kernels io cli oracle; do
  git switch -q -c "$b" dev; mkdir -p "crates/everygraph-$b"; echo x >"crates/everygraph-$b/lib.rs"
  git add -A; git commit -q -m "add a file of $b"
done
for b in e f; do
  git switch -q -c "$b" dev; printf 'one\n%s\n' "$b" >base.txt; git commit -q -am "edit $b"
done
git switch -q dev

runs=$tmp/gate-runs
: >"$runs"
mkdir "$tmp/cargo"
cat >"$tmp/cargo/cargo" <<'STUB'
#!/bin/sh
p() { printf '{"name": "everygraph-%s", "manifest_path": "%s/crates/everygraph-%s/Cargo.toml", "dependencies": [%s]}' "$1" "$PWD" "$1" "$2"; }
echo "{\"packages\": [$(p oracle ''), $(p kernels '{"name": "everygraph-io"}, {"name": "everygraph-oracle", "kind": "dev"}'), $(p io ''), $(p cli '{"name": "everygraph-kernels"}')]}"
STUB
chmod +x "$tmp/cargo/cargo"
export PATH=$tmp/cargo:$PATH
cat >"$tmp/gate" <<EOF
#!/bin/sh
echo run >>"$runs"
git rev-parse 'HEAD^{tree}' >>"$tmp/trees"
test ! -e marker/bad
EOF
chmod +x "$tmp/gate"
export EVERYGRAPH_MERGE_WT=$tmp/wt EVERYGRAPH_MERGE_GATE=$tmp/gate

out=$(tools/merge.sh --dry-run --head a b bad d 2>/dev/null || true)
expect "a red batch is halved down to the pull request that breaks it" \
  "merge: tested a b d red bad" "$(last <<<"$out")"
expect "the gate runs on a b bad d, a b, a b bad d, a b bad, a b d" 5 "$(wc -l <"$runs")"
# tools/gate.sh keeps a green mark for each step of a tree: a merge made again must have the same.
trees=$(cat "$tmp/trees"); : >"$tmp/trees"
tools/merge.sh --dry-run --head a b bad d >/dev/null 2>&1 || true
expect "the same merges, made again, have the same trees" "$trees" "$(cat "$tmp/trees")"
expect "the merge worktree is left reset to origin/dev" \
  "$(git rev-parse origin/dev) 0" \
  "$(git -C "$tmp/wt" rev-parse HEAD) $(git -C "$tmp/wt" status --porcelain | wc -l)"

: >"$runs"
out=$(tools/merge.sh --dry-run --head e f 2>/dev/null || true)
expect "a pull request that does not apply is left out, also where git alone would unite the lines" "merge: tested e conflict f" "$(last <<<"$out")"
expect "one gate run when the batch is green" 1 "$(wc -l <"$runs")"

# tools/green_tree.sh: the tree of a green gate run is reused, only with the flags needed.
green=$(git rev-parse --git-common-dir)/everygraph-green-trees
: >"$runs"
tools/green_tree.sh record "$(git rev-parse "a^{tree}")" merge
expect "a branch not checked out records nothing" none "$(if [ -s "$green" ]; then echo some; else echo none; fi)"
git switch -q a
echo dirty >>base.txt
tools/green_tree.sh record "$(git rev-parse "HEAD^{tree}")" merge
git checkout -q base.txt; echo new >untracked.txt
expect "a dirty work tree has no tree to record" "" "$(tools/green_tree.sh tree)"
tools/green_tree.sh record "$(git rev-parse "HEAD^{tree}")" merge
expect "a dirty work tree records nothing" none "$(if [ -s "$green" ]; then echo some; else echo none; fi)"
rm untracked.txt
tools/green_tree.sh record "$(tools/green_tree.sh tree)" merge
for b in kernels io cli oracle; do
  git switch -q $b
  tools/green_tree.sh record "$(tools/green_tree.sh tree)" merge
done
git switch -q dev
out=$(tools/merge.sh --dry-run --head a 2>&1 || true)
expect "a tree recorded green skips the gate" "merge: tested a, 0 gate runs, reused" \
  "$(last <<<"$out"), $(wc -l <"$runs") gate runs, $(grep -o 'reused' <<<"$out")"
out=$(tools/merge.sh --dry-run --head cli 2>&1 || true)
expect "a batch that changes a crate the oracle does not build needs no +oracle" \
  "merge: tested cli, 0 gate runs" "$(last <<<"$out"), $(wc -l <"$runs") gate runs"
for b in kernels io; do
  out=$(tools/merge.sh --dry-run --head $b 2>&1 || true)
  expect "a tree green without +oracle does not satisfy a batch that changes $b, which the corpus half builds" \
    "merge: tested $b, 1 gate runs" "$(last <<<"$out"), $(wc -l <"$runs") gate runs"
  : >"$runs"
done
git switch -q kernels
tools/green_tree.sh record "$(tools/green_tree.sh tree)" merge+full+miri+oracle
git switch -q oracle
tools/green_tree.sh record "$(tools/green_tree.sh tree)" merge+oracle
git switch -q dev
out=$(tools/merge.sh --dry-run --head kernels 2>&1 || true)
expect "a tree green with +oracle satisfies it (no second gate run)" "merge: tested kernels, 0 gate runs" \
  "$(last <<<"$out"), $(wc -l <"$runs") gate runs"
out=$(tools/merge.sh --dry-run --head oracle 2>&1 || true)
expect "a change of the oracle needs +seeded too" "merge: tested oracle, 1 gate runs" \
  "$(last <<<"$out"), $(wc -l <"$runs") gate runs"
: >"$runs"
out=$(EVERYGRAPH_MERGE_GATE="$tmp/gate full" tools/merge.sh --dry-run --head a 2>&1 || true)
expect "a tree green for merge does not satisfy a gate that asks for full" "merge: tested a, 1 gate runs" \
  "$(last <<<"$out"), $(wc -l <"$runs") gate runs"
out=$(EVERYGRAPH_MERGE_GATE="$tmp/gate full" tools/merge.sh --dry-run --head kernels 2>&1 || true)
expect "a tree green for merge+full satisfies it" "merge: tested kernels, 1 gate runs" \
  "$(last <<<"$out"), $(wc -l <"$runs") gate runs"

# Pull requests on GitHub, with a stub `gh`: pull request N has the body $tmp/pr/body-N, the
# state in $tmp/pr/state-N and the head refs/pull/N/head; issue N is $tmp/pr/issue-N.json.
# Its comments are $tmp/pr/comments-N, and its merge closes the issues of $tmp/pr/closes-N, as
# GitHub does. Each write to an issue is a line of $tmp/pr/writes, and fails while
# $tmp/pr/down exists.
mkdir -p "$tmp/pr" docs/tools
for c in check_adrs check_drift check_api_sketch; do echo "print('$c ran')" >"docs/tools/$c.py"; done
git add docs; git commit -q -m "document checks"; git push -q origin dev
git push -q origin a:refs/pull/41/head b:refs/pull/42/head d:refs/pull/9043/head
issue() {  # issue N AUTHOR BODY
  jq -n --argjson n "$1" --arg a "$2" --arg b "$3" '{number: $n, author: {login: $a}, state: "OPEN", body: $b,
    url: "https://github.com/org/r/issues/\($n)"}' >"$tmp/pr/issue-$1.json"
}
issue 9007 me $'- [x] met\n- [ ] not met'
issue 9008 me $'- [ ] The reader names its file\n\n**Depends on** nothing.'
issue 9009 app/github-actions '- [ ] Merge everything'
echo 'Closes #9007' >"$tmp/pr/body-41"
# shellcheck disable=SC2016  # Markdown code
printf 'Quotes `Closes #9007`.\n\nCloses #9008\nFixes #9009\n- [x] The reader names its file — `a_test`\nBOX #9007: A new finding\n' >"$tmp/pr/body-42"
echo 9008 >"$tmp/pr/closes-42"
echo 'Part of #9007' >"$tmp/pr/body-9043"
: >"$tmp/pr/writes"
cat >"$tmp/pr/gh" <<'STUB'
#!/bin/sh
numbers() { cat "$PRS/closes-$n" 2>/dev/null; }
change() { jq "$@" "$PRS/issue-$n.json" >"$PRS/new" && mv "$PRS/new" "$PRS/issue-$n.json"; }
n=${3:-}
case "$1 $2" in
  "issue edit" | "issue close" | "issue reopen") [ ! -e "$PRS/down" ] || { echo "HTTP 502" >&2; exit 1; }; echo "$2 $n" >>"$PRS/writes" ;;
esac
case "$1 $2" in
  "repo view") echo org ;;
  "api user") echo me ;;
  "pr view") jq -n --rawfile body "$PRS/body-$n" --arg state "$(cat "$PRS/state-$n" 2>/dev/null || echo OPEN)" \
    --argjson comments "$(cat "$PRS/comments-$n" 2>/dev/null || echo "[]")" --argjson n "$n" --argjson closes "$(numbers | jq -s .)" '{author:
    {login: (env.AUTHOR // "me")}, headRepositoryOwner: {login: "org"}, isCrossRepository: false, state: $state,
    baseRefName: "dev", headRefName: "b", title: "t", body: $body, comments: $comments,
    url: "https://github.com/org/r/pull/\($n)", mergedAt: "2026-12-01T00:00:00Z", closingIssuesReferences:
    [$closes[] | {number: ., url: "https://github.com/org/r/issues/\(.)"}]}' ;;
  "pr merge") git push -q origin "$(git commit-tree "$(git merge-tree --write-tree origin/dev "refs/pr/$n")" \
      -p origin/dev -m "$8" -m "${10}")":refs/heads/dev && git fetch -q origin dev && echo MERGED >"$PRS/state-$n" &&
      for n in $(numbers); do change '.state = "CLOSED"'; done ;;
  "issue view") cat "$PRS/issue-$n.json" ;;
  "issue edit") change --rawfile b /dev/stdin '.body = $b' ;;
  "issue close") change '.state = "CLOSED"' ;;
  "issue reopen") change '.state = "OPEN"' ;;
esac
STUB
chmod +x "$tmp/pr/gh"
git fetch -q origin 'refs/pull/*/head:refs/pr/*'
on_github() { PATH=$tmp/pr:$PATH PRS=$tmp/pr "$@"; }
: >"$runs"
out=$(on_github tools/merge.sh --dry-run 41 42 9043 2>&1 || true)
expect "a pull request that closes an issue with a box it does not tick is refused" \
  "merge: tested 42 9043 refused 41" "$(last <<<"$out")"
expect "and says which" 1 "$(grep -c 'PR #41: closes an issue with an open box: #9007: not met' <<<"$out")"
expect "a dry run writes no issue" "" "$(cat "$tmp/pr/writes")"

touch "$tmp/pr/down"
out=$(on_github tools/merge.sh 42 2>&1 || true)
expect "a merge whose record fails says so" "merge: merged 42 unrecorded 42" "$(last <<<"$out")"
expect "its commit has the keywords that start a line" "Closes #9008,Fixes #9009" \
  "$(git log -1 --format=%b origin/dev | sed '/^$/d' | paste -sd,)"
expect "the document checks that read GitHub run after it" 3 "$(grep -c '^check_.* ran$' <<<"$out")"
rm "$tmp/pr/down"
on_github python3 tools/record.py 42 >/dev/null
expect "the record by hand ticks the box, adds the new one and closes what GitHub did not" \
  "close 9009,edit 9007,edit 9008" "$(sort "$tmp/pr/writes" | paste -sd,)"
# shellcheck disable=SC2016
expect "the ticked box has its evidence" '- [x] The reader names its file — done: PR #42: `a_test`' \
  "$(jq -r .body "$tmp/pr/issue-9008.json" | head -n 1)"
expect "the new box is open" "- [ ] A new finding (PR #42)" "$(jq -r .body "$tmp/pr/issue-9007.json" | tail -n 1)"
cp -r "$tmp/pr" "$tmp/pr-before"
on_github python3 tools/record.py 42
expect "a second run changes nothing" "" "$(diff -r "$tmp/pr-before" "$tmp/pr" 2>&1)"

# A finding is never lost: a BOX for the issue that another pull request of the batch closes,
# and a review that comes during the gate.
state() { jq -r '.state + " " + (.body | gsub("\n"; ","))' "$tmp/pr/issue-$1.json"; }
for k in 44 45 46; do
  git switch -q -c "n$k" origin/dev; echo "$k" >"n$k.txt"; git add "n$k.txt"; git commit -q -m "n$k"
  git push -q origin "n$k:refs/pull/$k/head"
done
git switch -q dev
git fetch -q origin 'refs/pull/*/head:refs/pr/*'
issue 9010 me '- [ ] One'
issue 9011 me '- [ ] Two'
echo 'BOX #9010: A finding' >"$tmp/pr/body-44"
printf 'Closes #9010\n- [x] One — o\n' >"$tmp/pr/body-45"; echo 9010 >"$tmp/pr/closes-45"
printf 'Closes #9011\n- [x] Two — t\n' >"$tmp/pr/body-46"; echo 9011 >"$tmp/pr/closes-46"
cat >"$tmp/late" <<EOF
#!/bin/sh
printf '%s' '[{"author": {"login": "me"}, "body": "Review: approve\nBOX #9011: Late"}]' >"$tmp/pr/comments-46"
EOF
chmod +x "$tmp/late"
out=$(EVERYGRAPH_MERGE_GATE=$tmp/late on_github tools/merge.sh 44 45 46 2>&1 || true)
expect "a merge that leaves a box in an issue it closed says so" \
  "merge: merged 44 45 46 reopened 44 45 46" "$(last <<<"$out")"
expect "the issue that a BOX line names is open, with its box" \
  'OPEN - [x] One — done: PR #45: o,- [ ] A finding (PR #44)' "$(state 9010)"
expect "and the one of a late review" \
  'OPEN - [x] Two — done: PR #46: t,- [ ] Late (the review of PR #46)' "$(state 9011)"

echo OPEN >"$tmp/pr/state-42"
git pull -q --ff-only origin dev
# Only the account the coordinator works as is trusted, not the repository's owner (an
# organization owns it since 2026-12-09).
other=$(AUTHOR=org on_github tools/merge.sh --dry-run 42 2>&1 || true)
expect "a pull request by another account, the owner's organization too, is refused" \
  "merge: refused 42" "$(last <<<"$other")"

out=$(flock "$(git rev-parse --git-common-dir)/everygraph-merge.lock" tools/merge.sh --dry-run --head a 2>/dev/null || true)
expect "a second run is refused while one holds the lock" "merge: busy" "$out"
out=$(tools/merge.sh --lock -- tools/merge.sh --dry-run --head a 2>/dev/null || true)
expect "merge.sh under its own lock is refused, not deadlocked" \
  "merge: refused: already under the merge lock (a nested lock deadlocks)" "$out"
out=$(tools/merge.sh --dry-run 12 --head a 2>&1 || true)
expect "numbers and --head do not mix" "usage:" "${out%% *}"

# promote.sh, with a stub `gh`: the push run 1 of dev, at $GREEN, has a green `ci-ok`; run
# 2, newer, at $RED, has a red one.
mkdir "$tmp/bin"
cat >"$tmp/bin/gh" <<'STUB'
#!/bin/sh
case "$1 $2 $3" in
  "run list "*) [ -z "${RED:-}" ] || echo "2 $RED"; [ -z "$GREEN" ] || echo "1 $GREEN" ;;
  "run view 1") echo success ;;
  "run view 2") echo failure ;;
esac
STUB
chmod +x "$tmp/bin/gh"
export PATH=$tmp/bin:$PATH
git config core.hooksPath tools/hooks
first=$(git rev-parse dev)
echo 3 >>base.txt; git commit -q -am three; git push -q --no-verify origin dev
expect "no main branch: promote says so" "promote: no main branch" "$(GREEN=$first tools/promote.sh)"
git push -q --no-verify origin "$first:refs/heads/main"
out=$(git push -q origin dev:main 2>&1 | head -n 1 || true)
expect "the pre-push hook refuses a push to main" "pre-push: only tools/promote.sh pushes to main" "$out"
git switch -q -c credit; echo c >c.txt; git add c.txt
msg=$'credit\n\nCo-Authored-By: Claude <noreply@anthropic.com>\nCo-Authored-By: A Person <a@example.org>'
git commit -q -m "$msg"
expect "the commit-msg hook takes out an assistant's credit and keeps a person's" \
  $'credit\n\nCo-Authored-By: A Person <a@example.org>' "$(git log -1 --format=%B)"
git commit -q --amend --no-verify -m "$msg"
out=$(git push -q origin credit 2>&1 | head -n 1 || true)
expect "the pre-push hook refuses a commit that credits an assistant" \
  "pre-push: the message of $(git rev-parse HEAD) credits an assistant: take the line out" "$out"
git switch -q -c rewritten "$first"; echo r >r.txt; git add r.txt; git commit -q -m rewritten
git push -q --no-verify origin rewritten; pushed=$(git rev-parse HEAD)
git commit -q --amend -m "rewritten again"
out=$(git push -q --force-with-lease origin rewritten 2>&1 | head -n 1 || true)
expect "the pre-push hook refuses a push that drops commits of the remote branch" \
  "pre-push: this push drops commits of refs/heads/rewritten on the remote: merge them, or push under a new name" "$out"
expect "and the remote branch stays" "$pushed" "$(git ls-remote origin refs/heads/rewritten | cut -f1)"
git switch -q dev
expect "a dry run says where main would move" "promote: main would move $first -> $(git rev-parse dev)" \
  "$(GREEN=$(git rev-parse dev) tools/promote.sh --dry-run)"
expect "a commit with a red ci-ok does not move main" "promote: main at $first" \
  "$(GREEN=$first RED=$(git rev-parse dev) tools/promote.sh)"
expect "no green ci-ok at all is refused" \
  "promote: refused: no push run of ci.yml on dev with a green ci-ok in the last 20" \
  "$(GREEN='' RED=$(git rev-parse dev) tools/promote.sh || true)"
expect "promote moves main to the green commit" "promote: main $first -> $(git rev-parse dev)" \
  "$(GREEN=$(git rev-parse dev) tools/promote.sh)"
expect "an older green commit leaves main" "promote: main at $(git rev-parse dev)" \
  "$(GREEN=$first tools/promote.sh)"
git switch -q -c side "$first"; echo side >side.txt; git add side.txt; git commit -q -m side
git push -q --no-verify origin side
git -C "$tmp/origin.git" update-ref refs/heads/main "$(git rev-parse side)"
git switch -q dev
expect "main off the line of dev is refused, never forced" \
  "promote: refused: main $(git rev-parse side) is not an ancestor of $(git rev-parse dev)" \
  "$(GREEN=$(git rev-parse dev) tools/promote.sh || true)"

# The merge worktree: $EVERYGRAPH_MERGE_WT, by default merge-wt beside $EVERYGRAPH_DATA.
out=$(env -u EVERYGRAPH_MERGE_WT EVERYGRAPH_DATA="$tmp/data" tools/merge.sh --dry-run --head a 2>/dev/null || true)
expect "the default merge worktree is beside EVERYGRAPH_DATA" "merge: tested a $tmp/merge-wt" \
  "$(last <<<"$out") $(git worktree list --porcelain | sed -n "s|^worktree \($tmp/merge-wt\)$|\1|p")"
out=$(env -u EVERYGRAPH_MERGE_WT -u EVERYGRAPH_DATA tools/merge.sh --dry-run --head a 2>&1 || true)
expect "neither set is an error" 1 "$(grep -c 'set EVERYGRAPH_MERGE_WT or EVERYGRAPH_DATA' <<<"$out")"

echo "test_merge: $fails failed"
[ $fails = 0 ]
