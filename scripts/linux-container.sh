#!/bin/sh
set -eu

ROOT=$(cd "$(dirname "$0")/.." && pwd)
case "${PLAYER_LINUX_ARCH:-$(uname -m)}" in
    x86_64) platform=linux/amd64; linker=CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER ;;
    aarch64|arm64) platform=linux/arm64; linker=CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER ;;
    *) printf 'error: unsupported Linux build architecture\n' >&2; exit 2 ;;
esac

fixtures=${PLAYER_ARM64_FIXTURE_BIN:-}
if [ -n "$fixtures" ]; then
    if [ "$platform" != linux/arm64 ] || [ ! -x "$fixtures/ffmpeg" ] || [ ! -x "$fixtures/ffprobe" ]; then
        printf 'error: PLAYER_ARM64_FIXTURE_BIN requires the arm64 ffmpeg-build fixtures bin directory\n' >&2
        exit 2
    fi
    fixtures=$(cd "$fixtures" && pwd -P)
fi

# PLAYER_LINUX_IMAGE names an image already built from docker/linux/Dockerfile (CI restores one from its cache);
# it is used as is when present, and the image is built otherwise.
if [ -n "${PLAYER_LINUX_IMAGE:-}" ] && IMAGE=$(docker image inspect --format '{{.Id}}' "$PLAYER_LINUX_IMAGE" 2>/dev/null); then
    :
else
    IMAGE=$(docker build --platform "$platform" -q -t player-linux -f "$ROOT/docker/linux/Dockerfile" "$ROOT")
fi
if ! grep -Eq '^sha256:[[:xdigit:]]{64}$' <<EOF
$IMAGE
EOF
then
    printf 'error: docker build did not return an image ID\n' >&2
    exit 1
fi

mkdir -p "$ROOT/.work/home"

# "$@" holds the command; the steps below put the image and then the docker options in front of it.
# CI selects kache (buildlib kache-restore sets RUSTC_WRAPPER and KACHE_CACHE_DIR on the host). The container shares
# that store, and its daemon stops under the build user before the container exits so the store can be saved.
kache=
if [ "${RUSTC_WRAPPER:-}" = kache ] && [ -n "${KACHE_CACHE_DIR:-}" ]; then
    mkdir -p "$KACHE_CACHE_DIR"
    kache=1
    set -- sh -c "\"\$@\"; status=\$?; kache daemon stop >/dev/null 2>&1 || true; exit \"\$status\"" kache-run "$@"
fi
set -- "$IMAGE" "$@"
if [ -n "$fixtures" ]; then
    set -- -v "$fixtures:/opt/ffmpeg-fixtures/bin:ro" "$@"
fi
if [ -n "$kache" ]; then
    set -- -v "$KACHE_CACHE_DIR:/kache" -e KACHE_CACHE_DIR=/kache -e RUSTC_WRAPPER=kache -e KACHE_KEY_SALT "$@"
fi

for node in /dev/dri/renderD*; do
    [ -e "$node" ] || continue
    gid=$(python3 "$ROOT/scripts/file-gid.py" "$node")
    set -- --device "$node" --group-add "$gid" "$@"
done

exec docker run --rm --init --platform "$platform" \
    --security-opt seccomp=unconfined --security-opt apparmor=unconfined \
    --user "$(id -u):$(id -g)" \
    -e HOME=/work/.work/home \
    -e CARGO_HOME=/work/.work/home/cargo \
    -e "$linker=/work/docker/linux/musl-cc-wrap.sh" \
    -v "$ROOT:/work" -w /work \
    "$@"
