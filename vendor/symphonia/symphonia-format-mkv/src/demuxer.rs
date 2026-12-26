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
use symphonia_core::errors::{Error, Result, SeekErrorKind, seek_error, unsupported_error};
use symphonia_core::formats::prelude::*;
use symphonia_core::formats::probe::{ProbeFormatData, ProbeableFormat, Score, Scoreable};
use symphonia_core::formats::well_known::FORMAT_ID_MKV;
use symphonia_core::io::*;
use symphonia_core::meta::{Metadata, MetadataLog};
use symphonia_core::support_format;
use symphonia_core::units::TimeBase;

use log::{info, warn};

use crate::codecs::make_track_codec_params;
use crate::ebml::{EbmlElementInfo, EbmlError, EbmlIterator, EbmlSchema, ReadEbml};
use crate::lacing::{BlockHeader, Frame, calculate_block_pts, extract_frames};
use crate::schema::{MkvElement, MkvSchema};
use crate::segment::{
    AttachmentsElement, BlockGroupElement, ChaptersElement, CueTrackPositionsElement, CuesElement,
    EbmlHeaderElement, InfoElement, MatroskaTicks, NonZeroMatroskaTicks, SeekHeadElement,
    SegmentTicks, SignedTrackTicks, TagsElement, TargetTagsMap, TracksElement,
};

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
    /// The clusters found so far by walking the file, in order. Only used without cues.
    walked: Vec<WalkedCluster>,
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

        while let Ok(Some(header)) = it.next_header() {
            match header.element_type() {
                MkvElement::SeekHead => {
                    let seek_head = it.read_master_element::<SeekHeadElement>()?;
                    for element in seek_head.seeks.into_vec() {
                        let element_type = match it.schema().get_element_info(element.id as u32) {
                            Some(info) => info.element_type(),
                            None => continue,
                        };
                        seek_positions.push((element_type, element.position));
                    }
                }
                MkvElement::Tracks => {
                    segment_tracks = Some(it.read_master_element::<TracksElement>()?);
                }
                MkvElement::Info => {
                    info = Some(it.read_master_element::<InfoElement>()?);
                }
                MkvElement::Cues => {
                    cues = Some(it.read_master_element::<CuesElement>()?);
                }
                MkvElement::Tags => {
                    // Multiple tags element per segment allowed.
                    tags.push(it.read_master_element::<TagsElement>()?);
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
                    attachments = Some(it.read_master_element::<AttachmentsElement>()?);
                }
                MkvElement::Chapters => {
                    // Only one chapters element per segment is expected.
                    if chapters.is_some() {
                        log::warn!("unexpected chapters element");
                    }
                    chapters = Some(it.read_master_element::<ChaptersElement>()?);
                }
                other => {
                    log::debug!("top-level scan ignored element {other:?}");
                }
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
                it.seek_to_child(pos)?;

                // Resume iteration.
                let element_type = match it.next_header()? {
                    Some(header) => header.element_type(),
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
                        tags.push(it.read_master_element::<TagsElement>()?);
                    }
                    MkvElement::Cues => {
                        cues = Some(it.read_master_element::<CuesElement>()?);
                    }
                    MkvElement::Attachments => {
                        // Only one attachments element per segment is expected.
                        if attachments.is_some() {
                            log::warn!("unexpected attachments element after meta seek");
                        }
                        attachments = Some(it.read_master_element::<AttachmentsElement>()?);
                    }
                    MkvElement::Chapters => {
                        // Only one chapters element per segment is expected.
                        if chapters.is_some() {
                            log::warn!("unexpected chapters element after meta seek");
                        }
                        chapters = Some(it.read_master_element::<ChaptersElement>()?)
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
            it.seek_to_child(first_cluster)?;
            let _ = it.next_header()?;
        }

        // Descend into the cluster.
        it.push_element()?;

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
        for tag in tags {
            metadata.push(tag.into_metadata(&mut per_target_tags, is_video));
        }

        // Post-process chapters element.
        let chapters = chapters
            .map(|chapters| chapters.into_chapter_group(&mut per_target_tags))
            .unwrap_or(opts.external_data.chapters);

        // Process attachments element.
        let attachments = attachments
            .map(|attachments| attachments.into_attachments(&mut per_target_tags))
            .unwrap_or_default();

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

        Ok(Self {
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
        })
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

        match self.seek_track_by_ts(mode, id, tb, ts) {
            Err(err) => {
                // Restore saved iterator and cluster states.
                self.iter.restore_state(iter_state)?;
                self.current_cluster = cluster_state;
                self.frames = frames;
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
            Some(cues) if !cues.points.is_empty() => find_cue(cues, id, tb, ts)?,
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

        for index in (0..self.walked.len()).rev() {
            let cluster = self.walked[index];

            if cluster.no_keyframe_of != Some(id)
                && self.block_ts(id, cluster.timestamp, 0.into()).is_some_and(|start| start <= ts)
                && let Some(entry) = self.find_keyframe(index, id, ts)?
            {
                return Ok(entry);
            }
        }

        let first = self.walked.first().ok_or(Error::SeekError(SeekErrorKind::Unseekable))?;
        let first_ts = self.block_ts(id, first.timestamp, 0.into()).unwrap_or(ts);

        Ok(Entry { ts: first_ts, cluster_pos: first.pos, cluster_rel_pos: None })
    }

    /// Get the time of a block in the timebase of its track.
    fn block_ts(&self, id: u32, cluster: SegmentTicks, rel_ts: SignedTrackTicks) -> Option<Timestamp> {
        let track = self.track_states.get(&id)?;
        calculate_block_pts(cluster, rel_ts, track).map(|pts| pts.into_ts())
    }

    /// Find clusters from the last known one on, until one starts after `ts` or there are no more.
    ///
    /// Every step moves on in the file, so this ends at the end of the file at the latest. Damage
    /// ends it too, since playback can't go past it either.
    fn walk_clusters(&mut self, id: u32, ts: Timestamp) -> Result<()> {
        let is_past = |reader: &Self, timestamp| reader.block_ts(id, timestamp, 0.into()).is_none_or(|start| start > ts);

        if self.walked.last().is_some_and(|last| is_past(self, last.timestamp)) {
            return Ok(());
        }

        self.iter.pop_elements_upto(MkvElement::Segment)?;
        let segment_pos = self.iter.parent().map_or(0, |segment| segment.data_pos());
        self.iter.seek_to_child(self.walked.last().map_or(self.first_cluster, |last| last.pos))?;

        while let Ok(Some(header)) = self.iter.next_header() {
            if header.element_type() != MkvElement::Cluster {
                continue;
            }

            let pos = header.pos() - segment_pos;
            let has_end = header.end().is_some();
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

                if timestamp.is_some_and(|timestamp| has_end || is_past(self, timestamp)) {
                    break true;
                }
            };

            self.iter.pop_element()?;

            if let Some(timestamp) = timestamp {
                // The walk starts with the last known cluster.
                if self.walked.last().is_none_or(|last| last.pos < pos) {
                    self.walked.push(WalkedCluster { pos, timestamp, no_keyframe_of: None });
                }

                if is_past(self, timestamp) {
                    break;
                }
            }

            if !is_whole {
                break;
            }
        }

        Ok(())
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
        match self.iter.next_header()? {
            None => {
                // The EBML iterator has consumed all child elements at the current level of the
                // document.
                match self.iter.parent() {
                    None => {
                        // The parent is the document. The media has ended.
                        return Ok(false);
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
                        let (data, duration) = match block_type {
                            MkvElement::SimpleBlock => (self.iter.read_binary()?, None),
                            MkvElement::BlockGroup => {
                                let group = self.iter.read_master_element::<BlockGroupElement>()?;
                                (group.data, group.duration)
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
                            warn!("pts for block is too large");
                            return Ok(false);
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
                return Ok(Some(Packet::new(
                    frame.track_num,
                    frame.pts.into_ts(),
                    frame.dur.into_dur(),
                    frame.data,
                )));
            }

            if !self.next_element()? {
                // Reached the end of stream.
                return Ok(None);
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

/// Find the last cue point of a track at or before `ts`.
fn find_cue(cues: &CuesElement, id: u32, tb: TimeBase, ts: Timestamp) -> Result<Entry> {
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
        // Nothing can be read before the first cue point, so start there for an earlier time.
        if cue_point.time > ts && entry.is_some() {
            break;
        }

        let mut positions = cue_point.positions.iter();

        if let Some(positions) = positions.find(|it| !has_own || is_own(it)) {
            entry = Some(Entry {
                // The cue time is in Segment ticks, which are the track time base units in this
                // demuxer, so it is already the actual ts.
                ts: Timestamp::new(cue_point.time.get() as i64),
                cluster_pos: positions.cluster_pos,
                cluster_rel_pos: positions.cluster_rel_pos,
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

impl ReadEbml for MediaSourceStream<'_> {}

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
