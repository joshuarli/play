# fearless_simd provenance

- Upstream: https://github.com/linebender/fearless_simd
- Revision: `2ac6acd` (release v1.3.0, 2026-11-24)
- License: Apache-2.0 OR MIT (both texts included)
- Vendored: 2026-12-16, core crate only (`fearless_simd/`); the optional
  procedural-macro crates (`fearless_simd_macros`, `fearless_simd_dev_macros`,
  `fearless_simd_gen`) and the test crate are not vendored per the owner
  direction to prefer the dependency-free core API.
- Modifications: none yet; any local changes must be recorded here.

Owner direction (2026-12-16): evaluate and preferentially adopt as Play's
portable SIMD foundation, starting with the H.264 deblocking and
interpolation witnesses. Compare against autovectorized scalar, std::simd
and explicit NEON, LLVM and Forge independently, with bit-exactness and
machine-code inspection. Adopt incrementally; benchmarks decide.
