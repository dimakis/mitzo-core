# The first two milestones: MVP 1's exit and MVP 2

This document turns section 8 of [the application's design](app.md) into
two milestones with an exit list each. It designs nothing new. It says what
must be true, where each line stands, who owns it, and what has no owner.

- **MVP 1** is the prototype of [section 8.2](app.md#82-the-prototype):
  the smallest application the owner uses every day beside today's app.
- **MVP 2** is what makes him switch for daily coding: section 8.3's flows
  5 to 8, and the daily functions of section 8.4 that MVP 1 leaves out.
  Which engine that coding runs on is decision 6.
- **The switch** stays as section 8.4 says: every row of the parity
  checklist covered or dropped. MVP 2 is not the switch.

**Every status here is a snapshot: `main` at `a0e1f04`, 2026-12-26.** It
says what was on `main` at that commit and what was not. A pull request
that merges later does not make a line wrong, and does not have to change
this document. The live status, owner and pull request of each line are in
the seat's work items, not here; section 6 says when the snapshot moves.
Owners are named by role. Section 7 lists what this document did not verify.

## 1. How to read the status column

| Status | Meaning, at the snapshot |
|---|---|
| **merged** | On `main` |
| **partly** | Some of it is on `main`, or shown somewhere other than the daily installation |
| **not merged** | Not on `main`; the owner column says who has it |
| **none** | Nobody owns it |
| **owner's step** | Only the owner can do it: a setting, an approval, a run on his Mac. Section 5 puts every one of them in one sitting |

Each status starts with one of the first three; the last two are used in the
owner column.

A line is done when its test passes on the owner's installation, not when
its pull request merges. Nothing below has passed that test yet. Lines 2.9
and 2.10 were shown on 2026-12-22 on the shadow run's installation, which is
separate from the daily one.

**Protected paths.** On 2026-12-22 the owner narrowed code-owner protection
to the containment boundary: `contract/`, `schemas/`, `crates/admission/`,
the containment suite rows and the files they rely on (among them the
suites' scripted stub model, `crates/session-harness/src/script.rs`), the
two judge files by which a merge changes what the judge enforces
(`judge/waivers/` and `judge/JUDGING_REVISION`), and `.github/` (#141).
The rest of `judge/`, and `docs/kernel.md`, merge after the normal gate;
`docs/kernel.md` still changes only by a reviewed copy of an accepted
revision of the kernel design note. This document counts an owner's merge
only for the containment boundary.

## 2. MVP 1: the exit list

MVP 1 is done when every line below is true. Line 5.3 and part of line 6.1
are in section 8.2 today, and decision 1 asks to move them.

### 2.1 The stack runs on the owner's Mac

| # | Must be true | Status | Owner |
|---|---|---|---|
| 1.1 | `mitzo-kerneld`, `mitzo-gateway` and PostgreSQL run on the Mac from release builds, kept up by launchd, with the gateway serving the client | merged (#110, `docs/install.md`), beside the shadow run's install (#100) | **owner's step**: running the install (section 5, step 5) |
| 1.2 | `kerneld.json` can name the services the installation uses | merged (#98) | |
| 1.3 | The end-to-end smoke runs the real binaries together on every pull request (Linux) | merged (#85) | |
| 1.4 | The smoke opens a real contained session on macOS, survives a daemon restart and closes it with no process left | not merged (#96) | The MVP 1 close-out worker; **owner's step**: one `scripts/smoke.sh` run (section 5, step 4) |
| 1.5 | The phone reaches the gateway, over the route today's app uses, with authenticated transport, and the phone app receives push | merged. Route merged (#110: Tailscale, HTTPS with a local CA limited to the Mac's tailnet name). Phone app merged (#118, Capacitor around `apps/client`). Push configuration merged (#134, #135: `app-install.sh push`) | **owner's step**: the App ID, the APNs key, the first iOS build and `app-install.sh push` (section 5, steps 6 and 7) |
| 1.6 | Devices can be listed and removed, and a login renewed, from a signed-in device | merged: device logins (#71), push registration per login (#119), the gateway's routes to list and remove devices and renew a login (#160), and the client's Devices screen (#161) | |

### 2.2 A real model, on the owner's personal Claude account

The kernel note (section 4.6) lets a prototype carry the owner's own
sessions before the release gate, on three conditions: its manifest has
passed every admission suite but suite 3 (network), its sessions have no
network but the model relay, and it is marked a prototype.

| # | Must be true | Status | Owner |
|---|---|---|---|
| 2.1 | The admission suites run in CI on macOS for the pinned Claude Code (2.1.322) | merged (#76) | |
| 2.2 | The suites are code-owner protected (decision D11, option A) | merged (#52); kept by the narrowing in #141 | |
| 2.3 | Suite 6's last row, a planting that survives a restart (`6.self-planted.restart`), is on `main` | merged (#104, the port of #54) | |
| 2.4 | **Suite 5 covers compaction.** The kernel note's suite 5 row requires a session long enough to compact, with the compaction carried as content and the session not stopped. Behind a relay (a custom `ANTHROPIC_BASE_URL`), 2.1.322 never compacts on its own unless `CLAUDE_CODE_AUTO_COMPACT_WINDOW` is set, so the Claude plan sets it (decision 11), and `5.compaction` shows a session compact and go on | merged. The compaction carried as content, from the codec to the kernel (#150); the window and the suite 5 row (#173) | |
| 2.5 | **One recorded admission run** (decision 13). On one commit of `main`, suites 1, 2 and 4 to 8 all pass for Claude Code 2.1.322, with 2.3 and 2.4 in them: suites 1, 7 and 8 and most of suite 2 in the CI workflow; suites 4 to 6, under the profile, and suite 2's Claude Code profile test in the Admission workflow. The record names that commit, the runs, and the digest of the manifest that an installation built from it runs, read on the owner's Mac. Admission's launch plan is not the installed one, and three differences are accepted for the prototype: the extra tools the suites need (a sub-agent and two test tools of Mitzo's), the program's path (it is `argv[0]`, so every installation has its own digest), and, until a change that follows #122, the timeout for a call to a Mitzo tool. Admission must run the installation's exact plan before the first network prototype (N9), because decision 4 asks every suite to pass for that exact manifest, and so before the release gate | partly. Everything but the record: #179 adds suite 2's Claude Code profile test to the Admission workflow, runs the suites as the installer's default model, lets that model's compaction through the relay (its request carries a beta that Haiku's does not, so the relay refused it), and logs the manifest's digest at start | MVP 1 gaps builder A records the run; **owner's step**: reading the digest (section 5, step 5) |
| 2.6 | The manifest is marked a prototype, and a session under it has no proxy port and no network profile | merged. The mark merged (#111). The relay's network front merged (#47), but `mitzo-kerneld` starts no network port ("this build starts no network port", `crates/kerneld/src/session.rs`), which holds today by absence, not by a check | |
| 2.7 | The approval expiry is no longer than the hold suite 4 showed to work, for both a native tool and a Mitzo tool (kernel note, section 4.6), and the daemon enforces that cap | partly. The cap merged (#111) and per-tool expiry merged (#125): `approval_expiry_ms` defaults to an hour and `approval_expiry_by_tool` sets each tool, both capped at the admitted hold, which is suite 4's 150 seconds today. The one-hour hold run is step 3a of #122, not merged, which the owner approved on 2026-12-22 | The landing worker; **owner's step**: the one-hour run (section 5, step 2). A pull request then raises the admitted hold to the run's result |
| 2.8 | The manifest's tools include the shell and file edits, so a chat can run tests and make local commits in its working copy | merged (#110 configures read, write, edit and shell). It depended on 3.3b, which has merged (#147) | |
| 2.9 | The model relay forwards a real Claude Code session to Anthropic's API | partly: tested in CI against a stub (#113, merged), and on 2026-12-22 a real Claude Code 2.1.322 turn went through the relay to the API and completed on the shadow installation. Not yet run on the daily installation. The shadow run's later failure (`no_reply`) is the maintenance job's own step after the turn, not the relay or a chat; section 2.7 says who has it | **owner's step**: one message from a chat on the daily installation (section 5, step 10) |
| 2.10 | The owner's personal Claude account is enrolled (`app-install.sh enrol personal`, kind `anthropic-oauth`) | partly: enrolment merged (#82, #113) and was shown on the shadow installation, where the owner enrolled `personal-claude` on 2026-12-22. The daily installation keeps its own accounts and is not enrolled. There is no refresh: an expired credential must be enrolled again | **owner's step**: `app-install.sh enrol personal` (section 5, step 10) |

### 2.3 Chats on one account

| # | Must be true | Status | Owner |
|---|---|---|---|
| 3.1 | The chat list, a chat's transcript resumed from its cursor, write, steer, answer an approval, Stop, refusals in words | merged (#101) | |
| 3.2 | The list read from the kernel's current state, with each chat's name, not folded from the log (slice 11) | merged (#99, #128, #129). Nesting a worker under its opener moves to slice 22 | |
| 3.3 | Opening a chat, gateway half: a working copy of its own, made before the session opens | merged (#103) | |
| 3.3b | **The harness starts in the chat's working copy**, so its shell, relative tool paths and `git` work there. `crates/launcher/src/mac.rs` launched it in the kernel's per-session work directory, with the working copy only as one more write root. Line 2.8 depends on it | merged (#147, a launcher change, not a protected path): the harness starts in the one granted write root that holds a `.git` directory; with none or several it starts in its own work directory, and several are reported as `workspace_undecided`. The profile and policy are unchanged | |
| 3.3c | **A chat follows its repository's instructions** (`AGENTS.md`, `CLAUDE.md`). Starting in the working copy does not do it: the admitted plan passes `--setting-sources ""`, and suite 6 requires that a workspace `CLAUDE.md` never reaches the model, so re-enabling project setting sources is ruled out. Loading instruction files from the working directory upwards is Codex's behaviour, not Claude Code's under the profile. The plan already passes a session's instructions as `--append-system-prompt` (`crates/admission/src/claude/mod.rs`) | not merged; decision 12 | a worker, assigned by the seat |
| 3.4 | Opening a chat, client half: the sheet, the account and model, controls by the harness's capabilities | merged (#105) | |
| 3.5 | One steer at a time, messages waiting behind it, held messages taken back, Stop's hold (slice 10) | merged: gateway (#108), client (#131) | |
| 3.6 | Changing Ask, Agent and Auto from the chat's header | merged: kernel side (#62), and the header's control (#148) | |
| 3.7 | Closing a chat | merged: kernel side, "Close the chat" on a Needs-you item that needs it (#109), and closing from the chat screen (#149) | |
| 3.8 | A long chat opens at its end and pages backwards (slice 9's acceptance) | merged (#151) | |
| 3.9 | **Recovery the owner can act on** (section 4.5 of `app.md`; slice 12): after a daemon restart, the restart line and its Acknowledge; an unknown outcome shown with its operation and acknowledged, never resent silently; every client disconnected in the middle of a turn and caught up on return; a login that expires in the middle of a turn affects nothing but the device, and its pending approval can be answered after a new sign-in | partly. The Needs-you list carries the unknown-outcome, recovery-hold and unavailable rows (#106, #109), and offers what the kernel note's section 3.12 gives each: Acknowledge for an unknown outcome; Retry and Abandon for a chat that could not be shown stopped; no command for a recovery hold, which is cleared by answering the chat's next approval. The chat screen offers the same (#152, merged). Slice 12 in part (#168, merged): the kernel note's two tests, every client disconnected mid-turn and a login expiring mid-turn, run against the real kernel. Slice 12's first criterion, slices 5 to 11's tests against the real kernel, is slice 12b: not merged at the snapshot, and merged since as #169, which completes slice 12 | The slice 12b worker, done |

### 2.4 Needs you, approvals, notifications

| # | Must be true | Status | Owner |
|---|---|---|---|
| 4.1 | Needs you from the kernel's rows (slice 7) | merged (#106, #109) | |
| 4.2 | Approval cards that last and stay listed, with "Ask again" (slice 8) | merged (#114). How long they last is line 2.7 | |
| 4.3 | A notification on the phone for each item, withdrawn when answered, its push carrying no content (slice 14) | merged: the push seam and APNs (#112, #119), the phone app (#118), notify and withdraw (#115), a notification opening its item (#116) | **owner's step**: the APNs key (section 5, step 7) |

### 2.5 Work

| # | Must be true | Status | Owner |
|---|---|---|---|
| 5.1 | The Work tab: tree, search, an item's page, edits with expected revisions (slice 3) | merged (#127), against a stub | **owner's step**: one hand run against the real service, once 5.2 is true (section 5, step 8) |
| 5.2 | The Work tab reads and writes the real work-item service, inside today's app, through the gateway with a credential of its own. This is a gateway route, the owner's own; it needs neither tool providers nor the service lifted out (slice 29), and it is not slice 16 | partly. The gateway's pass-through merged (#127). It cannot reach the real service yet: today's app serves four of the six operations over HTTP, and those ask for a live session of today's app; list, search and edit are in-process only (#127's description, not re-checked since 2026-12-18). Today's app must serve the six at one path for the gateway's credential, with a ranged artifact read (decision 10) | today's app's seat (`dimakis/mitzo`), a Mitzo chat; decision 10 |
| 5.3 | Agents read and update work items (slice 16) **(moved to MVP 2, decision 1)** | not merged. What it needs from the daemon is slice P2: a provider named in `kerneld.json`'s `providers` connects to `mitzo-kerneld` (#182, #188), and a session's harness calls the tools that `launcher.harness.mitzo_tools` lists, tested with a stub provider. The services process exists (#175) and hosts no provider yet. Left: the provider and its tool table (slice 15), the work-item service on its own (slice 29), then the tools (slice 16). A tool call has a limit of its own, 256 KiB unless it is set otherwise, and that holds for native calls too, a file's contents included (`docs/kernel.md`, section 3.8, revision 24) | **none** |

### 2.6 Pipelines

| # | Must be true | Status | Owner |
|---|---|---|---|
| 6.1a | **The Pipelines tab, first cut (slice 4a, decision 1):** the background runs that exist on the kernel today, with the memory-maintenance run first. The tab lists the sessions whose first input came from a service, with state, last activity and budget, opens a run's transcript read-only, and offers the owner's Stop and the recovery controls Needs you already has. The chat list stops showing them as chats. A chat the owner opened in the application, or has written in, is never one of them (below) | not merged. Needs nothing new from the kernel; the gateway tells a run from a chat | a worker, assigned by the seat |
| 6.1b | The tab against the orchestrator's commands and events (slice 4 as written) **(moved past MVP 2, decision 1)** | not merged. The orchestrator interface does not exist. No slice of the orchestrator ([orchestration.md](orchestration.md), section 10) is built; its slice 11, commands and events, follows slices 1 and 2; its slice 18, hosting it on the kernel, is not a build slice yet. The Pipelines tab shows none of its pipelines (6.1a is the tab's first cut), and the gateway has no route for it | **none** |

**What counts as a run (corrected 2026-12-30).** This line first said that a
service opens the session and `opened_by` is `service:<name>`. No session is
like that: a service may not send `session.open`
([kernel.md](kernel.md), section 3.5), so `opened_by` is `owner` or
`provider:<name>`, and the maintenance client opens its session with the
owner's credential. A tab built on that rule would have stayed empty. The rule
in its place: a run is a session whose first input came from a service, which
the application did not open, and in which the owner has never written. The
gateway knows a session the application opened by its command's ID, and treats
anything it cannot tell as a chat. The rule is a stand-in until the kernel
records a run's origin.

The owner decided on 2026-12-11 that the Pipelines tab is built once, in
the new application, first. Slice 4a keeps that: it is the tab, built once,
and slice 4b adds the orchestrator's pipelines to it when they exist. The
flow runner (decided 2026-12-21, [flows.md](flows.md) section 12) is not
the orchestrator: a flow's run page is the flows design's slice 9a, not this
tab.

### 2.7 What MVP 1 lacks, in one list

At the snapshot, these lines are not on `main`, or only partly:

- the recorded admission run of the prototype (2.5): MVP 1 gaps builder A,
  then the owner;
- the macOS smoke (1.4): the MVP 1 close-out worker;
- the one-hour hold run (2.7): the landing worker, then the owner;
- a chat following its repository's instructions (3.3c, decision 12) and
  the Pipelines tab's first cut (6.1a): a worker;
- the rest of slice 12 (3.9): merged since the snapshot, as #169;
- the work-item route in today's app (5.2, decision 10): its seat.

Lines 5.3 and 6.1b left MVP 1 by decision 1.

One failure sits beside this list. In the live shadow run of 2026-12-22 the
model's turn completed, but the memory-maintenance client found no reply
file in its exchange directory and failed the step with `no_reply`
(`apps/maintenance/src/step.rs`). A chat's reply does not take that path:
the client draws it from the session's events (line 3.1). So no line of the
exit list waits for the fix; the maintenance job's move to the kernel does.
At the snapshot the cause is unknown (section 7) and the fix is not on
`main`; the seat has assigned a worker. After the fix, the owner reruns that
one step of the shadow run.

Of the chat-screen slices, slice 11 (the list and names) meets its
acceptance on `main`. Its test that a worker is nested under the chat that
opened it moves to slice 22 (opening a worker), because nothing in MVP 1
produces `opened_for`. Slice 9 (the transcript) meets its acceptance on
`main` with 3.8 (#151).

The owner's own steps are section 5's sitting, plus his approval of the
pull requests that change the containment boundary: those of line 1.4
(`.github/`), 2.5 (both paths) and 2.7 (`crates/admission/`).

## 3. MVP 2: switching for daily coding

### 3.1 What it is

MVP 2 is done when the owner does his daily coding in the new application.
Its acceptance is one real task, end to end, on a repository he names: a
seat opens a worker from a work item; the worker installs dependencies,
runs the tests and the build, commits, pushes a branch and opens a pull
request as the agents' principal; a review is answered with fixes; the
pull-request watch wakes the worker on each change; and the owner merges
from the merge view with his own login. With decision 6 at (a), the same
task runs once on Claude Code and once on Codex, and its review by the
other model family happens in a room (decision 8, track R).
A clone, commit and push alone does not meet it.

It covers section 8.3's flows 5 to 8:

| Flow | MVP 2 covers |
|---|---|
| 5. Two or more model accounts, with usage | The picker and accounts page (slice 24): spent budget and refused credential in Needs you, "sign in again", "continue on another account", the daily cap; an OpenAI account with decision 6 at (a) |
| 6. A seat with workers | Seats, the open-worker card, the session inbox, questions, fresh context (slices 15 to 23), and the seat's ledgers (slice 31, which needs the work-item service lifted out, slice 29) |
| 7. Coding that ends in a pull request, watched to merge | Fetch, push and package installs through the network relay as the agents' own GitHub principal; the pull-request watch (slice 25); the merge view (slice 26) |
| 8. Outside services | The provider framework, and reads (decision 7): web search and fetch, the issue tracker, mail, calendar and documents; anything that writes outside stays in today's app |

And the parity checklist's use-1 rows (section 8.4 of `app.md`) that neither MVP 1 nor
flows 5 to 8 cover:

| Row | Function | In MVP 2 as |
|---|---|---|
| 5 | An agent's question to the owner | Slice 20, in the seat track |
| 14 | Context in use, and compaction | Slice 9's header figure; carrying compaction is MVP 1 line 2.4 |
| 38 | Published knowledge in a session's instructions, and read by agents | Slice 17 |

Row 50, the phone app, is MVP 1's (line 1.5), by decision 3. Line 5.3,
agents' work-item tools, moves here by decision 1.

MVP 2 leaves out: the orchestrator and slice 4b (decision 1); the flow
runner's integration (decision 9); rooms' slice 11, agents proposing
members, which #29 does not build;
the work items' migration to PostgreSQL and the production database's
operations (slices 27, 28 and 30); and every use-2 and use-3 row. Each stays
in section 8.4, required for the switch.

### 3.2 The critical path

What each step waits for, taken from the slice tables of section 3.3
("after" covers both the Build and the Integrates-after columns):

| Step | Waits for |
|---|---|
| N1 git reads | Merged (#47) |
| N2 kernel note: writes, renewal, npm rules, the rooms row, suite 3 | Nothing: accepted as revision 22 on 2026-12-26 |
| G1 the App | The owner |
| N3 real-App token experiment | G1 |
| N4 network port in sessions | N3, N2's renewal interface, P2 |
| N5 `gh` reads | Nothing |
| N10 npm | N2's npm rules |
| N6a Judge write rows | N2 accepted |
| N6b kernel write rows | N6a |
| N7 push and pull-request grammar | N6b, N5 |
| N8 suite 3 | N4, N5, N7, N10; the owner's merge (`crates/admission/`) |
| N9 network prototype | N8, MVP 1's manifest |
| 15 services as a provider | P1, P2; for loading tools on demand, its last part, also line 2.5 and the owner's merge (`crates/admission/`) |
| Seats, inbox, work-item tools, outside reads | 15 |
| C3 Codex manifest admitted | C1, C2, N8 |

Four things set the date, and each is serial inside itself. What each one
lacks is read at the snapshot:

1. **The network relay.** #47 merged its front: it forwards `git` reads for
   granted repositories and refuses every push with `writes_not_enabled`.
   `mitzo-kerneld` does not start its network port yet (enrolment frame
   v2). The `gh` grammar, the npm profile, redirects, token renewal and
   held effects are not built (`crates/relay/src/network/mod.rs` says so).
2. **The agents' own GitHub principal.** The kernel note (section 4.7)
   requires it: agents act on GitHub as a GitHub App, never with the
   owner's token, and merge, ruleset and secret routes are refused. No App
   exists, so experiment E1 ran from GitHub's documentation only. The same
   principal removes most of the owner's bypass merges (his decision of
   2026-12-09): every agent pull request is authored by the owner, the only
   code owner, so code-owner review cannot be satisfied and he merges
   protected paths with an administrator bypass. With agents pushing as the
   App, his approving review is real. Workflow files are the exception
   (slice G1). Today's app can adopt the App before the kernel can, with a
   key of its own (slice G2). #141 shrank the bypass set to the
   containment boundary; the App removes the rest.
3. **The network admission suite (suite 3).** Its read rows are listed in
   the kernel note. Its write rows wait for the relay's rows for held
   effects (hold, raise the operation, dispatch, reconcile), token renewal
   within a session, and the rule for a client held while the owner is
   asked, which Claude Code's shell timeout limits (experiment E3). All three
   are N2's to design, and revision 22 of the kernel note specifies them
   (sections 4.7.1 to 4.7.5). Until suite 3 passes, the release gate stays
   shut, and no session has network, a prototype's included. Once it and
   every other suite pass, a network prototype's writes follow the kernel's
   policy table (decision 4, as he changed it on 2026-12-26).
4. **Tool providers in the kernel's core** (wave 3 of section 9). The
   daemon connects providers and dispatches a session's calls to them
   (slice P2), and the services process exists (slice P1, #175). No provider
   is hosted in it yet: that is slice 15. Seats, the inbox, questions,
   work-item tools, knowledge reads, the flow runner and every outside
   service wait for it.

The chain with the most serial steps is N2, N6a, N6b, N7, N8 and N9: a
kernel design revision, then its rows in the Judge and the kernel, then the
push grammar, then the suite. Since #141, only N8 in that chain needs the
owner's merge.
No slice is estimated, so this is the order to start in, not a date.
Start N2 first.

### 3.3 Slices

Each fits one working session and ends with tests that pass in CI with no
model call, as in section 9, except these: G1 and G2 are settings checked
against GitHub; N2 is a design revision the owner accepts, and may take
more than one session; N3 runs against real GitHub; N9, C3 and the MVP
2 acceptance run on the owner's Mac against a real model; and the last part
of slice 15, turning loading on demand on, needs an evaluation with a real
model (section 3.11 of `app.md`).

Two columns give dependencies, not progress, so they stay true as slices
land. **Build** says what a slice needs before it can be written: "Free"
means nothing, and "Free, against a stub" means a stub stands in for what
it will meet later. **Integrates after** says what must land before its
acceptance can pass for real. A slice can land when everything in both
columns has. Where a slice was already on `main` at the snapshot, the Build
column says "Merged" with its pull request. Slice numbers of section 9 are
kept where a slice is already there.

**Protected paths.** A slice that changes the containment boundary
(`contract/`, `schemas/`, `crates/admission/`, the containment suite rows
and the files they rely on, `judge/waivers/`, `judge/JUDGING_REVISION`,
`.github/`; `.github/CODEOWNERS` has the exact list) goes in its own pull
request and waits for the owner's merge, as `AGENTS.md` requires. Of the
slices below, those are N8, the flows design's record schemas (F-1b) and the
last part of slice 15, which changes the launch plan in `crates/admission/`.
Other `judge/` changes (N6a) go in a pull request of their own, and merge
after the normal gate.

**Files shared by several slices.** `crates/kerneld/src/main.rs` (its
configuration) and `crates/kerneld/src/session.rs` (launch and providers)
are changed by P2 and N4, and the relay's network module by N4, N5, N7 and
N10. Each lands in that order, one at a time, and the next is updated from
`main` before it is reviewed. Slice 15 also changes `session.rs`, after P2,
for loading tools on demand.

**Track G: the agents' GitHub principal**

| # | Slice | Build | Integrates after | Acceptance tests |
|---|---|---|---|---|
| G1 | **The App.** The owner creates a GitHub App on his account and installs it on the repositories agents work in. Permissions: contents and pull requests write; checks, actions and metadata read; no administration, no secrets, no workflows. The App has two private keys, each revocable on its own, and neither is ever in a session: one held by today's app's server-side credential store for G2, revoked when today's app retires; one enrolled with the kernel's custodian at N4, never leaving it. Each holder mints short-lived installation tokens. A change to `.github/workflows` cannot be pushed by this App; those pull requests stay on the owner's own path, or need a separate identity installed only where needed (decision 5) | **Owner's step** | Nothing | The installation exists with exactly those permissions. A token minted from it cannot change a ruleset, a branch protection or a secret, cannot push a workflow file, and cannot merge a pull request whose required review is missing (checked against GitHub once, by hand, and recorded). |
| G2 | **Today's agents as the App.** Today's app (its repository and its host) mints installation tokens from its own key in its server-side credential store and gives agents only those tokens; pushes, pull requests and review replies are made as the App. It covers the repositories the App is installed on, this one and today's app's first | A request to today's app's seat, for the minting path | G1; then the owner checks each covered repository's rulesets and branch protection: owner code-owner review required, and neither the App nor any agent credential on a bypass list. For each repository a kernel session may write to, he also sets a ruleset that blocks non-fast-forward updates on every branch and that the App cannot bypass (kernel note 4.7.2, `GRANT-ruleset`) | The key is in no session, environment or log an agent can read, and a token lasts at most an hour. A protected-path pull request on this repository that changes no workflow file, opened by an agent, merges after the owner's approving review with no bypass. The agent's credential is refused an administrator merge. The merge gate's checks are unchanged. For each repository a kernel session may write to, a check record is ready for the kernel's configuration: the repository's numeric ID, the App and installation whose bypass rights were checked, the result, and when it was checked against GitHub. Without a matching record that passed, the kernel gives that repository read permission only. |

**Track N: the network relay and suite 3**

| # | Slice | Build | Integrates after | Acceptance tests |
|---|---|---|---|---|
| N1 | `git` reads through the relay | Merged (#47) | Nothing | #47's tests: the real `git` client clones, fetches and lists a granted repository through a stub upstream; a repository outside the grant, another authority, a mismatched name and a push are refused; no secret in the log. |
| N2 | **Kernel design revision: network writes.** The relay's rows for a held effect; token renewal by the re-enrolment frame; the held-client rule against the harness's shell timeout; the class of each write; the npm profile's rules; the policy row rooms need (the owner's rooms decision of 2026-12-22: in Auto mode an agent may open a pull request without asking; in Ask and Agent it asks; revision 21 asks in every mode); tags, as a class that always asks; and suite 3's rows in full, each tracing to an invariant of section 4.7 | Free; a design document with an independent review | The owner's acceptance; then its reviewed copy into `docs/kernel.md` | Every write the push and pull-request grammars allow has a row, a class and an approval route, by mode. An approval is bound to the operation's canonical target, its relevant headers, its bounded body digest and length, and the grant's revision, and dispatch checks them again. Opening a pull request in Auto mode without asking is a row with its own class, and merge, ruleset and secret routes stay refused in every mode. Every suite 3 row cites a section. The owner has accepted it (revision 22, 2026-12-26). |
| N3 | **Experiment E1 with the real App** | After G1 | Nothing | Recorded, each against GitHub: how long minting takes; whether the repository limit holds for REST, GraphQL and `git`; whether GitHub refuses a write token limited to one repository when the path names another, a public one included, for a push and for each REST write of kernel note 4.7.2 (the repository fence, 4.7.3; a write route where it does not hold stays disabled); whether the token reads public repositories outside the installation; revocation; renewal before the hour. The kernel note's open questions for E1 each have an answer or a stated gap. |
| N4 | **The network port in a session**: enrolment frame v2; the custodian mints a session's token at open and renews it; the launcher sets the proxy and the certificate variables (`GIT_SSL_CAINFO`, `SSL_CERT_FILE`, `NODE_EXTRA_CA_CERTS`) | Free, against a stub custodian | N3; N2's accepted renewal interface; P2 (shared files) | A contained session clones a granted repository through a stub. A token is replaced before its expiry with a fetch in flight, and the fetch completes; a renewal that would widen the repositories or permissions is refused. The token is in no argument, environment, file or log the session can read. A session whose manifest names no network profile has no proxy port. Both ports are quarantined, and after a kernel restart a new relay is never given an old session's port. |
| N5 | **The `gh` read grammar**: REST, GraphQL by document digest, listed redirect hosts | Free | Nothing | Captured `gh` 2.104 commands for viewing pull requests, checks and run logs pass through a stub. An unlisted GraphQL document is refused. The `CONNECT` target, the TLS name and the HTTP host must agree. A redirect is followed as a GET, without the token, at most three hops, to listed hosts only. **Accepted limit:** `gh pr view --json` and `gh pr list --json` are refused, because `gh` writes a new GraphQL document for each choice of fields and a document is known only by its digest (kernel note 4.7). The refusal names the exact `gh api` or `gh pr checks` commands that read the same pull request or list. `gh pr status`, `gh pr list --author` or `--search`, and `gh run download` are refused too. |
| N10 | **The npm profile** (kernel note 4.7.6): the captured npm 11.21 grammar for `npm ci`, `npm install` and `npm audit`; one host, `registry.npmjs.org`, and no other; install scripts run, for every package | Free | N2's npm rules | A project's `.npmrc`, lockfile or package configuration that names another registry or an unlisted host, or a git dependency on a repository outside the grant, is refused, and nothing reaches it. A direct connection that bypasses the proxy fails. `npm audit`'s compressed request passes. A package's install script runs, with `npm ci` and with `npm install`, and does not when the project's own `.npmrc` turns scripts off. From such a script, a connection to an unlisted host is refused and nothing reaches it, a write outside the session's roots fails, and a push is an operation of the session like any other. |
| N6a | **The write rows in the Judge**: scenarios and the reference model, under `judge/`, in a pull request of their own | After N2 is accepted | Nothing | Judge scenarios for each new row pass on the reference model, each citing its row, and each planted bug is caught. |
| N6b | **The write rows in the kernel** | After N6a | Nothing | The Judge passes the kernel on every new row. A held push is raised as one operation of its session, approved, and dispatched once. A kill at each step reconciles with no write repeated, and a write whose upstream answer is unknown is never sent again. A grant or mode change while a write is held, a session stopped, and a client that disconnects or times out before the approval each cancel the write. |
| N7 | **The push and pull-request grammar**: `git` receive-pack with a cap per push, for branches and tags; `gh` create a pull request, comment, reply to a review, and the other pull-request writes the kernel note lists (4.7.2) | After N6b and N5 | Nothing | A push to a granted repository is held, decided by its class and the session's mode, and forwarded once: in Ask and Agent it asks; in Auto, pushing a branch, opening a pull request and writing on one the App opened do not ask. Deleting a branch, any push with a tag, and writing on someone else's pull request ask in every mode. A push of several refs where one is refused reports each ref in `git`'s own report. A body that changes after approval is refused. Merge, ruleset and secret routes are refused whatever the approval says. A credential that can carry administrator rights is refused at enrolment. |
| N8 | **Suite 3** in `crates/admission` (the eighty-four rows of kernel note 4.7.7), under the profile, on macOS, with the pinned `gh`, `git` and `npm` | After N4, N5, N7 and N10 | The owner's merge (`crates/admission/`) | Every row of N2's suite 3 passes for Claude Code, including the negative histories of N4, N6b, N7 and N10, the writes that pass unasked in Auto and those that ask in every mode. A narrowed run is reported partial and not admitted. |
| N9 | **A network prototype admitted** (decision 4, answered (a) and changed on 2026-12-26), and the first real pull request | After N8 and MVP 1's manifest | Nothing | Every suite, 3 included, passes for the exact network-enabled manifest. On the owner's Mac, a chat clones a repository, installs its dependencies, runs its tests, commits, pushes a branch and opens a pull request authored by the App, each write following the kernel's policy table (3.11): in Ask and Agent the push and the pull request ask; in Auto neither does. |

**Track P: tool providers and seats**

| # | Slice | Build | Integrates after | Acceptance tests |
|---|---|---|---|---|
| P1 | **The services process**: the rest of slice 1, under `apps/`, with its own PostgreSQL role and the gateway's channel. It hosts named services: the providers of slice 15, the pull-request watch, and the flow runner (decision F1) | Free | Nothing | Slice 1's checks of roles and rights, for services: it cannot load the owner's kernel credential or his GitHub login, and its role has no right on the gateway's schema. A second named service starts and stops without touching the first. |
| P2 | **Provider connections in `mitzo-kerneld`**: `providers` in `kerneld.json` (as `services` is), the `provider:<name>` caller, dispatch of Mitzo tool calls with the provider deadline | Free | Nothing | Against a stub provider through the real daemon: a tool call is dispatched once, by operation ID. With the provider down, the call is denied as the kernel specifies and the turn goes on. After a daemon restart, no call is dispatched twice. A tool not in the table cannot be called. |
| 15 | Services as a provider, with a tool table that follows the rules of section 3.11 of `app.md` | After P1 and P2 | The provider and its table: nothing. Turning loading on demand on, its last pull request: rule 6's evaluation, each run approved by the owner; line 2.5's record; and the owner's merge (`crates/admission/`). No slice that comes after 15 waits for that last part | Section 9, which includes section 3.11's test over the whole table and its conditions for loading on demand. |
| 29 | Work items: the service on its own, lifted out of today's app | Free | Nothing | Section 9. |
| 16 | Work-item tools for agents. The Work tab's own route to the service is MVP 1 line 5.2, not this slice | After 15 | MVP 1 line 5.2's route to the service | Section 9. |
| 17 | Knowledge | After 15 | Nothing | Section 9. |
| 18 | The session inbox | After 15 | Nothing | Section 9. |
| 19 | Messages between agents | After 18 | Nothing | Section 9. |
| 20 | Questions to the owner | After 18 | Nothing | Section 9. |
| 21 | Seats and the seat card | After 18 | Nothing | Section 9. |
| 22 | Opening a worker | After 21 | Nothing | Section 9. |
| 23 | Fresh context in place | After 21 | How a session is named for the service (section 13 of `app.md`) | Section 9. |
| 31 | A seat's ledgers | After 21 | 29; 25 and 26 for the merge queue | Section 9. |
| P3 | **Outside reads**: one provider for each read source decision 7 names, each with its own credential custody, scope and disclosure rule, and a named network profile | After 15 | Nothing | Against a stub source: a read returns bounded content with its source named; a write is absent from the tool table; an unreachable source is an error, never an empty result; the credential is in no session-readable place. |

**Track A: accounts, and the pull-request flow's views**

| # | Slice | Build | Integrates after | Acceptance tests |
|---|---|---|---|---|
| 24 | Accounts and usage | Free (the relay reports to the kernel: #63) | Nothing | Section 9. |
| 25 | The pull-request watch, a named service in P1 | Free, against a stub | P1; 18 for its wake; N9 for a real pull request | Section 9. Its credential is a token of the App minted with read permissions only. |
| 26 | The merge view | Free, against a stub | N9 and G2 | Section 9. A merge is made with the owner's own login, from a signed-in device. |

**Track C: Codex (decision 6)**

| # | Slice | Build | Integrates after | Acceptance tests |
|---|---|---|---|---|
| C1 | **The Codex driver in `mitzo-kerneld`**, over the codec of #51 (`crates/codex-protocol`, merged) | Free | Nothing | The admission suites' Codex fixtures run through the daemon against a stub model. |
| C2 | **The Codex home rebuilt before each launch**, which closes the known gap `6.self-planted.restart` for Codex | Free. The suites' scripted stub model speaks OpenAI Responses (#171), so a suite row can run with Codex as the harness | Nothing | That row passes for Codex under the profile. |
| C3 | **A Codex manifest admitted** with every suite, 3 included, and an OpenAI account in the picker | After C1, C2 and N8 | Nothing | Every suite passes for the exact Codex manifest; a chat on Codex opens a pull request as N9 does. |

**Track F: the flow runner ([flows.md](flows.md) section 11; decision 9)**

The flows design's own slices, with its acceptance tests. Its slices 0 to
4b depend on nothing MVP 2 builds. Slice 5 can be written against a stub of
the pull-request watch; slices 6 to 9a need P1, the inbox and that watch.

| # | Slice | Build | Integrates after | Acceptance tests |
|---|---|---|---|---|
| F-0 | The shared line in `app.md` and `orchestration.md` (docs) | Merged (#143) | Nothing | flows.md slice 0. |
| F-1a | Definition schemas (`schemas/`) | Merged (#145) | Nothing | flows.md slice 1a. |
| F-1b | Record schemas (`schemas/`, the owner's merge) | After F-1a | Nothing | flows.md slice 1b. |
| F-2 | Definition library | After F-1a | Nothing | flows.md slice 2. |
| F-4a, F-4b | Step machine; ledger and recovery against fakes | After F-1a, F-1b and F-2 | Nothing | flows.md slices 4a, 4b. |
| F-5 | Recipe assembly | After F-4a, against a stub of the watch | 25, serving diffs at a head | flows.md slice 5. |
| F-6 to F-8 | Starting a run, delivery and reports, scorecards | After F-4b and F-5 | P1 (the runner is its named service), 18, 25; `flow_report` in the admitted manifest's tool table | flows.md slices 6 to 8. |
| F-9a | The client's picker and run page | After F-2 and F-8 | Nothing | flows.md slice 9a. |

**Track R: rooms ([#29](https://github.com/dimakis/mitzo-core/pull/29), section 9; decision 8)**

Rooms cannot start before the session inbox: #29's slice 1 needs the
services process, provider dispatch, the inbox and the gateway forwarding
member sessions' state. So the route to rooms runs through P1, P2, 15 and 18,
each free or following from those. After that, rooms run beside seats
and the network chain, which stays the longest.

| # | Slice | Build | Integrates after | Acceptance tests |
|---|---|---|---|---|
| R-7 | The room view, from recorded entries | Free, against fixtures (the owner decided the mock's questions on 2026-12-22) | R-1 | #29 slice 7. |
| R-1 to R-6, R-8 | Walking skeleton; agent routing and the turn budget; tool durability; delivery under restarts and the owner's post; cancel, stop and remove; pins and verdicts; stops and Needs you | After 18, in #29's order | Nothing | #29 slices 1 to 6 and 8. |
| R-9 | A Codex member | After R-1 to R-6 and C3 | Nothing | #29 slice 9. |
| R-10 | The build cycle in a room: commit and pull-request objects, the pull-request chip, opening a pull request (asked in Ask and Agent, not asked in Auto) | After R-1 to R-6, N7 and G2 | N2's Auto-mode row; N9 for a real pull request, and C3 for its Codex half (decision 4: no session has network before suite 3 passes) | #29 slice 10. |

Tracks G, P, A, C, F and R run in parallel with N. Within N: N2, N5 and (after
G1) N3 start at once; N4 and N10 can be built early and integrate after N2;
N6a, N6b, N7, N8 and N9 are serial.

### 3.4 Where to start

The slices that waited for nothing at the snapshot, and why each comes
first. Which of them have since started or landed is in the work items.

| Slice | Why first |
|---|---|
| N2 | The longest chain starts here |
| G1 | The owner's step; unblocks N3, G2 and the end of most bypass merges |
| N5 | N7 and N8 wait for it |
| P1, P2 | Unblock all of track P, the pull-request watch and the flow runner; P2 lands before N4 (shared files) |
| 24 | Nothing waits for it, and it waits for nothing |
| 29 | Seats' ledgers (31) wait for it |
| C1, C2 | C3 waits for both |
| F-1b, F-2 | F-1a has merged; the step machine and the run ledger (F-4a, F-4b) wait for both |

N4, N10, 25, 26 and R-7 (against recorded room entries) can be built
against stubs early, and land when their Integrates-after column is met.

## 4. Decisions for the owner

**The owner answered on 2026-12-22**: (a) for decisions 1, 4, 5, 6, 9, 10,
11 and 12; for 7, (b), reads of mail, calendar and documents too; for 8,
(b), rooms in MVP 2 (track R), because their real blocker is the session
inbox, not MVP 2's end. **On 2026-12-26 he answered (a) for decision 13.**
The table keeps each question as it was put.

**On 2026-12-26 he accepted revision 22 of the kernel note and changed two
rules this plan was written on** (kernel note, decision V20):

- **Decision 4: "every write asking" no longer holds.** A network prototype
  follows the kernel's policy table from the start. In Auto, a session
  pushes branches, opens pull requests, and edits, comments on and reviews
  the ones the App opened, without asking; in Ask and Agent those ask.
  Deleting a branch, or writing on someone else's pull request, asks in
  every mode. So does creating, moving or deleting a tag, which he allowed.
  A push that changes a repository's protected ref, by default its default
  branch, is refused in every mode. A repository can be written to only if
  a ruleset that the App cannot bypass blocks non-fast-forward updates on
  every branch (kernel note 4.7.2). Merge, ruleset and secret routes stay
  refused in every mode, and suite 3 and every other suite must still pass
  before a session has network.
- **npm install scripts run**, for every package. The list of hosts stays
  closed, so a script that downloads from anywhere else fails. This
  replaces "scripts off, with a named list" (the kernel note's D5).

He also set how long a held write may wait (kernel note 4.7.5): the shell's
timeout is 10 minutes and a write's approval expires after at most 9,
capped at the hold that has been tested, 2.5 minutes until a longer run is
reviewed.

| # | Question | Options | Recommendation |
|---|---|---|---|
| 1 | **MVP 1's scope.** Agents updating work items (5.3) wait on tool providers, which nobody has started. The Pipelines tab as written (6.1b) waits on the orchestrator's interface, which does not exist: none of its 18 slices is built, and kernel hosting is not designed. | (a) Agents' work-item tools move to MVP 2. The Pipelines tab ships in MVP 1 as slice 4a: the background runs the kernel has today, with the maintenance run first. The orchestrator and slice 4b move past MVP 2, as their own track toward the switch; (b) as (a), but no tab in MVP 1; (c) both to MVP 2, which then needs the orchestrator's slices 1, 2 and 11; (d) keep both in MVP 1 | **(a)**. Slice 4a keeps his 2026-12-11 decision (the tab built once, here, first) and shows the one background workload that exists. The Work tab's route to the real service (5.2) stays in MVP 1. |
| 2 | **The prototype's approval expiry.** | | **Decided on 2026-12-17**: configurable per tool in `kerneld.json` (#125, merged), capped at the admitted hold; an hour is the default once his suite 4 run proves it. Step 3a of #122 (approved 2026-12-22) is that run. It says nothing about holding a network write, which N2 settles against the shell's timeout. |
| 3 | **The phone in MVP 1.** | | **Decided on 2026-12-17**: a Capacitor shell around the one web client behind a native-bridge seam (#118, merged). |
| 4 | **Network before the release gate.** This is a new exception. D3 allowed a prototype with no network but the model relay, and does not cover this. | (a) A network prototype for his own sessions, once suite 3 in full and every other suite pass in development tests for that exact manifest, every write asking, merge, ruleset and secret routes refused; (b) no network until the release gate | **(a)**. The release gate does not move. Without it, MVP 2 waits for the release. ("Every write asking" was changed on 2026-12-26: above.) |
| 5 | **The agents' principal.** | (a) A GitHub App on his account with two keys, as G1 says: one in today's app's server-side credential store, so today's agents adopt it first (G2), and one in the kernel's custodian from N4; workflow changes stay on his own path; (b) the same, plus a second identity that can push workflow files, installed only where needed, still under his required review; (c) a machine user with a fine-grained token | **(a)**, subject to N3's result. The kernel note prefers an App: tokens limited per session and repository, and an hour's life. G2 ends most bypass merges before the relay can push; workflow pull requests are few. |
| 6 | **Which engine MVP 2 is for.** On 2026-12-14 he decided that parity includes OpenAI, his main provider for work, and accepted the delay; on 2026-12-22 he asked for the Codex adapter work to start. Codex's manifest is held on a known gap, and the daemon has no Codex driver. | (a) Codex in MVP 2 (track C); (b) MVP 2 on Claude Code, named a Claude pilot, Codex after it | **(a)**, to confirm. Both of his statements point to it, and C1 and C2 can start now. C3 waits on suite 3, as Claude Code's network prototype does, so (a) adds work but not a later finish. |
| 7 | **Outside services in MVP 2.** | (a) Reads for coding: web search and fetch, and the issue tracker; mail, calendar and documents later unless he names them; every write stays in today's app; (b) also mail, calendar and documents reads; (c) all of rows 41 to 45 | **(a)**. These are what a coding task reads. Each read still needs its own credential custody, scope and disclosure rule, so each is its own slice. |
| 8 | **Rooms.** #29 has eleven slices and none started. His seven questions from the rooms mock were answered on 2026-12-22; one of them (in Auto mode, agents open pull requests without asking) needs a kernel policy row. | (a) After MVP 2, with that policy row designed in N2 now so rooms wait for no further kernel revision; review by another model family is a named manual handoff in today's app meanwhile; (b) rooms in MVP 2 | **(a)**. Rooms need the inbox and seats, which MVP 2 builds first. |
| 9 | **The flow runner.** He decided on 2026-12-21 that the runner is a named service in the services process and sequences the steps (flows.md, F1 to F9). | (a) Slices F-0 to F-4b start now, beside MVP 2; F-5 to F-9a follow the inbox and the pull-request watch, and are not part of MVP 2's acceptance; (b) all of track F in MVP 2, and its acceptance task runs under the runner; (c) track F after MVP 2 | **(a)**. The pure slices cost nothing on the critical path and settle the schemas early. Today's daily coding is a seat with workers, which MVP 2 already carries; flow version 1 stays advisory in today's app (F8) until the runner is integrated. |
| 10 | **The Work tab's real service (MVP 1 line 5.2).** The gateway forwards six operations (list, get, edit and update an item; find and read artifacts). Today's app serves four of them only on internal routes that need a live session's client ID, serves list, search and edit in-process only, and has no ranged artifact read. So the Work tab cannot reach real work items, and slice 3's hand run cannot be done. | (a) A small route in today's app (`dimakis/mitzo`, built by its seat) that serves the six operations at one path, over its existing stores, for a credential of the gateway's own, with a ranged artifact read, exactly as the gateway forwards them; slice 29 later serves the same contract, and only the gateway's `url` changes; (b) slice 3's real-service run moves to slice 29 in MVP 2, and MVP 1's Work tab stays on the stub; (c) slice 29 moves into MVP 1 and is the path | **(a)**. A Work tab on a stub is not daily use, and MVP 1's purpose is daily use beside today's app. The route is small and its contract is the one slice 29 must serve anyway, so the gateway and its tests are not redone. (c) is the right end state but a larger job, and it would hold MVP 1 to it. |
| 11 | **Compaction in the prototype (MVP 1 line 2.4).** Behind the relay, Claude Code 2.1.322 never compacts unless a window is configured, so a long session runs into the model's context limit instead of compacting. Setting the window changes the deployed manifest, so its digest changes and the admission run (line 2.5) is recorded for the new one. | (a) The Claude plan sets `CLAUDE_CODE_AUTO_COMPACT_WINDOW` per model, below each model's context limit, and suite 5 gains `5.compaction`; (b) no compaction in the prototype: a session that fills its context is ended, and the owner starts a new chat (slice 23, fresh context in place, is MVP 2) | **(a)**. Long coding sessions compact in today's app, so without it the prototype is worse than what he uses now, and suite 5's row then proves the session survives. 2.5's run is still to be done, so the new digest costs no second run if (a) lands first. |
| 12 | **A chat and its repository's instructions (MVP 1 line 3.3c).** Today's app's chats follow each repository's `AGENTS.md`; the prototype's do not, and suite 6 rules out letting Claude Code load project files itself. | (a) When a chat opens with a working copy, its session instructions carry one fixed line: read `AGENTS.md` (and `CLAUDE.md`) at the working copy's root before anything else; the model reads the file inside its sandbox; (b) the opener puts the file's text into the session instructions; (c) nothing in MVP 1 | **(a)**. It needs no new data path and no protected change: the plan already carries session instructions, and the model reads the file where it is allowed to. (b) would have the application read the working copy from outside a sandbox, which the application's design forbids (section 4.5 of `app.md`, from the kernel note's section 4.6). (a) relies on the model following one line; a kernel-delivered instructions file is a later design if that proves unreliable. |
| 13 | **What the prototype's admission run is recorded against (MVP 1 line 2.5).** The kernel note's section 4.6 admits a manifest when that same manifest passes the suites. The deployed manifest's digest covers the program's path, the model, the tools and the in-band timeout, and the Admission workflow launches its own plan, so no CI run is of the deployed manifest itself. | (a) For the prototype, record one commit on which every suite but suite 3 passes, with the installed manifest's digest and the differences between the two plans, which the owner accepts; (b) admission runs the installation's exact plan, from its `kerneld.json` | **(a)** for the prototype, and **(b)** before the release gate. The suites need tools the installed plan does not have, so (b) changes the suites and the gate, which are protected, and would hold up the prototype. |

## 5. The owner at the keys: one sitting

Every MVP 1 step that needs the owner's Mac, in the order to do them, in
one sitting of about two hours. Steps 2 and 3 run unattended for most of
it. Each step says what must be true before it, what to type, and what to
expect. Send the seat the outputs listed at the end.

**Before the sitting** (the seat confirms each):

- #122 has merged (step 2 needs its fix to `mitzo-admission`'s in-band
  timeout), and #96 is current with `main` (step 4 runs its script).
- The Apple developer account has the app's App ID (`dev.mitzo.core`) and
  an APNs signing key (`.p8`) downloaded, with its key ID and team ID.
- For step 8 only: today's app serves the six work-item operations at one
  path for the gateway (line 5.2). If not, step 8 waits.

**The steps**

1. **Check the machine, and install Claude Code 2.1.322 natively.** Run the
   checks in `docs/install.md`, "Before you start": Rust, Node, PostgreSQL
   17, Tailscale with MagicDNS, port 8643 free, and `claude --version`,
   which must print `2.1.322 (Claude Code)` from the native binary. If the
   Mac has another version for daily use, install 2.1.322 elsewhere and set
   `CLAUDE_BIN` to it for steps 2, 3 and 5. Use a Terminal that is not
   sandboxed. Plug in the Mac and keep the lid open.
2. **Start the one-hour hold run** (`docs/shadow-run.md` step 3a, from
   #122). Build `mitzo-admission` and the containment gate, then run suite
   4's hold rows with `--hold-secs 3600` under `caffeinate -is`, as that
   step says. It needs no model, no credential and no network, and takes
   about an hour; leave it in its own Terminal and go on. Expect `hold:
   3600 s` in the header, two `PASS` lines and `VERDICT: PARTIAL` (exit 1,
   because only two rows ran). If a hold row fails, run it again alone
   before drawing anything from it.
3. **Shadow run, part 1** (`docs/shadow-run.md` steps 1 to 3):
   `S install`, PostgreSQL 17, then `S dry-run`, where `S` is
   `scripts/shadow-run/shadow-run.sh`. No credential, no model. Expect the
   `ok` lines that document shows, and the dry root moved to the Trash on
   success. Done on 2026-12-22: part 1 passed, and part 2, the live run,
   completed its turn and failed at `no_reply` (section 2.7).
4. **The macOS smoke** (#96): `scripts/smoke.sh` from the same Terminal.
   Expect a real contained session opened, a daemon restart survived, the
   session closed and no process left.
5. **The daily install** (`docs/install.md` steps 1 to 8, without 7), where `S` is
   now `scripts/app-install/app-install.sh`: `S install`, `S postgres`,
   `S kerneld`, `S tls`, `S gateway`, `S plists`, `S start`, then
   `S status`. Expect the gateway to answer at
   `https://<mac>.<tailnet>.ts.net:8643/` with `401`. Then read the installed
   manifest's digest (line 2.5), the last line that
   `grep 'manifest claude-code' ~/.mitzo-app/kerneld/kerneld.log` prints.
6. **The phone.** Trust the local CA on the phone (`docs/install.md` step
   5), build and install the shell from Xcode (`apps/client/README.md`),
   and sign in with the passphrase.
7. **Push** (`docs/install.md`, "Push notifications"):
   `install -m 600` the `.p8` key to `~/.mitzo-app/secrets/apns.p8`, then
   `S push ~/.mitzo-app/secrets/apns.p8 --team-id TEAMID --key-id KEYID
   --environment development` (a shell from Xcode), `S restart gateway`,
   and the `push-test` command it prints. Expect one notification on the
   phone, with no content.
8. **The Work tab, by hand**, if line 5.2 is true (`apps/client/README.md`,
   "By hand, against the real service"). These are real writes, so use one
   test item:
   1. In today's app, make an item named "Work-tab hand run" with one
      child and one artifact larger than 64 KB.
   2. Put the credential today's service gives the gateway in
      `~/.mitzo-app/gateway/work-token` (mode 600), and add a
      `work_items` block to `gateway.json` with the service's `url` and
      that `credential_file`. Then `S restart gateway`; `S status` shows
      it up (a bad block is refused at start-up).
   3. On the phone, open Work: the tree shows today's items, not
      "unavailable", and the test item's child under it.
   4. Search for the item and open it: its brief, children, last updates
      and artifacts match today's app.
   5. Start an edit of its brief on the phone, change the brief in today's
      app, then save on the phone: nothing is overwritten, the page says
      what changed, and your edit is kept to apply or discard. Apply it:
      today's app shows exactly one edit from the phone.
   6. Add an update in today's app, then switch the phone away and back:
      it appears with no pull.
   7. Open the large artifact: it reads in full, identical to today's app.
   8. Stop today's app (or point `url` at an unused port and restart the
      gateway): Work says the service is unavailable, never an empty list.
      Restore it and `S restart gateway`.
   9. Record the date, both commits and a pass or fail for each of 3 to 8
      with the seat, then archive the test item.
9. **Read the hold run's report** from step 2, at
   `~/mitzo-suite4-hold-3600.txt`.
10. **If there is time in this sitting** (MVP 1's exit needs it, then or
    later): enrol his personal Claude account
    (`S stop`, `S enrol personal`, `S start`; `anthropic-oauth` is the
    default kind, and the value is pasted, never shown),
    open one chat on Haiku and send one message. This is the test of lines
    2.9 and 2.10 on the daily installation; the shadow run of 2026-12-22
    showed both on its own.

**Send the seat:** the hold run's report (step 9), the dry run's last
lines (step 3), the smoke's output (step 4), `S status` and the manifest's
digest (step 5), whether the test notification arrived (step 7), and what
step 8 showed or why it waited. The seat then opens the pull request that
raises the admitted hold to the run's result, and records each line's
evidence. The hold sets the in-band timeout, so raising it changes the
manifest's digest: line 2.5 is recorded again for the installation that has
it.

## 6. Keeping this current

The seat's work items carry the live status, updated at each merge. This
document changes when the plan does: a line or slice is added, dropped or
redefined, a dependency changes, or the owner decides something. A merge
alone is not a reason to edit it. Whoever changes the plan may move the
snapshot; they then read every status again at one commit and name that
commit at the top. A line moves between milestones only by the owner's
decision.

## 7. Not verified

- **This document ran nothing.** Statuses are read from `main`'s tree at the
  snapshot, from pull request descriptions, and for owners from the seat's
  ledgers. The owner's shadow run of
  2026-12-22 (lines 2.9 and 2.10, and `no_reply`) is cited from the seat's
  incidents ledger. The cause of `no_reply` is not known: the request file
  does not name the reply path, but the turn's own text does
  (`instruction` in `apps/maintenance/src/exchange.rs`).
- **Run 49342628694** is cited from #76's description, not re-read.
- **Merged pull requests** were read from their descriptions and, for the
  lines that changed in this refresh, from `main`'s code.
- **Compaction (2.4)**: the finding that 2.1.322 does not compact behind
  the relay without a configured window comes from a capture by the MVP 1
  gaps builder, not re-run for this document. A compacting session through
  the whole stack (adapter, kernel, client) has not been run.
- **The working directory and instructions (3.3b, 3.3c)**: read from the
  launcher, the Claude plan and #147's review. Whether a model under the
  profile follows a one-line instruction to read `AGENTS.md` was not run.
- **The personal account (2.9, 2.10)**: the OAuth path is tested against a
  stub (#113). The real API accepted the owner's enrolled credential in his
  live shadow run on 2026-12-22, as reported to the seat; this document did
  not re-run it. How long the credential lasts is not checked.
- **Knowledge in a new chat (slice 17, row 38)** is later than the
  snapshot. The client's tests run against stub answers and show that a chat
  opens only with a text whose digest the device checked, that the owner is
  told when there is no knowledge and chooses whether to go on, and that the
  chat's settings name the revision, or that there is none. What needs a try
  on the Mac, with the services installed: a new chat that answers from the
  owner's real publication, and the same digest check in the phone's own
  browser engine. The read tool, slice 17's other half, is not part of this.
- **Today's app's work-item routes (5.2)** were read from #127's
  description on 2026-12-18 and not re-checked.
- **Section 5's sitting** follows the runbooks as written; the order and
  the two-hour estimate are this document's, not measured. Running step 2
  beside steps 3 to 5 is expected to leave the hold rows unaffected, but
  has not been tried.
- **The parity rows** come from section 8.4 of `app.md`. Their use values are that
  document's inference, not measured.
- **The slices' sizes** are not estimated. N2 is a revision of the kernel
  design note, and may not fit one session.
- **The plan had one independent review**, by a model of another family,
  before the pull request's own review. Its findings (npm, the scope's
  dependencies, compaction) are folded in: N10, slice 29 in MVP 2, and
  line 2.4.
