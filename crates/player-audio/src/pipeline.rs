use std::path::Path;

use crate::decode::PacketDecoder;
use crate::mix::Layout;
use player_media::{MediaSession, StreamKind};

pub struct Pipeline {
    session: MediaSession,
    stream_index: usize,
    core: PacketDecoder,
    finished: bool,
}

impl Pipeline {
    pub fn open(path: impl AsRef<Path>, stream_index: usize, target_rate: u32) -> Result<Self, String> {
        let session = MediaSession::open(path).map_err(|err| err.to_string())?;
        let info = session
            .streams()
            .into_iter()
            .find(|stream| stream.index == stream_index && stream.kind == StreamKind::Audio)
            .ok_or_else(|| format!("no audio stream {stream_index}"))?;
        let core = PacketDecoder::open(&info, target_rate)?;
        Ok(Pipeline {
            session,
            stream_index,
            core,
            finished: false,
        })
    }

    pub fn source_channels(&self) -> usize {
        self.core.source_channels()
    }

    pub fn target_layout(&self) -> Layout {
        self.core.target_layout()
    }

    pub fn target_rate(&self) -> u32 {
        self.core.target_rate()
    }

    pub fn seek_seconds(&mut self, seconds: f64) -> Result<(), String> {
        self.session
            .seek_seconds(seconds)
            .map_err(|err| err.to_string())?;
        self.core.reset();
        self.finished = false;
        Ok(())
    }

    pub fn duration_seconds(&self) -> Option<f64> {
        self.session.duration_seconds()
    }

    pub fn next_chunk(&mut self, output: &mut Vec<f32>) -> Result<bool, String> {
        if self.finished {
            if let Some(chunk) = self.core.finish()? {
                output.extend_from_slice(&chunk.samples);
            }
            return Ok(true);
        }
        loop {
            let packet = match self.session.read_packet() {
                Ok(packet) => packet,
                Err(_) => {
                    self.finished = true;
                    if let Some(chunk) = self.core.finish()? {
                        output.extend_from_slice(&chunk.samples);
                    }
                    return Ok(true);
                }
            };
            if packet.stream_index != self.stream_index {
                continue;
            }
            let chunks = self.core.feed(&packet)?;
            if !chunks.is_empty() {
                for chunk in chunks {
                    output.extend_from_slice(&chunk.samples);
                }
                return Ok(false);
            }
        }
    }

    pub fn drain_all(&mut self) -> Result<Vec<f32>, String> {
        let mut all = Vec::new();
        loop {
            let mut chunk = Vec::new();
            let done = self.next_chunk(&mut chunk)?;
            all.extend_from_slice(&chunk);
            if done {
                break;
            }
        }
        Ok(all)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn fixtures() -> PathBuf {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .expect("workspace root");
        let dir = root.join(".work/fixtures");
        assert!(
            dir.join("audio-wav.wav").is_file(),
            "run tests/fixtures/gen.sh first"
        );
        dir
    }

    fn fixture(name: &str) -> String {
        fixtures().join(name).to_string_lossy().into_owned()
    }

    fn audio_index(path: &str) -> usize {
        use player_media::{MediaSession, StreamKind};
        MediaSession::open(path)
            .expect("fixture opens")
            .streams()
            .into_iter()
            .find(|stream| stream.kind == StreamKind::Audio)
            .expect("audio stream")
            .index
    }

    fn open(path: &str, rate: u32) -> Pipeline {
        let index = audio_index(path);
        Pipeline::open(path, index, rate).expect("pipeline opens")
    }

    fn rms(samples: &[f32]) -> f32 {
        (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
    }

    #[test]
    fn drain_matches_fixture_duration() {
        let cases = [
            ("audio-alac.m4a", 2, Layout::Stereo),
            ("audio-flac.flac", 2, Layout::Stereo),
            ("audio-mp3.mp3", 2, Layout::Stereo),
            ("audio-ogg.ogg", 2, Layout::Stereo),
            ("audio-wav.wav", 2, Layout::Stereo),
            ("audio-mono.wav", 1, Layout::Mono),
            ("surround51.wav", 6, Layout::Stereo),
            ("h264.mp4", 2, Layout::Stereo),
        ];
        for (file, source, target) in cases {
            let mut pipeline = open(&fixture(file), 48000);
            assert_eq!(pipeline.source_channels(), source, "{file}");
            assert_eq!(pipeline.target_layout(), target, "{file}");
            let pcm = pipeline.drain_all().expect("drain works");
            let seconds = pcm.len() as f64 / target.channels() as f64 / 48000.0;
            assert!(
                (2.5..3.6).contains(&seconds),
                "{file}: drained {seconds:.2}s"
            );
            assert!(
                pcm.iter().all(|sample| sample.is_finite()),
                "{file}: non-finite PCM"
            );
            assert!(rms(&pcm) > 0.01, "{file}: drained silence");
        }
    }

    #[test]
    fn surround_downmix_keeps_both_channels_equal() {
        let mut pipeline = open(&fixture("surround51.wav"), 48000);
        assert_eq!(pipeline.source_channels(), 6);
        assert_eq!(pipeline.target_layout(), Layout::Stereo);
        let pcm = pipeline.drain_all().expect("drain works");
        let (left, right): (Vec<f32>, Vec<f32>) =
            pcm.as_chunks::<2>().0.iter().map(|frame| (frame[0], frame[1])).unzip();
        assert!(
            rms(&left) > 0.03,
            "left channel is silent: layout order wrong?"
        );
        assert!((rms(&left) - rms(&right)).abs() < 0.005);
        let difference = left
            .iter()
            .zip(right.iter())
            .map(|(l, r)| (l - r).abs())
            .sum::<f32>()
            / left.len() as f32;
        assert!(
            difference < 0.01,
            "centre tone must downmix equally: {difference}"
        );
    }

    #[test]
    fn mono_stays_mono() {
        let mut pipeline = open(&fixture("audio-mono.wav"), 48000);
        assert_eq!(pipeline.target_layout(), Layout::Mono);
        let pcm = pipeline.drain_all().expect("drain works");
        let seconds = pcm.len() as f64 / 48000.0;
        assert!((2.5..3.6).contains(&seconds), "got {seconds:.2}s");
        assert!(rms(&pcm) > 0.01);
    }

    #[test]
    fn resample_output_matches_native_duration() {
        let mut native = open(&fixture("audio-wav.wav"), 48000);
        let native_pcm = native.drain_all().expect("drain works");
        let mut converted = open(&fixture("audio-wav.wav"), 44100);
        let converted_pcm = converted.drain_all().expect("drain works");
        let native_seconds = native_pcm.len() as f64 / 2.0 / 48000.0;
        let converted_seconds = converted_pcm.len() as f64 / 2.0 / 44100.0;
        assert!(
            (native_seconds - converted_seconds).abs() < 0.02,
            "{native_seconds} vs {converted_seconds}"
        );
        assert!((rms(&converted_pcm) - rms(&native_pcm)).abs() < 0.02);
    }

    #[test]
    fn a_file_joined_from_parts_plays_each_as_it_is() {
        // A second each of 440 Hz at 44.1 kHz in stereo, 880 Hz at 22.05 kHz in mono and 1320 Hz at 48 kHz in stereo.
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../player-media/tests/fixtures/joined.mp3");
        let mut pipeline = open(path, 48000);
        let length = pipeline.duration_seconds().expect("a length");
        assert!((2.4..3.7).contains(&length), "says it is {length} s long");

        let tone = |frames: &[[f32; 2]]| {
            assert!(frames.iter().all(|frame| (frame[0] - frame[1]).abs() < 0.01), "the sound is in the middle");
            let rises = frames.windows(2).filter(|pair| pair[0][0] < 0.0 && pair[1][0] >= 0.0).count();
            (rises * 48000 / frames.len()) as i64
        };
        let all = pipeline.drain_all().expect("drains");
        let frames = all.as_chunks::<2>().0;
        assert!((3.0..3.4).contains(&(frames.len() as f64 / 48000.0)), "{} frames", frames.len());
        for (start, expected) in [(0.3, 440), (1.4, 880), (2.5, 1320)] {
            let start = (start * 48000.0) as usize;
            let heard = tone(&frames[start..start + 24000]);
            assert!((heard - expected).abs() <= 4, "{heard} Hz, not {expected}");
        }

        pipeline.seek_seconds(length * 0.8).expect("seeks");
        let rest = pipeline.drain_all().expect("drains");
        // The first frames after a seek need earlier ones.
        let heard = tone(&rest.as_chunks::<2>().0[9600..19200]);
        assert!((heard - 1320).abs() <= 10, "{heard} Hz after a seek");
    }

    #[test]
    fn mp3_in_even_chunks_of_an_avi_is_heard() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../player-media/tests/fixtures/mp3-in-even-chunks.avi");
        let pcm = open(path, 16000).drain_all().expect("drains");
        let sound: Vec<f32> = pcm.iter().step_by(open(path, 16000).target_layout().channels()).copied().collect();
        // 55 frames with 576 samples.
        assert_eq!(sound.len(), 31680);
        for (at, part) in sound[2400..].chunks_exact(1600).enumerate() {
            let rises = part.windows(2).filter(|pair| pair[0] < 0.0 && pair[1] >= 0.0).count();
            assert!((43..=45).contains(&rises) && (rms(part) - 0.354).abs() < 0.03, "part {at}: {rises} waves, {}", rms(part));
        }
    }

    #[test]
    fn sound_of_old_cameras_and_phones_is_heard() {
        for (file, codec, rate) in [
            ("old-mulaw.wav", "pcm_mulaw", 8000),
            ("old-mulaw.mov", "pcm_mulaw", 8000),
            ("old-mulaw.mkv", "pcm_mulaw", 8000),
            ("old-alaw.avi", "pcm_alaw", 8000),
            ("old-ima.avi", "adpcm_ima_wav", 11025),
            ("old-ima.wav", "adpcm_ima_wav", 11025),
            ("old-ms.avi", "adpcm_ms", 11025),
            ("old-ms.wav", "adpcm_ms", 11025),
            ("old-mp2.avi", "mp2", 48000),
            // An MP4 has the same name for MP2 and MP3.
            ("old-mp2.mp4", "mp3", 48000),
        ] {
            let path = format!("{}/../player-media/tests/fixtures/{file}", env!("CARGO_MANIFEST_DIR"));
            let session = MediaSession::open(&path).unwrap_or_else(|err| panic!("{file}: {err}"));
            assert_eq!(session.streams()[0].codec_name, codec, "{file}");
            check_tone(file, &path, rate);
        }
    }

    /// The file has 0.3 s of 440 Hz at half of full scale.
    fn check_tone(name: &str, path: &str, rate: u32) {
        let mut pipeline = open(path, rate);
        let channels = pipeline.target_layout().channels();
        let pcm = pipeline.drain_all().unwrap_or_else(|err| panic!("{name}: {err}"));
        for channel in 0..channels {
            let sound: Vec<f32> = pcm.iter().skip(channel).step_by(channels).copied().collect();
            let length = sound.len() as f32 / rate as f32;
            assert!((0.28..0.34).contains(&length), "{name}: {length} s");
            let part = &sound[rate as usize / 20..rate as usize / 4];
            let rises = part.windows(2).filter(|pair| pair[0] < 0.0 && pair[1] >= 0.0).count();
            assert!((87..=89).contains(&rises) && (rms(part) - 0.354).abs() < 0.02, "{name}: {rises} waves, {}", rms(part));
        }
    }

    #[test]
    fn old_quicktime_files_count_a_frame_as_one_byte() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../player-media/tests/fixtures/old-mulaw.mov");
        let mut stereo = std::fs::read(path).expect("reads");
        // The sample size, after the version. A frame of two channels, or of 16 bits, has two bytes.
        let at = stereo.windows(4).position(|name| name == b"stsz").expect("has sizes") + 8;
        assert_eq!(stereo[at..at + 4], [0, 0, 0, 1]);
        let entry = stereo.windows(4).position(|name| name == b"ulaw").expect("has a format");
        // The same bytes as 1200 frames of two channels.
        stereo[entry + 4 + 16 + 1] = 2;
        stereo[at + 4..at + 8].copy_from_slice(&1200u32.to_be_bytes());
        let copy = std::env::temp_dir().join(format!("one-byte-{}.mov", std::process::id()));
        std::fs::write(&copy, stereo).expect("copy writes");
        let copy_path = copy.to_str().expect("a UTF-8 path");
        let mut pipeline = open(copy_path, 8000);
        let got = pipeline.drain_all().expect("drains");
        std::fs::remove_file(&copy).expect("copy removes");
        let whole = open(path, 8000).drain_all().expect("drains");
        assert!(got.len() >= 2000, "{} samples", got.len());
        let mono: Vec<f32> = whole.iter().step_by(whole.len() / 2400).copied().collect();
        assert!(got.iter().zip(&mono).all(|(got, whole)| (got - whole).abs() < 1e-6));
    }

    #[test]
    fn channels_without_a_speaker_list_go_to_their_usual_side() {
        // Which side each channel is on: left, right, both or neither.
        for sides in ["LRLR", "LRBLR", "LRB-LR", "LRB-BLR", "LRB-LRLR"] {
            for (channel, side) in sides.char_indices() {
                let count = sides.len();
                let sound: Vec<u8> = (0..800 * count)
                    .flat_map(|at| (if at % count == channel { 8000i16 } else { 0 }).to_le_bytes())
                    .collect();
                let mut bytes = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0".to_vec();
                bytes.extend_from_slice(&(count as u16).to_le_bytes());
                bytes.extend_from_slice(&8000u32.to_le_bytes());
                bytes.extend_from_slice(&(16000 * count as u32).to_le_bytes());
                bytes.extend_from_slice(&(2 * count as u16).to_le_bytes());
                bytes.extend_from_slice(b"\x10\0data");
                bytes.extend_from_slice(&(sound.len() as u32).to_le_bytes());
                bytes.extend_from_slice(&sound);
                let path = std::env::temp_dir().join(format!("sides-{}.wav", std::process::id()));
                std::fs::write(&path, bytes).expect("copy writes");
                let pcm = open(path.to_str().expect("a UTF-8 path"), 8000).drain_all().expect("drains");
                std::fs::remove_file(&path).expect("copy removes");
                let heard = [pcm[800] > 0.1, pcm[801] > 0.1];
                let expected = [matches!(side, 'L' | 'B'), matches!(side, 'R' | 'B')];
                assert_eq!(heard, expected, "channel {channel} of {sides}");
            }
        }
    }

    #[test]
    fn each_channel_of_surround_vorbis_is_heard_on_its_side() {
        // Channel n has a tone of n times 250 Hz at a quarter of full scale. The third file has channels in two pairs.
        for (count, sides, rate) in [(3, "LRB", 16000), (4, "LRLR", 16000), (6, "LRB-LR", 44100)] {
            let file = format!("vorbis-{count}-channels.ogg");
            let path = format!("{}/../player-media/tests/fixtures/{file}", env!("CARGO_MANIFEST_DIR"));
            let pcm = open(&path, rate).drain_all().expect("drains");
            let (start, length) = (rate as usize / 10, rate as usize / 5);
            for (channel, side) in sides.char_indices() {
                let step = std::f32::consts::TAU * 250.0 * (channel + 1) as f32 / rate as f32;
                let [left, right] = [0, 1].map(|ear| {
                    let sound = pcm.iter().skip(2 * start + ear).step_by(2).take(length).enumerate();
                    let (sine, cosine) = sound.fold((0.0, 0.0), |(sine, cosine), (at, sample)| {
                        let (s, c) = (at as f32 * step).sin_cos();
                        (sine + s * sample, cosine + c * sample)
                    });
                    2.0 * sine.hypot(cosine) / length as f32
                });
                let quiet = if channel < 2 { 0.25 } else { 0.25 * std::f32::consts::FRAC_1_SQRT_2 };
                let expected = [matches!(side, 'L' | 'B'), matches!(side, 'R' | 'B')].map(|on| if on { quiet } else { 0.0 });
                let off = (left - expected[0]).abs().max((right - expected[1]).abs());
                assert!(off < 0.03, "channel {channel} of {file}: {left} and {right}, not {expected:?}");
            }
        }
    }

    #[test]
    fn stereo_flac_with_32_bits_is_exact() {
        for side in ["left", "right", "mid"] {
            let path = format!("{}/../player-media/tests/fixtures/32-bits-{side}.flac", env!("CARGO_MANIFEST_DIR"));
            let pcm = open(&path, 8000).drain_all().expect("drains");
            assert_eq!(pcm.len(), 800, "{side}");
            for (at, sample) in pcm.iter().enumerate() {
                let tone = (std::f64::consts::TAU * 440.0 * (at / 2) as f64 / 8000.0).sin();
                let expected = tone * [0.95, -0.93][at % 2];
                assert!((f64::from(*sample) - expected).abs() < 1e-6, "{side}, sample {at}: {sample}, not {expected}");
            }
        }
    }

    #[test]
    fn raw_samples_are_read_as_the_file_says() {
        // Each has 440 Hz at half of full scale.
        for (file, rate) in [
            ("sound-s24be.mov", 8000),
            ("sound-s24le.mov", 8000),
            ("sound-s32be.mov", 8000),
            ("sound-f32be.mov", 8000),
            ("sound-s8.mov", 8000),
            ("sound-u8.mkv", 8000),
            ("sound-4-channels.mov", 8000),
            ("sound-iso-s16be.mp4", 96000),
            ("sound-iso-f32le.mp4", 8000),
            ("sound-96k.mp4", 96000),
        ] {
            let path = format!("{}/../player-media/tests/fixtures/{file}", env!("CARGO_MANIFEST_DIR"));
            let session = MediaSession::open(&path).unwrap_or_else(|err| panic!("{file}: {err}"));
            assert_eq!(session.streams()[0].sample_rate, rate, "{file}");
            let mut pipeline = open(&path, rate as u32);
            let channels = pipeline.target_layout().channels();
            let pcm = pipeline.drain_all().expect("drains");
            // AAC isn't exact.
            let limit = if file == "sound-96k.mp4" { 0.06 } else { 0.01 };
            let sound: Vec<f32> = pcm.iter().step_by(channels).copied().collect();
            assert!(sound.len() >= rate as usize / 50, "{file}: {} samples", sound.len());
            let furthest = (sound.iter().take(rate as usize / 50).enumerate())
                .map(|(at, sample)| (sample - 0.5 * (std::f32::consts::TAU * 440.0 * at as f32 / rate as f32).sin()).abs())
                .fold(0.0, f32::max);
            assert!(furthest < limit || channels == 2 && rms(&sound) > 0.2, "{file}: up to {furthest} off");
        }
    }

    #[test]
    fn what_an_encoder_added_is_left_out() {
        // Each has 440 Hz at half of full scale for 0.3 s. An MKV gives times with 1 ms only.
        for (file, rounding) in [("song.mp3", 0), ("song.m4a", 0), ("song-itunes.m4a", 0), ("song.opus", 0), ("song.webm", 48)] {
            let path = format!("{}/../player-media/tests/fixtures/{file}", env!("CARGO_MANIFEST_DIR"));
            let pcm = open(&path, 48_000).drain_all().expect("drains");
            assert!((14_400..=14_400 + rounding).contains(&pcm.len()), "{file}: {} samples", pcm.len());
            let tone = (0..14_400).map(|at| 0.5 * (std::f32::consts::TAU * 440.0 * at as f32 / 48_000.0).sin());
            let furthest = pcm.iter().zip(tone).map(|(sample, tone)| (sample - tone).abs()).fold(0.0, f32::max);
            assert!(furthest < 0.1, "{file}: up to {furthest} off");
        }
    }

    #[test]
    fn channels_of_a_mov_go_where_the_file_says() {
        // Six channels of 0.05 s with a tone each: 200, 300 and so on to 700 Hz.
        let fixture = |name: &str| std::fs::read(format!("{}/../player-media/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).expect("reads");
        let find = |bytes: &[u8], tag: &[u8]| bytes.windows(4).rposition(|part| part == tag).expect("the atom is there");
        let play = |name: &str, bytes: &[u8]| {
            let path = std::env::temp_dir().join(format!("channels-{}-{name}", std::process::id()));
            std::fs::write(&path, bytes).expect("copy writes");
            let pcm = open(path.to_str().expect("a UTF-8 path"), 8000).drain_all().expect("drains");
            std::fs::remove_file(&path).expect("copy removes");
            pcm
        };
        // Where each tone is heard: left, right, both (C) or neither, and in lower case at the volume of a surround channel.
        let heard = |name: &str, bytes: &[u8]| -> String {
            let pcm = play(name, bytes);
            let frames = pcm.as_chunks::<2>().0;
            let loudness = |side: usize, tone: usize| {
                let turn = std::f32::consts::TAU * (200 + 100 * tone) as f32 / 8000.0;
                let sum: f32 = frames.iter().enumerate().map(|(at, frame)| frame[side] * (turn * at as f32).sin()).sum();
                (sum * 40.0 / frames.len() as f32).round() as i32
            };
            (0..6)
                .map(|tone| match (loudness(0, tone), loudness(1, tone)) {
                    (10, 0) => 'L',
                    (0, 10) => 'R',
                    (7, 7) => 'C',
                    (7, 0) => 'l',
                    (0, 7) => 'r',
                    (0, 0) => '-',
                    _ => '?',
                })
                .collect()
        };

        let mov = fixture("sound-6-channels.mov");
        assert_eq!(heard("same.mov", &mov), "LRC-lr");
        let layout = find(&mov, b"chan") + 8;
        for (tag, expected) in [(121u32, "LRC-lr"), (122, "LRlrC-"), (123, "LCRlr-"), (124, "CLRlr-"), (147, "LRC-lr")] {
            let mut bytes = mov.clone();
            bytes[layout..layout + 8].copy_from_slice(&[&(tag << 16 | 6).to_be_bytes()[..], &[0; 4]].concat());
            assert_eq!(heard("tag.mov", &bytes), expected, "{tag}");
        }

        // Another length of the atom changes those that it is in. The samples come before them.
        let resize = |bytes: &mut [u8], entry: &[u8], change: i32| {
            for name in [&b"moov"[..], b"trak", b"mdia", b"minf", b"stbl", b"stsd", entry] {
                let at = find(bytes, name) - 4;
                let size = u32::from_be_bytes(bytes[at..at + 4].try_into().expect("four bytes"));
                bytes[at..at + 4].copy_from_slice(&size.saturating_add_signed(change).to_be_bytes());
            }
        };
        for (labels, expected) in [([3u32, 1, 2, 5, 6, 4], "CLRlr-"), ([2, 1, 4, 3, 34, 33], "RL-Crl"), ([1, 1, 2, 2, 3, 3], "LRC-lr")] {
            let mut bytes = mov.clone();
            let list = labels.iter().flat_map(|label| [&label.to_be_bytes()[..], &[0; 16]].concat()).collect::<Vec<u8>>();
            resize(&mut bytes, b"sowt", list.len() as i32);
            let size = 24 + list.len() as u32;
            bytes[layout - 12..layout - 8].copy_from_slice(&size.to_be_bytes());
            bytes[layout..layout + 12].copy_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 6]);
            bytes.splice(layout + 12..layout + 12, list);
            assert_eq!(heard("labels.mov", &bytes), expected, "{labels:?}");
        }

        let mp4 = fixture("sound-6-channels.mp4");
        assert_eq!(heard("same.mp4", &mp4), "LRC-lr");
        let layout = find(&mp4, b"chnl") + 10;
        for (positions, expected) in [([2, 0, 1, 4, 5, 3], "CLRlr-"), ([1, 0, 3, 2, 9, 8], "RL-Crl")] {
            let mut bytes = mp4.clone();
            bytes[layout..layout + 6].copy_from_slice(&positions);
            assert_eq!(heard("positions.mp4", &bytes), expected, "{positions:?}");
        }

        // An atom that is cut short plays as if it weren't there. The list of labels has none of its six. The
        // lists of positions have three of six, and one with angles that are missing.
        let cut_list = [&[0u8; 11][..], &[6]].concat();
        let cuts: [(&[u8], &[u8], &[u8], &[u8]); 3] = [
            (&mov, b"chan", b"sowt", &cut_list),
            (&mp4, b"chnl", b"ipcm", &[1, 0, 2, 0, 1]),
            (&mp4, b"chnl", b"ipcm", &[1, 0, 2, 0, 1, 4, 5, 126]),
        ];
        for (file, atom, entry, content) in cuts {
            for num_channels in [6u8, 2] {
                let mut bytes = file.to_vec();
                let channels = find(&bytes, entry) + 21;
                bytes[channels] = num_channels;
                let at = find(&bytes, atom);
                let old_len = u32::from_be_bytes(bytes[at - 4..at].try_into().expect("four bytes"));
                let cut = [&(12 + content.len() as u32).to_be_bytes()[..], atom, &[0; 4], content].concat();
                resize(&mut bytes, entry, cut.len() as i32 - old_len as i32);
                bytes.splice(at - 4..at - 4 + old_len as usize, cut);
                let mut without = bytes.clone();
                without[at..at + 4].copy_from_slice(b"none");
                let sound = play("cut.mov", &bytes);
                assert!(sound.iter().any(|sample| *sample != 0.0), "{atom:?} with {num_channels} channels");
                assert_eq!(sound, play("none.mov", &without), "{atom:?} with {num_channels} channels");
            }
        }
    }

    #[test]
    fn wrong_lengths_in_a_file_do_not_hide_its_sound() {
        let play = |name: &str, ext: &str, bytes: &[u8]| {
            let path = std::env::temp_dir().join(format!("wrong-length-{}.{ext}", std::process::id()));
            std::fs::write(&path, bytes).expect("copy writes");
            let sound = Pipeline::open(&path, 0, 44100).and_then(|mut pipeline| pipeline.drain_all());
            std::fs::remove_file(&path).expect("copy removes");
            sound.unwrap_or_else(|err| panic!("{name}: {err}"))
        };

        let sound: Vec<u8> = (0..22050)
            .flat_map(|at| (((f64::from(at) * 0.06).sin() * 9000.0) as i16).to_le_bytes())
            .collect();
        let chunk = |tag: &[u8; 4], len: usize, body: &[u8]| {
            [tag.as_slice(), &(len as u32).to_le_bytes(), body].concat()
        };
        let format = |len: usize, bits: u8, extra: &[u8]| {
            let mut body = vec![1, 0, 1, 0, 0x44, 0xac, 0, 0, 0x88, 0x58, 1, 0, 2, 0, bits, 0];
            body.extend_from_slice(extra);
            chunk(b"fmt ", len, &body)
        };
        let wav = |riff_len: usize, chunks: &[&[u8]]| {
            [chunk(b"RIFF", riff_len, b"WAVE").as_slice(), &chunks.concat()].concat()
        };
        let (fmt, data) = (format(16, 16, &[]), chunk(b"data", sound.len(), &sound));
        let right = play("right", "wav", &wav(36 + sound.len(), &[&fmt, &data]));
        assert_eq!(right.len(), 22050);

        let all = 36 + sound.len();
        for (name, bytes) in [
            ("no file length", wav(0, &[&fmt, &data])),
            ("no lengths", wav(0, &[&fmt, &chunk(b"data", 0, &sound)])),
            ("unknown lengths", wav(0xffff_ffff, &[&fmt, &chunk(b"data", 0xffff_ffff, &sound)])),
            ("more sound than there is", wav(all, &[&fmt, &chunk(b"data", 3 * sound.len(), &sound)])),
            ("odd chunk with filler", wav(all, &[&fmt, &chunk(b"LIST", 7, b"INFOabc\0"), &data])),
            ("odd chunk without filler", wav(all, &[&fmt, &chunk(b"LIST", 7, b"INFOabc"), &data])),
            ("chunk over the sound", wav(all, &[&fmt, &chunk(b"LIST", 20, b"INFOabcd"), &data])),
            ("chunk past the end", wav(all, &[&fmt, &chunk(b"junk", 900_000, b"abcd"), &data])),
            ("long format", wav(all, &[&format(20, 16, &[2, 0, 0, 0]), &data])),
            ("12 bits in 16", wav(all, &[&format(16, 12, &[]), &data])),
        ] {
            assert!(play(name, "wav", &bytes) == right, "{name}");
        }

        // Files that can be longer than 4 GB have their lengths in a chunk of their own.
        let large = |marker: &[u8; 4], sizes: &[u8], after: &[u8]| {
            let data = chunk(b"data", 0xffff_ffff, &sound);
            [chunk(marker, 0xffff_ffff, b"WAVE").as_slice(), sizes, &fmt, &data, after].concat()
        };
        let sizes = |data_len: usize| {
            let lens = [all as u64, data_len as u64, 22050].map(u64::to_le_bytes).concat();
            chunk(b"ds64", 28, &[lens.as_slice(), &[0; 4]].concat())
        };
        let list = chunk(b"LIST", 4, b"INFO");
        for (name, bytes) in [
            ("RF64", large(b"RF64", &sizes(sound.len()), &list)),
            ("BW64", large(b"BW64", &sizes(sound.len()), &list)),
            ("RF64 that was cut off", large(b"RF64", &sizes(0), &[])),
            ("RF64 without its lengths", large(b"RF64", &[], &[])),
        ] {
            assert!(play(name, "wav", &bytes) == right, "{name}");
        }

        let flac = std::fs::read(fixture("audio-flac.flac")).expect("fixture reads");
        let right = play("right", "flac", &flac);
        // The marker, and the first block of 34 bytes with its 4 of header.
        let (first, rest) = flac.split_at(42);
        let comment = [&[4, 0, 0, 7], [0xf0, 0xff, 0xff, 0xff].as_slice(), b"abc"].concat();
        assert!(play("long comment", "flac", &[first, &comment, rest].concat()) == right, "long comment");
        let picture = [&[6, 0, 0, 14], [0, 0, 0, 3, 0, 0, 0, 10].as_slice(), b"image/"].concat();
        assert!(play("cut picture", "flac", &[first, &picture, rest].concat()) == right, "cut picture");
        let tag = [b"TAG".as_slice(), &[0; 125]].concat();
        assert!(play("tag at the end", "flac", &[&flac, tag.as_slice()].concat()) == right, "tag at the end");

        let mp3 = std::fs::read(fixture("audio-mp3.mp3")).expect("fixture reads");
        let tag_len = if mp3.starts_with(b"ID3") {
            10 + mp3[6..10].iter().fold(0, |len, byte| len << 7 | usize::from(*byte))
        } else {
            0
        };
        let bare = &mp3[tag_len..];
        let right = play("right", "mp3", bare);
        let title = b"TIT2\0\0\0\x03\0\0\0ab";
        for size in [[0, 0, 0, 13], [0, 0, 0, 20], [0, 3, 0x54, 0x60], [0x7f; 4]] {
            let tagged = [b"ID3\x03\0\0".as_slice(), &size, title, bare].concat();
            let heard = play("tag", "mp3", &tagged);
            // A tag that eats into the first frame can hide it, no more.
            let missing = right.len().abs_diff(heard.len());
            assert!(missing <= 2 * 1152, "a tag of size {size:?} hides {missing} samples");
        }
        let behind_zeros = [vec![0; 2_500_000].as_slice(), bare].concat();
        assert_eq!(play("zeros in front", "mp3", &behind_zeros).len(), right.len());
    }

    fn mutated_copy(name: &str, seed: u64) -> PathBuf {
        let mut bytes = std::fs::read(fixtures().join(name)).expect("fixture reads");
        let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for _ in 0..16 {
            let at = next() as usize % bytes.len();
            bytes[at] ^= (next() % 255 + 1) as u8;
        }
        let ext = name.rsplit('.').next().expect("extension");
        let path = std::env::temp_dir().join(format!("mutated-audio-{}-{seed}.{ext}", std::process::id()));
        std::fs::write(&path, bytes).expect("mutated copy writes");
        path
    }

    #[test]
    fn mutated_audio_files_end_cleanly() {
        use player_media::{MediaSession, StreamKind};
        let (mut opened, mut decoded) = (0, 0);
        for name in ["audio-flac.flac", "audio-mp3.mp3", "audio-ogg.ogg", "audio-alac.m4a", "audio-wav.wav", "h264.mp4"] {
            for seed in 0..8 {
                let path = mutated_copy(name, seed);
                let path_text = path.to_string_lossy().into_owned();
                let stream = MediaSession::open(&path_text).ok().and_then(|session| {
                    session.streams().into_iter().find(|stream| stream.kind == StreamKind::Audio)
                });
                if let Some(stream) = stream
                    && let Ok(mut pipeline) = Pipeline::open(&path_text, stream.index, 48000)
                {
                    opened += 1;
                    let mut ended = false;
                    for _ in 0..5000 {
                        let mut chunk = Vec::new();
                        match pipeline.next_chunk(&mut chunk) {
                            Ok(false) => decoded += chunk.len(),
                            Ok(true) | Err(_) => {
                                ended = true;
                                break;
                            }
                        }
                    }
                    assert!(ended, "{name} seed {seed}: decode did not end");
                }
                std::fs::remove_file(&path).expect("mutated copy removes");
            }
        }
        assert!(opened >= 30 && decoded > 0, "opened {opened}, decoded {decoded}");
    }

    #[test]
    fn drain_is_deterministic() {
        let mut first = open(&fixture("audio-flac.flac"), 48000);
        let mut second = open(&fixture("audio-flac.flac"), 48000);
        assert_eq!(first.drain_all().expect("drain"), second.drain_all().expect("drain"));
    }

    #[test]
    fn seek_continues_from_new_position() {
        let mut pipeline = open(&fixture("audio-wav.wav"), 48000);
        let mut before = Vec::new();
        pipeline.next_chunk(&mut before).expect("first chunk");
        assert!(!before.is_empty());
        pipeline.seek_seconds(2.0).expect("seek works");
        let mut after = Vec::new();
        let mut done = false;
        while !done {
            let mut chunk = Vec::new();
            done = pipeline.next_chunk(&mut chunk).expect("chunk after seek");
            after.extend_from_slice(&chunk);
        }
        let seconds = after.len() as f64 / 2.0 / 48000.0;
        assert!(
            (0.8..1.2).contains(&seconds),
            "expected ~1s after seek to 2.0, got {seconds:.2}s"
        );
    }

    #[test]
    fn rejects_unknown_stream_and_layout() {
        assert!(Pipeline::open(&fixture("audio-wav.wav"), 7, 48000).is_err());
        assert!(Pipeline::open(&fixture("audio-wav.wav"), 0, 0).is_err());
    }
}
