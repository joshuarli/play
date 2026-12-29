#[cfg(test)]
mod tests {
    mod search;

    use crate::sched::{SeekPrecision, 
        AudioChunk, AudioDecoder, AudioOutput, Command, DecodedFrame, DemuxEvent, Demuxer, Packet,
        PresentOutcome, Scheduler, Stats, StreamKind, VideoDecoder, VideoOutput,
    };
    use crate::state::State;
    use crate::sub::EngineSub;
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::rc::Rc;

    const MAX_QUEUED_FRAMES: usize = 64;

    struct FakeDemux {
        script: Vec<Packet>,
        cursor: usize,
        has_audio: bool,
        has_video: bool,
        audio_streams: usize,
        selected: usize,
        reads: usize,
        fail_at_read: Option<usize>,
        /// The reads that find damage in place of a packet.
        damaged_reads: std::ops::Range<usize>,
        keyframe_interval: Option<f64>,
        /// Which seeks fail, over and over. None if it is empty.
        failing_seeks: Vec<bool>,
        /// If given, the file states this length, and a seek beyond it fails.
        length: Option<f64>,
        seeks: usize,
        /// Whether each seek failed.
        failed_seeks: Vec<bool>,
    }

    impl FakeDemux {
        /// The last keyframe at or before `seconds`. The first frame of each interval is one.
        fn keyframe_at(&self, interval: f64, seconds: f64) -> f64 {
            let kind = if self.has_video { StreamKind::Video } else { StreamKind::Audio };
            let times = || self.script.iter().filter(|packet| packet.kind == kind).filter_map(|packet| packet.pts);
            let first_from = |from: f64| times().filter(|pts| *pts >= from - 1e-6).min_by(f64::total_cmp);
            (0..)
                .map_while(|index| first_from(index as f64 * interval))
                .take_while(|pts| *pts <= seconds + 1e-6)
                .last()
                .unwrap_or(0.0)
        }

        fn with_keyframes(mut self, interval: f64) -> Self {
            self.keyframe_interval = Some(interval);
            self
        }

        fn with_failing_seeks(mut self, failing: &[bool]) -> Self {
            self.failing_seeks = failing.to_vec();
            self
        }

        fn with_length(mut self, length: f64) -> Self {
            self.length = Some(length);
            self
        }

        fn av(duration: f64, fps: f64, audio_every: f64) -> Self {
            FakeDemux::build(duration, fps, audio_every, 1, false, false)
        }

        fn build(
            duration: f64,
            fps: f64,
            audio_every: f64,
            audio_streams: usize,
            reorder_video: bool,
            strip_pts: bool,
        ) -> Self {
            let mut video: Vec<Packet> = Vec::new();
            let mut index = 0usize;
            while fps > 0.0 && (index as f64) / fps < duration {
                let pts = if strip_pts {
                    None
                } else {
                    Some(index as f64 / fps)
                };
                video.push(Packet {
                    stream: 100,
                    kind: StreamKind::Video,
                    pts,
                    pts_ticks: None,
                    duration: None,
                    payload: vec![index as u8],
                    part: None,
                    trim: (0.0, 0.0),
                });
                index += 1;
            }
            if reorder_video {
                for pair in video.as_chunks_mut::<2>().0.iter_mut() {
                    pair.swap(0, 1);
                }
            }
            let mut audio: Vec<Packet> = Vec::new();
            let mut at = 0.0;
            let mut tick = 0usize;
            while audio_every > 0.0 && at < duration {
                for stream in 0..audio_streams {
                    audio.push(Packet {
                        stream,
                        kind: StreamKind::Audio,
                        pts: if strip_pts { None } else { Some(at) },
                        pts_ticks: None,
                        duration: Some(audio_every),
                        payload: vec![tick as u8],
                        part: None,
                        trim: (0.0, 0.0),
                    });
                }
                tick += 1;
                at += audio_every;
            }
            let mut script = Vec::with_capacity(video.len() + audio.len());
            let (mut vi, mut ai) = (0usize, 0usize);
            while vi < video.len() || ai < audio.len() {
                if ai < audio.len()
                    && (vi >= video.len()
                        || audio[ai].pts.unwrap_or(0.0) <= video[vi].pts.unwrap_or(0.0))
                {
                    script.push(audio[ai].clone());
                    ai += 1;
                } else {
                    script.push(video[vi].clone());
                    vi += 1;
                }
            }
            FakeDemux {
                script,
                cursor: 0,
                has_audio: audio_every > 0.0,
                has_video: fps > 0.0,
                audio_streams,
                selected: 0,
                reads: 0,
                fail_at_read: None,
                damaged_reads: 0..0,
                keyframe_interval: None,
                failing_seeks: Vec::new(),
                length: None,
                seeks: 0,
                failed_seeks: Vec::new(),
            }
        }
    }

    impl Demuxer for FakeDemux {
        fn has_audio(&self) -> bool {
            self.has_audio && self.selected != usize::MAX
        }

        fn has_video(&self) -> bool {
            self.has_video
        }

        fn read(&mut self) -> DemuxEvent {
            self.reads += 1;
            if self.fail_at_read == Some(self.reads) {
                return DemuxEvent::Error("demux lost".to_string());
            }
            if self.damaged_reads.contains(&self.reads) {
                self.cursor += 1;
                return DemuxEvent::Damaged("damaged packet".to_string());
            }
            match self.script.get(self.cursor) {
                Some(packet) => {
                    self.cursor += 1;
                    DemuxEvent::Packet(packet.clone())
                }
                None => DemuxEvent::Eof,
            }
        }

        fn seek(&mut self, seconds: f64) -> Result<(), String> {
            self.seeks += 1;
            if !self.failing_seeks.is_empty() && self.failing_seeks[(self.seeks - 1) % self.failing_seeks.len()] {
                self.failed_seeks.push(true);
                return Err("no way to seek".to_string());
            }
            if self.length.is_some_and(|length| seconds > length) {
                self.failed_seeks.push(true);
                return Err("beyond the end".to_string());
            }
            self.failed_seeks.push(false);
            let seconds = match self.keyframe_interval {
                Some(interval) => self.keyframe_at(interval, seconds),
                None => seconds,
            };
            self.cursor = self
                .script
                .iter()
                .position(|packet| packet.pts.unwrap_or(f64::NEG_INFINITY) >= seconds)
                .unwrap_or(self.script.len());
            Ok(())
        }

        fn duration(&self) -> f64 {
            self.length.unwrap_or(0.0)
        }

        fn select_audio(&mut self, stream: usize) {
            self.selected = stream;
        }

        fn deselect_audio(&mut self) {
            self.selected = usize::MAX;
        }

        fn selected_audio(&self) -> usize {
            self.selected
        }

        fn audio_info(&self, stream: usize) -> Option<player_media::StreamInfo> {
            (stream < self.audio_streams).then(|| player_media::StreamInfo {
                index: stream,
                kind: player_media::StreamKind::Audio,
                codec_name: "fake".to_owned(), profile: -99,
                width: 0,
                height: 0,
                sample_rate: 48_000,
                channels: 2,
                time_base: (1, 48_000),
                duration_seconds: None,
                extradata: Vec::new(),
                channel_mask: 0,
                attached: false,
                default: false,
                forced: false,
                language: None,
                title: None,
                ..Default::default()
            })
        }
    }

    struct FakeAudioDecoder {
        pending: VecDeque<AudioChunk>,
        sends: usize,
        failing_sends: std::ops::Range<usize>,
        chunk_seconds: f64,
        reject_reconfigure: bool,
    }

    impl FakeAudioDecoder {
        fn new(chunk_seconds: f64) -> Self {
            FakeAudioDecoder {
                pending: VecDeque::new(),
                sends: 0,
                failing_sends: 0..0,
                chunk_seconds,
                reject_reconfigure: false,
            }
        }
    }

    impl AudioDecoder for FakeAudioDecoder {
        fn send(&mut self, packet: Packet) -> Result<(), String> {
            self.sends += 1;
            if self.failing_sends.contains(&self.sends) {
                return Err("audio decode failed".to_string());
            }
            let pts = packet.pts.expect("scheduler stamps timestamps");
            let samples = vec![1.0f32; (self.chunk_seconds * 48000.0 * 2.0) as usize];
            self.pending.push_back(AudioChunk {
                pts,
                stream: packet.stream,
                channels: 2,
                rate: 48000,
                samples,
            });
            Ok(())
        }

        fn drain(&mut self) -> Result<Vec<AudioChunk>, String> {
            Ok(self.pending.drain(..).collect())
        }

        fn finish(&mut self) -> Result<Vec<AudioChunk>, String> {
            Ok(self.pending.drain(..).collect())
        }

        fn flush(&mut self) {
            self.pending.clear();
        }

        fn reconfigure(&mut self, _info: &player_media::StreamInfo) -> Result<(), String> {
            if self.reject_reconfigure {
                return Err("unsupported codec".to_string());
            }
            Ok(())
        }
    }

    #[derive(Default)]
    struct FakeStorage {
        frames: VecDeque<(u64, f64)>,
        next_id: u64,
        drained: u64,
        decoded: u64,
        evicted: u64,
        flushes: u64,
    }

    impl FakeStorage {
        fn push(&mut self, pts: f64) {
            let id = self.next_id;
            self.next_id += 1;
            self.decoded += 1;
            self.frames.push_back((id, pts));
            while self.frames.len() > MAX_QUEUED_FRAMES {
                let (id, _) = self.frames.pop_front().expect("over capacity");
                if id >= self.drained {
                    self.evicted += 1;
                }
            }
        }

        fn collect(&mut self) -> Vec<DecodedFrame> {
            let frames = self
                .frames
                .iter()
                .filter(|(id, _)| *id >= self.drained)
                .map(|(id, pts)| DecodedFrame { pts: *pts, id: *id })
                .collect();
            self.drained = self.next_id;
            frames
        }

        fn undrained(&self) -> u64 {
            self.frames
                .iter()
                .filter(|(id, _)| *id >= self.drained)
                .count() as u64
        }

        fn take(&mut self, id: u64) -> bool {
            match self.frames.iter().position(|(queued, _)| *queued == id) {
                Some(position) => {
                    self.frames.remove(position);
                    true
                }
                None => false,
            }
        }

        fn release(&mut self, id: u64) {
            if let Some(position) = self.frames.iter().position(|(queued, _)| *queued == id) {
                self.frames.remove(position);
            }
        }

        fn flush(&mut self) {
            self.frames.clear();
            self.flushes += 1;
            self.drained = self.next_id;
        }
    }

    struct FakeVideoDecoder {
        storage: Rc<RefCell<FakeStorage>>,
        buffer: Vec<f64>,
        reorder: bool,
        max_seen: f64,
        sends: usize,
        failing_sends: std::ops::Range<usize>,
        delay: usize,
        finishes: usize,
    }

    const REORDER_WINDOW: f64 = 0.1;

    impl FakeVideoDecoder {
        fn new(reorder: bool, storage: Rc<RefCell<FakeStorage>>) -> Self {
            FakeVideoDecoder {
                storage,
                buffer: Vec::new(),
                reorder,
                max_seen: f64::NEG_INFINITY,
                sends: 0,
                failing_sends: 0..0,
                delay: 0,
                finishes: 0,
            }
        }

        fn release_ready(&mut self) -> Vec<f64> {
            if !self.reorder {
                let ready = self.buffer.len().saturating_sub(self.delay);
                return self.buffer.drain(..ready).collect();
            }
            self.buffer.sort_by(|a, b| a.total_cmp(b));
            let split = self
                .buffer
                .iter()
                .position(|pts| *pts >= self.max_seen - REORDER_WINDOW)
                .unwrap_or(self.buffer.len());
            self.buffer.drain(..split).collect()
        }

        fn release_into_storage(&mut self) {
            let ready = self.release_ready();
            let mut storage = self.storage.borrow_mut();
            for pts in ready {
                storage.push(pts);
            }
        }
    }

    impl VideoDecoder for FakeVideoDecoder {
        fn send(&mut self, packet: Packet) -> Result<(), String> {
            self.sends += 1;
            if self.failing_sends.contains(&self.sends) {
                return Err("video decode failed".to_string());
            }
            let pts = packet.pts.expect("scheduler stamps timestamps");
            self.max_seen = self.max_seen.max(pts);
            self.buffer.push(pts);
            Ok(())
        }

        fn drain(&mut self) -> Result<Vec<DecodedFrame>, String> {
            self.release_into_storage();
            Ok(self.storage.borrow_mut().collect())
        }

        fn finish(&mut self) -> Result<Vec<DecodedFrame>, String> {
            self.finishes += 1;
            self.buffer.sort_by(|a, b| a.total_cmp(b));
            let all: Vec<f64> = std::mem::take(&mut self.buffer);
            {
                let mut storage = self.storage.borrow_mut();
                for pts in all {
                    storage.push(pts);
                }
            }
            Ok(self.storage.borrow_mut().collect())
        }

        fn flush(&mut self) {
            self.buffer.clear();
            self.finishes = 0;
            self.max_seen = f64::NEG_INFINITY;
            self.storage.borrow_mut().flush();
        }

        fn release(&mut self, id: u64) {
            self.storage.borrow_mut().release(id);
        }

        fn decoded(&self) -> u64 {
            self.storage.borrow().decoded
        }

        fn evicted(&self) -> u64 {
            self.storage.borrow().evicted
        }

        fn undrained(&self) -> u64 {
            self.storage.borrow().undrained()
        }
    }

    struct FakeAudioOutput {
        log: Vec<(f64, usize)>,
        queued: f64,
        /// Seconds that stay queued until `finish`.
        partial: f64,
        finishing: bool,
        position: f64,
        paused: bool,
        pushes: usize,
        fail_at_push: Option<usize>,
        segments: Vec<(usize, bool)>,
        speed: f64,
    }

    impl FakeAudioOutput {
        fn new() -> Self {
            FakeAudioOutput {
                log: Vec::new(),
                queued: 0.0,
                partial: 0.0,
                finishing: false,
                position: 0.0,
                paused: false,
                pushes: 0,
                fail_at_push: None,
                segments: Vec::new(),
                speed: 1.0,
            }
        }

        fn consume(&mut self, dt: f64) {
            if self.paused {
                return;
            }
            let held = if self.finishing { 0.0 } else { self.partial.min(self.queued) };
            let played = (self.queued - held).min(dt);
            self.queued -= played;
            self.position += played;
        }
    }

    impl AudioOutput for FakeAudioOutput {
        fn push(&mut self, chunk: AudioChunk) -> Result<(), String> {
            assert!(!self.finishing, "audio was pushed after the output had finished");
            self.pushes += 1;
            if self.fail_at_push == Some(self.pushes) {
                return Err("output device lost".to_string());
            }
            let duration = chunk.samples.len() as f64 / (chunk.channels as f64 * chunk.rate as f64);
            self.log.push((chunk.pts, chunk.stream));
            self.segments.push((chunk.samples.len() / chunk.channels as usize, chunk.samples.iter().all(|sample| *sample == 0.0)));
            self.queued += duration / self.speed;
            Ok(())
        }

        fn queued_seconds(&self) -> f64 {
            self.queued
        }

        fn device_position(&self) -> f64 {
            self.position
        }

        fn set_paused(&mut self, paused: bool) {
            self.paused = paused;
        }

        fn set_speed(&mut self, speed: f64) -> Result<(), String> {
            self.speed = speed;
            Ok(())
        }

        fn flush(&mut self) {
            self.queued = 0.0;
            self.finishing = false;
        }

        fn finish(&mut self) -> Result<(), String> {
            self.finishing = true;
            Ok(())
        }

        fn drained(&self) -> bool {
            self.queued == 0.0
        }
    }

    struct FakeVideoOutput {
        storage: Rc<RefCell<FakeStorage>>,
        discard: bool,
        delivered: Vec<(f64, u64)>,
        presents: usize,
        fail_at_present: Option<usize>,
    }

    impl FakeVideoOutput {
        fn new(storage: Rc<RefCell<FakeStorage>>) -> Self {
            FakeVideoOutput {
                storage,
                discard: false,
                delivered: Vec::new(),
                presents: 0,
                fail_at_present: None,
            }
        }
    }

    impl VideoOutput for FakeVideoOutput {
        fn present(&mut self, pts: f64, id: u64) -> Result<PresentOutcome, String> {
            self.presents += 1;
            if self.fail_at_present == Some(self.presents) {
                return Err("presentation failed".to_string());
            }
            if !self.storage.borrow_mut().take(id) {
                return Ok(PresentOutcome::Missing);
            }
            if self.discard {
                return Ok(PresentOutcome::Discarded);
            }
            self.delivered.push((pts, id));
            Ok(PresentOutcome::Delivered)
        }
    }

    type Sim = Scheduler<FakeDemux, FakeAudioDecoder, FakeVideoDecoder, FakeAudioOutput, FakeVideoOutput>;

    struct Harness {
        sim: Sim,
        now: f64,
        storage: Rc<RefCell<FakeStorage>>,
    }

    impl Harness {
        fn new(demux: FakeDemux, reorder_video: bool) -> Self {
            Self::build(demux, FakeVideoDecoder::new(reorder_video, Rc::new(RefCell::new(FakeStorage::default()))))
        }

        fn with_video_delay(demux: FakeDemux, delay: usize) -> Self {
            let storage = Rc::new(RefCell::new(FakeStorage::default()));
            let mut video = FakeVideoDecoder::new(false, storage.clone());
            video.delay = delay;
            Self::build(demux, video)
        }

        fn build(demux: FakeDemux, video: FakeVideoDecoder) -> Self {
            let storage = video.storage.clone();
            let sim = Sim::new(
                demux,
                FakeAudioDecoder::new(0.04),
                video,
                FakeAudioOutput::new(),
                FakeVideoOutput::new(storage.clone()),
            );
            Harness { sim, now: 0.0, storage }
        }

        fn run(&mut self, steps: usize, dt: f64, at: &[(usize, Command)]) {
            self.sim.open();
            for step in 0..steps {
                for (at_step, command) in at {
                    if *at_step == step {
                        self.sim.send(command.clone());
                    }
                }
                self.sim.audio_output_mut().consume(dt);
                self.sim.step(self.now);
                self.now += dt;
                if matches!(
                    self.sim.state(),
                    State::Ended | State::Error | State::Idle
                ) {
                    break;
                }
            }
        }

        fn step_checked(&mut self, dt: f64) {
            self.sim.audio_output_mut().consume(dt);
            self.sim.step(self.now);
            self.now += dt;
            self.assert_accounting();
        }

        fn paced(&mut self, deadline: f64, max_wait: f64) -> Paced {
            self.sim.open();
            let mut run = Paced {
                steps: 0,
                starved: false,
                audio_started: false,
                progressed: false,
            };
            while self.now < deadline {
                self.sim.step(self.now);
                run.steps += 1;
                if matches!(
                    self.sim.state(),
                    State::Ended | State::Error | State::Idle
                ) {
                    break;
                }
                run.audio_started = !self.sim.audio_output().log.is_empty();
                if run.audio_started
                    && matches!(self.sim.state(), State::Playing)
                    && self.sim.audio_output().queued_seconds() <= 0.0
                {
                    run.starved = true;
                }
                let Some(wait) = self.sim.next_wakeup(self.now) else {
                    break;
                };
                assert!(
                    wait.is_finite() && (0.0..=max_wait).contains(&wait),
                    "next wakeup {wait} is outside 0..={max_wait}"
                );
                run.progressed = true;
                self.sim.audio_output_mut().consume(wait);
                self.now += wait;
            }
            run
        }

        fn assert_accounting(&self) {
            let stats = self.stats();
            assert_eq!(
                stats.decoded,
                stats.dropped_late
                    + stats.evicted
                    + stats.missing
                    + stats.discarded
                    + stats.delivered
                    + stats.flushed
                    + stats.frames_pending,
                "frame accounting broke: {stats:?}"
            );
        }

        fn stats(&self) -> Stats {
            self.sim.stats()
        }
    }

    const DT: f64 = 0.01;

    struct Paced {
        steps: usize,
        starved: bool,
        audio_started: bool,
        progressed: bool,
    }

    #[test]
    fn video_only_paced_steps_track_frames_not_the_clock() {
        let mut h = Harness::new(FakeDemux::build(5.0, 24.0, 0.0, 0, false, false), false);
        let run = h.paced(5.0, 0.05);
        assert_eq!(h.sim.state(), State::Ended);
        let stats = h.stats();
        assert_eq!(stats.delivered, 120, "every frame is delivered: {stats:?}");
        assert_eq!(stats.dropped_late, 0, "pacing dropped frames: {stats:?}");
        assert!(
            run.steps <= 120 + 40,
            "video-only spun: {} steps for 120 frames",
            run.steps
        );
        assert_eq!(stats.steps as usize, run.steps, "step counter tracks iterations");
    }

    #[test]
    fn pacing_never_spins_while_a_frame_is_pending() {
        let mut h = Harness::with_video_delay(FakeDemux::build(4.0, 25.0, 0.0, 0, false, false), 10);
        h.sim.open();
        let mut now = 0.0;
        let mut steps = 0;
        while now < 4.0 {
            h.sim.step(now);
            steps += 1;
            if matches!(h.sim.state(), State::Ended | State::Error) {
                break;
            }
            let wait = h.sim.next_wakeup(now).expect("a playing scheduler has a wakeup");
            assert!((0.0..=0.05).contains(&wait), "wakeup {wait} out of bounds");
            assert!(
                wait >= DT / 2.0 || wait == 0.0,
                "the scheduler asked to be woken after {wait}s without due work"
            );
            h.sim.audio_output_mut().consume(wait);
            now += wait;
        }
        assert_eq!(h.sim.state(), State::Ended);
        assert!(steps < 200, "{steps} steps for a 4 s video-only clip");
        assert!(h.stats().delivered >= 95, "{:?}", h.stats());
        assert!(h.stats().dropped_late <= 2, "{:?}", h.stats());
    }

    #[test]
    fn paced_av_playback_keeps_the_audio_queue_fed() {
        let mut h = Harness::new(FakeDemux::av(4.0, 25.0, 0.04), false);
        let run = h.paced(8.0, 0.05);
        assert_eq!(h.sim.state(), State::Ended);
        assert!(run.progressed, "the scheduler never asked for a wakeup");
        assert!(!run.starved, "the audio output underran mid-playback");
        assert_eq!(h.stats().delivered, 100, "{:?}", h.stats());
        assert_eq!(h.stats().dropped_late, 0, "{:?}", h.stats());
    }

    #[test]
    fn a_command_is_applied_without_waiting_out_the_deadline() {
        let mut h = Harness::new(FakeDemux::build(5.0, 24.0, 0.0, 0, false, false), false);
        h.sim.open();
        let mut waited = false;
        for _ in 0..400 {
            h.sim.step(h.now);
            let Some(wait) = h.sim.next_wakeup(h.now) else {
                break;
            };
            if wait > 0.0 {
                waited = true;
                break;
            }
            h.sim.audio_output_mut().consume(wait);
            h.now += wait;
        }
        assert!(waited, "the video-only scheduler never reached a future deadline");
        let steps = h.sim.stats().steps;
        h.sim.send(Command::Seek(2.0, SeekPrecision::Exact, 5));
        h.sim.step(h.now);
        assert_eq!(
            h.sim.stats().steps,
            steps + 1,
            "the queued command needed an extra step"
        );
        assert_eq!(
            h.sim.stats().seek_completed_generation,
            5,
            "the command was not applied at the head of the step"
        );
        let wait = h
            .sim
            .next_wakeup(h.now)
            .expect("the seek left the scheduler playing");
        assert!(
            (0.0..=0.05).contains(&wait),
            "the deadline after a seek is not bounded: {wait}"
        );
    }

    #[test]
    fn normal_av_plays_to_ended_with_no_drops() {
        let mut h = Harness::new(FakeDemux::av(2.0, 25.0, 0.04), false);
        h.run(600, DT, &[]);
        assert_eq!(h.sim.state(), State::Ended);
        let stats = h.stats();
        assert_eq!(stats.delivered, 50);
        assert_eq!(stats.dropped_late, 0);
        assert_eq!(stats.audio_chunks, 50);
        let presented: Vec<f64> = h.sim.video_output().delivered.iter().map(|(pts, _)| *pts).collect();
        let mut sorted = presented.clone();
        sorted.sort_by(|a, b| a.total_cmp(b));
        assert_eq!(presented, sorted);
    }

    #[test]
    fn silent_window_waits_for_its_first_presentation() {
        let mut h = Harness::with_video_delay(FakeDemux::build(1.0, 10.0, 0.0, 0, false, false), 0);
        h.sim.enable_video_preroll();
        h.sim.wait_for_window();
        h.sim.open();
        h.step_checked(0.0);
        assert_eq!(h.stats().delivered, 1);
        h.now = 5.0;
        h.step_checked(0.0);
        assert_eq!(h.sim.clock_position(h.now), 0.0);
        assert_eq!((h.stats().delivered, h.stats().dropped_late), (1, 0));
        h.sim.start_window_clock(h.now);
        for _ in 0..110 {
            h.step_checked(DT);
        }
        assert_eq!(h.sim.state(), State::Ended);
        assert_eq!((h.stats().delivered, h.stats().dropped_late), (10, 0));
    }

    #[test]
    fn presentation_does_not_resume_a_paused_window() {
        let mut h = Harness::new(FakeDemux::build(1.0, 10.0, 0.0, 0, false, false), false);
        h.sim.enable_video_preroll();
        h.sim.wait_for_window();
        h.run(2, DT, &[(1, Command::Pause(true))]);
        assert!(h.sim.waiting_for_window());
        h.sim.start_window_clock(h.now);
        h.step_checked(1.0);
        assert_eq!(h.sim.clock_position(h.now), 0.0);
        h.sim.send(Command::Pause(false));
        h.step_checked(0.2);
        assert!((h.sim.clock_position(h.now) - 0.2).abs() < 1e-9);
    }

    #[test]
    fn a_seek_replaces_the_pending_window_start() {
        let mut h = Harness::new(FakeDemux::build(2.0, 10.0, 0.0, 0, false, false), false);
        h.sim.enable_video_preroll();
        h.sim.wait_for_window();
        h.run(2, DT, &[(1, Command::Seek(1.0, SeekPrecision::Exact, 1))]);
        assert!(!h.sim.waiting_for_window());
        let position = h.sim.clock_position(h.now);
        assert!(position >= 1.0);
        h.sim.start_window_clock(h.now);
        assert_eq!(h.sim.clock_position(h.now), position);
    }

    #[test]
    fn a_window_with_sound_does_not_wait_for_presentation() {
        let mut h = Harness::new(FakeDemux::av(1.0, 10.0, 0.04), false);
        h.sim.enable_video_preroll();
        h.sim.wait_for_window();
        h.run(200, DT, &[]);
        assert_eq!(h.sim.state(), State::Ended);
        assert_eq!((h.stats().delivered, h.stats().dropped_late), (10, 0));
    }

    #[test]
    fn video_only_runs_on_system_clock() {
        let mut h = Harness::new(FakeDemux::build(1.0, 25.0, 0.0, 0, false, false), false);
        h.run(400, DT, &[]);
        assert_eq!(h.sim.state(), State::Ended);
        assert_eq!(h.stats().delivered, 25);
        assert_eq!(h.stats().audio_chunks, 0);
    }

    fn fed_sub() -> EngineSub {
        let info = player_media::StreamInfo {
            index: 7,
            kind: player_media::StreamKind::Subtitle,
            codec_name: "subrip".to_owned(), profile: -99,
            width: 0,
            height: 0,
            sample_rate: 0,
            channels: 0,
            time_base: (1, 1000),
            duration_seconds: None,
            extradata: Vec::new(),
            channel_mask: 0,
            attached: false,
            default: false,
            forced: false,
            language: None,
            title: None,
            ..Default::default()
        };
        let mut sub = EngineSub::open_embedded(&info).expect("subrip opens");
        sub.feed(b"Hello", 0.0, 1.0);
        sub
    }

    #[test]
    fn a_subtitle_added_while_hidden_stays_hidden() {
        let mut h = Harness::new(FakeDemux::av(1.0, 25.0, 0.04), false);
        h.sim.open();
        h.sim.set_sub_visible(false);
        let position = h.sim.add_sub(fed_sub());
        assert_eq!(h.sim.subs()[position].text_at(500), "");
        assert_eq!(h.sim.subtitle_text(0.5), "");
        h.sim.set_sub_visible(true);
        assert_eq!(h.sim.subs()[position].text_at(500), "Hello");
    }

    #[test]
    fn preroll_audio_survives_eof_before_the_first_video_frame() {
        let mut h = Harness::with_video_delay(FakeDemux::av(0.4, 25.0, 0.04), 10);
        h.sim.enable_video_preroll();
        h.run(300, DT, &[]);
        assert_eq!(h.sim.state(), State::Ended);
        assert_eq!(h.sim.audio_output().log.len(), 11, "preroll audio was orphaned");
        assert_eq!(h.stats().delivered, 10);
    }

    #[test]
    fn audio_only_plays_to_ended() {
        let mut h = Harness::new(FakeDemux::build(1.0, 0.0, 0.04, 1, false, false), false);
        h.run(400, DT, &[]);
        assert_eq!(h.sim.state(), State::Ended);
        assert_eq!(h.stats().audio_chunks, 25);
        assert_eq!(h.stats().delivered, 0);
    }

    #[test]
    fn variable_frame_rate_presents_in_order() {
        let mut demux = FakeDemux::av(0.5, 25.0, 0.04);
        for (i, packet) in demux.script.iter_mut().enumerate() {
            if packet.kind == StreamKind::Video {
                packet.pts = Some(((i * 37) % 500) as f64 / 1000.0);
            }
        }
        demux.script.sort_by(|a, b| {
            a.pts
                .unwrap_or(0.0)
                .total_cmp(&b.pts.unwrap_or(0.0))
        });
        let mut h = Harness::new(demux, false);
        h.run(400, DT, &[]);
        assert_eq!(h.sim.state(), State::Ended);
        let presented: Vec<f64> = h.sim.video_output().delivered.iter().map(|(pts, _)| *pts).collect();
        let mut sorted = presented.clone();
        sorted.sort_by(|a, b| a.total_cmp(b));
        assert_eq!(presented, sorted);
    }

    #[test]
    fn reordered_dts_presents_in_pts_order() {
        let mut h = Harness::new(FakeDemux::build(1.0, 25.0, 0.04, 1, true, false), true);
        h.run(400, DT, &[]);
        assert_eq!(h.sim.state(), State::Ended);
        assert_eq!(h.stats().delivered, 25);
        let presented: Vec<f64> = h.sim.video_output().delivered.iter().map(|(pts, _)| *pts).collect();
        let mut sorted = presented.clone();
        sorted.sort_by(|a, b| a.total_cmp(b));
        assert_eq!(presented, sorted);
    }

    #[test]
    fn forward_and_backward_seek_restart_from_target() {
        let mut h = Harness::new(FakeDemux::av(4.0, 25.0, 0.04), false);
        h.run(
            900,
            DT,
            &[
                (30, Command::Seek(3.0, SeekPrecision::Exact, 1)),
                (120, Command::Seek(0.5, SeekPrecision::Exact, 2)),
            ],
        );
        assert_eq!(h.sim.state(), State::Ended);
        assert_eq!(h.stats().seeks_completed, 2);
        let after_first: Vec<f64> = h.sim.video_output().delivered.iter().map(|(pts, _)| *pts).collect();
        assert!(after_first.iter().any(|pts| *pts >= 3.0));
        assert!(after_first.iter().any(|pts| *pts < 1.0 && *pts >= 0.5));
    }

    #[test]
    fn seek_between_keyframes_resumes_at_the_target() {
        let mut h = Harness::new(FakeDemux::av(14.0, 25.0, 0.04).with_keyframes(5.0), false);
        h.run(25, DT, &[]);
        let presented_before = h.sim.video_output().delivered.len();
        let pushes_before = h.sim.audio_output().log.len();
        h.sim.send(Command::Seek(9.0, SeekPrecision::Exact, 1));
        h.run(50, DT, &[]);
        let presented: Vec<f64> = h.sim.video_output().delivered[presented_before..]
            .iter()
            .map(|(pts, _)| *pts)
            .collect();
        assert!(!presented.is_empty(), "video resumes after the seek");
        assert!(presented[0] >= 9.0 - 0.04, "first frame after the seek is at {}", presented[0]);
        assert!(
            presented.len() >= 10 && *presented.last().unwrap() >= 9.4,
            "video keeps playing after the seek: {presented:?}"
        );
        let audio: Vec<f64> = h.sim.audio_output().log[pushes_before..].iter().map(|(pts, _)| *pts).collect();
        assert!(audio.iter().all(|pts| *pts >= 9.0 - 0.04), "audio before the target played: {:?}", &audio[..audio.len().min(5)]);
    }

    #[test]
    fn decoder_delay_longer_than_the_audio_lead_still_presents_on_time() {
        let mut h = Harness::with_video_delay(FakeDemux::av(4.0, 25.0, 0.04), 10);
        h.run(600, DT, &[]);
        let stats = h.sim.stats();
        assert_eq!(h.sim.state(), State::Ended);
        assert!(stats.dropped_late <= 2, "late frames with a delayed decoder: {stats:?}");
        assert!(stats.delivered >= 95, "presented {}", stats.delivered);
    }

    #[test]
    fn keyframe_seek_resumes_at_the_keyframe_without_decoding_through() {
        let mut h = Harness::new(FakeDemux::av(14.0, 25.0, 0.04).with_keyframes(5.0), false);
        h.run(25, DT, &[]);
        let presented_before = h.sim.video_output().delivered.len();
        let audio_before = h.sim.audio_output().log.len();
        h.sim.send(Command::Seek(9.0, SeekPrecision::Keyframe, 1));
        h.run(30, DT, &[]);
        let presented: Vec<f64> = h.sim.video_output().delivered[presented_before..]
            .iter()
            .map(|(pts, _)| *pts)
            .collect();
        assert!((presented[0] - 5.0).abs() < 1e-9, "keyframe seek resumes at 5.0: {presented:?}");
        let first_audio = h.sim.audio_output().log[audio_before].0;
        assert!((first_audio - presented[0]).abs() < 0.04,
            "first video {}, first audio {first_audio}", presented[0]);
        assert_eq!(h.sim.stats().dropped_late, 0);
        let position = h.sim.clock_position(h.now);
        assert!((5.0..6.0).contains(&position), "clock follows the keyframe: {position}");
    }

    #[test]
    fn repeated_rapid_seeks_land_on_last_target() {
        let mut h = Harness::new(FakeDemux::av(4.0, 25.0, 0.04), false);
        h.run(60, DT, &[(10, Command::Seek(3.5, SeekPrecision::Exact, 1))]);
        h.sim.send(Command::Seek(0.2, SeekPrecision::Exact, 2));
        h.sim.send(Command::Seek(2.8, SeekPrecision::Exact, 3));
        h.sim.send(Command::Seek(1.1, SeekPrecision::Exact, 4));
        h.sim.send(Command::Seek(3.9, SeekPrecision::Exact, 5));
        h.sim.send(Command::Seek(0.7, SeekPrecision::Exact, 6));
        h.sim.step(h.now);
        h.now += DT;
        assert_eq!(h.sim.stats().seeks_completed, 2, "queued seeks collapse to the last target");
        for _ in 0..600 {
            h.sim.audio_output_mut().consume(DT);
            h.sim.step(h.now);
            h.now += DT;
            if matches!(h.sim.state(), State::Ended) {
                break;
            }
        }
        assert_eq!(h.sim.state(), State::Ended);
        let presented: Vec<f64> =
            h.sim.video_output().delivered.iter().map(|(pts, _)| *pts).collect();
        assert!(presented.iter().any(|pts| *pts >= 0.7));
    }

    #[test]
    fn back_to_back_seeks_complete_only_the_last_generation() {
        let mut h = Harness::new(FakeDemux::av(4.0, 25.0, 0.04), false);
        h.sim.open();
        for _ in 0..30 {
            h.step_checked(DT);
        }
        h.sim.send(Command::Seek(3.0, SeekPrecision::Exact, 1));
        h.sim.send(Command::Seek(1.0, SeekPrecision::Exact, 2));
        let mut completed = vec![0u64];
        for _ in 0..400 {
            h.step_checked(DT);
            completed.push(h.stats().seek_completed_generation);
            if h.sim.state() == State::Ended {
                break;
            }
        }
        assert_eq!(h.stats().seeks_completed, 1, "the queued first seek must not execute");
        assert!(
            completed.iter().all(|generation| *generation != 1),
            "a superseded seek completed: {completed:?}"
        );
        assert_eq!(h.stats().seek_completed_generation, 2);
    }

    #[test]
    fn paused_seek_completes_when_the_frame_is_presented() {
        let mut h = Harness::new(FakeDemux::av(2.0, 25.0, 0.04), false);
        h.sim.open();
        for _ in 0..30 {
            h.step_checked(DT);
        }
        h.sim.send(Command::Pause(true));
        h.step_checked(DT);
        let presented = h.sim.video_output().delivered.len();
        assert_eq!(h.stats().seek_completed_generation, 0);
        h.sim.send(Command::Seek(1.0, SeekPrecision::Exact, 7));
        h.step_checked(DT);
        assert_eq!(
            h.sim.video_output().delivered.len(),
            presented + 1,
            "the paused seek presents exactly one frame"
        );
        assert_eq!(h.stats().seek_completed_generation, 7);
        assert!(matches!(h.sim.state(), State::Paused { .. }));
    }

    #[test]
    fn audio_only_seek_completes_when_audio_resumes() {
        let mut h = Harness::new(FakeDemux::build(1.0, 0.0, 0.04, 1, false, false), false);
        h.sim.open();
        for _ in 0..10 {
            h.step_checked(DT);
        }
        h.sim.send(Command::Seek(0.5, SeekPrecision::Exact, 3));
        let mut completed = false;
        for _ in 0..100 {
            h.step_checked(DT);
            if h.stats().seek_completed_generation == 3 {
                completed = true;
                break;
            }
        }
        assert!(completed, "audio-only seek never completed: {:?}", h.stats());
    }

    #[test]
    fn seek_at_eof_completes_once() {
        let mut h = Harness::new(FakeDemux::av(1.0, 25.0, 0.04), false);
        h.sim.open();
        for _ in 0..5 {
            h.step_checked(DT);
        }
        h.sim.send(Command::Seek(5.0, SeekPrecision::Exact, 2));
        let mut completions = 0;
        let mut previous = h.stats().seek_completed_generation;
        for _ in 0..300 {
            h.step_checked(DT);
            let current = h.stats().seek_completed_generation;
            if current == 2 && previous != 2 {
                completions += 1;
            }
            previous = current;
            if h.sim.state() == State::Ended {
                break;
            }
        }
        assert_eq!(h.stats().seek_completed_generation, 2);
        assert_eq!(completions, 1, "the eof seek completed more than once");
    }

    #[test]
    fn a_seek_to_the_very_end_of_the_sound_completes() {
        for target in [0.98, 1.0, 1.02] {
            let mut h = Harness::new(FakeDemux::build(1.0, 0.0, 0.04, 1, false, false), false);
            h.run(30, DT, &[]);
            h.sim.send(Command::Seek(target, SeekPrecision::Exact, 1));
            let _ = played(&mut h, 0.2);
            assert_eq!((h.sim.state(), h.stats().seek_completed_generation), (State::Ended, 1), "to {target} s");
        }
    }

    /// Decoders that still hold the last frames when the demuxer ends: one with a fixed delay, one that reorders.
    fn holding_the_tail() -> [Harness; 2] {
        let clip = |reorder| FakeDemux::build(2.0, 25.0, 0.04, 1, reorder, false).with_keyframes(1.0);
        [Harness::with_video_delay(clip(false), 5), Harness::new(clip(true), true)]
    }

    fn shown_after(h: &Harness, count: usize) -> Vec<f64> {
        h.sim.video_output().delivered[count..].iter().map(|(pts, _)| *pts).collect()
    }

    #[test]
    fn a_paused_seek_near_the_end_shows_the_frame_the_decoder_still_held() {
        for mut h in holding_the_tail() {
            h.sim.open();
            for _ in 0..5 {
                h.step_checked(DT);
            }
            h.sim.send(Command::Pause(true));
            h.step_checked(DT);
            let before = h.sim.video_output().delivered.len();
            h.sim.send(Command::Seek(1.93, SeekPrecision::Exact, 1));
            h.step_checked(DT);
            assert!(matches!(h.sim.state(), State::Paused { .. }));
            assert_eq!(h.stats().seek_completed_generation, 1);
            assert_eq!(shown_after(&h, before), [1.92]);
        }
    }

    #[test]
    fn a_seek_that_reaches_the_end_while_playing_shows_the_last_frames() {
        for mut h in holding_the_tail() {
            h.sim.open();
            for _ in 0..5 {
                h.step_checked(DT);
            }
            let before = h.sim.video_output().delivered.len();
            h.sim.send(Command::Seek(1.89, SeekPrecision::Exact, 1));
            for _ in 0..100 {
                h.step_checked(DT);
            }
            assert_eq!(h.sim.state(), State::Ended);
            assert_eq!(shown_after(&h, before).last(), Some(&1.96), "{:?}", h.stats());
        }
    }

    #[test]
    fn the_video_decoder_is_finished_once_when_a_paused_seek_at_the_end_resumes() {
        for mut h in holding_the_tail() {
            h.sim.open();
            h.step_checked(DT);
            h.sim.send(Command::Pause(true));
            h.sim.send(Command::Seek(1.93, SeekPrecision::Exact, 1));
            h.step_checked(DT);
            h.sim.send(Command::Pause(false));
            for _ in 0..100 {
                h.step_checked(DT);
            }
            assert_eq!(h.sim.state(), State::Ended);
            assert_eq!(h.sim.video_decoder().finishes, 1);
        }
    }

    #[test]
    fn the_last_picture_shows_when_the_video_ends_before_the_audio() {
        let mut demux = FakeDemux::av(4.0, 25.0, 0.04);
        demux.script.retain(|packet| packet.kind == StreamKind::Audio || packet.pts < Some(1.0));
        let mut h = Harness::with_video_delay(demux, 5);
        h.run(500, DT, &[]);
        assert_eq!(h.sim.state(), State::Ended);
        h.assert_accounting();
        assert_eq!(shown_after(&h, 0).last(), Some(&0.96), "{:?}", h.stats());
    }

    /// When a video of `duration` ends whose last picture states a length of `stated`.
    fn time_with_last_picture(fps: f64, duration: f64, stated: f64) -> f64 {
        let mut demux = FakeDemux::build(duration, fps, 0.0, 0, false, false);
        demux.script.last_mut().unwrap().duration = Some(stated);
        let mut h = Harness::with_video_delay(demux, 0);
        h.sim.open();
        while h.sim.state() != State::Ended {
            h.step_checked(DT);
            assert!(h.now < 60.0, "it never ends: {:?}", h.sim.state());
        }
        h.now
    }

    #[test]
    fn a_wild_length_of_the_last_picture_does_not_hold_up_the_end() {
        for (fps, duration, stated, expected) in [
            (25.0, 1.0, 0.04, 1.0),
            (25.0, 1.0, 3.0, 3.96),
            (25.0, 1.0, 3600.0, 10.96),
            (0.2, 15.0, 5.0, 15.0),
            (0.2, 15.0, 3600.0, 30.0),
        ] {
            let time = time_with_last_picture(fps, duration, stated);
            assert!((time - expected).abs() < 0.1, "{fps} a second, {stated} s: ended after {time} s, not {expected}");
        }
    }

    /// A clip of 60 s whose video ends after 1 s.
    fn long_sound(delay: usize) -> Harness {
        let mut demux = FakeDemux::av(59.99, 25.0, 0.04).with_keyframes(0.5);
        demux.script.retain(|packet| packet.kind == StreamKind::Audio || packet.pts < Some(1.0));
        Harness::with_video_delay(demux, delay)
    }

    #[test]
    fn the_last_pictures_show_in_time_when_the_sound_runs_on() {
        // A decoder with a delay of 40 holds the whole video.
        for delay in [0, 5, 16, 40] {
            let mut h = long_sound(delay);
            h.sim.enable_video_preroll();
            h.sim.open();
            while h.sim.clock_position(h.now) < 1.0 {
                let wait = h.sim.next_wakeup(h.now).unwrap_or(DT).clamp(0.00005, DT);
                h.step_checked(wait);
            }
            assert_eq!(h.sim.state(), State::Playing);
            let stats = h.stats();
            assert_eq!((stats.delivered, stats.dropped_late), (25, 0), "delay {delay}: {stats:?}");
            // All of it was read, and it still plays in order.
            while h.sim.state() == State::Playing {
                h.step_checked(DT);
            }
            h.run(200, DT, &[]);
            assert_eq!(h.sim.state(), State::Ended);
            assert_eq!(h.stats().audio_chunks, 1500);
            assert_eq!(h.sim.video_decoder().finishes, 1);
        }
    }

    #[test]
    fn a_slow_video_shows_in_time_when_the_decoder_holds_many_frames() {
        let mut h = Harness::with_video_delay(FakeDemux::av(6.0, 10.0, 0.04), 16);
        h.sim.enable_video_preroll();
        h.run(800, DT, &[]);
        assert_eq!(h.sim.state(), State::Ended);
        let stats = h.stats();
        assert_eq!((stats.delivered, stats.dropped_late), (60, 0), "{stats:?}");
    }

    #[test]
    fn a_seek_back_from_the_sound_after_the_video_plays_both_again() {
        let mut h = long_sound(5);
        h.sim.open();
        while h.sim.clock_position(h.now) < 2.0 {
            h.step_checked(DT);
        }
        let before = h.stats().delivered as usize;
        h.sim.send(Command::Seek(0.5, SeekPrecision::Exact, 1));
        for _ in 0..80 {
            h.step_checked(DT);
        }
        assert_eq!(h.stats().seek_completed_generation, 1);
        let shown = shown_after(&h, before);
        assert_eq!((shown.len(), shown.first(), shown.last()), (13, Some(&0.48), Some(&0.96)));
        assert!((h.sim.clock_position(h.now) - 1.3).abs() < 0.05);
    }

    #[test]
    fn a_paused_seek_shows_the_newest_frame_at_or_before_its_position() {
        for (fps, target, shown) in [(25.0, 0.64, 0.64), (25.0, 0.65, 0.64), (50.0, 0.64, 0.64), (10.0, 0.55, 0.5), (25.0, 3.0, 1.96)] {
            let mut h = Harness::new(FakeDemux::build(2.0, fps, 0.04, 1, false, false).with_keyframes(5.0), false);
            h.sim.open();
            h.step_checked(DT);
            h.sim.send(Command::Pause(true));
            h.sim.send(Command::Seek(target, SeekPrecision::Exact, 1));
            h.step_checked(DT);
            assert_eq!(h.stats().seek_completed_generation, 1);
            assert_eq!(shown_after(&h, 1), [shown], "{fps} fps, seek to {target}");
        }
    }

    #[test]
    fn a_pause_right_after_a_seek_still_shows_the_new_position() {
        // The second seek also reaches the end of the file.
        for (target, shown) in [(1.03, 1.0), (1.95, 1.92)] {
            let mut h = Harness::new(FakeDemux::av(2.0, 25.0, 0.04).with_keyframes(5.0), false);
            h.sim.open();
            h.step_checked(DT);
            h.sim.send(Command::Seek(target, SeekPrecision::Exact, 1));
            h.sim.send(Command::Pause(true));
            h.step_checked(DT);
            assert!(matches!(h.sim.state(), State::Paused { .. }));
            assert_eq!(h.stats().seek_completed_generation, 1);
            assert_eq!(shown_after(&h, 1), [shown]);
        }
    }

    #[test]
    fn the_player_sleeps_after_one_track_has_ended() {
        for ended in [StreamKind::Audio, StreamKind::Video] {
            let mut demux = FakeDemux::av(2.0, 25.0, 0.04);
            demux.script.retain(|packet| packet.kind != ended || packet.pts < Some(0.5));
            let mut h = Harness::new(demux, false);
            h.sim.open();
            let (mut steps, mut idle) = (0, 0);
            while h.sim.state() != State::Ended {
                let before = h.stats();
                h.sim.step(h.now);
                h.assert_accounting();
                steps += 1;
                assert!(steps < 10_000, "playback never ended: {:?}", h.stats());
                // A busy loop never lets time pass, so give it a little.
                let wait = h.sim.next_wakeup(h.now).unwrap_or(0.05).max(0.0005);
                let after = Stats { steps: before.steps, ..h.stats() };
                idle += usize::from(wait <= 0.0005 && after == before);
                h.sim.audio_output_mut().consume(wait);
                h.now += wait;
            }
            assert!(idle < 20, "{idle} of {steps} steps had nothing to do after the {ended:?} track ended");
        }
    }

    #[test]
    fn the_clock_stays_with_the_audio_across_seeks_and_pauses() {
        // The device plays between two steps, and the clock must not count that time after a seek or lose it at a pause.
        let commands = |at: usize| match at {
            20 => Some(Command::Seek(0.4, SeekPrecision::Exact, 1)),
            30 | 50 | 70 => Some(Command::Pause(true)),
            40 | 60 | 80 => Some(Command::Pause(false)),
            _ => None,
        };
        let mut h = Harness::new(FakeDemux::av(4.0, 25.0, 0.04), false);
        h.sim.open();
        for at in 0..100 {
            if let Some(command) = commands(at) {
                h.sim.send(command);
            }
            h.step_checked(0.03);
        }
        let out = h.sim.audio_output();
        let heard = out.log.last().unwrap().0 + 0.04 - out.queued;
        let position = h.sim.clock_position(h.now);
        assert!((heard - position).abs() < 0.001, "heard {heard}, clock at {position}");
    }

    /// Plays a clip whose audio misses the packets in `silent`. Returns the harness at the end of playback.
    fn play_without_audio(silent: std::ops::Range<f64>) -> Harness {
        let mut demux = FakeDemux::av(4.0, 50.0, 0.04);
        demux.script.retain(|packet| packet.kind != StreamKind::Audio || !silent.contains(&packet.pts.unwrap()));
        let mut h = Harness::with_video_delay(demux, 16);
        // Devices keep a part-filled buffer queued until they are told that no more follows.
        h.sim.audio_output_mut().partial = 0.01;
        h.sim.open();
        for _ in 0..1000 {
            h.step_checked(DT);
            let out = h.sim.audio_output();
            if let Some((pts, _)) = out.log.last()
                && h.sim.state() == State::Playing
                && out.queued > 0.02
            {
                let playing = h.sim.clock_position(h.now) + out.queued;
                assert!((pts - 0.01..pts + 0.05).contains(&playing), "audio for {pts} is heard at {playing}");
            }
        }
        h
    }

    #[test]
    fn video_plays_to_the_end_when_the_audio_ends_first() {
        let h = play_without_audio(1.0..4.0);
        assert_eq!(h.sim.state(), State::Ended);
        assert_eq!(h.stats().delivered, 200, "{:?}", h.stats());
    }

    #[test]
    fn audio_and_video_stay_together_across_a_long_gap_in_the_audio() {
        for silent in [0.0..2.0, 1.0..3.0] {
            let h = play_without_audio(silent.clone());
            assert_eq!(h.sim.state(), State::Ended);
            assert_eq!(h.stats().delivered, 200, "{:?}", h.stats());
            assert!(h.sim.audio_output().log.iter().any(|(pts, _)| *pts >= silent.end));
        }
    }

    #[test]
    fn a_seek_past_the_end_of_the_audio_keeps_every_frame() {
        let mut demux = FakeDemux::av(4.0, 50.0, 0.04);
        demux.script.retain(|packet| packet.kind != StreamKind::Audio || packet.pts < Some(1.0));
        let mut h = Harness::new(demux, false);
        h.run(1000, DT, &[(5, Command::Seek(2.0, SeekPrecision::Exact, 1))]);
        assert_eq!(h.sim.state(), State::Ended);
        assert_eq!((h.stats().evicted, h.stats().missing), (0, 0), "{:?}", h.stats());
        let from_target = shown_after(&h, 0).iter().filter(|pts| **pts >= 2.0).count();
        assert_eq!(from_target, 100);
    }

    /// The frames and sound that came out in the next `seconds`.
    fn played(h: &mut Harness, seconds: f64) -> (Vec<f64>, Vec<f64>) {
        let (frames, sound) = (h.sim.video_output().delivered.len(), h.sim.audio_output().log.len());
        for _ in 0..(seconds / DT).round() as usize {
            h.step_checked(DT);
        }
        let times = |log: &[(f64, usize)]| log.iter().map(|(pts, _)| *pts).collect();
        let shown = h.sim.video_output().delivered[frames..].iter().map(|(pts, _)| *pts).collect();
        (shown, times(&h.sim.audio_output().log[sound..]))
    }

    fn assert_steady(times: &[f64], step: f64) {
        assert!(!times.is_empty() && times.windows(2).all(|pair| (pair[1] - pair[0] - step).abs() < 1e-6), "{times:?}");
    }

    #[test]
    fn a_failed_seek_back_changes_nothing() {
        for (fps, precision) in [(25.0, SeekPrecision::Exact), (25.0, SeekPrecision::Keyframe), (0.0, SeekPrecision::Exact)] {
            let demux = FakeDemux::av(6.0, fps, 0.04).with_keyframes(1.0).with_failing_seeks(&[true]);
            let mut h = Harness::new(demux, false);
            h.run(300, DT, &[]);
            let (before, pushed) = (h.sim.clock_position(h.now), h.sim.audio_output().log.len());
            h.sim.send(Command::Seek(1.0, precision, 1));
            h.step_checked(DT);
            assert_eq!((h.stats().seeks_failed, h.stats().seek_completed_generation), (1, 1));
            assert_eq!(h.sim.state(), State::Playing);
            assert!((h.sim.clock_position(h.now) - before - DT).abs() < 0.02, "the position moved");
            let (frames, _) = played(&mut h, 1.0);
            if fps > 0.0 {
                assert_steady(&frames, 1.0 / fps);
                assert!((frames[0] - before).abs() < 0.08, "{} after {before}", frames[0]);
            }
            // No sound is lost or repeated around the seek.
            let sound: Vec<f64> = h.sim.audio_output().log[pushed - 5..].iter().map(|(pts, _)| *pts).collect();
            assert_steady(&sound, 0.04);
            played(&mut h, 4.0);
            assert_eq!(h.sim.state(), State::Ended);
        }
    }

    #[test]
    fn a_failed_seek_back_while_paused_keeps_the_picture() {
        let mut h = Harness::new(FakeDemux::av(6.0, 25.0, 0.04).with_failing_seeks(&[true]), false);
        h.run(320, DT, &[(300, Command::Pause(true))]);
        let before = h.sim.clock_position(h.now);
        h.sim.send(Command::Seek(1.0, SeekPrecision::Exact, 1));
        assert_eq!(played(&mut h, 0.2), (vec![], vec![]));
        assert!(matches!(h.sim.state(), State::Paused { .. }));
        assert_eq!((h.sim.clock_position(h.now), h.stats().seek_completed_generation), (before, 1));
        h.sim.send(Command::Pause(false));
        let (frames, _) = played(&mut h, 1.0);
        assert_steady(&frames, 0.04);
        assert!((frames[0] - before).abs() < 0.08, "{} after {before}", frames[0]);
    }

    /// The packets up to the target are still to come, so reading on finds it.
    #[test]
    fn a_failed_seek_forward_still_reaches_its_target() {
        for (paused, target) in [(false, 4.0), (true, 4.0), (false, 9.0), (true, 9.0)] {
            let mut h = Harness::new(FakeDemux::av(6.0, 25.0, 0.04).with_failing_seeks(&[true]), false);
            h.run(120, DT, &[(100, Command::Pause(paused))]);
            h.sim.send(Command::Seek(target, SeekPrecision::Exact, 1));
            let (frames, _) = played(&mut h, 0.5);
            assert_eq!(frames[0], if target < 6.0 { target } else { 5.96 }, "paused {paused}");
            assert_eq!((h.stats().seeks_failed, h.stats().seek_completed_generation), (0, 1));
            assert_eq!(matches!(h.sim.state(), State::Paused { .. }), paused);
            assert_eq!(h.sim.state() == State::Ended, !paused && target > 6.0);
        }
    }

    #[test]
    fn seeks_that_follow_each_other_all_complete_when_one_fails() {
        // The second one comes before the first has shown a frame, or after.
        for (failing, landed) in [([true, false], 2.0), ([false, true], 1.0)] {
            for between in [1, 20] {
                let demux = FakeDemux::av(6.0, 25.0, 0.04).with_failing_seeks(&failing);
                let mut h = Harness::with_video_delay(demux, 5);
                h.run(300, DT, &[]);
                h.sim.send(Command::Seek(1.0, SeekPrecision::Exact, 1));
                let _ = played(&mut h, between as f64 * DT);
                h.sim.send(Command::Seek(if failing[0] { 2.0 } else { 0.5 }, SeekPrecision::Exact, 2));
                let _ = played(&mut h, 1.0);
                assert_eq!((h.stats().seeks_failed, h.stats().seek_completed_generation), (1, 2), "{failing:?} {between}");
                let since = 1.0 + if failing[0] { 0.0 } else { between as f64 * DT };
                let position = h.sim.clock_position(h.now);
                assert!((position - landed - since).abs() < 0.05, "{failing:?} {between}: at {position}");
            }
        }
    }

    #[test]
    fn a_failed_seek_at_the_end_stays_there() {
        for paused in [false, true] {
            let mut h = Harness::new(FakeDemux::av(1.0, 25.0, 0.04).with_failing_seeks(&[true]), false);
            h.run(400, DT, &[]);
            assert_eq!(h.sim.state(), State::Ended);
            if paused {
                // As the player does with keep-open.
                h.sim.send(Command::Pause(true));
                h.step_checked(DT);
            }
            let (state, position) = (h.sim.state(), h.sim.clock_position(h.now));
            h.sim.send(Command::Seek(0.0, SeekPrecision::Exact, 1));
            assert_eq!(played(&mut h, 0.5), (vec![], vec![]));
            assert_eq!((h.sim.state(), h.sim.clock_position(h.now)), (state, position));
            assert_eq!(h.stats().seek_completed_generation, 1);
            h.sim.send(Command::Pause(false));
            let _ = played(&mut h, 0.5);
            assert_eq!(h.sim.state(), State::Ended);
        }
    }

    /// Both start the sound again where it is. The sound that was read already is gone if that fails.
    #[test]
    fn speed_and_track_changes_keep_the_position_when_the_demuxer_cannot_seek() {
        for command in [Command::SetSpeed(2.0), Command::SwitchAudio(1)] {
            let demux = FakeDemux::build(9.0, 25.0, 0.04, 2, false, false).with_failing_seeks(&[true]);
            let mut h = Harness::new(demux, false);
            h.run(300, DT, &[]);
            let before = h.sim.clock_position(h.now);
            h.sim.send(command.clone());
            let (frames, sound) = played(&mut h, 2.0);
            let speed = h.sim.speed();
            assert_steady(&frames, 0.04);
            assert!((h.sim.clock_position(h.now) - before - 2.0 * speed).abs() < 0.05, "{command:?}");
            assert!(sound.windows(2).all(|pair| pair[0] < pair[1]) && sound[0] >= before - 0.04, "{sound:?}");
            assert_eq!(h.stats().seeks_failed, 0);
        }
    }

    #[test]
    fn a_subtitle_track_chosen_when_the_demuxer_cannot_seek_disturbs_nothing() {
        let demux = with_subtitles(FakeDemux::av(6.0, 25.0, 0.04), &[(200, 0.2, "early"), (200, 4.0, "late")]);
        let mut h = Harness::new(demux.with_failing_seeks(&[false, true]), false);
        h.sim.set_subs(vec![embedded_sub(200)]);
        h.run(100, DT, &[(50, Command::Seek(0.5, SeekPrecision::Exact, 1))]);
        h.sim.select_sub(Some(0));
        let (frames, _) = played(&mut h, 1.0);
        assert_steady(&frames, 0.04);
        let _ = played(&mut h, 2.3);
        assert_eq!(h.sim.subtitle_text(h.now), "late");
    }

    /// The demuxer reads the cues before the target, and then can't go to the target itself.
    #[test]
    fn a_seek_that_fails_after_the_cues_were_read_still_reaches_its_target() {
        let demux = with_subtitles(FakeDemux::av(6.0, 25.0, 0.04), &[(200, 0.8, "cue")]);
        let mut h = Harness::new(demux.with_failing_seeks(&[false, true, false]), false);
        h.sim.set_subs(vec![embedded_sub(200)]);
        h.sim.select_sub(Some(0));
        h.run(300, DT, &[]);
        h.sim.send(Command::Seek(1.0, SeekPrecision::Exact, 1));
        let (frames, _) = played(&mut h, 0.1);
        assert_eq!((frames[0], h.sim.subtitle_text(h.now).as_str()), (1.0, "cue"));
        assert_eq!(h.stats().seek_completed_generation, 1);
    }

    /// The demuxer has read past the target by then and can't go back, so a second is missing.
    #[test]
    fn a_seek_that_only_reaches_the_cues_goes_on_with_what_comes() {
        for paused in [false, true] {
            let demux = with_subtitles(FakeDemux::av(9.0, 25.0, 0.04), &[(200, 0.8, "cue")]);
            let mut h = Harness::new(demux.with_failing_seeks(&[false, true, true]), false);
            h.sim.set_subs(vec![embedded_sub(200)]);
            h.sim.select_sub(Some(0));
            h.run(600, DT, &[(580, Command::Pause(paused))]);
            h.sim.send(Command::Seek(1.0, SeekPrecision::Exact, 1));
            let (frames, _) = played(&mut h, 0.02);
            assert_eq!((h.stats().seeks_failed, h.sim.subtitle_text(h.now).as_str()), (0, "cue"));
            assert!((h.sim.clock_position(h.now) - 1.0).abs() < 0.03, "paused {paused}");
            assert_eq!((frames.len(), h.stats().seek_completed_generation), if paused { (1, 1) } else { (0, 0) });
            h.sim.send(Command::Pause(false));
            let (frames, _) = played(&mut h, 2.0);
            assert_steady(&frames, 0.04);
            assert!((1.9..2.2).contains(&frames[0]), "{}", frames[0]);
            assert!((h.sim.clock_position(h.now) - 3.0).abs() < 0.05);
            assert_eq!(h.stats().seek_completed_generation, 1);
        }
    }

    #[test]
    fn seek_while_paused_stays_paused() {
        let mut h = Harness::new(FakeDemux::av(2.0, 25.0, 0.04), false);
        h.run(
            400,
            DT,
            &[
                (10, Command::Pause(true)),
                (20, Command::Seek(1.0, SeekPrecision::Exact, 1)),
            ],
        );
        assert!(matches!(h.sim.state(), State::Paused { .. }));
        assert_eq!(h.stats().seeks_completed, 1);
    }

    #[test]
    fn pause_freezes_progress_and_resume_continues() {
        let mut h = Harness::new(FakeDemux::av(2.0, 25.0, 0.04), false);
        h.sim.open();
        for _ in 0..30 {
            h.sim.audio_output_mut().consume(DT);
            h.sim.step(h.now);
            h.now += DT;
        }
        h.sim.send(Command::Pause(true));
        h.sim.step(h.now);
        let frozen_audio = h.sim.audio_output().log.len();
        let frozen_video = h.sim.video_output().delivered.len();
        let frozen_position = h.sim.clock_position(h.now);
        for _ in 0..50 {
            h.sim.audio_output_mut().consume(DT);
            h.sim.step(h.now);
            h.now += DT;
        }
        assert_eq!(h.sim.audio_output().log.len(), frozen_audio);
        assert_eq!(h.sim.video_output().delivered.len(), frozen_video);
        assert_eq!(h.sim.clock_position(h.now), frozen_position);
        assert!(matches!(h.sim.state(), State::Paused { .. }));
        h.sim.send(Command::Pause(false));
        h.run(400, DT, &[]);
        assert_eq!(h.sim.state(), State::Ended);
        assert_eq!(h.stats().delivered, 50);
    }

    #[test]
    fn pause_freezes_a_video_only_position_and_resume_continues() {
        let mut h = Harness::new(FakeDemux::build(1.0, 25.0, 0.0, 0, false, false), false);
        h.sim.open();
        for _ in 0..30 {
            h.sim.audio_output_mut().consume(DT);
            h.sim.step(h.now);
            h.now += DT;
        }
        h.sim.send(Command::Pause(true));
        h.sim.step(h.now);
        let frozen_position = h.sim.clock_position(h.now);
        for _ in 0..50 {
            h.sim.audio_output_mut().consume(DT);
            h.sim.step(h.now);
            h.now += DT;
        }
        assert_eq!(h.sim.clock_position(h.now), frozen_position);
        assert!(matches!(h.sim.state(), State::Paused { .. }));
        h.sim.send(Command::Pause(false));
        h.run(400, DT, &[]);
        assert_eq!(h.sim.state(), State::Ended);
        assert_eq!(h.stats().delivered, 25);
    }

    #[test]
    fn disabling_audio_stops_it_while_video_continues() {
        let mut h = Harness::new(FakeDemux::av(2.0, 25.0, 0.04), false);
        h.sim.open();
        for _ in 0..30 {
            h.sim.audio_output_mut().consume(DT);
            h.sim.step(h.now);
            h.now += DT;
        }
        let pushed = h.sim.audio_output().log.len();
        let presented = h.sim.video_output().delivered.len();
        assert!(pushed > 0 && presented > 0);
        h.sim.send(Command::DisableAudio);
        h.sim.step(h.now);
        h.now += DT;
        for _ in 0..10 {
            h.sim.audio_output_mut().consume(DT);
            h.sim.step(h.now);
            h.now += DT;
        }
        assert_eq!(h.sim.audio_output().log.len(), pushed, "disabled audio kept playing");
        assert!(h.sim.video_output().delivered.len() > presented);
        h.sim.send(Command::SwitchAudio(0));
        for _ in 0..20 {
            h.sim.audio_output_mut().consume(DT);
            h.sim.step(h.now);
            h.now += DT;
            if h.sim.audio_output().log.len() > pushed {
                break;
            }
        }
        assert!(h.sim.audio_output().log.len() > pushed, "re-selected audio never resumed");
    }

    #[test]
    fn the_sound_can_be_changed_after_the_file_is_read_to_its_end() {
        for (command, is_off) in [(Command::SwitchAudio(1), false), (Command::DisableAudio, true)] {
            let mut h = Harness::new(FakeDemux::build(3.0, 25.0, 0.04, 2, false, false), false);
            h.run(1, DT, &[]);
            while h.sim.state() == State::Playing {
                h.step_checked(DT);
            }
            assert_eq!(h.sim.state(), State::Draining);
            let position = h.sim.clock_position(h.now);
            assert!(position < 2.95, "{position}");
            h.sim.send(command.clone());
            let (frames, sound) = played(&mut h, 1.0);
            assert_eq!(h.stats().commands_ignored, 0, "{command:?}");
            assert_eq!(h.sim.state(), State::Ended, "{command:?}");
            assert_steady(&frames, 0.04);
            assert!(*frames.last().unwrap() > 2.95, "{command:?}: {frames:?}");
            assert_eq!(sound.is_empty(), is_off, "{command:?}: {sound:?}");
            assert_eq!(h.sim.demux().selected_audio() == 1, !is_off);
        }
    }

    #[test]
    fn seeks_from_where_playback_is_add_up() {
        let by = |offset, generation| Command::SeekBy(offset, SeekPrecision::Exact, generation);
        let to = |target, generation| Command::Seek(target, SeekPrecision::Exact, generation);
        for (at_once, commands, wanted) in [
            (true, vec![by(1.0, 1), by(1.0, 2), by(1.0, 3)], 3.0),
            (false, vec![by(1.0, 1), by(1.0, 2), by(1.0, 3)], 3.0),
            (true, vec![to(5.0, 1), by(-1.0, 2)], 4.0),
            (true, vec![by(1.0, 1), to(5.0, 2)], 5.0),
            (true, vec![by(1.0, 1), Command::Pause(true), by(-9.0, 2)], 0.0),
        ] {
            let mut h = Harness::new(FakeDemux::av(9.0, 25.0, 0.04).with_keyframes(1.0), true);
            h.run(1, DT, &[]);
            h.sim.send(Command::Pause(true));
            h.sim.send(to(0.0, 0));
            h.step_checked(DT);
            let seeks = h.stats().seeks_completed;
            let last = commands.iter().filter(|command| !matches!(command, Command::Pause(_))).count() as u64;
            for command in commands.clone() {
                h.sim.send(command);
                if !at_once {
                    h.step_checked(DT);
                }
            }
            h.step_checked(DT);
            assert!((h.sim.clock_position(h.now) - wanted).abs() < 1e-6, "{commands:?}: {}", h.sim.clock_position(h.now));
            assert_eq!(h.stats().seek_completed_generation, last, "{commands:?}");
            let is_merged = at_once && commands.len() as u64 == last;
            assert_eq!(h.stats().seeks_completed - seeks, if is_merged { 1 } else { last }, "{commands:?}");
        }
    }

    #[test]
    fn a_step_shows_the_next_picture_or_the_one_before() {
        for fps in [15.0, 24000.0 / 1001.0, 25.0, 60.0, 120.0] {
            let mut h = Harness::new(FakeDemux::av(4.0, fps, 0.04).with_keyframes(1.0), true);
            h.run(1, DT, &[]);
            h.sim.send(Command::Pause(true));
            h.sim.send(Command::Seek(1.5, SeekPrecision::Exact, 1));
            h.step_checked(DT);
            let picture = |h: &Harness| h.sim.video_output().delivered.last().unwrap().0;
            let mut shown = picture(&h);
            for (at, is_forward) in [[true; 9], [false; 9]].concat().into_iter().enumerate() {
                h.sim.send(Command::Step(if is_forward { 1 } else { -1 }, at as u64 + 2));
                h.step_checked(DT);
                let wanted = shown + if is_forward { 1.0 / fps } else { -1.0 / fps };
                shown = picture(&h);
                assert!((shown - wanted).abs() < 1e-6, "{fps} pictures a second, step {at}: {shown}, not {wanted}");
                assert!((h.sim.clock_position(h.now) - shown).abs() < 1.0 / fps, "{fps}, step {at}");
                assert_eq!(h.stats().seek_completed_generation, at as u64 + 2);
            }
        }
    }

    /// Beyond the end the time stays at the end, so that one press back gets back into the file.
    #[test]
    fn a_seek_beyond_the_end_lands_on_it() {
        let to = |target, generation| Command::Seek(target, SeekPrecision::Exact, generation);
        // The pictures here don't state how long they last.
        for (demux, end) in [
            (FakeDemux::av(4.0, 25.0, 0.04), 4.0),
            (FakeDemux::av(4.0, 25.0, 0.0), 3.96),
            (FakeDemux::av(4.0, 0.0, 0.04), 4.0),
            (FakeDemux::av(4.0, 25.0, 0.04).with_failing_seeks(&[true]), 4.0),
        ] {
            let mut h = Harness::new(demux.with_keyframes(1.0), true);
            h.run(1, DT, &[]);
            h.sim.send(Command::Pause(true));
            h.step_checked(DT);
            for (generation, target) in [(1, 60.0), (2, 4.5)] {
                h.sim.send(to(target, generation));
                h.step_checked(DT);
                assert!((h.sim.clock_position(h.now) - end).abs() < 1e-6, "{target}: {}", h.sim.clock_position(h.now));
                assert_eq!(h.stats().seek_completed_generation, generation);
                assert!(h.stats().last_presented_pts_ns.is_none_or(|shown| (shown as f64 / 1e9 - 3.96).abs() < 1e-6));
            }
            h.sim.send(Command::Step(1, 3));
            h.step_checked(DT);
            assert!((h.sim.clock_position(h.now) - end).abs() < 1e-6, "a step on: {}", h.sim.clock_position(h.now));
            h.sim.send(Command::Pause(false));
            for _ in 0..50 {
                h.step_checked(DT);
            }
            assert_eq!(h.sim.state(), State::Ended);
        }
        // Within the last picture, such as a slide, the time is the one that was asked for.
        let mut slides = FakeDemux::av(4.0, 0.5, 0.0);
        slides.script.iter_mut().for_each(|packet| packet.duration = Some(2.0));
        let mut h = Harness::new(slides, true);
        h.run(1, DT, &[]);
        h.sim.send(Command::Pause(true));
        h.sim.send(to(3.0, 1));
        h.step_checked(DT);
        assert!((h.sim.clock_position(h.now) - 3.0).abs() < 1e-6, "{}", h.sim.clock_position(h.now));
    }

    /// Some readers refuse a time beyond the end. Reading everything up to there would take long in a long file.
    #[test]
    fn a_seek_beyond_the_end_of_a_long_file_does_not_read_all_of_it() {
        for fps in [0.0, 25.0] {
            for paused in [true, false] {
                let mut h = Harness::new(FakeDemux::av(2000.0, fps, 0.04).with_keyframes(1.0).with_length(2000.0), true);
                h.run(1, DT, &[]);
                h.sim.send(Command::Pause(paused));
                h.step_checked(DT);
                let before = h.sim.demux().reads;
                h.sim.send(Command::Seek(5000.0, SeekPrecision::Exact, 1));
                h.step_checked(DT);
                assert_eq!(h.stats().seek_completed_generation, 1);
                assert!((h.sim.clock_position(h.now) - 2000.0).abs() < 0.05, "{}", h.sim.clock_position(h.now));
                let reads = h.sim.demux().reads - before;
                assert!(reads < 200, "{reads} packets read");
            }
        }
    }

    /// Presses that come while the player is busy with a slow seek are one piece of work, so that it ends soon after the
    /// key is let go. Each still counts.
    #[test]
    fn steps_that_wait_become_one_seek() {
        for fps in [24000.0 / 1001.0, 60.0] {
            let mut h = Harness::new(FakeDemux::av(20.0, fps, 0.04).with_keyframes(5.0), true);
            h.run(1, DT, &[]);
            h.sim.send(Command::Pause(true));
            h.sim.send(Command::Seek(9.0, SeekPrecision::Exact, 1));
            h.step_checked(DT);
            let picture = |h: &Harness| (h.sim.video_output().delivered.last().unwrap().0 * fps).round() as i64;
            let mut generation = 1;
            for (steps, wanted) in [(vec![1; 90], 90), (vec![-1; 90], -90), (vec![1, 1, 1, -1], 2), (vec![1, -1], 0), (vec![-1, -1], -2)] {
                let (shown, seeks, reads) = (picture(&h), h.sim.demux().seeks, h.sim.demux().reads);
                for step in &steps {
                    generation += 1;
                    h.sim.send(Command::Pause(true));
                    h.sim.send(Command::Step(*step, generation));
                }
                h.step_checked(DT);
                assert_eq!(picture(&h) - shown, wanted, "{fps} pictures a second");
                assert_eq!(h.sim.demux().seeks - seeks, 1, "{fps}, {wanted} steps");
                // Up to the picture, and then again from the keyframe before it, with the sound between.
                let limit = (90.0 + 5.0 * fps) as usize * 3;
                assert!(h.sim.demux().reads - reads < limit, "{fps}, {wanted} steps: {} reads", h.sim.demux().reads - reads);
                assert_eq!(h.stats().seek_completed_generation, generation);
            }
            // Steps past the end stay at the last picture, and an absolute seek takes the place of steps that wait.
            for _ in 0..2000 {
                h.sim.send(Command::Step(1, generation));
            }
            h.step_checked(DT);
            assert_eq!(picture(&h), (20.0 * fps).ceil() as i64 - 1);
            let seeks = h.sim.demux().seeks;
            h.sim.send(Command::Step(-1, generation));
            h.sim.send(Command::Seek(3.0, SeekPrecision::Exact, generation));
            h.step_checked(DT);
            assert_eq!((picture(&h), h.sim.demux().seeks - seeks), ((3.0 * fps + 0.03).floor() as i64, 1));
        }
    }

    #[test]
    fn timestamp_gaps_and_overlaps_reach_the_sample_timeline() {
        let mut demux = FakeDemux::build(0.3, 0.0, 0.04, 1, false, false);
        demux.script.truncate(3);
        for (packet, pts) in demux.script.iter_mut().zip([0.10, 0.20, 0.22]) {
            packet.pts = Some(pts);
        }
        let mut h = Harness::new(demux, false);
        h.run(300, 0.01, &[]);
        assert_eq!(h.sim.state(), State::Ended);
        let segments = &h.sim.audio_output().segments;
        let mut runs: Vec<(usize, bool)> = Vec::new();
        for &(frames, silent) in segments {
            if let Some(last) = runs.last_mut()
                && last.1 == silent
            {
                last.0 += frames;
                continue;
            }
            runs.push((frames, silent));
        }
        assert_eq!(runs, vec![(4800, true), (1920, false), (2880, true), (2880, false)]);
    }

    #[test]
    fn seek_and_track_switch_reset_audio_alignment() {
        let mut h = Harness::new(FakeDemux::build(3.0, 25.0, 0.04, 2, false, false), false);
        h.sim.open();
        for _ in 0..35 { h.step_checked(0.01); }
        let before_seek = h.sim.audio_output().log.len();
        h.sim.send(Command::Seek(1.0, SeekPrecision::Exact, 12));
        h.sim.step(h.now);
        for _ in 0..10 { h.step_checked(0.01); }
        let output = h.sim.audio_output();
        let first = output.log.iter().zip(&output.segments).skip(before_seek)
            .find(|(_, (_, silent))| !*silent).unwrap().0;
        assert!((first.0 - 1.0).abs() <= 0.041, "seek resumed at {}", first.0);
        let position = h.sim.clock_position(h.now);
        let before_switch = output.log.len();
        h.sim.send(Command::SwitchAudio(1));
        for _ in 0..20 { h.step_checked(0.01); }
        let output = h.sim.audio_output();
        let first = output.log.iter().zip(&output.segments).skip(before_switch)
            .find(|(_, (_, silent))| !*silent).unwrap().0;
        assert_eq!(first.1, 1);
        assert!((first.0 - position).abs() <= 0.081, "switch resumed at {}, position {position}", first.0);
    }

    #[test]
    fn delayed_audio_starts_after_video_preroll() {
        let mut demux = FakeDemux::build(0.4, 25.0, 0.04, 1, false, false);
        demux.script.retain(|packet| packet.kind != StreamKind::Audio || packet.pts.unwrap() < 0.12);
        for packet in &mut demux.script {
            if packet.kind == StreamKind::Audio { packet.pts = packet.pts.map(|pts| pts + 0.1); }
        }
        demux.script.sort_by(|a, b| a.pts.unwrap().total_cmp(&b.pts.unwrap()));
        let mut h = Harness::new(demux, false);
        h.sim.enable_video_preroll();
        h.run(300, 0.01, &[]);
        assert_eq!(h.sim.state(), State::Ended);
        let segments = &h.sim.audio_output().segments;
        let silence: usize = segments.iter().take_while(|(_, silent)| *silent).map(|(frames, _)| frames).sum();
        assert_eq!(silence, 4800);
        assert!(segments.iter().any(|(_, silent)| !silent));
        assert_eq!(h.sim.video_output().delivered.first().unwrap().0, 0.0);
    }

    #[test]
    fn speed_transition_restarts_at_audible_position_and_stays_paused() {
        let mut h = Harness::new(FakeDemux::build(3.0, 25.0, 0.04, 1, false, false), false);
        h.sim.open();
        for _ in 0..40 { h.step_checked(0.01); }
        let before = h.sim.clock_position(h.now);
        let pushed = h.sim.audio_output().log.len();
        h.sim.send(Command::SetSpeed(2.0));
        h.sim.step(h.now);
        let after = h.sim.clock_position(h.now);
        assert!((after - before).abs() <= 0.011, "{before} -> {after}");
        let output = h.sim.audio_output();
        let resumed = output.log.iter().zip(&output.segments).skip(pushed)
            .find(|(_, (_, silent))| !*silent).unwrap().0.0;
        assert!((resumed - after).abs() <= 0.041, "resumed {resumed}, position {after}");
        h.sim.send(Command::Pause(true));
        h.sim.step(h.now);
        let paused = h.sim.clock_position(h.now);
        h.sim.send(Command::SetSpeed(0.5));
        h.sim.step(h.now);
        h.now += 1.0;
        h.sim.step(h.now);
        assert!((h.sim.clock_position(h.now) - paused).abs() < 1e-9);
        h.sim.send(Command::Pause(false));
        h.sim.step(h.now);
        for _ in 0..20 { h.step_checked(0.01); }
        let advance = h.sim.clock_position(h.now) - paused;
        assert!((advance - 0.1).abs() < 0.02, "advance {advance}");
    }

    #[test]
    fn speed_change_preserves_pending_seek_completion() {
        let mut h = Harness::new(FakeDemux::av(3.0, 25.0, 0.04), false);
        h.sim.open();
        h.sim.send(Command::Seek(1.0, SeekPrecision::Exact, 9));
        h.sim.send(Command::SetSpeed(2.0));
        for _ in 0..30 {
            h.step_checked(0.01);
            if h.stats().seek_completed_generation == 9 { break; }
        }
        assert_eq!(h.stats().seek_completed_generation, 9);
        assert_eq!(h.sim.speed(), 2.0);
    }

    #[test]
    fn a_speed_set_at_the_end_holds_for_what_plays_next() {
        let mut h = Harness::new(FakeDemux::av(1.0, 25.0, 0.04), false);
        h.run(400, DT, &[]);
        assert_eq!(h.sim.state(), State::Ended);
        let position = h.sim.clock_position(h.now);
        for speed in [1.5, 2.0] {
            h.sim.send(Command::SetSpeed(speed));
        }
        h.step_checked(DT);
        assert_eq!((h.sim.state(), h.sim.clock_position(h.now), h.sim.speed()), (State::Ended, position, 2.0));
        h.sim.send(Command::Seek(0.0, SeekPrecision::Exact, 1));
        h.step_checked(DT);
        let before = h.sim.clock_position(h.now);
        let _ = played(&mut h, 0.3);
        assert!((h.sim.clock_position(h.now) - before - 0.6).abs() < 0.05);
    }

    #[test]
    fn speed_change_advances_system_clock_faster() {
        let mut h = Harness::new(FakeDemux::build(1.0, 25.0, 0.0, 0, false, false), false);
        h.sim.open();
        h.sim.send(Command::SetSpeed(2.0));
        h.sim.step(h.now);
        let at_start = h.sim.clock_position(h.now);
        h.now += 1.0;
        assert!((h.sim.clock_position(h.now) - at_start - 2.0).abs() < 1e-9);
    }

    #[test]
    fn audio_track_switch_routes_later_chunks_to_new_stream() {
        let mut h = Harness::new(FakeDemux::build(2.0, 25.0, 0.04, 2, false, false), false);
        h.run(600, DT, &[(1, Command::SwitchAudio(1))]);
        assert_eq!(h.sim.state(), State::Ended);
        let log = &h.sim.audio_output().log;
        assert!(!log.is_empty());
        let switch_at = log.iter().position(|(_, stream)| *stream == 1).expect("switched");
        assert!(log[..switch_at].iter().all(|(_, stream)| *stream == 0));
        assert!(log[switch_at..].iter().all(|(_, stream)| *stream == 1));
    }

    #[test]
    fn missing_timestamps_still_progress_to_ended() {
        let mut h = Harness::new(FakeDemux::build(1.0, 25.0, 0.04, 1, false, true), false);
        h.run(400, DT, &[]);
        assert_eq!(h.sim.state(), State::Ended);
        let audio: Vec<f64> = h.sim.audio_output().log.iter().map(|(pts, _)| *pts).collect();
        let mut sorted = audio.clone();
        sorted.sort_by(|a, b| a.total_cmp(b));
        assert_eq!(audio, sorted);
        let presented: Vec<f64> = h.sim.video_output().delivered.iter().map(|(pts, _)| *pts).collect();
        let mut sorted = presented.clone();
        sorted.sort_by(|a, b| a.total_cmp(b));
        assert_eq!(presented, sorted);
    }

    #[test]
    fn trailing_frames_present_after_eof_before_ended() {
        let mut h = Harness::new(FakeDemux::av(0.4, 25.0, 0.04), false);
        h.run(300, DT, &[]);
        assert_eq!(h.sim.state(), State::Ended);
        assert_eq!(h.stats().delivered, 10);
    }

    #[test]
    fn what_cannot_be_decoded_is_left_out_and_the_rest_stays_in_time() {
        for (audio, video, read) in [(0..0, 10..15, 0..0), (10..15, 0..0, 0..0), (0..0, 0..0, 20..30), (1..6, 1..11, 1..4)] {
            let mut demux = FakeDemux::av(2.0, 25.0, 0.04);
            demux.damaged_reads = read.clone();
            let mut h = Harness::new(demux, false);
            h.sim.enable_video_preroll();
            h.sim.test_handles().1.failing_sends = audio.clone();
            h.sim.test_handles().2.failing_sends = video.clone();
            h.run(600, DT, &[]);
            let case = format!("audio {audio:?}, video {video:?}, read {read:?}");
            assert_eq!(h.sim.state(), State::Ended, "{case}");
            let stats = h.stats();
            let left_out = (audio.len() + video.len() + read.len()) as u64;
            assert_eq!((stats.damaged, stats.failures, stats.dropped_late), (left_out, 0, 0), "{case}");
            assert_eq!(stats.audio_chunks + stats.delivered + left_out, 100, "{case}");
            assert!(h.sim.damage().is_some(), "{case}");
            assert_eq!(h.sim.video_output().delivered.last().map(|(pts, _)| *pts), Some(1.96), "{case}");
        }
    }

    #[test]
    fn a_late_first_picture_does_not_hold_back_the_sound_if_damage_made_it_late() {
        let mut h = Harness::new(FakeDemux::av(2.0, 25.0, 0.04), false);
        h.sim.enable_video_preroll();
        h.sim.test_handles().2.failing_sends = 1..26;
        h.run(600, DT, &[]);
        assert_eq!(h.sim.state(), State::Ended);
        assert_eq!(h.sim.audio_output().log.first().map(|(pts, _)| *pts), Some(0.0));
        assert_eq!(h.sim.video_output().delivered.first().map(|(pts, _)| *pts), Some(1.0));
        assert_eq!(h.stats().dropped_late, 0);
    }

    #[test]
    fn a_file_where_nothing_can_be_decoded_reaches_error() {
        let mut h = Harness::new(FakeDemux::av(2.0, 25.0, 0.04), false);
        h.sim.enable_video_preroll();
        h.sim.test_handles().1.failing_sends = 1..usize::MAX;
        h.sim.test_handles().2.failing_sends = 1..usize::MAX;
        h.run(600, DT, &[]);
        assert_eq!(h.sim.state(), State::Error);
        assert_eq!(h.sim.failure(), Some("audio decode failed"));
        assert_eq!(h.stats().failures, 1);
    }

    #[test]
    fn a_long_file_where_nothing_can_be_decoded_fails_before_its_end() {
        let mut h = Harness::new(FakeDemux::av(1000.0, 25.0, 0.04), false);
        h.sim.test_handles().1.failing_sends = 1..usize::MAX;
        h.sim.test_handles().2.failing_sends = 1..usize::MAX;
        h.run(3000, DT, &[]);
        assert_eq!(h.sim.state(), State::Error);
        assert_eq!(h.stats().damaged, crate::sched::FRUITLESS_FAILURES);
    }

    #[test]
    fn output_failure_reaches_error() {
        let mut h = Harness::new(FakeDemux::av(2.0, 25.0, 0.04), false);
        h.sim.test_handles().3.fail_at_present = Some(1);
        h.run(600, DT, &[]);
        assert_eq!(h.sim.state(), State::Error);
    }

    #[test]
    fn demux_error_reaches_error() {
        let mut h = Harness::new(FakeDemux::av(2.0, 25.0, 0.04), false);
        h.sim.test_handles().0.fail_at_read = Some(20);
        h.run(600, DT, &[]);
        assert_eq!(h.sim.state(), State::Error);
    }

    #[test]
    fn close_during_playback_returns_to_idle() {
        let mut h = Harness::new(FakeDemux::av(2.0, 25.0, 0.04), false);
        h.run(600, DT, &[(10, Command::Close)]);
        assert_eq!(h.sim.state(), State::Idle);
    }

    #[test]
    fn stale_commands_are_ignored_not_fatal() {
        let mut h = Harness::new(FakeDemux::av(0.4, 25.0, 0.04), false);
        h.run(300, DT, &[]);
        assert_eq!(h.sim.state(), State::Ended);
        h.sim.send(Command::DisableAudio);
        h.sim.send(Command::SwitchAudio(3));
        for _ in 0..5 {
            h.sim.audio_output_mut().consume(DT);
            h.sim.step(h.now);
            h.now += DT;
        }
        assert_eq!(h.sim.state(), State::Ended);
        assert_eq!(h.stats().commands_ignored, 2);
    }

    #[test]
    fn frame_accounting_holds_through_overflow_and_late_frames() {
        let mut h = Harness::with_video_delay(
            FakeDemux::build(4.0, 25.0, 0.0, 0, false, false),
            70,
        );
        h.sim.open();
        let mut overflow = false;
        let mut late = false;
        let mut missing = false;
        for step in 0..600 {
            if step == 120 {
                h.now += 2.0;
            }
            h.step_checked(DT);
            overflow |= h.stats().evicted > 0;
            late |= h.stats().dropped_late > 0;
            missing |= h.stats().missing > 0;
            if h.sim.state() == State::Ended {
                break;
            }
        }
        assert_eq!(h.sim.state(), State::Ended);
        assert!(overflow, "the 64-frame cap never evicted a frame: {:?}", h.stats());
        assert!(late, "no frame was dropped late: {:?}", h.stats());
        assert!(missing, "a native frame evicted after draining was never counted: {:?}", h.stats());
        assert_eq!(
            h.stats().delivered,
            h.sim.video_output().delivered.len() as u64
        );
    }

    #[test]
    fn frame_accounting_holds_across_a_seek() {
        let mut h = Harness::new(FakeDemux::av(4.0, 25.0, 0.04), false);
        h.sim.open();
        for _ in 0..40 {
            h.step_checked(DT);
        }
        h.sim.send(Command::Seek(3.0, SeekPrecision::Exact, 1));
        for _ in 0..600 {
            h.step_checked(DT);
            if h.sim.state() == State::Ended {
                break;
            }
        }
        assert_eq!(h.sim.state(), State::Ended);
        assert_eq!(h.stats().seeks_completed, 1);
        assert!(
            h.stats().flushed > 0,
            "the seek discarded nothing: {:?}",
            h.stats()
        );
        assert_eq!(
            h.stats().delivered,
            h.sim.video_output().delivered.len() as u64
        );
    }

    #[test]
    fn a_late_frame_releases_its_native_frame() {
        let mut h = Harness::new(FakeDemux::build(0.04, 25.0, 0.0, 0, false, false), false);
        h.sim.open();
        h.now = 10.0;
        h.sim.step(h.now);
        assert_eq!(h.stats().dropped_late, 1);
        assert_eq!(
            h.storage.borrow().frames.len(),
            0,
            "the late frame stayed in native storage"
        );
        h.assert_accounting();
    }

    #[test]
    fn every_command_the_state_rejects_is_counted() {
        let mut h = Harness::new(FakeDemux::av(0.4, 25.0, 0.04), false);
        h.run(300, DT, &[(5, Command::Close)]);
        assert_eq!(h.sim.state(), State::Idle);
        h.sim.send(Command::Pause(true));
        h.sim.send(Command::DisableAudio);
        h.sim.send(Command::Seek(0.2, SeekPrecision::Exact, 1));
        h.step_checked(DT);
        assert_eq!(h.sim.state(), State::Idle);
        assert_eq!(h.stats().commands_ignored, 3);
        assert_eq!(h.stats().seeks_completed, 0);
    }

    #[test]
    fn switching_to_an_unusable_audio_track_keeps_the_current_one() {
        let mut h = Harness::new(FakeDemux::build(2.0, 25.0, 0.04, 2, false, false), false);
        h.sim.open();
        for _ in 0..10 {
            h.step_checked(DT);
        }
        h.sim.send(Command::SwitchAudio(5));
        h.step_checked(DT);
        assert_eq!(h.stats().commands_ignored, 1, "a missing track was not ignored");
        h.sim.test_handles().1.reject_reconfigure = true;
        h.sim.send(Command::SwitchAudio(1));
        h.step_checked(DT);
        assert_eq!(h.stats().commands_ignored, 2, "a track the decoder rejects was not ignored");
        assert_eq!(h.sim.demux().selected_audio(), 0);
        for _ in 0..20 {
            h.step_checked(DT);
        }
        assert_eq!(h.sim.state(), State::Playing);
        assert!(h.sim.audio_output().log.iter().all(|(_, stream)| *stream == 0));
    }

    #[test]
    fn frames_still_inside_the_decoder_are_pending_until_flushed() {
        let mut h = Harness::new(FakeDemux::av(2.0, 25.0, 0.04), false);
        h.sim.open();
        for _ in 0..10 {
            h.step_checked(DT);
        }
        let before = h.stats();
        h.storage.borrow_mut().push(5.0);
        h.storage.borrow_mut().push(5.04);
        let held = h.stats();
        assert_eq!(held.frames_pending, before.frames_pending + 2);
        h.assert_accounting();
        h.sim.send(Command::Close);
        h.step_checked(DT);
        assert_eq!(h.sim.state(), State::Idle);
        let closed = h.stats();
        assert_eq!(closed.flushed, held.flushed + held.frames_pending);
        assert_eq!(closed.frames_pending, 0);
    }

    #[test]
    fn av_seek_completes_only_once_a_frame_at_the_target_is_shown() {
        let mut h = Harness::with_video_delay(FakeDemux::av(4.0, 25.0, 0.04), 5);
        h.sim.open();
        for _ in 0..20 {
            h.step_checked(DT);
        }
        h.sim.send(Command::Seek(3.0, SeekPrecision::Exact, 4));
        for _ in 0..200 {
            h.step_checked(DT);
            if h.stats().seek_completed_generation == 4 {
                break;
            }
        }
        let stats = h.stats();
        assert_eq!(stats.seek_completed_generation, 4, "seek never completed: {stats:?}");
        let shown = stats.last_presented_pts_ns.expect("a frame was shown");
        assert!(shown >= 2_960_000_000, "seek completed before the target frame: {stats:?}");
    }

    #[test]
    fn subtitle_selection_ignores_tracks_that_do_not_exist() {
        let mut h = Harness::new(FakeDemux::av(1.0, 25.0, 0.04), false);
        h.sim.open();
        assert_eq!(h.sim.selected_sub(), None);
        h.sim.select_sub(Some(0));
        assert_eq!(h.sim.selected_sub(), None);
        assert_eq!(h.sim.add_sub(fed_sub()), 0);
        assert_eq!(h.sim.selected_sub(), Some(0));
        h.sim.select_sub(Some(1));
        assert_eq!(h.sim.selected_sub(), None);
        h.sim.select_sub(Some(0));
        assert_eq!(h.sim.selected_sub(), Some(0));
        h.sim.select_sub(None);
        assert_eq!(h.sim.selected_sub(), None);
    }

    #[test]
    fn video_preroll_starts_audio_at_the_first_video_frame() {
        let run = |preroll: bool| {
            let mut demux = FakeDemux::av(2.0, 25.0, 0.04);
            for packet in &mut demux.script {
                if packet.kind == StreamKind::Video {
                    packet.pts = packet.pts.map(|pts| pts + 0.5);
                }
            }
            demux.script.sort_by(|a, b| a.pts.unwrap().total_cmp(&b.pts.unwrap()));
            let mut h = Harness::new(demux, false);
            if preroll {
                h.sim.enable_video_preroll();
            }
            h.run(600, DT, &[]);
            assert_eq!(h.sim.state(), State::Ended);
            assert_eq!(h.sim.video_output().delivered.first().map(|(pts, _)| *pts), Some(0.5));
            h.sim.audio_output().log.first().map(|(pts, _)| *pts)
        };
        let first_audio = run(true).expect("audio played");
        assert!((first_audio - 0.5).abs() < 1e-9, "preroll played audio from {first_audio}, before the first frame");
        assert_eq!(run(false), Some(0.0));
    }

    #[test]
    fn audio_wakeup_lands_at_the_low_water_mark() {
        let mut h = Harness::new(FakeDemux::build(2.0, 0.0, 0.04, 1, false, false), false);
        h.sim.open();
        for _ in 0..10 {
            h.step_checked(DT);
        }
        let queued = h.sim.audio_output().queued_seconds();
        assert!(queued > 0.06, "queue {queued} is below the low-water mark");
        let wait = h.sim.next_wakeup(h.now).expect("playing");
        assert!((queued - wait - 0.06).abs() < 1e-9, "woke {wait}s into a {queued}s queue");
    }

    #[test]
    fn audio_without_timestamps_is_stamped_back_to_back() {
        let mut h = Harness::new(FakeDemux::build(0.38, 0.0, 0.04, 1, false, true), false);
        h.run(300, DT, &[]);
        assert_eq!(h.sim.state(), State::Ended);
        let pts: Vec<f64> = h.sim.audio_output().log.iter().map(|(pts, _)| *pts).collect();
        assert_eq!(pts.len(), 10, "{pts:?}");
        for (index, pts) in pts.iter().enumerate() {
            assert!((pts - index as f64 * 0.04).abs() < 1e-9, "chunk {index} stamped {pts}");
        }
        assert!(h.sim.audio_output().segments.iter().all(|(_, silent)| !silent));
    }

    fn embedded_sub(index: usize) -> EngineSub {
        let info = player_media::StreamInfo {
            index,
            kind: player_media::StreamKind::Subtitle,
            codec_name: "subrip".to_owned(), profile: -99,
            width: 0,
            height: 0,
            sample_rate: 0,
            channels: 0,
            time_base: (1, 1000),
            duration_seconds: None,
            extradata: Vec::new(),
            channel_mask: 0,
            attached: false,
            default: false,
            forced: false,
            language: None,
            title: None,
            ..Default::default()
        };
        EngineSub::open_embedded(&info).expect("subrip opens")
    }

    fn with_subtitles(mut demux: FakeDemux, cues: &[(usize, f64, &str)]) -> FakeDemux {
        for (stream, pts, text) in cues {
            demux.script.push(Packet {
                stream: *stream,
                kind: StreamKind::Subtitle,
                pts: Some(*pts),
                pts_ticks: None,
                duration: Some(0.5),
                payload: text.as_bytes().to_vec(),
                part: None,
                trim: (0.0, 0.0),
            });
        }
        demux.script.sort_by(|a, b| a.pts.unwrap().total_cmp(&b.pts.unwrap()));
        demux
    }

    const CUES: [(usize, f64, &str); 4] = [(7, 0.5, "S1"), (8, 0.55, "E1"), (7, 1.2, "S2"), (8, 1.25, "E2")];

    #[test]
    fn each_subtitle_stream_reaches_its_own_track() {
        let mut h = Harness::new(with_subtitles(FakeDemux::av(2.0, 25.0, 0.04), &CUES), false);
        h.sim.set_subs(vec![embedded_sub(7), embedded_sub(8)]);
        h.sim.select_sub(Some(0));
        h.run(600, DT, &[]);
        assert_eq!(h.sim.state(), State::Ended);
        assert_eq!(h.sim.subs()[0].text_at(700), "S1");
        assert_eq!(h.sim.subs()[0].text_at(1300), "S2");
        assert_eq!(h.sim.subs()[1].text_at(700), "E1");
    }

    #[test]
    fn a_seek_primes_the_cue_already_on_screen_at_the_target() {
        let mut h = Harness::new(with_subtitles(FakeDemux::av(2.0, 25.0, 0.04), &CUES), false);
        h.sim.set_subs(vec![embedded_sub(7), embedded_sub(8)]);
        h.sim.select_sub(Some(1));
        h.run(1, DT, &[(0, Command::Seek(0.8, SeekPrecision::Exact, 1))]);
        assert_eq!(h.stats().seeks_completed, 1);
        assert_eq!(h.sim.subtitle_text(0.0), "E1");
        assert_eq!(h.sim.subs()[0].text_at(800), "S1");
    }

    #[test]
    fn a_newly_selected_track_shows_the_cue_on_screen() {
        // Both cues of 0.5 s show at 0.8 s. The second case gets there by a seek without a selected track.
        for seek in [false, true] {
            for paused in [false, true] {
                let mut h = Harness::new(with_subtitles(FakeDemux::av(2.0, 25.0, 0.04), &CUES), false);
                h.sim.set_subs(vec![embedded_sub(7), embedded_sub(8)]);
                h.sim.open();
                if seek {
                    h.step_checked(DT);
                    h.sim.send(Command::Seek(0.8, SeekPrecision::Exact, 1));
                }
                while h.sim.clock_position(h.now) < 0.8 {
                    h.step_checked(DT);
                }
                h.sim.send(Command::Pause(paused));
                h.step_checked(DT);
                for (track, text) in [(0, "S1"), (1, "E1")] {
                    h.sim.select_sub(Some(track));
                    h.step_checked(DT);
                    assert_eq!(h.sim.subtitle_text(h.now), text, "seek {seek}, paused {paused}");
                }
                assert!(h.sim.clock_position(h.now) < 0.9);
            }
        }
    }

    #[test]
    fn a_seek_stops_looking_for_cues_soon_after_its_target() {
        let demux = with_subtitles(FakeDemux::av(100.0, 25.0, 0.04), &[(7, 0.5, "S1"), (7, 99.0, "S2")]);
        let mut h = Harness::new(demux, false);
        h.sim.set_subs(vec![embedded_sub(7)]);
        h.sim.select_sub(Some(0));
        h.sim.open();
        h.sim.send(Command::Seek(10.0, SeekPrecision::Exact, 1));
        h.sim.step(h.now);
        // 50 packets a second: the 10 s before the target, and little more than a second after it.
        let reads = h.sim.demux().reads;
        assert!((500..700).contains(&reads), "the seek read {reads} packets");
    }
}
