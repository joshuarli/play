# Scope

Player opens local filesystem paths and local playlist files. It does not implement network protocols, remote playlists, capture, optical discs, or remote metadata.

## Input

- Ordinary paths, including relative and absolute paths, spaces, `:`, Unicode, symlinks, and mounted volumes.
- Local playlists in M3U, M3U8, and PLS form. The text is UTF-8, UTF-16 with a byte order mark, or Windows-1252, a line can end as on a classic Mac, and a backslash separates folders if that names a file. A network URL in a playlist is rejected while the local entries continue.
- External audio files and SubRip (`.srt`) subtitle files beside a local file. Subtitles are SubRip only, external or embedded. A subtitle file is read by its byte order mark (UTF-8 or UTF-16), or else as UTF-8, and lines that aren't as Windows-1252. One that can't be read is named on standard error, and the film plays without it.
- `file://` from drag-and-drop when it resolves to an existing local path. The CLI, `--playlist`, `loadlist`, IPC `loadfile`, playlist entries, and external files reject `file://`.

`player-core::input::classify_input` rejects every other `scheme://` URL and the protocol wrappers `data:`, `lavfi:`, `edl:`, `memory:`, `fd:`, `fdclose:`, `av:`, `avdevice:`, `mf:`, `null:`, `slice:`, `appending:`, `mpv:`, `ffmpeg:`, `lavf:`, `http:`, `https:`, `ftp:`, `sftp:`, `ssh:`, `rtsp:`, `rtmp:`, `hls:`, `dash:`, and `smb:` (`WRAPPERS` in `crates/player-core/src/input.rs`). A mounted network volume is an ordinary filesystem path; the player makes no network connection of its own. The network scheme set is `scripts/network-schemes.txt`; the manifest, measure, audit, and protocol-list gates read it.

A path keeps the bytes it came with, so a name that isn't UTF-8 plays. JSON is text: each part of such a name that isn't UTF-8 reads as U+FFFD there, and `loadfile` can't open the file by that text. `playlist-play-index` can.

A film starts with the first sound track and the first subtitles that it marks as default, or else with the first of each. `--sub-file` goes before that, and `--sid` before both. Subtitles that are turned off or hidden stay so for the next files.

The sound of each `--audio-file` is one more track, after those of the film, and every film starts with the first of them. It plays from the same time as the film. The length stays the film's, and playback ends when both have ended.

The songs of a playlist follow each other without a gap if both have only sound, of the same rate and channels, and play at normal speed. A song with another rate or other channels, and a film, open anew, with a short gap. What an MP3, AAC or Opus encoder added at the start and at the end of a song is not played if the file says how much it is.

A file plays when Play can read at least one of its sound or picture tracks. The tracks it can't read, such as a camera's time code or sound in AC-3, are left out: they are named on standard error and for four seconds on the screen, and are not in `track-list`. A file with no track to play ends with an error that names them all. The chapters of an MP4 come from its chapter track, or else from the list that Nero added to the format.

A film plays without its sound if no sound device takes it, and says so on standard error and for four seconds on the screen. If the device is pulled out, playback goes on with the next one that `--audio-device` allows, or without sound until there is one. Music ends with an error if there is none.

A file with a damaged part plays on after it: Play leaves out only what can't be read or decoded, with silence and the last picture in its place, and sound and picture stay in time. It says so once per file, on standard error or in the terminal player. A file in which nothing can be decoded ends with an error. An MP3 without a container has no times, so what follows the damage comes earlier by the length of what is gone. An MP3 or Ogg joined from several files, such as an internet radio recording, plays each part at its own rate and with its own channels. The tags are those of the first part. If the parts of an Ogg have the same serial number, which they shouldn't, only the last one's length may be shown. A WAV, FLAC or MP3 whose headers or tags state a wrong length plays as far as there is sound. A file that was cut short, such as a stopped download, plays as far as it goes if its tables are there, and then says so. A file that is still being copied or downloaded plays on as it grows, unless it is a WAV.

An MP4, MKV, WebM, Ogg or FLAC that doesn't state its length, such as a live recording, gets it from the end of the file. An MKV, WebM or Ogg whose first packet is more than a second after 0, such as a piece of a live stream, plays from there, and its times count from there. An MP3 without a length tag gets an estimate, which is right if its bitrate is constant. If a length can't be found, `duration` and `percent-pos` are unavailable, as in mpv, and a seek to a percentage fails.

The local-only gate creates a hostile temporary `HOME` with `mpv.conf`, `input.conf`, and a nonexistent script. Playback succeeds without loading them, and a positive control asserts that the config's `volume=42` did not take effect.

## Retained modules

- `player-media`: FFmpeg demuxing for the allowlisted local containers, video decode through FFmpeg, and the embedded album-art decode path.
- `player-audio`: Symphonia audio decode, channel mixing, resampling, the audio clock, and the CoreAudio and ALSA sinks.
- `player-engine`: the session scheduler, packet and frame queues, seek and pause state machine, frame pacing, subtitle tracks, and the engine worker.
- `player-overlay`: the overlay display list, rasterizer, and native text shaping (Core Text; rust-fontconfig, HarfBuzz, and FreeType).
- `player-backend`: the engine-facing backend and the subtitle, OSD, and OSC overlay layers.
- `player-output`: libplacebo renderer over Vulkan or Metal (macOS), swapchain, overlays, and frame download.
- `player-display`: Cocoa/Metal window bridge on macOS and Wayland window/input on Linux.
- `player-tui`: the terminal renderer and input surface.
- `player-app`: CLI, IPC, playlist, chapters, track switching, properties and events, command dispatch, the native OSC, GUI and TUI modes, Finder open, drag-and-drop, and screenshots.
- `player-gui`: a compatibility launcher over `player-app`.

There is no C playback loop or Meson player build.

## Removed

- The mpv C playback engine and libmpv.
- glibc Linux. The Linux build targets x86-64 musl only, and glibc is explicitly out of scope.
- Network and wrapper streams, including HTTP, HTTPS, FTP, SFTP, SSH, RTSP, RTMP, HLS, DASH, SMB, libavformat, AVDevice, Blu-ray, DVD, CDDA, DVB, EDL, memory, `fd`, `slice`, `appending`, `mpv`, `ffmpeg`, `lavf`, `hex`, `null`, and the image-file reader.
- Disc, external CUE, EDL, libarchive, image-file, `mpv`, null, and raw audio or video demuxers.
- The yt-dlp hook and the option tables for stream-lavf, raw demuxers, discs, and capture.
- Windows and Android audio outputs, video outputs, and window systems; GL and OpenGL; and all Linux audio outputs other than ALSA and window systems other than Wayland.
- Video outputs other than libplacebo, including image, X11, DRM, SDL, VA-API output, VDPAU, Direct3D, and MediaCodec. VA-API and VideoToolbox decoder support is retained in `player-media`; the scheduler forwards validated hardware requests and reports the negotiated decoder, with software fallback. The `--tui` frontend is not a video output: it renders audio metadata and cover art to the terminal and keeps `vo=null`. Unlike mpv, a file with audio whose only video streams are cover art (attached pictures, or PNG, BMP, TIFF, or WebP streams) plays as audio only and opens no window unless `--gui` is given or the app is bundled. From an interactive terminal, such a file as the first playlist entry starts the `--tui` frontend.
- Scripting: the Lua 5.2 interpreter, the `mp` script API, the bundled `defaults`, `assdraw`, `options`, `input`, and `osc` Lua modules, script threads and event queues, and the commands and properties that only scripts used (`script-message`, `script-message-to`, `script-binding`, `define-section`, `enable-section`, `disable-section`, `osd-overlay`, `expand-text`, `run`, `subprocess`, `screenshot-raw`, and `user-data/*`). A Rust OSC replaces the Lua one.
- JavaScript, VapourSynth, C plugins, Touch Bar, and Media Player integration.
- Encoding, stream recording, the lavfi filter graph, and the encoding option group. The shared FFmpeg runtime carries encoders and muxers for `ffmpeg`; Player calls none of them.
- FFmpeg audio fallback and SPDIF passthrough. Symphonia handles supported audio decoding; `player-media` opens FFmpeg decoders only for video streams.
- Playlist shuffle and loop commands and options. A-B loop remains.
- Clipboard support entirely: no clipboard property, command, backend, bridge, or binding. `${clipboard/text}` expansions no longer resolve.

## CLI

Run `player -h` or `player --help` for the complete option reference, defaults, and examples; running `player` with no arguments prints the same text. The help ends with the owned-tool footer once, and no other output carries it. Usage and startup errors print `player: MESSAGE` to stderr and exit 1 (not the design-cli code 2; existing callers depend on 1). A playlist entry that cannot be opened is reported and passed over; when playback then ends by itself, `player` exits 1. `--` ends option parsing. Unknown options are accepted and ignored for compatibility.

Supported: `player FILE...`, `player thumbnail [--width 144] [--height 88] -- FILE`, `player preview [--width 512] [--height 512] -- FILE`, `--tui`, `--gui`, `--gate` (GUI gate), `--fullscreen` and `--fs` (a window opens fullscreen unless `--fs=no` or `--geometry` is given), `--start`, `--playlist`, `--audio-file`, `--sub-file`, `--osc` and `--no-osc`, `--disable-art` (show no album art in the TUI or GUI), `--input-ipc-server`, `--audio-device` (Linux ALSA), `--geometry`, `--gpu-api=auto|vulkan|metal` (renderer backend; `auto` means `metal` on macOS and `vulkan` on Linux, `metal` is macOS-only, any other value fails startup; readable as `options/gpu-api`), `--frames`, `--term-playing-msg`, `--list-protocols`, `--version`, `--help`, and the playback, track, and OSD controls used by the OSC and local playback. `thumbnail` emits one bounded P6 PPM frame. `preview` emits concatenated P6 PPM frames silently at up to 15 frames per second for at most 15 seconds, ending on input EOF or a closed output pipe. Both commands accept one local regular file and never expand playlists or network references. Both dimensions are limited to 512 and each frame is limited to 262,144 pixels. The normal player continues to provide full playback with audio and a window. `--tui` is audio-first and keeps `vo=null`; it is not a terminal video output.

Removed: `--ytdl*`, `--hls-bitrate`, `--lavfi-complex`, `--stream-dump`, `--stretch-dvd-subs`, the encoding group (`--o`, `--of`, `--ovc`, `--oac`, their option tables, `--orawts`, and metadata flags), the Windows window and capture group, the scripting options (`--script`, `--scripts`, `--script-opts`, and `--load-scripts=yes` fail with an unsupported-option error), `--audio-spdif`, and `--ad-lavc-*`. `--http-header-fields` and the other network groups were removed with the network modules.

## Configuration

The player has no scripting and no key-binding files. It does not read `mpv.conf`, `input.conf`, or scripts from user directories. Defaults and bindings are compiled in. `PLAYER_OPTIONS` holds options, whitespace-separated, that apply before the command line, so command-line options win; anything that is not an `--option` is an error. `--input-conf` fails as removed.

The arrow keys, `9`, `0`, `[`, `]` and `.` repeat while they are held, at the rate that the compositor or macOS sets. On the seek bar and the volume, a notch of the wheel is one step, and so are 10 points of a touchpad. The pointer hides after a second without moving. The screen stays on while a film plays, if the compositor has the idle inhibit protocol, and not during a pause or for music.

## Remaining debt

- The playback scheduler does not yet request VideoToolbox or VA-API decode (`PLAY-20`).
