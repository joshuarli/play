# Upstream pin

oxideav-png 0.1.15 from https://github.com/OxideAV/oxideav-png at commit `13013267f8d5dda925f671621a8ed3fca31a5047`. MIT; license kept as `LICENSE`.

Vendored as plain source for the RUST-8 PNG cover-art decoder prerequisite, used with `default-features = false` (standalone still-image API). Local modifications after vendoring:

- `benches/`, `examples/`, `fuzz/`, `tests/` and `notes/` not vendored.
- `Cargo.toml`: `compcol` is a path dependency on `../compcol` (vendored sibling, zlib+alloc features only as upstream requests); dev-dependencies and bench target removed.
- Encoder side pruned (Play decodes only): `encoder.rs` (107 KB) removed, the `encode*` functions removed from `api.rs`, and their re-exports removed from `lib.rs`. Source under `src/` is now 764 KB; the PNG differential test passes.

`git log -- vendor/oxideav-png` lists every local change.
