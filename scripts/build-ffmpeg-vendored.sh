#!/bin/sh
set -eu

TARGET=${1:?usage: build-ffmpeg-vendored.sh TARGET}
ROOT=$(cd -- "$(dirname -- "$0")/.." >/dev/null && pwd)
SRC="$ROOT/vendor/ffmpeg"
WORK="$ROOT/.work/tmp/ffmpeg-vendored/$TARGET"
BUILD="$WORK/build"
DAV1D_PREFIX="$ROOT/.work/deps/dav1d-vendored/$TARGET"
PREFIX="$ROOT/.work/deps/ffmpeg-vendored/$TARGET"
DAV1D_COMMIT=12da134eb39c7889724a90286e8383312cc62d0e
DAV1D_SHA256=57670b70ffeb34e0a1583eca1c8c5f68ec8f70c3f0fd3419ad71286cf21476d7
DECKARD_COMMIT=31a051237911982f3ae045b5d26941ce8b323791
JOBS=${JOBS:-$(getconf _NPROCESSORS_ONLN 2>/dev/null || echo 4)}

case "$TARGET" in
aarch64-apple-darwin) HOST_OS=darwin ;;
x86_64-unknown-linux-musl) HOST_OS=linux ;;
*) printf 'error: unsupported target %s\n' "$TARGET" >&2; exit 1 ;;
esac

for tool in curl python3 patch; do
    command -v "$tool" >/dev/null || { printf 'error: %s is required\n' "$tool" >&2; exit 1; }
done

DECODERS=h264,hevc,vp9,mpeg4,mjpeg,png,libdav1d
PARSERS=aac,ac3,av1,flac,h264,hevc,mpeg4video,mpegaudio,opus,vorbis,vp9
DEMUXERS=mov,matroska,avi,mp3,flac,wav,ogg
PROTOCOLS=file,pipe,fd
BSFS=vp9_superframe_split
HWACCELS=h264_videotoolbox,hevc_videotoolbox
CFLAGS_EXTRA="-O2"
LDFLAGS_EXTRA=""
if [ "$HOST_OS" = linux ]; then
    DECODERS="$DECODERS,av1"
    HWACCELS=h264_vaapi,hevc_vaapi,vp9_vaapi,av1_vaapi
else
    CFLAGS_EXTRA="-O2 -mmacosx-version-min=${MACOSX_DEPLOYMENT_TARGET:-27.0}"
    LDFLAGS_EXTRA="-mmacosx-version-min=${MACOSX_DEPLOYMENT_TARGET:-27.0}"
fi

mkdir -p "$WORK" "$DAV1D_PREFIX/lib/pkgconfig" "$DAV1D_PREFIX/include/dav1d"

GLUON=$("$ROOT/scripts/fetch-gluon.sh" "$TARGET")
MESON=$GLUON/meson
NINJA=$GLUON/ninja
for tool in "$MESON" "$NINJA"; do
    test -x "$tool" || { printf 'error: %s is required\n' "$tool" >&2; exit 1; }
done

DAV1D_SRC="$WORK/dav1d-$DAV1D_COMMIT"
DAV1D_BUILD="$WORK/dav1d-build"
ARCHIVE="$WORK/dav1d-$DAV1D_COMMIT.tar.gz"
if [ ! -f "$ARCHIVE" ]; then
    curl -fsSL -o "$ARCHIVE.tmp" "https://code.videolan.org/videolan/dav1d/-/archive/$DAV1D_COMMIT/dav1d-$DAV1D_COMMIT.tar.gz"
    printf '%s  %s\n' "$DAV1D_SHA256" "$ARCHIVE.tmp" | sha256sum -c -
    mv "$ARCHIVE.tmp" "$ARCHIVE"
fi
if [ ! -d "$DAV1D_SRC" ]; then
    tar -xzf "$ARCHIVE" -C "$WORK"
    patch -d "$DAV1D_SRC" -p1 < "$SRC/patches/dav1d/0001-packed-2d-scan-descriptors.patch"
    GIT_CEILING_DIRECTORIES="$WORK" git -C "$DAV1D_SRC" init -q
    GIT_CEILING_DIRECTORIES="$WORK" git -C "$DAV1D_SRC" add -A
    GIT_CEILING_DIRECTORIES="$WORK" git -C "$DAV1D_SRC" -c user.email=play@localhost -c user.name=play commit -qm dav1d
    GIT_CEILING_DIRECTORIES="$WORK" git -C "$DAV1D_SRC" tag v1.5.5
fi

set -- --prefix="$DAV1D_PREFIX" --default-library=static -Db_ndebug=true -Dbuildtype=release \
    -Denable_tools=false -Denable_tests=false -Dbitdepths=8,16
case "$TARGET" in
x86_64-*) command -v nasm >/dev/null || set -- "$@" -Denable_asm=false ;;
esac
# The pinned meson fork omits the source root from include paths and writes the
# raw git describe output into vcs_version.h; supply both from here.
rm -rf "$DAV1D_BUILD" "$DAV1D_PREFIX"
CFLAGS="-I$DAV1D_SRC -I$DAV1D_SRC/include -I$DAV1D_BUILD" "$MESON" setup "$DAV1D_BUILD" "$DAV1D_SRC" "$@"
python3 - "$DAV1D_BUILD/build.ninja" <<'PY'
import pathlib, sys
p = pathlib.Path(sys.argv[1])
lines = p.read_text().splitlines()
out = []
for line in lines:
    if "--capture include/vcs_version.h" in line:
        out.append("  COMMAND = printf '%s" + chr(92) + "n' '#define DAV1D_VERSION \"1.5.5\"' > include/vcs_version.h")
    else:
        out.append(line)
p.write_text("\n".join(out) + "\n")
PY
"$NINJA" -C "$DAV1D_BUILD" src/libdav1d.a src/libdav1d_bitdepth_8.a src/libdav1d_bitdepth_16.a
"$MESON" install -C "$DAV1D_BUILD" --no-rebuild
# The pinned meson installs only the core objects; merge the per-bitdepth
# archives it leaves behind into the installed library.
if [ "$HOST_OS" = darwin ]; then
    libtool -static -o "$DAV1D_PREFIX/lib/libdav1d.a" \
        "$DAV1D_BUILD/src/libdav1d.a" \
        "$DAV1D_BUILD/src/libdav1d_bitdepth_8.a" \
        "$DAV1D_BUILD/src/libdav1d_bitdepth_16.a"
else
    printf 'CREATE %s/lib/libdav1d.a\nADDLIB %s/src/libdav1d.a\nADDLIB %s/src/libdav1d_bitdepth_8.a\nADDLIB %s/src/libdav1d_bitdepth_16.a\nSAVE\nEND\n' \
        "$DAV1D_PREFIX" "$DAV1D_BUILD" "$DAV1D_BUILD" "$DAV1D_BUILD" | ar -M
fi

rm -rf "$BUILD" "$PREFIX"
mkdir -p "$BUILD"
if [ "$HOST_OS" = linux ]; then
    PLATFORM_FLAGS="--enable-vaapi --enable-libdrm"
else
    PLATFORM_FLAGS="--enable-videotoolbox --install-name-dir=@rpath"
fi
CONFIGURE_ARGS="--prefix=$PREFIX --enable-shared --disable-static --disable-programs --disable-doc --disable-network --disable-everything --enable-decoder=$DECODERS --enable-parser=$PARSERS --enable-demuxer=$DEMUXERS --enable-protocol=$PROTOCOLS --enable-hwaccel=$HWACCELS --enable-bsf=$BSFS --enable-libdav1d --enable-zlib --disable-autodetect $PLATFORM_FLAGS --extra-cflags=$CFLAGS_EXTRA -I$DAV1D_PREFIX/include --extra-ldflags=$LDFLAGS_EXTRA -L$DAV1D_PREFIX/lib"
printf '%s\n' "vendored FFmpeg configure: $CONFIGURE_ARGS" > "$WORK/configure.args"
set -- --prefix="$PREFIX" --enable-shared --disable-static --disable-programs --disable-doc \
    --disable-network --disable-everything \
    --enable-decoder="$DECODERS" --enable-parser="$PARSERS" \
    --enable-demuxer="$DEMUXERS" --enable-protocol="$PROTOCOLS" --enable-hwaccel="$HWACCELS" --enable-bsf="$BSFS" \
    --enable-libdav1d --enable-zlib --disable-autodetect
if [ "$HOST_OS" = linux ]; then
    set -- "$@" --enable-vaapi --enable-libdrm
else
    set -- "$@" --enable-videotoolbox --install-name-dir=@rpath
fi
(cd "$BUILD" && PKG_CONFIG_LIBDIR="$DAV1D_PREFIX/lib/pkgconfig" sh "$SRC/configure" "$@" \
    --extra-cflags="$CFLAGS_EXTRA -I$DAV1D_PREFIX/include" \
    --extra-ldflags="$LDFLAGS_EXTRA -L$DAV1D_PREFIX/lib")
make -C "$BUILD" -j"$JOBS"
make -C "$BUILD" install

python3 - "$ROOT" "$TARGET" "$HOST_OS" "$PREFIX" "$DECODERS" "$PARSERS" "$DEMUXERS" "$PROTOCOLS" "$HWACCELS" "$CONFIGURE_ARGS" "$DECKARD_COMMIT" "$BSFS" <<'PY'
import hashlib, json, pathlib, subprocess, sys

ROOT = pathlib.Path(sys.argv[1])
TARGET, HOST_OS = sys.argv[2], sys.argv[3]
PREFIX = pathlib.Path(sys.argv[4])

def split_csv(value):
    return [item for item in value.split(",") if item]

libraries = {}
for name in ("libavformat", "libavcodec", "libavutil", "libswscale"):
    ext = "dylib" if HOST_OS == "darwin" else "so"
    real = None
    for candidate in sorted((PREFIX / "lib").glob(f"{name}.*")):
        if candidate.is_file() and not candidate.is_symlink():
            real = candidate
            break
    if real is None:
        sys.exit(f"build-ffmpeg-vendored: no installed {name} library")
    if HOST_OS == "darwin":
        out = subprocess.run(["otool", "-D", str(real)], capture_output=True, text=True, check=True).stdout
        identity = [line.strip() for line in out.splitlines() if line.strip()][-1]
        key = "install_name"
    else:
        parts = real.name.split(".")
        identity = ".".join(parts[:3]) if parts[1] == "so" else real.name
        key = "soname"
    libraries[name] = {
        "file": f"lib/{real.name}",
        "links": [f"lib/{p.name}" for p in sorted((PREFIX / "lib").glob(f"{name}.*")) if p.is_symlink()],
        "sha256": hashlib.sha256(real.read_bytes()).hexdigest(),
        key: identity,
    }

manifest = {
    "contract": 2,
    "profile": "vendored",
    "target": TARGET,
    "sources": {
        "ffmpeg": {"version": "9.1", "url": "vendor/ffmpeg (timsoret/deckard-ffmpeg)"},
        "dav1d": {"version": "1.5.5", "commit": "12da134eb39c7889724a90286e8383312cc62d0e"},
    },
    "producer": {"repository": "play (vendor/ffmpeg)", "commit": sys.argv[11]},
    "release": {"archive": f"ffmpeg-vendored-9.1-{TARGET}.tar.xz"},
    "libraries": libraries,
    "components": {
        "decoders": split_csv(sys.argv[5]),
        "parsers": split_csv(sys.argv[6]),
        "demuxers": split_csv(sys.argv[7]),
        "muxers": [],
        "encoders": [],
        "bsfs": split_csv(sys.argv[12]),
        "filters": [],
        "hwaccels": split_csv(sys.argv[9]),
        "protocols": split_csv(sys.argv[8]),
        "indevs": [],
        "outdevs": [],
    },
    "configure": sys.argv[10],
    "license": "LGPL version 2.1 or later",
    "external_libraries": ["dav1d"],
    "bundled_dependencies": ["dav1d"],
}
path = PREFIX / "share/ffmpeg-build/manifest.json"
path.parent.mkdir(parents=True, exist_ok=True)
path.write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n")
print(f"vendored FFmpeg manifest: {path}")
PY
printf 'vendored FFmpeg installed: %s\n' "$PREFIX"
