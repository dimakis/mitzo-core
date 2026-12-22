## What and why

## Protected paths

- [ ] This PR does not touch `contract/`, `schemas/`, `.github/`, `judge/waivers/`, `judge/JUDGING_REVISION`, the admission suites or any other path that `.github/CODEOWNERS` lists.
- [ ] It does, and the owner's approval is needed before merge. Reason:
- [ ] It changes the rest of `judge/`, or `docs/kernel.md`. These are not code-owned, but each goes in its own pull request, never as a side effect of kernel work; `docs/kernel.md` changes only by a reviewed copy of an accepted revision of the kernel design note.

## Verification

- [ ] `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings` and `cargo test --workspace --locked` pass locally.
- [ ] macOS-only code is `cfg`-gated so the workspace still builds on Linux.
