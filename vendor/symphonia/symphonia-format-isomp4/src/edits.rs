// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Films that were cut without coding them anew.
//!
//! Their edit lists have several parts of the media, or leave out its end. The sample tables are written anew here, with
//! the samples of each part one after the other, so that everything else can go by a single edit.

use std::ops::Range;

use crate::atoms::ctts::{CttsAtom, SampleOffsetEntry};
use crate::atoms::elst::ElstEntry;
use crate::atoms::stsc::{StscAtom, StscEntry};
use crate::atoms::stss::StssAtom;
use crate::atoms::stsz::SampleSize;
use crate::atoms::stts::{SampleDurationEntry, SttsAtom};
use crate::atoms::{Co64Atom, HandlerType, MoovAtom, StblAtom, TrakAtom};

/// The most parts of a film.
const MAX_PARTS: usize = 1000;

/// How many more samples the parts of a track can have together than the track has. With more, a small damaged file could
/// take a lot of memory.
const MAX_REPEATS: u64 = 100_000;

/// The longest rest of the media after the end that is still played, in parts of a second. An encoder adds as much.
const MAX_REST: u64 = 8;

/// A part of the media, in the time scale of its track.
struct Part {
    /// When it is presented, from the start of the first part on.
    start: u64,
    media: Range<i64>,
}

impl Part {
    fn len(&self) -> i64 {
        self.media.end - self.media.start
    }
}

/// Writes the sample tables of a cut film anew. Nothing changes if that isn't possible for all pictures and sound.
pub fn apply(moov: &mut MoovAtom) {
    if moov.is_fragmented() {
        return;
    }
    let movie_timescale = moov.mvhd.timescale.get();
    let plans: Vec<_> = moov.traks.iter().map(|trak| parts(trak, movie_timescale)).collect();

    let is_cut = plans.iter().zip(&moov.traks).any(|(plan, trak)| {
        let stbl = &trak.mdia.minf.stbl;
        let rest = |parts: &[Part]| {
            let end = parts.last().map_or(0, |part| part.media.end);
            stbl.stts.total_duration.saturating_sub_signed(end) > u64::from(trak.mdia.mdhd.timescale.get()) / MAX_REST
        };
        is_played(trak) && plan.as_ref().is_some_and(|(_, parts)| parts.len() > 1 || rest(parts))
    });
    if !is_cut {
        return;
    }

    let mut done = Vec::new();
    for (plan, trak) in plans.into_iter().zip(&moov.traks) {
        let new = match &plan {
            // Without an edit list, all of the media is presented.
            None if trak.edts.as_ref().is_none_or(|edts| edts.elst.is_none()) => continue,
            None => None,
            Some((delay, parts)) => new_tables(trak, parts).map(|new| (trak.tkhd.id, *delay, new)),
        };
        match new {
            Some(new) => done.push(new),
            None if is_played(trak) => return,
            None => (),
        }
    }

    for (id, delay, new) in done {
        let Some(trak) = moov.traks.iter_mut().find(|trak| trak.tkhd.id == id)
        else {
            continue;
        };
        let timescale = u64::from(trak.mdia.mdhd.timescale.get());
        let segment_duration = new.presented * u64::from(movie_timescale) / timescale;
        if let Some(elst) = trak.edts.as_mut().and_then(|edts| edts.elst.as_mut()) {
            let entry = |segment_duration, media_time| ElstEntry {
                segment_duration,
                media_time,
                media_rate_int: 1,
                media_rate_frac: 0,
            };
            elst.entries.clear();
            if delay > 0 {
                elst.entries.push(entry(delay, -1));
            }
            elst.entries.push(entry(segment_duration, new.media_start));
        }
        trak.mdia.mdhd.duration = new.stts.total_duration;
        let stbl = &mut trak.mdia.minf.stbl;
        stbl.stsz.sample_count = new.count;
        stbl.stsz.sample_sizes = new.sizes;
        stbl.stts = new.stts;
        stbl.ctts = new.ctts;
        stbl.stss = new.stss;
        stbl.stsc = new.stsc;
        stbl.stco = None;
        stbl.co64 = Some(new.co64);
        stbl.hidden = new.hidden;
        stbl.after_cuts = new.after_cuts;
    }
}

fn is_played(trak: &TrakAtom) -> bool {
    matches!(trak.mdia.hdlr.handler_type, HandlerType::Sound | HandlerType::Video)
}

/// Gets how long nothing is presented at the start, in the movie's time scale, and the parts after that. Returns `None`
/// if there are none, or if one isn't presented at its normal rate.
fn parts(trak: &TrakAtom, movie_timescale: u32) -> Option<(u64, Vec<Part>)> {
    let entries = &trak.edts.as_ref()?.elst.as_ref()?.entries;
    let first = entries.iter().position(|entry| entry.media_time >= 0)?;
    let delay = entries[..first].iter().try_fold(0u64, |sum, entry| sum.checked_add(entry.segment_duration))?;
    let timescale = u128::from(trak.mdia.mdhd.timescale.get());
    let media_len = i64::try_from(trak.mdia.minf.stbl.stts.total_duration).ok()?;
    let scaled = |time: u64| u64::try_from(u128::from(time) * timescale / u128::from(movie_timescale)).ok();

    let (mut time, mut parts) = (0u64, Vec::new());
    for entry in &entries[first..] {
        let start = scaled(time)?;
        time = time.checked_add(entry.segment_duration)?;
        // Nothing is presented for a while.
        if entry.media_time == -1 {
            continue;
        }
        if entry.media_time < 0 || (entry.media_rate_int, entry.media_rate_frac) != (1, 0) {
            return None;
        }
        // The length isn't known while a film is recorded.
        let end = match i64::try_from(scaled(time)? - start).ok()? {
            0 => media_len,
            len => entry.media_time.checked_add(len)?,
        };
        if parts.len() == MAX_PARTS {
            return None;
        }
        if end > entry.media_time {
            parts.push(Part { start, media: entry.media_time..end });
        }
    }
    (!parts.is_empty()).then_some((delay, parts))
}

struct Tables {
    count: u32,
    media_start: i64,
    /// How long the track is after `media_start`.
    presented: u64,
    sizes: SampleSize,
    stts: SttsAtom,
    ctts: Option<CttsAtom>,
    stss: Option<StssAtom>,
    stsc: StscAtom,
    co64: Co64Atom,
    hidden: Vec<u32>,
    after_cuts: Vec<u32>,
}

fn new_tables(trak: &TrakAtom, parts: &[Part]) -> Option<Tables> {
    let stbl = &trak.mdia.minf.stbl;
    let end = parts.iter().map(|part| part.start.saturating_add_signed(part.len())).max()?;
    let is_sound = trak.mdia.hdlr.handler_type == HandlerType::Sound;

    let Plan { runs, media_start, stts, ctts, hidden, after_cuts } =
        if is_sound { sound(stbl, parts)? } else { pictures(stbl, parts, end)? };

    let count = runs.iter().try_fold(0u32, |sum, run| sum.checked_add(run.end - run.start))?;
    let sizes = match &stbl.stsz.sample_sizes {
        SampleSize::Constant(size) => SampleSize::Constant(*size),
        SampleSize::Variable(sizes) => {
            let mut new = Vec::with_capacity(count as usize);
            for run in &runs {
                new.extend_from_slice(sizes.get(run.start as usize..run.end as usize)?);
            }
            SampleSize::Variable(new)
        }
    };
    let stss = stbl.stss.as_ref().map(|stss| {
        let (mut sample_nums, mut first) = (Vec::new(), 0);
        for run in &runs {
            let from = stss.sample_nums.partition_point(|num| *num < run.start);
            let to = stss.sample_nums.partition_point(|num| *num < run.end);
            sample_nums.extend(stss.sample_nums[from..to.max(from)].iter().map(|num| num - run.start + first));
            first += run.end - run.start;
        }
        StssAtom { sample_nums }
    });
    let (stsc, co64) = chunks(stbl, &runs)?;

    Some(Tables { count, media_start, presented: end, sizes, stts, ctts, stss, stsc, co64, hidden, after_cuts })
}

struct Plan {
    /// The samples to read.
    runs: Vec<Range<u32>>,
    media_start: i64,
    stts: SttsAtom,
    ctts: Option<CttsAtom>,
    /// The numbers of those that aren't presented, and of those that follow a cut.
    hidden: Vec<u32>,
    after_cuts: Vec<u32>,
}

/// Sound can only be cut between two samples, which last some hundredths of a second. The next part starts with the one
/// that is nearest to the right time, so that a film with many cuts stays in time.
fn sound(stbl: &StblAtom, parts: &[Part]) -> Option<Plan> {
    let count = stbl.stsz.sample_count;
    let time_of = |num: u32| Some(i64::try_from(stbl.stts.find_timing_for_sample(num)?.0).ok()?);
    // The sample that is presented at a time, and the end of the media.
    let sample_at = |time: i64| {
        let time = u64::try_from(time).unwrap_or(0);
        stbl.stts.find_sample_for_timestamp(time).map_or(count, |num| num.min(count))
    };
    let nearest = |time: i64| -> Option<u32> {
        let num = sample_at(time);
        let Some((start, len)) = stbl.stts.find_timing_for_sample(num).filter(|_| num < count)
        else {
            return Some(count);
        };
        Some(num + u32::from(time.saturating_sub_unsigned(start) * 2 >= i64::from(len)))
    };

    let mut runs: Vec<Range<u32>> = Vec::new();
    let mut stts = Durations::default();
    let mut media_start = 0;
    let mut left = u64::from(count) + MAX_REPEATS;
    for (num, part) in parts.iter().enumerate() {
        let start = i64::try_from(part.start).ok()?;
        let first = if num == 0 {
            // The decoder needs the sample before.
            let first = sample_at(part.media.start).saturating_sub(1);
            media_start = part.media.start.checked_sub(time_of(first).unwrap_or(0))?;
            first
        }
        else {
            // Nothing may be presented before this part.
            let gap = start.checked_add(media_start)?.checked_sub(stts.total()?)?;
            stts.lengthen_last(gap);
            nearest(part.media.start.checked_add(stts.total()? - media_start - start)?)?
        };
        let media_end = part.media.end;
        let last = if num + 1 == parts.len() {
            // The rest of the last sample is taken off when it is read.
            let last = sample_at(media_end - 1);
            last + u32::from(last < count)
        }
        else {
            nearest(media_end)?
        };
        if last > first {
            left = left.checked_sub(u64::from(last - first))?;
            stts.extend(&stbl.stts, first..last)?;
            runs.push(first..last);
        }
    }
    Some(Plan { runs, media_start, stts: stts.finish()?, ctts: None, hidden: Vec::new(), after_cuts: Vec::new() })
}

/// The pictures of each part, and the others that they need. These get the time of the next one that is presented.
fn pictures(stbl: &StblAtom, parts: &[Part], end: u64) -> Option<Plan> {
    // Pictures don't all have the same size. A count without sizes could be any number.
    let SampleSize::Variable(sizes) = &stbl.stsz.sample_sizes
    else {
        return None;
    };
    let count = sizes.len();
    let mut times = Vec::with_capacity(count);
    let mut time = 0i64;
    for entry in &stbl.stts.entries {
        for _ in 0..(entry.sample_count as usize).min(count - times.len()) {
            times.push((time, i64::from(entry.sample_delta)));
            time = time.checked_add(i64::from(entry.sample_delta))?;
        }
    }
    // A damaged table can have fewer times than there are samples.
    let count = times.len();
    let mut offsets = Vec::with_capacity(count);
    for entry in stbl.ctts.iter().flat_map(|ctts| &ctts.entries) {
        let more = (entry.sample_count as usize).min(count - offsets.len());
        offsets.resize(offsets.len() + more, entry.sample_offset);
    }
    offsets.resize(count, 0);
    let (least, most) = (*offsets.iter().min()?, *offsets.iter().max()?);
    let shown = |num: usize| times[num].0.saturating_add(offsets[num]);

    let (mut runs, mut presented): (Vec<Range<u32>>, Vec<(u64, i64)>) = (Vec::new(), Vec::new());
    let (mut hidden, mut after_cuts) = (Vec::new(), Vec::new());
    let mut left = count as u64 + MAX_REPEATS;
    for part in parts {
        let is_in = |num: &usize| {
            let start = shown(*num);
            start < part.media.end && start.saturating_add(times[*num].1.max(1)) > part.media.start
        };
        let from = times.partition_point(|(time, len)| time.saturating_add(*len).saturating_add(most) < part.media.start);
        let to = times.partition_point(|(time, _)| time.saturating_add(least) < part.media.end);
        left = left.checked_sub(to.saturating_sub(from) as u64)?;
        let Some(first) = (from..to).find(is_in)
        else {
            continue;
        };
        let last = (from..to).rev().find(is_in)?;
        let first = match &stbl.stss {
            Some(stss) => {
                let known = stss.sample_nums.partition_point(|num| *num as usize <= first);
                let mut starts = stss.sample_nums[..known].iter().rev().map(|num| *num as usize);
                let before = starts.clone().next();
                starts.find(|num| shown(*num) <= part.media.start).or(before).unwrap_or(first)
            }
            None => first,
        };
        left = left.checked_sub(from.saturating_sub(first) as u64)?;
        // Pictures that are presented before a keyframe but come after it can need others from before it. Nothing after
        // them needs them.
        let next = (first + 1..=last).find(|num| is_in(num) || shown(*num) > shown(first)).unwrap_or(first + 1);
        runs.push(first as u32..first as u32 + 1);
        runs.push(next as u32..last as u32 + 1);
        if !presented.is_empty() {
            after_cuts.push(presented.len() as u32);
        }
        let nums = || std::iter::once(first).chain(next..=last);
        let place = |time: i64| {
            part.start.saturating_add_signed((time.max(part.media.start) - part.media.start).min(part.len()))
        };
        let before = presented.len();
        hidden.extend(nums().zip(before..).filter(|(num, _)| !is_in(num)).map(|(_, new)| new as u32));
        presented.extend(nums().map(|num| {
            let decoded = place(times[num].0);
            (decoded, place(shown(num)) as i64 - decoded as i64)
        }));
    }

    let mut stts = Durations::default();
    let mut ctts = CttsAtom { entries: Vec::new() };
    let ends = presented.iter().skip(1).map(|(time, _)| *time).chain([end]);
    for ((time, offset), next) in presented.iter().zip(ends) {
        stts.push(1, u32::try_from(next.checked_sub(*time)?).ok()?)?;
        match ctts.entries.last_mut() {
            Some(last) if last.sample_offset == *offset => last.sample_count += 1,
            _ => ctts.entries.push(SampleOffsetEntry { sample_count: 1, sample_offset: *offset }),
        }
    }
    Some(Plan { runs, media_start: 0, stts: stts.finish()?, ctts: Some(ctts), hidden, after_cuts })
}

/// Where the samples are in the file: the part of each chunk that belongs to a run is a chunk.
fn chunks(stbl: &StblAtom, runs: &[Range<u32>]) -> Option<(StscAtom, Co64Atom)> {
    let offset_of = |chunk: u32| match (&stbl.stco, &stbl.co64) {
        (Some(stco), _) => stco.chunk_offsets.get(chunk as usize).map(|offset| u64::from(*offset)),
        (None, Some(co64)) => co64.chunk_offsets.get(chunk as usize).copied(),
        _ => None,
    };
    let len_of = |samples: Range<u32>| match &stbl.stsz.sample_sizes {
        SampleSize::Constant(size) => Some(u64::from(samples.end - samples.start) * u64::from(*size)),
        SampleSize::Variable(sizes) => {
            let sizes = sizes.get(samples.start as usize..samples.end as usize)?;
            Some(sizes.iter().map(|size| u64::from(*size)).sum())
        }
    };

    let (mut entries, mut chunk_offsets, mut first_sample): (Vec<StscEntry>, Vec<u64>, u32) = (Vec::new(), Vec::new(), 0);
    for run in runs {
        let mut sample = run.start;
        while sample < run.end {
            let group = &stbl.stsc.entries[stbl.stsc.entries.partition_point(|entry| entry.first_sample <= sample).checked_sub(1)?];
            let chunk = (sample - group.first_sample) / group.samples_per_chunk;
            let chunk_start = group.first_sample + chunk * group.samples_per_chunk;
            let end = chunk_start.checked_add(group.samples_per_chunk)?.min(run.end);
            let samples_per_chunk = end - sample;

            if entries.last().is_none_or(|last| {
                (last.samples_per_chunk, last.sample_desc_index) != (samples_per_chunk, group.sample_desc_index)
            }) {
                entries.push(StscEntry {
                    first_chunk: u32::try_from(chunk_offsets.len()).ok()?,
                    first_sample,
                    samples_per_chunk,
                    sample_desc_index: group.sample_desc_index,
                });
            }
            let chunk_offset = offset_of(group.first_chunk.checked_add(chunk)?)?;
            chunk_offsets.push(chunk_offset.checked_add(len_of(chunk_start..sample)?)?);
            first_sample += samples_per_chunk;
            sample = end;
        }
    }
    Some((StscAtom { entries }, Co64Atom { chunk_offsets }))
}

/// The table of how long each sample is.
#[derive(Default)]
struct Durations {
    entries: Vec<SampleDurationEntry>,
    total: u64,
}

impl Durations {
    fn total(&self) -> Option<i64> {
        i64::try_from(self.total).ok()
    }

    fn push(&mut self, sample_count: u32, sample_delta: u32) -> Option<()> {
        self.total = self.total.checked_add(u64::from(sample_count) * u64::from(sample_delta))?;
        match self.entries.last_mut() {
            Some(last) if last.sample_delta == sample_delta => {
                last.sample_count = last.sample_count.checked_add(sample_count)?;
            }
            _ if sample_count > 0 => self.entries.push(SampleDurationEntry { sample_count, sample_delta }),
            _ => (),
        }
        Some(())
    }

    /// Adds those of some samples of another table.
    fn extend(&mut self, from: &SttsAtom, samples: Range<u32>) -> Option<()> {
        let mut first = 0u32;
        for entry in &from.entries {
            let end = first.saturating_add(entry.sample_count);
            let count = end.min(samples.end).saturating_sub(first.max(samples.start));
            self.push(count, entry.sample_delta)?;
            first = end;
        }
        Some(())
    }

    /// Makes room before the next part if nothing is presented for longer than half a sample.
    fn lengthen_last(&mut self, by: i64) {
        let Some(last) = self.entries.last_mut()
        else {
            return;
        };
        let Some(sample_delta) = u32::try_from(by)
            .ok()
            .filter(|by| *by > last.sample_delta / 2)
            .and_then(|by| last.sample_delta.checked_add(by))
        else {
            return;
        };
        self.total += by as u64;
        last.sample_count -= 1;
        if last.sample_count == 0 {
            self.entries.pop();
        }
        self.entries.push(SampleDurationEntry { sample_count: 1, sample_delta });
    }

    fn finish(self) -> Option<SttsAtom> {
        (!self.entries.is_empty()).then_some(SttsAtom { entries: self.entries, total_duration: self.total })
    }
}
