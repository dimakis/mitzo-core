# Merge gate

A pull request to `main` merges only when all of these hold for its exact head
commit:

| Check | Source | What it proves |
|---|---|---|
| `CI` | `.github/workflows/ci.yml` | fmt, clippy (warnings denied) and tests on macOS and Linux, the workflow policy, the public-safety scan and the secrets scan all passed |
| `Rust (macos-latest)` | same | the version 1 platform built and tested; runs only for pull requests that are not drafts, and on `main` |
| `Conventional commits` | `.github/workflows/conventional-commits.yml` | the title and commits are conventional; re-run whenever the title is edited |
| `Judge (default branch)` | `.github/workflows/judge.yml` (posted by the status App) | the judge named by the protected marker accepted the candidate |
| `Centaur final LGTM` | `.github/workflows/centaur-gate.yml` | the automated reviewer posted a clean final approval, with zero findings of every kind, for this head |
| Up to date with `main`, resolved threads, squash or rebase only | `main` ruleset | |
| Code-owner review | `protected-paths` ruleset and `.github/CODEOWNERS` | required only when protected paths change |

## Why the gate statuses are written by a dedicated App

`Centaur final LGTM` and `Judge (default branch)` are commit statuses written by
a dedicated GitHub App from a deployment environment that only the default
branch may use. The ruleset binds both required statuses to that App, so a pull
request cannot satisfy them by adding a workflow that posts a status with the
same name. **Those two settings are the boundary.**

`.github/scripts/check-status-writers.py` is a lint, defence in depth on top
of that boundary. It works from an allowlist:
- Every workflow declares its permissions, and none gives GITHUB_TOKEN
  `statuses: write`.
- Reusable workflows are refused, and no workflow-level key (such as `env`)
  refers to secrets, since every job would inherit it.
- Only the named status-writer jobs may refer to secrets in any form, set an
  environment or call the commit-status API.
- Those jobs use exactly the status-writer environment, only allowlisted
  actions, no git or clone commands, and no pull-request trigger, including
  `pull_request_target`.

CI runs it with fixture tests for the known variants. The Judge runs it from the
default branch against every candidate. A lint cannot prove every possible
workflow harmless; that is what the environment and the App binding are for.

Pull request opens, pushes and reopens targeting `main`, and review
submissions, edits and dismissals, run the `Centaur review event` workflow
(`pull_request` and `pull_request_review`). It holds no token or secret; its
completion only wakes the default-branch writer through `workflow_run`.
Review comments and manual dispatches also wake it.

The writer's status App installation is shared by every gated repository, so
its reads are budgeted:

- An event reconciles only its own pull request (about four reads). The signal
  names that pull request; for a fork, whose signal carries none, the writer
  finds it with one filtered list call. The writer trusts nothing else in the
  event.
- Only a 30-minute fallback schedule re-reads every open pull request. GitHub
  does not guarantee the schedule's interval.
- Concurrency groups are per pull request, so a newer wake replaces only an
  older wake for the same pull request, and no event can cancel the fallback.
- An unchanged verdict is never rewritten. Each status records when its reading
  started, so an overlapping older reading never overwrites a newer one.
- Success is published only if the approving report is still the latest and
  unchanged when re-read just before writing.

`Judge (default branch)` makes no reads. When GitHub refuses its one status
write for a rate limit, it waits for the limit to reset and retries, rather
than leaving the head without a verdict. Reports for one commit share a
concurrency group, so a newer run's report cancels an older one still waiting
and an older verdict never lands on top of a newer one. The writer does not use
`pull_request_target`: GitHub's default Actions policy blocks it in public
repositories. Stacked pull requests (base other than `main`) do not wake it.

## Why the Judge runs from the default branch

See [`judge/README.md`](../judge/README.md). The Judge runs on `workflow_run`
after a pull request's CI completes, so its definition comes from the default
branch. The job that builds and judges the candidate has a read-only token, no
secrets and no environment. It chooses the candidate with
`.github/scripts/judge-candidate.sh` from the default branch: for a pull
request run there is no fallback, so a missing head repository counts as a fork
and a missing head commit is refused. A separate job, which checks out nothing,
posts the status on `workflow_run.head_sha` from the judge job's result alone.
Concurrency is set on the judge job after its event filter, so a no-op run
cannot cancel the push run on `main`.

## Spending runners: CI's length and macOS

Each landing reruns CI on the latest `main`, for a single pull request or a
batch, so CI's length limits how fast they land. macOS runners are scarce and
every macOS build is cold (no caches, below). So:

- **CI** starts every job at once, on every pull-request event, and takes as
  long as its slowest job. The Linux checks are three jobs that share no build
  output: the workspace (`Rust (ubuntu-latest)`), the Judge's runner
  (`Judge runner (ubuntu-latest)`) and the Judge's sandbox, self-test and entry
  point (`Judge entry point (ubuntu-latest)`). Only `Judge log`, which reads the
  entry point's finished log, and `CI` wait for other jobs.
- **`Rust (macos-latest)`** starts with them, but only for pull requests that
  are not drafts and for pushes to `main`. Marking a draft ready for review
  runs CI again, macOS included. The `CI` job fails on every draft and on any
  failed, cancelled or skipped job, so a skipped macOS job never counts as a
  pass.
- **The cost:** until January 2027 the macOS job waited for Linux to pass. Now a
  head that fails on Linux, or is replaced by a newer push before Linux ends,
  spends a macOS runner as well: about 6 minutes for a failure, less for a
  replaced head, whose runs are cancelled. GitHub runs at most 5 macOS jobs at
  once for the account, so when several pull requests run together the required
  macOS job can wait for a runner.
- **The Judge** judges a pull request only when its CI concluded success.
  Otherwise the report job posts `Judge (default branch)` as failure, "CI not
  green" or "Superseded" when CI was cancelled by a newer push, so no head keeps
  a stale or missing verdict. Pull-request runs share one concurrency group per
  pull request, so a newer head cancels an older head's Judge, and a cancelled
  Judge also posts failure ("Superseded"). The `supersede` job joins that group
  when CI did not succeed, because a job skipped by its `if` never joins one.
- **`Services on macOS`** (`services-macos.yml`) runs the services process's
  tests on macOS, where it runs for the owner. It starts only for pull requests
  that are not drafts, and for pushes to `main`, that change `apps/services`, a
  crate the program is built from or the workspace's build inputs. It is not a
  required check and not part of `CI`, so a failure there does not stop the
  Judge.

Work on drafts: iterate on the Linux jobs and local tests, and mark the pull
request ready only when the head is final.
`.github/scripts/check-runner-economy.py` keeps the workflows in this shape,
and `test-runner-economy.py` runs the report and `CI` steps as written. Both run
in CI's `Workflow policy` job.

The Judge builds the pull request's code in the default branch's Actions scope.
Two rules follow: pull requests from forks are not judged automatically (a
maintainer pushes the reviewed change to a branch here), and no workflow
restores an Actions cache, so code under review has no cache to poison. CI's
`Workflow policy` job enforces the second rule.

## Landing several pull requests together

An ordinary pull request lands with a squash merge. Landing them one at a time
costs a full run of every check for each, so approved pull requests can land
together, as a **batch**:

- A batch is an ordinary pull request. Its branch is the tip of `main` plus one
  commit for each member, with exactly the files its squash merge would give.
- Each member has already passed every check, with a clean final review and
  resolved threads, at the head that goes in. The batch itself then passes every
  check in the table above.
- It lands with a **rebase merge**, which keeps one commit for each member. A
  squash merge would turn them into one. Rebase is kept for batches by practice,
  not by GitHub, which would accept it for any pull request that passes. So
  every commit of a pull request is checked as if it could land: its subject by
  `Conventional commits`, and what it adds by the secrets scan and the
  public-safety scan, even when a later commit removes it again.
- The `main` ruleset requires the batch to be up to date, so the files on `main`
  afterwards are exactly the files that were tested. Only the whole batch is
  tested: a commit in the middle of one was not tested by itself.
- If a batch fails, nothing lands. Its members go again in smaller batches, and
  singly in the end.
- A change to a protected path never joins a batch, nor does any change under
  `judge/`, which must land before what it is to judge.

GitHub shows a member as closed, not merged. Its closing comment names its
commit on `main`, and that commit names the pull request and the approved head.

## Repository settings

Two rulesets are kept as code in [`.github/rulesets/`](../.github/rulesets/):

- **`main`**: pull request required, the five checks above, strict up-to-date,
  resolved threads, squash or rebase only, linear history, no deletion or
  force-push. It has **no bypass**, so nobody can merge without every check passing.
- **`protected-paths`**: code-owner review. Its only bypass is the repository
  admin role, for pull requests.

GitHub does not let an author approve their own pull request. When the owner
authors a protected-path change, the owner approves it by merging with the
`protected-paths` bypass. That bypass skips only code-owner review; the `main`
ruleset still requires every check.

`integration_id` 15368 is GitHub Actions. The `Judge (default branch)` and
`Centaur final LGTM` entries' `integration_id` must be set to the status App's
ID when the ruleset is applied; they are `0` in the file because the ID is
installation configuration, not source.
[`scripts/admin/provision.sh`](../scripts/admin/provision.sh) applies both
rulesets with the ID filled in, along with the App's variables, environment
and key (see the README, "Admin setup").

Public-safety exemptions are listed in `.github/public-safety-allowlist.tsv`, a
protected path, each with a required reason.
