//! Which tracks of a file can be played.

use crate::video::EngineVideo;
use player_audio::decode::PacketDecoder;
use player_media::{HwRequest, MediaSession, StreamInfo, StreamKind};

pub struct Tracks {
    /// The tracks that can be played, and those that hold neither sound nor picture.
    pub streams: Vec<StreamInfo>,
    /// The names of the sound and picture tracks, and those of an unknown kind, that can't.
    pub left_out: Vec<String>,
}

/// Fails if tracks were left out and no sound or picture is left to play.
pub fn readable(session: &MediaSession) -> Result<Tracks, String> {
    let mut streams = session.streams();
    streams.retain(|stream| match stream.kind {
        StreamKind::Audio => {
            stream.sample_rate > 0 && PacketDecoder::open(stream, stream.sample_rate as u32).is_ok()
        }
        // The hardware decoders are for codecs that have a software decoder too.
        StreamKind::Video => stream.attached || EngineVideo::open(session, stream.index, HwRequest::None).is_ok(),
        _ => true,
    });
    let left_out: Vec<String> = (0..session.track_count())
        .filter(|index| !streams.iter().any(|stream| stream.index == *index))
        .map(|index| session.track_name(index))
        .collect();
    let is_playable =
        |stream: &StreamInfo| stream.kind == StreamKind::Audio || stream.kind == StreamKind::Video && !stream.attached;
    if !left_out.is_empty() && !streams.iter().any(is_playable) {
        return Err(format!("cannot read {}", left_out.join(", ")));
    }
    Ok(Tracks { streams, left_out })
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
        let session = MediaSession::open(&copy).map_err(|error| error.to_string());
        std::fs::remove_file(&copy).unwrap();
        readable(&session?)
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
}
