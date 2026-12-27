// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use symphonia_core::meta::{Chapter, ChapterGroup, ChapterGroupItem, StandardTag, Tag};
use symphonia_core::units::Time;

/// Makes the chapters from the start of each and its title, in any order. The last one goes on to `end`.
pub(crate) fn chapters(mut starts: Vec<(Time, String)>, end: Option<Time>) -> Option<ChapterGroup> {
    starts.sort_by_key(|(start, _)| *start);

    let ends: Vec<_> = starts.iter().skip(1).map(|(start, _)| Some(*start)).chain([end]).collect();
    let items: Vec<_> = starts
        .into_iter()
        .zip(ends)
        .map(|((start_time, title), end_time)| {
            let tag = || Tag::new_from_parts("title", title.clone(), Some(StandardTag::ChapterTitle(title.clone().into())));
            ChapterGroupItem::Chapter(Chapter {
                start_time,
                end_time: end_time.filter(|end| *end >= start_time),
                start_byte: None,
                end_byte: None,
                tags: (!title.is_empty()).then(tag).into_iter().collect(),
                visuals: vec![],
            })
        })
        .collect();

    (!items.is_empty()).then(|| ChapterGroup { items, tags: vec![], visuals: vec![] })
}

/// The longest text of a sample, with the two bytes of its length.
pub(crate) const MAX_TEXT_LEN: u64 = 2 + u16::MAX as u64;

/// Gets the text of a sample of a text track. Its length is in front, and atoms with its style can follow.
pub(crate) fn sample_text(sample: &[u8]) -> Option<String> {
    let (len, rest) = sample.split_first_chunk::<2>()?;
    let text = rest.get(..usize::from(u16::from_be_bytes(*len)))?;

    let utf16 = |bytes: &[u8], unit: fn([u8; 2]) -> u16| {
        let units = bytes.chunks_exact(2).map(|pair| unit([pair[0], pair[1]]));
        char::decode_utf16(units).map(|it| it.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
    };

    Some(match text {
        [0xfe, 0xff, text @ ..] => utf16(text, u16::from_be_bytes),
        [0xff, 0xfe, text @ ..] => utf16(text, u16::from_le_bytes),
        _ => String::from_utf8_lossy(text).into_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verify_sample_text() {
        assert_eq!(sample_text(b"\0\x05Gr\xc3\xbcnencd").as_deref(), Some("Grün"));
        assert_eq!(sample_text(b"\0\x06\xfe\xff\0G\0r").as_deref(), Some("Gr"));
        assert_eq!(sample_text(b"\0\x06\xff\xfeG\0r\0").as_deref(), Some("Gr"));
        assert_eq!(sample_text(b"\0\0").as_deref(), Some(""));
        assert_eq!(sample_text(b"\0\x05Gr"), None);
        assert_eq!(sample_text(b"\0"), None);
    }
}
