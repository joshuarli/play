//! Plays damaged copies of the fixtures with a clock of its own, and compares them with the whole file.

use super::*;
use std::cell::RefCell;
use std::rc::Rc;

/// Plays at the pace of a clock that only the test moves.
#[derive(Default)]
struct Speaker {
    now: f64,
    /// When the samples that were written before have been played.
    played_until: f64,
    /// When each write is heard, and its first channel.
    writes: Vec<(f64, Vec<f32>)>,
}

struct TestSink {
    speaker: Rc<RefCell<Speaker>>,
    channels: usize,
    rate: u32,
}

impl AudioSink for TestSink {
    fn write(&mut self, frames: &[f32]) -> Result<(), String> {
        let mut speaker = self.speaker.borrow_mut();
        let start = speaker.played_until.max(speaker.now);
        speaker.played_until = start + (frames.len() / self.channels) as f64 / f64::from(self.rate);
        speaker.writes.push((start, frames.iter().step_by(self.channels).copied().collect()));
        Ok(())
    }
    fn channels(&self) -> usize {
        self.channels
    }
    fn rate(&self) -> u32 {
        self.rate
    }
    fn queued_frames(&self) -> u64 {
        let speaker = self.speaker.borrow();
        ((speaker.played_until - speaker.now).max(0.0) * f64::from(self.rate)).round() as u64
    }
    fn pause(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn resume(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn flush(&mut self) -> Result<(), String> {
        let mut speaker = self.speaker.borrow_mut();
        speaker.played_until = speaker.now;
        Ok(())
    }
}

struct Picture {
    pts: f64,
    /// The position in the film when it was shown.
    shown_at: f64,
    luma: Vec<u8>,
}

struct Playback {
    state: State,
    damage: Option<String>,
    steps: u64,
    position: f64,
    rate: f64,
    /// The first channel of what was heard, by the position in the film.
    sound: Vec<f32>,
    pictures: Vec<Picture>,
}

const STEP_LIMIT: u64 = 200_000;

fn play(path: &Path) -> Result<Playback, String> {
    let demux = EngineDemux::open(path)?;
    let speaker = Rc::new(RefCell::new(Speaker::default()));
    let info = demux.selected_audio_stream().and_then(|stream| demux.stream_info(stream));
    let (rate, layout) = match &info {
        Some(info) => (info.sample_rate as u32, player_audio::decode::target_layout(info)?),
        None => (48_000, player_audio::mix::Layout::Stereo),
    };
    let audio = match &info {
        Some(info) => EngineAudio::open(info, rate, layout)?,
        None => EngineAudio::silent(rate),
    };
    let channels = layout.channels();
    let output = EngineOutput {
        sink: Box::new(TestSink { speaker: speaker.clone(), channels, rate }),
        written: 0,
        volume: 1.0,
        muted: false,
        stretch: player_audio::stretch::TimeStretch::new(rate, channels),
        finishing: false,
    };
    let (frames_tx, frames_rx) = mpsc::sync_channel(1024);
    let video = match demux.selected_video() {
        Some(stream) => EngineVideo::open(demux.session(), stream, player_media::HwRequest::None)?.0,
        None => EngineVideo::passive(),
    };
    let video_out = EngineVideoOutput::open(video.shared(), frames_tx);
    let mut scheduler = EngineScheduler::new(demux, audio, video, output, video_out);
    scheduler.enable_video_preroll();
    scheduler.open();
    let mut now = 0.0;
    let mut pictures = Vec::new();
    let mut positions = Vec::new();
    while !matches!(scheduler.state(), State::Ended | State::Error) && scheduler.stats().steps < STEP_LIMIT {
        speaker.borrow_mut().now = now;
        scheduler.step(now);
        positions.push((now, scheduler.clock_position(now)));
        while let Ok(frame) = frames_rx.try_recv() {
            let planes = frame.planes()?;
            let rows = planes[0].data.chunks(planes[0].stride).take(planes[0].height as usize);
            let luma = rows.flat_map(|row| &row[..planes[0].width as usize]).copied().collect();
            pictures.push(Picture { pts: frame.pts, shown_at: scheduler.clock_position(now), luma });
        }
        now += scheduler.next_wakeup(now).unwrap_or(MAX_WAIT_SECONDS).clamp(0.0001, MAX_WAIT_SECONDS);
    }
    let mut sound = Vec::new();
    for (start, samples) in &speaker.borrow().writes {
        let after = positions.partition_point(|(now, _)| now < start).min(positions.len() - 1);
        let (at, position) = positions[after];
        let index = ((position + start - at).max(0.0) * f64::from(rate)).round() as usize;
        // Rounding must not tear apart what is heard without a break.
        let index = if index.abs_diff(sound.len()) < rate as usize / 1000 { sound.len() } else { index };
        sound.resize(sound.len().max(index + samples.len()), 0.0);
        sound[index..index + samples.len()].copy_from_slice(samples);
    }
    Ok(Playback {
        state: scheduler.state(),
        damage: scheduler.damage().map(str::to_owned),
        steps: scheduler.stats().steps,
        position: scheduler.clock_position(now),
        rate: f64::from(rate),
        sound,
        pictures,
    })
}

/// Overwrites a part of the file with zeros, noise or ones. Where, how much and with what comes from the seed.
fn damage(bytes: &mut [u8], seed: u64) -> String {
    let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 8) as usize
    };
    (0..8).for_each(|_| _ = next());
    let length = [16, 512, 2048, 16384][next() % 4].min(bytes.len() / 8);
    let kind = next() % 3;
    let start = next() % (bytes.len() - length);
    for byte in &mut bytes[start..start + length] {
        *byte = [0, next() as u8, 0xff][kind];
    }
    format!("seed {seed}: {length} bytes at {start} are {}", ["zeros", "noise", "ones"][kind])
}

#[derive(Debug)]
struct Comparison {
    /// Seconds of sound that are as in the whole file, silent, or something else.
    same: f64,
    silent: f64,
    other: f64,
    /// The furthest that sound was heard from its time.
    worst_shift: f64,
    /// Pictures as in the whole file, changed, and missing.
    good: usize,
    changed: usize,
    missing: usize,
    /// The furthest a picture was shown from its time.
    worst_delay: f64,
}

fn compare(whole: &Playback, played: &Playback) -> Comparison {
    let mut result = Comparison { same: 0.0, silent: 0.0, other: 0.0, worst_shift: 0.0, good: 0, changed: 0, missing: 0, worst_delay: 0.0 };
    // Sound is the same when it is like the whole file's at the same time or up to 60 ms from it.
    let window = (whole.rate * 0.05) as usize;
    let reach = (whole.rate * 0.06) as isize;
    let likeness = |heard: &[f32], start: isize| {
        let Some(expected) = usize::try_from(start).ok().and_then(|start| whole.sound.get(start..start + heard.len())) else {
            return 0.0;
        };
        let (mut product, mut a, mut b) = (0.0f64, 1e-9f64, 1e-9f64);
        for (x, y) in heard.iter().zip(expected).map(|(x, y)| (f64::from(*x), f64::from(*y))) {
            product += x * y;
            a += x * x;
            b += y * y;
        }
        product / (a * b).sqrt()
    };
    for start in (0..whole.sound.len().saturating_sub(window)).step_by(window) {
        let heard = played.sound.get(start..start + window).unwrap_or_default();
        let peak = heard.iter().fold(0.0f32, |peak, sample| peak.max(sample.abs()));
        let seconds = window as f64 / whole.rate;
        if peak < 0.002 {
            result.silent += seconds;
            continue;
        }
        let shift = (0..=reach).flat_map(|shift| [shift, -shift]).find(|shift| likeness(heard, start as isize + shift) > 0.999);
        match shift {
            Some(shift) => {
                result.same += seconds;
                result.worst_shift = result.worst_shift.max(shift.unsigned_abs() as f64 / whole.rate);
            }
            None => result.other += seconds,
        }
    }
    for expected in &whole.pictures {
        match played.pictures.iter().find(|picture| (picture.pts - expected.pts).abs() < 0.0005) {
            None => result.missing += 1,
            Some(picture) => {
                let difference: u64 = picture.luma.iter().zip(&expected.luma).map(|(a, b)| u64::from(a.abs_diff(*b))).sum();
                let is_good = difference <= expected.luma.len() as u64;
                *(if is_good { &mut result.good } else { &mut result.changed }) += 1;
                result.worst_delay = result.worst_delay.max((picture.shown_at - picture.pts).abs());
            }
        }
    }
    result
}

fn copy_of(bytes: &[u8]) -> PathBuf {
    let name = format!("play-damage-{}-{:?}", std::process::id(), thread::current().id());
    let path = std::env::temp_dir().join(name);
    std::fs::write(&path, bytes).expect("writes");
    path
}

/// The survey below has more to say about a seed that fails here.
#[test]
fn damage_leaves_a_gap_and_the_rest_stays_in_time() {
    for name in ["chirp.mp4", "chirp.mkv", "chirp.avi"] {
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../player-media/tests/fixtures").join(name);
        let bytes = std::fs::read(&file).expect("reads");
        let whole = play(&file).expect("the whole file opens");
        assert_eq!((whole.state, whole.pictures.len(), whole.damage.as_deref()), (State::Ended, 100, None), "{name}");
        let (mut opened, mut same, mut good) = (0, 0.0, 0);
        // The last three once left nothing to play.
        for seed in (1..=60).chain([320, 367, 658]) {
            let mut damaged = bytes.clone();
            let what = format!("{name}, {}", damage(&mut damaged, seed));
            let path = copy_of(&damaged);
            let played = play(&path);
            std::fs::remove_file(&path).expect("removes");
            let Ok(played) = played else {
                continue;
            };
            assert_eq!(played.state, State::Ended, "{what}");
            assert!(played.steps < whole.steps * 2, "{what}: {} steps", played.steps);
            assert!(played.position < whole.position + 0.1, "{what}: ends at {}", played.position);
            let result = compare(&whole, &played);
            assert!(result.worst_shift < 0.05, "{what}: sound is {} s from its time", result.worst_shift);
            assert!(result.worst_delay < 0.1, "{what}: a picture is {} s from its time", result.worst_delay);
            opened += 1;
            same += result.same;
            good += result.good;
        }
        // What can't open has damage where the file says what is in it.
        assert!(opened >= 45, "{name}: {opened} opened");
        let (same, good) = (same / f64::from(opened), good / opened as usize);
        assert!(same > 3.0 && good >= 70, "{name}: {same} s of sound and {good} pictures on average");
    }
}

/// Prints what becomes of files of your own, and which seeds are worth a look:
/// `PLAY_DAMAGE="SEEDS FILE..." cargo test -p player-engine --lib survey -- --ignored --nocapture`.
#[test]
#[ignore = "prints instead of checking"]
fn survey() {
    let arguments = std::env::var("PLAY_DAMAGE").expect("the number of seeds and the files");
    let mut arguments = arguments.split(' ');
    let seeds: u64 = arguments.next().and_then(|seeds| seeds.parse().ok()).expect("the number of seeds");
    for file in arguments {
        let bytes = std::fs::read(file).expect("reads");
        let whole = play(Path::new(file)).expect("the whole file opens");
        println!("{file}: {:?} at {:.2} s, {} pictures, damage {:?}", whole.state, whole.position, whole.pictures.len(), whole.damage);
        let mut opened = 0;
        for seed in 1..=seeds {
            let mut damaged = bytes.clone();
            let what = damage(&mut damaged, seed);
            let path = copy_of(&damaged);
            let played = play(&path);
            std::fs::remove_file(&path).expect("removes");
            let Ok(played) = played else {
                continue;
            };
            opened += 1;
            let result = compare(&whole, &played);
            if played.state != State::Ended || result.worst_delay > 0.05 || result.worst_shift > 0.03 || result.silent > 1.0 {
                println!("   {what}: {:?} at {:.2} s in {} steps, {:?}\n      {result:.3?}", played.state, played.position, played.steps, played.damage);
            }
        }
        println!("   {opened} of {seeds} open");
    }
}
