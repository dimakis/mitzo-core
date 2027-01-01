# mitzo-core

The kernel for [Mitzo](https://github.com/dimakis/mitzo): the process that sits
between a person and their coding-agent sessions and decides what each session
may do. Its job is **one gate, one log and honest recovery**: every effect is
decided and recorded durably before it happens, each command has at most one
effect, revocation works, sessions are contained, and after a restart the kernel
reports what it knows and what it does not.

Status: **early.** The workspace, CI and review gates are in place, and the
first crates (containment, the model relay and the Claude Code protocol codec)
are here. The kernel that uses them is not yet.

## Version 1 scope

| In version 1 | Not yet |
|---|---|
| One fixed owner per installation | Multiple users and organisations |
| macOS only | Linux and other platforms |
| Claude Code, over its stdio protocol, as the release gate; Codex as a second harness, admitted as its own manifest when its suites pass | Further agent harnesses |
| A fixed set of tool providers, configured at start | Providers registered at run time |
| One grant per session, revocable | Narrower grants for sub-agents |
| Ask, Agent and Auto permission modes | Further modes |
| Bounded storage: at capacity, new work is refused | Retention and redaction |

None of the security properties above is deferred, and every caller is
authenticated. What checks them today:

- the kernel's own tests, on every pull request;
- the admission suites, which run the real Claude Code against a scripted model
  when a change touches what they test;
- the judge's scenarios for operations, against the real kernel, on every pull
  request.

A separate judge, which kernel changes cannot edit, is meant to check every
guarantee. It does not yet: the other scenarios still run only against a model
of the kernel (`judge/kernel-adapter/states.toml` lists them), and the required
Judge check only proves that a change builds.

## Layout

```
Cargo.toml            Rust workspace: the kernel's crates under crates/, the
                      application's gateway under apps/
rust-toolchain.toml   pinned toolchain
crates/
  crypto-provider/    the one choice of cryptography: the rustls provider
                      (hybrid post-quantum key exchange first), SHA-256,
                      random bytes and PBKDF2 on aws-lc-rs, or its FIPS
                      module with the `fips` feature
  containment/        per-session process containment (macOS)
  relay/              per-session model relay: loopback, enrolled credential,
                      default-deny request policy, harness profiles; asks its
                      host before each forward
  relay-control/      the relay's control channel: ask before each forward,
                      report after it, final report; the host trait and its
                      line-delimited JSON codec (no TLS dependencies)
  session-harness/    runs one program as a contained session: gated launch,
                      relay in front of a stub provider, bounded output,
                      always-quiesced end (used by tests and the Judge runner)
  launcher/           the kernel's Backend port on macOS containment: the
                      real start-up self-test, relay ports reserved outside
                      the quarantine, one relay per launch, gated launch,
                      recovery and quiesced ends, reported off the kernel's
                      thread
  protocol-support/   shared parts of the harness codecs: tolerant tagged
                      unions, open string sets, the one decode error, checked
                      wire lines, and fixture support for their tests
  claude-protocol/    typed codec for Claude Code's stdio stream-json
                      protocol, with fixtures captured from the pinned version
  claude-adapter/     drives one Claude Code process over that protocol and
                      reports typed events (turns, tools, control requests,
                      exits); decides nothing
  codex-protocol/     typed codec for the Codex CLI app-server JSON-RPC
                      protocol, with fixtures captured from the pinned version
                      against a stub model and its schema summary
  codex-adapter/      drives one Codex app-server process over that protocol
                      on the harness seam: launch handshake with the gate
                      settings checked, approvals, in-band tools, turns and
                      exits as neutral events; decides nothing
  harness/            the harness seam: harness kinds, capabilities, launch
                      plans and the neutral command and event set shared by
                      the kernel, the adapters and the admission suites
  admission/          the launch manifest's admission suites 4 (mediation
                      matrix), 5 (full session) and 6 (hostile
                      surroundings), per harness kind, against a scripted
                      stub model: `mitzo-admission`
  claude-driver/      the kernel's Claude Code driver: one worker per harness
                      instance, the kernel's harness actions and adapter
                      events to and from the admitted seam; never blocks the
                      kernel's thread
  journal/            durable append-only record log: checksummed versioned
                      envelopes, explicit flush, honest recovery, fail-stop
                      latch, preallocated reserve, byte-level storage seam
                      with a fault-injecting device for the judge
  client-events/      the kernel's events as clients see them: the closed
                      event list, cursors, per-role read rules, event.read
                      and event.subscribe with bounded subscriber buffers,
                      over an event source the kernel implements
  client-transport/   the client wire v1 over one Unix socket: line-framed
                      JSON-RPC 2.0, caller authentication, commands with
                      receipts, event read and subscribe; server and client
  kerneld/            the kernel as a service: its log on disk, a clock,
                      callers' credentials made at the machine, the client
                      transport, the records-to-events mapping, a launchd
                      definition (no session launcher yet)
  kernel-seam/        the kernel with every port on a pipe, so that the judge
                      can hold them; only the judge runs it
apps/                 the application on the kernel; it may depend on crates/,
                      never the reverse (a test enforces it)
  gateway/            device sign-in, commands forwarded unchanged under the
                      owner's role, the kernel's events relayed by cursor
  client/             the phone-first web client (React, Vite, TypeScript),
                      served by the gateway; not a crate. ios/ is the same
                      client as the phone app (Capacitor), built in Xcode,
                      not by CI
  maintenance/        a scheduled job's model step as one turn in a session
                      the owner opened: request file in, reply file out,
                      delivered by a named service, once across restarts
  services/           the second process of the application: named services
                      (the tool providers, the pull-request watch, the flow
                      runner) on their own store, reading session state
                      from the gateway's channel; it holds none of the
                      owner's credentials
contract/             protected: kernel contract and transition table
schemas/              protected: shared wire and record schemas
judge/                scenario runner, scenarios, reference model,
                      kernel adapter, checker, planted bugs, waivers, and the
                      JUDGING_REVISION marker
.github/              protected: CI, the Judge and the review gates
```

## Protected paths

Code-owner protection covers the containment boundary: `contract/`,
`schemas/` and `.github/`; the judge's waivers (`judge/waivers/`) and its
judging marker (`judge/JUDGING_REVISION`), the only two judge files by which
a merge changes what the judge enforces on later pull requests; and the
launch manifest's admission suites, which decide whether a release may carry real
sessions: `crates/admission/` (suites 4 to 6) and the scripted stub model
they read as a witness (`crates/session-harness/src/script.rs`), and the
containment suite rows in `crates/containment/tests/` (suites 1, 7 and 8),
with the containment manifest that registers them and the base-allowance
table. `.github/CODEOWNERS` lists every path:

- `.github/CODEOWNERS` names the owner for each, and the `protected-paths`
  ruleset on `main` requires code-owner review. A change there needs the
  owner's approval, and still has to pass every check.
- The **Judge** check runs from the default branch (`workflow_run` after CI). It
  reads the judging revision from the code-owned marker
  `judge/JUDGING_REVISION` on the default branch and judges the pull request with `judge/` at that revision.
  Whatever a pull request changes under `judge/`, it is judged by the pinned
  judge, not its own. See [`judge/README.md`](judge/README.md).
- The rest of `judge/`, and `docs/kernel.md`, are not code-owned (the
  owner's decision of 2026-12-22). A change to either goes in its own pull request and merges
  after the normal gate: CI green, the Judge, and the reviewer's clean final
  approval for the exact head. `docs/kernel.md`, the public copy of the
  kernel contract, still changes only by a reviewed copy of a later accepted
  revision of the kernel design note.
- **`docs/kernel.md` predates this.** Its sections 7 and 13 still say the
  judge's paths need the owner's approval and list all of `judge/` among the
  paths `.github/CODEOWNERS` names. They describe the rule as it stood before the
  2026-12-22 decision; a later revision of the note will reflect it. Until
  then, `.github/CODEOWNERS` and this section are the current rule.

The Judge check itself runs no scenarios yet: it only checks that the candidate
builds, and says plainly that this is not conformance. CI already runs the first
family of scenarios against the kernel (`judge/kernel-adapter/`).

## Contributing

1. Branch from `main`; never commit to `main` directly.
2. Use [Conventional Commits](https://www.conventionalcommits.org/) for commit
   messages and the pull request title. Either can become a subject on `main`:
   a squash merge uses the title, and a rebase merge keeps each commit's own.
3. Before pushing:
   ```sh
   cargo fmt --all --check
   cargo clippy --workspace --all-targets --locked -- -D warnings
   cargo test --workspace --locked
   python3 .github/scripts/check-public-safety.py
   ```
   Or install the hooks: `pre-commit install --hook-type pre-commit --hook-type commit-msg`.
4. Keep macOS-only code behind `#[cfg(target_os = "macos")]` so the workspace
   builds and tests on Linux too.
5. Take cryptography only from `crates/crypto-provider`: it is the one place
   the backend is chosen (a test fails if another crate depends on ring,
   aws-lc or rcgen, or picks a rustls backend). The default backend is
   aws-lc-rs, with hybrid post-quantum X25519MLKEM768 key exchange first and
   classical groups as fallback; its `aws-lc-sys` compiles AWS-LC from C and
   assembly, so building needs a C compiler besides the Rust toolchain (the
   Xcode command line tools on macOS, `build-essential` or the equivalent on
   Linux). A FIPS build adds `--features mitzo-crypto-provider/fips` and also
   needs CMake, Go and Perl. See
   [`docs/crypto-provider.md`](docs/crypto-provider.md), including what a
   FIPS build does and does not establish.
6. A pull request merges when CI is green, the Judge passes, and the automated
   reviewer has given a clean final approval for the exact head commit. See
   [`docs/merge-gate.md`](docs/merge-gate.md).

This repository is public. Do not add local paths, private identifiers or
personal contact details; the public-safety check in CI rejects them.

## Admin setup

The merge gate needs repository settings that code cannot carry: the status
App's variables and key, its environment, the rulesets and the merge method.
[`scripts/admin/provision.sh`](scripts/admin/provision.sh) sets them, run by a
repository admin with the GitHub CLI signed in (`gh` and `jq` required):

```sh
scripts/admin/provision.sh                                  # read-only: print what would change
scripts/admin/provision.sh --apply --private-key-file KEY   # change, then verify every step
```

**First install the status App on this repository** with `statuses: write`,
by hand from the App's page (read-only mode prints the link).

Read-only mode changes nothing and exits 2 when something differs. `--apply`
does the following:

1. Copies `CENTAUR_STATUS_APP_ID` and `CENTAUR_STATUS_APP_LOGIN` from
   `dimakis/mitzo`.
2. Limits the `centaur-status-writer` environment to the default branch.
3. Sets its `CENTAUR_STATUS_APP_PRIVATE_KEY` secret from the key file. The key
   is passed to `gh secret set` on standard input and is never printed or
   written anywhere. Once the secret is set, later runs need no key file.
4. Allows squash and rebase merges, and no merge commits. Rebase is for landing
   several pull requests together: see [`docs/merge-gate.md`](docs/merge-gate.md).
5. Checks that the App can post. A user token cannot list App installations,
   so this is checked end to end: the gate workflow's App-token step succeeds
   only when the App is installed with `statuses: write` and the key matches.
   When the variables or the key changed, `--apply` dispatches the gate and
   accepts only that new run.
6. Applies the rulesets in `.github/rulesets/`, with both gate statuses bound to
   the App's ID, **only if step 5 passed and nothing failed**. Bound to an App
   that cannot post, they would block every merge.

It then reruns the checks. `scripts/admin/test-provision.sh` tests the ruleset
rendering and matching offline; CI runs it.

## Licence

[MIT](LICENSE)
