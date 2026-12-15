# Upstream pin

oxideav-vp9 0.0.16 from https://github.com/OxideAV/oxideav-vp9 at commit `390644edd1cb15475edbd78f88551447c50bcf03`. MIT; license kept as `LICENSE`.

Vendored as plain source for the RUST-6 VP9 software decoder. Local modifications after vendoring:

- `benches/`, `examples/`, `fuzz/`, `tests/` and `docs/` not vendored.
- `Cargo.toml`: `oxideav-core` is a path dependency on `../oxideav-core`; dev-dependencies and bench target removed.
- The crate's encoder modules are retained unused by Play but not pruned: unlike the sibling OxideAV crates, `pixel_encoder.rs` (645 KB) is shared with the decoder — `codec.rs` imports tile-bound helpers and `recon_filter.rs` imports `ReconState` from it in production code, with encoder entry points and planners interleaved across the same module. Splitting it needs a reachability pass over 16k lines for a ~0.6 MB saving; deferred until a VP9-touching change makes the pass cheap. `bool_encoder.rs` is likewise referenced by production `entropy_model` helpers.

`git log -- vendor/oxideav-vp9` lists every local change.
