# The maintenance shadow run: setup runbook

This runbook sets up the first real background workload on the kernel, on the
owner's Mac. The workload is a scheduled memory-maintenance job, whose model
step runs as one turn in a long-lived maintenance session (kernel design note
revision 21, decision E2 (b); `apps/maintenance`). It runs **side by side** with
the job's existing launchd schedule, against a *copy* of the job's state and a
scratch worktree. The existing job and its plist are not touched, and the
cut-over is a separate decision.

Everything here is one script, [`scripts/shadow-run/shadow-run.sh`](../scripts/shadow-run/shadow-run.sh),
plus a small owner client, [`kernel_owner.py`](../scripts/shadow-run/kernel_owner.py).
The script:

- never loads a launchd job (you run `launchctl`),
- never reads, writes or prints a model credential (you enrol it),
- never sends a turn. The first turn is the job's own, run by you.

Part 1, the dry run, needs no credential and calls no model. Part 2 is the
live setup, and it starts only with the owner's explicit go, naming the
charged account and the model.

## What it touches, and what it never does

**Nothing outside the shadow root and the shadow database is ever written,
moved or deleted,** except these, each named where it happens:

- the installed binaries in `~/.mitzo-core`,
- the PostgreSQL role `mitzo_gateway` (created if missing, never dropped),
- in the job's Git repository, the local branch `memory/shadow-run` and Git's
  record of its worktree (step 10).

The shadow root is `~/.mitzo-shadow/NAME` and the shadow database is
`mitzo_shadow_NAME`. `NAME` is `live` by default and `dry` for the dry run;
`--name NAME` chooses another. Both are fixed by the name: no path or database
comes from the environment, and an old override that is still set
(`MITZO_SHADOW_ROOT`, `MITZO_DATABASE`, `MITZO_PREFIX`) stops the script.

**Nothing is deleted.** The script contains no recursive `rm` and never runs
`dropdb`. `uninstall` does four things:

- It **moves** the root to `~/.Trash`, under a timestamped name, so it can be
  recovered.
- It does so only if the root holds the marker `.mitzo-shadow-root` that the
  script wrote when it made the root, for this name, and only if the root is
  not the home directory, `/`, or a parent of the home directory.
- It refuses while a `dev.mitzo.*` launchd job is loaded from that root.
- It **prints** `dropdb mitzo_shadow_NAME`, and the branch deletion, for you
  to run if you want to. It does this only for a `mitzo_shadow_*` database
  that the marker records.

These guards are tested in `scripts/shadow-run/test-shadow-run.sh`, which CI
runs.

| | |
|---|---|
| Model | `claude-haiku-5-5` (the only model in the installation's manifest) |
| Harness | Claude Code `2.1.322`, its native binary (the adapter and relay policy are pinned to it) |
| Install prefix | `~/.mitzo-core/bin` |
| Shadow root | `~/.mitzo-shadow/live` (dry run: `~/.mitzo-shadow/dry`) |
| Database | `mitzo_shadow_live` (dry run: `mitzo_shadow_dry`) on Homebrew `postgresql@17` |
| Gateway | `127.0.0.1:8743` (any other name: `8744`), loopback only, no TLS |

Run every command in an ordinary Terminal window. Containment cannot apply its
profile from inside another sandbox, such as an agent's shell, so its
self-test fails there. `S` below is `scripts/shadow-run/shadow-run.sh` in a
checkout of this repository at `main`. Each step shows the output to expect;
`…` stands for paths and numbers that vary.

## Layout

```
~/.mitzo-core/bin/        mitzo-kerneld, mitzo-gateway, mitzo-maintenance,
                          mitzo-containment-gate, mitzo-fake-claude
~/.mitzo-shadow/live/     0700
  .mitzo-shadow-root      the marker: name, database, and the job's Git repository once step 10 has run
  setup.log               the setup commands' own messages
  kerneld/                the kernel's data dir (0700): kerneld.json, journal, accounts, kernel.sock, kerneld.log
  launcher/               the launcher's root: each session's home, work and tmp
  secrets/                0700; each file 0600: gateway-owner, cli-owner, maintenance-kernel, maintenance-feed
  gateway/                gateway.json (0600), feed.sock, gateway.log
  maintenance/            session, maintenance.json (0600), exchange/ (the session's write root), state/
  launchd/                dev.mitzo.kerneld.plist, dev.mitzo.gateway.plist (generated, not loaded)
  mgmt/                   state/ (a copy), worktree/ (scratch), shadow.env
```

What each configuration holds:

- **`kerneld.json`** sets the owner and capacity, and `services: ["maintenance"]`,
  the configured service name the owner may grant. Its `launcher` section has
  `gate` (the containment gate), `harness` (Claude Code's path and SHA-256,
  model `claude-haiku-5-5`, tools `read` and `write` only, and exec roots
  `/bin` and `/usr/bin`) and `relay` (`https://api.anthropic.com`). How
  many requests the session may run is its own budget, which the kernel
  counts: `kernel_owner.py open` sets 1,000 unless given `--budget`.
- **Caller credentials** are made with `mitzo-kerneld credential add`, each
  shown once and piped straight into its file. `owner` is made twice: once
  for the gateway and once for this script's owner client. There is also
  `service:maintenance`, for the maintenance client at the kernel. The feed
  credential is a random value the gateway checks.
- **`gateway.json`** has the kernel socket, the owner credential, the
  database and the passphrase hash. Its `service_feed` block names
  `maintenance`, its credential and the session.
- **`maintenance.json`** sets both sockets, both credential files, the session,
  `claude-haiku-5-5`, the exchange directory and the state directory.

## Part 1: install and dry run (no credential, no model)

### 1. Build and install

```sh
S install
```

This builds the five binaries with `cargo build --release --locked` from this
checkout and installs them to the prefix. Nothing is fetched at run time beyond
cargo's own dependency download.

```
Building mitzo-kerneld mitzo-gateway mitzo-maintenance mitzo-containment mitzo-claude-adapter (release, --locked) from …
…
ok   installed mitzo-kerneld mitzo-gateway mitzo-maintenance mitzo-containment-gate mitzo-fake-claude to …/.mitzo-core/bin at <commit>
```

### 2. PostgreSQL

```sh
brew install postgresql@17
brew services start postgresql@17
```

The second command registers Homebrew's own launchd job for the database. That
is your `launchctl` action, not the script's. The script finds the keg's
`psql` itself.

### 3. Dry run

```sh
S dry-run
```

This runs every step below with `mitzo-fake-claude` as the harness, in the
shadow root `~/.mitzo-shadow/dry`, against the database `mitzo_shadow_dry`,
with the gateway on `127.0.0.1:8744`. The account it enrols is a placeholder
string, not a credential. The fake answers by itself and makes no model
request, and its relay's upstream is a closed local port. It stops before
the first turn.

Then it closes the session and stops both processes. On success it moves the
root to the Trash. On any failure it keeps the root, logs included, and exits
non-zero.

```
ok   kerneld data dir …/.mitzo-shadow/dry/kerneld (harness …/mitzo-fake-claude, model claude-haiku-5-5, service maintenance)
1	owner
2	owner
3	service:maintenance
enrolled dry-run (anthropic-api-key)
ok   placeholder account dry-run enrolled
ok   self-test passed
ok   session 1 open: Agent mode, write root …/maintenance/exchange, maintenance may deliver
ok   database mitzo_shadow_dry: role mitzo_gateway, schema gateway
ok   gateway.json: listen 127.0.0.1:8744, service feed for session 1
ok   maintenance client config …/maintenance.json (session 1, model claude-haiku-5-5)
ok   kernel self-test passed
{"session": "1", "revision": …, "last": [… "session.open" …]}
ok   owner reads session 1
ok   service:maintenance authenticates at the kernel
ok   service:maintenance authenticates at the gateway's feed
ok   maintenance client configuration loads (nothing sent)
ok   launchd definitions generate and lint
ok   DRY RUN PASSED: everything up to the first turn
ok   session 1 closed
ok   moved …/.mitzo-shadow/dry to …/.Trash/mitzo-shadow-dry-<time>
the database is kept; to drop it: dropdb mitzo_shadow_dry
the binaries are kept; they are in …/.mitzo-core/bin
```

The last check runs the maintenance client with a model the session does not
run. The client loads its whole configuration, including both credential
files, and then refuses with `model_mismatch` (exit 2) before it connects or
sends anything. Every check is fatal: the first one that fails stops the run.

`--keep` keeps the root after a successful run, for inspection. To run the
dry run again, first move the old root away with `S uninstall --name dry`. The
database `mitzo_shadow_dry` is reused as it is.

**If it fails,** each line names the failing stage, and the root is kept. Read
`setup.log`, `kerneld/kerneld.log` (one JSON diagnostic per line) and
`gateway/gateway.log` there. A failed self-test nearly always means the shell
is sandboxed.

### 3a. The one-hour approval hold (suite 4; about an hour, no model)

The kernel caps every approval's expiry at the hold the manifest's admission
showed to work (kernel design note, sections 3.8 and 4.6). Today that is suite
4's default hold, **150 seconds**, so an approval on the phone expires after
two and a half minutes. To allow an hour, suite 4's two hold checks must pass
once, on this Mac, with the approval held for a full hour. This run does that.
It uses suite 4's scripted stub model: no credential, no model call, no
network.

It needs:

- a Terminal that is not sandboxed (the same as the dry run: a containment
  profile cannot be applied inside another);
- Claude Code `2.1.322`'s native binary, as in step 4. Set `CLAUDE_BIN` to it
  if `claude` on your `PATH` is another version;
- this checkout, and an hour in which the Mac does not sleep: keep it on AC
  power with the lid open. `caffeinate -is` below stops idle and system
  sleep while the run lasts (`-s` holds only on AC power). Closing the lid
  or forcing sleep still ends the run part-way, and such a run proves
  nothing either way.

```sh
cargo build --release --locked -p mitzo-admission -p mitzo-containment
caffeinate -is target/release/mitzo-admission --harness claude-code \
  --program "${CLAUDE_BIN:-$(command -v claude)}" \
  --suites 4 --only 4.hold --hold-secs 3600 --jobs 2 \
  --out ~/mitzo-suite4-hold-3600.txt
```

The two checks run side by side, so the run takes a little over an hour.
The report shows the hold in its header and both checks as `PASS`:

```
hold: 3600 s
…
PASS       4.hold.gate                          A shell approval held for 3600 s still runs the call
…
PASS       4.hold.inband                        …
…
2 checks: 2 pass, 0 fail, 0 n/a, 0 need a live run, 0 known gaps
VERDICT: PARTIAL, NOT ADMITTED (… a narrowed run is not admission evidence)
```

`PARTIAL` and exit code 1 are expected. `--only` runs only the hold checks,
and the tool reports any narrowed run that way. What counts here is the two
`PASS` lines at 3600 s. **Nothing changes on your Mac from this run.** Send
`~/mitzo-suite4-hold-3600.txt` to the seat. The admitted hold, and so the
cap, is raised by a reviewed pull request that cites this report. The tool
sets Claude Code's own in-band timeout (`MCP_TOOL_TIMEOUT`) above the hold
plus a turn, so a `FAIL` is not a timer it set. It means a timer of Claude
Code's that it cannot set gives up before an hour (kernel design note,
section 9, "Which of a harness's own timers cover a held request"), or the
Mac slept. Send that report too: its evidence line says which call was
dropped.

## Part 2: live setup (needs the owner's go)

Do not start this part until the owner has said go and named the charged
account. From step 7 on, Claude Code runs with the enrolled credential
reachable through its relay. No turn is sent until step 10.

### 4. The kernel's data directory

```sh
S kerneld
```

This checks that `claude` on `PATH` (or `CLAUDE_BIN`) is Claude Code's native
binary at version `2.1.322`, and refuses otherwise. It records that binary's
SHA-256; the kernel refuses to start, or to launch, a binary that has changed
since. It then makes the shadow root and its marker, and writes
`kerneld.json` and the caller credentials.

```
ok   kerneld data dir …/.mitzo-shadow/live/kerneld (harness …/claude, model claude-haiku-5-5, service maintenance)
1	owner
2	owner
3	service:maintenance
```

When Claude Code updates, the digest no longer matches and every launch fails.
Either run `S uninstall` and this part again, or edit `harness.digest`
deliberately.

### 5. Enrol the model account (yours to type)

The value goes on standard input only, never on the command line. Choose the
kind for what you paste: `anthropic-oauth` for a Claude subscription token
(for example one printed by `claude setup-token`), or `anthropic-api-key` for
a Console API key. `LABEL` is your name for the account, for example
`personal-claude`.

```sh
read -rs T && printf '%s\n' "$T" | ~/.mitzo-core/bin/mitzo-kerneld account enrol LABEL \
  --kind anthropic-oauth --models claude-haiku-5-5 --data-dir ~/.mitzo-shadow/live/kerneld; unset T
~/.mitzo-core/bin/mitzo-kerneld account list --data-dir ~/.mitzo-shadow/live/kerneld
```

`read -rs` does not echo the value. `printf` is a shell built-in, so the value
never appears in a process list. A value that contradicts its kind is refused.

```
enrolled LABEL (anthropic-oauth)
LABEL	anthropic-oauth	Usable	CREDENTIAL
```

A label holds one credential, and `CREDENTIAL` is its ID. Enrolling under a
label in use is refused. To put a new value there, use `account replace LABEL
--credential CREDENTIAL` in place of `account enrol LABEL --kind …`. The kind
stays, and so do the models unless `--models` is given.

The value is stored under `kerneld/accounts`, readable by you alone. The
kernel records that a credential was issued to a launch, never its value.

### 6. Start the kernel (yours to load)

```sh
S plists
launchctl bootstrap gui/$(id -u) ~/.mitzo-shadow/live/launchd/dev.mitzo.kerneld.plist
tail -2 ~/.mitzo-shadow/live/kerneld/kerneld.log
```

```
…/launchd/dev.mitzo.kerneld.plist: OK
…/launchd/dev.mitzo.gateway.plist: OK
ok   launchd definitions in …/launchd (not loaded). To load them yourself:
  launchctl bootstrap gui/<uid> …/dev.mitzo.kerneld.plist
  launchctl bootstrap gui/<uid> …/dev.mitzo.gateway.plist
mitzo-kerneld: epoch 1 on …/.mitzo-shadow/live/kerneld/kernel.sock
```

Both jobs are `KeepAlive`. A restart is a kernel restart: nothing is re-run,
and clients read on from their cursors.

### 7. Open the maintenance session

```sh
S open --account LABEL
```

This opens a `claude-code` session on `claude-haiku-5-5` in **Agent** mode.
Its one write root is the exchange directory (resolved), and its `serves`
grants `maintenance` `deliver` (no `restart`). It then waits for
`session.open`, and records the session ID in `maintenance/session`.

```
ok   self-test passed
ok   session <N> open: Agent mode, write root …/maintenance/exchange, maintenance may deliver
```

If the launch stops before it opens (for example `credential_unavailable` or
`launch_failed`), the command fails at once with the kernel's stop cause, and
no session is recorded. The stopped session stays in the kernel's log. Fix
the cause and run `S open` again.

In Agent mode, the kernel's policy lets the model read the request and write
its reply inside the write root with no approval (`POL-N-read`,
`POL-N-edit-inside`). Anything outside it asks. The session's tools are only
`read` and `write`.

### 8. The gateway and its service feed

```sh
S gateway
launchctl bootstrap gui/$(id -u) ~/.mitzo-shadow/live/launchd/dev.mitzo.gateway.plist
```

This creates the database `mitzo_shadow_live` if it is missing. If they are
missing, it then creates the role `mitzo_gateway` and that database's schema
`gateway`. It asks for the owner's passphrase, which is not echoed and is
stored only as a hash. It then writes `gateway.json`, whose `service_feed`
names `maintenance` and session `<N>`.

```
ok   database mitzo_shadow_live: role mitzo_gateway, schema gateway
Type the owner's passphrase and press return:
ok   gateway.json: listen 127.0.0.1:8743, service feed for session <N>
```

### 9. The maintenance client, and the checks

```sh
S maintenance
S check
```

```
ok   maintenance client config …/maintenance.json (session <N>, model claude-haiku-5-5)
ok   kernel self-test passed
{"session": "<N>", "revision": …, "last": [… "session.open" …]}
ok   owner reads session <N>
ok   service:maintenance authenticates at the kernel
ok   service:maintenance authenticates at the gateway's feed
ok   maintenance client configuration loads (nothing sent)
```

### 10. The job's side, and the first turn

The job runs from its own source root, state directory and Python, which its
existing launchd definition names. Copy that state, and make a scratch
worktree from a Git checkout of the job's repository:

```sh
S mgmt --source-root SOURCE_ROOT --state-dir STATE_DIR --git-repo GIT_CHECKOUT
```

```
ok   copied the state directory to …/mgmt/state
ok   scratch worktree …/mgmt/worktree on local branch memory/shadow-run at <commit>
ok   environment for the shadow run in …/mgmt/shadow.env
```

The live state is only read: SQLite files are copied with SQLite's online
backup, so a write in progress cannot tear them. The branch
`memory/shadow-run` is created in `GIT_CHECKOUT`. It is local and is never
pushed; the job publishes only when given `--repository`. `shadow.env` holds
shell-quoted `export` lines for the following:

| Variable | Value |
|---|---|
| `MGMT_MEMORY_BACKEND` | `kernel` |
| `MGMT_MEMORY_KERNEL_CLIENT` | `~/.mitzo-core/bin/mitzo-maintenance` |
| `MGMT_MEMORY_KERNEL_CONFIG` | `~/.mitzo-shadow/live/maintenance/maintenance.json` |
| `MGMT_MEMORY_MODEL` | `claude-haiku-5-5` |
| `MGMT_MEMORY_STATE_DIR` | the copy |
| `MGMT_MEMORY_WORKTREE` | the scratch worktree |
| `MGMT_MEMORY_SOURCE_ROOT` | the job's source root |

**The first live turn**, run once by hand with the job's own Python:

```sh
set -a; . ~/.mitzo-shadow/live/mgmt/shadow.env; set +a
export MGMT_MEMORY_ACCOUNT=LABEL
cd "$MGMT_MEMORY_SOURCE_ROOT" && PYTHONPATH="$MGMT_MEMORY_SOURCE_ROOT" JOB_PYTHON \
  -m mgmt_lib.memory_maintenance --source-root "$MGMT_MEMORY_SOURCE_ROOT" \
  --state-dir "$MGMT_MEMORY_STATE_DIR" maintain --worktree "$MGMT_MEMORY_WORKTREE" \
  --model claude-haiku-5-5 --account LABEL --run-model --max-batches 1 --unsigned
```

It prints one JSON result. One batch is one turn: the client writes the
request into the exchange, delivers it as `service:maintenance`, follows the
turn on the gateway's feed, and returns the model's reply. Its draft lands as
a commit in the scratch worktree only. Its kernel events can be read with
`python3 scripts/shadow-run/kernel_owner.py --socket ~/.mitzo-shadow/live/kerneld/kernel.sock --credential-file ~/.mitzo-shadow/live/secrets/cli-owner status <N>`.

Two failures only the owner can clear come back as the job's
`owner_action_required` notice, and are not retried within the run:

- `not_granted`: the session lost the `deliver` grant.
- `owner_action_required`: an operation's outcome is unknown after a kernel
  restart.

When the session was refused the model, the client fails with the kernel's
reason for it, and the job's failure names it:

| Reason | What it means | What to do |
|---|---|---|
| `credential_refused` | The provider refused the account's sign-in | Enrol a new one (step 5) |
| `credential_expired` | The sign-in is past the expiry it was enrolled with | Enrol a new one (step 5) |
| `permission_refused` | The provider does not allow this account that | Use another account or model |
| `limit_reached` | The account's usage limit | Wait for its reset |
| `session_budget` | The session has used its own budget | Open a new session |
| `daily_cap` | The day's cap on requests is used up | Wait for the next day, or raise the cap |
| `gate_closed` | The session is stopping, or has stopped | Open a new session |
| `capacity` | The kernel's log is full | Ask before you go on: nothing in it is deleted |

The kernel records `credential_expired` once in a launch. A later run in the
same launch says `no_reply`, so look for that reason in the runs before it.

The existing launchd job keeps running unchanged throughout. Comparing the two
runs, and the cut-over, are later decisions.

## Uninstall

```sh
launchctl bootout gui/$(id -u)/dev.mitzo.gateway
launchctl bootout gui/$(id -u)/dev.mitzo.kerneld
S uninstall
brew services stop postgresql@17        # if nothing else uses it
```

```
ok   moved …/.mitzo-shadow/live to …/.Trash/mitzo-shadow-live-<time>
the scratch branch is kept; to delete it: git -C GIT_CHECKOUT branch -D memory/shadow-run
the database is kept; to drop it: dropdb mitzo_shadow_live
the binaries are kept; they are in …/.mitzo-core/bin
```

The moved root holds the enrolled account, the caller credentials and the
logs. Empty the Trash when you no longer need it. Moving the scratch worktree
with the root leaves Git a stale record of it, which `uninstall` prunes. The
printed commands are yours to run. The job's own state, worktree and launchd
definition are untouched.
