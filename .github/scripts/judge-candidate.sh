#!/usr/bin/env bash
# Decide which commit the Judge may build, or refuse.
# Usage: judge-candidate.sh <event> <this-repo> <run-head-repo> <run-head-sha> <sha>
#
#   event          github.event_name
#   this-repo      github.repository
#   run-head-repo  github.event.workflow_run.head_repository.full_name (may be empty)
#   run-head-sha   github.event.workflow_run.head_sha (may be empty)
#   sha            github.sha
#
# Prints the candidate commit SHA. For workflow_run there is no fallback: an
# empty or different head repository is treated as a fork and refused, and an
# empty or malformed head SHA is refused, so fork code is never built in this
# repository's scope. Push and manual runs judge github.sha.
set -euo pipefail

if (($# != 5)); then
  echo "usage: judge-candidate.sh <event> <this-repo> <run-head-repo> <run-head-sha> <sha>" >&2
  exit 2
fi
event=$1 this_repo=$2 head_repo=$3 head_sha=$4 sha=$5

case "$event" in
  workflow_run)
    if [[ -z "$head_repo" || "$head_repo" != "$this_repo" ]]; then
      echo "Not judged: the head repository is '${head_repo:-<missing>}', not $this_repo. Fork code is never built in this repository's trust scope; a maintainer can push the reviewed change to a branch here." >&2
      exit 1
    fi
    candidate=$head_sha
    ;;
  push | workflow_dispatch)
    candidate=$sha
    ;;
  *)
    echo "Not judged: unexpected event '$event'." >&2
    exit 1
    ;;
esac

if [[ ! "$candidate" =~ ^[0-9a-f]{40}$ ]]; then
  echo "Not judged: candidate commit '${candidate:-<missing>}' is not a full SHA." >&2
  exit 1
fi
echo "$candidate"
