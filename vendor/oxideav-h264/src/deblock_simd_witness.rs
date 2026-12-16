//! SIMD witness kernels for the fearless_simd qualification (owner
//! directive 2026-12-16). Transcriptions of the production
//! `filter_lines_luma16` deblocking kernel into three explicit forms:
//!
//! * [`filter_lines_luma16_fearless`] — portable `fearless_simd`,
//!   fixed-width `i16x16`, generic over the SIMD level.
//! * `filter_lines_luma16_stdsimd` — `std::simd` portable SIMD
//!   (behind the crate's `nightly` feature).
//! * `filter_lines_luma16_neon` — explicit aarch64 NEON intrinsics.
//!
//! All three must agree bit-exactly with the production i32/i16
//! scalar-shaped kernels; the differential tests live here and the
//! timing harness extends `deblock_spike`'s. Licensing note: the
//! arithmetic is transcribed from this crate's own kernels (ITU-T
//! H.264 §8.7.2 equations), not from ffmpeg/dav1d assembly.

use crate::deblock::EdgeLines16;

// --------------------------------------------------------------------
// fearless_simd portable transcription.
// --------------------------------------------------------------------

use fearless_simd::{i16x16, prelude::*};

/// Bit-exact portable transcription of
/// [`crate::deblock::filter_lines_luma16`] into fixed-width `i16x16`
/// lanes. `bs16`/`tc16` are the per-lane boundary strengths and
/// clipping coefficients pre-narrowed to i16 (values provably fit:
/// bS in 0..=4, tc0 in 0..=25 at 8-bit).
#[inline]
pub(crate) fn filter_lines_luma16_fearless<S: Simd>(
    simd: S,
    e: &mut EdgeLines16<16>,
    bs16: &[i16; 16],
    tc16: &[i16; 16],
    alpha: i32,
    beta: i32,
    max: i32,
) {
    let alpha_s = alpha as i16;
    let beta_s = beta as i16;
    let max_s = max as i16;
    let strong_near_s = (alpha_s >> 2) + 2;

    let zero = i16x16::splat(simd, 0);
    let one = i16x16::splat(simd, 1);
    let two = i16x16::splat(simd, 2);
    let four = i16x16::splat(simd, 4);
    let alpha = i16x16::splat(simd, alpha_s);
    let beta = i16x16::splat(simd, beta_s);
    let max = i16x16::splat(simd, max_s);
    let strong_near = i16x16::splat(simd, strong_near_s);

    let bs = i16x16::from_slice(simd, bs16);
    let tc0 = i16x16::from_slice(simd, tc16);

    let p0 = i16x16::from_slice(simd, &e.p[0]);
    let p1 = i16x16::from_slice(simd, &e.p[1]);
    let p2 = i16x16::from_slice(simd, &e.p[2]);
    let p3 = i16x16::from_slice(simd, &e.p[3]);
    let q0 = i16x16::from_slice(simd, &e.q[0]);
    let q1 = i16x16::from_slice(simd, &e.q[1]);
    let q2 = i16x16::from_slice(simd, &e.q[2]);
    let q3 = i16x16::from_slice(simd, &e.q[3]);

    // eq. 8-460.
    let on = bs.simd_ne(zero)
        & (p0 - q0).abs().simd_lt(alpha)
        & (p1 - p0).abs().simd_lt(beta)
        & (q1 - q0).abs().simd_lt(beta);
    // eqs. 8-463 / 8-464.
    let ap = (p2 - p0).abs().simd_lt(beta);
    let aq = (q2 - q0).abs().simd_lt(beta);
    // §8.7.2.3 (bS < 4): eqs. 8-465, 8-467..8-473.
    let tc = tc0 + ap.select(one, zero) + aq.select(one, zero);
    let ntc = zero - tc;
    let delta = ((((q0 - p0) << 2_u32) + (p1 - q1) + four) >> 3_u32)
        .max(ntc)
        .min(tc);
    let avg = (p0 + q0 + one) >> 1_u32;
    let n_p0 = (p0 + delta).max(zero).min(max);
    let n_q0 = (q0 - delta).max(zero).min(max);
    let ntc0 = zero - tc0;
    let n_p1 = ap.select(
        p1 + (((p2 + avg) - (p1 << 1_u32)) >> 1_u32).max(ntc0).min(tc0),
        p1,
    );
    let n_q1 = aq.select(
        q1 + (((q2 + avg) - (q1 << 1_u32)) >> 1_u32).max(ntc0).min(tc0),
        q1,
    );
    // §8.7.2.4 (bS = 4): eqs. 8-476..8-489.
    let near = (p0 - q0).abs().simd_lt(strong_near);
    let sp = ap & near;
    let sq = aq & near;
    let s_p0 = sp.select(
        (p2 + (p1 << 1_u32) + (p0 << 1_u32) + (q0 << 1_u32) + q1 + four) >> 3_u32,
        ((p1 << 1_u32) + p0 + q1 + two) >> 2_u32,
    );
    let s_p1 = sp.select((p2 + p1 + p0 + q0 + two) >> 2_u32, p1);
    let s_p2 = sp.select(
        ((p3 << 1_u32) + (p2 << 1_u32) + p2 + p1 + p0 + q0 + four) >> 3_u32,
        p2,
    );
    let s_q0 = sq.select(
        (p1 + (p0 << 1_u32) + (q0 << 1_u32) + (q1 << 1_u32) + q2 + four) >> 3_u32,
        ((q1 << 1_u32) + q0 + p1 + two) >> 2_u32,
    );
    let s_q1 = sq.select((p0 + q0 + q1 + q2 + two) >> 2_u32, q1);
    let s_q2 = sq.select(
        ((q3 << 1_u32) + (q2 << 1_u32) + q2 + q1 + q0 + p0 + four) >> 3_u32,
        q2,
    );
    let strong = bs.simd_ge(four);
    let r_p0 = on.select(strong.select(s_p0, n_p0), p0);
    let r_p1 = on.select(strong.select(s_p1, n_p1), p1);
    let r_p2 = on.select(strong.select(s_p2, p2), p2);
    let r_q0 = on.select(strong.select(s_q0, n_q0), q0);
    let r_q1 = on.select(strong.select(s_q1, n_q1), q1);
    let r_q2 = on.select(strong.select(s_q2, q2), q2);

    r_p0.store_slice(&mut e.p[0]);
    r_p1.store_slice(&mut e.p[1]);
    r_p2.store_slice(&mut e.p[2]);
    r_q0.store_slice(&mut e.q[0]);
    r_q1.store_slice(&mut e.q[1]);
    r_q2.store_slice(&mut e.q[2]);
}

// --------------------------------------------------------------------
// std::simd portable transcription (nightly feature only).
// --------------------------------------------------------------------

#[cfg(feature = "nightly")]
pub(crate) mod stdsimd {
    use crate::deblock::EdgeLines16;
    use std::simd::prelude::*;

    /// Bit-exact portable transcription of
    /// [`crate::deblock::filter_lines_luma16`] into `std::simd`
    /// fixed-width `i16x16` lanes — same shape as the fearless
    /// transcription so the two portable APIs compare directly.
    #[inline]
    pub(crate) fn filter_lines_luma16_stdsimd(
        e: &mut EdgeLines16<16>,
        bs16: &[i16; 16],
        tc16: &[i16; 16],
        alpha: i32,
        beta: i32,
        max: i32,
    ) {
        let alpha_s = alpha as i16;
        let beta_s = beta as i16;
        let max_s = max as i16;
        let strong_near_s = (alpha_s >> 2) + 2;

        let zero = i16x16::splat(0);
        let one = i16x16::splat(1);
        let two = i16x16::splat(2);
        let four = i16x16::splat(4);
        let alpha = i16x16::splat(alpha_s);
        let beta = i16x16::splat(beta_s);
        let max = i16x16::splat(max_s);
        let strong_near = i16x16::splat(strong_near_s);

        let bs = i16x16::from_array(*bs16);
        let tc0 = i16x16::from_array(*tc16);

        let p0 = i16x16::from_array(e.p[0]);
        let p1 = i16x16::from_array(e.p[1]);
        let p2 = i16x16::from_array(e.p[2]);
        let p3 = i16x16::from_array(e.p[3]);
        let q0 = i16x16::from_array(e.q[0]);
        let q1 = i16x16::from_array(e.q[1]);
        let q2 = i16x16::from_array(e.q[2]);
        let q3 = i16x16::from_array(e.q[3]);

        let on = bs.simd_ne(zero)
            & (p0 - q0).abs().simd_lt(alpha)
            & (p1 - p0).abs().simd_lt(beta)
            & (q1 - q0).abs().simd_lt(beta);
        let ap = (p2 - p0).abs().simd_lt(beta);
        let aq = (q2 - q0).abs().simd_lt(beta);
        let tc = tc0 + ap.select(one, zero) + aq.select(one, zero);
        let ntc = zero - tc;
        let delta = ((((q0 - p0) << 2) + (p1 - q1) + four) >> 3)
            .simd_max(ntc)
            .simd_min(tc);
        let avg = (p0 + q0 + one) >> 1;
        let n_p0 = (p0 + delta).simd_max(zero).simd_min(max);
        let n_q0 = (q0 - delta).simd_max(zero).simd_min(max);
        let ntc0 = zero - tc0;
        let n_p1 = ap.select(
            p1 + (((p2 + avg) - (p1 << 1)) >> 1).simd_max(ntc0).simd_min(tc0),
            p1,
        );
        let n_q1 = aq.select(
            q1 + (((q2 + avg) - (q1 << 1)) >> 1).simd_max(ntc0).simd_min(tc0),
            q1,
        );
        let near = (p0 - q0).abs().simd_lt(strong_near);
        let sp = ap & near;
        let sq = aq & near;
        let s_p0 = sp.select(
            (p2 + (p1 << 1) + (p0 << 1) + (q0 << 1) + q1 + four) >> 3,
            ((p1 << 1) + p0 + q1 + two) >> 2,
        );
        let s_p1 = sp.select((p2 + p1 + p0 + q0 + two) >> 2, p1);
        let s_p2 = sp.select(
            ((p3 << 1) + (p2 << 1) + p2 + p1 + p0 + q0 + four) >> 3,
            p2,
        );
        let s_q0 = sq.select(
            (p1 + (p0 << 1) + (q0 << 1) + (q1 << 1) + q2 + four) >> 3,
            ((q1 << 1) + q0 + p1 + two) >> 2,
        );
        let s_q1 = sq.select((p0 + q0 + q1 + q2 + two) >> 2, q1);
        let s_q2 = sq.select(
            ((q3 << 1) + (q2 << 1) + q2 + q1 + q0 + p0 + four) >> 3,
            q2,
        );
        let strong = bs.simd_ge(four);
        e.p[0] = on.select(strong.select(s_p0, n_p0), p0).to_array();
        e.p[1] = on.select(strong.select(s_p1, n_p1), p1).to_array();
        e.p[2] = on.select(strong.select(s_p2, p2), p2).to_array();
        e.q[0] = on.select(strong.select(s_q0, n_q0), q0).to_array();
        e.q[1] = on.select(strong.select(s_q1, n_q1), q1).to_array();
        e.q[2] = on.select(strong.select(s_q2, q2), q2).to_array();
    }
}

// --------------------------------------------------------------------
// Explicit aarch64 NEON intrinsics transcription.
// --------------------------------------------------------------------

#[cfg(target_arch = "aarch64")]
pub(crate) mod neon {
    use crate::deblock::EdgeLines16;
    use core::arch::aarch64::*;

    /// One 8-lane half of the kernel. All inputs are the lane values
    /// for this half; scalar constants are pre-splatted by the caller.
    /// Returns the six output lines (p0, p1, p2, q0, q1, q2).
    ///
    /// SAFETY: requires the NEON target feature, which is baseline on
    /// every aarch64 target this crate builds for; the caller gate
    /// documents the invariant once per invocation.
    #[inline]
    #[allow(clippy::too_many_arguments)]
    unsafe fn kernel8(
        p0: int16x8_t,
        p1: int16x8_t,
        p2: int16x8_t,
        p3: int16x8_t,
        q0: int16x8_t,
        q1: int16x8_t,
        q2: int16x8_t,
        q3: int16x8_t,
        bs: int16x8_t,
        tc0: int16x8_t,
        alpha: int16x8_t,
        beta: int16x8_t,
        max: int16x8_t,
        strong_near: int16x8_t,
    ) -> (int16x8_t, int16x8_t, int16x8_t, int16x8_t, int16x8_t, int16x8_t) {
        unsafe {
            let zero = vdupq_n_s16(0);
            let one = vdupq_n_s16(1);
            let two = vdupq_n_s16(2);
            let four = vdupq_n_s16(4);

            // eq. 8-460. NEON comparisons yield all-ones/all-zeroes
            // masks as unsigned; reinterpreting is bit-exact.
            let m_ne = vmvnq_u16(vceqq_s16(bs, zero));
            let m_d0 = vcltq_s16(vabsq_s16(vsubq_s16(p0, q0)), alpha);
            let m_dp = vcltq_s16(vabsq_s16(vsubq_s16(p1, p0)), beta);
            let m_dq = vcltq_s16(vabsq_s16(vsubq_s16(q1, q0)), beta);
            let on = vandq_u16(vandq_u16(m_ne, m_d0), vandq_u16(m_dp, m_dq));
            // eqs. 8-463 / 8-464.
            let ap = vcltq_s16(vabsq_s16(vsubq_s16(p2, p0)), beta);
            let aq = vcltq_s16(vabsq_s16(vsubq_s16(q2, q0)), beta);
            // §8.7.2.3.
            let ap1 = vreinterpretq_s16_u16(vandq_u16(ap, vreinterpretq_u16_s16(one)));
            let aq1 = vreinterpretq_s16_u16(vandq_u16(aq, vreinterpretq_u16_s16(one)));
            let tc = vaddq_s16(vaddq_s16(tc0, ap1), aq1);
            let ntc = vsubq_s16(zero, tc);
            let raw = vshrq_n_s16(
                vaddq_s16(
                    vaddq_s16(vshlq_n_s16(vsubq_s16(q0, p0), 2), vsubq_s16(p1, q1)),
                    four,
                ),
                3,
            );
            let delta = vminq_s16(vmaxq_s16(raw, ntc), tc);
            let avg = vshrq_n_s16(vaddq_s16(vaddq_s16(p0, q0), one), 1);
            let n_p0 = vminq_s16(vmaxq_s16(vaddq_s16(p0, delta), zero), max);
            let n_q0 = vminq_s16(vmaxq_s16(vsubq_s16(q0, delta), zero), max);
            let ntc0 = vsubq_s16(zero, tc0);
            let corr_p = vminq_s16(
                vmaxq_s16(
                    vshrq_n_s16(vsubq_s16(vaddq_s16(p2, avg), vshlq_n_s16(p1, 1)), 1),
                    ntc0,
                ),
                tc0,
            );
            let corr_q = vminq_s16(
                vmaxq_s16(
                    vshrq_n_s16(vsubq_s16(vaddq_s16(q2, avg), vshlq_n_s16(q1, 1)), 1),
                    ntc0,
                ),
                tc0,
            );
            let n_p1 = vbslq_s16(ap, vaddq_s16(p1, corr_p), p1);
            let n_q1 = vbslq_s16(aq, vaddq_s16(q1, corr_q), q1);
            // §8.7.2.4.
            let near = vcltq_s16(vabsq_s16(vsubq_s16(p0, q0)), strong_near);
            let sp = vandq_u16(ap, near);
            let sq = vandq_u16(aq, near);
            let s_p0 = vbslq_s16(
                sp,
                vshrq_n_s16(
                    vaddq_s16(
                        vaddq_s16(
                            vaddq_s16(vaddq_s16(p2, vshlq_n_s16(p1, 1)), vshlq_n_s16(p0, 1)),
                            vaddq_s16(vshlq_n_s16(q0, 1), q1),
                        ),
                        four,
                    ),
                    3,
                ),
                vshrq_n_s16(
                    vaddq_s16(vaddq_s16(vaddq_s16(vshlq_n_s16(p1, 1), p0), q1), two),
                    2,
                ),
            );
            let s_p1 = vbslq_s16(
                sp,
                vshrq_n_s16(vaddq_s16(vaddq_s16(vaddq_s16(p2, p1), vaddq_s16(p0, q0)), two), 2),
                p1,
            );
            let s_p2 = vbslq_s16(
                sp,
                vshrq_n_s16(
                    vaddq_s16(
                        vaddq_s16(
                            vaddq_s16(vaddq_s16(vshlq_n_s16(p3, 1), vshlq_n_s16(p2, 1)), p2),
                            vaddq_s16(vaddq_s16(p1, p0), q0),
                        ),
                        four,
                    ),
                    3,
                ),
                p2,
            );
            let s_q0 = vbslq_s16(
                sq,
                vshrq_n_s16(
                    vaddq_s16(
                        vaddq_s16(
                            vaddq_s16(vaddq_s16(p1, vshlq_n_s16(p0, 1)), vshlq_n_s16(q0, 1)),
                            vaddq_s16(vshlq_n_s16(q1, 1), q2),
                        ),
                        four,
                    ),
                    3,
                ),
                vshrq_n_s16(
                    vaddq_s16(vaddq_s16(vaddq_s16(vshlq_n_s16(q1, 1), q0), p1), two),
                    2,
                ),
            );
            let s_q1 = vbslq_s16(
                sq,
                vshrq_n_s16(vaddq_s16(vaddq_s16(vaddq_s16(p0, q0), vaddq_s16(q1, q2)), two), 2),
                q1,
            );
            let s_q2 = vbslq_s16(
                sq,
                vshrq_n_s16(
                    vaddq_s16(
                        vaddq_s16(
                            vaddq_s16(vaddq_s16(vshlq_n_s16(q3, 1), vshlq_n_s16(q2, 1)), q2),
                            vaddq_s16(vaddq_s16(q1, q0), p0),
                        ),
                        four,
                    ),
                    3,
                ),
                q2,
            );
            let strong = vcgeq_s16(bs, four);
            let pick = |orig: int16x8_t, normal: int16x8_t, strong_v: int16x8_t| {
                vbslq_s16(on, vbslq_s16(strong, strong_v, normal), orig)
            };
            (
                pick(p0, n_p0, s_p0),
                pick(p1, n_p1, s_p1),
                pick(p2, p2, s_p2),
                pick(q0, n_q0, s_q0),
                pick(q1, n_q1, s_q1),
                pick(q2, q2, s_q2),
            )
        }
    }

    /// Bit-exact explicit-NEON transcription of
    /// [`crate::deblock::filter_lines_luma16`]. NEON is baseline on
    /// aarch64, so no runtime dispatch is needed.
    #[inline]
    pub(crate) fn filter_lines_luma16_neon(
        e: &mut EdgeLines16<16>,
        bs16: &[i16; 16],
        tc16: &[i16; 16],
        alpha: i32,
        beta: i32,
        max: i32,
    ) {
        // SAFETY: NEON is a baseline target feature on aarch64.
        unsafe {
            let alpha_s = alpha as i16;
            let beta_s = beta as i16;
            let max_s = max as i16;
            let strong_near_s = (alpha_s >> 2) + 2;
            let alpha = vdupq_n_s16(alpha_s);
            let beta = vdupq_n_s16(beta_s);
            let max = vdupq_n_s16(max_s);
            let strong_near = vdupq_n_s16(strong_near_s);
            for half in 0..2 {
                let o = half * 8;
                let p0 = vld1q_s16(e.p[0][o..].as_ptr());
                let p1 = vld1q_s16(e.p[1][o..].as_ptr());
                let p2 = vld1q_s16(e.p[2][o..].as_ptr());
                let p3 = vld1q_s16(e.p[3][o..].as_ptr());
                let q0 = vld1q_s16(e.q[0][o..].as_ptr());
                let q1 = vld1q_s16(e.q[1][o..].as_ptr());
                let q2 = vld1q_s16(e.q[2][o..].as_ptr());
                let q3 = vld1q_s16(e.q[3][o..].as_ptr());
                let bs = vld1q_s16(bs16[o..].as_ptr());
                let tc0 = vld1q_s16(tc16[o..].as_ptr());
                let (r_p0, r_p1, r_p2, r_q0, r_q1, r_q2) = kernel8(
                    p0, p1, p2, p3, q0, q1, q2, q3, bs, tc0, alpha, beta, max, strong_near,
                );
                vst1q_s16(e.p[0][o..].as_mut_ptr(), r_p0);
                vst1q_s16(e.p[1][o..].as_mut_ptr(), r_p1);
                vst1q_s16(e.p[2][o..].as_mut_ptr(), r_p2);
                vst1q_s16(e.q[0][o..].as_mut_ptr(), r_q0);
                vst1q_s16(e.q[1][o..].as_mut_ptr(), r_q1);
                vst1q_s16(e.q[2][o..].as_mut_ptr(), r_q2);
            }
        }
    }
}

// --------------------------------------------------------------------
// Differential correctness and timing harness (witness, cfg(test)).
// --------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deblock::{EdgeLines, filter_lines_luma, filter_lines_luma16};

    pub(crate) struct Rng(pub u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
    }

    /// Same case generator as deblock_spike so the witnesses measure
    /// the identical distribution: mostly-smooth edge neighborhoods,
    /// realistic nonzero/strong lane mix.
    pub(crate) fn gen_case(rng: &mut Rng) -> (EdgeLines16<16>, [i32; 16], [i32; 16], i32, i32) {
        let mut e = EdgeLines16::<16>::new();
        for i in 0..4 {
            for k in 0..16 {
                let base = 30 + (rng.next() % 200) as i32;
                let jitter = if rng.next() % 4 == 0 {
                    (rng.next() % 120) as i32 - 60
                } else {
                    (rng.next() % 9) as i32 - 4
                };
                e.p[i][k] = (base + jitter).clamp(0, 255) as i16;
                e.q[i][k] = (base + (rng.next() % 9) as i32 - 4).clamp(0, 255) as i16;
            }
        }
        let mut bs = [0i32; 16];
        for seg in 0..4 {
            let r = rng.next() % 100;
            let v = if r < 8 {
                0
            } else if r < 27 {
                4
            } else {
                (1 + rng.next() % 3) as i32
            };
            for k in seg * 4..seg * 4 + 4 {
                bs[k] = v;
            }
        }
        let tc0: [i32; 16] = std::array::from_fn(|_| (rng.next() % 15) as i32);
        let alpha = 4 + (rng.next() % 150) as i32;
        let beta = 2 + (rng.next() % 40) as i32;
        (e, bs, tc0, alpha, beta)
    }

    pub(crate) fn narrow16(v: &[i32; 16]) -> [i16; 16] {
        std::array::from_fn(|k| v[k] as i16)
    }

    /// Oracle: run the production i32 kernel on widened inputs and
    /// compare against a closure over the i16 lanes.
    fn check_case(
        case: usize,
        e0: &EdgeLines16<16>,
        bs: &[i32; 16],
        tc0: &[i32; 16],
        alpha: i32,
        beta: i32,
        run: impl Fn(&mut EdgeLines16<16>),
    ) {
        let mut oracle = EdgeLines::<16> {
            p: e0.p.map(|row| row.map(i32::from)),
            q: e0.q.map(|row| row.map(i32::from)),
        };
        filter_lines_luma(&mut oracle, bs, tc0, alpha, beta, 255);
        let mut actual = *e0;
        run(&mut actual);
        for i in 0..4 {
            for k in 0..16 {
                assert_eq!(
                    oracle.p[i][k],
                    i32::from(actual.p[i][k]),
                    "p[{i}][{k}] case {case}: input p={:?} q={:?} bs={bs:?} tc0={tc0:?} alpha={alpha} beta={beta}",
                    e0.p[i],
                    e0.q[i]
                );
                assert_eq!(
                    oracle.q[i][k],
                    i32::from(actual.q[i][k]),
                    "q[{i}][{k}] case {case}"
                );
            }
        }
    }

    #[test]
    fn fearless_matches_i32_luma() {
        let level = fearless_simd::Level::new();
        let mut rng = Rng(0x243F6A8885A308D3);
        for case in 0..2000 {
            let (e, bs, tc0, alpha, beta) = gen_case(&mut rng);
            let bs16 = narrow16(&bs);
            let tc16 = narrow16(&tc0);
            check_case(case, &e, &bs, &tc0, alpha, beta, |e16| {
                fearless_simd::dispatch!(level, simd => filter_lines_luma16_fearless(
                    simd, e16, &bs16, &tc16, alpha, beta, 255
                ));
            });
        }
    }

    #[cfg(feature = "nightly")]
    #[test]
    fn stdsimd_matches_i32_luma() {
        let mut rng = Rng(0x243F6A8885A308D3);
        for case in 0..2000 {
            let (e, bs, tc0, alpha, beta) = gen_case(&mut rng);
            let bs16 = narrow16(&bs);
            let tc16 = narrow16(&tc0);
            check_case(case, &e, &bs, &tc0, alpha, beta, |e16| {
                stdsimd::filter_lines_luma16_stdsimd(e16, &bs16, &tc16, alpha, beta, 255);
            });
        }
    }

    #[cfg(target_arch = "aarch64")]
    #[test]
    fn neon_matches_i32_luma() {
        let mut rng = Rng(0x243F6A8885A308D3);
        for case in 0..2000 {
            let (e, bs, tc0, alpha, beta) = gen_case(&mut rng);
            let bs16 = narrow16(&bs);
            let tc16 = narrow16(&tc0);
            check_case(case, &e, &bs, &tc0, alpha, beta, |e16| {
                neon::filter_lines_luma16_neon(e16, &bs16, &tc16, alpha, beta, 255);
            });
        }
    }

    /// The i16 autovec kernel as the control — same oracle, proving
    /// the harness itself agrees with the established differential.
    #[test]
    fn autovec_control_matches_i32_luma() {
        let mut rng = Rng(0x243F6A8885A308D3);
        for case in 0..2000 {
            let (e, bs, tc0, alpha, beta) = gen_case(&mut rng);
            check_case(case, &e, &bs, &tc0, alpha, beta, |e16| {
                filter_lines_luma16(e16, &bs, &tc0, alpha, beta, 255);
            });
        }
    }












    #[inline(never)]
    fn consume_lines(lines: &EdgeLines16, acc: &mut i64) {
        // black-boxing the struct reference forces every output store to
        // materialize without measuring per-lane extraction cost.
        let lines = std::hint::black_box(lines);
        *acc += i64::from(lines.p[0][0]) + i64::from(lines.q[1][15]);
    }

    #[test]
    #[ignore]
    fn bench_witness_variants() {
        let level = fearless_simd::Level::new();
        let mut rng = Rng(0xDEADBEEF);
        let cases: Vec<_> = (0..64).map(|_| gen_case(&mut rng)).collect();
        let rounds = 2000;
        let mut acc = 0i64;

        let t0 = std::time::Instant::now();
        for _ in 0..rounds {
            for (e, bs, tc0, alpha, beta) in &cases {
                let mut lines = *e;
                filter_lines_luma16(&mut lines, bs, tc0, *alpha, *beta, 255);
                consume_lines(&lines, &mut acc);
            }
        }
        let autovec_ns = t0.elapsed().as_nanos() as f64 / (rounds * 64) as f64;

        // fearless_simd: the bs/tc0 narrowing is outside the timed
        // region because production integration would store them
        // narrow (same argument as the u8 edge-line load).
        let pre: Vec<_> = cases
            .iter()
            .map(|(e, bs, tc0, alpha, beta)| (*e, narrow16(bs), narrow16(tc0), *alpha, *beta))
            .collect();
        let t1 = std::time::Instant::now();
        for _ in 0..rounds {
            for (e, bs16, tc16, alpha, beta) in &pre {
                let mut lines = *e;
                fearless_simd::dispatch!(level, simd => filter_lines_luma16_fearless(
                    simd, &mut lines, bs16, tc16, *alpha, *beta, 255
                ));
                consume_lines(&lines, &mut acc);
            }
        }
        let fearless_ns = t1.elapsed().as_nanos() as f64 / (rounds * 64) as f64;

        #[cfg(feature = "nightly")]
        let stdsimd_ns = {
            let t2 = std::time::Instant::now();
            for _ in 0..rounds {
                for (e, bs16, tc16, alpha, beta) in &pre {
                    let mut lines = *e;
                    stdsimd::filter_lines_luma16_stdsimd(&mut lines, bs16, tc16, *alpha, *beta, 255);
                    consume_lines(&lines, &mut acc);
                }
            }
            t2.elapsed().as_nanos() as f64 / (rounds * 64) as f64
        };
        #[cfg(not(feature = "nightly"))]
        let stdsimd_ns = f64::NAN;

        #[cfg(target_arch = "aarch64")]
        let neon_ns = {
            let t3 = std::time::Instant::now();
            for _ in 0..rounds {
                for (e, bs16, tc16, alpha, beta) in &pre {
                    let mut lines = *e;
                    neon::filter_lines_luma16_neon(&mut lines, bs16, tc16, *alpha, *beta, 255);
                    consume_lines(&lines, &mut acc);
                }
            }
            t3.elapsed().as_nanos() as f64 / (rounds * 64) as f64
        };
        #[cfg(not(target_arch = "aarch64"))]
        let neon_ns = f64::NAN;

        println!(
            "WITNESS deblock-luma16 per-invocation ns: autovec-i16={autovec_ns:.1} \
             fearless={fearless_ns:.1} stdsimd={stdsimd_ns:.1} neon={neon_ns:.1} (acc {acc})"
        );
    }
}
