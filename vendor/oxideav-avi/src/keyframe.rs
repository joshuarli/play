//! Keyframe detection from the start of a coded video frame, for files
//! whose index is missing and so can't say.

/// The most bytes [`is_keyframe`] needs of a frame. What comes before the
/// picture data (parameter sets, encoder notes) fits in well under that.
pub const HEAD_BYTES: usize = 4096;

/// Whether decoding can start at the frame that begins with `head`.
/// `None` when the codec isn't known here or the frame doesn't tell.
pub fn is_keyframe(codec: &str, head: &[u8]) -> Option<bool> {
    let at = |index: usize| head.get(index).copied();
    match codec {
        "mjpeg" => Some(true),
        "h264" => start_codes(head).find_map(|p| match at(p)? & 0x1f {
            5 => Some(true),
            1..=4 => Some(false),
            // A recovery point (payload type 6) with a recovery count of
            // zero: an intra picture in a stream with open groups.
            6 if at(p + 1) == Some(6) && at(p + 3)? & 0x80 != 0 => Some(true),
            _ => None,
        }),
        "hevc" => start_codes(head).find_map(|p| match (at(p)? >> 1) & 0x3f {
            16..=21 => Some(true),
            0..=9 => Some(false),
            _ => None,
        }),
        // Picture coding type 0 is an I picture.
        "mpeg4video" => start_codes(head).find_map(|p| match at(p)? {
            0xb6 => Some(at(p + 1)? >> 6 == 0),
            _ => None,
        }),
        // Here an I picture is type 1, after a ten bit reference.
        "mpeg1video" | "mpeg2video" => start_codes(head).find_map(|p| match at(p)? {
            0x00 => Some((at(p + 2)? >> 3) & 7 == 1),
            _ => None,
        }),
        "msmpeg4v1" => head.starts_with(&[0, 0, 1, 0]).then_some((at(4)? >> 1) & 3 == 0),
        "msmpeg4v2" | "msmpeg4v3" => Some(at(0)? >> 6 == 0),
        "h263" => {
            let is_picture = head.starts_with(&[0, 0]) && at(2)? & 0xfc == 0x80;
            // Format 7 has an extended header.
            (is_picture && (at(4)? >> 2) & 7 != 7).then_some(at(4)? & 2 == 0)
        }
        "vp8" => Some(at(0)? & 1 == 0),
        "vp9" => {
            let first = at(0)?;
            // Two bits of marker, two of profile, one reserved in profile 3.
            let shift = if first & 0x30 == 0x30 { 1 } else { 0 };
            let is_shown_again = first & (0x08 >> shift) != 0;
            (first >> 6 == 2).then_some(!is_shown_again && first & (0x04 >> shift) == 0)
        }
        "av1" => av1_is_keyframe(head),
        _ => None,
    }
}

/// The positions right after each `00 00 01`.
fn start_codes(head: &[u8]) -> impl Iterator<Item = usize> + '_ {
    let is_code = |(_, bytes): &(usize, &[u8])| *bytes == [0, 0, 1];
    head.windows(3).enumerate().filter(is_code).map(|(index, _)| index + 3)
}

/// A sequence header comes with each keyframe, before the frame.
fn av1_is_keyframe(head: &[u8]) -> Option<bool> {
    let mut pos = 0;
    loop {
        let header = *head.get(pos)?;
        match (header >> 3) & 15 {
            1 => return Some(true),
            3 | 6 => return Some(false),
            _ if header & 2 == 0 => return None,
            _ => (),
        }
        pos += if header & 4 != 0 { 2 } else { 1 };
        let mut size = 0usize;
        for shift in (0..28).step_by(7) {
            let byte = *head.get(pos)?;
            pos += 1;
            size |= usize::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                break;
            }
        }
        pos += size;
    }
}
