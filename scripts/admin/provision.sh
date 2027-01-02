#!/usr/bin/env bash
# Provision the repository settings the merge gate depends on.
#
# Read-only by default: it reads the current settings, prints what it would
# change, and exits 2 if anything differs. With --apply it makes the changes
# and then verifies every step again. Run it as a repository admin with the
# GitHub CLI signed in. See README.md, "Admin setup".
#
#   scripts/admin/provision.sh [--apply] [--private-key-file PATH]
#                              [--repo OWNER/REPO] [--source-repo OWNER/REPO]
#
# Steps:
#   1. Repository variables CENTAUR_STATUS_APP_ID and CENTAUR_STATUS_APP_LOGIN,
#      copied from the source repository (they are not secret).
#   2. The centaur-status-writer environment: deployments from the default
#      branch only.
#   3. The environment secret CENTAUR_STATUS_APP_PRIVATE_KEY, read from
#      --private-key-file. Never printed or stored; the GitHub CLI encrypts it
#      locally. Without the file, an existing secret is kept as it is.
#   4. Squash and rebase merges, no merge commits. Rebase lands batches: see
#      docs/merge-gate.md, "Landing several pull requests together".
#   5. The status App can post: it is installed on the repository with
#      statuses: write and the key matches. Installing it is a manual step. This
#      is checked end to end through the gate workflow's App-token step; when
#      --apply changed the variables or the key, it dispatches the gate and
#      accepts only that new run.
#   6. The rulesets in .github/rulesets/, with the gate statuses bound to the
#      App's integration ID. --apply binds them only after step 5 passes and
#      nothing failed: bound to an App that cannot post, they block every merge.
#
# Exit codes: 0 everything matches, 1 error or failed verification,
# 2 (read-only mode) changes are pending.

set -euo pipefail

REPO=dimakis/mitzo-core
SOURCE_REPO=dimakis/mitzo
ENVIRONMENT=centaur-status-writer
SECRET=CENTAUR_STATUS_APP_PRIVATE_KEY
VARIABLES=(CENTAUR_STATUS_APP_ID CENTAUR_STATUS_APP_LOGIN)
APPLY=0
VERIFY=0
SINCE=
KEY_FILE=
APP_ID=
APP_LOGIN=
AUTH_CHANGED=0 # this run changed the App ID, login or key
APP_OK=0       # step 5 passed

# The header comment above, without its marks.
usage() { sed -n '2,33p' "$0" | sed 's/^# \{0,1\}//'; }

while (($#)); do
  case $1 in
    --apply) APPLY=1 ;;
    # Internal, for the check run after --apply: accept App-token evidence
    # only from gate runs created at or after this UTC time.
    --verify) VERIFY=1 ;;
    --since) SINCE=${2-}; shift ;;
    --private-key-file) KEY_FILE=${2:?--private-key-file needs a path}; shift ;;
    --repo) REPO=${2:?--repo needs OWNER/REPO}; shift ;;
    --source-repo) SOURCE_REPO=${2:?--source-repo needs OWNER/REPO}; shift ;;
    -h | --help) usage; exit 0 ;;
    *) echo "unknown argument: $1" >&2; usage >&2; exit 1 ;;
  esac
  shift
done

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
RULESETS_DIR=$(cd "$here/../../.github/rulesets" && pwd)
# shellcheck source=rulesets.sh
. "$here/rulesets.sh"

pending=0
failed=0
ok() { printf '  ok      %s\n' "$*"; }
change() { printf '  %-7s %s\n' "$([[ $APPLY == 1 ]] && echo apply || echo change)" "$*"; pending=1; }
fail() { printf '  FAIL    %s\n' "$*"; failed=1; }
note() { printf '  note    %s\n' "$*"; }
step() { printf '\n%s\n' "$*"; }
# Run the command only with --apply. Always succeeds otherwise, so it is safe as
# the last command of a function under `set -e`.
when_apply() { if [[ $APPLY == 1 ]]; then "$@"; fi; }
now() { date -u +%Y-%m-%dT%H:%M:%SZ; }

# gh api that prints the body on success and nothing (status 1) on any error,
# such as a 404 for a setting that does not exist yet.
get() { gh api -H 'Accept: application/vnd.github+json' "$@" 2>/dev/null; }
send() { gh api -H 'Accept: application/vnd.github+json' --silent "$@"; }

for tool in gh jq; do
  command -v "$tool" >/dev/null || { echo "$tool is required" >&2; exit 1; }
done

printf 'Repository %s (%s)\n' "$REPO" "$([[ $APPLY == 1 ]] && echo 'apply' || echo 'read-only; pass --apply to change')"

repo_json=$(get "repos/$REPO") || { echo "cannot read $REPO; is gh signed in?" >&2; exit 1; }
if [[ $(jq -r '.permissions.admin' <<<"$repo_json") != true ]]; then
  echo "the signed-in account is not an admin of $REPO" >&2
  exit 1
fi
DEFAULT_BRANCH=$(jq -r '.default_branch' <<<"$repo_json")

# The key file is checked before anything changes, without printing it.
if [[ -n $KEY_FILE ]]; then
  [[ -f $KEY_FILE && -r $KEY_FILE ]] || { echo "--private-key-file: not a readable file" >&2; exit 1; }
  if ! head -n 1 "$KEY_FILE" | grep -Eq '^-----BEGIN (RSA )?PRIVATE KEY-----$'; then
    echo "--private-key-file: does not start with a PEM private key header" >&2
    exit 1
  fi
elif [[ $APPLY == 1 ]] &&
  ! get "repos/$REPO/environments/$ENVIRONMENT/secrets" --jq '.secrets[].name' | grep -Fx "$SECRET" >/dev/null; then
  echo "$SECRET is not set yet: pass --private-key-file PATH with --apply" >&2
  exit 1
fi

# ------------------------------------------------------------------ 1. variables
step "1. Repository variables from $SOURCE_REPO"
for name in "${VARIABLES[@]}"; do
  want=$(get "repos/$SOURCE_REPO/actions/variables/$name" --jq .value) || {
    fail "$name: cannot read it from $SOURCE_REPO"
    continue
  }
  case $name in
    CENTAUR_STATUS_APP_ID) APP_ID=$want ;;
    CENTAUR_STATUS_APP_LOGIN) APP_LOGIN=$want ;;
  esac
  if have=$(get "repos/$REPO/actions/variables/$name" --jq .value); then
    if [[ $have == "$want" ]]; then
      ok "$name = $want"
    else
      change "$name: $have -> $want"
      AUTH_CHANGED=1
      when_apply send --method PATCH "repos/$REPO/actions/variables/$name" -f name="$name" -f value="$want"
    fi
  else
    change "$name: create = $want"
    AUTH_CHANGED=1
    when_apply send --method POST "repos/$REPO/actions/variables" -f name="$name" -f value="$want"
  fi
done
if [[ ! $APP_ID =~ ^[1-9][0-9]*$ ]]; then
  fail "CENTAUR_STATUS_APP_ID is not a positive integer: '$APP_ID'"
  echo; echo "Cannot continue without the App ID." >&2
  exit 1
fi

# ---------------------------------------------------------------- 2. environment
step "2. Environment $ENVIRONMENT: deployments from $DEFAULT_BRANCH only"
if env_json=$(get "repos/$REPO/environments/$ENVIRONMENT"); then
  policy=$(jq -c '.deployment_branch_policy' <<<"$env_json")
  branches='[]'
  if [[ $(jq -r '.custom_branch_policies // false' <<<"$policy") == true ]]; then
    branches=$(get "repos/$REPO/environments/$ENVIRONMENT/deployment-branch-policies" --paginate \
      --jq '[.branch_policies[] | {id, name, type: (.type // "branch")}]' | jq -s 'add // []') || {
      fail "cannot list the deployment branch policies of $ENVIRONMENT"
      branches='[]'
    }
  fi
  want_branches=$(jq -nc --arg b "$DEFAULT_BRANCH" '[{name: $b, type: "branch"}]')
  if [[ $(jq -r '.protected_branches' <<<"$policy") == false &&
        $(jq -c '[.[] | {name, type}]' <<<"$branches") == "$want_branches" ]]; then
    ok "only $DEFAULT_BRANCH may deploy"
  else
    change "deployment branch policy $policy, branches $(jq -c '[.[] | .name]' <<<"$branches") -> custom, [$DEFAULT_BRANCH] only"
    if [[ $APPLY == 1 ]]; then
      # PUT replaces the environment's protection rules: carry over the
      # reviewers, wait timer and admin bypass as they are.
      jq '{
        wait_timer: ([.protection_rules[]? | select(.type == "wait_timer") | .wait_timer] | first // 0),
        prevent_self_review: ([.protection_rules[]? | select(.type == "required_reviewers") | .prevent_self_review] | first // false),
        reviewers: ([.protection_rules[]? | select(.type == "required_reviewers") | .reviewers[] | {type, id: .reviewer.id}]),
        can_admins_bypass: (.can_admins_bypass // true),
        deployment_branch_policy: {protected_branches: false, custom_branch_policies: true}
      }' <<<"$env_json" | send --method PUT "repos/$REPO/environments/$ENVIRONMENT" --input -
      for id in $(jq -r --arg b "$DEFAULT_BRANCH" '.[] | select(.name != $b or .type != "branch") | .id' <<<"$branches"); do
        send --method DELETE "repos/$REPO/environments/$ENVIRONMENT/deployment-branch-policies/$id"
      done
      if [[ $(jq --arg b "$DEFAULT_BRANCH" '[.[] | select(.name == $b and .type == "branch")] | length' <<<"$branches") == 0 ]]; then
        send --method POST "repos/$REPO/environments/$ENVIRONMENT/deployment-branch-policies" \
          -f name="$DEFAULT_BRANCH" -f type=branch
      fi
    fi
  fi
else
  fail "environment $ENVIRONMENT does not exist; create it in Settings > Environments, then rerun"
fi

# --------------------------------------------------------------------- 3. secret
step "3. Environment secret $SECRET"
if get "repos/$REPO/actions/secrets/$SECRET" >/dev/null; then
  fail "$SECRET is a repository secret; the key must live only in the $ENVIRONMENT environment. Delete the repository secret."
fi
if env_secrets=$(get "repos/$REPO/environments/$ENVIRONMENT/secrets" --jq '[.secrets[].name]'); then
  present=$(jq --arg s "$SECRET" 'index($s) != null' <<<"$env_secrets")
  if [[ -n $KEY_FILE ]]; then
    change "$SECRET: $([[ $present == true ]] && echo replace || echo set) from --private-key-file"
    AUTH_CHANGED=1
    # gh encrypts the value locally with the environment's public key.
    when_apply gh secret set "$SECRET" --repo "$REPO" --env "$ENVIRONMENT" <"$KEY_FILE" >/dev/null
  elif [[ $present == true ]]; then
    ok "$SECRET is set (pass --private-key-file to replace it)"
  else
    change "$SECRET: missing; rerun with --private-key-file PATH"
    when_apply fail "$SECRET cannot be set without --private-key-file"
  fi
elif [[ -n ${env_json:-} ]]; then
  fail "cannot list the secrets of $ENVIRONMENT"
fi

# ------------------------------------------------------------- 4. merge methods
step "4. Squash and rebase merges only"
want_merge='{"allow_squash_merge":true,"allow_merge_commit":false,"allow_rebase_merge":true}'
have_merge=$(jq -c '{allow_squash_merge, allow_merge_commit, allow_rebase_merge}' <<<"$repo_json")
if [[ $have_merge == "$want_merge" ]]; then
  ok "squash and rebase only"
else
  change "merge methods $have_merge -> $want_merge"
  when_apply send --method PATCH "repos/$REPO" --input - <<<"$want_merge"
fi

# ---------------------------------------------------- 5. the App can post, end to end
# A user token cannot list App installations, so this is checked end to end: the
# gate workflow's App-token step succeeds only when the App is installed on the
# repository with the permissions it requests (statuses: write) and the
# environment holds a matching key.
step "5. Status App can post on $REPO (installed, statuses: write, key matches)"
INSTALL_HINT="install https://github.com/apps/${APP_LOGIN%\[bot\]} on $REPO with statuses: write"
token_conclusion() { # token_conclusion RUN: the App-token step's conclusion, or empty
  get "repos/$REPO/actions/runs/$1/jobs" \
    --jq '[.jobs[].steps[]? | select(.name | test("create-github-app-token")) | .conclusion] | first // empty' || true
}
latest_token_step() { # "<conclusion> <run id>" of the newest default-branch gate run since $SINCE
  local run c
  for run in $(get "repos/$REPO/actions/workflows/centaur-gate.yml/runs?branch=$DEFAULT_BRANCH&status=completed&per_page=10" \
    --jq "[.workflow_runs[] | select(.created_at >= \"$SINCE\") | .id] | .[]"); do
    c=$(token_conclusion "$run")
    if [[ -n $c ]]; then
      echo "$c $run"
      return
    fi
  done
}
dispatch_gate() { # dispatch_gate START: run the gate once, wait, print "<conclusion> <run id>"
  local pr run c
  # Any pull request will do: the App-token step runs before the PR is read.
  pr=$(get "repos/$REPO/pulls?state=open&per_page=1" --jq '.[0].number // empty') || pr=
  [[ -n $pr ]] || pr=$(get "repos/$REPO/pulls?state=all&per_page=1" --jq '.[0].number // empty') || pr=
  if [[ -z $pr ]]; then
    echo "no-pull-request -"
    return
  fi
  note "dispatching the gate for #$pr and waiting up to 5 minutes" >&2
  if ! gh workflow run centaur-gate.yml --repo "$REPO" --ref "$DEFAULT_BRANCH" -f pr_number="$pr" >/dev/null; then
    echo "dispatch-failed -"
    return
  fi
  for _ in $(seq 30); do
    sleep 10
    run=$(get "repos/$REPO/actions/workflows/centaur-gate.yml/runs?event=workflow_dispatch&per_page=5" \
      --jq "[.workflow_runs[] | select(.created_at >= \"$1\" and .status == \"completed\") | .id] | first // empty") || run=
    if [[ -n $run ]]; then
      # A run cancelled before its steps has no step conclusion; keep both
      # fields non-empty so `read` does not shift the run ID into the first.
      c=$(token_conclusion "$run")
      echo "${c:-not-reached} $run"
      return
    fi
  done
  echo "timed-out -"
}

if [[ $APPLY == 1 && $failed == 1 ]]; then
  fail "skipped: an earlier step failed"
elif [[ $APPLY == 1 && $AUTH_CHANGED == 1 ]]; then
  # Earlier runs used the old key or App ID; only a run started now counts.
  SINCE=$(now)
  read -r conclusion run <<<"$(dispatch_gate "$SINCE")"
  if [[ $conclusion == success ]]; then
    ok "gate run $run minted the App token"
    APP_OK=1
  else
    fail "the dispatched gate run's App-token step: ${conclusion:-did not run} (run ${run}); $INSTALL_HINT and check the key"
  fi
else
  read -r conclusion run <<<"$(latest_token_step || true)" || true
  since_note=${SINCE:+ since $SINCE}
  if [[ ${conclusion:-} == success ]]; then
    ok "gate run $run minted the App token"
    APP_OK=1
  elif ((VERIFY)); then
    fail "no gate run$since_note minted the App token (latest: ${conclusion:-none} ${run:-}); $INSTALL_HINT"
  elif [[ $APPLY == 1 ]]; then
    SINCE=$(now)
    read -r conclusion run <<<"$(dispatch_gate "$SINCE")"
    if [[ $conclusion == success ]]; then
      ok "gate run $run minted the App token"
      APP_OK=1
    else
      fail "the dispatched gate run's App-token step: ${conclusion:-did not run} (run ${run}); $INSTALL_HINT"
    fi
  else
    change "the latest gate run's App-token step: ${conclusion:-none} (run ${run:-none}); $INSTALL_HINT, then --apply dispatches the gate to check it"
  fi
fi

# ------------------------------------------------------------------- 6. rulesets
step "6. Rulesets from .github/rulesets/, gate statuses bound to App $APP_ID"
existing=$(get "repos/$REPO/rulesets" --paginate --jq '[.[] | {name, id}]' | jq -s 'add // []') || {
  fail "cannot list rulesets"
  existing='[]'
}
# Applies one ruleset change, unless it would bind the gate statuses to an App
# that has not shown it can post (or an earlier step failed).
apply_ruleset() { # apply_ruleset BODY METHOD PATH
  if [[ $APPLY != 1 ]]; then
    return
  fi
  if ruleset_binds_gates "$1" && [[ $APP_OK != 1 || $failed == 1 ]]; then
    fail "not applied: it binds the gate statuses to App $APP_ID, and step 5 has not passed"
    return
  fi
  send --method "$2" "$3" --input - <<<"$1"
}
for file in "$RULESETS_DIR"/*.json; do
  body=$(render_ruleset "$file" "$APP_ID")
  name=$(jq -r '.name' <<<"$body")
  if ruleset_unbound "$body"; then
    fail "$name: an integration_id 0 remains outside the gate statuses"
    continue
  fi
  id=$(jq -r --arg n "$name" 'first(.[] | select(.name == $n) | .id) // empty' <<<"$existing")
  if [[ -z $id ]]; then
    change "ruleset $name: create"
    apply_ruleset "$body" POST "repos/$REPO/rulesets"
    continue
  fi
  live=$(get "repos/$REPO/rulesets/$id") || { fail "ruleset $name: cannot read ruleset $id"; continue; }
  if ruleset_matches "$body" "$live"; then
    ok "ruleset $name (id $id) matches"
  else
    change "ruleset $name (id $id): update"
    diff <(jq -S '{name, target, enforcement, conditions, bypass_actors, rules}' <<<"$live") <(jq -S . <<<"$body") |
      sed 's/^/            /' || true
    apply_ruleset "$body" PUT "repos/$REPO/rulesets/$id"
  fi
done

# ----------------------------------------------------------------------- result
if [[ $APPLY == 1 && $failed == 0 && $pending == 1 ]]; then
  # Verify by running the read-only check again. The key is not passed, so the
  # secret is checked for presence, and App-token evidence must be from a gate
  # run created at or after this run's dispatch.
  printf '\nVerifying\n'
  exec "$0" --verify --since "$SINCE" --repo "$REPO" --source-repo "$SOURCE_REPO"
fi
echo
if ((failed)); then
  echo "Result: failed (see FAIL lines)."
  exit 1
fi
if ((pending)); then
  if ((VERIFY)); then
    echo "Result: verification failed: settings still differ after --apply."
    exit 1
  fi
  echo "Result: changes pending. Rerun with --apply to make them."
  exit 2
fi
echo "Result: all settings match."
