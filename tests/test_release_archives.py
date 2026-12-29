import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[1]


LINUX_NOTICES = (
    "FFmpeg-COPYING.LGPLv2.1",
    "dav1d-COPYING",
    "libdrm-NOTICES",
    "libva-COPYING",
    "rust-fontconfig-LICENSE",
    "zlib-LICENSE",
)


class ReleaseArchiveTest(unittest.TestCase):
    def test_linux_notice_pins_cover_bundled_libraries(self) -> None:
        lines = (ROOT / "scripts/linux-notices.sha256").read_text().splitlines()
        for line in lines:
            self.assertRegex(line, r"^[0-9a-f]{64}  [\w.-]+$")
        self.assertCountEqual([line.split()[1] for line in lines], LINUX_NOTICES)
        ffmpeg = (ROOT / "vendor/ffmpeg/COPYING.LGPLv2.1").read_bytes()
        self.assertIn(f"{hashlib.sha256(ffmpeg).hexdigest()}  FFmpeg-COPYING.LGPLv2.1", lines)

    @unittest.skipUnless(sys.platform.startswith("linux"), "requires Linux")
    def test_linux_release_checks_notices_and_propagates_version_failure(self) -> None:
        for machine in ("x86_64", "aarch64"):
            with self.subTest(machine=machine):
                self.check_linux_release_failure(machine)

    def check_linux_release_failure(self, machine: str) -> None:
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            scripts = root / "scripts"
            scripts.mkdir()
            dist = root / "dist"
            (dist / "lib").mkdir(parents=True)
            sdk = root / "pkgconfig"
            sdk.mkdir()
            (sdk / "libavcodec.pc").write_text("prefix=/work/.work/deps/ffmpeg-runtime")
            (dist / "lib/pkgconfig").symlink_to(sdk)
            (root / "libavcodec.so.63").write_bytes(b"decoder")
            (dist / "lib/libavcodec.so.63").symlink_to(root / "libavcodec.so.63")
            manifest = root / f".work/deps/ffmpeg-runtime/{machine}-unknown-linux-musl/share/ffmpeg-build/manifest.json"
            manifest.parent.mkdir(parents=True)
            manifest.write_text(
                '{"sources":{"ffmpeg":{"version":"9.1","commit":"test"}}}'
            )
            licenses = manifest.parent / "licenses"
            licenses.mkdir()
            font = root / f".work/deps/rust-fontconfig/{machine}-unknown-linux-musl/share/licenses/rust-fontconfig"
            font.mkdir(parents=True)
            notices = {name: f"notice for {name}".encode() for name in LINUX_NOTICES}
            for name, content in notices.items():
                path = font / "LICENSE" if name == "rust-fontconfig-LICENSE" else licenses / name
                path.write_bytes(content)
            (scripts / "linux-notices.sha256").write_text("".join(
                f"{hashlib.sha256(content).hexdigest()}  {name}\n"
                for name, content in notices.items()
            ))
            shutil.copy(ROOT / "scripts/release-linux.sh", scripts)
            scripts_to_stub = {
                scripts / "uname": f'[ "$1" = -m ] || exit 1; echo {machine}',
                scripts / "build-linux.sh": "exit 0",
                scripts / "audit-linux.sh": 'printf "audit %s\\n" "${PLAYER:-initial}"',
                scripts / "package-linux.sh": 'tar -cJf "$2" -C "$1" README bin lib licenses',
                scripts / "apk": (
                    "printf '%s-1 installed\\n' musl zlib vulkan-loader "
                    "wayland-libs-client fontconfig harfbuzz freetype"
                ),
                dist / "player": (
                    '[ "$1" = --version ] || exit 99\n'
                    "printf 'version banner\\n'\n"
                    "exit 42"
                ),
            }
            for path, body in scripts_to_stub.items():
                path.write_text(f"#!/bin/sh\n{body}\n")
                path.chmod(0o755)

            def release() -> subprocess.CompletedProcess[str]:
                return subprocess.run(
                    ["sh", str(scripts / "release-linux.sh")],
                    env={**os.environ, "PATH": f"{scripts}{os.pathsep}{os.environ['PATH']}"},
                    capture_output=True,
                    text=True,
                )

            result = release()
            self.assertIn("tar.xz: OK", result.stdout)
            with tarfile.open(dist / f"player-{machine}-linux-musl.tar.xz", "r:xz") as archive:
                self.assertEqual([name for name in archive.getnames() if name.startswith("lib/")],
                                 ["lib/libavcodec.so.63"])
                self.assertTrue(archive.getmember("lib/libavcodec.so.63").isfile())
                for name, content in notices.items():
                    member = archive.getmember(f"licenses/{name}")
                    self.assertTrue(member.isfile())
                    stream = archive.extractfile(member)
                    if stream is None:
                        self.fail(f"Missing notice data for {name}")
                    with stream:
                        self.assertEqual(stream.read(), content)
            self.assertEqual(result.returncode, 42, (result.stdout, result.stderr))

            (scripts / "package-linux.sh").write_text(
                '#!/bin/sh\nrm "$1/licenses/libva-COPYING"\ntar -cJf "$2" -C "$1" README bin lib licenses\n'
            )
            incomplete = release()
            self.assertIn("tar.xz: OK", incomplete.stdout)
            self.assertIn("libva-COPYING: FAILED", incomplete.stdout)
            self.assertEqual(incomplete.returncode, 1)

            (licenses / "libdrm-NOTICES").write_bytes(notices["dav1d-COPYING"])
            swapped = release()
            self.assertNotIn("tar.xz: OK", swapped.stdout)
            self.assertIn("libdrm-NOTICES: FAILED", swapped.stdout)
            self.assertEqual(swapped.returncode, 1)

    def test_archive_is_sorted_and_reproducible(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            if sys.platform == "darwin":
                stage = root / "Player.app"
                (stage / "Contents").mkdir(parents=True)
                (stage / "Contents" / "player").write_text("player")
                (stage / "Contents" / "player").chmod(0o755)
                (stage / "Contents" / "link").symlink_to("player")
                script = "package-macos.sh"
                executable = "Player.app/Contents/player"
                link = "Player.app/Contents/link"
                expected = ["Player.app", "Player.app/Contents", link, executable]
            elif sys.platform.startswith("linux"):
                stage = root / "stage"
                (stage / "bin").mkdir(parents=True)
                (stage / "lib").mkdir()
                (stage / "licenses").mkdir()
                (stage / "README").write_text("readme")
                (stage / "bin" / "player").write_text("player")
                (stage / "bin" / "player").chmod(0o755)
                (stage / "lib" / "libavformat.so.63").write_text("ffmpeg")
                (stage / "licenses" / "FFmpeg-COPYING.LGPLv2.1").write_text("lgpl")
                script = "package-linux.sh"
                executable = "bin/player"
                link = None
                expected = ["README", "bin", "bin/player", "lib", "lib/libavformat.so.63",
                            "licenses", "licenses/FFmpeg-COPYING.LGPLv2.1"]
            else:
                self.skipTest("requires macOS or Linux")
            archive = root / "release.tar.xz"
            command = [str(ROOT / "scripts" / script), str(stage), str(archive)]
            subprocess.run(command, check=True)
            first = archive.read_bytes()
            os.utime(stage, None)
            if sys.platform.startswith("linux"):
                (stage / "bin").chmod(0o2700)
                (stage / "lib").chmod(0o2775)
                (stage / "README").chmod(0o600)
                (stage / executable).chmod(0o700)
            subprocess.run(command, check=True)
            self.assertEqual(first, archive.read_bytes())
            with tarfile.open(archive, "r:xz") as tar:
                members = tar.getmembers()
                names = [member.name for member in members]
                self.assertEqual(names, expected)
                self.assertEqual(names, sorted(names))
                self.assertTrue(all((m.uid, m.gid, m.mtime) == (0, 0, 0) for m in members))
                self.assertEqual(tar.getmember(executable).mode, 0o755)
                if sys.platform.startswith("linux"):
                    self.assertEqual(tar.getmember("lib").mode, 0o755)
                    self.assertEqual(tar.getmember("bin").mode, 0o755)
                    self.assertEqual(tar.getmember("README").mode, 0o644)
                if link:
                    self.assertTrue(tar.getmember(link).issym())
                    self.assertEqual(tar.getmember(link).linkname, "player")


if __name__ == "__main__":
    unittest.main()
