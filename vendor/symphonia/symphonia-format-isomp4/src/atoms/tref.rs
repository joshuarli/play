// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use crate::atoms::{Atom, AtomHeader, AtomIterator, AtomType, ReadAtom, Result};

/// Track reference atom.
#[derive(Debug)]
pub struct TrefAtom {
    /// The tracks with the chapters of this one.
    pub chapters: Vec<u32>,
}

impl Atom for TrefAtom {
    fn read<R: ReadAtom>(it: &mut AtomIterator<R>, _header: &AtomHeader) -> Result<Self> {
        let mut chapters = Vec::new();

        while let Some(header) = it.next_header()? {
            if header.atom_type == AtomType::ChapterReference {
                chapters = it.read_atom::<ChapAtom>()?.0;
            }
        }

        Ok(TrefAtom { chapters })
    }
}

/// The type of a track reference is the name of an atom that holds track IDs.
struct ChapAtom(Vec<u32>);

impl Atom for ChapAtom {
    fn read<R: ReadAtom>(it: &mut AtomIterator<R>, header: &AtomHeader) -> Result<Self> {
        let count = header.data_size().unwrap_or(0) / 4;
        let mut ids = Vec::new();

        for _ in 0..count {
            ids.push(it.read_u32()?);
        }

        Ok(ChapAtom(ids))
    }
}
