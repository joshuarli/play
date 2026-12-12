#!/bin/sh
set -eu

ROOT=$(cd "$(dirname "$0")/.." && pwd)
DIST="$ROOT/dist"
NAME=player-x86_64-linux-musl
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

runtime=$(python3 -c 'import json, sys; pin = json.load(open(sys.argv[1])); print(pin["ffmpeg"] + "+" + pin["release"])' "$ROOT/ffmpeg-runtime.lock.json")
ffmpeg=${runtime%%+*}

rm -rf "$STAGE"
mkdir -p "$STAGE"
install -m 755 "$DIST/player" "$STAGE/player"
cat >"$STAGE/README" <<README
Player for Linux x86-64 on musl

It plays local files only, with vo=gpu-next over Vulkan and Wayland and ALSA
audio through Linux PCM device nodes. It links the shared FFmpeg runtime
from laputa-systems/ffmpeg-build:

FFmpeg runtime: $runtime

Install it from ffmpeg-runtime-$ffmpeg-x86_64-unknown-linux-musl.tar.xz
and put player in a bin/ directory whose sibling lib/ holds that runtime's
lib/ (the runtime's own bin/, or a prefix where lib links to it) that also
holds librust_fontconfig.so.5.0.2, built from laputa-systems/rust-fontconfig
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
The scheduler decodes video in software. --hwdec is accepted for compatibility
and hwdec-current reports no. VA-API decode paths are compiled in but are not
wired into the scheduler yet.
It does not load a user config or scripts. glibc systems cannot run it, and glibc
support is out of scope.

Run:  ./player FILE
Verify the download with:  sha256sum -c $NAME.tar.xz.sha256
README

mkdir -p "$DIST"
"$ROOT/scripts/package-linux.sh" "$STAGE" "$TARBALL"
(cd "$DIST" && sha256sum "$NAME.tar.xz" >"$NAME.tar.xz.sha256")

VERIFY="$ROOT/.work/tmp/release-linux-verify"
rm -rf "$VERIFY"
mkdir -p "$VERIFY/bin"
(cd "$DIST" && sha256sum -c "$NAME.tar.xz.sha256")
tar -xJf "$TARBALL" -C "$VERIFY/bin"
set -- "$VERIFY/bin/"*
[ "$#" -eq 2 ] && [ -f "$VERIFY/bin/README" ] && [ -f "$VERIFY/bin/player" ] || {
    printf 'error: unexpected tarball contents: %s\n' "$(ls "$VERIFY/bin")" >&2
    exit 1
}
cmp "$VERIFY/bin/player" "$DIST/player"
ln -s "$(readlink -f "$DIST/lib")" "$VERIFY/lib"
"$VERIFY/bin/player" --version | sed -n 1,3p
PLAYER="$VERIFY/bin/player" "$ROOT/scripts/audit-linux.sh" >/dev/null
printf 'release-linux: %s\n' "$TARBALL"
