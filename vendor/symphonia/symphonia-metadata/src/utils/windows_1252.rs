// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Text in Windows-1252, which programs for Windows write where the standard says ISO/IEC 8859-1.

use std::char;

/// The characters of the bytes from 0x80 to 0x9f, which ISO/IEC 8859-1 has for control codes. Five of them mean nothing.
const FROM_0X80: [char; 32] = [
    '€', '\u{fffd}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{fffd}', 'Ž',
    '\u{fffd}', '\u{fffd}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{fffd}',
    'ž', 'Ÿ',
];

pub fn decode_byte(byte: u8) -> char {
    match byte {
        0x80..=0x9f => FROM_0X80[usize::from(byte - 0x80)],
        _ => char::from(byte),
    }
}

/// Decodes text that has no stated encoding: UTF-8 if it is valid, and Windows-1252 otherwise.
pub fn decode_utf8_or_windows_1252(buf: &[u8]) -> String {
    match std::str::from_utf8(buf) {
        Ok(text) => text.to_owned(),
        Err(_) => buf.iter().copied().map(decode_byte).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verify_decode_utf8_or_windows_1252() {
        assert_eq!(decode_utf8_or_windows_1252("Caf\u{e9}".as_bytes()), "Caf\u{e9}");
        assert_eq!(decode_utf8_or_windows_1252(b"Caf\xe9 \x96 Don\x92t"), "Caf\u{e9} \u{2013} Don\u{2019}t");
    }
}
