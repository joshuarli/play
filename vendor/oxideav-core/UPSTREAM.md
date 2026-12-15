# Upstream pin

oxideav-core 0.1.44 from https://github.com/OxideAV/oxideav-core at commit `698fa021dab5b67eaceec1b1d02ccb957833b429`. MIT; license kept as `LICENSE`.

Vendored as plain source because oxideav-avi (vendored sibling) builds its demuxer on these types. Local modifications after vendoring:

- `benches/`, `docs/` and `tests/` not vendored.
- `Cargo.toml`: dev-dependencies and bench target removed.

`git log -- vendor/oxideav-core` lists every local change.
