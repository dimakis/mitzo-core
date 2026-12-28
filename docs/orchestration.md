# Orchestration: pipelines and background runs

**Status: proposal, with the owner's decisions recorded. Nothing here is
built.** This is a design. It contains no implementation. The owner decided
section 11 on 2026-12-11. Nine decisions follow this document's
recommendation. One does not: **there is to be no first host.** Code and
model stages wait for the kernel's hosting contract (decision 1), and the
first-host material below is kept, marked as not chosen. An independent
cross-family review found an earlier revision not ready; section 13 answers
each of its findings.

## 1. What this is

Today, scheduled work on the owner's machine runs as separate launchd jobs.
Each one finds its own credentials, writes its own log, and fails where
nobody looks. A job that needs a model needs a copy of an API key, and the
owner has refused to copy keys out of Mitzo's custody. So the first job this
design serves, a memory-maintenance pipeline, has had its model step switched
off for weeks.

This document specifies one generic mechanism for that kind of work:

- work that starts **without a person** (a schedule, an event, or a tap on
  "run now");
- runs as **a fixed sequence of stages**, most of them ordinary programs;
- uses a model **only through Mitzo**, with the key never leaving custody;
- and is **visible**: every run, stage, failure and unit of model use is
  recorded, and a failure reaches the owner.

One principle shapes all of it, in the owner's words: **determinism over
trust.** A pipeline is sequenced by code. A model is never given a shell and
asked to carry out a fixed procedure.

**How it stands against the kernel.** The kernel design note, at revision
19, has no way to run a program that is not an agent, and no way to open a
session without the owner. So this document does three separate things, and
keeps them separate:

1. It specifies a **first host**: a small, bounded product, built from this
   repository's crates, that runs program and model stages under its own
   contract (section 6.1). It is outside the kernel, and it was meant to
   be retired when the kernel can host such runs. **The owner decided not
   to build it** (section 11, decision 1). It stays in this document as
   the record of what was considered, and as a statement of what a host
   must do.
2. It specifies the one thing that already fits the kernel as written: a
   pipeline may **wake a session the owner opened** (section 3).
3. It lists, and does not design, **what the kernel would have to add** to
   host runs itself (section 6.2). Those are questions for the kernel
   note's next revision.

## 2. Terms and states

### 2.1 Terms

- **Pipeline.** A named, fixed sequence of stages with a trigger. It has two
  parts with two owners.
  - The **definition** is a file in the *domain repository* that owns the
    work (for example `pipelines/<name>.toml`). It lists the stages, the
    authority the pipeline asks for (named folders and how each is used,
    and a name for any session it wakes), its limits, and a suggested
    trigger. It is read at one pinned commit of
    that repository, the same commit the stage programs are run from.
  - The **binding** is the owner's part, kept by the orchestrator. It holds
    the pinned commit, enabled or paused, the trigger, the model account
    and model, the real path of each named folder, the session each
    session name stands for, and the budget for one run.

  The domain repository says what the pipeline is. The owner says what it
  may do, when it runs and which account pays.
- **Authority digest.** One digest of everything the owner approves: the
  pipeline's name and repository, the kinds of stage it has, the folders
  with their real paths and modes, the network it asks for, the account,
  the model, the budget for one run, the trigger, the session an agent
  stage may wake, and whether the definition says its inputs include
  personal data. It does **not** cover the pinned commit. So new code that
  asks for nothing new has the same digest, and anything that asks for
  more, runs more often, wakes a different session or starts to send
  personal data has a different one. This is the only digest of a binding.
- **Revision.** Every change to a binding, including a new pinned commit,
  makes a new numbered revision. A run records the revision and the
  authority digest it ran under.
- **Trigger.** What starts a run: a **schedule**, an **event** from a named
  source, or **manual** (run now). Section 2.5.
- **Occurrence.** One firing of a schedule or an event, or one admitted
  "run now", with a key that makes the same firing act once. Every
  occurrence gets exactly one recorded outcome: `started` or `skipped`
  with a reason. A "run now" that cannot start a run is a refused command,
  not an occurrence (section 2.5).
- **Run.** One execution of one pipeline revision.
- **Stage.** One step of a run. Section 3 gives the three kinds.
- **Receipt.** The small typed result a stage leaves: a status, a reason
  code, and counts. Never free text from a model, never raw output.
- **Run ledger.** The orchestrator's durable, append-only record. It is
  stored with the `journal` crate. That gives it the crate's storage
  format and nothing more: the rules for using it are this document's own
  (section 2.3). It is the only source for the owner's view (section 7).
- **Orchestrator.** One long-lived process that owns the triggers and the
  run ledger and runs stages through a host (section 6). It is separate
  from the application's server.

### 2.2 States

| Thing | States |
|---|---|
| Pipeline | `enabled`; `paused` (by the owner, or after repeated failure); `blocked` (after an abandoned run); `removing`; `removed` |
| Occurrence | `started {run, missed}` or `skipped {reason}` |
| Run | `running`; `waiting {reason}`; then one of `succeeded {done}`, `succeeded {nothing_to_do}`, `failed {stage, code}`, `cancelled {by}`, `abandoned` |
| Stage | `pending`, `running`, then `succeeded`, `failed {code}` or `skipped`; each start is a numbered attempt |

Rules, kept few on purpose:

- **One run of a pipeline at a time.** A schedule or event occurrence that
  fires while a run of the same pipeline is `running` or `waiting` is
  `skipped {overlap}`. Nothing queues.
- **Missed time is caught up once.** If one or more scheduled times passed,
  or events arrived, while the orchestrator was not running, while the
  pipeline was paused, blocked or held, or while the ledger was full, a single
  catch-up run starts when that ends, and its occurrence records how many
  it stands for. A backlog is never replayed.
- **A stage may end the run early.** A receipt with status `nothing_to_do`
  ends the run as `succeeded {nothing_to_do}` and marks later stages
  `skipped`. This is how a cheap check ("has anything changed?") stops a
  run before any model is called.
- **`waiting` means the run cannot be ended yet.** Nothing more of that
  run starts, the run's end (step L5) is not written, and the overlap rule
  keeps any new run of that pipeline from starting. It has two reasons.
  `delivery_unknown` needs nobody: it ends when the application's inbox
  settles a message (section 5.4). `host_unavailable` needs the owner: the
  host could not show that a stage's processes had ended. The owner has
  two commands for it.
  - *Retry the check.* The host tries again to end the stage and show it
    ended. If it can, the run goes on as recovery would have taken it
    (section 2.4). If it cannot, the run stays `waiting`.
  - *Abandon.* The owner gives up on the run. It becomes `abandoned`, which
    is final and is never reported as ended: its processes may still be
    running, and the record names where the host last saw them. **The
    pipeline is `blocked` by the same record.** Blocked is stronger than
    paused: nothing starts, and "run now" is refused with `blocked`. It
    ends only when the owner resumes the pipeline. That resume is the
    owner's word that those processes are gone. It is an exception the
    first host needs, not proof: the first host cannot show it (section
    6.1). A pipeline that is being removed stays `removing`: abandoning
    its run confirms a step of the removal and changes no state. An
    abandoned run does not count towards the failure rule.
- **No retries inside a run.** A failed stage fails the run. The next
  occurrence is the retry, and the owner has "run now".
- **Repeated failure pauses the pipeline.** After three consecutive failed
  runs the pipeline is paused and the owner gets one item to act on. Any
  successful run resets the count; a cancelled run does not change it. A
  job that fires every fifteen minutes must not fail ninety-six times a
  day.
- **Pause and hold stop new runs. Cancel and remove stop current work.**
  - *Pause* stops new **automatic** runs of one pipeline: its schedule and
    events start nothing. A run in progress finishes. **"Run now" still
    works**, so the owner can try a fix.
  - *Hold* stops **all** new runs of every pipeline, for maintenance,
    **"run now" included.** Runs in progress finish.
  - *Cancel* stops one run now, and *remove* stops a pipeline's run and
    takes its authority away (section 5.4).

### 2.3 The ledger's durable steps

Using the `journal` crate does not give the ledger the kernel's storage
rules, so they are stated here. A step is written **and flushed** before
the action beside it is taken.

| # | When | Written and flushed first | Then |
|---|---|---|---|
| L1 | A trigger fires | The occurrence and its outcome. If it starts a run, the same record creates the run, reserves the run's whole request budget against the day (section 4.2), and carries the event cursor if an event caused it. | Nothing outside the ledger |
| L2 | A stage is to start | The **intent**: run, stage, attempt, and the name the host will launch it under | Ask the host to launch under that name |
| L3 | The host has launched it | **Accepted**, with what the host returned | Wait |
| L3a | A stop is asked for: a cancel or a removal, or a stage's time limit | The **stop intent**: the run, the cause, and the command's ID if a command caused it | Ask the host to stop the stage; then L4 and L5 |
| L4 | The stage ended, or was stopped and shown ended | **Ended**: state, reason, the digest of its receipt, and for a model stage that attempt's charge, all in one record | Only now go on: the next stage's intent, or the run's end |
| L5 | The run ends | The run's final state, with its reservation settled | Count it for the failure rule |
| L6 | The owner removes a pipeline | The **removal intent**, with the command's ID. From this record on the pipeline is `removing` and admits nothing. | The removal's outside steps, one at a time, each confirmed outcome written before the next (section 5.4) |

Intent, accepted and ended are three different facts and are never
inferred from one another. An agent stage has no launch: after its
intent it hands a message over (section 3). A stage that cannot be
started still ends by step L4: `failed {checkout_failed}` if the clean
checkout of the pinned commit cannot be made, and
`failed {launch_failed}` if the host refuses or fails to launch it.

- **A stop intent is final.** It is written before anything is stopped.
  Once a run has one, nothing of that run is launched or started again, by
  recovery or by anything else.

- **One writer.** The orchestrator takes an exclusive lock on the ledger
  when it starts. If the lock is held, it exits.
- **A failed write or flush stops everything.** The record may or may not
  be on disk. The orchestrator starts nothing further and exits; what
  happened is settled by recovery at the next start (section 2.4).
- **Recovery finishes before anything starts.** It first settles every
  stage left without an ending, and records what it found (section 2.4).
  Only when all of them are settled does anything start, repeats
  included, and each start goes through step L2.
- **Space for endings is kept back.** Creating a run reserves room for
  every record needed to stop, abandon and end it and each of its stages,
  and approving a binding reserves room for the records of its removal. So
  a stop, a cancel, an ending and a removal can always be recorded. At the
  storage bound no run is created: triggers are not evaluated, "run now" is
  refused, and the owner is told. Nothing is deleted. When there is room
  again, the missed-time rule applies.
- **Damage is not skipped.** An incomplete final record is discarded and
  counted. Any other unreadable record means the ledger cannot be
  trusted: the orchestrator starts nothing and says why.

### 2.4 Surviving restarts, and recovery

On one day in December 2026, a deploy restart and an expired login each
ended every live agent runtime in the existing application. A run must not
end that way.

| What happens | Effect on a run |
|---|---|
| The application's server restarts or is redeployed | None. The orchestrator is a separate process. |
| The owner's login expires or the owner signs out | None. A run's authority is its binding, not a login (section 5.1). |
| The orchestrator stops, crashes or the machine restarts | Recovery, below. A crash does not mean a stage's processes are gone. |

At start, before anything is launched, each code or model stage that has an
intent and no ending is settled from two things: the ledger, and what the
host finds under that stage's launch name.

| The ledger has | The host finds | Then |
|---|---|---|
| Intent only, or an intent the journal cannot confirm | No launch under that name | Nothing ran. Mark it to start once recovery is complete. It is the same attempt. |
| Intent or accepted | A launch whose processes are shown ended, and a complete receipt | Record the ending from the receipt. Nothing is run again. |
| Intent or accepted | A launch with no complete receipt | End whatever survives and show it ended. Only then record the attempt as `interrupted`. A new attempt starts once recovery is complete. |
| Intent or accepted | A launch that cannot be shown ended | The run is `waiting {host_unavailable}`, with the host's reason. Nothing is started again. |

**A run with a stop intent is only stopped.** Whatever the host finds for
it, recovery ends what survives, shows it ended and records the ending
by the stop's cause (section 5.4). The first and third rows' "start" never
applies to such a run. This is what stops a crash between a stop and its
record from bringing cancelled work back.

An agent stage left with an intent and no outcome has an `unknown`
hand-over; section 3 says how it is settled.

A stage is started at most three times; after that it fails with
`interrupted`.

Starting a stage again is safe only because of a contract: **a code stage
and a model stage must be safe to run again after being stopped at any
point, including after their effect happened and before their receipt was
written.** Each stage is given a stable key for this: the run, the stage,
and the stage's own name for the item it is working on. The attempt number
is information only and must not be part of that key, or a repeat would
look like new work. The domain code already has to behave this way to
survive a crash (the first adopter does, with leases and content hashes).

| Option | For | Against |
|---|---|---|
| **Repeat after the old attempt is shown ended (recommended)** | No new recovery mechanism; matches how domain code already survives crashes | Puts a duty on stage authors, checked by a test (section 10, slice 5) |
| Never repeat; mark the run unknown and ask the owner | Honest about every effect | An unattended job would stop for a person after every restart |

### 2.5 Triggers

- **The trigger is the owner's, and it is approved.** The definition only
  suggests one. The trigger that runs is in the binding and in the
  authority digest, so making a pipeline run more often needs the owner's
  approval like any other increase.
- **Schedule.** Cron fields in a named time zone. A local time that does
  not exist on a day is skipped; one that happens twice fires once. The
  last time fired only moves forward, so a clock set back fires nothing
  again.
- **Manual.** "Run now" is a command. If it is admitted, its ID is the
  occurrence key: a repeat of that ID starts nothing more and returns the
  same run. If it cannot start a run it is refused with a reason, and no
  occurrence is recorded. The reasons are `held`, `blocked`, `removing`,
  `removed`, `overlap`, `day_cap` and `storage_full`. A
  refused ID is not remembered, so the same command can be sent again
  later and is considered afresh.
- **Event.** An event comes from a source the binding names. Three rules:
  the orchestrator must be able to authenticate the source; the source's
  cursor is recorded in the same step as the occurrence (L1), so an event
  is neither lost nor acted on twice across a crash; and **an event only
  fires the trigger**. It cannot choose a commit, an account, a folder or
  anything else. Event triggers are not built until a source's
  authentication is specified (section 10, slice 16).
- **Events while nothing may start.** While a pipeline is paused, blocked
  or held,
  or the ledger is full, its source is not read and its cursor does not
  move. When that ends, the events waiting are read together, up to the
  source's position at that moment and no further: one catch-up run
  starts, its occurrence records how many events it stands for, and the
  cursor moves to that position in the same step. An event that arrives
  while a run of the pipeline is in progress, or when the day cap has no
  room, is recorded as `skipped` and the cursor moves past it.
- **A catch-up run is an ordinary occurrence.** The overlap rule and the
  day cap apply to it as to any other.
- **A lost cursor stops the trigger.** If a source cannot honour the
  recorded cursor, the trigger fires nothing and the owner is told. It
  never starts again from the beginning or from the end by itself.
- **Keys do not collide.** An occurrence key is the trigger kind, the
  source's name and the firing's own ID.
- **Spending.** Schedules are bounded by their own timing. Manual and event
  runs are not, so the owner can set a cap for a day (section 4.2).

## 3. Stage kinds

| | Code stage | Model stage | Agent stage |
|---|---|---|---|
| What happens | A program owned by the domain repository runs, from a clean checkout of the pinned commit | Mitzo's own small client, pinned in this repository, sends requests | One message is handed to the application, for one session the owner opened |
| Where | The host, contained | The host, contained | The application's inbox |
| Network | None | The run's relay only | None |
| Model use | None | One call for each request file | None by the run; the session's own |
| Result | A receipt | A reply file for each request, and a receipt | The inbox's acceptance |
| Repeatable | Yes, by contract | Yes | Yes: the same key gives the same message |

Code and model stages run contained: their own folders, an environment
built from nothing, a time limit, an output limit, and no credential of
any kind.

**Code stage.** The precedent is the pinned knowledge-publication adapter
that the existing application already runs: a detached checkout of an exact
commit, a sanitised environment, a time limit, and a typed result with no
raw output. A code stage reads the folders the binding names, writes its
own output folder and the write folders the binding names, and reaches no
network. The checkout is read-only to it.

**Model stage.** A code stage before it writes one or more *request files*
in a provider-neutral shape: instructions, input, an optional output schema
(JSON Schema) and a maximum output size. The model stage sends each request
as one call, with no tools and no conversation, and writes one *reply file*
for each: the output, the model the provider says answered, and the usage
the provider reported. A call that fails leaves a failure record instead
(section 4.2). If a schema was given, the reply is validated against
it, and an invalid reply fails the stage. The definition gives the most
requests one run may send. The stage stops at the first failed call. A code
stage after it applies the replies, and still owns every check of meaning.

Domain code therefore never holds a key and never has a network path. The
request and the reply are files with digests in the ledger. And because the
request shape is neutral, the owner can move a pipeline between providers
in the picker without the domain code changing.

**Agent stage.** In this version an agent stage does one thing: it **wakes
a session the owner opened**, by handing one message to the application's
inbox. It is always a pipeline's last stage. The inbox, and only the inbox,
delivers turns to sessions. Its hand-over protocol is specified where it is
owned, in the application spec (`docs/app.md`, section 5.1;
dimakis/mitzo-core#45 at `827a1b6`). This document states only what a
pipeline requires of it.

- **One message for each stage, for one session.** The session is the one
  the binding names. It is in the authority digest, so a definition, an
  event or a stage's output cannot choose another.
- **A key and a generation.** The key is the run and the stage, so a
  repeated hand-over gives the same entry. The message also names the
  pipeline's generation, which the inbox issues; a hand-over for an older
  generation is refused, which is what stops one arriving late after a
  removal (section 5.4).
- **Success is durable inbox acceptance.** The stage succeeds, and the run
  ends, when the inbox has stored the message: not when it is delivered,
  and not when the agent's work succeeds. The run does not wait and owns
  nothing in the session, and a turn that later fails does not fail the
  run. If the inbox refuses the message, the stage fails with
  `inbox_refused`.
- **An authenticated caller.** The application's services accept a
  pipeline's requests only from the orchestrator, named by a credential of
  its own (section 5.1), and only the requests the application spec lists
  for the orchestrator (`docs/app.md`, section 3.4): today hand over, read
  by key, list its undelivered rows, cancel and remove. That list is the
  authority; this document does not restate a count.
- **An unknown hand-over is settled with the inbox, by the key.** If one
  was sent and its answer lost, the orchestrator repeats it. If the run
  has a stop intent it cancels the key instead, and records which of the
  inbox's three answers it got: prevented, already delivered, or delivery
  unknown.

How a message is delivered, held, limited and withdrawn, and the decisions
about that, belong to the application spec. This much fits the kernel
design note as written: the session was opened by the owner, and the
pipeline only causes one turn to be added to it.

An agent session **opened for a run**, whose output feeds a later stage, is
not specified here. It needs authority the kernel does not have (section
6.2).

| Option for the model step | For | Against |
|---|---|---|
| **Mitzo makes the call from a request file (recommended)** | Domain code has no network and no key; exact accounting for each call; provider can change without code changes | The first adopter splits one function into "prepare" and "apply" |
| Domain code calls a per-run local endpoint itself | Almost no change to domain code | Domain code gets a network path and a provider-specific client; calls are counted but not described |
| An agent session told to run the pipeline | Nothing to build | A model with a shell running a fixed procedure: what the principle forbids |

## 4. Brokered inference

**The key stays where it is.** Model credentials stay in Mitzo's custody
(today the login keychain, readable only by Mitzo's signed helper). The
first host uses the same relay the kernel will use for a session
(`mitzo-relay`; kernel design note, section 4.3). It needs two additions,
both stated below: a second provider in the relay, and a way for the host
to get a key from the custodian.

- **One relay for each attempt of a model stage.** Loopback only,
  default-deny request policy, one fixed provider address over verified
  TLS.
- **The key reaches the relay the way the relay already requires:** on its
  standard-input pipe, from the host that started it (section 4.1). It is
  never in arguments, an environment, a file or the ledger.
- **Bound to one run, one account and one model.** The host starts the
  relay with the provider address and the one allowed model that the
  custodian's answer names, and with nothing of its own choosing. The
  stand-in is given only to the model stage's client. A code stage has no
  network rule at all, so it could not use the stand-in even if it had it.
- **A budget that is a hard maximum** (section 4.2).
- **No fallback, ever.** A run uses the account and model in its binding
  or it fails. Nothing chooses another account, another model or another
  route. Each refusal is a reason code (section 8).
- **No token refresh.** The relay does not refresh a credential. A run
  lasts minutes and gets a newly started relay, so a long-lived key is
  unaffected, and an expired login-style credential fails the stage with
  `credential_expired` and reaches the owner.
- **Provider-agnostic, at a stated cost.** The picker lists every model
  account, of any provider, in one list. An account is selectable when the
  relay supports its provider and the model stage's client has an adapter
  for it; otherwise it is shown, disabled, with the reason. Today the
  relay supports one provider, and that is built in, not configured: its
  routes, its body policy, its credential kinds and the binary's provider
  address are all Anthropic's. A named profile can only widen that policy.
  **A second provider is therefore a change to the relay's model-connection
  contract:** routes, a body policy, a credential kind and a provider
  address for each provider. The first adopter's chosen account is an
  OpenAI-provider account, so this is on its critical path (section 10,
  slices 6 and 7).
- **Choosing an account is consent to disclose.** A definition says whether
  its inputs include personal data. Binding it to an account is the owner's
  consent to send those inputs to that provider, and the picker says so.
  Changing the account or model changes the authority digest and asks
  again.
- **Tests never spend real model use by accident.** Every automated test
  runs against the stub provider already in this repository. A live test
  is run by hand, names the model and the charged account first, has the
  owner's approval, and uses a model of the tier the owner's workspace
  rule requires for live tests. No live call runs in CI.

| Option | For | Against |
|---|---|---|
| **Reuse the relay, one for each attempt (recommended)** | One custody path and one request policy, the same as a session's | Needs a second provider in the relay and the enrolment interface below |
| A model-call service inside the application's server | Quick to build in the existing application | A second custody path; ends with every deploy; built twice |
| Give the job a key | Works today | The owner has refused it |

### 4.1 The enrolment interface

The way a credential reaches the relay stays as it is: on its
standard-input pipe, from the process that started it. The relay never
fetches anything. What is missing is how the host gets the key, when only
the application's signed helper can read it.

That is a **new interface** between two repositories: a host in this
repository asks, and the custodian in the existing application answers.
The custodian's side needs an owner there: the seat that sequences the
application's work. The kernel will need the same interface for sessions,
so it is specified once, here. It has not been reviewed on the custodian's
side.

1. **Approval.** When the owner approves a binding, under a login, the
   application records with the custodian the pipeline, its authority
   digest, the account and the model. A later approval replaces the
   record. Removing the pipeline withdraws it: the orchestrator asks for
   that as a step of removal and waits for the custodian's confirmation
   (section 5.4). The custodian accepts a withdrawal from the host,
   because a withdrawal only takes authority away. Pause and hold are not
   sent: they stop the orchestrator starting runs, and the custodian does
   not know about them.
2. **Ask.** For a model stage, the host connects to the custodian's local
   socket, which only the owner's operating-system account can reach, and
   names the pipeline, the authority digest and the run.
3. **Check and answer.** The custodian looks in its own record. If there is
   a record for that pipeline with that digest, it answers on that
   connection with the credential, its kind, its expiry if it has one, the
   provider address and the one model. Otherwise it refuses with a reason:
   `unknown_binding`, `authority_changed`, `account_unavailable` or
   `credential_missing`. A removed pipeline has no record, so it is
   refused as `unknown_binding`, the same as one that never had one. The
   custodian does not judge expiry: it passes the expiry on. It logs every
   answer and refusal, without the secret.
4. **Hand over.** If the credential has already expired, the host starts
   no relay and the stage fails with `credential_expired`. Otherwise the
   host starts the relay as its own child and turns the answer into what
   the relay takes today. The credential, its kind
   and its expiry go on the relay's standard-input pipe, in the relay's
   existing enrolment frame, together with a stand-in that the host makes
   for this attempt. The model is passed as the relay's allowed-model
   setting. The provider address is a start setting too; the relay has
   one built-in address today, and choosing it at start arrives with the
   second provider (section 10, slice 6). The host adds nothing else and
   changes no value. It keeps the key only for that hand-over and writes
   it nowhere else. It records on the run that the relay was enrolled,
   with the authority digest and the model and without the secret.

**What ties a relay to its run:** the host started it for that run, with an
answer the custodian gave for that run's authority digest. **What limits a
wrong caller:** the custodian releases a key only for a binding the owner
approved and has not removed. It cannot tell the host from another program
run by the same operating-system account, and it will answer for a paused
or held pipeline (section 12).

**What this costs.** The key passes through the host's memory on its way
to the relay. The host is part of the orchestrator's process.

| Option | For | Against |
|---|---|---|
| **The host asks the custodian and hands the key to the relay's pipe (recommended)** | The relay's enrolment frame is unchanged; the custodian's side is one socket endpoint | The key passes through the host's memory |
| The relay fetches its key from the custodian | The key has one hop | Reverses the relay's contract, and gives the relay a socket it does not have today |
| The custodian starts the relay | No socket | The relay is no longer its host's child, so the host cannot stop it with the stage |

### 4.2 Accounting on the first host

This is the first host's own contract. It is not the kernel's budget, and
it claims nothing about the kernel's (section 6.2). The first host is not
being built (section 6.1), so this is kept as a record of what a host's
accounting has to settle.

- **The unit is requests.** Every budget record names its unit. Token
  counts are recorded for each call as the provider reported them, and
  labelled as such.
- **These are budgets for program and model stages.** They bound what a
  pipeline's own model stages send. They do not bound what a session uses
  after an agent stage wakes it (last item below).
- **A run's budget is a hard maximum.** It is the most requests the run
  may send, across all its model stages and all their attempts. A crash
  can waste part of it; it never adds to it.
- **Every request sent leaves a record before the next is sent.** For each
  request, the model stage's client writes the reply, or the failure if
  the call failed, to a temporary file, flushes it, renames it into place
  and flushes the folder. Only then does it send the next request. A
  temporary or incomplete file is never a record. So at most one request
  can have been sent without a record.
- **Every request sent is charged, whatever came back.** A provider error,
  a timeout, a reply from the wrong model and an invalid reply are all
  charged. Whether a stage succeeded and whether its accounting is
  complete are separate questions: a stage can fail cleanly and still be
  fully accounted for.
- **The charge is counted only after nothing can send.** When an attempt
  ends, however it ends, the host first shows that the attempt's client
  and relay have ended. Then it counts the records that attempt published.
  If the attempt left no complete receipt, it adds **one more**, for a
  request that may have been in flight. The charge is never more than the
  allowance that attempt's relay was given.
- **The ledger is the account.** That charge is written in the stage's
  ended record (step L4), in the same record as the ending, so it is
  written once or not at all. After that the ledger's number is used and
  the files are not counted again.
- **An attempt cannot overspend.** Its relay is started with an allowance
  of the run's budget less the charge so far, and the relay refuses the
  request after that. A later attempt sends only the requests that have no
  record.
- **A day cap, if the owner sets one.** It covers all pipelines together.
  - *Reserved at admission.* When a run is created (step L1), its whole
    budget is reserved against the day in that same record. A run is
    admitted only if the day's settled charges, plus every reservation
    still outstanding, plus this run's budget, fit under the cap. So two
    runs that overlap cannot both spend the same room.
  - *Settled once.* When the run ends (step L5) its reservation is
    replaced by what it was actually charged. Recovery settles a run it
    ends in the same way. A run that is abandoned is charged its whole
    reservation, because what it used is not known.
  - *The day is the day of admission.* A run that crosses midnight stays
    on the day it was admitted, reservation and charge alike. The day is a
    calendar day in a configured time zone and only moves forward.
  - *When there is no room,* a schedule or event occurrence is
    `skipped {day_cap}`, a "run now" is refused with the same reason, and
    the owner is told once.
  - It is the orchestrator's own count of pipeline runs. It is not the
    kernel's installation cap, and it does not count chats.
- **An agent stage spends nothing from these budgets, and they do not
  bound what it causes.** What the woken session then uses is that
  session's own request budget. Every kernel session has one, it is
  always a number, and the kernel counts against it and refuses when it
  is spent. A pipeline asks for nothing more. What that budget does and
  does not bound is set out in the application spec.

## 5. Authority

### 5.1 What a run may do

A run may do what its binding says and nothing else.

- **The binding is the grant.** The orchestrator runs as a supervised
  service under the owner's operating-system account. It holds no login,
  no owner credential and no model credential that it keeps: a model key
  passes through its host only on the way to a relay, as section 4.1
  says. Once pipelines have agent
  stages it holds one credential, in the operating system's keychain: the
  one that names it to the application's services (section 3). That
  credential lets it make a pipeline's requests to the inbox, as listed
  in the application spec (`docs/app.md`, section 3.4), and nothing else.
  Its whole authority is the set of enabled bindings. Each
  was approved by the owner under a login at the time, and each is also
  recorded with the custodian, which releases a key only against that
  record (section 4.1). Pausing a pipeline stops its new automatic runs;
  a hold, or stopping the service, stops all new runs. Cancelling a run
  stops current work. Removing the pipeline stops its current work and
  takes the authority away, and is the one act that also stops the
  custodian releasing its key. No login's expiry, sign-out or revocation
  is an input to any of this.
- **Why it is outside the login rules.** The existing application binds
  each of its agent runtimes to an operator login, and its specification
  of login lifetime and runtime authority (dimakis/mitzo#1611) keeps that:
  with no current login a runtime stops, and internal tokens never re-bind
  through a login. That binding is what ended every runtime on the day in
  section 2.4. Pipelines are deliberately not runtimes of that server, so
  the rule cannot reach them. If revoking a lost device should also stop
  pipelines, that is a hold the application chooses to send, not a side
  effect.
- **The orchestrator never acts as the owner.** It holds no owner
  credential for the kernel, and it never opens a session.
- **Owner commands still need the owner.** Enabling, approving a revision,
  choosing an account, pausing, resuming, holding, "run now", cancelling,
  retrying a check, abandoning a run and removing a pipeline are commands
  from a logged-in owner, sent through the application. Running is not.
- **Files.** A stage sees its run's own folder, the read folders and write
  folders the binding names, and the read-only checkout. Nothing else: not
  the home folder, not another run, not the ledger.
- **Network.** None for a code stage. The relay for a model stage. A
  pipeline that needs any other network (mail, a calendar, an issue
  tracker, git) cannot be migrated yet. The kernel design note's section
  4.7 sets out how sessions will get such network; nothing here gives it
  to a pipeline.
- **Git.** Committing to a branch in a write folder is a file write, and a
  code stage may do it. The commit's author is set to an agents' identity,
  never the owner's.
- **Pushing and pull requests.** These need the agents' own GitHub
  principal and a network path. Neither exists for a pipeline. A run ends
  at "committed locally", says so in its receipt, and the result is handed
  to a person or a chat to publish. That is what the first adopter's
  scheduled runs already do. A run never uses the owner's GitHub token.

### 5.2 Changing the pinned commit

| Option | For | Against |
|---|---|---|
| **The owner moves every pin (recommended now)** | Nothing changes unseen; nothing new to trust | Ten pipelines whose code changes weekly means stale pins or frequent taps |
| Code follows the merge gate; authority follows the owner | A commit that passed the domain repository's review gate is adopted without asking, if its authority digest is the same | Needs an authenticated source of accepted commits, and a check that a commit really is one. Neither is specified (section 2.5) |

Either way, moving a pin does not change the authority digest, so the
custodian's record still matches and no new approval is needed for the key.
A commit that asks for more has a different digest and waits for the owner.
An event can never move a pin (section 2.5). Following the merge gate stays
a named later option (section 10, slice 17).

### 5.3 When nobody is watching

**A pipeline does not ask at run time for anything it could have
declared.** Everything a code or model stage may do is in the binding. A
stage that tries anything else is refused by containment; the stage fails
and so does the run. The first host has no approvals at all, so no approval
card is ever raised at three in the morning to expire unseen. An agent
stage raises none either: it ends when its message is accepted, and what
the woken agent later asks for belongs to that session.

### 5.4 Stopping a run

The orchestrator stops its own stages; nobody else has to.

- **What stops a run:** the owner cancels it, a stage reaches its time
  limit, or the pipeline is removed.
- **The stop is recorded before it is done.** The stop intent, with the
  command's ID, is written and flushed first (step L3a). From then on
  nothing of that run is launched or started again, and recovery only
  stops and settles it (section 2.4). A repeated cancel with the same ID
  has one effect.
- **Then a code or model stage is stopped:** the host ends the stage's
  processes and its relay, and shows that they have ended. The relay is
  the host's child, so the key it held is gone with it. Only then is the
  ending recorded (step L4) and the run ended.
- **If it cannot be shown ended:** the run is `waiting {host_unavailable}`.
  Nothing more of it starts, and no new run of that pipeline starts, until
  the owner has the check retried or abandons the run.
- **A stop keeps its cause.** The stop intent records one of three
  causes: `cancel`, `removal` or `time_limit`. Whenever a stopped run ends
  with its work not done, the cause decides how. A cancel ends the run as
  `cancelled {owner}`. A removal ends it as `cancelled {removal}`. A time
  limit ends the stage as `failed {timeout}` and so the run as `failed`,
  which counts towards the failure rule. It is the same whenever the
  ending is recorded: at once, after a wait, or by recovery after a
  restart.
- **An agent stage has no process to stop.** The orchestrator writes one
  record at a time, so a stop intent and a hand-over cannot cross. A stop
  before anything was sent sends nothing, and the run ends by the stop's
  cause. Once the message is accepted the run is over, and a cancel or a
  pause does not take the message back. A stop while the hand-over's
  outcome is unknown cancels the key at the inbox (section 3), and the
  inbox's answer settles the run:

  | The inbox answers | The run |
  |---|---|
  | Prevented | It ends by the stop's cause. |
  | Already delivered | `succeeded`. The cancel is answered "too late". |
  | Delivery unknown | `waiting {delivery_unknown}`. The run is not ended. The orchestrator asks the inbox about that key again after any restart, and until the inbox has settled it: delivered makes the run `succeeded`, and not delivered ends it by the stop's cause. |
  | No answer | The cancel is sent again. The inbox gives the same answer to a repeated cancel. |
- **Removing a pipeline is recorded first and finished in steps.** The
  removal intent is written before anything else (step L6). From that
  record the pipeline admits nothing, whether or not it has a run. Then,
  one at a time, each confirmed outcome written before the next:
  1. the custodian's record is withdrawn, so no new key is released;
  2. the current run, if there is one, is stopped as above; this step is
     confirmed when that run has ended or been abandoned;
  3. the inbox removes the pipeline as a group. That refuses any
     hand-over that arrives late and withdraws what can still be
     withdrawn; the inbox's answer for each message is recorded.

  Each step gives the same answer if repeated, so after a restart the
  orchestrator carries on from the last confirmed one. The pipeline is
  `removed` only when all three are confirmed and no message is left as
  delivery unknown. Until then it is `removing`, the owner is shown what
  is not yet confirmed, and nothing is reported as done that is not.

## 6. Placement

### 6.1 The first host: a bounded product with its own contract

**Not chosen.** On 2026-12-11 the owner decided to wait for the kernel's
hosting contract (section 11, decision 1). The first host described here
is not to be built. Nor are the parts of this document written for it: its
accounting (section 4.2), its launch and recovery detail (sections 2.3 and
2.4) and its stopping of code and model stages (section 5.4). They are kept
for two reasons: as the record of what was considered, and as a statement
of what any host must do, for whoever writes the kernel's hosting
contract. Nothing in this section is a plan.

What follows is the proposal as it was made.

The kernel is not built, and the first adopter has been switched off for
weeks. The first host lets it run without waiting.

**What it is.** A part of the orchestrator that runs code and model stages
on this repository's crates: `journal` for the ledger, `containment` for
the gated launch and the proven end, `relay` for the model connection.
`session-harness` already combines those for tests. Four things it does
today must change, as slice work (section 10, slices 4 and 8): it always
puts a relay and a network rule in front of the program; it always gives
the program the stand-in and the provider's settings; its write folders
are fixed; and its relay only ever fronts the stub provider.

**Its contract** is this document: the durable steps and recovery of
sections 2.3 and 2.4, the stage rules of section 3, custody and accounting
of section 4, and stopping in section 5.4. It is not the kernel's contract
and does not borrow the kernel's guarantees.

**Its limits.**

- It runs code and model stages only. It has no policy gate, no modes and
  no approvals, and must never grow them.
- It runs no start-up self-test of containment, does not quarantine a
  relay's port across restarts, and is checked by no independent judge.
- Its budget is section 4.2's, not the kernel's.
- It is fit for pipelines whose code the owner's review gate has accepted.
  It should not be read as kernel containment.

**Its end.** It is retired when the kernel can host program runs. That
move is then a planned migration with its own specification. **Nothing
here promises that it will be free**: an earlier revision said the records
and the launch would carry over unchanged, and that cannot be promised
before the kernel's contract for program runs exists.

| Option | For | Against |
|---|---|---|
| Build the first host now, bounded, with its own contract and an end (this document's recommendation; not chosen) | The first adopter runs without waiting for the kernel; the definition format, the ledger, the commands and the interface are kept | The host itself is replaced later, and the move has a cost not yet known |
| **Wait for the kernel's hosting contract (chosen)** | One runtime, nothing replaced | Memory maintenance stays off for as long as that takes; the cross-family reviewer prefers this |
| Build it in the existing application's server | Fastest | Ends with deploys and logins; thrown away under the decision to build a new application on the kernel |

### 6.2 Against the kernel

**What fits the kernel design note as it stands (revision 19):** waking a
session the owner opened. The application delivers it as an ordinary turn
with a service origin. Nothing in the kernel changes.

**What does not fit, and is not designed here.** For the kernel to host
runs, four things would have to be added to its contract. Each is a
question for the kernel note's next revision, sent to its owner with the
detail; none is assumed by anything above.

| Question | Why the kernel as written does not cover it |
|---|---|
| **Opening a session with no owner in the loop** (a "standing open") | Only the owner opens a session, or a provider serving one approved operation whose arguments are exactly the child's configuration. That is true for a program session as much as an agent's. A service credential and a binding do not supply it, and a run's own folders differ from run to run, so "exactly equal" needs a rule. |
| **A contract for running a program that is not an agent** | The kernel's session, turn and operation rules are written for an agent harness. There is no mapping from "run this stage" to a launch, a turn, an authorising operation, a result, a cancel, a proven end and a restart. |
| **Who may end a run's session** | Cancel, restart and revoke are the owner's. A service has no way to end a session it caused to be opened, and effects in flight can outlive a cancel. |
| **Who owns a run's budget** | The kernel's budget belongs to a session and counts requests admitted while its gate is open. There is no budget for a run, and no rule for adding up a run's stages. |

Until those are answered, agent sessions opened for a run, and program
runs on the kernel, are out of scope, and so is any slice that builds them
(section 10, slice 18). After decision 1 this is the only route for code
and model stages, so they wait on the second question above.

### 6.3 Beside the existing application, and the new one

**The boundary with the existing application** is three things, and it must
stay three:

1. **Custody.** Its signed helper keeps the record of approved bindings
   and answers a host's request for a key (section 4.1).
2. **Interface.** Its server is a client of the orchestrator: it reads run
   events from a cursor and sends the owner's commands. It keeps no run
   state of its own.
3. **Attention.** It shows the orchestrator's "needs the owner" items in
   its existing inbox.

It gets no scheduler, no run store and no model call for pipelines. Its
reserved slices for running and scheduling library tasks should not be
built for this purpose as well (decision 9).

**The new application** on the kernel uses the same orchestrator. Its
server becomes the client, and its inbox is where an agent stage hands its
message (section 3). Work items and the knowledge publication are shared
between the two applications already, and this design depends on neither.

One coupling has to be named. The first adopter reads the existing
application's event store directly, as a read folder. The new application
will not share that store. Before chats move, the adopter needs a
supported export in its place. That is the adopter's change, noted here so
that it is not found late.

## 7. The owner's view

The interface work is sequenced and built in the application's repository,
not here. This section says what it must show. Everything in it is read
from run-ledger events; the interface keeps no state of its own.

**Pipelines is its own section**, beside chats and not inside them.

- **List.** For each pipeline: name, enabled or paused, the trigger in
  words ("every 15 minutes"), the last run's result and age, the next run's
  time, and a mark when it needs the owner.
- **Pipeline page.**
  - *Controls:* pause or resume; run now; cancel the current run.
  - *Account and model:* the same picker chats use, listing every account
    of every provider, with unusable ones disabled and explained. Changing
    it shows the disclosure consent of section 4 and asks for approval.
  - *Budget and usage:* the budget for one run and the day cap; requests
    charged and reported tokens for the last run, today and the last seven
    days.
  - *What it may do:* the folders and their modes, the network (none, or
    the relay), the trigger, the pinned commit, and what changed since the
    last revision.
  - *History:* runs, newest first, each with trigger, result, duration and
    usage; skipped occurrences are listed too, with their reason.
- **Run page.** The stages in order, each with state, attempt count,
  duration, reason code and counts from its receipt, and for a model stage
  the requests sent and usage. A failed stage shows its code and what the
  owner can do about it. An agent stage shows the session it woke and that
  message's current state, including "held by the owner", which is not a
  failure. Raw output is not shown here (section 8).
- **Needs the owner.** One item for each of these, with the command that
  resolves it: a pipeline paused after repeated failure, or blocked after
  an abandoned run; a run waiting on the host; a credential that is
  missing, expired or refused; the day cap
  reached; a new commit that asks for more authority; a removal that is
  still waiting on the custodian, a run or the inbox; the ledger refusing
  to start; the orchestrator not running. One item for each pipeline and
  cause, replaced in place, never one for each failed run.

## 8. Observability

**Nothing fails silently.** That is a property to test, not an intention:

- every occurrence has exactly one outcome in the ledger;
- every run reaches a terminal state, or is `waiting` with a reason and
  with what ends it;
- a removal is `removed`, or `removing` with what is not yet confirmed;
- every failure carries the stage and a reason code from a closed list;
- the orchestrator records each start and whether its last stop was
  clean, and a catch-up occurrence records how many scheduled times were
  missed;
- if the orchestrator is not running, the interface says so, from the age
  of the orchestrator's last activity. Its supervisor restarts it.

**Records.** Each has stable IDs and is an event a client can read from a
cursor.

| Record | Carries |
|---|---|
| Binding revision | Pipeline, revision, pinned commit, authority digest, trigger, account, model, budget, and who approved it |
| Pipeline state | Paused, blocked or resumed, and by what: the owner, the failure rule or an abandoned run. Removal intent, each removal step's confirmed outcome, and removed |
| Occurrence | Pipeline, trigger, key, outcome and reason, how many firings a catch-up stands for, the event cursor if an event caused it, and the reservation if it started a run |
| Run | Run ID, pipeline, revision, occurrence, start and end, state and reason, and at its end the reservation settled to what was charged |
| Stage intent, accepted, ended | Run, stage, kind, attempt, the launch name, times, state, reason code, exit status, receipt counts, digests of its inputs and outputs; for a model stage the attempt's charge and unit; for an agent stage the hand-over's outcome |
| Stop intent | Run, cause, and the command's ID |
| Model call | Run, stage, request digest, reply digest, account, model asked for, model that answered, reported tokens, the provider's request ID |
| Orchestrator | Started, with whether the previous stop was clean; hold set and cleared |

**Reasons are closed lists** in the schemas, one list for each place a
reason appears, and a value outside its list is a defect.

| List | Values |
|---|---|
| Why an occurrence was skipped | `overlap`, `day_cap` |
| Why "run now" was refused | `held`, `blocked`, `removing`, `removed`, `overlap`, `day_cap`, `storage_full` |
| Why a run is waiting | `host_unavailable`, `delivery_unknown` |
| Why a run was stopped (the stop's cause) | `cancel`, `removal`, `time_limit` |
| What cancelled a run | `owner`, `removal` |
| How a waiting run ended | `retried` (the check then succeeded), `abandoned`, `settled` (the inbox settled the delivery) |
| What a removal still waits for | `custodian`, `run`, `inbox` |
| Why a stage failed: any kind | `timeout`, `interrupted` |
| Why a stage failed: code or model | `launch_failed` |
| Why a stage failed: code | `checkout_failed`, `exit_nonzero`, `output_limit`, `receipt_invalid` |
| Why a stage failed: model, at enrolment | `unknown_binding`, `authority_changed`, `account_unavailable`, `credential_missing`, `credential_expired` |
| Why a stage failed: model, at a call | `credential_refused`, `model_unavailable`, `model_mismatch`, `budget_run`, `request_refused`, `provider_error`, `provider_timeout`, `reply_invalid` |
| Why a stage failed: agent | `inbox_refused` |

**Raw output stays local.** A stage's standard output and error are kept,
bounded, in the run's folder for the owner to read on the machine. They are
not events and never enter the interface or a notification, because a stage
may print what it read. Run folders are kept for the last twenty runs of a
pipeline. Ledger records are not deleted (section 2.3).

## 9. Migration

**After decision 1, none of this starts yet.** No pipeline with a code or
model stage can run until the kernel can host one. Until then the first
adopter's model step stays off, as it is today. The order below is
unchanged.

**First: memory maintenance.** Today it is a scheduled worker that runs
every fifteen minutes. All of its machinery is deterministic (leases,
privacy scopes, deduplication, provenance, a draft branch, a review
hand-off) except one model call for extraction. As a pipeline:

| Stage | Kind | What it does |
|---|---|---|
| collect | code | Polls its sources. Ends the run with `nothing_to_do` when no evidence is pending. |
| prepare | code | Claims batches under lease and writes one request file for each. |
| extract | model | One call for each request, with the output schema the code now only describes in prose. |
| apply | code | Validates every reply against the evidence, records the result, and commits accepted notes to the draft branch in its write folder. |

What the adopter changes, in its own repository:

- one function is split into "prepare" and "apply" around the model call;
- its two model back ends are deleted, with their credential and gateway
  settings; it no longer calls a model at all;
- it gains a count of attempts for each batch, so that one batch that
  always fails cannot hold the queue for ever (today it can);
- it ends at "committed locally" (section 5.1).

Cut-over: run the pipeline in shadow beside the existing job, with the
model stage against the stub, and compare the deterministic stages'
results. Then enable the model stage with the owner's chosen account and
model, disable the old job, and remove its schedule. The chosen account
needs the relay's second provider (slices 6 and 7). Whether to start sooner
on an account of the provider the relay already supports is the owner's
choice in the picker, and needs no change to this design.

**Then, in this order:**

| Candidate | As a pipeline | Waits for |
|---|---|---|
| Scheduled agents that only read and write local files (most of the owner's launchd agents) | One or two code stages | Nothing beyond the first adopter |
| Scheduled agents that call a model | prepare, model, apply | Nothing beyond the first adopter |
| Recurring scheduled prompts (for example a brief to one session every weekday morning) | A code stage that checks whether anything changed, then an agent stage that wakes the session | The new application's inbox |
| The pinned knowledge-publication adapter | One code stage, triggered by an event | Event triggers |
| Scheduled agents that read mail, calendars or an issue tracker | Code stages with network | A network path for pipelines, which nothing here provides |

**Last:** each old schedule is removed as its pipeline takes over. One
supervised orchestrator replaces them all.

**A wake is not a pipeline.** A wake is one input for one existing
session, delivered once: a message from another agent, a pull-request event
for the session that owns the pull request, or a "wake me at three" that an
agent set for itself. Wakes belong to the application, which keeps them in
the session's inbox and delivers each as one turn. A wake has no stages, no
run, no binding and runs no code. The test is this: **if it targets exactly
one existing session, delivers exactly one turn and repeats on no schedule,
it is a wake; if it is a sequence of agent turns, by named roles in
sessions the owner opened, for one work item, that never recurs and runs no
programs, it is a flow; anything else is a pipeline.** A wake never gains a
stage or a schedule, a flow never gains a schedule, and anything recurring
is a pipeline, so there is one scheduler. A pipeline's agent stage produces
a wake and hands it to the same inbox, and so does the flow runner for each
role's turn, so there is one deliverer too. The application spec (section
5.2) states the same three-way test.

**A flow is not a pipeline.** Flows are specified in `docs/flows.md`, and
the owner decided they are a third thing beside wakes and pipelines
(its decision F5). A flow is started only by the owner, on a work item; it
waits for each role's turn to end, which an agent stage does not (decision
A of the application spec); it runs no code or model stage; and its state is
the flow runner's run ledger, not this orchestrator's. The flow runner is a
named service in the application's services process, and shares only this
document's ledger storage rules (section 2.3), as a library
(`docs/flows.md`, decision F1). Recurring work that would start flows is
not a flow: at most a pipeline's agent stage wakes a session to suggest
one, and the owner starts each run. The weekly review of flow versions is a
pipeline (`docs/flows.md`, section 9).

**Rooms are not pipelines.** A room is a conversation between sessions; a
pipeline is a fixed sequence that ends. They meet at one point only: an
agent stage can wake a session that is in a room.

## 10. Implementation slices

Each numbered slice is meant to fit one working session and ends with tests
that pass in CI against stubs. No slice makes a live model call in CI.

| # | Slice | Acceptance tests |
|---|---|---|
| 1 | **Schemas**: the definition file, the binding, ledger records, receipts, request and reply files, reason lists (a protected path, so its own pull request) | Valid and invalid fixtures for every schema; a reason outside its list is rejected; a definition asking for an undeclared folder is rejected; the abandoned run state, the removal records and their reasons have fixtures; so do the three stop causes, and a run cancelled by its owner and one cancelled by a removal |
| 2 | **Ledger and durable steps** (sections 2.3 and 2.4) on the `journal` crate, with a stub host | With the fault-injecting device: a stop before and after the host accepts; a lost acknowledgement; a torn final record; an unreadable earlier record (the orchestrator starts nothing); a full ledger while a run is stopping (the ending is still recorded); a second orchestrator refuses to start; a crash just before and just after a stop, with the stop intent recorded (recovery stops and settles the run and starts nothing); a waiting run that is retried and one that is abandoned (the abandoned run is final, is not reported ended, and in the same record blocks its pipeline, or leaves it `removing` if it was being removed). After each, every occurrence has one outcome and nothing starts before recovery has settled every stage |
| 3 | **Triggers**: schedule and manual; overlap, pause, hold, catch-up | With a fake clock: a local time that does not exist and one that happens twice; a clock set back fires nothing; an overlap is skipped; three missed times make one catch-up run; **a paused pipeline starts no scheduled run but "run now" starts one; a held installation refuses "run now" too**; a blocked pipeline and one being removed refuse "run now" with their own reasons and start no scheduled run; the same manual command ID starts one run; a refused "run now" records no occurrence and gives its reason; a faster trigger changes the authority digest, and so does a change of nothing but the session an agent stage wakes |
| 4 | **Harness changes for a code stage**: a program with no relay, no network rule and no provider settings; write folders named by the caller | The environment is empty apart from the run's identifiers; a network attempt fails; a write outside the named folders fails; every existing harness test passes unchanged |
| 5 | **Code stage on the first host**: clean checkout at the pin, launch, receipt, stop, and the recovery table | A hung program is stopped and shown stopped; an orchestrator crash with a surviving child ends the child before a new attempt starts; a launch that cannot be shown ended parks the run and replays nothing; a complete receipt found at recovery is recorded and nothing is run again; a sample stage whose effect happened before its receipt was written gives the same final state when repeated; a commit that cannot be checked out and a launch the host refuses each end the stage with their own code; the host refuses any other stage kind and has no approval or mode |
| 6 | **Relay: providers chosen at start.** Routes, body policy, credential kind and provider address belong to a provider. A change to the relay's contract, so it has its own review | Every existing relay test passes unchanged, with Anthropic's behaviour byte for byte the same |
| 7 | **Relay: the OpenAI provider** | Against the stub: the allowed request passes; provider-run tools, remote tool servers, URL-fetched sources, unknown fields and duplicate keys are refused; a model not on the list is refused; the credential is sent only in that provider's form |
| 8 | **Enrolment, host side** (section 4.1), against a stub custodian. Includes the harness change for a relay in front of a real provider | The host starts the relay with exactly the custodian's answer: the credential, kind and expiry in the relay's existing enrolment frame with a stand-in the host made, and the model and provider address as start settings; each of the custodian's refusal reasons reaches the run as its own code; a credential that has already expired starts no relay and fails the stage with `credential_expired`, before any upstream call; the key appears in no argument, environment, file or log |
| 9 | **Model stage and accounting** (section 4.2): the neutral request, one adapter for each provider, schema validation, usage | Against the stub, for each provider: a valid reply is published with usage; an invalid reply, a different answering model, a refused credential and a timeout each fail with their own code; no second account or model is ever tried. Accounting: a failed response and an invalid reply are each charged; a crash after a reply arrived and before its record was published charges one and sends that request again; a torn file is not counted; the charge is counted only after the client and relay are shown ended, and never exceeds the allowance issued; the charge and the ending are one record, so a crash around it charges once; three crashes never send more than the budget; two model stages share one budget; with one request left, one is sent and the next is refused with no upstream call |
| 10 | **Enrolment, custodian side** (in the application's repository): the approval record and the socket | A pipeline with no record and a removed pipeline are both refused with `unknown_binding`; a different authority digest is refused with `authority_changed`; an unavailable account and a missing credential each have their own reason; a withdrawal is confirmed, and gives the same answer if repeated; no answer or log holds the secret |
| 11 | **Commands and events**: enable, approve, pause, resume, hold, run now, cancel, retry the check, abandon, remove; read events from a cursor | Every command is refused without owner authentication; an admitted command ID has one effect and returns its original result, and a refused one can be sent again; a client that reconnects reads everything since its cursor; abandoning a run blocks its pipeline, "run now" is then refused with `blocked`, and no run starts until the owner resumes it; abandoning the run of a pipeline that is being removed leaves it `removing`; a removal with no live run and one waiting message, crashed between each of its steps, finishes from the last confirmed step and is reported removed only when the custodian and the inbox have both confirmed; pausing withdraws nothing |
| 12 | **Failure rule, day cap and attention** | Three failures pause the pipeline and raise one item; no fourth scheduled or event run starts, and "run now" still starts one; a success before the third resets the count; resuming clears the item; a run whose whole budget does not fit under the day cap is skipped with `day_cap`; two pipelines admitted at the same moment cannot together exceed the cap; a run that crosses midnight stays on its day of admission; a reservation is settled exactly once, also when recovery ends the run; an abandoned run is charged its whole reservation |
| 13 | **First adopter** (in its own repository): the definition, the split, the attempt count; shadow run and cut-over | The shadow run's deterministic results equal the old job's; with the stub model, an accepted batch is committed once across a forced restart |
| 14 | **Interface** (in the application's repository): the section in 7 | Every element is rendered from recorded events alone; the picker shows an unusable account as disabled with its reason |
| 15 | **Agent stage**: hand one message to the new application's inbox. The inbox's own behaviour is tested with the application spec | A hand-over with no credential, or with another caller's, is refused; the same run and stage key gives one inbox entry, also across an orchestrator restart; a hand-over names the pipeline's generation; a refusal by the inbox fails the stage with `inbox_refused`; a stop while the outcome is unknown cancels the key, and each of the inbox's three answers settles the run as section 5.4 says; a lost cancel answer is asked for again; a restart while delivery is unknown leaves the run `waiting`, starts no new run of that pipeline, and settles it when the inbox does; a stop by the time limit, then delivery unknown, then a restart, then not delivered ends the stage as `failed {timeout}` and counts towards the failure rule; a session the binding does not name cannot be woken; the run ends at acceptance and holds nothing in the session |
| 16 | **Event triggers**: an authenticated source and its cursor | A duplicate, a reordered and a forged event start nothing extra; a crash between an event and its record neither loses nor repeats it; while a pipeline is paused its cursor does not move, and on resume the waiting events, up to a fixed position, make one catch-up run that is still subject to the overlap rule and the day cap; a source that cannot honour the cursor stops the trigger and tells the owner; an event cannot change the pin, the target session or anything else in the binding |
| 17 | **Following the merge gate**, if the owner chooses it. Needs slice 16 and a check that a commit is an accepted one | A new commit with the same authority digest is adopted as a new revision and its model stage enrols with no new approval; a commit with a different digest, one that newly declares personal data, and one that is not an accepted commit, are not adopted |
| 18 | **Kernel hosting.** Not a build slice yet. First the kernel note answers the four questions of section 6.2; then a design for moving the first host onto it; only then implementation | None until that design exists |

**After the owner's decisions.** Slices 4, 5, 8 and 9 build the first host
and are not built. Slice 13 waits with them, and so do the candidates in
section 9. Slice 18 is now the route for code and model stages: the
kernel's hosting contract first, then a design, then the build. Slices 1,
6, 7 and 10 do not depend on a host. Slices 2, 3, 11 and 12 are the
orchestrator's own and have nothing to run until a host exists; when to
build them is for whoever sequences the work. Slices 10 and 14 are in
other repositories.

## 11. Decisions for the owner

**Decided by the owner on 2026-12-11.** The last column records each
decision. Nine follow the recommendation. Decision 1 does not.

| # | Question | Options | Recommendation | Decided |
|---|---|---|---|---|
| 1 | How does the first adopter run before the kernel can host it? | (a) On a bounded first host with its own contract, retired when the kernel can host runs; (b) wait for the kernel's hosting contract; (c) in the existing application's server | **(a)**. The cross-family reviewer prefers (b), and (a) only in this bounded form. Section 6.1. | **(b)**. Wait for the kernel's hosting contract. No first host. |
| 2 | May a pipeline open agent sessions of its own? | (a) Not now: an agent stage only wakes a session the owner opened; (b) yes, by a standing approval, once the kernel has a rule for it; (c) the owner approves each open | **(a)**, with (b) put to the kernel note's next revision. Section 6.2. | **(a)** |
| 3 | Who makes the model call? | (a) Mitzo, from a neutral request file; (b) domain code, through a per-run endpoint | **(a)**. Section 3. | **(a)** |
| 4 | Agent stages: when one is finished, and what bounds what a woken session spends. | These are decided in the application spec, which owns the inbox (`docs/app.md`, section 12.1, decisions A and B) | No recommendation here. This document only requires what section 3 lists: success is durable inbox acceptance. | The pointer stands. In the application spec the owner chose (a) for both A and B. |
| 5 | How does a pinned commit move? | (a) The owner moves each one; (b) code follows the merge gate and authority follows the owner | **(a)** now. (b) later, only with an authenticated source of accepted commits. Section 5.2. | **(a)** now |
| 6 | How is a run's work published? | (a) The run ends at "committed locally" and hands off; (b) the run pushes with the owner's token | **(a)**. Never (b). Section 5.1. | **(a)** |
| 7 | Request budgets for program and model stages. | (a) A request budget for each run is required and is a hard maximum, and the owner may set a day cap across pipelines; (b) budgets optional, as for chats | **(a)**. These budgets do not cap what a woken session uses. What bounds a woken session is decided with decision 4. Section 4.2. | **(a)** |
| 8 | Repeated failure. | (a) Pause after three consecutive failures, one item to act on; (b) keep trying and report each failure; (c) retry inside the run | **(a)**. Section 2.2. | **(a)** |
| 9 | The existing application's reserved "task run" and "task schedule" slices. | (a) Not built for scheduled work; pipelines replace them once the first adopter has cut over; (b) build both | **(a)**. Section 6.3. | **(a)** |
| 10 | How does the key reach a run's relay? | (a) The host asks the custodian, which checks its own record of the approval, and hands the key to the relay's pipe; (b) the relay fetches it from the custodian; (c) the custodian starts the relay | **(a)**, once the custodian's side has been reviewed by its owner. Section 4.1. | **(a)** |

**What decision 1 means.** Code and model stages are not built on this
repository's crates. They wait until the kernel can host a program that is
not an agent (section 6.2, the second question). The kernel design note's
proposed next revision adds no such contract and puts the question to the
owner. So there is, for now, no route by which the first adopter's model
step runs, and it stays off. That is the cost of this decision; what it
buys is one runtime and nothing to replace later, which is what the
cross-family reviewer preferred. Decisions 3, 5 to 8 and 10 were made as
recommended and say what a hosted run must do; with no first host they
apply to the kernel's hosting when it exists.

## 12. Not decided here, and not verified

- **Nothing in this document has been run.** It was written from the
  sources of this repository, the kernel design note, the first adopter's
  code and the existing application's documents.
- **The four kernel questions** in section 6.2 are open. After decision 1,
  code and model stages depend on the second of them: a contract for
  running a program that is not an agent.
- **The agents' GitHub principal** has an accepted design that this author
  could read only in an early revision. Section 5.1 assumes only its
  headline: agents act as themselves, and the principal's key is held
  outside every session. **How an unattended caller with no chat session
  asks for a token is an open question for that design.** Until it is
  answered, "commit locally and hand off" is the rule.
- **The custodian cannot tell the host from another program run by the
  owner's operating-system account.** It trusts a local caller running as
  the owner, which is the trust the existing application's helper has
  today. Section 4.1 limits what such a caller could get to the keys of
  bindings the owner approved and has not removed. Pausing or holding a
  pipeline does not stop the custodian answering; only removing it does.
- **The custodian's side of the enrolment interface** has not been
  reviewed by the application's maintainers.
- **The orchestrator's credential for the application's services** is
  named in section 5.1 and not specified: how it is made, kept and
  replaced is open, here and in the application spec. It is needed only
  once pipelines have agent stages.
- **The application's inbox** that an agent stage hands its message to is
  specified in the application spec, not here. The two documents were
  agreed on what a pipeline requires of it (section 3). That spec is
  itself a proposal under review.
- **The provider's address for an account** may not be the provider's
  public one. How an account states it is part of slice 6.
- **Event sources** are not specified. Slice 16 does that, and no event
  trigger is built before it.
- **Storage bounds** for the ledger are not sized.

## 13. Response to the cross-family review

An independent reviewer from another model family (GPT-6 Astra) read the
revision at `25c9da08` and found it not ready: five blocking findings and
three others. Its central point is accepted: program stages, and agent
sessions opened without the owner, cannot be built on the kernel design
note as it stands. This revision stops claiming otherwise.

| # | The finding, in plain words | What changed |
|---|---|---|
| B1 | A "standing open" is new authority. The kernel lets only the owner open a session, or a provider serving one approved operation. That applies to program sessions as well. | Accepted. Nothing here opens a session. An agent stage only wakes a session the owner opened (section 3; decision 2). The orchestrator never acts as the owner (section 5.1). The standing open, and the rule it would need for folders that differ between runs, are a question for the kernel (section 6.2). The kernel-hosting slice is gated on the answer (slice 18). |
| B2 | "Program" is not a kernel execution contract, so the promise of an unchanged move to the kernel has no basis. | Accepted, by the second remedy offered: program execution is explicitly outside the kernel. The first host is a bounded product with its own contract and an end (section 6.1). The promise that records and launches carry over unchanged is withdrawn. The adapter contract is a question for the kernel (section 6.2). |
| B3 | When an agent stage expired, timed out or lost its authority, nothing said who stops what, or when the run is settled. | Accepted, by removing the case. An agent stage ends when its message is accepted and owns nothing in the session, so there is nothing for a run to stop (sections 3 and 5.4). Stopping code and model stages has a named actor and an order, including removal with a live relay (section 5.4). A run that owns a session is a question for the kernel. |
| B4 | "After a restart the processes are gone" is not true, and an attempt number is not an idempotency key. | Accepted. Recovery is a table keyed on the ledger and on what the host finds under the stage's launch name: reattach, replay only after the old attempt is shown ended, or park (section 2.4). The key is run, stage and the stage's own item; the attempt number is information only. |
| B5 | Counting reply files does not bound spending: files can be lost or torn, and the kernel has no budget for a run. | Accepted. Section 4.2 is the first host's own accounting contract: replies are published atomically before the next request, the ledger is the account, an interrupted attempt is charged one more, and the budget is a hard maximum. No claim is made about the kernel's budget or daily cap; the orchestrator has its own day cap. Who owns a run's budget on the kernel is a question for the kernel. |
| S6 | Using the journal's envelopes does not bring the kernel's storage rules with it. | Accepted. Section 2.3 states the ledger's own rules: one writer, intent before launch, accepted and ended as separate facts, fail-stop on a failed write, space kept back for endings, no launch during recovery, and damage refused. Slice 2 has the fault tests. The "no migration" promise is withdrawn with B2. |
| S7 | Delivering to an existing session turned every refusal into "busy" and added a second deliverer. | Accepted, by the first remedy: an agent stage hands its message to the application's inbox, keyed by run and stage. The inbox keeps the real refusal reason and never submits an accepted turn twice (section 3). There is one deliverer (section 9). |
| S8 | Triggers were outside the approval, events had no identity or cursor, and an event might steer the pin. | Accepted. The trigger is in the binding and in the authority digest. Section 2.5 gives the rules for time changes, a clock set back, source authentication, the cursor, key namespaces, and that an event only fires. Following the merge gate is no longer recommended now (section 5.2; decision 5). Spending by manual and event runs is bounded by the day cap. |
| a | Pause and hold were not told apart. | Section 2.2: pause still allows "run now"; hold allows nothing new. Slice 3 tests both. |
| b | "One session per slice" was contradicted by a slice said to need two; kernel design must come before kernel building. | The slices are renumbered so that each is one session (the relay change is slices 6 and 7). Slice 18 puts the kernel's answers and a design before any implementation. |

**The reviewer's second pass**, on the revision at `d8adf138`, found it
converging and still not ready: two new blocking findings and two others.
The automated reviewer raised two findings on the same revision; the first
is the same as the second row below.

| # | The finding, in plain words | What changed |
|---|---|---|
| 1 | A cancel or a removal was not recorded before the stop. A crash in between let recovery start the cancelled work again. For an agent stage, "nothing was handed over" was not always true. | A stop intent is written first and is final (step L3a; sections 2.3 and 5.4). Recovery only stops and settles such a run (section 2.4). A hand-over has four recorded outcomes, and an unknown one is settled by asking the inbox about the same key (sections 3 and 5.4). Nothing promises to take back an accepted message except removal, which withdraws undelivered ones. |
| 2 | The day cap counted only settled charges, so two runs could each be admitted against the same room. | A run's whole budget is reserved at admission, in the record that creates it. Admission counts settled charges and outstanding reservations. A reservation is settled once, belongs to its day of admission, and an abandoned run is charged all of it (section 4.2). |
| 3 | A request that failed was not charged; the charge and the ending were two records; the count could be taken while something could still send. | Every request sent is recorded and charged, whatever came back. The charge is in the stage's ended record. It is counted only after the client and relay are shown ended, and never exceeds the allowance issued (section 4.2). |
| 4 | The session an agent stage wakes was outside the approval. | It is in the binding and in the authority digest. A change of target needs approval, and events and stage output cannot choose one (sections 2.1 and 3). |
| a | "Nothing is launched while recovering" contradicted "launch it". | Recovery settles every stage first and records what it found; only then does anything start (sections 2.3 and 2.4). |
| b | Pause and hold were described loosely in section 5.1. | Pause stops new automatic runs; hold stops all new runs; cancel and remove stop current work (sections 2.2 and 5.1). |
| c | The skip reasons did not cover a hold, a full ledger, or events reaching a paused pipeline. | A "run now" that cannot start is a refused command with its own reasons, not an occurrence. A full ledger creates no run. While a pipeline is paused or held its event cursor does not move, and the waiting events make one catch-up run (sections 2.3, 2.5 and 8). |

The reviewer's stated consequences for decisions 4 and 7 were written into
those decisions. Decision 4's have since moved, with the decision, to the
application spec.

**The reviewer's third pass**, at `5ac1de38`, closed those four except the
part of the first about agent stages, and found one blocking and two other
points. The automated reviewer raised the last two rows on the same
revision.

| # | The finding, in plain words | What changed |
|---|---|---|
| 1 | Looking for a message does not settle an unknown hand-over: one already sent can arrive after the look, and wake the session after the run was called cancelled. Removal had the same gap. | The orchestrator no longer looks. It asks the inbox to cancel the key, which the inbox records even if the message has not arrived and which refuses a late arrival; the answer is prevented, already delivered or delivery unknown, and unknown stays unresolved (section 5.4). Removal moves the pipeline to a new generation in the inbox, which refuses late hand-overs (sections 3 and 5.4). Both rest on the application's inbox, and the two documents were agreed on the wording. |
| 2 | Removal had no durable intent of its own, though it can act when no run is live, and "complete" did not wait for the custodian or the inbox. | Removal has its own record, written first (step L6), after which the pipeline admits nothing. Its three outside steps are confirmed one at a time and repeatable; the pipeline is `removed` only when all are confirmed, and `removing` until then. Room for those records is kept back (sections 2.3 and 5.4). |
| 3 | The target session's finite budget was checked only when the pipeline was enabled. | It is an ongoing guard: a declared condition the inbox evaluates when it accepts a message and before each delivery, holding the message if it fails. Its limit is stated: it freezes nothing (section 4.2; decision 7). |
| small | An admitted "run now" ID; checks on resume; the catch-up's bound; a lost cursor; unknown delivery and the limit; the wording of decision 4. | An admitted ID returns its original result and a refused one can be sent again; a catch-up run is still subject to overlap and the day cap, reads to a fixed position, and a lost cursor stops the trigger (section 2.5). Unknown delivery counts against the limit (section 3). Decision 4 says "durable inbox acceptance". |
| c1 | "Abandon the run" was used and never defined. | Retry and abandon are owner commands. `abandoned` is a final run state that is never reported as ended, and it pauses the pipeline until the owner resumes it (sections 2.2, 5.1 and 8; slices 1, 2 and 11). |
| c2 | The personal-data declaration was outside the approval, so new code could start sending personal data unseen. | It is in the authority digest (section 2.1), and slice 17 tests that such a commit is not adopted. |

**After the third pass, the hand-over protocol was moved out.** Three of
the reviewer's last four blocking findings were in the agent stage, and
each answer put more of the inbox's contract into this document. The
inbox belongs to the application, so its protocol is now specified only in
the application spec, and section 3 keeps what a pipeline requires of it.
Where the replies above mention a hand-over's outcomes, the cancel of a
key, a pipeline's generation, the limit on waiting messages or the budget
guard, that detail now lives there. Removal, abandon and the personal-data
declaration stay here: they are orchestration's.

**The reviewer's fourth pass**, after that move, found the document ready
with fixes. Two points were this document's, and the automated reviewer
raised the second of them and one more.

| # | The finding, in plain words | What changed |
|---|---|---|
| 1 | With the protocol moved out, nothing said how the inbox's three answers settle a run. | Section 5.4 has that mapping, and no more of the protocol: prevented, already delivered, and delivery unknown, which leaves the run `waiting {delivery_unknown}`, not ended, until the inbox settles it (sections 2.2 and 5.4; slice 15). |
| 2 | An abandoned run paused its pipeline, but a paused pipeline still accepts "run now"; and abandoning during a removal overwrote `removing`. | An abandoned run makes the pipeline `blocked`, which refuses "run now" as well, until the owner resumes it. A pipeline being removed stays `removing`. "Run now" has refusal reasons for blocked, removing and removed. The owner's resume is stated as the first host's exception, not proof (sections 2.2, 2.5 and 8; slices 3 and 11). |
| 3 | A failed checkout and a failed launch had no reason code. | `checkout_failed` and `launch_failed` (sections 2.3 and 8; slice 5). |
| 4 | Whether a stop by the time limit was recorded as a timeout depended on when the inbox answered. | A stop keeps its cause. Every ending of a stopped run with its work not done is decided by that cause, whenever it is recorded (section 5.4; slice 15). |
| 5 | The stop's cause had no closed list, and a run stopped by a removal looked like an owner's cancel. | The causes are `cancel`, `removal` and `time_limit`, and a run is `cancelled {owner}` or `cancelled {removal}` (sections 5.4 and 8; slice 1). |

**The budget condition was then removed.** The kernel note's author
confirmed that every kernel session has a request budget that is always a
number, so "the target session has a finite request budget" is always
true and tests nothing. It is gone from section 3, and the replies above
that mention it are history. A woken session is bounded by its own budget,
which the kernel enforces (section 4.2).

**Last corrections.** The reviewer's closure check found the document
ready, with one wording point: section 5.1 now says the orchestrator keeps
no model credential, and that a model key passes through its host on the
way to a relay. The automated reviewer found two tests that did not match
the text. A removed pipeline is refused by the custodian as
`unknown_binding`, and an expired credential is refused by the host, not
the custodian (section 4.1; slices 8 and 10). After three failures no
scheduled or event run starts, and "run now" still does (slice 12).

**The owner's decisions** are recorded in section 11. On decision 1 the
owner chose to wait for the kernel's hosting contract, as the reviewer
preferred, and not the first host this document recommended. Section 6.1
and the parts written for the first host are marked as not chosen.

The reviewer also gave its own view of section 11, against the earlier
list. On decisions 3 and 5 to 10 it agreed with this revision. Decision 2
was rewritten after the review, in the direction it asked for. Decision 4
now points to the application spec. On decision 1 it preferred to wait for
the kernel's hosting contract, and accepted a first host only in the
bounded form described in section 6.1. The owner chose to wait.
