// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use crate::atoms::stsd::AudioSampleEntry;
use crate::atoms::{Atom, AtomHeader, AtomIterator, AtomType, EndaAtom, EsdsAtom, ReadAtom, Result};

#[allow(dead_code)]
#[derive(Debug)]
pub struct WaveAtom {
    pub esds: Option<EsdsAtom>,
    /// Whether PCM samples are little-endian.
    pub is_little_endian: bool,
}

impl Atom for WaveAtom {
    fn read<R: ReadAtom>(it: &mut AtomIterator<R>, _header: &AtomHeader) -> Result<Self> {
        let mut esds = None;
        let mut is_little_endian = false;

        while let Some(header) = it.next_header()? {
            match header.atom_type {
                AtomType::Esds => esds = Some(it.read_atom::<EsdsAtom>()?),
                AtomType::PcmByteOrder => is_little_endian = it.read_atom::<EndaAtom>()?.is_little,
                _ => (),
            }
        }

        Ok(WaveAtom { esds, is_little_endian })
    }
}

impl WaveAtom {
    pub fn fill_audio_sample_entry(self, entry: &mut AudioSampleEntry) -> Result<()> {
        if let Some(esds) = self.esds {
            esds.fill_audio_sample_entry(entry)?;
        }

        Ok(())
    }
}
