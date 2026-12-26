Prefix: PLAY
Next: 90

# Backlog

Priorities are assigned by impact and likelihood. Source-confirmed paths are distinguished from hardware checks and historical measurements that remain unproven on the current build.

## P1

### PLAY-86 · P1 · Video frames are lost once the audio track has ended or has a gap

- **Area:** Playback
- **Where:** `crates/player-engine/src/sched.rs` (`audio_wanted`, `command_seek`).
- **Problem:** When the audio runs out, the scheduler reads and decodes the rest of the file at once to look for more. The video decoder keeps only 64 frames, so earlier ones are pushed out before they are shown. The clock also stops with the audio until the end of the file is read. The picture freezes and then jumps to the last frames. Files whose audio starts late and seeks past the end of the audio are hit too. Found by a random search over the scheduler simulation.
- **Recommendation:** Limit how far ahead video is decoded while looking for audio, run the clock on system time meanwhile, and return to the audio clock when audio comes back.
- **Fix with:** none
- **Effort:** M

## P2

### PLAY-21 · P2 · Terminal-launched macOS keyboard focus still needs owner verification

- **Area:** Operability
- **Where:** `crates/player-display/bridge/metal_window.m:80`, `crates/player-display/bridge/metal_window.m:399`, [manual checklist](docs/manual-checklist.md).
- **Problem:** Terminal-launch keyboard focus remains unverified on the current build. On the AppKit main thread, window creation sets the activation policy to regular, makes the window key, assigns the view as first responder, and requests app activation. The owner session check is still pending.
- **Recommendation:** On an Apple Silicon Mac, launch `build/mpv FILE` from Terminal and verify immediate keyboard control under both Metal and Vulkan without clicking the window. Record the result and trace activation and focus at launch if it fails.
- **Fix with:** `os-boundaries`
- **Effort:** S

### PLAY-75 · P2 · Symphonia mkv track names do not surface as stream titles

- **Area:** Playback
- **Where:** `vendor/symphonia/symphonia-format-mkv/src/segment.rs` (TrackElement parse), `crates/player-media/src/session.rs` (`stream_metadata`, `pilot_streams`).
- **Problem:** matroska track `Name` elements (0x536e) are not parsed, so per-stream titles never reach the track list — `multiaudio.tracks` in the traces gate expects `title: English`/`title: Japanese` on the audio tracks. symphonia's metadata model is container-level only (no per-track metadata revisions), so the chain needs either a `title` addition to the vendored `Track` struct or per-track metadata support; both diverge the vendored fork further from upstream and should be designed against what upstream would accept.
- **Recommendation:** Parse `MkvElement::Name` in TrackElement, plumb it to `StreamInfo.title` through whichever symphonia mechanism upstream would adopt, and verify `multiaudio.tracks` matches the oracle in the traces gate.
- **Fix with:** none
- **Effort:** S

### PLAY-77 · P2 · H.264 interpolation narrowing: per-position range analysis and i16 slice

- **Area:** Playback
- **Where:** `vendor/oxideav-h264/src/mc.rs` (`luma`, `chroma`, `tap6`).
- **Problem:** interpolation is the next kernel family by measured share (15.0% of sintel serial decode). First-pass tap6 intermediates on raw 8-bit samples fit i16 ([-2550, 10710], 3x headroom), but the j-position cascades apply tap6 to unclipped first-pass outputs and reach ±428400 — they cannot narrow without the bias/separation tricks ffmpeg's NEON uses. The simple positions (a/b/c/d/h/n and the e/g/p/r diagonal averages) can narrow because they only ever filter raw samples.
- **Recommendation:** Defer further narrowing unless a new profile shows measurable interpolation cost. Follow the order below if that changes.
- **Fix with:** make-it-fast
- **Effort:** M

- **Prevalence measured** (sintel-trailer-1080p): integer copy positions cover 95.3% of luma pixels; of the fractional remainder, simple positions (horizontal-only 1.6%, vertical-only 1.6%, diagonal e/g/p/r averages 0.4%) cover 3.6% of all pixels vs 1.0% for the j/i/k/q cascade family — simple positions are ~78% of fractional pixel work. Chroma is bilinear-only (no cascade) with products c*sample <= 16320 fitting i16 but sums requiring widening multiply-add — the first genuine fearless_simd widening-op use case.
- **First slice shipped (2026-12-16):** simple luma positions run on explicit fearless_simd i16x16 kernels — the key insight being that vertical positions (the cost center at ~550ns per 16x16 scalar-shaped) only vectorize in explicit rowwise form (24.5ns witness), which autovectorization cannot derive at any width. Integrated serial sintel decode improved ~5% (18.325s to 17.42s median, 4 interleaved rounds zero overlap), byte-exact across the conformance sweep. See docs/metrics.md.
- **Post-slice profile (2026-12-16, serial sintel bench):** interpolation no longer registers in the decode profile at all (0.00% of samples; mc::gather 0.3%). The remaining chroma/cascade narrowing slices are therefore deprioritized — they chase cost that does not measure. If a future profile contradicts this, the slice order is: (1) chroma bilinear narrowing — for 8-bit the full bilinear sum is bounded by 255*64+32 = 16352 so plain i16 lanes suffice, no widening ops needed (widening only matters for 10-bit); (2) the j/i/k/q cascade positions, requiring ffmpeg-style per-position signedness tricks since intermediates reach ±428400; (3) direct gather16 eliminating the per-invocation i32→i16 window narrowing copy; (4) x86-64 qualification of any further kernels on instabox (the composition rule from the PLAY-78 verdict addendum applies: body textual inside kernel!, helpers small). Deblocking is again the top kernel cost (deblock_luma_mb 5.5% of serial samples) with entropy spread broad beneath it — kernel-level attention belongs there next, not here.

### PLAY-83 · P2 · A paused exact seek can show the wrong picture

- **Area:** Playback
- **Where:** `crates/player-engine/src/sched.rs` (`queue_from`, `present_paused`).
- **Problem:** The seek stops decoding at the first frame within 0.04 s before its target. At 25 fps it shows one frame too early, at 50 or 60 fps two. When frames are more than 0.04 s apart it can show a later frame, and past the last frame it shows nothing new. Found by a random search over the scheduler simulation.
- **Recommendation:** Decode until a frame at or after the target arrives, and show the newest one at or before it.
- **Fix with:** none
- **Effort:** S

### PLAY-84 · P2 · A pause right after a seek keeps the old picture and leaves the seek open

- **Area:** Playback
- **Where:** `crates/player-engine/src/sched.rs` (`run_commands`, `command_seek`).
- **Problem:** The worker runs all waiting commands in one step. When a seek and a pause arrive together during playback, the pause stops the player before the seek has shown a frame. The old picture stays, and the seek is not reported as complete until playback resumes. Found by a random search over the scheduler simulation.
- **Recommendation:** When a pause meets a seek that has not shown its frame, show the frame and complete the seek.
- **Fix with:** none
- **Effort:** S

### PLAY-85 · P2 · The player uses a full core after one track has ended

- **Area:** Performance
- **Where:** `crates/player-engine/src/sched.rs` (`next_wakeup`).
- **Problem:** `next_wakeup` asks for an immediate step while the audio output is empty, or while video is wanted but the audio backlog is full. When the audio or the video track ends before the other, that stays true for the rest of the file, and the worker loops without waiting. Found by a random search over the scheduler simulation.
- **Recommendation:** Ask for an immediate step only when that step can read packets, and wait on the audio output only while it drives the clock.
- **Fix with:** none
- **Effort:** S

## P3

### PLAY-26 · P3 · SubRip formatting is discarded instead of rendered

- **Area:** Types
- **Where:** `crates/player-engine/src/sub.rs:208`, `crates/player-overlay/src/text.rs:36`.
- **Problem:** markup_free strips SubRip italic, bold, underline, strike, and font-color tags. TextBlock carries one style for the whole block, so the native text backends cannot preserve per-span formatting. The current limitation is deliberate in the parser but loses presentation information from supported subtitle files.
- **Recommendation:** Parse the supported SubRip tags into typed text spans and carry attributes through Core Text ranges and HarfBuzz runs, retaining plain-text fallback for malformed markup. Verify mixed styles and color within one line without broadening the SubRip-only format boundary.
- **Fix with:** `typing-audit`
- **Effort:** M

### PLAY-27 · P3 · Start alignment does not follow a paragraph's base direction

- **Area:** Types
- **Where:** `crates/player-overlay/src/display.rs:74`, `crates/player-overlay/src/text/mac.rs:328`, `crates/player-overlay/src/text/linux.rs:1076`.
- **Problem:** Align::Start always resolves to zero offset and both backends position lines with that result, so an RTL paragraph starts at the left edge. Centered subtitles avoid the issue, but start-aligned OSD messages and OSC titles do not.
- **Recommendation:** Resolve logical Start/End against each paragraph's base direction before placing its lines, consistently on both text backends. Verify mixed LTR/RTL paragraphs, wrapped lines, and the unchanged centered-subtitle path.
- **Fix with:** `make-invalid-states-unrepresentable`
- **Effort:** M

### PLAY-28 · P3 · One tall fallback glyph changes spacing throughout a text block

- **Area:** Types
- **Where:** `crates/player-overlay/src/text/mac.rs:235`, `crates/player-overlay/src/text/mac.rs:286`, `crates/player-overlay/src/text/linux.rs:1014`, `crates/player-overlay/src/text/linux.rs:1067`.
- **Problem:** Both text backends compute one block-wide maximum ascent/descent across fallback fonts, then use it as every line's spacing. One tall CJK or Thai fallback glyph therefore spreads otherwise unchanged lines apart; the size depends on the system fallback fonts.
- **Recommendation:** Base line spacing on the primary font's metrics while allocating enough ink bounds/inset for tall fallback glyphs, so layout stays stable without clipping. Verify a multi-line block with a single tall fallback glyph on each backend and preserve wrapping and outline bounds.
- **Fix with:** `typing-audit`
- **Effort:** M

### PLAY-30 · P3 · Windowed OSC input checks lack an agreed coordinate contract

- **Area:** Tests
- **Where:** `crates/player-display/bridge/metal_window.m:295`, `crates/player-app/src/app.rs:821`, `crates/player-app/src/app.rs:1441`, `tests/osc_input.py:61`.
- **Problem:** The earlier Retina run reported osc-areas in 2560x1440 backing pixels where the gate expected a 1280x720 layout, plus IPC pointer motion that did not reveal or hide the OSC. The current bridge converts native motion to backing pixels and real/injected input reach the app handlers; the current windowed failure remains unproven on hardware. Changing API units without a contract could break clients while merely hiding a test mismatch.
- **Recommendation:** Resolve the coordinate and injected-input contract in the linked draft, then reproduce on a real Retina window for both backends. Derive expected hit regions from the actual output size and separately test motion-driven reveal/hide; keep headless coverage and verify 1x as well as 2x scaling.
- **Fix with:** `test-audit`
- **Effort:** M
- **Design:** [Draft RFC](docs/rfc/PLAY-30-osc-coordinates.md)

### PLAY-33 · P3 · Metal swapchain output is limited to 8-bit SDR

- **Area:** Architecture
- **Where:** `scripts/patches/libplacebo-metal.patch:2345`.
- **Problem:** The Metal swapchain sets `CAMetalLayer` to `BGRA8Unorm` and has no EDR/HDR output contract. The renderer already accepts 10-bit source frames, which still feed the same 8-bit layer.
- **Recommendation:** Define and implement the layer pixel format, extended-range content setting, EDR color space, and matching libplacebo swapchain color metadata together. Preserve an explicit SDR fallback and verify tone mapping and output range on a suitable display before claiming HDR support.
- **Fix with:** `api-surface-and-module-boundaries`
- **Effort:** L

### PLAY-40 · P3 · The hover benchmark does not establish its intended pointer rate

- **Area:** Performance
- **Where:** `scripts/bench.py:624`, `crates/player-app/src/app.rs:715`, `crates/player-app/src/app.rs:794`, [benchmark results](docs/metrics.md).
- **Problem:** The recorded hover run achieved about 6 Hz rather than the intended 60 Hz, with roughly 150 ms per synchronous IPC mouse command. The harness waits for each reply before its 1/60-second sleep; its JSON already reports the achieved pointer_rate_hz. The current bottleneck is unproven: a blocking present and harness waiting are candidates, not established causes. Historical CPU comparisons need this workload qualification.
- **Recommendation:** Measure command round-trip time on a quiet qualified host and use the existing pointer_rate_hz result to establish the workload. Trace the delay through IPC polling and present before changing either the app or harness, and retain the achieved rate in performance comparisons. If app latency is confirmed, fix it separately from benchmark pacing and compare equivalent input workloads.
- **Fix with:** `make-it-fast`
- **Effort:** M

### PLAY-41 · P3 · Fixture generation validates the FFmpeg version but not its encoders

- **Area:** Tests
- **Where:** `tests/fixtures/gen.sh:12`, `tests/fixtures/gen.sh:21`, `tests/fixtures/gen.sh:38`.
- **Problem:** Any binary reporting ffmpeg version 9.0.2 passes the preflight, including builds without the corpus's encoders. The generator then removes the previous fixture directory and fails later on options such as -preset, leaving an incomplete corpus. The earlier claim that every later gate necessarily times out was not established and is removed.
- **Recommendation:** Check the exact encoders and required generator capabilities before deleting or replacing the fixture directory, with an actionable message naming what is missing. Generate into a temporary directory and publish only a complete validated corpus. Exercise a same-version encoder-deficient stub and assert that existing fixtures survive.
- **Fix with:** `error-model`
- **Effort:** S

### PLAY-51 · P3 · CoreAudio buffer-allocation failure disposes the queue twice

- **Area:** Concurrency
- **Where:** `crates/player-audio/src/backend_coreaudio.rs:198`, `crates/player-audio/src/backend_coreaudio.rs:215`, `crates/player-audio/src/backend_coreaudio.rs:425`.
- **Problem:** Once CoreAudioSink owns the queue, an AudioQueueAllocateBuffer failure manually calls AudioQueueDispose and returns. Dropping the already-constructed sink calls stop_streaming and AudioQueueDispose on the same handle again. The duplicate cleanup is source-confirmed, but the allocation-failure path and its native outcome were not exercised on macOS.
- **Recommendation:** Transfer cleanup responsibility exactly once when constructing the sink and let its owner handle subsequent failures. Add an injected allocation failure after ownership transfer and assert one disposal, covering failure after an earlier buffer allocation as well.
- **Fix with:** `os-boundaries`
- **Effort:** S

### PLAY-53 · P3 · Large Finder open batches silently lose files

- **Area:** Concurrency
- **Where:** `crates/player-display/bridge/metal_window.m:56`, `crates/player-display/bridge/metal_window.m:69`, `crates/player-display/bridge/metal_window.m:120`, `crates/player-display/bridge/metal_window.m:425`.
- **Problem:** The 64-slot input ring holds only 63 events and silently drops the next event when full. Early Finder opens accumulate in an array, then window creation enqueues the entire batch while the playback caller is blocked in dispatch_sync and cannot drain it. A batch of more than 63 valid local files therefore loses entries, while the Finder delegate reports success. This is deterministic from the queue/control flow; Finder was not exercised here.
- **Recommendation:** Deliver file-open batches through a representation that preserves the complete batch, or surface an explicit failure before claiming success. Keep any coalescing limited to input for which loss is acceptable. Verify a startup batch larger than the ring and repeated batches while ordinary input is pending.
- **Fix with:** `lifecycle-concurrency`
- **Effort:** M

### PLAY-54 · P3 · GUI letter bindings use US physical key positions

- **Area:** Operability
- **Where:** `crates/player-display/src/display.rs:208`, `crates/player-display/bridge/metal_window.m:271`, `crates/player-app/src/window.rs:165`, `crates/player-app/src/window.rs:186`.
- **Problem:** Wayland discards the keymap and forwards keycodes; macOS drops the key event's character/modifier information. Both gui_key_name tables map fixed physical positions to US letters. A non-US layout therefore does not follow the displayed letter bindings; on AZERTY the US-Q position is labeled A but still invokes quit. TUI text input follows a different path.
- **Recommendation:** Translate printable keys through the active platform layout while retaining explicit handling for navigation and other non-text keys. On Wayland retain and interpret the owned keymap; on macOS use the event's translated character information. Verify quit, mute, and OSC controls with US and a non-US layout, including modifier behavior.
- **Fix with:** `os-boundaries`
- **Effort:** M

### PLAY-56 · P3 · Several Python unit-test files still run outside make test and CI

- **Area:** Tests
- **Where:** `tests/harness.py:2482`, `tests/harness.py:2594`, `tests/test_build_deps.py`, `Makefile:48`, `.github/workflows/ci.yml:68`, `.github/workflows/macos.yml:87`.
- **Problem:** Both suites run the `unit` gate for harness tests, CTRS engine tests, and deterministic perfstat tests. Linux and macOS CI explicitly run the release archive tests. The build-deps, build-flags, bundle, Linux audit, Linux container, and native rpath test files still have no suite or CI caller. An older discovery run took 235 s, largely in `test_build_deps.py`. The current cost is unmeasured. `ProcessCpuTests` is tracked in PLAY-63.
- **Recommendation:** Measure the remaining Python test files individually. Add fast, platform-appropriate files to `unit` and put checks that need a native build, real bundle or external tools behind a documented target. Record the added suite cost.
- **Fix with:** test-audit
- **Effort:** S

### PLAY-58 · P3 · File names with control characters reach the terminal unsanitized

- **Area:** Security
- **Where:** `crates/player-app/src/app.rs:322`, `crates/player-app/src/app.rs:374`, `crates/player-app/src/app.rs:437`, `crates/player-app/src/app.rs:1873`.
- **Problem:** println!("Playing: {}", entry.path) and the open-failure message print the path raw. Reproduced: cp t.flac $'x\e[31mevil\e]0;pw\a.flac' then build/mpv --no-config --vo=null --ao=null that file | cat -v shows 'Playing: x^[[31mevil^[]0;pw^G.flac', and a missing $'nofile\e[2Jx.mp3' prints '^[[2J' in 'failed to open'. A directory argument or an m3u entry can name such a file, so a downloaded folder or playlist can inject cursor, clear and title sequences. The TUI is safe (Canvas::put maps controls to spaces; tested) and container title, artist and stream-title tags carrying ESC were not printed by the plain player in my probes (chapter titles were not probed).
- **Recommendation:** Escape or replace C0, C1 and DEL characters in every path or tag string the plain player writes (one helper next to expand_message), keeping the file path itself untouched for opening. Test the Playing line, the failed-to-open line and ${filename}.
- **Fix with:** security
- **Effort:** S

### PLAY-59 · P3 · parse_srt timestamp arithmetic is unchecked: dev builds kill the scheduler, release builds wrap

- **Area:** Resource bounds
- **Where:** `crates/player-engine/src/sub.rs:144` (`parse_timestamp`), `crates/player-engine/src/sub.rs:116` (`EngineSub::feed`).
- **Problem:** parse_timestamp parses unbounded digit strings into i64 and computes ((hours * 60 + minutes) * 60 + seconds) * 1000 without checks. Reproduced: printf '1\n99999999999999:00:00,000 --> 99999999999999:00:01,000\nboom\n' > big.srt, then build/mpv --no-config --vo=null --ao=null --sub-file=big.srt a.wav prints 'player: scheduler worker died' (dev profile: overflow checks on, the worker thread panics). dist/Player.app with the same arguments exits normally because release wraps, so the shipped build shows a garbage cue time rather than rejecting the file. EngineSub::feed has the same sum for an embedded packet with a huge duration (not reproduced).
- **Recommendation:** Use checked arithmetic in both external timestamp parsing and embedded cue end calculation. Skip out-of-range cues as malformed and add tests for both paths.
- **Fix with:** error-model
- **Effort:** S

### PLAY-60 · P3 · Playlist and subtitle readers load whole files with no size bound

- **Area:** Resource bounds
- **Where:** `crates/player-app/src/playlist.rs:175`, `crates/player-engine/src/sub.rs:90`.
- **Problem:** Playlist and external SubRip readers both use `std::fs::read`, including for paths supplied by the user, without a file-size or file-type bound. A historical playlist run reading a non-terminating device reached about 7 GB RSS. The current source still admits unbounded reads. The subtitle path has no separate measurement.
- **Recommendation:** Open the file, require a regular file, and read at most a fixed cap (for example 16 MiB for playlists and 4 MiB for subtitles) through Read::take, failing with a clear error past it. Test with a file one byte over the cap.
- **Fix with:** os-boundaries
- **Effort:** S

### PLAY-61 · P3 · player-app uses unsafe zlib FFI but AGENTS.md doesn't list it among the unsafe crates

- **Area:** Security
- **Where:** crates/player-app/src/png.rs:3, AGENTS.md
- **Problem:** png.rs declares unsafe extern "C" compress2 from zlib, but AGENTS.md's list of crates allowed unsafe code omits player-app.
- **Recommendation:** Document the existing zlib boundary in `AGENTS.md` while it remains in use. The Rust PNG/deflate replacement is tracked under RUST-3 in the [roadmap](docs/roadmap.md).
- **Fix with:** os-boundaries
- **Effort:** S

### PLAY-62 · P3 · The meta gate rejects repository-local temp paths and misses linked worktrees

- **Area:** Tests
- **Where:** `tests/harness.py:2215`, `tests/harness.py:2231`, `tests/harness.py:2594`, `scripts/fetch-gluon.sh:27`.
- **Problem:** The temp-path check flags `$TMPDIR` even when `scripts/fetch-gluon.sh` sets it under `.work/tmp`. It also flags a dummy `TMUX` value in the TUI test at `tests/harness.py:847`. The exclude check reads `.git/info/exclude` directly and therefore misses the common Git directory in a linked worktree. Neither suite includes `meta`.
- **Recommendation:** Check for use of system temp paths while allowing repository-local staging and inert test data. Resolve `info/exclude` through Git, verify the gate in a primary checkout and a linked worktree, and add it to the suite.
- **Fix with:** root-cause
- **Effort:** S

### PLAY-63 · P3 · perfstat ProcessCpuTests need 50 ms of CPU inside a 100 ms window

- **Area:** Tests
- **Where:** scripts/test_perfstat.py (ProcessCpuTests)
- **Problem:** The tests assume the process gets 50 ms of CPU within 100 ms of wall time; on a busy host they failed once.
- **Recommendation:** Measure CPU with a work-bounded loop or a generous wall bound, so scheduling latency can't fail them.
- **Fix with:** root-cause
- **Effort:** S

### PLAY-64 · P3 · Production presentation code still calls expect

- **Area:** Types · presentation
- **Where:** `crates/player-overlay/src/text/linux.rs:690`, `crates/player-overlay/src/text/linux.rs:810`, `crates/player-overlay/src/text/linux.rs:1052`, `crates/player-overlay/build.rs:17`, `crates/player-display/tests/present.rs`.
- **Problem:** The playback crates avoid `unwrap` and `expect` in production. The presentation crates still have `expect` calls in Linux text rendering and the overlay build script. Presentation test helpers also use `expect`, which is fine in tests.
- **Recommendation:** Replace the production `expect` calls with explicit handling. Check the crates with `make lint` in the musl container and run the Linux typography and Wayland presentation tests.
- **Fix with:** typing-audit
- **Effort:** S

### PLAY-65 · P3 · Public playback and presentation items with no callers

- **Area:** Dead code · consumer questions
- **Where:** AudioClock::is_paused, Resampler::buffered_input_frames, PlaybackState::supports_bool and supports_number, VideoFrame::pts_ticks, OverlayImage::alpha_at, Anchor::CENTER; output_latency and render_rgba (test callers only)
- **Problem:** These public items have no workspace callers (two only test callers), so they are either API for external consumers or dead code.
- **Recommendation:** Decide per item: remove, or keep as documented API with a test that exercises the contract.
- **Fix with:** dead-code-archaeology
- **Effort:** S

### PLAY-69 · P3 · Verify windowed and audio paths after renderer changes

- **Area:** Tests
- **Where:** `crates/player-app/src/app.rs:1492`, `tests/harness.py:436`, `tests/harness.py:1819`, [manual checklist](docs/manual-checklist.md).
- **Problem:** Repeated screenshots can reuse `screenshot_renderer`. The windowed GUI case takes one screenshot and checks its dimensions, so it does not exercise reuse. The earlier GUI, GPU API, TUI, and CoreAudio checks were deferred. The current checklist still records window and hardware audio checks as pending.
- **Recommendation:** When window and audio testing is permitted, run the GUI, GPU API, TUI and audio gates on macOS. Extend the screenshot case to take repeated screenshots and verify correct output through renderer reuse; investigate any failures.
- **Fix with:** test-audit
- **Effort:** S

### PLAY-70 · P3 · Build the Linux container's C and C++ with the owned clang

- **Area:** Build
- **Where:** `docker/linux/Dockerfile`, `docker/linux/musl-cc-wrap.sh`, `scripts/build-deps-linux.sh`; branch `build/owned-clang`
- **Problem:** The Linux container still installs Alpine `build-base`, and the musl link wrapper uses the GCC unwinder. The parked branch `build/owned-clang` at `8276458` switches native C and C++ to clang from the owned tools v6 image, retains libstdc++ for prebuilt libshaderc, and uses compiler-rt and static LLVM libunwind. The branch has no PR and predates the current tools image pin and vendored FFmpeg 9.1 build.
- **Recommendation:** Refresh the parked branch against `main` and adapt the compiler selection to the current owned tools image and vendored FFmpeg build. Verify the native dependency build, the release link closure and `make test` in the Linux container before opening a PR.
- **Fix with:** none
- **Effort:** M

### PLAY-73 · P3 · Decide direct-PCM device selection and exclusive access

- **Area:** Linux audio
- **Where:** `crates/player-audio/src/backend_alsa.rs` (automatic device loop), [Linux audio](docs/linux.md)
- **Problem:** The direct PCM backend opens playback nodes non-blocking, so a busy device returns EBUSY at once. The automatic loop treats that like an incompatible device and moves on, reporting only the last error. When PipeWire holds `pcmC0D0p`, Play silently plays to another output such as HDMI `pcmC0D3p`. The backend also needs exclusive hardware access and bypasses dmix and PipeWire. Devices that take only 24-bit packed samples, or support neither the source rate nor 48 kHz, now fail where libasound converted. Found in the independent review of #58.
- **Recommendation:** Owner decision. Either fail with a clear "device busy" error naming the node, or keep falling through but report which device was chosen and why the preferred one was skipped. Decide whether shared-server output is a non-goal on Laputa, and whether to support S24_3LE.
- **Fix with:** none
- **Effort:** S

### PLAY-74 · P3 · VA-API presentation is a host transfer; native Linux validation outstanding

- **Area:** Linux video
- **Where:** `crates/player-media/src/video.rs` (`configure`, `transfer_to_software`), `crates/player-engine/src/video.rs:50` (`PresentedFrame::from_frame` transfers hardware frames on non-macOS), `scripts/release-linux.sh` README
- **Problem:** VA-API decode itself is wired into the scheduler: Linux defaults to `--hwdec=auto`, `player-media` creates a VA-API device when a DRM render node is present, and any failure falls back to software decode in `EngineVideo::open`. But every decoded VA-API frame is transferred to host memory (`av_hwframe_transfer_data`) before presentation, so playback pays a full-frame readback and gains no zero-copy benefit. No native Linux hardware run has validated frame delivery, seeking, or the transfer path on the vendored runtime; the x86 assembly build and checkasm gate run in CI, but comparative decode/startup/seek numbers on native Linux hardware do not exist yet.
- **Recommendation:** On a Linux host with a VA-API driver and render node, validate hwdec end to end (frame counts and hashes against software decode, seek, fallback with the node hidden). Then present VA-API surfaces without the host transfer where the Vulkan output allows it (dmabuf import through libplacebo), keeping the transfer as fallback. Record native Linux checkasm counts and `scripts/bench.py` / `scripts/measure.sh final` numbers in `docs/metrics.md`.
- **Fix with:** `os-boundaries`
- **Effort:** L

### PLAY-79 · P3 · Unsupported-codec streams emit no video-reconfig — design decision needed

- **Area:** Playback
- **Where:** `crates/player-media/src/session.rs` (`pilot_track_supported` rejects unsupported tracks), golden `tests/traces/unsupported.json`.
- **Problem:** the last remaining trace diff (33/34 pass). The ffv1-in-mkv fixture's avformat-era golden expects `video-reconfig` twice because the ffmpeg runtime decoded ffv1; the Rust-native pipeline does not support ffv1 — the stream is rejected at probe, nothing is configured, and no reconfig is emitted (also the whole file is rejected when ANY track is unsupported, so even the supported FLAC audio does not play). The golden encodes ffmpeg-codec-era behavior, not mpv semantics (nothing is unsupported in mpv), so this is a product decision, not a conformance repair: (a) reject unsupported streams silently as now and re-record the golden, (b) surface the stream but emit reconfig only on first decoded frame (never — same observable), or (c) play the supported sibling tracks and only skip the unsupported one (mpv-like partial playback — larger scope).
- **Recommendation:** owner picks the contract; option (a) matches the current architecture, option (c) is a per-track rejection rework of the pilot. CI-health update (2026-12-16): the golden was re-recorded for current behavior — it could never encode the ffmpeg-era reconfigs again under ANY option since no ffv1 decoder will exist in scope, so the re-record preempts nothing; the gate is green at 34/34 locally with the design question still open here. What the choice actually decides: whether an unsupported video track kills the whole file (a, current) or the supported sibling tracks play (c). Effort is S for (a) and M for (c).
- **Fix with:** none
- **Effort:** M

### PLAY-80 · P3 · Terminal version output omits the maintainer footer

- **Area:** Owned-tool CLI
- **Where:** `crates/player-app/src/app.rs`; `crates/player-app/src/options.rs`; https://github.com/joshuarli/usr/blob/728d4a2b/dotfiles/base/.agents/standards/design-cli.md#owned-tools
- **Problem:** `player --version` prints its version without the maintainer footer that the owned-tool contract asks for on a terminal.
- **Recommendation:** On a terminal, end the version output with the maintainer footer once. Keep the redirected output as it is, because scripts read it. Test both on a PTY and redirected.
- **Acceptance:** A PTY test and a redirected test cover the version output, and the next release prints it.
- **Fix with:** none
- **Effort:** S

### PLAY-82 · P3 · The last picture is dropped when it arrives late at the end

- **Area:** Playback
- **Where:** `crates/player-engine/src/sched.rs` (`present_due`).
- **Problem:** A video decoder gives up its last frames only when the whole file ends. When the audio runs more than 0.1 s longer than the video, or a playing seek goes past the last frame, those frames are late and all are dropped, so the screen stays on an earlier picture. Found by a random search over the scheduler simulation.
- **Recommendation:** While draining, show the newest frame even when it is late.
- **Fix with:** none
- **Effort:** S

### PLAY-87 · P3 · Seeks and pauses move the clock away from the audio

- **Area:** Playback
- **Where:** `crates/player-engine/src/sched.rs` (`step`, `command_seek`).
- **Problem:** Commands run before the clock has seen how far the audio device got since the last step. After a seek the clock starts ahead by that time, and each pause leaves it behind by that time. The worker steps at least every 10 ms, so each error is small, but pauses add up until the next seek. Found by a random search over the scheduler simulation.
- **Recommendation:** Read the device position before running commands, and again after a seek has flushed the output.
- **Fix with:** none
- **Effort:** S

### PLAY-88 · P3 · Turning audio off in an audio-only file leaves playback running forever

- **Area:** Playback
- **Where:** `crates/player-engine/src/sched.rs` (`Command::DisableAudio`).
- **Problem:** With no track left to read, the scheduler never reaches the end of the file. It stays in `Playing`, and its position runs past the duration. Found by a random search over the scheduler simulation.
- **Recommendation:** Owner decision. Either end playback at once, or play silently and end at the duration. Compare with mpv first.
- **Fix with:** none
- **Effort:** S

### PLAY-89 · P3 · The last frames of a video track that ends before the audio are skipped

- **Area:** Playback
- **Where:** `crates/player-engine/src/sched.rs` (`finish_video`), `crates/player-engine/src/video.rs`.
- **Problem:** The scheduler learns that the video has ended only when the whole file ends. Until then the video decoder holds back its last frames, up to 16 with reordering. When the audio runs on, the picture stops that many frames early, and only the last one is shown at the end.
- **Recommendation:** Let the demuxer report the end of each track, or its last timestamp, and finish the video decoder there.
- **Fix with:** none
- **Effort:** M

## P4

### PLAY-67 · P4 · Small dead-code and safety leftovers from the application and harness pass

- **Area:** Dead code
- **Where:** `crates/player-app/src/osc.rs:501`, `crates/player-app/src/app.rs:698`, `scripts/install-layout.sh:43`, `scripts/build-deps.sh:131`, `scripts/build-deps-linux.sh:95`, `tests/harness.py:2553`.
- **Problem:** `Osc::overlay` and its `Rendered::full` field serve only tests. `install-layout.sh` can reach `rm -rf "$prefix/lib"` without checking that the prefix is nonempty. `GLSLANG_REV`, `SPIRV_HEADERS_REV` and `SPIRV_TOOLS_REV` are assigned in both dependency scripts and exported on macOS, with no in-tree consumers. The `play`, `mpv-diff` and `build` gates are registered outside both suites. A missing first playlist entry still aborts startup, while the historical mpv comparison skipped it. PLAY-62 tracks `meta` separately.
- **Recommendation:** Guard the install prefix before deleting anything. Remove unused pins together when the resulting dependency-cache rebuild is acceptable. Review the test-only OSC cache, standalone gate callers, and startup handling of missing playlist entries before changing them.
- **Fix with:** dead-code-archaeology
- **Effort:** S

### PLAY-68 · P4 · Playback leftovers: double observe in sched step, unproven decoder finish case, VideoToolbox lease witness

- **Area:** Tests · playback
- **Where:** `crates/player-engine/src/sched.rs:414`, `crates/player-audio/src/decode.rs:156`, `crates/player-output/src/context.rs:168`, `crates/player-engine/src/video.rs:592`.
- **Problem:** On the default state arm, `Scheduler::step` calls `observe(now)` twice. A decoder finish without an output cursor discards converted samples, and reachability with pending samples remains unproven. The NV12/P010 tests compare imported frames with transferred frames across reuse, seek and shutdown. The earlier fault injection showed the import-ring test could pass after early lease release, so those pixel comparisons do not establish the release boundary.
- **Recommendation:** Drop the redundant observe; show or rule out the finish case; add a test that fails when leases are released early.
- **Fix with:** test-audit
- **Effort:** S

