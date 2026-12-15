// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use crate::atoms::limits::*;
use crate::atoms::{Atom, AtomHeader, AtomIterator, ReadAtom, Result, decode_error};

/// Composition offset entry.
#[derive(Debug)]
pub struct SampleOffsetEntry {
    pub sample_count: u32,
    pub sample_offset: i64,
}

/// Composition time to sample atom.
#[derive(Debug)]
pub struct CttsAtom {
    pub entries: Vec<SampleOffsetEntry>,
}

impl CttsAtom {
    /// Get the composition offset for the sample indicated by `sample_num`.
    /// Samples past the last entry have offset 0. Complexity O(N).
    pub fn find_offset_for_sample(&self, sample_num: u32) -> i64 {
        let mut next_entry_first_sample = 0u32;

        for entry in &self.entries {
            next_entry_first_sample += entry.sample_count;

            if sample_num < next_entry_first_sample {
                return entry.sample_offset;
            }
        }

        0
    }
}

impl Atom for CttsAtom {
    fn read<R: ReadAtom>(it: &mut AtomIterator<R>, _header: &AtomHeader) -> Result<Self> {
        let (version, _) = it.read_extended_header()?;

        if version > 1 {
            return decode_error("isomp4 (ctts): invalid version");
        }

        let entry_count = it.read_u32()?;

        let mut entries = Vec::with_capacity(MAX_TABLE_INITIAL_CAPACITY.min(entry_count as usize));

        for _ in 0..entry_count {
            let sample_count = it.read_u32()?;
            let sample_offset = match version {
                0 => i64::from(it.read_u32()?),
                _ => i64::from(it.read_u32()? as i32),
            };

            entries.push(SampleOffsetEntry { sample_count, sample_offset });
        }

        Ok(CttsAtom { entries })
    }
}
