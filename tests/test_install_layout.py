import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]


class InstallLayoutTest(unittest.TestCase):
    def run_layout(self, root, prefix, strip=False, fail_validation=False):
        tools = root / "tools"
        tools.mkdir()
        log = root / "calls"
        for name, script in {
            "dirname": 'printf "%s\\n" "${1%/*}"',
            "uname": 'printf "Linux\\n"',
            "basename": 'printf "%s\\n" "${1##*/}"',
            "python3": """[ "$1" = -c ] || exit 99
case "$2" in
    'import os, sys; sys.exit(os.path.realpath(sys.argv[1]) == os.path.sep)')
        [ "$TEST_FAIL_VALIDATION" = 0 ] || exit 97 ;;
    'import os, sys; print(os.path.relpath(sys.argv[1], sys.argv[2]))') ;;
    *) exit 99 ;;
esac
exec "$TEST_PYTHON" "$@"
""",
            **dict.fromkeys(("mkdir", "install", "strip", "ln", "rm"),
                            'printf "%s" "${0##*/}" >> "$TEST_LOG"\n'
                            'for arg do printf "\\t%s" "$arg" >> "$TEST_LOG"; done\n'
                            'printf "\\n" >> "$TEST_LOG"'),
        }.items():
            tool = tools / name
            tool.write_text("#!/bin/sh\n" + script + "\n")
            tool.chmod(0o755)
        ffmpeg = root / "ffmpeg/lib"
        ffmpeg.mkdir(parents=True)
        (ffmpeg / "libavcodec.so").touch()
        fontconfig = root / "fontconfig/lib"
        fontconfig.mkdir(parents=True)
        (fontconfig / "librust_fontconfig.so").touch()
        environment = dict(PATH=str(tools), TEST_LOG=str(log), TEST_PYTHON=sys.executable,
                           TEST_FAIL_VALIDATION=str(int(fail_validation)),
                           FFMPEG_PREFIX=str(ffmpeg.parent), RUST_FONTCONFIG_PREFIX=str(fontconfig.parent))
        command = [str(ROOT / "scripts/install-layout.sh")]
        if strip:
            command.append("--strip")
        command.extend([str(root / "binary"), prefix, "player"])
        result = subprocess.run(command, env=environment, cwd=root, capture_output=True, text=True, timeout=5)
        calls = [line.split("\t") for line in log.read_text().splitlines()] if log.exists() else []
        return result, calls

    def test_rejects_empty_or_root_prefix_before_any_side_effect(self):
        scratch = ROOT / ".work/tmp"
        scratch.mkdir(parents=True, exist_ok=True)
        for prefix in ("", "/", "//", "/."):
            with self.subTest(prefix=prefix), tempfile.TemporaryDirectory(dir=scratch) as directory:
                result, calls = self.run_layout(Path(directory), prefix)
                self.assertEqual(result.returncode, 2, result.stdout + result.stderr)
                self.assertIn("install prefix", result.stderr)
                self.assertEqual(calls, [])

    def test_rejects_missing_component_root_alias_and_validator_failure(self):
        scratch = ROOT / ".work/tmp"
        scratch.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=scratch) as directory:
            root = Path(directory)
            missing = Path("/") / (".play-layout-missing-" + root.name)
            self.assertFalse(missing.exists())
            result, calls = self.run_layout(root, str(missing) + "/..")
            self.assertEqual(result.returncode, 2, result.stdout + result.stderr)
            self.assertIn("install prefix", result.stderr)
            self.assertEqual(calls, [])
            self.assertFalse(missing.exists())
        with tempfile.TemporaryDirectory(dir=scratch) as directory:
            root = Path(directory)
            result, calls = self.run_layout(root, str(root / "staging path"), fail_validation=True)
            self.assertEqual(result.returncode, 2, result.stdout + result.stderr)
            self.assertIn("install prefix", result.stderr)
            self.assertEqual(calls, [])

    def test_retains_existing_staging_layout_commands(self):
        scratch = ROOT / ".work/tmp"
        scratch.mkdir(parents=True, exist_ok=True)
        for strip in (False, True):
            with self.subTest(strip=strip), tempfile.TemporaryDirectory(dir=scratch) as directory:
                root = Path(directory)
                prefix = "staging path" if strip else str(root / "staging path")
                result, calls = self.run_layout(root, prefix, strip=strip)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                binary = str(root / "binary")
                output = prefix + "/bin/player"
                installer = ["strip", "-o", output, binary] if strip else ["install", "-m", "755", binary, output]
                library_dir = root / prefix / "lib"
                ffmpeg_link = os.path.relpath(root / "ffmpeg/lib/libavcodec.so", library_dir)
                fontconfig_link = os.path.relpath(root / "fontconfig/lib/librust_fontconfig.so", library_dir)
                self.assertEqual(calls, [
                    ["mkdir", "-p", prefix + "/bin"],
                    installer,
                    ["ln", "-sfn", "bin/player", prefix + "/player"],
                    ["rm", "-rf", prefix + "/lib"],
                    ["mkdir", "-p", prefix + "/lib"],
                    ["ln", "-sfn", ffmpeg_link, prefix + "/lib/libavcodec.so"],
                    ["ln", "-sfn", fontconfig_link, prefix + "/lib/librust_fontconfig.so"],
                ])


if __name__ == "__main__":
    unittest.main()
