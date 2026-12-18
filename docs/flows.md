# Flows: versioned definitions for agent work

**Status: proposal. Nothing here is built.** This is a design. It contains
no implementation. Section 12 lists the decisions that are the owner's.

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
| Waits for agents | No | No: an agent stage ends when the inbox accepts its message (`docs/app.md`, decision A) | **Yes**: a step ends when its role reports, or a gate passes | Not a sequence |
| Recurs | Never | Yes | Never: one run per piece of work | — |
| Runs programs or brokered model calls | No | Yes | No | No |
| Owner of its state | The application's inbox | The orchestrator's run ledger | The flow runner's run ledger (section 6) | The application |

**The proposed line**, for both documents: a wake is one turn for one
session; a **flow** is a sequence of agent turns, by named roles in
sessions the owner opened, for one work item, that never recurs and runs
no programs; anything else is a pipeline. A flow never gains a schedule. A
recurring piece of work that starts flows (for example, "every Monday,
start the dependency-update flow on each repository") is a pipeline whose
last stage is the owner's start command, which the orchestration
specification does not allow today (decision F5).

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
| Run | `starting`; `running {step}`; `waiting {reason}`; then one of `ready_to_land`, `landed`, `stopped {rule}`, `cancelled {by}`, `failed {step, code}` |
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
kind = "consultant"            # "session" or "consultant"
route = { harness = "claude-code", account = "personal-claude",
          model = "claude-opus-5-5", effort = "medium" }
mode = "ask"
profile = { id = "reviewer", revision = 2 }
images = false                 # from the route's admitted capabilities
budget = { requests = 60, turns = 3 }
recipe = "review"              # section 4.3
retire_at_context = 0.6        # section 4.6
```

| Field | Meaning | Enforced by |
|---|---|---|
| `kind` | `session`: the role has its own kernel session for the run (an implementer always does). `consultant`: the role is asked for one bounded contribution per step, with read access only, and keeps no conversation between steps unless its recipe passes one in. `external`: the role is an existing session outside the run, named by `filled_by` (for example the seat that owns the merge queue); the runner opens nothing for it and only hands work to it | Runner |
| `route` | Harness, model account, model and reasoning effort. The account is named, never a credential | Kernel, at open: the admitted manifest decides which combinations exist (`docs/app.md`, section 4.9) |
| `mode` | Ask, Agent or Auto, as the kernel defines them | Kernel |
| `profile` | A saved agent profile, pinned by revision. The profile is the role's standing instructions | Runner, at open; the pin is part of the digest |
| `images` | Whether the role may be sent images. It is **derived** from the route's admitted capabilities and cannot be set to `true` for a text-only model. A step whose recipe would carry an image to a role with `images = false` strips it and says so in the delivered context | Runner, when it assembles context |
| `budget` | `requests`: the role's session request budget, set at open. `turns`: the most turns the role may be given in one run. `consultations` for a role that consults (today's form, section 8) | `requests` by the kernel; `turns` and `consultations` by the runner at each step |
| `recipe` | The context recipe used for this role's steps | Runner |
| `retire_at_context` | The fraction of the context window at which the role's session gets a handover and a fresh start | Runner asks; kernel restarts (section 4.6) |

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
after = "pull_request_head_changed"

[[steps]]
id = "address"
role = "implementer"
skip_if = { last_verdict = "approve" }

[[steps]]
id = "merge_gate"
gate = ["ci_green", "centaur_clean"]
on_fail = "address"            # a red gate returns to the implementer
max_returns = 3

[[steps]]
id = "land"
role = "lander"
```

**Step kinds.** A step is exactly one of:

| Kind | What happens | It ends when |
|---|---|---|
| Role turn | The runner delivers one message to the role, built from its recipe | The role reports through `flow_report` (section 6.3), or its turn ends without a report, which fails the step with `no_report` |
| Gate | The runner reads recorded facts | The gate's condition holds, or a fact shows it cannot (section 4.4) |
| Owner's choice | A question to the owner, with the options a role reported (`docs/app.md`, section 4.3) | The owner answers |
| Land | The run hands the pull request to the merge queue | At once: the run is `ready_to_land` |

**Order.** Steps run in the order written. `until` and `after` name the
event a step waits for (section 4.5). A loop repeats its steps in order
until `exit_when` holds or `max_rounds` is reached. `on_exhausted` says
what then happens: `stop` ends the run with `stopped {review_rounds}`;
`continue_to_gate` goes on to the next step and lets the merge gate
decide.

**Skip rules are a closed list of predicates** over facts the run already
has. A model's opinion is not one of them.

| Predicate | True when |
|---|---|
| `task_class = [...]` | The work item's declared class (section 4.7) is in the list. The class is set by whoever starts the run |
| `diff_lines_at_most = N` | The pull request's diff at its current head is at most N lines |
| `paths_only = [...]` | Every changed path matches one of the globs |
| `last_verdict = "..."` | The last recorded verdict of the loop's review step was this value |

A skipped step is recorded as `skipped {rule}` with the facts the rule
read. Predicates combine with `all = [...]` and `any = [...]`; there is no
other expression language. `exit_when` takes the same comparisons over a
step's reported fields.

**What a definition cannot change.** The repository's own merge gate (for
this repository, `docs/merge-gate.md`) is not a flow setting. A flow can
add gates and can stop before the merge gate; it cannot remove, weaken or
reorder the repository's gate, and `land` is valid only after a step whose
gate includes every gate the repository requires. The validator refuses a
definition that lands without them.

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
| `fresh_base` | The head contains its base branch's current tip |
| `owner_pick` | The owner answered the step's question |
| `review_approved` | The flow's own reviewer reported `approve` for the current head |

A gate that cannot hold yet keeps the step `running`. A fact that shows it
failed (a red check, a Centaur `fix`) fails the step with the gate's code,
and the step's `on_fail` decides what follows. A head that moves while a
gate is being read restarts the gate for the new head. These gates are
evidence for the merge queue; the merge itself still needs the
repository's gate on the exact head at the time of merge.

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
| `ci_result`, `centaur_report`, `threads_changed` | Pull-request watch, for the current head |
| `owner_answered`, `owner_stopped` | The owner's commands |
| `deadline` | A one-shot wake the run set for itself (section 4.6) |

A `deadline` is a wake with a due time, which the application already has;
it is not a timer service and never repeats.

### 4.6 Budgets and stop rules

**What bounds a run, and who enforces it.**

| Bound | Enforced by | Hard? |
|---|---|---|
| Each role's session request budget | The kernel, which refuses requests past it | Yes |
| The installation's daily request cap | The kernel | Yes |
| Turns per role, consultations per role | The runner, before it delivers a turn | Yes, at step boundaries; a turn in progress is not cut |
| Rounds of a loop; returns from a failed gate | The runner | Yes, at step boundaries |
| Tokens | Not a limit. Reported per turn and recorded, labelled as the provider reported them | No |

**The run's total is bounded by construction.** The runner opens no
session of its own (section 6.3), so a run's requests are at most the sum
of its roles' session budgets. The kernel has no budget for a run (kernel
design note, revision 21, its answer to the orchestration specification's
fourth question), and this design needs none.

**Stop rules**, a closed list:

| Rule | Effect |
|---|---|
| `review_rounds` | A loop reached `max_rounds` with `on_exhausted = "stop"` |
| `gate_returns` | A gate failed `max_returns` times |
| `role_budget` | A role's turns or consultations are spent, or its session refused a request for its budget |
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
| Identity | Run, flow, version, definition digest, scorecard schema version, work item, task class, repository, pull request, start and end |
| Outcome | Terminal state and reason; whether it was `ready_to_land`; late field: `landed` and when |
| Per role | Account, model and effort as run; turns; requests; input, output and cache tokens as reported; consultations; fresh starts; tool errors; context bytes delivered |
| Review | Rounds used; the flow reviewer's findings per round, blocking and other; whether the last verdict named the head |
| Gate | Centaur cycles to a clean report; Centaur findings in total; CI runs that were red on a run's head |
| Owner | Owner messages into the run's sessions; approvals asked and answered; stops; owner's choices; overrides |
| Time | Wall time to `ready_to_land`; late field: to `landed` |
| Late quality | Late field, filled 14 days after landing: whether the change was reverted, or a fix referenced it |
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

**Where versions are kept** is decision F2. The recommendation is the
application's store, as owner commands with recorded revisions, readable
and editable from the phone, with each version exportable as its TOML file.
A flow is the owner's configuration, like a pipeline's binding, not code
paired with a commit like a pipeline's definition; and the owner asked to
edit it in settings.

| Option | For | Against |
|---|---|---|
| **The application's store; owner publishes from settings; export as a file (recommended)** | Edited from the phone; publishing is one command; immutable versions and diffs give the review trail | Not reviewed by pull request |
| Files in a repository, published by merging a pull request | "Process is code" in its strongest form: every change reviewed and gated | Every tweak of a byte cap waits for CI and Centaur; editing from the phone means an agent writes the pull request |
| A repository is the record, and the settings editor opens the pull request | Both | Two places to look, and the gate's latency on every edit |

## 6. Runtime: who runs a flow

### 6.1 Placement

The 2026-12-10 decision puts orchestration in this repository. Inside it
there are three places a flow runner could live, and only one fits the
kernel as accepted.

| Option | For | Against |
|---|---|---|
| **A named service in the application's services process, under `apps/` (recommended)** | Fits the kernel as accepted: it delivers through the inbox to sessions the owner opened, under grants he gave (kernel design note, revision 21, decision E1); it reads pull-request facts the application already has | It is application code, not kernel code; its guarantees are its own (section 6.4) |
| In the orchestrator, as a pipeline whose agent stages wait | One run ledger for everything | An agent stage ends when the inbox accepts its message (`docs/app.md`, decision A); waiting would make the orchestrator a second owner of turns, which that decision refused |
| In the kernel | The kernel's guarantees for runs | Needs a standing open and a run budget, which the kernel puts in version 2 (revision 20, decision D4; revision 21, section 14.5). Not available |
| In the existing application's server | Fastest | Refused by the 2026-12-10 decision; ends with every deploy |

So "runtime ownership in the kernel" means this: **the kernel owns every
session, turn, mode, approval, grant and budget a flow uses, and enforces
them; the flow runner owns only the order.** The runner decides which role
acts next and what it is given. It cannot widen anything the kernel
enforces.

### 6.2 Starting a run

The owner starts a run from a work item (`docs/app.md`, section 4.7) with
one command. Opening a session from a work item is the owner's own command
and asks no approval there. The start command does three things, all as
the owner's:

1. It opens one kernel session for each role of kind `session` and for
   each consultant role (below), and none for an `external` role, with that role's route, mode, profile,
   request budget and working copy.
2. On each, it grants the flow runner `deliver` and `restart` (kernel
   design note, revision 21, decision E1: grants per service and per
   session, given by the owner, revocable with `session.serve`).
3. It records the run, pinned to its version and digest.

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
  inbox, keyed by run, step and round, so a repeat gives the same entry.
- **Roles report through one Mitzo tool, `flow_report`**, allowed in every
  mode on the run's sessions (a named-tool allowance, kernel design note,
  decision V10). Its argument is validated against the step's report
  schema: a plan, a verdict with findings and the head it read, or "done"
  with a pull request. Free text is never parsed for a decision.
- **It reads turn state** for its sessions as the gateway forwards it to
  its services (revision 20, decision D1).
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

**Recovery.** A step with an intent and no ending is settled from the
inbox by its key: not handed over (deliver it), accepted (wait for its
report or the turn's end) or unknown (ask the inbox; it stays `waiting`
until settled). Gates are read again from pull-request watch. A restart of
the application's services or the gateway does not end a run, because its
state is in the ledger and its sessions are the kernel's.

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
values marked *proposed* are not settled today and are for the owner.

```toml
flow_id = "implement-review"
version = 1
scorecard_schema = 1
max_wall_time = "24h"                     # proposed

[roles.planner]
kind = "consultant"
route = { harness = "claude-code", account = "personal-claude",
          model = "claude-opus-5-5", effort = "medium" }
mode = "ask"
profile = { id = "planner", revision = 2 }
budget = { consultations = 2 }
recipe = "plan"

[roles.implementer]
kind = "session"
route = { harness = "claude-code", account = "open-models",
          model = "glm-5.3", effort = "default" }   # or DeepSeek V4.1 Flash, Muse Spark
mode = "auto"
profile = { id = "implementer", revision = 1 }
images = false
budget = { requests = 400 }                          # proposed
recipe = "implement"
retire_at_context = 0.6

[roles.reviewer]
kind = "consultant"
route = { harness = "claude-code", account = "personal-claude",
          model = "claude-opus-5-5", effort = "medium" }
mode = "ask"
profile = { id = "reviewer", revision = 2 }
budget = { consultations = 3 }                       # proposed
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
max_rounds = 3                                       # proposed
exit_when = "review.verdict == 'approve'"
on_exhausted = "continue_to_gate"

[[steps]]
id = "review"
role = "reviewer"
after = "pull_request_head_changed"

[[steps]]
id = "address"
role = "implementer"
skip_if = { last_verdict = "approve" }

[[steps]]
id = "merge_gate"
gate = ["ci_green", "centaur_clean", "fresh_base"]
on_fail = "address"
max_returns = 3                                      # proposed

[[steps]]
id = "land"
role = "lander"
```

**How today's pieces map.**

| Today | In the model | Enforced today? |
|---|---|---|
| A saved worker template on a free open-model account (S3) | `roles.implementer.route`, `mode`, `profile` | Yes, by the existing application at open |
| A standing planner and reviewer route policy (S3) | `roles.planner` and `roles.reviewer`: routes, effort, `consultations`, `max_bytes` | Yes: the policy's consultation count and context bytes are hard |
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
stops it doing otherwise. That is accepted for version 1 on one condition:
the scorecard records what actually happened (rounds, consultations,
skips), so the gap between the flow and what ran is visible. The
existing application does not load definitions or run steps; the first
runner that enforces order is section 6's.

**What the consultant kinds mean there.** In the existing application a
consultant is a consultation through the policy, made by the implementer
during its own turn. In the new application it is a session the runner
delivers to (section 6.2). The definition is the same; the runner differs.

## 9. The weekly review

The owner asked for versions to be compared each week on real results.

**What is compared.** Runs grouped by flow, version and task class. Never
across task classes: a docs run and a server run say nothing about each
other. Every run counts, including stopped, cancelled and failed ones;
dropping them would make a version look better by failing more.

**What is reported**, per group: n; outcome shares; median and range of
wall time, review rounds, Centaur cycles, red CI runs, owner messages,
and requests and reported tokens per role and per account; late-quality
results where they exist. Medians, because a handful of runs has
outliers.

**The evidence floor.** A group with fewer than five runs is "not enough
runs". The review says so and draws no conclusion from it. Five is a
floor, not a significance test: with a few runs a week, a real difference
will often not show, and the review should say "no evidence either way"
rather than call it.

**Trial versions** (decision F4). To compare two versions on the same
weeks rather than week on week, a flow may have one trial version with a
share the owner sets. The runner assigns each new run the trial or the
default **by run sequence**, not by chance and not by the task, and
records which. The owner can always pick a version by hand, and that run
is marked as picked, and reported separately.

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
| Orchestration (`docs/orchestration.md`) | Both sequence work with a durable ledger and closed reason lists | A flow is not a pipeline (section 2). The runner reuses the ledger's storage rules (section 6.4). Its weekly review is a pipeline. No program or model stage is used: the kernel has no program contract in version 1 |
| The application (`docs/app.md`) | Inbox delivery; pull-request watch; Needs you; the picker; seats and workers | The runner delivers only through the inbox and reads pull-request facts from the watch; stops are Needs you items; the same picker. Section 5.2's line gains a clause for flows (decision F5) |
| The kernel design note, revision 21 | Sessions, grants, budgets, the service's restart | Nothing here changes the kernel. A run's sessions are opened by the owner; the runner holds `deliver` and `restart` grants (E1, D2); budgets are sessions' (no run budget); no standing open (D4). The open points are section 13's |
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
against stubs. No slice makes a live model call in CI. Slice 3 is in the
existing application's repository and its seat sequences it; all others are
this repository's, sequenced by the Mitzo Core seat.

| # | Slice | Acceptance tests | Depends on |
|---|---|---|---|
| 1 | **Schemas**: the definition, the report schemas (`plan`, `review_verdict`, `done`), the run ledger's records, the scorecard (schema version 1), and the closed lists (step kinds, events, skip predicates, gates, stop rules, failure codes, task classes, null reasons). A protected path, so its own pull request with the owner's approval | Valid and invalid fixtures for each; version 1 of section 8 validates; a definition that lands without the repository's gates, sets `images = true` on a text-only route, or uses an unknown predicate is refused | — |
| 2 | **Definition library** in `apps/`: parse, validate, canonical form, digest, the diff between two versions with widening changes marked | The same definition in two key orders has one digest; a profile revision change changes the digest; every widening change in section 5 is marked; a validation error names its field | 1 |
| 3 | **Existing application: tag and record** (S3 and S5 there): the worker opened from the template records `flow_id`, version and digest; the scorecard roll-up emits section 4.7's fields with null reasons | A worker opened from the template carries the tag; a roll-up over stub runs gives schema-valid scorecards; an unmeasured field is null with its reason, never zero | 1 |
| 4 | **Runner core**: the run ledger on `journal`, the step machine, loops, skip rules, gates and stop rules, against a fake inbox, fake sessions and a fake pull-request watch | Version 1 runs to `ready_to_land` on scripted events; three red reviews stop or continue by `on_exhausted`; a skipped step records its rule and facts; a gate re-reads after a head change; a crash between intent and hand-over delivers once after recovery; a failed write stops the runner | 1, 2 |
| 5 | **Recipe assembly**: sources, exact head, byte cap, digest, image stripping | A missing required diff fails the step with `context_unavailable` before any delivery; a report naming another head fails with `head_mismatch`; the cap is never exceeded; an optional source is cut and the cut stated; an image never reaches a text-only role | 4 |
| 6 | **Starting a run** in the gateway: one owner action opens the run's sessions with their routes, budgets and grants, and records the run | Each session has its role's route and budget; the runner holds `deliver` and `restart` on exactly those sessions; a route the manifest does not admit fails the start with `route_unavailable` and opens nothing | 4; the kernel's grant commands |
| 7 | **Delivery and reports**: inbox hand-over by key, `flow_report` validation, turn-state events, consultant fresh starts per step | A repeated hand-over gives one inbox entry; an invalid report fails the step with its code; a turn that ends without a report fails with `no_report`; a consultant's step starts from a fresh context with exactly its recipe | 5, 6 |
| 8 | **Scorecard emission** in the runner, and late fields | A run in each terminal state emits one scorecard; `landed` and late quality are added later as records, never by rewriting; a run resumed after a crash emits once | 7 |
| 9 | **Client**: the flow picker at start, the Flows settings section (draft, validate, diff, publish), the run page, and the comparison view | Rendered from recorded events and versions alone; a group under the evidence floor shows "not enough runs"; an unusable route is disabled with its reason | 2, 8 |
| 10 | **Trial versions and the weekly review pipeline** | Runs alternate by sequence at the owner's share; a picked run is marked; the review's report matches a hand computation over fixtures and never compares across task classes | 8, 9; the orchestrator's agent stage |

**Order.** 1, then 2 and 3 in parallel; then 4, 5, 6, 7, 8 in order; then
9 and 10. Slice 3 gives scorecards tagged by version from the existing
application while the rest is built, so the weekly review has data before
the new runner exists.

## 12. Decisions for the owner

| # | Question | Options | Recommendation |
|---|---|---|---|
| F1 | Where does the flow runner live? | (a) A named service in the new application's services process, in this repository; (b) in the orchestrator, as pipelines whose agent stages wait; (c) in the kernel, once it has a standing open and a run budget; (d) in the existing application's server | **(a)**. It fits the kernel as accepted, and the kernel still enforces every session, budget and grant. (b) contradicts decision A of the application spec; (c) is version 2; (d) contradicts the 2026-12-10 decision. Section 6.1 |
| F2 | Where are versions kept? | (a) The application's store, published from settings, exportable as a file; (b) files in a repository, published by merging; (c) a repository as the record, edited through settings | **(a)**. Section 5 |
| F3 | Who sequences the steps in the new application? | (a) The runner: roles are sessions it delivers to, consultants included; (b) the implementer, as today, with the flow setting only routes, limits and gates | **(a)**. Determinism over trust: order, loops and skips are then enforced, not asked for. (b) is version 1 in the existing application, accepted there because it is measured |
| F4 | How are versions compared? | (a) Week on week, plus an optional trial version assigned by run sequence; (b) week on week only | **(a)**. Same weeks, same mix of work. Section 9 |
| F5 | The shared line between wakes and pipelines | (a) Add flows as a third thing, with section 2's clause, in both documents; (b) make flows a kind of pipeline | **(a)**. Section 2 |
| F6 | May the weekly review publish a version? | (a) It writes drafts; only the owner publishes; (b) it may publish changes that widen nothing | **(a)**. Section 9 |
| F7 | Version 1's open values | Review rounds, gate returns, the implementer's request budget, the reviewer's consultations, the run's wall time | Section 8's proposed values: 3, 3, 400, 3, 24 hours |

## 13. Not decided here, and not verified

- **Nothing in this document has been run.** It was written from this
  repository's design documents, the kernel design note's revision 21
  decisions as the application spec and orchestration specification
  report them, the open-model-implementer feature's slices, and an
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
- **A session's budget across a fresh start.** Section 4.6 assumes a
  restart keeps the session's budget and its count. Not verified against
  the kernel's text.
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
