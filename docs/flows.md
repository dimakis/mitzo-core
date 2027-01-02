# Flows: versioned definitions for agent work

**Status: design, decided and still planned. Its first slices were built,
and their code is not on `main` now.** The owner decided every question in
section 12 on 2026-12-21, each as the design recommended.

**Where the code is.** Slices 1a, 1b, 2, 4a, 4b and 5 of section 11 were
merged: the crate `apps/flows` and the schemas `schemas/flows`. They were
taken out in January 2027, because nothing used them yet and every push
built them. The schemas go in a pull request of their own, because their
path is protected. Commit `33b956dffeb1` holds all of it in its last form.
To bring it back when the next slice is built:

```sh
git checkout 33b956dffeb1 -- apps/flows schemas/flows
```

Then put back what that commit has for it elsewhere: `apps/flows` in
`members` in `Cargo.toml` and in the list of application crates in
`AGENTS.md`, `--exclude mitzo-flows` in the macOS job of
`.github/workflows/ci.yml`, and the `flows/v1/` row in `schemas/README.md`.
Cargo adds the packages to `Cargo.lock` at the next build. The schemas and
the workflow are protected paths, so they need the owner's approval again.

## 1. What this is

The owner's main way of working is now one flow: an implementer on a free
open model (GLM-5.3, DeepSeek V4.1 Flash or Muse Spark) writes the code, an
Opus planner designs it, an Opus reviewer reviews it, and CI and Centaur
are the merge gate. On 2026-12-18 the owner asked that this flow be
configurable, and that it be reviewed and improved continuously: each week,
versions of the flow are compared on real results.

Today that flow exists only as habit. Its parts are spread over a worker
template, a consultation policy, two consultant profiles, a brief written
by hand for each worker, and the seats' own routines. Nothing records which
version of the flow a piece of work ran under, so nothing can be compared.

This document specifies a **flow**: a named, versioned definition of how a
piece of agent work is done. It says which roles take part and on which
model routes, in what order they act and how often they loop, what each
role is given to read, which gates must pass, what starts and advances the
work, when it stops, and what is measured. A **run** is one piece of work
done under one version of one flow, and every run leaves a **scorecard**
tagged with that version.

Three things follow, and they are the point:

- The owner **picks a flow** when starting work on a work item, instead of
  writing a brief.
- The owner **edits flows** in the application's settings. Every edit that
  is published is a new, immutable version.
- The owner **compares versions** on the scorecards of real runs.

**Where it lives.** On 2026-12-10 the owner decided that pipeline and
orchestration capability belongs in this repository, not in the existing
application's TypeScript server. So the flow's data model, its runtime and
its scorecard are specified here. The existing application keeps a thin
first version: it can run flow version 1 with what it already has, and tag
each worker with it (section 8), but it does not get a flow engine.

**Which kernel text.** `docs/kernel.md` is the public copy of revision 32
of the kernel design note, which the owner accepted on 2027-01-01; this
document was written against revision 21. Where this document cites a kernel decision
(revision 20's D1 to D7, revision 21's E1 and E2, or V10), it means the
decision as that copy records it (its sections 13.1, 13.16, 14.1 and
14.17, and its table of decisions), and the copy governs wherever this
document differs from it. Revision 21's answers to the orchestration
specification's questions are not carried in the public copy, so this
document cites the copy's own rules instead: section 3.5 for a service's
stop and the standing open, and section 4.3 for the session's request
budget and the daily cap.

**Determinism over trust**, the principle of the orchestration
specification (`docs/orchestration.md`), applies here too. A flow's order,
loops, skips, gates, budgets and stop rules are evaluated by code from
recorded facts. A model never decides whether a gate passed, whether a step
may be skipped, or whether its own budget is spent.

## 2. A flow, a pipeline, a wake and a room

The orchestration specification and the application spec share one line
(`docs/app.md`, section 5.2): if it targets exactly one existing session,
delivers exactly one turn and repeats on no schedule, it is a wake;
otherwise it is a pipeline. A flow is neither, and the line needs one more
clause.

| | Wake | Pipeline | Flow | Room |
|---|---|---|---|---|
| What it is | One input for one session, delivered once | A fixed sequence of stages, mostly programs | A sequence of agent turns, by several roles, around one work item | A conversation between sessions |
| Started by | An agent, a message or a pull-request event | A schedule, an event or "run now" | The owner, on a work item | The owner or the application |
| Waits for agents | No | No: an agent stage ends when the inbox accepts its message (`docs/app.md`, decision A) | **Yes**: a step ends when its role has reported and its turn has ended, or a gate holds | Not a sequence |
| Recurs | Never | Yes | Never: one run per piece of work | — |
| Runs programs or brokered model calls | No | Yes | No | No |
| Owner of its state | The application's inbox | The orchestrator's run ledger | The flow runner's run ledger (section 6) | The application |

**The line** (decision F5), for both documents: a wake is one turn for one
session; a **flow** is a sequence of agent turns, by named roles in
sessions the owner opened, for one work item, that never recurs and runs
no programs; anything else is a pipeline. A flow never gains a schedule,
and nothing but the owner starts one (section 4.5). Recurring work that
would start flows ("every Monday, update dependencies on each
repository") is not a flow: at most a pipeline may wake a session to
suggest it, and the owner starts each run.

A flow delivers through the same inbox as wakes and pipelines, so there is
still one deliverer. When rooms exist, a consultant role may be a room
member instead of a session of its own (section 4.1).

## 3. Terms and states

- **Flow.** A named definition, identified by a stable `flow_id` (for
  example `implement-review`). It has versions.
- **Version.** One immutable, published content of a flow, numbered 1, 2,
  3, … within its flow, with a **definition digest** over its canonical
  form. A draft is not a version. Section 5.
- **Run.** One piece of work done under one version, for one work item and
  usually one pull request. It records the flow, the version and the
  digest at start, and keeps them to the end. A run never moves to another
  version.
- **Role.** A part in the flow: planner, implementer, reviewer, lander, or
  another name the definition gives. Each role has a route, a mode, a
  budget and a context recipe. Section 4.1.
- **Step.** One action of a run: a role's turn, a gate, an owner's choice,
  or the hand-off to landing. Steps are ordered; a **loop** repeats a group
  of steps up to a bound. Section 4.2.
- **Context recipe.** The declared inputs a role is given at a step, and
  their byte cap. Section 4.3.
- **Gate.** A condition, read from recorded facts, that must hold before
  the run goes on. Section 4.4.
- **Stop rule.** A condition that ends a run, or a role's session context,
  before it would otherwise end. Section 4.6.
- **Scorecard.** The fixed record a run leaves when it ends. Section 4.7.
- **Flow runner.** The service that runs flows (section 6). It is not the
  kernel and not the orchestrator.

| Thing | States |
|---|---|
| Flow | `active`; `retired` (no new runs; its versions and runs remain) |
| Version | `draft` (editable, not runnable); `published` (immutable); `default` (the version a new run gets unless the owner picks another; one per flow); `trial` (optional, section 9); `withdrawn` (no new runs) |
| Run | `starting`; `running {step}`; `waiting {reason}`; then one of `ready_to_land`, `stopped {rule}`, `cancelled {by}`, `failed {step, code}` |
| Step | `pending`, `running`, then `passed`, `failed {code}` or `skipped {rule}` |

`ready_to_land` is a terminal state of the run, not of the work: the flow
hands the pull request to the merge queue and ends. `landed` is recorded
later, as a late field of the scorecard (section 4.7), when the merge is
observed. **A flow never merges.** The merge stays the merge gate's and,
in the new application, the owner's own act (`docs/app.md`, section 5.3).

## 4. The definition

A definition is one document. Its canonical form is TOML, validated by a
schema under `schemas/` (a protected path, so the schema is its own pull
request; slice 1). The full version 1 is in section 8. This section
specifies each part.

### 4.1 Roles

```toml
[roles.reviewer]
kind = "consultant"            # "session", "consultant" or "external"
route = { harness = "claude-code", account = "personal-claude",
          model = "claude-opus-5-5", effort = "medium" }
mode = "ask"
profile = { id = "reviewer", revision = 2 }
images = false                 # from the route's admitted capabilities
budget = { requests = 60, turns = 3, fresh_starts = 3 }
grant = { working_copy = "read", network = "none", tools = ["flow_report"] }
recipe = "review"              # section 4.3
retire_at_context = 0.6        # section 4.6
```

| Field | Meaning | Enforced by |
|---|---|---|
| `kind` | `session`: the role has its own kernel session for the run (an implementer always does). `consultant`: the role is asked for one bounded contribution per step, with read access only, and keeps no conversation between steps unless its recipe passes one in. `external`: the role is an existing session outside the run, named by `filled_by` (for example the seat that owns the merge queue); the runner opens nothing for it, holds no grant on it and delivers nothing to it; a step for it is a recorded hand-off (section 4.2) | Runner |
| `route` | Harness, model account, model and reasoning effort. The account is named, never a credential | Kernel, at open: the admitted manifest decides which combinations exist (`docs/app.md`, section 4.9) |
| `mode` | Ask, Agent or Auto, as the kernel defines them | Kernel |
| `profile` | A saved agent profile, pinned by revision. The profile is the role's standing instructions | Runner, at open; the pin is part of the digest |
| `images` | Whether the role may be sent images. It is **derived** from the route's admitted capabilities and cannot be set to `true` for a text-only model. A step whose recipe would carry an image to a role with `images = false` strips it and says so in the delivered context | Runner, when it assembles context |
| `budget` | `requests`: the role's session request budget, set at open. **Required, and a number, for every role the run opens**, consultants included. `turns`: the most deliveries the role may be given in one run (in the runner, one consultant step is one delivery). `fresh_starts`: the most fresh starts of the role's session in one run. In the existing application a consultant's `turns` is its consultation policy's consultation count, and one consultation is one bounded turn (section 8) | `requests` by the kernel; `turns` and `fresh_starts` by the runner before each delivery or restart |
| `grant` | What the role's session may reach, as the kernel's grant states it at open: the working copy (`read` or `write`), network (`none`, or `repository`: the run's repository through the kernel's relay, kernel design note section 4.7), and the Mitzo tools allowed in every mode. **Required for every role the run opens, and its tools always include `flow_report`**; never the tool that opens a session. Part of the digest | Kernel |
| `recipe` | The context recipe used for this role's steps | Runner |
| `retire_at_context` | The fraction of the context window at which the role's session gets a handover and a fresh start | Runner asks; kernel restarts (section 4.6) |

**What "read only" means for a consultant.** The kernel has one sandbox
profile for every mode; Ask mode is not a read-only sandbox. A consultant
in Ask mode can read its working copy without asking, and the relay
forwards the network reads its profile lists without an ask of their own
(kernel 4.7). Every shell command, file edit, push and session it opens
asks the owner. A Mitzo tool that its grant names, such as `flow_report`,
does not (kernel 3.11). So the bound on a consultant is **that no operation
with an effect that is reported to the kernel runs without the owner's
approval or his grant**. It is not a promise that it cannot try, nor one
about anything the harness does not report, which only the sandbox limits
(kernel 4). A definition that gives a consultant Agent or Auto mode is
marked as a widening change (section 5).

**Routes are not chosen at run time.** A run uses the routes of its
version. There is no fallback to another account or model; a route that
cannot be used fails the run's start with `route_unavailable` and the
reason the picker shows. Changing a route is a new version.

**Role routing.** This is the old role-routing idea (frontier planners,
workhorse coders, independent reviewers, each with its own model, effort
and account) made concrete. It adds no restructuring: a role is a route
plus what the role is for.

### 4.2 Steps, loops and skip rules

```toml
[[steps]]
id = "design"
role = "planner"
skip_if = { task_class = ["fix", "docs"] }

[[steps]]
id = "implement"
role = "implementer"
until = "pull_request_open"

[[loops]]
id = "review"
steps = ["review", "address"]
max_rounds = 3
exit_when = "review.verdict == 'approve'"
on_exhausted = "stop"          # or "continue_to_gate"

[[steps]]
id = "review"
role = "reviewer"
for_head = "unreviewed"        # the current head, if no review of it has ended

[[steps]]
id = "address"
role = "implementer"
skip_if = { last_verdict = "approve" }

[[steps]]
id = "merge_gate"
gate = ["ci_green", "centaur_clean", "repository_gate"]
on_fail = { enter = "review", at = "address" }   # back to the implementer
max_returns = 3

[[steps]]
id = "land"
hand_off = "lander"
```

**Step kinds.** A step is exactly one of:

| Kind | What happens | It ends when |
|---|---|---|
| Role turn | The runner delivers one message to the role, built from its recipe | The role has reported through `flow_report` **and** its turn has ended (section 6.3). A turn that ends without a report fails the step with `no_report` |
| Gate | The runner reads recorded facts | The gate's condition holds, or a fact shows it cannot (section 4.4) |
| Owner's choice | A question to the owner, with the options a role reported (`docs/app.md`, section 4.3) | The owner answers |
| Hand-off | A recorded hand-off to an `external` role, named by `hand_off`. Nothing is delivered: for a lander, the run's record makes the pull request appear in the merge queue view (`docs/app.md`, section 5.3), which the seat already reads, and pull-request watch wakes the seat as it does today | At once: the run is `ready_to_land` |

**Executions.** Each time a step runs it is a new **execution**, with a
durable ID: the run, the step, the loop's entry count, the round, the gate
return count and the attempt. The execution ID is the inbox key, so a
repeated hand-over of the same execution gives one entry, and a new
execution (a later round, or the same step after a gate return) always has
a new key and is never suppressed as a repeat.

**Waiting is on facts, not only on new events.** When a step starts, the
runner first checks the current facts, then waits for events.
`until = "pull_request_open"` ends the implement step when the role has
reported and a pull request for the run exists, however long ago it was
opened. `for_head = "unreviewed"` runs the review for the current head at
once if no review execution for that head has ended, and otherwise waits
for `pull_request_head_changed`. So a pull request that is never pushed to
again is still reviewed.

**Transitions.**

| From | When | To |
|---|---|---|
| A step | It passed or was skipped | The next step in order; inside a loop, the loop's next step |
| The last step of a loop | `exit_when` holds | The step after the loop |
| The last step of a loop | `exit_when` does not hold, round < `max_rounds` | The loop's first step, round + 1 |
| The last step of a loop | Round = `max_rounds` | `on_exhausted`: `stop` ends the run `stopped {review_rounds}`; `continue_to_gate` goes to the step after the loop |
| A gate | It holds for the current head | The next step |
| A gate | It failed, returns < `max_returns` | `on_fail`: enter the named loop at the named step, with a new loop entry and round 1; returns + 1 |
| A gate | It failed, returns = `max_returns` | The run ends `stopped {gate_returns}` |
| An implementer step in a loop (`address`) | Its turn ended, and **both** its `done` report and pull-request watch show the head it was delivered for | `passed {no_change}`. If the current entry has no verdict yet (it was entered from a gate return), the step after the loop. If its last verdict is `changes` (the implementer declined it), the loop's `on_exhausted`: `stop` ends the run `stopped {review_declined}`; `continue_to_gate` goes to the step after the loop |
| An implementer step in a loop (`address`) | Its turn ended, and its report **or** pull-request watch shows a head other than the delivered one | Changed. The step waits until the watch shows **any** head other than the delivered one, then goes on as usual: the next review is for the watch's current head, whichever it is. If the watch never moves (a rejected push, a wrong head in the report), the wait is bounded by `max_wall_time` and the run ends `stopped {deadline}` |
| A gate, after the loop was left by `no_change` | Pull-request watch shows a head that no review in the current entry has read (a push it had not yet seen at turn end) | The loop again at its first step, as a new entry counted as a gate return; if returns are already at `max_returns`, the run ends `stopped {gate_returns}` |
| Any step | A stop rule fires (section 4.6) | The run's stop |

**An address turn that pushes nothing does not wait for a push.** The
implementer may judge the findings wrong, or a gate return may have been
a flaky check that it re-ran without a push. It counts as no change only
when its `done` report and pull-request watch both show the delivered
head at the turn's end. Either one alone can be wrong: the watch can show
an old reading, and a turn may push after it reports (section 6.3). So a
different head in either is treated as a push and waited for, and a push
neither had seen by the turn's end brings the loop back when the watch
shows it. A declined `changes` verdict follows the
loop's `on_exhausted`, so a flow that sends unapproved changes to the
owner still does. A flaky check re-run without a push goes back to the
gate on the same head, and a gate that is still red is another return,
bounded by `max_returns`. If a head the reviewer has not read appears
anyway, the loop runs again for it. The scorecard records each
`no_change`, so a version whose implementer often declines findings shows
it.

**An unapproved change needs a reviewer at the gate.** Because
`continue_to_gate` can send a change whose last verdict is `changes` to
the gate, the validator refuses a definition that uses it unless the gate
step after that loop includes `centaur_clean`. `review_approved` does not
count, because the flow's own reviewer has just said `changes` for that
head; nor does `repository_gate` alone, since a repository may require
only CI.

A loop entered again after a gate return gets its full `max_rounds` again,
and `exit_when` and `last_verdict` read only that entry's reports, so an
approval from before a gate return neither skips the fix nor exits the
loop. A loop entered at a later step (`at = "address"`) runs that step in
round 1 and its first review in round 2, so each re-entry allows
`max_rounds − 1` reviews, and a run has at most
`max_rounds + max_returns × (max_rounds − 1)` review executions (9 for
version 1); the reviewer's `turns` budget bounds them first if it is
smaller.

**Seven traces**, for version 1 (section 8), each to be a runner test:

| Case | What happens |
|---|---|
| A pull request opened, never pushed to again | implement ends at report and PR open; review runs at once for that head (`unreviewed`); approve: address skipped; loop exits; gate |
| Review exhausted, then CI red | Three reviews say `changes`; `continue_to_gate`; CI is red: return 1 enters the review loop at address (new execution, round 1); the implementer pushes; review runs for the new head |
| Approved, then CI red | The review approves; address is skipped; the loop exits; CI is red: return 1 starts a new loop entry with no verdict, so address runs with the gate report; the implementer pushes; round 2 reviews the new head |
| Repeated gate returns | Each red gate is a new return with new executions; with `max_returns = 3`, the fourth failure ends the run `stopped {gate_returns}` and is an item in Needs you |
| An address turn that pushes nothing | A review says `changes`; address reports the delivered head: `passed {no_change}`, then version 1's `continue_to_gate` goes to the gate, where `centaur_clean` judges it (a `stop` flow ends `stopped {review_declined}`). Or: CI is red, return 1 enters at address with no verdict, the implementer re-runs the flaky check without a push: `no_change`, the gate reads the head again and passes if the re-run is green |
| A push the watch has not yet seen | Address reports a new head, but pull-request watch still shows the delivered one: changed; the step waits until the watch shows any other head, then the next review is for the watch's current head. Never `no_change` |
| A push after the report | Address reports the delivered head, then pushes before its turn ends. If the watch shows the push by the turn's end: changed, and the next review is for it. If not: `no_change`, and when the watch shows the push, the loop runs again for it as a gate return (or the run stops `stopped {gate_returns}` if none is left) |

**Skip rules are a closed list of predicates** over facts the run already
has. A model's opinion is not one of them.

| Predicate | True when |
|---|---|
| `task_class = [...]` | The work item's declared class (section 4.7) is in the list. The class is set by whoever starts the run |
| `diff_lines_at_most = N` | The pull request's diff at its current head is at most N lines |
| `paths_only = [...]` | Every changed path matches one of the globs |
| `last_verdict = "..."` | The last verdict of the loop's review step **in the current loop entry** was this value. A new entry, including one after a gate return, starts with no verdict |

A skipped step is recorded as `skipped {rule}` with the facts the rule
read. Predicates combine with `all = [...]` and `any = [...]`; there is no
other expression language. `exit_when` takes the same comparisons over a
step's reported fields.

**What a definition cannot change.** The repository's own merge gate (for
this repository, `docs/merge-gate.md`) is not a flow setting. A flow can
add gates and can stop before the merge gate; it cannot remove, weaken or
reorder the repository's gate. A definition names no repository (the
owner picks one at start), so it cannot list another repository's gates.
Instead it uses one gate, `repository_gate`, which stands for whatever
the chosen repository requires (section 4.4), and the validator refuses a
definition whose `land` step is not preceded by a gate step that includes
`repository_gate`.

### 4.3 Context recipes

The investigation behind this document found the existing consultation
recipe **advisory**: a consultant was given a fresh checkout of the default
branch, its recipe's `diff` entry filled nothing, and an Opus reviewer
reviewed code that did not contain the change. A flow's recipe is therefore
**assembled by the runner and enforced**: a required source that cannot be
had fails the step **before any model turn** with `context_unavailable`.

```toml
[recipes.review]
sources = [
  { source = "brief" },
  { source = "plan", required = false },
  { source = "diff", at = "head", required = true },
  { source = "excerpts", around = "diff", lines = 40 },
  { source = "findings", from = "review", rounds = "previous" },
]
max_bytes = 128000
head_must_match = true
output = "review_verdict"      # the report schema, section 6.3
```

| Source | What it is |
|---|---|
| `brief` | The work item's brief and acceptance criteria |
| `plan` | The planner's reported plan for this run |
| `diff` | The pull request's diff from its merge base to `at = "head"`, the head commit the step was started for |
| `excerpts` | Lines of the changed files at that head, around the diff |
| `files` | Named paths at that head |
| `findings` | Earlier review findings of this run, by step and round |
| `gate_report` | The last CI failure summary or Centaur report for the head |
| `handover` | The role's own handover, after a fresh start |

**Rules.**

- **Sources are optional unless marked.** Only a source with
  `required = true` can fail a step with `context_unavailable`. An empty
  source (no earlier findings, no gate report yet) is not unavailable: it
  is delivered as empty and says so. An optional source that cannot be
  had is left out and the context says which.
- **Exact head.** Every code source is read at one commit, the head the
  step started for. The delivered context names it, and a reviewer's
  report must name the same commit (`head_must_match`), or the step fails
  with `head_mismatch`. A push during a review does not change what that
  review read; it causes the next round.
- **The byte cap is a hard maximum.** Sources are added in the order
  listed. A required source that does not fit fails the step with
  `context_over_cap`; an optional one is cut to fit and the cut is stated
  in the context. The runner never sends more than `max_bytes`.
- **The assembled context is recorded** by its digest and per-source byte
  counts, so a scorecard can say what a role was given.
- **The recipe does not replace a working copy.** A consultant with read
  tools still reads its own working copy; the recipe guarantees the change
  is in front of it whatever that copy holds. Whether a consultant's
  working copy can be placed at the head is section 13's first open point.

### 4.4 Gates

A gate is read from facts the application already records. The runner does
not poll GitHub; pull-request facts come from the application's
pull-request watch (`docs/app.md`, section 5.3).

| Gate | Holds when |
|---|---|
| `ci_green` | Every required check is green **for the current head** |
| `centaur_clean` | Centaur's final report for the current head is "LGTM — no issues found." with recommendation `merge`, zero in each of its four counts, and no open review threads |
| `repository_gate` | Everything the chosen repository requires before a merge holds for the current head, **apart from base freshness**, as pull-request watch reports the repository's gate (for this repository, `docs/merge-gate.md`: CI, the Judge, Centaur's final status and code-owner review where a protected path changes) |
| `owner_pick` | The owner answered the step's question |
| `review_approved` | The flow's own reviewer reported `approve` for the current head. A `changes` verdict for the current head fails it, so the step's `on_fail` applies instead of waiting |

A gate that cannot hold yet keeps the step `running`. A fact that shows it
failed (a red check, a Centaur `fix`) fails the step with the gate's code,
and the step's `on_fail` decides what follows. A head that moves while a
gate is being read restarts the gate for the new head. These gates are
evidence for the merge queue; the merge itself still needs the
repository's gate on the exact head at the time of merge.

**Base freshness is the landing's, not the flow's.** A base branch that
moves is ordinary churn, not a failure of the work, so no flow gate reads
it and it never counts as a gate return. The repository's landing turn
(for this repository, the merge gate's one-at-a-time update of the
branch) brings the head up to date after the run is `ready_to_land`.

### 4.5 Triggers

**A run starts only from the owner's command.** The owner picks a flow
(or takes the default), a work item and a repository, and starts. That one
command is section 6.2's.

**A run advances only on events.** There is no polling and no clock-driven
check. The events are a closed list:

| Event | From |
|---|---|
| `role_reported` | A role's `flow_report` call |
| `turn_ended` | The kernel's turn state for a role's session, as the gateway forwards it to its services |
| `pull_request_open`, `pull_request_head_changed` | Pull-request watch |
| `ci_result`, `centaur_report`, `threads_changed`, `gate_changed` | Pull-request watch, for the current head |
| `owner_answered`, `owner_stopped` | The owner's commands |
| `deadline` | The runner's own one-shot due time for the run (section 4.6) |

A `deadline` is not an inbox wake, which delivers a turn to a session. It
is one due time per run, recorded in the run ledger when the run starts;
the runner fires it once, also when it finds it past at recovery. It is
not polling and never repeats.

**After the run ends, no events reach it.** The late scorecard fields
(`landed`, late quality) are therefore not filled by the runner: the
weekly review's code stage (section 9) reads the repository's history for
runs that ended `ready_to_land`, and records them as later records. Until
that pipeline exists, they are `pending` or `not_measured` (section 13).

### 4.6 Budgets and stop rules

**What bounds a run, and who enforces it.**

| Bound | Enforced by | Hard? |
|---|---|---|
| Each role's session request budget | The kernel, which refuses requests past it | Yes |
| The installation's daily request cap | The kernel | Yes |
| Turns, consultations and fresh starts per role | The runner, before it delivers a turn or asks for a restart | Yes, at step boundaries; a turn in progress is not cut |
| Rounds of a loop; returns from a failed gate | The runner | Yes, at step boundaries |
| Tokens | Not a limit. Reported per turn and recorded, labelled as the provider reported them | No |

**The run's total is bounded by construction.** The runner opens no
session of its own (section 6.3), and every session a run opens has a
numeric request budget (section 4.1). A role's session can be given a
fresh start at most `fresh_starts` times. So a run's requests are at most

> Σ over the run's opened roles of `requests × (1 + fresh_starts)`

and this holds whether or not a fresh start keeps the session's count.
If the kernel keeps the count across a fresh start (section 13), the bound
tightens to the sum of `requests`. Turns and consultations bound how often
a role is asked, not what one turn spends; only `requests` bounds that.
The kernel has no budget for a run: its budgets are each session's and the
installation's daily cap (`docs/kernel.md` section 4.3), and this design
needs none. The installation's daily cap bounds all runs together.

**The runner fences deliveries; it does not cut turns.** Every stop rule
stops the runner delivering, restarting or advancing. A turn already
running goes on until it ends, its session's budget refuses it, or the
owner presses Stop: a service holds no stop (`docs/kernel.md` section
3.5: a service still cannot cancel, close or abandon). So `max_wall_time` is a
deadline for new work, not a hard execution cutoff, and the Needs you item
for a stopped run offers the owner's Stop for any of its sessions that has
a turn running.

**Stop rules**, a closed list:

| Rule | Effect |
|---|---|
| `review_rounds` | A loop reached `max_rounds` with `on_exhausted = "stop"` |
| `review_declined` | The implementer declined a `changes` verdict (`no_change`) in a loop with `on_exhausted = "stop"` |
| `gate_returns` | A gate failed again after `max_returns` returns, that is on its `max_returns + 1`th failure |
| `role_budget` | A role's turns, consultations or fresh starts are spent, or its session refused a request for its budget |
| `deadline` | The run's `max_wall_time` passed |
| `context_retire` | Not a stop. A role reached `retire_at_context`: the runner asks it for a handover, then asks for a fresh start of its session, seeded with the handover and its recipe. The run goes on |
| `owner_stop` | The owner stopped the run, or pressed Stop on one of its sessions |

Every stop is an item in Needs you, with the stop's reason, what the run
had reached and the commands that resolve it: continue under a raised
bound (recorded as an override on the run, not a new version), or cancel.

### 4.7 The scorecard

A run leaves one scorecard when it reaches a terminal state. Its fields are
**fixed by a scorecard schema with its own version**, separate from the
flow's, so that changing a flow never changes what is measured. Every
value that could not be measured is `null` with a reason from a closed
list (`not_reported`, `not_applicable`, `not_measured`), never zero.

| Group | Fields |
|---|---|
| Identity | Run, flow, version, definition digest, scorecard schema version, work item, task class, repository, pull request, start and end; how the version was assigned (default, trial draw, or picked by hand) |
| Executor | Executor kind: `advisory` (the existing application, section 8) or `enforced` (the runner); the executor's build; the effective revisions and digests of everything the run actually used that is not in the definition digest: for the existing application the worker template and consultation policy, for both the profiles; the effective budgets, and every override with its command |
| Steps | The observed trace: each step execution as `executed`, `skipped {rule}`, `deviated {how}` (an advisory executor did something the definition does not have) or `unknown {reason}`. For `enforced` runs it is read from the ledger; for `advisory` runs from what the existing application records, with `unknown` where it records nothing |
| Outcome | Terminal state and reason; whether it was `ready_to_land`; late field: `landed` and when |
| Per role | Account, model and effort as run; turns; requests; input, output and cache tokens as reported; consultations; fresh starts; tool errors; context bytes delivered |
| Review | Rounds used; the flow reviewer's findings per round, blocking and other; whether the last verdict named the head |
| Gate | Centaur cycles to a clean report; Centaur findings in total; CI runs that were red on a run's head |
| Owner | Owner messages into the run's sessions; approvals asked and answered; stops; owner's choices; overrides |
| Time | Wall time from start to the run's terminal state, whatever it is, with that state; late field: to `landed` |
| Late quality | Late field, observed for 14 days after landing: `reverted`, `fixed_forward` (a later change references it as a fix), `none_seen`, or `pending` until the 14 days have passed, or `unobservable` (the run never landed) |
| Cost | GitHub requests attributed to the run, if measured |

**Task class** is one of a closed list (`server`, `client`, `docs`,
`spec`, `fix`, `landing`, `other`), set by whoever starts the run. It is
what makes comparisons fair (section 9) and what skip rules read. It is
declared, not inferred, so it cannot drift with the model.

## 5. Versioning

- **A published version never changes.** Editing makes a draft; publishing
  the draft makes the next version. The definition digest is over the
  canonical form, including the pinned profile revisions, so two versions
  with the same digest are the same flow.
- **A run pins its version at start** and keeps it. Publishing a new
  version, withdrawing one, or retiring the flow never changes a run in
  progress.
- **The owner publishes.** Every version is published by the owner's
  command. A draft may be written by an agent (section 9) but only the
  owner makes it runnable.
- **Every version shows its change** against the version it was made from:
  the fields changed, and a written reason. Changes that widen what runs
  may spend or reach are marked: a new account or model, a higher budget,
  a mode change, a removed gate of the flow's own. These need no separate
  approval, since the owner publishes every version, but they are shown
  first.
- **One default.** Each flow has one default version, which a run gets
  unless the owner picks another. An optional trial version is section 9.
- **Profiles are pinned**, not followed. A new revision of a profile a
  role uses is a new version of the flow when the owner adopts it. So a
  scorecard always means one fixed set of instructions.

**Where versions are kept** is decision F2. The owner decided on the
application's store, as owner commands with recorded revisions, readable
and editable from the phone, with each version exportable as its TOML file.
A flow is the owner's configuration, like a pipeline's binding, not code
paired with a commit like a pipeline's definition; and the owner asked to
edit it in settings.

| Option | For | Against |
|---|---|---|
| **The application's store; owner publishes from settings; export as a file (decided, F2)** | Edited from the phone; publishing is one command; immutable versions and diffs give the review trail | Not reviewed by pull request |
| Files in a repository, published by merging a pull request | "Process is code" in its strongest form: every change reviewed and gated | Every tweak of a byte cap waits for CI and Centaur; editing from the phone means an agent writes the pull request |
| A repository is the record, and the settings editor opens the pull request | Both | Two places to look, and the gate's latency on every edit |

## 6. Runtime: who runs a flow

### 6.1 Placement

The 2026-12-10 decision puts orchestration in this repository. Inside it
there are three places a flow runner could live, and only one fits the
kernel as accepted.

| Option | For | Against |
|---|---|---|
| **A named service in the application's services process, under `apps/` (decided, F1)** | Fits the kernel as accepted: it delivers through the inbox to sessions the owner opened, under grants he gave (kernel design note, revision 21, decision E1); it reads pull-request facts the application already has | It is application code, not kernel code; its guarantees are its own (section 6.4) |
| A separate flow state machine housed in the orchestrator, sharing its ledger and sequencing code | One durable ledger implementation, one recovery discipline, one service to supervise | Decision A does not forbid this: it is about a pipeline's agent stage, which a flow is not. Against it: the orchestrator holds no `deliver` grant and is specified as having nothing to run until the kernel can host programs; it would gain the flow's event inputs (turn state, pull-request watch) and its owner commands, and a fault in one would stop the other |
| As pipelines whose agent stages wait | One concept | An agent stage ends when the inbox accepts its message (`docs/app.md`, decision A); waiting would make the orchestrator a second owner of turns, which that decision refused |
| In the kernel | The kernel's guarantees for runs | Needs a standing open and a run budget, which the kernel leaves out of version 1 (decision D4, `docs/kernel.md` sections 13.1 and 3.5). Not available |
| In the existing application's server | Fastest | Refused by the 2026-12-10 decision; ends with every deploy |

So "runtime ownership in the kernel" means this: **the kernel owns every
session, turn, mode, approval, grant and budget a flow uses, and enforces
them; the flow runner owns only the order.** The runner decides which role
acts next and what it is given. It cannot widen anything the kernel
enforces.

### 6.2 Starting a run

The owner starts a run from a work item (`docs/app.md`, section 4.7) with
one command. Opening a session from a work item is the owner's own command
and asks no approval there. The start command does four things, in this
order; steps 1 and 2 are the owner's commands, sent by the gateway:

0. The gateway asks the runner, the run ledger's only writer, to record
   the run's **start intent**, pinned to its version and digest. The
   runner writes it, with a stable ID for each open and each grant, and
   returns the IDs. Nothing outside the ledger has happened yet.
1. The gateway opens one kernel session for each role of kind `session`
   and for each consultant role (below), and none for an `external` role,
   with that role's route, mode, profile, request budget, grant and
   working copy.
2. On each, the gateway grants the flow runner `deliver` and `restart` (kernel
   design note, revision 21, decision E1: grants per service and per
   session, given by the owner, revocable with `session.serve`).
3. The gateway reports each open's and each grant's outcome to the
   runner, which records it against its stable ID; the run becomes
   `running` only when every one is confirmed.

The opens and grants are the owner's commands and only the gateway sends
them, using the stable IDs as the kernel commands' IDs, so a repeat has
one effect. The runner never sends or repeats one. If the gateway is
interrupted part way, the run is `waiting {start_unconfirmed}`: the
gateway, when it is back, asks the kernel for each command's outcome by
its ID and reports it; a command the kernel never received is sent again
only by the owner's own "finish starting" in Needs you, with the same IDs,
or the owner cancels. If any open or grant is refused,
the run ends `failed {start_incomplete}` with the refusal, and the sessions
already opened are listed in Needs you for the owner to close: the runner
cannot close a session.

**One tap for the whole run.** This needs the gateway to send several
owner opens for one action of the owner's. Whether that is one command or
several is section 13's second open point.

**Consultants as sessions.** In the new application a consultant role is
a session of its own, in Ask mode, which the runner gives a fresh start
for each step, seeded with that step's recipe. So a consultant keeps no
conversation between steps unless the recipe passes one in, and its
context never grows past one step's. When rooms exist (`docs/app.md`,
section 5.4), a consultant may instead be a room member; that is a later
version of the same role, not a change to the model.

### 6.3 What the runner does, and may not do

- **It delivers one message per role turn**, through the application's
  inbox, keyed by the execution ID of section 4.2 (run, step, loop entry,
  round, gate return and attempt), so a repeat of one execution gives the
  same entry and a new execution never collides with an old one.
- **Roles report through one Mitzo tool, `flow_report`**, allowed in every
  mode on the run's sessions (a named-tool allowance, kernel design note,
  decision V10). Its argument is validated against the step's report
  schema: a plan, a verdict with findings and the head it read, or "done"
  with a pull request and the head it left. Free text is never parsed for a decision.
- **A report is bound to its caller and its execution.** The runner
  accepts a report only when the calling session and turn, as the kernel
  identifies them on the tool call, are the session of the role whose
  execution is active, in the turn that execution delivered; the report
  names that execution's ID and, for code, its head. Each step's report
  schema belongs to its role, so an implementer cannot report a verdict.
  One report per execution, and it is immutable: a second is refused
  `report_conflict`, and one for an execution that is no longer active is
  refused `report_stale`.
- **A step ends at its turn's end, not at the report.** A turn may go on
  after reporting, and push. So the runner advances when the reported
  turn has ended, and then reads the facts again: a verdict applies only to
  the head it names, and a push after it makes that head no longer
  current, so `review_approved` does not hold for the new head and the
  next review runs for it.
- **It reads turn state** for its sessions as the gateway forwards it to
  its services (decision D1, route (b), `docs/kernel.md` section 13.1).
- **It may ask for a fresh start** of a run's session with `restart`, only
  when that session has no turn, as decision D2 allows a service.
- **It never opens a session, never stops a turn, never merges, never
  pushes, and never acts as the owner.** A stop is the owner's; a merge is
  the merge gate's and the owner's.

### 6.4 The run ledger and recovery

The runner keeps a durable, append-only run ledger on the `journal` crate,
with the orchestration specification's storage rules (its section 2.3):
one writer, a step's intent written and flushed before the step is taken,
a failed write stops the runner, recovery finishes before anything starts,
and damage is refused, not skipped. A run records:

| Record | Carries |
|---|---|
| Run started | Flow, version, digest, work item, task class, the sessions opened and their grants |
| Step intent, ended | Step, round, kind, the head it was for, the recipe digest and byte counts; the report digest; state and reason |
| Gate read | The facts read and their source event |
| Stop, override, cancel | Rule or command, and its ID |
| Scorecard | Section 4.7's fields; late fields as later records |

Every action outside the ledger has an intent written first, with a
stable ID: each open and grant at start, each hand-over (keyed by its
execution ID), each fresh start, and each stop.

**Recovery** finishes before anything new starts, and settles each intent
without an outcome:

| Intent | Settled by |
|---|---|
| An open or a grant at start | Not by the runner. The run stays `waiting {start_unconfirmed}` until the gateway reports each outcome, as section 6.2 says; a command not received is repeated only by the owner's "finish starting" |
| A hand-over | Asking the inbox by its key: not handed over (hand it over, unless the run has a stop intent), accepted (wait for the report and the turn's end), or unknown (the run is `waiting {delivery_unknown}` until the inbox settles it) |
| A fresh start | Asking the kernel for the restart command's outcome by its ID. One that was not received is repeated only if the session still has no turn |
| A stop | The stop's settling, below |

Gates are read again from pull-request watch. A restart of the
application's services or the gateway does not end a run, because its
state is in the ledger and its sessions are the kernel's.

**Stopping and cancelling.** A stop intent is written first and is final:
after it, nothing of that run is handed over or restarted, by recovery or
anything else. Then the runner asks the inbox to cancel each of the run's
hand-overs not known to be delivered, by key, and records each answer:
prevented, already delivered, or delivery unknown (`docs/app.md`, section
5.1). The run is `cancelled` or `stopped` only when every answer is
prevented or delivered; until then it is `waiting {delivery_unknown}`, and
it never claims a message was prevented that the inbox has not confirmed.
A turn already running is not cancelled by the runner; the Needs you item
offers the owner's Stop for it.

## 7. In the application

### 7.1 Picking a flow

Starting work on a work item shows the flows, the default first, with each
one's default version, its roles and routes in one line, and its recent
results for the work item's task class (median wall time, rounds, landed
share, n). The owner picks one, sets the task class, and starts. There is
no brief to write: the work item's brief is the `brief` source.

### 7.2 Editing

Settings has a Flows section. A flow's page lists its versions, newest
first, with the default and trial marked. Editing opens a draft as a form:
roles (with the same account and model picker chats use, unusable
combinations disabled with their reason), steps and loops, recipes, gates,
budgets and stop rules. The validator runs as the owner types. Publishing
shows the change against the base version, the widening changes first,
and asks for a reason.

### 7.3 A run

A run's page shows its steps in order with their state, round, role,
model, duration and requests; the head each step was for; the gates with
their facts; and links to the role sessions. A stopped run shows its rule
and the commands that resolve it. Raw model output is in the sessions, not
on this page.

### 7.4 Comparing versions

A flow's comparison view puts two versions side by side, per task class:
n runs, outcome shares, and the median and range of each scorecard metric.
A group with fewer runs than the evidence floor (section 9) is shown as
"not enough runs", not as a number.

## 8. Flow version 1: today's flow

Today's flow, as the slices of the open-model-implementer feature define
it (S1 to S5), written in the model. Account names are placeholders. The
values marked *F7* were the open values; the owner decided them as
proposed here (decision F7).

```toml
flow_id = "implement-review"
version = 1
scorecard_schema = 1
max_wall_time = "24h"                     # F7

[roles.planner]
kind = "consultant"
route = { harness = "claude-code", account = "personal-claude",
          model = "claude-opus-5-5", effort = "medium" }
mode = "ask"
profile = { id = "planner", revision = 2 }
budget = { requests = 60, turns = 2, fresh_starts = 2 }   # requests: F7
grant = { working_copy = "read", network = "none", tools = ["flow_report"] }
recipe = "plan"

[roles.implementer]
kind = "session"
route = { harness = "claude-code", account = "open-models",
          model = "glm-5.3", effort = "default" }   # or DeepSeek V4.1 Flash, Muse Spark
mode = "auto"
profile = { id = "implementer", revision = 1 }
images = false
budget = { requests = 400, fresh_starts = 3 }        # F7
grant = { working_copy = "write", network = "repository", tools = ["flow_report"] }
recipe = "implement"
retire_at_context = 0.6

[roles.reviewer]
kind = "consultant"
route = { harness = "claude-code", account = "personal-claude",
          model = "claude-opus-5-5", effort = "medium" }
mode = "ask"
profile = { id = "reviewer", revision = 2 }
budget = { requests = 80, turns = 9, fresh_starts = 9 }  # F7
grant = { working_copy = "read", network = "none", tools = ["flow_report"] }
recipe = "review"

[roles.lander]
kind = "external"
filled_by = "seat"         # the seat that owns the repository's merge queue

[recipes.plan]
sources = [{ source = "brief" }, { source = "files", paths = "from_brief", required = false }]
max_bytes = 48000
output = "plan"

[recipes.implement]
sources = [{ source = "brief" }, { source = "plan", required = false },
           { source = "findings", from = "review", rounds = "previous" },
           { source = "gate_report" }]
max_bytes = 64000

[recipes.review]
sources = [{ source = "brief" }, { source = "plan", required = false },
           { source = "diff", at = "head", required = true },
           { source = "excerpts", around = "diff", lines = 40 },
           { source = "findings", from = "review", rounds = "previous" }]
max_bytes = 128000
head_must_match = true
output = "review_verdict"

[[steps]]
id = "design"
role = "planner"
skip_if = { task_class = ["fix", "landing"] }

[[steps]]
id = "implement"
role = "implementer"
until = "pull_request_open"

[[loops]]
id = "review"
steps = ["review", "address"]
max_rounds = 3                                       # F7
exit_when = "review.verdict == 'approve'"
on_exhausted = "continue_to_gate"

[[steps]]
id = "review"
role = "reviewer"
for_head = "unreviewed"

[[steps]]
id = "address"
role = "implementer"
skip_if = { last_verdict = "approve" }

[[steps]]
id = "merge_gate"
gate = ["ci_green", "centaur_clean", "repository_gate"]
on_fail = { enter = "review", at = "address" }
max_returns = 3                                      # F7

[[steps]]
id = "land"
hand_off = "lander"
```

**How today's pieces map.**

| Today | In the model | Enforced today? |
|---|---|---|
| A saved worker template on a free open-model account (S3) | `roles.implementer.route`, `mode`, `profile` | Yes, by the existing application at open |
| A standing planner and reviewer route policy (S3) | `roles.planner` and `roles.reviewer`: routes, effort, `turns` (the policy's consultation count), `max_bytes` | Yes: the policy's consultation count and context bytes are hard |
| Planner and reviewer profiles, revision 2 (S2): name the base planned against; stop and name a missing diff or head instead of reviewing the wrong tree | `profile` pins; `head_must_match` | Partly: by the profile's instruction, which is advisory |
| Consultants review the lead's head, with the diff attached (S1) | `recipes.review`: `diff` at `head`, required | After S1 lands: yes, a consultation that cannot get the head fails before any model turn |
| Text-only models never receive images (S4) | `images = false`, derived from the route | After S4 lands: yes |
| Per-turn token telemetry and a per-model roll-up (S5) | Section 4.7 | After S5 lands, for the fields it records; S5 should tag each worker with `flow_id`, version and digest |
| The worker's brief, written by hand | `brief` source plus the steps | No: in the existing application the steps are written into the implementer's first message, and the implementer follows them |
| Retire at about 60% of context | `retire_at_context = 0.6` | By the existing rotation, where the worker's chat has it |
| CI and Centaur as the merge gate; the seat lands | `merge_gate`, `land` | Yes, by the repository's gate |
| Pull-request watch wakes; no polling | Section 4.5 | Yes |

**What the existing application does with version 1, and no more.** It
records the flow, version and digest on the worker it opens, opens it
from the template and policy above, and writes the steps into the
worker's first message. The order, loops and skips are therefore
**advisory** there: the implementer is asked to follow them, and nothing
stops it doing otherwise. The owner accepted that for version 1
(decision F8) on two conditions: the scorecard records the
executor as `advisory`, with the template and policy revisions it
actually used and the step trace it can observe (rounds, consultations,
skips, deviations, and `unknown` where it cannot tell); and advisory runs
are never compared with enforced ones (section 9). The existing
application does not load definitions or run steps; the first runner that
enforces order is section 6's. Its version 1 tag is the digest of a pinned
canonical copy of section 8's definition (slice 2), so the tag means the
same text in both executors.

**What the consultant kinds mean there.** In the existing application a
consultant is a consultation through the policy, made by the implementer
during its own turn. In the new application it is a session the runner
delivers to (section 6.2). The definition is the same; the runner differs.

## 9. The weekly review

The owner asked for versions to be compared each week on real results.

**What is compared.** Runs grouped by flow, version, task class and
executor kind. Never across task classes: a docs run and a server run say
nothing about each other. Never across executor kinds: version 1 advisory
in the existing application and version 1 enforced by the runner are the
same definition and different treatments. Runs with an override, and runs
whose version was picked by hand, are reported apart. A difference in the
executor's build or the effective template, policy or profile revisions
within a group is shown with the group. Every run counts, including
stopped, cancelled and failed ones; dropping them would make a version
look better by failing more. A run is placed in the week it **started**,
and runs still going are shown in that week as "running", so slow runs do
not drop out of view.

**What is reported**, per group: n; outcome shares; median and range of
wall time, review rounds, Centaur cycles, red CI runs, owner messages,
and requests and reported tokens per role and per account; late-quality
results, with `pending` and `unobservable` shown apart from `none_seen`.
Medians, because a handful of runs has outliers. Each metric shows its
own measured n and its count of nulls by reason, since a metric can be
missing for some runs of a group.

**The evidence floor.** A group with fewer than five runs is "not enough
runs". The review says so and draws no conclusion from it. Five is a
floor, not a significance test: with a few runs a week, a real difference
will often not show, and the review should say "no evidence either way"
rather than call it.

**Trial versions** (decision F4). To compare two versions on the same
weeks rather than week on week, a flow may have one trial version with a
share the owner sets. Assignment is **randomised within task class**: at
start, the runner draws the version for the run's task class from a
recorded seed, with a blocked allocation (within each block of runs of
one class, the trial gets its share), and records the eligibility, the
block and the draw on the run. Alternating by run order is not used: it
can line up with the order work arrives in (a server change, then its
docs) and leave a version with no comparable runs in a class. The owner
can always pick a version by hand; that run is marked as picked and
reported separately. Where the two versions' runs are not shown to be
balanced in a class, the review calls the comparison observational.

**One change at a time.** A version should change one thing, or a small
set with one purpose, so that a difference can be attributed. The
comparison view shows how many fields differ.

**Who does the review.** A recurring review is a pipeline, by section 2's
line: a code stage computes the comparison from the scorecards, and an
agent stage wakes a design session (on Opus, as design work) with the
report. That session may write a **draft** version with its reasons and
the evidence it relied on. Only the owner publishes it (decision F6).
Until the orchestrator can host it, the review runs as a scheduled prompt
to a seat in the existing application, against the scorecards S5 records.

## 10. How this fits the other designs

| Design | Overlap | How this document resolves it |
|---|---|---|
| Orchestration (`docs/orchestration.md`) | Both sequence work with a durable ledger and closed reason lists | A flow is not a pipeline (section 2). The runner reuses the ledger's storage rules (section 6.4). Its weekly review is a pipeline. No program or model stage is used: the kernel has no program contract in version 1. Its own line between wakes and pipelines gains the same clause for flows (decision F5; slice 0) |
| The application (`docs/app.md`) | Inbox delivery; pull-request watch; Needs you; the picker; seats and workers | The runner delivers only through the inbox and reads pull-request facts from the watch; stops are Needs you items; the same picker. Section 5.2's line gains a clause for flows (decision F5; slice 0) |
| The kernel design note, revision 21 | Sessions, grants, budgets, the service's restart, the manifest's tool table | Nothing here changes the kernel's rules. It needs one addition to the admitted manifest's tool table: the Mitzo tool `flow_report`, classified there (it writes nothing to the workspace and is allowed in every mode by the grant's named-tool allowance, decision V10), and its provider routing each call, with the calling session and turn, to the runner. That is a manifest change with its own review (slice 7). A run's sessions are opened by the owner; the runner holds `deliver` and `restart` grants (E1, D2); budgets are sessions' (no run budget); no standing open (D4). The open points are section 13's |
| Symposium | Planner and reviewer as consultations, profiles, route policies | Today's consultation is version 1's consultant; S1 and S2 make its recipe enforced. In the new application a consultant is a session, then possibly a room member |
| Role-based model routing (the older, unstarted idea) | Independent model, effort and account per role | Section 4.1 is that idea, specified |

**Overlaps that are not resolved here:**

- The weekly review as a pipeline depends on the orchestrator's agent
  stage, which waits for the new application's inbox (orchestration
  specification, section 9).
- Rooms, when designed, may change how consultants are seated. They do not
  change the definition.

## 11. Implementation slices

Each slice fits one working session and ends with tests that pass in CI
against stubs. No slice makes a live model call in CI. Slice 0 is docs
only, so its check is the review. Slice 3 is in the
existing application's repository and its seat sequences it; all others are
this repository's, sequenced by the Mitzo Core seat.

| # | Slice | Acceptance tests | Depends on |
|---|---|---|---|
| 0 | **The shared line in the other designs** (decision F5): one docs-only pull request, opened once this document lands, that adds section 2's clause for flows to `docs/app.md` section 5.2 and to the line between wakes and pipelines in `docs/orchestration.md` | Both documents state section 2's three-way line: a wake, a flow, and anything else a pipeline. Neither still says that whatever is not a wake is a pipeline. Each cites this document | This document |
| 1a | **Definition schemas**: the definition, the report schemas (`plan`, `review_verdict`, `done`), and the closed lists the definition uses (step kinds, events, skip predicates, gates, stop rules, task classes). A protected path, so its own pull request with the owner's approval | Valid and invalid fixtures for each; version 1 of section 8 validates; a definition that lands without the repository's gates, sets `images = true` on a text-only route, opens a role with no numeric `requests` or with no grant that includes `flow_report`, uses `continue_to_gate` without `centaur_clean` in the gate after that loop, or uses an unknown predicate is refused | — |
| 1b | **Record schemas**: the run ledger's records, the scorecard (schema version 1) with its executor and step-trace groups, failure codes and null reasons. Protected path, as 1a | Valid and invalid fixtures; an advisory and an enforced scorecard each validate; a metric value outside its unit or a null without a reason is refused | 1a |
| 2 | **Definition library** in `apps/`: parse, validate, canonical form, digest, the diff between two versions with widening changes marked; a pinned canonical fixture of version 1 and its digest | The same definition in two key orders has one digest; a profile revision change changes the digest; every widening change in section 5 is marked; a validation error names its field | 1a |
| 3 | **Existing application: tag and record** (S3 and S5 there; the Mitzo seat sequences it): the worker opened from the template records `flow_id`, version and the pinned fixture's digest, executor `advisory`, and the template and policy revisions; the scorecard roll-up emits section 4.7's fields with null reasons and the step trace it can observe | A worker opened from the template carries the tag; a roll-up over stub runs gives schema-valid scorecards; an unmeasured field is null with its reason, never zero; a step it cannot observe is `unknown` | 1b, 2 (the pinned fixture) |
| 4a | **Step machine**: executions and their IDs, the transition table, waiting on facts, loops, gate returns, skip rules and stop rules, as a pure function over recorded events, with no storage | Section 4.2's seven traces; `no_change` only when the `done` report and the watch both show the delivered head, any other head is waited for, and a declined `changes` verdict follows `on_exhausted`; three red reviews stop or continue by `on_exhausted`; a skipped step records its rule and facts; a new execution never reuses a key; an approval before a gate return neither skips address nor exits the loop; the review bound is `max_rounds + max_returns × (max_rounds − 1)` or the reviewer's turns, whichever is smaller | 1a, 2 |
| 4b | **Ledger and recovery**: the run ledger on `journal` with section 6.4's intents and recovery table, the stop intent and cancel settling, against a fake kernel, a fake inbox and a fake pull-request watch | A crash between a start intent and its outcomes leaves the run `waiting {start_unconfirmed}` and the runner sends no open or grant; reported outcomes complete the start once or end it `start_incomplete`; a crash between intent and hand-over hands over once; a stop with a queued hand-over cancels it and waits on an unknown answer; nothing is handed over after a stop intent; a failed write stops the runner | 1b, 4a |
| 5 | **Recipe assembly**: sources, exact head, byte cap, digest, image stripping | A missing required diff fails the step with `context_unavailable` before any delivery; a report naming another head fails with `head_mismatch`; the cap is never exceeded; an optional source is cut and the cut stated; an image never reaches a text-only role | 4a; pull-request watch serving diffs at a head |
| 6 | **Starting a run** in the gateway: one owner action records the start intent, then opens the run's sessions with their routes, budgets and grants under stable IDs | Each session has its role's route, numeric budget and grant; the runner holds `deliver` and `restart` on exactly those sessions; a route the manifest does not admit fails the start with `route_unavailable` and opens nothing; a refusal part way ends the start `start_incomplete` and lists the opened sessions in Needs you; a gateway restart part way leaves `start_unconfirmed`, and only the owner's "finish starting" resends a command never received, with the same IDs | 4b; the kernel's grant commands |
| 7 | **Delivery and reports**: inbox hand-over by execution key, `flow_report` binding and validation, turn-state events, consultant fresh starts per step | A repeated hand-over gives one inbox entry; an invalid report fails the step with its code; an implementer's forged verdict and a delayed report from an old reviewer turn are refused (`report_conflict`, `report_stale`); a step advances only after its reported turn ends; a turn that ends without a report fails with `no_report`; a consultant's step starts from a fresh context with exactly its recipe | 5, 6; the application's inbox; the gateway's forwarding of turn state (decision D1); `flow_report` in the admitted manifest's tool table, with its provider routing calls and their calling session and turn to the runner (a manifest change, reviewed separately) |
| 8 | **Scorecard emission** in the runner | A run in each terminal state emits one scorecard, with `landed` and late quality `pending`; a run resumed after a crash emits once; usage fields come from the kernel's budget and usage events, null with `not_reported` where a provider gives none | 7; per-turn usage events |
| 9a | **Client: picker and run page** | The picker shows each flow's default version, routes and recent results by task class; the run page renders from recorded events alone; an unusable route is disabled with its reason | 2, 8 |
| 9b | **Client: the Flows settings section**: draft, validate, diff, publish | A draft validates as it is typed; publishing shows widening changes first and requires a reason; a published version cannot be edited | 2 |
| 9c | **Client: the comparison view** | Groups by flow, version, task class and executor kind; a group under the evidence floor shows "not enough runs"; each metric shows its n and nulls; running runs appear in their start week | 8 |
| 10 | **Trial versions, the weekly review pipeline and late fields** | Assignment within a task class follows the recorded seed and block, and replays to the same draws; the review's code stage records `landed` and late quality from repository history as later records, never by rewriting, with `pending` before 14 days and `unobservable` for runs that never landed; a picked run is marked; the review's report matches a hand computation over fixtures and never compares across task classes or executor kinds | 8, 9c; the orchestrator's agent stage |

**Order.** 0 first, so the three documents agree from the start; it
blocks nothing else. Then 1a, then 1b and 2; then 3 (in the existing application) in
parallel with 4a and 4b; then 5, 6, 7 and 8 in order; then 9a to 9c, and
10. Slice 3 gives scorecards tagged by version from the existing
application while the rest is built, so the weekly review has data before
the new runner exists.

## 12. Decisions

The owner decided every question below on 2026-12-21, each as this design
recommended. Each row gives the question, what was decided, and what was
set aside.

| # | Question | Decided | Set aside |
|---|---|---|---|
| F1 | Where does the flow runner live, within this repository? | **A named service in the new application's services process**, sharing the ledger crate's storage rules with the orchestrator as a library rather than a process (section 6.1) | A separate flow state machine in the orchestrator, sharing its ledger and sequencing code: sound, but it couples two services' faults and inputs. Pipelines whose agent stages wait, which contradicts decision A of the application spec. The kernel, once it has a standing open and a run budget, which is version 2 |
| F2 | Where are versions kept? | **The application's store**, published from settings and exportable as a file (section 5) | Files in a repository, published by merging; a repository as the record, edited through settings |
| F3 | Who sequences the steps in the new application? | **The runner**: roles are sessions it delivers to, consultants included. Determinism over trust: order, loops and skips are enforced, not asked for | The implementer, as today, with the flow setting only routes, limits and gates. That remains version 1 in the existing application, accepted there because it is measured (F8) |
| F4 | How are versions compared? | **Week on week, plus an optional trial version** assigned at random within task class by a recorded, blocked draw. Both versions then run in the same weeks; balance within a class is checked, not assumed, and a comparison not shown balanced is called observational (section 9) | Week on week only |
| F5 | The shared line between wakes and pipelines | **Flows are a third thing**, with section 2's clause, in both documents (section 2) | Making flows a kind of pipeline |
| F6 | May the weekly review publish a version? | **No: it writes drafts, and only the owner publishes** (section 9) | Letting it publish changes that widen nothing |
| F7 | Version 1's open values | **Section 8's values**: 3 review rounds, 3 gate returns, 24 hours of wall time; 60, 400 and 80 requests for the planner, implementer and reviewer; 9 reviewer turns; 2, 3 and 9 fresh starts | — |
| F8 | Version 1 in the existing application is advisory on order: the implementer is asked to follow the steps, and nothing stops it doing otherwise | **Accepted, measured**: the scorecard records the executor as `advisory` and every deviation, and advisory runs are never compared with enforced ones. It gives evidence now, and section 9 keeps it apart (section 8) | Not tagging the existing application's runs as a flow until the runner exists |
| F9 | When the flow's own review loop is exhausted without an approval | **`continue_to_gate`** for version 1: Centaur and CI decide. The merge gate is still required, so an unapproved change cannot land unreviewed, and the scorecard shows how often it happens (section 8) | `stop`, where the owner decides, at the cost of a tap per run |

## 13. Not decided here, and not verified

- **Nothing in this document has been run.** It was written from this
  repository's design documents, the kernel design note's revision 21
  decisions as `docs/kernel.md` and the application spec and
  orchestration specification record them, the open-model-implementer feature's slices, and an
  investigation of the existing consultation path on 2026-12-18.
- **A consultant's working copy at the head.** The kernel makes a
  session's working copy before it opens. Whether a fresh start can place
  it at a new commit, or a consultant must rely on the recipe's diff and
  excerpts alone, is not established. Until it is, `diff` is required
  for review, as section 8 has it.
- **One action, several opens.** Section 6.2 needs the gateway to open a
  run's sessions on one action of the owner's, as his own commands. That
  this counts as the owner's command for each is this document's reading
  of the application spec, section 4.7, and is not confirmed.
- **A session's budget across a fresh start.** Section 4.6's bound does
  not depend on it, through `fresh_starts`; if a restart keeps the
  session's count, the bound tightens. Whether it does is not verified against
  the kernel's text.
- **`flow_report` in the manifest.** A named-tool allowance can name only
  a tool in the admitted manifest's tool table. Adding `flow_report`, its
  classification, and its provider's routing of calls (with the calling
  session and turn) to the runner is not designed here beyond section
  6.3, and needs its own review before slice 7.
- **Late fields** need the weekly review pipeline, which waits for the
  orchestrator's agent stage; until then `landed` and late quality stay
  `pending` or `not_measured` in the new runner. The existing application's
  roll-up (slice 3) can fill `landed` from its own pull-request records.
- **Turn state reaching a service.** Section 6.3 relies on decision D1's
  forwarding carrying turn ends for sessions where the service holds
  `deliver`. Not verified.
- **An open-model account on the kernel.** The kernel's version 1
  account kinds are an API key and a personal account for each of two
  providers (`docs/app.md`, section 4.9). Whether the free open-model
  account version 1's implementer uses can be admitted as one of them is
  not established. Until it is, version 1 with that implementer runs only
  in the existing application.
- **Usage on open-model accounts.** Whether the open-model provider
  reports cache tokens, and in what form, is not known; the scorecard has
  `not_reported` for it.
- **GitHub requests per run** are not attributable today; the field is
  `not_measured` until they are.
- **Rooms** are not designed. Section 6.2 does not depend on them.

## 14. Response to the cross-family review

An independent reviewer from another model family (GPT-6 Astra) read the
first revision at `6723a30` and found it not ready: seven blocking
findings and two others. It confirmed that decision D2 lets a granted
service fresh-start an idle session with its own seed. Each finding is
accepted.

| # | The finding, in plain words | What changed |
|---|---|---|
| B1 | Consultants had no request budget, so "bounded by construction" had missing terms | Every opened role has a numeric `requests`; `fresh_starts` bounds restarts, and the run's bound holds whether or not a restart keeps the count (sections 4.1 and 4.6; F7) |
| B2 | The step machine was ambiguous: a pull request never pushed again was never reviewed; a gate return into an exhausted loop, and its inbox key, were undefined | Executions with durable IDs that are the inbox keys; waiting on current facts; a transition table; gate returns re-enter the loop with a new entry; three traces (section 4.2) |
| B3 | A report was validated but not bound to its caller, its execution or the turn's end | Reports are bound to the calling session and turn and to the active execution, one and immutable; a step ends at its turn's end; a verdict applies only to its head (section 6.3; slice 7) |
| B4 | Start, restart and cancel had no intents, so a crash could leave untracked sessions or a cancelled turn deliverable | A start intent with stable IDs before any open; intents for every outside action; a recovery table; a final stop intent and cancel by key, settled before a stop is claimed; the runner still cancels no running turn (sections 6.2 and 6.4; slice 4b) |
| B5 | Ask mode is not a read-only sandbox, the role's reach was unstated, and the deadline was not a cutoff | A role's `grant` is in the definition; "read only" is restated as "nothing takes effect without the owner's approval"; the runner fences deliveries and does not cut turns (sections 4.1 and 4.6) |
| B6 | Advisory and enforced executions, template or policy changes and overrides could not be told apart | Executor kind and build, effective revisions, budgets and overrides, and an observed step trace in the scorecard; comparisons by executor kind, overrides apart; wall time for every terminal state; per-metric n; runs placed by start week (sections 4.7, 8 and 9; F8) |
| B7 | Alternating by sequence could line up with the order work arrives in | Randomised, blocked assignment within task class from a recorded seed; observational where balance is not shown; late quality with `pending` and `unobservable` (sections 4.7 and 9; F4) |
| N1 | Slices 1, 4 and 9 were too broad; slice 3 tagged digests before digests existed | Split into 1a and 1b, 4a and 4b, 9a to 9c; slice 3 depends on slice 2's pinned fixture; prerequisites named (section 11) |
| N2 | F1 compared placements unfairly, and two policy choices were buried in section 8 | F1 compares a flow machine inside the orchestrator fairly; F8 (advisory version 1) and F9 (`continue_to_gate`) are owner decisions (sections 6.1 and 12) |

**Centaur, at `265b7c0`**, found thirteen points, all fixed.

| Point | What changed |
|---|---|
| An approval before a gate return skipped the fix and exited the loop | `last_verdict` and `exit_when` read only the current loop entry; a fourth trace, "approved, then CI red" (section 4.2) |
| Section 6.3 keyed hand-overs by run, step and round | It uses the execution ID (section 6.3) |
| The runner was said to repeat owner-only opens and grants, and the gateway to write the ledger | The runner is the only ledger writer; the gateway sends every open and grant as the owner's command; an unconfirmed start waits for the owner's "finish starting" (sections 6.2 and 6.4) |
| Version 1's implementer had no grant | Added, and every opened role must have a grant with `flow_report` (sections 4.1 and 8; slice 1a) |
| The external lander had no delivery path | `land` is a recorded hand-off with no delivery; the merge queue view shows it (section 4.2) |
| A definition cannot know another repository's gates | One gate, `repository_gate`, stands for the chosen repository's gate (sections 4.2 and 4.4) |
| `fresh_base` had no event and spent gate returns | Removed; base freshness is the landing's (section 4.4) |
| Late fields and the deadline had no source | The deadline is the runner's own one-shot due time; late fields come from the weekly review's code stage (section 4.5; slice 10; section 13) |
| `flow_report` needs a manifest change | Named in section 10, slice 7 and section 13 |
| Whether recipe sources were required by default | Optional unless marked; empty is not unavailable (section 4.3) |
| The review bound was overstated, and `gate_returns` miscounted | `max_rounds + max_returns × (max_rounds − 1)`; the stop is on failure `max_returns + 1` (sections 4.2 and 4.6) |
| Small contradictions | `landed` is not a run state; `external` in the kind comment; a step ends at its turn's end; the start's owner commands; section 2 no longer cites F5 for a pipeline starting flows |
| Revision 21 was cited without its commit | Section 1 named the commit, as `docs/app.md` does, and that the note governs. Since `docs/kernel.md` took revision 21, section 1 cites that public copy instead, and the copy governs |

**Centaur, at `40592cd`**, verified all thirteen fixed and raised one follow-up: an address turn that pushes nothing left the next review waiting for a push. Such a turn now passes as `no_change` and the run goes to the gate, which decides on the same head; a fifth trace covers it (section 4.2; slice 4a).

**Centaur, at `45ebe3d`**, found two problems in that rule, both fixed. Whether an address turn pushed is now decided from the head its `done` report names, and a push the watch has not yet seen is waited for. A declined `changes` verdict follows `on_exhausted` (a `stop` flow ends `stopped {review_declined}`). The validator requires an independent reviewer gate after any loop that uses `continue_to_gate`. A sixth trace covers the race (sections 4.2 and 4.6; slices 1a and 4a).

**Centaur, at `7e5ff83`**, found two more points, both fixed. `no_change` now needs both the `done` report and pull-request watch to show the delivered head at the turn's end, because a turn may push after it reports. Any other head is waited for, the wait is bounded by `max_wall_time`, and a seventh trace covers a push after the report. Only `centaur_clean` satisfies the validator's reviewer-gate rule, and a `changes` verdict for the current head fails `review_approved` (sections 4.2 and 4.4; slices 1a and 4a).
