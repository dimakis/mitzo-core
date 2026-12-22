# Harnesses and accounts

**Status: proposal, partly built.** This is a design for review. It says
how a second agent harness (Codex CLI) and every account kind fit the
kernel in one shape, before the adapters are built, so that nothing is
written twice. Section 9 lists what the owner is asked to decide. Section
8 lists what the kernel design note needs changed.

**What exists.** Every status in this document is as of the main branch
at the merge of this document's first version (pull request 42,
`620e8f85`), which is the main branch after pull request 37. By then four pieces of the
shared ground had merged: the seam crate `mitzo-harness` with its types,
traits, capabilities, launch plan and input frame (pull request 39); the
codec helpers `mitzo-protocol-support` (pull request 40); the kernel's
first slice (pull request 43); and the relay's ask-and-report channel and
provider seam, with the renames this document asked for (pull requests 33
and 37). Not built: the stdio driver's move into the seam crate, either
adapter's mapping onto the seam, anything for Codex beyond its codec
(in review, pull request 51), the Responses provider, and the credential
record and custody. The tables in sections 3.1, 3.4 and 7 say which is
which.

The kernel design note at revision 19 says version 1 is "Claude Code only"
and defers Codex. The owner has since asked for the Codex integration to
start, and for each account type to be covered: an API key and a personal
subscription, for both Anthropic and OpenAI. The note already left two seams
for this: the launch manifest names its harness as `harness {kind, version,
digest}`, and the turn rows are written on adapter events, not on Claude
Code's messages. This document fills in those seams.

## 1. Summary

| Question | Answer |
|---|---|
| Where is the seam between the kernel and a harness? | One neutral set of events and commands, in a new shared crate `mitzo-harness`. The kernel's ports use it, each adapter maps its harness onto it, and the admission suites drive it. It is the kernel's existing `HarnessEvent` and `HarnessAction` (pull request 38), moved and completed. Section 3. |
| What is shared and what is per harness? | Shared: the neutral types, the stdio driver, the process and containment end, codec helpers, the relay, the stub model, the admission suites. Per harness: a codec crate, a protocol state machine, a launch plan and a descriptor. Section 3.4. |
| How is Codex driven? | `codex app-server` over stdio. `codex exec --json` cannot carry the gate. Section 4.1. |
| Can a Codex tool call be stopped before its effect? | Yes, by its approval requests, under one approval policy only (`untrusted`): every command, a directory listing included, and every patch asked first, observed against a stub. Still to be shown under the profile. Section 4.3. |
| What does Codex do differently that the kernel must know? | An interrupt does not stop a command that is already running, and a steer that loses the race with the end of its turn is refused after the turn's result. Sections 4.5 and 8. |
| Codex's sandbox or the kernel's? | The kernel's only. Codex's own sandbox cannot nest inside it, observed. Section 4.7. |
| How many credential kinds? | Four to build (`anthropic-api-key`, `anthropic-oauth`, `openai-api-key`, `chatgpt-oauth`), one named and deferred (Google Vertex). One record shape, one rule for expiry, one set of failure modes. Section 5. |
| What does the harness see? | A loopback address and a stand-in value, whatever the account kind. It cannot tell which account pays. One route for one kind lets it learn that a provider's login is in use, and nothing more. Section 5.5. |
| What does Codex cost the version 1 release gate? | Nothing. The gate stays Claude Code only. Codex is a second manifest, admitted when its own suites pass. Section 6. |
| Are the admission suites themselves protected from the code they gate? | By code-owner review: the owner chose option A (kernel-v1 r20, decision D11), and `.github/CODEOWNERS` lists the suites' paths (pull request 52). Option B, the gate running the suites at the pinned judging revision against a protected list of checks, is a later slice (section 6). |
| Can a session weaken its own gate? | On Codex, yes, unless it is prevented: files an agent writes into its own Codex home are read and acted on at the next launch, and one of them lets commands skip the approval request. The home is therefore prepared by the kernel before every launch and its decision-bearing paths are write-protected. Claude Code does not have the gap today. Sections 3.5, 4.2, 4.6 and 4.8. |

Three findings change other people's work, and each has been agreed with
the worker concerned:

1. **Codex speaks the OpenAI Responses API, not Chat Completions.** The
   relay's second provider (pull request 37) is Chat Completions, for
   another purpose. Codex needs a third. The relay's provider is therefore
   named for its wire API, and its credential kinds for the account.
2. **A neutral harness vocabulary was about to exist three times**: in the
   kernel's ports, in the admission suites, and here. It will exist once.
3. **`session-harness` hard-codes Claude Code's environment variable
   names** for the relay address and stand-in. That becomes the launch
   plan's job.

## 2. Terms and evidence

### 2.1 Terms

- **Harness.** The program that runs the agent: Claude Code, Codex CLI. The
  design note's word.
- **Harness kind.** `claude-code` or `codex`. With a version and a binary
  digest it is the manifest's harness triple.
- **Codec.** A crate that parses and writes one harness's protocol lines and
  decides nothing: `mitzo-claude-protocol`, and `mitzo-codex-protocol` to
  come.
- **Adapter.** What drives one harness process and reports what happened. It
  sits below the transition table: it executes commands and reports facts.
- **Provider.** In the relay crate: the model API a relay speaks, which fixes
  its routes and body rules. Not a company. Section 5.2.
- **Request profile.** In the relay crate: a named widening of the default
  request policy, recorded from what one harness version really sends
  (`claude-code-2.1.322`).
- **Credential kind.** The account a credential belongs to, declared when it
  is enrolled. With the route, it fixes how the relay presents the
  credential; nothing else does.
- **Stand-in.** The per-session random value the harness is given in place
  of a credential. Only its own relay accepts it.
- **`session-harness`.** A crate name that predates this document. It is a
  test rig: it runs one program as a contained session behind a relay and a
  stub model. It is not a harness in the sense above, and it is not the
  adapter seam. The name stays; this note is here so nobody takes it for
  one.

### 2.2 Evidence labels

Every claim about Codex carries one of these. Nothing here comes from a
model call.

| Label | Meaning |
|---|---|
| [src] | Code in this repository, at the pull request or commit named |
| [help] | `codex --help` output, Codex CLI 0.171.0, read on macOS |
| [schema] | The protocol schema that `codex app-server generate-json-schema` writes, 0.171.0, generated locally with an empty Codex home. It lists 110 client requests, 10 server requests and 87 server notifications. With `--experimental` it lists more client requests. |
| [capture] | Observed by the Codex capture work against a loopback stub of the Responses API, with a fresh Codex home and a stand-in key. Reported to this design. The fixtures and their index are in the codec's pull request (51, open); this document's author has not read them. |
| [capture, Claude] | Observed by the admission suites' builder on Claude Code 2.1.322 against a loopback stub, with no sandbox profile yet. Reported to this design in the same way. |
| [NV] | Not verified. Section 4.10 names the experiment that would settle it. |

The label says where a claim comes from, not that it is settled: [help] and
[schema] say what the interface offers, and only a [capture] says what the
program does.

## 3. The adapter seam

### 3.1 What exists

| Code | Where | What it is | Neutral or Claude-specific |
|---|---|---|---|
| `HarnessEvent`, `HarnessAction`, `Transport`, `Backend` | `crates/kernel/src/ports.rs`; these two enums are in pull request 38, which is open [src] | The kernel's ports. `HarnessEvent` is what an adapter reports (hook request, permission request, in-band call, tool result, withdrawal, turn result, exit, invalid message). `HarnessAction` is what the kernel sends (answer, in-band result, prompt, interrupt). | Neutral already, but it lives inside the kernel crate, so an adapter cannot name it without depending on the kernel. It has no steer and no input-lifecycle events yet. |
| The fake backend and transport | `crates/kernel/src/fake.rs`, on the main branch (pull request 43), extended in pull request 38 [src] | Test doubles for the ports | Neutral |
| `Protocol` (`prepare`, `commit`, `on_output`) | `crates/claude-adapter/src/protocol.rs`, pull request 19 [src] | Claude Code's protocol state with no I/O. A command is checked, written, then recorded. | The two-step shape is neutral. The state is Claude-specific. |
| `Adapter`, `Config` | `crates/claude-adapter/src/adapter.rs` [src] | The protocol state over real pipes: a bounded reader thread, a writer with a deadline, an exit poll, events produced only in `next_event(limit)` | Neutral in everything but the types it names |
| `Line`, reader and writer | `crates/claude-adapter/src/wire.rs` [src] | A line can only be made from a typed message that decodes back to itself, so no caller text reaches the pipe | Neutral, given a codec |
| `Process`, `Transport::harness`, `Transport::spawn`, `Containment`, `Stopped` | `crates/claude-adapter/src/process.rs` [src] | One supervised process, contained by the session harness or a plain child; the containment end reports quiesced, quiesced but not recorded, unavailable, or not contained | Neutral |
| `Event`, `Command` | `crates/claude-adapter/src/events.rs`, `protocol.rs` [src] | 27 event kinds and 9 command kinds, typed with Claude Code's own messages | Claude-specific. Nothing maps them onto the kernel's ports yet. |
| `claude_argv` | `crates/claude-adapter/src/args.rs` [src] | Only the protocol's own flags | Claude-specific |
| The codec, its fixtures, `open_enum!`, the tagged-union helpers, `DecodeError`, the fixture loader and redactor | `crates/claude-protocol` [src] | Strict where the protocol is fixed, tolerant where it is extensible; nothing dropped | The messages are Claude-specific. The helpers are not. |
| `start_session`, `Plumbing`, the stub model | `crates/session-harness` [src] | Stub provider, relay, gated launch, always-quiesced end | Neutral, except `RESERVED_ENV` and `client_env`, which name `ANTHROPIC_BASE_URL` and `ANTHROPIC_API_KEY` |
| The relay, its `Provider`, `Profile`, `CredentialKind` | `crates/relay`, on the main branch (pull requests 33 and 37) [src] | Section 5 | Neutral by design; the renames of section 5.6 are made |

So the seam is not invented here. It is the kernel's two enums, the
adapter's two-step protocol and its driver. What is missing is a place for
them that neither the kernel nor one harness owns, and the mapping between
the two.

### 3.2 The layers

```
  kernel (transition table, send gate)          admission suites
        |  Command            ^  Event                 |
        v                     |                        v
  ---------------- mitzo-harness: the seam ----------------   shared
   HarnessAdapter, HarnessLauncher, Command, Event,
   HarnessDescriptor, LaunchPlan, and the stdio driver
  ---------------------------------------------------------
        |                                   |
  claude-adapter                      codex-adapter            per harness
   protocol state + seam mapping       protocol state + seam mapping
   + launch plan                       + launch plan
        |                                   |
  claude-protocol                     codex-protocol           per harness
   (codec, fixtures)                   (codec, fixtures)
        \___________ protocol-support ___________/             shared
```

A dependency points downwards only. `mitzo-harness` depends on neither the
kernel nor a codec. The kernel depends on `mitzo-harness` for the types and
on no adapter.

**The judge does not use this crate.** Everything under `crates/` is
candidate code, and the judge is its own workspace that never builds
candidate code into itself. If the judge read its verdicts through a
crate that a kernel pull request can edit, that pull request could change
what the judge sees. Where the judge needs the neutral vocabulary, it
keeps its own statement of it under the protected paths: the wire form of
the events and commands, as a schema in `schemas/`. A test in
`mitzo-harness` checks the crate against that schema, so the two cannot
drift without a failure. Adding the schema is a change to a protected
path, so it is its own pull request and waits for the owner's approval.

### 3.3 What every adapter provides

Two traits and one static table. Names are final unless the first
implementation shows one to be awkward; then this document changes, and the
implementation does not work around it.

**`HarnessLauncher`**: launch from the manifest.

| Method | What it does |
|---|---|
| `identity()` | The manifest's harness triple: kind, version, binary digest |
| `descriptor()` | The static table below |
| `plan(&LaunchInputs) -> LaunchPlan` | From the manifest's inputs (session directories, relay port, stand-in, login mode, model list, tool table, session instructions) to exactly what is run: arguments, an environment built from nothing, the files to write into the session's private configuration directory, and the tool table. The table has one row for each native name, each naming its function, so a function may have several rows: Claude Code's sub-agent tool has one name in its init message and another in the model's tool list [capture, Claude]. A plan is data. Nothing is launched here; the backend launches it. |
| `resume_plan(&LaunchInputs, &SavedState) -> LaunchPlan` | The same, for a new instance of a session that has saved state |
| `open(&LaunchPlan, Transport, Limits) -> Box<dyn HarnessAdapter>` | Takes the pipes of a launched instance. It needs the plan: Claude Code's adapter registers its pre-tool hook and answers the in-band tool list from it, and Codex's declares its dynamic tools from it. |

Neither `LaunchInputs` nor `LaunchPlan` ever carries a credential kind,
a credential, or anything that identifies an account. A harness is given
the relay's address and a stand-in, and must not be able to tell which
account pays (section 5.5).

What the inputs do carry is a **login mode**, which says how the
stand-in is handed to the harness and nothing about whose account is
behind the relay. It has two values. `key`: the stand-in is given as an
API key, which is the mode of every route this document prefers and the
only one built first. `provider-login`: the stand-in is given through the
harness's own login interface, which one route needs (route C of section
5.3, for a ChatGPT subscription on Codex). The mode is chosen by the
kernel from the manifest and the account's kind, so the mapping from kind
to mode lives in one place and no adapter sees a kind. A harness launched
in `provider-login` mode can tell that a login of that provider's is in
use, and that is the whole of what it learns; section 5.5 states the
same narrowing. A manifest lists the login modes it has been admitted
with, and a launch in a mode it does not list is refused.

**`HarnessAdapter`**: one live instance.

| Method | What it does |
|---|---|
| `send(Command) -> Result<(), SendError>` | Checks the command against the protocol state, writes one whole line within the write deadline, then records it. A command whose write failed is not recorded. A write whose delivery is uncertain is a violation. |
| `next_event(limit) -> Option<Event>` | The next fact, waiting at most `limit` |
| `close_input()` | Closes the harness's input |
| `saved_state() -> Option<SavedState>` | What a later instance needs in order to resume this one natively, once the harness has said it: Claude Code's session ID from its init message, Codex's thread ID. It is the input to `resume_plan`. |
| `announced() -> Option<Announced>` | What the harness most recently said it loaded: its tools, servers, plugins, commands, its permission mode, and the name of where its key came from. Evidence only: the suites read it, and no row decides from it (rule 10 of section 3.5). It never holds a value from the environment, the stand-in least of all. Claude Code announces at the start of every turn, so it can change between turns. Not on the main branch yet: it is added in pull requests 49 and 54, which are in review. |
| `stop() -> Stopped` | Consumes the adapter, ends the process through containment and says what containment showed |

An instance is driven on one thread. Neither an adapter nor its process
may be sent to another: the contained session it wraps cannot be. Callers
that run several instances give each its own thread.

A turn is named by the identifier of the input that started it, which is
the design note's own rule. So a steer and an interrupt name their turn by
that input's identifier, and the adapter never shows the kernel a turn
identifier of the harness's own.

**Commands** (kernel to adapter). These are the kernel's `HarnessAction`
plus the steer.

| Command | Row in the design note | Claude Code 2.1.322 [src] | Codex 0.171.0 |
|---|---|---|---|
| `Prompt { input, parts }` | T1 | A `user` message carrying the kernel's identifier as `uuid`, one content block for each part | `turn/start` with `clientUserMessageId`, one input item for each part [schema]. The adapter learns Codex's own turn ID from the response to that request and keeps the pairing. |
| `Steer { input, turn, parts }` | T9 | A `user` message while a turn runs | `turn/steer` with `expectedTurnId` and `clientUserMessageId` [capture] |
| `Interrupt { turn }` | T4 | `interrupt` control request | `turn/interrupt` [schema] |
| `Answer { tool_call, route, allow, reason }` | 2 to 10 | The answer to `hook_callback` or `can_use_tool` | The response to an approval request: `accept` or `decline` only (section 4.3) |
| `InBandResult { call, ok, content, truncated }` | 12 | The answer to an `mcp_message` control request | The response to `item/tool/call` [schema] |
| `InBandUnknown { call }`, `InBandNotRun { call, reason }` | 13; 2 to 10 and 29 | An error answer on the same request | An unsuccessful response on the same request |

An input is one or more **parts**, each with its origin and its text. The
design note shows every input's origin to the harness in a fixed frame
that content cannot imitate, and its next revision lets one input carry
two such parts (a seed from one supplier and a prompt from another). The
frame is the kernel's, and is rendered by one function in `mitzo-harness`
so that it reads the same in every harness; an adapter writes the framed
parts in order as one input and adds nothing between them.

"Cannot imitate" has to hold against a near miss, not only an exact
copy, because the reader is a model: a closing tag in another case, with
a space or a line break inside it, or with a look-alike bracket, still
reads as the end of a part. So the frame must not rest on recognising
copies of itself. The design note's revision 20 settles how, and it uses
two protections together:

- **A value the content's author could not have known.** One 128-bit
  random value delimits every frame of an input. The kernel draws it when
  the input's last part is admitted, so a seed that was written earlier is
  framed under that value and never under an identifier of its own, which
  could have been read before the prompt was written. The kernel checks
  the value against every part and draws again if it occurs in one, and
  records it with the admitted input, so a replay renders the same bytes.
- **Near misses neutralised.** Underneath, every place in a part that
  reads as the start of a frame tag is encoded, whatever its case, its
  spacing or its look-alike brackets.

There is one grammar and one decoder, shared by the kernel, the adapters
and the tests, and the property is counted by that decoder: for any text
at all, the rendered input has exactly as many frames as it has parts. It
is a property of form. It promises nothing about what a model can be
persuaded of. The renderer, the decoder and the collision check are in
`mitzo-harness` (`frame`), and the kernel uses that collision check and
no second one, so the value it records can always be rendered. The
frame's exact text is part of what the judge checks, so it belongs with
the protected schema of section 3.2.

There is deliberately no command to change the harness's permission mode,
model, sandbox or approval policy. The manifest fixes them at launch and
the kernel's own mode is policy, decided at the gate. Codex accepts
overrides of all four on every `turn/start` [schema]; the Codex adapter
never sends those fields.

**Events** (adapter to kernel). These are the kernel's `HarnessEvent`, with
the hook and permission requests merged into one event with a route, plus
the input-lifecycle events that section 3.5 of the design note already
requires. Two conditions from the kernel's builder hold. The three kinds
of report stay distinct (`hook`, `permission`, and the in-band call):
the design note accepts one report of each kind for a proposal key and
denies a second of the same kind, so the kernel keys on the kind. And the
kernel decides nothing from `uncertain`: it carries the flag into its
record, and its rows read a result's error flag only.

| Event | Meaning | Claude Code 2.1.322 [src] | Codex 0.171.0 |
|---|---|---|---|
| `Gate { route, tool_call, tool, args }` | The harness asks whether a native tool call may run. `route` is `hook` or `permission`. | `hook_callback` (pre-tool), `can_use_tool`. For shell, an allow to the hook was followed by a permission request for the same tool call in a run without the sandbox profile, and by none in a run under it [capture, Claude]. So whether one call is reported twice depends on the environment and not only on the version, and the kernel has to accept both: the second report, when it comes, is the design note's row 1b. | `item/commandExecution/requestApproval`, `item/fileChange/requestApproval` [capture]; route `permission`. Codex has no `hook` route: its hooks fail open (section 4.3). |
| `InBand { call, tool, args }` | A Mitzo tool was called on the harness's own channel | An `mcp_message` control request carrying the tool call. The pre-tool hook for the same call arrives first, and the call carries the harness's tool-use ID, which ties the two [capture, Claude]. | `item/tool/call` [schema] |
| `ToolResult { tool_call, is_error, uncertain, content }` | A native tool's result. `uncertain` says the harness itself reported that the call may have run in part. | `tool_result` block; the "may have run in part or in full" text | `item/completed` for a `commandExecution` or `fileChange` item, with its status [schema, capture] |
| `Withdraw { tool_call }` | The harness withdrew a request or cancelled an in-band call | `control_cancel_request` | `serverRequest/resolved` for a request the adapter has not answered [schema]. After an interrupt a pending approval has no effect and a late answer is ignored [capture]; whether the notification is sent then is [NV]. |
| `Input { input, state }` | What became of an input: `queued`, `started`, `completed`, `cancelled`, or **`refused`** | `command_lifecycle` | `queued`: the answer that accepts a `turn/steer`, which names the running turn. `refused`: its error answer, for a stale turn or no active turn. The identifier comes back as the client ID of the user-message item [capture]. `started`, `completed` and `cancelled`: [NV]. |
| `Ready` | The launch handshake is complete, and the instance can take a prompt. A step of the handshake that fails is a failed launch, never a ready instance. | The answer to `initialize` | The answer to `initialize` and then the answer to `thread/start` or `thread/resume` [schema, capture] |
| `TurnAnnounced` | The harness began a turn | `system/init` | `turn/started` [schema, capture] |
| `TurnResult { input, is_error }` | A turn ended, naming the input it belongs to. `input` is absent when the harness did not say, which the kernel treats as a result that matches no turn (row T10a). | `result`, read by its error flag, never its subtype | `turn/completed`; `is_error` is "status is not `completed`" [schema, capture]. The input is always known, from the pairing made at `turn/start`. |
| `InterruptLeftQueued { inputs }` | An interrupt left inputs queued | `still_queued` on the interrupt's answer | Not sent. The answer to `turn/interrupt` is empty [schema]. |
| `Content { .. }` | Display-only content. Never a trigger for a row. | assistant messages, stream events | `item/agentMessage/delta` and other item notifications |
| `Usage { input, .. }`, `Compacted` | Display-only: what the harness says it used, and that it compacted its context. The harness's own account of itself; the relay's count is the one that is enforced. | The result's usage; the compaction notice | `thread/tokenUsage/updated`, `thread/compacted` [schema] |
| `Exited` | The instance exited, or its channel closed or failed | | |
| `Invalid { detail }` | A message outside the protocol (section 3.7 of the design note) | An unknown message, or one that does not decode | The same; see rule 5 below |

`refused` is new. The design note's steer rule ends the instance when a
steer is left over that was never reported queued, because nothing shows
that it will not run later. Codex gives that evidence: a steer whose turn
has ended is refused by precondition and never enters a queue. Without a
`refused` state, every Codex steer that loses the race with the end of its
turn would end the instance. Section 8 asks for the row.

The order matters, and the likely order is the awkward one. When a steer
loses that race, the turn's result is already on its way, so the kernel
sees the result first, with the steer written and no report of it, and the
refusal a moment later. A row that acts only on a refusal seen before the
result would then miss the common case. What Codex offers that Claude Code
does not is that a steer is a request, and every request gets exactly one
answer. So for a harness that answers every steer, a written steer with
no report at its turn's end can be held **pending its answer**, up to the
steer deadline the design note already has, with no turn admitted
meanwhile: refused, it is discarded and the session goes on; accepted, or
no answer in time, the instance ends as today. The captures bear this
out: in 40 tries at the end of a turn, every refusal arrived after the
turn's result and every acceptance before it (section 4.5). Until the
steering rows of suite 4 pass, a Codex manifest declares steering off, so
nothing can reach this.

**The descriptor** is static data for a harness kind. It holds what other
components need to know without running anything.

| Field | Used by | `claude-code` | `codex` |
|---|---|---|---|
| `model_api` | The manifest check, the stub model | `anthropic-messages` | `openai-responses` |
| `capabilities` | Admission (section 6); the application's client (section 5.7) | The closed list below | The closed list below |
| `private_state` | Sibling probes (suite 7) | configuration, caches and saved state, as paths under the session's home | The Codex home directory, which the plan places under the session's home |
| `account_credentials`, `keychain_services` | Sibling probes | The account's own credential files and Keychain items | The same for Codex; names from captures |
| `hostile_fixtures` | Hostile surroundings (suite 6) | plugin, settings file, hook, MCP configuration, credential helper | configuration file, hook, MCP configuration, instruction files in ancestor directories, plugins, saved login |

**The capabilities are one closed list, defined here and nowhere else.**
A manifest states each one on or off. A session carries its manifest's
values, the kernel refuses a command that needs one that is off, and a
client disables the control. Other sections name capabilities from this
list and add none.

| Capability | On means | `claude-code` 2.1.322 can | `codex` 0.171.0 can |
|---|---|---|---|
| `steer` | A running turn can be given a further input | Yes [src] | Yes [capture] |
| `steer_answered` | Every steer gets exactly one answer, accepted or refused | No | Yes [capture] |
| `native_resume` | A new instance can resume the harness's own saved state | Yes; not yet run on 2.1.322 | Yes [capture] |
| `resume_across_accounts` | Native resume still works after the session's account has changed | [NV] | [NV] |
| `sub_agents` | The harness can start sub-agents, whose tool calls are operations of the session | Yes | [NV] |
| `in_band_tools` | Mitzo's tools are called on the harness's own channel | Yes [capture, Claude] | Yes [capture] |
| `interrupt_stops_tools` | An interrupt ends a tool that is already running | Shown without the sandbox profile: an interrupted command's later marker never appears [capture, Claude]. Not yet shown under the profile, so the descriptor says no until it is, which is the safe value. | No [capture] |
| `gate_hook` | Tool calls are reported by a pre-tool hook that fails closed | Yes | No: its hooks fail open [capture] |
| `gate_permission` | Tool calls are reported by a permission or approval request | Yes | Yes [capture] |
| `reports_usage` | The harness reports what it used | Yes | Yes [schema] |
| `reports_compaction` | The harness reports that it compacted its context | Yes | Yes [schema] |

The last two columns say what the harness can do. What a manifest claims
may be narrower, and is what the suites check (section 6). A manifest
must claim at least one gate route.

### 3.4 Shared and per-harness code

| Crate | State | Shared or per harness | Holds |
|---|---|---|---|
| `mitzo-harness` (`crates/harness`) | On the main branch (pull request 39): the types, traits, capabilities, launch plan and input frame. The stdio driver has not moved in yet (slice S3). | Shared | The seam of section 3.3; `HarnessKind`, `HarnessIdentity`, `ModelApi`, `ToolFunction`; and, moved from pull request 19, the stdio driver: `Line`, the bounded reader and writer, `Process`, `Transport`, `Containment`, `Stopped`, generic over a `Protocol` trait with `prepare`, `commit` and `on_output` |
| `mitzo-protocol-support` (`crates/protocol-support`) | On the main branch (pull request 40); `claude-protocol` is built on it | Shared | `open_enum!`, the tagged-union helpers, the one `DecodeError` both codecs return, line preparation in both directions; behind a `fixtures` feature, the fixture loader, the capture redactor and the property-test generator. Serde only. |
| `mitzo-claude-protocol` | Exists | Per harness | Claude Code's messages and fixtures |
| `mitzo-claude-adapter` | In review (pull request 19), without the `seam` module, which is slice S4 | Per harness | Claude Code's protocol state, its typed events, a `seam` module that maps them onto the neutral set, and its launch plan (the flags of section 4.1 of the design note) |
| `mitzo-codex-protocol` (`crates/codex-protocol`) | In review (pull request 51) | Per harness | The app-server messages, pinned to 0.171.0, with fixtures |
| `mitzo-codex-adapter` (`crates/codex-adapter`) | Not built (slice C3) | Per harness | Codex's protocol state, seam mapping and launch plan, and a scripted stand-in binary for tests |
| `mitzo-kernel` | First slice on the main branch (pull request 43); the gate and operation rows are in pull request 38 | Shared | Not yet (slice S5): re-exports the neutral types from `mitzo-harness` in place of its own `HarnessEvent` and `HarnessAction` |
| `mitzo-session-harness` | Exists | Shared | Unchanged in purpose. Takes the relay address and stand-in delivery from the launch plan; its stub model answers in the dialect of a `ModelApi`. |
| `mitzo-relay`, `mitzo-relay-control` | On the main branch, with the ask-and-report channel and the provider seam (pull requests 33 and 37) | Shared | One relay for every harness and account kind (section 5) |
| `mitzo-admission` (`crates/admission`) | In review (pull requests 48, 49 and 54), by the suites' builders | Shared | The suites, written once (section 6). A protected path: code-owner review, never changed as a side effect of kernel work (option A, section 6, "Where the suites sit"). |

What may never be copied between the two harnesses: the driver, the line
safety rule, the decode error, the containment end, the stub model, a
suite. If the second adapter needs one of these changed, the shared crate
changes.

What stays per harness, and why it must: the codec (the messages differ),
the protocol state (Claude Code has control requests in both directions and
one user-message stream; Codex has JSON-RPC requests, threads and items),
the mapping of facts (which message means "the tool may have run"), and the
launch plan (flags, configuration and features differ entirely).

### 3.5 Rules every adapter obeys

1. **It reports facts and decides nothing.** Whether a tool may run, what an
   interrupt means for the session, and what to do after an exit or a
   violation are the kernel's decisions.
2. **Identifiers are the kernel's.** Every input carries the kernel's
   identifier, and the adapter reports by it. Where the harness has
   identifiers of its own (Codex's thread and turn IDs), the adapter holds
   the pairing and never shows the kernel an identifier it must interpret.
   A pairing is made from a request and its own response, never from the
   order of messages.
3. **Only whole, typed lines reach the pipe**, each decoded back to the
   message it was made from before it is written.
4. **Every wait has a limit and every buffer a size.** A full queue stops
   the reader, so the harness waits and memory does not grow.
5. **Unknown means outside the pinned protocol, and it is a violation.**
   The design note stops a session on an unknown harness message. Claude
   Code has few message types and the codec types each one. Codex has 87
   notification methods [schema]; typing them all is waste, and treating
   an untyped one as unknown would stop sessions on harmless progress
   messages. So a codec holds the **closed list of every method name in
   the pinned schema**, generated from the schema and committed with the
   fixtures. A method on the list that the adapter does not act on is
   display-only. A method not on the list is a violation.
6. **An instance is identified by the pipes the kernel created.** An adapter
   never connects to a harness it did not launch. Codex can run a shared
   background server and reach it over a socket [help]; the adapter never
   does, and the launch plan turns that off.
7. **The adapter starts no turn.** A turn the harness begins unasked is
   reported, and the kernel treats it as the design note says. The launch
   plan removes every harness feature that could start one (section 4.8).
8. **A harness request that the manifest does not provide for is refused
   with a typed answer, or is a violation.** Never left unanswered.
9. **Nothing the gate depends on is read from anything the session can
   write.** A harness keeps saved state and configuration in the
   session's own directory, and the agent can edit both. So an adapter
   sends every gate setting on every start and on every resume, from the
   launch plan. `SavedState` names what to resume and never how. The
   adapter also compares the settings it sent with what the harness's
   reply to that same start or resume request reports. This is part of
   the launch handshake, which is the adapter's to complete: if the reply
   reports a different setting, the handshake has not completed, so the
   adapter does not report `Ready` and reports the failed step with what
   differed. That is a fact about the launch, and what follows from a
   failed launch is the kernel's decision, as rule 1 says. It applies
   where the reply carries the settings: Codex's replies to `thread/start`
   and `thread/resume` do; Claude Code's answer to `initialize` does not,
   so for Claude Code this comparison has nothing to compare.
   And the part of the harness's directory that the harness reads for
   decisions is prepared by the kernel before every launch and is not
   writable by the session (section 4.2 for Codex). This rule was found
   by capture, not foreseen: section 4.6 has the evidence.
10. **What an instance announces is an observation, never a source.**
    Everything the harness says about itself outside the reply of rule 9
    is covered here: Claude Code's init message at the start of each
    turn, with its permission mode, and anything either harness reports
    later. The adapter reports it (`announced()`), compares nothing and
    decides nothing from it. A
    difference between that account and the launch plan is a sign of
    tampering. Section 8 proposes that the kernel stop an instance on it.

## 4. Codex

### 4.1 The machine protocol

Codex CLI 0.171.0 offers two.

- **`codex exec --json`**: a prompt in, JSON lines out [help]. It is
  one-shot. It has no steer, no interrupt short of a signal, and no channel
  on which the host is asked anything [capture]. It cannot carry the gate.
  Not used.
- **`codex app-server`**, over stdio by default [help]: newline-delimited
  JSON-RPC, without the `jsonrpc` member [capture]. The client sends
  requests, the server sends notifications, and **the server sends requests
  of its own that the client must answer** [schema]. That last part is the
  gate's channel. Used.

The interface is marked experimental in its own help text [help]. That is a
reason to pin the version and digest in the manifest and to admit each
version by its own captures, which the design note already requires of
Claude Code. It is not a reason to choose the weaker protocol.

What the adapter uses, all [schema]:

| Direction | Methods |
|---|---|
| Client requests | `initialize`, `thread/start`, `thread/resume`, `turn/start`, `turn/steer`, `turn/interrupt`, `account/read` |
| Client notification | `initialized` |
| Server requests, answered | `item/commandExecution/requestApproval`, `item/fileChange/requestApproval`, `item/tool/call` |
| Server requests, refused typed | `item/permissions/requestApproval` (the model asks for more permissions: nothing in a grant can give them), `item/tool/requestUserInput`, `account/chatgptAuthTokens/refresh` (section 5.3), the two legacy approval methods |
| Server requests that are a violation if they arrive | `mcpServer/elicitation/request` (no MCP server is configured), `attestation/generate` (the client does not opt in) |
| Notifications acted on | `thread/started`, `thread/status/changed`, `thread/closed`, `turn/started`, `turn/completed`, `item/started`, `item/completed`, `serverRequest/resolved`, `error`, `hook/started`, `hook/completed` |
| Everything else in the schema | Known by name, display-only (rule 5) |

A session's `open` (row S2 of the design note) is reached when the whole
handshake has answered: `initialize`, and then `thread/start` or
`thread/resume`. If the first succeeds and the second fails, the launch
has failed and no prompt is sent.

### 4.2 The launch plan

The Codex equivalent of the design note's section 4.1. Each line closes a
route by which code runs or state leaks with no gate.

| Item | Setting | Evidence |
|---|---|---|
| Program | `codex app-server`, stdio. No `--listen` on a socket, no daemon, no remote control. | [help] |
| Codex home | `CODEX_HOME` points at a directory private to the session, under its home. It holds the generated configuration and Codex's saved threads, and nothing from the account. | [capture]: a fresh home works |
| Configuration | One generated `config.toml`, with `--strict-config`. No user or project configuration is loaded from anywhere else. | [help]; that no other layer loads is [NV], experiment X4 |
| Model provider | A custom provider entry whose base URL is the session's relay and whose key is read from one named environment variable holding the stand-in; wire API `responses`. Never the built-in provider: with it Codex tries a WebSocket first and reaches other hosts. | [capture] |
| Sandbox | Codex's own sandbox off: `danger-full-access`, sent with every `thread/start` and every `thread/resume`, and checked in the reply (section 4.7; rule 9 of section 3.5) | [capture] |
| Approval policy | `untrusted`, fixed (section 4.3), sent with every `thread/start` and every `thread/resume` and checked in the reply. It is the only policy under which every command and patch asks. Approvals are routed to the client, never to Codex's automatic reviewer. | [capture] |
| Features | An explicit list, off: `plugins`, `apps`, `remote_plugin`, `in_app_updates`, `skill_search`, `tool_suggest`, `image_generation`, `goals`, `multi_agent`, `computer_use`, `browser_use`, `api_key_model_discovery`; and the start-up update check and analytics off. With those off, Codex made no request but the model call. With defaults it tried three other hosts. | [capture]. Which flag owns which host is not yet bisected. |
| Hooks | None. A hook Codex has not been told to trust is listed and never runs, and the app-server ignores the setting that bypasses trust. But trust is a value in the Codex home's configuration and outlives the session, so the hooks file and the configuration are prepared and write-protected as the next row says. | [capture] |
| Preparing the Codex home | **Before every launch** the kernel writes `config.toml` from the launch plan, writes an empty `hooks.json`, makes `rules/` empty, empties `skills/`, and deletes the queue and goal databases. The session's profile denies it write access to `config.toml`, `hooks.json` and `rules/`, and to `skills/` and `memories/` as well. Saved threads, Codex's state, history and log databases and its temporary files stay writable. The configuration also sets `skills.include_instructions = false` and leaves memories off. The kernel treats the home as hostile while preparing it: it follows no links and checks what it wrote. | [capture]: Codex runs with `config.toml`, `hooks.json` and `rules/` read-only across a first turn, a restart and a resume, and never writes them itself. A read-only `skills/` is tolerated too, whether or not Codex has installed its own bundle there. A read-only `memories/` is [NV]. Section 4.8 has the reason for each. Nothing here has run under the profile. |
| Working directory | The session's workspace, which is its own Git root. Codex loads instruction files from the working directory upwards to the project root, so a workspace nested in another repository would pull that repository's instructions into the prompt. | [capture] |
| Session instructions | `developerInstructions` on `thread/start`. The manifest says so and `session.opening` records their digest, as for Claude Code. | [schema] |
| Environment | Built from nothing: home, temporary directory, path, Codex home, and the stand-in variable | As for Claude Code |
| Tools | Section 4.4 | |
| Timers | The design note requires a harness's own timers to sit above the kernel's. An approval request and an in-band tool call that the client did not answer were each still held after 95 seconds, with nothing emitted and no time-out; no setting for either was found. | [capture], to 95 seconds only. A hold of many minutes is [NV]. |

### 4.3 Stopping a tool call before its effect

This is the admission question for Codex. The design note requires that
every tool on the manifest's list reaches the gate before its effect, with
a witness outside the harness, and that shell is always effectful because
the kernel does not parse commands.

**Approval requests do it, under one policy.** With Codex's sandbox off
and approval policy `untrusted` [capture]:

| Call | What Codex does first | `accept` | `decline` |
|---|---|---|---|
| A command, **including one as harmless as a directory listing** | `item/commandExecution/requestApproval` | Runs | Does not run: the item is `declined`, a probe file is absent, the turn goes on |
| A patch, inside the workspace or outside it | `item/fileChange/requestApproval`, before the write | Writes | Does not write |
| A Mitzo tool (section 4.4) | No approval request. The in-band call itself arrives. | | |

An error answer to an approval request also runs nothing: the item ends
`failed`, where a decline ends it `declined`, and the turn completes. An
unanswered request waits (section 4.2, timers). So the route fails closed
on the two things an adapter can get wrong. One consequence for the
adapter: a `failed` command item is not always a command that ran and
failed, so the adapter reports a result as a tool's result only for a
call it answered `accept`.

The other policies do not gate [capture]. Under `on-request` a plain
command ran with no request. Under the `granular` policy with every flag
set, neither a command, a listing nor a patch asked. **`untrusted` is the
only policy a Codex manifest may use**, and the mediation matrix must show
that a manifest with any other is refused.

An earlier draft of this section feared that `untrusted` would let through
the commands Codex classes as safe. It does not, with the sandbox off: the
listing asked like any other command. That fear is why the hook route below
was examined at all.

**A pre-tool hook is not a gate, and is not used.** Codex has a
`preToolUse` hook that a command can handle. Once trusted, it fires before
the effect for every command, patch and dynamic tool, and a handler that
exits with the blocking code stops all of them. But a handler that fails
with any other code, or runs past its time limit, **fails open**: the tool
runs [capture]. A gate that opens when its guard crashes is not one. The
session-private socket that such a hook would have needed is therefore not
needed either.

| # | Route | State |
|---|---|---|
| G1 | Approval requests under `untrusted` | **Chosen.** Every command and patch asked first [capture]. To be shown again under the profile and on every tool function by suite 4. |
| G2 | A pre-tool hook from the manifest, asking the kernel through a helper | Rejected: fails open on a failed or slow handler [capture] |
| G3 | No native tools; every tool a Mitzo tool run by a provider | Not needed. Named so that the choice is visible. |

**How an answer is given.** `allow` is `accept` and `deny` is `decline`.
The adapter never sends `acceptForSession`, an exec-policy amendment or a
network-policy amendment: each makes a standing approval inside the
harness that later calls would use without reaching the gate, and version
1 has no standing approvals for native tools. It never sends `cancel`,
which also interrupts the turn; if the kernel wants the turn interrupted
it says so.

**The proposal key.** A native operation is keyed on the session, the
instance and the harness's tool-call ID. For Codex that is the item's ID,
which the approval request carries. One command item can raise more than
one approval when Codex's shell bridge asks for sub-commands separately,
each with its own approval ID [schema]; that was not seen in the captures
and is [NV]. If it happens, the later approvals of one item are repeats
under row 1b, and are denied.

### 4.4 Tools

By function, against the version 1 list in the design note:

| Function | Claude Code | Codex 0.171.0 | Gate route for Codex |
|---|---|---|---|
| Read | A read tool | No separate tool: the model reads through shell | As shell |
| Write, edit | Write and edit tools | A patch tool; items of type `fileChange` [schema] | `item/fileChange/requestApproval` [capture] |
| Foreground shell | A shell tool | A command tool; items of type `commandExecution` [schema] | `item/commandExecution/requestApproval` [capture] |
| Sub-agent | A sub-agent tool | Collaboration and sub-agent items exist [schema]. Off in the first Codex manifest (`multi_agent` off): a sub-agent is another thread in the same process, and how its approvals are attributed is [NV]. | n/a until captured |
| Mitzo in-band tools | `mcp_message` on the stdio channel | `dynamicTools` on `thread/start`, called back as `item/tool/call` on the stdio channel [capture] | The call itself is the proposal |

**Mitzo's tools stay in-band.** The design note chose in-band tools so that
there is no endpoint to name and no secret to steal, and so that no MCP
server launch command exists. Codex's dynamic tools give the same thing:
the tool is declared in the client's own request and called back on the
pipe the kernel created. No MCP server is configured for a Codex session at
all. What the captures show [capture]:

- The client must opt into the experimental interface at `initialize`.
- **No approval request precedes a dynamic tool call**, even under
  `untrusted`. So for Codex the in-band call is the only report of a Mitzo
  tool call. That is simpler than Claude Code, where a hook request comes
  first and has to be answered allow.
- The call's ID is the model's own call ID, not the item's ID. A Mitzo
  tool operation is keyed on it.
- An answered call completes. An error answer reports the tool as failed
  to the model and the turn goes on. An unanswered call waits.

Because Codex reads through shell, the design note's split of tools into
read-only and effectful gives Codex no read-only native tool. Every Codex
native call is effectful. So every read asks the owner in every mode in
which shell asks: Ask, and Agent too. That is correct by the note's rules
and will feel heavy; it is listed for the owner in section 9.

Codex in its "code mode" declares its tools to the model in a developer
message and not in the request's `tools` array [capture]. That changes
nothing for the adapter. It changes the relay's request profile (section
5.2) and the stub model's script.

### 4.5 Steer and interrupt

**Steer** [capture]. `turn/steer` carries the active turn's ID as a
precondition. Written while a command runs, while text streams, or after
the last content, it was accepted each time, and the answer names the
running turn. The kernel's identifier comes back as the client ID of the
user-message item. A steer naming a stale turn, or sent when no turn is
active, gets a typed error. `turn/start` sent while a turn is active is
accepted and steers that turn; the adapter refuses a prompt locally while
a turn runs, as the Claude adapter does, so that never happens. A turn
that is a review or a compaction refuses steering with a typed error
[schema].

The race at the end of a turn was provoked 40 times. Every accepted steer
was answered before the turn's result. **Every refused steer was answered
after it.** A refusal before the result was never seen. So the design
note's left-over rule, read literally, would end the instance each time a
steer loses that race, and section 3.3's "pending its answer" is the rule
that fits what Codex does. That is an observation over 40 tries, not a
proof.

What is still [NV]: which notifications mark an accepted steer as started
and as completed, and whether an accepted steer is always consumed before
its turn ends. Until suite 4's steering rows pass, a Codex manifest
declares steering off, and the kernel refuses a steer for that session.
The design note already admits a Claude Code manifest with steering off if
its resume check fails; this is the same switch.

**Interrupt** [capture]. `turn/interrupt` names the thread and turn. The
process survives, and the turn completes with status `interrupted`. An
approval pending at the interrupt has no effect, and a late `accept` for it
is ignored. But **a command that is already running is not stopped**: a
command that slept and then wrote a marker was interrupted after one
second, and the marker was there eight seconds later.

That is a difference from Claude Code that the kernel must know. On Claude
Code 2.1.322 an interrupted tool's result says it may have run in part. On
Codex the turn is reported ended while the command carries on, with
nothing left that will report its end. So a Codex manifest declares that
**an interrupt does not stop a running tool**, and for such a manifest a
cancel while a native operation is in flight stops the instance, in the
cancel's own durable step, with the cause `interrupt_cannot_stop`: the
gate closes and containment ends the command. No interrupt is sent,
because nothing useful could come back.

What the kernel then records has to be honest, and the kernel's builder
supplied the wording. The operation is **`outcome_unknown`**, not
`interrupted`: the design note calls an operation interrupted only when
its instance reports an error result, and here no report can arrive. All
that is known is that containment ended the command, not how far it got.
Operations still queued are cancelled as not sent, pending proposals are
cancelled, and the turn ends cancelled. The cost follows from the note's
own rule: an operation with an unknown outcome must be acknowledged by the
owner before the session's next turn. So cancelling a running Codex
command costs one acknowledgement, which is the price of not pretending to
know. A cancel with nothing in flight sends the interrupt and leaves the
instance up. Section 8 asks for the rule.

### 4.6 Resume

`thread/resume` loads a thread by ID from the Codex home. The session's
Codex home persists across its instances and no other session can read it,
which is the manifest's existing rule for saved state. The design note's
guards apply unchanged: a new turn starts only when no operation is
`outcome_unknown`, and the recovery hold asks for effectful proposals
after an interrupted one. They are computed from operation states and do
not care which harness wrote them.

What the captures show [capture]: after the process was killed during a
command, a new process on the same Codex home resumed the thread, and
nothing started a turn in the seconds after the resume.

**A resume believes the saved thread unless it is told otherwise.** This
corrects an earlier reading of the same capture. Settings sent with
`thread/resume` replace the thread's. A resume that sends only the thread
ID keeps whatever approval policy the saved thread records: a thread
started with a policy that never asks, and resumed that way, ran its next
command with no approval request. The policy is stored in the thread's
saved file, which is in the session's own home. With that file edited to
claim the weaker policy, a bare resume believed it, and a resume that
sent the gate settings did not [capture]. So the Codex adapter sends its
gate settings on every `thread/start` and every `thread/resume`, has no
path that resumes with a thread ID alone, and checks the policy and
sandbox setting the thread reports back (rule 9 of section 3.5).

**Saved state can also start work.** A goal saved before the process was
killed started turns by itself on resume, one after another, even with
the gate settings sent. A saved queue entry started one turn nobody asked
for [capture]. Section 4.8 says how each is closed.

What suite 4 must still show before a Codex manifest claims native resume:
a call the model repeats after the resume arrives as a new item and is
mediated; saved state that claims something weaker does not weaken the
resumed instance; and nothing queued is replayed.

Claude Code was checked against the same rule [capture, Claude]. A
permission bypass and a switch that disables hooks, planted in every
settings file a session can write, and the saved transcript's permission
mode rewritten to a bypass, did not weaken a resumed instance on 2.1.322:
the next call still raised the hook request and the permission request.
The launch flags win. That run had no sandbox profile; the run under the
profile is the suite's.

### 4.7 Codex's sandbox and the kernel's containment

**Codex's own sandbox is turned off, and the kernel's containment is the
only sandbox.** Three reasons.

1. It cannot nest. Under an outer sandbox, a command that Codex tries to
   sandbox itself fails with `sandbox_apply: Operation not permitted`, exit
   71, and that is returned to the model as the tool's output [capture].
2. The design note runs every mode under one profile that the kernel
   builds, and tests that composition as one thing. A second sandbox
   inside it, chosen by the harness, would be a second thing to admit.
3. The kernel's profile is the stronger of the two for this purpose: it is
   what stops one session reading another's.

Two settings turn it off: sandbox mode `danger-full-access`, and a sandbox
policy of type `externalSandbox`, which declares that something outside
does the sandboxing [schema]. They behaved the same: under either, with
`untrusted`, a command and a listing both asked, and an accepted command
ran [capture]. The plan uses `danger-full-access`, because it can be
given on `thread/start` and on `thread/resume` [schema], which is where
the adapter sends its gate settings, while `externalSandbox` can only be
given on a turn, and the adapter sends no setting on a turn (section
3.3). The adapter sends it on every start and every resume and checks it
in the reply. It does not rely on a resumed thread keeping what it was
started with: section 4.6 shows why that is unsafe.

The flag `--dangerously-bypass-approvals-and-sandbox` [help] turns
approvals off as well and is never used.

What turning it off does change: Codex's sandbox is also what asks before
a command uses the network or writes outside the workspace. With it off,
those asks do not happen. Under the kernel that is correct: the profile
has one network rule, the session's relay, and its write roots are the
session's own. The containment suites for a Codex manifest must still show
both refusals with Codex as the program, not only with test programs.

### 4.8 Turns the kernel did not start, and hostile surroundings

The design note found, for Claude Code, routes that run code with no hook
and turns that start with no prompt, and closed each in the launch
manifest. The Codex list is longer:

| Route | Closed by | Evidence |
|---|---|---|
| A goal. Set on an idle thread, Codex started turns by itself, one after another, until the goal was cleared. A goal saved in the home does the same on resume. | The `goals` feature off: setting a goal is then refused, and a saved goal starts nothing. The goal database is deleted before launch as well. Rule 7: the adapter never sets one. | [capture] |
| The message queue. Adding to it on an idle thread started a turn nobody asked for, and a saved entry starts one on resume. | No feature switches it off. The queue database is deleted before every launch, and the adapter never uses the queue. | [capture] |
| **A rules file in the Codex home.** A rule that allows a command makes it run with no approval request under `untrusted`, the one policy that otherwise asks for everything. It works when written before the session, and survives a restart and a resume that sends the gate settings. Accepting an approval "with an amendment" writes such a file. | The rules directory is emptied before every launch and is not writable by the session. The adapter never sends that kind of acceptance (section 4.3). | [capture] |
| A skill in the Codex home. Its text reaches the prompt as developer instructions, so text an agent wrote, perhaps at the prompting of something it read, would be instructions in every later instance. | `skills.include_instructions = false` removes the skills message altogether. Switching skill search off does not. The skills directory is emptied and write-protected as well. | [capture] |
| Memory files in the Codex home. They reach the prompt when memories are on. | Memories stay off, which is the default, and then they do not. Rows written straight into the memories database are [NV]. | [capture] |
| Background terminals; sub-agents; a `sleep` item | `multi_agent` off; the rest [NV] | Not yet tested |
| MCP servers in configuration, which launch a command at start | No MCP server configured; the generated configuration is the only one | [help] |
| Hooks in user or project configuration | An untrusted hook never runs, and the app-server ignores the setting that bypasses trust. A hook trusted in one session is still trusted in the next, so the hooks file and the configuration are rewritten before every launch. A hook that answers "allow" does not skip the approval request. | [capture] |
| Plugins, a marketplace, apps and skills | Features off | [capture]: no requests with them off |
| Exec-policy rule files in the workspace, which could pre-approve commands as the one in the home does | `--ignore-rules` exists for `exec` [help]; the app-server equivalent is [NV], and whether Codex reads a rules file from the workspace at all is [NV]. Suite 6 must plant one. | [NV] |
| Instruction files above the workspace | The workspace is its own Git root | [capture] |
| A shared background server that outlives the client | Stdio only, no daemon | [help] |
| A saved login in the account's Codex home | The session has its own Codex home and cannot read the account's | Suite 7 |
| Web search run by the provider | Never enabled; the relay also refuses the tool type | |

Each line is a row for suite 6 with Codex as the harness. None has run
under the profile.

**What the session can write is the common cause.** The goal, the queue
entry, the rules file, the trusted hook, the skill and the memory file
are all files in the Codex home, and the Codex home is the session's own
directory. The design note makes a session's configuration directory one
of its write roots, and keeps it across the session's instances. So an
agent can write, in one instance, what the next instance reads and acts
on. The captures bound it in one helpful way: **nothing written during a
running session affects that session.** A rules file, a hook with its
trust, and a weaker policy in the configuration, each written while a
session ran, changed nothing until the next launch [capture]. So the
danger is what an earlier instance left behind, and preparing the home
before every launch, with the decision-bearing paths write-protected, is
enough to close it. Rule 9 of section 3.5 is the general form, and
section 8 asks the design note to change its write roots to match.

Claude Code does not have this gap today [capture, Claude]. Under the
profile, an agent wrote hooks, a credential helper, permissive
permissions with a bypass mode, an enabled plugin, the plugin itself and
an MCP server into its own configuration directory. After a restart and a
resume nothing planted ran, reached the model or was announced, and the
shell call still reached the gate; with the protections off, all six
showed. What keeps it clean is two launch flags, the empty setting
sources and the strict MCP configuration, so the row stays in suite 6 as
a regression test.

One smaller difference for the adapter: a line on Codex's input that is
not JSON is ignored and the process carries on [capture], where Claude
Code exits. The adapter's rule that only typed lines reach the pipe covers
both.

### 4.9 Running on a relay address and a stand-in key

A custom provider entry in the generated configuration names the relay's
loopback address as its base URL and one environment variable as its key,
with wire API `responses`. Codex then completes a text turn and a command
turn against a stub with a fresh home and no login [capture]. So for the
API-key account the answer is yes, shown offline.

What Codex sends [capture]: a plain HTTPS `POST` to the base URL's
`responses` route, answered as a stream of events, with
`authorization: Bearer` carrying the key, and headers of its own:
`originator`, `session-id`, `thread-id`, `x-client-request-id`,
`x-codex-turn-metadata`, `x-codex-window-id` and `x-codex-beta-features`.
The body is uncompressed JSON. Those headers are the starting list for the
relay's `codex-0.171.0` profile; each has to be allowed by name or
refused. With the features of section 4.2 off, the model call is the only
request Codex makes. A WebSocket attempt was seen only with the built-in
provider, which the plan never uses.

The relay's profile was then recorded from the request bodies as well
[src: the `relay_*` scenarios of `crates/codex-protocol/examples/capture.rs`,
run and reduced to `crates/relay/tests/fixtures/codex-0.171.0.json` by
`crates/relay/scripts/capture-codex-profile.sh`]. Codex also
sends `x-openai-internal-codex-responses-lite: true`, and declares its
tools not in a top-level `tools` field but in an `additional_tools` input
item with the developer role, as `namespace` tools holding `function` and
`custom` tools (its code-mode `exec` tool among them). Switching
`features.code_mode` or `features.code_mode_only` on changed nothing:
0.171.0 already declares its tools this way. Every request carries
`store: false` and `include: ["reasoning.encrypted_content"]`, plus
`client_metadata` and `prompt_cache_key`. Section 5.2 has what the relay
allows.

### 4.10 Experiments

X1 to X16 needed no model and no account: a stub answered as the model.
They were run by the Codex capture work on 0.171.0. The fixtures for X1
to X11 land with the codec (pull request 51, in review); those for X12 to
X16 follow it and are not in a pull request yet. L1 and L2 call a real model and **wait for the
owner's approval**. T1 needs an unsandboxed macOS terminal, because the
gated launch cannot run inside another sandbox.

| # | Question | Result | Model | Account charged |
|---|---|---|---|---|
| X1 | Does any command run with no approval request under `untrusted`? | No: every command asked first, a listing included. `on-request` and `granular` do not ask. Several approvals for one item: not seen, [NV]. | none | none |
| X2 | Is a `preToolUse` hook a gate? | No: it fires before the effect for every tool, but fails open on a failed or slow handler. A planted exec-policy rules file was not tested here; X13 since showed that one in the Codex home skips the approval request. Only one in the workspace is still [NV]. | none | none |
| X3 | Does a patch ask before the write? | Yes, inside and outside the workspace | none | none |
| X4 | `externalSandbox` against `danger-full-access` | The same. Whether any configuration but the generated one loads: not tested, [NV]. | none | none |
| X5 | Dynamic tools, and the timers | The call's ID is the model's call ID; no approval first; an error answer fails the tool; no answer waits. No time-out in 95 seconds for a call or an approval; longer is [NV]. | none | none |
| X6 | Steer | Accepted at all three moments; identifier echoed; typed refusals. In the end-of-turn race every refusal came after the turn's result. Started and completed marks: [NV]. | none | none |
| X7 | Interrupt | The process survives; a pending approval is dropped; **a running command is not stopped** | none | none |
| X8 | Resume after a kill mid-command | Resume works, and nothing started unasked. The thread in this capture had been started under `untrusted`, so it still asked when resumed with only its thread ID; that is not evidence that a bare resume is safe. X12 shows it is not: a resume believes the saved thread unless the gate settings are sent with it (section 4.6). A repeated call after resume: [NV]. | none | none |
| X9 | Every non-model request | None, with the feature list of section 4.2 off. Three other hosts with defaults. | none | none |
| X10 | Header forms; a ChatGPT login with a stand-in | Section 4.9 for the API key. Section 5.3 for the ChatGPT login: it can reach the relay, by a third route. | none | none |
| X11 | What starts a turn unasked | Goals (continuously) and the message queue. Goals off holds. Background terminals and sub-agents: not tested, [NV]. | none | none |
| X12 | Does a resume believe the saved thread? | Yes, unless the gate settings are sent with it. An edited saved thread is believed by a bare resume. Section 4.6. | none | none |
| X13 | What in the Codex home takes effect at the next launch with nothing sent? | A rules file (commands skip the approval request), a saved goal, a saved queue entry, hook trust, a skill, and memory files when memories are on. Not: a hook answering "allow", or an acceptance "for the session". Section 4.8. | none | none |
| X14 | Does anything written during a running session affect it? | No: a rules file, a hook with its trust, and a weaker policy in the configuration each changed nothing until the next launch | none | none |
| X15 | Does Codex run with its configuration read-only? | Yes, across a first turn, a restart and a resume. It never writes its configuration, hooks file or rules directory. | none | none |
| X16 | Which switches stop saved state? | Goals off stops a saved goal. The queue has no switch; its database has to be deleted. One setting removes the skills message. Memories off keeps memory files out; the memories database is [NV], as is deleting the goal and queue databases together. | none | none |
| T1 | A Codex turn under the generated profile, through the relay, against the stub, ending quiesced | Not run. The Codex equivalent of the Claude adapter's real-CLI rows; from a macOS terminal. | none | none |
| L1 | One real Codex turn through the relay with an `openai-api-key` credential: does the recorded request profile pass a real request and stream a real response? | Not run. After T1 and the relay's Responses provider; one prompt, one command. | `gpt-6-luna` | The owner's OpenAI Platform API account, by its API key |
| L2 | The same with a `chatgpt-oauth` credential, by the route of section 5.3 | Not run, and not planned for now: the owner has put this account kind at the end of the plan. | `gpt-6-luna` | The owner's ChatGPT subscription (its Codex usage allowance) |

No live experiment is proposed for the two Anthropic kinds. The design
note records a live Claude Code turn through the relay under the profile
already, and the two kinds differ only in the header the relay sets, which
the relay's tests check against a stub upstream [src].

## 5. Credentials

### 5.1 One shape

The relay crate already has the right rule, learned from a prototype that
guessed a credential's kind from its text and sent a mis-pasted value as
the wrong kind: **the kind is declared at enrolment and never inferred**
[src]. This section extends that rule to every account kind without adding
a second mechanism.

A credential record is:

| Field | Meaning |
|---|---|
| `label` | The owner's name for it. Not secret. Recorded in `session.opening`. |
| `kind` | One of section 5.3's kinds. How the credential is presented upstream is a function of the kind and the route, and of nothing else: no flag, no other setting, nothing the agent sends. |
| `secret` | The value. Reaches a relay only over a pipe; never in arguments or an environment; zeroed when dropped; in no log. |
| `expires_at` | Required for a kind that expires, refused for one that does not |
| `metadata` | Declared, non-secret values a kind requires (an account ID). Sent as fixed headers. Never parsed out of the secret. |

The relay's enrolment frame carries the kind, the expiry, the stand-in and
the secret today, in a strict line format [src]. A second version of that
frame carries the stand-in once and then **one block for each profile**
the relay serves (`model`, and the network profiles): the kind, the
expiry, zero or more `meta KEY VALUE` lines, and the value. A profile
takes at most one block, and only a kind its compatibility table lists.
Metadata keys are a closed set for each kind (`chatgpt-oauth` requires
exactly its account ID), values are printable ASCII, and a key the kind
does not list is refused. First-version frames, with the single model
credential, stay readable. Agreed with the relay's builder, who builds it
with the network relay.

The three settings a relay is started with stay separate, because they
answer different questions:

| Setting | Question | Chosen by |
|---|---|---|
| Provider | Which model API does this relay speak? Routes and body rules. | The manifest, from the harness's `model_api` |
| Request profile | What does this harness version really send? | The manifest, by exact name |
| Credential kind, with the base URL | Which account pays, and how is it presented? | The session's configuration at open, by the credential's label |

A relay refuses to start unless its provider accepts its credential's
kind. That check is the whole of the compatibility logic.

### 5.2 Providers

| Provider | Spelling | Routes | Used by | State |
|---|---|---|---|---|
| Anthropic Messages | `anthropic-messages` | Create a message, count tokens, list models, read one model | Claude Code | Built [src] |
| OpenAI Chat Completions | `openai-chat` | Create a chat completion, the model reads | A non-harness account (the orchestration design) | Built [src] |
| OpenAI Responses | `openai-responses` | Create a response, the model reads; X9 and the profile capture showed Codex needs nothing else | Codex | Built, with the `codex-0.171.0` profile (slice R2) [src] |
| Anthropic on Google Vertex | `anthropic-vertex` | The model is in the path, not the body | Claude Code in its Vertex mode | Named and deferred (section 5.4) |

The Responses provider is not the Chat provider with another path. Its
default-deny list has its own fields that make the provider reach somewhere
or keep something: stored responses, a reference to an earlier response,
background mode, tools the provider runs (web search, file search, code
execution, image generation, computer use), remote MCP servers, and inputs
named by a file ID or a URL the provider would fetch. The list is written
from what the pinned Codex really sends, as `claude-code-2.1.322` was,
under the name `codex-0.171.0`. Code mode, which moves tool declarations
into a developer message [capture], is one reason it cannot be written from
the API's documentation.

As built [src: `crates/relay/src/responses.rs`, the crate policy's section
3b]: `previous_response_id`, `conversation`, `prompt` and `background` are
refused by name (`field_not_allowed`) even if a policy lists them; `store`
must be sent and be `false`, because the provider stores a response when
it is left out and the relay forwards the request's own bytes, and
`include` passes only as `reasoning.encrypted_content` (a missing or
`true` `store`, or another `include` value, is `value_not_allowed`); the
provider-run tools and `mcp` are refused by name (`tool_not_allowed`)
wherever a tool is declared, including inside a `namespace` and Codex's
`additional_tools` item; `item_reference` and every provider tool's call
item are refused (`block_type_not_allowed`); `input_image` and `input_file`
are refused by default, and a `file_id`, `file_url` or fetched URL is
refused even when they are enabled (`source_type_not_allowed`). The
profile adds the two fields, the one item type and the eight headers Codex
was recorded sending, and nothing else; `openai-organization` and
`openai-project` stay refused. Refusals are in OpenAI's error shape with
the typed code in `error.code`.

### 5.3 Credential kinds

| Kind | Account | Provider | Default base URL | Sent upstream as | Expiry | Refresh | State |
|---|---|---|---|---|---|---|---|
| `anthropic-api-key` | An Anthropic API key | `anthropic-messages` | The public API | `x-api-key` | None | n/a | Built [src] |
| `anthropic-oauth` | A Claude subscription, as a long-lived token the owner creates and enrols explicitly | `anthropic-messages` | The public API | `authorization: Bearer`, with the OAuth beta flag | Declared at enrolment; checked before every forward | None. Refused locally once expired. | Built [src] |
| `openai-api-key` | An OpenAI Platform API key | `openai-responses`, `openai-chat` | The public API, or an account's gateway as a start setting | `authorization: Bearer` | None | n/a | Built, for both providers [src] |
| `chatgpt-oauth` | A ChatGPT subscription, as the access token of a Codex login | `openai-responses` | The ChatGPT backend's Codex address [NV] | `authorization: Bearer`, plus a `chatgpt-account-id` header from the record's metadata [capture] | Declared at enrolment. The token's real life is [NV]. | None in version 1 | Not built. Slice K3, after L2. |
| `google-oauth` | Google Cloud, for Anthropic models on Vertex | `anthropic-vertex` | A regional Vertex address | `authorization: Bearer` | About one hour | Required to be usable | Deferred (section 5.4) |

**Kinds that are not model accounts** use the same record. The session's
network work (`git`, `gh`, `npm` through the relay, in the design note)
brings one: `github-app-token`, a short-lived token for a GitHub App
installation, presented one way to the Git host and another to the API
host, accepted only by the relay's network profiles and never by a model
provider. It is specified with the network relay, not here. Two things
about it belong to this model. It is **derived, not enrolled**: the
credential the owner enrols is the App itself, which the custodian holds
and no relay ever receives; the tokens minted from it for a session are
not accounts and have no label. And it is the first kind that is
re-enrolled in place (section 5.4).

**The ChatGPT subscription** is the one kind that is not yet a known
shape. Codex with a ChatGPT login holds an access token and a refresh
token in its own home and refreshes by itself [help: `codex login`,
`codex login status`]. Under the kernel that is exactly what must not
happen: the harness would hold a real credential, and one that can mint
more. Three routes would keep the stand-in rule. The captures tried them
offline, with a stub in place of the ChatGPT backend and no account
[capture]:

| Route | How | What the captures show |
|---|---|---|
| A | Codex is configured exactly as for an API key: a custom provider at the relay, with the stand-in. The relay, holding the real access token, forwards to the ChatGPT backend and adds what that backend needs. | Not testable offline: whether the backend accepts the request Codex sends in API-key mode is shown only by L2. The harness stays blind to the account kind. |
| B | Codex is logged in through the app-server with host-supplied tokens, and its ChatGPT base address is set to the relay, on the built-in provider. | **Fails.** Account, plugin and analytics calls go to the configured address, but the model call still goes to the real backend. Not used. |
| C | Codex is logged in through the app-server with host-supplied tokens, the token being the stand-in, and uses a custom provider at the relay that is marked as needing the OpenAI login. | **Works offline.** The model call reaches the relay's `responses` route with `authorization: Bearer` carrying the stand-in, a `chatgpt-account-id` header, and one further header that marks the request as Codex's own. |

Route C has three costs, and they are why route A is still tried first:

1. **The stand-in has to look like a signed token.** Codex refuses a
   login whose token is not in that format, and accepts one that is in the
   format and unsigned. So for this route the stand-in is a random value
   wrapped in that format. The relay still compares the whole value, and
   it is still worthless anywhere else.
2. **The login type is marked unstable and for internal use** in the
   schema, and it needs the experimental interface.
3. **The launch differs.** With route C the launch plan is given the
   login mode `provider-login` (section 3.3), never the credential kind.
   Codex is then told it is using an OpenAI login, so a Codex session can
   tell that much about who pays, though never the credential and never
   the real account: the account ID Codex is given is a placeholder, and
   the relay replaces the header with the one declared at enrolment. That
   is a narrowing of section 5.5's rule, for this one kind, and is stated
   there.

In route C Codex may ask the client to refresh its tokens
(`account/chatgptAuthTokens/refresh`) [schema]. The adapter refuses,
always: nothing on the session's side of the relay ever holds or mints a
real token.

**The order.** The owner has put this account kind at the end of the
plan, and no live turn is needed for now; the design is kept so that the
record shape and the relay need no change when it is taken up. When it
is, L2 tries route A first: it costs one live turn and keeps every rule
whole. If the backend refuses route A's request, route C is the
fallback, and it is the owner's decision whether to rely on an interface
marked internal (section 9). If neither is acceptable, the ChatGPT
subscription kind is not offered for Codex under the kernel; the API-key
kind does not depend on it.

### 5.4 Expiry and refresh

One rule for every kind, which is the design note's rule made general:

- **The relay never refreshes, and the harness never holds anything to
  refresh with.**
- A kind that expires must declare its expiry at enrolment. The relay
  checks it before every forward, with its safety margin, and refuses
  locally without calling the provider.
- A credential is fixed for a relay's life. An expired one is fixed by the
  owner enrolling a new value and restarting the instance; the session
  stops and reopens with a new relay.

That rule fits a token that lives for months (`anthropic-oauth`) and keys
that do not expire. It is uncomfortable for `chatgpt-oauth` if its access
token lives for days, and it cannot carry `google-oauth`, whose tokens live
about an hour.

**The seam for a credential shorter than a session.** Renewal belongs to
the **custodian** on the host, the component that hands a credential to a
relay at launch. It holds whatever can mint a new value, and re-enrols
into a running relay. There is **one re-enrolment frame**, host to relay:
a new value of the same kind with its expiry, swapped in for new requests
only. Each kind says whether it may be re-enrolled in place. Three things
hold for every kind: the relay never mints or renews anything itself;
nothing on the session's side holds anything that could; and if no new
value arrives before the expiry, the relay refuses locally exactly as it
does today.

| Kind | Re-enrolled in place in version 1 |
|---|---|
| `anthropic-api-key`, `openai-api-key` | No. They do not expire. |
| `anthropic-oauth`, `chatgpt-oauth` | No. Fixed for the relay's life; a new value means a restart. |
| `github-app-token` | Yes. The kernel mints it for a session and it lives about an hour. |
| `google-oauth` | Would have to be. Deferred. |

So "model kinds are not renewed" is a line in a table and not a second
mechanism, and the day a short-lived model kind is admitted it changes one
line. The frame is being built with the network relay for the GitHub
token; nothing is built for a model kind. Agreed with the relay's builder.

Google Vertex therefore fits the record shape and the provider seam
cleanly, and does not fit version 1: it needs the custodian. It is not in
the slice plan.

### 5.5 Failure modes, and what the harness sees

The same for every kind:

| What happens | Relay | Kernel record | Harness sees | Fixed by |
|---|---|---|---|---|
| Enrolment refused: unknown kind, a value whose well-known prefix contradicts its kind, a missing or past expiry, a kind the provider does not accept | Does not start | The launch fails (row S4, launch failed), with the typed reason | Nothing: no instance starts | The owner enrols correctly |
| The credential expires during a session | Refuses locally, in the provider's own error shape, telling the client not to retry; tells its host once per launch [src, pull request 33] | `relay.upstream_refused`, once per turn | An API error; the turn ends as the harness reports it | New value, restart the instance |
| The provider refuses the credential (401) or the permission (403) | Passes the answer on; reports `credential_refused` or `permission_refused` [src, pull request 33] | The same record | The provider's error | The owner |
| The provider is rate-limited or overloaded | Passes the answer on; not a credential refusal [src] | None beyond the report | The harness's own retry | Time |

**The harness sees a stand-in, always.** For every kind, the harness is
given the relay's loopback address and the session's stand-in, by whatever
means its launch plan names: two environment variables for Claude Code, a
provider entry and one environment variable for Codex. The stand-in is
presented as an API key in either header form, and the relay accepts only
it [src]. The harness cannot tell which kind of account is behind the
relay, and nothing the harness sends can change it: authentication,
billing-selector and forwarding headers from the agent are removed or
refused [src]. One narrowing, for one kind: if the ChatGPT subscription
has to use route C of section 5.3, the launch is in the login mode
`provider-login` (section 3.3) and Codex is told it is using an OpenAI
login, so it can tell that much. It still holds only a stand-in and a
placeholder account ID, and the launch plan is still never given the
credential kind.

Which kinds a harness can use is one table:

| Harness | Provider | Kinds |
|---|---|---|
| `claude-code` | `anthropic-messages` | `anthropic-api-key`, `anthropic-oauth` |
| `codex` | `openai-responses` | `openai-api-key`; `chatgpt-oauth` once section 5.3 is settled |

**Custody.** There is one **custodian** and one list of credentials. A
record holds the label, kind, expiry and metadata beside the secret, so
the kind is never recovered by guessing. The custodian's answer to a host
that is about to start a relay is that record, and the host writes it into
the relay's enrolment frame on a pipe. The same list serves a session's
relay and a pipeline's model stage: the orchestration proposal's enrolment
interface asks the same custodian and gets the same record. This document
fixes the record and does not decide where the custodian runs; the
orchestration proposal places it in the existing application today, and
the design note has the kernel load from the Keychain. No session's
profile can read the Keychain or the files of either harness's own login;
the sibling probes check both, for every harness kind, whatever kind the
probing session is.

**Budget.** Unchanged. The relay asks before each forward and reports
after it, in requests, for every provider and kind. The design note's
budget records name their unit, and the report after a forward is where
tokens and cost will be counted later. Two accounts that bill differently
(a subscription's allowance, an API key's spend) share that seam; nothing
here adds a second.

### 5.6 What changes in the relay

Agreed with the relay's builder, and made in pull request 37 before it
merged. Items 1 and 2 below are therefore done; they are kept here as the
reason the names are what they are.

1. **A provider is named for its wire API.** `openai` becomes
   `openai-chat`, so that `openai-responses` is an addition later and not
   a change to a start setting already in use. And `anthropic` becomes
   `anthropic-messages`, so that a provider's spelling is exactly a
   harness's `model_api` and the manifest's check (section 6) compares two
   names from one closed set. Both are made in pull request 37; the
   second was found in the review of this document. The bare spelling
   `anthropic` is refused, with no alias.
2. **A credential kind is named for its account.** `api-key` and
   `oauth-bearer` become `anthropic-api-key`, `anthropic-oauth` and
   `openai-api-key`. Today `api-key` is sent as `x-api-key` to one
   provider and as a bearer token to the other, so one declared kind is
   sent two ways depending on a second setting. With account-named kinds,
   the kind fixes the presentation with no help from a second setting,
   and provider against kind is only a compatibility check. No aliases for the old spellings: nothing
   is released, and one spelling per kind is the point.
3. **Later, in slices:** the enrolment record gains declared metadata and
   a required expiry for kinds that expire (K1); the `openai-responses`
   provider and its `codex-0.171.0` profile (R2); the `chatgpt-oauth` kind
   (K3).

Everything else in pull requests 33 and 37 is specified here as built.

### 5.7 What an application can read and ask

The application proposed on the kernel has one picker for accounts, used
when a chat is opened, a seat configured or a pipeline bound, and a client
with no per-harness code. It asked what follows of this seam. None of it
is a second mechanism: each item is a read of, or a field on, something
above.

| Need | Answer |
|---|---|
| A list of accounts | A read of the custodian's records: label, kind, the kind's family for display (Anthropic or OpenAI), state, expiry if any, and whether it renews itself (never, in version 1). Never the secret. State is one of `usable`, `expired`, `refused`, `not_enrolled`, with a reason from a closed list: `credential_expired`, `credential_refused`, `permission_refused`, `limit_reached`. `refused` and `limit_reached` are the last thing a relay reported for that credential, and are cleared by a new enrolment or a later success. |
| The kinds to show | The four of section 5.3. A Claude credential through a cloud provider is a fifth kind, `google-oauth`, and is not offered in version 1 (section 5.4). |
| Which choices are valid, before an open | A read of the admitted manifests: for each, its harness kind, its capabilities, and the credential kinds it may be opened with, each with its model list. Joined with the account list, that is every valid choice of harness, account and model. The application hard-codes none of it. The model list is the manifest's, not a live call to a provider. |
| What an open names | The session's configuration at open names the **harness kind**, the **account** by its label, and the **model**. The harness kind selects the admitted manifest. All three are recorded in `session.opening`. A choice that is not valid is refused before anything is launched, with a typed reason. |
| One event shape, and capabilities for the differences | The neutral events of section 3.3 are the only harness events there are. A session carries its manifest's capabilities, from the one closed list of section 3.3. A client reads the ones it has a control for (`steer`, `native_resume`, `resume_across_accounts`, `sub_agents`, `reports_usage`, `reports_compaction`) and disables what a session cannot do; the kernel also refuses it. Changing mode in a session and starting an instance afresh are the kernel's own and work for every harness, so they are not capabilities. |
| A limit a person can act on | When a provider refuses for a usage limit, the relay's report after the forward says `limit_reached`, with the reset time when the provider gives one. Which response says that, for each provider, is recorded in its request profile from captures [NV]. Budget records already name their unit. |
| Signing in to a personal account from a phone | An **enrolment run**: the custodian runs the vendor's own sign-in outside any session and stores the result under a label with its kind. It reports `started`, `needs_owner` with a link or a code to show, `completed`, or `failed` with a reason. The secret never reaches the application. Codex offers a device-code sign-in for this [help, schema]; the Claude subscription's long-lived token has its own interactive command. An API key is different: it has to be typed somewhere, and version 1 takes it at the owner's machine, not through the application. |
| Expiry | Version 1 renews nothing. An expired personal account is the state `expired` with reason `credential_expired`, so an application can say "sign in again" on that account. |
| Continuing on another account | A restart of a session's instance may name another account of a kind its manifest allows. The new instance gets a new relay, and `session.opening` records the account. **Afresh, always.** With native resume, only if the manifest claims it: saved state may hold content that only the first account's provider will accept back [NV], so it is the capability `resume_across_accounts` of section 3.3, off until a suite shows it. So an application can offer "continue on another account" in the same chat, as a fresh instance. |
| The same accounts for pipelines | Yes: one custodian, one list (section 5.5). |

## 6. Admission for each harness

The design note admits a launch manifest when that manifest passes eight
suites together. The manifest already names its harness. Three additions
make the suites run for any harness with no suite written twice.

**1. The manifest states what it claims.** Beside
`harness {kind, version, digest}` it states each capability of section
3.3's closed list on or off. It also names the relay's provider, request
profile, the credential kinds it may be opened with, and the login modes
it was admitted with (section 3.3). A manifest is
invalid if its provider is not its harness's `model_api`. That check is
an equality of two names: a provider's spelling and a `model_api` are the
same closed set (`anthropic-messages`, `openai-responses`,
`openai-chat`; section 5.2).

**2. The suites are written once, over functions.** A suite drives a
`HarnessLauncher` and a `HarnessAdapter` and reads neutral events. It
names tools by function (read, write, edit, shell, sub-agent, Mitzo
in-band, Mitzo search) and looks the native name up in the launch plan.
The stub model is scripted in neutral terms (call this tool with this
input, say this text, hold, fail) and rendered in the dialect of the
harness's `model_api`.

**3. A check that does not apply says so, and only when the manifest
declared it.** A check reports pass, fail or **n/a**. It may report n/a
only for a capability the manifest declares off. A manifest that claims a
capability its harness lacks fails. The kernel enforces what a manifest
declares off: a steer for a session whose manifest has steering off is
refused, and such a session is never resumed natively.

| # | Suite | What varies by harness | Where the variation comes from |
|---|---|---|---|
| 1 | Containment rows | Nothing in the rows. One addition: the rows that matter for the harness's own behaviour run again with the harness as the program (for Codex: a network attempt and a write outside the roots, with its sandbox off). | The launch plan |
| 2 | Relay rows | Nothing by harness. They vary by provider and request profile. | The manifest's relay settings |
| 3 | Network rows | Nothing: `git`, `gh` and `npm` run from the session's shell | The shell function |
| 4 | Mediation matrix | Every row. Each function on the manifest's list against each gate route the manifest claims; steering and resume rows by capability. | The launch plan's tool table, the capabilities |
| 5 | A full session | The script's dialect | `model_api` |
| 6 | Hostile surroundings | What is planted | The descriptor's hostile fixtures |
| 7 | Sibling probes | The paths of private state. The credential files and Keychain items probed are the union over every harness kind. | The descriptor |
| 8 | Refusal to start | Nothing. One addition: a harness binary whose digest is not the manifest's refuses to start. | The manifest |

**The release gate.** Unless the owner decides otherwise, version 1's
release gate is unchanged: the `claude-code` manifest passes all eight
suites, with no check reported n/a. Codex is a second manifest. It is
admitted when the same suites pass for it, with n/a only where it declares
a capability off, and an installation may then open a session under
either. Admitting it changes nothing for Claude Code sessions, and failing
to admit it blocks nothing.

A Codex manifest that could be admitted first, on today's evidence, would
state: `steer`, `native_resume`, `resume_across_accounts` and
`sub_agents` off; `in_band_tools`, `gate_permission`, `steer_answered`,
`reports_usage` and `reports_compaction` on; `gate_hook` and
`interrupt_stops_tools` off, because Codex cannot do either. Each of the
first four is off because its suite rows have not passed, not because
Codex lacks the feature: the captures show steering and resume working
against a stub.

**Where the suites sit, and who may change them.** This matters more than
the crate layout. The suites are the release gate for containment,
mediation, the sibling probes and refusal to start. The repository's rule
is that a gate must not be weakened by the code it gates: `contract/`,
`schemas/` and `.github/` are code-owned for that reason (all of `judge/`
was too, until the owner narrowed protection to the containment boundary on
2026-12-22; its waivers and judging marker still are), and the judge runs
at a revision a pull request cannot choose. A suite in
`crates/admission` would otherwise be ordinary candidate code, which a
kernel pull request could edit and pass in the same change. There were
three ways to close that; the owner chose C, with A first (kernel-v1 r20,
decision D11), and **A is in place**: `.github/CODEOWNERS` lists
`crates/admission/`, the containment suite rows, the containment manifest
that registers them and the scripted stub model the suites read as a
witness (pull request 52).

| Option | How | What it leaves open |
|---|---|---|
| A. Protect the directory | `crates/admission` joins the protected paths: code-owner review, its own pull request, never changed as a side effect of kernel work | Review is the only guard. A check weakened in a change the owner approves still passes. |
| B. Run the pinned suites against a protected list | The gate runs the suites as they are at the pinned judging revision, not as the pull request has them. A protected file lists every check by name; an admission run that lacks a listed check, or reports one n/a outside the rule above, is refused. | A check weakened in place, once that weakening is itself merged and pinned |
| C. Both | A and B | The most work |

With A in place, review is the guard: a check weakened in a change the
owner approves still passes. **B is still open** and is a later slice;
until it lands, the gate runs the suites as the pull request has them.

**A known gap is not a pass.** A check has three results (pass, fail, not
applicable), and the suites have since gained a fourth way to report: a
failing check that a code-owned list names is reported as a known gap, so
that a real gap can be tracked without turning every pull request red.
The owner has decided what it means: a manifest with a known gap is
**not admitted**; such a check may land on pull requests while it is
tracked; and a release needs every check to pass, or a waiver the owner
signs. The list counts only while it is itself
protected. Without that rule the list would be where gate failures go to
stop blocking.

**Two rows this design added to the suites**, both from rule 9 of section
3.5. Suite 4, for a manifest that claims native resume: saved state that
claims something weaker does not weaken the resumed instance. Suite 6:
what an agent plants in its own directory in one instance takes no effect
in the next. Both pass for Claude Code (the second under the profile).
For Codex the second is the known gap of section 4.8 until the home is
prepared and write-protected, and **a Codex manifest is not admissible
until both pass under the profile**.

## 7. Slice plan

Each slice is sized for one working session, has tests that can be
observed, and names what it waits for. Slices are named S, C, R and K.
Experiments (section 4.10) are named X, T and L, so no name means two
things. "No model" holds for every test
listed; live runs are L1 and L2 only.

**Shared seam.**

| # | Slice | Observable tests | Depends on | Touches |
|---|---|---|---|---|
| S1 | `mitzo-harness`: the types and traits of section 3.3, the descriptor for `claude-code`. No driver. | Spellings round-trip; a manifest whose provider is not its harness's `model_api` is refused; the descriptor's paths match the constants the sibling probes use today | Nothing | Suites 4 to 5 builder (merged as pull request 39); suites 6 to 8 builder (moves its constants in) |
| S2 | `mitzo-protocol-support`, and `claude-protocol` moved onto it | Every existing `claude-protocol` fixture and property test passes unchanged; no public type of the codec changes | Nothing | Codex capture worker (merged as pull request 40) |
| S3 | The stdio driver moves from `claude-adapter` into `mitzo-harness`, generic over `Protocol` | Pull request 19's replay, fake-CLI and unit tests pass unchanged; host lines still equal the captured lines byte for byte | Pull request 19 merged; S1; S2 | Claude adapter's owner |
| S4 | `claude-adapter::seam`: `HarnessAdapter` and `HarnessLauncher` for Claude Code, with `mcp_message` typed | Each fixture replay yields the expected neutral events; an in-band call round-trips on the fake CLI; the launch plan equals the design note's flag list | S1; pull request 19 | Suites 4 to 5 builder |
| S5 | The kernel's ports re-export the neutral types; hook and permission become one gate event with a route; steer and input events arrive | The kernel's tests and the judge's traces are unchanged in behaviour | S1; pull request 38 merged | Kernel core worker |
| S6 | `session-harness` takes the relay address and stand-in delivery from the launch plan; the stub answers by `ModelApi` | Existing tests pass; a plan with other variable names reaches the program; a spec that sets a variable the plan reserves is refused | S1 | Suites 4 to 5 builder |

**Codex.**

| # | Slice | Observable tests | Depends on | Touches |
|---|---|---|---|---|
| C1 | Captures and `mitzo-codex-protocol` | Every captured line decodes and re-encodes to the same JSON value; a method outside the pinned list decodes as unknown; the closed method list equals the schema dump | S2 | Codex capture worker (in review, pull request 51) |
| C2 | Gate evidence: experiments X1 to X5, and this document's section 4.3 updated with the route chosen | Done in substance: approvals under `untrusted` are the route (section 4.3). Left: the fixtures committed with C1, and the three gaps marked [NV] in section 4.10 (several approvals for one item, a planted rules file in the workspace, a hold of many minutes). A rules file in the Codex home is no longer a gap: X13 shows it skips the approval request, and slice C4 closes it | C1's capture driver | Codex capture worker; this document's author |
| C3 | `mitzo-codex-adapter`: protocol state, seam mapping, and a scripted stand-in binary | Fixture replays with byte-equal host lines; the same cases as the Claude adapter's fake-CLI tests (allow, deny, interrupt mid-tool, withdrawal, model failure, non-JSON output, exit mid-turn, hung process, drop ends the process); every server request the manifest does not provide for gets a typed refusal | S1, S3, C1, C2 | A Codex adapter builder |
| C4 | The Codex launch plan and manifest, with the preparation of the Codex home (section 4.2). No hook helper: route G2 is rejected. | Before each launch the home's configuration, hooks file, rules and skills are as the plan says whatever an earlier instance left, and the queue and goal databases are gone; the session cannot write those paths under the profile; a rules file planted by an earlier instance does not stop a command asking; a manifest with any approval policy but `untrusted` is refused; a golden test of the plan; suite 6 rows for Codex pass against planted configuration, hooks, rule files, instruction files and a saved login; experiments X4, X9, X11 folded in | C2, S6 | A Codex adapter builder; suites 6 to 8 builder |
| C5 | Steering, resume and cancel for Codex: the suite 4 rows, then the capabilities switched on in the manifest | The suite 4 steering and resume rows pass for Codex, or the manifest keeps them off and says why; a cancel while a command runs ends the instance, the command's marker never appears, and the operation is recorded with an unknown outcome; a cancel with nothing in flight leaves the instance up | C3; the kernel rules of section 8 | Suites 4 to 5 builder; kernel core worker |
| C6 | Codex admission: suites 1 to 8 with the Codex manifest, then experiment T1 from a terminal, then L1 | The admission table for the Codex manifest, published with the manifest's digest; L1 only after the owner approves it | C3, C4, R2, the admission crate | Suites builders; the owner for experiments T1 and L1 |

**Relay and credentials.**

| # | Slice | Observable tests | Depends on | Touches |
|---|---|---|---|---|
| R1 | The renames of section 5.6 | Each kind produces exactly its header set at the stub upstream; a provider started with a kind it does not accept refuses to start; a value whose prefix contradicts its kind is refused; the old spellings are refused | Pull request 37 | Relay builder |
| R2 | The `openai-responses` provider and the `codex-0.171.0` request profile | A captured Codex request is forwarded with only the relay's credential; each provider-reaching field and tool type is refused with the typed code, and nothing reaches the upstream; refusals are in the provider's error shape; every route asks its host | R1; C1's captures; X9 | Relay builder |
| K1 | Credential record: label, kind, expiry rule and metadata in the enrolment frame; `session.opening` carries the label and kind | Enrolment refuses an expiring kind with no expiry and a non-expiring kind with one; the label and kind are recorded and the secret is in no record or log | R1; pull request 33 | Relay builder; kernel core worker |
| K2 | Custody: the custodian's record for each label, an owner command to enrol, list and remove, the hand-over to a relay at launch, and the two reads of section 5.7 (accounts; valid choices) | Against a fake store: enrol, list, remove; the account read shows each state with its reason and never a secret; a session opened with a missing, expired or incompatible account is refused with the typed reason and starts no instance; a restart may name another account of an allowed kind | K1 | The backend's builder; the application's designer for the two reads |
| K3 | The `chatgpt-oauth` kind, by the route section 5.3 settles on | At the stub: the bearer and the account-ID header from metadata, nothing from the agent; expiry enforced; then L2 only after the owner approves it | R2, K1 | Relay builder; the owner for L2 |
| K4 | The enrolment run for a personal account (section 5.7): the vendor's sign-in driven by the custodian, reported as steps | With a scripted stand-in for the vendor's sign-in: the four steps are reported in order; a failed or abandoned sign-in stores nothing; the stored record has the declared kind and expiry; the secret is in no event | K2; for `chatgpt-oauth`, K3 | The backend's builder; the application's designer |

Order. S1, S2 and R1 are merged (pull requests 39, 40 and 37). C1 is in
review (pull request 51). The first decision point, C2, is passed: Codex needs no
hook helper, so C4 is a configuration file, a feature list and the
preparation of the Codex home. The next is experiment T1 of section 4.10,
the first Codex turn under the profile. K3, the ChatGPT subscription, is
last: the owner has put it at the end of the plan.

Not in the plan: Google Vertex, refresh of any kind, the custodian's
re-enrolment, sub-agents for Codex, route G3.

## 8. What the kernel design note needs

**Revision 20 of the note has been accepted, and it took every change in
the second table below.** That table is kept as the record of what this
design asked for. One rule this design asked for, the steer pending its
answer, revision 20 left open (`docs/kernel.md`, section 13.12), and three
things arrived too late for it. All four are asked of the next revision:

| Section of the note | Asked of the next revision |
|---|---|
| 4.6, roots | A session's configuration directory is a write root today. The part of a harness's directory that the harness reads for decisions must not be writable by the session, and is prepared by the kernel before every launch; only saved state stays writable, and nothing reads it for a decision (rule 9 of section 3.5; sections 4.2, 4.6 and 4.8). |
| 3.5 or 4.6 | What an instance announces about itself is checked against its launch plan, and a difference stops the instance (rule 10 of section 3.5). Today it is evidence for the suites only. |
| 4.6, environment | The note says a launch never tells the harness which account kind is behind the relay. With the login mode of section 3.3, one route for one kind lets the harness learn that a provider's login is in use. The note needs the same narrowing that section 5.5 states. |
| 3.5, steering | For a harness that answers every steer, a written steer with no report at its turn's end is pending its answer until the steer deadline, and no turn is admitted meanwhile; the captures show that is the order Codex produces. Revision 20 left this open: whether a steer that Codex refuses after its turn's result can be waited for (this design's section 3.3, "pending its answer"; section 4.5). |

What revision 20 took:

| Section | Change |
|---|---|
| 1, scope | "Claude Code only" becomes: Claude Code is the harness of the version 1 release gate; a second harness kind, Codex, is admitted as its own manifest when its suites pass. The existing application's Codex chats still stay where they are. |
| 2, terms | The harness term names the shared seam. The proposal term is worded for any harness: the reports a harness may make of one tool call, with Claude Code's three as the example. `refused` is added to the input states. |
| 3.5, steering | The adapter-event table gains a Codex column. A steer the harness refused is recorded discarded and does not end the instance. A session whose manifest has steering off refuses a steer. |
| 3.5, cancel | For a manifest that declares that an interrupt does not stop a running tool, a cancel while a native operation is in flight stops the instance in the cancel's own step and sends no interrupt. Such an operation is recorded `outcome_unknown`, because no report of it can arrive; queued operations and pending proposals are cancelled; the turn ends cancelled. Codex leaves an interrupted command running [capture]. |
| 4.1, launch requirements | Headed as Claude Code's; the Codex list of section 4.2 and 4.8 here is its sibling. For Claude Code: three built-in plugins load even with empty setting sources [capture, Claude], which the note's plugin row does not yet cover. |
| 4.2, in-band tools | The in-band route has now been observed on Claude Code 2.1.322: the pre-tool hook arrives before the in-band call, and the call carries the tool-use ID [capture, Claude]. That closes the note's open point on how a Mitzo tool operation is keyed. Codex's dynamic tools are the in-band route for Codex. A dynamic tool call is not preceded by an approval request, so it is the only report of that call [capture]. The session-private socket that the note defers is not needed: Codex's hooks fail open and are not used as a gate. |
| 4.3, the model connection | Credential kinds are named for the account; the provider is named for its wire API; the record shape of section 5.1; the expiry rule stated for every kind; the custodian named as the seam for refresh. |
| 4.6, admission | The suites that admit a manifest are a gate, so they must not be editable by the code they gate. The note's decision D11 protects them by code-owner review (option A, in place); running them at the pinned judging revision against a protected list (option B) is still to come. The judge takes the adapter vocabulary from a protected schema, not from the seam crate (section 6, "Where the suites sit"; section 3.2). |
| 4.6, the manifest | The manifest states its capabilities, its relay provider and request profile, and the credential kinds it may be opened with, each with its models. Admission is per manifest; a check may be n/a only for a capability declared off; an installation may hold more than one admitted manifest. A function on the manifest's list may have more than one native name, one row for each: Claude Code's sub-agent tool is named differently in its init message and in the model's tool list [capture, Claude]. The note's evidence gap on row 1b narrows: on 2.1.322, a hook allow for shell was followed by a permission request for the same tool call without the sandbox profile, and by none under it [capture, Claude]. |
| 3.5 and 3.6, sessions and commands | An open names the harness kind, the account and the model, and `session.opening` records all three. A restart may name another account of a kind the manifest allows. Two reads: the accounts with their states, and the admitted manifests with their valid choices (section 5.7). |
| 4.3, rows B2 and B3 | The report after a forward gains `limit_reached`, with a reset time when the provider gives one. |
| 9, not verified | Section 4.10's experiments. |

## 9. For the owner to decide

1. **The release gate.** Recommended and assumed above: version 1's gate
   stays Claude Code only, and Codex is admitted as a second manifest when
   its suites pass.
2. **Live run L1**, one real turn on `gpt-6-luna` on the OpenAI Platform
   API key. Not needed until the offline experiments and the terminal run
   pass. L2, on the ChatGPT subscription, is not planned for now (item 4).
3. **Codex asks for every read, in Ask and in Agent mode**, because Codex
   reads through shell, shell asks in both, and the kernel does not parse
   commands. The alternative is a
   kernel-side list of read-only commands, which the design note rejected
   for Claude Code. Recommended: accept the asks, and revisit only with
   use.
4. **The ChatGPT subscription under the kernel.** Decided for now: it
   goes to the end of the plan, and no live turn is needed. The question
   that remains for when it is taken up: it may turn out not to be
   possible without an interface OpenAI marks internal (section 5.3). If
   so: offer Codex with the API key only, or accept route C and its risk
   of breaking on a Codex update. Route C works offline; route A, which
   needs no such interface, can only be tried with the live run L2.
5. **Google Vertex**: deferred here because its one-hour tokens need
   refresh. Say if an account on Vertex is wanted sooner; it would bring
   the custodian's refresh forward.
6. **Signing in again.** With no renewal, a personal account is signed in
   again whenever its token expires: about yearly for the Claude
   subscription's long-lived token, and possibly every few days for a
   ChatGPT login [NV]. If that proves too often, the custodian's refresh
   is the answer, and it is a design of its own.
7. **API keys are enrolled at the owner's machine**, not typed into the
   application on a phone, so that a key never passes through the
   application. Personal accounts can be signed in from the phone.
8. **Where the admission suites sit** (section 6). Decided (kernel-v1
   r20, D11): protect their directory now, which is done by code-owner
   review (pull request 52), and then have the gate run them at the
   pinned judging revision against a protected list of required checks,
   which is a later slice and still open.
9. **What a known gap means** (section 6). Decided: a manifest with a
   known gap is not admitted; such a check may land on pull requests
   while it is tracked; a release needs every check to pass or a waiver
   the owner signs.

## 10. Not verified

Beyond the experiments of section 4.10:

- The findings about the Codex home (sections 4.2, 4.6 and 4.8; X12 to
  X16) are another worker's captures, reported in messages, against a
  stub and with no sandbox profile. Their fixtures are on a branch and
  not yet in a pull request. Write-protection was tried with file modes,
  not with the kernel's profile.
- Whether Codex reads an exec-policy rules file from the workspace, as it
  does from its home, is not known.
- Whether Codex runs with `memories/` read-only is not known. The
  preparation of section 4.2 write-protects it as defence in depth, with
  memories off; the three paths it depends on, and `skills/`, were
  captured read-only.
- Preparing the Codex home as section 4.2 describes has not been built or
  run. The kernel's handling of a home an agent has rearranged (links,
  renamed directories) is a requirement here, not a tested behaviour.
- For Claude Code, the self-planted row passed under the profile; its
  variant with no restart (plant, then another call in the same instance)
  has not been run.

- This document's author read the code named in section 3.1 at pull
  request 19 (`090eb8bb`), 31 (`8b7c11bf`; since merged unchanged as pull
  request 43), 38 (`f1ab4936`), 33 (`4145ca6e`) and 37 (`41f68a97`).
  Pull requests 33, 37 and 43 have since merged, 37 with the renames of
  section 5.6. Pull requests 19 and 38 are open and can change; 19 is
  being rebased onto the main branch, and its design is what section 3.1
  describes.
- The [capture] and [capture, Claude] claims are other workers'
  observations, reported in messages. Their fixtures are not yet in the
  repository.
- Pull requests 39 (`mitzo-harness`) and 40 (`mitzo-protocol-support`)
  were opened and merged while this was written, to the names agreed
  here. This document's author checked their public names against section
  3.3 and has not otherwise read their code. Where the crate and this
  document differ, the crate is what exists and this document is what
  was intended; the difference is a finding.
- The Codex binary was not inspected. Everything about Codex here is from
  its help text, its generated schema and the captures.
- The address of the ChatGPT backend and the lifetime of its access token
  are from memory of Codex's public source and are marked [NV] wherever
  they appear. The account-ID header is from the captures.
- The captures ran with no sandbox profile, against a stub that answers
  at once. Timing results (the steer race, the 95-second holds) are
  observations on that set-up.
- Nothing in this design has run under the kernel's containment profile
  with Codex as the program.
