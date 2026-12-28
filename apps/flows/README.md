# mitzo-flows

Flow definitions (`docs/flows.md`, slices 2, 4a, 4b and 5 of its section
11): a library that reads a flow definition, checks it, writes its
canonical form and digest, and shows the change between two versions; the
step machine that decides a run's next actions from its recorded events;
the run ledger on the `journal` crate with the runner's intents and
recovery, against interfaces to the inbox, the kernel and pull-request
watch; and recipe assembly, which builds a role step's context at the
step's exact head. Running it in the services process is a later slice. It
is an application crate: nothing under `crates/` may depend on it.

| Function | What it does |
|---|---|
| `parse` | TOML to a `Definition`, refusing what `schemas/flows/v1/definition.schema.json` refuses. Every refusal is reported, each naming its field (`roles.reviewer.budget.requests`, `steps[4].gate[3]`) |
| `validate` | `parse`, then the validator's rules from the schemas' README, given the admitted manifest's `Capabilities` (which routes take images, which tools open a session). Returns the definition normalized: its sets sorted, its loops by ID |
| `canonical`, `digest` | The canonical TOML 1.0 form, written by this crate, not a serializer, so a dependency upgrade cannot change it, and `sha256:<hex>` of it. The rules are in `src/canonical.rs`. Key order, set order and values equal to their defaults do not change the digest; a profile revision does |
| `diff` | Every field that differs between two versions, named by step and loop ID rather than by position. Changes that widen what a run may spend or reach (a new route, a higher budget, a mode change, more reach, a removed gate) are marked and come first |
| `parse_report` | Checks a `flow_report` argument against `report.schema.json`. Binding it to its caller and execution is the runner's |
| `machine::Machine` | The step machine (slice 4a): a run's order, loops, skips, gate returns and stops as a pure function of the definition and the recorded events, returning what to deliver, ask or hand off next. No storage; replay gives the same actions |
| `ledger::Ledger` | The run ledger (slice 4b): each record of `schemas/flows/v1/record.schema.json` appended to a journal and flushed before the action it authorises; a failed write trips the latch; a record that does not read is refused, not skipped |
| `runner::Runner` | The runner's outside actions (slice 4b): the start intent with a stable ID per open and grant (the gateway sends them), one hand-over per execution, fresh starts, a final stop intent with its cancels settled by key, and recovery that settles every intent by section 6.4's table before anything new starts |
| `recipe::assemble` | Recipe assembly (slice 5, section 4.3): a role step's context from its recipe, every code source read at the step's head through the `PullRequestWatch` trait, sources in order under the hard `max_bytes` cap, optional sources cut around the required ones after them and the cut stated, images stripped for a role without `images = true`, and the digest and per-source byte counts the run ledger's `step_intent` records. Fails with `context_unavailable` or `context_over_cap` before anything is delivered; `Context::check_report_head` gives `head_mismatch` |

## Version 1, pinned

`fixtures/version-1.canonical.toml` is the canonical form of section 8's
version 1 (`schemas/flows/v1/examples/definitions/valid/version-1.toml`), and
`fixtures/version-1.digest` is its digest. The existing application tags
its advisory runs with that digest (section 8; slice 3), so both executors
mean the same text by "version 1". `tests/canonical.rs` fails if either
changes. Changing them is a deliberate act: it changes version 1's tag.

## Tests

- `tests/fixtures.rs`: every fixture in `schemas/flows/v1/examples` is judged
  as `definitions.json` and `reports.json` say: each refused definition by its
  layer, with its code, at its field. Every refusal code has a fixture.
- `tests/schema_lists.rs`: each closed list in `common.schema.json` equals
  the crate's enum for it.
- `tests/canonical.rs`: the pinned version 1, the fixed point, key and set
  order, defaults, and changes that must change the digest.
- `tests/diff.rs`: each kind of widening change, and changes that widen
  nothing.
- `tests/machine.rs`: section 4.2's seven traces for version 1, and the
  other rules of slice 4a: skips with their facts, unique execution IDs,
  the review bound, report binding, `no_report` and `head_mismatch`.
- `tests/ledger.rs`: slice 4b's acceptance tests against a simulated disk,
  a fake kernel, a fake inbox and a fake pull-request watch, and every
  record written checked against `record.schema.json`. The samples in
  `examples/records.json` and `examples/scorecards.json` are each judged as
  their file says.
- `tests/recipe.rs`: slice 5's acceptance tests against a fake
  pull-request watch: a missing required diff, a report naming another
  head, the cap over 400 generated recipes, a stated cut, images to a
  text-only role, and empty and left-out sources.
