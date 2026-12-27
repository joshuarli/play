//! Random playback sessions over the simulation, checked against rules that must always hold.
//!
//! A seed always gives the same session. To look further than the test does, raise `SEEDS`.

use super::*;

const SEEDS: std::ops::Range<u64> = 0..3000;
const SUB_STREAMS: [usize; 2] = [200, 201];
/// Commands are due on this grid.
const TICK: f64 = 0.01;
const ROUNDING: f64 = 0.001;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Act {
    Pause(bool),
    Seek(f64, SeekPrecision),
    Speed(f64),
    Audio(usize),
    NoAudio,
    Sub(Option<usize>),
}

#[derive(Debug)]
struct Session {
    duration: f64,
    fps: f64,
    /// Seconds per audio packet, 0 without audio.
    audio: f64,
    audio_streams: usize,
    audio_end: f64,
    audio_gap: (f64, f64),
    video_end: f64,
    keyframes: f64,
    reorder: bool,
    delay: usize,
    /// The packets that can't be decoded, by how many came before them.
    video_damage: std::ops::Range<usize>,
    audio_damage: std::ops::Range<usize>,
    subs: usize,
    /// Subtitle stream, start and end of each cue. Every cue has its own text.
    cues: Vec<(usize, f64, f64)>,
    /// Commands by tick. Those of one tick run in one step, as in the worker.
    acts: Vec<(usize, Act)>,
    /// Which seeks of the demuxer fail, over and over.
    failing_seeks: &'static [bool],
}

struct Random(u64);

impl Random {
    /// SplitMix64.
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        mixed ^ (mixed >> 31)
    }

    fn below(&mut self, count: usize) -> usize {
        (self.next() % count as u64) as usize
    }

    fn pick<T: Copy>(&mut self, all: &[T]) -> T {
        all[self.below(all.len())]
    }

    fn one_in(&mut self, count: usize) -> bool {
        self.below(count) == 0
    }
}

impl Session {
    fn new(seed: u64) -> Self {
        let mut random = Random(seed);
        let duration = random.pick(&[0.2, 1.0, 2.0, 3.0]);
        let mut fps = random.pick(&[0.0, 10.0, 24.0, 25.0, 50.0, 60.0]);
        let audio = random.pick(&[0.0, 0.02, 0.04, 0.1]);
        if fps == 0.0 && audio == 0.0 {
            fps = 25.0;
        }
        let both = fps > 0.0 && audio > 0.0;
        let part = |random: &mut Random| if both && random.one_in(4) { duration / 2.0 } else { duration };
        let (audio_end, video_end) = (part(&mut random), part(&mut random));
        let audio_gap = if both { random.pick(&[(0.0, 0.0), (0.0, 0.0), (0.0, 0.4), (0.3, 0.9), (0.5, 2.5)]) } else { (0.0, 0.0) };
        let reorder = fps > 0.0 && random.one_in(3);
        let mut acts: Vec<(usize, Act)> = Vec::new();
        for _ in 0..random.below(7) {
            let at = random.below((duration / TICK) as usize + 40);
            let act = match random.below(12) {
                0..=2 => Act::Pause(true),
                3 => Act::Pause(false),
                4..=7 => {
                    let precision = if random.one_in(3) { SeekPrecision::Keyframe } else { SeekPrecision::Exact };
                    Act::Seek(random.below((duration * 100.0) as usize + 30) as f64 / 100.0, precision)
                }
                8 => Act::Speed(random.pick(&[0.5, 1.0, 1.5, 2.0])),
                9 => Act::Audio(random.below(3)),
                // Without audio, an audio-only file never ends (PLAY-88).
                10 if fps > 0.0 => Act::NoAudio,
                _ => Act::Sub(random.pick(&[None, Some(0), Some(1)])),
            };
            acts.push((at, act));
        }
        acts.sort_by_key(|(at, _)| *at);
        let damage = |random: &mut Random| {
            if !random.one_in(12) {
                return 0..0;
            }
            let start = 1 + random.below(60);
            start..start + random.pick(&[1, 5, 40, 10_000])
        };
        let cues = (0..random.below(8))
            .map(|_| {
                let start = random.below((duration * 10.0) as usize) as f64 / 10.0;
                (SUB_STREAMS[random.below(2)], start, start + random.pick(&[0.2, 0.5, 1.5]))
            })
            .collect();
        Session {
            duration,
            fps,
            audio,
            audio_streams: if audio > 0.0 { 1 + random.below(2) } else { 0 },
            audio_end,
            audio_gap,
            video_end,
            keyframes: random.pick(&[0.5, 1.0, 2.0]),
            reorder,
            delay: if reorder { 0 } else { random.pick(&[0, 0, 1, 5, 12]) },
            video_damage: damage(&mut random),
            audio_damage: damage(&mut random),
            subs: random.below(3),
            acts,
            cues,
            failing_seeks: &[],
        }
    }

    /// The same session with a demuxer that can't always seek. Without subtitles, because a track that is chosen
    /// then can miss its cues.
    fn with_failing_seeks(mut self, seed: u64) -> Self {
        self.failing_seeks = Random(!seed).pick(&[&[true][..], &[true, false], &[false, false, true]]);
        self.subs = 0;
        self
    }

    fn demux(&self) -> FakeDemux {
        let mut demux = FakeDemux::build(self.duration, self.fps, self.audio, self.audio_streams, false, false)
            .with_keyframes(self.keyframes)
            .with_failing_seeks(self.failing_seeks);
        if self.reorder {
            // Each keyframe stays first in its group. The frames after it swap in pairs.
            let video: Vec<usize> =
                (0..demux.script.len()).filter(|index| demux.script[*index].kind == StreamKind::Video).collect();
            let interval = |index: usize| ((demux.script[index].pts.unwrap() + 1e-6) / self.keyframes) as usize;
            let groups: Vec<Vec<usize>> = video.chunk_by(|a, b| interval(*a) == interval(*b)).map(<[usize]>::to_vec).collect();
            for group in groups {
                for pair in group[1..].as_chunks::<2>().0 {
                    let [first, second] = pair.map(|index| demux.script[index].pts);
                    (demux.script[pair[0]].pts, demux.script[pair[1]].pts) = (second, first);
                }
            }
        }
        let (gap_start, gap_end) = self.audio_gap;
        demux.script.retain(|packet| {
            let pts = packet.pts.unwrap();
            match packet.kind {
                StreamKind::Audio => pts < self.audio_end && !(gap_start..gap_end).contains(&pts),
                _ => pts < self.video_end,
            }
        });
        for (index, (stream, start, end)) in self.cues.iter().enumerate() {
            demux.script.push(Packet {
                stream: *stream,
                kind: StreamKind::Subtitle,
                pts: Some(*start),
                pts_ticks: None,
                duration: Some(end - start),
                payload: format!("cue {index}").into_bytes(),
                part: None,
                trim: (0.0, 0.0),
            });
        }
        // Subtitles come before the frames and sound of the same time. The rest keeps its order.
        let mut time = f64::NEG_INFINITY;
        let mut keyed: Vec<(f64, bool, Packet)> = Vec::new();
        for packet in std::mem::take(&mut demux.script) {
            let pts = packet.pts.unwrap();
            let media = packet.kind != StreamKind::Subtitle;
            if media {
                time = time.max(pts);
            }
            keyed.push((if media { time } else { pts }, media, packet));
        }
        keyed.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        demux.script = keyed.into_iter().map(|(.., packet)| packet).collect();
        demux
    }

    /// The subtitle text at `time`: every cue of the selected track that shows then, in start order.
    fn text_at(&self, selected: Option<usize>, time: f64) -> Vec<String> {
        let ms = |seconds: f64| (seconds * 1000.0).round() as i64;
        let stream = selected.filter(|track| *track < self.subs).map(|track| SUB_STREAMS[track]);
        let mut showing: Vec<String> = Vec::new();
        for (index, (of, start, end)) in self.cues.iter().enumerate() {
            if Some(*of) == stream && (ms(*start)..ms(*end)).contains(&ms(time)) {
                showing.push(format!("cue {index}"));
            }
        }
        showing.sort();
        showing
    }
}

/// What may show since the last seek or restart.
struct Shown {
    from_delivery: usize,
    from_frame: u64,
    from_pts: f64,
}

fn check(session: &Session) -> Result<(), String> {
    let demux = session.demux();
    let mut frames: Vec<f64> =
        demux.script.iter().filter(|packet| packet.kind == StreamKind::Video).filter_map(|packet| packet.pts).collect();
    frames.sort_by(f64::total_cmp);
    let newest_at = |time: f64| frames.iter().copied().rfind(|pts| *pts <= time + ROUNDING);
    // Which pictures there are is not known once some could not be decoded.
    let is_whole = session.video_damage.is_empty();
    let landing = |target: f64, precision| match precision {
        SeekPrecision::Keyframe if !frames.is_empty() => demux.keyframe_at(session.keyframes, target),
        _ => target,
    };
    let acts_landing: Vec<(usize, Act, f64)> = session
        .acts
        .iter()
        .map(|(at, act)| (*at, *act, if let Act::Seek(target, precision) = act { landing(*target, *precision) } else { 0.0 }))
        .collect();

    let storage = Rc::new(RefCell::new(FakeStorage::default()));
    let mut video = FakeVideoDecoder::new(session.reorder, storage.clone());
    video.delay = session.delay;
    video.failing_sends = session.video_damage.clone();
    let mut audio = FakeAudioDecoder::new(if session.audio > 0.0 { session.audio } else { 0.04 });
    audio.failing_sends = session.audio_damage.clone();
    let mut h = Harness {
        sim: Sim::new(demux, audio, video, FakeAudioOutput::new(), FakeVideoOutput::new(storage.clone())),
        now: 0.0,
        storage,
    };
    h.sim.audio_output_mut().partial = 0.011;
    h.sim.set_subs(SUB_STREAMS[..session.subs].iter().map(|stream| embedded_sub(*stream)).collect());
    let (mut selected, mut at_rest) = (None, false);
    h.sim.enable_video_preroll();
    h.sim.open();

    let mut acts = acts_landing.into_iter().peekable();
    // Every session resumes in the end, so that it has to finish.
    let mut resume_at = Some((session.acts.last().map_or(0, |(at, _)| *at) + 1) as f64 * TICK);
    let deadline = resume_at.unwrap() + (session.duration + 2.0) / 0.5;
    let mut shown = Shown { from_delivery: 0, from_frame: 0, from_pts: f64::NEG_INFINITY };
    // Several restarts ran in one step, so where playback went on from is not known.
    let mut joined = false;
    let (mut generation, mut completed, mut wait, mut idle) = (0, 0, 0.0, 0);
    loop {
        let mut batch = Vec::new();
        while let Some(act) = acts.next_if(|(at, ..)| *at as f64 * TICK <= h.now + 1e-9) {
            batch.push(act);
        }
        if resume_at.is_some_and(|at| at <= h.now + 1e-9) {
            resume_at = None;
            batch.push((0, Act::Pause(false), 0.0));
        }
        let (mut restarts, mut target, mut exact) = (0, None, 0.0);
        for (_, act, landing) in &batch {
            match *act {
                Act::Pause(paused) => h.sim.send(Command::Pause(paused)),
                Act::Seek(to, precision) => {
                    generation += 1;
                    restarts += 1;
                    target = Some(*landing);
                    exact = to;
                    h.sim.send(Command::Seek(to, precision, generation));
                }
                Act::Speed(speed) => {
                    restarts += 1;
                    h.sim.send(Command::SetSpeed(speed));
                }
                Act::Audio(stream) => {
                    restarts += 1;
                    h.sim.send(Command::SwitchAudio(stream));
                }
                Act::NoAudio => h.sim.send(Command::DisableAudio),
                Act::Sub(sub) => {
                    selected = sub;
                    h.sim.select_sub(sub);
                }
            }
        }
        let before = h.stats();
        let position_before = h.sim.clock_position(h.now);
        let delivered_before = h.sim.video_output().delivered.len();
        let pushed_before = h.sim.audio_output().log.len();
        let (next_frame, flushes) = (h.storage.borrow().next_id, h.storage.borrow().flushes);
        let seeks_before = h.sim.demux().failed_seeks.len();

        h.sim.audio_output_mut().consume(wait);
        h.sim.step(h.now);

        let (stats, state) = (h.stats(), h.sim.state());
        let position = h.sim.clock_position(h.now);
        let fail = |what: &str| {
            let delivered = &h.sim.video_output().delivered[delivered_before..];
            Err(format!("{what}\nat {:.4}, position {position:.4}, {state:?}, after {batch:?}\nshown in this step {delivered:?}\n{stats:?}", h.now))
        };

        h.assert_accounting();
        if stats.missing + stats.evicted > 0 {
            return fail("a frame was lost");
        }
        if stats.seek_completed_generation < completed || stats.seek_completed_generation > generation {
            return fail("seeks completed out of order");
        }
        completed = stats.seek_completed_generation;
        // After one that worked, a second one may look for sound before the keyframe. If that fails, the first one holds.
        let seeks = &h.sim.demux().failed_seeks[seeks_before..];
        let was_refused = if restarts == 1 { seeks.first() == Some(&true) } else { seeks.contains(&true) };
        if was_refused && target.is_some() {
            // Playback goes on where it was, or reads on to the exact target.
            target = (stats.seeks_failed == before.seeks_failed).then_some(exact);
            if target.is_none() && restarts == 1 && batch.len() == 1 {
                // Only a clock that follows the sound still lacks the last wait.
                let moved = position - position_before;
                if h.storage.borrow().flushes > flushes || !(-0.001..=wait * h.sim.speed() + 0.02).contains(&moved) {
                    return fail(&format!("a failed seek moved playback from {position_before:.4}"));
                }
                if matches!(state, State::Paused { .. } | State::Ended) && completed != generation {
                    return fail("a failed seek did not complete");
                }
            }
        }
        let sought = target.filter(|_| restarts == 1);
        let reads_on = target.is_some() && was_refused;
        if h.storage.borrow().flushes > flushes || reads_on {
            let from = target.unwrap_or(position_before.min(position));
            shown = Shown { from_delivery: delivered_before, from_frame: if reads_on { 0 } else { next_frame }, from_pts: if is_whole { newest_at(from).unwrap_or(from) } else { f64::NEG_INFINITY } };
            joined = restarts > 1;
            if joined {
                // The restarts before the last one may show a picture of their own.
                let from_delivery = h.sim.video_output().delivered.len();
                shown = Shown { from_delivery, from_frame: 0, from_pts: f64::NEG_INFINITY };
            }
        }
        let delivered = &h.sim.video_output().delivered[shown.from_delivery..];
        if delivered.iter().any(|(pts, id)| *pts < shown.from_pts - ROUNDING || *id < shown.from_frame) {
            return fail("a frame from before the seek was shown");
        }
        if delivered.windows(2).any(|pair| pair[1].0 < pair[0].0) {
            return fail("frames were shown out of order");
        }
        if state == State::Error {
            let nothing_decoded = h.sim.damage().is_some() && stats.decoded + stats.audio_chunks == 0;
            return if nothing_decoded { Ok(()) } else { fail(h.sim.failure().unwrap_or("error")) };
        }
        if let Some(target) = sought
            && is_whole
            && matches!(state, State::Paused { .. })
            && !frames.is_empty()
        {
            let want = newest_at(target).or(frames.first().copied());
            // If it reads on, the right picture can be on screen already.
            let from = if reads_on { 0 } else { delivered_before };
            let got = h.sim.video_output().delivered[from..].last().map(|(pts, _)| *pts);
            if got != want {
                return fail(&format!("a paused seek to {target} showed {got:?}, not {want:?}"));
            }
            if completed != generation {
                return fail("a paused seek did not complete");
            }
        }
        if is_whole && state == State::Playing && h.sim.stats().seek_completed_generation == generation && !delivered.is_empty() {
            let showing = delivered.last().map(|(pts, _)| *pts);
            // The step can come late by the longest wait.
            let due = newest_at(position - 0.06 * h.sim.speed());
            if showing < due {
                return fail(&format!("{showing:?} is on screen, and {due:?} was due"));
            }
        }
        let mut text: Vec<String> = h.sim.subtitle_text(h.now).lines().map(str::to_owned).collect();
        text.sort();
        let want = session.text_at(selected, position);
        // The end was reached, or nothing has been read yet. A track chosen then shows its cues once playback goes on.
        at_rest = (at_rest && h.storage.borrow().flushes == flushes) || state == State::Ended;
        let unread = stats.decoded == 0 && stats.audio_chunks == 0;
        // Audio is read a packet at a time, so without video a cue can come up to a packet late.
        let earlier = session.text_at(selected, position - session.audio);
        let late = frames.is_empty()
            && text.iter().all(|cue| want.contains(cue))
            && want.iter().all(|cue| text.contains(cue) || !earlier.contains(cue));
        if text != want && !at_rest && !unread && !late {
            return fail(&format!("subtitles show {text:?}, not {want:?}"));
        }
        let out = h.sim.audio_output();
        if out.log.len() > pushed_before && matches!(state, State::Playing | State::Draining) {
            // The clock and what is queued have to add up to the end of the chunk pushed last.
            let (start, speed) = (out.log.last().unwrap().0, h.sim.speed());
            let end = position + out.queued * speed;
            if !(start - 0.02..=start + 0.04 * speed.max(1.0) + 0.02).contains(&end) {
                return fail(&format!("audio pushed for {start:.4} ends at {end:.4}"));
            }
        }
        if state == State::Ended && completed != generation {
            return fail("a seek never completed");
        }
        if state == State::Ended && resume_at.is_none() {
            let last = h.sim.video_output().delivered.last().map(|(pts, _)| *pts);
            if shown.from_pts <= frames.last().copied().unwrap_or(f64::NEG_INFINITY)
                && !joined
                && is_whole
                && last != frames.last().copied()
            {
                return fail("the last picture was not shown");
            }
            return Ok(());
        }
        if h.now > deadline {
            return fail("playback never ended");
        }

        let next_act = acts.peek().map(|(at, ..)| *at as f64 * TICK).or(resume_at);
        let until_act = next_act.map_or(f64::INFINITY, |at| (at - h.now).max(0.0));
        let wakeup = h.sim.next_wakeup(h.now).unwrap_or(0.05).min(0.05);
        let same = Stats { steps: before.steps, ..stats } == before;
        idle = if wakeup == 0.0 && same { idle + 1 } else { 0 };
        if idle > 60 {
            return fail("the player loops without waiting");
        }
        // Real steps take time, so time moves even when no wait is asked for.
        wait = wakeup.max(if wakeup == 0.0 { 0.00005 } else { 0.0005 }).min(until_act);
        h.now += wait;
    }
}

#[test]
fn random_sessions_keep_the_rules_when_seeks_fail() {
    for seed in SEEDS {
        let session = Session::new(seed).with_failing_seeks(seed);
        if let Err(broken) = check(&session) {
            panic!("seed {seed}: {broken}\n{session:#?}");
        }
    }
}

#[test]
fn random_sessions_keep_the_rules() {
    for seed in SEEDS {
        let session = Session::new(seed);
        if let Err(broken) = check(&session) {
            panic!("seed {seed}: {broken}\n{session:#?}");
        }
    }
}
