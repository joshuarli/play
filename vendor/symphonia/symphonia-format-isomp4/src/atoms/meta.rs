// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use std::fmt::Debug;

use symphonia_core::meta::MetadataRevision;

use crate::atoms::ilst::KeyedIlstAtom;
use crate::atoms::{Atom, AtomHeader, AtomIterator, AtomType, IlstAtom, ReadAtom, Result};

/// User data atom.
#[allow(dead_code)]
pub struct MetaAtom {
    /// Metadata revision.
    pub metadata: Option<MetadataRevision>,
}

impl Debug for MetaAtom {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "(redacted)")
    }
}

impl MetaAtom {
    /// If metadata was read, consumes the metadata and returns it.
    pub fn take_metadata(&mut self) -> Option<MetadataRevision> {
        self.metadata.take()
    }
}

impl Atom for MetaAtom {
    #[allow(clippy::single_match)]
    fn read<R: ReadAtom>(it: &mut AtomIterator<R>, _header: &AtomHeader) -> Result<Self> {
        // In a QuickTime file, there is no extended header.
        if !it.starts_with(b"hdlr")? {
            it.read_extended_header()?;
        }

        let mut metadata = None;
        let mut names = None;

        while let Ok(Some(header)) = it.next_header() {
            match header.atom_type {
                AtomType::MetaKeys => {
                    names = it.read_atom::<KeysAtom>().ok().map(|keys| keys.names);
                }
                AtomType::MetaList => {
                    metadata = match &names {
                        Some(names) => {
                            it.read_atom::<KeyedIlstAtom>().ok().map(|list| list.into_metadata(names))
                        }
                        None => it.read_atom::<IlstAtom>().ok().map(|list| list.metadata),
                    };
                }
                // TODO: Support country and language lists.
                _ => (),
            }
        }

        Ok(MetaAtom { metadata })
    }
}

/// The names of the tags in a QuickTime file.
struct KeysAtom {
    /// Empty if it isn't of a kind that is known.
    names: Vec<String>,
}

impl Atom for KeysAtom {
    fn read<R: ReadAtom>(it: &mut AtomIterator<R>, _header: &AtomHeader) -> Result<Self> {
        let (_, _) = it.read_extended_header()?;
        let count = it.read_u32()?;
        let mut names = Vec::new();

        for _ in 0..count {
            // The size includes itself and the namespace.
            let Some(len) = it.read_u32()?.checked_sub(8)
            else {
                break;
            };
            let namespace = it.read_u32()?;
            let name = it.read_boxed_slice_exact(len as usize)?;

            names.push(match &namespace.to_be_bytes() {
                b"mdta" => String::from_utf8_lossy(&name).into_owned(),
                _ => String::new(),
            });
        }

        Ok(KeysAtom { names })
    }
}
