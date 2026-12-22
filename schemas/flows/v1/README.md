# Flows, version 1: definitions and reports

A flow is a named, versioned definition of how a piece of agent work is done:
its roles and their routes, the order of their steps, its loops, gates and
limits. This directory holds the schema of a definition and of the reports a
role makes through the Mitzo tool `flow_report`, with the closed lists both
use. The source is [`docs/flows.md`](../../../docs/flows.md): section 4 for
the definition, section 6.3 for reports, and section 8 for version 1 of
today's flow. This is slice 1a of that document's section 11. The run
ledger's records and the scorecard are slice 1b.

These schemas belong to the application's flow runner, not to the kernel or
the judge. They are here because `schemas/` is where this repository keeps
schemas that need the owner's review.

| File | Contents |
|---|---|
| `common.schema.json` | Identifiers (flow, role and step names, route names, run and execution IDs, commits, pull requests, durations) and every closed list: step kinds, role kinds, modes, events, skip predicates, gates, stop rules, task classes, verdicts, report schemas, recipe sources, and the reasons a definition is refused |
| `definition.schema.json` | One flow definition: roles, recipes, steps, loops and skip rules |
| `report.schema.json` | `flow_report`'s argument: `plan`, `review_verdict` or `done` |
| `examples/definitions/valid/` | Accepted definitions. `version-1.toml` is section 8's version 1 |
| `examples/definitions/invalid/` | Refused definitions, each one edit from a valid one |
| `examples/definitions.json` | Every definition fixture, with the code and field each refused one is refused with, and why |
| `examples/manifest.json` | A stub of the two facts the validator needs from the admitted manifest: which routes take images, and which Mitzo tools open a session |
| `examples/reports.json` | Accepted and refused reports, each refused one with its reason |
| `scorecard.schema.json` | A run's scorecard, **scorecard schema version 1** (section 4.7), with its executor and step-trace groups (slice 1b) |
| `record.schema.json` | One record of the runner's run ledger (section 6.4): the start intent and its outcomes, step intents and ends, hand-overs, reports, gate reads, restarts, the stop intent and cancel settling, overrides, run states, the scorecard and late fields; the closed lists of failure codes and waiting reasons (slice 1b) |
| `examples/scorecards.json` | Accepted scorecards (advisory and enforced, in several terminal states) and refused ones, each with its reason |
| `examples/records.json` | Accepted and refused ledger records, each refused one with its reason |

## The scorecard and the ledger (slice 1b)

- **Missing is never zero.** A value that could not be measured is
  `{"null": <reason>}` with a reason from `not_reported`, `not_applicable`
  or `not_measured`. A bare JSON `null`, or `{}`, is refused. Counts, tokens,
  bytes and milliseconds are whole numbers of at least 0; anything else is
  refused as outside its unit.
- **Executor.** `advisory` (the existing application, section 8) or
  `enforced` (the runner). An advisory scorecard must record the worker
  template and consultation policy revisions it used. Overrides are listed
  with their command.
- **Step trace.** Each observation is `executed`, `skipped` (with its rule),
  `deviated` (with how) or `unknown` (with why).
- **Outcome and late fields.** `ready_to_land` follows the terminal state.
  A run that never reached it has `landed` and `late_quality` both
  `unobservable`, and `to_landed_ms` `{"null": "not_applicable"}`.
  `landed`, `late_quality` and `to_landed_ms` are `pending` until the weekly
  review's code stage records them as `late_field` records, never by
  rewriting a scorecard. A `late_field` holds an observed value only, never
  `pending` or `unobservable`.
- **Failures.** A step failure names its step and code. A start failure
  (`start_incomplete`, `route_unavailable`) comes before any step, so it
  names its code and no step.
- **Ledger records** carry a `seq`, the runner's clock, the run and one
  record type from a closed list. The intents (start, hand-over, restart and
  stop) carry the stable IDs that the kernel commands and inbox hand-overs
  reuse. A stop intent is either a stop rule or the owner's cancel, which
  names its owner command; a cancelled run state says who cancelled. Every
  refused outcome (start, hand-over, restart) says why.

## The data model

A definition's canonical form is TOML. The schema applies to the TOML
document's data model: a table is an object, an array of tables is an
array. Fixtures are TOML 1.0, so an inline table is on one line. Section
8's listing wraps some inline tables over several lines for reading, which
only TOML 1.1 allows; `version-1.toml` is the same data with each one on a
single line. The canonical form, its digest and the diff between versions
are the definition library's (slice 2), not this schema's.

A refusal names a field as a dotted path with array indexes in brackets,
for example `roles.reviewer.budget.requests` or `steps[4].gate[3]`. Arrays
of tables count from 0 in document order, so `steps[4]` is the fifth
`[[steps]]` table whatever `[[loops]]` tables come between. A generic JSON
Schema validator may report a schema refusal at an enclosing object; the
definition library names the field itself.

## What the schema decides where section 4 is silent

Section 4 gives each part by example. Where an example leaves a choice
open, this schema makes the narrow one, so that widening it later is a
reviewed change here:

- **Defaults.** An absent `images` is `false`, `fresh_starts` is 0,
  `turns` is unbounded except by loops and gates, a source's `required` is
  `false`, `head_must_match` is `false`, and a recipe's `output` is `done`.
- **Kinds and names.** A step is a role turn, a gate, an owner's choice or
  a hand-off by which one of `role`, `gate`, `owner_choice` or `hand_off`
  it carries. Section 4.2 shows no owner's choice, so its form here is
  `owner_choice = { options_from = "<step>" }`, naming the step whose
  `plan` report carries the options. Steps and loops have separate
  namespaces: version 1 has a loop and a step both called `review`.
- **Consultants.** A consultant has read access only (section 4.1): its
  grant's working copy is `read` and its network `none`. A session role
  may have either.
- **Skip rules.** One predicate per table; several combine only through
  `all` or `any`. A gate step takes no skip rule, so no rule can skip the
  repository's gate.
- **Gate returns.** `on_fail` and `max_returns` come together. A gate step
  without them ends the run `stopped {gate_returns}` on its first failure,
  as `max_returns = 0` would.
- **Recipes.** `diff` is only at `head`, `excerpts` only `around` the diff,
  and `findings` only from `previous` rounds, the forms section 4.3 shows.
- **Reports.** Each report carries `report`, the name of its schema, so a
  report says what it is and a role cannot pass one kind off as another.
  A `changes` verdict carries at least one finding, and a finding with a
  line names its path.
- **Execution IDs.** `<run>/<step>/e<entry>/r<round>/g<returns>/a<attempt>`,
  the parts section 4.2 lists, in that order. Outside a loop, entry and
  round are 0.

## The validator's rules

A definition that fits the schema is still refused for any of these. Each
has a code in `common.schema.json`'s `definition_refusal` and at least one
fixture. The definition library (slice 2) implements them; a validator
reports every refusal it finds, and a fixture's code and field must be
among them.

| Code | Rule | Source |
|---|---|---|
| `duplicate_name` | Step IDs are unique among steps and loop IDs among loops | Section 4.2: IDs are part of execution IDs |
| `unknown_role` | A step's `role` or `hand_off` names a role of the definition | Section 4.2 |
| `unknown_step` | A loop's steps, a `findings` source's `from` and an `options_from` name steps of the definition | Sections 4.2 and 4.3 |
| `unknown_loop` | `on_fail.enter` names a loop | Section 4.2 |
| `unknown_recipe` | An opened role's `recipe` names a recipe | Section 4.1 |
| `role_turn_external` | A role turn is not for an `external` role; nothing is delivered to one | Section 4.1 |
| `hand_off_not_external` | A hand-off is to an `external` role | Section 4.2 |
| `loop_steps_not_contiguous` | A loop's steps are consecutive in the step order, in the loop's order | Section 4.2's transitions |
| `step_in_two_loops` | A step is in at most one loop | Section 4.2 |
| `on_fail_not_in_loop` | `on_fail.at` is a step of the loop `on_fail.enter` names | Section 4.2 |
| `exit_when_invalid` | `exit_when` names a step of its own loop, a field of that step's report schema, and a value that field can take | Section 4.2 |
| `last_verdict_outside_review_loop` | `last_verdict` is used only on a step in a loop that has a step whose recipe's output is `review_verdict` | Section 4.2: it reads the current loop entry |
| `land_without_repository_gate` | Every hand-off step comes directly after a gate step that includes `repository_gate`, so nothing can change the head between the repository's gate and the hand-off | Section 4.2, "What a definition cannot change" |
| `continue_to_gate_without_centaur` | A loop with `on_exhausted = "continue_to_gate"` is followed directly by a gate step that includes `centaur_clean`. `review_approved` and `repository_gate` alone do not count | Section 4.2, "An unapproved change needs a reviewer at the gate" |
| `images_on_text_only_route` | `images = true` only on a route whose model the admitted manifest says takes images | Section 4.1 |
| `grant_names_opening_tool` | A grant's tools never include one the admitted manifest marks as opening a session | Section 4.1; the kernel refuses such a named-tool allowance too |
| `step_kind_mismatch` | An `options_from` names a role step whose recipe's output is `plan`, and a `findings` source's `from` names a role step whose recipe's output is `review_verdict`, so the options and findings exist at run time | Sections 4.2 and 4.3 |

Whether a route can be used at all is not the validator's: a run whose
route the manifest does not admit fails its start with `route_unavailable`
(section 4.1), and the settings editor shows unusable routes disabled.

## Report rules

One rule of a report cannot be said in JSON Schema: a plan's option IDs are
unique, since the owner's answer names one. The runner refuses a repeated
ID. Its sample in `examples/reports.json` is marked `"layer": "runner"`.

## What checks this

The fixtures were checked when they were written with a draft 2020-12
validator for the schema layer and a reference implementation of the
rules above: every valid definition and report is accepted, and every
refused one is refused with its code and field. The definition library of
slice 2 decodes every fixture in its tests and checks the same in CI, as
the client wire's crates do for `schemas/client/v1`.
