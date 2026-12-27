use std::f64::consts::PI;

/// Changes the sample rate with a windowed sinc filter, which leaves out what the lower one of the rates can't have.
pub struct Resampler {
    in_rate: u32,
    out_rate: u32,
    channels: usize,
    filter: Vec<f32>,
    /// How many input frames one output frame needs, half of them on each side.
    taps: usize,
    emitted: u64,
    pushed: u64,
    /// The input frame that `scratch` starts with. The first one is repeated in front of the input.
    start: i64,
    /// The input that is still needed, by channel.
    scratch: Vec<Vec<f32>>,
    /// The filter at the place of an output frame.
    weights: Vec<f32>,
}

/// The filter is made for this many places between two input frames, and for those in between by interpolation.
const PHASES: usize = 512;
/// How many zero crossings of the sinc the filter has on each side. More make the edge of the pass band steeper.
const CROSSINGS: usize = 32;
/// The shape of the Kaiser window: what the filter should leave out is at least 90 dB lower.
const KAISER_BETA: f64 = 9.0;
/// A higher ratio of rates only comes from damaged files, and would need a very long filter.
const LARGEST_RATIO: f64 = 16.0;

/// How many products are added up side by side, which the processor can do at once.
const LANES: usize = 8;

/// The filter for each place, one after the other.
fn filter(ratio: f64) -> (Vec<f32>, usize) {
    let stretch = ratio.clamp(1.0, LARGEST_RATIO);
    // The filter has whole groups of `LANES`.
    let half = ((CROSSINGS as f64 * stretch).ceil() as usize).next_multiple_of(LANES / 2);
    let window_top = bessel_i0(KAISER_BETA);
    let mut out = Vec::with_capacity((PHASES + 1) * 2 * half);
    for phase in 0..=PHASES {
        let place = phase as f64 / PHASES as f64;
        let row = (0..2 * half).map(|tap| {
            let distance = tap as f64 + 1.0 - half as f64 - place;
            let edge = distance / half as f64;
            let x = PI * distance / stretch;
            let sinc = if x == 0.0 { 1.0 } else { x.sin() / x };
            sinc * bessel_i0(KAISER_BETA * (1.0 - edge * edge).max(0.0).sqrt()) / window_top
        });
        let row: Vec<f64> = row.collect();
        let sum: f64 = row.iter().sum();
        out.extend(row.iter().map(|value| (value / sum) as f32));
    }
    (out, 2 * half)
}

/// The sum of the samples, each with its weight.
fn weighed(samples: &[f32], weights: &[f32]) -> f32 {
    let mut sums = [0.0; LANES];
    for (samples, weights) in samples.as_chunks::<LANES>().0.iter().zip(weights.as_chunks::<LANES>().0) {
        for ((sum, sample), weight) in sums.iter_mut().zip(samples).zip(weights) {
            *sum += sample * weight;
        }
    }
    sums.iter().sum()
}

/// The modified Bessel function of the first kind, of order 0.
fn bessel_i0(x: f64) -> f64 {
    let quarter = x * x / 4.0;
    let (mut sum, mut term, mut at) = (1.0, 1.0, 1.0);
    while term > sum * 1e-12 {
        term *= quarter / (at * at);
        sum += term;
        at += 1.0;
    }
    sum
}

impl Resampler {
    pub fn new(in_rate: u32, out_rate: u32, channels: usize) -> Result<Self, String> {
        if in_rate == 0 || out_rate == 0 {
            return Err("resampler needs positive sample rates".to_string());
        }
        if channels == 0 {
            return Err("resampler needs at least one channel".to_string());
        }
        let (filter, taps) = if in_rate == out_rate {
            (Vec::new(), 0)
        } else {
            filter(f64::from(in_rate) / f64::from(out_rate))
        };
        Ok(Resampler {
            in_rate,
            out_rate,
            channels,
            filter,
            taps,
            emitted: 0,
            pushed: 0,
            start: 0,
            scratch: vec![Vec::new(); channels],
            weights: Vec::new(),
        })
    }

    pub fn is_passthrough(&self) -> bool {
        self.in_rate == self.out_rate
    }

    pub fn in_rate(&self) -> u32 {
        self.in_rate
    }

    pub fn reset(&mut self) {
        self.emitted = 0;
        self.pushed = 0;
        self.start = 0;
        self.scratch.iter_mut().for_each(Vec::clear);
    }

    pub fn buffered_input_frames(&self) -> usize {
        self.scratch[0].len()
    }

    pub fn push(&mut self, input: &[f32], output: &mut Vec<f32>) -> Result<(), String> {
        if !input.len().is_multiple_of(self.channels) {
            return Err("resampler input must hold whole frames".to_string());
        }
        if self.is_passthrough() {
            output.extend_from_slice(input);
            return Ok(());
        }
        if input.is_empty() {
            return Ok(());
        }
        let ahead = if self.pushed == 0 { self.taps / 2 } else { 0 };
        self.start -= ahead as i64;
        for (channel, samples) in self.scratch.iter_mut().enumerate() {
            samples.extend(std::iter::repeat_n(input[channel], ahead));
            samples.extend(input.iter().skip(channel).step_by(self.channels));
        }
        self.pushed += (input.len() / self.channels) as u64;
        self.emit(output);
        Ok(())
    }

    /// The first input frame that the next output frame needs, and its place after the input frame before it.
    fn position(&self) -> (i64, f64) {
        let place = self.emitted * u64::from(self.in_rate);
        let out_rate = u64::from(self.out_rate);
        ((place / out_rate) as i64 + 1 - self.taps as i64 / 2, (place % out_rate) as f64 / out_rate as f64)
    }

    /// Gives the output frames for which there is enough input.
    fn emit(&mut self, output: &mut Vec<f32>) {
        let frames = self.scratch[0].len();
        loop {
            let (first, place) = self.position();
            let first = (first - self.start) as usize;
            if first + self.taps > frames {
                let done = first.min(frames);
                for samples in &mut self.scratch {
                    samples.drain(..done);
                }
                self.start += done as i64;
                return;
            }
            let phase = place * PHASES as f64;
            let row = phase as usize * self.taps;
            let share = phase.fract() as f32;
            let (before, after) = self.filter[row..row + 2 * self.taps].split_at(self.taps);
            self.weights.clear();
            self.weights.extend(before.iter().zip(after).map(|(before, after)| before + (after - before) * share));
            let needed = first..first + self.taps;
            output.extend(self.scratch.iter().map(|samples| weighed(&samples[needed.clone()], &self.weights)));
            self.emitted += 1;
        }
    }

    pub fn finish(&mut self, output: &mut Vec<f32>) -> Result<(), String> {
        if self.pushed > 0 {
            let whole = (u128::from(self.pushed) * u128::from(self.out_rate)).div_ceil(u128::from(self.in_rate));
            let remaining = whole.saturating_sub(u128::from(self.emitted)) as usize;
            let output_start = output.len();
            // The last frame is repeated, as the first one is in front.
            for samples in &mut self.scratch {
                let last = samples.last().copied().unwrap_or(0.0);
                samples.extend(std::iter::repeat_n(last, self.taps / 2 + 1));
            }
            self.emit(output);
            output.truncate(output_start + remaining * self.channels);
        }
        self.reset();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(rate: u32, freq: f32, frames: usize, channels: usize) -> Vec<f32> {
        let mut out = Vec::with_capacity(frames * channels);
        for frame in 0..frames {
            let sample = (2.0 * std::f32::consts::PI * freq * frame as f32 / rate as f32).sin();
            for _ in 0..channels {
                out.push(sample);
            }
        }
        out
    }

    fn rms(samples: &[f32]) -> f32 {
        (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
    }

    #[test]
    fn passthrough_is_bit_exact() {
        let mut resampler = Resampler::new(48000, 48000, 2).unwrap();
        let input = sine(48000, 440.0, 1024, 2);
        let mut output = Vec::new();
        resampler.push(&input, &mut output).unwrap();
        assert_eq!(output, input);
    }

    #[test]
    fn invalid_rates_are_rejected() {
        assert!(Resampler::new(0, 48000, 2).is_err());
        assert!(Resampler::new(48000, 0, 2).is_err());
        assert!(Resampler::new(48000, 48000, 0).is_err());
    }

    #[test]
    fn partial_frames_are_rejected() {
        let mut resampler = Resampler::new(48000, 44100, 2).unwrap();
        let mut output = Vec::new();
        assert!(resampler.push(&[0.1, 0.2, 0.3], &mut output).is_err());
    }

    #[test]
    fn preserves_tone_level_and_frequency() {
        let mut resampler = Resampler::new(48000, 44100, 2).unwrap();
        let input = sine(48000, 1000.0, 48000, 2);
        let mut output = Vec::new();
        for chunk in input.chunks(4096 * 2) {
            resampler.push(chunk, &mut output).unwrap();
        }
        resampler.finish(&mut output).unwrap();
        let seconds = (output.len() / 2) as f64 / 44100.0;
        assert!((0.99..1.01).contains(&seconds), "duration {seconds}");
        let level = rms(&output);
        assert!(
            (level - std::f32::consts::FRAC_1_SQRT_2).abs() < 0.01,
            "rms {level}"
        );
        let crossings = output
            .as_chunks::<2>()
            .0
            .iter()
            .map(|frame| frame[0])
            .collect::<Vec<_>>()
            .windows(2)
            .filter(|pair| (pair[0] < 0.0) != (pair[1] < 0.0))
            .count();
        assert!(
            (1950..2050).contains(&crossings),
            "zero crossings {crossings}"
        );
    }

    /// How far the output is from a tone of full scale, in dB.
    fn noise(in_rate: u32, out_rate: u32, freq: f64) -> f64 {
        let tone = |frame: usize, rate: u32| (std::f64::consts::TAU * freq * frame as f64 / f64::from(rate)).sin();
        let input: Vec<f32> = (0..in_rate as usize / 4).map(|frame| tone(frame, in_rate) as f32).collect();
        let mut resampler = Resampler::new(in_rate, out_rate, 1).unwrap();
        let mut output = Vec::new();
        resampler.push(&input, &mut output).unwrap();
        resampler.finish(&mut output).unwrap();
        assert_eq!(output.len(), (input.len() as u64 * u64::from(out_rate)).div_ceil(u64::from(in_rate)) as usize);
        // Without the ends, where the sound starts and stops.
        let middle = output.len() / 4..output.len() * 3 / 4;
        let is_kept = 2.0 * freq < f64::from(out_rate);
        let off: f64 = (middle.clone())
            .map(|frame| f64::from(output[frame]) - if is_kept { tone(frame, out_rate) } else { 0.0 })
            .map(|off| off * off)
            .sum();
        10.0 * (2.0 * off / middle.len() as f64).log10()
    }

    #[test]
    fn tones_stay_clean_and_in_time() {
        for (in_rate, out_rate, highest) in [
            (44100, 48000, 19500.0),
            (48000, 44100, 19500.0),
            (96000, 48000, 21000.0),
            (96000, 44100, 19500.0),
            (192000, 48000, 21000.0),
            (8000, 48000, 3500.0),
            (11025, 48000, 4900.0),
            (22050, 44100, 9800.0),
        ] {
            for freq in [100.0, 1000.0, highest / 2.0, highest] {
                let noise = noise(in_rate, out_rate, freq);
                assert!(noise < -85.0, "{freq} Hz from {in_rate} to {out_rate} Hz: {noise:.0} dB");
            }
        }
    }

    #[test]
    fn tones_above_the_new_rate_are_left_out() {
        for (in_rate, out_rate, freq) in [
            (96000, 48000, 27000.0),
            (96000, 48000, 40000.0),
            (192000, 44100, 60000.0),
            (48000, 32000, 18000.0),
        ] {
            let left = noise(in_rate, out_rate, freq);
            assert!(left < -85.0, "{freq} Hz from {in_rate} to {out_rate} Hz: {left:.0} dB");
        }
    }

    #[test]
    fn rates_of_damaged_files_are_quick() {
        for (in_rate, out_rate) in [(u32::MAX, 48000), (u32::MAX, 1), (1, 48000)] {
            let mut resampler = Resampler::new(in_rate, out_rate, 2).unwrap();
            let mut output = Vec::new();
            resampler.push(&[0.5; 64], &mut output).unwrap();
            assert!(output.iter().all(|sample| (sample - 0.5).abs() < 1e-5));
        }
    }

    #[test]
    fn split_push_matches_whole_push() {
        let input = sine(48000, 440.0, 8192, 2);
        let mut whole = Resampler::new(48000, 44100, 2).unwrap();
        let mut whole_out = Vec::new();
        whole.push(&input, &mut whole_out).unwrap();
        let mut split = Resampler::new(48000, 44100, 2).unwrap();
        let mut split_out = Vec::new();
        for chunk in input.chunks(997 * 2) {
            split.push(chunk, &mut split_out).unwrap();
        }
        assert_eq!(whole_out, split_out);
    }

    #[test]
    fn silence_stays_silent() {
        let mut resampler = Resampler::new(48000, 44100, 2).unwrap();
        let mut output = Vec::new();
        resampler.push(&vec![0.0; 4096], &mut output).unwrap();
        resampler.finish(&mut output).unwrap();
        assert!(!output.is_empty());
        assert!(output.iter().all(|sample| *sample == 0.0));
    }

    #[test]
    fn capacity_does_not_grow_per_push() {
        let mut resampler = Resampler::new(48000, 44100, 2).unwrap();
        let chunk = sine(48000, 440.0, 512, 2);
        let mut output = Vec::new();
        for _ in 0..4 {
            resampler.push(&chunk, &mut output).unwrap();
        }
        let capacity = resampler.scratch[0].capacity();
        for _ in 0..32 {
            resampler.push(&chunk, &mut output).unwrap();
        }
        assert_eq!(resampler.scratch[0].capacity(), capacity);
    }
}
