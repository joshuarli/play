// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use symphonia_core::codecs::video::{VideoColor, VideoLight};

use crate::atoms::stsd::VisualSampleEntry;
use crate::atoms::{Atom, AtomHeader, AtomIterator, AtomType, ReadAtom, Result};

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

/// Content light level atom, `clli`, or `CoLL` of VP9.
#[derive(Debug)]
pub struct ContentLightAtom {
    max_content: u16,
    max_average: u16,
}

impl Atom for ContentLightAtom {
    fn read<R: ReadAtom>(it: &mut AtomIterator<R>, header: &AtomHeader) -> Result<Self> {
        if header.atom_type() == AtomType::ContentLightLevelVp {
            it.read_extended_header()?;
        }
        Ok(Self { max_content: it.read_u16()?, max_average: it.read_u16()? })
    }
}

impl ContentLightAtom {
    pub fn fill_video_sample_entry(self, entry: &mut VisualSampleEntry) {
        entry.light.max_content = f32::from(self.max_content);
        entry.light.max_average = f32::from(self.max_average);
    }
}

/// Mastering display atom, `mdcv`, or `SmDm` of VP9.
#[derive(Debug)]
pub struct MasteringDisplayAtom {
    light: VideoLight,
}

impl Atom for MasteringDisplayAtom {
    fn read<R: ReadAtom>(it: &mut AtomIterator<R>, header: &AtomHeader) -> Result<Self> {
        let is_vp = header.atom_type() == AtomType::MasteringDisplayVp;
        // Where the colours of the file belong, and the steps in one.
        let (order, per_one, per_max, per_min) = if is_vp {
            it.read_extended_header()?;
            ([0, 1, 2, 3], 65536.0, 256.0, 16384.0)
        }
        else {
            ([1, 2, 0, 3], 50000.0, 10000.0, 10000.0)
        };

        let mut light = VideoLight::default();
        for color in order {
            light.primaries[color] =
                [f32::from(it.read_u16()?) / per_one, f32::from(it.read_u16()?) / per_one];
        }
        light.max_luminance = it.read_u32()? as f32 / per_max;
        light.min_luminance = it.read_u32()? as f32 / per_min;
        Ok(Self { light })
    }
}

impl MasteringDisplayAtom {
    pub fn fill_video_sample_entry(self, entry: &mut VisualSampleEntry) {
        entry.light = VideoLight {
            max_content: entry.light.max_content,
            max_average: entry.light.max_average,
            ..self.light
        };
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
