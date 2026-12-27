// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use symphonia_core::support_format;

use symphonia_core::checksum::Crc16AnsiLe;
use symphonia_core::codecs::CodecParameters;
use symphonia_core::codecs::audio::AudioCodecParameters;
use symphonia_core::codecs::audio::well_known::{CODEC_ID_MP1, CODEC_ID_MP2, CODEC_ID_MP3};
use symphonia_core::errors::{Error, Result, SeekErrorKind, seek_error};
use symphonia_core::formats::prelude::*;
use symphonia_core::formats::probe::{ProbeFormatData, ProbeableFormat, Score, Scoreable};
use symphonia_core::formats::well_known::{FORMAT_ID_MP1, FORMAT_ID_MP2, FORMAT_ID_MP3};
use symphonia_core::io::*;
use symphonia_core::meta::{Metadata, MetadataLog};

use crate::common::{FrameHeader, MpegLayer};
use crate::header::{self, MAX_MPEG_FRAME_SIZE, MPEG_HEADER_LEN};

use std::collections::VecDeque;
use std::io::{Seek, SeekFrom};

use log::{debug, info, warn};

const MP1_FORMAT_INFO: FormatInfo =
    FormatInfo { format: FORMAT_ID_MP1, short_name: "mp1", long_name: "MPEG Audio Layer 1 Native" };

const MP2_FORMAT_INFO: FormatInfo =
    FormatInfo { format: FORMAT_ID_MP2, short_name: "mp2", long_name: "MPEG Audio Layer 2 Native" };

const MP3_FORMAT_INFO: FormatInfo =
    FormatInfo { format: FORMAT_ID_MP3, short_name: "mp3", long_name: "MPEG Audio Layer 3 Native" };

/// MPEG1 and MPEG2 audio elementary stream reader.
///
/// `MpaReader` implements a demuxer for the MPEG1 and MPEG2 audio elementary stream.
pub struct MpaReader<'s> {
    reader: MediaSourceStream<'s>,
    media_info: MediaInfo,
    tracks: Vec<Track>,
    chapters: Option<ChapterGroup>,
    metadata: MetadataLog,
    first_packet_pos: u64,
    next_packet_ts: Timestamp,
    /// The part of a tick that `next_packet_ts` leaves out, times the sample rate of the last frame.
    ts_remainder: u64,
    /// The last frame's header. The next frame is of the same kind, unless the file is joined from
    /// parts.
    last_header: FrameHeader,
    /// Where the padding ends. No later packet is trimmed.
    trim_end: Option<Timestamp>,
    first_header: FrameHeader,
    /// The bitrate of the first frame that was read after a tag, which can have another one.
    bitrate: Option<u32>,
    /// The bitrate is constant as far as is known, so each position has a time that can be
    /// calculated.
    is_cbr: bool,
    /// The frames before this place were counted, so its time is right with any bitrate.
    is_counted: bool,
    /// The number of frames is not stated for the whole file.
    is_estimate: bool,
    /// Where some of the frames start that were read, in order.
    places: Vec<Place>,
}

impl Scoreable for MpaReader<'_> {
    fn score(mut src: ScopedStream<&mut MediaSourceStream<'_>>) -> Result<Score> {
        // Read the sync word for the first (assumed) MPEG frame and try to parse it into a header.
        let sync1 = header::read_frame_header_word_no_sync(&mut src)?;
        let hdr1 = header::parse_frame_header(sync1)?;

        // Since the first header was parsed successfully, this may be a MPEG audio format. However,
        // if there is enough data left to read the frame body and another frame header, then a
        // higher confidence may be gained. If there is not enough data left, return a partially
        // confident score.
        if src.bytes_available() < (hdr1.frame_size + header::MPEG_HEADER_LEN) as u64 {
            return Ok(Score::Supported(127));
        }

        // Skip the frame body.
        src.ignore_bytes(hdr1.frame_size as u64)?;

        // Read another sync word for the second (assumed) MPEG frame.
        let sync2 = header::read_frame_header_word_no_sync(&mut src)?;

        // The second sync word should look like a sync word.
        if !header::is_frame_header_word_synced(sync2) {
            return Ok(Score::Unsupported);
        }

        // Try to parse the second sync word into a header.
        let _ = header::parse_frame_header(sync2)?;

        Ok(Score::Supported(255))
    }
}

impl ProbeableFormat<'_> for MpaReader<'_> {
    fn try_probe_new(
        mss: MediaSourceStream<'_>,
        opts: FormatOptions,
    ) -> Result<Box<dyn FormatReader + '_>> {
        Ok(Box::new(MpaReader::try_new(mss, opts)?))
    }

    fn probe_data() -> &'static [ProbeFormatData] {
        &[
            // Layer 1
            support_format!(
                MP1_FORMAT_INFO,
                &["mp1"],
                &["audio/mpeg", "audio/mp1"],
                &[
                    &[0xff, 0xfe], // MPEG 1 with CRC
                    &[0xff, 0xff], // MPEG 1
                    &[0xff, 0xf6], // MPEG 2 with CRC
                    &[0xff, 0xf7], // MPEG 2
                    &[0xff, 0xe6], // MPEG 2.5 with CRC
                    &[0xff, 0xe7], // MPEG 2.5
                ]
            ),
            // Layer 2
            support_format!(
                MP2_FORMAT_INFO,
                &["mp2"],
                &["audio/mpeg", "audio/mp2"],
                &[
                    &[0xff, 0xfc], // MPEG 1 with CRC
                    &[0xff, 0xfd], // MPEG 1
                    &[0xff, 0xf4], // MPEG 2 with CRC
                    &[0xff, 0xf5], // MPEG 2
                    &[0xff, 0xe4], // MPEG 2.5 with CRC
                    &[0xff, 0xe5], // MPEG 2.5
                ]
            ),
            // Layer 3
            support_format!(
                MP3_FORMAT_INFO,
                &["mp3"],
                &["audio/mpeg", "audio/mp3"],
                &[
                    &[0xff, 0xfa], // MPEG 1 with CRC
                    &[0xff, 0xfb], // MPEG 1
                    &[0xff, 0xf2], // MPEG 2 with CRC
                    &[0xff, 0xf3], // MPEG 2
                    &[0xff, 0xe2], // MPEG 2.5 with CRC
                    &[0xff, 0xe3], // MPEG 2.5
                ]
            ),
        ]
    }
}

impl FormatReader for MpaReader<'_> {
    fn format_info(&self) -> &FormatInfo {
        // Safety: MpaReader only supports/has audio tracks.
        match self.tracks[0]
            .codec_params
            .as_ref()
            .expect("track has codec params")
            .audio()
            .expect("codec params are audio")
            .codec
        {
            CODEC_ID_MP1 => &MP1_FORMAT_INFO,
            CODEC_ID_MP2 => &MP2_FORMAT_INFO,
            CODEC_ID_MP3 => &MP3_FORMAT_INFO,
            _ => unreachable!(),
        }
    }

    fn media_info(&self) -> &MediaInfo {
        &self.media_info
    }

    fn next_packet(&mut self) -> Result<Option<Packet>> {
        let (header, data) = match self.read_frame() {
            Ok(frame) => frame,
            Err(Error::IoError(err)) if err.kind() == std::io::ErrorKind::UnexpectedEof => {
                // MPEG streams have no well-defined end, so when no more frames can be read,
                // consider the stream ended.
                return Ok(None);
            }
            Err(err) => return Err(err),
        };

        // The timestamp and duration for this packet.
        let pts = self.next_packet_ts;
        let dur = self.duration_of(&header);

        // Advance the next packet timestamp based on this packet's duration. If it saturates, then
        // it is not possible to read further.
        self.next_packet_ts = match self.next_packet_ts.checked_add(dur) {
            Some(ts) => ts,
            None => return Ok(None),
        };
        self.last_header = header;
        self.remember_place();

        // Build the packet.
        let packet = PacketBuilder::new()
            .track_id(0)
            .pts(pts)
            .trimmed_dur(
                dur,
                self.tracks[0]
                    .num_frames
                    .filter(|_| self.trim_end.is_some_and(|end| pts < end))
                    .map(Duration::from)
                    .and_then(|dur| dur.timestamp_from(Timestamp::ZERO)),
            )
            .data(data)
            .build();

        Ok(Some(packet))
    }

    fn metadata(&mut self) -> Metadata<'_> {
        self.metadata.metadata()
    }

    fn chapters(&self) -> Option<&ChapterGroup> {
        self.chapters.as_ref()
    }

    fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    fn seek(&mut self, mode: SeekMode, to: SeekTo) -> Result<SeekedTo> {
        // Get the timestamp of the desired audio frame.
        let required_ts = match to {
            // Frame timestamp given.
            SeekTo::Timestamp { ts, .. } => ts,
            // Time value given, calculate frame timestamp using the timebase.
            SeekTo::Time { time, .. } => {
                // The timebase is required to calculate the timestamp.
                let tb =
                    self.tracks[0].time_base.ok_or(Error::SeekError(SeekErrorKind::Unseekable))?;

                // If the timestamp overflows, the seek if out-of-range.
                tb.calc_timestamp(time).ok_or(Error::SeekError(SeekErrorKind::OutOfRange))?
            }
        };

        // Get the total duration of the track (excludes delay and padding).
        let dur_ts = self.tracks[0].num_frames.map(Duration::from);

        // Get the delay and padding values (or 0 if unknown).
        let delay = self.tracks[0].delay.unwrap_or(0);
        let padding = self.tracks[0].padding.unwrap_or(0);

        // Calculate the valid timestamp bounds of the track.
        let min_ts = Timestamp::from(-i64::from(delay));
        let max_ts = dur_ts
            .and_then(|dur| min_ts.checked_add(dur))
            .and_then(|dur| dur.checked_add(Duration::from(delay + padding)));

        // Ensure the seek position is within the bounds of the track.
        if required_ts < min_ts {
            return seek_error(SeekErrorKind::OutOfRange);
        }
        else if let Some(max_ts) = max_ts.filter(|_| !self.is_estimate || self.is_cbr) {
            if required_ts > max_ts {
                return seek_error(SeekErrorKind::OutOfRange);
            }
        }

        let is_seekable = self.reader.is_seekable();

        // If the stream is unseekable and the required timestamp in the past, then return an
        // error, it is not possible to seek to it.
        if !is_seekable && required_ts < self.next_packet_ts {
            return seek_error(SeekErrorKind::ForwardOnly);
        }

        debug!("seeking to ts={required_ts}");

        // Step 1
        //
        // In coarse seek mode, a stream with a constant bitrate will be roughly seeked based on the
        // required timestamp and the total duration of the media. This requires a seekable stream
        // because the total length in bytes of the stream is required.
        //
        // With any other bitrate the position says nothing exact about the time. Then, and in
        // accurate seek mode, start from the last known place before the required timestamp.
        match mode {
            SeekMode::Coarse if is_seekable && self.is_cbr => {
                self.preseek_coarse(required_ts, min_ts, max_ts)?
            }
            _ if is_seekable => self.preseek_accurate(required_ts, min_ts)?,
            _ => (),
        };

        let is_calculated = !self.is_counted;

        // Step 2
        //
        // Following the pre-seek operation above, parse MPEG frames (packets) one-by-one from the
        // current position in the stream until the frame containing the desired timestamp is
        // reached. For coarse seeks, this should only parse a few packets. For accurate seeks, the
        // entire stream could potentially be parsed, but only once.
        let mut places: VecDeque<Place> = VecDeque::with_capacity(MAX_REF_FRAMES);

        loop {
            let (ts_remainder, last_header) = (self.ts_remainder, self.last_header);

            let (header, packet) = match self.read_frame() {
                Ok(frame) => frame,
                Err(Error::IoError(err)) if err.kind() == std::io::ErrorKind::UnexpectedEof => {
                    if is_calculated && !self.is_cbr {
                        return self.seek(mode, to);
                    }

                    // MPEG streams have no well-defined end, so if no more frames can be read then
                    // assume the seek position is out-of-range. This would normally only happen if
                    // the duration of the track is unknown, or it is was longer than the track
                    // actually is.
                    return seek_error(SeekErrorKind::OutOfRange);
                }
                Err(err) => return Err(err),
            };

            // Position of the frame header.
            let pos = self.reader.pos() - packet.len() as u64;

            if places.len() == MAX_REF_FRAMES {
                places.pop_front();
            }
            places.push_back(Place { pos, ts: self.next_packet_ts, ts_remainder, last_header });

            let frame_dur = self.duration_of(&header);

            if let Some(ts) =
                self.next_packet_ts.checked_add(frame_dur).filter(|ts| *ts <= required_ts)
            {
                self.next_packet_ts = ts;
                self.last_header = header;
                self.remember_place();
                continue;
            }

            // The timestamp of the next MPEG frame exceeds the desired timestamp, or it exceeds the
            // representable range. End the search.
            //
            // The main_data_begin offset is a negative offset from the frame's header to where its
            // main data begins. Therefore, for a decoder to properly decode this frame, the reader
            // must provide previous (reference) frames up-to and including the frame that contains
            // the first byte this frame's main_data. If there is none, start from the oldest one.
            let mut side_info = BufReader::new(&packet[MPEG_HEADER_LEN..]);
            let main_data_begin = u64::from(read_main_data_begin(&mut side_info, &header)?);

            let place = places
                .iter()
                .rev()
                .find(|place| pos - place.pos >= main_data_begin)
                .or(places.front())
                .copied()
                .expect("the last frame has a place");

            debug!(
                "found frame with ts={} @ pos={} with main_data_begin={}, will seek to ts={} @ pos={}",
                self.next_packet_ts, pos, main_data_begin, place.ts, place.pos,
            );

            let was_cbr = self.is_cbr;
            self.go_to(&place)?;

            // The bitrate turned out to change, so the calculated position was wrong.
            if is_calculated && !was_cbr {
                return self.seek(mode, to);
            }
            break;
        }

        debug!(
            "seeked to ts={} (delta={})",
            self.next_packet_ts,
            self.next_packet_ts.saturating_delta(required_ts),
        );

        Ok(SeekedTo { track_id: 0, required_ts, actual_ts: self.next_packet_ts })
    }

    fn into_inner<'s>(self: Box<Self>) -> MediaSourceStream<'s>
    where
        Self: 's,
    {
        self.reader
    }
}

impl<'s> MpaReader<'s> {
    pub fn try_new(mut mss: MediaSourceStream<'s>, opts: FormatOptions) -> Result<Self> {
        // Try to read the first MPEG frame.
        let (header, packet) = read_mpeg_frame_strict(&mut mss)?;
        let first_frame_pos = mss.pos() - packet.len() as u64;
        let mut trim_end = None;

        // Use the header to populate the codec parameters.
        let mut codec_params = AudioCodecParameters::new();

        codec_params
            .for_codec(header.codec())
            .with_sample_rate(header.sample_rate)
            .with_channels(header.channel_mode.channels());

        // Create the track.
        let mut track = Track::new(0);

        track.with_codec_params(CodecParameters::Audio(codec_params));

        // The encoder version string from a validated LAME tag, surfaced as metadata below.
        let mut xing_encoder = None;
        let mut is_cbr = false;
        let mut is_estimate = false;

        // Check if there is a Xing/Info tag contained in the first frame.
        if let Some(info_tag) = try_read_info_tag(&packet, &header) {
            // The LAME tag contains ReplayGain and padding information.
            if let Some(lame_tag) = info_tag.lame {
                // The encoder field is a fixed-size 9-byte string, NUL-terminated when shorter.
                let encoder = lame_tag
                    .encoder
                    .split('\0')
                    .next()
                    .unwrap_or("")
                    .trim_end()
                    .to_string();

                if !encoder.is_empty() {
                    xing_encoder = Some(encoder);
                }

                track.with_delay(lame_tag.enc_delay).with_padding(lame_tag.enc_padding);
            }

            // The base Xing/Info tag may contain the number of MPEG frames.
            if let Some(num_mpeg_frames) = info_tag.num_frames {
                info!("using xing header for duration");

                // The total number of audio frames including delay and padding frames.
                let num_frames = u64::from(num_mpeg_frames) * u64::from(header.num_frames());

                // Remove delay and padding frames.
                let discard = track.delay.unwrap_or(0) + track.padding.unwrap_or(0);

                track.with_num_frames(num_frames.saturating_sub(u64::from(discard)));

                let part_len = info_tag.num_bytes.map(u64::from);
                let rest = part_len.and_then(|len| len_after_part(&mut mss, first_frame_pos + len));

                if let (Some(part_len), Some(rest)) = (part_len, rest) {
                    // The tag is only about the first part of a joined file.
                    let total = u128::from(num_frames) * u128::from(part_len + rest);
                    track.with_num_frames((total / u128::from(part_len.max(1))) as u64);
                    is_estimate = true;
                }
                else {
                    is_cbr = info_tag.is_cbr;
                    let delay = track.delay.unwrap_or(0);
                    trim_end = Timestamp::from(-i64::from(delay)).checked_add(num_frames.into());
                }
            }
        }
        else if let Some(vbri_tag) = try_read_vbri_tag(&packet, &header) {
            info!("using vbri header for duration");

            let num_frames = u64::from(vbri_tag.num_mpeg_frames) * u64::from(header.num_frames());

            // Check if there is a VBRI tag.
            track.with_num_frames(num_frames);
        }
        else {
            // The first frame was not a Xing/Info header, rewind back to the start of the frame so
            // that it may be decoded.
            mss.seek_buffered_rev(MPEG_HEADER_LEN + header.frame_size);

            // Without a tag the bitrate is likely constant, but not for sure.
            is_estimate = true;
            if mss.is_seekable() {
                let num_mpeg_frames;
                (num_mpeg_frames, is_cbr) = estimate_num_mpeg_frames(&mut mss, &header)?;
                track.with_num_frames(num_mpeg_frames * u64::from(header.num_frames()));
            }
        }

        if let Some(num_frames) = track.num_frames {
            // Duration equals the number of frames because the timebase is always 1 / sample rate.
            track.with_duration(Duration::from(num_frames));
        }

        let first_packet_pos = mss.pos();
        let next_packet_ts = Timestamp::from(-i64::from(track.delay.unwrap_or(0)));

        let mut metadata = opts.external_data.metadata.unwrap_or_default();

        // Surface the Xing/Info encoder string as an `encoder` tag, matching libavformat. Tags
        // from the stream itself (e.g. ID3v2 TSSE) take precedence over it.
        if let Some(encoder) = xing_encoder {
            use symphonia_core::meta::{MetadataBuilder, MetadataInfo, StandardTag, Tag, METADATA_ID_NULL};

            let value = std::sync::Arc::new(encoder);

            let has_encoder = metadata.latest_mut().is_some_and(|rev| {
                rev.media.tags.iter().any(|tag| {
                    matches!(tag.std, Some(StandardTag::Encoder(_)))
                        || tag.raw.key.eq_ignore_ascii_case("encoder")
                })
            });

            if !has_encoder {
                let tag = Tag::new_from_parts(
                    "encoder",
                    (*value).clone(),
                    Some(StandardTag::Encoder(value)),
                );

                if let Some(rev) = metadata.latest_mut() {
                    rev.media.tags.push(tag);
                }
                else {
                    let mut builder = MetadataBuilder::new(MetadataInfo {
                        metadata: METADATA_ID_NULL,
                        short_name: "xing",
                        long_name: "Xing/Info Tag",
                    });

                    builder.add_tag(tag);
                    metadata.push(builder.build());
                }
            }
        }

        Ok(MpaReader {
            reader: mss,
            media_info: MediaInfo::from_track(&track),
            tracks: vec![track],
            chapters: opts.external_data.chapters,
            metadata,
            first_packet_pos,
            next_packet_ts,
            ts_remainder: 0,
            last_header: header,
            trim_end,
            first_header: header,
            // If the length is estimated without a tag, the first header is that of a frame.
            bitrate: is_estimate.then_some(header.bitrate),
            is_cbr,
            is_counted: true,
            is_estimate,
            places: Vec::new(),
        })
    }

    /// The duration of a frame in the track's timebase, which is for the sample rate of the first
    /// frame.
    fn duration_of(&mut self, header: &FrameHeader) -> Duration {
        let track_rate = self.tracks[0].time_base.map_or(header.sample_rate, |tb| tb.denom.get());
        let samples = header.duration().get() * u64::from(track_rate);
        let rate = u64::from(header.sample_rate);

        if self.last_header.sample_rate != header.sample_rate {
            self.ts_remainder = 0;
        }

        let samples = samples + self.ts_remainder;
        self.ts_remainder = samples % rate;
        Duration::from(samples / rate)
    }

    /// Seeks the media source stream to a byte position roughly where the packet with the required
    /// timestamp should be located.
    fn preseek_coarse(
        &mut self,
        required_ts: Timestamp,
        min_ts: Timestamp,
        max_ts: Option<Timestamp>,
    ) -> Result<()> {
        // Get the length in bytes of the stream's audio data. It is not possible to coarsely seek
        // without knowing this.
        let audio_byte_len = match self.reader.byte_len() {
            Some(byte_len) => u128::from(byte_len - self.first_packet_pos),
            None => return seek_error(SeekErrorKind::Unseekable),
        };

        // It is not possible to coarse seek without knowing both the upper and lower timestamp
        // bounds, and the lower timestamp bound must be <= the upper timestamp bound.
        let max_ts = match max_ts {
            Some(max_ts) if max_ts >= min_ts => max_ts,
            _ => return seek_error(SeekErrorKind::Unseekable),
        };

        // Call invariants.
        debug_assert!(min_ts <= required_ts);
        debug_assert!(required_ts <= max_ts);

        // The total duration of the track.
        let total_dur = u128::from(max_ts.abs_delta(min_ts).get());

        // Calculate, roughly, the byte position of where the MPEG frame containing the required
        // timestamp should be in the media source stream relative to the start of the audio data.
        let seek_pos_rel =
            (u128::from(required_ts.abs_delta(min_ts).get()) * audio_byte_len) / total_dur;

        // It is preferable to return a packet with a timestamp before the requested timestamp.
        // Therefore, subtract the maximum packet size from the position found above to ensure this.
        let seek_pos = (seek_pos_rel + u128::from(self.first_packet_pos))
            .saturating_sub(MAX_MPEG_FRAME_SIZE as u128);

        // Seek the media source stream.
        self.reader.seek(SeekFrom::Start(
            seek_pos.try_into().map_err(|_| Error::SeekError(SeekErrorKind::OutOfRange))?,
        ))?;

        // Resync to the start of the next MPEG frame.
        let (header, _) = read_mpeg_frame_strict(&mut self.reader)?;
        self.last_header = header;
        self.is_counted = false;

        // The byte position of the next MPEG frame relative to the start of the audio data.
        let audio_byte_pos = u128::from(self.reader.pos() - self.first_packet_pos);

        // Calculate, roughly, the duration from the start of the audio of the packet based on the
        // byte position after resync.
        let dur_to_pkt = Duration::from(((audio_byte_pos * total_dur) / audio_byte_len) as u64);

        // Assume the duration of a packet remains constant throughout the stream (not a
        // guarantee, but usually the case).
        let pkt_dur = self.duration_of(&header);
        self.ts_remainder = 0;

        // Compute the timestamp of the next packet. First align the estimated duration from the
        // start of the audio to the nearest packet boundary. Then add to the lower-bound timestamp. In
        // theory, this should never exceed the upper-bound timestamp.
        //
        self.next_packet_ts = min_ts
            .checked_add(
                dur_to_pkt
                    .saturating_add(Duration::from(pkt_dur.get() / 2))
                    .align_down(pkt_dur)
                    .expect("packet duration is always non-zero"),
            )
            .unwrap_or(max_ts);

        Ok(())
    }

    /// Goes to the last known place that is some frames before the required timestamp, so that the
    /// frames that its data refers to are read again. Where the stream is now counts too.
    fn preseek_accurate(&mut self, required_ts: Timestamp, min_ts: Timestamp) -> Result<()> {
        let latest_ts = required_ts.checked_sub(Duration::from(PREROLL)).unwrap_or(min_ts);

        let num_before = self.places.partition_point(|place| place.ts <= latest_ts);
        let known = num_before.checked_sub(1).map(|index| self.places[index]);

        if self.is_counted
            && self.next_packet_ts <= latest_ts
            && known.is_none_or(|place| place.ts <= self.next_packet_ts)
        {
            return Ok(());
        }

        let start = Place {
            pos: self.first_packet_pos,
            ts: min_ts,
            ts_remainder: 0,
            last_header: self.first_header,
        };
        self.is_counted = true;
        self.go_to(&known.unwrap_or(start))
    }

    fn go_to(&mut self, place: &Place) -> Result<()> {
        // Since the elementary stream has no timestamp information, the position seeked to must be
        // exactly as requested.
        if self.reader.seek_buffered(place.pos) != place.pos
            && self.reader.seek(SeekFrom::Start(place.pos))? != place.pos
        {
            return seek_error(SeekErrorKind::Unseekable);
        }

        self.next_packet_ts = place.ts;
        self.ts_remainder = place.ts_remainder;
        self.last_header = place.last_header;
        Ok(())
    }

    /// Remembers where the next frame starts, if the last known place is far enough back. With a
    /// constant bitrate no places are needed.
    fn remember_place(&mut self) {
        let last_ts = self.places.last().map_or(Timestamp::ZERO, |place| place.ts);

        if !self.is_cbr
            && self.is_counted
            && self.next_packet_ts > last_ts.saturating_add(Duration::from(PLACE_DISTANCE))
        {
            self.places.push(Place {
                pos: self.reader.pos(),
                ts: self.next_packet_ts,
                ts_remainder: self.ts_remainder,
                last_header: self.last_header,
            });
        }
    }

    /// Reads the next MPEG frame that isn't a tag.
    fn read_frame(&mut self) -> Result<(FrameHeader, Vec<u8>)> {
        loop {
            let (header, data) = read_mpeg_frame_like(&mut self.reader, &self.last_header)?;

            // Check if the packet contains a Xing, Info, or VBRI tag.
            if is_maybe_info_tag(&data, &header) && try_read_info_tag(&data, &header).is_some() {
                // Discard the packet and tag since it was not at the start of the stream.
                warn!("found an unexpected xing tag, discarding");
            }
            else if is_maybe_vbri_tag(&data, &header)
                && try_read_vbri_tag(&data, &header).is_some()
            {
                // Discard the packet and tag since it was not at the start of the stream.
                warn!("found an unexpected vbri tag, discarding");
            }
            else {
                self.is_cbr &= *self.bitrate.get_or_insert(header.bitrate) == header.bitrate;
                break Ok((header, data));
            }

            self.last_header = header;
        }
    }
}

/// How many frames up to the required one a seek can start from.
const MAX_REF_FRAMES: usize = 4;

/// How long before the required timestamp a seek starts to read frames, if it can.
const PREROLL: u64 = 10 * 1152;

/// How far the known places are from each other: 13 s at 44.1 kHz.
const PLACE_DISTANCE: u64 = 512 * 1152;

/// A place that reading can go on from.
#[derive(Copy, Clone)]
struct Place {
    pos: u64,
    ts: Timestamp,
    ts_remainder: u64,
    last_header: FrameHeader,
}

/// Reads a MPEG frame and returns the header and buffer.
fn read_mpeg_frame(reader: &mut MediaSourceStream<'_>) -> Result<(FrameHeader, Vec<u8>)> {
    let (header, header_word) = loop {
        // Sync to the next frame header.
        let sync = header::sync_frame(reader)?;

        // Parse the frame header fully.
        if let Ok(header) = header::parse_frame_header(sync) {
            break (header, sync);
        }

        warn!("invalid mpeg audio header");
    };

    // Allocate frame buffer.
    let mut packet = vec![0u8; MPEG_HEADER_LEN + header.frame_size];
    packet[0..MPEG_HEADER_LEN].copy_from_slice(&header_word.to_be_bytes());

    // Read the frame body.
    reader.read_buf_exact(&mut packet[MPEG_HEADER_LEN..])?;

    // Return the parsed header and packet body.
    Ok((header, packet))
}

/// Reads a MPEG frame. One that isn't of the same kind as the last must be followed by another of its
/// kind, or else it is random data.
fn read_mpeg_frame_like(
    reader: &mut MediaSourceStream<'_>,
    last: &FrameHeader,
) -> Result<(FrameHeader, Vec<u8>)> {
    let (header, packet) = read_mpeg_frame(reader)?;

    if is_similar(last, &header) {
        return Ok((header, packet));
    }

    reader.seek_buffered_rev(packet.len());
    read_mpeg_frame_strict(reader)
}

/// The number of bytes after the first part of a file that is joined from parts, if it is. The first
/// part ends at `end`, says its tag.
fn len_after_part(reader: &mut MediaSourceStream<'_>, end: u64) -> Option<u64> {
    let rest = reader.byte_len()?.checked_sub(end)?;
    let pos = reader.pos();

    if !reader.is_seekable() || rest < MPEG_HEADER_LEN as u64 {
        return None;
    }

    let next = reader.seek(SeekFrom::Start(end)).ok().and_then(|_| reader.read_be_u32().ok());
    reader.seek(SeekFrom::Start(pos)).ok()?;

    let is_part = |word: u32| {
        // Each part can start with a tag of its own.
        word >> 8 == u32::from_be_bytes([0, b'I', b'D', b'3'])
            || header::is_frame_header_word_synced(word) && header::parse_frame_header(word).is_ok()
    };

    next.filter(|word| is_part(*word)).map(|_| rest)
}

/// Reads a MPEG frame and checks if the next frame begins after the packet.
fn read_mpeg_frame_strict(reader: &mut MediaSourceStream<'_>) -> Result<(FrameHeader, Vec<u8>)> {
    loop {
        // Read the next MPEG frame.
        let (header, packet) = read_mpeg_frame(reader)?;

        // Get the position before trying to read the next header.
        let pos = reader.pos();

        // Read a sync word from the stream. If this read fails then the file may have ended and
        // this check cannot be performed.
        if let Ok(sync) = header::read_frame_header_word_no_sync(reader) {
            // If the stream is not synced to the next frame's sync word, or the next frame header
            // is not parseable or similar to the current frame header, then reject the current
            // packet since the stream likely synced to random data.
            if !header::is_frame_header_word_synced(sync) || !is_frame_header_similar(&header, sync)
            {
                warn!("skipping junk at {} bytes", pos - packet.len() as u64);

                // Seek back to the second byte of the rejected packet to prevent syncing to the
                // same spot again.
                reader.seek_buffered_rev(packet.len() + MPEG_HEADER_LEN - 1);
                continue;
            }
        }

        // Jump back to the position before the next header was read.
        reader.seek_buffered(pos);

        break Ok((header, packet));
    }
}

/// Check if a sync word parses to a frame header that is similar to the one provided.
fn is_frame_header_similar(header: &FrameHeader, sync: u32) -> bool {
    header::parse_frame_header(sync).is_ok_and(|candidate| is_similar(header, &candidate))
}

fn is_similar(header: &FrameHeader, candidate: &FrameHeader) -> bool {
    header.version == candidate.version
        && header.layer == candidate.layer
        && header.sample_rate == candidate.sample_rate
        && header.n_channels() == candidate.n_channels()
}

/// Reads the main_data_begin field from the side information of a MPEG audio frame.
fn read_main_data_begin<B: ReadBytes>(reader: &mut B, header: &FrameHeader) -> Result<u16> {
    // After the head the optional CRC is present.
    if header.has_crc {
        let _crc = reader.read_be_u16()?;
    }

    // For MPEG version 1 the first 9 bits is main_data_begin.
    let main_data_begin = if header.is_mpeg1() {
        reader.read_be_u16()? >> 7
    }
    // For MPEG version 2 the first 8 bits is main_data_begin.
    else {
        u16::from(reader.read_u8()?)
    };

    Ok(main_data_begin)
}

/// Estimates the total number of MPEG frames in the media source stream, from frames at the start and
/// in some other places. Also returns `true` if they all have the same bitrate. Then those few places
/// are enough, and the number is exact.
fn estimate_num_mpeg_frames(
    reader: &mut MediaSourceStream<'_>,
    first: &FrameHeader,
) -> Result<(u64, bool)> {
    const NUM_PLACES_CBR: u64 = 4;
    const NUM_PLACES_VBR: u64 = 64;
    const NUM_FRAMES: usize = 16;

    let start_pos = reader.pos();
    let total_len = reader.byte_len().map_or(0, |len| len.saturating_sub(start_pos));

    // Each place stands for the part of the stream around it.
    let mut estimate = |num_places: u64| -> Result<(f64, bool)> {
        let part_len = total_len / num_places;
        let mut num_mpeg_frames = 0.0;
        let mut is_cbr = true;

        for index in 0..num_places {
            // The first one is at the very start, because all of a short stream may be there.
            let middle = if index == 0 { 0 } else { part_len / 2 };
            reader.seek(SeekFrom::Start(start_pos + index * part_len + middle))?;

            let mut len = 0;
            let mut num_read = 0;

            while num_read < NUM_FRAMES {
                let frame =
                    if num_read == 0 { read_mpeg_frame_strict(reader) } else { read_mpeg_frame(reader) };
                let Ok((header, packet)) = frame else { break };

                len += packet.len();
                num_read += 1;
                is_cbr &= header.bitrate == first.bitrate && is_similar(first, &header);
            }

            if num_read > 0 {
                num_mpeg_frames += part_len as f64 * num_read as f64 / len as f64;
            }
        }

        Ok((num_mpeg_frames, is_cbr))
    };

    let (mut num_mpeg_frames, is_cbr) = estimate(NUM_PLACES_CBR)?;

    if is_cbr {
        // Frames differ in length by a byte so that the bitrate is right on average.
        let secs = total_len as f64 * 8.0 / f64::from(first.bitrate);
        num_mpeg_frames = secs * f64::from(first.sample_rate) / f64::from(first.num_frames());
    }
    else {
        info!("the bitrate isn't constant, estimating the duration");
        (num_mpeg_frames, _) = estimate(NUM_PLACES_VBR)?;
    }

    reader.seek(SeekFrom::Start(start_pos))?;
    Ok((num_mpeg_frames.round() as u64, is_cbr))
}

const XING_TAG_ID: [u8; 4] = *b"Xing";
const INFO_TAG_ID: [u8; 4] = *b"Info";

/// The LAME tag is an extension to the Xing/Info tag.
#[allow(dead_code)]
struct LameTag {
    encoder: String,
    replaygain_peak: Option<f32>,
    replaygain_radio: Option<f32>,
    replaygain_audiophile: Option<f32>,
    enc_delay: u32,
    enc_padding: u32,
}

/// The Xing/Info time additional information for regarding a MP3 file.
#[allow(dead_code)]
struct XingInfoTag {
    num_frames: Option<u32>,
    num_bytes: Option<u32>,
    toc: Option<[u8; 100]>,
    quality: Option<u32>,
    is_cbr: bool,
    lame: Option<LameTag>,
}

/// Try to read a Xing/Info tag from the provided MPEG frame.
fn try_read_info_tag(buf: &[u8], header: &FrameHeader) -> Option<XingInfoTag> {
    // The Info header is a completely optional piece of information. Therefore, flatten an error
    // reading the tag into a None.
    try_read_info_tag_inner(buf, header).ok().flatten()
}

fn try_read_info_tag_inner(buf: &[u8], header: &FrameHeader) -> Result<Option<XingInfoTag>> {
    // Do a quick check that this is a Xing/Info tag.
    if !is_maybe_info_tag(buf, header) {
        return Ok(None);
    }

    // The position of the Xing/Info tag relative to the end of the header. This is equal to the
    // side information length for the frame. The CRC is not included in this offset calculation.
    let offset = MPEG_HEADER_LEN + header.side_info_len();

    // Start the CRC with the header and side information.
    let mut crc16 = Crc16AnsiLe::new(0);
    crc16.process_buf_bytes(&buf[..offset]);

    // Start reading the Xing/Info tag after the side information.
    let mut reader = MonitorStream::new(BufReader::new(&buf[offset..]), crc16);

    // Check for Xing/Info header.
    let id = reader.read_quad_bytes()?;

    if id != XING_TAG_ID && id != INFO_TAG_ID {
        return Ok(None);
    }

    // The "Info" id is used for CBR files.
    let is_cbr = id == INFO_TAG_ID;

    // Flags indicates what information is provided in this Xing/Info tag.
    let flags = reader.read_be_u32()?;

    let num_frames = if flags & 0x1 != 0 { Some(reader.read_be_u32()?) } else { None };

    let num_bytes = if flags & 0x2 != 0 { Some(reader.read_be_u32()?) } else { None };

    let toc = if flags & 0x4 != 0 {
        let mut toc = [0; 100];
        reader.read_buf_exact(&mut toc)?;
        Some(toc)
    }
    else {
        None
    };

    let quality = if flags & 0x8 != 0 { Some(reader.read_be_u32()?) } else { None };

    /// The full LAME extension size.
    const LAME_EXT_LEN: u64 = 36;
    /// The minimal LAME extension size up-to the encode delay & padding fields.
    const MIN_LAME_EXT_LEN: u64 = 24;

    // The LAME extension may not always be present, or complete. The important fields in the
    // extension are within the first 24 bytes. Therefore, try to read those if they're available.
    let lame = if reader.inner().bytes_available() >= MIN_LAME_EXT_LEN {
        // Encoder string.
        let mut encoder = [0; 9];
        reader.read_buf_exact(&mut encoder)?;

        // Revision.
        let _revision = reader.read_u8()?;

        // Lowpass filter value.
        let _lowpass = reader.read_u8()?;

        // Replay gain peak in 9.23 (bit) fixed-point format.
        let replaygain_peak = match reader.read_be_u32()? {
            0 => None,
            peak => Some(32767.0 * (peak as f32 / 2.0f32.powi(23))),
        };

        // Radio replay gain.
        let replaygain_radio = parse_lame_tag_replaygain(reader.read_be_u16()?, 1);

        // Audiophile replay gain.
        let replaygain_audiophile = parse_lame_tag_replaygain(reader.read_be_u16()?, 2);

        // Encoding flags & ATH type.
        let _encoding_flags = reader.read_u8()?;

        // Arbitrary bitrate.
        let _abr = reader.read_u8()?;

        let (enc_delay, enc_padding) = {
            let trim = reader.read_be_u24()?;

            if encoder[..4] == *b"LAME" || encoder[..4] == *b"Lavf" || encoder[..4] == *b"Lavc" {
                let delay = 528 + 1 + (trim >> 12);
                let padding = trim & ((1 << 12) - 1);

                (delay, padding.saturating_sub(528 + 1))
            }
            else {
                (0, 0)
            }
        };

        // If possible, attempt to read the extra fields of the extension if they weren't
        // truncated.
        let crc = if reader.inner().bytes_available() >= LAME_EXT_LEN - MIN_LAME_EXT_LEN {
            // Flags.
            let _misc = reader.read_u8()?;

            // MP3 gain.
            let _mp3_gain = reader.read_u8()?;

            // Preset and surround info.
            let _surround_info = reader.read_be_u16()?;

            // Music length.
            let _music_len = reader.read_be_u32()?;

            // Music (audio) CRC.
            let _music_crc = reader.read_be_u16()?;

            // The tag CRC. LAME always includes this CRC regardless of the protection bit, but
            // other encoders may only do so if the protection bit is set.
            if header.has_crc || encoder[..4] == *b"LAME" {
                // Read the CRC using the inner reader to not change the computed CRC.
                Some(reader.inner_mut().read_be_u16()?)
            }
            else {
                // No CRC is present.
                None
            }
        }
        else {
            // The tag is truncated. No CRC will be present.
            info!("xing tag lame extension is truncated");
            None
        };

        // If there was no CRC written, then assume the tag is correct. Otherwise, use the CRC.
        // Accept a written CRC of 0 which defacto means to ignore the CRC.
        let is_tag_ok = crc.is_none_or(|crc| crc == 0 || crc == reader.monitor().crc());

        if is_tag_ok {
            // The CRC matched or is not present.
            Some(LameTag {
                encoder: String::from_utf8_lossy(&encoder).into(),
                replaygain_peak,
                replaygain_radio,
                replaygain_audiophile,
                enc_delay,
                enc_padding,
            })
        }
        else {
            // The CRC did not match, this is probably not a LAME tag.
            warn!("xing tag lame extension crc mismatch");
            None
        }
    }
    else {
        // Frame not large enough for a LAME tag.
        info!("xing tag too small for lame extension");
        None
    };

    Ok(Some(XingInfoTag { num_frames, num_bytes, toc, quality, is_cbr, lame }))
}

fn parse_lame_tag_replaygain(value: u16, expected_name: u8) -> Option<f32> {
    // The 3 most-significant bits are the name code.
    let name = ((value & 0xe000) >> 13) as u8;

    if name == expected_name {
        let gain = (value & 0x01ff) as f32 / 10.0;
        Some(if value & 0x200 != 0 { -gain } else { gain })
    }
    else {
        None
    }
}

/// Perform a fast check to see if the packet contains a Xing/Info tag. If this returns true, the
/// packet should be parsed fully to ensure it is in fact a tag.
fn is_maybe_info_tag(buf: &[u8], header: &FrameHeader) -> bool {
    const MIN_XING_TAG_LEN: usize = 8;

    // Only supported with layer 3 packets.
    if header.layer != MpegLayer::Layer3 {
        return false;
    }

    // The position of the Xing/Info tag relative to the start of the packet. This is equal to the
    // side information length for the frame. The CRC is not included in this offset calculation.
    let offset = MPEG_HEADER_LEN + header.side_info_len();

    // The packet must be big enough to contain a tag.
    if buf.len() < offset + MIN_XING_TAG_LEN {
        return false;
    }

    // The tag ID must be present and correct.
    let id = &buf[offset..offset + 4];

    if id != XING_TAG_ID && id != INFO_TAG_ID {
        return false;
    }

    // The side information, which follows the header and optional CRC, should be zeroed.
    !buf[header.header_size()..offset].iter().any(|&b| b != 0)
}

const VBRI_TAG_ID: [u8; 4] = *b"VBRI";

/// The contents of a VBRI tag.
#[allow(dead_code)]
struct VbriTag {
    num_bytes: u32,
    num_mpeg_frames: u32,
}

/// Try to read a VBRI tag from the provided MPEG frame.
fn try_read_vbri_tag(buf: &[u8], header: &FrameHeader) -> Option<VbriTag> {
    // The VBRI header is a completely optional piece of information. Therefore, flatten an error
    // reading the tag into a None.
    try_read_vbri_tag_inner(buf, header).ok().flatten()
}

fn try_read_vbri_tag_inner(buf: &[u8], header: &FrameHeader) -> Result<Option<VbriTag>> {
    // Do a quick check that this is a VBRI tag.
    if !is_maybe_vbri_tag(buf, header) {
        return Ok(None);
    }

    let mut reader = BufReader::new(buf);

    // The VBRI tag is always 32 bytes after the header.
    reader.ignore_bytes(MPEG_HEADER_LEN as u64 + 32)?;

    // Check for the VBRI signature.
    let id = reader.read_quad_bytes()?;

    if id != VBRI_TAG_ID {
        return Ok(None);
    }

    // The version is always 1.
    let version = reader.read_be_u16()?;

    if version != 1 {
        return Ok(None);
    }

    // Delay is a 2-byte big-endiann floating point value?
    let _delay = reader.read_be_u16()?;
    let _quality = reader.read_be_u16()?;

    let num_bytes = reader.read_be_u32()?;
    let num_mpeg_frames = reader.read_be_u32()?;

    Ok(Some(VbriTag { num_bytes, num_mpeg_frames }))
}

/// Perform a fast check to see if the packet contains a VBRI tag. If this returns true, the
/// packet should be parsed fully to ensure it is in fact a tag.
fn is_maybe_vbri_tag(buf: &[u8], header: &FrameHeader) -> bool {
    const MIN_VBRI_TAG_LEN: usize = 26;
    const VBRI_TAG_OFFSET: usize = MPEG_HEADER_LEN + 32;

    // Only supported with layer 3 packets.
    if header.layer != MpegLayer::Layer3 {
        return false;
    }

    // The packet must be big enough to contain a tag.
    if buf.len() < VBRI_TAG_OFFSET + MIN_VBRI_TAG_LEN {
        return false;
    }

    // The tag ID must be present and correct.
    let id = &buf[VBRI_TAG_OFFSET..VBRI_TAG_OFFSET + 4];

    if id != VBRI_TAG_ID {
        return false;
    }

    // The bytes preceeding the VBRI tag (mostly the side information) should be all 0.
    !buf[header.header_size()..VBRI_TAG_OFFSET].iter().any(|&b| b != 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::{ChannelMode, Emphasis, MpegVersion};

    #[test]
    fn test_is_maybe_info_tag_with_crc() {
        let header = FrameHeader {
            version: MpegVersion::Mpeg1,
            layer: MpegLayer::Layer3,
            bitrate: 128000,
            sample_rate: 44100,
            sample_rate_idx: 0,
            channel_mode: ChannelMode::Stereo,
            emphasis: Emphasis::None,
            is_copyrighted: false,
            is_original: false,
            has_padding: false,
            has_crc: true,
            frame_size: 417,
        };

        let mut buf = vec![0u8; 100];
        // Header
        buf[0..4].copy_from_slice(&[0xff, 0xfa, 0x90, 0x44]);
        // CRC (non-zero)
        buf[4] = 0x12;
        buf[5] = 0x34;
        // Tag ID at offset 32 + 4 = 36
        buf[36..40].copy_from_slice(b"Xing");

        // Ensure the heuristic returns true even if a non-zero CRC is present.
        assert!(is_maybe_info_tag(&buf, &header));
    }

    #[test]
    fn test_is_maybe_vbri_tag_with_crc() {
        let header = FrameHeader {
            version: MpegVersion::Mpeg1,
            layer: MpegLayer::Layer3,
            bitrate: 128000,
            sample_rate: 44100,
            sample_rate_idx: 0,
            channel_mode: ChannelMode::Stereo,
            emphasis: Emphasis::None,
            is_copyrighted: false,
            is_original: false,
            has_padding: false,
            has_crc: true,
            frame_size: 417,
        };

        let mut buf = vec![0u8; 100];
        // Header
        buf[0..4].copy_from_slice(&[0xff, 0xfa, 0x90, 0x44]);
        // CRC (non-zero)
        buf[4] = 0x12;
        buf[5] = 0x34;
        // Tag ID at offset 36
        buf[36..40].copy_from_slice(b"VBRI");

        // Ensure the heuristic returns true even if a non-zero CRC is present.
        assert!(is_maybe_vbri_tag(&buf, &header));
    }
}
