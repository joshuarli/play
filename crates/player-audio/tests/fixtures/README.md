# HE-AAC reference fixtures

The two MP4 files contain two seconds of synthetic stereo audio at 48 kHz. The left channel combines 440 Hz and 9 kHz tones at amplitude 0.15. The right channel contains a 660 Hz tone at amplitude 0.2.

FFmpeg 9.0.2 with Apple's `aac_at` encoder generated the files. `he-aac.m4a` uses profile 4 at 48 kbit/s. `he-aac-v2.m4a` uses profile 28 at 32 kbit/s. The original configurations use backward-compatible SBR/PS signaling. The regression also supplies equivalent hierarchical configurations to decode the same packets.

FFmpeg 9.0.2's native AAC decoder generated the little-endian float reference files. Each reference contains the first 8192 stereo frames after container priming removal. The raw decoder output includes 2112 priming frames before that reference window.

`opus.mp4` is one second of a 440 Hz tone in Opus. Its pre-skip is 312 samples, which an MP4 states in another byte order than the other containers:

```sh
ffmpeg -fflags +bitexact -f lavfi -i sine=r=48000:d=1 -c:a libopus -b:a 16k -flags:a +bitexact opus.mp4
```

`joined.ogg` is three Ogg files with their own codecs, rates, channels and tones, one after the other:

```sh
tone() { ffmpeg -fflags +bitexact -f lavfi -i "sine=f=$1:r=$2:d=1" -ac "$3" -c:a "$4" -b:a 48k -flags:a +bitexact -serial_offset "$5" "$6"; }
tone 440 44100 2 libvorbis 1 1.ogg; tone 880 48000 1 libopus 2 2.ogg; tone 1320 22050 1 libvorbis 3 3.ogg
cat 1.ogg 2.ogg 3.ogg > joined.ogg
```
