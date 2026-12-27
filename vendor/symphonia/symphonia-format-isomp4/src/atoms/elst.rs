// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use symphonia_core::util::bits;

use crate::atoms::{Atom, AtomHeader, AtomIterator, ReadAtom, Result};
use crate::atoms::{decode_error, limits::*};

/// Edit list entry.
#[allow(dead_code)]
#[derive(Debug)]
pub struct ElstEntry {
    pub(crate) segment_duration: u64,
    pub(crate) media_time: i64,
    pub(crate) media_rate_int: i16,
    pub(crate) media_rate_frac: i16,
}

/// Edit list atom.
#[allow(dead_code)]
#[derive(Debug)]
pub struct ElstAtom {
    pub(crate) entries: Vec<ElstEntry>,
}

impl ElstAtom {
    /// Gets how long nothing is presented at the start, in the movie's time scale, and the media
    /// time that is presented first after that. Returns `None` if there is more than one part of the
    /// media, or if it isn't presented at its normal rate.
    pub(crate) fn start(&self) -> Option<(u64, i64)> {
        let (media, empty) = self.entries.split_last()?;
        let is_plain = media.media_time >= 0
            && media.media_rate_int == 1
            && media.media_rate_frac == 0
            && empty.iter().all(|entry| entry.media_time == -1);

        is_plain.then(|| {
            let delay = empty.iter().fold(0u64, |sum, entry| sum.saturating_add(entry.segment_duration));
            (delay, media.media_time)
        })
    }
}

impl Atom for ElstAtom {
    fn read<R: ReadAtom>(it: &mut AtomIterator<R>, _header: &AtomHeader) -> Result<Self> {
        let (version, _) = it.read_extended_header()?;

        if version > 1 {
            return decode_error("isomp4 (elst): invalid tkhd version");
        }

        let entry_count = it.read_u32()?;

        // Limit the maximum initial capacity to prevent malicious files from using all the
        // available memory.
        let mut entries = Vec::with_capacity(MAX_TABLE_INITIAL_CAPACITY.min(entry_count as usize));

        for _ in 0..entry_count {
            let (segment_duration, media_time) = match version {
                0 => (
                    u64::from(it.read_u32()?),
                    i64::from(bits::sign_extend_leq32_to_i32(it.read_u32()?, 32)),
                ),
                1 => (it.read_u64()?, bits::sign_extend_leq64_to_i64(it.read_u64()?, 64)),
                _ => unreachable!(),
            };

            let media_rate_int = bits::sign_extend_leq16_to_i16(it.read_u16()?, 16);
            let media_rate_frac = bits::sign_extend_leq16_to_i16(it.read_u16()?, 16);

            entries.push(ElstEntry {
                segment_duration,
                media_time,
                media_rate_int,
                media_rate_frac,
            });
        }

        Ok(ElstAtom { entries })
    }
}
