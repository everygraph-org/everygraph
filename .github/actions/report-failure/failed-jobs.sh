#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# The jobs of a run that failed or hit their time limit, one `NAME<TAB>URL` per line:
#
#   failed-jobs.sh OWNER/REPO RUN_ID [ATTEMPT]
#
# The jobs API gives a job that hit its `timeout-minutes` the conclusion `cancelled`, as it
# does a job of a run that someone or a newer run cancelled. Only the first has the
# annotation "The job has exceeded the maximum execution time".
set -euo pipefail
repo=$1 run=$2 attempt=${3:-1}
jobs=$(gh api --paginate "repos/$repo/actions/runs/$run/attempts/$attempt/jobs?per_page=100" \
  --jq '.jobs[] | [.conclusion, .id, .name, .html_url] | @tsv')
while IFS=$'\t' read -r conclusion id name url; do
  case $conclusion in
    failure | timed_out) ;;
    cancelled)
      limit=$(gh api "repos/$repo/check-runs/$id/annotations" \
        --jq '[.[] | select(.message | contains("exceeded the maximum execution time"))] | length' </dev/null)
      [ "$limit" != 0 ] || continue ;;
    *) continue ;;
  esac
  printf '%s\t%s\n' "$name" "$url"
done <<<"$jobs"
