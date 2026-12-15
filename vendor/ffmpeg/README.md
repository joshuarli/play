# Deckard FFmpeg (`deckard-ffmpeg`)

[![CI — Cross-Platform Build, checkasm & Releases](https://github.com/timsoret/deckard-ffmpeg/actions/workflows/ci.yml/badge.svg?branch=deckard/9.1)](https://github.com/timsoret/deckard-ffmpeg/actions/workflows/ci.yml)

**A performance-engineered, strictly LGPL-2.1+, drop-in ABI-compatible fork of upstream FFmpeg `release/9.1`** — built for [Deckard Player](https://deckardplayer.com/ffmpeg/) and published openly for the community.

- **Website & Interactive Benchmarks:** https://deckardplayer.com/ffmpeg/
- **Latest Release & Prebuilt Win64 LGPL Zip:** [`deckard-9.1-p2.4`](https://github.com/timsoret/deckard-ffmpeg/releases/tag/deckard-9.1-p2.4) (clean patch series on top of upstream `release/9.1` `0cad0744d7`)
- **Full Technical Reference & Patch Stack:** [`DECKARD.md`](DECKARD.md)
- **Real-Footage Public Repro Suite (zero synthetic files, zero private media):** [`bench/run_public_bench.ps1`](bench/run_public_bench.ps1) (Win64) · [`bench/run_public_bench.sh`](bench/run_public_bench.sh) (Linux/macOS) · [`bench/README.md`](bench/README.md)
- **Standalone Upstreamable Bug-Fix Patch (`ff_yuv2nv{12,21}cX_avx2`):** [`patches/upstream/0001-swscale-x86-fix-yuv2nv12cX-avx2-dither-and-overrun.patch`](patches/upstream/0001-swscale-x86-fix-yuv2nv12cX-avx2-dither-and-overrun.patch)
- **Full Diff vs Upstream FFmpeg 9.1:** [`compare/release/9.1...deckard/9.1`](https://github.com/timsoret/deckard-ffmpeg/compare/release/9.1...deckard/9.1)

> **Platform scope:** All demux (`mov`, `matroska`, `demux`, `avio`), `libdav1d` dynamic `skip_frame`, and `libavutil` (`slicethread`, FIFO `buffer`) optimizations are portable C and CI-verified on **Linux x86_64**, **macOS Apple Silicon (ARM64)**, and **Windows x64**. The AVX2/BMI2 SIMD kernels (`prores`, `swscale`) and `d3d11va` patches target x86_64/Win64 today, with dedicated Apple Silicon NEON `swscale` + VideoToolbox and D3D12VA/Vulkan Video optimizations planned for Phase 3.

---

## What `deckard-ffmpeg` Does Compared to Upstream FFmpeg

Upstream FFmpeg is designed to cover every codec and container ever created, but real-time high-bitrate playback, scrubbing, and instant file switching expose measurable bottlenecks in container indexing, hardware seek pipelines, 8K ProRes decoding, long-GOP AV1 seeking, and 10/12-bit color conversion.

`deckard-ffmpeg` targets those exact hot paths while staying **100% drop-in ABI-compatible**, **bit-exact**, **strictly LGPL-2.1+** (`--disable-gpl`), and **safe on pre-AVX2 CPUs** (all new AVX2/BMI2 kernels use runtime CPUID dispatch with zero global `/arch:AVX2`):

1. **Instant Cold Open & Large-Container Demux (`libavformat`)**
   - Eliminates redundant probe stalls (`FF_CODEC_CAP_SKIP_FRAME_FILL_PARAM` for `h264dec`; skips `first_dts` wait on pre-indexed exact-BPS PCM tracks).
   - Bulk-buffers MP4 index boxes (`stco`/`co64`/`stsc`/`stts`/`ctts`), byteswaps 32-bit `stsz` directly, eliminates per-sample `realloc`s, double-buffering, and trace-call storms in `mov.c`, and uses O(1) sorted append in `ff_add_index_entry`.
   - Adds a bounded direct EBML `Cues` scanner for multi-tens-of-GB Matroska files (`matroskadec.c`) and lazily armed pooled large heap-backed packet buffers (`avio.c`, `utils.c`, zero setup cost on 1-packet open probes).
2. **2x Faster Long-GOP 4K AV1 Seeking + `dav1d` Scan Optimization (`libavcodec` + `patches/dav1d`)**
   - Honors dynamic per-seek `AVCodecContext.skip_frame` (`AVDISCARD_NONREF..ALL`) in `libdav1d` via sequence-header tracking and OBU uncompressed-header filtering (`refresh_frame_flags`), dropping decoded frames per ~6.8 s long-GOP 4K AV1 exact seek from **`164` to `6`** while keeping every reference slot 100% bit-exact.
   - Fixes a `libdav1d` stall where skipping a packet previously called `dav1d_get_picture()` without `dav1d_send_data()`, accidentally triggering `dav1d`'s internal drain on every skipped non-reference frame.
   - Ships an optional BSD-2-Clause `dav1d` patch (`patches/dav1d/0001-packed-2d-scan-descriptors.patch`) precomputing packed 16-bit 2D coefficient scan descriptors.
3. **8K ProRes 422 / 4444 10-bit & 12-bit SIMD & Threading (`libavcodec` + `libavutil`)**
   - Runtime-dispatched AVX2 dual-block **10-bit** (`ff_prores_idct_put2_10_avx2`) and **12-bit** (`ff_prores_idct_put2_12_avx2`) IDCTs processing two 8x8 blocks simultaneously across YMM registers.
   - Fused AC Rice/Exp-Golomb lookup tables, register-cached bitstream state, and a runtime-dispatched **BMI2 dual-stream AC decoder** (`proresdec.c`).
   - 64-byte cache-line separated, two-phase batched slice-thread dispatch in `libavutil/slicethread.c`.
4. **Up to 5.4x Faster 4K 10/12-bit `libswscale` (9/9 Sweep vs BtbN GCC 16.2.0) + Upstream NV12 Bug Fix (`libswscale/x86`)**
   - New runtime-dispatched AVX2 kernels for 10/12-bit `yuv2rgb` (full-chroma and fused 16-px/iter pure-AVX2 half-chroma `ff_yuv2{bgrx,rgbx,xbgr,xrgb}32_half_X_avx2` beating GCC's GNU inline MMXEXT by `1.20x` with zero inline asm), planar-to-`P010LE` conversion, gather-free 10/12-bit 4-tap/8-tap horizontal scaling (`ff_hscale{10,12}to15_{4,8}_avx2`), a verified contiguous 2:1 `[1,3,3,1]/8` streaming bilinear downscaler (`ff_hscale10to15_4_half_avx2`), and 16-wide full-YMM vertical luma scaling (`ff_yuv2planeX_8_avx2`).
   - **Fixes an upstream FFmpeg 8.1/9.1 correctness & memory-safety bug** in `ff_yuv2nv{12,21}cX_avx2` (wrong interleaved UV dither ordering causing up to `158` UV pixel diffs even under `SWS_BITEXACT`, plus up to `14`-byte row overruns on non-mod-8 chroma widths) and upgrades it to a **16-wide full-YMM AVX2 kernel** (`1.72x` faster end-to-end on 4K 10-bit -> 1080p NV12 while completely bug-free).
5. **Low-Latency Hardware Scrubbing (`libavutil` + `d3d11va`)**
   - Switches hardware frame pools (`av_buffer_pool`) to **FIFO rotation**, preventing LIFO GPU fence stalls when reusing freshly submitted D3D11VA textures.
   - Preserves `h264dec` context/tables/pools across `avcodec_flush_buffers` when geometry is unchanged and skips unused software MB/ER/refstruct setup under active hwaccel.
   - Replaces coarse Win32 `av_usleep(2000)` (~15.6 ms timer quantum) on D3D11VA `DecoderBeginFrame` `E_PENDING` with an adaptive `SwitchToThread()` -> `150 us` -> `500 us` high-resolution waitable timer, and fixes an unlock leak on staging allocation failure.
6. **Smaller, Hardened, Reproducible Windows x64 LGPL Builds (`scripts/build_win64_msvc.ps1`)**
   - Native MSVC `--enable-lto` (`/GL` + `/LTCG`) plus cinema-trained per-DLL PGO (`/USEPROFILE:PGD=...,AGGRESSIVE`), paired with `dav1d` and `zlib-ng`.
   - Deterministic PE output (`/Brepro`), ASLR/High-Entropy VA/DEP hardening, neutral `/pathmap`, and **zero local filesystem path or `.pdb` leaks**.

---

## Verified 3-Way Benchmarks (`deckard-9.1-p2.4` vs Stock FFmpeg 8.1 & 9.1 — Zero Regressions)

Measured via interleaved 5-run uncontended benchmarks (`bench_ffmpeg` with display-ready D3D11VA target-frame GPU sync & pre-flush ghost-frame guard, plus `bench_swscale`) on **Windows 10 x64** (Intel Core i7-7800X 6C/12T @ 3.5 GHz, NVIDIA GTX 1070 D3D11VA at locked P0 boost), comparing official LGPL **FFmpeg 8.1**, stock MSVC `-O2` **FFmpeg 9.1** (`0cad074`) + `dav1d 1.5.5` + `zlib 1.3.1`, and **`deckard-9.1-p2.4`** (MSVC LTCG + PGO-AGGRESSIVE).

### Cinema Cold Open, Scrubbing, AV1 & 8K ProRes

| Workload | Metric | FFmpeg 8.1 | FFmpeg 9.1 | `deckard-9.1-p2.4` | Speedup (vs 9.1 / vs 8.1) |
|---|---|---:|---:|---:|---:|
| 4K H.264 MP4 (199 MB, D3D11VA) | Cold Open (`OPEN+FSI`) | `103.55 ms` | `105.78 ms` | **`3.16 ms`** | **`33.5x`** / **`32.8x`** |
| 4K H.264 MP4 (199 MB, D3D11VA) | Keyframe / Exact Seek | `18.08` / `43.06 ms` | `17.02` / `42.62 ms` | **`14.30`** / **`39.19 ms`** | **`-16.0%`** / **`-20.9%`** KF |
| 10.3 GB 4K H.264 Long-GOP MKV (D3D11VA) | Cold Open / Keyframe Seek | `9.07` / `7.69 ms` | `8.91` / `6.74 ms` | **`0.97`** / **`5.17 ms`** | **`9.19x`** / **`9.35x`** Open |
| 13.9 GB 1080p H.264 MKV (D3D11VA) | Cold Open / KF / Exact | `33.42` / `5.28` / `15.56 ms` | `24.99` / `5.10` / `16.54 ms` | **`2.67`** / **`2.47`** / **`8.21 ms`** | **`9.36x`** / **`12.5x`** Open |
| 26.4 GB 2K H.264 MP4 (181k index entries) | Cold Open / KF / Exact | `67.10` / `4.83` / `21.08 ms` | `51.09` / `4.39` / `18.96 ms` | **`18.86`** / **`2.99`** / **`15.63 ms`** | **`2.71x`** / **`3.56x`** Open |
| 60.8 GB 4K HEVC 10-bit HDR MKV (D3D11VA) | Cold Open / KF / Back | `12.51` / `13.54` / `73.82* ms` | `8.95` / `12.97` / `73.71 ms` | **`4.88`** / **`12.92`** / **`73.65 ms`** | **`1.83x`** / **`2.56x`** Open |
| 15.5 GB 4K 10-bit AV1 HDR MKV (~6.8 s GOP, SW) | Exact Seek / Back Scrub | `1247.9` / `1116.6 ms` | `2310.5` / `953.1 ms` | **`577.5`** / **`471.8 ms`** | **`4.00x`** / **`2.16x`** Exact |
| 8K ProRes 4444 12-bit MOV (7680x4320) | Sequential / Exact Seek | `24.63 fps` / `50.05 ms` | `36.32 fps` / `25.26 ms` | **`60.03 fps`** / **`17.91 ms`** | **`+65.3%`** / **`+143.7%`** |
| 8K ProRes 422 HQ 10-bit MOV (7680x4320) | Sequential / Exact Seek | `56.13 fps` / `33.58 ms` | `59.03 fps` / `33.44 ms` | **`105.32 fps`** / **`20.71 ms`** | **`+78.4%`** / **`+87.6%`** |
| 4K ProRes 422 HQ 10-bit MOV (3840x2160) | Sequential / Exact Seek | `245.52 fps` / `7.26 ms` | `246.11 fps` / `7.65 ms` | **`376.74 fps`** / **`4.75 ms`** | **`+53.1%`** / **`+53.4%`** |
| 1080p ProRes 422 HQ 10-bit MOV (4.1 GB) | Sequential / Exact Seek | `1315.97 fps` / `4.53 ms` | `1378.26 fps` / `3.77 ms` | **`1834.99 fps`** / **`2.65 ms`** | **`+33.1%`** / **`+39.4%`** |

*\*On 4K HEVC MKV backward scrubbing, upstream FFmpeg 8.1 lacked commit `2df6dab386` (draining `HEVCContext::output_fifo` on flush) and emitted 6 stale pre-flush frames from `+1.5..1.7 s` ahead in `0.25 ms`; `bench_ffmpeg` discards pre-flush ghost frames so all three builds are timed on the actual requested frame.*

### 4K 10/12-bit `libswscale` (Single-Threaded, 9/9 Faster vs FFmpeg 8.1, Stock MSVC 9.1, AND Official BtbN GCC 16.2.0)

| Conversion Path | FFmpeg 8.1 | FFmpeg 9.1 (MSVC) | BtbN GCC 16.2.0 (`9.1`) | `deckard-9.1-p2.4` | Speedup (vs BtbN / vs MSVC 9.1) |
|---|---:|---:|---:|---:|---:|
| `1080p YUV420P10LE -> 4K BGRA` (full-chroma bilinear) | `54.25 ms` | `51.92 ms` | `34.29 ms` | **`10.21 ms`** (**`97.9 fps`**) | **`3.36x`** / **`5.08x`** |
| `4K YUV420P10LE -> 4K BGRA` (full-chroma bilinear) | `54.29 ms` | `55.04 ms` | `35.04 ms` | **`13.49 ms`** (**`74.1 fps`**) | **`2.60x`** / **`4.08x`** |
| `4K YUV420P10LE -> 1080p BGRA` (full-chroma bicubic) | `26.39 ms` | `27.11 ms` | `25.68 ms` | **`6.94 ms`** (**`144.2 fps`**) | **`3.70x`** / **`3.91x`** |
| `4K YUV444P12LE -> 1080p BGRA` (full-chroma bicubic) | `39.63 ms` | `39.57 ms` | `37.01 ms` | **`11.41 ms`** (**`87.6 fps`**) | **`3.24x`** / **`3.47x`** |
| `4K YUV420P10LE -> 1080p BGRA` (full-chroma Lanczos) | `32.44 ms` | `33.70 ms` | `31.72 ms` | **`9.82 ms`** (**`101.8 fps`**) | **`3.23x`** / **`3.43x`** |
| `4K YUV422P10LE -> 1080p P010LE` (bicubic) | `26.86 ms` | `26.88 ms` | `24.84 ms` | **`8.02 ms`** (**`124.6 fps`**) | **`3.10x`** / **`3.35x`** |
| `4K YUV420P10LE -> 1080p BGRA` (half-chroma bicubic) | `15.52 ms` | `15.46 ms` | `7.61 ms` | **`6.36 ms`** (**`157.1 fps`**) | **`1.20x`** / **`2.43x`** |
| `4K YUV420P10LE -> 4K P010LE` (unscaled) | `7.78 ms` | `7.86 ms` | `4.47 ms` | **`3.34 ms`** (**`299.3 fps`**) | **`1.34x`** / **`2.35x`** |
| `4K YUV420P10LE -> 1080p NV12` (bilinear, full AVX2) | `5.05 ms` *(corrupt + OOB)* | `5.10 ms` *(290k diffs!)* | `5.31 ms` *(290k diffs!)* | **`3.08 ms`** (**`324.4 fps`, `0` diffs, `0` OOB**) | **`1.72x`** / **`1.65x`** + bug fixed |

### Attribution: Patches vs Compiler/PGO (Head-to-Head vs Official BtbN GCC 16.2.0 FFmpeg 9.1)

To separate our C/AVX2/BMI2 code optimizations from MSVC LTO+PGO — and to benchmark directly against the official **BtbN GCC 16.2.0** FFmpeg 9.1 (`0cad0744d7`) Win64 LGPL build that most Windows users actually run — we measured all four builds interleaved on the same machine (`6/6` 4-way bit-exact pixel hashes):

| Workload | Metric | BtbN GCC 16.2.0 (`9.1`) | Stock MSVC `-O2` (`9.1`) | Deckard Patches + LTO **(No PGO)** | Deckard Patches + LTO **+ PGO** |
|---|---|---:|---:|---:|---:|
| 4K H.264 MP4 (199 MB) | Cold Open (`OPEN+FSI`) | `88.59 ms` | `119.06 ms` | **`3.14 ms`** (`28.2x` vs BtbN) | **`3.80 ms`** (`23.3x`) |
| 26.4 GB 2K MP4 (181k entries) | Cold Open (`OPEN+FSI`) | `60.28 ms` | `67.73 ms` | **`22.33 ms`** (`2.70x`) | **`20.63 ms`** (`2.92x`) |
| 15.5 GB 4K AV1 HDR (~6.8 s GOP) | Exact Seek / Back Scrub | `1374.8` / `1233.5 ms` | `1442.8` / `1110.0 ms` | **`583.7`** / **`432.5 ms`** (`2.36x` / `2.85x`) | **`664.9`** / **`536.6 ms`** (`2.07x` / `2.30x`) |
| 4K ProRes 422 HQ (CPU) | Sequential / KF Seek | `222.4 fps` / `7.15 ms` | `226.5 fps` / `4.67 ms` | **`313.7 fps`** (`+41.1%`) / **`3.17 ms`** | **`278.8 fps`** / **`3.19 ms`** |
| 8K ProRes 422 HQ (CPU) | Sequential | `72.4 fps` | `59.9 fps` | **`91.0 fps`** (`+25.7%` vs BtbN) | **`97.2 fps`** (`+34.3%`) |
| 8K ProRes 4444 12-bit (CPU) | Sequential | `32.2 fps` | `30.3 fps` | **`51.0 fps`** (`+58.4%` vs BtbN) | **`57.1 fps`** (`+77.2%`) |
| `4K 10-bit -> 1080p BGRA` (full bicub) | Single-threaded `swscale` | `28.63 ms` | `29.04 ms` | **`8.02 ms`** (`3.57x`) | **`7.72 ms`** (`3.71x`) |
| `4K 10-bit -> 1080p BGRA` (half bicub) | Single-threaded `swscale` | `7.61 ms` | `15.46 ms` | **Pure AVX2** (no inline MMX) | **`6.36 ms`** (`1.20x` vs BtbN / `2.43x` vs MSVC) |
| `4K 10-bit -> 1080p P010LE` (bicub) | Single-threaded `swscale` | `27.68 ms` | `30.79 ms` | **`9.44 ms`** (`2.93x`) | **`8.63 ms`** (`3.21x`) |
| `4K 10-bit -> 1080p NV12` (bilin) | Single-threaded `swscale` | `6.91 ms` *(290k UV diffs!)* | `6.27 ms` *(290k UV diffs!)* | **`3.67 ms`** (`1.88x`, `0` diffs) | **`3.46 ms`** (`2.00x`, `0` diffs) |

**Result:** **9 / 9 `libswscale` sweep** and **100% win rate across all demux, AV1 seek, ProRes, and 10/12-bit scaling benchmarks** against official BtbN GCC 16.2.0 FFmpeg 9.1, Stock MSVC 9.1, and FFmpeg 8.1 — with zero regressions and zero asterisks.

### 100% Publicly Reproducible Multi-Codec Real-Footage Corpus (Zero Synthetic Files)

Anyone can reproduce these exact numbers on the exact same legally public, SHA-256-verified footage from **`repo.jellyfin.org/test-videos/`** (1080p/4K/8K 60 fps SDR & HDR10), **Wikimedia Commons** (*Big Buck Bunny* 1080p60 VP9 WebM), and **`fate-suite.ffmpeg.org`** (DNxHR 12-bit) via `bench/run_public_bench.ps1 -DownloadBtbN -Include8K` (all 13/13 clips verified **3-way bit-exact FNV-64 pixel hash match** across BtbN GCC 16.2.0, Stock MSVC 9.1, and `deckard-9.1-p2.4`):

| Public Real Clip (`7` Codecs · `1080p` / `4K` / `8K` · `MP4`/`MKV`/`WebM`/`MOV`) | Metric | BtbN GCC 16.2.0 (`9.1`) | Stock MSVC (`9.1`) | `deckard-9.1-p2.4` | Speedup vs BtbN |
|---|---|---:|---:|---:|---:|
| `1080p60 H.264` MP4 (10M, `sha=8046bfa7`) | Cold Open / KF / Seq | `11.32` / `3.17 ms` / `804.2 fps` | `14.79` / `2.78 ms` / `805.6 fps` | **`1.40`** / **`1.82 ms`** / **`814.9 fps`** | **`8.09x`** Open / **`1.74x`** KF |
| `4K60 H.264` MP4 (40M, `sha=24751129`) | Cold Open / KF / Exact | `24.70` / `7.54` / `48.03 ms` | `26.48` / `7.47` / `47.97 ms` | **`1.34`** / **`5.22`** / **`45.72 ms`** | **`18.4x`** Open / **`1.44x`** KF |
| `1080p60 AV1 10-bit` MP4 (10M, SW, `sha=f4acf3be`) | Exact / Back / Seq | `429.3` / `459.2 ms` / `468.1 fps` | `423.1` / `439.4 ms` / `436.8 fps` | **`294.5`** / **`299.1 ms`** / **`511.2 fps`** | **`1.46x`** Exact / **`+9.2%`** Seq |
| `4K60 AV1 10-bit HDR10` MP4 (40M, SW, `sha=b103cb6d`) | KF / Exact / Back / Seq | `31.7` / `1257.1` / `1037.5 ms` / `204.3 fps` | `23.9` / `1071.1` / `1015.9 ms` / `178.2 fps` | **`19.0`** / **`770.7`** / **`747.4 ms`** / **`208.5 fps`** | **`1.63x`** Exact / **`1.67x`** KF |
| `4K60 AV1 10-bit HDR10` MKV (40M, SW remux) | Cold Open / KF / Exact | `0.49` / `23.89` / `1069.6 ms` | `0.50` / `24.88` / `1231.0 ms` | **`0.35`** / **`19.03`** / **`780.5 ms`** | **`1.37x`** Exact / **`1.40x`** Open |
| `8K60 AV1 10-bit HDR10` MP4 (100M, SW, `sha=ae3cc22f`) | KF / Exact / Back Scrub | `37.33` / `2731.2` / `2202.8 ms` | `34.59` / `2479.5` / `2089.9 ms` | **`32.55`** / **`1480.8`** / **`1225.8 ms`** | **`1.84x`** Exact / **`1.80x`** Back |
| `4K ProRes 422 HQ 10-bit` MOV (real 4K HDR10 src) | Sequential / Exact Seek | `288.4 fps` / `3.29 ms` | `286.5 fps` / `3.77 ms` | **`386.2 fps`** / **`2.58 ms`** | **`+33.9%`** Seq / **`1.28x`** Seek |
| `8K ProRes 422 HQ 10-bit` MOV (real 8K HDR10 src) | Sequential / Exact Seek | `88.0 fps` / `10.79 ms` | `88.2 fps` / `11.14 ms` | **`117.8 fps`** / **`8.12 ms`** | **`+33.8%`** Seq / **`1.33x`** Seek |
| `8K ProRes 4444 12-bit` MOV (real 8K HDR10 src) | Sequential / Exact Seek | `49.4 fps` / `21.68 ms` | `48.7 fps` / `22.60 ms` | **`73.3 fps`** / **`13.23 ms`** | **`+48.4%`** Seq / **`1.64x`** Seek |
| `1080p60 VP9` WebM (*BBB* 10m34s, `sha=0f128af1`) | KF / Exact / Seq | `2.29` / `94.7 ms` / `976.6 fps` | `2.03` / `94.5 ms` / `987.0 fps` | **`1.99`** / **`95.4 ms`** / **`980.9 fps`** | Parity (`1.15x` KF, exact hash) |
| `1080p60` & `4K60 HEVC 10-bit` MP4 (D3D11VA) | Sequential Decode | `764.1` / `230.5 fps` | `766.1` / `230.3 fps` | **`812.0`** / **`229.9 fps`** | GPU-bound parity (`+6.3%` 1080p) |
| `8K60 HEVC 10-bit HDR10` MP4 (150M, CPU SW*) | Exact Seek / Sequential | `554.7 ms` / `36.1 fps` | `490.7 ms` / `33.6 fps` | **`489.7 ms`** / `35.6 fps` *(peak `39.9`)* | **`1.13x`** Seek / parity* |
| `1080p DNxHR HQX 12-bit` MOV (`fate-suite`, `sha=8126766c`) | Exact Seek / Bit-Exact | `1.01 ms` (`0x012de430a5aad895`) | `0.58 ms` | **`0.58 ms`** (`0x012de430a5aad895`) | **`1.74x`** Seek / 3-way exact |

*\*Transparency note on unpatched CPU-only HEVC software decode (`-hwaccel none`): single-threaded 4K 10-bit HEVC (`-threads 1`) is within 1% of BtbN GCC 16.2.0 (`26.2` vs `26.4 fps`), multi-threaded 4K60 SW HEVC hits `142.0` vs `145.0 fps` (and `137.0` vs `134.5 fps` on the No-PGO Release ZIP), and 8K60 SW HEVC exact seek beats BtbN (`489.7` vs `554.7 ms`). On hardware D3D11VA HEVC, GPU NVDEC is identical (`230 fps`). On high-entropy film-grain 8K ProRes masters (`5.8–6.9 Gbps`), Deckard's AC entropy + dual-block IDCT lead grows even further to **`2.27x–2.49x`** vs BtbN GCC 16.2.0 (`23.99` vs `10.57 fps` on 422 HQ, `17.72` vs `7.13 fps` on 4444 12-bit).*

**Real-Frame 4K HDR10 `ffmpeg` CLI `libswscale` E2E (30 real frames from `jf_4k_hevc_hdr10_40m.mp4` `-ss 10`, zero synthetic pixels):**
- `4K10 -> 1080p NV12 (bilinear)`: BtbN `682.0 ms` (**`194,637` corrupted UV bytes vs pure C!**) -> Deckard **`440.9 ms`** (**`0` diffs, `1.55x` E2E**)
- `4K10 -> 1080p BGRA (full bicubic)`: BtbN `762.1 ms` -> Deckard **`489.2 ms`** (**`0` diffs, `1.56x` E2E**)
- `4K10 -> 1080p BGRA (half bicubic)`: BtbN `707.7 ms` *(MMXEXT differs from C by `4.16M` bytes)* -> Deckard **`479.8 ms`** (**`0` diffs vs C, `1.47x` E2E**)
- `4K10 -> 1080p P010LE (bicubic)` / `4K BGRA (full bilinear)`: **`1.55x`** / **`1.57x`** E2E with **`0` diffs**

### Official FFmpeg `checkasm`, Binary Footprint & Security Hygiene

| Gate | Official BtbN / Stock 9.1 | `deckard-9.1-p2.4` |
|---|---|---|
| Upstream FFmpeg `checkasm` (all enabled DSP/swscale tests) | Baseline | **`8,553 / 8,553` PASS** (`1,768` in `sw_scale`) |
| `checkasm --bench` (`yuv2yuvX_8_4_0_512_accurate`) | `559.7 cyc` (AVX, `10.62x` vs C) | **`329.7 cyc`** (AVX2, **`18.02x` vs C**, `1.70x` vs AVX) |
| `checkasm --bench` (`yuv2nv12cX_4_512` / `prores_idct_put_12`) | Corrupt NV12 / `1880.0 cyc` C | **`1,028.1 cyc`** (`15.49x` vs C) / **`223.4 cyc`** (`7.50x` vs C) |
| Total 6-DLL Footprint (`avcodec`/`avformat`/`avutil`/`swscale`/`swresample`/`avfilter`) | `11.54 MiB` (`12,102,144 B` MSVC) | **`10.53 MiB`** (`11,039,232 B`, **`-8.8%`** PGO; `11.68 MiB` no-PGO) |
| Decoded Pixel Parity (3-way/4-way FNV-64 across all clips) | Baseline | **`10/10` exact match** (`8.1 == 9.1 == BtbN == Deckard`) |
| End-to-End 4K `ffmpeg` Scale SHA-256 (`-cpuflags 0` pure C vs full AVX2) | NV12 **FAIL** | **`5/5` exact match** (`NV12` bilin/bicub, `BGRA` full/half, `P010LE`) |
| `libswscale` 40-Case Parity + Canary Row-Overrun Suite (incl. 4K -> 1080p NV12) | `29 / 40` (**`11` FAIL**, `290,059` UV diffs, `151` OOB) | **`40 / 40` PASS** (`0` diffs, `0` OOB) |
| Local Path & `.pdb` String Leaks / Deterministic PE (`/Brepro`) | `228` leaks / `False` | **`0` leaks** / **`True`** (`10/10` binaries) |

---

## Reproduce on Your Own Machine with the Exact Same Public Real Footage (No Synthetic Files)

**Windows x64:** Download the prebuilt Win64 LGPL `.zip` from [Releases](https://github.com/timsoret/deckard-ffmpeg/releases/tag/deckard-9.1-p2.4) (or build from source below) and run:

```powershell
# Auto-downloads official BtbN FFmpeg 9.1 (GCC) + SHA-256-verified real 1080p/4K public corpus
# (repo.jellyfin.org/test-videos + fate-suite.ffmpeg.org), runs 40-case swscale parity/canary +
# 9 4K swscale benchmarks + real-footage open/seek/scrub/decode & 3-way FNV-64 hash parity:
powershell -NoProfile -ExecutionPolicy Bypass -File bench\run_public_bench.ps1 -DeckardBin .\bin -DownloadBtbN

# Full multi-resolution corpus including native 8K60 AV1 HDR10, 8K60 HEVC HDR10,
# real-source 8K ProRes 422 HQ & 4444 12-bit, and 1080p60 VP9 WebM (Big Buck Bunny):
powershell -NoProfile -ExecutionPolicy Bypass -File bench\run_public_bench.ps1 -DeckardBin .\bin -DownloadBtbN -Include8K
```

**Linux / macOS:** Build with standard `./configure && make -j$(nproc) ffmpeg tests/checkasm/checkasm` and run:

```bash
# Default real 1080p/4K corpus + real-frame 4K HDR10 swscale parity & timing (set INCLUDE_8K=1 for 8K):
bash bench/run_public_bench.sh ./build
```

---

## Building & Staying Synced with Upstream

```powershell
# Reproducible LGPL-2.1+ Windows x64 LTO build (fetches pinned dav1d + applies patches/dav1d + zlib-ng)
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\build_win64_msvc.ps1 -Jobs 6

# Optional 2-step PGO build (defaults to /USEPROFILE:PGD=...,AGGRESSIVE on PgoUse)
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\build_win64_msvc.ps1 -PgoMode PgoGen -OutSubdir pgo-gen -Jobs 6
# ... train with bench_ffmpeg / ffmpeg / ffprobe & merge *.pgc via pgomgr ...
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\build_win64_msvc.ps1 -PgoMode PgoUse -Jobs 6
```

Every upstream FFmpeg release branch gets a matching `deckard/<version>` branch (`deckard/9.1`, `deckard/9.2`, `deckard/10.0`, ...) merged cleanly from `upstream/release/<version>`. See [`DECKARD.md`](DECKARD.md) for the complete patch breakdown, LGPL-2.1+ relinking details, and third-party notices, and [`bench/README.md`](bench/README.md) to reproduce every number above.

*FFmpeg is a trademark of Fabrice Bellard, originator of the FFmpeg project. `deckard-ffmpeg` is an independent, unofficial open-source fork and is not affiliated with or endorsed by the FFmpeg project.*

---

# FFmpeg README

FFmpeg is a collection of libraries and tools to process multimedia content
such as audio, video, subtitles and related metadata.

## Libraries

* `libavcodec` provides implementation of a wider range of codecs.
* `libavformat` implements streaming protocols, container formats and basic I/O access.
* `libavutil` includes hashers, decompressors and miscellaneous utility functions.
* `libavfilter` provides means to alter decoded audio and video through a directed graph of connected filters.
* `libavdevice` provides an abstraction to access capture and playback devices.
* `libswresample` implements audio mixing and resampling routines.
* `libswscale` implements color conversion and scaling routines.

## Tools

* [ffmpeg](https://ffmpeg.org/ffmpeg.html) is a command line toolbox to
  manipulate, convert and stream multimedia content.
* [ffplay](https://ffmpeg.org/ffplay.html) is a minimalistic multimedia player.
* [ffprobe](https://ffmpeg.org/ffprobe.html) is a simple analysis tool to inspect
  multimedia content.
* Additional small tools such as `aviocat`, `ismindex` and `qt-faststart`.

## Documentation

The offline documentation is available in the **doc/** directory.

The online documentation is available in the main [website](https://ffmpeg.org)
and in the [wiki](https://trac.ffmpeg.org).

### Examples

Coding examples are available in the **doc/examples** directory.

## License

FFmpeg codebase is mainly LGPL-licensed with optional components licensed under
GPL. Please refer to the LICENSE file for detailed information.

## Contributing

Patches should be submitted to [Forgejo](https://code.ffmpeg.org/FFmpeg/FFmpeg/pulls) or the [ffmpeg-devel mailing list](https://lists.ffmpeg.org/mailman3/lists/ffmpeg-devel.ffmpeg.org/) using `git format-patch` or `git send-email`. Github pull requests should be avoided because they are not part of our review process and **will be ignored**.

See [https://ffmpeg.org/developer.html](https://ffmpeg.org/developer.html) for more information.
