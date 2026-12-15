# Upstream pin

oxideav-vp9 0.0.16 from https://github.com/OxideAV/oxideav-vp9 at commit `390644edd1cb15475edbd78f88551447c50bcf03`. MIT; license kept as `LICENSE`.

Vendored as plain source for the RUST-6 VP9 software decoder. Local modifications after vendoring:

- `benches/`, `examples/`, `fuzz/`, `tests/` and `docs/` not vendored.
- `Cargo.toml`: `oxideav-core` is a path dependency on `../oxideav-core`; dev-dependencies and bench target removed.
- The crate's encoder modules are retained but unused by Play; pruning them is follow-up work.

`git log -- vendor/oxideav-vp9` lists every local change.
