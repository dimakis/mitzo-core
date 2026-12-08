#!/usr/bin/env bash
# Fail if any workflow restores an Actions cache.
# Usage: check-workflow-policy.sh [workflows-dir]
#
# The Judge builds pull-request code in the default branch's Actions scope,
# where that code can write cache entries. Any workflow that restores a cache,
# directly or through an action's built-in caching, could load them.
set -euo pipefail

dir=${1:-.github/workflows}
pattern='(actions/cache|Swatinem/rust-cache|gitleaks/gitleaks-action|^[[:space:]]*cache(-[a-z-]+)?:)'

if grep -rnE "$pattern" "$dir"; then
  echo "::error::Workflows must not restore Actions caches (see the Judge workflow)." >&2
  exit 1
fi
echo "workflow policy: ok"
