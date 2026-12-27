use std::path::Path;

use player_media::{HwRequest, MediaSession, VideoSession};
use player_tui::{COVER_SIZE, Cover};

pub fn cover_art(path: &Path) -> Option<Cover> {
    let session = MediaSession::open(path).ok()?;
    let attachment = session.cover().ok()??;
    let mut decoder = VideoSession::open(path, attachment.stream_index, HwRequest::None).ok()?;
    decoder.send(&attachment.data, Some(0.0)).ok()?;
    let frame = decoder.receive().ok()??;
    let pixels = frame.to_rgb24(COVER_SIZE as i32, COVER_SIZE as i32).ok()?;
    Cover::new(pixels)
}

pub(crate) fn gui_cover(path: impl AsRef<Path>) -> Result<Option<player_engine::video::PresentedFrame>, String> {
    let media = MediaSession::open(path).map_err(|error| error.to_string())?;
    let Some(attachment) = media.cover().map_err(|error| error.to_string())? else {
        return Ok(None);
    };
    let mut decoder = VideoSession::open_shared(&media, attachment.stream_index, HwRequest::None)?;
    if !decoder.send(&attachment.data, Some(0.0))? {
        return Err("cover decoder did not accept its image".to_owned());
    }
    let frame = decoder.receive()?.ok_or("cover decoder returned no image")?;
    player_engine::video::PresentedFrame::from_frame(frame, 0.0, 0).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gui_cover_keeps_image_dimensions_and_owned_planes() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.work/fixtures");
        for name in ["audio-cover.flac", "audio-cover-jpeg.mp3"] {
            let frame = gui_cover(root.join(name).to_str().unwrap()).unwrap().unwrap();
            assert!(frame.width > 0 && frame.height > 0);
            assert!(frame.planes().unwrap().iter().all(|plane| !plane.data.is_empty()));
        }
        assert!(gui_cover(root.join("audio-flac.flac").to_str().unwrap()).unwrap().is_none());
    }
    #[test]
    fn the_front_cover_is_shown_even_if_another_picture_comes_first() {
        let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../player-media/tests/fixtures");
        let sound = std::fs::read(fixtures.join("joined.mp3")).unwrap();
        let picture = |usage: u8, kind: &str| {
            let image = std::fs::read(fixtures.join(format!("cover-{kind}.jpg"))).unwrap();
            let frame = [&b"\0image/jpeg\0"[..], &[usage, 0], &image].concat();
            [&b"APIC"[..], &(frame.len() as u32).to_be_bytes(), &[0, 0], &frame].concat()
        };
        // 3 is the front cover, 4 the back cover and 6 the disc.
        for (pictures, is_gray) in [
            ([(4, "444"), (6, "444"), (3, "gray")], true),
            ([(4, "gray"), (6, "444"), (5, "444")], true),
            ([(3, "444"), (4, "gray"), (6, "gray")], false),
        ] {
            let tag = pictures.map(|(usage, kind)| picture(usage, kind)).concat();
            let size = [21, 14, 7, 0].map(|shift| (tag.len() >> shift) as u8 & 0x7f);
            let path = std::env::temp_dir().join(format!("covers-{}.mp3", std::process::id()));
            std::fs::write(&path, [&b"ID3\x03\0\0"[..], &size, &tag, &sound].concat()).unwrap();
            let cover = cover_art(&path);
            std::fs::remove_file(path).unwrap();
            let pixels = cover.unwrap().pixels;
            assert_eq!(pixels.chunks_exact(3).all(|pixel| pixel[0].abs_diff(pixel[2]) < 8), is_gray, "{pictures:?}");
        }
    }

    /// A cover that is red on the left and blue on the right, in each way that a JPEG can store its colours.
    #[test]
    fn covers_show_whatever_the_kind_of_jpeg() {
        let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../player-media/tests/fixtures");
        let sound = std::fs::read(fixtures.join("joined.mp3")).unwrap();
        for kind in ["444", "440", "422", "411", "cmyk", "gray"] {
            let image = std::fs::read(fixtures.join(format!("cover-{kind}.jpg"))).unwrap();
            // An ID3 tag with the front cover alone.
            let frame = [&b"\0image/jpeg\0\x03\0"[..], &image].concat();
            let mut tag = [&b"APIC"[..], &(frame.len() as u32).to_be_bytes(), &[0, 0], &frame].concat();
            let len = tag.len() as u32;
            let head = [&b"ID3\x03\0\0"[..], &[0, 0, (len >> 7) as u8, (len & 0x7f) as u8]].concat();
            tag.splice(..0, head);
            let path = std::env::temp_dir().join(format!("cover-{}-{kind}.mp3", std::process::id()));
            std::fs::write(&path, [&tag[..], &sound].concat()).unwrap();

            let cover = cover_art(&path).unwrap_or_else(|| panic!("{kind} has no cover"));
            let at = |x: usize| {
                let index = (COVER_SIZE / 2 * COVER_SIZE + x) * 3;
                [cover.pixels[index], cover.pixels[index + 1], cover.pixels[index + 2]]
            };
            let (left, right) = if kind == "gray" { ([96; 3], [66; 3]) } else { ([230, 40, 30], [20, 60, 220]) };
            for (seen, wanted) in [(at(COVER_SIZE / 8), left), (at(COVER_SIZE * 7 / 8), right)] {
                let is_near = seen.iter().zip(wanted).all(|(seen, wanted)| seen.abs_diff(wanted) <= 8);
                assert!(is_near, "{kind}: {seen:?} is not {wanted:?}");
            }

            let frame = gui_cover(&path).unwrap().unwrap();
            assert_eq!((frame.width, frame.height), (32, 32), "{kind}");
            assert!(frame.planes().unwrap().iter().all(|plane| !plane.data.is_empty()), "{kind}");
            let _ = std::fs::remove_file(path);
        }
    }
}
