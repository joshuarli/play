# Upstream pin

This directory is the published `ruopus` 0.1.2 crate (MIT) from https://static.crates.io/crates/ruopus/ruopus-0.1.2.crate.

Archive SHA-256: `fcfcd963c83fc1ada2180ccdac7f1568d87fb0f2ad7236b266fdc9fb9122fbfd`.
Upstream revision: `b7aab670bce04eaa10731b152e9834b89a21cde3` (recorded in the archive's `.cargo_vcs_info.json`), https://github.com/jmg049/ruopus.

Source: the revision comes from the archive's own metadata; the vendoring commit is `9526b047` (2026-11-03) and does not name a revision.

Modified, so not pristine:

- `Cargo.toml`: the `python` feature, its `pyo3` and `numpy` dependencies, the `cdylib` crate type, the `opus` dev-dependency and `[profile.release]` are removed; `src/lib.rs` drops `mod python`. The Python bindings, docs, tests and `Cargo.lock` are not vendored.
- `src/celt/mdct.rs`: a mixed-radix FFT replaces the O(n^2) direct DFT used when the `spectrograms` feature is off (`f2a64e73`).
- `src/celt/decoder.rs`: keep the full concealed overlap during the history shift so the CELT recovery prefilter can fold both halves into the first good packet.
- CELT decoding follows Chromium 156's float libopus order for spreading,
  pulse normalization, stereo mixing, folded bands and anti-collapse. The
  standard inverse MDCT uses the rotations from `celt/static_modes_float.h`
  and the single-precision butterfly order from `celt/kiss_fft.c` (see
  `LICENSE.opus`). The forward transform keeps its existing backend.
- Match libopus's postfilter partial sums, de-emphasis, transient noise
  floor and loss recovery slope. Pitch concealment reproduces the x86
  reductions in portable Rust, using fused operations only for the
  explicit AVX2 eight-lag correlation batches.

The workspace `[patch.crates-io]` entry in the root `Cargo.toml` routes Symphonia's `ruopus` dependency here. Refresh by re-vendoring the new release, then checking which changes above still apply.
