# Upstream pin

compcol 0.8.3 from https://github.com/KarpelesLab/compcol at commit `4c6d887b1b59bfa33ed1f5c4ccddad6094cddbee`. MIT; license kept as `LICENSE`.

Vendored as plain source because oxideav-png (vendored sibling) inflates IDAT/zTXt/iCCP streams through it. Play enables only the `alloc` and `zlib` features (the same selection oxideav-png requests); the other codec modules are retained in tree but not compiled. Local modifications after vendoring:

- `benches/` equivalent directories (`examples/`, `fuzz/`, `docs/`), `CHANGELOG.md` and `CONTRIBUTING.md` not vendored.
- `Cargo.toml`: dev-dependencies and bench targets removed.

`git log -- vendor/compcol` lists every local change.
