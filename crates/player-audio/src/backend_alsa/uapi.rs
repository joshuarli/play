// Layout and request values follow Linux v7.0 include/uapi/sound/asound.h and
// asm-generic/ioctl.h. x86-64 and little-endian aarch64 share this LP64 ABI.
use std::ffi::{c_int, c_ulong, c_void};
use std::fs::{File, OpenOptions};
use std::io;
use std::mem::offset_of;
use std::os::fd::AsRawFd;
use std::num::NonZeroUsize;
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
use std::path::Path;

#[cfg(not(all(any(target_arch = "x86_64", target_arch = "aarch64"), target_endian = "little")))]
compile_error!("unsupported Linux PCM ioctl ABI");

const NONBLOCK: c_int = 0x800;
const SETFL: c_int = 4;
pub(super) const EINVAL: i32 = 22;
pub(super) const ENODEV: i32 = 19;
pub(super) const ENOSYS: i32 = 38;
pub(super) const EPIPE: i32 = 32;
pub(super) const EBADFD: i32 = 77;
pub(super) const ESTRPIPE: i32 = 86;

const INFO_BATCH: u32 = 0x00000010;
const INFO_BLOCK_TRANSFER: u32 = 0x00010000;
const INFO_SYNC_APPLPTR: u32 = 0x00000020;
const INFO_PAUSE: u32 = 0x0008_0000;
const RW_INTERLEAVED: u32 = 3;
const ACCESS: usize = 0;
const FORMAT: usize = 1;
const SUBFORMAT: usize = 2;
const FRAME_BITS: usize = 9 - 8;
const CHANNELS: usize = 10 - 8;
const RATE: usize = 11 - 8;
const PERIOD_SIZE: usize = 13 - 8;
const BUFFER_SIZE: usize = 17 - 8;
const INTEGER: u32 = 4;

#[repr(C)]
#[derive(Clone, Copy)]
struct Interval {
    min: u32,
    max: u32,
    flags: u32,
}

impl Interval {
    const ANY: Self = Self { min: 0, max: u32::MAX, flags: 0 };
    const ZERO: Self = Self { min: 0, max: 0, flags: 0 };

    fn exact(value: u32) -> Self {
        Self::around(value, 0)
    }

    fn around(target: u32, tolerance: u32) -> Self {
        Self { min: target - tolerance, max: target + tolerance, flags: INTEGER }
    }
}

#[repr(C)]
pub(super) struct HwParams {
    flags: u32,
    masks: [[u32; 8]; 3],
    reserved_masks: [[u32; 8]; 5],
    intervals: [Interval; 12],
    reserved_intervals: [Interval; 9],
    requested: u32,
    changed: u32,
    info: u32,
    msbits: u32,
    rate_num: u32,
    rate_den: u32,
    fifo_size: c_ulong,
    sync: [u8; 16],
    reserved: [u8; 48],
}

impl HwParams {
    pub(super) fn new(format: u32, channels: u32, rate: u32) -> Self {
        let mut params = Self {
            flags: 0,
            masks: [[0; 8]; 3],
            reserved_masks: [[0; 8]; 5],
            intervals: [Interval::ANY; 12],
            reserved_intervals: [Interval::ZERO; 9],
            requested: u32::MAX,
            changed: 0,
            info: u32::MAX,
            msbits: 0,
            rate_num: 0,
            rate_den: 0,
            fifo_size: 0,
            sync: [0; 16],
            reserved: [0; 48],
        };
        params.masks[ACCESS][0] = 1 << RW_INTERLEAVED;
        params.masks[FORMAT][0] = 1 << format;
        params.masks[SUBFORMAT][0] = 1;
        params.intervals[CHANNELS] = Interval::exact(channels);
        params.intervals[RATE] = Interval::exact(rate);
        params
    }

    pub(super) fn preferred_sizes(&mut self, rate: u32, exact: bool) {
        let period = (rate / 50).max(1);
        let buffer = period * 8;
        let (period_tolerance, buffer_tolerance) = if exact {
            (0, 0)
        } else {
            (period / 8, buffer / 16)
        };
        self.intervals[PERIOD_SIZE] = Interval::around(period, period_tolerance);
        self.intervals[BUFFER_SIZE] = Interval::around(buffer, buffer_tolerance);
    }

    pub(super) fn can_pause(&self) -> bool {
        self.info & INFO_PAUSE != 0
    }

    pub(super) fn batched_period(&self) -> Option<NonZeroUsize> {
        let flags = INFO_BATCH | INFO_BLOCK_TRANSFER | INFO_SYNC_APPLPTR;
        if self.info & flags == flags {
            NonZeroUsize::new(self.period_and_buffer().0 as usize)
        } else {
            None
        }
    }

    fn period_and_buffer(&self) -> (c_ulong, c_ulong) {
        (self.intervals[PERIOD_SIZE].min.into(), self.intervals[BUFFER_SIZE].min.into())
    }
}

#[repr(C)]
struct SwParams {
    tstamp_mode: c_int,
    period_step: u32,
    sleep_min: u32,
    avail_min: c_ulong,
    xfer_align: c_ulong,
    start_threshold: c_ulong,
    stop_threshold: c_ulong,
    silence_threshold: c_ulong,
    silence_size: c_ulong,
    boundary: c_ulong,
    proto: u32,
    tstamp_type: u32,
    reserved: [u8; 56],
}

#[repr(C)]
struct Transfer {
    result: i64,
    buffer: *const c_void,
    frames: c_ulong,
}

const _: () = {
    assert!(size_of::<HwParams>() == 608);
    assert!(offset_of!(HwParams, masks) == 4);
    assert!(offset_of!(HwParams, intervals) == 260);
    assert!(offset_of!(HwParams, requested) == 512);
    assert!(offset_of!(HwParams, info) == 520);
    assert!(offset_of!(HwParams, fifo_size) == 536);
    assert!(size_of::<SwParams>() == 136);
    assert!(offset_of!(SwParams, avail_min) == 16);
    assert!(offset_of!(SwParams, proto) == 72);
    assert!(size_of::<Transfer>() == 24);
    assert!(offset_of!(Transfer, buffer) == 8);
    assert!(offset_of!(Transfer, frames) == 16);
};

const fn request<T>(direction: c_ulong, number: c_ulong) -> c_ulong {
    (direction << 30) | ((size_of::<T>() as c_ulong) << 16) | (0x41 << 8) | number
}

const HW_REFINE: c_ulong = request::<HwParams>(3, 0x10);
const HW_PARAMS: c_ulong = request::<HwParams>(3, 0x11);
const SW_PARAMS: c_ulong = request::<SwParams>(3, 0x13);
const DELAY: c_ulong = request::<i64>(2, 0x21);
const PREPARE: c_ulong = request::<()>(0, 0x40);
const DROP: c_ulong = request::<()>(0, 0x43);
const DRAIN: c_ulong = request::<()>(0, 0x44);
const PAUSE: c_ulong = request::<c_int>(1, 0x45);
const WRITEI_FRAMES: c_ulong = request::<Transfer>(1, 0x50);

unsafe extern "C" {
    unsafe fn ioctl(fd: c_int, request: c_int, ...) -> c_int;
    unsafe fn fcntl(fd: c_int, command: c_int, ...) -> c_int;
}

fn syscall_result(status: c_int) -> io::Result<()> {
    if status < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

pub(super) const INTERRUPT_RETRIES: usize = 16;

fn retry_interrupted(mut call: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    for _ in 0..INTERRUPT_RETRIES {
        match call() {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            result => return result,
        }
    }
    call()
}

pub(super) struct Pcm {
    file: File,
    frame_bytes: Option<NonZeroUsize>,
}

impl Pcm {
    pub(super) fn open(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(NONBLOCK)
            .open(path)?;
        if !file.metadata()?.file_type().is_char_device() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "expected a PCM character device"));
        }
        // SAFETY: file owns the descriptor and F_SETFL reads one int argument.
        retry_interrupted(|| syscall_result(unsafe { fcntl(file.as_raw_fd(), SETFL, 0_i32) }))?;
        Ok(Self { file, frame_bytes: None })
    }

    /// # Safety
    /// The request must take a writable pointer to T. Any pointers stored in T
    /// must also be valid for the kernel accesses specified by that request.
    unsafe fn ioctl_ptr<T>(&self, request: c_ulong, value: &mut T) -> io::Result<()> {
        // SAFETY: the caller matches T to the request; the fd and value live through the call.
        syscall_result(unsafe { ioctl(self.file.as_raw_fd(), request as c_int, &raw mut *value) })
    }

    fn ioctl_value(&self, request: c_ulong, value: c_ulong) -> io::Result<()> {
        // SAFETY: callers use only the PCM requests that take an integer or ignore the argument.
        retry_interrupted(|| syscall_result(unsafe { ioctl(self.file.as_raw_fd(), request as c_int, value) }))
    }

    pub(super) fn refine(&self, params: &mut HwParams) -> io::Result<()> {
        // SAFETY: HW_REFINE reads and writes HwParams.
        retry_interrupted(|| unsafe { self.ioctl_ptr(HW_REFINE, params) })
    }

    pub(super) fn apply_hw_params(&self, params: &mut HwParams) -> io::Result<()> {
        // SAFETY: HW_PARAMS reads and writes HwParams.
        retry_interrupted(|| unsafe { self.ioctl_ptr(HW_PARAMS, params) })
    }

    pub(super) fn configure(&mut self, params: &HwParams) -> io::Result<()> {
        let bits = params.intervals[FRAME_BITS].min as usize;
        let bytes = NonZeroUsize::new(bits / 8)
            .filter(|_| bits.is_multiple_of(8))
            .ok_or_else(|| io::Error::other("PCM returned an invalid frame width"))?;
        let (period, buffer) = params.period_and_buffer();
        let mut sw = SwParams {
            tstamp_mode: 0,
            period_step: 1,
            sleep_min: 0,
            avail_min: period,
            xfer_align: 1,
            start_threshold: period,
            stop_threshold: buffer,
            silence_threshold: 0,
            silence_size: 0,
            boundary: 0,
            proto: 0,
            tstamp_type: 0,
            reserved: [0; 56],
        };
        // SAFETY: SW_PARAMS reads and writes SwParams.
        retry_interrupted(|| unsafe { self.ioctl_ptr(SW_PARAMS, &mut sw) })?;
        self.prepare()?;
        self.frame_bytes = Some(bytes);
        Ok(())
    }

    pub(super) fn write(&self, data: &[u8]) -> io::Result<usize> {
        let frame_bytes = self.frame_bytes
            .filter(|&bytes| data.len().is_multiple_of(bytes.get()))
            .ok_or_else(|| io::Error::other("PCM transfer needs a negotiated frame width and whole frames"))?;
        let mut transfer = Transfer {
            result: 0,
            buffer: data.as_ptr().cast(),
            frames: (data.len() / frame_bytes) as c_ulong,
        };
        // SAFETY: WRITEI_FRAMES uses Transfer and reads the given whole frames from data.
        unsafe { self.ioctl_ptr(WRITEI_FRAMES, &mut transfer) }?;
        if transfer.result < 0 {
            let errno = i32::try_from(transfer.result)
                .ok()
                .and_then(i32::checked_neg)
                .ok_or_else(|| io::Error::other("PCM returned an invalid transfer error"))?;
            return Err(io::Error::from_raw_os_error(errno));
        }
        Ok(transfer.result as usize)
    }

    pub(super) fn delay(&self) -> io::Result<u64> {
        let mut frames = 0i64;
        // SAFETY: DELAY writes one signed LP64 frame count.
        retry_interrupted(|| unsafe { self.ioctl_ptr(DELAY, &mut frames) })?;
        Ok(frames.max(0) as u64)
    }

    pub(super) fn prepare(&self) -> io::Result<()> {
        self.ioctl_value(PREPARE, 0)
    }

    pub(super) fn drop_frames(&self) -> io::Result<()> {
        self.ioctl_value(DROP, 0)
    }

    pub(super) fn drain(&self) -> io::Result<()> {
        self.ioctl_value(DRAIN, 0)
    }

    pub(super) fn pause(&self, enabled: bool) -> io::Result<()> {
        // The kernel treats the PAUSE argument as a value despite its _IOW encoding.
        self.ioctl_value(PAUSE, c_ulong::from(enabled))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sink::AUDIO_HIGH_WATER;

    #[test]
    fn minimum_buffer_covers_scheduler_high_water_plus_one_period() {
        for rate in [8_000, 44_100, 48_000, 96_000, 192_000] {
            for exact in [true, false] {
                let mut params = HwParams::new(2, 2, rate);
                params.preferred_sizes(rate, exact);
                let buffer = params.intervals[BUFFER_SIZE].min;
                let period = params.intervals[PERIOD_SIZE].max;
                assert!(f64::from(buffer - period) / f64::from(rate) > AUDIO_HIGH_WATER);
            }
        }
    }

    #[test]
    fn bounded_sizes_allow_aligned_hda_periods_without_a_tiny_period() {
        let rate = 44_100;
        let mut params = HwParams::new(2, 2, rate);
        let aligned = |interval: Interval| {
            let step = 128 / 4;
            let first_aligned = interval.min.div_ceil(step) * step;
            (first_aligned..=interval.max).step_by(step as usize)
        };
        params.preferred_sizes(rate, true);
        assert_eq!(params.intervals[PERIOD_SIZE].min, 882);
        assert_eq!(aligned(params.intervals[PERIOD_SIZE]).next(), None);
        params.preferred_sizes(rate, false);
        let period = params.intervals[PERIOD_SIZE];
        let buffer = params.intervals[BUFFER_SIZE];
        assert_eq!(period.flags, INTEGER);
        assert_eq!(buffer.flags, INTEGER);
        assert!(period.min >= rate * 17 / 1_000);
        assert!(period.max <= rate * 23 / 1_000);
        assert!(aligned(period).any(|frames| aligned(buffer).any(|size| size == frames * 8)));
    }
}
