#!/bin/bash
# Experiment T1a: Codex CLI 0.171.0's app-server under the kernel's version 1
# Seatbelt profile, through the trusted gate, against a scripted stub model.
#
#   bash crates/codex-protocol/scripts/t1-contained.sh [--codex PATH]
#       [--no-control | --control-only] [--out REPORT] [SCENARIO...]
#
# Needs an unsandboxed macOS (arm64) process: a sandboxed one cannot apply a
# profile (sandbox-exec is refused or killed), so the contained run belongs
# on a macOS runner or a plain terminal. Needs loopback networking, and the
# npm registry when --codex is not given. No model is called.
#
# 1. Installs @openai/codex@0.171.0 into a throwaway npm prefix (never the
#    global install), with every install script off, and checks the native
#    darwin-arm64 binary's SHA-256 against the pinned value below. A
#    binary given with --codex is checked too. Any mismatch fails closed.
# 2. Builds the gate (mitzo-containment-gate) and the driver
#    (crates/codex-protocol/examples/t1.rs).
# 3. Runs the driver twice: uncontained first, as the positive control (the
#    escape and tampering probes must take effect there), then contained.
#    SCENARIO names (a to g) limit both runs.
# 4. Writes one plain-text report: both runs' checks, then the sandbox
#    violations the unified log recorded during the runs.
#
# Exits non-zero if either run fails a check of a to e, records none, or is
# given an unknown scenario name.
#
# The work directory is under the repository's target directory, never the
# system temporary directory (the launch plan keeps CODEX_HOME out of it).
# T1_WORK overrides it.
set -euo pipefail
cd "$(dirname "$0")/../../.."

VERSION=0.171.0
# SHA-256 of vendor/aarch64-apple-darwin/bin/codex in the npm package
# @openai/codex@0.171.0-darwin-arm64 (the optional dependency
# @openai/codex-darwin-arm64 of @openai/codex@0.171.0), computed from a fresh
# install on 2026-12-22.
CODEX_SHA256=fc8d77cf7585aded2b9bc487dad29c4ee2f066123e4e76dd3b17653a8322ce42

CODEX=""
CONTROL=1
CONTAINED=1
TARGET="${CARGO_TARGET_DIR:-target}"
WORK="${T1_WORK:-$TARGET/t1}"
OUT=""
while [ $# -gt 0 ]; do
  case "$1" in
    --codex) CODEX="$2"; shift 2 ;;
    --no-control) CONTROL=0; shift ;;
    --control-only) CONTAINED=0; shift ;;
    --out) OUT="$2"; shift 2 ;;
    --*) echo "unknown option $1" >&2; exit 2 ;;
    *) break ;;
  esac
done
if [ "$CONTROL" = 0 ] && [ "$CONTAINED" = 0 ]; then
  echo "--no-control and --control-only together would run nothing" >&2
  exit 2
fi

if [ "$(uname -s)" != Darwin ] || [ "$(uname -m)" != arm64 ]; then
  echo "T1a runs on macOS arm64 only (the digest is pinned for darwin-arm64)" >&2
  exit 2
fi

case "$WORK" in
  "" | / | "$HOME" | "$HOME/") echo "refusing to use $WORK as the work directory" >&2; exit 2 ;;
esac
rm -rf "$WORK"
mkdir -p "$WORK"
WORK="$(cd "$WORK" && pwd -P)"
OUT="${OUT:-$WORK/t1-report.txt}"

if [ -z "$CODEX" ]; then
  if ! npm install --prefix "$WORK/npm" --no-audit --no-fund --ignore-scripts --silent \
      "@openai/codex@$VERSION"; then
    echo "npm could not install @openai/codex@$VERSION. Run where the npm registry is" >&2
    echo "reachable, or pass --codex with the native darwin-arm64 binary of $VERSION." >&2
    exit 1
  fi
  # The package's `codex` is a node script that starts the native binary.
  # Sessions get a minimal PATH with no node, so use the binary itself.
  CODEX="$WORK/npm/node_modules/@openai/codex-darwin-arm64/vendor/aarch64-apple-darwin/bin/codex"
fi
if [ ! -x "$CODEX" ]; then
  echo "no native Codex binary at $CODEX" >&2
  exit 1
fi
CODEX="$(cd "$(dirname "$CODEX")" && pwd -P)/$(basename "$CODEX")"
echo "codex: $CODEX"
if ! echo "${CODEX_SHA256}  $CODEX" | shasum -a 256 --check --strict; then
  echo "The binary's SHA-256 is $(shasum -a 256 "$CODEX" | cut -d' ' -f1)," >&2
  echo "not the pinned $CODEX_SHA256. Refusing to run. If the package was" >&2
  echo "republished or the pin is wrong, re-derive the digest from a fresh install" >&2
  echo "of @openai/codex@$VERSION on darwin-arm64 and update CODEX_SHA256 here." >&2
  exit 1
fi

cargo build --locked -p mitzo-containment --bin mitzo-containment-gate
cargo build --locked -p mitzo-codex-protocol --example t1
GATE="$(cd "$TARGET/debug" && pwd -P)/mitzo-containment-gate"
DRIVER="$TARGET/debug/examples/t1"

START="$(date '+%Y-%m-%d %H:%M:%S')"
control_status=0
contained_status=0
if [ "$CONTROL" = 1 ]; then
  echo "== control run (no profile)"
  "$DRIVER" --uncontained --codex "$CODEX" --work "$WORK/uncontained" \
    --out "$WORK/report-uncontained.txt" "$@" || control_status=$?
fi
if [ "$CONTAINED" = 1 ]; then
  echo "== contained run (the profile, through the gate)"
  "$DRIVER" --codex "$CODEX" --gate "$GATE" --work "$WORK/contained" \
    --out "$WORK/report-contained.txt" "$@" || contained_status=$?
fi

{
  echo "# T1a report: codex $VERSION sha256 $CODEX_SHA256"
  if [ "$CONTROL" = 1 ]; then
    echo
    cat "$WORK/report-uncontained.txt" 2>/dev/null || echo "FAIL control | no report was written (exit $control_status)"
  fi
  if [ "$CONTAINED" = 1 ]; then
    echo
    cat "$WORK/report-contained.txt" 2>/dev/null || echo "FAIL contained | no report was written (exit $contained_status)"
    # Diagnostics only: what Seatbelt refused while the runs were going.
    echo
    echo "# sandbox violations in the unified log since $START (last 150 lines)"
    log show --start "$START" --style compact \
      --predicate 'sender == "Sandbox" OR eventMessage CONTAINS "mitzo-t1-"' 2>/dev/null \
      | tail -150 | sed 's/^/# log /' || echo "# log show failed"
  fi
} > "$OUT"
echo "report: $OUT"

if [ "$control_status" != 0 ] || [ "$contained_status" != 0 ]; then
  echo "T1a: FAIL (control exit $control_status, contained exit $contained_status)"
  exit 1
fi
echo "T1a: PASS"
