# FFmpeg

Player links a vendored, stripped Deckard-derived FFmpeg 9.1 built from `vendor/ffmpeg` by `scripts/build-ffmpeg-vendored.sh`. There is no external runtime release and no FFmpeg code in Player's executable: the three linked shared libraries (`libavformat`, `libavcodec`, `libavutil`) are found through the installed layout below; the prefix still builds `libswscale`, which Player no longer links after its last callsite moved to Rust (RUST-3). The runtime is licensed LGPL version 2.1 or later; license texts for FFmpeg, dav1d, and zlib ship in both release artifacts. `vendor/ffmpeg/PIN` is the single machine-readable source for the FFmpeg version and Deckard commit; `vendor/ffmpeg/UPSTREAM.md` records the retained patches and what Play deleted; the runtime's `share/ffmpeg-build/manifest.json` records the Deckard commit, the Play revision that built it, and the components actually compiled. The runtime release string is `9.1+vendored-<deckard commit>`, recorded in the Linux tarball's README and in `Player.app/Contents/Info.plist` as `PlayerFFmpegRuntime`.

Promotion evidence: decoded frames are bit-identical to the previous pinned FFmpeg 9.0.2 runtime and to stock upstream 9.1 across the corpus and generated clips (including post-seek continuation), checkasm passes, ASan/UBSan are clean over the corpus and corrupted variants, and VideoToolbox hardware decode matched the pinned runtime on frame counts with elapsed time within noise. The Linux musl build was verified by a `zig cc` cross-build including the VA-API objects and dav1d; the pinned-container build and VA-API runtime behavior are gated by CI and the owner checklist. x86-64 builds require NASM (pinned `nasm=3.01-r0` in the Linux container) so FFmpeg x86 assembly and dav1d assembly are always compiled; the build fails rather than silently falling back to C. `scripts/checkasm.sh <target>` runs the built checkasm suite in CI on both platforms.

## Vendored tree

`vendor/ffmpeg` is `timsoret/deckard-ffmpeg` branch `deckard/9.1` at commit `31a051237911982f3ae045b5d26941ce8b323791` (base FFmpeg `0cad0744d7b8346c4100412f72cf338f814862d9`), physically reduced to Play's contract: four libraries, seven demuxers, seven video decoders (plus native AV1 on Linux), eleven parsers, the `vp9_superframe_split` bitstream filter, the `file`/`pipe`/`fd` protocols, and VideoToolbox or VA-API hardware acceleration only. Audio and subtitle decoding are not built; Symphonia and the Rust text stack own them, and `player-media` derives the HE-AAC profile and PS channel layout from the AudioSpecificConfig the way FFmpeg's `mpeg4audio.c` does. See `UPSTREAM.md` for the deletion list and the Deckard patch audit.

## Build

```sh
scripts/build-ffmpeg-vendored.sh aarch64-apple-darwin
scripts/linux-container.sh scripts/build-ffmpeg-vendored.sh x86_64-unknown-linux-musl
```

The script builds the patched dav1d (Deckard's scan-descriptor patch applied to the pinned dav1d commit; a stamp of the patch hash re-extracts the dav1d tree when the patch changes), a static zlib, and on Linux shared libdrm and libva from checksum-pinned tarballs. Every archive's checksum is verified on each run, including reused downloads. It then configures and builds the vendored FFmpeg into `.work/deps/ffmpeg-runtime/<target>`, copies the license texts into `share/ffmpeg-build/licenses/`, and derives the manifest's component lists from the compiled `config.h`, failing if they differ from the requested allowlist. On Linux the libva/libdrm shared libraries are copied into that prefix's `lib/` and recorded in its manifest. The build is skipped when the prefix manifest's `input_sha256` matches the current script, configure arguments, and tracked vendor tree (and no untracked vendor file exists); `scripts/build.sh`, `scripts/release.sh`, and `scripts/build-linux.sh` call the script, so a normal build builds on first use. `FFMPEG_PREFIX` still overrides the prefix for control builds against another tree.

## Installed layout

Player finds the runtime through a search path relative to its executable. The build input `PLAYER_FFMPEG_RPATH` sets it when `player-app` links:

| Platform | Default | Meaning |
| --- | --- | --- |
| Linux | `$ORIGIN/../lib` | `DT_RUNPATH` of `player`. `none` builds without a RUNPATH. Any other value must be one path under `$ORIGIN`. |
| macOS | `@executable_path/../../../lib` | Development `LC_RPATH` linking `player-media`; `scripts/bundle.py` deletes it from the app, which carries the libraries in `Contents/Frameworks` instead. Any other value must be one path under `@executable_path` or `@loader_path`. |

An absolute path is rejected, so no build-tree path reaches the executable. The layouts are:

- **Linux.** The release tarball carries `bin/player` and a sibling `lib/` holding the vendored runtime's libraries, the bundled libva/libdrm, and `librust_fontconfig`. A symlink to `player` on `PATH` works, because the loader resolves `$ORIGIN` from the real executable.
- **Laputa.** The runtime's libraries are in `/usr/lib`, so build with `PLAYER_FFMPEG_RPATH=none` and the normal loader search finds them; `player` can live in `/usr/bin`.
- **macOS.** `Player.app` is self-contained: the three linked runtime libraries sit in `Contents/Frameworks` beside the other bundled libraries, linked as `@rpath/<library>.<major>.dylib` through `@executable_path/../Frameworks`. License texts are in `Contents/Resources/licenses`. The archive CI smoke-tests the extracted app away from the build tree.

On Linux the runtime itself needs only a musl loader; `libva` and `libva-drm` are bundled beside the FFmpeg libraries, while dav1d and zlib are statically inside libavcodec and libavformat. The tarball also carries `licenses/` with the FFmpeg, dav1d, and zlib texts. VA-API hardware decoding additionally needs a compatible host driver, discovered by libva under `/usr/lib/dri` or through its normal driver-path configuration; software decoding remains available without one. The scheduler requests VA-API decode by default on Linux (`--hwdec=auto`) and falls back to software on any failure; decoded hardware frames are transferred to host memory for presentation, so zero-copy VA-API presentation remains future work (PLAY-74).

## Link

`crates/player-media/build.rs` uses `crates/player-build/src/ffmpeg_runtime.rs`:

- The prefix is `FFMPEG_PREFIX` if set, otherwise `.work/deps/ffmpeg-runtime/$TARGET`. There is no fallback to a system, Homebrew, or older prefix.
- The prefix must pass the manifest check: profile `vendored`, the Rust target, FFmpeg 9.1, the Deckard commit recorded in `VENDORED_DECKARD_COMMIT` (generated from `vendor/ffmpeg/PIN` by `crates/player-build/build.rs`), and the archive name, with each of the three linked libraries carrying its SONAME (Linux) or install name (macOS). It must also hold the FFmpeg headers, each `.pc` file and library file and link, and no static archive. The manifest's `producer.commit` records the Play revision that built the prefix and is not part of the check.
- Link flags come from `pkg-config --libs` for the three linked libraries with `PKG_CONFIG_LIBDIR` set to the runtime only. The only accepted tokens are `-L` for the runtime's `lib/` and `-l` for one of the three libraries; each links as a shared library, so the executable's `NEEDED` (or load commands) name the runtime's SONAMEs (or install names).
- The search path is a symlink to the runtime's `lib/` inside `OUT_DIR`, because Cargo puts build-script search paths on the library path of `cargo test` and `cargo run` only inside the target directory. On macOS each crate that links `player-media` also adds an rpath to the runtime's `lib/` for development and test binaries; `scripts/bundle.py` deletes every absolute rpath from the app.
- The build reruns when `FFMPEG_PREFIX`, `PLAYER_FFMPEG_RPATH`, or the runtime's manifest, `include/`, or `lib/` changes.

Development and release trees use the installed layout. On Linux `scripts/install-layout.sh` writes `build-linux/bin/mpv` and `dist/bin/player`, a `build-linux/mpv` or `dist/player` link to them, and a `lib/` directory of links to the runtime's libraries and `librust_fontconfig`. On macOS `scripts/bundle.py` copies the runtime's libraries into `Player.app/Contents/Frameworks` and the license texts into `Player.app/Contents/Resources/licenses`; the app needs nothing beside it.

## Gates

`tests/run.sh ffmpeg-audit` (`scripts/ffmpeg-manifest.sh --check [manifest.json]`) reads the runtime manifest, by default from `.work/deps/ffmpeg-runtime/<target>`. It checks Player's contract:

- the profile is `vendored`, the target is the Rust target, FFmpeg is 9.1, `sources.ffmpeg.commit` is the Deckard revision from `vendor/ffmpeg/PIN`, and `producer.commit` records the Play revision;
- no output devices and no input device but `lavfi`; every protocol is local (`file`, `pipe`, or `fd`), none is a network scheme from `scripts/network-schemes.txt`, and `--disable-network` is configured;
- each of the four libraries carries its SONAME or install name;
- the required playback demuxers (`mov`, `matroska`, `avi`, `mp3`, `flac`, `wav`, `ogg`) and decoders (`h264`, `hevc`, `libdav1d`, `vp9`, `mpeg4`, `png`, `mjpeg`) are present. macOS also needs the VideoToolbox hwaccels. Linux needs the native `av1` decoder and the VA-API hwaccels;
- the license is LGPL version 2.1 or later;
- `dav1d` is the only external library. Both targets bundle dav1d and zlib; Linux additionally bundles libva and libdrm, and the audit requires SONAMEs for the bundled `libva` and `libva-drm` libraries.

The vendored tree builds no encoders, muxers, filters, or audio/subtitle decoders, so there is no wider component surface to police. Play's code still enforces its own narrower contract:

- `player-media` sets `format_whitelist` to the playback demuxers above, so a container Player does not support fails to open. The session reads through a custom IO context over the local file, so no FFmpeg protocol opens the input.
- `VideoSession` opens only video streams, and only the video codec IDs in `codec_id_for_name`; Symphonia decodes audio from FFmpeg's demuxed packets. `player-media`'s tests cover both.

`scripts/audit-linux.sh` checks that the executable's FFmpeg `NEEDED` entries are exactly the vendored SONAMEs from the manifest, that its RUNPATH is the `PLAYER_FFMPEG_RPATH` value and there is no RPATH, that `ldd` resolves through that layout, that `avformat_open_input` is an import, that the executable exports no FFmpeg symbol, and that the unstripped executable defines no FFmpeg or dav1d symbol. The macOS `release` gate checks that `Player.app` bundles exactly the manifest's FFmpeg dylibs in `Contents/Frameworks`, links exactly the manifest install names, carries the license texts, has no sibling-runtime rpath, and records the runtime release in `Info.plist`. CI additionally runs `scripts/checkasm.sh <target>` on both platforms and smoke-tests the extracted macOS archive.

## Update

To move the vendored tree, update `VERSION` and `DECKARD_COMMIT` in `vendor/ffmpeg/PIN` (the build script, the manifest audit, and `player-build` all read it), then rebuild and run `tests/run.sh ffmpeg-audit`, `scripts/audit.sh`, and `tests/run.sh suite`, and run the Linux half in the container. The input-hash skip keys on the tracked vendor tree, so a tree change rebuilds automatically. Reviewing upstream FFmpeg security fixes against the vendored 9.1 branch remains a manual step when Deckard rebases; the differential corpus in `tests/fixtures/` is the regression check.

## Fixtures

`tests/fixtures/gen.sh` needs FFmpeg 9.0.2 with the corpus's encoders: Homebrew `ffmpeg` on macOS (`scripts/dev-deps.sh` pins it), or the checksum-pinned ffmpeg-build fixtures archive installed at `/opt/ffmpeg-fixtures` by `docker/linux/Dockerfile`. The container puts that archive's `bin/` first on `PATH`. This is a test-only dependency; the app never runs the fixture generator's FFmpeg. Before replacing fixtures, the generator checks the version and the required encoder, filter, device, muxer, and demuxer lists using the configured FFmpeg and FFprobe. Run `python3 -m unittest discover -s tests -p test_fixture_capabilities.py -v` for the independent synthetic preflight failure controls; the existing `fixtures` gate runs the pinned real generator and compares stream structure. Generation and stream validation run in a private staging directory. Only a complete validated corpus replaces the active fixtures; an ordinary publication error restores the previous directory, or retains its backup for recovery if restoration fails. This is not an atomic directory swap for concurrent readers.
