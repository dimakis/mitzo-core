# mitzo-services

The application's services process (MVP 2 slice P1; `docs/app.md` sections
3.1, 3.4 and 3.5, the rest of section 9's slice 1). The application's server
is two processes so that code handling an agent's input holds none of the
owner's credentials: the gateway holds the owner's kernel credential and his
GitHub login; this process holds neither. Its configuration has no field
for either, and it keeps none of the environment or the open files it is
started with beyond a short list (see "Running"). It is an application
crate: nothing under `crates/` may depend on it.

## What it does

- **Its own store.** One PostgreSQL schema, `services`, owned by its own
  role `mitzo_services`, which has no right at all on the gateway's schema.
  The gateway's role reads this schema and cannot write it. The split of the
  two stores is enforced by the database, and tests that run against
  PostgreSQL in CI check each role's rights. Migrations are versioned and
  only go forward; the process refuses to start against a store whose
  recorded versions it does not know. Every connection is checked: a role
  that is not `mitzo_services`, or that has gained an administrator's right
  or a membership in another role, is refused.
- **It hosts named services**: the tool providers (slice 15), the
  pull-request watch and the flow runner (decision F1) each arrive as one.
  At P1 every named service follows the gateway's channel — the feed of
  content-free session state (`apps/gateway/src/service_feed.rs`) — reading
  and subscribing as `service:<name>` from its own stored cursor. Each has
  its own connection, so one starting or stopping does not touch another,
  and a bounded queue, so a slow one is dropped and catches up by its cursor
  instead of filling the process's memory.
- **It reports health and takes local control** on one loopback listener:
  `GET /health`, `POST /services/<name>/start`, `POST /services/<name>/stop`.
  This is the process's own control surface for its operator, not one of the
  application's two authenticated callers, which arrive with the slices that
  own them. It refuses a request that names no loopback host or carries an
  `Origin`, so a web page open on this machine cannot use it; a program
  running on this machine can. Health answers 503 while the store does not
  answer.

- **It holds the table of Mitzo's own tools** (`src/tools.rs`; `docs/app.md`
  section 3.11): each tool's name, class, description, arguments, result
  limit, and whether it is to be loaded up front. A test over the whole table
  runs in CI and prints its size. The first two are `handover_write` and
  `handover_read`: what a session wants to know again once its context is
  gone. The provider that runs them is not built yet, so until it is the
  kernel denies a call to either as `provider_unavailable`.

**Not built yet: recovery from a rotated log.** When the kernel's log is
rotated past a service's cursor, `docs/app.md` section 3.4 has the gateway
send each session's current state as of a new cursor. The gateway's feed
does not do that yet, so a service in that place stops handing events over,
keeps its cursor, and shows `feed_history_rotated` in health until it does.
The same goes for a service that has no cursor yet, if the log has already
been rotated when it first starts.

Nothing here sends a command to the kernel, in any name: that begins with
the inbox (slice 18) and the providers (slice 15). Stopping this process, or
any named service in it, stops no turn.

## What it keeps

Its PostgreSQL tables (`migrations/`):

- `services.feed_cursors` (`0001_feed_cursors.sql`), **derived**: each named
  service's place on the gateway's forwarded state feed, written with what
  it learned from the events up to that cursor. A pure function of the
  forwarded events, so dropping it loses nothing while the log still holds
  its beginning.

`provision.sql` creates the role and the schema, and grants the gateway's
role read access to the tables this role later creates. Run it once, as a
PostgreSQL administrator, after the gateway's own `provision.sql`:

```sh
psql -v ON_ERROR_STOP=1 -d mitzo -f apps/services/migrations/provision.sql
```

## Running

```text
mitzo-services serve --config FILE
mitzo-services tools
```

`tools` prints the tool table as `kerneld.json` takes it, for
`launcher.harness.mitzo_tools`; `providers` there must name `mitzo`. Print it
again after an update that changes a tool, and do not edit it by hand. Any
change to it, a description included, changes the launch manifest's digest.

`FILE` (see the `config` module's docs for the full shape) names the
loopback listener, the PostgreSQL connection (as `mitzo_services`, over a
local socket or a literal loopback address), the gateway's feed socket, and
each named service with its credential file (the credential the gateway's
`service_feed` configuration names for it). SIGTERM, which launchd sends,
and SIGINT stop every named service and then the process, also while it is
still starting.

`serve` runs itself again before it opens anything, under the same process
ID, with only `HOME`, `LANG`, `LC_ALL`, `LC_CTYPE`, `LOGNAME`, `PATH`,
`RUST_BACKTRACE`, `TMPDIR`, `TZ` and `USER` from its environment, and with
only its standard streams open. A `GH_TOKEN` in the shell that starts it
does not reach it. This guards against a mistake, not a hostile program: it
runs as the owner's operating-system account, and what that account can open
(files, the keychain) it can open.

## Tests

`cargo test -p mitzo-services` runs the configuration, migration-shape,
feed-session and control-surface tests against an in-process transport
server, and starts the built program to check what it inherits; no model is
called. The PostgreSQL store and the role rights run
with `MITZO_SERVICES_TEST_DATABASE` set to a connection string whose role
may create roles and schemas:

```sh
cargo test -p mitzo-services --locked -- --ignored
```

CI runs them against its PostgreSQL service on every build.
