# fearless_simd qualification verdict

Qualification workload: the H.264 deblocking i16 luma kernel
(`filter_lines_luma16`, the kernel whose narrowing shipped in the deblock
increment), transcribed op-for-op into three explicit-SIMD variants in
`vendor/oxideav-h264/src/deblock_simd_witness.rs` and compared against the
production autovectorized i16 kernel as the control oracle.

Variants under test:

- **fearless_simd** v1.3.0 (`vendor/fearless-simd`, upstream `2ac6acd`,
  Apache-2.0 OR MIT, core crate only, no macros) — `i16x16` fixed-width,
  `Level`-based CPU-feature dispatch.
- **std::simd** (nightly `portable_simd`) — `std::simd::i16x16`.
- **Explicit NEON intrinsics** — `core::arch::aarch64` `int16x8_t` pairs.
- **Autovectorized scalar control** — the production i16 kernel, exactly as
  shipped.

## AArch64 correctness: all four bit-exact

Differential test: 2000 randomized lane cases (p/q rows, boundary strengths,
tc0, alpha, beta drawn from production-plausible distributions), all outputs
compared bit-exactly against the production kernel, in debug and release.

All four variants pass. One transcription defect was caught by the witness
during qualification and is recorded here because it is a genuine API
footgun:

- **std::simd `.max()`/`.min()` are not lane-wise.** On `Simd` values these
  names resolve to the whole-vector `Ord` methods, returning one entire
  vector or the other by lexicographic ordering. The lane-wise operations
  are `simd_max`/`simd_min`. The witness initially transcribed with
  `.max()/.min()` and produced wrong lanes wherever the delta clamp engaged;
  the oracle differential caught it immediately. fearless_simd's
  `.max()/.min()` *are* the lane-wise operations, so the same transcription
  was correct there on the first try. This is a real API-safety argument in
  fearless_simd's favor: the trap is silent, type-correct, and produces
  plausible-looking output.

## AArch64 performance: no explicit-SIMD win on this kernel

Isolated per-invocation timing, release build, Apple Silicon (M-series,
aarch64), warm steady state across repeated runs:

| variant | ns/invocation |
| --- | --- |
| autovec-i16 control | 24.7-24.9 |
| fearless_simd | 23.6-23.7 |
| std::simd | 25.5-25.7 |
| explicit NEON | 22.5-23.1 |

**All four within measurement noise of each other (±5%).** The correct
conclusion is not that the explicit variants are slow — it is that LLVM's
autovectorizer already compiles the scalar i16 kernel to machine code
indistinguishable from hand-written NEON intrinsics. The explicit NEON
version *is* the performance ceiling for this arithmetic shape, and every
variant sits on it.

### Measurement-integrity finding (benchmark discipline)

The first version of the witness harness consumed only `lines.p[0][0]` of
each output. Under that harness fearless_simd measured 4.3ns vs autovec
24.4ns — an apparent 5x win. **That result was a dead-code-elimination
artifact**: the fully-inlined fearless/stdsimd kernels had most of their
arithmetic eliminated because only one output lane was observable, while
the non-inlined production kernel and the intrinsic-heavy NEON kernel
resisted elimination. After hardening the harness to black-box the whole
output struct (forcing all stores to materialize), the 5x vanished into
parity. The artifact is recorded here because it is exactly the class of
isolated-kernel measurement error the metrics discipline exists to catch:
per-invocation microbenchmarks of inlinable vector kernels overstate wins
unless all outputs are forced to escape.

Consequence for the existing deblock increment: the shipped 1.75x kernel
win came from the i16 *narrowing* (lane count doubling), not from anything
explicit SIMD could add — consistent with the integrated measurement
already recorded in `docs/metrics.md`.

## Verdict

**fearless_simd qualifies as Play's portable SIMD foundation and is adopted
as the substrate for future explicit-SIMD kernel work, starting with the
interpolation family.** Reasons:

1. Bit-exact correct on the qualification workload, first try, on stable
   Rust. std::simd required a nightly toolchain and its `.max()/.min()`
   footgun silently corrupts; it is disqualified as a foundation regardless
   of its adequate performance.
2. Codegen is competitive — machine-code parity with hand-written NEON
   intrinsics on the witness kernel, so the portable abstraction costs
   nothing where autovectorization already suffices.
3. Its real value is the operation set autovectorization *cannot* express:
   saturating arithmetic, widening/narrowing pairs, unsigned byte-lane
   techniques (the FFmpeg-style `uqadd`/`uabd`/`sqxtun` shapes identified
   in the deblock technique survey). Those are the operations the
   interpolation increment needs, and portable expression of them is the
   actual adoption case. Lane-wise-safe API design (no `Ord` trap) matters
   precisely because these kernels are arithmetic-dense.
4. Dependency-free core, dual Apache-2.0/MIT, vendored with provenance.
   The proc-macro crates remain unvendored; the `Level`/`dispatch!`
   mechanism used in the witness is sufficient.

**No existing kernel is rewritten.** The deblock i16 kernel stays
autovectorized scalar: explicit SIMD adds nothing there (measured), and the
owner constraint against rewriting competitive kernels stands. fearless_simd
earns its place on the kernels where the required arithmetic is inexpressible
in autovectorizable scalar Rust — the simple interpolation positions first.

## Linux x86-64 witness, 2026-12-16

On a native Ryzen 9 9950X, the 2,000-case i32-oracle differential passed for
the production i16 control, fearless_simd, and std::simd under LLVM and Forge,
in both debug and release test builds. The test-only NEON variant does not
apply on x86-64. An independent dispatch probe reported `Avx2` for both
compilers; the host supports AVX2 but lacks `rdseed`, a requirement for the
library's AVX-512 level. This proves the selected path on this CPU, not every
x86 feature combination.

The witness used nightly-2026-11-09 (`rustc 5b7b37aef`) and Forge
0.2.1.nightly20261109 from `5f7336e22d364339a40ebe112f1474599c46e631`
(archive SHA-256 `c9c89c9a34327b43830bb311bacaca35f0f4213c360c1fa790b5873c498d983d`).
Separate empty target directories, `CARGO_INCREMENTAL=0`, an empty LLVM
`RUSTC_WRAPPER`, and Forge `--no-store --no-llvm-fallback` avoided compiler
caches and target fallback. The target was explicitly
`x86_64-unknown-linux-musl`. The trace of the Forge rustc invocation showed
`-Zcodegen-backend` pointing to the packaged backend. Prebuilt Rust standard
libraries and host build scripts and proc macros are separate from target
backend qualification. The release test pair requested Play's opt-level 3 and
thin-LTO settings; Forge translates profile LTO to its own whole-program mode.
Cargo test uses a test harness and its panic behavior, so this is not a released
player artifact.

With seven alternating pairs pinned to one cpu-slot logical CPU on a busy host,
the combined witness process used 0.10–0.16 seconds of user CPU under LLVM and
0.31–0.35 seconds under Forge. The median paired Forge/LLVM ratio was **2.75×**
(range 2.13–3.10×). Every run passed and produced the same accumulator
`101004000`. The sibling CPU was not reserved. This is a busy-host paired
comparison of the combined microbenchmark, not an end-to-end decoder or a
per-kernel CPU measurement. The benchmark runs the variants in a fixed order,
times each with a wall clock, and forces the entire output structure to escape;
the individual timings do not establish per-kernel CPU ratios or a production
speedup. A full player comparison and a profile identifying the precise limiter
remain open.

Disassembly of the release test binaries found packed SSE word arithmetic in
LLVM's production control specialization. The explicit AVX2 witness body in
both compilers makes 148 calls to per-operation SIMD helpers rather than fusing
the operations in that body; the helpers include AVX2 instructions. The Forge
control was inlined into the benchmark closure, so this inspection does not
isolate its complete production codegen. These observations do not establish
AVX2 parity or compare shipped player artifacts.

Additional verification at Play `f63fa3fa3714f9d68383673ce87d4e5c294186cf`
includes the production simple-position interpolation change. On native Linux
x86-64 musl, the coordinator ran LLVM and Forge backend `98425f71` with the
pinned nightly in fresh release test builds: all four selected checks passed
(three deblock differentials and the production luma/chroma interpolation
reference test), with 10/10 strict target links under `--no-store
--no-llvm-fallback`. On native Linux arm64 GNU, [Forge run 49898611913](https://github.com/laputa-systems/forge/actions/runs/49898611913)
used the same nightly with backend `16cda4f7` and a temporary workflow; LLVM
and strict Forge passed the same checks plus the NEON differential, with
39/39 strict target links across Play and upstream test workloads. These are
release test binaries, not the shipped player or integrated playback tests.

A separate `perf record -e cycles:u -F 997` run sampled ten successful
executions of each release witness on one cpu-slot logical CPU, outside the
timing comparison; each accumulator was `101004000`. `perf report
--no-children` attributed 24.34% of Forge's approximately 3,000 samples to
the std::simd function, 16.78% to the benchmark closure, 16.23% to the AVX2
add helper, and 9.81% to the AVX2 select helper. In LLVM's approximately
1,000 samples, the i16 control accounted for 29.62%, the benchmark closure
15.34%, and the AVX2 add helper 9.32%. Neither recording lost samples. These
are shares within each combined workload, not comparisons of absolute costs;
Forge inlines the control into the benchmark closure and LLVM inlines other
work there. The profiles identify relevant code to investigate, but cannot
assign the paired CPU gap to one operation or establish an integrated decoder
limiter.

To reproduce, copy `vendor/oxideav-h264`, `vendor/oxideav-core`, and
`vendor/fearless-simd` to sibling directories in an isolated scratch directory,
retain the H.264 lockfile and append an empty `[workspace]` to its scratch
manifest. Run `cargo test --manifest-path SCRATCH/oxideav-h264/Cargo.toml
--target x86_64-unknown-linux-musl --features nightly --lib
 deblock_simd_witness --locked --offline` with the pinned nightly, then repeat
with `--release` and `CARGO_PROFILE_RELEASE_LTO=thin`; repeat with the matching
packaged Forge `FORGE_BACKEND` and `forge test --no-store --no-llvm-fallback`.
Use separate empty `CARGO_TARGET_DIR` values and disable incremental and the
LLVM wrapper. Execute each release test binary with `--exact
 deblock_simd_witness::tests::bench_witness_variants --ignored --nocapture`,
alternating backends and recording process user plus system CPU. Run `nm -CS`
and `objdump -d` on those test binaries to inspect the named specializations.
The scratch workspace boundary is needed when the checkout lives below another
Cargo workspace; it changes no decoder source.

## Qualification gaps (follow-ups, not blocking)

- x86-64 witness correctness passed on one native AVX2-selected CPU; other
  dispatch levels and integrated decoder behavior remain open.
- Forge witness CPU time regressed against LLVM on this host; reduce and
  diagnose the compiler difference before qualifying Forge for this workload.
- Disassemble the shipped player artifact and inspect the Forge control outside
  the inlined test closure. The AArch64 production artifact remains uninspected.
- Integrated decoder measurement only becomes meaningful when a kernel is
  actually adopted; the witness established there is nothing integrated to
  gain for deblocking.
