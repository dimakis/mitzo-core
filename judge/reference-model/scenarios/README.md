# judge/reference-model/scenarios

Protected path. Language-neutral scenarios, one `<id>.toml` file each, citing
a row ID from `../table-rows.txt`. The file format and loading rules are the
runner's (`../../runner/src/scenario.rs`); the action vocabulary and the
witness and record strings are in `../README.md`.

They pass on the reference model, and each planted bug in `../src/fault.rs`
fails at least one of them. They move to `judge/scenarios/` when a kernel
adapter exists (see `../README.md`).

Scenario IDs start with the area they test: `op-` for section 3.2, `pol-`
for section 3.11, and for section 3.5 `turn-`, `steer-`, `session-`,
`launch-`, `cmd-` (the command table), `open-` (opening a session from inside
another) and `origin-`. Recovery (section 3.3) is `restart-`; the
failed-write traces of section 3.10 are `f1-` to `f5-`, with
`failed-write-` and `torn-step-` for the rules they rest on.
