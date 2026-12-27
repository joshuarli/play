// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use std::collections::{HashMap, VecDeque};
use std::convert::TryFrom;
use std::num::NonZero;

use symphonia_core::codecs::CodecParameters;
use symphonia_core::errors::{Error, Result, SeekErrorKind, decode_error, seek_error, unsupported_error};
use symphonia_core::formats::prelude::*;
use symphonia_core::formats::probe::{ProbeFormatData, ProbeableFormat, Score, Scoreable};
use symphonia_core::formats::well_known::FORMAT_ID_MKV;
use symphonia_core::io::*;
use symphonia_core::meta::{Metadata, MetadataLog, StandardVisualKey, Visual};
use symphonia_core::support_format;
use symphonia_core::units::{Time, TimeBase};

use log::{info, warn};

use crate::codecs::make_track_codec_params;
use crate::ebml::{
    EbmlElementInfo, EbmlError, EbmlIterator, EbmlSchema, ReadEbml, SCAN_LEN, read_unsigned_vint,
};
use crate::lacing::{BlockHeader, Frame, calculate_block_pts, extract_frames};
use crate::schema::{MkvElement, MkvSchema};
use crate::segment::{
    AttachmentsElement, BlockGroupElement, ChaptersElement, CueTrackPositionsElement, CuesElement,
    EbmlHeaderElement, InfoElement, MatroskaTicks, NonZeroMatroskaTicks, SeekHeadElement,
    SegmentTicks, SignedMatroskaTicks, SignedTrackTicks, TagsElement, TargetTagsMap, TracksElement,
};

const CLUSTER_ID: [u8; 4] = [0x1f, 0x43, 0xb6, 0x75];

const MKV_FORMAT_INFO: FormatInfo =
    FormatInfo { format: FORMAT_ID_MKV, short_name: "matroska", long_name: "Matroska / WebM" };

pub struct TrackState {
    /// The Matroska track number (Symphonia's track ID).
    track_num: u32,
    /// The default frame duration.
    pub(crate) default_frame_duration: Option<NonZeroMatroskaTicks>,
    /// The codec delay.
    pub(crate) codec_delay: MatroskaTicks,
    /// The track's timebase.
    pub(crate) track_time_base: TimeBase,
    /// The track's timestamp scale.
    pub(crate) track_timestamp_scale: f64,
}

/// Matroska (MKV) and WebM demultiplexer.
///
/// `MkvReader` implements a demuxer for the Matroska and WebM formats.
pub struct MkvReader<'s> {
    /// Iterator over EBML element headers
    iter: EbmlIterator<MediaSourceStream<'s>, MkvSchema>,
    media_info: MediaInfo,
    tracks: Vec<Track>,
    track_states: HashMap<u32, TrackState>,
    attachments: Vec<Attachment>,
    chapters: Option<ChapterGroup>,
    metadata: MetadataLog,
    cues: Option<CuesElement>,
    current_cluster: Option<ClusterState>,
    frames: VecDeque<Frame>,
    /// The position of the first cluster, relative to the segment's data.
    first_cluster: u64,
    /// The clusters found so far by walking the file, in the order of their positions. Only used without cues.
    walked: Vec<WalkedCluster>,
    /// Where the data stopped making sense. Reading goes on at the next cluster after it.
    damaged_at: Option<u64>,
    /// Where damage hid what comes first, until the reader has said so.
    damaged_start: Option<u64>,
}

/// A cluster found by walking the file.
#[derive(Copy, Clone, Debug)]
struct WalkedCluster {
    /// The position relative to the segment's data.
    pos: u64,
    /// The cluster timestamp.
    timestamp: SegmentTicks,
    /// A track that is known to have no keyframe in this cluster.
    no_keyframe_of: Option<u32>,
    /// The clusters between this one and the one before it in the list aren't known.
    is_after_gap: bool,
}

/// A place to start reading from.
struct Entry {
    /// The time in the timebase of the seeked track.
    ts: Timestamp,
    /// The position of the cluster, relative to the segment's data.
    cluster_pos: u64,
    /// The position of the block in the cluster, relative to the cluster's data.
    cluster_rel_pos: Option<u64>,
}

#[derive(Copy, Clone, Debug)]
struct ClusterState {
    /// The cluster timestamp in Segment ticks..
    timestamp: Option<SegmentTicks>,
    /// The start position in bytes of the cluster.
    start: u64,
}

/// How much of the end of the file is searched for the last cluster: more each time, but never so
/// much that a large file takes longer to open.
const TAIL_LENS: [u64; 4] = [1 << 18, 1 << 20, 1 << 22, 1 << 24];

/// How far clusters are walked one after another to a time. Something farther away is looked for by halves first.
const MAX_WALK_LEN: u64 = 1 << 23;

/// How far the next cluster is looked for from the middle of what is left. Few clusters are longer.
const MAX_PROBE_LEN: u64 = 1 << 24;

/// How long before a cluster without a keyframe the last one is looked for: more each time, and at last everywhere.
const LEADS_SECS: [f64; 3] = [10.0, 60.0, 600.0];

impl<'s> MkvReader<'s> {
    pub fn try_new(mss: MediaSourceStream<'s>, opts: FormatOptions) -> Result<Self> {
        // Get the total length of the stream, if possible.
        let (is_seekable, total_len) = (mss.is_seekable(), mss.byte_len());

        match total_len {
            Some(len) if is_seekable => info!("stream is seekable with len={len} bytes."),
            _ => (),
        }

        let mut it = EbmlIterator::new(mss, MkvSchema, total_len);

        // Read the EBML header.
        let ebml = it.next_element::<EbmlHeaderElement>()?;

        if !matches!(ebml.doc_type.as_str(), "matroska" | "webm") {
            return unsupported_error("mkv: not a matroska / webm file");
        }

        // Read the root element, Segment.
        let segment_pos = match it.next_header()? {
            Some(elem) if elem.element_type() == MkvElement::Segment => elem.data_pos(),
            _ => return unsupported_error("mkv: missing segment element"),
        };

        // Descend into the Segment element.
        it.push_element()?;

        let mut segment_tracks = None;
        let mut info = None;
        let mut cues = None;
        let mut current_cluster = None;
        let mut seek_positions = Vec::new();
        let mut tags = Vec::new();
        let mut attachments = None;
        let mut chapters = None;

        // Where the first damage is, if there is any before the first cluster.
        let mut damaged_at = None;

        loop {
            let start = it.current().and_then(|current| current.end()).unwrap_or(it.pos());
            let header = match it.next_header() {
                Ok(Some(header)) => *header,
                Ok(None) => break,
                Err(_) => {
                    damaged_at.get_or_insert(start);
                    break;
                }
            };

            let is_read = match header.element_type() {
                MkvElement::SeekHead => {
                    let seek_head = it.read_master_element::<SeekHeadElement>();
                    for element in seek_head.iter().flat_map(|seek_head| seek_head.seeks.iter()) {
                        let element_type = match it.schema().get_element_info(element.id as u32) {
                            Some(info) => info.element_type(),
                            None => continue,
                        };
                        seek_positions.push((element_type, element.position));
                    }
                    seek_head.is_ok()
                }
                MkvElement::Tracks => {
                    segment_tracks = Some(it.read_master_element::<TracksElement>()?);
                    true
                }
                MkvElement::Info => {
                    info = Some(it.read_master_element::<InfoElement>()?);
                    true
                }
                MkvElement::Cues => {
                    cues = it.read_master_element::<CuesElement>().ok();
                    cues.is_some()
                }
                MkvElement::Tags => {
                    // Multiple tags element per segment allowed.
                    let read = it.read_master_element::<TagsElement>();
                    let is_read = read.is_ok();
                    tags.extend(read);
                    is_read
                }
                MkvElement::Cluster => {
                    // Set state for current cluster for the first call of `next_element`.
                    current_cluster =
                        Some(ClusterState { timestamp: None, start: header.pos() - segment_pos });

                    // Don't look forward into the stream since we can't be sure that we'll
                    // find anything useful.
                    break;
                }
                MkvElement::Attachments => {
                    // Only one attachments element per segment is expected.
                    if attachments.is_some() {
                        log::warn!("unexpected attachments element");
                    }
                    attachments = it.read_master_element::<AttachmentsElement>().ok();
                    attachments.is_some()
                }
                MkvElement::Chapters => {
                    // Only one chapters element per segment is expected.
                    if chapters.is_some() {
                        log::warn!("unexpected chapters element");
                    }
                    chapters = it.read_master_element::<ChaptersElement>().ok();
                    chapters.is_some()
                }
                other => {
                    log::debug!("top-level scan ignored element {other:?}");
                    // It can be a cluster that was one, with a length that is no longer right.
                    other != MkvElement::Unknown
                }
            };

            if !is_read {
                damaged_at.get_or_insert(header.pos());

                // The file can be played without this element.
                let Some(end) = header.end() else {
                    break;
                };
                it.pop_elements_upto(MkvElement::Segment)?;
                it.seek_to_child(end - segment_pos)?;
            }
        }

        if is_seekable {
            // All elements preceeding the element iterator's current position have already been
            // read and do not need to be revisited.
            seek_positions.retain(|sp| sp.1 >= it.pos());
            // Make sure we don't jump backwards unnecessarily.
            seek_positions.sort_by_key(|sp| sp.1);

            for (_, pos) in seek_positions {
                // Ascend back to the segment element.
                it.pop_elements_upto(MkvElement::Segment)?;

                // Seek the iterator to the child element.
                if it.seek_to_child(pos).is_err() {
                    continue;
                }

                // Resume iteration.
                let element_type = match it.next_header() {
                    Ok(Some(header)) => header.element_type(),
                    _ => continue,
                };

                // Safety: The element type or position may be incorrect. The element iterator will
                // validate the type (as declared in the header) of the element at the seeked
                // position against the element type asked to be read.
                match element_type {
                    MkvElement::Tracks => {
                        segment_tracks = Some(it.read_master_element::<TracksElement>()?);
                    }
                    MkvElement::Info => {
                        info = Some(it.read_master_element::<InfoElement>()?);
                    }
                    MkvElement::Tags => {
                        // Multiple tags element per segment allowed.
                        tags.extend(it.read_master_element::<TagsElement>());
                    }
                    MkvElement::Cues => {
                        cues = it.read_master_element::<CuesElement>().ok().or(cues);
                    }
                    MkvElement::Attachments => {
                        // Only one attachments element per segment is expected.
                        if attachments.is_some() {
                            log::warn!("unexpected attachments element after meta seek");
                        }
                        attachments =
                            it.read_master_element::<AttachmentsElement>().ok().or(attachments);
                    }
                    MkvElement::Chapters => {
                        // Only one chapters element per segment is expected.
                        if chapters.is_some() {
                            log::warn!("unexpected chapters element after meta seek");
                        }
                        chapters = it.read_master_element::<ChaptersElement>().ok().or(chapters)
                    }
                    _ => (),
                }
            }
        }

        let segment_tracks =
            segment_tracks.ok_or(Error::DecodeError("mkv: missing Tracks element"))?;

        // If seekable, seek to the start of the first cluster, if known, or the start of the
        // segment. If unseekable, the element iterator is already positioned at the start of the
        // first cluster.
        let first_cluster = current_cluster.as_ref().map(|cluster| cluster.start).unwrap_or(0);

        if is_seekable {
            it.pop_elements_upto(MkvElement::Segment)?;
            it.seek_to_child(first_cluster)?;
        }

        if current_cluster.is_some() {
            if is_seekable {
                let _ = it.next_header()?;
            }

            // Descend into the cluster.
            it.push_element()?;
        }

        let info = info.ok_or(Error::DecodeError("mkv: missing Info element"))?;

        // Create a hashmap of all per-target tags (edition, chapter, & attachment tags).
        let mut per_target_tags: TargetTagsMap = Default::default();

        segment_tracks.get_target_uids(&mut per_target_tags);

        if let Some(chapters) = &chapters {
            chapters.get_target_uids(&mut per_target_tags);
        }
        if let Some(attachments) = &attachments {
            attachments.get_target_uids(&mut per_target_tags);
        }

        // Begin with externally provided metadata and chapters.
        let mut metadata = opts.external_data.metadata.unwrap_or_default();

        // Post-process all tag elements into metadata revisions, while also collecting per-target
        // tags.
        let is_video = segment_tracks.tracks.as_ref().iter().any(|t| t.video.is_some());
        let mut revision = TagsElement::joined(tags).into_metadata(&mut per_target_tags, is_video);

        // The title of the segment is that of the film or song, and isn't among the tags.
        if let Some(title) = info.title_tag() {
            revision.media.tags.insert(0, title);
        }

        // Post-process chapters element.
        let chapters = chapters
            .map(|chapters| chapters.into_chapter_group(&mut per_target_tags))
            .unwrap_or(opts.external_data.chapters);

        // Process attachments element.
        let attachments = attachments
            .map(|attachments| attachments.into_attachments(&mut per_target_tags))
            .unwrap_or_default();

        // Pictures are attached as files. The front cover has a name of its own.
        for attachment in &attachments {
            if let Attachment::File(file) = attachment
                && let Some(media_type) = file.media_type.as_deref().filter(|kind| kind.starts_with("image/"))
            {
                let name = file.name.to_ascii_lowercase();
                revision.media.visuals.push(Visual {
                    media_type: Some(media_type.to_string()),
                    dimensions: None,
                    color_mode: None,
                    usage: name.starts_with("cover.").then_some(StandardVisualKey::FrontCover),
                    tags: Vec::new(),
                    data: file.data.clone(),
                });
            }
        }

        if !revision.media.tags.is_empty() || !revision.media.visuals.is_empty() || !revision.per_track.is_empty() {
            metadata.push(revision);
        }

        // Should TimeBase use a u64/u64 rational?
        // Reduce the timebase to reduce the chance of overflows later.
        let time_base = TimeBase::new(
            info.timestamp_scale
                .try_into()
                .map_err(|_| Error::Unsupported("mkv: timestamp scale too large (report this)"))?,
            NonZero::new(1_000_000_000).expect("1_000_000_000 is non-zero"),
        )
        .reduce();

        let mut tracks = Vec::new();
        let mut track_states = HashMap::new();

        // The segment duration is stored in Matroska ticks; one track
        // timebase unit spans `track_timestamp_scale` ticks, so the
        // per-track duration in timebase units is the tick count divided
        // by the scale (1.0 for all common content).
        let segment_duration = info.duration.map(|duration| duration.get());

        for track in segment_tracks.tracks {
            // The track's timebase is scaled by the track timestamp scale.
            let track_time_base = time_base
                .scale(track.track_timestamp_scale)
                .ok_or(Error::DecodeError("mkv: track timebase is invalid"))?;

            // Create the track state.
            let state = TrackState {
                // TODO: This should be 64-bit, but track IDs are 32-bit.
                track_num: u32::try_from(track.number.get())
                    .map_err(|_| Error::Unsupported("mkv: track number too large (report this)"))?,
                default_frame_duration: track.default_duration,
                codec_delay: track.codec_delay,
                track_time_base,
                track_timestamp_scale: track.track_timestamp_scale,
            };

            // Create the track.
            let mut tr = Track::new(state.track_num);

            tr.with_time_base(track_time_base);

            if let Some(lang_bcp47) = &track.lang_bcp47 {
                tr.with_language(lang_bcp47);
            }
            else {
                tr.with_language(&track.lang);
            }

            tr.with_flags(track.flags);
            // A track in Video for Windows style names its codec only in the header kept as private data.
            match track.codec_private.as_deref().and_then(|header| header.get(16..20)) {
                Some(fourcc) if track.codec_id == "V_MS/VFW/FOURCC" => {
                    tr.with_codec_tag(&format!("{} {}", track.codec_id, fourcc.escape_ascii()))
                }
                _ => tr.with_codec_tag(&track.codec_id),
            };

            if let Some(name) = &track.name {
                tr.with_title(name);
            }

            if let Some(ticks) = segment_duration {
                let track_units = ticks as f64 / track.track_timestamp_scale;
                tr.with_duration(Duration::new(track_units.round() as u64));
            }

            if let Some(codec_params) = make_track_codec_params(track)? {
                tr.with_codec_params(codec_params);
            }

            tracks.push(tr);
            track_states.insert(state.track_num, state);
        }

        // Populate media information.
        let mut media_info = MediaInfo::new();

        media_info.with_time_base(time_base);

        if let Some(duration) = info.duration {
            media_info.with_duration(Duration::new(duration.get().round() as u64));
        }

        let mut reader = Self {
            iter: it,
            media_info,
            tracks,
            track_states,
            attachments,
            chapters,
            metadata,
            cues,
            current_cluster,
            frames: VecDeque::new(),
            first_cluster,
            walked: Vec::new(),
            damaged_at: None,
            damaged_start: None,
        };

        if let Some(pos) = damaged_at.filter(|_| is_seekable) {
            reader.go_past_damaged_start(pos)?;
        }

        let start = if is_seekable { reader.find_start()? } else { None };

        // A recorder can't know the length when it writes the info element. If the media doesn't
        // start at 0, the stated length can be the end or the time from there to the end.
        if let (true, true, Some(len)) =
            (is_seekable, info.duration.is_none() || start.is_some(), total_len)
        {
            reader.find_length(len)?;
        }

        Ok(reader)
    }

    /// Finds where the media starts if that is more than a second after 0, as in a piece of a live
    /// stream, and has all tracks say so.
    fn find_start(&mut self) -> Result<Option<f64>> {
        if self.current_cluster.is_none() {
            return Ok(None);
        }

        let before = (self.current_cluster, self.damaged_at, self.damaged_start.take());
        let state = self.iter.save_state();
        let mut start: Option<f64> = None;
        let mut first_cluster = None;
        let mut num_errors = 0;

        // The first cluster can start with the later one of two tracks. The time of the second
        // cluster tells a late start from a damaged timestamp.
        while num_errors < 4 {
            match self.next_packet() {
                Ok(Some(packet)) => {
                    let Some(state) = self.track_states.get(&packet.track_id)
                    else {
                        break;
                    };
                    let time_base = state.track_time_base;
                    let seconds = packet.pts.get() as f64 * f64::from(time_base.numer.get())
                        / f64::from(time_base.denom.get());
                    let cluster = self.current_cluster.map(|cluster| cluster.start);
                    let is_later = *first_cluster.get_or_insert(cluster) != cluster;

                    if is_later && start.is_some_and(|start| seconds < start - 1.0) {
                        start = None;
                        break;
                    }

                    start = Some(start.map_or(seconds, |start| start.min(seconds)));

                    if is_later || seconds <= 1.0 {
                        break;
                    }
                }
                Ok(None) => break,
                Err(_) => num_errors += 1,
            }
        }

        self.frames.clear();
        self.iter.restore_state(state)?;
        (self.current_cluster, self.damaged_at, self.damaged_start) = before;

        let start = start.filter(|start| *start > 1.0);

        if let Some(start) = start {
            for track in self.tracks.iter_mut() {
                if let Some(time_base) = track.time_base {
                    let ts = start * f64::from(time_base.denom.get())
                        / f64::from(time_base.numer.get());
                    track.with_start_ts(Timestamp::new(ts.round() as i64));
                }
            }
        }

        Ok(start)
    }

    /// Takes the end of each track from its last blocks, for a file of `total_len` bytes that
    /// doesn't state it.
    fn find_length(&mut self, total_len: u64) -> Result<()> {
        if self.current_cluster.is_none() {
            return Ok(());
        }

        let start = (self.current_cluster, self.damaged_at, self.damaged_start.take());
        let mut ends: HashMap<u32, u64> = HashMap::new();

        for tail_len in TAIL_LENS {
            let from = total_len.saturating_sub(tail_len);

            // The end of the file takes the segment off the stack.
            let state = self.iter.save_state();
            self.damaged_at = None;

            if self.find_cluster(from).unwrap_or(false) {
                let mut num_errors = 0;

                while num_errors < 4 {
                    match self.next_packet() {
                        Ok(Some(packet)) => {
                            let end = (packet.pts.get().max(0) as u64).saturating_add(packet.dur.get());
                            let last = ends.entry(packet.track_id).or_insert(0);
                            *last = end.max(*last);
                        }
                        Ok(None) => break,
                        // The last block can be cut short.
                        Err(_) => num_errors += 1,
                    }
                }
            }

            self.frames.clear();
            self.iter.restore_state(state)?;

            if from == 0 || !ends.is_empty() {
                break;
            }
        }

        for track in self.tracks.iter_mut() {
            if let Some(end) = ends.get(&track.id) {
                track.with_duration(Duration::new(*end));
            }
        }

        (self.current_cluster, self.damaged_at, self.damaged_start) = start;
        Ok(())
    }

    /// Look for a cluster that comes before the one that was found first, because the damage at
    /// `pos` hid it.
    fn go_past_damaged_start(&mut self, pos: u64) -> Result<()> {
        let known = self.current_cluster.take().map(|cluster| cluster.start);

        if self.find_cluster(pos)? {
            let segment_pos = self.iter.parent().map_or(0, |segment| segment.data_pos());
            let found = self.iter.pos() - segment_pos;

            if known == Some(found) {
                return self.enter_cluster(found, None);
            }

            self.first_cluster = found;
        }

        self.damaged_start = Some(pos);
        Ok(())
    }

    fn seek_track_by_ts_forward(&mut self, track_id: u32, ts: Timestamp) -> Result<SeekedTo> {
        let actual_ts = 'out: loop {
            // Skip frames from the buffer until the given timestamp
            while let Some(frame) = self.frames.front() {
                let next_frame_pts = frame
                    .pts
                    .into_ts()
                    .checked_add(frame.dur.into_dur())
                    .ok_or(Error::SeekError(SeekErrorKind::OutOfRange))?;

                if next_frame_pts >= ts && frame.track_num == track_id {
                    break 'out frame.pts.into_ts();
                }
                else {
                    self.frames.pop_front();
                }
            }

            if !self.next_element()? {
                // There are no more elements.
                return Err(Error::SeekError(SeekErrorKind::OutOfRange));
            }
        };

        Ok(SeekedTo { track_id, required_ts: ts, actual_ts })
    }

    fn seek_track_by_ts_atomic(
        &mut self,
        mode: SeekMode,
        id: u32,
        tb: TimeBase,
        ts: Timestamp,
    ) -> Result<SeekedTo> {
        // Save the iterator and cluster states to restore in-case of and error. The frames left over
        // from the last block belong to the old position.
        let iter_state = self.iter.save_state();
        let cluster_state = self.current_cluster;
        let frames = std::mem::take(&mut self.frames);
        let damaged_at = self.damaged_at.take();
        let damaged_start = self.damaged_start.take();

        match self.seek_track_by_ts(mode, id, tb, ts) {
            Err(err) => {
                // Restore saved iterator and cluster states.
                self.iter.restore_state(iter_state)?;
                self.current_cluster = cluster_state;
                self.frames = frames;
                self.damaged_at = damaged_at;
                self.damaged_start = damaged_start;
                Err(err)
            }
            value => value,
        }
    }

    /// Go to the cluster at `pos`, relative to the segment's data. The next element is the one at
    /// `rel_pos`, relative to the cluster's data, or else the cluster's first.
    fn enter_cluster(&mut self, pos: u64, rel_pos: Option<u64>) -> Result<()> {
        // Ascend back to the segment element.
        self.iter.pop_elements_upto(MkvElement::Segment)?;

        // Seek to the specific cluster element.
        self.iter.seek_to_child(pos)?;

        // Resume iteration.
        let start = match self.iter.next_header()? {
            // The seeked element is a cluster.
            Some(header) if header.element_type() == MkvElement::Cluster => header.pos(),
            // The seeked element is not a cluster or there were no more elements at the position.
            _ => return seek_error(SeekErrorKind::Unseekable),
        };

        // Descend into the cluster element.
        self.iter.push_element()?;

        let mut timestamp = None;

        if let Some(rel_pos) = rel_pos {
            // Block times are relative to the cluster's own timestamp, which comes before the
            // blocks and would be passed over. A cue time is that of a block, so it can't stand in.
            while timestamp.is_none() {
                match self.iter.next_header()? {
                    Some(child) if child.element_type() == MkvElement::Timestamp => {
                        timestamp = self.iter.read_u64()?.map(SegmentTicks::from);
                    }
                    Some(_) => (),
                    None => return seek_error(SeekErrorKind::Unseekable),
                }
            }

            // Seek to the exact simple block or block group element.
            self.iter.seek_to_child(rel_pos)?;
        }

        self.current_cluster = Some(ClusterState { timestamp, start });

        Ok(())
    }

    fn seek_track_by_ts(&mut self, mode: SeekMode, id: u32, tb: TimeBase, ts: Timestamp) -> Result<SeekedTo> {
        log::debug!("seeking track_id={id} to ts={ts}");

        let entry = match &self.cues {
            // If cues exist, seek to the nearest cue point.
            Some(cues) if !cues.points.is_empty() => find_cue(cues, id, tb, ts, self.first_cluster)?,
            _ => self.find_entry(id, ts)?,
        };

        self.enter_cluster(entry.cluster_pos, entry.cluster_rel_pos)?;

        if mode == SeekMode::Coarse {
            // Land on the entry so decoding starts at a keyframe.
            return Ok(SeekedTo { track_id: id, required_ts: ts, actual_ts: entry.ts });
        }

        // Seek to exact block.
        self.seek_track_by_ts_forward(id, ts)
    }

    /// Find the last keyframe of a track at or before `ts` without cues. If there is none, use the
    /// start of the first cluster.
    fn find_entry(&mut self, id: u32, ts: Timestamp) -> Result<Entry> {
        self.walk_clusters(id, ts)?;

        let first = *self.walked.first().ok_or(Error::SeekError(SeekErrorKind::Unseekable))?;
        let first_ts = self.block_ts(id, first.timestamp, 0.into()).unwrap_or(ts);

        let mut index = self.walked.len();
        let mut leads = LEADS_SECS.into_iter();

        while index > 0 {
            index -= 1;

            // Sound that belongs to the first picture can be before it, so the start is the start of the file.
            if ts <= first_ts {
                break;
            }

            let cluster = self.walked[index];

            if self.block_ts(id, cluster.timestamp, 0.into()).is_none_or(|start| start > ts) {
                continue;
            }

            if cluster.no_keyframe_of != Some(id)
                && let Some(entry) = self.find_keyframe(index, id, ts)?
            {
                return Ok(entry);
            }

            // The last keyframe is in the part that was jumped over, and most likely near its end.
            if cluster.is_after_gap && index > 0 {
                let mut next = index;

                if let Some(before) = leads.next().and_then(|lead| self.ts_before(id, cluster.timestamp, lead))
                    && let Some(near) = self.find_near(id, before, index)?
                {
                    self.walked.insert(index, near);
                    next += 1;
                }

                self.walk(id, ts, next)?;
                index = self.walked.partition_point(|walked| walked.pos < cluster.pos);
                self.walked[index].is_after_gap = false;
            }
        }

        Ok(Entry { ts: first_ts, cluster_pos: first.pos, cluster_rel_pos: None })
    }

    /// Get the time some seconds before a cluster in the timebase of a track.
    fn ts_before(&self, id: u32, cluster: SegmentTicks, seconds: f64) -> Option<Timestamp> {
        let time_base = self.tracks.iter().find(|track| track.id == id)?.time_base?;
        let time = time_base.calc_time(self.block_ts(id, cluster, 0.into())?)?.as_secs_f64();
        time_base.calc_timestamp(Time::try_from_secs_f64((time - seconds).max(0.0))?)
    }

    /// Get the time of a block in the timebase of its track.
    fn block_ts(&self, id: u32, cluster: SegmentTicks, rel_ts: SignedTrackTicks) -> Option<Timestamp> {
        let track = self.track_states.get(&id)?;
        calculate_block_pts(cluster, rel_ts, track).map(|pts| pts.into_ts())
    }

    /// Find the cluster that `ts` is in, and the one after it.
    fn walk_clusters(&mut self, id: u32, ts: Timestamp) -> Result<()> {
        if self.walked.is_empty() {
            self.walk(id, ts, 0)?;
        }

        // The place of the first cluster after `ts`.
        let is_past = |cluster: &WalkedCluster| self.is_past(id, cluster.timestamp, ts);
        let mut next = self.walked.iter().rposition(|cluster| !is_past(cluster)).map_or(0, |index| index + 1);

        if next == 0 || self.walked.get(next).is_some_and(|cluster| !cluster.is_after_gap) {
            return Ok(());
        }

        if let Some(near) = self.find_near(id, ts, next)? {
            self.walked.insert(next, near);
            next += 1;
        }

        self.walk(id, ts, next)
    }

    fn is_past(&self, id: u32, timestamp: SegmentTicks, ts: Timestamp) -> bool {
        self.block_ts(id, timestamp, 0.into()).is_none_or(|start| start > ts)
    }

    /// Look by halves for a cluster not long before `ts`, between the walked ones at `next - 1` and `next`. Returns
    /// `None` if the one at `next - 1` is as good, or if the times aren't in order.
    fn find_near(&mut self, id: u32, ts: Timestamp, next: usize) -> Result<Option<WalkedCluster>> {
        self.iter.pop_elements_upto(MkvElement::Segment)?;

        let Some(segment) = self.iter.parent()
        else {
            return Ok(None);
        };
        let segment_pos = segment.data_pos();
        let file_end = self.iter.len_now().map(|len| len.saturating_sub(segment_pos));
        let segment_end = segment.size().into_iter().chain(file_end).min();

        let known = self.walked[next - 1];
        let mut near = known;
        let mut end = match self.walked.get(next) {
            Some(cluster) => cluster.pos,
            None => segment_end.unwrap_or(0),
        };

        while end.saturating_sub(near.pos) > MAX_WALK_LEN {
            let middle = near.pos + (end - near.pos) / 2;
            let from = segment_pos + middle;
            let probe_end = segment_pos + end.min(middle.saturating_add(MAX_PROBE_LEN));

            // The part before a place that can't be read may still have it.
            if !self.find_cluster_until(from, Some(probe_end)).unwrap_or(false) {
                end = middle;
                continue;
            }

            let pos = self.iter.pos() - segment_pos;
            let Some(timestamp) = self.read_timestamp()
            else {
                return Ok(None);
            };

            if timestamp < near.timestamp {
                return Ok(None);
            }

            if self.is_past(id, timestamp, ts) {
                end = middle;
            }
            else {
                near = WalkedCluster { pos, timestamp, no_keyframe_of: None, is_after_gap: true };
            }
        }

        Ok(Some(near).filter(|near| near.pos > known.pos))
    }

    /// Find clusters from the walked one at `next - 1` on, or from the first one, until one starts after `ts`, the
    /// walked one at `next` follows, or there are no more.
    ///
    /// Every step moves on in the file, so this ends at the end of the file at the latest.
    fn walk(&mut self, id: u32, ts: Timestamp, mut next: usize) -> Result<()> {
        // Only the first cluster is needed to look for the others by halves.
        let is_first = next == 0;

        self.iter.pop_elements_upto(MkvElement::Segment)?;
        let segment_pos = self.iter.parent().map_or(0, |segment| segment.data_pos());
        self.iter.seek_to_child(if is_first { self.first_cluster } else { self.walked[next - 1].pos })?;

        loop {
            let start = self.next_pos();
            let header = match self.iter.next_header() {
                Ok(header) => header.copied(),
                Err(_) => None,
            };
            let header = match header {
                Some(header) if header.element_type() == MkvElement::Cluster => header,
                Some(header) if header.element_type() != MkvElement::Unknown => continue,
                None if self.is_at_parent_end(start) => break,
                // Go around the damage, as playback does. The length of an unknown element can't be
                // trusted.
                _ => match self.find_cluster(start) {
                    Ok(true) => continue,
                    _ => break,
                },
            };

            let pos = header.pos() - segment_pos;
            let has_end = header.end().is_some() || is_first;

            if let Some(known) = self.walked.get_mut(next)
                && known.pos <= pos
            {
                known.is_after_gap = false;
                break;
            }

            let mut timestamp = None;

            self.iter.push_element()?;

            // Read up to the timestamp. The end of a cluster of unknown size is only found by
            // passing over all its elements.
            let is_whole = loop {
                match self.iter.next_header() {
                    Ok(Some(child)) => {
                        if child.element_type() == MkvElement::Timestamp && timestamp.is_none() {
                            match self.iter.read_u64() {
                                Ok(value) => timestamp = value.map(SegmentTicks::from),
                                Err(_) => break false,
                            }
                        }
                    }
                    Ok(None) => break true,
                    Err(_) => break false,
                }

                if timestamp.is_some_and(|timestamp| has_end || self.is_past(id, timestamp, ts)) {
                    break true;
                }
            };

            let end = self.next_pos();
            self.iter.pop_element()?;

            if let Some(timestamp) = timestamp {
                // The walk starts with a known cluster.
                if next == 0 || self.walked[next - 1].pos < pos {
                    let cluster = WalkedCluster { pos, timestamp, no_keyframe_of: None, is_after_gap: false };
                    self.walked.insert(next, cluster);
                    next += 1;
                }

                if is_first || self.is_past(id, timestamp, ts) {
                    break;
                }
            }

            if !is_whole && !self.find_cluster(end).unwrap_or(false) {
                break;
            }
        }

        Ok(())
    }

    /// Pass over an element of an unknown kind. If a block or cluster starts before its end, then it is
    /// no element but damage.
    fn pass_unknown(&mut self, pos: u64, end: Option<u64>) -> Result<bool> {
        let Some(parent) = self.iter.parent().map(|parent| (parent.element_type(), parent.data_pos()))
        else {
            return Ok(true);
        };
        let cluster = self.current_cluster;

        let is_found = match parent.0 {
            MkvElement::Cluster => self.find_block(pos)?,
            MkvElement::Segment => self.find_cluster(pos)?,
            _ => return Ok(true),
        };
        let is_hidden = is_found && end.is_none_or(|end| self.iter.pos() < end);
        self.current_cluster = cluster;

        match end {
            Some(end) if !is_hidden => {
                self.iter.seek_to_child(end - parent.1)?;
                Ok(true)
            }
            None if !is_found && parent.0 == MkvElement::Segment => Ok(false),
            _ => decode_error("mkv: element of an unknown kind"),
        }
    }

    /// The position of the next element at the current level.
    fn next_pos(&self) -> u64 {
        self.iter.current().and_then(|current| current.end()).unwrap_or(self.iter.pos())
    }

    /// Returns `true` if the parent ends at `pos`. If its last element is said to be longer than the
    /// parent, there may be more to read after `pos`.
    fn is_at_parent_end(&self, pos: u64) -> bool {
        self.iter.parent().and_then(|parent| parent.end()).is_none_or(|end| end.saturating_sub(pos) < 2)
    }

    /// Find the next cluster at or after `pos`, so that the next element is that cluster. Returns
    /// `false` if there is none.
    ///
    /// The four bytes of a cluster's ID can be in a frame too, so the cluster must also start with
    /// its timestamp.
    fn find_cluster(&mut self, pos: u64) -> Result<bool> {
        self.find_cluster_until(pos, None)
    }

    /// Like [`Self::find_cluster`], for a cluster that starts before `end`.
    fn find_cluster_until(&mut self, pos: u64, end: Option<u64>) -> Result<bool> {
        self.iter.pop_elements_upto(MkvElement::Segment)?;
        self.current_cluster = None;

        let Some(segment) = self.iter.parent() else {
            return Ok(false);
        };
        let (segment_pos, segment_end) = (segment.data_pos(), segment.end().into_iter().chain(end).min());
        let mut from = pos.max(segment_pos);

        loop {
            if segment_end.is_some_and(|end| from >= end) {
                return Ok(false);
            }

            self.iter.seek_to_child(from - segment_pos)?;
            let Some(found) = self.iter.scan(segment_end, |_, bytes| bytes.starts_with(&CLUSTER_ID))? else {
                return Ok(false);
            };
            self.iter.seek_to_child(found - segment_pos)?;

            if self.starts_with_timestamp() {
                self.iter.pop_elements_upto(MkvElement::Segment)?;
                self.iter.seek_to_child(found - segment_pos)?;
                return Ok(true);
            }

            self.iter.pop_elements_upto(MkvElement::Segment)?;
            from = found + 1;
        }
    }

    /// Find the next block of the current cluster after `pos`, so that the next element is that
    /// block. Returns `false` if there is none.
    ///
    /// Any bytes can look like a block, so another block or the end of the cluster must follow it.
    fn find_block(&mut self, pos: u64) -> Result<bool> {
        if self.current_cluster.is_none_or(|cluster| cluster.timestamp.is_none())
            || self.iter.pop_elements_upto(MkvElement::Cluster).is_err()
        {
            return Ok(false);
        }
        let Some(cluster) = self.iter.parent() else {
            return Ok(false);
        };
        let (cluster_pos, cluster_end) = (cluster.data_pos(), cluster.end());
        let mut from = pos.max(cluster_pos) + 1;

        loop {
            if cluster_end.is_some_and(|end| from >= end) {
                return Ok(false);
            }

            self.iter.seek_to_child(from - cluster_pos)?;
            let tracks = &self.track_states;
            let is_block = |pos: u64, bytes: &[u8; SCAN_LEN]| {
                let size = block_size(bytes, tracks)?;
                let end = pos.checked_add(size)?;
                cluster_end.is_none_or(|cluster_end| end <= cluster_end).then_some(end)
            };

            let mut end = None;
            let found = self.iter.scan(cluster_end, |pos, bytes| {
                end = is_block(pos, bytes);
                end.is_some() || bytes.starts_with(&CLUSTER_ID)
            })?;
            let (Some(found), Some(end)) = (found, end) else {
                return Ok(false);
            };

            let is_last = cluster_end == Some(end);
            self.iter.seek_to_child(end - cluster_pos)?;
            let next_end = end.saturating_add(SCAN_LEN as u64);
            if is_last || self.iter.scan(Some(next_end), |pos, bytes| is_block(pos, bytes).is_some())?.is_some() {
                self.iter.seek_to_child(found - cluster_pos)?;
                return Ok(true);
            }
            from = found + 1;
        }
    }

    /// Returns `true` if the next element is a cluster that has its timestamp before any block.
    fn starts_with_timestamp(&mut self) -> bool {
        self.read_timestamp().is_some()
    }

    /// Reads the timestamp of the cluster that is the next element, if it comes before any block.
    fn read_timestamp(&mut self) -> Option<SegmentTicks> {
        if !matches!(self.iter.next_header(), Ok(Some(it)) if it.element_type() == MkvElement::Cluster)
            || self.iter.push_element().is_err()
        {
            return None;
        }

        // A checksum and padding can come first.
        for _ in 0..3 {
            match self.iter.next_header() {
                Ok(Some(child)) if child.element_type() == MkvElement::Timestamp => {
                    return self.iter.read_u64().ok().map(|value| value.unwrap_or(0).into());
                }
                Ok(Some(_)) => (),
                _ => return None,
            }
        }

        None
    }

    /// Find the last keyframe of a track at or before `ts` in a walked cluster.
    fn find_keyframe(&mut self, index: usize, id: u32, ts: Timestamp) -> Result<Option<Entry>> {
        let cluster = self.walked[index];
        self.enter_cluster(cluster.pos, None)?;
        let data_pos = self.iter.parent().map_or(0, |cluster| cluster.data_pos());

        // Playback can start at any block of sound, whether it is marked or not.
        let is_audio = self.tracks.iter().any(|track| {
            track.id == id && matches!(track.codec_params, Some(CodecParameters::Audio(_)))
        });

        let mut entry = None;
        let mut has_keyframe = false;

        while let Ok(Some(child)) = self.iter.next_header() {
            let rel_pos = child.pos() - data_pos;

            let block = match child.element_type() {
                MkvElement::SimpleBlock => {
                    self.read_block_header().ok().filter(|block| is_audio || block.is_keyframe())
                }
                MkvElement::BlockGroup => match self.read_group_header() {
                    Ok((block, is_keyframe)) => block.filter(|_| is_audio || is_keyframe),
                    Err(_) => break,
                },
                _ => continue,
            };

            let Some(block) = block.filter(|block| block.track_num == id)
            else {
                continue;
            };

            has_keyframe = true;

            match self.block_ts(id, cluster.timestamp, block.rel_ts) {
                Some(block_ts) if block_ts <= ts => {
                    entry = Some(Entry {
                        ts: block_ts,
                        cluster_pos: cluster.pos,
                        cluster_rel_pos: Some(rel_pos),
                    });
                }
                _ => break,
            }
        }

        // The last cluster may still grow.
        if !has_keyframe && index + 1 < self.walked.len() {
            self.walked[index].no_keyframe_of = Some(id);
        }

        Ok(entry)
    }

    /// Read the header of the current block element.
    fn read_block_header(&mut self) -> Result<BlockHeader> {
        let mut buf = [0; BlockHeader::MAX_SIZE];
        let len = self.iter.read_binary_start(&mut buf)?;
        BlockHeader::read(BufReader::new(&buf[..len]))
    }

    /// Read the header of the block in the current block group, and whether it is a keyframe. It is
    /// one if it refers to no other block.
    fn read_group_header(&mut self) -> Result<(Option<BlockHeader>, bool)> {
        let mut block = None;
        let mut is_keyframe = true;

        self.iter.push_element()?;

        while let Some(child) = self.iter.next_header()? {
            match child.element_type() {
                MkvElement::Block => block = self.read_block_header().ok(),
                MkvElement::ReferenceBlock => is_keyframe = false,
                _ => (),
            }
        }

        self.iter.pop_element()?;

        Ok((block, is_keyframe))
    }

    fn next_element(&mut self) -> Result<bool> {
        let start = self.next_pos();

        match self.iter.next_header()? {
            None => {
                // The EBML iterator has consumed all child elements at the current level of the
                // document.
                match self.iter.parent() {
                    None => {
                        // The parent is the document. The media has ended.
                        return Ok(false);
                    }
                    Some(parent) if parent.end().is_some() && !self.is_at_parent_end(start) => {
                        return decode_error("mkv: element is longer than its parent");
                    }
                    Some(parent) if parent.element_type() == MkvElement::Cluster => {
                        // The parent was a cluster element. Reset the cluster state.
                        self.current_cluster = None;
                    }
                    _ => (),
                }

                // Ascend to its parent.
                self.iter.pop_element()?;
            }
            Some(child) => {
                match child.element_type() {
                    MkvElement::Unknown => {
                        let (pos, end) = (child.pos(), child.end());
                        return self.pass_unknown(pos, end);
                    }
                    // Cluster element.
                    MkvElement::Cluster => {
                        self.current_cluster =
                            Some(ClusterState { timestamp: None, start: child.data_pos() });

                        // Descend into the cluster.
                        self.iter.push_element()?;
                    }
                    // Children of a cluster element.
                    MkvElement::Timestamp => {
                        // Cluster timestamp element.
                        match self.current_cluster.as_mut() {
                            Some(cc) => {
                                cc.timestamp = self.iter.read_u64()?.map(SegmentTicks::from)
                            }
                            _ => log::warn!("expected to have cluster"),
                        }
                    }
                    block_type @ (MkvElement::SimpleBlock | MkvElement::BlockGroup) => {
                        // Get the current cluster information.
                        let Some(cluster) = self.current_cluster.as_ref()
                        else {
                            log::warn!("expected to have cluster");
                            return Ok(true);
                        };

                        // Get the cluster timestamp.
                        let Some(cluster_ts) = cluster.timestamp
                        else {
                            log::warn!("missing cluster timestamp");
                            return Ok(true);
                        };

                        // Get block data and duration.
                        let (data, duration, padding) = match block_type {
                            MkvElement::SimpleBlock => (self.iter.read_binary()?, None, None),
                            MkvElement::BlockGroup => {
                                let group = self.iter.read_master_element::<BlockGroupElement>()?;
                                (group.data, group.duration, group.discard_padding)
                            }
                            _ => unreachable!(),
                        };

                        // Extract frames.
                        if !extract_frames(
                            &data,
                            duration,
                            cluster_ts,
                            &self.track_states,
                            &mut self.frames,
                        )? {
                            return decode_error("mkv: pts for block is too large");
                        }

                        if let Some(padding) = padding.and_then(SignedMatroskaTicks::unsigned)
                            && let Some(last) = self.frames.back_mut()
                            && let Some(track) = self.track_states.get(&last.track_num)
                        {
                            last.padding = padding.into_track_ticks(track.track_time_base);
                        }
                    }
                    // All other elements.
                    other => {
                        log::debug!("ignored element {other:?}");
                    }
                }
            }
        }

        Ok(true)
    }
}

impl ProbeableFormat<'_> for MkvReader<'_> {
    fn try_probe_new(
        mss: MediaSourceStream<'_>,
        opts: FormatOptions,
    ) -> Result<Box<dyn FormatReader + '_>>
    where
        Self: Sized,
    {
        Ok(Box::new(MkvReader::try_new(mss, opts)?))
    }

    fn probe_data() -> &'static [ProbeFormatData] {
        &[support_format!(
            MKV_FORMAT_INFO,
            &["webm", "mkv"],
            &["video/webm", "video/x-matroska"],
            &[b"\x1A\x45\xDF\xA3"] // Top-level element Ebml element
        )]
    }
}

impl FormatReader for MkvReader<'_> {
    fn format_info(&self) -> &FormatInfo {
        &MKV_FORMAT_INFO
    }

    fn media_info(&self) -> &MediaInfo {
        &self.media_info
    }

    fn attachments(&self) -> &[Attachment] {
        &self.attachments
    }

    fn chapters(&self) -> Option<&ChapterGroup> {
        self.chapters.as_ref()
    }

    fn metadata(&mut self) -> Metadata<'_> {
        self.metadata.metadata()
    }

    fn seek(&mut self, mode: SeekMode, to: SeekTo) -> Result<SeekedTo> {
        // Without a source that can seek there is no way back, not even after a failed seek.
        if self.tracks.is_empty() || !self.iter.is_seekable() {
            return seek_error(SeekErrorKind::Unseekable);
        }

        match to {
            SeekTo::Time { time, track_id } => {
                let track = match track_id {
                    Some(id) => self.tracks.iter().find(|track| track.id == id),
                    None => self.tracks.first(),
                };
                let track = track.ok_or(Error::SeekError(SeekErrorKind::InvalidTrack))?;
                let tb = track.time_base.expect("track always has a timebase");
                let ts = match tb.calc_timestamp(time) {
                    Some(ts) => ts,
                    None => {
                        warn!("seek ts is too large");
                        return seek_error(SeekErrorKind::OutOfRange);
                    }
                };
                let track_id = track.id;
                self.seek_track_by_ts_atomic(mode, track_id, tb, ts)
            }
            SeekTo::Timestamp { ts, track_id } => {
                match self.tracks.iter().find(|t| t.id == track_id) {
                    Some(track) => {
                        let tb = track.time_base.expect("track always has a timebase");
                        self.seek_track_by_ts_atomic(mode, track_id, tb, ts)
                    }
                    None => seek_error(SeekErrorKind::InvalidTrack),
                }
            }
        }
    }

    fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    fn next_packet(&mut self) -> Result<Option<Packet>> {
        loop {
            if let Some(frame) = self.frames.pop_front() {
                let padding = frame.padding.into_dur();
                let packet = PacketBuilder::new()
                    .track_id(frame.track_num)
                    .pts(frame.pts.into_ts())
                    .dur(frame.dur.into_dur().saturating_sub(padding))
                    .trim_end(padding)
                    .data(frame.data);
                return Ok(Some(packet.build()));
            }

            if let Some(pos) = self.damaged_start.take() {
                self.damaged_at = Some(pos);
                return decode_error("mkv: damaged before the first cluster");
            }

            if let Some(pos) = self.damaged_at.take()
                && !self.find_block(pos)?
                && !self.find_cluster(pos)?
            {
                return Ok(None);
            }

            let start = self.next_pos();

            match self.next_element() {
                Ok(true) => (),
                // Reached the end of stream.
                Ok(false) => return Ok(None),
                Err(err) => {
                    // The next call goes on after the damage.
                    let is_damage = match &err {
                        Error::DecodeError(_) => true,
                        Error::IoError(err) => err.kind() == std::io::ErrorKind::UnexpectedEof,
                        _ => false,
                    };
                    self.damaged_at = is_damage.then_some(start);
                    return Err(err);
                }
            }
        }
    }

    fn into_inner<'s>(self: Box<Self>) -> MediaSourceStream<'s>
    where
        Self: 's,
    {
        self.iter.into_inner()
    }
}

/// Get the size of the element that `bytes` start with, if it looks like a block of one of `tracks`.
fn block_size(bytes: &[u8; SCAN_LEN], tracks: &HashMap<u32, TrackState>) -> Option<u64> {
    const SIMPLE_BLOCK: u8 = 0xa3;
    const BLOCK_GROUP: u8 = 0xa0;
    const BLOCK: u8 = 0xa1;

    let mut reader = BufReader::new(bytes);
    let id = reader.read_byte().ok()?;
    if id != SIMPLE_BLOCK && id != BLOCK_GROUP {
        return None;
    }

    let data_size = read_unsigned_vint(&mut reader).ok()?;
    let size = data_size.checked_add(reader.pos())?;
    if id == BLOCK_GROUP && reader.read_byte().ok()? != BLOCK {
        return None;
    }
    let block_size = if id == BLOCK_GROUP { read_unsigned_vint(&mut reader).ok()? } else { data_size };
    let track_num = u32::try_from(read_unsigned_vint(&mut reader).ok()?).ok()?;

    (block_size >= 4 && block_size <= data_size && tracks.contains_key(&track_num)).then_some(size)
}

/// Find the last cue point of a track at or before `ts`. If there is none before it, use the start of the first
/// cluster, because sound that belongs to the first picture can be before the cue point.
fn find_cue(cues: &CuesElement, id: u32, tb: TimeBase, ts: Timestamp, first_cluster: u64) -> Result<Entry> {
    // Convert the timestamp being seeked to for iterating the cue points. If the timestamp is
    // negative, then this is an error because cue points only contain unsigned ticks.
    let ts = SignedTrackTicks::from(ts)
        .try_into_matroska_ticks(tb)
        .ok_or(Error::SeekError(SeekErrorKind::OutOfRange))?;

    // The start of a subtitle has a cue point too, and no keyframe there. So another track's cue
    // points only count if this track has none.
    let is_own = |positions: &&CueTrackPositionsElement| positions.track.get() == u64::from(id);
    let has_own = cues.points.iter().any(|cue_point| cue_point.positions.iter().any(|it| is_own(&it)));

    let mut entry = None;

    for cue_point in &cues.points {
        if cue_point.time > ts && entry.is_some() {
            break;
        }

        let mut positions = cue_point.positions.iter();

        if let Some(positions) = positions.find(|it| !has_own || is_own(it)) {
            let is_start = entry.is_none() && cue_point.time >= ts && first_cluster < positions.cluster_pos;
            entry = Some(Entry {
                // The cue time is in Segment ticks, which are the track time base units in this
                // demuxer, so it is already the actual ts.
                ts: Timestamp::new(cue_point.time.get() as i64),
                cluster_pos: if is_start { first_cluster } else { positions.cluster_pos },
                cluster_rel_pos: positions.cluster_rel_pos.filter(|_| !is_start),
            });
        }
    }

    entry.ok_or(Error::SeekError(SeekErrorKind::OutOfRange))
}

impl Scoreable for MkvReader<'_> {
    fn score(_src: ScopedStream<&mut MediaSourceStream<'_>>) -> Result<Score> {
        Ok(Score::Supported(255))
    }
}

impl ReadEbml for MediaSourceStream<'_> {
    fn len_now(&self) -> Option<u64> {
        self.byte_len()
    }
}

impl From<EbmlError> for Error {
    fn from(value: EbmlError) -> Self {
        // All non-IO EBML errors are mapped to a decode error.
        let msg = match value {
            EbmlError::IoError(err) => return Error::IoError(err),
            EbmlError::InvalidEbmlElementIdLength => "mkv (ebml): invalid ebml element id length",
            EbmlError::InvalidEbmlDataLength => "mkv (ebml): invalid ebml vint length",
            EbmlError::UnknownElement => "mkv (ebml): the element is unknown",
            EbmlError::UnknownElementDataSize => "mkv (ebml): the element data size is unknown",
            EbmlError::UnexpectedElement => "mkv (ebml): encountered an unexpected element",
            EbmlError::UnexpectedElementDataType => {
                "mkv (ebml): unexpected element data type for the operation"
            }
            EbmlError::UnexpectedElementDataSize => {
                "mkv (ebml): unexpected data size for the element's data type"
            }
            EbmlError::NoElement => "mkv (ebml): no current element",
            EbmlError::NoParent => "mkv (ebml): no parent element",
            EbmlError::NotAnAncestor => {
                "mkv (ebml): the element is not an ancestor of the current element"
            }
            EbmlError::Overrun => "mkv (ebml): the element was overrun when read",
            EbmlError::ExpectedMasterElement => "mkv (ebml): expected a master element",
            EbmlError::ExpectedNonMasterElement => "mkv (ebml): expected a non-master element",
            EbmlError::SeekOutOfRange => "mkv (ebml): the seek was out of range",
            EbmlError::BufferTooSmall => "mkv (ebml): the buffer is too small",
            EbmlError::MaximumDepthReached => "mkv (ebml): maximum ebml document depth reached",
            EbmlError::ElementError(err) => err,
        };
        Error::DecodeError(msg)
    }
}
