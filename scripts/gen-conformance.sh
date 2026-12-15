#!/bin/sh
set -eu

FFMPEG=
if [ -x /opt/homebrew/bin/ffmpeg ]; then
    FFMPEG=/opt/homebrew/bin/ffmpeg
else
    FFMPEG=$(command -v ffmpeg || true)
fi
if [ -z "$FFMPEG" ]; then
    echo "ffmpeg is required to generate conformance fixtures" >&2
    exit 1
fi

OUT=.work/conformance
mkdir -p "$OUT"

gen() {
    name=$1
    size=$2
    shift 2
    "$FFMPEG" -hide_banner -loglevel error -y \
        -f lavfi -i "testsrc2=s=$size:r=24:d=6" \
        "$@" "$OUT/$name"
    echo "generated $OUT/$name"
}

gen h264-high10.mp4 1280x720 -c:v libx264 -preset veryfast -pix_fmt yuv420p10le -an
gen h264-bpyramid.mp4 1920x1080 -c:v libx264 -preset veryfast -bf 5 -g 48 -pix_fmt yuv420p -an
gen hevc-422p10.mkv 1280x720 -c:v libx265 -preset veryfast -pix_fmt yuv422p10le -an
gen hevc-444.mkv 1280x720 -c:v libx265 -preset veryfast -pix_fmt yuv444p -an
gen vp9-profile2.webm 1280x720 -c:v libvpx-vp9 -deadline realtime -cpu-used 8 -row-mt 1 -pix_fmt yuv420p10le -an
gen vp9-profile1.webm 1280x720 -c:v libvpx-vp9 -deadline realtime -cpu-used 8 -pix_fmt yuv444p -an
gen mpeg4-bframes.avi 720x480 -c:v mpeg4 -bf 2 -pix_fmt yuv420p -an
gen av1-10bit.mkv 1280x720 -c:v libsvtav1 -preset 8 -pix_fmt yuv420p10le -an
