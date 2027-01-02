#!/usr/bin/env bash
# The maintenance shadow run on one Mac: install, configure and check the
# kernel daemon, the gateway and the maintenance client, side by side with
# the existing scheduled job. See docs/shadow-run.md, which is the runbook.
#
#   shadow-run.sh install                    build from this checkout, install to ~/.mitzo-core/bin
#   shadow-run.sh kerneld [--fake]           data dir, kerneld.json, caller credentials
#   shadow-run.sh enrol LABEL [--kind KIND]  the model account: asks you for its value
#   shadow-run.sh open --account LABEL       open the maintenance session (kerneld running)
#   shadow-run.sh gateway                    database, gateway.json with the service feed
#   shadow-run.sh maintenance                the maintenance client's configuration
#   shadow-run.sh check                      check every credential and configuration
#   shadow-run.sh plists                     write launchd definitions (never loads them)
#   shadow-run.sh mgmt --source-root R --state-dir S [--git-repo G]
#                                            a copied state dir and a scratch worktree
#   shadow-run.sh dry-run [--keep]           all of it with mitzo-fake-claude, then tidy up
#   shadow-run.sh uninstall                  move the shadow root to the Trash
#
# Every subcommand takes --name NAME (default: live; dry-run's default: dry).
# Everything it writes is in its shadow root, ~/.mitzo-shadow/NAME, and its
# database, mitzo_shadow_NAME. Both are fixed by the name, never taken from
# the environment. Nothing here deletes a file tree: uninstall moves the root
# to ~/.Trash and prints the commands for the database and the Git branch. It
# loads no launchd job and calls no model. `enrol` passes the value you paste
# to the kernel, which keeps it; nothing here shows or writes it.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO="$(cd "$HERE/../.." && pwd)"
PREFIX="$HOME/.mitzo-core"
BIN="$PREFIX/bin"
PARENT="$HOME/.mitzo-shadow"
MARKER=".mitzo-shadow-root"
MODEL="claude-haiku-5-5"
CLAUDE_VERSION="2.1.322"
SERVICE="maintenance"
SHADOW_BRANCH="memory/shadow-run"
PACKAGES=(mitzo-kerneld mitzo-gateway mitzo-maintenance mitzo-containment mitzo-claude-adapter)
BINARIES=(mitzo-kerneld mitzo-gateway mitzo-maintenance mitzo-containment-gate mitzo-fake-claude)

say() { printf '%s\n' "$*"; }
die() { printf 'shadow-run: %s\n' "$*" >&2; exit 1; }
ok() { printf 'ok   %s\n' "$*"; }

# The settings an earlier version read from the environment. They are fixed
# now; one still set is a mistake to stop on, not to ignore.
refuse_overrides() {
  local v
  for v in MITZO_SHADOW_ROOT MITZO_DATABASE MITZO_PREFIX; do
    if [ -n "${!v+x}" ]; then
      die "$v is set; the shadow root, database and prefix are fixed by --name. Unset it."
    fi
  done
}

# Everything follows from the name.
select_name() {
  NAME="$1"
  [[ "$NAME" =~ ^[a-z][a-z0-9_]{0,15}$ ]] || die "--name must match [a-z][a-z0-9_]{0,15}"
  ROOT="$PARENT/$NAME"
  DATABASE="mitzo_shadow_$NAME"
  if [ "$NAME" = live ]; then LISTEN="127.0.0.1:8743"; else LISTEN="127.0.0.1:8744"; fi
  KD="$ROOT/kerneld"
  LAUNCHER="$ROOT/launcher"
  SECRETS="$ROOT/secrets"
  GW="$ROOT/gateway"
  MAINT="$ROOT/maintenance"
  EXCHANGE="$MAINT/exchange"
  LOG="$ROOT/setup.log"
}

# A socket path is bounded (about 104 bytes).
check_socket_path() {
  local sock="$KD/kernel.sock"
  [ "${#sock}" -lt 100 ] || die "the home directory is too long for a Unix socket path: $sock"
}

# A root that may be written to or moved away: under the fixed parent, not
# the home directory, / or any parent of the home directory, and (unless it
# is being created) marked by this script with this name.
check_root() {
  local root="$1" expect_marker="$2"
  case "$root" in
    "$PARENT"/?*) ;;
    *) die "refusing $root: a shadow root is a directory under $PARENT" ;;
  esac
  local home_real root_real
  home_real="$(cd "$HOME" && pwd -P)"
  if [ -e "$root" ]; then
    root_real="$(cd "$root" && pwd -P)"
    case "$home_real/" in
      "$root_real"/*) die "refusing $root: it is the home directory or one of its parents" ;;
    esac
    [ "$root_real" != / ] || die "refusing /"
    if [ "$expect_marker" = 1 ]; then
      grep -qx "name=$NAME" "$root/$MARKER" 2>/dev/null ||
        die "refusing $root: it has no $MARKER for the name $NAME, so this script did not make it"
    fi
  elif [ "$expect_marker" = 1 ]; then
    die "$root does not exist"
  fi
}

# The marker's database, checked: only ever a mitzo_shadow_* database.
marked_database() {
  local db
  db="$(sed -n 's/^database=//p' "$ROOT/$MARKER")"
  [[ "$db" =~ ^mitzo_shadow_[a-z][a-z0-9_]{0,15}$ ]] ||
    die "refusing: $ROOT/$MARKER names the database '$db', not a mitzo_shadow_* one"
  printf '%s\n' "$db"
}

# Creates the root and its marker, once.
init_root() {
  check_root "$ROOT" 0
  mkdir -p "$PARENT"
  chmod 700 "$PARENT"
  if [ ! -e "$ROOT" ]; then
    mkdir -m 700 "$ROOT"
    printf 'mitzo-shadow-root v1\nname=%s\ndatabase=%s\n' "$NAME" "$DATABASE" >"$ROOT/$MARKER"
  fi
  check_root "$ROOT" 1
}

# A new private file, written from standard input; never echoed.
secret_file() {
  local path="$1"
  (umask 077 && cat >"$path")
  [ -s "$path" ] || die "$path is empty"
}

private_dir() {
  mkdir -p "$1"
  chmod 700 "$1"
}

need() { [ -x "$BIN/$1" ] || die "$BIN/$1 is not installed; run: $0 install"; }

owner() {
  python3 "$HERE/kernel_owner.py" --socket "$KD/kernel.sock" \
    --credential-file "$SECRETS/cli-owner" "$@"
}

# The maintenance service's authentication at SOCKET with its CREDENTIAL.
service_whoami() {
  python3 "$HERE/kernel_owner.py" --socket "$1" --credential-file "$2" \
    --caller "service:$SERVICE" whoami >/dev/null
}

cmd_install() {
  command -v cargo >/dev/null || die "cargo is not on PATH (rustup installs the pinned toolchain)"
  say "Building ${PACKAGES[*]} (release, --locked) from $(git -C "$REPO" rev-parse --short HEAD)"
  local args=() p b target
  for p in "${PACKAGES[@]}"; do args+=(-p "$p"); done
  (cd "$REPO" && cargo build --release --locked "${args[@]}")
  target="$(cd "$REPO" && cargo metadata --format-version 1 --no-deps |
    python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')" ||
    die "install: cargo metadata failed"
  mkdir -p "$BIN"
  for b in "${BINARIES[@]}"; do
    install -m 0755 "$target/release/$b" "$BIN/$b"
  done
  git -C "$REPO" rev-parse HEAD >"$PREFIX/REVISION"
  ok "installed ${BINARIES[*]} to $BIN at $(cat "$PREFIX/REVISION")"
}

# The real Claude Code: the native binary at the pinned version.
real_claude() {
  local c="${CLAUDE_BIN:-$(command -v claude || true)}" v
  [ -n "$c" ] || die "claude is not on PATH; set CLAUDE_BIN to Claude Code $CLAUDE_VERSION"
  c="$(python3 -c 'import os,sys; print(os.path.realpath(sys.argv[1]))' "$c")"
  if [ "$(head -c 2 "$c")" = '#!' ]; then
    die "$c is a script; the harness must be Claude Code's native binary (set CLAUDE_BIN)"
  fi
  v="$("$c" --version 2>/dev/null | head -1)"
  case "$v" in
    "$CLAUDE_VERSION"*) ;;
    *) die "$c is version '$v'; the kernel's adapter and relay policy are pinned to $CLAUDE_VERSION" ;;
  esac
  printf '%s\n' "$c"
}

cmd_kerneld() {
  local fake=0
  [ "${1:-}" = "--fake" ] && fake=1
  need mitzo-kerneld
  need mitzo-containment-gate
  check_socket_path
  init_root
  [ -e "$KD/kerneld.json" ] && die "$KD/kerneld.json exists; run uninstall first to start again"
  private_dir "$KD"
  private_dir "$SECRETS"
  mkdir -p "$LAUNCHER"
  local harness base_url digest
  if [ "$fake" = 1 ]; then
    need mitzo-fake-claude
    harness="$BIN/mitzo-fake-claude"
    # Never reached: the fake answers by itself. Nothing listens on port 9.
    base_url="https://localhost:9"
  else
    harness="$(real_claude)" || exit 1
    base_url="https://api.anthropic.com"
  fi
  digest="sha256:$(shasum -a 256 "$harness" | cut -d' ' -f1)" || die "kerneld: cannot hash $harness"
  [[ "$digest" =~ ^sha256:[0-9a-f]{64}$ ]] || die "kerneld: no digest for $harness"
  python3 - "$KD/kerneld.json" "$LAUNCHER" "$BIN/mitzo-containment-gate" "$harness" \
    "$digest" "$MODEL" "$base_url" "$SERVICE" <<'PY'
import json, sys
out, root, gate, harness, digest, model, base_url, service = sys.argv[1:]
config = {
    "owner": "owner",
    "capacity": 268435456,
    "services": [service],
    "launcher": {
        "root": root,
        "gate": gate,
        "harness": {
            "program": harness,
            "digest": digest,
            # The only model this installation's manifest lists.
            "model": model,
            "exec_roots": ["/bin", "/usr/bin"],
            # Read the request, write the reply: nothing else.
            "tools": ["read", "write"],
        },
        "relay": {"base_url": base_url},
    },
}
with open(out, "w") as f:
    json.dump(config, f, indent=2)
    f.write("\n")
PY
  # Caller credentials: printed once by the daemon's own command, kept only
  # in files the owner alone can read. The secret is the second line; the
  # command's own messages go to the setup log.
  local pair caller file
  for pair in "owner:gateway-owner" "owner:cli-owner" "service:$SERVICE:$SERVICE-kernel"; do
    caller="${pair%:*}"
    file="${pair##*:}"
    "$BIN/mitzo-kerneld" credential add "$caller" --data-dir "$KD" 2>>"$LOG" |
      sed -n 2p | secret_file "$SECRETS/$file" ||
      die "credential add $caller failed: $(tail -3 "$LOG")"
  done
  # The feed credential is the gateway's, not the kernel's: a random value.
  python3 -c 'import secrets; print(secrets.token_hex(32))' | secret_file "$SECRETS/$SERVICE-feed"
  ok "kerneld data dir $KD (harness $harness, model $MODEL, service $SERVICE)"
  "$BIN/mitzo-kerneld" credential list --data-dir "$KD"
}

# A value pasted at the terminal, on standard output, and not shown. A narrow
# window can cut a long token into lines, which are copied as such: reading
# goes on until an empty line, and joins them. Echo is off for all of it, not
# line by line.
read_pasted() (
  saved="$(stty -g 2>/dev/null || true)"
  if [ -n "$saved" ]; then
    trap 'stty "$saved"' EXIT
    trap 'exit 130' INT TERM
    stty -echo
  fi
  all=""
  while read -r line || [ -n "$line" ]; do
    line="${line%$'\r'}"
    [ -n "$line" ] || break
    all="$all$line"
  done
  printf '%s' "$all"
)

at_terminal() { [ -t 0 ]; }

# Enrols the model account, or gives the one that is there a new value.
cmd_enrol() {
  local account="${1:-}" kind="" value accounts line there_kind="" id=""
  shift || true
  while [ $# -gt 0 ]; do
    case "$1" in
      --kind) kind="${2:-}"; shift 2 || die "--kind needs a value" ;;
      *) die "enrol: unknown argument $1" ;;
    esac
  done
  [[ "$account" =~ ^[A-Za-z0-9_][A-Za-z0-9._-]{0,63}$ ]] || die "enrol needs a LABEL, for example personal-claude"
  need mitzo-kerneld
  check_root "$ROOT" 1
  [ -e "$KD/kerneld.json" ] || die "the kernel is not configured; run: $0 kerneld"
  at_terminal || die "enrol reads the value from the terminal; run it in a Terminal window"
  accounts="$("$BIN/mitzo-kerneld" account list --data-dir "$KD")" || die "enrol: cannot list the accounts"
  # LABEL, kind, state and credential ID, or LABEL and why it is unreadable.
  line="$(printf '%s\n' "$accounts" | awk -F '\t' -v label="$account" '($1 "") == (label "")')"
  if [ -n "$line" ]; then
    there_kind="$(printf '%s\n' "$line" | cut -f 2)"
    id="$(printf '%s\n' "$line" | cut -f 4)"
    case "$there_kind" in unreadable:*) die "enrol: $account is there, and is $there_kind. Nothing was changed; enrol the value under another label" ;; esac
    [ -n "$id" ] || die "enrol: the installed kernel does not say which credential $account holds; build and install it again (step 1)"
    [ "${kind:-$there_kind}" = "$there_kind" ] ||
      die "enrol: $account is there, of the kind $there_kind, and an account keeps its kind; enrol the $kind value under another label"
    printf '%s is there: this replaces its value, and nothing changes if you leave it empty.\n' "$account" >&2
  fi
  kind="${there_kind:-${kind:-anthropic-oauth}}"
  printf 'Paste the %s value for %s (not shown), then press Return twice: ' "$kind" "$account" >&2
  value="$(read_pasted)"
  printf '\n' >&2
  [ -n "$value" ] || die "enrol: no value"
  say "read ${#value} characters"
  if [ -n "$id" ]; then
    printf '%s\n' "$value" | "$BIN/mitzo-kerneld" account replace "$account" --credential "$id" --data-dir "$KD"
  else
    printf '%s\n' "$value" | "$BIN/mitzo-kerneld" account enrol "$account" --kind "$kind" \
      --models "$MODEL" --data-dir "$KD"
  fi
  value=""
}

cmd_open() {
  local account="" sid
  while [ $# -gt 0 ]; do
    case "$1" in
      --account) account="$2"; shift 2 ;;
      *) die "open: unknown argument $1" ;;
    esac
  done
  [ -n "$account" ] || die "open needs --account LABEL (the enrolled model account)"
  check_root "$ROOT" 1
  [ -e "$MAINT/session" ] && die "a session is already recorded in $MAINT/session"
  private_dir "$MAINT"
  private_dir "$EXCHANGE"
  owner self-test >/dev/null || die "the kernel's self-test did not pass (see $KD/kerneld.log)"
  ok "self-test passed"
  sid="$(owner open --account "$account" --model "$MODEL" --write-root "$EXCHANGE" --serve "$SERVICE")" ||
    die "the open was refused"
  # Kept until the session is open, so a dry run can close it either way.
  printf '%s\n' "$sid" >"$MAINT/session.opening"
  owner wait-open "$sid" >/dev/null ||
    die "session $sid did not open (above: why). It stays stopped in the log; fix the cause and run open again."
  mv "$MAINT/session.opening" "$MAINT/session"
  ok "session $sid open: Agent mode, write root $EXCHANGE, $SERVICE may deliver"
}

session_id() {
  [ -s "$MAINT/session" ] || die "no session recorded; run: $0 open --account LABEL"
  cat "$MAINT/session"
}

# postgresql@17 is keg-only: its tools are not linked onto PATH.
postgres_path() {
  if ! command -v psql >/dev/null; then
    local keg
    keg="$(brew --prefix postgresql@17 2>/dev/null || true)"
    [ -x "$keg/bin/psql" ] || die "psql not found: brew install postgresql@17"
    PATH="$keg/bin:$PATH"
  fi
}

cmd_gateway() {
  need mitzo-gateway
  check_root "$ROOT" 1
  local sid db hash pgsock
  sid="$(session_id)" || exit 1
  db="$(marked_database)" || exit 1
  postgres_path
  pg_isready -q || die "PostgreSQL is not accepting connections: brew services start postgresql@17"
  [ -e "$GW/gateway.json" ] && die "$GW/gateway.json exists"
  private_dir "$GW"
  if ! psql -d postgres -tAc "SELECT 1 FROM pg_database WHERE datname = '$db'" | grep -qx 1; then
    createdb "$db"
  fi
  psql -v ON_ERROR_STOP=1 -q -d "$db" <<'SQL'
DO $$ BEGIN
  IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'mitzo_gateway') THEN
    CREATE ROLE mitzo_gateway LOGIN;
  END IF;
END $$;
CREATE SCHEMA IF NOT EXISTS gateway AUTHORIZATION mitzo_gateway;
SQL
  ok "database $db: role mitzo_gateway, schema gateway"
  if [ -n "${DRY_PASS:-}" ]; then
    hash="$("$BIN/mitzo-gateway" passphrase <"$DRY_PASS" 2>>"$LOG")" || die "gateway: passphrase failed"
  else
    hash="$("$BIN/mitzo-gateway" passphrase)" || die "gateway: passphrase failed"
  fi
  [ -n "$hash" ] || die "gateway: no passphrase hash"
  pgsock="$(psql -d postgres -tAc 'SHOW unix_socket_directories' | cut -d, -f1)" ||
    die "gateway: cannot read PostgreSQL's socket directory"
  python3 - "$GW/gateway.json" "$LISTEN" "$KD/kernel.sock" "$SECRETS/gateway-owner" \
    "host=$pgsock dbname=$db user=mitzo_gateway" "$hash" "$GW/feed.sock" "$SERVICE" \
    "$SECRETS/$SERVICE-feed" "$sid" <<'PY'
import json, os, sys
out, listen, ksock, kcred, database, phash, fsock, service, fcred, sid = sys.argv[1:]
config = {
    "listen": listen,
    "kernel_socket": ksock,
    "kernel_credential_file": kcred,
    "database": database,
    "passphrase_hash": phash,
    "login_hours": 24,
    "service_feed": {
        "socket": fsock,
        "services": [{"name": service, "credential_file": fcred, "sessions": [sid]}],
    },
}
fd = os.open(out, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
with os.fdopen(fd, "w") as f:
    json.dump(config, f, indent=2)
    f.write("\n")
PY
  ok "gateway.json: listen $LISTEN, service feed for session $sid"
}

cmd_maintenance() {
  need mitzo-maintenance
  check_root "$ROOT" 1
  local sid
  sid="$(session_id)" || exit 1
  private_dir "$MAINT/state"
  [ -e "$MAINT/maintenance.json" ] && die "$MAINT/maintenance.json exists"
  python3 - "$MAINT/maintenance.json" "$KD/kernel.sock" "$GW/feed.sock" "$SERVICE" \
    "$SECRETS/$SERVICE-kernel" "$SECRETS/$SERVICE-feed" "$sid" "$MODEL" \
    "$(cd "$EXCHANGE" && pwd -P)" "$MAINT/state" <<'PY'
import json, os, sys
out, ksock, fsock, service, kcred, fcred, sid, model, exchange, state = sys.argv[1:]
config = {
    "kernel_socket": ksock,
    "feed_socket": fsock,
    "service": service,
    "kernel_credential_file": kcred,
    "feed_credential_file": fcred,
    "session": sid,
    "model": model,
    "exchange": exchange,
    "state_dir": state,
}
fd = os.open(out, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
with os.fdopen(fd, "w") as f:
    json.dump(config, f, indent=2)
    f.write("\n")
PY
  ok "maintenance client config $MAINT/maintenance.json (session $sid, model $MODEL)"
}

# Checks that prove the path up to the first turn and send nothing. Each
# failure stops the script with its stage.
cmd_check() {
  check_root "$ROOT" 1
  local sid err rc=0
  sid="$(session_id)" || exit 1
  owner self-test >/dev/null || die "check: the kernel's self-test did not pass"
  ok "kernel self-test passed"
  owner status "$sid" || die "check: the owner cannot read session $sid"
  ok "owner reads session $sid"
  service_whoami "$KD/kernel.sock" "$SECRETS/$SERVICE-kernel" ||
    die "check: service:$SERVICE is refused at the kernel"
  ok "service:$SERVICE authenticates at the kernel"
  service_whoami "$GW/feed.sock" "$SECRETS/$SERVICE-feed" ||
    die "check: service:$SERVICE is refused at the gateway's feed"
  ok "service:$SERVICE authenticates at the gateway's feed"
  # A step that names another model is refused after the configuration is
  # loaded and before anything is sent: exit 2, code model_mismatch.
  err="$("$BIN/mitzo-maintenance" step --config "$MAINT/maintenance.json" \
    --model not-the-session-model </dev/null 2>&1 >/dev/null)" || rc=$?
  case "$rc:$err" in
    2:*model_mismatch*) ok "maintenance client configuration loads (nothing sent)" ;;
    *) die "check: maintenance client: exit $rc: $err" ;;
  esac
}

plist() {
  local label="$1" out="$2" log="$3"
  shift 3
  python3 - "$label" "$out" "$log" "$@" <<'PY'
import plistlib, sys
label, out, log, *argv = sys.argv[1:]
with open(out, "wb") as f:
    plistlib.dump(
        {
            "Label": label,
            "ProgramArguments": argv,
            "RunAtLoad": True,
            "KeepAlive": True,
            "ThrottleInterval": 5,
            "ProcessType": "Interactive",
            "Umask": 63,
            "StandardErrorPath": log,
        },
        f,
    )
PY
}

cmd_plists() {
  check_root "$ROOT" 1
  local out="$ROOT/launchd" l
  mkdir -p "$out"
  plist dev.mitzo.kerneld "$out/dev.mitzo.kerneld.plist" "$KD/kerneld.log" \
    "$BIN/mitzo-kerneld" serve --data-dir "$KD"
  plist dev.mitzo.gateway "$out/dev.mitzo.gateway.plist" "$GW/gateway.log" \
    "$BIN/mitzo-gateway" serve --config "$GW/gateway.json"
  plutil -lint "$out/dev.mitzo.kerneld.plist" "$out/dev.mitzo.gateway.plist" ||
    die "plists: the launchd definitions do not lint"
  ok "launchd definitions in $out (not loaded). To load them yourself:"
  for l in kerneld gateway; do
    say "  launchctl bootstrap gui/$(id -u) $out/dev.mitzo.$l.plist"
  done
}

# shell-quoted `export NAME=value`.
export_line() { printf 'export %s=%q\n' "$1" "$2"; }

cmd_mgmt() {
  local src="" state="" repo="" d f sid
  while [ $# -gt 0 ]; do
    case "$1" in
      --source-root) src="$2"; shift 2 ;;
      --state-dir) state="$2"; shift 2 ;;
      --git-repo) repo="$2"; shift 2 ;;
      *) die "mgmt: unknown argument $1" ;;
    esac
  done
  repo="${repo:-$src}"
  [ -d "$src" ] || die "--source-root must be the job's source root"
  git -C "$repo" rev-parse --git-dir >/dev/null 2>&1 ||
    die "--git-repo (default: --source-root) must be a Git checkout of the job's repository"
  [ -d "$state" ] || die "--state-dir must be the job's existing state directory"
  if git -C "$repo" show-ref --verify --quiet "refs/heads/$SHADOW_BRANCH"; then
    die "branch $SHADOW_BRANCH exists in $repo (an earlier shadow run's): git -C $repo branch -D $SHADOW_BRANCH"
  fi
  init_root
  local dst="$ROOT/mgmt"
  [ -e "$dst" ] && die "$dst exists"
  private_dir "$dst"
  # A copy: the live job's state is only read. SQLite files are copied with
  # the online backup, so a write in progress cannot tear them.
  mkdir -p "$dst/state"
  (cd "$state" && find . -type d) | while read -r d; do mkdir -p "$dst/state/$d"; done
  (cd "$state" && find . -type f ! -name '*-wal' ! -name '*-shm' ! -name '*-journal') |
    while read -r f; do
      case "$f" in
        *.sqlite3 | *.sqlite | *.db) sqlite3 "$state/$f" ".backup '$dst/state/$f'" ;;
        *) cp -p "$state/$f" "$dst/state/$f" ;;
      esac
    done
  ok "copied the state directory to $dst/state"
  # A scratch worktree on a local branch the job accepts (memory/...). It is
  # never pushed: the job publishes only when given --repository.
  git -C "$repo" worktree add -q -b "$SHADOW_BRANCH" "$dst/worktree" HEAD
  printf 'git_repo=%s\n' "$(cd "$repo" && pwd -P)" >>"$ROOT/$MARKER"
  ok "scratch worktree $dst/worktree on local branch $SHADOW_BRANCH at $(git -C "$dst/worktree" rev-parse --short HEAD)"
  sid="$(cat "$MAINT/session" 2>/dev/null || echo '?')"
  {
    export_line MGMT_MEMORY_BACKEND kernel
    export_line MGMT_MEMORY_KERNEL_CLIENT "$BIN/mitzo-maintenance"
    export_line MGMT_MEMORY_KERNEL_CONFIG "$MAINT/maintenance.json"
    export_line MGMT_MEMORY_MODEL "$MODEL"
    export_line MGMT_MEMORY_STATE_DIR "$dst/state"
    export_line MGMT_MEMORY_WORKTREE "$dst/worktree"
    export_line MGMT_MEMORY_SOURCE_ROOT "$src"
    say "# session $sid. Set MGMT_MEMORY_ACCOUNT to the enrolled account's label."
  } >"$dst/shadow.env"
  ok "environment for the shadow run in $dst/shadow.env"
}

# Every step, with the fake harness, in the shadow root `dry` and its own
# database; then the root goes to the Trash. The fake makes no model request;
# the relay's upstream is a closed local port. A failed dry run keeps its
# root, logs included.
DRY_KEEP=0
DRY_PASS=""
DRY_KPID=""
DRY_GPID=""
DRY_PASSED=0

# Runs at exit, after cmd_dry_run's own variables are gone: globals only.
dry_cleanup() {
  local rc=$? s=""
  set +e
  [ "$DRY_PASSED" = 1 ] || rc=1
  s="$(cat "$MAINT/session" "$MAINT/session.opening" 2>/dev/null | head -1)"
  if [ -n "$s" ] && [ -n "$DRY_KPID" ]; then
    if owner close "$s" >/dev/null; then ok "session $s closed"; else say "FAIL closing session $s"; rc=1; fi
  fi
  [ -n "$DRY_GPID" ] && kill "$DRY_GPID" 2>/dev/null && wait "$DRY_GPID" 2>/dev/null
  [ -n "$DRY_KPID" ] && kill "$DRY_KPID" 2>/dev/null && wait "$DRY_KPID" 2>/dev/null
  if pgrep -f "$BIN/mitzo-fake-claude" >/dev/null 2>&1; then
    say "FAIL harness processes left: $(pgrep -f "$BIN/mitzo-fake-claude" | tr '\n' ' ')"
    rc=1
  fi
  if [ "$rc" != 0 ] || [ "$DRY_KEEP" = 1 ]; then
    say "kept $ROOT for inspection (logs: $LOG, $KD/kerneld.log, $GW/gateway.log)"
    say "to tidy up later: $0 uninstall --name $NAME"
  else
    (cmd_uninstall) || { say "FAIL moving the dry run to the Trash"; rc=1; }
  fi
  exit "$rc"
}

cmd_dry_run() {
  [ "${1:-}" = "--keep" ] && DRY_KEEP=1
  [ -e "$ROOT" ] && die "$ROOT exists; tidy it up first: $0 uninstall --name $NAME"
  trap dry_cleanup EXIT

  cmd_kerneld --fake
  # A throwaway passphrase for the dry run's gateway, kept with its secrets.
  DRY_PASS="$SECRETS/dry-run-passphrase"
  python3 -c 'import secrets; print(secrets.token_urlsafe(24))' | secret_file "$DRY_PASS"
  # A placeholder for the model account: not a credential, never sent.
  printf 'dry-run-placeholder-not-a-credential\n' |
    "$BIN/mitzo-kerneld" account enrol dry-run --kind anthropic-api-key --data-dir "$KD"
  ok "placeholder account dry-run enrolled"
  "$BIN/mitzo-kerneld" serve --data-dir "$KD" 2>>"$KD/kerneld.log" &
  DRY_KPID=$!
  wait_socket "$KD/kernel.sock" "$DRY_KPID" "$KD/kerneld.log"
  cmd_open --account dry-run
  cmd_gateway
  cmd_maintenance
  "$BIN/mitzo-gateway" serve --config "$GW/gateway.json" 2>>"$GW/gateway.log" &
  DRY_GPID=$!
  wait_socket "$GW/feed.sock" "$DRY_GPID" "$GW/gateway.log"
  cmd_check
  cmd_plists >/dev/null
  ok "launchd definitions generate and lint"
  DRY_PASSED=1
  ok "DRY RUN PASSED: everything up to the first turn"
}

wait_socket() {
  local sock="$1" pid="$2" log="$3" i
  for i in $(seq 1 300); do
    if python3 -c 'import socket,sys; s=socket.socket(socket.AF_UNIX); s.connect(sys.argv[1])' \
      "$sock" 2>/dev/null; then
      return 0
    fi
    kill -0 "$pid" 2>/dev/null || die "the process for $sock exited: $(tail -5 "$log")"
    sleep 0.2
  done
  die "nothing listening on $sock after 60s: $(tail -5 "$log")"
}

# Moves the shadow root to the Trash, recoverable, and prints what is left
# for the owner: the database drop and the Git branch. Nothing is deleted.
# The dry run's cleanup calls this with `set -e` off, so every step that
# can fail says so itself.
cmd_uninstall() {
  check_root "$ROOT" 1
  local db l out repo trash
  db="$(marked_database)" || exit 1
  for l in kerneld gateway; do
    out="$(launchctl print "gui/$(id -u)/dev.mitzo.$l" 2>/dev/null || true)"
    case "$out" in
      *"$ROOT/"*) die "dev.mitzo.$l is loaded from $ROOT; first run: launchctl bootout gui/$(id -u)/dev.mitzo.$l" ;;
    esac
  done
  repo="$(sed -n 's/^git_repo=//p' "$ROOT/$MARKER")" || die "uninstall: cannot read $ROOT/$MARKER"
  [ -d "$HOME/.Trash" ] || die "$HOME/.Trash does not exist"
  trash="$HOME/.Trash/mitzo-shadow-$NAME-$(date +%Y%m%d-%H%M%S)"
  if [ -e "$trash" ]; then die "$trash exists; try again in a second"; fi
  mv "$ROOT" "$trash" || die "uninstall: cannot move $ROOT to $trash; nothing was moved"
  ok "moved $ROOT to $trash"
  if [ -n "$repo" ]; then
    # The worktree went with the root; this drops Git's note of it.
    git -C "$repo" worktree prune ||
      die "uninstall: $ROOT is in the Trash, but 'git -C $repo worktree prune' failed; run it yourself"
    say "the scratch branch is kept; to delete it: git -C $repo branch -D $SHADOW_BRANCH"
  fi
  say "the database is kept; to drop it: dropdb $db"
  say "the binaries are kept; they are in $BIN"
}

main() {
  [ $# -ge 1 ] || die "usage: $0 SUBCOMMAND [--name NAME] [ARGS] (see the header)"
  local sub="$1" name="" rest=()
  shift
  while [ $# -gt 0 ]; do
    case "$1" in
      --name) name="$2"; shift 2 ;;
      --root) die "--root is gone: the shadow root is $PARENT/NAME (--name NAME)" ;;
      *) rest+=("$1"); shift ;;
    esac
  done
  refuse_overrides
  if [ -z "$name" ]; then
    if [ "$sub" = dry-run ]; then name=dry; else name=live; fi
  fi
  select_name "$name"
  case "$sub" in
    install) cmd_install ;;
    kerneld) cmd_kerneld ${rest[@]+"${rest[@]}"} ;;
    enrol) cmd_enrol ${rest[@]+"${rest[@]}"} ;;
    open) cmd_open ${rest[@]+"${rest[@]}"} ;;
    gateway) cmd_gateway ;;
    maintenance) cmd_maintenance ;;
    check) cmd_check ;;
    plists) cmd_plists ;;
    mgmt) cmd_mgmt ${rest[@]+"${rest[@]}"} ;;
    dry-run) cmd_dry_run ${rest[@]+"${rest[@]}"} ;;
    uninstall) cmd_uninstall ;;
    *) die "unknown subcommand $sub" ;;
  esac
}

# Sourced by the tests for its functions; run as a command otherwise.
if [ "${BASH_SOURCE[0]}" = "$0" ]; then
  main "$@"
fi
