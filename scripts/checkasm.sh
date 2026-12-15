#!/bin/sh
set -eu

TARGET=${1:?usage: checkasm.sh TARGET}
ROOT=$(cd -- "$(dirname -- "$0")/.." >/dev/null && pwd)
BUILD="$ROOT/.work/tmp/ffmpeg-vendored/$TARGET/build"

test -f "$BUILD/config.h" || { printf 'error: no vendored build at %s; run scripts/build-ffmpeg-vendored.sh %s first\n' "$BUILD" "$TARGET" >&2; exit 1; }
JOBS=${JOBS:-$(getconf _NPROCESSORS_ONLN 2>/dev/null || echo 4)}
make -C "$BUILD" -j"$JOBS" tests/checkasm/checkasm
PREFIX="$ROOT/.work/deps/ffmpeg-runtime/$TARGET"
if [ -d "$PREFIX/lib" ]; then
    LD_LIBRARY_PATH="$PREFIX/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
    export LD_LIBRARY_PATH
fi
"$BUILD/tests/checkasm/checkasm"
