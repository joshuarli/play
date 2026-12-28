#!/bin/bash
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT"

case "$(uname -s)" in
    Darwin) "$ROOT/scripts/build-ffmpeg-vendored.sh" aarch64-apple-darwin ;;
    Linux)
        target="$(uname -m)-unknown-linux-musl"
        "$ROOT/scripts/build-ffmpeg-vendored.sh" "$target" ;;
esac

if [ "$(uname -s)" = "Linux" ]; then
    source "$ROOT/scripts/cargo-rustflags.sh"
    # A development binary that links Wayland must use the dynamic musl
    # loader; the default static-pie dies before main.
    append_cargo_rustflags -C target-feature=-crt-static
fi

cargo build -p player-app

BINARY="${CARGO_TARGET_DIR:-$ROOT/target}/debug/player"
if [ "$(uname -s)" = "Linux" ]; then
    "$ROOT/scripts/install-layout.sh" "$BINARY" "$ROOT/build-linux" mpv
else
    mkdir -p "$ROOT/build"
    install -m 755 "$BINARY" "$ROOT/build/mpv"
fi
if [ "$(uname -s)" = "Darwin" ]; then
    mkdir -p "$ROOT/build/vulkan/icd.d"
    cp "$ROOT/.work/deps/release/share/vulkan/icd.d/MoltenVK_icd.json" "$ROOT/build/vulkan/icd.d/"
fi
