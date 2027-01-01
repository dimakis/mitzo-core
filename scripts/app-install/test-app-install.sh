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
  "credential add")
    # With fail-second-credential present, the second add fails.
    n=$(( $(cat "$HOME/credential-adds" 2>/dev/null || echo 0) + 1 ))
    echo "$n" >"$HOME/credential-adds"
    if [ -e "$HOME/fail-second-credential" ] && [ "$n" = 2 ]; then echo "store locked" >&2; exit 1; fi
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
      for b in mitzo-kerneld mitzo-gateway mitzo-containment-gate; do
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
  [ "$(json_field "$kj" 'd["launcher"]["root"]')" = "$h/.mitzo-app/launcher" ] &&
  [ "$(json_field "$kj" 'd["launcher"]["harness"]["instructions_dir"]')" = "$h/.mitzo-app/instructions" ] &&
  [ "$(stat -c %a "$h/.mitzo-app/instructions" 2>/dev/null || stat -f %Lp "$h/.mitzo-app/instructions")" = 700 ]; then
  pass "kerneld.json: the pinned harness copy, its model, the chat tools and a private instructions_dir"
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

# A credential step that fails leaves no kerneld.json, so the step can be run
# again; the credential already kept is not made twice.
h4="$(installed_home)"
touch "$h4/fail-second-credential"
expect_refused "kerneld stops when a credential cannot be made" "Run kerneld again" run "$h4" kerneld
[ ! -e "$h4/.mitzo-app/kerneld/kerneld.json" ] && pass "no kerneld.json after a failed credential" ||
  fail "kerneld.json written although a credential failed"
expect_refused "the gateway waits for a configured kernel" "the kernel is not configured" run "$h4" gateway
first="$(cat "$h4/.mitzo-app/secrets/gateway-owner")"
mv "$h4/fail-second-credential" "$WORK/fail-second-credential.done"
expect_ok "kerneld run again completes" run "$h4" kerneld
if [ "$(cat "$h4/.mitzo-app/secrets/gateway-owner")" = "$first" ] && [ -s "$h4/.mitzo-app/secrets/cli-owner" ] &&
  [ -e "$h4/.mitzo-app/kerneld/kerneld.json" ] && [ "$(cat "$h4/credential-adds")" = 3 ]; then
  pass "the kept credential is reused; only the missing one is made"
else
  fail "retry: adds=$(cat "$h4/credential-adds") $(ls "$h4/.mitzo-app/secrets" "$h4/.mitzo-app/kerneld")"
fi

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
  # A changed address: the CA cannot sign for it, so renewing refuses and the
  # certificate in use stays as it was.
  h5="$(installed_home)"
  expect_ok "tls for a second home" run "$h5" tls
  t5="$h5/.mitzo-app/tls"
  serial="$(openssl x509 -in "$t5/gateway.crt" -noout -serial)"
  TAILNET_IP=100.64.0.9 expect_refused "tls --renew refuses a changed address" "tls --new-ca" run "$h5" tls --renew
  [ "$serial" = "$(openssl x509 -in "$t5/gateway.crt" -noout -serial)" ] &&
    grep -qx "ip=100.101.102.103" "$t5/for" &&
    pass "the certificate in use is unchanged after a refused renewal" || fail "a refused renewal changed the certificate"
  TAILNET_NAME=other.example-tailnet.ts.net expect_refused "tls --renew refuses a changed name" "tls --new-ca" run "$h5" tls --renew
  TAILNET_IP=100.64.0.9 expect_ok "tls --new-ca makes a CA for the new address" run "$h5" tls --new-ca
  if grep -qx "ip=100.64.0.9" "$t5/ca-for" && openssl verify -CAfile "$t5/ca.crt" "$t5/gateway.crt" >/dev/null 2>&1 &&
    [[ "$(openssl x509 -in "$t5/gateway.crt" -noout -text)" == *"IP Address:100.64.0.9"* ]] &&
    ls -d "$h5/.Trash"/mitzo-app-tls-* >/dev/null 2>&1; then
    pass "the new CA and certificate cover the new address; the old ones are in the Trash"
  else
    fail "--new-ca: $(cat "$t5/ca-for" 2>&1) $(ls "$h5/.Trash")"
  fi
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
  [ "$(json_field "$gj" 'd["working_copies"]["repositories"]["mitzo-core"]')" = "$repo" ] &&
  [ "$(json_field "$gj" 'd["passphrase_hash"]')" = 'pbkdf2-sha256$1$stub$stub' ] &&
  [ "$(json_field "$gj" 'd["state_dir"]')" = "$h/.mitzo-app/gateway/state" ] &&
  [ "$(stat -c %a "$h/.mitzo-app/gateway/state" 2>/dev/null || stat -f %Lp "$h/.mitzo-app/gateway/state")" = 700 ]; then
  pass "gateway.json: the tailnet address with TLS, the root's database socket, the client, a repository, a private state_dir"
else
  fail "gateway.json: $(cat "$gj")"
fi
# The gateway writes what a chat is told where the daemon looks for it.
if [ "$(json_field "$gj" 'd["instructions_dir"]')" = "$h/.mitzo-app/instructions" ] &&
  [ "$(json_field "$gj" 'd["instructions_dir"]')" = "$(json_field "$kj" 'd["launcher"]["harness"]["instructions_dir"]')" ] &&
  [ "$(stat -c %a "$h/.mitzo-app/instructions" 2>/dev/null || stat -f %Lp "$h/.mitzo-app/instructions")" = 700 ]; then
  pass "gateway.json and kerneld.json name one private instructions_dir"
else
  fail "instructions_dir: $(cat "$gj" "$kj")"
fi
expect_refused "gateway refuses an existing configuration" "already configured" run "$h" gateway
h3="$(installed_home)"
expect_refused "gateway needs the kernel first" "run: " run "$h3" gateway
expect_refused "gateway refuses a repository that is not a checkout" "not a Git checkout" run "$h3" gateway --repo "x=$WORK/not-a-checkout"

# --- push ---------------------------------------------------------------------

k="$h/AuthKey_ABC123DEFG.p8"
printf 'key-data\n' >"$k" && chmod 600 "$k"
expect_refused "push needs the gateway configured" "run: " run "$h3" push "$k" --team-id TEAM123456 --key-id ABC123DEFG
expect_refused "push refuses a missing key file" "no key file" run "$h" push "$h/no-such.p8" --team-id TEAM123456 --key-id ABC123DEFG
expect_refused "push requires the team ID" "--team-id is required" run "$h" push "$k"
expect_refused "push requires the key ID" "--key-id is required" run "$h" push "$k" --team-id TEAM123456
expect_refused "push refuses a malformed team ID" "ten capital letters and digits" \
  run "$h" push "$k" --team-id TEAM123456X --key-id ABC123DEFG
expect_refused "push refuses a lowercase key ID" "ten capital letters and digits" \
  run "$h" push "$k" --team-id TEAM123456 --key-id abc123defg
chmod 644 "$k"
expect_refused "push refuses a key readable by others" "chmod 600" run "$h" push "$k" --team-id TEAM123456 --key-id ABC123DEFG
chmod 600 "$k"
: >"$h/empty.p8" && chmod 600 "$h/empty.p8"
expect_refused "push refuses an empty key file" "is empty" run "$h" push "$h/empty.p8" --team-id TEAM123456 --key-id ABC123DEFG
expect_refused "push refuses a topic that is not a bundle ID" "not a bundle ID" run "$h" push "$k" --team-id TEAM123456 --key-id ABC123DEFG --topic nodots
expect_refused "push refuses an unknown environment" "--environment is development or production" \
  run "$h" push "$k" --team-id TEAM123456 --key-id ABC123DEFG --environment staging
expect_ok "push merges the push section into gateway.json" run "$h" push "$k" --team-id TEAM123456 --key-id ABC123DEFG
if [ "$(json_field "$gj" 'd["push"]["apns"]["key_file"]')" = "$k" ] &&
  [ "$(json_field "$gj" 'd["push"]["apns"]["key_id"]')" = ABC123DEFG ] &&
  [ "$(json_field "$gj" 'd["push"]["apns"]["team_id"]')" = TEAM123456 ] &&
  [ "$(json_field "$gj" 'd["push"]["apns"]["topic"]')" = dev.mitzo.core ] &&
  [ "$(json_field "$gj" 'd["push"]["apns"]["environment"]')" = development ] &&
  [ "$(json_field "$gj" 'd["listen"]')" = "100.101.102.103:8643" ] &&
  [ "$(json_field "$gj" 'd["passphrase_hash"]')" = 'pbkdf2-sha256$1$stub$stub' ]; then
  pass "gateway.json: the push section, and the rest of the configuration unchanged"
else
  fail "gateway.json: $(cat "$gj")"
fi
[[ "$LAST" == *"restart the gateway"* && "$LAST" == *"push-test"* ]] &&
  pass "the restart and the test notification are printed, not run" ||
  fail "push steps: $LAST"
[[ "$LAST" != *key-data* ]] && pass "the key's contents are never printed" || fail "the key was printed"
if [ -s "$gj.backup" ] && [ "$(json_field "$gj.backup" 'd.get("push")')" = None ] &&
  [ "$(json_field "$gj.backup" 'd["listen"]')" = "100.101.102.103:8643" ]; then
  pass "the old gateway.json is kept at gateway.json.backup, without the push section"
else
  fail "backup: $(cat "$gj.backup" 2>&1)"
fi
[ "$(stat -c %a "$gj" 2>/dev/null || stat -f %Lp "$gj")" = 600 ] &&
  pass "gateway.json stays the owner's only" || fail "gateway.json mode"
cp "$gj" "$WORK/gj-once"
cp "$gj.backup" "$WORK/backup-once"
expect_ok "push run again changes nothing" run "$h" push "$k" --team-id TEAM123456 --key-id ABC123DEFG
if [[ "$LAST" == *"nothing changed"* ]] && cmp -s "$WORK/gj-once" "$gj" && cmp -s "$WORK/backup-once" "$gj.backup"; then
  pass "the second run changes neither gateway.json nor its backup"
else
  fail "second run: $LAST"
fi
expect_ok "push with a different topic and environment replaces the section" \
  run "$h" push "$k" --team-id TEAM123456 --key-id ABC123DEFG --topic dev.mitzo.shell --environment production
if [ "$(json_field "$gj" 'd["push"]["apns"]["topic"]')" = dev.mitzo.shell ] &&
  [ "$(json_field "$gj" 'd["push"]["apns"]["environment"]')" = production ] &&
  cmp -s "$WORK/gj-once" "$gj.backup"; then
  pass "the new section replaces the old, and the backup holds the file as it was"
else
  fail "update: $(cat "$gj")"
fi

# --- enrol -------------------------------------------------------------------

expect_refused "enrol refuses input that is not a terminal" "Terminal window" run "$h" enrol personal </dev/null
expect_refused "enrol refuses a bad label" "LABEL" run "$h" enrol 'Bad Label'
expect_refused "enrol refuses an unknown kind" "--kind" run "$h" enrol personal --kind password
# Every kind the kernel takes: the app shows this command for each of them.
for k in anthropic-oauth anthropic-api-key openai-api-key; do
  expect_refused "enrol takes the kind $k, and then asks for a terminal" "Terminal window" \
    run "$h" enrol personal --kind "$k" </dev/null
done

# As if TEXT were typed at a terminal: enrol reads it from standard input.
run_typed() {
  local text="$1"
  shift
  printf '%s\n' "$text" | SET_ENV=TYPED=1 run "$@"
}
called() {
  local name="$1" want="$2" got
  got="$(cat "$h/account-call" 2>/dev/null)"
  [ "$got" = "$want --data-dir $h/.mitzo-app/kerneld" ] && pass "$name" || fail "$name: called '$got'"
  rm -f "$h/account-call"
}
MARKED="marked-value-for-the-enrol-tests"
unsaid() {
  [[ "$LAST" != *"$MARKED"* ]] && pass "$1" || fail "$1: the value was shown: $LAST"
}

rm -f "$h/accounts" "$h/account-call"
expect_ok "enrol a new account" run_typed "$MARKED" "$h" enrol personal
called "a new account is enrolled, a subscription unless it says otherwise" \
  "account enrol personal --kind anthropic-oauth"
unsaid "enrol never shows the value"
[ "$(cat "$h/enrolled-value")" = "$MARKED" ] && pass "the value goes on standard input" || fail "the value on standard input"

printf 'personal\tanthropic-oauth\tExpired\tid-one\npersonal-two\topenai-api-key\tUsable\tid-two\nold\tanthropic-api-key\tUsable\tnone\nbroken\tunreadable: no such kind\nearlier\tanthropic-oauth\tUsable\n' >"$h/accounts"
expect_ok "enrol an account that is there" run_typed "$MARKED" "$h" enrol personal
called "its value is replaced, by the ID the kernel lists" "account replace personal --credential id-one"
[[ "$LAST" == *"this replaces its value"* ]] && pass "enrol says that it replaces" || fail "enrol says that it replaces: $LAST"
unsaid "a replacement never shows the value"
expect_ok "a replacement takes the account's own kind" run_typed "$MARKED" "$h" enrol personal-two --kind openai-api-key
called "a longer label is not taken for a shorter one" "account replace personal-two --credential id-two"
expect_ok "enrol an account saved before credentials had IDs" run_typed "$MARKED" "$h" enrol old
called "it is named by none" "account replace old --credential none"

# A device can add an account under any name the kernel takes, so each is
# signed in again here, and none is taken for another.
rule="$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["$defs"]["account_label"]["pattern"])' \
  "$HERE/../../schemas/client/v1/account-methods.schema.json")"
[ "$(sed -n "s/^ACCOUNT_LABEL='\(.*\)'$/\1/p" "$HERE/app-install.sh")" = "$rule" ] &&
  pass "the rule for a name is the schema's" || fail "the rule for a name is the schema's: $rule"
long="$(printf 'L%.0s' {1..64})"
names=(Work.Key_2 _x -x --x --data-dir --credential 9 1.0 1 1e0 "$long")
for n in "${names[@]}"; do printf '%s\tanthropic-api-key\tExpired\tid-of-%s\n' "$n" "$n"; done >"$h/accounts"
for n in "${names[@]}"; do
  expect_ok "enrol again under the name $n" run_typed "$MARKED" "$h" enrol "$n" --kind anthropic-api-key
  called "the account $n and no other" "account replace $n --credential id-of-$n"
done
expect_ok "a new name of that form" run_typed "$MARKED" "$h" enrol New.Key
called "it is enrolled" "account enrol New.Key --kind anthropic-oauth"
for n in .hidden 'a b' 'a/b' "${long}L" ''; do
  expect_refused "enrol refuses the name '$n'" "needs a LABEL" run_typed "$MARKED" "$h" enrol "$n"
done
expect_refused "a missing name is not taken for one" "needs a LABEL" run_typed "$MARKED" "$h" enrol --kind
printf 'personal\tanthropic-oauth\tExpired\tid-one\nbroken\tunreadable: no such kind\nearlier\tanthropic-oauth\tUsable\n' >"$h/accounts"

expect_refused "an account keeps its kind" "an account keeps its kind" run_typed "$MARKED" "$h" enrol personal --kind anthropic-api-key
expect_refused "enrol does not write over an account it cannot read" "unreadable: no such kind" run_typed "$MARKED" "$h" enrol broken
expect_refused "and says where to read what to do" "An account file that cannot be used" run_typed "$MARKED" "$h" enrol broken
expect_refused "enrol needs a kernel that lists the IDs" "run install" run_typed "$MARKED" "$h" enrol earlier
expect_refused "an empty value replaces nothing" "no value" run_typed "" "$h" enrol personal
touch "$h/accounts-fail"
expect_refused "enrol stops if the accounts cannot be listed" "cannot list the accounts" run_typed "$MARKED" "$h" enrol personal
rm -f "$h/accounts-fail" "$h/accounts"
[ ! -e "$h/account-call" ] && pass "none of those reached the store" || fail "a refused enrol called $(cat "$h/account-call")"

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
: >"$h/calls"
LOADED="gateway" expect_ok "restart gateway restarts a loaded gateway" run "$h" restart gateway
grep -q "kickstart -k gui/[0-9]*/dev.mitzo.app.gateway" "$h/calls" && pass "restart kickstarts the job" ||
  fail "restart calls: $(cat "$h/calls")"
LOADED="gateway" expect_refused "restart of all refuses while one is not loaded" "is not loaded" run "$h" restart

# --- status ------------------------------------------------------------------

LOADED="postgres kerneld gateway" expect_ok "status: everything up" run "$h" status
[[ "$LAST" == *"mitzo-gateway answers at https://mac.example-tailnet.ts.net:8643/"* && "$LAST" == *"notAfter="* ]] &&
  pass "status names the phone's URL and the certificate's end" || fail "status: $LAST"
FAIL=kernel LOADED="postgres kerneld gateway" expect_refused "status: a kernel that is down" "DOWN mitzo-kerneld" run "$h" status
LOADED="postgres kerneld" expect_refused "status: an agent that is not loaded" "DOWN dev.mitzo.app.gateway" run "$h" status

# --- install -----------------------------------------------------------------

hi="$(new_home)"
BUILD_MARK=one expect_ok "install copies the binaries and the client" run "$hi" install
first_link="$(readlink "$hi/.mitzo-app/client/current")"
if [ -x "$hi/.mitzo-app/bin/mitzo-gateway" ] && grep -q "one" "$hi/.mitzo-app/bin/mitzo-gateway" &&
  grep -q "one" "$hi/.mitzo-app/client/current/index.html" &&
  [ "$(cat "$hi/.mitzo-app/REVISION")" = "$(git -C "$HERE/../.." rev-parse HEAD)" ] &&
  grep -qx 'mitzo-app-root v1' "$hi/.mitzo-app/.mitzo-app-root"; then
  pass "install: binaries, the client, the revision and the root's marker"
else
  fail "install: $(ls -la "$hi/.mitzo-app" "$hi/.mitzo-app/client")"
fi
BUILD_MARK=two expect_ok "install again replaces them" run "$hi" install
second_link="$(readlink "$hi/.mitzo-app/client/current")"
if [ "$first_link" != "$second_link" ] && grep -q "two" "$hi/.mitzo-app/client/current/index.html" &&
  grep -q "one" "$hi/.mitzo-app/client/$first_link/index.html" && grep -q "two" "$hi/.mitzo-app/bin/mitzo-gateway" &&
  [ ! -e "$hi/.mitzo-app/client/current.new" ] && [ ! -e "$hi/.mitzo-app/bin/mitzo-gateway.new" ]; then
  pass "install again: current names the new client, the old one is kept, binaries are new"
else
  fail "install again: $first_link -> $second_link; $(ls -la "$hi/.mitzo-app/client")"
fi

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
