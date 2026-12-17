#!/usr/bin/env bash
# Tests for app-install.sh's control flow and guards, with no kernel,
# gateway, PostgreSQL server, Tailscale or launchd: binaries are stubs, and
# the functions that reach them are replaced after sourcing. The certificate
# step runs the real openssl. Each case runs in a new bash process with HOME
# set to a fresh directory under WORK, so nothing outside WORK is touched.
#
#   test-app-install.sh WORK
#
# WORK is an empty directory the caller owns and removes afterwards
# (apps/gateway/tests/app_install_script.rs makes and removes it). This
# script deletes nothing.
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
  "credential add") printf 'credential 1 for %s\nstub-secret-%s\n' "$3" "$RANDOM"; echo "Shown once." >&2 ;;
  "credential list") printf '1\towner\n2\towner\n' ;;
  "account enrol") cat >"$HOME/enrolled-value"; echo "enrolled $3 ($5)" ;;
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
    tailnet_name() { echo "mac.example-tailnet.ts.net"; }
    tailnet_ip() { echo "100.101.102.103"; }
    pg_ready() { [ "${FAIL:-}" != postgres ]; }
    kernel_listening() { [ "${FAIL:-}" != kernel ]; }
    gateway_answers() { [ "${FAIL:-}" != gateway ]; }
    provision_database() { echo "provision" >>"$HOME/calls"; }
    sleep() { :; }
    seq() { printf '1\n2\n'; }
    plutil() { [ "${FAIL:-}" != plutil ]; }
    launchctl() {
      echo "launchctl $*" >>"$HOME/calls"
      case "$1" in
        print) case " ${LOADED:-} " in *" ${2##*.} "*) return 0 ;; *) return 1 ;; esac ;;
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

json_field() { python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); exec("print(" + sys.argv[2] + ")")' "$1" "$2"; }

# --- the script's text -------------------------------------------------------

if grep -nE '\brm\b' "$SCRIPT" | grep -v '^[0-9]*:#' | grep -q .; then
  fail "the script runs rm: $(grep -nE '\brm\b' "$SCRIPT" | grep -v '^[0-9]*:#')"
else
  pass "the script never runs rm"
fi
if grep -nE '\b(dropdb|DROP (DATABASE|ROLE|SCHEMA|TABLE))\b' "$SCRIPT" | grep -q .; then
  fail "the script drops something"
else
  pass "the script drops no database, role, schema or table"
fi
if grep -nE 'com\.mitzo|\.mitzo-shadow|\.mitzo-core/' "$SCRIPT" | grep -q .; then
  fail "the script names today's app or the shadow run: $(grep -nE 'com\.mitzo|\.mitzo-shadow|\.mitzo-core/' "$SCRIPT")"
else
  pass "the script names neither today's app nor the shadow run's paths"
fi

# --- overrides and the root --------------------------------------------------

h="$(new_home)"
for v in MITZO_APP_ROOT MITZO_DATABASE MITZO_PREFIX MITZO_GATEWAY_PORT; do
  SET_ENV="$v=/tmp" expect_refused "$v in the environment is refused" "$v is set" run "$h" status
done

h="$(new_home)"
ln -s "$h" "$h/.mitzo-app"
expect_refused "a root that is a link (to HOME) is refused" "symbolic link" run "$h" uninstall

h="$(new_home)"
mkdir "$h/.mitzo-app"
expect_refused "uninstall refuses a root without the marker" "has no .mitzo-app-root" run "$h" uninstall
[ -d "$h/.mitzo-app" ] && pass "the unmarked root stays" || fail "the unmarked root moved"

h="$(new_home)"
expect_refused "status refuses a missing root" "does not exist" run "$h" status

# --- postgres ----------------------------------------------------------------

h="$(installed_home)"
mkdir -p "$h/pgbin"
cat >"$h/pgbin/initdb" <<'EOF'
#!/usr/bin/env bash
d="$2"; mkdir -p "$d"; echo 17 >"$d/PG_VERSION"; echo "# defaults" >"$d/postgresql.conf"
echo "local all all trust" >"$d/pg_hba.conf"; : >"$d/pg_ident.conf"; echo "initdb $*" >>"$HOME/calls"
EOF
chmod +x "$h/pgbin/initdb"
expect_ok "postgres makes a cluster" run "$h" postgres
conf="$h/.mitzo-app/postgres/data/postgresql.conf"
if grep -qx "listen_addresses = ''" "$conf" && grep -qx "port = 5433" "$conf" &&
  grep -qx "unix_socket_directories = '$h/.mitzo-app/postgres/run'" "$conf"; then
  pass "the cluster has no TCP listener and its socket is in the root, on port 5433"
else
  fail "postgresql.conf: $(cat "$conf")"
fi
if [ "$(grep -v '^#' "$h/.mitzo-app/postgres/data/pg_hba.conf")" = "local all all peer map=app" ]; then
  pass "pg_hba allows the local socket by peer only"
else
  fail "pg_hba.conf: $(cat "$h/.mitzo-app/postgres/data/pg_hba.conf")"
fi
grep -q -- "--auth-host=reject" "$h/calls" && pass "initdb rejects host connections" || fail "initdb: $(cat "$h/calls")"
expect_refused "postgres refuses an existing cluster" "already made" run "$h" postgres

# --- kerneld -----------------------------------------------------------------

h="$(installed_home)"
expect_ok "kerneld writes its configuration" run "$h" kerneld
kj="$h/.mitzo-app/kerneld/kerneld.json"
if [ "$(json_field "$kj" 'd["launcher"]["harness"]["model"]')" = claude-opus-5-5 ] &&
  [ "$(json_field "$kj" '",".join(d["launcher"]["harness"]["tools"])')" = "read,write,edit,shell" ] &&
  [ "$(json_field "$kj" 'd["launcher"]["harness"]["program"]')" = "$h/.mitzo-app/harness/claude-2.1.322" ] &&
  [ "$(json_field "$kj" 'd["launcher"]["root"]')" = "$h/.mitzo-app/launcher" ]; then
  pass "kerneld.json: the pinned harness copy, its model and the chat tools"
else
  fail "kerneld.json: $(cat "$kj")"
fi
[ "$(stat -c %a "$kj" 2>/dev/null || stat -f %Lp "$kj")" = 600 ] && pass "kerneld.json is the owner's only" || fail "kerneld.json mode"
for f in gateway-owner cli-owner; do
  s="$h/.mitzo-app/secrets/$f"
  if [[ "$(cat "$s")" == stub-secret-* ]] && [ "$(stat -c %a "$s" 2>/dev/null || stat -f %Lp "$s")" = 600 ]; then
    pass "credential $f kept in a private file"
  else
    fail "credential $f"
  fi
done
[[ "$LAST" != *stub-secret* ]] && pass "no credential is printed" || fail "a credential was printed: $LAST"
expect_refused "kerneld refuses an existing configuration" "already configured" run "$h" kerneld
h2="$(installed_home)"
expect_refused "kerneld refuses a model that is not a Claude id" "--model" run "$h2" kerneld --model 'x;y'
expect_refused "kerneld refuses a relative exec root" "--exec-root" run "$h2" kerneld --exec-root bin

# --- tls (real openssl) ------------------------------------------------------

if command -v openssl >/dev/null; then
  expect_ok "tls makes a CA and the gateway's certificate" run "$h" tls
  t="$h/.mitzo-app/tls"
  if openssl verify -CAfile "$t/ca.crt" "$t/gateway.crt" >/dev/null 2>&1; then
    pass "the gateway certificate verifies against the local CA"
  else
    fail "the gateway certificate does not verify"
  fi
  leaf="$(openssl x509 -in "$t/gateway.crt" -noout -text)"
  ca="$(openssl x509 -in "$t/ca.crt" -noout -text)"
  [[ "$leaf" == *"DNS:mac.example-tailnet.ts.net"* && "$leaf" == *"IP Address:100.101.102.103"* ]] &&
    pass "the certificate names the tailnet name and address" || fail "leaf SAN: $leaf"
  [[ "$leaf" == *"TLS Web Server Authentication"* ]] && pass "the certificate is for server authentication" || fail "leaf EKU"
  [[ "$ca" == *"Name Constraints"*"mac.example-tailnet.ts.net"* ]] &&
    pass "the CA is constrained to the tailnet name" || fail "CA constraints: $ca"
  for k in ca.key gateway.key; do
    [ "$(stat -c %a "$t/$k" 2>/dev/null || stat -f %Lp "$t/$k")" = 600 ] && pass "$k is the owner's only" || fail "$k mode"
  done
  expect_refused "tls refuses a second CA" "tls --renew" run "$h" tls
  before="$(openssl x509 -in "$t/gateway.crt" -noout -serial)"
  expect_ok "tls --renew issues a new certificate from the same CA" run "$h" tls --renew
  [ "$before" != "$(openssl x509 -in "$t/gateway.crt" -noout -serial)" ] &&
    openssl verify -CAfile "$t/ca.crt" "$t/gateway.crt" >/dev/null 2>&1 &&
    pass "the renewed certificate is new and verifies" || fail "renewal"
else
  fail "openssl is not installed"
fi

# --- gateway -----------------------------------------------------------------

repo="$WORK/repo"
mkdir -p "$repo" && git -C "$repo" init -q
expect_ok "gateway writes its configuration" run "$h" gateway --repo "mitzo-core=$repo"
gj="$h/.mitzo-app/gateway/gateway.json"
if [ "$(json_field "$gj" 'd["listen"]')" = "100.101.102.103:8643" ] &&
  [ "$(json_field "$gj" 'd["tls"]["cert"]')" = "$h/.mitzo-app/tls/gateway.crt" ] &&
  [ "$(json_field "$gj" 'd["database"]')" = "host=$h/.mitzo-app/postgres/run port=5433 dbname=mitzo_app user=mitzo_gateway" ] &&
  [ "$(json_field "$gj" 'd["client_dir"]')" = "$h/.mitzo-app/client/current" ] &&
  [ "$(json_field "$gj" 'd["working_copies"]["repositories"]["mitzo-core"]')" = "$repo" ]; then
  pass "gateway.json: the tailnet address with TLS, the root's database socket, the client, a repository"
else
  fail "gateway.json: $(cat "$gj")"
fi
expect_refused "gateway refuses an existing configuration" "already configured" run "$h" gateway
h3="$(installed_home)"
expect_refused "gateway needs the kernel first" "run: " run "$h3" gateway
expect_refused "gateway refuses a repository that is not a checkout" "not a Git checkout" run "$h3" gateway --repo "x=$WORK/not-a-checkout"

# --- enrol -------------------------------------------------------------------

expect_refused "enrol refuses input that is not a terminal" "Terminal window" run "$h" enrol personal </dev/null
expect_refused "enrol refuses a bad label" "LABEL" run "$h" enrol 'Bad Label'
expect_refused "enrol refuses an unknown kind" "--kind" run "$h" enrol personal --kind password

# --- plists, start, stop -----------------------------------------------------

mkdir -p "$h/.mitzo-app/postgres/data" && echo 17 >"$h/.mitzo-app/postgres/data/PG_VERSION"
agents="$h/Library/LaunchAgents"
printf '<plist><string>/elsewhere/server</string></plist>\n' >"$agents/com.mitzo.server.plist"
cp "$agents/com.mitzo.server.plist" "$WORK/todays.plist"
printf '<plist><string>/not/ours</string></plist>\n' >"$agents/dev.mitzo.app.gateway.plist"
expect_refused "plists leave a file of the same name that is not this installation's" "is left alone" run "$h" plists
mv "$agents/dev.mitzo.app.gateway.plist" "$WORK/not-ours.plist"
expect_ok "plists installs three agents" run "$h" plists
for j in postgres kerneld gateway; do
  f="$agents/dev.mitzo.app.$j.plist"
  if python3 -c 'import plistlib,sys; p=plistlib.load(open(sys.argv[1],"rb")); assert p["Label"]==sys.argv[2] and p["KeepAlive"] and p["ProgramArguments"][0].startswith(sys.argv[3])' \
    "$f" "dev.mitzo.app.$j" "$h/.mitzo-app/" 2>/dev/null ||
    { [ "$j" = postgres ] && python3 -c 'import plistlib,sys; p=plistlib.load(open(sys.argv[1],"rb")); assert p["ProgramArguments"][-1]==sys.argv[2]' "$f" "$h/.mitzo-app/postgres/data"; }; then
    pass "dev.mitzo.app.$j runs from the root under KeepAlive"
  else
    fail "dev.mitzo.app.$j: $(cat "$f" 2>/dev/null)"
  fi
done
FAIL=plutil expect_refused "a definition that does not lint stops plists" "does not lint" run "$h" plists

: >"$h/calls"
expect_ok "start loads postgres, kerneld and gateway in order" run "$h" start
order="$(grep -o 'bootstrap gui/[0-9]* [^ ]*' "$h/calls" | sed 's/.*dev\.mitzo\.app\.//; s/\.plist//' | tr '\n' ' ')"
[ "$order" = "postgres kerneld gateway " ] && pass "start order: $order" || fail "start order: $order ($(cat "$h/calls"))"
grep -q provision "$h/calls" && pass "start provisions the database" || fail "start did not provision"
FAIL=kernel expect_refused "start stops when the kernel does not come up" "mitzo-kerneld did not come up" run "$h" start
: >"$h/calls"
LOADED="postgres kerneld gateway" expect_ok "stop unloads gateway, kerneld, postgres" run "$h" stop
order="$(grep -o 'bootout gui/[0-9]*/[^ ]*' "$h/calls" | sed 's/.*dev\.mitzo\.app\.//' | tr '\n' ' ')"
[ "$order" = "gateway kerneld postgres " ] && pass "stop order: $order" || fail "stop order: $order"
expect_refused "restart refuses an unknown job" "JOB is" run "$h" restart everything

# --- uninstall ---------------------------------------------------------------

LOADED="kerneld" expect_refused "uninstall refuses while an agent is loaded" "is loaded" run "$h" uninstall
[ -d "$h/.mitzo-app" ] && pass "the root stays while an agent is loaded" || fail "the root moved"
expect_ok "uninstall moves the root and the agents to the Trash" run "$h" uninstall
trash="$(ls -d "$h/.Trash"/mitzo-app-* 2>/dev/null | head -1)"
if [ ! -e "$h/.mitzo-app" ] && [ -f "$trash/mitzo-app/.mitzo-app-root" ] &&
  [ -f "$trash/dev.mitzo.app.kerneld.plist" ] && [ ! -e "$agents/dev.mitzo.app.kerneld.plist" ]; then
  pass "the root and the agents are in $trash, recoverable"
else
  fail "after uninstall: root $(ls -a "$h" | tr '\n' ' '), trash $(ls "$trash" 2>/dev/null | tr '\n' ' ')"
fi
cmp -s "$agents/com.mitzo.server.plist" "$WORK/todays.plist" &&
  pass "today's app's agent file is untouched" || fail "today's agent file changed"

if [ "$FAILURES" = 0 ]; then
  echo "all passed"
else
  echo "$FAILURES failed"
  exit 1
fi
