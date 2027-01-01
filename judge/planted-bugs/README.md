# judge/planted-bugs

Part of the judge, which is not code-owned: a change goes in its own pull request and merges after the normal gate (see `judge/README.md`). Known-bad kernel variants the judge must reject.

Each `<id>.toml` is one kernel that is wrong in one known way:

| Field | Meaning |
|---|---|
| `format` | `1` |
| `id` | The file's name, without `.toml` |
| `title` | What is wrong, and the rule it breaks |
| `file` | The kernel source file, under `crates/` |
| `find` | The exact text to change. It must be there once |
| `replace` | What it becomes. It must build without warnings |
| `caught_by` | The scenarios that must catch it. They must pass on the real kernel |

`../kernel-adapter/tests/kernel.rs` builds each one from a copy of the sources
and runs it. The rule that the real kernel passes and every planted bug is
caught by a scenario's expectation is in `../runner/src/planted.rs`. See
`../kernel-adapter/README.md` for what happens when a kernel change moves the
text.
