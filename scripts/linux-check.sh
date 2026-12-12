#!/bin/sh
set -eu

ROOT=$(cd "$(dirname "$0")/.." && pwd)

fail() {
    printf 'linux-check: %s\n' "$1" >&2
    exit 1
}

kernel=$(uname -s)
machine=$(uname -m)
[ "$kernel" = "Linux" ] || fail "requires Linux, found $kernel"
[ "$machine" = "x86_64" ] || fail "requires x86_64, found $machine"

for tool in gcc pkg-config python3 cargo rustc strip wayland-scanner weston ffmpeg unshare; do
    command -v "$tool" >/dev/null 2>&1 || fail "missing build tool: $tool"
done

for mod in wayland-client vulkan; do
    pkg-config --exists "$mod" || fail "missing pkg-config module: $mod"
done

ls /usr/share/vulkan/icd.d/lvp_icd*.json >/dev/null 2>&1 || fail "missing Mesa lavapipe ICD (mesa-vulkan-swrast)"

[ -f "$ROOT/Cargo.toml" ] || fail "missing Cargo.toml"

printf 'linux-check: Alpine x86_64 container has the build tools, Vulkan, and Wayland.\n'
