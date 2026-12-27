use crate::hdr::{HdrColor, StreamHdr};
use crate::session::{MediaSession, StreamKind, StreamInfo};
use crate::sys::*;
use std::ffi::{c_int, c_void};
#[cfg(any(feature = "test-oracle", target_os = "linux", test))]
use std::ffi::CString;
use std::path::Path;
use std::ptr;

/// The planes are green, blue and red.
pub(crate) const AVCOL_SPC_RGB: c_int = 0;
pub const AVCOL_SPC_UNSPECIFIED: c_int = 2;
pub const AVCOL_SPC_BT709: c_int = 1;
pub const AVCOL_SPC_BT470BG: c_int = 5;
pub const AVCOL_SPC_SMPTE170M: c_int = 6;
pub const AVCOL_SPC_BT2020_NCL: c_int = 9;
pub const AVCOL_RANGE_UNSPECIFIED: c_int = 0;
pub const AVCOL_RANGE_MPEG: c_int = 1;
pub const AVCOL_RANGE_JPEG: c_int = 2;

pub use crate::sys::{
    AV_PIX_FMT_YUVJ420P, AV_PIX_FMT_YUVJ422P, AV_PIX_FMT_YUVJ444P,
    AV_PIX_FMT_GRAY8, AV_PIX_FMT_NV12, AV_PIX_FMT_NV21, AV_PIX_FMT_RGB24, AV_PIX_FMT_RGBA,
    AV_PIX_FMT_YUV420P, AV_PIX_FMT_YUV422P, AV_PIX_FMT_YUV444P,
    AV_PIX_FMT_YUV420P10LE, AV_PIX_FMT_YUV422P10LE, AV_PIX_FMT_YUV444P10LE, AV_PIX_FMT_P010LE,
};

#[cfg(any(feature = "test-oracle", target_os = "linux"))]
const AV_CODEC_ID_MPEG4: c_int = 12;
#[cfg(any(feature = "test-oracle", target_os = "linux"))]
const AV_CODEC_ID_H264: c_int = 27;
#[cfg(any(feature = "test-oracle", target_os = "linux"))]
const AV_CODEC_ID_HEVC: c_int = 172;
#[cfg(any(feature = "test-oracle", target_os = "linux"))]
const AV_CODEC_ID_VP9: c_int = 166;
#[cfg(any(feature = "test-oracle", target_os = "linux"))]
const AV_CODEC_ID_AV1: c_int = 222;
#[cfg(any(feature = "test-oracle", target_os = "linux"))]
const AV_CODEC_ID_MJPEG: c_int = 7;
#[cfg(any(feature = "test-oracle", target_os = "linux"))]
const AV_CODEC_ID_PNG: c_int = 61;

const AV_NOPTS_VALUE: i64 = i64::MIN;

/// Added to the time of a picture that is decoded for others, but not shown. VideoToolbox works with seconds, so this is
/// far enough from all other times to be known after that.
pub(crate) const HIDDEN_TICKS: i64 = i64::MIN / 2;

fn is_hidden(ticks: i64) -> bool {
    ticks != AV_NOPTS_VALUE && ticks < HIDDEN_TICKS / 2
}

/// Sorts times as the pictures come. Of those at the start of a part of a film, the hidden ones come first.
fn picture_order(ticks: i64) -> (i64, bool) {
    if is_hidden(ticks) { (ticks - HIDDEN_TICKS, false) } else { (ticks, true) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HwRequest {
    None,
    VideoToolbox,
    VaApi,
}

impl HwRequest {
    #[cfg(any(feature = "test-oracle", target_os = "linux"))]
    fn device_type(self) -> c_int {
        match self {
            HwRequest::None => AV_HWDEVICE_TYPE_NONE,
            HwRequest::VideoToolbox => AV_HWDEVICE_TYPE_VIDEOTOOLBOX,
            HwRequest::VaApi => AV_HWDEVICE_TYPE_VAAPI,
        }
    }

    #[cfg(any(feature = "test-oracle", target_os = "linux"))]
    fn pixel_format(self) -> c_int {
        match self {
            HwRequest::None => AV_PIX_FMT_NONE,
            HwRequest::VideoToolbox => AV_PIX_FMT_VIDEOTOOLBOX,
            HwRequest::VaApi => AV_PIX_FMT_VAAPI,
        }
    }

    #[cfg(any(feature = "test-oracle", target_os = "linux"))]
    fn type_name(self) -> &'static str {
        match self {
            HwRequest::None => "none",
            HwRequest::VideoToolbox => "videotoolbox",
            HwRequest::VaApi => "vaapi",
        }
    }
}

#[cfg(any(feature = "test-oracle", target_os = "linux"))]
unsafe extern "C" fn pick_format(ctx: *mut AvCodecContext, formats: *const c_int) -> c_int {
    if ctx.is_null() || formats.is_null() {
        return AV_PIX_FMT_NONE;
    }
    // SAFETY: opaque holds the boxed wanted format for the session lifetime;
    // formats is a NONE-terminated list.
    let wanted = unsafe {
        let slot = (*ctx).opaque as *const c_int;
        if slot.is_null() {
            AV_PIX_FMT_NONE
        } else {
            *slot
        }
    };
    let mut index = 0;
    let mut first = AV_PIX_FMT_NONE;
    loop {
        // SAFETY: formats is NONE-terminated by contract.
        let format = unsafe { *formats.add(index) };
        if format == AV_PIX_FMT_NONE {
            break;
        }
        if first == AV_PIX_FMT_NONE {
            first = format;
        }
        if format == wanted {
            return format;
        }
        index += 1;
    }
    first
}

const FRAME_THREADS_MAX: usize = 8;

fn thread_count() -> i64 {
    // PLAYER_MEDIA_THREADS is a measurement knob for serial-vs-threaded
    // profiling, not a supported playback setting.
    if let Some(threads) = std::env::var("PLAYER_MEDIA_THREADS")
        .ok()
        .and_then(|value| value.parse::<i64>().ok())
    {
        return threads.clamp(1, FRAME_THREADS_MAX as i64);
    }
    let parallelism = std::thread::available_parallelism()
        .map(|count| count.get())
        .unwrap_or(1);
    (parallelism + 1).clamp(1, FRAME_THREADS_MAX) as i64
}

#[cfg(any(feature = "test-oracle", target_os = "linux"))]
fn option_string(text: &str) -> Result<CString, String> {
    CString::new(text).map_err(|_| format!("codec option {text:?} contains a NUL byte"))
}

#[cfg(any(feature = "test-oracle", target_os = "linux"))]
fn set_option(context: *mut AvCodecContext, name: &str, value: i64) -> Result<(), String> {
    let name = option_string(name)?;
    // SAFETY: the context is live and the name is valid.
    let status = unsafe { av_opt_set_int(context as *mut c_void, name.as_ptr(), value, 0) };
    if status < 0 {
        return Err(format!("av_opt_set_int({name:?}) failed: {status}"));
    }
    Ok(())
}

#[cfg(any(feature = "test-oracle", target_os = "linux"))]
fn set_option_text(context: *mut AvCodecContext, name: &str, value: &str) -> Result<(), String> {
    let name = option_string(name)?;
    let value = option_string(value)?;
    // SAFETY: the context is live and both strings are valid.
    let status = unsafe {
        av_opt_set(
            context as *mut c_void,
            name.as_ptr(),
            value.as_ptr(),
            0,
        )
    };
    if status < 0 {
        return Err(format!("av_opt_set({name:?}) failed: {status}"));
    }
    Ok(())
}

#[cfg(any(feature = "test-oracle", target_os = "linux"))]
fn codec_id_for_name(name: &str) -> Result<c_int, String> {
    match name {
        "mpeg4" => Ok(AV_CODEC_ID_MPEG4),
        "h264" => Ok(AV_CODEC_ID_H264),
        "hevc" => Ok(AV_CODEC_ID_HEVC),
        "vp9" => Ok(AV_CODEC_ID_VP9),
        "av1" => Ok(AV_CODEC_ID_AV1),
        "mjpeg" => Ok(AV_CODEC_ID_MJPEG),
        "png" => Ok(AV_CODEC_ID_PNG),
        _ => Err(format!("unsupported video codec '{name}'")),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VideoGeometry {
    pub pixel_aspect: f64,
    pub rotation: u16,
    /// Where the samples of colour lie between those of brightness, in ffmpeg's numbers. 0 is unknown.
    pub chroma_location: c_int,
}

impl Default for VideoGeometry {
    fn default() -> Self {
        Self { pixel_aspect: 1.0, rotation: 0, chroma_location: 0 }
    }
}

#[cfg(any(feature = "test-oracle", target_os = "linux"))]
pub(crate) fn aspect(ratio: AvRational) -> Option<f64> {
    (ratio.num > 0 && ratio.den > 0).then_some(ratio.num as f64 / ratio.den as f64)
}

#[cfg(any(feature = "test-oracle", target_os = "linux"))]
pub(crate) unsafe fn matrix_rotation(data: *const u8, size: usize) -> Option<u16> {
    if data.is_null() || size < 9 * std::mem::size_of::<i32>() {
        return None;
    }
    let mut matrix = [0i32; 9];
    // SAFETY: the caller supplies at least nine matrix entries; copying bytes permits unaligned input.
    unsafe { ptr::copy_nonoverlapping(data, matrix.as_mut_ptr().cast::<u8>(), 36) };
    // SAFETY: matrix contains nine initialized entries in FFmpeg display-matrix layout.
    let angle = unsafe { av_display_rotation_get(matrix.as_ptr()) };
    angle.is_finite().then(|| ((-angle / 90.0).round() as i32).rem_euclid(4) as u16 * 90)
}

#[cfg(target_os = "macos")]
#[link(name = "CoreVideo", kind = "framework")]
unsafe extern "C" {
    fn CVPixelBufferGetIOSurface(buffer: *mut c_void) -> *mut c_void;
    fn CVPixelBufferGetPixelFormatType(buffer: *mut c_void) -> u32;
    fn CVPixelBufferGetPlaneCount(buffer: *mut c_void) -> usize;
    fn CVPixelBufferGetWidthOfPlane(buffer: *mut c_void, plane: usize) -> usize;
    fn CVPixelBufferGetHeightOfPlane(buffer: *mut c_void, plane: usize) -> usize;
}

#[cfg(target_os = "macos")]
pub type IoSurfacePlanes = (*mut c_void, i32, [(i32, i32); 2]);

pub struct OwnedPlanes {
    y: Vec<u8>,
    u: Vec<u8>,
    v: Vec<u8>,
}

fn owned_plane_dims(format: c_int, width: i32, height: i32, index: usize) -> Option<(usize, usize)> {
    let (width, height) = (width.max(0) as usize, height.max(0) as usize);
    if format == AV_PIX_FMT_RGB24 {
        return match index {
            0 => Some((width * 3, height)),
            _ => Some((0, 0)),
        };
    }
    if format == AV_PIX_FMT_RGBA {
        return match index {
            0 => Some((width * 4, height)),
            _ => Some((0, 0)),
        };
    }
    let bytes = match format {
        AV_PIX_FMT_YUV420P | AV_PIX_FMT_YUV422P | AV_PIX_FMT_YUV444P | AV_PIX_FMT_GRAY8
        | AV_PIX_FMT_YUVJ420P | AV_PIX_FMT_YUVJ422P | AV_PIX_FMT_YUVJ444P => 1,
        AV_PIX_FMT_YUV420P10LE | AV_PIX_FMT_YUV422P10LE | AV_PIX_FMT_YUV444P10LE => 2,
        _ => return None,
    };
    let (chroma_width, chroma_height) = match format {
        AV_PIX_FMT_YUV420P | AV_PIX_FMT_YUV420P10LE | AV_PIX_FMT_YUVJ420P => (width.div_ceil(2), height.div_ceil(2)),
        AV_PIX_FMT_YUV422P | AV_PIX_FMT_YUV422P10LE | AV_PIX_FMT_YUVJ422P => (width.div_ceil(2), height),
        _ => (width, height),
    };
    match index {
        0 => Some((width * bytes, height)),
        1 | 2 => Some((chroma_width * bytes, chroma_height)),
        _ => None,
    }
}

pub struct VideoFrame {
    frame: *mut AvFrame,
    rav1d: Option<rav1d::rust_api::Picture>,
    owned_planes: Option<OwnedPlanes>,
    vt_buffer: *mut c_void,
    owned_width: i32,
    owned_height: i32,
    owned_format: c_int,
    owned_pts: i64,
    owned_colorspace: c_int,
    owned_color_range: c_int,
    hdr: HdrColor,
    geometry: VideoGeometry,
}

impl VideoFrame {
    /// No renderer here has a layout for a picture without colour, or for one whose planes are green, blue
    /// and red.
    fn in_shown_format(mut self) -> Self {
        let is_rgb = self.owned_colorspace == AVCOL_SPC_RGB && self.owned_format == AV_PIX_FMT_YUV444P;
        if let Some(picture) = &self.rav1d
            && (is_rgb || self.owned_format == AV_PIX_FMT_GRAY8)
        {
            use rav1d::rust_api::PlanarImageComponent::{U, V, Y};
            let (width, height) = (self.owned_width.max(0) as usize, self.owned_height.max(0) as usize);
            let packed = |component| {
                let (data, stride) = (picture.plane(component), picture.stride(component) as usize);
                (0..height).flat_map(|row| data[row * stride..][..width].iter().copied()).collect()
            };
            let color = |component| if is_rgb { packed(component) } else { Vec::new() };
            self.owned_planes = Some(OwnedPlanes { y: packed(Y), u: color(U), v: color(V) });
            self.rav1d = None;
        }
        let Some(planes) = &mut self.owned_planes else { return self };
        if self.owned_format == AV_PIX_FMT_GRAY8 {
            let (width, height) = (self.owned_width.max(0) as usize, self.owned_height.max(0) as usize);
            planes.u = vec![128; width.div_ceil(2) * height.div_ceil(2)];
            planes.v = planes.u.clone();
            self.owned_format = AV_PIX_FMT_YUV420P;
        } else if is_rgb {
            let greens_blues_reds = planes.y.iter().zip(&planes.u).zip(&planes.v);
            planes.y = greens_blues_reds.flat_map(|((green, blue), red)| [*red, *green, *blue]).collect();
            planes.u = Vec::new();
            planes.v = Vec::new();
            self.owned_format = AV_PIX_FMT_RGB24;
        }
        self
    }

#[cfg(any(feature = "test-oracle", target_os = "linux"))]
    fn from_av(frame: *mut AvFrame, geometry: VideoGeometry) -> Self {
        Self {
            frame,
            rav1d: None,
            owned_planes: None,
            vt_buffer: ptr::null_mut(),
            owned_width: 0,
            owned_height: 0,
            owned_format: 0,
            owned_pts: 0,
            owned_colorspace: 0,
            owned_color_range: 0,
            hdr: HdrColor::default(),
            geometry,
        }
    }
}

// SAFETY: a VideoFrame owns its AvFrame exclusively and holds no reference to
// thread-affine state. Only one of `engine::video::SharedVideo`'s `take`,
// `release`, and `flush` moves or drops a frame at a time under its mutex, and
// no other alias survives those calls, so a frame that crosses a channel has a
// single owner. libavutil allocates AVFrame buffers with atomic refcounts, so
// unref and free on the receiving thread are safe. `VideoFrame` is not `Sync`:
// plane slices are handed out by shared reference and must stay on one thread.
unsafe impl Send for VideoFrame {}

impl VideoFrame {
    pub fn geometry(&self) -> VideoGeometry { self.geometry }

    pub fn width(&self) -> i32 {
        if self.rav1d.is_some() || self.owned_planes.is_some() || !self.vt_buffer.is_null() {
            return self.owned_width;
        }
        // SAFETY: the frame is live.
        unsafe { (*self.frame).width }
    }

    pub fn height(&self) -> i32 {
        if self.rav1d.is_some() || self.owned_planes.is_some() || !self.vt_buffer.is_null() {
            return self.owned_height;
        }
        // SAFETY: the frame is live.
        unsafe { (*self.frame).height }
    }

    pub fn format(&self) -> c_int {
        if self.rav1d.is_some() || self.owned_planes.is_some() || !self.vt_buffer.is_null() {
            return self.owned_format;
        }
        // SAFETY: the frame is live.
        unsafe { (*self.frame).format }
    }

    pub fn is_hardware(&self) -> bool {
        if !self.vt_buffer.is_null() {
            return true;
        }
        let format = self.format();
        format == AV_PIX_FMT_VAAPI || format == AV_PIX_FMT_VIDEOTOOLBOX
    }

    pub fn best_effort_ticks(&self) -> i64 {
        if self.rav1d.is_some() || self.owned_planes.is_some() || !self.vt_buffer.is_null() {
            return self.owned_pts;
        }
        // SAFETY: the frame is live.
        unsafe { (*self.frame).best_effort_timestamp }
    }

    pub fn pts_ticks(&self) -> i64 {
        if self.rav1d.is_some() || self.owned_planes.is_some() || !self.vt_buffer.is_null() {
            return self.owned_pts;
        }
        // SAFETY: the frame is live.
        unsafe { (*self.frame).pts }
    }

    fn is_hidden(&self) -> bool {
        is_hidden(self.best_effort_ticks())
    }

    fn set_ticks(&mut self, ticks: i64) {
        self.owned_pts = ticks;
        if !self.frame.is_null() {
            // SAFETY: the frame is live, and nothing else refers to it.
            unsafe {
                (*self.frame).pts = ticks;
                (*self.frame).best_effort_timestamp = ticks;
            }
        }
    }

    pub fn color_space(&self) -> c_int {
        if self.rav1d.is_some() || self.owned_planes.is_some() || !self.vt_buffer.is_null() {
            return self.owned_colorspace;
        }
        // SAFETY: the frame is live.
        unsafe { (*self.frame).colorspace }
    }

    pub fn color_range(&self) -> c_int {
        if self.rav1d.is_some() || self.owned_planes.is_some() || !self.vt_buffer.is_null() {
            return self.owned_color_range;
        }
        // SAFETY: the frame is live.
        unsafe { (*self.frame).color_range }
    }

    /// The primaries, in the numbers of ITU-T H.273. 2 is unknown.
    pub fn color_primaries(&self) -> c_int {
        self.hdr.primaries
    }

    /// The colours of a picture with high dynamic range, and `None` for any other.
    pub fn hdr(&self) -> Option<HdrColor> {
        Some(self.hdr).filter(HdrColor::has_high_range)
    }

    pub fn plane(&self, index: usize) -> Option<(&[u8], usize)> {
        if !self.vt_buffer.is_null() {
            return None;
        }
        if let Some(planes) = &self.owned_planes {
            let (row_bytes, rows) = owned_plane_dims(self.owned_format, self.owned_width, self.owned_height, index)?;
            if row_bytes == 0 {
                return None;
            }
            let data = match index {
                0 => &planes.y[..],
                1 => &planes.u[..],
                2 => &planes.v[..],
                _ => return None,
            };
            let len = row_bytes.checked_mul(rows)?;
            return data.get(..len).map(|d| (d, row_bytes));
        }
        if let Some(picture) = &self.rav1d {
            use rav1d::rust_api::PlanarImageComponent;
            let component = match index {
                0 => PlanarImageComponent::Y,
                1 => PlanarImageComponent::U,
                2 => PlanarImageComponent::V,
                _ => return None,
            };
            let stride = picture.stride(component) as usize;
            if stride == 0 {
                return None;
            }
            let len = stride.checked_mul(self.plane_height(index))?;
            return picture.plane(component).get(..len).map(|data| (data, stride));
        }
        if index >= AV_NUM_DATA_POINTERS {
            return None;
        }
        // SAFETY: the frame is live; lavc guarantees data and linesize for
        // returned planes.
        unsafe {
            let data = (*self.frame).data[index];
            if data.is_null() {
                return None;
            }
            let linesize = (*self.frame).linesize[index].max(0) as usize;
            let height = self.plane_height(index);
            Some((
                std::slice::from_raw_parts(data, linesize * height),
                linesize,
            ))
        }
    }

    fn plane_height(&self, index: usize) -> usize {
        let height = self.height().max(0) as usize;
        match self.format() {
            AV_PIX_FMT_YUV420P | AV_PIX_FMT_YUVJ420P | AV_PIX_FMT_YUV420P10LE | AV_PIX_FMT_P010LE | AV_PIX_FMT_NV12 | AV_PIX_FMT_NV21 => {
                if index == 0 {
                    height
                } else {
                    height.div_ceil(2)
                }
            }
            _ => height,
        }
    }

    #[cfg(target_os = "macos")]
    pub fn iosurface(&self) -> Option<IoSurfacePlanes> {
        if self.format() != AV_PIX_FMT_VIDEOTOOLBOX && self.vt_buffer.is_null() {
            return None;
        }
        let buffer = self.native_handle()?;
        // SAFETY: VideoToolbox frames hold a live CVPixelBuffer in data[3].
        unsafe {
            let format = match CVPixelBufferGetPixelFormatType(buffer) {
                n if n == u32::from_be_bytes(*b"420v") || n == u32::from_be_bytes(*b"420f") => AV_PIX_FMT_NV12,
                n if n == u32::from_be_bytes(*b"x420") || n == u32::from_be_bytes(*b"xf20") => AV_PIX_FMT_P010LE,
                _ => return None,
            };
            if CVPixelBufferGetPlaneCount(buffer) != 2 { return None; }
            let surface = CVPixelBufferGetIOSurface(buffer);
            if surface.is_null() { return None; }
            let mut dimensions = [(0, 0); 2];
            for (i, size) in dimensions.iter_mut().enumerate() {
                *size = (i32::try_from(CVPixelBufferGetWidthOfPlane(buffer, i)).ok()?,
                         i32::try_from(CVPixelBufferGetHeightOfPlane(buffer, i)).ok()?);
                if size.0 <= 0 || size.1 <= 0 { return None; }
            }
            Some((surface, format, dimensions))
        }
    }

    pub fn native_handle(&self) -> Option<*mut c_void> {
        if !self.vt_buffer.is_null() {
            return Some(self.vt_buffer);
        }
        if !self.is_hardware() {
            return None;
        }
        // SAFETY: the frame is live; data[3] carries the native surface for
        // both VideoToolbox and VA-API.
        unsafe {
            let handle = (*self.frame).data[3];
            if handle.is_null() {
                None
            } else {
                Some(handle as *mut c_void)
            }
        }
    }

    pub fn to_rgb24(&self, width: i32, height: i32) -> Result<Vec<u8>, String> {
        if width <= 0 || height <= 0 {
            return Err("target image has no size".to_string());
        }
        if self.is_hardware() {
            return Err("hardware frame needs software transfer".to_string());
        }
        let sw = self.width().max(0) as usize;
        let sh = self.height().max(0) as usize;
        if sw == 0 || sh == 0 {
            return Err("decoded frame has no size".to_string());
        }
        let tw = width as usize;
        let th = height as usize;
        let format = self.format();
        fn axis(at: usize, dst: usize, src: usize) -> (usize, usize, f32) {
            let f = ((at as f32 + 0.5) * (src as f32 / dst as f32) - 0.5).clamp(0.0, (src - 1) as f32);
            let lo = f.floor() as usize;
            (lo, (lo + 1).min(src - 1), f - lo as f32)
        }
        fn sample(data: &[u8], stride: usize, sx: (usize, usize, f32), sy: (usize, usize, f32), bytes: usize, offset: usize) -> f32 {
            let (x0, x1, fx) = sx;
            let (y0, y1, fy) = sy;
            let get = |x: usize, y: usize| -> f32 {
                let at = y * stride + x * bytes + offset;
                if bytes == 2 {
                    f32::from(u16::from_le_bytes([data[at], data[at + 1]])) * (255.0 / 1023.0)
                } else {
                    f32::from(data[at])
                }
            };
            let top = get(x0, y0) * (1.0 - fx) + get(x1, y0) * fx;
            let bottom = get(x0, y1) * (1.0 - fx) + get(x1, y1) * fx;
            top * (1.0 - fy) + bottom * fy
        }
        fn clamp_u8(value: f32) -> u8 {
            value.round().clamp(0.0, 255.0) as u8
        }
        let mut pixels = vec![0u8; tw * th * 3];
        if format == AV_PIX_FMT_RGB24 || format == AV_PIX_FMT_RGBA {
            let bpp = if format == AV_PIX_FMT_RGBA { 4 } else { 3 };
            let (data, stride) = self.plane(0).ok_or("decoded frame has no planes")?;
            for y in 0..th {
                let sy = axis(y, th, sh);
                for x in 0..tw {
                    let sx = axis(x, tw, sw);
                    for channel in 0..3 {
                        pixels[(y * tw + x) * 3 + channel] = clamp_u8(sample(data, stride, sx, sy, bpp, channel));
                    }
                }
            }
            return Ok(pixels);
        }
        let (cw, ch, bytes, kind) = match format {
            AV_PIX_FMT_YUV420P | AV_PIX_FMT_YUVJ420P => (sw.div_ceil(2), sh.div_ceil(2), 1, 0),
            AV_PIX_FMT_YUV422P | AV_PIX_FMT_YUVJ422P => (sw.div_ceil(2), sh, 1, 0),
            AV_PIX_FMT_YUV444P | AV_PIX_FMT_YUVJ444P => (sw, sh, 1, 0),
            AV_PIX_FMT_NV12 => (sw.div_ceil(2), sh.div_ceil(2), 1, 1),
            AV_PIX_FMT_NV21 => (sw.div_ceil(2), sh.div_ceil(2), 1, 2),
            AV_PIX_FMT_YUV420P10LE => (sw.div_ceil(2), sh.div_ceil(2), 2, 0),
            AV_PIX_FMT_P010LE => (sw.div_ceil(2), sh.div_ceil(2), 2, 1),
            AV_PIX_FMT_YUV422P10LE => (sw.div_ceil(2), sh, 2, 0),
            AV_PIX_FMT_YUV444P10LE => (sw, sh, 2, 0),
            _ => return Err(format!("unsupported pixel format {format} for rgb24 conversion")),
        };
        let (y_data, y_stride) = self.plane(0).ok_or("decoded frame has no planes")?;
        let (c1_data, c1_stride) = self.plane(1).ok_or("decoded frame has no planes")?;
        let (c2_data, c2_stride) = if kind == 0 {
            self.plane(2).ok_or("decoded frame has no planes")?
        } else {
            (c1_data, c1_stride)
        };
        let full = self.color_range() == AVCOL_RANGE_JPEG;
        let (cr, cg_u, cg_v, cb) = match self.color_space() {
            AVCOL_SPC_BT709 => (1.5748, -0.1873, -0.4681, 1.8576),
            AVCOL_SPC_BT2020_NCL => (1.4736, -0.1651, -0.5436, 1.8862),
            _ => (1.402, -0.3441, -0.7141, 1.772),
        };
        for y in 0..th {
            let sy = axis(y, th, sh);
            let cy = axis(y, th, ch);
            for x in 0..tw {
                let sx = axis(x, tw, sw);
                let cx = axis(x, tw, cw);
                let yv = sample(y_data, y_stride, sx, sy, bytes, 0);
                let (u_data, u_stride, u_off, v_data, v_stride, v_off) = match kind {
                    1 => (c1_data, c1_stride, 0, c2_data, c2_stride, bytes),
                    2 => (c1_data, c1_stride, bytes, c2_data, c2_stride, 0),
                    _ => (c1_data, c1_stride, 0, c2_data, c2_stride, 0),
                };
                let uv = sample(u_data, u_stride, cx, cy, if kind == 0 { bytes } else { bytes * 2 }, u_off);
                let vv = sample(v_data, v_stride, cx, cy, if kind == 0 { bytes } else { bytes * 2 }, v_off);
                let (yy, uu, vv2) = if full {
                    (yv, uv - 128.0, vv - 128.0)
                } else {
                    ((yv - 16.0) * (255.0 / 219.0), (uv - 128.0) * (255.0 / 224.0), (vv - 128.0) * (255.0 / 224.0))
                };
                let at = (y * tw + x) * 3;
                pixels[at] = clamp_u8(yy + cr * vv2);
                pixels[at + 1] = clamp_u8(yy + cg_u * uu + cg_v * vv2);
                pixels[at + 2] = clamp_u8(yy + cb * uu);
            }
        }
        Ok(pixels)
    }

    #[cfg(target_os = "macos")]
    fn vt_transfer_to_software(&self) -> Result<VideoFrame, String> {
        let buffer = self.vt_buffer;
        crate::vt::lock_buffer(buffer)?;
        let result = {
            let bytes = if self.owned_format == AV_PIX_FMT_P010LE { 2 } else { 1 };
            let width = crate::vt::plane_width(buffer, 0);
            let height = crate::vt::plane_height(buffer, 0);
            let chroma_width = width.div_ceil(2);
            let chroma_height = height.div_ceil(2);
            fn push_samples(dst: &mut Vec<u8>, src: &[u8], bytes: usize) {
                if bytes == 2 {
                    for pair in src.as_chunks::<2>().0 {
                        dst.extend_from_slice(&((u16::from_le_bytes([pair[0], pair[1]]) >> 6).to_le_bytes()));
                    }
                } else {
                    dst.extend_from_slice(src);
                }
            }
            let mut y = Vec::with_capacity(width * height * bytes);
            for row in 0..height {
                // SAFETY: buffer is locked; rows lie within the plane allocation.
                let base = crate::vt::plane_base(buffer, 0);
                let stride = crate::vt::plane_stride(buffer, 0);
                // SAFETY: row offset is within the locked plane.
                let line = unsafe { std::slice::from_raw_parts(base.add(row * stride), width * bytes) };
                push_samples(&mut y, line, bytes);
            }
            let mut u = Vec::with_capacity(chroma_width * chroma_height * bytes);
            let mut v = Vec::with_capacity(chroma_width * chroma_height * bytes);
            for row in 0..chroma_height {
                // SAFETY: buffer is locked; rows lie within the plane allocation.
                let base = crate::vt::plane_base(buffer, 1);
                let stride = crate::vt::plane_stride(buffer, 1);
                // SAFETY: row offset is within the locked plane; NV12 chroma
                // rows hold interleaved U/V sample pairs.
                let line = unsafe { std::slice::from_raw_parts(base.add(row * stride), width * bytes) };
                for x in 0..chroma_width {
                    push_samples(&mut u, &line[2 * x * bytes..(2 * x + 1) * bytes], bytes);
                    push_samples(&mut v, &line[(2 * x + 1) * bytes..(2 * x + 2) * bytes], bytes);
                }
            }
            Ok(VideoFrame {
                frame: ptr::null_mut(),
                rav1d: None,
                owned_planes: Some(OwnedPlanes { y, u, v }),
                vt_buffer: ptr::null_mut(),
                owned_width: i32::try_from(width).unwrap_or(0),
                owned_height: i32::try_from(height).unwrap_or(0),
                owned_format: if bytes == 2 { AV_PIX_FMT_YUV420P10LE } else { AV_PIX_FMT_YUV420P },
                owned_pts: self.owned_pts,
                owned_colorspace: self.owned_colorspace,
                owned_color_range: self.owned_color_range,
                hdr: HdrColor::default(),
                geometry: self.geometry,
            })
        };
        crate::vt::unlock_buffer(buffer);
        result
    }

    pub fn transfer_to_software(&self) -> Result<VideoFrame, String> {
        let mut copy = self.software_copy()?;
        copy.hdr = self.hdr;
        Ok(copy)
    }

    fn software_copy(&self) -> Result<VideoFrame, String> {
        if !self.is_hardware() {
            return Err("frame is already software".to_string());
        }
        #[cfg(target_os = "macos")]
        if !self.vt_buffer.is_null() {
            return self.vt_transfer_to_software();
        }
        #[cfg(any(feature = "test-oracle", target_os = "linux"))]
        {
        // SAFETY: a fresh frame receives the transfer.
        let dst = unsafe { av_frame_alloc() };
        if dst.is_null() {
            return Err("av_frame_alloc failed".to_string());
        }
        // SAFETY: dst is live; the source is the live hardware frame.
        let status = unsafe {
            av_hwframe_transfer_data(dst, self.frame, AV_HWFRAME_TRANSFER_DIRECTION_FROM)
        };
        let status = if status >= 0 {
            // SAFETY: both frames are live; dst exclusively owns its metadata.
            unsafe { av_frame_copy_props(dst, self.frame) }
        } else { status };
        if status < 0 {
            // SAFETY: dst was allocated above.
            unsafe {
                let mut frame = dst;
                av_frame_free(&mut frame);
            }
            return Err(format!("hardware frame transfer or metadata copy failed: {status}"));
        }
        Ok(VideoFrame::from_av(dst, self.geometry))
        }
        #[cfg(not(any(feature = "test-oracle", target_os = "linux")))]
        Err("hardware frame transfer unavailable".to_string())
    }
}

impl std::fmt::Debug for VideoFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VideoFrame")
            .field("width", &self.width())
            .field("height", &self.height())
            .field("format", &self.format())
            .field("ticks", &self.best_effort_ticks())
            .finish()
    }
}

impl Drop for VideoFrame {
    fn drop(&mut self) {
        if !self.vt_buffer.is_null() {
            #[cfg(target_os = "macos")]
            crate::vt::release_buffer(self.vt_buffer);
            return;
        }
        if self.rav1d.is_some() || self.owned_planes.is_some() {
            return;
        }
        #[cfg(any(feature = "test-oracle", target_os = "linux"))]
        unsafe {
            av_frame_unref(self.frame);
            let mut frame = self.frame;
            av_frame_free(&mut frame);
        }
    }
}

struct Rav1dState {
    decoder: rav1d::rust_api::Decoder,
    pending: Option<(Vec<u8>, Option<i64>)>,
}

struct Vp9State {
    decoder: oxideav_vp9::Vp9Decoder,
}

struct H264State {
    decoder: oxideav_h264::h264_decoder::H264CodecDecoder,
    extradata: Vec<u8>,
}

struct HevcState {
    decoder: oxideav_h265::sequence::SequenceDecoder,
    params: Vec<u8>,
    nal_len: usize,
    buffer: std::collections::BTreeMap<(u32, i32), oxideav_h265::sequence::DecodedFrame>,
    ready: std::collections::VecDeque<VideoFrame>,
}

struct Mpeg4State {
    decoder: oxideav_mpeg4video::decoder::Mpeg4VideoDecoder,
    ready: std::collections::VecDeque<VideoFrame>,
    extradata: Vec<u8>,
    pts_queue: Vec<i64>,
    /// How many more pictures than packets there were. Each has a stand-in in a later packet.
    ahead: usize,
    /// The last sizes that the film stated, newest first. The decoder still holds pictures of the old size when it states a
    /// new one, and its pictures only have the size of all their blocks.
    sizes: Vec<(usize, usize)>,
}

/// The longest packet of MPEG-4 that is taken for a stand-in, as in FFmpeg.
const MAX_STAND_IN_BYTES: usize = 19;

impl Mpeg4State {
    /// Whether this packet only stands in for a picture that came in an earlier one.
    ///
    /// AVI was made for one picture per packet, in the order in which they are shown. So DivX 5 and Xvid put a B-frame
    /// into the packet of the later picture that it needs, and an empty picture into the packet that is then left over.
    fn is_stand_in(&mut self, data: &[u8]) -> bool {
        let mut pictures = data.windows(4).enumerate().filter(|(_, word)| *word == [0, 0, 1, 0xb6]).map(|(at, _)| at);
        let Some(first) = pictures.next() else { return false };
        let more = pictures.count();
        let is_b_frame = data.get(first + 4).is_some_and(|byte| byte >> 6 == 0b10);
        if more == 0 && self.ahead > 0 && !is_b_frame && data.len() - first <= MAX_STAND_IN_BYTES {
            self.ahead -= 1;
            return true;
        }
        self.ahead += more;
        false
    }
}

#[cfg(target_os = "macos")]
struct VtState {
    decoder: Option<crate::vt::VtDecoder>,
    extradata: Vec<u8>,
    ten_bit: bool,
    hevc: bool,
    reorder: std::collections::BTreeMap<(i64, u64), crate::vt::VtOutput>,
    reorder_depth: usize,
    ready: std::collections::VecDeque<VideoFrame>,
    drained: bool,
    seq: u64,
}

#[cfg(target_os = "macos")]
impl VtState {
    /// Lets go of the pictures that wait for their turn.
    fn drop_waiting(&mut self) {
        for output in std::mem::take(&mut self.reorder).into_values() {
            crate::vt::release_buffer(output.buffer);
        }
    }
}

#[cfg(target_os = "macos")]
impl Drop for VtState {
    fn drop(&mut self) {
        self.drop_waiting();
    }
}

enum Decoder {
    None,
    #[cfg(any(feature = "test-oracle", target_os = "linux"))]
    Lavc {
        context: *mut AvCodecContext,
        wanted: *mut c_int,
    },
    Rav1d(Rav1dState),
    Vp9(Box<Vp9State>),
    H264(Box<H264State>),
    Hevc(Box<HevcState>),
    Mpeg4(Box<Mpeg4State>),
    Mjpeg {
        ready: std::collections::VecDeque<VideoFrame>,
    },
    Png {
        ready: std::collections::VecDeque<VideoFrame>,
    },
    #[cfg(target_os = "macos")]
    Vt(VtState),
}

/// Gives each picture its time, if those of the packets only count them, as in an AVI.
///
/// With B-frames, H.264 pictures aren't shown in the order in which they are decoded. The packets have a P-frame, and then
/// the B-frames that are shown before it. So the P-frame has the last time before the next one, and the B-frames have the
/// others in their order. That also holds after a picture was lost.
#[derive(Default)]
struct ShownTimes {
    is_needed: bool,
    /// How many bytes the length of a unit has. Without lengths, there are start codes.
    length_size: Option<u8>,
    /// The times that no picture has yet.
    free: std::collections::BTreeSet<i64>,
    /// The times of the packets that don't have a B-frame.
    others: std::collections::BTreeSet<i64>,
}

impl ShownTimes {
    fn of(info: &StreamInfo) -> Self {
        Self {
            // The MPEG-4 decoder does it itself.
            is_needed: info.times_count_packets && info.codec_name == "h264",
            length_size: (info.extradata.first() == Some(&1)).then(|| info.extradata.get(4).map_or(4, |byte| (byte & 3) + 1)),
            ..Self::default()
        }
    }

    fn sent(&mut self, data: &[u8], ticks: Option<i64>) {
        let Some(ticks) = ticks.filter(|_| self.is_needed) else { return };
        // Some programs write packets without a picture.
        let Some(is_b_frame) = crate::picture::h264_is_b_frame(data, self.length_size) else { return };
        self.free.insert(ticks);
        if !is_b_frame {
            self.others.insert(ticks);
        }
    }

    /// The time of a picture whose packet had this time.
    fn take(&mut self, ticks: i64) -> i64 {
        let time = if self.others.contains(&ticks) {
            self.others = self.others.split_off(&(ticks + 1));
            let next = self.others.first().copied().unwrap_or(i64::MAX);
            self.free.range(..next).next_back().copied()
        } else {
            self.free.first().copied()
        };
        let Some(time) = time else { return ticks };
        self.free = self.free.split_off(&(time + 1));
        time
    }

    fn clear(&mut self) {
        self.free.clear();
        self.others.clear();
    }
}

pub struct VideoSession {
    session: Option<MediaSession>,
    stream_index: usize,
    decoder: Decoder,
    native_colorspace: c_int,
    native_color_range: c_int,
    hdr: StreamHdr,
    time_base: (i32, i32),
    geometry: VideoGeometry,
    times: ShownTimes,
}


fn hevc_hvcc_params(extradata: &[u8]) -> Option<(Vec<u8>, usize)> {
    if extradata.len() < 23 {
        return None;
    }
    let nal_len = (usize::from(extradata[21] & 0x03)) + 1;
    let arrays = usize::from(extradata[22]);
    let mut pos = 23usize;
    let mut params = Vec::new();
    for _ in 0..arrays {
        if pos + 3 > extradata.len() {
            return None;
        }
        let count = usize::from(u16::from_be_bytes([extradata[pos + 1], extradata[pos + 2]]));
        pos += 3;
        for _ in 0..count {
            if pos + 2 > extradata.len() {
                return None;
            }
            let len = usize::from(u16::from_be_bytes([extradata[pos], extradata[pos + 1]]));
            pos += 2;
            if pos + len > extradata.len() {
                return None;
            }
            params.extend_from_slice(&[0, 0, 0, 1]);
            params.extend_from_slice(&extradata[pos..pos + len]);
            pos += len;
        }
    }
    if params.is_empty() {
        None
    } else {
        Some((params, nal_len))
    }
}

fn hevc_annexb(data: &[u8], nal_len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 16);
    let mut pos = 0usize;
    while pos + nal_len <= data.len() {
        let len = match nal_len {
            1 => usize::from(data[pos]),
            2 => usize::from(u16::from_be_bytes([data[pos], data[pos + 1]])),
            _ => u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]) as usize,
        };
        pos += nal_len;
        if len == 0 || pos + len > data.len() {
            break;
        }
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(&data[pos..pos + len]);
        pos += len;
    }
    out
}

/// An H.264 or HEVC packet after a cut starts with the mark for the end of a sequence. VideoToolbox gets only pictures.
#[cfg(any(target_os = "macos", test))]
fn without_sequence_end(data: &[u8]) -> &[u8] {
    let ends = [&[0, 0, 0, 2, 0x48, 1][..], &[0, 2, 0x48, 1], &[2, 0x48, 1], &[0, 0, 0, 1, 10], &[0, 1, 10], &[1, 10]];
    ends.iter().find_map(|end| data.strip_prefix(*end)).unwrap_or(data)
}

fn h264_decoder(extradata: &[u8]) -> Result<oxideav_h264::h264_decoder::H264CodecDecoder, String> {
    use oxideav_h264::oxideav_core::{CodecId, Decoder as _, Packet, TimeBase};
    let mut decoder = oxideav_h264::h264_decoder::H264CodecDecoder::new(CodecId::new("h264"));
    decoder.set_threads(thread_count() as usize);
    if extradata.first() == Some(&1) {
        decoder
            .consume_extradata(extradata)
            .map_err(|error| format!("h264 extradata priming failed: {error}"))?;
    } else if !extradata.is_empty() {
        // An AVI can have the parameter sets here, as they are in the pictures. If not, the first picture has them.
        let _ = decoder.send_packet(&Packet::new(0, TimeBase::new(1, 1), extradata.to_vec()));
    }
    Ok(decoder)
}

fn mpeg4_decoder(extradata: &[u8]) -> Result<oxideav_mpeg4video::decoder::Mpeg4VideoDecoder, String> {
    let mut decoder = oxideav_mpeg4video::decoder::Mpeg4VideoDecoder::with_options(
        oxideav_mpeg4video::DecodeOptions::ecosystem(),
    );
    decoder.set_threads(thread_count() as usize);
    if !extradata.is_empty() {
        decoder
            .decode(extradata)
            .map_err(|error| format!("mpeg4 extradata priming failed: {error}"))?;
    }
    Ok(decoder)
}

fn vp9_decoder() -> oxideav_vp9::Vp9Decoder {
    use oxideav_h264::oxideav_core::Decoder as _;
    let mut decoder = oxideav_vp9::Vp9Decoder::new();
    decoder.set_execution_context(&oxideav_h264::oxideav_core::ExecutionContext::with_threads(
        usize::try_from(thread_count()).unwrap_or(1),
    ));
    decoder
}

fn hevc_decoder(extradata: &[u8]) -> Result<HevcState, String> {
    let (params, nal_len) = hevc_hvcc_params(extradata).ok_or("hevc open failed: no valid settings")?;
    let mut decoder = oxideav_h265::sequence::SequenceDecoder::new();
    decoder.set_threads(thread_count() as usize);
    decoder.push_annexb(&params).map_err(|error| format!("hevc open failed: {error}"))?;
    Ok(HevcState { decoder, params, nal_len, buffer: std::collections::BTreeMap::new(), ready: std::collections::VecDeque::new() })
}

fn rav1d_decoder() -> Result<rav1d::rust_api::Decoder, String> {
    let mut settings = rav1d::rust_api::Settings::new();
    settings.set_n_threads(u32::try_from(thread_count()).unwrap_or(1));
    settings.disable_logger();
    rav1d::rust_api::Decoder::with_settings(&settings).map_err(|error| format!("rav1d open failed: {error}"))
}

impl VideoSession {
    pub fn open(path: impl AsRef<Path>, stream_index: usize, hw: HwRequest) -> Result<Self, String> {
        #[cfg(any(feature = "test-oracle", target_os = "linux"))]
        {
        // SAFETY: avcodec_version reads a constant and has no preconditions.
        let version = unsafe { avcodec_version() };
        if (version >> 16) & 0xff != AVCODEC_VERSION_MAJOR {
            return Err(format!(
                "libavcodec major mismatch: got {}, want {}",
                (version >> 16) & 0xff,
                AVCODEC_VERSION_MAJOR
            ));
        }
        }
        let session = MediaSession::open(path).map_err(|err| err.to_string())?;
        Self::open_impl(Some(session), stream_index, hw)
    }

    pub fn open_shared(
        session: &MediaSession,
        stream_index: usize,
        hw: HwRequest,
    ) -> Result<Self, String> {
        let info = session
            .streams()
            .into_iter()
            .find(|stream| stream.index == stream_index && stream.kind == StreamKind::Video)
            .ok_or_else(|| format!("no video stream {stream_index}"))?;
        check_dimensions(&info)?;
        Self::open_decoder(None, stream_index, &info, hw, session.video_geometry(stream_index))
    }

    fn open_impl(
        session: Option<MediaSession>,
        stream_index: usize,
        hw: HwRequest,
    ) -> Result<Self, String> {
        let owned = session.as_ref().ok_or_else(|| "no owned session".to_string())?;
        let info = owned
            .streams()
            .into_iter()
            .find(|stream| stream.index == stream_index && stream.kind == StreamKind::Video)
            .ok_or_else(|| format!("no video stream {stream_index}"))?;
        check_dimensions(&info)?;
        let geometry = owned.video_geometry(stream_index);
        Self::open_decoder(session, stream_index, &info, hw, geometry)
    }

#[cfg(any(feature = "test-oracle", target_os = "linux"))]
    fn owned_parameters(info: &StreamInfo, codec_id: c_int) -> Result<*mut AvCodecParameters, String> {
        // SAFETY: alloc returns a zeroed, live parameters block or null.
        let mut parameters = unsafe { avcodec_parameters_alloc() };
        if parameters.is_null() {
            return Err("avcodec_parameters_alloc failed".to_string());
        }
        // SAFETY: parameters is live and exclusively owned here.
        unsafe {
            let params = &mut *parameters;
            params.codec_type = AVMEDIA_TYPE_VIDEO;
            params.codec_id = codec_id;
            params.codec_tag = info.codec_tag;
            params.format = info.format;
            params.bit_rate = info.bit_rate;
            params.bits_per_coded_sample = info.bits_per_coded_sample;
            params.profile = info.profile;
            params.level = info.level;
            params.width = info.width;
            params.height = info.height;
            params.sample_aspect_ratio = AvRational { num: info.sample_aspect_ratio.0, den: info.sample_aspect_ratio.1 };
            params.framerate = AvRational { num: info.framerate.0, den: info.framerate.1 };
            params.field_order = info.field_order;
            params.color_range = info.color_range;
            params.color_primaries = info.color_primaries;
            params.color_trc = info.color_trc;
            params.color_space = info.color_space;
            params.chroma_location = info.chroma_location;
            params.video_delay = info.video_delay;
            params.sample_rate = info.sample_rate;
            if !info.extradata.is_empty() {
                let buffer = av_mallocz(info.extradata.len() + 64) as *mut u8;
                if buffer.is_null() {
                    avcodec_parameters_free(&mut parameters);
                    return Err("extradata allocation failed".to_string());
                }
                ptr::copy_nonoverlapping(info.extradata.as_ptr(), buffer, info.extradata.len());
                params.extradata = buffer;
                params.extradata_size = info.extradata.len() as c_int;
            }
        }
        Ok(parameters)
    }

    fn open_decoder(
        session: Option<MediaSession>,
        stream_index: usize,
        info: &StreamInfo,
        hw: HwRequest,
        geometry: VideoGeometry,
    ) -> Result<Self, String> {
        Self::open_decoder_choice(session, stream_index, info, hw, geometry, true)
    }

    fn open_decoder_choice(
        session: Option<MediaSession>,
        stream_index: usize,
        info: &StreamInfo,
        hw: HwRequest,
        geometry: VideoGeometry,
        allow_rav1d: bool,
    ) -> Result<Self, String> {
        if allow_rav1d && hw == HwRequest::None && info.codec_name == "png" {
            return Ok(VideoSession {
                session,
                stream_index,
                decoder: Decoder::Png { ready: std::collections::VecDeque::new() },
                native_colorspace: info.color_space,
                native_color_range: info.color_range,
                hdr: StreamHdr::of(info),
                times: ShownTimes::of(info),
                time_base: info.time_base,
                geometry,
            });
        }
        if allow_rav1d && hw == HwRequest::None && info.codec_name == "mjpeg" {
            return Ok(VideoSession {
                session,
                stream_index,
                decoder: Decoder::Mjpeg { ready: std::collections::VecDeque::new() },
                native_colorspace: info.color_space,
                native_color_range: info.color_range,
                hdr: StreamHdr::of(info),
                times: ShownTimes::of(info),
                time_base: info.time_base,
                geometry,
            });
        }
        #[cfg(target_os = "macos")]
        let vt_created = if hw == HwRequest::VideoToolbox && !info.attached {
            let (candidates, is_hevc): (&[bool], bool) = match info.codec_name.as_str() {
                "h264" => match crate::vt::parse_avcc_extradata(&info.extradata) {
                    Some((_, _, _, 110 | 244)) => (&[true, false], false),
                    Some(_) => (&[false], false),
                    None => return Err("the h264 track has no parameter sets".to_owned()),
                },
                "hevc" => match crate::vt::parse_hvcc_extradata(&info.extradata) {
                    Some((_, _, 1)) => (&[false, true], true),
                    Some(_) => (&[true, false], true),
                    None => return Err("the hevc track has no parameter sets".to_owned()),
                },
                _ => (&[], false),
            };
            let mut created = None;
            for &ten_bit in candidates {
                let decoder = if is_hevc {
                    crate::vt::VtDecoder::new_hevc(&info.extradata, ten_bit)
                } else {
                    crate::vt::VtDecoder::new(&info.extradata, ten_bit)
                };
                created = Some(decoder.map(|decoder| (decoder, ten_bit, is_hevc)));
                if matches!(created, Some(Ok(_))) {
                    break;
                }
            }
            // The caller says why, and then opens the software decoder.
            created.transpose()?
        } else {
            None
        };
        // Says more than the error of the decoder that is tried last.
        let mut first_error = None;
        if allow_rav1d && hw == HwRequest::None && info.codec_name == "hevc" {
            match hevc_decoder(&info.extradata) {
                Ok(state) => {
                    return Ok(VideoSession {
                        session,
                        stream_index,
                        decoder: Decoder::Hevc(Box::new(state)),
                        native_colorspace: info.color_space,
                        native_color_range: info.color_range,
                        hdr: StreamHdr::of(info),
                        times: ShownTimes::of(info),
                        time_base: info.time_base,
                        geometry,
                    });
                }
                Err(error) => first_error = Some(error),
            }
        }
        if allow_rav1d && hw == HwRequest::None && info.codec_name == "h264" {
            match h264_decoder(&info.extradata) {
                Ok(decoder) => {
                    return Ok(VideoSession {
                        session,
                        stream_index,
                        decoder: Decoder::H264(Box::new(H264State { decoder, extradata: info.extradata.clone() })),
                        native_colorspace: info.color_space,
                        native_color_range: info.color_range,
                        hdr: StreamHdr::of(info),
                        times: ShownTimes::of(info),
                        time_base: info.time_base,
                        geometry,
                    });
                }
                Err(error) => first_error = Some(error),
            }
        }
        if allow_rav1d && hw == HwRequest::None && info.codec_name == "vp9" {
            return Ok(VideoSession {
                session,
                stream_index,
                decoder: Decoder::Vp9(Box::new(Vp9State { decoder: vp9_decoder() })),
                native_colorspace: info.color_space,
                native_color_range: info.color_range,
                hdr: StreamHdr::of(info),
                times: ShownTimes::of(info),
                time_base: info.time_base,
                geometry,
            });
        }
        if allow_rav1d && hw == HwRequest::None && info.codec_name == "av1" {
            return Ok(VideoSession {
                session,
                stream_index,
                decoder: Decoder::Rav1d(Rav1dState { decoder: rav1d_decoder()?, pending: None }),
                native_colorspace: 0,
                native_color_range: 0,
                hdr: StreamHdr::of(info),
                times: ShownTimes::of(info),
                time_base: info.time_base,
                geometry,
            });
        }
        if allow_rav1d && hw == HwRequest::None && info.codec_name == "mpeg4" {
            let decoder = mpeg4_decoder(&info.extradata)?;
            return Ok(VideoSession {
                session,
                stream_index,
                decoder: Decoder::Mpeg4(Box::new(Mpeg4State { decoder, ready: std::collections::VecDeque::new(), extradata: info.extradata.clone(), pts_queue: Vec::new(), ahead: 0, sizes: Vec::new() })),
                native_colorspace: info.color_space,
                native_color_range: info.color_range,
                hdr: StreamHdr::of(info),
                times: ShownTimes::of(info),
                time_base: info.time_base,
                geometry,
            });
        }
        #[cfg(target_os = "macos")]
        if hw == HwRequest::VideoToolbox && !info.attached {
            {
                if let Some((decoder, ten_bit, is_hevc)) = vt_created {
                    return Ok(VideoSession {
                        session,
                        stream_index,
                        decoder: Decoder::Vt(VtState { decoder: Some(decoder), extradata: info.extradata.clone(), ten_bit, hevc: is_hevc, reorder: std::collections::BTreeMap::new(), reorder_depth: crate::vt::reorder_depth(&info.extradata, is_hevc), ready: std::collections::VecDeque::new(), drained: false, seq: 0 }),
                        native_colorspace: info.color_space,
                        native_color_range: info.color_range,
                        hdr: StreamHdr::of(info),
                        times: ShownTimes::of(info),
                        time_base: info.time_base,
                        geometry,
                    });
                }
            }
        }
        #[cfg(any(feature = "test-oracle", target_os = "linux"))]
        {
        let codec_id = codec_id_for_name(&info.codec_name)?;
        // SAFETY: codec_id names a decoder in the pinned closure.
        let codec = unsafe { avcodec_find_decoder(codec_id) };
        if codec.is_null() {
            return Err(first_error.unwrap_or_else(|| format!("no decoder for '{}'", info.codec_name)));
        }
        let mut parameters = Self::owned_parameters(info, codec_id)?;
        // SAFETY: the codec pointer is valid.
        let context = unsafe { avcodec_alloc_context3(codec) };
        if context.is_null() {
            // SAFETY: parameters came from owned_parameters.
            unsafe { avcodec_parameters_free(&mut parameters) };
            return Err("avcodec_alloc_context3 failed".to_string());
        }
        let mut wanted: *mut c_int = ptr::null_mut();
        let open = Self::configure(context, parameters, info, hw, &mut wanted);
        // SAFETY: parameters came from owned_parameters and the context copy is done.
        unsafe { avcodec_parameters_free(&mut parameters) };
        if let Err(message) = open {
            // SAFETY: the context was allocated here and never opened.
            unsafe {
                if !wanted.is_null() {
                    drop(Box::from_raw(wanted));
                }
                let mut context = context;
                avcodec_free_context(&mut context);
            }
            return Err(first_error.unwrap_or(message));
        }
        Ok(VideoSession {
            session,
            stream_index,
            decoder: Decoder::Lavc { context, wanted },
            native_colorspace: 0,
            native_color_range: 0,
            hdr: StreamHdr::of(info),
            times: ShownTimes::of(info),
            time_base: info.time_base,
            geometry,
        })
        }
        #[cfg(not(any(feature = "test-oracle", target_os = "linux")))]
        Err(first_error.unwrap_or_else(|| format!("unsupported video codec '{}'", info.codec_name)))
    }

    #[cfg(any(feature = "test-oracle", target_os = "linux"))]
    fn configure(
        context: *mut AvCodecContext,
        parameters: *const AvCodecParameters,
        info: &StreamInfo,
        hw: HwRequest,
        wanted: &mut *mut c_int,
    ) -> Result<(), String> {
        // SAFETY: the context and parameters are live.
        if unsafe { avcodec_parameters_to_context(context, parameters) } < 0 {
            return Err("avcodec_parameters_to_context failed".to_string());
        }
        // SAFETY: the context is live; the time base comes from the probe.
        unsafe {
            (*context).pkt_timebase = AvRational {
                num: info.time_base.0,
                den: info.time_base.1,
            };
        }
        set_option(context, "threads", thread_count())?;
        let threading = if info.attached { "slice" } else { "frame+slice" };
        set_option_text(context, "thread_type", threading)?;
        #[cfg(target_os = "linux")]
        if hw == HwRequest::VaApi && !render_node_present() {
            return Err("vaapi: no DRM render node".to_string());
        }
        if hw != HwRequest::None {
            // SAFETY: the device reference is created here.
            let mut device: *mut AvBufferRef = ptr::null_mut();
            let status = unsafe {
                av_hwdevice_ctx_create(
                    &mut device,
                    hw.device_type(),
                    ptr::null(),
                    ptr::null_mut(),
                    0,
                )
            };
            if status < 0 || device.is_null() {
                return Err(format!(
                    "av_hwdevice_ctx_create({}) failed: {status}",
                    hw.type_name()
                ));
            }
            let slot = Box::into_raw(Box::new(hw.pixel_format()));
            // SAFETY: the context is live; free_context owns the device ref.
            unsafe {
                (*context).hw_device_ctx = device;
                (*context).opaque = slot as *mut c_void;
                (*context).get_format = Some(pick_format);
            }
            *wanted = slot;
        }
        // SAFETY: the context is fully configured.
        if unsafe { avcodec_open2(context, (*context).codec, ptr::null_mut()) } < 0 {
            return Err("avcodec_open2 failed".to_string());
        }
        Ok(())
    }

    pub fn negotiated_format(&self) -> c_int {
        match &self.decoder {
            #[cfg(target_os = "macos")]
            Decoder::Vt(state) if state.decoder.is_some() => AV_PIX_FMT_VIDEOTOOLBOX,
            #[cfg(any(feature = "test-oracle", target_os = "linux"))]
            Decoder::Lavc { context, .. } => unsafe { (**context).pix_fmt },
            _ => AV_PIX_FMT_NONE,
        }
    }

    pub fn active_hardware(&self) -> HwRequest {
        match self.negotiated_format() {
            AV_PIX_FMT_VIDEOTOOLBOX => HwRequest::VideoToolbox,
            AV_PIX_FMT_VAAPI => HwRequest::VaApi,
            _ => HwRequest::None,
        }
    }

    pub fn time_base(&self) -> (i32, i32) {
        self.time_base
    }

    pub fn send(&mut self, data: &[u8], pts_seconds: Option<f64>) -> Result<bool, String> {
        let ticks = pts_seconds.map(|seconds| {
            let (num, den) = self.time_base;
            let den = if den == 0 { 1 } else { den };
            let num = if num == 0 { 1 } else { num };
            (seconds * den as f64 / num as f64).round() as i64
        });
        self.send_ticks(data, ticks)
    }

    fn hevc_frame(decoded: oxideav_h265::sequence::DecodedFrame, pts_ticks: Option<i64>, colorspace: c_int, color_range: c_int, geometry: VideoGeometry) -> Result<VideoFrame, String> {
        use oxideav_h265::picture::Plane;
        let picture = decoded.output_picture();
        let bit_depth = picture.bit_depth(Plane::Luma);
        let format = match (picture.chroma_array_type(), bit_depth) {
            (1, 8) => AV_PIX_FMT_YUV420P,
            (1, 10) => AV_PIX_FMT_YUV420P10LE,
            (2, 8) => AV_PIX_FMT_YUV422P,
            (2, 10) => AV_PIX_FMT_YUV422P10LE,
            (3, 8) => AV_PIX_FMT_YUV444P,
            (3, 10) => AV_PIX_FMT_YUV444P10LE,
            (0, 8) => AV_PIX_FMT_GRAY8,
            (chroma, bits) => return Err(format!("unsupported HEVC pixel format chroma {chroma} bits {bits}")),
        };
        let pack = |plane: Plane| -> Vec<u8> {
            let (width, height) = picture.plane_dims(plane);
            if width == 0 || height == 0 {
                return Vec::new();
            }
            if bit_depth == 8 {
                let mut packed = vec![0u8; width * height];
                for (dst, y) in packed.chunks_exact_mut(width).zip(0..height) {
                    for (d, s) in dst.iter_mut().zip(&picture.row(plane, y)[..width]) {
                        *d = (*s).min(255) as u8;
                    }
                }
                packed
            } else {
                let mut packed = Vec::with_capacity(width * height * 2);
                for y in 0..height {
                    let row = &picture.row(plane, y)[..width];
                    if cfg!(target_endian = "little") {
                        // SAFETY: row is a live &[u16] holding at least width
                        // samples; on a little-endian target its bytes are the
                        // to_le_bytes encoding of those samples.
                        packed.extend_from_slice(unsafe {
                            std::slice::from_raw_parts(row.as_ptr().cast::<u8>(), width * 2)
                        });
                    } else {
                        for sample in row {
                            packed.extend_from_slice(&sample.to_le_bytes());
                        }
                    }
                }
                packed
            }
        };
        Ok(VideoFrame {
            frame: ptr::null_mut(),
            rav1d: None,
            owned_planes: Some(OwnedPlanes {
                y: pack(Plane::Luma),
                u: pack(Plane::Cb),
                v: pack(Plane::Cr),
            }),
            vt_buffer: ptr::null_mut(),
            owned_width: i32::try_from(picture.width_luma()).unwrap_or(0),
            owned_height: i32::try_from(picture.height_luma()).unwrap_or(0),
            owned_format: format,
            owned_pts: pts_ticks.unwrap_or(AV_NOPTS_VALUE),
            owned_colorspace: colorspace,
            owned_color_range: color_range,
            hdr: HdrColor::default(),
            geometry,
        }.in_shown_format())
    }

    fn hevc_emit_ready(&mut self) -> Result<(), String> {
        let (colorspace, color_range, geometry) = (self.native_colorspace, self.native_color_range, self.geometry);
        loop {
            let frame = {
                let Decoder::Hevc(state) = &mut self.decoder else { return Ok(()) };
                let Some((&key, _)) = state.buffer.iter().next() else { break };
                let depth = state.decoder.max_num_reorder_pics().map_or(0, |depth| depth as usize);
                if state.buffer.len() <= depth {
                    break;
                }
                let Some(frame) = state.buffer.remove(&key) else { break };
                frame
            };
            let pts = frame.timestamp;
            let converted = Self::hevc_frame(frame, pts, colorspace, color_range, geometry)?;
            if let Decoder::Hevc(state) = &mut self.decoder {
                state.ready.push_back(converted);
            }
        }
        Ok(())
    }

    fn mjpeg_frame(image: oxideav_mjpeg::JpegImage, pts_ticks: Option<i64>, colorspace: c_int, color_range: c_int, geometry: VideoGeometry) -> Result<VideoFrame, String> {
        use oxideav_mjpeg::{MjpegPixelFormat, MjpegPlane};
        let mut image = image;
        // The rest are layouts that no renderer has, like CMYK.
        if !matches!(image.format, MjpegPixelFormat::YuvJ420P | MjpegPixelFormat::YuvJ422P | MjpegPixelFormat::YuvJ444P
            | MjpegPixelFormat::Gray8 | MjpegPixelFormat::Rgb24)
        {
            image.planes = vec![MjpegPlane::new(image.width as usize * 3, image.to_rgb8())];
            image.format = MjpegPixelFormat::Rgb24;
        }
        let format = match image.format {
            MjpegPixelFormat::YuvJ420P => AV_PIX_FMT_YUVJ420P,
            MjpegPixelFormat::YuvJ422P => AV_PIX_FMT_YUVJ422P,
            MjpegPixelFormat::YuvJ444P => AV_PIX_FMT_YUVJ444P,
            MjpegPixelFormat::Gray8 => AV_PIX_FMT_GRAY8,
            MjpegPixelFormat::Rgb24 => AV_PIX_FMT_RGB24,
            other => return Err(format!("unsupported JPEG pixel format {other:?}")),
        };
        let width = i32::try_from(image.width).unwrap_or(0);
        let height = i32::try_from(image.height).unwrap_or(0);
        let mut packed = [Vec::new(), Vec::new(), Vec::new()];
        for (index, plane) in image.planes.into_iter().enumerate() {
            let Some(slot) = packed.get_mut(index) else { break };
            let (row_bytes, rows) = owned_plane_dims(format, width, height, index)
                .ok_or("unsupported JPEG plane shape")?;
            if row_bytes == 0 {
                continue;
            }
            if plane.stride == row_bytes {
                let mut data = plane.data;
                data.truncate(row_bytes.saturating_mul(rows));
                *slot = data;
            } else {
                for row in 0..rows {
                    let start = row * plane.stride;
                    slot.extend_from_slice(&plane.data[start..start + row_bytes]);
                }
            }
        }
        let (colorspace, color_range) = match image.format {
            MjpegPixelFormat::YuvJ420P | MjpegPixelFormat::YuvJ422P | MjpegPixelFormat::YuvJ444P => {
                (i32::from(image.color.matrix), AVCOL_RANGE_JPEG)
            }
            MjpegPixelFormat::Gray8 => (colorspace, AVCOL_RANGE_JPEG),
            _ => (colorspace, color_range),
        };
        Ok(VideoFrame {
            frame: ptr::null_mut(),
            rav1d: None,
            owned_planes: Some(OwnedPlanes {
                y: std::mem::take(&mut packed[0]),
                u: std::mem::take(&mut packed[1]),
                v: std::mem::take(&mut packed[2]),
            }),
            vt_buffer: ptr::null_mut(),
            owned_width: width,
            owned_height: height,
            owned_format: format,
            owned_pts: pts_ticks.unwrap_or(AV_NOPTS_VALUE),
            owned_colorspace: colorspace,
            owned_color_range: color_range,
            hdr: HdrColor::default(),
            geometry,
        }.in_shown_format())
    }

    fn png_frame(image: oxideav_png::RgbaImage, pts_ticks: Option<i64>, colorspace: c_int, color_range: c_int, geometry: VideoGeometry) -> Result<VideoFrame, String> {
        let width = i32::try_from(image.width).unwrap_or(0);
        let height = i32::try_from(image.height).unwrap_or(0);
        if image.data.len() != (width.max(0) as usize) * (height.max(0) as usize) * 4 {
            return Err("png decoded size mismatch".to_string());
        }
        Ok(VideoFrame {
            frame: ptr::null_mut(),
            rav1d: None,
            owned_planes: Some(OwnedPlanes {
                y: image.data,
                u: Vec::new(),
                v: Vec::new(),
            }),
            vt_buffer: ptr::null_mut(),
            owned_width: width,
            owned_height: height,
            owned_format: AV_PIX_FMT_RGBA,
            owned_pts: pts_ticks.unwrap_or(AV_NOPTS_VALUE),
            owned_colorspace: colorspace,
            owned_color_range: color_range,
            hdr: HdrColor::default(),
            geometry,
        })
    }

    /// Gives the next times to pictures that the decoder has finished, and cuts them to their size.
    fn keep_mpeg4_frames(&mut self, frames: Vec<oxideav_mpeg4video::framestore::DecodedFrame>) -> Result<(), String> {
        let Decoder::Mpeg4(state) = &mut self.decoder else {
            return Err("mpeg4 session missing decoder".to_string());
        };
        if let Some(vol) = state.decoder.vol() {
            let size = (usize::from(vol.width), usize::from(vol.height));
            if state.sizes.first() != Some(&size) {
                state.sizes.insert(0, size);
                state.sizes.truncate(4);
            }
        }
        for decoded in frames {
            if decoded.bits_per_pixel() != 8 {
                return Err(format!("unsupported MPEG-4 bit depth {}", decoded.bits_per_pixel()));
            }
            let pts_ticks = (!state.pts_queue.is_empty()).then(|| state.pts_queue.remove(0));
            // Pictures are made of blocks of 16x16. What goes beyond the size isn't part of the film.
            let (full_width, full_height) = (decoded.width(), decoded.height());
            let is_whole = |&&(width, height): &&(usize, usize)| {
                (width.next_multiple_of(16), height.next_multiple_of(16)) == (full_width, full_height)
            };
            let (width, height) = state.sizes.iter().find(is_whole).copied().unwrap_or((full_width, full_height));
            let cut = |samples: &[u8], stride: usize, width: usize, height: usize| {
                if width == stride {
                    return samples[..stride * height].to_vec();
                }
                samples.chunks_exact(stride).take(height).flat_map(|row| &row[..width]).copied().collect()
            };
            let (half_width, half_height) = (width.div_ceil(2), height.div_ceil(2));
            state.ready.push_back(VideoFrame {
                frame: ptr::null_mut(),
                rav1d: None,
                owned_planes: Some(OwnedPlanes {
                    y: cut(decoded.luma_samples(), full_width, width, height),
                    u: cut(decoded.cb_samples(), full_width / 2, half_width, half_height),
                    v: cut(decoded.cr_samples(), full_width / 2, half_width, half_height),
                }),
                vt_buffer: ptr::null_mut(),
                owned_width: i32::try_from(width).unwrap_or(0),
                owned_height: i32::try_from(height).unwrap_or(0),
                owned_format: AV_PIX_FMT_YUV420P,
                owned_pts: pts_ticks.or_else(|| decoded.pts()).unwrap_or(AV_NOPTS_VALUE),
                owned_colorspace: self.native_colorspace,
                owned_color_range: self.native_color_range,
                hdr: HdrColor::default(),
                geometry: self.geometry,
            });
        }
        Ok(())
    }

    pub fn send_ticks(&mut self, data: &[u8], pts_ticks: Option<i64>) -> Result<bool, String> {
        let is_sent = self.send_to_decoder(data, pts_ticks)?;
        if is_sent {
            self.times.sent(data, pts_ticks);
        }
        Ok(is_sent)
    }

    fn send_to_decoder(&mut self, data: &[u8], pts_ticks: Option<i64>) -> Result<bool, String> {
        self.hdr.read_packet(data);
        if matches!(self.decoder, Decoder::Mpeg4(_)) {
            let frames = {
                let Decoder::Mpeg4(state) = &mut self.decoder else {
                    return Err("mpeg4 session missing decoder".to_string());
                };
                if let Some(pts) = pts_ticks {
                    let at = state.pts_queue.partition_point(|&value| picture_order(value) < picture_order(pts));
                    state.pts_queue.insert(at, pts);
                }
                if state.is_stand_in(data) {
                    return Ok(true);
                }
                state.decoder.decode_with_pts(data, pts_ticks).map_err(|error| {
                    // No picture comes for this time, and a later one must not take it.
                    if let Some(at) = pts_ticks.and_then(|pts| state.pts_queue.iter().position(|&value| value == pts)) {
                        state.pts_queue.remove(at);
                    }
                    format!("mpeg4 decode failed: {error}")
                })?
            };
            self.keep_mpeg4_frames(frames)?;
            return Ok(true);
        }
        if matches!(self.decoder, Decoder::Png { .. }) {
            let image = oxideav_png::decode_rgba8(data).map_err(|error| format!("png decode failed: {error}"))?;
            let frame = Self::png_frame(
                image,
                pts_ticks,
                self.native_colorspace,
                self.native_color_range,
                self.geometry,
            )?;
            if let Decoder::Png { ready } = &mut self.decoder {
                ready.push_back(frame);
            }
            return Ok(true);
        }
        if matches!(self.decoder, Decoder::Mjpeg { .. }) {
            let image = oxideav_mjpeg::decode(data).map_err(|error| format!("mjpeg decode failed: {error}"))?;
            let frame = Self::mjpeg_frame(
                image,
                pts_ticks,
                self.native_colorspace,
                self.native_color_range,
                self.geometry,
            )?;
            if let Decoder::Mjpeg { ready } = &mut self.decoder {
                ready.push_back(frame);
            }
            return Ok(true);
        }
        #[cfg(target_os = "macos")]
        if matches!(self.decoder, Decoder::Vt(_)) {
            let seconds = pts_ticks.map(|ticks| {
                if self.time_base.1 == 0 {
                    0.0
                } else {
                    ticks as f64 * self.time_base.0 as f64 / self.time_base.1 as f64
                }
            });
            {
                let Decoder::Vt(state) = &mut self.decoder else {
                    return Err("vt session missing decoder".to_string());
                };
                let Some(decoder) = state.decoder.as_mut() else {
                    return Err("vt session missing decoder".to_string());
                };
                decoder.send(without_sequence_end(data), seconds)?;
            }
            self.vt_pull()?;
            return Ok(true);
        }
        if matches!(self.decoder, Decoder::Hevc(_)) {
            let taken = {
                let Decoder::Hevc(state) = &mut self.decoder else {
                    return Err("hevc session missing decoder".to_string());
                };
                let annexb = hevc_annexb(data, state.nal_len);
                state
                    .decoder
                    .push_annexb_with_pts(&annexb, pts_ticks)
                    .map_err(|error| format!("hevc decode failed: {error}"))?;
                state.decoder.take_decoded()
            };
            if let Decoder::Hevc(state) = &mut self.decoder {
                for frame in taken.into_iter().filter(|frame| frame.output) {
                    state.buffer.insert((frame.cvs_index, frame.poc), frame);
                }
            }
            self.hevc_emit_ready()?;
            return Ok(true);
        }
        if matches!(self.decoder, Decoder::H264(_)) {
            use oxideav_h264::oxideav_core::{Decoder as _, Packet, TimeBase};
            let time_base = TimeBase::new(i64::from(self.time_base.0), i64::from(self.time_base.1));
            let mut packet = Packet::new(0, time_base, data.to_vec());
            packet.pts = pts_ticks;
            packet.dts = pts_ticks;
            let Decoder::H264(state) = &mut self.decoder else {
                return Err("h264 session missing decoder".to_string());
            };
            return match state.decoder.send_packet(&packet) {
                Ok(()) => Ok(true),
                Err(error) if error.is_starved() || error.is_need_more() => Ok(false),
                Err(error) => Err(format!("h264 send failed: {error}")),
            };
        }
        if matches!(self.decoder, Decoder::Vp9(_)) {
            use oxideav_h264::oxideav_core::{Decoder as _, Packet, TimeBase};
            let time_base = TimeBase::new(i64::from(self.time_base.0), i64::from(self.time_base.1));
            let mut packet = Packet::new(0, time_base, data.to_vec());
            packet.pts = pts_ticks;
            packet.dts = pts_ticks;
            // A keyframe says its colours, and nothing before it does.
            let own = crate::picture::stated("vp9", data);
            self.native_colorspace = own.matrix.unwrap_or(self.native_colorspace);
            self.native_color_range = own.range.unwrap_or(self.native_color_range);
            let Decoder::Vp9(state) = &mut self.decoder else {
                return Err("vp9 session missing decoder".to_string());
            };
            return match state.decoder.send_packet(&packet) {
                Ok(()) => Ok(true),
                Err(error) if error.is_starved() || error.is_need_more() => Ok(false),
                Err(error) => Err(format!("vp9 send failed: {error}")),
            };
        }
        if matches!(self.decoder, Decoder::Rav1d(_)) {
            let Decoder::Rav1d(state) = &mut self.decoder else {
                return Err("rav1d session missing decoder".to_string());
            };
            if state.pending.is_some() {
                match state.decoder.send_pending_data() {
                    Ok(()) => {}
                    Err(rav1d::Rav1dError::TryAgain) => return Ok(false),
                    Err(error) => return Err(format!("rav1d send failed: {error}")),
                }
                let Some((pending_data, pending_pts)) = state.pending.take() else {
                    return Err("rav1d pending packet missing".to_string());
                };
                if pending_data == data && pending_pts == pts_ticks {
                    return Ok(true);
                }
            }
            return match state.decoder.send_data(Box::from(data), None, pts_ticks, None) {
                Ok(()) => Ok(true),
                Err(rav1d::Rav1dError::TryAgain) => {
                    state.pending = Some((data.to_vec(), pts_ticks));
                    Ok(false)
                }
                Err(error) => Err(format!("rav1d send failed: {error}")),
            };
        }
        #[cfg(any(feature = "test-oracle", target_os = "linux"))]
        {
        let context = match &self.decoder {
            Decoder::Lavc { context, .. } => *context,
            _ => return Err("no decoder configured".to_string()),
        };
        if context.is_null() {
            return Err("no decoder configured".to_string());
        }
        // SAFETY: a packet carries one compressed frame.
        let packet = unsafe { av_packet_alloc() };
        if packet.is_null() {
            return Err("av_packet_alloc failed".to_string());
        }
        // SAFETY: the packet buffer holds the copied data.
        let status = unsafe { av_new_packet(packet, data.len() as c_int) };
        if status < 0 {
            // SAFETY: the packet was allocated above.
            unsafe {
                let mut packet = packet;
                av_packet_free(&mut packet);
            }
            return Err(format!("av_new_packet failed: {status}"));
        }
        let pts = pts_ticks.unwrap_or(AV_NOPTS_VALUE);
        // SAFETY: av_new_packet sized the packet buffer to data.len() bytes and
        // the packet is live and exclusively owned until av_packet_free.
        unsafe {
            ptr::copy_nonoverlapping(data.as_ptr(), (*packet).data, data.len());
            (*packet).pts = pts;
            (*packet).dts = pts;
            (*packet).stream_index = self.stream_index as c_int;
            // SAFETY: the context and packet are live; lavc references the packet.
            let status = avcodec_send_packet(context, packet);
            let mut packet = packet;
            av_packet_free(&mut packet);
            if status == AVERROR_EAGAIN {
                return Ok(false);
            }
            if status < 0 {
                return Err(format!("avcodec_send_packet failed: {status}"));
            }
            Ok(true)
        }
        }
        #[cfg(not(any(feature = "test-oracle", target_os = "linux")))]
        Err("no decoder configured".to_string())
    }

    fn rav1d_frame(picture: rav1d::rust_api::Picture, geometry: VideoGeometry) -> Result<VideoFrame, String> {
        use rav1d::rust_api::PixelLayout;
        let format = match (
            picture.pixel_layout(),
            picture.bit_depth(),
            picture.bits_per_component().map_or(8, |bits| bits.0),
        ) {
            (PixelLayout::I420, 8, _) => AV_PIX_FMT_YUV420P,
            (PixelLayout::I422, 8, _) => AV_PIX_FMT_YUV422P,
            (PixelLayout::I444, 8, _) => AV_PIX_FMT_YUV444P,
            (PixelLayout::I400, 8, _) => AV_PIX_FMT_GRAY8,
            (PixelLayout::I420, 10, 10) | (PixelLayout::I420, 16, 10) => AV_PIX_FMT_YUV420P10LE,
            (PixelLayout::I422, 10, 10) | (PixelLayout::I422, 16, 10) => AV_PIX_FMT_YUV422P10LE,
            (PixelLayout::I444, 10, 10) | (PixelLayout::I444, 16, 10) => AV_PIX_FMT_YUV444P10LE,
            (layout, depth, bits) => {
                return Err(format!("unsupported AV1 pixel format {layout:?} depth {depth} bits {bits}"));
            }
        };
        let color_range = match picture.color_range() {
            rav1d::rust_api::pixel::YUVRange::Full => AVCOL_RANGE_JPEG,
            rav1d::rust_api::pixel::YUVRange::Limited => AVCOL_RANGE_MPEG,
        };
        Ok(VideoFrame {
            frame: ptr::null_mut(),
            owned_planes: None,
            vt_buffer: ptr::null_mut(),
            owned_width: i32::try_from(picture.width()).unwrap_or(0),
            owned_height: i32::try_from(picture.height()).unwrap_or(0),
            owned_format: format,
            owned_pts: picture.timestamp().unwrap_or(AV_NOPTS_VALUE),
            owned_colorspace: picture.matrix_coefficients() as c_int,
            owned_color_range: color_range,
            hdr: HdrColor::default(),
            rav1d: Some(picture),
            geometry,
        }.in_shown_format())
    }

    /// A picture of the H.264 or the VP9 decoder. `params` says what this picture is like, also after a change.
    fn described_frame(
        codec: &str,
        frame: oxideav_h264::oxideav_core::VideoFrame,
        params: &Option<oxideav_h264::oxideav_core::CodecParameters>,
        colorspace: c_int,
        color_range: c_int,
        geometry: VideoGeometry,
    ) -> Result<VideoFrame, String> {
        use oxideav_h264::oxideav_core::PixelFormat;
        let params = params.as_ref().ok_or_else(|| format!("{codec} frame without output params"))?;
        let width = i32::try_from(params.width.unwrap_or(0)).unwrap_or(0);
        let height = i32::try_from(params.height.unwrap_or(0)).unwrap_or(0);
        let format = match params.pixel_format {
            Some(PixelFormat::Yuv420P) => AV_PIX_FMT_YUV420P,
            Some(PixelFormat::Yuv422P) => AV_PIX_FMT_YUV422P,
            Some(PixelFormat::Yuv444P) => AV_PIX_FMT_YUV444P,
            Some(PixelFormat::Yuv420P10Le) => AV_PIX_FMT_YUV420P10LE,
            Some(PixelFormat::Yuv422P10Le) => AV_PIX_FMT_YUV422P10LE,
            Some(PixelFormat::Yuv444P10Le) => AV_PIX_FMT_YUV444P10LE,
            Some(PixelFormat::Gray8) => AV_PIX_FMT_GRAY8,
            Some(other) => return Err(format!("unsupported {codec} pixel format {other:?}")),
            None => return Err(format!("unsupported {codec} pixel format")),
        };
        let plane_count = frame.image_plane_count();
        let mut packed = [Vec::new(), Vec::new(), Vec::new()];
        for (index, (slot, plane)) in packed.iter_mut().zip(frame.planes.into_iter().take(plane_count)).enumerate() {
            let (row_bytes, rows) = owned_plane_dims(format, width, height, index)
                .ok_or_else(|| format!("unsupported {codec} plane shape"))?;
            let least = plane.stride.saturating_mul(rows.saturating_sub(1)).saturating_add(row_bytes);
            if plane.stride < row_bytes || plane.data.len() < least {
                return Err(format!("{codec} plane of {} bytes is too small for {width}x{height}", plane.data.len()));
            }
            if plane.stride == row_bytes {
                *slot = plane.data;
                slot.truncate(row_bytes * rows);
            } else {
                for row in plane.data.chunks(plane.stride).take(rows) {
                    slot.extend_from_slice(&row[..row_bytes]);
                }
            }
        }
        Ok(VideoFrame {
            frame: ptr::null_mut(),
            rav1d: None,
            owned_planes: Some(OwnedPlanes {
                y: std::mem::take(&mut packed[0]),
                u: std::mem::take(&mut packed[1]),
                v: std::mem::take(&mut packed[2]),
            }),
            vt_buffer: ptr::null_mut(),
            owned_width: width,
            owned_height: height,
            owned_format: format,
            owned_pts: frame.pts.unwrap_or(AV_NOPTS_VALUE),
            owned_colorspace: colorspace,
            owned_color_range: color_range,
            hdr: HdrColor::default(),
            geometry,
        }.in_shown_format())
    }

    #[cfg(target_os = "macos")]
    fn vt_pull(&mut self) -> Result<(), String> {
        let time_base = self.time_base;
        loop {
            let Decoder::Vt(state) = &mut self.decoder else {
                return Err("vt session missing decoder".to_string());
            };
            let Some(decoder) = state.decoder.as_mut() else {
                return Err("vt session missing decoder".to_string());
            };
            let Some(output) = decoder.receive()? else { break };
            let ticks = output.pts_seconds.map_or(AV_NOPTS_VALUE, |seconds| {
                if time_base.0 == 0 {
                    AV_NOPTS_VALUE
                } else {
                    (seconds * time_base.1 as f64 / time_base.0 as f64).round() as i64
                }
            });
            let seq = state.seq;
            state.seq += 1;
            state.reorder.insert((ticks, seq), output);
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    fn vt_emit_ready(&mut self, flush_all: bool) -> Result<(), String> {
        let (time_base, colorspace, color_range, geometry) =
            (self.time_base, self.native_colorspace, self.native_color_range, self.geometry);
        loop {
            let output = {
                let Decoder::Vt(state) = &mut self.decoder else { return Ok(()) };
                if state.reorder.is_empty() || !(flush_all || state.drained || state.reorder.len() > state.reorder_depth) {
                    break;
                }
                let Some((&key, _)) = state.reorder.iter().next() else { break };
                let Some(output) = state.reorder.remove(&key) else { break };
                output
            };
            let frame = Self::vt_frame(output, time_base, colorspace, color_range, geometry)?;
            if let Decoder::Vt(state) = &mut self.decoder {
                state.ready.push_back(frame);
            }
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    fn vt_frame(output: crate::vt::VtOutput, time_base: (i32, i32), colorspace: c_int, color_range: c_int, geometry: VideoGeometry) -> Result<VideoFrame, String> {
        let buffer = output.buffer;
        let format = match crate::vt::pixel_format_type(buffer) {
            n if n == u32::from_be_bytes(*b"420v") || n == u32::from_be_bytes(*b"420f") => AV_PIX_FMT_NV12,
            n if n == u32::from_be_bytes(*b"x420") || n == u32::from_be_bytes(*b"xf20") => AV_PIX_FMT_P010LE,
            other => {
                crate::vt::release_buffer(buffer);
                return Err(format!("unsupported VideoToolbox pixel format {other:#x}"));
            }
        };
        let pts = output.pts_seconds.map(|seconds| {
            if time_base.0 == 0 {
                AV_NOPTS_VALUE
            } else {
                (seconds * time_base.1 as f64 / time_base.0 as f64).round() as i64
            }
        });
        Ok(VideoFrame {
            frame: ptr::null_mut(),
            rav1d: None,
            owned_planes: None,
            vt_buffer: buffer,
            owned_width: i32::try_from(crate::vt::buffer_width(buffer)).unwrap_or(0),
            owned_height: i32::try_from(crate::vt::buffer_height(buffer)).unwrap_or(0),
            owned_format: format,
            owned_pts: pts.unwrap_or(AV_NOPTS_VALUE),
            owned_colorspace: colorspace,
            owned_color_range: color_range,
            hdr: HdrColor::default(),
            geometry,
        })
    }

    pub fn receive(&mut self) -> Result<Option<VideoFrame>, String> {
        let mut frame = self.receive_decoded()?;
        while frame.as_ref().is_some_and(VideoFrame::is_hidden) {
            frame = self.receive_decoded()?;
        }
        if let Some(frame) = &mut frame {
            frame.hdr = self.hdr.color;
            if self.times.is_needed {
                frame.set_ticks(self.times.take(frame.pts_ticks()));
            }
        }
        Ok(frame)
    }

    fn receive_decoded(&mut self) -> Result<Option<VideoFrame>, String> {
        if let Decoder::Mpeg4(state) = &mut self.decoder {
            return Ok(state.ready.pop_front());
        }
        if let Decoder::Mjpeg { ready } | Decoder::Png { ready } = &mut self.decoder {
            return Ok(ready.pop_front());
        }
        #[cfg(target_os = "macos")]
        if matches!(self.decoder, Decoder::Vt(_)) {
            self.vt_pull()?;
            self.vt_emit_ready(false)?;
            if let Decoder::Vt(state) = &mut self.decoder {
                return Ok(state.ready.pop_front());
            }
        }
        if let Decoder::Hevc(state) = &mut self.decoder {
            return Ok(state.ready.pop_front());
        }
        if let Decoder::H264(state) = &mut self.decoder {
            use oxideav_h264::oxideav_core::{Decoder as _, Frame};
            loop {
                return match state.decoder.receive_frame() {
                    Ok(Frame::Video(frame)) => Ok(Some(Self::described_frame(
                        "H.264",
                        frame,
                        &state.decoder.output_params(),
                        self.native_colorspace,
                        self.native_color_range,
                        self.geometry,
                    )?)),
                    Ok(_) => continue,
                    Err(error) if error.is_eof() || error.is_starved() || error.is_need_more() => Ok(None),
                    Err(error) => Err(format!("h264 receive failed: {error}")),
                };
            }
        }
        if let Decoder::Vp9(state) = &mut self.decoder {
            use oxideav_h264::oxideav_core::{Decoder as _, Frame};
            loop {
                return match state.decoder.receive_frame() {
                    Ok(Frame::Video(frame)) => {
                        let params = state.decoder.output_params();
                        Ok(Some(Self::described_frame(
                            "VP9",
                            frame,
                            &params,
                            self.native_colorspace,
                            self.native_color_range,
                            self.geometry,
                        )?))
                    }
                    Ok(_) => continue,
                    Err(error) if error.is_eof() || error.is_starved() || error.is_need_more() => Ok(None),
                    Err(error) => Err(format!("vp9 receive failed: {error}")),
                };
            }
        }
        if let Decoder::Rav1d(state) = &mut self.decoder {
            return match state.decoder.get_picture() {
                Ok(picture) => {
                    self.hdr.read_av1(&picture);
                    let mut geometry = self.geometry;
                    if let Some(location) = picture.chroma_location() {
                        geometry.chroma_location = location as c_int;
                    }
                    Ok(Some(Self::rav1d_frame(picture, geometry)?))
                }
                Err(rav1d::Rav1dError::TryAgain) => Ok(None),
                Err(error) => Err(format!("rav1d receive failed: {error}")),
            };
        }
        #[cfg(any(feature = "test-oracle", target_os = "linux"))]
        {
        let context = match &self.decoder {
            Decoder::Lavc { context, .. } => *context,
            _ => return Err("no decoder configured".to_string()),
        };
        if context.is_null() {
            return Err("no decoder configured".to_string());
        }
        // SAFETY: a fresh frame receives the decoded output.
        let frame = unsafe { av_frame_alloc() };
        if frame.is_null() {
            return Err("av_frame_alloc failed".to_string());
        }
        // SAFETY: the context and frame are live.
        let status = unsafe { avcodec_receive_frame(context, frame) };
        if status == AVERROR_EAGAIN || status == AVERROR_EOF {
            // SAFETY: nothing was written into the frame.
            unsafe {
                let mut frame = frame;
                av_frame_free(&mut frame);
            }
            return Ok(None);
        }
        if status < 0 {
            // SAFETY: the frame was allocated above.
            unsafe {
                let mut frame = frame;
                av_frame_free(&mut frame);
            }
            return Err(format!("avcodec_receive_frame failed: {status}"));
        }
        let mut geometry = self.geometry;
        // SAFETY: the decoded frame and its side data remain live until the returned frame is dropped.
        unsafe {
            if (*frame).chroma_location != 0 {
                geometry.chroma_location = (*frame).chroma_location;
            }
            if let Some(value) = aspect((*frame).sample_aspect_ratio) {
                geometry.pixel_aspect = value;
            }
            let side = av_frame_get_side_data(frame, 6);
            if !side.is_null()
                && let Some(value) = matrix_rotation((*side).data, (*side).size)
            {
                geometry.rotation = value;
            }
        }
        Ok(Some(VideoFrame::from_av(frame, geometry)))
        }
        #[cfg(not(any(feature = "test-oracle", target_os = "linux")))]
        Err("no decoder configured".to_string())
    }

    pub fn drain(&mut self) -> Result<(), String> {
        if matches!(self.decoder, Decoder::Mpeg4(_)) {
            let frames = {
                let Decoder::Mpeg4(state) = &mut self.decoder else {
                    return Err("mpeg4 session missing decoder".to_string());
                };
                state.decoder.flush()
            };
            self.keep_mpeg4_frames(frames)?;
            return Ok(());
        }
        if matches!(self.decoder, Decoder::Mjpeg { .. } | Decoder::Png { .. }) {
            return Ok(());
        }
        #[cfg(target_os = "macos")]
        if matches!(self.decoder, Decoder::Vt(_)) {
            {
                let Decoder::Vt(state) = &mut self.decoder else {
                    return Err("vt session missing decoder".to_string());
                };
                let Some(decoder) = state.decoder.as_mut() else {
                    return Err("vt session missing decoder".to_string());
                };
                decoder.drain()?;
                state.drained = true;
            }
            // A picture that failed doesn't take those from before it along.
            let pulled = self.vt_pull();
            self.vt_emit_ready(true)?;
            return pulled;
        }
        if matches!(self.decoder, Decoder::Hevc(_)) {
            let taken = {
                let Decoder::Hevc(state) = &mut self.decoder else {
                    return Err("hevc session missing decoder".to_string());
                };
                state.decoder.flush().map_err(|error| format!("hevc drain failed: {error}"))?;
                state.decoder.take_decoded()
            };
            let (colorspace, color_range, geometry) =
                (self.native_colorspace, self.native_color_range, self.geometry);
            if let Decoder::Hevc(state) = &mut self.decoder {
                for frame in taken.into_iter().filter(|frame| frame.output) {
                    state.buffer.insert((frame.cvs_index, frame.poc), frame);
                }
                while let Some((&key, _)) = state.buffer.iter().next() {
                    let Some(frame) = state.buffer.remove(&key) else { break };
                    let pts = frame.timestamp;
                    let converted = Self::hevc_frame(frame, pts, colorspace, color_range, geometry)?;
                    state.ready.push_back(converted);
                }
            }
            return Ok(());
        }
        if let Decoder::H264(state) = &mut self.decoder {
            use oxideav_h264::oxideav_core::Decoder as _;
            return state.decoder.flush().map_err(|error| format!("h264 drain failed: {error}"));
        }
        if let Decoder::Vp9(state) = &mut self.decoder {
            use oxideav_h264::oxideav_core::Decoder as _;
            return state.decoder.flush().map_err(|error| format!("vp9 drain failed: {error}"));
        }
        if matches!(self.decoder, Decoder::Rav1d(_)) {
            return Ok(());
        }
        #[cfg(any(feature = "test-oracle", target_os = "linux"))]
        {
        let context = match &self.decoder {
            Decoder::Lavc { context, .. } => *context,
            _ => return Err("no decoder configured".to_string()),
        };
        if context.is_null() {
            return Err("no decoder configured".to_string());
        }
        // SAFETY: a NULL packet drains the decoder.
        let status = unsafe { avcodec_send_packet(context, ptr::null()) };
        if status < 0 && status != AVERROR_EOF {
            return Err(format!("drain send failed: {status}"));
        }
        }
        Ok(())
    }

    pub fn reset(&mut self) -> Result<(), String> {
        self.times.clear();
        if matches!(self.decoder, Decoder::Mpeg4(_)) {
            let extradata = match &self.decoder {
                Decoder::Mpeg4(state) => state.extradata.clone(),
                _ => Vec::new(),
            };
            return match mpeg4_decoder(&extradata) {
                Ok(fresh) => {
                    if let Decoder::Mpeg4(state) = &mut self.decoder {
                        state.decoder = fresh;
                        state.ready.clear();
                        state.pts_queue.clear();
                        state.ahead = 0;
                        state.sizes.clear();
                    }
                    Ok(())
                }
                Err(error) => {
                    self.decoder = Decoder::None;
                    Err(format!("mpeg4 reset failed: {error}"))
                }
            };
        }
        if let Decoder::Mjpeg { ready } | Decoder::Png { ready } = &mut self.decoder {
            ready.clear();
            return Ok(());
        }
        #[cfg(target_os = "macos")]
        if matches!(self.decoder, Decoder::Vt(_)) {
            let recreated = {
                let Decoder::Vt(state) = &self.decoder else {
                    return Err("no decoder configured".to_string());
                };
                if state.hevc {
                    crate::vt::VtDecoder::new_hevc(&state.extradata, state.ten_bit)
                } else {
                    crate::vt::VtDecoder::new(&state.extradata, state.ten_bit)
                }
            };
            return match recreated {
                Ok(fresh) => {
                    if let Decoder::Vt(state) = &mut self.decoder {
                        state.decoder = Some(fresh);
                        state.drop_waiting();
                        state.ready.clear();
                        state.drained = false;
                        state.seq = 0;
                    }
                    Ok(())
                }
                Err(error) => {
                    self.decoder = Decoder::None;
                    Err(format!("videotoolbox reset failed: {error}"))
                }
            };
        }
        if matches!(self.decoder, Decoder::Hevc(_)) {
            let params = match &self.decoder {
                Decoder::Hevc(state) => state.params.clone(),
                _ => Vec::new(),
            };
            let mut decoder = oxideav_h265::sequence::SequenceDecoder::new();
            decoder.set_threads(thread_count() as usize);
            if decoder.push_annexb(&params).is_ok() {
                if let Decoder::Hevc(state) = &mut self.decoder {
                    state.decoder = decoder;
                    state.buffer.clear();
                    state.ready.clear();
                }
                return Ok(());
            }
            self.decoder = Decoder::None;
            return Err("hevc reset failed: parameter sets rejected".to_string());
        }
        if matches!(self.decoder, Decoder::H264(_)) {
            let extradata = match &self.decoder {
                Decoder::H264(state) => state.extradata.clone(),
                _ => Vec::new(),
            };
            return match h264_decoder(&extradata) {
                Ok(fresh) => {
                    if let Decoder::H264(state) = &mut self.decoder {
                        state.decoder = fresh;
                    }
                    Ok(())
                }
                Err(error) => {
                    self.decoder = Decoder::None;
                    Err(format!("h264 reset failed: {error}"))
                }
            };
        }
        if let Decoder::Vp9(state) = &mut self.decoder {
            state.decoder = vp9_decoder();
            return Ok(());
        }
        if matches!(self.decoder, Decoder::Rav1d(_)) {
            return match rav1d_decoder() {
                Ok(fresh) => {
                    if let Decoder::Rav1d(state) = &mut self.decoder {
                        state.decoder = fresh;
                        state.pending = None;
                    }
                    Ok(())
                }
                Err(error) => {
                    self.decoder = Decoder::None;
                    Err(format!("rav1d reset failed: {error}"))
                }
            };
        }
        #[cfg(any(feature = "test-oracle", target_os = "linux"))]
        if let Decoder::Lavc { context, .. } = &self.decoder {
            if context.is_null() {
                return Err("no decoder configured".to_string());
            }
            // SAFETY: the context is live.
            unsafe { avcodec_flush_buffers(*context) };
            return Ok(());
        }
        Err("no decoder configured".to_string())
    }

    pub fn seek_seconds(&mut self, seconds: f64) -> Result<(), String> {
        self.session
            .as_mut()
            .ok_or_else(|| "no owned session".to_string())?
            .seek_seconds(seconds)
            .map_err(|err| err.to_string())?;
        self.reset()?;
        Ok(())
    }

    pub fn pump(&mut self) -> Result<PumpResult, String> {
        loop {
            let packet = self
                .session
                .as_mut()
                .ok_or_else(|| "no owned session".to_string())?
                .read_packet();
            match packet {
                Ok(packet) => {
                    if packet.stream_index != self.stream_index {
                        continue;
                    }
                    if !self.send(&packet.data, packet.pts_seconds)? {
                        continue;
                    }
                    if let Some(frame) = self.receive()? {
                        return Ok(PumpResult::Frame(frame));
                    }
                    return Ok(PumpResult::NeedMore);
                }
                Err(crate::MediaError::Eof) => {
                    self.drain()?;
                    if let Some(frame) = self.receive()? {
                        return Ok(PumpResult::Frame(frame));
                    }
                    return Ok(PumpResult::Ended);
                }
                Err(err) => return Err(err.to_string()),
            }
        }
    }

    pub fn drain_all(&mut self) -> Result<Vec<VideoFrame>, String> {
        let mut frames = Vec::new();
        loop {
            match self.pump()? {
                PumpResult::Frame(frame) => frames.push(frame),
                PumpResult::NeedMore => {}
                PumpResult::Ended => break,
            }
        }
        Ok(frames)
    }
}

#[derive(Debug)]
pub enum PumpResult {
    Frame(VideoFrame),
    NeedMore,
    Ended,
}

impl Drop for VideoSession {
    fn drop(&mut self) {
        #[cfg(any(feature = "test-oracle", target_os = "linux"))]
        if let Decoder::Lavc { context, wanted } = &self.decoder {
            if !context.is_null() {
                // SAFETY: the context was opened here; free_context releases the
                // hardware device reference lavc owns.
                unsafe {
                    let mut context = *context;
                    avcodec_free_context(&mut context);
                }
            }
            if !wanted.is_null() {
                // SAFETY: the box was created at open and outlives decoding.
                unsafe {
                    drop(Box::from_raw(*wanted));
                }
            }
        }
    }
}

fn check_dimensions(info: &StreamInfo) -> Result<(), String> {
    if info.width <= 0 || info.height <= 0 {
        return Err("video stream has no dimensions".to_string());
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn render_node_present() -> bool {
    std::fs::read_dir("/dev/dri")
        .map(|entries| {
            entries.filter_map(|entry| entry.ok()).any(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("renderD")
            })
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{VideoLight, AVCOL_TRC_SMPTE2084};
    use std::path::PathBuf;

    /// Samples of colour at the left, in ffmpeg's numbers.
    const LEFT: c_int = 1;

    #[test]
    fn stream_and_decoded_frame_preserve_anamorphic_rotation() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/geometry-rotated.mp4");
        let path = path.to_str().unwrap();
        let media = MediaSession::open(path).unwrap();
        let stream = media.streams().into_iter().find(|s| s.kind == StreamKind::Video).unwrap();
        assert_eq!((stream.width, stream.height), (64, 32));
        let expected = VideoGeometry { pixel_aspect: 2.0, rotation: 270, chroma_location: LEFT };
        assert_eq!(media.video_geometry(stream.index), expected);
        let mut decoder = VideoSession::open(path, stream.index, HwRequest::None).unwrap();
        loop {
            match decoder.pump().unwrap() {
                PumpResult::Frame(frame) => { assert_eq!(frame.geometry(), expected); break; }
                PumpResult::NeedMore => (),
                PumpResult::Ended => panic!("no decoded frame"),
            }
        }
    }

    /// The colours are the range, the matrix, the primaries and the transfer.
    #[test]
    fn pictures_have_the_colours_and_the_shape_that_the_file_says() {
        const HD_FULL: [c_int; 4] = [AVCOL_RANGE_JPEG, AVCOL_SPC_BT709, 1, 1];
        const HDR: [c_int; 4] = [AVCOL_RANGE_MPEG, AVCOL_SPC_BT2020_NCL, 9, 16];
        const UNKNOWN: [c_int; 4] = [AVCOL_RANGE_UNSPECIFIED, AVCOL_SPC_UNSPECIFIED, 2, 2];
        // The colours of the MP4, and two atoms of the same length that are cut short.
        const COLR: &[u8] = b"\0\0\0\x13colrnclx\0\x01\0\x01\0\x01\x80";
        const CUT_COLR: &[u8] = b"\0\0\0\x0acolrnc\0\0\0\x09pasp\0";
        // The file, what to put in place of what (`none` is a name that no reader knows), the colours, the shape
        // of a pixel, and the rotation.
        type Case = (&'static str, &'static [u8], &'static [u8], [c_int; 4], (i32, i32), u16);
        let cases: [Case; 12] = [
            ("picture-h264.avi", b"", b"", HD_FULL, (4, 3), 0),
            ("picture-h264.avi", b"vprp", b"none", HD_FULL, (4, 3), 0),
            ("picture-hevc.mp4", b"", b"", HDR, (4, 3), 0),
            ("picture-hevc.mp4", b"colr", b"none", HDR, (4, 3), 0),
            ("picture-mpeg4.mp4", b"", b"", HD_FULL, (4, 3), 0),
            ("picture-mpeg4.mp4", b"colr", b"none", UNKNOWN, (4, 3), 0),
            ("picture-mpeg4.mp4", COLR, CUT_COLR, UNKNOWN, (4, 3), 0),
            ("picture-mpeg4.mkv", b"", b"", HD_FULL, (4, 3), 270),
            // A matrix of nine bytes, which takes in the primaries and the range.
            ("picture-mpeg4.mkv", b"\x55\xb1\x81", b"\x55\xb1\x89", [0, 2, 2, 1], (4, 3), 270),
            ("picture-mpeg4.avi", b"", b"", UNKNOWN, (4, 3), 0),
            ("picture-mpeg4.avi", b"vprp", b"none", UNKNOWN, (4, 3), 0),
            ("picture-vp9.webm", b"", b"", [AVCOL_RANGE_JPEG, AVCOL_SPC_BT2020_NCL, 2, 2], (4, 3), 0),
        ];
        for (at, (name, old, new, colors, shape, rotation)) in cases.into_iter().enumerate() {
            let mut bytes = std::fs::read(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).expect("a fixture");
            if !old.is_empty() {
                let found = bytes.windows(old.len()).position(|part| part == old).expect("the old bytes");
                bytes[found..found + old.len()].copy_from_slice(new);
            }
            let path = std::env::temp_dir().join(format!("picture-{}-{at}-{name}", std::process::id()));
            std::fs::write(&path, bytes).expect("a file");
            let path = path.to_str().expect("a path");

            let streams = MediaSession::open(path).expect("opens").streams();
            let stream = streams.iter().find(|stream| stream.kind == StreamKind::Video).expect("a video stream");
            let stated = [stream.color_range, stream.color_space, stream.color_primaries, stream.color_trc];
            assert_eq!(stated, colors, "case {at}, {name}");
            assert_eq!(stream.sample_aspect_ratio, shape, "case {at}, {name}");

            let mut decoder = VideoSession::open(path, stream.index, HwRequest::None).expect("a decoder");
            let frame = decoder.drain_all().expect("decodes").into_iter().next().expect("a picture");
            assert_eq!([frame.color_range(), frame.color_space()], colors[..2], "case {at}, {name}");
            let pixel_aspect = f64::from(shape.0) / f64::from(shape.1);
            let chroma_location = if name.contains("vp9") { 0 } else { LEFT };
            assert_eq!(frame.geometry(), VideoGeometry { pixel_aspect, rotation, chroma_location }, "case {at}, {name}");
            let _ = std::fs::remove_file(path);
        }
    }

    #[test]
    fn hdr_films_have_the_light_that_the_file_says() {
        let all = VideoLight {
            primaries: [[0.68, 0.32], [0.265, 0.69], [0.15, 0.06], [0.3127, 0.329]],
            min_luminance: 0.005,
            max_luminance: 1000.0,
            max_content: 1000.0,
            max_average: 400.0,
        };
        let no_display = VideoLight { max_content: 1000.0, max_average: 400.0, ..VideoLight::default() };
        let no_content = VideoLight { max_content: 0.0, max_average: 0.0, ..all };
        // The message about the display in the first packet and in the settings, and a message about nothing.
        const PACKET: &[u8] = b"\0\0\x1e\x4e\x01\x89";
        const NO_PACKET: &[u8] = b"\0\0\x1e\x4e\x01\x88";
        const SETTINGS: &[u8] = b"\x80\0\x1e\x4e\x01\x89";
        const NO_SETTINGS: &[u8] = b"\x80\0\x1e\x4e\x01\x88";
        // The start of the atom about the display, and two atoms of the same length where it is cut short.
        const MDCV: &[u8] = b"\0\0\0\x20mdcv\x33\xc2\x86\xc4\x1d\x4c\x0b\xb8";
        const CUT_MDCV: &[u8] = b"\0\0\0\x0cmdcv\x33\xc2\x86\xc4\0\0\0\x14";
        // The file, what to put in place of what, how often that is there, and the light.
        type Case = (&'static str, &'static [u8], &'static [u8], usize, VideoLight);
        let cases: [Case; 15] = [
            ("hdr-hevc-sei.mp4", b"", b"", 0, all),
            ("hdr-hevc-sei.mp4", PACKET, NO_PACKET, 1, all),
            ("hdr-hevc-sei.mp4", SETTINGS, NO_SETTINGS, 1, all),
            ("hdr-hevc-sei.mp4", b"\x4e\x01\x89", b"\x4e\x01\x88", 2, no_display),
            ("hdr-hevc.mp4", b"", b"", 0, all),
            ("hdr-hevc.mp4", b"mdcv", b"none", 1, no_display),
            ("hdr-hevc.mp4", b"clli", b"none", 1, no_content),
            ("hdr-hevc.mp4", MDCV, CUT_MDCV, 1, no_display),
            ("hdr-vp9.mp4", b"", b"", 0, all),
            ("hdr-vp9.mp4", b"SmDm", b"none", 1, no_display),
            ("hdr-vp9.mp4", b"CoLL", b"none", 1, no_content),
            ("hdr-hevc.mkv", b"", b"", 0, all),
            // An element that no reader knows.
            ("hdr-hevc.mkv", b"\x55\xd0", b"\x55\xdf", 1, no_display),
            ("hdr-av1.mkv", b"", b"", 0, all),
            ("picture-hevc.mp4", b"", b"", 0, VideoLight::default()),
        ];
        let values = |light: VideoLight| {
            let display = [light.min_luminance, light.max_luminance, light.max_content, light.max_average];
            light.primaries.into_iter().flatten().chain(display).collect::<Vec<_>>()
        };
        for (at, (name, old, new, times, light)) in cases.into_iter().enumerate() {
            let mut bytes = std::fs::read(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).expect("a fixture");
            let places: Vec<usize> = (0..bytes.len()).filter(|&at| !old.is_empty() && bytes[at..].starts_with(old)).collect();
            assert_eq!(places.len(), times, "case {at}, {name}");
            for place in places {
                bytes[place..place + old.len()].copy_from_slice(new);
            }
            let path = std::env::temp_dir().join(format!("hdr-{}-{at}-{name}", std::process::id()));
            std::fs::write(&path, bytes).expect("a file");
            let mut decoder = VideoSession::open(&path, 0, HwRequest::None).expect("a decoder");
            let frames = decoder.drain_all().expect("decodes");
            assert!(!frames.is_empty(), "case {at}, {name}");
            for frame in frames {
                let hdr = frame.hdr().expect("high dynamic range");
                assert_eq!((hdr.primaries, hdr.transfer), (9, AVCOL_TRC_SMPTE2084), "case {at}, {name}");
                let is_near = values(hdr.light).into_iter().zip(values(light)).all(|(seen, wanted)| (seen - wanted).abs() < 0.0001);
                assert!(is_near, "case {at}, {name}: {:?}", hdr.light);
            }
            let _ = std::fs::remove_file(path);
        }
    }

    #[test]
    fn samples_of_colour_lie_where_the_film_says() {
        const TOP_LEFT: c_int = 3;
        for (name, location) in [
            ("chroma-h264.mp4", TOP_LEFT), ("chroma-hevc.mp4", TOP_LEFT), ("chroma-av1.mp4", TOP_LEFT),
            // Films that don't say it.
            ("picture-h264.avi", LEFT), ("picture-hevc.mp4", LEFT), ("picture-mpeg4.mp4", LEFT),
            ("av1.mp4", 0), ("vp9.mp4", 0),
        ] {
            let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
            let frames = VideoSession::open(path, 0, HwRequest::None).expect("a decoder").drain_all().expect("decodes");
            assert!(!frames.is_empty(), "{name}");
            for frame in frames {
                assert_eq!(frame.geometry().chroma_location, location, "{name}");
            }
        }
    }

    #[test]
    fn only_films_with_high_dynamic_range_are_shown_as_such() {
        for name in ["picture-h264.avi", "picture-mpeg4.mp4", "picture-mpeg4.mkv", "picture-vp9.webm", "av1.mp4"] {
            let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
            let frames = VideoSession::open(path, 0, HwRequest::None).expect("a decoder").drain_all().expect("decodes");
            assert!(frames.iter().all(|frame| frame.hdr().is_none()), "{name}");
        }
    }

    /// Both are red on the left and blue on the right. One is stored without colour, and one as green, blue and red.
    #[test]
    fn films_without_colour_and_in_rgb_look_right() {
        for (name, left, right) in [
            ("picture-gray.mp4", [96; 3], [66; 3]),
            ("picture-rgb.mp4", [230, 40, 30], [20, 60, 220]),
        ] {
            let mut decoder = VideoSession::open(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR")), 0, HwRequest::None).expect("a decoder");
            let frame = decoder.drain_all().expect("decodes").into_iter().next().expect("a picture");
            assert!([AV_PIX_FMT_YUV420P, AV_PIX_FMT_RGB24].contains(&frame.format()), "{name}");
            let pixels = frame.to_rgb24(32, 32).expect("a layout that can be shown");
            for (x, wanted) in [(8, left), (24, right)] {
                let seen = &pixels[(16 * 32 + x) * 3..][..3];
                let is_near = seen.iter().zip(wanted).all(|(seen, wanted): (&u8, u8)| seen.abs_diff(wanted) <= 4);
                assert!(is_near, "{name}: {seen:?} is not {wanted:?}");
            }
        }
    }

    /// Unlike for H.264, the type of the sample entry alone says what these are.
    #[test]
    fn av1_vp9_and_motion_jpeg_in_an_mp4_have_all_their_pictures() {
        for (name, codec) in [("av1.mp4", "av1"), ("vp9.mp4", "vp9"), ("jpeg.mov", "mjpeg"), ("jpeg.mp4", "mjpeg")] {
            let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
            let streams = MediaSession::open(&path).expect("opens").streams();
            let stream = streams.iter().find(|stream| stream.kind == StreamKind::Video).expect("a video stream");
            assert_eq!(stream.codec_name, codec, "{name}");

            let mut decoder = VideoSession::open(&path, stream.index, HwRequest::None).expect("a decoder");
            let mut num_frames = 0;
            loop {
                match decoder.pump().expect("decodes") {
                    PumpResult::Frame(frame) => {
                        assert_eq!((frame.width(), frame.height()), (stream.width, stream.height), "{name}");
                        num_frames += 1;
                    }
                    PumpResult::NeedMore => (),
                    PumpResult::Ended => break,
                }
            }
            assert_eq!(num_frames, 5, "{name}");
        }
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

    fn video_index(path: &str) -> usize {
        MediaSession::open(path)
            .expect("fixture opens")
            .streams()
            .into_iter()
            .find(|stream| stream.kind == StreamKind::Video)
            .expect("video stream")
            .index
    }

    fn open_sw(name: &str) -> VideoSession {
        let path = fixture(name);
        let index = video_index(&path);
        VideoSession::open(&path, index, HwRequest::None).expect("decoder opens")
    }

    #[test]
    fn video_sessions_never_decode_audio() {
        let path = fixture("h264.mp4");
        let audio = MediaSession::open(&path)
            .expect("fixture opens")
            .streams()
            .into_iter()
            .find(|stream| stream.kind == StreamKind::Audio)
            .expect("audio stream")
            .index;
        assert!(VideoSession::open(&path, audio, HwRequest::None).is_err());
        for name in ["aac", "mp3", "mp2", "opus", "vorbis", "flac", "alac", "ac3", "wmav2", "pcm_s16le"] {
            assert!(codec_id_for_name(name).is_err(), "{name} maps to an FFmpeg decoder");
        }
    }

    fn pix_name(format: c_int) -> String {
        // SAFETY: the name table is static for the linked libavutil.
        let pointer = unsafe { av_get_pix_fmt_name(format) };
        if pointer.is_null() {
            return String::new();
        }
        unsafe { std::ffi::CStr::from_ptr(pointer) }
            .to_string_lossy()
            .into_owned()
    }

    fn hw_type_id(name: &str) -> c_int {
        let name = CString::new(name).unwrap();
        // SAFETY: the type table is static for the linked libavutil.
        unsafe { av_hwdevice_find_type_by_name(name.as_ptr()) }
    }

    fn color_name(space: c_int, range: c_int) -> (String, String) {
        // SAFETY: the name tables are static for the linked libavutil.
        let space_ptr = unsafe { av_color_space_name(space) };
        let range_ptr = unsafe { av_color_range_name(range) };
        let name = |pointer: *const std::ffi::c_char| {
            if pointer.is_null() {
                return String::new();
            }
            unsafe { std::ffi::CStr::from_ptr(pointer) }
                .to_string_lossy()
                .into_owned()
        };
        (name(space_ptr), name(range_ptr))
    }

    #[test]
    fn pixfmt_constants_match_linked_library() {
        assert_eq!(pix_name(AV_PIX_FMT_YUV420P), "yuv420p");
        assert_eq!(pix_name(AV_PIX_FMT_YUV420P10LE), "yuv420p10le");
        assert_eq!(pix_name(AV_PIX_FMT_P010LE), "p010le");
        assert_eq!(pix_name(AV_PIX_FMT_YUV422P10LE), "yuv422p10le");
        assert_eq!(pix_name(AV_PIX_FMT_YUV444P10LE), "yuv444p10le");
        assert_eq!(pix_name(AV_PIX_FMT_YUV422P), "yuv422p");
        assert_eq!(pix_name(AV_PIX_FMT_YUV444P), "yuv444p");
        assert_eq!(pix_name(AV_PIX_FMT_NV12), "nv12");
        assert_eq!(pix_name(AV_PIX_FMT_NV21), "nv21");
        assert_eq!(pix_name(AV_PIX_FMT_RGB24), "rgb24");
        assert_eq!(pix_name(AV_PIX_FMT_RGBA), "rgba");
        assert_eq!(pix_name(AV_PIX_FMT_GRAY8), "gray");
        assert_eq!(pix_name(AV_PIX_FMT_VAAPI), "vaapi");
        assert_eq!(pix_name(AV_PIX_FMT_VIDEOTOOLBOX), "videotoolbox_vld");
    }

    #[test]
    fn unsupported_video_codec_is_an_explicit_error() {
        let err = codec_id_for_name("ffv1").expect_err("ffv1 must be rejected");
        assert_eq!(err, "unsupported video codec 'ffv1'");
    }

    #[test]
    fn color_constants_match_linked_library() {
        assert_eq!(
            color_name(AVCOL_SPC_BT709, AVCOL_RANGE_MPEG),
            ("bt709".to_string(), "tv".to_string())
        );
        assert_eq!(
            color_name(AVCOL_SPC_BT470BG, AVCOL_RANGE_JPEG),
            ("bt470bg".to_string(), "pc".to_string())
        );
        assert_eq!(
            color_name(AVCOL_SPC_SMPTE170M, AVCOL_RANGE_UNSPECIFIED),
            ("smpte170m".to_string(), "unknown".to_string())
        );
        assert_eq!(
            color_name(AVCOL_SPC_BT2020_NCL, AVCOL_RANGE_MPEG),
            ("bt2020nc".to_string(), "tv".to_string())
        );
        assert_eq!(
            color_name(AVCOL_SPC_UNSPECIFIED, AVCOL_RANGE_UNSPECIFIED),
            ("unknown".to_string(), "unknown".to_string())
        );
    }

    #[test]
    fn hwdevice_constants_match_linked_library() {
        assert_eq!(hw_type_id("vaapi"), AV_HWDEVICE_TYPE_VAAPI);
        assert_eq!(hw_type_id("videotoolbox"), AV_HWDEVICE_TYPE_VIDEOTOOLBOX);
    }

    #[test]
    fn codec_id_constants_match_descriptors() {
        let cases = [
            ("mpeg4", AV_CODEC_ID_MPEG4),
            ("h264", AV_CODEC_ID_H264),
            ("hevc", AV_CODEC_ID_HEVC),
            ("vp9", AV_CODEC_ID_VP9),
            ("av1", AV_CODEC_ID_AV1),
        ];
        for (name, id) in cases {
            // SAFETY: the descriptor table is static for the linked libavcodec.
            let descriptor = unsafe { avcodec_descriptor_get(id) };
            assert!(!descriptor.is_null(), "{name}: no descriptor for {id}");
            // SAFETY: the descriptor is valid.
            let found = unsafe { std::ffi::CStr::from_ptr((*descriptor).name) }
                .to_string_lossy();
            assert_eq!(found, name, "codec id {id}");
        }
    }

    #[test]
    fn avcodec_major_matches_pin() {
        let version = unsafe { avcodec_version() };
        assert_eq!((version >> 16) & 0xff, AVCODEC_VERSION_MAJOR);
    }

    #[test]
    fn decodes_h264_to_software_frames() {
        let mut session = open_sw("h264.mp4");
        let frames = session.drain_all().expect("drain works");
        assert!((60..=90).contains(&frames.len()), "got {}", frames.len());
        let mut last_ticks = i64::MIN;
        for frame in &frames {
            assert_eq!((frame.width(), frame.height()), (320, 240));
            assert_eq!(frame.format(), AV_PIX_FMT_YUV420P);
            assert!(!frame.is_hardware());
            assert_eq!(frame.color_space(), AVCOL_SPC_UNSPECIFIED);
            assert_eq!(frame.color_range(), AVCOL_RANGE_UNSPECIFIED);
            assert!(frame.best_effort_ticks() >= last_ticks);
            last_ticks = frame.best_effort_ticks();
            let (y, y_stride) = frame.plane(0).expect("luma plane");
            assert!(y_stride >= 320, "stride {y_stride}");
            assert_eq!(y.len(), y_stride * 240);
            let (u, u_stride) = frame.plane(1).expect("chroma plane");
            assert!(u_stride >= 160, "stride {u_stride}");
            assert_eq!(u.len(), u_stride * 120);
            assert!(frame.native_handle().is_none());
        }
        assert!(last_ticks > 0);
    }


    fn trimmed_planes(frame: &VideoFrame) -> Vec<Vec<u8>> {
        let (width, height) = (frame.width().max(0) as usize, frame.height().max(0) as usize);
        let (bytes, chroma_width, chroma_height) = match frame.format() {
            AV_PIX_FMT_YUV420P | AV_PIX_FMT_YUVJ420P => (1, width.div_ceil(2), height.div_ceil(2)),
            AV_PIX_FMT_YUV420P10LE => (2, width.div_ceil(2), height.div_ceil(2)),
            AV_PIX_FMT_YUV422P => (1, width.div_ceil(2), height),
            AV_PIX_FMT_YUV422P10LE => (2, width.div_ceil(2), height),
            AV_PIX_FMT_YUV444P => (1, width, height),
            AV_PIX_FMT_YUV444P10LE => (2, width, height),
            _ => panic!("unexpected format {}", frame.format()),
        };
        let dims = [(width, height), (chroma_width, chroma_height), (chroma_width, chroma_height)];
        let mut planes = Vec::new();
        for (index, (plane_width, plane_height)) in dims.iter().enumerate() {
            let (data, stride) = frame.plane(index).expect("plane");
            let mut trimmed = Vec::with_capacity(plane_width * plane_height * bytes);
            for row in 0..*plane_height {
                let start = row * stride;
                trimmed.extend_from_slice(&data[start..start + plane_width * bytes]);
            }
            planes.push(trimmed);
        }
        planes
    }

    fn decode_forced(name: &str, allow_native: bool) -> Vec<VideoFrame> {
        decode_loop(name, HwRequest::None, allow_native)
    }

    fn decode_loop(name: &str, hw: HwRequest, allow_native: bool) -> Vec<VideoFrame> {
        decode_path(&fixture(name), hw, allow_native).0
    }

    fn decode_path(path: &str, hw: HwRequest, allow_native: bool) -> (Vec<VideoFrame>, String) {
        let mut media = MediaSession::open(path).expect("fixture opens");
        let info = media
            .streams()
            .into_iter()
            .find(|stream| stream.kind == StreamKind::Video)
            .expect("video stream");
        let index = info.index;
        let geometry = media.video_geometry(index);
        let mut session = VideoSession::open_decoder_choice(None, index, &info, hw, geometry, allow_native)
            .expect("decoder opens");
        let mut frames = Vec::new();
        loop {
            match media.read_packet() {
                Ok(packet) => {
                    if packet.stream_index != index {
                        continue;
                    }
                    let mut sent = session.send_ticks(&packet.data, packet.pts_ticks).expect("send");
                    while !sent {
                        match session.receive().expect("receive") {
                            Some(frame) => frames.push(frame),
                            None => panic!("decoder stalled"),
                        }
                        sent = session.send_ticks(&packet.data, packet.pts_ticks).expect("resend");
                    }
                }
                Err(crate::MediaError::Eof) => {
                    session.drain().expect("drain");
                    break;
                }
                Err(error) => panic!("read packet: {error}"),
            }
            while let Some(frame) = session.receive().expect("harvest") {
                frames.push(frame);
            }
        }
        while let Some(frame) = session.receive().expect("final harvest") {
            frames.push(frame);
        }
        (frames, info.codec_name)
    }

    #[test]
    #[ignore = "conformance sweep: run scripts/gen-conformance.sh first, then cargo test -p player-media conformance_sweep --features test-oracle -- --ignored --nocapture"]
    fn conformance_sweep() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .expect("workspace root");
        let dir = root.join(".work/conformance");
        let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)
            .unwrap_or_else(|error| panic!("conformance dir {}: {error} (run scripts/gen-conformance.sh)", dir.display()))
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| matches!(path.extension().and_then(|ext| ext.to_str()), Some("mp4" | "mkv" | "webm" | "avi")))
            .collect();
        files.sort();
        assert!(!files.is_empty(), "no conformance fixtures in {}", dir.display());
        for path in files {
            let path_text = path.to_str().expect("utf8 path");
            let (reference, codec) = decode_path(path_text, HwRequest::None, false);
            let (candidate, _) = decode_path(path_text, HwRequest::None, true);
            assert!(!reference.is_empty(), "{}: reference frames", path.display());
            assert_eq!(candidate.len(), reference.len(), "{}: frame count", path.display());
            let mut max_delta = 0u8;
            for (index, (got, want)) in candidate.iter().zip(reference.iter()).enumerate() {
                assert_eq!(got.width(), want.width(), "{}", path.display());
                assert_eq!(got.height(), want.height(), "{}", path.display());
                assert_eq!(got.format(), want.format(), "{} format at {}", path.display(), want.best_effort_ticks());
                let ticks_match = got.best_effort_ticks() == want.best_effort_ticks()
                    || (codec == "mpeg4" && index > 0 && got.best_effort_ticks() + 1 == want.best_effort_ticks())
                    || (codec == "mpeg4" && index + 1 == reference.len() && want.best_effort_ticks() + 1 == got.best_effort_ticks());
                assert!(ticks_match, "{} ticks", path.display());
                let got_planes = trimmed_planes(got);
                let want_planes = trimmed_planes(want);
                assert_eq!(got_planes.len(), want_planes.len(), "{} plane count", path.display());
                for (a, b) in got_planes.iter().zip(want_planes.iter()) {
                    assert_eq!(a.len(), b.len(), "{} plane size", path.display());
                    for (x, y) in a.iter().zip(b.iter()) {
                        max_delta = max_delta.max(x.abs_diff(*y));
                    }
                }
            }
            let tolerance = if codec == "mpeg4" { 2 } else { 0 };
            assert!(
                max_delta <= tolerance,
                "{} codec {codec}: max plane delta {max_delta} exceeds {tolerance}",
                path.display()
            );
            println!("CONFORMANCE {} codec={codec} frames={} max_delta={max_delta}", path.display(), reference.len());
        }
    }

    #[test]
    fn rav1d_matches_dav1d_on_av1_fixture() {
        let reference = decode_forced("av1.webm", false);
        let candidate = decode_forced("av1.webm", true);
        assert!(!reference.is_empty(), "reference frames");
        assert_eq!(candidate.len(), reference.len(), "frame count");
        for (got, want) in candidate.iter().zip(reference.iter()) {
            assert_eq!(got.width(), want.width());
            assert_eq!(got.height(), want.height());
            assert_eq!(got.format(), want.format());
            assert_eq!(got.best_effort_ticks(), want.best_effort_ticks());
            assert_eq!(got.color_space(), want.color_space());
            assert_eq!(got.color_range(), want.color_range());
            assert_eq!(trimmed_planes(got), trimmed_planes(want), "frame planes at ticks {}", want.best_effort_ticks());
        }
    }


    #[test]
    fn vp9_matches_libvpx_on_vp9_fixture() {
        let reference = decode_forced("vp9.webm", false);
        let candidate = decode_forced("vp9.webm", true);
        assert!(!reference.is_empty(), "reference frames");
        assert_eq!(candidate.len(), reference.len(), "frame count");
        for (got, want) in candidate.iter().zip(reference.iter()) {
            assert_eq!(got.width(), want.width());
            assert_eq!(got.height(), want.height());
            assert_eq!(got.format(), want.format());
            assert_eq!(got.best_effort_ticks(), want.best_effort_ticks());
            assert_eq!(trimmed_planes(got), trimmed_planes(want), "frame planes at ticks {}", want.best_effort_ticks());
        }
    }


    #[test]
    fn h264_matches_libavcodec_on_h264_fixture() {
        let reference = decode_forced("h264.mp4", false);
        let candidate = decode_forced("h264.mp4", true);
        assert!(!reference.is_empty(), "reference frames");
        assert_eq!(candidate.len(), reference.len(), "frame count");
        for (got, want) in candidate.iter().zip(reference.iter()) {
            assert_eq!(got.width(), want.width());
            assert_eq!(got.height(), want.height());
            assert_eq!(got.format(), want.format());
            assert_eq!(got.best_effort_ticks(), want.best_effort_ticks());
            assert_eq!(trimmed_planes(got), trimmed_planes(want), "frame planes at ticks {}", want.best_effort_ticks());
        }
    }


    #[test]
    fn hevc_output_is_complete_for_duplicate_and_missing_timestamps() {
        let collect = |mode: &str| -> Vec<VideoFrame> {
            let path = fixture("hevc.mkv");
            let mut session = MediaSession::open(&path).expect("fixture opens");
            let info = session
                .streams()
                .into_iter()
                .find(|stream| stream.kind == StreamKind::Video)
                .expect("video stream");
            let geometry = session.video_geometry(info.index);
            let mut packets = Vec::new();
            loop {
                match session.read_packet() {
                    Ok(packet) => {
                        if packet.stream_index == info.index {
                            packets.push(packet);
                        }
                    }
                    Err(crate::MediaError::Eof) => break,
                    Err(error) => panic!("read packet: {error}"),
                }
            }
            let mut decoder = VideoSession::open_decoder_choice(
                None,
                info.index,
                &info,
                HwRequest::None,
                geometry,
                true,
            )
            .expect("decoder opens");
            let mut frames = Vec::new();
            for packet in &packets {
                let pts = match mode {
                    "duplicate" => Some(7),
                    "missing" => None,
                    _ => packet.pts_ticks,
                };
                assert!(decoder.send_ticks(&packet.data, pts).expect("send"));
                while let Some(frame) = decoder.receive().expect("receive") {
                    frames.push(frame);
                }
            }
            decoder.drain().expect("drain");
            while let Some(frame) = decoder.receive().expect("receive") {
                frames.push(frame);
            }
            frames
        };
        let reference_count = collect("real").len();
        assert!(reference_count > 0, "reference frames emitted");
        let duplicates = collect("duplicate");
        assert_eq!(duplicates.len(), reference_count, "duplicate timestamps keep every frame");
        assert!(
            duplicates.iter().all(|frame| frame.best_effort_ticks() == 7),
            "every frame consumes exactly one duplicate timestamp"
        );
        assert_eq!(collect("missing").len(), reference_count, "missing timestamps keep every frame");
    }

    #[test]
    fn reset_then_decode_matches_fresh_decode() {
        for name in ["h264.mp4", "hevc.mkv", "vp9.webm", "mpeg4.avi"] {
            let decode_all = |with_reset_first: bool| -> Vec<Vec<Vec<u8>>> {
                let path = fixture(name);
                let mut session = MediaSession::open(&path).expect("fixture opens");
                let info = session
                    .streams()
                    .into_iter()
                    .find(|stream| stream.kind == StreamKind::Video)
                    .expect("video stream");
                let geometry = session.video_geometry(info.index);
                let mut packets = Vec::new();
                loop {
                    match session.read_packet() {
                        Ok(packet) => {
                            if packet.stream_index == info.index {
                                packets.push(packet);
                            }
                        }
                        Err(crate::MediaError::Eof) => break,
                        Err(error) => panic!("read packet: {error}"),
                    }
                }
                let mut decoder = VideoSession::open_decoder_choice(
                    None,
                    info.index,
                    &info,
                    HwRequest::None,
                    geometry,
                    true,
                )
                .expect("decoder opens");
                if with_reset_first {
                    decoder.reset().expect("reset succeeds");
                }
                let mut planes = Vec::new();
                for packet in &packets {
                    let mut sent = decoder.send_ticks(&packet.data, packet.pts_ticks).expect("send");
                    while !sent {
                        if let Some(frame) = decoder.receive().expect("receive") {
                            planes.push(trimmed_planes(&frame));
                        }
                        sent = decoder.send_ticks(&packet.data, packet.pts_ticks).expect("resend");
                    }
                    while let Some(frame) = decoder.receive().expect("harvest") {
                        planes.push(trimmed_planes(&frame));
                    }
                }
                decoder.drain().expect("drain");
                while let Some(frame) = decoder.receive().expect("final harvest") {
                    planes.push(trimmed_planes(&frame));
                }
                planes
            };
            assert_eq!(
                decode_all(true),
                decode_all(false),
                "{name}: decode after reset matches fresh decode"
            );
        }
    }

    #[test]
    fn hevc_missing_first_pts_does_not_shift_other_timestamps() {
        let reference = decode_forced("hevc.mkv", true);
        assert!(!reference.is_empty(), "reference frames");
        let path = fixture("hevc.mkv");
        let mut media = MediaSession::open(&path).expect("fixture opens");
        let info = media
            .streams()
            .into_iter()
            .find(|stream| stream.kind == StreamKind::Video)
            .expect("video stream");
        let index = info.index;
        let geometry = media.video_geometry(index);
        let mut session = VideoSession::open_decoder_choice(None, index, &info, HwRequest::None, geometry, true)
            .expect("decoder opens");
        let mut frames = Vec::new();
        let mut dropped = false;
        loop {
            match media.read_packet() {
                Ok(packet) => {
                    if packet.stream_index != index {
                        continue;
                    }
                    let pts = if dropped { packet.pts_ticks } else { dropped = true; None };
                    let mut sent = session.send_ticks(&packet.data, pts).expect("send");
                    while !sent {
                        match session.receive().expect("receive") {
                            Some(frame) => frames.push(frame),
                            None => panic!("decoder stalled"),
                        }
                        sent = session.send_ticks(&packet.data, pts).expect("resend");
                    }
                }
                Err(crate::MediaError::Eof) => {
                    session.drain().expect("drain");
                    break;
                }
                Err(error) => panic!("read packet: {error}"),
            }
            while let Some(frame) = session.receive().expect("harvest") {
                frames.push(frame);
            }
        }
        while let Some(frame) = session.receive().expect("final harvest") {
            frames.push(frame);
        }
        assert_eq!(frames.len(), reference.len(), "frame count");
        assert_eq!(frames[0].best_effort_ticks(), AV_NOPTS_VALUE, "first picture fed without pts stays untimestamped");
        for (got, want) in frames.iter().skip(1).zip(reference.iter().skip(1)) {
            assert_eq!(got.best_effort_ticks(), want.best_effort_ticks(), "later timestamps unshifted");
        }
    }

    #[test]
    fn hevc_matches_libavcodec_on_hevc_fixture() {
        let reference = decode_forced("hevc.mkv", false);
        let candidate = decode_forced("hevc.mkv", true);
        assert!(!reference.is_empty(), "reference frames");
        assert_eq!(candidate.len(), reference.len(), "frame count");
        for (got, want) in candidate.iter().zip(reference.iter()) {
            assert_eq!(got.width(), want.width());
            assert_eq!(got.height(), want.height());
            assert_eq!(got.format(), want.format());
            assert_eq!(got.best_effort_ticks(), want.best_effort_ticks());
            assert_eq!(trimmed_planes(got), trimmed_planes(want), "frame planes at ticks {}", want.best_effort_ticks());
        }
    }


    #[test]
    fn mpeg4_decoder_rejects_invalid_extradata() {
        let mut garbage = vec![0u8, 0, 1, 0x20];
        garbage.extend(std::iter::repeat_n(0xFFu8, 64));
        assert!(mpeg4_decoder(&garbage).is_err(), "invalid VOL header must fail priming");
        assert!(mpeg4_decoder(&[]).is_ok(), "empty extradata needs no priming");
    }

    /// Puts B-frames into the packet of the picture before them. An empty picture takes the packet that is left over.
    #[test]
    fn mpeg4_with_packed_b_frames_gives_each_picture_once() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/b-frames.avi");
        let packets: Vec<Vec<u8>> = {
            let mut session = MediaSession::open(path).expect("opens");
            std::iter::from_fn(|| session.read_packet().ok()).map(|packet| packet.data.to_vec()).collect()
        };
        assert_eq!(packets.len(), 25);
        let is_b = |data: &[u8]| {
            let at = data.windows(4).position(|word| word == [0, 0, 1, 0xb6]).expect("a picture");
            data[at + 4] >> 6 == 0b10
        };
        let empty = [0, 0, 1, 0xb6, 0b0101_0000, 0b1000_1111];
        let mut packed: Vec<Vec<u8>> = Vec::new();
        let mut follows = packets.iter().peekable();
        while let Some(packet) = follows.next() {
            let Some(first) = follows.next_if(|next| is_b(next)) else {
                packed.push(packet.clone());
                continue;
            };
            packed.push([packet.as_slice(), first].concat());
            while let Some(next) = follows.next_if(|next| is_b(next)) {
                packed.push(next.clone());
            }
            packed.push(empty.to_vec());
        }
        assert_eq!(packed.len(), 25);
        assert_eq!(packed.iter().filter(|packet| **packet == empty).count(), 8);

        let mut session = VideoSession::open(path, 0, HwRequest::None).expect("opens");
        let mut decode = |packets: &[Vec<u8>], first: i64| {
            session.reset().expect("resets");
            let mut pictures = Vec::new();
            let mut take = |session: &mut VideoSession| {
                while let Some(frame) = session.receive().expect("a picture") {
                    pictures.push((frame.pts_ticks(), trimmed_planes(&frame)));
                }
            };
            for (at, data) in (first..).zip(packets) {
                // A B-frame can lack the picture before it after a seek.
                let _ = session.send_ticks(data, Some(at));
                take(&mut session);
            }
            session.drain().expect("drains");
            take(&mut session);
            pictures
        };
        let plain = decode(&packets, 0);
        assert_eq!(plain.iter().map(|(at, _)| *at).collect::<Vec<_>>(), (0..25).collect::<Vec<_>>());
        assert!(decode(&packed, 0) == plain, "the same pictures at the same times");
        // The second I-frame is in the 14th packet.
        let after_seek = decode(&packed[13..], 13);
        let at = after_seek.iter().map(|(at, _)| *at).collect::<Vec<_>>();
        assert!(at.is_sorted_by(|a, b| a < b) && at.len() >= 10, "{at:?}");
        assert!(after_seek[after_seek.len() - 9..] == plain[16..], "the same pictures after a seek: {at:?}");
    }

    /// The decoder still holds pictures of the old size when the first one of the new size comes.
    #[test]
    fn a_film_can_change_its_size() {
        for name in ["size-changes-h264.mkv", "size-changes-mpeg4.mkv"] {
            let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name);
            let mut session = MediaSession::open(&path).expect("opens");
            let mut video = VideoSession::open(&path, 0, HwRequest::None).expect("opens");
            let mut pictures = Vec::new();
            let mut take = |video: &mut VideoSession| {
                while let Some(frame) = video.receive().unwrap_or_else(|error| panic!("{name}: {error}")) {
                    let bytes: usize = trimmed_planes(&frame).iter().map(Vec::len).sum();
                    pictures.push((frame.pts_ticks(), frame.width(), frame.height(), bytes));
                }
            };
            for at in 0..24 {
                let packet = session.read_packet().expect("a packet");
                video.send_ticks(&packet.data, packet.pts_ticks).unwrap_or_else(|error| panic!("{name}, {at}: {error}"));
                take(&mut video);
            }
            video.drain().expect("drains");
            take(&mut video);
            let small = |at| (at, 64, 48, 64 * 48 * 3 / 2);
            let large = |at| (at, 96, 54, 96 * 54 * 3 / 2);
            let expected: Vec<_> = (0..24).map(|at| if (8..16).contains(&at) { large(at * 100) } else { small(at * 100) }).collect();
            assert_eq!(pictures, expected, "{name}");
        }
    }

    /// Each of the two clips has settings of its own, which are not in its pictures.
    #[test]
    fn a_film_can_be_joined_from_clips_with_other_settings() {
        for name in ["two-settings-h264.mp4", "two-settings-hevc.mp4", "two-settings-fragments.mp4"] {
            let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name);
            let mut session = MediaSession::open(&path).expect("opens");
            let mut video = VideoSession::open(&path, 0, HwRequest::None).expect("opens");
            let mut pictures = |from: Option<f64>, is_new: bool| {
                if let Some(from) = from {
                    session.seek_seconds(from).expect("seeks");
                    video.reset().expect("resets");
                }
                if is_new {
                    video = VideoSession::open(&path, 0, HwRequest::None).expect("opens");
                }
                let mut pictures = Vec::new();
                let mut take = |video: &mut VideoSession| {
                    while let Some(frame) = video.receive().unwrap_or_else(|error| panic!("{name}: {error}")) {
                        pictures.push((frame.pts_ticks(), frame.width(), frame.height(), trimmed_planes(&frame)));
                    }
                };
                while let Ok(packet) = session.read_packet() {
                    video.send_ticks(&packet.data, packet.pts_ticks).unwrap_or_else(|error| panic!("{name}: {error}"));
                    take(&mut video);
                }
                video.drain().expect("drains");
                take(&mut video);
                pictures
            };
            let all = pictures(None, false);
            let sizes: Vec<_> = all.iter().map(|(_, width, height, _)| (*width, *height)).collect();
            assert_eq!(sizes, [vec![(64, 48); 8], vec![(96, 54); 8]].concat(), "{name}");
            assert!(all.is_sorted_by(|a, b| a.0 < b.0), "{name}");
            for is_new in [false, true] {
                for (from, first) in [(1.2, 8), (1.5, 8), (0.3, 0), (0.0, 0)] {
                    assert!(pictures(Some(from), is_new) == all[first..], "{name}: the same pictures from {from}");
                }
            }
            let mut packet = |from: f64| {
                session.seek_seconds(from).expect("seeks");
                session.read_packet().expect("a packet").data
            };
            assert!(packet(1.2) == packet(1.2), "{name}: a second seek gives the settings too");
        }
    }

    /// The edit list has the parts from 0.5 to 1.4 s, from 2.6 to 3.2 s after a gap of 0.3 s, and from 0.1 to 0.4 s. The
    /// second picture of the film is a bit brighter than the first one, and so on.
    #[test]
    fn a_film_that_was_cut_shows_and_plays_its_parts() {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/cut.mov");
        let open = |path: &Path| {
            (MediaSession::open(path).expect("opens"), VideoSession::open(path, 0, HwRequest::None).expect("opens"))
        };
        // The same media with a single part. The media starts later than at 0, because of the B-frames and of what the
        // encoder of the sound added.
        let open_part = |name: &str, from: u32, len: u32| {
            let mut bytes = std::fs::read(&fixture).expect("fixture reads");
            let lists: Vec<_> = bytes.windows(4).enumerate().filter(|(_, word)| word == b"elst").map(|(at, _)| at + 8).collect();
            assert_eq!(lists.len(), 2);
            for (at, (scale, start)) in lists.into_iter().zip([(10_240, 2048), (32_000, 1024)]) {
                assert_eq!(bytes[at..at + 4], 4u32.to_be_bytes());
                bytes[at..at + 12].copy_from_slice(&[1, len, from * scale / 1000 + start].map(u32::to_be_bytes).concat());
            }
            let path = std::env::temp_dir().join(format!("play-cut-{}-{name}.mov", std::process::id()));
            std::fs::write(&path, bytes).expect("writes");
            let opened = open(&path);
            std::fs::remove_file(&path).expect("cleans up");
            opened
        };
        // Each picture as its number in the whole film, and each packet of sound, both with their times.
        type Played = (Vec<(i32, i32)>, Vec<(f64, f64, Vec<u8>)>);
        let played = |(session, video): &mut (MediaSession, VideoSession), from: Option<f64>| -> Played {
            if let Some(from) = from {
                session.seek_seconds(from).expect("seeks");
                video.reset().expect("resets");
            }
            let (mut pictures, mut sound) = (Vec::new(), Vec::new());
            let mut take = |video: &mut VideoSession| {
                let (num, den) = video.time_base();
                while let Some(frame) = video.receive().expect("a picture") {
                    let time = frame.best_effort_ticks() as f64 * f64::from(num) / f64::from(den);
                    let brightness = f64::from(trimmed_planes(&frame)[0][0]);
                    pictures.push(((time * 10.0).round() as i32, ((brightness - 30.0) / 5.0).round() as i32));
                }
            };
            while let Ok(packet) = session.read_packet() {
                if packet.stream_index == 0 {
                    video.send_ticks(&packet.data, packet.pts_ticks).expect("decodes");
                    take(video);
                } else if packet.duration_ticks > Some(0) {
                    sound.push((packet.pts_seconds.expect("a time"), packet.duration_seconds.expect("a length"), packet.data));
                }
            }
            video.drain().expect("drains");
            take(video);
            (pictures, sound)
        };

        let mut cut = open(&fixture);
        let (pictures, sound) = played(&mut cut, None);
        let expected: Vec<_> = (0..9).map(|at| (at, at + 5)).chain((12..18).map(|at| (at, at + 14))).chain((18..21).map(|at| (at, at - 17))).collect();
        assert_eq!(pictures, expected);
        let length = cut.0.streams()[0].duration_seconds.expect("a length");
        assert!((length - 2.1).abs() < 0.01, "{length}");

        let (whole, whole_sound) = played(&mut open_part("whole", 0, 4000), None);
        assert_eq!(whole, (0..40).map(|at| (at, at)).collect::<Vec<_>>());
        let mut end = 0.0;
        for (time, length, data) in &sound {
            let is_after_gap = (1.15..1.25).contains(time) && end < 0.95;
            assert!(is_after_gap || (time - end).abs() < 0.001, "{time} follows {end}");
            end = time + length;
            // A packet has 32 ms of sound, and the nearest one is taken. Those at the cuts can belong to either part. The
            // first one lacks its start, and the last one its end.
            let near = [(0.0..0.9, 0.5), (1.2..1.8, 1.4), (1.8..2.1, -1.7)].iter().any(|(part, shift)| {
                (part.start - 0.017..part.end + 0.017).contains(time)
                    && whole_sound.iter().any(|(at, len, whole)| {
                        whole == data && ((time + shift - at).abs() < 0.017 || (time + length + shift - at - len).abs() < 0.017)
                    })
            });
            assert!(near, "the sound at {time}");
        }
        assert!((end - 2.1).abs() < 0.001, "{end}");

        // A film without its start and its end.
        let mut middle = open_part("middle", 500, 900);
        let (pictures, sound) = played(&mut middle, None);
        assert_eq!(pictures, expected[..9]);
        let (time, length, _) = sound.last().expect("has sound");
        assert!((time + length - 0.9).abs() < 0.001 && sound[0].0 == 0.0, "{time} {length}");
        assert_eq!(middle.0.streams()[0].duration_seconds.map(|length| (length * 1000.0).round()), Some(900.0));

        // A jump lands in the right part.
        for (from, first) in [(1.95, 15), (1.5, 9), (0.7, 5), (0.1, 0)] {
            let (pictures, sound) = played(&mut cut, Some(from));
            assert_eq!(pictures, expected[first..], "from {from}");
            assert!(sound[0].0 <= from && sound[0].0 > from - 0.1, "from {from}: {}", sound[0].0);
        }
    }

    /// Writes one H.264 unit, bit by bit.
    #[derive(Default)]
    struct Unit(Vec<bool>);

    impl Unit {
        fn bits(mut self, count: u32, value: u32) -> Self {
            self.0.extend((0..count).rev().map(|at| value >> at & 1 == 1));
            self
        }

        /// Numbers in Exp-Golomb code.
        fn codes(self, values: &[u32]) -> Self {
            values.iter().fold(self, |unit, value| {
                let length = (value + 1).ilog2();
                unit.bits(length, 0).bits(length + 1, value + 1)
            })
        }

        fn align(mut self) -> Self {
            self.0.resize(self.0.len().next_multiple_of(8), false);
            self
        }

        /// With its length in front, as in an MKV.
        fn finish(self, kind: u8) -> Vec<u8> {
            let bits = self.bits(1, 1).align().0;
            let mut unit = vec![kind];
            for byte in bits.chunks_exact(8).map(|bits| bits.iter().fold(0, |byte, bit| byte << 1 | u8::from(*bit))) {
                if byte <= 3 && unit.ends_with(&[0, 0]) {
                    unit.push(3);
                }
                unit.push(byte);
            }
            [&u32::try_from(unit.len()).unwrap().to_be_bytes(), unit.as_slice()].concat()
        }
    }

    /// The film is 16x32 and coded in fields of 16x16. Its samples are stored as they are.
    #[test]
    fn a_field_without_its_partner_is_a_whole_picture() {
        let settings = Unit::default().bits(24, 0x4d_00_1e).codes(&[0, 0, 0, 4, 2]).bits(1, 0).codes(&[0, 0]).bits(5, 0b00100);
        let more_settings = Unit::default().codes(&[0, 0]).bits(2, 0).codes(&[0, 0, 0]).bits(3, 0).codes(&[0, 0, 0]).bits(3, 0b100);
        let start = [settings.finish(0x67), more_settings.finish(0x68)].concat();
        let field = |frame: u32, bottom: u32, is_first: bool| {
            let mut unit = Unit::default().codes(&[0, 7, 0]).bits(4, frame).bits(2, 0b10 | bottom);
            if is_first {
                unit = unit.codes(&[0]);
            }
            unit = unit.bits(8, 2 * frame + bottom).bits(if is_first { 2 } else { 1 }, 0).codes(&[0, 1, 25]).align();
            let luma = 40 + 10 * frame + 100 * bottom;
            unit = (0..256).fold(unit, |unit, _| unit.bits(8, luma));
            unit = (0..128).fold(unit, |unit, _| unit.bits(8, 128));
            unit.finish(if is_first { 0x65 } else { 0x61 })
        };
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/size-changes-h264.mkv");
        let mut video = VideoSession::open(&path, 0, HwRequest::None).expect("opens");
        for (name, lone) in [("none", 9), ("at the start", 0), ("in the middle", 3), ("at the end", 5)] {
            for only in [0, 1] {
                video.reset().expect("resets");
                let mut pictures = Vec::new();
                let mut take = |video: &mut VideoSession| {
                    while let Some(frame) = video.receive().unwrap_or_else(|error| panic!("{name}: {error}")) {
                        let luma = trimmed_planes(&frame).swap_remove(0);
                        let rows: Vec<u8> = luma.chunks_exact(16).map(|row| row[0]).collect();
                        assert!(rows.chunks_exact(2).all(|pair| pair == &rows[..2]), "{name}: {rows:?}");
                        pictures.push((frame.pts_ticks(), frame.width(), rows.len(), rows[0], rows[1]));
                    }
                };
                let mut data = start.clone();
                for frame in 0..6 {
                    let fields = if frame == lone { only..=only } else { 0..=1 };
                    for (at, bottom) in fields.enumerate() {
                        data.extend(field(frame, bottom, frame == 0 && at == 0));
                    }
                    video.send_ticks(&std::mem::take(&mut data), Some(i64::from(frame))).expect("decodes");
                    take(&mut video);
                }
                video.drain().expect("drains");
                take(&mut video);
                let expected: Vec<_> = (0..6u8).map(|frame| {
                    let (top, bottom) = (40 + 10 * frame, 140 + 10 * frame);
                    let (even, odd) = match (u32::from(frame) == lone, only) {
                        (false, _) => (top, bottom),
                        (true, 0) => (top, top),
                        (true, _) => (bottom, bottom),
                    };
                    (i64::from(frame), 16, 32, even, odd)
                }).collect();
                assert_eq!(pictures, expected, "{name}, field {only}");
            }
        }
    }

    /// Where two clips are joined, two pictures that depend on nothing can follow each other with the same number. New
    /// settings are not for the picture before them.
    #[test]
    fn pictures_with_the_same_number_are_not_one() {
        let settings = |height: u32| {
            Unit::default().bits(24, 0x4d_00_1e).codes(&[0, 0, 0, 4, 2]).bits(1, 0).codes(&[0, height - 1]).bits(4, 0b1100).finish(0x67)
        };
        let more_settings = Unit::default().codes(&[0, 0]).bits(2, 0).codes(&[0, 0, 0]).bits(3, 0).codes(&[0, 0, 0]).bits(3, 0b100);
        let more_settings = more_settings.finish(0x68);
        let picture = |height: u32, luma: u32| {
            let mut unit = Unit::default().codes(&[0, 7, 0]).bits(4, 0).codes(&[0]).bits(8, 0).bits(2, 0).codes(&[0, 1]);
            for _ in 0..height {
                unit = unit.codes(&[25]).align();
                unit = (0..256).fold(unit, |unit, _| unit.bits(8, luma));
                unit = (0..128).fold(unit, |unit, _| unit.bits(8, 128));
            }
            unit.finish(0x65)
        };
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/size-changes-h264.mkv");
        let mut video = VideoSession::open(&path, 0, HwRequest::None).expect("opens");
        let packets = [
            [settings(1), more_settings.clone(), picture(1, 40)].concat(),
            picture(1, 60),
            [settings(2), more_settings, picture(2, 80)].concat(),
            picture(2, 100),
        ];
        let mut pictures = Vec::new();
        let mut take = |video: &mut VideoSession| {
            while let Some(frame) = video.receive().expect("a picture") {
                let luma = trimmed_planes(&frame).swap_remove(0);
                assert!(luma.iter().all(|sample| *sample == luma[0]), "{luma:?}");
                pictures.push((frame.pts_ticks(), frame.height(), luma[0]));
            }
        };
        for (at, packet) in (0..).zip(&packets) {
            video.send_ticks(packet, Some(at)).expect("decodes");
            take(&mut video);
        }
        video.drain().expect("drains");
        take(&mut video);
        assert_eq!(pictures, [(0, 16, 40), (1, 16, 60), (2, 32, 80), (3, 32, 100)]);
    }

    /// The times in an AVI count the packets, which are in the order of decoding. Each picture is brighter than the one
    /// before it.
    #[test]
    fn h264_pictures_of_an_avi_are_shown_in_their_order() {
        for name in ["h264-b-frames.avi", "h264-settings-in-header.avi"] {
            let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name);
            let mut session = MediaSession::open(&path).expect("opens");
            let mut video = VideoSession::open(&path, 0, HwRequest::None).expect("opens");
            let mut pictures = |from: Option<f64>| {
                if let Some(from) = from {
                    session.seek_seconds(from).expect("seeks");
                    video.reset().expect("resets");
                }
                let mut pictures = Vec::new();
                let mut take = |video: &mut VideoSession| {
                    let (num, den) = video.time_base();
                    while let Some(frame) = video.receive().unwrap_or_else(|error| panic!("{name}: {error}")) {
                        let time = frame.best_effort_ticks() as f64 * f64::from(num) / f64::from(den);
                        let brightness = f64::from(trimmed_planes(&frame)[0][0]);
                        pictures.push(((time * 10.0).round() as i32, ((brightness - 30.0) / 10.0).round() as i32));
                    }
                };
                while let Ok(packet) = session.read_packet() {
                    if !packet.data.is_empty() {
                        video.send_ticks(&packet.data, packet.pts_ticks).unwrap_or_else(|error| panic!("{name}: {error}"));
                        take(&mut video);
                    }
                }
                video.drain().expect("drains");
                take(&mut video);
                pictures
            };
            let expected: Vec<_> = (0..20).map(|at| (at, at)).collect();
            assert_eq!(pictures(None), expected, "{name}");
            assert_eq!(pictures(Some(1.2)), expected[10..], "{name}");
            assert_eq!(pictures(Some(0.3)), expected, "{name}");
        }
    }

    #[test]
    fn a_lost_picture_does_not_move_the_ones_after_it() {
        let info = StreamInfo { codec_name: "h264".to_string(), times_count_packets: true, ..StreamInfo::default() };
        let mut times = ShownTimes::of(&info);
        let (start, p_frame, b_frame, none) =
            ([0, 0, 1, 0x65, 0x88], [0, 0, 1, 0x41, 0x9a], [0, 0, 1, 0x01, 0x9e], [0x7f]);
        // A long film has a P-frame and the three B-frames before it again and again. The packets of these are in
        // another order: the second one is a reference of the others.
        let mut pictures = Vec::new();
        times.sent(&start, Some(0));
        pictures.push((times.take(0), 0));
        for first in (1..800).step_by(4) {
            // The decoder gives the pictures once it has the next P-frame.
            for at in if first == 1 { 0..5 } else { 1..5 } {
                times.sent(if at % 4 == 0 { &p_frame } else { &b_frame }, Some(first + at));
            }
            for (at, shown) in [(2, 0), (1, 1), (3, 2), (0, 3)] {
                // These are lost: two B-frames of one group, a P-frame, and the last B-frame of a group.
                if ![122, 123, 517, 700].contains(&(first + at)) {
                    pictures.push((times.take(first + at), first + shown));
                }
            }
        }
        assert_eq!(pictures.len(), 797);
        assert!(pictures.is_sorted_by(|a, b| a.0 < b.0), "{pictures:?}");
        let moved: Vec<_> = pictures.iter().filter(|(time, right)| time != right).copied().collect();
        assert_eq!(moved, [(121, 123), (520, 521), (521, 522), (522, 523)]);

        // A packet has no picture. Then the film goes on elsewhere.
        times.clear();
        for (at, data) in (0..).zip([&start[..], &none, &p_frame, &b_frame]) {
            times.sent(data, Some(at));
        }
        assert_eq!([0, 3, 2].map(|at| times.take(at)), [0, 2, 3]);
        times.sent(&start, Some(40));
        times.clear();
        times.sent(&start, Some(20));
        assert_eq!(times.take(20), 20);
        // The times of an MKV are those at which its pictures are shown.
        let mut times = ShownTimes::of(&StreamInfo { times_count_packets: false, ..info });
        times.sent(&start, Some(5));
        assert!(!times.is_needed && times.free.is_empty());
    }

    /// The film is 50x38, in blocks that make 64x48. It is dark on the left and bright on the right.
    #[test]
    fn mpeg4_pictures_end_where_the_film_does() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/odd-size.avi");
        let mut session = MediaSession::open(path).expect("opens");
        let mut video = VideoSession::open(path, 0, HwRequest::None).expect("opens");
        video.send_ticks(&session.read_packet().expect("a packet").data, Some(0)).expect("decodes");
        video.drain().expect("drains");
        let frame = video.receive().expect("a picture").expect("a picture");
        assert_eq!((frame.width(), frame.height()), (50, 38));
        let sizes: Vec<_> = trimmed_planes(&frame).iter().map(Vec::len).collect();
        assert_eq!(sizes, [50 * 38, 25 * 19, 25 * 19]);
        for (plane, width, colors) in [(0, 50, [50, 200]), (1, 25, [60, 190])] {
            for row in trimmed_planes(&frame)[plane].chunks_exact(width) {
                let edges = [row[0], row[width - 1]];
                assert!(edges.iter().zip(colors).all(|(got, want): (&u8, u8)| got.abs_diff(want) <= 5), "{edges:?}");
            }
        }
    }

    #[test]
    fn mpeg4_matches_libavcodec_within_idct_tolerance_on_mpeg4_fixture() {
        let reference = decode_forced("mpeg4.avi", false);
        let candidate = decode_forced("mpeg4.avi", true);
        assert!(!reference.is_empty(), "reference frames");
        assert_eq!(candidate.len(), reference.len(), "frame count");
        for (got, want) in candidate.iter().zip(reference.iter()) {
            assert_eq!(got.width(), want.width());
            assert_eq!(got.height(), want.height());
            assert_eq!(got.format(), want.format());
            assert_eq!(got.best_effort_ticks(), want.best_effort_ticks());
            let (got_planes, want_planes) = (trimmed_planes(got), trimmed_planes(want));
            let mut max_delta = 0u8;
            for (a, b) in got_planes.iter().zip(want_planes.iter()) {
                assert_eq!(a.len(), b.len(), "plane size");
                for (x, y) in a.iter().zip(b.iter()) {
                    max_delta = max_delta.max(x.abs_diff(*y));
                }
            }
            assert!(max_delta <= 2, "MPEG-4 planes within Annex A IDCT tolerance (got {max_delta}) at ticks {}", want.best_effort_ticks());
        }
    }

    #[test]
    #[ignore = "benchmark: run with cargo test --release -p player-media decode_throughput_bench -- --ignored --nocapture"]
    fn decode_throughput_bench() {
        fn run_once(path: &std::path::Path, allow_native: bool) -> (usize, f64, String, i32, i32) {
            let mut media = MediaSession::open(path.to_str().expect("utf8 path")).expect("bench fixture opens");
            let info = media
                .streams()
                .into_iter()
                .find(|stream| stream.kind == StreamKind::Video && !stream.attached)
                .expect("bench video stream");
            let index = info.index;
            let geometry = media.video_geometry(index);
            let codec = info.codec_name.clone();
            let mut session =
                VideoSession::open_decoder_choice(None, index, &info, HwRequest::None, geometry, allow_native)
                    .expect("decoder opens");
            let mut frames = 0usize;
            let start = std::time::Instant::now();
            loop {
                match media.read_packet() {
                    Ok(packet) => {
                        if packet.stream_index != index {
                            continue;
                        }
                        let mut sent = session.send_ticks(&packet.data, packet.pts_ticks).expect("send");
                        while !sent {
                            match session.receive().expect("receive") {
                                Some(_frame) => frames += 1,
                                None => panic!("decoder stalled"),
                            }
                            sent = session.send_ticks(&packet.data, packet.pts_ticks).expect("resend");
                        }
                    }
                    Err(crate::MediaError::Eof) => {
                        session.drain().expect("drain");
                        break;
                    }
                    Err(error) => panic!("read packet: {error}"),
                }
                while let Some(_frame) = session.receive().expect("harvest") {
                    frames += 1;
                }
            }
            while let Some(_frame) = session.receive().expect("final harvest") {
                frames += 1;
            }
            (frames, start.elapsed().as_secs_f64(), codec, info.width, info.height)
        }
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let files: Vec<std::path::PathBuf> = match std::env::var("BENCH_PATH") {
            Ok(path) => vec![std::path::PathBuf::from(path)],
            Err(_) => [
                ".work/fixtures/bench/video-1080p.mp4",
                ".work/fixtures/bench/video-4k.mp4",
                ".work/fixtures/bench/hevc-1080p.mkv",
                ".work/fixtures/bench/hevc-main10-4k.mkv",
                ".work/fixtures/bench/vp9-1080p.webm",
                ".work/fixtures/bench/av1-1080p.mkv",
            ]
            .iter()
            .map(|rel| root.join(rel))
            .collect(),
        };
        let runs: usize = std::env::var("BENCH_RUNS").ok().and_then(|v| v.parse().ok()).unwrap_or(3);
        let require = std::env::var_os("BENCH_REQUIRE").is_some_and(|value| value != "0");
        for path in &files {
            if !path.is_file() {
                if require {
                    panic!("BENCH_REQUIRE set but fixture is missing: {}", path.display());
                }
                println!("BENCH skip missing {}", path.display());
                continue;
            }
            let size = std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
            let mut sides: [(Vec<f64>, usize, String, i32, i32); 2] =
                [(Vec::new(), 0, String::new(), 0, 0), (Vec::new(), 0, String::new(), 0, 0)];
            let rust_only = std::env::var_os("BENCH_RUST_ONLY").is_some_and(|value| value != "0");
            let lavc_only = std::env::var_os("BENCH_LAVC_ONLY").is_some_and(|value| value != "0");
            for round in 0..runs {
                let order: [bool; 2] = if rust_only {
                    [true, true]
                } else if lavc_only {
                    [false, false]
                } else if round % 2 == 0 {
                    [true, false]
                } else {
                    [false, true]
                };
                for allow_native in order {
                    let side = usize::from(!allow_native);
                    let (count, elapsed, name, width, height) = run_once(path, allow_native);
                    assert!(count > 0, "bench decoded no frames from {}", path.display());
                    if sides[side].1 == 0 {
                        sides[side].1 = count;
                    }
                    assert_eq!(count, sides[side].1, "frame count drift between runs for {}", path.display());
                    sides[side].0.push(elapsed);
                    sides[side].2 = name;
                    sides[side].3 = width;
                    sides[side].4 = height;
                }
            }
            if !rust_only && !lavc_only {
                assert_eq!(sides[0].1, sides[1].1, "rust and lavc decoded different frame counts for {}", path.display());
            }
            for (label, side) in [("rust", 0), ("lavc", 1)] {
                let (samples, frames, codec, width, height) = &mut sides[side];
                if samples.is_empty() {
                    continue;
                }
                samples.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                let median = samples[samples.len() / 2];
                let samples_text: Vec<String> = samples.iter().map(|value| format!("{value:.3}")).collect();
                println!(
                    "BENCH {} {} {}x{} size={size} frames={frames} median={median:.3}s fps={:.1} ms_per_frame={:.3} samples=[{}]",
                    path.display(),
                    format_args!("{codec}/{label}"),
                    width,
                    height,
                    *frames as f64 / median,
                    median * 1000.0 / *frames as f64,
                    samples_text.join(",")
                );
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn vt_reorder_depth_derives_from_stream_sps() {
        for (name, hevc) in [("h264.mp4", false), ("hevc.mkv", true)] {
            let path = fixture(name);
            let session = MediaSession::open(&path).expect("fixture opens");
            let info = session
                .streams()
                .into_iter()
                .find(|stream| stream.kind == StreamKind::Video)
                .expect("video stream");
            let depth = crate::vt::reorder_depth(&info.extradata, hevc);
            assert!(depth < 16, "{name} reorder depth derived from SPS (got {depth})");
        }
        assert_eq!(crate::vt::reorder_depth(&[0u8; 4], false), 16, "malformed avcC falls back");
        assert_eq!(crate::vt::reorder_depth(&[0u8; 4], true), 16, "malformed hvcC falls back");
    }

    #[test]
    fn attached_pic_matches_libavcodec_via_rust_backends() {
        for name in ["h264.mp4", "hevc.mkv"] {
            let decode_attached = |allow_native: bool| -> VideoFrame {
                let path = fixture(name);
                let mut session = MediaSession::open(&path).expect("fixture opens");
                let mut info = session
                    .streams()
                    .into_iter()
                    .find(|stream| stream.kind == StreamKind::Video)
                    .expect("video stream");
                let geometry = session.video_geometry(info.index);
                let mut packet_data = None;
                loop {
                    match session.read_packet() {
                        Ok(packet) if packet.stream_index == info.index => {
                            packet_data = Some(packet.data.clone());
                            break;
                        }
                        Ok(_) => continue,
                        Err(crate::MediaError::Eof) => break,
                        Err(error) => panic!("read packet: {error}"),
                    }
                }
                let packet_data = packet_data.expect("first video packet");
                info.attached = true;
                let mut decoder = VideoSession::open_decoder_choice(
                    None,
                    info.index,
                    &info,
                    HwRequest::None,
                    geometry,
                    allow_native,
                )
                .expect("decoder opens");
                assert!(decoder.send_ticks(&packet_data, Some(0)).expect("send"));
                decoder.drain().expect("drain");
                decoder.receive().expect("receive").expect("frame")
            };
            let reference = decode_attached(false);
            let candidate = decode_attached(true);
            assert_eq!(candidate.width(), reference.width(), "{name} width");
            assert_eq!(candidate.height(), reference.height(), "{name} height");
            assert_eq!(candidate.format(), reference.format(), "{name} format");
            assert_eq!(trimmed_planes(&candidate), trimmed_planes(&reference), "{name} planes");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn videotoolbox_decodes_h264_like_software() {
        let reference = decode_loop("h264.mp4", HwRequest::None, false);
        let frames = decode_loop("h264.mp4", HwRequest::VideoToolbox, true);
        assert!(!reference.is_empty(), "reference frames");
        assert_eq!(frames.len(), reference.len(), "frame count");
        for (got, want) in frames.iter().zip(reference.iter()) {
            assert!(got.is_hardware(), "VT frame is hardware");
            assert!(got.iosurface().is_some(), "VT frame exposes an IOSurface");
            assert_eq!((got.width(), got.height()), (want.width(), want.height()));
            let soft = got.transfer_to_software().expect("transfer");
            assert_eq!(soft.format(), AV_PIX_FMT_YUV420P);
            assert_eq!(soft.width(), want.width());
            assert_eq!(soft.height(), want.height());
            assert!(
                (i128::from(soft.best_effort_ticks()) - i128::from(want.best_effort_ticks())).abs() <= 1,
                "ticks {} vs {}",
                soft.best_effort_ticks(),
                want.best_effort_ticks()
            );
            let (got_planes, want_planes) = (trimmed_planes(&soft), trimmed_planes(want));
            let mut max_delta = 0u8;
            for (a, b) in got_planes.iter().zip(want_planes.iter()) {
                assert_eq!(a.len(), b.len(), "plane size");
                for (x, y) in a.iter().zip(b.iter()) {
                    max_delta = max_delta.max(x.abs_diff(*y));
                }
            }
            assert!(max_delta <= 2, "VT planes within 2 LSB of software decode (got {max_delta})");
        }
    }


    #[cfg(target_os = "macos")]
    #[test]
    fn videotoolbox_decodes_hevc_like_software() {
        let reference = decode_loop("hevc.mkv", HwRequest::None, false);
        let frames = decode_loop("hevc.mkv", HwRequest::VideoToolbox, true);
        assert!(!reference.is_empty(), "reference frames");
        assert_eq!(frames.len(), reference.len(), "frame count");
        for (got, want) in frames.iter().zip(reference.iter()) {
            assert!(got.is_hardware(), "VT frame is hardware");
            assert!(got.iosurface().is_some(), "VT frame exposes an IOSurface");
            assert_eq!((got.width(), got.height()), (want.width(), want.height()));
            let soft = got.transfer_to_software().expect("transfer");
            assert_eq!(soft.format(), AV_PIX_FMT_YUV420P);
            assert!(
                (i128::from(soft.best_effort_ticks()) - i128::from(want.best_effort_ticks())).abs() <= 1,
                "ticks {} vs {}",
                soft.best_effort_ticks(),
                want.best_effort_ticks()
            );
            let (got_planes, want_planes) = (trimmed_planes(&soft), trimmed_planes(want));
            let mut max_delta = 0u8;
            for (a, b) in got_planes.iter().zip(want_planes.iter()) {
                assert_eq!(a.len(), b.len(), "plane size");
                for (x, y) in a.iter().zip(b.iter()) {
                    max_delta = max_delta.max(x.abs_diff(*y));
                }
            }
            assert!(max_delta <= 2, "VT planes within 2 LSB of software decode (got {max_delta})");
        }
    }


    #[test]
    fn mjpeg_matches_libavcodec_on_cover_fixture() {
        let decode_cover = |allow_native: bool| -> VideoFrame {
            let path = fixture("audio-cover-jpeg.mp3");
            let session = MediaSession::open(&path).expect("fixture opens");
            let attachment = session.attachments().expect("attachments").into_iter().next().expect("attachment");
            let info = session
                .streams()
                .into_iter()
                .find(|stream| stream.kind == StreamKind::Video)
                .expect("cover stream");
            let geometry = session.video_geometry(info.index);
            let mut decoder = VideoSession::open_decoder_choice(
                Some(session),
                info.index,
                &info,
                HwRequest::None,
                geometry,
                allow_native,
            )
            .expect("decoder opens");
            assert!(decoder.send_ticks(&attachment.data, Some(0)).expect("send"));
            decoder.receive().expect("receive").expect("frame")
        };
        let reference = decode_cover(false);
        let candidate = decode_cover(true);
        assert_eq!(candidate.width(), reference.width());
        assert_eq!(candidate.height(), reference.height());
        assert_eq!(candidate.format(), reference.format());
        assert_eq!(trimmed_planes(&candidate), trimmed_planes(&reference), "frame planes");
    }

    #[test]
    fn png_matches_libavcodec_on_cover_fixture() {
        let decode_cover = |allow_native: bool| -> VideoFrame {
            let path = fixture("audio-cover.flac");
            let session = MediaSession::open(&path).expect("fixture opens");
            let attachment = session.attachments().expect("attachments").into_iter().next().expect("attachment");
            let info = session
                .streams()
                .into_iter()
                .find(|stream| stream.kind == StreamKind::Video)
                .expect("cover stream");
            let geometry = session.video_geometry(info.index);
            let mut decoder = VideoSession::open_decoder_choice(
                Some(session),
                info.index,
                &info,
                HwRequest::None,
                geometry,
                allow_native,
            )
            .expect("decoder opens");
            assert!(decoder.send_ticks(&attachment.data, Some(0)).expect("send"));
            decoder.receive().expect("receive").expect("frame")
        };
        let reference = decode_cover(false);
        let candidate = decode_cover(true);
        assert_eq!(candidate.width(), reference.width());
        assert_eq!(candidate.height(), reference.height());
        let (width, height) = (reference.width(), reference.height());
        let reference_rgb = reference.to_rgb24(width, height).expect("reference rgb24");
        let candidate_rgb = candidate.to_rgb24(width, height).expect("candidate rgb24");
        assert_eq!(candidate_rgb, reference_rgb, "rgb24 pixels");
    }

    #[test]
    fn decodes_each_video_codec() {
        let cases = ["h264.mp4", "hevc.mkv", "mpeg4.avi", "vp9.webm", "av1.webm"];
        for name in cases {
            let mut session = open_sw(name);
            let frames = session.drain_all().expect("drain works");
            assert!(!frames.is_empty(), "{name}");
            assert!(!frames[0].is_hardware(), "{name}");
            assert!(frames[0].width() > 0 && frames[0].height() > 0, "{name}");
        }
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
        let path = std::env::temp_dir().join(format!("mutated-{}-{seed}.{ext}", std::process::id()));
        std::fs::write(&path, bytes).expect("mutated copy writes");
        path
    }

    #[test]
    fn mutated_video_files_end_cleanly() {
        let (mut opened, mut decoded) = (0, 0);
        for name in ["h264.mp4", "hevc.mkv", "mpeg4.avi", "vp9.webm", "av1.webm"] {
            for seed in 0..8 {
                let path = mutated_copy(name, seed);
                let path_text = path.to_string_lossy().into_owned();
                let stream = MediaSession::open(&path_text).ok().and_then(|session| {
                    session.streams().into_iter().find(|stream| stream.kind == StreamKind::Video)
                });
                if let Some(stream) = stream
                    && let Ok(mut session) = VideoSession::open(&path_text, stream.index, HwRequest::None)
                {
                    opened += 1;
                    let mut ended = false;
                    for _ in 0..2000 {
                        match session.pump() {
                            Ok(PumpResult::Frame(_)) => decoded += 1,
                            Ok(PumpResult::NeedMore) => {}
                            Ok(PumpResult::Ended) | Err(_) => {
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
        assert!(opened >= 20 && decoded > 0, "opened {opened}, decoded {decoded}");
    }

    #[test]
    fn decode_is_deterministic() {
        let first = open_sw("h264.mp4").drain_all().expect("drain");
        let second = open_sw("h264.mp4").drain_all().expect("drain");
        assert_eq!(first.len(), second.len());
        for (a, b) in first.iter().zip(second.iter()) {
            assert_eq!(a.best_effort_ticks(), b.best_effort_ticks());
            let (pa, _) = a.plane(0).expect("plane");
            let (pb, _) = b.plane(0).expect("plane");
            assert_eq!(pa, pb);
        }
    }

    #[test]
    fn seek_resets_decode_position() {
        let path = fixture("h264.mp4");
        let info = MediaSession::open(&path)
            .expect("fixture opens")
            .streams()
            .into_iter()
            .find(|stream| stream.kind == StreamKind::Video)
            .expect("video stream");
        let index = info.index;
        let ticks_per_second = info.time_base.1 as f64 / info.time_base.0.max(1) as f64;
        assert!(ticks_per_second > 0.0);
        let mut session = VideoSession::open(&path, index, HwRequest::None).expect("opens");
        let mut before = None;
        for _ in 0..60 {
            match session.pump().expect("pump") {
                PumpResult::Frame(frame) => {
                    before = Some(frame.best_effort_ticks());
                    break;
                }
                PumpResult::Ended => panic!("ended before any frame"),
                PumpResult::NeedMore => {}
            }
        }
        session.seek_seconds(2.0).expect("seek works");
        let mut after = None;
        for _ in 0..200 {
            match session.pump().expect("pump after seek") {
                PumpResult::Frame(frame) => {
                    after = Some(frame.best_effort_ticks());
                    break;
                }
                PumpResult::Ended => panic!("ended right after seek"),
                PumpResult::NeedMore => {}
            }
        }
        let before_seconds = before.expect("frame") as f64 / ticks_per_second;
        let after_seconds = after.expect("frame") as f64 / ticks_per_second;
        assert!(before_seconds < 1.0, "started at {before_seconds}");
        assert!(
            (1.5..2.5).contains(&after_seconds),
            "seek landed at {after_seconds}"
        );
    }

    #[test]
    fn hardware_or_fallback_decodes() {
        let path = fixture("h264.mp4");
        let index = video_index(&path);
        let hw = if cfg!(target_os = "macos") {
            HwRequest::VideoToolbox
        } else {
            HwRequest::VaApi
        };
        match VideoSession::open(&path, index, hw) {
            Ok(mut session) => {
                let frames = session.drain_all().expect("drain works");
                assert!(!frames.is_empty());
                let first = &frames[0];
                assert!(first.is_hardware(), "expected hardware frames");
                assert!(first.native_handle().is_some());
                let sw = first.transfer_to_software().expect("transfer works");
                assert_eq!((sw.width(), sw.height()), (320, 240));
                assert!(!sw.is_hardware());
                assert_eq!(sw.color_space(), first.color_space());
                assert_eq!(sw.color_range(), first.color_range());
                assert_eq!(sw.geometry(), first.geometry());
                assert!(sw.plane(0).is_some());
            }
            Err(message) => {
                let mut fallback =
                    VideoSession::open(&path, index, HwRequest::None).expect("fallback works");
                let frames = fallback.drain_all().expect("drain works");
                assert!(!frames.is_empty(), "fallback decoded nothing: {message}");
            }
        }
    }

    #[test]
    fn decodes_embedded_cover_art() {
        for name in ["audio-cover.flac", "audio-cover-jpeg.mp3"] {
            let path = fixture(name);
            let index = video_index(&path);
            let mut session = VideoSession::open(&path, index, HwRequest::None)
                .unwrap_or_else(|error| panic!("{name}: cover art must decode: {error}"));
            let attachments = MediaSession::open(&path)
                .expect("fixture opens")
                .attachments()
                .expect("attachments read");
            let art = attachments.first().expect("cover art");
            assert!(session.send(&art.data, Some(0.0)).expect("send art"));
            let frame = session
                .receive()
                .expect("receive art")
                .unwrap_or_else(|| panic!("{name}: no decoded cover art"));
            let pixels = frame.to_rgb24(64, 64).expect("scale cover art");
            assert_eq!(pixels.len(), 64 * 64 * 3, "{name}: thumbnail size");
            assert!(pixels.as_chunks::<3>().0.iter().any(|pixel| *pixel != [0, 0, 0]));
        }
        let h264 = fixture("h264.mp4");
        assert!(VideoSession::open(&h264, 99, HwRequest::None).is_err());
    }
}
