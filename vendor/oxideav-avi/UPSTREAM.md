# Upstream pin

oxideav-avi 0.0.12 from https://github.com/OxideAV/oxideav-avi at commit `c9de94669c5bde4a56e39655743471198545c171`. MIT; license kept as `LICENSE`.

Vendored as plain source for the RUST-2c AVI demux pilot. Local modifications after vendoring:

- `src/muxer.rs`, `examples/`, `benches/`, `fuzz/` and `tests/` removed; Play has no AVI muxer use.
- `src/lib.rs`: muxer module and registration removed.
- `Cargo.toml`: `oxideav-core` is a path dependency on `../oxideav-core`; dev-dependencies and bench target removed.

`git log -- vendor/oxideav-avi` lists every local change.
