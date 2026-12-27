// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use crate::atoms::limits::*;
use crate::atoms::{Atom, AtomHeader, AtomIterator, ReadAtom, Result, decode_error};

#[derive(Debug)]
pub struct SampleDurationEntry {
    pub sample_count: u32,
    pub sample_delta: u32,
}

/// Time-to-sample atom.
#[allow(dead_code)]
#[derive(Debug)]
pub struct SttsAtom {
    pub entries: Vec<SampleDurationEntry>,
    pub total_duration: u64,
}

impl SttsAtom {
    /// Get the timestamp and duration for the sample indicated by `sample_num`. Note, `sample_num`
    /// is indexed relative to the `SttsAtom`. Complexity of this function in O(N).
    pub fn find_timing_for_sample(&self, sample_num: u32) -> Option<(u64, u32)> {
        let mut ts = 0;
        let mut first_sample = 0u32;

        // The Stts atom compactly encodes a mapping between number of samples and sample duration.
        // Iterate through each entry until the entry containing the next sample is found. The next
        // packet timestamp is then the sum of the product of sample count and sample duration for
        // the n-1 iterated entries, plus the product of the number of consumed samples in the n-th
        // iterated entry and sample duration.
        for entry in &self.entries {
            let entry_sample_offset = sample_num - first_sample;

            if entry_sample_offset < entry.sample_count {
                ts += u64::from(entry.sample_delta) * u64::from(entry_sample_offset);

                return Some((ts, entry.sample_delta));
            }

            ts += u64::from(entry.sample_count) * u64::from(entry.sample_delta);

            // The sample follows this entry, so this is at most `sample_num`.
            first_sample += entry.sample_count;
        }

        None
    }

    /// Get how much shorter the last sample is than those before it, and its number. FFmpeg says in this way that an
    /// encoder filled up the last frame.
    pub fn shorter_end(&self) -> Option<(u32, u32)> {
        let [.., before, SampleDurationEntry { sample_count: 1, sample_delta }] = &self.entries[..]
        else {
            return None;
        };
        let missing = before.sample_delta.checked_sub(*sample_delta)?;
        let count = self.entries.iter().try_fold(0u32, |sum, entry| sum.checked_add(entry.sample_count))?;
        (missing > 0).then_some((count - 1, missing))
    }

    /// Get the sample that contains the timestamp indicated by `ts`. Note, the returned `sample_num`
    /// is indexed relative to the `SttsAtom`. Complexity of this function in O(N).
    pub fn find_sample_for_timestamp(&self, ts: u64) -> Option<u32> {
        let mut ts_accum = 0;
        let mut sample_num = 0u32;

        for entry in &self.entries {
            let delta = u64::from(entry.sample_delta) * u64::from(entry.sample_count);

            if ts_accum + delta > ts {
                return sample_num
                    .checked_add(((ts - ts_accum) / u64::from(entry.sample_delta)) as u32);
            }

            ts_accum += delta;
            sample_num = sample_num.checked_add(entry.sample_count)?;
        }

        None
    }
}

impl Atom for SttsAtom {
    fn read<R: ReadAtom>(it: &mut AtomIterator<R>, _header: &AtomHeader) -> Result<Self> {
        let (_, _) = it.read_extended_header()?;

        let entry_count = it.read_u32()?;

        // Limit the maximum initial capacity to prevent malicious files from using all the
        // available memory.
        let mut entries = Vec::with_capacity(MAX_TABLE_INITIAL_CAPACITY.min(entry_count as usize));

        let mut total_duration: u64 = 0;

        for _ in 0..entry_count {
            let sample_count = it.read_u32()?;
            let sample_delta = it.read_u32()?;

            let Some(next_duration) =
                total_duration.checked_add(u64::from(sample_count) * u64::from(sample_delta))
            else {
                return decode_error("isomp4 (stts): total duration overflow");
            };
            total_duration = next_duration;

            entries.push(SampleDurationEntry { sample_count, sample_delta });
        }

        Ok(SttsAtom { entries, total_duration })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verify_shorter_end() {
        let atom = |entries: &[(u32, u32)]| {
            let entries =
                entries.iter().map(|&(sample_count, sample_delta)| SampleDurationEntry { sample_count, sample_delta });
            SttsAtom { entries: entries.collect(), total_duration: 0 }
        };
        assert_eq!(atom(&[(13, 1024), (1, 100)]).shorter_end(), Some((13, 924)));
        assert_eq!(atom(&[(1, 512), (13, 1024), (1, 1023)]).shorter_end(), Some((14, 1)));
        for entries in [&[][..], &[(13, 1024)], &[(13, 1024), (2, 100)], &[(13, 1024), (1, 1025)]] {
            assert_eq!(atom(entries).shorter_end(), None, "{entries:?}");
        }
    }
}
