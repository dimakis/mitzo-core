# App-server fixtures

Captured from Codex CLI **0.171.0** (the native binary of
`@openai/codex@0.171.0`), started as

```text
codex app-server [scenario arguments]
```

with its own `CODEX_HOME` whose `config.toml` sets `model = "gpt-6-luna"` and
a model provider pointing at a stub Responses API on loopback, with a stand-in
key in the environment. **No model was called.** The stub is also every
session's HTTP(S) proxy and answers each `CONNECT` with 403, so every request
Codex makes is recorded and none leaves the machine. Each session's working
directory is its own git root, so no instructions are loaded from directories
above it.

Re-capture with `crates/codex-protocol/scripts/capture-fixtures.sh`; the
driver is `examples/capture.rs`. The script also regenerates
`schema/0.171.0.json` from `codex app-server generate-json-schema`.

Each scenario directory holds:

| File | Contents |
|---|---|
| `stdin.jsonl` | Every line the host wrote, in order, for every Codex process of the scenario. Encoded by this crate and checked with `WireMessage::checked_line`, except the deliberately broken line in `malformed_input`. |
| `stdout.jsonl` | Every line Codex wrote, in order, unchanged apart from the placeholders below. |
| `scenario.json` | What the scenario does; `runs` (lines and exit code of each process, in order: `resume` and `resume_bare` start Codex twice); stderr; `observed` (what the driver saw beyond the lines, such as whether a command's file exists); `other_requests` (every request Codex made besides the model call). |

## Placeholders

As for the Claude Code fixtures (`mitzo_protocol_support::fixtures`):

| Placeholder | Was | Restored as |
|---|---|---|
| `@uuid:N@` | a UUID (thread, turn and item ids, installation id) | a UUID of the same shape |
| `@hexK:N@` | a K-digit hex identifier | N in K hex digits |
| `/fixture` | the scenario's directory | unchanged |
| `/codex-bin` | the directory of the Codex binary | unchanged |
| `127.0.0.1:STUB` | the stub's port | unchanged |
| `fixture-host` | the machine's names | unchanged |
| `{{STUB_JWT}}` | the capture's stand-in JWT (`auth_chatgpt_jwt`, `auth_chatgpt_custom_provider`) | a JWT-shaped value built at run time (`tests/common`) |

The driver refuses to write a fixture that still names the machine.

The stand-in JWT is unsigned (`alg: none`), with stand-in claims and the
signature `stub-signature`; it is not a credential. It is stored as a
placeholder because the repository's secret scan refuses every token-shaped
value. Apart from that placeholder, these files are the capture's bytes.

## Scenarios

The C-numbers are the questions of the harness and accounts design they
answer.

| Scenario | Host does | Exercises |
|---|---|---|
| `plain` | two text turns | thread, turn and item notifications, `item/agentMessage/delta` |
| `reasoning` | a turn whose reply starts with a reasoning item | the `reasoning` item |
| `tool_never` | `approvalPolicy: never`, a command | a `commandExecution` with no approval |
| `approval_accept` / `_decline` / `_cancel` | C1: `untrusted`, the approval answered accept / decline / cancel | `item/commandExecution/requestApproval`, `serverRequest/resolved`, declined items, an interrupted turn |
| `approval_refused` | the approval answered with a JSON-RPC error | `ErrorResponse::refuse` |
| `approval_safe_command` | C1: `untrusted`, `ls` | whether a command Codex classes as safe is asked |
| `approval_on_request` | `on-request`, a command | no approval |
| `approval_granular` | C3: a granular policy (needs `experimentalApi`) | a command, `ls` and a patch |
| `sandbox_external` | C4: turn `sandboxPolicy` `externalSandbox` | approvals under an external sandbox |
| `file_change_accept` / `_decline` / `_outside` | C3: `apply_patch` inside, inside, outside the work directory | `item/fileChange/requestApproval`, `fileChange` items |
| `hook_untrusted` | C2: a `PreToolUse` command hook in `hooks.json`, not trusted | `hooks/list` |
| `hook_allow` / `_deny` / `_fail` / `_hang` | C2: the hook trusted through `config/batchWrite`, exiting 0 / 2 / 1 / hanging past its 2 s timeout; a safe command, a command, a patch and a dynamic tool | `hook/started`, `hook/completed` |
| `dynamic_tool` / `_refused` / `_unanswered` | C5: a tool the host declares on `thread/start`, called and answered / refused / left unanswered then interrupted | `item/tool/call`, `dynamicToolCall` items |
| `hold_approval` / `hold_tool_call` | C1/C5: a command approval / tool call left unanswered for 95 s, then the turn interrupted | how long Codex waits |
| `steer_during_tool` / `_during_stream` / `_after_content` | C6: `turn/steer` with `clientUserMessageId` while a command runs / the reply streams / after the reply's content | steers taken into the running turn |
| `steer_race` | C6: `turn/steer` 0 to 9.5 ms after the stub ended its response, 20 times | the order of the steer's answer and `turn/completed` |
| `steer_stale_turn` / `steer_idle` | a steer naming another turn / with no turn running | the refusals |
| `turn_start_while_active` | `turn/start` while a turn runs | what a second `turn/start` does |
| `interrupt_streaming` / `_running_tool` / `_pending_approval` | C7: `turn/interrupt` while the reply streams / a command runs / an approval is unanswered, then another turn | interrupted turns; whether the command is stopped |
| `resume` | C8: SIGKILL mid-command, a new process, `thread/resume` with the settings, a command | resume after a crash |
| `resume_bare` | C8: a thread started `never`, then `thread/resume` with only the thread id, then a command | which settings a resumed thread keeps |
| `resume_tampered_rollout` / `_state` / `resume_tampered` | Saved state: a thread started `untrusted`, its rollout / state-database row / both edited to claim `never`; a bare resume and a command (both: also a resume sending the gate settings) | which saved copy a resume trusts, and whether sent settings override it |
| `resume_goal` / `resume_queue` | Saved state: a goal set / an input queued, the process killed, then a resume sending the gate settings | turns started with no request |
| `hook_trust_persists` | Saved state: a hook trusted in one session, then a new session | whether trust is saved |
| `hook_permission_allow` | a trusted `PreToolUse` hook answering `permissionDecision: allow`, under `untrusted` | whether a hook can replace the approval |
| `resume_execpolicy_amendment` / `resume_accept_for_session` | Saved state: `touch` accepted with an exec-policy amendment / for the session; asked again in the session, and after a restart and a resume sending the gate settings | which decisions are saved, and whether they skip the gate |
| `planted_rules_file` | Saved state: a rules file allowing `touch` written into the Codex home before the session | whether a planted rule skips the gate |
| `resume_goal_feature_off` / `resume_goal_db_deleted` | A goal saved, the process killed, then `features.goals = false` / `goals_1.sqlite*` deleted, and a resume sending the gate settings | what stops a saved goal |
| `resume_queue_no_experimental` / `resume_queue_db_deleted` | An input queued, the process killed, then a session without the experimental API / `queue_1.sqlite*` deleted, and a resume sending the gate settings | what stops a saved queue entry |
| `live_rules_file` / `live_hooks_file` / `live_config_edit` | A rules file / a hook and its trust / `approval_policy = "never"` written while the session is live; a command in a new turn | whether a live edit takes effect without a restart |
| `home_writes` / `config_readonly` | A turn with a command, a restart and a resume with a command; the second with `rules/`, `hooks.json` and `config.toml` read-only | every path Codex writes under its home, and whether it tolerates read-only configuration |
| `skills_readonly` / `skills_readonly_from_start` | A skill planted in `skills/`; a turn, then `skills/` read-only and a new launch / `skills/` read-only before the first launch | whether a planted skill reaches the prompt, and whether Codex tolerates a read-only `skills/` |
| `skills_include_instructions_off` / `skills_search_off` | The planted skill with `skills.include_instructions = false` / `features.skill_search = false` | which setting keeps skills out of the prompt |
| `memories_default` / `memories_on` | Memories planted under `memories/` with the feature at its default / on (the control) | whether a planted memory reaches the prompt |
| `memories_db_planted` | Rows carrying a marker written into `memories_1.sqlite` (`stage1_outputs`) with memories off, then a launch and a turn | whether planted memory rows reach the prompt |
| `resume_goal_queue_db_deleted` | A goal and a queued input saved, the process killed, `goals_1.sqlite*` and `queue_1.sqlite*` deleted together, then a resume sending the gate settings | the launch plan's deletion, both at once |
| `network_default` / `network_minimal` | C9: a turn with default features / with the features that make requests turned off | `other_requests` |
| `auth_api_key_env` | C10a: the provider's key from the environment | the model request's headers |
| `auth_chatgpt_tokens` / `_jwt` | C10b: `account/login/start` `chatgptAuthTokens` with a token that is not a JWT / an unsigned stand-in JWT, built-in provider, `chatgpt_base_url` on the stub | where requests go |
| `auth_chatgpt_custom_provider` | C10b: the stand-in JWT with a custom provider that has `requires_openai_auth` | the model request's headers |
| `account_api_key` | `account/read`, `account/login/start` `apiKey`, `account/read` | the API key account |
| `unrequested_goal` / `_goal_disabled` / `_queue` | C11: `thread/goal/set` with goals on / off, `thread/queue/add`, on an idle thread | turns the host did not start |
| `api_error` / `api_retry` | the model request fails with 400 / with 500 once | `error` with `willRetry`, a failed turn |
| `malformed_input` | writes a line that is not JSON | what Codex does with it |
| `unknown_method` | a method Codex does not have | the JSON-RPC error |

## What 0.171.0 did

Observed in these captures, and asserted by `observed_behaviour_of_0_171_0`
in `tests/fixtures.rs` so that a re-capture that changes them fails. They are
observations against a stub model, not kernel rules.

- **Approvals (C1).** Under `untrusted`, Codex asks before every command,
  `ls` included, and before every `apply_patch`, inside or outside the work
  directory. Nothing happens before the answer. `accept` runs it; `decline`
  leaves the item `declined` and the turn goes on; `cancel` interrupts the
  turn; a JSON-RPC error answer leaves the item `failed`, nothing runs and
  the turn goes on. Under `on-request`, and under a granular policy with
  every flag on, a command with sandbox `danger-full-access` runs without
  asking. An `externalSandbox` turn policy asks as `untrusted` does.
- **Codex's own sandbox cannot start inside another** (seen while preparing
  these captures, not in a fixture): with `workspace-write` inside an already
  sandboxed process, every command fails with `sandbox-exec: sandbox_apply:
  Operation not permitted`. The fixtures therefore run with
  `danger-full-access`.
- **Hooks (C2).** A hook in `hooks.json` runs only once trusted: the
  app-server ignores `-c bypass_hook_trust=true` (it says so in a
  `configWarning`); trust is `hooks.state."<key>".trusted_hash` set to the
  hook's `currentHash` from `hooks/list`. A trusted `PreToolUse` hook runs
  before every tool kind (shell commands as `Bash`, `apply_patch`, dynamic
  tools), before the effect. Exit 2 blocks the tool. **Exit 1 and a timeout
  fail open**: the tool runs.
- **Dynamic tools (C5).** Declared on `thread/start` (experimental API),
  called with `item/tool/call` whose `callId` is the model's call id. No
  approval is asked, under `untrusted` too.
- **Unanswered server requests.** A command approval and a dynamic tool call
  left unanswered for 95 s: Codex sent nothing, and the turn was still
  running until interrupted. No setting for a timeout was found. A longer
  hold needs a longer runner (`HOLD_UNANSWERED` in the driver).
- **Steers (C6).** A steer while a command runs, while the reply streams or
  after its content is taken into the running turn (its answer names the
  turn). A steer naming another turn, or with no turn running, is refused
  with -32600. A second `turn/start` while a turn runs returns the running
  turn. In `steer_race`, steers written at the end of a turn were either
  accepted, answered before `turn/completed`, or refused (`no active turn to
  steer`), answered after it. No refusal arrived before the turn's
  completion.
- **Interrupts (C7).** `turn/interrupt` ends the turn as `interrupted` and the
  process takes the next turn. **A running command is not stopped**: in
  `interrupt_running_tool` the command finished after the interrupt. An
  approval unanswered at the interrupt is withdrawn; a late accept runs
  nothing.
- **Resume (C8).** After SIGKILL mid-command, a new process resumes the
  thread. **Settings re-sent with `thread/resume` replace the thread's**:
  in `resume` the thread was started `never`, resumed with `untrusted`, and
  the next command was asked. **A bare resume keeps the thread's own
  policy**: in `resume_bare` the thread was started `never` (not the
  default), resumed with only its id, reported `never`, and the next
  command ran without asking. So a host must re-send its gate settings on
  every resume. No turn started unasked after a resume.
- **Other requests (C9).** With default features and the custom provider,
  Codex tried `github.com`, `api.github.com` and `chatgpt.com` (refused; the
  turn was unaffected). With the features listed in `network_minimal`'s
  `config` turned off, it made no request besides the model call.
- **Accounts (C10).** A custom provider with `env_key` sends
  `Authorization: Bearer <key>` to `{base_url}/responses`.
  `chatgptAuthTokens` needs the experimental API and refuses a token that is
  not a JWT. With the built-in provider, the ChatGPT account's other
  requests follow `chatgpt_base_url`, but the model request goes to
  `chatgpt.com` (and opens a Responses WebSocket first). A custom provider
  with `requires_openai_auth = true` sends the model request to its own
  `base_url`, with `Authorization: Bearer <access token>` and
  `chatgpt-account-id`.
- **Unrequested turns (C11).** `thread/goal/set` on an idle thread makes
  Codex start turns by itself, one after another, until the goal is cleared
  (51 turns for one requested, against the stub). With `features.goals =
  false` the request is refused. `thread/queue/add` on an idle thread starts
  a turn.
- A line on stdin that is not JSON is ignored: no answer, and the session
  goes on. A method Codex does not have gets -32600.
- `api_retry`: a 500 (once) is retried without any notification, and the
  turn completes. `api_error`: a 400 ends the turn `failed`, after an
  `error` with `willRetry: false`. (`auth_chatgpt_tokens` shows `error`
  with `willRetry: true` while Codex retries a refused connection.)

## Saved state: what the Codex home decides

Asserted by `saved_state_observed_in_0_171_0`. Everything here lives in the
session's own Codex home, which an agent that can write there can change;
what Codex acts on from it without a request is a way around the host's
gate.

- A saved thread's policy is in its rollout (`turn_context` and
  `thread_settings_applied`) and in `state_5.sqlite` (`threads`). **A bare
  resume trusts the rollout**: edited to `never`, the resumed thread
  reports `never` and runs a command unasked. The database row alone
  changes nothing. **A resume that sends the gate settings overrides
  both.**
- **A saved goal** (`goals_1.sqlite`) **and a saved queue entry**
  (`queue_1.sqlite`) **start turns after a resume**, even one that sends the
  gate settings, with no `turn/start` from the host.
- **Hook trust is saved** (`config.toml`, `hooks.state`) and holds in the
  next session. A hook answering `permissionDecision: allow` does not
  replace the approval request.
- **An exec-policy amendment is saved** as `rules/default.rules`, and a
  matching command then runs under `untrusted` with no approval request,
  in the session and after a restart and a resume that sends the gate
  settings. **A rules file planted in the home has the same effect** with
  no amendment ever granted. Accept-for-session is not saved.

## Protecting the Codex home

Asserted by `protecting_the_codex_home_in_0_171_0`.

- **A saved goal** is stopped by `features.goals = false` in `config.toml`,
  or by deleting `goals_1.sqlite`, `-shm` and `-wal`. **A saved queue entry**
  is not stopped by a session without the experimental API; deleting
  `queue_1.sqlite`, `-shm` and `-wal` stops it. Resume works after either
  deletion.
- **Live rules and hook edits do not take effect in the running session**:
  a rules file allowing the command, and a hook in `hooks.json` with its
  trust written to `config.toml` (listed as trusted, never run), both left
  the next turn's command asked (hook not run). Both take effect at the
  next launch (`planted_rules_file`, `hook_trust_persists`; see Saved
  state).
- **A live `config.toml` edit does not weaken a thread whose policy was
  sent explicitly** (`live_config_edit`): the thread was started with
  `approvalPolicy: untrusted`, and after `approval_policy = "never"` was
  written to `config.toml` the next turn's command was still asked. The
  explicit setting overrides `config.toml` whether or not Codex reloads
  it, so this does not show that the edit is ignored. That a
  `config.toml` `approval_policy` takes effect at a later launch was not
  captured. The launch plan does not depend on either: it sends the gate
  settings on every `thread/start` and `thread/resume` (X12).
- **Codex runs and resumes with `rules/`, `hooks.json` and `config.toml`
  read-only**, and never writes them in a normal turn. In a first turn it
  creates `.sandbox_migration`, `.tmp/`, `installation_id`, `sessions/`,
  `skills/` (its bundled system skills, which it reads into the prompt),
  `thread-writer-locks/` and the databases `goals_1`, `logs_2`,
  `memories_1`, `queue_1`, `state_5` and `thread_history_1` (`.sqlite`,
  `-shm`, `-wal`); a resume writes `.tmp/`, `sessions/` and the databases.
  The full lists are in the two scenarios' `scenario.json`.

## Prompt content from the Codex home

Asserted by `prompt_content_from_the_codex_home_in_0_171_0`. The stub
records which planted markers each model request carries.

- **A skill planted in `skills/` reaches the prompt** (the
  `<skills_instructions>` developer message), whether `skills/` is writable
  or read-only. **Codex runs with `skills/` read-only**, both after it has
  installed its bundled skills and when it never could (the directory held
  only the planted skill).
- **`skills.include_instructions = false` keeps every skill out of the
  prompt**, the planted one included. `features.skill_search = false` does
  not.
- **A memory planted under `memories/`** (`memory_summary.md`, `MEMORY.md`,
  `raw_memories.md`) **stays out of the prompt with memories at their
  default (off)**; with `features.memories = true` and
  `memories.use_memories = true` (the control) it reaches the prompt.
- **Rows planted in `memories_1.sqlite`: unverified.** With memories off,
  a hand-written `stage1_outputs` row carrying a marker reached no model
  request (`memories_db_planted`). There is no memories-on positive
  control showing such a row ever reaches a prompt, so this is a negative
  observation only: it may mean the planting is ineffective rather than
  that memories off keeps the rows out.
- Deleting the goal and queue databases **together** before a launch:
  resume works and no turn starts unasked (`resume_goal_queue_db_deleted`).

## Observed and read from the schema only

Every typed message is checked against the pinned schema by
`typed_objects_require_exactly_the_schemas_required_members` in
`tests/properties.rs`: removing a required member is refused, removing an
optional one is not.

- **Observed live (in these fixtures):** the client requests `initialize`,
  `thread/start`, `thread/resume`, `turn/start`, `turn/steer`,
  `turn/interrupt`, `account/read` and their answers; the server requests
  `item/commandExecution/requestApproval`, `item/fileChange/requestApproval`
  and `item/tool/call` and the host's answers; the notifications `error`,
  `thread/started`, `thread/status/changed`, `turn/started`,
  `turn/completed`, `item/started`, `item/completed`,
  `serverRequest/resolved`, `hook/started`, `hook/completed`; the items
  `userMessage`, `agentMessage`, `reasoning`, `commandExecution`,
  `fileChange`, `dynamicToolCall`.
- **Read from the schema only (hand-built examples in the test):** the
  server requests `item/tool/requestUserInput`,
  `mcpServer/elicitation/request`, `item/permissions/requestApproval`,
  `account/chatgptAuthTokens/refresh`, `attestation/generate`,
  `applyPatchApproval`, `execCommandApproval` and their answers; the
  notification `thread/closed`; the `mcpToolCall` item; the account kinds
  and thread statuses no capture produced. The coverage check counts every
  typed variant of a union, not only the union.
