# Upstream pin

oxideav-h265 0.0.20 from https://github.com/OxideAV/oxideav-h265 at commit `f2aaa8d4d71fed04e4873a083b76c44165b37ae7`. MIT; license kept as `LICENSE`.

Vendored as plain source for the RUST-7 HEVC software decoder. Local modifications after vendoring:

- `benches/`, `examples/`, `fuzz/`, `tests/` and `docs/` not vendored.
- `Cargo.toml`: `oxideav-core` is a path dependency on `../oxideav-core`; dev-dependencies and bench target removed.
- Encoder side pruned (Play decodes only): `encoder.rs` and `encoder/` (1.1 MB) removed with their `lib.rs` declarations, the `H265Encoder` re-export, and the registry encoder registration; `src/` drops from 4.0 MB to 2.9 MB. The only decoder-side encoder references were test fixtures: the `palette` tests module and the `sei::tests::hrd_sei` module (which built SEI payloads through the encoder's bit writer) were removed with it. Remaining vendored tests: 893 pass; Play's HEVC differential test passes.
- Per-picture caller timestamps: `SequenceDecoder::push_annexb_with_pts` stamps each picture with the timestamp of the push delivering its first segment; `DecodedFrame` gains `pub timestamp: Option<i64>` (`None` for plain `push_annexb`). Play uses this instead of maintaining a separate sorted pts queue in its adapter, so missing or duplicate packet timestamps cannot shift other pictures' timing.
- `MotionField::cell_at` uses an unchecked index path after its existing bounds validation (flags are allocated at `cols_4 * rows_4` by every constructor; motion is empty or same-sized). Measured noise-neutral on the bench (HEVC 1080p within host drift); kept as strictly fewer checks on a hot accessor. Vendored tests (893) and Play differentials pass.

`git log -- vendor/oxideav-h265` lists every local change.
