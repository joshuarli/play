// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use symphonia_core::codecs::CodecParameters;
use symphonia_core::support_format;

use symphonia_core::errors::{
    Error, Result, SeekErrorKind, decode_error, seek_error, unsupported_error,
};
use symphonia_core::formats::prelude::*;
use symphonia_core::formats::TrackFlags;
use symphonia_core::formats::probe::{ProbeFormatData, ProbeableFormat, Score, Scoreable};
use symphonia_core::formats::well_known::FORMAT_ID_ISOMP4;
use symphonia_core::io::*;
use symphonia_core::meta::{ChapterGroup, Metadata, MetadataBuilder, MetadataLog, MetadataRevision, RawValue, Tag};
use symphonia_core::units::Time;

use std::collections::HashMap;
use std::io::{Seek, SeekFrom};
use std::num::NonZero;
use std::sync::Arc;

use crate::atoms::stsd::Settings;
use crate::atoms::{AtomError, AtomIterator, AtomType, HandlerType, Place, ReadAtom};
use crate::atoms::{FtypAtom, MetaAtom, MoofAtom, MoovAtom, SidxAtom, TrakAtom};
use crate::chapters::{MAX_TEXT_LEN, chapters, sample_text};
use crate::stream::*;

use log::{debug, info, trace, warn};

const ISOMP4_FORMAT_INFO: FormatInfo = FormatInfo {
    format: FORMAT_ID_ISOMP4,
    short_name: "isomp4",
    long_name: "ISO Base Media File Format",
};

#[derive(Clone)]
pub struct TrackState {
    /// The track number.
    track_num: usize,
    /// The track ID.
    track_id: u32,
    /// The current segment.
    cur_seg: usize,
    /// The current sample index relative to the track.
    next_sample: u32,
    /// The current sample byte position relative to the start of the track.
    next_sample_pos: u64,
    /// The base position of the last sample.
    base_pos: Option<u64>,
    /// The number of the sample entry of the last sample, if nothing was skipped since.
    sample_desc_index: Option<u32>,
}

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a.max(1)
}

fn rotation_degrees(a: f64, b: f64) -> Option<i32> {
    let degrees = b.atan2(a).to_degrees();
    let rounded = degrees.round();
    if (degrees - rounded).abs() > 1.0 {
        return None;
    }
    let normalized = ((rounded as i32) % 360 + 360) % 360;
    Some(normalized)
}

/// The longest sound that an encoder adds at the end, in parts of a second. If more follows, the stated end is wrong.
const MAX_ENCODER_GAP: u64 = 8;

/// Whether what follows `media_end` in a track can be what its encoder added.
fn is_encoder_gap(timespan: &TimeSpan, media_end: u64) -> bool {
    timespan
        .duration
        .get()
        .checked_sub(media_end)
        .is_some_and(|gap| gap <= u64::from(timespan.timescale.get()) / MAX_ENCODER_GAP)
}

/// Gets where the sound starts and how long it is from the tag of iTunes, in frames. The tag has hexadecimal numbers: one
/// that is always 0, what the encoder added in front and at the end, and the length without that.
fn itunes_gapless(revision: &MetadataRevision) -> Option<(u64, u64)> {
    let tag = revision.media.tags.iter().find(|tag| tag.raw.key.ends_with(":iTunSMPB"))?;
    let RawValue::String(value) = &tag.raw.value else { return None };
    let mut numbers = value.split_whitespace().skip(1).map(|number| u64::from_str_radix(number, 16).ok());
    let start = numbers.next()??;
    let _padding = numbers.next()??;
    let len = numbers.next()??;
    (start > 0 && start <= MAX_ITUNES_START && len > 0).then_some((start, len))
}

/// Two frames of AAC, twice as long for HE-AAC, and some more.
const MAX_ITUNES_START: u64 = 8192;

impl TrackState {
    pub fn make(
        track_num: usize,
        trak: &TrakAtom,
        timespan: &TimeSpan,
        movie: (u32, u64),
        placement: Placement,
    ) -> (Self, Track) {
        let mut track = Track::new(trak.tkhd.id);

        // Track header flag 0x1 (enabled): an enabled track maps to the
        // default disposition, matching libavformat's mov demuxer.
        if trak.tkhd.flags & 0x1 != 0 {
            track.with_flags(TrackFlags::DEFAULT);
        }

        // Media header language and handler name, matching the stream
        // metadata libavformat's mov demuxer exposes.
        if !trak.mdia.mdhd.language.is_empty() {
            track.with_language(&trak.mdia.mdhd.language);
        }
        if !trak.mdia.hdlr.name.is_empty() {
            track.with_handler_name(&trak.mdia.hdlr.name);
        }

        track.with_codec_tag(&trak.mdia.minf.stbl.stsd.codec_tag());

        // Create the codec parameters using the sample description atom.
        if let Some(mut codec_params) = trak.mdia.minf.stbl.stsd.make_codec_params() {
            if let CodecParameters::Video(video) = &mut codec_params {
                let display_w = trak.tkhd.width >> 16;
                let display_h = trak.tkhd.height >> 16;
                // The sample entry says it exactly. A size that is the coded one says nothing, so
                // the stream itself can still say it.
                if display_w > 0 && display_h > 0 && video.sample_aspect_ratio.is_none() {
                    if let (Some(coded_w), Some(coded_h)) = (video.width, video.height)
                        && coded_w > 0
                        && coded_h > 0
                        && (display_w, display_h) != (u32::from(coded_w), u32::from(coded_h))
                    {
                        let num = u64::from(display_w) * u64::from(coded_h);
                        let den = u64::from(display_h) * u64::from(coded_w);
                        let gcd = gcd(num, den);
                        video.with_sample_aspect_ratio(((num / gcd) as u32, (den / gcd) as u32));
                    }
                }
                let a = f64::from(trak.tkhd.matrix[0]) / 65536.0;
                let b = f64::from(trak.tkhd.matrix[1]) / 65536.0;
                if (a.abs() > 0.5 || b.abs() > 0.5)
                    && let Some(degrees) = rotation_degrees(a, b)
                {
                    video.with_rotation(degrees);
                }
            }
            // The field of the sample entry has no room for a rate above 65535 Hz. PCM has no other
            // settings, and its media time is counted in frames.
            if let CodecParameters::Audio(audio) = &mut codec_params
                && audio.sample_rate == Some(0)
            {
                audio.sample_rate = Some(timespan.timescale.get());
            }
            track.with_codec_params(codec_params);
        }

        // Populate timing information. When the track carries an edit
        // list, the presentation duration is the sum of the segment
        // durations (movie timescale) rather than the raw mdhd media
        // duration: the edit list is where AAC encoder priming and
        // padding are trimmed (libavformat mov.c applies the same
        // accounting). Only forward-rate edits participate; anything
        // exotic falls back to the raw media duration. A recorder that
        // doesn't know the length yet leaves the last segment at 0. Pictures
        // are presented as much later than they are decoded as their media
        // starts later, so only sound loses its start. `movie` has the
        // movie's time scale and lead.
        let (movie_timescale, lead) = movie;
        let priming = match &track.codec_params {
            Some(CodecParameters::Audio(_)) => placement.media_start.unsigned_abs(),
            _ => 0,
        };
        let duration = match trak.edts.as_ref().and_then(|edts| edts.elst.as_ref()) {
            Some(elst)
                if elst.entries.last().is_some_and(|entry| entry.segment_duration > 0)
                    && (elst.start().is_some()
                        || elst.entries.iter().all(|entry| {
                            entry.media_rate_int == 1 && entry.media_time >= 0
                        })) =>
            {
                let segments = elst
                    .entries
                    .iter()
                    .fold(0u64, |sum, entry| sum.saturating_add(entry.segment_duration))
                    .saturating_sub(lead);
                let scaled = u128::from(segments)
                    * u128::from(timespan.timescale.get())
                    / u128::from(movie_timescale.max(1));
                Duration::new(u64::try_from(scaled).unwrap_or(u64::MAX))
            }
            _ => Duration::new(
                timespan
                    .duration
                    .get()
                    .saturating_add(placement.delay)
                    .saturating_sub(priming),
            ),
        };

        track
            .with_time_base(TimeBase::from_recip(timespan.timescale))
            .with_duration(duration);

        // If the track is an audio track, and the timescale is equal to the sample rate, then the
        // number of frames is equal to the duration. This is the case for almost all audio tracks.
        // If not, there is no generic, low overhead, & precise way to determine the number of
        // frames.
        if matches!(track.codec_params, Some(CodecParameters::Video(_))) {
            track.with_num_frames(u64::from(trak.mdia.minf.stbl.stsz.sample_count));
        }

        if let Some(CodecParameters::Audio(audio)) = &track.codec_params {
            if let Some(sample_rate) = audio.sample_rate {
                if sample_rate == timespan.timescale.get() {
                    track.with_num_frames(timespan.duration.get());
                }
            }
        }

        let state = Self {
            track_num,
            track_id: trak.tkhd.id,
            cur_seg: 0,
            next_sample: 0,
            next_sample_pos: 0,
            base_pos: None,
            sample_desc_index: None,
        };

        (state, track)
    }
}

/// Information regarding the next sample.
#[derive(Debug)]
struct NextSampleInfo {
    /// The track number of the next sample.
    track_num: usize,
    /// The track id.
    track_id: u32,
    /// The timestamp of the next sample.
    ts: Timestamp,
    /// The decode timestamp of the next sample.
    dts: Timestamp,
    /// The timestamp expressed in seconds.
    time: Time,
    /// The duration of the next sample.
    dur: Duration,
    /// Whether the sample is only there because others need it.
    is_hidden: bool,
    /// The segment containing the next sample.
    seg_idx: usize,
}

/// Information regarding a sample.
#[derive(Debug)]
struct SampleDataInfo {
    /// The position of the sample in the track.
    pos: u64,
    /// The length of the sample.
    len: u32,
}

/// A representation of time, defining a duration relative to a specific frequency
#[derive(Debug)]
pub struct TimeSpan {
    pub timescale: NonZero<u32>,
    pub duration: Duration,
}

impl Default for TimeSpan {
    fn default() -> Self {
        Self { timescale: NonZero::new(1).expect("1 is non-zero"), duration: Duration::ZERO }
    }
}

impl TimeSpan {
    pub fn new(timescale: NonZero<u32>, duration: Duration) -> Self {
        TimeSpan { timescale, duration }
    }
}

/// ISO Base Media File Format (MP4, M4A, MOV, etc.) demultiplexer.
///
/// `IsoMp4Reader` implements a demuxer for the ISO Base Media File Format.
pub struct IsoMp4Reader<'s> {
    iter: AtomIterator<MediaSourceStream<'s>>,
    media_info: MediaInfo,
    tracks: Vec<Track>,
    metadata: MetadataLog,
    chapters: Option<ChapterGroup>,
    /// Segments of the movie. Sorted in ascending order by sequence number.
    segs: Vec<Box<dyn StreamSegment>>,
    /// State tracker for each track.
    track_states: Vec<TrackState>,
    /// Optional, movie extends atom used for fragmented streams.
    moov: Arc<MoovAtom>,
    /// The total length of the stream, if known. A file that is still being written gets longer.
    total_len: Option<u64>,
    /// The segment that an error last said ends after the file does.
    last_cut_seg: Option<usize>,
    /// Where the edit list of each track puts its media.
    placements: Arc<[Placement]>,
    /// The time of each track that the fragments state for the start of the stream.
    origins: Vec<i64>,
    /// Where the fragments start, if they can be gone to.
    fragments: Option<Place>,
    /// The time of each track that the first fragments state.
    first_origins: Vec<i64>,
    /// The fragments between the movie atom and the next segment were passed over.
    is_after_gap: bool,
    /// The segments that were known before the reader went elsewhere for a seek.
    left_segs: Option<(Vec<Box<dyn StreamSegment>>, bool)>,
}

impl<'s> IsoMp4Reader<'s> {
    pub fn try_new(mut mss: MediaSourceStream<'s>, opts: FormatOptions) -> Result<Self> {
        // To get to beginning of the atom.
        mss.seek_buffered_rel(-4);

        let is_seekable = mss.is_seekable();

        let mut ftyp = None;
        let mut moov = None;

        // Get the total length of the stream, if possible.
        let total_len = if is_seekable {
            let pos = mss.pos();
            let len = mss.seek(SeekFrom::End(0))?;
            mss.seek(SeekFrom::Start(pos))?;
            info!("stream is seekable with len={len} bytes.");
            Some(len)
        }
        else {
            None
        };

        let mut metadata = opts.external_data.metadata.unwrap_or_default();

        // Parse all atoms if the stream is seekable, otherwise parse all atoms up-to the mdat atom.
        let mut it = AtomIterator::new(mss, total_len);
        // Maps each track id to its cumulative duration (TimeSpan) as parsed from the segment
        // index.
        let mut sidx_timespans: HashMap<u32, TimeSpan> = HashMap::new();
        // Where the part of the file ends that the segment index is about.
        let mut sidx_end = 0;

        while let Some(header) = it.next_header()? {
            // Top-level atoms.
            match header.atom_type() {
                AtomType::FileType => {
                    ftyp = it.read_atom::<FtypAtom>().ok();
                }
                AtomType::Movie => {
                    moov = Some(it.read_atom::<MoovAtom>()?);
                }
                AtomType::SegmentIndex => {
                    let sidx = it.read_atom::<SidxAtom>()?;

                    sidx_end = sidx.references.iter().fold(sidx.first_offset, |end, reference| {
                        end.saturating_add(u64::from(reference.reference_size))
                    });

                    // Calculate the total duration, per track, from the segment index atoms.
                    let sidx_timespan = sidx_timespans
                        .entry(sidx.reference_id)
                        .or_insert(TimeSpan::new(sidx.timescale, Duration::ZERO));

                    if sidx_timespan.timescale != sidx.timescale {
                        return unsupported_error(
                            "isomp4: different sidx timescale for the same track",
                        );
                    }

                    // Don't overflow.
                    // TODO: Duration should maybe be None since SIDX is non-authoritative.
                    sidx_timespan.duration = sidx_timespan
                        .duration
                        .checked_add(Duration::new(sidx.total_duration))
                        .ok_or(Error::DecodeError("isomp4: sidx total duration overflow"))?
                }
                AtomType::MediaData | AtomType::MovieFragment => {
                    // The mdat atom contains the codec bitstream data. For fragmented streams, a
                    // moof + mdat pair is required. If the moov atom has been read, then
                    // the top-level atom scan can exit here and begin playback immediately as an
                    // optimization. If not, then the scan must continue.
                    //
                    // The scan must also exit if the source is unseekable because in that case
                    // the format reader cannot skip past these atoms without dropping packets.
                    let is_playable = moov.is_some();

                    if is_playable || !is_seekable {
                        if !is_playable {
                            warn!("mp4 is not streamable.");
                        }
                        break;
                    }
                }
                AtomType::Meta => {
                    // Read the metadata atom and append it to the log.
                    let meta = it.read_atom::<MetaAtom>();

                    if let Some(rev) = meta.ok().and_then(|mut meta| meta.take_metadata()) {
                        metadata.push(rev);
                    }
                }
                // It goes on to the end of the file. Zeros after the last atom look like that, and there can be
                // gigabytes of them.
                _ if header.size().is_none() && moov.is_some() => {
                    it.skip_atom()?;
                    break;
                }
                AtomType::Free => (),
                AtomType::Skip => (),
                _ => {
                    info!("skipping top-level atom: {:?}.", header.atom_type());
                }
            }
        }

        if moov.is_none() {
            return unsupported_error("isomp4: missing moov atom");
        }

        // If the top-level atom scan iterated across the entire source (e.g., if moov was the last
        // atom), then the iterator must return to the first moof or mdat atom. This is only
        // possible if the source is seekable. If it's not, then the media will be effectively
        // unplayable.
        if is_seekable && it.pending().is_none() {
            let mut mss = it.into_inner();
            mss.seek(SeekFrom::Start(0))?;

            it = AtomIterator::new(mss, total_len);

            while let Some(header) = it.next_header()? {
                if let AtomType::MovieFragment | AtomType::MediaData = header.atom_type() {
                    break;
                }
            }
        }

        // Fragments (moof + mdat pairs) are streamed. So if the pending atom is a moof, seek the
        // iterator to the start of the moof atom.
        if let Some(atom) = it.pending() {
            if atom.atom_type() == AtomType::MovieFragment {
                it.seek_atom_start()?;
            }
        }

        let mut moov = moov.expect("moov is checked for None above");
        crate::edits::apply(&mut moov);

        // The tables have the position of each sample, so the media data can be read without its atom.
        if is_seekable && it.pending().is_none() && !moov.is_fragmented() {
            it.finish();
        }

        let mut fragment_lens = HashMap::new();
        let mut origins = vec![0; moov.traks.len()];

        if let (true, true, Some(len)) = (moov.is_fragmented(), is_seekable, total_len) {
            // The first media data can belong to the movie atom's own samples.
            let is_in_atom = it.pending().is_some();
            if is_in_atom {
                it.seek_atom_start()?;
            }

            let mut mss = it.into_inner();
            let start = mss.pos();
            (mss, origins) = find_origins(mss, len, &moov)?;

            // A recorder can't know the length when it writes the moov atom.
            if needs_length(&moov) && sidx_end < len {
                (mss, fragment_lens) = find_fragment_lengths(mss, start, len, &moov, &origins)?;
            }

            mss.seek(SeekFrom::Start(start))?;
            it = AtomIterator::new(mss, total_len);
            if is_in_atom {
                it.next_header()?;
            }
        }

        if moov.is_fragmented() {
            if !sidx_timespans.is_empty() {
                info!("stream is segmented with a segment index.");
            }
            else {
                info!("stream is segmented without a segment index.");
            }
        }

        // FFmpeg-compatible container keys (libavformat mov.c): the
        // brand fields of the ftyp atom surface as metadata so consumers
        // can identify the file type family without re-parsing. Old QuickTime files don't have it.
        let brand_tags = ftyp.map_or_else(Vec::new, |ftyp| {
            let minor = u32::from_be_bytes(ftyp.minor);
            let fourcc = |brand: &symphonia_core::common::FourCc| {
                String::from_utf8_lossy(&brand.get()).into_owned()
            };
            let compatible: String = ftyp.compatible.iter().map(fourcc).collect();
            vec![
                Tag::new_from_parts("major_brand", fourcc(&ftyp.major), None),
                Tag::new_from_parts("minor_version", minor.to_string(), None),
                Tag::new_from_parts("compatible_brands", compatible, None),
            ]
        });
        let mut gapless = None;
        if let Some(mut rev) = moov.take_metadata() {
            gapless = itunes_gapless(&rev);
            for tag in brand_tags {
                rev.media.tags.push(tag);
            }
            metadata.push(rev);
        }
        else {
            let mut builder = MetadataBuilder::new(crate::atoms::ilst::ISOMP4_METADATA_INFO);
            for tag in brand_tags {
                builder.add_tag(tag);
            }
            metadata.push(builder.build());
        }

        // Create a track and track state for each Track (trak) atom.
        let mut tracks = Vec::with_capacity(moov.traks.len());
        let mut track_states = Vec::with_capacity(moov.traks.len());
        let movie = (moov.mvhd.timescale.get(), movie_lead(&moov));
        let mut placements: Vec<Placement> =
            moov.traks.iter().map(|trak| Placement::new(&moov, trak, movie.1)).collect();

        for (t, trak) in moov.traks.iter().enumerate() {
            // Determine the timespan of the track.
            let timespan = if moov.is_fragmented() {
                // If fragmented, prefer the duration from the last fragments, then the one from the
                // sidx, if it is provided. Otherwise, fallback to the mdhd.
                let mdhd = &trak.mdia.mdhd;

                match (fragment_lens.get(&trak.tkhd.id), sidx_timespans.get(&trak.tkhd.id)) {
                    (Some(len), _) => TimeSpan::new(mdhd.timescale, (*len).into()),
                    (None, Some(sidx)) => TimeSpan::new(sidx.timescale, sidx.duration),
                    (None, None) => TimeSpan::new(mdhd.timescale, mdhd.duration.into()),
                }
            }
            else {
                // If non-fragmented, use the total duration (media timescale) from the track's
                // stts atom, which is the duration of all samples that will be yielded.
                let duration = Duration::from(trak.mdia.minf.stbl.stts.total_duration);

                TimeSpan::new(trak.mdia.mdhd.timescale, duration)
            };

            // Without an edit list, iTunes says in a tag what its encoder added.
            let gapless = gapless.filter(|(start, len)| {
                trak.edts.is_none()
                    && moov.traks.len() == 1
                    && is_encoder_gap(&timespan, start.saturating_add(*len))
            });
            if let Some((start, _)) = gapless {
                placements[t].media_start = start as i64;
            }

            let (track_state, mut track) =
                TrackState::make(t, trak, &timespan, movie, placements[t]);

            if let Some((_, len)) = gapless {
                track.with_duration(Duration::from(len));
            }

            if let (Some(CodecParameters::Audio(_)), Some(len)) = (&track.codec_params, track.duration) {
                let Placement { delay, media_start, .. } = placements[t];
                let media_end = len.get().saturating_sub(delay).saturating_add_signed(media_start);
                placements[t].filled_sample = trak.mdia.minf.stbl.stts.shorter_end();
                placements[t].sound_end = is_encoder_gap(&timespan, media_end).then_some(len.get());
            }

            tracks.push(track);
            track_states.push(track_state);
        }

        // The number of tracks specified in the moov atom must match the number in the mvex atom.
        if let Some(mvex) = &moov.mvex {
            if mvex.trexs.len() != moov.traks.len() {
                return decode_error("isomp4: mvex and moov track number mismatch");
            }
        }

        let placements: Arc<[Placement]> = placements.into();

        // The moov atom will be shared among all segments and the demuxer using an Arc.
        let moov = Arc::new(moov);

        let segs: Vec<Box<dyn StreamSegment>> =
            vec![Box::new(MoovSegment::new(moov.clone(), placements.clone()))];

        // Populate media information.
        let mut media_info = MediaInfo::new();
        media_info.with_time_base(TimeBase::from_recip(moov.mvhd.timescale));
        media_info.with_duration(Duration::new(moov.mvhd.duration));

        let fragments = (is_seekable && moov.is_fragmented()).then(|| it.place());

        let mut reader = IsoMp4Reader {
            iter: it,
            media_info,
            tracks,
            metadata,
            chapters: None,
            track_states,
            segs,
            moov,
            total_len,
            last_cut_seg: None,
            placements,
            first_origins: origins.clone(),
            origins,
            fragments,
            is_after_gap: false,
            left_segs: None,
        };
        reader.chapters = reader.track_chapters().or_else(|| reader.listed_chapters(movie.1)).or(opts.external_data.chapters);

        Ok(reader)
    }

    /// Gets the chapters from the text track that another track names for them, as QuickTime has it, and marks
    /// that track.
    fn track_chapters(&mut self) -> Option<ChapterGroup> {
        // Each chapter is a read somewhere else in the file.
        const MAX_CHAPTERS: usize = 1000;

        let moov = self.moov.clone();
        let is_named = |id: u32| moov.traks.iter().filter_map(|trak| trak.tref.as_ref()).any(|tref| tref.chapters.contains(&id));
        let (num, _) = moov.traks.iter().enumerate().find(|(_, trak)| {
            matches!(trak.mdia.hdlr.handler_type, HandlerType::Text | HandlerType::Subtitle) && is_named(trak.tkhd.id)
        })?;
        self.tracks[num].flags |= TrackFlags::CHAPTERS;

        // The titles lie between the frames.
        let total_len = self.total_len?;
        let time_base = self.tracks[num].time_base?;
        let mut starts = Vec::new();
        let mut end = None;

        for sample in self.segs[0].track_sample_range(num).take(MAX_CHAPTERS) {
            let Ok(Some(timing)) = self.segs[0].sample_timing(num, sample)
            else {
                break;
            };
            let time = |ts: u64| time_base.calc_time(ts.try_into().ok()?);
            let start = time(timing.ts)?;
            end = time(timing.ts.saturating_add(timing.dur.into()));

            // A damaged table can state any size. A file that was cut short, or is still being written, can lack titles.
            let place = self.segs[0].sample_data(num, sample, true).ok().map(|data| {
                let pos = data.base_pos.saturating_add(data.offset.unwrap_or(0));
                (pos, u64::from(data.size).min(MAX_TEXT_LEN).min(total_len.saturating_sub(pos)))
            });
            let title = place
                .and_then(|(pos, len)| self.iter.read_raw_boxed_slice_exact(pos, len as usize).ok())
                .and_then(|sample| sample_text(&sample));
            starts.push((start, title.unwrap_or_default()));
        }

        chapters(starts, end)
    }

    /// Gets the chapters from the list that Nero added to the format. `lead` is how long nothing is presented at the
    /// start of the movie, which is left out.
    fn listed_chapters(&self, lead: u64) -> Option<ChapterGroup> {
        let list = self.moov.udta.as_ref()?.chpl.as_ref()?;
        let time_base = self.media_info.time_base?;
        let lead = u128::from(lead) * 1_000_000_000 / u128::from(self.moov.mvhd.timescale.get());
        let starts = list.chapters.iter().filter_map(|(start, title)| {
            let start = (u128::from(*start) * 100).saturating_sub(lead);
            Some((Time::try_from_nanos_u128(start)?, title.clone()))
        });

        chapters(starts.collect(), time_base.calc_time(self.moov.mvhd.duration.try_into().ok()?))
    }

    /// Idempotently gets information regarding the next sample of the media stream. This function
    /// selects the next sample with the lowest timestamp of all tracks.
    fn next_sample_info(&self) -> Result<Option<NextSampleInfo>> {
        let mut earliest = None;

        // TODO: Consider returning samples based on lowest byte position in the track instead of
        // timestamp. This may be important if video tracks are ever decoded (i.e., DTS vs. PTS).

        // The titles of the chapters have been read.
        let is_played = |track: &Track| !track.flags.contains(TrackFlags::CHAPTERS);

        for (state, track) in self.track_states.iter().zip(&self.tracks).filter(|(_, track)| is_played(track)) {
            // Get the timebase of the track used to calculate the presentation time.
            let tb = track.time_base.expect("track always created with a timebase");

            // Get the next timestamp for the next sample of the current track. The next sample may
            // be in a future segment.
            for (seg_idx_delta, seg) in self.segs[state.cur_seg..].iter().enumerate() {
                // Try to get the timestamp for the next sample of the track from the segment.
                if let Some(timing) = seg.sample_timing(state.track_num, state.next_sample)? {
                    // Calculate the presentation time using the timestamp.
                    let Some(ts) = timing.ts.try_into().ok()
                    else {
                        return Ok(None);
                    };

                    let Some(dts) = timing.dts.try_into().ok() else {
                        return Ok(None);
                    };

                    let Some(sample_time) = tb.calc_time(ts)
                    else {
                        return Ok(None);
                    };

                    // Compare the presentation time of the sample from this track to other tracks,
                    // and select the track with the earliest presentation time.
                    match earliest {
                        Some(NextSampleInfo { time, .. }) if time <= sample_time => {
                            // Earliest is less than or equal to the track's next sample
                            // presentation time. No need to update earliest.
                        }
                        _ => {
                            // Earliest was either None, or greater than the track's next sample
                            // presentation time. Update earliest.
                            earliest = Some(NextSampleInfo {
                                track_num: state.track_num,
                                track_id: state.track_id,
                                ts,
                                dts,
                                time: sample_time,
                                dur: Duration::from(timing.dur),
                                is_hidden: timing.is_hidden,
                                seg_idx: seg_idx_delta + state.cur_seg,
                            });
                        }
                    }

                    // Either the next sample of the track had the earliest presentation time seen
                    // thus far, or it was greater than those from other tracks, but there is no
                    // reason to check samples in future segments.
                    break;
                }
            }
        }

        Ok(earliest)
    }

    fn consume_next_sample(&mut self, info: &NextSampleInfo) -> Result<Option<SampleDataInfo>> {
        // Get the track state.
        let track = &mut self.track_states[info.track_num];

        // Get the segment associated with the sample.
        let seg = &self.segs[info.seg_idx];

        // Get the sample data descriptor.
        let sample_data_desc = match seg.sample_data(track.track_num, track.next_sample, false) {
            Ok(desc) => desc,
            Err(err) => {
                // Go on with the track's next sample.
                track.next_sample = track.next_sample.saturating_add(1);
                return Err(err);
            }
        };

        // The sample base position in the sample data descriptor remains constant if the sample
        // followed immediately after the previous sample. In this case, the track state's
        // next_sample_pos is the position of the current sample. If the base position is another,
        // then the base position is the position of current the sample. So a damaged sample size
        // only matters up to the next chunk.
        let pos = if track.base_pos != Some(sample_data_desc.base_pos) {
            sample_data_desc.base_pos
        }
        else {
            track.next_sample_pos
        };
        track.base_pos = Some(sample_data_desc.base_pos);

        // Advance the track's current segment to the next sample's segment.
        track.cur_seg = info.seg_idx;

        // Advance the track's next sample number and position.
        track.next_sample = track
            .next_sample
            .checked_add(1)
            .ok_or(Error::DecodeError("isomp4: sample number overflow"))?;
        track.next_sample_pos = pos.saturating_add(u64::from(sample_data_desc.size));

        Ok(Some(SampleDataInfo { pos, len: sample_data_desc.size }))
    }

    /// What has to be in front of the sample that was just consumed, because it belongs to another sample entry than the
    /// one before it.
    fn take_settings(&mut self, info: &NextSampleInfo) -> Result<Option<Box<[u8]>>> {
        let track = &mut self.track_states[info.track_num];
        let index = self.segs[info.seg_idx]
            .sample_desc_index(info.track_num, track.next_sample.saturating_sub(1));

        let stbl = &self.moov.traks[info.track_num].mdia.minf.stbl;
        match stbl.stsd.settings(index) {
            Settings::Same => Ok(None),
            Settings::InFront(bytes) => {
                let is_new = track.sample_desc_index.replace(index) != Some(index);
                Ok(is_new.then(|| bytes.clone()))
            }
            Settings::Other => decode_error("isomp4: the sample needs another decoder"),
        }
    }

    /// The mark that has to be in front of the sample that was just consumed, because it follows a cut.
    fn sequence_end(&self, info: &NextSampleInfo) -> Option<Box<[u8]>> {
        let stbl = &self.moov.traks[info.track_num].mdia.minf.stbl;
        let sample_num = self.track_states[info.track_num].next_sample.checked_sub(1)?;
        stbl.after_cuts.binary_search(&sample_num).ok()?;
        stbl.stsd.sequence_end()
    }

    /// Returns `true` if the sample is not in the file, and neither is the last one of its track in
    /// that segment.
    fn is_cut_off(&mut self, next: &NextSampleInfo, sample: &SampleDataInfo) -> bool {
        let is_past_end = |pos: u64, len: Option<u64>| len.is_some_and(|len| pos > len);
        let sample_end = sample.pos.saturating_add(u64::from(sample.len));

        if is_past_end(sample_end, self.total_len) {
            self.total_len = self.iter.stream_len();
        }

        is_past_end(sample_end, self.total_len) && {
            let seg = &self.segs[next.seg_idx];
            let last = seg.track_sample_range(next.track_num).end.saturating_sub(1);

            seg.sample_data(next.track_num, last, true).is_ok_and(|last| {
                let pos = last.base_pos.saturating_add(last.offset.unwrap_or(0));
                is_past_end(pos.saturating_add(u64::from(last.size)), self.total_len)
            })
        }
    }

    fn try_read_more_segments(&mut self) -> Result<bool> {
        // If all tracks ended in the last segment, then do not try to read anymore segments.
        //
        // Note, there will always be one segment because the moov atom was converted into a segment
        // when the reader was instantiated.
        let last_seg = self.segs.last().expect("always at least one segment from moov atom");
        if last_seg.all_tracks_ended() {
            self.iter.finish();
            return Ok(false);
        }

        // The inner reader of the atom iterator has been used/seeked around to read packets, so
        // resync the reader and iterator by seeking to the end of the current pending atom. Under
        // regular circumstances, no actual expensive seek operation is performed since the reader
        // should be at the end of the last iterated atom if we are trying to read another.
        match self.iter.seek_atom_end() {
            Ok(_) | Err(AtomError::NoPendingAtom) => (),
            // An atom of unknown size goes on to the end of the stream.
            Err(AtomError::UnknownAtomSize) => {
                self.iter.finish();
                return Ok(false);
            }
            Err(_) => return decode_error("sync lost"),
        };

        if self.total_len.is_some() {
            self.iter.update_len();
        }

        let num_segs = self.segs.len();

        // Continue iterating over atoms until a segment (a moof + mdat atom pair) is found. All
        // other atoms will be ignored.
        loop {
            let header = match self.iter.next_header() {
                Ok(Some(header)) => header,
                Ok(None) => break,
                // If fragmented, an EOF is the only way to truly detect the end of stream.
                Err(AtomError::Other(Error::IoError(err)))
                    if self.moov.is_fragmented()
                        && err.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    break;
                }
                // Passthrough other errors.
                Err(err) => return Err(err.into()),
            };

            match header.atom_type() {
                AtomType::MediaData => {
                    return Ok(true);
                }
                AtomType::MovieFragment => {
                    let moof = self.iter.read_atom::<MoofAtom>()?;

                    // A moof segment can only be created if the media is fragmented.
                    if self.moov.is_fragmented() {
                        // Get the last segment.
                        let last_seg =
                            self.segs.last().expect("always at least one segment from moov atom");

                        // Create a new segment for the moof atom.
                        let seg = MoofSegment::new(
                            moof,
                            self.moov.clone(),
                            last_seg.as_ref(),
                            self.is_after_gap && self.segs.len() == 1,
                            self.placements.clone(),
                            &mut self.origins,
                        )?;

                        // Segments should have a monotonic sequence number.
                        if seg.sequence_num() <= last_seg.sequence_num() {
                            warn!("moof fragment has a non-monotonic sequence number.");
                        }

                        // Push the segment.
                        self.segs.push(Box::new(seg));
                    }
                    else {
                        return decode_error("isomp4: moof atom present without mvex atom");
                    }
                }
                _ => {
                    trace!("skipping atom: {:?}.", header.atom_type());
                }
            }
        }

        // If no atoms were returned above, then the end-of-stream has been reached. The track may
        // still be seeked back, and its samples read again. The last fragment can come without the start of its media
        // data, if that is damaged.
        self.iter.finish();
        Ok(self.segs.len() > num_segs)
    }

    fn seek_tracks(&mut self, to: SeekTo) -> Result<SeekedTo> {
        if self.tracks.is_empty() {
            return seek_error(SeekErrorKind::Unseekable);
        }

        match to {
            SeekTo::Timestamp { ts, track_id } => {
                // The seek timestamp is in timebase units specific to the selected track. Get the
                // selected track and use the timebase to convert the timestamp into time units so
                // that the other tracks can be seeked.
                if let Some((track_num, track)) =
                    self.tracks.iter().enumerate().find(|(_, track)| track.id == track_id)
                {
                    // Convert to time units.
                    let tb = match track.time_base {
                        Some(tb) => tb,
                        None => return seek_error(SeekErrorKind::Unseekable),
                    };
                    let time =
                        tb.calc_time(ts).ok_or(Error::SeekError(SeekErrorKind::Unseekable))?;

                    self.approach(time)?;

                    // Seek all tracks excluding the primary track to the desired time.
                    for t in 0..self.track_states.len() {
                        if t != track_num {
                            self.seek_track_by_time(t, time)?;
                        }
                    }

                    // Seek the primary track and return the result.
                    self.seek_track_by_ts(track_num, ts)
                }
                else {
                    seek_error(SeekErrorKind::InvalidTrack)
                }
            }
            SeekTo::Time { time, track_id } => {
                // If provided, find the track number of the track with the desired track_id, or
                // default to the first track.
                let track_num = match track_id {
                    Some(id) => self
                        .tracks
                        .iter()
                        .position(|track| track.id == id)
                        .ok_or(Error::SeekError(SeekErrorKind::InvalidTrack))?,
                    None => 0,
                };

                self.approach(time)?;

                // Seek all tracks excluding the selected track and discard the result.
                for t in 0..self.track_states.len() {
                    if t != track_num {
                        self.seek_track_by_time(t, time)?;
                    }
                }

                // Seek the primary track and return the result.
                self.seek_track_by_time(track_num, time)
            }
        }
    }

    /// Reads the fragments around `time`, if they are far from those that are known. Without this, a seek reads all
    /// those before it, which are thousands of places in a long recording. Nothing is passed over if the fragments don't
    /// say when they start.
    fn approach(&mut self, time: Time) -> Result<()> {
        let (Some(fragments), Some(len)) = (self.fragments, self.iter.stream_len())
        else {
            return Ok(());
        };
        let seconds = time.as_secs_f64();

        if self.is_after_gap && !self.is_covered(seconds) {
            self.go_elsewhere(fragments, false)?;
        }
        if self.is_passed(seconds) {
            return Ok(());
        }

        let known = self.segs.last().filter(|_| self.segs.len() > 1);
        let mut from = known.map_or(fragments.pos(), |seg| seg.start_pos());
        let mut end = len;
        let mut before = seconds;
        let mut is_covered = true;

        for lead in LEADS_SECS {
            let place = self.iter.place();
            let Some((pos, start)) = self.find_fragment(before - lead, from, end, len)
            else {
                self.iter.go_back(place)?;
                break;
            };

            self.go_elsewhere(Place::at(pos), true)?;

            while !self.is_passed(seconds) && self.try_read_more_segments()? {}

            is_covered = self.is_covered(seconds);
            if is_covered {
                break;
            }

            // The last keyframe is before that place.
            (from, end, before) = (fragments.pos(), pos, start);
            self.origins.clone_from(&self.first_origins);
        }

        if !is_covered {
            self.go_elsewhere(fragments, false)?;
        }

        Ok(())
    }

    /// The tracks to play, with a time in the time scale of each.
    fn played_at(&self, seconds: f64) -> impl Iterator<Item = (usize, bool, u64)> + '_ {
        self.tracks.iter().enumerate().filter_map(move |(track_num, track)| {
            let is_sound = match track.codec_params {
                Some(CodecParameters::Audio(_)) => true,
                Some(CodecParameters::Video(_)) => false,
                _ => return None,
            };
            let timescale = self.moov.traks[track_num].mdia.mdhd.timescale.get();
            Some((track_num, is_sound, (seconds.max(0.0) * f64::from(timescale)) as u64))
        })
    }

    /// Returns `true` if all tracks that are played go on after a time in the known segments, apart from those that
    /// have nothing there.
    fn is_passed(&self, seconds: f64) -> bool {
        let last = self.segs.last().expect("always at least one segment from moov atom");
        self.played_at(seconds).all(|(track_num, _, ts)| last.track_ts_range(track_num).end > ts)
            || self.is_far_past(seconds)
    }

    /// Returns `true` if a track that is played goes on for so long after a time in the known segments that the other
    /// tracks have nothing there.
    fn is_far_past(&self, seconds: f64) -> bool {
        let last = self.segs.last().expect("always at least one segment from moov atom");
        self.played_at(seconds + MAX_LEAD_SECS).any(|(track_num, _, ts)| last.track_ts_range(track_num).end > ts)
    }

    /// Returns `true` if all tracks can be decoded from a time on with the known segments.
    fn is_covered(&self, seconds: f64) -> bool {
        self.played_at(seconds).all(|(track_num, is_sound, ts)| {
            let mut last_sample = None;

            if self.is_far_past(seconds)
                && self.segs[1..].iter().all(|seg| seg.track_sample_range(track_num).is_empty())
            {
                return true;
            }

            for seg in self.segs[1..].iter().rev() {
                let samples = seg.track_sample_range(track_num);

                if samples.is_empty() || seg.track_ts_range(track_num).start > ts {
                    continue;
                }
                if is_sound {
                    return true;
                }

                let sample = match last_sample {
                    Some(sample) => sample,
                    None => match seg.ts_sample(track_num, ts) {
                        Ok(sample) => sample.unwrap_or(samples.end - 1),
                        Err(_) => return false,
                    },
                };
                if matches!(seg.sync_sample(track_num, sample, ts), Ok(Some(_))) {
                    return true;
                }
                last_sample = Some(samples.start.saturating_sub(1));
            }

            false
        })
    }

    /// Forgets the known fragments, and goes on at another place.
    fn go_elsewhere(&mut self, place: Place, is_after_gap: bool) -> Result<()> {
        let moov_seg = Box::new(MoovSegment::new(self.moov.clone(), self.placements.clone()));
        let segs = std::mem::replace(&mut self.segs, vec![moov_seg]);
        self.left_segs.get_or_insert((segs, self.is_after_gap));
        self.is_after_gap = is_after_gap;
        self.last_cut_seg = None;
        if !is_after_gap {
            self.origins.clone_from(&self.first_origins);
        }

        for state in self.track_states.iter_mut() {
            state.cur_seg = 0;
            state.next_sample = self.segs[0].track_sample_range(state.track_num).end;
            state.next_sample_pos = 0;
            state.base_pos = None;
        }

        Ok(self.iter.go_back(place)?)
    }

    /// Looks by halves for a fragment that starts not long before a time, between two places, and gets where and when it
    /// starts. Returns `None` if it is near enough to `from` to read on from there, or if the fragments don't have times
    /// in order.
    fn find_fragment(&mut self, seconds: f64, mut from: u64, mut end: u64, len: u64) -> Option<(u64, f64)> {
        let (mut from_seconds, mut near) = (0.0, None);

        while end.saturating_sub(from) > MAX_WALK_LEN {
            let middle = from + (end - from) / 2;
            let probe_end = end.min(middle + MAX_PROBE_LEN);

            let Some((pos, moof)) = self.next_fragment(middle, probe_end, len)
            else {
                end = middle;
                continue;
            };
            let start = start_time(&moof, &self.moov, &self.origins)?;

            if start < from_seconds {
                return None;
            }
            if start > seconds {
                end = middle;
            }
            else {
                (from, from_seconds, near) = (pos, start, Some((pos, start)));
            }
        }

        near
    }

    /// Finds the first whole fragment that starts from `pos` on and before `end`.
    fn next_fragment(&mut self, mut pos: u64, end: u64, len: u64) -> Option<(u64, MoofAtom)> {
        // The four bytes can be in a frame too, so the header that comes first must follow.
        const START_LEN: usize = 16;
        let is_start = |bytes: &[u8]| &bytes[4..8] == b"moof" && &bytes[12..16] == b"mfhd";

        // Something else that looks like one is rare.
        for _ in 0..4 {
            let found = self.iter.scan(pos, end, START_LEN, is_start).ok()??;
            self.iter.go_back(Place::at(found)).ok()?;

            let is_whole = self
                .iter
                .next_header()
                .is_ok_and(|header| header.and_then(|header| header.end()).is_some_and(|end| end <= len));
            if is_whole && let Ok(moof) = self.iter.read_atom::<MoofAtom>() {
                return Some((found, moof));
            }
            pos = found + 1;
        }

        None
    }

    fn seek_track_by_time(&mut self, track_num: usize, time: Time) -> Result<SeekedTo> {
        // Convert time to timestamp for the track.
        if let Some(track) = self.tracks.get(track_num) {
            let tb = track.time_base.expect("track always created with a timebase");
            let ts = tb.calc_timestamp(time).ok_or(Error::SeekError(SeekErrorKind::OutOfRange))?;
            self.seek_track_by_ts(track_num, ts)
        }
        else {
            seek_error(SeekErrorKind::Unseekable)
        }
    }

    fn seek_track_by_ts(&mut self, track_num: usize, ts: Timestamp) -> Result<SeekedTo> {
        debug!("seeking track_num={track_num} to frame_ts={ts}");

        struct SeekLocation {
            seg_idx: usize,
            sample_num: u32,
        }

        // Can only seek to 0 or positive timestamps.
        if ts.is_negative() {
            return seek_error(SeekErrorKind::OutOfRange);
        }

        let time_base = self.tracks[track_num].time_base;
        let seconds = time_base.and_then(|time_base| time_base.calc_time(ts)).map(|time| time.as_secs_f64());
        let mut seg_skip = 0;

        let mut seek_loc = 'locate: loop {
            // Iterate over all segments and attempt to find the segment and sample number that
            // contains the desired timestamp. Skip segments already examined.
            for (seg_idx, seg) in self.segs.iter().enumerate().skip(seg_skip) {
                if let Some(sample_num) = seg.ts_sample(track_num, ts.get() as u64)? {
                    break 'locate SeekLocation { seg_idx, sample_num };
                }

                // Mark the segment as examined.
                seg_skip = seg_idx + 1;
            }

            // Otherwise, try to read more segments from the stream. A track that ends before the
            // timestamp is left at its last sample, so that the other tracks can still be seeked.
            if seconds.is_some_and(|seconds| self.is_far_past(seconds)) || !self.try_read_more_segments()? {
                let last = self.segs.iter().enumerate().rev().find_map(|(seg_idx, seg)| {
                    let range = seg.track_sample_range(track_num);
                    (!range.is_empty()).then(|| SeekLocation { seg_idx, sample_num: range.end - 1 })
                });

                match last {
                    Some(last) => break 'locate last,
                    None => {
                        // A track without samples has no place to go to.
                        let track_id = self.track_states[track_num].track_id;
                        return Ok(SeekedTo { track_id, required_ts: ts, actual_ts: ts });
                    }
                }
            }
        };

        // Sound that doesn't start at its first sample needs the sample before to decode one whole.
        let is_sound = matches!(self.tracks[track_num].codec_params, Some(CodecParameters::Audio(_)));
        let first = self.segs[seek_loc.seg_idx].track_sample_range(track_num).start;
        if is_sound && self.placements[track_num].media_start > 0 && seek_loc.sample_num > first {
            seek_loc.sample_num -= 1;
        }

        // Decoding can only start from a sync sample, which may be in an earlier segment. If none is
        // presented by the timestamp, which is before the first picture, take any before the sample.
        // If there is none either, start from the sample itself.
        'sync: for presented_by in [ts.get() as u64, u64::MAX] {
            let mut last_sample = seek_loc.sample_num;

            for (seg_idx, seg) in self.segs[..=seek_loc.seg_idx].iter().enumerate().rev() {
                if let Some(sample_num) = seg.sync_sample(track_num, last_sample, presented_by)? {
                    seek_loc = SeekLocation { seg_idx, sample_num };
                    break 'sync;
                }

                last_sample = seg.track_sample_range(track_num).start.saturating_sub(1);
            }
        }

        let seg = &self.segs[seek_loc.seg_idx];

        // Get the sample timing.
        let timing = match seg.sample_timing(track_num, seek_loc.sample_num)? {
            Some(t) => t,
            None => return seek_error(SeekErrorKind::OutOfRange),
        };

        // Try to convert the sample timing to a timestamp.
        let actual_ts = match Timestamp::try_from(timing.ts) {
            Ok(ts) => ts,
            _ => return seek_error(SeekErrorKind::OutOfRange),
        };

        // Get the sample information.
        let data_desc = seg.sample_data(track_num, seek_loc.sample_num, true)?;

        let sample_pos = match data_desc.offset.and_then(|o| data_desc.base_pos.checked_add(o)) {
            Some(pos) => pos,
            None => return seek_error(SeekErrorKind::OutOfRange),
        };

        // Update the track's next sample information to point to the seeked sample.
        let track = &mut self.track_states[track_num];

        track.cur_seg = seek_loc.seg_idx;
        track.next_sample = seek_loc.sample_num;
        track.sample_desc_index = None;
        track.next_sample_pos = sample_pos;
        track.base_pos = Some(data_desc.base_pos);

        debug!(
            "seeked track_num={} (track_id={}) to packet_ts={} (delta={})",
            track_num,
            track.track_id,
            actual_ts,
            actual_ts.saturating_delta(ts),
        );

        Ok(SeekedTo { track_id: track.track_id, required_ts: ts, actual_ts })
    }
}

impl Scoreable for IsoMp4Reader<'_> {
    fn score(_src: ScopedStream<&mut MediaSourceStream<'_>>) -> Result<Score> {
        Ok(Score::Supported(255))
    }
}

impl ProbeableFormat<'_> for IsoMp4Reader<'_> {
    fn try_probe_new(
        mss: MediaSourceStream<'_>,
        opts: FormatOptions,
    ) -> Result<Box<dyn FormatReader + '_>> {
        Ok(Box::new(IsoMp4Reader::try_new(mss, opts)?))
    }

    fn probe_data() -> &'static [ProbeFormatData] {
        &[support_format!(
            ISOMP4_FORMAT_INFO,
            &["mp4", "m4a", "m4p", "m4b", "m4r", "m4v", "mov"],
            &["video/mp4", "audio/m4a"],
            &[b"ftyp"] // Top-level atoms
        )]
    }
}

impl FormatReader for IsoMp4Reader<'_> {
    fn format_info(&self) -> &FormatInfo {
        &ISOMP4_FORMAT_INFO
    }

    fn media_info(&self) -> &MediaInfo {
        &self.media_info
    }

    fn chapters(&self) -> Option<&ChapterGroup> {
        self.chapters.as_ref()
    }

    fn next_packet(&mut self) -> Result<Option<Packet>> {
        let (next_sample_info, sample_info) = loop {
            // Get the index of the track with the next-nearest (minimum) timestamp. Using the
            // current set of segments, try to get the next sample info.
            let Some(next) = self.next_sample_info()?
            else {
                // No more segments. If the stream is unseekable, it may be the case that there are
                // more segments coming. If the stream is seekable it might be fragmented and no
                // segments are found in the moov atom. Iterate atoms until a new segment is found
                // or the end-of-stream is reached
                if !self.try_read_more_segments()? {
                    return Ok(None);
                }
                continue;
            };

            // Get the position and length information of the next sample.
            let sample = match self.consume_next_sample(&next)? {
                Some(s) => s,
                None => return decode_error("isomp4: failed to get next sample data"),
            };

            if !self.is_cut_off(&next, &sample) {
                break (next, sample);
            }

            // Leave out the rest of the segment. More may follow, if it is only its position that is
            // damaged.
            let track = &mut self.track_states[next.track_num];
            track.next_sample = self.segs[next.seg_idx].track_sample_range(next.track_num).end;
            track.base_pos = None;

            // One error is enough for all tracks.
            if self.last_cut_seg.replace(next.seg_idx) != Some(next.seg_idx) {
                let atom_end = self.iter.pending().and_then(|atom| atom.end());

                return if self.moov.is_fragmented()
                    && atom_end.is_some_and(|end| Some(end) < self.total_len)
                {
                    decode_error("isomp4: fragment is not in the file")
                }
                else {
                    decode_error("isomp4: partial file, the rest is missing")
                };
            }
        };

        let settings = self.take_settings(&next_sample_info)?;
        let mut data =
            self.iter.read_raw_boxed_slice_exact(sample_info.pos, sample_info.len as usize)?;
        if let Some(settings) = settings {
            data = [settings, data].concat().into();
        }
        if let Some(end) = self.sequence_end(&next_sample_info) {
            data = [end, data].concat().into();
        }

        let mut packet = Packet::new(
            next_sample_info.track_id,
            next_sample_info.ts,
            next_sample_info.dur,
            data,
        );
        packet.dts = next_sample_info.dts;

        // What the encoder added isn't part of the sound.
        let num = next_sample_info.track_num;
        if next_sample_info.is_hidden && matches!(self.tracks[num].codec_params, Some(CodecParameters::Video(_))) {
            packet.trim_start = packet.dur.max(Duration::from(1u8));
            packet.dur = Duration::ZERO;
        }
        if matches!(self.tracks[num].codec_params, Some(CodecParameters::Audio(_))) {
            let Placement { delay, media_start, sound_end, filled_sample } = self.placements[num];
            let early = if delay == 0 { media_start.saturating_sub(packet.dts.get()).max(0) } else { 0 };
            packet.trim_start = Duration::from(early as u64).min(packet.dur);
            packet.dur = packet.dur.saturating_sub(packet.trim_start);

            let end = (packet.pts.get().max(0) as u64).saturating_add(packet.dur.get());
            packet.trim_end = Duration::from(sound_end.map_or(0, |last| end.saturating_sub(last))).min(packet.dur);
            packet.dur = packet.dur.saturating_sub(packet.trim_end);

            if let Some((last, missing)) = filled_sample
                && self.track_states[num].next_sample == last + 1
            {
                packet.trim_end = packet.trim_end.saturating_add(Duration::from(missing));
            }
        }
        Ok(Some(packet))
    }

    fn metadata(&mut self) -> Metadata<'_> {
        self.metadata.metadata()
    }

    fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    fn seek(&mut self, _mode: SeekMode, to: SeekTo) -> Result<SeekedTo> {
        // Each track is seeked by itself, and may read more segments. If one fails, put everything
        // back, so that reading goes on where it was and meets a damaged segment in its own time.
        let track_states = self.track_states.clone();
        let num_segs = self.segs.len();
        let origins = self.origins.clone();
        let place = self.iter.place();
        self.left_segs = None;

        let result = self.seek_tracks(to);
        let left = self.left_segs.take();

        if result.is_err() {
            self.track_states = track_states;
            if let Some((segs, is_after_gap)) = left {
                self.segs = segs;
                self.is_after_gap = is_after_gap;
            }
            self.segs.truncate(num_segs);
            self.origins = origins;

            if self.iter.go_back(place).is_err() {
                warn!("could not go back after a failed seek");
            }
        }

        result
    }

    fn into_inner<'s>(self: Box<Self>) -> MediaSourceStream<'s>
    where
        Self: 's,
    {
        self.iter.into_inner()
    }
}

impl ReadAtom for MediaSourceStream<'_> {}

/// Returns `true` if the file is fragmented and its movie atom doesn't say how long it is: it has no
/// length, or that of its own samples.
fn needs_length(moov: &MoovAtom) -> bool {
    moov.is_fragmented()
        && moov
            .traks
            .iter()
            .all(|trak| trak.mdia.mdhd.duration <= trak.mdia.minf.stbl.stts.total_duration)
}

/// How much of the end of the file is searched for the last fragments: more each time, but never
/// so much that a large file takes longer to open.
const TAIL_LENS: [u64; 4] = [1 << 18, 1 << 20, 1 << 22, 1 << 24];

/// How far fragments are read one after another to a time. Something farther away is looked for by halves first.
const MAX_WALK_LEN: u64 = 1 << 23;

/// How far the next fragment is looked for from the middle of what is left. Few fragments are longer.
const MAX_PROBE_LEN: u64 = 1 << 24;

/// How long before a time the reader starts, to have the last keyframe and the start of all tracks: more each time.
const LEADS_SECS: [f64; 3] = [10.0, 60.0, 600.0];

/// How many fragments at the end of the file are read.
const MAX_LAST_FRAGMENTS: usize = 16;

/// How many fragments at the start of the file are read to find one of each track.
const MAX_FIRST_FRAGMENTS: usize = 16;

/// Finds the time that the fragments state for the start of the stream, for each track in its own
/// time scale. A part of a longer recording starts at the time that it had there. The first
/// fragment is searched from the stream's position on.
fn find_origins<'s>(
    mut mss: MediaSourceStream<'s>,
    len: u64,
    moov: &MoovAtom,
) -> Result<(MediaSourceStream<'s>, Vec<i64>)> {
    let mut origins = vec![0; moov.traks.len()];

    // If the movie atom has samples, the fragments go on after them.
    if moov.traks.iter().any(|trak| trak.mdia.minf.stbl.stts.total_duration > 0) {
        return Ok((mss, origins));
    }

    let mut times: HashMap<u32, u64> = HashMap::new();
    let mut num_fragments = 0;
    let mut it = AtomIterator::new(mss, Some(len));

    while times.len() < moov.traks.len() && num_fragments < MAX_FIRST_FRAGMENTS {
        // Reading reports what is wrong with a fragment.
        let Ok(Some(header)) = it.next_header() else { break };

        if header.atom_type() == AtomType::MovieFragment {
            let Ok(moof) = it.read_atom::<MoofAtom>() else { break };
            num_fragments += 1;

            for traf in moof.trafs {
                let time = traf.tfdt.map_or(0, |tfdt| tfdt.base_media_decode_time);
                times.entry(traf.tfhd.track_id).or_insert(time);
            }

            // Nothing is earlier, so the other tracks don't matter.
            if times.values().any(|time| *time == 0) {
                break;
            }
        }
    }

    mss = it.into_inner();

    // The earliest track starts at 0, and the others keep their distance to it.
    let scaled = |trak: &TrakAtom| {
        let time = u128::from(*times.get(&trak.tkhd.id)?);
        Some((time, u128::from(trak.mdia.mdhd.timescale.get())))
    };
    let first = moov.traks.iter().filter_map(scaled).min_by(|a, b| (a.0 * b.1).cmp(&(b.0 * a.1)));

    if let Some((time, timescale)) = first {
        for (origin, trak) in origins.iter_mut().zip(&moov.traks) {
            let time = time * u128::from(trak.mdia.mdhd.timescale.get()) / timescale;
            *origin = i64::try_from(time).unwrap_or(0);
        }
    }

    Ok((mss, origins))
}

/// Finds the length of each track, in its own time scale, from the times that the last fragments
/// state. The first one is after `start`.
fn find_fragment_lengths<'s>(
    mut mss: MediaSourceStream<'s>,
    start: u64,
    len: u64,
    moov: &MoovAtom,
    origins: &[i64],
) -> Result<(MediaSourceStream<'s>, HashMap<u32, u64>)> {
    // The movie extends atom can state the length of the longest track.
    let stated = moov.mvex.as_ref().and_then(|mvex| mvex.mehd.as_ref()).map_or(0, |mehd| mehd.fragment_duration);

    if stated > 0 {
        let scale = |trak: &TrakAtom| {
            let len = u128::from(stated) * u128::from(trak.mdia.mdhd.timescale.get());
            (trak.tkhd.id, u64::try_from(len / u128::from(moov.mvhd.timescale.get())).unwrap_or(u64::MAX))
        };
        return Ok((mss, moov.traks.iter().map(scale).collect()));
    }

    let mut lens = HashMap::new();
    let mut searched_from = len;

    for tail_len in TAIL_LENS {
        let from = len.saturating_sub(tail_len).max(start);

        // The part that wasn't searched yet, and enough after it to see an atom's start whole.
        let end = searched_from.saturating_add(16).min(len);
        mss.seek(SeekFrom::Start(from))?;
        let tail = mss.read_boxed_slice_exact((end - from) as usize)?;

        // The four bytes can be in a frame too, so the header that comes first must follow.
        let found = tail.windows(16).enumerate().rev().filter(|(_, bytes)| {
            &bytes[4..8] == b"moof" && &bytes[12..16] == b"mfhd"
        });

        for (offset, _) in found.take(MAX_LAST_FRAGMENTS) {
            let moof;
            (mss, moof) = read_fragment(mss, from + offset as u64, len)?;

            for (id, time) in moof.iter().flat_map(|moof| fragment_ends(moof, moov)) {
                let track_num = moov.traks.iter().position(|trak| trak.tkhd.id == id);
                let origin = track_num.map_or(0, |track_num| origins[track_num]);
                let track_len = lens.entry(id).or_insert(0);
                *track_len = time.saturating_sub_signed(origin).max(*track_len);
            }

            if lens.len() == moov.traks.len() {
                return Ok((mss, lens));
            }
        }

        if from == start || !lens.is_empty() {
            break;
        }
        searched_from = from;
    }

    Ok((mss, lens))
}

/// Reads the fragment at `pos`, if there is one that is whole.
fn read_fragment(
    mut mss: MediaSourceStream<'_>,
    pos: u64,
    len: u64,
) -> Result<(MediaSourceStream<'_>, Option<MoofAtom>)> {
    mss.seek(SeekFrom::Start(pos))?;

    let mut it = AtomIterator::new(mss, Some(len));
    let is_moof = it
        .next_header()
        .is_ok_and(|header| header.is_some_and(|header| header.atom_type() == AtomType::MovieFragment));
    let moof = if is_moof { it.read_atom::<MoofAtom>().ok() } else { None };

    Ok((it.into_inner(), moof))
}

/// Gets the time at which each track of a fragment ends, for those that state when they start.
fn fragment_ends<'a>(
    moof: &'a MoofAtom,
    moov: &'a MoovAtom,
) -> impl Iterator<Item = (u32, u64)> + 'a {
    moof.trafs.iter().filter_map(|traf| {
        let id = traf.tfhd.track_id;
        let trex = moov.mvex.as_ref()?.trexs.iter().find(|trex| trex.track_id == id)?;
        let default_dur = traf.tfhd.default_sample_duration.unwrap_or(trex.default_sample_duration);

        traf.truns
            .iter()
            .try_fold(traf.tfdt.as_ref()?.base_media_decode_time, |time, trun| {
                time.checked_add(trun.total_duration(default_dur))
            })
            .map(|time| (id, time))
    })
}

impl From<AtomError> for Error {
    fn from(value: AtomError) -> Self {
        // Map all atom iteration errors to decode errors.
        let msg = match value {
            AtomError::InvalidAtomSize => "isomp4: invalid atom size",
            AtomError::InvalidUtf8 => "isomp4: invalid utf-8 string",
            AtomError::MaximumDepthReached => "isomp4: maximum recursion depth reached",
            AtomError::NoParentAtom => "isomp4: no parent atom",
            AtomError::NoPendingAtom => "isomp4: no atom pending read",
            AtomError::Overrun => "isomp4: overrun while reading atom",
            AtomError::SeekOutOfRange => "isomp4: out-of-bounds seek for a non-seekable stream",
            AtomError::UnexpectedEndOfAtom => "isomp4: unexpected end of atom",
            AtomError::UnexpectedPosition => "isomp4: unexpected position",
            AtomError::UnexpectedUnknownSizeAtom => "isomp4: unknown size atom has sized parent",
            AtomError::UnexpectedReadOperation => "isomp4: unexpected read operation",
            AtomError::UnknownAtomSize => "isomp4: unknown atom size",
            AtomError::Other(err) => return err,
        };
        Error::DecodeError(msg)
    }
}

// fn convert_timescale(
//     duration: u64,
//     src_timescale: NonZero<u32>,
//     dst_timescale: NonZero<u32>,
// ) -> Duration {
//     if src_timescale == dst_timescale {
//         return Duration::from(duration);
//     }
//     Duration::from(
//         ((duration as u128 * dst_timescale.get() as u128) / src_timescale.get() as u128) as u64,
//     )
// }

#[cfg(test)]
mod tests {
    use super::*;
    use symphonia_core::meta::well_known::METADATA_ID_ISOMP4;
    use symphonia_core::meta::MetadataInfo;

    fn from_tag(value: &str) -> Option<(u64, u64)> {
        let info = MetadataInfo { metadata: METADATA_ID_ISOMP4, short_name: "isomp4", long_name: "ISO Base Media" };
        let mut builder = MetadataBuilder::new(info);
        builder.add_tag(Tag::new_from_parts("com.apple.iTunes:iTunSMPB", value, None));
        itunes_gapless(&builder.build())
    }

    #[test]
    fn verify_itunes_gapless() {
        let zeros = " 00000000".repeat(8);
        assert_eq!(from_tag(&format!(" 00000000 00000840 000001CA 00000000003F31F6{zeros}")), Some((2112, 0x3f31f6)));
        // No start, no length, a start that no encoder has, and other text.
        for value in [
            "",
            " 00000000 00000840 000001CA",
            " 00000000 00000000 000001CA 00000000003F31F6",
            " 00000000 00000840 000001CA 0000000000000000",
            " 00000000 7FFFFFFF 000001CA 00000000003F31F6",
            " 00000000 00000840 what 00000000003F31F6",
        ] {
            assert_eq!(from_tag(value), None, "{value}");
        }
    }

    #[test]
    fn verify_is_encoder_gap() {
        let span = TimeSpan::new(NonZero::new(48_000).unwrap(), Duration::new(100_000));
        assert!(is_encoder_gap(&span, 100_000));
        assert!(is_encoder_gap(&span, 94_000));
        assert!(!is_encoder_gap(&span, 93_999));
        assert!(!is_encoder_gap(&span, 100_001));
    }
}
