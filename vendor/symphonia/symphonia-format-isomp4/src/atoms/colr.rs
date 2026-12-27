// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use symphonia_core::codecs::video::VideoColor;

use crate::atoms::stsd::VisualSampleEntry;
use crate::atoms::{Atom, AtomHeader, AtomIterator, ReadAtom, Result};

/// Colour information atom.
#[derive(Debug)]
pub struct ColrAtom {
    /// The colours. An ICC profile or an unknown kind says none.
    color: Option<VideoColor>,
}

impl Atom for ColrAtom {
    fn read<R: ReadAtom>(it: &mut AtomIterator<R>, _header: &AtomHeader) -> Result<Self> {
        let kind = it.read_quad_bytes()?;
        if &kind != b"nclx" && &kind != b"nclc" {
            return Ok(Self { color: None });
        }

        let mut color = VideoColor {
            full_range: None,
            primaries: u8::try_from(it.read_u16()?).ok(),
            transfer: u8::try_from(it.read_u16()?).ok(),
            matrix: u8::try_from(it.read_u16()?).ok(),
        };
        // The kind of QuickTime does not have the range.
        if &kind == b"nclx" {
            color.full_range = it.read_u8().ok().map(|flags| flags & 0x80 != 0);
        }

        Ok(Self { color: Some(color) })
    }
}

impl ColrAtom {
    pub fn fill_video_sample_entry(self, entry: &mut VisualSampleEntry) {
        if let Some(color) = self.color {
            entry.color = color;
        }
    }
}

/// VP8 and VP9 configuration atom.
#[derive(Debug)]
pub struct VpcCAtom {
    color: VideoColor,
}

impl Atom for VpcCAtom {
    fn read<R: ReadAtom>(it: &mut AtomIterator<R>, _header: &AtomHeader) -> Result<Self> {
        // The fields were others before version 1.
        let (version, _) = it.read_extended_header()?;
        if version != 1 {
            return Ok(Self { color: Default::default() });
        }

        let _profile = it.read_u8()?;
        let _level = it.read_u8()?;
        // Bit depth (4 bits), chroma subsampling (3 bits), and the range.
        let full_range = Some(it.read_u8()? & 1 != 0);

        Ok(Self {
            color: VideoColor {
                full_range,
                primaries: Some(it.read_u8()?),
                transfer: Some(it.read_u8()?),
                matrix: Some(it.read_u8()?),
            },
        })
    }
}

impl VpcCAtom {
    pub fn fill_video_sample_entry(self, entry: &mut VisualSampleEntry) {
        // A colour information atom says more.
        if entry.color == VideoColor::default() {
            entry.color = self.color;
        }
    }
}

/// Pixel aspect ratio atom.
#[derive(Debug)]
pub struct PaspAtom {
    h_spacing: u32,
    v_spacing: u32,
}

impl Atom for PaspAtom {
    fn read<R: ReadAtom>(it: &mut AtomIterator<R>, _header: &AtomHeader) -> Result<Self> {
        Ok(Self { h_spacing: it.read_u32()?, v_spacing: it.read_u32()? })
    }
}

impl PaspAtom {
    pub fn fill_video_sample_entry(self, entry: &mut VisualSampleEntry) {
        if self.h_spacing > 0 && self.v_spacing > 0 {
            entry.pixel_aspect_ratio = Some((self.h_spacing, self.v_spacing));
        }
    }
}
