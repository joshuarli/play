# Linux

Linux builds target x86-64 and AArch64 on musl. Only x86-64 has a published Linux release. The playback engine and application layer are the same Rust code as macOS; the platform split is Wayland for the window and input, Vulkan for rendering, and ALSA for audio. The executable links the renderer closure statically and FFmpeg from the shared runtime (see `docs/ffmpeg.md`). It needs a small shared-library set because a fully static binary cannot load a Vulkan ICD, and a `wlshm` fallback was rejected because it has no GPU, HDR, or hardware decode. The build host is the Alpine image in `docker/linux/Dockerfile`, pinned by digest. `scripts/linux-container.sh COMMAND...` runs a command in that image as the calling user with the repository mounted at `/work`.

## Build

```sh
make linux
```

runs `scripts/build-deps-linux.sh` and `scripts/release-linux.sh` in the container. Individual steps: `scripts/linux-container.sh scripts/build-linux.sh` builds the Cargo `dist` profile for `<arch>-unknown-linux-musl`, writes the unstripped binary to `build-linux/bin/mpv` and a stripped `dist/bin/player`, each with a `build-linux/mpv` or `dist/player` link and a sibling `lib/` directory containing links to the FFmpeg runtime and rust-fontconfig libraries, as the installed layout `$ORIGIN/../lib` expects; `scripts/linux-container.sh scripts/audit-linux.sh` checks it. `scripts/linux-container.sh` runs with `seccomp=unconfined` and `apparmor=unconfined` so the local-only gate can create a user and network namespace with `unshare -rn`.

Docker selects the host architecture by default. With an ARM64 Docker runner, use `PLAYER_LINUX_ARCH=aarch64 make linux` to produce `dist/player-aarch64-linux-musl.tar.xz`. The container runs a native build. Use a separate checkout per architecture because build and release outputs share paths. ARM64 builds compile shaderc from pinned source with CMake, while x86-64 uses the checksum-pinned static archive. Both use the same shaderc and SPIR-V revisions.

The Linux release archive contains `bin/player`, the shared libraries under `lib/`, the README and license files. Packaging dereferences runtime library links, excludes SDK metadata such as `pkgconfig/` and normalizes permissions so the build directory’s umask and setgid bit do not change the archive. The release check verifies the SHA-256 sidecar, extracts the archive, compares the executable to the built player, runs `--version` and audits the extracted binary.

`scripts/release-linux.sh` checks the files under `licenses/` against `scripts/linux-notices.sha256` before packaging and again after extraction. FFmpeg, dav1d, zlib, libva and rust-fontconfig supply license files in their pinned source trees. libdrm 2.4.122 distributes its notices in individual files. `scripts/build-ffmpeg-vendored.sh` collects the leading comments from the core library sources and headers in a fixed order. When updating a dependency, review the upstream notices and the source list before updating any changed digests.

The build sets `-C target-feature=-crt-static`. A static-pie executable with Wayland in `NEEDED` dies in the musl loader before `main`; the production binary therefore uses the dynamic musl loader and a narrow shared-library set.

On AArch64 musl the player requests a 2 MiB default thread stack through
`PT_GNU_STACK`. Lavapipe can compile shaders on a native worker whose LLVM
stack frame alone needs 128 KiB. That can exhaust the default musl stack
before the first GUI frame. The Linux audit checks the installed ELF, and
`tests/run.sh linux-gpu-next` exercises that path with a fresh cover image.

## Dependencies

`scripts/build-deps-linux.sh` builds these as static libraries from pinned, checksum-verified sources into `.work/deps/linux`: Vulkan-Headers 1.4.363.0, shaderc 2026.4 (with glslang `e1b562a8`, SPIRV-Tools `ef96ed76`, SPIRV-Headers `04fd3caa`), and libplacebo 7.387.0. The vendored FFmpeg runtime (stripped Deckard FFmpeg 9.1 with dav1d and zlib statically inside its FFmpeg libraries, plus bundled libva and libdrm) is built by `scripts/build-ffmpeg-vendored.sh <arch>-unknown-linux-musl` into `.work/deps/ffmpeg-runtime/<arch>-unknown-linux-musl` and ships in the release tarball's `lib/`; see `docs/ffmpeg.md`. The dependency prefix holds no shared library; text shaping uses the system HarfBuzz and FreeType plus the shared rust-fontconfig library, which `crates/player-overlay/build.rs` links through pkg-config. `scripts/build-rust-fontconfig-linux.sh` builds that library for the Alpine image from the `laputa-systems/rust-fontconfig` tag `v5.0.2-laputa.2` (sha256 pinned in the script, resolution in `docker/linux/rust-fontconfig.Cargo.lock`, copied from Laputa's package) into `.work/deps/rust-fontconfig/<arch>-unknown-linux-musl`, with the `ffi` feature, fat LTO, `opt-level=s`, and SONAME `librust_fontconfig.so.5.0.2`. `RUST_FONTCONFIG_SOURCE` (a path inside the repository) builds an unreleased fork tree instead of the pinned tag. `RUST_FONTCONFIG_PREFIX` overrides the prefix, and a system install found by pkg-config (Laputa) works without it. `scripts/install-layout.sh` fills `lib/` with links to the FFmpeg runtime and this library.

The rust-fontconfig helper builds with its own fixed rustc flags and ignores the caller's `RUSTFLAGS` and `CARGO_ENCODED_RUSTFLAGS`. On AArch64, the GCC unwinder can call outlined atomic helpers. The link includes static `libgcc.a` after the unwinder and rejects unresolved symbols with `-z defs`. It reuses an installed library when the target, script, Cargo lockfile and source digest are unchanged; delete the prefix to force a rebuild. When `CARGO_ENCODED_RUSTFLAGS` is set, `scripts/build.sh` and `scripts/build-linux.sh` preserve those flags and append the required musl and linker flags to the encoded list.

Besides the four FFmpeg runtime libraries (`libavformat`, `libavcodec`, `libswscale`, `libavutil`, by the SONAMEs in the runtime manifest), the executable links only these shared libraries from the Alpine image:

| Library | Alpine package |
| --- | --- |
| musl libc | `musl` |
| `libz.so.1` (screenshot PNG compression) | `zlib` |
| `libvulkan.so.1` | `vulkan-loader` |
| `libwayland-client.so.0` | `wayland-libs-client` |
| `librust_fontconfig.so.5.0.2` | `laputa-systems/rust-fontconfig` (built by `scripts/build-rust-fontconfig-linux.sh`; Laputa package `rust-fontconfig`) |
| `libharfbuzz.so.0` | `harfbuzz` |
| `libfreetype.so.6` | `freetype` |

The runtime bundles `libva.so.2` and `libva-drm.so.2` beside the FFmpeg libraries, so a system does not need the `libva` package for Player to start. `scripts/audit-linux.sh` rejects any other `NEEDED` entry, an FFmpeg set other than the pinned SONAMEs, a RUNPATH other than `PLAYER_FFMPEG_RPATH`, any FFmpeg symbol defined in the executable, and any GNU runtime import (`@GCC_*` versions, `_Unwind_*`, `__popcountdi2`, frame registration). Rust std asks for `libgcc_s` on a dynamic musl target; `docker/linux/musl-cc-wrap.sh` links GCC's static `libgcc_eh.a` in its place, beside the static `libgcc.a` and `libstdc++.a`. The audit also rejects any libass, FriBiDi, Pango, Cairo, or Pixman in `NEEDED`, in the binary's symbols, or in the dependency prefix. rust-fontconfig reads the `<dir>` entries of `$FONTCONFIG_FILE` or `/etc/fonts/fonts.conf` at run time and scans no fonts without them, so a system needs that file (the `fontconfig` package supplies it) and fonts. Player no longer links `libfontconfig`; the audit rejects it in `NEEDED`.

## Hardware decode

`player-media` carries VideoToolbox and VA-API decode paths and a software fallback. The scheduler forwards validated `--hwdec` requests and reports the negotiated decoder through `hwdec-current`. `no` selects software, `auto` and `auto-safe` request VA-API on Linux, and `vaapi` or `vaapi-copy` requests it explicitly. Device setup failure logs a software fallback, so automated corpus and GUI gates can run without a GPU decoder, and `tests/run.sh linux-hwdec-default` checks the default property and the headless software path in the container. A real-GPU VA-API run needs a render node, a VA driver, and a compositor; it is an owner check, not part of `suite`.

The VA driver comes from the host, the same way the Vulkan ICD does: `mesa-va-gallium` for AMD and Nouveau, `intel-media-driver` for current Intel GPUs, or `libva-intel-driver` for older ones. The runtime's bundled libva discovers those drivers through its normal driver path; the libraries are bundled so the musl executable does not try to load a host distribution's incompatible libva.

- `tests/run.sh linux-vaapi` decodes the h264, hevc, vp9, and av1 fixtures with `vaapi-copy` and asserts `hwdec-current`. It needs a GPU with a render node and fails without one, so it is not part of `suite`. `scripts/linux-container.sh` passes every `/dev/dri/renderD*` into the container.
- The zero-copy path, `VK_EXT_image_drm_format_modifier` import, 10-bit output, and a different GPU for decode and display are owner checks.

## Headless GPU gate

`tests/run.sh linux-gpu-next` starts `weston --backend=headless` on a private socket under `.work/tmp`, selects Mesa lavapipe through `VK_DRIVER_FILES`, and plays the 1080p measurement fixture through `--vo=gpu-next --gpu-context=waylandvk`. lavapipe is a software device, so the gate passes `--gpu-sw=yes`; the shipped player has no such default. It also passes `--vulkan-swap-mode=mailbox`: with the default FIFO mode this headless compositor never releases swapchain buffers and `vkAcquireNextImageKHR` blocks after a few frames. FIFO pacing, fractional scale, and `wp_presentation` timing are not covered by the headless gate and stay with the owner checks on a real compositor.

## ALSA PCM

Player opens Linux playback nodes directly. Use `--audio-device=alsa/pcmC0D0p` to select card 0, device 0, or pass its full path under `/dev/snd`. Automatic selection tries playback nodes in numeric card and device order and opens the first compatible one. The user needs read and write access to the node. ALSA configuration and plugin names are outside this interface. Use `--ao=null` to run without a PCM device.

Play negotiates interleaved S16_LE or S32_LE, trying the requested layout and rate first, with stereo and 48 kHz as fallbacks. The decoder converts to the negotiated rate and layout and retains them on track changes. Surround sources currently enter the engine's stereo downmix. Devices that report batched block transfers and explicit application-pointer synchronization receive complete periods. Play buffers the partial period and pads it with silence at EOF so virtio-snd can deliver the final samples. Hardware pause preserves the kernel queue. On devices without pause, Play drains and prepares the stream before holding playback. Seek discards both queued and buffered frames.

PCM negotiation targets a 20 ms period and a 160 ms buffer. If the device rejects the exact sizes, Play retries with bounded intervals to accommodate hardware alignment and keep the buffer above the scheduler's 120 ms queue target. If system suspend invalidates a hardware pause, resuming prepares the device again and playback continues with an empty kernel queue.

The x86-64 and little-endian aarch64 ABI follows Linux v7.0, with TinyALSA 2.0.0 as a transition reference. `player-audio` uses `HW_REFINE`, `HW_PARAMS`, `SW_PARAMS`, `PREPARE`, `WRITEI_FRAMES`, `DELAY`, `PAUSE`, `DROP` and `DRAIN`. It closes the PCM file descriptor by ownership. [Linux PCM header](https://github.com/torvalds/linux/blob/v7.0/include/uapi/sound/asound.h), [generic ioctl encoding](https://github.com/torvalds/linux/blob/v7.0/include/uapi/asm-generic/ioctl.h), [TinyALSA 2.0.0](https://github.com/tinyalsa/tinyalsa/blob/v2.0.0/src/pcm.c)

The runtime audit checks the ELF dependency closure and scans its resolved objects for an ALSA library name or PCM loader symbol.

`tests/run.sh linux-audio` exercises device selection errors without a sound card. For a WAV acceptance test, build the guest probe against the production `AudioSink` implementation and run it on the pinned Alpine kernel and QEMU. The runner pins QEMU 11.1.2-r0, `pc-q35-9.2`, the Alpine `linux-stable` 7.2.9-r2 kernel and configuration, and BusyBox 1.38.0-r7. Use the modules for that same kernel release and KVM.

```sh
mkdir -p .work/tmp
kache rustc --edition 2024 -C link-arg=-fuse-ld=mold \
    crates/player-audio/tests/guest/pcm.rs -o .work/tmp/pcm-guest
python3 tests/direct_pcm_vm.py .work/tmp/pcm-guest
```

The guest asserts PCM state and reads kernel transfer counts for the short-write case. The host compares the captured WAV samples and counts against the expected stereo signals. Each scenario gets a fresh guest and output file. To run the released CLI in the same guest, add `--player-root ROOT` with the released `bin/player`, its loader and the resolved ELF dependencies under `ROOT/lib`.

## Fixtures

Both architectures use the test-only FFmpeg 9.0.2 generator. The x86-64 image installs the pinned archive. For ARM64, build the fixture tools in a trusted checkout of `laputa-systems/ffmpeg-build` at `d7c3d0a1decacdaf1fc45775a787ac0bc9519c4c`. Run the following from Play on an ARM64 Docker host.

```sh
producer="$HOME/repos/laputa-systems/ffmpeg-build"
(cd "$producer" && scripts/linux-build.sh aarch64-unknown-linux-musl fixtures)
export PLAYER_ARM64_FIXTURE_BIN="$producer/.work/stage/aarch64-unknown-linux-musl/fixtures/bin"
PLAYER_LINUX_ARCH=aarch64 scripts/linux-container.sh tests/run.sh fixtures
```

The container mounts the generator directory read-only. The player build does not require that mount. Keep it set for tests that use the corpus. The runtime FFmpeg lacks the external encoders.

`tests/fixtures/gen.sh` generates the files listed in `tests/fixtures/manifest.json`. The gate compares stream structure across hosts. Encoder thread counts and SIMD paths can change the output bytes, so the manifest records hashes for reference. After an intended structural change, review the drift and run `tests/fixtures/gen.sh --write-manifest`.
