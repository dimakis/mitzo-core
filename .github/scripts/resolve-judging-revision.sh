#!/usr/bin/env bash
# Resolve the protected judging marker to a commit.
# Usage: resolve-judging-revision.sh <default-branch-checkout>
#
# Reads judge/JUDGING_REVISION from the given default-branch checkout (never
# from a pull request) and prints the commit SHA whose judge/ tree is used.
# Fails closed on a missing, malformed or unreachable marker.
set -euo pipefail

trusted=${1:?usage: resolve-judging-revision.sh <default-branch-checkout>}
marker="$trusted/judge/JUDGING_REVISION"

if [[ ! -f "$marker" ]]; then
  echo "judging marker missing: judge/JUDGING_REVISION" >&2
  exit 1
fi

# Exactly one non-empty line, no surrounding whitespace beyond the newline.
value=$(<"$marker")
if [[ $(wc -l <"$marker") -gt 1 || "$value" != "$(printf '%s' "$value" | tr -d '[:space:]')" ]]; then
  echo "judging marker must be a single token" >&2
  exit 1
fi

tip=$(git -C "$trusted" rev-parse --verify HEAD^{commit})
if [[ "$value" == "HEAD" ]]; then
  echo "$tip"
  exit 0
fi

if [[ ! "$value" =~ ^[0-9a-f]{40}$ ]]; then
  echo "judging marker must be HEAD or a full 40-character commit SHA" >&2
  exit 1
fi

if ! git -C "$trusted" merge-base --is-ancestor "$value" "$tip" 2>/dev/null; then
  echo "judging revision $value is not on the default branch" >&2
  exit 1
fi

echo "$value"
