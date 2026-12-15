# Upstream pin

oxideav-h265 0.0.20 from https://github.com/OxideAV/oxideav-h265 at commit `f2aaa8d4d71fed04e4873a083b76c44165b37ae7`. MIT; license kept as `LICENSE`.

Vendored as plain source for the RUST-7 HEVC software decoder. Local modifications after vendoring:

- `benches/`, `examples/`, `fuzz/`, `tests/` and `docs/` not vendored.
- `Cargo.toml`: `oxideav-core` is a path dependency on `../oxideav-core`; dev-dependencies and bench target removed.
- The crate's encoder modules are retained but unused by Play; pruning them is follow-up work.

`git log -- vendor/oxideav-h265` lists every local change.
