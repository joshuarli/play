# Upstream pin

compcol 0.8.3 from https://github.com/KarpelesLab/compcol at commit `4c6d887b1b59bfa33ed1f5c4ccddad6094cddbee`. MIT; license kept as `LICENSE`.

Vendored as plain source because oxideav-png (vendored sibling) inflates IDAT/zTXt/iCCP streams through it. Play enables only the `alloc` and `zlib` features (the same selection oxideav-png requests). Local modifications after vendoring:

- `benches/` equivalent directories (`examples/`, `fuzz/`, `docs/`), `CHANGELOG.md` and `CONTRIBUTING.md` not vendored.
- `Cargo.toml`: dev-dependencies and bench targets removed.
- Pruned to the zlib/deflate chain oxideav-png uses (`error`, `traits`, `vec`, `io`, `bits`, `huffman`, `huffman_codec`, `limit`, `checksum`, `deflate`, `zlib`): every other codec module directory, `factory`, `embed`, `tokio_io` and `bin` removed and their `lib.rs` declarations deleted (5.4 MB / 274 files down to 484 KB / 26 files). The upstream feature table is retained, but `default` is now `["alloc", "deflate", "zlib"]`; features for removed modules compile no code. Verified: standalone build and unit tests pass with `--no-default-features --features alloc,zlib`, and the workspace PNG differential test passes.

`git log -- vendor/compcol` lists every local change.
