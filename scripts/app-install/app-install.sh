#!/usr/bin/env bash
# The application's installation on the owner's Mac, for daily use beside
# today's app: PostgreSQL, mitzo-kerneld, mitzo-gateway (serving the built
# client) and mitzo-services as launchd agents, the gateway reached from the
# phone over the owner's Tailscale network. See docs/install.md, which is the
# runbook.
#
#   app-install.sh install                 build from this checkout and copy into the root
#   app-install.sh postgres                a PostgreSQL cluster of the application's own
#   app-install.sh kerneld [--model M] [--exec-root DIR]...
#                                          kerneld.json, the pinned harness, caller credentials
#   app-install.sh tls [--renew|--new-ca]  a local CA for the tailnet name, and the gateway's certificate
#   app-install.sh gateway [--repo NAME=PATH]...
#                                          the passphrase and gateway.json
#   app-install.sh services [--knowledge DIR --tree NAME | --no-knowledge]
#                           [--web | --no-web]
#                           [--work-items URL --work-items-credential FILE | --no-work-items]
#                                          what agents can use beside their files: services.json, the
#                                          tool table, and both ends of each connection. What is not
#                                          named stays as it was. Run it again after every install:
#                                          it takes up that build's tools
#   app-install.sh services --off          take all of that back
#   app-install.sh push KEY_FILE --team-id ID --key-id ID...
#                                          [--topic TOPIC] [--environment development|production]
#                                          the APNs push section of gateway.json; the key file
#                                          stays where it is, and only its path is recorded
#   app-install.sh enrol LABEL [--kind K]  enrol a model account, or give one that is there a new
#                                          value (the value is typed, never echoed)
#   app-install.sh plists                  write and lint the launchd agents, and install them
#   app-install.sh start | stop            load or unload the agents, in order
#   app-install.sh restart [JOB]           restart one agent, or all of them
#   app-install.sh status                  each agent, and whether what it runs answers
#   app-install.sh uninstall               move the root and the agents to the Trash
#
# Everything this writes is in its root, ~/.mitzo-app, except the agent
# definitions ~/Library/LaunchAgents/dev.mitzo.app.{postgres,kerneld,gateway,services}.plist.
# Both are fixed by this script and never taken from the environment. Today's
# app, its agents, its data and its ports are never read or written. Nothing
# here deletes a file tree: uninstall moves the root and those files to
# ~/.Trash. It calls no model and reads no model credential except the one the
# owner types into `enrol`, which goes to the kernel on standard input.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO="$(cd "$HERE/../.." && pwd)"

# Fixed: the root and every path, port and label below.
ROOT="$HOME/.mitzo-app"
MARKER=".mitzo-app-root"
BIN="$ROOT/bin"
PG="$ROOT/postgres"
PGDATA_DIR="$PG/data"
PGRUN="$PG/run"
PGPORT=5433
DATABASE="mitzo_app"
KD="$ROOT/kerneld"
LAUNCHER="$ROOT/launcher"
HARNESS="$ROOT/harness"
SECRETS="$ROOT/secrets"
GW="$ROOT/gateway"
SV="$ROOT/services"
INSTRUCTIONS="$ROOT/instructions"
TLS="$ROOT/tls"
CLIENT="$ROOT/client"
COPIES="$ROOT/copies"
LAUNCHD="$ROOT/launchd"
LOG="$ROOT/setup.log"
AGENTS="$HOME/Library/LaunchAgents"
PREFIX_LABEL="dev.mitzo.app"
ALL_JOBS=(postgres kerneld gateway services)
GATEWAY_PORT=8643
SERVICES_PORT=8654
DEFAULT_MODEL="claude-opus-5-5"
CLAUDE_VERSION="2.1.322"
PG_FORMULA="postgresql@17"
PACKAGES=(mitzo-kerneld mitzo-gateway mitzo-services mitzo-containment)
BINARIES=(mitzo-kerneld mitzo-gateway mitzo-services mitzo-containment-gate)

say() { printf '%s\n' "$*"; }
die() { printf 'app-install: %s\n' "$*" >&2; exit 1; }
ok() { printf 'ok   %s\n' "$*"; }

# Settings that must not come from the environment. One that is set is a
# mistake to stop on, not to ignore.
refuse_overrides() {
  local v
  for v in MITZO_APP_ROOT MITZO_DATABASE MITZO_PREFIX MITZO_GATEWAY_PORT; do
    if [ -n "${!v+x}" ]; then
      die "$v is set; the root, database, prefix and port are fixed by this script. Unset it."
    fi
  done
}

# The root may be written to or moved only if it is exactly ~/.mitzo-app, is
# a real directory (not a link), is not the home directory, / or a parent of
# the home directory, and (unless it is being made) holds this script's marker.
check_root() {
  local expect_marker="$1" home_real root_real
  [ "$ROOT" = "$HOME/.mitzo-app" ] || die "refusing $ROOT: the root is fixed at \$HOME/.mitzo-app"
  [ ! -L "$ROOT" ] || die "refusing $ROOT: it is a symbolic link"
  home_real="$(cd "$HOME" && pwd -P)"
  if [ -e "$ROOT" ]; then
    [ -d "$ROOT" ] || die "refusing $ROOT: it is not a directory"
    root_real="$(cd "$ROOT" && pwd -P)"
    [ "$root_real" != / ] || die "refusing /"
    case "$home_real/" in
      "$root_real"/*) die "refusing $ROOT: it is the home directory or one of its parents" ;;
    esac
    [ "$root_real" = "$home_real/.mitzo-app" ] || die "refusing $ROOT: it resolves to $root_real"
    if [ "$expect_marker" = 1 ]; then
      grep -qx 'mitzo-app-root v1' "$ROOT/$MARKER" 2>/dev/null ||
        die "refusing $ROOT: it has no $MARKER, so this script did not make it"
    fi
  elif [ "$expect_marker" = 1 ]; then
    die "$ROOT does not exist; run: $0 install"
  fi
}

# Makes the root and its marker, once.
init_root() {
  check_root 0
  if [ ! -e "$ROOT" ]; then
    mkdir -m 700 "$ROOT"
    printf 'mitzo-app-root v1\n' >"$ROOT/$MARKER"
  fi
  check_root 1
}

private_dir() {
  mkdir -p "$1"
  chmod 700 "$1"
}

# A new private file, written from standard input; never echoed.
secret_file() {
  local path="$1"
  (umask 077 && cat >"$path")
  [ -s "$path" ] || die "$path is empty"
}

# Writes standard input to a new file only its owner can read, through a
# temporary name and a rename, so the file appears whole or not at all.
# Refuses an existing file.
new_private_file() {
  python3 -c 'import os,sys
path = sys.argv[1]
if os.path.exists(path):
    sys.exit(f"{path} exists")
tmp = path + ".new"
fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
with os.fdopen(fd, "w") as f:
    f.write(sys.stdin.read())
os.replace(tmp, path)' "$1"
}

need() { [ -x "$BIN/$1" ] || die "$BIN/$1 is not installed; run: $0 install"; }

label() { printf '%s.%s\n' "$PREFIX_LABEL" "$1"; }

# An installation from before the services process, or one without it, is
# whole: it has three agents.
with_services() { [ -e "$SV/services.json" ]; }

# The agents this installation has, in the order they start.
installed_jobs() {
  local j
  for j in "${ALL_JOBS[@]}"; do
    if [ "$j" != services ] || with_services; then printf '%s\n' "$j"; fi
  done
}

# Makes a credential for CALLER at the kernel, in the secrets' FILE. It is
# printed once by the daemon's own command and kept only in that file, which
# the owner alone can read (the secret is the second line). One already kept
# is not made again, so STEP can be run again after it stopped part-way.
caller_credential() {
  local caller="$1" file="$2" step="$3"
  if [ -s "$SECRETS/$file" ]; then
    ok "credential $file already kept"
    return 0
  fi
  "$BIN/mitzo-kerneld" credential add "$caller" --data-dir "$KD" 2>>"$LOG" |
    sed -n 2p | secret_file "$SECRETS/$file" ||
    die "credential add $caller failed: $(tail -3 "$LOG"). Run $step again to retry."
}

# Copies FILE to DEST through a temporary name and a rename, so a running
# process keeps the file it started with.
replace_file() {
  local src="$1" dest="$2" mode="$3"
  install -m "$mode" "$src" "$dest.new"
  mv -f "$dest.new" "$dest"
}

# --- install -----------------------------------------------------------------

# Builds the binaries and prints cargo's target directory.
build_binaries() {
  command -v cargo >/dev/null || die "cargo is not on PATH (rustup installs the pinned toolchain)"
  local args=() p
  for p in "${PACKAGES[@]}"; do args+=(-p "$p"); done
  (cd "$REPO" && cargo build --release --locked "${args[@]}") >&2 || die "install: cargo build failed"
  (cd "$REPO" && cargo metadata --format-version 1 --no-deps |
    python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])') ||
    die "install: cargo metadata failed"
}

# Builds the client and prints its output directory.
build_client() {
  command -v npm >/dev/null || die "npm is not on PATH (the client's Node version is apps/client/.nvmrc)"
  (cd "$REPO/apps/client" && npm ci --ignore-scripts --no-audit --no-fund && npm run build) >&2 ||
    die "install: the client build failed"
  printf '%s\n' "$REPO/apps/client/dist"
}

cmd_install() {
  init_root
  local rev short b target dist stamp dest
  rev="$(git -C "$REPO" rev-parse HEAD)" || die "install: $REPO is not a Git checkout"
  short="$(git -C "$REPO" rev-parse --short HEAD)"
  [ -z "$(git -C "$REPO" status --porcelain --untracked-files=no)" ] ||
    say "note: the checkout has uncommitted changes; the recorded revision is $short plus those"
  say "Building ${PACKAGES[*]} (release, --locked) at $short"
  target="$(build_binaries)" || exit 1
  say "Building the client (npm ci, npm run build)"
  dist="$(build_client)" || exit 1
  [ -f "$dist/index.html" ] || die "install: the client build made no $dist/index.html"
  for b in "${BINARIES[@]}"; do
    [ -f "$target/release/$b" ] || die "install: the build made no $target/release/$b"
  done
  private_dir "$BIN"
  for b in "${BINARIES[@]}"; do
    replace_file "$target/release/$b" "$BIN/$b" 0755
  done
  # Each client build in its own directory; `current` names the one served.
  stamp="$short-$(date +%Y%m%d-%H%M%S)"
  dest="$CLIENT/$stamp"
  mkdir -p "$CLIENT"
  [ ! -e "$dest" ] || die "install: $dest exists; try again in a second"
  mkdir "$dest"
  cp -R "$dist/." "$dest/"
  ln -sfn "$stamp" "$CLIENT/current.new"
  mv -fh "$CLIENT/current.new" "$CLIENT/current" 2>/dev/null ||
    mv -fT "$CLIENT/current.new" "$CLIENT/current"
  printf '%s\n' "$rev" >"$ROOT/REVISION"
  ok "installed ${BINARIES[*]} to $BIN and the client to $dest, at $short"
  say "running agents keep the old files until restarted: $0 restart"
  if with_services; then
    say "before that, take up this build's tools: $0 services"
  else
    say "agents have no tools of Mitzo's yet; to give them some: $0 services (docs/install.md, step 7)"
  fi
}

# --- postgres ----------------------------------------------------------------

# The PostgreSQL programs: Homebrew's postgresql@17 is keg-only.
PGBIN=""
pg_bin() {
  local keg
  if [ -z "$PGBIN" ]; then
    keg="$(brew --prefix "$PG_FORMULA" 2>/dev/null || true)"
    [ -n "$keg" ] && [ -x "$keg/bin/postgres" ] || die "PostgreSQL not found: brew install $PG_FORMULA"
    PGBIN="$keg/bin"
  fi
  printf '%s\n' "$PGBIN"
}

cmd_postgres() {
  check_root 1
  local pgbin user
  pgbin="$(pg_bin)" || exit 1
  [ -e "$PGDATA_DIR" ] && die "$PGDATA_DIR exists; the cluster is already made"
  private_dir "$PG"
  private_dir "$PGRUN"
  user="$(id -un)"
  "$pgbin/initdb" -D "$PGDATA_DIR" -U "$user" --encoding=UTF8 --locale=C \
    --auth-local=peer --auth-host=reject >>"$LOG" 2>&1 ||
    die "initdb failed (see $LOG)"
  # No TCP at all; one socket, in the root, that only the owner can open.
  cat >>"$PGDATA_DIR/postgresql.conf" <<EOF

# mitzo-app: a Unix socket in the application's root, and no TCP listener.
listen_addresses = ''
port = $PGPORT
unix_socket_directories = '$PGRUN'
unix_socket_permissions = 0700
EOF
  # Peer authentication over the socket. The owner's account may connect as
  # itself (to provision) or as the gateway's role, and nobody else at all.
  cat >"$PGDATA_DIR/pg_hba.conf" <<'EOF'
# mitzo-app: local socket only, peer authentication through the map "app".
local all all peer map=app
EOF
  cat >"$PGDATA_DIR/pg_ident.conf" <<EOF
# mitzo-app: the owner's account, as itself or as the gateway's role.
app $user $user
app $user mitzo_gateway
EOF
  ok "PostgreSQL cluster in $PGDATA_DIR: socket $PGRUN, port $PGPORT, no TCP, peer authentication"
}

# The connection arguments for this cluster, never the environment's.
psql_app() {
  "$(pg_bin)/psql" -X -h "$PGRUN" -p "$PGPORT" "$@"
}

pg_ready() {
  "$(pg_bin)/pg_isready" -q -h "$PGRUN" -p "$PGPORT"
}

# The database, its role and schema; each step only if missing.
provision_database() {
  if ! psql_app -d postgres -tAc "SELECT 1 FROM pg_database WHERE datname = '$DATABASE'" | grep -qx 1; then
    psql_app -d postgres -v ON_ERROR_STOP=1 -qc "CREATE DATABASE $DATABASE" ||
      die "creating the database $DATABASE failed"
  fi
  psql_app -v ON_ERROR_STOP=1 -q -d "$DATABASE" <<'SQL' || die "provisioning the gateway's role failed"
DO $$ BEGIN
  IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'mitzo_gateway') THEN
    CREATE ROLE mitzo_gateway LOGIN;
  END IF;
END $$;
CREATE SCHEMA IF NOT EXISTS gateway AUTHORIZATION mitzo_gateway;
SQL
  ok "database $DATABASE: role mitzo_gateway, schema gateway"
}

# The services' role and schema, and the right to connect as that role; each
# step only if missing. The process applies its migrations itself.
provision_services() {
  local map="app $(id -un) mitzo_services"
  if ! grep -qxF "$map" "$PGDATA_DIR/pg_ident.conf"; then
    printf '# The services process.\n%s\n' "$map" >>"$PGDATA_DIR/pg_ident.conf"
  fi
  # Always: a run that stopped after the line was added has not told the server.
  psql_app -d postgres -v ON_ERROR_STOP=1 -tAc "SELECT pg_reload_conf()" >/dev/null ||
    die "the database did not read its configuration again"
  if ! psql_app -d postgres -tAc "SELECT 1 FROM pg_roles WHERE rolname = 'mitzo_services'" | grep -qx 1; then
    psql_app -v ON_ERROR_STOP=1 -q -1 -d "$DATABASE" -f "$REPO/apps/services/migrations/provision.sql" ||
      die "provisioning the services' role failed"
  fi
  ok "database $DATABASE: role mitzo_services, schema services"
}

# --- kerneld -----------------------------------------------------------------

# The pinned Claude Code: its native binary, copied into the root so that
# an update of the owner's own Claude Code never changes what the kernel runs.
pinned_claude() {
  local c v dest="$HARNESS/claude-$CLAUDE_VERSION"
  if [ -x "$dest" ]; then
    printf '%s\n' "$dest"
    return 0
  fi
  c="${CLAUDE_BIN:-$(command -v claude || true)}"
  [ -n "$c" ] || die "claude is not on PATH; set CLAUDE_BIN to Claude Code $CLAUDE_VERSION's native binary"
  c="$(python3 -c 'import os,sys; print(os.path.realpath(sys.argv[1]))' "$c")"
  if [ "$(head -c 2 "$c")" = '#!' ]; then
    die "$c is a script; the harness must be Claude Code's native binary (set CLAUDE_BIN)"
  fi
  v="$("$c" --version 2>/dev/null | head -1)"
  case "$v" in
    "$CLAUDE_VERSION"*) ;;
    *) die "$c is version '$v'; the kernel's adapter and relay policy are pinned to $CLAUDE_VERSION (set CLAUDE_BIN)" ;;
  esac
  private_dir "$HARNESS"
  cp -p "$c" "$dest"
  chmod 0555 "$dest"
  printf '%s\n' "$dest"
}

# A socket path is bounded (about 104 bytes).
check_socket_path() {
  local sock="$KD/kernel.sock"
  [ "${#sock}" -lt 100 ] || die "the home directory is too long for a Unix socket path: $sock"
}

# The developer tools' programs directory, which holds the git that the
# /usr/bin/git shim runs: the Command Line Tools' or a full Xcode's, whichever
# `xcode-select -p` names. Empty if neither is installed.
developer_bin() {
  local dev
  dev="$(xcode-select -p 2>/dev/null || true)"
  if [ -n "$dev" ] && [ -d "$dev/usr/bin" ]; then printf '%s\n' "$dev/usr/bin"; fi
}

cmd_kerneld() {
  local model="$DEFAULT_MODEL" exec_roots=(/bin /usr/bin) harness digest dev
  # A chat's local commits run git through the /usr/bin/git shim, which
  # executes the developer tools' git: that directory too.
  dev="$(developer_bin)"
  if [ -n "$dev" ]; then exec_roots+=("$dev"); fi
  while [ $# -gt 0 ]; do
    case "$1" in
      --model) model="${2:-}"; shift 2 ;;
      --exec-root)
        [ -d "${2:-}" ] && [[ "$2" = /* ]] || die "--exec-root needs an absolute directory"
        exec_roots+=("$2"); shift 2 ;;
      *) die "kerneld: unknown argument $1" ;;
    esac
  done
  [[ "$model" =~ ^claude-[a-z0-9][a-z0-9.-]{0,62}$ ]] || die "--model must be a Claude model id"
  need mitzo-kerneld
  need mitzo-containment-gate
  check_root 1
  check_socket_path
  [ -e "$KD/kerneld.json" ] && die "$KD/kerneld.json exists; the kernel is already configured"
  private_dir "$KD"
  private_dir "$SECRETS"
  private_dir "$LAUNCHER"
  private_dir "$INSTRUCTIONS"
  harness="$(pinned_claude)" || exit 1
  digest="sha256:$(shasum -a 256 "$harness" | cut -d' ' -f1)" || die "kerneld: cannot hash $harness"
  [[ "$digest" =~ ^sha256:[0-9a-f]{64}$ ]] || die "kerneld: no digest for $harness"
  # Caller credentials first. kerneld.json is written last: while it is
  # missing, this step is not done.
  caller_credential owner gateway-owner kerneld
  caller_credential owner cli-owner kerneld
  python3 - "$LAUNCHER" "$BIN/mitzo-containment-gate" "$harness" "$digest" "$model" \
    "$INSTRUCTIONS" "${exec_roots[@]}" <<'PY' | new_private_file "$KD/kerneld.json"
import json, sys
root, gate, harness, digest, model, instructions, *exec_roots = sys.argv[1:]
config = {
    "owner": "owner",
    "capacity": 1073741824,
    "launcher": {
        "root": root,
        "gate": gate,
        "harness": {
            "program": harness,
            "digest": digest,
            # The model every chat of this installation runs.
            "model": model,
            "exec_roots": exec_roots,
            # A chat reads, writes and edits files and runs commands in its
            # own working copy, contained.
            "tools": ["read", "write", "edit", "shell"],
            # The texts that chats are started with. A chat cannot be resumed
            # without its own, so nothing in it is ever deleted.
            "instructions_dir": instructions,
        },
        "relay": {"base_url": "https://api.anthropic.com"},
    },
}
print(json.dumps(config, indent=2))
PY
  ok "kerneld data dir $KD (harness $harness, model $model)"
  "$BIN/mitzo-kerneld" credential list --data-dir "$KD"
}

# --- enrol -------------------------------------------------------------------

at_terminal() { [ -t 0 ]; }

# An account's name: the kernel's own rule, `account_label` in
# schemas/client/v1/account-methods.schema.json. An account can be added from
# a device under any of these, and is signed in again here.
ACCOUNT_LABEL='^[A-Za-z0-9_-][A-Za-z0-9._-]{0,63}$'

# Enrols a new account, or gives one that is there a new value. The kernel
# never puts a value over another by itself: it is told which credential to
# replace, by the ID it lists. That is read before the question, so if a
# device changes the account while the owner types, the kernel refuses.
cmd_enrol() {
  local account="${1:-}" kind="" value accounts line there_kind there_id
  shift || true
  while [ $# -gt 0 ]; do
    case "$1" in
      --kind) kind="${2:-}"; shift 2 || die "--kind needs a value" ;;
      *) die "enrol: unknown argument $1" ;;
    esac
    case "$kind" in anthropic-oauth | anthropic-api-key | openai-api-key) ;; *) die "--kind is anthropic-oauth, anthropic-api-key or openai-api-key" ;; esac
  done
  [[ "$account" =~ $ACCOUNT_LABEL ]] ||
    die "enrol needs a LABEL: 1 to 64 letters, digits, dots, dashes and underscores, not starting with a dot"
  need mitzo-kerneld
  check_root 1
  [ -e "$KD/kerneld.json" ] || die "the kernel is not configured; run: $0 kerneld"
  at_terminal || die "enrol reads the value from the terminal; run it in a Terminal window"
  accounts="$("$BIN/mitzo-kerneld" account list --data-dir "$KD")" || die "enrol: cannot list the accounts"
  # LABEL, kind, state and credential ID, or LABEL and why it is unreadable.
  # Compared as text: awk would take the names 1 and 1.0 for one number.
  line="$(printf '%s\n' "$accounts" | awk -F '\t' -v label="$account" '($1 "") == (label "")')"
  if [ -z "$line" ]; then
    # A device can have added such a name; a new one here is a missing LABEL.
    case "$account" in --*) die "enrol needs a LABEL first, and a new one does not start with --" ;; esac
    kind="${kind:-anthropic-oauth}"
    printf 'Paste the %s value for %s (not shown), then Return: ' "$kind" "$account" >&2
  else
    there_kind="$(printf '%s\n' "$line" | cut -f 2)"
    there_id="$(printf '%s\n' "$line" | cut -f 4)"
    case "$there_kind" in unreadable:*) die "enrol: $account is there, and is $there_kind. Nothing was changed. What to do is in docs/install.md, under \"An account file that cannot be used\"" ;; esac
    [ -n "$there_id" ] || die "enrol: the installed kernel does not say which credential $account holds; run: $0 install"
    [ "${kind:-$there_kind}" = "$there_kind" ] ||
      die "enrol: $account is there, of the kind $there_kind, and an account keeps its kind; enrol the $kind value under another label"
    printf '%s is there: this replaces its value, and nothing changes if you leave it empty.\n' "$account" >&2
    printf 'Paste the new %s value for %s (not shown), then Return: ' "$there_kind" "$account" >&2
  fi
  IFS= read -rs value
  printf '\n' >&2
  [ -n "$value" ] || die "enrol: no value"
  if [ -z "$line" ]; then
    printf '%s\n' "$value" | "$BIN/mitzo-kerneld" account enrol "$account" --kind "$kind" --data-dir "$KD"
  else
    printf '%s\n' "$value" | "$BIN/mitzo-kerneld" account replace "$account" --credential "$there_id" --data-dir "$KD"
  fi
  value=""
}

# --- tls ---------------------------------------------------------------------

# The machine's tailnet name and IPv4 address, from Tailscale itself.
tailscale_cli() {
  local t
  t="$(command -v tailscale || true)"
  [ -n "$t" ] || t=/Applications/Tailscale.app/Contents/MacOS/Tailscale
  [ -x "$t" ] || die "tailscale not found: install Tailscale and sign in"
  printf '%s\n' "$t"
}

tailnet_name() {
  "$(tailscale_cli)" status --json | python3 -c 'import json,sys
name = json.load(sys.stdin)["Self"]["DNSName"].rstrip(".")
assert name, "no DNSName: is MagicDNS on?"
print(name)' || die "cannot read the tailnet name from tailscale status"
}

tailnet_ip() {
  local ip
  ip="$("$(tailscale_cli)" ip -4 | head -1)"
  [[ "$ip" =~ ^100\.[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "tailscale ip -4 gave '$ip', not a tailnet address"
  printf '%s\n' "$ip"
}

# A certificate for the gateway, for NAME and IP, signed by the local CA.
issue_leaf() {
  local name="$1" ip="$2" ext="$TLS/leaf.ext"
  (umask 077 && openssl ecparam -name prime256v1 -genkey -noout -out "$TLS/gateway.key.new") 2>>"$LOG" ||
    die "tls: key generation failed"
  openssl req -new -key "$TLS/gateway.key.new" -subj "/CN=$name" -out "$TLS/gateway.csr" 2>>"$LOG" ||
    die "tls: request failed"
  cat >"$ext" <<EOF
basicConstraints = critical, CA:FALSE
keyUsage = critical, digitalSignature
extendedKeyUsage = serverAuth
subjectAltName = DNS:$name, IP:$ip
EOF
  # 397 days: the longest a device accepts for a server certificate.
  openssl x509 -req -in "$TLS/gateway.csr" -CA "$TLS/ca.crt" -CAkey "$TLS/ca.key" \
    -CAcreateserial -days 397 -sha256 -extfile "$ext" -out "$TLS/gateway.crt.new" 2>>"$LOG" ||
    die "tls: signing failed"
  # Checked before it replaces the certificate in use: a certificate that
  # does not verify never reaches the gateway.
  openssl verify -CAfile "$TLS/ca.crt" "$TLS/gateway.crt.new" >/dev/null 2>>"$LOG" ||
    die "tls: the new certificate does not verify against the CA; the one in use is unchanged"
  mv -f "$TLS/gateway.key.new" "$TLS/gateway.key"
  mv -f "$TLS/gateway.crt.new" "$TLS/gateway.crt"
  printf 'name=%s\nip=%s\n' "$name" "$ip" >"$TLS/for"
}

# Moves the certificates to the Trash, so a new CA can be made.
retire_tls() {
  local trash
  [ -d "$TLS" ] || return 0
  [ -d "$HOME/.Trash" ] || die "$HOME/.Trash does not exist"
  trash="$HOME/.Trash/mitzo-app-tls-$(date +%Y%m%d-%H%M%S)"
  [ ! -e "$trash" ] || die "$trash exists; try again in a second"
  mv "$TLS" "$trash" || die "tls: cannot move $TLS to $trash"
  ok "moved the old certificates to $trash"
}

cmd_tls() {
  check_root 1
  local mode="${1:-new}" name ip
  case "$mode" in new | --renew | --new-ca) ;; *) die "tls: [--renew | --new-ca]" ;; esac
  name="$(tailnet_name)" || exit 1
  ip="$(tailnet_ip)" || exit 1
  [[ "$name" =~ ^[a-z0-9.-]+\.ts\.net$ ]] || die "the tailnet name '$name' is not a .ts.net name"
  if [ "$mode" = --renew ]; then
    [ -e "$TLS/ca.crt" ] || die "no CA yet; run: $0 tls"
    # The CA signs only for the name and address it was made for.
    local ca_name ca_ip
    ca_name="$(sed -n 's/^name=//p' "$TLS/ca-for" 2>/dev/null)"
    ca_ip="$(sed -n 's/^ip=//p' "$TLS/ca-for" 2>/dev/null)"
    if [ "$ca_name" != "$name" ] || [ "$ca_ip" != "$ip" ]; then
      die "the CA covers ${ca_name:-?} and ${ca_ip:-?}, but this Mac is now $name and $ip.
A new CA is needed, and the phone must trust it again: $0 tls --new-ca (docs/install.md, 'If the tailnet name or address changes')"
    fi
  else
    if [ "$mode" = --new-ca ]; then retire_tls; fi
    [ -e "$TLS/ca.crt" ] && die "$TLS/ca.crt exists; to issue a new gateway certificate: $0 tls --renew"
    private_dir "$TLS"
    (umask 077 && openssl ecparam -name prime256v1 -genkey -noout -out "$TLS/ca.key") 2>>"$LOG" ||
      die "tls: CA key generation failed"
    # The CA can sign for this machine's tailnet name and address and
    # nothing else: a phone that trusts it trusts no other site.
    cat >"$TLS/ca.ext" <<EOF
basicConstraints = critical, CA:TRUE, pathlen:0
keyUsage = critical, keyCertSign, cRLSign
subjectKeyIdentifier = hash
nameConstraints = critical, permitted;DNS:$name, permitted;IP:$ip/255.255.255.255
EOF
    openssl req -x509 -new -key "$TLS/ca.key" -subj "/CN=Mitzo app local CA ($name)" \
      -days 3650 -sha256 -extensions v3_ca -config <(printf '[req]\ndistinguished_name=dn\n[dn]\n[v3_ca]\n'; cat "$TLS/ca.ext") \
      -out "$TLS/ca.crt" 2>>"$LOG" || die "tls: CA certificate failed"
    printf 'name=%s\nip=%s\n' "$name" "$ip" >"$TLS/ca-for"
    ok "local CA $TLS/ca.crt, limited to $name and $ip"
  fi
  issue_leaf "$name" "$ip"
  ok "gateway certificate for $name and $ip, valid 397 days"
  case "$mode" in
    --renew) say "restart the gateway to serve it: $0 restart gateway" ;;
    *) say "install $TLS/ca.crt on the phone and turn on full trust for it (docs/install.md, step 5)" ;;
  esac
}

# --- gateway -----------------------------------------------------------------

cmd_gateway() {
  local repos=() r
  while [ $# -gt 0 ]; do
    case "$1" in
      --repo)
        r="${2:-}"
        [[ "$r" =~ ^[a-z0-9][a-z0-9._-]{0,63}=/.+ ]] || die "--repo is NAME=/absolute/path"
        git -C "${r#*=}" rev-parse --git-dir >/dev/null 2>&1 || die "--repo ${r%%=*}: ${r#*=} is not a Git checkout"
        repos+=("$r"); shift 2 ;;
      *) die "gateway: unknown argument $1" ;;
    esac
  done
  need mitzo-gateway
  check_root 1
  [ -e "$KD/kerneld.json" ] && [ -s "$SECRETS/gateway-owner" ] ||
    die "the kernel is not configured; run: $0 kerneld"
  [ -s "$TLS/gateway.crt" ] || die "no gateway certificate; run: $0 tls"
  [ -e "$CLIENT/current/index.html" ] || die "no client installed; run: $0 install"
  [ -e "$GW/gateway.json" ] && die "$GW/gateway.json exists; the gateway is already configured"
  local ip hash
  ip="$(sed -n 's/^ip=//p' "$TLS/for")"
  [ -n "$ip" ] || die "$TLS/for names no address; run: $0 tls --renew"
  private_dir "$GW"
  # Where a stop's hold the database cannot take is kept across a restart.
  private_dir "$GW/state"
  # What each chat is told when it opens. kerneld.json names the same
  # directory, unless it was written before there was one.
  private_dir "$INSTRUCTIONS"
  if [ ${#repos[@]} -gt 0 ]; then private_dir "$COPIES"; fi
  say "Choose the passphrase you will type on the phone to sign in."
  hash="$("$BIN/mitzo-gateway" passphrase)" || die "gateway: passphrase failed"
  [ -n "$hash" ] || die "gateway: no passphrase hash"
  # The hash goes through the environment, not the command line, where other
  # local users could read it.
  MITZO_PASSPHRASE_HASH="$hash" python3 - "$ip:$GATEWAY_PORT" "$TLS/gateway.crt" \
    "$TLS/gateway.key" "$KD/kernel.sock" "$SECRETS/gateway-owner" \
    "host=$PGRUN port=$PGPORT dbname=$DATABASE user=mitzo_gateway" \
    "$CLIENT/current" "$GW/state" "$INSTRUCTIONS" "$COPIES" ${repos[@]+"${repos[@]}"} <<'PY' | new_private_file "$GW/gateway.json"
import json, os, sys
listen, cert, key, ksock, kcred, database, client, state, instructions, copies, *repos = sys.argv[1:]
phash = os.environ["MITZO_PASSPHRASE_HASH"]
config = {
    "listen": listen,
    "tls": {"cert": cert, "key": key},
    "kernel_socket": ksock,
    "kernel_credential_file": kcred,
    "database": database,
    "passphrase_hash": phash,
    "login_hours": 24,
    "client_dir": client,
    "state_dir": state,
    "instructions_dir": instructions,
}
if repos:
    config["working_copies"] = {
        "root": copies,
        "repositories": dict(r.split("=", 1) for r in repos),
    }
print(json.dumps(config, indent=2))
PY
  ok "gateway.json: listen $ip:$GATEWAY_PORT (tailnet only), TLS, database $DATABASE"
}

# --- services ----------------------------------------------------------------

# What agents can use beside their files is served by mitzo-services. This
# writes its configuration, and its counterpart in the kernel's (the tool
# table and the providers) and in the gateway's (their channel). Each group of
# tools can be left out on its own, and one that is not named stays as it was.
# So running it again with no argument takes up the tools of a new build, and
# changes nothing if they are the same. The steps that make the running agents
# use it are the owner's, printed, not run.
cmd_services() {
  local off="" knowledge="" tree="" web="" work="" work_credential=""
  while [ $# -gt 0 ]; do
    case "$1" in
      --knowledge) knowledge="${2:-}"; [[ "$knowledge" = /* ]] || die "services: --knowledge needs the absolute path of the directory of publications"; shift 2 ;;
      --tree) tree="${2:-}"; [ -n "$tree" ] || die "services: --tree needs the name of the directory in a publication that holds its files"; shift 2 ;;
      --no-knowledge) knowledge=off; shift ;;
      --web) web=on; shift ;;
      --no-web) web=off; shift ;;
      --work-items) work="${2:-}"; [[ "$work" = http://* ]] || die "services: --work-items needs the service's http:// address on this Mac"; shift 2 ;;
      --work-items-credential) work_credential="${2:-}"; [[ "$work_credential" = /* ]] || die "services: --work-items-credential needs the absolute path of a file"; shift 2 ;;
      --no-work-items) work=off; shift ;;
      --off) off=1; shift ;;
      *) die "services: unknown argument $1" ;;
    esac
  done
  case "$knowledge" in
    "" | off) [ -z "$tree" ] || die "services: --tree goes with --knowledge DIR" ;;
    *) [ -n "$tree" ] || die "services: --knowledge DIR needs --tree NAME" ;;
  esac
  case "$work" in
    "" | off) [ -z "$work_credential" ] || die "services: --work-items-credential goes with --work-items URL" ;;
    *) [ -n "$work_credential" ] || die "services: --work-items URL needs --work-items-credential FILE" ;;
  esac
  if [ -n "$off" ] && [ -n "$knowledge$web$work" ]; then die "services: --off goes with no other argument"; fi
  check_root 1
  [ -e "$KD/kerneld.json" ] || die "the kernel is not configured; run: $0 kerneld"
  [ -e "$GW/gateway.json" ] || die "the gateway is not configured; run: $0 gateway"
  if [ -n "$off" ]; then
    services_off
    return 0
  fi
  need mitzo-kerneld
  need mitzo-services
  services_start_here
  services_port_free
  private_dir "$SV"
  private_dir "$SECRETS"
  private_dir "$INSTRUCTIONS"
  caller_credential provider:mitzo provider-mitzo services
  if [ -z "$web" ]; then web="$(web_choice)" || die "services: cannot read the configuration in $SV"; fi
  if [ "$web" = on ]; then
    caller_credential provider:web provider-web services
    # How free it is, for the owner to change. Read at every call.
    [ -e "$SV/web.json" ] || printf '{"pages": "any"}\n' | new_private_file "$SV/web.json"
  fi
  # The gateway shows this on the channel, and the services process expects it.
  [ -s "$SECRETS/services-channel" ] ||
    python3 -c 'import secrets; print(secrets.token_urlsafe(32))' | secret_file "$SECRETS/services-channel" ||
    die "services: no credential for the gateway's channel"
  local rc=0
  services_config on "knowledge=$knowledge" "tree=$tree" "web=$web" \
    "work=$work" "work_credential=$work_credential" || rc=$?
  case "$rc" in
    0) ok "the services' configuration is written; each file it changed is kept as it was, as .backup-1, .backup-2 and so on" ;;
    3) ok "the services are already set up so; nothing changed" ;;
    *) die "services: failed (see above). Run services again once that is put right" ;;
  esac
  services_left_out
  if [ "$rc" = 0 ] || ! loaded services; then
    say "to run it: $0 plists && $0 stop && $0 start"
    say "a chat's running turn is cut off by the stop. Each chat goes on with the new tools from its next message"
  fi
}

# `serve` runs itself again with a short list of variables and refuses to go on
# with any other, and the system may add one of its own. So before anything is
# written, a start with an empty environment must get as far as looking for its
# configuration, which is not there.
services_start_here() {
  local none="$SV/no-such-file.json" said
  if said="$(env -i "$BIN/mitzo-services" serve --config "$none" 2>&1)"; then
    die "services: mitzo-services started without a configuration; nothing was changed"
  fi
  case "$said" in
    *"$none"*) ;;
    *) die "services: mitzo-services does not start on this Mac; nothing was changed. It says: $said" ;;
  esac
}

# Another program on the services' port would keep them from starting at all,
# and `start` would only say so after a minute. Their own agent may have it:
# launchd's process is the one that listens, and not merely a loaded agent,
# which is also there while it fails again and again over the port.
services_port_free() {
  local trouble own pid name by=""
  trouble="$(port_trouble "$SERVICES_PORT")" || die "services: cannot check port $SERVICES_PORT; nothing was changed"
  [ -n "$trouble" ] || return 0
  own="$(job_pid services)"
  while read -r pid name; do
    [ -n "$pid" ] || continue
    if [ "$pid" = "$own" ]; then return 0; fi
    by="$by, $name (process $pid)"
  done <<<"$(port_listeners "$SERVICES_PORT")"
  die "services: 127.0.0.1:$SERVICES_PORT, which the services listen on, cannot be used: $trouble${by:+. On that port: ${by#, }}. Nothing was changed. Stop that program, or give it another port, then run services again"
}

# Why a program cannot listen on PORT of this machine, or nothing if it can. It
# is asked for as the services process does.
port_trouble() {
  python3 -c 'import os, socket, sys
s = socket.socket()
s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
try:
    s.bind(("127.0.0.1", int(sys.argv[1])))
except OSError as e:
    print(os.strerror(e.errno))' "$1"
}

# Each program of this user that listens on PORT: its process and its name.
port_listeners() {
  { PATH="$PATH:/usr/sbin" lsof -nP -iTCP:"$1" -sTCP:LISTEN -Fpc 2>/dev/null || true; } |
    awk '/^p/ { pid = substr($0, 2) } /^c/ { print pid, substr($0, 2) }'
}

# The process that launchd runs for a job, if it runs one.
job_pid() {
  { launchctl print "$(domain)/$(label "$1")" 2>/dev/null || true; } | awk '$1 == "pid" && $2 == "=" { print $3; exit }'
}

# Whether agents may read the web if the command does not say: as before, and
# at first yes.
web_choice() {
  local before="$SV/services.json"
  with_services || before="$before.off"
  [ -e "$before" ] || { echo on; return 0; }
  python3 -c 'import json,sys
print("on" if "web" in json.load(open(sys.argv[1]))["provider"] else "off")' "$before"
}

# Takes the services out of the kernel's and the gateway's configuration, and
# their agent out of launchd. Their own configuration, credentials and tables
# stay, for the next `services`. So does instructions_dir: a chat cannot be
# resumed without its text.
services_off() {
  local rc=0 f
  if ! with_services; then
    ok "the services are not set up; nothing changed"
    return 0
  fi
  services_config off || rc=$?
  case "$rc" in 0 | 3) ;; *) die "services: failed (see above). Run services --off again" ;; esac
  stop_job services
  f="$AGENTS/$(label services).plist"
  if [ -e "$f" ] && ours "$f"; then
    private_dir "$LAUNCHD"
    mv -f "$f" "$LAUNCHD/" || die "services: cannot move $f"
  fi
  mv -f "$SV/services.json" "$SV/services.json.off"
  ok "the services are off. Their configuration is kept as $SV/services.json.off"
  say "the kernel and the gateway keep it until restarted: $0 stop && $0 start"
}

# Writes the three files that the services are in: MODE is on or off, and the
# rest NAME=VALUE. Exits with 3 if they said so already. Nothing is replaced
# before mitzo-services has checked what it would run with.
services_config() {
  local mode="$1"
  shift
  python3 - "$mode" "services=$SV/services.json" "kerneld=$KD/kerneld.json" "gateway=$GW/gateway.json" \
    "program=$BIN/mitzo-services" "listen=127.0.0.1:$SERVICES_PORT" \
    "database=host=$PGRUN port=$PGPORT dbname=$DATABASE user=mitzo_services" \
    "feed=$GW/feed.sock" "kernel_socket=$KD/kernel.sock" "channel=$SV/channel.sock" \
    "channel_credential=$SECRETS/services-channel" "mitzo_credential=$SECRETS/provider-mitzo" \
    "web_credential=$SECRETS/provider-web" "web_setting=$SV/web.json" \
    "instructions=$INSTRUCTIONS" "$@" <<'PY'
import json, os, shutil, subprocess, sys

mode = sys.argv[1]
o = dict(a.split("=", 1) for a in sys.argv[2:])


def read(path):
    with open(path) as f:
        return json.load(f)


def write(path, config):
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w") as f:
        json.dump(config, f, indent=2)
        f.write("\n")


changed = []


def replace(path, config):
    """PATH says CONFIG, whole or not at all. Every earlier file is kept beside
    it, numbered, so the first is the one from before the services."""
    if os.path.exists(path):
        if read(path) == config:
            return
        number = 1
        while os.path.exists(f"{path}.backup-{number}"):
            number += 1
        shutil.copy2(path, f"{path}.backup-{number}")
    write(path + ".new", config)
    os.replace(path + ".new", path)
    changed.append(os.path.basename(path))


def group(config, name, wanted, **values):
    """A section that can be left out: kept as it was unless WANTED says."""
    if wanted == "off":
        config.pop(name, None)
    elif wanted:
        config[name] = {**config.get(name, {}), **values}


kerneld = read(o["kerneld"])
# The kernel reads two forms (crates/kerneld/src/session.rs): one `harness`, which
# cmd_kerneld writes, or the list `harnesses`, each entry with its kind.
launcher = kerneld["launcher"]
if "harnesses" in launcher:
    harness = next((h for h in launcher["harnesses"] if h["kind"] == "claude-code"), None)
else:
    harness = launcher.get("harness")
if harness is None:
    sys.exit("services: kerneld.json has no claude-code harness; nothing was changed")
gateway = read(o["gateway"])

if mode == "off":
    harness.pop("mitzo_tools", None)
    kerneld.pop("providers", None)
    gateway.pop("services", None)
else:
    # What was chosen before holds, also if the services were taken out since.
    before = [p for p in (o["services"], o["services"] + ".off") if os.path.exists(p)]
    services = read(before[0]) if before else {}
    provider = {
        **services.get("provider", {}),
        "kernel_socket": o["kernel_socket"],
        "credential_file": o["mitzo_credential"],
    }
    # Another provider is one more `group` here, with its credential made in
    # cmd_services. Its tools and its name in `providers` follow from that.
    group(provider, "web", o["web"], credential_file=o["web_credential"], setting_file=o["web_setting"])
    group(provider, "work_items", o["work"], url=o["work"], credential_file=o["work_credential"])
    channel = {"socket": o["channel"], "credential_file": o["channel_credential"]}
    services = {
        "services": [],
        **services,
        "listen": o["listen"],
        "database": o["database"],
        "feed_socket": o["feed"],
        "provider": provider,
        "gateway": channel,
    }
    group(services, "knowledge", o["knowledge"], publications=o["knowledge"], tree=o["tree"])
    # The gateway writes what a chat is told where the kernel looks for it. An
    # installation from before that has the directory in neither file.
    texts = harness.get("instructions_dir") or gateway.get("instructions_dir") or o["instructions"]
    harness.setdefault("instructions_dir", texts)
    if gateway.setdefault("instructions_dir", texts) != harness["instructions_dir"]:
        sys.exit("services: kerneld.json and gateway.json name different directories as instructions_dir; nothing was changed")

    candidate = o["services"] + ".candidate"
    write(candidate, services)
    program, config = o["program"], ["--config", candidate]
    if subprocess.run([program, "check", *config]).returncode != 0:
        sys.exit("services: mitzo-services does not take this configuration; nothing was changed")
    table = subprocess.run([program, "tools", *config], stdout=subprocess.PIPE)
    if table.returncode != 0:
        sys.exit("services: mitzo-services gave no tool table; nothing was changed")
    harness["mitzo_tools"] = json.loads(table.stdout)
    kerneld["providers"] = sorted({tool["provider"] for tool in harness["mitzo_tools"]})
    gateway["services"] = {**gateway.get("services", {}), **channel}
    replace(o["services"], services)

replace(o["kerneld"], kerneld)
replace(o["gateway"], gateway)
if not changed:
    sys.exit(3)
print("     changed: " + ", ".join(changed))
PY
}

# Says which groups of tools this installation has no configuration for.
services_left_out() {
  python3 - "$SV/services.json" "$0" <<'PY'
import json, sys
path, me = sys.argv[1:]
with open(path) as f:
    config = json.load(f)
provider = config["provider"]
for there, what, how in [
    ("knowledge" in config, "knowledge", f"to add it: {me} services --knowledge DIR --tree NAME"),
    ("web" in provider, "web pages", f"to add them: {me} services --web"),
    ("work_items" in provider, "work items", "today's app does not serve them yet; docs/install.md, step 7"),
]:
    if not there:
        print(f"left out: {what} ({how})")
PY
}

# --- push ---------------------------------------------------------------------

# Adds the APNs push section to an existing gateway.json, so the gateway can
# notify the phone's shell. The key file stays where the owner put it: only
# its path is recorded here, and its contents are never read, copied or
# printed. Running the command again with the same arguments changes
# nothing; when it does change the file, the old one is kept beside it as
# gateway.json.backup. The restart and the test notification are the owner's
# steps, printed, not run.
cmd_push() {
  local key team keyid topic="dev.mitzo.core" environment="development"
  key="${1:-}"
  [ -n "$key" ] || die "push: the APNs key file is the first argument: $0 push KEY_FILE --team-id ID --key-id ID"
  shift
  while [ $# -gt 0 ]; do
    case "$1" in
      --team-id)
        [ -n "${2:-}" ] || die "push: --team-id needs the team ID from the Apple developer account"
        team="$2"; shift 2 ;;
      --key-id)
        [ -n "${2:-}" ] || die "push: --key-id needs the key ID from the Apple developer account"
        keyid="$2"; shift 2 ;;
      --topic)
        [ -n "${2:-}" ] || die "push: --topic needs the app's bundle ID"
        topic="$2"; shift 2 ;;
      --environment)
        case "${2:-}" in
          development|production) environment="$2" ;;
          *) die "push: --environment is development or production, not ${2:-}" ;;
        esac
        shift 2 ;;
      *) die "push: unknown argument $1" ;;
    esac
  done
  [ -n "${team:-}" ] || die "push: --team-id is required (the team ID from the Apple developer account)"
  [ -n "${keyid:-}" ] || die "push: --key-id is required (the key ID from the Apple developer account)"
  # Ten capital letters and digits, as the gateway's apple_id checks them
  # (apns.rs): a malformed ID would pass here and stop the gateway at its
  # restart, the failure this command exists to prevent.
  [[ "$team" =~ ^[A-Z0-9]{10}$ ]] || die "push: --team-id is ten capital letters and digits, as Apple shows it"
  [[ "$keyid" =~ ^[A-Z0-9]{10}$ ]] || die "push: --key-id is ten capital letters and digits, as Apple shows it"
  check_root 1
  [ -e "$GW/gateway.json" ] || die "the gateway is not configured; run: $0 gateway"
  [ -f "$key" ] || die "push: no key file at $key"
  [ -r "$key" ] || die "push: $key is not readable"
  [ -s "$key" ] || die "push: $key is empty"
  # The gateway refuses a key readable by others (config's read_secret), so
  # the same is refused here, before a restart loads it and goes down.
  python3 -c 'import os,sys; sys.exit(0 if os.stat(sys.argv[1]).st_mode & 0o077 == 0 else 1)' "$key" ||
    die "push: $key is readable by others; make it the owner's alone (chmod 600)"
  # A bundle ID, as the gateway's is_topic checks it.
  [[ "$topic" =~ ^[A-Za-z0-9.-]+$ ]] && [[ "$topic" == *.* ]] && [ "${#topic}" -le 155 ] ||
    die "push: topic '$topic' is not a bundle ID such as dev.mitzo.core"
  # The merge: the same gateway.json with a push section, keeping every key
  # it already has. Nothing but the path ever leaves the key file. The
  # heredoc is not inside a command substitution: macOS's bash 3.2 does not
  # skip a heredoc body inside one. Status comes back as the exit code: 0
  # the file changed, 3 it already had this push section.
  rc=0
  python3 - "$GW/gateway.json" "$key" "$keyid" "$team" "$topic" "$environment" <<'PY' || rc=$?
import json, os, shutil, sys
path, key, key_id, team_id, topic, environment = sys.argv[1:]
key = os.path.abspath(key)
with open(path) as f:
    config = json.load(f)
push = {
    "apns": {
        "key_file": key,
        "key_id": key_id,
        "team_id": team_id,
        "topic": topic,
        "environment": environment,
    }
}
if config.get("push") == push:
    sys.exit(3)
# The old file is kept; the new one appears whole or not at all, and stays
# the owner's alone, like the file it replaces.
shutil.copy2(path, path + ".backup")
tmp = path + ".new"
fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
with os.fdopen(fd, "w") as f:
    json.dump({**config, "push": push}, f, indent=2)
    f.write("\n")
os.replace(tmp, path)
PY
  case "$rc" in
    0)
      ok "gateway.json: push to $topic ($environment); the old file is kept at $GW/gateway.json.backup"
      say "restart the gateway to serve it: $0 restart gateway"
      say "then send the phone one test notification: $BIN/mitzo-gateway push-test --config $GW/gateway.json" ;;
    3)
      ok "gateway.json already has this push configuration; nothing changed" ;;
    *)
      die "push: merging gateway.json failed (exit $rc); the file is left as it was" ;;
  esac
}

# --- launchd -----------------------------------------------------------------

plist() {
  local out="$1" label="$2" log="$3"
  shift 3
  python3 - "$out" "$label" "$log" "$@" <<'PY'
import plistlib, sys
out, label, log, *argv = sys.argv[1:]
with open(out, "wb") as f:
    plistlib.dump(
        {
            "Label": label,
            "ProgramArguments": argv,
            "RunAtLoad": True,
            "KeepAlive": True,
            "ThrottleInterval": 10,
            "ProcessType": "Interactive",
            "Umask": 63,
            "StandardOutPath": log,
            "StandardErrorPath": log,
            "EnvironmentVariables": {"LANG": "C", "LC_ALL": "C"},
        },
        f,
    )
PY
}

# An agent file is this installation's when it runs a program from the root.
ours() { grep -q "<string>$ROOT/" "$1" 2>/dev/null; }

cmd_plists() {
  check_root 1
  need mitzo-kerneld
  need mitzo-gateway
  [ -e "$PGDATA_DIR/PG_VERSION" ] || die "no PostgreSQL cluster; run: $0 postgres"
  [ -e "$KD/kerneld.json" ] || die "the kernel is not configured; run: $0 kerneld"
  [ -e "$GW/gateway.json" ] || die "the gateway is not configured; run: $0 gateway"
  local pgbin j src dest names=""
  pgbin="$(pg_bin)" || exit 1
  private_dir "$LAUNCHD"
  # postgres is the keg's stable path, so a Homebrew update of 17.x is picked
  # up on the next restart.
  plist "$LAUNCHD/$(label postgres).plist" "$(label postgres)" "$PG/postgres.log" \
    "$pgbin/postgres" -D "$PGDATA_DIR"
  plist "$LAUNCHD/$(label kerneld).plist" "$(label kerneld)" "$KD/kerneld.log" \
    "$BIN/mitzo-kerneld" serve --data-dir "$KD"
  plist "$LAUNCHD/$(label gateway).plist" "$(label gateway)" "$GW/gateway.log" \
    "$BIN/mitzo-gateway" serve --config "$GW/gateway.json"
  if with_services; then
    need mitzo-services
    plist "$LAUNCHD/$(label services).plist" "$(label services)" "$SV/services.log" \
      "$BIN/mitzo-services" serve --config "$SV/services.json"
  fi
  for j in $(installed_jobs); do
    plutil -lint "$LAUNCHD/$(label "$j").plist" >/dev/null || die "plists: $(label "$j").plist does not lint"
  done
  mkdir -p "$AGENTS"
  for j in $(installed_jobs); do
    src="$LAUNCHD/$(label "$j").plist"
    dest="$AGENTS/$(label "$j").plist"
    if [ -e "$dest" ] && ! ours "$dest"; then
      die "$dest exists and does not run from $ROOT; it is not this installation's, so it is left alone"
    fi
    replace_file "$src" "$dest" 0644
    names="$names${names:+, }$(label "$j")"
  done
  ok "launchd agents $names in $AGENTS"
}

domain() { printf 'gui/%s\n' "$(id -u)"; }

loaded() { launchctl print "$(domain)/$(label "$1")" >/dev/null 2>&1; }

# Waits up to 60 s for CHECK to pass, or for the job to show why not.
wait_for() {
  local what="$1" log="$2" i
  shift 2
  for i in $(seq 1 120); do
    if "$@"; then return 0; fi
    sleep 0.5
  done
  die "$what did not come up in 60s; its log: $log
$(tail -5 "$log" 2>/dev/null)"
}

kernel_listening() {
  python3 -c 'import socket,sys; s=socket.socket(socket.AF_UNIX); s.connect(sys.argv[1])' \
    "$KD/kernel.sock" 2>/dev/null
}

# The gateway answers over TLS with a certificate from the local CA. Signed
# out, /api/me is 401: that is the expected answer.
gateway_answers() {
  local name ip code
  name="$(sed -n 's/^name=//p' "$TLS/for")"
  ip="$(sed -n 's/^ip=//p' "$TLS/for")"
  code="$(curl -sS -o /dev/null -w '%{http_code}' --max-time 5 --cacert "$TLS/ca.crt" \
    --resolve "$name:$GATEWAY_PORT:$ip" "https://$name:$GATEWAY_PORT/api/me" 2>/dev/null)" || return 1
  [ "$code" = 401 ]
}

# What keeps the services process from doing its work, if anything: it does
# not answer, or its store, the gateway's channel or a provider has failed.
services_trouble() {
  local said
  said="$(curl -sS --noproxy '*' --max-time 5 "http://127.0.0.1:$SERVICES_PORT/health" 2>&1)" ||
    { printf '%s\n' "$said"; return 0; }
  printf '%s' "$said" | python3 -c 'import json,sys
h = json.load(sys.stdin)
bad = [] if h["ok"] else ["its store does not answer"]
g = h["gateway"]
if not (g["connected"] and g["exchanged"]):
    bad.append("the gateway is not connected: " + (g["last_error"] or "not yet"))
bad += [s["name"] + ": " + (s["last_error"] or "not running")
        for s in h["services"] if s["last_error"] or not s["running"]]
if bad:
    print("; ".join(bad))' 2>&1 || true
}

services_work() { [ -z "$(services_trouble)" ]; }

bootstrap() {
  local j="$1"
  [ -e "$AGENTS/$(label "$j").plist" ] || die "no agent file for $(label "$j"); run: $0 plists"
  if loaded "$j"; then
    ok "$(label "$j") already loaded"
  else
    launchctl bootstrap "$(domain)" "$AGENTS/$(label "$j").plist" || die "launchctl bootstrap $(label "$j") failed"
    ok "$(label "$j") loaded"
  fi
}

# Unloads a job and waits until it is gone: launchd answers before the process
# has ended, and a start in between would take it for a loaded one.
stop_job() {
  local j="$1" i
  if ! loaded "$j"; then return 0; fi
  launchctl bootout "$(domain)/$(label "$j")" ||
    say "launchctl bootout $(label "$j") exited $?; waiting for it to end"
  for i in $(seq 1 120); do
    if ! loaded "$j"; then
      ok "$(label "$j") stopped"
      return 0
    fi
    sleep 0.5
  done
  die "$(label "$j") is still loaded after 60s"
}

cmd_start() {
  check_root 1
  # Resolved once here, not in each wait's subshell.
  PGBIN="$(pg_bin)" || exit 1
  bootstrap postgres
  wait_for "PostgreSQL" "$PG/postgres.log" pg_ready
  ok "PostgreSQL accepts connections on $PGRUN"
  provision_database
  bootstrap kerneld
  wait_for "mitzo-kerneld" "$KD/kerneld.log" kernel_listening
  ok "mitzo-kerneld listens on $KD/kernel.sock"
  bootstrap gateway
  wait_for "mitzo-gateway" "$GW/gateway.log" gateway_answers
  ok "mitzo-gateway answers at $(phone_url)"
  # Last: while it is down, chats work without its tools.
  if with_services; then
    provision_services
    bootstrap services
    wait_for "mitzo-services" "$SV/services.log" services_work
    ok "mitzo-services works, connected to the database, the kernel and the gateway"
  fi
}

cmd_stop() {
  check_root 1
  local j
  for j in services gateway kerneld postgres; do
    if loaded "$j"; then
      stop_job "$j"
    elif [ "$j" != services ] || with_services; then
      ok "$(label "$j") was not loaded"
    fi
  done
  say "stopping the kernel stops no session's record: they resume from the log on the next start"
}

cmd_restart() {
  check_root 1
  local which j
  which="$(installed_jobs)"
  if [ -n "${1:-}" ]; then
    case "$1" in postgres | kerneld | gateway | services) which="$1" ;; *) die "restart: JOB is postgres, kerneld, gateway or services" ;; esac
  fi
  for j in $which; do
    loaded "$j" || die "$(label "$j") is not loaded; run: $0 start"
    launchctl kickstart -k "$(domain)/$(label "$j")" || die "kickstart $(label "$j") failed"
    ok "$(label "$j") restarted"
  done
}

phone_url() {
  printf 'https://%s:%s/\n' "$(sed -n 's/^name=//p' "$TLS/for")" "$GATEWAY_PORT"
}

cmd_status() {
  check_root 1
  PGBIN="$(pg_bin)" || exit 1
  local j rc=0 trouble
  say "revision $(cat "$ROOT/REVISION" 2>/dev/null || echo '?')"
  for j in $(installed_jobs); do
    if loaded "$j"; then ok "$(label "$j") loaded"; else say "DOWN $(label "$j") is not loaded"; rc=1; fi
  done
  if pg_ready; then ok "PostgreSQL accepts connections"; else say "DOWN PostgreSQL (log: $PG/postgres.log)"; rc=1; fi
  if kernel_listening; then ok "mitzo-kerneld listens"; else say "DOWN mitzo-kerneld (log: $KD/kerneld.log)"; rc=1; fi
  if gateway_answers; then ok "mitzo-gateway answers at $(phone_url)"; else say "DOWN mitzo-gateway (log: $GW/gateway.log)"; rc=1; fi
  if with_services; then
    trouble="$(services_trouble)"
    if [ -z "$trouble" ]; then ok "mitzo-services works"; else say "DOWN mitzo-services: $trouble (log: $SV/services.log)"; rc=1; fi
    "$BIN/mitzo-services" check --config "$SV/services.json" || rc=1
    services_left_out
  else
    say "agents have no tools of Mitzo's; to give them some: $0 services"
  fi
  if [ -e "$TLS/gateway.crt" ]; then
    say "gateway certificate $(openssl x509 -in "$TLS/gateway.crt" -noout -enddate)"
  fi
  return "$rc"
}

# --- uninstall ---------------------------------------------------------------

# Moves the root and this installation's agent files to the Trash,
# recoverable. Nothing is deleted.
cmd_uninstall() {
  check_root 1
  local j f trash
  for j in "${ALL_JOBS[@]}"; do
    if loaded "$j"; then
      die "$(label "$j") is loaded; first run: $0 stop"
    fi
  done
  [ -d "$HOME/.Trash" ] || die "$HOME/.Trash does not exist"
  trash="$HOME/.Trash/mitzo-app-$(date +%Y%m%d-%H%M%S)"
  [ ! -e "$trash" ] || die "$trash exists; try again in a second"
  mkdir "$trash"
  for j in "${ALL_JOBS[@]}"; do
    f="$AGENTS/$(label "$j").plist"
    if [ -e "$f" ]; then
      if ours "$f"; then
        mv "$f" "$trash/" || die "uninstall: cannot move $f; nothing else was moved"
        ok "moved $f to $trash"
      else
        say "left $f: it does not run from $ROOT"
      fi
    fi
  done
  mv "$ROOT" "$trash/mitzo-app" || die "uninstall: cannot move $ROOT to $trash"
  ok "moved $ROOT (binaries, database, kernel log, certificates) to $trash/mitzo-app"
  say "on the phone, remove the 'Mitzo app local CA' profile in Settings > General > VPN & Device Management"
}

main() {
  [ $# -ge 1 ] || die "usage: $0 SUBCOMMAND [ARGS] (see the header)"
  local sub="$1"
  shift
  refuse_overrides
  case "$sub" in
    install) cmd_install ;;
    postgres) cmd_postgres ;;
    kerneld) cmd_kerneld "$@" ;;
    tls) cmd_tls "$@" ;;
    gateway) cmd_gateway "$@" ;;
    services) cmd_services "$@" ;;
    push) cmd_push "$@" ;;
    enrol) cmd_enrol "$@" ;;
    plists) cmd_plists ;;
    start) cmd_start ;;
    stop) cmd_stop ;;
    restart) cmd_restart "$@" ;;
    status) cmd_status ;;
    uninstall) cmd_uninstall ;;
    *) die "unknown subcommand $sub" ;;
  esac
}

# Sourced by the tests for its functions; run as a command otherwise.
if [ "${BASH_SOURCE[0]}" = "$0" ]; then
  main "$@"
fi
