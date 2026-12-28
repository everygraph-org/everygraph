#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# The trees on which `tools/gate.sh merge` or `full` passed, so that the same gate need not
# run again on the same tree (a branch merged with the tip of dev, then its squash on that
# tip). One `TREE FLAGS` line per green run, FLAGS as `merge`, `merge+oracle`,
# `merge+full+miri+oracle`, in <common git dir>/everygraph-green-trees; the file keeps the
# last 3000 lines.
#
# A green `tools/gate.sh changed` leaves another mark, `TREE tests=PACKAGE,PACKAGE` (or
# `tests=--workspace`): the packages whose tests it ran, at tier `pr`. It is no FLAGS, so no
# merge takes it for a green gate: `merge` leaves out the tests of those packages alone.
#
# `merge` leaves a third at the end of each green step, also in a run that is red or stopped:
# `TREE step=KEY:NAME`, KEY for what the tree does not hold (tools/gate.sh). The same run on the
# same tree leaves that step out, and no other run does. A failed step leaves
# `TREE red=KEY:NAME`, which takes an older green mark back.
#
# A mark says nothing of the files that git ignores (/data/, /target/): a test that reads one
# may pass where it is and fail where it is not.
#
#   tools/green_tree.sh tree               the tree of HEAD, when the work tree has no
#                                          change git sees (modified or untracked); else
#                                          nothing
#   tools/green_tree.sh record TREE FLAGS  record TREE when it is still the clean tree
#   tools/green_tree.sh has TREE FLAGS     status 0 when TREE passed with every one of FLAGS
#   tools/green_tree.sh tested TREE        the packages of its marks `tests=`, one per line
#   tools/green_tree.sh steps TREE KEY     the steps whose last mark of KEY is green, one per line
set -euo pipefail
file=$(git rev-parse --path-format=absolute --git-common-dir)/everygraph-green-trees

clean_tree() { [ -z "$(git status --porcelain)" ] && git rev-parse 'HEAD^{tree}'; }

case ${1:-} in
  tree) clean_tree || true ;;
  record)
    [ $# = 3 ] || exit 2
    [ "$(clean_tree || true)" = "$2" ] || exit 0
    echo "$2 $3" >>"$file"
    if [ "$(wc -l <"$file")" -gt 4000 ]; then
      tail -n 3000 "$file" >"$file.$$" && mv "$file.$$" "$file"
    fi
    ;;
  has)
    [ $# = 3 ] && [ -f "$file" ] || exit 1
    while read -r tree flags; do
      [ "$tree" = "$2" ] || continue
      missing=0
      for f in ${3//+/ }; do [[ "+$flags+" == *"+$f+"* ]] || missing=1; done
      [ $missing = 1 ] || exit 0
    done <"$file"
    exit 1
    ;;
  tested)
    [ $# = 2 ] || exit 2
    [ ! -f "$file" ] || sed -n "s/^$2 tests=//p" "$file" | tr , '\n' | sort -u ;;
  steps)
    [ $# = 3 ] || exit 2
    [ ! -f "$file" ] || awk -v tree="$2" -v key="$3" '
      $1 == tree && split($2, mark, /[=:]/) == 3 && mark[2] == key { last[mark[3]] = mark[1] }
      END { for (name in last) if (last[name] == "step") print name }' "$file" ;;
  *) echo "usage: tools/green_tree.sh tree | record TREE FLAGS | has TREE FLAGS | tested TREE | steps TREE KEY" >&2; exit 2 ;;
esac
