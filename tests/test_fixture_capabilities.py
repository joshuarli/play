import hashlib
import importlib.util
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]

FAKE_TOOL = r"""
import json
import os
from pathlib import Path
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
elif mode in ("generation-failure", "probe-failure", "structure-failure", "manifest-failure", "publish-failure", "generate"):
    previous = Path(os.environ["FIXTURE_TEST_PREVIOUS"])
    assert previous.read_bytes() == b"existing corpus", "active fixture changed during generation"
    path = Path(switch)
    if tool == "ffmpeg":
        data = b"synthetic fixture " + path.name.encode() + b"\0" * 8192 + b"idx1"
        if switch == "/dev/stdout":
            sys.stdout.buffer.write(data)
        else:
            if mode == "generation-failure" and path.name == "hevc.mkv":
                print("synthetic mid-generation failure", file=sys.stderr)
                sys.exit(43)
            path.write_bytes(data)
    elif "-show_streams" in args:
        if mode == "probe-failure":
            print("synthetic probe failure", file=sys.stderr)
            sys.exit(44)
        if mode == "manifest-failure":
            (path.parent / "manifest.json").mkdir(exist_ok=True)
        if mode == "publish-failure":
            (path.parent.parent / "previous-fixtures").mkdir(exist_ok=True)
        entries = json.loads(Path(os.environ["FIXTURE_TEST_EXPECTED_MANIFEST"]).read_text())["fixtures"]
        entry = next(e for e in entries.values() if e["path"] == path.name and not e.get("sub_files"))
        streams = ([{"codec_type": "video", "codec_name": codec} for codec in entry.get("video", [])]
                   + [{"codec_type": "audio", "codec_name": codec, "channels": channels}
                      for codec, channels in zip(entry.get("audio", []), entry.get("channels", []))]
                   + [{"codec_type": "subtitle", "codec_name": codec} for codec in entry.get("subtitle", [])])
        if mode == "structure-failure":
            streams[0]["codec_name"] = "wrong-codec"
        print(json.dumps({"streams": streams}))
    else:
        sys.exit(45)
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
        for name in ("gen.sh", "check-capabilities.py", "staging.py", "manifest.json"):
            shutil.copy2(ROOT / "tests/fixtures" / name, self.scripts / name)
        self.previous = self.root / ".work/fixtures/previous"
        self.previous.parent.mkdir(parents=True)
        self.previous.write_bytes(b"existing corpus")
        (self.previous.parent / "manifest.json").write_bytes(b"old manifest")
        self.tracked = self.scripts / "manifest.json"
        self.tracked_bytes = self.tracked.read_bytes()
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
                        FIXTURE_TEST_LOG=str(self.log), FIXTURE_TEST_PREVIOUS=str(self.previous),
                        FIXTURE_TEST_EXPECTED_MANIFEST=str(self.tracked))

    def invoke(self, mode, command, timeout=10):
        self.log.unlink(missing_ok=True)
        result = subprocess.run(command, check=False, env=dict(self.env, FIXTURE_TEST_MODE=mode),
                                capture_output=True, text=True, timeout=timeout)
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


    def assert_previous(self):
        self.assertEqual(self.previous.read_bytes(), b"existing corpus")
        self.assertEqual((self.previous.parent / "manifest.json").read_bytes(), b"old manifest")
        self.assertEqual(self.tracked.read_bytes(), self.tracked_bytes)

    def assert_stage_empty(self):
        self.assertEqual(list((self.root / ".work/tmp").iterdir()), [])

    def test_generation_failure_preserves_previous_corpus(self):
        result, calls = self.invoke("generation-failure", [str(self.scripts / "gen.sh")], timeout=30)
        self.assertEqual(result.returncode, 43, result.stderr)
        self.assertIn("synthetic mid-generation failure", result.stderr)
        self.assertTrue(calls[-1].endswith("hevc.mkv"), calls)
        self.assertTrue(any(call.endswith("h264.mp4") for call in calls))
        self.assert_previous()
        self.assert_stage_empty()

    def test_validation_failures_preserve_previous_corpus(self):
        for mode, diagnostic in (("probe-failure", "synthetic probe failure"),
                                 ("structure-failure", "video ['wrong-codec']"),
                                 ("manifest-failure", "IsADirectoryError")):
            with self.subTest(mode=mode):
                result, calls = self.invoke(mode, [str(self.scripts / "gen.sh")], timeout=30)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(diagnostic, result.stderr)
                self.assertEqual(result.stdout, "")
                self.assertTrue(calls[-1].startswith("ffprobe "), calls)
                self.assert_previous()
                self.assert_stage_empty()

    def test_publication_refusal_preserves_previous_corpus(self):
        result, _ = self.invoke("publish-failure", [str(self.scripts / "gen.sh")], timeout=30)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("unsafe active fixture or backup path", result.stderr)
        self.assertIn("fixture backup path retained", result.stderr)
        self.assertEqual(result.stdout, "")
        self.assert_previous()

    def assert_generated(self, result, update_tracked=False):
        self.assertEqual(result.returncode, 0, result.stderr)
        active = self.previous.parent
        manifest = active / "manifest.json"
        expected = json.loads(self.tracked_bytes)
        actual = json.loads(manifest.read_bytes())
        self.assertEqual(actual["generator"], expected["generator"])
        self.assertEqual(actual["fixtures"].keys(), expected["fixtures"].keys())
        for name, entry in actual["fixtures"].items():
            data = (active / entry["path"]).read_bytes()
            self.assertEqual(entry["sha256"], hashlib.sha256(data).hexdigest())
            self.assertEqual(entry["bytes"], len(data))
            fields = {key: value for key, value in entry.items() if key not in ("sha256", "bytes")}
            want = {key: value for key, value in expected["fixtures"][name].items() if key not in ("sha256", "bytes")}
            self.assertEqual(fields, want, name)
        self.assertEqual({p.name for p in active.iterdir()}, {entry["path"] for entry in actual["fixtures"].values()} | {"manifest.json"})
        self.assertFalse(self.previous.exists())
        self.assertEqual(os.readlink(active / "link.mp4"), "h264.mp4")
        lines = [f"wrote {len(actual['fixtures'])} fixtures to {manifest}"]
        if update_tracked:
            lines.append(f"wrote {self.tracked}")
            self.assertEqual(self.tracked.read_bytes(), manifest.read_bytes())
        else:
            self.assertEqual(self.tracked.read_bytes(), self.tracked_bytes)
        lines.append(f"fixtures generated in {active}")
        self.assertEqual(result.stdout.splitlines(), lines)
        self.assertEqual(result.stderr, "")
        self.assert_stage_empty()

    def test_complete_corpus_replaces_previous(self):
        result, _ = self.invoke("generate", [str(self.scripts / "gen.sh")], timeout=30)
        self.assert_generated(result)

    def test_write_manifest_after_corpus_publication(self):
        result, _ = self.invoke("generate", [str(self.scripts / "gen.sh"), "--write-manifest"], timeout=30)
        self.assert_generated(result, update_tracked=True)


class FixturePublicationTest(unittest.TestCase):
    def setUp(self):
        spec = importlib.util.spec_from_file_location("fixture_staging", ROOT / "tests/fixtures/staging.py")
        self.staging = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(self.staging)
        scratch = ROOT / ".work/tmp"
        scratch.mkdir(parents=True, exist_ok=True)
        temp = tempfile.TemporaryDirectory(dir=scratch, prefix="fixture-publication-")
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.active = self.root / ".work/fixtures"
        self.active.mkdir(parents=True)
        (self.active / "previous").write_bytes(b"old")
        self.stage = self.staging.make_stage(self.root)
        self.new = self.stage / "fixtures"
        (self.new / "manifest.json").write_bytes(b"new")

    def test_old_rename_failure(self):
        rename = Path.rename
        def fail_old(src, dest):
            if src == self.active:
                raise OSError("backup rename")
            return rename(src, dest)
        with patch.object(Path, "rename", fail_old):
            with self.assertRaisesRegex(OSError, "backup rename"):
                self.staging.publish(self.root, self.stage)
        self.assertEqual((self.active / "previous").read_bytes(), b"old")
        self.assertTrue(self.staging.cleanup(self.root, self.stage))

    def test_publish_rename_failure_rolls_back(self):
        rename = Path.rename
        calls = []
        def fail_publish(src, dest):
            calls.append((src, dest))
            if src == self.new:
                raise OSError("publish rename")
            return rename(src, dest)
        with patch.object(Path, "rename", fail_publish):
            with self.assertRaisesRegex(OSError, "publish rename"):
                self.staging.publish(self.root, self.stage)
        backup = self.stage / "previous-fixtures"
        self.assertEqual(calls, [(self.active, backup), (self.new, self.active), (backup, self.active)])
        self.assertEqual((self.active / "previous").read_bytes(), b"old")
        self.assertTrue(self.staging.cleanup(self.root, self.stage))

    def test_rollback_failure_retains_backup(self):
        rename = Path.rename
        def fail_rollback(src, dest):
            if src == self.new or src.name == "previous-fixtures":
                raise OSError("blocked rename")
            return rename(src, dest)
        with patch.object(Path, "rename", fail_rollback):
            with self.assertRaisesRegex(RuntimeError, "previous corpus retained"):
                self.staging.publish(self.root, self.stage)
        self.assertFalse(self.staging.cleanup(self.root, self.stage))
        self.assertEqual((self.stage / "previous-fixtures/previous").read_bytes(), b"old")

    def test_first_publish(self):
        other = self.root / "first"
        other.mkdir()
        stage = self.staging.make_stage(other)
        (stage / "fixtures/manifest.json").write_bytes(b"first")
        active = self.staging.publish(other, stage)
        self.assertEqual((active / "manifest.json").read_bytes(), b"first")
        self.assertTrue(self.staging.cleanup(other, stage, published=True))

    def test_missing_or_linked_manifest_refused(self):
        manifest = self.new / "manifest.json"
        manifest.unlink()
        with self.assertRaisesRegex(ValueError, "missing validated fixture"):
            self.staging.publish(self.root, self.stage)
        manifest.symlink_to(self.active / "previous")
        with self.assertRaisesRegex(ValueError, "missing validated fixture"):
            self.staging.publish(self.root, self.stage)
        with self.assertRaisesRegex(ValueError, "invalid fixture stage"):
            self.staging.publish(self.root, self.root)
        self.assertEqual((self.active / "previous").read_bytes(), b"old")

    def test_symlink_workspace_and_active_refused(self):
        unrelated = self.root / "unrelated"
        self.active.rename(unrelated)
        self.active.symlink_to(unrelated, target_is_directory=True)
        with self.assertRaisesRegex(ValueError, "unsafe active fixture"):
            self.staging.publish(self.root, self.stage)
        self.assertEqual((unrelated / "previous").read_bytes(), b"old")
        other = self.root / "other"
        other.mkdir()
        (other / ".work").symlink_to(unrelated, target_is_directory=True)
        with self.assertRaisesRegex(ValueError, "symlink fixture workspace"):
            self.staging.make_stage(other)
        self.assertEqual([p.name for p in unrelated.iterdir()], ["previous"])


if __name__ == "__main__":
    unittest.main()
