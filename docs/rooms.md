# Rooms: one group chat for the whole cycle

**Status: design, revision 21. The room service is not built.** The
client's side of the room view is being built against recorded entries,
in the shape section 5.6 proposes. The owner decided every question in section 10: decisions
1 to 10 on 2026-12-11, and decisions 11 to 17, the questions the room
view's mock raised, on 2026-12-22, when he also amended decision 1 for
pull requests in Auto mode. On 2026-12-31 he amended decision 5, so that
the view can land before the room service exists, dropped the line limits
(rule B3), set the default turn budget (decision 7) and asked for threads.
Decision 18 keeps his words on threads apart from the defaults chosen for
him. Before that the design was reviewed by an independent reviewer
of a different model family and by this repository's automated reviewer,
and every finding is answered in the text (section 7). Section 12 lists
what has not been verified.

**Two documents this one cites.** "The kernel design note" is the note as
its public copy in this repository, [`docs/kernel.md`](kernel.md), records
it: revision 27, accepted on 2027-01-01 (section 12 says what was read of it).
The copy keeps the note's section numbers and row names. Citations are by
section and row, such as "kernel 3.5" and "row T1". The owner decided on
2026-12-14 that this document cites that public copy, and it lands after
the copy does. Where this document says what the kernel does, the copy
governs. This document was written against revision 19; section 12 lists
where revision 20 says something different, and which parts of revisions
21 to 23 were read (of 21, only the grant to deliver: sections 5.1, 5.2, 9
and 12; of 22, only the class that opens a pull request; of 23, all of it).
"The application's design" is
[`docs/app.md`](app.md), in this repository.

## 0. The answer in ten lines

1. **A room is a group chat.** One conversation holds the whole cycle: idea,
   plan, review, revision, approval, implementation, code review, fix, pull
   request.
2. **Members are the owner and agents.** Each agent is its own kernel
   session, with its own account, engine, grant, mode and containment.
3. **A mention routes the message to that member.** The owner mentions from a picker. An agent
   mentions through a tool. A message with no mention costs nothing. The
   owner can open a **thread** on a message, and the agents he mentions
   there answer there (section 3.8).
4. **A member speaks in the room by calling `room.post`.** Nothing is copied
   out of a member's own chat.
5. **Shared objects are exact, immutable references**: an artifact revision,
   a commit, a pull request head. **A verdict is attached to an object
   revision**, and a new revision makes it stale.
6. **Agents hand work to each other inside a turn budget** the owner sets
   for each room and can change at any time. It is counted apart in the main
   list and in each thread. When it is used, that place waits for the owner.
   Every room rule is decided when a message is dispatched, not when it is
   posted.
7. **Three stops.** Starting an implementer is the room's own stop. Only
   the owner's tap opens it: no agent's approval does, and nothing
   pre-authorises it in version 1. Opening a pull request asks the owner
   in Ask and Agent mode, and in Auto mode an agent may open one without
   asking (decision 1, as amended on 2026-12-22): that is a required
   property of the kernel's relay slice, whose rule is written (kernel 3.11,
   revision 22) and not built, so nothing
   enforces it today. Merging is the owner's own act, through the merge
   gate.
8. **It needs no change to the kernel's core.** It uses sessions, turn
   origins, named-tool overrides, events, the session budget and the daily
   cap as the kernel design note states them. It needs one relay policy
   row for opening a pull request (section 5.4).
9. **It is small**: a module of the application and one view in its
   client. Three tables and four tools, each checked in CI. Neither the
   module nor the view has a line limit: the owner dropped both on
   2026-12-31 (rule B3).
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
| The room stops for the owner at effectful transitions (start implementing, open a pull request, merge) unless pre-authorised for that room | Section 4.3. Nothing is pre-authorised in version 1 (section 10, decision 1); a member in Auto mode opens a pull request without a stop (decision 1, as amended). |
| Each room has a configurable agent-to-agent turn budget, which can be changed while the room is running | Section 4.1 |
| Threads, as in Slack, and mentioning particular agents in a thread | Section 3.8 |
| Simplicity: delete a mechanism in preference to adding one | Section 2 |

## 2. What this design leaves out

This design could have had more mechanism. Each row is something that was
considered and left out. Most have a replacement that does the same job.
Three do not, and the table says so: section 4.7 states what is given up.
The owner accepted the first two (section 10, decision 7). The third came
with threads and is a default (decision 18).

| Left out | What does the job instead, or what is given up |
|---|---|
| Copying a member's final message into the room, which needs a kernel addition | `room.post` does the job |
| A kernel addition for a third policy tier, so that opening a pull request and merging could be pre-authorised | No pre-authorisation in version 1 (section 10, decision 1). Opening a pull request in Auto mode needs only a relay policy row that follows the member's mode (section 5.4), not a new tier; merging is never pre-authorised |
| The room building each member's input from the transcript | A delivery is the mentioning message alone, and the member reads what it missed with `room.read` (section 3.3) |
| The room's own delivery queue and loop | The application's session inbox, and its path for the owner's own messages (section 5.1) |
| A `read` or `write` capability set on a member in the room | The member's mode, read from the kernel |
| **A wall-clock limit on agent-to-agent work** | **Nothing equivalent.** The turn budget bounds how many agent-caused turns start, not how long they run (section 4.7; decision 7) |
| **A cap on members working at once** | **Nothing equivalent.** Several members can work at once, up to the turn budget of each place (section 4.7; decision 7) |
| **A bound on agents' turns across all the threads of a room** | **Nothing equivalent in the room.** Each place has its own count, and only the owner starts a thread (section 4.7). The daily cap is the backstop, and it is off by default |
| Two more loop rules (not converging, duplicate post) | The turn budget ends both, later than the rules would have |
| Fan-out by an agent (two recipients for each post) | One mention for each agent post; an agent that wants two reviews posts twice and spends two turns |
| Starting an implementer without asking when an agent's approval is independent | The owner's tap (section 4.3). Version 1 cannot establish that an approval is independent (section 3.5). |
| A computed claim that a review is independent | A verdict shows the reviewer's engine and the publishers' engines as facts, and is never recorded as independent (section 3.5) |
| A switch for each room that lets agents start implementers with no condition | Not built in version 1. It would let any agent in the room start any implementer there, whatever the review (sections 4.3 and 10). |
| A pause after a member's turn failed twice | The room never retries a turn. What a turn posted before it failed stays posted (section 3.2). |
| Finding identifiers and dispositions on a verdict | A verdict may reference a pinned review document |
| A room argument on the tools | A session is a member of one room |
| Open and closed runs | The budget counts agent-caused turns since the owner's last act in that place (section 4.1) |
| A stored stage that routing obeys | Stage is computed for display and drives nothing (section 3.7) |
| The room steering an agent's message into a running turn | It waits for the turn to end. The owner's own messages follow the application's one rule, which may steer, inside one place (section 3.8). |
| A thread inside a thread | One level. A thread hangs off a message of the main list |
| Agents starting threads | They answer in them. Only the owner starts one in version 1. One optional argument on `room.post` could add it later |
| A place argument on the tools that write | The place is the turn's, worked out from the kernel's events (section 3.8) |
| An unread count on each thread | The time of its last reply and "Needs you" (section 6). A count would need state that only the client has |

## 3. The design

### 3.1 Four nouns

| Noun | What it is |
|---|---|
| **Room** | One conversation: members, an ordered log of entries, and settings (the turn budget, which can be changed while the room is running). It may be linked to a work item. |
| **Member** | The owner, or an agent. An agent member has a handle (`@planner`), the profile revision it was added from, and one kernel session opened for this room. Its account, engine, model, model family and mode are the session's. |
| **Entry** | One line of the room's log, with a sequence number. Kinds: `message`, `pin`, `verdict`, `delivery`, `stop`, `status`. Each records its author, the entry that caused it, and the session and operation it came from. |
| **Object** | A shared reference: `artifact` (identifier, revision, SHA-256), `commit` (repository, SHA) or `pr` (repository, number, head SHA). It is pinned by a `pin` entry. Each pin also records the object's **publishers** (section 3.5). |

The log only grows. Objects, verdicts, what is waiting and the budget used
are all computed from it. There is no second copy to disagree with it.

**A thread is not a fifth noun.** It is the entries that name the same first
message (section 3.8). It adds no table and no tool.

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
| The owner | The composer's `@` picker. The recipients are data from the picker, never parsed from text. | The message is recorded in the room, and each mentioned member gets it as the owner's own input, unchanged, with origin `owner`. It goes by the application's one rule for the owner's messages (the application's design, section 4.5): a new turn if the member is idle; a steer if a turn is running, **that turn belongs to the place he posted in** (section 3.8), the member's harness can be steered and no earlier steer of that turn is pending; otherwise it waits at the gateway, in order within its place, and says what it waits behind. The turn budget of that place starts again when the room records the post. |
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
and links to the member's own chat. It is in the place the turn belongs to.

**A post outlives its turn.** A post is committed when the tool returns,
and its delivery can be dispatched at once. If the sender's turn fails
afterwards, the post and the turn it caused stay. The room never retries
the failed turn; the status entry shows that it failed.

**A busy member.** One turn at a time for each session (kernel 3.5). An
agent's message for a busy member waits in the application's session inbox
and is dispatched when the member can take a turn. A member has at most
three such messages waiting from its room, whatever places they are from. An
agent's post that would make a fourth is refused with `recipient_backlog`,
and nothing is written.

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
the kernel's records (kernel 3.5), in the words the application's design
gives each record (its section 4.5): waiting (held by the gateway, with
what it waits behind), sending (accepted), sent (written), read during
this turn (taken), read and now the next turn (became a turn), not sent
and going as the next turn (not delivered), not read (discarded), or
delivery unknown. A post that reached one of two members says so.

- **A steer from the room joins only a turn of its own place** (section
  3.8). In a chat, the owner's message may join any running turn. The
  application's design states both (its section 4.5).
- A steer joins the turn that is running. So one turn can take several of
  the owner's inputs, and the rule "one delivery, one turn" is for agents'
  mentions only.
- **One of the owner's steers is pending at a time.** A steer is pending
  from the kernel's acceptance until it is read, discarded or found not
  delivered, and the kernel refuses a second steer of the turn while one
  is pending. So the gateway holds the owner's next message, shown as
  waiting behind the first, and sends it when the first has an outcome or
  the turn ends (the application's design, section 4.5). One steer left
  unread when a turn ends becomes the member's next turn (row T10).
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
and allowed in every mode. In a turn of the main list it returns by
default:

1. **Where it is**: the room's name, the caller's own handle, the other
   members with their handles and roles, and that this turn is in the main
   list.
2. **Mentions of it**: the main list's messages that mentioned the caller
   since its previous delivery there, each with its author. This is also how
   a member tells a message that came through the room from one the owner
   wrote in the member's own chat.
3. **What it has missed**: the main list's entries since its previous
   delivery there, each with its author, up to a fixed size, with paging for
   the rest. Then one line for each thread: its number, the start of its
   first message when that message is open to the caller (below), and how
   many entries the member has missed in it.
4. **The objects**: the current pins, as references with titles, revisions,
   hashes and verdicts. Not their contents. The member reads an object with
   its artifact or Git tools, at the exact reference.

**In a turn of a thread** it returns by default:

1. **Where it is**, as above, with the thread's number.
2. **Mentions of it** in that thread since its previous delivery there.
3. **The thread**: its first message, when that is open to the caller
   (below), then the newest entries open to it that fit a fixed size, with a
   notice of how many were left out and a cursor to page them.
4. **The thread's own pins and verdicts**, and then the room's objects, as
   above.
5. **One line for each other place** the member has missed something in.

"Its previous delivery there" is its latest earlier delivery in that place,
or its joining if it has had none. So a turn in one thread does not mark
another place as seen. One optional argument names another place, the main
list or a thread, and pages that instead.

The member's session instructions, which the kernel records by digest when
the session opens (kernel 4.6), say to call `room.read` at the start of a
turn and to answer in the room with `room.post`. A member that does not
read still has the message; section 11 lists this as a risk.

**A new member** sees entries from the moment it joined, and the objects,
and not the chat before that. A reviewer that reads the planner's reasoning
before the plan is less independent, and a plan should stand on its own.
The owner can tick "include the conversation so far" when adding a member
(decision 9).

**For a thread that is older than the member**, that rule is narrower:

- **The owner's own mention of the member in the thread opens that whole
  thread to it**, from the first message. He is asking it to answer there,
  and the picker says so before he sends. It opens nothing else of the
  earlier conversation.
- **An agent's mention does not open it.** The member sees the thread from
  when it joined, with a count of the earlier messages that are not shown.
  The first message is one of those if it is older than the member, and
  then neither a turn in the thread nor the main list's line for it shows
  any of that message.

Which threads are open to a member is computed from the log, like
everything else.

**An origin gives no authority.** What a turn may do is decided by the
session's grant and mode.

### 3.4 Tools

Four in-band tools, served by one provider.

| Tool | Class (kernel 3.11) | What it does |
|---|---|---|
| `room.post` | Effectful | Appends the caller's message. With `mention`, creates one delivery. With `cites`, names one pin of this room by its entry number; the room checks that the pin exists and records the citation with the message. Returns that the message was recorded, or a refusal. It does not say whether the delivery will be dispatched (section 4.5). |
| `room.pin` | Effectful | Pins an object by exact reference, optionally superseding an earlier pin. Refused if the reference does not resolve to those bytes. The room records the object's publishers from the application's records; the caller cannot state them. |
| `room.verdict` | Effectful | Records `approve`, `changes`, `reject` or `incomplete` on one pinned revision, optionally naming a pinned review document. |
| `room.read` | Read-only | Returns what section 3.3 lists for the place of the caller's turn; pages the main list or a thread; lists verdicts and the budget. It writes nothing: "since its previous delivery" is computed from the log. |

**Every member's grant names the three effectful tools in its named-tool
overrides** (kernel 3.11). They are then allowed in every mode. A reviewer
in Ask can pin its review, record its verdict and hand back with no approval
card, and every other effect it attempts still asks. This requires that the
three tools are **not** marked "always asks" (decision 3): they write only
to the room's own store, inside the installation, and what they can cause is
bounded by the room's budget.

The provider knows the caller from the session identifier the kernel puts on
every invoke (row 4). A call from a session that is not a member is refused.
**It works out the place of the call from the turn that made it** (section
3.8). `room.post`, `room.pin` and `room.verdict` take no place argument, and
what they write is in that place.

**A refusal writes nothing to the room.** Its reason, from a closed list, is
the tool's result: the kernel records it as that operation's result and the
member's own chat shows it. So a member cannot fill the room's log with
refused calls.

The owner's actions are not tools: post, open a thread, add or remove a
member, answer a stop, continue, cancel a turn, stop a member, stop the
room, change settings. No tool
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
| 11 | `@builder` | Opens the pull request. | **In Ask or Agent mode, stop: the kernel asks the owner.** In Auto mode, no stop |
| 12 | The owner | In Ask or Agent mode, approves. The pull request is opened and pinned. The automated reviewer reviews it as it does every pull request. | — |
| 13 | The owner | Merges, when the merge gate is clean. | **The owner's own act** |

By default the owner acts four times once the plan exists: starting the
review, Go, approving the pull request, and merging. With the builder in
Auto mode, three: the pull request opens without his tap.

### 3.7 Stage is shown, not stored

Each line of pins shows a chip: `draft`, `in review`, `changes requested`,
`approved`, and for code `PR open` and `merged`. The chips of documents are computed from the room's log.

**The state of a pull request and its current head come from the
application's pull-request watch, recorded into the room's log** (decision
16). Each state the watch observes for a pinned pull request (its head,
its gate state, merged or closed) is an input the room records as an entry.
The header's pull-request line shows the latest; the inline entries show
each change. Merging is the owner's act; the room records it when the watch
observes it. A pull-request pin records one head.
When the live head no longer matches it, the pin's verdicts are shown as
stale, as if the pin had been superseded, until someone pins the new head.

Nothing reads a chip to decide anything. There is no stage variable and no
pipeline.

### 3.8 Threads

The owner can reply to a message of the main list in a **thread**, and
mention particular agents there. They answer in the same thread.

**A thread hangs off one message, its first message.** Every reply carries
that message's number in one optional field, `thread` (section 5.6). The
first message must be a `message` of this room that has no `thread` itself,
so a thread never has threads inside it. A thread has no other record: it
exists from its first reply.

**Routing does not change.** Only the mentioned members get the message. A
reply that mentions nobody starts no agent, not even the author of the first
message.

**Only the owner starts a thread** in version 1. An agent answers in a
thread when its turn belongs to one.

**A turn belongs to one place: the main list, or one thread.** It is the
place of the message that started the turn, and it never changes.

- What a member posts, pins or records in a turn is in the turn's place. So
  an agent that was mentioned in a thread answers there without naming it,
  and an agent it mentions there gets a turn in that thread too.
- A turn that no room message started, such as one the owner starts in the
  member's own chat, belongs to the main list.
- A steer that was left unread and becomes the next turn (row T10) has the
  place of its own message.
- A message the owner writes in the member's own chat follows the
  application's rule and may join any running turn. It does not change the
  turn's place.

**The room works the place out from the kernel's events, with no change to
the kernel.** An operation's event names its turn. The first event of a turn
names the command that caused it, and for a room message that command is an
attempt of an agent's delivery or of the owner's post. Which event is the
first depends on the member's session:

- **The session is open:** it is the turn's start, `turn.started` (row T1).
- **The session is quiesced**, as it is after a Stop: the turn waits while
  the session reopens. Its first event is `turn.waiting`, which names the
  command (rows T1, S8). The `turn.started` that follows has the same turn's
  ID and names no command, because the adapter caused it (row S2).
- **A steer became the turn:** no command started it. The turn's ID is the
  steer's ID (row T10), and the steer's own, earlier event, `turn.steer`,
  names the command.

Services get these events from the gateway, without content (interface 2 of
section 5.1).

- **Services keep what they need when they apply an event**, in the same
  write as their cursor: which command each pending steer came from, the
  member's latest turn and its place, from the moment that turn waits or
  starts, and which of the room's tool operations belong to that turn. This is kept with the member, so it needs
  no fourth table. The events may not be there to read again.
- **If the place is not known yet, the tool call waits**, for a short,
  configured time that is less than its deadline. The call and the events
  come over different connections, so the call can arrive first. Or the room
  may not have recorded the owner's post yet (section 3.2: its two effects
  can finish in either order).
- **If it is still not known, the call is refused** with `place_unknown`,
  and nothing is written. This holds for all four tools. An entry is never
  recorded in a place that was guessed.
- **Events can be lost to services.** If the kernel's log was rotated while
  they were away, the gateway sends each session's current state in place of
  the old events. That names the running turn, and neither the command that
  started it nor its operations. A turn that services had already recorded
  keeps its place. For one that they had not, they look for an attempt of
  the inbox that recorded that turn; if there is none, the turn's place
  stays unknown, and its room calls are refused until the next turn. A call
  whose own event was lost is refused too, and the member can call again.
- So a command for an owner's post must be recognisable as one. Otherwise a
  post that is not recorded yet would look like a message from the member's
  own chat (section 5.4).

**The owner's post in a thread.** Before the gateway stores the post, it
checks that the first message is one a thread can hang off, and refuses the
post if it is not. Then the post goes to each mentioned member:

- **It joins a running turn only when the gateway can show that the turn
  belongs to the same place.** If the turn belongs to another place, or the
  gateway cannot tell, the post waits. The same holds for a post in the main
  list while the member works in a thread. This is narrower than the rule
  for a chat, where any running turn may be joined (section 3.2).
- **The gateway keeps one list for each member, in the order he sent, and
  the first message that can go now goes** (the application's design, section
  4.5). When the member is free, that is the first in the list. While a turn
  runs, it is the first that may join that turn, and the others keep their
  place. So the posts of one place never pass each other, and a post for the
  running turn's place may pass posts for other places. Otherwise "stop,
  wrong file" would wait behind a question he asked in another thread.

**What each place has, and what stays the room's:**

| Each place has its own | The room has one |
|---|---|
| Window and count of the turn budget (section 4.1) | The number the counts are compared with |
| Loop rule (section 4.2) | Members, their modes, and which implementers were started |
| `turn_budget` and `no_progress` holds (section 4.5) | Every other hold, and what blocks on the owner |
| Order of its waiting messages | The limit of three messages waiting for a member |
| | Objects and their verdicts: a pin made in a thread can be cited, reviewed or superseded anywhere in the room |

**A thread separates what is shown, not what is remembered.** A member is
one session with one memory. What it read in one thread it still knows in
the next, and may repeat there. A thread is not private either: every member
can read it with `room.read`, within section 3.3's rule for what is older
than the member.

## 4. Bounds on agent-to-agent work

Every limit is enforced from recorded facts. None is a sentence in a prompt.

### 4.1 The turn budget

**The budget limits the number of agents' deliveries dispatched in one place
since the owner's last act there.** A place is the main list or one thread
(section 3.8). The owner's acts are: a post with a mention, Continue, and Go
on a stop. Each starts a new **window** with a count of zero, when the room
records it. Not yet and Drop are his taps too, and they start no window
(section 4.5). Changing the number is also his act, and it starts none
(below).

**Each place has its own window and count, and all of them use the room's
one number.** A mention starts a window in the place it was posted in, Go in
the place of its stop, and Continue in the place that was held. Continue on
a hold of the whole room starts one in every place that has no hold of its
own. With one shared count, threads that run side by side would use up each
other's turns, and each message of the owner in one thread would reset the
guard against runaway work in another.

**A slot is taken at dispatch, not when the post is made**, and it belongs
to the window it was taken in, in its delivery's place. The dispatch check
(section 4.5) takes one slot in the same durable step that freezes a new
attempt's command. So two deliveries that wait for one remaining slot cannot
both be sent.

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
| **Agents' deliveries dispatched in the current window of one place** | One number for each room, by the owner, when it is created or at any time later | 12 | The next delivery there is not dispatched and that place is **held**. It shows "Turn budget used. Continue?" |
| Mentions in one agent post | Fixed | 1 | The post is refused |
| Deliveries waiting for one member | Fixed | 3 | The post is refused |
| Model requests for one member session | The session's budget, changed by an owner command (kernel 4.3, row B5) | The profile's | The relay refuses; the turn ends as the harness reports it |
| **Model requests in a day, for the whole installation** | The kernel's daily cap. **Off until the owner sets it** (kernel 4.3). | None | No session opens or reopens, and running sessions' requests are refused, until the next day or until the owner raises it |

**The default is 12, and the owner can change the number at any time**, also
while members are working (decision 7). The change is one durable step in the
services' store, so it is ordered against the dispatch check that takes a
slot. It applies to every place at once.

- **Raising it above a place's count** ends that place's `turn_budget` hold,
  if it has one, and its waiting deliveries go through the check in order,
  at once. It starts no new window: the count and the loop rule go on from
  where they were. It ends no other hold. It promises no dispatch: a
  delivery can fail another check, or find that the one before it took the
  last new slot, and hold the place or the room again.
- **Lowering it to a place's count or below** stops the next new attempt
  there: that attempt fails check 8 and the place is held. It recalls
  nothing. An attempt that is already frozen or handed over goes on, and one
  whose answer was lost is still recovered, because recovery does not run
  check 8.

**The room shows the daily cap only when one is set.** With no cap, many
rooms that are each inside their own budgets are unbounded together. The
application offers to set a cap the first time a room's budget is raised
above the default (decision 10).

### 4.2 One loop rule

If, **in the current window of one place**, two members have exchanged two
agent-caused turns and neither has pinned anything or recorded a verdict
there since the first, the next delivery between them in that place is not
dispatched and the place is held, with reason `no_progress`. The owner
continues or drops it.

**The exchanges are counted like the budget: in each place, since the
owner's last act there** (section 4.1). Continue starts a new window, so the
count starts again and the held delivery is dispatched. The rule can hold
the place again only after two more exchanges with no pin and no verdict in
that new window.

**An attempt is never counted against itself.** When an attempt is
recovered (section 4.5), the turn it may itself have started is left out of
the count. Otherwise a delivery that passed as the second exchange would
fail its own recovery.

### 4.3 The three stops

| Stop | What triggers it | Who enforces it | Can it be pre-authorised for a room? |
|---|---|---|---|
| **Start implementing** | An agent's delivery is about to be dispatched to an **implementer**: a member whose mode is not Ask at that moment, and which has not yet been started in this room | The room, in the dispatch check. The room is held and a `stop` entry is written. | **No**, in version 1 (section 10, decision 1). |
| **Open a pull request** | A member's session in Ask or Agent mode opens a pull request. In Auto mode there is no stop (decision 1, as amended on 2026-12-22). | **Not enforced by anything that exists today.** It is a required property of the kernel's relay slice, which is not built. The kernel's policy table has the row since revision 22 (`R-pr-open`, kernel 3.11). When it is built, the room shows that approval inline. | **No.** It follows the member's mode, which the owner sets. |
| **Merge** | — | Nobody but the owner can merge: the kernel's design refuses merge routes for agent sessions (kernel 4.7). The room shows the pull request's gate state; the merge is the owner's action in the application. | **No.** |

**Starting an implementer.** A member whose mode is Agent or Auto can make
changes without asking. Handing it work is the transition the owner wants to
see. An implementer is started when the owner mentions it or taps Go. Once
started it stays started, and agents can route to it within the budget: the
fix rounds of section 3.6 do not stop again. The owner can reset it. If a
member's mode later changes away from Ask, it counts as not started.

**The stop card offers Go and Not yet.** Go starts the implementer and
releases the delivery that raised the stop. Not yet drops that delivery and
changes nothing else. Section 4.5 says what each does to the room's hold. A
stop raised in a thread holds the whole room, like any other stop.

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

**Nothing pre-authorises this stop in version 1.** The owner's tap starts
each implementer, once in each room. Two other forms were considered and
left out:

- **Opening on an agent's approval.** Version 1 cannot establish that an
  approval is independent (section 3.5): the records it has show who
  published an object, not who made it. A gate that rests on them could be
  opened by one agent importing another's work.
- **A switch for each room, with no condition.** It would be the owner's
  own standing approval, and it claims nothing false. It is also broader
  than it sounds: with it on, any agent in the room could start any
  implementer there, whether the cited object was approved, rejected or
  never reviewed. It is one flag to add, if rooms show that the taps cost
  more than that risk.

**Opening a pull request.** The member does it with `gh` in its own session.
That request reaches the session's relay and is to become an operation of
that session (kernel 4.7). The room does not gate it, holds no GitHub
credential and adds no card of its own. It requires one thing of the
relay's policy: **creating a pull request asks the owner in Ask and Agent
mode, and is allowed without asking in Auto mode** (section 5.4; decision
1, as amended on 2026-12-22). Until the relay slice provides that, this
stop does not exist. In Auto the kernel's policy does not ask before a push
that only creates or updates branches (`R-push`, kernel 3.11 and 4.7.2), so
a branch can be pushed without a tap. A push that deletes a branch or
touches a tag asks in every mode, one that changes the protected ref is
refused, and a recovery rule can still make any push ask (kernel 3.11). In
Ask and Agent the push and the pull request each ask. Merging stays the
owner's act, through the merge gate, in every mode.

### 4.4 What an agent cannot do

Add or remove a member. Change the budget or a setting. Change any member's
mode or grant.
Continue a held room or a held thread.
Answer a stop. Start an implementer. Start a thread, or choose the place its
post goes to. Mention two members in one post. Route by writing text.
Schedule anything: a room never wakes itself.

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
| 2 | Neither the room nor the delivery's place is held | The delivery waits for the hold to end |
| 3 | Nothing in the room is blocking on the owner (below) | It waits, `needs_owner` |
| 4 | If the recipient is an implementer now, the delivery cites a pin | Dropped, `cite_required` |
| 5 | If the recipient is an implementer now and its engine's mediation is weaker than complete, the owner has allowed that for this room (section 5.5) | Dropped, `weak_mediation` |
| 6 | The recipient is not an implementer that has yet to be started (section 4.3) | The room is held, `start_implementing`, and a `stop` entry is written |
| 7 | The loop rule, in the delivery's place (section 4.2) | That place is held, `no_progress` |
| 8 | A budget slot is free in the current window of the delivery's place (section 4.1) | That place is held, `turn_budget` |

When all eight pass, the slot is taken and the attempt is frozen, in that
one step.

**An attempt goes through four states, and they are kept apart.**

| State | What it means | What can happen to it |
|---|---|---|
| **Frozen** | The check passed and the command is stored. It has not been given to the connection to the kernel. | It can be **withdrawn**, and then it is never sent |
| **Handed over** | Recorded, in a durable step of its own, immediately before the command is written to the connection. That step reads the attempt and its delivery again: if the delivery has been dropped, or the attempt was withdrawn by a hold that recalls (below), nothing is written. | From here it cannot be withdrawn. It may reach the kernel. |
| **Answered** | The kernel admitted it, with the turn it started, or refused it, with its reason | A refusal ends the attempt. A later attempt is a new one. |
| **Unknown** | Handed over, and no answer | It may have been admitted, or may still be. Section 4.6 says how it is settled. |

Withdrawing a frozen attempt and handing one over are steps in the same
store, so one comes first. An attempt whose hand-over was recorded and
whose write may or may not have happened is unknown, never withdrawn.

**Two kinds of hold, and only one recalls.**

- `stopped` and `interrupted` come from the owner's Stop and from a kernel
  restart. They **recall**. The durable step that records either hold
  withdraws every frozen attempt of the room, whoever it is for, in that
  same step. Withdrawal is final: Continue does not revive a withdrawn
  attempt. While the hold stands, check 2 fails for new attempts and for
  recoveries alike, so nothing is handed over, for the first time or
  again. An attempt that was already handed over is never relabelled
  withdrawn: it is unknown (section 4.6).
- `turn_budget`, `no_progress` and `start_implementing` are raised by the
  check, for a delivery that did not pass it. The first two hold only that
  delivery's place, and the third holds the whole room. They stop new
  attempts there (check 2). They recall nothing: an attempt that passed the check before
  the hold is handed over, and is recovered if its answer is lost. A hold
  raised for one delivery does not cancel another that was already allowed.
- `kernel_refused` is raised by a kernel refusal that is the kernel's or
  the backend's, not the recipient's (the refusal table below). It stops
  new attempts like the three above and, like them, recalls nothing.

**A withdrawn attempt is never sent, and gives its slot back**, once, in
the window it was taken in (section 4.1). If its delivery was dropped, that
is the end of it. If not, the delivery waits like any other in a held room:
after the owner's Continue it gets a new attempt, through all eight checks,
and Drop discards it.

**Two ways of asking the check.**

- **A new attempt**: the first for a delivery, or the next after a
  definitive refusal that lets the delivery go on (the list below). All
  eight checks. It takes a slot.
- **Recovering an attempt** that was handed over and has no answer. Checks
  1 to 7 run again, against the state now, and the attempt itself is left
  out of what they count: check 7 does not count the turn this attempt may
  have started (section 4.2). Check 2 fails for a recovery only when the
  hold recalls, that is `stopped` or `interrupted`. Check 8 does not run:
  the attempt keeps the slot it holds. If they pass, the same frozen command is handed over
  again, exactly. If they do not, nothing is sent and the attempt stays
  unknown.

**What a kernel refusal does to the delivery.** A definitive refusal
always ends its attempt, which releases its slot once (section 4.1). The
refusal code, from the kernel's closed list (kernel 3.5), then decides
whether the delivery goes on, and if so what it waits for. Every code is in
exactly one row; every wait and hold has its reason from the closed lists
below (R11) and a named event that makes the next attempt:

| Refusal code | The delivery | Shown as | Its next attempt, a new one through all eight checks, is made when |
|---|---|---|---|
| `stale` | Waits | `state_behind`: the application's record of the recipient is behind the kernel's | The application's recorded revision for the recipient differs from the one the refused attempt named, whether it was recorded before the refusal came back or after: at once if it already differs, otherwise on the state event that changes it. The next attempt names that revision |
| `busy` | Waits | `recipient_busy` | The recipient's turn ends or its state changes (kernel 3.12), and its current state is read again (section 5.2) |
| `unavailable` | Waits | `needs_owner`: a member that could not be shown quiesced blocks on the owner (below) | The recipient's state event shows it no longer `unavailable` |
| `outcome_unknown` | Waits | `needs_owner`: an unknown outcome blocks on the owner (below) | That operation's outcome is recorded, or the owner acknowledges it |
| `capacity`, `reservation`, `self_test`, `identifier_unavailable` | Holds the room: these are the kernel's or the backend's, not the recipient's, so no event of the recipient would end them | Held `kernel_refused`, with the code | The owner taps Continue |
| `storage_failed` | Holds the room: the kernel is stopping | Held `interrupted`, as for a kernel restart | The owner taps Continue, after the kernel is back |
| `forbidden`, `revoked`, `closed`, `budget`, `limit`, `unsupported`, `harness_not_admitted`, `markers`, `invalid`, `mismatch`, and any code not named in this table | **Ends** | Dropped, with the kernel's reason | Never by itself. The others go on; a later mention is a new delivery. |

A refusal never makes the next attempt by itself: every next attempt waits for its named event or the owner's tap, so nothing loops, `stale` included. So a
member whose `deliver` the owner withdrew (`forbidden`, section 5.1) or
whose budget is spent (`budget`, below) costs one attempt per mention and
no more. A code the kernel adds later ends the delivery until this table
names it.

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
that was never started. The kernel does not refuse it: a mode change
makes a new policy revision, and is not among the things that move the
session revision the command names (kernel 2).
Closing this needs the kernel to refuse a command when the mode it was
decided under has changed, which this design does not ask for.

Two kinds of wait, and one closed list of reasons for each. `turn_budget`
and `no_progress` hold one place, the main list or a thread. Every other
hold is of the whole room. A hold of the room and holds of single places can
stand together, and each ends on its own.

| Kind | Reasons | How it ends |
|---|---|---|
| **Held**: the whole room or one place, until the owner's act in the room | `turn_budget`, `no_progress`, `start_implementing`, `interrupted` (the kernel restarted, or refused `storage_failed` because it is stopping), `stopped` (the owner stopped a member or the room), `kernel_refused` (a refusal that is the kernel's or the backend's, with its code) | The owner's tap on the hold: Continue, Go, Not yet or Drop. For `turn_budget` only, also his raising the number. The next table says what each does |
| **Waiting**: clears without a tap in the room | `recipient_busy`; `held_by_owner`: the owner stopped that member in its own chat, which holds its inbox until he lifts it; `needs_owner`; `state_behind`: the kernel refused an attempt `stale` and the application's recorded revision for the recipient is still the one refused | The turn ends, the owner lifts the hold, the owner resolves what is blocking where it is shown, or a state event shows the newer revision. The room does not route around any of them. |

**How a hold ends.** By the owner's tap on it, or, for `turn_budget` only,
by his raising the number. Nothing else ends one. Which taps the room offers
depends on the reason:

| Tap | Offered on | What it does |
|---|---|---|
| **Continue** | `turn_budget`, `no_progress`, `interrupted`, `stopped`, `kernel_refused` | Ends the hold and starts a new window: in the held place, or, on a hold of the whole room, in every place that has no hold of its own. The waiting deliveries then go through the check in order. |
| **Go** | `start_implementing` | Marks that implementer started in this room, ends the hold and starts a new window in the place of the stop. The delivery that raised the stop then goes through the check with the others, in order. |
| **Not yet** | `start_implementing` | Drops the one delivery that raised the stop, so this tap starts no turn from it. It changes nothing else: not whether the implementer is started, not the window, not any count. The hold ends, and the other waiting deliveries go through the check in order. |
| **Drop** | Every hold | Discards every waiting delivery of what is held, the whole room or that one place, and ends the hold. No new window starts, so a budget that was used is still used. It sits on the hold card or the information line next to Continue, and asks for a confirmation first (decision 12). |
| **Raising the number** (a setting of the room, not a tap on the hold) | `turn_budget`, in each place whose count is below the new number | Ends that hold and starts no new window (section 4.1). The waiting deliveries then go through the check in order. The end of the hold is recorded as caused by the change. |

- **Only Go releases the delivery behind a `start_implementing` hold.**
  Continue is not offered on that hold: the delivery would fail check 6
  again.
- **Not yet answers one delivery and changes no other state.** If nothing
  else has started the implementer, it is still not started, and another
  delivery to it, waiting or later, fails check 6 in its turn and raises a
  new stop. If the owner has started it himself in the meantime, it stays
  started, and a later delivery to it passes check 6.
- **A waiting delivery has no window of its own.** A slot is taken at
  dispatch (section 4.1). So whatever ended the hold, each remaining
  delivery is checked against the current window of its place and against
  every check as it stands then. One that fails check 6, 7 or 8 is not
  dispatched and holds the room or its place again, with that check's
  reason. Ending a hold promises
  no dispatch.
- **"In order" is within a place.** Deliveries of one place are tried in the
  order they were made. One that waits in a held thread does not keep back
  a later one from another place, even when both are for the same member.
- **A tap ends that hold and nothing else.** Another hold, what blocks on the
  owner (below) and a member's `held_by_owner` are not changed by it.
- **The answer to a stop is recorded** as a `status` entry caused by the
  `stop` entry. No member is given a turn by it; members see it with
  `room.read`.
- **The owner's own post does not end a hold.** It routes his message and
  starts a new window in its place (section 4.1). A hold there, or of the
  room, stays and shows its reason, though the count is zero. If he mentions the implementer himself
  while its stop is open, the implementer is started (section 4.3). The
  card stays open for the delivery that raised it: Go releases it, Not yet
  drops it, and neither changes that the implementer is started.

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
| **Cancel a turn** | Nothing else changes in the room | `turn.cancel` (rows T4, T5). In the room, the composer's Stop does this for each member's current turn and nothing more (decision 11); in a thread, only for the turns that belong to that thread. In the member's own chat the application's Stop does this and also holds that member's inbox until the owner lifts it. | The session stays open. **Processes the interrupted tool started may still be running** (kernel 3.5). This is "stop talking", not "stop working". |
| **Stop a member, or the room** (the Stop in the room's header or Chat settings, labelled apart from the composer's: decision 11) | The room's step below, and a request to restart each stopped member's instance, by the owner's command | The restart command. When the kernel admits it, the turn is cancelled and the session stops; containment then ends every process of it, or reports that it could not (rows T4, S4, S5, S6). | Each member shows what has been observed of it, below. Continue lifts the hold; a stopped member reopens at its next delivery (row S8). |
| **Remove a member**, or close the room | As stop, and the member leaves the room | `session.close` (row S9). Final. | The member cannot be started again. Its entries stay. |

**The room's step.** One durable step, taken before any restart is
forwarded:

- the room is held, with reason `stopped`;
- every delivery to a stopped member that has not been delivered is
  dropped;
- **every frozen attempt in the room is withdrawn**, whoever it is for
  (section 4.5). A delivery to a member that was not stopped is not
  dropped: it waits, and gets a new attempt after Continue.

After it, nothing that had not already been handed to the kernel can be
sent. A dropped delivery fails check 1 for ever and a held room fails check
2, so no new attempt is frozen. No frozen attempt is left to hand over: the
step withdrew them all, and a withdrawn attempt is never sent, also after
Continue. A delivery not yet given to the inbox is never given, and a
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

**An unknown attempt that fails its recovery check is never repeated to
find out.** The recovery check is checks 1 to 7 as section 4.5 gives them
for a recovery. A dropped delivery and a room held `stopped` or
`interrupted` fail it. So do a pending approval on any member, a recipient
that has become an implementer not yet started, and the loop rule.
Repeating a command whose first copy never arrived would start a turn the
room does not allow now. While the check fails, the command is repeated
only after its session's revision has been observed to move, when repeating
can no longer admit it. If the check comes to pass again, because what
failed has cleared, ordinary recovery applies.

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

**The same after a kernel restart.** The room is held `interrupted`, and
the step that records it withdraws every frozen attempt, as a stop does. An unknown attempt is settled at once: a
command handed to a connection of the earlier kernel can no longer be
admitted, and whether it was is read from the session's revision. If the
revision moved, repeating the command returns its receipt or is refused as
stale. If it did not, the command was never admitted.

**Stopping does not settle a room tool call that had already been sent.**
It stays visible on the member until it has a result, is found unknown and
reconciled (section 5.3), or the owner acknowledges it. A post committed
before the stop stays in the room; its delivery was dropped with the rest.

### 4.7 What the room does not bound

A wall-clock limit on agent-to-agent work and a cap on members working at
once were considered and left out. The counts that remain do not do the
same job. These are limits the design does not have:

- **No bound on elapsed time.** The turn budget counts turns that start. It
  says nothing about how long one runs. A session's content limit and
  request budget count content and requests, not time (kernel 3.8, 4.3). A
  grant's expiry is optional (kernel 3.6).
- **No bound on members working at once.** One mention for each post limits
  a post, not a turn: a member can post several times in one turn, each
  spending one turn of the budget. So up to the whole budget of each place
  can be working at once, plus whatever the owner started directly.
- **No bound on the room as a whole.** Each thread has its own count. With
  many threads, up to the number of places times the budget can run with
  nobody watching. What limits it is that only the owner starts a thread,
  and that each new window needs his act. The daily cap is the backstop, and
  it is off by default.
- **The owner's act restarts the count while work continues.** A mention by
  the owner starts a new window in its place even if members are still working from
  before, and a delivery dispatched before it can still start after it.
- **Processor and process use are not rationed.** The kernel can end a
  session; it cannot ration one (kernel 3.8).
- **No bound on spend unless the owner sets one.** The daily cap is off by
  default.

What does hold, and no more than this:

- **At most the budget of new attempts is allocated in one window of one
  place.** If the owner changes the number during the window, the bound is
  the highest value it had in that window. A recovered attempt reuses its slot. An attempt allocated in an earlier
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
Neither would end a turn that is already running. The owner accepted the
limits above (section 10, decision 7).

### 4.8 One member's words are another's input

A member acts on the message that mentioned it and on what `room.read`
returns: other members' posts. Those posts can repeat text the member read
somewhere else, such as a document, a pull request or a web page. **An
implementer, whose mode is Agent or Auto, acts on that text without
asking.** So text passed between members is a route by which injected
instructions can reach a session that asks for fewer approvals.

**A thread is no barrier to this.** A member carries what it read in one
place into the next (section 3.8).

**The room cannot tell an instruction from injected text, and does not
claim to.** What bounds the damage is below the room:

- the implementer's containment and its grant: its write roots, and the
  repositories its token can reach (kernel 4.6, 4.7). This is set when the
  member is added, and it is the limit that matters most;
- opening a pull request asks the owner unless the member is in Auto
  mode, and no agent session can merge: every merge goes through the merge
  gate and is the owner's act;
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
  owner's tap does, so injected text cannot talk its way past that stop by
  producing an approval.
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
owner's post, and his Continue, Go, Not yet, Drop and the hold of a Stop, reach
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
     member, including every outcome of a steer (section 3.2). A post in a
     thread names its first message; the gateway checks it, and steers only
     a turn of the same place (section 3.8).

2. **State of member sessions**, without content: session, turn and
   operation states, including what is waiting on the owner, the mode,
   which turn each operation belongs to, and which command started each turn
   or sent each steer (section 3.8).
   **Settled.** The gateway, which reads every session, forwards member
   sessions' state to services, and the kernel's read rules do not widen
   (kernel 3.6, step 6). That is also where services get the session
   revision a delivery must name. The grant to deliver below gives no
   read.
3. **Opening a member's session** from a profile when the owner taps Add,
   as the owner's command, with the room tools in the grant's named-tool
   overrides, the room's instructions, and **the grant to deliver** (next
   paragraph after this list).
4. A place for the room's own stop in "Needs you", and the kernel's approval
   cards for a member shown inline in the room. **The owner's Stop as one
   recorded request**: the hold and one restart command for each member,
   forwarded by the gateway, with each answer recorded (section 4.6).
5. Artifact, commit and pull-request references that can be resolved to
   exact bytes, so a pin can be verified, **and to who published them**,
   from the application's records and never from a member (section 3.5).

**A member's session must let the room deliver to it.** Revision 21 of
the kernel design note (kernel 3.5, and the owner's decision E1, kernel
14.17) admits a submit or a steer from a service or a provider only
to a session where that name holds `deliver`, and refuses any other
target `forbidden`. An agent's mention is a submit that services send as
the provider of the room tools, naming the `room.post` operation. Below,
"the application's service name" is that configured name, which acts as
`provider:x` and `service:x` alike. A member that does not hold `deliver`
for it can be mentioned by no agent. The owner decided on 2026-12-14 that
a room's grant is the client's per-session grants on each member
session, not a grant of the room's own:

- **Add carries it.** The client's `session.open` for a new member carries
  `serves` with the application's service name, `deliver` true and
  `restart` unset. The gateway forwards it unchanged, as it forwards every
  command a device made, and the kernel records it on `session.opening`.
  It gives no `restart`: the room's Stop is the owner's own restart,
  through the gateway (section 4.6), and needs none.
- **A member opened by an agent's approved tool call** (`opened_for`, not
  built in version 1; section 5.2) holds `deliver` for the name of the
  provider that opened it, for the session's life, with no grant from the
  owner. When that is the application's service name, the room can deliver
  to it.
- **The owner can withdraw it** from one member with `session.serve`,
  `deliver` false, without removing the member. Every later attempt for
  that member is refused `forbidden`, which ends the delivery (section
  4.5, what a kernel refusal does): it shows the reason, and nothing
  tries it again by itself. Setting `deliver` true again lets the next
  mention through; a delivery already refused stays refused.
- **The all-sessions grant is not a room's grant.** A time-boxed grant of
  `deliver` to the application's service across every session, which
  revision 21 also allows, reaches members too while it lasts, and an
  explicit `deliver` false on a member excludes it. The room relies on
  Add's grant and never on that one.

`docs/kernel.md` now carries revision 27, so this section cites it by
section, like the rest of this document.

The module depends only on the kernel's published client and these five
interfaces.

**What the split does not do.** Both processes run as the owner's
operating-system account. It guards against a mistake in a tool handler,
not against a hostile program. The kernel still treats the application as
trusted (kernel 3.5, 9).

### 5.2 Each kernel primitive used

| The room needs | Kernel primitive | Where |
|---|---|---|
| A member | A session with one grant, set when it opens | Kernel 1; rows S1, S2 |
| Adding a member | `session.open` by the owner, under the owner's role, carrying `serves` with the application's service name and `deliver` (section 5.1). **No `opened_for`:** that is for a session opened on behalf of an approved tool call, and here the owner opens it directly. | Kernel 3.5, rule 4; revision 21, section 3.5 |
| The room may deliver to a member | **`deliver`** for the application's service name on the member's session: from Add's `serves`, changed only by the owner's `session.serve`. Without it an agent's mention to that member is refused `forbidden`. | Revision 21, section 3.5 and E1 |
| An agent proposing a member (not built: slice 11; section 10, decision 8) | **`opened_for`.** A fifth tool, marked as opening a session, so it asks the owner in every mode. Its arguments are exactly the child's configuration. One approval opens one child: a repeat of the same open with the same configuration returns that same child, and only a second child or a different configuration is refused. | Kernel 3.5, rules 1 to 3 |
| The room's tools without a card, in every mode | **Named-tool overrides** on the grant: the three effectful tools by exact name | Kernel 3.11 |
| The owner's mention | `turn.submit` or `turn.steer` from the owner's device, through the gateway: **origin `owner`** | Rows T1, T9; kernel 3.5 |
| An agent's mention | `turn.submit` by services, naming the `room.post` operation: **origin `agent:<session>`**. The operation may have completed by then, so a delivery that waited still names its sender. Admitted only where the member holds `deliver` for that name. | Kernel 3.5; revision 21, section 3.5 |
| Knowing who is posting, pinning or giving a verdict | The calling session's identifier on `provider.invoke` | Row 4 |
| Knowing which place a tool call belongs to (section 3.8) | **Events**: `op.proposed` names the operation's turn. `turn.started` and `turn.waiting` name the turn and its origin. The `command_id` is on `turn.started` if the session was open, and on `turn.waiting` if it was quiesced: the later `turn.started` of that turn has none. A turn that a steer became has the steer's ID, and that steer's `turn.steer` event carries the `command_id` | Kernel 3.12; rows T1, S2, T10 |
| Delivery to an idle or quiesced member | `turn.submit`; a quiesced session reopens | Rows T1, S8 |
| Delivery to a busy member | The submit is refused `busy` and the inbox row waits. **A `turn.ended` event is a reason to look again, not proof that the member is idle**: a steer of the owner's that was left over becomes the member's next turn with no submit (row T10). The inbox reads the session's current state and tries again; a further `busy` is one more wait. | Kernel 3.5, 3.12; rows T9a, T10 |
| Who is working; what is waiting on the owner | **Events**: session, turn and operation states; the kernel's list of what needs the owner | Kernel 3.12 |
| No delivery made twice | **Each attempt is frozen before it is sent**: the whole command, with its identifier and the session revision it expects. An attempt whose answer was lost is repeated with exactly that command, and gets the original receipt. Only a definitive refusal ends an attempt. Whether the delivery then gets a next attempt is decided by the refusal code, from section 4.5's closed list; a next attempt is a new command with a new identifier, and it goes through the dispatch check again. An unanswered attempt is repeated only while the check still passes, or once the session has moved past the revision it names (section 4.6). | Kernel 3.6, steps 4 to 6 |
| A member's limit on model use | **The session's budget**, changed by an owner command | Kernel 4.3, rows B1, B2, B5 |
| A limit under every room | **The daily cap**: off by default, set by the owner, counting requests run | Kernel 4.3; rows S1, S8, B1 |
| A member cannot wake itself | The manifest's tool list has no scheduling or background tool. **No turn starts without the kernel admitting it**: by a submit, or by row T10 for a steer it had already admitted. Anything else stops the session. | Kernel 4.1; rows T10, T10a |
| Cancel a turn; stop a member or the room; remove a member | `turn.cancel`; the restart command; `session.close`. Three acts with three outcomes (section 4.6). | Rows T4, T5, S4 to S9 |
| The pull-request stop | An approval on the member's own relay operation. **Not available yet:** the policy table has the row since revision 22 (`R-pr-open`), and the relay slice is not built. | Kernel 3.11, 4.7.2 |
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
  writes nothing if the delivery was dropped or the attempt has been
  withdrawn. Rooms withdraws every frozen attempt of a room in the step
  that holds it `stopped` or `interrupted` (section 4.5).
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
- Every frozen attempt was withdrawn when the hold was recorded, and an
  attempt with no answer is settled from the session's revision (section
  4.6).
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
| The relay slice | A policy row for creating a pull request: it asks the owner in Ask and Agent mode and is allowed without asking in Auto mode (decision 1, as amended on 2026-12-22). **Revision 22 of the kernel note has that row** (`R-pr-open`, kernel 3.11 and 4.7.2); it is not built. | Slice 10 |
| The relay slice | The reason for a budget refusal reaches the log. As the relay is built it cannot report one, so the owner sees only a failed turn (kernel 3.12). | The room showing `daily_cap` and `session_budget` |
| The relay slice | A separate GitHub identity for agent sessions (kernel 4.7) | Slice 10 |
| A Codex adapter | Section 5.5, already admitted by the kernel before the slice starts | Slice 9 |
| The application | The five interfaces of section 5.1. Interface 2 is open. | Slice 1 for delivery, state and opening; slices 7 and 8 for the rest |
| The application's session inbox | It asks rooms before every attempt, in the same durable step that freezes the attempt's command, and says whether the attempt is new or a recovery; it stores each attempt's exact command; it records the hand-over to the kernel in a step that reads the row again and can refuse; it does not repeat an unanswered attempt without asking again (sections 4.5 and 5.2). Rooms can read the command identifier of each attempt and the turn it produced (section 3.8) | Slices 2, 4, 5 and 8 |
| The application's gateway | The owner's room post has one identifier made on the device, is stored before anything is sent, and reports each member's outcome. The owner's Stop is one recorded request; the gateway records the kernel's answer to each restart, including `no_effect`. It forwards the restarts once services confirm the room's step, or after a short wait if they do not; services apply everything the gateway has sent before each hand-over, hand nothing over while the channel to the gateway is down, and when it comes up fetch and apply every message the gateway still has outstanding before any hand-over (sections 3.2 and 4.6). | Slices 4 and 5 |
| The application's gateway | **Threads** (section 3.8). It checks the first message of a thread before it stores a post there. It steers a member with a room post only when it can show that the running turn belongs to the post's place; otherwise the post waits. It keeps one list of the owner's messages for each member, and sends the first that can go now. The identifier of a command for a room post shows that it is one, so that services can tell a post they have not recorded yet from a message in the member's own chat. The application's design states these (its sections 4.5 and 5.4). | Slice 1 for the identifier; slice 4 for the rest |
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

### 5.6 The fields of an entry (proposed)

**This is a proposal, and slice 1 may change it.** Section 3.1 names the six
kinds of entry and not their fields. The room view is built before the
service, against recorded entries, so it needs a shape to read. This is the
smallest one that draws everything section 6 shows. The service that writes
entries decides the final one, and the view follows it: it reads entries in
one file (`apps/client/src/data/rooms/entries.ts`). A `?` marks a field that
may be absent.

**Every entry** has:

- `seq`: its number in the room, which is also the room's cursor;
- `at`: when it was written, in milliseconds since the Unix epoch;
- `kind`;
- `author`: `owner`, `room`, or a member's handle. A handle is never used
  again in the same room, so an entry can name a member by it;
- `cause?`: the number of the entry that caused it;
- `session?` and `op?`: where it came from.

**`thread?`** is the number of the message that the thread hangs off
(section 3.8). It is on `message`, `pin` and `verdict` entries and on the
status events `turn_ended`, `hold` and `hold_ended`, and it is absent in the
main list. It must name a `message` of this room that has no `thread`
itself. A `delivery` has the thread of its message, and a `stop` that of its
delivery, so neither repeats it.

**A client that does not know `thread` is safe for a message, a pin and a
verdict, and not for a hold.** It shows the first three in the main list. But
the reader of the first room view keeps one hold for the whole room. It would
show a thread's hold as the room's, and at any `hold_ended` it would clear
the hold it has and mark an open stop as answered. It also cannot read a
`hold_ended` without `tap`. So the view must read `thread` and `hold` on
these entries, keep one hold for each place as well as the room's, and accept
an absent `tap`, **before a service writes the first hold** (slice 2 of
section 9).

| Kind | Its fields |
|---|---|
| `message` | `text`; `mentions`, a list of handles; `cites?`, a pin; `link?`, the message that "Mention with this" points at; `post?`, the owner's identifier for the post |
| `delivery` | `message`, `to`, `state`, `reason?`, `code?` (the kernel's), `turn?` |
| `pin` | `object`, `title`, `supersedes?`, `publishers`: a list of `{who, family?}` |
| `verdict` | `pin`, `verdict`, `note?`, `review?` (a pin), `family?`, `independent`: `{answer, reason?}`, where the answer is `no` or `unknown` |
| `stop` | `member`, `delivery`, `pin` |
| `status` | `event`, and that event's fields (below) |

A pin, a message, a delivery and a stop are named by their entry's number.
An `object` has a `type`: `artifact` with `id`, `revision` and `sha256`;
`commit` with `repository` and `sha`; `pr` with `repository`, `number` and
`head`.

| Status event | Its fields |
|---|---|
| `opened` | `name`, `budget`, `work_item?` |
| `closed` | |
| `budget` | `budget` |
| `member_added` | `handle`, `session`, `profile?`, `profile_revision?`, `engine`, `model`, `family`, `mediation?` when it is weaker than complete, and `sees`: `from_joining` or `everything` |
| `member_removed` | `handle` |
| `member_started` | `handle`, `started` |
| `member_stop` | `handle`, and `state`: `unconfirmed` or `confirmed` |
| `hold` | `reason`, `code?`, and `thread?` when one thread is held. Without `thread`, a `turn_budget` or `no_progress` hold is of the main list, and any other is of the whole room |
| `hold_ended` | `hold`, the entry of the hold that ended, because more than one can stand; that hold's `thread?`; and `tap?`: `continue`, `go`, `not_yet` or `drop`. Without `tap`, raising the number ended it, and `cause` is that `budget` entry |
| `turn_ended` | `handle`, `turn`, `thread?`, and `how`: `no_post`, or the kernel's reason |
| `publisher_added` | `object`, `who`, `family?` |
| `pull_request` | `repository`, `number`, `head`, `state` (`open`, `merged` or `closed`), `gate?` |

**An agent's delivery** has one entry for each change. Its states are
`waiting`, `dispatched`, `unknown` (handed over, with no answer),
`delivered`, `refused`, `withdrawn` and `dropped`. `refused` and `withdrawn`
end an attempt, not the delivery: it waits for another attempt until it is
`dropped`. A delivery that waits while the room or its
place is held is shown as held.

The reasons, each from a closed list:

| State | Reasons |
|---|---|
| Held | `turn_budget`, `no_progress`, `start_implementing`, `interrupted`, `stopped`, `kernel_refused` |
| Waiting | `recipient_busy`, `held_by_owner`, `needs_owner`, `state_behind` |
| Dropped | `cite_required`, `weak_mediation`, `not_a_member`, `not_yet`, `owner_dropped`, `stopped`; or the kernel's own code, in place of a reason |

**The owner's own mention** is not followed in the log. While it is on its
way, the gateway's outbox and the kernel's events say what became of it, and
a copy in the log could disagree with them. The gateway keeps one message for
each member, with the identifier `<post>.<handle>`, and that joins the two.
The gateway stops listing a message once it is finished, and a phone that
opens an old room should not have to read each member's whole log. So when
the outcome is final, services write one `delivery` entry from the forwarded
events, with the state `outcome` and, in `reason`, how the message ended:
`turn`, `taken`, `became_turn`, `discarded` or `delivery_unknown`. If the
kernel refused it, `code` has the refusal instead.

**What is not in the log.** A member's state is the kernel's: working, needs
you, a recovery hold, blocked, unavailable and stopped are read from its
session. Whether a stop is still under way or incomplete comes from the
gateway's record of the stop, with the session's state. Only `unconfirmed`
is an entry, because the attempt that has no answer is services' own.

**The engine, model and family of `member_added` are those at joining.** An
owner can later continue a member on another account. The chip should then
show the session's own, which the kernel's session view does not carry
today, so until it does the chip shows the values at joining.

**The budget used** is counted for each place: the number of `dispatched`
entries of agents' deliveries there since the window began, less those whose
own attempt was then `refused` or `withdrawn` in that same window (section
4.1). A window begins in one place at the owner's message with a mention
there; at a `hold_ended` with the tap `go`, in the place of its stop; and at
one with the tap `continue`, in the place that was held. If that hold was of
the whole room, a window begins in every place with no hold of its own. A
`budget` entry begins none.

## 6. The phone

```
┌──────────────────────────────────────────┐
│ ‹  Kernel network design        ⋯  Stop  │
│ ● planner  ◐ reviewer  ○ builder  + Add  │  ● idle  ◐ working  ○ not started
│ plan r2 · approved · reviewed by GPT     │  ! needs you   ⏸ hold on next act
│ PR 31 · changes requested                │
│ 2 threads · 1 needs you               ›  │  opens the list of threads
├──────────────────────────────────────────┤
│ reviewer · GPT                           │
│   Verdict on plan r2: approve            │
│   @builder implement plan r2             │
│   3 replies · planner, reviewer · 14:02 ›│  the thread on that message
│ ┌──────────────────────────────────────┐ │
│ │ Start @builder on plan r2?           │ │  the room's own stop
│ │ Approved by reviewer (GPT)           │ │
│ │ [Go]   [Not yet]                     │ │
│ └──────────────────────────────────────┘ │
│ planner finished without posting  ›      │  opens the planner's own chat
├──────────────────────────────────────────┤
│ 2 of 12 agent turns                      │  the daily cap too, if one is set
│ @│ Message…                          ➤  │  typing @ opens the member picker
└──────────────────────────────────────────┘
```

- **One view.** Messages, pins, verdicts, stops and status lines in order.
  Tapping a member opens that member's own chat, with its tool calls.
- **A message with a thread has one row under it** in the main list: the
  number of replies, who is in the thread, the time of the last reply, and
  "Needs you" when something in it needs the owner. That is an open stop, a
  pending approval or an unknown outcome from a turn of that thread, a
  message of the owner's there that was discarded or whose delivery is
  unknown, or a hold of that thread. A turn of the thread that failed, or
  ended without a post, shows on the row until the next reply.
- **The thread opens from that row, or from any message of the main list.**
  It shows the first message, the replies, and its own composer, turn count
  and hold.
- **A line in the header, "2 threads · 1 needs you"**, opens the list of
  threads, latest reply first, because a thread's row can be far up the log.
  There is no unread count.
- **In a thread, the picker lists the agents already in it first.** When a
  mention would open an older thread to a member (section 3.3), the picker
  says so before the owner sends.
- **A reply that mentions nobody starts no agent**, and the composer says so
  before the owner sends.
- **A stop, a pin or a verdict in a thread is drawn whole in the thread and
  in the main list**, with a link, "In the thread on @planner's message". It
  is one entry, and a stop has one answer, wherever the owner taps it.
- **Every element is drawn from the room's entries and the kernel's state
  events.** Nothing is kept only in the client.
- **Any member's approval card** appears inline, with the member's name,
  and in "Needs you". It is in the main list, and also in the thread when
  its turn belongs to one.
- **A member's chip** shows working, needs you, a recovery hold, blocked
  with its reason, stopping, "quiesced, stop unconfirmed", stopped,
  unavailable, or stop incomplete.
- **The owner's own message** shows what became of it for each member it
  mentions, in the kernel's words.
- **A held room or thread** shows its reason and the taps section 4.5 gives for it:
  Continue on the budget line, Go and Not yet on a stop card, and Drop
  next to Continue on the hold card or information line, after a confirm
  step (decision 12), and in Chat settings.
- **Two Stops, labelled apart** (decision 11). The composer's Stop cancels
  the members' current turns only ("stop talking"); in a thread, only the
  turns of that thread. The header's Stop, and
  the one in Chat settings, stops members or the room (section 4.6).
- **The owner's mention while a stop card is open** is delivered, and the
  card stays open. If it starts the implementer the card names, the card's
  "not started" line updates to started (decision 13).
- **The agents list is the header's member chips with "+ Add"**; a room
  has no separate Agents menu (decision 14).
- **Mention with this.** Long-press a message, then "Mention with this":
  it posts `@member` with a link to that message. There is no separate
  Forward in version 1 (decision 15).
- **The pull request** has a header line with its current state, and an
  inline entry for each change, both drawn from the room's log (section
  3.7; decision 16).
- **Room settings**: the turn budget, which can be changed while the room is
  running (section 4.1).
- The owner reviewed revision 4 of this view's mock and decided the seven
  questions it raised on 2026-12-22 (decisions 11 to 17). The view is
  built from that mock and his answers, ahead of the room service (decision
  5, as amended). He judges it on the phone before slice 7 is accepted.
  Until 2026-12-31 this section said that he approves a mock of the view
  before slice 7 is built. Dropping that wait is the coordinating agent's
  reading of his answer in decision 5, not a decision he stated.

## 7. Review

Before the owner decided it, this design was reviewed in several passes by
an independent reviewer of a different model family from its author, and by
this repository's automated reviewer. Every finding of both is answered in
the text. The automated reviewer's findings are on the pull request that
added this document. Nothing here has been run.

## 8. Guardrails

### 8.1 Enforced by the running room

| # | Guardrail |
|---|---|
| R1 | A turn budget for each room, counted in each place, in slots taken at dispatch since the owner's last act there. Only the owner's act restarts it, and only he changes the number. |
| R2 | One loop rule, in each place: no progress between two members. |
| R3 | The daily cap, when the owner sets one, under every room. |
| R4 | The stop before an implementer starts, decided at dispatch against the member's mode at that moment, and opened only by the owner's tap. Merging is not available to an agent session. The pull-request approval is a requirement on the relay slice and does not exist yet. |
| R5 | No tool lets an agent add a member, change a setting, continue or answer a stop. |
| R6 | An agent's mention and its citation are structured fields. Quoted text never routes and never satisfies a condition. |
| R7 | Every turn the room causes has one causing entry, and its origin is in the kernel's log. |
| R8 | A verdict names a revision and is stale on the next. `incomplete` is a verdict. Each reviewer's latest verdict counts. No verdict is recorded as independent: the room shows who reviewed and who published, with their engines, and decides nothing from it. |
| R9 | The room has no authority of its own and no credential. |
| R10 | While one of the four things that block on the owner is active, no agent's delivery is dispatched (section 4.5). A recovery hold with no approval pending is not one of them. |
| R11 | Every hold and wait has a reason from a closed list, in the transcript. Every refusal has a reason from a closed list, in the tool's result; a refusal writes nothing to the room. |
| R12 | One action stops a member or the room: nothing that had not already been handed to the kernel can be sent afterwards. A member is shown as stopped only when its session is observed quiesced and no command for it can still be admitted. A stop that did not reach every member says so. Stop does not guarantee that no turn starts afterwards (section 4.6). Cancelling a turn is a different, weaker act and is named as such. |
| R13 | A turn belongs to one place, and what it writes goes there. The place comes from the kernel's events. If it is not known, the call is refused and nothing is written. |

### 8.2 On building it

A room is easy to overbuild: a runtime under it, a ceremony for joining it,
a large volume of code before one journey works. These rules are against
that.

| # | Rule |
|---|---|
| B1 | **Spec before code.** Nothing is built until the owner accepts this note. |
| B2 | **Walking skeleton first.** Slice 1 is one real journey on the real kernel. Nothing else lands until it is green, **except the view** (slice 7), which may land first (decision 5, as amended on 2026-12-31). |
| B3 | **Few parts, checked in CI.** Three tables; four tools (five with slice 11). Raising a number is a reviewed change the owner approves. **There is no line limit, by the owner's decision of 2026-12-31**: this rule gave the server module 2,500 lines and the view 1,500, and he dropped both (decision 5 has his words). For the view he wants a limit to be there if it is ever wanted, so one can be set: `ROOM_VIEW_LINE_BUDGET` turns on the test in `apps/client/src/data/rooms/line-budget.test.ts`, which counts lines of TypeScript code without blank lines, comments, style sheets, tests and test fixtures. |
| B4 | **Tests exercise the real composition**: the real kernel, the real module, scripted harnesses. A test that passes while the journey fails is a defect in the test. |
| B5 | **One implementation stream**, one slice at a time. The view is the exception: it is built ahead of the others (decision 5, as amended on 2026-12-31). |
| B6 | **No new infrastructure**: no process, sandbox, credential store, scheduler or environment. |
| B7 | **A live model run names the model and the charged account first.** |
| B8 | **The room is not used to build the room** until the owner has accepted slice 7 on the phone. |

## 9. Implementation slices

Each slice fits one working session and ends with tests that pass in CI.
Slice 4 is two sessions and slice 5 is three, lettered.
No slice makes a live model call in CI. Slices 1 to 6 and 8 run on the real
kernel and the application's real deliverers, with scripted harnesses.
Where a test says that the room is held `turn_budget` or `no_progress`, it
means the place the test runs in: the main list, unless it names a thread.

**The view does not wait for slice 1** (decision 5, as amended on
2026-12-31). It may be built and may land first, against recorded entries.
Slice 7 is still accepted only when the view runs against the real room
service and the owner has run his cycle on the phone.

**Before slice 1 can start** (decision 5): the kernel runs a session and a
turn, serves an in-band tool with the caller's session identifier, applies
named-tool overrides, accepts a submit that names an operation, accepts a
late result for an unknown outcome, and delivers state events from a
cursor. The application has its gateway path for the owner's messages and
its session inbox, and its gateway forwards member sessions' state to
services (interface 2 of section 5.1). The kernel admits a submit from a
service or a provider only where that name holds `deliver`, and records
`serves` on an owner's `session.open` (revision 21, section 3.5).

| # | Slice | Acceptance tests |
|---|---|---|
| 1 | **Walking skeleton.** The store; `room.post` and `room.read`; the owner's mention through the gateway; reading entries from a cursor. | The owner's mention gives the member exactly one input, with origin `owner` and exactly his text. The member's post appears once, attributed by the calling session's identifier. A message with no mention causes no turn. A call from a session that is not a member is refused. A member in Ask posts with no approval, and another effectful tool call by it asks. `room.read` returns the mention, the members and the entries since the caller's previous delivery, and writes nothing. A turn that completes without a post leaves one status entry. **Threads:** the owner replies to a message in a thread and mentions two members: each gets the message once, no other member gets anything, and what each posts carries that `thread` though its call names no place. A reply that mentions nobody causes no turn. A turn started from the member's own chat posts to the main list. The member's session is quiesced when the owner mentions it in a thread: the session reopens, the turn waits and then starts, and what the member posts is in that thread. The turn's first event reaches services late: `room.post` waits and is then recorded in the thread. It does not arrive in time: the call is refused `place_unknown` and nothing is written. The room has not recorded the owner's post when the member calls: the call waits, and is never recorded in the main list. The call arrives before the event that names its turn: it waits, and is recorded once, in the thread. In a turn of a thread too long for one answer, `room.read` returns the first message, the newest entries, how many were left out and a cursor that pages them. A member that joined after a thread began and is mentioned there by the owner reads all of that thread, and nothing else from before it joined. |
| 2 | **Agent routing and the turn budget.** `mention`; hand-over to the session inbox; the dispatch check; the budget; the loop rule; Continue and Drop. | An agent's mention causes one turn with origin `agent:<sender>` and exactly the post's text, also when the recipient was busy and the post had completed. A busy recipient gets it once, after its turn ends, and never as a steer. A fourth waiting message is refused. With the budget at 2, the third agent mention is held and Continue releases it. Two exchanges with no pin or verdict hold the next. Continue releases a `no_progress` hold: the held delivery is dispatched, and the room is held again only after two more such exchanges in the new window. `@name` in quoted or pasted text routes nothing. The module exposes no tool that changes a member, a setting or a hold. Two deliveries wait with one slot left: one is dispatched and the other holds the room `turn_budget`. The owner mentions someone while deliveries wait: the count restarts, and an attempt dispatched before that is not counted after it. An attempt the kernel refuses releases its slot once, and its retry takes one again; a delivery dropped before its attempt was handed over gives its slot back, and one whose attempt was handed over with no answer, or was admitted, keeps it. With a budget of one and a lost answer, recovering the attempt reuses its slot: it is neither blocked by it nor charged twice. A delivery that passed the loop rule as the second exchange with no pin or verdict is admitted and its answer is lost: recovering it passes the loop rule again, and the room is not held `no_progress` by that attempt's own turn. A slot released after the owner's act changes nothing in the new window. Drop on a room held `turn_budget` discards the waiting deliveries and ends the hold with no new window: the next agent mention holds the room again. A member opened by Add records `deliver` for the application's service name on `session.opening`, and no `restart`. After the owner sets that member's `deliver` false, the next mention of it is refused `forbidden`, the delivery shows that reason, and no second attempt is made for it, with a slot free and no hold; after he sets it true, the next mention is delivered once. A session that is not a member and holds no `deliver` for that name refuses a submit naming a `room.post` operation, whatever the room's state. For each refusal code in section 4.5's refusal table, a scripted kernel refusal does what its row says: `stale`, `busy`, `unavailable` and `outcome_unknown` show their wait reason and make no next attempt until their named event, and then exactly one; `capacity`, `reservation`, `self_test` and `identifier_unavailable` hold the room `kernel_refused` with the code, and Continue makes exactly one next attempt; `storage_failed` holds the room `interrupted`; a code that ends the delivery, or one the table does not name, leaves exactly one attempt and the reason shown. No refusal is followed by an attempt without its event or tap: with the application's recorded revision held behind the kernel's, a `stale` refusal is followed by no attempt until the state event arrives, and then by exactly one, naming the new revision; with the newer revision recorded after the attempt was frozen and before its `stale` refusal came back, exactly one next attempt follows the refusal at once, with no further event. **Threads:** a member is busy with a turn of thread A when an agent mentions it in thread B: it gets the message once, after that turn, and answers in B. With the budget at 2, the third agent mention in thread A holds A, and mentions in thread B and in the main list are still dispatched. A mention by the owner in A restarts the count of A only. Two exchanges with no pin or verdict in A hold A only, and a pin in B does not count for A. Drop on the hold of A discards only the deliveries that wait in A. The room is held `kernel_refused` while A is held `turn_budget`: nothing is dispatched anywhere, and Continue on the room's hold starts a window in every place but A, which stays held. An agent's mention in a thread older than its recipient shows the recipient the thread from when it joined, with the count of earlier messages: the thread's first message is left out, there and in the line for that thread in a turn of the main list. The view, given one thread's `hold_ended` while the room is held and a stop is open, still shows the room's hold and the open stop. **Changing the number:** with the budget at 2, a place held `turn_budget` and two deliveries waiting there, the owner raises it to 3: the hold ends with no tap, its end is recorded as caused by the change and the view reads that entry, one delivery is dispatched, the count is 3, and the other holds the place again. Raising the number to one that is not above the count ends no hold. Raising it ends no `no_progress` or `start_implementing` hold, and restarts neither the count nor the loop rule. The number is lowered below the count while one attempt is frozen and another has lost its answer: the first is handed over, the second is recovered, and the next new attempt holds the place. |
| 3 | **Tool durability and reconciliation.** One durable step for each tool; the durable "not applied"; reconciliation that rooms starts itself; the recovery hold shown. | **With the kernel alive throughout**, the provider is killed after an invoke left and before any write, and returns after the deadline with no record of the invoke: the operation reconciles `failed` with no query from the kernel and no owner action, a late invoke for it is refused, and the member takes its next turn. Killed after the write: it reconciles `completed`, with one entry and one delivery. A slow invoke and the reconciliation run at once: exactly one of applied and not applied is recorded. With the store unreadable, nothing is sent, the member shows blocked, and an acknowledgement unblocks it. A turn is cancelled with an effectful tool running, and the member then proposes `room.pin` and `room.post` together: each raises its own approval, each shows the operation at risk, and the room shows both and the hold. After a release, an earlier operation fails late: the hold is shown again and the next room act asks. |
| 4a | **Delivery under restarts.** Frozen attempts; services restart; kernel restart; a steer that becomes a turn; a post whose turn then fails. | Services crash after the kernel admitted a delivery and before its receipt was recorded, and new entries arrive meanwhile: on return the same command is repeated, the original receipt comes back, and the member has had one turn with the original text. A definitive `stale` refusal is followed, once a state event shows the newer revision, by a new attempt with a new identifier. Services restart in the middle of several deliveries: none is lost and none repeated. The kernel restarts: nothing is re-run, nothing waiting is sent, and the room is held `interrupted`. A busy member's leftover steer from the owner becomes its next turn before a waiting room message: the message is delivered once, after that turn. A member posts with a mention and its turn then fails: the post and the recipient's turn stand, and a status entry shows the failure. The kernel restarts and cannot show one member's session quiesced: that member shows unavailable, the room dispatches nothing, and Continue alone does not clear it. **Threads:** the kernel's log is rotated while services are away, and a member's turn of thread A goes on: if services had recorded the turn, its next post is in A; if they had not and an agent's mention started it, the inbox's attempt gives the place; if the owner's post started it, its room calls are refused `place_unknown` and nothing is written, and the member's next turn posts in its own place. The gateway is down when a member calls `room.post` and the call's events have not arrived: the call is refused after the wait, and nothing is written. |
| 4b | **The owner's post.** One identifier from the device; the gateway's record; the room's record; each member's outcome. | The gateway crashes after the room recorded the owner's post and before the kernel admitted it, and in the other order: in both, the room has the post once and the member has the message once. A post that reached one of two members shows that. An owner's steer that the kernel records as discarded, or as delivery unknown, is shown and is not sent again by itself. **Threads:** a post whose first message is not a message of this room, or is itself in a thread, is refused and not stored. While a member runs a turn of thread A, the owner's post in A steers it, and his posts in thread B and in the main list wait and become turns of their own, each once and each in its place. When the gateway cannot show which place the running turn belongs to, the post does not steer, and waits. Two posts wait for B when he posts in A: the post in A goes first, and the two for B keep their order. A post for B that was passed over still joins a later turn of B. When the turn ends with nothing left unread, the first post in the list goes, whatever its place. The turn of A was started by an agent's mention and the services' store cannot be read: his post in A waits. A steer in A is not delivered: a later post in A does not go before it. A message he writes in the member's own chat joins the turn of A, and the turn stays in A. A chat message whose identifier has the form of a room post's is refused. A steer in A that was left unread becomes the next turn, and what that turn posts is in A. The member's session is quiesced when he posts in A: the session reopens, the post becomes its turn, what that turn posts is in A, and his next post in A joins it. |
| 5a | **Cancel, stop and remove** (section 4.6). | Cancel ends the turn and leaves the session open. Stop a member whose tool left a detached child process: once its restart is admitted and containment reports, the member shows stopped and no process of the session is left. Stop while an attempt for that member is frozen and not yet handed over: the attempt is withdrawn and no turn starts. An attempt that was already handed over is slice 5b's case: it can be admitted after the stop, and this slice does not expect otherwise. A room tool call sent before the stop still gets its result recorded, or is reconciled, and is never shown as settled by the stop. Containment cannot show quiescence: the member shows unavailable and takes no delivery. Continue after Stop: the next mention reopens the member. Remove: the session closes and no later mention reaches it. |
| 5b | **The stop fence** (sections 4.5 and 4.6): frozen, handed over, answered, unknown. | The inbox is paused after it froze an attempt and before the hand-over, and the recipient is already quiesced: the stop withdraws the attempt, the restart is no effect, nothing is sent, and the session does not reopen. The same with a crash at that point. The hand-over was recorded and the write is uncertain: the attempt is unknown, not withdrawn, and the member shows a message unconfirmed. An attempt is frozen with the last slot and, before its hand-over, another delivery holds the room `turn_budget`: the frozen attempt is handed over and its turn starts; the same when the other delivery holds the room `no_progress` or `start_implementing`. Its answer is then lost while the room is still held `turn_budget`: it is recovered while the hold stands. The room is stopped before the hand-over of an attempt to a member that was not stopped: the attempt is withdrawn, its slot is returned, and the delivery waits and gets a new attempt after Continue. One member is stopped while an attempt for another is frozen, and the owner taps Continue before the inbox reaches that attempt: the old attempt is never sent, and the delivery gets a new attempt that passes all eight checks as they stand then and takes a slot in the new window; the same after a kernel restart. An attempt's answer is lost under a `turn_budget` hold while another member has an approval pending: it is not repeated until the approval is answered, and then it is recovered. An unknown attempt that fails its recovery check, whether by a dropped delivery, a room held `stopped` or `interrupted` or a pending approval, is repeated only after its session's revision is observed to have moved, and then returns its receipt or is refused as stale. An unknown attempt of a delivery that still passes the check is repeated at once, as in slice 4a. A command handed over before the stop is admitted after it: the member shows running and the stop incomplete. Stop before a delivery was handed to the inbox: it is never delivered. A hand-over to the inbox repeated after the stop causes no delivery. After a kernel restart no frozen attempt is handed over, and an unknown one is settled from the session's revision. Services are down when the owner stops the room: the restarts are forwarded after the wait, the room shows stop incomplete until services record the step, and when services return they hand nothing over until they have fetched and applied what the gateway has outstanding, so the stop is applied first and a frozen attempt is withdrawn and not sent. The same when services restart and the inbox is ready before the gateway has reconnected: nothing is handed over until the exchange completes. While the gateway is unreachable no agent's delivery is handed over, and running turns go on. |
| 5c | **What a stopped member shows** (section 4.6): the request, containment, and an incomplete stop. | A restart is admitted while a turn is cancelling: the member shows stopping until containment reports, then stopped. A restart is answered `no_effect` on a session that is already quiesced: the member shows stopped at once, with no receipt. The same, with a handed-over, unanswered command that names the session's current revision: the member shows "quiesced, stop unconfirmed", not stopped; when that command's receipt arrives as a refusal, or the session is seen at another revision, it shows stopped; when the command is admitted late instead, the member shows running and the stop incomplete. Containment cannot show quiescence: the member shows unavailable, and the room dispatches nothing. The device is lost after the hold and before the restarts: each member not observed quiesced shows stop incomplete, the room dispatches nothing, and services have sent no owner command. A restart is refused as stale: that member shows stop incomplete, and the owner's retry completes it. Two of three members are observed quiesced: the third shows as it is, and the room is not shown as stopped. |
| 6 | **Pins and verdicts.** `room.pin`, `room.verdict`, superseding, staleness, publishers. | A pin whose hash does not match is refused. A pin that supersedes a pin that is not the latest is refused. A verdict on a superseded pin is refused and names the current one. A verdict goes stale when its pin is superseded. A reviewer's second verdict on a pin replaces its first. A pin with one `approve` and another reviewer's latest `changes` is not approved, and is approved again when that reviewer records `approve`. `incomplete` never counts as an approval. Publishers come from the application's records: a member that only pins another's artifact is not listed; a second session saving the same revision, and the owner saving it again, are added and remove no one. A verdict by a recorded publisher is `no {reviewer_is_publisher}`; by a member with the same model family as a recorded publisher, `no {same_family}`; otherwise `unknown`. No verdict is ever recorded as independent. A refused call leaves no entry in the room. A pin and a verdict made in a turn of a thread carry its `thread`. A pin made in one thread is cited, reviewed and superseded from another place, and its verdicts count the same wherever they were recorded. |
| 7 | **The room view**, after the owner approves its mock. | Every element is drawn from entries and state events alone. The picker yields structured recipients. A reconnecting client shows the same room from its cursor. A member shows working, stopping, unavailable, blocked and a recovery hold from the kernel's state. A client that reconnects shows the same threads, from its cursor and with nothing kept in the client: each row has the same replies, members, time and "Needs you". The picker in a thread lists the agents already in it first, and says when a mention would open an older thread to a member. The composer says when a reply would start no agent. A hold and a turn count are shown in their own place. The composer's Stop in a thread cancels only the turns of that thread. **Then the owner runs plan, review, revision and approval once on the phone**, with the models and accounts named beforehand, and says whether it is the experience asked for. |
| 8 | **Stops and "Needs you".** The stop before an implementer; Go and Not yet; what blocks on the owner. | An agent's delivery to an implementer that has not been started holds the room and writes a stop; Go delivers it once. After Go, a further agent mention of that implementer routes. Not yet drops that delivery and the tap starts no turn from it: a status entry records the answer, the hold ends, no window starts and no count changes. With a slot free and no other check failing, a delivery that was waiting for another member is then dispatched and is counted in the current window. With the budget used, that waiting delivery is not dispatched and the room is held `turn_budget`; with the loop rule's condition met, it is held `no_progress`. The owner posts a mention while the stop is open and then taps Not yet: the waiting delivery is counted in the window his post started. After Not yet, with the implementer still not started, a further agent mention of it stops again. The owner mentions the implementer himself while its stop is open and then taps Not yet: that delivery is dropped, the implementer stays started, and a second delivery that was waiting for it passes check 6. Continue is not offered on a `start_implementing` hold, and the owner's own post does not end one. No verdict on the cited pin changes that: an approved object and a rejected one both stop for the owner. An agent's mention of an implementer with no `cites` is refused `cite_required`, and a citation written in the message's text satisfies nothing. A member in Ask is mentioned without `cites` while busy, and the owner switches it to Auto before delivery: the delivery is dropped `cite_required`. The same with `cites`: the room is held `start_implementing`. The stop card shows the cited pin as approved only by each reviewer's latest verdict, and shows a superseded pin or a moved pull-request head as such. While a member's approval is pending, no agent's delivery is dispatched and the owner's mention still routes; a message that was already waiting stays waiting after its recipient is free, and is dispatched exactly once when the approval has been answered. A member with a recovery hold and no approval pending receives its delivery, and its post raises the approval. An approval that expired earlier does not hold the room. A member the owner stopped in its own chat shows `held_by_owner` and gets nothing until he lifts it. A member's mode changing away from Ask makes it not started. A stop raised in a thread holds the whole room and is drawn in the thread and in the main list: one answer in either settles both, and Go starts a window in that thread only. A pending approval of a turn in a thread marks that thread's row "Needs you" until it is answered. |
| 9 | **A second engine.** A Codex member, through an adapter the kernel has already admitted. Depends on that adapter and on a second provider in the relay; this slice builds neither. | The adapter's admission evidence covers A1 to A7. The tests of slices 1 to 6 and 8 pass unchanged with a scripted Codex harness. A verdict by a member of the other family on an object a Claude member published is recorded with both engines and as `unknown`, never as independent. An engine with no admitted adapter is not in the picker. An agent's delivery to an implementer on an engine whose mediation is weaker than complete is dropped `weak_mediation`; after the owner allows it for the room, the next one is delivered; a member on that engine in Ask is delivered to without the setting. |
| 10 | **The build cycle.** Commit and pull-request objects; the pull-request chip; the kernel's approval for opening a pull request shown inline in Ask and Agent mode. Depends on the relay slice and a GitHub identity for agents. | A commit pin is refused when the commit does not exist. Against the relay's stub, once the relay slice has the policy: opening a pull request raises an approval in Ask and Agent, and nothing is sent before it is approved; in Auto it is opened with no approval and pinned. A pull-request pin shows the gate state the application reports. No route by which a member session can merge exists. When the pull request's live head moves past the pinned head, the pin's verdicts show as stale. A commit's publishers are the sessions whose recorded pushes carried it. A member of another family imports a commit that a Claude member made and makes the first recorded push of it: it is listed as a publisher, and no verdict on that commit is recorded as independent. A Claude member's approval of a commit that a Claude member pushed is `no {same_family}`. The owner pushing it again adds the owner and removes no one. |
| 11 | **Not built: agents propose members** (section 10, decision 8). Kept as specified in case that decision changes. A fifth tool that opens a session, with `opened_for`. | The proposal asks the owner in every mode. One approval opens exactly one member, with the configuration that was approved. A repeat of the same open with the same configuration returns the same member, whatever its command identifier. The provider loses the receipt of its open and restarts: it repeats the open and gets the same member, and the room has one member. A second, distinct member for the same approval, or a different configuration, is refused. An override that names the tool is refused. |

Slices 1 to 6 and 8 depend on the kernel and on the application's gateway
and session inbox. Slice 7 also needs the application's phone shell. Slices
9 and 10 are independent of each other; which comes first follows from
which kernel work lands first.

**Until slice 9 is accepted**, cross-family review continues by the
existing manual pattern in the existing application. That pattern is not
removed before a room has done a cross-engine review on the owner's phone.

## 10. Decisions

The owner decided questions 1 to 10 on 2026-12-11, and questions 11 to
17, which his review of the room view's mock (section 6) raised, on
2026-12-22. On 2026-12-22 he also amended decision 1 (question 17). On
2026-12-31 he amended decisions 5 and 7 and asked for threads (row 18).
Each row gives the question, what was decided, and what was set aside.

| # | Question | Decided | Set aside |
|---|---|---|---|
| 1 | Pre-authorising the stops. Each of the three stops was to be pre-authorisable for a room. As the kernel is designed, an agent session cannot merge, and opening a pull request is to ask in every mode once the relay slice is written. The third, starting an implementer, cannot open on an agent's approval, because version 1 cannot establish that an approval is independent. | **No pre-authorisation in version 1.** The start always asks: one Go for each implementer in each room. Merges always need the owner. **Amended on 2026-12-22:** opening a pull request follows the member's mode. It asks the owner in Ask and Agent mode, and in Auto mode an agent may open one from a room without asking; the merge still goes through the merge gate and is the owner's act. This needs a kernel relay policy row (sections 5.4 and 12). Before the amendment: "Pull requests and merges always need the owner." | A switch for each room that lets agents start implementers with no condition (section 4.3 says what it would allow); opening the start on an approval from a different engine than every publisher; reopening the kernel's rule against overriding an "always asks" tool, or letting agent sessions merge |
| 2 | How a member's words reach the room | **Only through `room.post`.** A turn that ends without a post shows a status line that links to the member's own chat (section 3.2). | Copying the member's final message into the room, which needs a kernel addition and lets the room read session content |
| 3 | The room's three effectful tools and the "always asks" mark | **Not marked.** They write only inside the installation, bounded by the room's budget (section 3.4). | Marking them, after which every agent post needs a tap |
| 4 | When the Codex adapter is built | **Now.** The owner decided this for the kernel as a whole: a second harness kind is in scope, admitted by its own launch manifest (kernel 1). | — |
| 5 | When building rooms starts | **When the kernel can run the list at the head of section 9**, so that slice 1 is a real journey on the real kernel. **Amended on 2026-12-31, for the view only:** he was offered building the screen first and dropping both line limits, and answered "Rooms? Yes. I want these built." This is read as: the room view (slice 7: its data layer and its screen) may land before the room service exists, and rule B3 loses the line limit of the server module as well as the view's. The reading is that of the agent that coordinates this work, not his words. It gives the room service no earlier start: what slice 1 waits for (section 9) is unchanged. | Starting the room service earlier, against a stand-in for the kernel. Before the amendment this also kept the view waiting |
| 6 | The existing application's own multi-agent feature | **Left as it is.** No repair work on it; only the login pickers that lead nowhere are removed; it is retired with that application. | Deleting it part by part now |
| 7 | The bounds on a room | **The defaults stand**: 8 agents' deliveries dispatched in one window, one mention for each agent post, 3 messages waiting for a member. **The limits of section 4.7 are accepted**: no bound on elapsed time and none on members working at once. **Amended on 2026-12-31:** the first of these defaults is 12 instead of 8, and the owner can change the number at any time, also while the room is running. **How a change takes effect is a default chosen for him, not his words, and he can change it** (section 4.1): raising the number ends a `turn_budget` hold without a tap and starts no window; lowering it recalls nothing. | A time check on agents' mentions; a cap on members working at once. Each is one check with no timer if it is wanted later. |
| 8 | Who adds members | **Only the owner.** An agent asks in the room and the owner taps Add. | An agent proposing a member that the owner approves each time. Slice 11 specifies it and is not built. |
| 9 | What a new member can read of the room | **The objects, and entries from when it joined**, with a tick box to include the conversation before that. For threads, a default narrows this (section 3.3; row 18) | Always the whole conversation |
| 10 | The daily cap and rooms | **The application offers to set a cap** the first time a room's budget is raised above the default | No prompt |
| 11 | What the room's two Stops do | **Two acts with two labels.** The composer's Stop cancels the members' current turns only ("stop talking": section 4.6, cancel a turn). The Stop in the header and in Chat settings stops members or the room (section 4.6, stop). | One Stop that does both |
| 12 | Where Drop is | **On the hold card or the information line, next to Continue, with a confirm step** (section 4.5), as well as in Chat settings | Drop only in Chat settings |
| 13 | The owner's mention while a stop card is open | **It is delivered, and the card stays open.** The owner's own messages are not held by the room (section 3.2). A mention that starts an implementer marks it started (section 4.3), so the card's "not started" line updates to started; the hold still ends only by his tap on the card. | Holding the owner's mention behind the card; closing the card when he mentions |
| 14 | Where the room's agents are listed | **One place: the member chips in the header, with "+ Add".** Rooms have no separate Agents menu. | A separate Agents menu |
| 15 | Forwarding a message to a member | **No separate Forward in version 1.** Long-press a message, then "Mention with this", which posts the `@member` mention with a link to that message. | A Forward action |
| 16 | How the pull request's state is shown | **A header line with the current pull-request state, and inline log entries for each change.** Both are drawn from the room's log: the state the application's pull-request watch observes is an input recorded into the log (section 3.7). | Reading the live state into the view without recording it |
| 17 | Agents opening pull requests from a room in Auto mode | **Allowed.** In Auto mode an agent may open a pull request without asking; in Ask and Agent mode it asks. Merges still go through the merge gate and are the owner's act. This amends decision 1 and needs a kernel relay policy row (sections 4.3, 5.4 and 12). | Asking in every mode, as decision 1 first said |
| 18 | Threads in a room | **The owner's words:** he wants "to be able to have threads", "like slack", in the room's style, and "to @ particular agents in those threads". **Everything else about threads is a default chosen for him, not his words, and he can change any of it:** one level; only the owner starts a thread; a reply that mentions nobody starts no agent; an agent answers in the thread without naming it; a turn belongs to one place, so a message for a member that is busy in another place waits; each place has its own window, count and loop rule, with the room's one number; his own mention opens an older thread to a member; stops, pins, verdicts and approval cards are drawn in both views; the composer's Stop in a thread cancels only that thread's turns; a list of threads in the header and no unread count (sections 3.3, 3.8, 4 and 6). | One count for the whole room (section 4.1 says why not); threads inside threads; agents starting threads |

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
12. **Threads multiply the work that runs with nobody watching.** Each has
    its own count, and nothing in the room bounds their sum (section 4.7).
13. **A thread looks more separate than it is.** A member remembers across
    its threads, and can bring into one what belongs in another (section
    3.8).

## 12. Not verified, and what revisions 20 to 22 of the kernel design note change

- **Nothing in this document has been run.**
- **The in-band tool route** has never been observed on any version of
  Claude Code. Everything here depends on it.
- **The relay's policy for requests with an effect is written and not
  built** (kernel 3.11 and 4.7.2, revision 22).
  Section 4.3's pull-request stop is a requirement on it, not a fact.
  Since the owner amended decision 1 on 2026-12-22, that requirement
  follows the member's mode: creating a pull request asks the owner in Ask
  and Agent mode and is allowed without asking in Auto mode. The kernel's
  row `R-pr-open` says the same (section 5.4).
- **Not all of the kernel design note was read.** Read, in revision 19:
  sections 1, 2, 3.1, 3.2, 3.3 (the recovery steps R0 to R6), 3.5 to 3.9,
  3.11, 3.12, the head of 4, 4.1, 4.2, the budget rows of 4.3, 4.6, 4.7, 5,
  and the entries of 9 that this design touches. Read, in revision 20:
  step 6 of 3.6, the paragraph of 3.12 on a command's identifier, the row
  of 3.12 for what a service reads, row 18, and the decisions that touch
  rooms. Not read in either: 3.4, 3.10, the rest of 4.3, 4.4, 4.5, 6, 7
  and 8. Nothing here cites them. The note's network section is
  requirements, not yet a contract.
- **Who made an object is recorded nowhere in version 1.** A trusted
  record would have to be made when the object is created, by something
  other than the session that creates it. Neither the kernel nor the
  application does that, and this design does not ask them to.
- **The dispatch check, the hand-over step, one identifier for the owner's
  room post and a recorded Stop are requirements on the application's
  design** (section 5.4). The application's design, as merged, states
  them (its sections 3.4, 4.5, 5.1 and 5.4). Its sections 4.5 and 5.1 were
  searched and not read again in full for this document, so the two texts
  have not been compared line by line.
- **How long a tool call has to wait for its turn's place** (section 3.8)
  has not been measured. The events it needs are forwarded today; how late
  they can arrive is not known.
- **A mode change between the dispatch check and the kernel's admission is
  not caught** (section 4.5). An implementer that was never started can
  receive a delivery that way. This rests on kernel 2, which says what
  moves a session revision: the session's state, its instance, and a turn
  starting or ending. A mode change makes a new policy revision and is not
  in that list. The application's design now says the same: its section
  5.1 no longer gives a mode change as an example of a session revision
  moving, and says that a mode change settles neither a turn's fence nor
  a steer's. If a mode change did move the
  revision, this gap would not exist: the frozen command would be refused
  as stale and the next attempt would meet check 6.
- **Stop is best effort against a command that was already handed to the
  kernel** (section 4.6). A guarantee that one tap prevents every later
  turn would need a fence in the kernel or the application.
- **An attempt with no answer can stay unconfirmed** when its delivery was
  dropped and its session never moves (section 4.6).
- **The durable "not applied" result** (section 5.3) assumes the kernel
  accepts a late result that no query asked for, which is how row 18 is
  worded.
- **Whether a Codex adapter can meet A2 and A3** is not known. Its protocol
  was not read for this document.
- **The default limits** are estimates.
- **The size and state of the existing application's multi-agent
  feature** were not measured for this document.

**Where revision 20 says something different.** This document was written
against revision 19 of the kernel design note. It cites the public copy in
`docs/kernel.md`, now revision 27, which
keeps the section numbers cited here. The rows cited were read in revision
19 and were not each checked again in revisions 20 to 22, except row 18
(revision 20) and the grant to deliver (revision 21, below). In these
places revision 20 changes or settles what this text says, and a follow-up
to this document will fold them in:

| Here | In revision 20 |
|---|---|
| Section 4.6: an attempt with no answer can only be settled by its receipt or by the session moving | Narrowed. Every event of a step that a command caused carries that command's identifier (kernel 3.12), so admission can be learned from the events without sending the command again. A command that never arrived, for a session that never moves, is still unconfirmed. |
| Section 4.6: a restart refused as stale because a busy session moved on is one cause of an incomplete stop | Removed as a cause. A restart that only stops may name the instance it ends (kernel 3.6, step 6). The same step gives the owner's part for each state a session can be in when it is stopped; a session that is still opening is refused, and its waiting turn has to be cancelled first. |
| Section 5.3: a provider answers `failed` for an operation it never applied, from a durable record | Stated by the kernel itself, with its own word for that answer, `not_applied`; finding no trace is `not_found`, and the outcome stays unknown (row 18). |
| Sections 0 and 5.5: every member is Claude Code until the kernel has a Codex adapter | A second harness kind, Codex, is in scope and is admitted by its own launch manifest (kernel 1). Section 5.5's table has no Codex column yet. |
| Section 4.6: a cancelled turn can leave processes running | Revision 20 says more about what a cancel must stop. It has not been read for this document. |

Interface 2 of section 5.1, which revision 20 settled, is folded in.

**What revision 21 changes.** The owner accepted revision 21 of the kernel
design note on 2026-12-14, with an amendment of 2026-12-17. Of revision 21, this document read only its section 3.5 on where a service's or a
provider's input may go, and the owner's decision E1. That is folded in: a member's session holds
`deliver` for the application's service name from Add (section 5.1), and
an agent's mention reaches only such a session (section 5.2; slice 2).
Revision 21's optional policy revision on a submit and a steer, which
came from this design, was not read again for this document. The rest
of revision 21 was not read, and nothing here cites it. Of revision 22,
only the class that opens a pull request (kernel 3.11 and 4.7.2) is cited.
Revision 23 changes what a revocation and a change of mode or overrides
name (kernel 3.6, step 6). This document sends none of them, so nothing
here changes: a mode change still does not move the session revision.
