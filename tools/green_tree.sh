#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# The trees on which `tools/gate.sh merge` or `full` passed, so that the same gate need not
# run again on the same tree (a branch merged with the tip of dev, then its squash on that
# tip). One `TREE FLAGS` line per green run, FLAGS as `merge`, `merge+oracle`,
# `merge+full+miri+oracle`, in <common git dir>/everygraph-green-trees; the file keeps the
# last 300 lines.
#
#   tools/green_tree.sh tree               the tree of HEAD, when the work tree has no
#                                          change git sees (modified or untracked); else
#                                          nothing
#   tools/green_tree.sh record TREE FLAGS  record TREE when it is still the clean tree
#   tools/green_tree.sh has TREE FLAGS     status 0 when TREE passed with every one of FLAGS
set -euo pipefail
file=$(git rev-parse --path-format=absolute --git-common-dir)/everygraph-green-trees

clean_tree() { [ -z "$(git status --porcelain)" ] && git rev-parse 'HEAD^{tree}'; }

case ${1:-} in
  tree) clean_tree || true ;;
  record)
    [ $# = 3 ] || exit 2
    [ "$(clean_tree || true)" = "$2" ] || exit 0
    echo "$2 $3" >>"$file"
    if [ "$(wc -l <"$file")" -gt 400 ]; then
      tail -n 300 "$file" >"$file.$$" && mv "$file.$$" "$file"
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
  *) echo "usage: tools/green_tree.sh tree | record TREE FLAGS | has TREE FLAGS" >&2; exit 2 ;;
esac
