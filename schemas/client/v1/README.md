# Client wire, version 1: events

What a client of the Mitzo kernel reads: the events, and the methods that read
and subscribe to them. The source is the kernel design note's section 3.12,
as revision 20 states it. Revision 20 is proposed and not yet accepted;
revision 19 governs until it is. Revision 20 adopts this schema's names and
lists, and changes five things that this schema already follows. Three kinds
of client use it: the Mitzo application, Symposium rooms, and background
services (timers, pull-request triggers, pipelines).

| File | Contents |
|---|---|
| `common.schema.json` | Identifiers, names, digests, origins, principals, the cursor, starting points, the filter, and every closed list of reasons |
| `event.schema.json` | One event as a client receives it: the envelope and, for each of the closed list of types, its `data` |
| `event-methods.schema.json` | `event.read`, `event.subscribe` and `event.unsubscribe`: params, results, the notifications `event.batch`, `event.end` and `kernel.failing`, and the refusal carried as a JSON-RPC error's data |

The Rust crate `crates/client-events` implements the same wire. Its tests
check its recorded examples against these lists.

## An event

```json
{"cursor": "c1.42.0", "epoch": 3, "at": 1796950000000,
 "session": "s-1", "session_revision": 7,
 "type": "turn.started", "data": {"turn": "t-1", "origin": "owner", "input_digest": "sha256:…"}}
```

- `cursor` is the event's position: `c1.<seq>.<index>`. `seq` is the journal
  sequence number of the durable step that holds it and `index` is its place
  within that step. A cursor gives one order for the whole installation:
  across sessions, across kernel restarts and across log rotation (sequence
  numbers continue into a new generation). Clients treat it as a token.
- `epoch` is the epoch of the kernel that wrote it.
- `at` is the kernel's clock when the step was written, in milliseconds since
  the Unix epoch. It is information only; order is the cursor's.
- `session` and `session_revision` are present exactly on session-scoped
  events. The revision is the session's revision after the step. A command
  about the session names the revision it expects.
- `command_id` is on every event that a command's step wrote. A caller that
  lost the kernel's answer learns from it whether its command was admitted,
  without sending the command again. Sending it again would admit it if the
  first attempt never arrived.
- An event is delivered only after its record is durable.

## The closed lists

The list of 50 `type`s is closed, and so is every reason list in
`common.schema.json`. A value outside them is a protocol violation by the
kernel, and the judge checks that none is ever emitted. Unknown members are
refused too. A few events tie one field to another, and the schema checks
those too:

- `op.cancelled` carries `reason` (row 10) when `not_sent` is false, and
  `cause` (row 29) when it is true.
- An `op.outcome_unknown` reason matches its `locality`: `external` for a
  Mitzo tool, `local` for a native one.
- `op.reconciled` has `not_applied` only with `failed`.
- `relay.upstream_refused` has `resets_at` only with `limit_reached`.

One set is open. `turn.content` is the display-only envelope of section 3.7,
and its `data.kind` is open: `assistant`, `tool_use`, `tool_result`, `usage`
and `compaction` are named, and a client shows or ignores any other kind.

`event.schema.json` carries `x-mitzo-event-table`, which gives each type's
group (as in section 3.12's table) and scope (session or installation).
Filters use the groups.

## Content

Content is the model's output and tool results, plus tool arguments and the
text of prompts, steers and `fresh` seeds. It lives **only** in a
`data.content` member, or as a whole `turn.content` event.

## Who may read

| Reader | Reads |
|---|---|
| The owner | Everything, content included |
| `service:<name>` | The events of the sessions it serves, without content: `data.content` is removed and `turn.content` is not delivered. By default it serves a session whose `session.opening` names it as the opener (`opened_by` is `provider:<name>`; services and providers share one namespace of names). The installation's configuration can also name sessions for it. Installation events only if configuration allows it. |
| `provider:<name>` | Nothing. A read or subscribe is refused `forbidden`. |
| An agent session | Nothing. It has no client connection. |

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
  When `next` equals `head`, there is nothing more yet. A read examines a
  bounded number of events, so a reader that sees little of the log may get
  an empty page with `next` moved on.
- `event.subscribe {after, filter?}` returns `{subscription, head}`. Events
  then arrive as `event.batch {subscription, events}`, in log order. A
  subscription that starts before the head first catches up from the log,
  then follows events as they are appended.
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
- Refusals arrive as the JSON-RPC error's `data`: `{code, detail?, head?}`.
  The codes are:
  - `invalid`: a malformed request;
  - `forbidden`;
  - `unknown_session`;
  - `cursor_ahead`: the cursor is after the head, so it is not from this log; `head` says where the head is;
  - `limit`: too many subscriptions;
  - `read_failed`: the kernel could not read its log. The detail stays in the kernel's diagnostics.

## `kernel.failing`

When the kernel latches fail-stop on a failed durable write (section 3.10),
it tells connected clients `kernel.failing {reason: "storage"}` and exits. It
records nothing, so this is a transport notice outside the event stream,
with no cursor. After the kernel restarts, clients read from their cursors.

## Where the lists come from

Revision 20 states every list in section 3.12's table of reasons. Revision 19
named only some of them. This schema enumerated the rest from the transition
table's rows, and revision 20 adopted them after checking each value against
the row that writes it. Revision 20 also changed five things, all of which
this schema follows:

- `relay.upstream_refused` has four reasons: `credential_refused`,
  `permission_refused`, `credential_expired` and `limit_reached`. The
  last carries `resets_at` when the provider gives one.
- `op.reconciled` has `not_applied` (row 18).
- `steer.discarded` has a `cause`: `left_over`, `stopped`,
  `kernel_restart` or `refused` (row T9b).
- Events carry `command_id`.
- `op.cancelled` separates row 10's `reason` from row 29's not-sent
  `cause`. The cause is `gate_closed` whenever the gate closed, whatever
  closed it.

The event names that revision 19 did not give are this schema's, and
revision 20 adopts them: `session.mode_changed`,
`session.overrides_changed`, `grant.revoked`, `session.cleaned_up`,
`kernel.started`, `kernel.self_test`, `storage.threshold`,
`store.rotated`, `provider.protocol_violation` and `turn.content`. The
recovery event uses section 5's record name, `session.recovery_released`.

Command refusal codes (revision 20, section 3.5) belong with the client
command schemas, which are not in this directory yet.

## Versioning

This is version 1, marked by `c1` in cursors and `v1` in this path.
Compatible means stricter than additive (contract section 9.1). Readers
refuse unknown types, reasons and members, so any addition is a new version.
