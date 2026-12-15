# Metrics

Automated playback is headless (`--vo=null --ao=null`), so GUI and renderer behavior is owner-run. Rows are medians of seven runs, except the earliest rows, which predate the seven-run method and are medians of three. The spread is kept in `.work/tmp/measure-LABEL.json`. RSS and CPU come from `/usr/bin/time -l`; the measurement fixtures are generated in `.work/fixtures/measure`.

## Measurement history

<!-- measure:begin -->
| Date | Revision | Label | mpv B | stripped B | closure B | files | cold ms | warm ms | first frame ms | idle MB | 1080p MB | 1080p CPU s | 4K CPU s | seek ms | exit ms | protocols | notes |
|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| 2026-10-31 | bda16d3a5dbd | baseline | 4500432 | 4073296 | 59084272 | 34 | 79.43 | 82.71 | 177.25 | 79.38 | 214.73 | 0.21 | 0.50 | 0.64 | 2.90 | 60 | headless, 3 s clips |
| 2026-10-31 | 5c2b487e4577 | p1.3 | 15890416 | 13565152 | 21037712 | 17 | 66.42 | 67.17 | 145.92 | 78.23 | 210.88 | 0.19 | 0.47 | 0.33 | 2.57 | 16 | headless, 3 s clips |
| 2026-10-31 | 301179b792e7 | p5.5 | 16565152 | 14089312 | 21037712 | 17 | 71.44 | 68.78 | 165.64 | 76.39 | 209.33 | 0.17 | 0.44 | 0.26 | 2.66 | 1 | headless, 3 s clips |
| 2026-11-01 | ee06243e8cc4 | p6.1 | 16466080 | 13990240 | 21037712 | 17 | 66.18 | 63.17 | 148.24 | 79.03 | 210.61 | 0.18 | 0.45 | 0.68 | 3.10 | 1 | `osc.lua` 466 lines |
| 2026-11-01 | acf2fea2c172 | p8.2 | 13998112 | 13998112 | 16998336 | 12 | 60.50 | 60.25 | 143.38 | 85.33 | 217.14 | 0.16 | 0.42 | 1.73 | 3.11 | 1 | stripped and thinned |
| 2026-11-01 | 8e393464c387 | final | 13998112 | 13998112 | 16998336 | 12 | 62.94 | 63.02 | 148.39 | 85.38 | 217.41 | 0.17 | 0.43 | 1.85 | 3.00 | 1 | before the cdylib link |
| 2026-11-01 | 7a8958b9757a | final | 9640432 | 9640432 | 17166736 | 13 | 162.11 | 115.73 | 220.07 | 84.78 | 216.88 | 0.23 | 0.55 | 3.21 | 4.24 | 1 | host loaded |
| 2026-11-01 | 12b060d0108c | final | 9640096 | 9640096 | 17150384 | 13 | 70.89 | 67.77 | 141.05 | 84.17 | 215.55 | 0.18 | 0.48 | 24.41 | 2.87 | 1 | headless, 3 s clips |
| 2026-11-01 | cbb4ec27c8ea | final | 9640096 | 9640096 | 17150384 | 13 | 72.01 | 72.78 | 154.3 | 84.33 | 216.09 | 0.16 | 0.43 | 23.99 | 3.08 | 1 | headless, 3 s clips |
| 2026-11-02 | c047192252df | final | 9707520 | 9707520 | 17334096 | 13 | 70.19 | 65.2 | 152.83 | 84.34 | 215.83 | 0.16 | 0.59 | 25.0 | 4.55 | 1 | headless, 3 s clips |
| 2026-11-02 | 96331a98445a | final | 9707520 | 9707520 | 17334096 | 13 | 65.47 | 63.14 | 150.12 | 83.92 | 215.83 | 0.18 | 0.44 | 23.68 | 3.06 | 1 | headless, 3 s clips |
| 2026-11-02 | d4756faa3a87-dirty | final | 9707328 | 9707328 | 17334096 | 13 | 64.93 | 61.46 | 156.77 | 83.98 | 214.08 | 0.31 | 0.63 | 30.0 | 6.4 | 1 | headless, 3 s clips |
| 2026-11-03 | cfd4d827ecc4-dirty | final | 9707328 | 9707328 | 17334096 | 13 | 64.74 | 72.02 | 157.86 | 83.98 | 216.14 | 0.18 | 0.46 | 23.73 | 5.12 | 1 | headless, 3 s clips |
| 2026-11-03 | ee5021c5256e-dirty | final | 9440304 | 9440304 | 17334096 | 13 | 68.31 | 66.83 | 154.31 | 83.84 | 213.31 | 0.26 | 0.61 | 28.99 | 6.37 | 1 | headless, 3 s clips |
| 2026-11-03 | 7e9f4ba571d9 | final | 9440304 | 9440304 | 17334096 | 13 | 58.2 | 53.85 | 139.61 | 83.94 | 215.83 | 0.17 | 0.44 | 25.33 | 3.21 | 1 | headless, 3 s clips |
| 2026-11-03 | ab74141fcb7a-dirty | final | 7617088 | 7617088 | 15127360 | 12 | 18.2 | 17.63 | 35.11 | 14.33 | 219.75 | 2.96 | 2.98 | 42.21 | 11.4 | 1 | headless, 3 s clips |
| 2026-11-03 | e5d6ddd4c3bd | final | 7617088 | 7617088 | 15127360 | 12 | 17.17 | 14.75 | 34.25 | 14.33 | 219.62 | 2.97 | 2.98 | 36.09 | 10.69 | 1 | headless, 3 s clips |
| 2026-11-03 | cdb159a1e2b2 | final | 7600656 | 7600656 | 15127360 | 12 | 16.31 | 14.37 | 33.93 | 14.39 | 219.62 | 2.97 | 2.98 | 41.08 | 9.01 | 1 | headless, 3 s clips |
| 2026-11-03 | f41bb506e60d | final | 7600640 | 7600640 | 15127360 | 12 | 17.94 | 16.42 | 36.43 | 14.34 | 219.78 | 2.98 | 2.99 | 40.45 | 10.88 | 1 | headless, 3 s clips |
| 2026-11-03 | c12a3c3df488 | final | 7074160 | 7074160 | 15127360 | 12 | 17.56 | 15.9 | 34.65 | 14.25 | 218.22 | 2.96 | 2.97 | 44.45 | 10.41 | 1 | headless, 3 s clips |
| 2026-11-04 | da0c70dbde2b | final | 7107568 | 7107568 | 12606880 | 8 | 17.22 | 16.36 | 38.47 | 14.05 | 262.41 | 2.51 | 2.78 | 11.7 | 12.11 | 1 | headless, 3 s clips |
| 2026-11-04 | 3c2f7e61356d | final | 7881984 | 7881984 | 11796736 | 7 | 15.77 | 14.2 | 34.18 | 14.0 | 262.08 | 3.24 | 3.54 | 12.44 | 11.07 | 1 | headless, 3 s clips |
| 2026-11-05 | 81adbe76aa1e-dirty | final | 7898752 | 7898752 | 13946992 | 7 | 19.18 | 22.71 | 75.78 | 13.62 | 256.09 | 2.15 | 2.73 | 180.03 | 39.76 | 1 | headless, 3 s clips; perf gate deferred |
| 2026-11-05 | a6ccaba15479-dirty | final | 7898912 | 7898912 | 13946992 | 7 | 12.16 | 12.28 | 58.67 | 13.58 | 262.27 | 3.06 | 3.44 | 51.51 | 21.76 | 1 | headless, 3 s clips |
| 2026-11-12 | 5cefe2df6400 | final | 2028176 | 2028176 | 12994928 | 4 | 19.34 | 16.88 | 33.43 | 8.421875 | 69.64 | 0.12 | 0.4 | 11.76 | 10.36 | 1 | headless, 3 s clips |
<!-- measure:end -->

The `baseline` row is the original C player. The distributable budget is half of its unique closure, 29,542,136 B.

The `3c2f7e61356d` row is the first build on the `ffmpeg-build` `play-sdk` release `20261104`; its working tree differed from that commit only in docs. Against `da0c70dbde2b` the executable grows by 774,416 B because dav1d and zlib are now linked statically from the SDK, and the closure shrinks by 810,144 B and one file because `libdav1d.7.dylib` is no longer bundled. The distributable is 19,678,720 B, well within 29,542,136 B. The closure is MoltenVK, the Vulkan loader, libplacebo, and the four shaderc/glslang/SPIRV-Tools dylibs; the only protocol is `file`. Timings were taken on a busy host and are not a gate.

## Budgets

`scripts/measure.sh final` gates the release app on: distributable at most 29,542,136 B, executable at most 10 MB, 1080p RSS at most 300 MB, first frame at most 1 s, seek at most 250 ms, one `file` protocol, no network scheme, no Lua symbol, and no audio underrun. Timings are headless (`--vo=null --ao=null`). CPU is compared, not gated. The historical baseline below spent about one CPU-second per media-second on video-only playback because its scheduler worker spun when no audio was queued. The current worker waits for commands until its scheduling deadline; that baseline does not describe current behavior.

`scripts/measure.sh cpu BASELINE_PLAYER` runs seven interleaved baseline and candidate pairs and reports `improved`, `regressed`, `unchanged`, or `inconclusive` from the paired differences: the second-smallest and second-largest difference must both clear `max(5% of the baseline median, the metric's floor)`, and neither side's spread widens that tolerance. A failed trial makes the comparison `invalid`. `scripts/measure.sh compare BEFORE AFTER` applies the same rule between two recorded labels. Both print `perf gate deferred: host busy` and exit 75 when `perf-gate-ready` reports load.

The 2026-11-12 P1/P2 fix build passes the static release budgets: executable 2,028,176 B, bundled rendering closure 12,994,928 B, combined 15,023,104 B. A single three-second 1080p software-decode run with null audio and video used 73,138,176 B peak RSS. The subsequent seven-run release gate passed on a qualified host; its row is recorded above. The swap warning from lane admission does not represent the timing gate.

## Native OSC

Removing Lua took the executable from 7,600,640 B to 7,074,160 B; headless timings did not move beyond noise (1080p CPU 2.98 s against 2.97 s over seven interleaved pairs). GUI CPU at 2560x1440 backing pixels on 1080p video, median of five interleaved runs against the Lua release:

| Scenario | Lua OSC | Native OSC |
|---|---:|---:|
| Paused, OSC hidden | 0.8% | 0.6% |
| Paused, OSC shown | 27.2% | 0.8% |
| Pointer moving over the seek bar | 28.3% | 10.2% |
| Playing, OSC hidden | 14.2% | 13.8% |

## Interactive benchmarks

`scripts/bench.py MODE` measures what a user feels in the GUI player, against Homebrew mpv where it can. Fixtures are generated into `.work/fixtures/bench`: `h264-gop10.mp4` (1080p24 x264, 250-frame GOP, AAC) and `vp9-opus.webm` (1080p VP9 realtime, 150-frame GOP, Opus); the workload fixtures are `video-1080p.mp4`, `av-1080p.mp4` and `video-4k.mp4`, each 30 s so a steady playback window fits. Every mode checks `perf-gate-ready` before and `perf-gate-ready -1` after, writes `.work/bench/<timestamp>-<mode>.json` (with the `--player-arg` options appended to the name, as in `bench-frames-gpu-api-metal.json`), and exits 75 with `perf gate deferred: host busy` when either check fails.

CPU is the process's own CPU time from `proc_pid_rusage` on macOS and `/proc/PID/schedstat` on Linux, not the 10 ms `ps` time, so a 3 s window resolves below 0.01%.

- `seek`: a target trace precomputed from `--seed`; latency runs from the command to its `playback-restart`, and the landing error is read from `time-pos` then. A seek that times out or lands outside its precision bound (1.5 frames for `exact`, the GOP for `keyframes`) fails the trial instead of becoming a sample. Success count, absolute error, and latency are reported separately, 15 per fixture and precision; mpv runs exact only.
- `audio-cpu`: CPU percent over 10 s of `--no-video --ao=null` playback.
- `frames`: fullscreen playback with the OSC hidden then shown: dropped frames, CPU, and RSS.
- `gui-cpu --baseline OLD_PLAYER` or `--baseline-arg OPTION`: interleaved candidate and baseline runs of four scenarios (paused with the OSC hidden or shown, the pointer sweeping the seek bar at a target of 60 Hz, playing with the OSC hidden), medians and max-min spread of `--runs`. The JSON records achieved `pointer_rate_hz`; use it when comparing hover workloads, because synchronous IPC can keep the rate below the target.
- `workloads`: `paused-open`, `ended-open`, and `playing` on each workload fixture. `playing` warms up until `time-pos` passes 0.5 s, then measures CPU, memory and the engine counters the player exposes (`frame-drop-count`, `estimated-vf-fps`) over `--seconds` of steady playback. It reports CPU-s per media-s and fails a trial when `time-pos` does not advance at least 90% of the wall window. A fixture shorter than warmup + window + 2 s is regenerated, or the run stops if the recipe itself is too short.
- `--player-arg OPTION` (repeatable) passes an option such as `--gpu-api=metal` to the measured player; `--baseline-arg` does the same for the `gui-cpu` baseline, so one binary can be compared against itself. Every row names the options it ran with.

`--runs` is the pass count for every mode when given, so a paired run over `--baseline` gets exactly that many interleaved pairs. Without it, seek uses 15 samples and the paired modes keep 3 pairs for `audio-cpu`, `frames` and `workloads` and 5 for `gui-cpu`.

Per-metric absolute floors live in `perfstat.METRIC_FLOORS` and enter the paired-comparison tolerance as `max(5% of the baseline median, floor)`: 0.5 percentage points for `cpu_percent`, 0.01 CPU-s per media-s, 8 MB for either RSS figure, 5 ms for `latency_ms`, and 0.01 s for `error_s`. The recorded A/A run of one binary against itself stayed inside them on every metric (see [the historical scheduler measurements](#historical-scheduler-and-osc-measurements)).

Results from 2026-11-03 on the native-OSC build. The host was not quiet for every run, so treat them as indicative:

| Metric | Player | mpv |
|---|---:|---:|
| Exact seek to playing, h264 | 159 ms | 107 ms |
| Exact seek to playing, VP9 | 137 ms | 107 ms |
| Keyframe seek to playing (OSC bar) | 115-118 ms | not measured |
| Audio-only CPU | 0.5-0.7% | 1.0-1.1% |
| Fullscreen, OSC hidden | 0 drops, 16-20% CPU, 263-287 MB | |
| Fullscreen, OSC shown | 0-1 drops, 29-33% CPU, 414-437 MB | |

The libass-to-native overlay change (`gui-cpu`, five interleaved runs against `d0e94ad`) measured: paused 0.4-1.0% against 0.4-1.0%, playing 20.2% against 19.2% (h264) and 24.4% against 25.8% (VP9), and seek-bar hover 14.3% against 9.0% (h264) but 12.0% against 11.6% (VP9). The host went busy before the closing check, so the run does not count as a gate.

## Historical scheduler and OSC measurements

These completed measurements used an Apple Silicon host with `perf-gate-ready` quiet before and after, on the `dist` build except the explicitly labeled dev-build row. They are not a measurement of the current revision and are not comparable with the history above, which mixed profiles and hosts.

Baseline `4ef6495`, `bench.py workloads`, 3 s windows of steady playback, headless:

| Workload | CPU | CPU-s per media-s | Drops | Steady RSS |
|---|---:|---:|---:|---:|
| video-1080p playing | 102.3% | 0.99 | 0 | 274 MB |
| av-1080p playing | 27.3% | 0.26 | 0 | 86 MB |
| video-4k playing | 102.0% | 0.99 | 77 | 987 MB |
| video-1080p paused-open | 0.0% | | | 70 MB |
| video-1080p ended-open | 0.2% | | | 274 MB |

The A/A run of that binary against itself (7 pairs) gave `unchanged` on every metric: the playing CPU per media-second differed by -0.009 to +0.003 against a 0.049 tolerance.

Recorded improvements (`bench.py`, 7 interleaved pairs, quiet host):

| Change | Workload | Before | After |
|---|---|---:|---:|
| Scheduler waiting and frame ownership | video-1080p playing, CPU-s per media-s | 0.99 | 0.27 |
| Scheduler waiting and frame ownership | video-1080p playing, steady RSS | 274 MB | 85 MB |
| Scheduler waiting and frame ownership | video-4k playing, steady RSS | 987 MB | 227 MB |
| Scheduler waiting and frame ownership | video-only drops per 3 s | about 76 | 0 |
| Single-device presentation | GUI h264 1080p playing, OSC hidden, CPU | 52.5% | 41.8% |
| Single-device presentation | GUI playing, OSC hidden, RSS | | 38-40 MB less |
| Overlay recomposition | GUI seek-bar hover, CPU (dev build) | 16.7% | 14.0% |

av-1080p headless playback was unchanged by the scheduler change (0.26 CPU-s per media-s). The recorded hover workload achieved about 6 Hz against its 60 Hz target (PLAY-40); reruns must be compared at an established achieved rate.

## Historical Metal backend comparison

Candidate `--gpu-api=metal` measured against baseline `--gpu-api=vulkan` on the same release binary (`dist/Player.app/Contents/MacOS/player`, revision `a6ccaba`). The host was quiet throughout (`perf-gate-ready` passed before and after each mode with load <= 0.38/core; earlier measurements taken on a busy host were deferred). These runs used the former two-device pipeline with headless-render CPU readback and window re-upload. Current normal presentation uses one device and no CPU readback, so these results do not establish the current backend cost.

### GUI CPU and memory

Medians and max-min spread across five interleaved candidate and baseline runs on 1080p fixtures at 1280x720 (`scripts/bench.py gui-cpu --player-arg=--gpu-api=metal --baseline-arg=--gpu-api=vulkan`):

| Fixture | Scenario | Metal CPU | Vulkan CPU | Metal RSS | Vulkan RSS |
|---|---|---:|---:|---:|---:|
| h264-gop10 | Paused, OSC hidden | 0.60% ± 0.22% | 0.78% ± 0.20% | 208 MB | 234 MB |
| h264-gop10 | Paused, OSC shown | 0.79% ± 0.22% | 0.78% ± 0.19% | 293 MB | 334 MB |
| h264-gop10 | Seek bar hover (target 60 Hz) | 5.88% ± 0.65% | 5.38% ± 0.43% | 297 MB | 321 MB |
| h264-gop10 | Playing, OSC hidden | 27.29% ± 0.60% | 22.72% ± 1.11% | 270 MB | 288 MB |
| vp9-opus | Paused, OSC hidden | 0.78% ± 0.21% | 0.78% ± 0.22% | 184 MB | 210 MB |
| vp9-opus | Paused, OSC shown | 0.79% ± 0.21% | 0.78% ± 0.20% | 268 MB | 308 MB |
| vp9-opus | Seek bar hover (target 60 Hz) | 5.73% ± 1.10% | 4.88% ± 0.70% | 279 MB | 296 MB |
| vp9-opus | Playing, OSC hidden | 32.13% ± 1.18% | 25.78% ± 0.64% | 247 MB | 262 MB |

In these runs Metal held 15–41 MB less resident memory across all GUI scenarios. Paused CPU and seek-bar hover were at parity within spread. Active playback drew 4.5–6.4 percentage points more CPU on Metal under the former two-device readback pipeline.

### Fullscreen frame drops

Medians and spread across three interleaved rounds of 8 s fullscreen playback (`scripts/bench.py frames`):

| Fixture | OSC | Metal drops | Vulkan drops | Metal CPU | Vulkan CPU | Metal RSS | Vulkan RSS |
|---|---|---:|---:|---:|---:|---:|---:|
| h264-gop10 | hidden | 12 (11–15) | 13 (11–16) | 30.0% ± 0.5% | 26.1% ± 0.8% | 269 MB ± 5 MB | 289 MB ± 8 MB |
| h264-gop10 | shown | 18 (15–19) | 21 (12–21) | 41.4% ± 1.2% | 37.2% ± 1.2% | 358 MB ± 14 MB | 378 MB ± 14 MB |
| vp9-opus | hidden | 47 (45–56) | 43 (42–49) | 35.4% ± 6.4% | 30.2% ± 1.2% | 254 MB ± 15 MB | 274 MB ± 13 MB |
| vp9-opus | shown | 51 (51–62) | 54 (53–55) | 46.8% ± 14.3% | 40.0% ± 1.0% | 341 MB ± 5 MB | 352 MB ± 22 MB |

Frame drop counts are essentially identical between backends (within 1–4 frames over 8 s). Metal maintains a consistent ~20 MB RSS reduction fullscreen.

### Seek latency

Medians and spread across three interleaved rounds of 15 seeks per precision and fixture (`scripts/bench.py seek`):

| Fixture | Precision | Metal median ms | Vulkan median ms | Metal p90 ms | Vulkan p90 ms | Metal max ms | Vulkan max ms |
|---|---|---:|---:|---:|---:|---:|---:|
| h264-gop10 | exact | 242.7 ± 23.7 | 243.6 ± 34.3 | 321.5 | 304.0 | 341.5 | 355.3 |
| h264-gop10 | keyframes | 200.5 ± 5.2 | 193.3 ± 14.1 | 235.1 | 236.6 | 245.3 | 240.7 |
| vp9-opus | exact | 275.9 ± 20.4 | 263.4 ± 3.6 | 321.7 | 314.9 | 358.0 | 348.7 |
| vp9-opus | keyframes | 205.3 ± 11.9 | 202.4 ± 13.3 | 227.6 | 237.5 | 235.3 | 241.0 |

Seek-to-playing latency is at parity across backends (h264 exact medians differ by under 1 ms; all other comparisons are within the run-to-run spread).

## Linux

Medians of 7 runs with the spread (max − min). `scripts/measure-linux.sh`; cold starts follow `sync` because the page cache is not dropped without root.

| Label | Date | Revision | Stripped B | NEEDED | Cold ms | Warm ms | First frame ms | Idle MB | 1080p MB | 1080p CPU s | Seek ms | Exit ms | Protocols |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| baseline | 2026-11-01 | 2681555-dirty | 6,643,680 | 18 | 62.3 ± 60.95 | 62.5 ± 6.16 | 187.43 ± 45.29 | 39.6 | 156.33 | 0.57 | 1.65 ± 35.14 | 11.42 ± 1.37 | 1 |
| final (host busy: timings are not a gate) | 2026-11-01 | 646198c | 26,355,208 | 6 | 5.14 ± 1.53 | 4.3 ± 1.53 | 105.41 ± 48.74 | 15.7 | 128.94 | 0.36 | 1.07 ± 30.4 | 2.6 ± 1.67 | 1 |
| final | 2026-11-04 | 6eb7184 | 23,820,624 | 7 | 13.56 ± 6.48 | 9.03 ± 1.74 | 63.32 ± 3.55 | 9.5 | 214.11 | 3.01 | 36.63 ± 6.88 | 13.77 ± 10.13 | 1 |
| shared-runtime | 2026-11-07 | cfe42f9-dirty | 9,566,424 | 12 | 1.41 [1.31, 1.98] | 1.34 [1.31, 1.48] | 24.92 [24.33, 26.12] | 8.2 | 67.1 | 0.14 | 30.43 [30.4, 30.45] | 15.36 [15.32, 15.38] | 1 |

The `shared-runtime` row is the first build that links the shared FFmpeg runtime (`ffmpeg-build` `runtime`, local archive at producer commit `319d819`) instead of the static SDK; the tree differed from the revision only in the local pin digest. The stripped executable is 9,566,424 B, against 20,832,216 B for the static-SDK build of 2026-11-04, because FFmpeg, dav1d, and zlib left it. `NEEDED` adds the four runtime SONAMEs and the system `libz.so.1` for screenshot PNG compression, which the SDK's static zlib used to satisfy. The runtime closure Player loads is 14,188,440 B (libavcodec 9,676,512, libswscale 2,222,128, libavformat 1,226,800, libavutil 1,063,000); the whole runtime `lib/` is 14,747,472 B and is shared with `ffmpeg` and `ffprobe`. The closure is reported, not gated.

Container timings are not a gate.

## Rust-native campaign baseline (RUST-0)

Reference frozen at `4d6fb301528f97c1c6d21fcc93d1503d2a360c18` (the commit the reference was built from); the Deckard tree is pinned by `vendor/ffmpeg/PIN` (FFmpeg 9.1 on Deckard `31a051237911982f3ae045b5d26941ce8b323791`, dav1d `12da134eb39c7889724a90286e8383312cc62d0e` patched). Oracle for differential checks is `scripts/build-ffmpeg-vendored.sh` output built separately from any candidate tree, plus the existing corpus gates in `tests/run.sh`.

Native closure at the reference, from the built artifacts:

- macOS `Player.app` Frameworks and Linux tarball `lib/`: `libavformat.63`, `libavcodec.63` (dav1d and zlib static inside), `libavutil.61`, `libswscale.10` (Linux also `libva`, `libva-drm`, `libdrm`), plus libplacebo/Vulkan/MoltenVK/shaderc on macOS. Player links the first three; `libswscale` linkage was retired in RUST-3 after `to_rgb24` moved to Rust.
- Native callsites: demux/probe/seek and packet ownership in `crates/player-media/src/session.rs`; video decode and hardware device creation in `crates/player-media/src/video.rs`; frame geometry/color reads there too. Audio decode is Symphonia (`crates/player-audio`), subtitles are Rust SubRip parsing. Screenshot PNG used zlib `compress2` until RUST-3 replaced it with flate2's Rust backend.

Qualification at the reference: FFmpeg checkasm passes 3,475 tests on aarch64 macOS and 8,348 tests on x86-64 Linux musl with NASM assembly enabled (container build, 2026-12-14). The Linux build requires NASM (`nasm=3.01-r0` in the pinned container); without it the build fails instead of silently dropping to C. A/A bench noise floor for `scripts/bench.py workloads` is recorded with each slice that needs a paired comparison.

Forge (RUST-F) is blocked on a backend match: Play pins `nightly-2026-11-09`, and the available prebuilt Forge backends target other rustc driver hashes (`forge doctor` fails the plugin check). Retry when a Forge release ships a backend for the pinned nightly, or when Play's toolchain pin moves to a Forge-supported nightly.

RUST-2a pilot (2026-12-15): `MediaSession` demuxes WAV, FLAC, MP3, and Ogg through the vendored Symphonia readers when the probe identifies those formats with only audio tracks; everything else still uses libavformat. Cover visuals become synthetic attached video streams, preserving the existing cover-art flow. Differential tests against the FFmpeg session on `audio-wav.wav`, `audio-flac.flac`, `audio-mp3.mp3`, `audio-ogg.ogg`, and `audio-cover.flac` show identical codec name, sample rate, channels, and concatenated packet payload bytes; a 1-second WAV seek lands within one packet of the FFmpeg landing. The `extended` crate (0.2.0, MIT) is vendored under `vendor/extended` because the fleet registry does not carry it and `symphonia-format-riff` needs it.

RUST-6 candidate evaluation (2026-12-15): `oxideav-vp9` 0.0.16 qualified and integrated for software VP9 (see its commit). `oxideav-mpeg4video` at `a45209db` was spiked against `mpeg4.avi` (Simple Profile, 320x240, 49 frames) and not promoted. Findings: the decoder is complete (I/P/B, qpel, interlaced in its own corpus) and bit-exact against the ideal Annex A IDCT oracle, but against FFmpeg's integer-IDCT decoder every frame differs by at most 2 LSB on roughly 5,000 samples (the documented spec-vs-ecosystem IDCT rounding divergence, so a tolerance-based differential would be needed), and under whole-stream feeding it emits 47 frames before `flush()` plus 1 after, with the third display frame absent from the output sequence (state.drain/reorder handling around the first B-VOPs is the suspected area; per-packet feeding with `decode_with_pts` was not yet tried). Retry condition: qualify per-packet feeding (demuxer packets + pts + flush at EOF) and either bit-exactness or an explicitly justified tolerance against the pinned FFmpeg reference, then integrate like VP9. Reproduction: extract the video elementary stream from `mpeg4.avi` chunks, feed `Mpeg4VideoDecoder::decode` + `flush()`, compare per-frame against FFmpeg rawvideo; frame 3 onward aligns but frame 2 is missing and all frames carry the ±2 IDCT delta.

RUST-5 Linux evaluation (2026-12-15): `chromeos/cros-codecs` (github.com/chromeos/cros-codecs, BSD-3-Clause, actively maintained) is the VA-API candidate: VAAPI decode for H.264, H.265, VP8, VP9 and AV1 behind a small safe API, built on cros-libva. It was not integrated because qualification needs a VA-API render node (`/dev/dri/renderD*`); neither this macOS host nor the pinned Linux container provides one, and the roadmap requires hardware qualification on real devices before a backend replaces the libavcodec VA-API path. Retry condition: on a Linux host with Intel/AMD VA-API, spike `ccdec` against the fixture corpus, then integrate behind the owned frame/surface boundary (VA surface import into the renderer is the main unknown) with the same differential gate as the macOS VideoToolbox verticals. Until then Linux hardware decode stays on libavcodec VA-API, which blocks the libavcodec-removal half of RUST-8 on Linux.

RUST-6 MPEG4 retry (2026-12-15): per-packet feeding (`decode_with_pts` per AVI video chunk, then `flush()`) reproduces the same result as whole-stream feeding: 48 of 49 frames, with the frame carrying presentation index 1 (the first B-VOP in decode order) absent and every other frame aligned at +1 display offset with the same at-most-2-LSB IDCT delta. Flushing recovers the tail frame only. The candidate therefore still does not qualify against the pinned FFmpeg oracle (frame-count divergence is not a rounding tolerance), and libavcodec remains the production MPEG-4 Part 2 decoder. Reproduction: feed the AVI video chunks to `Mpeg4VideoDecoder::decode_with_pts` in file order with increasing pts, call `flush()`, and compare the emitted sequence against FFmpeg rawvideo; emitted pts are 0, 2, 3, ... with 1 missing.

RUST-8 remaining-work inventory (2026-12-15): after RUST-1..RUST-7 and the macOS half of RUST-5, the only crates still referencing libavformat/libavcodec/libavutil are in `crates/player-media` (`session.rs` demux fallback, `video.rs` libavcodec backend, `sys.rs` FFI). `player-audio` and `player-engine` are clean. Blockers to deleting the vendored FFmpeg runtime, in dependency order: (1) Linux VA-API hardware decode still goes through libavcodec (cros-codecs needs a render node to qualify, see above); (2) MPEG-4 Part 2 software decode still goes through libavcodec (candidate drops the first B-VOP, see above); (3) MJPEG attached-picture/cover-art decode and the ffv1 unsupported-input path still use libavcodec (a Rust JPEG decoder and an explicit unsupported-codec error are needed); (4) VideoToolbox requests for codecs/profiles outside the direct H.264/HEVC verticals (AV1 hardware on newer Apple silicon, HEVC profiles other than Main/Main10, 12-bit) still fall back to libavcodec; (5) demux still falls back to libavformat when a pilot rejects a file (known example: the fork Matroska reader rejects `chapters.mkv`), so pilot-or-error needs per-container rejection audits first. Items 1-2 are blocked on hardware/candidate bugs outside this environment; items 3-5 are ordinary follow-up slices.

RUST-8 inventory update (2026-12-15): item 3 is done for MJPEG (`34083b2`, oxideav-mjpeg byte-identical planes vs libavcodec on `audio-cover-jpeg.mp3`) and PNG (`188d742`, oxideav-png+compcol, byte-identical rgb24 vs libavcodec on `audio-cover.flac`); the ffv1 unsupported-input error remains. Item 5's known example is fixed (`58aaec7`, fork Matroska reader defaults missing Edition/Chapter UIDs); the per-container pilot-or-error audit remains. Item 4 is narrowed: direct VideoToolbox selection now attempts every HEVC profile (ten-bit pixel format first except profile 1) and H.264 profiles 110/244 (ten-bit first), falling back to the existing libavcodec path when session creation fails; AV1 hardware is still not attempted. The same change fixes 10-bit software transfer: VideoToolbox `x420` samples are high-aligned (value << 6), and `vt_transfer_to_software` now shifts right 6 into low-aligned YUV420P10LE (previously latent for HEVC Main10). Probe evidence, assets generated locally and not committed as fixtures: libx265 Main10 and libx264 High10 samples decode through direct VideoToolbox with correct frame counts and dimensions, and transferred planes match libavcodec YUV420P10LE exactly (max delta 0 after alignment) on all 96 probed frames. Remaining blockers: (1) VA-API, (2) MPEG4, VT AV1 and unqualified 12-bit RExt, ffv1 error path, pilot-or-error audit.

RUST-6b resolution (2026-12-15): the recorded MPEG4 first-B-VOP drop was an oracle artifact — the FFmpeg rawvideo reference contained 49 frames for a 48-VOP stream (frame 2 byte-identical to frame 1, a CFR vsync duplicate; the fixture encoder emits no B-VOPs by default). Against a passthrough (`-fps_mode passthrough`) 48-frame reference, `oxideav-mpeg4video` 0.1.12 emits all 48 frames in display order under both whole-stream and per-packet feeding, and a locally generated B-VOP-bearing asset (31 B / 12 P / 5 I) also decodes 48/48 in order. Pixel fidelity: spec mode worst delta 2 LSB with 264,570 differing samples on the fixture; ecosystem mode (ToEven IDCT half-rounding, FromStream transform) worst delta 2 LSB with 71,155 differing samples; forced variant-RC is worse (delta 3) and was rejected. Integrated with ecosystem options under an explicitly justified tolerance: MPEG-4 Part 2 Annex A bounds IDCT accuracy rather than requiring one rounding, and the pinned FFmpeg integer IDCT deviates from the exact transform by the same 1-2 LSB. `mpeg4_matches_libavcodec_within_idct_tolerance_on_mpeg4_fixture` gates frame count, pts, and the <=2 LSB bound through the real demux path. Blocker (2) is cleared; remaining RUST-8 blockers are VA-API, VT AV1/unqualified 12-bit, the ffv1 unsupported-input path, and the pilot-or-error audit.

Pilot-or-error audit (2026-12-15): every corpus fixture now opens through a Rust pilot (Symphonia or OxideAV AVI) with stream-list and packet-payload parity against libavformat, gated by `pilots_accept_every_corpus_fixture` (attached-picture streams compare via `attachments()` bytes; non-SubRip subtitle payloads are excluded because those tracks are listed but never decoded, and the fork emits a trailing empty tx3g sample that libavformat drops). Closing the three fallbacks took: ALAC in the pilot audio codec-name map (downstream decoding already supported it), `mov_text`/`webvtt` subtitle naming, relaxing the pilot track gate to any track with codec parameters (unsupported codecs now error explicitly at decoder open instead of falling through to the libavformat demuxer; tracks the fork reader cannot name at all, such as ffv1, still reach libavformat today and move to an open-time error with the RUST-8 deletion), and a fork fix mapping Matroska `D_WEBVTT`/`D_WEBVTT/SUBTITLES` to the WebVTT subtitle codec. Remaining RUST-8 blockers: VA-API render node, VT AV1/unqualified 12-bit, and the deletion itself.

Pilot-or-error production switch (2026-12-15): `MediaSession::open` no longer falls through to libavformat when both pilots reject a file; it returns an explicit unsupported-container error (missing/unreadable files still return the open error). The libavformat demux path remains only behind the test-only `open_inner(false)` oracle switch until the RUST-8 lavcodec deletion replaces differential oracles. Corpus 109/109, audio 15/15, seek 38/38, failures 8/8 after the switch.

RUST-8 macOS production cutover (2026-12-15): on macOS the production binary now links no FFmpeg libraries at all — demux is pilot-only, decoding is Rust backends plus direct VideoToolbox, and libavformat/libavcodec survive only behind the `test-oracle` Cargo feature (enabled for tests via a dev-dependency self-reference) that powers the differential-test reference paths. Linux production keeps libavcodec for VA-API (explicitly temporary; cros-codecs remains the replacement candidate, still blocked on a render node), so the lavc backend is compiled under `test-oracle` OR `target_os = "linux"`. Direct-VT creation failure now falls back to the OxideAV software backends instead of the libavcodec VT device, and attached-picture streams decode through the Rust backends (qualified by `attached_pic_matches_libavcodec_via_rust_backends`). `scripts/bundle.py` no longer requires the FFmpeg closure on macOS, and the release gate now asserts zero bundled/linked `libav*`/`libsw*` libraries: extracted `Player.app` Frameworks are libplacebo/libshaderc/libvulkan/MoltenVK only, release gate 21/21. Decoder reset hardening landed with this slice: `VideoSession::reset` returns `Result` and poisons the decoder (cleared state, null-context guards) instead of silently keeping stale state after a failed recreation; HEVC timestamp assignment now consumes exactly one pending timestamp per output frame (duplicate-timestamp adversarial test `hevc_output_is_complete_for_duplicate_and_missing_timestamps`); the build gate's hardcoded version expectation now derives from `crates/player-app/Cargo.toml`. Remaining RUST-8 work is Linux-only: VA-API replacement/deletion, `vendor/ffmpeg` removal, and packaging adapters for the Linux tarball.

RUST-F first qualification (2026-12-15, macOS aarch64): Forge 0.2.0.nightly20261109 installed from the pinned fleet release archive (`release-aaf861b4359779e39baf840737882b4073bbb10c`, aarch64-apple-darwin asset SHA-256 `45eaaec46cd0d2e335910b10eb6ca0c5dcae7b68f683a3bde83c80756aec82ca`, verified on download) via `forge setup --backend`; `forge doctor` passes (only warning: `~/.forge/bin` not on PATH, deliberately not added to the shell profile). The backend's rustc is 1.102.0-nightly 5b7b37aef, matching Play's `nightly-2026-11-09` pin. With `--no-llvm-fallback`: locked dev workspace build passes (21.6 s cold, 107 units; no-op rebuild 0.07 s), locked release build passes (28.8 s, 148 units), `forge test -p player-media -p player-engine` passes (45 + 103 tests), and the Forge-built `player` binary runs (`--version` prints mpv-compatible 0.43.3; release binary 9,578,648 bytes). Extracted-artifact qualification followed the same day: `scripts/release.sh` run with a `cargo` shim delegating to Forge and `FORGE_NO_LLVM_FALLBACK=1` built `dist/Player.app` under the Forge backend; the release gate passes 21/21 on the extracted app and a headless playback smoke (`--vo=null --ao=null` on `h264.mp4`) exits 0. Not yet qualified: Linux musl target under Forge (blocked in this environment before Forge starts: the pinned container image no longer builds — the base image's `wget` panics in graviola CPU-feature detection under linux/amd64 emulation on Apple Silicon, so HTTPS fetches fail in the `graphics-headers` stage; the fleet mirror itself answers HTTP 200 from host and container probes, so this is an emulation/toolchain interaction, not a mirror outage), and runtime performance comparison. Second-worktree timing comparison (2026-12-15, fresh worktrees at HEAD with `.work/deps` symlinked): Forge dev build 14.7 s (21 units cloned from store skipping 19.5 s of rustc, workspace crates recompiled for the new path) vs cold Cargo dev build 351 s — about 24x, driven by store reuse of registry crates. No-op rebuilds: Forge 0.07 s. Runtime comparison (2026-12-15, macOS): dist-profile binaries — Forge 9,490,816 bytes vs LLVM/Cargo 8,709,440 bytes (Forge +8.4%); median wall time of 5 headless decode-and-play runs per binary on `h264.mp4`, `hevc.mkv`, and `av1.webm` (null vo/ao) is identical within noise (3.077 s vs 3.077 s, 3.054 s vs 3.054 s, 2.060 s vs 2.063 s), and `--speed=32` did not change pacing, so this proxy measures realtime pacing rather than decode saturation at these fixture sizes and cannot discriminate codegen quality. Treat runtime parity as unproven beyond this proxy; a discriminating measurement needs longer/higher-resolution workloads or the interactive `scripts/bench.py` harness under a display.

Unpaced decode throughput baseline (2026-12-15, M-series Mac, release profile, median of 3 runs, demux+decode with no pacing, frames discarded): the ignored `decode_throughput_bench` test in `crates/player-media/src/video.rs` measures the Rust backend and the libavcodec oracle in the same binary (`BENCH_PATH`/`BENCH_RUNS` env overrides; `BENCH_REQUIRE=1` fails on a missing fixture instead of skipping). Runs interleave rust/lavc rounds and assert both sides decode the same frame count. Fixtures live in `.work/fixtures/bench/`, are (re)generated by `scripts/bench.py decode-fixtures` (recipes in `FIXTURE_RECIPES`; regeneration with a different FFmpeg build changes the bytes, so re-record the hashes and re-baseline when that happens). Pinned instances behind the table below (generated with system FFmpeg 9.0.2; `scripts/bench.py decode-fixtures` prints these hashes):

| Fixture | Stream | Frames | SHA-256 |
| --- | --- | --- | --- |
| `video-1080p.mp4` | h264 High 1920x1080 24 fps 30 s | 720 | `6c6f242910b2b8f2d70d73bd8bbb9e3bb1a223e412966dd52c937c7e2642d91b` |
| `video-4k.mp4` | h264 Constrained Baseline 3840x2160 24 fps 30 s | 720 | `ad2711e5cccee3aabdc4053701eaf264195063732e76c74e147d7fa8883cac94` |
| `hevc-1080p.mkv` | hevc Main 1920x1080 24 fps 30 s (libx265) | 720 | `f76178008ef7caabb986af3bc1b647214e4c04fa6804e9258e7611025325a331` |
| `hevc-main10-4k.mkv` | hevc Main 10 3840x2160 24 fps 10 s (libx265) | 240 | `e0faff23b6ed96a34a537afb6974f37d09c29fd26cbb4ea0e2cf9125b7d85554` |
| `vp9-1080p.webm` | vp9 Profile 0 1920x1080 24 fps 30 s | 720 | `26a35b8a465d90e90a63c49601461101801efe4a1c7e7eb599d8a260422270b0` |
| `av1-1080p.mkv` | av1 Main 1920x1080 24 fps 30 s (libsvtav1) | 720 | `bc9d4aab599a712d5319d7d8fb1cfe840a890d5b30ae0175f90f7156bde9cd2a` |

| Workload | Rust fps | libavcodec fps | Ratio |
| --- | --- | --- | --- |
| h264 1080p | 298 | 1557 | 5.2x slower |
| h264 4K | 83 | 807 | 9.8x slower |
| hevc 1080p | 312 | 1671 | 5.4x slower |
| hevc-main10 4K | 84 | 294 | 3.5x slower |
| vp9 1080p | 106 | 781 | 7.4x slower |
| av1 1080p | 705 | 848 | 1.2x slower |

Every Rust backend still clears realtime at these sizes (worst case 83 fps at 4K), but headroom over lavc is thin outside AV1 (rav1d). Adapter-side costs worth profiling before touching vendored decoders: HEVC/H264 sample copies into owned buffers, VP9 plane handling, and scalar conversion paths. Re-run after the VideoSession enum refactor to confirm no regression. Forge stays a parallel lane; Cargo/LLVM remains the default build. Cold plain-Cargo comparison on this host from repo records: `make test` 202 s warm (different scope: full gates, not just build).

Post-baseline adapter optimization (2026-12-15, same bench, interleaved runs): `hevc_frame` packed samples with a per-sample push loop; bulk slice writes (8-bit narrowing) and byte copies (10-bit rows) took HEVC 1080p from 280 to 362 fps (+29%) and HEVC Main10 4K from 74 to 93 fps (+25%). H.264/VP9 packers were already row-bulk (VP9 8-bit collect, H.264 row memcpy); profiles (`sample`) put remaining time in the vendored kernels themselves: H.264 `mc::gather`/residual-write/CABAC/deblock, HEVC motion field/residual/inter-prediction, VP9 token reading with the main thread mostly waiting on workers.

Vendored kernel slice (2026-12-15): oxideav-h264's sample widening (`mc::gather`/`copy_short` u8→i32 copies) gained a NEON implementation on aarch64 behind `Sample::widen_into`, scalar elsewhere. H.264 1080p 298 to 315 fps (+6%), 4K 84 to 86 fps (+2%), lavc control flat; 1200 vendored tests and all differentials pass. Remaining kernel hotspots from the profiles, in order: H.264 inverse transform + residual add (scalar 4x4/8x8 IDCT with scaling lists), HEVC `MotionField::cell_at` call volume and TLS `InterpScratch` access in inter-prediction, VP9 serial token reading (`read_tokens`) with workers idle at frame barriers. None has a contained scalar pathology like the adapter loops had; each needs its own measured slice (SIMD kernels or call-graph restructuring), guarded by the same bench plus differentials.

Autovectorization check (2026-12-15): disassembly of the release bench binary shows LLVM already emits NEON for the line-parallel deblock filters (`filter_lines_luma`: add/sub.4s, smax/min.4s, cmgt.4s) and for the H.264 IDCT path (`scale_4x4` and `inverse_core_4x4_sparse`: mul.4s, sshl.4s), so hand-written intrinsics there would chase small deltas. The remaining throughput gap to Deckard is hand-tuned-assembly-level kernel efficiency plus threading structure (serial CABAC/token parsing per slice/tile), not missing vectorization. HEVC `cell_at` unchecked indexing measured within host drift and kept; the TLS scratch closures in inter-prediction are the interpolation arithmetic itself, not access overhead.

H.264 CABAC refill slice (2026-12-15): a fresh `sample` profile of the Rust H.264 bench shows the serial parse thread dominated by CABAC residual syntax (`decode_significant_coeff_flag` and friends) while frame-thread pixel workers wait on condvars, and `BitReader::u` fell back to a bit-by-bit loop for reads over 25 bits — the CABAC lookahead refill requests 32 bits every ~20 bins. The 5-byte window path now covers all widths up to 32. Interleaved bench: H.264 1080p 316 to 323 fps, 4K 86 to 90 fps, lavc flat (1555 / 781). 1200 vendored tests and Play differentials pass. The per-bin engine cost (64-bit scaled compare, context indexing) remains; closing the rest of the CABAC gap needs an engine-level rewrite, not loop patches. Two follow-up checks: raising the lookahead refill threshold (`MIN_LOOKAHEAD` 8 to 24) measured flat (320 vs 323 fps) and was reverted — refill frequency is not the cost; and the decoder thread cap (8) already matches this host's 8 cores, so thread count is not a lever here.

CABAC engine rewrite experiment (2026-12-15, reverted): the oxideav-h264 engine was rewritten to a 32-bit fixed-scale offset design (`offset32 = codIOffset << 16 | lookahead`, FFmpeg-style) to remove per-bin 64-bit variable shifts. All 1200 vendored tests pinning exact engine state passed unchanged, as did differentials, corpus and seek. Measured interleaved: 1080p 308–314 fps vs the 323 fps baseline (the 16-bit lookahead refills far more often than the old 32-bit-at-a-time window), 4K 93 fps vs 90 — both deltas tracked lavc control drift, net neutral. Reverted; the per-bin cost is not the engine arithmetic but the syntax loop around it (per-coefficient context derivation and helper calls in `parse_residual_block_cabac`). Follow-up slice (kept): the residual loop now hoists each block's ctxIdxOffset + blockCatOffset bases (`sig_flag_ctx_base` / `last_flag_ctx_base` / `abs_level_ctx_base`) out of the per-coefficient helpers — 1080p 323 to 330 fps (+2%), 4K neutral, lavc flat; 1200 vendored tests, differentials, corpus 109/109 and seek 38/38 pass. A second `sample` profile after these slices shows the remaining H.264 leaves spread across real work — `ft_inter_mb`/`inter_residual_write` (MC + inverse transform + add), deblock rows, `mc::gather`, and MB-header parsing in `parse_macroblock_dp` — with no further contained scalar pathology; HEVC residual contexts are typed per-element banks, so the hoist does not transfer there.

HEVC crop-copy slice (2026-12-15): a fresh `sample` profile put `Picture::cropped`'s `cut` closure at the top of the HEVC leaves — x265 pads 1080 to a coded 1088 rows, so `output_picture()` copied ~6 MB of planes per frame to drop the trailing rows. `cropped()` now shares the `Arc` planes for full-width origin crops (prefix rows, lowered heights): HEVC 1080p 372→380 fps, Main10 4K flat (2160 needs no crop), lavc flat; 893 vendored tests, differentials, corpus and seek pass.

H.264 fused pipeline redesign (2026-12-15, `f986307`): the frame-threaded H.264 pipeline no longer materializes each slice's `SliceData` and re-walks it in a decoding-order motion pass plus a row-order sample stage. Picture jobs carry the raw slice bitstreams and snapshotted reference state; one fused per-macroblock walk parses, derives motion, reconstructs, and publishes row bands, so parsed macroblocks die in cache and the motion pass, prechecks, slice plans, and parse-ahead queue are deleted (net -628 lines). Byte-exact everywhere: vendored 1200/1200, libavcodec differential, video suite 30/30, conformance sweep including h264-bpyramid and h264-high10. Measured with `/usr/bin/time` on identical rust-only bench invocations (4 x 720-frame passes), baseline in a worktree at the parent commit: 1080p 23.1 to 18.8 ms CPU/frame (-19%), peak RSS 363 to 292 MB (-20%), wall 8.9 to 9.1 s per measurement (about 327 to 315 fps); 4K 82.1 to 66.3 ms CPU/frame (-19%), peak RSS 1948 to 487 MB (-75%), wall 31.6 to 25.9 s (+22%). Worker sampling after the redesign: row-band dependency waits dominate stalls (14-28% per worker at 4K) while entropy parsing (CAVLC residual syntax on the Constrained Baseline 4K fixture) is the CPU majority at 27%+ of leaf samples; the flat 1080p wall rate despite lower CPU is pipeline slack, not regression. The remaining throughput gap to lavc is now kernel-level entropy/transform efficiency plus row-band pipeline overlap, not pass structure.

H.264 CAVLC VLC table-drive (2026-12-15, `d4f40c6`): `decode_vlc` read one bit at a time and linearly scanned every table row at each length (up to 62 rows per bit for coeff_token), so residual-syntax parsing dominated the CAVLC decode profile. Each spec table now builds a once-per-process lookup indexed by the next ten stream bits, with longer codewords and malformed input falling back to the bit-by-bit scan with identical bit consumption and errors. Measured against the fused-pipeline build (4 x 720-frame passes): h264 4K (Constrained Baseline, CAVLC) 66.3 to 55.6 ms CPU/frame (-16%), wall 25.9 to 24.5 s; h264 1080p (High, CABAC) flat as expected. Vendored 1200/1200, differentials, video suite and conformance sweep pass.

H.264 CAVLC residual stack arrays (2026-12-15, `15c31f6`): `parse_residual_block_cavlc` made three heap allocations per residual block (the returned coeff_level vector plus levelVal/runVal scratch), and every caller then copied the vector into fixed `[i32; 16]` storage anyway. Levels and scratch are fixed stack arrays now. Measured on the 4K CAVLC fixture (busy host: paired ratio), pre/post binaries interleaved 4 rounds x 4 passes: post/pre user-time ratios 1.03 / 0.97 / 0.95 / 0.96 per round (median pair about -4%); no regression beyond spread. Note the earlier ResidualStore lesson no longer applies in the fused architecture: fixed-capacity inline residual storage ballooned `Macroblock` only while `SliceData` retained arrays of them per in-flight picture; the fused walk consumes each macroblock as it parses, so per-MB inline storage is now a live option for the remaining Vec fields.

H.264 exp-golomb / level-prefix lookahead (2026-12-15, `29b6457`): `read_codenum` (every ue/se element) and CAVLC `read_level_prefix` scanned for the terminating 1 bit one bit at a time; both now peel the leading-zero run out of one lookahead window with bit-exact fallback for degenerate input. Measurement lesson first: the frame-threaded bench on a loaded host could not resolve the effect at all — paired user-time ratios scattered 0.984-1.068 because the threaded pipeline's user time inflates with host load (synchronization convoys charge CPU), so user time there is NOT load-independent. The decisive isolation was single-threaded decode (`set_threads(1)`, user time then is load-independent): three interleaved serial pairs on the 4K CAVLC fixture, pre 151.15/150.88/150.81 vs post 146.49/146.32/146.18 user seconds — a 3.0% serial CPU reduction reproducible within 0.2%. Small because most exp-golomb values and level prefixes are short in practice; the same absolute reduction applies inside the threaded jobs. Entropy-parse remainder after the LUT + lookahead slices is the per-coefficient loop structure itself, not bit scanning.

VP9 threading fix (2026-12-15): the adapter constructed `oxideav_vp9::Vp9SequenceDecoder` directly and never called `set_execution_context`, so VP9 decoded fully serially (`push_frame` submits with `max_in_flight = 0`, pool `None`) — the earlier profile's "workers idle" reading was this, not job granularity. Wiring `ExecutionContext::with_threads(thread_count())` at construction and reset (`vp9_decoder()` helper) took VP9 1080p from 106 to 334 fps interleaved (lavc flat at 779); peak RSS 83→119 MB vs lavc 53 MB. Cross-frame pipelining (`submit` with `max_in_flight > 0`) is not exposed on the sequence decoder's public API, so entropy/reconstruction overlap across frames remains unavailable to the adapter. Follow-up (2026-12-15): the adapter now drives the registry `Vp9Decoder` (`send_packet`/`receive_frame`, `frames_in_flight` pipeline) instead of `push_frame`, packing core frames via `output_params` format/dimensions: 334→420 fps interleaved (lavc flat at 779), peak RSS 119→202 MB vs lavc 53 MB — the in-flight depth (up to 8 frames) buys the overlap. Differentials, corpus 109/109 and seek 38/38 pass.

VP9 and AV1 profile check (2026-12-15): `sample` profiles of the Rust-only benches (VP9 106 fps, AV1 700 fps baselines confirmed) show VP9 inter-prediction and loop-filter time inside kernels LLVM already NEON-vectorizes (292 widening multiply-adds vs 79 scalar multiplies in the `block_inter_predict_into` instantiation), and AV1 time inside rav1d itself (`decode_sb`, `decode_coefs`, NEON CDEF) with the adapter thin. No contained scalar pathology remains in either adapter or kernel loop structure; the gaps to Deckard (VP9 7.4x, AV1 1.2x) are threading/job structure and kernel maturity, i.e. project-scale work. RSS parity likewise needs frame-buffer recycling across the decoder/caller ownership boundary (vendored decoders allocate picture planes per frame and ownership moves out on output), not allocator tuning — `malloc_zone_pressure_relief` and mimalloc each bought only ~8% earlier. Adapter-side pooling was measured and reverted (2026-12-15): a process-wide `PooledPlane` pool behind `OwnedPlanes` (take at pack sites, return on frame drop, 256 MiB cap) left peak RSS essentially unchanged (H.264 1080p 366 vs 391 MB, 4K 1853 vs 1908 MB, HEVC 1080p 321 vs 311 MB) at flat fps, because the hot paths move vendored plane buffers rather than copying into adapter allocations — the churn (and libmalloc large-zone retention) is the vendored decoders' per-frame `Picture` plane allocation. Vendored-side recycling was also measured and reverted (2026-12-15): a free list inside oxideav-h264's `Samples` (take in `zeroed`, return on `Drop`, 512 MiB caps) moved peak RSS only 391→344 MB at 1080p and 1908→1871 MB at 4K; forcing copy-out conversion with pooled copy buffers returned RSS to baseline (389 / 1858 MB) at slightly lower fps (316 / 90). Three pool variants now measured flat in a row (adapter `PooledPlane`, vendored `Samples` free list, copy-out + pooled copies): peak RSS at 4K is live concurrent buffers across the frame-thread pipeline (DPB pictures, FT job/slot holdings, output queue), not alloc/free churn, so pooling cannot close it. What remains for RSS is reducing concurrent holdings themselves (DPB/FT slot lifetimes), a structural change to the vendored frame-thread design. A `heap` snapshot of the 4K Rust bench at steady state settles the composition: 326,741 live malloc nodes totaling 741 MB (avg 2267 B) at 1.5 GB footprint — per-macroblock parse allocations (`SliceData` residual `Vec`s held for every in-flight picture), not picture planes (dozens of 12 MB blocks would be ~50 nodes). Tightening the FT in-flight bound (`threads + 2` → 4) cut peak RSS to 234 MB / 1553 MB but fps fell 330→255 (−23%) and 90→75 (−17%): parse-ahead depth is load-bearing, so the bound was restored. The structural fix is fixed-capacity residual storage in vendored `Macroblock` (no per-MB `Vec` allocations), a multi-site refactor of the parse/reconstruct interface. A bounded intermediate was measured and reverted (2026-12-15): FT jobs own their `SliceData`, so `run_pixels` cleared each MB's residual vectors (`clear` + `shrink_to_fit`) right after pixel synthesis — deblocking reads only the grid, motion derivation runs before. Live heap falls during each job, but peak RSS was flat (367 vs 391 MB at 1080p, 1856 vs 1908 MB at 4K) at flat fps: freed blocks stay resident in libmalloc large zones and the peak is set by parse-ahead bursts, the same retention behavior behind the pool results above. Fewer live allocations alone does not move peak RSS on this allocator. Fixed-capacity storage was then implemented and reverted (2026-12-15): a `ResidualStore<T>` (16 entries inline, heap spill past that) behind all seven `Macroblock` residual fields passed all 1200 vendored tests and the differentials/corpus/seek gates, but ballooned `Macroblock` to ~5.5 KB (five block fields × 16 × 64 B), so `SliceData` arrays and per-MB zeroing/copying exploded: peak RSS 391→1277 MB at 1080p and 1908→3470 MB at 4K, fps 330→224 and 90→10. Inline capacity trades heap nodes for struct bloat at 32,400 MBs per 4K picture; the actual structural fix is interleaved decode (lavc's shape: coefficients consumed per MB during parse, never retained), which contradicts the vendored FT parse-ahead design and is a project-scale rewrite.

HEVC inter-prediction NEON slice (2026-12-15): `hpass`/`hpass_mid` (7/8-tap FIR) and `vpass` (u16/i32) in vendored oxideav-h265 gained aarch64 NEON implementations (128-bit lanes, scalar fallback when `shift < 0` or the row is short); these loops were scalar in the release binary. Interleaved bench: HEVC 1080p 366 to 372 fps (+2%, within host drift; lavc flat at 1687), HEVC Main10 4K 93 to 100 fps (+8%; lavc 287 to 300 same session). Peak RSS unchanged (309 MiB vs lavc 90 MiB on 1080p). 893 vendored tests, 51 player-media tests, corpus 109/109 and seek 38/38 pass. Kept: correct and non-negative, but the FIR passes are a minority of HEVC time; the remaining gap is CABAC entropy decode and inter-prediction structure, not these kernels.

Forge versus LLVM unpaced decode (2026-12-15, macOS, release profile, `forge build --no-llvm-fallback`, median of 3 interleaved runs; lavc control column stable within ~1% between the two binaries, so host drift does not explain the deltas; LLVM column is the post-optimization baseline above):

| Workload | LLVM rust fps | Forge rust fps | Forge delta |
| --- | --- | --- | --- |
| h264 1080p | 298 | 233 | -22% |
| h264 4K | 84 | 73 | -13% |
| hevc 1080p | 362 | 231 | -36% |
| hevc-main10 4K | 93 | 60 | -35% |
| vp9 1080p | 106 | 47 | -56% |
| av1 1080p (rav1d) | 707 | 687 | -3% |

Forge-generated Rust decode code is materially slower than LLVM on every scalar-Rust decoder (worst VP9), while rav1d (mostly assembly) is near parity. Treat this as a Forge backend quality gap to reduce against the bench fixtures, not a Play media regression; LLVM stays the default build and Forge stays a development-speed lane until the gap closes.

Memory parity baseline (2026-12-15, same bench binary run per side with `BENCH_RUST_ONLY=1` / `BENCH_LAVC_ONLY=1`, `/usr/bin/time -l` peak RSS of the whole test process, one decode pass): AV1 is at parity; the OxideAV decoders are not.

| Workload | Rust peak RSS | libavcodec peak RSS | Ratio |
| --- | --- | --- | --- |
| h264 1080p | 391 MB | 98 MB | 4.0x |
| h264 4K | 2024 MB | 257 MB | 7.9x |
| hevc 1080p | 311 MB | 89 MB | 3.5x |
| hevc-main10 4K | 1060 MB | 456 MB | 2.3x |
| vp9 1080p | 83 MB | 52 MB | 1.6x |
| av1 1080p | 92 MB | 89 MB | 1.0x |

Process baseline (binary + demuxer, same for both sides) is included in both numbers, so decoder-attributable deltas are somewhat larger than the ratios suggest at small sizes. Likely contributors to investigate in the vendored decoders: retained reference-picture copies and per-picture motion grids in the DPB, i32 working planes held per in-flight frame-threaded picture, and allocator retention from per-macroblock transient allocations across 8 worker threads (peak RSS overstates steady footprint when the allocator does not return arenas). No blind memory surgery: measure allocations first (e.g. per-picture retention counts in the DPB and thread-band copies), then reduce with the differential + bench guards held constant. Diagnostics (2026-12-15): forcing the adapter thread count to 1 takes H.264 4K peak RSS from 2024 MB to 1090 MB (still 4.2x lavc), and RSS plateaus within seconds (working set, not a leak). A `vmmap` snapshot mid-decode shows the gap is allocator retention, not live data: 863 MB sits in 123 freed "Malloc Large (empty)" regions (picture-plane-sized blocks freed and held by libmalloc), while live large allocations are ~119 MB — live heap is roughly at parity with lavc. Per-frame `malloc_zone_pressure_relief` in the bench loop and a mimalloc global-allocator swap each bought only ~8%, so neither is kept. The remaining lever is allocation-pattern change in the vendored decoders: lavc recycles AVFrame buffers through a pool, while the OxideAV paths allocate fresh picture planes per picture and copy them two to three times (picture_to_video_frame, adapter packing), churning multi-MB blocks across 8 threads. First slice taken (2026-12-15): the H.264/MJPEG adapters now move packed planes out of the decoded frame instead of copying them again — H.264 1080p 315 to 319 fps, 4K peak RSS 2024 to 1908 MB, differentials green. Buffer pooling inside the vendored decoders (and removing the picture_to_video_frame copy) is the next memory slice, guarded by the same bench RSS + differentials.

Conformance sweep (2026-12-15): `scripts/gen-conformance.sh` generates 8 streams (av1-main10, h264-high10, h264-bpyramid, hevc-422p10, hevc-444, mpeg4-bframes, vp9-profile1, vp9-profile2, 720p/1080p, 6 s) into `.work/conformance/`; the ignored `conformance_sweep` test compares Rust vs Deckard lavc per frame (counts, ticks, planes). All 8 pass byte-exact except mpeg4 (max delta 2, Annex A IDCT tolerance) — after fixing three defects the sweep exposed: Symphonia isomp4 ignored ctts/edit-list (packet pts were decode timestamps), the rav1d adapter rejected depth-10 AV1, and the MPEG-4 adapter stamped decode-call pts onto display-ordered frames. lavc's MPEG-4 AVI tick sequence carries a +1 offset after the first frame (and a final-frame flush quirk) that the sweep allowances document; planes are compared exactly regardless.
