# judge/reference-model

Part of the judge, which is not code-owned: a change goes in its own pull request and merges after the normal gate (see `judge/README.md`). The executable reference model of the operation transition
table (kernel design note, revision 21, section 3; the public copy is
[`docs/kernel.md`](../../docs/kernel.md)), the scenarios built from
it, and the planted bugs they must catch.

| Path | Contents |
|---|---|
| `src/model.rs` | The model: a pure state machine with no I/O, no threads and no clock of its own |
| `src/model/rotation.rs` | Rotating the log (section 3.10), and the part of the day's budget a rotation carries |
| `src/adapter.rs` | `ModelAdapter`, which drives the model through the runner's `Adapter` trait |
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

Rows with an ID in the note keep it (`1` to `30`, `R0` to `R6`, `T1` to
`T10a` with `T9b`, `S1` to `S11`, `F1` to `F7`, `B1` to `B5`, and the
relay's write rows `W1` to `W8` with `W1a`, `W2a`, `W6a` and `W6b`). Every
rule without a row number has the identifier section 3.13 gives it.
Revision 20 adopted the IDs this model had derived and added new ones, and
revision 21 added more; the prefix names the rule's section: `CMD-` and
`ROLE-` for the command and role tables, `OPEN-`, `ORIGIN`, `INPUT-ID`,
`STEER-`, `START-kind`, `SERVE` and `GRANT-ALL` (3.5), `ADM-` for admission
(3.6), `UNK-` (3.7), `LIM-` (3.8), `GATE-`, `MODE-` and `CLOCK-` (3.9),
`STO-` and `ROT-` (3.10), `POL-` (3.11), `EV-` and `READ-state` (3.12),
`B-` and `ENROL` (4.3) and `HOLD-` (5).

A row the note says must not be encoded yet is listed as `reserved`: only
`S10` (until the boot identity is checked). No scenario may cite it, and the
coverage report lists it apart. Revision 21 replaced revision 20's reserved
`RELAY` with the write rows of section 4.7.1, which the model does not have
yet, so they are pending. The `fresh` start kind, reserved in revision 19,
is cited as `START-kind`.

The test fails unless the uncovered rows are exactly the `PENDING` list in
`tests/scenarios.rs`. Each pull request that adds scenarios removes the rows
it covers, so the list can only shrink.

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
content), `relay_profiles` (how many profiles a session's relay serves),
`paid_starts` (the further kernel starts kept paid for), `count_every` (N
of section 4.3: a budget count is written every N requests), `providers` (the configured names, which act as providers and as services),
and `interrupt_stops_tools` (the manifest's capability, rows T4 and 30; on
by default here so that most scenarios see the ordinary row T4, though the
note's manifests declare it off until an admission shows otherwise).
`start {mode, overrides, serves, turn}` opens a session, releases its
launch and submits turn `t1`.

**Commands.** `session.open {session, mode, overrides, serves, caller,
opened_for, args}`, `turn.submit {turn, caller, for_call, stale, start,
seed}`, `turn.steer {turn, steer, caller, for_call, instance}`,
`turn.cancel {turn}`, `session.close`, `session.restart {instance, start,
seed}`, `grant.revoke`, `session.mode {mode}`, `session.overrides {tools}`,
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
(section 3.5, the start kind). Session and steer labels are the judge's
handles: an owner's command naming a session no step opened, or a steer
label already used, is a malformed scenario, not a refusal. The same holds
for a label left behind in an earlier generation of the store: it names what
it named, and nothing new.

`store.rotate` is the rotation command (section 3.10). It is daemon-local,
so it takes no `caller`. Every command names the store generation it is for;
a scenario's names the current one unless it says `old_generation = true`,
which names the one before. That is how a command first sent before a
rotation looks when it is sent again, and it is refused `stale` even when
its session was left behind.

**The scripted harness.** `harness.report {call, tool, via, args, instance}`,
`harness.result {call, error, digest, size}` (`size` is the result's full
length in units, 0 by default, and `digest` is the full content's),
`harness.content {size}` (output streamed during the turn),
`harness.withdraw {call}`,
`harness.turn_result {error, input}`, `harness.input {input, event}` (an
input was `queued`, `started`, `completed` or `cancelled`, or the harness
`refused` it and will never run it, row T9b),
`harness.announce {input}` (a turn was announced), `harness.exit`,
`harness.violation`, `harness.reading {reading}`. A turn's input ID is its
own ID; a turn begun from a steer has the steer's ID as both.

**A scripted provider.** `provider.result {call, ok, not_applied, digest,
size, provider}` (`not_applied`: the provider holds a durable no-apply record,
rows 12 and 18),
`provider.violation {call}`, `provider.disconnect`, `provider.connect`,
`provider.reading {reading}`, `provider.query_answer {call, answer}`.

**The session's relay.** `relay.ask {session}`: the relay asks to forward one
model request (row B1). The reply is `yes`, or `no` and the reason, for
example `no daily_cap`.

**Seams the judge owns** (section 7.1). `clock.advance {ms}` (the clock
starts at a midnight in the installation's time zone),
`launch.ready`, `launch.failed`,
`containment.report {result, reason, cleanup_fails}`, `relay.fail`.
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
content at its limit), every one at its maximum size; `{}` is a store at its
bound. Until a scenario fills the store it has room for everything.
`kernel.restart {unavailable, self_test, corrupt, raise}`
restarts the kernel from what is on that device: `unavailable` lists the
sessions whose containment cannot be shown quiesced, `self_test = false`
fails the start-up self-test, and `corrupt = true` makes a record other
than the tail unreadable. That record stays on the device, so every later
`kernel.restart` also finds the log untrusted (step R0). `raise` is the
space added to the bound before the log is read. A start that cannot pay for
its own recovery pass replies `store_full`, writes nothing, and every later
action replies the same until a start with a higher bound. While a kernel is fail-stop every action replies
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
| `harness pass c1 hook` | A Mitzo tool's hook or permission request let through, creating no operation (section 2) |
| `harness result c1`, `harness unknown c1`, `harness not_run c1` | A Mitzo tool's result, "outcome unknown, do not retry", or "not run", on its in-band call |
| `harness result c1 truncated` | The result cut to the result bound, with the truncation notice |
| `harness prompt t1`, `harness interrupt t1` | A turn's prompt, and the interrupt for it |
| `harness prompt t2 seed=sd1` | A first prompt with a `fresh` seed in front of it, in the same input |
| `harness steer st1` | A steer written to the instance |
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
`observe.session_id` returns `{ new = true }` if no earlier session of the
installation had the ID the kernel gave this one. `observe.counter {name}` returns something the note
says is counted and not recorded (for example `steer_completed_unqueued`,
row T9a, `steer_refusal_dropped`, row T9b, and `earlier_generation`, a
message about an operation from before a rotation). `observe.notices` returns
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
carries `serves=` when the owner's open grants `deliver`, and, for a
relaunch, the pending launch configuration it launched with (`start=`,
`seed=` and `seed_origin=`); `resume` with nothing pending is the default
and is left unwritten. `session.restart_requested` carries the whole
pending configuration after its patch. A result over the bound is recorded
with `truncated=true length=<full length> digest=<digest>`, and a turn's
content as `turn.content t1 size=<units recorded>`.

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
store's bound.

## Readings

Revisions 20 and 21 settled the questions this model had left open against
revision 19. The model follows revision 21 (with its amendment of
2026-12-17) for every part it has:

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
10. **The proposal's own record.** The reserve's row for an operation lists
    its decision and what follows, not `op.proposed`. Every record belongs
    to exactly one row, and this one can belong to no other, so the model
    counts it there (`sto-reserve-operation`).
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
    framing.
16. **A result that reconciles.** Section 3.10 bounds a result; the table
    pays for a reconciliation as a record. The note does not say whether
    `op.reconciled` holds the late result. No scenario gives one a size.
17. **What the model does not size yet.** Prompts, seeds and a steer's
    content (R16) have no size, so nothing here covers them; they belong to
    `LIM-content`. An all-sessions grant has its own row in the reserve's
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

