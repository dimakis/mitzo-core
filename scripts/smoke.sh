#!/usr/bin/env bash
# End-to-end smoke test: PostgreSQL, the real mitzo-kerneld and the real
# mitzo-gateway, run together and driven over HTTP as a device would. The
# owner signs in, session.open answers what scripts/smoke/expect.json says,
# events are read by cursor, the daemon is restarted, and the reads from the
# saved cursor show no gap and no duplicate. CI's `e2e smoke` job runs this
# same script.
#
# Usage: scripts/smoke.sh
#
# Needs cargo, python3 (3.9 or later) and PostgreSQL's server binaries
# (initdb, pg_ctl, psql; for example `brew install postgresql@17`). A
# throwaway cluster is made in a temporary directory, on a Unix socket only,
# and removed afterwards. MITZO_SMOKE_BIN_DIR runs already-built binaries
# instead of building them; MITZO_SMOKE_KEEP=1 keeps the temporary
# directories (they are always kept when the test fails).
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"

if [[ -n "${MITZO_SMOKE_BIN_DIR:-}" ]]; then
  bin_dir=$MITZO_SMOKE_BIN_DIR
else
  packages=(-p mitzo-kerneld -p mitzo-gateway)
  # macOS runs real contained sessions: the containment gate and the fake
  # Claude Code harness (no model is called).
  if [[ "$(uname -s)" == "Darwin" ]]; then
    packages+=(-p mitzo-containment -p mitzo-claude-adapter)
  fi
  cargo build --locked "${packages[@]}"
  bin_dir=$(cargo metadata --format-version 1 --no-deps --locked \
    | python3 -c 'import json, sys; print(json.load(sys.stdin)["target_directory"])')/debug
fi

exec python3 "$root/scripts/smoke/smoke.py" --bin-dir "$bin_dir"
