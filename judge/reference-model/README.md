# judge/reference-model

Part of the judge, which is not code-owned: a change goes in its own pull request and merges after the normal gate (see `judge/README.md`). The executable reference model of the operation transition
table (kernel design note, revision 20, section 3; the public copy is
[`docs/kernel.md`](../../docs/kernel.md)), the scenarios built from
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
`T10a` with `T9b`, `S1` to `S11`, `F1` to `F7`, `B1` to `B5`). Every rule
without a row number has the identifier section 3.13 gives it. Revision 20
adopted the IDs this model had derived and added new ones; the prefix names
the rule's section: `CMD-` and `ROLE-` for the command and role tables,
`OPEN-`, `ORIGIN`, `INPUT-ID`, `STEER-` and `START-kind` (3.5), `ADM-` for
admission (3.6), `UNK-` (3.7), `LIM-` (3.8), `GATE-`, `MODE-` and `CLOCK-`
(3.9), `STO-` and `ROT-` (3.10), `POL-` (3.11), `EV-` (3.12), `B-` (4.3) and
`HOLD-` (5).

A row the note says must not be encoded yet is listed as `reserved`: `S10`
(until the boot identity is checked) and `RELAY` (relay effects). No scenario
may cite it, and the coverage report lists it apart. The `fresh` start kind,
reserved in revision 19, is no longer reserved and is cited as `START-kind`.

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

**A scripted provider.** `provider.result {call, ok, not_applied, digest,
provider}` (`not_applied`: the provider holds a durable no-apply record,
rows 12 and 18),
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
than the tail unreadable. That record stays on the device, so every later
`kernel.restart` also finds the log untrusted (step R0). While a kernel is fail-stop every action replies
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
`protocol_violation {sender}` and `adapter.protocol_violation`. Field values
come from the closed lists of section 3.12: for example the `not_sent` causes
`result_before_send` and `provider_disconnected`, and on `op.reconciled` the
field `outcome` (`completed` or `failed`). `not_applied`, which goes with a
failure only, is written `not_applied=true` on `op.failed` and
`op.reconciled`.

## Readings

Revision 20 settled the questions this model had left open against
revision 19. The model now follows the accepted text:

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

Where the text still leaves a choice, the model takes the reading below, and
the question is with the Mitzo Core seat for the note's next revision.

1. **Row 1a's `limit` and the recovery hold.** "Pending approvals when policy
   would ask": the model counts a proposal that row 3a would hold as one that
   asks, since it waits for an approval too.
2. **A session that is not open.** It has no attached channel: before row S2
   the instance is not yet attached, and from row S4 on its channel is
   detached. So the kernel never reads a report there. The scripted
   harness's action replies `detached` (`op-report-on-detached-channel`).
3. **`late` on `op.reconciled`.** Row 18 writes `{completed or failed, late}`;
   section 3.12 gives the record the fields `outcome` and `not_applied`
   only. The model writes no separate `late` field: `op.reconciled` is
   written only for a result that comes after the outcome became unknown.
4. **`not_applied` on a success.** Section 3.12 allows it with a failure
   only. The model treats such a result as an invalid message from the
   provider (section 3.7): row 13 for the operation it names, and the
   connection is dropped. No scenario yet.

### Section 3.5 readings still on revision 19

The section 3.5 model was written against revision 19, and three of its
readings are answered differently by the current text. The revision 20/21
adoption replaces them; until then the model keeps them, and the rows
revision 20 added to section 3.5 (`T9b`, `CMD-codes`, `ROLE-send`,
`OPEN-grant`, `STEER-outcome`, `STEER-one`, `START-kind`) stay in PENDING.

5. **Refusal codes.** Revision 19 named no code for an unknown outcome, a
   revoked grant, a requested close, a steer outside a running turn, an
   abandon of a session that is not `unavailable`, or a provider's open that
   breaks the rules, nor for marker removal still outstanding at row S8, nor
   for an input that reuses an earlier input's ID. The model uses
   `unknown_outcome`, `revoked`, `closed`, `markers`, `no_running_turn`,
   `duplicate` and `refused`. Revision 20's closed list (section 3.5) names
   them: the unknown-outcome code is spelled `outcome_unknown`, and
   `refused` becomes `not_unavailable`, `not_approved` or `forbidden`.
   Scenarios: `turn-submit-refused-while-outcome-unknown`,
   `quiesced-revoked-refuses-submit`, `relaunch-needs-markers-removed`,
   `input-id-never-reused`, `cmd-steer-by-state`, `cmd-abandon-by-state` and
   the `open-` scenarios.
6. **A steer reported completed without having been reported queued.** Row
   T9a's guard fails, so the steer is not taken. The model then treats it as
   left over and never queued, which ends the instance (the steer table's
   "anything else"). Revision 20's row T9a counts the report and leaves the
   steer left over. Scenario: `steer-completed-unqueued-not-taken`.
7. **The new turn's ID under row T10.** Revision 19 named the turn's input
   (the steer) but not the new turn's ID. The judge labels that turn with
   the steer's label, which is what revision 20's row T10 now says.
