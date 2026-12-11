# Stream-json fixtures

Captured from Claude Code **2.1.322**, started as

```text
claude -p --input-format stream-json --output-format stream-json --verbose --model claude-haiku-5-5 [scenario arguments]
```

against a stub Messages API on loopback. No model was called. Re-capture with
`crates/claude-protocol/scripts/capture-fixtures.sh`; the driver is
`examples/capture.rs`.

Each scenario directory holds:

| File | Contents |
|---|---|
| `stdin.jsonl` | Every line the host wrote, in order. Encoded by this crate, except the deliberately broken line in `malformed_input`. |
| `stdout.jsonl` | Every line Claude Code wrote, in order, unchanged apart from the placeholders below. |
| `scenario.json` | What the scenario does, Claude Code's exit code after the host closed stdin, and its stderr. For the `steer_*` scenarios also `model_requests`: for each request the stub received, the roles and content-block types of its messages, with the start of any text. |

## Placeholders

The repository's public-safety check refuses committed UUIDs and 16- or
32-digit hex identifiers, and the capture's paths name the machine. So the
capture replaces, consistently within a scenario (stdin and stdout share one
table):

| Placeholder | Was | The tests restore it as |
|---|---|---|
| `@uuid:N@` | a UUID (session ids, message uuids, Claude Code's request ids) | `0000000N-0000-4000-8000-00000000000N` (hex) |
| `@hexK:N@` | a K-digit hex identifier | N in K hex digits |
| `/fixture` | the scenario's own directory (home, config, temp and work) | unchanged |
| `-fixture` | the same path as Claude Code spells it in transcript folder names | unchanged |

## Scenarios

| Scenario | Host does | Exercises |
|---|---|---|
| `plain` | initialize, two prompts | `system/init` per turn, text replies, success results |
| `tool_use` | one prompt, Bash allowed by `--allowedTools` | `tool_use`, `tool_result`, a two-call turn |
| `permission_allow` | `--permission-prompt-tool stdio`, allows the `can_use_tool` | `can_use_tool` and an allow answer |
| `permission_deny` | the same, denies | a deny answer and the refused tool result |
| `hook_allow` | registers a `PreToolUse` hook in `initialize`, answers allow | `hook_callback` and its answer |
| `hook_deny` | the same, answers deny | a hook deny and the refused tool result |
| `interrupt` | interrupts while the reply streams | the interrupt receipt, an aborted assistant message, `error_during_execution` |
| `interrupt_then_prompt` | the same, then another prompt | a second turn in the same process |
| `interrupt_running_tool` | interrupts while an allowed `sleep 20` runs, then another prompt | an interrupted tool result and a second turn |
| `interrupt_pending_permission` | interrupts while a `can_use_tool` is unanswered | `control_cancel_request` |
| `api_error` | the stub answers HTTP 400 | a synthetic assistant message with `error`, a success result with `is_error` |
| `max_turns` | `--max-turns 1` and a tool call | `error_max_turns` |
| `control` | `set_permission_mode` valid and invalid, an unknown subtype, a request withdrawn with `control_cancel_request`, `keep_alive` | control success and error answers, `system/status`, host cancels |
| `partial_messages` | `--include-partial-messages`, a reply with a thinking block then text | `stream_event`, `thinking` blocks |
| `api_retry` | the stub answers 529 once, then succeeds | `system/api_retry` |
| `malformed_input` | writes a line that is not JSON | what Claude Code does with it |
| `steer_during_tool` | a prompt that runs `sleep 4`, then a second user message while it runs | a steer taken into the running turn |
| `steer_during_tool_no_replay` | the same without `--replay-user-messages` | which signals need that flag |
| `steer_during_model_request` | a second user message while the reply streams | a steer that waits and becomes its own turn |
| `steer_before_result` | a second user message after the reply's content is complete and before the turn's result | the same, at the last moment |
| `steer_then_interrupt` | a second user message while an allowed `sleep 20` runs, then an interrupt | `still_queued`, a cancelled prompt, and the steer's own turn |

## What 2.1.322 did

Observations from these runs, asserted by `observed_behaviour_of_2_1_322` in
`tests/fixtures.rs` so that a re-capture that changes them fails:

- `system/init` is sent at the start of every turn, not when the process
  starts. Before the first prompt only the `initialize` answer arrives.
- An interrupt ends the turn with `error_during_execution`
  (`terminal_reason` `aborted_streaming` or `aborted_tools`). **The process
  stays up and runs the next prompt**, both when the reply was streaming and
  when a Bash command was running. The interrupt's answer can arrive before
  the turn's last messages and its result.
- A `can_use_tool` still unanswered at an interrupt is withdrawn with
  `control_cancel_request`, and its tool result reads as a user rejection.
- An interrupted running command's tool result says the call was stopped
  while running and may have run in part or in full.
- A failed model request ends with a `success` result whose `is_error` is
  true, after a synthetic assistant message (model `<synthetic>`) carrying
  `error`.
- A line on stdin that is not JSON ends the process with exit code 1; stderr
  says `Error parsing streaming input line`.
- After stdin closes, the exit code is 1 when the last turn ended in an error
  and 0 otherwise.
- The `initialize` answer carries `hook_on_failure_supported: true`.
- A `set_permission_mode` that the host withdraws with `control_cancel_request`
  straight after sending it is still answered with success and applied.
- An overloaded (529) model request is retried after a `system/api_retry`,
  and the turn then succeeds.
- With `--include-partial-messages`, a block's `stream_event` lines come
  before the `assistant` message for that block.

### A user message written while a turn is running (a steer)

Asserted by `steer_behaviour_of_2_1_322`. In the steer scenarios every
prompt carries a `uuid` the host chose. They run with
`--replay-user-messages --setting-sources project,local --strict-mcp-config
--permission-mode dontAsk`, and with either no tool at all (`--tools ""`) or
only Bash and one exact allowed command (`--tools Bash
--allowedTools="Bash(sleep 4)"`). The same scenarios can run against a real
model, so the model is given as little as they need.

- **Every input that carries a `uuid` is reported by that uuid** in
  `command_lifecycle` messages (typed as `CommandLifecycle`): `queued`, then `started`, then `completed`
  or `cancelled`. An input with no `uuid` gets none of them. They do not
  depend on `--replay-user-messages`; that flag adds an echo of the input
  (`isReplay: true`) just before `started`.
- **A steer written while a tool runs joins the running turn.** It is
  `started` after the tool's result and `completed` before the turn's one
  result. The next model request carries it, as a note that the user sent
  a new message while the model was working. The result still names the
  first prompt in `user_message_uuid`.
- **A steer written while the reply streams, or after its content and
  before the result, does not join the turn.** The turn ends with its own
  result. Claude Code then starts a turn for the steer by itself: the
  steer's `started`, a `system/init`, and a result whose
  `user_message_uuid` is the steer's.
- **An interrupt does not drop a queued steer.** The interrupt's answer
  lists it in `still_queued`, the interrupted prompt's lifecycle ends
  `cancelled`, and the steer then runs as a turn of its own.
- **`queued_turn_count` on a result was 0 every time**, including on
  results written while a steer was queued. It is not a signal.
- Every assistant message and result names the input its turn belongs to
  in `user_message_uuid`, except the assistant message that follows a
  steer taken into a turn, which names none.

`crates/claude-protocol/scripts/trace-fixture.py` prints any scenario as one
line for each message, which is the quickest way to read these.

`crates/claude-protocol/scripts/steer-real-model.sh` runs the four steer
scenarios once against the real model, for comparison with these
fixtures. **It makes real model requests** on the login of the shell that
runs it, so it is run by hand and never in CI. It stops at once if a turn
does not say it is on a login, or if any turn or reply names another model. A real model cannot be
made to pause, so there `steer_before_result` is a race that the steer
may lose.

Output `keep_alive` does not occur in these runs (Claude Code sends it during
long control requests); a unit test in `src/codec.rs` covers its shape.

## Redaction

Identifiers are replaced only inside JSON strings, so numbers are never
touched. Lines that are not JSON (stderr, the broken input line) are redacted
throughout. The capture script marks the new fixtures with
`git add --intent-to-add` before running the public-safety check, which scans
tracked files only.
