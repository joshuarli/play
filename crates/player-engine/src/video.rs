use crate::sched::{DecodedFrame, Packet, PresentOutcome, VideoDecoder, VideoOutput};
use player_media::video::{AV_PIX_FMT_YUVJ420P, AV_PIX_FMT_YUVJ422P, AV_PIX_FMT_YUVJ444P};
use player_media::{
    HdrColor, HwRequest, KeyPictures, MediaSession, VideoFrame, VideoSession, AVCOL_RANGE_JPEG,
    AVCOL_SPC_BT2020_NCL, AVCOL_SPC_BT470BG, AVCOL_SPC_BT709, AVCOL_SPC_SMPTE170M,
    AVCOL_SPC_UNSPECIFIED, AV_PIX_FMT_NV12, AV_PIX_FMT_NV21, AV_PIX_FMT_RGB24, AV_PIX_FMT_RGBA,
    AV_PIX_FMT_YUV420P, AV_PIX_FMT_YUV422P, AV_PIX_FMT_YUV444P,
    AV_PIX_FMT_YUV420P10LE, AV_PIX_FMT_YUV422P10LE, AV_PIX_FMT_YUV444P10LE, AV_PIX_FMT_P010LE,
    AVCOL_TRC_ARIB_STD_B67,
};
use player_output::{
    ColorSpec, HdrSpec, PixelLayout, Plane, PL_COLOR_LEVELS_FULL,
    PL_COLOR_LEVELS_LIMITED, PL_COLOR_PRIM_BT_2020, PL_COLOR_PRIM_BT_709, PL_COLOR_PRIM_DCI_P3,
    PL_COLOR_PRIM_DISPLAY_P3, PL_COLOR_SYSTEM_BT_2020_NC, PL_COLOR_SYSTEM_BT_601,
    PL_COLOR_SYSTEM_BT_709, PL_COLOR_TRC_HLG, PL_COLOR_TRC_PQ,
};
use std::collections::VecDeque;
use std::cell::{RefCell, RefMut};
use std::rc::Rc;
use std::sync::mpsc;

const NO_TIMESTAMP: i64 = i64::MIN;
const MAX_QUEUED_FRAMES: usize = 64;

#[derive(Debug)]
pub struct PresentedFrame {
    frame: VideoFrame,
    #[cfg(target_os = "macos")]
    surface: Option<player_output::NativeSurface>,
    pub pts: f64,
    pub id: u64,
    pub layout: PixelLayout,
    pub color: ColorSpec,
    pub width: u32,
    pub height: u32,
    pub geometry: player_output::VideoGeometry,
}

impl PresentedFrame {
    pub fn from_frame(frame: VideoFrame, pts: f64, id: u64) -> Result<Self, String> {
        let metadata = frame.geometry();
        #[cfg(target_os = "macos")]
        let native = frame.iosurface();
        #[cfg(target_os = "macos")]
        let surface = native.map(|(raw, _, dimensions)| {
            // SAFETY: the live frame owns the pixel buffer and its IOSurface;
            // dimensions were read from that same buffer.
            unsafe { player_output::NativeSurface::retain(raw, dimensions) }
        });
        #[cfg(target_os = "macos")]
        let frame = if frame.is_hardware() && surface.is_none() { frame.transfer_to_software()? } else { frame };
        #[cfg(not(target_os = "macos"))]
        let frame = if frame.is_hardware() { frame.transfer_to_software()? } else { frame };
        #[cfg(target_os = "macos")]
        let format = native.map(|(_, format, _)| format).unwrap_or_else(|| frame.format());
        #[cfg(not(target_os = "macos"))]
        let format = frame.format();
        let layout = layout_of(format)?;
        let width = frame.width().max(0) as u32;
        let height = frame.height().max(0) as u32;
        let color = color_of(frame.color_space(), frame.color_range(), frame.color_primaries(), (width, height), frame.hdr());
        let geometry = player_output::VideoGeometry {
            pixel_aspect: metadata.pixel_aspect,
            rotation: metadata.rotation,
            chroma_shift: chroma_shift(metadata.chroma_location, frame.color_range() == AVCOL_RANGE_JPEG),
        };
        Ok(Self { frame, #[cfg(target_os = "macos")] surface, pts, id, layout, color, width, height, geometry })
    }

    #[cfg(target_os = "macos")]
    pub fn surface(&self) -> Option<&player_output::NativeSurface> { self.surface.as_ref() }

    pub fn into_software(self) -> Result<Self, String> {
        if self.frame.is_hardware() {
            Self::from_frame(self.frame.transfer_to_software()?, self.pts, self.id)
        } else {
            Ok(self)
        }
    }

    pub fn with_software_planes<T>(&self, render: impl FnOnce(PixelLayout, &[Plane<'_>]) -> Result<T, String>) -> Result<T, String> {
        if self.frame.is_hardware() {
            let software = self.frame.transfer_to_software()?;
            let layout = layout_of(software.format())?;
            let dimensions = plane_dimensions(layout, software.width(), software.height());
            let mut planes = Vec::with_capacity(dimensions.len());
            for (index, (width, height)) in dimensions.into_iter().enumerate() {
                let (data, stride) = software.plane(index).ok_or_else(|| format!("video plane {index} missing"))?;
                planes.push(Plane { data, stride, width, height });
            }
            render(layout, &planes)
        } else {
            render(self.layout, &self.planes()?)
        }
    }

    pub fn planes(&self) -> Result<Vec<Plane<'_>>, String> {
        if self.frame.is_hardware() { return Err("hardware frame needs software transfer".into()); }
        let dimensions = plane_dimensions(self.layout, self.frame.width(), self.frame.height());
        let mut planes = Vec::with_capacity(dimensions.len());
        for (index, (width, height)) in dimensions.iter().enumerate() {
            let (data, stride) = self
                .frame
                .plane(index)
                .ok_or_else(|| format!("video plane {index} missing"))?;
            planes.push(Plane {
                data,
                stride,
                width: *width,
                height: *height,
            });
        }
        Ok(planes)
    }
}

pub(crate) struct SharedVideo {
    session: VideoSession,
    queue: VecDeque<(u64, f64, VideoFrame)>,
    next_id: u64,
    drained: u64,
    decoded: u64,
    evicted: u64,
    keys: KeyPictures,
    /// A packet could not be decoded, and no packet that decoding can start at has come since.
    is_lost: bool,
    /// The time of the packet that decoding started at again. Pictures from before it may need ones that are gone.
    restarted_at: Option<f64>,
}

pub(crate) type SharedHandle = Rc<RefCell<Option<SharedVideo>>>;

pub struct EngineVideo {
    shared: SharedHandle,
}

impl EngineVideo {
    pub fn open(session: &MediaSession, stream: usize, hw: HwRequest) -> Result<(Self, Option<String>), String> {
        let streams = session.streams();
        let info = streams.iter().find(|info| info.index == stream).ok_or_else(|| format!("no video stream {stream}"))?;
        let keys = KeyPictures::of(info);
        let (decoder, fallback) = match VideoSession::open_shared(session, stream, hw) {
            Ok(decoder) => (decoder, None),
            Err(error) if hw != HwRequest::None => {
                (VideoSession::open_shared(session, stream, HwRequest::None)?, Some(error))
            }
            Err(error) => return Err(error),
        };
        Ok((EngineVideo {
            shared: Rc::new(RefCell::new(Some(SharedVideo {
                session: decoder,
                queue: VecDeque::new(),
                next_id: 0,
                drained: 0,
                decoded: 0,
                evicted: 0,
                keys,
                is_lost: false,
                restarted_at: None,
            }))),
        }, fallback))
    }

    pub fn active_hardware(&self) -> Option<HwRequest> {
        self.shared.try_borrow().ok()?.as_ref().map(|shared| shared.session.active_hardware())
    }

    pub fn passive() -> Self {
        EngineVideo {
            shared: Rc::new(RefCell::new(None)),
        }
    }

    pub(crate) fn shared(&self) -> SharedHandle {
        self.shared.clone()
    }

    fn lock(&self) -> Result<RefMut<'_, Option<SharedVideo>>, String> {
        self.shared
            .try_borrow_mut()
            .map_err(|_| "video decoder already borrowed".to_string())
    }
}

fn frame_seconds(frame: &VideoFrame, time_base: (i32, i32), fallback: f64) -> f64 {
    let ticks = frame.best_effort_ticks();
    if ticks == NO_TIMESTAMP {
        return fallback;
    }
    let (num, den) = time_base;
    if den == 0 {
        return fallback;
    }
    ticks as f64 * num as f64 / den as f64
}

fn push_frame(shared: &mut SharedVideo, frame: VideoFrame, pts: f64) {
    let id = shared.next_id;
    shared.next_id += 1;
    shared.decoded += 1;
    shared.queue.push_back((id, pts, frame));
    while shared.queue.len() > MAX_QUEUED_FRAMES {
        let Some((id, _, _)) = shared.queue.pop_front() else {
            break;
        };
        if id >= shared.drained {
            shared.evicted += 1;
        }
    }
}

impl SharedVideo {
    fn undrained(&self) -> u64 {
        self.queue.iter().filter(|(id, _, _)| *id >= self.drained).count() as u64
    }

    fn release(&mut self, id: u64) {
        if let Some(position) = self.queue.iter().position(|(queued, _, _)| *queued == id) {
            self.queue.remove(position);
        }
    }

    fn decode(&mut self, packet: &Packet) -> Result<(), String> {
        // Some decoders take this for a packet without a picture, and no picture starts like this.
        if packet.payload.len() >= 8 && packet.payload[..8] == [0; 8] {
            return Err("invalid data: a picture was overwritten with zeros".to_string());
        }
        let fallback = packet.pts.unwrap_or(0.0);
        let mut attempts = 0;
        let mut sent = send_packet(&mut self.session, packet)?;
        while !sent {
            match self.session.receive()? {
                Some(frame) => {
                    let time_base = self.session.time_base();
                    let pts = frame_seconds(&frame, time_base, fallback);
                    push_frame(self, frame, pts);
                }
                None => return Err("video decoder stalled".to_string()),
            }
            attempts += 1;
            if attempts > MAX_QUEUED_FRAMES {
                return Err("video decoder stalled".to_string());
            }
            sent = send_packet(&mut self.session, packet)?;
        }
        harvest(self, fallback)
    }

    /// Takes the pictures from before a failure out of the decoder, and makes it ready to start again.
    fn give_up_picture(&mut self) {
        let _ = self.session.drain();
        let _ = harvest(self, 0.0);
        let _ = self.session.reset();
        self.is_lost = true;
    }

    fn take(&mut self, id: u64) -> Option<VideoFrame> {
        let position = self.queue.iter().position(|(queued, _, _)| *queued == id)?;
        self.queue.remove(position).map(|(_, _, frame)| frame)
    }
}

fn harvest(shared: &mut SharedVideo, fallback: f64) -> Result<(), String> {
    let time_base = shared.session.time_base();
    while let Some(frame) = shared.session.receive()? {
        let pts = frame_seconds(&frame, time_base, fallback);
        push_frame(shared, frame, pts);
    }
    Ok(())
}

fn collect_new(shared: &SharedVideo) -> Vec<DecodedFrame> {
    shared
        .queue
        .iter()
        .filter(|(id, _, _)| *id >= shared.drained)
        .map(|(id, pts, _)| DecodedFrame { pts: *pts, id: *id })
        .collect()
}

fn send_packet(session: &mut VideoSession, packet: &Packet) -> Result<bool, String> {
    match packet.pts_ticks {
        Some(ticks) => session.send_ticks(&packet.payload, Some(ticks)),
        None => session.send(&packet.payload, packet.pts),
    }
}

impl VideoDecoder for EngineVideo {
    fn send(&mut self, packet: Packet) -> Result<(), String> {
        let mut guard = self.lock()?;
        let Some(shared) = guard.as_mut() else {
            return Err("video packet with no video stream".to_string());
        };
        if shared.is_lost {
            if !shared.keys.has(&packet.payload) {
                return Ok(());
            }
            shared.is_lost = false;
            shared.restarted_at = packet.pts;
        } else if shared.restarted_at.is_some_and(|start| packet.pts.is_some_and(|pts| pts < start)) {
            return Ok(());
        }
        shared.decode(&packet).inspect_err(|_| {
            if !shared.keys.is_unused_by_others(&packet.payload) {
                shared.give_up_picture();
            }
        })
    }

    fn drain(&mut self) -> Result<Vec<DecodedFrame>, String> {
        let mut guard = self.lock()?;
        let Some(shared) = guard.as_mut() else {
            return Ok(Vec::new());
        };
        harvest(shared, 0.0).inspect_err(|_| shared.give_up_picture())?;
        let out = collect_new(shared);
        shared.drained = shared.next_id;
        Ok(out)
    }

    fn finish(&mut self) -> Result<Vec<DecodedFrame>, String> {
        let mut guard = self.lock()?;
        let Some(shared) = guard.as_mut() else {
            return Ok(Vec::new());
        };
        shared.session.drain()?;
        harvest(shared, 0.0)?;
        let out = collect_new(shared);
        shared.drained = shared.next_id;
        Ok(out)
    }

    fn flush(&mut self) {
        if let Ok(mut guard) = self.shared.try_borrow_mut()
            && let Some(shared) = guard.as_mut()
        {
            let _ = shared.session.reset();
            shared.is_lost = false;
            shared.restarted_at = None;
            shared.queue.clear();
            shared.drained = shared.next_id;
        }
    }

    fn release(&mut self, id: u64) {
        if let Ok(mut guard) = self.shared.try_borrow_mut()
            && let Some(shared) = guard.as_mut()
        {
            shared.release(id);
        }
    }

    fn decoded(&self) -> u64 {
        self.shared
            .try_borrow()
            .ok()
            .and_then(|guard| guard.as_ref().map(|shared| shared.decoded))
            .unwrap_or(0)
    }

    fn evicted(&self) -> u64 {
        self.shared
            .try_borrow()
            .ok()
            .and_then(|guard| guard.as_ref().map(|shared| shared.evicted))
            .unwrap_or(0)
    }

    fn undrained(&self) -> u64 {
        self.shared
            .try_borrow()
            .ok()
            .and_then(|guard| guard.as_ref().map(SharedVideo::undrained))
            .unwrap_or(0)
    }
}

pub struct EngineVideoOutput {
    shared: SharedHandle,
    discard: bool,
    sink: mpsc::SyncSender<PresentedFrame>,
}

impl EngineVideoOutput {
    pub(crate) fn open(shared: SharedHandle, sink: mpsc::SyncSender<PresentedFrame>) -> Self {
        EngineVideoOutput {
            shared,
            discard: false,
            sink,
        }
    }

    pub(crate) fn passive(shared: SharedHandle, sink: mpsc::SyncSender<PresentedFrame>) -> Self {
        EngineVideoOutput {
            shared,
            discard: false,
            sink,
        }
    }

    pub(crate) fn null(shared: SharedHandle, sink: mpsc::SyncSender<PresentedFrame>) -> Self {
        EngineVideoOutput {
            shared,
            discard: true,
            sink,
        }
    }

    fn take_frame(&self, id: u64) -> Option<VideoFrame> {
        let mut guard = self.shared.try_borrow_mut().ok()?;
        let shared = guard.as_mut()?;
        shared.take(id)
    }
}

fn layout_of(format: i32) -> Result<PixelLayout, String> {
    match format {
        AV_PIX_FMT_YUV420P10LE => Ok(PixelLayout::Yuv420p10),
        AV_PIX_FMT_YUV422P10LE => Ok(PixelLayout::Yuv422p10),
        AV_PIX_FMT_YUV444P10LE => Ok(PixelLayout::Yuv444p10),
        AV_PIX_FMT_YUV420P | AV_PIX_FMT_YUVJ420P => Ok(PixelLayout::Yuv420),
        AV_PIX_FMT_YUV422P | AV_PIX_FMT_YUVJ422P => Ok(PixelLayout::Yuv422),
        AV_PIX_FMT_YUV444P | AV_PIX_FMT_YUVJ444P => Ok(PixelLayout::Yuv444),
        AV_PIX_FMT_NV12 => Ok(PixelLayout::Nv12),
        AV_PIX_FMT_P010LE => Ok(PixelLayout::P010),
        AV_PIX_FMT_NV21 => Ok(PixelLayout::Nv21),
        AV_PIX_FMT_RGB24 => Ok(PixelLayout::Rgb24),
        AV_PIX_FMT_RGBA => Ok(PixelLayout::Rgba8),
        _ => Err(format!("unsupported pixel format {format}")),
    }
}

fn plane_dimensions(layout: PixelLayout, width: i32, height: i32) -> Vec<(i32, i32)> {
    let half_width = (width + 1) / 2;
    let half_height = (height + 1) / 2;
    match layout {
        PixelLayout::Yuv420 | PixelLayout::Yuv420p10 => vec![(width, height), (half_width, half_height), (half_width, half_height)],
        PixelLayout::Yuv422 | PixelLayout::Yuv422p10 => vec![(width, height), (half_width, height), (half_width, height)],
        PixelLayout::Yuv444 | PixelLayout::Yuv444p10 => vec![(width, height), (width, height), (width, height)],
        PixelLayout::Nv12 | PixelLayout::Nv21 | PixelLayout::P010 => vec![(width, height), (half_width, half_height)],
        PixelLayout::Rgb24 | PixelLayout::Rgba8 => vec![(width, height)],
    }
}

/// A picture that doesn't say its colours has those of high definition from 1280 across or 577 down.
fn color_of(space: i32, range: i32, primaries: i32, (width, height): (u32, u32), hdr: Option<HdrColor>) -> ColorSpec {
    let system = if space == AVCOL_SPC_BT709 {
        PL_COLOR_SYSTEM_BT_709
    } else if space == AVCOL_SPC_BT470BG || space == AVCOL_SPC_SMPTE170M {
        PL_COLOR_SYSTEM_BT_601
    } else if space == AVCOL_SPC_BT2020_NCL || (space == AVCOL_SPC_UNSPECIFIED && hdr.is_some()) {
        PL_COLOR_SYSTEM_BT_2020_NC
    } else if space != AVCOL_SPC_UNSPECIFIED || width >= 1280 || height > 576 {
        PL_COLOR_SYSTEM_BT_709
    } else {
        PL_COLOR_SYSTEM_BT_601
    };
    let levels = if range == AVCOL_RANGE_JPEG {
        PL_COLOR_LEVELS_FULL
    } else {
        PL_COLOR_LEVELS_LIMITED
    };
    // Only these differ enough from BT.709 to see. Films with high dynamic range have those of BT.2020 if they don't say
    // others.
    let primaries = match primaries {
        9 => PL_COLOR_PRIM_BT_2020,
        11 => PL_COLOR_PRIM_DCI_P3,
        12 => PL_COLOR_PRIM_DISPLAY_P3,
        1 => PL_COLOR_PRIM_BT_709,
        _ if hdr.is_some() => PL_COLOR_PRIM_BT_2020,
        _ => PL_COLOR_PRIM_BT_709,
    };
    ColorSpec { system, levels, primaries, hdr: hdr.map(hdr_of) }
}

/// Where the samples of colour lie, as `player_output::VideoGeometry` has it. If the film doesn't say it, they are at the
/// left, as in MPEG-2, or in the middle for full range, as in JPEG.
fn chroma_shift(location: i32, is_full_range: bool) -> [f32; 2] {
    match location {
        1 => [-0.5, 0.0],
        2 => [0.0, 0.0],
        3 => [-0.5, -0.5],
        4 => [0.0, -0.5],
        5 => [-0.5, 0.5],
        6 => [0.0, 0.5],
        _ if is_full_range => [0.0, 0.0],
        _ => [-0.5, 0.0],
    }
}

fn hdr_of(HdrColor { transfer, light, .. }: HdrColor) -> HdrSpec {
    HdrSpec {
        transfer: if transfer == AVCOL_TRC_ARIB_STD_B67 { PL_COLOR_TRC_HLG } else { PL_COLOR_TRC_PQ },
        display_primaries: light.primaries,
        min_luminance: light.min_luminance,
        max_luminance: light.max_luminance,
        max_content: light.max_content,
        max_average: light.max_average,
    }
}

impl VideoOutput for EngineVideoOutput {
    fn present(&mut self, pts: f64, id: u64) -> Result<PresentOutcome, String> {
        let frame = match self.take_frame(id) {
            Some(frame) => frame,
            None => return Ok(PresentOutcome::Missing),
        };
        if self.discard {
            drop(frame);
            return Ok(PresentOutcome::Discarded);
        }
        let presented = PresentedFrame::from_frame(frame, pts, id)?;
        let sent = self.sink.send(presented).is_ok();
        Ok(if sent {
            PresentOutcome::Delivered
        } else {
            PresentOutcome::Discarded
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use player_media::{MediaSession, StreamKind, VideoLight, AVCOL_TRC_SMPTE2084};

    fn first_frame() -> PresentedFrame {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .expect("workspace root");
        let path = root.join(".work/fixtures/h264.mp4");
        assert!(path.is_file(), "run tests/fixtures/gen.sh first");
        let path = path.to_string_lossy().into_owned();
        let session = MediaSession::open(&path).expect("fixture opens");
        let stream = session
            .streams()
            .into_iter()
            .find(|stream| stream.kind == StreamKind::Video)
            .expect("video stream");
        let mut decoder =
            VideoSession::open(&path, stream.index, HwRequest::None).expect("decoder opens");
        loop {
            match decoder.pump().expect("the fixture decodes") {
                player_media::PumpResult::Frame(frame) => {
                    assert_eq!(frame.format(), AV_PIX_FMT_YUV420P);
                    return PresentedFrame {
                        geometry: player_output::VideoGeometry::default(),
                        layout: layout_of(frame.format()).expect("layout"),
                        color: color_of(frame.color_space(), frame.color_range(), frame.color_primaries(), (frame.width().max(0) as u32, frame.height().max(0) as u32), frame.hdr()),
                        width: frame.width() as u32,
                        height: frame.height() as u32,
                        frame,
                        #[cfg(target_os = "macos")]
                        surface: None,
                        pts: 0.0,
                        id: 0,
                    };
                }
                player_media::PumpResult::NeedMore => {}
                player_media::PumpResult::Ended => panic!("the fixture decoded no frame"),
            }
        }
    }

    #[cfg(target_os = "macos")]
    fn native_surface_matches_transfer(path: &str, expected_layout: PixelLayout) {
        use player_media::PumpResult;
        use player_output::{FrameSpec, Gpu, RenderTarget, render_frame, render_surface_to_target};

        fn next(decoder: &mut VideoSession, id: u64) -> PresentedFrame {
            loop {
                match decoder.pump().expect("decode") {
                    PumpResult::Frame(frame) => return PresentedFrame::from_frame(frame, 0.0, id).unwrap(),
                    PumpResult::NeedMore => (),
                    PumpResult::Ended => panic!("fixture has too few frames"),
                }
            }
        }
        let media = MediaSession::open(path).expect("fixture opens");
        let stream = media.streams().into_iter().find(|s| s.kind == StreamKind::Video).unwrap();
        drop(media);
        let gpu = Gpu::metal().expect("Metal device");
        let renderer = gpu.create_renderer().unwrap();
        let mut decoder = VideoSession::open(path, stream.index, HwRequest::VideoToolbox).expect("VideoToolbox decoder");
        let mut expected = Vec::new();
        let mut retained_frame = None;
        for id in 0..12 {
            let frame = next(&mut decoder, id);
            assert_eq!(frame.layout, expected_layout);
            assert!(frame.surface().is_some(), "hardware IOSurface required");
            let size = (frame.width as i32, frame.height as i32);
            let image = frame.with_software_planes(|layout, planes| {
                render_frame(&gpu, &renderer, FrameSpec::new(layout, frame.color).with_geometry(frame.geometry),
                    planes, size, None)
            }).expect("software reference");
            expected.push(image);
            if id == 0 { retained_frame = Some(frame); }
        }
        drop(decoder);
        let frame = retained_frame.take().unwrap();
        let size = (frame.width as i32, frame.height as i32);
        let image = player_output::render_surface_frame(&gpu, &renderer, frame.surface().unwrap(),
            FrameSpec::new(frame.layout, frame.color).with_geometry(frame.geometry), size, size)
            .unwrap().expect("direct import");
        let worst = image.iter().zip(&expected[0]).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(worst <= 2, "frame after decoder shutdown differs by {worst}");
        if expected_layout == PixelLayout::Nv12 {
            let vulkan = Gpu::vulkan().expect("Vulkan device");
            let vk_renderer = vulkan.create_renderer().unwrap();
            assert!(player_output::render_surface_frame(&vulkan, &vk_renderer, frame.surface().unwrap(),
                FrameSpec::new(frame.layout, frame.color).with_geometry(frame.geometry), size, size)
                .unwrap().is_none());
            let fallback = frame.with_software_planes(|layout, planes| {
                render_frame(&vulkan, &vk_renderer, FrameSpec::new(layout, frame.color).with_geometry(frame.geometry),
                    planes, size, None)
            }).expect("Vulkan software fallback");
            assert_eq!(fallback.len(), expected[0].len());
            let worst = fallback.iter().zip(&expected[0]).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
            assert!(worst <= 4, "Vulkan fallback differs by {worst}");
        }
        let fallback_format = gpu.find_rgba8(1 << 3).unwrap();
        let fallback_target = gpu.create_render_target(size.0, size.1, fallback_format).unwrap();
        let fallback_render_target = RenderTarget { tex: fallback_target, width: size.0, height: size.1, flipped: false };
        assert!(!render_surface_to_target(&gpu, &renderer, frame.surface().unwrap(),
            FrameSpec::new(PixelLayout::Rgba8, frame.color).with_geometry(frame.geometry), size,
            fallback_render_target, None).unwrap(), "unsupported native layout requests fallback");
        frame.with_software_planes(|layout, planes| {
            player_output::render_to_target(&gpu, &renderer,
                FrameSpec::new(layout, frame.color).with_geometry(frame.geometry),
                planes, fallback_render_target, None)
        }).expect("fallback renders the same target");
        let fallback_pixels = gpu.download(fallback_target, size.0, size.1).unwrap();
        let worst = fallback_pixels.iter().zip(&expected[0]).map(|(a,b)| a.abs_diff(*b)).max().unwrap();
        assert!(worst <= 2, "same-target fallback differs by {worst}");
        gpu.destroy_tex(fallback_target);
        let copied = frame.into_software().expect("explicit copy mode");
        assert!(copied.surface().is_none());
        assert!(!copied.planes().unwrap().is_empty());
        drop(copied);
        let mut decoder = VideoSession::open(path, stream.index, HwRequest::VideoToolbox).unwrap();
        let format = gpu.find_rgba8(1 << 3).unwrap();
        let mut targets = Vec::new();
        for index in 0..24 {
            if index == 12 { decoder.seek_seconds(0.0).expect("seek"); }
            let frame = next(&mut decoder, index);
            assert_eq!(frame.layout, expected_layout);
            let size = (frame.width as i32, frame.height as i32);
            let target = gpu.create_render_target(size.0, size.1, format).unwrap();
            let spec = FrameSpec::new(frame.layout, frame.color).with_geometry(frame.geometry);
            let render_target = RenderTarget { tex: target, width: size.0, height: size.1, flipped: false };
            assert!(render_surface_to_target(&gpu, &renderer, frame.surface().expect("native surface"),
                spec, size, render_target, None).unwrap(),
                "direct import required");
            targets.push((target, size, index as usize % 12));
            drop(frame);
        }
        drop(decoder);
        for (target, (width, height), index) in targets {
            let actual = gpu.download(target, width, height).expect("native readback");
            let reference = &expected[index];
            assert_eq!(actual.len(), reference.len());
            let worst = actual.iter().zip(reference).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
            assert!(worst <= 2, "frame {index} worst channel difference {worst}");
            gpu.destroy_tex(target);
        }
        let mut decoder = VideoSession::open(path, stream.index, HwRequest::VideoToolbox).unwrap();
        let frame = next(&mut decoder, 0);
        let size = (frame.width as i32, frame.height as i32);
        let target = gpu.create_render_target(size.0, size.1, format).unwrap();
        let spec = FrameSpec::new(frame.layout, frame.color).with_geometry(frame.geometry);
        let render_target = RenderTarget { tex: target, width: size.0, height: size.1, flipped: false };
        assert!(render_surface_to_target(&gpu, &renderer, frame.surface().unwrap(), spec, size,
            render_target, None).unwrap());
        drop(frame);
        drop(decoder);
        gpu.destroy_tex(target);
        drop(renderer);
        drop(gpu);
    }

    #[test]
    fn the_light_of_an_hdr_film_reaches_the_renderer() {
        let light = VideoLight { min_luminance: 0.005, max_luminance: 1000.0, max_content: 900.0, max_average: 400.0, primaries: [[0.3; 2]; 4] };
        let spec = |primaries, transfer| color_of(AVCOL_SPC_UNSPECIFIED, 0, primaries, (640, 360), Some(HdrColor { primaries, transfer, light }));
        let pq = spec(9, AVCOL_TRC_SMPTE2084);
        assert_eq!((pq.system, pq.primaries), (PL_COLOR_SYSTEM_BT_2020_NC, PL_COLOR_PRIM_BT_2020));
        assert_eq!(pq.hdr, Some(HdrSpec {
            transfer: PL_COLOR_TRC_PQ,
            display_primaries: [[0.3; 2]; 4],
            min_luminance: 0.005,
            max_luminance: 1000.0,
            max_content: 900.0,
            max_average: 400.0,
        }));
        for (stated, wanted) in [(1, PL_COLOR_PRIM_BT_709), (2, PL_COLOR_PRIM_BT_2020), (11, PL_COLOR_PRIM_DCI_P3), (12, PL_COLOR_PRIM_DISPLAY_P3)] {
            let color = spec(stated, AVCOL_TRC_ARIB_STD_B67);
            assert_eq!((color.primaries, color.hdr.unwrap().transfer), (wanted, PL_COLOR_TRC_HLG), "{stated}");
        }
    }

    #[test]
    fn films_without_hdr_keep_the_wide_colours_that_they_state() {
        for (stated, wanted) in [
            (1, PL_COLOR_PRIM_BT_709), (2, PL_COLOR_PRIM_BT_709), (5, PL_COLOR_PRIM_BT_709), (6, PL_COLOR_PRIM_BT_709),
            (9, PL_COLOR_PRIM_BT_2020), (11, PL_COLOR_PRIM_DCI_P3), (12, PL_COLOR_PRIM_DISPLAY_P3),
        ] {
            let color = color_of(AVCOL_SPC_BT709, 0, stated, (1920, 1080), None);
            assert_eq!((color.primaries, color.hdr), (wanted, None), "{stated}");
        }
    }

    #[test]
    fn the_place_of_the_colour_reaches_the_renderer() {
        let fixtures = concat!(env!("CARGO_MANIFEST_DIR"), "/../player-media/tests/fixtures");
        for (name, shift) in [
            ("chroma-h264.mp4", [-0.5, -0.5]),
            // Neither of these says it, and the second one has full range.
            ("av1.mp4", [-0.5, 0.0]),
            ("jpeg.mov", [0.0, 0.0]),
        ] {
            let mut decoder = VideoSession::open(format!("{fixtures}/{name}"), 0, HwRequest::None).unwrap();
            let frame = decoder.drain_all().unwrap().into_iter().next().unwrap();
            assert_eq!(PresentedFrame::from_frame(frame, 0.0, 0).unwrap().geometry.chroma_shift, shift, "{name}");
        }
        assert_eq!((1..=6).map(|location| chroma_shift(location, true)).collect::<Vec<_>>(),
            [[-0.5, 0.0], [0.0, 0.0], [-0.5, -0.5], [0.0, -0.5], [-0.5, 0.5], [0.0, 0.5]]);
    }

    #[test]
    fn unstated_colors_go_by_the_size_of_the_picture() {
        let system = |size| color_of(AVCOL_SPC_UNSPECIFIED, 0, 2, size, None).system;
        // A wide film can have fewer lines than television had.
        for size in [(1280, 720), (1280, 534), (1920, 1080), (720, 577)] {
            assert_eq!(system(size), PL_COLOR_SYSTEM_BT_709, "{size:?}");
        }
        for size in [(720, 576), (720, 480), (1024, 576)] {
            assert_eq!(system(size), PL_COLOR_SYSTEM_BT_601, "{size:?}");
        }
        assert_eq!(color_of(AVCOL_SPC_SMPTE170M, 0, 2, (1920, 1080), None).system, PL_COLOR_SYSTEM_BT_601);
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires real VideoToolbox and Metal"]
    fn videotoolbox_nv12_import_matches_transfer_through_seek_and_shutdown() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.work/fixtures/h264.mp4");
        native_surface_matches_transfer(path.to_str().unwrap(), PixelLayout::Nv12);
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires real VideoToolbox, Metal and a HEVC Main10 fixture"]
    fn videotoolbox_p010_import_matches_transfer_through_seek_and_shutdown() {
        let path = std::env::var("PLAYER_TEST_MAIN10").expect("PLAYER_TEST_MAIN10 must name a HEVC Main10 fixture with at least 12 frames");
        native_surface_matches_transfer(&path, PixelLayout::P010);
    }

    #[test]
    fn presentation_keeps_coded_planes_and_display_geometry() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../player-media/tests/fixtures/geometry-rotated.mp4");
        let path = path.to_str().unwrap();
        let session = MediaSession::open(path).unwrap();
        let stream = session.streams().into_iter().find(|s| s.kind == StreamKind::Video).unwrap();
        let mut decoder = VideoSession::open(path, stream.index, HwRequest::None).unwrap();
        loop {
            match decoder.pump().unwrap() {
                player_media::PumpResult::Frame(frame) => {
                    let presented = PresentedFrame::from_frame(frame, 0.0, 0).unwrap();
                    assert_eq!((presented.width, presented.height), (64, 32));
                    assert_eq!(presented.geometry.display_size(presented.width, presented.height), (32, 128));
                    assert_eq!(presented.geometry.rotation, 270);
                    assert_eq!((presented.planes().unwrap()[0].width, presented.planes().unwrap()[0].height), (64, 32));
                    break;
                }
                player_media::PumpResult::NeedMore => (),
                player_media::PumpResult::Ended => panic!("no decoded frame"),
            }
        }
    }

    #[test]
    fn ten_bit_layouts_keep_chroma_dimensions() {
        for (format, layout, chroma) in [
            (AV_PIX_FMT_YUV420P10LE, PixelLayout::Yuv420p10, (3, 2)),
            (AV_PIX_FMT_YUV422P10LE, PixelLayout::Yuv422p10, (3, 3)),
            (AV_PIX_FMT_YUV444P10LE, PixelLayout::Yuv444p10, (5, 3)),
        ] {
            assert_eq!(layout_of(format).unwrap(), layout);
            assert_eq!(plane_dimensions(layout, 5, 3), vec![(5, 3), chroma, chroma]);
        }
    }

    #[test]
    fn yuv420p_planes_carry_the_expected_dimensions_and_rows() {
        let presented = first_frame();
        let planes = presented.planes().expect("planes derive");
        assert_eq!((presented.width, presented.height), (320, 240));
        assert_eq!(presented.layout, PixelLayout::Yuv420);
        let dimensions: Vec<_> = planes
            .iter()
            .map(|plane| (plane.width, plane.height))
            .collect();
        assert_eq!(dimensions, vec![(320, 240), (160, 120), (160, 120)]);
        for plane in &planes {
            assert!(
                plane.stride >= plane.width as usize,
                "a stride holds its row: {} < {}",
                plane.stride,
                plane.width
            );
            assert_eq!(
                plane.data.len(),
                plane.stride * plane.height as usize,
                "a plane covers its stride times its height"
            );
        }
        assert!(planes[0].data.iter().any(|byte| *byte != 0), "luma has picture");
    }
}
