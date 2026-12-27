use player_media::{StreamInfo, StreamKind};
use symphonia::core::audio::{Channels, GenericAudioBufferRef, Position};
use symphonia::core::codecs::audio::well_known::{
    CODEC_ID_AAC, CODEC_ID_ADPCM_IMA_WAV, CODEC_ID_ADPCM_MS, CODEC_ID_ALAC, CODEC_ID_FLAC, CODEC_ID_MP1, CODEC_ID_MP2, CODEC_ID_MP3, CODEC_ID_OPUS,
    CODEC_ID_PCM_ALAW, CODEC_ID_PCM_F32BE, CODEC_ID_PCM_F32LE, CODEC_ID_PCM_F64BE, CODEC_ID_PCM_F64LE,
    CODEC_ID_PCM_MULAW, CODEC_ID_PCM_S16BE, CODEC_ID_PCM_S16LE, CODEC_ID_PCM_S24BE, CODEC_ID_PCM_S24LE,
    CODEC_ID_PCM_S32BE, CODEC_ID_PCM_S32LE, CODEC_ID_PCM_S8, CODEC_ID_PCM_U8,
    CODEC_ID_VORBIS,
};
use symphonia::core::codecs::audio::{
    AudioCodecId, AudioCodecParameters, AudioDecoder, AudioDecoderOptions,
};
use symphonia::core::errors::Error as CodecError;
use symphonia::core::packet::Packet;
use symphonia::core::units::{Duration, Timestamp};
use std::sync::Arc;

const AAC_HE_PROFILE: i32 = 4;
const AAC_HE_V2_PROFILE: i32 = 28;

pub struct DecodedAudio {
    pub sample_rate: u32,
    pub channels: Channels,
    pub frames: usize,
    pub pcm: Vec<f32>,
}

impl DecodedAudio {
    /// Leaves out what the encoder added at the start and at the end.
    fn trim(&mut self, (start, end): (f64, f64), duration: Option<f64>) {
        if start <= 0.0 && end <= 0.0 {
            return;
        }
        let frames = |seconds: f64| (seconds * f64::from(self.sample_rate)).round() as usize;
        // The decoder of ALAC leaves out the end by itself.
        let missing = frames(start + end + duration.unwrap_or(0.0)).saturating_sub(self.frames);
        let start = frames(start).min(self.frames);
        let end = frames(end).saturating_sub(missing).min(self.frames - start);
        let channels = self.channels.count();
        self.pcm.truncate((self.frames - end) * channels);
        self.pcm.drain(..start * channels);
        self.frames -= start + end;
    }
}

pub struct DecoderSession {
    decoder: PacketCodec,
    stream_index: usize,
    time_base: (i32, i32),
    cursor: Option<u64>,
    first_part: StreamInfo,
    /// The part of a joined file that the decoder is for, if it isn't the first one.
    part: Option<Arc<StreamInfo>>,
    is_reset: bool,
    /// The decoder of Opus leaves out the start of the file by itself, but not after a seek back to it.
    skips_start: bool,
}

enum PacketCodec {
    Symphonia(Box<dyn AudioDecoder>),
    /// ADPCM sound. Each block is decoded by itself.
    Blocks { decoder: Box<dyn AudioDecoder>, bytes: usize, frames: u32 },
    HighEfficiency {
        decoder: Box<rusty_aac::AacDecoder>,
        configuration: Option<Box<rusty_aac::config::StreamConfig>>,
        channels: Channels,
    },
}

fn parse_he_aac(configuration: &[u8]) -> Result<Option<Box<rusty_aac::config::StreamConfig>>, String> {
    if configuration.is_empty() {
        Ok(None)
    } else {
        rusty_aac::config::parse(configuration).map(|stream| Some(Box::new(stream))).map_err(|error| error.to_string())
    }
}

fn open_he_aac(configuration: Option<&rusty_aac::config::StreamConfig>) -> rusty_aac::AacDecoder {
    match configuration {
        None => rusty_aac::AacDecoder::new(),
        Some(stream) => rusty_aac::AacDecoder::with_stream_config(stream.clone()),
    }
}

fn codec_id_for_name(name: &str) -> Option<AudioCodecId> {
    match name {
        "aac" => Some(CODEC_ID_AAC),
        "alac" => Some(CODEC_ID_ALAC),
        "flac" => Some(CODEC_ID_FLAC),
        "mp1" => Some(CODEC_ID_MP1),
        "mp2" => Some(CODEC_ID_MP2),
        "mp3" => Some(CODEC_ID_MP3),
        "adpcm_ms" => Some(CODEC_ID_ADPCM_MS),
        "adpcm_ima_wav" => Some(CODEC_ID_ADPCM_IMA_WAV),
        "pcm_alaw" => Some(CODEC_ID_PCM_ALAW),
        "pcm_mulaw" => Some(CODEC_ID_PCM_MULAW),
        "opus" => Some(CODEC_ID_OPUS),
        "vorbis" => Some(CODEC_ID_VORBIS),
        "pcm_s8" => Some(CODEC_ID_PCM_S8),
        "pcm_u8" => Some(CODEC_ID_PCM_U8),
        "pcm_s16le" => Some(CODEC_ID_PCM_S16LE),
        "pcm_s16be" => Some(CODEC_ID_PCM_S16BE),
        "pcm_s24le" => Some(CODEC_ID_PCM_S24LE),
        "pcm_s24be" => Some(CODEC_ID_PCM_S24BE),
        "pcm_s32le" => Some(CODEC_ID_PCM_S32LE),
        "pcm_s32be" => Some(CODEC_ID_PCM_S32BE),
        "pcm_f32le" => Some(CODEC_ID_PCM_F32LE),
        "pcm_f32be" => Some(CODEC_ID_PCM_F32BE),
        "pcm_f64le" => Some(CODEC_ID_PCM_F64LE),
        "pcm_f64be" => Some(CODEC_ID_PCM_F64BE),
        _ => None,
    }
}

/// How many bytes a block of ADPCM sound has. The first samples are in its header, and the others have 4 bits.
fn block_bytes(codec: AudioCodecId, stream: &StreamInfo) -> Option<usize> {
    let (header_bytes, header_frames) = match codec {
        CODEC_ID_ADPCM_MS => (7, 2),
        CODEC_ID_ADPCM_IMA_WAV => (4, 1),
        _ => return None,
    };
    let frames = stream.frames_per_block.saturating_sub(header_frames) as usize;
    let channels = usize::try_from(stream.channels).unwrap_or(0);
    Some(header_bytes * channels + frames * channels / 2)
}

impl PacketCodec {
    fn open(stream: &StreamInfo) -> Result<Self, String> {
        if stream.kind != StreamKind::Audio {
            return Err(format!("stream {} is not audio", stream.index));
        }
        let codec = codec_id_for_name(&stream.codec_name).ok_or_else(|| {
            format!(
                "audio codec '{}' is not in the Symphonia closure",
                stream.codec_name
            )
        })?;
        let mut params = AudioCodecParameters::new();
        params.for_codec(codec);
        if stream.sample_rate > 0 {
            params.with_sample_rate(stream.sample_rate as u32);
        }
        if stream.channel_mask != 0 {
            if let Some(channels) =
                Position::from_bits(stream.channel_mask).map(Channels::Positioned)
            {
                params.with_channels(channels);
            }
        } else if stream.channels > 0 && stream.channels <= u16::MAX as i32 {
            params.with_channels(Channels::Discrete(stream.channels as u16));
        }
        if !stream.extradata.is_empty() {
            params.with_extra_data(stream.extradata.clone().into_boxed_slice());
        }
        Ok(if stream.codec_name == "aac" && matches!(stream.profile, AAC_HE_PROFILE | AAC_HE_V2_PROFILE) {
            let configuration = parse_he_aac(&stream.extradata)?;
            PacketCodec::HighEfficiency {
                decoder: Box::new(open_he_aac(configuration.as_deref())),
                configuration,
                channels: params.channels.clone().ok_or("HE-AAC stream has no channel layout")?,
            }
        } else {
            let blocks = block_bytes(codec, stream);
            if blocks.is_some() {
                params.with_frames_per_block(stream.frames_per_block.into());
                params.with_max_frames_per_packet(stream.frames_per_block.into());
            }
            let decoder = symphonia::default::get_codecs()
                .make_audio_decoder(&params, &AudioDecoderOptions::default())
                .map_err(|err| err.to_string())?;
            match blocks {
                Some(bytes) => PacketCodec::Blocks { decoder, bytes, frames: stream.frames_per_block },
                None => PacketCodec::Symphonia(decoder),
            }
        })
    }

    fn reset(&mut self) {
        match self {
            PacketCodec::Symphonia(decoder) | PacketCodec::Blocks { decoder, .. } => decoder.reset(),
            PacketCodec::HighEfficiency { decoder, configuration, .. } => {
                **decoder = open_he_aac(configuration.as_deref());
            }
        }
    }
}

impl DecoderSession {
    pub fn open(stream: &StreamInfo) -> Result<Self, String> {
        Ok(DecoderSession {
            decoder: PacketCodec::open(stream)?,
            stream_index: stream.index,
            time_base: stream.time_base,
            cursor: None,
            first_part: stream.clone(),
            part: None,
            is_reset: false,
            skips_start: stream.codec_name == "opus",
        })
    }

    pub fn stream_index(&self) -> usize {
        self.stream_index
    }

    pub fn time_base(&self) -> (i32, i32) {
        self.time_base
    }

    pub fn reset(&mut self) {
        self.decoder.reset();
        self.cursor = None;
        self.is_reset = true;
        self.skips_start = false;
    }

    /// Opens another decoder if the packet is from another part of a joined file.
    fn go_to_part(&mut self, part: Option<&Arc<StreamInfo>>) -> Result<(), String> {
        if part.map(Arc::as_ptr) != self.part.as_ref().map(Arc::as_ptr) {
            self.decoder = PacketCodec::open(part.map_or(&self.first_part, |part| part))?;
            self.part = part.cloned();
            self.skips_start = !self.is_reset && self.first_part.codec_name == "opus";
            // After a seek, the packet isn't the first one of its part.
            if self.is_reset {
                self.decoder.reset();
            }
        }
        self.is_reset = false;
        Ok(())
    }

    pub fn decode(&mut self, packet: &player_media::Packet) -> Result<DecodedAudio, String> {
        if packet.data.is_empty() {
            return Err("a piece of the sound is missing".to_owned());
        }
        self.go_to_part(packet.part.as_ref())?;
        let (num, den) = self.time_base;
        let den = if den == 0 { 1 } else { den };
        let num = if num == 0 { 1 } else { num };
        let to_ticks = |seconds: f64| (seconds * den as f64 / num as f64).round().max(0.0) as u64;
        let timestamp = packet.pts_seconds.map(to_ticks).or(self.cursor).unwrap_or(0);
        let duration = packet.duration_seconds.map(to_ticks).unwrap_or(0);
        let mut decoded = match &mut self.decoder {
            PacketCodec::HighEfficiency { decoder, channels, .. } => {
                let audio = decoder.decode(&packet.data, Some(timestamp.min(i64::MAX as u64) as i64))
                    .map_err(|error| error.to_string())?;
                if audio.channels as usize != channels.count() {
                    return Err("HE-AAC output channel layout changed".to_owned());
                }
                DecodedAudio {
                    sample_rate: audio.sample_rate,
                    channels: channels.clone(),
                    frames: audio.frames(),
                    pcm: audio.samples,
                }
            }
            PacketCodec::Blocks { decoder, bytes, frames } => {
                let mut all: Option<DecodedAudio> = None;
                for block in packet.data.chunks_exact(*bytes) {
                    let block = Packet::new(1, Timestamp::from(0), Duration::from(u64::from(*frames)), block);
                    let part = interleaved(&decoder.decode(&block).map_err(|err| err.to_string())?);
                    match &mut all {
                        None => all = Some(part),
                        Some(all) => {
                            all.frames += part.frames;
                            all.pcm.extend(part.pcm);
                        }
                    }
                }
                all.ok_or("the packet is shorter than a block")?
            }
            PacketCodec::Symphonia(decoder) => {
                let packet = Packet::new(
                    1,
                    Timestamp::from(timestamp.min(i64::MAX as u64) as i64),
                    Duration::from(duration),
                    packet.data.clone(),
                );
                match decoder.decode(&packet) {
                    Ok(decoded) => Ok(interleaved(&decoded)),
                    Err(CodecError::ResetRequired) => {
                        decoder.reset();
                        decoder.decode(&packet)
                            .map_err(|err| err.to_string())
                            .map(|decoded| interleaved(&decoded))
                    }
                    Err(err) => Err(err.to_string()),
                }?
            }
        };
        let (start, end) = packet.trim_seconds;
        self.skips_start &= start > 0.0;
        decoded.trim((if self.skips_start { 0.0 } else { start }, end), packet.duration_seconds);
        if decoded.sample_rate > 0 {
            let advance =
                decoded.frames as u64 * den as u64 / decoded.sample_rate as u64;
            self.cursor = Some(timestamp.saturating_add(advance));
        } else {
            self.cursor = Some(timestamp);
        }
        Ok(decoded)
    }
}

fn interleaved(decoded: &GenericAudioBufferRef<'_>) -> DecodedAudio {
    let spec = decoded.spec().clone();
    let mut pcm = Vec::with_capacity(decoded.frames() * spec.channels().count());
    decoded.copy_to_vec_interleaved::<f32>(&mut pcm);
    DecodedAudio {
        sample_rate: spec.rate(),
        channels: spec.channels().clone(),
        frames: decoded.frames(),
        pcm,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use player_media::MediaSession;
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

    fn audio_stream(session: &MediaSession) -> StreamInfo {
        session
            .streams()
            .into_iter()
            .find(|stream| stream.kind == StreamKind::Audio)
            .expect("audio stream")
    }

    fn drain(session: &mut MediaSession, decoder: &mut DecoderSession) -> (usize, DecodedAudio) {
        let mut total = 0;
        let mut last = None;
        while let Ok(packet) = session.read_packet() {
            if packet.stream_index != decoder.stream_index() {
                continue;
            }
            let decoded = decoder.decode(&packet).expect("packet decodes");
            total += decoded.frames;
            last = Some(decoded);
        }
        (total, last.expect("at least one audio packet"))
    }

    #[test]
    fn rejects_non_audio_stream() {
        let session = MediaSession::open(&fixture("h264.mp4")).expect("fixture opens");
        let video = session
            .streams()
            .into_iter()
            .find(|stream| stream.kind == StreamKind::Video)
            .expect("video stream");
        let err = match DecoderSession::open(&video) {
            Ok(_) => panic!("video must be rejected"),
            Err(err) => err,
        };
        assert!(err.contains("not audio"), "unexpected error: {err}");
    }

    #[test]
    fn rejects_unsupported_codec() {
        let stream = StreamInfo {
            index: 0,
            kind: StreamKind::Audio,
            codec_name: "ac3".to_string(), profile: -99,
            width: 0,
            height: 0,
            sample_rate: 48000,
            channels: 6,
            time_base: (1, 48000),
            duration_seconds: None,
            extradata: Vec::new(),
            channel_mask: 0,
            attached: false,
            default: false,
            forced: false,
            language: None,
            title: None,
            ..Default::default()
        };
        let err = match DecoderSession::open(&stream) {
            Ok(_) => panic!("ac3 must be rejected"),
            Err(err) => err,
        };
        assert!(
            err.contains("not in the Symphonia closure"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn synthesizes_missing_timestamps() {
        let mut session = MediaSession::open(&fixture("audio-wav.wav")).expect("fixture opens");
        let info = audio_stream(&session);
        let mut decoder = DecoderSession::open(&info).expect("wav session opens");
        let mut real = None;
        for _ in 0..16 {
            let packet = session.read_packet().expect("packet");
            if packet.stream_index != info.index {
                continue;
            }
            if packet.pts_seconds.is_none() {
                continue;
            }
            real = Some(packet);
            break;
        }
        let mut packet = real.expect("timestamped packet");
        packet.pts_seconds = None;
        let first = decoder.decode(&packet).expect("first packet starts at zero");
        assert!(first.frames > 0);
        packet.pts_seconds = None;
        let second = decoder.decode(&packet).expect("cursor advances synthesis");
        assert!(second.frames > 0);
    }

    #[test]
    fn decodes_each_audio_codec() {
        let cases = [
            ("audio-alac.m4a", "alac", 48000u32, 2usize),
            ("audio-flac.flac", "flac", 48000, 2),
            ("audio-mp3.mp3", "mp3", 48000, 2),
            ("audio-ogg.ogg", "opus", 48000, 2),
            ("audio-wav.wav", "pcm_s16le", 48000, 2),
            ("audio-mono.wav", "pcm_s16le", 48000, 1),
            ("surround51.wav", "pcm_s16le", 48000, 6),
            ("h264.mp4", "aac", 48000, 2),
        ];
        for (file, codec, rate, channels) in cases {
            let mut session = MediaSession::open(&fixture(file)).expect("fixture opens");
            let info = audio_stream(&session);
            assert_eq!(info.codec_name, codec, "{file}");
            let expected_tb = info.time_base;
            assert!(expected_tb.1 > 0, "{file}: time base must be positive");
            let mut decoder = DecoderSession::open(&info).expect("decoder opens");
            let (total, last) = drain(&mut session, &mut decoder);
            assert_eq!(last.sample_rate, rate, "{file}");
            assert_eq!(last.channels.count(), channels, "{file}");
            assert_eq!(info.sample_rate, rate as i32, "{file}");
            assert_eq!(info.channels, channels as i32, "{file}");
            assert!(total > 0, "{file}: no frames decoded");
            assert!(
                last.pcm.iter().all(|sample| sample.is_finite()),
                "{file}: non-finite PCM"
            );
            let duration = total as f64 / rate as f64;
            assert!(
                (2.5..3.6).contains(&duration),
                "{file}: decoded {duration:.2}s, expected ~3s"
            );
        }
    }

    /// An MP4 has the pre-skip and gain of Opus in big-endian, unlike every other container.
    #[test]
    fn opus_in_an_mp4_plays_from_its_start_at_its_gain() {
        let file = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/opus.mp4");
        let mut bytes = std::fs::read(file).expect("reads");
        let atom = bytes.windows(4).position(|name| name == b"dOps").expect("the atom") + 4;
        assert_eq!(bytes[atom + 2..atom + 4], 312u16.to_be_bytes());
        // Half as loud, in dB with 8 bits after the point.
        bytes[atom + 8..atom + 10].copy_from_slice(&(-1541i16).to_be_bytes());
        let quiet = std::env::temp_dir().join(format!("opus-gain-{}.mp4", std::process::id()));
        std::fs::write(&quiet, bytes).expect("writes");

        let play = |path: &str| {
            let mut session = MediaSession::open(path).expect("opens");
            let mut decoder = DecoderSession::open(&audio_stream(&session)).expect("decoder opens");
            let mut sound = Vec::new();
            while let Ok(packet) = session.read_packet() {
                sound.extend(decoder.decode(&packet).expect("decodes").pcm);
            }
            sound
        };
        let sound = play(file);
        let quiet_sound = play(quiet.to_str().expect("a UTF-8 path"));
        std::fs::remove_file(&quiet).expect("cleans up");

        // 51 packets of 20 ms hold one second, without what the encoder added at the start and at the end.
        assert_eq!(sound.len(), 48_000);
        assert_eq!(quiet_sound.len(), sound.len());
        let peak = |sound: &[f32]| sound.iter().fold(0.0f32, |peak, sample| peak.max(sample.abs()));
        assert!((peak(&quiet_sound) / peak(&sound) - 0.5).abs() < 0.001);
    }

    /// Internet radio recordings look like this. Each part has its own codec, rate and channels.
    #[test]
    fn an_ogg_joined_from_parts_plays_and_seeks_in_all_of_them() {
        let mut session = MediaSession::open(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/joined.ogg")).expect("opens");
        let length = session.duration_seconds().expect("a length");
        assert!((length - 3.0).abs() < 0.03, "it says {length}");
        let mut decoder = DecoderSession::open(&audio_stream(&session)).expect("decoder opens");

        // The tone for the next `seconds` from a time in the file, as the number of its waves.
        let mut tone = |session: &mut MediaSession, from: Option<f64>, seconds: f64| {
            if let Some(from) = from {
                session.seek_seconds(from).expect("seeks");
                decoder.reset();
            }
            let (mut waves, mut length, mut above, mut start) = (0, 0.0, false, None);
            while length < seconds {
                let packet = session.read_packet().expect("a packet");
                start = start.or(packet.pts_seconds);
                let audio = decoder.decode(&packet).expect("decodes");
                for frame in audio.pcm.chunks(audio.channels.count()) {
                    // Noise around 0 is no wave.
                    if above && frame[0] < -0.02 || !above && frame[0] > 0.02 {
                        above = !above;
                        waves += u32::from(above);
                    }
                }
                length += audio.frames as f64 / f64::from(audio.sample_rate);
            }
            (f64::from(waves) / length, start.expect("a time"))
        };

        for start in [0.0, 1.0, 2.0] {
            let (pitch, at) = tone(&mut session, None, 0.8);
            assert!((pitch / (440.0 * (start + 1.0)) - 1.0).abs() < 0.05, "{pitch} Hz from {start}");
            assert!((at - start).abs() < 0.03, "{start} is at {at}");
            while start < 2.0 && session.read_packet().expect("a packet").pts_seconds.expect("a time") < start + 0.97 {}
        }

        for from in [2.4, 0.3, 1.5, 1.1, 0.0, 2.9, 2.05, 1.95] {
            let (pitch, at) = tone(&mut session, Some(from), 0.1);
            let part = from.floor();
            assert!((pitch / (440.0 * (part + 1.0)) - 1.0).abs() < 0.3, "{pitch} Hz at {from}");
            assert!((from - 0.15..from + 0.01).contains(&at) && at > part - 0.03, "{from} is at {at}");
        }

        // The file is opened again after its end.
        while session.read_packet().is_ok() {}
        let (pitch, _) = tone(&mut session, Some(1.5), 0.2);
        assert!((pitch / 880.0 - 1.0).abs() < 0.1, "{pitch} Hz at 1.5 after the end");
    }

    /// The end of a part is found by halving the file, which can end up inside of the last page.
    #[test]
    fn the_end_of_a_part_of_an_ogg_is_found_inside_of_its_last_page() {
        let bytes = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/joined.ogg")).expect("reads");
        let checksum = |page: &[u8]| {
            page.iter().fold(0u32, |sum, byte| {
                (0..8).fold(sum ^ u32::from(*byte) << 24, |sum, _| sum << 1 ^ if sum >> 31 == 1 { 0x04c1_1db7 } else { 0 })
            })
        };

        // The pages of the first second, of which those after the headers have a time.
        let mut pages: Vec<&[u8]> = Vec::new();
        let mut rest = &bytes[..];
        while pages.is_empty() || rest[5] & 2 == 0 {
            let num_segments = usize::from(rest[26]);
            let size = 27 + num_segments + rest[27..27 + num_segments].iter().map(|size| usize::from(*size)).sum::<usize>();
            pages.push(&rest[..size]);
            rest = &rest[size..];
        }
        let time = |page: &[u8]| i64::from_le_bytes(page[6..14].try_into().unwrap());
        let (headers, sound) = pages.split_at(pages.iter().position(|page| time(page) > 0).expect("sound"));

        // The same second over and over, in one stream.
        let stream = |serial: u32, seconds: i64| {
            let sound = (0..seconds).flat_map(|second| sound.iter().map(move |page| (second, *page)));
            let pages = headers.iter().map(|page| (0, *page)).chain(sound);
            let mut out = Vec::new();
            for (number, (second, page)) in (0u32..).zip(pages) {
                let mut page = page.to_vec();
                if second + 1 < seconds {
                    page[5] &= !4;
                }
                let end = time(&page) + second * 44_100;
                page[6..14].copy_from_slice(&end.to_le_bytes());
                page[14..18].copy_from_slice(&serial.to_le_bytes());
                page[18..22].copy_from_slice(&number.to_le_bytes());
                page[22..26].fill(0);
                let sum = checksum(&page);
                page[22..26].copy_from_slice(&sum.to_le_bytes());
                out.extend(page);
            }
            out
        };
        let first = stream(1, 200);
        let second = stream(2, 200);
        assert!(first.len() > 100_000, "the parts are too small to be halved");

        let path = std::env::temp_dir().join(format!("two-parts-{}.ogg", std::process::id()));
        for cut in (0..10_000).step_by(100) {
            std::fs::write(&path, [&first[..], &second[..second.len() - cut]].concat()).expect("writes");
            let session = MediaSession::open(&path).expect("opens");
            let length = session.duration_seconds().expect("a length");
            assert!((380.0..400.1).contains(&length), "without {cut} bytes, it says {length}");
        }
        std::fs::remove_file(&path).expect("cleans up");
    }

    #[test]
    fn aac_carries_extradata() {
        let session = MediaSession::open(&fixture("h264.mp4")).expect("fixture opens");
        let info = audio_stream(&session);
        assert_eq!(info.codec_name, "aac");
        assert!(
            !info.extradata.is_empty(),
            "AAC without extradata cannot be configured"
        );
    }

    #[test]
    fn seek_resets_decode_position() {
        let mut session = MediaSession::open(&fixture("audio-wav.wav")).expect("fixture opens");
        let info = audio_stream(&session);
        let mut decoder = DecoderSession::open(&info).expect("decoder opens");
        let mut first_pts = None;
        for _ in 0..4 {
            let packet = session.read_packet().expect("packet");
            if packet.stream_index != info.index {
                continue;
            }
            if first_pts.is_none() {
                first_pts = packet.pts_seconds;
            }
        }
        session.seek_seconds(2.0).expect("seek works");
        decoder.reset();
        let mut after_pts = None;
        for _ in 0..32 {
            let packet = session.read_packet().expect("packet after seek");
            if packet.stream_index != info.index {
                continue;
            }
            let decoded = decoder.decode(&packet).expect("decodes after seek");
            assert!(decoded.frames > 0);
            after_pts = packet.pts_seconds;
            break;
        }
        let before = first_pts.expect("packets before seek");
        let after = after_pts.expect("packets after seek");
        assert!(
            after - before > 1.0,
            "seek did not advance: {before:.2} -> {after:.2}"
        );
    }

    #[test]
    fn sessions_are_independent() {
        let session = MediaSession::open(&fixture("audio-wav.wav")).expect("fixture opens");
        let info = audio_stream(&session);
        let mut first = DecoderSession::open(&info).expect("first opens");
        let mut second = DecoderSession::open(&info).expect("second opens");
        first.reset();
        let mut session2 = MediaSession::open(&fixture("audio-wav.wav")).expect("reopen");
        let packet = session2.read_packet().expect("packet");
        assert!(packet.stream_index == info.index);
        let decoded = second.decode(&packet).expect("independent session decodes");
        assert!(decoded.frames > 0);
    }
}

#[cfg(test)]
mod he_aac_tests {
    use super::*;
    use player_media::MediaSession;

    fn explicit_configuration(ps: bool) -> Vec<u8> {
        let fields = [(if ps { 29u32 } else { 5 }, 5), (6, 4),
            (if ps { 1 } else { 2 }, 4), (3, 4), (2, 5), (0, 3)];
        let mut bits = Vec::new();
        for (value, count) in fields {
            for bit in (0..count).rev() { bits.push(((value >> bit) & 1) as u8); }
        }
        bits.resize(bits.len().div_ceil(8) * 8, 0);
        bits.as_chunks::<8>().0.iter().map(|byte| byte.iter().fold(0u8, |value, bit| (value << 1) | bit)).collect()
    }

    #[test]
    fn explicit_and_implicit_he_aac_match_reference_bandwidth_and_stereo() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        for (name, ps) in [("he-aac", false), ("he-aac-v2", true)] {
            let mut media = MediaSession::open(root.join(format!("{name}.m4a")).to_str().unwrap()).unwrap();
            let stream = media.streams().into_iter().find(|s| s.kind == StreamKind::Audio).unwrap();
            assert_eq!(stream.profile, if ps { 28 } else { 4 });
            let mut packets = Vec::new();
            while let Ok(packet) = media.read_packet() {
                if packet.stream_index == stream.index { packets.push(packet); }
            }
            let bytes = std::fs::read(root.join(format!("{name}-reference.f32"))).unwrap();
            let reference: Vec<_> = bytes.as_chunks::<4>().0.iter().map(|bytes| f32::from_le_bytes(*bytes)).collect();
            for explicit in [false, true] {
                let mut info = stream.clone();
                if explicit { info.extradata = explicit_configuration(ps); }
                let mut decoder = DecoderSession::open(&info).unwrap();
                assert!(matches!(decoder.decoder, PacketCodec::HighEfficiency { .. }));
                let mut previous = None;
                for _ in 0..2 {
                    let mut pcm = Vec::new();
                    for packet in &packets {
                        let decoded = decoder.decode(packet).unwrap();
                        assert_eq!(decoded.sample_rate, 48_000);
                        assert_eq!(decoded.channels.count(), 2);
                        pcm.extend(decoded.pcm);
                    }
                    if let Some(previous) = previous { assert_eq!(pcm, previous); }
                    // What the encoder added at the start is left out.
                    let output = &pcm[..reference.len()];
                    let signal = reference.iter().map(|x| (*x as f64).powi(2)).sum::<f64>();
                    let error = output.iter().zip(&reference).map(|(a,b)| (*a as f64 - *b as f64).powi(2)).sum::<f64>();
                    assert!((error / signal).sqrt() < 0.0001, "{name}, explicit={explicit}");
                    let left: Vec<_> = output.iter().step_by(2).copied().collect();
                    let power = left.iter().map(|x| (*x as f64).powi(2)).sum::<f64>();
                    let high_band = left.windows(2).map(|w| (w[1] as f64 - w[0] as f64).powi(2)).sum::<f64>();
                    let stereo = output.as_chunks::<2>().0.iter().map(|frame| (frame[0] as f64 - frame[1] as f64).powi(2)).sum::<f64>();
                    assert!(high_band / power > 0.1, "{name}: high frequencies lost");
                    assert!(stereo / power > 0.5, "{name}: stereo collapsed");
                    previous = Some(pcm);
                    decoder.reset();
                }
            }
        }
    }
}
