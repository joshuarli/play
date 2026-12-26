import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]

FAKE_TOOL = r"""
import os
import sys

tool, *args = sys.argv[1:]
switch = args[-1]
with open(os.environ["FIXTURE_TEST_LOG"], "a") as log:
    log.write(f"{tool} {switch}\n")
mode = os.environ["FIXTURE_TEST_MODE"]
if switch == "-version":
    if mode == "version-error":
        sys.exit(23)
    print("ffmpeg version 8.0" if mode == "wrong-version" else "ffmpeg version 9.0.2 fixture")
    sys.exit(0)

if switch == "-encoders" and tool == "ffmpeg":
    video = ["libx264", "libx265", "libsvtav1", "libvpx-vp9", "mpeg4", "png", "mjpeg", "ffv1"]
    if mode == "encoder-missing":
        video[0] = "libx264rgb"
    for name in video:
        print(f" V..... {name}  description libx264")
    for name in ("aac", "libopus", "libmp3lame", "flac", "pcm_s16le", "alac"):
        print(f" A..... {name}  description")
    for name in ("srt", "mov_text", "webvtt"):
        print(f" S..... {name}  description")
elif switch == "-filters" and tool == "ffmpeg":
    if mode == "query-error":
        print("synthetic filter query failed", file=sys.stderr)
        sys.exit(23)
    for name in ("testsrc2", "sine", "colorize" if mode == "filter-missing" else "color"):
        print(f" ... {name}  |->V  description color")
elif switch == "-devices" and tool == "ffmpeg":
    print(" D  lavfi")
elif switch == "-demuxers" and tool == "ffmpeg":
    for name in ("concat", "ffmetadata", "srt", "webvtt", "flac", "mp3", "matroska,webm",
                 "movx,mp4" if mode == "demux-missing" else "mov,mp4,m4a",
                 "avix" if mode == "avi-demux-missing" else "avi",
                 "wavx" if mode == "wav-demux-missing" else "wav"):
        print(f" D  {name}")
elif switch == "-muxers" and tool == "ffmpeg":
    for name in ("mp4", "matroska", "webm", "avi", "flac", "mp3", "wav", "ogg", "ipod", "image2"):
        print(f" E  {name}")
elif switch == "-demuxers" and tool == "ffprobe":
    if mode == "probe-error":
        sys.exit(29)
    for name in ("movx,mp4" if mode == "probe-missing" else "mov,mp4,m4a",
                 "matroska,webm", "avi", "flac", "mp3", "wav", "ogg", "ass", "srt", "webvtt"):
        print(f" D  {name}")
else:
    print("unexpected fixture generation", file=sys.stderr)
    sys.exit(42)
"""


class FixtureCapabilitiesTest(unittest.TestCase):
    def setUp(self):
        scratch = ROOT / ".work/tmp"
        scratch.mkdir(parents=True, exist_ok=True)
        self.temp = tempfile.TemporaryDirectory(dir=scratch, prefix="fixture-capabilities-")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.scripts = self.root / "tests/fixtures"
        self.scripts.mkdir(parents=True)
        for name in ("gen.sh", "check-capabilities.py"):
            shutil.copy2(ROOT / "tests/fixtures" / name, self.scripts / name)
        self.previous = self.root / ".work/fixtures/previous"
        self.previous.parent.mkdir(parents=True)
        self.previous.write_bytes(b"existing corpus")
        # Spaces ensure the configured executable paths remain single operands.
        self.tools = self.root / "fixture tools"
        self.tools.mkdir()
        fake = self.tools / "fake.py"
        fake.write_text(FAKE_TOOL)
        self.log = self.root / "calls"
        for name in ("ffmpeg", "ffprobe"):
            tool = self.tools / name
            tool.write_text(f'#!/bin/sh\nexec "$FIXTURE_TEST_PYTHON" "$FIXTURE_TEST_SCRIPT" {name} "$@"\n')
            tool.chmod(0o755)
        self.env = dict(os.environ, FFMPEG=str(self.tools / "ffmpeg"), FFPROBE=str(self.tools / "ffprobe"),
                        FIXTURE_TEST_PYTHON=sys.executable, FIXTURE_TEST_SCRIPT=str(fake),
                        FIXTURE_TEST_LOG=str(self.log))

    def invoke(self, mode, command):
        self.log.unlink(missing_ok=True)
        result = subprocess.run(command, check=False, env=dict(self.env, FIXTURE_TEST_MODE=mode),
                                capture_output=True, text=True, timeout=10)
        return result, self.log.read_text().splitlines()

    def test_complete_tool_lists_pass_capability_check(self):
        result, calls = self.invoke("complete", [sys.executable, str(self.scripts / "check-capabilities.py"),
                                                 self.env["FFMPEG"], self.env["FFPROBE"]])
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(calls, ["ffmpeg -encoders", "ffmpeg -filters", "ffmpeg -devices",
                                 "ffmpeg -demuxers", "ffmpeg -muxers", "ffprobe -demuxers"])
        self.assertEqual(self.previous.read_bytes(), b"existing corpus")

    def test_preflight_failures_preserve_previous_corpus(self):
        for mode, diagnostic, stop in (
            ("encoder-missing", "-encoders missing: libx264", "ffmpeg -encoders"),
            ("filter-missing", "-filters missing: color", "ffmpeg -filters"),
            ("query-error", "-filters failed (23): synthetic filter query failed", "ffmpeg -filters"),
            ("demux-missing", "-demuxers missing: mov", "ffmpeg -demuxers"),
            ("avi-demux-missing", "-demuxers missing: avi", "ffmpeg -demuxers"),
            ("wav-demux-missing", "-demuxers missing: wav", "ffmpeg -demuxers"),
            ("probe-missing", "-demuxers missing: mov", "ffprobe -demuxers"),
            ("probe-error", "-demuxers failed (29)", "ffprobe -demuxers"),
            ("version-error", "cannot query fixture ffmpeg version", "ffmpeg -version"),
            ("wrong-version", "fixtures need a full host ffmpeg 9.0.2", "ffmpeg -version"),
        ):
            with self.subTest(mode=mode):
                result, calls = self.invoke(mode, [str(self.scripts / "gen.sh")])
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(diagnostic, result.stderr)
                self.assertEqual(calls[-1], stop)
                self.assertEqual(self.previous.read_bytes(), b"existing corpus")
                self.assertFalse((self.root / ".work/tmp").exists())


if __name__ == "__main__":
    unittest.main()
