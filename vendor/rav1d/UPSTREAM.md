# Upstream pin

rav1d 1.1.1 from https://github.com/memorysafety/rav1d at commit `1cdd04065421c51acf1900a5fbb03dcd4da344ed`. BSD-2-Clause; license kept as `COPYING`.

Vendored as plain source for the RUST-4 AV1 software decoder. Local modifications after vendoring:

- `tools/`, `tests/`, `doc/`, `examples/`, `package/` and meson files not vendored.
- The C reference sources (`src/**/*.c`, `src/**/*.h`) removed except `src/arm/asm-offsets.h`, which the ARM assembly includes.
- `src/rust_api.rs`: `Settings::disable_logger`, because the caller gets an error for damaged data and the log had a line per packet (2026-12-26).
- `src/include/dav1d/headers.rs`: `Picture::chroma_location` is unspecified if the stream says so, and top left for colocated samples; both were the centre (2026-12-27).
- `src/rust_api.rs`: `Picture::content_light` and `Picture::mastering_display`, which only the C interface had (2026-12-27).
- `build.rs`: the assembly objects are archived in a fixed order, so two builds give the same archive (2027-01-02).
- `Cargo.toml`: workspace table and profile overrides removed (the tools member is not vendored); dependency versions resolve from the fleet registry.

`git log -- vendor/rav1d` lists every local change.
