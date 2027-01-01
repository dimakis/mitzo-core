# Installing the application on the owner's Mac

This is the runbook for MVP 1's installation (`docs/app.md` section 8.2): the
application running every day on the owner's Mac, beside today's app, and
reached from his phone. It installs three launchd agents:

| Agent | What | Where |
|---|---|---|
| `dev.mitzo.app.postgres` | PostgreSQL 17, a cluster of the application's own | A Unix socket in the root, port 5433; no TCP listener |
| `dev.mitzo.app.kerneld` | `mitzo-kerneld`, the kernel | A Unix socket in the root |
| `dev.mitzo.app.gateway` | `mitzo-gateway`, serving the built client | `https://<tailnet name>:8643`, on the tailnet address only |

Everything is in one root, `~/.mitzo-app`, plus those three agent files in
`~/Library/LaunchAgents`. Both are fixed by the script: no environment
variable or argument can point it elsewhere.

**Nothing of today's app is touched.** The script never reads or writes
today's app's directories, launchd agents, database, certificates or ports,
and none of its names overlap with them or with the maintenance shadow run
(`docs/shadow-run.md`, `~/.mitzo-shadow`, `dev.mitzo.kerneld` and
`dev.mitzo.gateway`, loopback ports 8743 and 8744). The two installations
can run at once.

**Nothing is deleted.** The script runs no `rm` and drops no database.
`uninstall` moves the root and the three agent files to `~/.Trash`, and only
when the root holds the marker the script wrote and no agent is loaded.

`S` below is `scripts/app-install/app-install.sh` in a checkout of this
repository at `main`. Run every command in an ordinary Terminal window, not
an agent's shell: containment cannot apply its profile from inside another
sandbox. Each step shows the output to expect; `…` stands for paths, names
and numbers that vary.

## The route from the phone

The same as today's app: the Mac and the phone are on the owner's Tailscale
network, and the phone opens the Mac's tailnet name over HTTPS. Nothing is
exposed to the public internet and no port is forwarded. The gateway listens
on the Mac's tailnet address only, so it is not reachable from the local
network either, and its sign-in is the only door: every request but sign-in
needs a device login (`docs/app.md` section 3.8).

The certificate differs from today's in one way. Today's app uses one
self-signed certificate, trusted on the phone and replaced every year. Here
the script makes a small certificate authority that can sign for this Mac's
tailnet name and address and nothing else (an X.509 name constraint), and
signs the gateway's certificate with it. The phone trusts that authority
once; renewing the gateway's certificate needs nothing on the phone, and a
phone that trusts it trusts no other site.

## Before you start

| Need | Check | Expected |
|---|---|---|
| Rust (the pinned toolchain) | `cargo --version` | `cargo 1.…` |
| Node, at `apps/client/.nvmrc` | `node --version` | `v22.…` |
| PostgreSQL 17 (Homebrew) | `brew list postgresql@17 >/dev/null && echo ok` | `ok` (otherwise `brew install postgresql@17`) |
| Tailscale, signed in, MagicDNS on | `tailscale status --json \| python3 -c 'import json,sys; print(json.load(sys.stdin)["Self"]["DNSName"])'` | `<mac>.<tailnet>.ts.net.` |
| Claude Code 2.1.322, its native binary | `claude --version` | `2.1.322 (Claude Code)`. If yours is another version, install 2.1.322 somewhere and set `CLAUDE_BIN` to it for step 3 only |
| The gateway's port is free | `lsof -nP -iTCP:8643 -sTCP:LISTEN` | No output |

## 1. Build and install

```
S install
```

This builds `mitzo-kerneld`, `mitzo-gateway` and `mitzo-containment-gate`
(`cargo build --release --locked`) and the client (`npm ci`, `npm run
build`), and copies them into the root, recording the revision. It makes the
root and its marker on first use.

```
Building mitzo-kerneld mitzo-gateway mitzo-containment (release, --locked) at …
…
Building the client (npm ci, npm run build)
…
ok   installed mitzo-kerneld mitzo-gateway mitzo-containment-gate to …/.mitzo-app/bin and the client to …/.mitzo-app/client/…, at …
running agents keep the old files until restarted: … restart
```

To upgrade later: pull `main`, run `S install`, then `S restart`. Each client
build is kept in its own directory; `client/current` names the one served.

## 2. The database

```
S postgres
```

```
ok   PostgreSQL cluster in …/.mitzo-app/postgres/data: socket …/.mitzo-app/postgres/run, port 5433, no TCP, peer authentication
```

The cluster accepts only your macOS account over its socket (peer
authentication), as itself or as the gateway's role `mitzo_gateway`. The
socket directory is yours alone. The database `mitzo_app`, the role and the
gateway's schema are made by `S start` (step 7), once the server runs.

## 3. The kernel

```
S kerneld
```

Options: `--model ID` (default `claude-opus-5-5`; every chat of this
installation runs it) and `--exec-root DIR`, repeatable, for a directory a
chat's commands may run programs from, beyond `/bin`, `/usr/bin` and the
developer tools' `usr/bin` (the directory `xcode-select -p` names, the
Command Line Tools' or Xcode's, which holds the `git` that `/usr/bin/git`
runs).

This copies the pinned Claude Code into `~/.mitzo-app/harness`, so that an
update of your own Claude Code never changes what the kernel runs, and
records its SHA-256. It makes two owner credentials, each kept in a file only
you can read and never printed, then writes `kerneld.json` (tools: read,
write, edit and shell, in each chat's own working copy, and
`instructions_dir`, `~/.mitzo-app/instructions`, yours alone, where the kernel
finds what each chat is told). If a step fails, run
`S kerneld` again: credentials already kept are not made twice, and
`kerneld.json` is only written once everything before it worked.

```
ok   kerneld data dir …/.mitzo-app/kerneld (harness …/.mitzo-app/harness/claude-2.1.322, model claude-opus-5-5)
1	owner
2	owner
```

## 4. Your model account

```
S enrol personal
```

`--kind anthropic-oauth` (the default), `--kind anthropic-api-key` or
`--kind openai-api-key`. Paste the value when asked; it is not shown, and it
goes to the kernel on standard input, never on a command line.

```
Paste the anthropic-oauth value for personal (not shown), then Return:
enrolled personal (anthropic-oauth)
```

Later, you can also add an API key from any signed-in device, on the accounts
page.

To sign in again later (an expired credential cannot be refreshed), run
`S enrol personal` again. It says that the account is there and replaces its
value; the account keeps its kind. The running kernel takes the new value; a
chat that is already open uses it from its agent's next restart. If a device
replaced or removed the key while you typed, nothing is changed and it says
so.

### An account file that cannot be used

Each account is one file, `~/.mitzo-app/kerneld/accounts/NAME.json`. If the
kernel cannot use it, `S enrol NAME` and the `mitzo-kerneld account` commands
say that it is `unreadable`, or why it is refused, and leave it as it is: the
key in it may be good. No chat starts on that account meanwhile. What to do
depends on the reason:

| It says | What it means | What to do |
|---|---|---|
| `readable or writable by others` | Other users of this Mac may have read the key | Cancel the key at the provider and make a new one, then clear the file, below. If you are sure that nobody else uses this Mac, `chmod 600` on the file is enough |
| `unknown field` or `unknown variant`, or a kind that `is not a model kind` | A newer version saved it, and you went back to an older one. The key is good | Install the newer version again. Do not delete the file |
| `account store read`, with an error of the system | The Mac could not read the file just now | Try again, then look at the file's permissions and the disk. Do not delete it yet |
| Anything else, with a line and a column | The file is damaged | Clear the file, below |

To clear it, delete that one file and enrol again:

```
rm ~/.mitzo-app/kerneld/accounts/NAME.json
S enrol NAME
```

Add `--kind` for an API key. Chats that use the account take the new value
from their agent's next start. Deleting the file does not cancel the key at
its provider. Revision 27 of the kernel contract puts a command in place of
deleting the file by hand.

## 5. The certificate, and trusting it on the phone

```
S tls
```

```
ok   local CA …/.mitzo-app/tls/ca.crt, limited to <mac>.<tailnet>.ts.net and 100.…
ok   gateway certificate for <mac>.<tailnet>.ts.net and 100.…, valid 397 days
install …/.mitzo-app/tls/ca.crt on the phone and turn on full trust for it (docs/install.md, step 5)
```

On the phone:

1. Send it `~/.mitzo-app/tls/ca.crt` (AirDrop from Finder is simplest). Only
   the certificate; the `.key` files never leave the Mac.
2. **Settings > Profile Downloaded > Install.** It is named
   `Mitzo app local CA (<mac>.<tailnet>.ts.net)`.
3. **Settings > General > About > Certificate Trust Settings**, and turn on
   full trust for it.

Every 397 days (the longest a phone accepts), `S tls --renew` and then
`S restart gateway`. `S status` prints the certificate's end date. A new
certificate is checked against the CA before it replaces the one in use. If
the Mac's tailnet name or address has changed, see
[below](#if-the-tailnet-name-or-address-changes).

## 6. The gateway

```
S gateway
```

Optional: `--repo NAME=/path/to/checkout`, repeatable, the repositories a chat
can have a working copy of (slice 13, the gateway's `working_copies`).
Copies are made under `~/.mitzo-app/copies`.

It asks for the passphrase you will type on the phone, and writes
`gateway.json`: the tailnet address with TLS, the kernel's socket and
credential, the database socket in the root, the built client, and
`state_dir` (`~/.mitzo-app/gateway/state`, yours alone), where a stop's hold
the database cannot take is kept across a restart, and `instructions_dir`,
the same directory as in `kerneld.json`, where the gateway writes what each
chat is told. Remove nothing from it: a chat cannot be opened again without
its text.

```
Choose the passphrase you will type on the phone to sign in.
Type the owner's passphrase and press return:

ok   gateway.json: listen 100.…:8643 (tailnet only), TLS, database mitzo_app
```

The passphrase is asked once. If you mistyped it, move
`~/.mitzo-app/gateway/gateway.json` to the Trash and run `S gateway` again.

## 7. Start

```
S plists
S start
```

`plists` writes the three agent definitions, lints them with `plutil`, and
puts them in `~/Library/LaunchAgents`, so they start again at every login.
It refuses to replace a file of the same name that does not run from the
root. `start` loads them in order, waiting for each:

```
ok   launchd agents dev.mitzo.app.postgres, dev.mitzo.app.kerneld, dev.mitzo.app.gateway in …/Library/LaunchAgents (not loaded yet)
ok   dev.mitzo.app.postgres loaded
ok   PostgreSQL accepts connections on …/.mitzo-app/postgres/run
ok   database mitzo_app: role mitzo_gateway, schema gateway
ok   dev.mitzo.app.kerneld loaded
ok   mitzo-kerneld listens on …/.mitzo-app/kerneld/kernel.sock
ok   dev.mitzo.app.gateway loaded
ok   mitzo-gateway answers at https://<mac>.<tailnet>.ts.net:8643/
```

The gateway's check is a request to `/api/me` over TLS, verified against the
local CA, expecting `401` (no device signed in).

If a step does not come up, the script stops and prints the last lines of
that agent's log. The logs are `~/.mitzo-app/postgres/postgres.log`,
`~/.mitzo-app/kerneld/kerneld.log` and `~/.mitzo-app/gateway/gateway.log`.

## 8. On the phone

Open `https://<mac>.<tailnet>.ts.net:8643/` in Safari, sign in with the
passphrase, then **Share > Add to Home Screen**. Until the phone shell
exists (it brings notifications), this is the application on the phone.

If Safari says the connection is not private, step 5's trust setting is
off, or the phone is not on the tailnet.

## Push notifications

Optional: the gateway can notify the phone's shell through Apple Push
Notification service. Download the app's APNs signing key (a `.p8` file)
from the Apple developer account, put it in the installation's secrets
(needed because the gateway runs as a LaunchAgent, which must not depend
on macOS privacy access to `~/Downloads`, and where a clean-out cannot
quietly break push), then:

```
install -m 600 ~/Downloads/AuthKey_ABC123DEFG.p8 ~/.mitzo-app/secrets/apns.p8
S push ~/.mitzo-app/secrets/apns.p8 --team-id TEAMID --key-id ABC123DEFG
```

`--topic` is the app's bundle ID, `dev.mitzo.core` by default.
`--environment` is `development` for a shell installed from Xcode, or
`production` for TestFlight or the App Store.

The key file stays where it is: `gateway.json` records only its path, and
its contents are never read, copied or printed. The command merges the
push section into the existing `gateway.json`, keeping everything it
already has; the old file is kept beside the new one as
`gateway.json.backup`, and running the command again with the same
arguments changes nothing.

The restart and one test notification are yours; the command prints both:

```
S restart gateway
~/.mitzo-app/bin/mitzo-gateway push-test --config ~/.mitzo-app/gateway/gateway.json
```

## Day to day

| Command | What |
|---|---|
| `S status` | Each agent, the database, the kernel and the gateway; exit 1 if any is down |
| `S restart [postgres\|kerneld\|gateway]` | Restart one agent, or all three (after an upgrade) |
| `S stop` / `S start` | Unload, or load, all three. Stopping the kernel ends no session's record: sessions resume from the log |

### An installation from before `instructions_dir`

`S install` never changes `kerneld.json` or `gateway.json`. If yours have no
`instructions_dir`, no chat can be started with your published knowledge: the
gateway refuses to make its text, or the kernel does not find it. Add it once:

1. `mkdir -p -m 700 ~/.mitzo-app/instructions`
2. In `~/.mitzo-app/kerneld/kerneld.json`, inside `launcher.harness`, add
   `"instructions_dir": "DIR"`, where `DIR` is what
   `echo ~/.mitzo-app/instructions` prints.
3. In `~/.mitzo-app/gateway/gateway.json`, at the top level, add the same
   line. Write the whole path in both: `~` is not expanded there.
4. `S restart`.

### If the tailnet name or address changes

The tailnet name and address are stable for a machine. They change if the
Mac is renamed, or removed from the tailnet and added again. The local CA can
sign only for the name and address it was made for, so `S tls --renew` then
refuses and says so; the certificate in use is left unchanged. Instead:

1. `S tls --new-ca`: moves the old certificates to the Trash and makes a new
   CA and gateway certificate for the new name and address.
2. On the phone, remove the old **Mitzo app local CA** profile and install
   and trust the new `~/.mitzo-app/tls/ca.crt` (step 5).
3. If the address changed, the gateway must listen on the new one: move
   `~/.mitzo-app/gateway/gateway.json` to the Trash and run `S gateway` again
   (it asks for the passphrase again).
4. `S restart gateway`.

## Uninstall

```
S stop
S uninstall
```

```
ok   moved …/Library/LaunchAgents/dev.mitzo.app.postgres.plist to …/.Trash/mitzo-app-…
ok   moved …/Library/LaunchAgents/dev.mitzo.app.kerneld.plist to …/.Trash/mitzo-app-…
ok   moved …/Library/LaunchAgents/dev.mitzo.app.gateway.plist to …/.Trash/mitzo-app-…
ok   moved …/.mitzo-app (binaries, database, kernel log, certificates) to …/.Trash/mitzo-app-…/mitzo-app
on the phone, remove the 'Mitzo app local CA' profile in Settings > General > VPN & Device Management
```

It refuses while any of the three agents is loaded, and refuses a root
without its marker, a root that is a link, and a root that resolves to the
home directory or a parent of it. The database is inside the root, so it
goes to the Trash with it; nothing is dropped. Emptying the Trash is yours.

## What was verified, and where

The script's guards and order are tested by
`scripts/app-install/test-app-install.sh` (run by
`cargo test -p mitzo-gateway --test app_install_script`), with stub binaries,
stub `launchctl` and a throwaway home directory; the certificate step runs
the real `openssl` and checks the chain, the names and the constraint. What
needs the real machine (launchd, PostgreSQL, the kernel's containment,
Tailscale and the phone) is verified by the owner running steps 1 to 8.
