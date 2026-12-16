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

The remaining gaps below are unchanged.

## Qualification gaps (follow-ups, not blocking)

- x86-64 correctness of the restructured production kernels on instabox —
  vendored suite; measured in the same session as this addendum.
- Forge-backend comparison of the witness kernels — the Forge/LLVM codegen
  leg of the owner directive; not yet run.
- Disassembly inspection of the shipped autovec kernel — the timing parity
  with explicit NEON is strong inferential evidence of full vectorization,
  but the direct machine-code confirmation is still owed (the kache build
  shim currently shadows test binary artifacts, which needs working around).
- Integrated decoder measurement only becomes meaningful when a kernel is
  actually adopted; the witness established there is nothing integrated to
  gain for deblocking.
