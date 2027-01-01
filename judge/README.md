# Judge

Everything that decides whether a kernel change is correct lives here. Two
parts are code-owned and need the owner's approval: `waivers/` and the
`JUDGING_REVISION` marker, the only files by which a merge changes what the
judge enforces on later pull requests. The rest is not code-owned (the
owner's decision of 2026-12-22; see the README, "Protected paths"): a change
goes in its own pull request, never as a side effect of kernel work, and
merges after the normal gate. A pull request is always judged by the judge
pinned on the default branch, not its own.

| Path | Contents |
|---|---|
| `JUDGING_REVISION` | The marker. Names the commit whose `judge/` tree judges pull requests. |
| `run.sh` | Entry point the Judge workflow calls with the candidate checkout. Builds the runner, checks the containment, builds the candidate contained, then runs the scenarios. |
| `contain.sh` | The sandbox the candidate runs in (bubblewrap, Linux). |
| `contain-selftest.sh` | Proves the sandbox holds on the machine it runs on. |
| `contain-probe.py` | One containment probe, run inside and outside the sandbox by the self-test. |
| `inputs.py` | The judge's trusted reader of candidate input: snapshot, toolchain and lockfile policy, crate download, inert output. |
| `runner/` | The scenario runner (`mitzo-judge`), its own Rust workspace. See below. |
| `table-rows.txt` | The transition-table row IDs scenarios may cite. Empty until the table is accepted. |
| `scenarios/` | Conformance scenarios driven through the operation transition table. |
| `reference-model/` | Executable reference model of the transition table, with its staged scenarios, row list and planted bugs. A member of the runner's workspace. See its README. |
| `kernel-adapter/` | Drives the real kernel with the reference model's scenarios, in CI, and lists what passes, what disagrees and what cannot run yet. A member of the runner's workspace. See its README for the design. |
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

The Judge runs on Linux (`ubuntu-latest`): the judging is host-neutral, since
the kernel is pure logic. The candidate runs on the same runner as the judge,
but contained, so the code under test cannot change the verdict:

- `contain.sh` builds a bubblewrap sandbox. Its root is a tmpfs remounted
  read-only, holding only the system's programs and libraries, the few `/etc`
  entries a build needs, the Rust toolchain and what the caller mounts, all
  read-only, plus a writable scratch directory. `/dev` (with `/dev/shm`) is
  read-only too; the only other writable mounts are the sandbox's own `/proc`
  and a private `/dev/pts`. So no judge file and no host Unix socket (the
  Docker socket among them) is reachable: a read-only mount does not stop
  `connect()`. There is no network, no process outside the sandbox can be
  seen, signalled or traced, every process in it dies with it, no further
  user namespace can be created, no capability is held, and neither the job's
  environment nor any of its open files is passed in. The Judge workflow also
  stops Docker before any candidate code.
- `contain-probe.py` and `contain-selftest.sh` prove that sandbox on the
  machine it runs on. Each probe reports `allowed`, `denied ERRNO` or `error`,
  and must match the expected result exactly, so a sandbox that failed to
  start is never taken for a refusal; positive controls run the same probe
  where it must succeed. Covered: environment (and `/proc/*/environ`),
  inherited descriptors, signals, ptrace, process lifetime, user namespaces,
  `setns`, remounts, capabilities and setuid, writes everywhere outside
  scratch (the root, the parents bubblewrap creates, `/dev`, `/dev/shm`,
  `/proc/sys`, `/etc`, `/usr`, the toolchain), the judge's tree, the verdict,
  the GitHub command files, Unix, abstract, loopback and public network
  reach, and a fail-closed scan of every mounted subtree for sockets, FIFOs
  and devices. `run.sh` runs it before reading any candidate input and
  refuses to judge (exit 5) if bubblewrap is missing or any probe fails; CI
  runs it on every change.
- Outside the sandbox the candidate is only data, read by `inputs.py`, the
  judge's own code; no cargo or rustup command reads the candidate's files
  there. It takes a read-only snapshot that refuses any absolute symlink or
  any symlink leaving the candidate (workspace manifests, lockfile and cargo
  configuration included), without reading or printing their targets. It
  checks the toolchain channel (`stable`, or a release no older than the
  policy's minimum) before `rustup` installs it by name. It accepts only
  crates.io packages with checksums in `Cargo.lock`: git, path-like and other
  registry sources are refused before any request. It downloads those crates
  from the fixed crates.io CDN host over HTTPS, only to addresses checked to
  be public (no loopback, private or link-local address), pinned to the
  checked address, with no redirects followed, and checks their checksums. A
  failed download exits 6; a refused input exits 2.
- Unpacking the crates, resolving the workspace (its path packages must lie
  inside the candidate) and building all run in the sandbox, offline, with the
  snapshot and the unpacked crates read-only.
- Everything an untrusted producer prints is captured, bounded and shown
  inert: indented, inside a `::stop-commands::` block whose token is fresh and
  exists only after the producer has exited. CI's `Judge log` job checks the
  finished job's log and annotations: a candidate's annotations, masks, groups
  and problem matchers take no effect (while controls do), and a host-only
  secret the test plants never appears.
- The kernel adapter must start the kernel through `contain` too, once `run.sh`
  uses it (`kernel-adapter/README.md`).

## The runner

`runner/` is the scenario runner, built by `run.sh` from the judging revision
with its own pinned toolchain. It is a separate Rust workspace, so the
candidate never builds or links it, and it sits under `judge/`, so a change
to it follows the same rule as any other part of the judge.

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
- **Adapters** drive a candidate (`runner/src/adapter.rs`). `kernel-adapter/`
  drives the kernel in CI. `mitzo-judge` itself has none yet, so there any
  defined scenario is skipped and refuses the candidate.
- **Planted bugs** (`runner/src/planted.rs`): a harness that runs a suite
  against a correct baseline and deliberately broken candidates, and requires
  the baseline to be conformant and every planted bug to be caught by a
  scenario's expectation. It is tested against a toy store
  (`runner/src/fake.rs`), and used on the kernel by `kernel-adapter/` with the
  bugs in `planted-bugs/`.

Exit codes of `mitzo-judge run`: 0 conformant (or empty with `--allow-empty`),
1 refused, 2 usage or loading error, 3 empty without `--allow-empty`.

The row-ID list may mark a row `reserved` (`S10 reserved`): it is part of the
table, but no scenario may cite it yet. `Coverage` reports which rows a set of
scenarios cites, with reserved rows apart.

**No scenarios are defined here yet.** `run.sh` passes `--allow-empty`, so the
judge passes with the explicit verdict "NOT CONFORMANCE": it proves only that
the candidate builds. The reference model and its scenarios are built section
by section in `reference-model/`, where they run against the model in CI, and
`kernel-adapter/` runs one family of them after another against the kernel
there. They move here when it drives them all in the Judge workflow, and
`--allow-empty` goes then.
