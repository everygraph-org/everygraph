#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# The jobs of a run that failed, hit their time limit or never got a runner, one
# `NAME<TAB>URL` per line:
#
#   failed-jobs.sh OWNER/REPO RUN_ID [ATTEMPT]
#
# The jobs API gives the last two the conclusion `cancelled`, as it does a job of a run that
# someone or a newer run cancelled; only their annotations tell them apart. A job whose
# annotations cannot be read counts as failed.
set -euo pipefail
repo=$1 run=$2 attempt=${3:-1}
jobs=$(gh api --paginate "repos/$repo/actions/runs/$run/attempts/$attempt/jobs?per_page=100" \
  --jq '.jobs[] | [.conclusion, .id, .name, .html_url] | @tsv')
while IFS=$'\t' read -r conclusion id name url; do
  case $conclusion in
    failure | timed_out) ;;
    cancelled)
      own=$(gh api "repos/$repo/check-runs/$id/annotations" --jq '[.[] | select(.message |
        contains("exceeded the maximum execution time") or contains("was not acquired by Runner"))] | length' </dev/null) || own=1
      [ "$own" != 0 ] || continue ;;
    *) continue ;;
  esac
  printf '%s\t%s\n' "$name" "$url"
done <<<"$jobs"
