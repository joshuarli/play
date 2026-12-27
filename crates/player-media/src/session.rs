#[cfg(feature = "test-oracle")]
use std::ffi::{c_int, c_void, CStr, CString};
use std::marker::PhantomData;
#[cfg(feature = "test-oracle")]
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::ptr;
#[cfg(feature = "test-oracle")]
use std::slice;

use player_core::input::classify_input;
use player_core::local_file::{LocalFile, LocalFileError, SeekWhence};
use symphonia::core::codecs::video::VideoLight;

use crate::error::MediaError;
use crate::mpa::Frames;
use crate::picture;
use crate::sys::*;

#[cfg(feature = "test-oracle")]
const AVIO_BUFFER_BYTES: usize = 32 * 1024;
#[cfg(feature = "test-oracle")]
const AV_NOPTS_VALUE: i64 = i64::MIN;
#[cfg(feature = "test-oracle")]
const PLAYBACK_DEMUXERS: &CStr = c"mov,matroska,avi,mp3,flac,wav,ogg";

#[allow(dead_code)]
struct ReaderState {
    file: LocalFile,
}

#[cfg(feature = "test-oracle")]
unsafe extern "C" fn io_read(
    opaque: *mut c_void,
    buf: *mut u8,
    buf_size: c_int,
) -> c_int {
    // SAFETY: opaque is the ReaderState pointer the session installed, and
    // buf has buf_size writable bytes for the call.
    let result = catch_unwind(AssertUnwindSafe(|| unsafe {
        let state = &mut *(opaque as *mut ReaderState);
        let out = slice::from_raw_parts_mut(buf, buf_size as usize);
        match state.file.read(out) {
            Ok(0) => AVERROR_EOF,
            Ok(read) => read as c_int,
            Err(_) => -5,
        }
    }));
    result.unwrap_or(-5)
}

#[cfg(feature = "test-oracle")]
unsafe extern "C" fn io_seek(
    opaque: *mut c_void,
    offset: i64,
    whence: c_int,
) -> i64 {
    // SAFETY: opaque is the ReaderState pointer the session installed.
    let result = catch_unwind(AssertUnwindSafe(|| unsafe {
        let state = &mut *(opaque as *mut ReaderState);
        if whence == AVSEEK_SIZE {
            return state.file.length().map(|length| length as i64).unwrap_or(-1);
        }
        let seek_whence = match whence {
            SEEK_SET => SeekWhence::Start,
            SEEK_CUR => SeekWhence::Current,
            SEEK_END => SeekWhence::End,
            _ => return -1,
        };
        state
            .file
            .seek(offset, seek_whence)
            .map(|position| position as i64)
            .unwrap_or(-1)
    }));
    result.unwrap_or(-1)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StreamKind {
    Video,
    Audio,
    Subtitle,
    Attachment,
    Data,
    Unknown,
}

#[derive(Debug, Clone)]
pub struct StreamInfo {
    pub index: usize,
    pub kind: StreamKind,
    pub codec_name: String,
    pub codec_tag: u32,
    pub profile: i32,
    pub level: i32,
    pub width: i32,
    pub height: i32,
    pub format: i32,
    pub bit_rate: i64,
    pub bits_per_coded_sample: i32,
    /// How many frames of ADPCM sound a block has, or 0.
    pub frames_per_block: u32,
    pub sample_rate: i32,
    pub channels: i32,
    pub time_base: (i32, i32),
    pub duration_seconds: Option<f64>,
    pub extradata: Vec<u8>,
    pub channel_mask: u64,
    /// The position bit of each channel, if they aren't in the order of the bits.
    pub channel_order: Vec<u64>,
    pub sample_aspect_ratio: (i32, i32),
    pub framerate: (i32, i32),
    pub field_order: i32,
    pub color_range: i32,
    pub color_primaries: i32,
    pub color_trc: i32,
    pub color_space: i32,
    pub light: VideoLight,
    pub chroma_location: i32,
    pub video_delay: i32,
    /// Whether the times of the packets only count them, in the order in which they are decoded.
    pub times_count_packets: bool,
    pub rotation: i32,
    pub attached: bool,
    pub default: bool,
    pub forced: bool,
    pub language: Option<String>,
    pub title: Option<String>,
}

impl Default for StreamInfo {
    fn default() -> Self {
        Self {
            index: 0,
            kind: StreamKind::Unknown,
            codec_name: String::new(),
            codec_tag: 0,
            profile: 0,
            level: 0,
            width: 0,
            height: 0,
            format: 0,
            bit_rate: 0,
            bits_per_coded_sample: 0,
            frames_per_block: 0,
            sample_rate: 0,
            channels: 0,
            time_base: (0, 0),
            duration_seconds: None,
            extradata: Vec::new(),
            channel_mask: 0,
            channel_order: Vec::new(),
            sample_aspect_ratio: (0, 0),
            framerate: (0, 0),
            field_order: 0,
            color_range: 0,
            color_primaries: 0,
            color_trc: 0,
            color_space: 0,
            light: VideoLight::default(),
            chroma_location: 0,
            video_delay: 0,
            times_count_packets: false,
            rotation: 0,
            attached: false,
            default: false,
            forced: false,
            language: None,
            title: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ChapterInfo {
    pub id: i64,
    pub start_seconds: f64,
    pub end_seconds: f64,
    pub title: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Attachment {
    pub stream_index: usize,
    pub codec_name: String,
    pub data: Vec<u8>,
    pub front_cover: bool,
}

#[derive(Debug, Clone)]
pub struct Packet {
    pub stream_index: usize,
    pub pts_seconds: Option<f64>,
    pub dts_seconds: Option<f64>,
    pub duration_seconds: Option<f64>,
    pub pts_ticks: Option<i64>,
    pub dts_ticks: Option<i64>,
    pub duration_ticks: Option<i64>,
    /// How many seconds of its sound the encoder added at the start and at the end. They aren't to be heard, and the
    /// time and the duration are without them.
    pub trim_seconds: (f64, f64),
    pub time_base: (i32, i32),
    pub keyframe: bool,
    pub data: Vec<u8>,
    /// How to decode it, if it is from a later part of a joined file. Each part has its own `Arc`.
    pub part: Option<std::sync::Arc<StreamInfo>>,
}

pub struct MediaSession {
    #[allow(dead_code)]
    context: *mut AvFormatContext,
    #[allow(dead_code)]
    io_context: *mut AvIoContext,
    #[allow(dead_code)]
    reader: *mut ReaderState,
    time_bases: Vec<(i32, i32)>,
    /// Where the media starts, if that is more than a second after 0. Times are given from there.
    start_seconds: f64,
    left_out: Vec<usize>,
    /// The streams as they were when the file was opened. A joined file changes them.
    opened: Vec<StreamInfo>,
    /// The sound of the part that is read now, if it isn't the first one of a joined file.
    part: Option<std::sync::Arc<StreamInfo>>,
    symphonia: Option<std::cell::RefCell<Box<dyn symphonia::core::formats::FormatReader>>>,
    symphonia_path: Option<std::path::PathBuf>,
    symphonia_eof: bool,
    /// The stream and time of the packet that was read last.
    last_time: Option<(usize, i64)>,
    avi: Option<std::cell::RefCell<oxideav_avi::demuxer::AviDemuxer>>,
    /// The tracks of an AVI whose chunks may not be frames.
    avi_frames: Vec<(usize, Frames)>,
    /// The frames that the last chunk ended and that aren't read yet.
    avi_waiting: std::collections::VecDeque<Packet>,
    _no_send: PhantomData<*mut ()>,
}

fn aac_profile_from_extradata(extradata: &[u8]) -> Option<i32> {
    struct Bits<'a> {
        bytes: &'a [u8],
        at: usize,
    }
    impl Bits<'_> {
        fn left(&self) -> usize {
            self.bytes.len() * 8 - self.at
        }
        fn peek(&self, count: u32) -> Option<u32> {
            let mut value = 0u32;
            for already in 0..count {
                let at = self.at + already as usize;
                value = (value << 1) | u32::from((self.bytes.get(at / 8)? >> (7 - at % 8)) & 1);
            }
            Some(value)
        }
        fn take(&mut self, count: u32) -> Option<u32> {
            let value = self.peek(count)?;
            self.at += count as usize;
            Some(value)
        }
        fn object_type(&mut self) -> Option<u32> {
            let first = self.take(5)?;
            Some(if first == 31 { 32 + self.take(6)? } else { first })
        }
        fn sample_rate(&mut self) -> Option<u32> {
            const RATES: [u32; 13] = [96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350];
            let index = self.take(4)?;
            if index == 15 {
                self.take(24)
            } else {
                RATES.get(index as usize).copied()
            }
        }
    }
    const CHANNELS: [u32; 15] = [0, 1, 2, 3, 4, 5, 6, 8, 0, 0, 0, 7, 8, 24, 8];
    let mut bits = Bits { bytes: extradata, at: 0 };
    let mut object_type = bits.object_type()?;
    let sample_rate = bits.sample_rate()?;
    let channels = *CHANNELS.get(bits.take(4)? as usize)?;
    let (mut sbr, mut ps, mut ext_object_type) = (-1i32, -1i32, 0u32);
    if object_type == 5 || object_type == 29 {
        if object_type == 29 {
            ps = 1;
        }
        ext_object_type = 5;
        sbr = 1;
        bits.sample_rate()?;
        object_type = bits.object_type()?;
        if object_type == 23 {
            bits.take(4)?;
        }
    }
    if object_type == 42 {
        return i32::try_from(object_type).ok().map(|object_type| object_type - 1);
    }
    if matches!(object_type, 1..=4 | 20..=22) {
        bits.take(1)?;
    }
    if ext_object_type != 5 {
        while bits.left() > 15 {
            if bits.peek(11)? != 0x2b7 {
                bits.take(1)?;
                continue;
            }
            bits.take(11)?;
            ext_object_type = bits.object_type()?;
            if ext_object_type == 5 {
                sbr = bits.take(1)? as i32;
                if sbr == 1 && bits.sample_rate()? == sample_rate {
                    sbr = -1;
                }
            }
            if bits.left() > 11 && bits.peek(11) == Some(0x548) {
                bits.take(11)?;
                ps = bits.take(1)? as i32;
            }
            break;
        }
    }
    if sbr == 0 {
        ps = 0;
    }
    if (ps == -1 && object_type != 2) || channels & !1 != 0 {
        ps = 0;
    }
    if ps == 1 {
        Some(28)
    } else if sbr == 1 {
        Some(4)
    } else {
        i32::try_from(object_type).ok().map(|object_type| object_type - 1)
    }
}

struct LocalSource {
    file: LocalFile,
}

impl LocalSource {
    fn open(path: &std::path::Path) -> Result<Self, LocalFileError> {
        Ok(Self { file: LocalFile::open_read(path)? })
    }
}

fn local_io(error: LocalFileError) -> std::io::Error {
    std::io::Error::other(error.to_string())
}

impl std::io::Read for LocalSource {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.file.read(buf).map_err(local_io)
    }
}

impl std::io::Seek for LocalSource {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        let (offset, whence) = match pos {
            std::io::SeekFrom::Start(offset) => (offset as i64, SeekWhence::Start),
            std::io::SeekFrom::End(offset) => (offset, SeekWhence::End),
            std::io::SeekFrom::Current(offset) => (offset, SeekWhence::Current),
        };
        self.file.seek(offset, whence).map_err(local_io)
    }
}

impl symphonia::core::io::MediaSource for LocalSource {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        // A file that is still being copied or downloaded grows.
        self.file.length().ok()
    }
}

fn track_time_base(track: &symphonia::core::formats::Track) -> (i32, i32) {
    match track.time_base {
        Some(base) => (
            i32::try_from(base.numer.get()).unwrap_or(0),
            i32::try_from(base.denom.get()).unwrap_or(0),
        ),
        None => (0, 0),
    }
}

fn audio_codec_name(codec: symphonia::core::codecs::audio::AudioCodecId) -> String {
    use symphonia::core::codecs::audio::well_known::*;
    let name = match codec {
        CODEC_ID_PCM_S8 => "pcm_s8",
        CODEC_ID_PCM_U8 => "pcm_u8",
        CODEC_ID_PCM_S16LE => "pcm_s16le",
        CODEC_ID_PCM_S16BE => "pcm_s16be",
        CODEC_ID_PCM_S24LE => "pcm_s24le",
        CODEC_ID_PCM_S24BE => "pcm_s24be",
        CODEC_ID_PCM_S32LE => "pcm_s32le",
        CODEC_ID_PCM_S32BE => "pcm_s32be",
        CODEC_ID_PCM_F32LE => "pcm_f32le",
        CODEC_ID_PCM_F32BE => "pcm_f32be",
        CODEC_ID_PCM_F64LE => "pcm_f64le",
        CODEC_ID_PCM_F64BE => "pcm_f64be",
        CODEC_ID_PCM_ALAW => "pcm_alaw",
        CODEC_ID_PCM_MULAW => "pcm_mulaw",
        CODEC_ID_ADPCM_MS => "adpcm_ms",
        CODEC_ID_ADPCM_IMA_WAV => "adpcm_ima_wav",
        CODEC_ID_FLAC => "flac",
        CODEC_ID_ALAC => "alac",
        CODEC_ID_MP1 => "mp1",
        CODEC_ID_MP2 => "mp2",
        CODEC_ID_MP3 => "mp3",
        CODEC_ID_AAC => "aac",
        CODEC_ID_VORBIS => "vorbis",
        CODEC_ID_OPUS => "opus",
        _ => return format!("unknown-{codec:?}"),
    };
    name.to_string()
}

fn video_codec_name(codec: symphonia::core::codecs::video::VideoCodecId) -> Option<&'static str> {
    use symphonia::core::codecs::video::well_known::*;
    let name = match codec {
        CODEC_ID_H264 => "h264",
        CODEC_ID_HEVC => "hevc",
        CODEC_ID_AV1 => "av1",
        CODEC_ID_VP9 => "vp9",
        CODEC_ID_VP8 => "vp8",
        CODEC_ID_MPEG4 => "mpeg4",
        CODEC_ID_MJPEG => "mjpeg",
        _ => return None,
    };
    Some(name)
}

fn subtitle_codec_name(codec: symphonia::core::codecs::subtitle::SubtitleCodecId) -> Option<&'static str> {
    use symphonia::core::codecs::subtitle::well_known::*;
    match codec {
        CODEC_ID_SRT | CODEC_ID_TEXT_UTF8 => Some("subrip"),
        CODEC_ID_MOV_TEXT => Some("mov_text"),
        CODEC_ID_WEBVTT => Some("webvtt"),
        _ => None,
    }
}

fn pilot_track_supported(params: &Option<symphonia::core::codecs::CodecParameters>) -> bool {
    use symphonia::core::codecs::CodecParameters;
    matches!(
        params,
        Some(CodecParameters::Audio(_)) | Some(CodecParameters::Video(_)) | Some(CodecParameters::Subtitle(_))
    )
}

fn head(path: &std::path::Path) -> Option<[u8; 12]> {
    use std::io::Read;
    let mut head = [0u8; 12];
    std::fs::File::open(path).and_then(|mut file| file.read_exact(&mut head)).ok().map(|()| head)
}

fn is_avi(path: &std::path::Path) -> bool {
    head(path).is_some_and(|head| &head[..4] == b"RIFF" && &head[8..] == b"AVI ")
}

/// Films of older cameras, and those that QuickTime wrote before 2005, often don't start with the `ftyp` atom that the
/// probe looks for.
fn is_old_quicktime(path: &std::path::Path) -> bool {
    head(path).is_some_and(|head| matches!(&head[4..8], b"moov" | b"mdat" | b"wide" | b"skip" | b"free" | b"pnot"))
}

/// The probe looks for a stream in the first megabyte, and the pictures of an AVI often hold what looks like the start
/// of one, so an AVI is never given to it.
fn symphonia_pilot_open(path: &std::path::Path) -> Option<Box<dyn symphonia::core::formats::FormatReader>> {
    use symphonia::core::formats::probe::Hint;
    use symphonia::core::formats::FormatOptions;
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::MetadataOptions;
    if is_avi(path) {
        return None;
    }
    let source = LocalSource::open(path).ok()?;
    let mss = MediaSourceStream::new(Box::new(source), Default::default());
    let reader: Box<dyn symphonia::core::formats::FormatReader> = if is_old_quicktime(path) {
        Box::new(symphonia::default::formats::IsoMp4Reader::try_new(mss, FormatOptions::default()).ok()?)
    } else {
        symphonia::default::get_probe()
            .probe(&Hint::new(), mss, FormatOptions::default(), MetadataOptions::default())
            .ok()?
    };
    if !matches!(reader.format_info().short_name, "wave" | "flac" | "mp1" | "mp2" | "mp3" | "ogg" | "isomp4" | "matroska") {
        return None;
    }
    (!reader.tracks().is_empty()).then_some(reader)
}

fn visual_dimensions(data: &[u8], declared: Option<(u32, u32)>) -> (i32, i32) {
    if let Some((width, height)) = declared
        && width > 0
        && height > 0
    {
        return (width as i32, height as i32);
    }
    if data.len() >= 24 && data.starts_with(b"\x89PNG\r\n\x1a\n") {
        let width = i32::from_be_bytes([data[16], data[17], data[18], data[19]]);
        let height = i32::from_be_bytes([data[20], data[21], data[22], data[23]]);
        return (width, height);
    }
    let mut at = 2usize;
    while at + 9 < data.len() && data[at] == 0xff {
        let marker = data[at + 1];
        if marker == 0xda {
            break;
        }
        let length = usize::from(u16::from_be_bytes([data[at + 2], data[at + 3]]));
        if (0xc0..=0xcf).contains(&marker) && marker != 0xc4 && marker != 0xc8 && marker != 0xcc && length >= 7 {
            let height = i32::from(u16::from_be_bytes([data[at + 5], data[at + 6]]));
            let width = i32::from(u16::from_be_bytes([data[at + 7], data[at + 8]]));
            return (width, height);
        }
        if length < 2 {
            break;
        }
        at += 2 + length;
    }
    (0, 0)
}

fn pilot_visuals(reader: &mut Box<dyn symphonia::core::formats::FormatReader>) -> Vec<symphonia::core::meta::Visual> {
    match reader.metadata().skip_to_latest() {
        Some(revision) => revision.media.visuals.clone(),
        None => Vec::new(),
    }
}

fn video_extradata(params: &symphonia::core::codecs::video::VideoCodecParameters) -> Vec<u8> {
    use symphonia::core::codecs::video::well_known::extra_data::*;
    use symphonia::core::codecs::video::well_known::*;
    let wanted = match params.codec {
        CODEC_ID_H264 => Some(VIDEO_EXTRA_DATA_ID_AVC_DECODER_CONFIG),
        CODEC_ID_HEVC => Some(VIDEO_EXTRA_DATA_ID_HEVC_DECODER_CONFIG),
        CODEC_ID_AV1 => Some(VIDEO_EXTRA_DATA_ID_AV1_DECODER_CONFIG),
        CODEC_ID_VP9 | CODEC_ID_VP8 | CODEC_ID_MJPEG => return Vec::new(),
        _ => None,
    };
    if let Some(id) = wanted
        && let Some(item) = params.extra_data.iter().find(|item| item.id == id)
    {
        return item.data.to_vec();
    }
    params.extra_data.first().map_or_else(Vec::new, |item| item.data.to_vec())
}

fn pilot_streams(reader: &dyn symphonia::core::formats::FormatReader, visuals: &[symphonia::core::meta::Visual]) -> Vec<StreamInfo> {
    use symphonia::core::audio::{ChannelLabel, Channels};
    use symphonia::core::codecs::CodecParameters;
    use symphonia::core::formats::TrackFlags;
    let mut out = Vec::new();
    let start_seconds = track_start_seconds(reader);
    for (index, track) in reader.tracks().iter().enumerate() {
        let time_base = track_time_base(track);
        let duration_seconds = track_length_seconds(track, start_seconds);
        let flags = track.flags;
        let base = StreamInfo {
            index,
            time_base,
            duration_seconds,
            default: flags.contains(TrackFlags::DEFAULT),
            forced: flags.contains(TrackFlags::FORCED),
            language: track.language.clone(),
            title: track.title.clone(),
            ..Default::default()
        };
        match &track.codec_params {
            Some(CodecParameters::Audio(params)) => {
                let channel_order: Vec<u64> = match &params.channels {
                    Some(Channels::Custom(labels)) => (labels.iter())
                        .filter_map(|label| if let ChannelLabel::Positioned(position) = label { Some(position.bits()) } else { None })
                        .collect(),
                    _ => Vec::new(),
                };
                let channel_mask = match &params.channels {
                    Some(Channels::Custom(labels)) if labels.len() == channel_order.len() => channel_order.iter().fold(0, |all, bit| all | bit),
                    Some(Channels::Positioned(positions)) => positions.bits(),
                    Some(Channels::Discrete(count)) => symphonia::core::audio::Position::usual_for_count(u32::from(*count)).map_or(0, |positions| positions.bits()),
                    _ => 0,
                };
                let extradata = params.extra_data.as_ref().map_or_else(Vec::new, |data| data.to_vec());
                out.push(StreamInfo {
                    kind: StreamKind::Audio,
                    codec_name: audio_codec_name(params.codec),
                    profile: if params.codec == symphonia::core::codecs::audio::well_known::CODEC_ID_AAC {
                        aac_profile_from_extradata(&extradata).unwrap_or(-99)
                    } else {
                        -99
                    },
                    sample_rate: params.sample_rate.map_or(0, |rate| i32::try_from(rate).unwrap_or(0)),
                    channels: params.channels.as_ref().map_or(0, |channels| i32::try_from(channels.count()).unwrap_or(0)),
                    channel_mask,
                    channel_order,
                    frames_per_block: params.frames_per_block.map_or(0, |frames| u32::try_from(frames).unwrap_or(0)),
                    extradata: params.extra_data.as_ref().map_or_else(Vec::new, |data| data.to_vec()),
                    ..base
                });
            }
            Some(CodecParameters::Video(params)) => {
                let extradata = video_extradata(params);
                // The stream itself knows its colours best, and the container the shape of the pixels.
                let own = picture::stated(video_codec_name(params.codec).unwrap_or("unknown"), &extradata);
                let color = own.or(picture::Stated::from(params.color).with_light(params.light));
                out.push(StreamInfo {
                    kind: StreamKind::Video,
                    codec_name: video_codec_name(params.codec).unwrap_or("unknown").to_string(),
                    level: params.level.and_then(|level| i32::try_from(level).ok()).unwrap_or(-99),
                    width: params.width.map_or(0, i32::from),
                    height: params.height.map_or(0, i32::from),
                    color_range: color.range.unwrap_or(0),
                    color_primaries: color.primaries.unwrap_or(2),
                    color_trc: color.transfer.unwrap_or(2),
                    color_space: color.matrix.unwrap_or(2),
                    light: color.light,
                    chroma_location: color.chroma_location.unwrap_or(0),
                    sample_aspect_ratio: params.sample_aspect_ratio
                        .and_then(|(num, den)| Some((i32::try_from(num).ok()?, i32::try_from(den).ok()?)))
                        .or(own.pixel_aspect)
                        .unwrap_or((0, 0)),
                    rotation: params.rotation.unwrap_or(0),
                    extradata,
                    ..base
                });
            }
            Some(CodecParameters::Subtitle(params)) => {
                out.push(StreamInfo {
                    kind: StreamKind::Subtitle,
                    codec_name: subtitle_codec_name(params.codec).unwrap_or("unknown").to_string(),
                    extradata: params.extra_data.as_ref().map_or_else(Vec::new, |data| data.to_vec()),
                    ..base
                });
            }
            _ => {}
        }
    }
    let track_count = reader.tracks().len();
    for (offset, visual) in visuals.iter().enumerate() {
        let (width, height) = visual_dimensions(&visual.data, visual.dimensions.map(|size| (size.width, size.height)));
        let codec_name = match visual.media_type.as_deref() {
            Some(media_type) if media_type.contains("png") => "png",
            Some(media_type) if media_type.contains("jpeg") => "mjpeg",
            _ if visual.data.starts_with(&[0x89, b'P', b'N', b'G']) => "png",
            _ if visual.data.starts_with(&[0xff, 0xd8]) => "mjpeg",
            _ => "unknown",
        };
        out.push(StreamInfo {
            index: track_count + offset,
            kind: StreamKind::Video,
            codec_name: codec_name.to_string(),
            width,
            height,
            attached: true,
            ..Default::default()
        });
    }
    out
}

/// Where the first sound or picture is, if that is more than a second after 0. A piece of a live
/// stream keeps the times of the stream.
fn track_start_seconds(reader: &dyn symphonia::core::formats::FormatReader) -> f64 {
    use symphonia::core::codecs::CodecParameters;
    let played = reader.tracks().iter().filter(|track| {
        matches!(track.codec_params, Some(CodecParameters::Audio(_) | CodecParameters::Video(_)))
    });
    let starts = played.map(|track| {
        let time_base = track_time_base(track);
        if time_base.1 == 0 { 0.0 } else { track.start_ts.get() as f64 * time_base.0 as f64 / time_base.1 as f64 }
    });
    starts.reduce(f64::min).filter(|start| *start > 1.0).unwrap_or(0.0)
}

/// How long a track goes on after `start_seconds`. A stated length that isn't past the start doesn't
/// include it.
fn track_length_seconds(track: &symphonia::core::formats::Track, start_seconds: f64) -> Option<f64> {
    let time_base = track_time_base(track);
    let end = track.duration.filter(|_| time_base.1 != 0)?.get() as f64 * time_base.0 as f64 / time_base.1 as f64;
    Some(if end > start_seconds { end - start_seconds } else { end })
}

/// Whether decoders and time bases set up for one reader suit the other. Tags and lengths may differ.
fn same_streams(a: &[StreamInfo], b: &[StreamInfo]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same_stream(a, b))
}

fn same_stream(a: &StreamInfo, b: &StreamInfo) -> bool {
    (a.index, a.kind, &a.codec_name, a.time_base, &a.extradata) == (b.index, b.kind, &b.codec_name, b.time_base, &b.extradata)
        && (a.width, a.height, a.sample_rate, a.channels) == (b.width, b.height, b.sample_rate, b.channels)
}

fn pilot_tag_key(tag: &symphonia::core::meta::Tag) -> String {
    use symphonia::core::meta::StandardTag;
    if let Some(name) = matroska_tag_key(&tag.raw.key) {
        return name;
    }
    if let Some(standard) = &tag.std {
        let name = match standard {
            StandardTag::TrackTitle(_) | StandardTag::ChapterTitle(_) => "title",
            StandardTag::Artist(_) => "artist",
            StandardTag::Album(_) => "album",
            StandardTag::AlbumArtist(_) => "album_artist",
            StandardTag::Composer(_) => "composer",
            // iTunes has no other place for the composer.
            StandardTag::Writer(_) if tag.raw.key == "\u{a9}wrt" => "composer",
            StandardTag::Genre(_) => "genre",
            StandardTag::RecordingYear(_) | StandardTag::RecordingDate(_) => "date",
            // This is the only date of an M4A.
            StandardTag::ReleaseYear(_) | StandardTag::ReleaseDate(_) => "date",
            StandardTag::TrackNumber(_) => "track",
            StandardTag::DiscNumber(_) => "disc",
            StandardTag::Comment(_) => "comment",
            StandardTag::Encoder(_) => "encoder",
            // Fragments of a compound raw value (e.g. the totals half of
            // "2/12") carry no ffmpeg-contract key of their own: the raw
            // key belongs to the primary fragment, which the dedup in
            // metadata() already emitted. Suppress them.
            StandardTag::TrackTotal(_) | StandardTag::DiscTotal(_) => return String::new(),
            _ => return tag.raw.key.to_ascii_lowercase(),
        };
        return name.to_string();
    }
    tag.raw.key.to_ascii_lowercase()
}

/// The key of a Matroska tag that says what it is about, such as `ALBUM@TITLE`. FFmpeg writes all tags of a song or
/// film as those of its album or movie, which need no name of that.
fn matroska_tag_key(raw: &str) -> Option<String> {
    let (target, name) = raw.split_once('@')?;
    let is_whole = matches!(target, "ALBUM" | "MOVIE");
    let key = match name {
        "TITLE" if target == "ALBUM" => "album",
        "TITLE" if matches!(target, "MOVIE" | "TRACK" | "SONG" | "EPISODE") => "title",
        "ARTIST" | "ALBUM" | "ALBUM_ARTIST" | "COMPOSER" | "GENRE" | "COMMENT" | "ENCODER" => name,
        "DATE" | "DATE_RELEASED" | "DATE_RECORDED" => "date",
        "PART_NUMBER" => "track",
        _ if is_whole => name,
        _ => return None,
    };
    Some(key.to_ascii_lowercase())
}

/// A genre can be a number in the file.
fn pilot_tag_value(tag: &symphonia::core::meta::Tag) -> Option<String> {
    use symphonia::core::meta::{RawValue, StandardTag};
    match (&tag.std, &tag.raw.value) {
        (Some(StandardTag::Genre(genre)), _) => Some(genre.to_string()),
        (_, RawValue::String(value)) => Some(value.to_string()),
        // An M4A has the number and the total as two numbers.
        (Some(StandardTag::TrackNumber(number) | StandardTag::DiscNumber(number)), _) => Some(number.to_string()),
        _ => None,
    }
}

fn collect_chapters(group: &symphonia::core::meta::ChapterGroup, out: &mut Vec<ChapterInfo>) {
    use symphonia::core::meta::ChapterGroupItem;
    for item in &group.items {
        match item {
            ChapterGroupItem::Group(inner) => collect_chapters(inner, out),
            ChapterGroupItem::Chapter(chapter) => {
                let title = chapter.tags.iter().find_map(|tag| match &tag.raw.value {
                    symphonia::core::meta::RawValue::String(value) if pilot_tag_key(tag) == "title" => Some(value.to_string()),
                    _ => None,
                });
                out.push(ChapterInfo {
                    id: out.len() as i64,
                    start_seconds: chapter.start_time.as_secs_f64(),
                    end_seconds: chapter.end_time.map_or(chapter.start_time.as_secs_f64(), |end| end.as_secs_f64()),
                    title,
                });
            }
        }
    }
}

struct AviCodecResolver;

impl oxideav_core::CodecResolver for AviCodecResolver {
    fn resolve_tag(&self, ctx: &oxideav_core::ProbeContext) -> Option<oxideav_core::CodecId> {
        use oxideav_core::{CodecId, CodecTag};
        let id = |s: &'static str| Some(CodecId::new(s));
        match ctx.tag {
            CodecTag::Fourcc(fourcc) => match fourcc {
                b"MJPG" | b"AVRN" | b"LJPG" | b"JPGL" => id("mjpeg"),
                b"H264" | b"AVC1" | b"X264" | b"DAVC" => id("h264"),
                b"HEVC" | b"H265" | b"HVC1" | b"HEV1" | b"X265" => id("hevc"),
                b"MPG1" | b"MPEG" => id("mpeg1video"),
                b"MPG2" | b"MP2V" => id("mpeg2video"),
                b"XVID" | b"DIVX" | b"DX50" | b"MP4V" | b"FMP4" | b"M4S2" => id("mpeg4video"),
                b"MPG4" => id("msmpeg4v1"),
                b"MP42" => id("msmpeg4v2"),
                b"MP43" | b"DIV3" => id("msmpeg4v3"),
                b"H263" | b"U263" | b"M263" | b"S263" | b"L263" => id("h263"),
                b"VP80" => id("vp8"),
                b"VP90" => id("vp9"),
                b"AV01" => id("av1"),
                _ => None,
            },
            CodecTag::WaveFormat(tag) => match tag {
                0x0001 => match ctx.bits_per_sample {
                    Some(8) => id("pcm_u8"),
                    Some(24) => id("pcm_s24le"),
                    Some(32) => id("pcm_s32le"),
                    _ => id("pcm_s16le"),
                },
                0x0003 => id("pcm_f32le"),
                0x0006 => id("pcm_alaw"),
                0x0007 => id("pcm_mulaw"),
                0x0002 => id("adpcm_ms"),
                0x0011 => id("adpcm_ima_wav"),
                0x0050 => id("mp2"),
                0x0055 => id("mp3"),
                0x00ff | 0x1610 => id("aac"),
                0xfffe => {
                    let header = ctx.header?;
                    if header.len() < 40 {
                        return None;
                    }
                    let subtag = u16::from_le_bytes([header[24], header[25]]);
                    match subtag {
                        0x0001 => id("pcm_s16le"),
                        0x0003 => id("pcm_f32le"),
                        0x0055 => id("mp3"),
                        0x00ff | 0x1610 => id("aac"),
                        _ => None,
                    }
                }
                _ => None,
            },
            _ => None,
        }
    }
}

fn avi_codec_name(codec_id: &str) -> Option<&'static str> {
    match codec_id {
        "mpeg4video" => Some("mpeg4"),
        "mpeg1video" => Some("mpeg1video"),
        "mpeg2video" => Some("mpeg2video"),
        "msmpeg4v1" => Some("msmpeg4v1"),
        "msmpeg4v2" => Some("msmpeg4v2"),
        "msmpeg4v3" => Some("msmpeg4v3"),
        "h263" => Some("h263"),
        "h264" => Some("h264"),
        "hevc" => Some("hevc"),
        "vp8" => Some("vp8"),
        "vp9" => Some("vp9"),
        "av1" => Some("av1"),
        "mjpeg" => Some("mjpeg"),
        "pcm_s16le" => Some("pcm_s16le"),
        "pcm_s24le" => Some("pcm_s24le"),
        "pcm_s32le" => Some("pcm_s32le"),
        "pcm_u8" => Some("pcm_u8"),
        "pcm_f32le" => Some("pcm_f32le"),
        "pcm_alaw" => Some("pcm_alaw"),
        "pcm_mulaw" => Some("pcm_mulaw"),
        "adpcm_ms" => Some("adpcm_ms"),
        "adpcm_ima_wav" => Some("adpcm_ima_wav"),
        "mp2" => Some("mp2"),
        "mp3" => Some("mp3"),
        "aac" => Some("aac"),
        _ => None,
    }
}

fn avi_time_base(stream: &oxideav_core::StreamInfo) -> (i32, i32) {
    (
        i32::try_from(stream.time_base.0.num).unwrap_or(0),
        i32::try_from(stream.time_base.0.den).unwrap_or(0),
    )
}

fn avi_channel_mask(params: &oxideav_core::CodecParameters) -> u64 {
    use oxideav_core::ChannelPosition;
    if let Some(layout) = &params.channel_layout {
        let mut mask = 0u64;
        for position in layout.positions() {
            mask |= match position {
                ChannelPosition::FrontLeft => 0x1,
                ChannelPosition::FrontRight => 0x2,
                ChannelPosition::FrontCenter => 0x4,
                ChannelPosition::LowFrequency => 0x8,
                ChannelPosition::BackLeft => 0x10,
                ChannelPosition::BackRight => 0x20,
                ChannelPosition::FrontLeftOfCenter => 0x40,
                ChannelPosition::FrontRightOfCenter => 0x80,
                ChannelPosition::BackCenter => 0x100,
                ChannelPosition::SideLeft => 0x200,
                ChannelPosition::SideRight => 0x400,
                _ => 0,
            };
        }
        if mask != 0 {
            return mask;
        }
    }
    match params.channels {
        Some(1) => 0x4,
        Some(2) => 0x3,
        Some(3) => 0x7,
        Some(4) => 0x33,
        Some(5) => 0x37,
        Some(6) => 0x3f,
        Some(7) => 0x13f,
        Some(8) => 0x63f,
        _ => 0,
    }
}

/// The first samples of a block of ADPCM sound are in its header, and the others have 4 bits.
fn avi_frames_per_block(demuxer: &oxideav_avi::demuxer::AviDemuxer, stream: &oxideav_core::StreamInfo) -> u32 {
    let (header_bytes, header_frames) = match stream.params.codec_id.as_str() {
        "adpcm_ms" => (7, 2),
        "adpcm_ima_wav" => (4, 1),
        _ => return 0,
    };
    let bytes = demuxer.stream_block_align(stream.index).map_or(0, u32::from);
    let channels = stream.params.channels.map_or(0, u32::from);
    bytes.checked_sub(header_bytes * channels)
        .and_then(|bytes| (2 * bytes).checked_div(channels))
        .map_or(0, |frames| frames + header_frames)
}

fn avi_pilot_open(path: &std::path::Path) -> Option<oxideav_avi::demuxer::AviDemuxer> {
    use oxideav_core::Demuxer as _;
    if !is_avi(path) {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    let input: Box<dyn oxideav_core::ReadSeek> = Box::new(file);
    static RESOLVER: AviCodecResolver = AviCodecResolver;
    let demuxer = oxideav_avi::demuxer::open_avi(input, &RESOLVER).ok()?;
    (!demuxer.streams().is_empty()).then_some(demuxer)
}

fn avi_pilot_streams(demuxer: &oxideav_avi::demuxer::AviDemuxer) -> Vec<StreamInfo> {
    use oxideav_core::{Demuxer as _, MediaType};
    let mut out = Vec::new();
    for (index, stream) in demuxer.streams().iter().enumerate() {
        let time_base = avi_time_base(stream);
        let duration_seconds = stream.duration.and_then(|duration| {
            if time_base.1 == 0 {
                None
            } else {
                Some(duration as f64 * time_base.0 as f64 / time_base.1 as f64)
            }
        });
        let params = &stream.params;
        let Some(codec_name) = avi_codec_name(params.codec_id.as_str()).map(str::to_string) else {
            continue;
        };
        let base = StreamInfo {
            index,
            time_base,
            duration_seconds,
            language: params.language.clone(),
            ..Default::default()
        };
        match params.media_type {
            MediaType::Audio => out.push(StreamInfo {
                kind: StreamKind::Audio,
                codec_name,
                profile: -99,
                sample_rate: params.sample_rate.map_or(0, |rate| i32::try_from(rate).unwrap_or(0)),
                channels: params.channels.map_or(0, i32::from),
                channel_mask: avi_channel_mask(params),
                frames_per_block: avi_frames_per_block(demuxer, stream),
                extradata: params.extradata.clone(),
                ..base
            }),
            MediaType::Video => out.push(StreamInfo {
                kind: StreamKind::Video,
                codec_name,
                level: -99,
                width: params.width.map_or(0, |width| i32::try_from(width).unwrap_or(0)),
                height: params.height.map_or(0, |height| i32::try_from(height).unwrap_or(0)),
                color_range: 0,
                color_primaries: 2,
                color_trc: 2,
                color_space: 2,
                framerate: params.frame_rate.map_or((0, 0), |rate| {
                    (
                        i32::try_from(rate.num).unwrap_or(0),
                        i32::try_from(rate.den).unwrap_or(0),
                    )
                }),
                extradata: params.extradata.clone(),
                times_count_packets: true,
                ..base
            }),
            _ => {}
        }
    }
    out
}

/// The first packet of each video. An AVI has the settings of most codecs only there.
fn avi_first_pictures(path: &std::path::Path, streams: &[StreamInfo]) -> Vec<(usize, Vec<u8>)> {
    use oxideav_core::Demuxer as _;
    /// Sound that comes first in the file can have this many packets.
    const MOST_PACKETS: usize = 256;
    let mut wanted: Vec<usize> = streams.iter()
        .filter(|stream| stream.kind == StreamKind::Video && matches!(stream.codec_name.as_str(), "h264" | "hevc" | "mpeg4"))
        .map(|stream| stream.index)
        .collect();
    let mut out = Vec::new();
    // The session has a demuxer of its own, which stays at the start.
    let Some(mut demuxer) = (!wanted.is_empty()).then(|| avi_pilot_open(path)).flatten() else { return out };
    for _ in 0..MOST_PACKETS {
        let Ok(packet) = demuxer.next_packet() else { break };
        let index = packet.stream_index as usize;
        if let Some(at) = wanted.iter().position(|&stream| stream == index) && !packet.data.is_empty() {
            wanted.swap_remove(at);
            out.push((index, packet.data));
        }
        if wanted.is_empty() { break }
    }
    out
}

/// The streams of an AVI, with what the video itself says about its picture.
fn avi_opened_streams(demuxer: &oxideav_avi::demuxer::AviDemuxer, path: &std::path::Path) -> Vec<StreamInfo> {
    let mut streams = avi_pilot_streams(demuxer);
    let pictures = avi_first_pictures(path, &streams);
    for stream in streams.iter_mut().filter(|stream| stream.kind == StreamKind::Video) {
        let first = pictures.iter().find(|(index, _)| *index == stream.index);
        let own = picture::stated(&stream.codec_name, &stream.extradata)
            .or(first.map_or_else(Default::default, |(_, data)| picture::stated(&stream.codec_name, data)));
        stream.color_range = own.range.unwrap_or(0);
        stream.color_primaries = own.primaries.unwrap_or(2);
        stream.color_trc = own.transfer.unwrap_or(2);
        stream.color_space = own.matrix.unwrap_or(2);
        stream.light = own.light;
        stream.chroma_location = own.chroma_location.unwrap_or(0);
        stream.sample_aspect_ratio = avi_pixel_aspect(demuxer, stream).or(own.pixel_aspect).unwrap_or((0, 0));
    }
    streams
}

/// From the shape of the whole picture, which the header of an AVI can have.
fn avi_pixel_aspect(demuxer: &oxideav_avi::demuxer::AviDemuxer, stream: &StreamInfo) -> Option<(i32, i32)> {
    let index = u32::try_from(stream.index).ok()?;
    let (across, down) = demuxer.vprp_frame_aspect_ratio(index)?;
    let width = demuxer.vprp_frame_width_in_pixels(index)?;
    let height = demuxer.vprp_frame_height_in_lines(index)?;
    let (num, den) = (u64::from(across) * u64::from(height), u64::from(down) * u64::from(width));
    let (mut gcd, mut rest) = (num, den);
    while rest != 0 {
        (gcd, rest) = (rest, gcd % rest);
    }
    if num == 0 || den == 0 {
        return None;
    }
    Some((i32::try_from(num / gcd).ok()?, i32::try_from(den / gcd).ok()?))
}

impl MediaSession {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, MediaError> {
        Self::open_inner(path.as_ref(), true)
    }

    fn open_inner(path: impl AsRef<Path>, pilot_enabled: bool) -> Result<Self, MediaError> {
        #[cfg(feature = "test-oracle")]
        {
        static QUIET_PROBE_WARNINGS: std::sync::Once = std::sync::Once::new();
        QUIET_PROBE_WARNINGS.call_once(|| {
            // SAFETY: av_log_set_level only stores the global log threshold.
            unsafe { av_log_set_level(AV_LOG_ERROR) }
        });
        let version = unsafe { avformat_version() };
        if (version >> 16) & 0xff != AVFORMAT_VERSION_MAJOR {
            return Err(MediaError::Unsupported(format!(
                "libavformat major {} is not {}",
                (version >> 16) & 0xff,
                AVFORMAT_VERSION_MAJOR
            )));
        }
        }
        let local = match classify_input(path.as_ref(), false) {
            Ok(player_core::input::InputPath::Local(resolved)) => resolved,
            Err(error) => return Err(MediaError::Rejected(error.to_string())),
        };
        if pilot_enabled && let Some(pilot) = symphonia_pilot_open(&local) {
            let time_bases = pilot.tracks().iter().map(track_time_base).collect();
            let start_seconds = track_start_seconds(&*pilot);
            let is_known = pilot.tracks().iter().any(|track| pilot_track_supported(&track.codec_params));
            let session = Self {
                context: ptr::null_mut(),
                io_context: ptr::null_mut(),
                reader: ptr::null_mut(),
                time_bases,
                start_seconds,
                left_out: Vec::new(),
                opened: pilot_streams(&*pilot, &[]),
                part: None,
                symphonia: Some(std::cell::RefCell::new(pilot)),
                symphonia_path: Some(local.clone()),
                symphonia_eof: false,
                last_time: None,
                avi: None,
                avi_frames: Vec::new(),
                avi_waiting: Default::default(),
                _no_send: PhantomData,
            };
            return if is_known { Ok(session) } else { Err(session.none_readable()) };
        }
        if pilot_enabled && let Some(avi) = avi_pilot_open(&local) {
            use oxideav_core::Demuxer as _;
            let time_bases = avi.streams().iter().map(avi_time_base).collect();
            let opened = avi_opened_streams(&avi, &local);
            let is_known = !opened.is_empty();
            let avi_frames = opened.iter()
                .filter(|stream| matches!(stream.codec_name.as_str(), "mp1" | "mp2" | "mp3"))
                .map(|stream| (stream.index, Frames::default()))
                .collect();
            let session = Self {
                context: ptr::null_mut(),
                io_context: ptr::null_mut(),
                reader: ptr::null_mut(),
                time_bases,
                start_seconds: 0.0,
                left_out: Vec::new(),
                opened,
                part: None,
                symphonia: None,
                symphonia_path: None,
                symphonia_eof: false,
                last_time: None,
                avi: Some(std::cell::RefCell::new(avi)),
                avi_frames,
                avi_waiting: Default::default(),
                _no_send: PhantomData,
            };
            return if is_known { Ok(session) } else { Err(session.none_readable()) };
        }
        if pilot_enabled {
            let _ = LocalFile::open_read(&local).map_err(|error| MediaError::Open(error.to_string()))?;
            return Err(MediaError::Unsupported(
                "unsupported container: no Rust demuxer accepts this file".to_string(),
            ));
        }
        #[cfg(feature = "test-oracle")]
        {
        let file = LocalFile::open_read(&local).map_err(|error| MediaError::Open(error.to_string()))?;
        // SAFETY: avformat_alloc_context returns a live context or null.
        let context = unsafe { avformat_alloc_context() };
        if context.is_null() {
            return Err(MediaError::Open("avformat_alloc_context failed".to_owned()));
        }
        // SAFETY: context is a live AVFormatContext; its first field is the
        // AVClass that av_opt_set resolves format_whitelist through.
        let restricted = unsafe {
            av_opt_set(context as *mut c_void, c"format_whitelist".as_ptr(), PLAYBACK_DEMUXERS.as_ptr(), 0)
        };
        if restricted < 0 {
            // SAFETY: context is a live allocated context that nothing else owns.
            unsafe { avformat_free_context(context) };
            return Err(MediaError::Open(format!("format_whitelist: {restricted}")));
        }
        let reader = Box::into_raw(Box::new(ReaderState { file }));
        // The buffer is a lavf allocation: probing may reallocate it, so the
        // session frees whatever pointer the IO context holds at teardown.
        // SAFETY: av_malloc returns a live allocation or null.
        let io_buffer = unsafe { av_malloc(AVIO_BUFFER_BYTES) } as *mut u8;
        if io_buffer.is_null() {
            // SAFETY: reader came from Box::into_raw above and is owned here.
            drop(unsafe { Box::from_raw(reader) });
            // SAFETY: context is a live allocated context.
            unsafe { avformat_free_context(context) };
            return Err(MediaError::Open("av_malloc failed".to_owned()));
        }
        // SAFETY: the buffer and reader outlive the IO context; the session
        // frees all three in Drop.
        let io_context = unsafe {
            avio_alloc_context(
                io_buffer,
                AVIO_BUFFER_BYTES as c_int,
                0,
                reader as *mut c_void,
                Some(io_read),
                None,
                Some(io_seek),
            )
        };
        if io_context.is_null() {
            // SAFETY: reader came from Box::into_raw above and is owned here.
            drop(unsafe { Box::from_raw(reader) });
            // SAFETY: io_buffer is a live av_malloc allocation.
            unsafe { av_free(io_buffer as *mut c_void) };
            // SAFETY: context is a live allocated context.
            unsafe { avformat_free_context(context) };
            return Err(MediaError::Open("avio_alloc_context failed".to_owned()));
        }
        // SAFETY: context is live and owned; pb and flags are the mapped fields.
        unsafe {
            (*context).pb = io_context;
            (*context).flags |= AVFMT_FLAG_CUSTOM_IO;
        }
        let mut context_ptr = context;
        // SAFETY: null URL with a custom IO context probes the stream; the
        // path never reaches FFmpeg, so no protocol can resolve it.
        // The filename is a probing hint only: the preset custom IO context
        // means libavformat never opens it, so no protocol can resolve it.
        let url = CString::new(path.as_ref().as_os_str().as_encoded_bytes()).ok();
        let status = unsafe {
            avformat_open_input(
                &mut context_ptr,
                url.as_ref().map(|url| url.as_ptr()).unwrap_or(ptr::null()),
                ptr::null(),
                ptr::null_mut(),
            )
        };
        if status < 0 {
            // open_input consumes the context on failure and nulls the
            // pointer (proven against the pinned build in .work/tmp/s2probe):
            // never touch it here. The custom IO context was never adopted,
            // so it stays ours; free the current buffer pointer, which
            // probing may have reallocated.
            Self::free_io(io_context);
            // SAFETY: reader came from Box::into_raw above and is owned here.
            drop(unsafe { Box::from_raw(reader) });
            return Err(MediaError::Format(format!("avformat_open_input: {status}")));
        }
        // SAFETY: open_input replaced the pointer with the live session context.
        let context = context_ptr;
        let mut time_bases = Vec::new();
        // SAFETY: nb_streams/streams are valid after a successful open.
        let stream_count = unsafe { (*context).nb_streams as usize };
        if stream_count == 0 || stream_count > MAX_STREAMS {
            Self::close(context, io_context, reader);
            return Err(MediaError::Format("no usable streams".to_owned()));
        }
        for index in 0..stream_count {
            // SAFETY: index is below nb_streams.
            let time_base = unsafe { (*(*((*context).streams.add(index)))).time_base };
            time_bases.push((time_base.num, time_base.den));
        }
        // Stream info is best-effort: a failing probe still leaves a usable
        // context for containers that need none, but treat failure as an
        // error so truncated headers surface here instead of mid-playback.
        // SAFETY: context is live and exclusively owned.
        if unsafe { avformat_find_stream_info(context, ptr::null_mut()) } < 0 {
            Self::close(context, io_context, reader);
            return Err(MediaError::Format("avformat_find_stream_info failed".to_owned()));
        }
        Ok(Self {
            context,
            io_context,
            reader,
            time_bases,
            start_seconds: 0.0,
            left_out: Vec::new(),
            opened: Vec::new(),
            part: None,
            symphonia: None,
            symphonia_path: None,
            symphonia_eof: false,
            last_time: None,
            avi: None,
            avi_frames: Vec::new(),
            avi_waiting: Default::default(),
            _no_send: PhantomData,
        })
        }
        #[cfg(not(feature = "test-oracle"))]
        return Err(MediaError::Unsupported("unsupported container: no Rust demuxer accepts this file".to_string()))
    }

    /// Frees a custom IO context and its current buffer. The buffer pointer
    /// is always read back from the live context because probing may have
    /// reallocated it; freeing the original allocation instead would corrupt
    /// the heap.
    #[cfg(feature = "test-oracle")]
    fn free_io(io_context: *mut AvIoContext) {
        // SAFETY: the buffer pointer is read from the live IO context.
        unsafe { av_free((*io_context).buffer as *mut c_void) };
        // SAFETY: the IO context outlived the buffer free above.
        unsafe { av_free(io_context as *mut c_void) };
    }

    #[cfg(feature = "test-oracle")]
    fn close(
        context: *mut AvFormatContext,
        io_context: *mut AvIoContext,
        reader: *mut ReaderState,
    ) {
        let mut context_ptr = context;
        // SAFETY: all three parts are owned by the closing session.
        unsafe { avformat_close_input(&mut context_ptr) };
        // Mirror demux/demux_lavf.c: free the buffer, then the context.
        Self::free_io(io_context);
        // SAFETY: reader came from Box::into_raw in open and is owned here.
        drop(unsafe { Box::from_raw(reader) });
    }

    pub fn streams(&self) -> Vec<StreamInfo> {
        if self.avi.is_some() {
            return self.opened.clone();
        }
        if let Some(reader) = &self.symphonia {
            let mut reader = reader.borrow_mut();
            let visuals = pilot_visuals(&mut reader);
            let mut streams = pilot_streams(&**reader, &visuals);
            if self.part.is_some() {
                // A decoder that is opened for the stream starts with the first part.
                for (stream, opened) in streams.iter_mut().zip(&self.opened) {
                    *stream = opened.clone();
                }
            }
            return streams;
        }
        #[cfg(feature = "test-oracle")]
        {
        let mut out = Vec::new();
        // SAFETY: streams/nb_streams are valid for the open session.
        let count = unsafe { (*self.context).nb_streams as usize }.min(MAX_STREAMS);
        for index in 0..count {
            // SAFETY: index is below nb_streams; codecpar is set by the probe.
            let stream = unsafe { *(*self.context).streams.add(index) };
            let codecpar = unsafe { (*stream).codecpar };
            if codecpar.is_null() {
                continue;
            }
            // SAFETY: codecpar fields are plain data set by the probe.
            let params = unsafe { &*codecpar };
            let kind = match params.codec_type {
                AVMEDIA_TYPE_VIDEO => StreamKind::Video,
                AVMEDIA_TYPE_AUDIO => StreamKind::Audio,
                AVMEDIA_TYPE_SUBTITLE => StreamKind::Subtitle,
                AVMEDIA_TYPE_ATTACHMENT => StreamKind::Attachment,
                AVMEDIA_TYPE_DATA => StreamKind::Data,
                _ => StreamKind::Unknown,
            };
            // SAFETY: descriptor lookup only reads static tables.
            let codec_name = unsafe {
                let descriptor = avcodec_descriptor_get(params.codec_id);
                if descriptor.is_null() || (*descriptor).name.is_null() {
                    format!("unknown-{}", params.codec_id)
                } else {
                    CStr::from_ptr((*descriptor).name).to_string_lossy().into_owned()
                }
            };
            // SAFETY: extradata is plain data set by the probe.
            let extradata: Vec<u8> = unsafe {
                if (*codecpar).extradata.is_null() || (*codecpar).extradata_size <= 0 {
                    Vec::new()
                } else {
                    std::slice::from_raw_parts(
                        (*codecpar).extradata as *const u8,
                        (*codecpar).extradata_size as usize,
                    )
                    .to_vec()
                }
            };
            let profile = unsafe { (*codecpar).profile };
            let derived_profile = profile == AV_PROFILE_UNKNOWN && codec_name == "aac";
            let profile = if derived_profile {
                aac_profile_from_extradata(&extradata).unwrap_or(profile)
            } else {
                profile
            };
            // SAFETY: ch_layout is plain data set by the probe.
            let mut channels = unsafe { (*codecpar).ch_layout.nb_channels };
            // SAFETY: the mask is valid when the layout order is native.
            let mut channel_mask = unsafe {
                if (*codecpar).ch_layout.order == 1 {
                    (*codecpar).ch_layout.u.mask
                } else {
                    0
                }
            };
            if derived_profile && profile == 28 {
                channels = 2;
                channel_mask = 0x3;
            }
            let time_base = self.time_bases.get(index).copied().unwrap_or((0, 0));
            // SAFETY: metadata reads only the stream dictionary.
            let language = unsafe { dict_value((*stream).metadata, "language") };
            let title = unsafe { dict_value((*stream).metadata, "title") };
            out.push(StreamInfo {
                index,
                kind,
                codec_name,
                codec_tag: params.codec_tag,
                profile,
                level: params.level,
                width: params.width,
                height: params.height,
                format: params.format,
                bit_rate: params.bit_rate,
                bits_per_coded_sample: params.bits_per_coded_sample,
                frames_per_block: 0,
                sample_rate: params.sample_rate,
                sample_aspect_ratio: (params.sample_aspect_ratio.num, params.sample_aspect_ratio.den),
                framerate: (params.framerate.num, params.framerate.den),
                field_order: params.field_order,
                color_range: params.color_range,
                color_primaries: params.color_primaries,
                color_trc: params.color_trc,
                color_space: params.color_space,
                light: VideoLight::default(),
                chroma_location: params.chroma_location,
                video_delay: params.video_delay,
                times_count_packets: false,
                rotation: 0,
                // SAFETY: ch_layout is plain data set by the probe.
                channels,
                channel_mask,
                channel_order: Vec::new(),
                time_base,
                // SAFETY: duration is plain data set by the probe.
                duration_seconds: unsafe {
                    let duration = (*stream).duration;
                    if duration < 0 || time_base.1 == 0 {
                        None
                    } else {
                        Some(duration as f64 * time_base.0 as f64 / time_base.1 as f64)
                    }
                },
                extradata,
                // SAFETY: disposition is plain data set by the probe.
                attached: unsafe { (*stream).disposition } & AV_DISPOSITION_ATTACHED_PIC != 0,
                // SAFETY: disposition is plain data set by the probe.
                default: unsafe { (*stream).disposition } & AV_DISPOSITION_DEFAULT != 0,
                // SAFETY: disposition is plain data set by the probe.
                forced: unsafe { (*stream).disposition } & AV_DISPOSITION_FORCED != 0,
                language,
                title,
            });
        }
        out
        }
        #[cfg(not(feature = "test-oracle"))]
        Vec::new()
    }

    /// The number of tracks in the file, with those that `streams` leaves out because their codec is not known.
    /// Pictures in the tags are no tracks.
    pub fn track_count(&self) -> usize {
        use oxideav_core::Demuxer as _;
        match (&self.symphonia, &self.avi) {
            (Some(reader), _) => reader.borrow().tracks().len(),
            (_, Some(demuxer)) => demuxer.borrow().streams().len(),
            _ => self.streams().iter().filter(|stream| !stream.attached).count(),
        }
    }

    /// Whether a track only holds the titles of the chapters.
    pub fn is_chapters(&self, index: usize) -> bool {
        use symphonia::core::formats::TrackFlags;
        let reader = self.symphonia.as_ref().map(|reader| reader.borrow());
        reader.is_some_and(|reader| reader.tracks().get(index).is_some_and(|track| track.flags.contains(TrackFlags::CHAPTERS)))
    }

    /// Names a track by its place in the file and what the file calls its codec.
    pub fn track_name(&self, index: usize) -> String {
        use oxideav_core::Demuxer as _;
        let codec = match (&self.symphonia, &self.avi) {
            (Some(reader), _) => reader.borrow().tracks().get(index).and_then(|track| track.codec_tag.clone()),
            (_, Some(demuxer)) => demuxer.borrow().streams().get(index).map(|stream| stream.params.codec_id.as_str().to_string()),
            _ => None,
        };
        // The name comes from the file, which may hold anything.
        let codec = codec.map(|codec| codec.trim_start_matches("avi:").escape_debug().take(40).collect::<String>());
        format!("track {} ({})", index + 1, codec.as_deref().unwrap_or("unknown codec"))
    }

    fn none_readable(&self) -> MediaError {
        let names: Vec<String> = (0..self.track_count()).map(|index| self.track_name(index)).collect();
        MediaError::Unsupported(format!("cannot read {}", names.join(", ")))
    }

    pub fn metadata(&self) -> Vec<(String, String)> {
        if let Some(demuxer) = &self.avi {
            use oxideav_core::Demuxer as _;
            return demuxer
                .borrow()
                .metadata()
                .iter()
                .filter(|(key, _)| !key.starts_with("avi:"))
                .cloned()
                .collect();
        }
        if let Some(reader) = &self.symphonia {
            let mut reader = reader.borrow_mut();
            let mut out = Vec::new();
            if let Some(revision) = reader.metadata().skip_to_latest() {
                let revision = revision.clone();
                // ffmpeg exposes one metadata entry per raw comment.
                // Symphonia may split one comment into several standard
                // tags (the totals half of "2/12"); dedup by the raw key
                // so compound comments surface exactly once. A song can
                // have several artists, each in a comment of its own,
                // which are joined as ffmpeg does it.
                let mut seen = std::collections::HashMap::<String, usize>::new();
                for tag in &revision.media.tags {
                    let mut key = pilot_tag_key(tag);
                    // An MKV can say the same of the song and of its album. The song comes first.
                    let is_known = |key: &str| out.iter().any(|(known, _): &(String, String)| known == key);
                    if tag.raw.key == "ALBUM@ARTIST" && is_known("artist") && !seen.contains_key("album@artist") {
                        key = "album_artist".to_string();
                    }
                    if tag.raw.key.contains('@') && !seen.contains_key(&tag.raw.key.to_ascii_lowercase()) && is_known(&key) {
                        continue;
                    }
                    if key.is_empty() {
                        // Split-off fragments never consume the raw key.
                        use symphonia::core::meta::{RawValue, StandardTag};
                        if let Some(StandardTag::TrackTotal(total) | StandardTag::DiscTotal(total)) = &tag.std
                            && !matches!(tag.raw.value, RawValue::String(_))
                            && let Some(&at) = seen.get(&tag.raw.key.to_ascii_lowercase())
                        {
                            out[at].1 += &format!("/{total}");
                        }
                        continue;
                    }
                    let Some(value) = pilot_tag_value(tag) else {
                        continue;
                    };
                    let raw_key = tag.raw.key.to_ascii_lowercase();
                    if let Some(&at) = seen.get(&raw_key) {
                        let (key, values): &mut (String, String) = &mut out[at];
                        if matches!(key.as_str(), "artist" | "album_artist" | "composer" | "genre")
                            && !values.split(';').any(|known| known == value)
                        {
                            *values += ";";
                            *values += &value;
                        }
                        continue;
                    }
                    seen.insert(raw_key, out.len());
                    out.push((key, value));
                }
            }
            return out;
        }
        #[cfg(feature = "test-oracle")]
        {
        // SAFETY: the format dictionary is valid for the open session.
        unsafe { dict_entries((*self.context).metadata) }
        }
        #[cfg(not(feature = "test-oracle"))]
        Vec::new()
    }

    pub fn stream_metadata(&self, index: usize) -> Vec<(String, String)> {
        if let Some(demuxer) = &self.avi {
            use oxideav_core::Demuxer as _;
            let demuxer = demuxer.borrow();
            return match demuxer.streams().get(index).and_then(|stream| stream.params.language.as_ref()) {
                Some(language) => vec![("language".to_string(), language.clone())],
                None => Vec::new(),
            };
        }
        if let Some(reader) = &self.symphonia {
            let reader = reader.borrow();
            let Some(track) = reader.tracks().get(index) else {
                return Vec::new();
            };
            let mut entries = Vec::new();
            if let Some(language) = track.language.as_ref() {
                entries.push(("language".to_string(), language.clone()));
            }
            if let Some(title) = track.title.as_ref() {
                entries.push(("title".to_string(), title.clone()));
            }
            if let Some(handler_name) = track.handler_name.as_ref() {
                entries.push(("handler_name".to_string(), handler_name.clone()));
            }
            return entries;
        }
        #[cfg(feature = "test-oracle")]
        {
        // SAFETY: streams/nb_streams are valid for the open session.
        let count = unsafe { (*self.context).nb_streams as usize };
        if index >= count {
            return Vec::new();
        }
        // SAFETY: index is below nb_streams.
        let stream = unsafe { *(*self.context).streams.add(index) };
        if stream.is_null() {
            return Vec::new();
        }
        // SAFETY: the stream dictionary is valid for the open session.
        unsafe { dict_entries((*stream).metadata) }
        }
        #[cfg(not(feature = "test-oracle"))]
        Vec::new()
    }

    /// The length, and where a seek lands, no longer depend on these tracks.
    pub fn leave_out(&mut self, tracks: Vec<usize>) {
        self.left_out = tracks;
    }

    pub fn duration_seconds(&self) -> Option<f64> {
        if let Some(demuxer) = &self.avi {
            use oxideav_core::Demuxer as _;
            let demuxer = demuxer.borrow();
            let mut best: Option<f64> = None;
            for (index, (stream, time_base)) in demuxer.streams().iter().zip(self.time_bases.iter()).enumerate() {
                if let Some(duration) = stream.duration
                    && time_base.1 != 0
                    && !self.left_out.contains(&index)
                {
                    let seconds = duration as f64 * time_base.0 as f64 / time_base.1 as f64;
                    best = Some(best.map_or(seconds, |current: f64| current.max(seconds)));
                }
            }
            return best;
        }
        if let Some(reader) = &self.symphonia {
            let reader = reader.borrow();
            let mut best: Option<f64> = None;
            for (index, track) in reader.tracks().iter().enumerate() {
                if let Some(seconds) = track_length_seconds(track, self.start_seconds)
                    && !self.left_out.contains(&index)
                {
                    best = Some(best.map_or(seconds, |current: f64| current.max(seconds)));
                }
            }
            return best;
        }
        #[cfg(feature = "test-oracle")]
        {
        // SAFETY: duration is plain data set by the probe.
        let duration = unsafe { (*self.context).duration };
        if duration < 0 {
            None
        } else {
            Some(duration as f64 / 1_000_000.0)
        }
        }
        #[cfg(not(feature = "test-oracle"))]
        None
    }

    /// Frame rate of the first video stream that is not cover art. Uses the
    /// probe's average rate, falling back to the raw rate when the average is
    /// unset. None when no video stream exists or neither rate is known.
    pub fn video_frame_rate(&self) -> Option<f64> {
        if let Some(demuxer) = &self.avi {
            use oxideav_core::{Demuxer as _, MediaType};
            let demuxer = demuxer.borrow();
            for stream in demuxer.streams() {
                let params = &stream.params;
                if params.media_type != MediaType::Video {
                    continue;
                }
                if let Some(rate) = params.frame_rate
                    && rate.num > 0
                    && rate.den > 0
                {
                    return Some(rate.num as f64 / rate.den as f64);
                }
            }
            return None;
        }
        if let Some(reader) = &self.symphonia {
            let reader = reader.borrow();
            for (index, track) in reader.tracks().iter().enumerate() {
                if !matches!(track.codec_params, Some(symphonia::core::codecs::CodecParameters::Video(_))) {
                    continue;
                }
                let (Some(duration), Some(frames)) = (track.duration, track.num_frames) else {
                    continue;
                };
                let time_base = self.time_bases.get(index).copied().unwrap_or((0, 0));
                if time_base.1 == 0 || frames == 0 {
                    continue;
                }
                let seconds = duration.get() as f64 * time_base.0 as f64 / time_base.1 as f64;
                if seconds > 0.0 {
                    return Some(frames as f64 / seconds);
                }
            }
            return None;
        }
        #[cfg(feature = "test-oracle")]
        {
        // SAFETY: streams/nb_streams are valid for the open session.
        let count = unsafe { (*self.context).nb_streams as usize }.min(MAX_STREAMS);
        for index in 0..count {
            // SAFETY: index is below nb_streams.
            let stream = unsafe { *(*self.context).streams.add(index) };
            if stream.is_null() {
                continue;
            }
            // SAFETY: codecpar and disposition are plain data set by the probe.
            let (params, disposition) =
                unsafe { ((*stream).codecpar, (*stream).disposition) };
            if params.is_null() {
                continue;
            }
            // SAFETY: codecpar fields are plain data set by the probe.
            if unsafe { (*params).codec_type } != AVMEDIA_TYPE_VIDEO
                || disposition & AV_DISPOSITION_ATTACHED_PIC != 0
            {
                continue;
            }
            // SAFETY: the rate fields are plain data set by the probe.
            let (average, raw) =
                unsafe { ((*stream).avg_frame_rate, (*stream).r_frame_rate) };
            let rate = if average.num > 0 && average.den > 0 {
                average
            } else {
                raw
            };
            if rate.num <= 0 || rate.den <= 0 {
                return None;
            }
            return Some(rate.num as f64 / rate.den as f64);
        }
        None
        }
        #[cfg(not(feature = "test-oracle"))]
        None
    }

    pub fn chapters(&self) -> Vec<ChapterInfo> {
        if self.avi.is_some() {
            return Vec::new();
        }
        if let Some(reader) = &self.symphonia {
            let reader = reader.borrow();
            let mut out = Vec::new();
            if let Some(group) = reader.chapters() {
                collect_chapters(group, &mut out);
            }
            // Chapters of the piece alone start at 0.
            if out.iter().any(|chapter| chapter.start_seconds >= self.start_seconds) {
                for chapter in &mut out {
                    chapter.start_seconds = (chapter.start_seconds - self.start_seconds).max(0.0);
                    chapter.end_seconds = (chapter.end_seconds - self.start_seconds).max(0.0);
                }
            }
            return out;
        }
        #[cfg(feature = "test-oracle")]
        {
        let mut out = Vec::new();
        // SAFETY: chapters/nb_chapters are valid for the open session.
        let count = unsafe { (*self.context).nb_chapters as usize }.min(MAX_CHAPTERS);
        for index in 0..count {
            // SAFETY: index is below nb_chapters.
            let chapter = unsafe { *(*self.context).chapters.add(index) };
            // SAFETY: chapter fields are plain data.
            let (id, time_base, start, end, metadata) = unsafe {
                (
                    (*chapter).id,
                    (*chapter).time_base,
                    (*chapter).start,
                    (*chapter).end,
                    (*chapter).metadata,
                )
            };
            let seconds = |value: i64| {
                if time_base.den == 0 {
                    None
                } else {
                    Some(value as f64 * time_base.num as f64 / time_base.den as f64)
                }
            };
            let (Some(start_seconds), Some(end_seconds)) = (seconds(start), seconds(end)) else {
                continue;
            };
            // SAFETY: chapter metadata reads only the chapter dictionary.
            let title = unsafe { dict_value(metadata, "title") };
            out.push(ChapterInfo {
                id,
                start_seconds,
                end_seconds,
                title,
            });
        }
        out
        }
        #[cfg(not(feature = "test-oracle"))]
        Vec::new()
    }

    /// The picture to show for the file: the front cover, or else the first one. A song can have others, such as the
    /// back.
    pub fn cover(&self) -> Result<Option<Attachment>, MediaError> {
        let mut attachments = self.attachments()?;
        let front = attachments.iter().position(|attachment| attachment.front_cover).unwrap_or(0);
        Ok((!attachments.is_empty()).then(|| attachments.swap_remove(front)))
    }

    pub fn attachments(&self) -> Result<Vec<Attachment>, MediaError> {
        if self.avi.is_some() {
            return Ok(Vec::new());
        }
        if let Some(reader) = &self.symphonia {
            let mut reader = reader.borrow_mut();
            let mut out = Vec::new();
            let track_count = reader.tracks().len();
            if let Some(revision) = reader.metadata().skip_to_latest() {
                let revision = revision.clone();
                for (offset, visual) in revision.media.visuals.iter().enumerate() {
                    if visual.data.len() > MAX_PACKET_BYTES {
                        return Err(MediaError::TooLarge("attachment"));
                    }
                    let codec_name = match visual.media_type.as_deref() {
                        Some(media_type) if media_type.contains("png") => "png",
                        Some(media_type) if media_type.contains("jpeg") => "mjpeg",
                        _ if visual.data.starts_with(&[0x89, b'P', b'N', b'G']) => "png",
                        _ if visual.data.starts_with(&[0xff, 0xd8]) => "mjpeg",
                        _ => "unknown",
                    };
                    out.push(Attachment {
                        stream_index: track_count + offset,
                        codec_name: codec_name.to_string(),
                        data: visual.data.to_vec(),
                        front_cover: visual.usage == Some(symphonia::core::meta::StandardVisualKey::FrontCover),
                    });
                }
            }
            return Ok(out);
        }
        #[cfg(feature = "test-oracle")]
        {
        let mut out = Vec::new();
        for stream in self.streams() {
            if !stream.attached {
                continue;
            }
            // SAFETY: index is a valid stream number from streams().
            let stream_ptr = unsafe { *(*self.context).streams.add(stream.index) };
            let packet = unsafe { &(*stream_ptr).attached_pic };
            // SAFETY: attached_pic data is owned by the open session.
            if packet.data.is_null() || packet.size <= 0 {
                continue;
            }
            let size = packet.size as usize;
            if size > MAX_PACKET_BYTES {
                return Err(MediaError::TooLarge("attachment"));
            }
            // SAFETY: data has size readable bytes for the open session.
            let data = unsafe { slice::from_raw_parts(packet.data, size) }.to_vec();
            out.push(Attachment {
                stream_index: stream.index,
                codec_name: stream.codec_name,
                data,
                front_cover: false,
            });
        }
        Ok(out)
        }
        #[cfg(not(feature = "test-oracle"))]
        Ok(Vec::new())
    }

    fn read_packet_symphonia(&mut self) -> Result<Packet, MediaError> {
        use symphonia::core::errors::Error;
        let mut next = self.next_symphonia_packet();
        while matches!(next, Err(Error::ResetRequired)) {
            // The next part of a joined file starts here.
            self.find_part(true);
            next = self.next_symphonia_packet();
        }
        let packet = match next {
            Ok(Some(packet)) => packet,
            Ok(None) => {
                self.symphonia_eof = true;
                return Err(MediaError::Eof);
            }
            Err(error) => {
                return Err(match &error {
                    Error::DecodeError(_) => MediaError::Damaged(format!("invalid data: {error}")),
                    Error::IoError(source) if source.kind() == std::io::ErrorKind::UnexpectedEof => {
                        MediaError::Damaged("unexpected end of file".to_string())
                    }
                    _ => MediaError::Format(error.to_string()),
                });
            }
        };
        let Some(reader) = &self.symphonia else {
            unreachable!("a packet was just read from it")
        };
        let stream_index = reader
            .borrow()
            .tracks()
            .iter()
            .position(|track| track.id == packet.track_id)
            .ok_or_else(|| MediaError::Format("packet for unknown track".to_string()))?;
        let time_base = self.time_bases.get(stream_index).copied().unwrap_or((0, 0));
        let seconds = |ticks: i64| {
            if ticks < 0 || time_base.1 == 0 {
                None
            } else {
                Some(ticks as f64 * time_base.0 as f64 / time_base.1 as f64)
            }
        };
        let start = match time_base {
            (0, _) | (_, 0) => 0,
            (num, den) => (self.start_seconds * den as f64 / num as f64).round() as i64,
        };
        let pts = packet.pts.get().saturating_sub(start);
        let dts = packet.dts.get().saturating_sub(start);
        let duration = i64::try_from(packet.dur.get()).unwrap_or(i64::MAX);
        // What comes before the start isn't to be heard, also if the reader doesn't say so.
        let ticks = |ticks: u64| seconds(i64::try_from(ticks).unwrap_or(i64::MAX)).unwrap_or(0.0);
        let before = pts.saturating_neg().max(0) as u64;
        let trim_start = packet.trim_start.get().max(before);
        let duration = duration.saturating_sub_unsigned(trim_start - packet.trim_start.get()).max(0);
        let trim_seconds = (ticks(trim_start), ticks(packet.trim_end.get()));
        // An MKV can store several packets of sound in a block, and then only the first one has a time.
        let time = Some((stream_index, pts));
        let is_sound = self.opened.get(stream_index).is_some_and(|stream| stream.kind == StreamKind::Audio);
        let has_time = duration > 0 || self.last_time != time || !is_sound;
        self.last_time = time;
        // Other pictures need this one, but it isn't shown.
        let is_hidden = !is_sound && duration == 0 && packet.trim_start.get() > 0;
        // Without what comes before the start, sound starts there.
        let heard = if is_sound { pts.max(0) } else { pts };
        Ok(Packet {
            stream_index,
            pts_seconds: seconds(heard).filter(|_| has_time),
            dts_seconds: seconds(dts).filter(|_| has_time),
            duration_seconds: seconds(duration),
            pts_ticks: Some(if is_hidden { crate::video::HIDDEN_TICKS.saturating_add(pts) } else { pts }),
            dts_ticks: Some(dts),
            duration_ticks: Some(duration),
            trim_seconds,
            time_base,
            keyframe: true,
            data: packet.data.to_vec(),
            part: self.part.clone().filter(|part| part.index == stream_index),
        })
    }

    fn next_symphonia_packet(&self) -> symphonia::core::errors::Result<Option<symphonia::core::packet::Packet>> {
        let Some(reader) = &self.symphonia else {
            unreachable!("read_packet_symphonia requires a symphonia session")
        };
        reader.borrow_mut().next_packet()
    }

    /// Finds out how the sound of the current part is decoded. The decoder starts anew at a new part, also if
    /// that is like the one before.
    fn find_part(&mut self, is_new: bool) {
        let Some(reader) = &self.symphonia else {
            return;
        };
        let streams = pilot_streams(&**reader.borrow(), &[]);
        let mut changed = streams.into_iter().zip(&self.opened);
        let changed = changed.find(|(now, opened)| now.kind == StreamKind::Audio && (is_new || !same_stream(now, opened)));
        self.part = match (changed, self.part.take()) {
            (Some((now, _)), Some(part)) if !is_new && same_stream(&now, &part) => Some(part),
            (changed, _) => changed.map(|(now, _)| std::sync::Arc::new(now)),
        };
    }

    fn read_packet_avi(&mut self) -> Result<Packet, MediaError> {
        loop {
            if let Some(packet) = self.avi_waiting.pop_front() {
                return Ok(packet);
            }
            let chunk = self.read_chunk_avi()?;
            let Some((_, frames)) = self.avi_frames.iter_mut().find(|(index, _)| *index == chunk.stream_index) else {
                return Ok(chunk);
            };
            let (num, den) = chunk.time_base;
            let ticks = |seconds: f64| (num > 0).then(|| (seconds * f64::from(den) / f64::from(num)).round() as i64);
            self.avi_waiting.extend(frames.push(&chunk.data, chunk.pts_seconds).into_iter().map(|frame| Packet {
                pts_seconds: frame.pts_seconds,
                dts_seconds: frame.pts_seconds,
                duration_seconds: Some(frame.duration_seconds),
                pts_ticks: frame.pts_seconds.and_then(ticks),
                dts_ticks: frame.pts_seconds.and_then(ticks),
                duration_ticks: ticks(frame.duration_seconds),
                data: frame.data,
                part: None,
                ..chunk
            }));
        }
    }

    fn read_chunk_avi(&mut self) -> Result<Packet, MediaError> {
        use oxideav_core::Demuxer as _;
        let Some(demuxer) = self.avi.as_ref() else {
            unreachable!("read_chunk_avi requires an avi session")
        };
        let mut demuxer = demuxer.borrow_mut();
        let packet = match demuxer.next_packet() {
            Ok(packet) => packet,
            Err(error) if error.is_eof() => return Err(MediaError::Eof),
            Err(error @ oxideav_core::Error::InvalidData(_)) => return Err(MediaError::Damaged(error.to_string())),
            Err(error) => return Err(MediaError::Format(error.to_string())),
        };
        let stream_index = demuxer
            .streams()
            .iter()
            .position(|stream| stream.index == packet.stream_index)
            .ok_or_else(|| MediaError::Format("packet for unknown stream".to_string()))?;
        let time_base = self.time_bases.get(stream_index).copied().unwrap_or((0, 0));
        let seconds = |ticks: Option<i64>| {
            ticks.and_then(|value| {
                if value < 0 || time_base.1 == 0 {
                    None
                } else {
                    Some(value as f64 * time_base.0 as f64 / time_base.1 as f64)
                }
            })
        };
        Ok(Packet {
            stream_index,
            pts_seconds: seconds(packet.pts),
            dts_seconds: seconds(packet.dts),
            duration_seconds: seconds(packet.duration),
            pts_ticks: packet.pts,
            dts_ticks: packet.dts,
            duration_ticks: packet.duration,
            trim_seconds: (0.0, 0.0),
            time_base,
            keyframe: packet.flags.keyframe,
            data: packet.data,
            part: None,
        })
    }

    pub fn read_packet(&mut self) -> Result<Packet, MediaError> {
        if self.avi.is_some() {
            return self.read_packet_avi();
        }
        if self.symphonia.is_some() {
            return self.read_packet_symphonia();
        }
        #[cfg(feature = "test-oracle")]
        {
        // SAFETY: av_packet_alloc returns a live packet or null.
        let mut packet = unsafe { av_packet_alloc() };
        if packet.is_null() {
            return Err(MediaError::Io("av_packet_alloc failed".to_owned()));
        }
        // SAFETY: packet and context are live; read_packet fills the packet.
        let status = unsafe { av_read_frame(self.context, packet) };
        if status == AVERROR_EOF {
            // SAFETY: packet is live and owned here.
            unsafe { av_packet_free(&mut packet) };
            return Err(MediaError::Eof);
        }
        if status < 0 {
            // SAFETY: packet is live and owned here.
            unsafe { av_packet_free(&mut packet) };
            return Err(MediaError::Format(format!("av_read_frame: {status}")));
        }
        // SAFETY: the packet was filled by av_read_frame.
        let (stream_index, pts, dts, duration, flags, data_ptr, size) = unsafe {
            (
                (*packet).stream_index,
                (*packet).pts,
                (*packet).dts,
                (*packet).duration,
                (*packet).flags,
                (*packet).data,
                (*packet).size,
            )
        };
        if stream_index < 0
            || stream_index as usize >= self.time_bases.len()
            || size < 0
            || size as usize > MAX_PACKET_BYTES
        {
            // SAFETY: packet is live and owned here.
            unsafe { av_packet_free(&mut packet) };
            return Err(MediaError::Format("packet out of bounds".to_owned()));
        }
        let time_base = self.time_bases[stream_index as usize];
        let seconds = |value: i64| {
            if value < 0 || time_base.1 == 0 {
                None
            } else {
                Some(value as f64 * time_base.0 as f64 / time_base.1 as f64)
            }
        };
        let ticks = |value: i64| {
            if value == AV_NOPTS_VALUE {
                None
            } else {
                Some(value)
            }
        };
        let result = if data_ptr.is_null() {
            Packet {
                stream_index: stream_index as usize,
                pts_seconds: seconds(pts),
                dts_seconds: seconds(dts),
                duration_seconds: seconds(duration),
                pts_ticks: ticks(pts),
                dts_ticks: ticks(dts),
                duration_ticks: ticks(duration),
                trim_seconds: (0.0, 0.0),
                time_base,
                keyframe: flags & 0x0001 != 0,
                data: Vec::new(),
                part: None,
            }
        } else {
            // SAFETY: data has size readable bytes until unref below.
            let data = unsafe { slice::from_raw_parts(data_ptr, size as usize) }.to_vec();
            Packet {
                stream_index: stream_index as usize,
                pts_seconds: seconds(pts),
                dts_seconds: seconds(dts),
                duration_seconds: seconds(duration),
                pts_ticks: ticks(pts),
                dts_ticks: ticks(dts),
                duration_ticks: ticks(duration),
                trim_seconds: (0.0, 0.0),
                time_base,
                keyframe: flags & 0x0001 != 0,
                data,
                part: None,
            }
        };
        // SAFETY: packet is live and owned here.
        unsafe { av_packet_free(&mut packet) };
        Ok(result)
        }
        #[cfg(not(feature = "test-oracle"))]
        Err(MediaError::Format("no demuxer".to_string()))
    }

    pub fn seek_seconds(&mut self, seconds: f64) -> Result<(), MediaError> {
        if !seconds.is_finite() || seconds < 0.0 {
            return Err(MediaError::Seek("invalid seek target".to_owned()));
        }
        if let Some(demuxer) = &self.avi {
            use oxideav_core::{Demuxer as _, MediaType};
            let mut demuxer = demuxer.borrow_mut();
            // As below: seek by the video.
            let used = || demuxer.streams().iter().filter(|stream| !self.left_out.contains(&(stream.index as usize)));
            let video = used().find(|stream| stream.params.media_type == MediaType::Video);
            let Some(stream) = video.or_else(|| used().next()) else {
                return Err(MediaError::Seek("no track to seek in".to_string()));
            };
            let stream_index = stream.index;
            let time_base = avi_time_base(stream);
            if time_base.1 == 0 || time_base.0 == 0 {
                return Err(MediaError::Seek("track without time base".to_string()));
            }
            let ts = (seconds * time_base.1 as f64 / time_base.0 as f64).round() as i64;
            demuxer
                .seek_to(stream_index, ts)
                .map_err(|error| MediaError::Seek(error.to_string()))?;
            self.avi_waiting.clear();
            for (_, frames) in &mut self.avi_frames {
                frames.reset();
            }
            return Ok(());
        }
        if let Some(symphonia) = &self.symphonia {
            use symphonia::core::codecs::CodecParameters;
            use symphonia::core::formats::{SeekMode, SeekTo};
            use symphonia::core::units::Timestamp;
            let mut current = symphonia.borrow_mut();
            // The fork's mkv reader cannot seek once it has read to the end, so seek in the file opened
            // again. It takes over only once that has worked.
            let mut reopened = None;
            if self.symphonia_eof {
                let Some(path) = &self.symphonia_path else {
                    unreachable!("a symphonia session always carries its path")
                };
                let reader = symphonia_pilot_open(path)
                    .ok_or_else(|| MediaError::Seek("pilot reopen failed".to_string()))?;
                if !same_streams(&self.opened, &pilot_streams(&*reader, &[])) {
                    return Err(MediaError::Seek("the file has changed".to_string()));
                }
                reopened = Some(reader);
            }
            let reader = reopened.as_mut().unwrap_or(&mut *current);
            // Seek by the video, wherever it is in the list: it can only start at a keyframe, and
            // sound can start anywhere. Cover art is no track here, see `pilot_streams`.
            let used = || {
                let tracks = reader.tracks().iter().enumerate();
                tracks.filter(|(index, _)| !self.left_out.contains(index)).map(|(_, track)| track)
            };
            let video = used().find(|track| matches!(track.codec_params, Some(CodecParameters::Video(_))));
            let sound = || used().find(|track| matches!(track.codec_params, Some(CodecParameters::Audio(_))));
            let Some(track) = video.or_else(sound).or_else(|| used().next()) else {
                return Err(MediaError::Seek("no track to seek in".to_string()));
            };
            let track_id = track.id;
            let time_base = track_time_base(track);
            if time_base.1 == 0 || time_base.0 == 0 {
                return Err(MediaError::Seek("track without time base".to_string()));
            }
            let seconds = self.start_seconds + seconds;
            let ts = Timestamp::new((seconds * time_base.1 as f64 / time_base.0 as f64).round() as i64);
            reader
                .seek(SeekMode::Coarse, SeekTo::Timestamp { track_id, ts })
                .map_err(|error| MediaError::Seek(error.to_string()))?;
            if let Some(reader) = reopened {
                *current = reader;
                self.symphonia_eof = false;
            }
            drop(current);
            // The packet that was read last can be the first one now.
            self.last_time = None;
            self.find_part(false);
            return Ok(());
        }
        #[cfg(feature = "test-oracle")]
        {
        let target = (seconds * 1_000_000.0) as i64;
        // SAFETY: the context is live; stream -1 seeks by presentation time.
        let status = unsafe {
            avformat_seek_file(self.context, -1, i64::MIN, target, i64::MAX, 0)
        };
        if status < 0 {
            return Err(MediaError::Seek(format!("avformat_seek_file: {status}")));
        }
        Ok(())
        }
        #[cfg(not(feature = "test-oracle"))]
        Err(MediaError::Seek("no demuxer".to_string()))
    }

    pub fn video_geometry(&self, stream_index: usize) -> crate::VideoGeometry {
        if self.symphonia.is_some() || self.avi.is_some() {
            let mut geometry = crate::VideoGeometry::default();
            if let Some(info) = self.streams().into_iter().find(|stream| stream.index == stream_index && stream.kind == StreamKind::Video) {
                let (num, den) = info.sample_aspect_ratio;
                if num > 0 && den > 0 {
                    geometry.pixel_aspect = num as f64 / den as f64;
                }
                if (0..360).contains(&info.rotation) {
                    geometry.rotation = info.rotation as u16;
                }
                geometry.chroma_location = info.chroma_location;
            }
            return geometry;
        }
        #[cfg(feature = "test-oracle")]
        {
        let mut geometry = crate::VideoGeometry::default();
        // SAFETY: the format context owns the stream array and codec parameters during this call.
        unsafe {
            if stream_index >= (*self.context).nb_streams as usize { return geometry; }
            let stream = *(*self.context).streams.add(stream_index);
            if stream.is_null() || (*stream).codecpar.is_null() { return geometry; }
            let params = &*(*stream).codecpar;
            geometry.pixel_aspect = crate::video::aspect((*stream).sample_aspect_ratio)
                .or_else(|| crate::video::aspect(params.sample_aspect_ratio)).unwrap_or(1.0);
            let side = av_packet_side_data_get(params.coded_side_data.cast(), params.nb_coded_side_data, 5);
            if !side.is_null()
                && let Some(rotation) = crate::video::matrix_rotation((*side).data, (*side).size)
            {
                geometry.rotation = rotation;
            }
        }
        geometry
        }
        #[cfg(not(feature = "test-oracle"))]
        crate::VideoGeometry::default()
    }

}

impl Drop for MediaSession {
    fn drop(&mut self) {
        if self.symphonia.is_some() || self.avi.is_some() {
            return;
        }
        #[cfg(feature = "test-oracle")] Self::close(self.context, self.io_context, self.reader);
    }
}

/// Reads one dictionary value. The caller guarantees `dict` is valid; a null
/// dictionary reads as absent.
#[cfg(feature = "test-oracle")]
unsafe fn dict_value(dict: *mut AvDictionary, key: &str) -> Option<String> {
    let key = CString::new(key).ok()?;
    // SAFETY: dict is a valid dictionary; key is NUL-terminated.
    let entry = unsafe { av_dict_get(dict, key.as_ptr(), ptr::null(), 0) };
    if entry.is_null() {
        return None;
    }
    // SAFETY: key/value are NUL-terminated strings owned by the dictionary,
    // which outlives the returned owned copy.
    unsafe { CStr::from_ptr((*entry).value) }
        .to_str()
        .ok()
        .map(str::to_owned)
}

/// Drains a dictionary in order, capped at MAX_METADATA_ENTRIES. The caller
/// guarantees `dict` is valid; a null dictionary reads as empty.
#[cfg(feature = "test-oracle")]
unsafe fn dict_entries(dict: *mut AvDictionary) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut prev: *const AvDictionaryEntry = ptr::null();
    for _ in 0..MAX_METADATA_ENTRIES {
        // SAFETY: dict is valid; prev chains the iteration. The ignore-suffix
        // flag makes the empty key match every entry in order.
        let entry = unsafe { av_dict_get(dict, c"".as_ptr(), prev, AV_DICT_IGNORE_SUFFIX) };
        if entry.is_null() {
            break;
        }
        // SAFETY: key/value are NUL-terminated strings owned by the dictionary.
        let pair = unsafe {
            (
                CStr::from_ptr((*entry).key).to_string_lossy().into_owned(),
                CStr::from_ptr((*entry).value).to_string_lossy().into_owned(),
            )
        };
        out.push(pair);
        prev = entry;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::path::PathBuf;

    #[test]
    fn aac_profile_comes_from_audio_specific_config_when_unknown() {
        fn pack(bits: &[u8]) -> Vec<u8> {
            let mut bits = bits.to_vec();
            bits.resize(bits.len().div_ceil(8) * 8, 0);
            bits.as_chunks::<8>().0.iter().map(|byte| byte.iter().fold(0u8, |v, b| (v << 1) | b)).collect()
        }
        fn fields(specs: &[(u32, u32)]) -> Vec<u8> {
            let mut bits = Vec::new();
            for &(value, count) in specs {
                for shift in (0..count).rev() {
                    bits.push(((value >> shift) & 1) as u8);
                }
            }
            pack(&bits)
        }
        assert_eq!(aac_profile_from_extradata(&fields(&[(2, 5), (3, 4), (2, 4), (0, 1)])), Some(1));
        assert_eq!(aac_profile_from_extradata(&fields(&[(5, 5), (3, 4), (2, 4), (6, 4), (2, 5)])), Some(4));
        assert_eq!(aac_profile_from_extradata(&fields(&[(29, 5), (3, 4), (1, 4), (6, 4), (2, 5)])), Some(28));
        assert_eq!(
            aac_profile_from_extradata(&fields(&[(2, 5), (6, 4), (2, 4), (0, 1), (0x2b7, 11), (5, 5), (1, 1), (3, 4)])),
            Some(4)
        );
        assert_eq!(
            aac_profile_from_extradata(&fields(&[
                (2, 5), (6, 4), (1, 4), (0, 1), (0x2b7, 11), (5, 5), (1, 1), (3, 4), (0x548, 11), (1, 1)
            ])),
            Some(28)
        );
        assert_eq!(aac_profile_from_extradata(&fields(&[(31, 5), (7, 6), (3, 4), (2, 4)])), Some(38));
        assert_eq!(aac_profile_from_extradata(&[]), None);
        assert_eq!(aac_profile_from_extradata(&[0xff]), None);
    }

    fn fixtures() -> PathBuf {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .expect("workspace root");
        let dir = root.join(".work/fixtures");
        assert!(
            dir.join("h264.mp4").is_file(),
            "run tests/fixtures/gen.sh first"
        );
        dir
    }

    fn fixture(name: &str) -> String {
        fixtures().join(name).to_string_lossy().into_owned()
    }

    fn open(name: &str) -> MediaSession {
        MediaSession::open(&fixture(name)).expect("fixture opens")
    }

    #[test]
    fn refuses_containers_outside_the_playback_demuxers() {
        for name in ["external.srt", "external.vtt"] {
            let result = MediaSession::open(&fixture(name));
            assert!(matches!(result, Err(MediaError::Unsupported(_))), "{name} opened");
        }
    }


    /// Pieces of a file with zeros between them, as a film has frames there. Counts the places that are read.
    struct Spread {
        pieces: Vec<(u64, Vec<u8>)>,
        len: u64,
        pos: u64,
        read_to: u64,
        places: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }

    impl std::io::Read for Spread {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.pos != self.read_to {
                self.places.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            let len = buf.len().min((self.len - self.pos) as usize);
            buf[..len].fill(0);
            let first = self.pieces.partition_point(|(start, piece)| start + piece.len() as u64 <= self.pos);
            for (start, piece) in &self.pieces[first..] {
                let (from, to) = (self.pos.max(*start), (self.pos + len as u64).min(start + piece.len() as u64));
                if from >= to {
                    break;
                }
                buf[(from - self.pos) as usize..(to - self.pos) as usize]
                    .copy_from_slice(&piece[(from - start) as usize..(to - start) as usize]);
            }
            self.pos += len as u64;
            self.read_to = self.pos;
            Ok(len)
        }
    }

    impl std::io::Seek for Spread {
        fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
            self.pos = match to {
                std::io::SeekFrom::Start(pos) => pos,
                std::io::SeekFrom::End(delta) => self.len.saturating_add_signed(delta),
                std::io::SeekFrom::Current(delta) => self.pos.saturating_add_signed(delta),
            }
            .min(self.len);
            Ok(self.pos)
        }
    }

    impl symphonia::core::io::MediaSource for Spread {
        fn is_seekable(&self) -> bool {
            true
        }
        fn byte_len(&self) -> Option<u64> {
            Some(self.len)
        }
    }

    /// The places where the fragments or clusters of a file start. They have `word` `offset` bytes after that.
    fn piece_starts(bytes: &[u8], word: &[u8; 4], offset: usize) -> Vec<usize> {
        let found = bytes.windows(4).enumerate().filter(|(_, bytes)| *bytes == word);
        found.map(|(at, _)| at - offset).collect()
    }

    type Reader = Box<dyn symphonia::core::formats::FormatReader>;

    /// Opens a file with `gap`, of which the first bytes are given, 1 MB long, before each of `starts`.
    fn open_spread(bytes: &[u8], starts: &[usize], gap: &[u8]) -> (Reader, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        let mut pieces = Vec::new();
        let (mut from, mut pos) = (0, 0);
        for &start in starts {
            pieces.push((pos, [&bytes[from..start], gap].concat()));
            pos += (start - from) as u64 + 0x10_0000;
            from = start;
        }
        pieces.push((pos, bytes[from..].to_vec()));

        let places = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let len = pos + (bytes.len() - from) as u64;
        let source = Spread { pieces, len, pos: 0, read_to: 0, places: places.clone() };
        let mss = symphonia::core::io::MediaSourceStream::new(Box::new(source), Default::default());
        let reader = symphonia::default::get_probe().probe(&Default::default(), mss, Default::default(), Default::default());
        (reader.expect("opens"), places)
    }

    fn seek_reader(reader: &mut Reader, seconds: u32) -> Option<symphonia::core::units::Timestamp> {
        use symphonia::core::formats::{SeekMode, SeekTo};

        let time = symphonia::core::units::Time::try_from_secs_f64(f64::from(seconds)).expect("a time");
        reader.seek(SeekMode::Coarse, SeekTo::Time { time, track_id: None }).ok().map(|to| to.actual_ts)
    }

    const FREE_1MB: &[u8] = b"\x00\x10\x00\x00free";
    const VOID_1MB: &[u8] = b"\xec\x01\x00\x00\x00\x00\x0f\xff\xf7";

    /// Reading all fragments or clusters before a time takes minutes for a long recording on a slow drive.
    #[test]
    fn a_far_seek_without_an_index_reads_few_places() {
        // The last two have a keyframe every 30 seconds, which can be some fragments or clusters before the time.
        for (name, word, offset, gap, most) in [
            ("many-fragments.mp4", b"mfhd", 12, FREE_1MB, 40),
            ("few-keyframes.mp4", b"mfhd", 12, FREE_1MB, 100),
            ("many-clusters.mkv", &[0x1f, 0x43, 0xb6, 0x75], 0, VOID_1MB, 160),
        ] {
            let bytes = std::fs::read(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).expect("reads");
            let starts = piece_starts(&bytes, word, offset);
            assert!(starts.len() >= 120, "{name} has {} pieces", starts.len());

            let ((mut near, _), (mut far, places)) = (open_spread(&bytes, &[], gap), open_spread(&bytes, &starts, gap));
            for seconds in [230, 100, 101, 3, 170, 239, 60, 0, 120, 119, 500] {
                let land = |reader: &mut Reader| {
                    let landed = seek_reader(reader, seconds);
                    // Which track comes first can depend on how much is known of what follows.
                    let mut packets = [Vec::new(), Vec::new()];
                    while packets.iter().any(|packets| packets.len() < 8)
                        && let Ok(Some(packet)) = reader.next_packet()
                    {
                        let packets = &mut packets[packet.track_id as usize - 1];
                        packets.push((packet.pts, packet.dts, packet.data));
                        packets.truncate(8);
                    }
                    (landed, packets)
                };
                let expected = land(&mut near);
                let (mut fresh, fresh_places) = open_spread(&bytes, &starts, gap);
                for (reader, places) in [(&mut far, &places), (&mut fresh, &fresh_places)] {
                    places.store(0, std::sync::atomic::Ordering::Relaxed);
                    assert!(land(reader) == expected, "{name} lands somewhere else for {seconds} s");
                    let read = places.load(std::sync::atomic::Ordering::Relaxed);
                    assert!(read < most, "{name} reads {read} places for {seconds} s");
                }
            }
        }
    }

    /// The fragment was known then, but passed over. If the number of its samples was damaged too, a seek counted
    /// through all of them, which took seconds.
    #[test]
    fn the_last_fragment_is_read_without_the_header_of_its_data() {
        let path = format!("{}/tests/fixtures/many-fragments.mp4", env!("CARGO_MANIFEST_DIR"));
        let mut bytes = std::fs::read(path).expect("reads");
        let packets = |bytes: &[u8]| {
            let (mut reader, _) = open_spread(bytes, &[], FREE_1MB);
            std::iter::from_fn(|| reader.next_packet().expect("no error")).map(|packet| (packet.pts, packet.data)).collect::<Vec<_>>()
        };
        let expected = packets(&bytes);
        let last = piece_starts(&bytes, b"mdat", 0).pop().expect("a last one");
        bytes[last..last + 4].copy_from_slice(b"free");
        assert!(packets(&bytes) == expected);
    }

    /// Three recordings that were joined, so that the time starts at 0 again twice. The second one has a pause of 5
    /// seconds. A seek beyond that reads the start of the third one, and then fails at a damaged fragment.
    #[test]
    fn a_failed_far_seek_keeps_the_times_of_what_follows() {
        let path = format!("{}/tests/fixtures/many-fragments.mp4", env!("CARGO_MANIFEST_DIR"));
        let mut bytes = std::fs::read(path).expect("reads");
        let starts = piece_starts(&bytes, b"mfhd", 12);

        // Each fragment has the pictures first, and then the sound with 8000 units per second.
        let times = piece_starts(&bytes, b"tfdt", 0);
        let time = |bytes: &[u8], at: usize| u64::from_be_bytes(bytes[at + 8..at + 16].try_into().expect("eight bytes"));
        for track in [0, 1] {
            let second = if track == 0 { time(&bytes, times[2]) / 2 } else { 8000 };
            for (first, last) in [(40, 97), (97, starts.len())] {
                let origin = time(&bytes, times[2 * first + track]);
                for fragment in first..last {
                    let at = times[2 * fragment + track];
                    let pause = if (46..97).contains(&fragment) { 5 * second } else { 0 };
                    let new = time(&bytes, at) - origin + pause;
                    bytes[at + 8..at + 16].copy_from_slice(&new.to_be_bytes());
                }
            }
        }
        bytes[starts[100] + 12..starts[100] + 16].copy_from_slice(b"free");

        let times_of = |seconds: Option<u32>| {
            let (mut reader, _) = open_spread(&bytes, &starts, FREE_1MB);
            let mut times = Vec::new();
            while let Ok(Some(packet)) = reader.next_packet() {
                times.push((packet.track_id, packet.pts));
                if times.len() == 43 * 20 && let Some(seconds) = seconds {
                    assert!(seek_reader(&mut reader, seconds).is_none(), "the damaged fragment is read");
                }
            }
            times
        };
        assert_eq!(times_of(Some(220)), times_of(None));
    }

    /// PLAY-76 regression pin: a matroska cue-based seek must land on the
    /// keyframe cluster covering the target and timestamp packets in
    /// segment-tick units — before the fix, the cluster timestamp was
    /// divided down to ~0 and every post-seek packet appeared a full
    /// seek-target early, so the engine dropped all of them as late.
    #[test]
    fn mkv_seek_lands_at_keyframe_with_correct_pts() {
        use symphonia::core::formats::{FormatOptions, SeekMode, SeekTo};
        use symphonia::core::io::MediaSourceStream;
        use symphonia::core::meta::MetadataOptions;
        use symphonia::core::units::Timestamp;

        let path = fixture("vp9.webm");
        let file = std::fs::File::open(&path).expect("fixture file");
        let mss = MediaSourceStream::new(Box::new(file), Default::default());
        let hint = symphonia::core::formats::probe::Hint::new();
        let mut reader = symphonia::default::get_probe()
            .probe(&hint, mss, FormatOptions::default(), MetadataOptions::default())
            .expect("probe");
        let track = reader.tracks().first().expect("track");
        let track_id = track.id;
        let tb = track_time_base(track);
        assert_eq!(tb, (1, 1000), "vp9 fixture time base");
        let ts = Timestamp::new(1000);
        let seeked = reader
            .seek(SeekMode::Coarse, SeekTo::Timestamp { track_id, ts })
            .expect("seek succeeds");
        assert_eq!(seeked.actual_ts.get(), 1000, "lands on the 1.0s cue");
        // The first video packet after the seek must be the keyframe at
        // ~1.0s (pts in milliseconds), not file-start content.
        let mut first_video_pts = None;
        for _ in 0..12 {
            match reader.next_packet() {
                Ok(Some(packet)) => {
                    if first_video_pts.is_none() && packet.track_id == track_id {
                        first_video_pts = Some(packet.pts.get());
                    }
                }
                _ => break,
            }
        }
        let pts = first_video_pts.expect("a video packet follows the seek");
        assert!(
            (950..=1050).contains(&pts),
            "first post-seek video pts {pts}ms is the keyframe near 1000ms"
        );
    }

    #[test]
    fn opens_and_lists_av_streams() {
        let session = open("h264.mp4");
        let streams = session.streams();
        let kinds: HashSet<_> = streams.iter().map(|stream| stream.kind).collect();
        assert!(kinds.contains(&StreamKind::Video));
        assert!(kinds.contains(&StreamKind::Audio));
        let video = streams.iter().find(|stream| stream.kind == StreamKind::Video).unwrap();
        assert_eq!(video.codec_name, "h264");
        assert_eq!((video.width, video.height), (320, 240));
        assert!(video.time_base.1 > 0, "video time base {:?}", video.time_base);
        let audio = streams.iter().find(|stream| stream.kind == StreamKind::Audio).unwrap();
        assert_eq!(audio.codec_name, "aac");
        assert_eq!(audio.sample_rate, 48000);
        assert_eq!(audio.channels, 2);
        let duration = session.duration_seconds().expect("duration");
        assert!((duration - 3.0).abs() < 0.2, "duration {duration}");
    }

    #[test]
    fn reports_the_video_frame_rate_and_ignores_cover_art_and_audio() {
        let video = open("h264.mp4");
        let rate = video.video_frame_rate().expect("video stream reports a rate");
        assert!((rate - 24.0).abs() < 0.01, "rate {rate}");
        let audio = open("audio-wav.wav");
        assert_eq!(audio.video_frame_rate(), None);
        let cover = open("audio-cover.flac");
        assert_eq!(
            cover.video_frame_rate(),
            None,
            "cover art is not a video stream"
        );
    }

    #[test]
    fn lists_chapters_with_titles() {
        let session = open("chapters.mkv");
        let chapters = session.chapters();
        assert_eq!(chapters.len(), 3);
        let titles: Vec<_> = chapters.iter().map(|chapter| chapter.title.clone()).collect();
        assert_eq!(
            titles,
            [Some("Intro".to_owned()), Some("Middle".to_owned()), Some("End".to_owned())]
        );
        assert!((chapters[0].start_seconds - 0.0).abs() < 0.05);
        assert!((chapters[1].start_seconds - 1.0).abs() < 0.05);
        assert!((chapters[2].end_seconds - 3.0).abs() < 0.05);
    }

    #[test]
    fn lists_multiple_audio_tracks() {
        let session = open("multiaudio.mkv");
        let audio: Vec<_> = session
            .streams()
            .into_iter()
            .filter(|stream| stream.kind == StreamKind::Audio)
            .collect();
        assert_eq!(audio.len(), 2);
        assert_eq!(audio[0].language.as_deref(), Some("eng"));
        assert_eq!(audio[1].language.as_deref(), Some("jpn"));
    }

    #[test]
    fn reads_packets_and_hits_eof() {
        let mut session = open("h264.mp4");
        let mut video_packets = 0;
        let mut audio_packets = 0;
        let mut keyframes = 0;
        loop {
            match session.read_packet() {
                Ok(packet) => {
                    let streams = session.streams();
                    let kind = streams[packet.stream_index].kind;
                    match kind {
                        StreamKind::Video => video_packets += 1,
                        StreamKind::Audio => audio_packets += 1,
                        _ => {}
                    }
                    if packet.keyframe {
                        keyframes += 1;
                    }
                    assert!(!packet.data.is_empty());
                }
                Err(MediaError::Eof) => break,
                Err(error) => panic!("packet read failed: {error}"),
            }
        }
        assert!(video_packets > 0, "video packets flow");
        assert!(audio_packets > 0, "audio packets flow");
        assert!(keyframes > 0, "keyframes flagged");
    }

    #[test]
    fn seeks_and_reads_forward() {
        let mut session = open("h264.mp4");
        session.seek_seconds(1.5).expect("seek works");
        let mut video_after_seek = 0;
        for _ in 0..200 {
            match session.read_packet() {
                Ok(packet) => {
                    if session.streams()[packet.stream_index].kind == StreamKind::Video
                        && packet.pts_seconds.unwrap_or(0.0) >= 1.0
                    {
                        video_after_seek += 1;
                    }
                }
                Err(MediaError::Eof) => break,
                Err(error) => panic!("packet read failed: {error}"),
            }
        }
        assert!(video_after_seek > 0, "video resumes after seek");
        assert!(session.seek_seconds(f64::NAN).is_err());
        assert!(session.seek_seconds(-1.0).is_err());
    }

    #[test]
    fn extracts_cover_art() {
        for name in ["audio-cover.flac", "audio-cover-jpeg.mp3"] {
            let session = open(name);
            let attachments = session.attachments().expect("attachments read");
            assert_eq!(attachments.len(), 1, "{name} has cover art");
            let art = &attachments[0].data;
            let png = art.starts_with(b"\x89PNG\r\n\x1a\n");
            let jpeg = art.starts_with(b"\xff\xd8\xff");
            assert!(png || jpeg, "{name} has image magic");
        }
    }

    #[test]
    fn rejects_nonlocal_input() {
        for input in [
            "https://example.com/a.mp4",
            "file:///etc/passwd",
            "smb://host/share/a.mkv",
            "",
        ] {
            assert!(
                matches!(MediaSession::open(input), Err(MediaError::Rejected(_))),
                "{input} is rejected"
            );
        }
        assert!(matches!(
            MediaSession::open(&fixture("missing-nope.mp4")),
            Err(MediaError::Open(_))
        ));
    }

    #[test]
    fn handles_malformed_input_without_panicking() {
        let ends = |name: &str, mut session: MediaSession| {
            for _ in 0..10_000 {
                match session.read_packet() {
                    Ok(_) | Err(MediaError::Damaged(_)) => {}
                    Err(MediaError::Eof) | Err(MediaError::Format(_)) => return,
                    Err(error) => panic!("{name} ends cleanly, got {error}"),
                }
            }
            panic!("{name} never ends");
        };
        ends("truncated", open("truncated.mp4"));
        match MediaSession::open(&fixture("corrupt.mkv")) {
            Ok(session) => ends("corrupt", session),
            Err(MediaError::Format(_)) | Err(MediaError::Unsupported(_)) => {}
            Err(error) => panic!("corrupt opens or fails cleanly, got {error}"),
        }
    }

    /// This file starts at 0.040 s, and its index has an entry every 0.192 s.
    fn late_packed_audio() -> MediaSession {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/late-packed-audio.mkv");
        MediaSession::open(path).expect("fixture opens")
    }

    /// The same file without its index. A block of four packets starts every 0.096 s.
    fn late_packed_audio_no_index() -> MediaSession {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/late-packed-audio-no-index.mkv");
        MediaSession::open(path).expect("fixture opens")
    }

    /// The times of the next packets, in milliseconds.
    fn packet_times(session: &mut MediaSession, count: usize) -> Vec<i64> {
        (0..count).map(|_| session.read_packet().expect("a packet").pts_ticks.expect("a time")).collect()
    }

    #[test]
    fn mkv_seeks_back_to_the_start_of_a_file_that_starts_late() {
        let mut session = late_packed_audio();
        assert_eq!(packet_times(&mut session, 8).last(), Some(&208));
        session.seek_seconds(0.0).expect("seeks");
        assert_eq!(packet_times(&mut session, 2), [40, 64]);
    }

    #[test]
    fn mkv_seeks_drop_what_is_left_of_the_old_block() {
        let mut session = late_packed_audio();
        assert_eq!(packet_times(&mut session, 2), [40, 64]);
        session.seek_seconds(0.3).expect("seeks");
        assert_eq!(packet_times(&mut session, 2), [232, 256]);
    }

    #[test]
    fn mkv_without_an_index_seeks_to_the_block_before_the_target() {
        let mut session = late_packed_audio_no_index();
        assert_eq!(packet_times(&mut session, 2), [40, 64]);
        // Forward, back, before the start and past the end.
        for (target, times) in [(0.45, [424, 448]), (0.2, [136, 160]), (0.0, [40, 64]), (9.0, [520, 544])] {
            session.seek_seconds(target).expect("seeks");
            assert_eq!(packet_times(&mut session, 2), times, "after a seek to {target} s");
        }
    }

    /// The first picture of these files comes after 0.8 s of sound, and its index entry points to it.
    #[test]
    fn mkv_seeks_back_to_the_sound_before_the_first_picture() {
        for name in ["late-picture.mkv", "late-picture-no-index.mkv"] {
            let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name);
            let mut session = MediaSession::open(&path).expect("fixture opens");
            let video = session.streams().iter().find(|stream| stream.kind == StreamKind::Video).unwrap().index;
            let mut first_times = |target| {
                session.seek_seconds(target).expect("seeks");
                let mut firsts = [None; 2];
                while let [picture, sound] = &mut firsts
                    && (picture.is_none() || sound.is_none())
                {
                    let packet = session.read_packet().expect("a packet");
                    let first = if packet.stream_index == video { picture } else { sound };
                    *first = first.or(packet.pts_ticks);
                }
                firsts.map(Option::unwrap)
            };
            assert_eq!(first_times(2.5)[0], 2000, "{name}");
            // The sound starts with what the encoder added.
            assert_eq!(first_times(0.0), [0, -69], "{name}");
            // Between keyframes it is the keyframe, and its sound is further back.
            let [picture, sound] = first_times(1.0);
            assert!(picture == 1000 && sound > 1600, "{name}: the sound starts at {sound}");
        }
    }

    /// The size table of this file is damaged: it states one size for all samples, more than the file has, and no count.
    #[test]
    fn mp4_with_times_for_samples_that_it_does_not_have_ends() {
        let mut bytes = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/song.m4a")).expect("fixture reads");
        let table = bytes.windows(4).position(|name| name == b"stsz").expect("a size table") + 8;
        bytes[table..table + 8].copy_from_slice(&[0, 0x10, 0, 0, 0, 0, 0, 0]);
        let path = std::env::temp_dir().join(format!("{}-no-sizes.m4a", std::process::id()));
        std::fs::write(&path, bytes).expect("writes");
        let mut session = MediaSession::open(&path).expect("opens");
        for _ in 0..2 {
            // The first read can report the damage.
            while !matches!(session.read_packet(), Err(MediaError::Eof)) {}
            let _ = session.seek_seconds(0.1);
        }
        std::fs::remove_file(&path).expect("cleans up");
    }

    /// The index of this file also has the start of each subtitle, at 0.2 and 1.6 s.
    #[test]
    fn mkv_seeks_start_at_a_keyframe_with_subtitles_in_the_index() {
        for (target, keyframe) in [(0.5, 0), (1.3, 1000), (1.9, 1000), (2.5, 2000)] {
            let mut session = open("h264-embedded-srt.mkv");
            let video = session.streams().iter().find(|stream| stream.kind == StreamKind::Video).unwrap().index;
            session.seek_seconds(target).expect("seeks");
            let mut packets = std::iter::from_fn(|| session.read_packet().ok());
            let first = packets.find(|packet| packet.stream_index == video).expect("a video packet");
            assert_eq!(first.pts_ticks, Some(keyframe), "after a seek to {target} s");
        }
    }

    /// The sound comes first in these files. Their keyframes are a second apart, half a second in the last one.
    #[test]
    fn seeks_start_at_a_keyframe_with_the_sound_first() {
        for name in ["sound-first.mkv", "sound-first-no-index.mkv", "sound-first.avi"] {
            let mut session = open(name);
            let video = session.streams().iter().position(|stream| stream.kind == StreamKind::Video);
            assert_eq!(video, Some(1), "{name}");
            let gap = if name.ends_with("avi") { 0.5 } else { 1.0 };
            for target in [0.6, 1.3, 1.7, 0.3] {
                session.seek_seconds(target).expect("seeks");
                let mut packets = std::iter::from_fn(|| session.read_packet().ok());
                let first = packets.find(|packet| Some(packet.stream_index) == video).expect("a video packet");
                let start = first.pts_seconds.expect("a time");
                let past = start / gap - (start / gap).round();
                assert!(start < target && past.abs() < 0.1, "{name}: a seek to {target} s starts at {start} s");
            }
        }
    }

    fn read_all(session: &mut MediaSession) -> Vec<(usize, Option<i64>, Vec<u8>)> {
        let packets = std::iter::from_fn(|| session.read_packet().ok());
        packets.map(|packet| (packet.stream_index, packet.pts_ticks, packet.data)).collect()
    }

    #[test]
    fn mp3_in_even_chunks_of_an_avi_is_read_in_frames() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/mp3-in-even-chunks.avi");
        let mut session = MediaSession::open(path).expect("opens");
        let sound = |packets: Vec<(usize, Option<i64>, Vec<u8>)>| packets.into_iter().filter(|packet| packet.0 == 1).collect::<Vec<_>>();
        let all = sound(read_all(&mut session));
        // The film has 4000 bytes of sound, and a frame has 72.
        assert_eq!(all.len(), 55);
        for (at, (_, time, data)) in all.iter().enumerate() {
            assert!(data.len() == 72 && data.starts_with(&[0xff, 0xf3]), "frame {at}: {data:x?}");
            // Times are counted in bytes.
            assert!(time.is_some_and(|time| (time - 72 * at as i64).abs() <= 1), "frame {at} starts at {time:?}");
        }
        session.seek_seconds(0.0).expect("seeks");
        assert!(sound(read_all(&mut session)) == all);
        session.seek_seconds(1.5).expect("seeks");
        session.read_packet().expect("a packet");
        session.seek_seconds(0.0).expect("seeks");
        assert!(sound(read_all(&mut session)) == all);
    }

    #[test]
    fn sound_after_a_lost_chunk_of_an_avi_keeps_its_time() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/mp3-in-even-chunks.avi");
        let mut film = std::fs::read(path).expect("reads");
        let sound = |path: &str| read_all(&mut MediaSession::open(path).expect("opens")).into_iter().filter(|packet| packet.0 == 1).collect::<Vec<_>>();
        let whole = sound(path);
        let chunks: Vec<_> = film.windows(8).enumerate().filter(|(_, head)| head == b"01wb\xf4\x01\0\0").map(|(at, _)| at + 8).collect();
        assert_eq!(chunks.len(), 8);
        film[chunks[3]..][..500].fill(0);
        let copy = std::env::temp_dir().join(format!("lost-chunk-{}.avi", std::process::id()));
        std::fs::write(&copy, film).expect("copy writes");
        let (lost, rest): (Vec<_>, Vec<_>) = sound(copy.to_str().expect("a UTF-8 path")).into_iter().partition(|packet| packet.2.is_empty());
        std::fs::remove_file(&copy).expect("copy removes");
        // One packet stands for all that is missing, so that there is one message.
        assert_eq!(lost.len(), 1);
        assert_eq!(rest.len(), whole.len() - 8);
        assert!(rest[..20] == whole[..20] && rest[20..] == whole[28..]);
    }

    /// The second file is the first one cut off before its index, as an interrupted recording is.
    #[test]
    fn avi_without_an_index_seeks_like_one_with_it() {
        let mut counts = Vec::new();
        for target in [0.3, 0.8, 1.3, 1.8, 9.0] {
            let [with, without] = ["mpeg4.avi", "mpeg4-no-index.avi"].map(|name| {
                let mut session = open(name);
                session.read_packet().expect("a packet");
                session.seek_seconds(target).expect("seeks");
                read_all(&mut session)
            });
            assert!(with == without, "after a seek to {target} s");
            counts.push(with.len());
        }
        // Four keyframes, and past the end it is the last one again.
        assert!(counts.is_sorted_by(|a, b| a >= b) && counts[3] > 0, "{counts:?}");
        counts.dedup();
        assert_eq!(counts.len(), 4, "{counts:?}");
    }

    #[test]
    fn avi_packets_keep_their_times_after_a_seek() {
        for name in ["mpeg4.avi", "sound-first.avi"] {
            let straight = read_all(&mut open(name));
            for target in [0.3, 0.8, 1.3, 1.8] {
                let mut session = open(name);
                session.seek_seconds(target).expect("seeks");
                let after = read_all(&mut session);
                assert!(!after.is_empty() && straight.ends_with(&after), "{name}: after a seek to {target} s");
            }
        }
    }

    /// The index of these files points at keyframes inside clusters, after some of the sound.
    #[test]
    fn mkv_packets_keep_their_times_after_a_seek() {
        for name in ["hevc.mkv", "vp9.webm"] {
            let straight = read_all(&mut open(name));
            for target in [0.5, 1.5, 1.9] {
                let mut session = open(name);
                session.seek_seconds(target).expect("seeks");
                let after = read_all(&mut session);
                let wrong = after.iter().filter(|packet| !straight.contains(packet)).count();
                assert_eq!((wrong, after.is_empty()), (0, false), "{name}: of {} packets after {target} s", after.len());
            }
        }
    }

    /// These files don't say how long a packet of sound is. A packet that only has the time of the one before it is
    /// given out without a time, and after a seek there is none before it.
    #[test]
    fn mkv_sound_has_a_time_after_a_seek_to_the_packet_read_last() {
        for name in ["unpacked-sound.mkv", "packed-sound.mkv", "packed-sound-lengths.mkv"] {
            let sound = |session: &mut MediaSession| loop {
                let packet = session.read_packet().expect("a packet of sound");
                if session.streams()[packet.stream_index].kind == StreamKind::Audio {
                    break packet;
                }
            };
            for before in 0..12 {
                let mut session = open_small(name);
                let mut time = None;
                for _ in 0..=before {
                    time = sound(&mut session).pts_seconds.or(time);
                }
                let time = time.expect("the first packet has a time");
                session.seek_seconds(time).expect("seeks");
                let packet = sound(&mut session);
                assert!(name == "packed-sound-lengths.mkv" || packet.duration_seconds == Some(0.0), "{packet:?}");
                assert!(packet.pts_seconds.is_some_and(|at| at <= time), "{name}: {:?} after a seek to {time}", packet.pts_seconds);
            }
        }
    }

    /// The second sound track of an ordinary file can be empty, for example.
    #[test]
    fn mp4_seeks_leave_a_track_without_samples_alone() {
        let mut session = open_small("empty-track.mp4");
        session.seek_seconds(1.5).expect("seeks");
        let packet = session.read_packet().expect("a packet follows");
        assert_eq!((packet.stream_index, packet.pts_seconds), (0, Some(1.0)));
    }

    /// Both files are damaged after the first second. A seek past that place fails after it has moved the sound,
    /// or has read a fragment.
    #[test]
    fn a_failed_mp4_seek_leaves_the_reader_in_place() {
        for name in ["short-chunk-list.mp4", "damaged-fragment.mp4"] {
            for before in [0, 3] {
                let rest = |seek: bool| {
                    let mut session = open_small(name);
                    for _ in 0..before {
                        session.read_packet().expect("reads the start");
                    }
                    if seek {
                        session.seek_seconds(1.5).expect_err("the target is behind the damage");
                    }
                    let mut packets = Vec::new();
                    loop {
                        match session.read_packet() {
                            Ok(packet) => packets.push((packet.stream_index, packet.pts_seconds)),
                            Err(error) => return (packets, error.to_string()),
                        }
                    }
                };
                let expected = rest(false);
                assert!(expected.0.len() > 5, "{name}: {expected:?}");
                assert_eq!(rest(true), expected, "{name} after {before} packets");
            }
        }
    }

    /// The end is where reading was.
    #[test]
    fn a_failed_seek_after_the_end_stays_at_the_end() {
        fn read_to_the_end(session: &mut MediaSession) {
            while session.read_packet().is_ok() {}
        }
        let mut session = open("audio-wav.wav");
        read_to_the_end(&mut session);
        session.seek_seconds(1e6).expect_err("past the end");
        assert!(matches!(session.read_packet(), Err(MediaError::Eof)));
        session.seek_seconds(0.0).expect("seeks back");
        session.read_packet().expect("a packet follows");

        let directory = std::env::temp_dir().join(format!("play-changed-file-{}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("a place for the file");
        let path = directory.join("changing.mp4");
        std::fs::copy(small("geometry-rotated.mp4"), &path).expect("copies");
        let mut session = MediaSession::open(path.to_str().unwrap()).expect("opens");
        read_to_the_end(&mut session);
        std::fs::copy(small("gradient-high10.mp4"), &path).expect("copies");
        let error = session.seek_seconds(0.0).expect_err("another file");
        assert!(error.to_string().contains("changed"), "{error}");
        assert!(matches!(session.read_packet(), Err(MediaError::Eof)));
        std::fs::copy(small("geometry-rotated.mp4"), &path).expect("copies");
        session.seek_seconds(0.0).expect("seeks in the same file");
        session.read_packet().expect("a packet follows");
        std::fs::remove_dir_all(&directory).expect("cleans up");
    }

    fn small(name: &str) -> String {
        format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))
    }

    /// Reads a file to its end. Returns what it says its length is, when the last packet ends, and the errors.
    fn stated_and_real_length(path: &str) -> (Option<f64>, f64, Vec<String>) {
        let mut session = MediaSession::open(path).unwrap_or_else(|err| panic!("{path}: {err}"));
        let (end, errors) = play_out(&mut session);
        (session.duration_seconds(), end, errors)
    }

    /// Where the last packet ends, and the errors on the way.
    fn play_out(session: &mut MediaSession) -> (f64, Vec<String>) {
        let (mut end, mut errors) = (0.0f64, Vec::new());
        loop {
            match session.read_packet() {
                Ok(packet) => {
                    end = end.max(packet.pts_seconds.unwrap_or(0.0) + packet.duration_seconds.unwrap_or(0.0));
                }
                Err(MediaError::Eof) => return (end, errors),
                Err(err) => errors.push(err.to_string()),
            }
            assert!(errors.len() < 3, "{errors:?}");
        }
    }

    #[test]
    fn a_length_that_is_not_stated_is_found_at_the_end() {
        for name in ["no-length.mp4", "no-length.mkv"] {
            let (length, end, errors) = stated_and_real_length(&small(name));
            let length = length.expect("a length");
            assert!((2.99..3.25).contains(&end) && errors.is_empty(), "{name} ends at {end}: {errors:?}");
            assert!((length - end).abs() < 0.11, "{name} says {length} and ends at {end}");
        }

        let mut flac = std::fs::read(fixture("audio-flac.flac")).expect("fixture reads");
        let expected = MediaSession::open(fixture("audio-flac.flac")).expect("opens").duration_seconds().expect("a length");
        // The number of samples, in the lower 36 bits of these.
        flac[21] &= 0xf0;
        flac[22..26].fill(0);
        let copy = std::env::temp_dir().join(format!("no-length-{}.flac", std::process::id()));
        std::fs::write(&copy, &flac).expect("copy writes");
        let (length, end, errors) = stated_and_real_length(copy.to_str().expect("a UTF-8 path"));
        std::fs::remove_file(&copy).expect("copy removes");
        assert_eq!((length, errors.len()), (Some(expected), 0));
        assert!((end - expected).abs() < 0.001, "ends at {end}");
    }

    /// The times of the packets of each track, in milliseconds.
    fn track_times(session: &mut MediaSession) -> [Vec<i64>; 2] {
        let mut times = [Vec::new(), Vec::new()];
        while let Ok(packet) = session.read_packet() {
            times[packet.stream_index].push((packet.pts_seconds.expect("a time") * 1000.0).round() as i64);
        }
        times
    }

    /// Opens a copy with these bytes for as long as `test` runs.
    fn with_bytes(name: &str, bytes: &[u8], test: impl FnOnce(MediaSession)) {
        let path = std::env::temp_dir().join(format!("{name}-{}.mp4", std::process::id()));
        std::fs::write(&path, bytes).expect("copy writes");
        test(MediaSession::open(path.to_str().expect("a UTF-8 path")).expect("opens"));
        std::fs::remove_file(&path).expect("copy removes");
    }

    /// The top-level atoms of an MP4.
    fn atoms(bytes: &[u8]) -> Vec<&[u8]> {
        let mut atoms = Vec::new();
        let mut rest = bytes;
        while let Some(size) = rest.first_chunk() {
            let (atom, next) = rest.split_at(u32::from_be_bytes(*size) as usize);
            atoms.push(atom);
            rest = next;
        }
        atoms
    }

    /// The sound starts half a second after the picture, and some pictures are shown in another
    /// order than they are decoded in.
    #[test]
    fn an_mp4_in_parts_has_the_times_of_a_plain_one() {
        let mut plain = open_small("late-sound.mp4");
        let expected = track_times(&mut plain);
        assert_eq!(expected[0][..5], [0, 300, 100, 200, 600]);
        // The first packet only starts the decoder up.
        assert_eq!(expected[1][..3], [436, 500, 564]);

        let parts = std::fs::read(small("late-sound-parts.mp4")).expect("fixture reads");
        // A part of a longer recording starts at the time that it had there.
        let mut late = parts.clone();
        for at in 0..late.len() - 16 {
            if &late[at..at + 4] == b"tfdt" {
                assert_eq!(late[at + 4], 1, "the time has 64 bits");
                let track = parts[..at].windows(4).rposition(|word| word == b"tfhd").expect("a header") + 11;
                let hour = 3600 * if parts[track] == 1 { 10_240 } else { 16_000 };
                let time = u64::from_be_bytes(late[at + 8..at + 16].try_into().unwrap()) + hour;
                late[at + 8..at + 16].copy_from_slice(&time.to_be_bytes());
            }
        }
        for (name, bytes) in [("parts", &parts), ("late-parts", &late)] {
            with_bytes(name, bytes, |mut session| {
                let length = session.duration_seconds().expect("a length");
                assert!((length - 4.0).abs() < 0.11, "{name} says {length}");
                assert_eq!(track_times(&mut session), expected, "{name}");
                // The start is the only key picture before the second one.
                session.seek_seconds(0.25).expect("seeks");
                assert_eq!(track_times(&mut session)[0], expected[0], "{name} after a seek");
            });
        }
    }

    #[test]
    fn an_mp4_plays_without_the_name_of_its_media_data() {
        let mut bytes = std::fs::read(small("moov-first.mp4")).expect("fixture reads");
        let expected = track_times(&mut open_small("moov-first.mp4"));
        let at = bytes.windows(4).rposition(|word| word == b"mdat").expect("media data");
        bytes[at..at + 4].fill(0);
        with_bytes("unnamed", &bytes, |mut session| {
            assert_eq!(track_times(&mut session), expected);
            session.seek_seconds(0.0).expect("seeks");
            assert_eq!(track_times(&mut session), expected);
        });
    }

    #[test]
    fn a_misplaced_part_of_an_mp4_does_not_end_the_track() {
        let mut parts = std::fs::read(small("late-sound-parts.mp4")).expect("fixture reads");
        // The pictures of the second part.
        let word = |bytes: &[u8], name: &[u8], from: usize| {
            from + bytes[from..].windows(4).position(|word| word == name).expect("an atom")
        };
        let second = word(&parts, b"moof", word(&parts, b"moof", 0) + 4);
        let offset = word(&parts, b"trun", second) + 12;
        parts[offset..offset + 4].copy_from_slice(&i32::MAX.to_be_bytes());
        with_bytes("misplaced", &parts, |mut session| {
            let (mut pictures, mut errors) = (Vec::new(), Vec::new());
            loop {
                match session.read_packet() {
                    Ok(packet) if packet.stream_index == 0 => {
                        pictures.push((packet.pts_seconds.expect("a time") * 10.0).round() as i64);
                    }
                    Ok(_) => {}
                    Err(MediaError::Eof) => break,
                    Err(err) => errors.push(err.to_string()),
                }
            }
            pictures.sort_unstable();
            assert_eq!(pictures, Vec::from_iter((0..10).chain(20..40)));
            assert_eq!(errors.len(), 1, "{errors:?}");
            assert!(errors[0].contains("not in the file"), "{errors:?}");
        });
    }

    #[test]
    fn a_missing_part_of_an_mp4_leaves_a_gap() {
        let parts = std::fs::read(small("late-sound-parts.mp4")).expect("fixture reads");
        let mut kept = atoms(&parts);
        let second = kept.iter().enumerate().filter(|(_, atom)| &atom[4..8] == b"moof").nth(1).expect("two parts").0;
        kept.drain(second..second + 2);
        with_bytes("gap", &kept.concat(), |mut session| {
            let [pictures, _] = track_times(&mut session);
            let mut shown = pictures.clone();
            shown.sort_unstable();
            assert_eq!(shown[..12], [0, 100, 200, 300, 400, 500, 600, 700, 800, 900, 2000, 2100]);

            // Nothing is there, so decoding starts from the last key picture before it.
            session.seek_seconds(1.5).expect("seeks into the gap");
            assert_eq!(track_times(&mut session)[0], pictures);
        });
    }

    /// Quiet parts take fewer bytes, so a place in the file says little about its time.
    #[test]
    fn an_mp3_with_a_changing_bitrate_seeks_to_the_right_frame() {
        const FRAME_SECONDS: f64 = 1152.0 / 44_100.0;
        // The header's third byte and the size of a frame.
        const QUIET: (u8, usize) = (0x10, 104);
        const MIDDLE: (u8, usize) = (0x90, 417);
        const LOUD: (u8, usize) = (0xe0, 1044);

        // Each frame has its number after the header and side information.
        let sound = |parts: &[((u8, usize), usize)]| {
            let frames = parts.iter().flat_map(|(kind, count)| std::iter::repeat_n(*kind, *count));
            Vec::from_iter((0u32..).zip(frames).flat_map(|(number, (bitrate, size))| {
                let mut frame = vec![0; size];
                frame[..4].copy_from_slice(&[0xff, 0xfb, bitrate, 0]);
                frame[40..44].copy_from_slice(&number.to_be_bytes());
                frame
            }))
        };
        let changing = sound(&[(QUIET, 1000), (LOUD, 3000), (MIDDLE, 1000)]);
        let mut tag = vec![0; 417];
        tag[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0]);
        tag[36..48].copy_from_slice(b"Xing\0\0\0\x03\0\0\x13\x88");
        let size = u32::try_from(changing.len() + tag.len()).unwrap();
        tag[48..52].copy_from_slice(&size.to_be_bytes());
        // The start and the middles of the last three quarters, where the reader looks for another bitrate.
        let hidden = [MIDDLE, LOUD, LOUD, MIDDLE, LOUD, MIDDLE, LOUD, MIDDLE];
        let hidden = hidden.map(|kind| (kind, if kind == LOUD { 399 } else { 1000 }));

        for (name, bytes, length_error) in [
            ("plain", changing.clone(), 0.05),
            ("tagged", [tag, changing].concat(), 0.001),
            ("hidden", sound(&hidden), 0.5),
        ] {
            let count: u32 = if name == "hidden" { 4 * 1000 + 4 * 399 } else { 5000 };
            let path = std::env::temp_dir().join(format!("{name}-bitrates-{}.mp3", std::process::id()));
            std::fs::write(&path, bytes).expect("writes");
            let mut session = MediaSession::open(path.to_str().expect("a UTF-8 path")).expect("opens");
            let length = session.duration_seconds().expect("a length");
            assert!((length / (f64::from(count) * FRAME_SECONDS) - 1.0).abs() < length_error, "{name} says {length}");

            for number in [2500u32, 10, 4990, count - 1, 999, 4500, 0, 1001] {
                session.seek_seconds((f64::from(number) + 0.5) * FRAME_SECONDS).expect("seeks");
                let packet = session.read_packet().expect("a packet");
                let time = packet.pts_seconds.expect("a time");
                assert_eq!(packet.data[40..44], number.to_be_bytes(), "{name}: another frame for {number}");
                assert!((time / FRAME_SECONDS - f64::from(number)).abs() < 0.01, "{name}: {number} is at {time}");
            }
            std::fs::remove_file(&path).expect("cleans up");
        }
    }

    /// A piece of a live stream keeps the times of the stream, and starts at 1000 s here.
    #[test]
    fn a_recording_whose_clock_starts_late_plays_from_zero() {
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");
        for name in ["late-clock.mkv", "late-clock.ogg"] {
            let mut session = MediaSession::open(format!("{folder}/{name}")).expect("opens");
            let length = session.duration_seconds().expect("a length");
            assert!((length - 2.0).abs() < 0.1, "{name} says {length}");
            for stream in session.streams() {
                assert!((stream.duration_seconds.expect("a length") - 2.0).abs() < 0.1, "{name}");
            }

            let first = session.read_packet().expect("a packet").pts_seconds.expect("a time");
            assert!(first < 0.1, "{name} starts at {first}");
            // The picture has a keyframe each second.
            session.seek_seconds(1.5).expect("seeks");
            let after = session.read_packet().expect("a packet").pts_seconds.expect("a time");
            assert!((1.0..1.5).contains(&after), "{name}: 1.5 s is at {after}");
            session.seek_seconds(0.0).expect("seeks");
            assert!(session.read_packet().expect("a packet").pts_seconds.is_some_and(|time| time < 0.1), "{name}");
        }

        let chapters = MediaSession::open(format!("{folder}/late-clock.mkv")).expect("opens").chapters();
        let chapters = Vec::from_iter(chapters.iter().map(|chapter| (chapter.start_seconds.round(), chapter.end_seconds.round())));
        assert_eq!(chapters, [(0.0, 1.0), (1.0, 2.0)]);
    }

    #[test]
    fn an_mp3_with_many_chapters_has_them_all() {
        let session = MediaSession::open(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/many-chapters.mp3")).expect("opens");
        let chapters = session.chapters();
        assert_eq!(chapters.len(), 40);
        for (index, chapter) in chapters.iter().enumerate() {
            assert_eq!(chapter.title, Some(format!("Part {}", index + 1)));
            assert!((chapter.start_seconds - index as f64 * 0.05).abs() < 1e-6, "{chapter:?}");
        }
    }

    /// Only the last page of an Ogg file is marked as the last one, and a recorder that was cut off
    /// didn't write it.
    #[test]
    fn an_ogg_that_was_cut_short_has_a_length() {
        let bytes = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/late-clock.ogg")).expect("reads");
        let path = std::env::temp_dir().join(format!("cut-{}.ogg", std::process::id()));
        std::fs::write(&path, &bytes[..bytes.len() * 2 / 3]).expect("writes");
        let mut session = MediaSession::open(&path).expect("opens");
        let length = session.duration_seconds().expect("a length");
        assert!((1.0..1.6).contains(&length), "it says {length}");
        session.seek_seconds(1.0).expect("seeks");
        assert!(session.read_packet().expect("a packet").pts_seconds.is_some_and(|time| (0.8..1.1).contains(&time)));
        std::fs::remove_file(&path).expect("cleans up");
    }

    /// Only the sample entry counts the channels of MP3 sound.
    #[test]
    fn mp3_sound_in_an_mp4_has_its_channels() {
        for name in ["mp3.mp4", "mp3.mov"] {
            let session = open_small(name);
            let sound = &session.streams()[0];
            let format = (sound.codec_name.as_str(), sound.sample_rate, sound.channels);
            assert_eq!(format, ("mp3", 22_050, 2), "{name}");
        }
    }

    #[test]
    fn a_file_that_was_cut_short_plays_up_to_there() {
        for name in ["moov-first.mp4", "no-length.mp4", "no-length.mkv"] {
            let whole = std::fs::read(small(name)).expect("fixture reads");
            let copy = std::env::temp_dir().join(format!("cut-short-{}-{name}", std::process::id()));
            std::fs::write(&copy, &whole[..whole.len() * 7 / 10]).expect("copy writes");
            let (_, end, errors) = stated_and_real_length(copy.to_str().expect("a UTF-8 path"));
            std::fs::remove_file(&copy).expect("copy removes");
            assert!((1.7..2.5).contains(&end), "{name} ends at {end}");
            assert!(errors.len() <= 1, "{name}: {errors:?}");
        }
    }

    /// The segment of an MKV states its length, which is then more than there is. The index is at the end.
    #[test]
    fn an_mkv_that_was_cut_short_plays_and_seeks_up_to_there() {
        let whole = std::fs::read(small("chirp.mkv")).expect("fixture reads");
        let (length, full, _) = stated_and_real_length(&small("chirp.mkv"));
        for percent in [30, 50, 95] {
            let copy = std::env::temp_dir().join(format!("cut-short-{}-{percent}.mkv", std::process::id()));
            std::fs::write(&copy, &whole[..whole.len() * percent / 100]).expect("copy writes");
            let (stated, end, errors) = stated_and_real_length(copy.to_str().expect("a UTF-8 path"));
            let mut session = MediaSession::open(&copy).expect("opens");
            session.seek_seconds(end / 2.0).expect("seeks");
            let packet = session.read_packet().expect("a packet follows");
            std::fs::remove_file(&copy).expect("copy removes");
            assert!((end / full - percent as f64 / 100.0).abs() < 0.15, "{percent}% ends at {end} of {full}");
            assert!(errors.len() <= 1 && stated == length, "{percent}%: {stated:?} {errors:?}");
            assert!(packet.pts_seconds.is_some_and(|pts| pts <= end / 2.0 + 0.1), "{:?}", packet.pts_seconds);
        }
    }

    /// A download that has its full size from the start has zeros where nothing has come yet.
    #[test]
    fn an_mkv_plays_on_after_zeros() {
        const CLUSTER_ID: [u8; 4] = [0x1f, 0x43, 0xb6, 0x75];
        let whole = std::fs::read(small("chirp.mkv")).expect("fixture reads");
        let find = |bytes: &[u8]| whole.windows(4).rposition(|word| word == bytes).expect("it is there");
        let (segment, last_cluster) = (find(&[0x18, 0x53, 0x80, 0x67]), find(&CLUSTER_ID));
        let read = |path: &std::path::Path| {
            let mut session = MediaSession::open(path).expect("opens");
            let (mut packets, mut errors) = (0, 0);
            loop {
                match session.read_packet() {
                    Ok(_) => packets += 1,
                    Err(MediaError::Eof) => return (packets, errors),
                    Err(_) => errors += 1,
                }
            }
        };
        let expected = read(small("chirp.mkv").as_ref());
        assert_eq!(expected.1, 0);

        // The reader takes 32 KiB at a time, so the cluster lies at each place around the end of that.
        for zeros in (32_740..32_800).chain([1, 15, 16, 17, 5_000_000]) {
            let len = (whole.len() - segment - 12 + zeros) as u64 | 1 << 56;
            let head = [&whole[..segment + 4], &len.to_be_bytes(), &whole[segment + 12..last_cluster]].concat();
            let path = std::env::temp_dir().join(format!("zeros-{}-{zeros}.mkv", std::process::id()));
            std::fs::write(&path, [&head[..], &vec![0; zeros], &whole[last_cluster..]].concat()).expect("copy writes");
            let (packets, errors) = read(&path);
            std::fs::remove_file(&path).expect("copy removes");
            assert_eq!((packets, errors), (expected.0, 1), "{zeros} zeros");
        }
    }

    /// Such as a download that is still going on, or a copy from a camera.
    #[test]
    fn a_file_that_grows_plays_to_its_end() {
        use std::io::Write as _;
        for name in ["chirp.mkv", "no-length.mkv", "moov-first.mp4", "no-length.mp4"] {
            let whole = std::fs::read(small(name)).expect("fixture reads");
            let (_, full, _) = stated_and_real_length(&small(name));
            let (start, rest) = whole.split_at(whole.len() / 2);
            let copy = std::env::temp_dir().join(format!("grows-{}-{name}", std::process::id()));
            let mut file = std::fs::File::create(&copy).expect("copy opens");
            file.write_all(start).expect("copy writes");
            let mut session = MediaSession::open(&copy).expect("opens");
            session.read_packet().expect("a packet");
            file.write_all(rest).expect("copy writes");
            let (end, errors) = play_out(&mut session);
            std::fs::remove_file(&copy).expect("copy removes");
            assert!(full - end < 0.01 && errors.is_empty(), "{name} ends at {end} of {full}: {errors:?}");
        }
    }

    /// Such as an audiobook. Its chapters are in the samples of a text track and in a list, and either can be missing.
    #[test]
    fn an_mp4_has_the_chapters_of_its_track_or_its_list() {
        let whole = std::fs::read(small("chapters.m4a")).expect("fixture reads");
        let without = |atoms: &[&[u8; 4]]| {
            let mut bytes = whole.clone();
            for atom in atoms {
                let at = bytes.windows(4).position(|word| word == *atom).expect("has the atom");
                bytes[at..at + 4].copy_from_slice(b"none");
            }
            let path = std::env::temp_dir().join(format!("chapters-{}.m4a", std::process::id()));
            std::fs::write(&path, &bytes).expect("copy writes");
            let session = MediaSession::open(&path).expect("opens");
            std::fs::remove_file(&path).expect("copy removes");
            let chapters = session.chapters().into_iter().map(|chapter| {
                let milliseconds = |seconds: f64| (seconds * 1000.0).round() as i64;
                (milliseconds(chapter.start_seconds), milliseconds(chapter.end_seconds), chapter.title.unwrap_or_default())
            });
            ((0..session.track_count()).map(|index| session.is_chapters(index)).collect::<Vec<_>>(), Vec::from_iter(chapters))
        };
        let chapters = [(0, 1000, "Eins"), (1000, 1500, "Fünf"), (1500, 2500, "Three")];
        let chapters = chapters.map(|(start, end, title)| (start, end, title.to_owned())).to_vec();
        assert_eq!(without(&[]), (vec![false, true], chapters.clone()));
        assert_eq!(without(&[b"chpl"]), (vec![false, true], chapters.clone()));
        assert_eq!(without(&[b"chap"]), (vec![false, false], chapters));
        assert_eq!(without(&[b"chap", b"chpl"]), (vec![false, false], vec![]));
    }

    /// A damaged table can give each title the size of the whole film.
    #[test]
    fn chapter_titles_are_read_whatever_size_the_table_states() {
        let whole = std::fs::read(small("chapters.m4a")).expect("fixture reads");
        // The title track is the last one. Its table says 0 for sizes of their own, and that there are three.
        let sizes = whole.windows(4).rposition(|word| word == b"stsz").expect("has sizes") + 8;
        assert_eq!(whole[sizes..sizes + 8], [0, 0, 0, 0, 0, 0, 0, 3]);
        let path = std::env::temp_dir().join(format!("chapter-sizes-{}.m4a", std::process::id()));
        // The second length is a film of 12 GB, in a file with a hole. Its zeros aren't looked at either.
        for len in [whole.len() as u64, 12_000_000_000] {
            let mut bytes = whole.clone();
            bytes[sizes..sizes + 4].copy_from_slice(&4_000_000_000u32.to_be_bytes());
            std::fs::write(&path, &bytes).expect("copy writes");
            std::fs::File::options().write(true).open(&path).and_then(|file| file.set_len(len)).expect("copy grows");
            let mut session = MediaSession::open(&path).expect("opens");
            let titles: Vec<_> = session.chapters().into_iter().map(|chapter| chapter.title).collect();
            let packets = read_all(&mut session);
            std::fs::remove_file(&path).expect("copy removes");
            assert_eq!(titles, [Some("Eins".to_owned()), None, None], "{len} bytes");
            assert_eq!(packets.len(), 21, "all of the sound and no title");
        }
    }

    /// The titles are read before the first packet, and the reader then finds its way back to the fragments.
    #[test]
    fn an_mp4_in_fragments_with_chapters_plays_to_its_end() {
        let mut session = open_small("chapters-in-fragments.mp4");
        let chapters: Vec<_> = session.chapters().into_iter().map(|chapter| (chapter.start_seconds, chapter.title.unwrap_or_default())).collect();
        assert_eq!(chapters, [(0.0, "Eins".to_owned()), (1.0, "Fünf".to_owned()), (1.5, "Three".to_owned())]);
        assert!(session.is_chapters(2));
        // As many pictures and sounds as ffprobe finds. The titles aren't there to be played.
        let count = |packets: &[(usize, Option<i64>, Vec<u8>)]| [0, 1, 2].map(|index| packets.iter().filter(|(of, _, _)| *of == index).count());
        assert_eq!(count(&read_all(&mut session)), [25, 21, 0]);
        session.seek_seconds(1.2).expect("seeks");
        let [pictures, sounds, titles] = count(&read_all(&mut session));
        assert!((13..=15).contains(&pictures) && sounds > 9 && titles == 0, "{pictures} pictures and {sounds} sounds");
    }

    fn open_small(name: &str) -> MediaSession {
        MediaSession::open(&small(name)).expect("fixture opens")
    }

    /// The sound of `audio-mp3.mp3` lies in a chunk that readers skip.
    #[test]
    fn an_avi_is_not_taken_for_the_sound_inside_it() {
        let film = std::fs::read(fixture("mpeg4.avi")).expect("fixture reads");
        let sound = std::fs::read(fixture("audio-mp3.mp3")).expect("fixture reads");
        let sound = &sound[..sound.len() & !1];
        let at = film.windows(4).position(|word| word == b"movi").expect("has frames") - 8;
        let length = |bytes: usize| u32::try_from(bytes).unwrap().to_le_bytes();
        let riff = length(film.len() + sound.len());
        let mixed = [b"RIFF", &riff[..], &film[8..at], b"JUNK", &length(sound.len()), sound, &film[at..]].concat();
        let path = std::env::temp_dir().join(format!("play-avi-{}.avi", std::process::id()));
        std::fs::write(&path, mixed).expect("writes");
        let session = MediaSession::open(&path);
        std::fs::remove_file(&path).expect("cleans up");
        let kinds: Vec<_> = session.expect("opens").streams().iter().map(|stream| stream.kind).collect();
        assert_eq!(kinds, [StreamKind::Video, StreamKind::Audio]);
    }

    /// x265 writes its settings into the header.
    #[test]
    fn an_mp4_with_the_settings_of_x265_opens() {
        let mut session = open_small("hevc-x265-settings.mp4");
        assert_eq!(session.streams()[0].codec_name, "hevc");
        assert!(session.streams()[0].extradata.len() > 1024);
        session.read_packet().expect("a packet follows");
    }

    /// Each of these files once ended the player.
    #[test]
    fn damaged_mp4_numbers_are_an_error_not_a_stop() {
        let path = |name: &str| format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        let read_all = |name: &str| -> Result<usize, MediaError> {
            let mut session = MediaSession::open(&path(name))?;
            let mut packets = 0;
            loop {
                match session.read_packet() {
                    Ok(_) => packets += 1,
                    Err(MediaError::Eof) => return Ok(packets),
                    Err(error) => return Err(error),
                }
            }
        };
        let offset = read_all("damaged-run-offset.mp4");
        assert!(matches!(offset, Err(MediaError::Damaged(_))), "{offset:?}");
        let entry = read_all("damaged-lpcm-entry.mov").expect_err("one track, and it can't be read").to_string();
        assert!(entry.ends_with("cannot read track 1 (lpcm)"), "{entry}");
        // The flags in this file are unusual, but its frames are sound.
        assert_eq!(read_all("odd-sample-flags.mp4").expect("reads to the end"), 3);
    }

    /// Makes the offsets of a file right after `shift` more bytes in front of its data.
    fn shift_offsets(bytes: &mut [u8], shift: i32) {
        let tables = (0..bytes.len() - 4).filter(|&at| &bytes[at..at + 4] == b"stco").collect::<Vec<_>>();
        for table in tables {
            let read = |bytes: &[u8], at: usize| u32::from_be_bytes(bytes[at..at + 4].try_into().expect("four bytes"));
            for at in (0..read(bytes, table + 8) as usize).map(|index| table + 12 + 4 * index) {
                let offset = read(bytes, at).wrapping_add_signed(shift);
                bytes[at..at + 4].copy_from_slice(&offset.to_be_bytes());
            }
        }
    }

    #[test]
    fn a_film_of_an_old_camera_opens() {
        let packets = |bytes: &[u8]| {
            let path = std::env::temp_dir().join(format!("play-old-camera-{}.mov", std::process::id()));
            std::fs::write(&path, bytes).expect("writes");
            let session = MediaSession::open(&path);
            std::fs::remove_file(&path).expect("cleans up");
            let mut session = session.expect("opens");
            assert!(session.metadata().is_empty());
            read_all(&mut session)
        };
        let whole = std::fs::read(small("jpeg.mov")).expect("fixture reads");
        let expected = read_all(&mut open_small("jpeg.mov"));
        assert!(!expected.is_empty());
        let first = u32::from_be_bytes(whole[..4].try_into().expect("four bytes")) as usize;
        assert_eq!(&whole[4..8], b"ftyp");
        for start in [&b""[..], b"\0\0\0\x08wide", b"\0\0\0\x0cskip1234"] {
            let mut bytes = [start, &whole[first..]].concat();
            shift_offsets(&mut bytes, start.len() as i32 - first as i32);
            // Without this, the tags of FFmpeg are in the way.
            let user_data = bytes.windows(4).position(|word| word == b"udta").map(|at| at..at + 4);
            user_data.into_iter().for_each(|at| bytes[at].copy_from_slice(b"free"));
            assert_eq!(packets(&bytes), expected);
        }
    }

    /// Only the first part of the settings of the sound is needed. What follows can be missing or have a wrong length.
    #[test]
    fn sound_whose_settings_are_not_whole_plays() {
        let whole = std::fs::read(small("song.m4a")).expect("fixture reads");
        let (_, _, expected) = tags_of("whole.m4a", &whole);
        let settings = whole.windows(4).position(|word| word == b"esds").expect("has settings") + 8;
        let tail = settings + whole[settings..].windows(4).position(|word| word == b"\x06\x80\x80\x80").expect("has the last part");
        assert_eq!((whole[settings], &whole[settings + 1..settings + 4]), (3, &b"\x80\x80\x80"[..]));
        for changes in [&[(tail, 0x0e), (tail + 4, 0)][..], &[(tail + 4, 0x10)], &[(tail + 5, 9)], &[(settings + 4, 0x7f)]] {
            let mut bytes = whole.clone();
            changes.iter().for_each(|&(at, value)| bytes[at] = value);
            assert_eq!(tags_of("settings.m4a", &bytes).2, expected, "{changes:?}");
        }
    }

    #[test]
    fn a_track_of_an_unknown_kind_does_not_stop_the_others() {
        let mut session = open_small("time-code.mov");
        let kinds = |session: &MediaSession| session.streams().iter().map(|stream| stream.kind).collect::<Vec<_>>();
        assert_eq!(kinds(&session), [StreamKind::Video, StreamKind::Audio]);
        assert_eq!((session.track_count(), session.track_name(2)), (3, "track 3 (tmcd)".to_string()));
        let packets = read_all(&mut session);
        assert!([0, 1].iter().all(|track| packets.iter().any(|(index, _, _)| index == track)));
        session.seek_seconds(0.2).expect("seeks");
        session.read_packet().expect("a packet follows");

        // One entry more is stated than there is.
        let opened = |name: &str, change: &dyn Fn(&mut Vec<u8>)| {
            let mut bytes = std::fs::read(small(name)).expect("fixture reads");
            change(&mut bytes);
            let path = std::env::temp_dir().join(format!("play-entries-{}-{name}", std::process::id()));
            std::fs::write(&path, bytes).expect("writes");
            let session = MediaSession::open(&path);
            std::fs::remove_file(&path).expect("cleans up");
            session
        };
        let last = |bytes: &[u8], name: &[u8]| bytes.windows(4).rposition(|word| word == name).expect("is there");
        let session = opened("time-code.mov", &|bytes| {
            let entry = bytes.windows(4).position(|word| word == b"mp4a").expect("has sound");
            assert_eq!(bytes[entry - 8..entry - 4], 1u32.to_be_bytes());
            bytes[entry - 5] = 2;
        });
        assert_eq!(kinds(&session.expect("opens")), [StreamKind::Video, StreamKind::Audio]);

        // The second clip can't be read without its settings, but that is no matter if no sample belongs to it.
        let other = |bytes: &mut Vec<u8>| {
            let settings = last(bytes, b"avcC");
            bytes[settings..settings + 4].copy_from_slice(b"free");
        };
        let error = opened("two-settings-h264.mp4", &other).err().expect("can't be read").to_string();
        assert!(error.contains("cannot read track 1 (avc1)"), "{error}");
        let session = opened("two-settings-h264.mp4", &|bytes| {
            other(bytes);
            let table = last(bytes, b"stsc");
            assert_eq!(bytes[table + 32..table + 36], 2u32.to_be_bytes());
            bytes[table + 35] = 1;
        });
        assert_eq!(kinds(&session.expect("opens")), [StreamKind::Video]);

        // Each clip can have an entry of its own, but a file of a few megabytes can't have a million.
        for (count, is_readable) in [(1024usize, true), (1025, false)] {
            let session = opened("two-settings-h264.mp4", &|bytes| {
                let table = last(bytes, b"stsd");
                let len = u32::from_be_bytes(bytes[table - 4..table].try_into().unwrap()) as usize;
                let more = [0, 0, 0, 8, b'f', b'r', b'e', b'e'].repeat(count - 2);
                for name in [b"moov", b"trak", b"mdia", b"minf", b"stbl", b"stsd"] {
                    let size = last(bytes, name) - 4;
                    let len = u32::from_be_bytes(bytes[size..size + 4].try_into().unwrap()) + more.len() as u32;
                    bytes[size..size + 4].copy_from_slice(&len.to_be_bytes());
                }
                bytes[table + 8..table + 12].copy_from_slice(&(count as u32).to_be_bytes());
                bytes.splice(table - 4 + len..table - 4 + len, more);
            });
            assert_eq!(session.is_ok(), is_readable, "{count} entries");
        }
    }

    /// The fragments leave out how long a sample is. The defaults of the tracks are in another order than the tracks.
    #[test]
    fn the_defaults_of_a_fragmented_mp4_are_those_of_the_same_track() {
        let word = |bytes: &[u8], at: usize| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap());
        let places = |bytes: &[u8], name: &[u8]| -> Vec<usize> {
            bytes.windows(4).enumerate().filter(|(_, word)| *word == name).map(|(at, _)| at).collect()
        };
        let path = std::env::temp_dir().join(format!("play-defaults-{}.mp4", std::process::id()));
        let mut read = |bytes: &[u8]| {
            std::fs::write(&path, bytes).expect("writes");
            let session = MediaSession::open(&path);
            std::fs::remove_file(&path).expect("cleans up");
            read_all(&mut session.expect("opens"))
        };
        let mut bytes = std::fs::read(small("late-sound-parts.mp4")).expect("fixture reads");
        let right = read(&bytes);
        assert!([0, 1].iter().all(|track| right.iter().any(|(index, _, _)| index == track)));

        let defaults = places(&bytes, b"trex");
        assert_eq!(defaults.iter().map(|at| word(&bytes, at + 8)).collect::<Vec<_>>(), [1, 2]);
        for fragment in places(&bytes, b"tfhd") {
            let (flags, track) = (word(&bytes, fragment + 4), word(&bytes, fragment + 8));
            assert_eq!(flags & 0xb, 8, "of the first fields, only the length is there");
            let end = fragment - 4 + word(&bytes, fragment - 4) as usize;
            let len = bytes[fragment + 12..fragment + 16].to_vec();
            bytes.copy_within(fragment + 16..end, fragment + 12);
            bytes[fragment + 4..fragment + 8].copy_from_slice(&(flags & !8).to_be_bytes());
            let default = defaults[track as usize - 1] + 16;
            bytes[default..default + 4].copy_from_slice(&len);
        }
        assert!(read(&bytes) == right);

        let second = bytes[defaults[1]..defaults[1] + 28].to_vec();
        bytes.copy_within(defaults[0]..defaults[0] + 28, defaults[1]);
        bytes[defaults[0]..defaults[0] + 28].copy_from_slice(&second);
        assert!(read(&bytes) == right);
    }

    /// The tags of a file with these bytes, the number of its chapters, and its sound.
    fn tags_of(name: &str, bytes: &[u8]) -> (Vec<(String, String)>, usize, Vec<u8>) {
        let path = std::env::temp_dir().join(format!("play-tags-{}-{name}", std::process::id()));
        std::fs::write(&path, bytes).expect("writes");
        let session = MediaSession::open(&path);
        std::fs::remove_file(&path).expect("cleans up");
        let mut session = session.expect("opens");
        let mut tags = session.metadata();
        tags.retain(|(key, _)| key != "encoder");
        (tags, session.chapters().len(), read_all(&mut session).into_iter().flat_map(|(_, _, data)| data).collect())
    }

    fn pairs(tags: &[(&str, &str)]) -> Vec<(String, String)> {
        tags.iter().map(|(key, value)| (key.to_string(), value.to_string())).collect()
    }

    /// A Matroska element with a size of four bytes.
    fn mkv(id: &[u8], parts: &[&[u8]]) -> Vec<u8> {
        let body = parts.concat();
        [id, &(0x1000_0000 | body.len() as u32).to_be_bytes(), &body].concat()
    }

    /// FFmpeg writes all tags without saying what they are about. MKVToolNix has those of the song and of its album,
    /// each on a level of its own. The title is that of the segment.
    #[test]
    fn the_tags_and_covers_of_a_matroska_file_are_read() {
        let tag = |level: Option<u8>, tags: &[(&str, &str)]| {
            let target = level.map(|level| mkv(&[0x68, 0xca], &[&[level]])).unwrap_or_default();
            let named = |(name, value): &(&str, &str)| {
                mkv(&[0x67, 0xc8], &[&mkv(&[0x45, 0xa3], &[name.as_bytes()]), &mkv(&[0x44, 0x87], &[value.as_bytes()])])
            };
            let tags = tags.iter().flat_map(named).collect::<Vec<u8>>();
            mkv(&[0x73, 0x73], &[&mkv(&[0x63, 0xc0], &[&target]), &tags])
        };
        let elements = |tags: &[Vec<u8>]| tags.iter().flat_map(|tag| mkv(&[0x12, 0x54, 0xc3, 0x67], &[tag])).collect::<Vec<u8>>();
        let file = |title: &str, rest: &[&[u8]]| {
            let head = mkv(&[0x1a, 0x45, 0xdf, 0xa3], &[&mkv(&[0x42, 0x82], &[b"matroska"])]);
            let info = mkv(&[0x15, 0x49, 0xa9, 0x66], &[&mkv(&[0x7b, 0xa9], &[title.as_bytes()])]);
            let sound = mkv(&[0xe1], &[&mkv(&[0xb5], &[&8000f32.to_be_bytes()]), &mkv(&[0x9f], &[&[1]]), &mkv(&[0x62, 0x64], &[&[16]])]);
            let number = [mkv(&[0xd7], &[&[1]]), mkv(&[0x73, 0xc5], &[&[1]]), mkv(&[0x83], &[&[2]])].concat();
            let track = mkv(&[0xae], &[&number, &mkv(&[0x86], &[b"A_PCM/INT/LIT"]), &sound]);
            let block = mkv(&[0xa3], &[&[0x81, 0, 0, 0x80], &[0; 1600]]);
            let cluster = mkv(&[0x1f, 0x43, 0xb6, 0x75], &[&mkv(&[0xe7], &[&[0]]), &block]);
            let tracks = mkv(&[0x16, 0x54, 0xae, 0x6b], &[&track]);
            [head, mkv(&[0x18, 0x53, 0x80, 0x67], &[&info, &tracks, &rest.concat(), &cluster])].concat()
        };

        let ffmpeg = [("ARTIST", "Mira"), ("ALBUM", "Low"), ("DATE", "2026"), ("PART_NUMBER", "3/12"), ("ALBUM_ARTIST", "Vale")];
        let (tags, ..) = tags_of("a.mka", &file("Night", &[&elements(&[tag(None, &ffmpeg)])]));
        let names = [("title", "Night"), ("artist", "Mira"), ("album", "Low"), ("date", "2026"), ("track", "3/12"), ("album_artist", "Vale")];
        assert_eq!(tags, pairs(&names));

        let album = tag(Some(50), &[("TITLE", "Low"), ("ARTIST", "Vale"), ("DATE_RELEASED", "2026")]);
        let song = tag(Some(30), &[("TITLE", "Night"), ("ARTIST", "Mira"), ("PART_NUMBER", "3")]);
        let (mut tags, ..) = tags_of("b.mka", &file("", &[&elements(&[album, song])]));
        tags.sort();
        let names = [("album", "Low"), ("album_artist", "Vale"), ("artist", "Mira"), ("date", "2026"), ("title", "Night"), ("track", "3")];
        assert_eq!(tags, pairs(&names));

        let attached = |name: &str, kind: &str, data: &[u8]| {
            let named = [mkv(&[0x46, 0x6e], &[name.as_bytes()]), mkv(&[0x46, 0x60], &[kind.as_bytes()])].concat();
            mkv(&[0x61, 0xa7], &[&named, &mkv(&[0x46, 0x5c], &[data]), &mkv(&[0x46, 0xae], &[&[data[0]]])])
        };
        let (font, back) = (attached("a.ttf", "font/ttf", b"1"), attached("back.png", "image/png", b"2"));
        let files = mkv(&[0x19, 0x41, 0xa4, 0x69], &[&font, &back, &attached("Cover.jpg", "image/jpeg", b"3")]);
        let path = std::env::temp_dir().join(format!("play-attached-{}.mka", std::process::id()));
        std::fs::write(&path, file("Night", &[&files])).expect("writes");
        let session = MediaSession::open(&path);
        std::fs::remove_file(&path).expect("cleans up");
        let session = session.expect("opens");
        assert_eq!(session.metadata(), pairs(&[("title", "Night")]));
        assert_eq!(session.cover().expect("reads").expect("a cover").data, b"3");
        assert_eq!(session.streams().iter().filter(|stream| stream.attached).count(), 2);
    }

    /// An atom of an MP4.
    fn atom(name: &[u8], parts: &[&[u8]]) -> Vec<u8> {
        let body = parts.concat();
        [&(body.len() as u32 + 8).to_be_bytes(), name, &body].concat()
    }

    /// A fixture whose last atom is `moov`, with more in that atom.
    fn with_atoms(name: &str, atoms: &[u8]) -> Vec<u8> {
        let mut bytes = std::fs::read(small(name)).expect("fixture reads");
        let moov = bytes.windows(4).rposition(|word| word == b"moov").expect("has a moov") - 4;
        let len = (bytes.len() - moov + atoms.len()) as u32;
        bytes[moov..moov + 4].copy_from_slice(&len.to_be_bytes());
        [&bytes[..], atoms].concat()
    }

    /// Older files have texts right in the user data. Newer ones have a list of names and one of values, in an atom
    /// that has a version when FFmpeg writes it, and none when a camera does.
    #[test]
    fn the_tags_of_a_quicktime_film_are_read() {
        let tags = |atoms: &[&[u8]]| {
            let (mut tags, ..) = tags_of("tagged.mov", &with_atoms("sound-s8.mov", &atoms.concat()));
            tags.retain(|(key, _)| !key.contains("brand") && key != "minor_version");
            tags
        };
        let text = |name: &[u8], text: &[u8]| atom(&[b"\xa9", name].concat(), &[&(text.len() as u16).to_be_bytes(), &[0, 0], text]);
        let old = [text(b"nam", b"Caf\x8e \xd2Low\xd3"), text(b"ART", "J\u{fc}rgen".as_bytes()), text(b"day", b"1999"), text(b"mak", b"Canon")];
        let old = atom(b"udta", &[&old.concat(), &[0; 4]]);
        let from_old = [("title", "Caf\u{e9} \u{201c}Low\u{201d}"), ("artist", "J\u{fc}rgen"), ("date", "1999"), ("\u{a9}mak", "Canon")];
        assert_eq!(tags(&[&old]), pairs(&from_old));

        let list = |version: &[u8], values: &[(&str, &str)]| {
            let name = |name: &str| atom(b"mdta", &[name.as_bytes()]);
            let names = values.iter().flat_map(|(key, _)| name(key)).collect::<Vec<u8>>();
            let count = values.len() as u32;
            let value = |(index, (_, text)): (usize, &(&str, &str))| {
                atom(&(index as u32 + 1).to_be_bytes(), &[&atom(b"data", &[&[0, 0, 0, 1, 0, 0, 0, 0], text.as_bytes()])])
            };
            let values = values.iter().enumerate().flat_map(value).collect::<Vec<u8>>();
            let handler = atom(b"hdlr", &[&[0; 8], b"mdta", &[0; 14]]);
            let names = atom(b"keys", &[&[0; 4], &count.to_be_bytes(), &names]);
            atom(b"meta", &[version, &handler, &names, &atom(b"ilst", &[&values])])
        };
        let camera = list(&[], &[("com.apple.quicktime.title", "Sea"), ("com.apple.quicktime.model", "Phone")]);
        let from_camera = [("title", "Sea"), ("com.apple.quicktime.model", "Phone")];
        assert_eq!(tags(&[&camera]), pairs(&from_camera));
        let ffmpeg = list(&[0; 4], &[("title", "Night"), ("track", "3/12")]);
        assert_eq!(tags(&[&atom(b"udta", &[&ffmpeg])]), pairs(&[("title", "Night"), ("track", "3/12")]));

        // What is in two places is there once.
        assert_eq!(tags(&[&old, &camera]), pairs(&[&from_camera[..], &from_old[1..]].concat()));
    }

    /// The other tags, and the song, are there without it.
    #[test]
    fn a_damaged_tag_keeps_no_song_from_opening() {
        let data = |kind: &[u8; 4], value: &[u8]| atom(b"data", &[kind, &[0; 4], value]);
        let text = |name: &[u8], value: &[u8]| atom(name, &[&data(&[0, 0, 0, 1], value)]);
        let song = [
            text(b"\xa9nam", b"Night"),
            atom(b"\xa9ART", &[&data(&[7, 0, 0, 1], b"?")]),
            text(b"\xa9wrt", b"Bo"),
            atom(b"trkn", &[&data(&[0; 4], &[0, 0, 0, 3, 0, 12, 0, 0])]),
            atom(b"disk", &[&data(&[0; 4], &[0, 0, 0, 2, 0, 0])]),
        ];
        let handler = atom(b"hdlr", &[&[0; 8], b"mdir", &[0; 13]]);
        let list = |end: &[u8]| atom(b"udta", &[&atom(b"meta", &[&[0; 4], &handler, &atom(b"ilst", &[&song.concat(), end])])]);
        let (_, _, sound) = tags_of("whole.mov", &with_atoms("sound-s8.mov", &[]));
        for end in [&b""[..], b"\0\0\0\x03\xa9albLow!"] {
            let (tags, _, still) = tags_of("damaged.mov", &with_atoms("sound-s8.mov", &list(end)));
            assert_eq!(tags[..4], pairs(&[("title", "Night"), ("composer", "Bo"), ("track", "3/12"), ("disc", "2")]));
            assert_eq!(still, sound);
        }
    }

    /// iTunes wrote the sizes of ID3v2.4 frames as plain numbers. Text that is stated as Latin-1 is often Windows-1252.
    #[test]
    fn the_tags_of_old_songs_are_read() {
        let song = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/many-chapters.mp3")).expect("reads");
        let old_tag = 10 + song[6..10].iter().fold(0, |sum, byte| (sum << 7) | usize::from(*byte));
        let album = "Album ".repeat(40);
        let frames: Vec<u8> = [
            (b"TIT2", b"\0Don\x92t \x96 Caf\xe9".to_vec()),
            (b"TALB", [b"\0", album.as_bytes()].concat()),
            (b"TPE1", b"\x03One\0Two\0".to_vec()),
            (b"TCON", b"\0(17)\0(4)".to_vec()),
        ]
        .iter()
        .flat_map(|(id, body)| [&id[..], &(body.len() as u32).to_be_bytes(), &[0, 0], body].concat())
        .collect();
        let size = [21, 14, 7, 0].map(|shift| (frames.len() >> shift) as u8 & 0x7f);
        let bytes = [b"ID3\x04\0\0", &size[..], &frames, &song[old_tag..]].concat();
        let (tags, ..) = tags_of("old.mp3", &bytes);
        let expected = [("title", "Don\u{2019}t \u{2013} Caf\u{e9}"), ("album", &album), ("artist", "One;Two"), ("genre", "Rock;Disco")];
        assert_eq!(tags, pairs(&expected));

        let mut old = [0; 128];
        for (at, text) in [(0, &b"TAG"[..]), (3, b"Don\x92t"), (33, b"Bj\xf6rk"), (127, b"\x11")] {
            old[at..at + text.len()].copy_from_slice(text);
        }
        let (tags, ..) = tags_of("older.mp3", &[&song[old_tag..], &old].concat());
        assert_eq!(tags[..2], pairs(&[("title", "Don\u{2019}t"), ("artist", "Bj\u{f6}rk")]));
    }

    /// The tags are around the sound, most often after it.
    #[test]
    fn the_tags_of_a_wav_are_read() {
        let chunk = |id: &[u8; 4], body: &[u8]| {
            let padding = &[0][..body.len() % 2];
            [&id[..], &(body.len() as u32).to_le_bytes(), body, padding].concat()
        };
        let format = chunk(b"fmt ", &[1, 0, 1, 0, 0x40, 0x1f, 0, 0, 0x40, 0x1f, 0, 0, 1, 0, 8, 0]);
        let sound = chunk(b"data", &[128; 801]);
        let info = chunk(b"LIST", &[&b"INFO"[..], &chunk(b"INAM", b"Caf\xe9\0\0"), &chunk(b"IART", b"Bj\xc3\xb6rk\0")].concat());
        // A title, and a chapter with one.
        let title = |text: &str| [&b"TIT2\0\0\0"[..], &[text.len() as u8 + 1], b"\0\0\0", text.as_bytes()].concat();
        let part = [&b"one\0\0\0\0\0\0\0\0\x32\xff\xff\xff\xff\xff\xff\xff\xff"[..], &title("Part")].concat();
        let frames = [title("Song"), [&b"CHAP\0\0\0"[..], &[part.len() as u8], b"\0\0", &part].concat()].concat();
        let id3 = chunk(b"id3 ", &[&b"ID3\x03\0\0\0\0\0"[..], &[frames.len() as u8], &frames].concat());
        let cues = chunk(b"cue ", &[0; 4]);

        let named = pairs(&[("title", "Caf\u{e9}"), ("artist", "Bj\u{f6}rk")]);
        let song = pairs(&[("title", "Song")]);
        for (order, expected) in [
            (vec![&format, &info, &sound], (&named, 0)),
            (vec![&format, &sound, &cues, &info], (&named, 0)),
            (vec![&format, &id3, &sound], (&song, 1)),
            (vec![&format, &sound, &id3, &info], (&song, 1)),
            (vec![&format, &info, &sound, &id3], (&song, 1)),
            (vec![&format, &sound], (&Vec::new(), 0)),
        ] {
            let body = order.into_iter().flatten().copied().collect::<Vec<u8>>();
            let bytes = [b"RIFF", &(body.len() as u32 + 4).to_le_bytes()[..], b"WAVE", &body].concat();
            let (tags, chapters, sound) = tags_of("tagged.wav", &bytes);
            assert_eq!((&tags, chapters), expected);
            assert_eq!(sound, [128; 801]);
        }
    }

    #[test]
    fn the_date_of_an_m4a_is_its_release() {
        use symphonia::core::meta::{RawTag, StandardTag, Tag};
        let date = std::sync::Arc::new("1999".to_string());
        let tag = Tag::new_std(RawTag::new("\u{a9}day", "1999"), StandardTag::ReleaseDate(date));
        assert_eq!((pilot_tag_key(&tag), pilot_tag_value(&tag)), ("date".to_string(), Some("1999".to_string())));
    }

    #[test]
    fn exposes_track_metadata() {
        let session = open("audio-cover.flac");
        let audio: Vec<_> = session
            .streams()
            .into_iter()
            .filter(|stream| stream.kind == StreamKind::Audio)
            .collect();
        assert_eq!(audio.len(), 1);
        assert_eq!(audio[0].codec_name, "flac");
        let titles: Vec<_> = session
            .metadata()
            .into_iter()
            .filter(|(key, _)| key.eq_ignore_ascii_case("title"))
            .map(|(_, value)| value)
            .collect();
        assert!(
            titles.iter().any(|title| title.contains("Paper Satellites")),
            "cover title tagged: {titles:?}"
        );
    }

    fn packet_payload(session: &mut MediaSession, audio_index: usize) -> Vec<u8> {
        let mut payload = Vec::new();
        loop {
            match session.read_packet() {
                Ok(packet) => {
                    if packet.stream_index == audio_index {
                        payload.extend_from_slice(&packet.data);
                    }
                }
                Err(MediaError::Eof) => return payload,
                Err(error) => panic!("read packet: {error}"),
            }
        }
    }


    #[test]
    fn pilots_accept_every_corpus_fixture() {
        let names = [
            "audio-alac.m4a",
            "audio-cover-jpeg.mp3",
            "audio-cover.flac",
            "audio-flac.flac",
            "audio-mono.wav",
            "audio-mp3.mp3",
            "audio-ogg.ogg",
            "audio-wav.wav",
            "av1.webm",
            "chapters.mkv",
            "colon:name.mp4",
            "h264-embedded-srt.mkv",
            "h264-movtext.mp4",
            "h264.mp4",
            "hevc.mkv",
            "mpeg4.avi",
            "multiaudio.mkv",
            "naïve 日本語.mp4",
            "surround51.wav",
            "vfr.mkv",
            "vp9-webvtt.webm",
            "vp9.webm",
            "with space.mp4",
        ];
        for name in names {
            let path = fixture(name);
            let mut reference = MediaSession::open_inner(&path, false).expect("reference opens");
            let reference_streams = reference.streams();
            let reference_payloads = stream_payloads(&mut reference, &reference_streams);
            let reference_attachments = reference.attachments().expect("reference attachments");

            let mut pilot = MediaSession::open_inner(&path, true).expect("pilot opens");
            assert!(
                pilot.symphonia.is_some() || pilot.avi.is_some(),
                "{name} should use a pilot, not libavformat"
            );
            let pilot_streams = pilot.streams();
            let describe = |streams: &[StreamInfo]| {
                Vec::from_iter(streams.iter().map(|s| (s.kind, s.codec_name.clone(), s.attached)))
            };
            assert_eq!(describe(&pilot_streams), describe(&reference_streams), "{name} stream list");
            let pilot_payloads = stream_payloads(&mut pilot, &pilot_streams);
            for (index, stream) in pilot_streams.iter().enumerate() {
                if stream.attached {
                    continue;
                }
                if stream.kind == StreamKind::Subtitle && stream.codec_name != "subrip" {
                    continue;
                }
                assert_eq!(pilot_payloads[index], reference_payloads[index], "{name} stream {index} payload bytes");
            }
            let pilot_attachments = pilot.attachments().expect("pilot attachments");
            assert_eq!(pilot_attachments.len(), reference_attachments.len(), "{name} attachment count");
            for (got, want) in pilot_attachments.iter().zip(reference_attachments.iter()) {
                assert_eq!(got.codec_name, want.codec_name, "{name} attachment codec");
                assert_eq!(got.data, want.data, "{name} attachment bytes");
            }
        }
    }

    #[test]
    fn symphonia_pilot_matches_ffmpeg_packets() {
        for name in ["audio-wav.wav", "audio-flac.flac", "audio-mp3.mp3", "audio-ogg.ogg", "audio-cover.flac"] {
            let path = fixture(name);
            let mut reference = MediaSession::open_inner(&path, false).expect("ffmpeg session opens");
            let reference_streams = reference.streams();
            let reference_audio = reference_streams
                .iter()
                .find(|stream| stream.kind == StreamKind::Audio)
                .expect("reference audio stream")
                .clone();
            let reference_payload = packet_payload(&mut reference, reference_audio.index);

            let mut pilot = MediaSession::open_inner(&path, true).expect("pilot session opens");
            assert!(pilot.symphonia.is_some(), "{name} should use the Symphonia pilot");
            let pilot_streams = pilot.streams();
            let pilot_audio = pilot_streams
                .iter()
                .find(|stream| stream.kind == StreamKind::Audio)
                .expect("pilot audio stream");
            assert_eq!(pilot_audio.codec_name, reference_audio.codec_name, "{name} codec");
            assert_eq!(pilot_audio.sample_rate, reference_audio.sample_rate, "{name} sample rate");
            assert_eq!(pilot_audio.channels, reference_audio.channels, "{name} channels");
            let pilot_payload = packet_payload(&mut pilot, pilot_audio.index);
            assert_eq!(pilot_payload, reference_payload, "{name} packet payload bytes");
        }
    }

    fn stream_payloads(session: &mut MediaSession, streams: &[StreamInfo]) -> Vec<Vec<u8>> {
        let mut payloads = vec![Vec::new(); streams.len()];
        loop {
            match session.read_packet() {
                Ok(packet) => {
                    if let Some(slot) = payloads.get_mut(packet.stream_index) {
                        slot.extend_from_slice(&packet.data);
                    }
                }
                Err(MediaError::Eof) => return payloads,
                Err(error) => panic!("read packet: {error}"),
            }
        }
    }

    #[test]
    fn symphonia_pilot_matches_ffmpeg_video_packets() {
        for name in ["h264.mp4", "hevc.mkv", "av1.webm", "vp9.webm", "h264-embedded-srt.mkv"] {
            let path = fixture(name);
            let mut reference = MediaSession::open_inner(&path, false).expect("ffmpeg session opens");
            let reference_streams = reference.streams();
            let reference_payloads = stream_payloads(&mut reference, &reference_streams);

            let mut pilot = MediaSession::open_inner(&path, true).expect("pilot session opens");
            assert!(pilot.symphonia.is_some(), "{name} should use the Symphonia pilot");
            let pilot_streams = pilot.streams();
            let describe = |streams: &[StreamInfo]| Vec::from_iter(streams.iter().map(|stream| (stream.kind, stream.codec_name.clone())));
            assert_eq!(describe(&pilot_streams), describe(&reference_streams), "{name} stream list");
            let pilot_payloads = stream_payloads(&mut pilot, &pilot_streams);
            assert_eq!(pilot_payloads.len(), reference_payloads.len(), "{name} payload count");
            for (index, (got, want)) in pilot_payloads.iter().zip(reference_payloads.iter()).enumerate() {
                assert_eq!(got, want, "{name} stream {index} payload bytes");
            }
        }
    }


    #[test]
    fn symphonia_pilot_matches_ffmpeg_chapters() {
        let path = fixture("chapters.mkv");
        let describe = |session: &MediaSession| {
            session
                .chapters()
                .iter()
                .map(|chapter| {
                    (
                        chapter.title.clone(),
                        (chapter.start_seconds * 1000.0).round() as i64,
                        (chapter.end_seconds * 1000.0).round() as i64,
                    )
                })
                .collect::<Vec<_>>()
        };
        let reference = MediaSession::open_inner(&path, false).expect("ffmpeg session opens");
        let pilot = MediaSession::open_inner(&path, true).expect("pilot session opens");
        assert!(pilot.symphonia.is_some(), "chapters.mkv should use the Symphonia pilot");
        assert_eq!(describe(&pilot), describe(&reference), "chapter list");
        assert_eq!(describe(&pilot).len(), 3, "three chapters");
    }

    #[test]
    fn avi_pilot_matches_ffmpeg_packets() {
        let path = fixture("mpeg4.avi");
        let mut reference = MediaSession::open_inner(&path, false).expect("ffmpeg session opens");
        let reference_streams = reference.streams();
        let mut reference_packets = Vec::new();
        loop {
            match reference.read_packet() {
                Ok(packet) => reference_packets.push((
                    packet.stream_index,
                    packet.pts_seconds,
                    packet.dts_seconds,
                    packet.duration_seconds,
                    packet.keyframe,
                    packet.data.len(),
                )),
                Err(MediaError::Eof) => break,
                Err(error) => panic!("reference read: {error}"),
            }
        }

        let mut pilot = MediaSession::open_inner(&path, true).expect("pilot session opens");
        assert!(pilot.avi.is_some(), "avi should use the OxideAV pilot");
        let pilot_streams = pilot.streams();
        let describe = |streams: &[StreamInfo]| {
            Vec::from_iter(streams.iter().map(|stream| {
                (
                    stream.kind,
                    stream.codec_name.clone(),
                    stream.width,
                    stream.height,
                    stream.sample_rate,
                    stream.channels,
                    stream.channel_mask,
                )
            }))
        };
        assert_eq!(describe(&pilot_streams), describe(&reference_streams), "stream list");
        let pilot_payloads = stream_payloads(&mut pilot, &pilot_streams);
        assert_eq!(pilot_payloads.len(), reference_streams.len(), "payload count");

        let mut reference = MediaSession::open_inner(&path, false).expect("ffmpeg session opens");
        let reference_payloads = stream_payloads(&mut reference, &reference_streams);
        for (index, (got, want)) in pilot_payloads.iter().zip(reference_payloads.iter()).enumerate() {
            assert_eq!(got, want, "stream {index} payload bytes");
        }

        let mut pilot = MediaSession::open_inner(&path, true).expect("pilot session opens");
        let mut pilot_packets = Vec::new();
        loop {
            match pilot.read_packet() {
                Ok(packet) => pilot_packets.push((
                    packet.stream_index,
                    packet.pts_seconds,
                    packet.dts_seconds,
                    packet.duration_seconds,
                    packet.keyframe,
                    packet.data.len(),
                )),
                Err(MediaError::Eof) => break,
                Err(error) => panic!("pilot read: {error}"),
            }
        }
        assert_eq!(pilot_packets.len(), reference_packets.len(), "packet count");
        for (got, want) in pilot_packets.iter().zip(reference_packets.iter()) {
            assert_eq!(got.0, want.0, "packet stream");
            assert_eq!(got.4, want.4, "packet keyframe");
            assert_eq!(got.5, want.5, "packet size");
            for (got_seconds, want_seconds) in [(got.1, want.1), (got.2, want.2), (got.3, want.3)] {
                match (got_seconds, want_seconds) {
                    (Some(got_value), Some(want_value)) => {
                        assert!((got_value - want_value).abs() < 0.001, "packet timing {got_value} vs {want_value}");
                    }
                    (None, None) => {}
                    _ => panic!("packet timing presence {got_seconds:?} vs {want_seconds:?}"),
                }
            }
        }
    }

    #[test]
    fn avi_pilot_seeks_and_reads_packets() {
        let path = fixture("mpeg4.avi");
        let mut pilot = MediaSession::open_inner(&path, true).expect("pilot session opens");
        assert!(pilot.avi.is_some(), "avi should use the OxideAV pilot");
        for target in [0.0, 1.0, 1.7, 0.0, 1.0] {
            pilot.seek_seconds(target).expect("pilot seeks");
            for _ in 0..10 {
                pilot.read_packet().expect("packets flow after seek");
            }
        }
        loop {
            match pilot.read_packet() {
                Ok(_) => {}
                Err(MediaError::Eof) => break,
                Err(error) => panic!("read to eof: {error}"),
            }
        }
        pilot.seek_seconds(0.5).expect("seek from eof");
        let mut count = 0;
        loop {
            match pilot.read_packet() {
                Ok(_) => count += 1,
                Err(MediaError::Eof) => break,
                Err(error) => panic!("read after seek: {error}"),
            }
        }
        assert!(count > 0, "packets flow after seek");
    }

    /// A decoder shows nothing until it has read a keyframe. These files have one each second.
    /// The sound of the last two ends after one second, which must not stop a later seek.
    #[test]
    fn mp4_seeks_start_at_the_keyframe_before_the_target() {
        for name in ["h264.mp4", "short-audio.mp4", "short-audio-fragments.mp4"] {
            for (target, keyframe) in [(0.5, 0.0), (1.1, 1.0), (1.5, 1.0), (2.97, 2.0), (3.5, 2.0)] {
                let mut session = open(name);
                let mut streams = session.streams().into_iter();
                let video = streams.find(|stream| stream.kind == StreamKind::Video).expect("a video stream").index;
                session.seek_seconds(target).expect("seeks");
                let first = loop {
                    let packet = session.read_packet().expect("a video packet follows the seek");
                    if packet.stream_index == video {
                        break packet.pts_seconds.expect("the packet has a time");
                    }
                };
                assert!((first - keyframe).abs() < 0.03, "{name}: a seek to {target} s starts at {first} s");
            }
        }
    }

    #[test]
    fn symphonia_pilot_seeks_mp4_and_reads_packets() {
        let path = fixture("h264.mp4");
        let mut pilot = MediaSession::open_inner(&path, true).expect("pilot session opens");
        assert!(pilot.symphonia.is_some(), "mp4 should use the Symphonia pilot");
        for target in [0.0, 1.5, 2.7, 0.0, 1.5] {
            pilot.seek_seconds(target).expect("pilot seeks");
            for _ in 0..10 {
                pilot.read_packet().expect("packets flow after seek");
            }
        }
        loop {
            match pilot.read_packet() {
                Ok(_) => {}
                Err(MediaError::Eof) => break,
                Err(error) => panic!("read to eof: {error}"),
            }
        }
        pilot.seek_seconds(0.0).expect("seek from eof");
        for _ in 0..10 {
            pilot.read_packet().expect("packets flow after eof seek");
        }
        pilot.seek_seconds(1.0).expect("keyframe seek after eof seek");
        let mut count = 0;
        loop {
            match pilot.read_packet() {
                Ok(_) => count += 1,
                Err(MediaError::Eof) => break,
                Err(error) => panic!("read after seek: {error}"),
            }
        }
        assert!(count > 0, "packets flow after seek");
    }

    #[test]
    fn symphonia_pilot_seeks_webm_to_the_target() {
        let path = fixture("vp9.webm");
        let mut pilot = MediaSession::open_inner(&path, true).expect("pilot session opens");
        assert!(pilot.symphonia.is_some(), "webm should use the Symphonia pilot");
        for _ in 0..50 {
            pilot.read_packet().expect("packets flow before seek");
        }
        pilot.seek_seconds(0.5).expect("pilot seeks");
        let mut first_video_pts = None;
        for _ in 0..20 {
            let packet = pilot.read_packet().expect("packets flow after seek");
            if pilot.streams()[packet.stream_index].kind == StreamKind::Video {
                first_video_pts = packet.pts_seconds;
                break;
            }
        }
        let pts = first_video_pts.expect("video packet after seek");
        assert!(pts <= 0.5, "coarse seek lands at or before the target: {pts}");
        let mut reached = pts >= 0.4;
        for _ in 0..200 {
            if reached {
                break;
            }
            let packet = pilot.read_packet().expect("packets flow after seek");
            if pilot.streams()[packet.stream_index].kind == StreamKind::Video {
                reached = packet.pts_seconds.unwrap_or(0.0) >= 0.4;
            }
        }
        assert!(reached, "playback reaches the seek target after coarse landing");
    }

    #[test]
    fn symphonia_pilot_seeks_to_the_same_audio() {
        let path = fixture("audio-wav.wav");
        let mut reference = MediaSession::open_inner(&path, false).expect("ffmpeg session opens");
        reference.seek_seconds(1.0).expect("reference seeks");
        let reference_payload = packet_payload(&mut reference, 0);

        let mut pilot = MediaSession::open_inner(&path, true).expect("pilot session opens");
        pilot.seek_seconds(1.0).expect("pilot seeks");
        let pilot_payload = packet_payload(&mut pilot, 0);
        assert!(pilot.symphonia.is_some(), "wav should use the Symphonia pilot");
        let probe = &pilot_payload[..64.min(pilot_payload.len())];
        let landed = reference_payload.windows(probe.len()).take(16_384).position(|window| window == probe);
        assert!(landed.is_some(), "pilot seek lands within one packet of the reference landing");
    }
}
