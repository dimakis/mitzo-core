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
# throwaway cluster is made in a temporary directory, on a Unix socket only.
# Or set MITZO_SMOKE_PG to a throwaway server ('host=localhost port=5432'),
# as CI does. MITZO_SMOKE_BIN_DIR runs already-built binaries instead of
# building them; MITZO_SMOKE_KEEP=1 keeps the temporary directories.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"

if [[ -n "${MITZO_SMOKE_BIN_DIR:-}" ]]; then
  bin_dir=$MITZO_SMOKE_BIN_DIR
else
  cargo build --locked -p mitzo-kerneld -p mitzo-gateway
  bin_dir=$(cargo metadata --format-version 1 --no-deps --locked \
    | python3 -c 'import json, sys; print(json.load(sys.stdin)["target_directory"])')/debug
fi

exec python3 "$root/scripts/smoke/smoke.py" --bin-dir "$bin_dir"
