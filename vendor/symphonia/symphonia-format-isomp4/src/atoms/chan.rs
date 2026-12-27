// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use symphonia_core::audio::Position;

use crate::atoms::{Atom, AtomHeader, AtomIterator, ReadAtom, Result};

const L: Position = Position::FRONT_LEFT;
const R: Position = Position::FRONT_RIGHT;
const C: Position = Position::FRONT_CENTER;
const LFE: Position = Position::LFE1;
const LS: Position = Position::REAR_LEFT;
const RS: Position = Position::REAR_RIGHT;
const LC: Position = Position::FRONT_LEFT_CENTER;
const RC: Position = Position::FRONT_RIGHT_CENTER;
const CS: Position = Position::REAR_CENTER;
const LSD: Position = Position::SIDE_LEFT;
const RSD: Position = Position::SIDE_RIGHT;
const LW: Position = Position::FRONT_LEFT_WIDE;
const RW: Position = Position::FRONT_RIGHT_WIDE;

/// The speaker of each channel, in the order of the samples. It is `None` if the atom doesn't say,
/// or if a channel has no known speaker.
type Speakers = Option<Vec<Position>>;

/// QuickTime audio channel layout atom (chan).
#[derive(Debug)]
pub struct ChanAtom {
    pub speakers: Speakers,
}

impl Atom for ChanAtom {
    fn read<R: ReadAtom>(it: &mut AtomIterator<R>, _header: &AtomHeader) -> Result<Self> {
        let (_, _) = it.read_extended_header()?;

        let tag = it.read_u32()?;
        let bitmap = it.read_u32()?;
        let num_descriptions = it.read_u32()?;

        let speakers = match tag {
            // The layout is a list of channel descriptions.
            0 => {
                let mut speakers = Vec::new();

                // A sample entry with more channels than this isn't read.
                for _ in 0..num_descriptions.min(32) {
                    speakers.push(speaker_of_label(it.read_u32()?));
                    // Flags and coordinates.
                    it.ignore_bytes(16)?;
                }

                speakers.into_iter().collect()
            }
            // The layout is a bitmap. The channels are in the order of its bits.
            0x1_0000 => (0..u32::BITS)
                .filter(|bit| bitmap & (1 << bit) != 0)
                .map(|bit| speaker_of_label(bit + 1))
                .collect(),
            _ => speakers_of_tag(tag).map(<[Position]>::to_vec),
        };

        Ok(ChanAtom { speakers })
    }
}

/// ISO channel layout atom (ISO/IEC 14496-12, chnl).
#[derive(Debug)]
pub struct ChnlAtom {
    pub speakers: Speakers,
}

impl Atom for ChnlAtom {
    fn read<R: ReadAtom>(it: &mut AtomIterator<R>, _header: &AtomHeader) -> Result<Self> {
        let (version, _) = it.read_extended_header()?;

        // Only a list of channels in version 0 is known here, not one of objects.
        if version != 0 || it.read_u8()? != 1 {
            return Ok(ChnlAtom { speakers: None });
        }

        let speakers = match it.read_u8()? {
            0 => {
                let mut speakers = Vec::new();

                while it.data_left()?.is_some_and(|left| left > 0) && speakers.len() < 32 {
                    let position = it.read_u8()?;

                    // An explicit position has an azimuth and an elevation.
                    if position == 126 {
                        it.ignore_bytes(3)?;
                    }

                    speakers.push(speaker_of_position(position));
                }

                speakers.into_iter().collect()
            }
            layout => {
                let omitted = it.read_u64()?;
                speakers_of_configuration(layout).filter(|_| omitted == 0).map(<[Position]>::to_vec)
            }
        };

        Ok(ChnlAtom { speakers })
    }
}

/// The speaker for a channel label of Core Audio.
fn speaker_of_label(label: u32) -> Option<Position> {
    Some(match label {
        // The first 18 are in the order of the positions.
        1..=18 => Position::from_bits(1 << (label - 1))?,
        33 => LSD,
        34 => RSD,
        35 => LW,
        36 => RW,
        37 => Position::LFE2,
        42 => C,
        _ => return None,
    })
}

/// The speakers for a layout tag of Core Audio, for more than two channels.
fn speakers_of_tag(tag: u32) -> Option<&'static [Position]> {
    // The lower half is the number of channels.
    let speakers: &[Position] = match tag >> 16 {
        // Quadraphonic, pentagonal, hexagonal, octagonal.
        108 => &[L, R, LS, RS],
        109 => &[L, R, LS, RS, C],
        110 => &[L, R, LS, RS, C, CS],
        111 => &[L, R, LS, RS, C, CS, LSD, RSD],
        // MPEG.
        113 => &[L, R, C],
        114 => &[C, L, R],
        115 => &[L, R, C, CS],
        116 => &[C, L, R, CS],
        117 => &[L, R, C, LS, RS],
        118 => &[L, R, LS, RS, C],
        119 => &[L, C, R, LS, RS],
        120 => &[C, L, R, LS, RS],
        121 => &[L, R, C, LFE, LS, RS],
        122 => &[L, R, LS, RS, C, LFE],
        123 => &[L, C, R, LS, RS, LFE],
        124 => &[C, L, R, LS, RS, LFE],
        125 => &[L, R, C, LFE, LS, RS, CS],
        126 => &[L, R, C, LFE, LS, RS, LC, RC],
        127 => &[C, LC, RC, L, R, LS, RS, LFE],
        128 => &[L, R, C, LFE, LS, RS, LSD, RSD],
        129 => &[L, R, LS, RS, C, LFE, LC, RC],
        // ITU.
        131 => &[L, R, CS],
        132 => &[L, R, LS, RS],
        // DVD.
        133 => &[L, R, LFE],
        134 => &[L, R, LFE, CS],
        135 => &[L, R, LFE, LS, RS],
        136 => &[L, R, C, LFE],
        137 => &[L, R, C, LFE, CS],
        138 => &[L, R, LS, RS, LFE],
        // Audio units and AAC.
        139 => &[L, R, LS, RS, C, CS],
        140 => &[L, R, LS, RS, C, LSD, RSD],
        141 => &[C, L, R, LS, RS, CS],
        142 => &[C, L, R, LS, RS, CS, LFE],
        143 => &[C, L, R, LS, RS, LSD, RSD],
        144 => &[C, L, R, LS, RS, LSD, RSD, CS],
        148 => &[L, R, LS, RS, C, LC, RC],
        // Later additions to MPEG.
        216 => &[L, R, LSD, RSD, C],
        217 => &[L, R, LSD, RSD, C, LFE],
        218 => &[L, R, LS, RS, C, CS, LFE],
        219 => &[L, R, LSD, RSD, LS, RS, C, LFE],
        _ => return None,
    };

    Some(speakers)
}

/// The speaker for an output channel position of ISO/IEC 23091-3.
fn speaker_of_position(position: u8) -> Option<Position> {
    Some(match position {
        0 => L,
        1 => R,
        2 => C,
        3 => LFE,
        4 | 11 | 13 => LSD,
        5 | 12 | 14 => RSD,
        6 => LC,
        7 => RC,
        8 => LS,
        9 => RS,
        10 => CS,
        15 => LW,
        16 => RW,
        17 => Position::TOP_FRONT_LEFT,
        18 => Position::TOP_FRONT_RIGHT,
        19 => Position::TOP_FRONT_CENTER,
        20 => Position::TOP_REAR_LEFT,
        21 => Position::TOP_REAR_RIGHT,
        22 => Position::TOP_REAR_CENTER,
        25 => Position::TOP_CENTER,
        26 => Position::LFE2,
        _ => return None,
    })
}

/// The speakers for a channel configuration of ISO/IEC 23091-3, for more than two channels.
fn speakers_of_configuration(configuration: u8) -> Option<&'static [Position]> {
    let speakers: &[Position] = match configuration {
        3 => &[C, L, R],
        4 => &[C, L, R, CS],
        5 => &[C, L, R, LS, RS],
        6 => &[C, L, R, LS, RS, LFE],
        7 => &[C, LC, RC, L, R, LS, RS, LFE],
        9 => &[L, R, CS],
        10 => &[L, R, LS, RS],
        11 => &[C, L, R, LS, RS, CS, LFE],
        12 => &[C, L, R, LS, RS, LSD, RSD, LFE],
        _ => return None,
    };

    Some(speakers)
}
