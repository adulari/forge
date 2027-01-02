#!/usr/bin/env bash
# Keeps ONE tracking issue per workflow in step with that workflow's health: opens (or comments on)
# it when a run is red, closes it with a link to the first green run. Called from the final
# `report` job of the scheduled/push/release workflows, never from pull_request CI.
#
# Inputs (env):
#   NEEDS_JSON     toJSON(needs) of the calling job. Verdict comes from each job's `result`:
#                  any `failure` = red; `skipped` is neutral; `cancelled` is not a failure, and
#                  blocks closing (a cancelled leg proved nothing). Except that GitHub also says
#                  `cancelled` for a job that ran into its `timeout-minutes`: that one is red, and
#                  only the annotation on the job's check run tells the two apart.
#   WORKFLOW_NAME  github.workflow       RUN_ID  github.run_id       SHA  github.sha
#   REPO           github.repository     SERVER_URL  github.server_url
#   GH_TOKEN       needs issues: write, actions: read and checks: read
#
# The issue is found by a hidden marker in its body, not by title alone, so a human editing the
# title does not orphan it. Same one-issue-commented-repeatedly policy as flake-hunt.yml. A failing
# job or step that the previous report did not list is named at the top of the comment and is never
# held back by the quiet period, so a new breakage cannot hide in an issue opened for an old one.
set -euo pipefail

: "${NEEDS_JSON:?}" "${WORKFLOW_NAME:?}" "${RUN_ID:?}" "${SHA:?}" "${REPO:?}"
SERVER_URL=${SERVER_URL:-https://github.com}
RUN_URL="$SERVER_URL/$REPO/actions/runs/$RUN_ID"
export MARKER="<!-- ci-watch:$WORKFLOW_NAME -->"
TITLE="CI red: $WORKFLOW_NAME"

failed=$(jq '[.[] | select(.result == "failure")] | length' <<<"$NEEDS_JSON")
cancelled=$(jq '[.[] | select(.result == "cancelled")] | length' <<<"$NEEDS_JSON")
succeeded=$(jq '[.[] | select(.result == "success")] | length' <<<"$NEEDS_JSON")

# A job id is also the id of its check run. Steps cannot be listed here: GitHub drops them for a job
# it killed.
timed_out=""
if [ "$cancelled" -gt 0 ]; then
  if jobs=$(gh run view "$RUN_ID" --repo "$REPO" --json jobs \
    --jq '.jobs[] | select(.conclusion == "cancelled") | "\(.databaseId) \(.name)"'); then
    while read -r id name; do
      [ -n "$id" ] || continue
      if ! hit=$(gh api "repos/$REPO/check-runs/$id/annotations" \
        --jq 'any(.[]; .message | test("exceeded the maximum execution time"))'); then
        echo "::warning::could not read why '$name' was cancelled; counting it as a real cancellation"
      elif [ "$hit" = true ]; then
        timed_out+="- $name (timed out)"$'\n'
      fi
    done <<<"$jobs"
  else
    echo "::warning::could not list the cancelled jobs; counting them as real cancellations"
  fi
fi

if [ "$failed" -gt 0 ] || [ -n "$timed_out" ]; then
  verdict=red
elif [ "$cancelled" -eq 0 ] && [ "$succeeded" -gt 0 ]; then
  verdict=green
else
  echo "verdict neutral (failed=$failed cancelled=$cancelled succeeded=$succeeded): nothing to do"
  exit 0
fi

found=$(gh issue list --repo "$REPO" --state open --limit 200 --json number,body,updatedAt \
  --jq '[.[] | select(.body | contains(env.MARKER))] | .[0] // empty | "\(.number) \(.updatedAt)"' )
number=${found%% *}
updated=${found#* }

if [ "$verdict" = green ]; then
  if [ -z "$number" ]; then
    echo "green, no open issue: nothing to do"
    exit 0
  fi
  gh issue comment "$number" --repo "$REPO" \
    --body "Green again: $RUN_URL (commit \`$SHA\`). Closing; a new red run reopens tracking in a fresh issue."
  gh issue close "$number" --repo "$REPO" --reason completed
  exit 0
fi

# Best effort: the issue is still worth filing if the jobs API is unavailable. One line per failing
# step, so that lines can be compared between runs.
detail=$(gh run view "$RUN_ID" --repo "$REPO" --json jobs \
  --jq '.jobs[] | select(.conclusion == "failure") | .name as $job
        | [.steps[]? | select(.conclusion == "failure") | " (step: \(.name))"]
        | if length == 0 then [""] else . end
        | .[] | "- \($job)\(.)"' \
  2>/dev/null || true)
detail=$(printf '%s\n%s' "$detail" "$timed_out" | sed '/^$/d')
unavailable="- (failing jobs unavailable; see the run)"
[ -n "$detail" ] || detail=$unavailable

# Reports are recognised by starting with the marker, so a person quoting one is not taken for one.
new=""
if [ -n "$number" ] && [ "$detail" != "$unavailable" ]; then
  previous=$(gh issue view "$number" --repo "$REPO" --json body,comments \
    --jq '([.comments[].body | select(startswith(env.MARKER))] | last) // .body' 2>/dev/null |
    tr -d '\r' | awk '/^Failing jobs:$/ { on = 1; next } on && !/^- / { exit } on' || true)
  if [ -n "$previous" ] && [ "$previous" != "$unavailable" ]; then
    new=$(grep -vxFf <(printf '%s\n' "$previous") <<<"$detail" || true)
  fi
fi

body=$(mktemp)
{
  echo "$MARKER"
  echo
  if [ -n "$new" ]; then
    echo "**New failure**, not in the previous report:"
    echo "$new"
    echo
  fi
  echo "Workflow \`$WORKFLOW_NAME\` failed."
  echo
  echo "Run: $RUN_URL"
  echo "Commit: \`$SHA\`"
  echo
  echo "Failing jobs:"
  echo "$detail"
  echo
  echo "This issue is opened by the \`report\` job of the workflow and closed automatically by its next green run."
} >"$body"

if [ -n "$number" ]; then
  # Workflows on a 3-6 h schedule would otherwise comment several times a day on one red streak.
  age=$(( $(date +%s) - $(date -d "$updated" +%s 2>/dev/null || echo 0) ))
  if [ -z "$new" ] && [ "$age" -lt $((20 * 3600)) ]; then
    echo "issue #$number already updated ${age}s ago: not commenting again yet"
    exit 0
  fi
  gh issue comment "$number" --repo "$REPO" --body-file "$body"
else
  gh issue create --repo "$REPO" --title "$TITLE" --body-file "$body"
fi
