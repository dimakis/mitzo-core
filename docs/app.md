# The application: a new Mitzo on the kernel

**Status: design. Nothing here is built.** It contains no implementation.
The owner decided the questions of section 12 on 2026-12-11, changed
decision 1 on 2026-12-14, and asked the same day for the onboarding path
of section 4.12 and the pluggable knowledge store of section 3.10. Section
12.2 records his decisions from the seat that sequences this work. The
design below follows his decisions. Section 13 lists what is still open.

## 1. What this is

The owner has decided that the kernel is the base of a **new application**,
not a new route inside the existing one. The new application has no
compatibility with the existing application's sessions, history or client
messages. Two things carry over, and only two: the **work items** (read and
written through the work-item service, with its revision checks) and the
**knowledge publication**. The existing application keeps running beside the
new one until the new one covers the owner's daily work.

This document designs that application: everything above the kernel that the
owner sees and uses. The owner works mainly from a phone, so every surface is
designed for the phone first and widened for the web afterwards.

His standing direction for all of it is that simplicity is beautiful: where
there is a choice, take the simplest rule that is safe, and delete a
mechanism in preference to adding one. Section 7 is therefore as much a part
of the design as section 4.

**Sources.** Revision 20 of the kernel design note, accepted, at commit
2e4f6ef0, which this document was written against; and revision 21,
accepted on 2026-12-14 and amended on 2026-12-17, which replaces it. The
note is kept in the owner's private workspace, and its public copy is
`docs/kernel.md`, now of revision 32. Revision 22 added the
network writes, revision 23 changed what a revocation and a change of
mode name, revision 24 gave tool calls a size limit of their own and
lets an API key be added from any device, revision 26 lets one be
replaced or removed from any device, and revision 27 lets an account whose
file is damaged be seen and removed from any device. Revision 25, accepted
after them, lets a chat show a reply as it is written, the model's thinking
and a sub-agent's work, revision 31 lets an approval be answered from a
notification, and revision 32 lets one edit name several files. A
citation here by section number is to that copy: the revisions
number their sections alike, and where revisions 21 to 27, 31 and 32 changed a rule the
copy marks it with that revision and governs (section 13). Where this document
says what the kernel does, the note governs. The orchestration
proposal (`docs/orchestration.md`, pull request 28). Three studies of the
existing application: a capability audit, a survival map of its server, and
a study of its use on the phone. And the rooms design, which is owned by a
separate design session and is referenced here, not designed (section 5.4).

**Terms.**

| Term | Meaning |
|---|---|
| Kernel | The long-lived process this repository builds. It owns sessions, turns, operations, approvals and the log. |
| Session, turn, operation, approval, grant, mode, origin | The kernel's own terms, used here exactly as the kernel design note defines them. |
| Gateway | The application's first process. It signs the owner's devices in and relays the owner's commands and the kernel's events. |
| Services | The application's second process. It provides the Mitzo tools to sessions and runs the session inbox, the pull-request watch and the flow runner. |
| Owned state | A fact that only the application knows, kept in one of the application's two stores. |
| Derived state | A fact computed from someone else's log up to a cursor, kept only to be fast, and safe to delete. |
| Cache | The last reading of an outside source that has no log to follow, kept with the time it was read, and safe to delete. |
| Session inbox | The one queue of inputs waiting for a session that did not come from the owner (section 5.1). |
| Wake | One inbox row: one input for one existing session, delivered once. |
| Flow | A versioned sequence of agent turns, by named roles in sessions the owner opened, for one work item, that the owner starts and that never recurs (section 5.2; `docs/flows.md`). |
| Seat | A lasting role with a charter and an address, held by one session. |
| Worker | A session opened on behalf of a seat's session. |
| Today's app | The existing Mitzo application. |

## 2. Five rules

Everything below follows from these. Each has a test, so that it is a
property and not an intention.

1. **One fact has one home.** The kernel's log is the only record of
   sessions, turns, operations, approvals and content. The work-item service
   is the only record of work. The orchestrator's ledger is the only record
   of pipeline runs. The application is the record only of what none of them
   knows. Anything else it keeps is a derived table or a cache, and either
   can be deleted. *Test: delete every derived table and every cache and
   restart, with every source reachable; every screen shows what it showed
   before.*
2. **A cursor is the only way to catch up.** A client says where it is and
   receives what follows. A view is a state at a cursor plus the events
   after it. There are no per-event acknowledgements, no snapshot offers, no
   periodic resynchronisation and no reset reasons. Each source has its own
   cursor, and section 3.3 says what that means for a screen that shows
   several. *Test: for each feed, cut a device's connection at every point
   of a recorded history; when every feed has caught up, the device shows
   the same thing as one that never left.*
3. **A list that could not be checked says so.** Every list is built from
   named sources. A source that cannot be read shows "couldn't check" with
   its name and, where there is a cached reading, that reading with its age.
   It never shows an empty list. *Test: make each source fail in turn.*
4. **Nothing the owner has to see expires out of sight.** A thing that
   waited for the owner and ran out of time stays listed, says that it ran
   out, and offers the next step. *Test: let every kind of item expire; each
   is still listed.*
5. **Only a signed-in device makes the owner's commands.** A command in the
   owner's name, to the kernel or to GitHub, is forwarded as the device made
   it, at once or not at all. There are two exceptions, and both only
   delay. The text of a message: the gateway may hold it until the session
   can take it, and then chooses only whether it goes as a turn or as a
   steer. And a stop's commands: they wait for services to confirm the
   hold, for no longer than a short configured time (section 4.5). No tool
   handler, service or
   stored row of anyone else's can cause an owner's command or change one.
   *Test: drive every tool and every inbox path with hostile input, and fill
   the services' store with forged rows (an owner's message, an answer, a
   device); every command the kernel records from the owner is one a
   signed-in device made, or carries the unchanged text of a message that
   one made, for the session it named.*

## 3. Architecture

### 3.1 The pieces

```
phone, web ──► gateway ───(owner's role)───► kernel ◄── contained sessions
                 │                             ▲
                 │ requests                    │ (provider and service roles)
                 ▼                             │
              services ────────────────────────┘
                 │
                 ├──► work-item service (revision-checked)
                 ├──► knowledge publication (read only)
                 └──► GitHub (read only: pull requests)

gateway ──► orchestrator        (pipeline events by cursor; his commands)
gateway ──► work-item service   (the owner's own reads and edits)
gateway ──► GitHub              (the owner's merge, with his own login)
orchestrator ──► services       (a pipeline's last stage hands one wake to the inbox)
flow runner ──► inbox           (both in services: each role's turn of a flow, by execution ID)
```

Each process has its own store. The gateway reads the services' store and
never writes it. Services never open the gateway's store (section 3.4).

| Piece | Owns | Holds | Restarting it |
|---|---|---|---|
| Kernel | Sessions, turns, operations, approvals, content, budgets, the log | The model credentials, in its relay | Ends every running turn. Nothing is re-run. Not gentle, by design. |
| Orchestrator | Pipelines, triggers, the run ledger | No login and no model credential. A credential of its own that names it to the application's services, for its hand-overs (section 3.4). | Does not touch a session. |
| Work-item service | Work items, briefs, artifacts, revisions | Nothing of the kernel's | Does not touch a session. |
| Gateway | Sign-in, devices, the relay of commands and events, the owner's messages that are waiting to be sent, derived indexes | The owner's role at the kernel; the owner's GitHub login, used only for his own merge | Stops no turn. Devices reconnect and read from their cursors. While it is down the inbox delivers nothing (section 3.4). |
| Services | Tool providers, the session inbox, pull-request watch, the rooms module, the flow runner and its run ledger (`docs/flows.md`, section 6) | A provider's role and a service's role at the kernel; a read-only GitHub credential of its own for the pull-request watch | Stops no turn. A Mitzo tool call already sent waits for it to return, up to the call's deadline. |
| Client | What is on screen, and an outbox | A device login | Nothing. |

Two properties of the kernel make this arrangement simple, and the
application must not undo either (kernel design note, section 3.12): no
client's disconnection changes a session, and a grant is not a login.

### 3.2 Commands

The application sends the kernel's commands and adds none of its own.

- **A command is made on the device.** The device gives it a command ID and
  names the revision the kernel asks for: the session revision for most
  commands, and the policy revision for a change of mode or of the
  named-tool overrides (kernel 3.6, step 6). The gateway forwards it unchanged
  under the owner's role and returns the kernel's receipt. A retry is the
  same command with the same ID, from the device's outbox, so a phone that
  loses its connection mid-send cannot send twice. Two things are
  delayed and nothing else is: a message the session cannot take yet,
  whose text is sent later, unchanged; and a stop's commands, which wait a
  short configured time at most for services to confirm the hold (rule 5
  and section 4.5).
- **What the owner can send:** open, close and restart a session; revoke its
  grant; change its mode, its named-tool overrides and its budget; set the
  daily cap; submit, steer and cancel a turn; answer an approval; acknowledge
  an unknown outcome; retry containment; abandon a session. That is the
  kernel's list (sections 3.5 and 3.6 of the note), and the client has one
  control for each.
- **A refusal is shown as what it is.** Every refusal code and every reason
  in the kernel's closed lists has one plain sentence and one next step in
  the client. A test walks the lists in the kernel's schemas and fails if
  one has no text.
- **Services send two commands only:** `turn.submit` and `turn.steer`, under
  a service's role or naming the operation they serve, so that the kernel
  sets the origin (section 5.1). They open a session only through the one
  door the kernel gives a provider: serving an approved operation of a tool
  that opens a session (section 4.6).

### 3.3 Events

- **The gateway keeps one subscription to the kernel** and relays events to
  signed-in devices in the kernel's own shape. It does not translate them
  into a second vocabulary. The existing application has a large module
  that is such a translation, and much of its client's recovery machinery
  exists to keep the two sides of it in step.
- **A device asks for what it is showing**, as two subscriptions: every
  session's events without content, and the one open chat's events with
  content. The event interface is gaining a filter by session and by group
  of event for this.
- **A device starts from the kernel's own read of current state.** The
  kernel's session reads, planned with its client commands, return each
  session's state, revision, current turn, pending approvals and holds,
  with the cursor they are as of. The device shows that and then applies
  the events after that cursor.
- **The gateway keeps derived indexes only for what that read does not
  carry:** the history part of Needs you (approvals that expired, turns
  that failed), where each turn of each session starts, and when the owner
  last wrote in each chat. Each is a pure function of the log up to a
  cursor and is stored with that cursor. The kernel reads events only
  forwards from a cursor, so the index of turn starts is what lets a phone
  open a long chat at its end.
- **The gateway's kernel-derived indexes advance together**, in one write
  for each event, so they share one kernel cursor.
- **Four sources, each with its own cursor.** The kernel's events; the
  changes in the gateway's store (a chat was renamed, an item dismissed);
  the changes in the services' store (a question was asked, an inbox row
  changed state, a pull request was read again); and the orchestrator's
  events. A device's one stream carries all four, and each event is marked
  with its source and that source's cursor. Work items are read on demand
  from their service and are not a feed.
- **There is no order across sources, and no screen pretends there is.** A
  list shows each source as of that source's own cursor. Where a row joins
  two sources, it joins by ID: a question names its session, and the
  session's state beside it is the kernel's as of the kernel cursor. So a
  row can for a moment show a new question beside a slightly older session
  state. Each part is correct for its source, and the row settles when the
  slower feed catches up.
- **A delivery decided on a stale view is safe.** The two deliverers
  (sections 4.5 and 5.1) each act on their own rows and the kernel's
  events. If the session has moved on by the time a command arrives, the
  kernel refuses it as busy or stale, nothing happens, and the deliverer
  tries again on the next event. No correctness rests on two sources
  agreeing at one instant.

| Transport | For | Against |
|---|---|---|
| **One event stream down, plain requests up (recommended)** | The stream resumes from a cursor by itself; a command is an ordinary request with an ID and a receipt; one of each | Needs care with long-lived connections on a phone in the background, which push notifications cover |
| A socket for both directions | One connection | Commands and events share a failure mode; the existing application's delivery defects grew here |
| Both, side by side | Nothing | The existing application runs both "during a migration" that did not end |

### 3.4 One process or two

The kernel treats the application's server as trusted. Its design note says
plainly that if one process holds both the owner's credential and a
provider's, the kernel cannot tell an owner's command from one that a tool
handler sent. The owner's credential can answer approvals, change a mode to
Auto and open a session with no approval. A tool handler runs on input that
an agent chose.

| Option | For | Against |
|---|---|---|
| **Two processes, each with its own store: a gateway with the owner's credentials, and services with a provider's and a service's (recommended)** | Code that handles an agent's input runs in a process that holds none of the owner's credentials and cannot write anything the gateway sends in his name. The gateway stays small enough to read in one sitting. | Two supervised processes, two stores and one local channel between them |
| One process, with a rule in the code that only request handlers may reach the owner's credential | One process and one store | The rule is a lint. A mistake in one tool handler is a way past every approval. |

Two processes on one shared store would not be enough. If services could
write the queue of the owner's waiting messages, a mistake in a tool handler
could put text there and the gateway would send it as his. If services could
read device logins, they could act as a device. So the split is of the
stores as well:

| | Gateway's store | Services' store |
|---|---|---|
| Holds | Devices and their logins; the owner's messages waiting to be sent, which include his answers to questions; which items he has dismissed; the holds he has placed on sessions' inboxes; chat names, pins and archive marks; his reactions to agents' messages; his agent profiles; his notes on pull requests; the kernel-derived indexes | Seats; questions agents asked; the session inbox; the last reading of each pull request; the rooms tables |
| Written by | The gateway only | Services only |
| Read by | The gateway only. The services' database role has no right to it (section 3.5). | Services; and the gateway, read-only, to show it, and to work out which place of a room a running turn belongs to (section 4.5) |

- **From the gateway to services there is one local channel.** It carries
  the owner's changes to things services own: an edit to a seat, the
  cancelling of an inbox row, and his own post in a room, for the room's
  record. It also carries his holds on sessions' inboxes: the whole current
  set whenever services connect, and each change after that. None of these
  is a command to the kernel. Each message on the channel carries the
  identifier of the device's request that caused it, the gateway repeats it
  until services answer, and services apply it once for that identifier.
- **The gateway forwards session state to services.** The kernel lets a
  service read the state events of the sessions it serves and no others.
  The inbox delivers to any session, so the owner has decided that the
  gateway, which reads every session, forwards each session's state events
  to services, without content. Nothing in the kernel changes and no read
  rule widens. That is how the inbox learns when a session becomes free,
  and the revision, turn and instance its delivery has to name (section
  5.1).
- **The forwarded feed resumes from a cursor, like every other feed.** Each
  forwarded event carries the kernel's cursor. Services store the last
  cursor they applied in the same write as what they learned from it. When
  the channel comes up, services name that cursor and the gateway resumes
  from it, with no gap and no duplicate. If the kernel can no longer read
  from that cursor, the gateway sends each session's current state as of a
  new cursor, as a device gets it (section 3.3), and continues from there.
  Catching up is part of the exchange below: nothing is handed over until
  services have applied the feed up to the cursor the gateway had when the
  channel came up. So a cut in the feed delays delivery and the settling of
  a "delivery unknown" row; it loses neither.
- **Stopping an agent never depends on services.** A hold is the owner's
  decision, so its home is the gateway's store. The gateway waits for
  services to confirm a hold before it sends a stop's commands to the
  kernel, and it waits no longer than a short configured time: if services
  do not answer, the commands go anyway (section 4.5).
- **Everything else on the channel stays pending until services answer.**
  If services are down, a seat edit, the cancelling of a row or a post in
  a room is not lost and has not failed. It is shown as pending, and it
  takes effect when services answer. The owner is never told that a
  request failed when it can still happen.
- **Every caller of services is authenticated.** There are two: the
  gateway, on its channel, and the orchestrator, on the interface by which
  a pipeline hands over, reads by key, lists its undelivered rows,
  cancels and removes (section 5.1). Each is a named caller with a
  credential of its own, kept in the operating system's keychain like the
  others. Services accept from the orchestrator only those five requests,
  and only for groups that are pipelines; they
  accept nothing of the gateway's kind from it. How the two credentials
  are made and replaced is not specified here (section 13).
- **The inbox hands nothing over that the gateway might have stopped.**
  Services keep no record of holds of their own. Three rules, all on their
  side. Before each hand-over they apply everything the gateway has sent.
  While the channel to the gateway is down, the inbox hands nothing over.
  When the channel comes up, at a start or after a break, services first
  take from the gateway the current holds, every message it still has for
  them and the forwarded state events they missed, and no hand-over happens
  until that exchange is complete. A
  stop made while services were down is in the gateway's store and has not
  been received, so "apply what was received" would not be enough.
- **What that costs.** While the gateway is down or cannot be reached,
  input from agents and services is not delivered. Running turns are not
  affected, and delivery resumes when the exchange completes. The owner's
  own messages are the gateway's to send in any case.
- **From services to the gateway there is only what the gateway chooses to
  read and show.** The gateway never turns a row it read from the services'
  store into a command or a message in the owner's name. A question's text
  comes from services and is displayed; the answer's text is typed on a
  device and is kept in the gateway's store.
- **Credentials are in neither store.** Each process keeps its own in the
  operating system's keychain: the gateway its kernel credential and the
  owner's GitHub login, services their kernel credentials and a read-only
  GitHub credential that can read pull requests and checks and write
  nothing. The pull-request watch never uses the owner's login.

**What the split does not do.** The database keeps the services' role out
of the gateway's store (section 3.5). But both processes run as the owner's
operating-system account, and each keeps its credentials in his keychain,
so the split guards against a mistake, not against a hostile program
running as the owner. The kernel design note says the same
of its own trust in the application's server. What a mistaken tool handler
can still do is show the owner something false, such as a question nobody
asked. It cannot answer for him.

Splitting later means untangling; splitting at the first slice costs one
process definition and one channel.

### 3.5 Where state lives

| Fact | Home | In the application |
|---|---|---|
| A session's state, turns, operations, approvals, transcript, usage, budget | The kernel's log | Derived indexes, in the gateway's store |
| Which session opened which | The kernel's log (each open records what it was opened for) | Derived |
| Work items, briefs, artifacts | The work-item service | Nothing |
| Knowledge | The knowledge publication | Cache, services' store: what a new chat is told of it, from which revision, and when that was last checked |
| What a chat was told when it opened | The application: the kernel's log has its digest | Owned, gateway's store |
| Pipelines, runs, stages | The orchestrator's ledger | Nothing |
| Pull-request state | GitHub | Cache: the last reading of each pull request, and when |
| A chat's name, pin and archive mark | The application | Owned, gateway's store |
| The owner's reactions to agents' messages, which no agent is told of | The application | Owned, gateway's store |
| The owner's agent profiles, with every revision | The application | Owned, gateway's store |
| The owner's messages waiting to be sent, and his answers | The application | Owned, gateway's store |
| Which finished items the owner has dismissed | The application | Owned, gateway's store |
| The holds the owner has placed on sessions' inboxes | The application | Owned, gateway's store |
| Devices and their logins | The application | Owned, gateway's store |
| Notes on a pull request (merge order, a comment) | The application | Owned, gateway's store |
| Seats: name, address, charter, scope, current session, and the seat's own work item | The application | Owned, services' store |
| Questions agents asked the owner | The application | Owned, services' store |
| The session inbox | The application | Owned, services' store |

A table in either store is one of three kinds, and there is no fourth:

- **Owned.** Only the application knows it.
- **Derived.** Computed from a log up to a cursor, and stored with that
  cursor. Dropping it loses nothing: it is rebuilt from the log.
- **Cache.** The last reading of an outside source that has no log to
  follow, stored with the time it was read. Dropping it loses nothing while
  the source can be read. While the source cannot be read, a screen shows
  the cached reading with its age and says it could not check (rule 3).

**The database.** The owner requires a production database for the
application's stores, and not single-file databases only. So the stores
are in PostgreSQL, and this is what lives where:

| What | Where | Why |
|---|---|---|
| The gateway's store | PostgreSQL: its own schema and its own role | Owned state that must survive, be backed up and be restored |
| The services' store, with the rooms tables | PostgreSQL: its own schema and its own role | The same |
| The work items | PostgreSQL: the work-item service's own database, once the items are migrated (slice 30). Until then, the service's existing single-file store, inside today's app and then in the service's own process (slice 29). | The one store that exists today and has to be moved |
| Derived tables and caches | With the store they belong to | They can be dropped and rebuilt; they are not backed up |
| The kernel's log | The kernel's own durable log, on local disk. **Not affected.** | The kernel decides and records every effect before it happens, and must not wait on a database server to do so |
| The orchestrator's run ledger | Its own journal, as the orchestration proposal has it. Not affected. | The same reason |
| A device's outbox | On the device | It exists for when nothing else can be reached |
| Credentials | The operating system's keychain, never a database | Section 3.4 |
| A session's working copy and its harness's saved state | Local disk, under the kernel's containment | They are the session's, not the application's |

- **One server, separate roles.** The gateway's role writes its own schema
  and reads the services'. The services' role has no right at all on the
  gateway's schema. So the rule that services never open the gateway's
  store is enforced by the database, and no longer by convention. Each
  process holds only its own database credential.
- **A single-file database is for tests and for development on one
  machine.** It has no schemas, roles or grants, so it cannot show the
  boundary between the stores. The same tables and the same migrations run
  on both, except the statements that make schemas, roles and grants,
  which run only on PostgreSQL; CI checks that. Every check of what a
  role may do runs against PostgreSQL in CI. Nothing in production is
  single-file.
- **Migrations are versioned and only go forward.** Each store's schema has
  a version, and a process refuses to start against one it does not know.
- **Where the server runs.** On the owner's machine at first, as one more
  supervised service, with a backup and a restore that is tested. Nothing
  in the design ties it there: moving it to a managed server is a change of
  address and credentials.
- **The path.** The application's own stores are new and start on
  PostgreSQL; there is nothing to migrate. The work items are in today's
  app's single-file store. They are cleaned up there (slice 28). The
  service is then lifted out into its own process, still on that store
  (slice 29). Last, the items are moved to PostgreSQL with their
  revisions, artifacts and hashes verified, and the service is cut over to
  it (slice 30).
- **Stopping does not depend on the database, and its hold is not lost.**
  A command to the kernel needs no store. If the database cannot be
  reached, the gateway still forwards the owner's commands, a stop
  included. The hold of that stop cannot be recorded in the store, so the
  gateway writes it to a small file of its own on local disk, keeps it in
  memory, and sends it to services over the channel as usual. The stop
  shows "stop incomplete: the hold is not recorded yet". When the database
  returns, the gateway writes every such hold into its store before it
  completes its exchange with services, and services hand nothing over
  until that exchange is complete (section 3.4). So an inbox row that was
  waiting for the stopped session is not handed over when the database
  comes back. While the database is down services hand nothing over in any
  case, because the inbox is in it. Whatever else needs a store is shown
  as unavailable.
- **A device's login is checked without the database.** Only a signed-in
  device makes the owner's commands (rule 5), and devices and their logins
  are in the gateway's store. So the gateway also keeps, in memory and in
  a small file of its own on local disk, what it needs to verify each
  current login, and nothing that could be used as one. The file is
  written so that it can only be too strict: a revocation is written to
  the file before the store, and a new login to the store before the file.
  While the database is down, the gateway checks logins against that copy,
  also after it restarts. What narrows works in an outage and what widens
  waits: a device can be revoked, and the revocation is written into the
  store when the database returns, as a hold is; signing in a new device
  is refused as unavailable. When the database returns, the store, with
  those revocations applied, rewrites the file.
  *Built so far: the copy in memory, for a stop only. A device whose login
  the store said was live in the last 15 minutes can still stop a session;
  everything else is refused as unavailable. So is revoking a device: one
  revoked before the outage is refused, but during it a device keeps its
  stop until those 15 minutes are over. There is no file, so a gateway that
  restarts meanwhile knows no login, and it does not serve until the
  database is back.*
- **What it costs.** One more service to run, back up and upgrade on the
  owner's machine, where a file needed none.

What is absent is the point. By the audit's count, the existing application
keeps about twenty separate tables of request IDs and receipts, thirteen
tables of grants, and ledgers for workers and for the merge queue that an
agent keeps up to date by hand. None has a row above, because each restates
something the kernel, the work-item service or GitHub already records.

### 3.6 Work items

The new application and today's app both write work items while they run
side by side. The work-item service already takes many writers: every change
names the revision it expects and carries a request ID, and a conflict means
read again and apply again. So:

- **Everything goes through the service's interface.** Neither process ever
  opens the service's store.
- **For agents: one tool provider and one read path.** Read an item, list
  and search, change an item against an expected revision, save an artifact,
  and read an artifact by range. The kernel gives each call an operation ID
  and the calling session's ID; the provider uses the operation ID as the
  request ID, so a call repeated after a crash changes the item once. The
  existing application serves these tools through three bridges, with a
  different set on each and two overlapping read tools. One replaces them.
- **For the owner: the Work tab** reads and edits through the gateway, with
  the same revision check. A conflict reloads the item and shows what
  changed; it never overwrites.
- **A result larger than the kernel's bound** is cut by the kernel, so the
  artifact tool offers ranged reads itself. There is no general store of
  oversized tool results.

| Where the service runs | For | Against |
|---|---|---|
| **It stays where it is, inside today's app, while the two run side by side; it is lifted out into its own process before today's app is retired (recommended)** | Nothing moves now; the new application depends only on the interface | Retirement gains a prerequisite, and the new application's work items are unavailable while today's app is down |
| Lift it out first | The new application never depends on today's app | A change to today's app before anything new is usable |

The owner decided this as recommended, and added a requirement: before he
switches to the new application, the work items are cleaned up and
migrated, not left behind. The items are cleaned up; the service is lifted
out of today's app into its own process, on its existing store; and then
the items are moved to the production database of section 3.5 and the
service is cut over to it (section 9, slices 28 to 30).

### 3.7 Knowledge

- **A session's standing instructions are compiled when an instance is
  launched**, from the latest verified publication for the session's
  audience (section 3.10), the seat's charter if it
  has one, and the chat's profile. The kernel records their digest in the
  launch record, and the chat's information sheet shows the publication's
  revision.
- **The services process makes the knowledge part, and the gateway puts the
  whole text together.** Services read the documents the configuration names
  from the latest verified publication and keep the text in their store, or
  the code of why there is none. Before an open, a device asks the gateway
  for the chat's text. The gateway reads that row, adds the other parts, and
  keeps the text and what each part is from under its digest, in its own
  store and where the kernel's daemon finds it. Then it gives the device the
  digest to open with. So what a services process that is mistaken writes in
  its row can reach a new chat's instructions: it is as trusted as the
  answers of the read-only tool, which come from the same process.
- **A running instance keeps what it started with.** A newer publication
  reaches a session when its next instance is launched. There is no
  mechanism that injects one between turns.
- **One read-only tool** answers from the latest verified publication and
  names the revision in its answer. It is allowed in every mode.
- **If no publication can be verified**, opening a session says so, and the
  owner chooses whether to open without it. It is never silently empty.
- **A chat with a working copy is told to read its repository's
  `AGENTS.md` and `CLAUDE.md` first**, in one fixed line of its
  instructions (`crates/kerneld/src/working-copy-instructions.txt`). The
  model reads the files itself, inside its sandbox: nothing loads them for
  it, and the application does not read the working copy.

Saving drafts and capturing notes into the knowledge store are writes, are
not in the prototype, and are named in section 8's order. Where knowledge
is kept, and how it is searched and consolidated, is a backend behind one
interface (section 3.10).

### 3.8 Signing in is not authority

A device login lets the owner send commands and answer approvals. It is not
what a session runs under. When a login expires, the device is refused and
asks the owner to sign in again; every session, turn and pending approval is
unchanged, and after signing in the same owner answers the same approval.

Signing out does not stop any agent. Stopping agents is its own control,
in two strengths. **Stop all agents** holds every inbox and sends one
restart for each session, so that containment ends every process a session
started. It is a recorded batch and not a fence: each session has its own
answer and its own observed outcome (section 4.5), and some cannot be
stopped at once. A session that is still opening, one that could not be
shown stopped, and a restart refused for lack of capacity each stay "stop
incomplete", and a turn that was waiting can still start. The screen lists
every session that is not yet stopped, and why. It can be undone, because a
session reopens when the owner next writes to it. The restarts go to the
kernel once services confirm the holds, or after the short configured
wait if they do not (section 4.5). **Revoke all** revokes every grant; under the kernel that is final, and
those sessions can then only be closed. Each says
how many sessions it will affect before it acts. Removing a lost device
ends that device's login and offers both beside it.

### 3.9 Where the code lives

**In this repository, under `apps/`.** The owner decided this on
2026-12-14, as the seat that sequences this work relayed it. It replaces
this document's earlier recommendation of a new repository (decision 1,
section 12).

- **`apps/gateway`** is a crate of this repository's Rust workspace. It
  reuses the kernel's client library, the one the version 1 integration
  builds for the kernel's transport, rather than a second client of its
  own. That settles the gateway's language. The workspace's members are
  `crates/*` and each application crate by name, and the agent
  instructions say that kernel crates live in `crates/` and application
  crates in `apps/`. The gateway's crate keeps the naming rule:
  `mitzo-gateway`.
- **`apps/maintenance`** is a crate of the workspace too: the client that
  runs a scheduled job's model step as one turn in a long-lived session
  (section 3.10). It is a third process beside the gateway and the
  services process, run by the job that needs it.
- **`apps/client`** is the web client of section 4.10, built for the
  phone first. It is a port of today's app's frontend (React and Zustand),
  keeping its design language: its theme tokens, chat header, message list
  and composer. What changes is its data layer, which is rebuilt on the
  kernel's events and the gateway's commands (section 3.3). The port
  follows the rules of the frontend audit, so that the workarounds of
  section 7.1 do not come with it.
- **The kernel never depends on `apps/`.** No crate outside `apps/` may
  name one inside it, and `apps/gateway/tests/dependency_direction.rs`
  fails the build if one does.
- **A pull request that changes only `apps/` skips the macOS containment
  jobs**, so the application does not spend the kernel's scarce macOS
  runners. CI decides that with `.github/scripts/ci-scope.sh` (pull
  request 72, with the owner's approval, since `.github/` is protected).

| Option | For | Against |
|---|---|---|
| **In this repository, under `apps/`, with the gateway in the Rust workspace (decided)** | One place; the gateway reuses the kernel's client library and types directly, with no pinned copy of the schemas to keep in step | The kernel's gates and protected paths now sit beside application code, which is why the kernel never depends on `apps/` and application-only changes skip the macOS jobs |
| A new repository, which takes the kernel's schemas at a pinned revision (this document's earlier recommendation) | The kernel repository keeps its narrow purpose | One more repository to provision, and a second client of the kernel to keep in step |
| In today's app's repository | Reuse is one import away | So is every workaround in section 7; and one hand-kept file there is touched by more than a third of the open pull requests the survival map listed |

Code from today's app that survives (section 7.2) is copied in deliberately,
one module at a time, with its tests.

### 3.10 The knowledge store is pluggable

The owner asked that the knowledge store be pluggable: an interface with
backends behind it, where a folder of Markdown files is the default
backend and not an assumption. Section 3.7 is the read path, the verified
publication compiled into a session's instructions. This section is the
store that publication is built from, and the writes, searches and
upkeep that act on it.

**Two layers.** The owner named four things the store does: write,
search, consolidate and provenance. Those are the store's interface, as
agents and the owner use it. Underneath, a backend implements a fixed set
of operations, and everything the store does, those four and the rest of
this design, is made of them. Nothing in the application reaches past
the backend's operations.

| Backend operation | What it does | What it never does |
|---|---|---|
| **Write** | Saves an entry, or a new revision of one, as a draft, with its provenance and its audience; or a draft of an entry's label record (below). A write carries a request ID and, for a revision, the revision it expects; a repeated write returns the same revision, and a stale one is refused as a conflict. | Accept anything. |
| **Accept** | Makes a draft revision accepted knowledge. Only the owner's command makes this call, and only through the gateway (rule 5); the services process never does. The Markdown backend carries it out as a reviewed merge, so acceptance there is the same act as today. For a label draft it also writes the owner's accept to the backend's accept record (below). | Accept a revision that is no longer the latest draft of its entry. |
| **Read** | Returns one entry at one revision, if the caller's audience allows it. | Return an entry above the caller's audience. |
| **List** | Returns every accepted entry at or below the caller's audience, at one revision of the store, with a cursor to page. This is what builds the verified publication of section 3.7, one for each audience (below), and the publication's builder is the only caller that lists. | Skip an entry silently. A page it cannot read is an error. |
| **Search** | Returns entries that match a query, each with its revision, an excerpt and a summary of its provenance, filtered by the caller's audience. The answer names the backend and the revision of the store it read. | Return an empty answer for a store it could not read. That is an error with a reason (rule 3). |
| **Provenance** | Returns, for one entry and revision, its sources, the period it applies to, when it was last verified, who changed it and why, and its audience. | Invent a date or a source. What is unknown is returned as unknown. |
| **Export and import** | Moves every entry with all its revisions, provenance and audience to another backend, with counts and hashes equal before and after. | Drop a revision or an audience. |

**Consolidation is not a backend operation.** It needs judgement, which a
backend does not have. It is done above the backend, by a job: its
deterministic code reads the entries it needs, puts them in one request
to a model, and turns the model's answer into drafts that cite the
entries they would change: merge two entries, retire a stale one, promote
a repeated note into curated guidance. Its output is drafts for the owner
to accept, never accepted changes.

In version 1 the model step is one agent turn on an inexpensive model, in
a long-lived session, run by `apps/maintenance` (section 3.9). The owner
chose that on 2026-12-14 (section 12.2), as option E2(b) of revision 21 of
the kernel design note. The owner accepted revision 21 that day, and it
landed in his private workspace at commit 9c485aec, where it supersedes
revision 20. The public copy, `docs/kernel.md`, carries it (section
14.1, E2). How it runs:

- **The owner opens one session for the work**, in Agent mode, with the
  exchange directory as a write root, and grants the job's service
  `deliver` there and nothing else.
- **`apps/maintenance` delivers the turn itself**, as `service:<name>`,
  not through the session inbox of section 5.2. It leaves the request in
  the exchange directory, delivers a short turn naming it, waits for the
  turn to end from the session state the gateway forwards to the service,
  and reads the JSON reply the model wrote there with its own Write tool.
  It never opens, cancels, restarts or approves anything. A request is
  named by the digest of its text and a resend carries the same command
  ID, so one attempt never makes two turns.
- **The model never calls the backend.** It sees only what the job put in
  its request. Audience is enforced where the job reads: the job reads at
  its own audience, which for the owner's store is the owner's. The
  session's roots must not include the store's files, so that the rule
  that the new application never reads those files outside the backend
  holds.
- **The reply is a proposal, not a write.** The job's deterministic code
  validates it and writes the drafts. Today that job is the existing
  memory maintenance of the owner's Markdown store: its leases,
  validation, attribution and draft commits are unchanged, and the owner
  accepts a draft by the reviewed merge that is the Markdown backend's
  Accept. A job on another backend writes its drafts with Write, where
  the draft-only rule and the drafts' audience labels apply.

- **Every entry carries an audience label**, and the backend enforces it
  on every read, list and search. A backend that cannot enforce audiences
  may hold only entries whose audience is public, and the application
  refuses to write any other entry to it.
- **A caller's audience comes from a trusted record, never from the
  call.** The kernel gives every tool call the calling session's ID. A
  session's audience is set by the owner, for the session or for its seat,
  through the gateway's channel, as a seat edit is (section 3.4), and kept
  in the services' store. The tool provider looks it up by that session
  ID. A tool argument can narrow the audience and never widen it. A
  session with no audience set reads only public entries. The owner's own
  reads go through the gateway with his audience.
- **Revisions are required of every backend.** Write, accept, read,
  provenance and export all work by revision, so a backend without
  revision history cannot pass the conformance suite.
- **A backend declares what else it can do**, from a closed list:
  full-text search, semantic search and audience enforcement. The client
  disables what a backend lacks and says why, as it does for a harness's
  capabilities (section 4.9).
- **Agents reach the store through the services process**, as tools: write
  a draft, read, search, read provenance. Reads, search and provenance are
  read-only and allowed in every mode; a write asks or not by the
  session's mode like any other tool. Acceptance is the owner's only.
  Neither application store keeps the entries: at most a derived search
  index or a cache, under the rules of section 3.5.
- **Today's app keeps reading the same store while both run.** The
  knowledge publication is shared with it (section 1), and its tools read
  and write the Markdown files directly today. So while both run, today's
  app is one more writer of the default backend, as another person editing
  the files would be: its commits are revisions like any other, and the
  backend reads them through Git, not from a cache that it could miss. The
  new application never reads those files outside the backend. Changing
  to another backend waits until today's app has retired, because it would
  cut today's app off from the shared knowledge; the configuration
  refuses it until the owner has recorded that today's app is retired.
- **Writes made outside the application follow the same two rules.**
  - *Accepted means on the accepted branch, whoever merged it.* In the
    Markdown backend an entry is accepted exactly when it is on the
    repository's accepted branch. The application's own way to put it
    there is the owner's accept command through the gateway; a reviewed
    merge made by a person or by today's app counts the same, because the
    branch is the record. Anything elsewhere, such as a commit on another
    branch, is a draft.
  - *An entry with no valid audience label is the owner's only.* It is
    never public. Today's files carry no labels, so the existing store is
    readable by the owner alone until its entries are labelled, and
    labelling them is part of moving the knowledge store to the new
    application (section 8.4).
- **The existing entries are labelled before the switch, and again while
  today's app runs.** Without labels, the rule above makes every existing
  entry the owner's only, and agents would lose all the knowledge they
  read today. So before the switch, a labelling pass gives every existing
  entry a default audience:
  - *work*, the audience the owner gives to his work sessions and seats,
    above public and below the owner's only, for every entry,
  - *except* an entry in a part of the store that its own governance
    declares private, such as a career or a health area, which is
    labelled the owner's only.

  **An entry's label is its own record.** Each entry has one label
  record, kept apart from the entry's file and with its own revisions.
  Write saves a label draft as it saves an entry's: with the label
  revision it expects and a request ID, so a repeated write returns the
  same draft and a stale one is refused as a conflict. Accept accepts the
  latest label draft of an entry, as it does an entry's. A label draft
  names the entry, not one of the entry's revisions, so a change to the
  entry's text does not make it stale.

  The pass writes each label that way, as a draft, and records its
  provenance: that the labelling pass set it, by which of the two rules,
  and when. Its request ID is made from the entry and the rule, so
  running it again repeats a waiting draft instead of adding one. Nothing
  it writes is accepted until the owner has reviewed it; he can change any
  default before he accepts (rule 5). Until the pass has run and its
  labels are accepted, an unlabelled entry stays the owner's only. The
  pass is a migration step of the application, not a backend operation.

  **A label counts only when the owner accepted it through the gateway.**
  A label decides who may read an entry, so the rule that anything on the
  accepted branch is accepted, whoever merged it, does not apply to
  labels. Accept, for a label, writes the owner's accept (the entry, the
  audience and the label revision) to the backend's accept record, which
  only Accept writes, and only from the owner's command through the
  gateway (rule 5); in the Markdown backend that record is outside the
  repository, so no merge reaches it. The audience the backend enforces
  on every read, list and search is the label the owner last accepted
  there. A label that reached the accepted branch any
  other way, by today's app, one of its agents or a person, changes
  nothing. A label is **unconfirmed** when the entry's label record on the
  branch has changed since the label revision named in the owner's last
  accept for that entry. While it is unconfirmed, the entry is the
  owner's only and he is shown the label. Once he has decided, by either
  way below, the record he decided is no longer newer than his accept, so
  the entry has his accepted audience again. So no write outside the
  owner's command can widen an entry's audience.

  **The owner decides a label by accepting one; nothing is rejected.**
  Every decision is an accept, so the backend needs no reject:

  - *To take a label shown to him*, a waiting draft or an unconfirmed
    label from the branch, he accepts it. For an unconfirmed label, his
    one command has the gateway write it as a label draft and accept that
    draft, both under his command's request ID, so a repeat has one
    effect.
  - *To decline it*, he chooses the audience he wants instead, the
    owner's only included, and that one is written as a draft and
    accepted the same way. A declined draft stays as it was and has no
    effect. A declined branch label is replaced: his draft is a new
    revision of the same label record, written on top of the branch's, and
    his accept names it, so the record is no longer newer than his accept
    and his chosen audience takes effect.
  - *The pass and a decided entry.* The pass drafts only for an entry with
    neither an accepted label nor a waiting draft. Declining is an accept,
    so a declined entry has an accepted label and the pass leaves it
    alone; it never has to propose again under a request ID it already
    used. A draft he leaves undecided stays waiting, and the pass adds
    nothing beside it.

  **Today's app writes no labels, so the pass is not run only once.**
  While today's app runs it keeps writing the Markdown files (the bullet
  above on today's app), and two things follow:

  - *A label survives today's app's writes.* Today's app writes entries'
    files and never a label record. A revision it makes to a labelled
    entry, on the accepted branch or elsewhere, leaves the entry's label
    as it was. If it, or anyone, changes a label record, the rule above
    applies.
  - *A new entry of today's app gets a label by the same pass.* Until the
    owner has recorded that today's app is retired, the pass runs again on
    each new accepted revision of the store, and drafts a label, by the
    same two rules, for every entry that has neither an accepted label nor
    a waiting label draft. Such an entry is the owner's only until he
    accepts its label. An entry the new application writes carries its
    audience from its first write.
- **A publication is built for an audience, and holds nothing above it.**
  The publication of section 3.7 reaches every session it is compiled
  into and is served by a read-only tool in every mode, so it cannot hold
  an entry that some of those sessions may not read. Its builder lists
  with one audience and keeps only the entries at or below it. There is
  one publication for each audience that sessions are given, and a
  session receives the one for its own audience; a session with no
  audience set receives the public one. An entry for the owner only, or
  with no valid label, is in no publication.
- **The application's configuration names one backend at a time.**
- **One conformance suite** (slice 32) runs every backend operation, the
  revision, audience and request-ID rules, and an export and import,
  against every backend in CI. A backend that does not pass it is not
  offered.

| Backend | For | Against |
|---|---|---|
| **Markdown files in a Git repository (the default)** | Readable and editable by a person; history and review are Git's; acceptance is a reviewed merge; the knowledge store the owner keeps today is already in this form | Search is a full-text index rebuilt from the files; no semantic search without an added index |
| A single-file database with full-text search | Fast search on one machine; no server | History and review have to be built; not readable as files |
| A vector store | Semantic search over a large store | An embedding model to run and pay for; provenance and audience have to be carried beside the vectors |
| An outside memory service | Someone else runs it | Audience enforcement and provenance are only as good as the service's; credentials to keep |

**Prior art.** The owner's own management workspace already separates
curated knowledge from a memory layer whose backend is pluggable, with
Markdown files as the default and a full-text database, other agents'
memory systems and a vector store as the alternatives, and the curated
documents always kept as Markdown. This section takes that shape: the
interface is the contract, and the folder of files is one backend that
honours it.

### 3.11 The tools agents get

A tool's definition takes up context on every turn it is loaded, and a
model with many similar tools more often
[picks the wrong one](https://www.anthropic.com/engineering/advanced-tool-use).
The owner decided
these rules on 2026-12-26. They are a requirement on slice 15, which builds
the tool table, and on every slice that adds a tool to it. They cover
Mitzo's own tools, not the harness's shell and file tools.

1. **A name is an area and an action**, such as `work_search` or
   `work_update`, with no ID or hash in it. The name is all an agent sees of
   a tool that is not loaded, so it has to say what the tool is for. A name in
   another design takes this form in the table: the rooms design's
   `room.post` (`docs/rooms.md`, section 3.4) is `room_post`.
2. **Few tools, each built around a whole task**, not one for each call of
   the service behind it.
3. **A description starts with what the tool does and when to use it**, in
   a sentence or two. A rule the kernel already enforces (approval, mode,
   scope) is not repeated in it.
4. **About five tools are loaded up front**, and the agent finds the rest
   by search. Slice 15 marks each entry of the table with which it is, and
   turns loading on demand on, as set out below. Until then, and on a
   harness with no tool search, every tool is loaded, so none is out of
   reach.
5. **Results are short, and long output goes to a file** that the agent
   reads in parts. For something already stored, such as an artifact, that
   is the tool's own ranged read (section 3.6). For output stored nowhere,
   how a provider puts a file where the session can read it is not designed;
   the slice that first needs it settles it. Claude Code 2.1.322 saves a
   very long tool result to a file by itself and shows the model the start
   (seen against a stub). That is a safety net, not the design.
6. **The table is evaluated on real tasks**, by total tokens, tasks that
   succeed, and missed searches: a task that needed a tool the agent did not
   find.

**What CI checks.** Slice 15 adds one test over the whole table. It needs
no model, and fails if:

| Rule | The test fails when |
|---|---|
| 1 | A name is not `<area>_<action>` in lower-case letters and `_`, with its area and its action each on a short list kept beside the table |
| 3 | A description is empty or over 300 characters |
| 4 | An entry does not say whether it is loaded up front, or more than five in the whole table are. It counts the table, not a session's tools, which depend on the session's grant |
| 5 | An entry has no result limit in bytes, or one over 8,000 or over the kernel's configured result bound (kernel section 3.10); or its handler, given more than that to return, exceeds its limit with the line that says how to read the rest counted in, or leaves that line out |

The test also prints the table's size, loaded up front and in full, so that
a change to it shows in review. The numbers are this document's starting
points, not measurements. A pull request may change one if it says why.

**What a reviewer checks.** Rules 2 and 3 need judgement. A pull request
that adds a tool names the task it is for, and says why no existing tool
covers it.

**What needs a model.** Rule 6's evaluation runs before loading on demand is
switched on, and again when a change adds an area or changes what is loaded
up front. It is not in CI. Each run needs the owner's approval, naming the
model and the account.

**Turning loading on demand on.** Claude Code 2.1.322 searches for tools only
if its own `ToolSearch` tool is in the launch plan's tool list. Today's plan
leaves it out, so every Mitzo tool is loaded. Runs against a local stub, with
no model call, showed this:

- With today's list, no search is offered, and setting
  `ENABLE_TOOL_SEARCH=true` does not change that.
- With `ToolSearch` added, a request lists the other tools by name only, and
  a search adds the definition of what it found.
- A Mitzo tool marked `anthropic/alwaysLoad` in its `_meta` is loaded up
  front.
- The hook that gates each tool call runs for `ToolSearch` too.

Slice 15 turns it on, and no earlier change does, under these conditions:

- The relay lets a search's result through first.
- The marks of rule 4 and the kernel's tool table and gate land next. They
  switch nothing on, because the launch plan does not offer `ToolSearch` yet.
- The launch plan's tool list changes last, and that is the switch. It is in
  `crates/admission`, a protected path, so it goes in its own pull request,
  with nothing else in it, and waits for the owner's approval.
- Before that pull request merges, rule 6's evaluation has been run on its
  branch, which has all the parts. A smaller request is not enough evidence:
  a search costs one more request, and the agent may miss a tool.
- The manifest's digest changes, so admission is recorded again on the
  commit that switches it on, after line 2.5 of `mvp.md` has been recorded.

## 4. Surfaces

### 4.1 Navigation

Today's application's own navigation (the owner's decision, 2026-12-30: the
same interface as today, not a new one). On the phone the tabs are **Today**,
**Chats**, **Inbox** (Needs you, section 4.2), **Work** and **More**. Today
has the first of what needs the owner and the latest chats; its search, seats,
pins and briefing come with what answers them. **Pipelines**, **Accounts and
usage**, **Settings** and **Devices** open from More; a wide window's rail also
has Pipelines and Settings. A room, when rooms exist, is a row in Chats and not
a tab.

The options as they were weighed before that decision, which keeps the count
on its own tab and changes only the names and the order:

| Option | For | Against |
|---|---|---|
| **Four tabs, with Needs you first and carrying a count (recommended)** | One place that is always complete; the count is the reason to open the application | Four destinations |
| One home list with what needs the owner pinned above the chats | One tab fewer | The list of what needs him scrolls away under the chats; it stops being one place |

### 4.2 Needs you

One list of everything that is waiting on the owner. It is computed from
four sources, and each source reports its own health (rule 3). The only
thing stored for it is which finished items the owner has dismissed.

| Source | Items |
|---|---|
| The kernel's events | An approval waiting; an approval that expired unseen; an unknown outcome; a recovery hold; a session that could not be shown stopped; a session that cannot take a turn, with the reason; a spent budget or a refused credential; the daily cap reached; the store near its bound; a failed self-test. This is the kernel design note's own table of what needs the owner (section 3.12), row for row. |
| The application | A question an agent asked (section 4.3); a turn that ended in failure and that the owner has not dismissed; an input that could not be delivered; a session ready for a fresh context that the service may not restart (section 4.6) |
| The orchestrator | Its "needs the owner" items: a pipeline paused after repeated failure, a run that is waiting, a credential problem, a commit that asks for more authority, the orchestrator not running |
| Pull requests | Ready to merge; the gate red on a pull request one of the owner's sessions owns |

Every item has a type, where it came from (seat, then chat), a reason from a
closed list, how long it has waited, and the commands that resolve it. The
list has two groups: **blocking an agent** first, then **your decision,
nothing blocked**. Seats are filters across the top.

One session's proposal to open another needs no special item. Under the
kernel it is an operation waiting for approval, so it is already in the
first row.

### 4.3 Approvals and questions

Today's app uses one card with a two-minute timer for two different things:
permission for a tool call that is in flight, and a question that could wait
all day. They are separated here.

**An approval** belongs to an operation, and the kernel keeps it. The
application adds no timer and holds no pending card in memory.

- It appears in Needs you and in its chat, from the same event.
- **The whole call can be opened from the card**, at any size up to the
  kernel's call limit (256 KiB; kernel 3.8 and 3.12, revision 24). A long
  one may be folded, and the card says how long it is. If the application
  does not have all of it, or cannot show it, the card says so and offers
  Reject and not Approve.
- **Approve**, **Reject**, and where the operation is a shell command in
  Agent mode, **Switch this chat to Auto**: a mode change, after which the
  kernel revalidates the waiting approval under the new mode.
- For a Mitzo tool, **Allow this tool in this chat**: a change to the
  grant's named-tool overrides. The kernel refuses that for a tool marked as
  always asking, and the card does not offer it there.
- Answered on one device, it leaves the others on the next event. An answer
  that arrives too late gets the kernel's receipt saying so, and the card
  shows it.
- **Expired** means the kernel denied the operation when its time ran out.
  The item stays, marked "expired, not answered", with **Ask again** (which
  submits a standard turn asking the agent to repeat the request) and **Not
  needed**. Approving after expiry is not offered: the kernel has no such
  command in version 1.
- **A notification** goes to the phone when an approval starts waiting, and
  can be answered from there ("Answering from a notification", below).

| How long an approval waits | For | Against |
|---|---|---|
| Two minutes, as today | Nothing waits long | The cause of the phone study's first problem |
| Fifteen minutes | Covers a short absence | A card raised in the evening is dead by morning |
| **Twenty-four hours, set as the kernel's policy value (recommended)** | A card raised at night is live in the morning; a forgotten session still ends its wait | A turn can sit waiting for a day, and says so in the chat list. The kernel's admission would have to hold an approval for as long, so admitting a manifest takes a day (section 10). |
| No limit while the session is open | Never expires | A forgotten approval holds a turn for ever |

**What the kernel allows of this** (kernel 3.8 and 4.7.5, revision 22). The
configured value is for the tools of the manifest's table, native and
Mitzo, and is capped at the hold the manifest's admission showed to work:
150 seconds until a longer run is reviewed. **A network write is
different**: a push or a pull-request write waits only as long as the
manifest says, whatever is configured. That is at most nine minutes, because
the client waits inside a shell command that ends at ten, and is under the
same cap. The card shows the expiry the kernel recorded for its operation.

**Answering from a notification** (the owner, 2027-01-01: every kind of
approval can be approved and rejected, on the iPhone and on the Apple Watch).
The rules are `EV-notify` and `EV-summary` of the kernel note's revision 31,
which the owner accepted on 2027-01-01 and which `docs/kernel.md` has.
Approving a file whose contents are not shown is new in that revision.

The push that passes through Apple still carries no content. An extension of
the phone app, run by iOS before the notification is shown, fetches the
request from the gateway and puts it in the notification on the device.

| What there is to show | The notification shows | It offers |
|---|---|---|
| A request | All of it, in the app's own view, by scrolling or paging: the chat, the kind of action, every argument, every warning, each earlier operation that approving would release, and when it expires | Reject, Review, and Approve once the end has been on the screen |
| A file write or edit with long contents: over 50 lines or 4 KiB for the whole call | The same, but in place of the contents the whole path of every file, the sizes of what is put in and taken out, and that the contents are not shown | The same |
| A request that the app's own view does not show whole: it did not load, or the text is more than the device can hold | What iOS itself shows of it | Reject, Review; once the small Watch app is installed, Review |
| Nothing: the gateway could not be reached | The item's kind and its chat, as the push carries them | Review |

- **Approve** allows it once, **Reject** is the card's, and **Review** opens
  the item in the application. Allowing something for longer than once is not
  offered: it stays in the application.
- **Approve needs the whole request shown; Reject does not**, because a
  rejection lets nothing run. That is the card's rule too, above. So Reject
  and Review are the buttons registered with iOS, and Approve never is: only
  the app's own view adds it. With nothing fetched there is no approval to
  name, so there is no Reject either.
- **Nothing but the contents of a file is ever left out**: not a shell
  command, a target, a warning, the body of an API write, a message, or the
  instructions of a session to be opened. With the answer, the application
  records that contents were not shown.
- **A text too long to come with the notification.** The view fetches the rest
  with the reading secret, and there is no Approve until it has all of it.
  Apple advises against fetching there, so this is **to be tried** on the
  owner's iPhone.
- **The gateway writes the text, by fixed rules** over the operation's own
  fields; never a model, and never a description the session wrote. It holds
  all of the arguments first, and they match the recorded digest. Text from
  the session is set apart from the application's own lines, a line break
  cannot make it look like one of them, and a character that would hide or
  reorder text is shown as its code.
- **On a locked device.** An answer needs the device it is given on to be
  unlocked. Whether the request can be read before that is the device's own
  setting for previews. Where that is "when unlocked", no part of the request
  shows before the unlock. Where it is "always", the request can be read on
  the lock screen. The application says so where the owner turns this on. The
  Watch shows notifications only while it is unlocked on the wrist.
- **The phone holds two secrets of its own for this, and not its login.** It
  makes them, and registers only their digests, signed in. One can read a
  waiting approval and do nothing else; the app's two extensions have it. The
  other can approve once or reject a waiting approval and do nothing else;
  only the app has it. Both end with the device's login: when it expires, is
  signed out or is removed.
- **The unlock rule is iOS's own.** Both answers are marked as needing an
  unlocked device, and iOS asks for it before it gives the app the answer.
  The secrets are in the Keychain for this device only, and can be read from
  the first unlock after a restart. They cannot be held to "only while
  unlocked": an answer from the Watch runs on a phone that is locked.
- **An approval names the request and the digest of the text that was
  shown**, and the gateway refuses it if either differs. **A rejection names
  only the session, the operation and the approval**, so it can be given
  before the whole text has come, or where the gateway cannot show it. The
  gateway makes the command, and its ID from the approval and the answer, so
  the same answer delivered again has one effect and gets the first receipt.
- **What the gateway does not do yet.** Its first part (pull request 287) is
  stricter than this section, and nothing in it is unsafe. A second gateway
  change is part of slice 64 and adds: a rejection that names only the
  approval, where today every answer needs what comes with the last part of
  the text; the check of the arguments against their recorded digest, where
  today only the recorded digests are compared; and leaving out the contents
  of a long file, with the record that they were not shown. Until then, a
  request whose text did not all come, or that the gateway cannot show, offers
  Review only.
- **A view that gets a second notification while it is open offers no
  answer.** iOS can hand an open view another notification, and does not say
  which of the two a button is then for. The view says that another request
  has arrived, and asks the owner to close it and open the one to answer. On
  the iPhone only Review is left; on the Watch there is no button. Each answer
  button also names the request it was offered for, and the phone app sends
  nothing if that is not the notification's own request.
- **What became of an answer is said there.** One that worked takes the
  notification away. One that was too late, for a request that had changed,
  or from a device that must sign in again, is replaced by a notification
  that says so. So is one that could not be sent, "nothing was decided", and
  one whose reply was lost, "not known if your answer arrived". An answer is
  never kept and sent later.
- **On the Watch.** iOS sends a notification to the Watch when the phone is
  locked or its screen is off and the Watch is unlocked on the wrist, with
  the buttons the phone app registered: Reject and Review. Nothing can tell
  whether the system's view there cut the text, so Approve on the Watch takes **a
  small Watch app, which is a required part of this**, built after the iPhone
  part. Its own view of the notification offers Approve for every kind of
  approval, by the same rules as on the iPhone. It has no Review button,
  because Review there could only open the small Watch app, which shows no
  approvals: Review stays on the iPhone. The answer still runs on the iPhone,
  and the iPhone gives the view any text it lacks, so the Watch holds no login
  and no secret.
- **Reject in the system's view on the Watch is only for the time before that
  app.** The owner chose the app's own view as the one place to answer there.
  So once the small Watch app is installed, the phone app registers Review
  alone with iOS, and the app's own views, on the iPhone and on the Watch, add
  Reject themselves as they add Approve.
- **Not verified on the Watch**, and to be tried on the owner's devices: that
  it uses that view for a notification sent on by the iPhone, that the view
  gets the whole text, and what the unlock rule does there. **If one of them
  fails**, the Watch keeps Reject and Review, slice 64 is accepted for the
  iPhone alone, Approve on the Watch moves to slice 62, whose app has a login
  of its own, and the owner is told.

**A question** is a tool call that does not wait. The agent calls it, gets
"asked" at once and goes on or ends its turn. The question is an owned row:
it never expires, it sits in the second group of Needs you, and asking the
same question again replaces it in place. The owner's answer is the owner's
own input to that session: made on his device, and sent by the gateway as
soon as the session can take it. There is no blocking question in the
application at all. Agents are told to ask this way and not in the prose of
a reply, because prose cannot be listed.

### 4.4 Chats: the list

- **Grouped by who a chat answers to.** Chats that need the owner come
  first. Then one collapsed row for each seat, with its workers nested. Then
  the chats the owner started, by when he last wrote. A chat that another
  chat opened is nested under it; the kernel's log says which opened which.
  Closed chats sit behind "Show closed".
- **A row's state is the kernel's state**, in words: starting; working
  (with the tool that is running and for how long); waiting for you; idle;
  stopping; could not be shown stopped; closed; abandoned. "Waiting for
  you" is never folded into "working".
- **A chat always has a name.** In order: the name the owner gave it; the
  title of its work item; the first line of its first input. One function
  produces it on every surface. A model-written title is a later nicety
  (section 8), and nothing depends on it.

### 4.5 A chat

- **The transcript is the kernel's events for the session.** It opens at
  its end and pages backwards, using the gateway's index of where turns
  start. The kernel carries content inside an envelope marked display-only;
  the client renders it and reads nothing else from it.
- **Every input shows its origin**, from the kernel: the owner, another
  agent's session, or a named service. Nothing is prefixed to the text to
  say so.
- **The header** has the state, the mode (Ask, Agent, Auto, changeable at
  any time), the context in use, and Stop.
- **One rule for the owner's messages.** The gateway sends his next waiting
  message as soon as the session can take one: as a new turn if the session
  is idle, and as a steer if a turn is running, its harness can be steered
  and no earlier steer of that turn is pending (below). Otherwise the
  message waits at the gateway, in order, and says what it is waiting
  behind. So his first message during a turn is a steer, and a second one
  follows when the first has an outcome or the turn has ended.
- **His post in a room joins a running turn only in its own place.** A room
  has a main list and threads, and each turn of a member belongs to one of
  them (`docs/rooms.md`, section 3.8). The gateway steers a member with a
  post only when, besides the conditions above, it can show that the running
  turn belongs to the place he posted in: the same thread, or the main list
  for a post there. If the turn belongs to another place, or the gateway
  cannot tell, the post waits, and says so. A message he writes in the
  member's own chat is not a post: it may join any running turn, as in any
  chat.
- **One list for each session, and the first message that can go now goes.**
  The gateway keeps his waiting messages for a session in the order he sent
  them.
  - *No turn is running*: the first in the list goes, as a new turn.
  - *A turn is running*: the first that may join it goes, as a steer.
    Messages that may not join it keep their place in the list and are
    passed over. Being passed over changes nothing about a message: it may
    still join a later turn of its own place. While a steer is pending,
    nothing goes.
  - *A steer was not delivered*: that message has to go as a turn, so the
    later ones of its place wait behind it.

  In a chat every message may join the running turn, so the order is simply
  the order he sent them. In a room, the posts of one place never pass each
  other, and a post for the running turn's place may pass posts for other
  places. So "stop, wrong file" does not wait behind a question he asked in
  another thread.
- **Why only one steer at a time.** The kernel refuses a second steer while
  an earlier steer of the turn is pending: from its acceptance until it is
  read, discarded or found not delivered. So the gateway holds the second
  message and sends it when the first has an outcome or the turn ends. One
  steer left unread when a turn ends becomes the next turn.
- **A message is tried again only when the kernel is certain.** If the
  kernel records that a steer was not delivered, the gateway sends the same
  text as the next turn. If the kernel records it as discarded or as
  unknown, nothing is sent again by itself: the owner decides.
- **Every message shows what became of it**, in words, from the kernel's
  record:

  | The kernel says | The message says |
  |---|---|
  | (held by the gateway) | Waiting behind your earlier message, or behind the kernel's stated reason |
  | accepted | Sending |
  | written | Sent. The agent takes it at its next step. |
  | taken | Read during this turn |
  | became a turn | Read. It is now the next turn. |
  | not delivered | Not sent: the turn ended first. It goes as the next turn. |
  | discarded | Not read: the agent was restarted. **Send again.** |
  | delivery unknown | The kernel restarted while sending. **Send again**, or leave it. |

- **A message that is waiting says what it waits behind.** The chat shows
  the operation in flight: which tool or sub-agent, since when, and when the
  kernel last heard from it. A sub-agent that has run for twelve minutes is
  shown as running for twelve minutes, which is normal, and not as a stuck
  chat. The ways out are on the message: keep waiting, take the message back
  into the composer if it has not been sent, or stop the turn, which takes
  two taps because it discards work.
- **Offline is the device's outbox.** A message written with no connection
  is sent once when the connection returns.
- **Stop** cancels the turn and holds the session's inbox, so that a message
  from another agent or a service does not start it again behind the
  owner's back. A stop also keeps back the owner's own messages that were
  waiting for that session: they stay listed, unsent, until he sends or
  discards them. The hold is shown, and it lifts when the owner next
  writes or lifts it.
- **Stop works when services do not.** The gateway records the hold in its
  own store and passes it to services. In the ordinary case services
  confirm, and the gateway then sends the cancel or the restarts to the
  kernel. If services do not confirm within a short, configured time, the
  gateway sends them anyway, and the stop shows "stop incomplete: services
  have not confirmed the hold" until they do. Services hand nothing over
  until they have taken from the gateway everything it holds for them
  (section 3.4), so a stop made while services were down is in force
  before a stored attempt can leave. The same order applies to "Stop
  everything" and to "Stop all agents" (section 3.8).
- **A stop is one recorded request.** The device makes it whole: the hold
  and, for "Stop everything" or "Stop all agents", one restart command for
  each session. The gateway records the request and passes the hold to
  services. When services confirm, or the configured wait runs out, it
  forwards each restart and records each receipt. That is the one order
  for every stop. A
  restart can go unadmitted: the gateway may stop part-way, or the kernel
  may refuse the command, for example as stale because the session moved
  on, or because the session is still opening (section 10). That
  session is then shown as "stop incomplete". Its hold is in force, it is
  an item in the first group of Needs you, and the owner completes it from
  a device. The gateway does not send the remainder later by itself
  (rule 5), and services send no part of a stop.
- **A plain Stop is complete when the turn has ended and the hold is
  confirmed.** It cancels a turn and restarts nothing, so the instance
  stays open and the session is not quiesced; that is what "stop talking"
  means. It is complete when the kernel records the turn ended and
  services have confirmed the hold, and until both it says which is
  missing. What follows is for the stops that restart: "Stop everything"
  and "Stop all agents".
- **A stop that restarts is complete when the kernel shows it, whatever
  the commands answered.** For each session the stop's record keeps three
  things apart.
  - *The restart's answer*: admitted, no effect, refused, or none. A
    restart of a session that is already stopping, or has no instance, has
    no effect, and the kernel keeps no receipt for that. So a receipt
    cannot be what "complete" means; on "no effect" the gateway reads the
    session's current state.
  - *Commands still out*: any command that was handed over before the stop
    and has no answer (section 5.1), from either deliverer or from the
    service's fresh-context restart (section 4.6). It could still be
    admitted after the stop, until its fence has passed: for a turn or a
    restart, when the session is seen at another revision; for a steer,
    when its turn has ended or its instance is gone.
  - *Containment*: the kernel's record that the session is quiesced, or
    that it could not be shown stopped.

  A session is "stopping" until the kernel records it quiesced, which can
  wait on a turn that is still cancelling. It is "stopped" only from that
  record, with no command still out. A session that is quiesced while a
  turn or a restart that was handed over, and has no answer, still names
  its current revision is shown as "quiesced, stop unconfirmed": that
  command could still be admitted and reopen it. That lasts until its answer arrives or the
  session is seen at another revision. A steer cannot do this: its
  instance is gone, so it can only be refused. If the kernel records
  that it could
  not be shown stopped, the session says so and is the kernel's own item in
  Needs you, where retrying or abandoning is the owner's act. If a command
  that was out is admitted afterwards and starts a turn, the stop is
  incomplete again and says so. A stop is complete when every session in
  it is stopped, and the screen says how many are not.
- **What a stop's restart meets, by the session's state**, as the kernel
  design note has it:

  | The session is | The restart is | What the owner sees, and can do |
  |---|---|---|
  | Open | Admitted: the turn is cancelled and the instance ends within the cancel's deadline | Stopping, then stopped |
  | Opening | Refused as busy. The launch goes on, and a turn that was waiting would start. | Not stopped. Cancel the waiting turn and stop again once the session is open, or close it. |
  | Stopping | No effect, and no further command is needed | Stopping. It can still end as not shown stopped, so it is "stopped" only when the kernel records it quiesced. |
  | Quiesced: no instance | No effect | Stopped, read from the session's state |
  | Not shown stopped | Refused. Its processes may still be running. | Not stopped. Retry containment, or abandon. |
  | Any, with the store at its bound | Refused for capacity | Not stopped. Cancel the turn, which always succeeds, or revoke. |

  A restart that only stops names the instance it ends, in place of the
  session revision, so a busy session cannot outrun it.
  Nothing in the kernel stops a new input arriving between a stop and its
  answers. The application's holds do that: for input that is not the
  owner's, and for the owner's own waiting messages.
- **Stop is "stop talking", and says so.** Under the kernel an ordinary
  cancel leaves the instance open, and processes that an interrupted tool
  started may still be running. The stopped chat says that, and offers
  **Stop everything**: the same hold, then a restart of the instance, so
  that containment ends every process. The chat shows "stopping" until
  containment reports, and "could not be shown stopped" if it cannot. The
  session reopens when the owner next writes.
- **Files and changes** are shown as the session reported them, in its tool
  results. The application never reads a session's working copy from outside
  a sandbox, because the kernel design note forbids anything outside a
  sandbox running Git there (section 4.6 of the note). A file browser is not
  in this design.

### 4.6 Seats and workers

**The seat card** shows, once each: the seat's name, its context in use, and
counts of its workers by state: needs you, stopped (its last turn failed,
or its session could not be shown stopped), working, idle. Each count is a
filter. Below it are the workers, those that need the owner first, each
with its reason, its work item and its context in use.

All of it is read from the kernel's events and the work items. No agent
writes a status row, and there is no heartbeat.

**Opening a worker.** A seat's session calls the one tool that opens a
session. Under the kernel that tool always asks, in every mode, and its
arguments are exactly the new session's configuration. So the approval card
*is* the proposal: it shows the account, the model, the mode, the working
copy and the work item by name, with identifiers under "Details". One
approval opens one worker. In version 1 of the kernel this is a tap for each
worker, and that is accepted here; opening with no tap is delegation, which
the kernel defers.

**Fresh context, same seat.** When a seat's session nears its context limit,
the session writes its handover with a tool, and the session is restarted
with the kernel's fresh start kind: a new instance with no saved state,
seeded with the charter, the handover and the open items. The session, its
address, its inbox, its workers and its pull requests are unchanged, because
nothing pointed at a context window in the first place. A worker's fresh
context is the same restart.

The owner has decided who may send that restart. Besides his own command,
the application's service may send one restart, a fresh start with its own
seed, and nothing else of the kind. It may do so only for a session that
the kernel's configuration names for that service, and only when the
session has no turn running, cancelling or waiting, so that a service never
cancels anyone's turn. It never replaces a start kind or a seed the owner
has pending: there the kernel refuses it, and the service waits. The seed
is recorded under the service's origin, and the first prompt keeps its own.

**The service's restart respects a stop.** It is input that is not the
owner's, so it obeys the owner's holds exactly as an inbox row does
(section 5.1). It is stored as an attempt, a whole command naming the
session revision it expects, and it leaves only through the same hand-over
step: not while the channel to the gateway is down, only after everything
the gateway sent has been applied, and never for a held session. Once
handed over and unanswered, it is a command still out for any stop
(section 4.5). So a handover written just before the owner presses "Stop
everything" does not reopen the session: a restart stored before the stop
is refused at the hand-over, and one already handed over leaves the stop
"unconfirmed" until it is answered or its revision has passed. While a
session is held, its readiness for a fresh context is an item in Needs
you, as for a session that is not named, and the owner's own restart is
the way to it.

So there are two ways to a fresh context, and which one a session gets
depends on one fact: whether the kernel's configuration names it for the
service.

- **A session that is named: no tap.** The service sends the restart when
  the handover is written, no turn is running and the session is not held.
- **A session that is not named: the owner's own restart, one tap.** Its
  readiness is an item in the second group of Needs you, with the handover
  to read, and his tap sends his restart with the seed. This is every
  worker today, because a worker is opened at run time through an approval
  and nothing yet names it; and it is a seat too, until the way a seat's
  session comes to be named is specified (section 13).

No session is left without a way to a fresh context.

| Option | For | Against |
|---|---|---|
| **One session for a seat, with a fresh context when needed (recommended)** | Nothing to move, so nothing to lose in the move; one row in the list for a seat for ever | Needs the kernel's fresh start kind, which the first kernel build may leave out |
| A new chat for each term, as today | Works on a kernel that only resumes | Everything that pointed at the old chat has to be moved, which is most of what the existing rotation code does |

### 4.7 Work

The work items, as a tree of outcome, feature and slice, with search. An
item's page shows its brief, its criteria, its state, its artifacts, its
updates, and the chats working on it with their live state. From it the
owner edits, adds an update, changes state, opens an artifact, and opens a
session for a slice. Opening a session here is the owner's own command, so
it needs no approval.

### 4.8 Pipelines

As the orchestration proposal specifies in its section 7, and built once,
here: the list, the pipeline page (controls, account and model, budget and
usage, what it may do, history) and the run page. The gateway is a client of
the orchestrator. It reads run events from a cursor and sends the owner's
commands, and keeps no run state. The orchestrator's "needs the owner" items
appear in Needs you.

Until the orchestrator exists, the tab lists the background runs the kernel
has: sessions a service writes in and the owner does not
([mvp.md](mvp.md), line 6.1a, has the rule). They are not in the chat list.

This tab needs nothing from the kernel, so it can be the first part of the
new application that the owner uses. Where it is built first is a question
of order, raised by the orchestration proposal's author: its first pipeline
will run before the new application has any other use.

| Where the tab is built | For | Against |
|---|---|---|
| **Once, in the new application, as its first usable slice after the skeleton and sign-in (recommended)** | Built once; gives the new application a daily use before the kernel can carry a chat; none of the three slices waits for anything from the kernel build | The first pipeline has no screen until those three slices exist |
| In today's app first, and again here | A screen for the first pipeline at the earliest date | Built twice, and the first copy is thrown away |

The owner decided: built once, in the new application, and first.

If the first pipeline is ready before slices 1, 2 and 4 of section 9 are,
its runs are still recorded in the orchestrator's ledger and repeated
failure still pauses it. What is missing until then is the screen.

### 4.9 Accounts and models

One picker, used when opening a chat, configuring a seat and binding a
pipeline. It shows what the kernel reports and decides nothing itself.

The kernel design note has two harnesses in version 1, Claude Code and
Codex, and four kinds of model account: an API key and a personal account,
for each of two providers. The release gate stays Claude Code only; Codex
is admitted as a second manifest when its suites pass. The second
provider's personal account stays conditional until a route for it is
shown, and a cloud provider's account is deferred. Their design is the
harness and accounts proposal
(`docs/harnesses.md`, pull request 42), which is a proposal and has not
been reviewed. This section follows it and invents none of it: what is
below is what the application does with that proposal as its author
reported it, and where the proposal changes, this section changes with it.

- **One list, for chats and pipelines.** Every enrolled account, by name,
  with its kind and its state. A session's relay and a pipeline's model
  stage draw on the same list.
- **An account that cannot be used where the picker is open is shown,
  disabled, with the reason.** The valid combinations of harness, account
  kind and model come from the kernel's admitted manifest, not from a list
  in the application and not from a live call to a provider. A kind that
  is planned and not yet available is shown as such.
- **Nothing renews a model account in version 1.** An expired personal
  account is its own state with its own reason, and the picker says "sign
  in again" on that account.
- **Signing in a personal account works from the phone.** The application
  shows the steps of the kernel's enrolment (started; the link or code the
  owner needs; completed; failed, with a reason) and never holds the
  secret. *Not built: the kernel has no method for this yet. Until it has
  one, "sign in again" shows the steps to take at the Mac.*
- **An API key can be added anywhere, the phone included**, by the
  owner's decision (`docs/harnesses.md`, section 9, item 7). Revision 24
  of the kernel note has the call (kernel 4.3), and `docs/harnesses.md`,
  section 5.8, says what the application does: the key goes straight to
  the custodian, and the application never stores it, logs it or shows it
  back. The accounts page has the form. **Replacing and removing a key
  from any device** has its rules in revision 26 (kernel 4.3), and the same
  section 5.8 says what the application shows: a confirm button, the chats
  that use the key, and a notice on every other signed-in device that
  cannot be switched off. The kernel's side is built and the application's
  is not; until it is, both are done at the machine.
  **An account whose saved file is damaged** is shown as that on every
  device, and can be removed from any of them, unless it can still be read
  that it is a subscription: that one is removed at the machine (revision
  27; the same section 5.8). That is not built.
- **For a chat, the harness, the account and the model are chosen when it
  is opened.** Version 1 of the kernel does not change the model
  mid-session.
- **"Continue on another account" stays in the same chat.** A restart may
  name another account that the session's manifest allows. The new instance
  starts with a fresh context, seeded as section 4.6 seeds one, and the
  launch record names the account. Resuming the harness's saved state under
  another account is offered only if the manifest says it can be.
- **What a harness cannot do, the client does not offer.** A session
  carries its harness's capabilities from a closed list: steering, native
  resume, sub-agents, in-band tools, reporting usage, reporting compaction,
  and whether an interrupt ends a tool that is already running. The client
  disables a control whose capability is absent and says why. A chat on a
  harness that cannot steer holds the owner's message for the next turn,
  by the one rule of section 4.5. Changing mode and starting a fresh
  context are the kernel's own and are never disabled for a harness.
- **Two costs of the second harness that the owner will meet on the
  phone**, as the harness proposal states them. Codex reads files through
  its shell, so every read asks, in Ask and in Agent. And stopping a Codex
  command that is running ends the instance and leaves that command's
  outcome unknown, so Stop there costs one acknowledgement before the
  next turn. The chat says both where they apply: on the approval card,
  and on Stop.
- **Usage** is the kernel's own count, read from its current state: the
  day's requests and the daily cap, which the owner sets, changes or removes
  here, and each open session's requests against its budget. A new chat is
  offered a budget of 1,000 requests (the owner's decision, 2026-12-30). The
  owner can choose another number when the chat is opened, and change it at
  any time after: here before it is spent, or in Needs you once it is. A
  new chat's settings show the day's count and cap beside the budget. There
  is no number for each account, because the kernel counts for each session
  and for the day only (note section 4.3), and a sum made here could differ
  from what it enforces. A spent budget or a refused credential is an item
  in Needs you with its reason, not a "model error". A refused credential's
  item names the account and offers both ways on: sign in again, or continue
  on another account.

**Parity needs more than version 1 of the kernel carries.** The owner
decided on 2026-12-14 (section 12.2) that the switch of section 8.4
includes today's other engines: a hosted sandbox backend, and agent loops
that call other providers' interfaces directly, OpenAI's especially. It
also includes every kind of account. None of this changes the kernel's
version 1 scope or its release gate. An adapter for Google's Gemini
interactive interface comes later. These add rows that must be covered
before the switch.

Enrolling a credential is the owner-facing side of the enrolment interface
that the orchestration proposal specifies once for pipelines and sessions
alike.

### 4.10 The web

The same client in a wider layout: the list, the open chat and a side panel
(an approval, a work item, a seat) at once, with keyboard shortcuts. Nothing
exists only on the web.

| Client | For | Against |
|---|---|---|
| **One web client for phone and desktop, inside a thin native shell on the phone for notifications and biometric sign-in (recommended)** | One codebase; the client is served by the gateway, so it never lags behind it | The shell is still a native build to maintain |
| A native phone application and a separate web client | The best feel on the phone | Two clients, and a phone build that updates later than the server, which is what the existing compatibility layer exists for |

### 4.11 The phone study's five problems

| Problem in today's app | What removes it here | Rests on |
|---|---|---|
| Approvals expire after two minutes and vanish; the worker stalls unseen | An approval is the kernel's and lasts as long as policy and the manifest's admitted hold allow: a day is the aim for a tool's approval, and a network write's is at most nine minutes. When it expires it stays listed with "Ask again" (4.3) | Durable approvals; expiry as a policy value; expired ones still listable |
| A stuck delivery shows no cause and no way out | Every message is in one named state, a waiting one shows the operation it waits behind, and it can be taken back or the turn stopped (4.5) | The steer outcomes; operation events; one order of inputs for each session |
| Needs you is incomplete | One list from four sources, each of which says when it could not be read; questions are a tool, not prose (4.2, 4.3) | The kernel's table of what needs the owner |
| A worker's status is hidden, and "waiting for you" looks busy | The seat card counts workers by the kernel's state; nothing is folded (4.6) | Session, turn and usage events |
| The chat list is overloaded, with untitled rows | Grouped by who a chat answers to; a name is computed, never missing (4.4) | Each open records what it was opened for |

### 4.12 Zero to hero: a new person's first hour

The owner asked for an onboarding path for new people: from a first
install, through accounts and credentials and a first chat, to seats,
rooms and work items, with each step's empty and failure states designed.
Version 1 of the kernel has one fixed owner per installation, so a new
person is the owner of a new installation. Nobody joins someone else's.

**Three rules for every step.**

- **Progress is derived, not stored.** Each step is done when the state it
  needs exists: an enrolled account, an open session, a seat. The
  checklist reads that state from the kernel, the work items and the
  application's stores. There is no onboarding table and no "completed"
  flag to drift from the truth (rule 1). A step that becomes false again,
  such as an account that expires, shows as not done again.
- **Every empty screen says what goes there and offers the one action that
  fills it.** An empty screen is never blank and never an error.
- **Every failure names the piece that failed and the next safe action**,
  in words, with the detail under "Details". A failure in one step does
  not hide the steps that do not depend on it.

| Step | What the person does | When it is empty | When it fails | Done when |
|---|---|---|---|---|
| **0. Install** | Runs one installer on a Mac. It installs the kernel, the gateway, services and PostgreSQL as supervised services, and creates an empty knowledge store in the default backend (section 3.10), whose first publication is verified and empty. A readiness page on the machine lists each piece with its health. | — | Each piece is its own row, with its own reason: an unsupported system; PostgreSQL not starting, with its log; the keychain refusing a credential, naming which; the disk below the kernel's bound. A harness whose manifest is not admitted is shown as not admitted, with the suite that failed, and the other harness can still be used. | Every row is healthy, or a harness is explicitly not admitted |
| **1. The phone** | Signs the phone in with a code shown on the machine (section 3.8). The readiness page now opens on the phone. | — | The code has expired: show a new one. The phone cannot reach the gateway: says so, and that it is the network and not a login. | A signed-in device |
| **2. Accounts and credentials** | Enrols at least one model account: an API key, added on the phone or at the machine, or a personal account signed in from the phone (section 4.9; signing in from the phone is not built). Optionally connects outside services, each of which says what it enables: the read-only credential for the pull-request watch, and the agents' own principal for the network relay. | The Chats tab says that a chat needs a model account, with the button that adds one. The picker shows every kind, with the planned ones disabled and marked as planned. | The provider refuses the key, with its reason. A sign-in was abandoned or expired: start again. An account kind that no admitted manifest accepts is enrolled but shown as not usable, and why. | An enrolled account that an admitted manifest accepts |
| **3. A first chat** | Opens a chat: harness, account, model and mode, with Ask offered first, and an optional working copy. Sends a first message, and meets a first approval card, which says once what an approval is. | The chat list says what a chat is and offers "New chat". | The kernel refuses the open, with its reason. A turn ends with a spent budget or a refused credential, each an item in Needs you with its reason (section 4.2). | A session that has completed a turn |
| **4. Seats** | Makes a first seat from a charter template, and lets it open a first worker through its approval card (section 4.6). | The seats view says what a seat is (a lasting role with a charter and an address), with "New seat". | A seat without a charter cannot be made, and says so. A worker's open is refused, with the kernel's reason, on the card. | A seat with a session, and a worker it opened |
| **5. Rooms** | Makes a first room, adds two members, mentions one, and meets the room's stop and turn budget (section 5.4 and the rooms design). | A room with no members says to add one; a room with members and no messages says to mention one, and that a message with no mention costs nothing. | A member's session cannot be opened, with the reason. The room is held by its budget or its stop, and says which, with the tap that continues. | A room in which an agent has posted |
| **6. Work items** | Makes a first work item in the Work tab and links a chat to it. | The Work tab says what a work item is, with "New item". | The work-item service cannot be reached: the tab says it is unavailable and why, and never shows an empty list in its place (rule 3). | A work item with a linked chat |

**The hero's test** is the cycle of the rooms design: a plan, a review by
another engine, the owner's Go, an implementation, a code review and a
pull request, in one room. The last step of the checklist links to it.

The steps are shown in this order, and each can be skipped and returned
to. Steps 4 to 6 need step 3, and nothing else.

## 5. What is a feature of the application, and what is not

### 5.1 The session inbox

Today's app has a separate path, with its own rules for whether the
recipient is "live", for each of: a message from another agent, a timer, a
scheduled prompt, a pull-request wake, a seat check-in and a queued message.
A five-second tick drives several of them.

Here there is one queue. **An inbox row is one input for one existing
session, delivered once.** It has a recipient (a session, or a seat's
address, which resolves to the seat's session), a text, what it is from, an
optional single time before which it is not delivered, whether it may be
steered into a running turn, and a state: pending, delivered, refused with
the kernel's reason, or cancelled.

The inbox holds input that is **not the owner's**, and the services process
delivers it. The owner's own waiting messages have the same shape and obey
the same rules, and the gateway delivers them, because only the gateway
holds his credential (rule 5). Section 4.5 says in what order, and which
running turn his post in a room may join.

Rows come from five places: the application's own tools (a message between
agents, a wake an agent sets), the pull-request watch, rooms, the
orchestrator, whose pipelines can end by waking a session, and the flow
runner, which hands each role's turn of a flow to that role's session
(`docs/flows.md`, section 6.3). However a row arrives, it is handed over
the same way:

- **By key, and in a group.** The creator gives the hand-over a key of its
  own (a pipeline uses its run and stage, a flow its execution ID) and a
  group it chose, such as a pipeline, a flow run or a room. A hand-over repeated with the same key returns the
  same row, also after either side has restarted. It never makes a second
  row.
- **Accepted durably, or refused with a reason.** The answer comes only
  once the row is stored. If the inbox will not take it, for example
  because the session is closed or does not exist, it says why, and the
  creator decides what that means. A pipeline's stage fails.
- **A limit, if the creator asks for one.** A hand-over can say: at most so
  many undelivered rows for this group and this session. The inbox applies
  it in the same write that stores the row, and refuses over the limit
  with that reason. A row whose delivery is unknown counts as undelivered
  until it is settled. A pipeline asks for a limit of one, so its wakes do
  not pile up behind a session the owner has stopped.
- **Conditions, for a creator outside the services process.** A creator
  inside services can attach a check that the inbox asks before every
  attempt (below). A creator outside it, such as the orchestrator, cannot
  be called inside the inbox's one write. It declares conditions, and the
  inbox evaluates them itself: when it accepts the row, where a condition
  not met refuses the row with a reason; and again before every attempt,
  where a condition not met holds the row, shown with that reason, until it
  is met or the row is withdrawn. A pipeline's conditions are that its
  group's generation is current, its key is not cancelled and its limit
  holds. The inbox evaluates each from current state every time, and never
  from a value remembered from an earlier check.
- **What a woken session may spend is the session's own budget.** Every
  session has a request budget. It is always a number, the owner set it
  when he opened the session, and he can change it. So the inbox tests
  nothing about it: a wake for a session whose budget is spent is refused
  by the kernel, and the row shows that reason. Section 12.1 says what
  that budget is not.
- **After that it is the inbox's.** The creator does not wait for the
  session and owns nothing in it: it cannot cancel a turn, stop the
  session or answer an approval.
- **What the creator can still do.** Read by key: the answer says whether
  there is a row for that key at all, and if so its state. A creator that
  lost the answer to a hand-over uses this to learn whether the row exists
  without creating it. List its own undelivered rows by group.
- **Cancel a key.** The cancel is recorded whether or not a row exists for
  that key, and a hand-over that arrives afterwards for a cancelled key is
  refused and stores nothing. The answer is one of three: *prevented* (no
  row for this key was or will be delivered); *already delivered* (with
  the turn or steer it produced); or *delivery unknown* (an attempt was
  handed over and has no answer). A cancel repeated for the same key
  returns the same answer.
- **Remove a group.** A group has a generation, which a creator learns
  when the group is first made and names in every hand-over. Removing the
  group advances it, and a hand-over that names an older generation is
  refused. So nothing handed over late on behalf of a removed pipeline can
  make a row. The answer lists what became of each of the group's rows, in
  the same three words, and a removal repeated returns the same answer.
- **Unknown stays visible.** A row whose delivery is unknown is shown as
  unresolved until its answer arrives or its fence has passed, which is
  the settlement described below. A creator that was
  told "delivery unknown" reads the row again to learn how it ended.
- **One order.** Accepting a row, cancelling a key, advancing a group's
  generation and handing an attempt over are all writes in the services'
  store. Each sees every one before it, so a cancel and a hand-over for
  the same key cannot both succeed.

- **Delivery is the kernel's.** A row is delivered with `turn.submit`, or
  with `turn.steer` if the session is running, the row allows it and no
  earlier steer in that turn is pending (section 4.5). A row
  from an agent names the tool operation that created it, and the kernel
  sets the origin to that agent's session. Any other row carries the name
  of the service that delivered it, which is the kernel's to set from the
  caller. Which pipeline, pull request or room a row came from is on the
  row, and the chat shows it beside the kernel's origin. The application
  writes no provenance into the text.
- **Delivery is driven by events, not a tick.** A row is tried when it is
  created, when its time arrives, and when the kernel reports that the
  recipient's turn ended or its session changed state. While nothing
  changes, the services process makes no call to the kernel.
- **An event is a reason to try, not proof that the session is free.** When
  a turn ends with one steer left unread, the kernel starts the next turn
  in the same step. So the deliverer reads the session's current state,
  expects that the kernel may still answer busy, and waits for the next
  event.
- **A check before every attempt.** The module that created a row may
  attach a check to it. Before the inbox stores any attempt for the row, a
  retry included, it asks that check, which answers go, wait or drop. The
  answer and the stored command are written in one step in the services'
  store, so no attempt exists without a "go" that was current when the
  attempt was made. A row with no check is always "go". The creator can ask
  the inbox to try a row again when its own state changes. This is how a
  rule is applied at the moment of delivery and not at the moment a row was
  written: a room's rules, and anything else that can change while a row
  waits.
- **Once, by attempt.** An ID alone does not make a retry safe: the kernel
  returns the original receipt only for the same command, which includes
  the session revision it expects. So each attempt is a whole command with
  its own ID, made from the row's ID and an attempt number, and it is
  stored before it is sent. After a definitive refusal, such as busy or
  stale, the next attempt is a new command with a new number. The row
  records the turn or steer that the admitted attempt produced. The
  gateway's held messages follow the same rule. A turn names the session
  revision it expects, and a steer names its turn and its instance,
  whoever sends them. The inbox learns those from state events: the
  kernel's own for the sessions its service serves, and for every other
  session the ones the gateway forwards (section 3.4). The settlement
  of a lost answer, below, rests on the revision the command names: a
  command that named none could be admitted whenever it was repeated.
- **An attempt has three recorded moments, and the creator can tell them
  apart.** *Stored*: the command exists and has not left. *Handed over*:
  the inbox records this before it gives the command to its connection to
  the kernel, so from here the command may have arrived. *Answered*: the
  kernel's receipt or refusal is recorded. The creator's check is told
  which case it is being asked about: a new attempt, or the recovery of an
  attempt that already exists.
- **Handing over is a step of its own, and it checks again.** The step
  that records "handed over" does not run while the channel to the
  gateway is down, and first applies everything the gateway has sent,
  holds included (section 3.4). It then reads the row again, asks the
  creator's check or evaluates its conditions again, and refuses if the
  row is held, or was withdrawn, cancelled or dropped.
  Withdrawing a stored attempt and handing one over are both writes in the
  services' store, so one comes first and the other sees it. Without this,
  a command stored before a stop could be sent after it, and reopen a
  session the owner had just stopped.
- **Recovery depends on which moment was reached.** An attempt that was
  stored and never handed over certainly did not leave: on "drop" it is
  cancelled, and nothing is unknown. An attempt whose hand-over was
  recorded and has no answer may have arrived, even if the write itself
  never happened. The inbox asks the check again. On "go" it repeats
  exactly the stored command, which returns the original receipt if the
  kernel had admitted it. On "drop" it sends nothing, and the row says
  "delivery unknown". That ends in exactly two ways: the answer arrives; or
  the fence the command names is seen to have passed, after which
  repeating the stored command can only return its original receipt or be
  refused. The fence is not the same for the two kinds of command. A turn
  names the session revision, so its fence has passed when the session is
  seen at another revision. A steer names its turn and its instance, so
  its fence has passed when that turn is seen to have ended or that
  instance to be gone. The session revision settles nothing for a steer: a
  steer could still be admitted into its turn whatever the revision says.
  A mode change settles nothing for either kind. Under revision 20 of the
  kernel design note (section 2), a change of mode, grant or named-tool
  overrides makes a new policy revision and leaves the session revision
  where it was; the session revision moves only when the session's state
  or instance changes or a turn starts or ends. There is a quicker
  way where the inbox can see it: every event that a command's step wrote
  carries that command's ID, so a turn or a steer that the attempt
  produced names the attempt.
- **The kernel's states replace "live".** A session that has no running
  instance takes a submit and starts one, under its own grant. A closed
  session refuses, and the sender is told. A session the owner stopped holds
  its inbox until he lifts the hold (section 4.5). The holds are the
  gateway's to keep; services act on the set the gateway last sent them.
- **Rows are visible, and can be taken back.** A chat shows what is waiting
  for it. The owner can cancel a row: the gateway asks services to (section
  3.4). Whoever created a row can cancel its key before it is delivered.
- **Delivered is not applied.** The sender learns that its message was
  recorded and written. Nothing claims the recipient acted on it.

### 5.2 Wakes, flows and pipelines: one line

The orchestration proposal, the flows design (`docs/flows.md`, section 2)
and this document state the same test, in the same words: if it targets
exactly one existing session, delivers exactly one turn and repeats on no
schedule, it is a wake; if it is a sequence of agent turns, by named roles
in sessions the owner opened, for one work item, that never recurs and runs
no programs, it is a flow; anything else is a pipeline. A wake never gains
a stage or a schedule, a flow never gains a schedule, and anything recurring
is a pipeline, so there is one scheduler. The owner decided that flows are
this third thing, not a kind of pipeline (`docs/flows.md`, decision F5).

A wake is an inbox row, and its optional time is a single due time. If it
ever needs to repeat, it is no longer a wake. A flow belongs to the flow
runner, a named service in the services process (`docs/flows.md`, section
6): nothing but the owner starts one, it runs no program or brokered model
call, and it waits for each role's turn to end before it goes on. A
pipeline belongs to the orchestrator: anything recurring, anything else
with more than one stage, anything that runs a program or a brokered model
call. A pipeline's agent stage produces a wake and hands it to the same
inbox, and the flow runner hands each role's turn to that inbox too, so
there is one deliverer. Neither the orchestrator nor the flow runner
submits a turn itself: two deliverers would each need the rules of section
5.1, and would race on them.

So "wake me at three", set by an agent, is a wake, and so is a pull-request
event for the session that owns the pull request. "Plan, implement and
review this work item, then hand it to the merge queue", started by the
owner, is a flow. "Every weekday at seven, ask the seat for the morning
brief" is a pipeline, and so is "every Monday, update dependencies on each
repository": recurring work that would start flows is not a flow, and at
most a pipeline wakes a session to suggest one, which the owner starts. The
application has no scheduler.

**Seats drop their check-in on a clock.** The owner decided it. Today's
seats are woken by a timer to look for changes, and most of those turns find
none. Here a seat is woken by a message, a pull-request event or a worker's
turn ending in failure. If a recurring check is ever wanted again, it is a
pipeline, as the orchestration proposal has it.

### 5.3 Placement

| Thing | Where it lives | What it is here | What is deleted |
|---|---|---|---|
| **Seat** | Application, owned | A name, an address, a charter, a scope and one session | A chat for each term; successor rows and lineage; moving timers, messages and pull-request ownership between chats; the guard against two successors |
| **Chief of Staff** | Application | A seat whose charter is coordination. Not a type. | Anything that treats it as a separate kind |
| **Worker** | Kernel session; the link to its seat is in the kernel's log | A session that a seat's session opened, with a work item | The workers ledger that agents update by hand; the separate receipt states for starting a worker; the shared task grant (each worker has its own grant until the kernel has delegation) |
| **Worker status** | Kernel events | A view | A status heartbeat written by a model |
| **Messages between agents** | Application: a tool, and the inbox | A tool call whose result is "recorded" or "written" | The live-recipient rules; lookups by request ID after uncertainty; the provenance paragraph |
| **Timers set by an agent** | Application: the inbox | A wake with a time | The timer service and its tick |
| **Recurring schedules** | Orchestrator | A pipeline | The application's reserved task scheduler |
| **Seat check-ins on a clock** | Nowhere | A seat is woken by a message, a pull-request event or a worker's turn ending in failure | The check-in timer, and the model turns spent finding that nothing changed |
| **Pull-request watch** | Application: services | One reader of GitHub for each repository that the working copy of a session that is not closed names. It reads with a read-only credential of its own, never the owner's login. A change becomes a wake for the session that owns the pull request, and an item in Needs you when it is the owner's move. | Watching by approval card for each repository; a wake path of its own; a poll for each chat |
| **Merge queue** | Application | The seat's merge-queue ledger, as a view: pull-request state from the watch, joined when read to the owner's notes on order | The copying of pull-request state into a second store |
| **The merge itself** | The owner, through the gateway | The owner's own act, made on a signed-in device and sent by the gateway with his own GitHub login, which only the gateway holds. Offered only when the gate is green on the exact head. | Any path by which an agent, or the services process, merges as the owner |
| **Decisions and incidents ledgers** | Work-item service | The seat's two record ledgers, kept as updates on the seat's own work item, so each entry has a revision and outlives a context | A separate store for them |
| **Questions to the owner** | Application, owned | Section 4.3 | The blocking question card and its timer |
| **Approvals, modes, grants, budgets** | Kernel | Shown and commanded | Every application-side copy |
| **Containment, working copies, credentials** | Kernel | One working copy that belongs to the session, made before it opens | Reading shell commands for paths; the second execution lane; handing the owner's GitHub token to a session |
| **Notifications** | Application: gateway | Sent when the Needs-you list gains a blocking item | Nothing |
| **Pipelines** | Orchestrator | A tab (section 4.8) | Nothing |
| **Rooms** | Application module; separate design | Section 5.4 | The existing gateway, custodian and attempt registry built for it |

The owner requires that the seats and their ledgers work in the new
application before he switches to it (section 8.4). A seat has five ledgers
today, and all five are here: what needs the owner, the workers and the
merge queue as views; decisions and incidents as records. What goes is the
writing of a view's rows by hand.

A seat has one work item of its own, and its record ledgers are updates on
that item. Today's app already keeps such an item for each seat; the
migration carries it, and a seat made in the new application gets one when
it is made. Today's decisions and incidents are not work items: they are
rows in the seats' own ledgers. Slice 31 converts them.

### 5.4 Rooms

Rooms are group chats in which mentioning an agent routes work to it, with
shared objects and artifacts, built new on the kernel. They are designed by
a separate session, and this document designs none of it. The two designs
state the same boundary:

- **Rooms is a module of the application's server and a view in its
  client.** It is not a separate service, adds no kernel method and holds no
  credential. It has its own tables outside the kernel's log, its own tools served as one tool
  provider, and its own routing of a mention to one turn.
- **The application gives rooms five things:** submitting a turn to a
  member's session with the right origin (the owner's when he mentions,
  through the gateway; an agent's when it mentions, by naming the room
  tool's operation); session, turn and operation state for member sessions,
  without content, which reaches services as the gateway forwards it
  (section 3.4); opening a member's session on the
  owner's own command, with the room's tools named in the grant; a place in
  Needs you for a room's own stop card, and the kernel's approval cards
  shown inline in the room; and artifact references that resolve to an exact
  revision and hash.
- **A room member is an ordinary session.** It appears in Chats like any
  other, and stopping or closing it from its own view is allowed.

With two processes (section 3.4), the room's tools and routing run in
services, and its tables are in the services' store. An agent's mention is
an inbox row, and the room's rules are that row's check (section 5.1).

The owner's own post has one identity. The device gives it one identifier.
The gateway stores the post, with its text, the members it mentions and the
thread it is in, before it sends anything. For a post in a thread it first
checks, in the room's record, that the thread's first message is a message
of that room and is in no thread itself, and refuses the post if it is not.
Two effects follow, each repeated until it is answered: services record the
post once for that identifier, over the channel; and each mentioned member
is sent the message by the owner's message path of section 4.5. The room
shows each member's outcome from the kernel's records, and a post that
reached one of two members says so.

**The identifier of each member's message is made from the post's, in a form
the gateway accepts for nothing else.** The kernel puts the identifier of
the command on the first event of the turn it causes. That event is the
turn's start or, when the session has to reopen first, the record that the
turn waits; the start that follows then carries the turn's ID and no command.
A turn that a steer became has the steer's ID, and the steer's own event
carries the command. Services work out from these which place of the room the
turn belongs to (the rooms design, section 3.8). So they can tell a post they
have not recorded yet from a message in the member's own chat.

The gateway works out a running turn's place the same way: from the messages
it sent itself, and, for a turn that an agent's mention started, from the
inbox's attempts and the room's record in the services' store. It uses that
answer only to choose between sending his post now and keeping it back.
Nothing it reads there becomes a command or changes his text, so a wrong row
could misplace or delay a post and do no more. If it cannot read the store,
it cannot show the place, and the post waits.

A room's stop is a stop as section 4.5 defines it: one recorded request
from a device, with "stop incomplete" shown for any member whose restart
was not admitted.

## 6. Side by side with today's app

- **Nothing is shared but work items and the knowledge publication.** No
  session, history, login or notification crosses.
- **Both write work items, through the service, with revision checks.**
- **Each application watches the pull requests of its own sessions.**
- **There are two Needs-you lists while both run.** That is a real cost. It
  is kept small by moving whole kinds of work at a time (section 8), so that
  a kind of work is answered in one place.
- **History stays where it was made.** Old chats stay readable in today's
  app. Nothing is imported.

## 7. What is not carried over

### 7.1 Not carried over

The survival map sorts today's server into what the kernel replaces, what is
a workaround for a missing lower layer, what waits for a second harness, and
what is application code. The first two are about a fifth of the server and
are not rebuilt in any form. The audit names the root causes; each row below
is one of their consequences.

| Not carried over | Why it existed | What stands in its place |
|---|---|---|
| The pause-and-resume protocol for deploying | A deploy stopped every chat | Sessions live in the kernel; restarting the application stops none |
| Binding a running agent to the login that started it | Authority was the login | A grant is not a login (3.8) |
| The two-minute card timer, cards held in memory, and the instructions that teach agents what to do when a card expires | One card did two jobs | Kernel approvals, and questions (4.3) |
| Per-event acknowledgements, snapshot offers and confirmations, periodic resynchronisation, connection probes, the catalogue of reset reasons | Machinery around a log that was already ordered | A cursor (rule 2) |
| Two transports side by side | A migration | One (3.3) |
| "Uncertain" command states, withdrawals, "review delivery" | No single durable operation layer | The kernel's receipts; an unknown outcome is shown once, as an operation state |
| Route names in client messages | Six runtime routes with no shared interface | One kernel |
| "Recipient not live", and a dozen ways to admit a prompt | A session was a process handle in the server's memory | The session inbox (5.1) |
| Request-ID lookups that agents are told to perform after uncertainty | No idempotent layer | The operation ID |
| The text wrapper that says who a message is from | Input had no origin | The kernel's origin |
| Reading shell commands to find paths | Containment by text | The kernel's profile |
| The second execution lane, with its authorise, run, commit and read operations | Native shell could not be trusted with a grant | Native shell inside the session; publishing through the kernel's relay when that exists |
| Thirteen grant tables | No single grant | One grant for each session, and its named-tool overrides |
| Handing the owner's GitHub token to a session; the quota shim; the second publishing route | No credential boundary | The relay, and the agents' own GitHub principal |
| Seven ways to give a session a repository, and the stack that prepares host repositories | Working copies shared Git storage | One working copy that belongs to the session |
| Three bridges for the work-item tools, and two overlapping read tools | Routes | One provider (3.6) |
| The general store for oversized tool results | Results had no bound | Ranged reads by the tool that needs them |
| A new chat for each seat term, and everything that moves between them | An agent's identity was its chat | Fresh context in the same session (4.6) |
| The workers and merge-queue ledgers | No events to read | Views (5.3) |
| Check-in timers and the five-second tick | No subscription | Events |
| The file browser and diff views that read a session's repository from the host | The server could read every working copy | Not in this design (4.5) |
| The hand-kept list of reviewed source paths | A runtime identity built from a committed list | Not rebuilt; if the control is still wanted, a digest of the release |
| Importing or continuing an existing chat | Chats lived in one application | Not planned, by the owner's decision |
| The runtimes for other harnesses and backends | They are how today's app runs those chats | They stay in today's app until the kernel has a second harness (section 8) |

### 7.2 Kept, and copied in deliberately

These are right in today's app and are not to be "fixed": the seat as
lasting configuration with a charter and an address; the work items, with
revisions as preconditions; the question to the owner as a durable,
non-blocking thing; credentials for outside services kept on the server side
of a relay; "delivered is not applied"; "nothing is re-run automatically"; a
message between agents grants no authority; the device's outbox; and the
discipline that the client reaches the server through one package and
nowhere else. And the frontend itself: the client is a port of today's,
with its design language kept and its data layer rebuilt (section 3.9).

## 8. The prototype, the order of flows, and the switch

### 8.1 What the kernel build allows, and when

The kernel design note sets its own gate: no release carries real sessions
until its launch manifest has passed every admission suite, and the suite
for network work from inside a session is not designed in full. **The
owner has decided one exception, for his own chats.** A prototype may carry
his own sessions before that gate, on three conditions: its manifest has
passed every admission suite but the network one; its sessions have no
network but the model relay; and it is marked a prototype, so that no
release is tied to it. The gate itself does not move. Until the suites are
protected as he has also decided, "passed" means evidence from development
tests, and that is what he accepts. So:

- **Pipelines and work items need no kernel.** They can be used as soon as
  they are built.
- **Chats need the kernel's core, its event interface and its model relay,
  and a prototype manifest that has passed every suite but the network
  one.** Such a chat can read, think, edit and commit in its own working
  copy, and cannot fetch, push or install. The application's own tools
  still act through their providers, as in any session.
- **Daily coding, with pull requests, needs the kernel's network relay and
  the agents' own GitHub principal.**
- **Chats on another harness, and review by another model family, need a
  second harness in the kernel.** The note has one in version 1, Codex,
  admitted as a second manifest when its suites pass.

**So the kernel sets the earliest date for the last two lines above, and
the checklist of section 8.4 sets the switch.** The application can be
ready early in parts; the owner switches only when it does what today's
app does.

### 8.2 The prototype

[The milestones document](mvp.md) turns this prototype into MVP 1's exit
list, with each line's status and owner, and defines MVP 2, switching for
daily coding, with its slices.

The smallest application the owner can use every day beside today's app:

1. **Needs you**, complete for what the new application runs, with
   notifications.
2. **Chats** on one account: open, write, steer, stop, change mode, close;
   approvals that last and stay listed; work in a session's own working
   copy with local commits.
3. **Work**: read and edit work items; agents read and update them.
4. **Pipelines**: the tab.

It leaves out seats, messages between agents, pull requests, a second
account, outside services and rooms. Each is in the order below.

Item 4 and the Work tab of item 3 need no kernel. The other half of item 3,
agents reading and updating work items, needs tool providers in the
kernel's core. Items 1 and 2 on a real model wait for the prototype
manifest of section 8.1. Until then they run against a stub model, which
is enough to build and test them and not to use them.

### 8.3 The order

The owner's daily flows are inferred here from the three studies, not
measured. Decision 8 asks him to correct the list.

| # | Flow | Covered when | Waits for |
|---|---|---|---|
| 1 | Check and control background runs | The Pipelines tab works against the orchestrator | The orchestrator's commands and events |
| 2 | Read and update work | The Work tab, then the work-item tools | Nothing; then tool providers in the kernel's core |
| 3 | See what needs me and answer it from the phone | Needs you, approvals, notifications | Kernel core and event interface; real sessions as section 8.1 says |
| 4 | Thinking, design and research chats | Chats, with knowledge in the instructions | The same, and the model relay |
| 5 | Two or more model accounts, with usage | The picker and the accounts page | The relay reporting to the kernel |
| 6 | A seat with workers on local work | Seats, the open-worker card, the inbox, questions | Tool providers; the fresh start kind |
| 7 | Coding that ends in a pull request, watched to merge | Push through the relay; pull-request watch; the merge view | The network relay; the agents' GitHub principal |
| 8 | Outside services: mail, calendar, documents, the issue tracker, the web, the home | Each as a tool provider; anything that writes outside is marked as always asking | Tool providers; a named network profile for each |
| 9 | Rooms | The rooms design | Its own slices |
| 10 | Capturing notes into the knowledge store | A drafting tool | Tool providers |
| 11 | The owner's terminal, voice, previews of generated pages, search of old chats | Each its own small design | Nothing in the kernel |
| 12 | Chats on another harness; review by another model family | Not by application work | The second harness's manifest admitted |

### 8.4 The switch: the same functions as today's app

The owner decided this, and amended decision 10 in doing so. There is no
single trigger, such as the second harness. **He switches to the new
application when it has the same functions as today's app.** The list
below is that criterion: every row is covered, or he has said in so many
words that it is dropped.

Three things must work before the switch whatever else does:

- **Work items**, cleaned up and migrated, with nothing left behind in
  today's app (sections 3.5 and 3.6; slices 28 to 30).
- **Seats and their ledgers** (sections 4.6 and 5.3; slices 21 to 23 and
  31).
- **The knowledge store's existing entries, labelled** by the
  labelling pass of section 3.10, with the owner's review of its labels
  accepted. Without it, every existing entry is the owner's only and no
  agent reads any of today's knowledge.

The custody of model credentials must also have left today's app by then
(section 10).

The list is kept as a checklist (section 8.4.4), so that when he can switch
is a count: how many of its rows are merged, and how many smoke-tested.

#### 8.4.1 How to read it

The statuses are as of 2027-01-01, read from this repository's `main` at
`70538c0`. **Only merged work counts**: an open pull request moves no
status, and a slice that has one still shows what is on `main`. The seat
refreshes the table, the count of 8.4.2 and 8.4.3 against a later commit as
one change, and names that commit here. Each row is one
function of today's app, with four columns besides its design:

- **Use**: how often the owner uses the function today. **1** is several
  times a day, **2** is most weeks, **3** is rarely, or once. **Every value
  in this column is inferred, and none is yet the owner's.** The method for
  rows 1 to 59:
  the order of his daily flows in section 8.3, which was itself inferred
  from the three studies; the working rules of the seat that sequences
  this work, which name the functions its term and workers use every day
  (seats, ledgers, approvals, messages, workers, pull requests, the merge
  gate, work items); and, as a weak proxy, how much of today's app's code
  for the function changed in the 30 days before 2026-12-10 (the server
  survival map: every pull-request watch and seat file, 4 of 26 OpenShell
  files). Rows 60 to 80 are a guess from where the control sits in today's
  screens. No session log was counted. His word replaces any value.
- **Status**: how far the function's own pieces (in the kernel, the
  gateway and a client screen) have got. **none**, **designed** and
  **built** name the furthest any of those pieces has got; **merged** and
  **smoke-tested** need every piece. So a row can be built while one of
  its pieces is still only designed, and only merged rows are usable end
  to end, which is why the count of merged rows is the switch criterion.
  A piece the function relies on from another row (for example the phone
  shell, row 50) is named under Owner and counted in that row, not this
  one.
  - **none**: no section or slice in this repository designs any of its
    pieces. A slice that is only proposed (34 to 63) leaves the row at none.
  - **designed**: a section, or a slice with acceptance tests, designs at
    least one of its pieces; none of its own code is on `main`.
  - **built**: some of its code is on `main`, and not every piece is.
  - **merged**: everything the owner needs to use it is on `main`. It does
    not say that he has used it: [the milestones document](mvp.md) has the
    lines that are done only when they pass on his installation.
  - **smoke-tested**: merged, and the end-to-end smoke test runs it on
    every pull request.
- **Owner**: the merged pull requests that carry it, and then the slices of
  section 9, of the milestones document (G, N, P, C and R), of the harness
  proposal (K), or of another document. "Proposed" marks a slice nobody has
  started or agreed to.

The seat updates a row when the pull request that moves it merges, and the
count of section 8.4.2 with it.

#### 8.4.2 The count

**14 of 80 functions merged, 0 smoke-tested.**

| Rows | All | none | designed | built | merged | smoke-tested |
|---|---|---|---|---|---|---|
| Use 1 | 30 | 3 | 6 | 11 | 10 | 0 |
| Use 2 | 31 | 16 | 5 | 8 | 2 | 0 |
| Use 3 | 19 | 12 | 4 | 1 | 2 | 0 |
| **All** | **80** | **31** | **15** | **20** | **14** | **0** |

The first snapshot, of 2026-12-15, had 1 of 59 merged; the same 59 rows now
have 14. The 21 rows from 60 are functions that today's screens have and
no row named. Of the functions marked as used several times a day,
10 of 30 are merged, 11 are built in part, 6 are designed
and 3 have no design.

**No row is smoke-tested, and most cannot be as the smoke test stands.** It
runs on every pull request on Linux, which has no containment, so
`session.open` is refused there. It covers signing in, reading events by
cursor and a restart of the daemon, and no row rests on those alone. The run
that opens a real session is on macOS, by the owner. The gateway's own tests
against the real kernel (pull requests 168 and 169) do run on every pull
request.

#### 8.4.3 The thread every row rides on

The owner decided the order on 2026-12-15: first the walking skeleton, with
an end-to-end smoke test on every pull request; then a real background
workload on the kernel, run beside today's scheduled job until he approves
the cut-over; then the client's screens, built once, as parity screens.

| Piece | Status | Owner |
|---|---|---|
| The kernel library: the log, recovery, admission, the send gate, operations, turns, steers, the policy, budgets, rotation | merged | 43, 38, 53, 61, 62, 63, 64, 66, 68, 78, 79, 205, 222 |
| The client wire: event and command schemas, their crate, the transport over one socket | merged | 32, 35, 65, 67, 70, 95, 97, 221 |
| The kernel as a service on one socket (I2) | merged | 69 |
| The launcher: the kernel's backend on macOS containment (I4) | merged | 83, 93, 147 |
| Claude Code driven by the daemon (I4) | merged | 86, 92, 199 |
| The gateway: sign-in, commands passed through, events by cursor (I3) | merged | 71, 72, 99 |
| The client: the shell and the sign-in screen on the new data layer (I3) | merged | 73, 74 |
| The prototype manifest: every admission suite but the network one (section 8.1) | merged | 41, 44, 46, 48, 49, 76, 104, 173. One recorded run of every suite on one commit is line 2.5 of the milestones document |
| Revision 21 of the kernel note: grants and enrolment | merged | 80, 81, 82, 89, 91 |
| The end-to-end smoke test on every pull request | merged | 85, on Linux; 96 adds the real session on macOS, which the owner runs |
| Tools of Mitzo's own, called by a session and run by the services process | built | 175, 182, 192, 207, 210. No slice's tools are on `main` yet |
| A real background workload: the hub's memory upkeep on the kernel | built | 88, 100, 122; its runs are listed by 214. The cut-over is the owner's |

#### 8.4.4 The checklist

| # | Function of today's app | Use | In the new application | Where it is designed or sliced | Status | Owner |
|---|---|---|---|---|---|---|
| | **Chats** | | | | | |
| 1 | A chat on Claude Code: open, write, stop, close | 1 | Chats | Slices 9 to 13 | merged | 92, 101, 103, 105, 108, 131, 149, 151, 217 |
| 2 | Steering a running turn; messages waiting behind it | 1 | One rule for the owner's messages | Section 4.5; slice 10 | merged | 61, 108, 131. Choosing the order is row 62 |
| 3 | Ask, Agent and Auto, changed at any time | 1 | The chat's header | Slices 10 and 12 | merged | 62, 148, 205 |
| 4 | Approving and rejecting tool calls | 1 | Approvals | Section 4.3; slice 8 | merged | 38, 62, 106, 114, 125, 233. Allowing for the rest of a chat is row 68 |
| 5 | An agent's question to the owner | 1 | Questions | Section 4.3; slice 20 | designed | Slice 20 |
| 6 | After a restart: what was in flight, and nothing re-run | 3 | The restart line, and Acknowledge | Section 4.5; the build brief's I5 | merged | 43, 38, 109, 152, 168 |
| 7 | A chat on Codex | 2 | The same chat, with controls by the harness's capabilities | Section 4.9; the harness proposal; the kernel's admission of that manifest | built | 51, 163, 167, 170, 199, 231; slice C3 |
| 8 | Chats on the hosted sandbox backend (OpenShell), and the page that manages its sandboxes | 3 | Not in version 1 of the kernel | **Required for the switch** (section 4.9); slice 59, proposed | none | Slice 59, proposed |
| 9 | Agent loops on other providers' interfaces, OpenAI's especially | 3 | Not in version 1 of the kernel | **Required for the switch** (section 4.9); slice 59, proposed | built | 37, the relay's OpenAI upstream; for the loop, slice 59, proposed |
| 10 | Every kind of model account, for every engine above | 2 | Accounts and models | Section 4.9: version 1's four kinds in the harness proposal; beyond them **required** | built | 82, 167; K3; beyond the four kinds, slice 59, proposed |
| 11 | Several model accounts, the picker, usage | 1 | Accounts and models | Section 4.9; slices 13 and 24 | built | 105, 212; model names, each account's models and when it last worked, slice 43, proposed. What an open chat uses is row 60; signing in from the phone is row 76 |
| 12 | Model credentials held outside today's app | 3 | Enrolled with the kernel; the relay holds them | Section 10; the kernel note's enrolment | merged | 82, 92, 110, 224 |
| 13 | Images and files attached to a message | 2 | Not designed | Slice 41, proposed | none | Slice 41, proposed |
| 14 | Context in use, and compaction | 1 | The chat's header; the seat card | Sections 4.5 and 4.6; slices 9 and 21 | built | 150, 173, 217: compaction is carried and shown. No adapter reports the context in use: slice 36, proposed |
| 15 | The chat list, names, nesting | 1 | Chats: the list | Section 4.4; slice 11 | built | 99, 128, 129, 233; nesting is slice 22 |
| 16 | Searching and reading old chats, by the owner and by agents | 2 | Not designed | Slice 40, proposed | none | Slice 40, proposed |
| 17 | A fresh context for a long-running agent | 2 | Fresh context, same seat | Section 4.6; slice 23 | built | 92 and 212: the kernel's fresh start, used to continue on another account; slice 23 |
| 18 | One chat on several devices, caught up after a disconnect | 1 | Events by cursor | Section 3.3; slices 5 and 6 | merged | 32, 71, 73, 128, 168, 169 |
| 19 | Restarting or updating the application without stopping chats | 2 | A gateway restart stops no turn | Section 3.4; the build brief's test 5 | merged | 69, 92, 168 |
| 60 | Which account, model and thinking level an open chat uses, and changing them | 1 | The chat's header and settings | Section 4.9 fixes them at the open and does not say where they are shown | none | Slice 34, proposed |
| 61 | Seeing the agent work as it happens: text as it is written, its thinking, what a sub-agent or a background task does | 1 | The transcript | Slice 35, proposed | none | Slice 35, proposed |
| 62 | Queueing a message instead of steering; reordering, editing and sending what waits; sending again after a usage limit | 1 | What waits, below the transcript | Slice 37, proposed: it changes the one rule of section 4.5 | none | Slice 37, proposed |
| 63 | Replying to a message with a quote; a reaction on an agent's message | 2 | The message's menu | Slices 38 and 39, proposed | none | Slices 38 and 39, proposed |
| 64 | Drafts that survive a reload, and their list | 2 | Kept on the device | Slice 38, proposed | none | Slice 38, proposed |
| 65 | Renaming, archiving and deleting a chat | 2 | The chat's menu | Slice 39, proposed. The kernel has no deletion of a session | none | Slice 39, proposed |
| 66 | Pins: chats in the list, chats and work items on Today | 2 | Chats; Today | Slice 39, proposed | none | Slice 39, proposed |
| 67 | Links between chats, and the chat another came from | 3 | The chat's panel | Slice 39, proposed | none | Slice 39, proposed |
| 68 | Allowing a tool for the rest of a chat, and access reused by other chats | 1 | One grant for each chat, with its named-tool overrides | The kernel note's section 3.11, for Mitzo's own tools only; slice 56, proposed | built | 62, 95; slice 56, proposed |
| 69 | Small aids in a chat: its links collected, jumping to the top or the end, the running turn's time, a larger composer, diagrams | 2 | The same | Slice 38, proposed | none | Slice 38, proposed |
| | **Work in repositories** | | | | | |
| 20 | A working copy for a chat | 1 | Opening a chat | Slice 13 | merged | 103, 105, 147 |
| 21 | A second repository attached to a chat | 2 | Not designed | Slice 45, proposed | none | Slice 45, proposed |
| 22 | Shell commands, tests and builds | 1 | Native, inside the session's containment | The kernel note's section 4.6; I4 | merged | 92, 110, 147. Without network: installing packages is row 24 |
| 23 | Local commits | 1 | Native, inside the session | Slice 13 | merged | 93, 103, 147 |
| 24 | Fetch, push, pull requests, package installs | 1 | Through the kernel's network relay, as the agents' own GitHub principal | The kernel's network slice; slices G1 to N10 | built | 47, 209, 256, 258, which the installed kernel keeps off; slices N4 to N10; the agents' GitHub identity |
| 25 | Agents reading pull-request state and CI logs | 1 | The pull-request watch, and the relay | Slice 25; the kernel's network slice | built | 209, the relay's `gh` reads, which no session reaches yet; slices N4 and 25 |
| 26 | Being woken when a pull request changes | 1 | A wake | Section 5.1; slice 25 | built | 235, 251: the inbox's queue and its channel to the gateway; slices 18 and 25; watching by hand, slice 60, proposed |
| 27 | The merge gate, and the owner's merge | 1 | The merge view | Section 5.3; slice 26 | designed | Slice 26 |
| 70 | A chat's repository: adding one from the application, and seeing the chat's branch and commit | 2 | Opening a chat; the chat's details | Slice 45, proposed. Repositories are named in the gateway's configuration | none | Slice 45, proposed |
| | **Agents working together** | | | | | |
| 28 | Messages between agents | 1 | The session inbox | Section 5.1; slices 18 and 19 | built | 235, 251: the inbox's queue and its channel to the gateway; slices 18 and 19 |
| 29 | Timers and scheduled prompts | 2 | A wake for one, a pipeline for anything recurring | Section 5.2; slice 18; the orchestration proposal | built | 235, 251: the inbox's queue and its channel to the gateway; slice 18; their list, slice 60, proposed |
| 30 | An agent proposing a new session; worker sessions | 1 | The tool that opens a session, and its card | Section 4.6; slice 22 | designed | Slice 22; editing a request before it is approved, slice 60, proposed |
| 31 | Seats and Chiefs of Staff: charter, address, workers | 1 | Seats | Sections 4.6 and 5.3; slices 21 to 23 | designed | Slices 21 to 23; their order, archive and deletion, slice 60, proposed |
| 32 | A seat's ledgers: what needs the owner, merge queue, workers, decisions, incidents | 1 | Three views and two records | Section 5.3; slice 31 | designed | Slice 31 |
| 33 | Group review among agents (Symposium) | 2 | Rooms | [The rooms design](rooms.md) | built | 237, the data layer of the room view, against recorded entries; its slices 1 to 8 and 10 |
| 34 | Review by another model family | 2 | A room member on another engine | The rooms design, its slice 9; until then, the existing manual pattern in today's app | designed | Its slice 9; C3 for the second harness |
| 35 | A library of agent profiles, saved tasks and context packs | 3 | The application's, per the boundary with rooms | Slice 49, proposed | none | Slice 49, proposed |
| 71 | The agent taskboard: tasks, approving a breakdown, loops with a goal | 3 | Not designed. [The flow runner](flows.md) covers workflows from a template | Slice 61, proposed | none | Slice 61, proposed |
| | **Work items** | | | | | |
| 36 | Items, briefs, artifacts, lifecycle, teams, the chats assigned to an item | 1 | The Work tab and the work-item tools | Section 3.6; slices 3 and 16 | built | 127, against a stub; slice 16; the owner's own changes to an item and its chats, slices 44 and 63, proposed |
| 37 | The existing items themselves | 3 | Cleaned up, lifted out and migrated | Slices 28 to 30 | designed | Slices 28 to 30 |
| 72 | The owner's controls on an item: creating one, priority, sorting and categories, archive and trash, pause, upload and earlier versions | 2 | The Work tab | Slice 44, proposed. The service's interface for the gateway has none of these | none | Slice 44, proposed |
| | **Knowledge** | | | | | |
| 38 | Published knowledge in a session's instructions, and read by agents | 1 | Knowledge | Section 3.7; slice 17 | designed | Slice 17 |
| 39 | Saving drafts to the knowledge store; capturing notes from a chat; searching it; its upkeep | 2 | The knowledge store's interface, with the Markdown backend as the default | Section 3.10; slice 32 | designed | Slice 32 |
| 40 | The existing entries' audience labels | 3 | Set before the switch by the labelling pass, reviewed by the owner, and run again for entries today's app writes until it retires | Section 3.10 designs the labelling pass and its two cases | designed | Slice 57, proposed |
| | **Outside services** | | | | | |
| 41 | Connections: credentials kept on the server side, and requests made through them | 2 | Tool providers, with anything that writes outside marked as always asking | Slice P3, for the reads; slice 47, proposed, for adding and managing one | designed | P3; slice 47, proposed |
| 42 | Documents, calendar and mail reads | 2 | A tool provider | Slice P3 | designed | P3 |
| 43 | Web search and page fetches | 2 | A tool provider | Slice P3 | designed | P3 |
| 44 | The home dashboard | 3 | A tool provider | Slice 47, proposed | none | Slice 47, proposed |
| 45 | The tool library, and building a tool | 3 | Tool providers | Slice 58, proposed | none | Slice 58, proposed |
| 73 | The calendar page | 3 | Not designed | Slice 48, proposed | none | P3 for the read; slice 48, proposed |
| | **The owner's own surfaces** | | | | | |
| 46 | What needs me, and the inbox | 1 | Needs you | Section 4.2; slice 7 | built | 106, 109, 116, 233: the kernel's items. A failed turn and an input that could not be delivered are not listed yet: slice 42, proposed |
| 47 | Notifications on the phone | 1 | Needs you | Section 4.2; slice 14 | merged | 112, 115, 116, 119, 134; the phone shell (row 50). For a waiting approval only: the rest is row 75 |
| 48 | Signing in and out on a device | 1 | Sign-in | Section 3.8; slice 2 | merged | 71, 73 |
| 49 | Devices: listing and removing them; a login that expires and is renewed | 2 | Sign-in | Section 3.8; slice 2 | merged | 71, 160, 161 |
| 50 | The phone app: installed, with push notifications, biometric unlock and the route to the owner's machine | 1 | One web client in a thin native shell | Section 4.10; decision 3 | built | 110, 118, 119; biometric unlock, slice 54, proposed |
| 51 | A new person's first install and first hour | 3 | Zero to hero | Section 4.12; slice 33 | designed | Slice 33 |
| 52 | Background jobs and their results | 2 | Pipelines | Section 4.8; slice 4; the orchestration proposal | built | 214, the runs on the kernel; slice 4 |
| 53 | A terminal on the owner's machine | 3 | Not designed | Slice 52, proposed | none | Slice 52, proposed |
| 54 | Viewing files and changes; previews of generated pages | 2 | Not designed; anything of a session's goes through the session (section 4.5) | Slice 46, proposed | none | Slice 46, proposed |
| 55 | Voice in and out | 3 | Not designed | Slice 51, proposed | none | Slice 51, proposed |
| 56 | Commands and skills typed in the composer | 2 | Not designed | Slice 50, proposed | none | Slice 50, proposed |
| 57 | Briefings, the daily quote and the hub's inbox, shown in the app | 3 | Not designed | Slice 48, proposed | none | Slice 48, proposed |
| 74 | The Inbox's past: read marks, archive and undo, and search over it | 2 | The Inbox | Slice 42, proposed. Needs you lists what waits now | none | Slice 42, proposed |
| 75 | Notification settings, an alert when a turn ends, and answering from a notification | 2 | Settings | Section 4.3 and slice 64 for answering from a notification; slice 42, proposed, for the rest | none | Slice 64; slice 42, proposed |
| 76 | Signing in to a model account, and adding, replacing and removing one, from any device | 2 | Accounts | Section 4.9; the harness proposal, sections 5.7 and 5.8 | built | 221, 224, 239: adding a key; 241, 242: the kernel's side of replacing and removing one; K6 for the gateway's route and the screens; K7 for a damaged account; K4 for a personal account |
| 77 | The watch app: what needs the owner, and a chat | 3 | Not designed | Slice 62, proposed | none | Slice 62, proposed |
| 78 | Settings kept for every device: the defaults of a new chat, the models the picker shows | 2 | Settings | Slice 43, proposed | none | Slice 43, proposed |
| 79 | On a desktop, the side panel with the Inbox, pull requests and work beside a chat, and the status bar | 2 | The same | Slice 55, proposed | none | Slice 55, proposed |
| | **Running it** | | | | | |
| 58 | Backups and restore | 3 | The database's backup and restore | Slice 27 | designed | Slice 27; its page, slice 53, proposed |
| 59 | Version and update; logs and traces | 2 | At the owner's machine (`docs/install.md`); nothing in the client | Slice 53, proposed | built | 110, the update by hand; slice 53, proposed |
| 80 | The machine's free disk space, and what can be freed | 3 | Not designed | Slice 53, proposed | none | Slice 53, proposed |

Rows 60 to 80 were added on 2027-01-01 and stand with the group they belong
to; the numbers of the others are unchanged.

Not counted: an adapter for Google's Gemini interactive interface, which
the owner put after the switch on 2026-12-14 (section 12.2). Today's app
also has machinery that is not a function, such as the deployment pause,
the read quota shim and the second publication route; section 7 says why
none of it is carried over.

A row whose Owner column names a proposed slice is what section 13 calls
"to slice", whatever its status: the row, or the part of it that slice
covers, needs the slice built or the owner's decision to drop it. He has
dropped none so far. Rows 8, 9, 10 and 40 are the exception. They name a
proposed slice too, but the switch requires them, so for them the question
is when, not whether.

Rows 1 to 59 were drawn from the three studies, from the tools today's app
gives its agents, and, for rows 6, 12, 18, 19, 22 and 57, from the
capability audit and the survival map of today's server. On 2027-01-01 the
list was checked against the code of today's screens, phone and desktop
(today's app at `60985ea`), which gave rows 60 to 80 and the wider wording
of rows 8, 35 and 57. It is still not an inventory: a row groups many small
controls, a merged row can lack one of them, and today's app keeps changing.
It is the owner's and the seat's to correct (section 13).

## 9. Build slices

Each slice fits one working session and ends with tests that pass in CI with
no model call. The last part of slice 15 also needs an evaluation with a real
model (section 3.11). The waves are set by what the kernel build delivers. The
first wave needs nothing from it. The second needs its schemas and its
fixtures, and no running kernel.

**Wave 0. Needs nothing from the kernel build.**

| # | Slice | Acceptance tests |
|---|---|---|
| 1 | **Skeleton**: `apps/gateway` (the crate `mitzo-gateway`, added to the workspace's members, with the agent instructions' crate rule extended to `apps/`) and the services process, their two stores in PostgreSQL with a role each, the channel between them, the client shell in `apps/client`, CI | Both processes start and report health. The workspace builds `mitzo-gateway` from `apps/gateway`. A check fails the build if a crate outside `apps/` depends on one inside it; if the client calls the server outside its one package; if the services process can load the owner's kernel credential or his GitHub login, or its database role has any right on the gateway's schema; if the gateway's role can write the services' schema; if a schema migration is not versioned; or if a table is not owned, derived or a cache. The checks of each role's rights run against PostgreSQL in CI. The same tables and migrations run on PostgreSQL and on the single-file database used in tests, less the statements for schemas, roles and grants, which run on PostgreSQL only. |
| 2 | **Sign-in and devices** | A request without a login is refused. A login that expires is refused and can be renewed. Removing a device ends its login and no other. The same request ID sent twice has one effect. No kernel is involved: a stand-in records what the gateway would forward. |
| 3 | **Work tab**, against a stub of the work-item service's interface in CI, and against the service itself by hand | The tree, search and an item's page. An edit against a stale revision reloads and shows the change, and overwrites nothing. A change made by another writer appears here. An artifact larger than one read opens by range. |
| 4 | **Pipelines tab**, against the orchestrator's commands and events | The orchestration proposal's own tests for its interface slice: every element is rendered from recorded events alone, and an unusable account is shown disabled with its reason. Its "needs the owner" items are shown on the pipeline list, and join the Needs-you list when slice 7 exists. |

**Wave 1. Needs the kernel's schemas and the event interface's fixtures,
and no running kernel.**

The client schemas are proposed in this repository's pull request 35, and
the crate that types them in pull request 32. Neither is merged, and these
slices wait for them.

The lesson of today's app is that fixtures written by hand drift: its
catalogue of client messages had ninety-eight, none of them captured. So the
application's fixtures come from the kernel's side, in three steps, and this
wave waits only for the first.

1. **Now: the event interface's own fixtures.** The event interface is
   adding recorded streams, as the owner's client sees them and as a service
   sees them, covering an open, a native tool, an approval answered and one
   that expires, a cancel, each steer outcome, an unknown outcome and its
   acknowledgement, an unavailable session and a close. They are scripted
   from the transition table's rows and checked against the schema and the
   kernel's types. The application adds a **player**: it replays a fixture
   and answers a command with the receipt the fixture holds for it. It has
   no rules of its own, so it cannot disagree with the table.
2. **Next: fixtures generated by the Judge.** Once the event schema exists,
   fixtures are produced by running the Judge's scenarios through its
   reference model and writing its records in the schema. Each scenario
   cites a row of the table, so each fixture traces back to it.
3. **Later, if interactive tests need it: a scripted kernel.** A server that
   speaks the kernel's client interface, built on the Judge's reference
   model at a pinned judging revision. It lives under `apps/`, never under
   the judge's path, and no kernel crate depends on it, because
   the candidate must never build or link its judge. How it takes the
   reference model at a pinned revision, now that the application shares
   this repository, is for that step to settle (section 13).

No application slice asks for a change to the judge.

| # | Slice | Acceptance tests |
|---|---|---|
| 5 | **Kernel client and fixture player**: typed commands and events from the kernel's schemas; read and subscribe from a cursor | Cut the connection at every event of a recorded session: the client resumes with no gap and no duplicate. An event of an unknown type is shown as unknown and reported, and nothing crashes. Every refusal code and reason in the schemas has display text. |
| 6 | **The gateway's relay of kernel commands and events** | The same command ID sent twice has one effect at the player. When a login expires, the sessions and the pending approval in the fixture are unchanged, and after a new sign-in the approval can be answered. Rule 5's test: with the services' store filled with forged rows (an owner's message, an answer, a device), the gateway sends nothing, and every owner command the player receives is one that a signed-in device made. Each of the four feeds resumes from its own cursor. The gateway forwards every session's state events to services, with no content in them. Cut the forwarding at every event, and restart services and the gateway in turn: services resume from the cursor they stored, with no gap and no duplicate; with that cursor no longer readable, they get each session's current state and continue; nothing is handed over until they have caught up; and no row is left undelivered, or "delivery unknown" after its fence has passed. |
| 7 | **Needs you, kernel rows** | One fixture for each row of the kernel's table of what needs the owner gives exactly one item, with the command that resolves it. The count equals the list. A source that fails shows "couldn't check" with its name. Dropping the derived index and rebuilding gives the same list. With the sources at different cursors, each item shows each source as of its own cursor, and two devices that have caught up on every feed show the same list. |
| 8 | **Approval cards** | A tool's approval answered after thirty minutes works, under a manifest whose admitted hold is at least that long. A network write's card shows its own, shorter expiry, and an answer after it gets the kernel's receipt. Answered on one device, it leaves a second on the next event. An expired approval stays listed; "Ask again" submits one standard turn. A late answer shows the kernel's receipt. "Switch to Auto" sends a mode change and the waiting approval resolves by the kernel's rule. The gateway restarting with an approval pending changes nothing. |
| 9 | **Chat transcript** | A recorded session renders to a stable result. A long chat opens at its end and pages backwards. Content is rendered and never interpreted: a fixture whose content imitates an approval card produces no card. |
| 10 | **Writing, steering and stopping** | Each steer outcome shows its sentence and its action. A message sent offline is delivered once on return. A second message sent while a steer is pending is held, and is sent when that steer has an outcome (read, discarded or not delivered) or the turn ends; at no point are two of the owner's steers pending in one turn. A held message can be taken back. A steer the kernel records as not delivered goes as the next turn with the same text; one recorded as discarded or unknown is not sent again without the owner. A cancel naming a turn that has ended says so and cancels nothing. A waiting message names the operation in flight. A stopped chat says that processes may still be running; "Stop everything" restarts the instance and shows "stopping" until containment reports. With services down, Stop still cancels the turn, "Stop everything" and "Stop all agents" still restart after the configured wait, and the stop shows "stop incomplete" with that reason until services confirm the hold. With services up, no cancel or restart reaches the kernel before services have confirmed the hold. A plain Stop is shown complete when the turn has ended and the hold is confirmed, with the instance still open. A seat edit or a row's cancelling made while services are down is shown as pending, and takes effect when they return; it is never shown as failed. A session quiesced with a handed-over, unanswered command at its current revision shows "quiesced, stop unconfirmed". A stop whose restart is refused as stale, or whose gateway stops part-way, shows "stop incomplete" for that session, keeps its hold, and sends nothing more until a device completes it. A session whose restart was admitted shows "stopping" until the kernel records it quiesced, including while its turn is still cancelling, and "could not be shown stopped" if the kernel records that. A restart that has no effect, because the session already had no instance, shows "stopped" from the session's state and not from a receipt. A command handed over before a stop and admitted after it makes the stop incomplete again. "Stop all agents" with one session opening, one that cannot be shown stopped and one refused for capacity lists those three as not stopped, each with its reason. |
| 11 | **Chat list and names** | No row in any fixture is untitled. Chats that need the owner sort first. Each kernel session state has its own wording, and "waiting for you" is never shown as working. A chat opened by another is nested under it. |

**Wave 2. When the kernel's core and event interface run a session against
a stub model.**

| # | Slice | Acceptance tests |
|---|---|---|
| 12 | **The real kernel**: slices 5 to 11 against it | Their tests pass unchanged. And the kernel design note's two: every client connection is closed in the middle of a turn, and on return the turn is still running or ended as the harness reported, with every event since the cursor present; a login expires in the middle of a turn and nothing but the device is affected. |
| 13 | **Opening a chat**: the sheet, the picker, the working copy | An unusable account is disabled with its reason. The choices offered are exactly the manifest's. A control whose capability the session's harness lacks is disabled and says why. An open that the kernel refuses shows the reason. Two chats on one repository get separate working copies. After a session has opened, no application process runs Git in its working copy: a hook planted there never runs. Names are shown, identifiers only under "Details". |
| 14 | **Notifications** | An approval that starts waiting produces one notification, and answering it withdraws it. The push for it carries the item's type and its chat's name and no content. Tapping it opens the item. (Slice 64 adds the request on the device, after the push.) |

**Wave 3. When the kernel's core dispatches Mitzo tools to a provider.**

| # | Slice | Acceptance tests |
|---|---|---|
| 15 | **Services as a provider**: the tool table with each tool's class and marks; idempotency by operation ID | A handler killed after its effect and called again has one effect. While services are down, a tool call is denied as the kernel specifies and the turn goes on. A tool missing from the table cannot be called. The table follows the rules of section 3.11, and that section's test over the whole table is in CI and fails on a planted entry for each thing it checks. Loading on demand is turned on under that section's conditions. |
| 16 | **Work-item tools** | A change against a stale revision returns a typed conflict. A write made by today's app in between is never overwritten. A result over the bound is cut, and a ranged read returns the rest. Neither process opens the service's store. |
| 17 | **Knowledge** | The digest in the launch record equals the digest of the compiled instructions. A new publication reaches the next instance and not a running one. With no verified publication, opening says so. The read tool names the revision it answered from. |
| 18 | **The session inbox** | A hand-over, read, list, cancel or removal from a caller that is not authenticated is refused, and the orchestrator can make those five requests and no other; the orchestrator's credential is refused on the gateway's channel, and the gateway's on the orchestrator's interface. A hand-over repeated with the same key returns the same row, also after a restart of either side. A hand-over the inbox will not take is refused with its reason and stores nothing. A hand-over over its creator's limit for a group and a session is refused with that reason, also when two arrive together. A read by key answers "no such row" for a key never handed over, and the row's state otherwise. A cancel of a key with no row is recorded, and a later hand-over for that key is refused. A cancel answers prevented, already delivered or delivery unknown, and the same again when repeated. Removing a group refuses every later hand-over that names the old generation and lists what became of each row. A cancel and a hand-over for one key, raced, never both succeed. A row with unknown delivery counts against its creator's limit until it settles. A wake for a session whose budget is spent is refused by the kernel and the row shows that reason; the inbox makes no budget test of its own. A row is delivered once, across a crash at every step, including one between the kernel admitting a command and the receipt being recorded: the stored command is repeated exactly and gets its original receipt. After a busy or stale refusal the next attempt has a new ID. A row with a check is asked before every attempt, and the answer and the stored command are one write: a rule that changes while a row waits stops the delivery, and killing services between the answer and the send leaves either both or neither. An attempt killed after it was stored and before it was handed over is cancelled on "drop" with nothing unknown. An attempt paused between being stored and being handed over, while a stop drops its row and restarts a recipient that had no instance, is refused at the hand-over and never sent. One killed after its hand-over was recorded is asked about again: "go" repeats the stored command exactly; "drop" sends nothing and leaves the row "delivery unknown" until its answer arrives, or its fence has passed and the repeat returns the original receipt or a refusal. For a turn the fence is the session revision. For a steer it is its turn: while the named turn runs, a dropped steer stays "delivery unknown" and is not repeated, whatever the session revision; it settles when that turn ends or its instance is gone. A mode change settles neither: it moves the policy revision and not the session revision, and a dropped turn or steer stays "delivery unknown" across it. A row that waits behind a turn the kernel made from a leftover steer is delivered after that turn. A key cancelled with the answer "prevented" is never delivered. A closed recipient refuses and the sender's row says why. A row with a time is delivered at that time with a service origin. A hold sent by the gateway stops delivery until it is lifted. Services restart and the inbox is ready before the gateway has reconnected: nothing is handed over until the exchange with the gateway completes, the stop made meanwhile is applied first, and the stored attempt does not leave. With the channel to the gateway down, nothing is handed over, and running turns go on. No row is steered while an earlier steer in that turn is pending. With nothing changing, services make no call to the kernel for an hour of test time. |
| 19 | **Messages between agents** | A recipient with no running instance is started. A running recipient is steered when the row allows it. The recipient's input shows the sender's session as its origin. The sender's result says recorded or written, and nothing more. |
| 20 | **Questions to the owner** | The tool returns at once. The question is in the second group of Needs you and survives restarts of both processes. The same question asked again replaces the first. The answer is kept in the gateway's store and reaches the session as the owner's input. An answer that cannot be delivered says why and can be sent again. |
| 21 | **Seats and the seat card** | The card's counts come from kernel events alone. A worker waiting on an approval counts under "needs you". An address resolves to the seat's session. The seat's name appears once. An edit to a seat reaches services only through the gateway's channel. |
| 22 | **Opening a worker** | One approval opens exactly one worker; a second open, or one whose configuration differs, is refused. The card shows the configuration by name. The worker is nested under its seat with no row written by an agent. |
| 23 | **Fresh context in place** | After it, the session's ID, address, inbox rows and workers are unchanged, the launch record carries the seed's digest, and the context in use starts again. For a session the kernel's configuration names for the service, the service's restart needs no tap; it is not sent while a turn is running, cancelling or waiting; and where the owner has a start kind or a seed pending it is refused and the service waits. Against a stop: with the handover written and then "Stop everything" pressed, the service's restart is not sent to the held session; one stored before the stop is refused at the hand-over and never sent; one handed over and unanswered is a command still out, and the stop shows it until it is answered or its revision has passed; and the readiness appears in Needs you for the owner's own restart. For a session that is not named, a worker included, the service sends nothing, an item appears in Needs you with the handover, and the owner's own restart starts the fresh context. |

**Wave 4. When the model relay reports to the kernel, and then when the
network relay exists.**

| # | Slice | Acceptance tests |
|---|---|---|
| 24 | **Accounts and usage** (needs the model relay reporting to the kernel) | A spent budget and a refused credential each appear in Needs you with their own reason. An expired personal account says "sign in again". Its sign-in can be completed from the phone without the secret reaching the application (waits for a kernel method; until then, at the Mac). "Continue on another account" restarts the same session with a fresh context and the launch record names the new account. Setting, changing and removing the daily cap are owner commands with receipts. Usage shown equals the kernel's count. |
| 25 | **Pull-request watch** (useful once the network relay lets a session open a pull request) | One change on GitHub makes one wake for the session that owns the pull request. A repository is watched exactly while the working copy of a session that is not closed names it. The watch reads with its own read-only credential. When GitHub cannot be read, the list shows the last reading with its age and says it could not check. |
| 26 | **The merge view** | It is a join made when read: deleting the owner's notes leaves every pull request's state intact. Merge is offered only when the gate is green on the exact head, is made on a signed-in device and is sent by the gateway with the owner's own login. The services process cannot reach that login, and no merge is sent without a device's request. |

**Wave 5. Before the switch.** These are what the owner requires before he
switches to the new application (section 8.4), beyond the slices above.

| # | Slice | Acceptance tests |
|---|---|---|
| 27 | **The database in production**: backup, restore, upgrade, and behaviour when it is down | A restore from backup brings back every owned table, and derived tables rebuild from their logs. A process refuses to start against a schema version it does not know. With the database unreachable, the gateway still forwards a stop to the kernel, writes the hold to its local file, and shows "stop incomplete: the hold is not recorded yet". When the database returns, the hold is in the store before the gateway's exchange with services completes, and a row that was pending for the stopped session is not handed over. The same holds if the gateway is restarted while the database is down. During the outage, before and after a gateway restart, a signed-in device's login is checked against the gateway's local copy and its stop is forwarded; a device revoked before the outage is refused; a revocation made during it takes effect at once and is in the store when the database returns; signing in a new device is refused as unavailable. Killing the gateway between its two writes of a login change leaves the local copy stricter than the store, never looser. |
| 28 | **Work items: the clean-up.** A pass over the existing items with the owner: archive what is dead, set each item's level, close what is finished, and fix what points nowhere | Every item is at one stated level and one stated state. Nothing references a chat, an artifact or an item that does not exist. The owner has seen the list of what was archived. Nothing is deleted. |
| 29 | **Work items: the service on its own.** Lifted out of today's app into its own process, still on its existing single-file store, with its interface unchanged. Nothing moves to PostgreSQL here. | Today's app and the new application both use it through the same interface and see the same items, from that one store. Every change still names the revision it expects, and a conflict is still refused. With today's app stopped, the new application's Work tab and tools still work. |
| 30 | **Work items: the migration and the cut-over.** The items move from the service's single-file store to its PostgreSQL database, and the service is cut over to it | Every item, revision, update and artifact is in the new store, with counts equal and every artifact's hash equal. An edit made in the old store during the move is either moved or refused, never lost. After the cut-over the old store is read-only, and can be put back. |
| 31 | **A seat's ledgers** | A seat shows its five ledgers. What needs the owner, workers and merge queue are computed, and no agent writes a row of them. Decisions and incidents are updates on the seat's own work item, each with a revision. Every seat has such an item: an existing seat's is the one today's app keeps for it, and a new seat gets one when it is made. Today's decisions and incidents entries are converted into updates on that item, in their order and with their dates and authors, with counts equal before and after; today's ledgers are then read-only. |
| 32 | **The knowledge store's interface**, with the Markdown backend as the default, and its tools for agents and the owner | One conformance suite runs write, accept, read, list, search, provenance, export and import against every backend, and the Markdown backend passes it. A repeated write with the same request ID returns the same revision; a write naming a stale revision is refused as a conflict. Accept is refused from the services process and accepted only from an owner's command through the gateway, and only for the latest draft. Nothing a write or a consolidation turn does changes an accepted entry. List returns every accepted entry at or below its audience exactly once across its pages, and the publication built for an audience equals the accepted entries at or below that audience. An owner-only entry, and an unlabelled one, appear in no publication, and a session given the public audience finds neither in its instructions or through the read-only tool. Read, list and search never return an entry above the caller's audience; a tool call that names a wider audience than its session's gets the session's, and a session with none gets public entries only. A backend that cannot enforce audiences refuses any entry that is not public. A store that cannot be read is an error with its reason, never an empty answer. Provenance returns unknown where it does not know. An export from one backend imported into another has equal counts and hashes, with every revision, provenance and audience. Nothing in the new application reads the Markdown backend's files outside the backend. A commit that today's app makes to those files appears as a new revision on the next read, list or search. An entry merged to the accepted branch outside the application is listed as accepted; one committed to any other branch is a draft. An entry with a missing or invalid audience label is returned to the owner only, never to a session, whatever audience the session has. A label record changed on the accepted branch by a merge, not by the owner's accept, widens nothing: the entry is the owner's only until he accepts a label, and a narrower label merged that way also leaves it the owner's only. A revision of an entry's file keeps its label. Running the labelling pass twice leaves one waiting draft per unlabelled entry, and none for an entry with an accepted label or a waiting draft. The owner's one command taking an unconfirmed label from the branch writes and accepts one label draft, and a repeat of that command has one effect. Declining a draft by accepting another audience leaves the declined draft without effect, and the pass drafts nothing more for that entry. Declining a label merged onto the branch by accepting another audience makes that audience take effect at once, the entry is no longer shown as unconfirmed, and a later change to the record on the branch makes it unconfirmed again. No operation rejects a label. A change of backend is refused until the owner has recorded that today's app is retired. |
| 33 | **Zero to hero** | On a clean machine, the checklist walks every step of section 4.12, from install to a room in which an agent has posted and a work item with a linked chat. With the work-item service unreachable, the Work tab says it is unavailable and why, never an empty list, and the steps before it stay usable. Each step's done state is computed from the state it needs, and an expired account makes step 2 not done again. Every empty screen in section 4.12 shows its text and its one action. Every failure in section 4.12 is produced from a fixture and shows its own reason and next action, and a failure in one step leaves the steps that do not depend on it usable. The installer's first knowledge publication is verified and empty, so a first chat opens with no warning about it. |

**Proposed: what the checklist has no slice for.** None of these is started
or agreed. Each covers rows of section 8.4.4, or parts of them, that no
other slice carries.
The owner may drop a row, and its slice goes with it, except rows 8 to 10
and 40, which the switch requires. They are in no order;
the last column says what each one waits for. A slice that needs a change to
the kernel's contract starts with a revision of the kernel design note.

| # | Slice | Rows | Acceptance tests | Needs |
|---|---|---|---|---|
| 34 | **What an open chat runs on**: its account, model and thinking level, in the header and the settings | 60 | The header names the account and the model of the instance that runs, also after "Continue on another account" and for a chat an agent opened. A level is offered only where the harness has one. A chat whose record is missing says "unknown", never a guess. | The kernel's session view, or a record the gateway keeps of the opens it forwards; the slice settles which |
| 35 | **The agent's work as it happens**: text in parts, thinking, and what sub-agents and background tasks do | 61 | A recorded stream of parts gives the same transcript as the whole pieces. A device that connects in the middle shows the text so far, once. Parts do not fill the kernel's log. A sub-agent's calls are shown under the call that started it. | The kernel's contract; the adapters |
| 36 | **Context in use**: the adapters report it, and the header, the seat card and the chat's details show it | 14 | The figure follows the harness's own report, and drops after a compaction. A harness that reports none shows none, and says so. | The adapters; the event schema already has the content kind |
| 37 | **What waits, in the owner's hands**: queue or steer, order, edit, send now, and send again after a usage limit | 62 | A queued message is never sent as a steer. A new order is the same on every device and survives a restart. An edit of a message already handed over is refused and says so. The rule that one steer is pending at a time still holds. | The gateway's outbox; for the limit, the relay's recognition of one |
| 38 | **Aids in the client**: drafts on the device, quoting a message, links collected, jumping, the turn's time, a larger composer, retry buttons | 63, 64, 69 | A draft survives a reload and a sign-in, and is cleared when its message is stored. A device that cannot store one says so. A quote is sent as part of the text and can be told from the owner's own words. | The client only |
| 39 | **The owner's marks on a chat**: name, archive, pins, links to other chats, reactions | 63, 65, 66, 67 | A name the owner gives replaces the computed one on every device. Archiving a chat hides it, stops nothing, and can be undone. Nothing here reaches the kernel or a session. | The gateway's store. Deletion needs the kernel's contract and is not in this slice |
| 40 | **Search in chats**, for the owner and as a tool for agents | 16 | A phrase from an old message finds its chat and opens it there. An agent's search returns only chats it may read, with a bound and a cursor. A search over an index that is behind says so. | A design for which chats an agent may read; slice 15 |
| 41 | **Images and files in a message** | 13 | An image sent from the phone reaches the model and is shown in the transcript on every device. A file over the limit is refused before it is sent. A harness that takes no image has the control disabled, with the reason. | The kernel's contract; the relay, which refuses images today |
| 42 | **The Inbox's past, and notifications**: failed turns and undelivered input in Needs you, read marks, archive and undo, settings, an alert when a turn ends | 46, 74, 75 | A failed turn is one item until it is dismissed or a later turn completes. Archive hides an item on every device and can be undone; it never answers a request. Quiet hours hold back alerts and lose none of the items. No push carries content. | The gateway |
| 43 | **Settings for every device**: a new chat's defaults, the models the picker shows, and on the accounts page each account's models by name, when it last worked, and Start chat | 11, 78 | A default that can no longer be used is not applied, and the new chat says why. Hiding a model never changes a chat that uses it. | The gateway's store |
| 44 | **The owner's controls on work items**: create, priority, sort and category, archive, trash and restore, pause, upload, earlier versions | 36, 72 | Each is refused on a stale revision and changes nothing. Trash can be undone. A lost answer sends the same request again and has one effect. | The work-item service's interface; slice 29 |
| 45 | **A chat's repositories**: add one from the application, a second one in a chat, and the chat's branch and commit | 21, 70 | An added repository is used only after the owner confirms its identity. A second working copy belongs to the same session, and its removal touches no other. The branch shown is the session's own, as of a stated time. | The gateway; for the branch, the session (section 4.5) |
| 46 | **A chat's files**: what it made, changed files, pages, documents, and sharing one | 54 | A file is read through its session and never from the host. A page runs in an isolated frame with no network. A file whose session is closed says whether it can still be read. | A design first; the kernel's contract or a tool provider |
| 47 | **Connections in the application**: add, test, replace and remove one for an outside service, the home dashboard among them | 41, 44 | A credential goes from the device to its store once and is never shown back. Removing a connection ends its use by every session at once. A test that fails says which step failed. | P3 |
| 48 | **Calendar, briefings, the daily quote and the hub's inbox** | 57, 73 | Each page names its source and its time. A source that cannot be read is an error with a retry, never an empty page. The day is the device's own. | P3 |
| 49 | **Agent profiles, saved tasks and context packs** | 35 | A chat opened with a profile records the profile's revision. Editing a profile changes no open chat. Retiring one keeps the chats that used it readable. | Slices 17 and 32; the boundary with rooms |
| 50 | **Commands and skills in the composer** | 56 | The list shows what the chat's harness offers, and a command that cannot run is disabled with its reason. Text that only looks like a command is sent as text. | A design for where skills come from; perhaps the kernel's contract |
| 51 | **Voice**: dictation, and reading a message aloud | 55 | Dictated text goes to the composer and is never sent by itself. With the service down, the button says so and typing is unaffected. | A service |
| 52 | **A terminal on the owner's machine** | 53 | It opens only from a signed-in device, after the passphrase, and ends with the device's login. No agent can reach it. A connection that returns shows the same shell. | A design first: it is outside the kernel's containment |
| 53 | **The machine**: version and update, service health and logs, backups and disk space | 58, 59, 80 | The page shows the installed commit and the newest one. A part that cannot be read says so by name. Nothing is deleted without the owner's confirmation of a list. | The gateway; slice 27 for backups |
| 54 | **The phone app's last pieces**: biometric unlock, sharing a file, a notice of a new version | 50 | After a biometric unlock the login is the device's own and can be removed like any other. Without biometrics the passphrase works. | The native bridge |
| 55 | **The desktop's side panel and status bar** | 79 | The panel draws the same lists as their own pages, from the same stores. Folding and width are kept on the device. | Slices 25 and 31 for two of its lists |
| 56 | **Allow for the rest of this chat** | 68 | It names the tool it allows, is shown in the chat's settings, and can be taken back there. It never covers a call the policy always asks about. | The client, for Mitzo's own tools; the kernel's contract for anything native |
| 57 | **The labelling pass** of section 3.10 | 40 | The criteria on labels in slice 32. Every existing entry has one draft label or an accepted one, and the owner has reviewed the drafts. | Slice 32 |
| 58 | **The tool library**: what tools there are, which chats can call them, and building one | 45 | The list is the providers' own tables. A tool whose provider is down is shown with that reason. A tool the owner builds is a read unless it is marked as always asking. | Slice 15; P3 |
| 59 | **A design for the other engines**: the hosted sandbox backend, agent loops on other providers' interfaces, and the account kinds they need | 8, 9, 10 | A document with its own slices, reviewed and put to the owner. It says what each engine costs to admit, and what the switch would lose without it. | The kernel's contract |
| 60 | **Lists the owner manages**: timers, watched pull requests, seats | 26, 29, 30, 31 | A paused timer wakes nothing. Stopping a watch leaves the pull request's own state readable. An archived seat keeps its ledgers and can be restored. | Slices 18, 21 and 25 |
| 61 | **Agent tasks**: a list of tasks, approval of a breakdown, and a loop with a goal | 71 | To be written once the flow runner's picker (`docs/flows.md`, slice 9a) exists, for what it does not cover. | The flow runner |
| 62 | **The watch app** | 77 | It shows the same Needs-you list and count as the phone. It answers an approval by the rules of section 4.3 for a notification. | A native application; a login it can hold. The small Watch app of slice 64 only shows a notification, and needs no login |
| 63 | **An item's chats**: its lead and worker, opening and choosing them, and holding an item's work | 36 | An item names the chats assigned to it, and each chat its item. Choosing another chat is refused on a stale revision. A hold names every chat it reached and every chat it did not. | Slices 16, 21 and 22; the work-item service's interface |
| 64 | **Answering from a notification** (asked for by the owner, 2027-01-01) | 75 | The push carries no content. The reading secret cannot answer, the answering secret can only approve once or reject, and both end with the login. An answer is refused, and the phone says why, when the request expired, was answered already, or is not the one that was shown. The same answer delivered twice has one effect. With the gateway out of reach the phone says that nothing was decided; with a lost reply, that it is not known. Approve is not there before the end of the request has been on the screen, where the app's own view did not load, or on a Watch without the small Watch app; Reject is. Once the small Watch app is installed, the system's view offers Review alone on both devices. With nothing fetched there is only Review. A rejection is taken before the last part of a long text has come, and where the gateway cannot show the request. An open view that gets a second notification offers no answer, and an answer button that names another request than its notification's sends nothing. Each kind of approval the kernel can raise is approved once and rejected once from the iPhone, and approved once and rejected once from the small Watch app, which is part of this slice and is built after the iPhone part. If the owner's Watch fails one of the checks of section 4.3, its Approve moves to slice 62. **The text**, a test for each: a long command, an API body, a message and a new session's instructions come whole; a target or a warning is never cut; file contents at 50 lines and 4 KiB are shown, and one line or one byte more gives every path, the sizes and that the contents are not shown; each earlier operation that approving releases is there with its state; bidi and zero-width characters come as their codes, in a target too; a line break in the session's text cannot pass for a line of the application's; arguments that do not match the recorded digest give no Approve | The gateway, with the second change that section 4.3 names: a rejection that names only the approval, the check of the arguments' digest, and long file contents left out; the native shell. For approving a file whose contents are not shown, revision 31 in `docs/kernel.md`, which it has. For a push or another write to GitHub, a form of it in the client schema, which has none yet |

Rooms are not sliced here.

## 10. What this asks of others

None of these is agreed unless its row says so.

**Of the kernel.** Each row gives what revision 20 of the kernel design
note says, which is accepted. Rows marked "decided" are the owner's own
decisions, recorded in that revision.

| Ask | Why | In revision 20 |
|---|---|---|
| The application's service may read the events, without content, of **every** session | The inbox delivers to any session, and a room's members are opened by the owner | Decided by the owner, the other way: the gateway forwards each session's state events to the service. No kernel change, and no read rule widens (section 3.4). |
| A filter on reading and subscribing, by session and by group of event | Section 3.3 | In the client interface |
| A read of each session's current state, with the cursor it is as of | Section 3.3. | Named, not yet specified |
| How the gateway's owner credential and the services' credentials are provisioned | Section 3.4 | Stated as requirements: one credential for each caller, made at the owner's machine by a local kernel command, and replaced by adding the new one before removing the old. The gateway's owner credential is not a device's login. The mechanics are the build's. |
| The fresh start kind built, and a rule for which roles may restart a session with a seed | Section 4.6 | The fresh start kind is completed. Decided by the owner: a named service may send one restart, a fresh start with its own seed, only for a session configured for it and with no turn running, cancelling or waiting, and never replacing what the owner has pending. Which build implements the fresh start kind first is not set. |
| A steer refused while an earlier steer in the same turn is unread | Sections 4.5 and 5.1 | Adopted: the kernel refuses a steer while an earlier steer of the turn is pending, which is from its acceptance to its first outcome. The two holders only wait, and send the next message on any outcome of the first or at the turn's end. |
| Budget and credential refusals visible in the log | Section 4.9 | Adopted: events the owner's client reads, with reasons for a refused, forbidden or expired credential and for a limit reached, with its reset time when the provider gives one |
| Compaction decoded | The context figure in sections 4.5 and 4.6 | Defined as content the harness reports. Decoding it is codec work that is not yet scheduled. |
| An approval held for its whole policy time, checked on the pinned harness | Section 4.3 recommends a day | Answered: the admission suite holds an approval for a stated time, and a manifest's approval expiry may be set no longer than the hold its admission showed to work. So a day's expiry needs a day's hold at admission, and a first admission on a shorter hold caps the expiry at that. |
| A statement of whether the owner's own chats may run before the release gate | Section 8.1 | Decided by the owner: yes, for a prototype manifest that has passed every suite but the network one, with no network but the model relay. The release gate does not move. |
| A way to learn whether a command was admitted without sending it again | Section 5.1: a row left "delivery unknown" | Adopted: every event that a command's step wrote carries the command's ID |
| The manifest's tool table carries each Mitzo tool's "loaded up front" mark, and the launch plan loads the others on demand where the harness can | Rule 4 of section 3.11 | Not there. Slice 15 adds it, under the conditions in section 3.11. The first of them is met: under its Claude Code 2.1.322 profile, the relay lets through the `tool_reference` blocks a search returns. Not yet looked at for Codex. |
| One owner command that stops every session | Sections 3.8 and 4.5 | No single command; one that fenced new work as well would need its own decision. A restart that only stops names the instance it ends in place of the session revision, so a busy session cannot outrun it. "Stop all agents" is a batch of those, one for each session, each with its own answer: best effort, and not a fence (section 4.5). |

**Of the orchestrator.** Its commands and events reachable by the gateway;
its "needs the owner" items as events; the one line on wakes in section
5.2; and that a pipeline's agent stage hands its wake to the inbox by run
and stage, as section 5.1 describes, and submits no turn itself. The
hand-over, cancel and removal wording of section 5.1 is agreed with the
orchestration proposal's author.

**Of the work-item service.** Nothing new now. To be lifted out of today's
app, cleaned up and migrated, before the switch (sections 3.6 and 8.4).

**Of custody.** The orchestration proposal has the model credentials'
custodian inside today's app. It needs a home that outlives today's app
before the switch.

## 11. What this deliberately does not design

The rooms. The orchestrator. The kernel's network relay and the agents'
GitHub principal. Each outside-service provider. How the phone reaches the
owner's machine, which stays as it is today. A visual design: the phone
study's mockups are the starting point for sections 4.2, 4.5 and 4.6.

## 12. Decisions for the owner

The owner decided all of these on 2026-12-11, as the seat that sequences
this work relayed it. The last column records each decision. He added two
requirements in the same message: the feature-parity criterion and the
work items' migration (section 8.4), and a production database (section
3.5). On 2026-12-14 he changed decision 1: the application lives in this
repository (section 3.9).

| # | Question | Options | Recommendation | Decided |
|---|---|---|---|---|
| 1 | Where does the application's code live? | (a) A new repository; (b) this repository; (c) today's app's repository | **(a)**. Section 3.9. | **Changed on 2026-12-14: (b).** Under `apps/`: the gateway a crate of the Rust workspace reusing the kernel's client library, the client a phone-first web app. The kernel never depends on `apps/`, and changes only to `apps/` skip the macOS containment jobs. Section 3.9. |
| 2 | One application process or two? | (a) A gateway that holds the owner's credentials, and services that do not, each with its own store; (b) one process and one store, with a rule in the code | **(a)**. Section 3.4. | As recommended |
| 3 | What is the client? | (a) One web client for phone and desktop in a thin native shell; (b) a native phone application and a web client | **(a)**. Section 4.10. | As recommended |
| 4 | Home and navigation. | (a) Four tabs, Needs you first, chats grouped by who they answer to; (b) one home list with what needs the owner pinned on top | **(a)**. Sections 4.1 and 4.4. | As recommended; since 2026-12-30 the tabs are the ones of today's application (section 4.1) |
| 5 | How long does an approval wait? | (a) Two minutes; (b) fifteen minutes; (c) twenty-four hours; (d) no limit | **(c)**, as the kernel's policy value, with expired approvals kept and "Ask again". Section 4.3. | As recommended |
| 6 | A seat at its context limit. | (a) The same session with a fresh context; (b) a new chat for each term | **(a)**. Section 4.6. | As recommended |
| 7 | Timers and wakes. | (a) One-shot wakes are inbox rows in the application, everything recurring is a pipeline, and seats drop their check-in on a clock; (b) the same, and seats keep a recurring check-in as a pipeline; (c) every wake is a pipeline | **(a)**. Section 5.2. The line between a wake and a pipeline is already agreed between the two documents; what is asked is the check-in. | As recommended |
| 8 | The prototype and the order of flows. | (a) Needs you, chats, work items and pipelines first, with the Pipelines tab built once and here, then the order in section 8.3; (b) a different first set or order | **(a)**, and he corrects the list of flows. Sections 4.8 and 8. | As recommended |
| 9 | Where does the work-item service run? | (a) Inside today's app while both run, lifted out before retirement; (b) lifted out first | **(a)**. Section 3.6. | As recommended |
| 10 | When is today's app retired, given chats on another harness? | (a) When the kernel carries chats on a second harness, which the note has in version 1; (b) without it; (c) kept for that alone, with no end date | **(a)**. Section 8.4. | **Amended.** Not on the second harness. He switches only when the new application has the same functions as today's app, by the checklist of section 8.4. |

Three things are recommended and not asked, because each is easy to reverse:
the owner's first message during a turn is a steer and later ones wait for
it (4.5); a chat's name is computed and not written by a model (4.4); and
Stop holds a session's inbox (4.5).

### 12.1 Two decisions that moved here from the orchestration proposal

The hand-over of a pipeline's wake to the inbox is specified in one place,
section 5.1 of this document. So the two decisions that turn on it are
asked here and not in the orchestration proposal, which points to this
section. They are that proposal's questions, rehomed, and are lettered so
that they are not counted among the ten above.

| # | Question | Options | Recommendation | Decided |
|---|---|---|---|---|
| A | When is a pipeline's agent stage finished? | (a) When the inbox has durably accepted its message; the run does not wait for the agent. (b) When the agent's turn ends; the run waits for it. | **(a)**. What (a) means is listed below. With (b) a run would wait behind anything the session waits behind, including the owner's stop, and the orchestrator would need the kernel's turn state and recovery, which makes it a second owner of the turn. | As recommended |
| B | What bounds what a woken session spends? | (a) The session's own request budget: the number the owner set when he opened the session, and can change. Every session has one, so the inbox adds no test of its own, and the pipeline's own budgets do not cap the session. (b) As (a), and a separate allowance for what one pipeline's wakes may spend in a session, which does not exist today and would have to be designed. | **(a)**. The agent stage is not offered until the inbox's limit of section 5.1 is built and passes slice 18's tests. | As recommended |

What follows from A(a), so that it is chosen knowingly:

- A run's success means the message was accepted. It does not mean the
  agent did the work.
- A turn that later fails does not fail the run, and does not count
  towards the pause after three failed runs.
- Cancelling a run or pausing a pipeline does not take back a message that
  the run knows was accepted. Removing the pipeline withdraws its messages
  not yet delivered. There is one other case: a run stopped while the
  answer to its hand-over is lost cancels that key (section 5.1), which
  can prevent a message whose acceptance the run never learned of.
- At most one message from a pipeline can be waiting for a session.

What B(a) is not, so that it is chosen knowingly:

- **A budget existing is not room left in it.** A session whose budget is
  spent refuses the turn, and the wake waits or is refused with that
  reason.
- **It is not a fixed ceiling.** The owner can change a session's budget at
  any time. A change applies from the next request, and a turn already
  submitted is not recalled.
- **It is not an allowance for a pipeline.** It bounds the session, whoever
  woke it. Nothing bounds what one pipeline's wakes spend within it. That
  is option (b).
- **It does not bound many sessions together.** Only the installation's
  daily cap does that, and the cap is off until the owner sets one.

A service can read a session's budget only for the sessions it serves. The
inbox does not need to read it.

### 12.2 Decisions recorded from the seat that sequences this work

The seat that sequences this work keeps a ledger of the owner's
decisions, each with his words and where he said them. These six concern
this document, and are recorded here so that this document is their
durable home. Each is stated as the ledger records it; the last column
says where this document follows it.

| Decision | Date | What the owner decided | Where this document follows it |
|---|---|---|---|
| A new application on the kernel | 2026-12-10 | The application on the kernel is a whole new application, with no compatibility with today's sessions, history or wire messages. The work items and the knowledge store carry over. Today's app runs until the new one covers his daily flows. | Section 1; section 8.4 |
| Today's app retires at parity | 2026-12-11 | Today's app is retired only at feature parity, not when the kernel carries a second harness. This amends decision 10. | Decision 10; section 8.4 |
| A production database | 2026-12-11 | The application's stores do not rely on a single-file database alone: a production database is in the plan. | Section 3.5; slices 1 and 27 |
| Work items and ledgers before the switch | 2026-12-11 | Before the switch, the work items and the seats with their ledgers work in the new application, and the work items are cleaned up and migrated. | Sections 3.6, 5.3 and 8.4; slices 28 to 31 |
| The application in this repository, in Rust | 2026-12-14 | The gateway, in Rust, and the client live in this repository, under `apps/`. The kernel never depends on `apps/`, and pull requests that change only `apps/` skip the macOS containment jobs. The client is a port of today's frontend with a new data layer, following the frontend audit's rules. The rooms design waits for the public copy of the kernel design note. | Decision 1; sections 3.9 and 7.2 |
| Engines and accounts at parity | 2026-12-14 | Parity includes the hosted sandbox backend and agent loops on other providers' interfaces, OpenAI's especially, with every kind of account; an adapter for Google's Gemini interactive interface comes later. The knowledge store's upkeep is an agent turn on an inexpensive model in version 1, with a further option in version 2. That is option E2(b) of revision 21 of the kernel design note, which the owner accepted that day on condition of a clean final review, and which then landed in his private workspace at commit 9c485aec. | Sections 3.10, 4.9 and 8.4 |
| Rules for the tools agents get | 2026-12-26 | Names by area and action; few tools, each for a whole task; short descriptions; about five tools loaded up front and the rest found by search; short results, with long output in a file; the table evaluated on real tasks. | Section 3.11; slice 15 |

## 13. Not decided here, and not verified

- **Nothing this document designs has been run.** It was written from the
  kernel design note, the orchestration proposal, the three studies and this
  repository. The two statements about what Claude Code 2.1.322 does with
  tools (section 3.11 and its row in section 10) are from runs against a
  local stub, with no model call.
- **Open in the rules for tools (section 3.11).** How a provider puts output
  that is stored nowhere into a file the session can read is not designed.
  The numbers its test uses (300 characters, 8,000 bytes, five tools) are
  starting points, not measurements. Whether an agent finds the tools that
  are not loaded has not been tried with a model, and has to be before slice
  15 switches loading on demand on.
- **This document follows revision 20 of the kernel design note**, accepted
  by the owner on 2026-12-11, at commit 2e4f6ef0. Its author read revision
  19's sections on what version 1 is, turns and sessions, admitting a
  command, the policy, events and clients, and the launch manifest; and
  from revision 20 the owner's decisions, the answers to this document's
  questions, and the passages on the stale check, the start kind, steers,
  a restart that names another account, the approval expiry and the
  prototype. It did not read the rest of revision 20, the note's
  experiments, or its network section in full.
- **The kernel's client schemas are merged** (`schemas/client/v1`, pull
  requests 35 and 65, with later additions), and the Judge's reference
  model is being built one section of the table at a time. The command
  and event names here are the note's. What section 3.3 says about
  filters, cursors and the read of current state was checked against the
  event interface's builder while this was written, not against the
  merged schemas line by line; where they differ, the schemas govern.
- **The line on wakes in section 5.2 is agreed with the orchestration
  proposal's author**, and that proposal's pull request states the same
  test. The two things the documents had left to the owner are decided:
  seats drop their check-in on a clock, and the Pipelines tab is built
  once, in the new application, first.
- **Every point this document put to the owner is decided**, and this
  document now follows each:
  1. *How a public document may refer to the kernel design note.* Decided
     by the owner on 2026-12-11: a public document cites the note as text,
     by revision and commit, and by section where it needs one, until the
     public copy of the note exists. That copy has landed (pull request
     58, `docs/kernel.md`), and it is now the copy
     of revision 32, which this document cites by section.

  Three more were decided in revision 20 of the kernel design note:

  2. *Whether the application's service may read state events for every
     session.* Decided: no; the gateway forwards them (section 3.4).
  3. *Whether the owner's own chats may run before the kernel's release
     gate.* Decided: yes, on the conditions in section 8.1.
  4. *Whether a service may restart a session with a fresh seed.* Decided:
     yes, narrowly (section 4.6).
- **The last two were decided by the owner on 2026-12-11** as well: the
  Pipelines tab is built once, in the new application, first (section
  4.8); and seats drop their check-in on a clock (section 5.2).
- **The checklist of section 8.4 is not an inventory.** It was drawn from
  the three studies (the capability audit, the server survival map and the
  study of its use on the phone) and from the tools today's app gives its
  agents, not by walking today's screens. Some rows (6, 12, 18, 19, 22 and 57) come from
  the audit's and the survival map's reading of today's code. Rows may be
  missing. It is the owner's and the seat's to correct, and it is the
  criterion for the switch. Its column of daily use is inferred, partly
  from how much of today's code changed, not measured, and waits for his
  word (section 8.4.1).
- **The rows of that checklist marked "to slice" need the owner's word**:
  for each, whether it is built or dropped. Three of them are not that
  question: today's other engines (rows 8 and 9) and every kind of account
  (row 10). The owner decided on 2026-12-14 that the switch needs them
  (section 12.2). They are still to slice, and must be built.
- **The knowledge store's interface is designed and not specified**
  (section 3.10). The backend's operations, the audience rule and the
  conformance suite are stated; the shape of an entry, of a query and of
  a provenance record are left to slice 32. Whether a semantic index is
  added to the Markdown backend, or is a backend of its own, is not
  decided. The prior art is in the owner's private workspace and was
  described here, not copied.
- **The onboarding path is designed from the owner's request, not from
  watching anyone use it** (section 4.12). Nobody has installed the new
  application, and the installer it assumes does not exist yet. How long
  each step takes is not measured.
- **Revision 21 of the kernel design note has landed, and so has its
  public copy.** It merged in the owner's private workspace at commit
  9c485aec, was amended on 2026-12-17, and supersedes revision 20.
  Revision 22, accepted on 2026-12-26, adds the network writes.
  Revision 23, accepted on 2026-12-30, changes what a revocation and a
  change of mode name. Revision 24, accepted the same day, gives tool calls
  and their results limits of their own and lets an API key be added from
  any device. Revision 26, accepted on 2026-12-31, lets one be replaced or
  removed from any device. Revision 27, accepted on 2027-01-01, lets an
  account whose file is damaged be removed from any device too.
  Revision 25, accepted the same day, adds the reply as it is written, the
  thinking and sub-agents' work, a limit for a write at a stop and an
  installation ID. Revision 31, accepted after it, lets an approval be
  answered from a notification. Revision 32, accepted last, lets one edit
  name several files, and `docs/kernel.md` is now its reviewed
  copy. The decision
  on the knowledge store's upkeep (section 12.2) is an option of revision 21, E2(b).
  This document was written against revision 20. Its citations by
  section number still find the same sections, and where revision 21
  changed a rule this document relies on, the copy governs: for example,
  a service's sessions are now named by the owner's recorded grants
  (kernel section 3.5), not by configuration, and approval expiry is set
  per tool (kernel section 3.8). A pass over this document against
  revisions 21 and 22 has not been made. For revision 23, only the
  passages that say what a command names were checked (section 3.2). For
  revision 24, only the passages on approval cards (section 4.3) and on
  adding an API key (section 4.9) were. For revisions 26 and 27,
  only the passage on replacing and removing one (section 4.9) was. For
  revision 31, only the passage on answering from a notification (section 4.3)
  was. For revisions 25 and 32, none was. Slice 35 follows in a change of its
  own. The passage on approval cards (section 4.3) does not say yet that the card for a file edit lists every path
  the edit names, and where each moved file goes, as revision 32 requires
  (kernel section 3.12, `EV-edit-paths`).
- **That a seat's decisions and incidents become updates on its work item**
  is this document's reading of "the ledgers must work". The owner asked
  that they work, not how they are stored.
- **Where the code lives is decided; two things about it are not**
  (section 3.9). Where the services process sits under `apps/`, and its
  language, are not named; the decision names the gateway and the client,
  and `apps/maintenance`, the third process, is the maintenance client of
  section 3.10, not the services process. And how a scripted kernel built
  on the Judge's reference model lives under `apps/` without the candidate
  building its judge is not worked out (section 9, wave 1). The CI change
  that lets application-only pull requests skip the macOS containment
  jobs has landed (pull request 72).
- **The database's details are not chosen**: its version, how it is backed
  up, and when it moves off the owner's machine. Section 3.5 names
  PostgreSQL and the roles, and nothing has been measured.
- **How a session comes to be named for the application's service in the
  kernel's configuration** is not specified, for a seat or for a worker.
  The note says only that configuration names sessions one by one. Until
  it is, the service's one restart reaches no session, and every fresh
  context is the owner's tap (section 4.6). The kernel's own state events
  do not depend on it: the gateway forwards them.
- **Three rules came from independent reviews of the rooms design** and
  were taken here because they are the inbox's and the gateway's to keep:
  a check before every delivery attempt, one identity for the owner's post
  in a room, and a stop as one recorded request (sections 4.5, 5.1 and
  5.4). The same review refined two of them: an attempt's three recorded
  moments, with a hand-over that checks again; and a stop that is complete
  only when the kernel reports each session quiesced, whatever its
  commands answered. This document's author has those refinements from the
  rooms design's author and has not read the review itself.
- **Holding the owner's second message until his first steer has an
  outcome** began as this document's own rule and is now the kernel's: it
  refuses a second steer while one is pending (section 4.5). The note's
  account of what the harness does with steers was captured against a stub
  model and not the real one.
- **The work-item service's interface was not read.** This document relies
  on the statement, in the kernel design note, that every change names an
  expected revision and carries a request ID.
- **The owner's daily flows are inferred**, not measured. Today's app has no
  counters for them.
- **The phone study's mockups were not opened**, and the study itself says
  they were not checked visually. Its descriptions of them were used.
- **The rooms design was not read in full.** Its tool names (its section
  3.4) are cited by section 3.11, and its threads (its section 3.8) by
  sections 4.5 and 5.4, which were written together with it. The rest of
  section 5.4 restates the boundary its author sent.
- **An approval held for hours has not been tested on the pinned harness.**
  Section 4.3's recommendation depends on it, and a manifest's expiry can
  be no longer than the hold its admission ran.
- **That every session has a request budget, always a number**, is revision
  20's answer to this document's question. This document's author read the
  answer, not the budget rows it rests on. Decision B and section 5.1 rest
  on it.
- **The two ways into services are named, not specified** (section 3.4):
  the gateway's channel and the orchestrator's hand-over interface. What
  each carries is listed, and each caller is authenticated. How the two
  credentials are made, stored and replaced is left to slice 1 for the
  gateway and slice 18 for the orchestrator.
- **Sizes are not estimated**: the two stores, the derived indexes, and how
  many devices one gateway serves.
