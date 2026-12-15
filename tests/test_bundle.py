import contextlib
import hashlib
import json
import os
from pathlib import Path
import plistlib
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[1]


class BundleTest(unittest.TestCase):
    def test_bundle_preserves_dependencies_and_replaces_generated_linux_layout(self):
        scratch = ROOT / ".work/tmp"
        scratch.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=scratch, prefix="bundle-test-") as directory:
            root = Path(directory)
            tools = root / "tools"
            tools.mkdir()
            self.executable(tools / "otool", '''#!/bin/sh
printf '%s:\\n' "$2"
case "$1:$2" in
  -L:*/Contents/MacOS/player)
    printf '\\t@rpath/libvulkan.1.dylib (compatibility version 1.0.0, current version 1.0.0)\\n'
    printf '\\t@rpath/libavformat.63.dylib (compatibility version 63.0.0, current version 63.0.0)\\n'
    printf '\\t@rpath/libavcodec.63.dylib (compatibility version 63.0.0, current version 63.0.0)\\n'
    printf '\\t@rpath/libavutil.61.dylib (compatibility version 61.0.0, current version 61.0.0)\\n'
    printf '\\t@rpath/libswscale.10.dylib (compatibility version 10.0.0, current version 10.0.0)\\n' ;;
esac
''')
            self.executable(tools / "strip", '''#!/usr/bin/python3
import os, stat, sys
path = sys.argv[-1]
if not os.stat(path).st_mode & stat.S_IWUSR:
    sys.exit('strip: output is not writable')
with open(path, 'ab') as output:
    output.write(b'stripped')
''')
            self.executable(tools / "lipo", '''#!/usr/bin/python3
import shutil, sys
shutil.copyfile(sys.argv[3], sys.argv[5])
''')
            for name in ("install_name_tool", "codesign"):
                self.executable(tools / name, "#!/bin/sh\nexit 0\n")
            self.executable(tools / "git", "#!/bin/sh\nprintf 'fixture\\n'\n")
            app = root / "crates/player-app"
            app.mkdir(parents=True)
            (app / "Cargo.toml").write_text('[package]\nversion = "1.0.0"\n')
            binary = root / "target/dist/player"
            binary.parent.mkdir(parents=True)
            binary.write_bytes(b"player")
            binary.chmod(0o755)
            prefix = root / ".work/deps/release"
            library = prefix / "lib/libvulkan.1.dylib"
            library.parent.mkdir(parents=True)
            library.write_bytes(b"vulkan")
            library.chmod(0o444)
            (library.parent / "libMoltenVK.dylib").write_bytes(b"moltenvk")
            icd = prefix / "share/vulkan/icd.d/MoltenVK_icd.json"
            icd.parent.mkdir(parents=True)
            icd.write_text(json.dumps({"ICD": {"library_path": "original"}}))
            manifest = root / ".work/deps/ffmpeg-runtime/aarch64-apple-darwin/share/ffmpeg-build/manifest.json"
            manifest.parent.mkdir(parents=True)
            manifest.write_text(json.dumps({
                "sources": {"ffmpeg": {"version": "9.1", "commit": "fixture"}},
                "producer": {"commit": "playrev"},
                "libraries": {
                    "libavformat": {"install_name": "@rpath/libavformat.63.dylib"},
                    "libavcodec": {"install_name": "@rpath/libavcodec.63.dylib"},
                    "libavutil": {"install_name": "@rpath/libavutil.61.dylib"},
                    "libswscale": {"install_name": "@rpath/libswscale.10.dylib"},
                },
            }))
            runtime_lib = root / ".work/deps/ffmpeg-runtime/aarch64-apple-darwin/lib"
            runtime_lib.mkdir(parents=True)
            for name in ("libavformat.63.dylib", "libavcodec.63.dylib", "libavutil.61.dylib", "libswscale.10.dylib"):
                (runtime_lib / name).write_bytes(name.encode())
            linux_runtime = root / ".work/deps/ffmpeg-runtime/x86_64-unknown-linux-musl/lib"
            linux_runtime.mkdir(parents=True)
            (linux_runtime / "libavcodec.so.63").write_bytes(b"linux ffmpeg")
            linux_fontconfig = root / ".work/deps/rust-fontconfig/x86_64-unknown-linux-musl/lib"
            linux_fontconfig.mkdir(parents=True)
            (linux_fontconfig / "librust_fontconfig.so.5.0.2").write_bytes(b"linux fontconfig")
            linux_lib = root / "dist/lib"
            linux_lib.mkdir(parents=True)
            for source in (linux_runtime / "libavcodec.so.63", linux_fontconfig / "librust_fontconfig.so.5.0.2"):
                (linux_lib / source.name).symlink_to(os.path.relpath(source, linux_lib))
            environment = dict(os.environ, PATH=str(tools) + os.pathsep + os.environ["PATH"])
            environment.pop("FFMPEG_PREFIX", None)
            result = subprocess.run(["python3", str(ROOT / "scripts/bundle.py"), str(root)],
                                    env=environment, capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            bundled = root / "dist/Player.app/Contents/Frameworks/libvulkan.1.dylib"
            self.assertEqual(bundled.read_bytes(), b"vulkanstripped")
            self.assertEqual(bundled.stat().st_mode & 0o777, 0o444)
            self.assertEqual(library.read_bytes(), b"vulkan")
            self.assertEqual(library.stat().st_mode & 0o777, 0o444)
            self.assertFalse(linux_lib.exists())
            for name in ("libavformat.63.dylib", "libavcodec.63.dylib", "libavutil.61.dylib", "libswscale.10.dylib"):
                bundled_ffmpeg = root / "dist/Player.app/Contents/Frameworks" / name
                self.assertTrue(bundled_ffmpeg.is_file(), name)
            self.assertEqual((linux_runtime / "libavcodec.so.63").read_bytes(), b"linux ffmpeg")
            self.assertEqual((linux_fontconfig / "librust_fontconfig.so.5.0.2").read_bytes(), b"linux fontconfig")
            linux_lib.mkdir()
            unrelated = linux_lib / "unrelated"
            unrelated.write_text("keep")
            result = subprocess.run(["python3", str(ROOT / "scripts/bundle.py"), str(root)],
                                    env=environment, capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(unrelated.read_text(), "keep")
            unrelated.unlink()
            for source in (linux_runtime / "libavcodec.so.63", linux_fontconfig / "librust_fontconfig.so.5.0.2"):
                (linux_lib / source.name).symlink_to(os.path.relpath(source, linux_lib))
            extra = linux_lib / "unrelated-link"
            extra.symlink_to(library)
            result = subprocess.run(["python3", str(ROOT / "scripts/bundle.py"), str(root)],
                                    env=environment, capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertTrue(extra.is_symlink())
            self.assertTrue((linux_lib / "libavcodec.so.63").is_symlink())
            self.assertEqual(library.read_bytes(), b"vulkan")

    def test_bundle_rewrites_install_names_rpaths_and_metadata(self):
        with self.fixture() as (root, environment, log):
            result = self.bundle(root, environment)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            contents = root / "dist/Player.app/Contents"
            executable = contents / "MacOS/player"
            vulkan = contents / "Frameworks/libvulkan.1.dylib"
            dep = contents / "Frameworks/libdep.dylib"
            prefix = root / ".work/deps/release/lib"
            calls = [line.split(" ", 1) for line in log.read_text().splitlines()]
            ffmpeg_names = ("libavformat.63.dylib", "libavcodec.63.dylib", "libavutil.61.dylib", "libswscale.10.dylib")
            install_calls = [args for tool, args in calls if tool == "install_name_tool"]
            self.assertEqual(
                {args for args in install_calls if any(name in args for name in ffmpeg_names)},
                {f"-id @rpath/{name} {contents / 'Frameworks' / name}" for name in ffmpeg_names},
            )
            self.assertEqual([args for args in install_calls if not any(name in args for name in ffmpeg_names)], [
                f"-change {prefix}/libvulkan.1.dylib @rpath/libvulkan.1.dylib {executable}",
                f"-id @rpath/libvulkan.1.dylib {vulkan}",
                f"-change @loader_path/libdep.dylib @rpath/libdep.dylib {vulkan}",
                f"-id @rpath/libdep.dylib {dep}",
                f"-delete_rpath /build/lib {executable}",
                f"-add_rpath @executable_path/../Frameworks {executable}",
            ])
            self.assertEqual(
                sorted(args for tool, args in calls if tool == "codesign"),
                sorted([f"--force --sign - {path}" for path in (
                    executable, vulkan, dep, contents / "Frameworks/libMoltenVK.dylib",
                    *[contents / "Frameworks" / name for name in ffmpeg_names],
                )] + [f"--force --deep --sign - {root / 'dist/Player.app'}"]),
            )
            self.assertEqual(result.stdout.splitlines()[-1],
                             "frameworks: libavcodec.63.dylib, libavformat.63.dylib, libavutil.61.dylib, "
                             "libdep.dylib, libswscale.10.dylib, libvulkan.1.dylib")
            with open(contents / "Info.plist", "rb") as handle:
                info = plistlib.load(handle)
            self.assertEqual(
                {key: info[key] for key in ("CFBundleExecutable", "CFBundleShortVersionString", "CFBundleVersion", "PlayerFFmpegRuntime")},
                {"CFBundleExecutable": "player", "CFBundleShortVersionString": "1.0.0", "CFBundleVersion": "1.0.0", "PlayerFFmpegRuntime": "9.1+vendored-fixture"},
            )
            icd = json.loads((contents / "Resources/vulkan/icd.d/MoltenVK_icd.json").read_text())
            self.assertEqual(icd, {"ICD": {"library_path": "../../../Frameworks/libMoltenVK.dylib"}})
            stamp = json.loads((contents / "Resources/build.json").read_text())
            self.assertEqual(stamp, {"release_binary_sha256": hashlib.sha256(b"player").hexdigest(), "revision": "fixture"})
            self.assertFalse((root / "dist/lib").exists())

    def test_bundle_refuses_homebrew_and_unpinned_ffmpeg_links(self):
        for extra, message in (
            ("/opt/homebrew/lib/libz.1.dylib", "Homebrew dependency in"),
            ("/usr/local/lib/libavcodec.62.dylib", "'/usr/local/lib/libavcodec.62.dylib', '@rpath/libavcodec.63.dylib'"),
        ):
            with self.subTest(extra=extra), self.fixture() as (root, environment, log):
                result = self.bundle(root, dict(environment, FAKE_EXTRA_DEP=extra))
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(message, result.stderr)
                self.assertNotIn("install_name_tool", log.read_text() if log.exists() else "")

    @contextlib.contextmanager
    def fixture(self):
        scratch = ROOT / ".work/tmp"
        scratch.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=scratch, prefix="bundle-test-") as directory:
            root = Path(directory)
            tools = root / "tools"
            tools.mkdir()
            log = root / "tools.log"
            self.executable(tools / "otool", '''#!/bin/sh
printf '%s:\n' "$2"
case "$1:$2" in
  -L:*/Contents/MacOS/player)
    printf '\t%s/libvulkan.1.dylib (compatibility version 1.0.0, current version 1.0.0)\n' "$FAKE_PREFIX_LIB"
    printf '\t@rpath/libavformat.63.dylib (compatibility version 63.0.0, current version 63.0.0)\n'
    printf '\t@rpath/libavcodec.63.dylib (compatibility version 63.0.0, current version 63.0.0)\n'
    printf '\t@rpath/libavutil.61.dylib (compatibility version 61.0.0, current version 61.0.0)\n'
    printf '\t@rpath/libswscale.10.dylib (compatibility version 10.0.0, current version 10.0.0)\n'
    printf '\t/usr/lib/libSystem.B.dylib (compatibility version 1.0.0, current version 1.0.0)\n'
    if [ -n "$FAKE_EXTRA_DEP" ]; then printf '\t%s (compatibility version 1.0.0, current version 1.0.0)\n' "$FAKE_EXTRA_DEP"; fi ;;
  -L:*/libvulkan.1.dylib) printf '\t@loader_path/libdep.dylib (compatibility version 1.0.0, current version 1.0.0)\n' ;;
  -l:*/Contents/MacOS/player)
    printf 'Load command 12\n          cmd LC_RPATH\n      cmdsize 32\n         path /build/lib (offset 12)\n'
    printf 'Load command 13\n          cmd LC_RPATH\n      cmdsize 40\n         path @loader_path/../lib (offset 12)\n' ;;
esac
''')
            for name in ("install_name_tool", "codesign"):
                self.executable(tools / name, f'#!/bin/sh\nprintf "%s %s\\n" {name} "$*" >> "{log}"\n')
            self.executable(tools / "strip", "#!/bin/sh\nexit 0\n")
            self.executable(tools / "lipo", '''#!/usr/bin/python3
import shutil, sys
shutil.copyfile(sys.argv[3], sys.argv[5])
''')
            self.executable(tools / "git", "#!/bin/sh\nprintf 'fixture\\n'\n")
            app = root / "crates/player-app"
            app.mkdir(parents=True)
            (app / "Cargo.toml").write_text('[package]\nname = "player-app"\nversion = "1.0.0"\n')
            binary = root / "target/dist/player"
            binary.parent.mkdir(parents=True)
            binary.write_bytes(b"player")
            binary.chmod(0o755)
            lib = root / ".work/deps/release/lib"
            lib.mkdir(parents=True)
            for name in ("libvulkan.1.dylib", "libdep.dylib", "libMoltenVK.dylib"):
                (lib / name).write_bytes(name.encode())
            icd = root / ".work/deps/release/share/vulkan/icd.d/MoltenVK_icd.json"
            icd.parent.mkdir(parents=True)
            icd.write_text(json.dumps({"ICD": {"library_path": "original"}}))
            manifest = root / ".work/deps/ffmpeg-runtime/aarch64-apple-darwin/share/ffmpeg-build/manifest.json"
            manifest.parent.mkdir(parents=True)
            manifest.write_text(json.dumps({
                "sources": {"ffmpeg": {"version": "9.1", "commit": "fixture"}},
                "producer": {"commit": "playrev"},
                "libraries": {
                    "libavformat": {"install_name": "@rpath/libavformat.63.dylib"},
                    "libavcodec": {"install_name": "@rpath/libavcodec.63.dylib"},
                    "libavutil": {"install_name": "@rpath/libavutil.61.dylib"},
                    "libswscale": {"install_name": "@rpath/libswscale.10.dylib"},
                },
            }))
            runtime_lib = root / ".work/deps/ffmpeg-runtime/aarch64-apple-darwin/lib"
            runtime_lib.mkdir(parents=True)
            for name in ("libavformat.63.dylib", "libavcodec.63.dylib", "libavutil.61.dylib", "libswscale.10.dylib"):
                (runtime_lib / name).write_bytes(name.encode())
            environment = dict(os.environ, PATH=str(tools) + os.pathsep + os.environ["PATH"], FAKE_PREFIX_LIB=str(lib))
            environment.pop("FFMPEG_PREFIX", None)
            environment.pop("FAKE_EXTRA_DEP", None)
            yield root, environment, log

    @staticmethod
    def bundle(root, environment):
        return subprocess.run(["python3", str(ROOT / "scripts/bundle.py"), str(root)],
                              env=environment, capture_output=True, text=True)

    @staticmethod
    def executable(path, contents):
        path.write_text(contents)
        path.chmod(0o755)


if __name__ == "__main__":
    unittest.main()
