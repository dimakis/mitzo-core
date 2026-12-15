#!/usr/bin/env bash
# Decide whether the macOS job must build and test the kernel's crates.
#
# Usage: ci-scope.sh EVENT [CHANGED_FILES]
#
# Prints `kernel=true` or `kernel=false`. It is `false` only for a pull
# request whose every changed path, on both sides of any move, is under
# apps/ (the application, which no kernel crate may depend on, built and
# tested on Linux). Anything else fails closed to `true`: another event, an
# empty or uncomputable diff, or any path outside apps/ (Cargo.toml and
# Cargo.lock included).
#
# Without CHANGED_FILES it lists the pull request's merge commit against its
# first parent, with renames off so a move lists both its old and new path.
# CHANGED_FILES (one path per line) is for the tests.
set -uo pipefail

event=${1:-}
if [[ "$event" != "pull_request" ]]; then
  echo "kernel=true"
  exit 0
fi

if [[ $# -ge 2 ]]; then
  changed=$(cat "$2") || { echo "kernel=true"; exit 0; }
else
  changed=$(git diff --no-renames --name-only HEAD^1 HEAD) || {
    echo "ci-scope: the diff could not be computed; running everything" >&2
    echo "kernel=true"
    exit 0
  }
fi

if [[ -z "$changed" ]] || grep -qv '^apps/' <<< "$changed"; then
  echo "kernel=true"
else
  echo "ci-scope: only apps/ changed:" >&2
  echo "$changed" >&2
  echo "kernel=false"
fi
