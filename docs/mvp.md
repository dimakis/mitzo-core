# The first two milestones: MVP 1's exit and MVP 2

This document turns section 8 of [the application's design](app.md) into
two milestones with an exit list each. It designs nothing new. It says what
must be true, where each line stands, who owns it, and what has no owner.

- **MVP 1** is the prototype of [section 8.2](app.md#82-the-prototype):
  the smallest application the owner uses every day beside today's app.
- **MVP 2** is what makes him switch for daily coding: section 8.3's flows
  5 to 8, and the daily functions of section 8.4 that MVP 1 leaves out.
- **The switch** stays as section 8.4 says: every row of the parity
  checklist covered or dropped. MVP 2 is not the switch.

Statuses were read on 2026-12-17 from `main` at `fe18d8e` and from the open
pull requests, not from running anything. Owners are named by role, as the
seat's workers ledger records them; the seat keeps the mapping to chats.
Section 6 lists what this document did not verify.

## 1. How to read the status column

| Status | Meaning |
|---|---|
| **merged** | On `main` |
| **open #N** | A pull request exists and is not merged |
| **in flight** | A worker is assigned and has no pull request yet |
| **none** | Nobody owns it |
| **owner's step** | Only the owner can do it: a setting, an approval, a run on his Mac |

A line is done when its test passes on the owner's installation, not when
its pull request merges. Nothing below has passed that test yet.

## 2. MVP 1: the exit list

MVP 1 is done when every line below is true. Lines marked **(proposed
out)** are in section 8.2 today, and decision 1 asks to move them to MVP 2.

### 2.1 The stack runs on the owner's Mac

| # | Must be true | Status | Owner |
|---|---|---|---|
| 1.1 | `mitzo-kerneld`, `mitzo-gateway` and PostgreSQL run on the Mac from release builds, kept up by launchd, with the gateway serving the client | Daemon (#69), gateway (#71) and client serving merged. The install script and launchd definitions are in open #100, written for the memory-maintenance shadow run only. An installation for chats: **none** | Shadow-run installer for #100; chats' installation: **none** |
| 1.2 | `kerneld.json` can name the services the installation uses | open #98 | Shadow-run installer |
| 1.3 | The end-to-end smoke runs the real binaries together on every pull request (Linux) | open #85 | PR shepherd; owner's bypass merge (`.github/`) |
| 1.4 | The smoke opens a real contained session on macOS, survives a daemon restart and closes it with no process left | open #96 (contains #85) | PR shepherd; **owner's step**: one `scripts/smoke.sh` run from a Mac terminal |
| 1.5 | The phone reaches the gateway, over the route today's app uses | Not designed (parity row 50) | **none** (decision 3) |

### 2.2 A real model, on the owner's personal Claude account

The kernel note (section 4.6) lets a prototype carry the owner's own
sessions before the release gate, on three conditions: its manifest has
passed every admission suite but suite 3 (network), its sessions have no
network but the model relay, and it is marked a prototype.

| # | Must be true | Status | Owner |
|---|---|---|---|
| 2.1 | The admission suites run in CI on macOS for the pinned Claude Code (2.1.322) | open #76 | PR shepherd; owner's bypass merge (`.github/`) |
| 2.2 | The suites are code-owner protected (decision D11, option A) | open #52 | Backlog shepherd; owner's bypass merge |
| 2.3 | Suite 6's last row, a planting that survives a restart (`6.self-planted.restart`), is on `main` | open #54: needs a real port onto `main`, after #52; a port worker is proposed, not started | Backlog shepherd, then the proposed port worker |
| 2.4 | One full run passes suites 1, 2 and 4 to 8 for that harness under the profile. Run 49342628694 passed 48 of 48 for suites 4 to 6 on #48's branch, before #49 and #54. Suite 2's Claude Code profile test is marked ignored in CI (`crates/relay/tests/claude_code_capture.rs`), so its content is not covered | Partly | **none** to assemble the evidence (decision 2) |
| 2.5 | The manifest is marked a prototype, and a session under it has no proxy port and no network profile | No field or check found on `main` that marks a manifest a prototype. The network port is not started by the binary yet (#47), which holds today by absence, not by a check | **none** |
| 2.6 | The approval expiry is no longer than the hold suite 4 showed to work (kernel note, section 4.6) | Suite 4 holds 150 seconds (`crates/admission/src/suite4.rs`); `mitzo-kerneld` sets one hour (`approval_expiry_ms` in `crates/kerneld/src/main.rs`); the application chose a day (decision 5 of `app.md`). Nothing ties the two | **none** (decision 2) |
| 2.7 | The manifest's tools include the shell and file edits, so a chat can run tests and make local commits in its working copy | Containment of the shell is merged (#83, #92, #93). The smoke uses `read`; the shadow run uses `read` and `write` | Slice 13's worker, with 1.1's installer |
| 2.8 | The model relay forwards a real Claude Code session to Anthropic's API | Relay merged (#33, #37, #63); the daemon starts it for each session (#92). Never run against the real API. The first real run is the shadow run, on Haiku | Shadow-run installer; **owner's step**: the run |
| 2.9 | The owner's personal Claude account is enrolled (`account enrol --kind anthropic-oauth`) | Enrolment merged (#82). There is no refresh: an expired credential must be enrolled again. Which credential to enrol, and how long it lasts, is not verified | **owner's step** |

### 2.3 Chats on one account

| # | Must be true | Status | Owner |
|---|---|---|---|
| 3.1 | The chat list, a chat's transcript resumed from its cursor, write, steer, answer an approval, Stop, refusals in words | open #101 | Client chat-screen worker |
| 3.2 | The list read from the kernel's current state, not folded from the log | open #99 (draft; needs `main` merged after #95) | Gateway state-reads worker |
| 3.3 | Opening a chat: the sheet, the account and model, a working copy of its own (slice 13) | in flight | Slice 13's worker |
| 3.4 | One steer at a time, messages waiting behind it, held messages taken back, Stop's hold (slice 10, gateway side) | in flight | Slice 10's worker |
| 3.5 | Changing Ask, Agent and Auto from the chat's header | Kernel side merged (#62). Client: not in #101 | **none** |
| 3.6 | Closing a chat | Kernel side merged. Client: not in #101 | **none** |
| 3.7 | A long chat opens at its end and pages backwards (slice 9) | Not in #101 | **none** |

### 2.4 Needs you, approvals, notifications

| # | Must be true | Status | Owner |
|---|---|---|---|
| 4.1 | Needs you from the kernel's rows (slice 7) | in flight | Needs-you worker |
| 4.2 | Approval cards that last and stay listed, with "Ask again" (slice 8) | in flight. How long they last is line 2.6 | Needs-you worker |
| 4.3 | A notification on the phone for each item, withdrawn when answered (slice 14) | in flight for the logic. The push channel needs the phone shell (1.5) | Needs-you worker; the push channel: **none** |

### 2.5 Work

| # | Must be true | Status | Owner |
|---|---|---|---|
| 5.1 | The Work tab: tree, search, an item's page, edits with expected revisions (slice 3) | in flight, against a stub | Slice 3's worker |
| 5.2 | The Work tab reads and writes the real work-item service, inside today's app | How the gateway reaches that service, with which credential, is not designed | **none** |
| 5.3 | Agents read and update work items (slice 16) **(proposed out)** | Needs Mitzo tools dispatched to a provider. `mitzo-kerneld` refuses them: "this build has no provider connections for Mitzo tools" (`crates/kerneld/src/session.rs`). The services process does not exist | **none** |

### 2.6 Pipelines

| # | Must be true | Status | Owner |
|---|---|---|---|
| 6.1 | The Pipelines tab against the orchestrator's commands and events (slice 4) **(proposed out)** | No slice of the orchestrator ([orchestration.md](orchestration.md), section 10) is built. The background workload that runs on the kernel today is the maintenance client, not a pipeline | **none** |

### 2.7 What MVP 1 lacks, in one list

Nobody owns: the chats' installation (1.1); the phone route and push (1.5,
4.3); assembling the prototype manifest's evidence (2.4); the prototype mark
(2.5); the approval expiry against the hold (2.6); mode change, close and
paging in the client (3.5 to 3.7); the Work tab's route to the real service
(5.2). Lines 5.3 and 6.1 have no owner either; decision 1 proposes moving
them out.

The owner's own steps: the bypass merges of #52, #76 and #85 (all under
`.github/`), one `scripts/smoke.sh` run, the shadow run, and enrolling his
personal account.

## 3. MVP 2: switching for daily coding

### 3.1 What it is

MVP 2 is done when the owner does his daily coding in the new application:
a seat with workers takes a task from a work item to a pull request,
watched to merge, on two accounts with their usage shown, with the outside
reads he uses daily. It covers section 8.3's flows 5 to 8:

| Flow | MVP 2 covers |
|---|---|
| 5. Two or more model accounts, with usage | The picker and accounts page (slice 24): spent budget and refused credential in Needs you, "sign in again", "continue on another account", the daily cap |
| 6. A seat with workers | Seats, the open-worker card, the session inbox, questions, fresh context (slices 15 to 23), and the seat's ledgers (slice 31) |
| 7. Coding that ends in a pull request, watched to merge | Fetch and push through the network relay as the agents' own GitHub principal; the pull-request watch (slice 25); the merge view (slice 26) |
| 8. Outside services | The provider framework, and the read providers decision 7 names; anything that writes outside always asks |

And the parity checklist's use-1 rows (open #84) that neither MVP 1 nor
flows 5 to 8 cover:

| Row | Function | In MVP 2 as |
|---|---|---|
| 5 | An agent's question to the owner | Slice 20, in the seat track |
| 14 | Context in use, and compaction | Slice 9's header figure; decoding compaction is kernel codec work, not scheduled |
| 38 | Published knowledge in a session's instructions, and read by agents | Slice 17 |
| 50 | The phone app: installed, push, biometric unlock, the route | Its own slice, unless MVP 1 already did it (decision 3) |

Plus 5.3 and 6.1 above, if decision 1 moves them here.

MVP 2 leaves out: Codex and other engines (decision 6), rooms and review by
another model family (decision 8), the work items' migration and the
production database's operations (slices 27 to 30), and every use-2 and
use-3 row. Each stays in section 8.4, required for the switch.

### 3.2 The critical path

```
G1 agents' GitHub App ──► N3 real-App token experiment ──► N4 network port live in sessions ──┐
N1 land #47 (git reads) ─────────────────────────────────► N4                                ├─► N8 suite 3 ──► N9 network prototype admitted ──► a chat pushes and opens a PR
N2 kernel note: write rows, token renewal, suite 3 ──► N6 kernel + Judge write rows ──► N7 push and PR grammar ──┘
P1 services process ─┐
P2 provider connections in kerneld ─┴─► P3 services as a provider ──► seats, inbox, work-item tools, outside reads
```

Four things set the date, and each is serial inside itself:

1. **The network relay** (#47, open). It forwards `git` reads for granted
   repositories and refuses every push with `writes_not_enabled`. The
   binary does not start its network port yet (enrolment frame v2). The
   `gh` grammar, redirects and npm are not in it.
2. **The agents' own GitHub principal.** The kernel note (section 4.7)
   requires it: agents act on GitHub as a GitHub App, never with the
   owner's token, and merge, ruleset and secret routes are refused. No App
   exists, so experiment E1 ran from GitHub's documentation only. The same
   principal removes the owner's bypass-merge bottleneck (his decision of
   2026-12-09): every agent pull request is authored by the owner, the only
   code owner, so code-owner review cannot be satisfied and he merges
   protected paths with an administrator bypass. With agents pushing as the
   App, his approving review is real and no bypass is needed. Today's app
   can adopt the App before the kernel can (slice G2).
3. **The network admission suite (suite 3).** Its read rows are listed in
   the kernel note. Its write rows wait for the relay's rows for held
   effects (hold, raise the operation, dispatch, reconcile), token renewal
   within a session, and the rule for a client held while the owner is
   asked, which Claude Code's shell timeout limits (experiment E3). None is
   designed. Until suite 3 passes, the release gate stays shut, and the
   prototype exception does not allow network (decision 4).
4. **Tool providers in the kernel's core** (wave 3 of section 9). The
   kernel library models provider dispatch; the daemon has no provider
   connections, and the services process that would be the provider does
   not exist. Seats, the inbox, questions, work-item tools, knowledge reads
   and every outside service wait for it.

The longest chain is N2, N6, N7, N8 and N9: a kernel design revision, then
its rows in the Judge and the kernel, then the push grammar, then the
suite. Start N2 first.

### 3.3 Slices

Each fits one working session and ends with tests that pass in CI with no
model call, as in section 9. **Runs** says what it waits for; slices with
nothing in that column can start now and run in parallel. Slice numbers
of section 9 are kept where a slice is already there.

**Track G: the agents' GitHub principal**

| # | Slice | Runs | Acceptance tests |
|---|---|---|---|
| G1 | **The App.** The owner creates a GitHub App on his account and installs it on the repositories agents work in. Permissions: contents and pull requests write; checks, actions and metadata read; no administration, no secrets, no workflows. Its key is enrolled with the kernel's custodian and never leaves it | **Owner's step**; decision 5 | The installation exists with exactly those permissions. A token minted from it cannot change a ruleset, a branch protection or a secret, and cannot merge a pull request whose required review is missing (checked against GitHub once, by hand, and recorded). |
| G2 | **Today's agents as the App**, in today's app's repository and on its host: pushes, pull requests and review replies made as the App; branch protection on this repository requires the owner's code-owner review, and no agent credential can bypass it | After G1; a request to today's app's seat | A protected-path pull request opened by an agent merges after the owner's approving review with no bypass. The agent's credential is refused an administrator merge. The merge gate's checks are unchanged. |

**Track N: the network relay and suite 3**

| # | Slice | Runs | Acceptance tests |
|---|---|---|---|
| N1 | **Land #47**: `git` reads through the relay | Now | #47's tests: the real `git` client clones, fetches and lists a granted repository through a stub upstream; a repository outside the grant, another authority, a mismatched name and a push are refused; no secret in the log. |
| N2 | **Kernel design revision: network writes.** The relay's rows for a held effect, token renewal by the re-enrolment frame, the held-client rule against the harness's shell timeout, the class of each write, and suite 3's rows in full | Now; a design document with an independent review, accepted by the owner | Every write the push and pull-request grammars allow has a row, a class and an approval route. Every suite 3 row cites a section. The owner has accepted it. |
| N3 | **Experiment E1 with the real App** | After G1 | Recorded, each against GitHub: how long minting takes; whether the repository limit holds for REST, GraphQL and `git`; whether the token reads public repositories outside the installation; revocation; renewal before the hour. The kernel note's open questions for E1 each have an answer or a stated gap. |
| N4 | **The network port in a session**: enrolment frame v2; the custodian mints a session's token at open and renews it; the launcher sets the proxy and the certificate variables (`GIT_SSL_CAINFO`, `SSL_CERT_FILE`, `NODE_EXTRA_CA_CERTS`) | After N1 and N3 | A contained session clones a granted repository through a stub. A token is replaced before its expiry with a fetch in flight, and the fetch completes. The token is in no argument, environment, file or log the session can read. A session whose manifest names no network profile has no proxy port. |
| N5 | **The `gh` read grammar**: REST, GraphQL by document digest, listed redirect hosts | After N1; parallel with N4 | Captured `gh` 2.104 commands for viewing pull requests, checks and run logs pass through a stub. An unlisted GraphQL document is refused. A redirect is followed as a GET, without the token, at most three hops, to listed hosts only. |
| N6 | **The write rows in the Judge and the kernel** | After N2 is accepted | Judge scenarios for each new row pass on the reference model, and each planted bug is caught. A held push is raised as one operation, approved, and dispatched once. A kill at each step reconciles with no push repeated. |
| N7 | **The push and pull-request grammar**: `git` receive-pack with a cap per push; `gh` create a pull request, comment, reply to a review | After N6 and N5 | A push to a granted repository is held, asked, and forwarded once. A refused push gets a refusal for each ref in `git`'s own report. Merge, ruleset and secret routes are refused whatever the approval says. A credential that can carry administrator rights is refused at enrolment. |
| N8 | **Suite 3** in `crates/admission`, under the profile, on macOS, with the pinned `gh`, `git` and `npm`; npm install scripts off and the exception list empty | After N4, N5 and N7 | Every row of N2's suite 3 passes for Claude Code. A narrowed run is reported partial and not admitted. |
| N9 | **A network prototype admitted** (decision 4), and the first real pull request | After N8 and the MVP 1 manifest | On the owner's Mac, a chat clones a repository, commits, pushes a branch and opens a pull request, authored by the App, with every write asked. |

**Track P: tool providers and seats**

| # | Slice | Runs | Acceptance tests |
|---|---|---|---|
| P1 | **The services process**: the rest of slice 1, under `apps/`, with its own PostgreSQL role and the gateway's channel | Now | Slice 1's checks of roles and rights, for services: it cannot load the owner's kernel credential or his GitHub login, and its role has no right on the gateway's schema. |
| P2 | **Provider connections in `mitzo-kerneld`**: `providers` in `kerneld.json` (as #98 does for services), the `provider:<name>` caller, dispatch of Mitzo tool calls with the provider deadline | Now | Against a stub provider through the real daemon: a tool call is dispatched once, by operation ID. With the provider down, the call is denied as the kernel specifies and the turn goes on. After a daemon restart, no call is dispatched twice. A tool not in the table cannot be called. |
| 15 | Services as a provider | After P1 and P2 | Section 9. |
| 16 | Work-item tools, and their route to the real service (MVP 1 line 5.2) | After 15 | Section 9. |
| 17 | Knowledge | After 15 | Section 9. |
| 18 | The session inbox | After 15 | Section 9. |
| 19 | Messages between agents | After 18 | Section 9. |
| 20 | Questions to the owner | After 18 | Section 9. |
| 21 | Seats and the seat card | After 18 | Section 9. |
| 22 | Opening a worker | After 21 | Section 9. |
| 23 | Fresh context in place | After 21; needs how a session is named for the service (section 13 of `app.md`) | Section 9. |
| 31 | A seat's ledgers | After 21; with slice 29 for the seat's work item | Section 9. |
| P3 | **Outside reads**: one provider for each read source decision 7 names, each with a named network profile, results bounded | After 15 | Against a stub source: a read returns bounded content with its source named; a write is absent from the tool table; an unreachable source is an error, never an empty result; the credential is in no session-readable place. |

**Track A: accounts, and the pull-request flow's views**

| # | Slice | Runs | Acceptance tests |
|---|---|---|---|
| 24 | Accounts and usage | Now (the relay reports to the kernel: #63) | Section 9. |
| 25 | The pull-request watch | Now against a stub; used after N9 | Section 9. Its credential is a token of the App minted with read permissions only. |
| 26 | The merge view | Now against a stub; used after N9 and G2 | Section 9. A merge is made with the owner's own login, from a signed-in device. |
| P4 | **The phone shell**, if MVP 1 does not have it (decision 3) | Now | The client installed on the phone, with push for Needs you and biometric unlock, over the route today's app uses. Removing a device ends its push. |

Tracks G, P and A run in parallel with N. Within N, N1, N2 and (after G1)
N3 run in parallel; the rest is serial.

## 4. Decisions for the owner

| # | Question | Options | Recommendation |
|---|---|---|---|
| 1 | **MVP 1's scope.** Agents updating work items (5.3) and the Pipelines tab (6.1) wait on things nobody has started: tool providers, and an orchestrator with none of its slices built. | (a) Move both to MVP 2; MVP 1's Work is the tab alone, and background runs stay where they are; (b) keep them, and MVP 1 waits for wave 3 and the orchestrator | **(a)**. Neither blocks daily use beside today's app, and each would add the longest chain to MVP 1. |
| 2 | **The prototype's approval expiry.** The kernel caps it at the hold suite 4 ran: 150 seconds today. The daemon says an hour; the application chose a day. | (a) Run suite 4's hold rows once at an hour on the Mac, and set the prototype's expiry to an hour; a day follows with a day's run; (b) a day's run now; (c) accept 150 seconds | **(a)**. An hour covers a phone in a pocket; a day's run costs a day of a Mac for one row. |
| 3 | **The phone in MVP 1.** Notifications need a push channel, and the phone a route to the gateway; neither is designed (parity row 50). | (a) Port today's native shell as a second installed app pointing at the new gateway, over today's route, in MVP 1; (b) MVP 1 in the phone's browser with no push, the shell in MVP 2 | **(a)**. Without push, Needs you is a page he has to remember to open, which is the problem it exists to solve. |
| 4 | **Network before the release gate.** Section 8.1's exception allows no network but the model relay, so no prototype session can push. | (a) Extend it: a network prototype once suite 3's read and write rows pass in development tests, every write asking, merge and ruleset routes refused; (b) no network until the release gate | **(a)**, as he accepted for D3. The release gate does not move. |
| 5 | **The agents' principal.** | (a) A GitHub App on his account, its key in the kernel's custodian, adopted first by today's agents (G2); (b) a machine user with a fine-grained token | **(a)**. The kernel note prefers an App: tokens limited per session and repository, and an hour's life. Adopting it in today's app first ends the bypass merges weeks before the relay can push. |
| 6 | **Codex in MVP 2.** OpenAI is his main provider for work; Codex's manifest is held on a known gap (`6.self-planted.restart`), and there is no Codex driver in the daemon. | (a) MVP 2 on Claude Code only, Codex next; (b) MVP 2 waits for Codex | **(a)**, if most of his daily coding can run on Claude. If it cannot, MVP 2 does not move his coding, and (b) is the honest answer. |
| 7 | **Outside services in MVP 2.** | (a) Reads only: web search and fetch, and documents, calendar and mail reads; every write stays in today's app; (b) also the issue tracker; (c) all of row 41 to 45 | **(a)**. Reads are one profile each and no write rows. Writes need held effects, which N2 designs for GitHub first. |
| 8 | **Rooms and cross-family review.** Rooms (open #29) have eleven slices and no slice started. | (a) After MVP 2; cross-family review stays the manual pattern in today's app; (b) rooms in MVP 2 | **(a)**. Rooms need the inbox, seats and a second engine, all of which MVP 2 builds first. |

## 5. Keeping this current

The seat updates a line's status when the pull request that moves it
merges, and adds an owner when it assigns one. A line moves between
milestones only by the owner's decision.

## 6. Not verified

- **Nothing here was run.** Statuses are read from `main`'s tree, pull
  request descriptions and the seat's workers and merge-queue ledgers on
  2026-12-17.
- **Run 49342628694** is cited from #76's description, not re-read.
- **The prototype mark (2.5)**: a search of `main` found no field or check
  for it. One may exist under another name.
- **The personal account (2.9)**: whether Claude Code accepts the
  credential the owner can enrol, through the relay, and how long it lasts,
  are not checked. The first real run (the shadow run) will show it.
- **Tool provider dispatch**: read from one refusal message in the daemon
  and from `kerneld.json`'s fields, not from the kernel library's tests.
- **The parity rows** come from open #84. Their use values are that
  document's inference, not measured.
- **The slices' sizes** are not estimated. N2 is a revision of the kernel
  design note, and may not fit one session.
