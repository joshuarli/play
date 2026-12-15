# Upstream pin

oxideav-mpeg4video 0.1.12 from https://github.com/OxideAV/oxideav-mpeg4video at commit `a45209db` (release v0.1.12). MIT; license kept as `LICENSE`.

Vendored as plain source for the RUST-8 MPEG-4 Part 2 software decoder. Integration uses `Mpeg4VideoDecoder::with_options(DecodeOptions::ecosystem())`: black-box ecosystem behaviour (ToEven IDCT half-rounding, FromStream integer transform selection) is closest to the pinned FFmpeg reference (worst delta 2 LSB on fixtures, frame count and order exact). Local modifications after vendoring:

- `benches/`, `fuzz/` and `tests/` not vendored.
- `Cargo.toml`: bench target removed; `oxideav-core` is a path dependency on the vendored sibling.

Encoder side pruned (Play decodes only): `encoder.rs` and the ten `*_encode.rs` modules (427 KB total) removed with their `lib.rs` declarations, the `Mpeg4VideoEncoder` re-export, and the registry encoder registration; decoder references to `vlc_encode` were doc comments only. The MPEG-4 differential test passes.

`git log -- vendor/oxideav-mpeg4video` lists every local change.
