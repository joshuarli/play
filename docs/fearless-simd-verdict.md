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

## Correctness: all four bit-exact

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

## Performance: parity everywhere, no explicit-SIMD win on this kernel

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

## x86-64 qualification addendum (2026-12-16, PLAY-78 leg 1)

The x86-64 leg ran on instabox (AMD EPYC, AVX2 + partial AVX512, rustc
1.99 stable) and produced the verdict's most important portability
finding: **on x86-64 the composition pattern matters absolutely, and
the obvious one is broken.**

Measured on the witness kernels (release, per 16x16 block):

| pattern | vertical kernel |
|---|---|
| generic `S: Simd` function through `dispatch!` | 1096 ns |
| `kernel!` wrapping a call to that generic function | 1098 ns |
| same, with `#[inline(always)]` on the generic | unchanged |
| textual body inside `kernel!` | **18.3 ns** |
| textual body inside `kernel!` + small `#[inline(always)]` helpers | **18.4 ns** |
| textual body inside the `dispatch!` closure itself | 39.1 ns |
| autovectorized scalar i16 (for reference) | 28.5 ns |
| autovectorized scalar i32, the pre-integration production shape | 96.1 ns |

Root cause, confirmed by disassembly: fearless_simd's x86 op
implementations are `#[target_feature]` kernel functions, and stable
Rust never inlines those into callers compiled without the feature —
so in any composition through ordinary functions, every single vector
op remains an out-of-line call (~160 calls per 16x16 block here).
Inlining only happens when the user's kernel body is *lexically inside*
a target-feature context: the `kernel!` macro (or upstream's `#[simd]`
proc-macro, which we do not vendor per the dependency-free-core owner
direction). Small `#[inline(always)]` helpers do inline into that
context, so kernels can still be factored — but the driving loop itself
must be textual. On aarch64 none of this applies: NEON is baseline, so
every pattern inlines and all measure the same — which is why the
aarch64-only qualification missed it, and why the aarch64 production
win in `f429bb5` was real there while the same code was a latent x86-64
regression (the pre-integration scalar autovectorizes fine on x86:
vertical 96 ns, and even the narrow scalar shape reaches 28.5 ns
because x86 LLVM vectorizes the column access aarch64 cannot).

Consequences, all validated before this note landed:

1. Production `mc.rs` is restructured: the row-loop body is written
   once in `macro_rules! narrow_simple_rows` and stamped into per-level
   `kernel!` functions (Neon / Avx2 / Sse4.2 / Sse2), selected manually
   at runtime — one arithmetic definition, every level inlining.
2. The corrected x86-64 kernel is *faster* than the best
   autovectorized scalar (18.3 vs 28.5 ns vertical), so the
   interpolation adoption remains a measured win on x86-64 too —
   roughly 5x against the pre-integration shape — but only in the
   `kernel!` structure.
3. Any future fearless_simd kernel work must follow the same rule:
   body textual inside `kernel!`, helpers small and `#[inline(always)]`,
   verified by witness on both architectures before integration.

## Forge-backend comparison (2026-12-16, PLAY-78 leg 2)

The witness suite is exactly the kernel-granular reduction the owner
directive asked for, so it was run under both backends on the same
aarch64 host (Forge v0.2.0 dev, `FORGE_NO_LLVM_FALLBACK=1` — every unit
compiled by the pure Forge backend; LLVM control built the same minute,
same sources, release profile). Per-invocation nanoseconds:

| witness shape | LLVM | Forge | reading |
|---|---|---|---|
| deblock autovec-i16 | 25.2 | 120.6 | 4.8x — autovectorization absent or far weaker |
| deblock fearless | 24.3 | 493.9 | 20x — portable-SIMD abstraction does not collapse |
| deblock explicit NEON intrinsics | 22.6 | 27.3 | near parity — intrinsics lower directly either way |
| mc horizontal FIR autovec i32 | 50.0 | 886.4 | 17x |
| mc vertical FIR autovec i32 (column-strided) | 1254.2 | 197.6 | **Forge 6x FASTER** — LLVM vectorizes the strided access into gather-emulation worse than plain scalar |
| mc vertical-fearless16 (rowwise explicit) | 30.3 | 798.2 | 26x |

The pattern is consistent: whatever explicit intrinsics express, Forge
codegen matches LLVM; everything that depends on the optimizer —
autovectorization, or inlining-plus-lowering of zero-cost portable-SIMD
abstraction layers — is where the gap lives, at 5-25x per kernel. This
is the reduction for compiler work in laputa-systems/forge, ranked by
witness spread. It also explains the whole-decoder deltas already in
metrics.md (Forge -22% to -56% on scalar-Rust decoders, parity on
assembly-heavy rav1d): decoders spend their time in exactly the kernel
shapes the right-hand column measures. (`stdsimd` printed NaN in both
runs — the copied witness workspace drops the nightly feature gate, so
that variant compiled out; harness artifact, not a measurement.)

## Autovec disassembly confirmation (2026-12-16, PLAY-78 leg 3)

Direct machine-code confirmation landed: with the kache wrapper
bypassed (`CARGO_BUILD_RUSTC_WRAPPER=` on the standalone witness
workspace, which also shadows fewer artifacts), the production
`filter_lines_luma16` autovec kernel disassembles to lane-wise NEON
from its first instructions — `dup.8h v0, w3` / `movi.8h` splats
followed by `.8h` arithmetic throughout the body. Combined with the
timing parity against explicit NEON intrinsics, the autovectorization
claim is now confirmed at both levels of evidence. x86-64 object
infrastructure on instabox additionally confirmed the restructured
production interpolation kernel: zero fearless op calls, 88 ymm uses
in `narrow_simple_rows_avx2`.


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

- Filing the Forge divergences as compiler tickets in
  laputa-systems/forge — the witness shapes above are the reductions;
  extraction into their minimal-repro ticket format is the remaining
  work.
- x86-64 witness correctness passed on one native AVX2-selected CPU; other
  dispatch levels and integrated decoder behavior remain open.
- Forge witness CPU time regressed against LLVM on this host; reduce and
  diagnose the compiler difference before qualifying Forge for this workload.
- Disassemble the shipped player artifact and inspect the Forge control outside
  the inlined test closure. The AArch64 production artifact remains uninspected.
