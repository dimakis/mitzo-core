# judge/reference-model

Protected path. The executable reference model of the operation transition
table (kernel design note, revision 19, section 3), the scenarios built from
it, and the planted bugs they must catch.

| Path | Contents |
|---|---|
| `src/model.rs` | The model: a pure state machine with no I/O, no threads and no clock of its own |
| `src/adapter.rs` | `ModelAdapter`, which drives the model through the runner's `Adapter` trait |
| `src/config.rs` | The manifest's tool table and the limits of section 3.8, with defaults |
| `src/fault.rs` | Planted bugs: one deliberate defect each, named after the row it breaks |
| `table-rows.txt` | Every row of the table, and a derived ID for each rule that has none |
| `scenarios/` | Language-neutral scenarios, one row cited by each |
| `tests/scenarios.rs` | Runs every scenario against the model, every planted bug, and the coverage report |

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
`T10a`, `S1` to `S11`, `F1` to `F7`, `B1` to `B5`). Sections 3.6 to 3.12 and
5 state rules without IDs. Each such rule gets a derived ID whose prefix names
its section: `CMD-` for the command table, `ADM-` for admission (3.6), `UNK-`
(3.7), `LIM-` (3.8), `GATE-` and `MODE-` (3.9), `STO-` and `ROT-` (3.10),
`POL-` (3.11), `EV-` (3.12) and `HOLD-` (5).

A row the note says must not be encoded yet is listed as `reserved`: `S10`
(until the boot identity is checked), `S8-fresh` (the `fresh` start kind) and
`RELAY` (relay effects). No scenario may cite it, and the coverage report
lists it apart.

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
`providers`. `start {mode, overrides, turn}` opens a session, releases its
launch and submits turn `t1`.

**Commands.** `session.open {session, mode, overrides, caller, opened_for,
args}`, `turn.submit {turn, caller, for_call, stale}`,
`turn.steer {turn, steer, caller, for_call}`, `turn.cancel {turn}`,
`session.close`, `session.restart`, `grant.revoke`, `session.mode {mode}`,
`session.overrides {tools}`, `session.budget {value}`, `session.retry`,
`session.abandon`, `approval.approve {call, other_approval}`,
`approval.reject {call}`, `op.acknowledge {call}`. `caller` is `owner` (the
default) or `provider:<name>`; the kernel sets a turn input's origin from it
and from `for_call`, never from the payload. A provider's `session.open`
names the operation it serves in `opened_for`, and `args` is the child's
configuration, compared with that operation's arguments.

**The scripted harness.** `harness.report {call, tool, via, args, instance}`,
`harness.result {call, error, digest}`, `harness.withdraw {call}`,
`harness.turn_result {error, input}`, `harness.input {input, event}` (an
input was `queued`, `started`, `completed` or `cancelled`),
`harness.announce {input}` (a turn was announced), `harness.exit`,
`harness.violation`, `harness.reading {reading}`. A turn's input ID is its
own ID; a turn begun from a steer has the steer's ID as both.

**A scripted provider.** `provider.result {call, ok, digest, provider}`,
`provider.violation {call}`, `provider.disconnect`, `provider.connect`,
`provider.reading {reading}`, `provider.query_answer {call, answer}`.

**Seams the judge owns** (section 7.1). `clock.advance {ms}`,
`launch.ready`, `launch.failed`,
`containment.report {result, reason, cleanup_fails}`, `relay.fail`.
`cleanup_fails` makes that many marker removals fail, starting with this
one. `storage.fail_write {kind, after}` makes the write after `after` more
successful ones fail, leaving `absent`, `torn`, `kept` (written, the flush
failed) or `ack_lost` (written and flushed, the acknowledgement lost) on the
judge's storage device. `kernel.restart {unavailable, self_test, corrupt}`
restarts the kernel from what is on that device: `unavailable` lists the
sessions whose containment cannot be shown quiesced, `self_test = false`
fails the start-up self-test, and `corrupt = true` makes a record other
than the tail unreadable. While a kernel is fail-stop every action replies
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
| `harness prompt t1`, `harness interrupt t1` | A turn's prompt, and the interrupt for it |
| `harness steer st1` | A steer written to the instance |
| `mitzo invoke c1`, `mitzo cancel c1`, `mitzo query c1` | An invoke, a request to cancel, and `provider.query`, to the provider named first |

**Observation.** `observe.log` returns `{ steps = [[...], ...] }`: the
durable steps written since the last `observe.log`, each a list of records.
The order of records inside one step is not specified by the note, so each
step's records are sorted. `observe.records` returns the same records as
one sorted list, for checks that should not depend on how records are
grouped into steps; recovery's steps R0 to R6 are checked this way, since
the note does not say how they are grouped. The judge reads its storage
device's bytes, so both observations work while the kernel is down. `observe.op {call}`, `observe.session`,
`observe.turn {turn}`, `observe.steer {steer}` and `observe.hold` (the at-risk operations no release
covers) return state; `observe.counter {name}` returns something the note
says is counted and not recorded.

Records are written `<kind> <subject> key=value ...`, for example
`op.cancelled c1 reason=not_sent cause=turn_cancelled`. The judge uses one
record kind, `protocol_violation sender=...`, where the note writes both
`protocol_violation {sender}` and `adapter.protocol_violation`.

## Readings the note leaves open

Where the table was ambiguous the model takes the reading below, and the
question is with the Mitzo Core seat for the note's next revision. A
scenario that rests on a reading says so here.

1. **Row 26 and row T7.** Row 26 writes `turn.ended {failed}`; row T7 says a
   turn already `cancelling` ends with its cancel's reason. The model follows
   T7. No scenario yet has a violation during a cancel.
2. **Row 20 and section 3.7.** Row 20 writes a violation for a contradicting
   result about a finished operation and changes nothing else; section 3.7
   says an invalid message from the harness stops the session. Row S4 does
   not list row 20. The model does not stop.
   `op-contradicting-repeat-is-violation` rests on this.
3. **Row 17's reason.** Row 16a writes `{no_result, local}` and row 17
   `{no_result}`. The model writes `scope=local` for every native unknown
   outcome. `op-turn-ends-without-result` rests on this.
4. **Row 1a's order, and a session that is not open.** Row 1a lists five
   reasons but no order, and none for "session not open". The model checks
   `stale_instance`, then `no_running_turn`, `unknown_tool`, `limit` and
   `capacity`, and reads "under its limits" as operations in flight and
   pending approvals. No scenario combines two failures. A session that is
   not open has no attached channel: before row S2 the instance is not yet
   attached, and from row S4 on its channel is detached. So the kernel never
   reads a report there, and the guard "session `open`" cannot fail for a
   report it reads. The scripted harness's action replies `detached`
   (`op-report-on-detached-channel`).
5. **A native result before the operation was decided.** A harness result
   for an operation still `proposed` or `awaiting_approval` has no row; the
   model treats it as a violation under section 3.7. No scenario yet.
6. **Withdrawing a Mitzo tool call whose outcome is unknown** has no row;
   the model counts it and writes nothing, as row 27 does for results.
7. **Row 28's "ask again later"** names no interval. The model never asks
   again by itself; a provider is asked when it connects.
8. **Refusal codes the note does not name.** Rows T1 and S8 give no code for
   an unknown outcome, a revoked grant or a requested close. The command
   table says "Refused" for a steer outside a running turn and for abandoning
   a session that is not `unavailable`. Section 3.5 says a provider's open
   that breaks the rules "is refused". The model uses `unknown_outcome`,
   `revoked`, `closed`, `no_running_turn` and `refused`. Section 3.12 wants
   closed lists. Scenarios: `turn-submit-refused-while-outcome-unknown`,
   `quiesced-revoked-refuses-submit`, `cmd-steer-by-state`,
   `cmd-abandon-by-state` and the `open-` scenarios.
9. **A steer reported completed without having been reported queued.** Row
   T9a's guard fails, so the steer is not taken. The model then treats it as
   left over and never queued, which ends the instance (the steer table's
   "anything else"). Scenario: `steer-completed-unqueued-not-taken`.
10. **The new turn's ID under row T10.** The note names the turn's input
    (the steer) but not the new turn's ID. The judge labels that turn with
    the steer's label.
