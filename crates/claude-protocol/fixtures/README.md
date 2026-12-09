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
| `scenario.json` | What the scenario does, Claude Code's exit code after the host closed stdin, and its stderr. |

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
| `control` | `set_permission_mode` valid and invalid, an unknown subtype, `keep_alive` | control success and error answers, `system/status` |
| `malformed_input` | writes a line that is not JSON | what Claude Code does with it |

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
