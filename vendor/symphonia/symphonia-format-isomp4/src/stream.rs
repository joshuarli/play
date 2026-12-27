// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.
use symphonia_core::errors::{Error, Result, decode_error};

use crate::atoms::{
    Co64Atom, HandlerType, MoofAtom, MoovAtom, StcoAtom, TrafAtom, TrakAtom, stsz::SampleSize,
};

use std::ops::Range;
use std::sync::Arc;

/// Sample data information.
pub struct SampleDataDesc {
    /// The starting byte position within the media data of the group of samples that contains the
    /// sample described.
    pub base_pos: u64,
    /// The offset relative to the base position of the sample described.
    pub offset: Option<u64>,
    /// The size of the sample.
    pub size: u32,
}

/// Timing information for one sample.
pub struct SampleTiming {
    /// The timestamp of the sample.
    pub ts: u64,
    /// The decode timestamp of the sample.
    pub dts: u64,
    /// The duration of the sample.
    pub dur: u32,
    /// Whether the sample is only there because others need it.
    pub is_hidden: bool,
}

pub trait StreamSegment: Send + Sync {
    /// Gets the sequence number of this segment.
    fn sequence_num(&self) -> u32;

    /// Gets the byte position of the atom that this segment is from.
    fn start_pos(&self) -> u64;

    /// Returns `true` if it is known when a track goes on after this segment.
    fn is_placed(&self, track_num: usize) -> bool;

    /// Returns `true` if all tracks end in this segment.
    fn all_tracks_ended(&self) -> bool;

    /// Gets the first and last sample numbers for the track `track_num`.
    fn track_sample_range(&self, track_num: usize) -> Range<u32>;

    /// Gets the first and last sample timestamps for the track `track_num`.
    fn track_ts_range(&self, track_num: usize) -> Range<u64>;

    /// Get the timestamp and duration for the sample indicated by `sample_num` for the track
    /// `track_num`.
    fn sample_timing(&self, track_num: usize, sample_num: u32) -> Result<Option<SampleTiming>>;

    /// Get the sample number of the sample for track `track_num` that is decoded at or before the
    /// timestamp indicated by `ts`, or of the first one if they all are decoded later. Returns
    /// `None` if the timestamp is past the end of the track in this segment.
    fn ts_sample(&self, track_num: usize, ts: u64) -> Result<Option<u32>>;

    /// Get the sample number of the last sample in this segment, at or before `sample_num`, from
    /// which decoding of the track `track_num` can start and that is presented at or before `ts`.
    fn sync_sample(&self, track_num: usize, sample_num: u32, ts: u64) -> Result<Option<u32>>;

    /// Get the byte position of the group of samples containing the sample indicated by
    /// `sample_num` for track `track_num`, and it's size.
    ///
    /// Optionally, the offset of the sample relative to the aforementioned byte position can be
    /// returned.
    fn sample_data(
        &self,
        track_num: usize,
        sample_num: u32,
        get_offset: bool,
    ) -> Result<SampleDataDesc>;

    /// Get the number of the sample entry that the sample belongs to. The first one has the number 1.
    fn sample_desc_index(&self, track_num: usize, sample_num: u32) -> u32;
}

/// Track-to-stream sequencing information.
#[derive(Copy, Clone, Debug, Default)]
struct SequenceInfo {
    /// Whether it is known when the track goes on, which it isn't after a gap until a fragment says so.
    is_placed: bool,
    /// The sample number of the first sample of a track in a fragment.
    first_sample: u32,
    /// The timestamp of the first sample of a track in a fragment.
    first_ts: u64,
    /// The total duration of all samples of a track in a fragment.
    total_sample_duration: u64,
    /// The total sample count of a track in a fragment.
    total_sample_count: u32,
    /// If present in the moof segment, this is the index of the track fragment atom for the track
    /// this sequence information is associated with.
    traf_idx: Option<usize>,
}

/// Where the edit list of a track puts its media.
#[derive(Copy, Clone, Debug, Default)]
pub struct Placement {
    /// How long nothing is presented at the start.
    pub delay: u64,
    /// The media time that is presented first after that.
    pub media_start: i64,
    /// When the sound ends, if the file says that what its encoder added follows.
    pub sound_end: Option<u64>,
    /// The number of the last sample, and how much of it follows the end, if the sample table says so.
    pub filled_sample: Option<(u32, u32)>,
}

impl Placement {
    /// Gets the placement of a track, in the track's time scale. `lead` is how long nothing is
    /// presented at the start of the movie, which is left out.
    pub fn new(moov: &MoovAtom, trak: &TrakAtom, lead: u64) -> Placement {
        let Some((delay, media_start)) = edit_start(moov, trak)
        else {
            return Placement::default();
        };
        let delay = u128::from(delay.saturating_sub(lead))
            * u128::from(trak.mdia.mdhd.timescale.get())
            / u128::from(moov.mvhd.timescale.get());

        Placement { delay: u64::try_from(delay).unwrap_or(0), media_start, sound_end: None, filled_sample: None }
    }

    /// Gets the times that a sample is presented and decoded at, from its decode time in the media
    /// and its composition offset.
    fn present(&self, media_dts: u64, offset: i64) -> (u64, u64) {
        let dts = media_dts.saturating_add(self.delay);
        let ts = i64::try_from(dts)
            .unwrap_or(i64::MAX)
            .saturating_add(offset)
            .saturating_sub(self.media_start)
            .max(0) as u64;
        (ts, dts)
    }

    /// Whether a sample ends before the media that is presented starts. A start after the end of the media is damaged.
    fn is_before_start(&self, media_dts: u64, offset: i64, dur: u32, media_len: u64) -> bool {
        let end = i64::try_from(media_dts).unwrap_or(i64::MAX).saturating_add(offset).saturating_add(i64::from(dur));
        self.media_start > 0 && end <= self.media_start && media_len.checked_add_signed(-self.media_start).is_some_and(|rest| rest > 0)
    }

    /// Gets the decode time in the media of what is presented at `ts`, apart from its composition
    /// offset. Returns `None` if that is before the start of the media.
    fn media_time(&self, ts: u64) -> Option<u64> {
        ts.checked_add_signed(self.media_start)?.checked_sub(self.delay)
    }
}

/// Gets how long nothing is presented at the start of a track, in the movie's time scale, and the
/// media time that is presented first after that.
fn edit_start(moov: &MoovAtom, trak: &TrakAtom) -> Option<(u64, i64)> {
    let (delay, media_start) = trak.edts.as_ref()?.elst.as_ref()?.start()?;

    // A track that starts after the end of the movie, or later than any film goes on, is damaged. The
    // length of a fragmented movie may not be known.
    let end = match moov.mvhd.duration {
        0 => u64::MAX,
        duration => duration,
    };
    let latest = end.min(MAX_DELAY_SECS * u64::from(moov.mvhd.timescale.get()));

    Some((if delay <= latest { delay } else { 0 }, media_start))
}

/// Gets how long no picture or sound is presented at the start of the movie, in its time scale.
pub fn movie_lead(moov: &MoovAtom) -> u64 {
    moov.traks
        .iter()
        .filter(|trak| matches!(trak.mdia.hdlr.handler_type, HandlerType::Sound | HandlerType::Video))
        .map(|trak| edit_start(moov, trak).map_or(0, |(delay, _)| delay))
        .min()
        .unwrap_or(0)
}

/// The longest time that an edit list can put before a track.
const MAX_DELAY_SECS: u64 = 24 * 60 * 60;

/// The longest gap between two fragments. A fragment that starts later than that, or more than a
/// second before the last one ended, belongs to another recording or is damaged.
const MAX_GAP_SECS: u64 = 60 * 60;

/// Get the time at which a fragment of a track starts, where `prev_end` is the end of the last one
/// and `base_time` the time that the fragment states. `origin` is the stated time of the start.
fn fragment_start(base_time: u64, prev_end: u64, timescale: u32, origin: &mut i64) -> u64 {
    let base_time = i64::try_from(base_time).unwrap_or(i64::MAX);
    let start = base_time.saturating_sub(*origin);
    let gap = start.saturating_sub(i64::try_from(prev_end).unwrap_or(i64::MAX));
    let timescale = i64::from(timescale);

    if gap >= -timescale && gap <= timescale.saturating_mul(MAX_GAP_SECS as i64) {
        return u64::try_from(start).unwrap_or(0);
    }

    *origin = base_time.saturating_sub_unsigned(prev_end);
    prev_end
}

/// How much earlier than the other tracks a track's next fragment can start.
pub const MAX_LEAD_SECS: f64 = 60.0;

/// Get the time in seconds at which the first track of a fragment starts, if each of its tracks says so.
pub fn start_time(moof: &MoofAtom, moov: &MoovAtom, origins: &[i64]) -> Option<f64> {
    let mut first: Option<f64> = None;

    for traf in &moof.trafs {
        let track_num = moov.traks.iter().position(|trak| trak.tkhd.id == traf.tfhd.track_id)?;
        let time = i64::try_from(traf.tfdt.as_ref()?.base_media_decode_time).ok()?;
        let time = time.checked_sub(*origins.get(track_num)?)? as f64;
        let time = time / f64::from(moov.traks[track_num].mdia.mdhd.timescale.get());
        first = Some(first.map_or(time, |first| first.min(time)));
    }

    first
}

pub struct MoofSegment {
    moof: MoofAtom,
    moov: Arc<MoovAtom>,
    seq: Vec<SequenceInfo>,
    placements: Arc<[Placement]>,
}

impl MoofSegment {
    /// Instantiate a new segment from a `MoofAtom`. `origins` has the time of each track that the
    /// fragments state for the start of the stream. `is_after_gap` says that the fragments after `prev` were passed
    /// over.
    pub fn new(
        moof: MoofAtom,
        moov: Arc<MoovAtom>,
        prev: &dyn StreamSegment,
        is_after_gap: bool,
        placements: Arc<[Placement]>,
        origins: &mut [i64],
    ) -> Result<MoofSegment> {
        let mvex = moov.mvex.as_ref().expect("mvex atom present");
        let start = is_after_gap.then(|| start_time(&moof, &moov, origins)).flatten();

        let mut seq = Vec::with_capacity(mvex.trexs.len());

        // Calculate the sequence information for each track, even if not present in the fragment.
        for (track_num, trex) in mvex.trexs.iter().enumerate() {
            let mut info = SequenceInfo {
                first_sample: prev.track_sample_range(track_num).end,
                first_ts: prev.track_ts_range(track_num).end,
                is_placed: prev.is_placed(track_num),
                ..Default::default()
            };

            // The next fragment of a track can start a bit before this one, and says when.
            if let (Some(start), Some(trak)) = (start, moov.traks.get(track_num)) {
                let start = (start - MAX_LEAD_SECS).max(0.0);
                info.first_ts = (start * f64::from(trak.mdia.mdhd.timescale.get())) as u64;
                info.is_placed = false;
            }

            // Find the track fragment for the track.
            for (traf_idx, traf) in moof.trafs.iter().enumerate() {
                if trex.track_id != traf.tfhd.track_id {
                    continue;
                }

                // Calculate the total duration of all runs in the fragment for the track.
                let default_dur =
                    traf.tfhd.default_sample_duration.unwrap_or(trex.default_sample_duration);

                for trun in traf.truns.iter() {
                    info.total_sample_duration = info
                        .total_sample_duration
                        .checked_add(trun.total_duration(default_dur))
                        .ok_or(Error::DecodeError("isomp4: fragment duration overflow"))?;
                }

                info.total_sample_count = traf.total_sample_count;
                info.traf_idx = Some(traf_idx);

                if let (Some(tfdt), Some(trak), Some(origin)) =
                    (&traf.tfdt, moov.traks.get(track_num), origins.get_mut(track_num))
                {
                    let timescale = trak.mdia.mdhd.timescale.get();
                    let base_time = tfdt.base_media_decode_time;
                    info.first_ts = if info.is_placed {
                        fragment_start(base_time, info.first_ts, timescale, origin)
                    }
                    else {
                        base_time.saturating_sub_signed(*origin)
                    };
                    info.is_placed = true;
                }
            }

            // The sample numbers and timestamps in this segment can then be added up unchecked.
            if info.first_sample.checked_add(info.total_sample_count).is_none()
                || info.first_ts.checked_add(info.total_sample_duration).is_none()
            {
                return decode_error("isomp4: fragment sample range overflow");
            }

            seq.push(info);
        }

        Ok(MoofSegment { moof, moov, seq, placements })
    }

    /// Try to get the Track Fragment atom associated with the track identified by `track_num`.
    fn try_get_traf(&self, track_num: usize) -> Option<&TrafAtom> {
        debug_assert!(track_num < self.seq.len());
        self.seq[track_num].traf_idx.map(|idx| &self.moof.trafs[idx])
    }
}

impl StreamSegment for MoofSegment {
    fn sequence_num(&self) -> u32 {
        self.moof.mfhd.sequence_number
    }

    fn start_pos(&self) -> u64 {
        self.moof.moof_base_pos
    }

    fn is_placed(&self, track_num: usize) -> bool {
        self.seq[track_num].is_placed
    }

    fn all_tracks_ended(&self) -> bool {
        // The end of a fragmented MP4 can only be detected by an EOF.
        false
    }

    fn sample_timing(&self, track_num: usize, sample_num: u32) -> Result<Option<SampleTiming>> {
        // Get the track fragment associated with track_num.
        let traf = match self.try_get_traf(track_num) {
            Some(traf) => traf,
            None => return Ok(None),
        };

        let Some(mut sample_num_rel) = sample_num.checked_sub(self.seq[track_num].first_sample)
        else {
            return Ok(None);
        };
        let mut trun_ts_offset = self.seq[track_num].first_ts;

        let mvex = match self.moov.mvex.as_ref() {
            Some(v) => v,
            None => return decode_error("isomp4: fragmented stream missing mvex atom"),
        };
        let default_dur = traf
            .tfhd
            .default_sample_duration
            .unwrap_or(mvex.trexs[track_num].default_sample_duration);

        for trun in traf.truns.iter() {
            // If the sample is contained within the this track run, get the timing of of the
            // sample.
            if sample_num_rel < trun.sample_count {
                let (dts, dur) = trun.sample_timing(sample_num_rel, default_dur);
                let offset = i64::from(trun.composition_offset(sample_num_rel));
                let (ts, dts) = self.placements[track_num].present(trun_ts_offset + dts, offset);
                return Ok(Some(SampleTiming { ts, dts, dur, is_hidden: false }));
            }

            let trun_dur = trun.total_duration(default_dur);

            sample_num_rel -= trun.sample_count;
            trun_ts_offset += trun_dur;
        }

        Ok(None)
    }

    fn ts_sample(&self, track_num: usize, ts: u64) -> Result<Option<u32>> {
        // Get the track fragment associated with track_num.
        let traf = match self.try_get_traf(track_num) {
            Some(traf) => traf,
            None => return Ok(None),
        };

        let mut sample_num = self.seq[track_num].first_sample;
        let mut ts_accum = self.seq[track_num].first_ts;

        let ts = match self.placements[track_num].media_time(ts) {
            Some(ts) if ts >= ts_accum => ts,
            _ => return Ok((self.seq[track_num].total_sample_count > 0).then_some(sample_num)),
        };

        let mvex = match self.moov.mvex.as_ref() {
            Some(v) => v,
            None => return decode_error("isomp4: fragmented stream missing mvex atom"),
        };
        let default_dur = traf
            .tfhd
            .default_sample_duration
            .unwrap_or(mvex.trexs[track_num].default_sample_duration);

        for trun in traf.truns.iter() {
            // Get the total duration of this track run.
            let trun_dur = trun.total_duration(default_dur);

            // If the timestamp after the track run is greater than the desired timestamp, then the
            // desired sample must be in this run of samples.
            if ts_accum + trun_dur > ts {
                sample_num += trun.ts_sample(ts - ts_accum, default_dur);
                return Ok(Some(sample_num));
            }

            sample_num += trun.sample_count;
            ts_accum += trun_dur;
        }

        Ok(None)
    }

    fn sync_sample(&self, track_num: usize, sample_num: u32, ts: u64) -> Result<Option<u32>> {
        let Some(traf) = self.try_get_traf(track_num)
        else {
            return Ok(None);
        };

        let default_flags = match (traf.tfhd.default_sample_flags, self.moov.mvex.as_ref()) {
            (Some(flags), _) => flags,
            (None, Some(mvex)) => mvex.trexs[track_num].default_sample_flags,
            _ => return decode_error("isomp4: fragmented stream missing mvex atom"),
        };

        // Track runs, in order, with the number of their first sample.
        let mut runs = Vec::with_capacity(traf.truns.len());
        let mut first_sample = self.seq[track_num].first_sample;

        for trun in traf.truns.iter() {
            runs.push((first_sample, trun));
            first_sample += trun.sample_count;
        }

        // Search from the requested sample backwards.
        for (first_sample, trun) in runs.into_iter().rev() {
            let Some(last) = sample_num.checked_sub(first_sample)
            else {
                continue;
            };

            let count = trun.sync_candidates(default_flags).min(last.saturating_add(1));
            let sync_samples = (0..count)
                .rev()
                .filter(|num| trun.is_sync_sample(*num, default_flags))
                .map(|num| first_sample + num);

            if let Some(sample_num) = first_presented_by(self, track_num, sync_samples, ts)? {
                return Ok(Some(sample_num));
            }
        }

        Ok(None)
    }

    fn sample_data(
        &self,
        track_num: usize,
        sample_num: u32,
        get_offset: bool,
    ) -> Result<SampleDataDesc> {
        // Get the track fragment associated with track_num.
        let traf = match self.try_get_traf(track_num) {
            Some(t) => t,
            None => return decode_error("isomp4: no track fragment for track"),
        };

        // If an explicit anchor-point is set, then use that for the position, otherwise use the
        // first-byte of the enclosing moof atom.
        let traf_base_pos = match traf.tfhd.base_data_offset {
            Some(pos) => pos,
            _ => self.moof.moof_base_pos,
        };

        let mut sample_num_rel = sample_num
            .checked_sub(self.seq[track_num].first_sample)
            .ok_or(Error::DecodeError("isomp4: invalid sample index"))?;
        let mut trun_offset = traf_base_pos;

        let mvex = match self.moov.mvex.as_ref() {
            Some(v) => v,
            None => return decode_error("isomp4: fragmented stream missing mvex atom"),
        };
        let default_size =
            traf.tfhd.default_sample_size.unwrap_or(mvex.trexs[track_num].default_sample_size);

        for trun in traf.truns.iter() {
            // If a data offset is present for this track fragment run, then calculate the new base
            // position for the run. When a data offset is not present, do nothing because this run
            // follows the previous run.
            if let Some(offset) = trun.data_offset {
                // The offset for the run is relative to the anchor-point defined in the track
                // fragment header.
                trun_offset = traf_base_pos
                    .checked_add_signed(i64::from(offset))
                    .ok_or(Error::DecodeError("isomp4: track run outside of the stream"))?;
            }

            if sample_num_rel < trun.sample_count {
                let (offset, size) = if get_offset {
                    // Get the size and offset of the sample.
                    let (offset, size) = trun.sample_offset(sample_num_rel, default_size);
                    (Some(offset), size)
                }
                else {
                    // Just get the size of the sample.
                    let size = trun.sample_size(sample_num_rel, default_size);
                    (None, size)
                };

                return Ok(SampleDataDesc { base_pos: trun_offset, size, offset });
            }

            // Get the total size of the track fragment run.
            let trun_size = trun.total_size(default_size);

            sample_num_rel -= trun.sample_count;
            trun_offset = trun_offset
                .checked_add(trun_size)
                .ok_or(Error::DecodeError("isomp4: track run outside of the stream"))?;
        }

        decode_error("isomp4: invalid sample index")
    }

    fn sample_desc_index(&self, track_num: usize, _sample_num: u32) -> u32 {
        let stated = self.try_get_traf(track_num).and_then(|traf| traf.tfhd.sample_desc_idx);
        let trex = self.moov.mvex.as_ref().and_then(|mvex| mvex.trexs.get(track_num));
        stated.or(trex.map(|trex| trex.default_sample_desc_idx)).unwrap_or(1)
    }

    fn track_sample_range(&self, track_num: usize) -> Range<u32> {
        debug_assert!(track_num < self.seq.len());

        let track = &self.seq[track_num];
        track.first_sample..track.first_sample + track.total_sample_count
    }

    fn track_ts_range(&self, track_num: usize) -> Range<u64> {
        debug_assert!(track_num < self.seq.len());

        let track = &self.seq[track_num];
        track.first_ts..track.first_ts + track.total_sample_duration
    }
}

/// Get the first of `sample_nums` that is presented at or before `ts`.
fn first_presented_by<S: StreamSegment>(
    seg: &S,
    track_num: usize,
    sample_nums: impl Iterator<Item = u32>,
    ts: u64,
) -> Result<Option<u32>> {
    for sample_num in sample_nums {
        if seg.sample_timing(track_num, sample_num)?.is_some_and(|timing| timing.ts <= ts) {
            return Ok(Some(sample_num));
        }
    }

    Ok(None)
}

fn get_chunk_offset(
    stco: &Option<StcoAtom>,
    co64: &Option<Co64Atom>,
    chunk: usize,
) -> Result<Option<u64>> {
    // Get the offset from either the stco or co64 atoms.
    if let Some(stco) = stco.as_ref() {
        // 32-bit offset
        if let Some(offset) = stco.chunk_offsets.get(chunk) {
            Ok(Some(u64::from(*offset)))
        }
        else {
            decode_error("isomp4: missing stco entry")
        }
    }
    else if let Some(co64) = co64.as_ref() {
        // 64-bit offset
        if let Some(offset) = co64.chunk_offsets.get(chunk) {
            Ok(Some(*offset))
        }
        else {
            decode_error("isomp4: missing co64 entry")
        }
    }
    else {
        // This should never happen because it is mandatory to have either a stco or co64 atom.
        decode_error("isomp4: missing stco or co64 atom")
    }
}

pub struct MoovSegment {
    moov: Arc<MoovAtom>,
    placements: Arc<[Placement]>,
}

impl MoovSegment {
    /// Instantiate a segment from the provide moov atom.
    pub fn new(moov: Arc<MoovAtom>, placements: Arc<[Placement]>) -> MoovSegment {
        MoovSegment { moov, placements }
    }
}

impl StreamSegment for MoovSegment {
    fn sequence_num(&self) -> u32 {
        // The segment defined by the moov atom is always 0.
        0
    }

    fn start_pos(&self) -> u64 {
        0
    }

    fn is_placed(&self, _track_num: usize) -> bool {
        true
    }

    fn all_tracks_ended(&self) -> bool {
        // The end of a fragmented MP4 can only be detected by an EOF.
        if self.moov.is_fragmented() {
            return false;
        }

        // If a track does not end in this segment, then this cannot be the last segment.
        for trak in &self.moov.traks {
            if trak.mdia.minf.stbl.stts.total_duration < trak.mdia.mdhd.duration {
                return false;
            }
        }

        true
    }

    fn sample_timing(&self, track_num: usize, sample_num: u32) -> Result<Option<SampleTiming>> {
        // Get the trak atom associated with track_num.
        debug_assert!(track_num < self.moov.traks.len());

        let trak = &self.moov.traks[track_num];

        // A damaged file can have times for more samples than there are.
        if sample_num >= trak.mdia.minf.stbl.stsz.sample_count {
            return Ok(None);
        }

        // Find the sample timing. Note, complexity of O(N).
        let timing = trak.mdia.minf.stbl.stts.find_timing_for_sample(sample_num);

        if let Some((dts, dur)) = timing {
            let stbl = &trak.mdia.minf.stbl;
            let offset = stbl
                .ctts
                .as_ref()
                .map_or(0, |ctts| ctts.find_offset_for_sample(sample_num));
            let placement = &self.placements[track_num];
            let is_hidden = stbl.hidden.binary_search(&sample_num).is_ok()
                || placement.is_before_start(dts, offset, dur, stbl.stts.total_duration);
            let (ts, dts) = placement.present(dts, offset);
            Ok(Some(SampleTiming { ts, dts, dur, is_hidden }))
        } else {
            Ok(None)
        }
    }

    fn ts_sample(&self, track_num: usize, ts: u64) -> Result<Option<u32>> {
        // Get the trak atom associated with track_num.
        debug_assert!(track_num < self.moov.traks.len());

        let trak = &self.moov.traks[track_num];

        let Some(ts) = self.placements[track_num].media_time(ts)
        else {
            return Ok((!self.track_sample_range(track_num).is_empty()).then_some(0));
        };

        // Find the sample timestamp. Note, complexity of O(N).
        Ok(trak.mdia.minf.stbl.stts.find_sample_for_timestamp(ts))
    }

    fn sync_sample(&self, track_num: usize, sample_num: u32, ts: u64) -> Result<Option<u32>> {
        debug_assert!(track_num < self.moov.traks.len());

        match &self.moov.traks[track_num].mdia.minf.stbl.stss {
            Some(stss) => {
                let count = stss.sample_nums.partition_point(|num| *num <= sample_num);
                first_presented_by(self, track_num, stss.sample_nums[..count].iter().rev().copied(), ts)
            }
            // Without the atom, decoding can start from any sample.
            None => {
                let range = self.track_sample_range(track_num);
                Ok(range.contains(&sample_num).then_some(sample_num))
            }
        }
    }

    fn sample_data(
        &self,
        track_num: usize,
        sample_num: u32,
        get_offset: bool,
    ) -> Result<SampleDataDesc> {
        // Get the trak atom associated with track_num.
        debug_assert!(track_num < self.moov.traks.len());

        let trak = &self.moov.traks[track_num];

        // Get the constituent tables.
        let stsz = &trak.mdia.minf.stbl.stsz;
        let stsc = &trak.mdia.minf.stbl.stsc;
        let stco = &trak.mdia.minf.stbl.stco;
        let co64 = &trak.mdia.minf.stbl.co64;

        // Find the sample-to-chunk mapping. Note, complexity of O(log N).
        let group = stsc
            .find_entry_for_sample(sample_num)
            .ok_or(Error::DecodeError("invalid sample index"))?;

        // Index of the sample relative to the chunk group.
        let sample_in_group = sample_num - group.first_sample;

        // Index of the chunk containing the sample relative to the chunk group.
        let chunk_in_group = sample_in_group / group.samples_per_chunk;

        // Index of the chunk containing the sample relative to the entire stream.
        let chunk_in_stream = group
            .first_chunk
            .checked_add(chunk_in_group)
            .ok_or(Error::DecodeError("isomp4: invalid chunk index"))?;

        // Get the byte position of the first sample of the chunk containing the sample.
        let base_pos = match get_chunk_offset(stco, co64, chunk_in_stream as usize)? {
            Some(pos) => pos,
            None => return decode_error("isomp4: chunk offset not found"),
        };

        // Determine the absolute sample byte position if requested by calculating the offset of
        // the sample from the base position of the chunk.
        let offset = if get_offset {
            // Index of the sample relative to the chunk containing the sample.
            let sample_in_chunk = sample_in_group - (chunk_in_group * group.samples_per_chunk);

            // Calculat the byte offset of the sample relative to the chunk containing it.
            let offset = match stsz.sample_sizes {
                SampleSize::Constant(size) => {
                    // Constant size samples can be calculated directly.
                    u64::from(sample_in_chunk) * u64::from(size)
                }
                SampleSize::Variable(ref entries) => {
                    // For variable size samples, sum the sizes of all the samples preceeding the
                    // desired sample in the chunk.
                    let chunk_first_sample = (sample_num - sample_in_chunk) as usize;

                    if let Some(samples) = entries.get(chunk_first_sample..sample_num as usize) {
                        samples.iter().map(|&size| u64::from(size)).sum()
                    }
                    else {
                        return decode_error("isomp4: missing one or more stsz entries");
                    }
                }
            };

            Some(offset)
        }
        else {
            None
        };

        // Get the size in bytes of the sample.
        let size = match stsz.sample_sizes {
            SampleSize::Constant(size) => size,
            SampleSize::Variable(ref entries) => {
                if let Some(size) = entries.get(sample_num as usize) {
                    *size
                }
                else {
                    return decode_error("isomp4: missing stsz entry");
                }
            }
        };

        Ok(SampleDataDesc { base_pos, size, offset })
    }

    fn sample_desc_index(&self, track_num: usize, sample_num: u32) -> u32 {
        self.moov.traks[track_num].mdia.minf.stbl.stsc.sample_desc_index(sample_num)
    }

    fn track_sample_range(&self, track_num: usize) -> Range<u32> {
        debug_assert!(track_num < self.moov.traks.len());

        0..self.moov.traks[track_num].mdia.minf.stbl.stsz.sample_count
    }

    fn track_ts_range(&self, track_num: usize) -> Range<u64> {
        debug_assert!(track_num < self.moov.traks.len());

        0..self.moov.traks[track_num].mdia.minf.stbl.stts.total_duration
    }
}
