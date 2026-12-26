//! Which video packets decoding can start at, and which can be left out, told from the packets themselves.

use crate::StreamInfo;
use oxideav_avi::keyframe::is_keyframe;

/// The parameters and notes before a picture fit in well under this.
const HEAD_BYTES: usize = 16 * 1024;

pub struct KeyPictures {
    codec: String,
    /// The bytes that give the length of each part of a packet. Without them, start codes separate the parts.
    length_bytes: Option<usize>,
}

impl KeyPictures {
    pub fn of(stream: &StreamInfo) -> Self {
        // The two configuration records differ in where they keep the length.
        let length_at = match stream.codec_name.as_str() {
            "h264" => 4,
            "hevc" => 21,
            _ => usize::MAX,
        };
        let is_record = stream.extradata.first() == Some(&1);
        KeyPictures {
            codec: match stream.codec_name.as_str() {
                "mpeg4" => "mpeg4video".to_owned(),
                name => name.to_owned(),
            },
            length_bytes: stream.extradata.get(length_at).filter(|_| is_record).map(|byte| usize::from(byte & 3) + 1),
        }
    }

    /// Every packet will do if the codec isn't known here.
    pub fn has(&self, packet: &[u8]) -> bool {
        let is_known = matches!(self.codec.as_str(), "h264" | "hevc" | "mpeg4video" | "vp9" | "av1");
        let head = &packet[..packet.len().min(HEAD_BYTES)];
        match self.length_bytes {
            Some(length_bytes) => is_keyframe(&self.codec, &with_start_codes(packet, length_bytes)),
            None => is_keyframe(&self.codec, head),
        }
        .unwrap_or(!is_known)
    }

    /// Whether no other picture is built from the one in this packet, so that it can be left out alone.
    pub fn is_unused_by_others(&self, packet: &[u8]) -> bool {
        let heads = self.length_bytes.map(|length_bytes| with_start_codes(packet, length_bytes));
        let head = heads.as_deref().unwrap_or(&packet[..packet.len().min(HEAD_BYTES)]);
        let mut parts = head.windows(5).filter(|bytes| bytes.starts_with(&[0, 0, 1])).map(|bytes| (bytes[3], bytes[4]));
        match self.codec.as_str() {
            "h264" => parts.find(|(kind, _)| (1..=5).contains(&(kind & 0x1f))).is_some_and(|(kind, _)| kind & 0x60 == 0),
            // The even kinds under 16 are for pictures that those of the same layer don't use.
            "hevc" => parts
                .map(|(kind, layer)| (kind >> 1 & 0x3f, layer & 7))
                .find(|(kind, _)| *kind < 32)
                .is_some_and(|(kind, layer)| kind < 16 && kind % 2 == 0 && layer > 1),
            "mpeg4video" => parts.find(|(kind, _)| *kind == 0xb6).is_some_and(|(_, picture)| picture >> 6 == 2),
            _ => false,
        }
    }
}

/// The first bytes of each part of a packet, each after a start code.
fn with_start_codes(packet: &[u8], length_bytes: usize) -> Vec<u8> {
    let mut heads = Vec::new();
    let mut rest = packet;
    while let Some((length, after)) = rest.split_at_checked(length_bytes) {
        let length = length.iter().fold(0usize, |length, byte| length << 8 | usize::from(*byte));
        let part = &after[..length.min(after.len())];
        heads.extend_from_slice(&[0, 0, 1]);
        // A picture's kind, or a recovery point, is in the first bytes.
        heads.extend_from_slice(&part[..part.len().min(8)]);
        rest = after.get(length..).unwrap_or_default();
    }
    heads
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The kinds of pictures in a file: K for one that decoding can start at, b for one that no other is built from.
    fn kinds(name: &str) -> String {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name);
        let mut session = crate::MediaSession::open(path).unwrap();
        let pictures = KeyPictures::of(&session.streams()[0]);
        let mut kinds = String::new();
        while let Ok(packet) = session.read_packet() {
            if packet.stream_index == 0 {
                kinds.push(match (pictures.has(&packet.data), pictures.is_unused_by_others(&packet.data)) {
                    (true, false) => 'K',
                    (false, true) => 'b',
                    (false, false) => '.',
                    (true, true) => '?',
                });
            }
        }
        kinds
    }

    #[test]
    fn tells_the_pictures_that_decoding_can_start_at() {
        for (name, expected) in [("chirp.mp4", 4), ("chirp.mkv", 4), ("chirp.avi", 5)] {
            let kinds = kinds(name);
            assert_eq!(kinds.len(), 100, "{name}");
            let keys: Vec<_> = kinds.match_indices('K').map(|(index, _)| index).collect();
            assert_eq!((keys.len(), keys[0]), (expected, 0), "{name}: {kinds}");
            assert!(kinds.contains('b') && !kinds.contains('?'), "{name}: {kinds}");
        }
    }
}
