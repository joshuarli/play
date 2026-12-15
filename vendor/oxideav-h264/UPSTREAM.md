# Upstream pin

oxideav-h264 0.2.1 from https://github.com/OxideAV/oxideav-h264 at commit `212e76bd08ec4be5c8033019387f8459949b5d60`. MIT; license kept as `LICENSE`.

Vendored as plain source for the RUST-7 H.264 software decoder. Local modifications after vendoring:

- `benches/`, `examples/`, `fuzz/`, `tests/` and `docs/` not vendored.
- `Cargo.toml`: `oxideav-core` is a path dependency on `../oxideav-core` (kept optional behind the `registry` feature); dev-dependencies and bench target removed.
- The crate's encoder (`src/encoder/`, `src/h264_encoder.rs`) is retained but unused by Play; pruning it is follow-up work.

`git log -- vendor/oxideav-h264` lists every local change.
