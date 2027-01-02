#!/usr/bin/env bash
# Dry run of report-workflow-status.sh against a stub `gh` that logs its calls and answers from JSON
# fixtures through the script's own --jq filters.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
cat >"$tmp/gh" <<'STUB'
#!/usr/bin/env bash
echo "gh $*" | tr "\n" " " | sed "s/  */ /g; s/$/\n/" >>"$GH_LOG"
call="$1 $2" filter=. body=""
while [ $# -gt 0 ]; do
  case "$1" in --jq) filter=$2 ;; --body-file) body=$2 ;; esac
  shift
done
case "$call" in
  "issue list") jq -r "$filter" <<<"$ISSUES" ;;
  "issue view") jq -r "$filter" <<<"$ISSUE" ;;
  "run view") [ -n "$JOBS" ] && jq -r "$filter" <<<"$JOBS" ;;
  "api repos/o/r/check-runs/"*) [ -n "$ANNOTATIONS" ] && jq -r "$filter" <<<"$ANNOTATIONS" ;;
  "issue create"|"issue comment") if [ -n "$body" ]; then cp "$body" "$GH_BODY"; fi ;;
esac
STUB
chmod +x "$tmp/gh"
export GH_LOG="$tmp/log" GH_BODY="$tmp/body"

MARK='<!-- ci-watch:e2e -->'
report() { printf '%s\n\nWorkflow `e2e` failed.\n\nFailing jobs:\n%s\n\nThis issue is opened by a job.\n' "$MARK" "$1"; }
issue() { jq -n --arg body "$1" '{body: $body, comments: [$ARGS.positional[] | {body: .}]}' --args "${@:2}"; }
job() { # name conclusion [failed step...]
  jq -n --arg name "$1" --arg conclusion "$2" '{databaseId: 9, $name, $conclusion,
    steps: [{name: "Set up job", conclusion: "success"}, ($ARGS.positional[] | {name: ., conclusion: "failure"})]}' --args "${@:3}"
}
jobs() { printf '%s\n' "$@" | jq -s '{jobs: .}'; }

run() { # name needs open expect
  : >"$GH_LOG"; rm -f "$GH_BODY"
  case "$3" in
    0) ISSUES='[]' ;;
    1) updated=2020-01-01T00:00:00Z ;;
    fresh) updated=$(date -u +%Y-%m-%dT%H:%M:%SZ) ;;
  esac
  [ "$3" = 0 ] || ISSUES=$(jq -n --arg body "$MARK" --arg u "$updated" '[{number: 42, $body, updatedAt: $u}]')
  PATH="$tmp:$PATH" NEEDS_JSON="$2" WORKFLOW_NAME=e2e RUN_ID=7 SHA=abc REPO=o/r \
    ISSUES="$ISSUES" ISSUE="$ISSUE" JOBS="$JOBS" ANNOTATIONS="$ANNOTATIONS" \
    bash "$here/report-workflow-status.sh" >/dev/null
  got=$(grep -vE '^gh (issue list|issue view|run view|api) ' "$GH_LOG" | awk '{print $2" "$3}' | paste -sd, - || true)
  [ "$got" = "$4" ] || { echo "FAIL $1: got '$got' want '$4'"; exit 1; }
  echo "ok   $1 -> ${got:-nothing}"
}
says() { grep -qxF -- "$1" "$GH_BODY" || { echo "FAIL: report lacks '$1'"; cat "$GH_BODY"; exit 1; }; }
lacks() { ! grep -qF -- "$1" "$GH_BODY" || { echo "FAIL: report has '$1'"; cat "$GH_BODY"; exit 1; }; }
new_is() { # the exact lines listed as new
  got=$(awk '/^\*\*New failure\*\*/ { on = 1; next } on && !/^- / { exit } on' "$GH_BODY")
  [ "$got" = "$1" ] || { echo "FAIL: new failures are '$got', want '$1'"; exit 1; }
  [ "$(sed -n 1p "$GH_BODY")" = "$MARK" ] && sed -n 3p "$GH_BODY" | grep -q '^\*\*New failure' ||
    { echo "FAIL: new failure is not at the top"; cat "$GH_BODY"; exit 1; }
}

F='{"a":{"result":"failure"},"b":{"result":"skipped"}}'
G='{"a":{"result":"success"},"b":{"result":"skipped"}}'
C='{"a":{"result":"cancelled"},"b":{"result":"success"}}'
TIMEOUT='[{"message":"The job has exceeded the maximum execution time of 15m0s"}]'
CANCEL='[{"message":"Canceling since a higher priority waiting request for e2e exists"},{"message":"The operation was canceled."}]'
TURN='- linux (step: Run the real turn)'
JOBS=$(jobs "$(job linux failure 'Run the real turn')" "$(job mac success)")
ISSUE=$(issue "$(report "$TURN")") ANNOTATIONS='[]'

run "red, no issue"     "$F" 0 "issue create"; says "$TURN"; lacks "New failure"
run "red, open issue"   "$F" 1 "issue comment"; says "$TURN"
run "red, issue updated just now" "$F" fresh ""
run "green, open issue" "$G" 1 "issue comment,issue close"
run "green, none"       "$G" 0 ""

run "unchanged failure, old issue" "$F" 1 "issue comment"; lacks "New failure"
JOBS=$(jobs "$(job linux failure 'Run the real turn')" "$(job mac failure 'Build forge' 'Upload logs')")
run "new failure, issue updated just now" "$F" fresh "issue comment"
new_is $'- mac (step: Build forge)\n- mac (step: Upload logs)'; says "$TURN"
JOBS=$(jobs "$(job linux failure 'Install toolchain')")
run "same job, new step" "$F" fresh "issue comment"; new_is "- linux (step: Install toolchain)"
JOBS=$(jobs "$(job linux failure)")
run "same job, runner lost" "$F" fresh "issue comment"; new_is "- linux"

JOBS=$(jobs "$(job mac failure 'Build forge')")
ISSUE=$(issue "$(report "$TURN")" "$(report '- mac (step: Build forge)')" "> $(report "$TURN")" "looking into it")
run "compared with the newest report, not with the issue or a quote" "$F" fresh ""
ISSUE=$(issue "$(report "$TURN" | sed 's/$/\r/')")
JOBS=$(jobs "$(job linux failure 'Run the real turn')")
run "issue body edited in a browser" "$F" fresh ""
ISSUE=""
run "previous report unreadable" "$F" fresh ""
ISSUE=$(issue "$(report "$TURN")") JOBS=""
run "failing jobs unavailable" "$F" fresh ""
run "failing jobs unavailable, old issue" "$F" 1 "issue comment"; lacks "New failure"

JOBS=$(jobs "$(job linux cancelled)" "$(job mac success)") ANNOTATIONS=$CANCEL
run "cancelled+green"   "$C" 1 ""
run "real cancel, no issue" "$C" 0 ""
ANNOTATIONS=""
run "cancelled, annotations unavailable" "$C" 1 ""
ANNOTATIONS=$TIMEOUT
run "timeout, no issue" "$C" 0 "issue create"; says "- linux (timed out)"
run "timeout, issue about something else" "$C" fresh "issue comment"; new_is "- linux (timed out)"
ISSUE=$(issue "$(report "- linux (timed out)")")
run "timeout again, issue updated just now" "$C" fresh ""
