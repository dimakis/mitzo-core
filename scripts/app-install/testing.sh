#!/usr/bin/env bash
# What the tests of app-install.sh share: a throwaway HOME, stubs for what
# reaches outside it, and the checks. Sourced by test-*.sh, which say what
# they test. Each case runs in a new bash process with HOME set to a fresh
# directory under WORK, so nothing outside WORK is touched. WORK is an empty
# directory the caller owns and removes afterwards
# (apps/gateway/tests/app_install_script.rs makes and removes it).
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SCRIPT="$HERE/app-install.sh"
WORK="${1:-}"
[ -n "$WORK" ] && [ -d "$WORK" ] || { echo "usage: $0 EMPTY_WORK_DIR" >&2; exit 64; }
WORK="$(cd "$WORK" && pwd -P)"
FAILURES=0

fail() { printf 'FAIL %s\n' "$*"; FAILURES=$((FAILURES + 1)); }
pass() { printf 'ok   %s\n' "$*"; }

# A fresh HOME with a Trash, a LaunchAgents directory, and a root as
# `install` leaves it: the marker, stub binaries and a client.
new_home() {
  local h b
  h="$(mktemp -d "$WORK/home.XXXXXX")" || exit 1
  mkdir -p "$h/.Trash" "$h/Library/LaunchAgents"
  printf '%s\n' "$h"
}

installed_home() {
  local h b
  h="$(new_home)"
  mkdir -m 700 "$h/.mitzo-app"
  printf 'mitzo-app-root v1\n' >"$h/.mitzo-app/.mitzo-app-root"
  b="$h/.mitzo-app/bin"
  mkdir -p "$b" "$h/.mitzo-app/client/abc-1"
  printf '<!doctype html>\n' >"$h/.mitzo-app/client/abc-1/index.html"
  ln -s abc-1 "$h/.mitzo-app/client/current"
  cat >"$b/mitzo-kerneld" <<'EOF'
#!/usr/bin/env bash
case "$1 ${2:-}" in
  "credential add")
    # With fail-second-credential present, the second add fails.
    n=$(( $(cat "$HOME/credential-adds" 2>/dev/null || echo 0) + 1 ))
    echo "$n" >"$HOME/credential-adds"
    if [ -e "$HOME/fail-second-credential" ] && [ "$n" = 2 ]; then echo "store locked" >&2; exit 1; fi
    echo "$3" >>"$HOME/credential-callers"
    printf 'credential %s for %s\nstub-secret-%s\n' "$n" "$3" "$RANDOM"; echo "Shown once." >&2 ;;
  "credential list") printf '1\towner\n2\towner\n' ;;
  "account list") [ ! -e "$HOME/accounts-fail" ] || exit 1; cat "$HOME/accounts" 2>/dev/null || true ;;
  "account enrol" | "account replace")
    printf '%s\n' "$*" >"$HOME/account-call"; cat >"$HOME/enrolled-value"; echo "$2 $3 done" ;;
  *) exit 64 ;;
esac
EOF
  cat >"$b/mitzo-gateway" <<'EOF'
#!/usr/bin/env bash
case "$1" in
  passphrase) echo 'pbkdf2-sha256$1$stub$stub' ;;
  *) exit 64 ;;
esac
EOF
  # As the real one: it refuses a credential others can read and a directory
  # of publications that is not there, and its table follows the file. The
  # file tool-text stands for what another build says of its tools, and
  # before-the-inbox for a build that does not know the inbox's entry.
  cat >"$b/mitzo-services" <<'EOF'
#!/usr/bin/env python3
import json, os, sys
what, flag, path = sys.argv[1:]
assert flag == "--config"
if what == "serve":
    # FAIL is in the environment of every case here (see run).
    assert "FAIL" not in os.environ, "not a clean start"
    sys.exit(f"mitzo-services: {path}: No such file or directory")
with open(path) as f:
    c = json.load(f)
p = c["provider"]
if "inbox" in p and os.path.exists(os.path.join(os.environ["HOME"], "before-the-inbox")):
    sys.exit("mitzo-services: unknown field `inbox`")
for f in [p, p.get("web"), p.get("work_items"), p.get("inbox"), c["gateway"]]:
    if f and os.stat(f["credential_file"]).st_mode & 0o077:
        sys.exit("mitzo-services: a credential is readable by others")
if what == "check" and "knowledge" in c and not os.path.isdir(os.path.join(c["knowledge"]["publications"], "current")):
    sys.exit("mitzo-services: knowledge: there is no publication")
text = os.path.join(os.environ["HOME"], "tool-text")
text = open(text).read().strip() if os.path.exists(text) else "one"
names = [("handover_read", "mitzo")]
names += [("knowledge_read", "mitzo")] if "knowledge" in c else []
names += [("web_read", "web")] if "web" in p else []
names += [("work_read", "mitzo")] if "work_items" in p else []
if what == "check":
    print("tools: " + " ".join(n for n, _ in names))
else:
    print(json.dumps([{"name": n, "provider": by, "description": text} for n, by in names]))
EOF
  printf '#!/bin/sh\nexit 0\n' >"$b/mitzo-containment-gate"
  chmod +x "$b"/*
  # A stand-in for the pinned Claude Code, not a script.
  printf '\177ELF-stub\n' >"$h/claude-native"
  printf '%s\n' "$h"
}

# The stubs, sourced after the script in each run.
STUBS="$WORK/stubs.sh"
cat >"$STUBS" <<'EOF'
    PGBIN="$HOME/pgbin"
    pg_bin() { mkdir -p "$PGBIN"; printf '%s\n' "$PGBIN"; }
    pinned_claude() {
      mkdir -p "$HARNESS"; cp "$HOME/claude-native" "$HARNESS/claude-2.1.322"
      printf '%s\n' "$HARNESS/claude-2.1.322"
    }
    check_socket_path() { :; }
    at_terminal() { [ -n "${TYPED:-}" ] || [ -t 0 ]; }
    developer_bin() { :; }
    tailnet_name() { echo "${TAILNET_NAME:-mac.example-tailnet.ts.net}"; }
    tailnet_ip() { echo "${TAILNET_IP:-100.101.102.103}"; }
    # Builds that make the files a real build would.
    build_binaries() {
      mkdir -p "$HOME/target/release"
      for b in mitzo-kerneld mitzo-gateway mitzo-services mitzo-containment-gate; do
        printf '#!/bin/sh\necho %s %s\n' "$b" "${BUILD_MARK:-1}" >"$HOME/target/release/$b"
      done
      printf '%s\n' "$HOME/target"
    }
    build_client() {
      mkdir -p "$HOME/dist"
      printf '<!doctype html><p>%s</p>\n' "${BUILD_MARK:-1}" >"$HOME/dist/index.html"
      printf '%s\n' "$HOME/dist"
    }
    # A clock that moves one second on each call.
    date() {
      local n
      n=$(( $(cat "$HOME/clock" 2>/dev/null || echo 0) + 1 ))
      echo "$n" >"$HOME/clock"
      printf '20261218-%06d\n' "$n"
    }
    pg_ready() { [ "${FAIL:-}" != postgres ]; }
    kernel_listening() { [ "${FAIL:-}" != kernel ]; }
    gateway_answers() { [ "${FAIL:-}" != gateway ]; }
    provision_database() { echo "provision" >>"$HOME/calls"; }
    # The server knows the services' role once it has been provisioned.
    psql_app() {
      echo "psql $*" >>"$HOME/calls"
      case "$*" in
        *provision.sql*) touch "$HOME/services-role" ;;
        *pg_roles*) [ ! -e "$HOME/services-role" ] || echo 1 ;;
      esac
    }
    # The services process's health report, or nothing listening.
    curl() {
      [ "${FAIL:-}" != services ] || { echo "curl: (7) could not connect" >&2; return 7; }
      cat "$HOME/health" 2>/dev/null || echo "$HEALTHY"
    }
    HEALTHY='{"ok": true, "store": true, "gateway": {"connected": true, "exchanged": true, "last_error": null},
      "services": [{"name": "mitzo", "running": true, "cursor": null, "last_error": null}]}'
    sleep() { :; }
    seq() { printf '1\n2\n'; }
    plutil() { [ "${FAIL:-}" != plutil ]; }
    launchctl() {
      echo "launchctl $*" >>"$HOME/calls"
      case "$1" in
        print)
          case " ${GONE:-} " in *" ${2##*.} "*) return 1 ;; esac
          case " ${LOADED:-} " in *" ${2##*.} "*) return 0 ;; *) return 1 ;; esac ;;
        bootout) [ "${FAIL:-}" = bootout ] || GONE="${GONE:-} ${2##*.}"; [ "${FAIL:-}" != slow ] || return 36 ;;
        *) return 0 ;;
      esac
    }
EOF

# Runs main with the stubs as HOME=$1, in a new bash process so that the
# script's own `set -e` applies as when it runs as a command.
run() {
  local home="$1"
  shift
  local env=(env -u MITZO_APP_ROOT -u MITZO_DATABASE -u MITZO_PREFIX -u MITZO_GATEWAY_PORT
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
}

mode_of() { stat -c %a "$1" 2>/dev/null || stat -f %Lp "$1"; }

json_field() { python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); exec("print(" + sys.argv[2] + ")")' "$1" "$2"; }

# The caller's last line: says how it went, and exits so.
finish() {
  if [ "$FAILURES" = 0 ]; then
    echo "all passed"
  else
    echo "$FAILURES failed"
    exit 1
  fi
}
