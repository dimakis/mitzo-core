# judge/reference-model

Part of the judge, which is not code-owned: a change goes in its own pull request and merges after the normal gate (see `judge/README.md`). The executable reference model of the operation transition
table (kernel design note, section 3; the public copy is
[`docs/kernel.md`](../../docs/kernel.md)), the scenarios built from
it, and the planted bugs they must catch.

| Path | Contents |
|---|---|
| `src/model.rs` | The model: a pure state machine with no I/O, no threads and no clock of its own |
| `src/model/admission.rs` | Admitting a command (section 3.6): command IDs and receipts, what a message names, callers' credentials and connections |
| `src/model/accounts.rs` | The owner's model accounts (section 4.3): the custodian's store, the calls and commands that change it, and the credential each launch is issued |
| `src/model/calls.rs` | The size of a tool call (sections 3.2, 3.8 and 3.10): the call limit, a turn's tool limit, and what the log, an invoke and an event hold of a call |
| `src/model/events.rs` | Events (section 3.12): reads and subscriptions, who may read, the closed lists, and what a client finds there that needs the owner |
| `src/model/writes.rs` | The writes a session's relay holds (section 4.7): the write grammars, their classes, and rows W1 to W4 with W1a, W2a and W2b |
| `src/model/answers.rs` | How a write ends that the relay has begun to send (section 4.7.1): rows W5 to W7 with W6a and W6b |
| `src/model/rotation.rs` | Rotating the log (section 3.10), and the part of the day's budget a rotation carries |
| `src/adapter.rs` | `ModelAdapter`, which drives the model through the runner's `Adapter` trait |
| `src/adapter/accounts.rs` | Its steps about the accounts |
| `src/config.rs` | The manifest's tool table and the limits of section 3.8, with defaults |
| `src/reserve.rs` | The storage reserve (section 3.10): what each admitted thing may still write, and the space it holds |
| `src/fault.rs` | Planted bugs: one deliberate defect each, named after the row it breaks |
| `table-rows.txt` | Every row of the table, and a derived ID for each rule that has none |
| `scenarios/` | Language-neutral scenarios, one row cited by each |
| `tests/scenarios.rs` | Runs every scenario against the model, every planted bug, and the coverage report |
| `tests/malformed.rs` | A malformed step is an adapter error, never a panic |

It is a member of the `judge/runner` workspace, so CI's judge runner step
formats, lints and tests it. The candidate never builds or links it.

```sh
cd judge/runner
cargo test -p mitzo-judge-model -- --nocapture   # coverage report and planted bugs
```

## Why the scenarios are here and not in `judge/scenarios/`

The live Judge runs `judge/scenarios/` against the candidate with
`judge/table-rows.txt`. No adapter can drive a kernel yet, so any scenario
there would refuse every pull request. The scenarios and their row list are
staged here. When a kernel adapter exists, they move to `judge/scenarios/`
and `judge/table-rows.txt`, and `--allow-empty` goes from `run.sh`.

## Row IDs

Rows with an ID in the note keep it (`1` to `30`, `R0` to `R6`, `T1` to `T10a`
with `T9b`, `S1` to `S11`, `F1` to `F8`, `B1` to `B5`, and the relay's write
rows `W1` to `W8` with `W1a`, `W2a`, `W2b`, `W6a` and `W6b`). Every rule
without a row number has the identifier section 3.13 gives it. Revision 20
adopted the IDs this model had derived and added new ones, and revisions 21,
22, 24, 26 and 33 added more; the prefix names the rule's section: `CMD-` and
`ROLE-` for the command and role tables, `CALL-whole` (3.2), `OPEN-`, `ORIGIN`,
`INPUT-ID`, `STEER-`, `START-kind`, `SERVE` and `GRANT-ALL` (3.5), `ADM-` for
admission (3.6), `UNK-` (3.7), `LIM-` (3.8), `GATE-`, `MODE-` and `CLOCK-`
(3.9), `STO-`, `ROT-`, `LIM-tool-content` and `CALL-one-copy` (3.10), `POL-`
(3.11), `EV-` and `READ-state` (3.12), `B-`, `ENROL`, `ENROL-` and
`RELAY-key-back` (4.3), `W5-not-applied` (4.7.1), `GRAM-` and `GRANT-ruleset`
(4.7.2), `BIND` (4.7.3), `RENEW` (4.7.4), `HELD-client` (4.7.5), `NPM` (4.7.6),
`NI1` to `NI12` (4.7.7) and `HOLD-` (5).

A row that must not be encoded here is listed as `reserved`. No scenario may
cite it, and the coverage report lists it apart. The note reserves `S10`
(until the boot identity is checked). The others are rules of revisions 22
and 24 about bytes on the wire, a real client or a real App, which this model
cannot show; `table-rows.txt` names who tests each. The model has all
of the relay's write rows, but for a stop with a released write (below). The
`fresh` start kind, reserved in revision 19, is cited as `START-kind`.

The test fails unless the uncovered rows are exactly the `PENDING` list in
`tests/scenarios.rs`. Each pull request that adds scenarios removes the rows
it covers, so the list grows only when the note adds a rule.

## The scenario vocabulary

A kernel adapter implements the same actions against a real kernel and its
scripted harness and providers, and renders what it observes in the same
strings.

Defaults: session `s1`, provider `mitzo`, report `via = "hook"`.

**Setup.** `config` (must be the first step) sets limits and deadlines in
milliseconds: `approval_expiry`, `provider_deadline`, `native_deadline`,
`cancel_deadline`, `launch_deadline`, `steer_deadline`,
`max_pending_approvals`, `max_in_flight`, `steers_per_turn`, `query_answers`,
`containment_retries`, `result_bound` and `content_limit` (in units of
content), `call_limit` and `tool_limit` (in bytes: one call, and a turn's
calls and results), `page_bytes`, `delivery_bytes` and `buffer_bytes` (the
bytes in a page of events, in a delivery and in a subscriber's buffer; each
has to hold the largest event), `relay_profiles` (how many profiles a session's relay serves),
`paid_starts` (the further kernel starts kept paid for), `count_every` (N
of section 4.3: a budget count is written every N requests),
`subscriber_buffer` (in events), `max_subscriptions` (live at once, for each
caller), `installation_events` (the services that may read installation
events), the relay's settings below, `providers` (the configured names, which act as providers and as services),
and `interrupt_stops_tools` (the manifest's capability, rows T4 and 30; on
by default here so that most scenarios see the ordinary row T4, though the
note's manifests declare it off until an admission shows otherwise).
`start {mode, overrides, serves, turn, grant_expires, grant, account}` opens a session,
releases its launch and submits turn `t1`. `grant_expires` is when the
session's grant ends by itself, in milliseconds from now; without it the
grant has no expiry. `grant` is what the session's network grant asks for, a
table from a repository's name to `read` or `write`; without it the grant
names no repository. `account` is the account the session runs on ("The
owner's accounts", below).

For the relay's writes, `config` also sets `repositories` (a table from a
repository's name to the check record its configuration entry holds,
`GRANT-ruleset`: `passed`, for this repository's numeric ID and this App;
`failed`; `other_repository` or `other_app`, a pass for another; `none`. By
default `app` is `passed`. A repository it does not name has no entry),
`write_expiry` (the manifest's expiry for a write's approval) and
`admitted_hold`, which caps it, both 150 seconds by default,
`writes_per_hour`, `held_installation` (the cap on all held bodies, in
bytes) and `credential_life`: the judge's credential issuer gives each launch
a block that expires that long after the launch and then refuses to renew it.
Without it every block is renewed in time. The profile's caps are the note's:
no key changes them.

**Commands.** `session.open {session, mode, overrides, serves, caller,
opened_for, args, grant_expires, grant, account}` (`grant` and `account` from
the owner only),
`turn.submit {turn, caller, for_call,
start, seed, size, seed_size}`, `turn.steer {turn, steer, caller, for_call,
instance, size}`, `turn.cancel {turn}`, `session.close`, `session.restart
{instance, start, seed, seed_size, account}`, `grant.revoke`, `session.mode {mode}`,
`session.overrides {tools}`,
`session.budget {value}`, `session.retry`, `session.abandon`,
`approval.approve {call, other_approval}`, `approval.reject {call}`,
`op.acknowledge {call}`, `budget.cap {value}` (the installation's daily cap;
no `value` removes it). Every command takes `caller`: `owner` (the
default), `provider:<name>` or `service:<name>`, a configured name. Only a
submit, a steer and a provider's open may come from a provider or a
service; anything else from them is refused `forbidden` (the role table).
The kernel sets a turn input's origin from the caller and from `for_call`,
never from the payload: a provider names the operation it serves in
`for_call`, and a provider's or a service's input goes only to a session
where its name holds `deliver`, which the model gives when its provider side
opened the session or the owner's open names it in `serves`. A provider's
`session.open` names the operation it serves in `opened_for`, and `args` is
the child's configuration, compared with that operation's arguments.
`instance` names the instance a steer is for, or the one a restart that
only stops ends. `start` (`resume` or `fresh`) and `seed` (a label that
stands for the seed's digest) patch the pending launch configuration
(section 3.5, the start kind), and so does a restart's `account`. Session and
steer labels are the judge's handles: an owner's command naming a session no
step opened, or a steer label already used, is a malformed scenario, not a
refusal. The same holds for a label left behind in an earlier generation of
the store: it names what it named, and nothing new.

**A command's message.** Any command also takes what section 3.6 checks
before the command itself:

| Input | Meaning |
|---|---|
| `id` | The command ID. A command without one has an ID no other has. The same command sent again with the same ID **is the same message**: it names the session revision, the policy revision, the instance and the generation it named the first time, and its labels are the ones it had. Any other input under that ID is another payload |
| `stale = true` | It names the session revision before the current one. For the commands that name one: a submit, a close, a restart that names no instance, a budget change, a retry and an abandon |
| `seen` | The message was written from the read kept under this name. For the same commands, instead of `stale`: it names the session revision on the last event about the session there. For a change of mode or of the overrides, instead of `policy`: it names the policy revision that read tells, which is the one on the last `session.mode_changed` or `session.overrides_changed`; a scenario where the read tells none, or where a `grant.revoked` came later, is malformed. For a revocation, which names neither, it says only when it was written: an adapter sends whatever its wire has a revocation name, as of that read |
| `policy` | It names the `current` policy revision, or the one `before` it. A submit or a steer without it names none. A change of mode or of the overrides names the current one without it, and `none` leaves it out of the message |
| `malformed = true` | It does not fit the schema |
| `for_owner = "another"` | It names another owner |
| `connection` | The connection it comes on, instead of `caller`: the caller is the one the connection authenticated as |

`size` is a prompt's or a steer's length and `seed_size` a seed's, in units
of content, 0 by default.

**Connections and credentials.** `client.connect {connection, credential}`
replies `ok`, or `unauthenticated` for a credential the kernel does not
accept. A command on such a connection is answered `unauthenticated`,
whatever it says, and one on a connection that has closed `disconnected`:
these two are the seam's words, not codes of the closed list.
`client.disconnect {connection}` is a client going away. The scenario
starts with one credential for each configured caller, labelled like the
caller (`owner`, `provider:mitzo`, `service:mitzo`). `credential.add
{caller, credential}` and `credential.remove {credential}` are the owner's
local commands at the machine; with a `connection` they are messages on the
wire, where no such message exists: `invalid`, if the connection
authenticated.

`store.rotate` is the rotation command (section 3.10). It is daemon-local,
so it takes no `caller`. Every command names the store generation it is for;
a scenario's names the current one unless it says `old_generation = true`,
which names the one before. That is how a command first sent before a
rotation looks when it is sent again, and it is refused `stale` even when
its session was left behind.

**The owner's accounts** (section 4.3). A session runs on the `account` its
open names. One whose open names none runs on an account of the judge's own,
which the adapter makes; it leaves that account and its
`relay.credential_issued` out of every observation.

These come on a client's connection, so they take `caller` or `connection`,
and `malformed`. They are no commands, and take no `id`:

| Action | Reply |
|---|---|
| `account.add_key {label, kind, makes, value, looks_like, models}` | `added`; `added not_ready` for `ready: false`; or a refusal |
| `account.replace_key {label, credential, makes, value, looks_like, models, at_issue}` | `replaced`, or a refusal |
| `account.remove_key {label, credential, at_issue}` | `removed`, or a refusal |
| `accounts.list` | `{ accounts = [...], refreshed = true }`, or a refusal |

`account.enrol`, `account.replace` and `account.remove` are the Mac's own
commands, with the same inputs and the same words for a reply. They have no
caller, and work while the kernel is down. `account.enrol` also takes the two
subscription kinds, which need `expires`, in milliseconds from now;
`account.replace` needs it too if the credential it names is a subscription,
and an API key never has one. `account.enrol` with `without_id = true` stands
for an account saved before credentials had IDs.

| Input | Meaning |
|---|---|
| `label` | The account's label, `main` by default |
| `kind` | `anthropic-api-key`, the default, or `openai-api-key` |
| `makes` | The judge's label for the credential that the change makes, if it is made. IDs are random, so an adapter learns the ID from the answer, or from the accounts read, and writes this label in its place. A label belongs to one step: only the same step sent again has it too, and if that makes another credential, the label is the newest one's |
| `credential` | The credential the change names: such a label, or `none` |
| `value` | The judge's label for the key itself, by default the one in `makes`. An adapter makes a value of its own for each label |
| `looks_like` | The kind that the value's prefix shows. Without it the value fits the account's kind |
| `at_issue = true` | The change arrives while a launch is asking for its credential, and the custodian takes it first. It waits for the next launch on a named account, so the step has no reply. An adapter's custodian makes the change when it is asked to issue, before it answers |

An account is written as `main kind=anthropic-api-key state=usable
credential=k1 at=0 by=client models=m1,m2`: `at` and `by` (`mac` or `client`)
are the time and the way, and what an account does not have is left out. One
that the kernel's view has as `not_enrolled` is left out whole.

`custodian.status {answers}` makes the custodian stop answering
`account.status`, or answer again; it still writes and issues.
`custodian.fail_write {says, wrote}` makes its next write go wrong: it says
`failed`, having written nothing, or says `nothing`, and then `wrote` tells
whether the change is in its store.

`observe.relay {session, instance}` returns `{ value = "k1" }`: the label of
the key that the relay of that launch was given, by default the newest launch,
or `none`. It is what the judge's relay received, and
`relay.credential_issued` is what the kernel says of it. An instance that was
never launched is `none` too.

**Reading events** (section 3.12). `event.read {session, groups, after, keep,
show}` returns `{ events = [...] }`, everything up to the head: an adapter
whose kernel answers in pages reads them all. With `pages = true` it returns
`{ pages = [[...], [...]] }` instead, the events of each page, without a page
that has none. `event.subscribe
{subscription, session, groups, after, keep}` replies `ok`, and
`subscription` is the judge's label for it. Both take `caller` or
`connection`, as a command does, and `malformed`; a refusal is the `reply`.
A subscription made with `caller` is on a connection of its own, which lives
as long as the kernel does.

| Input | Meaning |
|---|---|
| `after` | `start`, `head`, `ahead` (a cursor past the head), or a name an earlier answer was kept under |
| `keep` | Keeps the answer's cursor under a name: past everything the read examined; for a subscription and for `cursor_ahead`, the head; for `history_rotated`, `first_cursor`. No other refusal carries one |
| `groups` | The groups of section 3.12's table: `session`, `turn`, `operation`, `budget`, `recovery`, `content`, `installation`. None named is all of them |
| `show` | Members of the event to render beside its record: `epoch`, `at` and `command` in front of it, as `[epoch=1 at=0 command=m1] `, and `content` (what the `content` member holds: `prompt`, `steer`, `arguments` or `result`), `arguments` and `launch` (`parameters`, or only their `digest`) after it. `arguments` is what a tool call's `op.proposed` carries: `whole` is every byte of what the harness reported, and its digest; `cut` and `digest` are less. An adapter compares them |

An event is written as its record is in `observe.log`. The order of events
inside one step is not specified, so an adapter sorts them there too.
`kernel.self_test passed=<true or false>` is an event, and `observe.log`
leaves it out because the note does not say in which of recovery's steps it
is written. The log
begins with the first kernel's own `kernel.started` and `kernel.self_test`,
before the scenario's first `start`.

`subscriber.reading {subscription, reading}` makes the judge's client stop
taking what it is sent, or take it again. `observe.delivered {subscription,
show, read_on}` returns `{ events = [...] }`, what it was delivered since the
last call; with `read_on = true`, followed by what a read finds from where the
client resumes, so that a scenario does not depend on how many events were in
flight. `observe.deliveries {subscription}` returns `{ most_calls = 1 }`: the
most `op.proposed` events that came in one delivery, of the deliveries whose
events `observe.delivered` has not returned yet. How a kernel divides events
over deliveries is its own affair, within the bound.
`observe.subscription {subscription}` returns the `state` its client
knows: `live`, `ended` with a `reason`, or `gone` when the connection closed
without one. A client that is not reading has not heard, so there it is a
malformed scenario. `rules.change {installation_events}` changes the read
rules. `kernel.stop` stops the kernel in good order: every action replies
`kernel_down` until a `kernel.restart`. `storage.fail_read` makes the next
read of the log fail.

`observe.needs_owner` returns `{ needs = [...] }`: what waits on the owner,
worked out by the judge's client **from an owner's read alone**, as an
application would. An adapter uses the same fold over the kernel's events.
An item is `approval c1 expires=<time> shown=<at-risk operations>`,
`expired c1`, `outcome_unknown c1 reason=<reason> answer=<query answer>`,
`hold s1 shown=<at-risk operations>`, `unavailable s1 reason=<reason>` or
`self_test failed`. The rows of the note's table that are the refusal of a
command have no item, those on budgets come with rows B1 to B5, and the
store's bound with reading 37. `observe.outside_lists` returns
`{ events = [...] }`: every event so far whose type, or a value in it, is on
none of section 3.12's closed lists.

**The scripted harness.** `harness.report {call, tool, via, args, size, ends,
long_id, instance}`,
`harness.result {call, error, digest, size}` (`size` is the result's full
length in units, 0 by default, and `digest` is the full content's),
`harness.content {size}` (output streamed during the turn),
`harness.withdraw {call}`,
`harness.turn_result {error, input}`, `harness.input {input, event}` (an
input was `queued`, `started`, `completed` or `cancelled`, or the harness
`refused` it and will never run it, row T9b),
`harness.announce {input}` (a turn was announced), `harness.exit`,
`harness.violation`, `harness.unknown {display_only}` (a message the kernel
does not know, inside an envelope the schema marks display-only or not),
`harness.reading {reading}`. A turn's input ID is its
own ID; a turn begun from a steer has the steer's ID as both.

How large a reported call is:

| Input | Meaning |
|---|---|
| `size` | The bytes of its canonical operation, its tool's name and its arguments, in the encoding its digest is taken over (section 3.8): at least 256. An adapter fills an argument until the call has exactly that size. A call without it is small: its whole record is no larger than a control record |
| `ends` | The judge's label for the call's last bytes. Two calls with the same `size` and another label differ there, and nowhere before |
| `long_id = true` | Its tool-call ID alone is larger than a control record |

`harness.echo {call, size, result}`: the harness's own output names that call,
or with `result = true` its result, beside the report. An adapter's harness
writes it as the real one does, among the model's output. It may come before
the report. `harness.calls_until_denied {call, tool, size}` reports native
calls `call.1`, `call.2` and so on, each ended by its result before the next,
until one is denied, and returns `{ admitted = true, denied = "capacity",
recorded = true }`: whether any was admitted, the reason at the end (`none` if
200 calls went by, or one got no answer), and whether the log has the three
records of each admitted call, in order, and no others. It reads the log, as
`observe.log` does, and the scenario reads what came before first. None of
the labels may be in use. How many were admitted depends on the kernel's
record sizes, so it does not say.

**A scripted provider.** `provider.result {call, ok, not_applied, digest,
size, provider}` (`not_applied`: the provider holds a durable no-apply record,
rows 12 and 18),
`provider.violation {call}`, `provider.disconnect`, `provider.connect
{credential}` (its first credential, if none is given),
`provider.reading {reading}`, `provider.query_answer {call, answer}`.

**The session's relay.** `relay.ask {session}`: the relay asks to forward one
model request (row B1). The reply is `yes`, or `no` and the reason, for
example `no daily_cap`.

`relay.write {session, call, push, operation, author, repository, size,
instance}`: a client in the session has sent the relay a write, and the relay
has parsed it and has its body. `call` is the judge's label for the relay's
request ID, and names the operation in every action that takes a `call` from
the owner and in every observation. The step says what was asked and never
its class, which is part of what is tested:

| Input | Meaning |
|---|---|
| `push` | The commands of a push: `create`, `update` or `delete`, and a full ref, as `update refs/heads/topic`. An adapter makes the object IDs: the old one is all zeros for a `create`, the new one for a `delete`. The protected ref is `refs/heads/main` |
| `operation` | An API write, instead of `push` (below) |
| `author` | Who opened the pull request a comment, an edit or a review is for: the `agent` principal (the default) or `another` |
| `repository` | The repository's name, `app` by default |
| `size` | The body's length in bytes, 1 by default |
| `instance` | The launch whose relay asks, by default the current one |

The operations are the rows of section 4.7.2's table, and an adapter uses any
request the capture lists for each: `open`; `comment`, `reply` (to a review
comment), `resolve_thread`, `unresolve_thread`, `edit` (title or body),
`mark_ready`; `review_comment` and `request_changes`. Refused by name:
`merge`, `auto_merge`, `enqueue`, `ruleset`, `branch_protection`, `secret`,
`variable` and `approve` (a review). On no list: `close`, `reopen`,
`convert_to_draft`, `change_base`, `request_reviewers`, `assign`, `label`,
`project`, `issue`, `release`, `workflow_run`, `repository_settings`,
`collaborator`, `deploy_key` and `webhook`.

The reply is what the client meets first: `held`, if the write is an
operation (its body is held, for an instant or until the owner answers), or
`no` and the reason, from row W1a or from the grammars. A refusal is counted
as `write_refused_<reason>`.

What the relay does with a write it holds:

| Action | Meaning |
|---|---|
| `relay.reading {session, reading}` | The relay stops reading its control channel, or reads again. Meanwhile a release stays queued at the gate. What the relay itself reports still arrives |
| `relay.client_gone {call}` | The relay reports that the client of that write has gone. Before the dispatch that ends the write (row W3), and so it does while the release is queued (row W2a). Once the release has left it changes nothing: only the relay's report that it did not send the write says so (section 4.7.1) |
| `relay.not_sent {call, cause}` | `relay.not_sent` for a released write (row W4). `cause` is `client_gone`, or what the relay's own check at release found: `binding_mismatch`, `out_of_scope` or `credential_expired`. The fifth cause, `gate_closed`, goes with a stop and is reserved (below) |
| `relay.sent {call}` | The relay has begun to write that released write to the provider. It is no outcome and nothing is recorded; from here on the write can not end as not sent |
| `relay.answer {call, ...}` | The provider's own answer, as the relay reports it (rows W5, W6a and W6b): one of the answers below |
| `relay.upstream_lost {call}` | The relay lost its connection to the provider before an answer (row W6) |

An answer is one of:

| Input | Meaning |
|---|---|
| `refs` | Git's report on a push, with HTTP status 200: `ok` or `ng` for each of its refs, as `{ "refs/heads/a" = "ok", "refs/heads/b" = "ng" }` |
| `data`, `errors` | A GraphQL answer, with HTTP status 200. `data` is what that entry holds: `result`, the mutation's result; `null_result`, null in the result's place; `null`, null as a whole; or `absent`, no such entry. `errors` lists each error's type (`NOT_FOUND`, `FORBIDDEN`, `UNPROCESSABLE`, `INTERNAL`, `TIMEOUT`), or `unlisted_code` for a code that the profile does not have on its closed list |
| `status` | Any other answer, by its HTTP status |

A scenario gives an answer only where the kind of request is certain. `reply`
is asked for by REST, so it alone has a 2xx `status`. `open`,
`resolve_thread`, `unresolve_thread`, `edit` and `mark_ready` are asked for by
GraphQL, so they alone have `data`. The other operations have a route of each
kind, and take neither. Any write can get a `status` that is not 2xx. The
closed list of codes that show that a mutation never ran is empty until one is
captured (`W5-not-applied`, case (b)), so no scenario has a code that is on it.

**Reserved: a released write whose session stops.** Rows W4 and W6 can be read
two ways about when such a write gets its outcome, and a later revision of the
note is to settle it. Until then no scenario encodes one of these, and
`relay.not_sent` refuses the cause `gate_closed`:

- the gate closes while the relay holds a release it has not begun, and the
  relay reports it not sent;
- the relay had begun to send, and its final report does not list the write;
- the relay had begun to send, and the connection is reported lost before the
  final report;
- the relay never sends its final report;
- the relay contradicts itself about one write, and then answers another.

A release that is still queued at the gate when it closes is not one of them:
row W2a settles it.

**Seams the judge owns** (section 7.1). `clock.advance {ms, timers_late}`
(the clock starts at a midnight in the installation's time zone; with
`timers_late = true` the time has passed and the kernel's own timers have
not fired yet, so what fell due is still pending when the next step arrives,
and nothing can be observed before that step),
`launch.ready`, `launch.failed`,
`containment.report {result, reason, cleanup_fails}`, `relay.fail`.
`reason` goes with `unavailable`: `not_quiesced` (the default) or
`membership_unknown`.
`cleanup_fails` makes that many marker removals fail, starting with this
one. `storage.fail_write {kind, after}` makes the write after `after` more
successful ones fail, leaving `absent`, `torn`, `kept` (written, the flush
failed) or `ack_lost` (written and flushed, the acknowledgement lost) on the
judge's storage device. A rotation is several writes to a disk and one
commit, the rename, so here the fault applies to the rename and not to the
temporary file: after `absent` or `torn` it is not on the device (a temporary
file may be, and is thrown away) and the old generation is in force; after
`kept` or `ack_lost` it is, and the new generation is in force.
`storage.fill {leave, short}` sets the store's
bound so that its free space, neither written nor set aside, is exactly
`leave` less `short` units. `leave` is a table of `records`, `receipts`,
`results` (each at the result bound) and `contents` (each a whole turn's
content at its limit), every one at its maximum size, and `bytes`, for tool
calls; `{}` is a store at its bound. Until a scenario fills the store it has room for everything.
`kernel.restart {unavailable, self_test, corrupt, raise, call_limit, page_bytes,
delivery_bytes, buffer_bytes}`
restarts the kernel from what is on that device: `unavailable` lists the
sessions whose containment cannot be shown quiesced, `self_test = false`
fails the start-up self-test, and `corrupt = true` makes a record other
than the tail unreadable. That record stays on the device, so every later
`kernel.restart` also finds the log untrusted (step R0). `raise` is the
space added to the bound before the log is read. A start that cannot pay for
its own recovery pass replies `store_full`, writes nothing, and every later
action replies the same until a start with a higher bound. The last four are
limits that the owner changed while the kernel was down, and one that is not
named keeps its value. A start whose bounds cannot carry a call at the call
limit replies `config_refused`, a word of the seam, writes nothing, and every
later action replies the same until a start that can. While a kernel is fail-stop every action replies
`kernel_down`, and the call whose write failed replies `storage_failed`.

**What a step returns.** A command or message returns a table with `reply`
(the caller's receipt or refusal code) when the action has a caller, and
`sent` (what left the send gate during the step) when anything did. A key
is present only when it has a value, so `expect = {}` means "no reply and
nothing sent". A message from the scripted harness on a channel the kernel
no longer reads replies `detached`. The gate keeps order within one
destination and none between destinations (section 3.9), so `sent` is
grouped by destination, destinations in name order, each destination's
items in the order it received them. What left the gate is what the
judge's witnesses received:

| Witness item | Meaning |
|---|---|
| `harness allow c1 hook` | An allow for that report of call `c1` |
| `harness deny c1 hook <reason>` | A deny, with the row's reason |
| `harness deny c1 hook too_large size=262145 limit=262144` | The same for a call over the call limit: the answer gives its size and the limit. Where the limit is another one (reading 65) the numbers are left out |
| `harness pass c1 hook` | A Mitzo tool's hook or permission request let through, creating no operation (section 2) |
| `harness result c1`, `harness unknown c1`, `harness not_run c1` | A Mitzo tool's result, "outcome unknown, do not retry", or "not run", on its in-band call |
| `harness result c1 truncated` | The result cut to the result bound, with the truncation notice |
| `harness prompt t1`, `harness interrupt t1` | A turn's prompt, and the interrupt for it |
| `harness prompt t2 seed=sd1` | A first prompt with a `fresh` seed in front of it, in the same input |
| `harness steer st1` | A steer written to the instance |
| `relay release w1 binding=same` | `relay.release` for that write. An adapter compares the digest it carries with the wire binding the relay reported and `op.proposed` holds, and writes `same`, or `other` if either differs |
| `relay refuse w1 <reason>` | The relay is told that a held write will not be sent: it deletes the body and refuses the client. The reason is a deny's, or `authority_changed` (row W2b). An adapter leaves this out for a write the relay has given up itself: one it reported not sent, or whose client it reported gone |
| `mitzo invoke c1`, `mitzo cancel c1`, `mitzo query c1` | An invoke, a request to cancel, and `provider.query`, to the provider named first |

**Observation.** `observe.log` returns `{ steps = [[...], ...] }`: the
durable steps written since the last `observe.log`, each a list of records.
The order of records inside one step is not specified by the note, so each
step's records are sorted. `observe.records` returns the same records as
one sorted list, for checks that should not depend on how records are
grouped into steps; recovery's steps R0 to R6 are checked this way, since
the note does not say how they are grouped. The judge reads its storage
device's bytes, so both observations work while the kernel is down.
Both leave out the day's count (`budget.day_count`, kernel-internal) and
receipts, which `observe.receipts` returns as
`{ receipts = [...] }`: for each receipt written since the last call, the
command and the other records of the receipt's durable step, sorted, for
example `turn.cancel with turn.cancelling t1 cause=owner`. `observe.op {call}`, `observe.session`,
`observe.turn {turn}`, `observe.steer {steer}` and `observe.hold` (the at-risk operations no release
covers) return state. A closed session a rotation left behind is `none`.
`observe.call {call}` returns `{ recorded = "whole", copies = 1, results = 1,
invoked = "whole" }`: what the call's `op.proposed` holds of it, `whole`,
`cut` or `digest`, or `none` if there is no such record; how many records of
the log hold the call; how many hold its result; and, once an invoke has left,
what the provider was sent. An adapter compares bytes, in the log's records
and at the scripted provider. A scenario asks it about a call that it gave a
`size`, and about a result that is not empty.
`observe.session_id` returns `{ new = true }` if no earlier session of the
installation had the ID the kernel gave this one. `observe.counter {name}` returns something the note
says is counted and not recorded (for example `steer_completed_unqueued`,
row T9a, `steer_refusal_dropped`, row T9b, `earlier_generation`, a
message about an operation from before a rotation, `repeat_result`, the same
answer again, row W6b, and `late_result`, an answer after the owner's
acknowledgement, row W7). `observe.notices` returns
`{ notices = [...] }`: what connected clients were told from memory since
the last `observe.notices`, which is not an event and has no cursor
(section 3.12). The only notice is `kernel.failing reason=storage`, sent
when the kernel goes fail-stop (section 3.10, point 5; trace F4).

Records are written `<kind> <subject> key=value ...`, for example
`op.cancelled c1 reason=not_sent cause=turn_cancelled`. A violation is
recorded under the sender's own record kind (sections 3.2 and 3.12):
`adapter.protocol_violation s1 instance=1` names the harness instance and
belongs to its session; `provider.protocol_violation mitzo` names the
provider and belongs to the installation. Field values come from the closed
lists of section 3.12: for example the `not_sent` causes
`result_before_send` and `provider_disconnected`, the `steer.discarded`
causes `left_over`, `stopped`, `kernel_restart` and `refused`, and on
`op.reconciled` the field `outcome` (`completed` or `failed`).
`not_applied`, which goes with a failure only, is written
`not_applied=true` on `op.failed` and `op.reconciled`. `session.opening`
carries `account=` when the open names one, `serves=` when the owner's open
grants `deliver`, `grant=` when its network grant names a repository (`grant=app:write,docs:read`, by name, with
the permission as the kernel reduced it), and, for a relaunch, the pending launch configuration it launched with (`start=`,
`seed=`, `seed_origin=` and `account=`); `resume` with nothing pending is the default
and is left unwritten, and so is the mode on a relaunch, which is the
session's. `session.restart_requested` carries the whole
pending configuration after its patch. A result over the bound is recorded
with `truncated=true length=<full length> digest=<digest>`, and a turn's
content as `turn.content t1 size=<units recorded>`.

The issue of a credential is `relay.credential_issued s1 label=main
kind=anthropic-api-key profile=model credential=k1`, with `expiry=` where the
credential has one. A model credential is issued once for a launch, so
`reenrolment` is always false and is left out.

A relay's write is proposed as `op.proposed w1 class=R-push repository=app
refs=create:refs/heads/topic turn=t1`: its class, and what its canonical
operation says of the target. A push has `refs=`, each command in order as
`create:`, `update:` or `delete:` and the ref, or `move:` for a tag that is
neither created nor deleted; an API write has `operation=` and, where there is
one, `author=`. `turn=` is there if a turn was running. Its answer is recorded
as the operation's result: `op.completed w1 status=200
refs=ok:refs/heads/a,ng:refs/heads/b` has the HTTP status, and for a push what
became of each ref, in the order of the push.

A rotation's records name things a scenario cannot know, so the adapter
compares them and writes what it found:

| Record | Fields |
|---|---|
| `store.rotated generation=2 previous=last` | Generations count from 1, the one the scenario starts in. `previous=last`: the digest is that of the old generation's last record; `other` if not |
| `store.carried_epoch epoch=1 next_session_id=unused` | `unused`: no session has had that ID or a later one; `used` if one has |
| `store.carried_budget cap=50 day=0 count=2` | `day` counts the midnights since the scenario started; `none` where there is no cap or no accounting day |
| `store.carried_abandoned s2 markers=same boot=same port=same` | Each field is `same` if it is the one the session's last launch recorded; `none` if it is missing |

**What a scenario may rely on about space.** Only what the note fixes: the
reserve's formula, and that a record takes no more than its maximum size. A
kernel's records are smaller than their maximum, so it has a little more
free space after a write than the model, which counts each at its maximum.
So a scenario tests an exact boundary only straight after a `storage.fill`,
and otherwise leaves a margin. `no_scenario_depends_on_the_record_sizes`
runs every scenario under other maximum sizes. The model also checks itself:
a scenario fails if the model writes a record that nothing had paid for,
writes about something that gave its reservation back, or goes over the
store's bound, and if it writes an event type or a value that is on none of
section 3.12's closed lists, lacks one the record needs, or has two that do
not go together (a cancel's reason and cause, an unknown outcome's reason and
where its effect may be, `not_applied` without a failure). A relay's write has
lists of its own, since some values are for kind R only and others never are.
A scenario also fails if the model counts an `invariant_violation`: the
kernel's check at dispatch found that its own records contradict each other
(section 4.7.3, items 3 and 7). An adapter reads that from the kernel's
diagnostics at the end of every scenario.

## Readings

Revisions 20 and 21 settled the questions this model had left open against
revision 19. The model follows the contract as it stood at revision 23, for
every part it has, and of revisions 24, 26 and 33 what is said
below. Revision 22 changed only the relay: its writes (kind R),
of which the model has the part said under "Row IDs", and the renewal of its
credentials, which the relay's and the kernel's own tests cover (`RENEW`).
Revision 23 settled reading 26:

- **What takes authority away.** A revocation names only the session and the
  store generation, so within its generation it is never `stale`
  (`adm-revocation-outlives-a-turn-start`,
  `adm-revocation-outlives-a-turn-end`). A change of mode or of the
  overrides names the policy revision, and must. Turns do not move it, so a
  busy session cannot outrun the change (`mode-change-outlives-a-turn-start`,
  `mode-change-outlives-a-turn-end`), and an old "Auto" cannot undo a newer
  "Ask" (`mode-change-delayed-auto-is-stale`). Another policy change in
  between makes it `stale` (`pol-change-names-the-policy-revision`).

Of revision 24 the model has the owner's keys (`ENROL-key`) and the larger tool
calls:

- **One call is at most the call limit**, and is refused over it, never cut
  (`lim-call-size-*`). `too_large` has its place in row 1a's order
  (`op-too-large-in-row-1as-order`).
- **What is asked, approved and run is one record** (`call-whole-*`), and the
  only copy of the call (`call-one-copy*`); row 4's record names the operation
  and does not repeat it (`op-dispatch-names-the-call`).
- **A turn has a tool limit beside its content limit** (`lim-tool-*`), with a
  cause of its own in row T4 (`turn-tool-limit-when-interrupt-cannot-stop`).
- **A larger call sets nothing more aside.** One history runs under two call
  limits (`sto-call-under-a-*`), and trace F8 at the bound
  (`f8-large-call-at-the-bound`).
- **The owner can read all of a call before answering** (`ev-call-*`).

Other tests have to show the rest: that the bytes are the same bytes, which is
an adapter's comparison here; the size of a real call in the digest's encoding;
what a real harness does with a call at the limit (admission suite 4); and that
an application does not offer Approve for a call it can not show.

Of revision 26 the model has all that a kernel shows:

- **A late or repeated change is `stale`.** A replacement and a removal name the
  credential they change (`key-late-change-is-stale`), also after a removal and a
  new add under the same label (`key-late-replacement-after-removal-and-add`,
  `key-late-removal-after-removal-and-add`), and whichever of two devices, or a
  device and the Mac, comes second (`key-two-devices-one-wins`).
- **A launch never uses a credential that was replaced or removed before its
  issue.** The scenarios make the change before the submit, between the submit
  and the issue, and after the issue (`in-use-*`).

Other tests have to show the rest, because this model can not: that the value is
found nowhere but in the custodian's store; that two changes which truly run at
once are taken one after the other; and that a crash in the middle of a rename
leaves one of the two files. Of `ENROL-notice` the model has the two signs that
the kernel gives, the accounts read and the chat's log; the notice on the
owner's other devices is the application's.

Of revision 33 the model has the mark "asks until allowed", on `mitzo.mail`. It
asks in every mode (`pol-mitzo-asks-until-allowed`) until the owner names it on
the session's grant, and again once it is taken back
(`pol-override-allows-until-taken-back`). A session opened later starts without
it (`pol-override-is-the-sessions-own`). A call whose outcome is unknown makes
the next one ask all the same (`op-hold-asks-for-an-allowed-tool`).

What revisions 20 and 21 settled:

- **Row 26 and row T7.** Row 26 ends the turn by row T7: `{failed}`, or the
  reason of its cancel if the turn was already `cancelling`.
- **Row 20.** A harness instance that contradicts its own recorded result
  gets `adapter.protocol_violation` with `session.stopping` (row S4), and
  the session stops. A provider that sends anything but an identical repeat
  gets `provider.protocol_violation`, and its connection is dropped. Row 20a
  drops a provider's connection the same way.
  `op-contradicting-repeat-is-violation` and
  `op-provider-contradicting-result-drops-connection`.
- **Row 17's reason** is `{no_result, local}`, as row 16a's.
- **Row 1a's order** is the order row 1a now gives. A session that is not
  `open` is `no_running_turn`; `limit` counts pending approvals only when the
  proposal would wait for one (`op-pending-limit-only-when-asking`).
- **A native result before the operation was decided** is a result that no
  allow explains (section 3.2, notes): a violation, and the session stops.
- **Withdrawing a Mitzo tool call whose outcome is unknown** is row 20b.
- **Row 28.** The kernel asks again when the provider next connects, up to
  the configured number of answers, and never on a timer.
- **Row 7** denies `{provider_unavailable}` when that is the only failure,
  as row 5 does (`op-approval-fails-revalidation`).
- **Row 18 writes no `late`.** Revision 21 drops it: every `op.reconciled`
  follows `outcome_unknown`.
- **Refusal codes** are the closed list of section 3.5: `outcome_unknown`
  for a submit while an operation is unknown; `not_unavailable` for an
  abandon of a session that is not `unavailable`; for a provider's open,
  `forbidden` with no `opened_for` (rule 4), `not_approved` when rule 3
  fails, decided first among the step-7 codes, and `revoked` when the
  opening session's grant is gone (rule 5); `invalid` for an owner's open
  that names `opened_for`; `steer_pending` for a second steer while one is
  pending. Among the codes of one step the higher in the table is given
  (`cmd-codes-in-order`).
- **Rule 3's repeat** returns the first open's receipt and writes nothing,
  after the operation has finished and after a revocation; a different
  configuration is `not_approved` (`open-repeat-answered-like-duplicate`).
- **Row T9a.** A completion for a steer never reported queued is counted
  (`steer_completed_unqueued`) and changes nothing; the steer is left over
  at its turn's end, and row T10's guard fails
  (`steer-completed-unqueued-not-taken`).
- **Row T10.** The new turn's ID is the steer's.
- **Trace F4.** Clients are told `kernel.failing {storage}`, a notice, and
  no `unavailable {storage}` is ever recorded.
- **The role table.** A provider's submit or steer names an operation
  dispatched to it, and a provider's or a service's goes only where its
  name holds `deliver`; anything else from those roles is `forbidden`.
- **`stale`** also covers a steer, or a restart that only stops, naming an
  instance that is not the newest. A cancel or a steer that names another
  turn is `stale` only while a turn is current (`waiting`, `running` or
  `cancelling`); with none, a cancel is `no_effect` and a steer
  `no_running_turn` (`cmd-cancel-with-no-current-turn`,
  `cmd-steer-with-no-current-turn`).
- **`invalid` for a start choice** is decided at step 2, before `stale`, when
  a patch leaves a seed beside `resume` (R1), and at step 7, before the other
  step-7 codes, when the submit causes no launch (R2)
  (`cmd-invalid-start-before-other-codes`).

Where the text still leaves a choice, the model takes the reading below, and
the question is with the Mitzo Core seat for the note's next revision.

1. **Row 1a's `limit` and the recovery hold.** "Pending approvals when policy
   would ask": the model counts a proposal that row 3a would hold as one that
   asks, since it waits for an approval too.
2. **A session that is not open.** It has no attached channel: before row S2
   the instance is not yet attached, and from row S4 on its channel is
   detached. So the kernel never reads a report there. The scripted
   harness's action replies `detached` (`op-report-on-detached-channel`).
   One consequence: the late refusal of row T9b's "rare order", which
   arrives after the steer table's last row has ended the instance, is not
   read at all, rather than read and counted.
3. **`not_applied` on a success.** Section 3.12 allows it with a failure
   only. The model treats such a result as an invalid message from the
   provider (section 3.7): row 13 for the operation it names, and the
   connection is dropped. No scenario yet.
4. **A command naming a session that does not exist.** The closed list has
   no code for it when the owner sends it (a service or a provider gets
   `forbidden`, whether or not it exists). The judge treats it as a
   malformed scenario, so no scenario encodes an answer.
5. **A seed with no start kind.** Section 3.5 makes `resume` with a seed
   `invalid` (R1) and gives a seed only to `fresh`. The model refuses
   `invalid` any patch that leaves a seed beside anything but a `fresh`
   start kind, including one with no start kind named or pending. No
   scenario encodes the unnamed case.
6. **The denies at a cancel that stops the instance.** Row T4 answers deny
   to the proposals row 10 cancels before anything else, and, where
   `interrupt_stops_tools` is off, the same step stops the instance, which
   closes the gate (row S4). The model closes the gate in that step, so
   those denies are not sent. No scenario encodes it.
7. **Two left-over steers.** With one pending steer at a time, the steer
   table's "two or more" case can follow only an adapter that reports
   wrongly. The model cannot reach it, so no scenario shows it.
8. **A provider's open that carries `serves`.** The role table gives a
   provider the open with `opened_for` only; the model refuses one that
   also grants names `forbidden`. No scenario encodes it.
9. **The seam's reply at a failed write with no caller.** Trace F4's
   containment report has no client; the judge's seam still hears
   `storage_failed`, as every action whose write failed does, and the
   clients' notice is read with `observe.notices`.
10. **The proposal's own record.** Settled by revision 24: `op.proposed` is
    paid from free space at its real size, beside the operation's allowance.
    The model counts the bytes of its call, and one control record at most for
    the rest. So a scenario that wants a refusal leaves no room for the
    proposal at all, or not all of the allowance (`sto-reserve-operation`,
    `sto-call-under-a-*`).
11. **What a steer pays for.** The reserve's table has a steer pay for the
    start and end of the turn it may become, and row T10 for "the rest".
    Section 14.2's R45, adopted later, has the steer pay for its own three
    records and row T10 for the turn in full. The model follows R45. No
    scenario depends on the difference.
12. **A session's end.** The table counts a close request and a close, "or"
    an abandonment and the removal of the markers: two records. A session
    whose close was requested while it was `unavailable`, and which the
    owner then abandons, writes three. The model sets three aside, or the
    abandonment could not be paid for at the bound. No scenario depends on
    the difference.
13. **A start's recovery pass.** The note gives no number for "the records
    of one recovery pass". The model counts, for each session, step R1's
    outcome and the removal of its markers: what steps R2 to R5a write
    belongs to an operation, a turn, a steer or the session. A start uses
    space paid for in advance if there is any, and otherwise free space; then
    further starts are paid for again while there is room. No scenario
    depends on the number.
14. **When an ended turn's space is free for row T10.** The old turn's end
    and the new turn's start are one step. The model counts what the old
    turn gives back as free for the new one. The scenarios for row T10 hold
    either way.
15. **A record's maximum size.** Section 3.8 names one record size and one
    result size; section 3.10 adds a receipt's. The model gives every other
    record one maximum size, and counts content by its size alone, with no
    framing. Of a tool call it counts the bytes, and one such record for the
    rest (reading 10).
16. **A result that reconciles.** Section 3.10 bounds a result; the table
    pays for a reconciliation as a record. The note does not say whether
    `op.reconciled` holds the late result. No scenario gives one a size.
17. **What the model does not size yet.** A prompt, a seed and a steer are
    each refused `limit` when they are larger than a turn's content limit
    (`lim-content-of-an-input`), but an admitted one takes no space, and a
    seed is not counted against its first turn's content, as section 3.10
    says it is. No scenario gives a turn both a sized seed and output near
    the limit. An all-sessions grant has its own row in the reserve's
    table and comes with `GRANT-ALL`; until then no scenario shows that a
    live one makes a rotation `busy`. An abandoned session's last record
    waits for row S10.
18. **What the model has of the budget.** The installation's half, because a
    rotation carries it: the cap, the accounting day and its count, asked
    about with `relay.ask`. A session's own budget and count, and the
    records of a refusal, come with `B1` to `B5`.
19. **A rotation that fails.** Section 3.10 does not say what the kernel does
    when the new generation cannot be written. The model reads it as a
    durable write like any other: the caller is told `storage_failed`, the
    kernel goes fail-stop, and the next start finds whichever generation is
    in force. Which one that is depends on the rename alone, as
    `storage.fail_write` says above (`rot-crash-before-the-rename`,
    `rot-lost-answer-then-retry`).
20. **The bound after a rotation.** The bound is the length of the log file
    and generations are files side by side, but the note also says that a
    rotation is never needed to get out of a full store. It does not say
    whether an old generation still counts against the bound. The model
    keeps counting it, and counts nothing for the few records a rotation
    writes, since a rotation works at the bound. No scenario depends on
    either.
21. **Nothing to carry for the budget.** The note does not say whether
    `store.carried_budget` is written when there is no cap and no request
    has been charged. The model writes it with `none`. No scenario reads it
    in that case.
22. **A carried session's revision.** The closed list does not carry an
    abandoned session's revision, and commands about it name one. The model
    keeps it. No scenario depends on it: a command that names the revision
    from before the rotation also names the old generation, which is
    `stale` by itself.
23. **An invalid message about an old operation.** Section 3.10 drops and
    counts a message about an operation that was not carried. For a message
    that also breaks the protocol, the model applies section 3.7: the
    connection is dropped, and no operation changes. No scenario encodes it.
24. **The scope of a revocation's ID.** Section 3.6 makes a command ID unique
    in the session "for calls about a session" and in the installation "for
    `session.open` and for grants". A revocation of a session's grant is
    both. The model takes the installation, as section 3.9 does for grants.
    No scenario gives a revocation an ID.
25. **One ID, two callers.** The scope of a command ID does not name the
    caller. So a service that sends a command the owner already sent, with
    the same ID and payload, gets the owner's receipt if its role may send
    that command at all, and `mismatch` if the payload differs. No scenario
    encodes it.
26. **What a change of mode names.** Settled by revision 23, as above. The
    number is kept so that the others do not move.
27. **The answer to a caller that did not authenticate.** The closed list has
    no code for it, and it "learns nothing". The scenario checks only that
    every message gets the same answer (`adm-unauthenticated-learns-nothing`).
28. **Which senders have a display-only envelope.** Section 3.7's first rule
    names no sender. The model gives it to the harness only, whose content
    has one (section 3.12).
29. **Operations sent on an earlier connection.** For a provider's message
    that cannot be read, section 3.7 names every operation "dispatched on
    that connection"; row 13 does not say which. The model follows section
    3.7: one whose invoke left on an earlier connection stays `dispatching`
    until its result or its deadline (`unk-provider-by-operation`).
30. **A retry by a provider whose operation has ended.** A provider's submit
    or steer names an operation it is serving, checked at step 3, before the
    duplicate check. So a submit that was admitted, and is sent again after
    its operation failed, is `forbidden` and not given its receipt. That
    follows the order of the steps. No scenario encodes it.
31. **Due at the same moment.** Section 3.9 applies what is due in time
    order. It does not order two that are due at the same time, and no
    scenario makes one depend on the other. An all-sessions grant's expiry,
    which goes before any session's step, comes with `GRANT-ALL`.
32. **A patch sent again.** Whether a seed alone fits is decided at step 2 from
    what is pending (R1), and step 2 comes before the duplicate check. So a
    restart or a submit that patched only a seed, was admitted, and is sent
    again once something else is pending, is `invalid` and not given its
    receipt. That follows the order of the steps, as reading 30 does. No
    scenario encodes it.
33. **A cursor from the last event seen, at a rotation.** A cursor is good
    after a rotation if it is at or after the old generation's last record.
    A client is not shown every record (receipts, for one), so a client that
    takes its cursor from the last event it was given can be before that
    record, and is refused `history_rotated` although it missed nothing. A
    client that uses the cursor a read returns is not. The scenarios keep
    only the cursor of a read. One subscription resumes from before a
    rotation, and it had missed events
    (`ev-slow-subscriber-and-a-rotation`).
34. **A step no command triggered, right after one.** A submit that causes a
    launch removes the last instance's marker, and the removal is recorded in
    a step of its own. The model takes that step not to be the command's: it
    does not carry the command's ID. No scenario encodes it.
35. **How a subscription ends when the kernel fails.** A kernel that goes
    fail-stop sends `kernel.failing`, and the note does not say whether each
    subscription is also ended, or with which reason. `read_failed` is on the
    list for a kernel that cannot read its log. No scenario asks how
    a subscription stands in either case; `storage.fail_read` is for a read.
36. **What `limit` counts.** The note says "too many subscriptions" and not
    whose. The model counts the caller's live ones. The scenario has one
    caller (`ev-subscribe-refusals`).
37. **`storage.threshold`.** The note names the event and gives neither the
    thresholds nor what is measured against them. The model does not write
    it, so "the store is near its bound" is not in `observe.needs_owner`.
38. **A stop in good order.** `shutdown` ends a subscription, and the note
    has no row for the command or signal that stops the kernel, nor for what
    it does to sessions first. The model writes nothing and recovers at the
    next start as after a crash. The scenario stops a kernel with no turn
    running, and looks at the subscription only
    (`ev-subscribe-ends-at-shutdown`).
39. **Where an input's text appears.** Prompts, steers and seeds are content,
    and content is in an event's `content` member. The note does not say
    which event carries a prompt that waited (`turn.waiting`, `turn.started`
    or both), nor which carries a seed. The model shows a prompt on both, and
    no seed. The scenarios show the content of a turn that did not wait.
40. **The launch parameters for the owner.** Section 3.12 has a service see
    them "only as `launch_digest`", so the owner sees more. The client
    schema has `launch_digest` alone, for every reader. The scenario checks
    the service's side only (`ev-launch-parameters-are-the-owners`).
41. **A recovery hold in the owner's list.** The judge's client works out
    cases (a) to (c) of section 5. Case (d), a result that was never
    delivered, comes with the `HOLD-` rows.
42. **The order of row W1a's last two reasons.** Revision 21 lists
    `gate_closed`, `too_large`, `limit` and `capacity` as an order; revision
    22 adds `credential_expired` and `out_of_scope` after them and does not
    say that they come last. The model takes them last, in that order. No
    scenario has a write to which one of them and another reason both apply.
43. **What an hour is.** "R operations per session per hour" does not say
    whether the hour slides or starts anew. The model lets it slide. The
    scenario makes its writes at one moment and the next one three hours
    later (`w1a-writes-per-hour`).
44. **Pending approvals and a write.** The limit on pending approvals is a
    session's, and the note names it for row 1. The model applies it to a
    write that would ask, as `limit`. No scenario encodes it.
45. **Who applies the write grammars.** The relay parses a write and the
    kernel records its class. Which of them decides the class, and which
    says the grammar's refusal, the note leaves open. `relay.write` covers
    both sides, so its answer is the same either way. Nor does the note say
    which refusal comes first when the grammars and row W1a both refuse; no
    scenario has such a write.
46. **The relay of an earlier launch.** Row W1 wants the session's current
    launch, and row W1a has no reason of its own for another. Its gate is
    closed, so the model says `gate_closed`
    (`w1a-relay-of-an-earlier-launch`).
47. **When a held body is given back.** It is deleted when its operation
    becomes terminal. The model stops counting it when the operation leaves
    `proposed`, `awaiting_approval` and `dispatching`, so an unknown outcome
    holds no body. Only row W8 says so of an unknown one, after a restart
    (`w8-restart-deletes-held-bodies`). No other scenario fills a cap with
    one.
48. **One write permission.** The note speaks of the permission a class
    needs, and a real App has one for contents and one for pull requests.
    The judge's grant has `write` for both.
49. **A write released when the session stops.** Row W6's text has it
    unknown in the stop's own step, unless the relay's final report is part
    of it. That is what the model does. A change is proposed under which the
    write waits for that report, so no scenario encodes a stop with a
    released write, here or for rows W4 and W6.
50. **What the relay is told of a write it has given up.** Rows W2a, W3 and W4
    have the held body deleted, and the client refused if it is still there.
    They do not say whether the kernel sends the relay anything for that. The
    model sends nothing, and an adapter leaves such a message out, so no
    scenario depends on it.
51. **A relay's report out of place.** The note does not say what the kernel
    does when the relay reports not sent a write that was never released to it,
    one that it had begun to send, or one that has ended; nor when it reports
    an answer or a lost connection for a write it had not said it was sending.
    Row W6b is about a second answer only. Here each is a malformed scenario.
52. **What of check one a scenario can show.** `BIND-kernel` has seven items.
    A stop, a lost client, a policy change and an expiry each end the write
    first, by rows 10, W3, W2b and 9, and nothing changes a grant within a
    session. So in a correct kernel only item 6, the credential, can fail. The
    model checks the others too, and a unit test puts its records at odds by
    hand (`check_one_fails_closed_on_what_no_scenario_can_reach`).
53. **An expired credential beside another failure.** The note gives check one
    no order. The model says `stale_authority` if anything else fails too. By
    reading 52 no scenario can have both.
54. **Who keeps the upstream deadline.** Section 4.7.5, rule 9 sets it, and row
    W6 follows when it passes. Whether the relay reports that or the kernel's
    own clock finds it, the note does not say. The scenarios let the time pass
    with `clock.advance`; if the relay keeps the clock, an adapter's relay
    reports it in that step. They have the release, and the report that it is
    being sent, at the same instant, so they do not depend on which starts the
    clock. What starts it if that report is lost stays open.
55. **A push answered without a report.** A push is `failed` "only if" the
    report says that no ref was updated. For a refusal (4xx) or a redirect,
    which come before git runs, the note's bindings have it `failed`. For a
    5xx status neither text decides between `failed` and an unknown outcome.
    The model says `failed` for each. No scenario has such an answer to a push.
56. **A GraphQL answer with neither data nor errors.** It is `failed`, since
    there is no result, and nothing shows that the mutation never ran. The
    note does not name it, and it is a malformed scenario here.
57. **How the client learns that its write is unknown.** Row W6 has the client
    told, if it is still there. The note does not say by what message, or
    whether the relay answers it alone. As with reading 50, the model sends
    nothing and an adapter leaves such a message out, so no scenario checks
    it.
58. **A submit to a chat whose account has gone.** The text has the launch fail
    at row S3. A kernel can know from its view that the account has gone, and
    refuse the submit `account_missing` before it launches anything; the note's
    next revision is to say so. Both are right here. The scenarios do not check
    that reply, only that no harness starts and no relay gets a key
    (`in-use-removed-under-a-running-chat`). They take the same for
    `account_expired` (`enrol-expired-is-not-issued`).
    `no_scenario_calls_an_early_account_refusal_wrong` runs every scenario
    against such a kernel.
59. **When a launch is issued its credential.** After `session.opening` is
    durable; the note does not say how long after. The model does it in the same
    call. An adapter waits until the credential is issued or refused before the
    step ends, so that "after the issue" means the same for every kernel.
60. **Which refusal comes first.** `ENROL-change` lists the refusals and gives
    them no order. The model decides `forbidden`, `account_missing`,
    `kind_not_changeable`, `stale` and then `invalid` for a value that does not
    fit the kind. No scenario has a change that two of them fit.
61. **The Mac's words.** The note does not say how the Mac's commands put a
    refusal. An adapter writes the word that the same refusal has on the wire.
62. **An account of another kind under the same label.** A chat uses an account
    added later under its label "if it is of a kind and has a model they may
    use". The judge's manifest does not say which kinds those are, so the model
    takes only the kind the chat had: any other fails the launch,
    `credential_unavailable`. No scenario encodes it.
63. **A refused credential.** A new credential starts `usable` though the
    provider refused the old one. The state `refused` comes with row B3, so no
    scenario shows this yet.
64. **After `store_unknown`.** The note does not say whether the kernel refreshes
    its view then. The model does not: the next accounts read or start does. The
    scenarios read the accounts first, as the owner is told to.
65. **The numbers in `too_large`.** "The answer gives the call's size and the
    limit." For a call whose other fields are too long, and for one that opens a
    session, the limit that it passed is not the call limit, and the text does
    not say which numbers the answer gives. The scenarios' answer leaves them
    out there, and an adapter does too.
66. **How large a control record is.** The contract gives no number for the
    bound that the rest of a call's record, and a child's `session.opening`,
    have to keep. The model takes 2,048 bytes, which section 3.8 reports of the
    kernel as built. The scenarios stay far from it: a call of 200,000 bytes to
    open a session.
67. **What counts against the tool limit.** "At the size its record is charged":
    the model counts the bytes of the call, or of the result as it was stored,
    and one control record at most for the rest. For a result, the text can also
    be read as its largest size. The scenarios leave room for the records, and
    have results of the result bound's size wherever their sum matters. So none
    shows that a total of exactly the limit does not pass it.
68. **A result that reconciles** (row 18). It counts against the tool limit like
    any other, and can cancel its turn if that is still running. No scenario has
    one that does.
69. **A relay's write** is its session's and not its turn's, so the model does
    not count it against a turn's tool limit. No scenario encodes it.
70. **A Mitzo tool's hook or permission report over the call limit.** It is no
    proposal, so the model lets it through like any other; the in-band call is
    what is refused. No scenario encodes it.
71. **The largest event.** The bounds have to hold it "in the encoding the
    client receives", which the note does not fix. The scenarios' bounds are
    smaller than the call itself, well over twice its size, or, where one call
    has to fit and two must not, a little less than twice its size. How many
    bytes an event has beside its call is left open too.
