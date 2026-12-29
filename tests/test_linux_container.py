import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import patch


ROOT = Path(__file__).resolve().parents[1]


class LinuxContainerTest(unittest.TestCase):
    def test_runs_built_image_when_shared_tag_changes(self):
        scratch = ROOT / ".work/tmp"
        scratch.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=scratch, prefix="linux-container-test-") as directory:
            root = Path(directory)
            (root / "scripts").mkdir()
            (root / "tools").mkdir()
            shutil.copy2(ROOT / "scripts/linux-container.sh", root / "scripts/linux-container.sh")
            shutil.copy2(ROOT / "scripts/file-gid.py", root / "scripts/file-gid.py")
            docker = root / "tools/docker"
            docker.write_text('''#!/bin/sh
if [ "$1" = build ]; then
    printf '%s\\n' "$OTHER_IMAGE" > "$TAG_FILE"
    printf '%s\\n' "$BUILT_IMAGE"
    exit 0
fi
[ "$1" = run ] || exit 1
shift
for arg in "$@"; do
    if [ "$arg" = player-linux ]; then
        cat "$TAG_FILE"
        exit 0
    fi
    case "$arg" in sha256:*) printf '%s\\n' "$arg"; exit 0;; esac
done
exit 2
''')
            docker.chmod(0o755)
            built = "sha256:" + "a" * 64
            other = "sha256:" + "b" * 64
            outer_cache = root / "outer-cache"
            with patch.dict(os.environ, PLAYER_LINUX_IMAGE="outer-image", RUSTC_WRAPPER="kache",
                            KACHE_CACHE_DIR=str(outer_cache)):
                environment = dict(os.environ, PATH=str(root / "tools") + os.pathsep + os.environ["PATH"],
                                   BUILT_IMAGE=built, OTHER_IMAGE=other, TAG_FILE=str(root / "tag"),
                                   PLAYER_ARM64_FIXTURE_BIN="")
                for name in ("PLAYER_LINUX_IMAGE", "RUSTC_WRAPPER", "KACHE_CACHE_DIR"):
                    environment.pop(name, None)
            result = subprocess.run([str(root / "scripts/linux-container.sh"), "echo", "hello"],
                                    env=environment, capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stdout.strip(), built)
            self.assertFalse(outer_cache.exists())
            environment["BUILT_IMAGE"] = "player-linux"
            result = subprocess.run([str(root / "scripts/linux-container.sh"), "echo", "hello"],
                                    env=environment, capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("docker build did not return an image ID", result.stderr)
            self.assertEqual(result.stdout, "")

    def test_runs_the_prepared_image_without_building(self):
        scratch = ROOT / ".work/tmp"
        scratch.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=scratch, prefix="linux-container-test-") as directory:
            root = Path(directory)
            (root / "scripts").mkdir()
            (root / "tools").mkdir()
            shutil.copy2(ROOT / "scripts/linux-container.sh", root / "scripts/linux-container.sh")
            shutil.copy2(ROOT / "scripts/file-gid.py", root / "scripts/file-gid.py")
            docker = root / "tools/docker"
            docker.write_text('''#!/bin/sh
case "$1" in
    build) exit 3 ;;
    image) [ "$5" = prepared ] || exit 1; printf '%s\\n' "$PREPARED_ID"; exit 0 ;;
    run) shift; printf '%s\\n' "$@"; exit 0 ;;
esac
exit 2
''')
            docker.chmod(0o755)
            prepared = "sha256:" + "c" * 64
            kache_store = root / "kache"
            environment = dict(os.environ, PATH=str(root / "tools") + os.pathsep + os.environ["PATH"],
                               PLAYER_LINUX_IMAGE="prepared", PREPARED_ID=prepared, PLAYER_ARM64_FIXTURE_BIN="",
                               RUSTC_WRAPPER="kache", KACHE_CACHE_DIR=str(kache_store))
            result = subprocess.run([str(root / "scripts/linux-container.sh"), "echo", "hello"],
                                    env=environment, capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            arguments = result.stdout.split()
            self.assertIn(f"{kache_store}:/kache", arguments)
            self.assertIn("RUSTC_WRAPPER=kache", arguments)
            self.assertLess(arguments.index(prepared), arguments.index("echo"))
            self.assertEqual(arguments[-1], "hello")
            self.assertTrue(kache_store.is_dir())
            for machine, platform, cargo_arch in (("x86_64", "amd64", "X86_64"), ("aarch64", "arm64", "AARCH64")):
                result = subprocess.run([str(root / "scripts/linux-container.sh"), "echo", "hello"],
                                        env=dict(environment, PLAYER_LINUX_ARCH=machine), capture_output=True, text=True)
                self.assertEqual(result.returncode, 0, result.stderr)
                arguments = result.stdout.split()
                self.assertEqual(arguments[arguments.index("--platform") + 1], f"linux/{platform}")
                self.assertIn(f"CARGO_TARGET_{cargo_arch}_UNKNOWN_LINUX_MUSL_LINKER=/work/docker/linux/musl-cc-wrap.sh",
                              arguments)
            fixtures = root / "fixture-tools"
            fixtures.mkdir()
            command = [str(root / "scripts/linux-container.sh"), "tests/run.sh", "fixtures"]
            arm = dict(environment, PLAYER_LINUX_ARCH="aarch64", PLAYER_ARM64_FIXTURE_BIN=str(fixtures))
            shutil.copy2(docker, fixtures / "ffmpeg")
            missing = subprocess.run(command, env=arm, capture_output=True, text=True)
            self.assertEqual(missing.returncode, 2)
            self.assertIn("PLAYER_ARM64_FIXTURE_BIN", missing.stderr)
            shutil.copy2(docker, fixtures / "ffprobe")
            mounted = subprocess.run(command, env=arm, capture_output=True, text=True)
            self.assertEqual(mounted.returncode, 0, mounted.stderr)
            self.assertIn(f"{fixtures.resolve()}:/opt/ffmpeg-fixtures/bin:ro", mounted.stdout.splitlines())
            wrong = subprocess.run(command, env=dict(arm, PLAYER_LINUX_ARCH="x86_64"), capture_output=True, text=True)
            self.assertEqual(wrong.returncode, 2)
            result = subprocess.run([str(root / "scripts/linux-container.sh"), "echo", "hello"],
                                    env=dict(environment, PLAYER_LINUX_ARCH="riscv64"), capture_output=True, text=True)
            self.assertEqual(result.returncode, 2)
            self.assertIn("unsupported Linux build architecture", result.stderr)


if __name__ == "__main__":
    unittest.main()
