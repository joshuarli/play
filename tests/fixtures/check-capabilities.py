"""Preflight the tools used by the fixture generator before replacing its corpus."""

import re
import subprocess
import sys


def require(tool, switch, flags, required):
    try:
        result = subprocess.run([tool, "-hide_banner", switch], check=False, capture_output=True, text=True)
    except OSError as error:
        raise SystemExit(f"error: cannot query fixture tool {tool} {switch}: {error}") from error
    if result.returncode:
        raise SystemExit(f"error: fixture tool {tool} {switch} failed ({result.returncode}): {result.stderr.strip()}")

    names = set()
    for line in result.stdout.splitlines():
        fields = line.split()
        if len(fields) >= 2 and re.fullmatch(flags, fields[0]):
            names.update(fields[1].split(","))
    missing = sorted(set(required) - names)
    if missing:
        raise SystemExit(f"error: fixture tool {tool} {switch} missing: {', '.join(missing)}; use the full fixture FFmpeg tools")


def main(ffmpeg, ffprobe):
    require(ffmpeg, "-encoders", r"[VAS][A-Z.]+", (
        "libx264", "libx265", "libsvtav1", "libvpx-vp9", "mpeg4",
        "aac", "libopus", "libmp3lame", "flac", "pcm_s16le", "alac",
        "png", "mjpeg", "srt", "mov_text", "webvtt", "ffv1",
    ))
    require(ffmpeg, "-filters", r"[A-Z.]+", ("testsrc2", "sine", "color"))
    require(ffmpeg, "-devices", r"D[.E]?", ("lavfi",))
    require(ffmpeg, "-demuxers", r"D[.E]?", ("concat", "ffmetadata", "srt", "webvtt", "flac", "mp3", "matroska", "mov", "avi", "wav"))
    require(ffmpeg, "-muxers", r"[D.]?E", ("mp4", "matroska", "webm", "avi", "flac", "mp3", "wav", "ogg", "ipod", "image2"))
    require(ffprobe, "-demuxers", r"D[.E]?", ("mov", "matroska", "webm", "avi", "flac", "mp3", "wav", "ogg", "ass", "srt", "webvtt"))


if __name__ == "__main__":
    main(*sys.argv[1:])
