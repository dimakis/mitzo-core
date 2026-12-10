# judge/planted-bugs

Protected path. Known-bad kernel variants the judge must reject. The harness
that runs them, and requires a conformant baseline and every planted bug to be
caught by a scenario's expectation, is `../runner/src/planted.rs`. Kernel
variants land here with the kernel adapter; see `judge/README.md`.
