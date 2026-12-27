// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use std::collections::BTreeMap;
use std::io::{Seek, SeekFrom};

use symphonia_core::codecs::CodecParameters;
use symphonia_core::errors::{Error, Result, SeekErrorKind};
use symphonia_core::errors::{decode_error, reset_error, seek_error, unsupported_error};
use symphonia_core::formats::prelude::*;
use symphonia_core::formats::probe::{ProbeFormatData, ProbeableFormat, Score, Scoreable};
use symphonia_core::formats::well_known::FORMAT_ID_OGG;
use symphonia_core::io::*;
use symphonia_core::meta::{Metadata, MetadataLog, MetadataSideData};
use symphonia_core::support_format;

use log::{debug, info, warn};

use super::common::SideData;
use super::logical::LogicalStream;
use super::mappings;
use super::page::*;
use super::physical;

const OGG_FORMAT_INFO: FormatInfo =
    FormatInfo { format: FORMAT_ID_OGG, short_name: "ogg", long_name: "Ogg" };

/// How many parts of a chained stream are looked for when it is opened. The later ones are found
/// when they are read.
const MAX_KNOWN_PARTS: usize = 1000;

/// A physical stream in a chained one.
#[derive(Copy, Clone, Debug)]
struct Part {
    /// The position of its first page.
    pos: u64,
    /// Where it starts, in the time base of the first part.
    start: i64,
}

/// A chained stream. One sound track goes on from part to part.
struct Chain {
    /// The tracks as the first part has them, but with the length of the whole stream.
    tracks: Vec<Track>,
    /// The one that goes on.
    joined: usize,
    /// The known parts, in order.
    parts: Vec<Part>,
    /// The part that is read now.
    current: usize,
    /// The sound track of that part, if it has one.
    track: Option<Track>,
}

impl Chain {
    /// The time in the whole stream of a time in the current part.
    fn to_whole(&self, track: &Track, ts: i64) -> i64 {
        let ts = ts.saturating_sub(origin(track));
        self.parts[self.current].start.saturating_add(rescale(ts, track, &self.tracks[self.joined]))
    }

    /// The time in the current part of a time in the whole stream.
    fn to_part(&self, track: &Track, ts: i64) -> i64 {
        let ts = ts.saturating_sub(self.parts[self.current].start);
        origin(track).saturating_add(rescale(ts, &self.tracks[self.joined], track))
    }
}

/// Where a track starts. What comes before 0 isn't played.
fn origin(track: &Track) -> i64 {
    track.start_ts.get().max(0)
}

/// A time in the time base of one track in that of another one.
fn rescale(ts: i64, from: &Track, to: &Track) -> i64 {
    let (Some(from), Some(to)) = (from.time_base, to.time_base)
    else {
        return 0;
    };
    let numer = i128::from(ts) * i128::from(from.numer.get()) * i128::from(to.denom.get());
    let denom = i128::from(from.denom.get()) * i128::from(to.numer.get());
    (numer + denom / 2).div_euclid(denom).clamp(i64::MIN.into(), i64::MAX.into()) as i64
}

fn find_sound(tracks: &[Track]) -> Option<usize> {
    tracks.iter().position(|track| matches!(track.codec_params, Some(CodecParameters::Audio(_))))
}

/// OGG demultiplexer.
///
/// `OggReader` implements a demuxer for Xiph's OGG container format.
pub struct OggReader<'s> {
    reader: MediaSourceStream<'s>,
    media_info: MediaInfo,
    tracks: Vec<Track>,
    chapters: Option<ChapterGroup>,
    metadata: MetadataLog,
    /// The page reader.
    pages: PageReader,
    /// `LogicalStream` for each serial.
    streams: BTreeMap<u32, LogicalStream>,
    /// The position of the first byte of the current physical stream.
    phys_byte_range_start: u64,
    /// The position of the first byte of the next physical stream, if available.
    phys_byte_range_end: Option<u64>,
    /// Pages were lost since the last packet. The next one follows a gap.
    is_damaged: bool,
    /// The end was reached before the last page of each stream.
    is_cut_short: bool,
    /// The position of the first page.
    first_pos: u64,
    /// Where the last packet ends.
    end: i64,
    /// Set once a second physical stream was found.
    chain: Option<Chain>,
}

impl<'s> OggReader<'s> {
    pub fn try_new(mut mss: MediaSourceStream<'s>, opts: FormatOptions) -> Result<Self> {
        // A seekback buffer equal to the maximum OGG page size is required for this reader.
        mss.ensure_seekback_buffer(OGG_PAGE_MAX_SIZE);

        let first_pos = mss.pos();
        let pages = PageReader::try_new(&mut mss)?;

        if !pages.header().is_first_page {
            return unsupported_error("ogg: page is not marked as first");
        }

        let mut ogg = OggReader {
            reader: mss,
            media_info: Default::default(),
            tracks: Default::default(),
            chapters: opts.external_data.chapters,
            metadata: opts.external_data.metadata.unwrap_or_default(),
            streams: Default::default(),
            pages,
            phys_byte_range_start: 0,
            phys_byte_range_end: None,
            is_damaged: false,
            is_cut_short: false,
            first_pos,
            end: 0,
            chain: None,
        };

        ogg.start_new_physical_stream()?;
        ogg.find_parts()?;

        Ok(ogg)
    }

    /// Finds the parts of a chained stream and the length of all of them.
    fn find_parts(&mut self) -> Result<()> {
        let (true, Some(total_len), Some(mut end)) =
            (self.reader.is_seekable(), self.reader.byte_len(), self.phys_byte_range_end)
        else {
            return Ok(());
        };

        if end >= total_len || !self.start_chain() {
            return Ok(());
        }

        let mut parts = Vec::new();
        let first_start = self.tracks.get(find_sound(&self.tracks).unwrap_or(0)).map_or(0, origin);
        let mut whole_end = self.current_len().map(|len| first_start.saturating_add(len));

        while let Some(start) = whole_end.filter(|_| end < total_len && parts.len() < MAX_KNOWN_PARTS) {
            self.reader.seek(SeekFrom::Start(end))?;

            // What comes after the last part can be something else.
            if self.pages.next_page(&mut self.reader).is_err()
                || !self.pages.header().is_first_page
                || self.start_new_physical_stream().is_err()
            {
                break;
            }

            parts.push(Part { pos: end, start });
            whole_end = self.current_len().map(|len| start.saturating_add(len));

            match self.phys_byte_range_end {
                Some(next) if next > end => end = next,
                _ => break,
            }
        }

        let chain = self.chain.as_mut().expect("the chain was started above");
        if let Some(num_frames) = whole_end.and_then(|end| u64::try_from(end).ok()) {
            let track = &mut chain.tracks[chain.joined];
            track.with_num_frames(num_frames).with_duration(Duration::from(num_frames));
        }
        chain.parts.extend(parts);

        self.go_to_part(0)
    }

    /// How long the sound track of the current physical stream is, in the time base of the first
    /// one.
    fn current_len(&self) -> Option<i64> {
        let chain = self.chain.as_ref()?;
        // Without a sound track, a part takes no time.
        let Some(track) = find_sound(&self.tracks).map(|index| &self.tracks[index])
        else {
            return Some(0);
        };
        let end = i64::try_from(track.num_frames?).ok()?;
        let first = &chain.tracks[chain.joined];
        Some(rescale(end.saturating_sub(origin(track)), track, first).max(0))
    }

    /// Returns false if the first part has no sound track that can go on.
    fn start_chain(&mut self) -> bool {
        let Some(joined) = find_sound(&self.tracks)
        else {
            return false;
        };
        let track = self.tracks[joined].clone();
        let first = Part { pos: self.first_pos, start: origin(&track) };
        self.chain = Some(Chain {
            tracks: self.tracks.clone(),
            joined,
            parts: vec![first],
            current: 0,
            track: Some(track),
        });
        true
    }

    /// Goes to the start of a known part.
    fn go_to_part(&mut self, index: usize) -> Result<()> {
        let Some(part) = self.chain.as_ref().and_then(|chain| chain.parts.get(index).copied())
        else {
            return seek_error(SeekErrorKind::Unseekable);
        };

        self.reader.seek(SeekFrom::Start(part.pos))?;
        self.pages.next_page(&mut self.reader)?;

        if !self.pages.header().is_first_page {
            return decode_error("ogg: part doesn't start with a first page");
        }

        self.start_new_physical_stream()?;
        self.is_damaged = false;
        self.is_cut_short = false;
        self.take_part(index);
        Ok(())
    }

    /// Goes on with the physical stream that starts with the current page, which is at `pos`.
    fn start_next_part(&mut self, pos: u64) -> Result<()> {
        let is_chain = self.chain.is_some() || self.start_chain();

        self.start_new_physical_stream()?;

        if let Some(chain) = self.chain.as_mut().filter(|_| is_chain) {
            let index = chain.parts.partition_point(|part| part.pos < pos);

            if chain.parts.get(index).is_none_or(|part| part.pos != pos) {
                chain.parts.insert(index, Part { pos, start: self.end });
            }

            self.take_part(index);
        }

        Ok(())
    }

    /// Makes the physical stream that was just started a part of the chain.
    fn take_part(&mut self, index: usize) {
        if let Some(chain) = self.chain.as_mut() {
            chain.current = index;
            chain.track = find_sound(&self.tracks).map(|index| self.tracks[index].clone());
            self.end = chain.parts[index].start;

            if let Some(next) = chain.parts.get(index + 1) {
                self.phys_byte_range_end = Some(next.pos);
            }

            // Everything but how to decode it stays as it was.
            self.tracks = chain.tracks.clone();
            if let Some(track) = &chain.track {
                self.tracks[chain.joined].codec_params = track.codec_params.clone();
            }
            self.media_info = MediaInfo::from_tracks(&self.tracks);
        }
    }

    fn read_page(&mut self) -> Result<()> {
        let pos = self.reader.pos();

        // Try reading pages until a page is successfully read, or an IO error.
        loop {
            match self.pages.try_next_page(&mut self.reader) {
                Ok(_) => break,
                Err(Error::IoError(e)) => return Err(Error::from(e)),
                Err(e) => {
                    warn!("{e}");
                    self.is_damaged = true;
                }
            }
        }

        let page = self.pages.page();

        // If the page is marked as a first page, then try to start a new physical stream.
        if page.header.is_first_page {
            self.start_next_part(pos)?;
            return reset_error();
        }

        if let Some(stream) = self.streams.get_mut(&page.header.serial) {
            // TODO: Process side data.
            let _side_data = stream.read_page(&page)?;
            self.is_damaged |= stream.take_gap();
        }
        else {
            // If there is no associated logical stream with this page, then this is a
            // completely random page within the physical stream. Discard it.
        }

        Ok(())
    }

    fn have_all_streams_read_last_page(&self) -> bool {
        self.streams.iter().all(|(_, stream)| stream.has_read_last_page().unwrap_or(true))
    }

    fn peek_logical_packet(&self) -> Option<&Packet> {
        let page = self.pages.page();

        if let Some(stream) = self.streams.get(&page.header.serial) {
            stream.peek_packet()
        }
        else {
            None
        }
    }

    fn discard_logical_packet(&mut self) {
        let page = self.pages.page();

        // Consume a packet from the logical stream belonging to the current page.
        if let Some(stream) = self.streams.get_mut(&page.header.serial) {
            stream.consume_packet();
        }
    }

    fn next_logical_packet(&mut self) -> Result<Option<Packet>> {
        loop {
            let page = self.pages.page();

            // Read the next packet. Packets are only ever buffered in the logical stream of the
            // current page.
            if let Some(stream) = self.streams.get_mut(&page.header.serial) {
                if let Some(packet) = stream.next_packet() {
                    return Ok(Some(packet));
                }
            }

            match self.read_page() {
                // The next call goes on after the damage.
                Ok(_) if std::mem::take(&mut self.is_damaged) => return decode_error("ogg: damaged or missing page"),
                Ok(_) => (),
                Err(Error::IoError(err)) if err.kind() == std::io::ErrorKind::UnexpectedEof => {
                    // Check that all logical streams have read their last page.
                    if self.have_all_streams_read_last_page() || self.is_cut_short {
                        // All streams read their last page. End of stream has been reached.
                        return Ok(None);
                    }

                    // A stream did not reach its last page. Consider this an unexpected EOF, once.
                    self.is_cut_short = true;
                    return Err(Error::IoError(err));
                }
                Err(err) => return Err(err),
            }
        }
    }

    fn do_seek(&mut self, serial: u32, required_ts: Timestamp) -> Result<SeekedTo> {
        // The stream being seeked.
        let stream = match self.streams.get_mut(&serial) {
            Some(s) => s,
            None => return decode_error("ogg: serial not found in streams"),
        };

        // Subtract the maximum duration between random access points from the required timestamp.
        // This ensures any frames that need to be consumed or discarded by the decoder on reset
        // are dealt with before the required timestamp.
        let target_ts = required_ts.saturating_sub(stream.max_rap_period());

        debug!("seek: target_ts={target_ts} (rap={})", required_ts.saturating_delta(target_ts));

        // If the reader is seekable, then use the bisection method to coarsely seek to the nearest
        // page that ends before the required timestamp.
        if self.reader.is_seekable() {
            // Bisection method byte ranges. When these two values are equal, the bisection has
            // converged on the position of the correct page.
            let mut start_byte_pos = self.phys_byte_range_start;
            let mut end_byte_pos = match self.phys_byte_range_end {
                Some(v) => v,
                None => return decode_error("ogg: physical byte range end is unknown"),
            };

            // Bisect the stream while the byte range is large. For smaller ranges, a linear scan is
            // faster than having the the binary search converge.
            while end_byte_pos - start_byte_pos > 2 * OGG_PAGE_MAX_SIZE as u64 {
                // Find the middle of the upper and lower byte search range.
                let mid_byte_pos = (start_byte_pos + end_byte_pos) / 2;

                // Seek to the middle of the byte range.
                self.reader.seek(SeekFrom::Start(mid_byte_pos))?;

                // Read the next page.
                match self.pages.next_page_for_serial(&mut self.reader, serial) {
                    Ok(_) => (),
                    _ => {
                        // No more pages for the stream from the mid-point onwards.
                        debug!(
                            "seek: bisect step: byte_range=\
                            [{start_byte_pos}, {mid_byte_pos}, {end_byte_pos}]",
                        );

                        end_byte_pos = mid_byte_pos;
                        continue;
                    }
                }

                // Probe the page to get the start and end timestamp.
                let (start_ts, end_ts) = stream.inspect_page(&self.pages.page());

                debug!(
                    "seek: bisect step: page={{ start_ts={start_ts}, end_ts={end_ts} }} \
                    byte_range=[{start_byte_pos}, {mid_byte_pos}, {end_byte_pos}]",
                );

                if target_ts < start_ts {
                    // The required timestamp is less-than the timestamp of the first sample in the
                    // page. Update the upper bound and bisect again.
                    end_byte_pos = mid_byte_pos;
                }
                else if target_ts > end_ts {
                    // The required timestamp is greater-than the timestamp of the final sample in
                    // the in the page. Update the lower bound and bisect again.
                    start_byte_pos = mid_byte_pos;
                }
                else {
                    // The sample with the required timestamp is contained in the page. The
                    // bisection has converged on the correct page so stop the bisection.
                    start_byte_pos = mid_byte_pos;
                    end_byte_pos = mid_byte_pos;
                    break;
                }
            }

            // If the bisection did not converge, then the linear search must continue from the
            // lower-bound (start) position of what would've been the next iteration of bisection.
            if start_byte_pos != end_byte_pos {
                self.reader.seek(SeekFrom::Start(start_byte_pos))?;

                match self.pages.next_page_for_serial(&mut self.reader, serial) {
                    Ok(_) => (),
                    _ => return seek_error(SeekErrorKind::OutOfRange),
                }
            }

            // Reset all logical bitstreams since the physical stream will be reading from a new
            // location now.
            self.is_damaged = false;
            self.is_cut_short = false;

            for (&s, stream) in self.streams.iter_mut() {
                stream.reset();

                // Read in the current page since it contains our timestamp.
                if s == serial {
                    stream.read_page(&self.pages.page())?;
                }
            }
        }

        // Consume packets until reaching the desired timestamp.
        let actual_ts = loop {
            match self.peek_logical_packet() {
                Some(packet) => {
                    // Skip packets not belonging to the stream being seeked.
                    if packet.track_id != serial {
                        continue;
                    }

                    match packet.pts.checked_add(packet.dur) {
                        Some(next_packet_ts) if next_packet_ts < target_ts => (),
                        // Packet exceeds the requested timestamp, or the representable range.
                        _ => break packet.pts,
                    };

                    self.discard_logical_packet();
                }
                _ => match self.read_page() {
                    Ok(_) => (),
                    Err(Error::IoError(err)) if err.kind() == std::io::ErrorKind::UnexpectedEof => {
                        // If all streams have read their last page, then the seek was out-of-range.
                        if self.have_all_streams_read_last_page() {
                            return seek_error(SeekErrorKind::OutOfRange);
                        }

                        // If a stream did not read its last page then this is an unexpected EOF.
                        return Err(Error::IoError(err));
                    }
                    Err(err) => return Err(err),
                },
            }
        };

        debug!(
            "seeked track={:#x} to packet_ts={} (delta={})",
            serial,
            actual_ts,
            actual_ts.saturating_delta(required_ts),
        );

        Ok(SeekedTo { track_id: serial, actual_ts, required_ts })
    }

    /// Seeks in the current physical stream.
    fn seek_in_part(&mut self, to: SeekTo) -> Result<SeekedTo> {
        // Get the timestamp of the desired audio frame.
        let (required_ts, serial) = match to {
            // Frame timestamp given.
            SeekTo::Timestamp { ts, track_id } => {
                // Check if the user provided an invalid track ID.
                if let Some(stream) = self.streams.get(&track_id) {
                    let track = stream.track();

                    // Timestamp lower-bound out-of-range.
                    if ts < track.start_ts {
                        return seek_error(SeekErrorKind::OutOfRange);
                    }

                    // Timestamp upper-bound out-of-range.
                    if let Some(num_frames) = track.num_frames {
                        let max_ts = track
                            .start_ts
                            .checked_add(Duration::from(num_frames))
                            .ok_or(Error::SeekError(SeekErrorKind::Unseekable))?;

                        if ts > max_ts {
                            return seek_error(SeekErrorKind::OutOfRange);
                        }
                    }
                }
                else {
                    return seek_error(SeekErrorKind::InvalidTrack);
                }

                (ts, track_id)
            }
            // Time value given, calculate frame timestamp from sample rate.
            SeekTo::Time { time, track_id } => {
                // Get the track serial.
                let serial = if let Some(serial) = track_id {
                    serial
                }
                else if let Some(first_track) = self.tracks.first() {
                    first_track.id
                }
                else {
                    // No tracks.
                    return seek_error(SeekErrorKind::Unseekable);
                };

                // Convert the time to a timestamp.
                let ts = if let Some(stream) = self.streams.get(&serial) {
                    let track = stream.track();

                    // The timebase is required to calculate the timestamp.
                    let tb = track.time_base.ok_or(Error::SeekError(SeekErrorKind::Unseekable))?;

                    // If the timestamp overflows, the seek if out-of-range.
                    let ts = tb
                        .calc_timestamp(time)
                        .ok_or(Error::SeekError(SeekErrorKind::OutOfRange))?;

                    // Timestamp lower-bound out-of-range.
                    if ts < track.start_ts {
                        return seek_error(SeekErrorKind::OutOfRange);
                    }

                    // Timestamp upper-bound out-of-range.
                    if let Some(num_frames) = track.num_frames {
                        let max_ts = track
                            .start_ts
                            .checked_add(Duration::from(num_frames))
                            .ok_or(Error::SeekError(SeekErrorKind::Unseekable))?;

                        if ts > max_ts {
                            return seek_error(SeekErrorKind::OutOfRange);
                        }
                    }

                    ts
                }
                else {
                    // No mapper for track. The user provided a bad track ID.
                    return seek_error(SeekErrorKind::InvalidTrack);
                };

                (ts, serial)
            }
        };

        debug!("seeking track={serial:#x} to frame_ts={required_ts}");

        // Do the actual seek.
        self.do_seek(serial, required_ts)
    }

    fn start_new_physical_stream(&mut self) -> Result<()> {
        // The new mapper set.
        let mut streams = BTreeMap::<u32, LogicalStream>::new();

        // The start of page position.
        let mut byte_range_start = self.reader.pos();

        // Pre-condition: This function is only called when the current page is marked as a
        // first page.
        assert!(self.pages.header().is_first_page);

        info!("starting new physical stream");

        // The first page of each logical stream, marked with the first page flag, must contain the
        // identification packet for the encapsulated codec bitstream. The first page for each
        // logical stream from the current logical stream group must appear before any other pages.
        // That is to say, if there are N logical streams, then the first N pages must contain the
        // identification packets for each respective logical stream.
        loop {
            let header = self.pages.header();

            if !header.is_first_page {
                break;
            }

            byte_range_start = self.reader.pos();

            // There should only be a single packet, the identification packet, in the first page.
            if let Some(pkt) = self.pages.first_packet() {
                // If a stream mapper has been detected, create a logical stream with it.
                if let Some(mapper) = mappings::detect(header.serial, pkt)? {
                    info!(
                        "selected {} mapper for stream with serial={:#x}",
                        mapper.name(),
                        header.serial
                    );

                    streams.insert(header.serial, LogicalStream::new(mapper));
                }
            }

            // Read the next page.
            self.pages.next_page(&mut self.reader)?;
        }

        // Each logical stream may contain additional header packets after the identification packet
        // that contains format-relevant information such as setup and metadata. These packets,
        // for all logical streams, should be grouped together after the identification packets.
        // Reading pages consumes these headers and returns any relevant data as side data. Read
        // pages until all headers are consumed and the first bitstream packets are buffered.
        loop {
            let page = self.pages.page();

            if let Some(stream) = streams.get_mut(&page.header.serial) {
                let side_data = stream.read_page_init(&page, true)?;

                // Consume each piece of side data.
                for data in side_data {
                    match data {
                        SideData::Metadata { rev, side_data } => {
                            // Those of the first part go for the whole stream.
                            if self.chain.is_some() {
                                continue;
                            }

                            self.metadata.push(rev);

                            // Process side data.
                            for data in side_data {
                                if let MetadataSideData::Chapters(chapters) = data {
                                    self.chapters = Some(chapters);
                                }
                            }
                        }
                    }
                }

                if stream.has_packets() {
                    break;
                }
            }

            // The current page has been consumed and we're committed to reading a new one. Record
            // the end of the current page.
            byte_range_start = self.reader.pos();

            self.pages.next_page(&mut self.reader)?;
        }

        // Probe the logical streams for their start and end pages.
        physical::probe_stream_start(
            &mut self.reader,
            &mut self.pages,
            &mut streams,
            byte_range_start,
        )?;

        let mut byte_range_end = Default::default();

        // If the media source stream is seekable, then try to determine the duration of each
        // logical stream, and the length in bytes of the physical stream.
        if self.reader.is_seekable() {
            if let Some(total_len) = self.reader.byte_len() {
                byte_range_end = physical::probe_stream_end(
                    &mut self.reader,
                    &mut self.pages,
                    &mut streams,
                    byte_range_start,
                    total_len,
                )?
                .or(Some(total_len));
            }
        }

        // At this point it can safely be assumed that a new physical stream is starting.

        // Clear the existing track listing.
        self.tracks.clear();

        // Add a track for each logical stream.
        for (&serial, stream) in streams.iter() {
            // Warn if the track is not ready. This should not happen if the physical stream was
            // muxed properly.
            if !stream.is_ready() {
                warn!("track for serial={serial:#x} may not be ready");
            }

            self.tracks.push(stream.track().clone());
        }

        // Update media information.
        self.media_info = MediaInfo::from_tracks(&self.tracks);

        // Replace all logical streams with the new set.
        self.streams = streams;

        // Store the lower and upper byte boundaries of the physical stream for seeking.
        self.phys_byte_range_start = byte_range_start;
        self.phys_byte_range_end = byte_range_end;

        Ok(())
    }
}

impl Scoreable for OggReader<'_> {
    fn score(_src: ScopedStream<&mut MediaSourceStream<'_>>) -> Result<Score> {
        Ok(Score::Supported(255))
    }
}

impl ProbeableFormat<'_> for OggReader<'_> {
    fn try_probe_new(
        mss: MediaSourceStream<'_>,
        opts: FormatOptions,
    ) -> Result<Box<dyn FormatReader + '_>> {
        Ok(Box::new(OggReader::try_new(mss, opts)?))
    }

    fn probe_data() -> &'static [ProbeFormatData] {
        &[support_format!(
            OGG_FORMAT_INFO,
            &["ogg", "ogv", "oga", "ogx", "ogm", "spx", "opus"],
            &["video/ogg", "audio/ogg", "application/ogg"],
            &[b"OggS"]
        )]
    }
}

impl FormatReader for OggReader<'_> {
    fn format_info(&self) -> &FormatInfo {
        &OGG_FORMAT_INFO
    }

    fn media_info(&self) -> &MediaInfo {
        &self.media_info
    }

    fn next_packet(&mut self) -> Result<Option<Packet>> {
        while let Some(mut packet) = self.next_logical_packet()? {
            let end = packet.pts.saturating_add(packet.dur).get();

            // The other tracks are not part of the chain.
            let sound = find_sound(&self.tracks).map(|index| self.tracks[index].id);

            let Some(chain) = self.chain.as_ref().filter(|chain| chain.current > 0)
            else {
                if sound == Some(packet.track_id) {
                    self.end = end;
                }
                return Ok(Some(packet));
            };

            let Some(track) = chain.track.as_ref().filter(|track| track.id == packet.track_id)
            else {
                continue;
            };

            self.end = chain.to_whole(track, end);
            packet.track_id = chain.tracks[chain.joined].id;
            packet.pts = Timestamp::new(chain.to_whole(track, packet.pts.get()));
            packet.dts = Timestamp::new(chain.to_whole(track, packet.dts.get()));
            packet.dur = Duration::from(self.end.saturating_sub(packet.pts.get()).max(0) as u64);
            return Ok(Some(packet));
        }

        Ok(None)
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

    fn seek(&mut self, _mode: SeekMode, to: SeekTo) -> Result<SeekedTo> {
        let Some(chain) = &self.chain
        else {
            return self.seek_in_part(to);
        };

        let whole = &chain.tracks[chain.joined];
        let track_id = whole.id;

        let required_ts = match to {
            SeekTo::Timestamp { ts, track_id: id } if id == track_id => ts,
            SeekTo::Time { time, track_id: id } if id.is_none_or(|id| id == track_id) => whole
                .time_base
                .and_then(|time_base| time_base.calc_timestamp(time))
                .ok_or(Error::SeekError(SeekErrorKind::OutOfRange))?,
            _ => return seek_error(SeekErrorKind::InvalidTrack),
        };

        let num_before = chain.parts.partition_point(|part| part.start <= required_ts.get());
        let Some(index) = num_before.checked_sub(1)
        else {
            return seek_error(SeekErrorKind::OutOfRange);
        };
        let is_last = num_before == chain.parts.len();

        if index != chain.current {
            self.go_to_part(index)?;
        }

        let (ts, part_track_id) = {
            let chain = self.chain.as_ref().expect("the stream is chained");
            let Some(track) = &chain.track
            else {
                return seek_error(SeekErrorKind::Unseekable);
            };
            let ts = chain.to_part(track, required_ts.get());
            // Rounding may have put it after the end.
            let end = track.num_frames.filter(|_| !is_last).and_then(|end| i64::try_from(end).ok());
            (Timestamp::new(end.map_or(ts, |end| ts.min(end))), track.id)
        };

        match self.seek_in_part(SeekTo::Timestamp { ts, track_id: part_track_id }) {
            Ok(seeked) => {
                let chain = self.chain.as_ref().expect("the stream is chained");
                if let Some(track) = &chain.track {
                    self.end = chain.to_whole(track, seeked.actual_ts.get());
                }
            }
            // It went on to the start of the next part, where the last packet now ends.
            Err(Error::ResetRequired) => (),
            Err(err) => return Err(err),
        }

        Ok(SeekedTo { track_id, required_ts, actual_ts: Timestamp::new(self.end) })
    }

    fn into_inner<'s>(self: Box<Self>) -> MediaSourceStream<'s>
    where
        Self: 's,
    {
        self.reader
    }
}
