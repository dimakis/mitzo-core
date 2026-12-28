# Agent instructions

Read [README.md](README.md) first: what this repository is, the version 1 scope,
the layout and the protected-path rule.

## Rules

- **Protected paths: the containment boundary.** Do not change `contract/`,
  `schemas/`, `.github/`, the judge's waivers and judging marker
  (`judge/waivers/`, `judge/JUDGING_REVISION`) or the admission suites
  (`crates/admission/`, the suite rows in `crates/containment/tests/` and
  the files they rely on; the full list is in `.github/CODEOWNERS`) as a
  side effect of kernel work. Such a change goes in its own pull request,
  says why in the description, and waits for the owner's approval. The rest
  of `judge/` is not code-owned, but a change to it still goes in its own
  pull request and merges only after the normal gate. Never weaken a scenario, checker, schema, suite or gate to make a
  kernel change pass. (The owner narrowed protection to the containment
  boundary on 2026-12-22.)
- **The judge is not yours to pick.** The Judge check uses the revision named by
  `judge/JUDGING_REVISION` on the default branch. Do not try to change which
  judge your pull request runs against.
- **The public copy of the kernel contract changes only by a copy.**
  `docs/kernel.md` changes only by a reviewed copy of a later accepted
  revision of the kernel design note, never by an edit made here. It is not
  code-owned: such a copy merges after the normal gate, without the owner's
  separate approval.
- **Main stays clean.** Every change goes through a pull request from a branch.
  No force-pushes to shared branches, no admin merges, no bypassing a required
  check.
- **Conventional Commits** for commits and pull request titles.
- **Green before review.** Run fmt, clippy (warnings denied) and the tests
  before pushing. macOS-only code is `cfg`-gated so Linux CI still builds it.
- **Public repository.** No local file paths, conversation or account
  identifiers, private work-item IDs, personal email addresses, credentials, or
  text from private design notes. The one exception is
  [docs/kernel.md](docs/kernel.md), the reviewed public copy of the accepted
  kernel design note (the owner's decision D10, recorded in that file): it
  changes only by a reviewed copy of a later accepted revision, never by an
  edit made here. `.github/scripts/check-public-safety.py` runs in
  CI and should run before you push. A false positive (for example a UUID test
  fixture) is better generated at run time; otherwise it needs an entry with a
  reason in `.github/public-safety-allowlist.tsv`, which is a protected path.
- **No Actions caches.** The Judge builds pull-request code in the default
  branch's scope, so no workflow may restore a cache. CI enforces this.
- **Failures are visible.** No silently ignored errors: `unwrap` only where a
  failure is a bug, otherwise return a typed error that names the failing stage.
  Unsafe code is denied workspace-wide; an exception needs a reviewed reason.
- **Tests at the cheapest adequate layer.** Unit tests in the crate; cross-crate
  behaviour in the crate that owns it; conformance belongs to the judge.

## Crates

Each kernel crate lives in `crates/<name>/`, inherits `[workspace.package]` and
`[lints] workspace = true`, and is named `mitzo-<name>`. The workspace picks up
new kernel crates automatically (`members = ["crates/*", …]`).

The application built on the kernel lives in `apps/`: `apps/gateway`,
`apps/maintenance`, `apps/flows` and `apps/services` (Rust crates, each
listed in `members` by name, and each excluded from the macOS job) and
`apps/client` (the web client, not a crate; `apps/client/ios` is the same
client as the Capacitor phone app,
built by the owner in Xcode, not by CI). An application crate may depend on kernel crates; no kernel crate may
depend on anything in `apps/`, in any kind of dependency.
`apps/gateway/tests/dependency_direction.rs` enforces this.

## Merging

A pull request merges only when CI is green, the Judge passes, and the reviewer
has posted a clean final approval with no findings for the exact head commit.
See [docs/merge-gate.md](docs/merge-gate.md).
