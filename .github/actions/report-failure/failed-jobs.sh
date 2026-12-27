#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# The jobs of a run that failed, hit their time limit or never got a runner, one
# `NAME<TAB>URL<TAB>BEFORE` per line. BEFORE says where a job stopped that did not reach what
# it checks: `no runner`, or the step of its preparation (its set-up, an action of another
# repository, a step whose name starts with Install, Cache or Use). It is empty for the others.
#
#   failed-jobs.sh OWNER/REPO RUN_ID [ATTEMPT]
#
# The jobs API gives the last two the conclusion `cancelled`, as it does a job of a run that
# someone or a newer run cancelled; only their annotations tell them apart. A job whose
# annotations cannot be read counts as failed.
set -euo pipefail
repo=$1 run=$2 attempt=${3:-1}
jobs=$(gh api --paginate "repos/$repo/actions/runs/$run/attempts/$attempt/jobs?per_page=100" \
  --jq '.jobs[] | [.conclusion, .id, .name, .html_url, (if (.runner_name // "") == "" then "no runner" else
    ([.steps[] | select(.conclusion == "failure" or .conclusion == "cancelled" or .conclusion == "timed_out") | .name][0] // "")
    end)] | @tsv')
while IFS=$'\t' read -r conclusion id name url step; do
  case $conclusion in
    failure | timed_out) ;;
    cancelled)
      own=$(gh api "repos/$repo/check-runs/$id/annotations" --jq '[.[] | select(.message |
        contains("exceeded the maximum execution time") or contains("was not acquired by Runner"))] | length' </dev/null) || own=1
      [ "$own" != 0 ] || continue ;;
    *) continue ;;
  esac
  grep -qE '^(no runner$|Set up job$|Install|Cache |Use |Run [A-Za-z0-9])' <<<"$step" || step=""
  printf '%s\t%s\t%s\n' "$name" "$url" "$step"
done <<<"$jobs"
