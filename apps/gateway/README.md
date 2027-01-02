# mitzo-gateway

The application's gateway (step I3 of the first v1 integration slice;
`docs/app.md` sections 3.1 to 3.3, 3.5 and 3.8). It signs the owner's devices
in, forwards their commands to the kernel daemon unchanged under the owner's
role, and relays the kernel's events to them by cursor. It is an application
crate: nothing under `crates/` may depend on it (`tests/dependency_direction.rs`).

## What it keeps

Its PostgreSQL tables (application spec, section 3.5):

- `gateway.device_logins` (`migrations/0001_device_logins.sql`), **owned**: a
  device's name, the SHA-256 of its login token and the login's expiry.
- `gateway.push_devices` (`migrations/0002_push_devices.sql`), **owned**: a
  device's push registration, its phone shell's APNs token, which goes with
  its login. With it, the SHA-256 of the phone's two notification secrets
  (`migrations/0007_phone_answers.sql`), which end with the login too.
- `gateway.owner_messages` (`migrations/0002_owner_messages.sql`), **owned**:
  the owner's messages waiting to be sent, under the device's ID for each,
  with the command last made for it. A finished one is kept for a week, so a
  late resend from a device's outbox is answered and not sent twice.
- `gateway.session_holds` and `gateway.stops` (the same migration),
  **owned**: the hold each stop placed on a session, and every stop's record
  (its commands and what each was answered), kept for a week after its hold
  lifts so a resent stop is answered from it.
- `gateway.needs_you_index` (`migrations/0003_needs_you_index.sql`),
  **derived**: the kernel rows of Needs you (the `needs_you` module), a pure
  fold of the kernel's log stored with the cursor it is as of. Dropping it
  loses nothing; the gateway rebuilds it from the log, and also does so
  when the kernel no longer serves the log from its cursor.
- `gateway.needs_you_dismissed` (`migrations/0004_needs_you_dismissed.sql`),
  **owned**: which finished items the owner dismissed with "Not needed". Its
  `seq` is the gateway source's cursor in the list.
- `gateway.account_key_tries` and `gateway.account_key_seen`
  (`migrations/0005_account_keys.sql`), **owned**: every try to add an API
  key from a device (its label, kind, time, device and answer; never the
  key), and which of them each device has told the owner of.
- `gateway.service_changes` (`migrations/0006_service_changes.sql`),
  **owned**: each change the owner makes to what the services process owns,
  under the ID of the device's request, and what services answered. One
  without an answer is pending and is sent until it has one. An answered one
  is kept for a week. Nothing makes one yet.
- `gateway.instructions` (`migrations/0008_instructions.sql`), **owned**:
  what chats were told when they opened, under the digest the kernel
  records, and what each part of it is from. Rows are only added.
- `gateway.message_reactions` and `gateway.chat_models`
  (`migrations/0011_message_reactions.sql`), **owned**: every change the
  owner made to a reaction to an agent's message, in rows that are only
  added, with when it was written and the account and model that wrote it;
  and the model each chat was opened with.
- `gateway.agent_profiles` and `gateway.agent_profile_revisions`
  (`migrations/0012_agent_profiles.sql`), **owned**: the owner's agent
  profiles, and every revision of each with its chat settings. Revisions
  are only added: the database refuses to change or remove one.

And one small file, `holds.json` in `state_dir`: a stop's hold that the
database could not take, until it can. If that file exists and cannot be
read, the gateway does not start; repair or remove it.

While the database is down, a device can still stop a session if the
database said in the last 15 minutes that its login is live. The gateway
keeps those logins in memory only, by digest, and forgets one as it is
signed out. Nothing else works without the database, and the gateway does
not start without it. That includes signing a device out or removing it: a
device that is lost during the outage can still stop sessions until the 15
minutes are over, and has to be removed once the database is back.

And in `instructions_dir`, a file for each row of `gateway.instructions`,
where the kernel's daemon finds it. None is ever removed: a chat cannot be
opened again without its text. One that is missing is written again from the
table when the gateway starts.

The gateway's commands for a message have IDs `gw.<message id>.<n>`, and for
an answer on a notification
`phone.<session>.<operation>.<approval>.<approve|reject>`. A device's own
command may not start with `gw.` or `phone.`. Sessions, turns, operations,
approvals and content live only in the kernel's log; the gateway copies
none of it, and the Needs-you index keeps only what the list shows, without
content.

## What it never does

- Compose a command of its own. A command is made on the device (its command
  ID and the revision it expects) and forwarded as made; a lost answer is
  retried by the device with the same ID, and the kernel returns the original
  receipt. There are two exceptions. For an owner's message
  (`POST /api/messages`) the gateway holds its text until the session can take
  it and chooses only whether it goes as a turn or a steer (the `deliver`
  module). For his answer on a notification (`POST /api/phone/answer`) it
  makes the approve or the reject, only for the approval he was shown (the
  `phone_answers` module).
- Change a session when a device disconnects, or when a login expires or is
  signed out. That only ends the device's own requests and event stream.
- Acknowledge, snapshot or resynchronise events. A device catches up from its
  own cursor (`after`, or `Last-Event-ID` on reconnect).
- Run Git in a session's working copy. Before a chat on a repository opens,
  the gateway clones a new copy of a configured repository for it, with no
  hooks and no configuration but the copy's own (`working_copies` module); the
  device names its path in the open's `write_roots`. After that the copy is
  the session's: the gateway never reads, fetches, cleans or removes it, so
  a hook an agent writes there never runs with the owner's rights. Removing
  copies of closed chats is not done here yet.
- Send the owner's reactions anywhere. They are for the owner to read back:
  the kernel, services and agents are never told of one (the `reactions`
  module, and the tests named there).

## Interface

See the `http` module's documentation: `POST /api/sign-in`, `POST /api/sign-out`,
`GET /api/devices`, `POST /api/devices/remove`, `POST /api/devices/renew`,
`GET /api/me`, `POST /api/command`, `GET /api/events?after=start|head|CURSOR`
(with `&session=ID` for one session's events), `GET /api/repositories`,
`POST /api/working-copies`, `GET /api/knowledge`, `POST /api/instructions`,
`GET /api/instructions/DIGEST`, and the kernel's current-state reads:
`GET /api/sessions` (`?live_only=true`), `GET /api/sessions/ID`,
`GET /api/installation`, `GET /api/accounts` and `GET /api/manifests`. A read's
`cursor` is where to start the event stream to miss nothing since it. Each
session in the two sessions reads also carries its `name`, `name_source`,
`last_activity_at` (its latest input or turn's end) and, once the owner has
written in it, `last_input_at`, from the gateway's index (the `chats`
module). A service's background run, which the Pipelines tab lists and the
chat list leaves out, also carries `run: {"service": NAME}`; that module has
the rule.
`GET /api/me` also names the services process (`services`) when one is
configured. A device puts that name in its open's `serves`, with `deliver`, so
that the session inbox may write in the chat. The kernel decides it, and the
gateway forwards the open as made.
`POST /api/instructions` puts together what a chat about to open is told (the
`instructions` module): the owner's published knowledge, which the services
process makes, and the working-copy line. The device names its digest in the
open. With no verified publication it is refused with the reason, and the
owner can choose to open the chat without it.
`GET /api/profiles` lists the owner's agent profiles, each with its newest
revision, `GET /api/profiles/ID/revisions` reads the earlier ones by page,
`POST /api/profiles/save` adds a revision, and `POST /api/profiles/retire`
takes a profile out of a new chat's choices or brings it back (the
`profiles` module). A save names the revision it was edited from, and is
refused if there is a newer one.
And `POST /api/work/{operation}`, the owner's reads and edits of work items
passed through to the work-item service (the `work_items` module: a closed
list of operations, the body and the service's answer unchanged, nothing
kept).
`GET /api/needs-you?after=CURSOR` is the Needs-you list, `{"needs_you":
{sources, items}}`: each source with its cursor and whether it could be
checked, and each item with its kind, group, reason, when it started waiting
and the commands that resolve it. `after` is the newest kernel event the
device has seen; the answer waits, briefly, until the index has read past it.
`POST /api/needs-you/dismiss` `{id}` dismisses a finished item for every
device ("Not needed"), once.
`POST /api/accounts/add-key` hands the kernel an API key the owner adds from
a signed-in device (the `add_key` module). It is the only route to that call,
takes only a submit from this origin's own page with a one-use token
(`GET /api/accounts/add-key`), sends the key once and keeps none of it.
`GET /api/accounts/key-tries` is the record of tries, and
`POST /api/accounts/key-tries/seen` notes that the owner has seen some on this
device. The other devices' event streams get an `accounts` event, and those
with push a notification.
`GET /api/reactions?session=ID` and `POST /api/reactions` are the owner's
reactions to agents' messages (the `reactions` module): one for each message,
changed or removed from any device. A message is named by its session, its
turn and its event's cursor.
`POST /api/phone/request` and `POST /api/phone/answer` are for the phone's
notification of a waiting approval (the `phone_answers` module): the first
gives the whole request, in parts if it is long, and the second approves it
once or rejects it. Each takes its own secret of the phone's as
`Authorization: Bearer`, and no login; neither secret works anywhere else.
The owner's messages and stops: `POST /api/messages`, `GET /api/messages`,
`POST /api/messages/ID/take-back`, `POST /api/messages/ID/send`,
`POST /api/stop` and `POST /api/holds/ID/lift`; their changes arrive on the
event stream as `outbox` events. Answers are the kernel's own shapes
(`{"result": …}`, `{"refused": …}`) or the
gateway's closed list of codes (`{"gateway": {"code": …}}`).

## Setting it up

1. **Database.** Once, as a PostgreSQL administrator:
   `psql -v ON_ERROR_STOP=1 -d mitzo -f migrations/provision.sql` (one role,
   `mitzo_gateway`, and one schema it owns, `gateway`). The gateway applies its
   migrations itself at start-up.
2. **Kernel credential.** At the machine:
   `mitzo-kerneld credential add owner --data-dir DIR`, and put the printed
   secret in a file only its owner can read (`chmod 600`). This is the
   gateway's credential at the kernel, not a device's login.
3. **Passphrase.** `mitzo-gateway passphrase` reads the owner's passphrase
   and prints the hash for `passphrase_hash`.
4. **Configuration.** `gateway.json`, described in the `config` module.
   `tls` is required unless `listen` is a loopback address. `client_dir`
   names the built client (`apps/client/dist`), which the gateway serves from
   its own origin with a strict content security policy. `state_dir` names
   a directory only the gateway's user can open (`chmod 700`), where a
   stop's hold is kept while the database is down. `working_copies`
   names the repositories a chat can have a working copy of, and the
   directory copies are made in; leave it out for chats without one.
   `instructions_dir` names the directory (`chmod 700`) that
   `launcher.harness.instructions_dir` in `kerneld.json` names too; without
   it no chat can be told the owner's knowledge.
5. **Work items** (optional). `"work_items": {"url":
   "http://127.0.0.1:PORT/PATH", "credential_file": "FILE"}` names the
   work-item service on this machine and the gateway's credential at it,
   sent as `X-Internal-Token`. Without it the Work tab says the service
   cannot be reached. How to run it against the stub, and what the real
   service still lacks, is in `apps/client/README.md` ("The Work tab").
6. **Services** (optional). `"services": {"socket": "/abs/channel.sock",
   "credential_file": "FILE"}` names the socket the services process listens
   on and the credential this gateway shows there, both of which
   `services.json` names under `gateway` (`apps/services/README.md`). Over it
   the gateway passes on the owner's holds and changes, and every session's
   state without content (the `services` module). A stop waits up to
   `confirm_ms` (2000 if it is left out) for services to confirm its hold,
   then goes ahead and says "stop incomplete" until they do. It does not
   wait for services that are not connected.
7. `mitzo-gateway serve --config gateway.json`, supervised like the kernel
   daemon. Restarting it stops no turn; devices reconnect from their cursors.

## Reaching it from the phone

The same route as today's Mitzo: the machine and the phone are on the owner's
Tailscale network, and the phone opens the machine's tailnet name over HTTPS.
The gateway listens on the machine's tailnet address with `tls` set to a
certificate for the tailnet name. Nothing is exposed to the public internet,
and no new route is introduced. The login cookie is `Secure`, `HttpOnly` and
`SameSite=Strict`. [`docs/install.md`](../../docs/install.md) is the runbook
for the owner's Mac: it signs the certificate with a local authority limited
to that one name and address, which the phone trusts once.

## Push

With a `push` section in `gateway.json` (see the `config` module), the
gateway sends notifications through the Apple Push Notification service to
the phone shell (the `apns` module). The shell registers its device token
with `POST /api/push/device` after signing in; signing the device out ends
its push. A notification carries the item's kind, its chat's name and the
route to open, and no content. For a waiting approval it also asks iOS to run
the shell's extension first, which fetches the request from the gateway. The signing key is a file the owner downloads
from Apple and makes readable by himself only; the gateway reads it at
start-up and it never leaves the machine.
`mitzo-gateway push-test --config gateway.json` sends one test notification
to every registered device and prints what APNs answered.

## Tests

`cargo test -p mitzo-gateway` runs the gateway end to end over the real
client transport with a fake command service, without a database. The
PostgreSQL store's tests need a server:

```
MITZO_GATEWAY_TEST_DATABASE='host=localhost user=postgres dbname=postgres' \
  cargo test -p mitzo-gateway -- --ignored
```
