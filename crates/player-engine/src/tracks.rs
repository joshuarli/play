//! Which tracks of a file can be played.

use crate::video::EngineVideo;
use player_audio::decode::PacketDecoder;
use player_media::{HwRequest, MediaSession, StreamInfo, StreamKind};

pub struct Tracks {
    /// The tracks that can be played, and those that hold neither sound nor picture.
    pub streams: Vec<StreamInfo>,
    /// The names of the sound and picture tracks, and those of an unknown kind, that can't. If a track's codec is
    /// known, its decoder's error is there too.
    pub left_out: Vec<String>,
}

/// The position of the track to start with: the first one that the file marks as such, or else the first.
pub fn starting<'a>(streams: impl Iterator<Item = &'a StreamInfo> + Clone) -> Option<usize> {
    streams.clone().position(|stream| stream.default).or_else(|| streams.clone().next().map(|_| 0))
}

/// Also has the session ignore the tracks that are left out. Fails if there are any and no sound or picture is left to
/// play.
pub fn readable(session: &mut MediaSession) -> Result<Tracks, String> {
    let mut streams = session.streams();
    let mut errors = Vec::new();
    streams.retain(|stream| {
        let opened = match stream.kind {
            StreamKind::Audio if stream.sample_rate <= 0 => Err("no sample rate".to_owned()),
            StreamKind::Audio => PacketDecoder::open(stream, stream.sample_rate as u32).map(drop),
            // This opens with any settings, and starting its threads takes some milliseconds.
            StreamKind::Video if stream.codec_name == "av1" => Ok(()),
            // The hardware decoders are for codecs that have a software decoder too.
            StreamKind::Video if !stream.attached => EngineVideo::open(session, stream.index, HwRequest::None).map(drop),
            _ => Ok(()),
        };
        if let Err(error) = &opened && !stream.codec_name.starts_with("unknown") {
            errors.push((stream.index, error.clone()));
        }
        opened.is_ok()
    });
    let left_out: Vec<usize> = (0..session.track_count())
        .filter(|index| !streams.iter().any(|stream| stream.index == *index))
        .collect();
    let names: Vec<String> = left_out
        .iter()
        .filter(|index| !session.is_chapters(**index))
        .map(|index| {
            let name = session.track_name(*index);
            match errors.iter().find(|(of, _)| of == index) {
                Some((_, error)) => format!("{name}: {error}"),
                None => name,
            }
        })
        .collect();
    let is_playable =
        |stream: &StreamInfo| stream.kind == StreamKind::Audio || stream.kind == StreamKind::Video && !stream.attached;
    if !names.is_empty() && !streams.iter().any(is_playable) {
        return Err(format!("cannot read {}", names.join(", ")));
    }
    session.leave_out(left_out);
    Ok(Tracks { streams, left_out: names })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SchedulerEngine, StartState};
    use player_audio::sink::SinkKind;

    const TWO_SOUNDS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../player-media/tests/fixtures/two-sounds.mkv");

    /// Opens a copy of a file with some of its bytes replaced.
    fn read_with(path: &str, changes: &[(&[u8], &[u8])]) -> Result<Tracks, String> {
        let mut bytes = std::fs::read(path).unwrap();
        for (old, new) in changes {
            assert_eq!(old.len(), new.len());
            let places: Vec<_> = (0..bytes.len()).filter(|&at| bytes[at..].starts_with(old)).collect();
            assert!(!places.is_empty());
            for at in places {
                bytes[at..at + new.len()].copy_from_slice(new);
            }
        }
        let name = format!("play-tracks-{}-{:?}", std::process::id(), std::thread::current().id());
        let copy = std::env::temp_dir().join(name);
        std::fs::write(&copy, bytes).unwrap();
        let mut session = MediaSession::open(&copy).map_err(|error| error.to_string());
        std::fs::remove_file(&copy).unwrap();
        readable(session.as_mut().map_err(|error| error.clone())?)
    }

    fn indexes(tracks: &Tracks) -> Vec<usize> {
        tracks.streams.iter().map(|stream| stream.index).collect()
    }

    #[test]
    fn a_track_without_a_decoder_is_left_out_and_the_rest_plays() {
        let tracks = read_with(TWO_SOUNDS, &[]).unwrap();
        assert_eq!((indexes(&tracks), tracks.left_out), (vec![0, 2], vec!["track 2 (A_AC3)".to_owned()]));

        let start = StartState { volume: 0.0, ..StartState::default() };
        let engine = SchedulerEngine::load_null_video(TWO_SOUNDS, SinkKind::Null, start).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let status = loop {
            engine.drain_frames();
            let status = engine.snapshot();
            if status.ended || std::time::Instant::now() > deadline {
                break status;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        assert!(status.ended && !status.failed && status.decoded == 5, "{status:?}");
        assert_eq!(status.tracks.iter().map(|track| track.src_id).collect::<Vec<_>>(), [3, 1]);
        assert!(status.audio_output.is_some());
    }

    #[test]
    fn mpng_requires_a_bitmap_header_and_matching_fourcc() {
        let film = concat!(env!("CARGO_MANIFEST_DIR"), "/../player-media/tests/fixtures/mpng.mkv");
        let unknown = read_with(film, &[(b"MPNG", b"WVC1")]).err().unwrap();
        assert_eq!(unknown, "unsupported: cannot read track 1 (V_MS/VFW/FOURCC WVC1)");
        let short = read_with(film, &[(b"\x28\0\0\0\x10\0\0\0", b"\x14\0\0\0\x10\0\0\0")]).err().unwrap();
        assert_eq!(short, "unsupported: cannot read track 1 (V_MS/VFW/FOURCC MPNG)");
    }

    #[test]
    fn a_file_without_a_track_to_play_names_them_all() {
        let error = read_with(TWO_SOUNDS, &[(b"V_MPEG4/ISO/AVC", b"V_MPEG4/ISO/XYZ"), (b"A_AAC", b"A_DTS")]).err().unwrap();
        assert_eq!(error, "cannot read track 1 (V_MPEG4/ISO/XYZ), track 2 (A_AC3), track 3 (A_DTS)");
    }

    #[test]
    fn an_avi_plays_without_the_picture_or_the_sound_that_cannot_be_read() {
        let film = concat!(env!("CARGO_MANIFEST_DIR"), "/../../.work/fixtures/mpeg4.avi");
        let sound = read_with(film, &[(b"FMP4", b"HFYU")]).unwrap();
        assert_eq!((indexes(&sound), sound.left_out), (vec![1], vec!["track 1 (HFYU)".to_owned()]));
        // The tag of MP3 in the sound's format, which its number of channels and its rate follow.
        let picture = read_with(film, &[(b"strf\x1e\0\0\0\x55\0", b"strf\x1e\0\0\0\0\x20")]).unwrap();
        assert_eq!((indexes(&picture), picture.left_out.len()), (vec![0], 1));
    }

    /// It isn't there to be played, so nothing is missing.
    #[test]
    fn a_track_of_chapters_is_left_out_without_a_word() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../player-media/tests/fixtures/chapters.m4a");
        let tracks = read_with(path, &[]).expect("plays");
        assert_eq!((indexes(&tracks), tracks.left_out), (vec![0], Vec::<String>::new()));
        let tracks = read_with(path, &[(b"chap", b"none")]).expect("plays");
        assert_eq!(tracks.left_out, ["track 2 (text)"]);
    }

    #[test]
    fn a_track_with_damaged_settings_is_left_out_with_the_reason() {
        let tracks = read_with(TWO_SOUNDS, &[(b"\x85\x11\x88V\xe5\0", b"\x85\xff\xff\xff\xff\xff")]).unwrap();
        assert_eq!(indexes(&tracks), [0]);
        assert!(tracks.left_out[1].starts_with("track 3 (A_AAC): "), "{:?}", tracks.left_out);
    }

    #[test]
    fn tracks_that_are_left_out_change_neither_the_length_nor_a_seek() {
        for name in ["long-ac3.mp4", "long-ac3.avi"] {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../player-media/tests/fixtures").join(name);
            let mut session = MediaSession::open(path).unwrap();
            assert!(session.duration_seconds().unwrap() > 5.9, "{name}");
            let tracks = readable(&mut session).unwrap();
            assert_eq!((indexes(&tracks), tracks.left_out.len()), (vec![1, 2], 1), "{name}");
            let length = session.duration_seconds().unwrap();
            assert!((2.0..2.3).contains(&length), "{name}: {length}");

            session.seek_seconds(1.9).unwrap();
            let picture = loop {
                let packet = session.read_packet().unwrap();
                if packet.stream_index == 1 {
                    break packet.pts_seconds.unwrap();
                }
            };
            assert!((1.0..=1.9).contains(&picture), "{name}: {picture}");
        }
    }
}
