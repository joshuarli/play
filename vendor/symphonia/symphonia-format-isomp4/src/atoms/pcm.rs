// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use crate::atoms::{Atom, AtomHeader, AtomIterator, ReadAtom, Result};

/// The byte order of PCM samples in a QuickTime file (enda).
#[derive(Debug)]
pub struct EndaAtom {
    pub is_little: bool,
}

impl Atom for EndaAtom {
    fn read<R: ReadAtom>(it: &mut AtomIterator<R>, _header: &AtomHeader) -> Result<Self> {
        Ok(EndaAtom { is_little: it.read_u16()? != 0 })
    }
}

/// PCM configuration atom (ISO/IEC 23003-5, pcmC).
#[derive(Debug)]
pub struct PcmCAtom {
    pub is_little: bool,
    pub sample_bits: u8,
}

impl Atom for PcmCAtom {
    fn read<R: ReadAtom>(it: &mut AtomIterator<R>, _header: &AtomHeader) -> Result<Self> {
        let (_, _) = it.read_extended_header()?;
        let is_little = it.read_u8()? & 1 != 0;

        Ok(PcmCAtom { is_little, sample_bits: it.read_u8()? })
    }
}
