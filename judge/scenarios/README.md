# judge/scenarios

Part of the judge, which is not code-owned: a change goes in its own pull request and merges after the normal gate (see `judge/README.md`). Conformance scenarios, one `<id>.toml` file each, citing a row
ID from `../table-rows.txt`. The format and the loading rules are in
`../runner/src/scenario.rs` and `../README.md`. Only `*.toml` files and this
README may live here; anything else refuses the suite.

Empty until the transition table is accepted.
