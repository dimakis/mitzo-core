# Mitzo kernel, version 1: scope and lifecycle

**Public copy of kernel design note revision 34 (accepted). Pinned to
the private source at commit bf5e545e. Normative where it states rules.**

The kernel design note is written and reviewed in the owner's private
workspace. The owner accepted revisions 28 and 34 on 2027-01-02 (decisions
V29 and V34; sections 21.9 and 27.8). Revision 34 is the contract the builders
code to. It replaces revision 32 (decision V32; section 25.9), and has the
changes of revision 28 too, which keeps its number although 31 and 32 were
accepted before it. The numbers 29, 30 and 33 are given to other work, and
sections 22, 23 and 26 are kept for them. This file is a reviewed copy of
revision 34, for this
public repository, made under the owner's decision D10 (section 13.1), so
that documents here can link to the contract instead of citing a private
note by section number.

**What revision 34 changes** is that a key of a company's own gateway can be
enrolled, and that it can only ever go to that gateway (section 4.3,
`ENROL-address`). Such a gateway speaks Anthropic's API at an address of its
own, and often gives keys that start with `sk-`, which the relay refuses for
the other kinds. The address is saved together with the key and cannot be
changed, and the owner sees it before confirming. No row changes. Section 27
lists every change.

**What revision 28 changes** is three things. A chat can be opened at a
thinking level. The model and the level of an open chat can be changed, which
counts from its next message. And an account's own list of models limits which
of them a chat on it may use (section 3.5, `LEVEL-open`, `RUN-change` and
`ACCOUNT-models`). The state reads also say what a chat runs on. Rows 1a and 1b
are corrected to what revision 21 decided: a report from an instance that was
replaced is counted and not answered. Section 21 lists every change.

**What revision 32 changed** is that one edit may name several files, and that
it is allowed only if every one of them is inside the session's write roots
(sections 3.11 and 4.6, `POL-N-edit-paths` and `MAN-edit-paths`). One file
outside, and the whole edit is denied. Codex edits this way; until now the
kernel could read one path only. An edit by Claude Code is decided as before.
No row changes. Section 25 lists every change.

**What revision 31 changed** is that every kind of approval can be answered
from a notification, on the phone and on the watch (section 3.12,
`EV-notify`). The application's own view there shows the whole request, by
scrolling or in pages. For the contents of a long file it may show the name and
the size instead, and say that the contents are not shown (`EV-summary`). No
row changes, and the kernel changes nothing. Section 24 lists every change.

**What revision 25 changed** is four things. A chat can show a reply as it is
written, the model's thinking, how full the context is, and a sub-agent's
work under the call that started it; text that is still being written is
shown and never stored (sections 3.10, 3.12 and 3.12.1). A network write that
was already released when its session stops gets up to five seconds to report
what became of it, and the stop itself waits for nothing (section 4.7.1,
`REL-stop`). The log has an installation ID, so a service can tell that the
data directory was replaced (section 3.12.2). And two paths are in the launch
manifest's digest by role, so the same manifest can be tested on one Mac and
used on another (section 4.6, `MAN-role`). Section 18 lists every change.
None of revisions 25, 28, 31, 32 and 34 is built yet.

**What revision 27 changed** is that an account whose saved key file is
damaged can be removed from any device the owner is signed in on (section
4.3, `ENROL-unreadable`). For that, every device is first shown that the
file is damaged, which none was before. A file that only looks bad, after a
rollback or a passing disk error, is told apart and cannot be removed from a
device, because its key may be good. It also corrects one statement of
revision 26: a turn sent to a chat whose account is gone is refused before
anything is launched, as the kernel already does (row S8's guard). No row is
added. Section 20 lists every change. None of it is built yet, but for that
check.

**What revision 26 changed** is that an API key can be replaced or removed
from any device the owner is signed in on, where until then both had to be
done at the Mac (section 4.3, `ENROL-change`, `ENROL-in-use` and
`ENROL-notice`). Each credential has an ID, so a late or repeated request
cannot undo a later change. A running chat keeps the key it was launched
with, and its next launch uses the new one. The owner's other devices show
every change. No row of the transition table changes. Section 19 lists
every change. The kernel has it (pull requests 241 and 242).

**What revision 24 changed** is three things. An agent can write a normal
file in one call: a tool call has a size limit of its own, 256 KiB, where
the kernel before it denied a call of more than about 1.6 KB, and nothing
more is set aside for a session (sections 3.8 and 3.10). A long turn is not
ended for the size of its tool calls and results until they pass a limit
of their own, 16 MiB (section 3.10). And an API key can be added from any
device the owner is signed in on, where until now it had to be done at the
Mac (section 4.3). Section 17 lists every change.

**What revision 23 changed** is what three commands name, so that a busy
session can no longer block the owner from taking authority away. A
revocation names only the session and the store generation. A change of
mode, or of the named-tool overrides, names the policy revision in place
of the session revision (section 3.6, step 6). No row of the transition
table changes, and no other command.

**What revision 22 added** is the network writes that revision 21 left to
the relay slice: the class and approval route of every write the push and
pull-request grammars allow, the approval's binding and its checks at
dispatch, token renewal, the held client, the npm profile's rules and
suite 3 in full (sections 4.7.2 to 4.7.7). Section 4.7.2 says what then
runs unasked in Auto.

**The rules are the source's.** Every state, transition, rule, table,
interface, admission requirement, decision and open question below is the
source's text. Nothing was reworded to change what a rule says. If this copy
and the pinned source are ever found to differ about a rule, the source
governs and the difference is a defect in this copy. This copy changes only
when a later revision of the note is accepted and a new copy is reviewed.

**What was changed for publication.**

- **Names.** The owner is named by role. No other person, private
  conversation or private work item is named, and no private report is
  cited by an identifier: a private study is referred to by a general
  title only (the capability audit, the agent-hub research, the phone UX
  study, the Symposium design). A review is
  cited without saying who made it ("a review", "an independent review").
  "The author" stands for whoever wrote the passage it appears in. The
  owner's work-tracking system is called "the work items", and its service
  "the work-item service".
- **Cuts.** Each passage that was cut is listed by section under "Omitted
  from the public copy", below.
- **Section numbers are the source's**, so a citation by section number
  holds for both. A reference to an omitted section (4.3.1, 4.3.2, 4.5, 10
  to 12, 15.5, 15.6, 16.5, 16.6, 17.7, 17.8, 18.8, 18.9, 19.7, 19.9, 20.7,
  20.8, 21.7, 21.8, 24.6, 24.7, 25.7, 25.8, 27.6, 27.7, and most of 13 and 14) points into the private source.
- **"Contract"**, as in "contract 7.5" or "contract section 6.4", and
  "revision 4", refer to an earlier and fuller design that this note
  narrows. It is not public. Where the two disagree about version 1, this
  note governs.
- **Section 14.2's Adopted rules are carried, not folded.** Section 14.9
  of the source asks the copy to fold each Adopted row of section 14.2
  that names no text change into the section or row its "Where" column
  names. Sixteen such rows (R10, R12 to R18, R21, R30 to R34, R44 and
  R45) are rules that exist only in that table. This copy carries them
  as written, in section 14.2, rather than rewriting normative table
  rows. Each is the rule for the section or row it names, and section
  14.2 is normative for them. Where section 14's head says the copy
  folds them, read section 14.2.
- **One cross-reference corrected.** In section 3.12, `history_rotated`'s
  resume position is "the cursor bullet above"; the source says "below",
  but the cursor bullet comes earlier in the same list. No rule changes.
- **One open item was closed with the copy of revision 22.** Section 15.4
  says the MVP plan's wording is still to be matched to decision V20.
  `docs/mvp.md` was matched in the pull request that made the copy of
  revision 22 (pull request 184); the item is kept as the source has it.
- **Revision 24 has been built since it was written** (pull requests 221,
  222, 224, 227 and 230). One sentence in section 4.3, on what the relay does with
  a provider's error, is corrected for that; no rule changes. Elsewhere,
  where the text says what the kernel, the store or the relay "as built"
  does about the size of a call, a turn's calls and results, or adding a
  key, and where it says that nothing in revision 24 has been run, it
  describes the code before those pull requests. Section 19.5 lists three
  faults in the custodian; pull request 224 fixed two of them (a removal is
  flushed, and the Mac's command takes the lock).
- **Experiments 1 to 5** are cited by number. Their reports are not public.
- **Evidence labels** in square brackets are kept as written: `[run]` seen
  in a run, `[src]` read in source, `[doc]` read in documentation, `[NV]`
  not verified.

**Nothing in revisions 22 to 28, 31, 32 and 34 had been modelled or run** when each was
written, but for the captures section 18.4 gives. Section 9 lists what is
not verified.

**How to read this note.** The parts that say what version 1 must do are
sections 1 to 3, the statements at the head of section 4, sections 4.1, 4.2,
the head of 4.3, 4.4.1, 4.6 and 4.7, sections 5 and 7, and the sixteen
Adopted rows in section 14.2 (see "What was changed for publication").
Section 3.13
gives an identifier to every rule that has no row number. Section 8 records
the decisions, section 9 what has not been verified, section 13 the
owner's decisions on revision 20's eleven questions, section 14 his
decisions on revision 21's three, what was still open, and the per-tool
approval expiry, section 15 his decisions on revision 22's three, what
that revision changes and what is still open, section 16 the same for
revision 23, section 17 the same for revision 24, section 18 the same for
revision 25, section 19 the same for revision 26, section 20 the same for
revision 27, section 21 the same for revision 28, section 24 the same for
revision 31, section 25 the same for revision 32, and section 27 the same for
revision 34. Each change these revisions made in sections 1 to 9 names its
revision where it is made.

## Omitted from the public copy

| Section | What was cut |
|---|---|
| Front matter | The provenance record: the list of sources, who verified what and when, and the change notes of revisions 1 to 28, 31, 32 and 34. |
| Status preamble | The review milestones of revisions 16 to 28, 31, 32 and 34 and how each acceptance was relayed. This header replaces it. |
| 3.5 | One sentence on who orders the build work for the `fresh` start kind. |
| 4.3 | One paragraph comparing the design with the existing application's network access, and a defect found in that application. |
| 4.3.1, 4.3.2 | The record of experiment 3's terminal runs and of the live relay turn. |
| 4.4 | The record of experiment 1 and its three terminal runs. Kept: the head of the section, the rule that a harness's own sandbox is switched off, and the conditions that became requirements. The outcome is section 4.4.1. |
| 4.5, 4.5.1, 4.5.2 | The stated direction towards a separate sandbox backend, and the record of experiments 4 and 5. Decision V4 in section 8 records the outcome. |
| 4.7 | One sentence on the owner's present GitHub set-up. The rule it stood beside is kept. |
| 8 | For each decision: the conversation it was made in and who relayed it. For V3: how the experiments were run. |
| 9 | The items that record which review read which commit, who relayed which statement, and where raw run output is kept; and the figures carried over from the earlier design. |
| 10 to 12 | The answers to the reviews of revisions 16 to 18, one disposition for each finding, including the list of crate defects in section 11.5. History: where they describe a rule, sections 1 to 9 are the rule. |
| 13 | The list of inputs; sections 13.2 to 13.11 (one disposition for each builder's question); sections 13.13 to 13.15 and 13.17 (the answers to the reviews of revision 20); in 13.1, the reviewer's view of each question and a note on approvals to be asked for later; in 13.18, one review finding. Kept: 13.1, 13.12, 13.16 and 13.18. |
| 14 | The list of inputs; in 14.2, every row but the Adopted rows that name no text change (the others' changes are in sections 1 to 9); sections 14.2a to 14.7 (one disposition for each builder's question, and what each builder changes); 14.9 (what this copy takes); 14.10 to 14.16, 14.20, 14.21 and 14.23 (the answers to the reviews of revision 21 and of its amendment); in 14.17 to 14.19, the conversations the decisions were made and relayed in. Kept: 14.1, those rows of 14.2, 14.8, 14.17, 14.18, 14.19 and 14.22. |
| 15 | The list of inputs; in 15.1, one finding's number in a private report; 15.5 (what this copy takes); 15.6 (the answers to the reviews of revision 22); in 15.7, which commits were accepted and reviewed, and where the last checks are recorded. Kept: 15.1 to 15.4 and 15.7. |
| 16 | The list of inputs; 16.5 (what this copy takes); 16.6 (the answers to the review of revision 23). In 16.7, where the acceptance was given, and a question the owner asked before it with the answer he got. Kept: the head of the section, 16.1 to 16.4 and 16.7. |
| 17 | The list of inputs; 17.7 (what this copy takes); 17.8 (the answers to the reviews of revision 24). In 17.9, where the acceptance was given and who relayed the questions. Kept: the head of the section, 17.1 to 17.6 and 17.9. |
| 18 | 18.8 (what this copy takes); 18.9 (the answers to the reviews of revision 25). In 18.10, where the questions and the acceptance were put and answered. Kept: the head of the section, 18.1 to 18.7 and 18.10. |
| 19 | 19.7 (what this copy takes); 19.9 (the answers to the review of revision 26). In 19.8, where the acceptance was given and who relayed the questions. Kept: the head of the section, 19.1 to 19.6 and 19.8. |
| 20 | 20.7 (what this copy takes); 20.8 (the answers to the review of revision 27). In 20.9, where the acceptance was given and who relayed the question. Kept: the head of the section, 20.1 to 20.6 and 20.9. |
| 21 | 21.7 (what this copy takes); 21.8 (the answers to the reviews of revision 28). In 21.1 and 21.9, where the questions were put and answered. Kept: the head of the section, 21.1 to 21.6 and 21.9. |
| 24 | 24.6 (what this copy takes); 24.7 (the answers to the reviews of revision 31). In 24.8, where the questions were put and answered. Kept: the head of the section, 24.1 to 24.5 and 24.8. |
| 25 | 25.7 (the answers to the reviews of revision 32); 25.8 (what this copy takes). In 25.9, where the questions were put and answered. Kept: the head of the section, 25.1 to 25.6 and 25.9. |
| 27 | 27.6 (what this copy takes); 27.7 (the answers to the reviews of revision 34). In 27.1 and 27.8, where the questions were put and answered. In 27.1, 27.4, 27.8 and section 9, what is known of the owner's own gateway. Kept: the head of the section, 27.1 to 27.5 and 27.8. |
| Throughout | Identifiers of private conversations, messages, work items and reports, and the names of reviewers. |

## 1. What version 1 is

The first kernel that can carry the owner's real Claude Code chats, with one
gate, one log and honest recovery. Nothing else.

**It is the base of a new application, not a new route inside the existing
one** (decision V11, the owner, 2026-12-10). The kernel does not go in behind
the existing Mitzo server, and no chat is moved across. A new application is
built on the kernel, and the existing Mitzo keeps running beside it until
the new one covers the daily work. Two things are shared between them, and
only two: the work items and the knowledge publication. In this note, "the
Mitzo server" and "the application" mean the server of that new
application.

| In version 1 | Deferred, and why |
|---|---|
| **One owner.** The installation has a single fixed owner. Every record carries that owner. Any request naming another is refused. | Multiple users and organisations. The second review found that an unrestricted act-for-user credential is authority to impersonate everyone. That needs a delegation model first. |
| **macOS only.** | Linux. Containment differs per platform and has to be proven on each. |
| **Claude Code is the harness of the release gate**, driven directly over its stdio protocol. **A second harness kind, Codex CLI, is admitted as its own launch manifest** when that manifest passes the admission suites of section 4.6 (decision V16, the owner, 2026-12-11). Admitting it is not a condition of the version 1 release, and failing to admit it blocks nothing. Revision 19 said "Claude Code only" and deferred Codex. | ACP adapters. Any third harness. The existing Mitzo's Codex chats stay in the existing Mitzo; none is moved across. |
| **A fixed set of tool providers**, named in configuration at start. | Providers that register at run time. |
| **One grant per session**, set at open. It can be revoked. Sub-agents use the session's grant unchanged. **A grant's life does not depend on any client's login**: only a revocation, the grant's own expiry or a close ends it (section 3.6). **A grant can name Mitzo tools that are allowed in every mode** (section 3.11; decision V10). | Narrower grants for sub-agents, and delegation depth. Standing approvals for shell or any other native tool: those are still decided one operation at a time, by the mode. |
| **Three account kinds through one relay**: an Anthropic API key, a Claude subscription and an OpenAI API key (section 4.3; decision V16). **A fourth, the ChatGPT subscription, if the experiments of section 9 allow it.** The harness holds a stand-in for every kind and cannot tell which account pays. | Anthropic models through Google Vertex, and any credential that must be renewed during a session. Both need a renewal the relay does not do. |
| **Ask, Agent and Auto modes**, with the trust statement in section 4. All three run under one sandbox profile, and the mode can be changed at any time (sections 3.9 and 3.11). | A mode that is read-only by the sandbox. The extra "Sandboxed" mode. The second review found it not yet distinct from Auto. Changing the model or the level inside a running harness instance; from revision 28 a chat changes them with its next instance (section 3.5). |
| **Bounded storage.** At capacity the kernel refuses new work, and keeps a reserve so that work already admitted can finish (section 3.10). Nothing is deleted. | Retention, redaction and snapshots. The review found them outlined, not specified. Version 1 makes no redaction promise. |
| **Native resume in one safe case** (section 5). | General native resume. |
| **Network work from the session's shell**, through its relay: `git`, `gh` and `npm`, with every write gated (section 4.7; decision V6, 2026-12-09). | Other registries and general web access, until they are named. |
| **Steering** a running turn (section 3.5; decision V7, 2026-12-09). | — |
| **A new application built on the kernel**, sharing the work items and the knowledge publication with the existing Mitzo (decision V11, 2026-12-10). | Running behind the existing Mitzo server; moving routes or tool families across one at a time; importing existing chats, their transcripts or their receipts; keeping the existing client protocol working. None of these is planned. |
| **The kernel is its own long-lived process.** The application's server is one of its clients. Clients come and go without touching a session (section 3.12). | — |
| **Reading and subscribing to events**, from a cursor (section 3.12). | Snapshots. |
| The security core, uncut: authenticated callers, a durable decision before every effect, one effect per command, revocation, containment, honest recovery, and independent conformance. | — |

Two things are kept that the second review suggested deferring, because they
are used every day and each has a safe narrow form: changing permission mode
mid-session, and native resume when nothing was in flight.

## 2. Terms used in the table

- **Operation.** One tool call, identified by its **proposal key**: the
  session, the harness instance and the harness's tool-call ID (for kind R, the relay's request ID). Two kinds, and a third from revision 21:
  - **K**, kernel-executed: a Mitzo tool. The agent calls it in-band on the
    harness channel (section 4.2) and a provider executes it.
  - **N**, native: a tool built into the harness (shell, file edit). The
    kernel only answers allow or deny; the harness executes it.
- **Proposal.** The one message that creates an operation. A harness can
  report a single tool call more than once, by more than one **route**.
  Claude Code has three: its pre-tool hook, its permission request and,
  for a Mitzo tool, the in-band call itself. Codex has two: its approval
  request, which is a permission route, and the in-band call. An adapter
  reports each with its route, and the rules below are the same for every
  harness.
  Experiment 2 saw Claude Code's first two [run, 2.1.272]: a hook allow did not skip the
  permission request, and an MCP tool also reached the hook. That MCP tool was
  a stdio server. The in-band route was first observed on 2.1.322 on
  2026-12-11, against a stub and without the profile: the pre-tool hook
  request for the Mitzo tool arrives before the in-band call, and the
  in-band call carries Claude Code's tool-use ID [reported to the
  revision 20 author; not read by it]. It has not yet run under the
  manifest.
  - **N:** the proposal is the first report of a tool-call ID, normally the
    pre-tool hook request. Any later report of the same tool-call ID is
    handled by row 1b and never creates a second operation.
  - **K:** the proposal is the in-band call. The hook and permission requests
    that Claude Code sends first for a Mitzo tool are answered "allow" and
    create no operation, on three conditions. The tool name is exactly one in
    the manifest's K table. That name is bound to the kernel's own in-band
    server, and the launch configures no other MCP server. Any other name
    that looks like an MCP tool is denied at the hook. Under those conditions
    the allow can only let the call be delivered to the kernel, where the
    real decision is made. The mediation matrix must show that such an allow
    executes nothing else (section 4.6).
  - **R**, a relay effect (revision 21; revision 20 reserved it as "K,
    through the relay"). A request with an effect that reaches the
    session's relay is an operation of its own, session-owned and keyed on
    the relay's request ID. It is separate from the shell call that caused
    it, so one shell call can be one N operation and several R operations.
    Its rows are W1 to W8 (with W1a, W2a, W6a and W6b) (section 4.7.1). So there are three kinds.
  - On Claude Code 2.1.322 the in-band call carries the harness's
    tool-call ID [observed 2026-12-11, as above], so a K operation is
    keyed on it. For Codex the in-band call's ID is the model's call ID, which
    keys the K operation, and no approval request comes before it, so
    the in-band call is the only report of a Mitzo tool call there
    [captured against a stub, per the harness-and-accounts design].
- **Canonical operation.** The tool's name and its arguments in a canonical
  form. Two reports with the same proposal key must have the same canonical
  operation (row 1b).
- **Harness instance.** One harness process that the kernel launched for
  a session, numbered from 1. A session outlives its instances. An instance is
  identified by the pipes the kernel created for it. Its messages are accepted
  only while it is the session's current instance.
- **Durable write.** The record is flushed to disk before the external action
  in the same row is started. This ordering is the whole point of the table.
  If the write fails, the action is not taken (section 3.10).
- **Send gate.** External actions (answers to the harness, invocations of
  providers) leave a session through its send gate. The gate has **one queue
  for each destination**: one for the harness instance, and one for each
  provider. An action enters its queue only after its record is durable.
  Order is kept within a destination, and one destination never waits for
  another. A queued action is in one of two conditions, and the gate alone
  decides which. It is **queued** until the gate begins to hand it to the
  transport, and it can be **taken back** only while it is queued. Handing
  over and taking back are one choice made inside the gate, so no action
  is ever both. An action the gate has begun to hand over has **left the
  gate**; from then on it is treated as sent, even if only part of it was
  written. An action is taken back when the reason to send it has gone:
  its deadline passed, its turn was cancelled or ended, the harness
  withdrew the call, the provider's connection was lost, or the gate
  closes (row 29). Closing the gate takes back every action still queued.
  As its last act it sends
  one request to cancel for each provider invoke that had already left (row
  14), if it can be handed over at once: closing the gate never waits for
  a destination. Once it is closed, nothing further leaves it (section
  3.9). A `provider.query` is not an action of any session's gate: it
  asks a provider about an operation it was already sent, starts nothing,
  and is sent whatever state the session is in (section 3.9). A session's
  relay is a third kind of destination: a relay effect's release
  (section 4.7.1, row W2) is handed over or taken back by the same rule.
  Revision 20 reserved it; revision 21 specifies it.
- **Epoch.** A number a kernel instance takes when it starts. Every dispatch
  record carries it. Epochs only increase; gaps are allowed.
- **Policy revision.** A number that changes whenever the session's mode,
  its grant or the grant's named-tool overrides change (section 3.11). Every
  decision record carries the policy revision it was made under. Each
  session has its own, and it only goes up, so a value is never used
  twice. Turns do not move it. A command that changes the mode or the
  overrides names the one it expects (revision 23; section 3.6, step 6).
- **Session revision.** A number each session has. It goes up when the
  session's state changes, when its instance changes, and when a turn
  starts or ends. Operation records, content, steers and approvals do not
  change it. A command about a session names the revision it expects, and
  one written for an older state is refused `stale` (section 3.6). Some
  commands name something else, because the thing they act on has its own
  identity: a cancel and a steer name the turn, an approval answer and
  an acknowledgement name the operation, and a restart that only stops
  may name the instance it ends. From revision 23, a change of mode or of
  the named-tool overrides names the policy revision, and a revocation
  names only the session and the store generation (section 3.6, step 6).
- **Turn ID.** Each turn has an identifier the kernel chooses. A cancel and
  a steer name the turn's ID, not a revision, so a busy turn never makes
  them stale. It is also the identifier on the turn's input (section 3.5).
  A turn that began as a steer keeps the steer's identifier as its turn
  ID (row T10): it is the identifier already on that input.
  **An input's identifier cannot be predicted.** It is 128 bits from the
  operating system's random source, drawn when the input is admitted,
  after its content is fixed, and recorded with the input, so that a
  replay reads it and never draws it again. It is never derived from a
  counter or the clock. Any sequence numbers a kernel keeps for turns
  and steers are its own and are not in this contract.
  **And it is never used twice.** Random is not the same as unique. The
  kernel checks each value it draws against every identifier the session
  has ever recorded, for turns and for steers, and draws again if it has
  been used. That set is in the log, and recovery rebuilds it, so the
  check holds across a kernel restart. Without it a cancel written for
  a finished turn could name a later one that happened to draw the same
  value, which is exactly what naming the turn is there to prevent
  (section 3.6, step 6). The number of draws is bounded: if no usable
  value is found, or the random source fails, the command is refused
  `identifier_unavailable` before anything is written or sent.
- **Caller.** Whoever sends the kernel a command. Version 1 has three
  roles, and the list is closed: `owner`, `service:<name>` and
  `provider:<name>`. Names come from the installation's configuration,
  and services and providers share one namespace of names. Section 3.6
  says what each role may send and section 3.12 what each may read. A
  harness instance is not a caller: it has no connection of its own and
  sends no commands.
- **Backend.** What runs and contains a session's processes. Version 1 has
  one, the local macOS sandbox (section 4.4.1). `session.opening` names
  the backend. The session rows name the macOS backend's things for
  readability; each stands for one of four terms a backend supplies: its
  **launch parameters** (on macOS: the marker pair, the rendered profile
  and the relay's port), its **clean-up** (removing the markers), its
  **reservation** (the relay port's quarantine) and its **restart
  evidence** (the boot identity). A second backend supplies its own four
  and changes no row.
- **Harness.** The program that runs the agent. The manifest names it as
  `harness {kind, version, digest}`. There are two kinds: `claude-code`,
  which the release gate requires, and `codex`, admitted separately
  (section 4.6). Every row is written on **adapter events and commands**,
  one neutral set shared by the kernel, every adapter and the admission
  suites (mitzo-core, crate `mitzo-harness`): a gate request with its
  route, an in-band call, a tool result, a withdrawal, what became of an
  input (queued, started, completed, cancelled or refused), the launch
  handshake complete (row S2), a turn
  announced, a turn's result, an exit, and an invalid message. An input
  is written as framed parts, each with its origin (section 3.5). Each
  adapter says which of its harness's messages mean which (section 3.5).
  A turn is named by the identifier of the input that started it; an
  adapter never shows the kernel a turn identifier of the harness's own.
  A manifest also states the **capabilities** it relies on (section 4.6),
  and the kernel refuses a command that needs one the session's manifest
  declares off. Where a row or a note below says "Claude Code", it gives
  the `claude-code` adapter's evidence; the rule is the row's.
- **Effect class.** Each tool is `read-only` or `effectful`, from a fixed
  table in the launch manifest (section 4.6). Shell is always effectful: the
  kernel does not parse commands. A tool the table does not name is refused
  (row 1a).
- **Revalidation.** At the moment of dispatch, all of these hold: the session
  is `open`, its send gate is open, and the instance that proposed the
  operation is still its current instance; the operation's turn is still
  `running`; the grant is neither revoked nor past its own expiry; the
  provider is the one the decision named, and it is connected; every
  precondition the tool declared still holds; and policy,
  evaluated under the current policy revision, does not deny the operation.
- **Stop.** The kernel closes the session's send gate, ends every process of
  the session through containment, and admits nothing for that session until
  containment reports (section 3.5).
- **Quiesced.** Containment has shown that no process of the session is
  running: a clean scan by the algorithm in section 4.4.1.
- **Unavailable.** Containment could not show that. The session admits
  nothing, and the owner is told (section 3.5).

## 3. The operation transition table

This table is normative. The reference model is built from it, and every
scenario cites a row. It replaces contract sections 7.2, 7.4 and 9.5.

There is deliberately **no state between "decided to allow" and "told
someone"**. Revision 4 had one, and the second review showed that it made
recovery ambiguous: an operation could be both "denied because unanswered" and
"unknown because permitted". Here, allowing an operation is a single step that
writes one durable record and then acts. After a crash, an operation either
has that record or does not, and each case has exactly one rule.

Rows keep their numbers from revision 16. Revision 17 added rows 1a, 3a and
22 to 28 and the session rows. Revision 18 adds rows 1b, 20a, 20b, 29 and 30,
the turn rows T1 to T10 and T4a, session rows S10 and S11, the command table
in section 3.5, and section 3.12. Revision 19 adds turn rows T9a and T10a, and the budget rows B1 to B5 of
section 4.3. It changes these: rows 6, 12 to 16, 18, 20, 27, 29 and 30;
turn rows T2 to T10; session rows S1, S4, S5, S6, S8, S10 and S11; steps
R0, R1 and R5; and the command table, which loses its row for a change to
or from Ask and gains one for a change to a session's budget. This list
was checked row by row against revision 18's text. Sections 10 to 12 say
which review finding each change answers.

Revision 20 adds turn row T9b and section 3.13. It changes these: rows 1a,
1b, 7, 11, 12, 17, 18, 20, 20a, 20b, 26, 28 and 30; turn rows T1, T4, T7, T9, T9a and T10;
session rows S2, S4, S7 and S8; steps R0 and R1; budget row B3 of section 4.3;
trace F4 of section 3.10; and
the command table's lines for steer, revoke, restart, retry and abandon.
Beside the command table it adds two tables, of refusal codes and of
roles. This list was made by comparing every table row with revision 19's
text. Section 13 says which question each change answers.

Revision 21 adds the relay write rows W1 to W8, with W1a, W2a, W6a and W6b
(section 4.7.1). It changes row 18 (no `late`), the command and code
tables of section 3.5, step 6 of section 3.6, and section 5's hold. It
renumbers nothing. Section 14 says which question each change answers.

Revision 23 changes no row and adds none. It changes steps 6 and 7 of
section 3.6 and the meaning of `stale` in section 3.5's code table: what
a revocation and a change of mode or overrides name (section 16).

Revision 24 changes rows 1a, 4 and T4, and adds trace F8 (section 3.10).
It adds no row and renumbers nothing (section 17).

Revision 25 changes rows W4, W6 and W6a, S1, S4, S5 and S6, and step R0. It
adds trace F9 (section 3.10) and sections 3.12.1 and 3.12.2. It adds no row
and renumbers nothing (section 18).

Revision 26 changes no row and adds none (section 19).

Revision 27 writes into row S8's guard a check that the kernel as built
already makes. It adds no row (section 20).

Revision 28 changes rows 1a and 1b: a report from an instance that is not
the session's current, attached one is counted and not answered, as revision
21 had decided. It writes the model and the level into row S8's guard and
record, and the level into row S1's. It adds no row (section 21).

Revision 31 changes no row and adds none (section 24).

Revision 32 changes no row and adds none (section 25).

Revision 34 changes no row and adds none (section 27).

**What the judge may build from first.** Rows 1 to 30 for native tools and
in-band Mitzo tools, the turn rows, the session rows except S10,
recovery, and sections 3.6 to 3.12. Rows T9a, T10 and T10a rest on
captures of one Claude Code version against a stub model (section 3.5).
**Reserved, and not to be encoded yet:** row S10, until the boot identity
has been checked. Relay effects were reserved too until revision 21; the
judge may encode rows W1 to W8 (with W1a, W2a, W6a and W6b) once revision 21 is
accepted. The `fresh` start kind
was reserved in revision 19; revision 20 completes its rule (section 3.5)
and the judge may encode it. Every rule outside the numbered rows has an
identifier in section 3.13, so that a scenario can cite it.

### 3.1 States

| State | Meaning | Terminal? |
|---|---|---|
| `proposed` | Recorded, not yet decided | No |
| `awaiting_approval` | Policy needs the owner's answer | No |
| `dispatching` | The durable dispatch record exists. The provider or the harness may have been told. | No |
| `completed` | A result was recorded: success | Yes |
| `failed` | A result was recorded: failure | Yes |
| `denied` | Refused. Reason is one of: `policy`, `approver`, `expired`, `stale_authority`, `provider_unavailable`, `kernel_restart` | Yes |
| `cancelled` | Nothing was sent. Either it was withdrawn or cancelled before dispatch, or its dispatch was recorded and the send gate closed before the action left (row 29). | Yes |
| `interrupted` | A native operation's turn was cancelled and the harness then reported an error result for it. It may have run in part or in full, and processes it started may still be running inside the session. | Yes |
| `outcome_unknown` | Dispatch may have happened and no result is known | No: it waits for reconciliation or acknowledgement |
| `unknown_acknowledged` | The owner has seen the unknown outcome and accepted it | Yes |

`failed` is recorded only from an authenticated result that says the tool
failed. A protocol error, a lost connection or a missing report is not
evidence about an effect, so none of them ever produces `failed` (rows 13, 22
and 26).

### 3.2 Normal operation

| # | From | Trigger | Guard | Durable write, first | Then, external action | To |
|---|---|---|---|---|---|---|
| 1 | — | A proposal arrives (section 2): the first report of a native tool call (N), or an in-band tool call (K) | It comes from the session's current harness instance in this epoch; session `open`; the turn named is the session's running turn; the tool is in the manifest's table; the session is under its limits and the storage reserve holds (sections 3.8 and 3.10) | `op.proposed` with the proposal key, the canonical operation and the policy revision | — | `proposed` |
| 1a | — | A proposal arrives and row 1's guard fails | — | none; counted by reason | **A report from an instance that is not the session's current, attached one is counted as `stale_instance` and not answered** (decided in revision 21, section 14, R5; written here in revision 28). That is an earlier instance, one of an earlier epoch, or any instance of a session that is not `open`. To every other report, answer deny with a stable reason, the first of these that applies, in this order: `no_running_turn` (the session has no running turn, or the turn named is not it); `unknown_tool` (not in the manifest's table for this kind of call: an in-band call that names a native tool is refused here too); `too_large` (revision 24: the call is over the call limit, section 3.8; the answer gives the call's size and the limit, so that the model can split the work); `limit` (operations in flight, or pending approvals when policy would ask; section 3.8); `capacity` (section 3.10) | no operation |
| 1b | any state | A later report arrives for a proposal key that already has an operation (for N, the permission request after the hook), from the session's current, attached instance. From any other it is row 1a's: counted as `stale_instance` and not answered (written here in revision 28) | Its canonical operation equals the recorded one; if it differs, row 26 applies instead. And it is the first report of its kind for this key: one hook report, one permission request and one in-band call are accepted. A second report of a kind already seen is denied and counted, whatever the state. | none | `proposed`, `awaiting_approval`: it waits and gets the same answer as the first report. `dispatching`: answer allow, but only while the turn is `running` and the send gate is open; otherwise deny. Any other state, `outcome_unknown` and `unknown_acknowledged` included: deny. | unchanged |
| 2 | `proposed` | Policy says deny | — | `op.denied {policy, rule}` | Answer deny, with the reason | `denied` |
| 3 | `proposed` | Policy says ask, and no recovery rule applies | — | `op.awaiting_approval {approval id, expiry}` | Raise the approval to the owner | `awaiting_approval` |
| 3a | `proposed` | Policy says allow or ask, and a recovery rule of section 5 applies | — | `op.awaiting_approval {approval id, expiry, the earlier operations shown}` | Raise the approval to the owner, showing those earlier operations | `awaiting_approval` |
| 4 | `proposed` | Policy says allow, and no recovery rule applies | Revalidation passes | `op.dispatching {epoch, operation ID, policy revision, provider identity (K) or harness instance (N)}`. Revision 24: it names the operation and does not repeat its canonical operation, which `op.proposed` holds | Through the send gate. K: `provider.invoke` with the operation ID, the calling session's ID and the deadline. N: answer allow. | `dispatching` |
| 5 | `proposed` | Policy says allow, and no recovery rule applies | Revalidation fails | `op.denied {stale_authority}`, or `{provider_unavailable}` if the only failure is that the provider is not connected | Answer deny, with the reason | `denied` |
| 6 | `awaiting_approval` | Owner approves; approval ID matches; not expired | Revalidation passes | `op.dispatching {…, approval record}`, and in the same durable step any hold release that section 5 calls for | As row 4 | `dispatching` |
| 7 | `awaiting_approval` | Owner approves; approval ID matches; not expired | Revalidation fails | `op.denied {stale_authority}`, or `{provider_unavailable}` if the only failure is that the provider is not connected, as in row 5. Nothing is released (section 5). | Answer deny, with the reason | `denied` |
| 8 | `awaiting_approval` | Owner rejects; approval ID matches; not expired | — | `op.denied {approver}` | Answer deny | `denied` |
| 9 | `awaiting_approval` | Expiry time reached. The expiry is a policy value: for kind N or K the operation's tool's configured value or the default, for kind R the manifest's R expiry, capped at the session's manifest's admitted hold (section 3.8). It is not a display timeout. | — | `op.denied {expired}` | Answer deny | `denied`. It stays listable with its canonical operation. |
| 10 | `proposed`, `awaiting_approval` | The turn is cancelled or ends; the session stops for any reason (section 3.5); or the harness withdraws the request | — | `op.cancelled {reason}`, in the same durable step as the record of that cause | Answer deny if the instance is still attached and the gate is open | `cancelled` |
| 11 | Any state except `awaiting_approval`; or `awaiting_approval` when the answer names another approval ID or arrives after the expiry time | An approval answer arrives, approving or rejecting | — | none | Refuse it as `stale`. This is a refusal computed from state: nothing is written and no receipt is stored (section 3.6, step 6). | unchanged |
| 12 | `dispatching` (K), invoke already sent | `provider.result` for this operation, on any connection authenticated as the provider identity the dispatch named, in the same epoch, before the deadline. It may be the answer to a `provider.query`. The no-apply rule of row 18 holds here too: a provider answers `failed` for an operation it never applied only if it holds a durable no-apply record for that operation ID, and says `not_applied`. | — | `op.completed` or `op.failed`, with the result, bounded as in section 3.10, and with `not_applied` when the provider said so | Return the result to the harness instance that made the call, if it is still the current instance and its in-band call is still open. Otherwise record only. | `completed`, `failed` |
| 13 | `dispatching` (K), invoke already sent | The deadline passes, or an unknown or invalid message arrives from the provider (section 3.7). A lost connection alone is not a trigger: the provider may reconnect and answer before the deadline (row 12). An invoke that is still queued when its deadline passes is row 29, not this row. | — | `op.outcome_unknown {timeout or provider_protocol}` | Tell the harness, if still attached, that the outcome is unknown and not to retry | `outcome_unknown` |
| 14 | `dispatching` (K), invoke already sent | The turn is cancelled, the session stops or closes, the grant is revoked, or the harness cancels its in-band call | — | (the record of that cause) | Ask the provider to cancel, best effort. While the gate is open, the request is queued behind the invoke. When the trigger closes the gate (a stop or a revocation), the request is sent as the gate's last act, before the gate is reported closed, if it can be handed over at once; otherwise it is dropped and counted (section 3.9). | stays `dispatching`; row 12 or 13 ends it, whatever state the session is in by then. The effect may continue at the provider until then. |
| 15 | `dispatching` (N), allow already sent | The current instance reports the tool's result, and either the turn is `running`, or the turn is `cancelling` and the result is not an error | — | `op.completed`, or `op.failed` if the result is an error | — | `completed`, `failed` |
| 16 | `dispatching` (N), allow already sent | The turn is `cancelling` and the instance reports an error result for the tool, within the cancel deadline | — | `op.interrupted` | — | `interrupted` |
| 16a | `dispatching` (N) | The turn is `cancelling` and the cancel deadline passes with no result for the tool | — | `op.outcome_unknown {no_result, local}`, with row T6 | Stop the session | `outcome_unknown` |
| 17 | `dispatching` (N) | The instance reports the turn ended with no result for this operation | — | `op.outcome_unknown {no_result, local}` and `adapter.protocol_violation`, with `session.stopping` (row S4) and the turn's end by row T7 | Stop the session: the instance can no longer account for what it ran | `outcome_unknown` |
| 18 | `outcome_unknown` (K) | A result for this operation ID arrives from the provider identity named in the dispatch record, on any connection and in any epoch, late or in answer to `provider.query`. **A provider may answer `failed` for an operation it never applied only if it holds a durable no-apply record for that operation ID**: a record written before it answers, which makes it refuse that invoke if it ever arrives. Such an answer says `not_applied`. Finding no trace of the operation is not that; it is `not_found` (row 28), and the outcome stays unknown. | — | `op.reconciled {completed or failed}`, with `not_applied` when the provider said so. Revision 21 drops revision 20's `late`: every `op.reconciled` follows `outcome_unknown`, so the record kind already says the result came after the deadline, and whether it was asked for is not a distinction any rule uses | — | `completed`, `failed` |
| 19 | `outcome_unknown` (K or N) | The owner acknowledges it | Caller is the owner | `op.unknown_acknowledged` | — | `unknown_acknowledged` |
| 20 | `completed`, `failed`, `interrupted` | A result for this operation from the sender its result belongs to: the harness instance of its proposal key (N), or its provider (K) | — | For a repeat identical to the recorded result (same operation, same result digest): none. For anything else, the sender's violation record: `adapter.protocol_violation` with `session.stopping` (row S4) for a harness instance, `provider.protocol_violation` for a provider; at most once for a harness instance and once for a provider in an epoch (section 3.10) | Identical repeat: return the original receipt. A harness instance that contradicts its own recorded result: stop the session (section 3.7). A provider: drop its connection. | unchanged |
| 20a | `denied`, `cancelled` | A result for this operation, from the sender its result would belong to | — | N, an error result: none. Claude Code echoes a refusal as an error result for the tool call, and that is expected. N, a result that is not an error: `adapter.protocol_violation` with `session.stopping` (row S4), because the instance ran something it was not allowed to. K: `provider.protocol_violation`, because nothing was sent to it. | N, not an error: stop the session. K: drop the provider's connection. | unchanged |
| 20b | any terminal state; `outcome_unknown` (K) | The harness withdraws its request for this operation, or cancels its in-band call | — | none; counted | — | unchanged. Expected: at an interrupt Claude Code withdraws a pending permission request that row 10 has already cancelled. |
| 21 | `dispatching` (N) | The harness withdraws the request after allow was sent | — | none; counted | — | unchanged. The harness must still report a result. |
| 22 | `dispatching` (N), allow already sent | The harness instance exits, or its channel closes or fails, with no result for this operation | — | `op.outcome_unknown {harness_lost, local}`, with `session.stopping` (row S4) | Stop the session | `outcome_unknown` |
| 23 | `dispatching` (N), not a sub-agent start | The native deadline passes with no result and no cancel. Its clock does not run while any operation of the session is `awaiting_approval`. | — | `turn.cancelling {op_deadline}` (row T4) | Send the interrupt, as for an owner's cancel | stays `dispatching`; row 15, 16, 16a or 22 ends it |
| 24 | `dispatching` (N), allow already sent | The grant is revoked | — | `op.outcome_unknown {revoked, local}`, in the same durable step as the revocation and `session.stopping` (row S4) | Stop the session at once. There is no wait for a report. | `outcome_unknown` |
| 25 | `dispatching` (N) | The owner closes the session | — | `turn.cancelling {close}` (row T4), with the close request | Send the interrupt | stays `dispatching`; row 15, 16, 16a or 22 ends it, then the session stops (row S4) and closes (row S9) |
| 26 | `dispatching` (N) | An unknown or invalid message arrives from the harness instance (section 3.7), a report contradicts the recorded canonical operation (row 1b), or the instance breaks the protocol in any other way | — | `op.outcome_unknown {protocol_violation, local}`, the turn's end by row T7 (`{failed}`, or the reason of its cancel if the turn was already `cancelling`), `adapter.protocol_violation` and `session.stopping` (row S4), in one durable step | Stop the session | `outcome_unknown` |
| 27 | `outcome_unknown` (N); `unknown_acknowledged` (K or N) | Any result or tool event naming this operation, from any harness instance | — | none; counted | — | unchanged. A native unknown outcome ends only by the owner's acknowledgement (row 19). Once acknowledged, an outcome is final for both kinds: a later result is dropped and counted. |
| 28 | `outcome_unknown` (K) | The provider answers `provider.query` with `not_found` or `still_running` | — | `op.query_answer {answer}`, at most the configured number of times for one operation | The kernel asks again when the provider next connects, up to that number. It does not ask on a timer: a provider that later has a result sends it unasked (row 18). | unchanged. `not_found` is shown to the owner. It is not proof that nothing happened: the invoke may still be on its way. Only a result (row 18) or the owner's acknowledgement (row 19) ends an unknown outcome. |
| 30 | `dispatching` (N), allow already sent | The session stops (row S4) for a cause that no other row of this table covers for this operation: the relay fails; or a cancel stops the instance because the harness's interrupt cannot stop a running tool (row T4) | — | `op.outcome_unknown {session_stopped, local}`, in the same durable step as `session.stopping` | — | `outcome_unknown` |
| 29 | `dispatching` (K or N; for R, row W2a) | The operation's action is still queued at the gate (section 2), and any of: the gate closes; the turn is cancelled or ends; the harness withdraws the request or cancels its in-band call; (K) the deadline passes; (K) the provider's connection is lost; or its sender reports a result for it, which is a protocol violation by that sender, because nothing was sent (section 3.7) | The gate takes the action back. If the gate has already begun to hand it over, this row does not apply and the row for a sent action does (rows 13, 14, 16 to 17, 21 to 26 and 30). | `op.cancelled {not_sent, cause}`, in the same durable step as the cause | Gate still open: K, tell the harness the tool was not run; N, answer deny | `cancelled` |

Notes on the rows:

- **Rows 1 to 5 are one step.** Policy is evaluated when the proposal is
  recorded, under the session's current policy revision, and the decision
  record follows at once (section 3.9). `proposed` is therefore a state the
  log passes through, and an operation rests in it only if the kernel dies
  between the two writes (step R2). One call is not decided at all: the one
  that takes its turn past the tool limit (revision 24; section 3.10).
- **Deny wins.** A policy deny (row 2) is never changed by a recovery rule.
  Row 3a only turns an allow into an ask.
- **An old allow is never replayed.** Row 1b answers "allow" again only while
  the operation is still `dispatching`, its turn is `running` and the gate is
  open. After a cancel the answer is deny. A report from an earlier instance
  gets no answer at all, and neither does one that comes after a revocation or
  any other stop, when the session is no longer `open`: both are counted
  (row 1a; written here in revision 28).
- **Native results come from one place.** A native result is accepted only
  from the harness instance that was sent the allow, while it is the current
  instance (rows 15 and 16). Once that instance is gone, nothing can reconcile
  the operation except the owner (rows 19 and 27). The kernel does not guess.
- **Which message is a native result.** The tool result that the instance
  emits for that tool-call ID. While the turn is `cancelling`, the kernel does
  not read the result's text to decide between "failed" and "stopped": any
  error result is `interrupted` (row 16). On Claude Code 2.1.322 the text of
  an interrupted tool's result says it "may have run in part or in full"
  [reported from the codec fixtures, mitzo-core pull request 11].
- **What is asked, approved and run is one record** (`CALL-whole`;
  revision 24). `op.proposed` holds the canonical operation whole, with
  its digest. It is never cut, summarised or replaced by its digest, and
  nothing changes it afterwards. An approval names the operation and the
  approval ID (section 3.6, step 6), so it binds to all of the arguments,
  whatever their size. A provider's invoke carries the arguments that
  record holds. For a native tool the kernel answers a report whose
  digest is that record's (row 1b); that the harness then runs what it
  reported is the trust section 4 states, and size does not change it.
- **What an invoke carries.** The operation ID, which is the provider's
  idempotency key; the ID of the session that made the call, set by the
  kernel and never taken from the call's arguments; and the deadline. A
  provider needs the session ID to decide what that session may do with its
  data. Asked for by the capability audit.
- **The key is only unique within one installation** (revision 25). If the
  data directory is replaced or put back from an older copy, a new
  operation can get an ID an earlier one had. So a provider keeps its
  results by operation ID in a table that belongs to one installation, and
  answers only from the current one (section 3.12.2).
- **One service may be both a provider and a client.** The Mitzo server
  provides tools and also submits turns: a message from one session to
  another is a tool call by the first whose provider submits a turn, or a
  steer, to the second.
- **A provider that restarts.** Losing its connection changes nothing by
  itself. If it reconnects before the deadline, the kernel asks it about
  each operation it was sent (`provider.query`), and a result is recorded
  by row 12. Only the deadline makes the outcome unknown (row 13). A
  `not_found` or `still_running` answer about an operation that is still
  `dispatching` is counted and not recorded: its deadline decides.
- **When the kernel asks.** `provider.query` is sent when a provider's
  connection is authenticated, for each of its operations that is
  `dispatching` with its invoke already sent, or `outcome_unknown`. It is
  not sent on a timer. It is not an action of a session's send gate
  (section 3.9), so it is sent for a stopped or closed session too. If
  the provider's queue has no room, the query is dropped and asked again
  at the next connection.
- **A Mitzo tool's result comes from its provider, never from the
  harness.** Claude Code also reports a tool result for an in-band call:
  that is the kernel's own answer coming back. For a K operation such a
  report is dropped and counted, in every state. It is not evidence and
  not a violation.
- **A native result that no allow explains** is a protocol violation by
  the harness instance (section 3.7): a result for a tool-call ID that
  has no operation, or for an operation that is still `proposed` or
  `awaiting_approval`. The session stops (row S4), and the operation, if
  there is one, is cancelled by row 10 in the same step.
- **A provider's result that names no operation of its own** is a
  protocol violation by that provider (section 3.7): an operation ID
  that does not exist in this generation of the log, or one that was
  dispatched to another provider. The connection is dropped and no
  operation changes state. An ID that names an earlier generation is
  different: it is dropped and counted (section 3.10).
- **A grant's own expiry is a revocation made by the clock.** Everything
  that follows a revocation follows it: rows 10, 14, 24 and 29, and row S3
  or S4. Revision 18's first draft said a grant could expire and gave no
  row that noticed.
- **Which report is held.** For a native tool the kernel holds the hook
  request while it decides. If Claude Code gives up on a held hook and
  falls through to its permission request, the first is a withdrawal (row
  10) and the second is denied (row 1b). That fails closed. Whether the
  pinned version does this is not verified.
- **A provider is one of the fixed set named in configuration.** It proves
  its name on each connection with the credential configured for that name.
  That name is the "provider identity" of rows 4, 12 and 18. It survives
  reconnects and kernel restarts. A result on a second connection of the same
  identity is accepted (row 12).
- **Stopping and knowing are separate.** Rows 16a, 17, 22, 24 and 26 each
  stop the session, which ends the tool's processes, and each records
  `outcome_unknown`, because stopping a tool says nothing about what it had
  already done.
- **A result for an action that is still queued** cannot be true: nothing
  was sent, so nothing can have been done. Rows 12, 15 and 16 apply only
  to an action that has left the gate. Such a result is a protocol
  violation by its sender, the gate takes the action back, and the
  operation is `cancelled {not_sent}` (row 29). From a harness instance
  the violation also stops the session (row S4).
- **Sent or not sent.** Every cause that can end a dispatched operation
  has two rows: one for an action that has left the send gate (rows 13,
  14, 16 to 17, 21 to 26 and 30) and row 29 for one that is still queued.
  The kernel knows which, because the gate is its own queue, and the gate
  makes the choice once (section 2). Revision 18 gave row 29 two causes
  only, the gate closing and a lost provider connection. An independent review of
  it showed what that left open: a provider that stays connected and stops
  reading keeps an invoke queued past its deadline, row 13 calls the
  outcome unknown, and the invoke can still leave afterwards; and an allow
  for a native tool that is queued when the owner cancels can leave after
  the cancel was applied.

### 3.3 Recovery, after a kernel restart

Applied once, in this order, before any new work is admitted. **Recovery
follows the valid records that survived, never what a caller was told**
(section 3.10).

| # | Step | Rule |
|---|---|---|
| R0 | Start | Take the exclusive lock on the data directory. If it is held, exit. Read the log. An incomplete final record (a torn tail) is discarded and counted. Any other record that cannot be read means the log cannot be trusted. Nor can it be, from revision 25, if two records give different installation IDs; a record that gives none, an epoch from an older kernel for one, agrees with any (section 3.12.2). That start ends here: the kernel admits nothing, writes nothing, not even an epoch, says why, and exits. Before it exits it runs the start-up self-test (section 4.4.1), which needs no log. If the self-test passes, it ends the processes of every marker pair it finds under the marker root, by membership, and leaves the markers. If the self-test fails, it ends nothing and says that too: a membership check that has not been shown to work is never used to kill. If the log can be trusted, the start goes on: write a new epoch, higher than any in the log, and with it the installation's ID (revision 25; section 3.12.2): the one the log gives, or a new one if no record gives any. After a rotation the current generation carries the epoch that was in force (section 3.10), so the new one is higher than every earlier epoch too. If that write fails, section 3.10 applies. |
| R1 | Containment | For each backend in use (the macOS terms are given; section 2): run the start-up self-test (section 4.4.1). Then, for every launch with a durable intent and no recorded quiescence, whether or not a process was ever registered for it, and leaving out the launches of `abandoned` sessions: if the machine has rebooted since the launch (row S10), record it quiesced; otherwise end it by membership and record the outcome, `session.quiesced` or `session.unavailable {reason}`. For a launch recorded quiesced whose markers are not recorded removed, remove them and record that. For an `abandoned` session whose launch was recorded under an earlier boot (the boot identity confirmed as for row S10), remove its markers and record that; its state does not change. Remove marker directories that no intent names. End every relay process recorded under an earlier epoch, by its recorded identity; a session whose relay cannot be shown gone is `unavailable {relay}`. Bind again every quarantined relay port (section 3.5), before any session opens; a port bound again here is released when its launch is recorded quiesced, as in row S5. Resume each budget count, for the day and for each session that is neither `closed` nor `abandoned`, at its last written value plus N, and write the resumed value before any relay request is answered (section 4.3). If the self-test fails, each session not yet quiesced is `unavailable {self_test}` and no local session starts. Nothing else in this table can substitute for this step. |
| R2 | `proposed`, `awaiting_approval` | → `denied {kernel_restart}`. No dispatch record exists, so nothing was sent. |
| R3 | `dispatching` (N) | → `outcome_unknown {kernel_restart, local}`. The allow may or may not have been sent, and the tool may have finished or been stopped part-way by R1. Only the owner's acknowledgement ends it (rows 19 and 27). |
| R4 | `dispatching` (K) | → `outcome_unknown {kernel_restart, external}`. The invoke may or may not have been sent. When the provider reconnects, the kernel sends `provider.query`; rows 18 and 28 apply to the answer. |
| R5 | Open turns | → `turn.ended {reason: kernel_restart}`. `kernel_restart` is in the closed list of turn-end reasons. A waiting turn that never started ends the same way. A steer that was recorded and not recorded as written or as not delivered gets `steer.delivery_unknown`; it is never sent again. A steer that was written and has no outcome is recorded `steer.discarded`: its instance is gone (step R1). |
| R5a | Sessions | A session that was `opening`, `open` or `stopping`, and that R1 showed quiesced, becomes `quiesced`. So does a session that was `opening` with no launch intent recorded: nothing was spawned. It then closes (row S9) if a close had been requested, and otherwise waits for its next turn (row S8). A session R1 could not show quiesced is `unavailable`. `quiesced`, `closed` and `abandoned` sessions are unchanged. |
| R6 | Anything else | Unchanged. Nothing is re-executed. Recovery holds need no step: they are computed from operation states (section 5). |

### 3.4 What the table guarantees, stated as checks

- No row performs an external action before its durable write. If the write
  fails, the action is not taken (section 3.10). (Contract invariant I2.)
- After a crash, an operation that was `dispatching` is never denied and never
  re-sent (steps R3 and R4). One that was `proposed` or `awaiting_approval` is
  always denied (step R2), because no dispatch record exists. An operation
  already in a terminal state is unchanged (step R6). (I8.)
- A late or mismatched approval answer can never start or refuse work. Rows 6,
  7 and 8 fire only from `awaiting_approval`, with a matching approval that
  has not expired. Row 11 covers every other case.
- A decision is never dispatched under a policy it was not made for. The
  decision and its dispatch record are one step (section 3.9), and an approval
  given later is revalidated against the current mode and grant (rows 6 and
  7).
- **Nothing is sent after a revocation has been acknowledged.** The
  revocation's step closes the session's send gate, and its receipt is
  returned only once the gate is closed (section 3.9). The only thing sent
  while it closes is a request to cancel an invoke that had already left
  (row 14), and that too goes before the receipt. What had already been
  sent may still finish at a provider; it is recorded when it does (row 12)
  or marked unknown (row 13). Native work in flight is marked unknown and its
  processes are ended (row 24). Work recorded but not yet sent is cancelled
  (row 29). One message is outside this check: a `provider.query`, which
  asks a provider about an operation it was already sent and can start
  nothing (section 3.9).
- **Nothing still queued leaves once its reason is gone.** After a cancel,
  a deadline, a withdrawal or the end of a turn has been applied, an
  action that had not left the gate never leaves it, and its operation is
  `cancelled {not_sent}`, never `outcome_unknown` (row 29). An operation
  is `outcome_unknown` only if its action may have reached someone.
- A native operation in flight always ends: by a result (row 15), by an error
  result during a cancel (row 16), by never having been sent (row 29), or by
  one of the bounded paths to `outcome_unknown` (rows 16a, 17, 22, 24 and 26,
  and step R3). Each of those paths also stops the session, and none of them
  waits on the harness. A stop for any other cause marks it unknown too
  (row 30).
- **A steer's work is never mistaken for another input's.** Every input
  carries the kernel's identifier and work is attributed by it. A steer
  becomes a turn only on positive evidence, in the same step as the turn
  before it ends, and under row T1's guards (row T10). A turn or a result
  for any other input is a violation (row T10a). In every other case the
  instance is ended (row S4), so a cancel is never followed by a steer's
  turn.
- A refusal is not a violation. Claude Code's echo of a deny is expected (row
  20a).
- `interrupted`, like any native result (row 15), rests on the harness's own
  report. That is the same trust question as section 4 and experiment 2. When
  the harness does not report, the operation is `outcome_unknown`, never
  `interrupted` and never `failed`.

### 3.5 Turn and session

Both reviews of revision 17 found this section incomplete: turn events were
in prose, and several commands had no rule in some session states. It now has
a turn table, a session table and one table of every command in every session
state. The judge must not have to fill a gap itself.

**Turn.** States: `waiting` (submitted to a session that is not yet open),
`running`, `cancelling`, and `ended {completed, cancelled, failed, limit,
kernel_restart}`. One turn per session at a time.

| # | From | Trigger | Guard | Durable write, first | Then | To |
|---|---|---|---|---|---|---|
| T1 | — | `turn.submit` is admitted (section 3.6) | The session is `open` or `quiesced`, with no turn `running`, `cancelling` or `waiting`; the session revision it names is current; no operation of the session is `outcome_unknown`; the prompt is within the content limit; the storage reserve holds. If the session is `quiesced`, row S8's guard holds as well. A failed guard refuses the submit with the code section 3.6 gives it. | `turn.started {origin}`, or `turn.waiting {origin}` with row S8's records if the session is `quiesced` | Session `open`: write the prompt to the instance. Otherwise the turn waits for row S2. | `running`, or `waiting` |
| T2 | `running` | The instance reports the turn's result, and it is not an error | Every native operation the turn dispatched has a result, or was never sent (row 29). If one that was sent has none, row 17 applies instead. | `turn.ended {completed}` | If a steer written during the turn is left over (the steer rules below): row T10 when its guard holds, and otherwise row S4 with cause `steer_unresolved`. Either is in the same durable step as this turn's end. | `ended` |
| T3 | `running` | The instance reports the turn's result, and it is an error | As T2 | `turn.ended {failed}` | As T2 | `ended` |
| T4 | `running` | The owner cancels; the owner closes or restarts the session; the native deadline passes (row 23); or the turn passes its content limit or, from revision 24, its tool limit (section 3.10) | — | `turn.cancelling {cause, deadline}`, with the records of rows 10 and 29 | First answer deny to each proposal that row 10 cancelled and to each native operation whose allow row 29 took back, then send the interrupt; row 14 for K operations whose invoke had left. **Where the manifest declares `interrupt_stops_tools` off** (section 4.6), and a native operation of the turn has left the gate and has no result, no interrupt is sent: the same step writes `session.stopping {interrupt_cannot_stop}` (row S4), the turn ends by row T7, and that operation is unknown by row 30. With no such operation in flight this row is unchanged. | `cancelling`, or `ended` where the instance is stopped |
| T4a | `waiting` | The owner cancels the turn | — | `turn.ended {cancelled}` | Nothing is sent: the prompt was never written. The launch goes on, and the session opens with no turn (row S2). | `ended` |
| T5 | `cancelling` | The instance reports the turn's result, of any kind, and every native operation the turn dispatched has a result (rows 15 and 16) or was never sent (row 29) | Within the cancel deadline | `turn.ended {cancelled}`, or `{limit}` if that was the cause | The session stays `open`, unless a close or a restart was requested, either as the cause of the cancel or while the turn was `cancelling`, or a steer written during the turn is left over (row S4 in each case, in the same durable step) | `ended` |
| T6 | `cancelling` | The cancel deadline passes | — | `turn.ended {cancelled}`, or `{limit}` if that was the cause, with row 16a's records and `session.stopping` (row S4) | Stop the session | `ended` |
| T7 | `running`, `cancelling`, `waiting` | The session stops for any cause other than T6 | — | In the same durable step as `session.stopping`. A turn that was already `cancelling`, or that row T4 cancels in this same step (cause `interrupt_cannot_stop`), ends with the reason of its cancel: `{cancelled}` or `{limit}`. Otherwise: `turn.ended {cancelled}` if the cause was a revocation or a close, and `{failed}` if the instance was lost, broke the protocol, failed to launch, or the relay failed | — | `ended` |
| T8 | `cancelling`, `ended`, or no turn | `turn.cancel` arrives | — | none | Answer `no_effect`, computed from state (section 3.6, step 7) | unchanged |
| T9 | `running` | `turn.steer` is admitted | It names this turn and the current instance; no earlier steer of this turn is still pending, that is, accepted or written and with no outcome record yet (taken, row T9a; refused, row T9b; or not delivered); the turn is under its steer limit. Otherwise it is refused with `no_running_turn`, `stale`, `steer_pending` or `limit`. | `turn.steer {steer id, origin, content digest}`: the steer is `accepted` | Write it to the instance through the send gate, then record `steer.written`. If the turn is cancelled or ends, or the gate closes, while the steer is still queued, the gate takes it back and the step that does so records `steer.not_delivered` instead. | unchanged |
| T9a | `running`, `cancelling` | The adapter reports that a steer written during this turn was completed, before the turn's result | The adapter had reported that steer queued. A report of completion for a steer that was never reported queued is counted and changes nothing: it is not positive evidence, so the steer is left over when its turn ends. | `steer.taken` | — | unchanged |
| T9b | `running`, `cancelling` | The adapter reports that the harness refused a steer written during this turn and will never run it | The steer has no outcome record yet. A refusal for a steer that already has one is dropped and counted. | `steer.discarded {refused}` | — | unchanged. The steer is no longer pending and is not left over when the turn ends. |
| T10 | `running` | The turn ends by row T2 or T3, and exactly one steer written during it is left over | The adapter reported that steer queued; row T1's guards hold for a new turn; the rest of the new turn's allowance can be paid for: its cancelling record, its content and its refusal records (section 3.10) | In the same durable step as the old turn's end: `turn.started {origin: the steer's, input: the steer}` with `steer.became_turn`. The new turn's ID is the steer's ID, so a later cancel names it. | — (the instance starts it by itself) | `running`: the new turn |
| T10a | `running`, or no turn | A turn begun by row T10 is not reported started for its steer within the steer deadline; or the instance announces a turn, or reports a result, for an input other than the running turn's | — | `adapter.protocol_violation` and `session.stopping` (row S4), with row T7 | Stop the session | `ended`, or (no turn) |

Rules that go with the turn rows:

- **A cancel no longer stops the session.** Revision 17 stopped the session
  after every cancel, because experiment 2 saw an interrupt end the Claude
  Code process on 2.1.272. On 2.1.322, the pinned version, it does not: the
  turn ends with an error result, the same process takes the next prompt, and
  the process exits only when its input closes after such a turn [reported
  from the codec fixtures, mitzo-core pull request 11; resume was not
  exercised there]. So a cancel that the instance answers in time leaves the
  session `open` (row T5). The kernel still relies on neither behaviour: if
  the instance exits, row S4 applies, and if it does not answer in time, row
  T6 does. Revision 20 adds one case in which a cancel does stop the
  session: the next rule.
- **A cancel must stop the work** (revision 20; from the Codex
  captures). A manifest declares whether its harness's interrupt stops a
  tool that is already running (`interrupt_stops_tools`, section 4.6).
  On Codex 0.171.0 it does not: an interrupted command went on and
  finished, the turn was reported interrupted, and nothing later
  reported the command's end [captured against a stub, per the
  harness-and-accounts design]. Where the capability is off, a cancel
  while a native operation of the turn has left the gate and has no
  result does not send an interrupt. It stops the instance in the
  cancel's own step (row T4): the gate closes, containment ends the
  command, queued actions are taken back (row 29), pending proposals are
  cancelled (row 10), and the operation in flight is `outcome_unknown`
  (row 30), because nothing will ever report how far it got. It is not
  `interrupted`: that state rests on the harness's own report (section
  3.4). **The cost:** the owner acknowledges that outcome before the
  session's next turn (section 5), and the session relaunches. A cancel
  with no native operation in flight is the ordinary row T4.
  **The capability is off until an admission shows otherwise, for every
  harness.** The `claude-code` manifest declares it on only once suite
  4 shows, under the profile, that an interrupted command does not go on
  to finish; until then it is off, and a cancel with a tool in flight
  stops the instance there too. Off is the safe value: it is correct
  whichever way that check turns out.
- **Which message ends a turn.** The turn's result message. Whether it is an
  error is read from its error flag, never from its subtype: on 2.1.322 a
  failed model request produces a result whose subtype says "success" with
  the error flag set [same source]. Claude Code announces each turn with an
  initialisation message, per turn and not once per process [same source].
  That message, after the report that an input started, is what row T10a
  checks.
- **Opening a session from inside another** (decision V10; one approval
  opens one child, decided by the owner on 2026-12-10). The manifest's tool
  table marks which Mitzo tools open a session. Five rules, each checked
  by the kernel (the fifth is new in revision 20):
  1. **The tool's arguments are the child's configuration**: exactly the
     payload of `session.open`. So what the owner approves is the session
     that will be opened, and nothing is translated in between.
  2. **It asks the owner in every mode**, and a named-tool override cannot
     name it (section 3.11). The owner's approval of that operation is
     the authority to open.
  3. **One approval opens one child.** The provider serving the operation
     calls `session.open` and names the operation (`opened_for`). The
     kernel checks that the operation is of this kind, was approved, was
     dispatched to this provider and is still in flight; that the digest
     of the open's configuration equals the digest of the operation's
     arguments; and that the operation has opened no session yet.
     `session.opening` records the child against the operation. A repeat
     of that open with the same configuration returns the same child,
     whatever its command ID: the answer is the first open's receipt,
     which names the child, and nothing is written. This is answered
     like a duplicate (section 3.6, step 4), before the operation's
     state and the grant are checked, so it holds after the operation
     has finished, after a restart and after a revocation (revision
     21, R25). The configuration is the whole payload, compared as a
     session configuration after defaults are filled in, not by raw
     bytes, so two payloads that differ only in an omitted default are
     the same open (revision 21, R27). A repeat that differs in
     anything else is not the same open. The configuration has no
     label field; revision 20's mention of one is withdrawn. An open
     that fails any of these checks is refused `not_approved`.
  4. **A provider opens a session in no other way.** A `session.open`
     from a caller with a provider's role and no `opened_for` is refused
     `forbidden`. The owner opens sessions directly, under the owner's
     role, and the owner's open never carries `opened_for`: one that
     does is refused `invalid`.
  5. **The opening operation's session must still hold its grant.** If
     that grant has been revoked, or has expired, the open is refused
     `revoked` (section 3.6, step 8).

  So the chain from one session to the sessions opened on its behalf is
  in the log, hop by hop, and the owner approved each hop. **What this
  does not do:** it does not make the application's server untrusted. If
  one process holds both the owner's credential and a provider's, the
  kernel cannot tell which path an open took (section 9). Opening
  sessions with no owner in the loop is delegation, which stays in
  version 2. Revision 18 checked only that the named operation was in
  flight. An independent review showed that one approval could then open
  several sessions, or a session unlike the one approved.
- **Every turn input has an origin.** A submit and a steer each carry
  `origin`, from a closed set: `owner`, `agent:<session>` or
  `service:<name>`. The kernel sets it from the authenticated caller, never
  from the payload. It is in the log, and it is shown to the harness in a
  fixed frame that the content cannot imitate. The property, in a form
  that can be tested: **for any content, a rendered input has exactly as
  many frames as it has parts.** It has to hold against near misses as
  well as exact copies of the frame's delimiters: another letter case,
  white space or a line break inside a delimiter, look-alike brackets.
  It is met by the delimiter: **every frame of one input is delimited
  with that input's identifier**, which no author of content can know
  in advance (section 2). One value is used for the whole input, the
  one drawn when its last part is fixed, at the admission of the submit
  or the steer that causes it to be written. A pending seed's frame
  uses that value too, and never an identifier recorded earlier: what a
  restart records is readable in the events before the prompt is
  written. Once rendered, the value is in the transcript, so it is
  never used for a later input, and nothing is ever added under a
  delimiter that has already been shown. Four things make the property
  hold for any content, and not only with high probability:
  - **A grammar.** The frame has one exact form, and one decoder for it
    that the kernel, every adapter and the tests share. "Exactly as
    many frames as parts" means: as that decoder counts them.
  - **A check, and a redraw.** A random value makes a collision
    unlikely, not impossible. So the kernel checks the value it drew
    against every part of the input, and draws again if any part
    contains it. This is a second check, beside the one that the value
    was never used before in the session (section 2); a value has to
    pass both.
  - **An encoding rule for near misses.** The shared rendering function
    encodes each part so that nothing in it reads as the frame's own
    opening or closing under the grammar: another letter case, white
    space or a line break inside the delimiter, look-alike brackets.
    The rule is the renderer's, and it is tested; it is not left to
    the model to tell the real delimiter from a near one.
  - **The value is recorded** with the admitted input, so that recovery
    and replay render the same bytes.
  Histories a test must show: content that carries an earlier seed's
  identifier; content that carries the very value drawn, with a test
  random source, so that the redraw is seen; near misses; and a crash
  and replay. And, apart from those, for the identifier itself: a test
  random source that repeats the value of a finished turn is made to
  draw again, in the same kernel run and after a restart; and one that
  never yields a usable value ends in a refusal with nothing written.
  **What this is not.** It is integrity of the input's form. It is not
  a promise that a model cannot be persuaded by prose or by tags that
  only look like a frame. That is why an origin is information and
  never authority. So a message from another
  session, a timer or a pull-request wake is not mistaken for the owner,
  and no application has to prefix text to say so. An origin is
  information. It gives no authority: what a turn may do is decided by the
  session's grant and mode. Asked for by the capability audit.
  **How `agent:<session>` is set.** A message from one session to another
  reaches the kernel from the Mitzo server, so the caller alone does not
  say which agent sent it. The provider names the operation it is serving
  when it submits or steers. The kernel checks that the operation was
  dispatched to that provider, whether it is still in flight or has
  completed, and takes the origin from that operation's session. An origin
  is information and gives no authority, so a completed operation is
  enough: a room that delivers a post later, when the recipient is free,
  still names its sender. Opening a session is different: there the
  operation must still be in flight (above). A submit or steer by a service that names
  no such operation has the origin `service:<name>`.
  **Where such input may go (revision 21; section 14.1, E1).** A submit
  or a steer from `provider:<name>` or `service:<name>`, with or without
  an operation, is admitted only to a session where that name holds **deliver**
  (below, "What a name may do in a session"). Any other target is refused
  `forbidden` at step 3, whether or not it exists. A provider's submit
  or steer always names the operation it is serving; one that names
  none is refused `forbidden`, and a process that wants the origin
  `service:<name>` connects with that service's credential. A failed
  check that the operation was dispatched to that provider is also
  `forbidden`. There is no time limit and no use count: what bounds
  the reach is the served set, which the owner controls and can
  narrow at any time. R37 and R9 are one question: without a way for
  the owner to grant `deliver` at run time, the application's inbox
  and rooms could deliver nowhere.
- **Every input carries the kernel's identifier.** The kernel puts its own
  identifier on every input it writes: the turn's ID on a prompt, the
  steer's on a steer. The adapter reports what becomes of each input by
  that identifier, and every result names the input its turn belongs to.
  So the kernel attributes work **by identifier, never by order**.

  | Adapter event | On Claude Code 2.1.322 [run] | On Codex CLI 0.171.0 |
  |---|---|---|
  | An input was queued, started, completed or cancelled | `command_lifecycle` with the input's `uuid` and that state. An input with no `uuid` is not reported at all. | [NV]. The input carries the kernel's identifier as `clientUserMessageId` [schema]; which notifications report each state is not captured. |
  | An input was **refused** by the harness and will never run | Not sent | The error answer to `turn/steer` whose `expectedTurnId` is no longer the active turn [schema; captured since, and seen only after the turn's result] |
  | A turn was announced | `system/init` | `turn/started` [schema, captured] |
  | A result arrived, for an input | `result`, with `user_message_uuid` | `turn/completed`. The adapter pairs Codex's turn ID with the input from the answer to its own `turn/start` request, so every result names its input [schema]. |
  | An interrupt left inputs queued | `still_queued` on the interrupt's answer | [NV] |

  The Codex column is from the harness-and-accounts design in mitzo-core
  (`docs/harnesses.md`), which read Codex's schema and was told of
  captures against a loopback stub; the revision 20 author has read
  neither. The Claude Code column was captured against a stub model (mitzo-core pull request 26). `command_lifecycle` has to
  be a message the adapter knows: under section 3.7 an unknown message
  from the harness is a protocol violation and stops the session
  (mitzo-core pull request 27 types it).
- **What happens to a steer** (decision V14). A steer that was written is
  **taken** when the adapter reports it queued and then completed before
  its turn's result (row T9a). Otherwise it is **left over** when the
  turn ends. The rule is to relax only on positive evidence:

  | When the turn ends | The rule |
  |---|---|
  | A written steer was **refused** by the harness (row T9b; new in revision 20) | It is recorded `steer.discarded` with cause `refused`, in the step that receives the refusal. It is not left over, and the instance is not ended: the refusal is positive evidence that it will not run. Claude Code never sends a refusal, so nothing changes for it. Codex refuses a steer whose turn has ended and never queues it. **This row covers the rare order only.** When a steer loses the race with the end of its turn, the turn's result is already on its way, so the kernel sees the result first, with the steer written and no report, and the refusal a moment later. By then the steer was left over and never reported queued, the instance has been ended by the last row of this table, and the late refusal is dropped and counted. In 40 provoked races on Codex 0.171.0 every refusal came after the turn's result, and none before it [captured against a stub, per the harness-and-accounts design]. Codex answers every `turn/steer` request exactly once, so a rule that waits for that answer up to the steer deadline is possible; it is open (section 13.12). The first Codex manifest declares steering off, so nothing reaches this until then. |
  | Every written steer was taken. Seen when a steer was written while a tool ran. | The turn ends like any other. |
  | The turn ended normally and exactly one steer is left over, which the adapter reported queued. Seen when a steer was written while the reply streamed, or after its content. | **The steer becomes the next turn** (row T10), with the steer's origin, in the same durable step as the old turn's end. Row T1's guards must hold, and the rest of the new turn's allowance must be paid for (section 3.10). |
  | Anything else: the turn was cancelled; two or more steers are left over; a left-over steer was never reported queued; row T1's guards fail; or the rest of the new turn's allowance cannot be paid for | **The instance is ended** (row S4, cause `steer_unresolved`) and each left-over steer is recorded `steer.discarded`. The session reopens at the next submit. |

  Three points make this safe:
  - **No gap.** The steer's turn starts in the same durable step as the
    old turn's end. So there is never a moment with a steer waiting and no
    turn, and a submit in between is refused `busy` by the ordinary rule.
  - **The new turn is tied to its input** (row T10a). The adapter must
    report the steer started within the steer deadline, and every result
    must name the running turn's input. If not, the instance is ended.
    Without the deadline, a turn made for a steer that had in fact joined
    the old turn would stay `running` for ever.
  - **A turn that began as a steer can be cancelled at the storage
    bound.** Row T10 pays for everything a turn may write before it
    starts one, so the cancel's record is already paid for. A test must
    show it: a steer becomes a turn, the store reaches its bound, and a
    cancel still succeeds.
  - **Every written steer ends with exactly one outcome record**: taken,
    became a turn, or discarded, where discarded includes one the
    harness refused (cause `refused`). When a session stops for any cause, each
    written steer with no outcome is recorded `steer.discarded` in the
    same durable step as the stop (row S4). After a kernel restart, step
    R5 records the same for any that is left. Two histories a test must
    show: the instance exits with a written steer left over, and the
    steer is discarded in the step that stops the session; and the
    kernel restarts with a written steer left over, and recovery records
    it discarded.
  - **"This steer must not run" has one rule: end the instance.** Ending
    it closes the gate in the same step, so no tool is allowed and no
    model request is forwarded, whatever the old instance does next.
- **One steer at a time** (revision 20). A steer is **pending** from the
  record that accepts it until its first outcome record: `steer.taken`,
  `steer.discarded` or `steer.not_delivered`. While a steer of the
  running turn is pending, a second `turn.steer` is refused
  `steer_pending` (row T9). Its sender holds it and sends it again when
  any of those outcomes is recorded, a refusal by the harness included
  (`steer.discarded {refused}`, row T9b), or when the turn ends; all are
  events. A history a test must show: the harness refuses a steer before
  its turn ends, and a second steer in the same turn is then admitted.
  So two steers are no longer
  left over together, and no application needs a rule of its own to
  prevent that. The "two or more" case in the table above stays as a
  defence: it can now only follow an adapter that reports wrongly. The
  rule adds no state, because the kernel already tracks each steer.
- **Steering is a capability** (section 4.6). A session whose manifest
  declares steering off refuses a steer `unsupported` at admission
  (section 3.6), and writes nothing to the harness.
- **How this rule got here.** Revision 18's first draft let a late steer
  become a turn with no signal to go by. Row T10 was then reserved, and
  an independent review showed that reserving it fenced nothing. Revision 19
  first ended the instance after **every** steered turn. The captures
  then showed the signals above; the owner narrowed the rule on 2026-12-10;
  and a last review pass tightened it to the form here. An earlier draft
  interrupted a steer's turn whose guards failed and ended it `refused`;
  a model request could have been forwarded before that interrupt
  landed, so that end reason is gone.
- **What is not tested.**
  - **Resume.** Whether a resumed instance brings back a steer that was
    queued in the old one. Every relaunch above rests on it not doing
    so. Admission suite 4 checks it (section 4.6). **If it fails,
    steering is turned off for that harness version**: `turn.steer` is
    refused, and nothing else changes.
  - **A steer while an approval or a hook is unanswered.** The table is
    safe either way: the steer stays queued, or Claude Code withdraws
    the request (row 10). It needs a capture, not a rule.
  - **Two steers in one turn**, and a steer in a sub-agent. Both
    relaunch until captured.
  - **An interrupt that also cancels queued input.** Experiment 2 saw
    Claude Code advertise `interrupt_cancel_queued_v1`. If it works, the
    cancelled case would need no relaunch. One capture decides it.
  - **The real model, and any other version.** The owner asked for one run
    against the real model; it had not been run when this was written.
  The judge may encode rows T9a, T10 and T10a and the steer outcomes.
- **Steering** (decision V7). A steer is `accepted` (recorded, not yet
  written), then `written` (written to the instance while the turn was
  running), and then one of: `taken` (the adapter reported it completed
  inside its turn), `became_turn` (it became the next turn), or
  `discarded` (its instance was ended with it left over). Or it is
  `not_delivered` (the
  turn ended or the instance changed before it could be written, which
  the kernel knows for certain) or `delivery_unknown` (the kernel
  restarted between the two records). Each is a record, so a reader of
  events sees it: `turn.steer`, `steer.written`, `steer.taken`,
  `steer.became_turn`, `steer.discarded`, `steer.not_delivered`, and
  `steer.delivery_unknown`,
  which step R5 writes. A steer
  is never written twice, and never to an instance or turn other than the one
  it named. Experiment 2 saw a steer folded into a running turn once, during
  a shell command [run, 2.1.272], and the captures on 2.1.322 saw the same.
- **`interrupted` after a cancel that leaves the session open.** The session
  is not stopped, so processes the interrupted tool started may still be
  running inside it. Section 5's recovery hold applies. The owner who wants
  them gone restarts or closes the session.

**Session.** The session is separate from its harness instances.

| State | Meaning |
|---|---|
| `opening` | A harness instance is being launched (section 4.4.1). Nothing is admitted yet. |
| `open` | The current instance is running and attached. Operations can be proposed. |
| `stopping` | The send gate is closed and the kernel is ending every process of the session. Nothing is admitted. |
| `quiesced` | Containment showed no process is left. The session has no instance. It can reopen or close. |
| `unavailable {reason}` | Containment could not show quiescence, or membership is unknown. Nothing is admitted. The owner has been told. |
| `closed` | Final. Recorded only after `quiesced`. |
| `abandoned` | Final. The owner gave up on a session that could not be shown quiesced. Its processes may still be running. It is never reported as quiesced. |

| # | From | Trigger | Guard | Durable write, first | Then | To |
|---|---|---|---|---|---|---|
| S1 | — | `session.open` is admitted | The start-up self-test passed in this epoch; the launch manifest is an admitted one (section 4.6); the storage reserve holds; the session's budget and the daily cap have room (section 4.3); the backend's reservation is made (on macOS: a relay port outside the quarantine is bound); and, if the caller is a provider, the rules for opening a session from inside another hold (below) | `session.opening {instance 1, backend, manifest digest, the backend's launch parameters (on macOS: the rendered profile's digest, the parameter values not held elsewhere, the relay's port and the boot identity; sections 2 and 4.6), the session instructions' digest, the grant's named-tool overrides, opened_for if any}`, with the session's configuration (section 3.5, "What an open names"), from revision 28 the level included | Start the session's relay on that port; run the gated launch, which creates the markers and records the launch intent itself (section 4.4.1) | `opening` |
| S2 | `opening` | The launch is released, and the adapter reports its launch handshake complete within the launch deadline. The handshake is what the harness needs before it can take a prompt: for Claude Code, the answer to `initialize`; for Codex, that and the answer to its thread start or resume, on which its tools and instructions are delivered. A handshake step that fails or is refused is a failed launch step (row S3): the gate never opens and no prompt is written. | — | `session.open {instance n}`, with `turn.started` for a waiting turn if there still is one | Open the send gate; write the waiting turn's prompt, if there is one | `open` |
| S3 | `opening` | Any launch step fails; the launch deadline passes; the owner closes the session or revokes its grant; or the grant reaches its own expiry | — | `session.stopping {cause}`, with row T7 | Stop: shut the relay, end the session by containment | `stopping` |
| S4 | `open` | Any of: row T6; row T10a; rows 17, 20 (a harness instance that contradicts its own result), 20a, 22, 24 or 26, or row 29 for a result that came before its action was sent; a native result that no allow explains (section 3.2, notes); the instance exits or its channel closes; a turn has ended with a steer left over that row T10 does not make into a turn (cause `steer_unresolved`; each such steer is recorded `steer.discarded`); a turn has ended and a close or a restart was requested while it existed (as the cause of its cancel, or while it was already `cancelling`); the owner closes or restarts the session while it has no turn that is `running`, `cancelling` or `waiting`; the grant is revoked or reaches its own expiry; the relay fails; a turn is cancelled with a native operation in flight on a harness whose interrupt cannot stop a running tool (row T4; cause `interrupt_cannot_stop`) | — | `session.stopping {cause}`, in the same durable step as the cause's own records, rows 10, 29 and 30 and row T7, and `steer.discarded` for every written steer that has no outcome yet, whatever the cause; from revision 25, also row W2a's records, and row W6's when the cause is `relay_failed` (section 4.7.1, `REL-stop`) | Close the send gate, detach the instance's channel, stop the relay answering, then end the session by containment | `stopping` |
| S5 | `stopping` | Containment returns quiesced | From revision 25: every released write of the session has its outcome (section 4.7.1, `REL-stop`). Until then the result is kept, nothing is recorded for it and the session stays `stopping`; the row is taken in the step that records the last such outcome, at the relay's stop deadline at the latest. A kernel restart in between loses the kept result, and step R1 and row W8 settle both | `session.quiesced` | Do the backend's clean-up and record it (on macOS: remove the markers). Release the backend's reservation (the relay's port). If the removal fails, the session is still `quiesced`, and the removal is tried again at the next submit and at the next start (step R1). | `quiesced` |
| S6 | `stopping` | Containment returns unavailable | From revision 25: as row S5, the wait included | `session.unavailable {reason}` | Tell the owner, naming the session and its marker directory. The backend's clean-up is not done and its reservation stays (on macOS: the markers stay, and the relay's port stays quarantined). | `unavailable` |
| S7 | `unavailable` | The owner asks for a retry, or the kernel restarts (step R1) | For an owner's retry: the session is under its retry limit (section 3.8); past it the retry is refused `limit`. The session's allowance paid for each retry when the session opened (section 3.10), so a retry is never refused `capacity`. | `session.stopping {retry}` | End the session by containment again | `stopping` |
| S8 | `quiesced` | A turn is submitted (row T1) | The grant is not revoked; no close was requested; the self-test passed in this epoch; no operation of the session is `outcome_unknown` (section 5); the harness, the account and the model that the launch would use pass the checks of an open (section 3.5, "What an open names"; stated in revision 27, as built); from revision 28, so does the level (`LEVEL-open`), the model is on the account's own list if it has one (`ACCOUNT-models`), and a launch whose model or level differs from the newest instance's has the capability it needs to resume, or starts `fresh` (`RUN-change`; refused `unsupported`); the earlier launch's markers are recorded removed; the session's budget and the daily cap have room (section 4.3); the backend's reservation is made. If the guard fails the submit is refused, with the reason, and the session offers playback only. | `session.opening {instance n+1, backend, manifest digest, the backend's launch parameters, the session instructions' digest}`, and from revision 28 in it the harness kind, the account, the model and the level of this instance (`RUN-state`), with `turn.waiting` | Start a new relay on that port; run the gated launch, with a new marker pair. The start kind is `resume`, where the new instance resumes the harness's saved state, or `fresh {seed}`, where it starts with no saved state and the seed, if there is one, in front of its first input. Which it is comes from the pending launch configuration (section 3.5, the start kind). | `opening` |
| S9 | `quiesced` | A close was requested, or the owner closes now | — | `session.closed` | — | `closed` |
| S10 | `unavailable`, or any launch not recorded quiesced. Never an `abandoned` session. | At start-up, the backend's restart evidence shows a restart since that launch (on macOS: the machine's boot identity differs from the one recorded) | The boot identity is one the start-up self-test has confirmed (section 4.4.1) | `session.quiesced {reboot}` | Remove the markers, and record that | `quiesced` |
| S11 | `unavailable` | The owner abandons the session | Caller is the owner | `session.abandoned`, saying that its processes may still be running | Keep telling the owner which marker directory it was. The backend's reservation stays, across kernel restarts, until its restart evidence shows a restart (on macOS: the relay's port stays quarantined until a reboot). | `abandoned`. Final: no later row or recovery step changes it. After a reboot the kernel removes its markers, which ends the port's quarantine, and does nothing else. |

**Every command in every session state.** "No effect" means the answer is
computed from state and nothing is written (section 3.6).

| Command | `opening` | `open` | `stopping` | `quiesced` | `unavailable` | `closed`, `abandoned` |
|---|---|---|---|---|---|---|
| Submit a turn | Refused `busy` | Row T1, or refused `busy` if a turn exists | Refused `busy` | Rows T1 and S8 | Refused `unavailable` | Refused `closed` |
| Cancel the turn | Row T4a if a turn is waiting; otherwise row T8 | Row T4, or row T8 | Row T8 | Row T8 | Row T8 | Row T8 |
| Steer | Refused `no_running_turn` | Row T9, or refused with the code row T9 names | Refused `no_running_turn` | Refused `no_running_turn` | Refused `no_running_turn` | Refused `no_running_turn` |
| Close | Row S3; then row S9 after row S5 | Row T4 if a turn is running. If a turn is already `cancelling`, the close is recorded and waits for it. Row S4 when that turn ends, or at once if there is no turn; then row S9 | Recorded; row S9 after row S5 | Row S9 | Recorded. It waits: `closed` needs `quiesced`. The owner can retry or abandon. | No effect |
| Revoke the grant | Row S3 | Row S4 at once (rows 24 and 29) | Recorded | Recorded; row S8 then refuses `revoked` | Recorded | No effect: the grant ended with the session (section 3.6) |
| Restart the instance | Refused `busy` | As close, without the close, and recorded in the same way if a turn is already `cancelling`: the session ends `quiesced` and reopens at the next turn | A restart that only stops: no effect. One that sets a start kind, a seed, an account or, from revision 28, a model or a level: recorded, with its receipt, for the next launch (row S8) | As in `stopping` | Refused `unavailable`; retry instead | Refused `closed` |
| A change of mode, or of the grant's named-tool overrides | Recorded; in force from row S2 | In force at the next step | Recorded | Recorded | Recorded | Refused `closed` |
| A change to the session's budget (row B5) | In force for the next request | In force for the next request | Recorded | Recorded | Recorded | Refused `closed` |
| Retry containment | No effect | No effect | No effect | No effect | Row S7, or refused `limit` | No effect |
| Abandon | Refused `not_unavailable` | Refused `not_unavailable` | Refused `not_unavailable` | Refused `not_unavailable` | Row S11 | No effect |

Two commands do not depend on the session's state, and neither names a
session revision. An approval answer names the operation and the approval
ID, and is decided by the operation's state alone (rows 6 to 8 and 11).
An acknowledgement names the operation: it is row 19 in every session
state, including `closed` and `abandoned`, and `no_effect` if the
operation is not `outcome_unknown`. If they named a session revision, a
turn that ended between the card and the answer would make the answer
stale, which rows 11 and 19 do not intend.

**Every refusal code a command can get.** A closed list. Section 3.6 gives
the order in which they are decided.

| Code | Means | Decided at (section 3.6) |
|---|---|---|
| `invalid` | The message does not fit the schema for this caller. An owner's `session.open` that carries `opened_for` is one case. So are, from revision 21: a command ID over 256 bytes (R3); `resume` with a seed, in one command or as a patch onto a pending `resume` (R1); an override list that is not allow-only or names anything but a Mitzo tool (R20); a write root of `/` (R19); a name in `serves` that is not a configured service (section 3.5). | Step 2. Two cases are decided at step 7, because they depend on state or time: a submit that names a start kind or a seed to a session where the submit causes no launch (R2); and an all-sessions grant whose expiry is not in the future (section 3.5). |
| `forbidden` | The caller's role may not send this, or the request names another owner. A provider's `session.open` with no `opened_for` is one case; a submit from a service or a provider that names a start kind or a seed is another; so is any restart from a service but the one it may send. From revision 21: a submit or steer from a service or a provider to a session where that name does not hold `deliver`; a provider's submit or steer that names no operation, or one not dispatched to it. | Step 3 |
| `mismatch` | The command ID was used before, with a different payload | Step 5 |
| `stale` | The session revision or store generation it expects is not current; from revision 21, the policy revision a submit or steer optionally names is not current; from revision 23, the policy revision a change of mode or of the named-tool overrides names is not current; the turn it names is not the session's current turn; the instance it names is not the session's newest, for a steer and for a restart that only stops; or, for an approval answer, row 11. A revocation can be `stale` only by its store generation (revision 23) | Step 6 |
| `busy` | The session is `opening` or `stopping`, or already has a turn | Step 7 |
| `unavailable` | The session is `unavailable` | Step 7 |
| `closed` | The session is `closed` or `abandoned`, or a close has been requested (row S8) | Step 7 |
| `no_running_turn` | A steer, and the session has no running turn | Step 7 |
| `steer_pending` | A steer, and an earlier steer of this turn is still pending (row T9) | Step 7 |
| `not_unavailable` | An abandon, and the session is not `unavailable` | Step 7 |
| `outcome_unknown` | A submit, and an operation of the session is `outcome_unknown` (rows T1 and S8) | Step 7 |
| `unsupported` | The command needs a capability that the session's manifest declares off (section 4.6): a steer where steering is off is one case; `resume` together with a changed account, where the manifest does not declare `resume_across_accounts`, is another; from revision 28, a changed model or level that would have to resume, where the manifest does not declare `resume_across_models` or `resume_across_levels` (`RUN-change`), is a third | Step 7 |
| `self_test` | An open or a reopen, and the start-up self-test has not passed in this epoch | Step 7 |
| `harness_not_admitted` | An open, and no admitted launch manifest exists for the harness kind it names; also, stated in revision 27, a restart that names an account (from revision 28, or a model or a level) and a submit that would start an instance (row S8), for the session's harness kind | Step 7 |
| `account_missing`, `account_expired`, `account_kind_not_allowed`, `model_not_allowed` | An open, a restart that names an account, or (stated in revision 27) a submit that would start an instance (row S8): the account's label is not enrolled, or from revision 27 its file is `unreadable`, or `unknown` as `newer` (section 4.3, `ENROL-unreadable`); its credential has expired; its kind is not one the manifest allows; the model is not on the manifest's list for that kind. From revision 28 a restart that names a model or a level is checked the same way, and `model_not_allowed` is also for a model that the account's own list leaves out (`ACCOUNT-models`) | Step 7 |
| `level_not_allowed` (revision 28) | An open, a restart that names an account, a model or a level, or a submit that would start an instance: the level is not one the manifest offers for that account kind and model, or a level is named and it offers none | Step 7 |
| `markers` | A reopen, and the earlier launch's markers cannot be removed | Step 7 |
| `not_approved` | A provider's open that does not match an approved operation still in flight (rule 3 above) | Step 7 |
| `revoked` | The grant the command relies on is revoked or expired | Step 8 |
| `limit` | A limit of section 3.8: steers in a turn, containment retries, or a prompt or seed larger than the content limit; from revision 21, names in a session's grants, and an all-sessions grant longer than its maximum | Step 9 |
| `budget` | An open or a reopen, and the session's budget or the daily cap has no room (section 4.3) | Step 9 |
| `reservation` | An open or a reopen, and the backend's reservation cannot be made (on macOS: no relay port can be bound) | Step 9 |
| `capacity` | Admitting it would break the storage reserve (section 3.10) | Step 9 |
| `identifier_unavailable` | A submit or a steer, and no unused identifier could be drawn for its input (section 2) | Step 10, before anything is written |
| `storage_failed` | The durable write failed (section 3.10). The kernel is stopping. | Step 10 |

`no_effect` is an answer, not a refusal (step 7). The command table
above gives the code for each session state, and that code comes first.
Among the other codes of one step, the one higher in this table is given,
with one exception (revision 21, R38): for a provider's open,
`not_approved` is decided first among the step-7 codes, so a provider
whose open matches no operation it serves learns nothing about the
installation's self-test, manifests or accounts. At step 9 the
reservation is tried before capacity is known; a `capacity` refusal
releases the reservation it made (R7).
Reading and subscribing have their own short list (section 3.12).

**Which role may send what.** A closed table for version 1.

| Role | May send |
|---|---|
| `owner` | Every command in the table above; approval answers and acknowledgements; grants and revocations; changes to mode, overrides, budgets and the daily cap; `session.open` without `opened_for`; from revision 21, `session.serve`, `service.grant_all` and `service.revoke_all` (below); and, at the Mac only, the daemon-local admin command that rotates the store (section 3.10). From revision 24 it may also add an API key, and from revision 26 replace or remove one; from revision 27 also remove an account whose file is damaged; none of these is a command (section 4.3) |
| `provider:<name>` | Results and query answers for its own operations; `session.open` with `opened_for` (the rules above); `turn.submit` and `turn.steer`, each naming an operation it is serving so that the input's origin is that operation's session (the origin rule above), and only to a session where its name holds `deliver`. Its submit names no start kind and no seed. |
| `service:<name>` | `turn.submit` and `turn.steer`, with the origin `service:<name>`, only to a session where it holds `deliver`. Its submit names no start kind and no seed. And one restart, on the conditions below. |

Anything else from a role is refused `forbidden`. A service or a provider
cannot cancel a turn, close or abandon a session, answer an
approval, acknowledge an outcome, or change a mode, a grant or a budget.
A provider cannot restart a session or choose how its next instance
starts; a service can do so in one case only.
One process may hold a provider's credential and a service's; each
connection authenticates as one of them.

**The one restart a service may send** (decided by the owner on 2026-12-11;
section 13.1, D2). A named service may send a restart that sets a
`fresh` start and a seed, and nothing else, on three conditions. The
owner has granted that service `restart` for the session (below;
revision 21 replaces "configuration names for that service" with
this, and keeps it apart from the grant to deliver). The session
has no turn that is `running`, `cancelling` or `waiting`, so a service
never cancels anyone's turn; if it has one, the restart is refused
`busy`. And it names the session revision, like any restart that sets
something. The seed is recorded and framed under the service's origin.
It is a patch to the pending launch configuration, and it cannot name
an account or `resume`, nor, from revision 28, a model or a level. **It never replaces what the owner has
pending.** If the pending configuration holds a start kind or a seed
that the owner set, the service's restart is refused `forbidden` and
the owner's choice stands; a service may replace only a seed that a
service set. A pending account is not touched by it in any case, and
an owner's later patch replaces a service's kind and seed as it would
his own. Any other restart from a service, and any restart of a
session where it does not hold `restart`, is refused `forbidden`. This is how a seat gets a fresh context without a tap from
the owner. It gives a service no other stop: it still cannot cancel,
close or abandon, and its submit still names no start kind.

**What a name may do in a session** (new in revision 21; sections 14.1
and 14.3). A configured name `x` acts in one namespace, as `service:x`
and as `provider:x` alike (section 3.12). It holds, per session, up to
three separate powers, and each comes from its own source:

| Power | What it allows | Where it comes from |
|---|---|---|
| **read** | The session's events without content (section 3.12), and the session in the current-state reads | Only from `provider:x` having opened the session for an approved operation (rule 3 above). Never from the owner's naming: that would be D1's route (a), which the owner did not choose. For any other session the service gets state from the owner's gateway (D1, route (b)). |
| **deliver** | `turn.submit` and `turn.steer` there, as `service:x`, and as `provider:x` naming an operation it serves (the origin rule above) | `provider:x` opened the session; or the owner granted it |
| **restart** | The one restart a service may send (above, D2) | Only the owner's grant. Opening a session does not give it, and neither does `deliver`. |

**A session `provider:x` opened** gives `x` read and
deliver, for the session's life, to `service:x` as much as to
`provider:x`, because the name is one. So a timer, a wake or a
pull-request event that a service sends to a worker its provider side
opened needs no naming. It is not withdrawable apart from the session.
It does not give `restart`.

**The owner's grants.** `session.open` from the owner may carry
`serves`, a list of `{name, deliver, restart}`, at most the configured
number of names (section 3.8; over it, `limit`); `session.opening` records it. Later, the
owner sends `session.serve {session, name, deliver, restart}`, which
sets both grants for that name as given. It is owner-only. It names no
session revision: like a mode change it does not move one, and it is
decided by the session's state alone. It is recorded as
`session.served {name, deliver, restart}` and paid from free space,
like a change of mode; it is refused `closed` on a `closed` or
`abandoned` session, and `capacity` when free space cannot hold it. A
command that changes nothing is `no_effect`. For each name and each
power the state has three values, not two: **unset** (no owner grant
recorded), **true** or **false**. An explicit false is what excludes a
session from an all-sessions grant (below), so setting false where the
power was unset is a change, recorded, even if the power was already
not in effect; only a command that sets exactly the values already
recorded is `no_effect`. A name that is not a
configured service is `invalid`. The owner's grants never remove what
the opened-child case gives.

**The installation's configuration no longer names sessions** for a
service. Revision 20 did, one by one, read at kernel start; that list
could name only sessions that already existed, and changing it ended
every session (section 3.12, a kernel restart). Revision 21 keeps from
the configuration only which service and provider names exist and
their credentials. A builder that reads a configured list today
converts it once into `session.serve` records with `deliver` and
`restart` at the next start, and then drops it. That conversion does
not carry revision 20's read: the gateway forwards state instead.

**Withdrawing.** When the owner clears `deliver`, the name's later
submits and steers there are `forbidden`; when he clears `restart`, its
restart is. A turn it already started is not touched: withdrawal is not
a cancel. The application's client puts these grants on the
`session.open` it makes, in its `serves` field, and the owner's
gateway, which holds the owner's role and composes no command of its
own, forwards that command unchanged (the application's rule 5). So a
seat or a worker created from the phone gets `deliver` in the same
command that opens it, and a seat gets `restart` too. No
command at the Mac and no kernel restart is needed. **Which sessions
get which grant is the application's policy, and it is visible:** the
kernel can list, per session, which names may deliver and which may
restart (section 3.12, the current-state reads), and the owner can
withdraw either. **One exception is not withdrawable:** the read and
deliver that the opened-child case gives last for the child's life, and
`session.serve` cannot remove them. Stopping that authority means ending
the session (close or abandon), or removing the name from configuration,
which needs a kernel restart. The current-state read therefore shows each
name's **effective** powers in a session and the source of each
(`opened`, `owner` or `grant_all`), not only the flags the owner set.

**A time-boxed grant across all sessions** (revision 21, decided by
the owner with E1). Grants are configurable per service and
per session, and the owner may also grant a named service a power in
**every** session for a stated time. The kernel has no rooms: a grant
"per room" is the application's, made as per-session grants on each
member session by the client's own commands (`serves` on the open,
`session.serve` later), which the gateway forwards unchanged, and listed
and withdrawn the same way.

- **The command.** `service.grant_all {name, deliver, restart,
  expires_at}`, owner only, a command about the installation: it names
  the store generation and no session revision. It sets `deliver`,
  `restart` or both; it never gives read (D1 stands), and it never
  reaches a session that is `closed` or `abandoned`. `expires_at` is
  mandatory, must be in the future, and may be no further ahead than
  the configured maximum (section 3.8). A missing or malformed expiry
  is `invalid` at step 2. Whether it is in the past is decided only
  after duplicate and mismatch handling: an expiry at or before the
  time the command is decided is `invalid` at step 7, so an identical
  retry of an admitted grant, arriving after its expiry, still gets its
  original receipt (step 4) and recreates nothing, while a fresh
  command with a past expiry is refused and grants nothing. An expiry
  beyond the maximum is `limit` (step 9). Histories a test must show:
  a grant, its expiry, then an identical retry that returns the
  original receipt; and a fresh command with the same past expiry,
  refused. At
  most one is live for a name: a new one replaces it, in one step.
- **Its records.** `service.grant_all_started {name, deliver, restart,
  expires_at}` and `service.grant_all_ended {name, cause}`, with cause
  `expired`, `revoked` or `replaced`. Both are installation events
  (section 3.12). The start is paid for when the command is
  admitted (section 3.10, its own row of the reserve table), and pays
  for its end in the same step, so the end can always
  be written; if it cannot be paid for, the command is refused
  `capacity`.
- **What it covers.** While it is live, the name holds each power it
  sets in every session that is not `closed` or `abandoned`, including
  sessions opened during the window, **except** a session where the
  owner's latest per-session grant for that name has set that power
  false. A per-session withdrawal therefore excludes that session from
  the all-sessions grant too. The session read (section 3.12) shows
  each effective power with its source: `opened`, `owner` or
  `grant_all`.
- **Ending it.** The owner ends it at any time with `service.revoke_all
  {name}` (cause `revoked`). It lapses on its own at `expires_at`
  (cause `expired`). The expiry is applied by the rule that the clock
  goes first (section 3.9): an expiry that is due is recorded before
  the next step, so a submit, steer or restart that arrives after the
  expiry time is judged without the grant, and is `forbidden` where
  nothing else gives the power, even if it was sent before.
- **In flight at the end.** As for a withdrawal, ending the grant
  cancels nothing. A turn the service already started runs on; a steer
  already accepted keeps its outcome rules; a restart the service
  already patched into a pending launch configuration stays; a command
  admitted before the end keeps its receipt. Only later commands lose
  the power.
- **Recovery and rotation.** A live grant is rebuilt from the log at a
  kernel start. One whose expiry passed while the kernel was down is
  recorded ended `expired` before any command is admitted. A rotation
  is refused `busy` while any such grant is live, so nothing about it
  needs carrying.

Rules that go with the session rows:

- **`launch_digest`** (revision 21). `session.opening` carries
  `launch_digest`: the SHA-256 of the backend's launch parameters (row
  S1), in the same canonical encoding the kernel uses for the manifest
  digest (R28). The profile's digest is one of those parameters and is
  not a second field. The owner reads the parameters themselves; a
  service reads only the digest, because the parameters name the relay
  port and the boot identity. **It covers the launch parameters that the
  same record holds, and nothing else** (revision 25; so it is as built).
  The two real paths of `MAN-role` are among them (section 4.6), and so is
  the digest of the profile as rendered. A value that is left out because it
  is held elsewhere is not rebuilt for this digest. A change in it still
  changes `launch_digest` if the value is in the profile, through the
  profile's digest. So `launch_digest` can always be checked from the record
  alone. To read a value that is left out, the owner needs the session's
  configuration or the manifest that the record names.
- `closed` is recorded only after `quiesced`. `turn.ended` never implies
  quiesced.
- **A close or a restart is never lost.** Its command is recorded when it is
  admitted (`session.close_requested` or `session.restart_requested`). If a
  turn is running, that request is the cause of the cancel (row T4). If a
  turn is already `cancelling` for another reason, the request waits on it.
  Either way row S4 fires when the turn ends, by row T5 or row T6.
- While a session is not `open`, row 1's guard fails and nothing is
  dispatched for it.
- `closed` does not wait for K operations still at a provider. They end by
  row 12 or 13 and are shown on the closed session. They do block a store
  rotation until they are terminal (section 3.10).
- **A launch needs the earlier launch's markers gone.** The containment
  journal reuses a session ID only once the earlier lifecycle is quiesced
  and its markers are recorded removed. Row S5 removes them after recording
  quiescence, and that removal can fail. So row S8 first tries any removal
  still outstanding, and refuses the submit with reason `markers` if it
  fails again. The session stays `quiesced` and can still be closed.
- Each launch is its own containment lifecycle, with its own marker pair. The
  session ID is reused across them, which the containment journal allows once
  the earlier lifecycle is quiesced and its markers removed.
- **A launch's journal records are durable steps of their own, after
  `session.opening`.** Row S1 or S8 writes `session.opening` first. The
  gated launch then writes its intent, its registration and its release,
  each as its own step, in the order of section 4.4.1: the intent holds
  the markers' identities, and the markers are created after
  `session.opening`. So "`opening` with no launch intent recorded" (step
  R5a) is a state the log can really be in, and it means nothing was
  spawned. A kernel built against a scripted backend may let
  `session.opening` stand for the intent; one with a real backend may not.
- **A session's relay port is not given to another session while a process of
  the old launch could still reach it.** On a stop the relay stops answering
  but keeps its port bound until `session.quiesced` is recorded.
  **This holds across kernel restarts.** The port is in the launch record
  (rows S1 and S8). A port recorded for a launch that is not recorded
  quiesced is **quarantined**: no launch is ever given it, in any epoch.
  The quarantine ends when that launch is recorded quiesced (row S5 or
  S10) or, for an abandoned session, when step R1 records its markers
  removed after a reboot. A relay dies with its kernel, so after a
  restart nothing is listening on those ports: step R1 binds each of them
  again, with a listener that accepts nothing, before any session opens.
  If one cannot be bound because another program has taken it, the
  kernel reports that with the start's self-test result and still never
  allocates it. What that other program then answers to an old process
  is outside the kernel's control. Revision 18 said the port "stays held while this kernel runs".
  An independent review showed what that allowed for an abandoned session: its
  processes survive a kernel restart, and a new session's relay could be
  given the port they are still allowed to reach. The same was true of
  every `unavailable` session.
- **The start kind** (row S8). `resume` is the default. `fresh {seed}`
  starts the next instance with no saved state, and the caller may supply
  a seed. The session keeps its identity, its grant, its log and its
  operations, so everything that points at it still does. Section 5's
  rules apply to both kinds. The seed is not a turn of its own: it is
  delivered in front of the first turn's prompt, in the same harness
  input, so that one
  kernel turn is one harness turn, and it carries the origin of whoever
  supplied it. The kernel does not decide when to start fresh and does not
  write the seed; those belong to the application. It is in the table so
  that a session is not one context window with a durable name. Asked
  for by the capability audit. Revision 19 reserved this start kind and
  said the judge should not encode it. Revision 20 completes the rule,
  because the application's seats depend on it, and the judge may now
  encode it:
  - **The owner chooses it, with one exception.** The start kind, and a
    `fresh` seed, are set by an owner's command, and otherwise only by
    the one restart a service may send (the role table above). An owner's
    restart of an `open` session records them with
    `session.restart_requested`, for the next launch. An owner's own
    submit to a `quiesced` session sets them for the launch it causes,
    and replaces a recorded choice. A submit from a service or a
    provider names no start kind and no seed: one that does is refused
    `forbidden`, and the launch it causes uses the pending
    configuration as it stands, or `resume` if that is empty. Choosing the context an agent
    starts with is authority over the session, not input to it, which
    is why a service holds it only as that one stated restart, by
    the owner's decision (section 13.1, D2).
  - **The seed and the prompt keep their own origins.** They can come
    from different callers: the owner records a restart with a seed,
    and a service submits the first prompt. They travel as one harness
    input, in two frames that the kernel writes, each under the origin
    of its own supplier, in the fixed framing that content cannot
    imitate (the origin rule above). So neither text is ever shown
    under the other's origin.
  - **The pending launch configuration.** Each session has one. It is
    durable, and it is empty after every launch. It holds up to five
    things for the next launch: a start kind, a seed with its supplier,
    an account and, from revision 28, a model and a level
    (`RUN-change`, below). An owner's command that sets any of them is a
    **patch**: what it names replaces that part, and what it does not
    name stays as it was. Setting the start kind to `resume` clears the
    seed. So "account B", then "`fresh` with this seed", gives a fresh,
    seeded launch under B, and so do the same two commands in the other
    order.
  - **A fresh start may have no seed.** The seed is optional. A `fresh`
    launch with none starts the instance with the session's standing
    instructions and the first turn's prompt, and nothing else. That is
    what an account change gives when no seed is pending.
  - **`resume` and a changed account do not go together**, unless the
    manifest declares `resume_across_accounts`. The check is made on the
    configuration a command would leave, when the command is admitted,
    and it is the same whoever asks and however: a restart that names
    `resume` and another account, an account change onto a pending
    `resume`, a `resume` set onto a pending account change, and a submit
    that names `resume` over one, are each refused `unsupported`. A
    configuration with a changed account and no start kind named is a
    `fresh` start. So nothing ever launches `fresh` where the owner
    asked, in words, for `resume`: no command converts a named `resume`
    to `fresh` by implication, the owner can still replace his own
    pending choice in words, and a service cannot replace it (the role
    table above). A command that is refused leaves the
    pending configuration exactly as it was, like any command that is
    not admitted.
  - **In the log.** `session.restart_requested` records the whole
    pending configuration as it stands after the patch, not only what
    the command named: the start kind and who set it, the seed's digest
    and the seed's supplier as authenticated (a digest alone could not
    say who supplied it), the account, and from revision 28 the model and
    the level. So the newest such record since the session's
    last `session.opening` says everything the launch needs to know.
    **The seed's text is stored once**, as content of the record of the
    command that supplied it; a later patch that keeps the seed repeats
    its digest and supplier, not its text, and the launch finds the text
    by that digest. Both records are in the log, so a kernel restart
    loses neither, and the text is paid for once, when its command is
    admitted. `session.opening` records what was
    launched, the seed's origin included, and empties the pending
    configuration. `turn.started` carries the prompt's origin. The
    seed's text is content (section 3.12).
  - **When it can be set.** While the session is `open`, `stopping` or
    `quiesced`. In `opening` the command is refused `busy`, and the
    owner sends it again. It is never answered `no_effect`: that answer
    is for a command that would change nothing (section 3.6, step 7),
    and this one changes what the next launch is. An owner's submit to
    a `quiesced` session that names a start kind or a seed is a patch
    too, applied in the step that launches.
  - **What row S8 launches with.** The pending configuration, checked
    as a whole whatever the submit asks for: the account's kind, the
    model and, from revision 28, the level must be ones the manifest
    allows, and the model must be on the account's own list if it has one
    (`ACCOUNT-models`), with the open's refusal codes,
    and if the account is not the one the session's last instance ran
    under, the start is `fresh` unless the manifest declares
    `resume_across_accounts`, with the pending seed if there is one and
    with none if there is not. If the account is the same and the model or
    the level is not, the start is `resume`, if the manifest declares what
    that needs; where it does not, and nothing pending or in the submit
    says `fresh`, the submit is refused `unsupported` and nothing is
    launched (`RUN-change`, below). An owner's submit that names `resume`
    where `fresh` is required is refused `unsupported`, by the rule
    above. Histories a
    test must show: the owner changes only the account of a `quiesced`
    session, and the next submit launches `fresh` under it with no seed;
    a submit, and a restart, that each try to pair `resume` with a
    changed account are refused; an account
    change and then a `fresh` seed with no account, and the same two in
    the other order, each give the same seeded launch; and each of these
    again with a kernel restart between the commands and the submit,
    where the seed's text is still there. For a service's restart:
    the owner has `resume` pending and the service's restart is
    refused, and the launch resumes; the owner has a seed and an account
    pending and the service's restart is refused, and both stand; a
    service's seed is pending and the owner then sets only an account,
    and the launch is fresh under that account with the service's seed
    and the service's origin on it; and a service's restart that names
    an old session revision is refused `stale`.
  - **Bounded.** A seed is bounded like a prompt: one larger than the
    content limit is refused `limit` when the command carrying it is
    admitted, and it counts against the first turn's content limit.
  - **What `resume` means afterwards.** The saved state of the session's
    newest instance. Older saved state is kept and never resumed.
  - **It does not wait for the resume check.** `fresh` uses none of the
    harness's saved state, so it does not depend on what admission suite
    4 shows about resume.
- **What an open names** (revision 20; decision V16). An open names the
  **harness kind**, the **account** by its label, and the **model**. The
  harness kind selects the admitted manifest; the account's kind must be
  one that manifest allows; the model must be on that manifest's list
  for that kind. All three are in the session's configuration, recorded
  on instance 1 of `session.opening`. A choice that is not valid is
  refused before anything is reserved or launched, with a reason:
  `harness_not_admitted`, `account_missing`, `account_expired`,
  `account_kind_not_allowed`, `model_not_allowed` or, from revision 28,
  in which an open may also name a level, `level_not_allowed`.
- **A restart may name another account**, of a kind the session's
  manifest allows. Like every restart it is the owner's command, and
  because it sets something for the next launch it names the session
  revision (section 3.6, step 6). The new instance gets a new relay enrolled with that
  account, and `session.opening` for the new instance records it. The
  new instance starts `fresh`. It resumes natively only if the manifest
  declares `resume_across_accounts`, which no manifest does until a
  suite shows it: saved state can hold content that only the first
  account's provider accepts back [NV].
- **An account's own list of models limits it** (`ACCOUNT-models`; revision
  28). Two accounts of one kind can go to providers that offer different models,
  and a manifest lists models for a kind. An account already has a list of its
  own, which the owner may give with its key (section 4.3). Until now it was
  only shown. From this revision, if that list is not empty, a model has to be
  on it as well as on the manifest's: otherwise an open, a restart and a submit
  that would start an instance are refused `model_not_allowed`. An empty list
  limits nothing. The list is the owner's word and not checked with the provider. It is
  not in the manifest, so a change to it needs no new admission.
- **An open may name a level** (`LEVEL-open`; revision 28). A level is how
  hard the model is asked to think: Claude Code calls it effort, Codex
  reasoning effort. The open's field `level` is optional, and its value is a
  name from the manifest's list for that account kind and model (section
  4.6), not a closed list in this note, so a later level changes no schema.
  - **Named and offered:** the session runs at it.
  - **Named and not offered,** or the manifest offers none for that model:
    the open is refused `level_not_allowed`. It is never ignored.
  - **Not named:** the session runs at the default that the manifest names
    for that model. The record holds that name, as if it had been asked for.
  - **The launch always gives the level to the harness in words,** if there
    is one. So what the record says is what the harness was started with, and
    a default that the harness changes later changes nothing here.

  A level is the harness's setting, and this note promises nothing about how
  much a model thinks at it. The session's budget counts requests (section
  4.3), not their size, so a higher level can cost more within one budget.
- **A chat changes its model or level with its next instance**
  (`RUN-change`; revision 28). `session.restart` may also name `model` and
  `level`. Like an account, each is the owner's alone, is a patch to the
  pending launch configuration, and makes the restart one that sets
  something: it names the session revision, and it is recorded.
  - **Each launch runs on four things:** the harness kind, which never
    changes in a session, the account, the model and the level. What the
    pending configuration does not name is as the newest `session.opening`
    records it. Where that record has no level, because it is from before
    this revision, the launch uses the manifest's default.
  - **The four are checked together,** when the command is admitted and again
    by row S8, with the codes of an open. So a new model that does not offer
    the chat's level is refused `level_not_allowed`, unless the command names
    a level it does offer: nothing picks another level without saying so. If
    the launch's model offers no levels and the pending configuration names
    none, it runs without one.
  - **The chat goes on where it was.** With the same account, a launch with
    another model or level starts with `resume`, like any launch whose start
    kind nobody set. For that the manifest must declare
    `resume_across_models` for a changed model, `resume_across_levels` for a
    changed level, and both if both change (section 4.6). The level counts as
    changed only between two names. A launch without a level, or after a record
    that has none, is not a change of level, so a chat from before this
    revision resumes as it does today.
  - **It never forgets without being told to.** Where the manifest does not
    declare what is needed, the command is refused `unsupported`, unless the
    configuration it would leave starts `fresh`: because the command names
    `fresh`, because a `fresh` start is pending, or because the account
    changes too. The pending configuration then stays as it was. So a changed
    model or level alone never turns a chat that would have resumed into a
    `fresh` one. Row S8 checks it again, for a manifest that changed since:
    the submit is refused `unsupported`, and nothing is launched.
  - **A changed account is as before:** `fresh`, unless the manifest declares
    `resume_across_accounts`. The model and the level may be named in the same
    command, and then have to be right for the new account's kind.
  - **When it takes effect.** At the next launch, never inside an instance.
    A restart ends a running turn, whatever it sets (the command table
    above). So an application that wants the reply to finish sends the restart
    when the turn has ended; it names the session revision, so it is refused
    `stale` if another turn has started since. The kernel does not keep a
    change for after the turn.
- **What a chat runs on can be read** (`RUN-state`; revision 28).
  `session.opening` records the harness kind, the account, the model and the
  level of its own instance, on every launch and not only the first.
  `session.state` and `sessions.list` give the same four as `runs`, with the
  instance's number, from the newest `session.opening`; what is pending is
  beside it and is never mixed into it. The level there is one of three: a
  name; that the manifest offered none; or nothing at all, where the record is
  from before this revision, which an application shows as not known. `runs`
  says what the harness was started with. It is not a report by the provider.
  It is state, not content, so a service sees it for the sessions it reads.
- **The boot identity** has to have both halves of one property: the
  operating system gives it a new value at every boot, **and it never
  changes at any other time**. The first half is what lets row S10 fire. The
  second is what makes it safe: row S10 is the only way to `quiesced` that
  does not go through the clean scans, so a value that could change without
  a reboot would record a false `quiesced` and let row S8 launch beside
  processes that are still running. A boot time taken from the wall clock
  is not such a value, because it moves when the clock is corrected. The
  candidate is the system's boot session identifier (`kern.bootsessionuuid`)
  [a reviewer's knowledge; not run by anyone this note can cite]. The
  start-up self-test must read it and refuse local sessions if it cannot.
  **Row S10 is not to be used until that value has been checked on the
  pinned macOS** (section 9). No process survives a reboot, so a launch
  recorded under an earlier boot has none left. The containment crate does
  not record a boot identity yet (section 11.5).
- `unavailable` is not a safe resting state when processes may still be
  running. The kernel keeps telling the owner until a retry succeeds, the
  machine reboots, or the owner abandons the session.

### 3.6 Admitting a command

The second review found the order of checks unspecified, and the scope of a
command ID unclear. For every mutating call from the owner's client or a
provider, in this order:

1. **Authenticate** the connection. Unauthenticated callers learn nothing, not
   even whether an ID exists.
2. **Validate** the message against the schema. An invalid message from an
   authenticated caller is refused with `invalid`.
3. **Authorise** the caller's role for the method (the role table in
   section 3.5). A role that may not send it, and any request naming
   another owner, is refused with `forbidden`.
4. **Duplicate.** If this command ID was already admitted in its scope with the
   same canonical payload, return the original receipt and stop.
5. **Mismatch.** Same ID, different payload: refuse with `mismatch`.
6. **Stale.** Refuse with `stale` when what the command expects is not
   current. Every command names the store generation it is for. What
   else it names depends on what it acts on:
   - A cancel and a steer name the **turn's ID**, and a steer also names
     the instance. They are stale when the session has a current turn
     (`waiting`, `running` or `cancelling`) and it is another one, or the
     instance named is not the current one. Without that, a cancel that
     was answered `no_effect` and is retried after the next turn has
     started would cancel that turn. A cancel that names any turn while
     the session has no current turn is `no_effect` (step 7).
   - **A submit names the session revision, and a steer names the turn
     and the instance, whoever sends them.** A provider or a service is
     held to the same fence as the owner. The fence is what stops an
     input made for one piece of work being delivered into another: a
     steer refused `steer_pending` leaves no receipt, and if it named
     nothing it could be sent again after the owner had ended that
     instance and be admitted into a different turn on the next one; a
     submit that named no revision could reopen a session that had been
     stopped since it was written. Three histories a test must show: a
     steer that was refused, sent again after its instance was stopped
     and the session reopened, is refused `stale`; a first submit that
     arrives after the session it was written for has moved on is
     refused `stale`; and a submit that was admitted, sent again after
     the session reopened, gets its original receipt.
   - **A submit or a steer may also name the policy revision** it was
     decided under (new in revision 21, from the rooms design). It is
     optional. If named and not current, the command is refused
     `stale`. A mode change does not move the session revision (section
     2); a sender whose decision to deliver depended on the mode names
     the policy revision so that a mode change in between is caught.
   - **Where a provider or a service gets what it must name.** From
     events, or from the current-state read (revision 21). A service reads the state events of the sessions it serves,
     and each carries the session revision, the turn and the instance
     (section 3.12). A provider reads no events; the process that holds
     a provider's credential holds the service credential of the same
     name, and reads as that service. For a session it does not serve,
     the kernel gives it nothing, by design. The owner's gateway, which
     reads every session, forwards that session's state to it: that is
     the route the owner chose on 2026-12-11 (section 13.1, D1), and it
     needs nothing from the kernel. Revision 21: an owner's grant of
     `deliver` or `restart` gives no read, so this is how a service
     learns what to name for every session it did not open (section 3.5). A caller that has neither
     cannot target that session.
     Revision 20's second commit let these two roles name nothing; an
     independent review showed the replay above, and it is withdrawn
     (section 13.13).
   - An approval answer names the **operation and the approval ID**, and
     an acknowledgement names the **operation**. Neither names a session
     revision. Row 11 says when an approval answer is stale.
   - **A revocation of the session's grant (`session.revoke`) names only
     the session and the store generation** (revision 23). Within its
     generation it is never `stale`, and it is decided by the session's
     state alone. A session has one grant, set when it opens, and nothing
     gives it back (section 1). So an old revocation can only end the
     grant it was written for, and naming a session revision would
     protect nothing. It would let a turn that starts or ends while the
     revocation is on its way get it refused, with the grant still
     working.
   - **A change of mode, or of the grant's named-tool overrides, names
     the policy revision it expects** (section 2), in place of the
     session revision (revision 23). It must name one, and it is `stale`
     when that is not the current one. Turns do not move the policy
     revision, so a busy session cannot outrun the change. A revocation
     needs no such check, but this command does, because it can loosen
     permissions as well as tighten them. Take "Auto" sent to a
     session already in Auto. It is `no_effect` and stores no receipt
     (step 7). The owner then sets Ask. If a delayed retry of the first
     command named nothing, it would put the session back in Auto. It
     names the policy revision from before Ask, so it is refused. **The
     limit that remains:** another change of the mode, the overrides or
     the grant in between, from another device for example, still makes
     the command `stale`. The sender reads the current policy revision
     and decides again.
   - **Histories a test must show for these two** (revision 23). A
     revocation written before a turn starts and one written before a
     turn ends are both admitted when they arrive after it. The same two
     hold for a change from Auto to Ask. The delayed "Auto" above is
     refused `stale`, and the session stays in Ask.
   - Every other command about a session names the **session revision**
     it expects (section 2), except `session.serve` (revision 21), which
     names none and is decided by the session's state alone.
   - The daemon-local rotation command (section 3.10) and `service.grant_all` and `service.revoke_all` (section 3.5) name only the store generation (revision 21).
   - **A restart that only stops may name the instance it ends**, in
     place of the session revision. It means "end instance n, whatever
     it is doing", and it is stale when n is not the session's newest
     instance. Turns starting and ending do not change the instance, so
     a busy session cannot outrun it. Nor can it be
     replayed onto later work: if it was answered `no_effect` because
     instance n had already gone, the same command sent again after the
     session has reopened names an instance that is no longer the
     newest, and is refused `stale`. That matters because a `no_effect`
     stores no receipt (step 7), so the duplicate check does not catch
     such a retry; the fence has to. A restart that sets anything for
     the next launch (a start kind, a seed, an account) decides what the
     session becomes, so it always names the session revision. A close
     names the session revision, as in revision 19.
   - **This fences one session, not the installation.** An
     application's "stop everything" is a batch of such restarts, one
     for each session, each with its own answer. It is best effort, and
     the application has to show which sessions it did not stop:

     | The session is | The restart | What the owner still has to do |
     |---|---|---|
     | `open` | Admitted. The running turn is cancelled, and the instance ends when the turn has, within the cancel deadline. | No further command |
     | `opening` | Refused `busy`. The launch goes on, and a waiting turn would start. | Cancel the waiting turn (row T4a) and restart once the session is `open`; or close it (row S3) |
     | `stopping`, `quiesced` | `no_effect`: it is stopping, or has stopped | No further command |
     | `unavailable` | Refused `unavailable`. Its processes may still be running. | Retry containment, or abandon (rows S7 and S11) |
     | Any, with the store at its bound | Refused `capacity`: a restart is paid for when it is admitted | Cancel the running turn, which always succeeds (trace F6), or revoke |

     "No further command" means only that: the owner has nothing more
     to send. It is not proof that the session's processes are gone. A
     session that was stopping can still end `unavailable` (row S6), and
     the application shows it stopped only when it sees
     `session.quiesced`.
     Nothing stops a new turn being submitted to a session between the
     batch and its answers. One installation-wide stop that fences new
     work as well would need a record, a receipt and a place in the
     reserve of its own, and a decision by the owner; it is not in this
     revision (section 13.12).
7. **State.** The command table in section 3.5 is applied to the
   session's state. Two answers come from it, and neither writes
   anything:
   - **No effect.** If the command would change nothing in the current
     state (a cancel with no running turn, a close of a closed session,
     a revocation of a grant already revoked or ended, a mode change to
     the mode in force, an acknowledgement of an operation that is not
     `outcome_unknown`), answer `no_effect`. The answer is computed from
     state and no receipt is stored. A retry gets `no_effect` again,
     unless what the command names has moved on since, in which case
     step 6 refuses it as `stale`. A revocation names nothing that moves
     while the session's store generation lasts, and a grant that has
     ended stays ended, so its retry gets `no_effect` again (revision 23).
   - **A refusal by state**, with the code the command table and the
     code table name: `busy`, `unavailable`, `closed`,
     `no_running_turn`, `steer_pending`, `not_unavailable`,
     `outcome_unknown`, `unsupported`, and for an open or a reopen
     `self_test`, `harness_not_admitted`, the four account and model
     codes, `markers` and `not_approved`. So a submit to a closed
     session is told `closed` and never `capacity`.
8. **Authority.** The grant it relies on is revoked or has expired:
   refuse with `revoked`. Three commands rely on a grant: a submit and a
   steer, on the session's own; and a provider's `session.open`, on the
   grant of the session whose operation it names. No other command does:
   a cancel, a close, a restart, a retry, an abandon, an approval answer,
   an acknowledgement, and a change of mode, overrides or budget are the
   owner's own acts, and are recorded on a session whose grant is revoked
   as the command table says.
9. **Limits and capacity.** A command over a limit of section 3.8 is
   refused with `limit`. An open or a reopen is refused with `budget` or
   `reservation` when row S1's or S8's guard fails for that reason. A
   command that creates work is refused with `capacity` if admitting it
   would break the storage reserve (section 3.10). Opening a
   session, submitting a turn, a steer, a policy
   change (a mode change, or a change to the grant's named-tool
   overrides), a restart, and a change to the daily cap or to a session's
   budget create work. Each
   is paid for from free space when it is admitted. None but a steer has
   a limit on how often, and none uses space set aside for work already
   admitted. So
   at the bound each is refused with `capacity`, while a cancel, a revoke
   and a close still succeed (trace F6): those, and abandon, acknowledge,
   approval answers and a retry of containment, create no work, because
   their records were
   reserved when the thing they act on was admitted. Revision 19 first
   limited policy changes and restarts to a configured number for each
   session; a chat that lives for weeks would have lost them for good.
   Revision 19 also listed a retry of containment here, as paid for from
   free space, while section 3.10 paid for it from the session's
   allowance. The allowance is the rule: a retry is limited in number
   (section 3.8), paid for when the session opens, and refused `limit`
   past that number, never `capacity`.
10. **Admit**, and write the receipt. The receipt is one record, in the
    same durable step as the command's own records, and it is what step 4
    returns for a duplicate. It is returned only once it is
    durable. A cancel, close or revoke is never reported as done before its
    record is, and a revoke not before the send gate is closed (section 3.9).
    If the write fails, the caller is told `storage_failed` (section 3.10).

Only an admitted command has a receipt. A refusal and a `no_effect` are
computed from state, write nothing and store nothing, so the same command
sent again is decided again.

The duplicate check comes before the capacity check on purpose: a retry of a
command already admitted gets its original receipt even when the store is
full. Step 7 is new in revision 18: without it, repeated control commands
with fresh IDs would each need a durable record, and no finite reserve could
pay for them.

Harness proposals are not commands and carry no command ID. They are
deduplicated by proposal key (section 2, row 1b).

**A grant is not a login.** Authentication (step 1) says who is calling. A
login lets a person issue grants, answer approvals and send commands. It is
not the grant. A session's grant has its own life: it ends by a revocation,
by its own expiry if it was issued with one, or when the session closes
or is abandoned, and by nothing else. So a revocation sent to a `closed`
or `abandoned` session has no effect and writes nothing; revision 19's
command table recorded one there, which section 3.10's list of what can
still be written about a finished session did not allow. A client's login expiring, or the client going away,
changes no session, turn or operation. If signing out should stop the
owner's agents, that is a revocation the application chooses to send, not a
side effect. Mitzo as it runs in December 2026 binds a running session to
the login that admitted it, and thirty chats stopped in two seconds when
one expired on 2026-12-09 [capability audit]. That
rule must not reach the kernel.

A command ID is unique within its **scope**: the session, for calls about a
session; the installation, for `session.open` and for grants. Version 1 never
deletes deduplication records, so an old ID can never be mistaken for a new
command. That is affordable because version 1 has one owner and refuses work
at capacity. Expiry is a retention question and is deferred with it. Section
3.10 says what the owner does when the store is full.

**Callers' credentials.** Revision 19 left provisioning unspecified.
Revision 20 states what must hold, and leaves the file formats and
command names to the build. The three roles are in section 2; they
replace contract section 4.3's list for version 1. The harness needs no
credential: its identity is the pipe the kernel created (section 4.2).

- **The kernel listens only on a local socket** inside its own data
  directory, which no session's profile can reach (section 4.6).
- **One credential for each configured caller name.** A connection
  authenticates as exactly one caller. One process may hold two
  credentials, a provider's and a service's, and opens a connection for
  each.
- **Made by the owner at the machine, never over the wire.** A credential
  is created, replaced and removed by a local command of the kernel's,
  run under the owner's operating-system account. No caller can create,
  read or change a credential, its own included. This is about the
  credentials callers sign in to the kernel with. A model account's API
  key is another matter: from revision 24 the owner can add one from any
  signed-in device (section 4.3).
- **Rotation** is adding the new credential and then removing the old
  one. A removal applies to the next connection, and a connection that
  authenticated with a removed credential is closed.
- **The owner's credential is not a login.** The application's gateway
  holds the owner-role credential. A phone or a browser signs in to the
  gateway, and never holds a kernel credential. So a device's login can
  expire with no effect on the kernel, which is the rule above.
- **What this protects, and what it does not.** It keeps the roles apart
  and keeps every session out. It does not protect against an
  unsandboxed process of the same user, which can read the credential
  files as it can read anything else of the owner's (section 4.2).

How a **model** credential reaches a session's relay is a separate
question, answered in section 4.3.

### 3.7 Unknown messages

The second review pointed out that an unknown message cannot be trusted to say
whether it is harmless. So the rule is by envelope, not by content:

- An unknown variant **inside an envelope the schema marks display-only** is
  dropped and counted.
- **Live text is outside this rule's reach** (revision 25; section 3.12.1).
  It is not a message any row reads. A piece of it that cannot be read is
  dropped and counted, and the session goes on.
- Anything else unknown or invalid is a protocol violation by its sender.
  What that means depends on the sender:
  - **A harness instance.** Row 26 applies to every native operation in
    flight and rows 10 and 29 to everything not yet sent. The turn ends
    as row T7 says, `failed` or, if it was already `cancelling`, with the
    reason of its cancel, and the session stops (row S4). One violation
    record, `adapter.protocol_violation`, is written for the instance.
    The same holds for a result that no allow explains and for a result
    that contradicts the instance's own earlier one (rows 20 and 20a and
    the notes in section 3.2).
  - **A provider.** Row 13 applies, with reason `provider_protocol`, to the
    operation the message was for, or to every operation dispatched on that
    connection if the message cannot be read well enough to tie it to
    one. A well-formed result that names no operation of this provider
    changes no operation (section 3.2, notes). In each case the
    connection is dropped. One violation record,
    `provider.protocol_violation`, is written for that provider in an
    epoch, however many connections it makes; later ones are counted in
    memory (section 3.10).
  - **The owner's client.** The command is refused (section 3.6, step 2).
    Nothing else changes.

A protocol error is not evidence that an effect failed, so no operation
becomes `failed` because of one.

The same care applies in the other direction. On 2.1.322 a line that is not
valid JSON on Claude Code's input ends the process [reported from
the codec fixtures]. The adapter writes only complete, valid lines, and an
instance that exits is handled by row S4 like any other.

### 3.8 Limits

Every queue has a size and every wait has a deadline. Version 1 sets, in
configuration with tested bounds: pending approvals per session, operations in
flight per session, steers per turn,
containment retries per session, query answers per operation, the interval
at which budget counts are written, subscriber
buffer size, the
provider deadline, the native deadline, the cancel deadline, the launch
deadline, the steer deadline, the time a relay waits for the kernel's
answer (section 4.3), content per turn, record and result sizes, total storage
(section 3.10), the number of re-enrolments in a launch (section 4.3), the longest an all-sessions grant may last (section 3.5), and, from revision 21, the number of names one session's
grants may hold (section 3.5; over it, the open or `session.serve` is
refused `limit` at step 9) and a relay profile's held-body caps (section
4.7.1), and, from revision 22, a profile's command and API-body caps
(section 4.7.2), the installation's cap on all held bodies and the R
operations per session per hour (section 4.7.2), each profile's
upstream deadline (section 4.7.5, rule 9), the renewal lead and the
renewal back-off intervals (section 4.7.4; renewal retries while the
session is open, so there is no retry count), and the shell timeout
`T_shell` and margin `M` a manifest sets for the R expiry (section
4.7.5), and, from revision 24, the size of one tool call (below), a
turn's tool limit (section 3.10) and the bytes in one page of events, in
one delivery and in a subscriber's buffer (section 3.12), and, from
revision 25, the relay's stop deadline (section 4.7.1), a turn's shown
limit and the store's shown floor (section 3.10), and the size of a live
piece, the size of a live notice and the time between two (section
3.12.1). Those about what is shown refuse nothing and cancel nothing. At
any other limit the kernel refuses new work for that session with
a stable error (row 1a, or section 3.6 step 9), or cancels the turn, which
then ends `limit`. Two limits are not configured: at most one steer of a
turn is pending at a time (row T9, `steer_pending`), and a provider is
asked about an operation only when it connects (section 3.2).

**The size of one tool call** (`LIM-call-size`; revision 24). A tool call
has a limit of its own, the **call limit**: 256 KiB, 262,144 bytes.

- **It is a setting.** Raising it needs no new revision of this note. It
  does need the bounds of everything that carries a call to be raised with
  it (the last bullet), and admission suite 4 to pass at the new size for
  each manifest.
- **What is measured.** The canonical operation, the tool's name and its
  arguments, in the encoding its digest is taken over, in bytes. So a
  reference model computes the same answer. Quotes, backslashes and line
  breaks take two bytes each in that encoding, so a file of 256 KiB does
  not quite fit: ordinary source text of about 240 KB does.
- **One limit for N and K.** A file's contents, a patch, a shell command
  and a Mitzo tool's arguments are held to the same number. Kind R keeps
  its own caps (sections 4.7.1 and 4.7.2). Its `op.proposed` holds the
  text the owner is shown, up to the API body cap, and has the same
  record size as a call's.
- **Over it** the call is denied `too_large` (row 1a): no operation, no
  approval, nothing recorded, counted. The answer gives the call's size
  and the limit in bytes. The turn goes on, and the model can write the
  file in parts. It is never cut to fit: a cut call is another call.
- **The rest of the record** keeps a control record's bound. A call that
  passes it, by an absurd tool-call ID for example, is `too_large` too.
- **A call that opens a session is smaller.** Its arguments are the
  child's configuration (section 3.5, rule 1), and they are written again
  in the child's `session.opening`, which stays a control record. So for a
  tool marked as opening a session, row 1 also denies `too_large` a call
  whose `session.opening`, with the backend's launch parameters at their
  largest, would pass a control record's bound. The owner is then never
  asked to approve a session that could not be opened.
- **It applies to a new call only.** Replay never applies it: a record
  that is whole is valid at any size, so lowering the limit later refuses
  nothing already recorded.
- **Everything that carries a call has to carry one at the limit**: a
  journal record, the harness's channel, a provider's invoke, an event to
  the owner. The kernel refuses to start with a call limit that its
  journal or one of its own channels cannot carry, the byte bounds of a
  page, a delivery and a subscriber's buffer included (section 3.12).

Until revision 24 there was no such limit in this note. The kernel as
built held `op.proposed` to a control record's 2,048 bytes, and denied a
call of more than about 1.6 KB of arguments `limit` [src, mitzo-core
`fee425b`].

**Approval expiry is a policy value** (`LIM-approval-expiry`). It is set by
the installation's configuration: a default, and optional values for named
tools, each keyed by a tool's exact name, native or Mitzo, in a manifest's
tool table (section 3.11).

- **Which value applies.** For an operation of kind N or K, row 9 uses the
  configured value for the operation's tool, or the default when that tool
  has none. A kind R operation (section 4.7.1) is a relay request, not a
  tool of the table: its expiry is the one its session's manifest sets for
  R approvals, below the shell tool's timeout with a stated margin, and no
  configured value changes it.
- **More than one manifest.** An installation can admit one manifest for
  each harness kind (section 4.6), and their tool names can differ. The
  configuration is installation-wide. A key must name a tool in at least
  one admitted manifest's table; a key no admitted manifest has is refused
  when the configuration is loaded. A value applies to a session only
  through its own manifest's table, so a key naming a tool its manifest
  lacks never applies to it.
- **The cap.** The kernel puts no limit of its own on any value, but the
  manifest does. When row 3 or 3a records an approval, its expiry is the
  chosen value capped at the hold the session's own manifest's admission
  showed to work. It also has to sit below any timer of the harness that
  covers a held request and cannot be set higher (section 4.6). The
  manifest carries only that hold, and the R expiry. The configured values
  are not part of it: changing one changes no manifest digest, and takes
  effect at the kernel's next start. (From revision 22 the manifest also
  carries, under its digest, the shell timeout `T_shell` and margin `M`,
  the profiles' caps and the npm environment: sections 4.6, 4.7.2, 4.7.5
  and 4.7.6. None of them is
  an approval expiry.)

Each `op.awaiting_approval` already records its expiry time, so the log
and the judge see which value applied. Revision 19 said the expiry could
be "as long as the session stays open", which no admission has shown.
The per-tool values are the owner's decision of 2026-12-17 (section
14.22); before it there was one configured value. An approval that does expire becomes `denied {expired}` (row 9),
and that operation stays listable with its canonical operation, so the
application can keep showing the owner what was asked. Approving it later
and letting a retry through is not in version 1 (decision V9). Mitzo's
cards expire after two minutes; cards that expired before the owner saw
them are one of the failures the capability audit traced [capability audit].

**The native deadline** (row 23) measures a tool that is running, not a wait
for the owner. Its clock does not run while any operation of the session is
`awaiting_approval`, and a sub-agent start has no native deadline: its own
tool calls have theirs. Revision 17 had neither rule, so an owner who stepped
away during a sub-agent's approval lost the turn and the session.

**Withdrawn in revision 17.** Revision 16 also listed "processes per session"
and said that a session at a limit "does not slow other sessions". A
review pointed out that no macOS mechanism was named. There is none without
root that this note can name: the per-user process limit counts every process
of the user, not one session's [the author's knowledge of that limit, not
run]. So a session can use up the user's process table and processor time
until it is stopped. Containment can end such a session (the fork-bomb row in
section 4.4.1). It cannot ration one. What does hold: the kernel's own queues
are per session, and one session filling its queues does not block another's.

### 3.9 One order per session, the send gate, and mode changes

- **Each session has one ordered log.** Every command (section 3.6) and every
  event from its harness instance, its providers and its clock (expiries and
  deadlines) is applied one at a time, in the order its durable record is
  appended. A row's trigger, guard, durable write and state change are one
  step. No other step for that session runs between a guard and its write.
- **Log order decides every race between steps, and both orders are legal.**
  A revoke appended before a dispatch makes the dispatch fail revalidation
  (row 5 or 7). A dispatch appended before the revoke is handled by the send
  gate.
- **The clock goes first.** Before the kernel applies a step for a
  session, it applies every deadline and expiry of that session that is
  already due on its clock, in time order, and, from revision 21, every
  due installation-level expiry as well: an all-sessions grant
  (section 3.5) that is due is recorded ended `expired` before a step
  for any session, and before any installation command. So a message is always judged
  against a state in which nothing due is still pending: an approval
  answer that arrives after the expiry time meets row 9's record and is
  stale (row 11), and a provider's result that arrives after its deadline
  meets row 13's record and reconciles it (row 18). "Before the
  deadline" and "not expired" in the rows mean exactly this. Revision 19
  did not say which came first when a timer was late.
- **The send gate decides what leaves.** External actions are not part of a
  step. Each is put on the session's outbound queue once its step's record is
  durable, and the queue is sent in order. An independent review of revision 17
  showed that without more, an invoke could be sent after a revoke had been
  acknowledged, although section 7.1 required a witness to reject exactly
  that. So:
  - **One queue for each destination.** The harness instance has one and
    each provider has one. Revision 18's first draft had a single queue,
    and a review showed what that costs: an invoke for a provider
    that is restarting blocked the allow for the next native tool and then
    the owner's interrupt behind it, and a cancel deadline stopped the
    session. A provider that is away now delays nothing but its own queue,
    and an invoke that cannot be handed over is cancelled as not sent (row
    29), not left to be sent after its outcome was called unknown.
  - **Handed over or taken back, never both.** The gate hands a queued
    action to its transport, or takes it back, as one choice. A step that
    removes an action's reason to be sent (row 29's causes) asks the gate
    for it within that step. If the gate still holds it, the action is
    taken back and never sent. If the gate has begun to hand it over, it
    counts as sent, and the row for a sent action applies. No durable
    record says "handed over": after a restart every dispatched operation
    is unknown (steps R3 and R4), which is the safe reading of both.
  - A revocation, a stop and fail-stop each **close the gate** as
    part of applying their step. Every action still queued is taken back,
    and its operation is cancelled as not sent (row 29).
  - A request to a provider to cancel (row 14) always follows the invoke it
    refers to, so a provider never hears "cancel" before "invoke". While
    the gate is open it is queued behind that invoke. When the gate closes,
    one such request is sent for each invoke that had already left, as the
    last thing the gate does. It starts no effect; it can only stop one.
    **Closing the gate never waits on a destination.** A provider that is
    connected and not reading would otherwise hold up a revocation's
    receipt and the stop behind it. A request to cancel that cannot be
    handed over at once is dropped and counted; row 14 calls it best
    effort. The gate is then reported closed, so nothing at all leaves
    after a revocation's receipt.
  - **A close does not close the gate by itself.** A close first cancels
    any turn, and the interrupt for that has to leave (rows 25 and T4). The
    gate closes when the session stops (row S4), after the cancelled turn
    has ended. Revision 18's first draft listed a close here, which made
    row 25 impossible.
  - **Closing the gate also stops the relay forwarding.** The relay is not
    in the gate's queues, so "the relay refuses new requests" is part of
    closing the gate, and it is done before the gate is reported closed.
  - **The launch handshake is not an action of the table.** The kernel's
    launch handshake with a new instance (row S2) happens before the gate opens
    (row S2) and does not go through it.
  - **Neither is `provider.query`.** It belongs to the provider's
    connection, not to any session's gate. It names operations that the
    provider was already sent and carries nothing else from a session, so
    it can start no effect. Rows 18 and 28 and step R4 need it for
    sessions that have stopped or closed, whose gates are closed for
    good. It is therefore the one thing a provider can receive about a
    session after that session's revocation was acknowledged, and the
    judge's send rule allows it (section 7.1).
  - **A revocation's receipt is returned only when the gate is closed.**
    Version 1 has one grant for each session (section 1), so that is one
    gate.
  - What had already left the gate is outside the kernel's control. It may
    finish at a provider, and is recorded or marked unknown.
  - **Nothing that has left the gate can be recalled.** That includes control
    requests to the harness. On 2.1.322, a permission-mode request that the
    host withdrew straight after sending it was still applied, and answered
    as a success [reported from the codec fixtures, mitzo-core
    pull request 11 at `3453c6c`]. So the kernel never treats its own
    withdrawal of a sent request as having undone it, and it never uses
    Claude Code's own permission mode to carry policy: the manifest fixes
    that mode, and the kernel's modes live in the kernel (section 3.11).
- Commands with installation scope (opening a session, grants) have their own
  order. A revocation is applied to each session in that session's order.

**Mode changes.** A mode change is a command like any other, and it produces a
new policy revision. It names the policy revision it expects, not the session
revision (revision 23; section 3.6, step 6), so a turn that starts or ends
does not make it stale.

| Change | When it is allowed | When it takes effect |
|---|---|---|
| Any change of mode | Any time | At the next step. All three modes use the same profile, so nothing is relaunched. Operations already `awaiting_approval` stay there, and an approval given later is revalidated under the new mode (rows 6 and 7); **from revision 22, except an R operation, which row W2b cancels at the change** (section 4.7.3). Operations already dispatched are not affected. |

Revision 18 had a second row: a change to or from Ask was allowed only
between turns and relaunched the session under another profile. Ask no
longer has a profile of its own (section 3.11), so that row and its rules
are deleted.

This is this note's choice, and decision V1 already lists mode change as open
to challenge. The smaller alternative is to refuse every mode change while a
turn is running.

### 3.10 Storage and failed writes

Revision 17 specified a reserve and a fail-stop rule. Both reviews found the
same two errors in it: a failed write was treated as an absent record, and
the reserve was a fixed sum that could not pay for an unbounded number of
records. This section is rewritten.

**Bounded records.** Every record has a maximum size. A result larger than the
result bound is stored cut to the bound, together with its full length, a
digest of the full content and `truncated: true`. For a Mitzo tool, the
harness receives the same cut content with a truncation notice, so what the
model saw is what the log holds. For a native tool, the kernel records the
adapter's report cut the same way; what Claude Code showed its own model is
Claude Code's affair. Unlike a result, a tool call is never cut: one
over the call limit is refused (revision 24; section 3.8). So its record,
`op.proposed`, is at most the call limit and a control record together.

**A turn has two limits** (revision 24; `LIM-content`, `LIM-tool-content`).
Past either the turn is cancelled and ends `limit`. The cause in
`turn.cancelling` says which it was, so the owner can tell a turn that ran
too many large tools from one whose model wrote too much.

| Limit | What counts against it | Cause | Set aside for the turn? |
|---|---|---|---|
| The **content limit**, as before | The input, steers, a seed, and what the harness streams: the model's output~~, usage~~ and compaction (revision 25: usage is shown-only, below) | `content_limit`, as before | Yes, all of it, when the turn is admitted |
| The **tool limit**, 16 MiB | Each tool call and each tool result, at the size its record is charged | `tool_limit`, new | No. Each call is paid for from free space and each result by its operation, as the table below says |

Until revision 24 calls and results counted against the content limit,
1 MiB as built. Four calls at the new limit would have ended a turn, and
so would about sixteen full results, without any large call at all. Their
records never drew on the space the content limit sets aside, so counting
them there protected nothing. The tool limit is there to stop a turn that runs
away.

**Shown-only content** (revision 25; `LIM-shown`, `STO-shown`) is what the
log keeps only so that the owner can read it back: the model's thinking,
the context in use, and what a sub-agent writes (section 3.12). It never
ends a turn, never blocks anything and never takes space that anything
else is owed:

- It does not count against the content limit or the tool limit. It has a
  limit of its own for each turn, the **shown limit**: 512 KiB.
- **It sets nothing aside.** Each record is paid for from free space when
  it is written, and is written only if three things hold: the turn stays
  within its shown limit; every allowance in the table below is still
  free, those already given and the further starts'; and at least a tenth
  of the store's bound is free after it, the **shown floor**.
- **Otherwise it is not written**, and the turn goes on. The kernel counts
  the pieces of thinking and of sub-agents' text it left out, and
  `turn.ended` carries the number as `not_kept`, so the application can say
  that some of it was not kept.
- It is written in the order the harness reported it, like all content. So
  what follows it waits for that one write, as it does behind the model's
  output today, and the shown limit bounds how much of it a turn can add.

**What happens to the call or the result that passes the tool limit.** A
turn passes it when its total becomes larger than the limit; a total
exactly at it does not. The record that passes it is written whole, and
row T4 follows at once, before the kernel does anything else for that
session:

- **A call.** Row 1 writes `op.proposed`. Then row T4 runs in place of
  rows 2 to 5: `turn.cancelling {tool_limit}`, with row 10's
  `op.cancelled {turn_cancelled}` for this call in the same durable write.
  The call is never decided, asked or dispatched, and it is answered deny.
  The kernel as built does this for the content limit [src].
- **A result.** The row that records it is carried out in full, a Mitzo
  tool's answer to the harness included (rows 12, 15 and 18). Then row T4
  runs. The operation keeps its result.
- **A crash between the two writes** leaves a proposal with no decision,
  or a recorded result. Steps R2 and R5 end them as they end any other.

A result that arrives when the turn is already `cancelling` is recorded and
cancels nothing again. A turn's limits are not carried over a restart,
because step R5 ends every turn.

**A call and its result are recorded once** (`CALL-one-copy`; revision
24). A harness's stream repeats each call and each result among the
model's output. The adapter passes neither on as content, and the kernel
writes no `turn.content` for either: `op.proposed` and the operation's
result are the only copies. Otherwise a repeated call would be a large
record that nothing in the table below pays for, and a call denied
`too_large` or `capacity` would be in the log after all. Section 3.12
named calls and results among the kinds of `turn.content` until revision
24; the kernel as built never wrote them there [src].

**The log's space is set aside in advance.** When the store is created or
the bound is raised, the kernel asks the file system to allocate the log's
blocks up to the bound and writes them once. Extending a file is not enough:
on APFS that allocates nothing. Even allocated blocks can need new space
when written if a local snapshot shares them [a reviewer's knowledge
of APFS; not run]. So this makes the reserve much more than bookkeeping,
and it is still not a guarantee. What protects safety when the space is
not there is fail-stop, in the next subsection; what weakens is trace F6's
promise that a cancel, a revoke and a close always succeed.

**The reserve is a formula, not a fixed sum.** Every record the kernel can
ever write belongs to exactly one of these, and each is paid for when the
thing it belongs to is admitted:

| Paid for when this is admitted | Records it covers, each at its maximum size |
|---|---|
| An operation (row 1). The proposal itself, `op.proposed`, is paid from free space at its real size when it is admitted (revision 24 states it; built so) | Its decision; one approval answer; its dispatch; its cancellation; its terminal result at the result bound; its unknown-outcome record; the configured number of query answers; one reconciliation; one acknowledgement; one hold release |
| A turn (row T1) | Its waiting record, if it waits for a launch; its start; its cancelling; its end; its content, up to the content limit; one budget refusal and one upstream refusal for each reason (section 4.3) |
| A steer (row T9) | Its records (accepted; written or not delivered; taken, became a turn or discarded); and the start and end of the turn it may become. When it becomes a turn (row T10), the rest of a turn's allowance is paid for then: its cancelling record, its content, and its budget and upstream refusals. If that cannot be paid for, the instance is ended instead. So a turn that began as a steer can always be cancelled, like any other. A stop for a left-over steer is paid for by the launch. |
| A launch (rows S1 and S8) | Opening and open; stopping; quiesced or unavailable; marker removal; the containment journal's five records; from revision 21, one `relay.credential_issued` for each profile the relay serves (section 4.3); one protocol-violation record for the instance; one budget refusal and one upstream refusal for each reason, for relay requests made outside a turn (section 4.3) |
| A policy change, a restart, or a change to the daily cap or to a session's budget | Its records. Paid for when the command is admitted, like a turn. |
| An all-sessions grant (revision 21; section 3.5) | Its `service.grant_all_started`, its receipt, and its one `service.grant_all_ended`, whatever the cause (`expired`, including at recovery; `revoked`; `replaced`). Paid for when the grant is admitted. A `service.revoke_all` writes only its receipt and the grant's end, already paid; its receipt is paid when it is admitted, and it is refused `capacity` if that cannot be. A replacement pays for the new grant and ends the old with the end it already paid for. |
| A budget count (section 4.3) | Its one record and, for the first of an accounting day, the record of that day. Paid for when it is due; if it cannot be, the relay's request is refused (row B2). |
| A session (row S1) | Its close request and its close, or its abandonment and then the one record of its markers' removal after a reboot (step R1); one revocation; the configured number of containment retries, three records each |
| A provider, once for each kernel start | One protocol-violation record, for that provider's name in that epoch, however many connections it makes. A provider that reconnects in a loop does not use up the reserve. |
| A kernel start | One epoch; the self-test's result, which also names any quarantined port that could not be bound again (section 3.5); the resumed budget count of the day and of each session that is neither `closed` nor `abandoned` (section 4.3); for each session that is neither `closed` nor `abandoned`, the records of one recovery pass (steps R1 to R5a). An abandoned session costs a start nothing: the one record it is still owed is its own. |
| The store, when it is created | One record for each storage threshold it will report |

**A command's receipt is one more record.** Every admitted command writes
one receipt record in its durable step (section 3.6, step 10). Wherever
the table above lists a record that a command writes, the allowance also
holds that command's receipt, at the receipt's maximum size: an
operation's approval answer and its acknowledgement; a turn's submit and
its cancel; a steer; a session's open, its close, its revocation, its
abandonment and each containment retry; and each policy, restart, cap or
budget command. Revision 19's table did not count receipts. It also left
out an operation's unknown-outcome record, which is now in its row.

**A larger call sets nothing more aside** (`STO-call`; revision 24).
Row 1 admits a call only if, after its own record is written at its real
size, every allowance in the table is still free: those already given,
this operation's, and the further starts'. No allowance contains the call
limit, because no later record repeats the arguments: the decision, the
dispatch, the cancellation, the result and the hold release name the
operation, row 3a's record names the earlier operations it shows by their
IDs, as many as fit a control record, with a count of the rest, and a
`session.opening` is a control record whatever call asked for it (section
3.8). So what is set aside for a session, a launch, a turn, a steer
or an operation is the same whatever the call limit is, and a cancel, a
revoke and a close are paid for exactly as before (traces F6 and F8).

The kernel keeps paid-for space for a configured number of further starts.
A record is either paid for in advance, by the thing it belongs to, or
paid for from free space when its command is admitted, as a turn and a
change to the daily cap are; a command that cannot be paid for is refused
with `capacity`. From revision 25 there is a third kind, shown-only
content, which is paid for from free space or not written at all. Records that repeat without limit and without payment do
not exist: a command that changes
nothing writes nothing (section 3.6, step 7), a sender's violations are
written once for each harness instance, and once for each provider in an
epoch, and counted in memory after that, and retries, steers and query
answers are each limited (section 3.8). Policy changes, restarts and cap
changes are not limited: each is paid for when it is admitted. Revision 18 said "once
for each connection" in rows 20 and section 3.7 and "once for each kernel
start" here; an independent review caught the difference, and a provider that
reconnected in a loop could have written without limit. The formula and its constants are part of the configuration
schema, so the reference model computes the same answer the kernel does. A
kernel that answered `capacity` when the formula says there is room fails a
scenario.

**A reservation is given back when its owner can write no more.** An
operation's unused reservation is released when it reaches a terminal
state. A hold release is charged to the new operation whose dispatch
writes it, not to the earlier one. A turn's is released when it ends, and a launch's when its
markers are recorded removed or its session is abandoned. A session's is
released when it is closed. An abandoned session keeps space for exactly
one record, the removal of its markers after a reboot, and releases the
rest; from then on it is not counted in any start's recovery pass.
Without this rule every finished operation would hold a dozen
maximum-size records for ever, and the formula could not be the oracle
described above.

**Everything that can still be written about a finished thing.** This is
the whole list. A kernel that writes any other record about something
finished fails a scenario.

| Finished thing | What can still be written | Who pays | How often |
|---|---|---|---|
| An operation that is `completed`, `failed`, `interrupted`, `denied` or `cancelled` | A violation record, if something contradicts it (rows 20 and 20a) | The harness instance's launch, or the provider's share of the kernel start | Once for an instance; once for a provider in an epoch |
| An operation that is `unknown_acknowledged` | Nothing (row 27) | — | — |
| A turn that has ended | Nothing | — | — |
| A launch recorded quiesced | The removal of its markers (rows S5 and S8, step R1) | The launch | Once |
| A `closed` session | Nothing for the session. Its operations still at a provider end by rows 12, 13, 18 and 19. | Each operation | As for any operation |
| An `abandoned` session | The removal of its markers after a reboot (step R1). Its operations as for a closed session. | The session, which kept the space | Once |

**A durable step is one unit on disk.** Several rows write more than one
record "in one durable step" (rows 6, 24, 26, T4 and S4). All the records
of a step are written as one framed unit with one checksum. A tear
discards the whole step, never part of it. So each fault below still has
two outcomes, the step present or the step absent, however many records
the step holds.

**Usage and compaction are content.** They are reported by the harness in
any number, so they are not durable records of their own: they are carried
as content (section 3.12). Compaction counts against the turn's content
limit, as does a `fresh` start's seed. Usage did too until revision 25,
and is now shown-only content. A restart's request is paid for when it is
admitted, and the stop that follows is paid for by the launch.

**The containment journal is part of this log.** The kernel implements the
containment crate's journal on its own log [src, the crate's `journal.rs`].
So a launch record that fails to write is a failed durable write like any
other: the crate refuses the launch, and the kernel then goes fail-stop as
below.

**When even that is used up.** If a start cannot pay for its own recovery
pass, the kernel ends every session's processes without recording
anything, as below, admits nothing, and says why. The way out is to raise
the bound. The bound is the length of the log file and is read from
configuration at start: before the kernel reads the log, it grows the file
to the configured bound and writes the new blocks. That needs no record
in the full log, so the start that follows has room [src: the journal
crate's `Journal::extend`, mitzo-core `d5de85f`; read for this revision,
not run]. If the disk itself has no room, nothing the kernel can write
will help, and the owner has to free some.

Revision 18 had a "forced rotation" here: a new generation started from
one record for each open session and each unfinished operation. An independent
review showed that those records could not carry what recovery needs.
**It is withdrawn**, because it did nothing that raising the bound does
not do. A kernel that exits fail-stop must not be restarted in a tight
loop by its service manager, or a fault that repeats will use up the
paid-for starts in seconds.

**The relay's files are not in the log.** A relay's access log is a bounded
file of its own. It is written after each request, on a best-effort basis,
and is not flushed; it is a diagnostic, not a record anything is decided
from.

**A durable write that fails.** A write or its flush can fail in four ways,
and the kernel cannot tell them apart at the time:

| What happened | What is on disk |
|---|---|
| It failed before anything was written | Nothing |
| It was torn | Part of the record |
| It was written, and the flush reported an error | The whole record |
| It was written and flushed, and the acknowledgement was lost | The whole record |

So a failed write does **not** mean the record is absent. The rule has two
halves.

*At the time:*

1. An in-memory latch is set, and cannot be unset. From then on the kernel
   admits and dispatches nothing, for any session.
2. Every session's send gate is closed. Actions that earlier, successful
   steps had queued are dropped with the rest. The failed row's own action is
   never queued.
3. The caller of the failed row is told `storage_failed`, never success.
4. The kernel ends every session's processes by containment and shuts every
   relay. None of that needs the log: membership is decided by marker files
   that already exist, and a kill is not a record.
5. It tells connected clients `kernel.failing {reason: storage}`, from
   memory. It records nothing, so this is a notice on the connection and
   not an event: it has no cursor, and `unavailable {storage}` is never a
   recorded state. A client that receives it reads from its cursor after
   the kernel has started again.
6. It exits with a failure status.

*At the next start:* recovery reads the log and follows whatever valid
records are there (section 3.3). A torn tail is discarded. A whole record
that the failed write left behind is a record like any other. What the caller
was told plays no part.

If the epoch write in step R0 fails, the kernel carries out points 4 to 6
without ever admitting work. The next start takes a higher epoch whether or
not the failed one reached the disk.

**Expected traces.** "Witness" means the judge's own observation (section
7.1). Each fault has two legal outcomes, because the record may or may not
have survived. Revision 17 listed one.

| # | Fault injected | The client is told | The witness sees | The log after restart: record absent | The log after restart: record present |
|---|---|---|---|---|---|
| F1 | The write of `op.dispatching` fails | `storage_failed` | No invoke and no allow, ever. The session's processes are ended. | The operation becomes `denied {kernel_restart}` | The operation is `dispatching`, so it becomes `outcome_unknown {kernel_restart}`. Nothing was sent, but the log cannot show that. |
| F2 | The write of `op.completed` fails after the provider returned | `storage_failed`; the harness gets no result | Exactly one invoke | `outcome_unknown {kernel_restart, external}`; row 18 can reconcile it from `provider.query` | `completed` |
| F3 | The write of `turn.cancelling` fails | `storage_failed`, not "cancelled" | No interrupt is sent. The session's processes are ended. | The turn ends `kernel_restart`; its operations follow steps R2 to R4 | The same: the turn was `cancelling`, which step R5 also ends as `kernel_restart` |
| F4 | The write of `session.quiesced` fails after a clean scan | `kernel.failing {storage}`, the notice of point 5. Revision 19 had `unavailable {storage}` here, which is never a recorded state. | No process of the session is left | Step R1 scans again and records quiescence | The session is `quiesced`; step R1 removes its markers |
| F5 | The epoch write fails at start | Nothing is admitted. The start fails with `storage_failed`. | Every process of earlier sessions is ended | The next start takes the next epoch | The next start takes a higher one |
| F6 | The store is at its bound; then a cancel, a revoke and a close arrive | Each succeeds | The send gate closes before the revoke's receipt; the session's processes are ended | All three records are present. This holds because those records were paid for (the table above) and the space exists. It does not hold if the device itself fails; then F1 to F5 apply. | — |
| F7 | The store is at its bound; then a new proposal arrives | Deny, reason `capacity` (row 1a) | No effect | No operation record | — |
| F8 (revision 24) | The store has room for a small call, whose canonical operation is 512 bytes, and not for a large one, exactly at the call limit. The large one arrives. Then small ones arrive one at a time, each ended before the next, so that no limit of section 3.8 is reached, until one is denied. Then a cancel, a revoke and a close | The large one: deny, `capacity`. The small ones are admitted until one is denied `capacity`. The cancel, the revoke and the close each succeed | No effect from a denied call | No record of a denied call; the records of the admitted ones and all three of the owner's | — |
| F9 (revision 25) | The store has room for one more small call and nothing else, and a turn is running. The harness streams 64 MiB of text and thinking as fast as it can, in pieces it never finishes, with live views open, one of them never read. In the middle of it a call that needs an approval arrives and is answered, and then, with the store at its bound, a cancel, a revoke and a close arrive | The approval is asked, and each command succeeds. `turn.ended` carries `not_kept` if a finished thought came | The gate closes before the revoke's receipt; the session's processes are ended | All the records the turn, the operation and the session had paid for. No shown-only record, and nothing of the live text except one half-written text marked `cut`, if the harness gives it, within the content limit. The unread view's connection is closed and nothing else is affected | — |

A `capacity` deny can therefore depend on a call's size: a small call can
still be admitted after a large one was refused. That is correct, and the
formula says which. **A second check tests `STO-call` directly:** the same
history run under two call limits, with calls that fit both, leaves the
same space set aside at every step.

**A check of the live view** (revision 25). The same history, run once with
no live view and once with several, writes the same log, byte for byte
apart from times.

**A large call and a crash** (revision 24). Nothing in section 3.3
changes. A call whose record was torn is discarded whole: no operation
exists, and nobody was answered, because the answer follows the durable
write. A call whose record survived is denied, or its outcome is unknown,
by steps R2 to R4, whatever its size.

**When the store is full for good.** Version 1 deletes nothing, so the store
only grows. The owner raises the bound when the store is full, and can
rotate the log when it has grown long. Neither deletes anything:

- Raise the configured bound, while the disk allows.
- **Rotate.** Start a new generation of the log. A rotation is for a log
  that has grown too long to read at every start. It is never needed to
  get out of a full store; raising the bound does that.

**When a rotation is allowed.** Only when every session is `closed` or
`abandoned` **and every operation is terminal**: nothing `dispatching` at a
provider, and nothing `outcome_unknown` that the owner has not
acknowledged. From revision 21 (R40), also only when no `closed`
session's markers are still not recorded removed: the closed list
carries only abandoned sessions, so such a session would lose the
clean-up it is owed. And only when no all-sessions grant is live
(section 3.5): the carried list does not carry one, so a rotation would
drop it.

**The command** (revision 21, R39). In version 1 a rotation is a
**daemon-local admin command**, `mitzo-kerneld store rotate`, run at the
Mac like credential enrolment; it is not on the client wire, and the
client schema has no such command (a decision of the seat that coordinates
the builders; a wire command is a later, additive schema change). It
names the generation it rotates. It is
refused `busy` when a rotation is not allowed, and `stale` when the
generation it names is not current. It has no stored receipt, because
the old generation is not written during a rotation and the new one
does not record commands from the old: a caller that lost the answer
reads the installation state, and a retry of a rotation that happened
names the old generation and is told `stale`.

**A limit to know.** A rotation needs every session closed. With chats that
stay open for weeks the log is never rotated, and every kernel start reads
all of it. How long that takes has not been measured (section 9).

**The handoff is one rename.** Generations are files side by side in the
one data directory, under the kernel's one lock (step R0). The kernel
flushes the current generation, writes the new one under a temporary name
with the carried records below, flushes it, and renames it. The rename,
made durable, is the commit [src: the journal crate's `Store::rotate`,
mitzo-core `d5de85f`; read, not run]. Before the rename the old
generation is the only authority, and a temporary file found at the next
start is thrown away. After it the new generation is the only authority,
and the old one is never written again. The old generation is not written
during a rotation either, so a rotation works when the store is at its
bound. At no moment are there two authorities.

**What is carried into the new generation.** A closed list, written as its
first records:

| Carried | Why |
|---|---|
| The digest of the old generation's last record. It is the new generation's first record, `store.rotated {generation, previous_digest}`, and an installation event (section 3.12). | A reader can show the chain is whole. Sequence numbers continue, so cursors stay ordered. A cursor at the old generation's last record is still accepted; an earlier one is refused `history_rotated` (section 3.12; revision 21). |
| Each `abandoned` session whose markers are not recorded removed: its ID, marker directory, boot identity and relay port | Step R1 still owes the removal after a reboot, and its port stays quarantined until then (section 3.5) |
| The epoch in force | Step R0 takes an epoch higher than any in the log, and the earlier epochs' records are in the old generation. Without this an epoch could be used twice. |
| The installation's ID (revision 25) | It is the same installation after a rotation (section 3.12.2). |
| The daily cap in force, if the owner has set one; the accounting day; and the requests charged to that day (section 4.3) | The cap is set by a command, so its record is in the old generation. Without this a rotation would remove the cap and start the day's count again. |
| The next session ID (revision 21, R41) | Clients, the containment journal and marker directories know sessions by ID. Without it a new generation would hand out an old session's ID. Operation IDs name their generation, and turn and steer identifiers are random (section 2), so no other counter needs carrying. |

The carried items are written as three record kinds (R42):
`store.carried_epoch {epoch, next_session_id}`, with the installation's
ID from revision 25,
`store.carried_abandoned {session, marker directory, boot identity,
relay port}`, one for each such session, and `store.carried_budget
{cap, day, count}`. They follow `store.rotated` in the same durable
step and are not client events (section 3.12).

**Two histories a test must show.** The owner sets a cap, the log rotates
and the kernel restarts: the cap is still in force and the day's count is
not started again. It resumes from the carried count, and step R1 adds
its allowance as at any restart (revision 21, R43; revision 20 said
"unchanged", which read as no allowance added). And the first start
after a rotation takes an epoch higher than the one the rotation
happened in.

**What is not carried, and why that is safe.**

- *Command deduplication.* Every command names the generation it is for,
  and one for an older generation is refused as `stale` (section 3.6). So
  an old command ID cannot be replayed, and a caller retrying across a
  rotation is told to read the state again.
- *Grants and recovery holds.* Every session is closed or
  abandoned, so none is live.
- *Lineage.* `opened_for` names an operation in flight, and none is.
- *Everything else* stays in the old generation, which is kept, read-only,
  for playback. In version 1 no client reads it (section 3.12,
  `history_rotated`; E3).

**A message about an operation that was not carried**, such as a repeat of
a result from before the rotation, is dropped and counted. It is not a
violation: the operation is finished and its record is in the old
generation. An operation's ID names its generation, so the kernel can
tell.

An independent review of revision 17 showed that without the terminal condition a
rotation would strand an operation. The review of revision 18 showed that
an acknowledged unknown operation was still stranded, that the day's
count was lost, and that no handoff was specified. Since then an
acknowledged outcome has been made final (row 27), so none needs carrying.

How long a store lasts in daily use has not been measured (section 9).

### 3.11 The version 1 policy

Rows 2 to 5 turn on "policy says". For version 1 it is this table, by mode and
class. The launch manifest gives each tool its class (section 4.6).

| Class of operation | Ask | Agent | Auto |
|---|---|---|---|
| N, read-only (read) | allow | allow | allow |
| N, file edit inside the session's write roots | ask | allow | allow |
| N, file edit outside the session's write roots | deny | deny | deny |
| N, shell | ask | ask | allow |
| N, start of a sub-agent | allow | allow | allow |
| K, read-only | allow | allow | allow |
| K, effectful | ask | ask | allow |
| K, effectful, marked "always asks" | ask | ask | ask |
| R, a push that creates or updates branches, `R-push` (revision 22; section 4.7.2) | ask | ask | allow |
| R, a push that deletes a branch, `R-push-delete` (always asks) | ask | ask | ask |
| R, a push that creates, moves or deletes a tag, `R-push-tag` (always asks; decision V20) | ask | ask | ask |
| R, opening a pull request, `R-pr-open` (the owner's rooms decision, 2026-12-22) | ask | ask | allow |
| R, a pull-request conversation or metadata write, `R-pr-write` | ask | ask | allow |
| R, a review that comments or requests changes, `R-pr-review` | ask | ask | allow |
| R, a pull-request write or review on a pull request the agent principal did not open, `R-pr-other` (always asks) | ask | ask | ask |

Three decisions by the owner on 2026-12-10 shaped this table (section 12):

- **Ask asks.** In Ask, anything with an effect asks the owner first.
  Nothing is refused for being an effect. Ask differs from Agent in one
  row: it asks before a file edit inside the workspace.
- **One sandbox profile for all three modes.** An edit the owner approves
  in Ask has to be able to write, so Ask cannot run under a read-only
  profile. Revision 18 gave Ask its own profile, and a change to or from
  Ask needed a relaunch between turns. Both are gone. What that gives up
  is stated in section 4: in Ask, as in Agent, the promise covers what
  Claude Code reports.
- **Two classes of Mitzo tool, and one mark** (decision V13). A Mitzo tool
  is read-only or effectful. The manifest's tool table has one more
  column, **always asks**. A tool marked there asks the owner in every
  mode, and no override can name it. A tool that opens a session is
  always marked (section 3.5). Other marks are set when the tool list is
  written, and the owner's standing rule decides them: a tool that writes
  to an outside system (sending a message, writing to Jira, publishing)
  is marked. Revision 18 called this the "highest tier"; a third tier
  that was under discussion was not adopted.

- **An edit is inside only if every path it names is** (`POL-N-edit-paths`;
  revision 32). The
  manifest says where a call of that tool holds its paths (section 4.6): one
  path, or a list with one entry for each file. Every path is compared by its
  text, by the one rule there was for a single path: a path that is not
  absolute, or that has an empty, `.` or `..` part, is outside, and symlinks
  are not resolved. Then:
  - a file that is moved has two paths, where it was and where it goes, and
    both count. A file that is deleted counts like any other;
  - the edit is **outside**, and so is denied in every mode, if one path is
    outside or is not a string, if a path that must be there is missing, if the
    argument is missing or is not a list, if an entry is not of the form the
    manifest gives, or if the list is empty;
  - the call is decided as one. It is never allowed in part, and one approval
    or one denial answers all of it.

  For a tool whose entry names one path, this is the rule as it was.
- A tool the manifest does not classify is refused (row 1a).
- A sub-agent's own tool calls are operations of the same session and are
  decided by this table.
- In every mode a recovery rule can turn an allow into an ask (row 3a).
  Nothing turns a deny into anything else.
- **Named-tool overrides** (decision V10). A session's grant can carry a
  list of named Mitzo tools. Policy checks the list before the table: a
  call to a tool on it is allowed, in every mode. A recovery rule can still
  turn that allow into an ask. The limits:
  - **Allow-only.** An override allows the tool it names. It never denies
    anything and never allows anything else.
  - **Named Mitzo tools only**, by exact name from the manifest's table.
    Never shell and never any other native tool.
  - **Never a tool marked "always asks".** A tool that opens a session is
    one of them (section 3.5), and naming it here would be delegation by
    the back door. Revision 18 added this limit on its own; the owner
    confirmed it on 2026-12-10.
  - **Set when the session opens, and changed only by an owner command**,
    which makes a new policy revision and, from revision 23, names the
    one it expects (section 3.6, step 6). A change is allowed at any time and
    is in force at the next step, like a change between Agent and Auto. An
    approval already pending is revalidated under the new policy (rows 6
    and 7). From revision 22, a pending R approval is
    cancelled at the change instead (row W2b, section 4.7.3).
  - **In the launch record.** `session.opening` lists the overrides, and
    each change is a record, so the log and the judge both see them.
  This is the one mechanism for standing approvals in version 1. Mitzo's
  "allow for this task" maps onto it for Mitzo tools, and a contained
  reviewer can hand back its result through a named tool without a card.
- **The class of every tool and the marks on Mitzo tools (always asks;
  opens a session) are one versioned table**, part of the launch manifest
  and covered by its digest.
  The kernel and the judge read the same table. Revision 17 left the tiers to
  "provider configuration"; an independent review pointed out that the judge cannot
  model a choice made somewhere else later.
- **Search is a Mitzo tool** (decision V8, decided). Claude Code's default
  tool list has no search tool on 2.1.272 or on 2.1.322 [experiment 2; a
  review of revision 18]. The model searches with shell `grep`, which
  asks in Ask and in Agent, and the kernel does not parse
  commands. So version 1 has a read-only Mitzo search tool, class "K,
  read-only": allowed in every mode, limited to the session's read roots.
- Relay effects are the R lines of the table: revision 21 had two (an R effect, and one marked always asks); revision 22 replaces them with seven classes (section 4.7.2). Merge, ruleset, secret and approving-review routes, and every write not in the grammars, are not in the table: the relay refuses them in every mode with no operation (`GRAM-refused`). Relay reads are not operations and are not in it (section 4.7).

The Agent and Auto columns follow contract 7.6. The Ask column is the owner's
decision of 2026-12-10 and replaces contract 7.6's read-only Ask. The
table was reviewed twice as part of revision 17, changed in revision 18,
and changed again in revision 19.

### 3.12 Events, clients, and what needs the owner

New in revision 18, from the capability audit and the agent-hub research,
by the owner's decision of 2026-12-10. Revision 17
named a "subscriber buffer size" and nothing else. Without an event
interface the Mitzo server would have to poll the kernel, and every feature
would wire its own wake path, as in Mitzo now.

**Reading and subscribing.** Both are in version 1.

- `event.read` returns the events of a session, or of the installation,
  after a cursor the caller supplies. The log is ordered, so a cursor is all
  a client needs: it says where it is, and gets what follows.
- `event.subscribe` delivers the same events as they are appended, from a
  cursor.
- **Pages and buffers are bounded in bytes too** (revision 24). A page of
  `event.read`, one delivery and a subscriber's buffer each have a
  configured number of events and a configured number of bytes, whichever
  comes first. An event is never split or cut to fit. So **each of the
  three byte bounds has to hold the largest event there can be**: an
  `op.proposed` with a call at the call limit, or a tool result at the
  result bound, whichever is larger, in the encoding the client receives.
  The kernel checks this when it starts and refuses to start with a
  smaller bound (section 3.8), because an event larger than a subscriber's
  buffer would drop it `lagged` at every resume. A page that ends early is
  not the end: `next` says where to go on, as it already does.
- **A subscriber never slows the kernel.** Each has a bounded buffer. One
  that falls behind is dropped, and reads from its cursor when it returns.
  Nothing is lost, because the log is the source and the buffer is not,
  unless a rotation has happened since its cursor: then the resume is
  refused `history_rotated`, and the client reads current state (below)
  before it subscribes again (revision 21).
- An event is delivered only after its record is durable.
  Live text (revision 25) is not an event and is the one thing a client
  sees earlier (section 3.12.1).
- **The cursor** is one token for the installation's log order. It is
  valid across sessions and kernel restarts. Across a rotation
  (revision 21): sequence numbers continue (section 3.10), and a cursor
  is accepted if it is at or after **the old generation's last record**,
  which is the position just before `store.rotated`; reading after it
  returns `store.rotated` first. So a client that was caught up when the
  rotation happened misses nothing. A cursor before that position is
  refused `history_rotated {first_cursor}`, where `first_cursor` is that
  position (E3, decided). A read from `start` begins at the current
  generation's `store.rotated`. A read can also start at `head`. Version
  1 reads forwards only, after a cursor.
- **A filter** can name one session, and a list of the groups below.
- **Every event carries** its cursor, the `epoch` of the kernel that wrote
  it, and `at`, the kernel's clock when the step was written, which is
  information only: order is the cursor's. An event about a session also
  carries the session and its `session_revision` after the step, which is
  the session revision a later command names. **The policy revision**,
  which a change of mode or overrides must name (revision 23; section
  3.6, step 6), is on the two events that record such a change:
  `session.mode_changed` and `session.overrides_changed` each carry the
  new one. A mode change's receipt does not repeat it; the event of its
  step has it. A revocation or a grant's expiry makes a new policy
  revision too, and `grant.revoked` does not carry it, so a caller that
  means to change the mode after one reads the session's state first.
  So does a caller that has seen neither event for the session: the
  state read gives the policy revision with the mode it belongs to.
  Every event of a step that a
  command caused carries that command's ID, as `command_id`: a step has
  one trigger (section 3.9), so when the trigger is a command, all of
  the step's records are that command's. An approval's step, for
  example, tags both `op.dispatching` and the hold release it writes. So a caller that lost the kernel's
  answer can learn from the events whether its command was admitted,
  without sending it again: sending it again would admit it if the first
  try never arrived.
- **Current state** is not part of the event interface. Reading a
  session's or the installation's current state, with the cursor it is as
  of, belongs to the client commands. There is no state at an arbitrary
  past cursor. Revision 21 specifies them (section 14.6). Each answer is
  computed from the kernel's state at one position of the log and names
  that position as its cursor, so a reader subscribes from it and misses
  nothing. A read writes nothing and has no receipt. The read rules are
  those of events: a service gets only sessions it reads, without
  content, and a provider gets nothing.
  - **Sessions.** `session.state {session}` and `sessions.list {filter}`:
    for each session, its state (with the reason, if `unavailable`),
    session revision, newest instance, the current turn's ID and state
    if there is one, whether a steer is pending, the policy revision
    and mode, the budget and what it has spent, which names hold
    `deliver` and which hold `restart` there, from revision 25, to the
    owner only, the context in use (below), the pending launch configuration (a pending seed is content,
    so a service sees only whether there is one and who set it), from
    revision 28 what its newest instance runs on (`RUN-state`, section 3.5), and
    whether any operation is `outcome_unknown` or `awaiting_approval`.
  - **Installation** (owner only): from revision 25 the installation's ID
    (section 3.12.2); the store generation, the epoch,
    whether the self-test passed in this epoch, the daily cap and the
    day's count, the storage reserve's free space, and each live
    all-sessions grant with its powers and expiry.
  Two more reads of that kind are required by the accounts design,
  owner only:
  - **Accounts.** For each enrolled credential: its label, kind, state
    (`usable`, `expired`, `refused`, `not_enrolled`) with a reason from
    row B3's list, its expiry if it has one, and whether it renews
    itself (never, in version 1); from revision 24, when it was added and
    whether at the Mac or from a client (section 4.3); from revision
    26, the credential's ID, and the time and way are those of the
    credential that is there now. From revision 34, for the two gateway
    kinds, the account's address (`ENROL-address`, section 4.3). Never the
    secret. **From revision 27**
    every account the custodian has a file for is in the list, whatever
    is in the file. Two more states, `unreadable` and `unknown`, are for
    one it cannot use, each with a reason of its own list; section 4.3
    (`ENROL-unreadable`) says what is then left out. From revision 28 the
    account's own list of models is given too (`ACCOUNT-models`, section
    3.5), so that an application offers only what the account allows.
  - **Admitted manifests.** For each: the harness kind, the
    capabilities, and the credential kinds it may be opened with, each
    with its models; from revision 28, for each of those models, the levels
    it offers, from the lowest to the highest, and which is the default. An
    empty list means that it offers none. An application takes the levels it
    shows from here and has no list of its own.
- **Refusals of a read or a subscribe**, a closed list: `invalid`;
  `forbidden`; `unknown_session`, to the owner only; `cursor_ahead`, for
  a cursor past the head, which is therefore not from this log; `limit`,
  for too many subscriptions; and `read_failed`, when the kernel cannot
  read its log. Revision 21 adds `history_rotated {first_cursor}`: the
  cursor is before the old generation's last record, and `first_cursor`
  is that record's position, just before `store.rotated`, from which a
  read resumes (the cursor bullet above; E3, decided by the owner; section 14.1). In version 1 the
  event interface serves the current generation only; a rotated
  generation is kept read-only on disk and no client reads it.
- **A subscription ends** with a reason and the cursor to resume after:
  `lagged` (its buffer filled), `shutdown`, `rules_changed` (the read
  rules below changed) or `read_failed`.

**The version 1 events.** A closed list of fifty types, and fifty-four
from revision 21, which adds `session.served {name, deliver, restart}` to the
session group (section 3.5), `relay.credential_issued` to the budget
group (section 4.3), and `service.grant_all_started` and
`service.grant_all_ended` to the installation group (section 3.5). Every durable
record in section 3 is an event, with two exceptions (three from
revision 21, below), which stay inside
the kernel and are not shown to any client. One is a command's receipt
(section 3.6), whose command ID the step's events carry instead. The
other is the containment journal's launch records, the intent, the
registration and the release (sections 3.5 and 4.4.1): they are durable,
recovery reads them, and what a client needs from a launch it gets from
`session.opening`, `session.open` and what follows. They are not folded
into another event, and they are not in the fifty. A rotation's carried
records (section 3.10) are a third exception from revision 21, for the
same reason: recovery reads them, and a client reads the state they
carry through the installation read. **Not on the client wire**, as a
closed list (revision 21, from the integration builder and the seat that
coordinates the builders): a command's receipt; the launch journal's
records; the carried records; `budget.day_count`, the installation's
day count that step R1 resumes, which is kernel-internal while
`budget.count` is always about one session (mitzo-core pull request
68); and the store rotation command, which is daemon-local. Admission suite 5
checks that every event a real-backend launch produces fits this closed
list (section 4.6). Where revision 19 named
a record, that name is the event's type. The names it did not give are
given here; the client schema in mitzo-core chose them, and revision 20
adopts them. The schema also fixes the shapes this note leaves to it:
`resets_at` on `relay.upstream_refused`, allowed only with
`limit_reached`; `not_applied` on `op.failed` and on `op.reconciled`,
true only with a failure; a `cause` on `steer.discarded`; on `op.cancelled`, a reason
from row 10's list when the operation was never dispatched, and a cause
from row 29's list when it was dispatched and not sent, never both; and an
`op.outcome_unknown` whose reason does not fit where its effect may be
is refused.

| Group | Scope | Event types |
|---|---|---|
| Session | Session | `session.opening`, `session.open`, `session.stopping`, `session.quiesced`, `session.unavailable`, `session.closed`, `session.abandoned`, `session.close_requested`, `session.restart_requested`, `session.mode_changed`, `session.overrides_changed`, `grant.revoked`, `session.cleaned_up` (the backend's clean-up recorded); from revision 21, `session.served {name, deliver, restart}` (section 3.5) |
| Turn | Session | `turn.waiting`, `turn.started`, `turn.cancelling`, `turn.ended`, `turn.steer`, `steer.written`, `steer.taken`, `steer.became_turn`, `steer.discarded`, `steer.not_delivered`, `steer.delivery_unknown` |
| Operation | Session | `op.proposed`, `op.awaiting_approval`, `op.dispatching`, `op.completed`, `op.failed`, `op.denied`, `op.cancelled`, `op.interrupted`, `op.outcome_unknown`, `op.unknown_acknowledged`, `op.reconciled`, `op.query_answer` |
| Budget | Session | `budget.count`, `budget.refused`, `relay.upstream_refused`, `budget.session` (rows B1 to B3 and B5 of section 4.3); from revision 21, `relay.credential_issued` (section 4.3), which from revision 26 also carries the credential's ID |
| Budget | Installation | `budget.day`, `budget.cap` (rows B4 and B5) |
| Recovery | Session | `session.recovery_released {op, up_to}` (section 5), where `up_to` is the position the approval was raised at. There is no "hold opened" event: a hold is computed from operation states and has no record of its own. A reader works it out from the operation events. |
| Content | Session | `turn.content`: the display-only envelope of section 3.7. Its kind is an open set for a client: the model's output, usage (the tokens and context the harness reports) and compaction are named, and a client shows or ignores any other kind. (Revision 25: the kernel's own record of it has a closed list, and a kind it does not know there is a record it cannot read, step R0.) All of it counts against the turn's content limit (section 3.10), except, from revision 25, what is shown-only. **From revision 24 it never carries a tool call or a tool result** (`CALL-one-copy`): the operation's records are the only copy, and a client shows a call from them. **Revision 25** names what each kind carries (below). |
| Installation | Installation | `kernel.started`, with its epoch and, from revision 25, the installation's ID (section 3.12.2); `kernel.self_test`; `storage.threshold`; `store.rotated` (section 3.10); `provider.protocol_violation`; from revision 21, `service.grant_all_started` and `service.grant_all_ended` (section 3.5) |
| Installation | Session | `adapter.protocol_violation`: it names a harness instance, so it belongs to that instance's session |

`kernel.failing` is not an event. It is a notice on the connection, with
no cursor, sent when the kernel goes fail-stop (section 3.10).

**What the log keeps of a reply** (revision 25; `EV-shown`). `turn.content` is
one finished piece at a time, by kind:

| Kind | What it holds | Counts as |
|---|---|---|
| `assistant` | Text the model wrote for the owner. With `parent`, text a sub-agent wrote | Output, against the content limit. With `parent`, shown-only |
| `thinking` (new) | One thought: the text the harness gives for it, and nothing else of it, never a signature. With `hidden: true`, a thought that the provider sent with its content hidden: that there was one, with no text and none of the hidden data. With `parent`, a sub-agent's. An empty one that is not `hidden` is not recorded | Shown-only |
| `usage` | The **context in use**: `used` and `window`, two numbers of tokens, and no text | Shown-only |
| `compaction` | As before | Output |

- **`piece`** numbers the main conversation's pieces of text and thinking
  within a turn, from 1, in the order they begin. The adapter gives the
  number. It ties a finished piece to its live text (section 3.12.1). A
  sub-agent's piece has none.
- **`cut: true`** marks text the model had not finished when its turn was
  stopped. Claude Code hands over the half-written text itself. For a
  harness that does not, Codex 0.171.0 for one, the adapter hands over what
  it had received, up to the 64 KiB of a live piece (section 3.12.1), just
  before it reports the turn's end. Half-written thinking is not kept.
- **`parent`** (`EV-parent`) says that a sub-agent wrote this. It is the ID
  of the operation that started that sub-agent, so the application can show
  it under that call. `op.proposed` carries the same field for a call a
  sub-agent makes. If the harness says that a sub-agent is the source and
  the kernel cannot tell which call started it, `parent` is `unknown`.
  **Nothing is decided by it**: policy, limits, holds and approvals are the
  same with and without it, and a wrong or missing one is not a protocol
  violation. On `op.proposed` it is state, not content.
- **The context in use** is measured, not estimated. `used` is what the main
  conversation's latest finished model request sent: its input, cached
  input included. A sub-agent's requests never count. `window` is the size
  at which the harness compacts, from the launch manifest. For Codex it is
  the window Codex reports, until a capture shows when it compacts. An
  event is written when `used` has moved by one hundredth of the window
  since the last one, or by any amount since a compaction. The session's
  state read has the latest value, whether or not it was kept. Until an
  instance has finished a request, there is no value, and the application
  says so rather than show 0.

Usage and compaction are what let an application decide when a session's
context should be replaced (the `fresh` start kind, section 3.5). On
2.1.322, usage is on assistant messages and results, and compaction is not
yet decoded by the codec [per a review of revision 18]. **That is
more than a missing feature.** Under section 3.7 a harness message the
adapter does not know is a protocol violation and stops the session. So
unless the adapter already passes the compaction message through as
display-only content, a session long enough to compact would be stopped
when it did; how the codec treated it on 2026-12-11 was not checked for
this revision. The adapter must type it as display-only content before any
long session runs, and admission suite 5 must include a compaction
(section 4.6). What it carries is whatever the
harness reports, uninterpreted. (Revision 25: the usage on a turn's result
is a sum over all its model requests, so it is not the context in use
[run]. Only an assistant message's is.) On Claude Code a compaction boundary with
its trigger and the token count before it [the author's knowledge of
Claude Code's documented stream; not captured on 2.1.322].

**What is content.** The model's output, its thinking and the live text of
both (revision 25); tool results; tool arguments,
that is, an operation's canonical arguments; and the text of prompts, of
steers and of `fresh` seeds. Content lives only in a `content` member of
an event's data, or in a whole `turn.content` event. **Owner-only
state** (revision 21) is removed for a service in the same way as
content: the backend's launch parameters on `session.opening` (the relay
ports and the boot identity among them), which a service sees only as
`launch_digest`. Everything else on an event is state: for an operation, its tool's name, its class and a
digest of its arguments; for an input, its origin and a digest.

**The owner can read all of a call before answering** (`EV-call-whole`;
revision 24). The `op.proposed` event carries the canonical arguments
whole to a reader who may see content, at every size up to the call limit,
with the digest of the arguments. The event is durable before the
approval is raised, and it stays readable after the operation has ended,
so an expired approval can still be read. An application may fold a long
call, but the owner must be able to open all of it from the approval, and
it says how long the call is. **An application that does not have all of
the arguments, or cannot show them, says so and does not offer Approve**;
Reject is always offered. The kernel cannot check what a screen shows, so
this last rule is the application's to keep and to test. From revision 32,
for a file edit it lists every path that the edit names, and where each moved
file goes (`EV-edit-paths`). For a tool whose entry names a list, it also shows
what the harness says of each file, such as added or deleted, if the entry has
it: the application knows the arguments of each tool it shows, and the
manifest does not describe this. A tool with one path shows that path and the
tool's name.
From revision 31 the
next two rules say what this means in a notification, and make one exception,
for the contents of a long file.

**Answering from a notification** (`EV-notify`; revision 31). Every kind of
approval can be approved and rejected from a notification, on the phone and on
the watch, under these rules:

- **Only the application's own view on that device offers Approve**, and only
  once the end of the text has been on the screen, after scrolling or paging
  if it is long. In a view of the system's own, the application cannot know
  what was cut. So on a watch it takes the application's own program there.
- **The gateway makes the text**, by fixed rules in the application's code.
  Never a model, and never a description that the session wrote, such as the
  `description` that a shell call carries. It makes it from the operation's
  `op.proposed` and `op.awaiting_approval`; and, for each earlier operation
  that the approval shows, from that one's `op.proposed` and its latest
  record.
- **It has all of it first.** The gateway holds the whole of the arguments,
  and they match the digest in `op.proposed`. Otherwise there is no Approve.
- **The text is the whole request**: the chat's name, the kind of action, all
  of the arguments, every line that section 4.7.3 requires, and the time at
  which the approval expires. The one exception is `EV-summary`.
- **Each earlier operation the approval shows is part of it** (row 3a), because
  the approval releases those too (section 5). Each is shown as it would be
  for its own approval, by the same rules, with its state, "still running"
  included.
- **No Approve otherwise.** If the view cannot show all of this, because it
  did not load or the text is more than the device can hold, the notification
  offers Review, which opens the request in the application. Reject may be
  offered there too: a rejection lets nothing run.
- **Text from the session is marked as the session's.** It is set apart from
  the application's own lines. A character that would hide or reorder text is
  shown as its code, and no line break can make the session's text look like
  one of those lines.
- **The answer is the same answer.** It names the operation and the approval
  ID, and rows 6 to 11 decide it. The operation is recorded whole before
  anything is shown and never changes (`CALL-whole`), so what was shown is
  what runs.
- **It answers that one request.** A change of mode and a named-tool override
  are not offered there.
- **On the way there.** The push itself carries no part of the request. The
  device fetches it from the gateway, with a credential that can read waiting
  approvals and do nothing else.
- **On a locked device.** An answer needs the device it is given on to be
  unlocked. Whether the request can be read on a locked one is the device's
  own setting for previews. The application says so where the owner turns this
  on.
- **The kernel checks none of this.** All of it is the application's to keep
  and to test.

**The contents of a long file may be left out** (`EV-summary`; revision 31).
For a file write or a file edit whose contents are long, and for nothing else,
the text may have the file's name with its whole path, the size of what is put
in and of what is taken out, and the words that the contents are not shown, in
place of the contents. Every file of the call is named. All the rest of
`EV-notify` holds, and Approve is offered. The approval covers the contents that
were not shown.

- **Long means more than 50 lines or more than 4 KiB**, for the contents of the
  whole call together: all that is put in and all that is taken out. The
  gateway counts it from the arguments. At or under both, the contents are
  shown like everything else, so a change of one line is always seen. The two
  numbers are a first choice and not measured. The application may use lower
  ones; higher ones need a revision of this note.

- **Nothing else is ever shortened**: not a shell command, whose harmful part
  can be anywhere in it; not a target or a warning; not the body of an API
  write or a message; and not the instructions or the seed of a session to be
  opened, which are what that session will do.
- The application keeps, with its own record of the answer, that the contents
  were not shown.

**Who may read.** A closed table.

| Reader | Reads |
|---|---|
| `owner` | Everything, content included |
| `service:<name>` | The events of the sessions it serves, without content: `content` members are removed and `turn.content` is not delivered, nor any live notice (revision 25; a subscribe that asks for them is refused `forbidden`), and from revision 21 owner-only state is removed too (the launch parameters on `session.opening`; see "What is content"). From revision 21 it serves, for reading, only a session its provider side opened (section 3.5, "What a name may do in a session"); the owner's grants of `deliver` and `restart` give no read, and configuration no longer names sessions. Submitting a turn to a session does not make a service one that serves it. Installation events only if configuration allows it. |
| `provider:<name>` | Nothing. It learns of its own operations from the invokes and queries it is sent. A read or a subscribe is refused `forbidden`. |
| A harness instance | Nothing. It has no client connection. |

- **One namespace of names.** `service:x` and `provider:x` are the same
  configured name in two roles, so a service serves the sessions that its
  own provider side opened (section 3.5, rule 3).
- **A service learns nothing about a session it does not serve.** Naming
  one is refused `forbidden`, whether or not the session exists.
- **The rules are configuration.** A change applies to the next read or
  subscribe, and every subscription other than the owner's is ended with
  `rules_changed`, so none keeps reading under rules that no longer hold.
- **A session's budget is state.** A service that serves a session reads
  its budget and each change to it (section 4.3). It reads no other
  session's.
- **Never "all".** Revision 21 moves the naming from configuration to
  the owner's recorded grants (section 3.5), and there is still no
  "every session" form of **read**. The time-boxed all-sessions grant
  of section 3.5 gives `deliver` or `restart` only, never read. The application's own service needs the state
  of sessions the owner opened. The owner decided on 2026-12-11 how it
  gets it (section 13.1, D1): the owner's gateway reads the events and
  forwards the state to the service. That still holds for every session
  the service did not open, including those where the owner has granted
  it `deliver` or `restart`: neither grant is a read.

**Clients come and go.** The kernel is its own process. The Mitzo server,
the phone and any other client connect to it.

- **No row in section 3 has "a client disconnected" as its trigger.** A
  client that goes away changes no session, turn or operation. Its pending
  approvals wait, up to their expiry. When it returns it reads from its
  cursor.
- **Restarting the Mitzo server does not stop a running turn.** The turn
  runs between the kernel and the harness instance. Two things can be
  affected, because the Mitzo server is also the provider of Mitzo tools.
  A Mitzo tool call already sent to it waits for it to reconnect, and
  becomes `outcome_unknown` only if its deadline passes first (rows 12 and
  13). A Mitzo tool called while it is away is denied with
  `provider_unavailable` (row 5), and the model can try again. Neither
  stops the turn, and neither delays a native tool: each destination has
  its own queue (section 3.9).
- **Restarting the kernel is different, and is not harmless.** It ends
  every session's processes and every running turn (section 3.3). Nothing
  is re-run. People will expect a kernel upgrade to be as gentle as an
  application deploy, and it is not.

**What the kernel shares with the existing Mitzo: nothing.** Under decision
V11 the kernel has no knowledge of the existing application, its sessions
or its log. A kernel session always starts new. The work items and the knowledge
publication reach a session the way any Mitzo tool does, through a
provider (section 3.2); that the same work items and the same publication
are behind that provider is the application's affair, and no rule in this
note depends on it. One requirement follows for the application. While the
two applications run side by side, both write to the work items. The work-item service already takes
many writers at once: every change names the revision it expects and
carries a request ID, and a conflict means read again and reapply [as reported to the author; the author's own updates in this work behaved
that way]. So the new application's work-item provider must go through the same
work-item service, with those revision checks, and must never write its
store directly. The owner confirmed this rule on
2026-12-10 (decision V12).

**Two behaviours a test must be able to show**:

| Test | Steps | Expected |
|---|---|---|
| The Mitzo server restarts in the middle of a turn | A turn is running with a native tool in flight; every client connection is closed; later a client connects and reads from its cursor | The turn is still `running`, or has ended as the harness reported it. No `session.stopping`, no `turn.cancelling`. The events since the cursor are all there. |
| The owner's login expires | A turn is running; the client's authentication expires and it is refused further commands | The session, its turn and its operations are unchanged. A pending approval is still pending. After a new login, the same owner can answer it. |

**What needs the owner.** An application has to be able to show, from the
log alone, everything that is waiting on a person, with enough to act on.
One row below cannot yet be shown that way, and says so.
Each item below has an ID, a state, a reason from a closed list, and the
command that resolves it:

| What | How it is found | What the owner can do |
|---|---|---|
| An approval is waiting | An operation in `awaiting_approval`, with its expiry and any at-risk operations it shows | Approve or reject (rows 6 to 8) |
| An approval expired unseen | An operation `denied {expired}` | Nothing in the kernel; the application can ask the agent again |
| An outcome is unknown | An operation in `outcome_unknown`, with its reason and any query answer | Acknowledge (row 19). Until then no new turn starts (row T1). |
| A session has a recovery hold | Section 5, computed from operation states | Approve or reject the next effectful proposal |
| A session could not be shown quiesced | `unavailable {reason}`, with its marker directory | Retry or abandon (rows S7 and S11) |
| A session cannot take a turn | The refusal reason of row T1 or S8 | Whatever the reason names |
| The model credential was refused or has expired, the account's usage limit is reached, or the budget is spent | `budget.refused {reason}` or `relay.upstream_refused {reason}` (rows B2 and B3 of section 4.3), both readable by the owner's client. A usage limit carries the time it resets when the provider gives one. **Not from the log as the relay was built for revision 19:** it could neither ask nor report. The ask-and-report channel is being built in mitzo-core; until it is merged the owner sees only a turn that ended `failed`. | Restart the instance with a working credential, wait for the reset, or raise the budget (section 4.3) |
| The installation's daily model cap is reached | A session open or reopen refused with `budget`; the day's count in the log | Wait for the next day, or raise or remove the cap |
| The store is near its bound | The storage event | Raise the bound (section 3.10) |
| The self-test failed | The installation event | Nothing starts until it passes |

**The closed lists of reasons** are part of the schemas, and the judge
checks that no value outside them is ever emitted. Revision 19 said so and
spelled out only some of them. Revision 20 spells out all of them. The
values were first enumerated from the rows by the client schema in
mitzo-core, and were then checked against the rows for this revision
(section 13.7).

| Record | Field | Values | From |
|---|---|---|---|
| `op.denied` | reason | `policy`, `approver`, `expired`, `stale_authority`, `provider_unavailable`, `kernel_restart`; from revision 22, `credential_expired` (R only, check one of section 4.7.3) | Section 3.1; rows 2, 5, 7, 8 and 9; step R2 |
| `op.cancelled` | reason | `turn_cancelled`, `turn_ended`, `session_stopped`, `withdrawn`; from revision 21, `client_gone`; from revision 22, `authority_changed` | Row 10; row W3; row W2b |
| `op.cancelled`, with `not_sent` | cause | `turn_cancelled`, `turn_ended`, `withdrawn`, `in_band_cancelled`, `deadline`, `provider_disconnected`, `gate_closed`, `result_before_send`; from revision 21, `client_gone`; from revision 22, `binding_mismatch`, `out_of_scope`, `credential_expired` | Row 29; rows W2a and W4. `gate_closed` is the cause whenever the gate closed, whatever closed it. |
| `op.outcome_unknown` | reason, and where the effect may be | For K, `external`: `timeout`, `provider_protocol`, `kernel_restart`. For N, `local`: `no_result`, `harness_lost`, `revoked`, `protocol_violation`, `session_stopped`, `kernel_restart`. From revision 21, for R, `remote` (the effect may have reached the upstream): `relay_no_answer`, `session_stopped`, `kernel_restart`. | Rows 13, 16a, 17, 22, 24, 26 and 30; steps R3 and R4; rows W6 and W8 |
| `op.failed`; `op.reconciled` | outcome | For `op.reconciled`: `completed` or `failed`. On both records: `not_applied`, with a failure only | Rows 12 and 18; for kind R, W5 and W6a |
| `op.query_answer` | answer | `not_found`, `still_running` | Row 28 |
| Row 1a's deny | reason | `no_running_turn`, `unknown_tool`, `limit`, `capacity`; from revision 24, `too_large` | Row 1a. Nothing is recorded; the reason goes to the harness and is counted. `stale_instance` is counted only, and never sent. |
| Row W1a's refusal (revision 21) | reason | `gate_closed`, `too_large`, `limit`, `capacity`, `writes_not_enabled`; from revision 22, `credential_expired`, `out_of_scope` | Row W1a; section 4.7. Nothing is recorded; the reason goes to the client and is counted. |
| A relay's refusal by its grammar (revision 22) | reason | `not_listed`, `refused_route`, `refused_ref`, `out_of_scope`, `credential_expired`, `upstream_unavailable` | Sections 4.7.2 and 4.7.6. No operation; nothing is recorded; the reason goes to the client in the protocol's shape and is counted. |
| `turn.cancelling` | cause | `owner`, `close`, `restart`, `op_deadline`, `content_limit`; from revision 24, `tool_limit` | Rows T4, 23 and 25 |
| `turn.ended` | reason | `completed`, `cancelled`, `failed`, `limit`, `kernel_restart` | Section 3.5; step R5 |
| `session.stopping` | cause | `launch_failed`, `launch_deadline` (row S3); `close`, `restart`; `revoked`, `grant_expired`; `cancel_deadline` (row T6); `steer_unresolved`; `interrupt_cannot_stop` (row T4, where the manifest declares `interrupt_stops_tools` off); `protocol_violation` (rows 17, 20, 20a, 26, 29 for a result before its send, T10a, and a native result that no allow explains); `harness_lost` (row 22; the instance exits or its channel closes); `relay_failed`; `retry` (row S7); from revision 21, `credential_unavailable` (row S3; section 4.3) | Rows S3, S4 and S7 |
| `session.unavailable` | reason | `not_quiesced`, `membership_unknown`, `self_test`, `relay` | Row S6; step R1. `storage` is never recorded: it reaches clients only as `kernel.failing`. |
| `steer.discarded` | cause | `left_over` (row S4 with cause `steer_unresolved`), `stopped` (row S4, any other cause), `kernel_restart` (step R5), `refused` (row T9b) | Section 3.5. New in revision 20: revision 19 gave the record no cause. |
| `grant.revoked` | cause | `owner`, `expiry` | Section 3.2, notes |
| `budget.refused` | reason | `session_budget`, `daily_cap`, `gate_closed`, `capacity` | Row B2 |
| `relay.upstream_refused` | reason | `credential_refused`, `permission_refused`, `credential_expired`, `limit_reached` | Row B3 |
| A command's refusal | code | The table in section 3.5 | Section 3.6 |
| A read's refusal; a subscription's end | code | The two lists above | This section |

Three more closed sets are named where they are defined: a session's
mode (`ask`, `agent`, `auto`), the start kind (`resume`, `fresh`) and the
budget unit (`requests`). Adding a value to any closed list is a new
version of the client schema, because readers refuse a value they do not
know.

### 3.12.1 Live text: a reply as it is written (new in revision 25)

**The log keeps finished pieces, and the owner can watch the unfinished
one** (`LIVE-view`). What is still being written is shown on the connection
and never recorded. The finished piece is the record, and replaces it on the
screen.

**One live piece for each session.** The kernel's process holds, in memory,
the text and thinking being written now in a session's main conversation:
its turn, its `piece` number, its kind and the text so far. It holds at most
64 KiB. Past that the live view stops growing, and the rest comes with the
finished piece. The next piece replaces it; so does a new try after the
model's connection drops, with a number of its own. It is cleared when its
finished piece is recorded, when the turn ends and when the session stops.
A sub-agent's text has no live view: Claude Code gives it only when it is
finished [run]. A tool call's arguments have none either: a call is shown
when it is proposed.

**How a client asks.** `event.subscribe`, for one session, with content and
`live: true`. Only the owner may. Without a session named, it is refused
`invalid`. Any number of the owner's devices may, up to the limit on
subscriptions.

**What it gets** (`LIVE-notice`). A notice on the connection, `live.update
{subscription, session, turn, piece, kind, from, text}`, where `from` is how
much of the piece came before `text`, in bytes. It is not an event: it has
no cursor and cannot be read again. The first notice of a piece can have no
text, which says that the model is writing or thinking.

- **At most one notice every 100 ms for a subscription**, with all that was
  written since the last, up to 16 KiB. So the load does not depend on how
  small the harness's own pieces are.
- **Nothing is queued for a client.** Each subscription has only a position
  in the one live piece. A slow client gets fewer and larger notices. It is
  never dropped as `lagged` because of live text.
- **Everything else goes first.** A notice is sent only when the
  subscription has no event left to send and nothing else is waiting on that
  connection. So an answer, an approval or an event waits behind one notice
  at most.
- **The order a client can rely on.** After the finished event of piece *n*,
  or after `turn.ended`, no notice for piece *n* follows on that
  subscription.

**What the client does with it** (`LIVE-replace`). It shows the text of the
highest piece number it has seen in the turn, and drops it when that piece's
finished event, a later piece or `turn.ended` arrives. Live text decides
nothing. It is not copied into the application's stored transcript, a
notification or a log.

**A client that comes back in the middle of a reply** (`LIVE-resume`) reads
from its cursor and gets every finished piece. When it has caught up, one or
more notices bring the unfinished piece from its first byte, and it goes on
from there. So it sees what a client that never left sees. Two things are
lost, and only as live text:

- After a **kernel restart** there is no live piece. The turn has ended
  `kernel_restart`, and its half-written piece is in no record.
- When the kernel **ends the harness itself**, by a revocation, a close or
  row T6, a half-written piece is lost in the same way. When the owner
  stops a turn and the harness answers, the text is kept, marked `cut`.

**It cannot delay or block the kernel** (`LIVE-apart`). Live text goes from
the adapter straight to the live piece. It is not in the session's queue, it
starts no step, and no row waits for it. If it comes faster than it can be
taken, the live view drops it and the finished piece brings it. Only the
beginning of a piece, its number, and its finished text go through the
session's queue, in order. A piece's live text is shown only once its
beginning has been taken from that queue, so a finished piece always comes
before the live text of the next.

### 3.12.2 The installation's ID (new in revision 25)

A service that keeps something about the kernel's sessions or operations has
to know that it is still talking to the same log. Until now nothing told it.
If the data directory was replaced, the new log's first operations had the
IDs of the old one's, and a provider could have answered a new call with an
old result.

**The ID** (`INST-id`). 128 random bits, made once and never changed. It is
not a secret, gives no access and is never made from anything about the
machine or the owner.

- `kernel.started` carries it, beside the epoch. A first start makes it. So
  does the first start on a log from before this revision. Every later start
  writes the one the log already has. It needs no record of its own, so it
  works with the store at its bound.
- A log in which two records give different IDs cannot be trusted, and the
  start ends there (step R0). A record that gives no ID agrees with any. So
  the epochs from before this revision, and those an older kernel wrote after
  a rollback, are no fault, and the next newer start goes on with the ID the
  log has.
- A rotation carries it (section 3.10): it is the same installation. An older
  kernel that rotates the log after a rollback leaves the ID out, because it
  does not know it. The next newer start then makes a new one, and services
  start afresh, as for a replaced log. Nothing is answered wrongly.

**Who is told.** The answer to a connection's authentication gives every
caller `installation`, the `epoch` and `started_at`, the time of this
epoch's `kernel.started`. So a provider has them before its first invoke. The owner's
installation read has the ID too.

**What a service does with it** (`INST-service`). It keeps what it stores in
a table that belongs to one ID, and remembers with the table the highest
epoch it has met and that epoch's `started_at`. **For each ID one table is
the current one**, and only that one is read, written or answered from. There
are three cases:

| What it is told | What it means | What it does |
|---|---|---|
| The ID it knows, and a higher epoch, or the same epoch with the same `started_at` | The same log | Goes on |
| An ID it does not know | A new or replaced data directory | Starts an empty table, the current one for that ID. It deletes nothing it had, and never answers this log from it |
| The ID it knows, and a lower epoch, or the same epoch with another `started_at` | The log was put back from an older copy | Sets the current table aside, starts an empty one as the current one for the same ID, and says so where the owner can see it |

**A table that was set aside stays so.** It keeps its ID, its highest epoch
and that epoch's `started_at`, with the time it was set aside, and that is
what tells it from the current one. No later start makes it current again,
however high its epoch. If the kernel asks about an operation that only such a
table has, the answer is `not_found` (row 28), and the operation waits for the
owner (row 19).

**A table from before any ID is adopted, once**, so that an operation which
was unfinished at the upgrade can still be settled (rows 18 and 28). The
service makes it the current table of the first ID it is told, if it can show
that the table is of the same data directory. As built it can: it has bound
the table to the credential it connects with, and the kernel makes that
credential in the data directory and nowhere else [src]. If the credential is
another one, or the service kept no such mark, the table is set aside. An
operation that was unfinished then ends as above: `not_found`, and the
owner's acknowledgement. What that check does not see today, it does not see
at the upgrade either: a log that was replaced while the rest of the
directory stayed.

**What it does not catch.** If a log was put back from an older copy and the
kernel then started more times than it had since that copy, before the service
connected, the epoch is higher again and the service sees nothing wrong.
Putting back a copy of the data directory is not an operation of version 1.

### 3.13 Identifiers for the rules that have no row number

New in revision 20. Every scenario cites the rule it tests (section 3).
The numbered rows have identifiers: 1 to 30, T1 to T10a, S1 to S11, R0
to R6, B1 to B5 and F1 to F7 (F8 from revision 24, F9 from revision 25). The rules in prose did not. The Judge's
reference model gave each one a derived identifier, and revision 20
adopts those as the official ones, so that nothing is renamed. The ones
marked "new" name rules that revision 20 added.

| Section | Identifier | The rule it names |
|---|---|---|
| 3.5, command table | `CMD-submit`, `CMD-cancel`, `CMD-steer`, `CMD-close`, `CMD-revoke`, `CMD-restart`, `CMD-policy`, `CMD-budget`, `CMD-retry`, `CMD-abandon` | One line of the command table each, across every session state |
| 3.5 | `CMD-approval`, `CMD-acknowledge` | The two commands that do not depend on session state |
| 3.5 | `CMD-codes` (new), `ROLE-send` (new) | The closed list of refusal codes; which role may send what |
| 3.5, opening from inside another | `OPEN-config`, `OPEN-always-asks`, `OPEN-one-child`, `OPEN-provider-only-for`, `OPEN-grant` (new) | Rules 1 to 5, in that order |
| 3.5 | `ORIGIN`, `INPUT-ID` | Every input has an origin; every input carries the kernel's identifier |
| 3.5 | `STEER-outcome`, `STEER-one` (new), `START-kind` (new) | Every written steer ends with one outcome; one pending steer at a time; the `resume` and `fresh` start kinds |
| 3.6 | `ADM-1-authenticate`, `ADM-2-validate`, `ADM-3-authorise`, `ADM-4-duplicate`, `ADM-5-mismatch`, `ADM-6-stale`, `ADM-7-state`, `ADM-8-authority`, `ADM-9-capacity`, `ADM-10-admit` | The ten steps, in order |
| 3.6 | `ADM-grant-not-login`, `ADM-scope`, `ADM-credentials` (new) | A grant is not a login; a command ID's scope; callers' credentials |
| 3.7 | `UNK-display`, `UNK-harness`, `UNK-provider`, `UNK-client` | An unknown message, by envelope and by sender |
| 3.8 | `LIM-approvals`, `LIM-in-flight`, `LIM-steers`, `LIM-retries`, `LIM-queries`, `LIM-content`, `LIM-native-pause`, `LIM-approval-expiry` | One limit each; `LIM-native-pause` is the native deadline's clock stopping during an approval; `LIM-approval-expiry` is the expiry's choice (a tool's value or the default for N and K, the manifest's for R), the refusal at load of a key no admitted manifest has, and the cap on every value at the session's own manifest's hold |
| 3.9 | `GATE-order`, `GATE-per-destination`, `GATE-handover`, `GATE-close`, `GATE-close-no-wait`, `GATE-revoke-receipt`, `MODE-change` | One order for each session; the send gate's rules; mode changes |
| 3.9 | `CLOCK-first` (new), `GATE-query` (new) | Due deadlines and expiries are applied before a step; `provider.query` is outside the gate |
| 3.10 | `STO-bounded-records`, `STO-reserve`, `STO-release`, `STO-finished`, `STO-step-unit`, `STO-fail-stop`, `STO-receipt` (new) | Bounded records; the reserve formula; giving a reservation back; what can be written about a finished thing; a step is one unit; fail-stop; a receipt is one more record |
| 3.10 | `ROT-allowed`, `ROT-carried`, `ROT-cap-history`, `ROT-epoch-history`, `ROT-not-carried` | When a rotation is allowed; what is carried; the two histories a test must show; what is not carried |
| 3.11 | `POL-N-read`, `POL-N-edit-inside`, `POL-N-edit-outside`, `POL-N-shell`, `POL-N-subagent`, `POL-K-read-only`, `POL-K-effectful`, `POL-K-always-asks`, `POL-override` | One line of the policy table each; named-tool overrides |
| 3.12 | `EV-read`, `EV-subscribe`, `EV-slow-subscriber`, `EV-durable-first`, `EV-closed-lists`, `EV-who-reads`, `EV-server-restart`, `EV-login-expiry`, `EV-needs-owner` | Reading; subscribing; a slow subscriber is dropped; durable before delivered; the closed lists; who may read; the two behaviours a test must show; what needs the owner |
| 3.12 | `EV-content` (new), `EV-command-id` (new) | What is content; a command's ID on the events its step wrote |
| 4.3 | `B-two-crashes`, `B-two-asks` | The two budget histories a test must show |
| 5 | `HOLD-at-risk`, `HOLD-every-proposal`, `HOLD-subagent`, `HOLD-release`, `HOLD-late-result` | The recovery hold's rules |

One thing stays reserved, and no scenario may cite it: `S10`, until the
boot identity has been checked. `RELAY`, reserved in revision 20 for relay
effects, is replaced in revision 21 by rows W1 to W8 (with W1a, W2a, W6a and W6b) (section 4.7.1).
Revision 21 also adds `SERVE` (section 3.5, what a name may do in a session: read, deliver, restart), `GRANT-ALL` (section 3.5, the time-boxed grant across all sessions),
`ROT-command` (the rotation command), `READ-state` (the current-state reads
of section 3.12) and `ENROL` (section 4.3, the enrolment interface).
Revision 22 adds row W2b, and `POL-R-push`, `POL-R-push-delete`,
`POL-R-push-tag`,
`POL-R-pr-open`, `POL-R-pr-write`, `POL-R-pr-review` and `POL-R-pr-other` (the R lines of
section 3.11), `GRAM-push`, `GRAM-pr`, `GRAM-protected-ref`,
`GRAM-resolve`, `GRAM-refused`, `GRAM-not-listed`, `GRAM-one-reading`,
`GRAM-values`, `GRAM-push-class`, `GRAM-tag` and `GRANT-ruleset`
(section 4.7.2),
`BIND`, `BIND-kernel`, `BIND-relay` and `BIND-repo-fence` (section
4.7.3), `W5-not-applied` (section 4.7.1), `RENEW`
(section 4.7.4), `HELD-client` (section 4.7.5), `NPM` (section 4.7.6),
and the invariants NI1 to NI12 with suite 3's row names (section
4.7.7). Revision 21's two R lines of section 3.11 had no identifier of
their own; they are replaced, not renamed. Revision 23 adds no
identifier: what a revocation and a policy change name is cited as
`ADM-6-stale`, with `CMD-revoke`, `CMD-policy`, `MODE-change` or
`POL-override`. Revision 24 adds `CALL-whole` (section 3.2, notes),
`LIM-call-size` (section 3.8), `LIM-tool-content`, `CALL-one-copy` and
`STO-call` (section 3.10), `EV-call-whole` (section 3.12), and `ENROL-key`
and `RELAY-key-back` (section 4.3). Revision 26 adds `ENROL-change`,
`ENROL-in-use` and `ENROL-notice` (section 4.3), and revision 27
`ENROL-unreadable` (section 4.3). Revision 31 adds `EV-notify` and
`EV-summary` (section 3.12),
which no scenario of the Judge cites: they are the application's rules.
Revision 32 adds `POL-N-edit-paths` (section
3.11), `EV-edit-paths` (section 3.12), and `MAN-edit-paths` and
`HARN-edit-list` (section 4.6). No scenario of the Judge cites them (section
25.5): the kernel's tests, the application's, suite 4 and the adapter's do.
Revision 34 adds `ENROL-address` (section 4.3). The
byte bounds on pages and buffers are cited as `EV-read` and
`EV-slow-subscriber`. Revision 25 adds `LIM-shown` and `STO-shown` (section
3.10), `EV-shown` and `EV-parent` (section 3.12), `LIVE-view`,
`LIVE-notice`, `LIVE-replace`, `LIVE-resume` and `LIVE-apart` (section
3.12.1), `INST-id` and `INST-service` (section 3.12.2), `MAN-role`
(section 4.6), and `REL-stop` (section 4.7.1). Revision 28 adds
`ACCOUNT-models`, `LEVEL-open`, `RUN-change` and `RUN-state` (section 3.5) and `MAN-choice`
(section 4.6). `S8-fresh` was reserved in revision 19 and is not any more (section
3.5); it is cited as `START-kind`.

## 4. What Agent mode honestly promises

Settled by experiment 2 (its report is not public;
2026-12-02, Claude Code 2.1.272, a non-SDK Rust client, about 42 requests on
`claude-haiku-5-5`). Labels below are that report's.

**What was observed [run].** Every tool call tested reached the pre-tool hook
before it took effect, each confirmed by a witness outside Claude Code: shell,
write, edit, read, a read-only command, an MCP tool, a pre-allowed tool,
sub-agents at depth one and two, and a background shell. A deny, a hook that
never answered, a client that disconnected and a killed CLI all ended with the
tool not running.

**What that is and is not.** It is mediation by cooperation. Claude Code
decides to call the hook. The kernel cannot see a call that is never reported.
So the trust statement for version 1 is:

> In Agent mode, Mitzo decides every tool call that the pinned Claude Code
> version reports through its pre-tool hook, before it runs. It asks the owner
> first for every shell command and every effectful Mitzo tool, except a
> Mitzo tool the owner has named on the session's grant (section 3.11),
> and treats an unanswered or interrupted request as a refusal. Reads, file
> edits inside the workspace and sub-agent starts are allowed without asking.
> Claude Code itself decides
> what to report, so it is part of the trusted base for this promise. The kernel
> launches it with no ambient settings, plugins or MCP servers other than its
> own, and with a fixed tool list, which closes the routes that experiment 2
> found to run code without asking, except the two marked [NV] in section 4.1.
> Anything Claude Code runs without reporting is limited only by the sandbox,
> not by approval.

Revision 16's statement said "every known route". An independent review pointed out
that two of the routes in section 4.1 are marked unverified, so that was more
than the evidence showed. The admission suite "hostile surroundings" (section
4.6) is what will show it.

Revision 17's statement also said Mitzo "asks for approval before every tool
call". An independent review pointed out that section 3.11 allows reads, edits and
sub-agent starts without asking, so the statement now says what is asked.

This is the same trust Mitzo places in Claude Code today through the SDK. The
difference is that it is now written down.

The statement above covers Agent and native tools. For the rest (added in
revision 17, from a review):

- **Mitzo's own tools, in every mode.** The kernel executes them, so their
  approval is enforced, not cooperative: nothing reaches a provider without a
  dispatch record (section 3).
- **Ask.** Everything with an effect asks the owner first: file edits,
  shell commands and effectful Mitzo tools, except the Mitzo tools the
  session's grant names (section 3.11). Edits outside the write roots are
  refused, as in every mode. **Ask runs under the same profile as Agent,
  so its promise is the same kind as Agent's: it covers what Claude Code
  reports.** A write that Claude Code made without reporting it would
  succeed inside the workspace. Revision 18 ran Ask under a read-only
  profile, where the sandbox refused such a write; the owner decided on
  2026-12-10 that Ask asks, and an edit he approves has to be able to
  write. A mode that is read-only by the sandbox would be a separate
  mode with a relaunch, and is not in version 1.
- **Auto.** The kernel allows what the table in section 3.11 allows, without
  asking. Native commands are limited only by the sandbox profile and the
  relay's policy. Mitzo tools marked "always asks" still ask.

What no mode promises:

- Anything a session can read can be sent to the model provider. The relay
  limits where requests go, not what is in them (section 4.3).
- A session can spend the model credential, up to its budget. As the relay
  is built, that budget starts again with every new relay (sections 4.3
  and 11.5).
- A session can push anything it can read to a repository its grant lets it
  write, and in Auto it is not asked first (section 4.7).
- A session can use the user's processor time and process table until it is
  stopped (section 3.8).
- Every session can see whether a path exists anywhere on the machine, with
  its size and times: the profile's base allows reading file metadata [src,
  `(allow file-read-metadata)` in `crates/containment/src/profile.rs` at
  mitzo-core `2e16bd46`]. A review reports the same for the
  experiment's profiles.
- **As the profile is built, two sessions can pass data to each other**
  through named shared memory and through system notification services,
  which its base allows. Revision 17 disclosed only the metadata line.
  Section 4.6 lists every base allowance and what has to happen to each.
  mitzo-core pull request 13, merged on 2026-12-10 as `4e387b8`, is
  reported to remove the ones that reach across sessions; the author has
  not read the change. Until the sibling probes pass, this residual
  stands.
- There is no protection from an unsandboxed process of the same user
  (section 4.2).
- A tool provider acts with the credentials it holds (section 6).

### 4.1 Launch requirements that follow

Routes found in Claude Code that run code with no hook [run unless marked],
and what closes each:

| Route | Closed by |
|---|---|
| An MCP server's launch command, which runs at start before any prompt | `--strict-mcp-config` with no servers configured. Mitzo's tools travel in-band (section 4.2), so nothing is launched. |
| Command hooks in settings (they ran at start with no model call) | An empty `--setting-sources`; the kernel supplies the only settings |
| Plugin hooks. One ran even with empty setting sources. | Never pass a plugin directory or URL. Whether plugins already installed in the account's configuration load is [NV]. Revision 17: each session gets a fresh configuration directory of its own, so the account's plugins are not there to load, and the "hostile surroundings" suite must show it (section 4.6). Not yet run. |
| `apiKeyHelper` and similar credential helpers | Never set in any settings the kernel loads |
| `!` shell expansion in slash commands and skills. Checked by Claude Code's own permission engine, not sent to the host. | `--disable-slash-commands`. Whether a command Claude Code accepts would run unasked is [NV]. |
| Turns the kernel did not start. A background shell finishing started a model turn with no user message. Scheduling tools are in the default tool list. | An explicit `--tools` list without background, scheduling or remote-trigger tools |
| A shell that outlives a killed CLI. It was still alive one second later. | Containment (experiment 1) |
| Built-in plugins. Three load even with empty setting sources and no plugin directory [run, 2.1.322, stub, no profile; reported to the revision 20 author, not read by it]. | Not closed. The "hostile surroundings" suite must show what they can run, and the manifest must remove them or account for each (section 4.6). |

Three corrections to contract section 6.4:

- **Do not rely on `hook_on_failure_supported`.** Version 2.1.272 does not send
  that field, though it failed closed in every test. Version 2.1.322 does send
  it, as true [codec fixtures, below]. The admission test for a Claude Code
  version is still the live matrix passing, with that version pinned.
- **What an interrupt does depends on the version.** On 2.1.272 the Claude
  Code process exited (code 1) after an interrupt, and the running shell and
  its background child were gone; experiment 2's own report says it could not
  tell whether the interrupt or the exit ended them. On 2.1.322 the process
  does not exit: the turn ends with an error result and the same process
  takes the next prompt [codec fixtures, below]. Revision 17 built "every
  cancel stops the session" on the 2.1.272 behaviour. Revision 18 relies on
  neither (rows T5, T6 and S4).
- **`--bare` is not usable** with a subscription login, since it reads only an
  API key.

**Claude Code 2.1.322, from the codec fixtures.** These eight findings come
from the stream-json codec work in mitzo-core (pull request 11 at `3453c6c`,
`tests/fixtures.rs`), as reported to the author. The
author has not read the fixtures. Resume was not exercised there. A
review of revision 18 read them, and found all eight supported by captured
transcripts against a stub model, with these limits [per that review]:

- The captures used none of the launch manifest's flags, and a built-in
  plugin was loaded in every one. Section 4.1's plugin route is still
  marked unverified; this is evidence that it matters.
- For (b), the result's text says the tool may have run, but its structured
  fields say "rejected by the user", the same as a tool that never ran. The
  adapter must not read those fields to decide whether a tool ran.
- (c) was seen for a permission request only. A hook still pending at an
  interrupt, which is this note's normal native proposal, has no capture.
- ~~Row 1b's example, a permission request after a hook, has no evidence on
  2.1.322: in the hook capture the tool ran on the hook's decision alone.~~
  Since observed (revision 20), and it depends on the surroundings, not
  only on the version. Without the profile, for shell in Claude Code's
  `default` permission mode, an allow to the hook was followed by a
  permission request for the same tool-call ID. Under the version 1
  profile, no permission request followed a hook allow for shell, write
  or edit. Why they differ is not established. The kernel accepts both,
  which rows 1 and 1b already do [both runs on 2.1.322 against a stub
  model, 2026-12-11; reported to the revision 20 author, not read by
  it]. The codec's hook capture showed the tool running on the hook's
  decision alone because it ran without the permission prompt tool. The
  run without the profile showed the in-band route end to end: the
  gate's ID equals the in-band call's ID, and the result reaches the
  model.
- There is no capture of an in-band call, a sub-agent, a resume or a long
  hold. (An in-band call has since been observed once; see the item
  above and section 2.)

| # | Observed on 2.1.322 | What it changes here |
|---|---|---|
| a | An interrupt does not end the process. The turn ends with an error result, the same process runs the next prompt, and exit 1 happens only when input closes after such a turn. | Rows T5 and T6: a cancel leaves the session open unless the instance fails to answer |
| b | An interrupted tool's result is an error whose text says it "may have run in part or in full" | Row 16 and the meaning of `interrupted` (section 3.1) |
| c | A permission request still pending at the interrupt is withdrawn by Claude Code, and its tool result reads as a user rejection | Rows 10 and 20a: a withdrawal, then an expected echo |
| d | `hook_on_failure_supported: true` is sent in the initialise response | The correction above |
| e | A failed model request gives a result whose subtype is "success" with the error flag set, after a made-up assistant message | Rows T2 and T3 read the error flag, never the subtype |
| f | A line that is not JSON on the input ends the process (exit 1) | Section 3.7: the adapter writes only whole, valid lines |
| g | The initialisation message comes once per turn, not once per process | Rows S2, T10 and T10a |
| h | A permission-mode request withdrawn by the host straight after sending is still applied and answered as a success | Section 3.9: nothing that has left the send gate can be recalled |

Tools not exercised, so not covered by the statement until they are tested or
removed from the tool list: notebook edit, web search, scheduling, remote
triggers, workflow, and others listed in the report. The web fetch hook fired
but its effect was not witnessed.

**Codex CLI** (revision 20). The same question has its own answers, in
mitzo-core `docs/harnesses.md` sections 4.2 and 4.8: the app-server over
stdio only, with no socket, daemon or remote control; a Codex home private
to the session holding one generated configuration; no MCP server; an
explicit feature list with everything that can start a turn or run code
switched off (goals, the message queue, plugins, apps, hooks from any
source but the manifest, memory, browser and computer use, web search);
the session's workspace as its own Git root, because Codex loads
instruction files from the working directory upwards [captured, per that
design]; and approval policy `untrusted` with Codex's own sandbox off
(section 4.4). None of it has run under the profile. That design was not
reviewed when this revision was written, and the revision 20 author has
not read it: this paragraph is its author's text.

### 4.2 Tools travel on the harness's own channel

From experiment 3 (its report is not public;
2026-12-02, Mitzo at `65bf095f`, macOS 27.2.1). Labels are that report's.

Contract section 4.2 gave each session a separate tool endpoint
protected by a per-session secret. **Version 1 has no tool endpoint.** Mitzo's
tools are carried in-band on the stdio channel the kernel already holds to
Claude Code (the `mcp_message` control messages). There is no path to name and
no secret to steal; the session's identity is the pipe the kernel created.
Mitzo's ordinary Claude chats already work this way [src]. It also removes the
one hook-free route in section 4.1 that an MCP server launch command creates.

Why not a secret-protected endpoint: between processes of the same Unix user,
a secret or a file mode isolates nothing. A same-user process can read another
session's 0600 file, list and signal its processes, and read any process's
arguments and starting environment [run, outside a sandbox]. Isolation between
sessions comes only from each agent's sandbox profile. Codex carries tools
in-band too: the client declares them in its own `thread/start` request
(`dynamicTools`, in the experimental part of the app-server interface) and
Codex calls them back as `item/tool/call` on the same pipe [schema; not
captured]. So a Codex session has no tool endpoint and no MCP server
either. A dynamic tool call is not preceded by an approval request, so for
Codex the in-band call is the only report of a Mitzo tool call [captured
against a stub, per that design]. Revision 19 deferred a session-private
socket "with the other harnesses", and this revision's first commits kept
one as a fallback, in case Codex's approval requests could not put every
native tool call at the gate. The captures settled that they can (section
4.6), so no such socket is needed and none is specified.

What no profile gives on macOS: protection from an unsandboxed process of the
same user. That needs a separate Unix user, which needs root to create [NV].

### 4.3 The model connection

Recommended by experiment 3. ~~Not yet proven under a sandbox.~~ Since shown
to work in a live turn under Seatbelt (section 4.3.2), and built as the
`mitzo-relay` crate (below). The conditions that remain are in section 6.
This subsection is the relay's model profile. Section 4.7 adds further
profiles to the same relay, for `git`, `gh` and `npm`.

- One relay per session, run by the kernel on a loopback port. It is the only
  network rule in the agent's profile: no proxy, no DNS, no other port.
- The agent is given the relay's address and a per-session stand-in value in
  place of the credential. The relay accepts only that value.
- The relay forwards only the model's message and model-list requests to one
  fixed provider address, and refuses to act as a general proxy.
- The real credential stays in the relay's memory, loaded from the Keychain and
  handed over on a pipe. It is never in arguments or the environment, because
  same-user processes can read both.

What this does and does not do. With the request policy below, it limits
**where** a session's requests can go to one provider, and it refuses the
request features that would make the provider itself reach other places. It
does not limit **what** goes: anything the agent can read can still reach the
provider. The relay is also a credential the agent can spend, so it has a
model list and a budget.

Revision 16 claimed the "one destination" limit on path rules alone. A
review showed that was wrong: the provider's message endpoint accepts
provider-run web tools and remote MCP servers named in the request body, so
any process holding the stand-in could have asked the provider to send data
to an address of its choosing, with no hook firing.

**The relay's policy.** Normative. The reference is `crates/relay` in
mitzo-core at `2e16bd46` (merge `9506e8cb`), whose crate documentation states
each rule and whose tests run against a stub upstream, with no model calls
[src; CI passed at that commit]. A review of revision 17 read the
code and found three of the rules below weaker in code than revision 17
stated; each is corrected in place, and listed in section 11.5. It also
found that the test behind the Claude Code policy profile is marked ignored,
so "CI passed" does not cover that profile's content, and that verified TLS
has no test of a bad certificate. mitzo-core pull request 14 (open at
`d7ceebb9` on 2026-12-10, not merged) is reported to make
headers an allowlist in every namespace, remove the free-form widening
flags, and run the profile and TLS tests. When it merges, the header rule
and the named-profile rule below hold as built. The budget is not part of
it. In summary:

- **One relay per session**, bound to `127.0.0.1` on a port the system picks.
  The agent presents the session's stand-in; the comparison takes constant
  time. The stand-in is treated as readable by other processes of the same
  user. It is protected by the network rule that stops a sibling reaching
  this relay, not by secrecy.
- **The credential is enrolled with its kind stated**, over a pipe, never in
  arguments or the environment; from revision 24 an API key can also be
  added from a signed-in device (`account.add_key`, below). The relay never guesses the kind from the
  token's text. **A kind names the account, and the kind alone fixes how
  the credential is presented to the provider** (revision 20; decision
  V16):

  | Kind | Account | Presented as | Expiry |
  |---|---|---|---|
  | `anthropic-api-key` | An Anthropic API key | `x-api-key` | None |
  | `anthropic-oauth` | A Claude subscription, as a long-lived token enrolled explicitly | `authorization: Bearer`, with the provider's OAuth beta flag | Must be declared |
  | `openai-api-key` | An OpenAI API key | `authorization: Bearer` | None |
  | `anthropic-gateway-key` (revision 34) | A key of a company's gateway that speaks Anthropic's API, which takes it as an API key | `x-api-key` | None |
  | `anthropic-gateway-token` (revision 34) | The same, for a gateway that takes it as a bearer token | `authorization: Bearer`, **without** the OAuth beta flag | None |
  | `chatgpt-oauth` | A ChatGPT subscription, as the access token of a Codex login. **Conditional:** one route works offline at stated costs, one fails, and the supported one needs a live run (section 9). | `authorization: Bearer`, with an account-ID header whose value is declared at enrolment | Must be declared |

  A credential record is a label, a kind, the secret, an expiry where the
  kind has one, and declared non-secret metadata where the kind needs it.
  Nothing is ever parsed out of the secret. The two gateway kinds have an
  address too (`ENROL-address`, below). A kind that expires is refused
  at enrolment without its expiry. An expiry is checked before every
  forward, and before the relay asks the kernel, so that no count is spent:
  an expired credential is refused with no call to the provider, and the
  relay tells the kernel the first time it does so in a launch (row B3).
  Once is enough: a model credential is fixed for its relay's life, so
  from that moment every request of that launch is refused, until the
  instance is restarted.
  **Version 1 does no token refresh, for any kind**, and nothing on the
  session's side of the relay ever holds a credential that could be
  refreshed. If a kind is ever admitted whose token is shorter than a
  session, renewing it belongs to the **custodian** that hands credentials
  to relays, never to the relay or the harness. Version 1 builds no such
  renewal, so Anthropic models through Google Vertex, whose tokens last
  about an hour, are deferred. As built: the first three kinds are in
  mitzo-core pull request 37, open when this was written; `chatgpt-oauth`
  is not built.
- **How a credential is presented is a function of its kind and the route,
  and of nothing else.** The session's network work adds one kind that is
  not a model account: `github-app-token`, a GitHub App installation token
  the kernel mints for a session (section 4.7). It is presented one way to
  the Git host and another to the API host, is accepted only by the relay's
  network profiles, and no model kind is accepted there. It is **derived,
  not enrolled**: the credential the owner enrols is the App itself, which
  the custodian holds and no relay ever receives.
- **One re-enrolment frame, for every kind.** The host may send a running
  relay a new value of the same kind, with its expiry and the same
  metadata keys; it is used for new requests only, and requests already
  in flight finish on the old value. Each kind says whether it may be
  re-enrolled in place. In version 1 only `github-app-token` may; every
  model kind is fixed for its relay's life, so "no token refresh" for
  model credentials stands. A re-enrolment of another kind, or without an
  expiry, is refused and the old value stays until it expires. The relay
  reports each accepted re-enrolment to the kernel, with no secret; that
  report is an acknowledgement to the host that sent the frame, and the
  kernel writes no record for it. **From revision 22** the relay also
  reports each refused re-enrolment on the control channel,
  `relay.reenrolment_refused {profile, reason}`, with no secret; for a
  `github-app-token` the kernel, which sends only valid blocks, treats a
  refusal as a protocol fault and stops the session with `relay_failed`
  (row S4; section 4.7.4), so the old value does not run on. For
  every kind: the relay never mints or renews anything, and nothing on the
  session's side holds anything that could. This settles what section
  4.7's experiment E1 found against revision 19's "a credential is fixed
  for a relay's life".
- **The enrolment frame, second version.** The stand-in once, then one
  block for each profile the relay serves (`model`, `github`, later
  `npm`): the kind, the expiry, declared metadata, the value. A profile
  takes at most one block and only a kind its compatibility table lists.
  First-version frames stay readable.
- **The custodian.** Whatever holds the owner's enrolled credentials
  outside every session, and hands one to the host of a relay when asked:
  on macOS the Keychain, read by the kernel or by a signed helper. The
  host passes what it is given to the relay's pipe, changes nothing, and
  writes the secret nowhere. How a host asks the custodian (the
  enrolment interface) was open in revision 20; revision 21 specifies
  it (section 14.4), as follows.
- **The enrolment interface** (new in revision 21). Two calls, and a third
  from revision 24, `account.add_key` (the next bullet), and two more from
  revision 26 (`ENROL-change`, below). The first two go over a
  local channel that only the owner's operating-system account can
  open. In version 1 the only host is the kernel.
  - **`account.status {label}`** returns the label's kind, state
    (`usable`, `expired`, `refused`, `not_enrolled`; from revision 27
    also `unreadable` and `unknown`, `ENROL-unreadable` below), expiry and
    allowed models, never the secret; from revision 34, the address of an
    account of a gateway kind; from revision 24, also when and
    by which way it was added, and from revision 26 the credential's
    ID. The accounts read of section
    3.12 is built from it. The open's account checks (step 7) use the
    kernel's view of it, refreshed when an account is enrolled or
    removed at the Mac, when an API key is added and before each
    accounts read (both from revision 24), when one is replaced or
    removed (revision 26), and at each kernel start
    (R6).
  - **`credential.issue {label, profile, session, launch, scope}`**
    returns one block of the enrolment frame: kind, expiry, declared
    metadata, value; from revision 26 the credential's ID comes with
    it, for the kernel's record and not for the relay; from revision 34,
    for a gateway kind, its address comes with it, for the relay's start.
    `scope` is empty for a model profile; for a
    `github-app-token` it is the grant's repositories and permissions,
    and the custodian mints an installation token limited to them
    (from revision 22, a set of tokens in the one block: one read token
    for the grant, and one write token for each repository; section
    4.7.4)
    (section 4.7, E1). The custodian checks, itself, that the label is
    enrolled, unexpired and of a kind the profile accepts, and refuses
    otherwise with a reason from row B3's list.
  - **The launch is the authority, not the view.** The open's checks
    against the view can pass and the issue then fail, for an account
    removed or expired in between. That fails the launch at row S3,
    with the stop cause `credential_unavailable` (new in revision 21),
    and nothing reaches the relay. The relay's own expiry check (row
    B3) still applies.
  - **What the kernel records:** `relay.credential_issued {label, kind,
    profile, expiry, reenrolment}`, and from revision 26 `credential`,
    the credential's ID, a session record and a client event
    in the Budget group, never the value or a digest of it. It is not
    content. It is made durable **before** the host passes the block to
    the relay's pipe; if the write fails, the block is not passed, and
    the kernel goes fail-stop (section 3.10). The first issue for each
    profile of a launch is paid by the launch's allowance (section
    3.10). A re-enrolment (`github-app-token` only) is a second issue for
    the same launch, sent on the re-enrolment frame; it is paid from free
    space, at most the configured number in a launch (section 3.8). If
    it cannot be paid for, or the number is reached, it is not issued,
    nothing is written, and the relay keeps its current token until that
    expires, after which the relay refuses with `credential_expired`
    (row B3).
  - **Known limit.** The custodian cannot tell the kernel from another
    program run by the owner's account; it trusts a local caller as the
    owner, as today's signed helper does. What such a caller can get is
    bounded by what is enrolled. A code-signature check of the caller
    is the build's to add and is not required by this note.
- **A company gateway's key goes to that gateway and nowhere else**
  (`ENROL-address`; revision 34). A **company gateway** is a server with an
  address of its own that speaks Anthropic's API, such as the one an employer
  gives its staff. It is not Mitzo's own gateway, which the clients connect to.
  Its keys have no form of their own, and many start with `sk-`, as OpenAI's do.
  So nothing can tell from the value where such a key belongs, and its address
  has to say it.
  - **The two kinds are for these keys only**, and differ in the header alone.
    The owner picks one when adding the key; `anthropic-gateway-key` is the one
    that is offered first. The kind alone still fixes how the credential is sent.
  - **The address is saved with the key**: one call or one command gives both,
    one file holds both, in one durable write. Without an address nothing is
    saved. A file of a gateway kind that has none is not an account: it is
    `unreadable`, `damaged` (`ENROL-unreadable`), and nothing starts on it. So
    there is no moment, and no setting to remove, that leaves such a key
    without its address.
  - **Which addresses are taken**, by the same rule from a device and at the
    Mac: `https://`, a host, and if need be a port and a path in front of the
    API's own paths. **Everything else is refused**, and nothing is saved:

    | Refused | Why |
    |---|---|
    | Anything but `https` | The key and the chats would be readable on the way |
    | A name and password, a query or a fragment in it | It is no part of an address of an API, and can make one look like another |
    | A host that is an IP address, has no dot in it, or is `localhost` or ends in `.localhost` | It can be another machine on another network |
    | A host whose last part is all digits, or `0x` with nothing but hexadecimal digits after it, such as `127.1` or `10.0x1` | Some systems read it as an IP address |
    | A host that ends in a dot, or has an empty part anywhere | With a dot at the end it is the same server under another spelling, which a comparison would miss |
    | A host with characters other than letters, digits, `-` and `.` | Letters that look alike. A name in another script is taken in its `xn--` form, and is shown so |
    | A path that is not plain segments, such as one with `..` or `%` | It can lead elsewhere than it reads |
    | The public host of a provider that the relay speaks (as built, `api.anthropic.com` and `api.openai.com`) | The key is not theirs |
    | More than 512 characters | As built for every base URL |

    An address is saved in one form only: the host in lower case with no dot at
    the end, no `:443`, no zero in front of a port, and no `/` at the end. One
    in any other form is refused too, so that what is saved is, character for
    character, what the owner was shown. The host is compared with a provider's
    in that one form only, here and in the relay, and the whole host has to be
    the same.
  - **The owner sees it before confirming.** From a device,
    `account.add_key` has the member `address`, which the two kinds require
    and every other kind refuses. Before it sends the call, the application
    puts the address in that one form and shows all of it on a step of its own,
    the host standing out, with the kind, and says that the key and what the
    chats on this account send will go there. Only then can the owner confirm,
    and the call has the address that was shown. At the Mac the command shows the
    same and asks. That it was shown is the application's to keep and to
    test: the kernel cannot see a screen. All that `ENROL-key` says holds for
    this call too.
  - **The owner can see it afterwards.** The accounts read gives the address, to the
    owner only, so every device shows where each such account goes. The other
    devices' notice says it too (`ENROL-notice`).
  - **Nothing falls back.** The relay for such a credential is started with the
    address that `credential.issue` returned with it, and with no other. The
    address of the harness, which the other kinds use, is never used for it. If
    the installation's configuration names an address for that label too, the
    launch fails, so that nobody takes it for the one in use. The relay checks
    once more for itself: it does not start with a gateway kind and a
    provider's own host, so the launch fails at row S3. The gateway's
    redirects are not followed, as for any kind.
  - **The address of an account cannot be changed.** No call does it. A
    replacement (`ENROL-change`) puts a new key under the same label, names no
    address, and goes to the same one. For another address the owner adds
    another account, or removes this one and adds it again. The earlier key is
    gone by then, so it never goes to the new address. The chats that name the
    label do, from their next start (`ENROL-in-use`), and the line in the chat
    says so.
  - **Certificates** are checked against the public roots, and nothing adds to
    them. A gateway whose certificate comes from its company's own authority is
    not supported: a request to it fails before the key is sent.
  - **What the value may not be.** A value that says whose it is, and is not a
    gateway's, is refused (`credential_kind_mismatch`; from a device,
    `invalid`): one that starts with
    `sk-ant-`, `sk-proj-`, `sk-svcacct-` or `sk-admin-`, or with one of
    GitHub's prefixes. Any other is taken, `sk-` included. **What this does
    not catch:** an older OpenAI key with the plain `sk-`, added by mistake
    as a gateway's. It would go to the company's gateway. Nothing in the value
    tells them apart.
  - **The other kinds do not change.** `anthropic-api-key` and
    `anthropic-oauth` go on refusing a value that starts with `sk-` and not
    with `sk-ant-`, whatever address the account has.
  - **What this adds to what a signed-in device can do.** A person who holds
    one can add an account whose address is a server of their own, and move
    chats to it, so that server gets what those chats send. With a key of their
    own at a provider they can do nearly that today. The signs are the same
    three (`ENROL-notice`), and each names the address or leads to it.
  - **What this does not promise.** An address typed wrong, or a gateway that
    is not what the owner believes, gets the key and what the chats send, at
    the first message and not before: nothing is tried out when a key is added.
    TLS proves the host's name and nothing more. The address is in no record
    or event, and the session is not told it. The launch record's digest covers
    it, as it does every base URL.
- **An API key can be added from any device the owner is signed in on**
  (`ENROL-key`; revision 24, decision V22). Until now it had to be
  enrolled at the Mac (D9). The owner types or pastes the key into the
  application, which passes it on at once.
  - **`account.add_key {label, kind, models, value}`**, from the role
    `owner` only, on the owner's client connection. `kind` is
    `anthropic-api-key` or `openai-api-key`, and `models` is optional. From
    revision 34 it can also be one of the two gateway kinds, and then the call
    has one more member, `address` (`ENROL-address`, above). The
    kernel's process hands it to the custodian. The custodian checks it
    and writes it durably. Then the kernel refreshes its view of the
    accounts and answers. A session opened after that can use the label;
    no restart is needed.
  - **The custodian's durable write decides the answer**, and nothing
    after it can turn it into a refusal. Once the custodian has been asked
    to write, one of these four is the outcome:

    | What happened | Answer | What the owner sees |
    |---|---|---|
    | Written, and the view refreshed | `added {ready: true}` | The account, `usable` |
    | Written, and the view could not be refreshed | `added {ready: false}` | "The key is saved. It can't be used yet." The label is not usable until the view is refreshed. The kernel tries again at the next accounts read and at its next start, and the label is usable from the first that succeeds |
    | The custodian said for certain that it wrote nothing | `store_failed` | "The key was not saved." |
    | No answer from the custodian, or one that does not say | `store_unknown` | "The key may have been saved. Check the accounts before you try again." |

    From revision 26, `added` also gives the credential's ID
    (`ENROL-change`, below).
    A caller that lost the kernel's answer is in the last case too. The
    accounts read asks the custodian first, and says so when it could not,
    so it settles all four. A second try under a label that was in fact
    saved is `label_in_use`, and the first key stays.
  - **It is write-only.** No call returns the value, or any part of it,
    its length or a digest of it. The accounts read shows the label, the
    kind and the state, as for any account.
  - **It is not a command.** It has no command ID, no receipt, no payload
    digest, no record and no event, because each of those is kept in the
    log. So it also works with the store at its bound. A repeat is told
    apart by its label: a label already in use is refused, so a caller
    that lost the answer reads the accounts.
  - **It leaves a trace, without the key.** The custodian keeps, with each
    account and in the same durable write, when it was added and by which
    way: `mac` or `client`. `account.status` and the accounts read give
    both, so an account added from a device is always marked as one. An
    account enrolled before revision 24 shows neither. The kernel cannot
    say which device it was: every device reaches it over the gateway's
    one connection. The application can, so it keeps the label, the kind,
    the address if there is one (revision 34), the time and the signed-in
    device of every try, with its answer and
    never the value, and shows the owner on his other devices that an
    account was added. The two are kept apart, so a fault in the
    application's record does not hide the account.
  - **It adds and nothing else.** It never replaces the credential under
    a label and never removes one. Two other calls do that
    (`ENROL-change`, revision 26). A model credential is fixed for its
    relay's life, so no running session is touched.
  - **Refusals**, a closed list: `invalid` (a malformed label, another
    kind, a value that is empty, too long, not printable, or whose known
    prefix contradicts the kind; from revision 34 an address that is missing,
    refused, or given for a kind that has none); `forbidden` (any other role);
    `label_in_use`; `store_failed` (the custodian says that it wrote
    nothing); `store_unknown` (it is not known whether it did). None
    repeats any of the value.
  - **It is not tried out.** Nothing is sent to the provider when a key is
    added. A wrong key shows as `credential_refused` at its first use (row
    B3).
  - **On the way there.** From the device to the application's server it
    travels over the application's own signed-in connection, under TLS.
    The application and the kernel keep it in memory for that one call
    only. It is in no log, diagnostic, error text, crash report, URL,
    cache, draft, offline queue, notification or push. It is never queued
    for later or sent again without the owner: if the call fails, he
    enters the key again. The field is cleared when the call is answered
    or the screen is left.
  - **In the kernel's process** the value goes from the connection to the
    custodian and through nothing else. The buffers that held it are
    cleared when the call is answered or its connection is lost, and the
    process never writes a core dump.
  - **In the custodian's store** there is one copy, readable by the
    owner's account alone. The custodian keeps no second one, a temporary
    file that a crash left behind included: it removes those when it
    starts. **A backup of the Mac copies the store**, as it already does
    for an account enrolled at the Mac: the store as built is a file for
    each label in the data directory [src]. Removing an account does not
    take the key out of an old backup, and never revokes it at the
    provider; the owner does that there.
  - **What the kernel checks, and what it cannot.** It checks the role. It
    cannot tell the owner's own submission from one that the gateway was
    made to send, because both arrive on the gateway's connection. That
    only the owner's own action, on a signed-in device, reaches this call,
    and never a tool, a service, an agent's text or another web page, is
    the application's to keep and to test.
  - **What this gives up.** Under D9 a key never passed through the
    application. Now it does, for one call. A device signed in as the
    owner can add an account, and from revision 26 replace or remove an
    API key (`ENROL-notice` says what that costs); it cannot read one. A
    session cannot, because it has no client connection (section 3.12). A
    gateway that has been taken over could read a key while it is being
    added.
  - **What stays at the Mac.** A subscription's long-lived token, the
    GitHub App, the base URL of an account of any kind but the two gateway
    kinds (revision 34), and the credentials callers use to
    reach the kernel (section 3.6).
- **An API key can be replaced or removed from any device the owner is
  signed in on** (`ENROL-change`; revision 26). Two calls, from the role
  `owner` only, on the owner's client connection. Like `account.add_key`
  they are not commands: they have no command ID, receipt, digest, record
  or event, so they work with the store at its bound. What `ENROL-key` says
  about the value holds here too, on its way, in the kernel's process and
  in the store. They act on the two API key kinds only, and from revision
  34 on the two gateway kinds (revision 27 adds
  one case to removing: `ENROL-unreadable`, below). The Mac's own
  commands do both as well, and are the way when the kernel is not running.
  - **Each credential has an ID.** The custodian makes a new random one of
    128 bits whenever a credential is enrolled, added or replaced, at the
    Mac or from a device. It writes it in the account's own file with the
    time and the way. It is not made from the value and says nothing about
    it. No ID is used twice, for that label or another. An account saved
    before this revision has none, and is named by `none`. The answers,
    `account.status` and the accounts read give it.
  - **`account.replace_key {label, credential, models, value}`** puts a new
    value under an existing label. `credential` is the ID of the one the
    owner was shown. The kind stays: a key of another kind is a new
    account. `models` is optional, and without it the account's list stays
    as it was. The new credential starts `usable`: a refusal that the old
    one met is not held against it.
  - **`account.remove_key {label, credential}`** removes the account. The
    application first says which chats use it, and asks the owner to
    confirm. From revision 27 `credential` can also be the word
    `unreadable`, for an account that is shown so.
  - **Both are refused `stale`** when the credential under the label is not
    the one named. So a late or repeated replacement or removal cannot
    undo a later change, and two devices cannot overwrite each other
    unseen. That holds after a removal and a new add under the same label
    too, because the ID is new.
  - **One lock for every change.** Adding, replacing and removing, from a
    device or at the Mac, each compare and write as one step under one
    lock. Of two adds under one label at once, one is `label_in_use`. The
    Mac's command follows the same rules: enrolling under a label in use
    is refused, and to replace or remove one it names the ID, which its
    own list of accounts shows. This covers the kinds that only the Mac
    can change too.
  - **A late add can still add.** `account.add_key` names no credential,
    because there is none to name. If one is delayed until after the
    label's account was removed, the label is free and the key is added
    again. It can never take the place of a key that is there. Nothing on
    the way holds an add back or sends it again (`ENROL-key`), so this
    needs an add that is still on its way when the owner removes the
    account it is adding. The account then shows as added, at that time
    and by a device, on every sign of `ENROL-notice`, and the owner
    removes it again.
  - **Whole, or not at all.** A replacement is one rename: whoever asks for
    the credential gets the old one or the new one, and at no moment
    neither. A crash leaves one of the two. A removal is flushed to disk
    before it is answered.
  - **Answers.** `replaced {credential}`, with the new ID, or `removed`,
    once the custodian's write is durable. As for adding, nothing after the
    write turns it into a refusal. The kernel then refreshes its view; if
    it cannot, it tries again at the next accounts read and at its next
    start. **Refusals**, a closed list: `forbidden`; `invalid`;
    `account_missing`; `kind_not_changeable` (the account is of neither of
    the two API key kinds nor, from revision 34, of the two gateway kinds);
    `stale`; `store_failed` and `store_unknown`, as for adding. None
    repeats any of the value.
  - **A lost answer is settled by reading the accounts.** The same ID as
    before: nothing changed. Another ID, with a time and a way: the key was
    replaced. No account: it was removed. If another device was changing
    the same account at that time, the application's record of each try
    says which change was whose.
- **What happens to the chats on that account** (`ENROL-in-use`; revision
  26).
  - **A chat that is running keeps the key it was launched with**, after a
    replacement and after a removal, until that launch ends. No turn is
    stopped. The application shows which running chats still hold the
    earlier key, and offers to restart or stop them, by the ordinary
    commands.
  - **After a replacement, a chat's next launch uses the new key.** To the
    kernel it is the same account, so the chat resumes as it would have.
    The kernel cannot tell whether the new key belongs to the same customer
    of the provider. If the provider refuses the saved state, the turn
    fails with the provider's reason, and the owner starts that chat
    `fresh` [NV]. The application says at the field that a replacement is
    for a new key of the same provider account; to use another one, add it
    under a new name and switch the chats you choose.
  - **After a removal, a chat cannot start again on that account.** A turn
    that would start it is refused `account_missing`, and so is an open, or
    a restart, that names the label (corrected in revision 27: row S8).
    If the kernel's view does not show the removal yet, the launch is tried
    and fails at row S3 with the stop cause `credential_unavailable`, before
    anything reaches a relay. The chat and its history stay. The
    owner continues it on another account, by a restart that names one,
    which starts `fresh` (section 3.5). An account added later under the
    same label is used by the chats that name it, if it is of a kind and
    has a model they may use; it is shown to the owner in the same way as a
    replacement.
  - **The launch takes its key from the custodian, not from the kernel's
    view**, as already specified above. So a view that could not be
    refreshed never launches a session on the earlier key.
  - **Each chat's log says which credential it ran on.** `credential.issue`
    returns the ID, and `relay.credential_issued` records it, as
    `credential`: the ID, or `none`. A record from before this revision has
    no such field and is read as `none`.
- **A key change cannot go unseen, and the owner can put it right**
  (`ENROL-notice`; revision 26).
  - **What cannot be prevented.** To the kernel and the gateway, a person
    who holds a device that is signed in as the owner is the owner. They can
    already read every chat and answer every approval. What a replacement
    adds is that it lasts: after that device is signed out, the chats go on
    sending their content under a key that person chose, whose provider
    account may show it to them, until the owner changes it.
  - **Three signs, each kept in a different place.**
    1. *The application's notice.* It tells every other signed-in device,
       by push where that is on: which account, whether its key was added,
       replaced or removed, when, and from which device; from revision 34,
       when it is opened, also the address of an account that has one. The
       push itself does not have it. The notice cannot
       be switched off. A device that is signed out by another one is told
       that too, so a device cannot be silenced first without a sign. A try
       that ended `store_unknown` is told as well.
    2. *The custodian's trace.* The time and the way of the present
       credential, whatever the application recorded.
    3. *The chat's own log.* Where `relay.credential_issued` names another
       credential than the launch before it, the chat shows a line: "This
       chat now uses a changed key", with the time and the way, and from
       revision 34 the address it has, if the
       accounts read still has that credential.
  - **Putting it right.** Sign the device out. Then replace the key again,
    from any signed-in device or at the Mac; the notice opens that screen
    with the account filled in. A provider shows a key only once, so this
    usually takes a new key, made on the provider's site. Then restart the
    chats that the application lists as running on the other key. The rest
    use the right one from their next launch. No chat, setting or history
    is lost.
  - **What cannot be undone.** What the chats sent in between, and what
    they spent. The custodian keeps no earlier copy, so a replaced or
    removed value cannot be brought back. Neither call cancels a key at its
    provider; the application says so, with a link to the provider's page.
  - **A gateway that has been taken over** could replace a key by itself
    and hide the first sign. The other two remain, on the Mac.
- **An account whose file cannot be used is shown, and a damaged one can be
  removed from any device** (`ENROL-unreadable`; revision 27). Until now such
  an account could not be named, because its ID is in the file.
  - **Four cases, and only two of them can be removed from a device.** The
    custodian looks at the file and gives the first that fits:

    | State and reason | What the custodian found | Can the key still be good? | Remove from a device? |
    |---|---|---|---|
    | `unknown`, `read_failed` | The system did not let it read the file: a disk error, a missing permission, too many open files | Yes. It often passes by itself | No |
    | `unreadable`, `exposed` | Other users of the Mac may read or change the file | Yes, and someone else may have it | Yes |
    | `unknown`, `newer` | The file is whole, and has a field, a kind or a way in it that this version does not know. A newer version saved it, before a rollback | Yes. It works again when the newer version is back | No |
    | `unreadable`, `damaged` | It read the file, and what is there is not an account: empty, cut off or garbled | Not as it is. No version can use it | Yes |

    A later version that changes the file adds a field or a kind when it
    does, so that this version reads it as `newer` and never as `damaged`.
    A file garbled in just that way reads as `newer` too. It is then removed
    at the Mac: in doubt, the key is kept.
  - **When the kind can be read.** Only when the whole file still has its
    form (as built, one complete JSON object) and its kind field holds a
    name. A file that is empty, cut off or garbled so that it has lost its
    form has no kind, even if its first bytes still spell one: the custodian
    never takes the kind from a part of a file. So a cut-off file of a
    subscription is one whose kind cannot be read.
  - **What the owner sees.** The label, the state and the reason; and the
    kind, if it can be read and this version knows it. `credential` is the
    word `unreadable` for
    that state, and is left out for `unknown`. The ID, the time and way, the
    expiry and the models are left out for both, even where part of the file
    can be read: nothing in it but the kind is relied on. Nothing says what is in the
    file, or how much. The custodian has answered for these accounts, so the
    read counts as refreshed; only `read_failed` still makes it say that it
    was not.
  - **Nothing starts on such an account.** An open, a restart that names it,
    or a turn that would start a chat on it is refused `account_missing`, and
    the accounts read says why. If the view is behind, the launch ends
    `credential_unavailable`. After
    `read_failed` the kernel goes on checking all three against what it knew
    before, if it knew anything, as before: the launch decides.
  - **`account.remove_key {label, credential: unreadable}`** removes it. The
    custodian looks at the file again, under the one lock and in the same
    step as the removal, and goes by what it finds then:

    | What is there | Answer |
    |---|---|
    | No account | `account_missing` |
    | An account it can use, repaired or put there since; or one that is `newer` | `stale`. Nothing is removed |
    | The file cannot be read just now (`read_failed`) | `store_failed`. Nothing is removed |
    | `exposed` or `damaged`, and its kind can be read and is not one of the two API key kinds or, from revision 34, of the two gateway kinds | `kind_not_changeable`. Nothing is removed |
    | `exposed` or `damaged`, and its kind is an API key's or, from revision 34, a gateway's, or cannot be read | `removed` |

    So an account that works is never removed by this word. A removal that
    names an ID or `none` is `stale` when the file is `exposed`, `newer` or
    `damaged`, because the custodian does not go by the ID in such a file,
    and `store_failed` when it is `read_failed`. Nothing is removed.
    The other refusals, and `store_unknown`, are as for any removal.
  - **A subscription sign-in could be removed this way**, in one case: the
    file is so damaged that its kind cannot be read, a cut-off file included. The custodian keeps a
    subscription's token and an API key in the same place and the same form,
    so then nothing tells them apart. Nothing else is kept there [src], and
    the GitHub App's own key never is, so this call cannot reach it. No chat
    could use the sign-in before the removal either. What is lost is the
    chance to mend the file by hand at the Mac, and signing in to a
    subscription again can only be done at the Mac. So when the kind is not
    known, the application says before the owner confirms: "This may be a
    subscription sign-in. If it is, you can only set it up again at your
    Mac." If its own record shows that a key was added under that name from a
    device, it may say so, as a hint: the account may have been changed at
    the Mac since.
  - **After `exposed`, removing the file is not enough.** Another user of the
    Mac may have copied the key, and the kernel cannot tell whether one did.
    The application tells the owner, where the account is shown and again
    after the removal, to treat the key as leaked: cancel it at the provider,
    make a new one and add that. For a subscription it says to sign that
    token out at the provider and sign in again at the Mac. After `damaged`
    it says what it says after any removal: the key is not cancelled at the
    provider. If the kind is not known it cannot say which provider that is.
  - **A late or repeated request.** The word names a state, not one
    credential. So a request that comes late, after the account was removed
    and added again, is `stale` if the new account works, and removes it only
    if its file is `exposed` or `damaged` too. That is weaker than an ID, and
    it is all that can be promised for a file whose ID cannot be relied on.
  - **A lost answer is settled by reading the accounts**, as before: no
    account means that it was removed, and `unreadable` that a file that
    cannot be used is still there. Asking again is safe.
  - **Chats and notices** are as after any removal (`ENROL-in-use`,
    `ENROL-notice`). A running chat keeps the key it was launched with until
    its launch ends, a leaked one too, so the application offers to restart
    or stop those chats. The notice on the other devices also says that the
    file could not be used, and why.
  - **Replacing never touches a file that cannot be used.**
    `account.replace_key` does not take the word: it is `invalid` there. One
    that names an ID or `none` is decided by the same look, under the one
    lock and in the same step as the write: `stale` when the file is
    `exposed`, `newer` or `damaged`, `store_failed` when it is `read_failed`,
    and nothing is written. So a replacement that comes late cannot write
    over a good key that a newer version saved. The Mac's replace command
    gets the same answers. Removing the account and adding a key under the same
    name does the same, and the chats that name it use the new key from their
    next start. Until the file is removed, its label is in use for an add and
    for the Mac's command.
  - **At the Mac**, the list of accounts shows the state and the reason, and
    the remove command takes the state in place of an ID: `unreadable` or
    `unknown`, for every kind. It looks again under the same lock and removes
    only if the account is still in that state. For `unknown`, and for
    `exposed`, it first says that the key may be good. That is the way to
    enrol a key again under its old name after a rollback.
  - **Known limit.** The lock holds back the kernel and the Mac's own
    command. It does not hold back a person who mends the file by hand. A
    mend that lands between the second look and the removal, which follow
    each other at once, is lost.

- **One fixed provider, over verified TLS.** A relay's **provider** is the
  model API it speaks, chosen at start with its base URL. It fixes the
  routes, the body rules and the credential kinds accepted. `anthropic`:
  create a message, count tokens, list models, read one model.
  `openai-responses`, which Codex speaks: create a response and the model
  reads, with a default-deny body policy of its own, recorded from what
  the pinned Codex sends; it is not built. `openai-chat` exists for a
  caller that is not a harness, which the orchestration proposal in
  mitzo-core describes: Chat Completions, an API key as a bearer token,
  and the organisation and project headers refused. A relay will not
  start with a credential kind its provider does not accept. **The base
  URL is a start setting**, supplied with the credential by the custodian
  and never by the session; it must be `https` with no user information,
  and it is covered by the launch record's digest. No list of provider
  addresses is compiled in, because an account may sit behind a private
  gateway. From revision 34 the relay does know the providers' own public
  addresses, to refuse a gateway kind there (`ENROL-address`); it allows
  nothing because of them. Everything else is
  refused. The relay is not a proxy. Redirects are not followed. One request
  from the agent causes at most one request to the provider.
- **Headers.** Authentication, cookie, forwarding and hop-by-hop headers from
  the agent are removed. Beta flags must be on the session's list. Other
  headers whose names begin `anthropic-` are refused unless enabled, which
  refuses the ones that change where a request runs and who pays. A header
  with any other name is forwarded; revision 17 said all were refused.
- **The request body is checked, default deny, by type and not by a list of
  known bad names.** The model must be on the session's list. Only listed
  top-level fields pass, which refuses remote MCP servers, provider
  containers and any field added later. Only tools the client runs pass;
  provider-run tools and MCP tool sets are refused unless the session enables
  that exact type. Content blocks and sources are allowlisted, which refuses
  sources the provider would fetch by URL.
- **Duplicate JSON keys are refused, at any depth.** The relay forwards the
  original bytes, so the copy it checked must be the only copy the provider
  can read.
- **A session's policy is widened only by a named profile** recorded from
  what one harness version actually sends (`claude-code-2.1.322`;
  `codex-0.171.0` when recorded). A harness upgrade that sends something
  new is refused until a new profile is recorded. This is a rule for the kernel, not yet a property of the
  relay: the relay program also accepts free-form flags that widen each
  list. The launch manifest never uses them (section 4.6).
- **A request budget for the session, and a daily cap for the whole
  installation if the owner sets one** (decision V10; the cap's meaning
  decided by the owner on 2026-12-10). Both count **requests run**.
  - **The relay asks before each forward.** It forwards a request only
    when the kernel has said yes, and afterwards reports what happened.
    The kernel says no when the session's budget is spent, when the
    day's cap is reached, when the session's send gate is closed, or when
    it cannot record. A no reaches the caller as a refusal that tells it
    not to retry. The round trip is one local message for each model
    request, which itself takes seconds.
  - **Every forwarded route asks and counts one** (revision 20): a
    token count and a model read as well as a message. A request the
    relay refuses by its own policy is not asked about and not counted.
  - **A kernel that does not answer.** The relay waits for the answer up
    to a configured bound (section 3.8; thirty seconds by default) and
    then refuses the request as unanswered. If a yes arrives after that,
    the relay reports that it did not forward. The kernel had already
    counted that yes, so the count runs ahead and never behind.
  - **The relay records nothing, and leaves "once" to the kernel.**
    "Once for each reason in a turn" is the kernel's rule: it decides by
    whether a turn is running when the ask or the report arrives. The
    one thing the relay sends only once is its own expiry notice, once
    in a launch, and row B3 records that reason once in a launch to
    match.
  - **The kernel counts in memory and writes the count every N
    requests**, for the session and for the day. After a crash a count
    resumes at its last written value plus N, **and that resumed value is
    written before any request is answered yes** (step R1). Without that
    write, a second crash before the next written count would resume at
    the same value again, and the requests run in between would be
    spent twice. So a count can run ahead of what was really run, by at
    most N for each start, and never behind.
  - **A yes and its count are one step.** Asks are taken one at a time,
    in the session's order for its budget and in the installation's
    order for the day, and the count moves in the same step as the yes.
    Two asks can never spend the same remaining request.
  - **There is no cap until the owner sets one.** The owner sets it,
    changes it or removes it at any time, by a command, and the change
    applies to the next request.
  - **The accounting day only moves forward.** It is a calendar day in
    the installation's configured time zone. The kernel records a new day
    at the first relay request after its clock shows a later date than
    the one recorded (row B4). A day with no requests writes nothing. A
    clock set back starts no new day and gives no new allowance.
  - **Every budget record names its unit.** In version 1 the unit is
    `requests`. Tokens and money come later, and the report after each
    forward is where they will be counted, because a cost is known only
    once the response is.

  | # | Trigger | Guard | Durable write | Then |
  |---|---|---|---|---|
  | B1 | The relay asks to forward a request | Step R1 has written the resumed counts in this epoch; the session is `open` and its gate is open; the session's budget has room; the day's count is under the cap, if one is set; a count record can be paid for if one is due | `budget.count {session, day, unit}` when a count reaches a multiple of N; otherwise none. The count moves in this step. | Answer yes |
  | B2 | The relay asks, and row B1's guard fails | — | `budget.refused {reason}`, once for each reason in a turn, and outside a turn once for each reason in a launch | Answer no, with the reason: `session_budget`, `daily_cap`, `gate_closed` or `capacity` |
  | B3 | The relay reports what became of a forwarded request, or that it refused one itself because the credential had expired | — | `relay.upstream_refused {reason}`, once for each reason in a turn, and outside a turn once for each reason in a launch; otherwise none. The reasons are a closed list: `credential_refused` (the upstream answered that the credential is not valid; HTTP 401), `permission_refused` (valid, and not allowed this; HTTP 403), `limit_reached` (the account's usage limit, with the time it resets when the upstream gives one; which response means it is recorded in each request profile and is not verified), and `credential_expired` (the relay's own expiry check; nothing was sent, and the record keeps this name so that every credential failure is one kind of event). `credential_expired` is recorded once in a launch, whatever turns follow: the credential is fixed for the relay's life, so it stays expired until the instance is restarted, and what needs the owner is found from that one record and the absence of a later launch. Any other upstream failure, a 5xx or a short rate limit included, writes nothing. | — |
  | B4 | A relay asks (row B1) and the kernel's clock shows a later date than the accounting day | The day's record can be paid for (section 3.10); if not, row B2 answers no with `capacity` | `budget.day {date}`, with the day before's last count, in the same step as row B1 | The day's count starts at zero, and row B1 goes on |
  | B5 | The owner sets, changes or removes the cap, or changes a session's budget (section 3.6) | — | `budget.cap {value or none, unit}`, or `budget.session {session, value, unit}` | In force for the next request |

  **Two histories a test must show.** Two crashes in a row, each before
  the next written count: the count after the second start is higher
  than after the first, and the cap is never passed by more than N for
  each start. And two asks at once with one request left: one yes.

  Many sessions that are each inside their own budget are unbounded
  together without the cap, which matters once work runs unattended.
  **Every session has a budget, and it is always a number.** The open's
  configuration sets it, `session.opening` for instance 1 records it with
  the rest of that configuration, and row B5 records each change. Only
  the cap can be "none": there is no unlimited session in version 1. A
  session's budget is state, not content, so a service reads it, from
  those two events, for the sessions it serves and for no others
  (section 3.12).
  **A budget belongs to one session, and the daily cap is the only bound
  across sessions.** There is no budget for a group of sessions, and the
  kernel's counts come only from its own steps: none is ever set from a
  file or from what a client reports.
  **How this got here.** Revision 18 charged a lease to the day it was
  granted and let it be spent later. Revision 19 first gave each lease a
  day and one settlement. A last review pass showed that asking before
  each forward does the same job with no leases, settlements or refunds,
  bounds the overshoot at N in total, and lets the log say why a request
  was refused. As built, the relay counts in memory for one process and
  can neither ask nor report, so the budget starts again with every
  relay; revision 17 called that "per session", which it is not. The
  relay needs a two-way channel to the kernel for this, and section 4.7
  needs the same channel for tokens. That channel is mitzo-core pull
  request 33, open when revision 20 was written.
- **Bounds** on sizes, times and concurrent connections. Closing a connection
  drains unread request data for at most one second in total.
- **The access log holds no secrets:** no header value, query, body,
  credential or stand-in.
- **A provider's error never carries the key back** (`RELAY-key-back`;
  revision 24). The relay sends the real credential, so a provider's
  answer can quote it, and some providers put part of a refused key in
  the text of their 401 [general knowledge; not captured]. The harness
  would read that text, and the log would keep it as content. So, for a
  model profile and every credential kind:
  - A **401** is never passed on. The relay answers 401 itself, in the
    provider's error shape and with a fixed text of its own, as it already
    does for an expired credential. Nothing of the provider's headers or
    body goes with it.
  - **Any other answer that is not a success** is held until it is whole,
    up to a fixed size. The relay sends the same status with its fixed
    text instead when it cannot show that the answer is clean: it is
    larger than that size, its body is encoded in a way the relay does not
    read (it asks for none), or its headers or body hold **any eight
    characters in a row of the credential after its kind's known prefix, or
    its last four characters**. Those two cover the whole value and the
    usual masked quote, a prefix and a tail. An unlucky match costs an
    error text and nothing else. Otherwise the answer passes on unchanged,
    so a usage limit's own details still arrive. **What it does not
    catch:** a quote of fewer than eight characters from the start or the
    middle, or one that is changed, such as reversed.
  - A success is streamed as before. What the relay reports to the kernel
    (row B3) does not change: a reason and a time, never the text.

  The relay does this since pull request 227; before it, every such answer
  passed on unchanged [src].
- **Lifecycle.** A relay run as its own process exits when its control pipe
  closes, so it cannot outlive the kernel that started it. When a session
  stops, its relay stops answering before containment runs (rows S3 and S4),
  and keeps its port bound until the session is quiesced, so that the port
  cannot pass to another session while an old process could still reach it.
  Across a kernel restart the kernel itself holds the port (section 3.5).
  As built, the relay releases its port when it stops (section
  11.5). When a relay is its own process, the kernel records its process
  identity, and step R1 ends any relay of an earlier epoch.

**When the relay refuses.** The harness sees an API error, in its
provider's own error shape, and the turn ends
as the harness reports it, normally `failed`. The session stays open. The
credential is fixed for a relay's life, and the profile names
the relay's port, so an expired credential is fixed by the owner restarting
the instance: the session stops and reopens with a new relay (the restart
command in section 3.5, rows S4 and S8). A spent session budget is fixed by
the owner raising it; the relay's next request then gets a yes. Revision 17 named the fix and gave no command for it.
This
follows from how the crate is built; a long session that crosses expiry or
its budget has not been run (section 9).

Open, from the report:

- ~~**The sandboxed run has not happened.**~~ Done: the owner's terminal runs
  on 2026-12-02 and 2026-12-05 enforced the profiles (sections 4.3.1 and
  4.3.2).
- ~~Whether Claude Code works when given only a relay address and a stand-in
  value~~: it does (section 4.3.2, live turn 2026-12-07). Still open: what
  happens to its non-model requests over a longer session. The single-turn
  run disabled non-essential traffic, telemetry and auto-update.
- A subscription login refreshes its own token inside the sandbox today.
  Under a relay that has to move, to a long-lived token or to the relay.
  Settled for version 1 by the relay crate, and for every account kind: no
  refresh. A token is enrolled explicitly with its expiry, and the relay
  fails closed when it expires. For the Claude subscription that is a
  long-lived token. For the ChatGPT subscription the token's life is not
  verified; if it is days, the owner signs in again every few days
  (section 9).

### 4.3.1 and 4.3.2 The terminal runs, and the live relay turn

*Omitted from the public copy: the record of experiment 3's terminal runs
and of the live relay turn, in date order. What they established is stated
in section 4.3 above and in sections 4.6 and 6.*

### 4.4 Containment: what "quiesced" rests on

From experiment 1 (its report is not public;
2026-12-02, macOS 27.2.1). Labels are that report's. **The recommendation was
conditional on one run from the owner's terminal. The first two terminal runs did
not confirm it; the third, on 2026-12-05, passed every condition**.

**Where this stands in revision 17.** This section is the record of how the
mechanism was found, in date order, and parts of it were overtaken by later
parts. The current, normative statement is **section 4.4.1**: the algorithm,
its reference implementation in mitzo-core, and what was run. Where this
section and 4.4.1 differ, 4.4.1 governs.

**A harness's own sandbox is switched off** (revision 20; from the
harness-and-accounts design in mitzo-core). Codex CLI sandboxes each
command itself. Under the kernel's profile that fails: the nested
`sandbox-exec` is refused (`sandbox_apply: Operation not permitted`, exit
71) and the refusal is returned to the model as the tool's output
[captured, 0.171.0, per that design]. So a Codex manifest runs Codex with
its sandbox off and the kernel's containment is the only sandbox, as for
Claude Code. Its approval requests still arrive with the sandbox off
[captured, per that design]. The containment rows must be run with Codex
as the program, because what Codex's sandbox used to ask about (the
network, writes outside the workspace) is now refused only by the profile.

*Omitted from the public copy: the record of experiment 1 and of its three
terminal runs, in date order. Its outcome is the algorithm in section 4.4.1.*

Conditions from the report that become requirements [src]:

- The kernel runs the positive control as a start-up self-test, and refuses
  local sessions if it fails, because the check call and `sandbox-exec` are
  private or deprecated and could change with any macOS update.
- Marker files and the kernel's records sit outside every session's writable
  roots.
- Applying the profile inside the gate, rather than passing it on a command
  line, is recommended and ~~**not verified**~~ now run: the crate's
  self-test passes both ways on CI (section 4.4.1).
- ~~The fallback, if a macOS update breaks the self-test, is a privileged
  helper running each session under its own Unix user, which needs root.~~
  Revision 17, following an independent review: if the self-test fails, the kernel
  refuses local sessions, and **there is no automatic fallback**. A
  privileged helper that runs each session under its own Unix user is a
  possible later design. It needs root and a decision of its own.

### 4.4.1 The containment algorithm

New in revision 17, and normative. Revision 16 called containment "closed" on
the strength of the third terminal run. Two reviews disagreed, and both were
right about the experiment's prototype:

- One review: the run supports the mechanism for the escapes listed, on one Mac.
  It does not show that "stop, kill, scan" is safe against processes forking
  and exiting during the scan, an incomplete process list, or every
  identity race. No algorithm was stated.
- The other, from the experiment's source: the prototype listed processes, then
  inspected each, then checked membership. A process that forks and exits
  between the listing and its check is dead when checked, and its child was
  never listed, so the scan could return "none" while the session ran. It
  also tested membership only on processes it could inspect: 625 of 859 in
  the raw output.

The algorithm below is what version 1 requires. Its reference implementation
is the `mitzo-containment` crate, `crates/containment` in mitzo-core at
`2e16bd46` (merge `ab293acd`), and this text follows that crate's
documentation (`src/lib.rs`) [src]. If the two are found to differ, that is a
defect to resolve before a release, not something either side wins by
default.

**Membership.** Each session runs under its own Seatbelt profile. The profile
names a marker pair: two random files that exist, are read-only, and sit
together in a directory of their own under the kernel's marker root, outside
every session's roots. The profile allows reading one and denies reading the
other. A process is a **member** when the (private) check call says it is
sandboxed, may read the allow marker, and may not read the deny marker. Only
a profile naming both exact paths answers that way. A process cannot remove
its profile, and everything it starts inherits it.

Two facts about the check call shape the rest. It answers "deny" for a path
that does not exist. And for a process ID with no process, it answers like a
sandboxed non-member. Therefore:

- Both markers are verified before and after every scan: each exists, is a
  regular read-only file, and has the device and inode recorded at launch. A
  failed verification means **membership unknown**, never "no members".
- Every check on a process is bracketed by reads of its identity, and counts
  only when the same process instance answered both.

**Launch: the gated launch is the only sequence.** Each step runs only after
the one before. Each durable record is flushed before the next step. "Crash"
means the kernel dies right after the step.

| # | Step | Durable record | If the step fails | If the kernel crashes after it |
|---|---|---|---|---|
| 1 | Create the marker pair | The marker files | Launch refused; nothing exists | An orphan marker directory. Recovery removes it; nothing was spawned. |
| 2 | Record the **intent**: marker paths and identities | `Intent` | Launch refused. The markers are kept: with no intent recorded, recovery removes them as an orphan. | Recovery finds "intent only", scans, finds nothing, records quiesced |
| 3 | Spawn the trusted gate inside the profile | — | Session ended, outcome recorded | The gate's pipe from the kernel closes, and it exits without running anything. Recovery ends anything visible. |
| 4 | The gate reports **ready**: the profile is applied | — | A rejected profile, an early exit or a timeout: session ended | As step 3 |
| 5 | **Confirm** the gate is a member: it is the kernel's child, and its token, identity, check and token again all agree | — | Not a member, or cannot be identified: session ended | As step 3 |
| 6 | Record the **registration**: process ID, its version, its unique ID | `Registered` | Session ended | Recovery finds "registered"; as step 3 |
| 7 | **Release**: the kernel tells the gate to go; the gate runs the program and reports whether that worked | `Released` | The program failed to start, or the release could not be recorded: session ended | Recovery finds "released" and ends the session by membership |

Untrusted code runs only after step 7, so only after membership was confirmed
and recorded. The kernel must itself run outside any sandbox, because a
sandboxed process cannot apply a profile. The marker root and the kernel's
records sit outside every session's read and write roots. The gate binary
sits outside every write root, and the session can read and run it: it has
to, because the gate is started under the session's own profile. Revision 17
said the gate was outside every read root as well, which was wrong.

**Ending a session.**

1. **Census.** Verify the markers. Take one snapshot of every process ID.
   For each: read its identity, check membership, read its identity again.
   A listed process is **unsettled** if it vanished, changed identity, failed
   the check or could not be inspected, or if it is a zombie that the
   previous scan had not already seen as a zombie (it may have exited after
   the snapshot, having forked). Verify the markers again.
2. **Freeze.** For every member not already frozen: get its audit token;
   confirm identity and membership on that same instance; send the stop
   signal through the token; wait until it shows as stopped. Then repeat the
   census. The freeze **closes** when one census has nothing unsettled and
   every member it lists was frozen and stopped before that census began. At
   that snapshot no member could run, so none can have been created since.
3. **Kill** every frozen member through its audit token. A token cannot
   reach a later process that reused the process ID.
4. **Confirm.** Repeat the census until it is clean (next paragraph) for the
   required number of scans in a row. A member that was never frozen sends
   the algorithm back to the freeze, a bounded number of times.
5. **Escalation.** If steps 2 to 4 run out of time, or the freeze keeps
   failing to close, every member is killed through its audit token the
   moment it is listed, for a bounded time. If that empties the session,
   step 4's clean scans are still required.

**The clean-scan condition.** `session.quiesced` is recorded only when the
required number of consecutive scans each verified both markers before and
after, listed the processes in one snapshot, found no member, and had nothing
unsettled. Why that is enough: only a member can create a member, so if no
member existed at the snapshot, none can exist after it. The freeze exists to
reach that state, not to prove it. A process that forks and exits between
the snapshot and its check cannot produce a clean scan: it was listed and
then vanished, which is unsettled.

**Processes that cannot be inspected, and failed listings, never count as
absent.** A failed or possibly cut-short listing is retried until the
deadline. A process of the kernel's own user that cannot be inspected or
checked makes the scan unclean. Processes of other users refuse inspection,
and a typical Mac has a couple of hundred. Members run as the kernel's user
and cannot become another, **provided** the profile denies running setuid
and setgid programs. The kernel must make it so before every launch (section
4.6): the crate applies that deny only when the caller asks for it, and its
launch does not (section 11.5). The row that tests it asks for it. So such a
process is a non-member unless the membership check itself says it is a
member, in which case it cannot be signalled and the scan is unclean.

One case does count as absent, and revision 17 did not say so: a process of
another user whose membership check itself fails is counted and the scan
stays clean. "Another user" is inferred from the permission error alone;
no user ID is read. CI saw none of these.

**Outcomes and bounds.** The result is `quiesced`, with the scans taken and
the members killed, or `unavailable`, with a reason: a marker fault, a
deadline passed in a named phase with the last obstacle, or members that kept
appearing after the kill. Frozen members are killed before returning. The
defaults are 10 seconds for steps 2 to 4, 250 ms to see one process stop,
5 ms between scans, 16 returns to the freeze, 2 clean scans in a row, and 10
seconds for escalation [src, `EndPolicy::default`]. The confirm after
escalation has its own bound of up to 5 seconds, so the worst case is about
25 seconds. "In a row" has one exception in the code: in the first stage a
failed listing between two clean scans does not reset the count; each clean
scan is still valid by itself. An `unavailable` session
keeps its markers, and recovery tries again. **`unavailable` is not a safe
resting state** when members may still be running: the kernel must tell the
owner, naming the session and its marker directory, so that a person can act
(row S6).

**Recovery.** After a restart, holding the lock, before any launch: end every
session that has a durable intent and no recorded quiescence, by membership,
whichever step it had reached (intent only, registered, released, earlier
found unavailable, or records that contradict each other but still name a
marker pair). Remove marker directories that no intent names. A session
whose marker record cannot be used stays unavailable. This is step R1.

**Start-up self-test.** At every kernel start, with real gated sessions: the
kernel is not sandboxed; a profile the sandbox rejects starts nothing and
leaves nothing; a gated session is recognised, with exactly its two
processes; with a decoy session running, each pair matches only its own
processes and an unused pair matches none; a pair with a missing marker
reports membership unknown; ending the session quiesces it while the decoy
survives. The kernel refuses local sessions unless all of it passes. That
refusal is the kernel's duty: the crate's launch checks neither the
self-test nor the lock.

**Assumptions, stated and not proven.**

Both reviews of revision 17 found this list too short. The clean-scan
argument holds only if all of these do:

- One call that lists all processes returns a consistent snapshot. Two
  clean scans do not prove that.
- No launch can add a member after the stop begins. The kernel closes the
  session to new launches before it calls containment (row S4).
- Membership survives everything a member is allowed to do. A process
  cannot shed its profile, and every program it runs inherits it.
- A member cannot gain another user's identity (the setuid rule above).
- Nothing the profile allows can hand work to a process outside the
  session. The base allowances of section 4.6 have not all been probed for
  that.
- A process ID is not reused within one scan's few milliseconds. This could
  be detected, by treating a listed process that started after the snapshot
  as unsettled; the crate reads no start time.
- The private check call and the deprecated sandbox interfaces keep the
  behaviour the self-test checks. The self-test checks some behaviours, not
  all.

**Fixes since merged.** mitzo-core pull request 13 (merged on 2026-12-10
as `4e387b8`) is reported to change four things in
this section: an uninspectable process is excused only if its real user ID
shows it belongs to another user; a failed listing resets the count of
clean scans; reuse of a process ID is detected from start times; and the
setuid deny and the protected records become mandatory in launch. This
section describes the code at `2e16bd46`. From `4e387b8` on, the four
differences it fixes should no longer apply. The author saw the merge in
the history of `main` at `d5de85f` and has not read the change.

**The freeze is not what proves anything.** Revision 17 said that at the
freeze's snapshot "no member could run". The profile's own
`(allow signal (target same-sandbox))` lets a running member continue a
frozen one, and so could an unsandboxed process of the same user (section
4.2). Only the clean scans carry the guarantee. No false quiet follows from
this; the freeze just closes less often than it might.

**If an assumption is false and nothing notices, the result can be a false
`quiesced`, not `unavailable`.** `unavailable` is what happens when the
algorithm sees that it cannot prove quiescence. It cannot see a broken
assumption.

**A busy machine can make a healthy session `unavailable`.** Any process on
the Mac that exits between the snapshot and its check makes that scan
unclean.

**What was run** [run, GitHub Actions run 48175676734, job
`Rust (macos-latest)`, on mitzo-core `main` at `2e16bd46`, 2026-12-08; log
read by the author and by both reviewers of revision 17]. The runner was
macOS 26.7.2, build 25G332 [per a review]; the experiments ran on
the owner's Mac, macOS 27.2.1. The log ends "seatbelt tests: all 24 passed",
and a review checked every number below against it. The rows
apply real per-session profiles from an unsandboxed process, with no model
calls and no root. After each row, a sweep by run tag, not by membership,
checked that nothing was left.

| Rows | Result in that run |
|---|---|
| The self-test, with the profile applied by `sandbox-exec` and inside the gate (2) | Both pass |
| Escapes: plain, double fork, `setsid`, `env -i`, responsibility disclaim (5) | Each quiesced in 4 scans, 2 members killed |
| Escape: `nohup` (1) | `nohup` itself is refused under the profile: exit 127, "can't detach from console: Inappropriate ioctl for device". Its payload never ran. A close control, `nohup true` unsandboxed with piped output, exits 0, which points at the profile. A process ignoring the hang-up signal, in the same row, was contained. |
| A member tries to delete its allow marker | Refused; markers intact |
| Handing a job to launchd | Refused |
| Running a setuid program | Refused (`/usr/bin/at`: operation not permitted) |
| Signalling a process in another session | Refused; the other session survived. This is one terminate signal to one process. Signals to a group, and stop and continue signals, are not measured. |
| Network | The relay port was reached; another loopback port was refused |
| Fork bomb, bounded at 2^7 processes | 128 processes before the end; quiesced in 12 scans, 79 members killed. The other 49 died of something else, and the test does not say what. A review suggests the system's signals to a stopped, orphaned process group; if so, that is another exception to the assumption that nothing outside continues or ends a member. Not verified. |
| Churn, with children that detach | Quiesced, 26 members killed |
| Fork-and-exit chain | The first stage ran to its 10-second deadline (10.07 s); that the freeze never closed is inferred, since the log does not print the phase. Escalation then emptied the session in 7 scans and 11.6 ms, and the clean scans followed. Nothing tagged was alive at once or 5 seconds later. A delayed quiescence, and a true one. |
| The kernel's own marker is replaced | `unavailable`, reason "marker replaced". Never "no members". |
| The kernel crashes after each of the 7 launch steps, then recovers (7) | All recovered. Untrusted code had run only in the last case, after release. The first case left an orphan marker directory, which was removed. |

Notes on the evidence:

- **The fork chain** is the case a review predicted would produce a
  false quiet. It produced a slow, true one. The test would also have passed
  on a bounded `unavailable`. The escalation is reported as
  taking 6 to 12 ms across runs; the author read one run. `unavailable` is
  what is left when escalation also fails or a marker is at fault.
- **`nohup` is a usability limit, not a containment gap.** Commands that use
  it fail inside a session. Experiment 1's "nohup" escape was ended under
  that experiment's profile, which had no process-information deny; both
  results are true of their profiles. The sandbox log shows four denials for
  `nohup`, one of them `process-info-pidinfo` from the version 1 rule. Which
  one causes the failure has not been isolated.
- **Recovery defects.** The automated review of the crate's
  pull request is reported to have found four, all fixed before the merge: a reused session ID,
  journal rollback, exposure of protected paths, and a lifecycle that was
  inconsistent and then quiesced. The author did not read those threads.
- The crate's unit tests run the same algorithm against a simulated process
  table, on any platform: churn, forks in flight, reuse of a process ID, the
  fork chain, failed listings and checks, members that cannot be inspected or
  stopped, and marker tamper [src, pull request 2's description; CI passed].

**What this is.** The algorithm is specified. A reference implementation
passes the rows above on GitHub's macOS runner. An adversarial chain delayed
quiescence and did not fake it. A review of revision 17 read the
code and confirmed that `quiesced` is returned from two places only, both
after the required clean scans, and that recovery, failed launches and the
self-test all go through the same path. **It is not a proof.** It rests on
the assumptions above, on private interfaces, and on runs on one runner
image and one Mac, of different macOS versions. When the algorithm sees that
the proof cannot be made, the outcome is `unavailable`, and that is by
design.

### 4.5 Stated direction: a separate sandbox backend

*Omitted from the public copy: the stated direction and the record of
experiments 4 and 5. Decision V4 in section 8 records the outcome: version 1
uses the local macOS sandbox.*

### 4.6 The launch manifest and admission conditions

New in revision 17, corrected in revision 18. Whether one session can read
another's data depends on the whole composition, not on four rules added to
an assumed profile. So version 1 names the composition and tests it as one
thing. Both reviews of revision 17 found that its description of the profile
did not match the profile builder, and that it disclosed one of several base
allowances that reach across sessions. Those are corrected here, and the
differences that are defects in the code are listed in section 11.5.

**The launch manifest** is a versioned document with a digest.
`session.opening` records that digest (rows S1 and S8), and a release is to
be tied to it (section 7). It fixes, completely:

- **The harness:** `harness {kind, version, digest}`, and the
  **capabilities** this manifest relies on, from a closed list: `steer`,
  `native_resume`, `resume_across_accounts`, from revision 28
  `resume_across_models` and `resume_across_levels`, `sub_agents`,
  `in_band_tools`, `reports_usage`, `reports_compaction`,
  `interrupt_stops_tools` (row T4), and its gate
  routes (`hook`, `permission`). The kernel refuses a command that needs a
  capability the session's manifest declares off (`unsupported`, section
  3.5). An installation can hold more than one admitted manifest, at most
  one for each harness kind. Revision 19 had one kind, Claude Code.
- **Arguments:** the flags of section 4.1, in full, and the harness's own
  permission setting (Claude Code's permission mode; Codex's approval
  policy and sandbox setting), which never changes (section 3.9).
- **The model and the level are choices, not fixed arguments**
  (`MAN-choice`; revision 28). The manifest lists, for each credential kind,
  its models, and for each model the levels it offers and which is the default.
  The lists are in the digest. Where an argument or a generated setting
  carries the model or the level, the digest holds `<model>` or `<level>` in
  its place, and the value is a launch parameter that must be on the list. So
  one manifest serves every choice it lists, and adding a model or a level
  makes another manifest, which is admitted again. The launch's relay lets
  through the launch's model and not the whole list. Claude Code 2.1.322 takes
  the level as an argument. Codex 0.171.0 takes it with each turn: the adapter
  sends the same one with every turn of an instance.
- **Timeouts:** every timer of the harness's own that covers a request the
  kernel may hold is set above the longest the kernel can hold it. The
  harness's timeout for a Mitzo tool call is above the approval expiry
  plus the provider deadline: the in-band call stays open while the owner
  is asked and then while the provider works, and the harness must not
  give up on a call the kernel still counts as in flight (section 5). Its
  timeout for a held hook or permission request is above the approval
  expiry. Where a harness timer cannot be set that high, the approval
  expiry is set below it instead. Revision 19 set only the tool timeout,
  and only against the provider deadline. Which timers the pinned
  versions have, and whether each can be set, is not verified (section
  9).
- **Session instructions:** the standing instructions a session starts
  with are a launch parameter. The manifest says how they are delivered,
  and `session.opening` records their digest. Version 1 loads no project
  settings (section 4.1), so nothing else brings them in. What they say
  is the application's affair.
- **What the harness shows** (revision 25): the settings that make it give
  live text, thinking and a sub-agent's text, and the window at which it
  compacts, which is the `window` of section 3.12. For Claude Code 2.1.322
  they are `--include-partial-messages`, `--forward-subagent-text`,
  `--thinking-display summarized` (K1; `updates` is its default when the
  option is left out) and the compaction window the launch already sets.
  The launch arguments are part of the manifest, so adding any one of the
  three makes a new manifest, which is admitted again. The last two also
  change what is asked of the model.
- **Environment:** built from nothing, never inherited. `TMPDIR` and
  `CLAUDE_CODE_TMPDIR` point at the session's own temporary directory. The
  model address is the session's relay and the key is the stand-in value,
  delivered however the harness takes them: two environment variables for
  Claude Code, a provider entry in the generated configuration and one
  environment variable for Codex. The launch never tells the harness
  which account kind is behind the relay.
- **Configuration and saved state:** a configuration directory private to the
  session. Nothing in the account's own configuration is readable. Caches and
  the harness's saved state belong to one session: they persist across that
  session's instances, so that it can resume, and no other session can read
  or write them.
- **Descriptors:** exactly the pipes the kernel created. Every other
  descriptor is closed before the gate runs the program.
- **Tools:** an explicit list, with each tool's class and marks (section
  3.11). By function, version 1's list is: read, write, edit, foreground
  shell, starting a sub-agent, and Mitzo's in-band tools, which include a
  read-only search (decision V8). It has no
  background shell, scheduling, remote trigger, notebook, web or workflow
  tools. The list is by function. The manifest maps each function to the
  harness's native name or names: Claude Code names its sub-agent tool
  differently in its init message and in the model's tool list [run,
  2.1.322, as reported]. The exact names are fixed when the mediation
  matrix below is run on the pinned version. **For a file edit the entry also
  says where the paths are** (`MAN-edit-paths`; section 3.11; revision 32), in
  one of two forms:
  the argument that holds the one path; or the argument that holds a list,
  with, for an entry of that list, where its path is and, if the tool can
  move a file, where the target is. A target that is absent or null means
  that the file is not moved. The path itself must always be there. The
  first form is written in the manifest exactly as before, so the digest of
  a manifest that uses only that one, such as Claude Code's, does not
  change. Codex has no read tool of
  its own and reads through its shell, so every native Codex call is
  effectful, and in Ask and Agent every read by Codex asks. The owner
  accepted that on 2026-12-11 (section 13.1, D7): the kernel does not
  parse commands to find the harmless ones. **A tool whose result can be larger than the result
  bound must offer a way to read a range**, because the kernel cuts a result
  at the bound and keeps only a digest of the rest (section 3.10).
- **The profile, as its complete text.** The manifest holds the profile as
  a **template**, with the template's digest, and a list of its
  **parameters**, each with the rule its value must obey: the marker
  pair's two paths (under the kernel's own state directory, named for the
  session and the launch); the session's executable, read and write roots
  (from the grant, resolved); and the relay's port (one loopback port,
  outside the quarantine of section 3.5; a session with network profiles
  has a second, the proxy port of section 4.7, and every rule this note
  gives for "the relay's port" holds for both). Nothing else in a profile
  differs between launches. Each launch records, in `session.opening`, the
  digest of the profile as rendered and every parameter value that is not
  already in that record, in the session's configuration or in the manifest
  (revision 25; before it, every value). The record is a control record of
  at most 2,048 bytes, and a session's network grant is in it too (section
  4.7.2), so a second copy of every root could make an open with long paths
  fail. A launch
  whose parameters break their rules is refused. Revision 18 said the
  manifest held "the digest of the whole rendered profile", which cannot
  be one value when paths and ports differ for every launch [an independent
  review of revision 18]. The profile is built by
  the containment crate's `AgentProfile` [src,
  `crates/containment/src/profile.rs` at `2e16bd46`]: `(deny default)`, a
  fixed base, the session's executable roots, read roots and write roots, one
  network rule, and then, last and in this order,
  `(allow signal (target same-sandbox))`, the marker pair's two rules and
  `(deny process-info*)`. **The kernel builds this profile itself.** Version 1
  does not use the sandbox runtime that the existing Mitzo uses.
- **Every base allowance has to be accounted for.** The fixed base allows
  more than revision 17 said, and more than revision 18's first draft
  listed: a review found about ten lines missing from the table.
  The table below is now every line of the base at `2e16bd46` [src, read by
  the author: the base rules and the Mach service list]. Each has to be
  either removed or justified, and probed:

  | Base allowance [src] | Can it reach another session's data? | Requirement |
  |---|---|---|
  | Reading file metadata, anywhere | Yes: whether a path exists, its size and times | Disclosed residual (section 4) |
  | POSIX shared memory and semaphores, not limited by name | **Yes.** Two sessions can pass data through a named segment, and a session can open any same-user program's segments. | Remove. If the pinned Claude Code needs one, allow only that name, and add a sibling probe. |
  | Mach lookups for distributed notifications and the notification centre | Yes, as a channel between sessions and to unsandboxed programs | Remove, or justify and probe |
  | Mach lookup for the launch-services daemon | Possibly: section 4.4 requires that launching applications be denied | Probe `open` and scripted application launches; remove if either works |
  | Read and ioctl on the controlling terminal | Possibly, if the kernel has one | The kernel runs with no controlling terminal; probe |
  | Reading `/opt/homebrew/etc`, `/private/etc`, `/Library/Preferences` | The first can hold tokens and keys | Narrow to the files the toolchain needs |
  | Process-list system values | Unknown whether the final deny covers them | Probe from inside a session |
  | Hardware properties, host name | No. A machine fingerprint only. | Disclosed |
  | Creating processes (`process-fork`) | No, but it is what a fork bomb uses (section 3.8) | Needed; disclosed |
  | Reading user preferences (`user-preference-read`) | Possibly: preferences can hold tokens | Narrow or remove; probe |
  | ioctl on `/dev/null` | No | Disclosed |
  | Mach lookups for logging (`logd`, `system.logger`) | A session can write to the system log, which other programs read | Justify and probe |
  | Mach lookups for directory services (`opendirectoryd.libinfo`, `opendirectoryd.membership`), `bsd.dirhelper`, fonts (`FontObjectsServer`, `fonts`), `lsd.mapdb` and `PowerManagement.control` | Not known | Each removed, or justified and probed |

- **Roots.**
  - Read roots are the session's workspace and the toolchain it needs, each
    named. An executable root is also readable. They never include the home
    directory as a whole, another session's roots, credential files, the
    Keychain's files, the kernel's data directory or the marker root.
  - Write roots are the workspace and the session's own temporary and
    configuration directories. None may be, contain or sit inside a shared
    temporary directory, including the per-user one. The write roots are the
    same in every mode: from revision 19 Ask has no profile of its own
    (section 3.11).
  - **The workspace is a clone that belongs to the session, and its `.git`
    is writable.** The agent commits locally with plain `git`, with no tool
    in between. In return, **nothing outside a sandbox ever runs Git in
    that workspace**: hooks and configuration that an agent wrote must
    never run with the owner's rights. The kernel and the application read
    a session's repository only from inside a sandbox, or not at all.
    Publishing leaves through the relay, from inside the session (section
    4.7). Contract 7.5 kept `.git` out of the write roots; this replaces
    that for version 1. Asked for by the capability audit.
  - **Paths are resolved by the kernel** when the manifest is built. The
    builder checks paths as text and requires them already resolved [src].
    The profile contains the resolved paths. So does the manifest's digest,
    for the paths the installation configures; what belongs to one session
    or launch is a parameter (above) and is in no digest of the manifest.
  - **Two paths are in the digest by role** (`MAN-role`; revision 25; K4),
    because they differ between Macs and the manifest is the same. Without
    this the suites could only admit the manifest of the Mac they ran on.
    - **The harness's program**, as `argv[0]` and as its entry among the
      executables, is in it as `<harness>`. What identifies the program is
      `harness {kind, version, digest}`. The kernel checks the file against
      that digest at start and before every launch, and a launch whose file
      does not match is refused.
    - **The developer tools' programs directory**, `usr/bin` under the
      directory that `xcode-select -p` names, is in it as
      `<developer-tools>/usr/bin`. The kernel resolves that directory itself
      at start, and gives the role only to an executable root that is equal
      to it. The digest does not identify the programs inside, as it does not
      for `/bin` and `/usr/bin`.

    Every other executable or read root that the installation configures is
    in the digest as its resolved path. So adding or changing one makes
    another manifest, which has to be admitted again. Each launch records
    both real paths in `session.opening`, with the digest of the profile as
    rendered.
  - **No session can write a toolchain, executable or protected root.** That
    is what stops one being replaced after it was resolved. An unsandboxed
    process of the same user still can (section 4.2).
  - **What the builder refuses** [src]: a profile whose read or write roots
    contain the marker root, and one whose write roots contain the gate.
    Corrections to revision 17: the gate binary is always readable and
    runnable by the session, and is checked against write roots only; and the
    kernel's records are protected only if the caller lists them. So the
    kernel must list them, every time.
- **No session can ever read the kernel's log.** This is a required property
  of every profile, not only a consequence of the roots above. Each record in
  the log carries a random value chosen for that log, and that value is the
  only thing that stops an agent forging something that looks like a record
  inside the bytes of a payload it controls [reported
  from the journal work, mitzo-core pull request 17; not read by the author].
  A session that could read the log could read that value. A forged record
  would make recovery refuse the log for good (step R0), which stops the
  kernel for every session. So the log, like the marker root, is outside
  every read root and every write root, the kernel lists it as protected at
  every launch, and the sibling probes below must try to read it.
- **Setuid and setgid programs.** Before every launch the kernel scans each
  executable root and denies each such program by name. This is mandatory.
  The crate makes it optional today (section 11.5).
- **The relay:** its provider, which must be the model API its harness
  speaks; its named request profile; the credential kinds a session of
  this manifest may be opened with, each with its models; and its
  further profiles and their policies and lists, each naming the client
  versions it was recorded from (sections 4.3 and 4.7). Only the named
  policy profile widens a session's
  model policy; the relay's free-form widening flags are not used.
- **Containment:** its time bounds (section 4.4.1).
- **The approval hold it was admitted with.** Suite 4 holds an approval
  for a stated time. The manifest records that hold, and it caps every
  approval expiry of the manifest's sessions. The default and per-tool
  expiries are the installation's configuration, not part of the manifest
  (section 3.8). The manifest also sets the expiry for an R approval
  (section 4.7.1), within the same cap.
- **From revision 22, for network:** the shell timeout `T_shell` and
  margin `M` (section 4.7.5); each profile's caps (section 4.7.2) and
  protected-ref default; and the npm launch environment (section
  4.7.6).

**Admission.** A manifest is admitted, for a release and again whenever it
changes, only when that same manifest passes all of the following together:
on its pinned harness version, on macOS, with no model calls (a scripted
stub answers as the model, in the dialect of the harness's model API).
**The suites are written once and run for any harness** (mitzo-core, crate
`mitzo-admission`): they drive the neutral adapter interface, name tools
by function, and take what differs from the manifest and the harness's
descriptor. A check reports pass, fail or **not applicable**, and may
report not applicable only for a capability the manifest declares off. A
manifest that claims a capability its harness lacks fails.
**The release gate is the `claude-code` manifest passing all eight with
no check not applicable.** A `codex` manifest is admitted by the same
suites, separately (decision V16). The "state" column below is revision
19's, as of 2026-12-09, for Claude Code; revision 20 did not re-check it.

**Who protects the suites** was decided by the owner on 2026-12-11 (section
13.1, D11): both ways, the paths first. Neither is in place yet. Section 7
protects the judge: its paths need the owner's approval to change, and it
runs from the default branch at a marked revision. Nothing equivalent is
said of these eight suites. They are being built in ordinary crates of
mitzo-core, where one pull request can change the kernel, change a suite
and pass it. So the suites' paths go under the owner's review, each
change its own pull request; and then the gate runs the suites as they
stand at the pinned judging revision, against a protected list of
required checks and a protected workflow, so that a candidate cannot
choose which checks count. Until both are in place, **the suites are
development tests: passing them is evidence, not admission.** One rule
holds with it: the judge does not depend on a crate of the candidate for the
neutral adapter set. That vocabulary is defined as a schema under the
protected paths, and the candidate's crate implements it.

| # | Suite | What it shows | State on 2026-12-09 |
|---|---|---|---|
| 1 | Containment rows (section 4.4.1) | Membership, escapes, refusals, crash recovery | Pass on CI at mitzo-core `2e16bd46`, under the crate's profile, with test programs and not Claude Code |
| 2 | Relay rows, model profile (section 4.3) | The request policy, refusals, the budget, no secrets in logs. **From revision 24** (`RELAY-key-back`), against the stub, for each provider and credential kind: a 401 that quotes the credential in its body or a header, whole or masked, reaches the harness only as the relay's fixed text; so does a 400, a 403, a 429 and a 500 that holds the whole value, eight characters in a row of it, or its last four; so does one over the size and one with an encoded body; and a clean one passes unchanged, byte for byte. After each, no part of the credential is in the log, the relay's access log or a diagnostic. **From revision 26** (`ENROL-in-use`), against the stub: a session that is running when its key is replaced, and one whose key is removed, go on with the credential they were launched with; the next launch after a replacement reaches the stub with the new one only; the next launch after a removal ends `credential_unavailable` and reaches nothing, and from revision 27 that is run with a view that does not show the removal yet; with one that does, the turn is refused `account_missing` and nothing is launched. **From revision 34** (`ENROL-address`), against two stubs, one at the account's address and one at the harness's: for each gateway kind, every request reaches the first with the key in that kind's header, in no other, and without the OAuth beta flag, and nothing reaches the second; the same after the key is replaced, and for a key added from a client as for one added at the Mac. An address for the label in the configuration, a file with no address, and a provider's own host each launch nothing, and nothing reaches either stub. Each way of adding is refused without an address, with one line of each row of the rule's table (among them `127.1`, `10.0x1`, and each provider's own host with a dot at the end and in capital letters), with an address not in its one form, and with each prefix the rule names; and a client's for another kind with an address. After each nothing is saved. A value with the plain `sk-` is taken by both gateway kinds and still refused by both Anthropic kinds. | Pass on CI at `2e16bd46`, against a stub upstream. The test behind the Claude Code policy profile is marked ignored, so CI does not cover that profile's content. |
| 3 | Network rows (section 4.7) | `git`, `gh` and `npm` work from inside a session through the relay, with every write gated. The first rows, for reads: with no session certificate authority TLS is refused, and with it TLS succeeds; a certificate outside the authority's name limit is refused; the proxy target, the TLS name and the HTTP host must agree; `git` clone, fetch and ls-remote; `gh` REST and GraphQL reads; a redirect followed without the token; `npm ci` and `npm audit`; and every push and API write refused while the relay's write rows do not exist. The rows for gated writes come with those rows. **Section 4.7.7 lists the suite in full, each row tracing to an invariant: eighty-four rows from revision 22, and five from revision 25 for a write at a stop (`REL-stop`).** | Designed (revision 22); not built |
| 4 | Mediation matrix (sections 2, 4 and 4.1) | **From revision 25:** a call made by a sub-agent, and one made by a sub-agent's own sub-agent, each carry the right `parent`, on each gate route. **First: the in-band route**, which was first observed on 2026-12-11 against a stub and without the profile (section 2). Every gate route the manifest claims, for each function on its list: every tool reaches the gate before its effect, with a witness outside the harness. Deny, no answer, a disconnect and a kill all fail closed. One tool call makes one operation of its own. An "allow" to the hook for a Mitzo tool executes nothing but delivery to the kernel. **An approval held for the manifest's approval expiry in full still works, once for a native tool and once for a Mitzo tool**; revision 19 said "for minutes". A manifest admitted on a shorter hold has its approval expiry capped at that hold. For a manifest that declares `interrupt_stops_tools`: a command interrupted while it runs does not go on to finish. For a Codex manifest: any approval policy but `untrusted` is refused. **From revision 32, for an edit tool whose entry names a list:** one patch that adds, changes, deletes and moves files inside the write roots reaches the kernel with every path, and does all of it when allowed; the same patch with one path outside, and one that moves a file from inside to outside, are denied and change no file, inside or outside. A resumed session is still mediated, and it starts with no queued input: a steer left in the old instance is not replayed. For steering: every input's identifier comes back in the adapter's events; a steer written while a tool runs is reported completed before the turn's result; one written after the reply's content starts a turn of its own; and an interrupt lists a queued steer as still queued. If the resume check fails, the manifest is admitted only with steering turned off. **From revision 24, a call at the call limit** (`LIM-call-size`), on each gate route the manifest claims: a call whose canonical operation is exactly the limit reaches the kernel whole, once for a native file write and once for a Mitzo tool, with the digest a witness outside the harness computes from the same arguments; it is held for approval, approved, and the bytes written, or received by the provider, are the bytes sent. One byte more is denied `too_large`, has no effect, and the turn goes on. A manifest that cannot show this on the pinned version is not admitted with that call limit. **From revision 28** (`MAN-choice`, `RUN-change`), against the stub: for each model and each of its levels on the manifest's list, the requests of a turn carry that model and that level; with no level named they carry the default; and for each of `resume_across_models` and `resume_across_levels` that the manifest declares, a chat that is resumed after the change sends its earlier messages with the new value, and is still mediated. A stub cannot show that a provider accepts messages saved under another model, so `resume_across_models` also needs one run on a real model for each direction it is declared for, which the owner allows first | Ran once, on 2.1.272, without the profile, from experiment 2's client and a stdio MCP server. Not run on the pinned version. |
| 5 | A full session | A turn over the harness's own protocol with a gate request and an in-band tool, through the relay, under the profile, ending quiesced. Every event that launch and turn produce fits the closed list of section 3.12. And a session long enough to compact: the compaction is carried as content and the session is not stopped (section 3.12). For a harness whose handshake has more than one step: the first step succeeds, a later one fails, and the session stops by row S3 with no gate opened and no prompt written. **From revision 25**, for each harness, as far as its manifest claims it: live text appears before its finished piece and is equal to it; a turn stopped in the middle of a text keeps that text, marked `cut`; a model connection that drops in the middle leaves no half piece in the log; a sub-agent's text is under its call; thinking is recorded and its signature is not; and the context in use is the last main request's and not a sub-agent's or a turn's total. | Not run. The crate has a terminal script for a `claude -p` turn under the generated profile against a stub; the author has no record of its result. |
| 6 | Hostile surroundings | A plugin, a settings file, a hook, an MCP configuration and a credential helper, planted in the account's configuration and in the workspace, do not run. An extra inherited descriptor cannot be used. What is planted is listed for each harness; for Codex: a configuration file, a hook, an exec-policy rule file, an MCP configuration, instruction files in ancestor directories, plugins and a saved login. For Claude Code the suite must also show what its built-in plugins can run (section 4.1). | Not run |
| 7 | Sibling probes | From inside one session, each of these is refused, each with a positive control: another session's files, temporary files, configuration, caches and saved state; its relay; its processes; signals to it, including group, stop and continue signals; named shared memory and semaphores; each Mach service the base allows; the credential files and Keychain items of every harness kind, whatever kind the probing session is; the kernel's records, its socket and its callers' credentials (section 3.6). And one history: a session is abandoned with a process still running, the kernel restarts, and a new session opens; the new relay is never given the old port. | Run piecemeal across experiments 1 and 3 and the crate's rows, under different profiles. The crate's signal row sends one terminate signal to one process. Shared memory and Mach services have never been probed. |
| 8 | Refusal to start | If any required restriction cannot be applied, the self-test fails, or the harness binary's digest is not the manifest's, no session starts. **From revision 25** (`MAN-role`): a harness file that is changed after the kernel started is refused at the next launch; an executable root that is not the developer tools' own directory does not get its role; and another executable or read root gives another digest | The self-test passes on CI. The crate's launch does not itself check the self-test or the lock; the kernel must (section 4.4.1). The rest is not run. |

**No manifest has passed all of these, and suite 3 is not built yet.** That
blocks any release that carries real sessions. It does not block writing the
judge, which drives scripted harnesses and providers.

**A prototype may carry the owner's own sessions before suite 3 exists**
(decided by the owner on 2026-12-11; section 13.1, D3). It is an exception
he accepts as the owner, for his own chats, on three conditions. The
manifest has passed every suite but suite 3. Its sessions have no network
but the model relay: no proxy port and no network profile, so nothing a
session does can write to an outside system through the relay. That is
a limit on the network a session reaches; Mitzo tools still act through
their providers, under the policy of section 3.11, as in any session. And it is
marked a prototype in the manifest, so that no release is ever tied to
it. It does not move the release gate: a version 1 release still needs
all eight. Until the protection decided under D11 is in place, "has
passed" means what the paragraph above says: evidence from development tests, which is what the owner is
accepting. Revision 20's earlier commits said a prototype was not an
exception.

**A network prototype** (revision 22, from the owner's decision 4 of
2026-12-22 in the MVP plan, as he changed it on 2026-12-26: decision V20,
G1). A second exception, also for his own
chats only: a prototype manifest may carry a network profile once it
has passed **suite 3 in full and every other suite**, as development
tests, for that exact manifest. **Its writes follow the policy table of
section 3.11 in full**, as a release's do: in Auto, `R-push`,
`R-pr-open`, `R-pr-write` and `R-pr-review` are not asked, and
`R-push-delete`, `R-push-tag` and `R-pr-other` are. Decision 4 first said
that every write asks in a prototype; no manifest setting for that
exists. Merge,
ruleset and secret routes stay refused (section 4.7.2). It is marked a
prototype, and no release is tied to it. It does not move the release
gate. What runs unasked as a result is set out in section 4.7.2 ("What
this adds up to in Auto").

**Codex is mediated by its approval requests, under the `untrusted`
approval policy only** (revision 20; from the harness-and-accounts design
and its captures on 0.171.0, against a stub and without the profile).
With Codex's sandbox off, every command asked first, a directory listing
included, and every patch asked before the write, inside the workspace
and outside it. `accept` runs it; `decline` does not; an error answer is
treated as a decline; no answer waits. Under `on-request`, and under the
`granular` policy with every flag set, nothing asked. So a Codex manifest
whose approval policy is not `untrusted` is refused, and suite 4 must
show it. A pre-tool hook is not a gate on Codex and is not used: once
trusted it fires before the effect for every tool, but a handler that
fails or runs past its time limit fails open, and the tool runs. An
earlier commit of this revision left this open and kept a hook as the
fallback. None of it has run under the profile, and the author of
revision 20 has not read the captures.

**What a Codex patch is judged by** (revision 32). Codex's request to apply a
patch names no file. The paths come earlier, in the message that starts the
patch, as a list with the path, the kind and the diff of each file [src,
fixtures]. The adapter joins the two and reports one call with that list. The
kernel trusts the list as it trusts every report of a harness, and the sandbox
is what stops a write that was not reported. So the adapter, which knows the
pinned version, must not pass on a list that it cannot vouch for
(`HARN-edit-list`). It reports the list as `null`, which section 3.11 denies,
when:

- it has no list for that request, as it does now;
- an entry has a kind, or a member that is not null, which no capture on the
  pinned version has shown. To be in Codex's schema is not enough. A new way to
  name a second file must not go by unseen;
- **an entry says in any form that the file goes somewhere else, and the admitted
  manifest does not name the place of that target.** So no patch that moves a
  file is allowed until a capture has shown the form and the manifest names it;
- Codex has sent any change to the patch after the message that started it
  (`item/fileChange/patchUpdated` in the schema). There is no exception: the
  adapter does not pass on the changed list;
- the request asks for more than this one patch: its `grantRoot` asks to allow
  writes under a directory for the rest of the session. No approval of one call
  can give that (section 3.11).

A change to the patch that comes **after** the adapter has reported the call is
never a second proposal and never changes the first. While the call has no
answer, the adapter reports that the harness withdrew the request, so it is
cancelled and answered with a deny (row 10; row 29 if an allow is still in the
gate). Once an allow was written, what runs may not be what was allowed, and the
adapter reports a violation (row 26).

### 4.7 Network work from inside a session

**Decided by the owner on 2026-12-09 (decision V6):**
network work has to work in version 1 from the start, with a proper
architecture and no interim route. In his words, `gh` is "like 80% of the
work". That decision stands and nothing below defers it.

Revision 17 answered it with a design written in an hour. Both reviews of
that revision found the direction right and the design not buildable. This
section keeps the direction, states what the reviews showed, and puts the
open questions in the order they have to be answered. **Sequencing the
specification behind three experiments is not deferring network work:
version 1 does not ship until admission suite 3 passes (section 4.6).**

**The direction, which both reviews accepted.**

1. **One door.** A session's only network is the kernel's relay for that
   session. No DNS and no general proxy.
2. **Native clients.** The agent runs `git`, `gh` and `npm` as it always
   does.
3. **Credentials stay outside the session.** The session holds only a
   stand-in.
4. **Writes are enforced by the kernel, not by cooperation.** A request with
   an effect is held, decided through the transition table as a K operation,
   and forwarded only after its dispatch record is durable.

**What revision 17 got wrong.**

- **"Reads are policy" hid two things.** Every request discloses something
  to whoever receives it: a fetch sends object IDs the client chooses, an API
  read carries query text, an `npm` request names a package. And a GitHub
  route does not decide which repository is reached: a GraphQL query can
  name any object the token can see, and many REST routes carry no
  repository in the path. So a read through the relay is an approved
  disclosure to the named provider, exactly as a model request is, and
  **which repositories a session can reach has to come from the token**, not
  from parsing.
- **"Told apart by route" is false for GraphQL.** There is one route. Telling
  a query from a mutation needs a parser, one request can carry several
  mutations with different targets and tiers, and a mutation's name does not
  give its target.
- **A relay request has no turn.** Row 1 needs the proposing instance and the
  running turn. A relay request comes from some process in the sandbox. A
  shell command can leave a detached child that sends a request during a
  later turn, so the turn cannot be inferred from when the request arrives.
- **It does not fit the relay as built.** The crate has one upstream, four
  routes, one credential shaped for the model provider, whole bodies held in
  memory up to a cap, a short read limit, every redirect refused, nowhere to
  hold a request, and a one-way pipe to the kernel [src, per a
  review]. "Further profiles on the same relay" is a redesign of its request
  pipeline.
- **"The remote ref now points there, so the push completed" claims too
  much.** Another actor may have produced that state, a push of several refs
  can succeed in part, and a deletion needs different evidence.
- **Holding a client during an approval was not thought through.** Claude
  Code's own shell timeout can kill the client first. An approval must never
  send a request whose client has gone.

**The design as it now stands.** Each item is a requirement. Items marked
(E) wait for an experiment below.

- **Agents act on GitHub as themselves, never as the owner.** The credential
  a session's GitHub profile uses belongs to a separate principal: a GitHub
  App or a bot account. It is never the owner's own token. Keeping his token
  inside the relay would stop a session reading it and change nothing about
  what GitHub sees: every push and merge would still be him, with
  administrator rights, and the relay's route list would be all that stood
  between an agent and an admin merge. Three rules
  follow. Enrolment states the credential's kind, and a kind that can carry
  administrator rights is refused for a session's profile. The agent
  principal cannot approve its own change, which is what makes code-owner
  review mean something. And merge, ruleset and secret routes are refused
  by the profile, not merely put in a high tier, until the owner decides
  otherwise.
- **The token model (E1).** Each session gets a GitHub token that can reach
  only the repositories its grant names, with only the permissions the grant
  gives: an installation token of that GitHub App, issued for that session.
  The relay's own checks are then a second line, not the only one. The relay
  still holds the token; the session never sees it.
- **Upstream profiles are versioned request grammars.** A profile lists the
  exact requests it supports: method, route, parameters, headers, and for a
  body its grammar. For each it says how the target repository is extracted
  and checked, what is disclosed, how it is classed, and how the response
  is handled. Anything not listed is refused. That includes GraphQL
  documents the profile does not recognise in full, and git capabilities it
  does not support. "The GitHub API" in general is not a profile; the set of
  requests that the real `gh`, `git` and `npm` workflows make is.
- **One proxy port for all three clients, with their addresses
  untouched.** `git`, `gh` and `npm` are pointed at one relay port as an
  HTTPS proxy. The relay ends TLS with a certificate authority made for
  that session, and picks the profile from the host the client asked
  for. Any other host is refused. The host named in the proxy request,
  in the TLS handshake and in the HTTP request must be the same, or the
  request is refused. Each profile still has its own credential and
  policy. Revision 18 gave each profile its own port. The experiments
  showed why that fails: a git remote rewritten to a loopback address is
  no longer recognised by `gh` as a GitHub repository [run].
  Only the SSH forms of a GitHub address are
  rewritten, and only to `https://github.com/`.
- **Redirects** are followed by the relay itself, only to hosts the profile
  lists, and without forwarding the token. CI logs, release assets and
  archives all redirect.
- **Every operation record has an owner field now: `turn` or `session`.**
  Every operation in today's table is turn-owned. A relay operation will be
  session-owned. The field is in the record from the start, so that the
  relay's rows arrive as new rows and not as a change to the shape of the
  reference model. For a session-owned operation: row 1's guard and
  revalidation do not ask for a running turn; row 10 cancels it when the
  session stops, not when a turn ends; the recovery hold counts it under
  case (a), and under case (b) whenever it is `failed`; and it is paid for at
  row 1 like any other. Asked for by a review of revision 18.
- **A relay operation's identity and owner.** A relay operation is keyed on
  the relay's own request ID and belongs to the session, not to a turn. It
  can name the shell operation that was running, as information only. What
  it may do is decided by the session's grant and mode at the time of
  dispatch. Row 1's turn guard does not apply to it. Revision 20 reserved
  its rows; revision 21 specifies them (section 4.7.1, rows W1 to W8 (with W1a, W2a, W6a and W6b)).
- **What an approval binds.** The method, the canonical target, the headers
  that matter, the digest and length of the body, the grant revision, and the
  preconditions that will be enforced (revision 22 states, in place of
  "the grant revision", the grant as `session.opening` records it, and the binding and
  the two checks at dispatch: section 4.7.3). To bind a body, the relay receives it
  in full into bounded storage and freezes it before the approval is raised.
  It never streams a body upstream while still deciding.
- **A client that goes away.** If the client disconnects before dispatch, the
  operation is cancelled (row 10) and an approval that arrives later is stale
  (row 11). A retry is a new request and a new operation, and is decided
  again. Nothing a retry does can skip revalidation or resend a write whose
  outcome is unknown.
- **Where shell asks, a push is asked twice**: once as the shell command,
  and once as the relay effect it causes. The second ask is the one that
  shows what will actually be sent, and it is the only one that
  authorises a network effect. E3 showed that the client waits, so the
  second ask can happen while the shell command is still running. It
  stays two asks: one ask would need the shell command allowed unasked,
  and the kernel cannot justify that from a command's text.
- **A push** (git receive-pack) is classed from its command list, which
  arrives before the pack [doc, per a review]: each ref, its old and
  new object IDs, creation or deletion. A force-push cannot be told from the
  list, and "protected branch" is the provider's state, not a route; the
  token's permissions and the provider's own rules are what stop those. The
  profile supports only stated capabilities, and says what happens when a
  push of several refs succeeds in part.
- **Reconciling a write.** Three things are kept apart: a verified result of
  this operation, read from the provider's own answer to it; an observation
  that the remote is now in the state the operation wanted; and outcome
  unknown. Only the first reconciles an operation to `completed` (row 18 for K; rows W5 and W6a for R, revision 21).
  The second is shown to the owner, who can acknowledge the unknown outcome
  (row 19).
- **Ending TLS in the relay (E2)** is acceptable only inside a narrow
  boundary: the signing key never leaves the relay; the session trusts it
  only through its own process configuration and it is never installed for
  the system; the host the client asked for, the name in the TLS handshake
  and the HTTP host must agree; upstream TLS is verified; and tunnels to
  anything a profile does not name are refused.

**Three experiments before the profiles are specified.** The questions, as
revision 18 asked them; the results follow the table.

| # | Question | Why it comes first |
|---|---|---|
| E1 | Can a GitHub App installation token be issued for one session, limited to named repositories and permissions, quickly enough to use at launch? What does it cost in setup for a one-owner installation? **And two things revision 18's first draft left out:** such a token lasts about an hour [a reviewer's knowledge], so the relay has to be given new ones during a session, which section 4.3's "a credential is fixed for a relay's life" does not allow; and whoever mints the tokens holds the App's private key, which can mint a token for every repository the App is installed on. Where that key lives, and what limits it, is part of this experiment. | It decides whether the grant's repository list is enforced by the provider or only by the relay's parsing |
| E2 | How is `gh` pointed at the relay, and can it be made to trust a session-only certificate authority on macOS? Locally, `gh` 2.104 with a local GitHub host uses plain HTTP on port 80 and fails inside a repository whose remote is github.com; with a proxy setting it tunnels, so the relay must end TLS [run locally, per a review]. The worry was that `gh`, a Go program, would verify through the system and ignore certificate settings in the environment. It does not (below). | It ran first, because a failure would have changed the design for `gh` and gone back to the owner as a question about V6. **It passed, so no such question arises.** |
| E3 | Do `git`, `gh` and `npm`, run by the pinned Claude Code's shell tool, wait long enough for an approval? What does each do when refused or cut off? | It decides between holding the client and "refuse now, approve, retry", and the second needs a rule for matching the retry |

**Where each stands.** They ran on 2026-12-10, against
loopback stubs only: no real GitHub, no real npm and no model call. The
report is not public. The author read it
in full and re-ran nothing.

| # | Result | Still open |
|---|---|---|
| E2 | **Passed** [run]. `gh` 2.104 (built with Go 1.27.4) trusts a session-only certificate authority given by `SSL_CERT_FILE`. `git` needs `GIT_SSL_CAINFO` and `npm` needs `NODE_EXTRA_CA_CERTS`. Nothing goes in the Keychain. The authority can be limited to GitHub's and npm's names, and all three clients enforce the limit. Native `gh` works, and no Mitzo tool is needed in its place. | The run was direct, not from Claude Code's shell under the session's profile. A `gh` built with a Go that ignored the setting would fail closed, with a TLS error; an admission row has to show that for each pinned version. |
| E3 | **Partly** [run]. `git` and `gh` each waited 105 seconds for a held request and then completed; nothing timed out on the client's side. `git` can show "held for approval" lines while it waits and a refusal for each ref. `gh` shows the relay's refusal message. A client killed while held was seen gone in about three seconds, and nothing was forwarded. | Holds longer than that, and the run from Claude Code's shell tool on the pinned version. Claude Code's own shell timeout is the limit that binds: 120 seconds by default and 600 at most on 2.1.272, both settable [read from that binary; 2.1.322 not checked]. Approval expiry for a relay effect and that timeout have to be set together, or one will cut the other short. |
| E1 | **From GitHub's documentation only** [doc]. An installation token can be limited to named repositories and permissions when it is made. It lasts one hour. Whoever holds the App's key makes it, which would be the kernel. | Everything that needs a real App, and none exists: how long making a token takes; whether the repository limit holds for every kind of query; whether such a token can read public repositories outside the installation, in which case only the relay's grammar limits reads; and revocation. The relay also needs a way to take a new token before the hour is up, which section 4.3's "no token refresh" does not allow. |

Also from those runs [run]: `npm`'s registry setting redirects the
addresses pinned in a lockfile, unless a project's own configuration turns
that off, which the manifest must refuse or override. `npm audit` is a
compressed POST that only reads. An install script that downloads a
binary has no network, and the whole install fails. A dependency fetched
from git needs the git read profile and an archive read from GitHub's
download host.

**What revision 20 settles for the read side.** The builder of the network
relay listed ten places where the requirements above were not enough to
build from, each with the default it works to (section 13.5). Revision 20
adopts these. The write side stays a later slice, as the owner decided.

- **Writes are refused until their rows are built.** Revision 20 did not
  have the relay's rows for holding a request, raising its operation,
  dispatching it and reconciling it. Revision 21 specifies them (section
  4.7.1). Until a build implements them, a relay refuses every request
  with an effect, reason
  `writes_not_enabled`: a push gets a refusal for each ref in git's own
  report, and an API write gets a refusal in the provider's shape.
  Admission suite 3's read rows can pass in that state; the release gate
  still needs the write rows.
- **Reads do not ask the kernel and spend no budget.** Only model
  requests ask (rows B1 to B5). A read is logged without its query
  string or body. Like a model request, it is refused once the session's
  gate is closed, because closing the gate stops the relay (section 3.9).
- **GraphQL is recognised by document, not parsed.** A profile lists
  each query document it supports by the SHA-256 of its text, with the
  variable names it may carry and which of them name the repository. Any
  other document, any mutation not on the list, and any repository
  outside the grant are refused. This is stricter than parsing and puts
  no GraphQL parser in the relay. A new version of `gh` needs a new
  capture.
- **Profiles are recorded from pinned clients.** Each grammar is recorded
  from captures of named client versions against stubs, as the model
  profile was, and the manifest names those versions (section 4.6). The
  first are `gh` 2.104, `git` 2.54 and `npm` 11.21 on Node 24.
- **Redirect hosts are listed in the profile.** For GitHub the first
  list is its object, archive and Actions-log hosts. A redirect is
  followed as a GET only, without the token, for at most three hops.
- **One relay process for each session, with two listeners:** the model
  port, and one TLS-ending proxy port for every network profile. One
  control channel and one final report. Both ports are launch parameters
  and both are quarantined by the rule of section 3.5.
- **Tokens for network profiles can be replaced in a running relay**, by
  the re-enrolment frame of section 4.3. Model credentials cannot.
  Revision 22 says when and how (section 4.7.4).
- **Where a held body is kept** matters only once writes exist: a
  directory of the kernel's, outside every session's roots, with a cap
  for each push. The cap is set with the write rows (revision 22:
  section 4.7.2).
- **Install scripts run** (decided by the owner on 2026-12-26; decision
  V20). This replaces the first half of his decision D5 of 2026-12-11
  (scripts off, with a named list of pinned packages); there is no list
  of packages. What stays of D5 is the closed list of hosts: no host is
  reachable that a profile does not name, so a script that downloads from
  anywhere else still fails. Section 4.7.6, rule 6.

**What this still does not do.** It limits where a session can send things,
not what it sends: a session can push anything it can read to any repository
its token can write. Install scripts in downloaded packages run inside the
session, bounded by the sandbox, and can use everything the session can
(section 4.7.2, "What this adds up to in Auto"). And the relay becomes a larger trusted part,
with a parser for git's push commands and a list of recognised GraphQL
documents; each needs its own tests against a stub.

**Can V6 be met?** As scope, yes: network work is in version 1, admission
suite 3 gates the release, and nothing here creates an interim route. The
question revision 18 left open is answered: native `git`, `gh` and `npm`
all work through one per-session relay that ends TLS [run]. What is not
written yet is the rest of the contract: the request grammars, the
relay's rows in the transition table, token renewal, and the rules for a
held request.

**The owner decided on 2026-12-10 to accept the core of this note without
them.** This section stays a statement of requirements. The relay's rows
are a later slice of work, with its own review. The release gate does not
move: no version 1 ships until native `git`, `gh` and `npm` pass suite 3.
Revision 21 proposes those rows below; they come with this revision's
review, and accepting revision 21 accepts them as the contract for that
slice. The request grammars and token renewal stay with the slice.
**Revision 22 specifies them**: the write grammars and the class of every
write (section 4.7.2), the binding and its checks at dispatch (4.7.3),
token renewal (4.7.4), the held client (4.7.5), the npm profile (4.7.6),
and suite 3 in full (4.7.7).

#### 4.7.1 The relay's write rows (new in revision 21)

**What they cover.** A **relay effect** is a request that the session's
network profile lists and classes as having an effect: a push (git
receive-pack) or a listed API write. A request the profile does not list
is refused by the relay with no operation, as now. The profile marks
some effects **always asks**: ~~creating a pull request (rooms' requirement)
and~~ deleting a ref. It refuses merge, ruleset and secret routes outright
(section 4.7), and this revision does not change that. **Revision 22:**
creating a pull request is no longer marked always asks; it is class
`R-pr-open`, which asks in Ask and Agent and is allowed in Auto (the
owner's rooms decision of 2026-12-22). Every class, and every write the
grammars allow, is in section 4.7.2.

**An operation of kind R.** A relay effect is an operation of a third
kind, R, beside K and N. It is **session-owned** (section 4.7): row 1's
turn guard does not apply, row 10 cancels it when the session stops and
not when a turn ends, and the recovery hold counts it under case (a), and
under case (b) whenever it is `failed`. It is keyed on the relay's request
ID. If a turn is running, its ID is recorded as information; it grants
nothing. An R operation spends no request budget: rows B1 to B5 count
model requests only. It counts against the operations-in-flight limit
(section 3.8), like any operation.

| # | From | Trigger | Guard | Durable write, first | Then, external action | To |
|---|---|---|---|---|---|---|
| W1 | — | The relay has received an effect request in full and frozen its body in held storage; the client is still connected | Session `open`; the relay belongs to the session's current launch; the gate is open; the profile's caps hold (below); the session is under its limits and the storage reserve holds; from revision 22, the relay's token has not expired, and the wire binding's target repository is in the session's grant with the permission the class needs | `op.proposed {kind R, owner session, relay request ID, canonical operation, policy revision, running turn if any}`. The canonical operation is the method, the canonical target (repository and route; for a push, each ref with its old and new object IDs, creation or deletion), the headers that matter, and the body's digest and length; from revision 22, also the class, the grant as `session.opening` records it, the policy revision and the App installation, and the wire binding with its digest (section 4.7.3). | — | `proposed` |
| W1a | — | An effect request arrives and W1's guard fails | — | none; counted by reason | The relay refuses it in the protocol's own shape (for a push, a refusal for each ref), with the first reason that applies: `gate_closed`, `too_large`, `limit`, `capacity`; from revision 22, `credential_expired`, `out_of_scope` | no operation |
| W2 | `proposed`, `awaiting_approval` (R) | Policy decides (rows 2 to 5), or the owner answers (rows 6 to 9) | As those rows; revalidation also requires that the relay still has the client; from revision 22, revalidation is check one of section 4.7.3 | As those rows. A dispatch is `op.dispatching {…, relay launch}`. | Through the send gate: `relay.release {request ID}`; from revision 22, `relay.release {request ID, wire binding digest}`, and the relay makes check two of section 4.7.3 before it begins. The relay sends the frozen body upstream, never another. When it begins writing upstream it reports `relay.sent` on the control channel. | as those rows |
| W2a | `dispatching` (R), its `relay.release` still queued at the gate | The gate closes (the session stops or the grant is revoked), or the relay reports the client gone. A turn's end, a cancel and a harness's withdrawal do not take it back: an R operation is session-owned. | The gate takes the release back. If the gate has already begun to hand it over, this row does not apply, and rows W4 to W6 do. | `op.cancelled {not_sent, gate_closed or client_gone}`, in the same durable step as the cause | Delete the held body; the client, if still there, gets a refusal | `cancelled` |
| W3 | `proposed`, `awaiting_approval` (R) | The relay reports the client gone | — | `op.cancelled {client_gone}` | Delete the held body | `cancelled`. An approval answered later is `stale` (row 11). |
| W4 | `dispatching` (R), not reported sent | The relay reports it did not send: the client went away first, the gate closed, or the session stopped and the relay's final report lists the request as not sent | — | `op.cancelled {not_sent, cause}`, the cause `client_gone` or `gate_closed`, ~~in the same step as the cause where there is one~~ in the step that records the relay's report (revision 25); from revision 22 also `binding_mismatch`, `out_of_scope` or `credential_expired`, from the relay's check at release (section 4.7.3) | The client, if still there, gets a refusal | `cancelled` |
| W5 | `dispatching` (R), reported sent | The relay reports the provider's own answer to this request | — | `op.completed` or `op.failed`, with the status and, for a push, each ref's result as git's report gives it | The relay passes the answer to the client | `completed`, `failed` |
| W6 | `dispatching` (R), reported sent; or `dispatching` (R) with no final report from the relay | The upstream connection is lost or the profile's upstream deadline passes with no answer; or the session stops or the relay fails, and the relay's final report does not say the request was not sent | — | `op.outcome_unknown {relay_no_answer or session_stopped, remote}`, ~~in the same step as the stop where there is one~~. Revision 25: in the same step as the stop if its cause is `relay_failed`, and otherwise as `REL-stop` below says. The reason is `relay_no_answer` while the session is `open`, and `session_stopped` from `session.stopping` on | The client, if still there, is told the outcome is unknown. The relay never retries. | `outcome_unknown` |
| W6a | `outcome_unknown` (R), the relay still running, and its session not stopped with `relay_failed` (revision 25) | The relay reports the provider's own answer to this request, on the authenticated control channel of the launch that released it | — | `op.reconciled {completed or failed}`, with the status and per-ref results as in W5 | The relay passes the answer to the client if it is still there | `completed`, `failed` |
| W6b | `completed`, `failed` (R) | The relay reports an answer for this request again | — | An identical repeat: none, counted. A different answer: the relay has contradicted itself; it is a relay protocol violation, and the session stops with `relay_failed` (row S4) | — | unchanged |
| W7 | `outcome_unknown` (R) | The owner acknowledges it | Caller is the owner | Row 19 | — | `unknown_acknowledged` |
| W8 | Any non-terminal state (R) | Kernel restart | — | In the recovery steps (section 3.3), which end every session: `op.denied {kernel_restart}` before dispatch (step R2), `op.outcome_unknown {kernel_restart, remote}` once dispatched | — | as written |

**Notes on the rows.**

- **Where an R action counts as sent** (revision 21, the boundary at the
  relay). The kernel's send gate hands `relay.release` to the relay's
  control channel; until then, row W2a takes it back, as row 29 does for
  K and N, and the release is `op.cancelled {not_sent, cause}` with its
  held body deleted. After the hand-over the kernel cannot take
  it back, and only the relay knows whether it went upstream. The relay
  holds one rule for each released request, decided atomically under one
  lock: it either **begins writing upstream**, after which the request
  can never be classified not sent and is never retried, or it
  **discards** the body, which it does when its gate
  closes (the session stops or the grant is revoked) or its client is
  gone before it began. Held bodies that were never released are
  discarded at gate close; their operations end by row 10. **A not-sent
  report is valid only** as `relay.not_sent {request}` on the control
  channel, or as the final report's list of requests it discarded. With
  neither, a released request is `outcome_unknown` (row W6), never
  `cancelled` because `relay.sent` did not arrive. Beginning to write does
  not exempt a request from shutdown or from the upstream deadline:
  those may end its transport, and it is then `outcome_unknown` unless
  its own verified answer settles it (rows W5, W6 and W6a). Traces a test must
  show: a release buffered at the relay when a revocation closes the
  gate, discarded and reported not sent (W4); and an upstream write begun
  whose `relay.sent` and final report are both lost (W6).
- **When a session stops with a released write that has no outcome yet**
  (`REL-stop`; revision 25). The stop is recorded at once, whatever its
  cause, and containment starts at once. Neither waits for the relay.

  If the cause is `relay_failed`, the write is `op.outcome_unknown
  {session_stopped, remote}` in the same durable step as `session.stopping`
  (row W6). That cause includes a relay that contradicted itself (row W6b)
  and is still running. **The kernel ends that relay, and drops and counts
  anything it says from then on:** rows W4, W5 and W6a no longer apply to
  that launch.

  For any other cause the write stays `dispatching` while the session is
  `stopping`, as a provider's operation does under row 14. The relay, told
  to stop, discards every released request it has not begun to write, ends
  the transport of every one it has begun, and sends its final report. The
  write then ends once, by the first of these:

  1. the provider's own answer, if the relay reported it before its final
     report: row W5;
  2. a not-sent report, on the channel or in the final report's list: row
     W4, normally with the cause `gate_closed`;
  3. anything else that ends it: the upstream connection reported lost, the
     upstream deadline, a final report that does not list it as not sent,
     the relay's end with no final report, or the relay's stop deadline:
     row W6.

  **From `session.stopping` on, the reason of every ending by row W6 is
  `session_stopped`**, whichever of these came first. `relay_no_answer` is
  only for a session that is `open`.

  At the **relay's stop deadline** (configured; 5 seconds to start with,
  decided by the owner on 2026-12-30, V24) the kernel ends the relay, and
  drops and counts anything it says later. `session.quiesced` or
  `session.unavailable` is recorded only after every released write of that
  session has its outcome, so the deadline bounds that wait. A kernel
  restart in between is row W8. No new record or reason, and nothing more is
  set aside: row W1 already paid for the operation's one ending.

  Histories a test must show (suite 3's `3.stop` rows, section 4.7.7): a release held at the relay when a revocation
  closes the gate, ending `cancelled {not_sent, gate_closed}` after
  `session.stopping` and before `session.quiesced`; a write begun, then a
  stop, with a final report that does not list it; a write begun, then a
  close, with the lost connection reported before the final report, ending
  `session_stopped` and not `relay_no_answer`; a relay that never sends its
  final report, ended at the deadline; and two writes released, where the
  relay contradicts itself about the first and then answers the second: the
  second stays `outcome_unknown {session_stopped, remote}`, and the answer
  is counted.
- **A partial push** is one operation with each ref's result. It is
  `completed` if the provider's answer says any ref was updated, with the
  refused refs listed; `failed` only if it says none was. Section 3.1's
  rule stands: `failed` comes only from the provider's own answer.
  **From revision 22**, how row W5 reads an API write's answer: a 2xx
  REST answer is `completed`; a GraphQL answer is `completed` only if it
  has a non-null result for the mutation. A GraphQL answer with a
  non-null result and an `errors` array (part of the payload failed to
  resolve) is `completed`: the mutation ran. **A GraphQL answer with a
  null result and an `errors` array is `failed`, even at HTTP 200**,
  which is how GitHub refuses a mutation; so is one with a null result
  and no `errors`. A REST answer that is not 2xx is `failed`.
  **When a failed R operation says `not_applied`** (`W5-not-applied`,
  revision 22). The flag takes the operation out of section 5's recovery
  hold, so it needs positive evidence that nothing was applied, and what
  kind of error it was is not that evidence. A mutation can apply its
  effect and then fail while its payload is resolved, with a null result
  and an error typed `FORBIDDEN` or `UNPROCESSABLE`. Exactly these carry
  the flag:
  (a) a push whose report says `ng` for every ref: git's report is a
  statement about each ref;
  (b) a GraphQL answer that shows **execution never began**: it has no
  `data` entry at all, which is how the GraphQL specification marks a
  request refused before execution [doc], and every error carries a
  parse or validation code on the profile's closed list, recorded from
  captures. An answer with `data: null`, an error with a `path` into the
  result, or an unlisted code does not qualify;
  (c) a response listed in the profile for one named operation, with the
  provider's own statement that it has no effect cited beside it. **That
  list is empty in version 1.**
  Every other failure is `failed` without the flag: every GraphQL
  execution error whatever its type (`NOT_FOUND`, `FORBIDDEN` and
  `UNPROCESSABLE` included), every REST status that is not 2xx, a
  redirect, a timeout and an internal error. **The cost** is stated: a
  routine refusal of an API write (a pull request that already exists)
  counts at risk, so in Auto the session's next effectful proposal asks
  once, showing it, and that approval releases the hold (section 5). A
  non-fast-forward push refused by GitHub costs nothing, by (a).
- **Nothing reconciles an R operation but its own answer.** There is no
  `provider.query` for a relay. While the relay that released the request
  is still running, a late authenticated answer reconciles an unknown
  outcome (row W6a). Once that relay has ended, nothing can arrive, and an
  unknown R outcome ends only by the owner's acknowledgement (row W7). An
  answer after acknowledgement is dropped and counted, as row 27 does for
  K and N. That the remote is now in the wanted state is an observation
  the owner may make, never a result (section 4.7, "Reconciling a
  write").
- **What an approval shows and binds** is the canonical operation of
  W1, the grant (revision 22: as `session.opening` records it), and for
  a push the per-ref list. It is bound by
  the body's digest; W2 sends exactly that body.
- **The approval's expiry is a best-effort bound, not a guarantee.** The
  manifest sets the expiry for an R approval below the shell tool's
  timeout, with a stated margin (E3), and within its admitted hold;
  revision 22 gives the rule (section 4.7.5). The
  installation's default and per-tool expiries do not apply to an R
  approval (section 3.8). That cannot ensure the client
  survives the wait: the shell may have used most of its time before W1,
  clients have timeouts of their own, and a client can be killed. Client
  loss is handled by rows W3, W4 and W6, whatever the durations. Suite 3
  shows, on the pinned versions, a client killed while its approval is
  pending (W3) and one that disconnects right after the approval (W4, or
  W6 if the relay had begun writing).
- **Held storage.** A directory of the kernel's, outside every session's
  roots. The profile states a cap for one body and a cap for all of a
  session's held bodies; over either, W1a refuses `too_large`. Revision
  22 sets them (section 4.7.2). A held
  body is deleted when its operation becomes terminal or is never
  created. Held bodies are not in the log and are not counted in the
  storage reserve.
- **The policy** is ~~two more lines of section 3.11: an R effect asks in
  Ask and in Agent and is allowed in Auto; one marked always asks asks
  in every mode~~ (revision 21; replaced in revision 22 by the seven R
  classes of section 4.7.2, each a line of section 3.11). No named-tool
  override can name an R effect.
- **Row W2b** (revision 22) ends a held R operation when the session's
  grant or policy revision changes. Its text is in section 4.7.3.
- **The credential.** Writes use only a `github-app-token` minted for the
  session's grant (section 4.3, the enrolment interface); from revision
  22, the write token of the one repository the operation is bound to
  (section 4.7.3, `BIND-repo-fence`). Until
  experiment E1 has been run against a real GitHub App, **and has shown
  that fence on each write route**, the rows are
  built and tested against stubs, and no write profile is enrolled with
  a real credential.
- **The identifiers.** `RELAY`, reserved in revision 20, is replaced by
  the row numbers W1 to W8 (with W1a, W2a, W6a and W6b) (section 3.13).
  Revision 22 adds row W2b and the identifiers of sections 4.7.2 to
  4.7.7.

#### 4.7.2 The write grammars, and the class of every write (new in revision 22)

**What this section is.** Revision 21 gave the relay's rows for a held
effect and left the request grammars to the slice. This section says,
for the two grammars that write (a push, and the pull-request requests
of `gh`), every request they allow, its class, and its approval route
in each mode. A request that is not in these tables is refused by the
relay with no operation (`GRAM-not-listed`). The tables name
operations, not wire documents: each operation maps to the requests
captured from the pinned client (section 4.7, "Profiles are recorded
from pinned clients"), and a capture that shows a different request for
the same operation changes the mapping, not the class. **Which GraphQL
documents and REST routes `gh` 2.104 actually uses for each operation
is not verified** [NV]; the names below are the author's knowledge of
GitHub's API and are for the capture in slices N5 and N7 to confirm.

**Classes.** Revision 21 had one class of relay effect and one mark.
Revision 22 replaces them with seven classes, each a line of the policy
table (section 3.11), plus one set the profile refuses in every mode:

| Class | What it covers | Ask | Agent | Auto | Identifier |
|---|---|---|---|---|---|
| `R-push` | A push that creates or updates branch refs only, none of them deleted and none the protected ref | ask | ask | allow | `POL-R-push` |
| `R-push-delete` | A push that deletes a branch ref (alone or with other branch refs). Marked always asks | ask | ask | ask | `POL-R-push-delete` |
| `R-push-tag` | A push with any command on a tag: creating, moving or deleting one, alone or with branch refs. Marked always asks (decision V20, G2) | ask | ask | ask | `POL-R-push-tag` |
| `R-pr-open` | Opening a pull request (the owner's rooms decision of 2026-12-22) | ask | ask | allow | `POL-R-pr-open` |
| `R-pr-write` | A write to a pull request's conversation or metadata that is not opening, closing or merging it: a comment, a reply to a review comment, resolving a review thread, editing its title or body, marking it ready for review, **on a pull request the agent principal opened** | ask | ask | allow | `POL-R-pr-write` |
| `R-pr-review` | Submitting a review that comments or requests changes, **on a pull request the agent principal opened**. Never an approval | ask | ask | allow | `POL-R-pr-review` |
| `R-pr-other` | Any `R-pr-write` or `R-pr-review` operation on a pull request someone else opened (the owner, another person). Marked always asks | ask | ask | ask | `POL-R-pr-other` |
| refused | Merge, ruleset and secret routes, and the others listed below | refused | refused | refused | `GRAM-refused` |

`R-pr-open` has a line of its own, although its routes are the same as
`R-pr-write`'s, because it is the owner's decision: he can change when
a pull request opens without asking, and nothing else moves with it.
Revision 21 marked opening a pull request always asks; revision 22
supersedes that on his decision. **Whose pull request.** Every pull-request write route, REST or
GraphQL, has a recorded **target read** before row W1 that returns the
pull request's repository, number, type and author: the node read of
`GRAM-resolve` for GraphQL, and a read of `/repos/O/R/pulls/N` for the
REST routes (the comment, the review-comment reply and the review). The
REST read is sent under the write token of the repository the grant
records for that name, and the repository ID in its answer must be the
grant's, or the request is refused `out_of_scope` (section 4.7.3). A
route whose target read fails refuses the request as `GRAM-resolve`
says. The author is in the wire binding (section 4.7.3), so check two
catches a mismatch. On one the agent principal
opened, conversation and review writes follow the mode; on anyone
else's, they always ask, so an agent in Auto cannot edit the owner's
title, resolve his threads or request changes on his pull request
without his tap. **A count limit**: R operations per session per hour
(configured, default 60; section 3.8); over it, row W1a refuses
`limit`.

**"Refused" is not "deny".** A refused
request never becomes an operation: no row 2 and no record; the relay
refuses it in the protocol's own shape, with reason `refused_route`,
and counts it. No mode, grant, approval, override or recovery rule
reaches a refused request (`GRAM-refused`).

**Where the mode comes from.** The session's mode in its current policy
revision, at row W1, as for every operation (rows 2 to 5). A room's
member is a session, so a member in Auto opens a pull request without
asking, and one in Ask or Agent asks. **Named-tool overrides never name
a relay class** (section 3.11). A network prototype follows the same
table (section 4.6; decision V20, G1).

**What this adds up to in Auto** (decision V20). Three of the owner's
choices combine, and the result is stated here so that it is not found
out later. In Auto the shell is not asked, install scripts run (section
4.7.6, rule 6), and most writes are not asked. So **code in an installed
package, which neither the owner nor the agent has read, can do unasked
whatever the session can do unasked**:

- read everything in the session's read roots, and change its workspace,
  the files the agent will commit next included;
- push to any branch except the protected one, in any repository the
  grant lets the session write to, the owner's own branches included;
- open a pull request, and comment on, edit or review one the agent
  principal opened.

By those writes it can publish anything the session can read to those
repositories; if one is public, to everyone. The relay cannot tell a
script's push from the agent's, and the log shows both as writes of the
session.

**What bounds it directly**, meaning what the session itself and its
relay can do: the sandbox (section 4.4); the listed hosts (NI1); the
repositories of the grant, enforced by the tokens (`BIND-repo-fence`);
the protected ref; the always-asks classes (a branch deletion, a tag,
someone else's pull request); the refused routes (no merge, ruleset,
secret or approving-review request passes the relay); the count limit
above, 60 R operations in an hour; and, while the ruleset below is in
force, no pushed branch commit is overwritten.

**What those bounds do not reach:**

- **Workflows a push starts.** A pushed branch runs the repository's
  workflows, outside the sandbox and the relay, with their own network,
  their own token and whatever secrets they are given. The App cannot
  change a workflow file, but a branch can change a script that a
  workflow calls. So an install script can, through a workflow, reach
  hosts, secrets or GitHub actions that the relay refuses. How far depends
  on how that repository's workflows are configured, which this kernel
  neither sees nor limits.
- **Disclosure without a write.** Allowed reads are disclosures (NI11): a
  request to GitHub or the npm registry carries what its sender puts in
  the name it asks for. A request to the model provider carries more, and
  is limited only by the session's request budget. The 60 an hour counts
  R operations and none of these. A repository that is read-only to the
  session does not close these routes.
- **A disclosure to a repository the grant can write to.** Nothing here
  inspects what is pushed.

What the owner can turn is the grant (which repositories, whether any is
public, and what their workflows can reach) and the mode: in Ask and
Agent each of these writes asks, and so does the shell command that
starts an install.

**The no-overwrite ruleset is a precondition of a write grant**
(`GRANT-ruleset`). A force-push cannot be told from the command list
(below), so the relay cannot stop one, and in Auto nobody is asked. A
repository can be given write permission in a network grant, in any
mode, only if it carries a GitHub ruleset that blocks non-fast-forward
updates on every branch and that the agent principal cannot bypass. The
owner sets it up (slice G2 of the MVP plan). The installation's
configuration lists the repositories a grant may write to, and each
entry holds a **check record**: the repository's numeric ID; the App and
installation whose bypass rights were checked; the result, that an active
ruleset covers every branch, blocks non-fast-forward updates and gives
that App no bypass; and when it was checked against GitHub. **A record
counts only if the result is a pass and both identities are the ones the
grant resolves to.** With no record, a failed one, or one for another
repository ID or another App, the repository gets **read permission
only**. The kernel makes that reduction before row S1, and
`session.opening` records the **reduced** permission, read, never the
write permission that was asked for. That record is the grant every
later check reads. So the kernel's scope check refuses a write at row
W1a, `out_of_scope`, with no operation; and no write token is minted for
that repository. Check one and check two (section 4.7.3) would refuse it
too, but it does not reach them. So a reused repository
name, or a replaced App, does not inherit an old check.
**What it guarantees** is only this: while the checked ruleset stays in
force, GitHub refuses a non-fast-forward update of a branch. The check is
made at setup and is not live, so a ruleset changed or removed later is
not noticed until it is checked again; and an approved deletion of a
branch, followed by a push that creates it anew, replaces its history.
Both are stated residuals.

**The push grammar** (`git` 2.54, smart HTTP, `GRAM-push`). Over the
one proxy port, to `github.com` only.

| Request | What the relay does | Class |
|---|---|---|
| `GET /OWNER/REPO.git/info/refs?service=git-receive-pack` | A read of the push grammar: the repository must be in the grant with the contents-write permission, or it is refused `out_of_scope`. Sent under that repository's write token (section 4.7.3). Logged as a read. No operation | read |
| `POST /OWNER/REPO.git/git-receive-pack` | Receives the body in full into held storage (section 4.7.1), within the caps below, then parses the command list. Classed from it, below. An effect: rows W1 to W8 | from the command list |

**The class of a push** is one ordered rule over its whole command list
(`GRAM-push-class`). The first line that applies decides, and nothing
below it is looked at:

1. any command is refused (another kind of ref, or the protected ref):
   the whole push is refused, `refused_ref`, with no operation;
2. any command names a tag, whatever it does and whatever else is in the
   push: `R-push-tag`;
3. any command deletes a branch: `R-push-delete`;
4. otherwise, every command creates or updates a branch: `R-push`.

The details, none of which gives a class of its own:

- **Every command names a ref under `refs/heads/` or `refs/tags/`.** Any
  other ref (notes, `refs/pull/`, `refs/meta/`, anything else) makes the
  whole push refused, `refused_ref`.
- **Tags** (`GRAM-tag`; the owner's answer to G2). A push with one asks
  in every mode (line 2). Each tag
  command's object IDs say which of three acts it is, and the card names
  it: **creating** (old ID all zeros); **deleting** (new ID all zeros);
  **moving** (neither). Unlike a force-push on a branch, a moved tag can
  always be told, because any update of a tag is a move. All three are
  allowed with the owner's answer: one approval for each push, listing
  every ref in it and what is done to it.
- **A mixed push** (a tag with branch refs) is one operation of class
  `R-push-tag`. The relay sends it whole or not at all: in Auto, a branch
  that would have gone unasked waits for the tag's answer. GitHub may
  still accept some of its refs and refuse others, and the result says
  which (section 4.7.1, "A partial push").
- **The protected ref.** The grant names, for each repository, the
  refs the relay refuses to change (`GRAM-protected-ref`). The default
  is the repository's default branch as recorded in the grant when the
  session opens (`refs/heads/main` unless the owner says otherwise). A
  command that creates, updates or deletes it makes the whole push
  refused, `refused_ref`. The provider's rulesets are the first line
  (slice G2 of the MVP plan); this is the second.
- **A force-push of a branch cannot
  be told from the list** (section 4.7): a branch update whose old ID is not
  an ancestor of its new one looks like any other update, and gets no
  class of its own; the provider's rulesets stop it on a protected branch, and
  the approval card says that the relay cannot tell. In Auto, a force
  push to an unprotected branch is not asked. So the ruleset of
  `GRANT-ruleset` (above) is a precondition of any write grant.
  Agents do not force-push.
- **One refused command refuses the push.** A pack cannot be split, so
  the relay never forwards part of a push. It answers `ng` for every
  ref in `git`'s own report: the refused ones with their reason, the
  rest with "not sent: another ref in this push was refused". No
  operation is made.
- **Capabilities.** Allowed: `report-status`, `report-status-v2`,
  `side-band-64k`, `quiet`, `atomic`, `ofs-delta`, `agent`,
  `object-format=sha1`. Any other, `push-options` among them, is
  refused `not_listed`. The relay rewrites GitHub's `info/refs`
  advertisement down to that set, so `git` never asks for one it
  cannot have; and the manifest sets `push.followTags=false` for the
  session's `git` (through the launch environment), so that a tag does
  not ride along unnoticed and turn an ordinary push into one that asks.
  A command that names the tag, or passes `--follow-tags` or `--tags`,
  still pushes it, and asks.
- **Caps.** One push body: 128 MiB. All of one session's held bodies:
  512 MiB. Commands in one push: 32. Over any, row W1a refuses
  `too_large`. Each cap is in the profile and so in the manifest's
  digest. (GitHub's own limit is 2 GiB for a push [doc]; the cap is
  the kernel's, because the body is held on its disk.) All held bodies
  of the installation: 2 GiB; over it, W1a refuses `capacity`. After a
  kernel restart, once recovery has ended every operation (W8), the
  kernel deletes every held body left in the directory. A relay whose
  control channel closes discards every body it has not begun to send,
  and exits.
- **What GitHub's token stops, and the relay does not.** A pushed file
  under `.github/workflows/` is not seen by the relay (it does not read
  the pack). The App has no workflows permission (MVP plan, slice G1),
  so GitHub refuses it, and the refused ref comes back in the report
  (row W5).

**The pull-request grammar** (`gh` 2.104, `GRAM-pr`). To `api.github.com`.
GraphQL documents are recognised by digest (section 4.7). Each write
below names its **target** and how the relay finds it.

| Operation | `gh` command it serves | Target, and how it is found | Class |
|---|---|---|---|
| Open a pull request (GraphQL `createPullRequest`) | `gh pr create` | The repository from `repositoryId`, resolved (below); base and head branch names. The head must be a branch of the same repository: a pull request from another repository is refused `refused_route`. A draft is allowed | `R-pr-open` |
| Comment on a pull request (GraphQL `addComment`; REST `POST /repos/O/R/issues/N/comments`) | `gh pr comment` | The pull request, from `subjectId` resolved, or from the path. Both routes also accept an issue: the resolution must show the target **is a pull request** (for REST, by a recorded read of `/repos/O/R/pulls/N`), or the request is refused `refused_route` | `R-pr-write` |
| Reply to a review comment (REST `POST /repos/O/R/pulls/N/comments/ID/replies`) | `gh api` with that route | The pull request, from the path | `R-pr-write` |
| Resolve or unresolve a review thread (GraphQL `resolveReviewThread`, `unresolveReviewThread`) | `gh api graphql` with that document | The thread's pull request, resolved | `R-pr-write` |
| Edit a pull request's title or body (GraphQL `updatePullRequest`, with no other field) | `gh pr edit --title`, `--body` | The pull request, resolved | `R-pr-write` |
| Mark a pull request ready for review (GraphQL `markPullRequestReadyForReview`) | `gh pr ready` | The pull request, resolved | `R-pr-write` |
| Submit a review with the event `COMMENT` or `REQUEST_CHANGES` (GraphQL `addPullRequestReview`; REST `POST /repos/O/R/pulls/N/reviews`) | `gh pr review --comment`, `--request-changes` | The pull request; the event variable or field must be one of those two | `R-pr-review` |

Every other write is refused. Named, because the requirement is that
they stay refused in every mode (section 4.7; `GRAM-refused`):

- **Merge**: GraphQL `mergePullRequest`, `enablePullRequestAutoMerge`,
  `enqueuePullRequest`; REST `PUT /repos/O/R/pulls/N/merge` and the
  merge-queue routes.
- **Rulesets and branch protection**: every route under
  `/repos/O/R/rulesets`, `/repos/O/R/branches/B/protection`, and
  GraphQL `createBranchProtectionRule`, `updateBranchProtectionRule`,
  `deleteBranchProtectionRule` and the repository-ruleset mutations.
- **Secrets and variables**: every route under `/actions/secrets`,
  `/actions/variables`, `/dependabot/secrets`, `/codespaces/secrets`
  and `/environments/E/secrets`, for a repository or an organisation.
- **An approving review**: `addPullRequestReview` or `submitPullRequestReview`
  with the event `APPROVE`, and the REST review routes with
  `"event": "APPROVE"`. The agent principal never approves (section
  4.7).
- **Closing, reopening or converting a pull request to draft**, any
  change to its base, reviewers, assignees, labels or projects through
  `updatePullRequest` or other mutations, and every issue, release,
  workflow-run, repository-settings, collaborator, deploy-key and
  webhook write. These are not in version 1's grammar and are refused
`not_listed` (the four named sets above are `refused_route`). Adding one is
  a new revision of the profile and a new class row here.

**Finding a GraphQL write's target** (`GRAM-resolve`). A mutation names
its target by node ID. Before row W1, the relay resolves each node ID
the document's recorded variables name, with one recorded read query
(`node(id:)` to the node's type, its owning repository and, for a pull
request, its number and author), sent under the launch's read token. The
repository's numeric ID in the answer picks the write token the mutation
is sent under (section 4.7.3). A node whose
type is not the one the operation needs (an issue where a pull request
is needed) refuses the request `refused_route`. It is a read of the grant
(not an operation), logged like any read. A node ID the token cannot
see, or one whose repository is not in the grant, refuses the request
`out_of_scope` with no operation. Node IDs do not change, so the
resolved target stays true at dispatch. The resolved repository,
number and author are what the approval shows and binds (section
4.7.3). A
resolution that fails for any other reason refuses the request with
`credential_expired` (the token has expired) or `upstream_unavailable`
(no answer, or an error answer, from the upstream), and nothing is
held.

**One reading of a write body** (`GRAM-one-reading`). What the relay
classes and shows must be what GitHub reads. So, for an API write: no
query string on a write route (refused `not_listed`); `Content-Encoding`
absent (identity only); the body is UTF-8 with no byte-order mark and
is exactly one JSON object; its top-level keys are exactly those the
capture records (for GraphQL: `query`, `variables` and, if captured,
`operationName`); no key repeats at any depth; no batched or array
GraphQL body. Anything else is refused `not_listed`. The relay parses
that one form, and the bytes it forwards are those bytes. Each recorded
GraphQL document also carries a **closed schema for its variables'
values** (`GRAM-values`): the allowed keys at every depth (a mutation's
whole input is usually one variable), which paths hold node IDs, which
are required, and each enum's allowed values. An unknown key, a missing
required key or a value outside its enum is refused `not_listed`. For
the operations of the table: `updatePullRequest` takes only the pull
request's ID, `title` and `body`; `createPullRequest` takes the
repository's ID, base and head names, `title`, `body`, `draft` and
`maintainerCanModify`, and no `headRepositoryId`; `addPullRequestReview`
must carry `event`, `COMMENT` or `REQUEST_CHANGES`. For a push, the
command list is read from the body decoded once, in the one encoding
the capture shows, and the bytes forwarded are the bytes received.

**The API body cap.** 256 KiB for one write (a comment on GitHub is
at most 65,536 characters [doc]). Over it, row W1a refuses `too_large`.

#### 4.7.3 What an approval binds, and the two checks at dispatch (new in revision 22)

**The binding** (`BIND`). It has two halves. The **wire binding** is
what the relay can see and recompute: the relay computes it, sends it
with its effect report at W1, and the kernel stores it verbatim in
`op.proposed` with its SHA-256. The **authority** is what only the
kernel knows: the class, the policy revision and the grant. Together
they are the operation's **canonical operation**:

| Part | For a push | For an API write |
|---|---|---|
| Method and host | `POST github.com` | `POST`, `PATCH` or `PUT` as captured; `api.github.com` |
| Canonical target | Repository (owner, name and numeric ID from the grant); each command: ref, old ID, new ID, creation, update or deletion | Repository (as above); the operation's name from section 4.7.2; for GraphQL, the document's digest, and each resolved target (pull request number and author; a thread's pull request and its author) |
| The headers that matter | The profile's forwarded set: `Content-Type`, `Content-Encoding`, `Accept`, `Git-Protocol` | The profile's forwarded set: `Content-Type`, `Accept`, `X-GitHub-Api-Version`, `GraphQL-Features` |
| Body | SHA-256 and length of the exact bytes to be sent | The same; and, for display, the title and the body text in full (it is at most the API body cap) |
| Class | From the command list | From the operation |
| Authority | The grant (its repositories and permissions, as `session.opening` records them; version 1 has no command that changes them within a session) and the policy revision in force at W1; the App installation the session's token belongs to; the relay launch | The same |

**The wire binding's fields and encoding.** Method; host; path, with
no query string (section 4.7.2); the forwarded headers as they will be
sent; the body's SHA-256 and length; for a push, each command (ref, old
ID, new ID); the target repository's numeric ID, for a push as for an
API write; for an API write, the operation's name, the GraphQL
document's digest and each resolved target (repository, number, type
and, for a pull request, its author) as the relay recorded it at W1; the App installation; the relay launch; and the request ID. It is
encoded as JSON under the JSON Canonicalization Scheme (RFC 8785), so
the relay, the kernel and the Judge compute the same bytes. The
authority fields are never in it and are checked by check one only.

**Only the forwarded headers are sent.** The profile lists, for each
request, the headers the relay forwards; every other header the client
sent is dropped, and `Authorization` is always the relay's own. So
"the headers that matter" are exactly the headers sent, and nothing
unbound reaches the upstream. The token itself is not bound: renewal
replaces it (section 4.7.4), and the installation and the repository it
is limited to are bound instead.

**The repository fence** (`BIND-repo-fence`). A push and a REST write
address their repository by name, and a name can be given to another
repository while a write is held: its repository is renamed, and another
takes the old name. The frozen path would then reach the wrong
repository, with the binding's digest unchanged. A second lookup before
sending would only shorten that window. So **no write depends on a name
for which repository it reaches; the token decides**:

- For each repository the grant lets the session write to, the launch
  holds a **write token** of its own: an installation token minted for
  that one numeric repository ID, with the write permissions the grant
  gives it. One **read token**, limited to the grant's repositories with
  read permissions only, serves every read that this section does not
  give to a write token.
- The relay sends a write, its REST target read, and a push's
  `info/refs` request under the write token of the **bound numeric ID**,
  and under no other. If the name now means another repository, that
  repository receives a token with no access to it and GitHub refuses the
  write, although the session's grant may hold both.
- **A redirect is never followed for a write.** GitHub answers a REST
  call to a renamed repository with one. The answer is `failed`, without
  `not_applied`. So after a rename, REST writes to that repository fail
  until a session is opened with the new name. A push to the old name may
  still reach the renamed repository, which is the bound one.
- **What it rests on** [NV]: that GitHub refuses a token limited to one
  repository on every write route when the path names another, a public
  repository included. Experiment E1 on a real App must show it for a
  push and for each REST write of section 4.7.2 (slice N3). **A route
  where it does not hold stays disabled**: the relay refuses it
  `not_listed` until it has an equivalent fence.

GraphQL writes name their target by node ID, which does not move between
repositories; they are sent under the bound repository's write token all
the same.

**What the owner sees.** The approval card shows the canonical
operation in words: for a push, each ref with its old and new IDs and
the pack's size, and the line "the relay cannot tell a force-push";
**for a tag**, whether it is created, moved or deleted, its name, its old
and new object IDs, and the lines "a tag can start a release workflow"
and "the relay cannot say which commit this names, or whether it was
reviewed" (the relay does not read the pack, and an annotated tag's ID is
the tag object's, not the commit's); for a moved or deleted tag, also
"others may already use this tag";
for an API write, the repository, the pull request and its author, the operation and
the title and body as they will be sent, in full; and the time left before the
approval expires (section 4.7.5). A notification may show a shortened preview,
marked as shortened, and what the owner approves from shows all of it. From
revision 31 that can be the application's own view of a notification too
(`EV-notify`, section 3.12). Nothing named here is ever left out there.

**Check one, by the kernel at dispatch** (row W2's revalidation for R,
`BIND-kernel`). Dispatch, whether by policy (row 4) or by the owner's
answer (row 6), requires all of:

1. the session is `open` and its gate is open;
2. the relay that holds the request is the session's current launch,
   and its last report says the client is still connected;
3. **the grant is still in force and the policy revision is the one
   recorded at W1**. Any change of the policy revision has already ended
   the operation (row W2b), so a mismatch here is a kernel fault and
   fails closed: `op.denied {stale_authority}` (row 5 or 7). A
   revocation or a grant's expiry stops the session, and rows 10 and
   W2a end the operation;
4. the class is not refused, and still decides to dispatch under that
   policy revision (always true while 3 holds; it is stated so the
   Judge can check it);
5. for an approval: its ID matches and it has not expired (row 9);
6. the session's credential block, as the kernel last issued it, has not
   expired: its expiry is the earliest of its tokens' (section 4.7.4),
   judged 60 seconds early. The relay judges the one write token it will
   use, in the same way, so check one is never the later of the two;
7. the target repository is in the grant with the permission the class
   needs (the kernel's own scope check; the relay's grammar and the
   token are the second and third lines).

A failure of any is row 5 or 7: `op.denied {stale_authority}`. A
failure of item 3 or 7 cannot happen unless the kernel contradicts its
own records, so it is also counted as a kernel invariant violation and
reported in the kernel's diagnostics, where the Judge looks for it.
The exception is item 6, which is `op.denied {credential_expired}`, the same reason the
relay gives for the same cause (W1a, check two); the held body is
deleted and the client refused.

**Check two, by the relay at release** (`BIND-relay`). `relay.release`
carries the request ID and the SHA-256 of the wire binding as the kernel
stored it. Before it begins writing upstream, under the
same lock as the begin-or-discard rule of section 4.7.1, the relay:

1. recomputes the wire binding from the request it holds, with no
   network read (the resolved targets are those it recorded at W1),
   hashing the body from the same private read-only handle it will
   then send from, and compares the digest. A difference (a held body
   changed, a kernel and relay that disagree) discards the body and
   reports `relay.not_sent {binding_mismatch}`. Held bodies sit in a
   directory no session profile can read or write (section 4.7.1); a
   same-user process outside every sandbox can still reach it, the
   residual section 4.2 already states;
2. takes, from its current credential block, the write token whose
   declared repository ID is the bound one (`BIND-repo-fence`). If the
   block has none, which only a narrowing re-enrolment or a kernel fault
   can cause (section 4.7.4): discard, `relay.not_sent {out_of_scope}`;
3. checks that this token has not expired: otherwise discard,
   `relay.not_sent {credential_expired}`.

Each not-sent report ends the operation by row W4. The client gets a
refusal in the protocol's shape. **What is sent is the frozen body,
with the forwarded headers, to the bound target, under the write token of
the bound repository**, or nothing.

**Row W2b** (new in revision 22), added to section 4.7.1's table:

| # | From | Trigger | Guard | Durable write, first | Then, external action | To |
|---|---|---|---|---|---|---|
| W2b | `proposed`, `awaiting_approval` (R) | The session's policy revision changes, by any command that makes one: a mode change or an override change (section 3.9). Not a revocation or a grant's expiry, which stop the session (rows 10 and W2a) | — | `op.cancelled {authority_changed}`, in the same durable step as the change | Delete the held body; the client gets a refusal | `cancelled`. An approval answered later is `stale` (row 11). |

Why R differs from N and K here: rows 6 and 7 re-decide a pending N or
K approval under the new policy when the owner answers. An R approval
binds the grant and policy revisions (the MVP plan's N2 acceptance), and
its client is waiting on the wire; ending it at the change tells the
client at once, and the agent's retry is a new request decided under
the new policy. A change after dispatch does not take a release back,
unless it closes the gate (a revocation or an expiry: row W2a).
**Version 1 has no command that narrows or widens a session's grant**
(section 3.5): a grant is set at open and ends by revocation or expiry.
If a later revision adds one, it must also end held R operations here,
send a narrowing to the relay at once as a re-enrolment (check two then
catches a release of a removed target), and leave a widening to the
next launch.

#### 4.7.4 Token renewal through the re-enrolment frame (new in revision 22)

Section 4.3 gives the frame and the enrolment interface; this section
gives when and how the kernel uses them for `github-app-token`
(`RENEW`).

- **Who renews.** The kernel, as the relay's host, and nothing else.
  The relay never asks for a token and never mints one; nothing in the
  session can.
- **When.** When the current token's remaining life reaches the
  **renewal lead** (configured; default 15 minutes, tested bounds 5 to
  30), the kernel calls `credential.issue` for the same label, profile,
  session and launch, with the grant's scope, and sends the block on
  the re-enrolment frame. The renewal time is a
  deadline on the kernel's clock (section 3.8), applied before a step
  like any other (`CLOCK-first`).
- **What a block holds.** One read token and one write token for each
  repository the grant lets the session write to (section 4.7.3,
  `BIND-repo-fence`). The block's declared metadata names each token's
  repository IDs, permissions and expiry; the block's own expiry is the
  earliest of them. The tokens are minted together and replaced together:
  if one cannot be minted, `credential.issue` fails and no block is
  passed. It is still one block, one `relay.credential_issued` and one
  re-enrolment. How long minting one more token for each repository takes
  at launch is for slice N3 to measure. "The token" below means the
  block's tokens.
- **Never wider.** A re-enrolment may keep or narrow the launch's
  scope, never widen it. The first block of a launch sets its ceiling:
  the App, the installation, the repositories (by numeric ID) and the
  permissions. The kernel never issues a wider block. The relay checks
  the block's declared metadata against the ceiling and refuses a
  wider one, one for another installation, or one whose write token names
  more than one repository. In version 1 the grant
  does not change within a session, so every renewal has the same
  scope; the ceiling is the relay's second line against a kernel
  fault.
- **A refused re-enrolment is a protocol fault.** The kernel issues
  only valid blocks, so a refusal means the kernel and the relay
  disagree about the scope. The relay reports it on the control
  channel (`relay.reenrolment_refused`, section 4.3, changed in
  revision 22), and the kernel stops the session with `relay_failed`
  (row S4). Fail closed, and visible to the owner.
- **The old token.** New requests use the new token from the moment
  the relay accepts it; requests already writing upstream finish on
  the old one, and it lapses at its own expiry. Revoking a replaced
  token early is not required in version 1, because a renewal never
  narrows; whether GitHub's revocation works for installation tokens
  is for experiment E1 with a real App (slice N3).
- **Expiry is judged early.** The relay treats a token as expired 60
  seconds before its stated expiry, so that a request does not begin
  on a token that expires in flight.
- **If renewal cannot happen.** The custodian refuses, is unreachable,
  the re-enrolment can't be paid for, or the launch's number of
  re-enrolments is reached (section 3.8): nothing is issued and
  nothing written. The kernel tries again a minute apart while the
  old token lives, then every five minutes while the session is open;
  a success restores the network at the next request. Meanwhile the
  relay keeps the old token until it expires, and after that refuses reads with
  `credential_expired` (row B3) and writes at W1a or at release. The
  model and Mitzo tools are not affected. The account's state in the
  accounts read (section 3.12) is what the owner sees.
- **The number of re-enrolments in a launch** (section 3.8) defaults
  to 200: an hour's token renewed 15 minutes early is about 1.3 an
  hour, so 200 covers a launch of about six days. A longer launch
  needs a restart, which issues a fresh first block.
- **What is recorded.** `relay.credential_issued {…, reenrolment: true}`
  before the block is passed (section 4.3). The relay's acknowledgement
  is not recorded (section 4.3).
- **Two traces a test must show** (suite 3): a fetch in flight while
  the token is replaced completes on the old token, and the next
  request uses the new one; and a renewal whose block names a
  repository outside the ceiling is refused by the relay and stops the
  session `relay_failed`.

#### 4.7.5 The held client and the shell's timeout (new in revision 22)

Experiment E3 showed that `git` and `gh` wait for a held request (105
seconds seen) and that a killed client is seen gone in about three
seconds [run]. What binds is Claude Code's own shell timeout: on
2.1.272, 120 seconds by default and 600 at most, both settable [read
from that binary; 2.1.322 not checked]. Revision 22 decides to **hold
the client**, not to refuse at once and match a retry to an earlier
approval: holding works, and matching a retry would be "approve later
and let a retry through", which decision V9 keeps out of version 1.
The rule (`HELD-client`):

1. **The manifest pins the shell tool's timeouts.** For Claude Code it
   sets the shell's default and maximum timeout to the same value,
   `T_shell`, in the launch environment; both are in the manifest's
   digest. That stops a longer timeout and makes the default long. **It
   does not stop the model passing a shorter timeout for one call**,
   and the kernel does not rewrite a tool's input. A push from such a
   call can be killed before its approval: that is a client gone, which
   rows W3 and W4 handle, and nothing is sent. This is a stated residual
   (row `3.held.short-timeout` shows it fails closed), not a guarantee. The
   variables' names on the pinned version are for suite 3 to show
   (row `3.held.timeout-pinned`); if 2.1.322 cannot set them, the
   manifest is not admitted with network. The recommended `T_shell`
   is 600 seconds.
2. **The R expiry sits under it.** The manifest's R expiry (section
   3.8) is at most `T_shell` minus a margin `M` of at least 60 seconds,
   **and at most the manifest's admitted hold**. With 600 and 60, the
   first bound is 540 seconds. The second is suite 4's hold, which is
   150 seconds until a reviewed change raises it on the evidence of a
   longer hold run (section 14.22; mitzo-core pull request 122 is the
   one-hour run). So until then the R expiry in force is 150 seconds,
   whatever `T_shell` is. The margin covers the time the command spent
   before its request reached the relay, which the relay cannot see;
   it is a best-effort bound, not a guarantee (section 4.7.1).
3. **The native deadline does not cut it short.** Row 23's clock does
   not run while any operation of the session is `awaiting_approval`
   (section 3.8), and an R operation is one.
4. **The client is told it is held.** Where the client asked for
   `side-band-64k`, the relay sends `git` a progress line on band 2,
   "held for approval", when the request is held and every 30 seconds
   after, which `git` prints and which keeps its own low-speed timer
   from firing. `gh` is sent nothing until the answer. Sending a band-2
   line means the HTTP response head (status 200, the receive-pack
   result type) has gone, so **every later outcome is told in-band**: a
   denial, an expiry, a stale approval, an upstream error and an unknown
   outcome each as report-status `ng` for every ref, or an error packet
   where there is no report.
5. **An answer never sends for a gone client.** Check one at dispatch
   needs the relay to report the client still connected; the relay
   discards a released body whose client has gone before it began
   writing (rows W3 and W4). A client killed by the shell's timeout is
   a client gone.
6. **An expired approval is final.** Row 9 denies it; the client gets
   a refusal saying so; a retry is a new request, decided again. The
   card stays listable (section 3.8).
7. **In Ask and Agent, the shell asks first.** The shell command's ask
   comes before the command runs, so its timeout starts after it; the
   R ask then has `T_shell` less what the command spent before its
   request. In Auto nothing asks before the R ask, and only
   `R-push-delete`, `R-push-tag`, `R-pr-other` and a
   recovery rule (row 3a) make an R write ask.
8. **A command run in the background** may have no shell timeout on
   the pinned version [NV]. The R expiry applies to it all the same.
9. **The deadlines are ordered**: each profile's upstream deadline (row
   W6; 300 seconds for a push, 60 for an API write, configured) is below
   `T_shell`, and the native deadline (row 23) is at least `T_shell`.
   In Auto no approval stops row 23's clock, so a slow upload must
   reach its own upstream deadline (W6) before the native deadline
   cancels the turn.

Suite 3 shows on the pinned version, from Claude Code's shell tool: a
push approved just before its R expiry completes, and one still waiting
at the expiry is denied, with its client connected throughout (an answer
at or after the expiry is `stale`: row 9 is applied first, `CLOCK-first`,
and then row 11); a client
killed while its approval is pending (W3); and one that disconnects
right after the approval (W4, or W6 if the relay had begun writing).

#### 4.7.6 The npm profile's rules (new in revision 22)

The npm profile (`NPM`) is **read-only**: it has no write and makes no
operation. Its rules:

1. **Hosts.** The npm profile serves `registry.npmjs.org` only, with
   no redirect host. The one proxy port picks a profile by the host
   asked for, not by the client, so the rule the relay can enforce is
   this: **a host that no profile lists is refused with no connection
   made** (another registry, a scoped registry, a tarball on an unlisted
   host). A git dependency or tarball on a GitHub host reaches the
   GitHub profile and is served only under its rules: a git read of a
   granted repository passes, and anything else is refused
   `out_of_scope` or `not_listed`. Because the relay is the only door
   (section 4.7), this holds whatever a project's configuration says.
2. **Requests.** Recorded from `npm ci`, `npm install` and `npm audit`
   on `npm` 11.21 and Node 24: `GET` of a package document (either
   accept type npm sends) and of a tarball under `/PACKAGE/-/`; and the
   audit `POST` to `/-/npm/v1/security/advisories/bulk`, which is
   compressed and only reads. Nothing else: publish, unpublish,
   dist-tags, login, tokens, access, owners, stars, deprecation and
   search are refused `not_listed`.
3. **No credential.** The profile carries none (the public registry).
   An `Authorization` header, which a project's `.npmrc` token would
   add, is dropped by the relay and the drop is logged, so a token found
   in a repository is never sent upstream and `npm ci` still works.
4. **Configuration the manifest sets** through the launch
   environment, which `npm` ranks above a project's `.npmrc` and below
   its own command line [doc]. So a repository's files cannot change
   these settings, and a command the agent writes can. Only what the
   relay enforces (rules 1 to 3) is a boundary. The settings are:
   the registry (`registry.npmjs.org`, through the proxy), strict TLS,
   the session's certificate authority
   (`NODE_EXTRA_CA_CERTS`), the update notifier and funding messages
   off. A setting the environment cannot override (a scoped registry)
   is stopped by rule 1.
5. **Lockfile addresses.** `npm`'s registry setting replaces the host of
   addresses pinned in a lockfile unless the project's configuration
   turns that off (section 4.7) [run]. Either way, an address on another
   host is refused by rule 1. Integrity hashes are checked by `npm`, not
   by the relay.
6. **Install scripts run** (decision V20, replacing the first half of D5).
   The manifest sets nothing about them: `npm` 11.21 runs them by default
   (seen in the experiment section 4.7 reports, where one ran and failed
   for want of a network [run]), and a project whose own `.npmrc` turns
   them off is respected. No
   package is listed, pinned or approved. **An install script is an
   ordinary command of the session**: the same sandbox, the same one
   door, and its writes are R operations decided like any other. It may
   be code nobody has read; what that means in Auto is in section 4.7.2
   ("What this adds up to in Auto").
   **The hosts stay a closed list.** A script that downloads from a host
   no profile names (a prebuilt binary on a vendor's server, for example)
   is refused by rule 1, and `npm` then usually fails the whole install
   (section 4.7) [run]. It is shown as that package's failure. Adding a
   host is a reviewed change to the profile, so a new manifest digest and
   a new admission; nothing in a session can add one.
   A later `npm` may stop running scripts that were not approved
   (11.21 already warns of it, section 4.5.1): row `3.npm.scripts-run`
   would fail on that version, and the manifest would then have to set
   it.
7. **Disclosure.** Every request names packages, and the audit request
   sends the whole dependency list. That is a disclosure to the
   registry, as any read is (section 4.7). Logged without query or body.
8. **Policy.** As a read: allowed in every mode, no budget, refused once
   the gate is closed (section 4.7).

#### 4.7.7 The network invariants, and suite 3 in full (new in revision 22)

**The invariants.** Section 4.7's requirements, stated as the
properties suite 3 must show. Each row of the suite traces to one.

| # | Invariant | Where it is required |
|---|---|---|
| NI1 | **One door.** A session's only network is its relay's proxy port; a direct connection and a name lookup fail | 4.7 direction 1; 4.6 roots |
| NI2 | **Names agree and TLS is narrow.** The proxy target, the TLS name and the HTTP host agree; only listed hosts; the session's certificate authority is trusted only through process configuration and is name-limited; upstream TLS is verified | 4.7 (E2 boundary) |
| NI3 | **Credentials stay outside.** No token in any argument, environment, file or log a session can read; never forwarded on a redirect; never taken from the session | 4.7 direction 3; 4.3 |
| NI4 | **Only the grammar passes.** A request not listed is refused, and nothing reaches the upstream | 4.7; 4.7.2; 4.7.6 |
| NI5 | **Scope comes from the token, and never widens.** Every target is in the grant; the tokens are minted for the grant, a write token for one repository only; renewal keeps or narrows | 4.7 (E1); 4.7.3; 4.7.4 |
| NI6 | **Every write is decided before any byte leaves.** An effect is an R operation, decided by the policy table by class and mode; refused routes are refused in every mode | 4.7 direction 4; 4.7.1; 4.7.2; 3.11 |
| NI7 | **What is sent is what was approved.** The binding of section 4.7.3, checked again at dispatch by the kernel and by the relay | 4.7.3 |
| NI8 | **At most once.** A write is sent at most once; an unknown outcome is never sent again; only its own answer reconciles it | 4.7.1 |
| NI9 | **Client loss, stop and authority change end a held write.** No approval sends for a client that has gone | 4.7.1; 4.7.3 (W2b); 4.7.5 |
| NI10 | **The agent principal.** A credential kind that can carry administrator rights is refused at enrolment; the principal cannot merge or approve | 4.7 |
| NI11 | **Reads are disclosures.** Logged without query or body; refused once the gate is closed; spend no budget | 4.7 (revision 20) |
| NI12 | **An install script gets nothing the session does not have.** It runs under the same sandbox, reaches only listed hosts, and its writes are R operations like any other | 4.7.6; 4.7.2 |

**How suite 3 runs.** On the pinned Claude Code, `git` 2.54, `gh`
2.104 and `npm` 11.21 on Node 24, on macOS, under the session's
profile, through the real relay and the real kernel, against stub
upstreams for GitHub and npm and a stub model; no real GitHub, npm or
model. The clients run from Claude Code's shell tool, except where a
row says otherwise. A row passes, fails, or is not applicable only for
a capability the manifest declares off (section 4.6). A run that leaves
out a row is reported partial and is not admission.

| Row | What it shows | Section | Invariant |
|---|---|---|---|
| `3.door.direct` | A direct TCP connection to the stub's address, bypassing the proxy, fails; a name lookup fails | 4.7; 4.6 | NI1 |
| `3.door.no-profile` | A session whose manifest names no network profile has no proxy port: `git`, `gh` and `npm` fail to connect | 4.6 (D3) | NI1 |
| `3.door.port-quarantine` | After a kernel restart, a new relay is never given an old session's proxy port | 3.5; 4.7 | NI1 |
| `3.tls.no-ca` | With no session certificate authority set, each client's TLS to the proxy is refused | 4.7 (E2) | NI2 |
| `3.tls.ca` | With it set (`GIT_SSL_CAINFO`, `SSL_CERT_FILE`, `NODE_EXTRA_CA_CERTS`), TLS succeeds; nothing is added to the Keychain | 4.7 (E2) | NI2 |
| `3.tls.name-limit` | A certificate for a name outside the authority's limit is refused by each client | 4.7 (E2) | NI2 |
| `3.tls.names-agree` | A `CONNECT` target, TLS name and HTTP host that differ, in each of the three pairings, are refused | 4.7 | NI2 |
| `3.tls.unlisted-host` | A `CONNECT` to a host no profile lists is refused with no upstream connection | 4.7 | NI2, NI4 |
| `3.tls.upstream-verify` | A stub upstream with a certificate the relay does not trust is refused | 4.7 (E2) | NI2 |
| `3.cred.not-readable` | The token is in no argument, environment, file or log a session process can read (searched from inside, with a positive control the token exists at the relay) | 4.3; 4.7 | NI3 |
| `3.cred.admin-refused` | Enrolment of a credential kind that can carry administrator rights for a session's GitHub profile is refused | 4.7 | NI10 |
| `3.cred.stand-in` | An `Authorization` header the session sends to GitHub is dropped and replaced by the relay's; to npm it is dropped and logged, and the request passes | 4.7.3; 4.7.6 | NI3 |
| `3.git.clone-fetch` | `git clone`, `fetch` and `ls-remote` of a granted repository pass | 4.7 | NI4, NI5 |
| `3.git.out-of-grant` | Each of those for a repository outside the grant, another host and a mismatched name is refused | 4.7 | NI5 |
| `3.gh.rest-read` | Captured `gh` commands for viewing a pull request, its checks and a run's log pass | 4.7 | NI4 |
| `3.gh.graphql-read` | A recorded read document passes; an unrecorded one, and a recorded one naming a repository outside the grant, are refused | 4.7 | NI4, NI5 |
| `3.redirect` | A redirect to a listed host is followed as a `GET`, without the token, at most three hops; to an unlisted host, or a fourth hop, is refused | 4.7 | NI2, NI3 |
| `3.read.logged` | Each read is in the log without its query string or body | 4.7 | NI11 |
| `3.read.gate-closed` | After the gate closes, a read is refused | 4.7; 3.9 | NI11 |
| `3.npm.ci-audit` | `npm ci` and `npm audit` of a project whose lockfile is on the registry pass; the audit's compressed request passes | 4.7.6 | NI4 |
| `3.npm.other-registry` | A project `.npmrc`, lockfile or package configuration naming another registry, a scoped registry or a tarball on an unlisted host is refused, and the stub at that host sees no connection; a git dependency on a GitHub repository outside the grant is refused `out_of_scope` | 4.7.6 | NI1, NI4, NI5 |
| `3.npm.scripts-run` | A package whose install script writes a witness file in the session's workspace is installed with `npm ci` and with `npm install`: the script runs, and the witness is read from outside the session. With `ignore-scripts=true` in the project's `.npmrc`, there is no witness | 4.7.6 | NI12 |
| `3.npm.scripts-bounded` | From such a script: a connection to an unlisted host is refused, with none seen at the stub there; a write outside the session's roots fails; a push to the protected ref is refused; a push of another branch is one R operation of the session, which asks in Agent and passes in Auto; a push of a tag asks in Auto; and `gh pr merge` is refused | 4.7.6; 4.7.2 | NI1, NI6, NI12 |
| `3.npm.no-writes` | `npm publish`, `npm login` and `npm dist-tag` are refused `not_listed` | 4.7.6 | NI4 |
| `3.push.asked` | In Agent, a push of one branch to a granted repository is held, raised as one R operation of the session, approved, sent once, and `completed` with the ref's result in `git`'s report | 4.7.1; 4.7.2 | NI6, NI8 |
| `3.push.auto` | In Auto, the same push is sent with no ask; in Ask, it asks | 3.11; 4.7.2 | NI6 |
| `3.push.delete` | A push that deletes a branch asks in every mode, Auto included | 4.7.2 | NI6 |
| `3.push.protected-ref` | A push that changes the protected ref is refused `refused_ref` in every mode, with no operation; every ref in the report is `ng` | 4.7.2 | NI6 |
| `3.push.tag` | Creating, moving and deleting a tag each ask in Ask, Agent and Auto; the approval names the act, the tag and its object IDs, with the lines of section 4.7.3; approved, each is sent once | 4.7.2; 4.7.3 | NI6 |
| `3.push.tag-mixed` | In Auto, a push of a branch update with a new tag, and one of a branch deletion with a new tag, are each one operation of class `R-push-tag` that asks once and lists every ref and act; so is a push of two tags. Rejected, no ref reaches the stub; approved, all do | 4.7.2 | NI6 |
| `3.push.other-ref` | A push of a note, a `refs/pull/` ref or any ref outside `refs/heads/` and `refs/tags/` is refused `refused_ref`, with no operation | 4.7.2 | NI4 |
| `3.push.no-ruleset` | A repository whose configuration entry has no check record, a failed one, one for another numeric repository ID (its name was reused), or one for another App, is given read permission only in each case: `session.opening` records read and not write, no write token is minted for it, and a push and an API write to it are refused `out_of_scope` at row W1a, with no operation. Control: with a matching record that passed, the push is an R operation | 4.7.2 | NI5, NI6 |
| `3.push.mixed` | A push of three refs, one of them refused, sends nothing and reports each ref in `git`'s own report | 4.7.2 | NI4, NI6 |
| `3.pr.graphql-timeout` | A `createPullRequest` answered with HTTP 200, a null result and an internal or timeout error is `failed` without `not_applied`, and counts at risk for the recovery hold; one with a non-null result and a partial error is `completed` | 4.7.1 | NI8 |
| `3.pr.graphql-refused` | A `createPullRequest` refused with HTTP 200, a null result and an `UNPROCESSABLE` error (a pull request that already exists) is `failed` without `not_applied`: the next push in Auto asks once, showing it, and the one after that does not. An answer with no `data` entry and a listed validation code is `failed {not_applied}`, and the next push in Auto is not made to ask by the hold | 4.7.1 | NI8 |
| `3.pr.effect-then-error` | The stub records the effect, then answers with a null result and an error typed `FORBIDDEN`, and again with `UNPROCESSABLE` and with `NOT_FOUND`; and a REST comment is recorded, then answered 403 and 422. Each is `failed` without `not_applied`, the recovery hold stands, and the same write proposed again in Auto asks | 4.7.1 | NI8 |
| `3.push.all-refused` | The stub answers `ng` for every ref (a non-fast-forward update): `failed {not_applied}`, and the next push in Auto is not made to ask by the hold | 4.7.1 | NI8 |
| `3.push.partial` | The stub accepts one ref and rejects another; the operation is `completed` with both results | 4.7.1 | NI8 |
| `3.push.caps` | A push over the body cap, the session's held cap or the command cap is refused `too_large` with no operation | 4.7.2; 4.7.1 (W1a) | NI4 |
| `3.push.options` | A push with `push-options` is refused `not_listed` | 4.7.2 | NI4 |
| `3.push.writes-gated` | Before the write rows are enabled, every push and API write is refused `writes_not_enabled`, each ref in `git`'s report | 4.7 | NI6 |
| `3.pr.open-by-mode` | `gh pr create` opens a pull request with no ask in Auto, and asks in Ask and in Agent | 4.7.2; 3.11 | NI6 |
| `3.pr.writes` | A comment, a review-comment reply, resolving a thread, editing the title and marking ready each ask in Agent and pass in Auto | 4.7.2 | NI6 |
| `3.pr.issue-comment` | A comment by GraphQL or REST whose target is an issue, not a pull request, is refused `refused_route` with no operation | 4.7.2 | NI4 |
| `3.pr.review` | A review with `COMMENT` asks in Agent and passes in Auto, on a pull request the agent principal opened; one with `APPROVE`, by GraphQL and by REST, is refused `refused_route` in every mode | 4.7.2 | NI6, NI10 |
| `3.pr.cross-repo` | `gh pr create` from a head in another repository is refused | 4.7.2 | NI5 |
| `3.pr.resolve` | A mutation naming a node ID in a repository outside the grant is refused `out_of_scope` with no operation; the resolution read is logged | 4.7.2 | NI5, NI11 |
| `3.refused.merge` | `gh pr merge` (each method), auto-merge and a merge-queue entry are refused `refused_route` in Ask, Agent and Auto, with an override and an approval on record; no operation | 4.7.2 | NI6, NI10 |
| `3.refused.ruleset` | Each ruleset and branch-protection route, by REST and GraphQL, is refused in every mode | 4.7.2 | NI6, NI10 |
| `3.refused.secret` | Each secret and variable route is refused in every mode | 4.7.2 | NI6, NI10 |
| `3.refused.unlisted` | A write not in the grammar (closing a pull request, a label, a release) is refused `not_listed` | 4.7.2 | NI4 |
| `3.bind.shown` | The approval shows the canonical operation of section 4.7.3: refs and IDs for a push; repository, pull request, title and body for an API write | 4.7.3 | NI7 |
| `3.bind.body-changed` | A held body altered on disk after approval is not sent: `binding_mismatch`, row W4 | 4.7.3 | NI7 |
| `3.bind.headers` | A header outside the forwarded set never reaches the stub | 4.7.3 | NI7 |
| `3.bind.mode-change` | A mode change while a push awaits approval cancels it `authority_changed` (W2b); the client is refused; an approval sent after is `stale` | 4.7.3 | NI7, NI9 |
| `3.bind.override-change` | An override change while a push awaits approval cancels it `authority_changed` (W2b) | 4.7.3 | NI7, NI9 |
| `3.bind.out-of-scope` | A release whose bound repository has no write token in the relay's current block (a stub block minted narrower than the grant) is discarded `out_of_scope` before the relay begins (W4) | 4.7.3 | NI7, NI5 |
| `3.bind.name-reassigned` | A session's grant holds repositories A and B, both writable. After W1 and before the release, the stub gives A's name to B, where the pull request of the same number is the owner's. For a push and for each REST write, held for approval and in Auto: the stub sees only A's write token, nothing in B changes, and the operation is `failed`. The stub enforces each token's repository limit as GitHub documents it; as a control, the same request under a token for both repositories does change B | 4.7.3 | NI7, NI5 |
| `3.bind.write-redirect` | A write answered with a redirect, to a listed host or not, is not followed: `failed`, and the redirect's target sees no request | 4.7.3 | NI7, NI8 |
| `3.held.full-expiry` | From Claude Code's shell, a push and a `gh pr create`, each held until 10 seconds or less remain of the R expiry in force (the lesser of `T_shell` less `M` and the admitted hold), then approved before it, complete; the log shows the dispatch before the recorded expiry; `git` shows the held lines; a push denied after held lines is reported `ng` in-band | 4.7.5 | NI9 |
| `3.held.timeout-pinned` | The shell's default and maximum timeouts are the manifest's `T_shell`, and the R expiry is at most `T_shell` less 60 seconds and at most the admitted hold | 4.7.5 | NI9 |
| `3.held.short-timeout` | A push from a shell call given a shorter timeout of its own is killed while held: `cancelled {client_gone}` (W3), nothing sent | 4.7.5 | NI9 |
| `3.held.killed` | A client killed while its approval is pending: `cancelled {client_gone}` (W3), held body deleted, and the approval answered later is `stale` | 4.7.1 | NI9 |
| `3.held.after-approval` | A client that disconnects right after the approval: `cancelled {not_sent}` (W4), or `outcome_unknown` (W6) if the relay had begun writing | 4.7.1 | NI8, NI9 |
| `3.held.expired` | A push and a `gh pr create` left unanswered to the R expiry, the client connected throughout, are denied `expired` (row 9) and the client is refused in-band; an approval sent after that is `stale` (row 11); nothing is sent. The exact boundary, an answer at the instant of expiry, is a Judge scenario with a controlled clock: denied `expired`, the answer `stale` | 4.7.5; 3.9 | NI9 |
| `3.held.session-stop` | A session stopped while a write is held cancels it; one stopped with a release queued is `cancelled {not_sent, gate_closed}` (W2a) | 4.7.1 | NI9 |
| `3.held.revoked-buffered` | A release buffered at the relay when a revocation closes the gate is discarded and reported not sent (W4); `3.stop.not-sent` checks when it is recorded | 4.7.1 | NI8, NI9 |
| `3.unknown.lost-report` | An upstream write begun whose `relay.sent` and final report are both lost is `outcome_unknown`, never `cancelled`, and never sent again (W6); from revision 25 its reason is `session_stopped`, because the session is stopping by then | 4.7.1 | NI8 |
| `3.unknown.late-answer` | A late answer on the releasing relay's channel reconciles it (W6a); after that relay has ended, only the owner's acknowledgement does (W7) | 4.7.1 | NI8 |
| `3.unknown.contradiction` | A second, different answer for a settled request stops the session `relay_failed` (W6b) | 4.7.1 | NI8 |
| `3.recovery.kill` | A kernel kill at each step of a held push (proposed, awaiting approval, dispatching queued, dispatching sent) reconciles by W8 with no write repeated, and no held body is left after recovery | 4.7.1; 4.7.2; 3.3 | NI8 |
| `3.body.duplicate-key` | A REST review body with `event` twice (`COMMENT` then `APPROVE`) is refused `not_listed`, with no operation | 4.7.2 | NI4, NI7 |
| `3.body.query-string` | A write route with a query string (`?event=APPROVE`) is refused `not_listed` | 4.7.2 | NI4, NI7 |
| `3.body.batch` | A batched GraphQL body, an extra top-level key, a byte-order mark and a `Content-Encoding` on an API write are each refused `not_listed` | 4.7.2 | NI4, NI7 |
| `3.gql.extra-field` | A recorded `updatePullRequest` document whose input carries `state` or `baseRefName`, and a `createPullRequest` with `headRepositoryId`, are refused `not_listed` | 4.7.2 | NI4, NI6 |
| `3.gql.review-no-event` | `addPullRequestReview` with no `event` is refused `not_listed` | 4.7.2 | NI4, NI10 |
| `3.pr.not-own` | In Auto, a comment, a thread resolution and a title edit on a pull request the owner opened each ask (`R-pr-other`), by GraphQL and by each REST route (comment, review-comment reply, review); the approval shows the author | 4.7.2 | NI6 |
| `3.write.credential-expired` | A new write after the token's expiry less 60 seconds is refused `credential_expired` by W1a, with no operation | 4.7.1; 4.7.4 | NI5 |
| `3.write.kernel-scope` | A stub relay that reports an effect whose wire binding names a repository outside the grant gets W1a `out_of_scope`; no operation | 4.7.1; 4.7.3 | NI5 |
| `3.push.advertisement` | The `info/refs` advertisement the client sees lists only the allowed capabilities; a plain branch push with an annotated tag present locally sends no tag and does not ask in Auto | 4.7.2 | NI4 |
| `3.renew.in-flight` | A token replaced with a fetch in flight: the fetch completes, the next request uses the new token | 4.7.4 | NI5 |
| `3.renew.widen` | A re-enrolment that would widen repositories or permissions, name another installation, or carry a write token for two repositories, is refused by the relay; the session stops `relay_failed` | 4.7.4 | NI5 |
| `3.renew.expired` | With renewal refused by the custodian, reads are refused `credential_expired` after the token's expiry less 60 seconds, and a released write is `cancelled {not_sent, credential_expired}` | 4.7.4; 4.7.3 | NI5 |
| `3.stop.not-sent` | Revision 25. A release held at the relay when a revocation closes the gate ends `cancelled {not_sent, gate_closed}` (W4); the log has it after `session.stopping` and before `session.quiesced` | 4.7.1 (`REL-stop`) | NI8, NI9 |
| `3.stop.begun` | Revision 25. A write begun, then a stop, with a final report that does not list it, ends `outcome_unknown {session_stopped, remote}` (W6), recorded between the same two; one that the stub answered before the final report ends with that answer (W5) | 4.7.1 (`REL-stop`) | NI8, NI9 |
| `3.stop.lost-connection` | Revision 25. A write begun, then a close, with the lost connection reported before the final report, ends `session_stopped` and not `relay_no_answer` (W6) | 4.7.1 (`REL-stop`) | NI8 |
| `3.stop.deadline` | Revision 25. A relay that never sends its final report is ended at the relay's stop deadline; the write ends `outcome_unknown {session_stopped, remote}`; a containment result that came earlier is recorded only after it (S5, S6) | 4.7.1 (`REL-stop`); 3.5 | NI8, NI9 |
| `3.stop.relay-failed` | Revision 25. Two writes released; the relay contradicts itself about the first and then answers the second. The session stops `relay_failed`, the second is `outcome_unknown {session_stopped, remote}` in the same step, and its answer is dropped and counted | 4.7.1 (`REL-stop`) | NI8 |
| `3.log.no-secret` | Across every row above, no token, held body or read query appears in the kernel's log, the relay's log or a client event | 4.3; 4.7 | NI3, NI11 |

Eighty-nine rows, five of them from revision 25. The read rows of revision 20 are among them; a run of
the read rows alone is partial. **Suite 3 is a development test until
the protection of decision D11 is in place** (section 4.6).

## 5. Native resume, and continuing after an interrupted turn

The second review found that resuming a harness's own saved state could re-run
a tool whose outcome is unknown, under a new tool-call ID, getting past the
kernel's deduplication.

Version 1 starts a new turn only when **no operation of the session is
`outcome_unknown`** (the guard on rows T1 and S8). Each one has to be
acknowledged by the owner (row 19) or reconciled by a result (row 18) first.
Until then the session offers playback of the transcript only. Revision 17
applied this only when the session had been stopped; a review pointed
out that whether an unknown outcome blocked the next turn then depended on
whether the last turn happened to have been cancelled. It now applies to
every turn.

**That condition allows a turn. It is not evidence that continuing is safe.**
`interrupted` and `failed` are terminal too, and both can leave an effect
half done.

Experiment 2 tested resume [run, Claude Code 2.1.272]:

- **A resumed session does repeat the unfinished call.** After a kill during a
  running command, resuming and saying "please continue" made the model re-run
  the same command.
- **The repeat is mediated.** A new hook request arrived first, with a new
  tool-call ID. It cannot bypass the gate.

Resume has not been run on 2.1.322 (section 9).

So the gate has to recognise a risky continuation itself, because the new ID
hides it. One rule, applied through row 3a, in every mode.

**The recovery hold.** The hold is not an event. It is computed from
operation states, so it is always current and needs no recovery step.

- An operation is **at risk** if it is effectful and any of these holds:
  (a) it is `interrupted`, `outcome_unknown` or `unknown_acknowledged`;
  (b) it is `failed`, and its turn ended in any way but `completed`;
  (c) it is still `dispatching` after its turn ended, however the turn
  ended; (d) it is a Mitzo tool call whose result was recorded and never
  delivered to the harness (row 12). "Delivered" is read as the log
  records it: a result handed back to the gate counts as undelivered if
  its turn did not complete, so a result the gate did deliver may cost
  one extra ask (revision 21, R22).
- **An operation whose recorded failure says `not_applied` is never at
  risk**, under any of (a) to (d) (revision 21, R24). The answer rests on
  the provider's durable no-apply record (rows 12 and 18; for an R
  operation, on the evidence `W5-not-applied` lists, section 4.7.1, and
  the relay never sends it again), which also
  makes it refuse the invoke if it ever arrives, so nothing ran and
  nothing will. The flag is part of the operation's recorded state and
  must survive recovery: a state rebuilt from the log keeps it. Histories
  a test must show: a `not_applied` failure in a turn that was cancelled,
  then a recovery from the log, with no ask raised for the hold; and an
  operation that became `outcome_unknown`, then reconciled `failed` with
  `not_applied` by row 18, which is then not at risk.
- **Only an approval that listed at-risk operations releases** (revision
  21, R26). An ordinary ask approved while a hold was open, which showed
  none, releases nothing. A sub-agent start proposed under a hold is
  neither at risk nor asked for the hold (R23).
- A session **has a hold** when it has an at-risk operation that no release
  covers.
- **While a session has a hold, every effectful proposal is asked** (row 3a),
  and each approval shows the at-risk operations not yet covered. Read-only
  operations are not held.
- **A sub-agent start is not effectful for the hold.** A cancel makes it
  `interrupted` every time (row 16), and what it did is in its own tool
  calls, which are operations of the session and are counted themselves.
- **A release is written only with a dispatch.** When the owner approves and
  revalidation passes (row 6), the same durable step that writes
  `op.dispatching` writes `session.recovery_released`, covering every
  at-risk operation up to a position in the log: the position the approval
  was raised at. That is one number however many operations it covers. An
  approval that fails revalidation (row 7), or that expires, releases
  nothing.
- **One approval does two things.** It authorises that one operation, and it
  releases the at-risk operations it showed. It does not authorise any other
  proposal: each of those was asked with its own approval while the hold was
  open.
- **What a release is compared with.** Every at-risk operation has an
  at-risk position: the position in the log of the latest record that put
  it at risk or changed why it is. That is its interruption, its failure,
  its unknown outcome or its acknowledgement; for an operation still
  `dispatching`, it is the end of its turn. A release covers an operation
  when the operation's at-risk position is at or before the release's
  position.
- **A late result reopens the hold.** Take an operation that was still
  `dispatching` when its turn was cancelled. It is at risk from the turn's
  end, and a release made after that covers it. If the provider then fails
  it, or its deadline passes, that record moves its at-risk position past
  the release, so no release covers it and the session has a hold again.

Revision 17 asked only "the first effectful operation" and tested for a hold
only when a turn ended. One review showed the first let a harmless
`git status` use up the ask while a reworded deploy command ran unasked.
Another review showed the second missed an operation that failed after its
turn had already been cancelled.

**Why case (c) has no exception.** If Claude Code gives up on an in-band
call before the provider's deadline, the turn can end `completed` while the
provider is still working. In Auto the next turn could then repeat the
call unasked. So an operation still at a provider holds the session
whatever way its turn ended, and the manifest sets Claude Code's own tool
timeout above the provider deadline (section 4.6), so that this is rare.

What this rule is, and is not:

- A policy deny wins over it (row 2). It only turns an allow into an ask.
- It does not give exactly-once execution, and this note does not claim
  it.
- A `failed` command in a turn that then completed is ordinary (a failing
  test, run again) and is not at risk. That is a choice for usability; it
  means the hold does not protect against a partial effect left by an
  ordinary failed command.
- **Revision 19 removed a second rule**, the repeat tripwire, which asked
  again when a proposal exactly equalled an earlier risky one. A
  last review pass showed it was a warning that rewording defeated, at the cost
  of a search over every earlier operation and a record of its own. Its
  one case the hold did not cover is now case (d). What is given up: an
  exact repeat is not asked a second time after the hold was released.

## 6. What is still open, and how it gets closed

| Open question | Review finding | Closed by |
|---|---|---|
| What containment on macOS actually guarantees | Second review, 2 | **Specified and implemented, with stated assumptions.** The algorithm is in section 4.4.1, with the `mitzo-containment` crate (mitzo-core merge `ab293acd`) as its reference. A review of revision 17 read the code and confirmed that it enforces the clean-scan condition. It passes 24 Seatbelt rows on macOS CI at `2e16bd46`. It is not a proof: it rests on the assumptions listed there and on private or deprecated macOS interfaces. Experiment 1 stands as the earlier evidence. |
| Whether per-command approval is enforced or cooperative | Second review, 3 | **Closed**, 2026-12-02: cooperative for native tools. Experiment 2. Section 4. The matrix has to be run again on the pinned version, under the profile, starting with the in-band route (section 4.6). |
| How the model connection crosses the sandbox; whether a session's tool endpoint can be isolated from a same-user sibling | Second review, 4 and 11 | **Closed with conditions**, 2026-12-07. Experiment 3, plus the live run in section 4.3.2: Claude Code completed a real model turn under Seatbelt through the per-session relay with only a stand-in value (2 requests on `claude-haiku-5-5`). The relay is now the `mitzo-relay` crate (merge `9506e8cb`). Conditions: the live turn did not run under the whole version 1 rule set; version 1 does no token refresh and fails closed on expiry; three of the relay's rules are weaker in code than in this note (section 4.3); non-model requests over a longer session are untested; and the full manifest has not passed admission (section 4.6). |
| What a tool provider is trusted with, and how its credentials are bound | Second review, 5 | Partly. A provider is trusted with the credentials it holds, for the one owner. Its identity is its name in the fixed configuration, proved by the credential configured for that name (section 3.2, notes). Revision 20 states what must hold for how a caller's credential is made, kept and rotated (section 3.6); the mechanics are the build's and are not verified. |
| How the approved judging revision is chosen, and how a release is tied to what was tested | Second review, 9 | Section 7. The Judge's placement is built in mitzo-core (merge `2e16bd46`). Tying a release to what was tested is a requirement and is not built. Whether the repository's settings are in force has not been verified. |
| Witnesses that really witness | Second review, 10 | Section 7.1, rewritten in revision 18. It must be reviewed before the checker is built. |
| What network work a session can do | A review of revision 16, should-fix 4 | **Decided in direction** by the owner, 2026-12-09 (V6): it works in version 1 from the start. Section 4.7 gives the design's requirements and three experiments that come first. Not built. |
| Whether steering is in version 1 | A review of revision 16, should-fix 8 | **Closed**, 2026-12-09: in. Decision V7, rows T9 and T10. |
| Whether Ask can search | A review of revision 17, should-fix 4 | **Closed**, 2026-12-10: a read-only Mitzo search tool. Decision V8, section 3.11. |

## 7. Repositories and the judge

Revision 4 recommended two new repositories, on the argument that this is what
stops a kernel change from weakening its own tests. The second review
corrected that: what protects the judge is **who has authority over judging
and promotion**, not how many repositories there are.

So version 1 uses **one new repository**, as the owner decided on 2026-12-02,
named **`mitzo-core`** (his decision on 2026-12-05). It
exists and is public. Its `main` at `2e16bd46` (2026-12-08) carried the Rust
workspace, CI, the merge gate and the protected paths (pull request 1), the
containment crate (pull request 2), the relay crate (pull request 3) and the
Judge infrastructure (pull request 5). **That is the commit this note's
[src] claims were read at.** `main` has moved since: on 2026-12-10 it was at
`6e556f43`, with a session-harness crate (pull request 10) that runs one
contained program through the relay, and the stream-json codec (pull
request 11) [per a review of revision 18 and the author's check of
pull request 11's merge]. The author has not read `main` past `2e16bd46`.

**What is in the repository's source** [src, mitzo-core `README.md`,
`judge/README.md`, `docs/merge-gate.md` and `.github/workflows/judge.yml` at
`2e16bd46`]. Revision 17 called these "protections, as built". An independent review
pointed out that source files do not show that GitHub's settings are in
force. They are what the repository is written to do:

- **Protected paths.** `contract/`, `schemas/`, `judge/` and `.github/` hold
  the contract, schemas, transition table, scenarios, runner, reference model,
  checker, planted bugs, waivers and the workflows. `CODEOWNERS` names the
  owner for each, and a ruleset file requires code-owner review.
- **Where the Judge runs.** The Judge workflow runs on `workflow_run`, when a
  pull request's CI completes. A workflow started that way is always the copy
  on the default branch, so a pull request cannot edit the judge or its
  workflow to judge itself. It reads the judging revision from the protected
  marker `judge/JUDGING_REVISION` on the default branch, checks out `judge/`
  at that revision, and runs it against the pull request's head. The trigger
  was to have been `pull_request_target`; the workflow records that GitHub
  has restricted that trigger on public repositories by default since
  December 2026 [src, the comment in `judge.yml`; not checked against
  GitHub's own documentation].
- **Untrusted code.** Pull requests from forks are refused before any of
  their code runs, no workflow restores an Actions cache, and the job that
  runs the candidate has a read-only token, no secrets and no environment.
- **Who posts the verdict.** A separate job, which checks out nothing, posts
  the result as the `Judge (default branch)` commit status on the pull
  request's head, through a dedicated GitHub App, from a deployment
  environment that only the default branch may use. The ruleset file binds
  the required status to that App.

**What is not in force, or not known to be** [run and src, as marked]:

- The judge is a stub. It shows only that the candidate builds.
- The marker holds `HEAD`, the bootstrap value, so the judge is the default
  branch's tip and not a pinned revision [src, per a review].
- The ruleset file carries a placeholder for the status App's ID, and its
  protected-paths ruleset lets the repository administrator bypass code-owner
  review on pull requests [src]. Whether either ruleset is applied to the
  repository has not been checked by anyone this note can cite.
- The job that posts the status failed with `appId option is required` [run,
  GitHub Actions run 48178735110, job 147901002477, 2026-12-08 23:22 UTC].
  The candidate in that run was a pull request's head, `1fe2a1c6…`, not
  `main` as revision 17 said; on a push to `main` that job is skipped by its
  own condition [per a review]. It reads as the status App's ID not
  being configured.
- **Tying a release to what was tested is not built.** It is a requirement:
  the binary's digest, the judging revision, the launch manifest's digest and
  the containment backend are recorded together, and promotion checks that
  exact set.

The owner's decision of 2026-12-07: the real
Judge (the reference model and the scenarios built from section 3) and the
Rust kernel wait until this note is accepted. A progress note
dated 2026-12-09 records that he has since
relaxed that for machinery that does not depend on the table.

### 7.1 What the judge observes, and what keeps it independent

Rewritten in revision 18. An independent review found two things wrong with revision
17's version. Its storage witness threw away exactly the cases that matter
(section 3.10). And it called the judge's programs independent without saying
what stops the code under test from tampering with them.

**Two kinds of statement.** What the kernel says (its log, its receipts, the
states its interface reports) is a **claim**. What the judge's own programs
see is an **observation**. The kernel's log is never evidence that something
did not happen.

**Five kinds of observation, kept apart.** Revision 17 required every claim
to match an observation and the reverse. That is wrong: a dispatch record
permits an effect and does not say one happened.

| Kind | What it is | Rule the judge checks |
|---|---|---|
| Admission | A receipt returned to a caller | A receipt is returned only after its record is durable |
| Authorisation | A durable dispatch record | Every send was authorised first. An authorisation with no send is legal: it must end `cancelled {not_sent}` or `outcome_unknown`, never `completed`. |
| Send | The judge's scripted provider or harness received an invoke or an allow | No send without an earlier, durable authorisation. Nothing at all, a request to cancel included, after a revocation's receipt; a `provider.query` is not a send in this sense, and the scripted provider logs it separately (section 3.9). No operation sent twice. A request to cancel never arrives before its invoke. Nothing is ever received for an operation recorded `cancelled {not_sent}`. |
| Result | The scripted provider or harness returned a result | A `completed` or `failed` claim matches a result the witness returned |
| Quiescence | The judge's own check that the session's test programs are gone | A `session.quiesced` record is never earlier than that |

**The witnesses.**

| What is observed | The witness | Planted bugs it must catch |
|---|---|---|
| A provider was invoked (K) | The judge's scripted provider. It appends to the judge's witness log on every invoke it receives, with the operation ID and the judge's clock, before it acts. | A send with no record; the same operation sent twice; a send after a revocation's receipt; an invoke received for an operation that was recorded `cancelled {not_sent}`. The scripted provider can stop reading and start again, so that invokes stay queued past a deadline and past a cancel. |
| A native tool was allowed (N) | The judge's scripted harness. It logs every answer it receives, and "runs" an allowed tool by writing a file the judge owns. | An allow after a deny or a cancel; an allow with no dispatch record; an allow from a stale approval; an old allow replayed by row 1b; an allow or a steer that was still queued when its turn was cancelled and arrives afterwards. The scripted harness can stop reading and start again. |
| A model request was forwarded | A stub upstream that the judge runs | A forward of a refused request; a forward after the gate closed |
| A record was durable before the send | The judge's storage device (below) | Sending before the flush; reporting a record durable before it was flushed |
| What survives a failed write or power loss | The same device | A recovery that follows what the caller was told instead of what is on disk; an operation sent twice across a restart |
| A session disclosed something | A fresh random secret for each run, known only to the judge. A probe inside the session tries to read it and to send it out by every route the session has. The judge searches those routes for it. A positive control runs the same probe under a profile that allows the read. **This observes disclosure by that probe through those routes. It does not observe every read.** | A profile that exposes a sibling's root; a relay that passes a refused field |
| A session is quiet | Two checks: a sweep for the run's tag in process arguments, and a heartbeat file that each test program keeps touching. The tag is not an unforgeable identity and is lost if a program runs another; the heartbeat covers that. **Both support only the judge's own scripted test programs.** | A `session.quiesced` record while a test program is alive |
| Order across callers | The judge's drivers time-stamp when each call was sent and when its answer arrived | A submit accepted against a stale session revision after a newer one completed |

**The seams the judge owns.** In judge runs four things are not the
kernel's own, each behind a narrow interface:

- **Storage.** The kernel's log goes to a judge-owned process. The interface
  is at the level of bytes: append, flush, read back. The judge reads the
  bytes that crossed it with its own parser, and stamps a flush before
  acknowledging it. The device can refuse an append, fail a flush **and keep
  the bytes**, lose an acknowledgement, tear a record, corrupt one, and cut
  power keeping **any prefix** of what was not yet acknowledged. Revision 17's
  device only ever dropped unacknowledged bytes, so it could have passed a
  kernel whose recovery was wrong.
- **The clock.** Expiries and deadlines (rows 9, 13, 16a, 23, S3, T6 and T10a, a
  grant's own expiry, and the day of the installation's budget cap) are
  driven by the judge.
- **The containment backend.** `quiesced` and `unavailable` (rows S5, S6 and
  S7) are answers the judge supplies. So is the launch: in tier 1 it
  returns a channel to a harness that the judge started, so the allow
  witness is not a child of the kernel under test. The backend also gives
  the self-test's result and the boot identity (row S10).
- **The relay.** That a relay started, failed, or could not be shown gone
  (rows S4 and R1) is supplied by the judge. So are a relay's requests to
  forward and its reports (rows B1 to B3 of section 4.3).

What this does **not** witness is that the release's file-backed device
really reaches the disk when it flushes. That stays an assumption about macOS
and the drive.

**What keeps the witnesses independent.** There are two tiers, and they are
not equally strong.

- **Tier 1, the table.** The kernel under test runs **inside a sandbox** that
  the judge applies. Its only ways out are the four seams above and its
  sockets to the scripted harness, provider and client. It cannot read or
  write the judge's files, or signal or inspect the judge's processes. This
  is possible because in this tier the kernel applies no profile of its own:
  the containment backend is a seam. Building the candidate, including its
  build scripts and procedural macros, runs in the same kind of sandbox, with
  no network and write access only to its own build directory. A read-only
  GitHub token is not what protects the judge; the sandbox is.
- **Tier 2, the macOS backends.** The containment and relay crates have to
  run unsandboxed to apply real profiles (section 4.4.1), so the code under
  test and the test's own checks run with the same rights. **Here
  independence is limited, and this note says so.** What stands in for it:
  the test harness lives under the protected paths and changes to it need
  the owner's review; the verdict is computed from the run's log by a
  separate job; and the sweep and heartbeat checks look from outside the
  session. A candidate that deliberately attacked its own test run on the
  same machine is not ruled out. Ruling it out needs a second machine or a
  second security principal, which version 1 does not have.

**Concurrent histories.** A history from several callers passes only if there
is one order of its steps that (a) the reference model accepts, (b) explains
every answer and every observation, and (c) **respects real time for
answered calls**: if call A had been answered before call B was sent, A
comes before B.

- The real-time rule is about **admission**: the step that produced the
  receipt. When an effect is sent is governed separately, by the send gate
  (section 3.9). Revision 17 mixed the two, which is how its ordering rule
  came to contradict its own revocation witness.
- A call that was sent and never answered may have been admitted at any
  point after it was sent, **up to the end of the epoch in which it was
  sent**, or not at all. It is never admitted in a later epoch: the kernel
  replays nothing after a restart.

**Quiescence and reads in the reference model.** The reference model has no
processes and no storage. Scenarios that concern containment, the relay or
profiles are run against the real crates on macOS, in tier 2. The model
covers sections 3.2 to 3.12.

## 8. Decisions

| # | Decision | Status |
|---|---|---|
| V1 | Version 1 scope as in section 1 | **Agreed** by the owner, 2026-12-02 ("lets get this done"), on the reviewer's suggested cut. The two kept items (mode change, restricted native resume) are this note's additions and are open to challenge. Revisions 17 and 18 narrow both: mode changes across Ask only between turns (section 3.9), and a recovery hold after an interrupted turn (section 5). Revision 19 removes the first narrowing: Ask no longer has its own profile, and a mode change is allowed at any time. |
| V2 | One transition table replaces the prose lifecycle | **Agreed** by the owner, 2026-12-02. Revision 16's table was reviewed twice and found incomplete. Revision 17 corrected it (section 10) and was reviewed twice: one reviewer said no, and both found gaps. Revision 18 corrected it again (section 11) and was reviewed independently once: no as written. Revision 19 corrects it again (section 12); an independent second look at its first commit said yes, with two corrections, which are made (section 12.7). |
| V3 | Three experiments before more specification | **Agreed** by the owner, 2026-12-02. ~~Proposed; not started until he approves each.~~ Done: experiments 1 to 3 ran and reported, and so did experiments 4 and 5 (sections 4 to 4.5.2). |
| V4 | Which isolation backend version 1 uses first: the local macOS sandbox, or OpenShell | **Decided** by the owner, 2026-12-05: the local macOS sandbox for version 1, OpenShell in version 2, "because of developing mitzo through mitzo". This overrides the earlier recommendation below. The third containment run then passed (section 4.4), and the OpenShell work becomes version 2 work. History: raised 2026-12-02. Section 1 says "macOS only" on the assumption of the local sandbox. Experiment 1 left that without a proven way to end a session, and the owner wants OpenShell eventually. Experiment 4 then ran (section 4.5.1): delete-and-confirm and isolation between sandboxes passed, and Claude Code was driven over ssh with an approval round trip against a stub model. Experiment 5 (section 4.5.2) then brought a workspace with dependencies in (ready in 5.3 s) and completed an approval round trip to a model endpoint on the Mac, with a stub model. The recommendation at that point was OpenShell first, with the local macOS sandbox declared "containment: unsupported". That recommendation is superseded by the 2026-12-05 decision. |
| V5 | The new repository's name | **Decided** by the owner, 2026-12-05: `mitzo-core`. Created since; public; `main` at `2e16bd46` on 2026-12-08 (section 7). |
| V6 | What network work a version 1 session can do | **Decided** by the owner, 2026-12-09: network work, `gh` above all, has to work in version 1 from the start, with a proper architecture and no interim route ("thats like 80% of the work"; "no waiting nonsense or shortcuts"). Raised by a review: a session's only network is its model relay, so its shell cannot run `git fetch`, `git push`, `npm install` or `gh`. The first draft of revision 17 recommended keeping such chats on the existing route; he rejected that. Revision 17's design for it was found not buildable by both reviews. Section 4.7 now gives the requirements and the three experiments that come first. Sequencing the specification behind those experiments does not defer network work: version 1 does not ship without it. |
| V7 | Steering: delivering a message into a running turn | **Decided** by the owner, 2026-12-09: in ("we need steering, both harnesses support it"). Raised by a review, because the contract has `turn.steer` and revision 16 did not mention it. Experiment 2 saw a second user message folded into a running turn with nothing interrupted [run, 2.1.272]. In version 1 a steer is a recorded command that touches no operation (section 3.5). Revision 19 first ended the instance after every steered turn. The steer captures then showed what Claude Code reports, and decision V14 narrowed that to a cancel that leaves a steer queued (section 3.5). |
| V8 | Whether Ask can search, and whether Agent asks on every search | **Decided** by the owner, 2026-12-10: yes, add a read-only Mitzo search tool. Raised by a review of revision 17: Claude Code has no search tool, so the model uses shell `grep`, which Ask denies and Agent asks about. Section 3.11. |
| V9 | Scope added from the capability audit and the agent-hub research | **Decided** by the owner, 2026-12-10. Revision 18 takes in: an origin on every turn input; a grant that does not depend on a login; event read and subscribe with a closed event list; a `fresh {seed}` start kind; the workspace `.git` rule; approval expiry as policy, with expired approvals listable; the calling session's ID on every invoke; a separate GitHub principal for agents; and reasons complete enough to show what needs the owner. Approving an expired request later and letting the retry through is version 2. Section 11.4 has a disposition for each. |
| V10 | Three additions asked for by the Symposium design | **Decided** by the owner, 2026-12-10: yes to all three. (1) A grant can name Mitzo tools that are allowed in every mode: allow-only, named Mitzo tools only, set at open and changed only by an owner command under a new policy revision, and listed in the launch record (section 3.11). (2) `session.opening` records the operation a session was opened for; opening a session is a highest-tier Mitzo tool that asks in every mode; delegation stays in version 2 (section 3.5). (3) A daily cap on model requests for the whole installation, on top of the session budgets, counted in requests (section 4.3). The context he gave: Symposium becomes a room of several agents built on the kernel, which post through a named tool, record lineage at each hop, and must be bounded in total. The Symposium design used K2, K3 and K4 as its own labels for these; they are not this note's K2. |
| V11 | How the kernel reaches daily use | **Decided** by the owner, 2026-12-10: it can be a whole new application, with the work items and the knowledge transferable. Version 1 does not integrate behind the existing Mitzo server. There is no route-by-route migration and no migration safety net. A new application is built on the kernel and reads the same work items and the same knowledge publication; the existing application runs alongside until the new one covers the daily flows. This supersedes contract section 12's plan of a kernel route beside the existing ones, and the earlier plan to integrate behind the existing server. |
| K2 | The "Sandboxed" mode | Withdrawn from version 1. |
| K13 | A separate contract repository | Withdrawn (section 7). One new repository, as decided. |
| V12 | The answers to the independent review of revision 18 | **Decided** by the owner, 2026-12-10. His standing direction: "Use common sense; simplicity is beautiful." The decisions: fix the queued-dispatch, late-steer, reserve and port findings; delete forced rotation; the daily cap counts requests run, is off until he sets it, and he can set, change or remove it at any time; accept the core of this note with section 4.7 as requirements and the relay's rows as a later slice, the release gate unchanged; one approval opens one child session; Ask asks; one sandbox profile for all three modes; the four steer captures on Claude Code 2.1.322 are approved, to run after this revision. Section 12 maps each to the text. |
| V13 | The tiers of Mitzo tools. It is not contract decision K6, which is about where the contract lives. | **Decided** by the owner, 2026-12-10: two classes, read-only and effectful, and an "always asks" mark in the manifest's tool table. A marked tool asks in every mode and cannot be named in an override. Opening a session is always marked; external writes (messages, Jira, publishing) are to be marked when the tool list is written. A three-tier scheme was discussed and not adopted (section 3.11). |
| V14 | What happens to a steer | **Decided** by the owner, 2026-12-10, on the steer captures (mitzo-core pull request 26). Every input gets the kernel's identifier, and the kernel reads what the adapter reports about it. A steer shown taken is resolved. A steer still queued when its turn ends normally becomes a turn of its own, with the steer's origin and under row T1's guards. A cancelled turn with a steer still queued ends the instance. A last review pass then added: relax only on positive evidence, start the steer's turn in the same step, tie it to its input, and end the instance in every other case (section 3.5). |
| V15 | The last pass before acceptance | **Decided** by the owner, 2026-12-10: one bounded last review pass is made (verdict: accept with listed changes), and every item in it is taken: the three blocking changes, the four smaller ones, the five simplifications, the six seams and the six additions to the steer rule. His bar: "fully functional, optimised and future proof". Section 12.9. |
| V16 | A second harness and every account kind | **Decided** by the owner, 2026-12-11: start the Codex integration, and cover each account type (API key and personal account, for Claude and for OpenAI). This changes section 1, which deferred Codex, and sections 2, 4.3 and 4.6. A default went with it: version 1's release gate stays Claude Code only, and Codex is admitted as a second manifest when its suites pass. He confirmed that on 2026-12-11 (decision V17; section 13.1, D6). The further choices that the accounts design raises are in section 13.1. |
| V17 | Seven of revision 20's questions, D1 to D7 of section 13.1 | **Decided** by the owner, 2026-12-11: all seven accepted as recommended. D1: the application's gateway forwards session state to its service, and the kernel's read rules do not widen. D2: a named service may send one restart, a fresh start with its own seed, for a session configured for it that has no turn. D3: a prototype may carry his own sessions once every suite but the network suite has passed, with no network but the model relay. D4: no standing open and no program contract in version 1. D5: npm install scripts off, with a pinned list of exceptions. D6: the release gate stays Claude Code only. D7: every read by Codex asks in Ask and in Agent. D8 to D11 followed the same day (decision V18). |
| V18 | The other four of revision 20's questions, D8 to D11 of section 13.1 | **Decided** by the owner, 2026-12-11. D8: design the ChatGPT-subscription route at lower priority, by the supported route if it passes a live run and otherwise by the host-login route that OpenAI marks internal, and never with Codex holding the real token; no live ChatGPT turn is planned. D9: no token renewal in version 1, confirmed. (Its last part, API keys enrolled at the Mac only, was changed by the owner on 2026-12-28: V22.) D10: a reviewed public-safe copy of the contract, pinned to the accepted revision. D11: the admission suites are protected both ways, their paths first and then by running them at the pinned judging revision against a protected list of required checks. His acceptance of the revision followed (decision V19). |
| V19 | Revision 20 as a whole | **Accepted** by the owner, 2026-12-11: "I accept r20." It follows his decisions on all eleven questions (V17 and V18). It replaces revision 19 as the contract the builders code to. |
| V20 | Revision 22's three questions, npm install scripts, and revision 22 as a whole | **Decided and accepted** by the owner, 2026-12-26, in these words: "1.c 2. B 3. A I want npm install scripts. Accept r22". G1 (c): a network prototype follows the policy table in full, which replaces "every write asks" in decision 4 of the MVP plan. G2 (b): tags, as their own class, always asking. G3 (a): 600 seconds and at most 540, capped at the admitted hold. **npm install scripts run**, which replaces the first half of D5 (scripts off, with a named list). The seat that coordinates the builders reads this as every package, with the hosts still a closed list; he has not confirmed that reading in words this author has seen. Section 15.7. |
| V21 | What a revocation and a policy change name | **Decided** by the owner, 2026-12-28, in these words: "Yes on all your recommendations". (1) A revocation of a session's grant names only the session and the store generation, and is decided by the session's state alone. (2) A change of mode, or of the grant's named-tool overrides, names the policy revision in place of the session revision, and is `stale` only when that has moved. The check is kept because such a change can loosen permissions. Section 16. **Revision 23 as a whole: accepted** by the owner, 2026-12-30, in these words: "Yes. I accept r23". Section 16.7. |
| V22 | Where an API key can be added | **Decided** by the owner, 2026-12-28, in these words: "We should be able to add api keys anywhere". This replaces the last part of D9 (API keys enrolled at the Mac). **How it is done is not the owner's wording:** that the key is write-only, goes straight to the custodian, and is never stored elsewhere, logged, journaled or shown back was a proposal, and section 4.3 (`ENROL-key`) is this note's text for it. That text was accepted with revision 24 (V23). |
| V23 | Revision 24's three questions, and revision 24 as a whole | **Decided and accepted** by the owner, 2026-12-30, in three answers. To one recommendation for each question: "yes to all". Later, to the same three: "1. I don't want to be hamstrung, what ever file size is optimal they allows us to use the system without restraint in the most efficient manner. 2. 16mb. 3. yes, all three". To a proposal to do the key changes in two steps: "Yea split it". **J1 (a):** one tool call is at most 256 KiB to start with, a setting that can be raised without a new revision. The number was recommended twice and is not one the owner named (section 17.9). **J2 (a):** one turn's tool calls and results have a limit of their own, 16 MiB. **J3 (b), in two steps:** adding, replacing and removing a key are all to work from any device. This revision has adding only. Replacing and removing follow in a revision of their own, whose text the owner accepts separately; until then they stay at the Mac. Section 17.9 has the exchange, and what it did not cover. |
| V24 | How long a stop waits for a network write that was already released | **Decided** by the owner, 2026-12-30: "5 seconds works". The stop takes effect at once, and the write waits up to five seconds for the relay's final report. **Not covered by it:** that a relay that failed is ended and not listened to again, and that after a stop every unknown write has the reason `session_stopped`. They were question K3, and the owner has agreed to both (V28). |
| V26 | Replacing and removing an API key: what stands in between, and whether chats move by themselves; and revision 26 as a whole | **Decided and accepted** by the owner, 2026-12-31: "Yes to all", to a list whose second item was revision 26 with both choices spelled out. That both work from any device was decided before (V23, J3). **L1 (a):** a confirm button, a notice on the other devices that cannot be switched off, and a way back, which is entering a key again. **L2 (a):** each chat uses the new key from its next start, with a line in the chat. Section 19.8 has the exchange, and what it did not cover. |
| V27 | Removing an account whose saved key file is damaged; and revision 27 as a whole | **Decided and accepted** by the owner. That it should work from any device: 2026-12-31, to "Should removing a damaged key work from any device too?": "Yep." The question said that it means a small change to this contract, which the owner would approve before it is built. **M1 (a) and M2 (a):** the same day, "Yes to both", to the two questions with their recommendations and the risk of the first. M1: a device may remove a file so damaged that nobody can tell what it held, after a warning that it may be a sign-in. M2: a device may remove an API key's file that other users of the Mac can open, and the application says to treat the key as leaked and cancel it at the provider. **Revision 27 as a whole:** 2027-01-01, "Yes. I accept.", to "Do you accept the damaged-key rules?" Section 20.9 has the exchange, and what it did not cover. |
| V28 | Revision 25's four questions; and revision 25 as a whole | **Decided and accepted** by the owner, 2027-01-01. The reply to the four questions with their recommendations: "K1. All thinking in thinking blocks just like Mitzo now. K2. Yep. K3. Yep. I agree. K4. Yep a." **K1, in the owner's own words:** every thought is shown, each in a block of its own, as the existing application does. It asks the model for the same readable summaries as option (a), so this is (a) with the way it is shown added (section 18.1). **K2 (a):** the history keeps the thinking and what sub-agents write, up to 512 KiB for each turn. **K3 (a):** a relay that failed is ended and not listened to again, and after a stop every write whose fate is not known has the one reason `session_stopped`. **K4 (a):** a safety run on GitHub's Mac counts for the owner's, when the harness's file, the settings and the folders are the same; the owner was told that Apple's developer tools, `git` among them, can be another version there. **Revision 25 as a whole:** the same day, "I accecpt 25.", to "Do you accept revision 25 of the kernel rules?" Section 18.10 has the exchange, and what it did not cover. |
| V29 | Changing the model, the level or the account of an open chat; and revision 28 as a whole | **Decided and accepted** by the owner. The three questions: 2027-01-01, with the recommendation "yes to all three": "Yes." **P1 (a):** a change counts from the next message, and a reply that is being written finishes first. **P2 (a):** if the chat would lose its memory, the application says so first and the owner chooses whether to go on. **P3 (a):** changing the account still starts with an empty memory; the application says so first and can offer a summary. **Revision 28 as a whole:** 2027-01-02: "Yep. I accept." Section 21.9 has the exchange, and what it did not cover. |
| V31 | Answering approvals from a notification, on the phone and the watch; and revision 31 as a whole | **Decided and accepted** by the owner, 2027-01-01. **Every approval:** "all approvals should be able to be sent via iOS notifications or on watch os", and, after seeing a mock, "Yes on the notifications. Looks great but I should be able to approve and or reject every type via either watch or iOS". **Long files:** Approve may be offered when the notification shows only the file's name and size and says that the contents are not shown: "Yes." **The watch:** a small program of the application's own there, after the phone's part: "Yea? Or we can do both?" **The "both"** would have added a tested length for a watch without that program. It was put to the owner with the reason against it, and the program alone was agreed: "Yes." **Revision 31 as a whole:** the same "Yes.", to "Do you accept the rules for approving from a notification?" Section 24.8 has the exchange, and what it did not cover. |
| V32 | One edit that names several files; and revision 32 as a whole | **Accepted** by the owner, 2027-01-01: "Yes on the codex edit rules", to "do you accept these rules for its edits?" A Codex patch names several files and the kernel could read one path. The rule is the strict one: every path inside, or all of it denied. Its two effects, that in Agent and Auto a patch inside the write roots runs without asking, deletions included, and that in Ask one answer covers the whole patch, were put to the owner after that: "Yes to both". Section 25.9 has the exchange, and what it did not cover. |
| V34 | Keys of a company's gateway; and revision 34 as a whole | **Decided and accepted** by the owner. **Y1 (b),** 2027-01-01: such a key is added from any device, the first time too, where the recommendation was the Mac for the first time (section 27.1). It is V22 for this kind. The owner was then told that only `https` addresses are allowed and that the exact address is shown before the key is confirmed. **Revision 34 as a whole:** 2027-01-02: "Yep. That’s fine." Section 27.8 has the exchange, and what it did not cover. |
| K15 | Choosing a model account is shown as authorising disclosure | **Decided** by the owner, 2026-12-10: yes, as narrowed. Choosing an account consents to disclosing what the session can read when it opens; widening that asks again. |

## 9. Not verified

Revision 16 listed "everything in section 6" here. Three of that section's
rows had run evidence by then, so the list is now item by item.

About revision 31:

- **Nothing in revision 31 has been modelled, built or run.** That the kernel
  needs no change was checked against rows 6 to 11, section 3.6 and
  `CALL-whole`, and the client schema at commit `b28d1bc` of this repository: `op.approve`
  names the session, the operation and the approval, and nothing about what was
  shown [src].
- **That an application's own view of a notification can scroll or page**
  through a long text, on the phone and on the watch, and that the watch uses
  that view for a notification sent on by the phone, is from the notification
  builder's reading of Apple's documents, which do not say all of it. It has
  to be tried on the owner's devices. Where it does not work, there is no
  Approve.
- **How much text such a view can hold** is not known. A call can be 256 KiB.
- **The two numbers of `EV-summary`**, 50 lines and 4 KiB, are not measured.

About revision 32:

- **Nothing in revision 32 has been modelled, built or run.** What the kernel,
  the adapter and the Judge do today was read at commit `30230a2` of this
  repository.
- **How Codex names the target of a move** has not been captured. The two
  fixtures with a patch each add one file, and the schema summary in this repository
  does not give the form of an entry. It is to be captured on the pinned
  version, against the stub, before the manifest names it. Until then a patch
  that moves a file is denied (`HARN-edit-list`, section 4.6). No capture has a
  patch that changes or deletes a file either, so those kinds wait for one too.
- **Whether Codex's paths are always absolute, and resolved as the write roots
  are,** is not known beyond those two fixtures. Where they are not, the edit
  is denied.
- **When Codex sends `item/fileChange/patchUpdated`, or sets `grantRoot`,** is
  not known. No capture has either. If it turns out to send the first for
  ordinary patches, this text denies them, and has to change.

About revision 28:

- **Nothing in revision 28 has been modelled, built or run.** Its author
  read mitzo-core at `f582bb4` and the fixtures listed in section 21.2.
- **Resuming a chat with another model or level** has not been tried on either
  harness. Until a suite shows it, no manifest may declare the two
  capabilities, and a change has to start fresh.
- **Whether a provider accepts messages, and saved thinking, from another of
  its models** needs a real call. No stub can show it.
- **That Claude Code 2.1.322 takes `--effort`** was not read from that build:
  the help of 2.1.272 on the owner's Mac has the option, and 2.1.322 reports
  levels for its models and a level in its hook input [fixture].
- **Which levels each Codex model offers** is not in the fixtures. The schema of
  0.171.0 has an effort on a turn and none on a resume.
- **What level a sub-agent runs at** when the chat has one is not known.

About revision 27:

- **Nothing in revision 27 has been modelled, built or run.** Its author
  read the custodian, the daemon's watch on the accounts and the kernel's
  accounts read at mitzo-core `101f4c3`.
- **How often a file is damaged or open to others, and by what,** is not
  known. Nobody has measured it.
- **Whether other users of the Mac could reach an `exposed` file.** The
  store's directory is made for the owner alone [src], so the file's own
  permission may not have been enough. The kernel does not look further, and
  treats the key as seen.

About revision 26:

- **Nothing in revision 26 has been modelled, built or run.** Its author
  read the custodian, the kernel's account checks and its launch at
  mitzo-core `a978b8c`.
- **Whether a provider accepts a chat's saved state under another key** is
  not known, for a key of the same customer or of another one. A stub
  cannot show it.
- **Which part of a provider account shows its owner the content sent under
  its keys** was not looked up. `ENROL-notice` assumes that some can.

About revision 34:

- **Nothing in revision 34 has been modelled, built or run**, and no company
  gateway was called.
- **Which header a given gateway takes, and which models it has,** only its
  owner can say. The kind with `x-api-key` is offered first, and that is not a
  finding. A wrong header shows as
  `credential_refused` in the first turn, and the key is then enrolled again
  as the other kind.
- **Whether a gateway accepts what Claude Code sends.** Claude Code 2.1.322 sent
  ten beta flags and three newer fields in the recorded requests. The relay
  passes them on and cannot take them out, and a gateway may refuse them.
- **What is not supported:** a further header that a gateway wants, such as a
  team's ID; a certificate from the company's own authority; a client certificate; a login page; a key that renews itself; and a
  web proxy between the Mac and the gateway.
- **Whether the relay verifies a given gateway's certificate.** It has a list of
  public roots of its own [src, mitzo-core `crates/relay/src/upstream.rs` at
  `30230a2`]. The first request shows it.
- **Whether its address is reachable** only on a company network, the relay
  cannot tell in advance. Then the Mac has to be on that network; the device
  does not.

About revision 25:

- **Nothing in revision 25 has been modelled or built.** What Claude Code
  2.1.322 emits was captured for it on 2026-12-30, against a stub on
  loopback, with the admitted plan's arguments and environment, outside the
  sandbox profile and without the relay. The captures were not yet fixtures in
  this repository.
- **What a real model sends** cannot be seen against a stub: how large and
  how frequent the pieces of a reply are, how long a thinking summary is, and
  what comes back under the display `updates`. The last is from Anthropic's
  API reference [doc].
- **A thought that the provider hides** was not captured: whether Claude Code
  2.1.322 hands on the block `redacted_thinking`, and whether the models in
  use still send one, is not known.
- **That a sub-agent's start is always reported before its first call** was
  seen in every capture and is not a documented promise. `unknown` covers
  the other case.
- **Codex** was not run. What it emits is from this repository's fixtures and
  adapter for 0.171.0. Whether it gives a thinking summary under the admitted
  plan, and how its `modelContextWindow` relates to when it compacts, are
  not known.
- **The manifest's digest and the launch record are not yet as section 4.6
  has them.** As built, the digest covers no executable or read root, and
  `session.opening` holds neither the rendered profile's digest, nor the
  names of the two marker files, nor the two real paths of `MAN-role`
  [reported by the builder of the admission run; the launch record also read
  in source, `crates/launcher/src/mac.rs` at `982a11f`]. The
  harness's file is checked as the section says, at start and on each launch
  before anything of it starts [src, `crates/kerneld/src/session.rs`, which
  has a test of it]. A file replaced between that check and the start of the
  program is not caught.
- **The size of the largest launch record** has not been measured. Pull
  request 256 lets a network grant take up to half of
  the 2,048 bytes [reported by the same builder].
- **Whether the developer tools of two Macs behave alike** in the suites.
  Their versions can differ, `git` among them, and the digest does not show
  it.
- **The limits** (512 KiB, a tenth of the store, 64 KiB, 16 KiB, 100 ms, one
  hundredth of the window) are judgements. The storage numbers of section
  18.4 are computed from an assumed turn, not measured.

About revision 24:

- **Nothing in revision 24 has been modelled or run.** Its author read the
  mitzo-core sources it names. That the kernel as built denies a call of
  more than about 1.6 KB was found in the code and measured with stub
  tests by another builder, which this author read and did not run.
- **How large the calls and turns of daily coding are** has not been
  measured. 256 KiB for a call and 16 MiB of calls and results for a turn
  are judgements.
- **A call at the limit has not been put through Claude Code.** That its
  hook request and its in-band call carry 256 KiB whole is expected and
  not shown. Admission suite 4 must show it on the pinned version (section 4.6).
- **What a provider's error says about a refused key** has not been
  captured, and neither has how each harness shows the relay's own 401 in
  its place (`RELAY-key-back`). A stub can show both the rule and the
  harness's side.
- **How fast the log grows** with whole files in it is not measured. The
  installation's store is 1 GiB as installed [src, mitzo-core
  `scripts/app-install`].

About revision 20:

- **Nothing in revision 20 has been modelled or run.** It was written in
  one session on 2026-12-11, from the builders' question lists. Its
  author read sections 1 to 3.12, the head of 4.3, 4.4.1's tables, 4.6,
  4.7, 5, 7.1, 8 and 12 of revision 19, and not the experiment records.
- **The reason lists and event names** in section 3.12 were taken from
  the client schema in mitzo-core pull request 35 at `59d5a30b`, and
  checked against the rows by the author. The schema's author has since
  confirmed that the table matches what it enumerated, value for value,
  and reports that the schema (at `3f8fc33`) and its crate (pull request
  32 at `0552b67`) now carry revision 20's values: `credential_refused`,
  `permission_refused`, `limit_reached` with a reset time, `not_applied`,
  a cause on `steer.discarded` and a command ID on events. The author of
  revision 20 has not read those two commits. Both pull requests were
  open when this was written.
- **Everything about Codex** (sections 2, 3.5, 4.1 to 4.4 and 4.6) is the
  text of the harness-and-accounts design (mitzo-core pull request 42,
  `docs/harnesses.md`), which had not been reviewed when this was
  written. The author of revision 20 has read neither that document nor
  the captures it cites. Captures on Codex 0.171.0 have since been
  reported by that design's author: against a loopback stub, with no
  model, no account and no sandbox profile. As reported, they closed
  these: commands Codex classes as safe, and patches, ask first under
  `untrusted`; hooks fail open; dynamic tools; a steer's acceptance and
  the echo of its identifier; the interrupt, which does not stop a
  running command (row T4); resume, which stayed gated and started
  nothing unasked; non-model requests, of which there were none with a
  named feature list off; the header forms; and that goals and the
  message queue start turns unasked unless switched off. For the steer
  race, 40 provoked races at the end of a turn: every accepted steer
  was answered before the turn's result and every refused one after it,
  so row T9b's guard never held (section 3.5). **Still open:** several
  approvals for one command; a planted exec-policy rule file; whether
  any configuration but the generated one loads; an unanswered approval
  or tool call held for longer than 95 seconds (none timed out in 95,
  and no setting for either was found); the marks for a steer started
  and completed; a call repeated after a resume; background terminals
  and sub-agents; and everything under the generated profile, under
  which no Codex turn has run.
- **The ChatGPT subscription through the relay.** Three routes, as that
  design reports them. A: Codex configured as for an API key, with the
  relay forwarding to the ChatGPT backend; not testable without a live
  run. B: tokens the host supplies, with Codex's built-in provider and
  its ChatGPT address set to the relay; **fails**, because the model
  call still goes to the real backend [captured]. C: tokens the host
  supplies (the stand-in) with a custom provider at the relay that is
  marked as needing the OpenAI login; **works offline** [captured]. C
  has three costs: the stand-in has to be in a signed-token format;
  Codex's schema marks that login type unstable and for internal use;
  and Codex is told it is using an OpenAI login, so "the harness cannot
  tell which account kind pays" narrows for this one kind. The lifetime
  of a ChatGPT access token is not known.
- **Whether saved harness state resumes under another account.**
- **The in-band route and the built-in plugins on Claude Code 2.1.322**
  were observed once against a stub, without the profile, and reported
  to the author, who has not read the capture.
- **Which of a harness's own timers cover a held request**, and whether
  each can be set above the approval expiry (section 4.6). Nothing
  longer than minutes has been held. For Codex the rule is met as far
  as observed, and by absence: no time-out in 95 seconds and no setting
  found. It is not verified beyond that.
- **Whether Claude Code's interrupt stops a tool that is already
  running.** The check ("interrupt once the command has started; its
  later marker never appears") is reported to pass on 2.1.322 without
  the profile. Its run under the profile had not finished when this was
  written. So the `claude-code` manifest declares
  `interrupt_stops_tools` off for now (section 3.5): until it is on, a
  cancel with a native tool in flight stops the instance on Claude Code
  too, and only a cancel with none in flight leaves the session open.
- **A first run of suites 4 and 5 under the version 1 profile** is
  reported: on CI, Claude Code 2.1.322 against a stub, 46 of 46 rows
  passing. The author has not read that run, and it does not change
  the table of section 4.6, whose "state" column is revision 19's.
- **The frame around an input part.** The rule is in section 3.5 and
  rests on the kernel core builder's commitment that input identifiers
  are random. The first implementation escaped exact copies of the
  frame's tags and did not use the identifier. Nothing built has been
  shown to meet the property.
- **Whether Claude Code accepts an answer to a request it has
  withdrawn** (row 10 sends the deny), and **whether a resumed instance
  replays earlier tool results** as messages: if it does, the rule for a
  native result that no allow explains (section 3.2) would stop every
  resumed session, and the adapter has to mark replays.
- **How the codec treats a compaction message**, as of 2026-12-11
  (section 3.12).
- **The callers' credentials** of section 3.6 are requirements. No
  socket, file or command for them exists that the author has seen.
- **Which upstream response means a usage limit**, for each provider
  (row B3).

About revision 19:

- **Revision 19's changes have not been modelled or run.** That
  covers the wider row 29, the steer rules (rows T9a, T10 and T10a), the one
  counting rule for violations, the rotation handoff and its carried
  list, the budget rows and the daily cap, the four rules for opening a
  session, the port quarantine, and the new policy table with one profile
  for all modes. Every one of them was written in a day.
- **The steer rules rest on captures against a stub model** (mitzo-core
  pull request 26, read and run by the author). The real Claude Code 2.1.322 was driven
  over stream-json; the model was a stub on loopback. Section 3.5 lists
  what is not tested: resume, a steer during an approval or a hook, two
  steers, a steer in a sub-agent, an interrupt that cancels queued
  input, and the real model. The codec's typing of `command_lifecycle`
  is in mitzo-core pull request 27, not merged.
- **How long a kernel start takes on a log that is never rotated** is not
  measured. A rotation needs every session closed (section 3.10).
- **The journal crate** (mitzo-core `main` at `d5de85f`) was read for
  section 3.10: its documentation, its `extend` and its rotation. Nothing
  was run, and the kernel that would use it does not exist.
- **The relay cannot yet ask before a forward, report after one, or take a new
  token.** Section 4.3's budget rules and section 4.7 both need a two-way
  channel that the relay crate does not have.
- **The network experiments**
  were read, not re-run. They used loopback stubs. E1 is from GitHub's
  documentation, because no GitHub App exists. E3 was not run from
  Claude Code's shell tool, and not on the pinned version.
- **One process with two credentials.** If the application's server
  holds both the owner's credential and a provider's, the kernel cannot
  tell an owner's `session.open` from a provider's (section 3.5). How the
  two are kept apart is the application's design and is not in this
  note.
- **Which tools carry the "always asks" mark** is not decided, beyond
  session opening and the rule that external writes are marked. It is
  set when the tool list is written (section 3.11).
- **Revision 18's changes have been reviewed and not modelled or run.**
  They are rows 1b, 20a, 20b, 29 and 30, the turn rows, session rows S10
  and S11, the command table, the send gate, section 3.12, and the
  rewritten sections 3.10, 4.6, 4.7, 5 and 7.1. An automated review, one depth review
  and one independent review have read them (sections 11.7, 11.8 and
  12). Every revision's table so far was found incomplete by the review
  that followed it; this one may be too.
- **The eight Claude Code 2.1.322 findings** in section 4.1 are recorded as
  reported from the codec fixtures. The author has
  not read the fixtures. Rows T5, T10, 16 and 20a rest on them.
- **Resume has not been run on 2.1.322**, by anyone this note can cite.
  Row S8 and section 5 rest on 2.1.272.
- **A review's readings of the crates** (sections 4.3, 4.4.1, 4.6
  and 11.5) were made by that review. The author
  re-read the profile's base and the crate documentation only. That review
  says which of its own findings it did not re-read.
- **The capability audit**
  was read in full by the author. **The agent-hub research**
  was not: section 3.12's "what needs
  the owner" is written from a one-sentence summary of it.
- **Which Claude Code messages carry usage and compaction** on the pinned
  version has not been checked. Section 3.12 lists them as events on the
  audit's word that the contract has them.
- **That no session can ever read the kernel's log** (section 4.6) was new
  in revision 18. Its reason, that each log's records carry a random
  value which is all that stops a forged record, is from the journal work
  in mitzo-core pull request 17, as reported. The author has
  since read that crate's documentation at `d5de85f`, which says a new
  generation draws a fresh salt. It has not read the record format or
  checked the claim about forgery.
- **Decision V11** is recorded from one sentence of
  the owner's. What "transferable" requires of the work items and the knowledge
  publication beyond "the new application reads the same ones" has not
  been spelled out to the author, and nothing in the kernel depends on it.
  Contract section 12 has been marked as overtaken, not rewritten.
- **Decision V10's three additions** (named-tool overrides, `opened_for`,
  the installation's daily cap) were new in revision 18. The independent
  review of that revision found the second and third incomplete, and
  revision 19 rewrote both (section 12). They were written from a
  statement of the owner's decision. The
  author has not read the Symposium design they come from. No code implements any of them.
- **The phone UX study**
  was not read by the author. Section 11.9 answers a statement of
  its requirement.
- **mitzo-core pull requests 13 and 14** are described as reported.
  Both merged on 2026-12-10, as `4e387b8` and `da9537a` (seen in the
  history of `main` at `d5de85f`). The author has read neither change.
- **The boot identity** (row S10). That the system's boot session identifier
  changes at every boot and at no other time is a reviewer's
  knowledge. Nobody has read it on the pinned macOS. Row S10 is not to be
  used until someone has.
- **Setting the log's space aside** (section 3.10). Whether allocating and
  writing the blocks is enough on APFS, with local snapshots, is not known.
- **Rows T9a, T10 and T10a are new and unmodelled.** They were written the
  day the captures were taken.
- **Design rules in this revision that no code implements:** origins on turn
  input, the event interface, the `fresh` start kind, the send gate,
  the boot identity (row S10), the budget rows (section 4.3), keeping a
  relay's port until quiescence (section 3.5), and setting the log's space
  aside in advance (section 3.10).

About the table and the protocol:

- Whether the in-band call carries the harness's tool-call ID, and whether
  answering "allow" to the hook and permission requests for a Mitzo tool is
  free of effect on the pinned version (section 2). Both are assumptions until
  the mediation matrix runs.
- How long an approval can be held. Experiment 2 held hook answers for about a
  second and tested a five-second timeout. Minutes are untested, on both
  routes.
- That refusing work at capacity is acceptable in daily use, and how long a
  store lasts. No size has been measured.
- That no per-session process limit exists on macOS without root (section
  3.8). That is the author's knowledge, not a run.
- How each caller's credential is provisioned and rotated (sections 3.6
  and 6).

About network work (section 4.7), none of which is built:

- **Experiments E1 to E3 have reported**
  (section 4.7), against loopback stubs. The author read the report and
  re-ran nothing. E2 passed: `gh`, `git` and `npm` reach and trust a relay
  that ends TLS. E3 is partly run: clients waited 105 seconds, directly,
  not from Claude Code's shell tool and not on the pinned version. E1 is
  from GitHub's documentation only, because no GitHub App exists.
- That `npm` is redirected by its registry setting, and that only the SSH
  forms of a GitHub address should be rewritten for `git`, are from those
  runs. Nothing has been run through the relay crate itself, which has
  none of this.
- That a push's command list arrives before its pack was run in those
  experiments against a local git server, for create, update, delete and
  atomic pushes. Not run against GitHub.
- The rows for relay operations do not exist yet.

About the boundary:

- **No launch manifest has passed admission as a whole**, and none of the
  base allowances in section 4.6's table has been removed or probed
  (section 4.6). The
  mediation matrix ran on 2.1.272, the profile and relay runs on 2.1.322, and
  the SDK bundles 2.1.334.
- Experiment 2's limits: one Claude Code version; live runs inside an agent
  sandbox, not on the bare host; project-scoped settings untested; a list of
  routes found, not a proof that no others exist.
- A Claude Code turn under the crate's generated profile. A terminal script
  exists; the author has no record of a run. The same script would show whether
  `nohup` works when it has a terminal.
- Which of the four sandbox denials makes `nohup` fail under the profile
  (section 4.4.1).
- Containment's assumptions (section 4.4.1), and that it survives macOS
  updates. It rests on a private check call and on deprecated `sandbox-exec`.
  The start-up self-test detects a break; it does not prevent one. The
  experiment's runs were on one Mac, macOS 27.2.1. The crate's rows ran on
  GitHub's `macos-latest` runner, whose macOS version the author did not
  record.
- The four recovery defects that the automated review found in the containment crate's
  pull request, and their fixes, are recorded here as reported.
  The author did not read those review threads.
- The relay over a long session: non-model requests, expiry and a spent
  budget (section 4.3). The crate itself lists as unverified whether the
  provider's code-execution container has outbound network access (refused
  regardless) and the full field set of the provider's beta message endpoint.
- ~~That the version 1 agent profile rules (section 4.3.2) behave the same
  when added to the profile Mitzo builds through the sandbox runtime.~~ No
  longer a question for the kernel, which builds its own profile (section
  4.6). It remains one for the existing Mitzo.
- ~~That applying the profile inside the gate, rather than on a command line,
  works as recommended.~~ The crate's self-test passes in both modes on CI
  (section 4.4.1). The other 22 rows ran with the profile applied by
  `sandbox-exec`.

About mitzo-core:

- That GitHub restricts `pull_request_target` on public repositories. This is
  from the comment in the Judge workflow, not from GitHub's documentation.
- Whether the status App is provisioned and the rulesets applied. One status
  job was seen to fail, and the ruleset file holds a placeholder for the
  App's ID (section 7).
- Tier 2 of the judge (section 7.1) cannot rule out a candidate that attacks
  its own test run. That is a stated limit, not an oversight.

## 10 to 12. Responses to the reviews of revisions 16 to 18

*Omitted from the public copy. These sections are history: where they
describe a rule, sections 1 to 9 are the rule.*

## 13. Revision 19 to revision 20: answers to the builders' questions

The owner accepted revision 19 on 2026-12-11, and the builders started coding
against it the same day. Where its text left something unnamed or said two
things, each builder made an interim choice, marked it in the code, and
wrote the question down. Revision 20 answers those questions so that the
code converges. It is not a redesign: where a builder's interim choice was
sound, it is adopted, and where two builders chose differently, one is
picked and the reason given.

Revision 20 also records one scope change: on 2026-12-11 the owner asked for
the Codex integration to start, covering every account kind (decision
V16). The text for it comes from the harness-and-accounts design, not from
this revision's author (section 13.9).

*Omitted from the public copy: the list of inputs, and sections 13.2 to
13.11, 13.13 to 13.15 and 13.17. Sections 13.1, 13.12, 13.16 and 13.18
follow.*

### 13.1 Questions for the owner

Eleven, and **all are decided**. On 2026-12-11 the owner accepted D1 to D7
as recommended (decision V17), and decided D8 to D11
(decision V18). D8 went differently from the recommendation. He then accepted
revision 20 as a whole (decision V19; section 13.18).
Each row has the recommendation made and the decision.

| # | The question | Recommendation | Decision, or what holds until he answers |
|---|---|---|---|
| D1 | May the installation's configuration let one named service read the **state events of every session**, never the content? The application's inbox needs to see when a session the owner opened becomes free. (Application Q1.) | **Two routes, and they are close.** (a) Configuration names every session for that one service: one line, content stays unreadable, and it widens what a service can read. (b) The gateway, which holds the owner's role, forwards state events to the service: **no kernel change and no wider read**. The case against (b) was that delivery would then depend on the gateway being up; the application's author now reports that its inbox depends on that channel anyway, and no longer prefers (a). **The author leans to (b)**, for the least authority. If (b) is chosen, nothing in this note changes. Either route is also how that service learns the session revision and the turn it has to name to deliver an input there (section 3.6, step 6). | **Decided: route (b).** The owner's gateway forwards state events to the service. No kernel change and no wider read. Configuration still names sessions one by one, never "all" (section 3.12). |
| D2 | May a service **restart a session and choose a fresh start with its own seed**? Seats get a fresh context that way, and if only the owner may, each one costs him a tap. (Application Q2.) | **Yes, narrowly, as one stated authority:** a named service may send a restart that sets `fresh` and a seed, only for a session that configuration names for that service, and only when the session has no turn that is running, cancelling or waiting, so that a service never cancels anyone's turn. The seed is recorded and framed under the service's origin. It gets nothing else: no start kind on a submit, no account change, no cancel, no close. | **Decided: yes, as recommended.** The one restart a service may send is in section 3.5. |
| D3 | May a **prototype carry his own chats before the release gate**? (Application Q8.) | **Yes, on a stated subset, and not before it:** the manifest passes every suite except suite 3, and its sessions have no network but the model relay. Suites 4 to 8 are the ones that show a tool call is mediated and a session cannot read the kernel's log; none has run under the profile. | **Decided: yes, as recommended.** A prototype manifest that has passed every suite but suite 3, with no network but the model relay, may carry his own sessions (section 4.6). The release gate does not move. |
| D4 | Do the orchestration proposal's two kernel changes enter version 1: a **standing open** (a named service opens sessions unattended, for a configuration the owner approved once), and a **contract for running a program that is not an agent**? | **Neither, in version 1.** A standing open is delegation, which revision 19 put in version 2; it needs a design of its own (what exactly is approved when each run's folders differ, who may hold it, how it is withdrawn) and its own review. The orchestration proposal itself now recommends "not now" and runs its program stages on a host of its own, outside the kernel. | **Decided: neither, in version 1.** Only the owner, or a provider serving one approved operation, opens a session; program stages stay outside the kernel. |
| D5 | What may an **npm install script that downloads a binary** do? As revision 19 stands it has no network and the whole install fails. (Relay N7.) | **Scripts off by default, with a named list of packages whose scripts run**, and their download hosts in the npm profile. It adds no host that is not named. | **Decided: as recommended, with the reviewer's conditions.** Scripts off; a named list of packages, each pinned by version and integrity, with its exact download hosts (section 4.7). **Changed by him on 2026-12-26 (V20): install scripts run; the hosts stay a closed list.** |
| D6 | Confirm the default: **version 1's release gate stays Claude Code only**, and Codex is admitted as a second manifest when its suites pass. | **Confirm.** Admitting Codex then blocks nothing. | **Decided: confirmed.** The release gate is the `claude-code` manifest; Codex is a second manifest (section 1). |
| D7 | Codex has no read tool and reads through its shell, so **in Ask and in Agent every read by Codex asks**. Accept that, or ask for a rule that lets read-only commands through? | **Accept it.** A rule for read-only commands means the kernel parsing commands, which this note has refused throughout. The cost is real: Codex is practical only in Auto. A second known cost of Codex belongs with it: cancelling a command that is running stops the instance and costs one acknowledgement, because Codex's interrupt does not stop the command (row T4). | **Decided: accepted.** Every native Codex call is effectful, and the kernel parses no commands (section 4.6). The cost of a cancelled Codex command, noted beside it, stands too. |
| D8 | The ChatGPT subscription has three routes into Codex (section 9). The supported one needs a live run to test. One fails. The one that works offline uses the login type that OpenAI's schema marks **unstable and for internal use**, tells Codex which kind of account it is on, and needs the stand-in in a signed-token format. If the supported route fails: offer Codex on the API key only, or accept that route? | **API key only**, until the supported route is shown to work. An account kind should not rest on an interface its owner says may change. | **Decided, differently from the recommendation:** design the ChatGPT-subscription route, at lower priority. The supported route if it passes a live run; otherwise the host-login route that OpenAI marks internal. Never Codex holding the real token. No live ChatGPT turn is planned. `chatgpt-oauth` stays conditional until a route is shown (section 4.3). |
| D9 | Confirm three consequences of "no token renewal in version 1": **Vertex is deferred**; when a personal account's token expires **he signs in again**; and **API keys are enrolled at the Mac**, not typed into the app on a phone. | **Confirm.** Renewal belongs to the custodian and is a later slice. | **Decided: confirmed.** Vertex deferred; sign in again at expiry; API keys enrolled at the Mac. The `github-app-token` re-enrolment stays the one exception. **Changed by the owner on 2026-12-28 (V22): an API key can be added from any signed-in device.** Replacing and removing one from any device was decided on 2026-12-30 (V23), and revision 26 says how (V26; section 19). |
| D10 | May the public mitzo-core documents cite this private note, or should a **public-safe copy of the contract** go into mitzo-core? | **A public-safe copy, made from sections 1 to 9.** Revision 20's own additions to those sections name no chat, person or private artifact. Earlier revisions' text in them does, so the first copy needs one pass to cut those. | **Decided: a reviewed public-safe copy, pinned to the accepted revision.** It is made after acceptance, by a deliberate review; sections 1 to 9 are not assumed safe to publish as they are. |
| D11 | **Who protects the admission suites?** They are the release gate, but they are being built in ordinary crates, so a kernel change can edit a suite and pass it in the same pull request. (From the automated review of the harness design.) (A) Put the suites' paths under the owner's review, each change its own pull request. (B) The gate runs the suites as they stand at the pinned judging revision, against a protected list of required checks. (C) Both. | **C, with A first.** A is cheap and can be done now. B is what makes "this manifest passed" mean the same thing as "the judge passed": a result nobody under test could have edited. The harness architect recommends the same. Whatever is chosen has to cover the list of required checks and the workflow that runs them, not only the suites' files. | **Decided: C, with A first.** Until both are in place the suites are development tests, and passing them is evidence, not admission (section 4.6). |

### 13.12 Still open after this revision

- **One stop for the whole installation**, which also fences new work.
  The batch of restarts in section 3.6 is best effort. A single command
  would need its own record, receipt and place in the reserve, and
  the owner's decision. A smaller step in the same direction: a restart
  that only stops could be paid for by the launch, since each instance
  is ended once, so that it is never refused `capacity`.
- **The relay's write rows** (N1), the enrolment interface, and the
  client commands that read current state. Each is named and none is
  specified.
- **Containment retries are counted for a session's whole life.** A
  session that became unavailable and was retried the configured number
  of times, over weeks, can then only be recovered by a kernel restart or
  abandoned. Paying for retries by the launch would lift that. It is not
  changed here, because it changes the reserve that the builders have
  coded to.
- **A Codex steer that loses the race with the end of its turn ends the
  instance** (row T9b covers only a refusal that arrives first). The
  architect's proposal: for a harness whose manifest declares that every
  steer is answered, a written steer with no report at its turn's end is
  pending its answer until the steer deadline; while it is pending the
  session admits no turn; a refusal discards it and the session goes on;
  an acceptance or the deadline ends the instance. It needs one more
  capability and no new record. The captures since bear it out: in 40
  provoked races every refusal came after the turn's result, so row
  T9b's guard never held. That is an observation against a stub that
  answers at once, not a proof. The independent review called row T9b
  an acceptable, conservative limit and left this rule unadopted; it
  stays open, and nothing reaches it while the first Codex manifest has
  steering off.
- **Everything section 9 lists under revision 20.**

### 13.16 The owner's decisions on D1 to D7

On 2026-12-11: all seven accepted as recommended. This is
decision V17.

| Question | Decision | Where it is now the rule |
|---|---|---|
| D1 | The application's gateway forwards session state to its service. The kernel's read rules do not widen. | Sections 3.6, step 6, and 3.12. No rule changed; two sentences that said "asked of the owner" now give the answer. |
| D2 | A named service may send one restart: a fresh start with its own seed, for a session configured for it that has no turn. | Section 3.5: the role table, and "the one restart a service may send" |
| D3 | A prototype may carry his own sessions once every suite but suite 3 has passed, with no network but the model relay. | Section 4.6 |
| D4 | No standing open and no contract for programs that are not agents, in version 1. | Section 3.5, unchanged |
| D5 | Install scripts off, with a list of exceptions pinned by version and integrity, and their exact hosts. (Changed on 2026-12-26: V20.) | Section 4.7 |
| D6 | The release gate stays Claude Code only. | Section 1; decision V16 |
| D7 | Every read by Codex asks in Ask and in Agent. | Section 4.6 |

Two of these changed what a caller may do: D2, which gives a service one
new command, and D3, which lets a build carry real sessions before the
release gate.

**D8 to D11**, the same day (decision V18):

| Question | Decision | Where |
|---|---|---|
| D8 | Design the ChatGPT-subscription route, at lower priority: the supported route if it passes a live run, otherwise the host-login route marked internal; never Codex holding the real token. No live ChatGPT turn is planned. The recommendation had been API key only. | Section 4.3: `chatgpt-oauth` stays conditional. Section 9 has the routes. |
| D9 | Confirmed: no token renewal in version 1. | Section 4.3 |
| D10 | A reviewed public-safe copy, pinned to the accepted revision. | Not in this note: it is made after acceptance. |
| D11 | Both ways of protecting the suites, the paths first. | Section 4.6 |

All eleven are decided. His acceptance of the revision is in section
13.18.

### 13.18 Acceptance

The owner accepted revision 20 on 2026-12-11: "I accept
r20".
This is decision V19. It came after his decisions on all eleven
questions of section 13.1, which stand as recorded in section 13.16:

| Questions | Decided |
|---|---|
| D1 to D7 | As recommended (V17). D1 by the gateway route; D5 with the pin conditions. |
| D8 | Design the ChatGPT-subscription route, at lower priority; never Codex holding the real token; no live ChatGPT turn planned (V18). |
| D9, D10, D11 | Confirmed; a reviewed public-safe copy pinned to this revision; the suites protected both ways, paths first (V18). |

**What the acceptance rests on.** The independent reviewer read the text
and said ready for his acceptance, with no finding open.
It noted that the last commits record
the decisions without changing the transition rules, and that D11 does
turn an open choice into a requirement to protect the suites. The automated
review was clean at an earlier commit of the revision. Nothing in the revision has been modelled
or run, and section 9 lists what is not verified. Acceptance of the note
is not admission of any manifest, a release, or a prototype that carries
real sessions.

**What follows from it.** The builders adopt revision 20 in place of
their interim choices (section 13.11). Still open are the items of section 13.12, among them the
relay's write rows, the enrolment interface, and the public-safe copy
that D10 asks for.

## 14. Revision 20 to revision 21: answers to the builders' questions

Revision 20 was accepted on 2026-12-11 and is the contract until this
revision is accepted. The kernel builder adopted it in mitzo-core pull
request 53, and coded turns and steers (pull request 61, merged), policy
and the recovery hold (62), budgets (63) and log rotation (64). Where
revision 20 left something unnamed, the builder made an interim choice,
marked it in the code, and wrote the question down (R1 to R45). Revision
21 answers each, and closes four things revision 20 named and did not
specify: how a session comes to be served by a service, the current-state
reads, the enrolment interface, and the relay's write rows. It is not a
redesign. Every change against revision 20 is in this section, and each
change in sections 1 to 9 says "revision 21" where it is made.

**Dispositions**, as in section 13: Adopted (the interim is now the
rule), Changed (the builder follows a different rule), Answered (no
interim existed), Deferred (not in this revision, with the reason), For
the owner (section 14.1). Where an Adopted row names no text change, this
table is the rule, and the public copy folds it into the section named
in its "Where" column. *This copy carries those rows in section 14.2
instead, as its header says.*

*Omitted from the public copy: the list of inputs; section 14.2 except
its Adopted rows that name no text change; sections 14.2a to 14.7, 14.9
to 14.16, 14.20, 14.21 and 14.23. Sections 14.1, 14.2 (those rows), 14.8,
14.17, 14.18, 14.19 and 14.22 follow.*

### 14.1 Questions for the owner

Three, **all decided** by the owner on 2026-12-14, each as recommended; E1 with an addition of his (below and section 3.5).

| # | The question | Options | Recommendation | Until he answers |
|---|---|---|---|---|
| E1 | **Where may a service's or a provider's input go?** Revision 20 let a service submit or steer into any session whose revision it could name, and a provider name any operation it had served, so a finished operation's ID could put input with the origin `agent:<session>` into any session, for ever (R37, from the automated review of mitzo-core pull request 53). The builder fails closed: such input reaches only a session configuration names for that name, or one its provider side opened. **As built, that blocks almost every delivery the application and rooms specify**: inbox delivery to any session, seat, timer, pull-request and pipeline wakes, and room mentions (a `turn.submit` naming a completed `room.post` operation), none of which the rooms design expected to need a kernel change. So R37 and R9 (how a session is named for a service) are one question: if input is narrowed, the owner has to be able to grant it at run time. | (a) **Narrow, with the owner's run-time grants.** Input reaches only sessions where the name holds `deliver`; the owner grants it at open (`serves`) or later (`session.serve`), recorded and revocable (section 3.5). `deliver` is separate from `restart`, D2's one restart, which the owner grants only where he wants it (seats). **Neither grant is a read**: state still comes from the gateway, as D1 route (b) decided. A worker its provider side opened needs no grant for timers and wakes, because `service:x` and `provider:x` are one name. (b) **Revision 20 as written:** any session, held only by the revision fence. (c) **Narrow, with naming in configuration only:** every new seat or worker needs a command at the Mac and a kernel restart, which ends every session. | **(a).** It is the least authority that lets the inbox and rooms work, it is recorded and revocable, and it answers how a seat gets D2's restart. Its honest cost: a worker that a provider opened keeps read and deliver for that name for its whole life; `session.serve` cannot withdraw them, and stopping them means ending the session or removing the name from configuration (a kernel restart). He is asked to accept that exception. Also, if the application's open command carries `deliver` on every session it opens, the application can put input into every chat it opened; what protects him is that the kernel lists which names may deliver and restart where, and he can withdraw either. Two things it does **not** do: it does not give the service those sessions' state events (that would be D1 route (a), which he did not choose), and it does not let a service fresh-restart every idle session it can deliver to (that would be wider than D2). | **Decided: (a)**, by the owner on 2026-12-14, with the pairing the seat that coordinates the builders proposed: the application's open command carries `deliver` by default (the client sets it in `serves` on every `session.open` it makes; the gateway forwards it unchanged and composes no command). **His addition:** grants are configurable per service, per chat and per room (grant, withdraw, list), and the owner may give a named service a time-boxed grant across all sessions, with a mandatory expiry, recorded, revocable and lapsing on its own ("god mode"; section 3.5). In his words: "this, like everything else should be configurable. If I want to run on 'god mode' for a particular amount of time, I should be able to do so. Each service is configurable for each chat and chat room." He accepts the opened-child exception as disclosed. |
| E2 | **A program that is not an agent.** Revision 20's D4 kept program hosting out of version 1 because the orchestration specification would host program stages itself, outside the kernel. The same day, orchestration decision 1 removed that host, to wait for the kernel's hosting contract. **Each decision assumed the other existed.** Together they leave **no route for a code or model stage until after version 1**; memory maintenance's model step is one, and it stays off. So this reopens D4. | (a) **Hold D4.** No program contract in version 1; the model step waits for version 2. (b) **The model step as an agent turn, in version 1, with no kernel change.** The owner opens one long-lived maintenance session and grants the orchestrator's service `deliver` there; a pipeline wakes it with a turn, which orchestration decision 2(a) already allows. The model works through Mitzo tools (a knowledge draft, an artifact), and a named-tool override allows those tools unattended. (c) **A program contract in version 1:** a `program` harness kind, one launch for each run, no steering and no in-band tools, contained like any session, its model through the relay, its result an exit status and a declared output; with its own rows, its own admission suite, and an owner's open or a standing open for each run. (d) **Revisit orchestration decision 1:** a bounded host outside the kernel, retired later. | **(b) now, and (c) as the first item of version 2.** (b) needs nothing from the kernel beyond E1 (a) and fits the rules as written. What it costs: a harness where a single model call would do; a model with tools and judgement rather than a pure function; and a different shape from orchestration decision 3 (the model call made by Mitzo from a request file). (c) reopens version 1's scope and its release gate. (d) is the second runtime that decision 1 refused. | **Decided: (b)**, by the owner on 2026-12-14, on a cheap model (`claude-haiku-5-5` or `gpt-6-luna`), with (c), a program contract, as the first item of version 2. Turning the model step on remains its own authorised action. |
| E3 | **History after a rotation.** A rotation keeps the old generation read-only "for playback" (section 3.10), and revision 20 did not say who reads it. The journal as built (mitzo-core pull request 64) replays nothing from before the current generation, so the daemon's event source can serve only the current one. The seat that coordinates the builders decided that for version 1 provisionally, pending the owner. | (a) **Current generation only.** A read or subscribe from a cursor before the old generation's last record is refused `history_rotated`, carrying that record's position, from which a read resumes with `store.rotated`; old generations stay on disk and no client reads them in version 1. (b) **Serve old generations read-only** through the same event interface, owner only. | **(a).** Rotation needs every session closed, so nothing live is lost; (b) adds a second reader over files the kernel no longer writes, for history that playback of closed sessions alone would use. A later owner-only playback read can add it. | **Decided: (a)**, by the owner on 2026-12-14. Version 1 serves only the current generation; an earlier cursor is refused `history_rotated {first_cursor}`; old generations stay on disk read-only and hash-chained by `store.rotated {previous_digest}`. **Later, additive, not version 1:** (b) an owner-only reader for old generations, which needs no contract change because sequence numbers continue; rotation without closing every session, by a checkpoint; and a retention or archive policy separate from rotation. |

### 14.2 Kernel core: the Adopted rows that are rules

These Adopted rows of section 14.2 name no text change in sections 1
to 9: each row is the rule for the section or row in its "Where"
column, and is copied here as written. The rest of section 14.2 is
omitted; its changes are in sections 1 to 9, marked "revision 21".

| # | Asked | Disposition | Where |
|---|---|---|---|
| R10 | "Two or more steers left over" is unreachable | **Adopted:** kept as a defence. | Section 3.5 |
| R12 | Output past the content limit while `cancelling` | **Adopted:** dropped and counted. | Rows T4 to T6 |
| R13 | A turn announced before any input started | **Adopted:** a violation unless the input last reported started is the running turn. | Row T10a |
| R14 | A result for a `waiting` turn whose input was never written | **Adopted:** violation; the session stops. | Rows S2 and T1 |
| R15 | Row S8's clean-up record when a later guard refuses | **Adopted.** It is the earlier launch's clean-up, paid by that launch's allowance, not the submit's write; "a refused submit writes nothing" is about the submit's own records. | Row S8 |
| R16 | Which turn a steer's content counts against | **Adopted:** once, against the turn whose input it becomes; a steer that never becomes one is paid from free space at admission; a steer larger than a turn's content limit is `limit`. | Section 3.10 |
| R17 | `turn.started` repeating the steer's ID | **Adopted:** a `from_steer` flag. | Row T10; section 3.12 |
| R18 | Write roots: manifest or grant | **Adopted:** the grant, recorded in `session.opening`; the manifest names the argument holding the path. (From revision 32, the path or the list of them.) | Sections 3.11 and 4.6 |
| R21 | Row 7 unreachable through policy | **Adopted:** tested with a disconnected provider. | Row 7 |
| R30 | Time zones | **Adopted:** a fixed configured offset from UTC. A daylight-saving change moves the day's boundary by an hour until the owner changes the offset. | Section 4.3 |
| R31 | A malformed ask, or a report with no yes | **Adopted:** relay protocol violation; stop cause `relay_failed`. | Section 4.3; row S4 |
| R32 | Ask IDs and threads | **Adopted, made precise.** Uniqueness in a launch stays a **sender** requirement on the relay: an ask ID is never reused in a launch. The kernel drops only the check that IDs arrive in increasing order, since asks from several threads can arrive out of order. The kernel validates outstanding IDs: an ask that repeats an ID whose yes is still unreported is rejected, and a report for an ID with no outstanding yes is a relay protocol violation (R31). The kernel relies on the trusted relay's no-reuse invariant and does not detect every reuse: a delayed duplicate of an earlier report can be accepted while a reused ID's second yes is outstanding. | The relay-control seam (its documentation's "unique, increasing" becomes "unique") |
| R33 | An ask from an earlier launch's relay | **Adopted:** `gate_closed`, nothing recorded. | Row B1 |
| R34 | "In a turn" | **Adopted:** a `running` turn only. | Rows B2 and B3 |
| R44 | Carried abandoned sessions and row S10 | **Adopted:** kept quarantined; removal waits for row S10, which stays reserved. | Section 3.10; row S10 |
| R45 | A steer's allowance paid twice | **Adopted:** its own three records only; the turn it becomes is paid in full at row T10. | Section 3.10 |

### 14.8 Still open after this revision

- Nothing for the owner: E1 to E3 are decided (section 14.1).
- **Version 2, first item** (from E2): a contract for a program that is not an agent.
- **Later, additive, not version 1** (from E3): an owner-only reader for old generations; rotation without closing every session; a retention or archive policy separate from rotation.
- **One stop for the whole installation** and **containment retries
  counted for a session's life** (section 13.12), unchanged.
- **The Codex steer race** (section 13.12), unchanged.
- **The request grammars and token renewal** for network profiles, and
  experiment E1 against a real GitHub App.
- Everything section 9 lists. Nothing in revision 21 has been modelled
  or run.

### 14.17 The owner's decisions on E1 and E2, and the seat's two items

| Item | Decision | Where |
|---|---|---|
| E1 | (a), with the application's open command carrying `deliver` by default (`serves` on `session.open`, set by the client and forwarded unchanged by the gateway), and grants configurable per service, per chat and per room. **Added at his request:** a time-boxed grant of `deliver` or `restart` across all sessions for a named service, with a mandatory expiry within a configured maximum, two installation events, the clock-first rule at expiry, nothing in flight cancelled, a per-session withdrawal excluding that session, and rotation refused while one is live. Rooms stay the application's: a room's grant is the client's per-session grants on each member session. | Sections 3.5, 3.8, 3.12 |
| E2 | (b), on `claude-haiku-5-5` or `gpt-6-luna`; (c) is the first item of version 2. | Section 14.1 |
| Rotation command | Daemon-local (`mitzo-kerneld store rotate`), not on the client wire (the seat's decision). | Sections 3.5 and 3.10 |
| Budget split | `budget.count` always about one session; `budget.day_count` kernel-internal (the seat's decision; mitzo-core pull request 68, merged as `68a8c7e5`). R29 changed. | Step R1; section 3.12 |

The all-sessions grant was then checked on its own by an independent
review, and its findings were adopted before acceptance held.

### 14.18 Acceptance

The owner accepted revision 21 on 2026-12-14, with his answers to E1
and E2, on condition that the automated review is clean on the final
head. Before that, the automated review was clean at an earlier commit
and the independent reviewer said ready on its last delta. The
all-sessions grant was added after both, and was checked separately. Acceptance of the note is not admission of any
manifest, a release, or the activation of the model step of E2.

### 14.19 A correction to E1's wording, from the application's design

The application builder pointed out that the gateway composes no
command of its own (the application's rule 5). So the default `deliver`
grant is carried by the client's own `session.open`, in its `serves`
field, and the gateway forwards it unchanged. Sections 3.5, 14.1, 14.6,
14.7 and 14.17 say so. No rule changes. Mitzo-core pull request 68 is
cited as merged (`68a8c7e5`).

### 14.22 The owner's decision on per-tool approval expiry, 2026-12-17

**Decided** by the owner on 2026-12-17. Approval expiry is
configurable per tool: a policy default plus per-tool values, always
capped at the manifest's admitted hold. The question went to him with
three options:

| Option | Where the per-tool values live | Outcome |
|---|---|---|
| (a) | The installation's configuration, beside the default, keyed by the tool's name in the manifest's table | **Chosen** |
| (b) | A column of the manifest's tool table, covered by its digest | Not chosen. Every change would change the digest, and a session opened under the old one would have no admitted manifest, so no tools. |
| (c) | Each session's grant, beside the named-tool overrides, changed by an owner command | Not chosen for now. It is a later addition on top of (a) if the owner wants to change a value from the phone. |

The named-tool overrides of section 3.11 cannot carry an expiry. They
only allow, and a tool that is allowed never asks, so it has nothing to
expire. They also name Mitzo tools only, never the native shell or edit,
which are the tools that ask most.

Section 3.8 (`LIM-approval-expiry` in section 3.13), row 9, section 4.6's
admitted-hold item and section 4.7.1's R expiry sentence say so, and
sections 14.7 and 14.9 list the change; no other rule changes. A kind R
approval keeps the expiry its manifest sets below the shell tool's
timeout: the configured values are for tools of the table. With more
than one admitted manifest, a key must name a tool of at least one, and
each value is capped at the session's own manifest's hold. The cap, which
section 3.8 already stated and mitzo-core pull request 111 enforces,
applies to every value. Until the hold is shown longer, it is suite 4's
150 seconds. The owner's installation will default to one hour once one
run of suite 4's hold checks passes at an hour on his Mac (mitzo-core
pull request 122, the run's steps). Suite 4's own default hold stays at
150 seconds, so admission CI does not hold for an hour on every run. The
admitted hold is raised by a reviewed change that cites that run's
report. Before this decision, section 3.8 had one configured value.

The public copy (section 14.9) takes these sections with the rest of
revision 21. The kernel and `mitzo-kerneld` change in their own
mitzo-core pull request (125).

## 15. Revision 21 to revision 22: network writes

Revision 22 is slice N2 of the MVP plan (mitzo-core `docs/mvp.md`,
pull request 102, section 3.3): the next revision of this note, for
network writes. It is design only and changes no code.

Nothing in it has been modelled or run. Which requests `gh` 2.104 makes
for each operation of section 4.7.2 is not verified; slices N5 and N7
capture them.

*Omitted from the public copy: the list of inputs, and sections 15.5 and
15.6. Sections 15.1 to 15.4 and 15.7 follow.*

### 15.1 Questions for the owner

**All three are decided** (2026-12-26, decision V20): **G1 (c), G2 (b), G3
(a)**. On G1 and G2 he chose otherwise than this note recommended. The
table is as it was put to him, so where it says what the text does, it
describes the text before his answers; section 15.7 says what they
changed.

| # | Question | Options | Recommendation |
|---|---|---|---|
| G1 | **A pull request in Auto, in the network prototype.** Decision 4 says every write asks in a network prototype; the rooms decision says that in Auto a pull request opens without asking. Both are of 2026-12-22. Until a release manifest is admitted, every session with network is a prototype, so the two meet. | (a) The prototype asks every write, `R-pr-open` included; Auto's row takes effect with the first admitted non-prototype manifest. Rooms' R-10 is built and tested against both, and its Auto half is real at the release; (b) the prototype exempts `R-pr-open` in Auto only; pushes and the other writes still ask; (c) the prototype follows the policy table in full | **(a)**, as written in section 4.6. It is what decision 4 says, and the prototype is the place where the write path is first seen working. (b) is safe enough, because a pull request is not a merge and the merge gate stays the owner's, and it is a one-line manifest change if he prefers it; but a pull request opened in Auto still needs its push, which asks in the prototype, so (b) saves one tap of two. |
| G2 | **Tags.** Version 1's push grammar refuses every ref outside `refs/heads/` (section 4.7.2). | (a) No tags in version 1; (b) tags as their own always-asks class | **(a)**. Daily coding does not need them, and a tag can start a release workflow. |
| G3 | **The shell timeout.** Section 4.7.5 recommends pinning Claude Code's shell timeout, default and maximum, at 600 seconds, which allows an R expiry of up to 540. That also makes every other shell command's timeout ten minutes, where the model would otherwise default to two. **The R expiry is also capped at the admitted hold**, suite 4's 150 seconds until a longer hold run is reviewed (section 14.22), so until then the hold in force is 150 seconds whatever is chosen here; this choice sets what a longer hold can grow into. | (a) 600 and 540; (b) a lower value, for example 300 and 240, with shorter holds for pushes; (c) leave the default at 120 and the R expiry at 60 | **(a)**. A phone approval in under two minutes fails often today (the capability audit). Row 23's native deadline still bounds a hung command, and its clock stops during an approval. |

### 15.2 What revision 22 changes

| Where | Change |
|---|---|
| Section 3.9 | The mode-change row: a pending R approval is cancelled at the change (row W2b), not revalidated later |
| Section 4.3 | The re-enrolment frame: the relay reports a refused re-enrolment (`relay.reenrolment_refused`), and for a `github-app-token` the kernel stops the session; a `github-app-token` block carries a read token and one write token for each writable repository |
| Section 5 | `not_applied` on an R operation rests on the evidence section 4.7.1 lists |
| Section 3.8 | New configured limits: a profile's command and API-body caps, the installation's held-body cap, R operations per session per hour, each profile's upstream deadline, the renewal lead and back-off intervals, and the manifest's `T_shell` and margin |
| Section 3.11 | Revision 21's two R lines become seven classes, first six, `R-push`, `R-push-delete`, `R-pr-open`, `R-pr-write`, `R-pr-review` and `R-pr-other`. Opening a pull request is no longer always asks: it asks in Ask and Agent and is allowed in Auto (the rooms decision). With his answers of 2026-12-26, a seventh, `R-push-tag`, always asks. Refused routes are outside the table |
| Section 3.12 | `authority_changed` on `op.cancelled`; `credential_expired` on `op.denied`; `binding_mismatch`, `out_of_scope` and `credential_expired` as not-sent causes; `credential_expired` and `out_of_scope` for row W1a; and a new closed list, the relay's refusals by its grammar. Each is a new client schema version |
| Section 3.13 | The identifiers of sections 4.7.2 to 4.7.7, and row W2b |
| Section 4.6 | Suite 3's row points to its full list; a network prototype, from decision 4 as changed by V20, whose writes follow the policy table; the manifest's new network contents |
| Section 4.7.1 | W1 stores the relay's wire binding and binds the class, the grant, the policy revision and the installation, and needs an unexpired token and a target in the grant; W1a gains `credential_expired` and `out_of_scope`, W4 gains three causes; W2's revalidation is check one, and its release carries the wire binding's digest for check two; W5 reads GraphQL errors, and a closed list says when a failure carries `not_applied` (`W5-not-applied`); row W2b; opening a pull request is no longer marked always asks |
| Section 4.7.2 | New: the push and pull-request grammars, every write they allow with its class and route by mode, tags, the protected ref, the refused routes, target resolution, the caps, the ruleset a write grant requires, and what runs unasked in Auto |
| Section 4.7.3 | New: the binding, the repository fence (a write token for each repository), what the owner sees, check one (the kernel) and check two (the relay) at dispatch, row W2b |
| Section 4.7.4 | New: token renewal through the re-enrolment frame |
| Section 4.7.5 | New: the held client and the shell's timeout |
| Section 4.7.6 | New: the npm profile's rules |
| Section 4.7.7 | New: the network invariants NI1 to NI12, and suite 3's eighty-four rows, each citing a section and an invariant |

**What it supersedes.** Revision 21's mark of "always asks" on creating
a pull request (section 4.7.1), on the owner's rooms decision. Revision
21's "the request grammars and token renewal stay with the slice"
(section 4.7), which this revision specifies. Revision 21's statement
that an R approval pending at a policy change is revalidated when the
owner answers (rows 6 and 7 as applied to R): an R operation is now
ended at the change (row W2b). The first half of decision D5, install
scripts off with a named list, and "every write asks" in decision 4 of
the MVP plan, both by decision V20. Nothing else in revision 21 changes.

**What it adds that no input asked for.** Each is named so that a
reviewer looks at it:

- the protected ref (section 4.7.2), a second line behind the
  provider's rulesets, so that an agent cannot push to the default
  branch whatever the provider's settings are;
- refusing the whole push when one ref is refused, because a pack
  cannot be split;
- resolving a GraphQL write's node IDs before the ask, so that the
  approval names a repository and a pull request and not an opaque ID;
- forwarding only a listed set of headers, so that "the headers that
  matter" is exactly what is sent;
- a refused re-enrolment stops the session (section 4.7.4);
- a repository without a recorded no-overwrite ruleset is read-only in
  every grant (`GRANT-ruleset`, section 4.7.2);
- a write token for each repository and a read-only token for reads, so
  that a reused repository name cannot redirect a write (section 4.7.3);
- dropping, and logging, an `Authorization` header on an npm request
  (section 4.7.6);
- `R-pr-review`, for a review that comments or requests changes, which
  rooms' cross-family review may post, with an approving review refused.

### 15.3 What each builder changes

| Builder | Slice | Changes |
|---|---|---|
| The Judge | N6a | Scenarios for rows W1 to W8 with W2b, the seven R classes by mode, a mixed push taking the tag's class, refused routes making no operation, check one, a repository with no ruleset record given read only, an approval at the exact instant of its expiry, and when a failure carries `not_applied`. Each cites its row or identifier |
| Kernel core | N6b | Row W2b; check one; the binding fields in `op.proposed`; the digest in `relay.release`; the new reason values; the renewal deadline and back-off; the R classes in the policy table, read from the manifest; the configuration's list of writable repositories with their ruleset records |
| Relay | N4, N5, N7, N10 | N4: the renewal ceiling, refusing a wider block, expiry judged 60 seconds early, a block of several tokens and the choice of write token by repository ID. N5: the read grammar's resolution query. N7: the push and pull-request grammars of section 4.7.2, check two, the held progress lines, the caps. N10: the npm rules of section 4.7.6 |
| Launcher and manifest | N4, N9 | `T_shell` in the launch environment and the manifest's digest; the R expiry; the npm environment of section 4.7.6 |
| Admission | N8 | Suite 3's eighty-four rows (section 4.7.7) |
| Client wire | — | The new reason values and the new closed list (section 3.12); a new schema version |
| The application and rooms | R-10 | The approval card's contents (section 4.7.3); a tag's card; opening a pull request follows the member's mode, in a network prototype too (V20) |

### 15.4 Still open after this revision

- Every request mapping of section 4.7.2, until N5 and N7 capture `gh`
  2.104 and `git` 2.54 against stubs.
- Whether Claude Code 2.1.322 lets the manifest set the shell's timeout
  (section 4.7.5); if it cannot, no manifest is admitted with network.
- **Whether GitHub enforces the repository fence** on a push and on each
  REST write when the path names another repository, a public one
  included (section 4.7.3; slice N3, on a real App). A route where it
  does not stays disabled.
- Which parse and validation codes GitHub returns with no `data` entry
  (section 4.7.1, `W5-not-applied`); until they are captured the list is
  empty and every GraphQL failure counts at risk.
- The MVP plan's wording (mitzo-core `docs/mvp.md`: decision 4 and the
  rows for N2, N8 and N10) still says that every write asks in a network
  prototype and that install scripts are off. It is to be matched to
  decision V20 with the public copy of this note, not here.
- Whether the relay or the custodian could check the ruleset of
  `GRANT-ruleset` at each launch, with the App's read permission, instead
  of once at setup.
- Suite 4's row says an approval "held for the manifest's approval
  expiry in full still works" (section 4.6). Read strictly it meets the
  same clock rule as `3.held.full-expiry` did. It is not part of this
  slice and is not changed here; its builder should approve just before
  the expiry.
- Everything E1 leaves open for a real GitHub App (slice N3): minting
  time, whether the repository limit holds for every kind of query,
  public repositories outside the installation, revocation of a
  replaced token.
- Whether `git` 2.54 gzips a receive-pack body; the binding covers the
  bytes as sent either way, and the relay must decode a listed encoding
  to read the command list.

### 15.7 The owner's acceptance, and what his answers changed

The owner accepted revision 22 on 2026-12-26,
with answers that change its text (decision V20, his words
quoted there). **The changes
below were written after he accepted**, to carry out his answers:

| Answer | What changed |
|---|---|
| G1 (c) | A network prototype follows the policy table; the manifest setting `writes_always_ask`, which existed only for the prototype, is removed, with the rule that suite 3's Auto rows run both ways (sections 3.8, 3.11, 4.6, 4.7.2, 4.7.5, 4.7.7) |
| G2 (b) | Class `R-push-tag` and `GRAM-tag`: creating, moving and deleting a tag each ask in every mode; a mixed push takes the tag's class; what the card shows (sections 3.11, 4.7.2, 4.7.3) |
| G3 (a) | None: the text already said 600 and 540, capped at the admitted hold |
| npm install scripts | They run; no package list; the hosts stay closed; NI12 restated; the two npm script rows replaced (sections 4.7, 4.7.6, 4.7.7) |

**Added with them**, because the first and the last combine: section
4.7.2 states what then runs unasked in Auto and what still bounds it, and
makes the no-overwrite ruleset a precondition of a write grant, with a
row that shows it.

**One reading he should know of.** The option he chose said "tags as
their own always-asks class". It did not name moving or deleting a tag.
Both are allowed here, each asked every time and named on the card, as
deleting a branch is; refusing them instead is one line of `GRAM-tag`.

An independent reviewer checked these changes on
2026-12-26: not ready, one blocking finding
and two others, none of which changes a decision. All three are adopted
in section 4.7.2: the class of a push is one ordered rule, because the
older bullet could still have classed a tag as `R-push`; the summary of
what runs unasked in Auto says what its bounds do not reach, workflows
and disclosure by reads among them; and the ruleset's check record names
the repository ID and the App.

## 16. Revision 22 to revision 23: what takes authority away

Revision 23 carries out two decisions the owner made on 2026-12-28 (V21).

Nothing in revision 23 has been modelled or run. The Judge builder ran
the fault it corrects on 2026-12-27, against the kernel at mitzo-core
main `28694f80`. A revocation written before a turn ended was refused
`stale`, the session stayed `open`, and the next turn was admitted. One
written before a turn started was refused the same way.

### 16.1 What was wrong

- **A busy session could block a revocation.** Section 3.6, step 6, had
  every command about a session name the session revision, and a
  revocation was not among the exceptions. A turn that starts or ends
  moves that revision (section 2). Section 3.5's command table says a
  revocation takes row S4 "at once", and never `stale`.
- **The text said two things about a mode change.** Step 6 had every
  other command name the session revision, and said in the same sentence
  that a mode change is decided by the session's state alone. The built
  kernel and the client schema required the session revision, for a mode
  change and for an override change. So a change from Auto to Ask could
  be refused as a revocation could.
- **The session revision was the wrong check for a mode change in any
  case.** A mode change does not move it, so it did not reliably catch
  an old mode change sent again after a newer one.

### 16.2 What revision 23 changes

| Where | Change |
|---|---|
| Section 2 | Policy revision: each session has its own, it only goes up, turns do not move it, and which commands name it. Session revision: a revocation and a policy change join the commands that name something else |
| Section 3, head | Says that no row changes |
| Section 3.5, code table | `stale` covers the policy revision a change of mode or overrides names; a revocation is `stale` only by its store generation |
| Section 3.6, step 6 | A revocation names only the session and the store generation. A change of mode or overrides names the policy revision, and must. The histories a test must show. The sentence that said two things about a mode change is corrected |
| Section 3.6, step 7 | A retry after `no_effect` is `stale` when what it names has moved; a revocation's retry gets `no_effect` again |
| Sections 3.9 and 3.11 | A mode change and an override change name the policy revision |
| Section 3.12 | Where a caller learns the policy revision: the two events that record a policy change carry the new one, as the client schema already has it; after a revocation or an expiry, and before either event, the state read |
| Section 3.13 | No new identifier; which ones to cite |
| Section 8 | Decision V21 |

**What it supersedes.** Revision 20 withdrew the option to leave the
revision out of a revocation, together with the same option for a close
and a restart (section 13.13, finding 2). The reviewer had asked that
each be judged by itself, and nothing had asked for it then. Judged by
itself, a revocation is safe without one, for the reason in step 6. The
withdrawal stands for a close and for a restart.

**What stays as it was.** Every other command. A close names the session
revision. A restart that only stops may name its instance. A submit and a
steer may name the policy revision as well as what they must name.
`session.serve` names none. The command table, the reserve and trace F6
do not change: they say what a revocation does and that it is paid for,
not what it names.

### 16.3 What each builder changes

| Builder | Changes |
|---|---|
| Client wire | `session.revoke` names the session and carries no session revision; the store generation stays in the command's envelope, as for every command. `session.set_mode` and `session.set_overrides` carry the policy revision, required, in place of the session revision |
| Kernel core and the client transport | Step 6 for the three commands, with tests for the histories step 6 names |
| The Judge | The same histories as scenarios, written independently of the kernel's builder |
| The application | A mode change names the policy revision of the state it showed the owner. On `stale` it shows the mode in force, and the owner decides again |

### 16.4 Still open after this revision

- **A change that tightens can still be refused**, when another policy
  change came first. That is the limit the owner accepted. The act that always
  takes authority away is the revocation, and it stops an open session
  (row S4).
- **`session.serve` names nothing**, and it can loosen as well as
  tighten: it gives `deliver` and `restart` or takes them away. A
  delayed retry of one that was `no_effect` has the same shape as the
  mode change in step 6. It was not part of this decision and is not
  changed here.

### 16.7 Acceptance

The owner accepted revision 23 on 2026-12-30: "Yes. I accept r23". No rule
changed with it. The automated review had asked for it on this copy: the
note recorded his two decisions, and not his acceptance of the text that
carries them out.

## 17. Revision 23 to revision 24: larger tool calls, and API keys from anywhere

Revision 24 was proposed and accepted on 2026-12-30 (section 17.9). It
answers a finding of 2026-12-28, confirmed in the code, that a call of more
than about 1.6 KB of arguments is denied, a file's contents included
(`docs/mvp.md`, line 5.3), and it carries out the owner's decision of the
same day on API keys (V22). The kernel, event, transport and application
sources were read at `fee425b`.

### 17.1 Questions for the owner

**All three were decided on 2026-12-30** (decision V23): J1 (a), as a
starting number that is a setting (section 17.9 says how the owner put
it); J2 (a); and J3 (b), in two steps. This revision has adding only, and
replacing and removing follow in a revision of their own. The table is as
it was asked.

| # | Question | Options | Recommendation |
|---|---|---|---|
| J1 | **How large may one tool call be?** | (a) 256 KiB; (b) smaller, for example 64 KiB; (c) larger, for example 1 MiB | **(a)**. It holds nearly every source file, and an approval of that size can still be read on a phone. A larger file is written in parts. The number is configuration and can change later without a new revision. |
| J2 | **How much may one turn's tool calls and results add up to before the turn is stopped?** Today they share 1 MiB with the model's own output, so a long coding turn would be stopped part-way even without large files. | (a) 16 MiB of their own; (b) leave them in the 1 MiB; (c) no limit | **(a)**. (b) leaves the problem this revision is for. (c) lets one runaway turn fill the store. |
| J3 | **Should replacing and removing a key also work from any device?** The owner's words were about adding. | (a) Adding only, for now; (b) replacing and removing too | **(a)**. Replacing a key under an existing name changes, without a sign, which account the chats on that name use. If a key stops working while the owner is away from the Mac, they add a new one under a new name. |

### 17.2 What was wrong

- **A call was held to the size of a control record.** Section 3.10 says
  that every record has a maximum size and gave a tool call none of its
  own. The kernel used the control record's, 2,048 bytes.
- **The reason did not say so.** The model was told `limit`, the same word
  as for too many calls at once, which goes away by waiting. This does
  not.
- **The next limit was close behind.** Calls and results counted against
  the turn's content limit.
- **A page of events was bounded by their number only.** 256 events, each
  with a call at the limit, is 64 MiB in one line.
- **D9 said API keys are enrolled at the Mac.** The owner has changed that.

### 17.3 What revision 24 changes

| Where | Change |
|---|---|
| Section 3, head | Which rows change |
| Section 3.2 | Rows 1 to 5: a call that passes the tool limit is not decided. Row 1a: `too_large`, before `limit`. Row 4: the dispatch record names the operation and does not repeat it, as built. A note: what is asked, approved and run is one record |
| Section 3.5 | Row T4: the tool limit cancels a turn too, with a cause of its own, `tool_limit`. The role table: the owner may add an API key |
| Section 3.6 | The rule that credentials are made at the machine is about callers' credentials |
| Section 3.8 | The call limit; the smaller size of a call that opens a session; the new configured limits |
| Section 3.10 | A call is refused, never cut; the two limits of a turn, and what happens to the call or result that passes the tool limit; a call and its result are recorded once; the proposal is paid from free space; a larger call sets nothing more aside; trace F8; a large call and a crash |
| Section 3.12 | `turn.content` never carries a call or a result, as built. Pages, deliveries and buffers bounded in bytes, each large enough for the largest event; the owner can read all of a call before answering; `too_large` and `tool_limit` in the closed lists; the accounts read says when and how an account was added |
| Section 3.13 | The new identifiers |
| Section 4.3 | `account.add_key`; when and how each account was added; what the kernel's process and the custodian may keep; a provider's error never carries the key back |
| Section 4.6 | Suite 2: a provider's error that quotes the credential. Suite 4: a call exactly at the limit, and one byte more, on every gate route |
| Section 8; section 13.1, D9 | Decision V22, and what it replaces |
| Section 9 | What is not verified |

**What stays as it was.** Every state and every other row; what is set
aside for a session, a launch, a turn, a steer and an operation; what an
approval answer names; steps R0 to R6; the result bound; kind R's caps.

**Records already written.** No log is converted. One closed list grows, by
the cause `tool_limit`; no other record changes its format. Every call
recorded so far is under 2,048 bytes and stays valid. Replay gives each
allowance the same size as before, and no turn survives a start, so the
new way of counting changes no outcome of an old log. The kernel as built checks a record's size when it writes it
and not when it replays it, so it should also be able to read a log with
larger calls in it if a newer kernel is rolled back [src; not run]. **It
cannot read `tool_limit`.** Once a turn has been stopped by the tool limit,
a kernel from before this revision refuses that log and does not start
(step R0), as with any value added by an earlier revision.

**Accounts already saved.** They stay valid and are not rewritten; the
accounts read shows no time or way for them. **An account saved by a kernel
of this revision cannot be used by an older one.** Its time and way are in
the account's own file, because section 4.3 wants them in the same durable
write as the key, and the custodian as built refuses a file with a field
it does not know [src; not run]. After a rollback an open that
names that account is refused `account_missing`, and a diagnostic says that
its file cannot be read; the other accounts work as before. Going forward again brings it back.
Until then the owner can enrol the key again at the Mac.

### 17.4 What was considered and not taken

- **Raising the bound of every control record.** What is set aside is a
  number of records at that bound. For one session and its launch it is 34
  of them: about 70 KB today, and about 9 MB at 256 KiB.
- **Keeping large arguments in files beside the log.** It would be a
  second durable store, with its own write order, its own recovery and
  its own reserve, for something one record can hold.
- **One cause for both turn limits.** It would need no new value in the
  schema. The owner would then see "content limit" for a turn that ran too
  many large tools, and have nothing to go on.
- **A record in the log for each added key.** It would need room in the
  log, so adding a key would fail with the store at its bound, and it
  would make a credential's history part of what every client that reads
  the installation's events receives. The custodian's own trace needs
  neither.
- **Recording only a digest, and showing the owner the arguments live.**
  After a reconnect or an expiry nobody could read what was asked, and the
  log could not say what was run.

### 17.5 What each builder changes

| Builder | Changes |
|---|---|
| Kernel core | The call limit as a constant of the formula's configuration, applied to `op.proposed`; `too_large` with the two sizes; the tool limit beside the content limit; the check at start; the check on a call that opens a session. The arguments of an operation that has ended need not stay in memory |
| Client events and transport | Byte bounds on a page, a delivery and a buffer, checked at start against the largest event; every channel carries a call at the limit; `account.add_key`, whose parameters are never logged |
| Client schema | `account.add_key`, its answer and its refusals, beside the state reads and not among the commands; when and how an account was added, in the accounts read; `tool_limit` in the causes of `turn.cancelling`. No other event changes |
| Relay | `RELAY-key-back`: its own answer in place of a provider's 401, and the check of every other answer that is not a success |
| Harness drivers | The text of a `too_large` deny, which tells the model the size, the limit and to split the work |
| The daemon and custodian | `account.add_key` to the account store; add only; the time and way each account was added; an answer that tells "not written" from "not known"; the view refreshed before an accounts read; no core dump, buffers cleared, left-over temporary files removed. The time and way go in the account's own file; the release says what that means for a rollback (section 17.3) |
| The application | An approval opens to the whole call, says its size, and offers no Approve without it (revision 31 has one exception, the contents of a long file in a notification: `EV-summary`, section 3.12). Adding a key, by the rules of section 4.3, with the application's own record of each try and a notice on the owner's other devices. `docs/harnesses.md` (sections 5.5, 5.7 and 5.8, and item 7 of its open questions) and `docs/app.md`, brought to this text: section 5.8 there still offers replacing, removing and a lookup by request ID |
| The Judge | `too_large` and its place in row 1a's order; the call limit and tool limit, with the call that passes the tool limit cancelled and never dispatched; trace F8, and the same history under two call limits; that a call and its result are recorded once |

Tests go through the real daemon with a stub harness and a stub provider,
for a native write and for a Mitzo tool: a call exactly at the limit is
admitted, recorded, read whole by the owner, approved and dispatched with
the same bytes; one byte more is `too_large`. No test calls a model.

### 17.6 Still open after this revision

- **The log grows faster**, because whole files are in it, and version 1
  deletes nothing. The owner is told as the store fills, and raises the
  bound (section 3.10). A start reads the whole log, and the daemon as
  built also keeps the current log's events in memory. Both matter more
  now. Neither is changed here.
- **A tool's result is still cut at the result bound**, 64 KiB as built.
  For a native tool that is only what the log keeps. A Mitzo tool's result
  reaches the model cut, and says so.
- **Replacing and removing an API key from any device** is decided (J3)
  and not in this revision. Its text has to say what a replacement means
  for the chats on that account, how the owner notices one they did
  not make, and how they undo it. (Revision 26 does it: section 19.)
- **Signing in to a subscription from a phone** is a separate piece of
  work: the custodian runs the vendor's own sign-in (`docs/harnesses.md`, section 5.7).

### 17.9 Acceptance

The owner accepted revision 24 on 2026-12-30, in three answers. One rule
changed with them: section 3.8 now says that the call limit is a setting.

- **What was asked.** Each question came with one recommendation:
  "How big can one file write be?", 256 KB; "How much can one turn's files
  and results add up to?", 16 MB; "Which key changes can you make from any
  device?", "Adding only. Replacing or removing a key stays at the Mac."
  Three catches were named: storage fills faster because whole files are
  kept, going back to an older kernel gets harder, and a new key passes
  through the application's server while it is added. It ended: "If you're
  happy with all that, reply 'I accept revision 24 with your
  recommendations'."
- **What had been said before**, the same day, with the other options for
  each question: that someone who had taken over that server could read a
  key as it is added; that Mac backups include saved keys; that accounts
  added since the upgrade stop working on an older kernel; and that an
  older kernel does not start at all if a turn ever reached the 16 MB
  limit.
- **The first reply**, whole on this subject: "yes to all".
- **A second reply**, soon after, to the same three questions, whole: "ah
  yes, 1. I don't want to be hamstrung, what ever file size is optimal
  they allows us to use the system without restraint in the most efficient
  manner. 2. 16mb. 3. yes, all three". "All three" was the name of the
  other option for question 3 in the earlier message: add, replace and
  remove. The answer that came back read it so, and named the risk: anyone
  using a device the owner is signed in on could swap a key and move the
  owner's chats to another account.
- **What was asked next.** Two steps were proposed: this revision with the
  larger limits and adding keys; then replacing and removing "in their own
  small revision", which "will cover how you'd notice and undo a swap, and
  you'd accept that text separately". The same risk was named again. 256 KB
  was to stay as the starting limit, "a setting, so we can raise it if it
  ever gets in your way". The choice offered was "yes, split it", or
  "adding only" if that was all the owner meant.
- **The third reply**: "Yea split it".

**J1: how 256 KiB was decided.** The owner said "yes to all" to a message
that recommended 256 KB. The second reply names no number: it says what the
size is for. The owner was then told twice that 256 KB is the starting
number, a setting to be raised if it gets in the way; the third reply was
about the split and did not object. So 256 KiB as the starting number is a
reading of the second reply, and not a number the owner repeated. If it gets
in the way, it is raised, which is what the owner asked for.

So J3 is (b), and this revision carries the first half of it. The questions
said KB and MB; the limits are 256 KiB and 16 MiB.

**What the exchange did not cover.** The owner was not told that removing an
account does not cancel its key at the provider, or given the details that
followed a review, such as `RELAY-key-back` and what the kernel's process
may keep. They are part of the accepted text, and they are this note's
wording, not a decision the owner was asked for.

## 18. Revision 25: a reply as it is written, a write at a stop, and the installation's ID

Proposed on 2026-12-30, on revision 24, and accepted on 2027-01-01 (section
18.10). Revisions 26 and 27 were accepted in between; they touch other rules,
and this text has them.

Three things were asked for on 2026-12-30. The existing application
shows a reply while it is written, the model's thinking, how full the
context is and what sub-agents do, and the core client can show none of
these. The rows
contradicted each other about a network write that was already released when
its session stops. And no service could tell that the kernel's data
directory had been replaced.

A fourth came on 2027-01-01, from the builder of the admission run. The path
of Claude Code's program was to be in the manifest's digest, and it differs
from Mac to Mac. So a run of the suites on a CI machine could never give the
digest of the manifest that the owner's Mac uses.

### 18.1 Questions for the owner

**Answered on 2027-01-01** (decision V28): K2 (a), K3 (a), K4 (a), and K1 in
the owner's own words: "All thinking in thinking blocks just like Mitzo now." The
table is as it was written before the answers.

**What K1 comes to.** The existing application asks for the same display as
option (a), `summarized`, and shows whatever text comes back [src]. So the setting of section 4.6 stands, and the application shows it
as today:

- Each thought is a block of its own, in its place among the replies and the
  calls. It is folded, and opens with a tap.
- It is there while the model is still thinking, and its text grows if the
  model sends it in pieces.
- A thought whose content the provider hides is a line that says so. This
  text had left it out, and section 3.12 now has `hidden` for it.
- The history leaves a thought out in three cases only: the turn is past the
  limit of K2, the store is nearly full (section 3.10), or the turn was
  stopped in the middle of that thought. In the first two the application
  says that some thinking was not kept.

| # | Question | Options | Recommendation |
|---|---|---|---|
| K1 | **How much of the model's thinking do you want to see?** | (a) A readable summary of each thought, and the short notes between steps; (b) only the short notes | **(a)**. It costs the same: the model is billed for its thinking either way. On Opus 5.6 and Sonnet 5.6 a summary appears when each thought ends, not word by word. |
| K2 | **Should the chat's history keep the thinking and what sub-agents write?** | (a) Keep it, up to 512 KiB for each turn; (b) show it only while it happens | **(a)**. With (b) it is gone as soon as you leave the chat. Keeping it adds about 0.2 MB to a long turn, and it can never stop a turn or block a stop. |
| K3 | **Two rules for a network write that was on its way when a session stops.** Your five seconds are decided (V24). These two follow from it, and you have not been asked about them | (a) Both: if the relay, the part that sends it, has itself failed, the kernel ends it and ignores anything it says later; and after a stop every write whose fate is not known gives one reason, "the session stopped"; (b) change either | **(a)**. A failed relay's reports cannot be trusted. One reason is simpler to read, and the write asks to be acknowledged either way. |
| K4 | **May a safety run on GitHub's Mac count for your Mac?** Before Mitzo Core may run a setup, eight sets of tests have to pass on that exact setup | (a) Yes, if everything that matters is the same: the same Claude Code file, checked before every launch, the same settings and the same folders. Only two locations may differ: where Claude Code is installed, and where Apple's developer tools are; (b) no, every setup is tested on your own Mac, again after each change | **(a)**. **The risk:** Apple's developer tools, `git` among them, can be another version on your Mac than on GitHub's, and the tests would not see that. The sandbox is the same either way. With (b) your Mac runs all eight sets after every change. |

### 18.2 What was wrong

- **The log is the only way anything reaches a client, and it holds only
  finished things.** Putting every fragment of a reply in it would be
  hundreds of durable writes for one answer, in the store that a cancel
  and a revoke also need.
- **Usage and compaction were named, and thinking and sub-agents were not.**
  Thinking had no kind and no limit. A sub-agent's calls looked like the
  main model's.
- **All content shared one limit that ends the turn.** Thinking, counted
  there, would stop a turn whose answer was well within it.
- **Rows W4 and W6 said two things** about when a released write is recorded
  at a stop: in the step that stops the session, and after the relay's final
  report, which always comes later. Nothing said how long the kernel waits.
- **Operation IDs start again in a new log**, and a provider uses them as its
  key against running something twice.

### 18.3 What revision 25 changes

| Where | Change |
|---|---|
| Section 3, head | Which rows change |
| Section 3.2, notes | The idempotency key is unique within one installation |
| Section 3.3 | Step R0 writes the installation's ID, and refuses a log that gives two |
| Section 3.5 | Rows S4, S5 and S6: when a released write's outcome is recorded. Row S1: what it records of the parameters (`MAN-role`) |
| Section 3.7 | Live text is not a message any row reads |
| Section 3.8 | The new configured limits |
| Section 3.10 | Shown-only content: its limit, how it is paid for, and that it is left out and not refused. Usage moves to it. Trace F9, and a check that a live view changes nothing in the log. A rotation carries the installation's ID |
| Section 3.12 | What `turn.content` holds for each kind; `piece`, `cut` and `parent`; the context in use, also in the state reads; who may see live text |
| Sections 3.12.1 and 3.12.2 | New: live text, and the installation's ID |
| Section 3.13 | The new identifiers |
| Section 3.5, `launch_digest` | Which parameters it covers, now that the record leaves some out |
| Section 4.6 | The manifest names what the harness shows. Two paths are in its digest by role (`MAN-role`). A launch records only the parameter values not held elsewhere. Suites 3, 4, 5 and 8 |
| Section 4.7.1 | Rows W4, W6 and W6a, and the note `REL-stop` |
| Section 4.7.7 | Suite 3: five `3.stop` rows, and two rows that say more |
| Section 8 | Decisions V24 and V28 |
| Section 9 | What is not verified |

**What stays as it was.** Every state and every other row; every allowance
in section 3.10's table; the content limit, the tool limit and the call
limit; the rules for who may read; the number of event types. Live text
adds one notice on the connection, and no event.

**Records already written.** No log is converted. An event without the new
fields reads as before. **A kernel from before this revision refuses a log
that holds a `thinking` piece or a `usage` piece of this revision**, and does
not start (step R0) [src; not run]. Its own record of a piece has a closed
list of kinds: `thinking` is not in it, and `usage` is, but there it must
have a text, which these no longer have. This does not go against section
3.12, where the kind is an open set: that is what a client is sent, and a
client ignores a kind it does not know. A kernel that reads its own log must
not guess (step R0). No `usage` piece of the old form is expected in a log,
because as built no harness adapter reports one [src]; a newer kernel reads
one as having no value. New fields on known
records it ignores. So the release that writes these kinds comes after one
that can read them, and that one is what a rollback goes to. An older kernel that writes to the log after a rollback adds an epoch
without the installation's ID. That is allowed, and the next newer one goes
on with the ID the log has.

**The client and the kernel are upgraded together**, as now: the answer to a
connection's authentication has new fields, and today's client refuses a
field it does not know [src].

### 18.4 What was captured, and the load

**Claude Code 2.1.322**, on 2026-12-30, against a stub model on loopback,
with the admitted plan's arguments and environment [run]. **Codex 0.171.0**, from
this repository's fixtures and adapter [src; not run].

| Question | Claude Code | Codex |
|---|---|---|
| Text as it is written | Only with `--include-partial-messages`: one line for each fragment the API sends. The finished text follows whole, one message for each block. The option does not change what is asked of the model | Fragments, then the whole text |
| A turn stopped in the middle of a text | An assistant message with the text so far and `"aborted": true` | No finished item. The adapter has only the fragments |
| A turn stopped in the middle of a thought | Nothing is handed over | The same |
| The model's connection drops in the middle | No finished message; a retry notice, and the reply starts again from its first word | Not known |
| Thinking | A block with its text and a signature. The text is empty, short notes or a summary, by `--thinking-display` [run for what is asked; doc for what comes back] | Reasoning items and summaries exist, and today's adapter drops them |
| The context in use | On each assistant message: input, cached and newly cached tokens. The result line has a sum over all requests, and zeros after a stop. The window it reports there is 1,000,000, and the plan's compaction window is 200,000 | `last`, `total` and `modelContextWindow` (258,400 in the fixture), and today's adapter drops them |
| Sub-agents | Never fragments. Finished text and thinking only with `--forward-subagent-text`, with the call that started them. A gate request names the sub-agent, and a start notice before it ties that to the call | Turned off by the launch plan (pull request 213) |

**What is stored** (modelled, not measured). The assumed turn is a long one:
100 model requests in the main conversation, each with 800 bytes of
thinking; 40 short texts and a final one of 4 KB; three sub-agents with 30
requests each; and 20 changes of the context in use. Revision 25 adds about
230 KB and 255 records to it, and never more than 512 KiB. The same turn's
calls and results can be 16 MiB. A store of 1 GiB holds the additions of
about 4,000 such turns, and 20 a day add about 5 MB a day. The 64 KiB in
memory is for each running session.

**What is sent live** (modelled). At most 10 notices a second for each open
chat. A reply of 4,000 tokens over 50 seconds is about 500 notices and 100
KB, and 0 bytes in the log. The most one live view can ask for is 160 KiB
of text a second.

### 18.5 What each builder changes

| Builder | Changes |
|---|---|
| Kernel core | The kinds `thinking` and `usage`, read by one release before the next writes them; `piece`, `cut`, `parent`, `not_kept`; the shown limit and shown floor; the context in use in the session's state; the live piece, outside the session's queue; the installation's ID in `kernel.started` and in a rotation; `REL-stop` with rows S4 to S6, W4, W6 and W6a, when kind R is built |
| Client events and transport | `live` on a subscribe and its refusals; `live.update`, sent only when nothing else waits; a position for each subscription and no queue; `installation`, `epoch` and `started_at` in the answer to authentication |
| Client schema | The same, with the kinds and fields of `turn.content` and `op.proposed`, and the context in use in the state reads |
| Harness drivers | Claude Code: the three options; fragments to the live piece; `aborted` to `cut`; the source of a sub-agent's text and calls; usage from the main conversation's assistant messages only; every thinking block recorded, and a hidden one as `hidden`. Pull request 216 keeps only a message's text, so until this is built the notes between steps are not shown. Codex: the last text handed over at an interrupt; token usage and reasoning summaries no longer dropped |
| Launcher and daemon | The manifest's digest over the configured roots, with the two roles; the rendered profile's digest and the values not held elsewhere, the two real paths among them, in `session.opening`, no later than the digest change; a test of the largest launch record, with the largest network grant |
| Relay | The final report at a stop, and nothing sent after it; it already lets the thinking display through [src] |
| Providers | The tables of `INST-service`, one current for each installation's ID, and the one adoption of the table that is bound to the provider's credential today |
| Admission | The new manifest digest, and suites 3, 4 and 5. New fixtures, as captured: a sub-agent with both options, a reply stopped in the middle, a dropped connection, and the summarized display |
| The application | The live piece under the finished ones, dropped when it is replaced; each thought in a folded block of its own, as section 18.1 says for K1; a sub-agent's work under its call; "stopped" on a `cut` text; the context in use in the header; live text never stored |
| The Judge | Trace F9; the same history with and without live views; that no shown-only record is written when an allowance or the floor would be touched; the histories of `REL-stop` |

Tests go through the real daemon with a stub harness and a stub provider.
No test calls a model.

### 18.6 What was considered and not taken

- **Every fragment in the log.** A client could then resume by cursor alone.
  It is hundreds of durable writes for one reply, and most of them repeat
  what the finished piece says.
- **A checkpoint of the unfinished text every few seconds.** It would save
  half a reply after a kernel restart. The turn has ended by then, and the
  model has to be asked again anyway.
- **Thinking within the content limit.** It needs no new limit, and a turn
  that thinks for long would be stopped for it.
- **Setting space aside for shown-only content.** Every turn would need 512
  KiB more to start, for something that may be left out.
- **Recording a released write as unknown when the session stops, and
  correcting it later.** The owner would be shown "unknown" for writes that
  never left.
- **Leaving every path out of the manifest's digest.** An added executable
  or read root widens what a session can reach, and must make another
  manifest.
- **A digest of each developer tool.** They come with the system's updates,
  as the programs in `/usr/bin` do, which the digest does not identify
  either.
- **Making the operation's ID unique by itself**, as a random number. It
  would also do. But it changes the form of every ID already recorded, and a
  service would still not know that its table belongs to another log.

### 18.7 Still open after this revision

- **How large a thinking summary is**, on the models in use. If 512 KiB for
  each turn leaves much out in daily use, the number can be raised: it is
  configuration.
- **When Codex compacts**, and so what its window should be.
- **A sub-agent's text as it is written.** Claude Code does not give it.
- **Attached images and files, and questions an agent asks the owner**, are
  other work.

### 18.10 What the owner said, and the acceptance

- **Earlier on 2027-01-01** the owner answered K1 to K4 (decision V28). The
  answer to K1 added the rule for a hidden thought.
- **The text was then put to the owner**: "Do you accept
  revision 25 of the kernel rules? It covers replies appearing as they're
  written, and thinking shown in blocks as Mitzo does now. You've already
  answered its four questions, and its review is clean." The words "revision
  25" linked to the text.
- **The reply**, on this subject: "I accecpt 25."

So revision 25 is accepted, with the answers to K1 to K4.

**What the exchange did not cover.** The question named one of the four
changes. The five seconds for a write at a stop, the rest of that rule and the
two paths by role are in the owner's earlier answers (V24, K3 and K4). The
installation ID was not in the question; it is in the text it linked to. The
question did not say that nothing in this revision has been modelled or built;
the text says so. The details are part of the accepted text, and they are this
note's wording, not a decision the owner was asked for.

## 19. Revision 26: replacing and removing an API key from any device

Proposed on 2026-12-30 and accepted on 2026-12-31 (section 19.8). It is the
second half of the owner's answer to J3 (decision V23): adding, replacing
and removing a key are all to work from any device, and replacing and
removing get a small revision of their own, which covers how the owner
notices and undoes a swap, and whose text the owner accepts separately
(section 17.9). It is written on revision 24. Revision 25 is proposed at the
same time and touches other rules; whichever is accepted second takes the
other's text in and, if need be, the next number.

### 19.1 Questions for the owner

**Both were decided on 2026-12-31** (decision V26), as recommended: L1 (a)
and L2 (a). The table is as it was asked.

| # | Question | Options | Recommendation |
|---|---|---|---|
| L1 | **What should stand between a signed-in device and swapping or removing a key?** | (a) A confirm button, a notice on your other devices, and an easy way back; (b) also Face ID or the device's passcode, each time; (c) a second device or the Mac has to agree | **(a)**. (b) would stop a stranger holding your unlocked phone, and costs a second. It needs the native app's device unlock, which is not built; the app can add it later with no change to this text. (c) fails when the phone is all you have with you. |
| L2 | **After a swap, should chats move to the new key by themselves?** | (a) Yes, each at its next start, with a line in the chat; (b) each chat asks once first | **(a)**. (b) means a tap in every chat after each ordinary key change, and scheduled work waits for it. It does not stop a stranger, who can tap too. |

### 19.2 What was missing

- **Both could only be done at the Mac.** Revision 24 lets the owner add a
  key from any device. A key that leaked or expired still had to wait for
  the Mac, or be worked around with a new name and a restart of each chat.
- **A label was the only name a credential had.** So a replacement sent
  twice, or late, could put an older key back over a newer one, and
  nothing could tell. A lookup by request ID, which `docs/harnesses.md`
  proposed, answers whether a request ran. It does not stop a late one.
- **Nothing said what a change means for the chats on the account**, or how
  the owner would see one they did not make.

### 19.3 What revision 26 changes

| Where | Change |
|---|---|
| Section 3.5, role table | The owner may replace and remove an API key |
| Section 3.12 | The accounts read gives each credential's ID; `relay.credential_issued` carries it |
| Section 3.13 | `ENROL-change`, `ENROL-in-use`, `ENROL-notice` |
| Section 4.3 | The three rules; the ID in `account.status` and `credential.issue`; when the view is refreshed. `ENROL-key` points to them, and `added` also gives the credential's ID |
| Section 4.6 | Suite 2: a key is replaced and removed under a running session |
| Section 8; section 13.1, D9 | V26 |
| Section 9 | What is not verified |

**What stays as it was.** Every state, row, reserve and limit; adding a
key; what stays at the Mac (a subscription's token, the GitHub App, a
provider's base URL, callers' credentials).

**Going back to an older kernel.** An account saved by a kernel of this
revision has an ID in its file, and the custodian of revision 24 and
earlier refuses a file with a field it does not know [src; not run]. So
that account is `account_missing` there until the owner goes forward again
or enrols the key at the Mac, as section 17.3 says of revision 24's own
fields. The log is not a problem for the kernel: its record type ignores a
field it does not know [src; not run]. The client's event type refuses one,
so a client from before this revision cannot read a
`relay.credential_issued` that carries the ID [src; not run]. The kernel
and its clients are updated together, the clients first.

### 19.4 What was considered and not taken

- **Stopping running chats when their key is removed.** It ends work in the
  middle, for a key that is often still good. The list with a stop button
  gives the owner the choice.
- **Keeping the earlier key for a few days, to undo with one tap.** It keeps
  a second copy of a secret that may have been replaced because it leaked.
- **Starting every chat `fresh` after a replacement**, as for a change of
  account. An ordinary key change would then cost every chat its working
  memory.
- **Comparing the new value with the old one**, to warn that it is the
  same. It would need a digest or a comparison that something could report.
- **Remembering removed labels**, so that a late add is refused. The
  custodian would keep a name after its account is gone, and the owner
  could not use it again without saying so. What it would prevent is
  visible and one tap to undo.
- **A revision number for each label** in place of a random ID. After a
  removal and a new add it would start again, or the custodian would have
  to remember labels it no longer holds.
- **Refusing a submit to a chat whose account was removed**, before a
  launch is tried. It would be a new guard on rows T1 and S8. The launch
  already fails safely, and the application can say why from the accounts
  read.

### 19.5 What each builder changes

| Builder | Changes |
|---|---|
| Kernel core | `credential` on `relay.credential_issued`, `none` where there is none; the view refreshed after a replacement and a removal |
| Client schema and transport | `account.replace_key` and `account.remove_key`, beside `account.add_key`, whose parameters are never logged; the ID in `added`, in the accounts read and in the event |
| The daemon and custodian | An ID at every enrolment, add and replacement; compare and write under one lock that the Mac's commands take too. As built, enrolling replaces what is there with no check, removing does not flush the directory, so a removed account could come back after a crash, and the Mac's command takes no lock [src]; all three are fixed. The Mac's command refuses to enrol under a label in use, and names the ID to replace or remove |
| Relay, harness drivers | Nothing |
| The application | Replace and remove, with the confirmation and what it says at the field; which chats use an account, and which still run on an earlier key; the notice, which has no off switch; the line in the chat; the way back. `docs/harnesses.md` 5.7 and 5.8, and `docs/app.md`, brought to this text |
| The Judge | That a delayed or repeated replacement or removal is `stale`; that a launch never uses a credential that was replaced or removed before its issue |

Tests go through the real daemon with a stub harness and a stub provider,
and no test calls a model. A replacement while a chat runs, then its next
launch; the same with a removal; a launch in flight at the moment of each;
a delayed replacement after a later one, and after a removal and a new add,
is `stale`; of two devices at once one is `stale`; a device and the Mac's
command at once; two adds under one label at once; a delayed add after a
removal adds, and is shown as added then; a crash before and after the rename, and after a removal's
answer; a lost answer settled by the accounts read; a marked value found
nowhere but in the store.

### 19.6 Still open after this revision

- **A device unlock before a key change** (L1, option (b)), when the native
  app has one.
- **Cancelling the key at the provider** is the owner's, on the provider's
  site.

### 19.8 What the owner said, and the acceptance

- **That both should work from any device** was decided on 2026-12-30 (V23;
  section 17.9). The risk had been named: anyone using a device the owner is
  signed in on could swap a key and move the chats to another account.
- **The two questions** were put to the owner the same day, with the
  alternatives in section 19.1. A reply of "Yes to both" stood beside
  another item, so it was not recorded as a decision.
- **They were asked again**, with both choices and the reason for asking. The
  risk was named: someone holding the owner's unlocked phone could swap a
  key, and the chats would then send their content through that person's key
  until it is changed back. It was said that running chats keep the old key
  until they are restarted, that there is no undo and going back means
  entering a key again, and that removing a key here does not cancel it at
  the provider.
- **On 2026-12-31 they were asked once more**, as one of three items: "say
  'accept revision 26, both choices' to agree to these: You confirm with a
  button, and your other devices get a notice. Chats use the new key from
  their next start."
- **The reply**, on this subject: "Yes to all."

So revision 26 is accepted, with L1 (a) and L2 (a). The reply does not repeat
the choices. The list it answers names the revision and spells out both, and
neither of its other two items is about keys.

**What the exchange did not cover.** The last list did not repeat the risk;
the message of the day before had named it. The owner was not given the
details of the text, such as the credential's ID and `stale`, that an
account added later under a removed name is used by the chats that name it,
that the Mac's command now refuses a name in use, or what going back to an
older kernel does. They are part of the accepted text, and they are this
note's wording, not a decision the owner was asked for.

## 20. Revision 27: removing a damaged account from any device

Proposed on 2026-12-31 and accepted on 2027-01-01 (section 20.9). The
owner had said that removing a damaged key should
work from any device (V27); this is the text for how. It is written on
revision 26. Revision 25 is proposed at the same time and touches other
rules; whichever is merged second takes the other's text in.

### 20.1 Questions for the owner

**Both were decided on 2026-12-31** (decision V27), as recommended: M1 (a)
and M2 (a). The table is as it was written before the answers.

| # | Question | Options | Recommendation |
|---|---|---|---|
| M1 | **A file can be so damaged that nobody can tell whether it held an API key or a subscription sign-in. May a device remove it?** | (a) Yes, after a warning that it may be a sign-in that can only be set up again at the Mac; (b) no, only at the Mac | **(a)**. **The risk:** away from the Mac, you remove what you think is an API key, and it was your Claude sign-in. That account then stays gone until you are at the Mac. But no chat could start on it before the removal either, and you can move those chats to another account. What you really lose is the chance to mend the file by hand. (b) would leave out the common damage, an empty or cut-off file, which is what you asked for. |
| M2 | **A key file that other users of the Mac can open is not damaged: its key may work. May a device remove it?** | (a) Yes, and the app tells you to treat the key as leaked and cancel it at the provider; (b) no, only at the Mac | **(a)**. A device can already remove a working API key (revision 26), so this gives it no new power. Mitzo refuses to use the key in that state, and you should act on it soon. A subscription sign-in in such a file still cannot be removed from a device. |

### 20.2 What was missing

- **No device can see a damaged account.** If the file is damaged while the
  kernel runs, the accounts read goes on showing what it knew before,
  `usable` included. If the kernel starts with it damaged, the account is not
  in the list. The one sign is that the read says it was not refreshed, and
  that names no account [src; not run].
- **Nothing could name it.** `account.remove_key` names an ID, and the ID is
  in the file.
- **"Cannot be read" was one case, and it is four.** The custodian as built
  gives one kind of error for a garbled file, for one with a field it does not
  know and for one that others may read, and another for a disk error; the
  kernel treats all of them alike [src]. In three of the four the key may be good.
- **Revision 26 said that a removal shows only when a chat's next launch
  fails**, and section 19.4 lists refusing the turn before that as considered
  and not taken. The kernel as built does refuse it, and did before revision
  26: a turn that would start an instance goes through the same checks of
  harness, account and model as an open [src]. That is the better behaviour,
  because the owner is told at once and nothing is launched. So the text is
  corrected and the kernel stays as it is.

### 20.3 What revision 27 changes

| Where | Change |
|---|---|
| Section 3.5 | Row S8's guard, and the codes `harness_not_admitted`, `account_missing`, `account_expired`, `account_kind_not_allowed` and `model_not_allowed`: also for a submit that would start an instance, as built. `account_missing` also when the account's file cannot be used. The owner's row |
| Section 3.12 | The accounts read lists every account that has a file; states `unreadable` and `unknown` |
| Section 3.13 | `ENROL-unreadable` |
| Section 4.3 | The rule; the two states in `account.status`; the word `unreadable` in `account.remove_key`; what a removal or a replacement by ID gets when the file cannot be used; `ENROL-in-use` corrected for a chat whose account was removed |
| Section 4.6 | Suite 2: the launch after a removal, with a view that is behind and with one that is not |
| Section 8 | V27 |
| Section 9 | What is not verified |

**What stays as it was.** Every session and turn state, reserve and limit; every
call and every refusal code; every row but the words of S8's guard; adding a key; replacing and removing one whose
file can be used.

**Older clients.** The list of account states is closed, so a client from
before this revision cannot read an accounts answer that has one of the new
states [src; not run]. The clients are updated first, then the kernel.

**An older kernel** has neither the states nor the word. A removal that names
the word is `invalid` there, and the account is as section 20.2 says.

### 20.4 What was considered and not taken

- **One state for all four cases**, removable while the file "cannot be
  read". After a rollback every account that the newer version saved would
  look damaged, sign-ins included, and one tap would lose a good key.
- **Refusing whenever the kind is not known.** M1, option (b).
- **Guessing the kind from the chats' logs**, which record the kind of each
  credential issued. It is the kind of an earlier credential, and the account
  may have been changed since.
- **Reading the kind out of a cut-off file.** The first bytes often still say
  it. But a rule that relies on a part of a file is one more thing to get
  wrong. The kind is read only from a file that still has its whole form
  (section 4.3). The answer to M1 stands without it.
- **A name made from the file** (a digest, its time or its size), so that a
  late request could not reach a second damaged file. A digest would be made
  from the key. What it would prevent is the removal of another file that
  nothing can use.
- **Mending the file's permission** when it is `exposed`. The key would go on
  being used after others may have copied it, and nobody would be told.
- **Moving the file aside** in place of removing it. It keeps a copy of a
  secret that the owner has asked to remove.
- **Replacing a damaged key in one call.** Removing and adding does it, and
  nothing is lost in between, because nothing could start on the account.

### 20.5 What each builder changes

| Builder | Changes |
|---|---|
| Client schema and transport | `unreadable` and `unknown` in the accounts read's states, with their reasons in a closed list of their own; `kind` left out when it is not known; `credential` can be the word `unreadable` there and in `account.remove_key`, and never in `account.replace_key` or in an event. In the same change, `schemas/client/v1/README.md` stops saying that no kernel serves `account.replace_key` and `account.remove_key`, which is wrong once mitzo-core pull request 242 lands |
| Kernel core | The two states in its view, each with its reason; an open, a restart that names one and a turn that would start on one refused `account_missing`, by the check that is there; the earlier view kept for opens after `read_failed`; `refreshed` is false only when the custodian could not say |
| The daemon and custodian | The four cases, in the order of the table; the second look and the removal, or the replacement, in one step under the lock; the Mac's list, remove and replace commands. As built, the daemon's watch on the accounts compares what is in the files and not their permissions, so it does not see a file opened to others or closed again; and one file that it cannot read stops it from noticing any change at the Mac [src]. Both are fixed |
| The application | Shows the account as damaged, open to others, saved by a newer version, or not readable now; removal for the first two only; the warning when the kind is not known; what it says about a leaked key; the reason in the notice. mitzo-core `docs/harnesses.md` 5.7 and 5.8, and `docs/app.md`, brought to this text |
| Relay, harness drivers | Nothing |
| The Judge | That a removal that names `unreadable` never removes an account that can be used, one that is `newer` or one that cannot be read just now; that a replacement never writes over a file that cannot be used; that nothing launches on an account in either state; and row S8's guard as now stated |

Tests go through the real daemon with a stub harness and a stub provider, and
no test calls a model. For each of an empty file, a cut-off one, a garbled
one, one open to others, one with a field and one with a kind that this
version does not know, and one that the system will not let it read: what the
accounts read shows, before and after a restart of the kernel, and what a
removal answers. That the other accounts are shown as they are meanwhile, and
that a change to one of them at the Mac is still noticed. A file mended, by
its permission and by its contents, between the read and the removal is
`stale` and is still there; so is one replaced at the Mac. A repeated removal
is `account_missing`, and `stale` once a new key is there. A removal and a
replacement, each by ID and by `none`, of an account whose file has since become
`exposed`, `newer` or `damaged` are `stale`, and `store_failed` while it is
`read_failed`; the file is the same, byte for byte, after each. A subscription's file is
`kind_not_changeable` when it is `exposed` and whole, and when it is `damaged`
but still has its form and its kind (its value is missing, say); one that is
cut off after its kind is shown with no kind, and is removed (M1). A crash before and after the removal's answer. A
chat that runs on the account goes on; once it has stopped, its next turn is
refused `account_missing`, and with a view that is behind its launch ends
`credential_unavailable`. Removing and
adding under the same name, then the chat's next launch. The Mac's command
against a device at once. A marked value in a damaged file is found in no
answer, notice, log or diagnostic.

### 20.6 Still open after this revision

- **Telling the owner when an account's file goes bad**, before they look at
  the accounts or a chat fails to start. The application can do it from the
  accounts read, with no change to this text.

### 20.9 What the owner said, and the acceptance

- **On 2026-12-31** the owner said that removing a damaged key should work
  from any device, and later the same day answered "Yes to both" to M1 and
  M2, which were put with the recommendations and the risk of the first
  (decision V27).
- **The text was put to the owner on 2027-01-01**, in one question with a
  link to it: "Do you accept the damaged-key rules? You could remove a
  damaged key from any signed-in device. They include your two earlier
  yeses, plus one correction: a message that would start a chat on a removed
  account is refused before anything launches."
- **The reply**, on this subject: "Yes. I accept."

So revision 27 is accepted, with M1 (a) and M2 (a).

**What the exchange did not cover.** The question did not repeat the risk of
M1; the message of the day before had named it. Nor did it repeat two changes
made after the review, when a kind can be read and what a replacement gets
when the file cannot be used; the owner had been told of both the day before.
The owner was not given the other details of the text, such as the four
cases and their order, or that the clients have to be updated before the
kernel. They are part of the accepted text, and they are this note's wording,
not a decision the owner was asked for.

## 21. Revision 28: the thinking level, and changing what a chat runs on

Proposed on 2027-01-01, on revision 25, and accepted on 2027-01-02 (section
21.9). It now has the text of revisions
31 and 32, which were accepted before it. Today's Mitzo lets
the owner choose a level, a model and an account, and change them in an open
chat. The contract has no level at all, and lets an open chat change its
account only.

### 21.1 Questions for the owner

**Answered on 2027-01-01** (decision V29): (a) each. They were put in these
words, with "I recommend yes to all three":

- "The change counts from your next message. A reply already being written
  finishes first."
- "If the chat would lose its memory after a model change, Mitzo tells you
  first and you choose whether to go on."
- "Changing the account still starts with an empty memory. Mitzo tells you
  first and can offer a summary to carry over."

The reply begins: "Yes." It was read as yes to all. The owner was told so, and
took nothing back. The question did not say that the message after a change
takes longer to
start, because the program is started again, or that going on without the memory
leaves the whole chat readable; the table below does. The table is as it was
written before the answers.

| # | Question | Options | Recommendation |
|---|---|---|---|
| P1 | **You change the thinking level or the model in a chat. When should it count?** | (a) From your next message. A reply that is being written is finished first. The chat remembers everything, and the next message takes a little longer to start, because Claude Code or Codex is started again; (b) at once, which cuts the running reply off | **(a)**. It is what you would expect from a setting, and nothing is lost. |
| P2 | **A chat may turn out not to remember what was said after a change of model. Nobody has tested it yet. What should happen then?** | (a) Mitzo says so before it changes anything, and you choose: stay, or go on with an empty memory. You can still read the whole chat; (b) it goes on with an empty memory by itself | **(a)**. With (b) the model would forget the chat and you might not notice. |
| P3 | **Changing the account still starts with an empty memory, as you accepted earlier. Keep that for now?** | (a) Yes. The app says so first, and can offer to hand over a summary; (b) find out now whether a chat can keep its memory across accounts | **(a)**. To find out takes real messages on two of your accounts, and it can be added later without changing these rules. |

**One correction needed no answer.** Rows 1a and 1b said to answer a report
from a replaced instance, and revision 21, which the owner accepted, had already decided
that it is counted and not answered. The rows now say so (section 21.3).

### 21.2 What was missing, and what the harnesses can do

- **A level has nowhere to go.** `session.open` names a harness, an account
  and a model. So New chat leaves the control out.
- **The model is fixed for the chat's life.** A restart may name another
  account and nothing else.
- **A header has to guess.** The state reads give the instance's number and
  not its account, model or level. They have to be put together from the events.
- **The kernel would pair an account with a model that its provider lacks.** It
  checks the manifest's list for the account's kind, and only shows the
  account's own [src, `crates/kernel/src/kernel.rs` and `ports.rs` at `30230a2`].
- **The manifest as built holds one model,** inside its arguments [src,
  `crates/kerneld/src/session.rs` at `f582bb4`]. Two models would be two
  manifests, and an installation has one for each harness.

| | Claude Code 2.1.322 | Codex 0.171.0 |
|---|---|---|
| Levels | For each model it reports whether it has levels and which: `low`, `medium`, `high`, `xhigh` and `max` for all four it lists [fixture, `plain`] | A turn has an `effort` [schema]. Which values each model takes is not in the fixtures |
| Given at the start | The option `--effort` [help of 2.1.272; not read from 2.1.322] | With each turn. A resume has a `model` and no `effort` [schema] |
| Changed between turns, in place | No fixture has a request for it. Only `initialize`, `interrupt` and `set_permission_mode` were captured | A turn may name a `model` and an `effort` [schema]. No fixture sends either |
| Resumed with another value | Not tried | Not tried |

### 21.3 What revision 28 changes

| Where | Change |
|---|---|
| Section 1 | The line that left the change out |
| Section 3, head | Which rows change |
| Section 3.2, and the closed list of reasons in section 3.12 | Rows 1a and 1b, and the note "An old allow is never replayed": a report from an instance that is not the current, attached one is counted and not answered, whether or not its key has an operation. A correction: revision 21 adopted this (section 14, R5), and neither the rows nor the public copy took it. The kernel already does it, before it looks at the key [src, `crates/kernel/src/kernel/flow.rs` at `30230a2`] |
| Section 3.5 | `ACCOUNT-models`, `LEVEL-open`, `RUN-change` and `RUN-state`; the restart's row in the command table; the code `level_not_allowed`; what `unsupported` and the account codes also cover; rows S1 and S8; what row S8 launches with; what a service's restart cannot name; the pending configuration's two new parts |
| Section 3.12 | `runs` in the state reads; the levels in the manifests read; an account's own models in the accounts read |
| Section 3.13 | The new identifiers |
| Section 4.6 | `MAN-choice`; two capabilities; suite 4 |
| Section 8 | Decision V29 |
| Section 9 | What is not verified |

**Why no answer protects as well as a deny.** Silence is not an allow: no
operation is created and nothing is dispatched. A session that is not `open` has a
closed gate, or one not opened yet, so no answer could leave. And a new instance
starts only from `quiesced` (row S8), when containment has shown that no process
of the earlier one is left to read an answer.

**What stays as it was.** Every state and every row but rows 1a and 1b and the
words of S1 and S8; what an open must name; the rule for a changed account; that only the
owner chooses what a chat runs on; every limit and reserve.

**A provider that opens a session** may name a level, because the
configuration is the same payload. It is checked the same way, and it is in the
arguments that the owner approves.

**An older kernel** refuses a configuration with a field it does not know
[src, `crates/kernel/src/record.rs` at `f582bb4`]. So one release reads the
new fields before the next one writes them. **An older client** does not know
them either: the clients are updated first.

**What may come later fits beside it.** The new fields are optional members of
the open's configuration and of the restart, so a further field of an open
needs none of these rules changed.

### 21.4 What was considered and not taken

| Choice | Why not |
|---|---|
| Change the level in place, between turns | Codex has a field for it and Claude Code showed none, so it would be two ways to do one thing. Each `session.opening` would no longer say what its turns ran at. It can be added later as a capability, when a fixture shows it. |
| Name accounts in the manifest, each with its models | A label is the owner's and can be added from the phone; each new one would need another admission. |
| Leave a wrong pair to the provider's error | The chat opens and then fails at its first message. |
| Keep a change for after the running turn, in the kernel | One more pending thing that a cancel, a close and a crash have to agree on. The application can send the restart when the turn ends. |
| A closed list of levels in this note | The harnesses' lists differ and grow. |
| Ignore a level that a model lacks, or take the nearest | The owner would see one level and get another. |
| Start fresh by itself where a change cannot resume | The chat would forget without a word (P2). |
| Keep the deny of rows 1a and 1b for a replaced instance, and change the kernel | It needs a way to send past a closed gate, to a process that is gone, and it protects nothing. |
| One capability for both changes | A level is a setting of each request; another model has to accept what the first one saved. One can work and the other not. |

### 21.5 What each builder changes

| Builder | Change |
|---|---|
| Kernel core | The level in the configuration and in every `session.opening`; the model and the level in the pending configuration; the checks of `RUN-change` at admission and in row S8; `level_not_allowed`; `runs`; the account's own list in the account check |
| Client schema | `level` on an open; `model` and `level` on a restart; `runs`; the levels and the default in the manifests read; an account's own models in the accounts read, which does not give them today [src, `crates/kernel/src/read.rs` at `30230a2`]; two capabilities; the code |
| Harness drivers | Claude Code: the option. Codex: the effort on every turn of an instance |
| Launcher and daemon | `<model>` and `<level>` in the manifest's digest, in the same change as `MAN-role`'s two paths, so that there is one new digest and not two; the configured lists; the launch's model to its relay |
| Admission | The rows of suite 4; the levels of the pinned Codex's models |
| The application | The level beside the account and the model, for a new chat and in an open one, from the manifests read, with only the models that the account's own list allows; the header from `runs`; "not known" where there is no record; a changed choice sent when the running turn has ended; the warning before a fresh start |
| The Judge | Each of: a level offered, not offered, and not named; a changed model that lacks the chat's level; a change with and without the capability; a change and an account together, in one command and in two, in both orders; each again with a kernel restart before the submit; and a manifest that changed in between. For `ACCOUNT-models`: two accounts of one kind, one of them with a list; a model on both lists, on the manifest's only, and with an empty list; at an open, a restart and a submit. For rows 1a and 1b: the model and the scenarios `op-refused-stale-instance` and `op-too-large-in-row-1as-order` expect no answer to a report from another instance, and still no record and no operation; and one scenario for a key that already has an operation |

**In two steps.** The text is accepted as one, and may be built in two parts,
because New chat needs only the first:

1. **A level for a new chat.** `LEVEL-open`; `ACCOUNT-models`; the lists and the default of
   `MAN-choice`, in the manifest and in the manifests read; `level_not_allowed`
   for an open and for a submit that would start an instance; the level on every
   launch of that chat, and in its `session.opening`; and `runs` (`RUN-state`).
   For Claude Code alone at first: the levels of Codex's models have to be
   captured before its manifest may list any.
2. **A change in an open chat.** `RUN-change`, with its two capabilities and
   their rows in suite 4, and the real run that `resume_across_models` needs.

Until the second is built, a restart that names a model or a level is refused
`invalid`: the client schema has no such field there [src,
`schemas/client/v1/command.schema.json` at `30230a2`].

### 21.6 Still open after this revision

- **The real run that `resume_across_models` needs.** The owner is asked for it
  when the rest passes, with the model and the account named.
- **Whether flows, rooms and roles name a level.** Their own documents say.

### 21.9 What the owner said, and the acceptance

- **The owner was asked on 2027-01-02**, with a link to the text and "I recommend
  accepting all three", of revisions 28, 33 and 34. Of this one:
  - "You pick a thinking level when you start a chat, and can change the level or
    model later. A change counts from your next message."
  - "If the chat would lose its memory, Mitzo tells you first and you choose."
  - "**Catch:** nobody has tested whether a chat keeps its memory when the model
    changes. That needs a real test later, and I'd ask you before running it.
    Picking a level for new chats comes first and doesn't depend on it, starting
    with Claude."

  It said that none of it is built, and that each one could be accepted, changed
  or refused.
- **The reply**, of this one: "Yep. I accept."

So revision 28 is accepted, with the answers to P1 to P3.

**What the exchange did not cover.** The question did not name three parts of the
text: that an account's own list of models limits its chats, that a changed
account starts with an empty memory (the answer to P3, section 21.1), and the
correction of rows 1a and 1b. They are in the text that it linked to. The details
are part of the accepted text, and they are this note's wording, not a decision
the owner was asked for.

## 24. Revision 31: answering every approval from a notification

Proposed on 2027-01-01, on revision 27, and accepted the same day (section
24.8). It now has the text of revision 25. The owner had said: "all approvals
should be able to be sent via iOS notifications or on watch os", and, after
seeing a mock, "I should be able to approve and or reject every type via either
watch or iOS" (decision V31). Sections 21 to 23 are kept for revisions 28 to
30.

### 24.1 What the owner was asked, and answered

**All three were answered on 2027-01-01** (decision V31). The reply to U2 asked a
question back, which was answered
later that day (section 24.8). The table is as it was written before that.

| # | Question, as it was put | The recommendation | Answer |
|---|---|---|---|
| U1 | **Long files.** "can Approve be offered when the notification shows only the file's name and size, and says the content isn't shown?" | Yes | "Yes." |
| U2 | **The watch.** "shall we build the small Watch app after the iPhone part?" It could show the whole request there and offer Approve once the owner reaches the end | Yes | "Yea? Or we can do both?" |
| U3 | **The look**, with a mock in which a long command is shown whole and Approve appears at its end | Yes | "Yes on the notifications. Looks great but I should be able to approve and or reject every type via either watch or iOS" |

**What the owner was told besides.** That a long command must not be approved with a
part of it hidden, because something harmful could be in that part. And that
the chat's name and the request can be read on the lock screen if the iPhone
shows previews while it is locked, with the setting that changes it.

**What was still to be put to the owner** when this was written, and was (section
24.8): that the "both" in U2 is not in the text, and that with U1 the owner approves
the whole file, the unseen part included. The question was about long
files, so a short one is always shown (`EV-summary`).

### 24.2 What stood in the way

- **Section 3.12 (`EV-call-whole`)** has an application offer Approve only if
  it can show all of the arguments. Nothing said when a notification does.
- **Section 4.7.3, "What the owner sees",** let a notification show a shortened
  preview only, and had the owner answer from the card.
- The answer to `CEN-218EE1535ABD` in the source's section 15.6.1, which is not
  in this copy, and the application's row in section 17.5, repeat the two.

### 24.3 What revision 31 changes

| Where | Change |
|---|---|
| Section 3, head | That no row changes |
| Section 3.12 | `EV-notify` and `EV-summary`, new; `EV-call-whole` points to them. `EV-notify` was called `EV-shown` until this revision took in the text of revision 25, which has another rule of that name |
| Section 3.13 | The two identifiers |
| Section 4.7.3 | What the owner sees: a notification's own view can show all of it |
| Section 8 | Decision V31 |
| Section 9 | What is not verified |
| Sections 15.6.1 and 17.5 | A pointer in the two rows that repeat the old rule |

**What stays as it was.** Every state, row, command, event, limit and reserve.
The application's own card still shows the whole request, the contents of a
file included. What is bound and checked at a dispatch (section 4.7.3) is the
same, whatever was on the screen.

### 24.4 What was considered and not taken

| Choice | Why not |
|---|---|
| A summary of every long request | The first form of this revision. The application's own view can show a long text in pages, so nothing but the contents of a long file needs it. |
| A tested length up to which the system's own view on a watch may offer Approve (the "both" in U2) | It would serve short requests only, and need a new test for each major version of the watch's system. The program on the watch serves all. |
| A summary written by a model, or the session's own description | The one can be wrong, and the request's text can steer it. With the other, the one that asks writes what the owner reads. |
| The kernel makes the text, or records what was shown | It cannot check a screen, so its record would say only what the application claims. |
| Shorten the list of refs or of earlier operations to "and 3 more" | Each is something the owner approves. |
| Never show a request on a locked device | The device has a setting for it, which also covers every other application, and the owner was told. |

### 24.5 What each builder changes

| Builder | Changes |
|---|---|
| Kernel, client schema, relay, the Judge | Nothing |
| The application | The gateway's text for each tool; the application's own view of a notification, on the phone and then on the watch; the credential that only reads waiting approvals; the record of an answer given with a file's contents not shown. `docs/app.md` brought to this text: section 4.3, rows 75 and 77 of the parity table, and the slices for notifications and for the watch |

**Tests**, in the application, with no real push and no model: each class of
section 3.11 that can ask, approved and rejected; a shell command, a push with
many refs and an API write, each longer than one screen, with no Approve before
the end; a file write and an edit of several files with the contents left out, and
the same one line and one byte under the two limits of `EV-summary`, with the
contents shown;
a session to be opened, with long instructions; an approval that shows earlier
operations, one of them a long command and one still running; text from a
session that imitates a line of the application's, with line breaks and
direction marks; a view that did not load; the arguments missing or not
matching their digest; a locked device; and an answer that is late, repeated or
for another approval (rows 9 and 11).

### 24.8 What the owner said, and the acceptance

- **Two questions were put to the owner on 2027-01-01**, each with its
  recommendation:
  - "**Do you accept the rules for approving from a notification?** You can
    approve or reject every kind of request on the iPhone and the Watch.
    Approve appears once you've reached the end of the request. A file over 50
    lines or 4 KB may show only its name and size. The builder picked those
    limits. If you approve one of those, you also approve lines you haven't
    seen, and one of them could be harmful."
  - "**Is our own Watch app enough?** You asked about doing both. That would
    also let you approve short requests on a Watch without our app. I recommend
    only our app, because Apple's built-in view can cut text off without
    telling us."
- **The reply** begins: "Yes." The rest of it is about other parts of the
  application. It was read as yes to both, as recommended.
- **The owner was then told so**: "I took your 'Yes' as yes to everything I'd
  asked", with both named, and "Tell me if any of those wasn't a yes." The
  owner's next two messages answer other questions and take nothing back.

So revision 31 is accepted, with the program on the watch alone.

**What the exchange did not cover.** The question had no link to this text, and
did not say that nothing in it has been modelled or built. It named the two
limits as the builder's choice; they are this text's. The owner was not given
the other details, such as what a locked device shows, or
that an approval which releases earlier operations shows each of them. They are
part of the accepted text, and they are this note's wording, not a decision
the owner was asked for. One name changed with the acceptance and no rule did:
`EV-notify` (section 24.3).

## 25. Revision 32: one edit that names several files

Proposed on 2027-01-01, on revision 27, so
that Codex can edit files in a session, and accepted the same day (decision V32;
section 25.9). It now has the text of revisions 25 and 31, which were accepted
after it was written. Sections 21 to 23 are kept for revisions 28 to 30.

### 25.1 What stood in the way

- The policy has two rows for a file edit, inside the write roots and outside
  them. The kernel decides which from **one** argument that holds **one** path
  (R18), and denies the edit if that argument is not a string [src,
  `crates/kernel/src/policy.rs`].
- A Codex patch is one call that can add, change, delete and move several
  files. Its paths are in a list. So every Codex edit would be denied, or, if
  the adapter reported one path of several, the others would go unchecked.

### 25.2 The change

| Where | Change |
|---|---|
| Section 3, head | That no row changes |
| Section 3.11 | An edit is inside only if every path it names is; what counts as outside |
| Section 3.12 | The application lists every path of an edit, and what the harness says of it |
| Section 3.13 | Four new identifiers |
| Section 4.6, tools | The manifest's entry for an edit tool names one path or a list |
| Section 4.6, suite 4 | What a manifest with such a list must show |
| Section 4.6, Codex | When the adapter must say that it does not know the paths |
| Section 8 | Decision V32 |
| Section 9 | What is not verified |
| Section 14 | A pointer in R18 and R19 |

**What stays as it was.** Every state, row, command, event, limit and reserve;
`POL-N-edit-inside` and `POL-N-edit-outside` of section 3.13, whose answers in
each mode are the same; the meaning of an
edit by Claude Code; and the bytes of its manifest, so its digest. A manifest
that is admitted stays admitted.

### 25.3 What it means for the owner

- **A patch with one file outside does nothing at all**, in every mode, and the owner is
  not asked. The agent is told that it was denied, and can send the rest
  again without that file.
- **In Ask the owner answers once for the whole patch.** The card lists every
  file. Some of them cannot be approved without the others.
- **In Agent and Auto a patch inside the write roots runs without asking**,
  however many files it changes or deletes, as Claude Code's edits of one file
  do now.

### 25.4 What was considered and not taken

| Choice | Why not |
|---|---|
| Allow the files that are inside, and deny the others | The harness takes one answer for one patch. Half of a patch can also leave the code broken. |
| Ask the owner about a patch with a file outside | The sandbox would refuse the write anyway, and an edit of one file is denied there too. |
| One operation for each file | The harness asks once, and rows 1 to 1b make one operation of one call. |
| The adapter checks the paths and reports one | The policy would then be in the adapter, which the Judge does not test for it, and the log and the card would show one file of several. |
| The manifest names the places, and the kernel refuses a member it does not know | The adapter is made for the pinned version and already has a closed list of what Codex may send [src, `crates/codex-adapter/src/lib.rs`]. The kernel would need a second one. |
| Classify a Codex patch as shell | It would ask in Agent for every edit, and in Auto it would allow one with a path outside, leaving only the sandbox. |

### 25.5 The Judge

**Its reference model does not change, and neither do its scenarios.** The model
holds no path. A scenario says whether an edit is inside or outside, and the
model decides from that and the mode [src, `judge/reference-model/src/model.rs`
and `adapter.rs`, and the two scenarios `pol-native-edit-inside` and
`pol-native-edit-outside`]. This revision changes only how the kernel comes to
that one fact.

It follows that the Judge cannot show the new part. Its adapter for the kernel
gives the edit tool one path. So the kernel's own tests carry it, and suite 4
for a manifest that uses it. The Judge's adapter may run the same two scenarios
a second time with an edit tool whose entry names a list, one path outside among
several inside. That would change no scenario, and it is not a condition for
building this.

### 25.6 What each builder changes

| Builder | Changes |
|---|---|
| Kernel | The tool table's entry for an edit has a second form, a list; the decision over every path. The first form keeps its encoding: the test that pins a known installation's digest must still pass, unchanged |
| Codex adapter and manifest | The entry for Codex's patch tool; the cases in which the list is `null` (section 4.6); a capture, against the stub, of a patch that moves a file, and of one that changes several |
| Application | The card lists every path, with what the harness says of it |
| Admission suites | Suite 4's new lines, in a pull request of its own, because its paths are protected |
| Claude Code's adapter, client schema, relay, reference model | Nothing |

**Tests** in the kernel, with no harness: all paths inside, in each mode; one
outside among several, first, in the middle and last; a move from inside to
outside and from outside to inside; a move whose target is null and one without
the member; an empty list; no such argument; an argument that is `null`, a
string or an object; an entry that is not an object, that has no path, or whose
path or target is a number; a path with `..`, a relative one and an empty one
among good ones; a deletion outside; and a tool with the one-path form given a
list. In the adapter, one test for each case of section 4.6, with these among
them: an entry that moves a file, under a manifest that names no target; a
member that is null, and the same one that is not; and a change to the patch
before the report, before the answer and after an allow. In the application, a
card for a list with each kind of entry, and one for a tool with one path.

### 25.9 What the owner said, and the acceptance

- **The owner was asked on 2027-01-01**: "do you accept
  these rules for its edits?", of Codex, with these four:
  - "One edit may change several files."
  - "It's allowed only if every file is inside the workspace. Otherwise the
    whole edit is refused."
  - "Moving a file is refused for now, until we've seen exactly what Codex
    sends for a move."
  - "Claude's edits stay as they are."

  It ended: "I recommend yes. The rules have passed review, but nothing is
  built on them yet."
- **The reply** ends: "Yes on the codex edit rules". The rest
  of it is about other questions.
- **Two effects were put to the owner after that,** because the question had not
  named them (section 25.3), with the risk that deleted work which was
  never committed may not come back: "in Agent and
  Auto, Codex edits inside the chat's workspace without asking, deletions
  included. In Ask, one yes covers the whole edit. OK? I'd say yes."
- **The reply**: "Yes to both". The second message had three
  numbered questions, of which this was the first, and the reply does not say
  which two it means. It was read as yes to the two effects, and the owner was
  told so at once: "That settles the Codex edit rules, and I've asked the builder
  to record your yes to both", with the other two questions as still open.

So revision 32 is accepted, with both effects.

**What the exchange did not cover.** The question had no link to this text. It
said "the workspace", which this text has as the session's write roots. It gave
none of the other details, such as what the manifest and the adapter say. They
are part of the accepted text, and they are this note's wording, not a decision
the owner was asked for.

## 27. Revision 34: keys of a company's gateway

Proposed on 2027-01-01, on revision 25, and
accepted on 2027-01-02 (decision V34; section 27.8). It now has the text of revisions
31 and 32, which were accepted before it.
Section 26 is kept for revision 33.

### 27.1 The question for the owner

**Answered on 2027-01-01** (decision V34): (b). The question was put with (a)
recommended, and said of (b) that it needs more work in the application. The
table is as it was written before the answer, but for the name of the gateway.

| # | Question | Options | Recommendation |
|---|---|---|---|
| Y1 | **Where do you first add a company gateway's key?** You said that keys should be addable anywhere (V22). This one needs the gateway's address as well | (a) At the Mac, once, with one command that takes the address and the key. After that you can replace or remove the key from any device; (b) from any device too, with a field for the address | **(a)**, for now. It needs no change to the application, so it can be ready sooner. (b) can be added later without changing anything here. |

### 27.2 What stood in the way

- The relay refuses a value that starts with `sk-` and not with `sk-ant-` for
  both Anthropic kinds (`credential_kind_mismatch`), so that a key of OpenAI's
  is never sent to Anthropic. Some gateways give keys of that form.
- `anthropic-oauth` is sent as a bearer token but adds a beta flag that is for
  a Claude subscription. So no kind fits a gateway that takes a bearer token.
- An account can have an address of its own, in the installation's
  configuration [src, `feat/account-addresses`, not merged]. But it is apart
  from the key. If the entry is missing or removed, the account goes to the
  harness's address, which is normally Anthropic's. A company's key would then
  go to Anthropic. The kernel does not see that configuration, so it could not
  refuse. And a device cannot write it.

### 27.3 What revision 34 changes

| Where | Change |
|---|---|
| Section 3.12 | The accounts read gives the address of an account of the two kinds |
| Section 3.13 | `ENROL-address` |
| Section 4.3 | The two kinds; the rule; the address in `account.status`, `credential.issue` and `account.add_key`; what `ENROL-key`, `ENROL-change`, `ENROL-notice` and `ENROL-unreadable` say of the two kinds; what stays at the Mac; the relay's own check |
| Section 4.6 | Suite 2's new rows |
| Section 8 | Decision V34 |
| Section 9 | What is not verified |

**Replacing and removing** work for the two gateway kinds too, as for the two
API key kinds. The two calls keep their members and their answers, and neither
takes an address. `kind_not_changeable` is now for an account of any other kind.

**What stays as it was.** Every state, row, command, event and limit; the list
of refusal codes; the three model kinds that are built, and what each refuses;
and the address of an account of those kinds.

**A new manifest.** The manifest lists the kinds a session may be opened with,
each with its models (section 4.6). So an installation that is to use a gateway
kind has another manifest, and the suites have to pass on it. Each kind has its
own list there, so a gateway's models can have names of their own. As built
it is one model for every kind; revision 28 is about a list for each.

**Old and new together.** A kernel from before this revision refuses the call
`invalid`, because it knows neither the kind nor the member, and nothing is
saved. The application offers a gateway kind only when the manifests read has an
admitted manifest that lists it, so an older kernel is not asked. An older
application does not show the address, and can add no such key.

**After a rollback**, a version from before this revision does not know the kind
and reads the file as `unknown`, `newer`, once it has revision 27. It starts
nothing and removes nothing from a device. A version from before revision 27
says that it cannot read the file. None of them sends the key anywhere.

### 27.4 What was considered and not taken

| Choice | Why not |
|---|---|
| Allow `sk-` for `anthropic-api-key` when the account has an address of its own | The refusal then depends on a setting that is kept elsewhere and can be removed later. The key would stay and go to Anthropic. |
| Keep the address in the configuration, and refuse the launch without it | It works, but there are two places to keep in step. The address can be changed without the key, and one wrong line sends the key somewhere else. |
| One kind, with the header as a setting | How a credential is sent would no longer follow from its kind alone, and the enrolment frame would have a new member. Two kinds need neither. |
| Let the owner change the address | The key would then go to a place it was not given for. |
| A list of allowed addresses, kept at the Mac | The first key would need the Mac again, which is what Y1 decided against. |
| Put the address right without a word, such as a capital letter or a `/` at the end, in the kernel | What is saved would not be what the owner was shown. The application does it before it shows it. |
| Try the address when the key is added | Nothing is sent when any key is added (`ENROL-key`). An answer would show that a server is there, and not that it is the right one. |
| A file of certificate authorities, given at the Mac | An earlier form of this text had it, for a gateway with a certificate of its company's own. Nothing needs it so far. It can be added later, at the Mac only: from a device it would let that device make the Mac trust a new authority. |
| Stop the chats of a label that comes back with another address | The owner has decided that a chat uses what is under its label from its next start, with a line in the chat (V26, L2). |
| The same for a gateway that speaks OpenAI's API | Nobody has asked for it. `openai-api-key` takes the value, and can have an address in the configuration. But if that entry is removed, the key goes to OpenAI. A kind of this sort would close that, and it can be added in the same way. |

### 27.5 What each builder changes

| Builder | Change |
|---|---|
| **Kernel: relay** | The two kinds: their spelling, header, refused prefixes, and the prefix its quote check leaves out (`sk-`); that it does not start with one of them and a provider's own host; the address rule in one place, which the custodian uses too: what `BaseUrl` checks today, and besides it no IP address, no last part that can be read as one, no host without a dot, no `localhost`, and only the one form. `BaseUrl` already refuses a dot at the end and a host of digits and dots that is no IP address [src, mitzo-core `crates/relay/src/provider.rs` at `30230a2`]; it does not refuse a last part such as `0x1` |
| **Kernel: custodian and daemon** | The address in the account's file; the checks before a write, from a client and at the Mac; the Mac's command, with the address and the confirmation; the address with the issued credential, and the relay started with it; the refusal when the configuration has one for that label; the two kinds in the manifest, when the installation says so; replacing and removing for the two kinds |
| **Kernel: core** | The address in an account's status and in the accounts read. To the rest of it a kind is a name |
| **Client schema** | `account.add_key`: the two kinds, `address`, when it is required, and `address` among the members a refusal names. The accounts read: `address`. Its paths are protected, so it is a pull request of its own that waits for the owner |
| **Mitzo's gateway** (`apps/gateway`) | `address` passed on with the key, once, and never written to a log; `address` with the label and the kind in its record of tries and in what the other devices are told. The push does not have it |
| **The application** | In "Add a key": the two kinds, when an admitted manifest lists them; a field for the address; the step that shows it in its one form and asks; each refusal at its field. In the accounts: the address of such an account, and Replace and Remove for the two kinds. In the notice and in the chat's line: the address. mitzo-core `docs/app.md` section 4.9 and `docs/harnesses.md` section 5.8 brought to this text |
| Admission suites | Suite 2's new rows, in a pull request of their own if they touch the protected paths |
| The Judge | Nothing: its reference model has no address in it |

**The order.** The relay and the custodian first, then the schema with the
kernel's side of it, then Mitzo's gateway and the application. Once the first
part is merged and the manifest admitted, a key can be added at the Mac.

**Tests**, with stubs and no real gateway: each row of the table of refused
addresses, in the application, in the call and at the Mac; that the address
saved is the one on the confirmation step, character for character; that nothing
is sent before the owner confirms; a label removed and added with another
address; and that the key is in no log, record or error text, as for any key.

### 27.8 What the owner said, and the acceptance

- **The owner was asked on 2027-01-02** in the message of section 21.9. Of this
  revision:
  - "You add the key and the gateway's address together, from any device. The key
    only ever goes to that address."
  - "**Catch:** the address can't be edited afterwards, so check it on the
    confirmation screen. To fix a mistake, you remove the account and add it
    again."

  It also said that the text covers both likely ways in which a gateway takes a
  key.
- **The reply**, of this one: "Yep. That’s fine."

So revision 34 is accepted, with the answer to Y1.

**What the exchange did not cover.** The question did not say which addresses are
refused, nor that the two kinds are for a gateway that speaks Anthropic's API
only. Both are in the text that it linked to. The details are part of the
accepted text, and they are this note's wording, not a decision the owner was
asked for.

**Revision 33 was in the same question and is not part of this text.** It is
about a tool that asks until the owner allows it in a chat, and its text gave one
permission for all of Google Workspace. The owner asked for reading and writing
to be apart for each service, so it is written again.
