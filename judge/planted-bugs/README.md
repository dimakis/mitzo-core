# judge/planted-bugs

Part of the judge, which is not code-owned: a change goes in its own pull request and merges after the normal gate (see `judge/README.md`). Known-bad kernel variants the judge must reject. The harness
that runs them, and requires a conformant baseline and every planted bug to be
caught by a scenario's expectation, is `../runner/src/planted.rs`. Kernel
variants land here with the kernel adapter; see `judge/README.md`.
