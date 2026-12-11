# Rooms: one group chat for the whole cycle

**Status: proposal, revision 11. Nothing here is built.** This is a design for
review. It contains no implementation. It has been reviewed in four
passes and a closing check by an independent reviewer of a different model
family, which ended with nothing outstanding, and by this repository's
automated reviewer. Section 7 says what each found and where it is
answered. **The answers to the automated reviewer's last four findings have
not been read by any reviewer.** Section 10 lists the decisions the owner is asked to make;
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
   for each room. When it is used, the room waits for the owner. Every room
   rule is decided when a message is dispatched, not when it is posted.
7. **Three stops.** Starting an implementer is the room's own stop. Only
   the owner opens it: by his tap, or by a switch he sets for that room. No
   agent's approval does. Opening a pull request is to ask the owner in
   every mode: that is a required property of the kernel's relay slice,
   which is not written, and nothing enforces it today. Merging is the
   owner's own act. On the kernel as designed, the last two cannot be
   pre-authorised (decision 1).
8. **It needs no change to the kernel.** It uses sessions, turn origins,
   named-tool overrides, events, the session budget and the daily cap as the
   kernel design note states them.
9. **It is small**: a module of the application and one view in its
   client. Three tables, four tools, 2,500 lines of server code and 1,500 of
   view code, each checked in CI.
10. **Review by another engine waits for a second engine, and independence
    is not claimed at all.** Until the kernel has a Codex adapter, every
    member is Claude Code. Even then, version 1 shows which engine reviewed
    what and who published it. It has no record of who made an object, so
    it never calls a review independent.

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
| Starting an implementer without asking when an agent's approval is independent | The owner's tap, or his switch for that room (section 4.3). Version 1 cannot establish that an approval is independent (section 3.5). |
| A computed claim that a review is independent | A verdict shows the reviewer's engine and the publishers' engines as facts, and is never recorded as independent (section 3.5) |
| An end time on the owner's switch for starting implementers | The switch belongs to one room and shows in its header. It stays on until the owner turns it off. |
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
| **Room** | One conversation: members, an ordered log of entries, and settings (the turn budget; the owner's switch of section 4.3). It may be linked to a work item. |
| **Member** | The owner, or an agent. An agent member has a handle (`@planner`), the profile revision it was added from, and one kernel session opened for this room. Its account, engine, model, model family and mode are the session's. |
| **Entry** | One line of the room's log, with a sequence number. Kinds: `message`, `pin`, `verdict`, `delivery`, `stop`, `status`. Each records its author, the entry that caused it, and the session and operation it came from. |
| **Object** | A shared reference: `artifact` (identifier, revision, SHA-256), `commit` (repository, SHA) or `pr` (repository, number, head SHA). It is pinned by a `pin` entry. Each pin also records the object's **publishers** (section 3.5). |

The log only grows. Objects, verdicts, what is waiting and the budget used
are all computed from it. There is no second copy to disagree with it.

**A member's model family comes from the catalogue entry of its enrolled
credential, which the owner maintains.** No agent states its own engine or
model family.

**A session is a member of exactly one room, and is opened for it.** An
existing chat cannot be added to a room. So a tool call's room is the
caller's room, and no tool takes a room argument.

### 3.2 How a message gets routed

One rule: **a mention routes the message to that member, as one input.**

| Who mentions | How | What happens |
|---|---|---|
| The owner | The composer's `@` picker. The recipients are data from the picker, never parsed from text. | The message is recorded in the room, and each mentioned member gets it as the owner's own input, unchanged, with origin `owner`. It goes by the application's one rule for the owner's messages: a new turn if the member is idle, a steer into its running turn otherwise. The turn budget starts again when the room records the post. |
| An agent | `room.post` with `mention`, a single handle. Never by writing `@name` in prose. | The message is recorded and a delivery is created. The delivery is dispatched only if the dispatch check of section 4.5 passes at that moment. It then becomes one new turn for the member, with origin `agent:<the sender's session>`. An agent's message is never steered into a running turn. |

**Why an agent mentions through a tool.** A document under review may
contain "`@builder` do X". Quoted text must never route. A structured field
cannot be forged by content.

**A member speaks by posting.** `room.post` with no mention appends a
message and routes nothing. What a member says outside the tool stays in
its own chat: it is not in the room and no other member receives it.

**`room.post` answers that the message was recorded, not that it will be
delivered.** What becomes of a delivery is in the room's log and in
`room.read`: waiting, dispatched, delivered, held, refused by the kernel, or
dropped, each with its reason.

**Every turn that a delivery started has a visible end.** One `status`
entry is written when such a turn ends in any way but completed (cancelled,
failed, limit, or a kernel restart), whether or not it posted, and when it
completes without having posted. The entry names the member and the reason
and links to the member's own chat.

**A post outlives its turn.** A post is committed when the tool returns,
and its delivery can be dispatched at once. If the sender's turn fails
afterwards, the post and the turn it caused stay. The room never retries
the failed turn; the status entry shows that it failed.

**A busy member.** One turn at a time for each session (kernel 3.5). An
agent's message for a busy member waits in the application's session inbox
and is dispatched when the member can take a turn. A member has at most
three such messages waiting from its room. An agent's post that would make
a fourth is refused with `recipient_backlog`, and nothing is written.

**One delivery, one turn, for an agent's mention.** Deliveries are never
merged. Each turn that an agent's mention causes has exactly one causing
entry.

**The owner's post has one identity and two effects.** The device gives the
post one identifier. The gateway stores the post, with its text and the
members it mentions, before it does anything else. It then carries out two
effects, each safe to repeat, and repeats each until it has an answer:

- the room records the post, once for that identifier;
- each mentioned member is sent the message by the gateway's path for the
  owner's messages, as a command frozen before it is sent.

A crash between the two, in either order, ends with the post in the room
once and the message with each member once.

**The room shows what became of the owner's message for each member**, from
the kernel's records (kernel 3.5): waiting, sent as a turn, written as a
steer, taken into the running turn, became the next turn, not delivered,
discarded, or delivery unknown. A post that reached one of two members says
so.

- A steer joins the turn that is running. So one turn can take several of
  the owner's inputs, and the rule "one delivery, one turn" is for agents'
  mentions only.
- A steer the kernel records as not delivered is sent as the next turn:
  the kernel is certain it was not read.
- **A steer that was discarded, or whose delivery is unknown, is never
  sent again by itself.** The owner decides.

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
| `room.post` | Effectful | Appends the caller's message. With `mention`, creates one delivery. With `cites`, names one pin of this room by its entry number; the room checks that the pin exists and records the citation with the message. Returns that the message was recorded, or a refusal. It does not say whether the delivery will be dispatched (section 4.5). |
| `room.pin` | Effectful | Pins an object by exact reference, optionally superseding an earlier pin. Refused if the reference does not resolve to those bytes. The room records the object's publishers from the application's records; the caller cannot state them. |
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

### 3.5 Objects, verdicts and who reviewed what

- **A pin either starts a line or supersedes the latest pin of a line.**
  Plan revision 2 supersedes plan revision 1; a fix commit supersedes the
  commit it fixes. Only the latest pin of a line can be superseded, so a
  line never forks.
- **A verdict names one pin.** A verdict on a superseded pin is refused,
  with the current one named in the refusal.
- **A reviewer's latest verdict on a pin is the one that counts.** A
  reviewer can record another verdict on the same pin, and it replaces the
  earlier one, which stays in the log and is shown as replaced. A pin is
  **approved** when at least one reviewer's latest verdict on it is
  `approve` and no reviewer's latest verdict on it is `reject`, `changes`
  or `incomplete`.
- **Stale.** When a pin is superseded, its verdicts are shown struck
  through. They say nothing about the new revision. This is the merge gate's
  exact-head rule, applied to documents.
- **`incomplete`** is the verdict a reviewer records when the object was
  too large or unreadable, or its budget ran out. It never counts as an
  approval.

**What the room records about an object is who published it.** For each
revision, its **publishers**: every session, and the owner, that the
application has recorded saving that artifact revision or pushing that
commit. The record comes from the application and never from a member, and
pinning adds nothing to it: any member may pin any reference that resolves.
The set only grows. A second session pushing the same commit, or the owner
publishing it again, adds a publisher and removes none.

**A publisher is not a producer, and version 1 has no record of who
produced anything.**

- A push proves which session pushed. A session can push a commit that
  another session made and it imported, and it is then that commit's first
  publisher.
- A save proves which session saved. A session can save text that another
  member wrote.
- Being first proves nothing more. A record that an object first entered
  through one session is still a record of publication.

Only a trusted record made when an object is created could name its
producer, and nothing in version 1 makes one.

**So no verdict is recorded as independent in version 1.** A verdict
stores, and its badge shows, two facts and one conclusion:

- the reviewer's model family, and the publishers of that line with
  theirs;
- `independent`: `no {reviewer_is_publisher}` when the reviewer is a
  recorded publisher of that line; `no {same_family}` when it has the same
  model family as a recorded publisher of that line; and otherwise
  **`unknown`**. Never `yes`. A different family from every publisher is
  shown as exactly that, and is not called independence.

Nothing in the room decides anything from this field, and no gate depends
on either label (section 4.3). It is
there so that the owner can see which engine reviewed what, which is the
part of "a different account and a different engine" that can be shown.

### 3.6 The owner's cycle, walked through

Members: `@planner` and `@reviewer` (another account and engine), both in
Ask; `@builder` in Agent or Auto; `@codereview` (another engine) in Ask.

| Step | Who | Act | Budget used |
|---|---|---|---|
| 1 | The owner and `@planner` | They work out the idea. The planner saves a plan and pins it. | — |
| 2 | The owner | Adds `@reviewer`. Posts "`@reviewer` review the plan". | 0 |
| 3 | `@reviewer` | Reads the plan. Pins its review. Records `changes`. Posts to `@planner`. | 1 |
| 4 | `@planner` | Revises. Pins revision 2, superseding revision 1. Posts to `@reviewer`. | 2 |
| 5 | `@reviewer` | Records `approve` on revision 2. Posts to `@builder`, citing the plan's pin. | **Stop: start implementing** |
| 6 | The owner | Sees "Plan revision 2 is approved by `@reviewer`, another engine than its publisher. Start `@builder`?" Taps Go. | 1: Go starts a new window, and the message it releases takes the first slot |
| 7 | `@builder` | Clones, implements, pushes a branch, pins the commit. Posts to `@codereview`. | 2 |
| 8 | `@codereview` | Clones at that commit. Records `changes`. Posts to `@builder`, citing the commit's pin. | 3 |
| 9 | `@builder` | Fixes. Pins the new commit, superseding the old. Posts to `@codereview`. | 4 |
| 10 | `@codereview` | Records `approve`. Posts to `@builder`, citing the new commit's pin. | 5 |
| 11 | `@builder` | Opens the pull request. | **Stop: the kernel asks the owner** |
| 12 | The owner | Approves. The pull request is opened and pinned. The automated reviewer reviews it as it does every pull request. | — |
| 13 | The owner | Merges, when the merge gate is clean. | **The owner's own act** |

By default the owner acts four times once the plan exists: starting the
review, Go, approving the pull request, and merging. With the room's
switch for starting implementers on, three.

### 3.7 Stage is shown, not stored

Each line of pins shows a chip: `draft`, `in review`, `changes requested`,
`approved`, and for code `PR open` and `merged`. The chips of documents are computed from the room's log.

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

**The budget is the number of agents' deliveries dispatched since the
owner's last act in the room.** The owner's acts are: a post with a
mention, Continue, and Go on a stop. Each starts a new **window** with a
count of zero, when the room records it.

**A slot is taken at dispatch, not when the post is made**, and it belongs
to the window it was taken in. The dispatch check (section 4.5) takes one
slot in the same durable step that freezes a new attempt's command. So two
deliveries that wait for one remaining slot cannot both be sent.

- **One attempt, one slot, however often it is recovered.** Recovering an
  attempt whose answer was lost repeats the same frozen command and reuses
  the slot it already holds. It takes no second slot and cannot be blocked
  by its own.
- **A new attempt takes a slot.** After the kernel refuses an attempt
  definitively, no turn started. Its slot is released, once, and the next
  attempt for that delivery takes one again.
- **A release counts only in the window the slot was taken in.** If the
  owner has acted since, the release changes nothing in the new window.
- **An attempt that was handed to the kernel and has no answer, or that was
  admitted, keeps its slot**, also when its delivery is dropped afterwards.
  It may have started a turn. Only an attempt that was withdrawn before it
  was handed over gives its slot back.
- **The owner's act does not recall anything.** Work dispatched in an
  earlier window may still start, or still be running, after it. It is not
  counted in the new window.

| Limit | Set where | Default | When reached |
|---|---|---|---|
| **Agents' deliveries dispatched in the current window** | For each room, by the owner, when it is created or later | 8 | The next delivery is not dispatched and the room is **held**. The room shows "Turn budget used. Continue?" |
| Mentions in one agent post | Fixed | 1 | The post is refused |
| Deliveries waiting for one member | Fixed | 3 | The post is refused |
| Model requests for one member session | The session's budget, changed by an owner command (kernel 4.3, row B5) | The profile's | The relay refuses; the turn ends as the harness reports it |
| **Model requests in a day, for the whole installation** | The kernel's daily cap. **Off until the owner sets it** (kernel 4.3). | None | No session opens or reopens, and running sessions' requests are refused, until the next day or until the owner raises it |

The cycle in section 3.6 needs five dispatches in its longest window, from
Go to the pull request. One more round of review and fix adds two. The
default of eight covers that, with one to spare.

**The room shows the daily cap only when one is set.** With no cap, many
rooms that are each inside their own budgets are unbounded together. The
application should offer to set a cap the first time a room's switch for
starting implementers is turned on, or its budget is raised above the
default (decision 10).

### 4.2 One loop rule

If, **in the current window**, two members have exchanged two agent-caused
turns and neither has pinned anything or recorded a verdict since the
first, the next delivery between them is not dispatched and the room is
held, with reason `no_progress`. The owner continues or drops it.

**The exchanges are counted like the budget: since the owner's last act**
(section 4.1). Continue starts a new window, so the count starts again and
the held delivery is dispatched. The rule can hold the room again only
after two more exchanges with no pin and no verdict in that new window.

### 4.3 The three stops

| Stop | What triggers it | Who enforces it | Can it be pre-authorised for a room? |
|---|---|---|---|
| **Start implementing** | An agent's delivery is about to be dispatched to an **implementer**: a member whose mode is not Ask at that moment, and which has not yet been started in this room | The room, in the dispatch check. The room is held and a `stop` entry is written. | **Yes**, by the owner's own switch for that room. Not by anything an agent does. |
| **Open a pull request** | A member's session opens a pull request | **Not enforced by anything that exists today.** It is a required property of the kernel's relay slice, which is not written: the kernel's policy table has no row for relay requests yet (kernel 3.11). When it has, the room shows that approval inline. | **No**, on the kernel as designed (decision 1). |
| **Merge** | — | Nobody but the owner can merge: the kernel's design refuses merge routes for agent sessions (kernel 4.7). The room shows the pull request's gate state; the merge is the owner's action in the application. | **No.** |

**Starting an implementer.** A member whose mode is Agent or Auto can make
changes without asking. Handing it work is the transition the owner wants to
see. An implementer is started when the owner mentions it, when he taps Go,
or when the room's switch below is on. Once started it stays started, and
agents can route to it within the budget: the fix rounds of section 3.6 do
not stop again. The owner can reset it. If a member's mode later changes
away from Ask, it counts as not started.

**The mode that counts is the mode at dispatch.** A member that was in Ask
when it was mentioned, and that the owner switches to Auto while the
message waits, is an implementer that has not been started when the message
comes to be dispatched. The stop applies then. Section 4.5 says what this
does not cover.

**An agent's delivery to an implementer must cite a pin.** `room.post` with
a `mention` of a member that is an implementer at that moment, and no
`cites`, is refused with `cite_required`. A delivery with no citation whose
recipient has become an implementer by the time it is dispatched is
dropped with the same reason. So every hand-off to a session that acts
without asking names one exact object, as structured data, and the stop
card shows it with its state: approved or not by section 3.5's rule, who
reviewed it and with which engine, who published it, and whether the pin
has been superseded or its pull-request head has moved. A citation is never
read from a message's text.

**Pre-authorising the start is the owner's switch, and has no condition.**
One room setting, off by default: "agents may start implementers in this
room". It is the owner's standing approval for that room, it shows in the
room's header, and he can turn it off at any time. Whether it is built at
all is decision 1.

**It is broader than the rule it replaces, and the control has to say
so.**

- With it on, **any agent in the room can start any implementer in it**,
  by mentioning it and citing a pin. Nothing has to have been reviewed. The
  cited object can have been rejected.
- Turning it off stops further starts. **It does not reset implementers
  that were already started**: they stay started until the owner resets
  them.
- With it off, the room behaves as if the switch did not exist: one Go for
  each implementer.

**No approval by an agent opens this stop.** An earlier draft started an
implementer without asking when the cited object had an independent
approval. Version 1 cannot establish that an approval is independent
(section 3.5): the records it has show who published an object, not who
made it. A gate that rests on them could be opened by one agent importing
another's work. So for documents and for code alike, the only things that
start an implementer are the owner's tap and the owner's switch. Whether to
keep the switch is decision 1.

**Opening a pull request.** The member does it with `gh` in its own session.
That request reaches the session's relay and is to become an operation of
that session (kernel 4.7). The room does not gate it, holds no GitHub
credential and adds no card of its own. It requires one thing of the
relay's policy: **creating a pull request asks the owner in every mode**
(section 5.4). Until the relay slice provides that, this stop does not
exist. The kernel does not ask before a push in Auto (kernel 4), so a
branch can be pushed without a tap. The pull request is the stop.

### 4.4 What an agent cannot do

Add or remove a member. Change the budget, a setting or the
owner's switch for starting implementers. Change any member's mode or grant.
Continue a held room.
Answer a stop. Start an implementer. Mention two members in one post. Route
by writing text. Schedule anything: a room never wakes itself.

### 4.5 The dispatch check, holds and waits

**Every room rule is decided when a delivery is dispatched, not when the
post is made.** Between the two, a member's mode can change, the budget can
be used and the owner can stop the room. So the check is made for every
attempt, **in the same durable step in which the session inbox freezes that
attempt's command**. Both are in the services' store. If the check does not
pass, no command is frozen and none is sent.

The check, in order, against the state at that moment:

| # | The check | If it fails |
|---|---|---|
| 1 | The delivery has not been dropped; the sender and the recipient are still members; the room is open | The delivery is dropped. Final. |
| 2 | The room is not held | The delivery waits for the owner's tap |
| 3 | Nothing in the room is blocking on the owner (below) | It waits, `needs_owner` |
| 4 | If the recipient is an implementer now, the delivery cites a pin | Dropped, `cite_required` |
| 5 | If the recipient is an implementer now and its engine's mediation is weaker than complete, the owner has allowed that for this room (section 5.5) | Dropped, `weak_mediation` |
| 6 | If the recipient is an implementer that has not been started, the room's switch is on (section 4.3) | The room is held, `start_implementing`, and a `stop` entry is written |
| 7 | The loop rule (section 4.2) | The room is held, `no_progress` |
| 8 | A budget slot is free in the current window (section 4.1) | The room is held, `turn_budget` |

When all eight pass, the slot is taken and the attempt is frozen, in that
one step.

**An attempt goes through four states, and they are kept apart.**

| State | What it means | What can happen to it |
|---|---|---|
| **Frozen** | The check passed and the command is stored. It has not been given to the connection to the kernel. | It can be **withdrawn**, and then it is never sent |
| **Handed over** | Recorded, in a durable step of its own, immediately before the command is written to the connection. That step reads the delivery and the room again: if the delivery has been dropped or the room is held, the attempt is withdrawn instead and nothing is written. | From here it cannot be withdrawn. It may reach the kernel. |
| **Answered** | The kernel admitted it, with the turn it started, or refused it, with its reason | A refusal ends the attempt. A later attempt is a new one. |
| **Unknown** | Handed over, and no answer | It may have been admitted, or may still be. Section 4.6 says how it is settled. |

Withdrawing a frozen attempt and handing one over are steps in the same
store, so one comes first. An attempt whose hand-over was recorded and
whose write may or may not have happened is unknown, never withdrawn.

**Two ways of asking the check.**

- **A new attempt**: the first for a delivery, or the next after a
  definitive refusal. All eight checks. It takes a slot.
- **Recovering an attempt** that was handed over and has no answer. Checks
  1 to 7 run again, against the state now. Check 8 does not: the attempt
  keeps the slot it holds. If they pass, the same frozen command is handed
  over again, exactly. If they do not, nothing is sent and the attempt
  stays unknown.

**What `room.post` checks at once, and what that is worth.** That the
caller is a member; that there is at most one mention and it names a
member; that `cites` names a pin of this room; that the recipient has fewer
than three messages waiting; and that a mention of a member who is an
implementer at that moment has a citation. These are snapshots, made so
that the caller learns of a mistake at once. None of them decides delivery.

**The dispatch check narrows a window; it does not close it.** It reads the
recipient's mode, and the list of what is blocking, as the application last
recorded them. A change after the check and before the kernel admits the
command is not caught. In particular: the owner switches a member from Ask
to Auto in that instant, and the delivery is admitted to an implementer
that was never started. The kernel does not refuse it, because a mode
change does not move the session revision the command names (kernel 2).
Closing this needs the kernel to refuse a command when the mode it was
decided under has changed, which this design does not ask for.

Two kinds of wait, and one closed list of reasons for each.

| Kind | Reasons | How it ends |
|---|---|---|
| **Held**: the whole room, until the owner's tap in the room | `turn_budget`, `no_progress`, `start_implementing`, `interrupted` (the kernel restarted), `stopped` (the owner stopped a member or the room) | Continue or Go lifts the hold and starts a new window; waiting deliveries then go through the check in order. Drop discards them. |
| **Waiting**: clears without a tap in the room | `recipient_busy`; `held_by_owner`: the owner stopped that member in its own chat, which holds its inbox until he lifts it; `needs_owner` | The turn ends, the owner lifts the hold, or the owner resolves what is blocking where it is shown. The room does not route around any of them. |

**What blocks on the owner**, exactly four things:

- an approval that is pending and has not expired, on any member's
  operation;
- an operation of any member whose outcome is unknown and not
  acknowledged;
- a member session that could not be shown quiesced (`unavailable`);
- a Stop that is incomplete (section 4.6).

**What does not block:**

- **a recovery hold with no approval pending.** The member has to receive
  a turn and act before an approval can be raised, so its delivery must go
  through;
- an approval that expired earlier and is only listed as history;
- a member that cannot take a turn for a reason of its own, such as a
  spent budget. That delivery is refused with the kernel's reason, and the
  others go on.

While any of the four is active, no agent's delivery is dispatched. **A
message that was already waiting stays waiting**: it is dispatched, once,
when nothing blocks any longer and its recipient is free. Members already
working finish their turns. The owner's own mention always routes.

### 4.6 Cancel, stop and remove

Three different acts of the owner, which must not be confused.

| Act | What the room does | What it is on the kernel | Afterwards |
|---|---|---|---|
| **Cancel a turn** | Nothing else changes in the room | `turn.cancel` (rows T4, T5). In the member's own chat the application's Stop does this and also holds that member's inbox until the owner lifts it. | The session stays open. **Processes the interrupted tool started may still be running** (kernel 3.5). This is "stop talking", not "stop working". |
| **Stop a member, or the room** | The room's step below, and a request to restart each stopped member's instance, by the owner's command | The restart command. When the kernel admits it, the turn is cancelled and the session stops; containment then ends every process of it, or reports that it could not (rows T4, S4, S5, S6). | Each member shows what has been observed of it, below. Continue lifts the hold; a stopped member reopens at its next delivery (row S8). |
| **Remove a member**, or close the room | As stop, and the member leaves the room | `session.close` (row S9). Final. | The member cannot be started again. Its entries stay. |

**The room's step.** One durable step, taken before any restart is
forwarded:

- the room is held, with reason `stopped`;
- every delivery to a stopped member that has not been delivered is
  dropped;
- **every frozen attempt of those deliveries is withdrawn** (section 4.5).

After it, nothing that had not already been handed to the kernel can be
sent. A dropped delivery fails check 1 for ever and a held room fails check
2, so no new attempt is frozen. A frozen attempt cannot be handed over,
because the hand-over step reads the delivery again and withdraws it
instead. A delivery not yet given to the inbox is never given, and a
hand-over to the inbox that is delayed or repeated creates at most a row
that can never pass the check. This holds when the recipient is already
quiesced: no command is left that could reopen it.

**What the room cannot recall.** An attempt that was handed over before
the step may still reach the kernel and be admitted after it. Then that
member starts a turn after the stop. The room cannot prevent this. It sees
it in the session's state, shows it, and does not show that member as
stopped.

**So Stop is best effort in this one respect, and that is accepted, not
solved.** What Stop does is withdraw everything not yet handed to the
kernel, and ask, by the owner's commands, for each member to be restarted;
what that achieved is then shown from what is observed. It is not a
guarantee that one tap prevents every later turn. That would need a fence
in the kernel or the application that refuses a command made before the
stop, and this design does not ask for one.

**Three things are tracked for each stopped member, and they are not the
same thing.**

| What | How it is known | What it does not tell |
|---|---|---|
| **The restart request** | The kernel's answer to the command: admitted; `no_effect`, when the session was already stopping or quiesced; refused, for example as stale; or no answer | An admitted request is recorded at once and can wait on a turn that is still cancelling (kernel 3.5). It is not the session having stopped. `no_effect` stores no receipt and is not a failure. |
| **Each attempt with no answer, for a delivery the stop dropped** | Settled when its receipt arrives, or when the session's revision is **observed** to differ from the one that attempt names: repeating its frozen command can then only return the original receipt or be refused as stale (kernel 3.6, steps 4 and 6) | A restart having been requested settles nothing. Restarting a quiesced session is no effect and moves no revision. |
| **Containment** | The session is observed `quiesced` (row S5, or S10 after a reboot), or `unavailable` (row S6) | — |

**What a stopped member shows** is read from those, never from the request
alone:

- **stopping**: the request was admitted, or its turn is cancelling, and
  containment has not reported;
- **quiesced, stop unconfirmed**: the session is observed quiesced, and
  an attempt for that member was handed over, has no answer, and names the
  revision the session is still at. That command can still be admitted,
  and would reopen the session. The stop is confirmed for this member only
  when that attempt's receipt arrives or the session is observed at
  another revision. If the command is admitted instead, the member starts
  and shows stop incomplete;
- **stopped**: the session is observed quiesced after the room's step, and
  no attempt for it is in that condition. A restart answered `no_effect`
  on a session that was already quiesced needs no receipt: the state says
  so;
- **unavailable**: containment could not show that nothing is left.
  Retrying or abandoning is the owner's act in that member's own view (rows
  S7, S11);
- **stop incomplete**: the request was refused or has no answer and the
  session is not observed quiesced; or a turn was observed to start on the
  member after the room's step. Shown by name, in the room and in "Needs
  you". It blocks every dispatch (section 4.5), and the owner completes it
  from a device.

**An unknown attempt whose delivery now fails the check is never repeated
to find out.** That is an attempt whose delivery has been dropped, or whose
room is held or stopped. Repeating a command whose first copy never arrived
would start a turn the room no longer allows. Such an attempt is repeated
only after its session's revision has been observed to move, when repeating
can no longer admit it.

**This does not change ordinary recovery.** An attempt with no answer whose
delivery still passes checks 1 to 7 is recovered as section 4.5 says: the
same frozen command is handed over again. If the first copy never arrived,
the turn it starts is one the room allows.

The kernel's events cannot settle a fenced attempt sooner: a turn's start
names the session that sent it, not the command. The application's design
has asked the kernel for the command's identifier on turn events, or for a
read of a receipt that never admits. Until one exists, an attempt of a
dropped delivery whose session never moves stays unconfirmed.

**The owner's Stop is one request, and it is the owner's.** The device
makes it: the hold, and one restart command for each stopped member. The
gateway records the request, passes the hold to the room, forwards each
restart and records each answer. Services send no part of it and have no
authority to.

**The room's step comes before the restarts, and the stop does not depend
on services being up.**

- The gateway forwards the restarts once services confirm the room's
  step. That is the ordinary case, and in it a frozen attempt is withdrawn
  before any member is restarted.
- If services do not confirm within a short, configured time, the gateway
  forwards the restarts anyway. The owner must be able to stop running
  members while services are down or slow. The room's step is then still
  owed, and the room shows `stop incomplete` with that reason until
  services record it.
- **The inbox hands nothing over unless services are in step with the
  gateway.** Three rules, all on services' side:
  - before each hand-over, services read and apply everything the gateway
    has sent them;
  - while the channel to the gateway is down, the inbox hands nothing
    over;
  - when the channel comes up, at start or after a break, services first
    ask the gateway for every message it still has outstanding and apply
    them. No hand-over happens until that exchange has completed.
- So a stop made while services were down, or cut off, is still in the
  gateway's store when they return, and it is applied before any frozen
  attempt can leave. Services do not have to have "received" it by luck.
- **What this costs.** Agents' deliveries stop while the gateway is down or
  unreachable. Running turns are not affected, and deliveries resume when
  the exchange completes.
- What is left is the case already stated above: a command handed over
  before services had the stop. A restart the kernel refuses as stale,
because a busy session moved on, is one cause of an incomplete stop; a lost
device or gateway is another. A Stop of three members of which two are
observed quiesced shows the third as it is, not the room as stopped.

**The same after a kernel restart.** The room is held `interrupted`. No
frozen attempt is handed over. An unknown attempt is settled at once: a
command handed to a connection of the earlier kernel can no longer be
admitted, and whether it was is read from the session's revision. If the
revision moved, repeating the command returns its receipt or is refused as
stale. If it did not, the command was never admitted.

**Stopping does not settle a room tool call that had already been sent.**
It stays visible on the member until it has a result, is found unknown and
reconciled (section 5.3), or the owner acknowledges it. A post committed
before the stop stays in the room; its delivery was dropped with the rest.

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
  the owner starts a new window even if members are still working from
  before, and a delivery dispatched before it can still start after it.
- **Processor and process use are not rationed.** The kernel can end a
  session; it cannot ration one (kernel 3.8).
- **No bound on spend unless the owner sets one.** The daily cap is off by
  default.

What does hold, and no more than this:

- **At most the budget of new attempts is allocated in one window.** A
  recovered attempt reuses its slot. An attempt allocated in an earlier
  window can still start its turn in a later one. So the budget bounds what
  a window sends, not how many turns start between two acts of the owner.
- Each attempt is one turn of one session, if the kernel admits it.
- **Stop withdraws everything that has not been handed to the kernel, and
  asks for each stopped member to be restarted.** What that achieved is
  shown from what is observed. It does not guarantee that no turn starts
  afterwards, or that every process has ended (section 4.6).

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
  and the stop card rests on that field and not on prose. It does not make
  the accompanying text safe.
- **No agent's approval starts an implementer** (section 4.3). Only the
  owner's tap or his switch for that room does, so injected text cannot
  talk its way past that stop by producing an approval.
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
| The dispatch check for an agent's mention: the turn budget, the loop rule, the stop before implementation, what blocks on the owner | The owner's Add, cancel, stop, restart, remove, and his answers to approvals: all kernel commands in his name |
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
| **The session inbox**: one queue that delivers every input that is not the owner's to a session, once, and waits while the session is busy. Before it freezes an attempt it asks the row's creator. | The four room tools |
| **The owner's own messages and commands**: stored by the gateway, forwarded as the device made them, each with its receipt | The dispatch check: whether an agent's delivery goes now, waits, is held or is dropped |
| "Needs you": everything waiting on the owner, from kernel events | The room view |
| The artifact and work-item providers; the library of agent profiles | |
| Pull-request status, and the owner's merge as his own act | |
| The phone shell, and each member's own chat view | |

What rooms needs from the application:

1. **Delivery.**
   - *An agent's mention* becomes one row in the session inbox: the
     recipient's session, the post's text, the `room.post` operation it
     came from (so the kernel records `agent:<session>`), and "do not
     steer". **Before the inbox freezes any attempt for the row, it asks
     rooms, and the answer and the frozen command are one durable step.
     It records the hand-over to the kernel in a second step, which reads
     the row again and can refuse** (section 4.5). The answer is go, wait
     or drop. Rooms can ask the inbox
     to try a row again when the room's state changes. Rooms is told what
     became of each attempt: delivered with its turn, refused with the
     kernel's reason, or unanswered.
   - *The owner's post* has one identifier made on the device. The gateway
     stores it before acting, has the room record it once for that
     identifier, and sends it to each mentioned member by its path for the
     owner's messages. Rooms is told what the kernel recorded for each
     member, including every outcome of a steer (section 3.2).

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
   cards for a member shown inline in the room. **The owner's Stop as one
   recorded request**: the hold and one restart command for each member,
   forwarded by the gateway, with each answer recorded (section 4.6).
5. Artifact, commit and pull-request references that can be resolved to
   exact bytes, so a pin can be verified, **and to who published them**,
   from the application's records and never from a member (section 3.5).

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
| An agent proposing a member (optional; slice 11, decision 8) | **`opened_for`.** A fifth tool, marked as opening a session, so it asks the owner in every mode. Its arguments are exactly the child's configuration. One approval opens one child: a repeat of the same open with the same configuration returns that same child, and only a second child or a different configuration is refused. | Kernel 3.5, rules 1 to 3 |
| The room's tools without a card, in every mode | **Named-tool overrides** on the grant: the three effectful tools by exact name | Kernel 3.11 |
| The owner's mention | `turn.submit` or `turn.steer` from the owner's device, through the gateway: **origin `owner`** | Rows T1, T9; kernel 3.5 |
| An agent's mention | `turn.submit` by services, naming the `room.post` operation: **origin `agent:<session>`**. The operation may have completed by then, so a delivery that waited still names its sender. | Kernel 3.5, "How `agent:<session>` is set" |
| Knowing who is posting, pinning or giving a verdict | The calling session's identifier on `provider.invoke` | Row 4 |
| Delivery to an idle or quiesced member | `turn.submit`; a quiesced session reopens | Rows T1, S8 |
| Delivery to a busy member | The submit is refused `busy` and the inbox row waits. **A `turn.ended` event is a reason to look again, not proof that the member is idle**: a steer of the owner's that was left over becomes the member's next turn with no submit (row T10). The inbox reads the session's current state and tries again; a further `busy` is one more wait. | Kernel 3.5, 3.12; rows T9a, T10 |
| Who is working; what is waiting on the owner | **Events**: session, turn and operation states; the kernel's list of what needs the owner | Kernel 3.12 |
| No delivery made twice | **Each attempt is frozen before it is sent**: the whole command, with its identifier and the session revision it expects. An attempt whose answer was lost is repeated with exactly that command, and gets the original receipt. Only a definitive refusal ends an attempt; the next is a new command with a new identifier, and it goes through the dispatch check again. An unanswered attempt is repeated only while the check still passes, or once the session has moved past the revision it names (section 4.6). | Kernel 3.6, steps 4 to 6 |
| A member's limit on model use | **The session's budget**, changed by an owner command | Kernel 4.3, rows B1, B2, B5 |
| A limit under every room | **The daily cap**: off by default, set by the owner, counting requests run | Kernel 4.3; rows S1, S8, B1 |
| A member cannot wake itself | The manifest's tool list has no scheduling or background tool. **No turn starts without the kernel admitting it**: by a submit, or by row T10 for a steer it had already admitted. Anything else stops the session. | Kernel 4.1; rows T10, T10a |
| Cancel a turn; stop a member or the room; remove a member | `turn.cancel`; the restart command; `session.close`. Three acts with three outcomes (section 4.6). | Rows T4, T5, S4 to S9 |
| The pull-request stop | An approval on the member's own relay operation. **Not available yet:** the policy table has no row for relay requests, and this is a requirement on the relay slice. | Kernel 3.11, 4.7 (requirements only) |
| Merge | Not available to an agent session | Kernel 4.7 |

**Rooms decides at dispatch; the application delivers.** `room.post`
writes the message and its `delivery` entry in one durable step and returns.
The delivery is handed to the session inbox as one row. The `delivery`
entry is the durable fact: the hand-over is repeated until the inbox has
it, and the inbox takes a row with the same identity once. The row's text
is the post's text, fixed when the post was made, so nothing about a
delivery is rebuilt later except the session revision a new attempt names.
Rooms has no queue or loop of its own. For each attempt the inbox asks the
dispatch check (section 4.5), and rooms records what the inbox reports:
delivered with its turn, refused with the kernel's reason, or unanswered.

**What rooms requires of the inbox:**

- **It asks before every attempt**, and the answer and the frozen command
  are one durable step in the services' store. It says whether it asks
  about a new attempt or about recovering one, because only a new attempt
  takes a budget slot.
- **It stores each attempt's exact command before sending it**, with the
  turn it produced once the receipt is known. A row's identifier alone
  does not make a retry safe, because the kernel compares the whole
  command (kernel 3.6, steps 4 and 5).
- **It records the hand-over before the write, in a step that can
  refuse.** That step reads the row and its creator's state again, and
  withdraws the attempt if the delivery was dropped or the room is held.
  Withdrawing a frozen attempt and handing one over are ordered in one
  store. After the hand-over is recorded the attempt is never called
  withdrawn, whether or not the write happened.
- **It does not repeat an unanswered attempt without asking again.** If
  checks 1 to 7 pass, it repeats the same command (section 4.5). If they do
  not, it repeats nothing until the session has moved (section 4.6).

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
attempt whose answer was lost is repeated with its frozen command if the
dispatch check still passes; otherwise it stays unknown until it can be
settled (sections 4.5 and 4.6). An attempt that was frozen and never handed
over is still frozen, and goes through the hand-over step, which can
refuse. Events are read again from the cursor.

**A member's instance restarts**, by the owner's command or because the
instance exited (rows S4, S5, S8). Its running turn ends, and a status
entry says how. The session reopens at its next delivery. Messages waiting
for it stay waiting, unless the restart was a Stop (section 4.6). If the
session cannot reopen, the inbox reports the kernel's reason and the member
is shown blocked.

**The kernel restarts.** Nothing is re-run. For every session that was not
already quiesced, the kernel attempts containment and records the outcome:
quiesced, or unavailable when it could not show that nothing is left
(kernel 3.3, step R1). Sessions the owner abandoned are left out. Running
turns end with the reason `kernel_restart`.

- The room holds, with reason `interrupted`.
- A member whose session is unavailable shows unavailable, and that
  blocks dispatch (section 4.5) until the owner retries or abandons it.
- **Continue lifts the room's hold. It does not mean that every process
  of every member is gone**: that is what each member's state says.
- While the room is held no frozen attempt is handed over, and an attempt
  with no answer is settled from the session's revision (section 4.6).
  Turns that ended are not submitted again.
- Room tool calls that were in flight are reconciled as above.

The owner continues, and mentions again whatever should be redone.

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
| The application's session inbox | It asks rooms before every attempt, in the same durable step that freezes the attempt's command, and says whether the attempt is new or a recovery; it stores each attempt's exact command; it records the hand-over to the kernel in a step that reads the row again and can refuse; it does not repeat an unanswered attempt without asking again (sections 4.5 and 5.2) | Slices 2, 4, 5 and 8 |
| The application's gateway | The owner's room post has one identifier made on the device, is stored before anything is sent, and reports each member's outcome. The owner's Stop is one recorded request; the gateway records the kernel's answer to each restart, including `no_effect`. It forwards the restarts once services confirm the room's step, or after a short wait if they do not; services apply everything the gateway has sent before each hand-over, hand nothing over while the channel to the gateway is down, and when it comes up fetch and apply every message the gateway still has outstanding before any hand-over (sections 3.2 and 4.6). | Slices 4 and 5 |
| The kernel | A late result for an unknown outcome is accepted from the provider's identity without a query having been sent (row 18, as written) | Slice 3 |
| The artifact provider | For each revision it records every session, and the owner, that saved it | Slice 6 |
| The relay slice | The kernel's record of a push names the session and each ref's new head, so that the room can list who published a commit | Slice 10 |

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
complete. **An agent's delivery to an implementer on such an engine is
dropped in the dispatch check, with reason `weak_mediation`, unless the
owner has allowed it for that room** (section 4.5). As with every check
there, the member's mode at dispatch is what counts. The owner's own
mention is his act and is not checked.

## 6. The phone

```
┌──────────────────────────────────────────┐
│ ‹  Kernel network design        ⋯  Stop  │
│ ● planner  ◐ reviewer  ○ builder  + Add  │  ● idle  ◐ working  ○ not started
│ plan r2 · approved · reviewed by GPT     │  ! needs you   ⏸ hold on next act
│ PR 31 · changes requested                │
├──────────────────────────────────────────┤
│ reviewer · GPT                           │
│   Verdict on plan r2: approve            │
│   @builder implement plan r2             │
│ ┌──────────────────────────────────────┐ │
│ │ Start @builder on plan r2?           │ │  the room's own stop
│ │ Approved by reviewer (GPT)           │ │
│ │ [Go]   [Not yet]   [Always here]     │ │  "Always here" turns on the
│ └──────────────────────────────────────┘ │  room's switch (section 4.3)
│ planner finished without posting  ›      │  opens the planner's own chat
├──────────────────────────────────────────┤
│ 2 of 8 agent turns                       │  the daily cap too, if one is set
│ @│ Message…                          ➤  │  typing @ opens the member picker
└──────────────────────────────────────────┘
```

- **One view.** Messages, pins, verdicts, stops and status lines in order.
  Tapping a member opens that member's own chat, with its tool calls.
- **Every element is drawn from the room's entries and the kernel's state
  events.** Nothing is kept only in the client.
- **Any member's approval card** appears inline, with the member's name,
  and in "Needs you".
- **A member's chip** shows working, needs you, a recovery hold, blocked
  with its reason, stopping, "quiesced, stop unconfirmed", stopped,
  unavailable, or stop incomplete.
- **The owner's own message** shows what became of it for each member it
  mentions, in the kernel's words.
- **The budget line** holds Continue when the room is held.
- **Room settings**: the turn budget, and, if it is built, the switch that
  lets agents start implementers. The switch says what it allows: any agent
  in the room can then start any implementer in it.
- The owner approves a mock of this view before slice 7 is built.

## 7. Review

This design has been reviewed by two reviewers, several times each. Every
finding is answered in the text, and nothing here has been run.

**An independent design review**, by a different model family from the
author, of an earlier draft. Verdict: ready with fixes. Every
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
| Independence compared the reviewer with whoever pinned an object, not with whoever made it, so a third member could pin another's work and make a same-family approval look independent | First answered by computing independence against who made an object. The later reviews showed that the records cannot show that either. Section 3.5 now records publishers only and never calls a review independent. |
| "Every refusal has a reason in the transcript" contradicted refusals that write nothing | A refusal's reason is in the tool result, in the caller's own chat. Holds and waits are in the transcript (R11). |
| Text passed between members is a prompt-injection route into an implementer that acts without asking | Section 4.8 states the risk, what bounds it and what does not. An agent's mention of an implementer must cite a pinned object. Section 11. |
| "No agent-caused turn starts while something waits on the owner" claimed more than section 4.5 gives | Section 4.5 and R10 now say the same thing: while one of four named things blocks on the owner, nothing is dispatched, including a message that was already waiting. Slice 8 tests that it waits and is then delivered once. |
| The design relied on kernel sections it said had not been read | They have now been read, and section 12 says so. |
| A `stopped` hold released deliveries that Stop had dropped | Section 4.6: Stop drops what is waiting; the hold catches later mentions. |
| A pull-request chip was "computed from the log", but merging writes no room entry, and a pinned head goes out of date when the branch moves | Section 3.7: pull-request state and the live head come from the application, and a pin whose head has moved shows its verdicts as stale. Slice 10. |
| The pre-authorisation looked only for one independent approval and ignored other verdicts on the same pin | The start of an implementer no longer depends on any verdict (section 4.3). Section 3.5's rule, each reviewer's latest verdict with none of `reject`, `changes` or `incomplete`, decides what the stop card and the chip call approved. Slices 6 and 8. |
| The refusal of an implementer on an engine with weaker mediation was not in the dispatch check | Check 5 of section 4.5, with the reason `weak_mediation`; section 5.5 points to it. Slice 9. |
| The document cited unpublished design notes and narrated private working sessions | The history of this document's revisions, and its references to private working sessions and documents, are removed. **This remains, and is the owner's to decide:** the citations of the kernel design note, which is not published here, as the header says; the sentence in section 8.2 about earlier attempts at this shape, and the sentences in decisions 5 and 6 that rest on it; and this section's own account of what each review found. |

**A second independent design review**, by the same different model family,
of the text after the first two reviews. Verdict: not ready, with three
blocking findings. Every finding was taken.

| The problem | Where it is answered |
|---|---|
| A push or a save records who published an object, not who made it. A second session pushing the same commit, the owner publishing it again, or a member saving another's text could make a same-family approval look independent. | Section 3.5 separates publishing from producing. The next pass showed that a record of first publication is still not a record of production, so section 3.5 now records publishers only. |
| Room rules were decided when the post was made. A member mentioned while in Ask, then switched to Auto while the message waited, was delivered to with no stop. An approval that had gone stale still counted. | Section 4.5: every rule is decided in a dispatch check, for every attempt, in the step that freezes its command. Section 4.3: the mode at dispatch counts, and a superseded pin or a moved head does not. Section 4.5 says which checks are snapshots. Slice 8. |
| Stop did not fence what was not yet delivered: a late hand-over could recreate a row, an attempt with no answer was called withdrawn, and a device lost between the hold and the restarts left a "stopped" room with running members. | Section 4.6: the dispatch check is the fence; an unanswered attempt is shown as possibly started and not repeated while it could start a turn; the owner's Stop is one recorded request with a receipt for each member and a visible `stop incomplete`; services send none of it. The same after a kernel restart. Slice 5. The next pass showed two gaps in this answer, and the table below gives the form that stands. |
| The owner's room post is two effects in two stores, with nothing tying them together; the outcomes of a steer were not shown; "one delivery, one turn" is false for a steer. | Section 3.2: one identity made on the device, stored by the gateway first, two repeatable effects; each member's outcome shown, including discarded and unknown steers, which are never sent again automatically. Slice 4. |
| "Anything waiting on the owner" was not defined, and could have frozen a member whose recovery hold needs a turn before an approval can exist. | Section 4.5 names the four things that block and the three that do not. Slice 8. |
| The budget was counted when a post was made, so two waiting deliveries could both be sent on one remaining slot, and the owner's reset was undefined for what was waiting. | Section 4.1: a slot is taken at dispatch and released once on a definitive refusal; the owner's act starts a new count. Slice 2. |
| A repeat of the same approved open of a member must return the same member, not be refused. | Section 5.2 and slice 11. |
| Opening a pull request was described as a stop the kernel enforces. Nothing enforces it today. | Sections 0, 4.3 and 8.1 and decision 1 call it a required property of the relay slice, which is not written. |

**The same reviewer's check of those answers.** Verdict: not ready, with
three blocking findings. Every finding was taken.

| The problem | Where it is answered |
|---|---|
| A "production record" still proved first publication, not production. A session that imports another's commit and makes the first recorded push of it would be its producer, and a first save proves the saver, not the author. | Section 3.5: the room records publishers only. Version 1 has no record of who made anything and never records a verdict as independent. Section 4.3: no agent's approval opens the stop before an implementer, for documents or for code; only the owner's tap or his switch. Decision 1. Slices 6 and 10 test the import. |
| A command frozen before a Stop could be sent after it, and reopen a recipient that was already quiesced | Section 4.5: frozen and handed-over are separate recorded states; the hand-over step can refuse; withdrawal and hand-over are ordered in one store; an ambiguous hand-over is unknown. Section 4.6. Slice 5b. |
| "The restart was recorded" settles nothing: the request is recorded when admitted and can wait on a cancelling turn, and a restart of a quiesced session is no effect with no receipt | Section 4.6 tracks the request, each unanswered attempt and containment separately. An unknown attempt of a delivery that the stop dropped is repeated only after its session's revision is observed to have moved. A member shows stopped only when its session is observed quiesced. Slice 5c. |
| Recovering an attempt re-ran a check that takes a budget slot the attempt already held | Sections 4.1 and 4.5: a recovery reuses its slot; a release counts only in its own window; an attempt that was handed over keeps its slot when its delivery is dropped. Section 4.7 says that work dispatched before the owner's act can start after it. Slice 2. |
| A slice still delivered a waiting message while an approval was pending | Section 4.5 and slice 8: it waits until nothing blocks and its recipient is free, and is then dispatched once. |
| The dispatch check was described as closing the race with a mode change | Section 4.5: it narrows the window and does not close it. The trace is stated there and in section 12. |

**A fourth pass by the same reviewer, and the automated review of the same
text.** The independent reviewer: ready with fixes, and nothing blocking.
The automated reviewer: three more.

| The problem | Where it is answered |
|---|---|
| A quiesced member with a handed-over, unanswered command at the session's current revision was shown as stopped, though that command could still reopen it | Section 4.6: "quiesced, stop unconfirmed" until the command's receipt arrives or the session is seen at another revision. Slice 5c. |
| Three guarantees were stale: "at most the budget of turns start between two acts", "Stop ends every process", and a slice expecting no turn after a stop whichever came first | Section 4.7 states what holds and no more. Slice 5a covers a withdrawn attempt and a completed stop; the late admission is slice 5b. Section 4.6 calls Stop best effort in that respect. |
| "Every session's processes end" on a kernel restart was unconditional | Section 5.3: the kernel attempts containment and records quiesced or unavailable; Continue does not mean the processes are gone. Slice 4a. |
| The label `no {author}` claimed more than is known | Section 3.5: `no {reviewer_is_publisher}`, and `same_family` means the same family as a recorded publisher. No gate depends on either. |
| The owner's switch for starting implementers is broader than the rule it replaced | Section 4.3 says what it allows and what turning it off does not undo. Decision 1 recommends not building it at first. |
| The stop's fence rests on services recording the room's step before any restart is forwarded, and nothing said whether the gateway waits, or what happens when services are down | Section 4.6: the gateway waits for services' confirmation, forwards anyway after a short time, and services apply every message from the gateway before handing anything over. Slice 5b. |
| The worked example counted the message that Go releases as costing nothing, so the default budget of six did not leave room for one more round | Section 3.6 is recounted; the longest window needs five. The default is eight (sections 4.1 and 6; decision 7). |

**The automated review of those answers** found two more.

| The problem | Where it is answered |
|---|---|
| Services applied only the gateway messages they had received. A stop made while services were down is still in the gateway's store, so services could restart and hand over a frozen attempt before the gateway delivered it. | Section 4.6: the inbox hands nothing over while the channel to the gateway is down, and when it comes up services first fetch and apply everything the gateway has outstanding. The cost, that agents' deliveries stop while the gateway is unreachable, is stated. Slice 5b. |
| The kernel-restart text relied on a recovery step that section 12 said had not been read | The whole of kernel 3.3 was read for that text, and section 12 now says so. |

**A further pass of the automated review** found two contradictions.

| The problem | Where it is answered |
|---|---|
| Continue could not release a `no_progress` hold: the released delivery met the same rule again at once | Section 4.2: the exchanges are counted in the current window, as the budget is, and Continue starts a new one. Slice 2. |
| Section 4.6 said an unanswered attempt is repeated only after the session's revision has moved, which contradicted the ordinary recovery of sections 4.5, 5.2 and 5.3 | Section 4.6: that rule is for an attempt whose delivery now fails the check, because it was dropped or the room is held or stopped. A delivery that still passes is recovered by repeating the same command. Slices 4a and 5b say which is which. |

**The independent reviewer's closing check** of the answers to its fourth
pass: all closed, and nothing new. It judged the disclosure about the
owner's switch and the statement that Stop is best effort to be honestly
made; whether to accept either is the owner's. It read the text before the
two answers in the table above.

**Not yet reviewed by anyone:** the answers in the last two tables above,
which change sections 4.2, 4.6 and 12.

## 8. Guardrails

### 8.1 Enforced by the running room

| # | Guardrail |
|---|---|
| R1 | A turn budget for each room, counted in slots taken at dispatch since the owner's last act. Only the owner's act restarts it. |
| R2 | One loop rule: no progress between two members. |
| R3 | The daily cap, when the owner sets one, under every room. |
| R4 | The stop before an implementer starts, decided at dispatch against the member's mode at that moment, and opened only by the owner's tap or his switch for that room. Merging is not available to an agent session. The pull-request approval is a requirement on the relay slice and does not exist yet. |
| R5 | No tool lets an agent add a member, change a setting, continue or answer a stop. |
| R6 | An agent's mention and its citation are structured fields. Quoted text never routes and never satisfies a condition. |
| R7 | Every turn the room causes has one causing entry, and its origin is in the kernel's log. |
| R8 | A verdict names a revision and is stale on the next. `incomplete` is a verdict. Each reviewer's latest verdict counts. No verdict is recorded as independent: the room shows who reviewed and who published, with their engines, and decides nothing from it. |
| R9 | The room has no authority of its own and no credential. |
| R10 | While one of the four things that block on the owner is active, no agent's delivery is dispatched (section 4.5). A recovery hold with no approval pending is not one of them. |
| R11 | Every hold and wait has a reason from a closed list, in the transcript. Every refusal has a reason from a closed list, in the tool's result; a refusal writes nothing to the room. |
| R12 | One action stops a member or the room: nothing that had not already been handed to the kernel can be sent afterwards. A member is shown as stopped only when its session is observed quiesced and no command for it can still be admitted. A stop that did not reach every member says so. Stop does not guarantee that no turn starts afterwards (section 4.6). Cancelling a turn is a different, weaker act and is named as such. |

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
Slice 4 is two sessions and slice 5 is three, lettered.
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
| 2 | **Agent routing and the turn budget.** `mention`; hand-over to the session inbox; the dispatch check; the budget; the loop rule; Continue and Drop. | An agent's mention causes one turn with origin `agent:<sender>` and exactly the post's text, also when the recipient was busy and the post had completed. A busy recipient gets it once, after its turn ends, and never as a steer. A fourth waiting message is refused. With the budget at 2, the third agent mention is held and Continue releases it. Two exchanges with no pin or verdict hold the next. Continue releases a `no_progress` hold: the held delivery is dispatched, and the room is held again only after two more such exchanges in the new window. `@name` in quoted or pasted text routes nothing. The module exposes no tool that changes a member, a setting or a hold. Two deliveries wait with one slot left: one is dispatched and the other holds the room `turn_budget`. The owner mentions someone while deliveries wait: the count restarts, and an attempt dispatched before that is not counted after it. An attempt the kernel refuses releases its slot once, and its retry takes one again; a delivery dropped before its attempt was handed over gives its slot back, and one whose attempt was handed over with no answer, or was admitted, keeps it. With a budget of one and a lost answer, recovering the attempt reuses its slot: it is neither blocked by it nor charged twice. A slot released after the owner's act changes nothing in the new window. |
| 3 | **Tool durability and reconciliation.** One durable step for each tool; the durable "not applied"; reconciliation that rooms starts itself; the recovery hold shown. | **With the kernel alive throughout**, the provider is killed after an invoke left and before any write, and returns after the deadline with no record of the invoke: the operation reconciles `failed` with no query from the kernel and no owner action, a late invoke for it is refused, and the member takes its next turn. Killed after the write: it reconciles `completed`, with one entry and one delivery. A slow invoke and the reconciliation run at once: exactly one of applied and not applied is recorded. With the store unreadable, nothing is sent, the member shows blocked, and an acknowledgement unblocks it. A turn is cancelled with an effectful tool running, and the member then proposes `room.pin` and `room.post` together: each raises its own approval, each shows the operation at risk, and the room shows both and the hold. After a release, an earlier operation fails late: the hold is shown again and the next room act asks. |
| 4a | **Delivery under restarts.** Frozen attempts; services restart; kernel restart; a steer that becomes a turn; a post whose turn then fails. | Services crash after the kernel admitted a delivery and before its receipt was recorded, and new entries arrive meanwhile: on return the same command is repeated, the original receipt comes back, and the member has had one turn with the original text. A definitive `stale` refusal is followed by a new attempt with a new identifier. Services restart in the middle of several deliveries: none is lost and none repeated. The kernel restarts: nothing is re-run, nothing waiting is sent, and the room is held `interrupted`. A busy member's leftover steer from the owner becomes its next turn before a waiting room message: the message is delivered once, after that turn. A member posts with a mention and its turn then fails: the post and the recipient's turn stand, and a status entry shows the failure. The kernel restarts and cannot show one member's session quiesced: that member shows unavailable, the room dispatches nothing, and Continue alone does not clear it. |
| 4b | **The owner's post.** One identifier from the device; the gateway's record; the room's record; each member's outcome. | The gateway crashes after the room recorded the owner's post and before the kernel admitted it, and in the other order: in both, the room has the post once and the member has the message once. A post that reached one of two members shows that. An owner's steer that the kernel records as discarded, or as delivery unknown, is shown and is not sent again by itself. |
| 5a | **Cancel, stop and remove** (section 4.6). | Cancel ends the turn and leaves the session open. Stop a member whose tool left a detached child process: once its restart is admitted and containment reports, the member shows stopped and no process of the session is left. Stop while an attempt for that member is frozen and not yet handed over: the attempt is withdrawn and no turn starts. An attempt that was already handed over is slice 5b's case: it can be admitted after the stop, and this slice does not expect otherwise. A room tool call sent before the stop still gets its result recorded, or is reconciled, and is never shown as settled by the stop. Containment cannot show quiescence: the member shows unavailable and takes no delivery. Continue after Stop: the next mention reopens the member. Remove: the session closes and no later mention reaches it. |
| 5b | **The stop fence** (sections 4.5 and 4.6): frozen, handed over, answered, unknown. | The inbox is paused after it froze an attempt and before the hand-over, and the recipient is already quiesced: the stop withdraws the attempt, the restart is no effect, nothing is sent, and the session does not reopen. The same with a crash at that point. The hand-over was recorded and the write is uncertain: the attempt is unknown, not withdrawn, and the member shows a message unconfirmed. An unknown attempt of a dropped delivery, or in a held room, is repeated only after its session's revision is observed to have moved, and then returns its receipt or is refused as stale. An unknown attempt of a delivery that still passes the check is repeated at once, as in slice 4a. A command handed over before the stop is admitted after it: the member shows running and the stop incomplete. Stop before a delivery was handed to the inbox: it is never delivered. A hand-over to the inbox repeated after the stop causes no delivery. After a kernel restart no frozen attempt is handed over, and an unknown one is settled from the session's revision. Services are down when the owner stops the room: the restarts are forwarded after the wait, the room shows stop incomplete until services record the step, and when services return they hand nothing over until they have fetched and applied what the gateway has outstanding, so the stop is applied first and a frozen attempt is withdrawn and not sent. The same when services restart and the inbox is ready before the gateway has reconnected: nothing is handed over until the exchange completes. While the gateway is unreachable no agent's delivery is handed over, and running turns go on. |
| 5c | **What a stopped member shows** (section 4.6): the request, containment, and an incomplete stop. | A restart is admitted while a turn is cancelling: the member shows stopping until containment reports, then stopped. A restart is answered `no_effect` on a session that is already quiesced: the member shows stopped at once, with no receipt. The same, with a handed-over, unanswered command that names the session's current revision: the member shows "quiesced, stop unconfirmed", not stopped; when that command's receipt arrives as a refusal, or the session is seen at another revision, it shows stopped; when the command is admitted late instead, the member shows running and the stop incomplete. Containment cannot show quiescence: the member shows unavailable, and the room dispatches nothing. The device is lost after the hold and before the restarts: each member not observed quiesced shows stop incomplete, the room dispatches nothing, and services have sent no owner command. A restart is refused as stale: that member shows stop incomplete, and the owner's retry completes it. Two of three members are observed quiesced: the third shows as it is, and the room is not shown as stopped. |
| 6 | **Pins and verdicts.** `room.pin`, `room.verdict`, superseding, staleness, publishers. | A pin whose hash does not match is refused. A pin that supersedes a pin that is not the latest is refused. A verdict on a superseded pin is refused and names the current one. A verdict goes stale when its pin is superseded. A reviewer's second verdict on a pin replaces its first. A pin with one `approve` and another reviewer's latest `changes` is not approved, and is approved again when that reviewer records `approve`. `incomplete` never counts as an approval. Publishers come from the application's records: a member that only pins another's artifact is not listed; a second session saving the same revision, and the owner saving it again, are added and remove no one. A verdict by a recorded publisher is `no {reviewer_is_publisher}`; by a member with the same model family as a recorded publisher, `no {same_family}`; otherwise `unknown`. No verdict is ever recorded as independent. A refused call leaves no entry in the room. |
| 7 | **The room view**, after the owner approves its mock. | Every element is drawn from entries and state events alone. The picker yields structured recipients. A reconnecting client shows the same room from its cursor. A member shows working, stopping, unavailable, blocked and a recovery hold from the kernel's state. **Then the owner runs plan, review, revision and approval once on the phone**, with the models and accounts named beforehand, and says whether it is the experience asked for. |
| 8 | **Stops and "Needs you".** The stop before an implementer; Go, Not yet, the owner's switch; what blocks on the owner. | An agent's delivery to an implementer that has not been started holds the room and writes a stop; Go delivers it once. After Go, a further agent mention of that implementer routes. If the switch is built: with it on, the first delivery is dispatched with no stop and the member is started, whatever the verdicts on the cited pin; turning it off stops further starts and leaves started members started. No verdict changes either outcome. An agent's mention of an implementer with no `cites` is refused `cite_required`, and a citation written in the message's text satisfies nothing. A member in Ask is mentioned without `cites` while busy, and the owner switches it to Auto before delivery: the delivery is dropped `cite_required`. The same with `cites`: the room is held `start_implementing`. The stop card shows the cited pin as approved only by each reviewer's latest verdict, and shows a superseded pin or a moved pull-request head as such. While a member's approval is pending, no agent's delivery is dispatched and the owner's mention still routes; a message that was already waiting stays waiting after its recipient is free, and is dispatched exactly once when the approval has been answered. A member with a recovery hold and no approval pending receives its delivery, and its post raises the approval. An approval that expired earlier does not hold the room. A member the owner stopped in its own chat shows `held_by_owner` and gets nothing until he lifts it. A member's mode changing away from Ask makes it not started. |
| 9 | **A second engine.** A Codex member, through an adapter the kernel has already admitted. Depends on that adapter and on a second provider in the relay; this slice builds neither. | The adapter's admission evidence covers A1 to A7. The tests of slices 1 to 6 and 8 pass unchanged with a scripted Codex harness. A verdict by a member of the other family on an object a Claude member published is recorded with both engines and as `unknown`, never as independent. An engine with no admitted adapter is not in the picker. An agent's delivery to an implementer on an engine whose mediation is weaker than complete is dropped `weak_mediation`; after the owner allows it for the room, the next one is delivered; a member on that engine in Ask is delivered to without the setting. |
| 10 | **The build cycle.** Commit and pull-request objects; the pull-request chip; the kernel's approval for opening a pull request shown inline. Depends on the relay slice and a GitHub identity for agents. | A commit pin is refused when the commit does not exist. Against the relay's stub, once the relay slice has the policy: opening a pull request raises an approval in Ask, Agent and Auto, and nothing is sent before it is approved. A pull-request pin shows the gate state the application reports. No route by which a member session can merge exists. When the pull request's live head moves past the pinned head, the pin's verdicts show as stale. A commit's publishers are the sessions whose recorded pushes carried it. A member of another family imports a commit that a Claude member made and makes the first recorded push of it: it is listed as a publisher, and no verdict on that commit is recorded as independent. A Claude member's approval of a commit that a Claude member pushed is `no {same_family}`. The owner pushing it again adds the owner and removes no one. |
| 11 | **Optional: agents propose members** (decision 8). A fifth tool that opens a session, with `opened_for`. | The proposal asks the owner in every mode. One approval opens exactly one member, with the configuration that was approved. A repeat of the same open with the same configuration returns the same member, whatever its command identifier. The provider loses the receipt of its open and restarts: it repeats the open and gets the same member, and the room has one member. A second, distinct member for the same approval, or a different configuration, is refused. An override that names the tool is refused. |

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
| 1 | Pre-authorising the stops. The owner decided that each of the three stops can be pre-authorised for a room. Two cannot be, as the kernel is designed: an agent session cannot merge, and opening a pull request is to ask in every mode once the relay slice is written, which nothing enforces today. The third, starting an implementer, was to open by itself when an agent's approval was independent. Version 1 cannot establish that, for documents or for code: its records show who published an object, not who made it. What can still be built is a switch with no condition, and it is **broader than the rule it replaces**: with it on, any agent in the room can start any implementer there, whether the cited object was approved, rejected or never reviewed. | (a) Build that switch, off by default, with what it allows written on the control; (b) no pre-authorisation in version 1: the start always asks, which is one Go for each implementer in each room; (c) open the start on an approval from a different engine than every publisher, accepting that a publisher need not be the producer; (d) reopen the kernel's ban on overriding an "always asks" tool for a named pull-request tool, or allow agent sessions to merge | **(b)** to start with. One Go for each implementer is cheap, and it keeps the owner at the one transition that no review in version 1 can vouch for. (a) is specified in section 4.3 and is one flag to add once rooms have run. Not (c): two reviews showed that gate can be opened by importing another's work. |
| 2 | How a member's words reach the room. | (a) Only through `room.post`; a turn that ends without a post shows a status line linking to the member's own chat; (b) the member's final message is copied into the room, which needs a kernel addition and lets the room read session content | **(a)**. Section 3.2. |
| 3 | The room's three effectful tools and the "always asks" mark. The standing rule marks tools that send a message to an outside system. | (a) Not marked: they write only inside the installation, bounded by the room's budget; (b) marked: every agent post then needs a tap, and the room cannot work | **(a)**. Section 3.4. |
| 4 | When the Codex adapter is built. | (a) Its design starts now and it is built as soon as the Claude adapter has passed admission, ahead of a second backend; (b) later | **(a)**. Without it every review in a room is by the same engine as the work. |
| 5 | When building rooms starts. | (a) When the kernel can run the list at the head of section 9, so slice 1 is a real journey on the real kernel; (b) earlier, against a stand-in for the kernel | **(a)**. The earlier attempts passed on stand-ins and failed in composition. The design costs nothing to hold. |
| 6 | The earlier implementation in the existing application. An earlier plan was to delete nearly all of it, cluster by cluster. | (a) Leave it, stop all repair work on it, remove only the login pickers that lead nowhere, and retire it with that application; (b) delete it cluster by cluster now | **(a)**. The new application replaces the old one whole, so deleting inside it buys little and risks an application still in daily use. |
| 7 | The bounds on a room. The defaults are 8 agents' deliveries dispatched in one window, which is the longest window of the worked example plus one more round, one mention for each agent post, and 3 messages waiting for a member. **The design has no bound on elapsed time and none on members working at once** (section 4.7); an earlier draft had both. | (a) Accept those limits, with the defaults; (b) restore a time check: hold agents' mentions once a set time has passed since the owner's last act; (c) restore a cap on members working at once; (d) both (b) and (c) | **(a)**, as a recommendation only. Neither (b) nor (c) ends a turn that is already running, and the turn budget already bounds how many new attempts a window sends. Each is one check with no timer, so restoring either is cheap if the owner wants the margin. |
| 8 | Who adds members. | (a) Only the owner; an agent asks in the room and the owner taps Add; (b) an agent may propose a member, which the owner approves each time (slice 11) | **(a)** for now. (b) adds a tool and a slice for one tap saved. |
| 9 | What a new member can read of the room. | (a) The objects, and entries from when it joined, with a tick box to include the conversation before that; (b) always the whole conversation | **(a)**. It keeps a first review independent. |
| 10 | The daily cap and rooms. | (a) The application offers to set a cap the first time a room's switch for starting implementers is turned on or its budget is raised above the default; (b) no prompt | **(a)**. The cap is the only limit under every room, and it is off until set. |

## 11. Risks in the direction itself

1. **The room is behind the kernel, and review by another engine behind a
   second adapter.** Until then it is a better way to run same-engine work,
   and every verdict reads "same family".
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
10. **The room never says that a review is independent.** It shows which
    engine reviewed and which published. That is less than was hoped for,
    and it is what the records support. A review by another engine is
    still worth having; the room does not certify it.
11. **One member's words steer another** (section 4.8). An implementer
    acts without asking on text that other members wrote, and they may be
    repeating what they read elsewhere. The room names the object of
    every hand-off; it does not make the text safe. What bounds the
    damage is the implementer's grant, and that is set when the member
    is added.

## 12. Not verified, and not decided here

- **Nothing in this document has been run.**
- **The kernel design note is accepted, and not all of it was read.**
  It is also not published in this repository. This design was written
  against its revision 19. Read: sections 1, 2, 3.1, 3.2, 3.3 (the
  recovery steps R0 to R6), 3.5 to 3.9, 3.11, 3.12, the head of 4, 4.1,
  4.2, the budget rows of 4.3, 4.6, 4.7, 5, the entries of 9 that this
  design touches, and 11.10 to 12. Not read: 3.4, 3.10, the rest of 4.3,
  4.4, 4.5, 6, 7, 8 and 10; nothing here cites them. Its network section is requirements, not yet a
  contract.
- **Not all of this text has been reviewed independently.** Section 7
  says what the independent reviewer has not seen.
- **Who made an object is recorded nowhere in version 1.** A trusted
  record would have to be made when the object is created, by something
  other than the session that creates it. Neither the kernel nor the
  application does that, and this design does not ask them to.
- **The dispatch check, the hand-over step, one identifier for the owner's
  room post and a recorded Stop are requirements on the application's
  design.** A follow-up to that design carries them in a separate pull
  request. It was written from a summary of the review that asked for
  them, and has not been checked against this text.
- **A mode change between the dispatch check and the kernel's admission is
  not caught** (section 4.5). An implementer that was never started can
  receive a delivery that way.
- **Stop is best effort against a command that was already handed to the
  kernel** (section 4.6). A guarantee that one tap prevents every later
  turn would need a fence in the kernel or the application.
- **An attempt with no answer can stay unconfirmed indefinitely** when its
  delivery was dropped and its session never moves (section 4.6). Ending
  that needs the kernel to name the command on a turn's start, or to offer
  a read of a receipt that never admits.
- **The dispatch check reads the member's mode and what blocks on the
  owner from the state of member sessions**, which is interface 2, and that
  is still open.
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
