# Presentation geometry fixture

`geometry-rotated.mp4` is a one-second MPEG-4 test pattern with 32 frames, coded at 64×32 with sample aspect ratio 2:1. A copy remux adds a 90-degree counterclockwise display matrix. Its presentation size is 32×128.

Generate with a full FFmpeg 9.0.2 build:

```sh
ffmpeg -f lavfi -i 'testsrc2=s=64x32:r=32:d=1,setsar=2' -c:v mpeg4 -bf 0 .work/tmp/geometry-base.mp4
ffmpeg -display_rotation:v:0 90 -i .work/tmp/geometry-base.mp4 -c copy crates/player-media/tests/fixtures/geometry-rotated.mp4
```

The frame count permits the threaded decoder to produce a frame during paused seek preroll. A single-frame clip instead exercises the separate delayed-decoder EOF limitation in PLAY-52.

`gradient-high10.mp4` is a lossless H.264 High 10 horizontal luma ramp at 64×32, with 32 frames. Generate it with a full FFmpeg build:

```sh
ffmpeg -f lavfi -i 'nullsrc=s=64x32:r=32:d=1,format=yuv420p10le,geq=lum=X/W*1023:cb=512:cr=512' -c:v libx264 -preset ultrafast -crf 0 -pix_fmt yuv420p10le crates/player-media/tests/fixtures/gradient-high10.mp4
```

Verify these two files with `ffprobe` before replacing them. Encode-time rotation tags alone do not establish a display matrix.

Three small files hold numbers that once ended the player. The first two start as the same three-frame clip:

```sh
ffmpeg -bitexact -f lavfi -i 'color=size=16x16:rate=24:duration=0.1' -c:v libx264 -preset ultrafast -pix_fmt yuv420p -x264-params no-info=1 -movflags empty_moov+default_base_moof+frag_keyframe -fflags +bitexact clip.mp4
ffmpeg -bitexact -f lavfi -i 'anullsrc=r=8000:cl=mono' -t 0.004 -c:a pcm_s16be sound.mov
```

- `damaged-run-offset.mp4`: the data offset in `trun`, at byte 828, is `80000000`, which points before the start of the file.
- `odd-sample-flags.mp4`: the flags of the first sample in `trun`, at byte 832, are `02000004`. The file is valid.
- `damaged-lpcm-entry.mov`: the sample entry `twos` of `sound.mov`, at byte 569, is renamed `lpcm`. This version of the entry then no longer says how a sample is stored.

Three more start as two seconds of picture and silence, with a keyframe each second:

```sh
set -- -bitexact -f lavfi -i 'color=size=16x16:rate=4:duration=2' -f lavfi -i 'anullsrc=r=8000:cl=mono' -t 2 -c:v libx264 -preset ultrafast -g 4 -pix_fmt yuv420p -x264-params no-info=1 -c:a aac -fflags +bitexact
ffmpeg "$@" clip.mp4
ffmpeg "$@" -movflags empty_moov+default_base_moof+frag_keyframe fragments.mp4
```

- `empty-track.mp4`: the entry counts in `stts`, `stsc`, `stsz` and `stco` of the sound in `clip.mp4`, at bytes 2007, 2039, 2083 and 2167, are 0. The file is valid, and its sound track has no samples.
- `short-chunk-list.mp4`: the entry count in `stco` of the picture in `clip.mp4`, at byte 1544, is 4 instead of 8.
- `damaged-fragment.mp4`: `mfhd` of the last fragment in `fragments.mp4`, at byte 2170, is renamed `free`.

`late-packed-audio.mkv` is silent MP3 that starts at 0.040 s and has four packets in each block, as mkvmerge packs sound. `late-packed-audio.py` in this directory writes it. `late-packed-audio-no-index.mkv` is the same without the index, written with `--no-index`.

`late-picture.mkv` is `chirp.mkv` with each picture 0.8 s behind its sound in the file, as FFmpeg writes a film whose encoder looks ahead. `late-picture-no-index.mkv` is the same without the index:

```sh
python3 late-picture.py chirp.mkv late-picture.mkv
python3 late-picture.py chirp.mkv late-picture-no-index.mkv --no-index
```

The `song.*` files have 440 Hz at half of full scale for 0.3 s, and what their encoders added. `song-itunes.m4a` states it in the way of iTunes, without an edit list:

```sh
song() { ffmpeg -fflags +bitexact -f lavfi -i "aevalsrc=0.5*sin(2*PI*440*t):s=48000:d=0.3" -flags:a +bitexact "$@"; }
song -b:a 64k song.mp3
song -b:a 64k song.m4a
song -b:a 48k song.opus
song -c:a libopus -b:a 48k song.webm
song -b:a 64k -use_editlist 0 -metadata title=song plain.m4a
python3 itunes-times.py plain.m4a song-itunes.m4a 14400
```

`hevc-x265-settings.mp4` has the settings that x265 writes in its `hvcC` box, which is 2.4 kB long:

```sh
ffmpeg -f lavfi -i testsrc2=size=64x64:rate=24 -frames:v 3 -c:v libx265 -pix_fmt yuv420p crates/player-media/tests/fixtures/hevc-x265-settings.mp4
```

Two more have a track that Play does not know, beside others that it plays. `time-code.mov` has a time code, as cameras write one, and `two-sounds.mkv` has AC-3 before AAC:

```sh
picture=(-f lavfi -i color=c=gray:s=16x16:r=10:d=0.5)
sound=(-f lavfi -i sine=440:d=0.5:r=48000)
common=(-c:v libx264 -g 5 -pix_fmt yuv420p -x264-params no-scenecut=1:info=0 -flags:v +bitexact -flags:a +bitexact -map_metadata -1)
ffmpeg -fflags +bitexact "${picture[@]}" "${sound[@]}" "${common[@]}" -c:a aac -b:a 16k -timecode 01:00:00:00 time-code.mov
ffmpeg -fflags +bitexact "${picture[@]}" "${sound[@]}" "${sound[@]}" -map 0 -map 1 -map 2 "${common[@]}" -c:a:0 ac3 -b:a:0 32k -c:a:1 aac -b:a:1 16k two-sounds.mkv
```

`second-tracks.*` mark their second sound as the one to start with, and the MKV its second subtitles too:

```sh
line() { printf '1\n00:00:00,000 --> 00:00:00,400\n%s\n' "$1" > "$1.srt"; }
line first; line second
marks=(-map 0 -map 1 -map 2 "${common[@]}" -disposition:a:0 0 -disposition:a:1 default)
ffmpeg -fflags +bitexact "${picture[@]}" "${sound[@]}" "${sound[@]}" -i first.srt -i second.srt "${marks[@]}" -map 3 -map 4 -c:a:0 libopus -b:a:0 6k -c:a:1 aac -b:a:1 16k -c:s srt -disposition:s:0 0 -disposition:s:1 default second-tracks.mkv
ffmpeg -fflags +bitexact "${picture[@]}" "${sound[@]}" "${sound[@]}" "${marks[@]}" -c:a:0 alac -c:a:1 aac -b:a:1 16k second-tracks.mp4
```

Two have an AC-3 track that is three times as long as the rest, which Play leaves out:

```sh
long=(-fflags +bitexact -f lavfi -i testsrc2=s=32x32:r=10:d=2 -f lavfi -i sine=r=8000:d=2 -f lavfi -i sine=f=300:r=32000:d=6 -map 2 -map 0 -map 1 -c:a:0 ac3 -b:a:0 32k -b:a:1 8k -g 10 -flags:v +bitexact -flags:a +bitexact)
ffmpeg "${long[@]}" -c:v libx264 -bf 0 -c:a:1 aac long-ac3.mp4
ffmpeg "${long[@]}" -c:v mpeg4 -q:v 20 -c:a:1 libmp3lame long-ac3.avi
```

Three are for damage. Their tone rises all the time, so that a test can hear what time a sound is from:

```sh
chirp=(-fflags +bitexact -f lavfi -i testsrc2=s=64x48:r=25:d=4 -f lavfi -i 'aevalsrc=0.4*sin(2*PI*(200+150*t)*t):s=16000:d=4' -g 25 -b:a 24k -flags:v +bitexact -flags:a +bitexact)
ffmpeg "${chirp[@]}" -c:v libx264 -crf 35 -c:a aac chirp.mp4
ffmpeg "${chirp[@]}" -c:v libx264 -crf 35 -c:a libmp3lame -cluster_time_limit 500 chirp.mkv
ffmpeg "${chirp[@]}" -c:v mpeg4 -bf 2 -q:v 20 -c:a libmp3lame chirp.avi
```

`damaged-picture.mp4` has a picture that others need, at 2.56 s, overwritten with ones:

```sh
ffmpeg -fflags +bitexact -f lavfi -i testsrc2=size=320x240:rate=25:duration=4 -c:v libx264 -preset slow -crf 45 -g 25 -bf 3 -pix_fmt yuv420p -flags:v +bitexact damaged-picture.mp4
head -c 553 /dev/zero | tr '\0' '\377' | dd of=damaged-picture.mp4 bs=1 seek=19983 conv=notrunc
```

`joined.mp3` is three MP3 files with their own rates and channels, one after the other, as `cat` joins them:

```sh
tone() { ffmpeg -fflags +bitexact -f lavfi -i "sine=f=$1:r=$2:d=1" -ac "$3" -c:a libmp3lame -b:a "$4" -id3v2_version "$5" -flags:a +bitexact -f mp3 "$6"; }
tone 440 44100 2 48k 0 1.mp3; tone 880 22050 1 24k 0 2.mp3; tone 1320 48000 2 48k 4 3.mp3
cat 1.mp3 2.mp3 3.mp3 > joined.mp3
```

Three are for lengths and files that end early: `no-length.*` don't say how long they are, and `moov-first.mp4` can be cut short and still has its tables:

```sh
short=(-fflags +bitexact -f lavfi -i testsrc2=s=64x48:r=10:d=3 -f lavfi -i sine=r=16000:d=3 -c:v libx264 -crf 40 -g 10 -b:a 16k -flags:v +bitexact -flags:a +bitexact)
ffmpeg "${short[@]}" -c:a aac -movflags +frag_keyframe+empty_moov+default_base_moof no-length.mp4
ffmpeg "${short[@]}" -c:a libmp3lame -live 1 -cluster_time_limit 1000 -f matroska no-length.mkv
ffmpeg "${short[@]}" -c:a aac -movflags +faststart moov-first.mp4
```

`mp3.*` have MP3 sound, which has no settings of its own in either kind of file:

```sh
mp3=(-fflags +bitexact -f lavfi -i sine=r=22050:d=0.5 -ac 2 -c:a libmp3lame -b:a 16k -flags:a +bitexact)
ffmpeg "${mp3[@]}" mp3.mp4
ffmpeg "${mp3[@]}" mp3.mov
```

`late-sound*.mp4` have sound that starts half a second after the picture, and pictures that are shown in another order than they are decoded in. The second one is written in parts:

```sh
ffmpeg -fflags +bitexact -f lavfi -i testsrc2=s=64x48:r=10:d=4 -itsoffset 0.5 -f lavfi -i sine=r=16000:d=3 -map 0 -map 1 -c:v libx264 -crf 40 -g 10 -bf 2 -c:a aac -b:a 16k -flags:v +bitexact -flags:a +bitexact late-sound.mp4
ffmpeg -fflags +bitexact -i late-sound.mp4 -c copy -flags +bitexact -movflags +frag_keyframe+delay_moov+default_base_moof late-sound-parts.mp4
```

`late-clock.*` start at 1000 s, like a piece of a live stream. The first one has chapters at 1000 and 1001 s, from this `chapters.txt`:

```sh
printf ';FFMETADATA1\n[CHAPTER]\nTIMEBASE=1/1\nSTART=%s\nEND=%s\ntitle=%s\n[CHAPTER]\nTIMEBASE=1/1\nSTART=%s\nEND=%s\ntitle=%s\n' 1000 1001 one 1001 1002 two > chapters.txt
ffmpeg -fflags +bitexact -f lavfi -i testsrc2=s=64x48:r=10:d=2 -f lavfi -i sine=r=16000:d=2 -i chapters.txt -map 0 -map 1 -map_chapters 2 -c:v libx264 -crf 40 -g 10 -c:a aac -b:a 16k -flags:v +bitexact -flags:a +bitexact -output_ts_offset 1000 late-clock.mkv
ffmpeg -fflags +bitexact -f lavfi -i sine=r=48000:d=2 -c:a libopus -b:a 16k -flags:a +bitexact -page_duration 200000 -output_ts_offset 1000 late-clock.ogg
```

Four are for codecs that an MP4 names only by the type of the entry, or by its object type:

```sh
picture=(-fflags +bitexact -f lavfi -i testsrc2=s=64x64:r=10:d=0.5 -flags:v +bitexact)
ffmpeg "${picture[@]}" -c:v libsvtav1 -preset 12 -crf 55 av1.mp4
ffmpeg "${picture[@]/64x64/64x48}" -c:v libvpx-vp9 -crf 50 -b:v 0 vp9.mp4
ffmpeg "${picture[@]/64x64/64x48}" -c:v mjpeg -q:v 20 jpeg.mov
ffmpeg "${picture[@]/64x64/64x48}" -c:v mjpeg -q:v 20 jpeg.mp4
```

`slides.mp4` has two pictures of a second each, and no sound:

```sh
ffmpeg -fflags +bitexact -f lavfi -i testsrc2=s=64x48:r=1:d=2 -c:v libx264 -crf 40 -flags:v +bitexact slides.mp4
```

`unpacked-sound.mkv` has two seconds of Vorbis, with a packet in each block and no packet lengths. `packed-sound.mkv` has eight packets in each block, so only the first packet of a block has a time. In `packed-sound-lengths.mkv`, each block also says how long its packets are together. The clicks in the sound make packets of different lengths:

```sh
ffmpeg -fflags +bitexact -f lavfi -i "aevalsrc='0.1*sin(2*PI*440*t)+0.8*lt(mod(t,0.37),0.004)*sin(9000*t)':s=44100:d=2" -c:a libvorbis -q:a 0 -flags:a +bitexact unpacked-sound.mkv
python3 crates/player-media/tests/fixtures/packed-sound.py unpacked-sound.mkv packed-sound.mkv
python3 crates/player-media/tests/fixtures/packed-sound.py unpacked-sound.mkv packed-sound-lengths.mkv --lengths
```

The `sound-*` files have 440 Hz at half of full scale, stored in ways that are easy to read wrongly:

```sh
raw() { ffmpeg -fflags +bitexact -f lavfi -i "aevalsrc=0.5*sin(2*PI*440*t):s=$1:d=$2" -flags:a +bitexact -map_metadata -1 "${@:3}"; }
raw 8000 0.1 -c:a pcm_s24be sound-s24be.mov
raw 8000 0.1 -c:a pcm_s24le sound-s24le.mov
raw 8000 0.1 -c:a pcm_s32be sound-s32be.mov
raw 8000 0.1 -c:a pcm_f32be sound-f32be.mov
raw 8000 0.1 -c:a pcm_s8 sound-s8.mov
raw 8000 0.1 -c:a pcm_u8 sound-u8.mkv
raw 8000 0.1 -af "pan=4c|c0=c0|c1=c0|c2=c0|c3=c0" -c:a pcm_s16le sound-4-channels.mov
raw 96000 0.02 -c:a pcm_s16be sound-iso-s16be.mp4
raw 8000 0.1 -c:a pcm_f32le sound-iso-f32le.mp4
raw 96000 0.1 -c:a aac sound-96k.mp4
```

`sound-6-channels.mov` and `sound-6-channels.mp4` have a tone of 200, 300 and so on to 700 Hz in each of six channels. The test changes the layout that they state:

```sh
ffmpeg -fflags +bitexact -f lavfi -i "aevalsrc=0.5*sin(2*PI*200*t)|0.5*sin(2*PI*300*t)|0.5*sin(2*PI*400*t)|0.5*sin(2*PI*500*t)|0.5*sin(2*PI*600*t)|0.5*sin(2*PI*700*t):c=5.1:s=8000:d=0.05" -flags:a +bitexact -map_metadata -1 -c:a pcm_s16le sound-6-channels.mov
ffmpeg -fflags +bitexact -i sound-6-channels.mov -flags:a +bitexact -map_metadata -1 -c:a pcm_s16le sound-6-channels.mp4
```

The `vorbis-*-channels.ogg` files have a tone of 250 Hz in the first channel, 500 Hz in the second and so on. The encoder puts one channel in two pairs only at 44.1 or 48 kHz:

```sh
for kind in 3:2.1:16000 4:quad:16000 6:5.1:44100; do
  IFS=: read -r count layout rate <<< $kind
  tones=$(seq 250 250 $((250 * count)) | sed 's/.*/0.25*sin(2*PI*&*t)/' | paste -sd '|')
  ffmpeg -f lavfi -i "aevalsrc=$tones:s=$rate:d=0.5:c=$layout" -c:a libvorbis -q:a 0 -fflags +bitexact -flags +bitexact vorbis-$count-channels.ogg
done
```

The `32-bits-*.flac` files are loud, with opposite signs on the two sides, so that the difference between them needs 33 bits:

```sh
for side in left right mid; do
  ffmpeg -f lavfi -i "aevalsrc=0.95*sin(2*PI*440*t)|-0.93*sin(2*PI*440*t):s=8000:d=0.05" -c:a flac -strict experimental -ch_mode ${side}_side -metadata_header_padding 0 -fflags +bitexact -flags +bitexact 32-bits-$side.flac
done
```

`mp3-in-even-chunks.avi` has 440 Hz in MP3, in chunks of 500 bytes. The frames of the sound have 72, so most chunks start and end inside of one:

```sh
ffmpeg -fflags +bitexact -f lavfi -i testsrc2=s=48x48:r=20:d=2 -c:v mpeg4 -q:v 31 -g 40 -flags +bitexact film.avi
ffmpeg -fflags +bitexact -f lavfi -i "aevalsrc=0.5*sin(2*PI*440*t):s=16000:d=2.1" -c:a libmp3lame -b:a 16k -flags +bitexact -write_xing 0 -id3v2_version 0 sound.mp3
python3 crates/player-media/tests/fixtures/even-chunks.py film.avi sound.mp3 mp3-in-even-chunks.avi
```

The `old-*` files have 440 Hz at half of full scale, in the formats of old cameras, phones and recorders:

```sh
old() { ffmpeg -fflags +bitexact -f lavfi -i "aevalsrc=0.5*sin(2*PI*440*t):s=$1:d=0.3" -flags:a +bitexact -map_metadata -1 "${@:2}"; }
old 8000 -c:a pcm_mulaw old-mulaw.wav
old 8000 -c:a pcm_mulaw old-mulaw.mov
old 8000 -c:a pcm_mulaw old-mulaw.mkv
old 8000 -c:a pcm_alaw old-alaw.avi
old 11025 -c:a adpcm_ima_wav -block_size 256 old-ima.avi
old 11025 -af 'pan=stereo|c0=c0|c1=c0' -c:a adpcm_ima_wav -block_size 256 old-ima.wav
old 11025 -af 'pan=stereo|c0=c0|c1=c0' -c:a adpcm_ms -block_size 256 old-ms.avi
old 11025 -c:a adpcm_ms -block_size 256 old-ms.wav
old 48000 -c:a mp2 -b:a 32k old-mp2.avi
old 48000 -c:a mp2 -b:a 32k old-mp2.mp4
```

The `picture-*` files have pixels of 4:3, and most state colours. `picture-mpeg4.mkv` is turned by 90 degrees too. The encoder of `picture-mpeg4.*` leaves the colours to the container:

```sh
picture() { ffmpeg -fflags +bitexact -f lavfi -i "testsrc2=s=$1:r=10:d=0.3" -flags:v +bitexact -vf setsar=4/3 "${@:2}"; }
hd=(-colorspace bt709 -color_primaries bt709 -color_trc bt709 -color_range pc)
picture 48x48 -c:v libx264 -crf 40 -bf 0 "${hd[@]}" picture-h264.avi
picture 64x48 -c:v libx265 -preset ultrafast -crf 45 -x265-params info=0 -pix_fmt yuv420p10le -colorspace bt2020nc -color_primaries bt2020 -color_trc smpte2084 -color_range tv picture-hevc.mp4
picture 48x48 -c:v mpeg4 -q:v 31 "${hd[@]}" picture-mpeg4.mp4
ffmpeg -fflags +bitexact -display_rotation 90 -i picture-mpeg4.mp4 -c copy -flags +bitexact picture-mpeg4.mkv
picture 48x48 -c:v mpeg4 -q:v 31 picture-mpeg4.avi
picture 48x48 -c:v libvpx-vp9 -crf 60 -b:v 0 -colorspace bt2020nc -color_range pc picture-vp9.webm
```

Two films and six album covers are red on the left and blue on the right. Each one stores its colours in another way. The covers need Pillow and ImageMagick:

```sh
halves="color=0xE6281E:s=16x32:r=5:d=0.4[a];color=0x143CDC:s=16x32:r=5:d=0.4[b];[a][b]hstack"
ffmpeg -fflags +bitexact -f lavfi -i "$halves" -flags:v +bitexact -c:v libx264 -crf 20 -pix_fmt gray picture-gray.mp4
ffmpeg -fflags +bitexact -f lavfi -i "$halves" -flags:v +bitexact -c:v libx264rgb -crf 20 -pix_fmt rgb24 picture-rgb.mp4
python3 -c '
from PIL import Image
im = Image.new("RGB", (32, 32), (230, 40, 30))
im.paste((20, 60, 220), (16, 0, 32, 32))
how = dict(quality=80, optimize=True)
im.save("cover-444.jpg", subsampling=0, **how)
im.save("cover-422.jpg", subsampling=1, **how)
im.convert("L").save("cover-gray.jpg", **how)
im.convert("CMYK").save("cover-cmyk.jpg", **how)'
convert cover-444.jpg -sampling-factor 4x1 -quality 80 cover-411.jpg
convert cover-444.jpg -sampling-factor 1x2 -quality 80 cover-440.jpg
```

The `hdr-*` files state the light of an HDR film: a display of 0.005 to 1000 candela per square metre with the primaries of P3, at most 1000 in a pixel, and at most 400 on average. `hdr-hevc-sei.mp4` states it in the video, `hdr-hevc.mp4` and `hdr-vp9.mp4` in atoms, `hdr-hevc.mkv` in elements, and `hdr-av1.mkv` in the video:

```sh
hdr() { ffmpeg -fflags +bitexact -f lavfi -i "color=0x808080:s=$1:r=10:d=0.2" -flags:v +bitexact -pix_fmt yuv420p10le -colorspace bt2020nc -color_primaries bt2020 -color_trc smpte2084 -color_range tv "${@:2}"; }
hevc=(-c:v libx265 -tag:v hvc1 -x265-params)
hdr 32x32 "${hevc[@]}" "info=0:master-display=G(13250,34500)B(7500,3000)R(34000,16000)WP(15635,16450)L(10000000,50):max-cll=1000,400" hdr-hevc-sei.mp4
hdr 32x32 "${hevc[@]}" info=0 hdr-hevc.mp4
hdr 32x32 -c:v libvpx-vp9 -profile:v 2 hdr-vp9.mp4
hdr 64x64 -c:v libsvtav1 -svtav1-params "mastering-display=G(0.265,0.69)B(0.15,0.06)R(0.68,0.32)WP(0.3127,0.329)L(1000,0.005):content-light=1000,400" hdr-av1.mkv
python3 -c '
from struct import pack, unpack
def add(path, entry, *atoms):
    data = bytearray(open(path, "rb").read())
    atoms = b"".join(pack(">I", len(atom) + 4) + atom for atom in atoms)
    # The sample entry is in all of the others, and grows with them.
    for name in (b"moov", b"trak", b"mdia", b"minf", b"stbl", b"stsd", entry):
        at = data.rfind(name) - 4
        size, = unpack(">I", data[at:at + 4])
        data[at:at + 4] = pack(">I", size + len(atoms))
    data[at + size:at + size] = atoms
    open(path, "wb").write(data)
green, blue, red, white = (13250, 34500), (7500, 3000), (34000, 16000), (15635, 16450)
add("hdr-hevc.mp4", b"hvc1", b"mdcv" + pack(">8H2I", *green, *blue, *red, *white, 10000000, 50), b"clli" + pack(">2H", 1000, 400))
parts = [round(part * 65536 / 50000) for part in (*red, *green, *blue, *white)]
add("hdr-vp9.mp4", b"vp09", b"SmDm" + pack(">I8H2I", 0, *parts, 1000 << 8, 82), b"CoLL" + pack(">I2H", 0, 1000, 400))
'
ffmpeg -fflags +bitexact -i hdr-hevc.mp4 -c copy hdr-hevc.mkv
```

The `chroma-*` files say that the samples of colour lie at the top left, as in most films with high dynamic range:

```sh
small=(-f lavfi -i "color=0x808080:s=64x64:r=10:d=0.2" -flags:v +bitexact -pix_fmt yuv420p)
ffmpeg -fflags +bitexact "${small[@]}" -c:v libx264 -x264-params info=0:chromaloc=2 chroma-h264.mp4
ffmpeg -fflags +bitexact "${small[@]}" -c:v libx265 -tag:v hvc1 -x265-params info=0:chromaloc=2 chroma-hevc.mp4
ffmpeg -fflags +bitexact "${small[@]}" -c:v libsvtav1 -svtav1-params chroma-sample-position=topleft chroma-av1.mp4
```

`chapters.m4a` and `chapters-in-fragments.mp4` have three chapters, in a text track and in Nero's list. `chapters.txt` is FFmpeg's text file for metadata, with "Eins" at 0, "Fünf" at 1000 and "Three" from 1500 to 2500, in 1/1000 of a second:

```sh
ffmpeg -fflags +bitexact -bitexact -f lavfi -i "sine=r=8000:d=2.5" -i chapters.txt -map 0:a -map_metadata 1 -c:a aac -b:a 8k -f ipod chapters.m4a
ffmpeg -fflags +bitexact -bitexact -f lavfi -i testsrc2=s=64x48:r=10:d=2.5 -f lavfi -i "sine=r=8000:d=2.5" -i chapters.txt -map 0 -map 1 -map_metadata 2 -c:v libx264 -crf 40 -g 5 -c:a aac -b:a 8k -movflags +frag_keyframe chapters-in-fragments.mp4
```

The second one is a film in fragments. Its titles are in the first part, before the fragments.

`many-chapters.mp3` has 40 chapters of 50 ms each, "Part 1" to "Part 40", from a `chapters.txt` like the one above. FFmpeg writes the size of their list as a plain number, where ID3v2.4 has another form from 128 bytes on:

```sh
ffmpeg -fflags +bitexact -bitexact -f lavfi -i sine=r=8000:d=2 -i chapters.txt -map 0:a -map_metadata 1 -b:a 8k -flags:a +bitexact many-chapters.mp3
```

`b-frames.avi` has two B-frames after each other picture:

```sh
ffmpeg -fflags +bitexact -bitexact -f lavfi -i testsrc2=s=64x48:r=25:d=1 -c:v mpeg4 -vtag DX50 -bf 2 -b_strategy 0 -g 13 -sc_threshold 1000000000 -q:v 12 -flags:v +bitexact b-frames.avi
```

The `size-changes-*` files are 64x48, then 96x54 and then 64x48 again, with 8 pictures each. The parts have B-frames and their own parameter sets:

```sh
for size in 64x48 96x54; do
    small=(-fflags +bitexact -f lavfi -i "testsrc2=s=$size:r=10:d=0.8" -flags:v +bitexact)
    ffmpeg "${small[@]}" -c:v libx264 -x264-params info=0:keyint=8:bframes=2:b-adapt=0 "h264-$size.ts"
    ffmpeg "${small[@]}" -c:v mpeg4 -bf 2 "mpeg4-$size.ts"
done
for codec in h264 mpeg4; do
    printf "file $codec-64x48.ts\nfile $codec-96x54.ts\nfile $codec-64x48.ts\n" > parts.txt
    ffmpeg -f concat -i parts.txt -c copy -fflags +bitexact "size-changes-$codec.mkv"
done
```

`odd-size.avi` is 50x38, which isn't a multiple of 16:

```sh
ffmpeg -fflags +bitexact -bitexact -f lavfi -i "color=gray:s=50x38:r=10:d=0.2,geq=lum='if(lt(X,25),50,200)':cb='if(lt(X,12),60,190)':cr=128" -pix_fmt yuv420p -c:v mpeg4 -q:v 2 -flags:v +bitexact odd-size.avi
```

The `many-*` recordings and `few-keyframes.mp4` are four minutes long and have no index. The MP4s have a fragment every 2 seconds, and `many-fragments.mp4` a keyframe in each. The other two have a keyframe every 30 seconds. The MKV has a cluster every 1.5 seconds or less, and is written to a pipe, so that it gets no cues:

```sh
small=(-fflags +bitexact -f lavfi -i testsrc2=s=16x16:r=2:d=240 -f lavfi -i anullsrc=r=8000:cl=mono:d=240 -c:v libx264 -x264-params info=0 -crf 50 -c:a aac -b:a 8k -flags:v +bitexact -flags:a +bitexact -shortest)
ffmpeg "${small[@]}" -g 4 -movflags frag_keyframe+empty_moov+default_base_moof+skip_trailer many-fragments.mp4
ffmpeg "${small[@]}" -g 60 -keyint_min 60 -sc_threshold 0 -frag_duration 2000000 -movflags empty_moov+default_base_moof+skip_trailer few-keyframes.mp4
ffmpeg "${small[@]}" -g 60 -keyint_min 60 -sc_threshold 0 few-keyframes.mkv
ffmpeg -fflags +bitexact -i few-keyframes.mkv -c copy -cluster_time_limit 1500 -f matroska - | cat > many-clusters.mkv
```

The `two-settings-*` films are joined from two clips of other sizes, as editors do it: one track with a sample entry for each clip. `two-settings.py` puts them together from FFmpeg's clips:

```sh
for size in 64x48 96x54; do
    small=(-fflags +bitexact -f lavfi -i "testsrc2=s=$size:r=10:d=0.8" -flags:v +bitexact)
    ffmpeg "${small[@]}" -c:v libx264 -x264-params info=0:keyint=8:bframes=2:b-adapt=0 "h264-$size.mp4"
    ffmpeg "${small[@]}" -c:v libx265 -x265-params info=0:keyint=8:bframes=2:b-adapt=0 -tag:v hvc1 "hevc-$size.mp4"
done
for codec in h264 hevc; do
    python3 two-settings.py "$codec-64x48.mp4" "$codec-96x54.mp4" "two-settings-$codec.mp4"
done
python3 two-settings.py h264-64x48.mp4 h264-96x54.mp4 two-settings-fragments.mp4 fragments
```

The `h264-*` films get brighter with each picture. The first has its settings only in the pictures. The second comes from an MKV, so it has them in its header:

```sh
small=(-fflags +bitexact -bitexact -f lavfi -i "color=s=32x32:r=10:d=2,geq=lum='30+10*N':cb=128:cr=128" -c:v libx264 -x264-params keyint=10:bframes=3:b-adapt=0:b-pyramid=normal:scenecut=0 -flags:v +bitexact)
ffmpeg "${small[@]}" h264-b-frames.avi
ffmpeg "${small[@]}" h264.mkv
ffmpeg -fflags +bitexact -i h264.mkv -c copy -bsf:v h264_mp4toannexb -fflags +bitexact h264-settings-in-header.avi
```

`cut.mov` is a film of four seconds that gets brighter with each picture, cut in three parts with a gap in between. `cut.py` writes the cuts:

```sh
ffmpeg -fflags +bitexact -bitexact -f lavfi -i "color=s=32x32:r=10:d=4,geq=lum='30+5*N':cb=128:cr=128" -f lavfi -i "sine=440:r=32000:d=4" -c:v libx264 -x264-params keyint=10:bframes=2:b-adapt=0:scenecut=0 -c:a aac -b:a 16k -flags:v +bitexact -flags:a +bitexact whole.mov
python3 cut.py whole.mov cut.mov 0.5-1.4 0.3 2.6-3.2 0.1-0.4
```
