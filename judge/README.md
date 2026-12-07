# Judge

Everything that decides whether a kernel change is correct lives here, and it
is a **protected path**: a change needs the owner's approval (see
`.github/CODEOWNERS` and the README).

| Path | Contents |
|---|---|
| `JUDGING_REVISION` | The marker. Names the commit whose `judge/` tree judges pull requests. |
| `run.sh` | Entry point the Judge workflow calls with the candidate checkout. Currently a stub. |
| `scenarios/` | Conformance scenarios driven through the operation transition table. |
| `reference-model/` | Executable reference model of the transition table. |
| `checker/` | Compares observed kernel histories with the reference model. |
| `planted-bugs/` | Known-bad kernel variants the judge must reject. |
| `waivers/` | Explicit, owner-approved exceptions, each with a reason and an expiry. |

## The marker

`JUDGING_REVISION` holds one line:

- a full 40-character commit SHA that is an ancestor of the default branch, or
- `HEAD`, meaning the default branch tip. This is the bootstrap value, used
  until the first real judge lands and the owner pins a commit.

The Judge workflow (`.github/workflows/judge.yml`) runs on `pull_request_target`,
so its definition always comes from the default branch. It reads the marker from
the default branch, checks out `judge/` at that revision, and runs it against the
pull request's head. The pull request's own changes to `judge/` or to the
workflow are never used to judge it. Any other marker value fails the check.

The stub only proves the candidate builds. It is not conformance.
