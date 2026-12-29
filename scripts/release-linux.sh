#!/bin/sh
set -eu

ROOT=$(cd "$(dirname "$0")/.." && pwd)
DIST="$ROOT/dist"
machine=$(uname -m)
NAME=player-$machine-linux-musl
TARBALL="$DIST/$NAME.tar.xz"
STAGE="$ROOT/.work/tmp/release-linux"

"$ROOT/scripts/build-linux.sh"
"$ROOT/scripts/audit-linux.sh"

installed_packages=$(apk list -I 2>/dev/null)
runtime_packages=$(printf '%s\n' "$installed_packages" |
    awk '$1 ~ /^(musl|zlib|vulkan-loader|wayland-libs-client|fontconfig|harfbuzz|freetype)-[0-9]/ {print "  " $1}')
runtime_packages=$(printf '%s\n' "$runtime_packages" | sort)
[ "$(printf '%s\n' "$runtime_packages" | wc -l)" -eq 7 ] || {
    printf 'error: expected seven runtime packages, found:\n%s\n' "$runtime_packages" >&2
    exit 1
}

runtime=$(python3 -c 'import json, sys; m = json.load(open(sys.argv[1])); print(m["sources"]["ffmpeg"]["version"] + "+vendored-" + m["sources"]["ffmpeg"]["commit"])' "$ROOT/.work/deps/ffmpeg-runtime/$machine-unknown-linux-musl/share/ffmpeg-build/manifest.json")

rm -rf "$STAGE"
mkdir -p "$STAGE/bin" "$STAGE/lib"
install -m 755 "$DIST/player" "$STAGE/bin/player"
install -m 755 "$DIST"/lib/lib*.so* "$STAGE/lib/"
mkdir "$STAGE/licenses"
install -m 644 "$ROOT/.work/deps/ffmpeg-runtime/$machine-unknown-linux-musl/share/ffmpeg-build/licenses/"* "$STAGE/licenses/"
fontconfig=${RUST_FONTCONFIG_PREFIX:-$ROOT/.work/deps/rust-fontconfig/$machine-unknown-linux-musl}
install -m 644 "$fontconfig/share/licenses/rust-fontconfig/LICENSE" "$STAGE/licenses/rust-fontconfig-LICENSE"
(cd "$STAGE/licenses" && sha256sum -c "$ROOT/scripts/linux-notices.sha256")
cat >"$STAGE/README" <<README
Player for Linux $machine on musl

It plays local files only, with vo=gpu-next over Vulkan and Wayland and ALSA
audio through Linux PCM device nodes. It links the vendored FFmpeg runtime
built from this repository's stripped Deckard-derived FFmpeg 9.1 tree (LGPL),
bundled under lib/:

FFmpeg runtime: $runtime

The lib/ directory in this archive holds that runtime's libraries
(libavformat, libavcodec, libavutil, libswscale, plus bundled libva and
libdrm) and librust_fontconfig.so.5.0.2, built from laputa-systems/rust-fontconfig
tag v5.0.2-laputa.2 (on Laputa it is the system rust-fontconfig package).
player finds the libraries through RUNPATH \$ORIGIN/../lib; a symlink to player
elsewhere on PATH works.

It needs a musl system (such as Alpine) with these packages, built against
these versions:

$runtime_packages

It also needs a Vulkan driver for your GPU (for example mesa-vulkan-intel,
mesa-vulkan-ati, or mesa-vulkan-swrast), a Wayland compositor, and a
fontconfig configuration (/etc/fonts/fonts.conf) with a font such as font-dejavu for subtitles and
the on-screen controller.
Video decode uses VA-API when a DRM render node is present (--hwdec=auto is
the default on Linux, and hwdec-current reports vaapi); decoding falls back
to software when VA-API is unavailable. Decoded hardware frames are
transferred to host memory for presentation; zero-copy presentation is not
yet wired up. License texts for the bundled libraries are under licenses/.
It does not load a user config or scripts. glibc systems cannot run it, and glibc
support is out of scope.

Run:  ./bin/player FILE
Verify the download with:  sha256sum -c $NAME.tar.xz.sha256
README

mkdir -p "$DIST"
"$ROOT/scripts/package-linux.sh" "$STAGE" "$TARBALL"
(cd "$DIST" && sha256sum "$NAME.tar.xz" >"$NAME.tar.xz.sha256")

VERIFY="$ROOT/.work/tmp/release-linux-verify"
rm -rf "$VERIFY"
mkdir -p "$VERIFY"
(cd "$DIST" && sha256sum -c "$NAME.tar.xz.sha256")
tar -xJf "$TARBALL" -C "$VERIFY"
[ "$(ls "$VERIFY" | sort | tr '\n' ' ')" = "README bin lib licenses " ] || {
    printf 'error: unexpected tarball contents: %s\n' "$(ls "$VERIFY")" >&2
    exit 1
}
(cd "$VERIFY/licenses" && sha256sum -c "$ROOT/scripts/linux-notices.sha256")
cmp "$VERIFY/bin/player" "$DIST/player"
version=$("$VERIFY/bin/player" --version)
printf '%s\n' "$version" | sed -n 1,3p
PLAYER="$VERIFY/bin/player" "$ROOT/scripts/audit-linux.sh" >/dev/null
printf 'release-linux: %s\n' "$TARBALL"
