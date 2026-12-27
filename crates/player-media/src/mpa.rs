//! The frames of MPEG audio, such as MP3, in the chunks of an AVI. Most old films have chunks of an even
//! length, in which frames start and end anywhere.

/// The bit rates in kbit/s, for MPEG-1 layers 1 to 3, MPEG-2 layer 1, and MPEG-2 layers 2 and 3.
const BIT_RATES: [[u32; 14]; 5] = [
    [32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448],
    [32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384],
    [32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320],
    [32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256],
    [8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160],
];

/// The bits of a header that are the same in every frame of a track: version, layer and sample rate.
const TRACK_BITS: u32 = 0xfffe_0c00;

#[derive(Clone, Copy)]
struct Header {
    track: u32,
    /// The length of the frame in bytes, with the header.
    length: usize,
    bits_per_second: f64,
    seconds: f64,
}

impl Header {
    fn read(bytes: &[u8]) -> Option<Self> {
        let word = u32::from_be_bytes(*bytes.first_chunk()?);
        if word >> 21 != 0x7ff {
            return None;
        }
        // MPEG-2.5 is like MPEG-2 at half the sample rate.
        let (is_first_version, divisor) = match (word >> 19) & 3 {
            0 => (false, 4),
            2 => (false, 2),
            3 => (true, 1),
            _ => return None,
        };
        let layer = 4 - ((word >> 17) & 3) as usize;
        let sample_rate = [44_100, 48_000, 32_000].get(((word >> 10) & 3) as usize)? / divisor;
        let table = match (is_first_version, layer) {
            (_, 4) => return None,
            (true, layer) => layer - 1,
            (false, 1) => 3,
            (false, _) => 4,
        };
        // A frame doesn't say its length if it leaves its bit rate open (0).
        let index = (((word >> 12) & 0xf) as usize).checked_sub(1)?;
        let bit_rate = 1000 * BIT_RATES[table].get(index)?;
        let padding = (word >> 9) & 1;
        let samples = match layer {
            1 => 384,
            3 if !is_first_version => 576,
            _ => 1152,
        };
        let length = match layer {
            1 => 4 * (12 * bit_rate / sample_rate + padding),
            _ => samples / 8 * bit_rate / sample_rate + padding,
        };
        Some(Self {
            track: word & TRACK_BITS,
            length: length as usize,
            bits_per_second: f64::from(bit_rate),
            seconds: f64::from(samples) / f64::from(sample_rate),
        })
    }
}

/// A frame, or sound that was lost before one, which has no data.
pub(crate) struct Frame {
    pub(crate) pts_seconds: Option<f64>,
    pub(crate) duration_seconds: f64,
    pub(crate) data: Vec<u8>,
}

/// Takes the chunks of one track and gives its frames.
#[derive(Default)]
pub(crate) struct Frames {
    /// The end of the last chunk, if a frame started there or could have.
    rest: Vec<u8>,
    /// When the frame at the start of `rest` starts.
    rest_time: Option<f64>,
    /// What the last frame said, unless what came after it was no frame.
    last: Option<Header>,
    /// If there was a frame, and then something else.
    has_gap: bool,
}

impl Frames {
    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn push(&mut self, chunk: &[u8], pts_seconds: Option<f64>) -> Vec<Frame> {
        let chunk_start = self.rest.len();
        let mut bytes = std::mem::take(&mut self.rest);
        bytes.extend_from_slice(chunk);
        let mut out = Vec::new();
        let mut at = 0;
        let mut time = self.rest_time;
        // Whether the time of a frame that starts in this chunk is already known from the one before.
        let mut is_counted = false;
        while bytes.len() - at >= 4 {
            let header = Header::read(&bytes[at..]).filter(|header| self.is_frame(header, &bytes[at..], at < chunk_start));
            let Some(header) = header else {
                self.has_gap |= self.last.take().is_some();
                at += 1;
                is_counted = false;
                continue;
            };
            if at >= chunk_start && !is_counted {
                let before = (at - chunk_start) as f64 * 8.0 / header.bits_per_second;
                time = pts_seconds.map(|start| start + before).or(time);
                is_counted = true;
            }
            if bytes.len() - at < header.length {
                break;
            }
            if std::mem::take(&mut self.has_gap) {
                out.push(Frame { pts_seconds: time, duration_seconds: 0.0, data: Vec::new() });
            }
            let data = bytes[at..at + header.length].to_vec();
            out.push(Frame { pts_seconds: time, duration_seconds: header.seconds, data });
            self.last = Some(header);
            time = time.map(|start| start + header.seconds);
            at += header.length;
        }
        if at >= chunk_start && !is_counted {
            let before = self.last.map_or(0.0, |last| (at - chunk_start) as f64 * 8.0 / last.bits_per_second);
            time = pts_seconds.map(|start| start + before);
        }
        self.rest = bytes.split_off(at);
        self.rest_time = time;
        out
    }

    /// Random data can look like a header. So a frame is like the one before it, or like the one after it.
    fn is_frame(&self, header: &Header, bytes: &[u8], is_joined: bool) -> bool {
        let is_like_last = self.last.map(|last| last.track == header.track);
        let next = bytes.get(header.length..).filter(|next| next.len() >= 4);
        match next.map(|next| Header::read(next).is_some_and(|next| next.track == header.track)) {
            Some(true) => true,
            // Something else can follow the last frame. If a chunk is missing, its parts don't fit together.
            Some(false) => is_like_last == Some(true) && !is_joined,
            // Nothing else is known if a chunk has a single frame.
            None => is_like_last != Some(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f64 = 44_100.0;

    /// Frames of MP3 with 128 kbit/s at 44.1 kHz. The length changes, so that it is right on average.
    fn frames(count: usize) -> Vec<Vec<u8>> {
        (0..count)
            .map(|at| {
                let padding = (at + 1) * 144 * 128_000 / 44_100 - at * 144 * 128_000 / 44_100 - 417;
                let mut frame = vec![0xff, 0xfb, 0x90 | (padding as u8) << 1, 0x44];
                frame.resize(417 + padding, at as u8);
                frame
            })
            .collect()
    }

    /// Reads chunks of one length. A chunk has the time of its first byte.
    fn read(sound: &[u8], length: usize, is_there: impl Fn(usize) -> bool) -> Vec<Frame> {
        let mut frames = Frames::default();
        (sound.chunks(length).enumerate())
            .filter(|(at, _)| is_there(*at))
            .flat_map(|(at, chunk)| frames.push(chunk, Some((at * length) as f64 / 16_000.0)))
            .collect()
    }

    fn check(frame: &Frame, all: &[Vec<u8>]) {
        let at = usize::from(frame.data[10]);
        assert_eq!(frame.data, all[at]);
        let off = frame.pts_seconds.expect("has a time") - at as f64 * 1152.0 / RATE;
        assert!(off.abs() < 0.001, "frame {at} is {off} s off");
    }

    #[test]
    fn chunks_of_any_length_give_the_same_frames() {
        let all = frames(20);
        for length in 1..2000 {
            let got = read(&all.concat(), length, |_| true);
            assert_eq!(got.len(), all.len(), "chunks of {length}");
            got.iter().for_each(|frame| check(frame, &all));
        }
    }

    #[test]
    fn reading_starts_at_the_next_frame_after_a_seek() {
        let all = frames(20);
        let got = read(&all.concat(), 1000, |chunk| chunk >= 3);
        assert_eq!(got[0].data, all[8]);
        got.iter().for_each(|frame| check(frame, &all));
    }

    #[test]
    fn parts_on_both_sides_of_a_missing_chunk_are_no_frame() {
        let all = frames(20);
        let got = read(&all.concat(), 1000, |chunk| chunk != 3);
        let (lost, got): (Vec<_>, Vec<_>) = got.into_iter().partition(|frame| frame.data.is_empty());
        assert_eq!(lost.len(), 1);
        // The chunk has the end of frame 7, frame 8 and the start of frame 9.
        assert_eq!(got.len(), all.len() - 3);
        got.iter().for_each(|frame| check(frame, &all));
    }

    #[test]
    fn a_chunk_for_each_frame_says_when_it_starts() {
        let mut frames = Frames::default();
        // Three bit rates: 32, 128 and 320 kbit/s. The last frame has a tag behind it.
        for (at, (rate, length)) in [(1, 104), (9, 417), (14, 1044), (1, 104)].into_iter().enumerate() {
            let mut chunk = vec![0xff, 0xfb, rate << 4, 0x44];
            chunk.resize(length, 0);
            if at == 3 {
                chunk.extend(b"TAG and a title");
            }
            let got = frames.push(&chunk, Some(at as f64));
            assert_eq!(got.len(), 1, "chunk {at}");
            assert_eq!((got[0].pts_seconds, got[0].data.len()), (Some(at as f64), length));
        }
    }

    #[test]
    fn headers_give_the_length_of_every_layer() {
        for (header, length, samples, rate) in [
            ([0xff, 0xfd, 0xc4, 0x00], 768, 1152.0, 48_000.0), // layer 2, 256 kbit/s
            ([0xff, 0xff, 0xc4, 0x00], 384, 384.0, 48_000.0),  // layer 1, 384 kbit/s
            ([0xff, 0xf3, 0x82, 0x00], 209, 576.0, 22_050.0),  // MPEG-2 layer 3, 64 kbit/s, padded
            ([0xff, 0xe3, 0x18, 0x00], 72, 576.0, 8_000.0),    // MPEG-2.5 layer 3, 8 kbit/s
        ] {
            let read = Header::read(&header).expect("a header");
            assert_eq!((read.length, read.seconds), (length, samples / rate), "{header:x?}");
        }
        for header in [[0xff, 0xfb, 0x00, 0], [0xff, 0xfb, 0xf0, 0], [0xff, 0xfb, 0x9c, 0], [0xff, 0xf9, 0x90, 0], [0xff, 0xeb, 0x90, 0]] {
            assert!(Header::read(&header).is_none(), "{header:x?}");
        }
    }
}
