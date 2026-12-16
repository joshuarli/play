//! Interpolation narrowing witness for PLAY-77. Transcribes the simple
//! fractional-position families of the production `mc::luma` kernel
//! (horizontal-only, vertical-only, diagonal e/g/p/r averages) into i16
//! lanes and measures them against the production i32 shapes. The
//! cascade positions (j/i/k/q) are excluded: their intermediates reach
//! ±428400 and cannot narrow (see TODO.md).
//!
//! Range argument for 8-bit content: window samples are in 0..=255.
//! tap6 = a - 5b + 20c + 20d - 5e + f is bounded by [-2550, 10200];
//! every subsequent step is clipped or averaged into 0..=255. All
//! intermediates fit i16 with >3x headroom, so the i16 transcriptions
//! are bit-exact by construction — verified empirically below anyway.

/// 21x21 window, matching `mc::WIN` for the largest blocks.
const WIN: usize = 21;

#[inline(always)]
fn tap6_32(a: i32, b: i32, c: i32, d: i32, e: i32, f: i32) -> i32 {
    a - 5 * b + 20 * c + 20 * d - 5 * e + f
}

#[inline(always)]
fn tap6_16(a: i16, b: i16, c: i16, d: i16, e: i16, f: i16) -> i16 {
    a - 5 * b + 20 * c + 20 * d - 5 * e + f
}

// --------------------------------------------------------------------
// i32 oracle transcriptions — exact production loop shapes.
// --------------------------------------------------------------------

/// Production horizontal-only family ((x_frac, 0)) at arbitrary size.
pub(crate) fn horizontal_i32(
    win: &[i32; WIN * WIN],
    ws: usize,
    x_frac: u8,
    w: usize,
    h: usize,
    max_v: i32,
    dst: &mut [i32],
    dst_stride: usize,
) {
    let g = |x: usize, y: usize| win[(y + 2) * ws + x + 2];
    let b1 = |x: usize, yy: usize| {
        let r = &win[yy * ws + x..yy * ws + x + 6];
        tap6_32(r[0], r[1], r[2], r[3], r[4], r[5])
    };
    let half = |v1: i32| clip1_32((v1 + 16) >> 5, max_v);
    for y in 0..h {
        let drow = &mut dst[y * dst_stride..y * dst_stride + w];
        for (x, d) in drow.iter_mut().enumerate() {
            let b = half(b1(x, y + 2));
            *d = match x_frac {
                1 => (g(x, y) + b + 1) >> 1,
                2 => b,
                _ => (g(x + 1, y) + b + 1) >> 1,
            };
        }
    }
}

/// Production vertical-only family ((0, y_frac)).
pub(crate) fn vertical_i32(
    win: &[i32; WIN * WIN],
    ws: usize,
    y_frac: u8,
    w: usize,
    h: usize,
    max_v: i32,
    dst: &mut [i32],
    dst_stride: usize,
) {
    let g = |x: usize, y: usize| win[(y + 2) * ws + x + 2];
    let h1 = |xx: usize, y: usize| {
        let c = y * ws + xx;
        tap6_32(
            win[c],
            win[c + ws],
            win[c + 2 * ws],
            win[c + 3 * ws],
            win[c + 4 * ws],
            win[c + 5 * ws],
        )
    };
    let half = |v1: i32| clip1_32((v1 + 16) >> 5, max_v);
    for y in 0..h {
        let drow = &mut dst[y * dst_stride..y * dst_stride + w];
        for (x, d) in drow.iter_mut().enumerate() {
            let hh = half(h1(x + 2, y));
            *d = match y_frac {
                1 => (g(x, y) + hh + 1) >> 1,
                2 => hh,
                _ => (g(x, y + 1) + hh + 1) >> 1,
            };
        }
    }
}

/// Production diagonal simple family (e/g/p/r): averages of b/s with h/m.
pub(crate) fn diagonal_i32(
    win: &[i32; WIN * WIN],
    ws: usize,
    x_frac: u8,
    y_frac: u8,
    w: usize,
    h: usize,
    max_v: i32,
    dst: &mut [i32],
    dst_stride: usize,
) {
    let b1 = |x: usize, yy: usize| {
        let r = &win[yy * ws + x..yy * ws + x + 6];
        tap6_32(r[0], r[1], r[2], r[3], r[4], r[5])
    };
    let h1 = |xx: usize, y: usize| {
        let c = y * ws + xx;
        tap6_32(
            win[c],
            win[c + ws],
            win[c + 2 * ws],
            win[c + 3 * ws],
            win[c + 4 * ws],
            win[c + 5 * ws],
        )
    };
    let half = |v1: i32| clip1_32((v1 + 16) >> 5, max_v);
    let by = if y_frac == 1 { 2 } else { 3 };
    let hx = if x_frac == 1 { 2 } else { 3 };
    for y in 0..h {
        let drow = &mut dst[y * dst_stride..y * dst_stride + w];
        for (x, d) in drow.iter_mut().enumerate() {
            let b = half(b1(x, y + by));
            let hh = half(h1(x + hx, y));
            *d = (b + hh + 1) >> 1;
        }
    }
}

#[inline(always)]
fn clip1_32(v: i32, max_v: i32) -> i32 {
    v.max(0).min(max_v)
}

#[inline(always)]
fn clip1_16(v: i16, max_v: i16) -> i16 {
    v.max(0).min(max_v)
}

// --------------------------------------------------------------------
// i16 narrow transcriptions — identical loop shapes over i16 lanes.
// --------------------------------------------------------------------

/// i16 horizontal-only family. `win16` is the same window narrowed.
pub(crate) fn horizontal_i16(
    win: &[i16; WIN * WIN],
    ws: usize,
    x_frac: u8,
    w: usize,
    h: usize,
    max_v: i16,
    dst: &mut [i16],
    dst_stride: usize,
) {
    let g = |x: usize, y: usize| win[(y + 2) * ws + x + 2];
    let b1 = |x: usize, yy: usize| {
        let r = &win[yy * ws + x..yy * ws + x + 6];
        tap6_16(r[0], r[1], r[2], r[3], r[4], r[5])
    };
    let half = |v1: i16| clip1_16((v1 + 16) >> 5, max_v);
    for y in 0..h {
        let drow = &mut dst[y * dst_stride..y * dst_stride + w];
        for (x, d) in drow.iter_mut().enumerate() {
            let b = half(b1(x, y + 2));
            *d = match x_frac {
                1 => (g(x, y) + b + 1) >> 1,
                2 => b,
                _ => (g(x + 1, y) + b + 1) >> 1,
            };
        }
    }
}

/// i16 vertical-only family.
pub(crate) fn vertical_i16(
    win: &[i16; WIN * WIN],
    ws: usize,
    y_frac: u8,
    w: usize,
    h: usize,
    max_v: i16,
    dst: &mut [i16],
    dst_stride: usize,
) {
    let g = |x: usize, y: usize| win[(y + 2) * ws + x + 2];
    let h1 = |xx: usize, y: usize| {
        let c = y * ws + xx;
        tap6_16(
            win[c],
            win[c + ws],
            win[c + 2 * ws],
            win[c + 3 * ws],
            win[c + 4 * ws],
            win[c + 5 * ws],
        )
    };
    let half = |v1: i16| clip1_16((v1 + 16) >> 5, max_v);
    for y in 0..h {
        let drow = &mut dst[y * dst_stride..y * dst_stride + w];
        for (x, d) in drow.iter_mut().enumerate() {
            let hh = half(h1(x + 2, y));
            *d = match y_frac {
                1 => (g(x, y) + hh + 1) >> 1,
                2 => hh,
                _ => (g(x, y + 1) + hh + 1) >> 1,
            };
        }
    }
}

/// i16 diagonal simple family.
pub(crate) fn diagonal_i16(
    win: &[i16; WIN * WIN],
    ws: usize,
    x_frac: u8,
    y_frac: u8,
    w: usize,
    h: usize,
    max_v: i16,
    dst: &mut [i16],
    dst_stride: usize,
) {
    let b1 = |x: usize, yy: usize| {
        let r = &win[yy * ws + x..yy * ws + x + 6];
        tap6_16(r[0], r[1], r[2], r[3], r[4], r[5])
    };
    let h1 = |xx: usize, y: usize| {
        let c = y * ws + xx;
        tap6_16(
            win[c],
            win[c + ws],
            win[c + 2 * ws],
            win[c + 3 * ws],
            win[c + 4 * ws],
            win[c + 5 * ws],
        )
    };
    let half = |v1: i16| clip1_16((v1 + 16) >> 5, max_v);
    let by = if y_frac == 1 { 2 } else { 3 };
    let hx = if x_frac == 1 { 2 } else { 3 };
    for y in 0..h {
        let drow = &mut dst[y * dst_stride..y * dst_stride + w];
        for (x, d) in drow.iter_mut().enumerate() {
            let b = half(b1(x, y + by));
            let hh = half(h1(x + hx, y));
            *d = (b + hh + 1) >> 1;
        }
    }
}


// --------------------------------------------------------------------
// Row-wise vertical restructure: instead of per-output column taps
// (strided loads that defeat vectorization), accumulate across the six
// tap ROWS, each a contiguous slice — the access pattern vectorizes.
// Bit-exactness: integer adds are associative; the only reordering is
// of wrapping operations with identical results. Intermediates for
// 8-bit content stay within the tap6 bounds either way.
// --------------------------------------------------------------------

const TAPS: [i32; 6] = [1, -5, 20, 20, -5, 1];

pub(crate) fn vertical_rowwise_i32(
    win: &[i32; WIN * WIN],
    ws: usize,
    y_frac: u8,
    w: usize,
    h: usize,
    max_v: i32,
    dst: &mut [i32],
    dst_stride: usize,
) {
    let g = |x: usize, y: usize| win[(y + 2) * ws + x + 2];
    for y in 0..h {
        let mut acc = [0i32; 16];
        for (k, &coeff) in TAPS.iter().enumerate() {
            let row = &win[(y + k) * ws + 2..(y + k) * ws + 2 + w];
            for x in 0..w {
                acc[x] += coeff * row[x];
            }
        }
        let drow = &mut dst[y * dst_stride..y * dst_stride + w];
        for (x, d) in drow.iter_mut().enumerate() {
            let hh = clip1_32((acc[x] + 16) >> 5, max_v);
            *d = match y_frac {
                1 => (g(x, y) + hh + 1) >> 1,
                2 => hh,
                _ => (g(x, y + 1) + hh + 1) >> 1,
            };
        }
    }
}

pub(crate) fn vertical_rowwise_i16(
    win: &[i16; WIN * WIN],
    ws: usize,
    y_frac: u8,
    w: usize,
    h: usize,
    max_v: i16,
    dst: &mut [i16],
    dst_stride: usize,
) {
    let g = |x: usize, y: usize| win[(y + 2) * ws + x + 2];
    for y in 0..h {
        let mut acc = [0i32; 16];
        for (k, &coeff) in TAPS.iter().enumerate() {
            let row = &win[(y + k) * ws + 2..(y + k) * ws + 2 + w];
            for x in 0..w {
                acc[x] += coeff * i32::from(row[x]);
            }
        }
        let drow = &mut dst[y * dst_stride..y * dst_stride + w];
        for (x, d) in drow.iter_mut().enumerate() {
            let hh16 = clip1_32((acc[x] + 16) >> 5, i32::from(max_v)) as i16;
            *d = match y_frac {
                1 => (g(x, y) + hh16 + 1) >> 1,
                2 => hh16,
                _ => (g(x, y + 1) + hh16 + 1) >> 1,
            };
        }
    }
}

/// Fully-narrow rowwise: accumulation in i16 lanes. Partial sums are
/// bounded by coefficient-weighted partial tap weights — worst case
/// after the two +20 taps is +/-10455 for 8-bit content, fitting i16.
pub(crate) fn vertical_rowwise_narrow16(
    win: &[i16; WIN * WIN],
    ws: usize,
    y_frac: u8,
    w: usize,
    h: usize,
    max_v: i16,
    dst: &mut [i16],
    dst_stride: usize,
) {
    const TAPS16: [i16; 6] = [1, -5, 20, 20, -5, 1];
    let g = |x: usize, y: usize| win[(y + 2) * ws + x + 2];
    for y in 0..h {
        let mut acc = [0i16; 16];
        for (k, &coeff) in TAPS16.iter().enumerate() {
            let row = &win[(y + k) * ws + 2..(y + k) * ws + 2 + w];
            for x in 0..w {
                acc[x] = acc[x].wrapping_add(coeff * row[x]);
            }
        }
        let drow = &mut dst[y * dst_stride..y * dst_stride + w];
        for (x, d) in drow.iter_mut().enumerate() {
            let hh = clip1_16((acc[x] + 16) >> 5, max_v);
            *d = match y_frac {
                1 => (g(x, y) + hh + 1) >> 1,
                2 => hh,
                _ => (g(x, y + 1) + hh + 1) >> 1,
            };
        }
    }
}


// --------------------------------------------------------------------
// fearless_simd explicit rowwise vertical — the access pattern the
// autovectorizer fails to profitably exploit. Processes 16 output
// lanes per row iteration with contiguous row loads. Only valid for
// w == 16 blocks in this witness form.
// --------------------------------------------------------------------

#[cfg(test)]
use fearless_simd::{i16x16, prelude::*};

#[cfg(test)]
#[inline]
pub(crate) fn vertical_rowwise_fearless16<S: Simd>(
    simd: S,
    win: &[i16; WIN * WIN],
    ws: usize,
    y_frac: u8,
    h: usize,
    max_v: i16,
    dst: &mut [i16],
    dst_stride: usize,
) {
    const TAPS16: [i16; 6] = [1, -5, 20, 20, -5, 1];
    let sixteen = i16x16::splat(simd, 16);
    let one = i16x16::splat(simd, 1);
    let zero = i16x16::splat(simd, 0);
    let vmax = i16x16::splat(simd, max_v);
    for y in 0..h {
        let mut acc = i16x16::splat(simd, 0);
        for (k, &coeff) in TAPS16.iter().enumerate() {
            let row = i16x16::from_slice(simd, &win[(y + k) * ws + 2..(y + k) * ws + 2 + 16]);
            acc = acc + row * i16x16::splat(simd, coeff);
        }
        let hh = ((acc + sixteen) >> 5).max(zero).min(vmax);
        let out = match y_frac {
            1 => {
                let g = i16x16::from_slice(simd, &win[(y + 2) * ws + 2..(y + 2) * ws + 2 + 16]);
                (g + hh + one) >> 1
            }
            2 => hh,
            _ => {
                let g = i16x16::from_slice(simd, &win[(y + 3) * ws + 2..(y + 3) * ws + 2 + 16]);
                (g + hh + one) >> 1
            }
        };
        let arr: [i16; 16] = out.into();
        dst[y * dst_stride..y * dst_stride + 16].copy_from_slice(&arr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            self.0 >> 16
        }
    }

    fn gen_window(rng: &mut Rng) -> [i32; WIN * WIN] {
        let mut win = [0i32; WIN * WIN];
        for v in win.iter_mut() {
            *v = (rng.next() % 256) as i32;
        }
        win
    }

    fn narrow_window(win: &[i32; WIN * WIN]) -> [i16; WIN * WIN] {
        let mut out = [0i16; WIN * WIN];
        for (d, &s) in out.iter_mut().zip(win.iter()) {
            *d = s as i16;
        }
        out
    }

    /// Differential correctness: every simple position family, every
    /// fractional offset, three block sizes, randomized windows.
    #[test]
    fn narrow_matches_wide_simple_positions() {
        let mut rng = Rng(0x243F6A8885A308D3);
        for case in 0..200 {
            let win32 = gen_window(&mut rng);
            let win16 = narrow_window(&win32);
            for &(w, h) in &[(4usize, 4usize), (8, 8), (16, 16)] {
                let ws = w + 5;
                // horizontal family
                for xf in 1..4u8 {
                    let mut a = vec![0i32; w * h];
                    let mut b16 = vec![0i16; w * h];
                    horizontal_i32(&win32, ws, xf, w, h, 255, &mut a, w);
                    horizontal_i16(&win16, ws, xf, w, h, 255, &mut b16, w);
                    for (i, (&x, &y)) in a.iter().zip(b16.iter()).enumerate() {
                        assert_eq!(x, i32::from(y), "horizontal xf={xf} {w}x{h} case {case} lane {i}");
                    }
                }
                // vertical family
                for yf in 1..4u8 {
                    let mut a = vec![0i32; w * h];
                    let mut b16 = vec![0i16; w * h];
                    vertical_i32(&win32, ws, yf, w, h, 255, &mut a, w);
                    vertical_i16(&win16, ws, yf, w, h, 255, &mut b16, w);
                    for (i, (&x, &y)) in a.iter().zip(b16.iter()).enumerate() {
                        assert_eq!(x, i32::from(y), "vertical yf={yf} {w}x{h} case {case} lane {i}");
                    }
                }
                // rowwise vertical restructure, both widths
                for yf in 1..4u8 {
                    let mut a = vec![0i32; w * h];
                    let mut b = vec![0i32; w * h];
                    let mut c16 = vec![0i16; w * h];
                    let mut d16 = vec![0i16; w * h];
                    vertical_i32(&win32, ws, yf, w, h, 255, &mut a, w);
                    vertical_rowwise_i32(&win32, ws, yf, w, h, 255, &mut b, w);
                    vertical_rowwise_i16(&win16, ws, yf, w, h, 255, &mut c16, w);
                    vertical_rowwise_narrow16(&win16, ws, yf, w, h, 255, &mut d16, w);
                    for (i, (&x, &y2)) in a.iter().zip(b.iter()).enumerate() {
                        assert_eq!(x, y2, "rowwise32 yf={yf} {w}x{h} case {case} lane {i}");
                    }
                    for (i, (&x, &y2)) in a.iter().zip(c16.iter()).enumerate() {
                        assert_eq!(x, i32::from(y2), "rowwise-i16 yf={yf} {w}x{h} case {case} lane {i}");
                    }
                    for (i, (&x, &y2)) in a.iter().zip(d16.iter()).enumerate() {
                        assert_eq!(x, i32::from(y2), "rowwise-narrow16 yf={yf} {w}x{h} case {case} lane {i}");
                    }
                }
                // fearless rowwise vertical (16-wide only)
                if w == 16 {
                    use fearless_simd::Level;
                    let level = Level::new();
                    for yf in 1..4u8 {
                        let mut a = vec![0i32; w * h];
                        let mut b16 = vec![0i16; w * h];
                        vertical_i32(&win32, ws, yf, w, h, 255, &mut a, w);
                        fearless_simd::dispatch!(level, simd => vertical_rowwise_fearless16(
                            simd, &win16, ws, yf, h, 255, &mut b16, w
                        ));
                        for (i, (&x, &y2)) in a.iter().zip(b16.iter()).enumerate() {
                            assert_eq!(x, i32::from(y2), "fearless-rowwise yf={yf} case {case} lane {i}");
                        }
                    }
                }
                // diagonal simple family
                for xf in [1u8, 3] {
                    for yf in [1u8, 3] {
                        let mut a = vec![0i32; w * h];
                        let mut b16 = vec![0i16; w * h];
                        diagonal_i32(&win32, ws, xf, yf, w, h, 255, &mut a, w);
                        diagonal_i16(&win16, ws, xf, yf, w, h, 255, &mut b16, w);
                        for (i, (&x, &y)) in a.iter().zip(b16.iter()).enumerate() {
                            assert_eq!(x, i32::from(y), "diagonal ({xf},{yf}) {w}x{h} case {case} lane {i}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    #[ignore = "benchmark: run with --ignored --nocapture"]
    fn bench_mc_witness() {
        // 16x16 blocks — the pixel-dominant inter size. The bench must
        // consume every output (black-box the destination) or the
        // kernels are partially eliminated — see the deblock verdict.
        let mut rng = Rng(0xDEADBEEF);
        let cases: Vec<[i32; WIN * WIN]> = (0..16).map(|_| gen_window(&mut rng)).collect();
        let rounds = 2000;
        let (w, h) = (16usize, 16usize);
        let ws = w + 5;
        let mut acc = 0i64;
        let mut dst32 = vec![0i32; w * h];
        let mut dst16v = vec![0i16; w * h];

        let consume = |dst: &[i32], acc: &mut i64| {
            let dst = std::hint::black_box(dst);
            *acc += i64::from(dst[0]) + i64::from(dst[dst.len() - 1]);
        };

        // horizontal family bench (x_frac=2: the pure half-sample)
        let t0 = std::time::Instant::now();
        for _ in 0..rounds {
            for win in &cases {
                horizontal_i32(std::hint::black_box(win), ws, 2, w, h, 255, &mut dst32, w);
                consume(&dst32, &mut acc);
            }
        }
        let horiz32 = t0.elapsed().as_nanos() as f64 / (rounds * 16) as f64;

        let narrow: Vec<[i16; WIN * WIN]> = cases.iter().map(narrow_window).collect();
        let consume16 = |dst: &[i16], acc: &mut i64| {
            let dst = std::hint::black_box(dst);
            *acc += i64::from(dst[0]) + i64::from(dst[dst.len() - 1]);
        };
        let t1 = std::time::Instant::now();
        for _ in 0..rounds {
            for win in &narrow {
                horizontal_i16(std::hint::black_box(win), ws, 2, w, h, 255, &mut dst16v, w);
                consume16(&dst16v, &mut acc);
            }
        }
        let horiz16 = t1.elapsed().as_nanos() as f64 / (rounds * 16) as f64;

        // vertical family
        let t2 = std::time::Instant::now();
        for _ in 0..rounds {
            for win in &cases {
                vertical_i32(std::hint::black_box(win), ws, 2, w, h, 255, &mut dst32, w);
                consume(&dst32, &mut acc);
            }
        }
        let vert32 = t2.elapsed().as_nanos() as f64 / (rounds * 16) as f64;

        let t3 = std::time::Instant::now();
        for _ in 0..rounds {
            for win in &narrow {
                vertical_i16(std::hint::black_box(win), ws, 2, w, h, 255, &mut dst16v, w);
                consume16(&dst16v, &mut acc);
            }
        }
        let vert16 = t3.elapsed().as_nanos() as f64 / (rounds * 16) as f64;

        // diagonal family
        let t4 = std::time::Instant::now();
        for _ in 0..rounds {
            for win in &cases {
                diagonal_i32(std::hint::black_box(win), ws, 1, 1, w, h, 255, &mut dst32, w);
                consume(&dst32, &mut acc);
            }
        }
        let diag32 = t4.elapsed().as_nanos() as f64 / (rounds * 16) as f64;

        let t5 = std::time::Instant::now();
        for _ in 0..rounds {
            for win in &narrow {
                diagonal_i16(std::hint::black_box(win), ws, 1, 1, w, h, 255, &mut dst16v, w);
                consume16(&dst16v, &mut acc);
            }
        }
        let diag16 = t5.elapsed().as_nanos() as f64 / (rounds * 16) as f64;

        let t6 = std::time::Instant::now();
        for _ in 0..rounds {
            for win in &cases {
                vertical_rowwise_i32(std::hint::black_box(win), ws, 2, w, h, 255, &mut dst32, w);
                consume(&dst32, &mut acc);
            }
        }
        let vrw32 = t6.elapsed().as_nanos() as f64 / (rounds * 16) as f64;

        let t7 = std::time::Instant::now();
        for _ in 0..rounds {
            for win in &narrow {
                vertical_rowwise_narrow16(std::hint::black_box(win), ws, 2, w, h, 255, &mut dst16v, w);
                consume16(&dst16v, &mut acc);
            }
        }
        let vrw16 = t7.elapsed().as_nanos() as f64 / (rounds * 16) as f64;

        {
            use fearless_simd::Level;
            let level = Level::new();
            let t8 = std::time::Instant::now();
            for _ in 0..rounds {
                for win in &narrow {
                    fearless_simd::dispatch!(level, simd => vertical_rowwise_fearless16(
                        simd, std::hint::black_box(win), ws, 2, h, 255, &mut dst16v, w
                    ));
                    consume16(&dst16v, &mut acc);
                }
            }
            let vrwf = t8.elapsed().as_nanos() as f64 / (rounds * 16) as f64;
            println!("WITNESS vertical-fearless16 per-invocation ns: {vrwf:.1}");
        }
        println!(
            "WITNESS mc-simple 16x16 per-invocation ns: \
             horiz i32={horiz32:.1} i16={horiz16:.1} | \
             vert i32={vert32:.1} i16={vert16:.1} rowwise32={vrw32:.1} rowwise16={vrw16:.1} | \
             diag i32={diag32:.1} i16={diag16:.1} (acc {acc})"
        );
    }
}
