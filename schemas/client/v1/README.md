# Client wire, version 1: events and commands

What a client of the Mitzo kernel reads and sends: the events, the methods
that read and subscribe to them, how a connection says who is calling, the
commands, and what the kernel and a tool provider say to each other. The
source is the kernel design note, revision 20, accepted: section 3.12 for
events, and sections 3.5 and 3.6 for callers and commands. For providers it is
revision 21, sections 3.2, 3.7, 3.9 and 3.10.
Three kinds of client use it: the Mitzo application, Symposium rooms, and
background services (timers, pull-request triggers, pipelines).

| File | Contents |
|---|---|
| `common.schema.json` | Identifiers, names, digests, origins, principals, the cursor, starting points, the filter, and every closed list of reasons |
| `event.schema.json` | One event as a client receives it: the envelope and, for each of the closed list of types, its `data` |
| `event-methods.schema.json` | `event.read`, `event.subscribe` and `event.unsubscribe`: params, results, the notifications `event.batch`, `event.end` and `kernel.failing`, and the refusal carried as a JSON-RPC error's data |
| `caller.schema.json` | `caller.authenticate`, the first request on a connection: params, result, and the caller refusal |
| `state-methods.schema.json` | The current-state reads `session.state`, `sessions.list`, `installation.state`, `accounts.list` and `manifests.list`: params, results and the views they carry |
| `account-methods.schema.json` | `account.add_key`, `account.replace_key` and `account.remove_key`: params, results and refusals |
| `command.schema.json` | `command`: the envelope and the closed list of seventeen commands, the result (a receipt or `no_effect`), and the closed list of refusal codes |
| `provider-methods.schema.json` | What a provider's connection carries besides commands: the notifications `provider.invoke`, `provider.cancel` and `provider.query`, and the requests `provider.result` and `provider.query_answer` |
| `examples/` | Accepted and refused samples of every command (`commands.json`), of `caller.authenticate` (`caller.json`), of read refusals (`read-refusals.json`), of the provider methods (`provider.json`), of the account methods (`accounts.json`) and of an operation's events (`operations.json`), each refused one with its reason |

**What implements this, and what checks it.** The Rust crate
`crates/client-events` implements the event half; its `tests/schema.rs`
checks every event type, group, scope, data member, closed list and
identifier form against these files (#70). The transport crate
(`crates/client-transport`, #67) implements the methods, and its
`tests/schema.rs` checks the codes and members against them.
`examples/` holds accepted and refused samples of every command, of
caller authentication, of read refusals, of the provider methods and of the
account methods, each refused one with its reason. They were validated against these schemas with a
draft 2020-12 validator when they were written, and the transport crate's
tests decode every one, those of `provider.json` from the change that
implements the provider methods. Those of `operations.json` are events, and
`crates/client-events`'s tests decode them.

## An event

```json
{"cursor": "c1.42.0", "epoch": 3, "at": 1796950000000,
 "session": "1", "session_revision": 7,
 "type": "turn.started", "data": {"turn": "5f0c…8e7b", "origin": "owner", "input_digest": "sha256:…"}}
```

- `cursor` is the event's position: `c1.<seq>.<index>`. `seq` is the journal
  sequence number of the durable step that holds it and `index` is its place
  within that step. A cursor gives one order for the whole installation:
  across sessions, across kernel restarts and across log rotation (sequence
  numbers continue into a new generation). Clients treat it as a token.
  Any position, `c1.0.0` included, may be a real event, so "before the
  first event" has its own token, `start`. A read's `next` and `head`, a
  subscription's `head` and an `event.end`'s `resume_after` are each a
  position or `start`.
- `epoch` is the epoch of the kernel that wrote it.
- `at` is the kernel's clock when the step was written, in milliseconds since
  the Unix epoch. It is information only; order is the cursor's.
- `session` and `session_revision` are present exactly on session-scoped
  events. The revision is the session's revision after the step. A command
  about the session names the revision it expects.
- `command_id` is on every event that a command's step wrote. It names the
  command but not who sent it. Command IDs are unique per caller, not across
  callers (the kernel keys them by caller, scope and ID). So the owner and a
  service may each use `x1` in the same session, and an event's `command_id`
  alone does not tell one caller that its own command was admitted. A caller
  that lost the kernel's answer sends the same command again with the same
  ID. If the first attempt was admitted, the kernel returns its original
  receipt; if it never arrived, this attempt is decided now.
- An event is delivered only after its record is durable.

## Identifiers

The kernel chooses every identifier, and each kind has one form, stated in
`common.schema.json` with its pattern. Events and commands use the same
forms, so a client copies an identifier from an event into a command
unchanged and never makes one up.

| Kind | Form | Members |
|---|---|---|
| `session_id` | The session's number, in decimal: `7` | `session`, and a filter's `session` |
| `op_id` | `g<generation>.<n>`: the store generation the operation was created in and its number in the installation, in decimal: `g1.42` | `op`, `opened_for`, `shown`, and a command's `operation` |
| `approval_id` | The approval's number, in decimal: `3` | `approval` |
| `turn_id` | The input's 128 random bits as 32 lower-case hex digits (rule `INPUT-ID`) | `turn`, `steer`, `from_steer`, `new_turn` |
| `credential_id` | A credential's 128 random bits as 32 lower-case hex digits (rule `ENROL-change`) | `credential`, which may also be `none` |
| `git_object` | A Git object's ID, 40 lower-case hex digits and not all zeros. It is GitHub's or the session's, not the kernel's | `old` and `new` in a push |
| `digest` | `sha256:` and 64 lower-case hex digits | Every digest, such as `input_digest`, and `session.open`'s `instructions` |

A subscription's identifier and a command's ID keep the general `id` form:
the kernel chooses the first, the caller the second. Numbers in an
identifier have no leading zeros and fit in 64 bits; a reader refuses one
that does not.

## The closed lists

The list of 54 `type`s is closed, and so is every reason list in
`common.schema.json`. A value outside them is a protocol violation by the
kernel, and the judge checks that none is ever emitted. Unknown members are
refused too. A few events tie one field to another, and the schema checks
those too:

- `op.cancelled` carries `reason` (row 10) when `not_sent` is false, and
  `cause` (row 29) when it is true.
- An `op.outcome_unknown` reason matches its `locality`: `external` for a
  Mitzo tool, `local` for a native one, `remote` for a write to GitHub.
- An `op.dispatching` to a relay has a `deadline`.
- An `op.proposed` of kind `relay` has the members of a write, and no other
  kind has them ("A write to GitHub", below).
- `op.reconciled` has `not_applied` only with `failed`.
- `relay.upstream_refused` has `resets_at` only with `limit_reached`.

`relay.credential_issued`'s `label` is the command schema's `label`, and
its `kind` has the same bounds (1 to 256 characters); the crate checks both.

One set is open. `turn.content` is the display-only envelope of section 3.7,
and its `data.kind` is open: `assistant`, `tool_use`, `tool_result`, `usage`
and `compaction` are named, and a client shows or ignores any other kind.
From revision 24 the kernel sends no `tool_use` or `tool_result`: the events
of the operation are the only copy of a tool call and its result
(`CALL-one-copy`).

`event.schema.json` carries `x-mitzo-event-table`, which gives each type's
group (as in section 3.12's table) and scope (session or installation).
Filters use the groups.

## Content

Content is the model's output and tool results, plus tool arguments and the
text of prompts, steers and `fresh` seeds. It lives **only** in a
`data.content` member, or as a whole `turn.content` event.

What a write to GitHub does is content too: its repository, its size, its
branches and tags, the numbers it acts on and its text. A reader without
content learns that there is a write, its class and its digests.

## A write to GitHub

A push, a pull request or a comment that a session makes is one operation,
of kind `relay` (kernel note section 4.7). The session's network relay holds
it until the kernel answers. Its events are an operation's, and differ from a
tool call's as follows.

**`op.proposed`** (row W1):

| Member | For a write |
|---|---|
| `kind` | `relay` |
| `tool` | Its class, one of `write_class`. There is no second member for it |
| `class` | `effectful`, always |
| `turn` | The turn that was running, if one was. It is information only: a write belongs to its session and outlives the turn |
| `tool_call_id` | Absent. No tool call makes a write |
| `binding_digest` | Always there. It is what an approval binds, and the release repeats it |
| `content.write` | What it does, below |
| `content.arguments` | The text it carries, whole. `{"body", "title"}`, each null if it has none. `arguments_digest` is over exactly this |

```json
{"repository": {"id": 101, "owner": "octo", "name": "app"},
 "body_bytes": 512,
 "request": {"push": {"commands": [{"ref": "refs/heads/a", "old": "1f0c…", "new": "93ab…"}]}}}
```

- `request` is `push` for the classes that start with `R-push`, and `api` for
  the others: `{"operation", "targets": [{"kind", "number", "author"?}]}`.
- A push command without `old` creates its branch or tag, and one without
  `new` deletes it. Git's all-zero ID is never sent.
- Every target is in the write's own repository.
- **A client shows all of it before it offers to approve**: every command,
  every target, and every member of `arguments`, also one it does not know. A
  later kernel may add members to `arguments`, such as the base branch of a
  new pull request. If `content.write` is missing, the client does not offer
  to approve.
- `old` and `new` do not say whether a push rewrites history. The kernel
  cannot know that (section 4.7.3), and a client does not guess.

**The rest of its life:**

- `op.dispatching` has the target `{"relay": n}`, the relay of the session's
  launch `n`, and always a `deadline` (rows W2 and W6).
- `op.outcome_unknown` has the locality `remote`: the effect, if there was
  one, is at GitHub.
- `op.completed` and `op.failed` carry GitHub's own answer as
  `content.result`, which is text, as a tool's is. The text is JSON:
  `{"status": 200, "refs": [{"ref", "ok", "message"?}]}`, with `refs` for a
  push only. It can be read as JSON only if `truncated` is false, and a
  reader ignores members it does not know.
- `op.failed` with `not_applied` changed nothing at GitHub. Without it the
  write may have been applied in part, and it counts for the recovery hold
  (section 5), whether or not a turn was running.

## Who may read

| Reader | Reads |
|---|---|
| The owner | Everything, content included |
| `service:<name>` | The events of the sessions it serves, without content: `data.content` is removed and `turn.content` is not delivered. By default it serves a session whose `session.opening` names `provider:<name>` as the opener. The installation's configuration can also name sessions for it. Installation-scoped events only if configuration allows it. |
| `provider:<name>` | Nothing. A read or subscribe is refused `forbidden`. |
| An agent session | Nothing. It has no client connection. |

- **One name, two roles.** Services and providers share one namespace of
  configured names, and a name may hold both roles. For reading, the name
  decides: `service:x` serves the sessions that `provider:x` opened. For
  everything else, the role is part of who is calling. `service:x` and
  `provider:x` each have their own credential and connection, and each has
  its own command IDs, because the kernel keys IDs by caller and role
  (`caller.schema.json`).
- **Scope decides, not group.** Who may read an event follows its scope in
  `x-mitzo-event-table`. `adapter.protocol_violation` is in the
  `installation` group but has session scope: it names a harness instance,
  so a service reads it for a session it serves, like any session event. A
  `session` filter keeps exactly the events of that session, whatever their
  group, and a `groups` filter then narrows them. So `adapter.protocol_violation`
  for that session passes `groups: ["installation"]`, and no
  installation-scoped event passes a `session` filter.

A service that names a session it does not serve is refused `forbidden`,
whether or not the session exists. The owner naming a session that does not
exist is refused `unknown_session`.

The read rules are configuration. A change applies to the next read or
subscribe. Every subscription other than the owner's is ended
(`event.end`, `rules_changed`), so none keeps reading under rules that no
longer hold.

## Reading and subscribing

- `event.read {after, filter?, limit?}` returns `{events, next, head}`. `after`
  is a cursor, `"start"` or `"head"`. `next` is past every event the read
  examined, including ones this caller may not see: read after it next time.
  It is `start` only if the read started there and examined nothing; `head`
  is `start` for an empty log. When `next` equals `head`, there is nothing
  more yet. A read examines a
  bounded number of events, so a reader that sees little of the log may get
  an empty page with `next` moved on.
- `event.subscribe {after, filter?}` returns `{subscription, head}`. Events
  then arrive as `event.batch {subscription, events}`, in log order. A
  subscription that starts before the head first catches up from the log,
  then follows events as they are appended.
- **Across a rotation** (kernel note revision 21, sections 3.10 and 3.12;
  decision E3): version 1 serves only the current generation. A cursor at
  or after the old generation's last record (the position just before
  `store.rotated`) is accepted, and reading after it returns
  `store.rotated` first, so a client that was caught up misses nothing. An
  earlier cursor is refused `history_rotated`, with `first_cursor` set to
  that position; the client reads current state, then reads or subscribes
  after `first_cursor`. A read from `start` begins at `store.rotated`. A
  subscriber dropped before a rotation gets the same refusal when it
  resumes. Old generations stay on disk read-only; no client reads them.
- **A subscriber never slows the kernel.** Each subscriber has a bounded
  buffer. One whose buffer fills is dropped: it receives what is already in
  its buffer, then `event.end {reason: "lagged", resume_after}`. It reads or
  subscribes again after `resume_after`. Nothing is lost: the log is the
  source, and the buffer is not.
- `event.end` also ends a subscription at shutdown (`shutdown`), when the
  read rules change (`rules_changed`), and when the kernel cannot read its
  log for it (`read_failed`; the detail stays in the kernel's diagnostics).
  Each carries `resume_after`.
- `filter` is `{session?, groups?}`. A `session` filter leaves out
  installation events. A client that wants state for every session and
  content for one opens two subscriptions.
- A client that goes away changes no session, turn or operation. When it
  returns, it reads from its cursor.
- Refusals arrive as the JSON-RPC error's `data`:
  `{code, detail?, head?, first_cursor?}`. The codes are:
  - `invalid`: a malformed request;
  - `forbidden`;
  - `unknown_session`;
  - `cursor_ahead`: the cursor is after the head, so it is not from this log; `head` says where the head is;
  - `history_rotated`: the cursor is before the current generation; `first_cursor` is the earliest cursor still served (above);
  - `limit`: too many subscriptions;
  - `read_failed`: the kernel could not read its log. The detail stays in the kernel's diagnostics.

## Current state

Current state is not part of the event interface (kernel note revision 21,
section 3.12). Five methods read it:

| Method | Params | Result | Who |
|---|---|---|---|
| `session.state` | `{session}` | `{cursor, session}` | the owner, or a service for a session its provider side opened |
| `sessions.list` | `{live_only?}` | `{cursor, sessions}` | the same: every session the caller reads |
| `installation.state` | `{}` | `{cursor, installation}` | the owner |
| `accounts.list` | `{}` | `{cursor, accounts, refreshed}` | the owner |
| `manifests.list` | `{}` | `{cursor, manifests}` | the owner |

Each answer is the kernel's state at one step of the log. Its `cursor` is
the newest event the log holds at or before that step, or `start`. To keep
a view current without a gap, read it, then subscribe after its `cursor`:
every later change arrives as an event, and none already in the answer is
repeated. A read writes nothing and has no receipt.

A session's view carries what the next command needs: `session_revision`
for `expect`, `policy_revision` for `expect_policy`, which
`session.set_mode` and `session.set_overrides` must name and `turn.submit`
and `turn.steer` may, and `instance` and the current turn for a steer. `powers` lists the names that hold `deliver` or `restart` there,
with the source (`opened`, `owner` or `grant_all`); none of them gives
read. The pending seed's text is content: only the owner's read carries
it, and a service sees only who set it.

An account's `added_at` and `added_by` say when its credential was added and
which way: `mac` or `client` (revision 24). One added before that was kept
has neither. After `account.replace_key` they are the new credential's.
`credential` says which credential the account holds, for a change to name
(below): its identifier, or `none` for one saved before revision 26. A kernel
before that revision leaves it out, which is read as `none`. `refreshed` is
false when the kernel could not ask the custodian about every account for this
answer, so the answer is its last view.

A refusal is a read refusal (above): `invalid`, `forbidden` (a service
asking about a session it does not read, whether or not it exists, or a
provider asking anything), `unknown_session` (the owner only) or
`read_failed`.

## Adding an API key

`account.add_key {label, kind, models?, value}` adds an API key from a client
(kernel note revision 24, section 4.3, rule `ENROL-key`). It is the owner's
only. `mitzo-kerneld` serves it.

- **It is not a command.** It has no ID, no receipt and no event. A caller that
  lost the answer reads `accounts.list`. A second try under a label that was in
  fact saved is refused `label_in_use`, and the first key stays.
- **The answer.** `{ready: true}`: saved, and usable now. `{ready: false}`:
  saved, and usable once the kernel's view of the accounts is refreshed. From
  revision 26 `credential` is the new credential's identifier.
- **Refusals** are a closed list of five: `invalid`, `forbidden`,
  `label_in_use`, `store_failed` (nothing was written) and `store_unknown` (it
  is not known; read the accounts). `invalid` can name the member at fault. A
  refusal has no free text, so it cannot repeat any of the value.
- **The value is write-only.** No method returns it, any part of it, its length
  or a digest of it. A client and everything between it and the kernel keep it
  in memory for this one call: in no log, draft, queue, cache or URL, and it is
  never sent again unless the owner enters it again.

## Replacing and removing an API key

`account.replace_key {label, credential, models?, value}` puts a new key under
an account, and `account.remove_key {label, credential}` removes the account
(kernel note revision 26, section 4.3, rules `ENROL-change` and
`ENROL-in-use`). Both are the owner's only, and act on the two API key kinds
only. **No kernel serves them yet:** until the change that builds them lands,
each is an unknown method and is refused as one.

- **They are not commands**, and the value is write-only, as for adding (above).
- **`credential` is the one the owner was shown**, from `accounts.list`: its
  identifier, or `none`. If the account now holds another, the call is refused
  `stale` and changes nothing. So one that is late or repeated cannot undo a
  later change, and two devices cannot overwrite each other unseen. After a
  removal, one that is repeated is `account_missing`, or `stale` if a key was
  added under the label since.
- **A replacement keeps the account's kind**, and its models unless new ones are
  given.
- **The answers.** `{credential}`, the new identifier, for a replacement and `{}`
  for a removal, once the change is durable.
- **Running sessions are not touched.** Each keeps the key it was launched with.
  Its next launch uses the new key, or after a removal fails with
  `credential_unavailable`.
- **Refusals** are a closed list of seven: `invalid`, `forbidden`,
  `account_missing`, `kind_not_changeable` (not an API key: changed at the Mac),
  `stale`, `store_failed` (nothing was written) and `store_unknown` (it is not
  known). `invalid` can name the member at fault. None has free text.
- **A lost answer is settled by `accounts.list`.** The same `credential`: nothing
  changed. Another: the key was replaced. No account, or one that is
  `not_enrolled`: it was removed.

## `kernel.failing`

When the kernel latches fail-stop on a failed durable write (section 3.10),
it tells connected clients `kernel.failing {reason: "storage"}` and exits. It
records nothing, so this is a transport notice outside the event stream,
with no cursor. After the kernel restarts, clients read from their cursors.

## The connection

- **Where.** One Unix-domain socket inside the kernel's data directory, which
  no session's profile can reach (section 3.6, "Callers' credentials"). The
  kernel listens nowhere else.
- **Framing.** JSON-RPC 2.0, one message per line: a UTF-8 JSON object with
  no newline inside it, ended by `\n`. No batch arrays. The transport bounds
  a line's length; a longer line closes the connection.
- **Client requests:** `caller.authenticate`, `command`, `event.read`,
  `event.subscribe`, `event.unsubscribe`, and the current-state reads
  `session.state`, `sessions.list`, `installation.state`, `accounts.list`
  and `manifests.list`, and `account.add_key` (all above).
  `account.replace_key` and `account.remove_key` (above) are specified and not
  served yet. A provider also sends `provider.result` and
  `provider.query_answer`. **Kernel notifications:** `event.batch`,
  `event.end` and `kernel.failing`, and to a provider `provider.invoke`,
  `provider.cancel` and `provider.query`. Nothing else.
- **Refusals.** A refusal is a JSON-RPC error with code `-32000` and the
  refusal object as `data`: the caller refusal for `caller.authenticate` and
  for anything sent before it succeeds; the command refusal for `command`;
  the read refusal for the event methods. An unknown method from an
  authenticated caller is refused as a command, `invalid`. A line that is not
  JSON gets error `-32700` with a null `id` and no `data`, and the connection
  stays open (section 3.7: the command is refused, nothing else changes). On
  a provider's connection an unknown method, a line that is not JSON and a
  line over the bound are instead protocol violations ("Providers", below).
- **Going away changes nothing.** A connection that closes ends its
  subscriptions and nothing else: no session, turn or operation changes
  (sections 3.6 and 3.12). A provider's is the exception: a tool call still
  waiting to be sent to it is cancelled (row 29). A command whose answer was lost is sent again with
  the same ID: if it was admitted, the duplicate gets the original receipt;
  if it was refused or had no effect, nothing was written, and it is decided
  again.

## Callers

The first request on a connection is `caller.authenticate {caller,
credential}`. `caller` is `owner`, `service:<name>` or `provider:<name>`,
and the credential is the one the owner made for that caller at the machine,
with a local command of the kernel's; no caller can make, read or change a
credential over the wire, its own included. A connection authenticates once,
as exactly one caller, and stays that caller.

The result says who the connection is, and gives the owner's identifier and
the current store generation, which every command names.

Anything sent before a successful `caller.authenticate`, and a failed one,
gets `unauthenticated` and nothing else: not whether the caller exists, nor
whether any identifier does (step 1). A second `caller.authenticate` gets
`already_authenticated`. When the owner removes a credential, every
connection that authenticated with it is closed; the next one is refused.

The owner's credential is held by the application's gateway, never by a
phone or a browser. A device's login is not a grant, and a login expiring
changes no session.

## Commands

`command {id, owner, generation, command}`. `command.method` is one of a
closed list of seventeen, each with its own members:

| Method | Names | Rows |
|---|---|---|
| `session.open` | `config`; `opened_for` (a provider's only); `serves` (the owner's only) | S1 |
| `session.serve` | `session`, `name`, `deliver`, `restart` (the owner's only; no revision) | 3.5 |
| `session.set_mode` | `session`, `expect_policy`, `mode` | 3.6 step 6, 3.9 |
| `session.set_overrides` | `session`, `expect_policy`, `tools` | 3.6 step 6, 3.11 |
| `session.close` | `session`, `expect` | S3, S4, S9 |
| `session.revoke` | `session` (no revision) | 3.6 step 6, S3, S4 |
| `session.restart` | `session`, and `expect` or `instance`; `start`, `seed`, `account` | 3.6 step 6, S8 |
| `session.retry_containment` | `session`, `expect` | S7 |
| `session.abandon` | `session`, `expect` | S11 |
| `budget.set_cap` | `value` | B5 |
| `budget.set_session` | `session`, `expect`, `value` | B5 |
| `turn.submit` | `session`, `expect`, `prompt`; `start`, `seed`, `operation`, `expect_policy` | T1, S8, 3.6 step 6 |
| `turn.steer` | `session`, `turn`, `instance`, `text`; `operation`, `expect_policy` | T9, 3.6 step 6 |
| `turn.cancel` | `session`, `turn` | T4, T4a, T8 |
| `op.approve` | `session`, `op`, `approval` | 6, 7, 11 |
| `op.reject` | `session`, `op`, `approval` | 8, 11 |
| `op.acknowledge` | `session`, `op` | 19 |

- **Identifiers are the events' own.** `session`, `turn`, `op` and
  `approval` are the values the kernel's events carry, in the same form,
  `instance` is an event's `instance`, and `expect` is the
  `session_revision` of the session's latest event. `expect_policy` is the
  `policy_revision` of the `session.state` read or of the latest
  `session.mode_changed` or `session.overrides_changed`. A revocation or a
  grant's expiry moves it too, and `grant.revoked` does not carry the new
  one, so a client reads the session again after that event. A client never
  makes one up.
- **A busy session cannot refuse the owner's change** (revision 23, section
  3.6, step 6). A turn that starts or ends moves the session revision. So a
  revocation names no revision, and a change of mode or of the overrides
  names the policy revision, which turns do not move. The change keeps a
  check because it can loosen permissions: an old "Auto" sent again after the
  owner set Ask is refused `stale`.
- **Which role may send what** is section 3.5's role table. Anything else
  from a role is refused `forbidden`.
- **The command ID** is the caller's, unique for that caller in its scope:
  the session, for a command about a session; the installation, for
  `session.open` and `budget.set_cap`. Two callers' IDs never collide, so
  each caller keeps its own. The kernel never forgets one in version 1.
- **The result** is `{answer: "admitted", receipt}` the first time,
  `{answer: "duplicate", receipt}` with the original receipt for the same
  ID and payload again, and `{answer: "no_effect"}` when the command would
  change nothing. A receipt is returned only once the step that holds it is
  durable; `receipt.step` is that step's sequence number, so the events the
  command's step wrote have cursors `c1.<step>.<index>`. `no_effect` stores
  nothing, so a retry is decided again, and is `stale` if what it names has
  moved on.
- **Refusals** are a closed list of twenty-seven codes, section 3.5's code
  table; section 3.6 gives the order they are decided in. A refusal writes
  nothing.
- **Content.** `prompt`, `seed` and `text` are content (section 3.12). One
  larger than the content limit is refused `limit` (section 3.8), so the
  schema does not bound them.

## Providers

A provider runs Mitzo tools. It connects to the same socket and authenticates
as `provider:<name>`, a name the kernel's configuration lists. It can send
commands, as section 3.5's role table allows, and it reads nothing.

| Method | From | Kind | Rows |
|---|---|---|---|
| `provider.invoke {op, session, tool, args, deadline}` | the kernel | notification | 4, 6 |
| `provider.cancel {op}` | the kernel | notification | 14 |
| `provider.query {op}` | the kernel | notification | section 3.2, 28 |
| `provider.result {op, ok, content, not_applied?}` | the provider | request, answered `{}` | 12, 18, 20, 20a, 27, 29 |
| `provider.query_answer {op, answer}` | the provider | request, answered `{}` | 28 |

- **An invoke has no reply of its own.** The answer to `provider.invoke` is a
  later `provider.result`, tied to it by `op`, on any connection of the same
  provider. So a provider that reconnects, or restarts, can still answer.
- **`op` is the idempotency key.** The kernel sends one operation at most
  once, and does not send it again after a restart: it asks
  (`provider.query`). `session` is the session that made the call, as the
  kernel knows it.
- **`tool` is the manifest's name** for the tool, exactly as in the launch
  manifest's tool table. It is the name overrides and approval expiries use
  too. A harness's own spelling of it never reaches a provider.
- **`deadline` is an absolute time**, not time remaining: milliseconds since
  the Unix epoch on the kernel's clock, the same value as in
  `op.dispatching`. After it the outcome is unknown (row 13), and a result
  still counts (row 18).
- **`{}` means the kernel has finished with the message.** It answers
  `provider.result` only when any record the result calls for is durable, so
  a provider keeps its copy until then. An identical repeat gets the same
  `{}` (row 20). If the record cannot be written there is no answer: the
  kernel stops (section 3.10), and the provider sends the result again when
  it reconnects. `{}` does not say the result changed anything: one that
  arrives after the owner acknowledged the unknown outcome (row 27), or that
  names an operation of an earlier store generation, is dropped, counted and
  answered `{}`.
- **`not_applied`** says the provider never applied the operation, and holds a
  durable record, written before it answered, that makes it refuse the invoke
  if it ever arrives (rows 12 and 18). It is only for a failure: with `ok`
  true the message is malformed, and a violation (below). A provider that
  merely finds no trace of the operation answers `not_found`, and the
  outcome stays unknown.
- **Size.** `content` over the kernel's result bound is cut: the record keeps
  the first part, the full length, a digest of all of it and `truncated`, and
  the model is given the same cut text with a notice (section 3.10). That is
  not an error. The line bound above still holds, so a provider keeps the
  whole message under it.
- **When the kernel asks.** `provider.query` comes when the connection has
  authenticated, for each operation that was sent and has no result, and for
  each whose outcome is unknown, until that operation has had the configured
  number of recorded answers. It is never sent on a timer. A provider that
  answered `still_running` sends its result when it has one.
- **More than one connection.** The kernel sends to the one that
  authenticated last.
- **Content.** `args` and `content` are content (above). A provider is sent
  them for its own operations only.

**Protocol violations** (section 3.7). The kernel closes the connection
without an answer, and records `provider.protocol_violation` at most once for
a provider in an epoch.

| What the provider sent | What happens to operations |
|---|---|
| An unknown or malformed message that names one of its operations | That one, if it was sent and has no result, becomes `outcome_unknown {provider_protocol}` (row 13) |
| One that cannot be tied to an operation: not JSON, over the line bound, or with an unreadable `op` | Every operation sent on that connection that has no result becomes `outcome_unknown {provider_protocol}` |
| A result for an operation still waiting to be sent | It is cancelled, `not_sent`, cause `result_before_send` (row 29) |
| A result for an operation that is not this provider's, or that was never sent (row 20a) | None |
| A result that contradicts the recorded one (row 20) | None |

A malformed `command`, or a read, from a provider is not one of these: it gets
that method's own refusal. `provider.result` or `provider.query_answer` from
the owner or a service is refused as a command, `forbidden`.

## Where the lists come from

Revision 20 states every list in section 3.12's table of reasons. Revision 19
named only some of them. This schema enumerated the rest from the transition
table's rows, and revision 20 adopted them after checking each value against
the row that writes it. Revision 20 also made these changes, all of which
this schema follows:

- `relay.upstream_refused` has four reasons: `credential_refused`,
  `permission_refused`, `credential_expired` and `limit_reached`. The
  last carries `resets_at` when the provider gives one.
- `op.failed` (row 12) and `op.reconciled` (row 18) have `not_applied`.
- `steer.discarded` has a `cause`: `left_over`, `stopped`,
  `kernel_restart` or `refused` (row T9b).
- Events carry `command_id`.
- `op.cancelled` separates row 10's `reason` from row 29's not-sent
  `cause`. The cause is `gate_closed` whenever the gate closed, whatever
  closed it.
- `session.stopping` has the cause `interrupt_cannot_stop` (row T4, where
  the manifest declares `interrupt_stops_tools` off), which a later
  commit of revision 20 added.

The event names that revision 19 did not give are this schema's, and
revision 20 adopts them: `session.mode_changed`,
`session.overrides_changed`, `grant.revoked`, `session.cleaned_up`,
`kernel.started`, `kernel.self_test`, `storage.threshold`,
`store.rotated`, `provider.protocol_violation` and `turn.content`. The
recovery event uses section 5's record name, `session.recovery_released`.

Revision 21 (section 3.12) makes the closed list fifty-four. It adds four
events, with the names and members the note gives them, and this schema
follows:

- `session.served {name, deliver, restart}`, session group, session scope
  (section 3.5): the owner's `session.serve` set both of a name's
  per-session grants, as given. The owner's `serves` on `session.open`
  reach clients the same way: one `session.served` for each name, in the
  opening's step after its other events, so `session.opening` keeps its
  version 1 members.
- `relay.credential_issued {label, kind, profile, expiry?, reenrolment}`,
  budget group, session scope (section 4.3): a credential was issued for
  one profile of the session's relay, `model` or `github`. It never carries
  the value or a digest of it, and it is not content. `expiry` is absent
  when the credential does not expire; `reenrolment` is true for a second
  issue in the same launch.
- `service.grant_all_started {name, deliver, restart, expires_at}` and
  `service.grant_all_ended {name, cause}`, installation group and scope
  (section 3.5): an all-sessions grant began, and ended `expired`,
  `revoked` or `replaced`.

It also adds one stop cause to `session.stopping`: `credential_unavailable`
(row S3, section 4.3). The custodian issued no credential for the launch,
because the account was removed or expired after the open's checks, so
nothing reached the relay.

Revision 21's client-wire row (section 14.7, decision E1) also adds two
commands, which the kernel reads and no event reader sees: `serves` on
`session.open` (a list of `{name, deliver, restart}`, the owner's only,
each name at most once) and `session.serve {session, name, deliver,
restart}`, making the commands seventeen.

The shapes the note leaves to the schema are this schema's: `expiry` is
optional, `kind` is an open string, and the two new closed lists are
`credential_profile` and `grant_all_end_cause` in `common.schema.json`.

Revision 24 adds one cause to `turn.cancelling`, `tool_limit` (row T4; section
3.10): the turn's tool calls and their results passed their own limit. The turn
then ends `limit`, as at the content limit. It adds the method
`account.add_key`, `added_at` and `added_by` on an account, and `refreshed` on
`accounts.list`. Names the note leaves to this schema: `refreshed`, the
refusal's `member`, and the bounds of a label, of the list of models and of a
value.

Revision 26 adds the methods `account.replace_key` and `account.remove_key`,
and `credential` on `relay.credential_issued`, on an account and in the result
of `account.add_key`. Names the note leaves to this schema: the form of an
identifier, and the second refusal's `member`.

Writes to GitHub (section 4.7) had no form in this schema until now. Revision
21 adds the operation kind `relay` and its classes (`write_class`),
`client_gone` as a cancel reason and as a not-sent cause, the unknown reason
`relay_no_answer` and the locality `remote`. Revision 22 adds the deny reason
`credential_expired`, the cancel reason `authority_changed` and the not-sent
causes `binding_mismatch`, `out_of_scope` and `credential_expired`. Names the
note leaves to this schema: `binding_digest`, the members of `content.write`, the dispatch
target `relay`, and the form of a result's text.

The command lists follow kernel note revision 20, which spells them out: the
refusal codes are section 3.5's code table, in its order, and the methods and
their members are those of `crates/kernel` (`admission.rs`). The kernel's
`Refusal::Unauthenticated` is the caller refusal's `unauthenticated` here,
because step 1 is decided before any command is read. Names the note leaves
to the build: the methods `caller.authenticate` and `command`, the caller
refusal's `already_authenticated`, and the result's `answer` and
`receipt.step`.

## Versioning

This is version 1, marked by `c1` in cursors and `v1` in this path.
Compatible means stricter than additive (contract section 9.1). Readers
refuse unknown types, reasons and members, so any addition is a new version.
The one exception is revision 21's four events, its stop cause and its two
commands above: the accepted contract adds them to version 1's own closed
lists, and this repository's
readers (the crate and the client's list of known types) follow in the same
change.

The provider methods are part of version 1 too. The accepted contract already
had these messages, but this directory did not give their form. They travel
only on a provider's connection, and no build has yet run a tool call over
one, so no reader of version 1 meets a member or method it did not know. From
here on the rule above covers them.

**Revision 23 replaces a member in version 1.** This is not an addition.
`session.set_mode` and `session.set_overrides` lose `expect` and must carry
`expect_policy`, and `session.revoke` loses `expect` with nothing in its
place. The accepted contract changed what these three of version 1's own
commands name, and every sender and reader of them is in this repository and
changes with the schema: the kernel, the transport, the daemon, the gateway's
tests and the web client. A caller that still sends the old form is refused
`invalid`, and its session revision is never read as a policy revision. The
cost: a page loaded before the update cannot change the mode until it is
reloaded.

**Revision 24 adds to version 1**, by the same exception as revision 21: the
accepted contract adds to version 1's own closed lists, and every reader is in
this repository and changes with the schema. The new members are
`accounts.list`'s `refreshed` and an account's `added_at` and `added_by`; the new
cause is `tool_limit`.

**Revision 26 adds to version 1**, by the same exception. The new member is
`credential`, on `relay.credential_issued`, on an account and in
`account.add_key`'s result. A client from before this change refuses each of
the three when it carries the member, so **clients are updated before the
kernel**. A client from this change on reads both: the member is optional, and
an event or an account without it is read as `none`. The kernel sends it from
the change that serves the two new methods.

**Writes to GitHub add to version 1**, by the same exception: the accepted
contract has had them in version 1's own closed lists since revision 22, and
every reader is in this repository and changes with the schema. `turn` and
`tool_call_id` on `op.proposed` are now optional in form, but every tool call
still has both. A client from before this change refuses the events of a
write, so **clients are updated before a relay may hold one**. No relay may
yet.
