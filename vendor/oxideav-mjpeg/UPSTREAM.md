# Upstream pin

oxideav-mjpeg 0.1.17 from https://github.com/OxideAV/oxideav-mjpeg at commit `0927ba990334eb07b19f4b812197699a196bf5e0`. MIT; license kept as `LICENSE`.

Vendored as plain source for the RUST-8 MJPEG/cover-art decoder prerequisite. Local modifications after vendoring:

- `benches/`, `examples/`, `fuzz/`, `tests/` and `notes/` not vendored.
- `Cargo.toml`: `oxideav-core` is a path dependency on `../oxideav-core` (kept optional behind the `registry` feature; Play uses `default-features = false` and the standalone still-image API); dev-dependencies and bench target removed.
- The crate's encoder modules are retained but unused by Play; pruning them is follow-up work.

`git log -- vendor/oxideav-mjpeg` lists every local change.
