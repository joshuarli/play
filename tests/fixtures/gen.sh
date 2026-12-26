#!/bin/bash
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
ACTIVE_FIXTURES="$ROOT/.work/fixtures"
TRACKED_MANIFEST="$ROOT/tests/fixtures/manifest.json"
STAGING="$ROOT/tests/fixtures/staging.py"
FFMPEG=${FFMPEG:-ffmpeg}
FFPROBE=${FFPROBE:-ffprobe}

if ! version=$("$FFMPEG" -version | sed -n 1p); then
    printf 'error: cannot query fixture ffmpeg version: %s\n' "$FFMPEG" >&2
    exit 1
fi
case "$version" in
    "ffmpeg version 9.0.2"*) ;;
    *)
        printf 'error: fixtures need a full host ffmpeg 9.0.2 (test-only; the pinned runtime lacks the fixture encoders), found: %s\n' "$version" >&2
        exit 1
        ;;
esac

python3 "$ROOT/tests/fixtures/check-capabilities.py" "$FFMPEG" "$FFPROBE"

STAGE=$(python3 "$STAGING" create "$ROOT")
PUBLISHED=0
cleanup_stage() {
    local status=$?
    if ! python3 "$STAGING" cleanup "$ROOT" "$STAGE" "$PUBLISHED"; then
        printf 'warning: fixture staging cleanup failed; inspect %s\n' "$STAGE" >&2
    fi
    return "$status"
}
trap cleanup_stage EXIT
FIXTURES="$STAGE/fixtures"
TMP="$STAGE/tmp"
MANIFEST="$FIXTURES/manifest.json"

ff() {
    local output="${!#}"
    local args=("${@:1:$(($# - 1))}")
    "$FFMPEG" -hide_banner -loglevel error -y -bitexact \
        "${args[@]}" -fflags +bitexact "$output"
}

video3=(-f lavfi -i "testsrc2=size=320x240:rate=24:duration=3")
video2=(-f lavfi -i "testsrc2=size=320x240:rate=24:duration=2")
audio3=(-f lavfi -i "sine=frequency=440:sample_rate=48000:duration=3")
audio2=(-f lavfi -i "sine=frequency=440:sample_rate=48000:duration=2")

ff "${video3[@]}" "${audio3[@]}" -map 0:v -map 1:a \
    -c:v libx264 -preset ultrafast -crf 28 -pix_fmt yuv420p \
    -x264-params keyint=24:min-keyint=24:scenecut=0 \
    -c:a aac -b:a 64k -ac 2 -shortest -movflags +faststart \
    "$FIXTURES/h264.mp4"

# The sound ends after one of the three seconds: once with a sample table, once in fragments.
ff "${video3[@]}" -f lavfi -i "sine=frequency=440:sample_rate=48000:duration=1" \
    -map 0:v -map 1:a -c:v libx264 -preset ultrafast -crf 28 -pix_fmt yuv420p \
    -x264-params keyint=24:min-keyint=24:scenecut=0 -c:a aac -b:a 64k -ac 2 \
    "$FIXTURES/short-audio.mp4"
ff -i "$FIXTURES/short-audio.mp4" -c copy -movflags +empty_moov+default_base_moof \
    -frag_duration 300000 "$FIXTURES/short-audio-fragments.mp4"

ff "${video3[@]}" "${audio3[@]}" -map 0:v -map 1:a \
    -c:v libx265 -preset ultrafast -crf 30 -pix_fmt yuv420p \
    -x265-params keyint=24:min-keyint=24:scenecut=0:log-level=none \
    -c:a aac -b:a 64k -ac 2 -shortest \
    "$FIXTURES/hevc.mkv"

ff "${video2[@]}" "${audio2[@]}" -map 0:v -map 1:a \
    -c:v libsvtav1 -preset 12 -crf 40 -pix_fmt yuv420p -g 24 \
    -c:a libopus -b:a 64k -ac 2 -shortest \
    "$FIXTURES/av1.webm"

ff "${video2[@]}" "${audio2[@]}" -map 0:v -map 1:a \
    -c:v libvpx-vp9 -deadline realtime -cpu-used 8 -crf 40 -b:v 0 \
    -pix_fmt yuv420p -g 24 \
    -c:a libopus -b:a 64k -ac 2 -shortest \
    "$FIXTURES/vp9.webm"

ff "${video2[@]}" "${audio2[@]}" -map 0:v -map 1:a \
    -c:v mpeg4 -q:v 5 -c:a libmp3lame -b:a 96k -ac 2 -shortest \
    "$FIXTURES/mpeg4.avi"

ff "${audio3[@]}" -ac 2 -c:a flac "$FIXTURES/audio-flac.flac"
ff "${audio3[@]}" -ac 2 -c:a libmp3lame -b:a 128k "$FIXTURES/audio-mp3.mp3"
ff "${audio3[@]}" -ac 2 -c:a pcm_s16le "$FIXTURES/audio-wav.wav"
ff "${audio3[@]}" -ac 2 -c:a libopus -b:a 96k -f ogg "$FIXTURES/audio-ogg.ogg"
ff "${audio3[@]}" -ac 2 -c:a alac -f ipod "$FIXTURES/audio-alac.m4a"

ff "${audio3[@]}" -ac 1 -c:a pcm_s16le "$FIXTURES/audio-mono.wav"
cover="$TMP/tui-cover.png"
cover_audio="$TMP/tui-cover-audio.flac"
ff -f lavfi -i "color=c=#ff966a:s=64x64:d=1" -frames:v 1 "$cover"
ff "${audio3[@]}" -ac 2 -c:a flac "$cover_audio"
ff -i "$cover_audio" -i "$cover" -map 0:a -map 1:v \
    -c:a copy -c:v copy -disposition:v attached_pic \
    -metadata title="Paper Satellites" -metadata artist="Mira Vale" \
    -metadata album="Low Light" -metadata date="2026" -metadata track="2/12" \
    "$FIXTURES/audio-cover.flac"

cover_jpeg="$TMP/tui-cover.jpg"
ff -f lavfi -i "color=c=#4a90d9:s=64x64:d=1" -frames:v 1 -c:v mjpeg -q:v 2 "$cover_jpeg"
ff -i "$FIXTURES/audio-mp3.mp3" -i "$cover_jpeg" -map 0:a -map 1:v \
    -c:a copy -c:v copy -disposition:v attached_pic \
    -metadata title="Blue Hours" -metadata artist="Mira Vale" \
    -metadata album="Low Light" -metadata date="2026" -metadata track="3/12" \
    "$FIXTURES/audio-cover-jpeg.mp3"

ff "${audio3[@]}" -ac 6 -channel_layout 5.1 -c:a pcm_s16le "$FIXTURES/surround51.wav"

ff "${video3[@]}" "${audio3[@]}" -f lavfi -i "sine=frequency=660:sample_rate=48000:duration=3" \
    -map 0:v -map 1:a -map 2:a \
    -c:v libx264 -preset ultrafast -crf 28 -pix_fmt yuv420p \
    -x264-params keyint=24:min-keyint=24:scenecut=0 \
    -c:a:0 aac -b:a:0 64k -ac:a:0 2 \
    -c:a:1 libopus -b:a:1 64k -ac:a:1 2 \
    -metadata:s:a:0 language=eng -metadata:s:a:0 title=English \
    -metadata:s:a:1 language=jpn -metadata:s:a:1 title=Japanese \
    -shortest "$FIXTURES/multiaudio.mkv"

cat >"$TMP/chapters.ffmeta" <<'EOF'
;FFMETADATA1
[CHAPTER]
TIMEBASE=1/1000
START=0
END=1000
title=Intro
[CHAPTER]
TIMEBASE=1/1000
START=1000
END=2000
title=Middle
[CHAPTER]
TIMEBASE=1/1000
START=2000
END=3000
title=End
EOF

ff "${video3[@]}" "${audio3[@]}" -i "$TMP/chapters.ffmeta" \
    -map 0:v -map 1:a \
    -c:v libx264 -preset ultrafast -crf 28 -pix_fmt yuv420p \
    -x264-params keyint=24:min-keyint=24:scenecut=0 \
    -c:a aac -b:a 64k -ac 2 -shortest -map_metadata 1 \
    "$FIXTURES/chapters.mkv"

cat >"$FIXTURES/external.srt" <<'EOF'
1
00:00:00,200 --> 00:00:01,500
Hello from SubRip.

2
00:00:01,600 --> 00:00:02,800
Second cue.
EOF

cat >"$FIXTURES/external.ass" <<'EOF'
[Script Info]
ScriptType: v4.00+
PlayResX: 320
PlayResY: 240

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Default,Arial,20,&H00FFFFFF,&H000000FF,&H00000000,&H00000000,0,0,0,0,100,100,0,0,1,1,0,2,10,10,10,1

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:00.20,0:00:01.50,Default,,0,0,0,,Hello from ASS.
Dialogue: 0,0:00:01.60,0:00:02.80,Default,,0,0,0,,Second cue.
EOF

cat >"$FIXTURES/external.vtt" <<'EOF'
WEBVTT

00:00:00.200 --> 00:00:01.500
Hello from WebVTT.

00:00:01.600 --> 00:00:02.800
Second cue.
EOF

ff "${video3[@]}" "${audio3[@]}" -i "$FIXTURES/external.srt" \
    -map 0:v -map 1:a -map 2:s \
    -c:v libx264 -preset ultrafast -crf 28 -pix_fmt yuv420p \
    -x264-params keyint=24:min-keyint=24:scenecut=0 \
    -c:a aac -b:a 64k -ac 2 -c:s srt -shortest \
    "$FIXTURES/h264-embedded-srt.mkv"

ff "${video3[@]}" "${audio3[@]}" -i "$FIXTURES/external.srt" \
    -map 0:v -map 1:a -map 2:s \
    -c:v libx264 -preset ultrafast -crf 28 -pix_fmt yuv420p \
    -x264-params keyint=24:min-keyint=24:scenecut=0 \
    -c:a aac -b:a 64k -ac 2 -c:s mov_text -shortest \
    -movflags +faststart "$FIXTURES/h264-movtext.mp4"

ff "${video2[@]}" "${audio2[@]}" -i "$FIXTURES/external.vtt" \
    -map 0:v -map 1:a -map 2:s \
    -c:v libvpx-vp9 -deadline realtime -cpu-used 8 -crf 40 -b:v 0 \
    -pix_fmt yuv420p -g 24 \
    -c:a libopus -b:a 64k -ac 2 -c:s webvtt -shortest \
    "$FIXTURES/vp9-webvtt.webm"

ff "${video3[@]}" -c:v ffv1 -level 3 -c:a flac "$FIXTURES/unsupported-ffv1.mkv"

seg24="$TMP/vfr-24.mkv"
seg12="$TMP/vfr-12.mkv"
concat="$TMP/vfr-concat.txt"
ff -f lavfi -i "testsrc2=size=320x240:rate=24:duration=1" \
    -c:v libx264 -preset ultrafast -crf 28 -pix_fmt yuv420p \
    -x264-params keyint=12:min-keyint=12:scenecut=0 "$seg24"
ff -f lavfi -i "testsrc2=size=320x240:rate=12:duration=1" \
    -c:v libx264 -preset ultrafast -crf 28 -pix_fmt yuv420p \
    -x264-params keyint=12:min-keyint=12:scenecut=0 "$seg12"
printf "file '%s'\nfile '%s'\n" "$seg24" "$seg12" >"$concat"
ff -f concat -safe 0 -i "$concat" -c copy -fps_mode vfr "$FIXTURES/vfr.mkv"

# More frames follow the last sound, or fill the gap, than the video decoder keeps (64).
fast3=(-f lavfi -i "testsrc2=size=320x240:rate=60:duration=3")
fast_h264=(-c:v libx264 -preset ultrafast -crf 28 -pix_fmt yuv420p
    -x264-params keyint=60:min-keyint=60:scenecut=0)
ff "${fast3[@]}" -f lavfi -i "sine=frequency=440:sample_rate=48000:duration=0.5" \
    -map 0:v -map 1:a "${fast_h264[@]}" -c:a aac -b:a 64k -ac 2 \
    "$FIXTURES/short-audio.mkv"
# The video ends after one of the eight seconds.
ff -f lavfi -i "testsrc2=size=320x240:rate=24:duration=1" \
    -f lavfi -i "sine=frequency=440:sample_rate=48000:duration=8" -map 0:v -map 1:a \
    -c:v libx264 -preset ultrafast -crf 28 -pix_fmt yuv420p \
    -x264-params keyint=24:min-keyint=24:scenecut=0:bframes=2:b-adapt=0 -c:a aac -b:a 64k -ac 2 \
    "$FIXTURES/short-video.mkv"
# The sound stops after 0.5 s and comes back at 2 s. PCM packets keep their own timestamps, so the gap stays.
gap_start="$TMP/gap-start.wav"
gap_end="$TMP/gap-end.wav"
gap_concat="$TMP/gap-concat.txt"
ff -f lavfi -i "sine=frequency=440:sample_rate=48000:duration=0.5" -ac 2 -c:a pcm_s16le "$gap_start"
ff -f lavfi -i "sine=frequency=440:sample_rate=48000:duration=1" -ac 2 -c:a pcm_s16le "$gap_end"
printf "file '%s'\nduration 2\nfile '%s'\n" "$gap_start" "$gap_end" >"$gap_concat"
ff "${fast3[@]}" -f concat -safe 0 -i "$gap_concat" -map 0:v -map 1:a \
    "${fast_h264[@]}" -c:a copy "$FIXTURES/audio-gap.mkv"

# The sound is the first track. The second file has no index, because a pipe can't seek back to write one.
ff -i "$FIXTURES/h264-embedded-srt.mkv" -map 0:a -map 0:v -map 0:s -c copy "$FIXTURES/sound-first.mkv"
ff -i "$FIXTURES/sound-first.mkv" -map 0 -c copy -f matroska /dev/stdout | cat >"$FIXTURES/sound-first-no-index.mkv"
ff -i "$FIXTURES/mpeg4.avi" -map 0:a -map 0:v -c copy "$FIXTURES/sound-first.avi"

cp "$FIXTURES/h264.mp4" "$FIXTURES/naïve 日本語.mp4"
cp "$FIXTURES/h264.mp4" "$FIXTURES/with space.mp4"
cp "$FIXTURES/h264.mp4" "$FIXTURES/colon:name.mp4"
ln -sfn h264.mp4 "$FIXTURES/link.mp4"

python3 - "$FIXTURES/h264.mp4" "$FIXTURES/truncated.mp4" <<'PY'
import pathlib, sys
source, target = map(pathlib.Path, sys.argv[1:])
data = source.read_bytes()
target.write_bytes(data[:max(4096, len(data) // 20)])
PY

python3 - "$FIXTURES/mpeg4.avi" "$FIXTURES/mpeg4-no-index.avi" <<'PY'
import pathlib, sys
source, target = map(pathlib.Path, sys.argv[1:])
data = source.read_bytes()
target.write_bytes(data[:data.rindex(b"idx1")])
PY

python3 - "$FIXTURES/hevc.mkv" "$FIXTURES/corrupt.mkv" <<'PY'
import pathlib, sys
source, target = map(pathlib.Path, sys.argv[1:])
data = bytearray(source.read_bytes())
data[:512] = b"\0" * 512
target.write_bytes(bytes(data))
PY

COUNT=$(python3 - "$FIXTURES" "$MANIFEST" "$FFPROBE" <<'PY'
import hashlib, json, pathlib, subprocess, sys

fixtures = pathlib.Path(sys.argv[1])
manifest_path = pathlib.Path(sys.argv[2])
ffprobe = sys.argv[3]

entries = {
    "h264": {"path": "h264.mp4", "role": "corpus", "duration": 3,
             "video": ["h264"], "audio": ["aac"], "subtitle": [], "channels": [2]},
    "hevc": {"path": "hevc.mkv", "role": "corpus", "duration": 3,
             "video": ["hevc"], "audio": ["aac"], "subtitle": [], "channels": [2]},
    "av1": {"path": "av1.webm", "role": "corpus", "duration": 2,
            "video": ["av1"], "audio": ["opus"], "subtitle": [], "channels": [2]},
    "vp9": {"path": "vp9.webm", "role": "corpus", "duration": 2,
            "video": ["vp9"], "audio": ["opus"], "subtitle": [], "channels": [2]},
    "mpeg4": {"path": "mpeg4.avi", "role": "corpus", "duration": 2,
              "video": ["mpeg4"], "audio": ["mp3"], "subtitle": [], "channels": [2]},
    "audio-flac": {"path": "audio-flac.flac", "role": "corpus", "duration": 3,
                   "video": [], "audio": ["flac"], "subtitle": [], "channels": [2]},
    "audio-mp3": {"path": "audio-mp3.mp3", "role": "corpus", "duration": 3,
                  "video": [], "audio": ["mp3"], "subtitle": [], "channels": [2]},
    "audio-wav": {"path": "audio-wav.wav", "role": "corpus", "duration": 3,
                  "video": [], "audio": ["pcm_s16le"], "subtitle": [], "channels": [2]},
    "audio-ogg": {"path": "audio-ogg.ogg", "role": "corpus", "duration": 3,
                  "video": [], "audio": ["opus"], "subtitle": [], "channels": [2]},
    "audio-alac": {"path": "audio-alac.m4a", "role": "corpus", "duration": 3,
                   "video": [], "audio": ["alac"], "subtitle": [], "channels": [2]},
    "audio-cover": {"path": "audio-cover.flac", "role": "cover", "duration": 3,
                    "video": ["png"], "audio": ["flac"], "subtitle": [], "channels": [2]},
    "audio-cover-jpeg": {"path": "audio-cover-jpeg.mp3", "role": "cover", "duration": 3,
                         "video": ["mjpeg"], "audio": ["mp3"], "subtitle": [], "channels": [2]},
    "multiaudio": {"path": "multiaudio.mkv", "role": "corpus", "duration": 3,
                   "video": ["h264"], "audio": ["aac", "opus"], "subtitle": [],
                   "channels": [2, 2]},
    "chapters": {"path": "chapters.mkv", "role": "corpus", "duration": 3,
                 "video": ["h264"], "audio": ["aac"], "subtitle": [],
                 "channels": [2]},
    "h264-embedded-srt": {"path": "h264-embedded-srt.mkv", "role": "corpus",
                          "duration": 3, "video": ["h264"], "audio": ["aac"],
                          "subtitle": ["subrip"], "channels": [2]},
    "mp4-short-audio": {"path": "short-audio.mp4", "role": "engine", "duration": 3,
                        "video": ["h264"], "audio": ["aac"], "subtitle": [], "channels": [2]},
    "mp4-short-audio-fragments": {"path": "short-audio-fragments.mp4", "role": "engine", "duration": 3,
                                  "video": ["h264"], "audio": ["aac"], "subtitle": [], "channels": [2]},
    "h264-movtext": {"path": "h264-movtext.mp4", "role": "corpus", "duration": 3,
                     "video": ["h264"], "audio": ["aac"], "subtitle": ["mov_text"],
                     "channels": [2]},
    "vp9-webvtt": {"path": "vp9-webvtt.webm", "role": "corpus", "duration": 2,
                   "video": ["vp9"], "audio": ["opus"], "subtitle": ["webvtt"],
                   "channels": [2]},
    "h264-external-srt": {"path": "h264.mp4", "role": "corpus", "duration": 3,
                          "video": ["h264"], "audio": ["aac"],
                          "subtitle": ["subrip"], "channels": [2],
                          "sub_files": ["external.srt"]},
    "h264-external-ass": {"path": "h264.mp4", "role": "corpus", "duration": 3,
                          "video": ["h264"], "audio": ["aac"],
                          "subtitle": ["ass"], "channels": [2],
                          "sub_files": ["external.ass"]},
    "h264-external-vtt": {"path": "h264.mp4", "role": "corpus", "duration": 3,
                          "video": ["h264"], "audio": ["aac"],
                          "subtitle": ["webvtt"], "channels": [2],
                          "sub_files": ["external.vtt"]},
    "surround51": {"path": "surround51.wav", "role": "corpus", "duration": 3,
                   "video": [], "audio": ["pcm_s16le"], "subtitle": [],
                   "channels": [6]},
    "vfr": {"path": "vfr.mkv", "role": "corpus", "duration": 2,
            "video": ["h264"], "audio": [], "subtitle": [], "channels": []},
    "unicode": {"path": "naïve 日本語.mp4", "role": "corpus", "duration": 3,
                "video": ["h264"], "audio": ["aac"], "subtitle": [], "channels": [2]},
    "space": {"path": "with space.mp4", "role": "corpus", "duration": 3,
              "video": ["h264"], "audio": ["aac"], "subtitle": [], "channels": [2]},
    "colon": {"path": "colon:name.mp4", "role": "local-path", "duration": 3,
              "video": ["h264"], "audio": ["aac"], "subtitle": [], "channels": [2]},
    "link": {"path": "link.mp4", "role": "local-path", "duration": 3,
             "video": ["h264"], "audio": ["aac"], "subtitle": [], "channels": [2]},
    "audio-mono": {"path": "audio-mono.wav", "role": "audio", "duration": 3,
                   "video": [], "audio": ["pcm_s16le"], "subtitle": [], "channels": [1]},
    "audio-stereo": {"path": "audio-wav.wav", "role": "audio", "duration": 3,
                     "video": [], "audio": ["pcm_s16le"], "subtitle": [], "channels": [2]},
    "audio-surround51": {"path": "surround51.wav", "role": "audio", "duration": 3,
                         "video": [], "audio": ["pcm_s16le"], "subtitle": [], "channels": [6]},
    "external-srt": {"path": "external.srt", "role": "subtitle", "duration": 3,
                     "video": [], "audio": [], "subtitle": ["subrip"], "channels": []},
    "external-ass": {"path": "external.ass", "role": "subtitle", "duration": 3,
                     "video": [], "audio": [], "subtitle": ["ass"], "channels": []},
    "external-vtt": {"path": "external.vtt", "role": "subtitle", "duration": 3,
                     "video": [], "audio": [], "subtitle": ["webvtt"], "channels": []},
    "short-audio": {"path": "short-audio.mkv", "role": "engine", "duration": 3,
                    "video": ["h264"], "audio": ["aac"], "subtitle": [], "channels": [2]},
    "short-video": {"path": "short-video.mkv", "role": "engine", "duration": 8,
                    "video": ["h264"], "audio": ["aac"], "subtitle": [], "channels": [2]},
    "audio-gap": {"path": "audio-gap.mkv", "role": "engine", "duration": 3,
                  "video": ["h264"], "audio": ["pcm_s16le"], "subtitle": [], "channels": [2]},
    "sound-first": {"path": "sound-first.mkv", "role": "engine", "duration": 3,
                    "video": ["h264"], "audio": ["aac"], "subtitle": ["subrip"], "channels": [2]},
    "sound-first-no-index": {"path": "sound-first-no-index.mkv", "role": "engine", "duration": 3,
                             "video": ["h264"], "audio": ["aac"], "subtitle": ["subrip"],
                             "channels": [2]},
    "sound-first-avi": {"path": "sound-first.avi", "role": "engine", "duration": 2,
                        "video": ["mpeg4"], "audio": ["mp3"], "subtitle": [], "channels": [2]},
    "mpeg4-no-index": {"path": "mpeg4-no-index.avi", "role": "engine", "duration": 2,
                       "video": ["mpeg4"], "audio": ["mp3"], "subtitle": [], "channels": [2]},
    "truncated": {"path": "truncated.mp4", "role": "failure", "kind": "truncated"},
    "corrupt": {"path": "corrupt.mkv", "role": "failure", "kind": "corrupt"},
    "unsupported": {"path": "unsupported-ffv1.mkv", "role": "failure",
                    "kind": "unsupported", "video": ["ffv1"], "audio": ["flac"]},
}

def probe(path):
    out = subprocess.check_output(
        [ffprobe, "-v", "error", "-show_streams", "-show_format", "-of", "json",
         str(path)], text=True)
    return json.loads(out)["streams"]

for name, entry in entries.items():
    path = fixtures / entry["path"]
    if not path.exists():
        raise SystemExit(f"missing fixture: {path}")
    data = path.read_bytes()
    entry["sha256"] = hashlib.sha256(data).hexdigest()
    entry["bytes"] = len(data)
    if entry["role"] not in ("failure",):
        streams = probe(path)
        got_video = [s.get("codec_name") for s in streams if s.get("codec_type") == "video"]
        got_audio = [s.get("codec_name") for s in streams if s.get("codec_type") == "audio"]
        got_sub = [s.get("codec_name") for s in streams if s.get("codec_type") == "subtitle"]
        got_channels = [s.get("channels") for s in streams if s.get("codec_type") == "audio"]
        if entry.get("sub_files"):
            got_sub = []
        if got_video != entry.get("video", []):
            raise SystemExit(f"{name}: video {got_video} != {entry.get('video', [])}")
        if got_audio != entry.get("audio", []):
            raise SystemExit(f"{name}: audio {got_audio} != {entry.get('audio', [])}")
        expected_sub = [] if entry.get("sub_files") else entry.get("subtitle", [])
        if got_sub != expected_sub:
            raise SystemExit(f"{name}: subtitle {got_sub} != {expected_sub}")
        if got_channels != entry.get("channels", []):
            raise SystemExit(f"{name}: channels {got_channels} != {entry.get('channels', [])}")
        for sub_file in entry.get("sub_files", []):
            sub_streams = probe(fixtures / sub_file)
            sub_got = [s.get("codec_name") for s in sub_streams
                       if s.get("codec_type") == "subtitle"]
            if sub_got != entry.get("subtitle", []):
                raise SystemExit(
                    f"{name}: {sub_file} subtitle {sub_got} != {entry.get('subtitle', [])}")

manifest = {
    "generator": "ffmpeg 9.0.2",
    "fixtures": entries,
}
manifest_path.write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n")
print(len(entries))
PY
)

python3 "$STAGING" publish "$ROOT" "$STAGE"
PUBLISHED=1
FIXTURES="$ACTIVE_FIXTURES"
MANIFEST="$FIXTURES/manifest.json"
printf 'wrote %s fixtures to %s\n' "$COUNT" "$MANIFEST"

if [ "${1:-}" = "--write-manifest" ]; then
    cp "$MANIFEST" "$TRACKED_MANIFEST"
    printf 'wrote %s\n' "$TRACKED_MANIFEST"
fi

printf 'fixtures generated in %s\n' "$FIXTURES"
