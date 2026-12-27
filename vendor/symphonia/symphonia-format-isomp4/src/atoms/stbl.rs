// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use crate::atoms::{
    Atom, AtomHeader, AtomIterator, AtomType, CttsAtom, Co64Atom, ReadAtom, Result, StcoAtom,
    StscAtom, StsdAtom, StssAtom, StszAtom, SttsAtom, decode_error,
};

use crate::atoms::stsz::SampleSize;

use log::warn;

/// Sample table atom.
#[allow(dead_code)]
#[derive(Debug)]
pub struct StblAtom {
    pub stsd: StsdAtom,
    pub stts: SttsAtom,
    pub ctts: Option<CttsAtom>,
    pub stss: Option<StssAtom>,
    pub stsc: StscAtom,
    pub stsz: StszAtom,
    pub stco: Option<StcoAtom>,
    pub co64: Option<Co64Atom>,
    /// The numbers of the samples that others need but that aren't presented themselves, ascending. The file doesn't have
    /// this. It is set when the tables of a film that was cut are written anew.
    pub hidden: Vec<u32>,
    /// The numbers of the samples that follow a cut, ascending, set in the same way.
    pub after_cuts: Vec<u32>,
}

impl Atom for StblAtom {
    fn read<R: ReadAtom>(it: &mut AtomIterator<R>, _header: &AtomHeader) -> Result<Self> {
        let mut stsd = None;
        let mut stts = None;
        let mut ctts = None;
        let mut stss = None;
        let mut stsc = None;
        let mut stsz = None;
        let mut stco = None;
        let mut co64 = None;

        while let Some(header) = it.next_header()? {
            match header.atom_type {
                AtomType::SampleDescription => {
                    stsd = Some(it.read_atom::<StsdAtom>()?);
                }
                AtomType::TimeToSample => {
                    stts = Some(it.read_atom::<SttsAtom>()?);
                }
                AtomType::CompositionTimeToSample => {
                    ctts = Some(it.read_atom::<CttsAtom>()?);
                }
                AtomType::SyncSample => {
                    stss = Some(it.read_atom::<StssAtom>()?);
                }
                AtomType::SampleToChunk => {
                    stsc = Some(it.read_atom::<StscAtom>()?);
                }
                AtomType::SampleSize => {
                    stsz = Some(it.read_atom::<StszAtom>()?);
                }
                AtomType::ChunkOffset => {
                    stco = Some(it.read_atom::<StcoAtom>()?);
                }
                AtomType::ChunkOffset64 => {
                    co64 = Some(it.read_atom::<Co64Atom>()?);
                }
                _ => (),
            }
        }

        if stco.is_none() && co64.is_none() {
            // This is a spec. violation, but some m4a files appear to lack these atoms.
            warn!("missing stco or co64 atom");
        }

        let Some(mut stsd) = stsd
        else {
            return decode_error("isomp4 (stbl): missing stsd atom");
        };
        let Some(stts) = stts
        else {
            return decode_error("isomp4 (stbl): missing stts atom");
        };
        let Some(stsc) = stsc
        else {
            return decode_error("isomp4 (stbl): missing stsc atom");
        };
        let Some(mut stsz) = stsz
        else {
            return decode_error("isomp4 (stbl): missing stsz atom");
        };

        // The samples of a fragmented file aren't here.
        let used: Vec<u32> = stsc.entries.iter().map(|entry| entry.sample_desc_index).collect();
        stsd.select(&used);

        // Old QuickTime files count each frame of PCM sound as one byte.
        if let SampleSize::Constant(size) = &mut stsz.sample_sizes
            && let Some(frame_len) = stsd.audio_frame_len()
        {
            *size = frame_len.max(*size);
        }

        Ok(StblAtom { stsd, stts, ctts, stss, stsc, stsz, stco, co64, hidden: Vec::new(), after_cuts: Vec::new() })
    }
}
