# Orchestration: pipelines and background runs

**Status: proposal. Nothing here is built.** This is a design for review. It
contains no implementation. Section 11 lists the decisions the owner is asked
to make; until they are made, the recommendations below are only
recommendations.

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

It is a layer above the kernel, not a second runtime. It adds no gate, log
format, relay or budget of its own. Section 6 says what it asks of the
kernel.

One principle shapes all of it, in the owner's words: **determinism over
trust.** A pipeline is sequenced by code. A model is never given a shell and
asked to carry out a fixed procedure.

## 2. Terms and states

### 2.1 Terms

- **Pipeline.** A named, fixed sequence of stages with a trigger. It has two
  parts with two owners.
  - The **definition** is a file in the *domain repository* that owns the
    work (for example `pipelines/<name>.toml`). It lists the stages, a
    default trigger, the authority the pipeline asks for (named folders and
    how each is used), and its limits. It is read at one pinned commit of
    that repository, the same commit the stage programs are run from.
  - The **binding** is the owner's part, kept by the orchestrator. It holds
    the pinned commit, enabled or paused, the model account and model, the
    real path of each named folder, and the budget for one run.

  The domain repository says what the pipeline is. The owner says what it
  may do and which account pays.
- **Authority digest.** One digest of everything the owner approves: the
  pipeline's name and repository, the kinds of stage it has, the folders
  with their real paths and modes, the network it asks for, the account,
  the model and the budget for one run. It does **not** cover the pinned
  commit. So new code that asks for nothing new has the same digest, and
  anything that asks for more has a different one. This is the only digest
  of a binding; section 4.1 and section 5.2 both rest on it.
- **Revision.** Every change to a binding, including a new pinned commit,
  makes a new numbered revision. A run records the revision and the
  authority digest it ran under.
- **Trigger.** What starts a run: a **schedule** (cron fields and a time
  zone), an **event** from a named source (for example a new accepted
  commit), or **manual** (run now).
- **Occurrence.** One firing of a trigger. It has a key (the scheduled time,
  the event's ID, or the manual request's ID), so the same firing is never
  acted on twice. Every occurrence gets exactly one recorded outcome:
  `started` or `skipped {overlap}`. A pipeline that is paused or held has
  no occurrences; the pause or hold is itself a record, so the gap is
  explained.
- **Run.** One execution of one pipeline revision.
- **Stage.** One step of a run. Section 3 gives the three kinds.
- **Receipt.** The small typed result a stage leaves: a status, a reason
  code, and counts. Never free text from a model, never raw output.
- **Run ledger.** The orchestrator's durable, append-only record of
  bindings, occurrences, runs and stages. It is stored with the `journal`
  crate, so it has the same write, flush and recovery rules as the kernel's
  log. It is the only source for the owner's view (section 7).
- **Orchestrator.** One long-lived process that owns the triggers and the
  run ledger and runs stages through a host (section 6). It is separate
  from the application's server.

### 2.2 States

| Thing | States |
|---|---|
| Pipeline | `enabled`, `paused` (by the owner, or automatically after repeated failure) |
| Occurrence | `started {run, missed}` or `skipped {overlap}` |
| Run | `running`; `waiting {reason}`; then one of `succeeded {done}`, `succeeded {nothing_to_do}`, `failed {stage, code}`, `cancelled {by}` |
| Stage | `pending`, `running`, then `succeeded`, `failed {code}` or `skipped`; each start is a numbered attempt |

Rules, kept few on purpose:

- **One run of a pipeline at a time.** An occurrence that fires while a run
  of the same pipeline is `running` or `waiting` is `skipped {overlap}`.
  Nothing queues.
- **Missed time is caught up once.** If one or more scheduled times passed
  while the orchestrator was not running, or while the pipeline was paused
  or held, a single catch-up run starts when that ends, and its occurrence
  records how many were missed. A backlog is never replayed.
- **A stage may end the run early.** A receipt with status `nothing_to_do`
  ends the run as `succeeded {nothing_to_do}` and marks later stages
  `skipped`. This is how a cheap check ("has anything changed?") stops a
  run before any model is called.
- **`waiting` means a person is needed**, and names why from a closed list
  of three. Two come only from an agent stage (section 5.3): `approval`
  and `unknown_outcome`. The third can come from any stage:
  `host_unavailable`, when the host could not show that a stage's
  processes had ended. Nothing more of that run starts until the owner
  has the check retried or abandons the run.
- **No retries inside a run.** A failed stage fails the run. The next
  occurrence is the retry, and "run now" is always available.
- **Repeated failure pauses the pipeline.** After three consecutive failed
  runs the pipeline is paused and the owner gets one item to act on. Any
  successful run resets the count; a cancelled run does not change it. A
  job that fires every fifteen minutes must not fail ninety-six times a
  day.
- **Pause, cancel and hold are different.** *Pause* stops new scheduled and
  event runs of one pipeline; a run in progress finishes, and the owner can
  still use "run now" to try a fix. *Cancel* stops one run now. *Hold*
  stops new runs of every pipeline, for maintenance.

### 2.3 Surviving restarts

On one day in December 2026, a deploy restart and an expired login each
ended every live agent runtime in the existing application. A run must not
end that way. Four cases, each with one rule:

| What happens | Effect on a run |
|---|---|
| The application's server restarts or is redeployed | None. The orchestrator is a separate process. |
| The owner's login expires or the owner signs out | None. A run's authority is its binding, not a login (section 5.1). |
| The orchestrator restarts | It reads the ledger. On the first host (section 6.2) a running stage's processes are ended along with the orchestrator, so the stage is started again as a new attempt. On the kernel host a stage that is still running is picked up again. |
| The host restarts (the kernel, or the machine) | The stage's processes are gone. The orchestrator starts the stage again as a new attempt. |

Starting a stage again is safe only because of a contract: **a code stage
and a model stage must be safe to run again after being stopped at any
point.** The domain code already has to behave this way to survive a crash
(the first adopter does, with leases and content hashes). A model call
changes nothing outside the run, so repeating it costs only budget, and
the run's budget covers all its attempts together (section 4). Each
attempt is given the run's ID, the stage's name and the attempt number, for
use as an idempotency key. A stage is started at most three times; after
that it fails with `interrupted`.

An agent stage is different, because an agent's effects cannot be assumed
repeatable. It follows the kernel's own recovery rules, and if the kernel
reports an unknown outcome the run goes to `waiting {unknown_outcome}`.

| Option | For | Against |
|---|---|---|
| **Repeat code and model stages; kernel recovery for agent stages (recommended)** | No new recovery mechanism; matches how domain code already survives crashes | Puts a duty on stage authors, checked by a test (section 10, slice 4) |
| Never repeat; mark the run unknown and ask the owner | Honest about every effect | An unattended job would stop for a person after every restart |

## 3. Stage kinds

There are three kinds and one mechanism: every stage runs contained, with
its own folders, an environment built from nothing, a time limit and an
output limit, and with no credential of any kind.

| | Code stage | Model stage | Agent stage |
|---|---|---|---|
| What runs | A program owned by the domain repository, from a clean checkout of the pinned commit | Mitzo's own small client, pinned in this repository | A full agent session under the kernel |
| Network | None | The run's relay only | Whatever the kernel gives a session |
| Model use | None | One call for each request file | The agent's own turns |
| Result | A receipt | A reply file for each request, and a receipt | The turn's end, and a receipt written by the orchestrator |
| Repeatable | Yes, by contract | Yes | No; kernel recovery |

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
the provider reported. If a schema was given, the reply is validated against
it, and an invalid reply fails the stage. The definition gives the most
requests one run may send. The stage stops at the first failed call. A code
stage after it applies the replies, and still owns every check of meaning.

Domain code therefore never holds a key and never has a network path. The
request and the reply are files with digests in the ledger. And because the
request shape is neutral, the owner can move a pipeline between providers
in the picker without the domain code changing.

**Agent stage.** A kernel session running the agent harness. Two forms:
*open a session for this run*, or *deliver one turn to an existing session*
(a recurring scheduled prompt is this; a single wake is not a pipeline,
see section 9). The orchestrator submits that turn to the kernel itself,
with its own service origin. If that
session cannot take a turn, the stage keeps trying until its time limit
and then fails with `target_busy`. The kernel's
policy, approvals and recovery apply unchanged. An agent stage never
decides what the pipeline does next: its output is input to a code stage,
never an instruction to the orchestrator.

| Option for the model step | For | Against |
|---|---|---|
| **Mitzo makes the call from a request file (recommended)** | Domain code has no network and no key; exact accounting for each call; provider can change without code changes | The first adopter splits one function into "prepare" and "apply" |
| Domain code calls a per-run local endpoint itself | Almost no change to domain code | Domain code gets a network path and a provider-specific client; calls are counted but not described |
| An agent session told to run the pipeline | Nothing to build | A model with a shell running a fixed procedure: what the principle forbids |

## 4. Brokered inference

**The key stays where it is.** Model credentials stay in Mitzo's custody
(today the login keychain, readable only by Mitzo's signed helper). This
design reuses the kernel's model connection (kernel design note, section
4.3). It needs two additions, both stated below: a second provider in the
relay, and a way for the host to get a key from the custodian.

- **One relay for each run that has a model stage.** It is the
  `mitzo-relay` crate, as the kernel uses it for a session: loopback only,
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
- **A budget for the run, in the kernel's terms.** Each run has a request
  budget from its binding, and it covers every attempt of the run. The
  model stage writes each reply to the run's folder before it sends the
  next request. A later attempt sends only the requests that have no reply
  yet, and its relay is given the budget less the replies already there.
  So a run spends at most its budget, plus at most one call for each
  attempt that was interrupted. Every budget record names its unit; the
  unit is `requests` at first. Token counts are recorded for each call as
  the provider reported them, and labelled as such.
- **What bounds a day.** On the kernel host the relay asks before each
  forward and reports after it, and the installation's daily cap applies,
  as the kernel design note specifies. **The first host (section 6.2) has
  no daily cap.** There, scheduled runs are bounded by the schedule (a
  catch-up run stands in for missed ones and never adds to them), and each
  "run now" is the owner's own command. The interface shows what was
  actually used, and the most that scheduled runs alone could use, labelled
  as exactly that.
- **No fallback, ever.** A run uses the account and model in its binding
  or it fails. Nothing chooses another account, another model or another
  route. Each refusal is a reason code (section 8): a missing, expired or
  refused credential, an unknown model, a spent budget, a provider error,
  a timeout, a reply from a different model, an invalid reply.
- **No token refresh.** As in the kernel, the relay does not refresh a
  credential. A run lasts minutes and gets a newly started relay, so a
  long-lived key is unaffected, and an expired login-style credential
  fails the stage with `credential_expired` and reaches the owner.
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
  slices 5 and 6).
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
| **Reuse the kernel relay, one for each run (recommended)** | One custody path, one request policy, one budget design | Needs a second provider in the relay and the enrolment interface below |
| A model-call service inside the application's server | Quick to build in the existing application | A second custody path and a second budget; ends with every deploy; built twice |
| Give the job a key | Works today | The owner has refused it |

### 4.1 The enrolment interface

The way a credential reaches the relay stays as it is: on its
standard-input pipe, from the process that started it. The relay never
fetches anything. The kernel design note says the kernel reads the key and
hands it over that pipe. What is missing is how the host gets the key,
when only the application's signed helper can read it.

That is a **new interface** between two repositories: a host in this
repository asks, and the custodian in the existing application answers.
The custodian's side needs an owner there: the seat that sequences the
application's work. The kernel will need the same interface for sessions,
so it is specified once, here.

1. **Approval.** When the owner approves a binding, under a login, the
   application records with the custodian the pipeline, its authority
   digest, the account and the model. A later approval replaces the
   record. Removing the pipeline withdraws it. Pause and hold are not
   sent: they stop the orchestrator starting runs, and the custodian does
   not know about them.
2. **Ask.** For a run with a model stage, the host connects to the
   custodian's local socket, which only the owner's operating-system
   account can reach, and names the pipeline, the authority digest and
   the run.
3. **Check and answer.** The custodian looks in its own record. If there is
   a record for that pipeline with that digest, it answers on that
   connection with the credential, its kind, its expiry if it has one, the
   provider address and the one model. Otherwise it refuses with a reason:
   `unknown_binding`, `authority_changed`, `account_unavailable` or
   `credential_missing`. It logs every answer and refusal, without the
   secret.
4. **Hand over.** The host starts the relay as its own child and turns
   the answer into what the relay takes today. The credential, its kind
   and its expiry go on the relay's standard-input pipe, in the relay's
   existing enrolment frame, together with a stand-in that the host makes
   for this run. The model is passed as the relay's allowed-model
   setting. The provider address is a start setting too; the relay has
   one built-in address today, and choosing it at start arrives with the
   second provider (section 10, slice 5). The host adds nothing else and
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
to the relay, as it will pass through the kernel's. On the first host the
host is part of the orchestrator's process.

| Option | For | Against |
|---|---|---|
| **The host asks the custodian and hands the key to the relay's pipe (recommended)** | The relay's enrolment frame and the kernel design note's hand-over are unchanged; the custodian's side is one socket endpoint | The key passes through the host's memory |
| The relay fetches its key from the custodian | The key has one hop | Reverses the relay's contract, and gives the relay a socket it does not have today |
| The custodian starts the relay | No socket | The relay is no longer its host's child, which the kernel's stop and restart rules need |

## 5. Authority

### 5.1 What a run may do

A run may do what its binding says and nothing else.

- **The binding is the grant.** The orchestrator runs as a supervised
  service under the owner's operating-system account. It holds no login and
  no credential. Its whole authority is the set of enabled bindings. Each
  was approved by the owner under a login at the time, and each is also
  recorded with the custodian, which releases a key only against that
  record (section 4.1). The owner stops runs by pausing a pipeline, by a
  hold, or by stopping the service. The owner takes the authority away by
  removing the pipeline, which is the one act that also stops the
  custodian releasing its key. No login's expiry, sign-out or revocation
  is an input to any of this.
- **Why it is outside the login rules.** The existing application binds
  each of its agent runtimes to an operator login, and its specification
  of login lifetime and runtime authority (dimakis/mitzo#1611) keeps that:
  with no current login a runtime stops, and internal tokens never re-bind
  through a login. That binding is what ended every runtime on the day in
  section 2.3. Pipelines are deliberately not runtimes of that server, so
  the rule cannot reach them. If revoking a lost device should also stop
  pipelines, that is a hold the application chooses to send, not a side
  effect. The kernel design note states the same rule for sessions: a
  grant is not a login.
- **Owner commands still need the owner.** Enabling, approving a revision,
  choosing an account, pausing, cancelling and "run now" are commands from
  a logged-in owner. Running is not.
- **Files.** A stage sees its run's own folder, the read folders and write
  folders the binding names, and the read-only checkout. Nothing else: not
  the home folder, not another run, not the ledger.
- **Network.** None for a code stage. The relay for a model stage. Further
  network (git, the GitHub API, package registries) arrives only as the
  named relay profiles of the kernel design note, section 4.7, when that
  slice exists. A pipeline that needs any other network cannot be migrated
  until a profile for it is named.
- **Git.** Committing to a branch in a write folder is a file write, and a
  code stage may do it. The commit's author is set to an agents' identity,
  never the owner's.
- **Pushing and pull requests.** These need the agents' own GitHub
  principal and the network profile above. Neither exists yet. Until both
  do, a run ends at "committed locally", says so in its receipt, and the
  result is handed to a person or a chat to publish. That is what the
  first adopter's scheduled runs already do. A run never uses the owner's
  GitHub token.

### 5.2 Changing the pinned commit

| Option | For | Against |
|---|---|---|
| The owner moves every pin by hand | Simplest to build; nothing changes unseen | Ten pipelines whose code changes weekly means stale pins or constant taps |
| **Code follows the merge gate; authority follows the owner (recommended)** | A commit that passed the domain repository's review gate is adopted without asking, if the authority it asks for is unchanged; any change to requested authority waits for the owner | Needs a trusted feed of accepted commits, as the knowledge publication has |

Either way, moving a pin does not change the authority digest, so the
custodian's record still matches and no new approval is needed for the key.
A commit that asks for more has a different digest. It is not adopted, and
if it were run its enrolment would be refused with `authority_changed`,
until the owner approves it.

The first slices build the manual pin and leave the second as a named
field, so adopting it later changes no record.

### 5.3 When nobody is watching

The rule: **a pipeline does not ask at run time for anything it could have
declared.** Everything a code or model stage may do is in the binding. A
stage that tries anything else is refused by containment; the stage fails
and so does the run. No approval card is raised at three in the morning to
expire unseen.

Only an agent stage can ask for an approval, because the kernel decides
an agent's tool calls one at a time, and some tools always ask.

| Option for an agent stage that asks | For | Against |
|---|---|---|
| **Park the run in `waiting`, show it, and fail at the approval's own expiry (recommended)** | It is what the kernel already does; nothing new | A pipeline can sit blocked until someone looks |
| Fail the run at once | Never blocks | Throws away work the owner would have approved on waking |
| Pre-approve "always asks" tools for pipelines | Fully unattended | It removes the one protection the kernel keeps in every mode |

### 5.4 Opening sessions without the owner

The kernel lets only the owner open a session, or a provider serving one
approved operation. An unattended agent stage that opens a session needs
more than that, and this is the main thing this design asks of the kernel
(section 6.1): a **standing open**. The owner approves a binding once; the
orchestrator may then open sessions whose configuration digest equals the
approved one, each recorded against that approval, until the owner revokes
it. It is delegation by the narrowest door available: no agent is in the
chain, the configuration is exact, and the owner can see and end it.

## 6. Placement

### 6.1 Against the kernel

The orchestrator is a client of the kernel with a service role. Turns it
submits carry the origin the kernel already defines for a service, so an
agent can always tell a pipeline from the owner.

**A run is hosted by the kernel, not beside it.** Containment, the relay,
the budget and the stop-and-prove-stopped ending are the kernel's. What the
orchestrator adds is triggers, the run ledger and the order of stages.

This needs four things from the kernel. Two sit on seams the kernel
design note already has. Two are changes and are named as such: the
standing open, because the note leaves opening a session with no owner in
the loop to a later version; and a second provider, because the relay's
contract has one.

| Ask | Why | Seam it uses |
|---|---|---|
| A second harness kind, a contained **program** run with no model protocol | Code and model stages | The harness kind in the launch manifest |
| A **standing open** for an owner-approved configuration digest | Unattended agent stages (section 5.4) | None; it extends the rule that an open names what authorised it |
| A **second provider** in the relay | Model stages on an OpenAI-provider account | None; it changes the relay's model-connection contract (section 4) |
| The **enrolment interface** of section 4.1, and a way to **provision the service role's credential** | Custody; the orchestrator must authenticate to the kernel without a login | The note has the key handed over on a pipe and leaves open how a caller's credential is provisioned |

The relay's ask-and-report channel, which the kernel design note already
lists as not built, is the kernel's own work and is needed only on the
kernel host.

| Option | For | Against |
|---|---|---|
| **Runs are hosted by the kernel (recommended)** | One gate, one log, one relay, one budget | Four kernel additions |
| The orchestrator uses the containment and relay crates itself, permanently | No kernel changes | A parallel runtime: a second place where effects and budgets are decided |
| Every stage is an agent session | No kernel changes | Fails the principle in section 1 |

### 6.2 Before the kernel exists, and beside the existing application

The kernel is not built yet, and the first adopter has been switched off
for weeks. The owner's direction is to build where the kernel is heading
and not to build twice.

**The orchestrator talks to its host through one narrow seam.** The seam is
four verbs: start a run's container, run one stage in it, stop it and
prove it stopped, and report its state.

- **First host:** built from the crates already in this repository.
  `journal` stores the ledger. `session-harness` gives the gated launch
  under the generated profile, read and execute folders named by the
  caller, bounded output, a time limit and an end that is always proven.
  It was built for tests, and four things it does today must change, as
  slice work (section 10, slices 4 and 6): it always puts a relay and a
  network rule in front of the program; it always gives the program the
  stand-in and the provider's settings; its write folders are fixed; and
  its relay only ever fronts the stub provider.
- **Later host:** the kernel, once it has the program harness kind.

Two limits keep this from being built twice. Both are acceptance criteria
(section 10, slices 4 and 13).

- **The first host runs code and model stages only.** Agent stages wait
  for the kernel, because they need its gate, its approvals and its
  recovery. The first host has no policy gate, no modes and no approvals,
  and must never grow them.
- **The seam is made of the kernel's own shapes.** A stage is launched from
  the same fields the kernel's program harness kind will use. Run-ledger
  records are journal envelopes of the kind the kernel's log holds. The
  relay is enrolled the way the kernel will enrol it (section 4.1). So the
  move to the kernel is a change of host: no data is migrated and nothing
  above the seam is rewritten.

**What the first host does not give, and the kernel will.** It runs no
start-up self-test of containment. It does not quarantine a relay's port
across restarts. Its launch is not checked by the kernel's admission
suites, and no independent judge checks it. It has no daily cap across the
installation (section 4). An orchestrator restart ends a running stage.
Its ledger is not the kernel's log. It is fit for the code and model
stages of pipelines whose code the owner's review gate has accepted, and
it should not be read as kernel containment.

| Option | For | Against |
|---|---|---|
| **Build now on the crates, behind the seam (recommended)** | The first adopter runs without waiting for the kernel; the orchestrator, schemas and tests are the final ones | The first host is glue that the kernel later replaces, and it needs the harness changes above |
| Wait for the kernel | Nothing is ever replaced | Memory maintenance stays off for as long as the kernel takes |
| Build it in the existing application's server | Fastest | Dies with deploys and logins; thrown away under the decision to build a new application on the kernel |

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
server becomes the client, and the interface moves with it. Work items and
the knowledge publication are shared between the two applications already,
and this design depends on neither.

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
    it shows the disclosure consent of section 4 and makes a new revision.
  - *Budget and usage:* the budget for one run; requests and reported
    tokens for the last run, today and the last seven days.
  - *What it may do:* the folders and their modes, the network (none, or
    the relay), the pinned commit, and what changed since the last
    revision.
  - *History:* runs, newest first, each with trigger, result, duration and
    usage; skipped occurrences are listed too, with their reason.
- **Run page.** The stages in order, each with state, attempt count,
  duration, reason code and counts from its receipt, and for a model stage
  the requests sent and usage. A failed stage shows its code and what the
  owner can do about it. Raw output is not shown here (section 8).
- **Needs the owner.** One item for each of these, with the command that
  resolves it: a pipeline paused after repeated failure; a run in
  `waiting`; a credential that is missing, expired or refused; a spent
  budget; a new commit that asks for more authority; the orchestrator not
  running. One item for each pipeline and cause, replaced in place, never
  one for each failed run.

## 8. Observability

**Nothing fails silently.** That is a property to test, not an intention:

- every occurrence has exactly one outcome in the ledger;
- every run reaches a terminal state, or is `waiting` with a reason;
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
| Binding revision | Pipeline, revision, pinned commit, authority digest, account, model, budget, and who approved it or which rule adopted it |
| Pipeline state | Paused or resumed, and by whom: the owner or the failure rule |
| Occurrence | Pipeline, trigger, key, outcome, and the missed count on a catch-up |
| Run | Run ID, pipeline, revision, occurrence, start and end, state and reason |
| Stage attempt | Run, stage, kind, attempt, start and end, state, reason code, exit status, receipt counts, digests of its inputs and outputs |
| Model call | Run, stage, request digest, reply digest, account, model asked for, model that answered, unit, requests, reported tokens, the provider's request ID |
| Orchestrator | Started, with whether the previous stop was clean; hold set and cleared |

**Reasons are closed lists** in the schemas, one list for each place a
reason appears, and a value outside its list is a defect.

| List | Values |
|---|---|
| Why an occurrence was skipped | `overlap` |
| Why a run is waiting | `approval`, `unknown_outcome`, `host_unavailable` |
| Who cancelled a run | `owner` |
| Why a stage failed: any kind | `timeout`, `interrupted` |
| Why a stage failed: code | `exit_nonzero`, `output_limit`, `receipt_invalid` |
| Why a stage failed: model, at enrolment | `unknown_binding`, `authority_changed`, `account_unavailable`, `credential_missing`, `credential_expired` |
| Why a stage failed: model, at a call | `credential_refused`, `model_unavailable`, `model_mismatch`, `budget_run`, `budget_day`, `request_refused`, `provider_error`, `provider_timeout`, `reply_invalid` |
| Why a stage failed: agent | `approval_expired`, `target_busy` |

`budget_day` can occur only on the kernel host.

**Raw output stays local.** A stage's standard output and error are kept,
bounded, in the run's folder for the owner to read on the machine. They are
not events and never enter the interface or a notification, because a stage
may print what it read. Run folders are kept for the last twenty runs of a
pipeline. Ledger records are not deleted; at its storage bound the
orchestrator refuses new runs and tells the owner, as the kernel does.

## 9. Migration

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
- it ends at "committed locally" until pushing is available (section 5.1).

Cut-over: run the pipeline in shadow beside the existing job, with the
model stage against the stub, and compare the deterministic stages'
results. Then enable the model stage with the owner's chosen account and
model, disable the old job, and remove its schedule. The chosen account
needs the relay's second provider (slice 5). Whether to start sooner on an
account of the provider the relay already supports is the owner's choice
in the picker, and needs no change to this design.

**Then, in this order:**

| Candidate | As a pipeline | Waits for |
|---|---|---|
| Scheduled agents that only read and write local files (most of the owner's launchd agents) | One or two code stages | Nothing beyond the first adopter |
| Scheduled agents that call a model | prepare, model, apply | Nothing beyond the first adopter |
| The pinned knowledge-publication adapter | One code stage, triggered by an event | Event triggers |
| Recurring scheduled prompts (for example a brief to one session every weekday morning) | A code stage that checks whether anything changed, then an agent stage delivering one turn | The kernel host |
| Scheduled agents that read mail, calendars or an issue tracker | Code stages with a named network profile | Network profiles for those services |

**Last:** each old schedule is removed as its pipeline takes over. One
supervised orchestrator replaces them all.

**A wake is not a pipeline.** A wake is one input for one existing
session, delivered once: a message from another agent, a pull-request event
for the session that owns the pull request, or a "wake me at three" that an
agent set for itself. Wakes belong to the application, which keeps them in
the session's inbox and delivers each as one turn. A wake has no stages, no
run, no binding and runs no code. The test is this: **if it targets exactly
one existing session, delivers exactly one turn and repeats on no schedule,
it is a wake; otherwise it is a pipeline.** A wake never gains a stage or a
schedule, and anything recurring is a pipeline, so there is one scheduler.

**Rooms are not pipelines.** A room is a conversation between sessions; a
pipeline is a fixed sequence that ends. They meet at two points only: a
trigger can start a room, and an agent stage can post to one. Neither needs
anything from the other's design.

## 10. Implementation slices

Each slice fits one working session and ends with tests that pass in CI
against stubs. No slice makes a live model call in CI.

| # | Slice | Acceptance tests |
|---|---|---|
| 1 | **Schemas**: the definition file, the binding, ledger records, receipts, request and reply files, reason lists (a protected path, so its own pull request) | Valid and invalid fixtures for every schema; an unknown reason code is rejected; a definition asking for an undeclared folder is rejected |
| 2 | **Run state machine and ledger** on the `journal` crate | With the fault-injecting device, stop at every record boundary: after recovery each occurrence has exactly one outcome and each run is terminal, `waiting`, or resumed exactly once |
| 3 | **Triggers**: schedule and manual; overlap, pause, hold, catch-up | With a fake clock: a daylight-saving change; an overlap is skipped; three missed times make one catch-up run; a paused or held pipeline starts nothing and catches up once afterwards; the same manual request ID starts one run |
| 4 | **Code stage on the first host**: clean checkout at the pin, contained run, receipt. Includes the harness changes for a program with no relay, no network rule and no provider settings, and with write folders named by the caller | The environment is empty apart from the run's identifiers; a network attempt fails; a write outside the named folders fails; a hung program is stopped and shown stopped; a stage killed at a random point and started again gives the same final state; after an orchestrator restart the stage's processes are gone and it runs as a new attempt; the host refuses an agent stage and has no approval or mode of any kind |
| 5 | **A second provider in the relay.** A change to the relay's contract, so it has its own review, and it is probably two sessions: first make routes, body policy, credential kind and provider address belong to a provider that is chosen when the relay starts, with Anthropic's behaviour unchanged; then add OpenAI's | Every existing relay test passes unchanged. Against the stub, for the new provider: the allowed request passes; provider-run tools, remote tool servers, URL-fetched sources, unknown fields and duplicate keys are refused; a model not on the list is refused; the credential is sent only in that provider's form |
| 6 | **Enrolment, host side** (section 4.1), against a stub custodian, and the run budget. Includes the harness change for a relay in front of a real provider | The host starts the relay with exactly the custodian's answer: the credential, kind and expiry in the relay's existing enrolment frame with a stand-in the host made, and the model and provider address as start settings; each refusal reason reaches the run as its own code; the request after the budget is spent is refused with no upstream call; a relay started for a second attempt is given only the unspent budget; every budget record names its unit |
| 7 | **Model stage**: the neutral request, one adapter for each provider, schema validation, usage | Against the stub, for each provider: a valid reply is written with usage; an invalid reply, a different answering model, a refused credential and a timeout each fail with their own code; a second attempt sends only the requests that have no reply; no second account or model is ever tried |
| 8 | **Enrolment, custodian side** (in the application's repository): the approval record and the socket | A pipeline with no record, a removed pipeline and a different authority digest are each refused with their own reason; the key appears in no argument, environment, file or log of any process; an expired credential fails before any upstream call |
| 9 | **Commands and events**: enable, approve, pause, resume, hold, run now, cancel; read events from a cursor | Every command is refused without owner authentication; a repeated command ID has one effect; a client that reconnects reads everything since its cursor |
| 10 | **Failure policy and attention**: pause after three failures; one item for each cause | Three failures pause the pipeline and raise one item; no fourth run starts; a success before the third resets the count; resuming clears the item |
| 11 | **First adopter** (in its own repository): the definition, the split, the attempt count; shadow run and cut-over | The shadow run's deterministic results equal the old job's; with the stub model, an accepted batch is committed once across a forced restart |
| 12 | **Interface** (in the application's repository): the section in 7 | Every element is rendered from recorded events alone; the picker shows an unusable account as disabled with its reason |
| 13 | **Kernel host**: the same verbs on the kernel's program harness, with ask-before-forward and the daily cap | The tests of slices 2 to 10 pass unchanged on the second host; a ledger written on the first host is read by the second with no migration; nothing above the seam changed |
| 14 | **Agent stages**: standing open; deliver a turn; `waiting` | An approval left unanswered fails the stage at its expiry; an unknown outcome parks the run; revoking the binding stops the session |
| 15 | **Event triggers and following the merge gate** | The same event ID starts one run; a new commit with the same authority digest is adopted as a new revision and its model stage enrols with no new approval; a commit with a different digest is not adopted, and waits for the owner |

Slices 1 to 4 have no dependency outside this repository. Slices 5 to 8
are the brokered-inference path and can run beside them; slice 8 is the
only one of them outside this repository. One live check of
slice 7, by hand, follows the rule in section 4.

## 11. Decisions for the owner

| # | Question | Options | Recommendation |
|---|---|---|---|
| 1 | Where does a run execute before the kernel exists? | (a) On this repository's crates behind a seam, moving to the kernel later; (b) wait for the kernel; (c) in the existing application's server | **(a)**. Section 6.2. |
| 2 | May the orchestrator open agent sessions unattended? | (a) Yes, by a standing open for an exact approved configuration; (b) no: agent stages only deliver turns to sessions the owner opened; (c) the owner approves each open | **(a)**, built with the kernel host. Section 5.4. |
| 3 | Who makes the model call? | (a) Mitzo, from a neutral request file; (b) domain code, through a per-run endpoint | **(a)**. Section 3. |
| 4 | An agent stage needs an approval and nobody is there. | (a) Wait, show it, fail at the approval's expiry; (b) fail at once; (c) pre-approve | **(a)**. Section 5.3. |
| 5 | How does a pinned commit move? | (a) The owner moves each one; (b) code follows the merge gate and authority follows the owner | **(b)**, after the first adopter runs on (a). Section 5.2. |
| 6 | Until agents have their own GitHub principal, how is a run's work published? | (a) The run ends at "committed locally" and hands off; (b) the run pushes with the owner's token | **(a)**. Never (b). Section 5.1. |
| 7 | Budgets for unattended runs. | (a) A request budget for each run is required, and the daily cap is offered when the first schedule is enabled; (b) budgets optional, as for chats | **(a)**. Section 4. |
| 8 | Repeated failure. | (a) Pause after three consecutive failures, one item to act on; (b) keep trying and report each failure; (c) retry inside the run | **(a)**. Section 2.2. |
| 9 | The existing application's reserved "task run" and "task schedule" slices. | (a) Not built for scheduled work; pipelines replace them, and the library task editor may later become a way to write a definition; (b) build both | **(a)**. Section 6.2. |
| 10 | How does the key reach a run's relay? | (a) The host asks the custodian, which checks its own record of the approval, and hands the key to the relay's pipe; (b) the relay fetches it from the custodian; (c) the custodian starts the relay | **(a)**. The relay's enrolment frame is unchanged; the custodian's side is a new interface with an owner in the application. Section 4.1. |

## 12. Not decided here, and not verified

- **Nothing in this document has been run.** It was written from the
  sources of this repository, the kernel design note, the first adopter's
  code and the existing application's documents.
- **The four kernel asks** in section 6.1 are requests to the kernel
  design note's owner. None is agreed.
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
- **The provider's address for an account** may not be the provider's
  public one. The relay takes one fixed address when it starts; how an
  account states it is part of slice 5.
- **Event sources** are named but not specified. Slice 15 does that.
- **Storage bounds** for the ledger are not sized.
