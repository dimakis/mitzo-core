# Rooms: one group chat for the whole cycle

**Status: proposal, revision 4. Nothing here is built.** This is a design for
review. It contains no implementation. Section 10 lists the decisions the
owner is asked to make; until they are made, the recommendations are only
recommendations. Section 12 lists what has not been verified.

"The kernel design note" means revision 19 of the kernel's version 1 design.
Section and row numbers such as "kernel 3.5" and "row T1" refer to it.

## 0. The answer in ten lines

1. **A room is a group chat.** One conversation holds the whole cycle: idea,
   plan, review, revision, approval, implementation, code review, fix, pull
   request.
2. **Members are the owner and agents.** Each agent is its own kernel
   session, with its own account, engine, grant, mode and containment.
3. **A mention routes one turn.** The owner mentions from a picker. An agent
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
   kernel design note states them. Revision 3 had three asks of the kernel;
   this revision has none.
9. **It is small**: a module of the application's server and one view in its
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
| Simplicity: delete a mechanism in preference to adding one | Section 2.2 |

## 2. What changed from revision 3

Revision 3 was written against an earlier draft of the kernel design note.
Its author's check of revision 3 against that note found eight points;
section 7 answers each. The model of a room is unchanged. What changed:

### 2.1 Changed

| # | Revision 3 | Revision 4 | Why |
|---|---|---|---|
| 1 | Opening a pull request and merging were to be pre-authorisable for a room, by a third policy tier that the kernel would add | Opening a pull request always asks. Merging is the owner's act. No kernel change is asked for. | The kernel has two classes of tool and an "always asks" mark that no override can name; the owner confirmed that ban. Merge routes are refused for agent sessions (kernel 3.11, 4.7). |
| 2 | A member's final message was copied into the room when its turn ended | A member speaks only through `room.post` | Copying needs something the kernel does not have: a mark on a turn's final message that cannot be dropped. Deleting the mechanism also means rooms never read a session's content. |
| 3 | A delivery could merge several waiting mentions | One delivery for each mention | Each turn then has one cause and one origin |
| 4 | A member had a `read` or `write` capability set in the room | An implementer is a member whose mode is not Ask, read from the kernel | One source of truth. Ask now asks before every effect (kernel 3.11). |
| 5 | The recovery hold and unknown outcomes were not handled | Both kernel rules are accepted and shown (section 5.3) | Findings 6 and 7 |
| 6 | "The room never steers", as if steering did not exist | The room does not use steering. The owner can steer a member from that member's own chat. | Finding 8 |
| 7 | The plan to delete the earlier implementation was part of this design | It is one decision (decision 6) and a pointer to revision 3 | The earlier application is being replaced whole, not migrated |
| 8 | 13 open questions | 10 decisions, each with options and a recommendation | — |

### 2.2 Deleted

| Deleted | What does the job instead |
|---|---|
| Copying a member's final message into the room, and the kernel addition it needed | `room.post` |
| The ask for an origin that cites a completed operation | The kernel now allows it (kernel 3.5) |
| The ask for an input with several authors | One delivery for each mention |
| The ask for a third policy tier | Decision 1 |
| The member capability field | The member's mode |
| The wall-clock limit on a run | The turn budget, each session's own limits, and the daily cap |
| The cap on members working at once | One mention for each agent post |
| Two of the three loop rules (not converging, duplicate post) | The turn budget and the remaining rule |
| Fan-out by an agent (two recipients for each post) | One mention for each agent post; an agent that wants two reviews posts twice and spends two turns |
| An end time on a pre-authorisation | The setting belongs to one room and shows in its header |
| "Paused after a member failed twice" | The room never retries a turn, so a failed turn routes nothing |
| Finding identifiers and dispositions on a verdict | A verdict may reference a pinned review document |
| A room argument on the tools | A session is a member of one room |
| Open and closed runs | The budget counts agent-caused turns since the owner's last act in the room |

## 3. The design

### 3.1 Four nouns

| Noun | What it is |
|---|---|
| **Room** | One conversation: members, an ordered log of entries, and settings (the turn budget; the pre-authorisation of section 4.3). It may be linked to a work item. |
| **Member** | The owner, or an agent. An agent member has a handle (`@planner`), the profile revision it was added from, and one kernel session opened for this room. Its account, engine, model, model family and mode are the session's. |
| **Entry** | One line of the room's log, with a sequence number. Kinds: `message`, `pin`, `verdict`, `delivery`, `stop`, `status`. Each records its author, the entry that caused it, and the session and operation it came from. |
| **Object** | A shared reference: `artifact` (identifier, revision, SHA-256), `commit` (repository, SHA) or `pr` (repository, number, head SHA). It is pinned by a `pin` entry. |

The log only grows. Objects, verdicts, what is waiting and the budget used
are all computed from it. There is no second copy to disagree with it.

**A member's model family comes from the catalogue entry of its enrolled
credential, which the owner maintains.** No agent states the fact that makes
its own review independent.

**A session is a member of exactly one room, and is opened for it.** An
existing chat cannot be added to a room. So a tool call's room is the
caller's room, and no tool takes a room argument.

### 3.2 How a turn gets routed

One rule: **a mention routes one turn.**

| Who mentions | How | What happens |
|---|---|---|
| The owner | The composer's `@` picker. The recipients are data from the picker, never parsed from text. | The message is appended. Each mentioned member gets one turn, with origin `owner`. The turn budget starts again. |
| An agent | `room.post` with `mention`, a single handle. Never by writing `@name` in prose. | The message is appended. If the checks of section 4 pass, the mentioned member gets one turn, with origin `agent:<the sender's session>`. This spends one turn of the budget. |

**Why an agent mentions through a tool.** A document under review may
contain "`@builder` do X". Quoted text must never route. A structured field
cannot be forged by content.

**A member speaks by posting.** `room.post` with no mention appends a
message and routes nothing. A turn that ends without any post leaves one
`status` entry: the member, and how the turn ended (completed, cancelled,
failed, limit, or a kernel restart). The entry links to the member's own
chat, where the application shows what it said. That text is not in the
room and no other member receives it. So every turn the room caused has a
visible end, and the room's log holds only what members chose to say.

**A busy member.** One turn at a time for each session (kernel 3.5). A
delivery to a busy member waits for that turn to end and is then submitted.
A member has at most three deliveries waiting. An agent's post that would
make a fourth is refused with `recipient_backlog`, and nothing is written.

**One delivery for each mention.** Deliveries are never merged. Each turn
the room causes has exactly one causing entry.

### 3.3 What a mentioned member receives

One turn input, built by the room:

1. **Where it is**: the room's name, its own handle, and the other members
   with their handles and roles.
2. **What it has missed**: entries since its last delivery, each labelled
   with its author by the room, up to a fixed size. If more was missed, the
   oldest are replaced by a count, and the member can page back with
   `room.read`.
3. **The objects**: the current pins, as references with titles, revisions,
   hashes and verdicts. Not their contents. The member reads an object with
   its artifact or Git tools, at the exact reference.
4. **The message that mentioned it**, last.

How to use the room's tools is in the member's session instructions, which
the kernel records by digest when the session opens (kernel 4.6).

**A new member's first turn** gets parts 1, 3 and 4 and not the chat so
far. A reviewer that reads the planner's reasoning before the plan is less
independent, and a plan should stand on its own. The owner can tick
"include the conversation so far" when adding a member (decision 9).

**What the origin does and does not say.** The kernel shows the harness the
origin of the input in a frame the content cannot imitate. The origin names
who caused the turn. Part 2 quotes other members, so an input whose origin
is `owner` contains text the owner did not write. The room labels every
quoted entry with its author. An origin gives no authority in any case:
what the turn may do is decided by the session's grant and mode.

### 3.4 Tools

Four in-band tools, served by one provider.

| Tool | Class (kernel 3.11) | What it does |
|---|---|---|
| `room.post` | Effectful | Appends the caller's message. With `mention`, asks for one delivery. Returns `queued`, `held {reason}` or a refusal. |
| `room.pin` | Effectful | Pins an object by exact reference, optionally superseding an earlier pin. Refused if the reference does not resolve to those bytes. |
| `room.verdict` | Effectful | Records `approve`, `changes`, `reject` or `incomplete` on one pinned revision, optionally naming a pinned review document. |
| `room.read` | Read-only | Pages the transcript; lists objects, verdicts, members and the budget. |

**Every member's grant names the three effectful tools in its named-tool
overrides** (kernel 3.11). They are then allowed in every mode. A reviewer
in Ask can pin its review, record its verdict and hand back with no approval
card, and every other effect it attempts still asks. This requires that the
three tools are **not** marked "always asks" (decision 3): they write only
to the room's own store, inside the installation, and what they can cause is
bounded by the room's budget.

The provider knows the caller from the session identifier the kernel puts on
every invoke (row 4). A call from a session that is not a member is refused.

The owner's actions are not tools: post, add or remove a member, answer a
stop, continue, stop a member, stop the room, change settings. No tool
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
- **Independent** is `yes` when the reviewer's model family differs from
  the family of the member that pinned that revision, and the reviewer
  pinned nothing in that line. Otherwise `no`, with one of `same_family`,
  `author` or `family_unknown`. It is computed when the verdict is recorded,
  stored with it, shown on the badge and never editable.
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
| 5 | `@reviewer` | Records `approve` on revision 2, independent. Posts to `@builder`. | **Stop: start implementing** |
| 6 | The owner | Sees "Plan revision 2 is approved by `@reviewer`, independent. Start `@builder`?" Taps Go. | 0 |
| 7 | `@builder` | Clones, implements, pushes a branch, pins the commit. Posts to `@codereview`. | 1 |
| 8 | `@codereview` | Clones at that commit. Records `changes`. Posts to `@builder`. | 2 |
| 9 | `@builder` | Fixes. Pins the new commit, superseding the old. Posts to `@codereview`. | 3 |
| 10 | `@codereview` | Records `approve`. Posts to `@builder`. | 4 |
| 11 | `@builder` | Opens the pull request. | **Stop: the kernel asks the owner** |
| 12 | The owner | Approves. The pull request is opened and pinned. The automated reviewer reviews it as it does every pull request. | — |
| 13 | The owner | Merges, when the merge gate is clean. | **The owner's own act** |

By default the owner acts four times once the plan exists: starting the
review, Go, approving the pull request, and merging. With the start of
implementation pre-authorised, three.

### 3.7 Stage is shown, not stored

Each line of pins shows a chip computed from the log: `draft`, `in review`,
`changes requested`, `approved` or `approved, not independent`, and for
code `PR open` and `merged`. Nothing reads a chip to decide anything. There
is no stage variable and no pipeline.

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

**Pre-authorising the start.** One room setting: "start implementers
without asking when the post cites an object whose current revision has an
independent approval". It is checked from the log. When the condition does
not hold, the stop asks as usual. The setting shows in the room's header.

**Opening a pull request.** The member does it with `gh` in its own session.
That request reaches the session's relay and becomes an operation of that
session (kernel 4.7). The room does not gate it, holds no GitHub credential
and adds no card of its own. It requires one thing of the relay's policy,
which is not written yet: **creating a pull request asks the owner in every
mode** (section 5.4).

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
| **Waiting**: clears by itself | `recipient_busy`; `needs_owner`: something of a member's is waiting on the owner in the kernel's own list (an approval, an unknown outcome, a session that cannot take a turn or could not be shown quiesced; kernel 3.12) | The turn ends, or the owner resolves the item where it is shown |

**While anything in the room is waiting on the owner, no agent-caused turn
starts.** Members already working finish their turns. The owner's own
mention always routes.

**What this does not bound.** How long a member works inside one turn. That
is bounded by the member's own session: its content limit, its grant's
expiry and its request budget (kernel 3.8, 4.3).

## 5. On the kernel

### 5.1 Where it lives, and the boundary with the application

Rooms is **a module of the application's server and a view in its client**.
It is not a separate service. It adds no kernel method and holds no
credential.

| The application owns | Rooms owns |
|---|---|
| The owner-role kernel client: open a session, submit a turn, cancel, change a mode or the named-tool overrides, read and subscribe to events | Its own store: three tables (rooms, members, entries), outside the kernel's log |
| The gateway and authentication | The four room tools, as one tool provider |
| "Needs you": everything waiting on the owner, from kernel events | Routing a mention to one turn; the turn budget; the loop rule; the stop before implementation |
| The artifact and work-item providers; the library of agent profiles | The room view |
| Pull-request status, and the owner's merge action through the merge gate | |
| The phone shell, and each member's own chat view | |

What rooms needs from the application:

1. Submit a turn to a member's session, as the owner or naming the
   `room.post` operation that caused it.
2. A subscription to the state events of member sessions: session, turn and
   operation states. **Rooms reads no content events.**
3. Open a member's session from a profile when the owner taps Add, with the
   room tools in the grant's named-tool overrides and the room's
   instructions.
4. A place for the room's own stop in "Needs you", and the kernel's approval
   cards for a member shown inline in the room.
5. Artifact, commit and pull-request references that can be resolved to
   exact bytes, so a pin can be verified.

The module depends only on the kernel's published client. It has its own
line budget, checked in CI.

**The application's server is trusted.** It holds the owner's role and a
provider's role in one process. The kernel cannot tell which of the two a
request came through (kernel 3.5, 9). Rooms does not change that and does
not depend on it being otherwise.

### 5.2 Each kernel primitive used

| The room needs | Kernel primitive | Where |
|---|---|---|
| A member | A session with one grant, set when it opens | Kernel 1; rows S1, S2 |
| Adding a member | `session.open` by the owner, under the owner's role. **No `opened_for`:** that is for a session opened on behalf of an approved tool call, and here the owner opens it directly. | Kernel 3.5, rule 4 |
| An agent proposing a member (optional; slice 9, decision 8) | **`opened_for`.** A fifth tool, marked as opening a session, so it asks the owner in every mode. Its arguments are exactly the child's configuration. One approval opens one child. | Kernel 3.5, rules 1 to 3 |
| The room's tools without a card, in every mode | **Named-tool overrides** on the grant: the three effectful tools by exact name | Kernel 3.11 |
| The owner's mention | `turn.submit` by the owner's client: **origin `owner`** | Row T1; kernel 3.5 |
| An agent's mention | `turn.submit` naming the `room.post` operation: **origin `agent:<session>`**. The operation may have completed by then, so a delivery that waited still names its sender. | Kernel 3.5, "How `agent:<session>` is set" |
| Knowing who is posting, pinning or giving a verdict | The calling session's identifier on `provider.invoke` | Row 4 |
| Delivery to an idle or quiesced member | `turn.submit`; a quiesced session reopens | Rows T1, S8 |
| Delivery to a busy member | Wait for the **`turn.ended` event**, then submit. The room does not steer. | Kernel 3.12 |
| Who is working; what is waiting on the owner | **Events**: session, turn and operation states; the kernel's list of what needs the owner | Kernel 3.12 |
| No delivery made twice | A command identifier derived from the room, the entry and the recipient; a retry returns the original receipt. The submit names the session revision it expects and is repeated if that is stale. | Kernel 3.6, steps 4 and 6 |
| A member's limit on model use | **The session's budget**, changed by an owner command | Kernel 4.3, rows B1, B2, B5 |
| A limit under every room | **The daily cap**: off by default, set by the owner, counting requests run | Kernel 4.3; rows S1, S8, B1 |
| A member cannot wake itself | The manifest's tool list has no scheduling or background tool; a turn the kernel did not submit stops the session | Kernel 4.1; row T10a |
| Stop a member or the room | `turn.cancel`; `session.close` | Rows T4, S4 |
| The pull-request stop | An approval on the member's own relay operation | Kernel 4.7 (requirements only) |
| Merge | Not available to an agent session | Kernel 4.7 |

**One path for every delivery.** `room.post` writes the message and its
`delivery` entry in one durable step and returns. A single loop then submits
each delivery when its checks pass and its recipient is free. There is no
separate path for a recipient that happens to be idle.

### 5.3 Recovery: holds, unknown outcomes and restarts

The room accepts the kernel's recovery rules as they are. It shows them; it
does not work around them.

**The recovery hold** (kernel 5; row 3a). An override's allow can be turned
into an ask. After a member's turn ends with an effectful operation at
risk, that member's next effectful proposal asks the owner, and that
includes `room.post`, `room.pin` and `room.verdict`. A turn cancelled while
a tool with an effect was running is the common case. The cost is one tap
on that member's next room act. The member's chip shows the hold, and the
approval card shows the operations at risk, as the kernel supplies them. A
hold alone does not stop routing: the hold is released only by an approval,
and the member has to act for one to be raised.

**An unknown outcome** (rows 13, 18, 19, 28; row T1's guard). A session
with an operation whose outcome is unknown takes no new turn. For the
room's own tools this is made rare, and is resolved without the owner:

- The provider writes an entry and the operation's identifier **in one
  durable step**. A repeated invoke for the same operation returns the
  stored result and writes nothing.
- It answers every `provider.query` definitively. If the entry exists, the
  stored result. If not, it records that the operation was never applied,
  in one durable step, and answers `failed`; an invoke for that operation
  arriving later is refused. Either answer reconciles the operation (row
  18), and the member can take a turn again.
- Until then the member's chip shows it blocked, with the reason.
  Acknowledging (row 19) is the owner's fallback.

**The application's server restarts.** Running turns continue (kernel
3.12). A room tool call already sent waits for the provider to reconnect, up
to its deadline; past that it is reconciled as above. A room tool called
while the provider is away is denied `provider_unavailable`, and the model
can try again. The delivery loop resumes from the store, and its command
identifiers make a repeat harmless. Events are read again from the cursor.

**The kernel restarts.** Every session's processes and running turns end,
and nothing is re-run. The room holds, with reason `interrupted`.
Deliveries not yet submitted are held. Turns that ended are not submitted
again. The owner continues, and mentions again whatever should be redone.

### 5.4 What rooms asks of other work

**Of the kernel's core: nothing.** The table and rules of the kernel design
note are used as written.

| Of | What | Needed for |
|---|---|---|
| The kernel's tool table | The three effectful room tools are classed effectful and **not** marked "always asks" | Slice 1 (decision 3) |
| Admission of Claude Code | **The in-band tool route is shown to work** on the pinned version, with the calling session's identifier on the invoke. It has never been observed, and it is the first row of the mediation matrix (kernel 4.6). | Slice 1. Without it there is no room. |
| The relay slice | Creating a pull request asks the owner in every mode. Relay requests have no policy row yet. | Slice 8 |
| The relay slice | The reason for a budget refusal reaches the log. As the relay is built it cannot report one, so the owner sees only a failed turn (kernel 3.12). | The room showing `daily_cap` and `session_budget` |
| The relay slice | A separate GitHub identity for agent sessions (kernel 4.7) | Slice 8 |
| A Codex adapter | Section 5.5 | Slice 7 |
| The application | The five interfaces of section 5.1 | Slices 1, 5 and 6 |

### 5.5 Any engine: what the room needs of an adapter

The room has no engine-specific code. An engine is offered in the member
picker only when its adapter has passed admission, with evidence at its
pinned version, for these:

| # | The room needs | For Claude Code |
|---|---|---|
| A1 | Start a turn with content; end it; a reliable error flag on the result | Provided |
| A2 | The room's tools reach the kernel in-band, as that session | **Specified, never observed.** Section 5.4. |
| A3 | No turn the kernel did not submit | Provided (row T10a) |
| A4 | Every tool call with an effect is decided before it runs, or the adapter's weaker mediation level is **stated in the launch manifest** | Provided, within what Agent mode promises (kernel 4) |
| A5 | Usage is reported | Provided |
| A6 | The session is contained and can be shown quiesced | Provided on macOS |
| A7 | The model credential stays outside the session, behind a relay profile for that provider, with a request budget | Provided for Anthropic only |

For a second engine, two of these are new work and not translation: **A4**
needs a mediation level for each adapter in the launch manifest, and **A7**
needs a second provider in the relay. The orchestration proposal asks for
the same second provider, so it is one piece of work serving both.

Revision 3 had one more row: the final message of a turn, as an event. It
is gone with the mechanism that needed it.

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
- The owner approves a mock of this view before slice 5 is built.

## 7. Answers to the kernel author's findings on revision 3

| # | Finding | Answer in this revision |
|---|---|---|
| 1 | The conflict over the pull-request and merge stops is real | The third tier was not adopted. This revision asks for no kernel change. Opening a pull request always asks; merging is the owner's. Whether that is accepted is decision 1. |
| 2 | An origin for a delivery made later is taken as asked; one input with several authors is covered by the kernel's rule and one sentence | Both closed. An origin may cite a completed operation. With one delivery for each mention, an input has one cause; section 3.3 states what the origin does not say. The two asks that revision 3 withdrew stay withdrawn. |
| 3 | For Claude Code every adapter requirement is met except the in-band route, which is unproven | Section 5.5 says so. It is a named dependency of slice 1 (section 5.4). |
| 4 | Nothing marks a turn's final message, and unknown display content is dropped | The mechanism that needed it is deleted. Members speak through `room.post` (section 3.2; decision 2). |
| 5 | Other engines need a mediation level for each adapter and a second provider in the relay | Both are requirements on the adapter work (section 5.5). |
| 6 | Not handled: the recovery hold can turn an override's allow into an ask | Accepted and shown: section 5.3. Tested in slice 3. Now that a member speaks only through a tool, the hold applies to speaking too; that cost is stated. |
| 7 | Not handled: a session with an unknown outcome takes no turn, so a provider restart across a `room.post` deadline blocks the member | Section 5.3: one durable step, a definitive answer to every query, the member shown blocked meanwhile. Tested in slice 3. |
| 8 | "Never steer" is sound, but steering exists | Section 2.1, row 6: the room does not use it; the owner can, from the member's own chat. |

## 8. Guardrails

### 8.1 Enforced by the running room

| # | Guardrail |
|---|---|
| R1 | A turn budget for each room, counted from the owner's last act. Only the owner's act restarts it. |
| R2 | One loop rule: no progress between two members. |
| R3 | The daily cap, when the owner sets one, under every room. |
| R4 | The stop before an implementer starts. The pull-request approval and the merge are enforced below the room and cannot be reached around. |
| R5 | No tool lets an agent add a member, change a setting, continue or answer a stop. |
| R6 | An agent's mention is a structured field. Quoted text never routes. |
| R7 | Every turn the room causes has one causing entry, and its origin is in the kernel's log. |
| R8 | A verdict names a revision and is stale on the next. `incomplete` is a verdict. Independence is computed. |
| R9 | The room has no authority of its own and no credential. |
| R10 | While anything in the room waits on the owner, no agent-caused turn starts. |
| R11 | Every hold, wait and refusal has a reason from a closed list, in the transcript. |
| R12 | One action stops a member or the room. |

### 8.2 On building it

Two earlier attempts at this shape failed. The first built its own runtime
under the room. The second made joining a ceremony. Both landed a large
volume of code before one journey worked, with tests that passed on mocks.
These rules answer that.

| # | Rule |
|---|---|
| B1 | **Spec before code.** Nothing is built until the owner accepts this note. |
| B2 | **Walking skeleton first.** Slice 1 is one real journey on the real kernel. Nothing else lands until it is green. |
| B3 | **A line budget, checked in CI.** Server module 2,500 lines; view 1,500; three tables; four tools (five with slice 9). Raising a number is a reviewed change the owner approves. |
| B4 | **Tests exercise the real composition**: the real kernel, the real module, scripted harnesses. A test that passes while the journey fails is a defect in the test. |
| B5 | **One implementation stream**, one slice at a time. |
| B6 | **No new infrastructure**: no process, sandbox, credential store, scheduler or environment. |
| B7 | **A live model run names the model and the charged account first.** |
| B8 | **The room is not used to build the room** until the owner has accepted slice 5 on the phone. |

## 9. Implementation slices

Each slice fits one working session and ends with tests that pass in CI.
No slice makes a live model call in CI. Slices 1 to 4 and 6 run on the real
kernel with scripted harnesses.

**Before slice 1 can start** (decision 5): the kernel runs a session and a
turn, serves an in-band tool with the caller's session identifier, applies
named-tool overrides, accepts a submit that names an operation, delivers
state events from a cursor, and sends `provider.query`.

| # | Slice | Acceptance tests |
|---|---|---|
| 1 | **Walking skeleton.** The store; `room.post` and `room.read`; the owner's mention; one delivery; reading entries from a cursor. | The owner's mention causes exactly one turn, with origin `owner`. The member's post appears once, attributed by the calling session's identifier. A message with no mention causes no turn. A call from a session that is not a member is refused. A member in Ask posts with no approval, and another effectful tool call by it asks. A turn that ends without a post leaves one status entry with the turn's end reason. |
| 2 | **Agent routing and the turn budget.** `mention`; the delivery loop; waiting for a busy member; the budget; the loop rule; Continue and Drop. | An agent's mention causes one turn with origin `agent:<sender>`, also when the recipient was busy and the post had completed. A busy recipient gets the delivery once, after its turn ends. A fourth waiting delivery is refused. With the budget at 2, the third agent mention is held and Continue releases it. Two exchanges with no pin or verdict hold the next. `@name` in quoted or pasted text routes nothing. The module exposes no tool that changes a member, a setting or a hold. |
| 3 | **Recovery.** One durable step for each tool; the definitive query answer; restarts; the hold shown. | The provider is killed after an invoke and before its write, past the deadline: the operation reconciles `failed` with no owner action, a late invoke for it is refused, and the member takes its next turn. Killed after the write: it reconciles `completed`, with one entry and one delivery. The server restarts in the middle of several deliveries: none is lost and none repeated. The kernel restarts: nothing is re-run and the room is held `interrupted`. A turn is cancelled with an effectful tool running: the member's next `room.post` raises an approval that shows the operation at risk, and the room reports the hold. An acknowledged unknown outcome unblocks the member. |
| 4 | **Pins and verdicts.** `room.pin`, `room.verdict`, superseding, staleness, independence. | A pin whose hash does not match is refused. A pin that supersedes a pin that is not the latest is refused. A verdict on a superseded pin is refused and names the current one. A verdict goes stale when its pin is superseded. Independence is `no {same_family}` for two members of one family, `no {author}` for the author, and `yes` for two scripted members whose credentials state different families. `incomplete` satisfies no approval condition. |
| 5 | **The room view**, after the owner approves its mock. | Every element is drawn from entries and state events alone. The picker yields structured recipients. A reconnecting client shows the same room from its cursor. **Then the owner runs plan, review, revision and approval once on the phone**, with the models and accounts named beforehand, and says whether it is the experience asked for. |
| 6 | **Stops and "Needs you".** The stop before an implementer; Go, Not yet, the pre-authorisation; the wait on anything of a member's that needs the owner; stop a member; stop the room. | An agent's mention of an implementer not yet started is held and writes a stop; Go delivers it once. After Go, a further agent mention of that implementer routes. With the pre-authorisation on, the stop is skipped only when the cited object's current revision has an independent approval. While a member's approval is waiting, no agent-caused turn starts, and the owner's mention still routes. Stop cancels running turns and drops waiting deliveries. A member's mode changing away from Ask makes it not started. |
| 7 | **A second engine.** A Codex member, through the kernel's adapter. Depends on that adapter and on a second provider in the relay. | The adapter's admission evidence covers A1 to A7. The tests of slices 1 to 4 and 6 pass unchanged with a scripted Codex harness. A verdict by a member of the other family on a Claude member's pin is independent. An engine with no admitted adapter is not in the picker. |
| 8 | **The build cycle.** Commit and pull-request objects; the pull-request chip; the kernel's approval for opening a pull request shown inline. Depends on the relay slice and a GitHub identity for agents. | A commit pin is refused when the commit does not exist. Against the relay's stub: opening a pull request raises an approval in Ask, Agent and Auto, and nothing is sent before it is approved. A pull-request pin shows the gate state the application reports. No route by which a member session can merge exists. |
| 9 | **Optional: agents propose members** (decision 8). A fifth tool that opens a session, with `opened_for`. | The proposal asks the owner in every mode. One approval opens exactly one member, with the configuration that was approved. A second open for the same approval, or a different configuration, is refused. An override that names the tool is refused. |

Slices 1 to 4 and 6 depend only on the kernel and the application's
owner-role client. Slice 5 also needs the application's phone shell. Slices
7 and 8 are independent of each other; which comes first follows from which
kernel work lands first.

**Until slice 7 is accepted**, cross-family review continues by the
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
| 6 | The earlier implementation in the existing application. Revision 3 planned to delete nearly all of it, cluster by cluster. | (a) Leave it, stop all repair work on it, remove only the login pickers that lead nowhere, and retire it with that application; (b) run revision 3's deletion plan now | **(a)**. The new application replaces the old one whole, so deleting inside it buys little and risks an application still in daily use. |
| 7 | Defaults: 6 agent-caused turns since the owner's last act; one mention for each agent post; 3 deliveries waiting for a member. | (a) Start there; (b) other numbers | **(a)**. |
| 8 | Who adds members. | (a) Only the owner; an agent asks in the room and the owner taps Add; (b) an agent may propose a member, which the owner approves each time (slice 9) | **(a)** for now. (b) adds a tool and a slice for one tap saved. |
| 9 | A new member's first view. | (a) The objects and the message that mentioned it, with a tick box to include the conversation; (b) always the conversation so far | **(a)**. It keeps a first review independent. |
| 10 | The daily cap and rooms. | (a) The application offers to set a cap the first time a room is given a pre-authorisation or a budget above the default; (b) no prompt | **(a)**. The cap is the only limit under every room, and it is off until set. |

## 11. Risks in the direction itself

1. **The room is behind the kernel, and its main value behind a second
   adapter.** Until then it is a better way to run same-family work, and
   every verdict reads "not independent".
2. **Agent-to-agent routing is how work runs away.** It is bounded by
   counts, not by judgment. The budget is also the setting most likely to be
   raised late at night. The daily cap is the backstop, and it is off by
   default.
3. **A member that forgets to post.** With decision 2(a), a member that
   answers in prose and never calls the tool says nothing in the room. The
   status line makes that visible; the instructions and slice 5's phone run
   are what show whether it is rare enough.
4. **A room multiplies what waits on the owner.** Four sessions are four
   sources of approval cards, and an implementer in Agent mode asks for
   every shell command.
5. **Cost scales with members.** Each mention re-reads what was missed.
6. **Independence erodes in a group chat.** Section 3.3 guards a
   reviewer's first turn, not its fifth.
7. **"One room" is n sessions.** Any of them can be interrupted, run out of
   budget or need an acknowledgement. The room has to show that for each
   member, and section 5.3 is where it is most likely to be wrong.

## 12. Not verified, and not decided here

- **Nothing in this document has been run.**
- **The kernel design note is a proposal.** This revision was written
  against its revision 19 and cites rows that can still change. Sections 1,
  2, 3.5 to 3.9, 3.11, 3.12, the budget rows of 4.3, 4.7, 5, and 11.10 to
  12 were read. The rest was not.
- **The definitive `failed` answer to a query** (section 5.3) rests on a
  reading of row 18: that a provider may answer a query with a result for
  an operation it never applied. The kernel's author has not confirmed it.
  If it is refused, the fallback is the owner's acknowledgement.
- **The in-band tool route** has never been observed on any version of
  Claude Code. Everything here depends on it.
- **The relay's policy for requests with an effect is not written.**
  Section 4.3's pull-request stop is a requirement on it, not a fact.
- **Whether a Codex adapter can meet A2 and A3** is not known. Its protocol
  was not read for this note.
- **The application's design has no draft yet.** Section 5.1 is the
  boundary as the coordinating session confirmed it in outline. It was sent
  to the application's design session, which had not answered when this
  was written. The five interfaces are this note's statement of need.
- **The line budgets and default limits** are estimates.
- **Sizes and the state of the earlier implementation** are in revision 3
  and the forensic report, and were not measured again.
- **The author is the same model family** as the authors of the kernel
  design note and of revision 3. The review of this revision should not be.
