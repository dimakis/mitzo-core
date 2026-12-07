# Merge gate

A pull request to `main` merges only when all of these hold for its exact head
commit:

| Check | Source | What it proves |
|---|---|---|
| `CI` | `.github/workflows/ci.yml` | fmt, clippy (warnings denied) and tests on macOS and Linux, conventional commits, the public-safety scan and the secrets scan all passed |
| `Rust (macos-latest)` | same | the version 1 platform built and tested, named separately so it cannot be dropped from the matrix silently |
| `Judge (default branch)` | `.github/workflows/judge.yml` | the judge named by the protected marker accepted the candidate |
| `Centaur final LGTM` | `.github/workflows/centaur-gate.yml` | the automated reviewer posted a clean final approval, with zero findings of every kind, for this head |
| Code-owner review | `.github/CODEOWNERS` | required only when protected paths change |
| Resolved threads, up to date with `main`, squash only | branch ruleset | |

## Why the reviewer status is written by a dedicated App

`Centaur final LGTM` is a commit status written by a dedicated GitHub App from a
deployment environment that only the default branch may use. The ruleset binds
the required status to that App, so a pull request cannot satisfy it by adding a
workflow that posts a status with the same name. The review-event workflow holds
no token or secret; it only wakes the default-branch writer, which re-reads every
open pull request from the API and trusts nothing in the event.

## Why the Judge runs from the default branch

See [`judge/README.md`](../judge/README.md). Because `.github/` is a protected
path, a pull request cannot add a workflow that impersonates the Judge check
without the owner's approval.

## Repository settings

The ruleset is kept as code in [`.github/rulesets/main.json`](../.github/rulesets/main.json).
`integration_id` 15368 is GitHub Actions. The `Centaur final LGTM` entry's
`integration_id` must be set to the status App's ID when the ruleset is
applied; it is `0` in the file because the ID is installation configuration,
not source.

Protected-path changes need code-owner approval. GitHub does not let an author
approve their own pull request, so when the owner is also the author, the owner
approves by merging through the ruleset's admin bypass, which is limited to pull
requests.
