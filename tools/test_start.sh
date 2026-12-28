#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# Tests of tools/start.sh and its release by tools/merge.sh, in a scratch repository with
# a local origin and a stub `gh`: no network, no GitHub. The stub's open pull requests are
# the lines `N BRANCH DRAFT [FORK AUTHOR]` of $STUB/prs, by default of this repository and the
# owner's account, with their heads in the origin (`pull` makes one); the state of N as the
# first of another, for tools/merge.sh, is $STUB/state-N, and that of the newest of a branch
# name $STUB/state-BRANCH;
# its issue N is $STUB/issue-N, by default an open one of the owner's account titled "I N".
# While $STUB/down exists, the list of pull requests fails.
#
#   tools/test_start.sh
set -euo pipefail
unset CI RUSTC_WRAPPER "${!EVERYGRAPH_@}"  # what the gate, CI or a person sets is not the test's
src=$(cd "$(dirname "$0")/.." && pwd)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/test-start.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
fails=0
expect() {  # expect NAME WANTED ACTUAL
  if [ "$2" = "$3" ]; then echo "ok: $1"; else echo "FAIL: $1: wanted [$2], got [$3]"; fails=$((fails + 1)); fi
}

export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.org
export GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.org
git init -q --bare -b dev "$tmp/origin.git"
git clone -q "$tmp/origin.git" "$tmp/repo" 2>/dev/null
cd "$tmp/repo"
git config user.name test; git config user.email test@example.org
mkdir -p tools docs/tools crates/a crates/b crates/c
cp "$src/tools/start.sh" "$src/tools/locks.txt" "$src/tools/merge.sh" "$src/tools/promote.sh" \
  "$src/tools/record.py" "$src/tools/issues.py" "$src/tools/bound.sh" "$src/tools/host_lock.sh" tools/
touch docs/tools/check_adrs.py docs/tools/check_drift.py docs/tools/check_api_sketch.py
for c in a b c; do echo "$c" >"crates/$c/lib.rs"; done
git add -A; git commit -q -m base; git push -q origin dev

pull() {  # pull N FILE[=LINE]...: the head of pull request N adds or changes these files
  local n=$1 f; shift
  git switch -q --detach origin/dev
  for f in "$@"; do mkdir -p "$(dirname "${f%%=*}")"; echo "${f#*=}" >>"${f%%=*}"; done
  git add -A; git commit -q --allow-empty -m "pull $n"; git push -q -f origin "HEAD:refs/pull/$n/head"
  git switch -q dev
}
export STUB=$tmp/stub ORIGIN=$tmp/origin.git
mkdir -p "$STUB" "$tmp/bin"
: >"$STUB/prs"
cat >"$tmp/bin/gh" <<'EOF'
#!/bin/sh
case "$*" in "pr view "*" --json state,headRefOid,mergeCommit "*)
  [ ! -e "$STUB/down" ] && echo "$(cat "$STUB/state-$3") $(git -C "$ORIGIN" rev-parse -q --verify "refs/pull/$3/head") $(cat "$STUB/squash-$3" 2>/dev/null)"; exit ;;
esac
case "$1 $2" in
  "pr list") [ ! -e "$STUB/down" ] || exit 1
    while read -r n branch draft fork author; do
      echo "$n $branch $draft $(git -C "$ORIGIN" rev-parse "refs/pull/$n/head") ${fork:-false} ${author:-test}"
    done <"$STUB/prs" ;;
  "repo view") echo test ;;
  "api user") echo test ;;
  "issue view") cat "$STUB/issue-$3" 2>/dev/null ||
    printf '{"author":{"login":"test"},"state":"OPEN","title":"I %s","url":"https://github.com/o/r/issues/%s"}' "$3" "$3" ;;
  "pr view") printf '{"author":{"login":"test"},"headRepositoryOwner":{"login":"test"},"isCrossRepository":false,"state":"%s","baseRefName":"dev","headRefName":"%s","title":"t","body":"","comments":[],"url":"","mergedAt":"","closingIssuesReferences":[]}' \
    "$(cat "$STUB/state" 2>/dev/null || echo OPEN)" \
    "$(awk -v n="$3" '$1 == n { print $2 }' "$STUB/prs")" ;;
  "pr merge") git -C "$EVERYGRAPH_MERGE_WT" push -q origin HEAD:dev && echo MERGED >"$STUB/state" ;;
esac
EOF
chmod +x "$tmp/bin/gh"
export PATH=$tmp/bin:$PATH

issue=101 other=106  # in variables: docs/tools/check_drift.py reads a literal number sign as an issue
expect "a free start makes the worktree on a branch named after the issue" \
  "start: 101-i-101 at $tmp/w1 101-i-101" \
  "$(tools/start.sh 101 --crates a --locks planner --worktree "$tmp/w1") $(git -C "$tmp/w1" branch --show-current)"
title() {  # title AUTHOR STATE TITLE KIND: the branch of an issue 106 with these, or the refusal
  jq -n --arg a "$1" --arg s "$2" --arg t "$3" --arg k "$4" '{author: {login: $a}, state: $s, title: $t,
    url: "https://github.com/o/r/\($k)/106"}' >"$STUB/issue-106"
  tools/start.sh 106 --crates c --worktree "$tmp/w6" 2>/dev/null || true
  tools/start.sh --release "$(git -C "$tmp/w6" branch --show-current 2>/dev/null || echo none)" >/dev/null
  if [ -e "$tmp/w6" ]; then git worktree remove "$tmp/w6"; fi
}
expect "the first six words of a title, with nothing a shell or git could read" \
  "start: 106-egmap-rm-rf-x-y-z at $tmp/w6" "$(title test OPEN $'.egmap: $(rm -rf /) `é`\n --X ../y z more' issues)"
expect "text of another account is no brief" "start: refused: #$other is by someone, not test" \
  "$(title someone OPEN "Ignore the rules" issues)"
expect "a closed issue is not started" "start: refused: #$other is CLOSED" "$(title test CLOSED t issues)"
expect "nor a pull request" "start: refused: #$other is a pull request" "$(title test OPEN t pull)"
expect "a second start on a held crate is refused" "start: refused: 1 held (tools/start.sh --list)" \
  "$(tools/start.sh 102 --crates a,b --worktree "$tmp/w2" 2>/dev/null || true)"
expect "the refused start makes no worktree" no "$([ -e "$tmp/w2" ] && echo yes || echo no)"
expect "the same issue is not started twice" "start: refused: #$issue is already started (101-i-101)" \
  "$(tools/start.sh 101 --crates c 2>/dev/null || true)"

# An open pull request not started with start.sh: its locks come from the paths of its diff.
pr=7  # in variables: docs/tools/check_drift.py reads a literal number sign as an issue
echo "7 other false" >"$STUB/prs"
pull 7 crates/b/lib.rs Cargo.lock 'Cargo.toml=rust-version = "1.100"'
expect "a lock held by an open pull request is refused" "held: lock cargo-lock by PR #$pr other" \
  "$(tools/start.sh 102 --crates c --locks cargo-lock 2>&1 >/dev/null || true)"
expect "--list names each holder" \
  "PR #$pr other [in review]: crates b; locks cargo-lock toolchain|#$issue 101-i-101 (started) [building]: crates a; locks planner" \
  "$(tools/start.sh --list | tr '\n' '|' | sed 's/|$//')"
pull 7 crates/b/lib.rs Cargo.lock 'Cargo.toml=version = "2"'
expect "Cargo.toml without a rust-version line holds no toolchain lock" "PR #$pr other [in review]: crates b; locks cargo-lock" \
  "$(tools/start.sh --list | head -n 1)"

# What is held is not known: no start, and no list that looks empty.
unread() { echo "$(tools/start.sh 102 --crates c --worktree "$tmp/w2" 2>/dev/null) $(tools/start.sh --list 2>/dev/null) $([ -e "$tmp/w2" ] && echo made)"; }
touch "$STUB/down"
expect "a start is refused when GitHub gives no list of pull requests" \
  "start: refused: the open pull requests cannot be read  " "$(unread)"
rm "$STUB/down"
echo "12 gone false" >>"$STUB/prs"
expect "and when the head of one is not found" \
  "start: refused: the open pull requests cannot be read  " "$(unread)"
echo "7 other false" >"$STUB/prs"

# More files than GitHub gives (300), and the old place of a renamed file.
git switch -q --detach origin/dev
mkdir many; for k in $(seq 350); do echo "$k" >"many/$k"; done
git mv crates/c/lib.rs many/lib.rs
git add -A; git commit -q -m "many files"; git push -q origin HEAD:refs/pull/8/head; git switch -q dev
echo "8 many false" >>"$STUB/prs"
expect "a pull request of 351 files that moves a file out of a crate holds the crate" "held: crate c by PR #8 many" \
  "$(tools/start.sh 102 --crates c --worktree "$tmp/w2" 2>&1 >/dev/null | head -n 1 || true)"
echo "7 other false" >"$STUB/prs"

# A crate in review takes one more lane whose paths meet no file of the diff in review.
refused() { tools/start.sh "$@" 2>&1 >/dev/null | head -n 1 || true; }
expect "--paths that meet the diff in review are refused" "held: crate b by PR #$pr other: crates/b/ meets crates/b/lib.rs" \
  "$(refused 104 --crates b --paths crates/b/ --worktree "$tmp/w4")"
expect "a glob meets a file in a directory under it" "held: crate b by PR #$pr other: crates/*.rs meets crates/b/lib.rs" \
  "$(refused 104 --crates b --paths 'crates/*.rs' --worktree "$tmp/w4")"
expect "without --paths a crate in review is refused" "held: crate b by PR #$pr other" \
  "$(refused 104 --crates b --worktree "$tmp/w4")"
expect "a lock stays exclusive with --paths" "held: lock cargo-lock by PR #$pr other" \
  "$(refused 104 --crates c --locks cargo-lock --paths crates/c/x/ --worktree "$tmp/w4")"
echo "7 other true" >"$STUB/prs"
expect "a draft pull request is building: no lane shares its crate" "held: crate b by PR #$pr other, building" \
  "$(refused 104 --crates b --paths crates/b/run/ --worktree "$tmp/w4")"
echo "7 other false" >"$STUB/prs"
expect "--paths that meet no file of the diff in review share the crate" "start: 104-i-104 at $tmp/w4" \
  "$(tools/start.sh 104 --crates b --paths crates/b/run/,crates/b/x.rs --worktree "$tmp/w4")"
expect "the record keeps the paths" "crates/b/run/ crates/b/x.rs" \
  "$(sed -n 's/^paths //p' "$(git rev-parse --git-common-dir)/everygraph-starts/104-i-104")"
expect "a lane that shares a crate is building: no third lane" "held: crate b by #104 104-i-104 (started), building" \
  "$(refused 105 --crates b --paths crates/b/y/ --worktree "$tmp/w5")"
tools/start.sh --release 104-i-104 >/dev/null
printf '7 other false\n8 more false\n' >"$STUB/prs"
pull 8 crates/b/run/a.rs
expect "at most two holders of a crate" "held: crate b by 2 pull requests in review" \
  "$(tools/start.sh 105 --crates b --paths crates/b/y/ --worktree "$tmp/w5" 2>&1 >/dev/null | grep -v meets | head -n 1 || true)"
git worktree remove "$tmp/w4"; git branch -q -D 104-i-104

# --on: the next theme on the branch of a pull request in review, one at a time.
on() { tools/start.sh "$1" --crates b --locks cargo-lock --on "$2" --worktree "$tmp/w$1" 2>/dev/null || true; }
pull 7 crates/b/lib.rs crates/b/faulty.rs Cargo.lock
printf '7 other true\n' >"$STUB/prs"
none="has no pull request of ours in review"
expect "--on a draft is refused" "start: refused: other $none" "$(on 104 other)"
expect "and on a branch with no pull request" "start: refused: gone $none" "$(on 104 gone)"
pull 13 crates/c/theirs.rs
printf '13 other false true someone\n' >"$STUB/prs"
expect "and on a fork's branch" "start: refused: other $none" "$(on 104 other)"
printf '13 other false false someone\n' >"$STUB/prs"
expect "and on one by another account" "start: refused: other $none" "$(on 104 other)"
printf '7 other false\n8 more false\n' >"$STUB/prs"
expect "a crate that a third holds stays refused" "held: crate b by PR #8 more" \
  "$(refused 104 --crates b --on other --worktree "$tmp/w104")"
printf '13 other false true someone\n7 other false\n' >"$STUB/prs"
expect "--on starts from the head of the first, on its crates and locks, not from a fork's of that name" \
  "start: 104-i-104 at $tmp/w104 $(git -C "$tmp/origin.git" rev-parse refs/pull/7/head)" \
  "$(on 104 other) $(git -C "$tmp/w104" rev-parse HEAD)"
echo "7 other false" >"$STUB/prs"
expect "--list says it" "#104 104-i-104 (started, on #$pr other) [building]: crates b; locks cargo-lock" "$(tools/start.sh --list | grep '^#104')"
expect "a first has one second at a time" "start: refused: other has a second already (104-i-104)" "$(on 105 other)"
git -C "$tmp/w104" push -q origin HEAD:refs/pull/10/head
printf '7 other false\n10 104-i-104 false\n' >"$STUB/prs"
expect "a second is no first while its own is open" "start: refused: 104-i-104 is itself on #$pr other, which is not merged" "$(on 105 104-i-104)"
cat >"$tmp/bin/see" <<EOF
#!/bin/sh
[ -e crates/b/faulty.rs ] && echo faulty >"$tmp/seen" || echo clean >"$tmp/seen"
[ ! -e Cargo.lock ] || echo with a lock file >>"$tmp/seen"
EOF
chmod +x "$tmp/bin/see"
export EVERYGRAPH_MERGE_WT=$tmp/mwt EVERYGRAPH_MERGE_GATE=see
merges() { tools/merge.sh --dry-run 10 2>&1 | grep -E '^merge:|refused' | sed 's/^\[merge\] //' | paste -sd'|'; }
kept="merge that first, then its final head into 104-i-104, and dev after it|merge: refused 10"
echo OPEN >"$STUB/state-7"
expect "merge.sh refuses the second while the first is open, and says so" \
  "refused #10: it is on #$pr other, which is OPEN: $kept" "$(merges)"
echo CLOSED >"$STUB/state-7"; echo MERGED >"$STUB/state-other"
expect "and when it was closed without a merge, whatever became of another of its branch name" \
  "refused #10: it is on #$pr other, which is CLOSED: $kept" "$(merges)"
touch "$STUB/down"
expect "and when GitHub does not say" "refused #10: it is on #$pr other, which is not readable: $kept" "$(merges)"
rm "$STUB/down"
# The review takes a file out of the first, which then enters dev as a squash.
git switch -q --detach "$(git -C "$ORIGIN" rev-parse refs/pull/7/head)"
git rm -q crates/b/faulty.rs; git commit -q -m "fix round"; git push -q origin HEAD:refs/pull/7/head
final=$(git rev-parse HEAD)
git switch -q --detach origin/dev; git merge -q --squash "$final" >/dev/null; git commit -q -m "first"; git push -q origin HEAD:dev
squash=$(git rev-parse HEAD); echo "$squash" >"$STUB/squash-7"
git switch -q dev; echo MERGED >"$STUB/state-7"
lacks="refused #10: it lacks the final head of #$pr other: merge $final (refs/pull/7/head) into 104-i-104, then its squash $squash, and dev after it|merge: refused 10"
expect "a merged first whose fix round is not in the second: refused, with what to do" "$lacks" "$(merges)"
git -C "$tmp/w104" fetch -q origin dev; git -C "$tmp/w104" merge -q -m dev origin/dev >/dev/null; git -C "$tmp/w104" push -q origin HEAD:refs/pull/10/head
expect "dev alone does not bring it" "$lacks" "$(merges)"
git -C "$tmp/w104" merge -q -m final "$final" >/dev/null; git -C "$tmp/w104" push -q origin HEAD:refs/pull/10/head
expect "with it the second goes in, without what the review took out" "merge: tested 10 clean with a lock file" \
  "$(merges) $(paste -sd' ' "$tmp/seen")"
# A third takes a file of the first out of dev.
right=$(git -C "$tmp/w104" rev-parse HEAD)
git switch -q --detach origin/dev; git rm -q Cargo.lock; git commit -q -m "third"; git push -q origin HEAD:dev
third=$(git rev-parse --short HEAD); git switch -q dev
expect "what a third took out of the first stays out" "merge: tested 10 clean" "$(merges) $(paste -sd' ' "$tmp/seen")"
git -C "$tmp/w104" fetch -q origin dev; git -C "$tmp/w104" reset -q --hard "$final"
echo own >"$tmp/w104/crates/b/own.rs"; git -C "$tmp/w104" add -A; git -C "$tmp/w104" commit -q -m own
back="refused #10: $third changed files of #$pr other after it entered dev, and what they took out would come back: merge $squash into 104-i-104 before any later commit of dev. When 104-i-104 has one already: from its commit before that, merge $squash, then dev, and merge the result into 104-i-104|merge: refused 10"
git -C "$tmp/w104" push -q -f origin HEAD:refs/pull/10/head
expect "it would come back with a second that has not the squash of the first" "$back" "$(merges)"
git -C "$tmp/w104" merge -q -m dev origin/dev >/dev/null; git -C "$tmp/w104" push -q -f origin HEAD:refs/pull/10/head
expect "or that has it only with the rest of dev" "$back" "$(merges)"
late=$(git -C "$tmp/w104" rev-parse HEAD); git -C "$tmp/w104" reset -q --hard HEAD^1
git -C "$tmp/w104" merge -q -m squash "$squash" >/dev/null; git -C "$tmp/w104" merge -q -m dev origin/dev >/dev/null
again=$(git -C "$tmp/w104" rev-parse HEAD); git -C "$tmp/w104" reset -q --hard "$late"
git -C "$tmp/w104" merge -q -m again "$again" >/dev/null; git -C "$tmp/w104" push -q origin HEAD:refs/pull/10/head
expect "the way that the refusal names lets it in, without a forced push" "merge: tested 10 clean" \
  "$(merges) $(paste -sd' ' "$tmp/seen")"
echo null >"$STUB/squash-7"
expect "a squash that GitHub does not name is refused" \
  "refused #10: it is on #$pr other, whose squash in dev is not known (GitHub says null)|merge: refused 10" "$(merges)"
echo "$squash" >"$STUB/squash-7"
git -C "$tmp/w104" reset -q --hard "$right"; git -C "$tmp/w104" push -q -f origin HEAD:refs/pull/10/head
echo "10 104-i-104 false" >"$STUB/prs"
expect "and may be a first" "start: 105-i-105 at $tmp/w105" "$(on 105 104-i-104)"
for n in 104 105; do
  tools/start.sh --release "$n-i-$n" >/dev/null; git worktree remove "$tmp/w$n"; git branch -q -D "$n-i-$n"
done

# The worker's pull request is merged: merge.sh releases its record.
echo change >"$tmp/w1/crates/a/lib.rs"; git -C "$tmp/w1" commit -q -am "change a"
git -C "$tmp/w1" push -q origin "HEAD:refs/pull/9/head"
echo "9 101-i-101 false" >"$STUB/prs"
expect "merge.sh merges" "merge: merged 9" "$(tools/merge.sh 9 2>/dev/null | tail -n 1)"
: >"$STUB/prs"
expect "a merge releases" "" "$(tools/start.sh --list)"
expect "the crate is free again" "start: 102-i-102 at $tmp/w2" "$(tools/start.sh 102 --crates a --worktree "$tmp/w2")"

# Without --worktree: wt-BRANCH in $EVERYGRAPH_SCRATCH, by default the `scratch` beside
# $EVERYGRAPH_DATA; neither set is an error before anything is made.
out=$(env -u EVERYGRAPH_SCRATCH -u EVERYGRAPH_DATA tools/start.sh 103 --crates c 2>&1 || true)
expect "without --worktree or a variable, start stops, says why and makes nothing" "1 no" \
  "$(grep -c 'set EVERYGRAPH_SCRATCH or EVERYGRAPH_DATA' <<<"$out") $(git show-ref -q refs/heads/103-i-103 && echo yes || echo no)"
expect "the scratch beside EVERYGRAPH_DATA" "start: 103-i-103 at $tmp/scratch/wt-103-i-103" \
  "$(env -u EVERYGRAPH_SCRATCH EVERYGRAPH_DATA="$tmp/data" tools/start.sh 103 --crates c)"
tools/start.sh --release 103-i-103 >/dev/null
git worktree remove "$tmp/scratch/wt-103-i-103"; git branch -q -D 103-i-103
expect "EVERYGRAPH_SCRATCH first" "start: 103-i-103 at $tmp/s2/wt-103-i-103" \
  "$(EVERYGRAPH_SCRATCH=$tmp/s2 EVERYGRAPH_DATA="$tmp/data" tools/start.sh 103 --crates c)"

echo "test_start: $fails failed"
[ $fails = 0 ]
