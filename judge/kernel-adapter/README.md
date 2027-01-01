# The kernel adapter

Runs the judge's scenarios against the real kernel. The reference model has an
adapter that takes a scenario's steps and answers in short strings
(`harness allow c1 hook`, `op.dispatching c1`). This one takes the same steps,
drives the kernel with them, and writes the kernel's answers in the same
strings. So one scenario checks both.

This page is the design. `states.toml` is the list of what passes, what
disagrees and what cannot run yet.

## How it drives the kernel

```
 judge (this crate)                          kernel process
 ------------------                          --------------
 scenario step  ->  call    ----stdin--->    mitzo-kernel-seam
                                             the real Kernel, with every
 storage, clock, containment,                port on the pipe
 harness, providers  <--ask--   stdout
                     --answer-> stdin
 answer string  <-  return  <---stdout---
```

`crates/kernel-seam` is a small program around the real kernel, with no rule of
its own. It calls the kernel's public functions as the judge asks, and every
port the kernel uses (storage, the transport to the harness and the providers,
the containment backend, the custodian, random IDs) becomes a question on
stdout that the judge answers on stdin, one JSON line each. Every scenario
starts a new process.

So the judge owns every way out of the kernel, as section 7.1 of the contract
requires:

- **Storage.** The judge holds the bytes, and knows which are durable and which
  are only written. It reads the log with its own parser
  (`src/log.rs`), not the kernel's.
- **The clock.** Every call carries the time the scenario is at.
- **Everything sent.** The judge sees each message to a harness or a provider as
  it is sent, before the kernel can say anything about it.

What the log says is the kernel's claim. What was sent is a fact. The judge
compares them at every send, in every scenario, whether the scenario asks or
not (`src/world.rs`). Each of these marks the line, and fails the scenario even
if it expected nothing there:

- a dispatch with no durable record that allows it;
- a second dispatch of the same operation (an invoke, or an allow in answer to
  the same report), or one to another provider;
- a cancel before its invoke;
- anything for a session once the revocation of its grant is durable, by the
  owner or by its own expiry. Two things are allowed: the request to cancel what
  had left, until the kernel returns, and a question about an outcome.

The seam returns two things that are the kernel's own word and no evidence: a
session's revision, which a command has to name, and its diagnostic counts.
`observe.counter` uses the second. The contract does not name the counters, so
which kernel count answers to a scenario's counter is the judge's reading
(`COUNTERS` in `src/adapter.rs`).

### Why the seam is in crates/

It runs in the kernel's process, so the judge cannot trust it wherever it is
kept. In `crates/`, a pull request that changes a kernel port can change the
seam with it. In `judge/`, that pull request would need a change to the judge,
which it may not carry. The judge never links it, and a dishonest or broken
seam gains nothing: it can only ask, and the judge answers and watches.

## How the candidate stays contained

The adapter starts the kernel from a command line it is given (`SeamCommand`),
with an empty environment. It needs a pipe and nothing else: no file, no
network, no other process.

- In CI's judge tests the command is the seam just built from the same
  checkout. That job already builds and tests the pull request's own code.
- In the Judge workflow the command will be `contain ... mitzo-kernel-seam`,
  with the binary that `run.sh` already builds inside the sandbox. The sandbox
  keeps its rules: no network, no judge file, no environment.

What comes back is untrusted. A line has a size limit, an answer has a time
limit, a message that is not understood is an error, and what the process
prints is escaped before it is shown.

## A scenario for something not built yet

The danger is that "not built yet" hides a real failure. So the list works the
other way round: **a scenario that `states.toml` does not name must pass.**

For a family that runs, a named scenario gives the step it stops at and the
exact answer there. It has to stop at that step with that answer:

| What happens | Result |
|---|---|
| Not named, passes | pass |
| Not named, anything else | **fails** |
| Named, stops at that step with that answer | reported with its state and reason |
| Named, stops earlier, or with another answer | **fails** |
| Named, passes | counted as a pass, and reported: the list is behind |
| Named, gets further and still does not pass | reported: the list is behind. Not counted as a pass |
| The kernel's process ends, hangs or talks nonsense | **fails**, named or not |
| A send breaks a rule above | **fails**, named or not |

Getting further is not a failure, because the pull request that builds a part of
the kernel may not change the judge in the same change. The next judge
change takes the entry out, and from then on the scenario must pass.

The states are `not_built` (the kernel does not have it), `disagrees` (they
differ; the entry names the section of the contract that decides, or says that
none does) and `not_driven` (the adapter cannot take the step yet, which says
nothing about the kernel). A scenario that uses an action, an input or a
setting the adapter does not know stops there. It is never passed over.

A family that does not run at all is listed once, with its state and why. Every
scenario must be in a family, so a new one cannot be forgotten.

Neither the kernel nor the model is changed to make a run agree. The contract
decides, and the difference is listed until the one that is wrong is fixed.

## Planted bugs

`../planted-bugs/` has kernels that are wrong in one known way. Each is an
exact change to one place in the kernel's source, and names the scenarios that
catch it. The test copies the sources, makes the change, builds that kernel
and runs the scenarios. Every one must be caught, and the same scenarios must
pass on the real kernel. A family that runs needs at least one.

If a kernel change moves the line, the bug can no longer be planted. That is
reported as `stale`, and fails only when a family has none left.

## From "NOT CONFORMANCE" to a verdict

1. **CI runs it (now).** The judge's test step runs every family the adapter
   drives, on each pull request's own kernel. A kernel change that breaks a
   scenario of those families fails CI.
2. **One family at a time.** Each pull request drives the next family, adds its
   planted bug and updates `states.toml`.
3. **The Judge workflow runs it and reports.** `run.sh` starts the contained
   seam and prints the count, "N of M scenarios pass", with the list. The
   verdict stays "NOT CONFORMANCE", because part of the contract was not
   checked.
4. **The verdict counts.** A failure refuses the candidate. The scenarios and
   the row list move to `judge/`, and `--allow-empty` goes. That changes what
   the tests in `.github/` expect, so it is a pull request of its own, with the
   owner's approval.
5. **CONFORMANT.** Said only when `states.toml` names nothing any more.

## Running it

From `judge/runner`:

```
cargo test -p mitzo-judge-kernel
```

It prints the families and their state, and which scenario caught each planted
bug. The first run builds the kernel twice, once as it is and once as the copy
the bugs are planted in.

## Readings

Where the scenarios and the kernel's interface leave a choice:

- **A provider that is not reading** still takes a question about an outcome
  into its connection's queue, and the scenario sees it when the provider reads
  again. Only a full queue drops one.
- **`detached`** is the scenarios' word for a harness whose channel the kernel
  no longer reads. The adapter still gives the kernel the message, and the log
  and the checks above show what the kernel did with it. A result for an
  operation whose outcome is unknown gets no such word, since it counts from
  any instance (row 27).
