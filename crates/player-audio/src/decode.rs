use crate::mix::{mix_into, Layout};
use crate::resample::Resampler;
use crate::session::DecoderSession;
use player_media::{Packet as MediaPacket, StreamInfo};
use std::sync::Arc;
use symphonia::core::audio::{ChannelLabel, Channels, Position};

/// How far the time of a packet may be from the end of the sound before it, in seconds.
const UNEVEN_TIMES: f64 = 0.04;
/// A gap of this share of a packet's length means that a packet is missing.
const LOST_PACKET_SHARE: f64 = 0.75;
const SHORTEST_GAP: f64 = 0.015;

pub struct ReadyChunk {
    pub pts: f64,
    pub samples: Vec<f32>,
}

pub struct PacketDecoder {
    decoder: DecoderSession,
    source_channels: Channels,
    /// The channels in the order of the samples, if the file has an order of its own.
    ordered_channels: Option<Channels>,
    target_layout: Layout,
    resampler: Resampler,
    target_rate: u32,
    mixed: Vec<f32>,
    converted: Vec<f32>,
    output_cursor: Option<f64>,
    expected_source_pts: Option<f64>,
    timestamp_tick: f64,
    is_pcm: bool,
    /// The time and the part of the packet before.
    last_packet: Option<(f64, Option<*const StreamInfo>)>,
}

fn channels_of(info: &StreamInfo) -> Channels {
    if info.channel_mask != 0
        && let Some(channels) = Position::from_bits(info.channel_mask)
            .map(Channels::Positioned)
    {
        return channels;
    }
    Channels::Discrete(info.channels.max(0) as u16)
}

pub fn target_layout(info: &StreamInfo) -> Result<Layout, String> {
    match channels_of(info).count() {
        0 => Err(format!("audio stream '{}' has no channels", info.codec_name)),
        1 => Ok(Layout::Mono),
        _ => Ok(Layout::Stereo),
    }
}

impl PacketDecoder {
    pub fn open(stream: &StreamInfo, target_rate: u32) -> Result<Self, String> {
        let target_layout = target_layout(stream)?;
        Self::open_with_layout(stream, target_rate, target_layout)
    }

    pub fn open_with_layout(
        stream: &StreamInfo,
        target_rate: u32,
        target_layout: Layout,
    ) -> Result<Self, String> {
        if target_rate == 0 {
            return Err("decoder needs a positive output rate".to_string());
        }
        if stream.sample_rate <= 0 {
            return Err("audio stream has no sample rate".to_string());
        }
        let source_channels = channels_of(stream);
        if source_channels.count() == 0 {
            return Err(format!("audio stream '{}' has no channels", stream.codec_name));
        }
        let places = || stream.channel_order.iter().map(|bit| ChannelLabel::Positioned(Position::from_bits_retain(*bit)));
        let ordered_channels = (!stream.channel_order.is_empty()).then(|| Channels::Custom(places().collect()));
        let resampler = Resampler::new(
            stream.sample_rate as u32,
            target_rate,
            target_layout.channels(),
        )?;
        let decoder = DecoderSession::open(stream)?;
        Ok(PacketDecoder {
            decoder,
            source_channels,
            ordered_channels,
            target_layout,
            resampler,
            target_rate,
            mixed: Vec::new(),
            converted: Vec::new(),
            output_cursor: None,
            expected_source_pts: None,
            timestamp_tick: if stream.time_base.1 != 0 {
                (stream.time_base.0 as f64 / stream.time_base.1 as f64).abs()
            } else {
                0.0
            },
            is_pcm: stream.codec_name.starts_with("pcm"),
            last_packet: None,
        })
    }

    pub fn source_channels(&self) -> usize {
        self.source_channels.count()
    }

    pub fn target_layout(&self) -> Layout {
        self.target_layout
    }

    pub fn target_rate(&self) -> u32 {
        self.target_rate
    }

    pub fn feed(&mut self, packet: &MediaPacket) -> Result<Vec<ReadyChunk>, String> {
        // The first packet after a seek can give no sound, and those that follow may have no time of their own.
        if self.expected_source_pts.is_none() {
            self.expected_source_pts = packet.pts_seconds.filter(|pts| pts.is_finite());
        }
        let packet_pts = packet.pts_seconds.or(self.expected_source_pts).unwrap_or(0.0);
        let decoded = self.decoder.decode(packet)?;
        if decoded.frames == 0 {
            return Ok(Vec::new());
        }
        if decoded.sample_rate == 0 || !packet_pts.is_finite() {
            return Err("audio packet has an invalid rate or timestamp".to_string());
        }
        let mut ready = Vec::with_capacity(2);
        let rate_changed = decoded.sample_rate != self.resampler.in_rate();
        let ticks_per_frame = if self.timestamp_tick > 0.0 {
            1.0 / (decoded.sample_rate as f64 * self.timestamp_tick)
        } else {
            0.0
        };
        let sample_aligned = ticks_per_frame >= 1.0
            && (ticks_per_frame - ticks_per_frame.round()).abs() < 1e-8;
        let tolerance = self.timestamp_tick * if sample_aligned { 0.5 } else { 1.0 } + 1e-9;
        // An encoder's delay lies before the start or at a join, where times are cut to the start.
        let part = packet.part.as_ref().map(Arc::as_ptr);
        let follows_start = self.last_packet.is_none_or(|(pts, last_part)| pts <= 0.0 || last_part != part);
        self.last_packet = Some((packet_pts, part));
        let length = decoded.frames as f64 / decoded.sample_rate as f64;
        let discontinuous = self.expected_source_pts.is_some_and(|expected| {
            let shift = packet_pts - expected;
            if self.is_pcm || follows_start {
                return shift.abs() > tolerance;
            }
            // Packets come from one encoder, so their sound has no breaks, however uneven the recorder's times are. Only
            // a shift that a viewer could notice, or that is as long as a packet that is missing, is followed.
            let gap = (length * LOST_PACKET_SHARE).clamp(SHORTEST_GAP, UNEVEN_TIMES);
            shift > gap.max(tolerance) || shift < -UNEVEN_TIMES.max(tolerance)
        });
        if rate_changed || discontinuous {
            if let Some(tail) = self.finish()? {
                ready.push(tail);
            }
            if rate_changed {
                self.resampler = Resampler::new(
                    decoded.sample_rate,
                    self.target_rate,
                    self.target_layout.channels(),
                )?;
            }
        }
        let source_start = self.expected_source_pts.unwrap_or(packet_pts);
        let cursor = *self.output_cursor.get_or_insert(packet_pts);
        self.expected_source_pts = Some(source_start + length);
        if self.source_channels.count() != decoded.channels.count() {
            // Another part of a file that was joined from parts starts here.
            self.source_channels = decoded.channels.clone();
        }
        self.mixed.clear();
        mix_into(
            &decoded.pcm,
            self.ordered_channels.as_ref().filter(|ordered| ordered.count() == decoded.channels.count()).unwrap_or(&decoded.channels),
            self.target_layout,
            &mut self.mixed,
        );
        self.resampler.push(&self.mixed, &mut self.converted)?;
        if !self.converted.is_empty() {
            ready.push(self.take_chunk(cursor));
        }
        Ok(ready)
    }

    pub fn finish(&mut self) -> Result<Option<ReadyChunk>, String> {
        self.resampler.finish(&mut self.converted)?;
        self.resampler.reset();
        let tail = match self.output_cursor {
            Some(cursor) if !self.converted.is_empty() => Some(self.take_chunk(cursor)),
            _ => {
                self.converted.clear();
                None
            }
        };
        self.output_cursor = None;
        self.expected_source_pts = None;
        Ok(tail)
    }

    pub fn reset(&mut self) {
        self.decoder.reset();
        self.resampler.reset();
        self.mixed.clear();
        self.converted.clear();
        self.output_cursor = None;
        self.expected_source_pts = None;
        self.last_packet = None;
    }

    fn take_chunk(&mut self, pts: f64) -> ReadyChunk {
        self.output_cursor = Some(pts + self.converted.len() as f64 / (self.target_rate as f64 * self.target_layout.channels() as f64));
        ReadyChunk {
            pts,
            samples: std::mem::take(&mut self.converted),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use player_media::{MediaSession, StreamKind};

    fn pcm_info(time_base: (i32, i32)) -> StreamInfo {
        StreamInfo {
            index: 0, kind: StreamKind::Audio, codec_name: "pcm_s16le".to_string(), profile: -99,
            width: 0, height: 0, sample_rate: 44_100, channels: 1, time_base,
            duration_seconds: None, extradata: Vec::new(), channel_mask: 0,
            attached: false, default: false, forced: false, language: None, title: None,
            ..Default::default()
        }
    }

    fn pcm_packet(pts: f64, value: i16, frames: usize) -> MediaPacket {
        MediaPacket {
            stream_index: 0, pts_seconds: Some(pts), dts_seconds: None,
            duration_seconds: Some(frames as f64 / 44_100.0),
            pts_ticks: None, dts_ticks: None, duration_ticks: None, time_base: (1, 44_100),
            keyframe: false,
            data: (0..frames).flat_map(|_| value.to_le_bytes()).collect(),
            part: None,
            trim_seconds: (0.0, 0.0),
        }
    }

    #[test]
    fn resampled_contiguous_packets_have_adjacent_output_timestamps() {
        let mut decoder = PacketDecoder::open(&pcm_info((1, 44_100)), 48_000).unwrap();
        let mut first_chunks = decoder.feed(&pcm_packet(1.0, 12_000, 441)).unwrap();
        let mut second_chunks = decoder.feed(&pcm_packet(1.01, 12_000, 441)).unwrap();
        assert_eq!(first_chunks.len(), 1);
        assert_eq!(second_chunks.len(), 1);
        let first = first_chunks.remove(0);
        let second = second_chunks.remove(0);
        let end = first.pts + first.samples.len() as f64 / 48_000.0;
        assert!((second.pts - end).abs() < 1e-10, "first ends {end}, second starts {}", second.pts);
    }

    #[test]
    fn resampled_discontinuities_drain_old_samples_without_blending() {
        for second_pts in [1.25, 1.005, 1.01 + 1.0 / 44_100.0] {
            let mut decoder = PacketDecoder::open(&pcm_info((1, 44_100)), 48_000).unwrap();
            let first = decoder.feed(&pcm_packet(1.0, 12_000, 441)).unwrap();
            assert_eq!(first.len(), 1);
            let spans = decoder.feed(&pcm_packet(second_pts, -12_000, 441)).unwrap();
            assert_eq!(spans.len(), 2);
            let old_tail = &spans[0];
            let new_span = &spans[1];
            let first_end = first[0].pts + first[0].samples.len() as f64 / 48_000.0;
            assert!((old_tail.pts - first_end).abs() < 1e-10);
            assert_eq!(first[0].samples.len() + old_tail.samples.len(), 480);
            assert!(old_tail.samples.iter().all(|sample| *sample > 0.36));
            assert!((new_span.pts - second_pts).abs() < 1e-10);
            assert!(new_span.samples.iter().all(|sample| *sample < -0.36));
            let tail = decoder.finish().unwrap().unwrap();
            assert!((tail.pts - (new_span.pts + new_span.samples.len() as f64 / 48_000.0)).abs() < 1e-10);
            assert_eq!(new_span.samples.len() + tail.samples.len(), 480);
            assert!(tail.samples.iter().all(|sample| *sample < -0.36));
            assert!(decoder.finish().unwrap().is_none());
        }
    }

    #[test]
    fn reset_discards_the_pending_resampler_tail_and_timestamp() {
        let mut decoder = PacketDecoder::open(&pcm_info((1, 44_100)), 48_000).unwrap();
        decoder.feed(&pcm_packet(1.0, 12_000, 441)).unwrap();
        decoder.reset();
        let spans = decoder.feed(&pcm_packet(3.0, -12_000, 441)).unwrap();
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].pts, 3.0);
        assert!(spans[0].samples.iter().all(|sample| *sample < -0.36));
    }

    #[test]
    fn missing_packet_timestamp_continues_the_current_resampled_span() {
        let mut decoder = PacketDecoder::open(&pcm_info((1, 44_100)), 48_000).unwrap();
        let first = decoder.feed(&pcm_packet(1.0, 12_000, 441)).unwrap();
        let mut packet = pcm_packet(1.01, 12_000, 441);
        packet.pts_seconds = None;
        let second = decoder.feed(&packet).unwrap();
        assert_eq!(second.len(), 1);
        let end = first[0].pts + first[0].samples.len() as f64 / 48_000.0;
        assert!((second[0].pts - end).abs() < 1e-10);
    }

    #[test]
    fn coarse_packet_timebase_does_not_split_contiguous_audio() {
        let mut decoder = PacketDecoder::open(&pcm_info((1, 1000)), 48_000).unwrap();
        let first = decoder.feed(&pcm_packet(0.0, 12_000, 1024)).unwrap();
        let second = decoder.feed(&pcm_packet(0.023, -12_000, 1024)).unwrap();
        assert_eq!(second.len(), 1);
        let end = first[0].pts + first[0].samples.len() as f64 / 48_000.0;
        assert!((second[0].pts - end).abs() < 1e-10);
    }

    #[test]
    fn packet_discontinuity_survives_before_chunks_are_combined() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.work/fixtures/audio-wav.wav");
        let mut session = MediaSession::open(path.to_str().unwrap()).unwrap();
        let info = session.streams().into_iter().find(|s| s.kind == StreamKind::Audio).unwrap();
        let mut decoder = PacketDecoder::open(&info, info.sample_rate as u32).unwrap();
        let mut chunks = Vec::new();
        while chunks.len() < 2 {
            let mut packet = session.read_packet().unwrap();
            if packet.stream_index == info.index {
                let pts = if chunks.is_empty() { 1.0 } else { 2.0 };
                packet.pts_seconds = Some(pts);
                chunks.extend(decoder.feed(&packet).unwrap());
            }
        }
        assert_eq!(chunks[0].pts, 1.0);
        assert_eq!(chunks[1].pts, 2.0);
    }

    /// The sound of a file whose packets are changed first, one after the other. Says where each span starts, in the
    /// samples before it, and its time.
    fn play_changed(name: &str, change: impl Fn(usize, MediaPacket) -> Option<MediaPacket>) -> (Vec<f32>, Vec<(usize, f64)>) {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.work/fixtures").join(name);
        let mut session = MediaSession::open(path.to_str().unwrap()).unwrap();
        let info = session.streams().into_iter().find(|s| s.kind == StreamKind::Audio).unwrap();
        let mut decoder = PacketDecoder::open(&info, info.sample_rate as u32).unwrap();
        let (mut samples, mut spans) = (Vec::new(), Vec::new());
        let mut add = |chunk: ReadyChunk| {
            spans.push((samples.len() / info.channels as usize, chunk.pts));
            samples.extend(chunk.samples);
        };
        let mut count = 0;
        while let Ok(packet) = session.read_packet() {
            if packet.stream_index == info.index {
                if let Some(packet) = change(count, packet) {
                    decoder.feed(&packet).unwrap().into_iter().for_each(&mut add);
                }
                count += 1;
            }
        }
        decoder.finish().unwrap().into_iter().for_each(&mut add);
        (samples, spans)
    }

    fn break_between(pair: &[(usize, f64)], rate: f64) -> f64 {
        ((pair[1].1 - pair[0].1) * rate - (pair[1].0 - pair[0].0) as f64).abs()
    }

    /// The furthest that two spans in a row are from meeting, in samples, after the first ones of the file.
    fn widest_break(spans: &[(usize, f64)], rate: f64) -> f64 {
        spans.windows(2).skip(5).map(|pair| break_between(pair, rate)).fold(0.0, f64::max)
    }

    #[test]
    fn uneven_packet_times_do_not_cut_the_sound_of_an_encoder() {
        for (name, rate) in [("h264.mp4", 48_000.0), ("audio-mp3.mp3", 48_000.0), ("audio-ogg.ogg", 48_000.0)] {
            let (whole, _) = play_changed(name, |_, packet| Some(packet));
            // As a recorder writes that takes the time at which each packet reached it.
            let (played, spans) = play_changed(name, |at, mut packet| {
                if at > 4 {
                    packet.pts_seconds = packet.pts_seconds.map(|pts| pts + [0.004, -0.009, 0.0001, 0.007, -0.002][at % 5]);
                }
                Some(packet)
            });
            assert!(played == whole, "{name}: other sound");
            assert!(widest_break(&spans, rate) < 0.01, "{name}: a break of {} samples", widest_break(&spans, rate));

            // A clock that is three percent fast is followed, but not at each packet.
            let (_, spans) = play_changed(name, |_, mut packet| {
                packet.pts_seconds = packet.pts_seconds.map(|pts| pts * 1.03);
                Some(packet)
            });
            let breaks = spans.windows(2).skip(5).filter(|pair| break_between(pair, rate) > 0.01).count();
            assert!((1..10).contains(&breaks), "{name}: {breaks} breaks in about 140 packets");
        }
    }

    #[test]
    fn a_missing_packet_leaves_its_time_empty() {
        let (_, whole) = play_changed("h264.mp4", |_, packet| Some(packet));
        let (_, spans) = play_changed("h264.mp4", |at, packet| (at != 40).then_some(packet));
        assert!(widest_break(&whole, 48_000.0) < 0.01);
        assert!((widest_break(&spans, 48_000.0) - 1024.0).abs() < 0.01, "a break of {}", widest_break(&spans, 48_000.0));
    }

    #[test]
    fn several_packets_in_a_block_of_an_mkv_play_without_a_break() {
        // Vorbis, whose packets are 3 to 23 ms long. Only the first one of each block has a time.
        for name in ["packed-sound.mkv", "packed-sound-lengths.mkv"] {
            let (samples, spans) = play_changed(&format!("../../crates/player-media/tests/fixtures/{name}"), |_, packet| Some(packet));
            assert!((87_000..90_000).contains(&samples.len()), "{name}: {} samples", samples.len());
            assert!(spans.len() > 40, "{name}: {} spans", spans.len());
            assert!(widest_break(&spans, 44_100.0) < 0.01, "{name}: a break of {}", widest_break(&spans, 44_100.0));
        }
    }

    #[test]
    fn sound_starts_at_its_time_after_a_seek_to_the_packet_read_last() {
        for name in ["packed-sound.mkv", "packed-sound-lengths.mkv"] {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../player-media/tests/fixtures").join(name);
            let mut session = MediaSession::open(path.to_str().unwrap()).unwrap();
            let info = session.streams().remove(0);
            let mut decoder = PacketDecoder::open(&info, info.sample_rate as u32).unwrap();
            // Up to the first packet of a later block, which has a time.
            let time = loop {
                let packet = session.read_packet().unwrap();
                decoder.feed(&packet).unwrap();
                if let Some(time) = packet.pts_seconds.filter(|time| *time > 0.5) {
                    break time;
                }
            };
            session.seek_seconds(time).unwrap();
            decoder.reset();
            let first = loop {
                if let Some(chunk) = decoder.feed(&session.read_packet().unwrap()).unwrap().into_iter().next() {
                    break chunk;
                }
            };
            assert!((time - 0.2..time + 0.05).contains(&first.pts), "{name}: {} after a seek to {time}", first.pts);
        }
    }
}
