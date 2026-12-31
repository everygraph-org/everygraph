#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# Starts a worker on one issue, only when its pieces are free (docs/WORK.md § 1). A lock of
# tools/locks.txt has one owner at a time. A crate is building from its start to an open
# pull request that is not a draft, then in review. A building crate has one owner; a
# crate in review takes one more lane, started with --paths, whose paths meet no file of
# the diff of the pull request in review.
#
#   tools/start.sh N --crates A,B [--locks X,Y] [--paths GLOB,GLOB] [--on BRANCH] [--worktree PATH]
#   tools/start.sh --list               what is held, by whom, and its state
#   tools/start.sh --release BRANCH     remove the record of BRANCH (tools/merge.sh does
#                                       this after a merge)
#
# N is an open issue that the owner's account wrote: text of any other is no brief. The
# worktree (default wt-<branch> in $EVERYGRAPH_SCRATCH, by default the `scratch` beside
# $EVERYGRAPH_DATA) gets a new branch, N and the first words of the issue's title
# (`963-the-plan-lives-only-on-github`), from origin/dev or --on. The record is
# <common git dir>/everygraph-starts/<branch>, never committed. An open pull request
# holds the crates its diff touches (crates/<name>/), and the locks of its record, or
# without a record those whose paths its diff touches. A started issue with no pull
# request, or with a draft one, is building. A GLOB of --paths is a path of the
# repository; one that ends in / is a directory, and `*` matches across directories.
# With --on, the new branch starts from the head of the pull request of BRANCH, the first,
# which must be in review, of this repository and by the account that runs this, and takes its
# crates and locks too. A first has one second at a time, and a second is no first until its own
# first is merged. The record keeps the number of the first, and tools/merge.sh lets the second
# in only once that one is merged, and its final head and its squash are in the second (the squash
# before the rest of dev, when a later commit changed a file of the first).
# Refused when a lock is held; when a crate is held without --paths, or by a builder, or
# by two holders already; or when a path meets a file of the holder's diff.
# Refused too when the open pull requests cannot be read: what is held is not known then.
# The last line is `start: BRANCH at PATH` or `start: refused ...`.
set -euo pipefail
cd "$(dirname "$0")/.."

usage() { echo "usage: tools/start.sh N --crates A,B [--locks X,Y] [--paths GLOB,GLOB] [--on BRANCH] [--worktree PATH] | --list | --release BRANCH" >&2; exit 2; }
common=$(git rev-parse --path-format=absolute --git-common-dir)
records=$common/everygraph-starts
mkdir -p "$records"
exec 9>>"$common/everygraph-starts.lock"
flock -w 60 9 || { echo "start: busy"; exit 75; }

declare -A lockpaths
while read -r name lpaths; do
  case $name in '' | '#'*) continue ;; esac
  lockpaths[$name]=$lpaths
done <tools/locks.txt

field() { sed -n "s/^$2 //p" "$1"; }  # field RECORD KEY

on_of() { local on; on=$(field "$1" on); echo "${on:+, on #$on}"; }  # on_of RECORD: the first it is on

# Whether the file $1 is under the path $2 of tools/locks.txt or of --paths.
under() {
  local pat=$2
  [[ $pat == */ ]] && pat+="*"
  # shellcheck disable=SC2053  # $pat is a glob
  [[ $1 == $pat ]]
}

# The locks whose paths the diff of the commit $1 touches; $2 holds its file names.
pr_locks() {
  local lock pat file patch out=() pats
  for lock in "${!lockpaths[@]}"; do
    read -ra pats <<<"${lockpaths[$lock]}"
    for pat in "${pats[@]}"; do
      local word=""
      if [[ $pat == *:* ]]; then word=${pat#*:}; pat=${pat%%:*}; fi
      for file in $2; do
        under "$file" "$pat" || continue
        if [ -n "$word" ]; then
          patch=$(git diff --no-renames "origin/dev...$1" -- "$file") || return 1
          awk -v w="$word" '/^[-+][^-+]/ && index($0, w) { found = 1 } END { exit !found }' <<<"$patch" || continue
        fi
        out+=("$lock"); continue 3
      done
    done
  done
  [ ${#out[@]} = 0 ] || printf '%s\n' "${out[@]}" | sort | tr '\n' ' '
}

# Every holder: one line each of `LABEL|CRATES|LOCKS|STATE|BRANCH|OURS|HEAD|FILES`. STATE is
# `building` or `in review`. OURS is the number of its pull request, when that is of this
# repository and by the account that runs this: anyone may give a branch of a fork the name of
# ours. HEAD is the commit of its pull request, and FILES the names of its diff, both names of
# a rename. The diff comes from git: GitHub gives none above 300 files. The status is 1 when
# one is not read (`set -e` does not hold in the substitution that calls it).
holders() {
  local -A seen
  local me prs n branch draft head fork author ours r names files crates locks state missing=()
  me=$(gh api user -q .login) || return 1
  prs=$(gh pr list --state open -L 200 --json number,headRefName,isDraft,headRefOid,isCrossRepository,author \
    -q '.[] | "\(.number) \(.headRefName) \(.isDraft) \(.headRefOid) \(.isCrossRepository) \(.author.login)"') || return 1
  while read -r n branch draft head _; do
    [ -z "$n" ] || git cat-file -e "$head^{commit}" 2>/dev/null || missing+=("refs/pull/$n/head")
  done <<<"$prs"
  if [ ${#missing[@]} -gt 0 ]; then
    git fetch -q --refmap= --no-write-fetch-head origin "${missing[@]}" || return 1
  fi
  while read -r n branch draft head fork author; do
    [ -n "$n" ] || continue
    ours=""; [ "$fork $author" != "false $me" ] || ours=$n
    names=$(git diff --name-only --no-renames "origin/dev...$head") || return 1
    files=$(tr '\n' ' ' <<<"$names")
    crates=$(sed -n 's|^crates/\([^/]*\)/.*|\1|p' <<<"$names" | sort -u | tr '\n' ' ')
    state="in review"; [ "$draft" != true ] || state=building
    r=$records/$branch
    if [ -n "$ours" ] && [ -f "$r" ]; then
      seen[$branch]=1
      crates=$(tr ' ' '\n' <<<"$crates $(field "$r" crates)" | sed '/^$/d' | sort -u | tr '\n' ' ')
      locks=$(field "$r" locks)
      echo "PR #$n $branch (started #$(field "$r" issue)$(on_of "$r"))|$crates|$locks|$state|$branch|$ours|$head|$files"
    else
      locks=$(pr_locks "$head" "$names") || return 1
      echo "PR #$n $branch|$crates|$locks|$state|$branch|$ours|$head|$files"
    fi
  done <<<"$prs"
  for r in "$records"/*; do
    [ -f "$r" ] || continue
    branch=${r##*/}
    [ -z "${seen[$branch]:-}" ] || continue
    echo "#$(field "$r" issue) $branch (started$(on_of "$r"))|$(field "$r" crates)|$(field "$r" locks)|building|$branch|||"
  done
}

unread="the open pull requests cannot be read"
case ${1:-} in
  --list)
    [ $# = 1 ] || usage
    held=$(holders) || { echo "start: refused: $unread" >&2; exit 1; }
    while IFS='|' read -r who crates locks state _; do
      [ -n "$who" ] || continue
      read -ra c <<<"$crates"; read -ra l <<<"$locks"
      echo "$who [$state]: crates ${c[*]:-none}; locks ${l[*]:-none}"
    done <<<"$held"
    exit 0 ;;
  --release)
    [ $# = 2 ] || usage
    if [ -f "$records/$2" ]; then rm -f "$records/$2"; echo "start: released $2"; fi
    exit 0 ;;
esac

[[ ${1:-} =~ ^[0-9]+$ ]] || usage
issue=$1; shift
crates="" locks="" paths="" on="" wt=""
while [ $# -gt 0 ]; do
  [ $# -ge 2 ] || usage
  case $1 in
    --crates) crates=${2//,/ } ;;
    --locks) locks=${2//,/ } ;;
    --paths) paths=${2//,/ } ;;
    --on) on=$2 ;;
    --worktree) wt=$2 ;;
    *) usage ;;
  esac
  shift 2
done

git fetch -q origin dev
json=$(gh issue view "$issue" --json author,state,title,url) || { echo "start: refused: gh issue view $issue failed"; exit 2; }
why=$(jq -r --arg me "$(gh api user -q .login)" '
  if (.url | contains("/issues/") | not) then "a pull request"
  elif .author.login != $me then "by \(.author.login), not \($me)"
  elif .state != "OPEN" then .state
  else "" end' <<<"$json")
[ -z "$why" ] || { echo "start: refused: #$issue is $why"; exit 2; }
# Six words of the title at most, of letters and digits only.
branch=$(jq -r --arg n "$issue" '[$n] + ([.title | ascii_downcase | scan("[a-z0-9]+")][:6]) | join("-")' <<<"$json")
for c in $crates; do
  git cat-file -e "origin/dev:crates/$c" 2>/dev/null || { echo "start: refused: no crate $c"; exit 2; }
done
for l in $locks; do
  [ -n "${lockpaths[$l]:-}" ] || { echo "start: refused: no lock $l (tools/locks.txt)"; exit 2; }
done
for r in "$records"/*; do
  [ ! -f "$r" ] || [ "$(field "$r" issue)" != "$issue" ] ||
    { echo "start: refused: #$issue is already started (${r##*/})"; exit 1; }
done

held=$(holders) || { echo "start: refused: $unread"; exit 1; }
base=origin/dev
if [ -n "$on" ]; then
  first=$(awk -F'|' -v b="$on" '$5 == b && $6 != "" && $4 == "in review" { print $6, $7; exit }' <<<"$held")
  [ -n "$first" ] || { echo "start: refused: $on has no pull request of ours in review"; exit 1; }
  read -r first base <<<"$first"
  for r in "$records"/*; do
    [ ! -f "$r" ] || [ "$(field "$r" on)" != "$first $on" ] || { echo "start: refused: $on has a second already (${r##*/})"; exit 1; }
  done
  below=$([ ! -f "$records/$on" ] || field "$records/$on" on)
  if [ -n "$below" ] && awk -F'|' -v n="${below% *}" '$6 == n { found = 1 } END { exit !found }' <<<"$held"; then
    echo "start: refused: $on is itself on #$below, which is not merged"; exit 1
  fi
fi
conflicts=()
declare -A sharing=()
read -ra globs <<<"$paths"
while IFS='|' read -r who held_crates held_locks state branch_held _ _ files; do
  [ -z "$on" ] || [ "$branch_held" != "$on" ] || continue
  for c in $crates; do
    [[ " $held_crates " == *" $c "* ]] || continue
    if [ -z "$paths" ]; then conflicts+=("crate $c by $who"); continue; fi
    if [ "$state" != "in review" ]; then conflicts+=("crate $c by $who, building"); continue; fi
    sharing[$c]=$((${sharing[$c]:-0} + 1))
    for file in $files; do
      for g in "${globs[@]}"; do
        if under "$file" "$g"; then conflicts+=("crate $c by $who: $g meets $file"); break; fi
      done
    done
  done
  for l in $locks; do [[ " $held_locks " != *" $l "* ]] || conflicts+=("lock $l by $who"); done
done <<<"$held"
for c in "${!sharing[@]}"; do
  [ "${sharing[$c]}" -lt 2 ] || conflicts+=("crate $c by ${sharing[$c]} pull requests in review")
done
if [ ${#conflicts[@]} -gt 0 ]; then
  printf '%s\n' "${conflicts[@]/#/held: }" >&2
  echo "start: refused: ${#conflicts[@]} held (tools/start.sh --list)"; exit 1
fi

if [ -z "$wt" ]; then
  scratch=${EVERYGRAPH_SCRATCH:-$(dirname "${EVERYGRAPH_DATA:?set EVERYGRAPH_SCRATCH or EVERYGRAPH_DATA}")/scratch}
  wt=$scratch/wt-$branch
fi
git worktree add -q -b "$branch" "$wt" "$base"
{
  printf 'issue %s\ncrates %s\nlocks %s\npaths %s\nworktree %s\n' "$issue" "$crates" "$locks" "$paths" "$wt"
  [ -z "$on" ] || printf 'on %s %s\n' "$first" "$on"
} >"$records/$branch"
echo "start: $branch at $wt"
