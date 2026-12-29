#!/bin/bash
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)

strip_binary=
if [ "${1:-}" = --strip ]; then
    strip_binary=1
    shift
fi
[ $# -eq 3 ] || {
    printf 'usage: %s [--strip] BINARY PREFIX NAME\n' "$0" >&2
    exit 2
}
binary=$1
prefix=$2
name=$3

if [[ -z "$prefix" || "$prefix" -ef / ]] ||
    ! python3 -c 'import os, sys; sys.exit(os.path.realpath(sys.argv[1]) == os.path.sep)' "$prefix"; then
    printf 'error: install prefix must be nonempty and resolve to a non-root path\n' >&2
    exit 2
fi

case "$(uname -s)" in
    Linux) target="$(uname -m)-unknown-linux-musl" ;;
    *) printf 'error: the bin/lib layout is the Linux player layout\n' >&2; exit 2 ;;
esac
runtime_lib="${FFMPEG_PREFIX:-$ROOT/.work/deps/ffmpeg-runtime/$target}/lib"
[ -d "$runtime_lib" ] || {
    printf 'error: no FFmpeg runtime libraries at %s; run scripts/build-ffmpeg-vendored.sh %s\n' "$runtime_lib" "$target" >&2
    exit 1
}

mkdir -p "$prefix/bin"
if [ -n "$strip_binary" ]; then
    strip -o "$prefix/bin/$name" "$binary"
else
    install -m 755 "$binary" "$prefix/bin/$name"
fi
ln -sfn "bin/$name" "$prefix/$name"

fontconfig_lib="${RUST_FONTCONFIG_PREFIX:-$ROOT/.work/deps/rust-fontconfig/$target}/lib"
[ -f "$fontconfig_lib/librust_fontconfig.so" ] || {
    printf 'error: no rust-fontconfig library at %s; run scripts/build-rust-fontconfig-linux.sh\n' "$fontconfig_lib" >&2
    exit 1
}

rm -rf "$prefix/lib"
mkdir -p "$prefix/lib"
for source in "$runtime_lib"/* "$fontconfig_lib"/librust_fontconfig.so*; do
    [ -e "$source" ] || continue
    relative=$(python3 -c 'import os, sys; print(os.path.relpath(sys.argv[1], sys.argv[2]))' "$source" "$prefix/lib")
    ln -sfn "$relative" "$prefix/lib/$(basename "$source")"
done
