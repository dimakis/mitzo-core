#!/usr/bin/env bash
# Fail if any workflow restores an Actions cache.
# Usage: check-workflow-policy.sh [workflows-dir]
#
# The Judge builds pull-request code in the default branch's Actions scope,
# where that code can write cache entries. Any workflow that restores a cache,
# directly or through an action's built-in caching, could load them.
#
# Two rules:
# - no cache action and no `cache:`/`cache-*:` input anywhere;
# - an `actions/setup-*` action caches by itself in some versions, so only
#   `actions/setup-node` is allowed, and every use of it must say
#   `package-manager-cache: false` (it turns npm caching on by itself when
#   package.json has a `packageManager` field). Any other setup action needs
#   its caching reviewed and a rule here first.
set -euo pipefail

dir=${1:-.github/workflows}
pattern='(actions/cache|Swatinem/rust-cache|gitleaks/gitleaks-action|^[[:space:]]*cache(-[a-z-]+)?:)'
fail=0

if grep -rnE "$pattern" "$dir"; then
  echo "::error::Workflows must not restore Actions caches (see the Judge workflow)." >&2
  fail=1
fi

# Each `uses: actions/setup-*` step, with the lines of its step (until the
# next step at the same indentation or a shallower line).
while IFS= read -r file; do
  awk -v file="$file" -v sq="'" '
    BEGIN {
      # An optional quote, single or double: YAML allows either around a
      # key or a value. Built from a variable so every awk accepts it.
      Q = "[\"" sq "]?"
      USES = Q "uses" Q ":[[:space:]]*" Q "actions/setup-"
      USES_PREFIX = "^.*uses" Q ":[[:space:]]*" Q
      OPT_OUT = "^[[:space:]]*" Q "package-manager-cache" Q ":[[:space:]]*" Q "false" Q "[[:space:]]*(#.*)?$"
    }
    function close_step() {
      if (in_step) {
        if (action !~ /^actions\/setup-node@/) {
          printf "%s:%d: %s: only actions/setup-node is allowed (its caching is reviewed)\n", file, line, action
          bad = 1
        } else if (!opted_out) {
          printf "%s:%d: %s must set package-manager-cache: false\n", file, line, action
          bad = 1
        }
      }
      in_step = 0
    }
    {
      match($0, /^[[:space:]]*/)
      indent = RLENGTH
      is_item = ($0 ~ /^[[:space:]]*- /)
      if (in_step && $0 !~ /^[[:space:]]*$/ && (indent < step_indent || (is_item && indent == step_indent))) {
        close_step()
      }
      if (is_item) { item_indent = indent }
      # The key and the value may each be quoted, as YAML allows.
      if ($0 ~ USES) {
        close_step()
        in_step = 1
        step_indent = item_indent
        line = NR
        action = $0
        sub(USES_PREFIX, "", action)
        opted_out = 0
      } else if (in_step && $0 ~ OPT_OUT) {
        opted_out = 1
      }
    }
    END { close_step(); exit bad }
  ' "$file" || fail=1
done < <(find "$dir" -type f \( -name '*.yml' -o -name '*.yaml' \) | sort)

if [[ $fail -ne 0 ]]; then
  echo "::error::Workflows must not restore Actions caches (see the Judge workflow)." >&2
  exit 1
fi
echo "workflow policy: ok"
