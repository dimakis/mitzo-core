# Client wire, version 1: events

What a client of the Mitzo kernel reads: the events, and the methods that read
and subscribe to them. The kernel design note's section 3.12 is the source.
Three kinds of client use it: the Mitzo application, Symposium rooms, and
background services (timers, pull-request triggers, pipelines).

| File | Contents |
|---|---|
| `common.schema.json` | Identifiers, names, digests, origins, principals, the cursor, starting points, the filter, and every closed list of reasons |
| `event.schema.json` | One event as a client receives it: the envelope and, for each of the closed list of types, its `data` |
| `event-methods.schema.json` | `event.read`, `event.subscribe` and `event.unsubscribe`: params, results, the notifications `event.batch`, `event.end` and `kernel.failing`, and the refusal carried as a JSON-RPC error's data |

The Rust crate `crates/client-events` implements the same wire; it is
proposed in its own pull request. Until a test that reads these files lands
with it, nothing in CI checks the two against each other. The lists here
were checked by hand, by validating the crate's recorded events against
these schemas.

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
- An event is delivered only after its record is durable.

## The closed lists

The list of `type`s is closed, and so is every reason list in
`common.schema.json`. A value outside them is a protocol violation by the
kernel, and the judge checks that none is ever emitted. Unknown members are
refused too.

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
| `service:<name>` | The events of the sessions it serves, without content: `data.content` is removed and `turn.content` is not delivered. By default it serves a session whose `session.opening` names `provider:<name>` as the opener. The installation's configuration can also name sessions for it. Installation-scoped events only if configuration allows it. |
| `provider:<name>` | Nothing. A read or subscribe is refused `forbidden`. |
| An agent session | Nothing. It has no client connection. |

- **One name, one caller.** A configured name is one caller, which may
  hold both roles: `service:x` and `provider:x` are the same caller `x`.
  That is why a service serves the sessions its own provider side opened.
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

Section 3.12 says the closed lists of reasons are part of the schemas. The
note does not spell all of them out. These lists were enumerated here from
the transition table's rows, and the kernel core emits exactly these:

| List | Values | From |
|---|---|---|
| `stop_cause` | `launch_failed`, `launch_deadline`, `close`, `restart`, `revoked`, `grant_expired`, `cancel_deadline`, `steer_unresolved`, `protocol_violation`, `harness_lost`, `relay_failed`, `retry` | Rows S3, S4 (with rows 17, 20a, 22, 24, 26, 29, 30, T6 and T10a) and S7 |
| `unavailable_reason` | `not_quiesced`, `membership_unknown`, `self_test`, `relay` | Row S6, step R1. `storage` is never recorded: it reaches clients only as `kernel.failing`. |
| `cancelled_reason` | `turn_cancelled`, `turn_ended`, `session_stopped`, `withdrawn`, `in_band_cancelled`, `deadline`, `provider_disconnected`, `gate_closed`, `result_before_send`, with `not_sent` | Rows 10 and 29 |
| `unknown_reason` | `timeout`, `provider_protocol`, `no_result`, `harness_lost`, `revoked`, `protocol_violation`, `session_stopped`, `kernel_restart`, with `locality` | Rows 13, 16a, 17, 22, 24, 26 and 30, steps R3 and R4 |
| `cancel_cause` | `owner`, `close`, `restart`, `op_deadline`, `content_limit` | Rows T4, 23 and 25 |
| `upstream_refusal` | `credential_rejected`, `credential_expired` | Row B3, which says only "the upstream refused the credential" |

Names this schema uses where the note names no record: `session.mode_changed`,
`session.overrides_changed`, `grant.revoked`, `session.cleaned_up`,
`kernel.started`, `kernel.self_test`, `storage.threshold`, `store.rotated`,
`provider.protocol_violation` and `turn.content`. The recovery event uses
section 5's record name, `session.recovery_released`.

## Versioning

This is version 1, marked by `c1` in cursors and `v1` in this path.
Compatible means stricter than additive (contract section 9.1). Readers
refuse unknown types, reasons and members, so any addition is a new version.
