# Upstream pin

oxideav-h264 0.2.1 from https://github.com/OxideAV/oxideav-h264 at commit `212e76bd08ec4be5c8033019387f8459949b5d60`. MIT; license kept as `LICENSE`.

Vendored as plain source for the RUST-7 H.264 software decoder. Local modifications after vendoring:

- `benches/`, `examples/`, `fuzz/`, `tests/` and `docs/` not vendored.
- `Cargo.toml`: `oxideav-core` is a path dependency on `../oxideav-core` (kept optional behind the `registry` feature); dev-dependencies and bench target removed.
- Encoder side pruned (Play decodes only): `src/encoder/` (2.5 MB) and `src/h264_encoder.rs` removed with their `lib.rs` declarations and registry encoder registration; `src/` drops from 6.0 MB to 3.4 MB. The only decoder-side encoder references were test fixtures: the `avcc` tests module (which built SPS/PPS NALs through the encoder) and one `macroblock_layer` CAVLC round-trip test were removed with them. Remaining vendored tests: 1200 pass; Play's H.264 differential test passes.
- NEON widening copy: `Sample::widen_into` (new trait method, scalar default) converts stored samples to `i32` working values; the `u8` impl uses NEON widening loads/stores on aarch64 (16- and 8-wide chunks, scalar tail and fallback elsewhere) and `mc.rs` widen loops call it. Unpaced bench: H.264 1080p 298 to 315 fps, 4K 84 to 86 fps (lavc control flat). Vendored tests and Play differential pass.
- Frame-threaded output conversion moves planes: `picture_to_video_frame_owned` takes the job-owned `Picture` by value and moves its `Samples::U8` planes into the `VideoFrame` when the crop covers the whole picture (copy fallback otherwise); the FT job completion site uses it. The CABAC bin-trace flag is also cached on the decoder struct at construction instead of a `OnceLock` lookup per bin. Both measured noise-neutral on the bench (320 vs 319 fps, 4K RSS 1908 to 1901 MB); kept as strictly-less-work paths. Vendored tests (1200) and Play differentials pass.

- `BitReader::u` fast window extended to 32 bits: the previous 4-byte window covered reads up to 25 bits and wider reads (notably the CABAC engine's 32-bit lookahead refills on the serial parse path) fell back to a bit-by-bit loop. One 5-byte window path now serves all widths. Bench: H.264 1080p 316 to 323 fps, 4K 86 to 90 fps (lavc flat); 1200 vendored tests and Play differentials pass.

- Residual-loop context bases hoisted: `sig_flag_ctx_base` / `last_flag_ctx_base` / `abs_level_ctx_base` and the `decode_*_with_base` variants in `cabac_ctx.rs` let `parse_residual_block_cabac` compute each block's ctxIdxOffset + blockCatOffset once instead of per coefficient; the original helpers delegate. Bench: H.264 1080p 323 to 330 fps, 4K neutral (lavc controls flat/drifting); 1200 vendored tests, differentials, corpus and seek pass. (A 32-bit CABAC engine rewrite was also tried and reverted as measured-neutral; see `docs/metrics.md`.)

- A field without its partner comes as a picture of the full height with each row twice. It came at half the height, which is a change of size in the middle of the film (2026-12-27).

- A packet whose first slice starts at the first macroblock ends the picture before it. Where two clips are joined, two IDR pictures could follow each other with the same `idr_pic_id`; they were taken for one picture, and new parameter sets for part of the picture before them (2026-12-27).

`git log -- vendor/oxideav-h264` lists every local change.
