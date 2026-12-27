use std::collections::VecDeque;
use std::ffi::{c_char, c_int, c_uint, c_void};
use std::ptr;
use std::sync::{Arc, Mutex};

#[allow(non_camel_case_types)]
type OSStatus = c_int;
type CFTypeRef = *const c_void;
type CFAllocatorRef = CFTypeRef;
type CFStringRef = CFTypeRef;
type CFDictionaryRef = CFTypeRef;
type CMFormatDescriptionRef = *const c_void;
type CMBlockBufferRef = *const c_void;
type CMSampleBufferRef = *const c_void;
type VTDecompressionSessionRef = *const c_void;
type CVPixelBufferRef = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy)]
struct CMTime {
    value: i64,
    timescale: i32,
    flags: u32,
    epoch: i64,
}

#[repr(C)]
struct CMSampleTimingInfo {
    duration: CMTime,
    presentation_time_stamp: CMTime,
    decode_time_stamp: CMTime,
}

type VTDecompressionOutputCallback = unsafe extern "C" fn(
    ref_con: *mut c_void,
    self_: *mut c_void,
    status: OSStatus,
    info_flags: u32,
    image_buffer: *mut c_void,
    presentation_time_stamp: CMTime,
    presentation_duration: CMTime,
);

#[repr(C)]
struct VTDecompressionOutputCallbackRecord {
    callback: Option<VTDecompressionOutputCallback>,
    ref_con: *mut c_void,
}

unsafe extern "C" {
    static kCFAllocatorDefault: CFAllocatorRef;
    static kCFBooleanTrue: CFTypeRef;
    static kCVPixelBufferPixelFormatTypeKey: CFStringRef;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
    fn CFRetain(cf: CFTypeRef) -> CFTypeRef;
    fn CFRelease(cf: CFTypeRef);
    fn CFStringCreateWithCString(
        alloc: CFAllocatorRef,
        c_str: *const c_char,
        encoding: c_uint,
    ) -> CFStringRef;
    fn CFNumberCreate(
        alloc: CFAllocatorRef,
        the_type: i64,
        value_ptr: *const c_void,
    ) -> CFTypeRef;
    fn CFDictionaryCreateMutable(
        alloc: CFAllocatorRef,
        capacity: isize,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> *mut c_void;
    fn CFDictionarySetValue(dict: *mut c_void, key: CFTypeRef, value: CFTypeRef);
    fn CMVideoFormatDescriptionCreateFromHEVCParameterSets(
        allocator: CFAllocatorRef,
        parameter_set_count: usize,
        parameter_set_pointers: *const *const u8,
        parameter_set_sizes: *const usize,
        nal_unit_header_length: usize,
        extensions: CFDictionaryRef,
        format_description_out: *mut CMFormatDescriptionRef,
    ) -> OSStatus;
    fn CMVideoFormatDescriptionCreateFromH264ParameterSets(
        allocator: CFAllocatorRef,
        parameter_set_count: usize,
        parameter_set_pointers: *const *const u8,
        parameter_set_lengths: *const usize,
        nal_unit_header_length: usize,
        format_description_out: *mut CMFormatDescriptionRef,
    ) -> OSStatus;
    fn CMBlockBufferReplaceDataBytes(
        source_bytes: *const c_void,
        destination_buffer: CMBlockBufferRef,
        offset_in_buffer: usize,
        data_length: usize,
    ) -> OSStatus;
    fn CMBlockBufferCreateWithMemoryBlock(
        allocator: CFAllocatorRef,
        memory_block: *mut c_void,
        block_length: usize,
        block_allocator: CFAllocatorRef,
        block_source: *const c_void,
        data_offset: usize,
        data_length: usize,
        flags: u32,
        block_buffer_out: *mut CMBlockBufferRef,
    ) -> OSStatus;
    fn CMSampleBufferCreateReady(
        allocator: CFAllocatorRef,
        data_buffer: CMBlockBufferRef,
        format_description: CMFormatDescriptionRef,
        num_samples: usize,
        num_sample_timing_entries: usize,
        sample_timing_array: *const CMSampleTimingInfo,
        num_sample_size_entries: usize,
        sample_size_array: *const usize,
        sample_buffer_out: *mut CMSampleBufferRef,
    ) -> OSStatus;
    fn VTDecompressionSessionCreate(
        allocator: CFAllocatorRef,
        format_description: CMFormatDescriptionRef,
        format_description_extensions: CFDictionaryRef,
        image_buffer_attributes: CFDictionaryRef,
        output_callback: *const VTDecompressionOutputCallbackRecord,
        decompression_session_out: *mut VTDecompressionSessionRef,
    ) -> OSStatus;
    fn VTDecompressionSessionDecodeFrame(
        session: VTDecompressionSessionRef,
        sample_buffer: CMSampleBufferRef,
        decode_flags: u64,
        source_pixel_buffer: *mut c_void,
        info_flags_out: *mut u32,
    ) -> OSStatus;
    fn VTDecompressionSessionWaitForAsynchronousFrames(
        session: VTDecompressionSessionRef,
        async_frames_timeout: bool,
    ) -> OSStatus;
    fn VTDecompressionSessionInvalidate(session: VTDecompressionSessionRef);
    fn VTSessionSetProperty(
        session: *mut c_void,
        property_key: CFStringRef,
        property_value: CFTypeRef,
    ) -> OSStatus;
    fn CMTimeMakeWithSeconds(seconds: f64, preferred_timescale: i32) -> CMTime;
    fn CMTimeGetSeconds(time: CMTime) -> f64;
    fn CVPixelBufferGetPixelFormatType(buffer: CVPixelBufferRef) -> u32;
    fn CVPixelBufferGetWidth(buffer: CVPixelBufferRef) -> usize;
    fn CVPixelBufferGetHeight(buffer: CVPixelBufferRef) -> usize;
    fn CVPixelBufferLockBaseAddress(buffer: CVPixelBufferRef, flags: u64) -> OSStatus;
    fn CVPixelBufferUnlockBaseAddress(buffer: CVPixelBufferRef, flags: u64) -> OSStatus;
    fn CVPixelBufferGetBaseAddressOfPlane(buffer: CVPixelBufferRef, plane_index: usize) -> *mut c_void;
    fn CVPixelBufferGetBytesPerRowOfPlane(buffer: CVPixelBufferRef, plane_index: usize) -> usize;
    fn CVPixelBufferGetWidthOfPlane(buffer: CVPixelBufferRef, plane_index: usize) -> usize;
    fn CVPixelBufferGetHeightOfPlane(buffer: CVPixelBufferRef, plane_index: usize) -> usize;
}

const NO_ERROR: OSStatus = 0;
const PIXEL_FORMAT_420V: u32 = u32::from_be_bytes(*b"420v");
const PIXEL_FORMAT_X420: u32 = u32::from_be_bytes(*b"x420");
/// The same with the full range of values. VideoToolbox converts the picture if the range isn't its own.
const PIXEL_FORMAT_420F: u32 = u32::from_be_bytes(*b"420f");
const PIXEL_FORMAT_XF20: u32 = u32::from_be_bytes(*b"xf20");
const TIME_INVALID_FLAGS: u32 = 1 << 5;

#[derive(Clone, Copy)]
pub(crate) struct VtOutput {
    pub buffer: CVPixelBufferRef,
    pub pts_seconds: Option<f64>,
}

// SAFETY: VtOutput carries a retained CVPixelBuffer ownership token;
// CFRetain/CFRelease are thread-safe, the producer retains in the callback
// and only the consumer releases, and the transfer itself is mutex-guarded.
unsafe impl Send for VtOutput {}

struct VtInner {
    queue: Mutex<VecDeque<Result<VtOutput, OSStatus>>>,
}

extern "C" fn vt_output_callback(
    ref_con: *mut c_void,
    _self_: *mut c_void,
    status: OSStatus,
    _info_flags: u32,
    image_buffer: *mut c_void,
    presentation_time_stamp: CMTime,
    _presentation_duration: CMTime,
) {
    if ref_con.is_null() {
        return;
    }
    let inner = unsafe { &*(ref_con as *const VtInner) };
    let result = if status == NO_ERROR && !image_buffer.is_null() {
        // SAFETY: VideoToolbox hands the callback a valid CVPixelBuffer for
        // successful decodes; retaining it keeps it alive past the callback.
        unsafe { CFRetain(image_buffer as CFTypeRef) };
        let seconds = unsafe { CMTimeGetSeconds(presentation_time_stamp) };
        let pts_seconds = if presentation_time_stamp.flags & TIME_INVALID_FLAGS != 0
            || !seconds.is_finite()
        {
            None
        } else {
            Some(seconds)
        };
        Ok(VtOutput {
            buffer: image_buffer,
            pts_seconds,
        })
    } else {
        Err(status)
    };
    if let Ok(mut queue) = inner.queue.lock() {
        queue.push_back(result);
    }
}

pub(crate) struct VtDecoder {
    inner: Arc<VtInner>,
    session: *mut c_void,
    format_description: CMFormatDescriptionRef,
}

// SAFETY: the decoder is only driven from one thread at a time by
// VideoSession; the session and format description are CF objects whose
// create/release are thread-safe, and the output queue is mutex-guarded.
unsafe impl Send for VtDecoder {}

fn cf_string(text: &std::ffi::CStr) -> CFStringRef {
    // SAFETY: text is a static NUL-terminated string; kCFAllocatorDefault is
    // the default allocator. The returned string is released by the caller.
    unsafe { CFStringCreateWithCString(kCFAllocatorDefault, text.as_ptr(), 0) }
}

fn pixel_format_attributes(pixel_format: u32) -> *mut c_void {
    // SAFETY: dictionary keys/values below are CF objects created with the
    // default allocator; the type callbacks make the dictionary retain its
    // key and value, so releasing our own number reference after insertion
    // leaves the dictionary holding a valid retained value. The dictionary
    // outlives the session create call and is released by the caller.
    unsafe {
        let dict = CFDictionaryCreateMutable(
            kCFAllocatorDefault,
            0,
            &raw const kCFTypeDictionaryKeyCallBacks,
            &raw const kCFTypeDictionaryValueCallBacks,
        );
        if dict.is_null() {
            return dict;
        }
        let value = pixel_format;
        let number = CFNumberCreate(kCFAllocatorDefault, 3, &raw const value as *const c_void);
        if !number.is_null() {
            CFDictionarySetValue(dict, kCVPixelBufferPixelFormatTypeKey, number);
            CFRelease(number);
        }
        dict
    }
}

pub(crate) fn parse_avcc_extradata(extradata: &[u8]) -> Option<(Vec<u8>, Vec<u8>, usize, u8)> {
    if extradata.len() < 7 || extradata[0] != 1 {
        return None;
    }
    let profile_idc = extradata[1];
    let nal_len = (usize::from(extradata[4] & 0x03)) + 1;
    let sps_count = usize::from(extradata[5] & 0x1f);
    let mut pos = 6usize;
    let mut sps = None;
    let mut pps = None;
    for _ in 0..sps_count {
        if pos + 2 > extradata.len() {
            return None;
        }
        let len = usize::from(u16::from_be_bytes([extradata[pos], extradata[pos + 1]]));
        pos += 2;
        if pos + len > extradata.len() {
            return None;
        }
        if sps.is_none() {
            sps = Some(extradata[pos..pos + len].to_vec());
        }
        pos += len;
    }
    if pos >= extradata.len() {
        return None;
    }
    let pps_count = usize::from(extradata[pos]);
    pos += 1;
    for _ in 0..pps_count {
        if pos + 2 > extradata.len() {
            return None;
        }
        let len = usize::from(u16::from_be_bytes([extradata[pos], extradata[pos + 1]]));
        pos += 2;
        if pos + len > extradata.len() {
            return None;
        }
        if pps.is_none() {
            pps = Some(extradata[pos..pos + len].to_vec());
        }
        pos += len;
    }
    Some((sps?, pps?, nal_len, profile_idc))
}

pub(crate) fn parse_hvcc_extradata(extradata: &[u8]) -> Option<(Vec<Vec<u8>>, usize, u8)> {
    if extradata.len() < 23 {
        return None;
    }
    let profile_idc = extradata[1];
    let nal_len = (usize::from(extradata[21] & 0x03)) + 1;
    let arrays = usize::from(extradata[22]);
    let mut pos = 23usize;
    let mut arrays_by_type: Vec<(u8, Vec<u8>)> = Vec::new();
    for _ in 0..arrays {
        if pos + 3 > extradata.len() {
            return None;
        }
        let nal_type = extradata[pos] & 0x3f;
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
            arrays_by_type.push((nal_type, extradata[pos..pos + len].to_vec()));
            pos += len;
        }
    }
    let take = |ty: u8| arrays_by_type.iter().find(|(t, _)| *t == ty).map(|(_, data)| data.clone());
    let vps = take(32)?;
    let sps = take(33)?;
    let pps = take(34)?;
    Some((vec![vps, sps, pps], nal_len, profile_idc))
}

pub(crate) fn reorder_depth(extradata: &[u8], hevc: bool) -> usize {
    const FALLBACK: usize = 16;
    if hevc {
        let Some((params, _, _)) = parse_hvcc_extradata(extradata) else {
            return FALLBACK;
        };
        if params.len() < 2 || params[1].len() < 3 {
            return FALLBACK;
        }
        let rbsp = oxideav_h265::nal::strip_emulation_prevention(&params[1][2..]);
        let Ok(sps) = oxideav_h265::sps::SeqParameterSet::parse(&rbsp) else {
            return FALLBACK;
        };
        if sps.sub_layer_ordering_info.is_empty() {
            return FALLBACK;
        }
        let idx = usize::from(sps.max_sub_layers_minus1).min(sps.sub_layer_ordering_info.len() - 1);
        return (sps.sub_layer_ordering_info[idx].max_num_reorder_pics as usize).min(FALLBACK);
    }
    let Some((sps_nal, _, _, _)) = parse_avcc_extradata(extradata) else {
        return FALLBACK;
    };
    let Ok(nal) = oxideav_h264::nal::parse_nal_unit(&sps_nal) else {
        return FALLBACK;
    };
    let Ok(sps) = oxideav_h264::sps::Sps::parse(&nal.rbsp) else {
        return FALLBACK;
    };
    sps.vui
        .and_then(|vui| vui.bitstream_restriction)
        .map_or(FALLBACK, |restriction| (restriction.max_num_reorder_frames as usize).min(FALLBACK))
}

fn is_full_range(codec_name: &str, extradata: &[u8]) -> bool {
    crate::picture::stated(codec_name, extradata).range == Some(crate::video::AVCOL_RANGE_JPEG)
}

impl VtDecoder {
    pub(crate) fn new_hevc(extradata: &[u8], ten_bit: bool) -> Result<Self, String> {
        let (params, nal_len, _profile) =
            parse_hvcc_extradata(extradata).ok_or("malformed hvcc extradata")?;
        let pointers: Vec<*const u8> = params.iter().map(|param| param.as_ptr()).collect();
        let lengths: Vec<usize> = params.iter().map(|param| param.len()).collect();
        let mut format_description: CMFormatDescriptionRef = ptr::null();
        // SAFETY: parameter buffers outlive the create call; VideoToolbox
        // copies the parameter sets into the format description.
        let status = unsafe {
            CMVideoFormatDescriptionCreateFromHEVCParameterSets(
                kCFAllocatorDefault,
                params.len(),
                pointers.as_ptr(),
                lengths.as_ptr(),
                nal_len,
                ptr::null(),
                &mut format_description,
            )
        };
        if status != NO_ERROR || format_description.is_null() {
            return Err(format!("CMVideoFormatDescriptionCreateFromHEVCParameterSets failed: {status}"));
        }
        Self::create_session(format_description, ten_bit, is_full_range("hevc", extradata))
    }

    pub(crate) fn new(extradata: &[u8], ten_bit: bool) -> Result<Self, String> {
        let (sps, pps, nal_header_length, _profile) =
            parse_avcc_extradata(extradata).ok_or("malformed avcC extradata")?;
        let pointers = [sps.as_ptr(), pps.as_ptr()];
        let mut lengths = [sps.len(), pps.len()];
        let mut format_description: CMFormatDescriptionRef = ptr::null();
        // SAFETY: sps/pps buffers outlive the create call; VideoToolbox
        // copies the parameter sets into the format description.
        let status = unsafe {
            CMVideoFormatDescriptionCreateFromH264ParameterSets(
                kCFAllocatorDefault,
                2,
                pointers.as_ptr(),
                lengths.as_mut_ptr(),
                nal_header_length,
                &mut format_description,
            )
        };
        if status != NO_ERROR || format_description.is_null() {
            return Err(format!("CMVideoFormatDescriptionCreateFromH264ParameterSets failed: {status} sps={} pps={} nalhdr={nal_header_length}", sps.len(), pps.len()));
        }
        Self::create_session(format_description, ten_bit, is_full_range("h264", extradata))
    }

    fn create_session(format_description: CMFormatDescriptionRef, ten_bit: bool, is_full_range: bool) -> Result<Self, String> {
        let inner = Arc::new(VtInner {
            queue: Mutex::new(VecDeque::new()),
        });
        let mut callback_record = VTDecompressionOutputCallbackRecord {
            callback: Some(vt_output_callback),
            ref_con: Arc::as_ptr(&inner) as *mut c_void,
        };
        let attributes = pixel_format_attributes(match (ten_bit, is_full_range) {
            (false, false) => PIXEL_FORMAT_420V,
            (true, false) => PIXEL_FORMAT_X420,
            (false, true) => PIXEL_FORMAT_420F,
            (true, true) => PIXEL_FORMAT_XF20,
        });
        let mut session: VTDecompressionSessionRef = ptr::null();
        // SAFETY: format_description and attributes are valid for the call;
        // the callback record (and the refcon Arc it points into) outlives
        // the session because the decoder owns the Arc until Drop, after
        // invalidating the session. A null attributes dictionary is accepted
        // by VideoToolbox (decoder picks a default format).
        let status = unsafe {
            VTDecompressionSessionCreate(
                kCFAllocatorDefault,
                format_description,
                ptr::null(),
                attributes as CFDictionaryRef,
                &raw const callback_record,
                &mut session,
            )
        };
        if !attributes.is_null() {
            // SAFETY: attributes came from CFDictionaryCreateMutable above.
            unsafe { CFRelease(attributes as CFTypeRef) };
        }
        let _ = &mut callback_record;
        if status != NO_ERROR || session.is_null() {
            // SAFETY: format_description came from the create call above.
            unsafe { CFRelease(format_description as CFTypeRef) };
            return Err(format!("VTDecompressionSessionCreate failed: {status} attrs_null={}", attributes.is_null()));
        }
        let decoder = Self {
            inner,
            session: session as *mut c_void,
            format_description,
        };
        // Best effort: request hardware acceleration and realtime operation.
        // Apple Silicon decodes H.264 in hardware regardless; a rejected
        // property leaves a working software session.
        let key = cf_string(c"EnableHardwareAcceleratedVideoDecoder");
        if !key.is_null() {
            // SAFETY: key is a created CFString; session is live.
            unsafe {
                VTSessionSetProperty(decoder.session, key, kCFBooleanTrue);
                CFRelease(key);
            }
        }
        Ok(decoder)
    }

    pub(crate) fn send(&mut self, data: &[u8], pts_seconds: Option<f64>) -> Result<(), String> {
        let mut block_buffer: CMBlockBufferRef = ptr::null();
        // SAFETY: a null memory block makes the create call allocate the
        // block storage; the packet bytes are copied in below so the block
        // buffer never borrows the caller's packet memory.
        let status = unsafe {
            CMBlockBufferCreateWithMemoryBlock(
                kCFAllocatorDefault,
                ptr::null_mut(),
                data.len(),
                kCFAllocatorDefault,
                ptr::null(),
                0,
                data.len(),
                0,
                &mut block_buffer,
            )
        };
        if status != NO_ERROR || block_buffer.is_null() {
            return Err(format!("CMBlockBufferCreateWithMemoryBlock failed: {status}"));
        }
        // SAFETY: block_buffer has data.len() bytes of storage; data is a
        // valid slice of the same length.
        let status = unsafe {
            CMBlockBufferReplaceDataBytes(
                data.as_ptr() as *const c_void,
                block_buffer,
                0,
                data.len(),
            )
        };
        if status != NO_ERROR {
            // SAFETY: block_buffer came from the create call above.
            unsafe { CFRelease(block_buffer as CFTypeRef) };
            return Err(format!("CMBlockBufferReplaceDataBytes failed: {status}"));
        }
        let timing = CMSampleTimingInfo {
            duration: CMTime {
                value: 0,
                timescale: 0,
                flags: TIME_INVALID_FLAGS,
                epoch: 0,
            },
            presentation_time_stamp: match pts_seconds {
                // SAFETY: CMTimeMakeWithSeconds is a pure constructor.
                Some(seconds) => unsafe { CMTimeMakeWithSeconds(seconds, 1_000_000) },
                None => CMTime {
                    value: 0,
                    timescale: 0,
                    flags: TIME_INVALID_FLAGS,
                    epoch: 0,
                },
            },
            decode_time_stamp: match pts_seconds {
                // SAFETY: CMTimeMakeWithSeconds is a pure constructor.
                Some(seconds) => unsafe { CMTimeMakeWithSeconds(seconds, 1_000_000) },
                None => CMTime {
                    value: 0,
                    timescale: 0,
                    flags: TIME_INVALID_FLAGS,
                    epoch: 0,
                },
            },
        };
        let sizes = [data.len()];
        let mut sample_buffer: CMSampleBufferRef = ptr::null();
        // SAFETY: block_buffer and format_description are live and owned by
        // this decoder; the timing/size arrays outlive the call.
        let status = unsafe {
            CMSampleBufferCreateReady(
                kCFAllocatorDefault,
                block_buffer,
                self.format_description,
                1,
                1,
                &timing,
                1,
                sizes.as_ptr(),
                &mut sample_buffer,
            )
        };
        // SAFETY: block_buffer came from the create call above.
        unsafe { CFRelease(block_buffer as CFTypeRef) };
        if status != NO_ERROR || sample_buffer.is_null() {
            return Err(format!("CMSampleBufferCreateReady failed: {status}"));
        }
        let mut info_flags = 0u32;
        // SAFETY: session and sample_buffer are live; the callback receives
        // the decoded image buffer asynchronously.
        let status = unsafe {
            VTDecompressionSessionDecodeFrame(
                self.session as VTDecompressionSessionRef,
                sample_buffer,
                0,
                ptr::null_mut(),
                &mut info_flags,
            )
        };
        // SAFETY: sample_buffer came from the create call above.
        unsafe { CFRelease(sample_buffer as CFTypeRef) };
        if status != NO_ERROR {
            // The callback can have reported this too, before the call returned. It must not be taken for an error of
            // the next picture.
            if let Ok(mut queue) = self.inner.queue.lock() {
                queue.retain(Result::is_ok);
            }
            return Err(format!("VTDecompressionSessionDecodeFrame failed: {status}"));
        }
        Ok(())
    }

    pub(crate) fn receive(&mut self) -> Result<Option<VtOutput>, String> {
        match self.inner.queue.lock() {
            Ok(mut queue) => match queue.pop_front() {
                Some(Ok(output)) => Ok(Some(output)),
                Some(Err(status)) => Err(format!("VideoToolbox decode failed: {status}")),
                None => Ok(None),
            },
            Err(_) => Err("VideoToolbox output queue poisoned".to_string()),
        }
    }

    pub(crate) fn drain(&mut self) -> Result<(), String> {
        // SAFETY: session is live; waiting blocks until asynchronous frames
        // are delivered to the callback.
        let status = unsafe {
            VTDecompressionSessionWaitForAsynchronousFrames(
                self.session as VTDecompressionSessionRef,
                true,
            )
        };
        if status != NO_ERROR {
            return Err(format!("VTDecompressionSessionWaitForAsynchronousFrames failed: {status}"));
        }
        Ok(())
    }
}

impl Drop for VtDecoder {
    fn drop(&mut self) {
        if !self.session.is_null() {
            // SAFETY: session is live and owned here; invalidating stops
            // further callbacks before the refcon Arc is dropped.
            unsafe { VTDecompressionSessionInvalidate(self.session as VTDecompressionSessionRef) };
            // SAFETY: session came from VTDecompressionSessionCreate.
            unsafe { CFRelease(self.session as CFTypeRef) };
            self.session = ptr::null_mut();
        }
        if !self.format_description.is_null() {
            // SAFETY: format_description came from the create call in new().
            unsafe { CFRelease(self.format_description as CFTypeRef) };
            self.format_description = ptr::null();
        }
        if let Ok(mut queue) = self.inner.queue.lock() {
            for output in queue.drain(..).flatten() {
                // SAFETY: buffers in the queue were retained in the callback.
                unsafe { CFRelease(output.buffer as CFTypeRef) };
            }
        }
    }
}

pub(crate) fn release_buffer(buffer: CVPixelBufferRef) {
    if !buffer.is_null() {
        // SAFETY: buffer was retained by retain_buffer or the callback.
        unsafe { CFRelease(buffer as CFTypeRef) };
    }
}

pub(crate) fn buffer_width(buffer: CVPixelBufferRef) -> usize {
    // SAFETY: buffer is a live retained CVPixelBuffer.
    unsafe { CVPixelBufferGetWidth(buffer) }
}

pub(crate) fn buffer_height(buffer: CVPixelBufferRef) -> usize {
    // SAFETY: buffer is a live retained CVPixelBuffer.
    unsafe { CVPixelBufferGetHeight(buffer) }
}

pub(crate) fn lock_buffer(buffer: CVPixelBufferRef) -> Result<(), String> {
    // SAFETY: buffer is a live retained CVPixelBuffer.
    let status = unsafe { CVPixelBufferLockBaseAddress(buffer, 0) };
    if status == NO_ERROR {
        Ok(())
    } else {
        Err(format!("CVPixelBufferLockBaseAddress failed: {status}"))
    }
}

pub(crate) fn unlock_buffer(buffer: CVPixelBufferRef) {
    // SAFETY: buffer was locked by lock_buffer.
    unsafe { CVPixelBufferUnlockBaseAddress(buffer, 0) };
}

pub(crate) fn plane_base(buffer: CVPixelBufferRef, plane: usize) -> *const u8 {
    // SAFETY: buffer is a live retained CVPixelBuffer (locked by caller for
    // access); the returned pointer stays valid while locked.
    unsafe { CVPixelBufferGetBaseAddressOfPlane(buffer, plane) as *const u8 }
}

pub(crate) fn plane_stride(buffer: CVPixelBufferRef, plane: usize) -> usize {
    // SAFETY: buffer is a live retained CVPixelBuffer.
    unsafe { CVPixelBufferGetBytesPerRowOfPlane(buffer, plane) }
}

pub(crate) fn plane_width(buffer: CVPixelBufferRef, plane: usize) -> usize {
    // SAFETY: buffer is a live retained CVPixelBuffer.
    unsafe { CVPixelBufferGetWidthOfPlane(buffer, plane) }
}

pub(crate) fn plane_height(buffer: CVPixelBufferRef, plane: usize) -> usize {
    // SAFETY: buffer is a live retained CVPixelBuffer.
    unsafe { CVPixelBufferGetHeightOfPlane(buffer, plane) }
}

pub(crate) fn pixel_format_type(buffer: CVPixelBufferRef) -> u32 {
    // SAFETY: buffer is a live retained CVPixelBuffer.
    unsafe { CVPixelBufferGetPixelFormatType(buffer) }
}




