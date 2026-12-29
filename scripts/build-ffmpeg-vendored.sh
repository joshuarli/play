#!/bin/sh
set -eu

TARGET=${1:?usage: build-ffmpeg-vendored.sh TARGET}
if [ "$TARGET" = native-linux ]; then
    TARGET="$(uname -m)-unknown-linux-musl"
fi
ROOT=$(cd -- "$(dirname -- "$0")/.." >/dev/null && pwd)
SRC="$ROOT/vendor/ffmpeg"
WORK="$ROOT/.work/tmp/ffmpeg-vendored/$TARGET"
BUILD="$WORK/build"
DAV1D_PREFIX="$ROOT/.work/deps/dav1d-vendored/$TARGET"
ZLIB_PREFIX="$ROOT/.work/deps/zlib-vendored/$TARGET"
VA_PREFIX="$ROOT/.work/deps/va-vendored/$TARGET"
PREFIX="$ROOT/.work/deps/ffmpeg-runtime/$TARGET"
DAV1D_COMMIT=12da134eb39c7889724a90286e8383312cc62d0e
DAV1D_SHA256=57670b70ffeb34e0a1583eca1c8c5f68ec8f70c3f0fd3419ad71286cf21476d7
FFMPEG_VERSION=$(sed -n 's/^VERSION=//p' "$SRC/PIN")
DECKARD_COMMIT=$(sed -n 's/^DECKARD_COMMIT=//p' "$SRC/PIN")
[ -n "$FFMPEG_VERSION" ] && [ -n "$DECKARD_COMMIT" ] || { printf 'error: vendor/ffmpeg/PIN lacks VERSION or DECKARD_COMMIT\n' >&2; exit 1; }
PLAY_COMMIT=$(git -C "$ROOT" rev-parse HEAD 2>/dev/null || printf 'unknown')
ZLIB_VERSION=1.3.2
ZLIB_SHA256=d7a0654783a4da529d1bb793b7ad9c3318020af77667bcae35f95d0e42a792f3
LIBDRM_VERSION=2.4.122
LIBDRM_SHA256=d9f5079b777dffca9300ccc56b10a93588cdfbc9dde2fae111940dfb6292f251
LIBVA_VERSION=2.22.0
LIBVA_SHA256=467c418c2640a178c6baad5be2e00d569842123763b80507721ab87eb7af8735
JOBS=${JOBS:-$(getconf _NPROCESSORS_ONLN 2>/dev/null || echo 4)}

case "$TARGET" in
aarch64-apple-darwin) HOST_OS=darwin ;;
x86_64-unknown-linux-musl|aarch64-unknown-linux-musl)
    host=$(uname -sm)
    [ "$host" = "Linux ${TARGET%%-*}" ] || {
        printf 'error: Linux FFmpeg requires a native build for %s\n' "$TARGET" >&2
        exit 1
    }
    HOST_OS=linux ;;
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

DEP_CFLAGS="-I$DAV1D_PREFIX/include -I$ZLIB_PREFIX/include"
DEP_LDFLAGS="-L$DAV1D_PREFIX/lib -L$ZLIB_PREFIX/lib"
DEP_PKGCONFIG="$DAV1D_PREFIX/lib/pkgconfig:$ZLIB_PREFIX/lib/pkgconfig"
if [ "$HOST_OS" = linux ]; then
    PLATFORM_FLAGS="--enable-vaapi --enable-libdrm"
    DEP_CFLAGS="$DEP_CFLAGS -I$VA_PREFIX/include"
    DEP_LDFLAGS="$DEP_LDFLAGS -L$VA_PREFIX/lib"
    DEP_PKGCONFIG="$DEP_PKGCONFIG:$VA_PREFIX/lib/pkgconfig"
else
    PLATFORM_FLAGS="--enable-videotoolbox --install-name-dir=@rpath"
fi
X86ASM_FLAG=""
case "$TARGET" in
x86_64-*)
    command -v nasm >/dev/null || { printf 'error: nasm is required for x86_64 targets so FFmpeg x86 assembly and dav1d assembly stay enabled\n' >&2; exit 1; }
    X86ASM_FLAG=--enable-x86asm
    ;;
esac
CONFIGURE_ARGS="--prefix=$PREFIX --enable-shared --disable-static --disable-programs --disable-doc --disable-network --disable-everything --enable-decoder=$DECODERS --enable-parser=$PARSERS --enable-demuxer=$DEMUXERS --enable-protocol=$PROTOCOLS --enable-hwaccel=$HWACCELS --enable-bsf=$BSFS --enable-libdav1d --enable-zlib --disable-autodetect $PLATFORM_FLAGS $X86ASM_FLAG --extra-cflags=$CFLAGS_EXTRA $DEP_CFLAGS --extra-ldflags=$LDFLAGS_EXTRA $DEP_LDFLAGS"

INPUT_HASH=""
VENDOR_FILES=$(git -C "$ROOT" ls-files vendor/ffmpeg 2>/dev/null || true)
if [ -n "$VENDOR_FILES" ]; then
    INPUT_HASH=$({ cat "$0"; printf '%s\n' "$CONFIGURE_ARGS"; printf '%s\n' "$VENDOR_FILES" | (cd "$ROOT" && xargs sha256sum); } | sha256sum | awk '{print $1}') || INPUT_HASH=""
fi
if [ -n "$INPUT_HASH" ] && [ -f "$PREFIX/share/ffmpeg-build/manifest.json" ] &&
    [ -f "$BUILD/config.h" ] &&
    [ -z "$(git -C "$ROOT" ls-files --others --exclude-standard vendor/ffmpeg)" ] &&
    [ "$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1])).get("input_sha256", ""))' "$PREFIX/share/ffmpeg-build/manifest.json")" = "$INPUT_HASH" ]; then
    # A restored build tree is older than a fresh checkout of the same sources, which would make every later make
    # (checkasm) rebuild it. The input hash above says the sources did not change, so date them with the build.
    find "$SRC" -type f -newer "$BUILD/config.h" -exec touch -r "$BUILD/config.h" {} +
    printf 'vendored FFmpeg up to date: %s\n' "$PREFIX"
    exit 0
fi

mkdir -p "$WORK" "$DAV1D_PREFIX/lib/pkgconfig" "$DAV1D_PREFIX/include/dav1d"

GLUON=$("$ROOT/scripts/fetch-gluon.sh" "$TARGET")
MESON=$GLUON/meson
NINJA=$GLUON/ninja
for tool in "$MESON" "$NINJA"; do
    test -x "$tool" || { printf 'error: %s is required\n' "$tool" >&2; exit 1; }
done

verify_archive() {
    printf '%s  %s\n' "$2" "$1" | sha256sum -c - >/dev/null || { printf 'error: checksum mismatch: %s\n' "$1" >&2; exit 1; }
}

DAV1D_SRC="$WORK/dav1d-$DAV1D_COMMIT"
DAV1D_BUILD="$WORK/dav1d-build"
ARCHIVE="$WORK/dav1d-$DAV1D_COMMIT.tar.gz"
if [ -f "$ARCHIVE" ]; then
    verify_archive "$ARCHIVE" "$DAV1D_SHA256"
else
    curl -fsSL --retry 3 --retry-delay 2 --retry-connrefused -o "$ARCHIVE.tmp" "https://code.videolan.org/videolan/dav1d/-/archive/$DAV1D_COMMIT/dav1d-$DAV1D_COMMIT.tar.gz"
    verify_archive "$ARCHIVE.tmp" "$DAV1D_SHA256"
    mv "$ARCHIVE.tmp" "$ARCHIVE"
fi
DAV1D_PATCH="$SRC/patches/dav1d/0001-packed-2d-scan-descriptors.patch"
DAV1D_PATCH_SHA256=$(sha256sum "$DAV1D_PATCH" | awk '{print $1}')
if [ ! -f "$DAV1D_SRC/.play-patch-sha256" ] || [ "$(cat "$DAV1D_SRC/.play-patch-sha256")" != "$DAV1D_PATCH_SHA256" ]; then
    rm -rf "$DAV1D_SRC"
    tar -xzf "$ARCHIVE" -C "$WORK"
    patch -d "$DAV1D_SRC" -p1 < "$DAV1D_PATCH"
    printf '%s\n' "$DAV1D_PATCH_SHA256" > "$DAV1D_SRC/.play-patch-sha256"
    GIT_CEILING_DIRECTORIES="$WORK" git -C "$DAV1D_SRC" init -q
    GIT_CEILING_DIRECTORIES="$WORK" git -C "$DAV1D_SRC" add -A
    GIT_CEILING_DIRECTORIES="$WORK" git -C "$DAV1D_SRC" -c user.email=play@localhost -c user.name=play commit -qm dav1d
    GIT_CEILING_DIRECTORIES="$WORK" git -C "$DAV1D_SRC" tag v1.5.5
fi

set -- --prefix="$DAV1D_PREFIX" --default-library=static -Db_ndebug=true -Dbuildtype=release \
    -Denable_tools=false -Denable_tests=false -Dbitdepths=8,16
case "$TARGET" in
x86_64-*) set -- "$@" -Denable_asm=true ;;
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
        out.append(line.replace("@EXTRA_ARGS@ ", ""))
p.write_text("\n".join(out) + "\n")
asm = p.parent / "config.asm"
if asm.exists():
    converted = []
    for line in asm.read_text().splitlines():
        stripped = line.strip()
        if stripped.startswith("#define "):
            converted.append("%define " + stripped[len("#define "):])
    asm.write_text("\n".join(converted) + "\n")
PY
"$NINJA" -C "$DAV1D_BUILD" src/libdav1d.a src/libdav1d_bitdepth_8.a src/libdav1d_bitdepth_16.a
"$NINJA" -C "$DAV1D_BUILD"
"$MESON" install -C "$DAV1D_BUILD" --no-rebuild
# The pinned meson installs only the core objects and leaves the NASM
# objects out of every archive; merge the per-bitdepth archives and any
# assembly objects it leaves behind into the installed library.
if [ "$HOST_OS" = darwin ]; then
    set -- "$DAV1D_BUILD/src/libdav1d.a" \
        "$DAV1D_BUILD/src/libdav1d_bitdepth_8.a" \
        "$DAV1D_BUILD/src/libdav1d_bitdepth_16.a"
    for obj in "$DAV1D_BUILD"/src/*.obj; do
        [ -e "$obj" ] && set -- "$@" "$obj"
    done
    libtool -static -o "$DAV1D_PREFIX/lib/libdav1d.a" "$@"
else
    printf 'CREATE %s/lib/libdav1d.a\nADDLIB %s/src/libdav1d.a\nADDLIB %s/src/libdav1d_bitdepth_8.a\nADDLIB %s/src/libdav1d_bitdepth_16.a\nSAVE\nEND\n' \
        "$DAV1D_PREFIX" "$DAV1D_BUILD" "$DAV1D_BUILD" "$DAV1D_BUILD" | ar -M
    for obj in "$DAV1D_BUILD"/src/*.obj; do
        [ -e "$obj" ] && ar q "$DAV1D_PREFIX/lib/libdav1d.a" "$obj"
    done
fi

fetch_archive() {
    if [ -f "$3" ]; then
        verify_archive "$3" "$2"
    else
        curl -fsSL --retry 3 --retry-delay 2 --retry-connrefused -o "$3.tmp" "$1"
        verify_archive "$3.tmp" "$2"
        mv "$3.tmp" "$3"
    fi
}

ZLIB_SRC="$WORK/zlib-$ZLIB_VERSION"
fetch_archive "https://github.com/madler/zlib/releases/download/v$ZLIB_VERSION/zlib-$ZLIB_VERSION.tar.xz" "$ZLIB_SHA256" "$WORK/zlib-$ZLIB_VERSION.tar.xz"
if [ ! -d "$ZLIB_SRC" ]; then
    tar -xf "$WORK/zlib-$ZLIB_VERSION.tar.xz" -C "$WORK"
fi
rm -rf "$ZLIB_PREFIX"
(cd "$ZLIB_SRC" && CFLAGS="-fPIC -O2" ./configure --static --prefix="$ZLIB_PREFIX" >/dev/null)
make -C "$ZLIB_SRC" -j"$JOBS" >/dev/null
make -C "$ZLIB_SRC" install >/dev/null

if [ "$HOST_OS" = linux ]; then
    DRM_SRC="$WORK/libdrm-$LIBDRM_VERSION"
    fetch_archive "https://dri.freedesktop.org/libdrm/libdrm-$LIBDRM_VERSION.tar.xz" "$LIBDRM_SHA256" "$WORK/libdrm-$LIBDRM_VERSION.tar.xz"
    if [ ! -d "$DRM_SRC" ]; then
        tar -xf "$WORK/libdrm-$LIBDRM_VERSION.tar.xz" -C "$WORK"
    fi
    rm -rf "$WORK/libdrm-build" "$VA_PREFIX"
    "$MESON" setup "$WORK/libdrm-build" "$DRM_SRC" --prefix="$VA_PREFIX" --default-library=shared -Dbuildtype=release -Dman-pages=disabled
    "$NINJA" -C "$WORK/libdrm-build"
    "$MESON" install -C "$WORK/libdrm-build" --no-rebuild
    VA_SRC="$WORK/libva-$LIBVA_VERSION"
    fetch_archive "https://github.com/intel/libva/archive/refs/tags/$LIBVA_VERSION.tar.gz" "$LIBVA_SHA256" "$WORK/libva-$LIBVA_VERSION.tar.gz"
    if [ ! -d "$VA_SRC" ]; then
        tar -xf "$WORK/libva-$LIBVA_VERSION.tar.gz" -C "$WORK"
    fi
    rm -rf "$WORK/libva-build"
    PKG_CONFIG_LIBDIR="$VA_PREFIX/lib/pkgconfig" "$MESON" setup "$WORK/libva-build" "$VA_SRC" --prefix="$VA_PREFIX" --default-library=shared -Dbuildtype=release -Dwith_wayland=no -Dwith_x11=no -Dwith_glx=no
    "$NINJA" -C "$WORK/libva-build"
    "$MESON" install -C "$WORK/libva-build" --no-rebuild
fi

rm -rf "$BUILD" "$PREFIX"
mkdir -p "$BUILD"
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
[ -z "$X86ASM_FLAG" ] || set -- "$@" "$X86ASM_FLAG"
(cd "$BUILD" && PKG_CONFIG_LIBDIR="$DEP_PKGCONFIG" sh "$SRC/configure" "$@" \
    --extra-cflags="$CFLAGS_EXTRA $DEP_CFLAGS" \
    --extra-ldflags="$LDFLAGS_EXTRA $DEP_LDFLAGS")
make -C "$BUILD" -j"$JOBS"
make -C "$BUILD" install
if [ "$HOST_OS" = linux ]; then
    cp -a "$VA_PREFIX"/lib/libva.so* "$VA_PREFIX"/lib/libva-drm.so* "$VA_PREFIX"/lib/libdrm.so* "$PREFIX/lib/"
fi

LICENSES="$PREFIX/share/ffmpeg-build/licenses"
mkdir -p "$LICENSES"
cp "$SRC/COPYING.LGPLv2.1" "$LICENSES/FFmpeg-COPYING.LGPLv2.1"
license_from() {
    for name in COPYING LICENSE LICENSE.txt; do
        if [ -f "$1/$name" ]; then
            cp "$1/$name" "$2"
            return 0
        fi
    done
    printf 'error: no license file under %s\n' "$1" >&2
    exit 1
}
license_from "$DAV1D_SRC" "$LICENSES/dav1d-COPYING"
license_from "$ZLIB_SRC" "$LICENSES/zlib-LICENSE"
if [ "$HOST_OS" = linux ]; then
    cp "$VA_SRC/COPYING" "$LICENSES/libva-COPYING"
    # libdrm 2.4.122 carries its notices in the source headers, without a top-level COPYING.
    for source in xf86drm.c xf86drmHash.c xf86drmRandom.c xf86drmSL.c xf86drmMode.c \
        xf86drm.h xf86drmHash.h xf86drmRandom.h xf86drmMode.h libdrm_macros.h util_math.h \
        include/drm/drm.h include/drm/drm_mode.h include/drm/drm_fourcc.h; do
        printf '%s\n' "$source"
        awk '/Copyright/ { seen = 1 } { print } seen && /\*\// { done = 1; exit } END { if (!done) exit 1 }' "$DRM_SRC/$source"
    done > "$LICENSES/libdrm-NOTICES"
fi

python3 - "$ROOT" "$TARGET" "$HOST_OS" "$PREFIX" "$DECODERS" "$PARSERS" "$DEMUXERS" "$PROTOCOLS" "$HWACCELS" "$CONFIGURE_ARGS" "$DECKARD_COMMIT" "$BSFS" "$ZLIB_VERSION" "$LIBDRM_VERSION" "$LIBVA_VERSION" "$INPUT_HASH" "$BUILD" "$FFMPEG_VERSION" "$PLAY_COMMIT" <<'PY'
import hashlib, json, pathlib, re, subprocess, sys

ROOT = pathlib.Path(sys.argv[1])
TARGET, HOST_OS = sys.argv[2], sys.argv[3]
PREFIX = pathlib.Path(sys.argv[4])
BUILD = pathlib.Path(sys.argv[17])
FFMPEG_VERSION = sys.argv[18]
PLAY_COMMIT = sys.argv[19]

def split_csv(value):
    return [item for item in value.split(",") if item]

config_mak = (BUILD / "ffbuild/config.mak").read_text()
def enabled(kind):
    return sorted({m.group(1).lower() for m in re.finditer(rf"^CONFIG_([A-Z0-9_]+)_{kind}=yes$", config_mak, re.M)})

requested = {
    "decoders": split_csv(sys.argv[5]),
    "parsers": split_csv(sys.argv[6]),
    "demuxers": split_csv(sys.argv[7]),
    "protocols": split_csv(sys.argv[8]),
    "hwaccels": split_csv(sys.argv[9]),
    "bsfs": split_csv(sys.argv[12]),
}
compiled = {
    "decoders": enabled("DECODER"),
    "parsers": enabled("PARSER"),
    "demuxers": enabled("DEMUXER"),
    "muxers": enabled("MUXER"),
    "encoders": enabled("ENCODER"),
    "bsfs": enabled("BSF"),
    "filters": enabled("FILTER"),
    "hwaccels": enabled("HWACCEL"),
    "protocols": enabled("PROTOCOL"),
    "indevs": enabled("INDEV"),
    "outdevs": enabled("OUTDEV"),
}
for key, want in requested.items():
    if sorted(want) != compiled[key]:
        sys.exit(f"build-ffmpeg-vendored: compiled {key} {compiled[key]} do not match the requested allowlist {sorted(want)}")
for key in ("muxers", "encoders", "outdevs"):
    if compiled[key]:
        sys.exit(f"build-ffmpeg-vendored: compiled {key} {compiled[key]}, want none")

libraries = {}
library_names = ["libavformat", "libavcodec", "libavutil", "libswscale"]
if HOST_OS == "linux":
    library_names += ["libva", "libva-drm"]
for name in library_names:
    ext = "dylib" if HOST_OS == "darwin" else "so"
    candidates = sorted((PREFIX / "lib").glob(f"{name}.*"))
    if HOST_OS != "darwin":
        candidates = [c for c in candidates if c.name == f"{name}.so" or c.name.startswith(f"{name}.so.")]
    real = None
    for candidate in candidates:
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
        "links": [f"lib/{p.name}" for p in candidates if p.is_symlink()],
        "sha256": hashlib.sha256(real.read_bytes()).hexdigest(),
        key: identity,
    }

manifest = {
    "contract": 2,
    "profile": "vendored",
    "target": TARGET,
    "sources": {
        "ffmpeg": {"version": FFMPEG_VERSION, "commit": sys.argv[11], "url": "vendor/ffmpeg (timsoret/deckard-ffmpeg)"},
        "dav1d": {"version": "1.5.5", "commit": "12da134eb39c7889724a90286e8383312cc62d0e"},
        "zlib": {"version": sys.argv[13]},
        "libdrm": {"version": sys.argv[14]},
        "libva": {"version": sys.argv[15]},
    },
    "producer": {"repository": "play (vendor/ffmpeg)", "commit": PLAY_COMMIT},
    "release": {"archive": f"ffmpeg-vendored-{FFMPEG_VERSION}-{TARGET}.tar.xz"},
    "libraries": libraries,
    "components": compiled,
    "configure": sys.argv[10],
    "input_sha256": sys.argv[16],
    "license": "LGPL version 2.1 or later",
    "external_libraries": ["dav1d"],
    "bundled_dependencies": ["dav1d", "zlib"] + (["libdrm", "libva"] if HOST_OS == "linux" else []),
}
path = PREFIX / "share/ffmpeg-build/manifest.json"
path.parent.mkdir(parents=True, exist_ok=True)
path.write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n")
print(f"vendored FFmpeg manifest: {path}")
PY
printf 'vendored FFmpeg installed: %s\n' "$PREFIX"
