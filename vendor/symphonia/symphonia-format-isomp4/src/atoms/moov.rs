// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use symphonia_core::meta::MetadataRevision;

use crate::atoms::udta::merge;
use crate::atoms::{
    Atom, AtomHeader, AtomIterator, AtomType, MetaAtom, MvexAtom, MvhdAtom, ReadAtom, Result,
    TrakAtom, UdtaAtom, decode_error,
};

use log::warn;

/// Movie atom.
#[allow(dead_code)]
#[derive(Debug)]
pub struct MoovAtom {
    /// Movie header atom.
    pub mvhd: MvhdAtom,
    /// Trak atoms.
    pub traks: Vec<TrakAtom>,
    /// Movie extends atom. The presence of this atom indicates a fragmented stream.
    pub mvex: Option<MvexAtom>,
    /// User data (usually metadata).
    pub udta: Option<UdtaAtom>,
    /// The tags of a QuickTime file.
    pub meta: Option<MetaAtom>,
}

impl MoovAtom {
    /// If metadata was read, consumes the metadata and returns it.
    pub fn take_metadata(&mut self) -> Option<MetadataRevision> {
        let metadata = self.meta.as_mut().and_then(|meta| meta.take_metadata());
        match self.udta.as_mut().and_then(|udta| udta.take_metadata()) {
            Some(other) => Some(merge(metadata, other)),
            None => metadata,
        }
    }

    /// Is the movie segmented.
    pub fn is_fragmented(&self) -> bool {
        self.mvex.is_some()
    }
}

impl Atom for MoovAtom {
    fn read<R: ReadAtom>(it: &mut AtomIterator<R>, _header: &AtomHeader) -> Result<Self> {
        let mut mvhd = None;
        let mut traks = Vec::new();
        let mut mvex: Option<MvexAtom> = None;
        let mut udta = None;
        let mut meta = None;

        while let Some(header) = it.next_header()? {
            match header.atom_type {
                AtomType::MovieHeader => {
                    mvhd = Some(it.read_atom::<MvhdAtom>()?);
                }
                AtomType::Track => {
                    let trak = it.read_atom::<TrakAtom>()?;
                    traks.push(trak);
                }
                AtomType::MovieExtends => {
                    mvex = Some(it.read_atom::<MvexAtom>()?);
                }
                AtomType::UserData => {
                    udta = it.read_atom::<UdtaAtom>().ok();
                }
                AtomType::Meta => {
                    meta = it.read_atom::<MetaAtom>().ok();
                }
                _ => (),
            }
        }

        let Some(mvhd) = mvhd
        else {
            return decode_error("isomp4 (moov): missing mvhd atom");
        };

        // If fragmented, the mvex atom should contain a trex atom for each trak atom in moov.
        if let Some(mvex) = mvex.as_mut() {
            for (track_num, trak) in traks.iter_mut().enumerate() {
                // Find a matching trex atom using the track id. They can be in another order than the
                // tracks, but the segments find them by the number of the track.
                let found = mvex.trexs.iter().position(|trex| trex.track_id == trak.tkhd.id);

                let Some(found) = found.filter(|_| track_num < mvex.trexs.len())
                else {
                    warn!("missing trex atom for trak with id={}", trak.tkhd.id);
                    continue;
                };
                mvex.trexs.swap(track_num, found);

                let stbl = &mut trak.mdia.minf.stbl;
                if stbl.stsc.entries.is_empty() {
                    stbl.stsd.select(&[mvex.trexs[track_num].default_sample_desc_idx]);
                }
            }
        }

        Ok(MoovAtom { mvhd, traks, mvex, udta, meta })
    }
}
