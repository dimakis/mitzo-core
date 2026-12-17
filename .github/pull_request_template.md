## What and why

## Protected paths

- [ ] This PR does not touch `contract/`, `schemas/`, `judge/`, `.github/`, `docs/kernel.md` or any other path that `.github/CODEOWNERS` lists.
- [ ] It does, and the owner's approval is needed before merge. Reason:

## Verification

- [ ] `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings` and `cargo test --workspace --locked` pass locally.
- [ ] macOS-only code is `cfg`-gated so the workspace still builds on Linux.
