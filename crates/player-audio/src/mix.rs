use symphonia::core::audio::{ChannelLabel, Channels, Position};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    Mono,
    Stereo,
}

impl Layout {
    pub fn channels(&self) -> usize {
        match self {
            Layout::Mono => 1,
            Layout::Stereo => 2,
        }
    }

    pub fn channel_mask(&self) -> u64 {
        match self {
            Layout::Mono => Position::FRONT_CENTER.bits(),
            Layout::Stereo => {
                Position::FRONT_LEFT.bits() | Position::FRONT_RIGHT.bits()
            }
        }
    }
}

pub fn layout_of(channels: &Channels) -> Option<Layout> {
    match channels {
        Channels::Positioned(positions) => {
            let bits = positions.bits();
            if bits.count_ones() == 1 {
                Some(Layout::Mono)
            } else if bits
                == (Position::FRONT_LEFT.bits() | Position::FRONT_RIGHT.bits())
            {
                Some(Layout::Stereo)
            } else {
                None
            }
        }
        Channels::Discrete(1) => Some(Layout::Mono),
        Channels::Discrete(2) => Some(Layout::Stereo),
        _ => None,
    }
}

/// The position of each channel, in the order of the samples in a frame.
fn positions(channels: &Channels) -> Vec<Position> {
    let bits = match channels {
        Channels::Positioned(positions) => positions.bits(),
        Channels::Discrete(count) => Position::usual_for_count(u32::from(*count)).map_or(0, |positions| positions.bits()),
        Channels::Custom(labels) => {
            let place = |label: &ChannelLabel| if let ChannelLabel::Positioned(position) = label { Some(*position) } else { None };
            return labels.iter().map_while(place).collect();
        }
        _ => 0,
    };
    (0..u64::BITS).map(|shift| 1 << shift).filter(|bit| bits & bit != 0).map(Position::from_bits_retain).collect()
}

/// How much of a channel goes to the left and to the right. The LFE channels are deliberately omitted.
fn stereo_gains(position: Position) -> (f32, f32) {
    match position {
        Position::FRONT_LEFT | Position::FRONT_LEFT_CENTER | Position::FRONT_LEFT_WIDE => (1.0, 0.0),
        Position::FRONT_RIGHT | Position::FRONT_RIGHT_CENTER | Position::FRONT_RIGHT_WIDE => (0.0, 1.0),
        Position::FRONT_CENTER => (CENTRE_MIX, CENTRE_MIX),
        Position::REAR_LEFT | Position::SIDE_LEFT | Position::TOP_FRONT_LEFT | Position::TOP_REAR_LEFT => (CENTRE_MIX, 0.0),
        Position::REAR_RIGHT | Position::SIDE_RIGHT | Position::TOP_FRONT_RIGHT | Position::TOP_REAR_RIGHT => (0.0, CENTRE_MIX),
        Position::LFE1 | Position::LFE2 => (0.0, 0.0),
        // The rear centre and the others: as loud as a surround channel, between the two sides.
        _ => (0.5, 0.5),
    }
}

const CENTRE_MIX: f32 = std::f32::consts::FRAC_1_SQRT_2;

pub fn mix_into(input: &[f32], from: &Channels, to: Layout, output: &mut Vec<f32>) {
    let from_count = from.count();
    assert!(from_count > 0, "mixer needs at least one input channel");
    assert!(
        input.len().is_multiple_of(from_count),
        "mixer input must hold whole frames"
    );
    let to_count = to.channels();
    if layout_of(from) == Some(to) {
        output.clear();
        output.extend_from_slice(input);
        return;
    }
    let frames = input.len() / from_count;
    output.clear();
    output.reserve(frames * to_count);
    if from_count == 1 {
        for frame in input.as_chunks::<1>().0 {
            for _ in 0..to_count {
                output.push(frame[0]);
            }
        }
        return;
    }
    let positions = positions(from);
    // Channels that have no place, like those of an Ambisonic recording, start with one that holds the sound from
    // all around.
    let gains: Vec<(f32, f32)> = (0..from_count)
        .map(|index| match positions.get(index) {
            Some(position) => stereo_gains(*position),
            None if positions.is_empty() && index == 0 => (CENTRE_MIX, CENTRE_MIX),
            None => (0.0, 0.0),
        })
        .collect();
    let mix = |frame: &[f32], gain: fn(&(f32, f32)) -> f32| -> f32 {
        frame.iter().zip(&gains).map(|(sample, gains)| sample * gain(gains)).sum()
    };
    for frame in input.chunks_exact(from_count) {
        match to {
            // Half of each side. The sum may exceed full scale.
            Layout::Mono => output.push(mix(frame, |(left, right)| (left + right) / 2.0)),
            Layout::Stereo => {
                output.push(mix(frame, |(left, _)| *left));
                output.push(mix(frame, |(_, right)| *right));
            }
        }
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn seven_one_and_side_five_one_downmix_by_position() {
        let side = Channels::Positioned(
            Position::FRONT_LEFT
                | Position::FRONT_RIGHT
                | Position::FRONT_CENTER
                | Position::LFE1
                | Position::SIDE_LEFT
                | Position::SIDE_RIGHT,
        );
        let mut output = Vec::new();
        mix_into(&[0.0, 0.0, 0.0, 0.0, 1.0, 0.0], &side, Layout::Stereo, &mut output);
        assert!((output[0] - CENTRE_MIX).abs() < 1e-6 && output[1] == 0.0, "{output:?}");

        let seven = Channels::Positioned(
            Position::FRONT_LEFT
                | Position::FRONT_RIGHT
                | Position::FRONT_CENTER
                | Position::LFE1
                | Position::REAR_LEFT
                | Position::REAR_RIGHT
                | Position::SIDE_LEFT
                | Position::SIDE_RIGHT,
        );
        mix_into(&[0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0], &seven, Layout::Stereo, &mut output);
        assert_eq!(output, vec![0.0, 1.0]);
    }

    #[test]
    fn every_channel_but_the_lfe_is_heard() {
        let front = Position::FRONT_LEFT | Position::FRONT_RIGHT;
        let wide = Position::FRONT_LEFT_CENTER | Position::FRONT_RIGHT_CENTER;
        let (c, h) = (CENTRE_MIX, 0.5);
        for (name, channels, expected) in [
            (
                "4.0",
                Channels::Positioned(front | Position::FRONT_CENTER | Position::REAR_CENTER),
                vec![(1.0, 0.0), (0.0, 1.0), (c, c), (h, h)],
            ),
            (
                "7.1 wide",
                Channels::Positioned(Position::from_count(8).unwrap()),
                vec![(1.0, 0.0), (0.0, 1.0), (c, c), (0.0, 0.0), (c, 0.0), (0.0, c), (1.0, 0.0), (0.0, 1.0)],
            ),
            ("front and wide", Channels::Positioned(front | wide), vec![(1.0, 0.0), (0.0, 1.0), (1.0, 0.0), (0.0, 1.0)]),
            ("3", Channels::Discrete(3), vec![(1.0, 0.0), (0.0, 1.0), (c, c)]),
            ("4", Channels::Discrete(4), vec![(1.0, 0.0), (0.0, 1.0), (c, 0.0), (0.0, c)]),
            ("5", Channels::Discrete(5), vec![(1.0, 0.0), (0.0, 1.0), (c, c), (c, 0.0), (0.0, c)]),
            ("6", Channels::Discrete(6), vec![(1.0, 0.0), (0.0, 1.0), (c, c), (0.0, 0.0), (c, 0.0), (0.0, c)]),
            (
                "7",
                Channels::Discrete(7),
                vec![(1.0, 0.0), (0.0, 1.0), (c, c), (0.0, 0.0), (h, h), (c, 0.0), (0.0, c)],
            ),
            (
                "8",
                Channels::Discrete(8),
                vec![(1.0, 0.0), (0.0, 1.0), (c, c), (0.0, 0.0), (c, 0.0), (0.0, c), (c, 0.0), (0.0, c)],
            ),
        ] {
            assert_eq!(channels.count(), expected.len());
            for (index, (left, right)) in expected.into_iter().enumerate() {
                let mut frame = vec![0.0; channels.count()];
                frame[index] = 1.0;
                let mut output = Vec::new();
                mix_into(&frame, &channels, Layout::Stereo, &mut output);
                assert_eq!(output, [left, right], "{name}, channel {index}");
                mix_into(&frame, &channels, Layout::Mono, &mut output);
                assert_eq!(output, [(left + right) / 2.0], "{name}, channel {index}, in mono");
            }
        }
    }

    #[test]
    fn any_single_positioned_channel_is_mono() {
        assert_eq!(layout_of(&Channels::Positioned(Position::FRONT_LEFT)), Some(Layout::Mono));
        assert_eq!(layout_of(&Channels::Positioned(Position::FRONT_CENTER)), Some(Layout::Mono));
    }

    use super::*;

    fn positioned(bits: u64) -> Channels {
        Position::from_bits(bits).map(Channels::Positioned).unwrap()
    }

    fn stereo() -> Channels {
        positioned(Position::FRONT_LEFT.bits() | Position::FRONT_RIGHT.bits())
    }

    fn mono() -> Channels {
        positioned(Position::FRONT_CENTER.bits())
    }

    fn five_one() -> Channels {
        positioned(
            Position::FRONT_LEFT.bits()
                | Position::FRONT_RIGHT.bits()
                | Position::FRONT_CENTER.bits()
                | Position::LFE1.bits()
                | Position::REAR_LEFT.bits()
                | Position::REAR_RIGHT.bits(),
        )
    }

    #[test]
    fn passthrough_is_bit_exact() {
        let input = vec![0.1f32, -0.2, 0.3, -0.4];
        let mut output = Vec::new();
        mix_into(&input, &stereo(), Layout::Stereo, &mut output);
        assert_eq!(output, input);
    }

    #[test]
    fn mono_fans_out_to_stereo() {
        let mut output = Vec::new();
        mix_into(&[0.5, -0.5], &mono(), Layout::Stereo, &mut output);
        assert_eq!(output, vec![0.5, 0.5, -0.5, -0.5]);
    }

    #[test]
    fn stereo_averages_to_mono() {
        let mut output = Vec::new();
        mix_into(&[1.0, -1.0, 0.6, 0.2], &stereo(), Layout::Mono, &mut output);
        assert_eq!(output, vec![0.0, 0.4]);
    }

    #[test]
    fn five_one_downmixes_with_centre_and_surround() {
        let mut frame = [0.0f32; 6];
        frame[0] = 1.0;
        frame[1] = 0.5;
        frame[2] = 1.0;
        frame[4] = 1.0;
        frame[5] = 0.5;
        let mut output = Vec::new();
        mix_into(&frame, &five_one(), Layout::Stereo, &mut output);
        assert_eq!(output.len(), 2);
        let left = 1.0 + CENTRE_MIX + CENTRE_MIX;
        let right = 0.5 + CENTRE_MIX + 0.5 * CENTRE_MIX;
        assert!((output[0] - left).abs() < 1e-6);
        assert!((output[1] - right).abs() < 1e-6);
    }

    #[test]
    fn mono_output_keeps_surround_and_centre_after_track_switch() {
        let mut output = Vec::new();
        mix_into(&[0.25], &mono(), Layout::Mono, &mut output);
        assert_eq!(output, vec![0.25]);
        for (channel, expected) in [0.5, 0.5, CENTRE_MIX, 0.0,
            0.5 * CENTRE_MIX, 0.5 * CENTRE_MIX].into_iter().enumerate() {
            let mut impulse = [0.0; 6];
            impulse[channel] = 1.0;
            mix_into(&impulse, &five_one(), Layout::Mono, &mut output);
            assert!((output[0] - expected).abs() < 1e-6, "channel {channel}: {output:?}");
        }
    }

    #[test]
    fn lfe_is_dropped_in_stereo_downmix() {
        let mut frame = [0.0f32; 6];
        frame[3] = 1.0;
        let mut output = Vec::new();
        mix_into(&frame, &five_one(), Layout::Stereo, &mut output);
        assert_eq!(output, vec![0.0, 0.0]);
    }

    #[test]
    fn discrete_channels_map_canonically() {
        assert_eq!(layout_of(&Channels::Discrete(2)), Some(Layout::Stereo));
        let mut output = Vec::new();
        mix_into(
            &[1.0, 0.0],
            &Channels::Discrete(2),
            Layout::Mono,
            &mut output,
        );
        assert_eq!(output, vec![0.5]);
    }

    #[test]
    fn silence_stays_silent() {
        let mut output = vec![9.0];
        mix_into(&[0.0; 12], &five_one(), Layout::Stereo, &mut output);
        assert_eq!(output, vec![0.0, 0.0, 0.0, 0.0]);
    }
}
