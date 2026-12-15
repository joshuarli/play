# Upstream pin

oxideav-mjpeg 0.1.17 from https://github.com/OxideAV/oxideav-mjpeg at commit `0927ba990334eb07b19f4b812197699a196bf5e0`. MIT; license kept as `LICENSE`.

Vendored as plain source for the RUST-8 MJPEG/cover-art decoder prerequisite. Local modifications after vendoring:

- `benches/`, `examples/`, `fuzz/`, `tests/` and `notes/` not vendored.
- `Cargo.toml`: `oxideav-core` is a path dependency on `../oxideav-core` (kept optional behind the `registry` feature; Play uses `default-features = false` and the standalone still-image API); dev-dependencies and bench target removed.
- Encoder-side modules pruned (Play decodes only): `encoder.rs`, `rtp.rs`, and the registry-integration modules (`stream/`, `registry.rs`, `container.rs`, `mjpeg_container.rs`) removed with their `lib.rs` declarations; `t81.rs` now uses the literal default quality 75 formerly referenced from the encoder. Source shrinks from 1.9 MB to 1.2 MB; the MJPEG differential test passes.

`git log -- vendor/oxideav-mjpeg` lists every local change.
