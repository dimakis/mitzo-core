# Judge

Everything that decides whether a kernel change is correct lives here, and it
is a **protected path**: a change needs the owner's approval (see
`.github/CODEOWNERS` and the README).

| Path | Contents |
|---|---|
| `JUDGING_REVISION` | The marker. Names the commit whose `judge/` tree judges pull requests. |
| `run.sh` | Entry point the Judge workflow calls with the candidate checkout. Builds the runner and the candidate, then runs the scenarios. |
| `runner/` | The scenario runner (`mitzo-judge`), its own Rust workspace. See below. |
| `table-rows.txt` | The transition-table row IDs scenarios may cite. Empty until the table is accepted. |
| `scenarios/` | Conformance scenarios driven through the operation transition table. |
| `reference-model/` | Executable reference model of the transition table, with its staged scenarios, row list and planted bugs. A member of the runner's workspace. See its README. |
| `checker/` | Compares observed kernel histories with the reference model. |
| `planted-bugs/` | Known-bad kernel variants the judge must reject. |
| `waivers/` | Explicit, owner-approved exceptions, each with a reason and an expiry. |

## The marker

`JUDGING_REVISION` holds one line:

- a full 40-character commit SHA that is an ancestor of the default branch, or
- `HEAD`, meaning the default branch tip. This is the bootstrap value, used
  until the first real judge lands and the owner pins a commit.

The Judge workflow (`.github/workflows/judge.yml`) runs on `workflow_run` when a
pull request's CI completes, so its definition always comes from the default
branch. It reads the marker from the default branch, checks out `judge/` at that
revision, and runs it against the pull request's head. A separate job, which
checks out nothing, posts the result as the `Judge (default branch)` commit
status on that head. The pull request's own changes to `judge/` or to the
workflow are never used to judge it. Any other marker value fails the check.

Pull requests from forks are refused before any of their code runs, because the
Judge builds the candidate in the default branch's Actions scope. A maintainer
pushes a reviewed fork change to a branch of this repository to have it judged.

The candidate still runs on the same runner as the judge. The real judge must
run it contained, so the code under test cannot change the verdict.

## The runner

`runner/` is the scenario runner, built by `run.sh` from the judging revision
with its own pinned toolchain. It is a separate Rust workspace, so the
candidate never builds or links it, and it sits under this protected path, so
changing it needs the same approval as any other part of the judge.

It knows nothing about the table's contents:

- **Scenarios** are TOML files, `scenarios/<id>.toml`. Each cites one row ID
  from `table-rows.txt` and lists steps: an action for the adapter, an
  optional input, and an optional expectation the observation must equal. The
  format is documented in `runner/src/scenario.rs`.
- **Loading fails closed.** A scenario that cites no row or an unlisted row,
  has an unknown field, checks nothing, or is misnamed refuses the whole suite;
  so does a missing scenario directory or any file there other than
  `*.toml` and `README.md`. Every problem is reported.
- **The verdict fails closed.** A suite is conformant only when at least one
  scenario is defined and every one ran and passed. A skipped scenario, an
  adapter error or panic, a failed cleanup or a scenario with no result
  refuses the candidate.
- **Adapters** drive a candidate (`runner/src/adapter.rs`). None can drive a
  kernel yet, so any defined scenario is skipped and refuses the candidate.
- **Planted bugs** (`runner/src/planted.rs`): a harness that runs a suite
  against a correct baseline and deliberately broken candidates, and requires
  the baseline to be conformant and every planted bug to be caught by a
  scenario's expectation. It is tested against a toy store
  (`runner/src/fake.rs`); kernel planted bugs follow with the kernel adapter.

Exit codes of `mitzo-judge run`: 0 conformant (or empty with `--allow-empty`),
1 refused, 2 usage or loading error, 3 empty without `--allow-empty`.

The row-ID list may mark a row `reserved` (`S10 reserved`): it is part of the
table, but no scenario may cite it yet. `Coverage` reports which rows a set of
scenarios cites, with reserved rows apart.

**No scenarios are defined here yet.** `run.sh` passes `--allow-empty`, so the
judge passes with the explicit verdict "NOT CONFORMANCE": it proves only that
the candidate builds. The reference model and its scenarios are built section
by section in `reference-model/`, where they run against the model in CI. They
move here when a kernel adapter can drive a candidate, and `--allow-empty`
goes then.
