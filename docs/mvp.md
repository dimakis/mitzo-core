# The first two milestones: MVP 1's exit and MVP 2

This document turns section 8 of [the application's design](app.md) into
two milestones with an exit list each. It designs nothing new. It says what
must be true, where each line stands, who owns it, and what has no owner.

- **MVP 1** is the prototype of [section 8.2](app.md#82-the-prototype):
  the smallest application the owner uses every day beside today's app.
- **MVP 2** is what makes him switch for daily coding: section 8.3's flows
  5 to 8, and the daily functions of section 8.4 that MVP 1 leaves out.
  Which engine that coding runs on is decision 6; until he answers it,
  MVP 2 on Claude Code alone is a pilot, not a replacement.
- **The switch** stays as section 8.4 says: every row of the parity
  checklist covered or dropped. MVP 2 is not the switch.

Statuses were read on 2026-12-18 from `main` at `837ee6f` and from the open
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
out)** are in section 8.2 today, and decision 1 asks to move them.

### 2.1 The stack runs on the owner's Mac

| # | Must be true | Status | Owner |
|---|---|---|---|
| 1.1 | `mitzo-kerneld`, `mitzo-gateway` and PostgreSQL run on the Mac from release builds, kept up by launchd, with the gateway serving the client | open #110: the install for daily use (PostgreSQL, kerneld with its own copy of the pinned Claude Code, gateway on the tailnet), beside the shadow run's (#100, merged) | The install landing worker; **owner's step**: running it |
| 1.2 | `kerneld.json` can name the services the installation uses | merged (#98) | |
| 1.3 | The end-to-end smoke runs the real binaries together on every pull request (Linux) | open #85 | **none** live (its shepherd's chat is offline); owner's bypass merge (`.github/`) |
| 1.4 | The smoke opens a real contained session on macOS, survives a daemon restart and closes it with no process left | open #96 (contains #85) | **none** live; **owner's step**: one `scripts/smoke.sh` run from a Mac terminal |
| 1.5 | The phone reaches the gateway, over the route today's app uses, with authenticated transport | open #110: Tailscale, HTTPS with a local CA limited to the Mac's tailnet name. The phone app is merged (#118, Capacitor around `apps/client`) | The install landing worker; **owner's step**: the App ID, the push key and the first iOS build (`apps/client/README.md`) |
| 1.6 | Devices can be listed and removed, and a login renewed, from a signed-in device | Device logins merged (#71); push registration per login merged (#119). No route lists or removes a device (`apps/gateway/src/http.rs`) | **none** |

### 2.2 A real model, on the owner's personal Claude account

The kernel note (section 4.6) lets a prototype carry the owner's own
sessions before the release gate, on three conditions: its manifest has
passed every admission suite but suite 3 (network), its sessions have no
network but the model relay, and it is marked a prototype.

| # | Must be true | Status | Owner |
|---|---|---|---|
| 2.1 | The admission suites run in CI on macOS for the pinned Claude Code (2.1.322) | merged (#76) | |
| 2.2 | The suites are code-owner protected (decision D11, option A) | merged (#52) | |
| 2.3 | Suite 6's last row, a planting that survives a restart (`6.self-planted.restart`), is on `main` | open #104, the port of #54 (closed) | The #54 port worker; owner's bypass merge (code-owned suites) |
| 2.4 | **Suite 5 covers compaction.** The kernel note's suite 5 row requires a session long enough to compact, with the compaction carried as content and the session not stopped. `crates/admission/src/suite5.rs` has one check, `5.full-session`, a short turn that does not compact. The Claude Code codec treats `compact_boundary` as an unknown subtype (`crates/claude-protocol/src/output.rs`), and the adapter carries unknown system messages as a notice. Whether a session survives compaction today is not known | Not covered: needs a new row in suite 5, and a captured compaction crossing adapter, kernel and client | **none** |
| 2.5 | One full run passes suites 1, 2 and 4 to 8 for that harness under the profile, with 2.3 and 2.4 in it. Run 49342628694 passed 48 of 48 for suites 4 to 6 on #48's branch, before #49 and #54. Suite 2's Claude Code profile test is marked ignored in CI (`crates/relay/tests/claude_code_capture.rs`), so its content is not covered | Partly | **none** to run and record it against the deployed manifest's digest |
| 2.6 | The manifest is marked a prototype, and a session under it has no proxy port and no network profile | The mark merged (#111). The network port is not started by the binary yet (#47), which holds today by absence, not by a check | |
| 2.7 | The approval expiry is no longer than the hold suite 4 showed to work, for both a native tool and a Mitzo tool (kernel note, section 4.6), and the daemon enforces that cap | The cap merged (#111): each approval expires at the earlier of the configured expiry and the manifest's hold. Per-tool expiry in open #125. The one-hour hold run is a runbook step in open #122 | Kernel landing worker; **owner's step**: the one-hour suite 4 run (decision 2) |
| 2.8 | The manifest's tools include the shell and file edits, so a chat can run tests and make local commits in its working copy | open #110 configures read, write, edit and shell | The install landing worker |
| 2.9 | The model relay forwards a real Claude Code session to Anthropic's API | The path from an OAuth enrolment through the custodian and the relay to the upstream is tested in CI against a stub (#113, merged). Never run against the real API | **owner's step**: the live check of #113's steps, on Haiku |
| 2.10 | The owner's personal Claude account is enrolled (`account enrol --kind anthropic-oauth`) | Enrolment merged (#82, #113). There is no refresh: an expired credential must be enrolled again | **owner's step** |

### 2.3 Chats on one account

| # | Must be true | Status | Owner |
|---|---|---|---|
| 3.1 | The chat list, a chat's transcript resumed from its cursor, write, steer, answer an approval, Stop, refusals in words | merged (#101) | |
| 3.2 | The list read from the kernel's current state, with each chat's name, not folded from the log | merged (#99, #128, #129) | |
| 3.3 | Opening a chat, gateway half: a working copy of its own, made before the session opens | merged (#103). #103 said the harness still starts in the kernel's work directory; not re-checked | |
| 3.4 | Opening a chat, client half: the sheet, the account and model, controls by the harness's capabilities | merged (#105) | |
| 3.5 | One steer at a time, messages waiting behind it, held messages taken back, Stop's hold (slice 10) | Gateway merged (#108). Client: a branch with no pull request, its tests not written; handed to a successor | Slice 10 client worker |
| 3.6 | Changing Ask, Agent and Auto from the chat's header | Kernel side merged (#62). The client shows a mode change and sends none; "Switch to Auto" from an approval card is in open #114 | **none** for the header |
| 3.7 | Closing a chat | Kernel side merged. "Close the chat" is offered on a Needs-you item that needs it (#109); not from the chat screen | **none** for the chat screen |
| 3.8 | A long chat opens at its end and pages backwards (slice 9) | Not found on `main` | **none** |
| 3.9 | **Recovery the owner can act on** (section 4.5 of `app.md`; slice 12): after a daemon restart, the restart line and its Acknowledge; an unknown outcome shown with its operation and acknowledged, never resent silently; every client disconnected in the middle of a turn and caught up on return; a login that expires in the middle of a turn affects nothing but the device, and its pending approval can be answered after a new sign-in | The Needs-you list carries the unknown-outcome, recovery-hold and unavailable rows with Acknowledge, Restart and Close (#106, #109). The chat screen shows the notices with no control. Slice 12's tests against the real kernel are not written | **none** for slice 12 |

### 2.4 Needs you, approvals, notifications

| # | Must be true | Status | Owner |
|---|---|---|---|
| 4.1 | Needs you from the kernel's rows (slice 7) | merged (#106, #109) | |
| 4.2 | Approval cards that last and stay listed, with "Ask again" (slice 8) | open #114. How long they last is line 2.7 | The Needs-you landing worker |
| 4.3 | A notification on the phone for each item, withdrawn when answered, carrying no content (slice 14) | The push seam and APNs merged (#112, #119); the phone app merged (#118). Notify and withdraw: open #115; a notification opening its item: open #116. The gateway then switches from no push to APNs | The Needs-you landing worker; **owner's step**: the APNs key |

### 2.5 Work

| # | Must be true | Status | Owner |
|---|---|---|---|
| 5.1 | The Work tab: tree, search, an item's page, edits with expected revisions (slice 3) | merged (#127), against a stub | |
| 5.2 | The Work tab reads and writes the real work-item service, inside today's app, through the gateway with a credential of its own. This is a gateway route, the owner's own; it needs neither tool providers nor the service lifted out (slice 29), and it is not slice 16 | The gateway's pass-through merged (#127). It cannot reach the real service yet: today's app serves four of the six operations over HTTP, and those ask for a live session of today's app; list, search and edit are in-process only (#127's description). Today's app must serve the six at one path for the gateway's credential | **none**: a request to today's app's seat |
| 5.3 | Agents read and update work items (slice 16) **(proposed out, to MVP 2)** | Needs Mitzo tools dispatched to a provider. `mitzo-kerneld` refuses them: "this build has no provider connections for Mitzo tools" (`crates/kerneld/src/session.rs`). The services process does not exist | **none** |

### 2.6 Pipelines

| # | Must be true | Status | Owner |
|---|---|---|---|
| 6.1 | The Pipelines tab against the orchestrator's commands and events (slice 4) **(proposed out, past MVP 2)** | No slice of the orchestrator ([orchestration.md](orchestration.md), section 10) is built; its slice 18, hosting it on the kernel, is not yet a build slice. The background workload that runs on the kernel today is the maintenance client, not a pipeline | **none** |

### 2.7 What MVP 1 lacks, in one list

Nobody owns: the smoke PRs, whose shepherd is offline (1.3, 1.4); device
management (1.6); compaction in suite 5 and the adapter (2.4); running and
recording the prototype's admission (2.5); the mode control in the chat
header, closing from the chat screen, paging, and slice 12's recovery tests
(3.6 to 3.9); and today's app serving the work-item operations to the
gateway (5.2). Lines 5.3 and 6.1 have no owner either; decision 1 proposes
moving them out.

The owner's own steps: the bypass merges of #85, #96 (`.github/`) and #104
(code-owned suites), and his approval of the suite 5 row behind line 2.4;
running #110's install; the App ID, push key and first iOS build of the
phone app; one `scripts/smoke.sh` run; the one-hour suite 4 run (#122); the
live check of #113's model path; and enrolling his personal account.

## 3. MVP 2: switching for daily coding

### 3.1 What it is

MVP 2 is done when the owner does his daily coding in the new application.
Its acceptance is one real task, end to end, on a repository he names: a
seat opens a worker from a work item; the worker installs dependencies,
runs the tests and the build, commits, pushes a branch and opens a pull
request as the agents' principal; a review is answered with fixes; the
pull-request watch wakes the worker on each change; and the owner merges
from the merge view with his own login. Review by another model family is
the manual handoff of today's app until rooms exist (decision 8). A
clone, commit and push alone does not meet it.

It covers section 8.3's flows 5 to 8:

| Flow | MVP 2 covers |
|---|---|
| 5. Two or more model accounts, with usage | The picker and accounts page (slice 24): spent budget and refused credential in Needs you, "sign in again", "continue on another account", the daily cap |
| 6. A seat with workers | Seats, the open-worker card, the session inbox, questions, fresh context (slices 15 to 23), and the seat's ledgers (slice 31, which needs the work-item service lifted out, slice 29) |
| 7. Coding that ends in a pull request, watched to merge | Fetch, push and package installs through the network relay as the agents' own GitHub principal; the pull-request watch (slice 25); the merge view (slice 26) |
| 8. Outside services | The provider framework, and the read providers decision 7 names; anything that writes outside always asks |

And the parity checklist's use-1 rows (section 8.4 of `app.md`) that neither MVP 1 nor
flows 5 to 8 cover:

| Row | Function | In MVP 2 as |
|---|---|---|
| 5 | An agent's question to the owner | Slice 20, in the seat track |
| 14 | Context in use, and compaction | Slice 9's header figure; carrying compaction is MVP 1 line 2.4 |
| 38 | Published knowledge in a session's instructions, and read by agents | Slice 17 |
| 50 | The phone app: installed, push, biometric unlock, the route | Slice P4, unless MVP 1 already did it (decision 3) |

Plus 5.3, if decision 1 moves it here.

MVP 2 leaves out: the Pipelines tab and the orchestrator (decision 1);
rooms (decision 8); the work items' migration to PostgreSQL and the
production database's operations (slices 27, 28 and 30); and every use-2 and
use-3 row. Codex is in or out by decision 6. Each stays in section 8.4,
required for the switch.

### 3.2 The critical path

What each step waits for, taken from the slice tables of section 3.3
("after" covers both the Build and the Integrates-after columns):

| Step | Waits for |
|---|---|
| N1 git reads (#47) | Nothing |
| N2 kernel note: writes, renewal, npm rules, suite 3 | The owner's acceptance, and his approval of its reviewed copy into `docs/kernel.md` |
| G1 the App | The owner |
| N3 real-App token experiment | G1 |
| N4 network port in sessions | N1, N3, N2's renewal interface, P2 |
| N5 `gh` reads | N1 |
| N10 npm | N1, N2's npm rules |
| N6a Judge write rows | N2 accepted; the owner's approval (`judge/`) |
| N6b kernel write rows | N6a |
| N7 push and pull-request grammar | N6b, N5 |
| N8 suite 3 | N4, N5, N7, N10; the owner's approval (code-owned suites) |
| N9 network prototype | N8, MVP 1's manifest, decision 4 |
| 15 services as a provider | P1, P2 |
| Seats, inbox, work-item tools, outside reads | 15 |

Four things set the date, and each is serial inside itself:

1. **The network relay** (#47, open). It forwards `git` reads for granted
   repositories and refuses every push with `writes_not_enabled`. The
   binary does not start its network port yet (enrolment frame v2). The
   `gh` grammar, the npm profile, redirects, token renewal and held effects
   are not in it.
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
   key of its own (slice G2).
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

The chain with the most serial steps is N2, N6a, N6b, N7, N8 and N9: a
kernel design revision, then its rows in the Judge and the kernel, then the
push grammar, then the suite. Three of those steps also wait for the owner's
approval of a protected path: N2's copy into `docs/kernel.md`, N6a under
`judge/`, and N8 in the code-owned suites. No slice is estimated, so this is
the order to start in, not a date. Start N2 first.

### 3.3 Slices

Each fits one working session and ends with tests that pass in CI with no
model call, as in section 9, except these: G1 and G2 are settings checked
against GitHub; N2 is a design revision the owner accepts, and may take
more than one session; N3 runs against real GitHub; P4 is checked by an
install on the phone; and N9, C3 and the MVP 2 acceptance run on the
owner's Mac against a real model.

**Build** says what a slice can be written against now (a stub, or what is
merged). **Integrates after** says what must land before its acceptance
can pass for real. A slice can land now only when its Build column says
"Now" or "Done" and its Integrates-after column says "Nothing". Slice
numbers of section 9 are kept where a slice is already there.

**Protected paths.** A slice that changes `judge/`, `docs/kernel.md`,
`schemas/`, `.github/` or the admission suites (code-owned once #52 lands)
goes in its own pull request and waits for the owner's approval, as
`AGENTS.md` requires. Those are N2's copy into `docs/kernel.md`, N6a, N8,
and the suite 5 row of MVP 1 line 2.4.

**Files shared by several slices.** `crates/kerneld/src/main.rs` (its
configuration) and `crates/kerneld/src/session.rs` (launch and providers)
are changed by #98, P2 and N4, and the relay's network module by #47, N4,
N5, N7 and N10. Each lands in that order, one at a time, and the next is
updated from `main` before it is reviewed.

**Track G: the agents' GitHub principal**

| # | Slice | Build | Integrates after | Acceptance tests |
|---|---|---|---|---|
| G1 | **The App.** The owner creates a GitHub App on his account and installs it on the repositories agents work in. Permissions: contents and pull requests write; checks, actions and metadata read; no administration, no secrets, no workflows. The App has two private keys, each revocable on its own, and neither is ever in a session: one held by today's app's server-side credential store for G2, revoked when today's app retires; one enrolled with the kernel's custodian at N4, never leaving it. Each holder mints short-lived installation tokens. A change to `.github/workflows` cannot be pushed by this App; those pull requests stay on the owner's own path, or need a separate identity installed only where needed (decision 5) | **Owner's step** | Nothing | The installation exists with exactly those permissions. A token minted from it cannot change a ruleset, a branch protection or a secret, cannot push a workflow file, and cannot merge a pull request whose required review is missing (checked against GitHub once, by hand, and recorded). |
| G2 | **Today's agents as the App.** Today's app (its repository, `dimakis/mitzo`, and its host) mints installation tokens from its own key in its server-side credential store and gives agents only those tokens; pushes, pull requests and review replies are made as the App. It covers the repositories the App is installed on, this one and `dimakis/mitzo` first | A request to today's app's seat, for the minting path | G1; then the owner checks each covered repository's rulesets and branch protection: owner code-owner review required, and neither the App nor any agent credential on a bypass list | The key is in no session, environment or log an agent can read, and a token lasts at most an hour. A protected-path pull request on this repository that changes no workflow file, opened by an agent, merges after the owner's approving review with no bypass. The agent's credential is refused an administrator merge. The merge gate's checks are unchanged. |

**Track N: the network relay and suite 3**

| # | Slice | Build | Integrates after | Acceptance tests |
|---|---|---|---|---|
| N1 | **Land #47**: `git` reads through the relay | Done | Nothing | #47's tests: the real `git` client clones, fetches and lists a granted repository through a stub upstream; a repository outside the grant, another authority, a mismatched name and a push are refused; no secret in the log. |
| N2 | **Kernel design revision: network writes.** The relay's rows for a held effect; token renewal by the re-enrolment frame; the held-client rule against the harness's shell timeout; the class of each write; the npm profile's rules; and suite 3's rows in full, each tracing to an invariant of section 4.7 | Now; a design document with an independent review | The owner's acceptance, and his approval of its reviewed copy into `docs/kernel.md` | Every write the push and pull-request grammars allow has a row, a class and an approval route. An approval is bound to the operation's canonical target, its relevant headers, its bounded body digest and length, and the grant's revision, and dispatch checks them again. Every suite 3 row cites a section. The owner has accepted it. |
| N3 | **Experiment E1 with the real App** | After G1 | Nothing | Recorded, each against GitHub: how long minting takes; whether the repository limit holds for REST, GraphQL and `git`; whether the token reads public repositories outside the installation; revocation; renewal before the hour. The kernel note's open questions for E1 each have an answer or a stated gap. |
| N4 | **The network port in a session**: enrolment frame v2; the custodian mints a session's token at open and renews it; the launcher sets the proxy and the certificate variables (`GIT_SSL_CAINFO`, `SSL_CERT_FILE`, `NODE_EXTRA_CA_CERTS`) | After N1, against a stub custodian | N3; N2's accepted renewal interface; P2 (shared files) | A contained session clones a granted repository through a stub. A token is replaced before its expiry with a fetch in flight, and the fetch completes; a renewal that would widen the repositories or permissions is refused. The token is in no argument, environment, file or log the session can read. A session whose manifest names no network profile has no proxy port. Both ports are quarantined, and after a kernel restart a new relay is never given an old session's port. |
| N5 | **The `gh` read grammar**: REST, GraphQL by document digest, listed redirect hosts | After N1 | Nothing | Captured `gh` 2.104 commands for viewing pull requests, checks and run logs pass through a stub. An unlisted GraphQL document is refused. The `CONNECT` target, the TLS name and the HTTP host must agree. A redirect is followed as a GET, without the token, at most three hops, to listed hosts only. |
| N10 | **The npm profile**: the captured npm 11.21 grammar for `npm ci` and `npm audit`, registry and archive hosts, install scripts off with an empty exception list | After N1 | N2's npm rules | A project's `.npmrc`, lockfile or package configuration that names another registry, a git dependency or an unlisted host is refused, and nothing reaches it. A direct connection that bypasses the proxy fails. `npm audit`'s compressed request passes. A package with an install script installs without running it. |
| N6a | **The write rows in the Judge**: scenarios and the reference model, under `judge/`, in a pull request of their own | After N2 is accepted | The owner's approval (`judge/`) | Judge scenarios for each new row pass on the reference model, each citing its row, and each planted bug is caught. |
| N6b | **The write rows in the kernel** | After N6a | Nothing | The Judge passes the kernel on every new row. A held push is raised as one operation of its session, approved, and dispatched once. A kill at each step reconciles with no write repeated, and a write whose upstream answer is unknown is never sent again. A grant or mode change while a write is held, a session stopped, and a client that disconnects or times out before the approval each cancel the write. |
| N7 | **The push and pull-request grammar**: `git` receive-pack with a cap per push; `gh` create a pull request, comment, reply to a review | After N6b and N5 | Nothing | A push to a granted repository is held, asked, and forwarded once. A push of several refs where one is refused reports each ref in `git`'s own report. A body that changes after approval is refused. Merge, ruleset and secret routes are refused whatever the approval says. A credential that can carry administrator rights is refused at enrolment. |
| N8 | **Suite 3** in `crates/admission`, under the profile, on macOS, with the pinned `gh`, `git` and `npm` | After N4, N5, N7 and N10 | The owner's approval (code-owned suites) | Every row of N2's suite 3 passes for Claude Code, including the negative histories of N4, N6b, N7 and N10. A narrowed run is reported partial and not admitted. |
| N9 | **A network prototype admitted** (decision 4), and the first real pull request | After N8 and MVP 1's manifest | Decision 4 | Every suite, 3 included, passes for the exact network-enabled manifest. On the owner's Mac, a chat clones a repository, installs its dependencies, runs its tests, commits, pushes a branch and opens a pull request authored by the App, with every write asked. |

**Track P: tool providers and seats**

| # | Slice | Build | Integrates after | Acceptance tests |
|---|---|---|---|---|
| P1 | **The services process**: the rest of slice 1, under `apps/`, with its own PostgreSQL role and the gateway's channel | Now | Nothing | Slice 1's checks of roles and rights, for services: it cannot load the owner's kernel credential or his GitHub login, and its role has no right on the gateway's schema. |
| P2 | **Provider connections in `mitzo-kerneld`**: `providers` in `kerneld.json` (as #98 does for services), the `provider:<name>` caller, dispatch of Mitzo tool calls with the provider deadline | Now | #98 (shared files) | Against a stub provider through the real daemon: a tool call is dispatched once, by operation ID. With the provider down, the call is denied as the kernel specifies and the turn goes on. After a daemon restart, no call is dispatched twice. A tool not in the table cannot be called. |
| 15 | Services as a provider | After P1 and P2 | Nothing | Section 9. |
| 29 | Work items: the service on its own, lifted out of today's app | Now | Nothing | Section 9. |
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
| 24 | Accounts and usage | Now (the relay reports to the kernel: #63) | Nothing | Section 9. |
| 25 | The pull-request watch | Now, against a stub | 18 for its wake; N9 for a real pull request | Section 9. Its credential is a token of the App minted with read permissions only. |
| 26 | The merge view | Now, against a stub | N9 and G2 | Section 9. A merge is made with the owner's own login, from a signed-in device. |
| P4 | **The phone shell**, if MVP 1 does not have it (decision 3) | Now | Nothing | The client installed on the phone over the route today's app uses, with authenticated transport. Push for Needs you carries no content. Biometric unlock guards the app. A revoked device and an expired login stop its push and its access. |

**Track C: Codex, only if decision 6 puts it in MVP 2**

| # | Slice | Build | Integrates after | Acceptance tests |
|---|---|---|---|---|
| C1 | **The Codex driver in `mitzo-kerneld`**, over the codec of #51 | After #51 | Nothing | The admission suites' Codex fixtures run through the daemon against a stub model. |
| C2 | **The Codex home rebuilt before each launch**, which closes the known gap `6.self-planted.restart` for Codex | Now | Nothing | That row passes for Codex under the profile. |
| C3 | **A Codex manifest admitted** with every suite, 3 included, and an OpenAI account in the picker | After C1, C2 and N8 | Nothing | Every suite passes for the exact Codex manifest; a chat on Codex opens a pull request as N9 does. |

Tracks G, P, A and C run in parallel with N. Within N: N1, N2 and (after
G1) N3 start at once; N5 and N10 follow N1 and run beside each other and
N2; N4 follows N1 and integrates after N3, N2 and P2; N6a, N6b, N7, N8 and N9 are
serial.

## 4. Decisions for the owner

| # | Question | Options | Recommendation |
|---|---|---|---|
| 1 | **MVP 1's scope.** Agents updating work items (5.3) and the Pipelines tab (6.1) wait on things nobody has started: tool providers, and an orchestrator with none of its slices built and its kernel hosting not yet designed. | (a) Agents' work-item tools move to MVP 2; the Pipelines tab moves past MVP 2, with the orchestrator as its own track toward the switch; background runs stay where they are; (b) both to MVP 2, which then needs the orchestrator's slices 1 to 14; (c) keep both in MVP 1 | **(a)**. Neither blocks daily use beside today's app. The Work tab's route to the real service (5.2) stays in MVP 1. |
| 2 | **The prototype's approval expiry.** The kernel caps it at the hold suite 4 ran: 150 seconds today. The daemon says an hour; the application chose a day. | (a) Run suite 4's two hold rows, a native tool and a Mitzo tool, once at an hour on the Mac for the exact deployed manifest; the daemon enforces the cap; a day follows with a day's run; (b) a day's run now; (c) accept 150 seconds | **Decided on 2026-12-17**: (a), and the expiry is configurable per tool in `kerneld.json`, capped at the admitted hold; an hour is the default once his suite 4 run proves it. It says nothing about holding a network write, which N2 settles against the shell's timeout. |
| 3 | **The phone in MVP 1.** Notifications need a push channel, and the phone a route to the gateway; neither is designed (parity row 50). | (a) Port today's native shell as a second installed app pointing at the new gateway, over today's route, in MVP 1, with P4's acceptance; (b) MVP 1 in the phone's browser with no push, the shell in MVP 2 | **Decided on 2026-12-17**: (a), as a Capacitor shell around the one web client behind a native-bridge seam, so the wrapper can be swapped by adding one adapter (#118). |
| 4 | **Network before the release gate.** This is a new exception. D3 allowed a prototype with no network but the model relay, and does not cover this. | (a) A network prototype for his own sessions, once suite 3 in full and every other suite pass in development tests for that exact manifest, every write asking, merge, ruleset and secret routes refused; (b) no network until the release gate | **(a)**. The release gate does not move. Without it, MVP 2 waits for the release. |
| 5 | **The agents' principal.** | (a) A GitHub App on his account with two keys, as G1 says: one in today's app's server-side credential store, so today's agents adopt it first (G2), and one in the kernel's custodian from N4; workflow changes stay on his own path; (b) the same, plus a second identity that can push workflow files, installed only where needed, still under his required review; (c) a machine user with a fine-grained token | **(a)**, subject to N3's result. The kernel note prefers an App: tokens limited per session and repository, and an hour's life. G2 ends most bypass merges before the relay can push; workflow pull requests are few. |
| 6 | **Which engine MVP 2 is for.** On 2026-12-14 he said OpenAI is his main provider for work. Codex's manifest is held on a known gap, and the daemon has no Codex driver. | (a) Codex in MVP 2 (track C); (b) MVP 2 on Claude Code, named a Claude pilot, Codex after it | **His answer decides it.** If most of his daily coding is on OpenAI, **(a)**: without it MVP 2 does not move his coding. (b) is shorter, and honest only as a pilot. |
| 7 | **Outside services in MVP 2.** | (a) Reads for coding: web search and fetch, and the issue tracker; mail, calendar and documents later unless he names them; every write stays in today's app; (b) also mail, calendar and documents reads; (c) all of rows 41 to 45 | **(a)**. These are what a coding task reads. Each read still needs its own credential custody, scope and disclosure rule, so each is its own slice. |
| 8 | **Rooms.** Open #29 has eleven slices and none started. | (a) After MVP 2; review by another model family is a named manual handoff in today's app; (b) rooms in MVP 2 | **(a)**. Rooms need the inbox and seats, which MVP 2 builds first. A member on another engine is decision 6's question, not this one. |

## 5. Keeping this current

The seat updates a line's status when the pull request that moves it
merges, and adds an owner when it assigns one. A line moves between
milestones only by the owner's decision.

## 6. Not verified

- **Nothing here was run.** Statuses are read from `main`'s tree, pull
  request descriptions and the seat's workers and merge-queue ledgers on
  2026-12-18.
- **Run 49342628694** is cited from #76's description, not re-read.
- **Merged pull requests** were read from their descriptions; their code
  was not re-read for this refresh.
- **Compaction (2.4)**: what happens to a session that compacts today is
  not known. The codec and the adapter were read; nothing was run.
- **The personal account (2.10)**: the OAuth path is tested against a stub
  (#113). Whether the real API accepts the credential the owner enrols, and
  how long it lasts, is not checked; the live check will show it.
- **Tool provider dispatch**: read from one refusal message in the daemon
  and from `kerneld.json`'s fields, not from the kernel library's tests.
- **The parity rows** come from section 8.4 of `app.md`. Their use values are that
  document's inference, not measured.
- **The slices' sizes** are not estimated. N2 is a revision of the kernel
  design note, and may not fit one session.
- **The plan had one independent review**, by a model of another family,
  before the pull request's own review. Its findings are folded in.
