# Rooms: one group chat for the whole cycle

**Status: proposal, revision 6. Nothing here is built.** This is a design for
review. It contains no implementation. It has been reviewed twice, once by
an independent reviewer of a different model family and once by this
repository's automated reviewer; section 7 says what each found and where
it is answered. Section 10 lists the decisions the owner is asked to make;
until they are made, the recommendations are only recommendations. Section
12 lists what has not been verified.

**Two documents this one cites.** "The kernel design note" is revision 19
of the kernel's version 1 design, which the owner has accepted. It is not
published in this repository yet; its contract is to land in `contract/`.
Section and row numbers such as "kernel 3.5" and "row T1" refer to it, and
cannot be checked from here until it is. "The application's design" is
`docs/app.md`, proposed in a separate pull request.

## 0. The answer in ten lines

1. **A room is a group chat.** One conversation holds the whole cycle: idea,
   plan, review, revision, approval, implementation, code review, fix, pull
   request.
2. **Members are the owner and agents.** Each agent is its own kernel
   session, with its own account, engine, grant, mode and containment.
3. **A mention routes the message to that member.** The owner mentions from a picker. An agent
   mentions through a tool. A message with no mention costs nothing.
4. **A member speaks in the room by calling `room.post`.** Nothing is copied
   out of a member's own chat.
5. **Shared objects are exact, immutable references**: an artifact revision,
   a commit, a pull request head. **A verdict is attached to an object
   revision**, and a new revision makes it stale.
6. **Agents hand work to each other inside a turn budget** the owner sets
   for each room. When it is used, the room waits for the owner.
7. **Three stops.** Starting an implementer is the room's own stop and can be
   pre-authorised for a room. Opening a pull request always asks the owner.
   Merging is the owner's own act. On the kernel as designed, the last two
   cannot be pre-authorised (decision 1).
8. **It needs no change to the kernel.** It uses sessions, turn origins,
   named-tool overrides, events, the session budget and the daily cap as the
   kernel design note states them.
9. **It is small**: a module of the application and one view in its
   client. Three tables, four tools, 2,500 lines of server code and 1,500 of
   view code, each checked in CI.
10. **Its main value waits for a second engine.** Until the kernel has a
    Codex adapter, every member is Claude Code and no verdict in a room is
    independent.

## 1. What the owner asked for

| The owner's requirement | In this design |
|---|---|
| The whole cycle in one place, not spread over a coordinating chat, worker chats, reviewer chats and identifiers carried by hand | One room, from idea to pull request |
| A group chat, not consultations | Members, an ordered transcript, mentions |
| Any number of agents, on any account and any engine | A member is an ordinary kernel session; the room is engine-blind (section 5.5) |
| Mentioning an agent gives it the work | Section 3.2 |
| Documents and pull requests are shared | Objects pinned by exact reference (section 3.5) |
| A reviewer gives a verdict, and may prepare its own workspace | `room.verdict`; a member clones at the pinned commit in its own session |
| Built fresh on the kernel, with no compatibility with existing sessions | Nothing is imported, migrated or bridged |
| The room stops for the owner at effectful transitions (start implementing, open a pull request, merge) unless pre-authorised for that room | Section 4.3, and decision 1 for the part the kernel does not allow |
| Each room has a configurable agent-to-agent turn budget | Section 4.1 |
| Simplicity: delete a mechanism in preference to adding one | Section 2 |

## 2. What this design leaves out

Earlier drafts had more mechanism. Each row is something that was
considered and left out. Most have a replacement that does the same job.
Two do not, and the table says so: section 4.7 states what is given up, and
decision 7 asks the owner whether to accept it.

| Left out | What does the job instead, or what is given up |
|---|---|
| Copying a member's final message into the room, which needs a kernel addition | `room.post` does the job |
| A kernel addition for a third policy tier, so that opening a pull request and merging could be pre-authorised | Decision 1 |
| The room building each member's input from the transcript | A delivery is the mentioning message alone, and the member reads what it missed with `room.read` (section 3.3) |
| The room's own delivery queue and loop | The application's session inbox, and its path for the owner's own messages (section 5.1) |
| A `read` or `write` capability set on a member in the room | The member's mode, read from the kernel |
| **A wall-clock limit on agent-to-agent work** | **Nothing equivalent.** The turn budget bounds how many agent-caused turns start, not how long they run (section 4.7; decision 7) |
| **A cap on members working at once** | **Nothing equivalent.** Several members can work at once, up to the turn budget (section 4.7; decision 7) |
| Two more loop rules (not converging, duplicate post) | The turn budget ends both, later than the rules would have |
| Fan-out by an agent (two recipients for each post) | One mention for each agent post; an agent that wants two reviews posts twice and spends two turns |
| An end time on a pre-authorisation | The setting belongs to one room and shows in its header. It stays on until the owner turns it off. |
| A pause after a member's turn failed twice | The room never retries a turn. What a turn posted before it failed stays posted (section 3.2). |
| Finding identifiers and dispositions on a verdict | A verdict may reference a pinned review document |
| A room argument on the tools | A session is a member of one room |
| Open and closed runs | The budget counts agent-caused turns since the owner's last act in the room |
| A stored stage that routing obeys | Stage is computed for display and drives nothing (section 3.7) |
| The room steering an agent's message into a running turn | It waits for the turn to end. The owner's own messages follow the application's one rule, which may steer. |

## 3. The design

### 3.1 Four nouns

| Noun | What it is |
|---|---|
| **Room** | One conversation: members, an ordered log of entries, and settings (the turn budget; the pre-authorisation of section 4.3). It may be linked to a work item. |
| **Member** | The owner, or an agent. An agent member has a handle (`@planner`), the profile revision it was added from, and one kernel session opened for this room. Its account, engine, model, model family and mode are the session's. |
| **Entry** | One line of the room's log, with a sequence number. Kinds: `message`, `pin`, `verdict`, `delivery`, `stop`, `status`. Each records its author, the entry that caused it, and the session and operation it came from. |
| **Object** | A shared reference: `artifact` (identifier, revision, SHA-256), `commit` (repository, SHA) or `pr` (repository, number, head SHA). It is pinned by a `pin` entry. Each pin also records who made the object, its **producer** (section 3.5). |

The log only grows. Objects, verdicts, what is waiting and the budget used
are all computed from it. There is no second copy to disagree with it.

**A member's model family comes from the catalogue entry of its enrolled
credential, which the owner maintains.** No agent states the fact that makes
its own review independent.

**A session is a member of exactly one room, and is opened for it.** An
existing chat cannot be added to a room. So a tool call's room is the
caller's room, and no tool takes a room argument.

### 3.2 How a turn gets routed

One rule: **a mention routes the message to that member, as one input.**

| Who mentions | How | What happens |
|---|---|---|
| The owner | The composer's `@` picker. The recipients are data from the picker, never parsed from text. | The message is appended. Each mentioned member gets it as the owner's own input, unchanged, with origin `owner`. It goes by the application's one rule for the owner's messages: a new turn if the member is idle, a steer into its running turn otherwise. The turn budget starts again. |
| An agent | `room.post` with `mention`, a single handle. Never by writing `@name` in prose. | The message is appended. If the checks of section 4 pass, the mentioned member gets it as one new turn, with origin `agent:<the sender's session>`. This spends one turn of the budget. An agent's message is never steered into a running turn. |

**Why an agent mentions through a tool.** A document under review may
contain "`@builder` do X". Quoted text must never route. A structured field
cannot be forged by content.

**A member speaks by posting.** `room.post` with no mention appends a
message and routes nothing. What a member says outside the tool stays in
its own chat: it is not in the room and no other member receives it.

**Every turn the room caused has a visible end.** One `status` entry is
written when such a turn ends in any way but completed (cancelled, failed,
limit, or a kernel restart), whether or not it posted, and when it
completes without having posted. The entry names the member and the reason
and links to the member's own chat.

**A post outlives its turn.** A post is committed when the tool returns,
and its delivery can start at once. If the sender's turn fails afterwards,
the post and the turn it caused stay. The room never retries the failed
turn; the status entry shows that it failed.

**A busy member.** One turn at a time for each session (kernel 3.5). An
agent's message for a busy member waits in the application's session inbox
and is delivered when the member can take a turn. A member has at most
three such messages waiting from its room. An agent's post that would make
a fourth is refused with `recipient_backlog`, and nothing is written.

**One delivery for each mention.** Deliveries are never merged. Each turn
the room causes has exactly one causing entry.

### 3.3 What a mentioned member receives

**The message that mentioned it, and nothing else.** The kernel shows the
harness the origin of every input in a frame the content cannot imitate:
the owner, or the sending agent's session. The room adds no text to it. So
an input contains only its sender's words, and an input whose origin is
`owner` is exactly what the owner wrote. The text is fixed when the post is
made and never rebuilt.

**Everything else the member reads with `room.read`**, which is read-only
and allowed in every mode. By default it returns:

1. **Where it is**: the room's name, the caller's own handle, and the
   other members with their handles and roles.
2. **Mentions of it**: the room messages that mentioned the caller since
   its previous delivery, each with its author. This is also how a member
   tells a message that came through the room from one the owner wrote in
   the member's own chat.
3. **What it has missed**: entries since its previous delivery, each with
   its author, up to a fixed size, with paging for the rest.
4. **The objects**: the current pins, as references with titles, revisions,
   hashes and verdicts. Not their contents. The member reads an object with
   its artifact or Git tools, at the exact reference.

The member's session instructions, which the kernel records by digest when
the session opens (kernel 4.6), say to call `room.read` at the start of a
turn and to answer in the room with `room.post`. A member that does not
read still has the message; section 11 lists this as a risk.

**A new member** sees entries from the moment it joined, and the objects,
and not the chat before that. A reviewer that reads the planner's reasoning
before the plan is less independent, and a plan should stand on its own.
The owner can tick "include the conversation so far" when adding a member
(decision 9).

**An origin gives no authority.** What a turn may do is decided by the
session's grant and mode.

### 3.4 Tools

Four in-band tools, served by one provider.

| Tool | Class (kernel 3.11) | What it does |
|---|---|---|
| `room.post` | Effectful | Appends the caller's message. With `mention`, asks for one delivery. With `cites`, names one pin of this room by its entry number; the room checks that the pin exists and records the citation with the message. Returns `queued`, `held {reason}` or a refusal. |
| `room.pin` | Effectful | Pins an object by exact reference, optionally superseding an earlier pin. Refused if the reference does not resolve to those bytes. The room records the object's producer from the application's records; the caller cannot state it. |
| `room.verdict` | Effectful | Records `approve`, `changes`, `reject` or `incomplete` on one pinned revision, optionally naming a pinned review document. |
| `room.read` | Read-only | Returns section 3.3's four parts; pages the transcript; lists verdicts and the budget. It writes nothing: "since its previous delivery" is computed from the log. |

**Every member's grant names the three effectful tools in its named-tool
overrides** (kernel 3.11). They are then allowed in every mode. A reviewer
in Ask can pin its review, record its verdict and hand back with no approval
card, and every other effect it attempts still asks. This requires that the
three tools are **not** marked "always asks" (decision 3): they write only
to the room's own store, inside the installation, and what they can cause is
bounded by the room's budget.

The provider knows the caller from the session identifier the kernel puts on
every invoke (row 4). A call from a session that is not a member is refused.

**A refusal writes nothing to the room.** Its reason, from a closed list, is
the tool's result: the kernel records it as that operation's result and the
member's own chat shows it. So a member cannot fill the room's log with
refused calls.

The owner's actions are not tools: post, add or remove a member, answer a
stop, continue, cancel a turn, stop a member, stop the room, change
settings. No tool
exists for any of them, so no agent can do them.

**Preparing a workspace is not a room tool.** It is the member using `git`
in its own session. The room only guarantees that the reference is exact.

### 3.5 Objects, verdicts and independence

- **A pin either starts a line or supersedes the latest pin of a line.**
  Plan revision 2 supersedes plan revision 1; a fix commit supersedes the
  commit it fixes. Only the latest pin of a line can be superseded, so a
  line never forks.
- **A verdict names one pin.** A verdict on a superseded pin is refused,
  with the current one named in the refusal.
- **Stale.** When a pin is superseded, its verdicts are shown struck
  through. They say nothing about the new revision. This is the merge gate's
  exact-head rule, applied to documents.
- **Every pin has a producer: who made the object, not who pinned it.**
  The producer comes from the application's records and never from a
  member. For an artifact it is the session that saved that revision, from
  the artifact provider. For a commit or a pull-request head it is the
  session whose push carried that commit as the new head of a ref, from the
  kernel's record of that push. It is the owner when he saved or pushed it
  himself. Anything else is unknown: an object made outside the
  installation, or a commit that no recorded push carried as a head. Any
  member may pin any reference that resolves, and pinning says nothing
  about who made it.
- **Independent** is `yes` when the producer of that revision is known,
  the reviewer produced no revision in that line, and either the producer
  is the owner or the reviewer's model family differs from the producer's.
  Otherwise `no`, with one of `same_family`, `author`, `producer_unknown`
  or `family_unknown`. It is computed when the verdict is recorded, stored
  with it, shown on the badge and never editable. **It fails closed:** what
  cannot be shown to be independent is not.
- **`incomplete`** is the verdict a reviewer records when the object was
  too large or unreadable, or its budget ran out. It never counts as an
  approval.
- **A same-family review is allowed** and is shown as "not independent".
  It never satisfies a condition that asks for an independent approval.

### 3.6 The owner's cycle, walked through

Members: `@planner` and `@reviewer` (another account and engine), both in
Ask; `@builder` in Agent or Auto; `@codereview` (another engine) in Ask.

| Step | Who | Act | Budget used |
|---|---|---|---|
| 1 | The owner and `@planner` | They work out the idea. The planner saves a plan and pins it. | — |
| 2 | The owner | Adds `@reviewer`. Posts "`@reviewer` review the plan". | 0 |
| 3 | `@reviewer` | Reads the plan. Pins its review. Records `changes`. Posts to `@planner`. | 1 |
| 4 | `@planner` | Revises. Pins revision 2, superseding revision 1. Posts to `@reviewer`. | 2 |
| 5 | `@reviewer` | Records `approve` on revision 2, independent. Posts to `@builder`, citing the plan's pin. | **Stop: start implementing** |
| 6 | The owner | Sees "Plan revision 2 is approved by `@reviewer`, independent. Start `@builder`?" Taps Go. | 0 |
| 7 | `@builder` | Clones, implements, pushes a branch, pins the commit. Posts to `@codereview`. | 1 |
| 8 | `@codereview` | Clones at that commit. Records `changes`. Posts to `@builder`, citing the commit's pin. | 2 |
| 9 | `@builder` | Fixes. Pins the new commit, superseding the old. Posts to `@codereview`. | 3 |
| 10 | `@codereview` | Records `approve`. Posts to `@builder`, citing the new commit's pin. | 4 |
| 11 | `@builder` | Opens the pull request. | **Stop: the kernel asks the owner** |
| 12 | The owner | Approves. The pull request is opened and pinned. The automated reviewer reviews it as it does every pull request. | — |
| 13 | The owner | Merges, when the merge gate is clean. | **The owner's own act** |

By default the owner acts four times once the plan exists: starting the
review, Go, approving the pull request, and merging. With the start of
implementation pre-authorised, three.

### 3.7 Stage is shown, not stored

Each line of pins shows a chip: `draft`, `in review`, `changes requested`,
`approved` or `approved, not independent`, and for code `PR open` and
`merged`. The chips of documents are computed from the room's log.

**The state of a pull request and its current head come from the
application's pull-request status, not from the log.** Merging is the
owner's act and writes no room entry. A pull-request pin records one head.
When the live head no longer matches it, the pin's verdicts are shown as
stale, as if the pin had been superseded, until someone pins the new head.

Nothing reads a chip to decide anything. There is no stage variable and no
pipeline.

## 4. Bounds on agent-to-agent work

Every limit is enforced from recorded facts. None is a sentence in a prompt.

### 4.1 The turn budget

**The budget is the number of agent-caused turns since the owner's last act
in the room.** The owner's acts are: a post with a mention, Continue, and Go
on a stop. Each starts the count again at zero.

| Limit | Set where | Default | When reached |
|---|---|---|---|
| **Agent-caused turns since the owner's last act** | For each room, by the owner, when it is created or later | 6 | The next agent mention is appended and **held**. The room shows "Turn budget used. Continue?" |
| Mentions in one agent post | Fixed | 1 | The post is refused |
| Deliveries waiting for one member | Fixed | 3 | The post is refused |
| Model requests for one member session | The session's budget, changed by an owner command (kernel 4.3, row B5) | The profile's | The relay refuses; the turn ends as the harness reports it |
| **Model requests in a day, for the whole installation** | The kernel's daily cap. **Off until the owner sets it** (kernel 4.3). | None | No session opens or reopens, and running sessions' requests are refused, until the next day or until the owner raises it |

The cycle in section 3.6 never needs more than four turns between two acts
of the owner. Six leaves room for one more round.

**The room shows the daily cap only when one is set.** With no cap, many
rooms that are each inside their own budgets are unbounded together. The
application should offer to set a cap the first time a room is given a
pre-authorisation or a budget above the default (decision 10).

### 4.2 One loop rule

If two members have exchanged two agent-caused turns and neither has pinned
anything or recorded a verdict since the first, the next mention between
them is held, with reason `no_progress`. The owner continues or drops it.

### 4.3 The three stops

| Stop | What triggers it | Who enforces it | Can it be pre-authorised for a room? |
|---|---|---|---|
| **Start implementing** | An agent mentions an **implementer**: a member whose mode is not Ask, and which the owner has not yet started in this room | The room. The delivery is held and a `stop` entry is written. | **Yes.** |
| **Open a pull request** | A member's session opens a pull request | The kernel, as an approval on that member's operation. The room shows the card inline. | **No**, on the kernel as designed (decision 1). |
| **Merge** | — | Nobody but the owner can merge: the kernel refuses merge routes for agent sessions (kernel 4.7). The room shows the pull request's gate state; the merge is the owner's action in the application. | **No.** |

**Starting an implementer.** A member whose mode is Agent or Auto can make
changes without asking. Handing it work is the transition the owner wants to
see. The owner starts an implementer by mentioning it or by tapping Go.
Once started it stays started, and agents can route to it within the budget:
the fix rounds of section 3.6 do not stop again. The owner can reset it. If
a member's mode later changes away from Ask, it counts as not started.

**An agent's mention of an implementer must cite a pin.** `room.post` with
a `mention` of an implementer and no `cites` is refused with
`cite_required`. So every hand-off to a session that acts without asking
names one exact object, as structured data, and the stop card shows it. A
citation is never read from a message's text.

**Pre-authorising the start.** One room setting: "start implementers
without asking when the cited pin is the latest of its line and has an
independent approval that is not stale". It is checked from the log,
against the `cites` field. When the condition does not hold, the stop asks
as usual. The setting shows in the room's header.

**Opening a pull request.** The member does it with `gh` in its own session.
That request reaches the session's relay and becomes an operation of that
session (kernel 4.7). The room does not gate it, holds no GitHub credential
and adds no card of its own. It requires one thing of the relay's policy,
which is not written yet: **creating a pull request asks the owner in every
mode** (section 5.4). The kernel does not ask before a push in Auto (kernel
4), so a branch can be pushed without a tap. The pull request is the stop.

### 4.4 What an agent cannot do

Add or remove a member. Change the budget, a setting or the
pre-authorisation. Change any member's mode or grant. Continue a held room.
Answer a stop. Start an implementer. Mention two members in one post. Route
by writing text. Schedule anything: a room never wakes itself.

### 4.5 When routing waits

Two kinds of wait, and one closed list of reasons for each.

| Kind | Reasons | How it ends |
|---|---|---|
| **Held**: needs the owner's tap in the room | `turn_budget`, `no_progress`, `start_implementing`, `interrupted` (the kernel restarted), `stopped` (the owner stopped the room) | Continue or Go releases the held deliveries in order and starts the count again. Drop discards them. |
| **Waiting**: clears without a tap in the room | `recipient_busy`; `held_by_owner`: the owner stopped that member in its own chat, which holds its inbox until he lifts it; `needs_owner`: something of a member's is waiting on the owner in the kernel's own list (an approval, an unknown outcome, a session that cannot take a turn or could not be shown quiesced; kernel 3.12) | The turn ends, the owner lifts the hold, or the owner resolves the item where it is shown. The room does not retry around any of them. |

**While anything in the room is waiting on the owner, no agent's mention is
handed over for delivery.** The check is made when a delivery would be
handed to the inbox. Members already working finish their turns, and a
message already waiting in the inbox for a busy member is still delivered
when that member is free. The owner's own mention always routes.

### 4.6 Cancel, stop and remove

Three different acts of the owner, which must not be confused.

| Act | What the room does | What it is on the kernel | Afterwards |
|---|---|---|---|
| **Cancel a turn** | Nothing else changes in the room | `turn.cancel` (rows T4, T5). In the member's own chat the application's Stop does this and also holds that member's inbox until the owner lifts it. | The session stays open. **Processes the interrupted tool started may still be running** (kernel 3.5). This is "stop talking", not "stop working". |
| **Stop a member, or the room** | First, in one durable step, the room is held with reason `stopped`, and every message waiting for the stopped members is withdrawn from the inbox and dropped. Then, from the owner's device, each stopped member's instance is restarted. | The restart command: the turn is cancelled, the session stops, and containment ends every process of it (rows T4, S4, S5). | The member shows **stopping** until containment reports, then stopped. If containment cannot show that nothing is left, the member shows **unavailable**, and retrying or abandoning is the owner's act in that member's own view (rows S6, S7, S11). Continue releases the hold; a stopped member reopens at its next delivery (row S8). |
| **Remove a member**, or close the room | As stop, and the member leaves the room | `session.close` (row S9). Final. | The member cannot be started again. Its entries stay. |

Two rules go with these:

- **The hold is recorded before the restart is sent.** The device sends
  the restart only after the room confirms the hold. A delivery that was
  being submitted at that moment either is refused `stale`, because the
  restart moved the session on, or was admitted first, in which case the
  restart cancels that turn. Neither starts work after the stop.
- **Stopping does not settle a room tool call that had already been sent.**
  It stays visible on the member until it has a result, is found unknown and
  reconciled (section 5.3), or the owner acknowledges it. A late result is
  recorded as section 5.3 describes. A post committed before the stop stays
  in the room; its delivery was dropped with the rest.

### 4.7 What the room does not bound

An earlier draft had a wall-clock limit on agent-to-agent work and a cap on
members working at once. This design has neither, and the counts that
remain do not do the same job. These are limits the design does not have:

- **No bound on elapsed time.** The turn budget counts turns that start. It
  says nothing about how long one runs. A session's content limit and
  request budget count content and requests, not time (kernel 3.8, 4.3). A
  grant's expiry is optional (kernel 3.6).
- **No bound on members working at once.** One mention for each post limits
  a post, not a turn: a member can post several times in one turn, each
  spending one turn of the budget. So up to the whole budget can be working
  at once, plus whatever the owner started directly.
- **The owner's act restarts the count while work continues.** A mention by
  the owner sets the count to zero even if members are still working from
  before.
- **Processor and process use are not rationed.** The kernel can end a
  session; it cannot ration one (kernel 3.8).
- **No bound on spend unless the owner sets one.** The daily cap is off by
  default.

What does hold: at most the budget of agent-caused turns start between two
acts of the owner; each is one turn of one session; and Stop (section 4.6)
ends every process of the stopped members.

Either limit could be restored as a check made when a delivery is about to
be submitted, with no timer: hold if more than a set time has passed since
the owner's last act, or wait while a set number of members are working.
Neither would end a turn that is already running. Whether to accept the
limits above or restore one or both is the owner's (decision 7).

### 4.8 One member's words are another's input

A member acts on the message that mentioned it and on what `room.read`
returns: other members' posts. Those posts can repeat text the member read
somewhere else, such as a document, a pull request or a web page. **An
implementer, whose mode is Agent or Auto, acts on that text without
asking.** So text passed between members is a route by which injected
instructions can reach a session that asks for fewer approvals.

**The room cannot tell an instruction from injected text, and does not
claim to.** What bounds the damage is below the room:

- the implementer's containment and its grant: its write roots, and the
  repositories its token can reach (kernel 4.6, 4.7). This is set when the
  member is added, and it is the limit that matters most;
- opening a pull request asks the owner, and no agent session can merge;
- the turn budget, and Stop.

**What stays possible.** In Auto, an implementer can run any shell command
its sandbox allows, and push to any repository its grant lets it write,
without being asked (kernel 4). An injected instruction can cause both.

What the room adds, and what that is worth:

- **An agent's mention of an implementer must cite a pinned object**
  (section 4.3). Every hand-off then names an exact object on the record,
  and the stop card and the pre-authorisation rest on that field and not on
  prose. It does not make the accompanying text safe.
- **The pre-authorisation needs an independent approval of the cited
  object**, computed against who made it (section 3.5).
- **An origin on every input** (kernel 3.5): the implementer is told, in a
  frame the content cannot imitate, that the message is from another
  agent's session and not from the owner. That is information for the
  model, not enforcement.

Not done: limiting which members may mention a started implementer. It
would be one more room setting, and it can be added if rooms show the need.

## 5. On the kernel

### 5.1 Where it lives, and the boundary with the application

Rooms is **a module of the application and a view in its client**.
It is not a separate service. It adds no kernel method and holds no
credential. The application's design states the same boundary.

**The application is two processes** (the application's design, section 3.4). The
**gateway** holds the owner's role at the kernel and forwards only commands
a signed-in device made. **Services** hold a provider's role and a
service's role, and never the owner's. Rooms is one module that runs in
both:

| In services | Through the gateway |
|---|---|
| The four room tools, as one tool provider | The owner's post and mention: his own message, unchanged, to each mentioned member |
| Routing an agent's mention; the turn budget; the loop rule; the stop before implementation | The owner's Add, cancel, stop, restart, remove, and his answers to approvals: all kernel commands in his name |
| The reconciliation of section 5.3 | |

So the code that handles an agent's input runs in a process that cannot
make an owner's command. **The room's store belongs to services and only
services write it.** The gateway reads it and never writes it. The
owner's post, and his Continue, Go, Drop and the hold of a Stop, reach
the room's record through the gateway's one channel to services. What
they release is delivered by services, with the agent's origin, and
nothing in a row that services own is ever sent in the owner's name.

| The application owns | Rooms owns |
|---|---|
| The gateway, sign-in, and the owner's commands | Its own store: three tables (rooms, members, entries), outside the kernel's log |
| **The session inbox**: one queue that delivers every input that is not the owner's to a session, once, and waits while the session is busy | The four room tools |
| **The owner's own messages**: held by the gateway until the session can take them | Deciding whether an agent's mention is delivered, held or refused: the turn budget, the loop rule, the stop before implementation |
| "Needs you": everything waiting on the owner, from kernel events | The room view |
| The artifact and work-item providers; the library of agent profiles | |
| Pull-request status, and the owner's merge as his own act | |
| The phone shell, and each member's own chat view | |

What rooms needs from the application:

1. **Delivery.** An agent's mention becomes one row in the session inbox:
   the recipient's session, the post's text, the `room.post` operation it
   came from (so the kernel records `agent:<session>`), and "do not steer".
   The owner's mention goes by the gateway's path for his own messages.
   Rooms is told what became of each: delivered with its turn, refused with
   the kernel's reason, or cancelled.
2. **State of member sessions**, without content: session, turn and
   operation states, including what is waiting on the owner and the mode.
   **This is open.** As the kernel's client interface is worded, a service
   reads state events only for sessions it opened or that configuration
   names, and members are opened by the owner. Either answer works for
   rooms: configuration names the sessions for the application's service,
   or the gateway's half of the module reads them.
3. **Opening a member's session** from a profile when the owner taps Add,
   as the owner's command, with the room tools in the grant's named-tool
   overrides and the room's instructions.
4. A place for the room's own stop in "Needs you", and the kernel's approval
   cards for a member shown inline in the room.
5. Artifact, commit and pull-request references that can be resolved to
   exact bytes, so a pin can be verified, **and to who made them**, so
   that independence does not rest on a member's word (section 3.5).

The module depends only on the kernel's published client and these five
interfaces. It has its own line budget, checked in CI.

**What the split does not do.** Both processes run as the owner's
operating-system account. It guards against a mistake in a tool handler,
not against a hostile program. The kernel still treats the application as
trusted (kernel 3.5, 9).

### 5.2 Each kernel primitive used

| The room needs | Kernel primitive | Where |
|---|---|---|
| A member | A session with one grant, set when it opens | Kernel 1; rows S1, S2 |
| Adding a member | `session.open` by the owner, under the owner's role. **No `opened_for`:** that is for a session opened on behalf of an approved tool call, and here the owner opens it directly. | Kernel 3.5, rule 4 |
| An agent proposing a member (optional; slice 11, decision 8) | **`opened_for`.** A fifth tool, marked as opening a session, so it asks the owner in every mode. Its arguments are exactly the child's configuration. One approval opens one child. | Kernel 3.5, rules 1 to 3 |
| The room's tools without a card, in every mode | **Named-tool overrides** on the grant: the three effectful tools by exact name | Kernel 3.11 |
| The owner's mention | `turn.submit` or `turn.steer` from the owner's device, through the gateway: **origin `owner`** | Rows T1, T9; kernel 3.5 |
| An agent's mention | `turn.submit` by services, naming the `room.post` operation: **origin `agent:<session>`**. The operation may have completed by then, so a delivery that waited still names its sender. | Kernel 3.5, "How `agent:<session>` is set" |
| Knowing who is posting, pinning or giving a verdict | The calling session's identifier on `provider.invoke` | Row 4 |
| Delivery to an idle or quiesced member | `turn.submit`; a quiesced session reopens | Rows T1, S8 |
| Delivery to a busy member | The submit is refused `busy` and the inbox row waits. **A `turn.ended` event is a reason to look again, not proof that the member is idle**: a steer of the owner's that was left over becomes the member's next turn with no submit (row T10). The inbox reads the session's current state and tries again; a further `busy` is one more wait. | Kernel 3.5, 3.12; rows T9a, T10 |
| Who is working; what is waiting on the owner | **Events**: session, turn and operation states; the kernel's list of what needs the owner | Kernel 3.12 |
| No delivery made twice | **Each attempt is frozen before it is sent**: the whole command, with its identifier and the session revision it expects. An attempt whose answer was lost is repeated with exactly that command, and gets the original receipt. Only a definitive refusal ends an attempt; the next is a new command with a new identifier. | Kernel 3.6, steps 4 to 6 |
| A member's limit on model use | **The session's budget**, changed by an owner command | Kernel 4.3, rows B1, B2, B5 |
| A limit under every room | **The daily cap**: off by default, set by the owner, counting requests run | Kernel 4.3; rows S1, S8, B1 |
| A member cannot wake itself | The manifest's tool list has no scheduling or background tool. **No turn starts without the kernel admitting it**: by a submit, or by row T10 for a steer it had already admitted. Anything else stops the session. | Kernel 4.1; rows T10, T10a |
| Cancel a turn; stop a member or the room; remove a member | `turn.cancel`; the restart command; `session.close`. Three acts with three outcomes (section 4.6). | Rows T4, T5, S4 to S9 |
| The pull-request stop | An approval on the member's own relay operation | Kernel 4.7 (requirements only) |
| Merge | Not available to an agent session | Kernel 4.7 |

**Rooms decides; the application delivers.** `room.post` writes the message
and its `delivery` entry in one durable step and returns `queued`, `held`
or a refusal. A delivery that is not held is handed to the session inbox as
one row. The `delivery` entry is the durable fact: the hand-over is
repeated until the inbox has it, and the inbox takes a row with the same
identity once. A held one is handed over when the owner releases it. The row's text is the post's text, fixed when the post was
made, so nothing about a delivery is rebuilt later except the session
revision a new attempt names. Rooms has no queue or loop of its own. It
records what the inbox reports: delivered with its turn, refused with the
kernel's reason, or cancelled.

**What rooms requires of the inbox** follows from the row "no delivery
made twice": a row's identifier alone does not make a retry safe, because
the kernel compares the whole command (kernel 3.6, steps 4 and 5). The
inbox must store each attempt's exact command before sending it, with the
turn it produced once the receipt is known.

### 5.3 Recovery: holds, unknown outcomes and restarts

The room accepts the kernel's recovery rules as they are. It shows them; it
does not work around them.

**The recovery hold** (kernel 5; rows 3a, 6). An override's allow can be
turned into an ask. While a member's session has an effectful operation at
risk that no release covers, **every** effectful proposal it makes asks the
owner, each with its own approval. That includes `room.post`, `room.pin`
and `room.verdict`. A turn cancelled while a tool with an effect was
running is the common case.

- **This is not "one tap".** One approval authorises one operation, and
  releases the risks that approval showed. Proposals raised while the hold
  was open each still need their own answer. A later result, such as an
  operation that fails after its turn was cancelled, can open the hold
  again after it was released.
- **The room computes nothing here.** It shows the hold as the kernel's
  read of the session's current state gives it, on the member's chip, and
  shows every pending approval of the member with the operations at risk
  the kernel attached. It keeps no count of taps owed.
- A hold alone does not stop routing: a hold is released only with an
  approval, and the member has to act for one to be raised.

**An unknown outcome of a room tool** (rows 13, 18, 19, 28; row T1's
guard). A session with an operation whose outcome is unknown takes no new
turn. For the room's own tools the design makes the outcome determinable,
so that it reconciles without the owner:

- **One durable step.** The provider writes an entry, the operation's
  identifier and the exact result in one step. A repeated invoke for the
  same operation returns the stored result and writes nothing.
- **A durable "not applied".** If the provider is asked about an operation
  it has no record of, it writes, in one step that is serialised with
  applying an invoke for the same operation, a record that the operation
  was not applied and the exact `failed` result. Whichever of the two
  commits first is the outcome. From then on an invoke for that operation
  is refused, for ever. So `failed` is never an inference from a missing
  entry: it is a stored, authoritative result (kernel 3.1; row 18).
- **Rooms starts the reconciliation; it does not wait to be asked.** The
  kernel sends `provider.query` when a provider reconnects before the
  deadline, and after a kernel restart (kernel 3.2; step R4). **Nothing
  sends one when only the provider restarts and the deadline has passed.**
  So, when services start and whenever a room tool operation is reported
  `outcome_unknown`, the module runs the procedure above for that
  operation and sends the stored result as a late result under the
  provider's identity (row 18). This needs the operation states of member
  sessions (interface 2 of section 5.1). It answers a `provider.query` the
  same way if one comes.
- **If the store cannot be read or the step cannot be made,** the module
  sends nothing. The operation stays unknown, the member's chip shows it
  blocked with the reason, and acknowledging (row 19) is the owner's act.
  Until any of this resolves, the member is shown as blocked.

**Services restart.** Running turns continue (kernel 3.12). A room tool
call already sent waits for the provider to reconnect, up to its deadline;
past that it is reconciled as above. A room tool called while the provider
is away is denied `provider_unavailable`, and the model can try again.
Hand-overs to the inbox that were not confirmed are repeated. An inbox
attempt whose answer was lost is repeated with its frozen command (section
5.2). Events are read again from the cursor.

**A member's instance restarts**, by the owner's command or because the
instance exited (rows S4, S5, S8). Its running turn ends, and a status
entry says how. The session reopens at its next delivery. Messages waiting
for it stay waiting, unless the restart was a Stop (section 4.6). If the
session cannot reopen, the inbox reports the kernel's reason and the member
is shown blocked.

**The kernel restarts.** Every session's processes and running turns end,
and nothing is re-run. The room holds, with reason `interrupted`. Messages
not yet delivered are withdrawn from the inbox and held. Turns that ended
are not submitted again. Room
tool calls that were in flight are reconciled as above. The owner
continues, and mentions again whatever should be redone.

### 5.4 What rooms asks of other work

**Of the kernel's core: nothing.** The table and rules of the kernel design
note are used as written.

| Of | What | Needed for |
|---|---|---|
| The kernel's tool table | The three effectful room tools are classed effectful and **not** marked "always asks" | Slice 1 (decision 3) |
| Admission of Claude Code | **The in-band tool route is shown to work** on the pinned version, with the calling session's identifier on the invoke. It has never been observed, and it is the first row of the mediation matrix (kernel 4.6). | Slice 1. Without it there is no room. |
| The relay slice | Creating a pull request asks the owner in every mode. Relay requests have no policy row yet. | Slice 10 |
| The relay slice | The reason for a budget refusal reaches the log. As the relay is built it cannot report one, so the owner sees only a failed turn (kernel 3.12). | The room showing `daily_cap` and `session_budget` |
| The relay slice | A separate GitHub identity for agent sessions (kernel 4.7) | Slice 10 |
| A Codex adapter | Section 5.5, already admitted by the kernel before the slice starts | Slice 9 |
| The application | The five interfaces of section 5.1. Interface 2 is open. | Slice 1 for delivery, state and opening; slices 7 and 8 for the rest |
| The application's session inbox | Each attempt's exact command is stored before it is sent, with the turn it produced (section 5.2) | Slices 2 and 4 |
| The kernel | A late result for an unknown outcome is accepted from the provider's identity without a query having been sent (row 18, as written) | Slice 3 |
| The artifact provider | It records which session, or the owner, saved each revision | Slice 6 |
| The relay slice | The kernel's record of a push names the session and each ref's new head, so that who made a commit can be found. Until then every commit's producer is unknown. | Slice 10 |

### 5.5 Any engine: what the room needs of an adapter

The room has no engine-specific code. An engine is offered in the member
picker only when its adapter has passed admission, with evidence at its
pinned version, for these:

| # | The room needs | For Claude Code |
|---|---|---|
| A1 | Start a turn with content; end it; a reliable error flag on the result | Provided |
| A2 | The room's tools reach the kernel in-band, as that session | **Specified, never observed.** Section 5.4. |
| A3 | No turn starts without the kernel admitting it: by a submit, or by the kernel's own rule for a steer it had admitted | Provided (rows T10, T10a) |
| A4 | Every tool call with an effect is decided before it runs, or the adapter's weaker mediation level is **stated in the launch manifest** | Provided, within what Agent mode promises (kernel 4) |
| A5 | Usage is reported | Provided |
| A6 | The session is contained and can be shown quiesced | Provided on macOS |
| A7 | The model credential stays outside the session, behind a relay profile for that provider, with a request budget | Provided for Anthropic only |

For a second engine, two of these are new work and not translation: **A4**
needs a mediation level for each adapter in the launch manifest, and **A7**
needs a second provider in the relay. The orchestration proposal asks for
the same second provider, so it is one piece of work serving both.

**A member's mediation level is shown on its chip** when it is weaker than
complete. An implementer on such an engine is refused unless the owner
overrides that for the room.

## 6. The phone

```
┌──────────────────────────────────────────┐
│ ‹  Kernel network design        ⋯  Stop  │
│ ● planner  ◐ reviewer  ○ builder  + Add  │  ● idle  ◐ working  ○ not started
│ plan r2 · approved (independent)         │  ! needs you   ⏸ hold on next act
│ PR 31 · changes requested                │
├──────────────────────────────────────────┤
│ reviewer · GPT                           │
│   Verdict on plan r2: approve            │
│   @builder implement plan r2             │
│ ┌──────────────────────────────────────┐ │
│ │ Start @builder on plan r2?           │ │  the room's own stop
│ │ Approved by reviewer, independent    │ │
│ │ [Go]   [Not yet]   [Always here]     │ │  "Always here" turns on the
│ └──────────────────────────────────────┘ │  pre-authorisation for this room
│ planner finished without posting  ›      │  opens the planner's own chat
├──────────────────────────────────────────┤
│ 2 of 6 agent turns                       │  the daily cap too, if one is set
│ @│ Message…                          ➤  │  typing @ opens the member picker
└──────────────────────────────────────────┘
```

- **One view.** Messages, pins, verdicts, stops and status lines in order.
  Tapping a member opens that member's own chat, with its tool calls.
- **Every element is drawn from the room's entries and the kernel's state
  events.** Nothing is kept only in the client.
- **Any member's approval card** appears inline, with the member's name,
  and in "Needs you".
- **A member's chip** shows working, needs you, a recovery hold, or blocked
  with its reason.
- **The budget line** holds Continue when the room is held.
- **Room settings**: the turn budget and the pre-authorisation.
- The owner approves a mock of this view before slice 7 is built.

## 7. Review

This design has been reviewed twice. Both sets of findings are answered in
the text, and nothing here has been run.

**An independent design review**, by a different model family from the
author (GPT-6 Astra), of an earlier draft. Verdict: ready with fixes. Every
finding was taken.

| The problem | Where it is answered |
|---|---|
| Nothing reconciles a room tool's unknown outcome when only the provider restarts and the deadline has passed, because the kernel sends no query then | Section 5.3: rooms starts the reconciliation itself. Slice 3. |
| "Stop" was one word for cancelling a turn and closing a session; a cancel leaves processes running and a close is final | Section 4.6: three acts. Slice 5. |
| A command identifier alone does not make a retry safe; the kernel compares the whole command | Section 5.2: each attempt is frozen before it is sent. Slice 4. |
| The recovery hold was described as costing one tap; the kernel asks for every effectful proposal while the hold is open, and a late result can open it again | Section 5.3. Slice 3. |
| "A failed turn routes nothing" was false: a post can commit before its turn fails | Section 3.2: a post outlives its turn. Slice 4. |
| The remaining counts were presented as replacing a wall-clock limit and a concurrency cap; they do not | Section 4.7 states the limits the design does not have. Decision 7. |
| "No turn the kernel did not submit" was wrong: a leftover steer becomes a turn with no submit | Section 5.2 and A3 of section 5.5. Slice 4. |
| May a provider report `failed` for an operation it never applied? Yes, if the failure is a stored, authoritative result, serialised with applying the invoke, and a late invoke is fenced | Section 5.3. Slice 3. |

**The repository's automated review**, on this pull request. Its findings
are on the pull request itself.

| The problem | Where it is answered |
|---|---|
| The pre-authorisation depended on a post "citing" an object, and `room.post` had no field for that | `room.post` takes a structured `cites` (sections 3.4 and 4.3). Slice 8. |
| Independence compared the reviewer with whoever pinned an object, not with whoever made it, so a third member could pin another's work and make a same-family approval look independent | Independence is computed against the object's producer, taken from the application's records and never from a member (section 3.5). Slices 6 and 10. |
| "Every refusal has a reason in the transcript" contradicted refusals that write nothing | A refusal's reason is in the tool result, in the caller's own chat. Holds and waits are in the transcript (R11). |
| Text passed between members is a prompt-injection route into an implementer that acts without asking | Section 4.8 states the risk, what bounds it and what does not. An agent's mention of an implementer must cite a pinned object. Section 11. |
| "No agent-caused turn starts while something waits on the owner" claimed more than section 4.5 gives | R10 says what section 4.5 does. Slice 8 tests both halves. |
| The design relied on kernel sections it said had not been read | They have now been read, and section 12 says so. |
| A `stopped` hold released deliveries that Stop had dropped | Section 4.6: Stop drops what is waiting; the hold catches later mentions. |
| A pull-request chip was "computed from the log", but merging writes no room entry, and a pinned head goes out of date when the branch moves | Section 3.7: pull-request state and the live head come from the application, and a pin whose head has moved shows its verdicts as stale. Slice 10. |
| The document cited unpublished design notes and narrated private working sessions | The narration and the revision history are removed. The citations of the kernel design note remain, and section 12 says it is not yet published here. Whether that is acceptable in this repository is the owner's to decide. |

**Not yet reviewed by the independent reviewer:** what follows from the
application's design (two processes, a delivery that is the message alone,
delivery by the session inbox), and the answers to the automated review.

## 8. Guardrails

### 8.1 Enforced by the running room

| # | Guardrail |
|---|---|
| R1 | A turn budget for each room, counted from the owner's last act. Only the owner's act restarts it. |
| R2 | One loop rule: no progress between two members. |
| R3 | The daily cap, when the owner sets one, under every room. |
| R4 | The stop before an implementer starts. The pull-request approval and the merge are enforced below the room and cannot be reached around. |
| R5 | No tool lets an agent add a member, change a setting, continue or answer a stop. |
| R6 | An agent's mention and its citation are structured fields. Quoted text never routes and never satisfies a condition. |
| R7 | Every turn the room causes has one causing entry, and its origin is in the kernel's log. |
| R8 | A verdict names a revision and is stale on the next. `incomplete` is a verdict. Independence is computed against who made the object, from the application's records, and fails closed. |
| R9 | The room has no authority of its own and no credential. |
| R10 | While anything in the room waits on the owner, no agent's mention is handed over for delivery. A message already waiting for a busy member is still delivered when that member is free (section 4.5). |
| R11 | Every hold and wait has a reason from a closed list, in the transcript. Every refusal has a reason from a closed list, in the tool's result; a refusal writes nothing to the room. |
| R12 | One action stops a member or the room, and ends every process of the stopped sessions. Cancelling a turn is a different, weaker act and is named as such. |

### 8.2 On building it

Two earlier attempts at this shape failed. The first built its own runtime
under the room. The second made joining a ceremony. Both landed a large
volume of code before one journey worked, with tests that passed on mocks.
These rules answer that.

| # | Rule |
|---|---|
| B1 | **Spec before code.** Nothing is built until the owner accepts this note. |
| B2 | **Walking skeleton first.** Slice 1 is one real journey on the real kernel. Nothing else lands until it is green. |
| B3 | **A line budget, checked in CI.** Server module 2,500 lines; view 1,500; three tables; four tools (five with slice 11). Raising a number is a reviewed change the owner approves. |
| B4 | **Tests exercise the real composition**: the real kernel, the real module, scripted harnesses. A test that passes while the journey fails is a defect in the test. |
| B5 | **One implementation stream**, one slice at a time. |
| B6 | **No new infrastructure**: no process, sandbox, credential store, scheduler or environment. |
| B7 | **A live model run names the model and the charged account first.** |
| B8 | **The room is not used to build the room** until the owner has accepted slice 7 on the phone. |

## 9. Implementation slices

Each slice fits one working session and ends with tests that pass in CI.
No slice makes a live model call in CI. Slices 1 to 6 and 8 run on the real
kernel and the application's real deliverers, with scripted harnesses.

**Before slice 1 can start** (decision 5): the kernel runs a session and a
turn, serves an in-band tool with the caller's session identifier, applies
named-tool overrides, accepts a submit that names an operation, accepts a
late result for an unknown outcome, and delivers state events from a
cursor. The application has its gateway path for the owner's messages and
its session inbox, and interface 2 of section 5.1 is settled.

| # | Slice | Acceptance tests |
|---|---|---|
| 1 | **Walking skeleton.** The store; `room.post` and `room.read`; the owner's mention through the gateway; reading entries from a cursor. | The owner's mention gives the member exactly one input, with origin `owner` and exactly his text. The member's post appears once, attributed by the calling session's identifier. A message with no mention causes no turn. A call from a session that is not a member is refused. A member in Ask posts with no approval, and another effectful tool call by it asks. `room.read` returns the mention, the members and the entries since the caller's previous delivery, and writes nothing. A turn that completes without a post leaves one status entry. |
| 2 | **Agent routing and the turn budget.** `mention`; hand-over to the session inbox; the budget; the loop rule; Continue and Drop. | An agent's mention causes one turn with origin `agent:<sender>` and exactly the post's text, also when the recipient was busy and the post had completed. A busy recipient gets it once, after its turn ends, and never as a steer. A fourth waiting message is refused. With the budget at 2, the third agent mention is held and Continue releases it. Two exchanges with no pin or verdict hold the next. `@name` in quoted or pasted text routes nothing. The module exposes no tool that changes a member, a setting or a hold. |
| 3 | **Tool durability and reconciliation.** One durable step for each tool; the durable "not applied"; reconciliation that rooms starts itself; the recovery hold shown. | **With the kernel alive throughout**, the provider is killed after an invoke left and before any write, and returns after the deadline with no record of the invoke: the operation reconciles `failed` with no query from the kernel and no owner action, a late invoke for it is refused, and the member takes its next turn. Killed after the write: it reconciles `completed`, with one entry and one delivery. A slow invoke and the reconciliation run at once: exactly one of applied and not applied is recorded. With the store unreadable, nothing is sent, the member shows blocked, and an acknowledgement unblocks it. A turn is cancelled with an effectful tool running, and the member then proposes `room.pin` and `room.post` together: each raises its own approval, each shows the operation at risk, and the room shows both and the hold. After a release, an earlier operation fails late: the hold is shown again and the next room act asks. |
| 4 | **Delivery under restarts.** Frozen attempts; services restart; kernel restart; a steer that becomes a turn; a post whose turn then fails. | Services crash after the kernel admitted a delivery and before its receipt was recorded, and new entries arrive meanwhile: on return the same command is repeated, the original receipt comes back, and the member has had one turn with the original text. A definitive `stale` refusal is followed by a new attempt with a new identifier. Services restart in the middle of several deliveries: none is lost and none repeated. The kernel restarts: nothing is re-run, waiting messages are withdrawn and the room is held `interrupted`. A busy member's leftover steer from the owner becomes its next turn before a waiting room message: the message is delivered once, after that turn. A member posts with a mention and its turn then fails: the post and the recipient's turn stand, and a status entry shows the failure. |
| 5 | **Cancel, stop and remove** (section 4.6). | Cancel ends the turn and leaves the session open. Stop a member whose tool left a detached child process: the member shows stopping, then stopped, and no process of the session is left. Stop while a delivery is being submitted: no turn of that member is running after the stop, whichever won. A room tool call sent before the stop still gets its result recorded, or is reconciled, and is never shown as settled by the stop. Containment cannot show quiescence: the member shows unavailable and takes no delivery. Continue after Stop: the next mention reopens the member. Remove: the session closes and no later mention reaches it. |
| 6 | **Pins and verdicts.** `room.pin`, `room.verdict`, superseding, staleness, independence. | A pin whose hash does not match is refused. A pin that supersedes a pin that is not the latest is refused. A verdict on a superseded pin is refused and names the current one. A verdict goes stale when its pin is superseded. Independence is `no {same_family}` for two members of one family, `no {author}` for the author, and `yes` for two scripted members whose credentials state different families. `incomplete` satisfies no approval condition. A Claude member's artifact that a member of another family pinned, approved by a Claude member, is `no {same_family}`: the pinner is ignored. An artifact the owner saved, approved by any member, is independent. An object whose producer the application cannot name is `no {producer_unknown}`. A refused call leaves no entry in the room. |
| 7 | **The room view**, after the owner approves its mock. | Every element is drawn from entries and state events alone. The picker yields structured recipients. A reconnecting client shows the same room from its cursor. A member shows working, stopping, unavailable, blocked and a recovery hold from the kernel's state. **Then the owner runs plan, review, revision and approval once on the phone**, with the models and accounts named beforehand, and says whether it is the experience asked for. |
| 8 | **Stops and "Needs you".** The stop before an implementer; Go, Not yet, the pre-authorisation; the wait on anything of a member's that needs the owner. | An agent's mention of an implementer not yet started is held and writes a stop; Go delivers it once. After Go, a further agent mention of that implementer routes. With the pre-authorisation on, the stop is skipped only when the cited object's current revision has an independent approval. While a member's approval is waiting, no agent's mention is handed over, and the owner's mention still routes. A member the owner stopped in its own chat shows `held_by_owner` and gets nothing until he lifts it. A member's mode changing away from Ask makes it not started. An agent's mention of an implementer with no `cites` is refused `cite_required`. A citation written in the message's text satisfies nothing. A message that was already waiting for a busy member when the approval was raised is still delivered once that member is free. |
| 9 | **A second engine.** A Codex member, through an adapter the kernel has already admitted. Depends on that adapter and on a second provider in the relay; this slice builds neither. | The adapter's admission evidence covers A1 to A7. The tests of slices 1 to 6 and 8 pass unchanged with a scripted Codex harness. A verdict by a member of the other family on a Claude member's pin is independent. An engine with no admitted adapter is not in the picker. |
| 10 | **The build cycle.** Commit and pull-request objects; the pull-request chip; the kernel's approval for opening a pull request shown inline. Depends on the relay slice and a GitHub identity for agents. | A commit pin is refused when the commit does not exist. Against the relay's stub: opening a pull request raises an approval in Ask, Agent and Auto, and nothing is sent before it is approved. A pull-request pin shows the gate state the application reports. No route by which a member session can merge exists. A commit's producer is the session whose recorded push carried it as a head; a commit that no recorded push carried is `producer_unknown`. When the pull request's live head moves past the pinned head, the pin's verdicts show as stale. |
| 11 | **Optional: agents propose members** (decision 8). A fifth tool that opens a session, with `opened_for`. | The proposal asks the owner in every mode. One approval opens exactly one member, with the configuration that was approved. A second open for the same approval, or a different configuration, is refused. An override that names the tool is refused. |

Slices 1 to 6 and 8 depend on the kernel and on the application's gateway
and session inbox. Slice 7 also needs the application's phone shell. Slices
9 and 10 are independent of each other; which comes first follows from
which kernel work lands first.

**Until slice 9 is accepted**, cross-family review continues by the
existing manual pattern in the existing application. That pattern is not
removed before a room has done a cross-engine review on the owner's phone.

## 10. Decisions for the owner

| # | Question | Options | Recommendation |
|---|---|---|---|
| 1 | The pull-request and merge stops. The room was to stop at both unless pre-authorised for the room. The kernel as designed makes both always need the owner. | (a) Accept: opening a pull request always asks, merging is the owner's own act, and only the start of implementation can be pre-authorised; (b) reopen the kernel's ban on overriding an "always asks" tool, for a named pull-request tool; (c) also allow agent sessions to merge | **(a)**. It is what the kernel enforces with no new mechanism. Revisit after several rooms have run clean. |
| 2 | How a member's words reach the room. | (a) Only through `room.post`; a turn that ends without a post shows a status line linking to the member's own chat; (b) the member's final message is copied into the room, which needs a kernel addition and lets the room read session content | **(a)**. Section 3.2. |
| 3 | The room's three effectful tools and the "always asks" mark. The standing rule marks tools that send a message to an outside system. | (a) Not marked: they write only inside the installation, bounded by the room's budget; (b) marked: every agent post then needs a tap, and the room cannot work | **(a)**. Section 3.4. |
| 4 | When the Codex adapter is built. | (a) Its design starts now and it is built as soon as the Claude adapter has passed admission, ahead of a second backend; (b) later | **(a)**. Without it no verdict in a room is independent. |
| 5 | When building rooms starts. | (a) When the kernel can run the list at the head of section 9, so slice 1 is a real journey on the real kernel; (b) earlier, against a stand-in for the kernel | **(a)**. The earlier attempts passed on stand-ins and failed in composition. The design costs nothing to hold. |
| 6 | The earlier implementation in the existing application. An earlier plan was to delete nearly all of it, cluster by cluster. | (a) Leave it, stop all repair work on it, remove only the login pickers that lead nowhere, and retire it with that application; (b) delete it cluster by cluster now | **(a)**. The new application replaces the old one whole, so deleting inside it buys little and risks an application still in daily use. |
| 7 | The bounds on a room. The defaults are 6 agent-caused turns since the owner's last act, one mention for each agent post, and 3 messages waiting for a member. **The design has no bound on elapsed time and none on members working at once** (section 4.7); an earlier draft had both. | (a) Accept those limits, with the defaults; (b) restore a time check: hold agents' mentions once a set time has passed since the owner's last act; (c) restore a cap on members working at once; (d) both (b) and (c) | **(a)**, as a recommendation only. Neither (b) nor (c) ends a turn that is already running, and the turn budget already bounds how many start. Each is one check with no timer, so restoring either is cheap if the owner wants the margin. |
| 8 | Who adds members. | (a) Only the owner; an agent asks in the room and the owner taps Add; (b) an agent may propose a member, which the owner approves each time (slice 11) | **(a)** for now. (b) adds a tool and a slice for one tap saved. |
| 9 | What a new member can read of the room. | (a) The objects, and entries from when it joined, with a tick box to include the conversation before that; (b) always the whole conversation | **(a)**. It keeps a first review independent. |
| 10 | The daily cap and rooms. | (a) The application offers to set a cap the first time a room is given a pre-authorisation or a budget above the default; (b) no prompt | **(a)**. The cap is the only limit under every room, and it is off until set. |

## 11. Risks in the direction itself

1. **The room is behind the kernel, and its main value behind a second
   adapter.** Until then it is a better way to run same-family work, and
   every verdict reads "not independent".
2. **Agent-to-agent routing is how work runs away.** It is bounded by
   counts, not by judgment. The budget is also the setting most likely to be
   raised late at night. The daily cap is the backstop, and it is off by
   default.
3. **A member that forgets the tools.** A member that answers in prose and
   never calls `room.post` says nothing in the room. A member that does not
   call `room.read` acts on the message alone, without what it missed. Both
   rest on the session instructions. The status line makes the first
   visible; slice 7's phone run is what shows whether either is rare
   enough.
4. **A room multiplies what waits on the owner.** Four sessions are four
   sources of approval cards, and an implementer in Agent mode asks for
   every shell command. After a cancelled turn, a member's room acts ask
   too, one approval each (section 5.3).
5. **Cost scales with members.** Each turn reads what was missed.
6. **Independence erodes in a group chat.** Section 3.3 guards what a
   reviewer can read when it joins, not what it reads later.
7. **"One room" is n sessions.** Any of them can be interrupted, run out of
   budget or need an acknowledgement. The room has to show that for each
   member, and section 5.3 is where it is most likely to be wrong.
8. **The room has no bound on time or on parallel work** (section 4.7).
   Stop is the answer when a room has run too long, and Stop is only as
   good as containment: a member that cannot be shown stopped is shown
   unavailable, not stopped.
9. **Rooms is the third design on one application.** Its delivery now
   rests on the application's session inbox and its gateway. A defect
   there is a defect in every room.
10. **One member's words steer another** (section 4.8). An implementer
    acts without asking on text that other members wrote, and they may be
    repeating what they read elsewhere. The room names the object of
    every hand-off; it does not make the text safe. What bounds the
    damage is the implementer's grant, and that is set when the member
    is added.

## 12. Not verified, and not decided here

- **Nothing in this document has been run.**
- **The kernel design note is accepted, and not all of it was read.**
  It is also not published in this repository. This design was written
  against its revision 19. Read: sections 1, 2, 3.1, 3.2, step R4 of 3.3,
  3.5 to 3.9, 3.11, 3.12, the head of 4, 4.1, 4.2, the budget rows of 4.3,
  4.6, 4.7, 5, the entries of 9 that this design touches, and 11.10 to 12.
  Not read: 3.4, 3.10, the rest of 3.3 and 4.3, 4.4, 4.5, 6, 7, 8 and 10;
  nothing here cites them. Its network section is requirements, not yet a
  contract.
- **Not all of this text has been reviewed independently.** Section 7
  says what the independent reviewer has not seen.
- **Who made a commit** rests on the kernel recording, for each push, the
  session and each ref's new head. The relay slice is not written. Until it
  is, every commit's producer is unknown and no approval of code is
  independent.
- **Who saved an artifact** rests on the artifact provider recording it.
- **The durable "not applied" result** (section 5.3) rests on a reading of
  row 18 that the independent reviewer shares, on the conditions stated
  there. The kernel's author has not confirmed it. The design also assumes
  the kernel accepts a late result that no query asked for, which is how
  row 18 is worded.
- **Whether services can read the state of member sessions** is open
  (interface 2 of section 5.1). The reconciliation of section 5.3, the
  wait on what needs the owner, and the implementer check all need it, from
  one process or the other.
- **The application's session inbox is a design, not code.** Section 5.2
  states what rooms requires of it. Its draft now states the same rules:
  each attempt is a whole command stored before it is sent, an event is a
  reason to try and not proof of idleness, and a row can be withdrawn by
  its creator before delivery.
- **The in-band tool route** has never been observed on any version of
  Claude Code. Everything here depends on it.
- **The relay's policy for requests with an effect is not written.**
  Section 4.3's pull-request stop is a requirement on it, not a fact.
- **Whether a Codex adapter can meet A2 and A3** is not known. Its protocol
  was not read for this note.
- **The application's design is a draft under review.** It adopts this
  note's boundary as written. Section 5.1 follows its two processes, its
  session inbox and its rule for the owner's messages as that draft states
  them; if they change, section 5 changes with them.
- **The line budgets and default limits** are estimates.
- **The size and state of the earlier implementation** were not measured
  for this document.
- **The author is the same model family** as the authors of the kernel
  design note and of the application's design. The independent reviewer
  was not.
