use std::ffi::{c_int, c_void, CStr, CString};
use std::marker::PhantomData;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr;
use std::slice;

use player_core::input::classify_input;
use player_core::local_file::{LocalFile, SeekWhence};

use crate::error::MediaError;
use crate::sys::*;

const AVIO_BUFFER_BYTES: usize = 32 * 1024;
const AV_NOPTS_VALUE: i64 = i64::MIN;
const PLAYBACK_DEMUXERS: &CStr = c"mov,matroska,avi,mp3,flac,wav,ogg";

struct ReaderState {
    file: LocalFile,
}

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
    pub sample_rate: i32,
    pub channels: i32,
    pub time_base: (i32, i32),
    pub duration_seconds: Option<f64>,
    pub extradata: Vec<u8>,
    pub channel_mask: u64,
    pub sample_aspect_ratio: (i32, i32),
    pub framerate: (i32, i32),
    pub field_order: i32,
    pub color_range: i32,
    pub color_primaries: i32,
    pub color_trc: i32,
    pub color_space: i32,
    pub chroma_location: i32,
    pub video_delay: i32,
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
            sample_rate: 0,
            channels: 0,
            time_base: (0, 0),
            duration_seconds: None,
            extradata: Vec::new(),
            channel_mask: 0,
            sample_aspect_ratio: (0, 0),
            framerate: (0, 0),
            field_order: 0,
            color_range: 0,
            color_primaries: 0,
            color_trc: 0,
            color_space: 0,
            chroma_location: 0,
            video_delay: 0,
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
    pub time_base: (i32, i32),
    pub keyframe: bool,
    pub data: Vec<u8>,
}

pub struct MediaSession {
    context: *mut AvFormatContext,
    io_context: *mut AvIoContext,
    reader: *mut ReaderState,
    time_bases: Vec<(i32, i32)>,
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

impl MediaSession {
    pub fn open(path: &str) -> Result<Self, MediaError> {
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
        let local = match classify_input(path, false) {
            Ok(player_core::input::InputPath::Local(resolved)) => resolved,
            Err(error) => return Err(MediaError::Rejected(error.to_string())),
        };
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
        let url = CString::new(path).ok();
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
            _no_send: PhantomData,
        })
    }

    /// Frees a custom IO context and its current buffer. The buffer pointer
    /// is always read back from the live context because probing may have
    /// reallocated it; freeing the original allocation instead would corrupt
    /// the heap.
    fn free_io(io_context: *mut AvIoContext) {
        // SAFETY: the buffer pointer is read from the live IO context.
        unsafe { av_free((*io_context).buffer as *mut c_void) };
        // SAFETY: the IO context outlived the buffer free above.
        unsafe { av_free(io_context as *mut c_void) };
    }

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
                sample_rate: params.sample_rate,
                sample_aspect_ratio: (params.sample_aspect_ratio.num, params.sample_aspect_ratio.den),
                framerate: (params.framerate.num, params.framerate.den),
                field_order: params.field_order,
                color_range: params.color_range,
                color_primaries: params.color_primaries,
                color_trc: params.color_trc,
                color_space: params.color_space,
                chroma_location: params.chroma_location,
                video_delay: params.video_delay,
                // SAFETY: ch_layout is plain data set by the probe.
                channels,
                channel_mask,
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

    pub fn metadata(&self) -> Vec<(String, String)> {
        // SAFETY: the format dictionary is valid for the open session.
        unsafe { dict_entries((*self.context).metadata) }
    }

    pub fn stream_metadata(&self, index: usize) -> Vec<(String, String)> {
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

    pub fn duration_seconds(&self) -> Option<f64> {
        // SAFETY: duration is plain data set by the probe.
        let duration = unsafe { (*self.context).duration };
        if duration < 0 {
            None
        } else {
            Some(duration as f64 / 1_000_000.0)
        }
    }

    /// Frame rate of the first video stream that is not cover art. Uses the
    /// probe's average rate, falling back to the raw rate when the average is
    /// unset. None when no video stream exists or neither rate is known.
    pub fn video_frame_rate(&self) -> Option<f64> {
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

    pub fn chapters(&self) -> Vec<ChapterInfo> {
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

    pub fn attachments(&self) -> Result<Vec<Attachment>, MediaError> {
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
            });
        }
        Ok(out)
    }

    pub fn read_packet(&mut self) -> Result<Packet, MediaError> {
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
                time_base,
                keyframe: flags & 0x0001 != 0,
                data: Vec::new(),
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
                time_base,
                keyframe: flags & 0x0001 != 0,
                data,
            }
        };
        // SAFETY: packet is live and owned here.
        unsafe { av_packet_free(&mut packet) };
        Ok(result)
    }

    pub fn seek_seconds(&mut self, seconds: f64) -> Result<(), MediaError> {
        if !seconds.is_finite() || seconds < 0.0 {
            return Err(MediaError::Seek("invalid seek target".to_owned()));
        }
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

    pub fn video_geometry(&self, stream_index: usize) -> crate::VideoGeometry {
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

}

impl Drop for MediaSession {
    fn drop(&mut self) {
        Self::close(self.context, self.io_context, self.reader);
    }
}

/// Reads one dictionary value. The caller guarantees `dict` is valid; a null
/// dictionary reads as absent.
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
            assert!(matches!(result, Err(MediaError::Format(_))), "{name} opened");
        }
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
        let mut truncated = open("truncated.mp4");
        loop {
            match truncated.read_packet() {
                Ok(_) => {}
                Err(MediaError::Eof) | Err(MediaError::Format(_)) => break,
                Err(error) => panic!("truncated ends cleanly, got {error}"),
            }
        }
        match MediaSession::open(&fixture("corrupt.mkv")) {
            Ok(mut session) => loop {
                match session.read_packet() {
                    Ok(_) => {}
                    Err(MediaError::Eof) | Err(MediaError::Format(_)) => break,
                    Err(error) => panic!("corrupt ends cleanly, got {error}"),
                }
            },
            Err(MediaError::Format(_)) => {}
            Err(error) => panic!("corrupt opens or fails cleanly, got {error}"),
        }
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
}
