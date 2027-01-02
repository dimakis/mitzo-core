#!/usr/bin/env bash
# Tests for shadow-run.sh's control flow and guards, with no kernel, gateway,
# database or launchd: binaries are stubs, and the functions that reach a
# socket, PostgreSQL, plutil or launchctl are replaced after sourcing. Each
# case runs in a subshell with HOME set to a fresh temporary directory, so
# nothing outside it is touched. Run by apps/maintenance/tests/shadow_run_script.rs.
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SCRIPT="$HERE/shadow-run.sh"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/shadow-run-test.XXXXXX")" || exit 1
[ -d "$WORK" ] || exit 1
trap 'rm -rf "$WORK"' EXIT
FAILURES=0

fail() { printf 'FAIL %s\n' "$*"; FAILURES=$((FAILURES + 1)); }
pass() { printf 'ok   %s\n' "$*"; }

# A fresh HOME with stub binaries and a Trash.
new_home() {
  local h b
  h="$(mktemp -d "$WORK/home.XXXXXX")" || exit 1
  mkdir -p "$h/.mitzo-core/bin" "$h/.Trash"
  b="$h/.mitzo-core/bin"
  cat >"$b/mitzo-kerneld" <<'EOF'
#!/usr/bin/env bash
case "$1 ${2:-}" in
  "credential add") printf 'credential 1 for %s\nstub-secret-%s\n' "$3" "$RANDOM"; echo "Shown once." >&2 ;;
  "credential list") printf '1\towner\n' ;;
  "account enrol" | "account replace")
    cat >"$HOME/value"
    echo "$*" >>"$HOME/account-calls"
    printf '%s\tanthropic-oauth\tUsable\tid-one\n' "$3" >"$HOME/accounts"
    echo "enrolled $3 (stub)" ;;
  "account list") cat "$HOME/accounts" 2>/dev/null || true ;;
  "serve --data-dir") exec sleep 300 ;;
  *) exit 64 ;;
esac
EOF
  cat >"$b/mitzo-gateway" <<'EOF'
#!/usr/bin/env bash
case "$1" in
  passphrase) cat >/dev/null; echo 'pbkdf2-sha256$1$stub$stub' ;;
  serve) exec sleep 300 ;;
  *) exit 64 ;;
esac
EOF
  cat >"$b/mitzo-maintenance" <<'EOF'
#!/usr/bin/env bash
echo '{"code":"model_mismatch","detail":"stub"}' >&2
exit 2
EOF
  printf '#!/bin/sh\nexit 0\n' >"$b/mitzo-containment-gate"
  printf '#!/bin/sh\nexit 0\n' >"$b/mitzo-fake-claude"
  chmod +x "$b"/*
  printf '%s\n' "$h"
}

# The stubs, sourced after the script in each run.
STUBS="$WORK/stubs.sh"
cat >"$STUBS" <<'EOF'
    wait_socket() { :; }
    check_socket_path() { :; }
    at_terminal() { [ -n "${TYPED:-}" ]; }
    owner() {
      case "$1" in
        open) echo 1 ;;
        wait-open) [ "${FAIL:-}" != open ] || { echo '{"stage":"wait_open","code":"session.stopping"}' >&2; return 1; } ;;
        *) echo '{}' ;;
      esac
    }
    service_whoami() {
      case "$1" in
        *feed.sock) [ "${FAIL:-}" != feed ] ;;
        *) [ "${FAIL:-}" != kernel ] ;;
      esac
    }
    postgres_path() { :; }
    pg_isready() { :; }
    createdb() { :; }
    psql() {
      case "$*" in
        *unix_socket_directories*) echo /tmp ;;
        *pg_database*) echo 1 ;;
        *) cat >/dev/null ;;
      esac
    }
    plutil() { [ "${FAIL:-}" != plutil ]; }
    launchctl() { [ -n "${LOADED:-}" ] && echo "program = $LOADED/kerneld"; [ -n "${LOADED:-}" ]; }
    pgrep() { return 1; }
    mv() {
      if [ "${FAIL:-}" = trash ] && [[ "${*: -1}" == */.Trash/* ]]; then return 1; fi
      command mv "$@"
    }
EOF

# Runs shadow-run.sh's main with the stubs, as HOME=$1, in a new bash
# process: its own `set -e` then applies as when the script runs as a
# command, whatever context the caller is in. FAIL names the one stubbed
# step that fails (feed, kernel, plutil, open); LOADED, a root a stubbed
# launchd job is loaded from; SET_ENV, one NAME=value to set.
run() {
  local home="$1"
  shift
  local env=(env -u MITZO_SHADOW_ROOT -u MITZO_DATABASE -u MITZO_PREFIX
    HOME="$home" FAIL="${FAIL:-}" LOADED="${LOADED:-}")
  [ -n "${SET_ENV:-}" ] && env+=("$SET_ENV")
  "${env[@]}" bash -c '. "$1"; . "$2"; shift 2; main "$@"' run "$SCRIPT" "$STUBS" "$@"
}

expect_ok() {
  local name="$1" out
  shift
  if out="$("$@" 2>&1)"; then pass "$name"; else fail "$name: exit $?: $out"; fi
  LAST="$out"
}

expect_refused() {
  local name="$1" want="$2" out
  shift 2
  if out="$("$@" 2>&1)"; then
    fail "$name: succeeded: $out"
  elif [[ "$out" != *"$want"* ]]; then
    fail "$name: refused without '$want': $out"
  else
    pass "$name"
  fi
  LAST="$out"
}

# --- The dry run.

h="$(new_home)"
expect_ok "a dry run passes and moves its root to the Trash" run "$h" dry-run
[[ "$LAST" == *"DRY RUN PASSED"* ]] || fail "no DRY RUN PASSED line: $LAST"
[ ! -e "$h/.mitzo-shadow/dry" ] || fail "the dry root was left behind"
ls -d "$h/.Trash/mitzo-shadow-dry-"* >/dev/null 2>&1 || fail "the dry root is not in the Trash"
[[ "$LAST" == *"dropdb mitzo_shadow_dry"* ]] || fail "the drop command was not printed: $LAST"

for step in feed kernel plutil open; do
  h="$(new_home)"
  out="$(FAIL="$step" run "$h" dry-run 2>&1)"
  rc=$?
  if [ "$rc" = 0 ] || [[ "$out" == *"DRY RUN PASSED"* ]]; then
    fail "a dry run with a failing $step step: exit $rc: $out"
  elif [ ! -e "$h/.mitzo-shadow/dry/.mitzo-shadow-root" ]; then
    fail "a failed dry run ($step) did not keep its root for inspection"
  else
    pass "a dry run with a failing $step step exits $rc and keeps its root"
  fi
done

h="$(new_home)"
out="$(FAIL=trash run "$h" dry-run 2>&1)"
rc=$?
if [ "$rc" = 0 ] || [[ "$out" == *"ok   moved"* ]] || [[ "$out" == *"dropdb"* ]]; then
  fail "a dry run whose move to the Trash fails: exit $rc: $out"
elif [ ! -e "$h/.mitzo-shadow/dry/.mitzo-shadow-root" ]; then
  fail "a failed move to the Trash lost the root"
else
  pass "a dry run whose move to the Trash fails exits $rc, claims no move and keeps its root"
fi

# --- The model account.

# As if TEXT were typed at a terminal.
run_typed() {
  local text="$1"
  shift
  printf '%s\n' "$text" | TYPED=1 run "$@"
}
MARKED="marked-value-for-the-enrol-tests"
h="$(new_home)"
run "$h" kerneld --fake >/dev/null 2>&1 || fail "kerneld --fake with stubs"
expect_refused "enrol refuses input that is not a terminal" "Terminal window" run "$h" enrol personal </dev/null
expect_refused "enrol needs a label" "needs a LABEL" run_typed "$MARKED" "$h" enrol
expect_refused "enrol refuses an empty value" "no value" run_typed "" "$h" enrol personal
[ ! -e "$h/account-calls" ] && pass "none of those reached the kernel" || fail "a refused enrol called $(cat "$h/account-calls")"
# As a narrow window gives a long token: cut into lines.
expect_ok "enrol a value that was pasted in two lines" run_typed "marked-value-for-"$'\n'"the-enrol-tests"$'\n' "$h" enrol personal
[ "$(cat "$h/value")" = "$MARKED" ] && pass "its lines are joined" || fail "the value's lines: $(cat "$h/value")"
[[ "$LAST" != *"$MARKED"* ]] && pass "the value is not shown" || fail "the value was shown: $LAST"
[[ "$LAST" == *"read ${#MARKED} characters"* ]] && pass "its length is" || fail "the value's length: $LAST"
grep -qF "account enrol personal --kind anthropic-oauth --models claude-haiku-5-5 --data-dir" "$h/account-calls" &&
  pass "it is enrolled as a subscription, for the run's model" || fail "enrol called $(cat "$h/account-calls")"

expect_ok "enrol an account that is there" run_typed "$MARKED" "$h" enrol personal
grep -q "account replace personal --credential id-one" "$h/account-calls" &&
  pass "it gets the new value" || fail "enrol again called $(cat "$h/account-calls")"
[[ "$LAST" == *"this replaces its value"* ]] && pass "enrol says that it replaces" || fail "enrol says that it replaces: $LAST"
expect_ok "a replacement may name the account's own kind" run_typed "$MARKED" "$h" enrol personal --kind anthropic-oauth
rm -f "$h/account-calls"
printf 'personal\tanthropic-oauth\tUsable\tid-one\nbroken\tunreadable: no such kind\nearlier\tanthropic-oauth\tUsable\n' >"$h/accounts"
expect_refused "an account keeps its kind" "an account keeps its kind" run_typed "$MARKED" "$h" enrol personal --kind anthropic-api-key
expect_refused "enrol does not write over an account it cannot read" "unreadable: no such kind" run_typed "$MARKED" "$h" enrol broken
expect_refused "enrol needs a kernel that lists the IDs" "install it again" run_typed "$MARKED" "$h" enrol earlier
[ ! -e "$h/account-calls" ] && pass "none of those reached the kernel either" || fail "a refused enrol called $(cat "$h/account-calls")"

# At a real terminal: nothing of the value is shown, and echo is back after
# it. Some sandboxes give no terminal; CI does.
if out="$(python3 - "$SCRIPT" "$MARKED" 2>&1 <<'PY'
import os, pty, sys, termios, time

script, value = sys.argv[1], sys.argv[2].encode()
code = '. "$1"; v="$(read_pasted)"; printf "got %s, " "${#v}"; stty -a'
try:
    pid, fd = pty.fork()
except OSError as e:
    print(f"no terminal: {e}")
    sys.exit(1 if os.environ.get("CI") else 0)
if pid == 0:
    os.execvp("bash", ["bash", "-c", code, "bash", script])
deadline = time.monotonic() + 20
while termios.tcgetattr(fd)[3] & termios.ECHO:
    assert time.monotonic() < deadline, "echo is never turned off"
    time.sleep(0.02)
for part in (value[:20] + b"\r", value[20:] + b"\r", b"\r"):
    os.write(fd, part)
    time.sleep(0.2)
shown = b""
while True:
    try:
        some = os.read(fd, 4096)
    except OSError:
        break
    if not some:
        break
    shown += some
os.waitpid(pid, 0)
assert value[:6] not in shown and value[-6:] not in shown, "the value was shown"
assert f"got {len(value)}, ".encode() in shown, shown
assert b"echo" in shown.split() and b"-echo" not in shown.split(), shown
PY
)"; then
  pass "a value pasted at a terminal is joined and not shown${out:+ (not run: $out)}"
else
  fail "a value pasted at a terminal: $out"
fi
# app-install.sh asks for a value too, with a copy of the same function.
reads_pasted() { sed -n '/^read_pasted() ($/,/^)$/p' "$1"; }
[ -n "$(reads_pasted "$SCRIPT")" ] &&
  [ "$(reads_pasted "$SCRIPT")" = "$(reads_pasted "$HERE/../app-install/app-install.sh")" ] &&
  pass "both scripts read a pasted value alike" || fail "the scripts' read_pasted differ"

# --- The guards.

h="$(new_home)"
mkdir -p "$h/.mitzo-shadow/live/kerneld"
expect_refused "uninstall refuses a root with no marker" "has no .mitzo-shadow-root" run "$h" uninstall
[ -d "$h/.mitzo-shadow/live/kerneld" ] || fail "an unmarked root was moved"

h="$(new_home)"
mkdir -p "$h/.mitzo-shadow"
printf 'mitzo-shadow-root v1\nname=evil\ndatabase=mitzo_shadow_evil\n' >"$h/.mitzo-shadow-root"
ln -s "$h" "$h/.mitzo-shadow/evil"
expect_refused "uninstall refuses a root that resolves to the home directory" \
  "home directory or one of its parents" run "$h" uninstall --name evil
[ -d "$h/.mitzo-core" ] || fail "the home directory was moved"

h="$(new_home)"
mkdir -p "$h/.mitzo-shadow/live"
printf 'mitzo-shadow-root v1\nname=live\ndatabase=mitzo\n' >"$h/.mitzo-shadow/live/.mitzo-shadow-root"
expect_refused "uninstall refuses a marker that names the live database" \
  "not a mitzo_shadow_* one" run "$h" uninstall
[ -e "$h/.mitzo-shadow/live/.mitzo-shadow-root" ] || fail "a root naming the live database was moved"
# The same, with `set -e` suspended (an `if` condition, where bash 5 does
# not stop on a failed command substitution): the explicit exits hold.
if (
  export HOME="$h"
  . "$SCRIPT"
  . "$STUBS"
  main uninstall
) >/dev/null 2>&1; then
  fail "uninstall went on past a refused database with set -e suspended"
elif [ -e "$h/.mitzo-shadow/live/.mitzo-shadow-root" ]; then
  pass "uninstall refuses the live database even with set -e suspended"
else
  fail "a root naming the live database was moved with set -e suspended"
fi

h="$(new_home)"
out="$(SET_ENV=MITZO_DATABASE=mitzo run "$h" uninstall 2>&1)" && fail "MITZO_DATABASE=mitzo was not refused"
[[ "$out" == *"MITZO_DATABASE is set"* ]] && pass "MITZO_DATABASE=mitzo is refused" || fail "MITZO_DATABASE: $out"
out="$(SET_ENV=MITZO_SHADOW_ROOT="$h" run "$h" dry-run 2>&1)" && fail "MITZO_SHADOW_ROOT was not refused"
[[ "$out" == *"MITZO_SHADOW_ROOT is set"* ]] && pass "MITZO_SHADOW_ROOT is refused" || fail "MITZO_SHADOW_ROOT: $out"
[ ! -e "$h/.mitzo-shadow" ] || fail "a refused run created the shadow parent"

h="$(new_home)"
expect_refused "--root is refused" "--root is gone" run "$h" uninstall --root "$h"
expect_refused "a name with a path is refused" "--name must match" run "$h" uninstall --name ../x
expect_refused "an empty-looking name is refused" "--name must match" run "$h" uninstall --name .

h="$(new_home)"
(
  export HOME="$h"
  . "$SCRIPT"
  select_name live
  for r in "$HOME" / "$(dirname "$HOME")" "$PARENT" "$PARENT/" "$HOME/elsewhere"; do
    if (check_root "$r" 0) 2>/dev/null; then echo "accepted $r"; fi
  done
) | grep -q accepted && fail "check_root accepted the home directory, /, a parent, or a path outside the parent" ||
  pass "check_root refuses the home directory, /, its parents and paths outside the parent"

h="$(new_home)"
run "$h" kerneld --fake >/dev/null 2>&1 || fail "kerneld --fake with stubs"
out="$(LOADED="$h/.mitzo-shadow/live" run "$h" uninstall 2>&1)" && fail "a loaded job did not stop uninstall"
[[ "$out" == *"is loaded from"* ]] && pass "uninstall refuses while a job is loaded from the root" ||
  fail "loaded job: $out"
expect_ok "uninstall moves a marked root to the Trash" run "$h" uninstall
[ ! -e "$h/.mitzo-shadow/live" ] && ls -d "$h/.Trash/mitzo-shadow-live-"* >/dev/null 2>&1 &&
  pass "the live root is in the Trash" || fail "the live root was not moved to the Trash"
[[ "$LAST" == *"dropdb mitzo_shadow_live"* ]] || fail "uninstall did not print the drop command: $LAST"

if grep -nE '(^|[^a-z])rm[[:space:]]+-[a-zA-Z]*[rR]' "$SCRIPT"; then
  fail "shadow-run.sh has a recursive rm"
else
  pass "shadow-run.sh has no recursive rm"
fi
if grep -n 'dropdb' "$SCRIPT" | grep -v 'say "'; then
  fail "shadow-run.sh runs dropdb rather than printing it"
else
  pass "shadow-run.sh only prints dropdb"
fi

if [ "$FAILURES" != 0 ]; then
  printf '%s failure(s)\n' "$FAILURES"
  exit 1
fi
printf 'all passed\n'
