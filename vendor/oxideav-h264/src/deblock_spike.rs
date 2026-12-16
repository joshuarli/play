//! SIMD feasibility spike for the deblocking kernel family (owner
//! directive 2026-12-16 item 3). Measurement-only: variants of
//! `filter_lines_luma`/`filter_lines_chroma` at narrower arithmetic
//! width, with differential correctness against the production i32
//! kernels and an ignored timing harness.
//!
//! Range analysis (bit_depth 8, samples provably 0..=255 because plane
//! stores clip): the widest intermediate is the strong-filter sum
//! `2*p3 + 3*p2 + p1 + p0 + q0 + 4` <= 2044 and the delta numerator
//! `((q0-p0)<<2) + (p1-q1) + 4` within +/-1279. i16 headroom is 14x at
//! 8-bit. At 10/12-bit the same sums reach 32k+ and overflow i16, so
//! the narrow path is only valid for 8-bit content — integration must
//! gate on bit_depth == 8.

// --------------------------------------------------------------------
// Differential correctness and timing harness (spike-only, cfg(test)).
// --------------------------------------------------------------------

use crate::deblock::{
    EdgeLines, EdgeLines16, filter_lines_chroma, filter_lines_chroma16, filter_lines_luma,
    filter_lines_luma16,
};

struct Rng(u64);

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

fn gen_case<const N: usize>(rng: &mut Rng) -> (EdgeLines<N>, [i32; N], [i32; N], i32, i32) {
    let mut e = EdgeLines::<N>::new();
    for i in 0..4 {
        for k in 0..N {
            // Pixel data: mostly smooth-with-small-noise (realistic
            // edge neighborhoods), occasionally contrasty.
            let base = 30 + (rng.next() % 200) as i32;
            let jitter = if rng.next() % 4 == 0 {
                (rng.next() % 120) as i32 - 60
            } else {
                (rng.next() % 9) as i32 - 4
            };
            e.p[i][k] = (base + jitter).clamp(0, 255);
            e.q[i][k] = (base + (rng.next() % 9) as i32 - 4).clamp(0, 255);
        }
    }
    // bs constant within each 4-lane segment (the real structure),
    // matching the measured lane distribution: ~92% nonzero, ~19% strong.
    let mut bs = [0i32; N];
    for seg in 0..N / 4 {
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
    let tc0: [i32; N] = std::array::from_fn(|_| (rng.next() % 15) as i32);
    let alpha = 4 + (rng.next() % 150) as i32;
    let beta = 2 + (rng.next() % 40) as i32;
    (e, bs, tc0, alpha, beta)
}

#[test]
fn i16_matches_i32_luma() {
    let mut rng = Rng(0x243F6A8885A308D3);
    for case in 0..2000 {
        let (mut e32, bs, tc0, alpha, beta) = gen_case::<16>(&mut rng);
        let mut e16p = [[0i16; 16]; 4];
        let mut e16q = [[0i16; 16]; 4];
        let original = EdgeLines::<16> {
            p: e32.p,
            q: e32.q,
        };
        for i in 0..4 {
            for k in 0..16 {
                e16p[i][k] = e32.p[i][k] as i16;
                e16q[i][k] = e32.q[i][k] as i16;
            }
        }
        filter_lines_luma(&mut e32, &bs, &tc0, alpha, beta, 255);
        let mut e16 = EdgeLines16::<16> { p: e16p, q: e16q };
        filter_lines_luma16(&mut e16, &bs, &tc0, alpha, beta, 255);
        let e16p = e16.p;
        let e16q = e16.q;
        for i in 0..4 {
            for k in 0..16 {
                assert_eq!(
                    e32.p[i][k], i32::from(e16p[i][k]),
                    "p[{i}][{k}] case {case}: input p={:?} q={:?} bs={bs:?} tc0={tc0:?} alpha={alpha} beta={beta}",
                    original.p[i], original.q[i]
                );
                assert_eq!(
                    e32.q[i][k], i32::from(e16q[i][k]),
                    "q[{i}][{k}] case {case}",
                );
            }
        }
    }
}

#[test]
#[ignore]
fn bench_deblock_variants() {
    let mut rng = Rng(0xDEADBEEF);
    let cases: Vec<_> = (0..64).map(|_| gen_case::<16>(&mut rng)).collect();
    let rounds = 2000;
    // variant 1: production i32 kernel.
    let t0 = std::time::Instant::now();
    let mut acc = 0i64;
    for _ in 0..rounds {
        for (e, bs, tc0, alpha, beta) in &cases {
            let mut lines = EdgeLines::<16> { p: e.p, q: e.q };
            filter_lines_luma(&mut lines, bs, tc0, *alpha, *beta, 255);
            acc += i64::from(lines.p[0][0]);
        }
    }
    let i32_ns = t0.elapsed().as_nanos() as f64 / (rounds * 64) as f64;
    // variant 2: i16 kernel on pre-narrowed storage (integration ideal:
    // the edge lines would be loaded narrow directly).
    let t1 = std::time::Instant::now();
    for _ in 0..rounds {
        for (e, bs, tc0, alpha, beta) in &cases {
            let mut p16 = [[0i16; 16]; 4];
            let mut q16 = [[0i16; 16]; 4];
            for i in 0..4 {
                for k in 0..16 {
                    p16[i][k] = e.p[i][k] as i16;
                    q16[i][k] = e.q[i][k] as i16;
                }
            }
            let mut e16 = EdgeLines16::<16> { p: p16, q: q16 };
            filter_lines_luma16(&mut e16, bs, tc0, *alpha, *beta, 255);
            acc += i64::from(e16.p[0][0]);
        }
    }
    let i16_with_convert = t1.elapsed().as_nanos() as f64 / (rounds * 64) as f64;
    // variant 3: i16 kernel excluding conversion (pre-narrowed inputs,
    // measures pure kernel delta; conversion amortizes in load/store).
    let pre: Vec<_> = cases
        .iter()
        .map(|(e, bs, tc0, alpha, beta)| {
            let mut p16 = [[0i16; 16]; 4];
            let mut q16 = [[0i16; 16]; 4];
            for i in 0..4 {
                for k in 0..16 {
                    p16[i][k] = e.p[i][k] as i16;
                    q16[i][k] = e.q[i][k] as i16;
                }
            }
            (p16, q16, *bs, *tc0, *alpha, *beta)
        })
        .collect();
    let t2 = std::time::Instant::now();
    for _ in 0..rounds {
        for (p16, q16, bs, tc0, alpha, beta) in &pre {
            let mut e16 = EdgeLines16::<16> { p: *p16, q: *q16 };
            filter_lines_luma16(&mut e16, bs, tc0, *alpha, *beta, 255);
            acc += i64::from(e16.p[0][0]);
        }
    }
    let i16_pure = t2.elapsed().as_nanos() as f64 / (rounds * 64) as f64;
    println!("SPIKE deblock-luma per-invocation ns: i32={i32_ns:.1} i16+boundary-convert={i16_with_convert:.1} i16-pre-narrowed={i16_pure:.1} (acc {acc})");
}
