#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# The one way a pull request enters dev: its head squashed on the tip of dev in one
# kept merge worktree, tools/gate.sh merge on the result, then the merge on GitHub. Run by
# the coordinator only, one run at a time (a lock file in the common git directory).
#
#   tools/merge.sh [--dry-run] N [N...]      merge pull requests N..., in this order
#   tools/merge.sh --dry-run --head REF...   the same on local refs, with no GitHub call
#   tools/merge.sh --lock -- COMMAND...      run COMMAND under the merge lock: the
#                                            coordinator's direct commits to dev
#
# In order: tools/promote.sh; fetch, and record the tip of origin/dev; only open pull requests
# of this repository's branches by the account the coordinator works as (`gh api user`: the
# gate runs their code on this host) that close no issue with a box they do not tick
# (tools/record.py --check, one pull request at a time); one that was started on another
# (tools/start.sh --on) only when that one is merged, its final head is in this one, and what
# dev changed after it cannot come back with this one (`lacks_first`); in the
# worktree, reset to the tip, then `git merge --squash` and one commit per pull request (one
# that does not apply is left out: merge dev into its branch); the gate on the result, unless
# tools/green_tree.sh has that tree green with the flags it needs. Green and origin/dev still
# at the tip: `gh pr merge --squash --match-head-commit` in the same order (the commit is the
# title and the number, its body only the pull request's own closing keywords), tools/start.sh
# --release of each branch, and the record in the issues (tools/record.py: the ticked boxes,
# the new ones, the closed and the reopened issues), then the tree of origin/dev must be the
# tested tree, or the script stops and runs the gate on origin/dev. Last, the document checks
# that read GitHub, whose findings are printed. Red: a batch is tested again as halves, so that
# only the failing pull requests stay out.
#
# EVERYGRAPH_MERGE_WT      the kept worktree (default merge-wt beside $EVERYGRAPH_DATA)
# EVERYGRAPH_MERGE_GATE    the gate command, run in the worktree (default tools/gate.sh merge,
#                          with --oracle and --seeded for the halves of the oracle that the
#                          batch can change: tools/changed_crates.py --oracle)
# EVERYGRAPH_LOCK_WAIT     seconds that --lock waits for the lock (default 3600)
#
# The gate runs under tools/bound.sh with a limit of 20G (its lanes build the largest crate in
# three forms at once, of 3.4 GB each: 16G was passed), on the cores of the host lock's class
# `gate`, where it goes before the lanes' work (CPUWeight=1000: on a full host a test passed
# its time limit), and its test steps take that class's lock, as every other gate of the host
# does (tools/host_lock.sh). Logs go to
# <common git dir>/everygraph-merge-logs/. The last line is one of
#   merge: merged N... | merge: tested N... (dry run)    then any of
#   red N log=PATH | conflict N... | refused N... | unmerged N |
#   reopened N... (an issue is open that N closed, or was closed before a BOX line of N:
#   its lines are above) |
#   unrecorded N... (the record is not complete: read why, then run tools/record.py N...)
#   merge: nothing | merge: busy | merge: moved | merge: mismatch ... log=PATH
# Status 0 when every pull request asked for was merged (tested in a dry run).
set -euo pipefail
cd "$(dirname "$0")/.."
root=$PWD

usage() { echo "usage: tools/merge.sh [--dry-run] N... | --dry-run --head REF... | --lock -- COMMAND..." >&2; exit 2; }
common=$(git rev-parse --path-format=absolute --git-common-dir)
lockfile=$common/everygraph-merge.lock

if [ -n "${EVERYGRAPH_MERGE_LOCKED:-}" ]; then
  echo "merge: refused: already under the merge lock (a nested lock deadlocks)"; exit 2
fi
if [ "${1:-}" = --lock ]; then
  if [ "${2:-}" != -- ] || [ $# -lt 3 ]; then usage; fi
  shift 2
  exec 9>>"$lockfile"
  flock -w "${EVERYGRAPH_LOCK_WAIT:-3600}" 9 || { echo "lock: timeout"; exit 75; }
  EVERYGRAPH_MERGE_LOCKED=1 "$@" 9>&-
  exit
fi

dry=0 heads=0 numbers=0 items=()
for a in "$@"; do
  case $a in
    --dry-run) dry=1 ;; --head) heads=1 ;;
    -*) usage ;;
    *) [[ $a =~ ^[0-9]+$ ]] && numbers=1; items+=("$a") ;;
  esac
done
[ ${#items[@]} -gt 0 ] || usage
if [ $heads = 1 ]; then
  if [ $dry = 0 ] || [ $numbers = 1 ]; then usage; fi
else
  for a in "${items[@]}"; do [[ $a =~ ^[0-9]+$ ]] || usage; done
fi

exec 9>>"$lockfile"
flock -n 9 || { echo "merge: busy"; exit 75; }

wt=${EVERYGRAPH_MERGE_WT:-$(dirname "${EVERYGRAPH_DATA:?set EVERYGRAPH_MERGE_WT or EVERYGRAPH_DATA}")/merge-wt}
read -ra gate <<<"${EVERYGRAPH_MERGE_GATE:-tools/gate.sh merge}"
scope=("$(cd "$(dirname "$0")" && pwd)/bound.sh" --first --weight 1000 20G)
logs=$common/everygraph-merge-logs/$(date -u +%Y%m%dT%H%M%S)
mkdir -p "$logs"
say() { echo "[merge] $*" >&2; }

tip=""
# shellcheck disable=SC2317  # called by the trap
cleanup() {
  if [ -n "$tip" ] && [ -d "$wt" ]; then
    git -C "$wt" checkout -q -f --detach "$(git rev-parse origin/dev)" 2>/dev/null || true
    git -C "$wt" clean -fdq 2>/dev/null || true
  fi
}
trap cleanup EXIT
trap 'exit 130' INT TERM

if [ $heads = 0 ]; then
  dryflag=(); [ $dry = 0 ] || dryflag=(--dry-run)
  tools/promote.sh "${dryflag[@]}" 9>&- || say "tools/promote.sh failed; merging goes on"
fi
git fetch -q origin dev
tip=$(git rev-parse origin/dev)
say "tip of origin/dev: $tip"

if [ ! -d "$wt" ]; then
  git worktree add -q --detach "$wt" "$tip"
elif [ "$(git -C "$wt" rev-parse --path-format=absolute --git-common-dir)" != "$common" ]; then
  echo "merge: refused: $wt is not a worktree of $root"; exit 2
fi

declare -A sha title body branch
labels=() refused=() conflicts=() reds=() accepted=() applied=()
declare -A redlog
owner="" me=""
# lacks_first BRANCH HEAD: when BRANCH was started on another pull request, the first
# (tools/start.sh --on), and HEAD may not enter dev yet, why. The first must be merged, and its
# final head be in HEAD: dev has it as a squash, which does not say that HEAD holds its older
# commits, so what its review took out would come back with HEAD, and no conflict would say so.
# In the same way what a later commit of dev took out of the first would come back. It does not
# when HEAD has merged that squash itself, before the rest of dev: git then sees the later
# commit as the change that it is. Without that merge, no later commit may touch a file of the
# first.
lacks_first() {
  local on n state="" final="" squash="" merges files=() later
  on=$(sed -n 's/^on //p' "$common/everygraph-starts/$1" 2>/dev/null) || true
  [ -n "$on" ] || return 0
  n=${on%% *}
  read -r state final squash < <(gh pr view "$n" --json state,headRefOid,mergeCommit \
    -q '"\(.state) \(.headRefOid) \(.mergeCommit.oid)"') || true
  if [ "$state" != MERGED ]; then
    echo "it is on #$on, which is ${state:-not readable}: merge that first, then its final head into $1, and dev after it"
  elif ! git -C "$wt" merge-base --is-ancestor "$final" "$2" 2>/dev/null; then
    echo "it lacks the final head of #$on: merge $final (refs/pull/$n/head) into $1, then its squash $squash, and dev after it"
  elif ! git -C "$wt" merge-base --is-ancestor "$squash" "$tip" 2>/dev/null; then
    echo "it is on #$on, whose squash in dev is not known (GitHub says ${squash:-nothing})"
  else
    merges=$(git -C "$wt" rev-list --merges --parents "$tip..$2")
    [[ " ${merges//$'\n'/ } " != *" $squash "* ]] || return 0
    mapfile -d "" -t files < <(git -C "$wt" diff -z --name-only --no-renames "$squash^" "$squash")
    later=$(git -C "$wt" log --format=%h "$squash..$tip" -- "${files[@]}" | paste -sd' ')
    [ -z "$later" ] ||
      echo "$later changed files of #$on after it entered dev, and what they took out would come back: merge $squash into $1 before any later commit of dev. When $1 has one already: from its commit before that, merge $squash, then dev, and merge the result into $1"
  fi
}
for it in "${items[@]}"; do
  if [ $heads = 1 ]; then
    sha[$it]=$(git rev-parse --verify "$it^{commit}")
    title[$it]=$(git log -1 --format=%s "${sha[$it]}")
    body[$it]=""
    labels+=("$it"); continue
  fi
  [ -n "$owner" ] || { owner=$(gh repo view --json owner -q .owner.login); me=$(gh api user -q .login); }
  json=$(gh pr view "$it" --json author,headRepositoryOwner,isCrossRepository,state,baseRefName,headRefName,title,body) ||
    { say "refused #$it: gh pr view failed"; refused+=("$it"); continue; }
  why=$(jq -r --arg o "$owner" --arg me "$me" '
    if .isCrossRepository then "from a fork"
    elif .author.login != $me then "author \(.author.login) is not \($me)"
    elif .headRepositoryOwner.login != $o then "head repository of \(.headRepositoryOwner.login)"
    elif .state != "OPEN" then "state \(.state)"
    elif .baseRefName != "dev" then "base \(.baseRefName)"
    else "" end' <<<"$json")
  if [ -n "$why" ]; then say "refused #$it: $why"; refused+=("$it"); continue; fi
  branch[$it]=$(jq -r .headRefName <<<"$json")
  git -C "$wt" fetch -q origin "refs/pull/$it/head"
  sha[$it]=$(git -C "$wt" rev-parse FETCH_HEAD)
  why=$(lacks_first "${branch[$it]}" "${sha[$it]}")
  if [ -n "$why" ]; then say "refused #$it: $why"; refused+=("$it"); continue; fi
  say "#$it head ${sha[$it]}"
  title[$it]="$(jq -r .title <<<"$json") (#$it)"
  body[$it]=$(jq -r .body <<<"$json" | python3 tools/record.py --keywords)
  if ! python3 tools/record.py --check "$it" >&2; then
    say "refused #$it: tick each met box in its body with its evidence, move the others to an open issue (BOX #N: ...), or write Part of; a BOX line names an issue"
    refused+=("$it"); continue
  fi
  labels+=("$it")
done

# Reset the worktree to the tip and squash each of $@ on it, one commit each; `applied`
# gets those that applied. A pull request that does not apply is a conflict. GitHub merges
# without .gitattributes, so its `merge=union` is not used here either.
apply() {
  git -C "$wt" checkout -q -f --detach "$tip"; git -C "$wt" clean -fdq
  applied=()
  local l none; none=$(git hash-object -t tree /dev/null)
  for l in "$@"; do
    if git -C "$wt" --attr-source="$none" merge -q --squash "${sha[$l]}" >/dev/null 2>&1; then
      git -C "$wt" commit -q --no-verify --allow-empty -m "${title[$l]}" -m "${body[$l]}"
      applied+=("$l")
    else
      git -C "$wt" reset -q --hard HEAD; git -C "$wt" clean -fdq
      [[ " ${conflicts[*]} " == *" $l "* ]] || { say "conflict: $l does not apply"; conflicts+=("$l"); }
    fi
  done
}

runs=0 last_log="" tested_tree=""
run_gate() {
  runs=$((runs + 1))
  last_log=$logs/gate-$runs.log
  # The oracle's corpus half checks every kernel's answers and peak against its
  # declaration (3 to 4 minutes), its seeded half that it catches planted bugs (about
  # 200 s; daily in the long-run queue too). The default gate adds each half when the batch
  # changes a package it builds or tests, or what they depend on.
  local cmd=("${gate[@]}") need=merge tree half halves flag
  [[ " ${cmd[*]} " != *" full "* ]] || need+=+full
  [[ " ${cmd[*]} " != *" --miri "* ]] || need+=+miri
  halves=$(cd "$wt" && python3 tools/changed_crates.py --oracle "$tip") || halves=$'corpus\nseeded'
  for half in corpus seeded; do
    flag=$half; [ $half = seeded ] || flag=oracle
    if grep -qx "$half" <<<"$halves"; then
      need+=+$flag
      [ -n "${EVERYGRAPH_MERGE_GATE:-}" ] || cmd+=(--"$flag")
    elif [[ " ${cmd[*]} " == *" --$flag "* ]]; then
      need+=+$flag
    fi
  done
  # A tree that already passed the gate with these flags (tools/green_tree.sh): most often
  # a fixer's branch merged with this same tip. On one that only `changed` passed, or
  # where a gate was red or stopped, the gate itself leaves out what passed.
  tree=$(git -C "$wt" rev-parse "HEAD^{tree}")
  if (cd "$wt" && "$root/tools/green_tree.sh" has "$tree" "$need"); then
    say "gate: reused green of tree $tree ($need) on ${applied[*]:-the tip}"
    return 0
  fi
  say "gate $runs on ${applied[*]:-the tip}: ${cmd[*]} (log $last_log)"
  (cd "$wt" && EVERYGRAPH_MERGE_LOCKED=1 EVERYGRAPH_GATE_LOG=$last_log \
    "${scope[@]}" env --default-signal=INT "${cmd[@]}") 9>&- </dev/null >"$last_log.out" 2>&1
}

# Add to `accepted` (green together, in order) as many of $@ as pass the gate with it.
solve() {
  [ $# -gt 0 ] || return 0
  apply "${accepted[@]}" "$@"
  local new=("${applied[@]:${#accepted[@]}}")
  [ ${#new[@]} -gt 0 ] || return 0
  if run_gate; then
    say "green: ${applied[*]}"
    accepted=("${applied[@]}"); tested_tree=$(git -C "$wt" rev-parse "HEAD^{tree}")
    return 0
  fi
  if [ ${#new[@]} = 1 ]; then
    say "red: ${new[0]}"; reds+=("${new[0]}"); redlog[${new[0]}]=$last_log; return 0
  fi
  local half=$(((${#new[@]} + 1) / 2))
  solve "${new[@]:0:half}"
  solve "${new[@]:half}"
}
solve "${labels[@]}"

rest=""
for l in "${reds[@]}"; do rest+=" red $l log=${redlog[$l]}"; done
[ ${#conflicts[@]} = 0 ] || rest+=" conflict ${conflicts[*]}"
[ ${#refused[@]} = 0 ] || rest+=" refused ${refused[*]}"
status=0; [ -z "$rest" ] || status=1
if [ ${#accepted[@]} = 0 ]; then echo "merge:${rest:- nothing}"; exit 1; fi
if [ $dry = 1 ]; then echo "merge: tested ${accepted[*]}$rest"; exit $status; fi

git fetch -q origin dev
if [ "$(git rev-parse origin/dev)" != "$tip" ]; then
  say "origin/dev moved during the gate; nothing merged, run again"
  echo "merge: moved"; exit 4
fi
apply "${accepted[@]}"
[ "$(git -C "$wt" rev-parse "HEAD^{tree}")" = "$tested_tree" ] || { echo "merge: mismatch rebuilt tree"; exit 3; }

merged=()
for l in "${accepted[@]}"; do
  ok=0
  for _ in 1 2 3 4 5 6; do
    if out=$(gh pr merge "$l" --squash --match-head-commit "${sha[$l]}" \
      --subject "${title[$l]}" --body "${body[$l]}" 2>&1); then ok=1; break; fi
    grep -q "Base branch was modified" <<<"$out" || break
    sleep 5
  done
  if [ $ok = 0 ]; then say "gh pr merge $l failed: $out"; rest+=" unmerged $l"; status=1; break; fi
  merged+=("$l")
  tools/start.sh --release "${branch[$l]}" 9>&- >&2 || say "tools/start.sh --release ${branch[$l]} failed"
  for id in $(gh run list --branch "${branch[$l]}" -L 50 --json databaseId,status \
    -q '.[] | select(.status != "completed") | .databaseId'); do
    gh run cancel "$id" >/dev/null 2>&1 || true
  done
done
[ ${#merged[@]} -gt 0 ] || { echo "merge: nothing$rest"; exit 1; }
unrecorded=() reopened=()
for l in "${merged[@]}"; do
  code=0; python3 tools/record.py "$l" 9>&- >&2 || code=$?
  case $code in 0) ;; 3) reopened+=("$l") ;; *) unrecorded+=("$l") ;; esac
done
[ ${#reopened[@]} = 0 ] || { rest+=" reopened ${reopened[*]}"; status=1; }
[ ${#unrecorded[@]} = 0 ] || { rest+=" unrecorded ${unrecorded[*]}"; status=1; }

# The tree GitHub made must be the tree the gate tested, prefix by prefix.
git fetch -q origin dev
expected=$(git -C "$wt" rev-parse "HEAD~$((${#accepted[@]} - ${#merged[@]}))^{tree}")
if [ "$(git rev-parse "origin/dev^{tree}")" != "$expected" ]; then
  say "the tree of origin/dev is not the tested tree; the gate runs on origin/dev"
  tip=$(git rev-parse origin/dev); apply
  verdict=green; run_gate || verdict=red
  echo "merge: mismatch merged ${merged[*]} gate=$verdict$rest log=$last_log"; exit 3
fi
for check in check_adrs check_drift check_api_sketch; do
  (cd "$wt" && python3 "docs/tools/$check.py" --github) 9>&- >&2 || say "$check finds the lines above"
done
echo "merge: merged ${merged[*]}$rest"
exit $status
