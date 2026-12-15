#[path = "backend_alsa/uapi.rs"]
mod uapi;

use crate::sink::AudioSink;
use crate::underrun::Underruns;
use std::cell::Cell;
use std::io;
use std::num::NonZeroUsize;
use std::ops::Range;
use std::path::{Path, PathBuf};
use uapi::{EBADFD, EINVAL, ENODEV, ENOSYS, EPIPE, ESTRPIPE, HwParams, INTERRUPT_RETRIES, Pcm};

const MAX_RECOVERIES_WITHOUT_PROGRESS: usize = 3;

#[derive(Clone, Copy)]
enum Format {
    S16Le = 2,
    S32Le = 10,
}

impl Format {
    fn bytes(self) -> usize {
        match self {
            Self::S16Le => 2,
            Self::S32Le => 4,
        }
    }

    fn encode(self, samples: &[f32], bytes: &mut Vec<u8>) {
        bytes.reserve(samples.len() * self.bytes());
        match self {
            Self::S16Le => {
                for &sample in samples {
                    let pcm = (sample * 32768.0).round() as i16;
                    bytes.extend(pcm.to_le_bytes());
                }
            }
            Self::S32Le => {
                for &sample in samples {
                    let pcm = (sample as f64 * 2147483648.0).round() as i32;
                    bytes.extend(pcm.to_le_bytes());
                }
            }
        }
    }
}

fn pcm_address(name: &str) -> Option<(u32, u32)> {
    let (card, device) = name.strip_prefix("pcmC")?.strip_suffix('p')?.split_once('D')?;
    if ![card, device].into_iter().all(|index| index.bytes().all(|byte| byte.is_ascii_digit())) {
        return None;
    }
    Some((card.parse().ok()?, device.parse().ok()?))
}

fn pcm_paths(device: &str) -> Result<Vec<PathBuf>, String> {
    let directory = Path::new("/dev/snd");
    if !matches!(device, "default" | "auto") {
        let name = device.strip_prefix("/dev/snd/").unwrap_or(device);
        if pcm_address(name).is_none() {
            return Err(format!("invalid ALSA playback device '{device}'; expected pcmC<card>D<device>p"));
        }
        return Ok(vec![directory.join(name)]);
    }
    let entries = directory.read_dir().map_err(|error| format!("enumerate ALSA playback devices: {error}"))?;
    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| format!("enumerate ALSA playback devices: {error}"))?;
        if let Some(address) = entry.file_name().to_str().and_then(pcm_address) {
            paths.push((address, entry.path()));
        }
    }
    paths.sort_unstable();
    Ok(paths.into_iter().map(|(_, path)| path).collect())
}

struct Negotiated {
    params: HwParams,
    format: Format,
    channels: usize,
    rate: u32,
}

fn negotiate(pcm: &Pcm, channels: u32, rate: u32) -> io::Result<Negotiated> {
    for count in [channels, 2].into_iter().take(if channels == 2 { 1 } else { 2 }) {
        for hz in [rate, 48_000].into_iter().take(if rate == 48_000 { 1 } else { 2 }) {
            for format in [Format::S16Le, Format::S32Le] {
                for exact in [true, false] {
                    let mut params = HwParams::new(format as u32, count, hz);
                    params.preferred_sizes(hz, exact);
                    let result = pcm.refine(&mut params).and_then(|()| pcm.apply_hw_params(&mut params));
                    match result {
                        Ok(()) => {
                            return Ok(Negotiated {
                                params,
                                format,
                                channels: count as usize,
                                rate: hz,
                            });
                        }
                        Err(error) if error.raw_os_error() == Some(EINVAL) => {}
                        Err(error) => return Err(error),
                    }
                }
            }
        }
    }
    Err(io::Error::new(io::ErrorKind::Unsupported, "no compatible interleaved PCM format, channel count and rate"))
}

fn write_frames(
    frames: usize,
    mut write: impl FnMut(Range<usize>) -> io::Result<usize>,
    mut prepare: impl FnMut(i32) -> io::Result<()>,
    underruns: &mut Underruns,
) -> io::Result<()> {
    let mut offset = 0;
    let mut recoveries = 0;
    let mut interrupts = 0;
    while offset < frames {
        match write(offset..frames) {
            Ok(count) if count > 0 && count <= frames - offset => {
                offset += count;
                recoveries = 0;
                interrupts = 0;
                underruns.data();
            }
            Ok(count) => return Err(io::Error::other(format!("invalid ALSA transfer of {count} frames"))),
            Err(error) if error.kind() == io::ErrorKind::Interrupted
                && interrupts < INTERRUPT_RETRIES =>
            {
                interrupts += 1;
            }
            Err(error) => {
                match error.raw_os_error() {
                    Some(reason @ (EPIPE | ESTRPIPE)) if recoveries < MAX_RECOVERIES_WITHOUT_PROGRESS => {
                        recoveries += 1;
                        if reason == EPIPE {
                            underruns.starved();
                        }
                        // PREPARE also resets a suspended stream when RESUME is unavailable.
                        prepare(reason)?;
                    }
                    _ => return Err(error),
                }
            }
        }
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Prepared,
    Active,
    Paused,
    HardwarePaused,
    Drained,
}

pub struct AlsaSink {
    pcm: Pcm,
    channels: usize,
    rate: u32,
    format: Format,
    encoded: Vec<u8>,
    can_pause: bool,
    batched_period: Option<NonZeroUsize>,
    state: State,
    lost: Cell<bool>,
    last_delay: Cell<u64>,
    underruns: Underruns,
}

impl AlsaSink {
    pub fn open(device: &str, channels: usize, rate: u32) -> Result<Self, String> {
        if !(1..=32).contains(&channels) || rate == 0 {
            return Err("ALSA needs 1–32 channels and a positive rate".into());
        }
        let mut error = "no ALSA playback devices in /dev/snd".into();
        for path in pcm_paths(device)? {
            match Self::open_pcm(&path, channels as u32, rate) {
                Ok(sink) => return Ok(sink),
                Err(cause) => error = format!("ALSA {}: {cause}", path.display()),
            }
        }
        Err(error)
    }

    fn open_pcm(path: &Path, channels: u32, rate: u32) -> io::Result<Self> {
        let mut pcm = Pcm::open(path)?;
        let Negotiated { params, format, channels, rate } = negotiate(&pcm, channels, rate)?;
        pcm.configure(&params)?;
        Ok(Self {
            pcm,
            channels,
            rate,
            format,
            encoded: Vec::new(),
            can_pause: params.can_pause(),
            batched_period: params.batched_period(),
            state: State::Prepared,
            lost: Cell::new(false),
            last_delay: Cell::new(0),
            underruns: Underruns::new(),
        })
    }

    fn result<T>(&self, operation: &str, result: io::Result<T>) -> Result<T, String> {
        self.result_with_delay(operation, result, || self.pcm.delay())
    }

    fn result_with_delay<T>(
        &self,
        operation: &str,
        result: io::Result<T>,
        delay: impl FnOnce() -> io::Result<u64>,
    ) -> Result<T, String> {
        result.map_err(|error| {
            let disconnected = match error.raw_os_error() {
                Some(ENODEV) => true,
                Some(EBADFD) => delay().is_err_and(|error| error.raw_os_error() == Some(ENODEV)),
                _ => false,
            };
            if disconnected {
                self.lost.set(true);
                self.last_delay.set(0);
                return format!("ALSA {operation}: playback device disconnected ({error})");
            }
            format!("ALSA {operation}: {error}")
        })
    }

    fn resume_hardware(
        &mut self,
        release: io::Result<()>,
        prepare: impl FnOnce(&Pcm) -> io::Result<()>,
    ) -> Result<(), String> {
        match release {
            Err(error) if matches!(error.raw_os_error(), Some(EBADFD | ESTRPIPE)) => {
                self.result("PREPARE after pause release", prepare(&self.pcm))?;
                self.last_delay.set(0);
                self.state = State::Prepared;
            }
            result => {
                self.result("PAUSE release", result)?;
                self.state = State::Active;
                self.underruns.data();
            }
        }
        Ok(())
    }

    fn frame_bytes(&self) -> usize {
        self.channels * self.format.bytes()
    }

    fn transfer_encoded(&mut self, frames: usize) -> Result<(), String> {
        let frame_bytes = self.frame_bytes();
        let result = write_frames(
            frames,
            |range| {
                let bytes = range.start * frame_bytes..range.end * frame_bytes;
                self.pcm.write(&self.encoded[bytes])
            },
            |_| {
                self.pcm.prepare()?;
                self.last_delay.set(0);
                Ok(())
            },
            &mut self.underruns,
        );
        if let Err(error) = self.result("WRITEI_FRAMES", result) {
            self.encoded.clear();
            return Err(error);
        }
        self.encoded.drain(..frames * frame_bytes);
        self.state = State::Active;
        Ok(())
    }

    fn drain(&mut self) -> Result<(), String> {
        if let Some(period) = self.batched_period
            && !self.encoded.is_empty()
        {
            if self.state == State::HardwarePaused {
                self.resume()?;
            }
            self.encoded.resize(period.get() * self.frame_bytes(), 0);
            self.transfer_encoded(period.get())?;
        }
        self.result("DRAIN", self.pcm.drain())?;
        self.last_delay.set(0);
        self.state = State::Drained;
        Ok(())
    }
}

impl AudioSink for AlsaSink {
    fn write(&mut self, frames: &[f32]) -> Result<(), String> {
        if !frames.len().is_multiple_of(self.channels) {
            return Err("sink write must hold whole frames".into());
        }
        if matches!(self.state, State::Paused | State::HardwarePaused) {
            return Err("ALSA sink is paused".into());
        }
        if frames.is_empty() {
            return Ok(());
        }
        if self.lost.get() {
            return self.result("WRITEI_FRAMES", Err(io::Error::from_raw_os_error(ENODEV)));
        }
        self.format.encode(frames, &mut self.encoded);
        let mut ready = self.encoded.len() / self.frame_bytes();
        if let Some(period) = self.batched_period {
            // Virtio-snd submits only complete periods and can retain a partial period after DROP.
            ready -= ready % period;
        }
        if ready > 0 {
            self.transfer_encoded(ready)?;
        }
        Ok(())
    }

    fn channels(&self) -> usize {
        self.channels
    }

    fn rate(&self) -> u32 {
        self.rate
    }

    fn queued_frames(&self) -> u64 {
        if self.lost.get() {
            return 0;
        }
        let buffered = (self.encoded.len() / self.frame_bytes()) as u64;
        if !matches!(self.state, State::Active | State::HardwarePaused) {
            return buffered;
        }
        match self.pcm.delay() {
            Ok(frames) => self.last_delay.set(frames),
            Err(error) if error.raw_os_error() == Some(ENODEV) => {
                self.lost.set(true);
                self.last_delay.set(0);
                return 0;
            }
            Err(error) if matches!(error.raw_os_error(), Some(EPIPE | ESTRPIPE)) => {
                self.last_delay.set(0);
            }
            Err(_) => {}
        }
        self.last_delay.get().saturating_add(buffered)
    }

    fn pause(&mut self) -> Result<(), String> {
        match self.state {
            State::Active => {
                // A short transfer can leave the kernel PREPARED below start_threshold.
                match self.can_pause.then(|| self.pcm.pause(true)) {
                    Some(Ok(())) => self.state = State::HardwarePaused,
                    Some(Err(error)) if !matches!(error.raw_os_error(), Some(EBADFD | ENOSYS)) => {
                        return self.result("PAUSE", Err(error));
                    }
                    _ => {
                        self.drain()?;
                        self.result("PREPARE after pause", self.pcm.prepare())?;
                        self.state = State::Paused;
                    }
                }
            }
            State::Prepared => self.state = State::Paused,
            State::Paused | State::HardwarePaused | State::Drained => {}
        }
        self.underruns.pause();
        Ok(())
    }

    fn resume(&mut self) -> Result<(), String> {
        match self.state {
            State::HardwarePaused => {
                self.resume_hardware(self.pcm.pause(false), Pcm::prepare)?;
            }
            State::Paused => self.state = State::Prepared,
            _ => {}
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<(), String> {
        let paused = matches!(self.state, State::Paused | State::HardwarePaused);
        self.result("DROP", self.pcm.drop_frames())?;
        self.last_delay.set(0);
        self.encoded.clear();
        self.result("PREPARE after DROP", self.pcm.prepare())?;
        self.state = if paused { State::Paused } else { State::Prepared };
        self.underruns.flush();
        Ok(())
    }

    fn finish(&mut self) -> Result<(), String> {
        if self.state != State::Drained {
            self.drain()?;
        }
        self.underruns.finish();
        Ok(())
    }

    fn underruns(&self) -> u64 {
        self.underruns.count()
    }

    fn backend_name(&self) -> &'static str {
        "alsa"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sink_without_pcm() -> io::Result<AlsaSink> {
        Ok(AlsaSink {
            pcm: Pcm::open(Path::new("/dev/null"))?,
            channels: 2,
            rate: 48_000,
            format: Format::S16Le,
            encoded: Vec::new(),
            can_pause: true,
            batched_period: None,
            state: State::Active,
            lost: Cell::new(false),
            last_delay: Cell::new(960),
            underruns: Underruns::new(),
        })
    }

    #[test]
    fn bad_fd_from_write_or_drain_marks_device_lost_only_if_delay_reports_enodev()
        -> io::Result<()>
    {
        for operation in ["WRITEI_FRAMES", "DRAIN"] {
            let sink = sink_without_pcm()?;
            let bad_fd = || Err::<(), _>(io::Error::from_raw_os_error(EBADFD));
            let result = sink.result_with_delay(operation, bad_fd(), || Ok(960));
            assert!(result.is_err_and(|error| !error.contains("disconnected")));
            assert!(!sink.lost.get());
            assert_eq!(sink.last_delay.get(), 960);

            let result = sink.result_with_delay(operation, bad_fd(), || {
                Err(io::Error::from_raw_os_error(ENODEV))
            });
            assert!(result.is_err_and(|error| error.contains("playback device disconnected")));
            assert!(sink.lost.get());
            assert_eq!(sink.last_delay.get(), 0);
            assert_eq!(sink.queued_frames(), 0);
        }
        Ok(())
    }

    #[test]
    fn suspended_hardware_pause_prepares_and_unpauses() -> Result<(), Box<dyn std::error::Error>> {
        for errno in [EBADFD, ESTRPIPE] {
            let mut sink = sink_without_pcm()?;
            sink.state = State::HardwarePaused;
            let mut prepares = 0;
            sink.resume_hardware(Err(io::Error::from_raw_os_error(errno)), |_| {
                prepares += 1;
                Ok(())
            })?;
            assert_eq!(prepares, 1);
            assert!(sink.state == State::Prepared);
            assert_eq!(sink.last_delay.get(), 0);
            sink.write(&[])?;
        }
        Ok(())
    }

    #[test]
    fn only_playback_node_names_are_accepted() {
        assert_eq!(pcm_address("pcmC12D3p"), Some((12, 3)));
        for invalid in ["null", "pcmC0D0c", "pcmC+0D0p", "pcmC0D/p", "../pcmC0D0p"] {
            assert_eq!(pcm_address(invalid), None, "{invalid}");
        }
    }

    #[test]
    fn integer_encoding_clips_and_preserves_order() {
        let signal = [-1.5, 1.5, 0.5, -0.25, f32::NAN];
        let mut bytes = Vec::new();
        Format::S16Le.encode(&signal, &mut bytes);
        assert_eq!(bytes, [i16::MIN, i16::MAX, 16384, -8192, 0].map(i16::to_le_bytes).concat());
        bytes.clear();
        Format::S32Le.encode(&signal, &mut bytes);
        assert_eq!(bytes, [i32::MIN, i32::MAX, 1073741824, -536870912, 0].map(i32::to_le_bytes).concat());
    }

    #[test]
    fn interruption_and_recovery_retry_only_pending_frames() {
        let mut ranges = Vec::new();
        let mut outcomes = [
            Ok(3),
            Err(io::Error::from(io::ErrorKind::Interrupted)),
            Err(io::Error::from_raw_os_error(EPIPE)),
            Err(io::Error::from_raw_os_error(ESTRPIPE)),
            Ok(2),
            Ok(1),
        ].into_iter();
        let mut prepares = 0;
        let mut underruns = Underruns::new();
        let result = write_frames(6, |range| {
            ranges.push(range);
            outcomes.next().unwrap()
        }, |_| {
            prepares += 1;
            Ok(())
        }, &mut underruns);
        assert!(result.is_ok());
        assert_eq!(ranges, [0..6, 3..6, 3..6, 3..6, 3..6, 5..6]);
        assert_eq!(prepares, 2);
        assert_eq!(underruns.count(), 1);
    }

    #[test]
    fn successive_underruns_without_progress_stop_at_the_limit() {
        let mut prepares = 0;
        let result = write_frames(6, |_| Err(io::Error::from_raw_os_error(EPIPE)), |_| {
            prepares += 1;
            Ok(())
        }, &mut Underruns::new());
        assert_eq!(result.unwrap_err().raw_os_error(), Some(EPIPE));
        assert_eq!(prepares, MAX_RECOVERIES_WITHOUT_PROGRESS);
    }

    #[test]
    fn interrupted_writes_have_a_finite_retry_budget() {
        let mut attempts = 0;
        let result = write_frames(6, |_| {
            attempts += 1;
            Err(io::Error::from(io::ErrorKind::Interrupted))
        }, |_| {
            panic!("EINTR must not run PREPARE");
        }, &mut Underruns::new());
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert_eq!(attempts, INTERRUPT_RETRIES + 1);
    }

    #[test]
    fn invalid_progress_and_device_loss_are_terminal() {
        for outcome in [Ok(0), Ok(7), Err(io::Error::from_raw_os_error(ENODEV))] {
            let mut outcome = Some(outcome);
            let result = write_frames(6, |_| outcome.take().unwrap(), |_| {
                panic!("terminal write result must not run PREPARE");
            }, &mut Underruns::new());
            assert!(result.is_err());
        }
    }
}
