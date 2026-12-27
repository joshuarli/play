// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use std::mem::discriminant;
use std::sync::Arc;

use symphonia_core::meta::{
    MetadataBuilder, MetadataRevision, RawValue, StandardTag, Tag,
};

use crate::atoms::ilst::ISOMP4_METADATA_INFO;
use crate::atoms::{Atom, AtomHeader, AtomIterator, AtomType, ChplAtom, MetaAtom, ReadAtom, Result};

/// User data atom.
#[allow(dead_code)]
#[derive(Debug)]
pub struct UdtaAtom {
    /// Metadata atom.
    pub meta: Option<MetaAtom>,
    /// Chapter list atom.
    pub chpl: Option<ChplAtom>,
    /// The tags of an older QuickTime file.
    pub texts: Vec<Tag>,
}

impl UdtaAtom {
    /// If metadata was read, consumes the metadata and returns it.
    pub fn take_metadata(&mut self) -> Option<MetadataRevision> {
        let metadata = self.meta.as_mut().and_then(|meta| meta.take_metadata());
        let texts = std::mem::take(&mut self.texts);
        if texts.is_empty() {
            return metadata;
        }

        let mut builder = MetadataBuilder::new(ISOMP4_METADATA_INFO);
        for tag in texts {
            builder.add_tag(tag);
        }
        Some(merge(metadata, builder.build()))
    }
}

/// Add those tags of `other` that `metadata` doesn't have. A file can have the same ones in several places.
pub(crate) fn merge(metadata: Option<MetadataRevision>, other: MetadataRevision) -> MetadataRevision {
    let Some(mut metadata) = metadata
    else {
        return other;
    };

    let known = metadata.media.tags.len();
    for tag in other.media.tags {
        let is_known = metadata.media.tags[..known].iter().any(|known| match (&known.std, &tag.std) {
            (Some(known), Some(tag)) => discriminant(known) == discriminant(tag),
            _ => known.raw.key == tag.raw.key,
        });
        if !is_known {
            metadata.media.tags.push(tag);
        }
    }
    metadata.media.visuals.extend(other.media.visuals);
    metadata
}

/// A text of an older QuickTime file, such as `\u{a9}nam`.
struct TextAtom {
    tag: Tag,
}

impl Atom for TextAtom {
    fn read<R: ReadAtom>(it: &mut AtomIterator<R>, header: &AtomHeader) -> Result<Self> {
        // There can be one for each language. The first one is taken.
        let len = it.read_u16()?;
        let _language = it.read_u16()?;
        let text = Arc::new(decode_text(&it.read_boxed_slice_exact(usize::from(len))?));

        let std_tag = match &header.tag()[1..] {
            b"nam" => Some(StandardTag::TrackTitle(text.clone())),
            b"ART" => Some(StandardTag::Artist(text.clone())),
            b"alb" => Some(StandardTag::Album(text.clone())),
            b"wrt" | b"com" => Some(StandardTag::Composer(text.clone())),
            b"gen" => Some(StandardTag::Genre(text.clone())),
            b"day" => Some(StandardTag::ReleaseDate(text.clone())),
            b"cmt" => Some(StandardTag::Comment(text.clone())),
            b"cpy" => Some(StandardTag::Copyright(text.clone())),
            b"des" => Some(StandardTag::Description(text.clone())),
            b"swr" | b"too" => Some(StandardTag::Encoder(text.clone())),
            _ => None,
        };
        let raw_key: String = header.tag().iter().map(|&byte| char::from(byte)).collect();

        Ok(TextAtom { tag: Tag::new_from_parts(raw_key, RawValue::String(text), std_tag) })
    }
}

/// Newer files have UTF-8, and older ones what a Mac of the time used. The text of one is hardly ever valid as the
/// other.
fn decode_text(text: &[u8]) -> String {
    const MAC_ROMAN: &str = "ÄÅÇÉÑÖÜáàâäãåçéèêëíìîïñóòôöõúùûü†°¢£§•¶ß®©™´¨≠ÆØ∞±≤≥¥µ∂∑∏π∫ªºΩæø¿¡¬√ƒ≈∆«»…\u{a0}ÀÃÕŒœ\
        –—“”‘’÷◊ÿŸ⁄€‹›ﬁﬂ‡·‚„‰ÂÊÁËÈÍÎÏÌÓÔ\u{f8ff}ÒÚÛÙıˆ˜¯˘˙˚¸˝˛ˇ";

    let text = text.split(|&byte| byte == 0).next().unwrap_or_default();
    match std::str::from_utf8(text) {
        Ok(text) => text.to_string(),
        Err(_) => {
            let decode = |byte: u8| match byte.checked_sub(128) {
                Some(index) => MAC_ROMAN.chars().nth(usize::from(index)).unwrap_or('\u{fffd}'),
                None => char::from(byte),
            };
            text.iter().map(|&byte| decode(byte)).collect()
        }
    }
}

impl Atom for UdtaAtom {
    fn read<R: ReadAtom>(it: &mut AtomIterator<R>, _header: &AtomHeader) -> Result<Self> {
        let mut meta = None;
        let mut chpl = None;
        let mut texts = Vec::new();

        // The file can be played without any of these.
        while let Ok(Some(header)) = it.next_header() {
            match header.atom_type {
                AtomType::Meta => {
                    meta = it.read_atom::<MetaAtom>().ok();
                }
                AtomType::ChapterList => {
                    chpl = it.read_atom::<ChplAtom>().ok();
                }
                _ if header.tag()[0] == 0xa9 => {
                    texts.extend(it.read_atom::<TextAtom>().ok().map(|text| text.tag));
                }
                _ => (),
            }
        }

        Ok(UdtaAtom { meta, chpl, texts })
    }
}
