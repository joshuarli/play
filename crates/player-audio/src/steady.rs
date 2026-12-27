//! Sound that goes on when its device is pulled out, on the next device or without any until one is there.

use crate::resample::Resampler;
use crate::sink::{AudioSink, NullSink};
use std::time::{Duration, Instant};

/// How long a film without sound waits before it looks for a device again.
const NEXT_LOOK: Duration = Duration::from_secs(2);

type Opener = Box<dyn FnMut(usize, u32) -> Result<Box<dyn AudioSink>, String>>;

pub struct SteadySink {
    sink: Box<dyn AudioSink>,
    open: Opener,
    /// A film goes on without sound if there is no device. Without a picture nothing would be left of it.
    has_picture: bool,
    channels: usize,
    rate: u32,
    /// For a device that takes only another rate than the first one.
    resampler: Option<Resampler>,
    underruns: u64,
    is_paused: bool,
    silent_because: Option<String>,
    looked_at: Instant,
}

impl SteadySink {
    pub fn open(mut open: Opener, channels: usize, rate: u32, has_picture: bool) -> Result<Self, String> {
        let (sink, silent_because) = match open(channels, rate) {
            Ok(sink) => (sink, None),
            Err(cause) if has_picture => (Box::new(NullSink::new(channels, rate)) as Box<dyn AudioSink>, Some(cause)),
            Err(cause) => return Err(cause),
        };
        Ok(Self {
            channels: sink.channels(),
            rate: sink.rate(),
            sink,
            open,
            has_picture,
            resampler: None,
            underruns: 0,
            is_paused: false,
            silent_because,
            looked_at: Instant::now(),
        })
    }

    /// Goes on with the device that opens now. What the lost one had not played yet is gone.
    fn replace(&mut self, cause: String) -> Result<(), String> {
        self.underruns += self.sink.underruns();
        // The lost one has to be closed before its device can be opened again.
        self.fall_silent(cause);
        match (self.open)(self.channels, self.rate) {
            Ok(sink) => self.take(sink),
            Err(_) if self.has_picture => Ok(()),
            Err(_) => Err(self.silent_because.take().unwrap_or_default()),
        }
    }

    fn fall_silent(&mut self, cause: String) {
        self.sink = Box::new(NullSink::new(self.channels, self.rate));
        self.resampler = None;
        self.silent_because = Some(cause);
        self.looked_at = Instant::now();
    }

    fn take(&mut self, sink: Box<dyn AudioSink>) -> Result<(), String> {
        self.sink = sink;
        self.silent_because = None;
        self.resampler = match self.sink.rate() {
            rate if rate == self.rate => None,
            rate => Some(Resampler::new(self.rate, rate, self.channels)?),
        };
        Ok(())
    }

    /// Looks whether a device is there again, now and then while there is none.
    fn look_again(&mut self, wait: Duration) -> Result<(), String> {
        if self.silent_because.is_some() && self.looked_at.elapsed() >= wait {
            self.looked_at = Instant::now();
            if let Ok(sink) = (self.open)(self.channels, self.rate) {
                self.take(sink)?;
            }
        }
        Ok(())
    }

    fn write_fitted(&mut self, frames: &[f32]) -> Result<(), String> {
        let mut resampled = Vec::new();
        let frames = match &mut self.resampler {
            Some(resampler) => {
                resampler.push(frames, &mut resampled)?;
                &resampled[..]
            }
            None => frames,
        };
        self.write_as_is(frames)
    }

    /// Writes frames that have the rate of the device.
    fn write_as_is(&mut self, frames: &[f32]) -> Result<(), String> {
        match (self.channels, self.sink.channels()) {
            (from, to) if from == to => self.sink.write(frames),
            (1, to) => self.sink.write(&frames.iter().flat_map(|sample| std::iter::repeat_n(*sample, to)).collect::<Vec<_>>()),
            (from, to) => {
                let mean = |frame: &[f32]| frame.iter().sum::<f32>() / from as f32;
                self.sink.write(&frames.chunks_exact(from).flat_map(|frame| std::iter::repeat_n(mean(frame), to)).collect::<Vec<_>>())
            }
        }
    }

    /// Does it once more on the next device if this one fails, and then without sound.
    fn steadily(&mut self, mut act: impl FnMut(&mut Self) -> Result<(), String>) -> Result<(), String> {
        let Err(cause) = act(self) else {
            return Ok(());
        };
        self.replace(cause)?;
        let Err(cause) = act(self) else {
            return Ok(());
        };
        if !self.has_picture {
            return Err(cause);
        }
        self.fall_silent(cause);
        act(self)
    }
}

impl AudioSink for SteadySink {
    fn write(&mut self, frames: &[f32]) -> Result<(), String> {
        // These are mistakes of the caller, for which no device is at fault.
        if !frames.len().is_multiple_of(self.channels) {
            return Err("sink write must hold whole frames".to_owned());
        }
        if self.is_paused {
            return Err("sink is paused".to_owned());
        }
        self.look_again(NEXT_LOOK)?;
        self.steadily(|sink| sink.write_fitted(frames))
    }

    fn channels(&self) -> usize {
        self.channels
    }

    fn rate(&self) -> u32 {
        self.rate
    }

    fn queued_frames(&self) -> u64 {
        let queued = self.sink.queued_frames();
        match self.sink.rate() {
            rate if rate == self.rate || rate == 0 => queued,
            rate => (queued as u128 * self.rate as u128 / rate as u128) as u64,
        }
    }

    fn pause(&mut self) -> Result<(), String> {
        self.is_paused = true;
        self.sink.pause()
    }

    fn resume(&mut self) -> Result<(), String> {
        self.is_paused = false;
        self.steadily(|sink| sink.sink.resume())
    }

    fn flush(&mut self) -> Result<(), String> {
        if let Some(resampler) = &mut self.resampler {
            resampler.reset();
        }
        self.sink.flush()
    }

    fn finish(&mut self) -> Result<(), String> {
        self.steadily(|sink| {
            let mut tail = Vec::new();
            if let Some(resampler) = &mut sink.resampler {
                resampler.finish(&mut tail)?;
            }
            if !tail.is_empty() {
                sink.write_as_is(&tail)?;
            }
            sink.sink.finish()
        })
    }

    fn underruns(&self) -> u64 {
        self.underruns + self.sink.underruns()
    }

    fn backend_name(&self) -> &'static str {
        self.sink.backend_name()
    }

    fn silent_because(&self) -> Option<&str> {
        self.silent_because.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    /// Takes so many writes, and then it's pulled out.
    struct Device {
        name: &'static str,
        shape: (usize, u32),
        writes_left: usize,
        is_paused: bool,
        heard: Rc<RefCell<Vec<(&'static str, f32)>>>,
    }

    impl AudioSink for Device {
        fn write(&mut self, frames: &[f32]) -> Result<(), String> {
            assert!(!self.is_paused, "{}", self.name);
            self.writes_left = self.writes_left.checked_sub(1).ok_or(format!("{} is gone", self.name))?;
            self.heard.borrow_mut().extend(frames.iter().map(|sample| (self.name, *sample)));
            Ok(())
        }
        fn channels(&self) -> usize {
            self.shape.0
        }
        fn rate(&self) -> u32 {
            self.shape.1
        }
        fn queued_frames(&self) -> u64 {
            10
        }
        fn pause(&mut self) -> Result<(), String> {
            self.is_paused = true;
            Ok(())
        }
        fn resume(&mut self) -> Result<(), String> {
            self.is_paused = false;
            Ok(())
        }
        fn flush(&mut self) -> Result<(), String> {
            Ok(())
        }
        fn underruns(&self) -> u64 {
            1
        }
        fn backend_name(&self) -> &'static str {
            self.name
        }
    }

    type Heard = Rc<RefCell<Vec<(&'static str, f32)>>>;

    /// Opens these devices, one after the other, each with its shape and the writes it takes.
    fn opener(devices: &[(&'static str, (usize, u32), usize)], heard: &Heard) -> Opener {
        let (mut devices, heard) = (devices.to_vec().into_iter(), heard.clone());
        Box::new(move |_, _| {
            let (name, shape, writes_left) = devices.next().ok_or("no device")?;
            Ok(Box::new(Device { name, shape, writes_left, is_paused: false, heard: heard.clone() }))
        })
    }

    #[test]
    fn a_film_plays_without_a_sound_device_and_music_does_not() {
        let open = || -> Opener { Box::new(|_, _| Err("no device".to_owned())) };
        assert_eq!(SteadySink::open(open(), 2, 48_000, false).err().as_deref(), Some("no device"));
        let mut sink = SteadySink::open(open(), 2, 44_100, true).expect("a film opens");
        assert_eq!((sink.silent_because(), sink.backend_name()), (Some("no device"), "null"));
        assert_eq!((sink.channels(), sink.rate()), (2, 44_100));
        sink.write(&[0.5; 200]).expect("sound is taken");
        assert!(sink.queued_frames() > 0, "the film keeps its time");
    }

    #[test]
    fn the_next_device_goes_on_where_the_first_was_pulled_out() {
        let heard = Heard::default();
        let devices = [("usb", (2, 48_000), 2), ("hda", (2, 48_000), 2)];
        for has_picture in [true, false] {
            heard.borrow_mut().clear();
            let mut sink = SteadySink::open(opener(&devices, &heard), 2, 48_000, has_picture).expect("opens");
            let mut results = Vec::new();
            for sample in [0.1, 0.2, 0.3, 0.4, 0.5] {
                results.push(sink.write(&[sample; 2]));
            }
            let expected = [("usb", 0.1), ("usb", 0.2), ("hda", 0.3), ("hda", 0.4)].map(|sample| [sample; 2]).concat();
            assert_eq!(*heard.borrow(), expected);
            assert!(results[..4].iter().all(Result::is_ok), "{results:?}");
            // With the last device gone, a film goes on without sound, and music ends.
            assert_eq!(results[4], if has_picture { Ok(()) } else { Err("hda is gone".to_owned()) });
            assert_eq!(sink.silent_because(), has_picture.then_some("hda is gone"));
            assert_eq!(sink.underruns(), 2);
        }
    }

    #[test]
    fn the_sound_comes_back_with_a_device() {
        let heard = Heard::default();
        let devices = [("usb", (2, 48_000), 1), ("none", (0, 0), 0), ("usb", (2, 44_100), 9)];
        let mut open = opener(&devices, &heard);
        let open = Box::new(move |channels, rate| open(channels, rate).and_then(|sink| if sink.rate() == 0 { Err("none".to_owned()) } else { Ok(sink) }));
        let mut sink = SteadySink::open(open, 2, 48_000, true).expect("opens");
        for _ in 0..3 {
            sink.write(&[0.1; 200]).expect("goes on");
        }
        assert_eq!((sink.silent_because(), heard.borrow().len()), (Some("usb is gone"), 200));
        sink.look_again(NEXT_LOOK).expect("too soon to look");
        assert_eq!(sink.backend_name(), "null");
        sink.look_again(Duration::ZERO).expect("finds it");
        sink.write(&[0.1; 200]).expect("plays");
        assert_eq!((sink.silent_because(), sink.backend_name()), (None, "usb"));
        sink.finish().expect("plays the end");
        assert!((370..=384).contains(&heard.borrow().len()), "{}", heard.borrow().len());
    }

    #[test]
    fn the_next_device_can_have_another_shape() {
        let heard = Heard::default();
        let devices = [("usb", (1, 48_000), 0), ("hda", (2, 24_000), 9)];
        let mut sink = SteadySink::open(opener(&devices, &heard), 1, 48_000, false).expect("opens");
        sink.write(&[0.5; 100]).expect("goes on");
        assert_eq!((sink.channels(), sink.rate(), sink.queued_frames()), (1, 48_000, 20));
        sink.finish().expect("plays the end");
        let heard = heard.borrow();
        assert!((96..=100).contains(&heard.len()), "{}", heard.len());
        assert!(heard.iter().all(|(_, sample)| (sample - 0.5).abs() < 1e-6));
    }

    #[test]
    fn a_device_pulled_out_during_a_pause_is_replaced_after_it() {
        let heard = Heard::default();
        let devices = [("usb", (2, 48_000), 1), ("hda", (2, 48_000), 9)];
        let mut sink = SteadySink::open(opener(&devices, &heard), 2, 48_000, false).expect("opens");
        sink.write(&[0.1; 2]).expect("plays");
        sink.pause().expect("pauses");
        assert!(sink.write(&[0.2; 2]).is_err(), "nothing plays in a pause");
        assert_eq!(sink.backend_name(), "usb");
        sink.resume().expect("goes on");
        sink.write(&[0.3; 2]).expect("plays");
        assert_eq!(*heard.borrow(), [("usb", 0.1), ("usb", 0.1), ("hda", 0.3), ("hda", 0.3)]);
    }
}
