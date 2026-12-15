# Upstream pin

This directory is [timsoret/deckard-ffmpeg](https://github.com/timsoret/deckard-ffmpeg) branch `deckard/9.1` at commit `31a051237911982f3ae045b5d26941ce8b323791` (2026-12-14), a modified FFmpeg 9.1 maintained by Tim Soret. Deckard's patch stack (p2.4, 31 commits) sits on FFmpeg `release/9.1` at `0cad0744d7b8346c4100412f72cf338f814862d9`. The tree was vendored as plain source (no `.git`) on 2026-12-14 and then stripped for Play; it is not pristine.

Deckard ships under the LGPL-2.1-or-later terms FFmpeg carries (`COPYING.LGPLv2.1` and the other `COPYING.*` files are kept). Play's current pinned runtime is GPL-2.0-or-later because the producer enables GPL components (libx264 and similar encoders Play does not use); this vendored build enables none, so its configure reports LGPL-2.1-or-later. dav1d is BSD-2-Clause and is built separately (below).

## Deckard patch stack audit

Audited against the `0cad0744d7` upstream base (49 files). Retained where the code serves Play's retained components:

- MP4/MOV index construction, matroska Cues scanner, `ff_add_index_entry` O(1) append, WAV/AVI duration fixes (`libavformat/mov.c`, `matroskadec.c`, `wavdec.c`, `avidec.c`, `seek.c`, `utils.c`): retained. This is the measured open-latency win on MP4 (see below).
- `avio_read`/`avio_rl64` packet-pool fast path and lazy pool arming: retained.
- Slice-thread cache-line separation and work batching (`libavutil/slicethread.c`): retained.
- Hardware frame-pool FIFO rotation (`libavutil/buffer.c`, `hwcontext.c`): retained; generic code, exercised by the VideoToolbox hardware tests.
- Decoder flush fixes in `h264dec.c` (the DXVA2-specific hunks left with the deleted Windows backend), `mpegvideo_dec.c`, `mjpegdec.c`, `ituh263dec.c`: retained in the kept decoders.
- libdav1d `skip_frame` OBU filtering and no-drain fix (`libdav1d.c`): retained but inert; Play never sets `skip_frame`.
- x86 AVX2/BMI2 ProRes decoder (`proresdec.c`, `vc2enc_*.c` hunks): deleted with the ProRes decoder, which Play's codec allowlist does not include.
- x86 AVX2 high-bit-depth swscale kernels and their out-of-bounds-write fixes (`libswscale/x86`, `slice.c`, `utils.c`): retained for the x86-64 Linux build; inert on aarch64. Note the fixes also repair an upstream 9.1 OOB read this build inherits nothing from on arm64.
- Windows-only work (D3D11VA/DXVA2/D3D12VA, MSVC build and PGO scripts, the Dx11 `bench/` harness, PowerShell tooling): deleted with those backends.

## Play modifications after vendoring

Built only for `aarch64-apple-darwin` and `x86_64-unknown-linux-musl`. Retention was derived from Play's own contracts: the demuxer whitelist in `crates/player-media/src/input.rs`, the decoder names in `codec_id_for_name`, the producer manifest component contract in `scripts/ffmpeg-manifest.sh`, and the fixture corpus. Physically deleted:

- Whole trees: `fftools/`, `libavdevice/`, `libavfilter/`, `libswresample/`, `bench/`, `doc/`, `presets/`, `scripts/`, `tools/`, `.github/`, upstream CI and release packaging, FATE (`tests/fate`, refs and assets, most of `tests/` outside `tests/checkasm`), Deckard's Windows build/PGO infrastructure and the already-applied `patches/upstream/`.
- Libraries trimmed to `libavutil`, `libavcodec`, `libavformat`, `libswscale` in `configure`'s `LIBRARY_LIST` and the top-level Makefile.
- Components, by removing their Makefile stanzas, sources (including asm variants), registration externs and configure list entries: every encoder, muxer, filter, device and bitstream filter except `vp9_superframe_split` (the VP9 decoder requires it at open) plus the generic `source`/`sink`/`packetsync` plumbing; every decoder except `h264`, `hevc`, `vp9`, `mpeg4`, `mjpeg`, `png`, `libdav1d`, and native `av1` (Linux only); every demuxer except `mov`, `matroska`, `avi`, `mp3`, `flac`, `wav`, `ogg`; every parser except `aac`, `ac3`, `av1`, `flac`, `h264`, `hevc`, `mpeg4video`, `mpegaudio`, `opus`, `vorbis`, `vp9`; protocols `file`, `pipe`, `fd` only (no network, TLS or streaming code); hardware backends except VideoToolbox (macOS) and VA-API (Linux).
- Audio/subtitle decoders (AAC, MP3, FLAC, Opus, Vorbis, PCM, ASS/SubRip and the rest): Play decodes audio with Symphonia and parses SubRip in Rust. Two consequences are handled in Play, not here: `find_stream_info` no longer fills AAC `profile`/channel layout from a probe decode, so `player-media` derives the HE-AAC profile and PS stereo layout from the AudioSpecificConfig; see `aac_profile_from_extradata` in `crates/player-media/src/session.rs`.
- CPU/OS support for everything except aarch64 and x86-64 Linux/macOS: other architecture directories, Windows/MinGW/MSVC/DirectX code, CUDA/NVDEC/QSV/Vulkan/MediaCodec/V4L2 backends, Android and other OS compat shims.

Code edited to remove references to deleted components (each was a compile error after deletion, verified by a full build): DV-in-AVI and DV-in-MOV (`avidec.c`, `mov.c`, `isom.h`, `dv.c`/`dv.h` deleted), APNG out of the PNG decoder (`pngdec.c`), JPEG-LS guards (`mjpegdec.c`), the FLV escape path (`ituh263dec.c`), EAC3 decoder conditionals (`aac_ac3_parser.c`), `HWACCEL_MAX` arithmetic limited to the six retained hardware accelerations, PPC/LoongArch terms in `libswscale/utils.c`, and the unconditional `cpu.h` includes for deleted architectures. Shared infrastructure that retained components still link was restored selectively from the Deckard tree: `h263dec.c` (MPEG-4 shares it), `tiff_common.c` (EXIF), `riff.c`, the Opus parser subset under `libavcodec/opus/`, `libavcodec/neon/mpegvideo.c`, and `bsf/{source,sink,packetsync,vp9_superframe_split}.c`. The generic external-library probe machinery in `configure` (libx264 and similar) is retained but inert: no such library is in any component list and builds pass `--disable-autodetect`.

dav1d is built from the Deckard-pinned videolan/dav1d commit `12da134eb39c7889724a90286e8383312cc62d0e` (archive SHA-256 `57670b70ffeb34e0a1583eca1c8c5f68ec8f70c3f0fd3419ad71286cf21476d7`) with Deckard's `patches/dav1d/0001-packed-2d-scan-descriptors.patch` applied by `scripts/build-ffmpeg-vendored.sh`; the patch does not apply cleanly to the producer's dav1d 1.5.4. The build script also works around two defects in the fleet-pinned meson fork (source-root include path, `vcs_version.h` generation, per-bitdepth archive merging); see the comments there.

## Reduction and verification at vendoring time

Source (`.c`/`.h`/asm lines): 2,075,391 lines / 5,176 files / 119 MB before, 577,301 lines / 1,729 files / 25 MB after (-72% lines). Deletions are physical files, not configure disables; configure component lists are generated from the trimmed registration files.

Library sizes (macOS, same configure flags): libavcodec 4.69 MB vendored vs 4.73 MB unmodified upstream 9.1 vs 5.75 MB pinned 9.0.2 producer runtime (which also carries encoders and GPL components).

Verification on aarch64 macOS (2026-12-14): workspace `cargo test` green with `FFMPEG_PREFIX` at the vendored prefix; Play gates corpus/audio/seek/state/input/playlist/failures/cli/local-only/dispatch green; FFmpeg checkasm 3475 tests passed; decoded-frame hashes bit-identical to both the pinned 9.0.2 runtime and unmodified upstream 9.1 (same flags, stock dav1d) across the fixture corpus and generated 720p/1080p/4K clips, including post-seek frames. MP4 open (index build) measured ~9x faster than pinned and ~9x faster than upstream 9.1 in the probe harness; software decode throughput is at parity on aarch64 (Deckard's headline kernels are x86 AVX2). The `x86_64-unknown-linux-musl` build path in the script is unverified (no container was available); promotion past experimental status needs that verification first. See `docs/ffmpeg.md`.
