// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use crate::atoms::{Atom, AtomHeader, AtomIterator, ReadAtom, Result};

/// Chapter list atom, as Nero defined it.
#[derive(Debug)]
pub struct ChplAtom {
    /// The start of each chapter, in units of 100 ns, and its title.
    pub chapters: Vec<(u64, String)>,
}

impl Atom for ChplAtom {
    fn read<R: ReadAtom>(it: &mut AtomIterator<R>, _header: &AtomHeader) -> Result<Self> {
        let (version, _) = it.read_extended_header()?;

        if version != 0 {
            let _reserved = it.read_u32()?;
        }

        let count = it.read_u8()?;
        let mut chapters = Vec::with_capacity(usize::from(count));

        for _ in 0..count {
            let start = it.read_u64()?;
            let len = it.read_u8()?;
            let title = it.read_boxed_slice_exact(usize::from(len))?;
            chapters.push((start, String::from_utf8_lossy(&title).into_owned()));
        }

        Ok(ChplAtom { chapters })
    }
}
