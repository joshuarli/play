use crate::clock::{judge_frame, ClockMode, FrameVerdict, MasterClock};
use crate::state::{Event, Machine, PlayResume, SeekResume, State};
use crate::sub::EngineSub;
use player_audio::sink::AUDIO_HIGH_WATER;
use player_media::StreamInfo;
use std::sync::Arc;
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamKind {
    Audio,
    Video,
    Subtitle,
}

#[derive(Clone, Debug)]
pub struct Packet {
    pub stream: usize,
    pub kind: StreamKind,
    pub pts: Option<f64>,
    pub pts_ticks: Option<i64>,
    pub duration: Option<f64>,
    /// How many seconds of its sound aren't to be heard, at the start and at the end.
    pub trim: (f64, f64),
    pub payload: Vec<u8>,
    pub part: Option<Arc<StreamInfo>>,
}

#[derive(Clone, Debug)]
pub struct AudioChunk {
    pub pts: f64,
    pub stream: usize,
    pub channels: u16,
    pub rate: u32,
    pub samples: Vec<f32>,
}

#[derive(Clone, Debug)]
pub struct DecodedFrame {
    pub pts: f64,
    pub id: u64,
}

#[derive(Debug)]
pub enum DemuxEvent {
    Packet(Packet),
    /// Something can't be read. The next event comes from after it.
    Damaged(String),
    Eof,
    Error(String),
}

pub trait Demuxer {
    fn has_audio(&self) -> bool;
    fn has_video(&self) -> bool;
    fn read(&mut self) -> DemuxEvent;
    /// If this fails, reading goes on where it was.
    fn seek(&mut self, seconds: f64) -> Result<(), String>;
    /// What the file says, or 0 if it doesn't.
    fn duration(&self) -> f64 {
        0.0
    }
    fn select_audio(&mut self, stream: usize);
    fn deselect_audio(&mut self) {}
    fn selected_audio(&self) -> usize;
    fn audio_info(&self, _stream: usize) -> Option<player_media::StreamInfo> {
        None
    }
}

/// If one of these fails, the decoder has left out what it can't decode, and takes the packets that follow.
pub trait AudioDecoder {
    fn send(&mut self, packet: Packet) -> Result<(), String>;
    fn drain(&mut self) -> Result<Vec<AudioChunk>, String>;
    fn finish(&mut self) -> Result<Vec<AudioChunk>, String>;
    fn flush(&mut self);
    fn reconfigure(&mut self, _info: &player_media::StreamInfo) -> Result<(), String> {
        Ok(())
    }
}

/// If one of these fails, the decoder has left out what it can't decode, and takes the packets that follow. Frames that
/// it decoded before are still to be drained.
pub trait VideoDecoder {
    fn send(&mut self, packet: Packet) -> Result<(), String>;
    fn drain(&mut self) -> Result<Vec<DecodedFrame>, String>;
    fn finish(&mut self) -> Result<Vec<DecodedFrame>, String>;
    fn flush(&mut self);
    fn release(&mut self, _id: u64) {}
    fn decoded(&self) -> u64 {
        0
    }
    fn evicted(&self) -> u64 {
        0
    }
    fn undrained(&self) -> u64 {
        0
    }
}

pub trait AudioOutput {
    fn push(&mut self, chunk: AudioChunk) -> Result<(), String>;
    fn queued_seconds(&self) -> f64;
    fn device_position(&self) -> f64;
    fn set_paused(&mut self, paused: bool);
    fn set_speed(&mut self, speed: f64) -> Result<(), String>;
    fn pump(&mut self) -> Result<bool, String> { Ok(false) }
    fn flush(&mut self);
    fn finish(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn drained(&self) -> bool;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresentOutcome {
    Delivered,
    Missing,
    Discarded,
}

pub trait VideoOutput {
    fn present(&mut self, pts: f64, id: u64) -> Result<PresentOutcome, String>;
}

#[derive(Clone, Debug)]
pub enum Command {
    Pause(bool),
    Seek(f64, SeekPrecision, u64),
    /// From where playback is once the commands before this one are done.
    SeekBy(f64, SeekPrecision, u64),
    /// So many pictures on, or back if it is negative.
    Step(i64, u64),
    SetSpeed(f64),
    SwitchAudio(usize),
    DisableAudio,
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeekPrecision {
    Exact,
    Keyframe,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub decoded: u64,
    pub delivered: u64,
    pub dropped_late: u64,
    pub evicted: u64,
    pub missing: u64,
    pub discarded: u64,
    pub flushed: u64,
    pub frames_pending: u64,
    pub audio_chunks: u64,
    pub seeks_completed: u64,
    /// Seeks that left playback where it was.
    pub seeks_failed: u64,
    /// The last of them.
    pub seek_failed_generation: u64,
    pub seek_generation: u64,
    pub seek_completed_generation: u64,
    pub commands_ignored: u64,
    pub failures: u64,
    /// How often something could not be read or decoded.
    pub damaged: u64,
    pub steps: u64,
    pub last_presented_pts_ns: Option<i64>,
}

/// How often reading or decoding may fail before anything is decoded. After that the file is given up.
pub(crate) const FRUITLESS_FAILURES: u64 = 2000;
const PUMP_PACKETS_PER_STEP: usize = 8;
const SEEK_PUMP_LIMIT: usize = 16384;
const SEEK_TIME_ROUNDING: f64 = 0.001;
/// The length of a step if that of a picture isn't known.
const STEP_WITHOUT_PICTURE: f64 = 1.0 / 24.0;
const SEEK_AUDIO_PRIMING: f64 = 0.2;
const SEEK_PREROLL_CHUNKS: u64 = 8;
/// How many seconds without sound are left after a seek. A block of sound can hold as many, and another seek takes time.
const SOUND_LEFT_OUT: f64 = 0.25;
const SOUND_MARGIN: f64 = 0.5;
/// How far the sound after a seek is looked for, which costs time if there is none.
const SOUND_SEARCH_PACKETS: usize = 1024;
const SOUND_SEARCH_SECONDS: f64 = 5.0;
const SUBTITLE_PRIME_WINDOW: f64 = 30.0;
const SUBTITLE_PRIME_PACKETS: usize = 8192;
/// Frames are stored out of order, so subtitles before the target can follow a frame slightly after it.
const SUBTITLE_PRIME_MARGIN: f64 = 1.0;
/// How far before the end to go for a time beyond it, in seconds.
const END_MARGIN: f64 = 1.0;
/// The first picture is at most this much later than the first video packet, in seconds, if none before it was lost.
const LOST_START: f64 = 0.5;
const AUDIO_LOW_WATER: f64 = AUDIO_HIGH_WATER * 0.5;
const PREROLL_AUDIO_LIMIT: f64 = 3.0;
/// The last picture stays for its stated length, but at most this many times as long as the longest one before it, or
/// this many seconds if that is more.
const LAST_PICTURE_RATIO: f64 = 4.0;
const LAST_PICTURE_LIMIT: f64 = 10.0;
const AUDIO_BACKLOG_LIMIT: f64 = 1.0;
/// Video frames decoded ahead while looking for more audio. The video decoder keeps 64 frames and pushes out the oldest
/// beyond that, and up to 16 more can come out of it at the end.
const AUDIO_SEARCH_FRAMES: usize = 48;
/// Seconds of video decoded ahead of the sound.
const VIDEO_LEAD: f64 = 0.15;
const VIDEO_SEARCH_PACKETS_PER_STEP: usize = 64;
/// Sound kept while looking for more video. This is an hour at 128 kbit/s.
const VIDEO_SEARCH_BYTES: usize = 64 * 1024 * 1024;

pub struct Scheduler<D, A, V, AO, VO> {
    machine: Machine,
    clock: MasterClock,
    demux: D,
    /// The sound that was read while looking for video, and then the end if it came, or what was read while looking for
    /// sound. It is handled before anything new is read.
    read_ahead: std::collections::VecDeque<DemuxEvent>,
    read_ahead_bytes: usize,
    pictures_ahead: usize,
    audio: A,
    video: V,
    audio_out: AO,
    video_out: VO,
    commands: Vec<Command>,
    pending_frames: std::collections::VecDeque<DecodedFrame>,
    audio_backlog: std::collections::VecDeque<AudioChunk>,
    startup_audio: std::collections::VecDeque<AudioChunk>,
    prerolling_video: bool,
    wait_for_window: bool,
    /// The time of the first video packet.
    first_video: Option<f64>,
    audio_cursor: f64,
    output_cursor: f64,
    video_cursor: f64,
    /// The time and stated length of the last picture that was read since the last seek.
    last_picture: Option<(f64, f64)>,
    /// The longest time from one picture to the next.
    longest_picture: f64,
    /// The first and the last picture that were decoded in a row, and how many they are.
    decoded_run: Option<(f64, f64, u64)>,
    eof_seen: bool,
    /// The video decoder was told that no packets follow. A flush takes that back.
    video_finished: bool,
    stats: Stats,
    failure: Option<String>,
    /// The first thing that could not be read or decoded.
    damage: Option<String>,
    has_decoded: bool,
    subs: Vec<EngineSub>,
    selected_sub: Option<usize>,
    subs_visible: bool,
    audio_disabled: bool,
    /// No more audio was found, and the output is playing the rest of what it has.
    leaving_audio: bool,
    sub_cursor: f64,
    /// The last seek did not collect the cues before its target, because no embedded track was selected.
    cues_skipped: bool,
    /// A selected track needs those cues.
    cues_due: bool,
    /// The generation of a seek that has not shown its first frame yet.
    in_flight_seek: Option<u64>,
}

impl<D, A, V, AO, VO> Scheduler<D, A, V, AO, VO>
where
    D: Demuxer,
    A: AudioDecoder,
    V: VideoDecoder,
    AO: AudioOutput,
    VO: VideoOutput,
{
    pub fn new(demux: D, audio: A, video: V, audio_out: AO, video_out: VO) -> Self {
        let mode = if demux.has_audio() {
            ClockMode::AudioDriven
        } else {
            ClockMode::SystemDriven
        };
        Scheduler {
            machine: Machine::new(),
            clock: MasterClock::new(mode),
            demux,
            read_ahead: std::collections::VecDeque::new(),
            read_ahead_bytes: 0,
            pictures_ahead: 0,
            audio,
            video,
            audio_out,
            video_out,
            commands: Vec::new(),
            pending_frames: std::collections::VecDeque::new(),
            audio_backlog: std::collections::VecDeque::new(),
            startup_audio: std::collections::VecDeque::new(),
            prerolling_video: false,
            wait_for_window: false,
            first_video: None,
            audio_cursor: 0.0,
            output_cursor: 0.0,
            video_cursor: 0.0,
            last_picture: None,
            longest_picture: 0.0,
            decoded_run: None,
            eof_seen: false,
            video_finished: false,
            stats: Stats::default(),
            failure: None,
            damage: None,
            has_decoded: false,
            subs: Vec::new(),
            selected_sub: None,
            subs_visible: true,
            audio_disabled: false,
            leaving_audio: false,
            sub_cursor: 0.0,
            cues_skipped: false,
            cues_due: false,
            in_flight_seek: None,
        }
    }

    pub fn send(&mut self, command: Command) {
        // A new speed starts the sound again, so of several in a row only the last one counts.
        if let (Command::SetSpeed(_), Some(last @ Command::SetSpeed(_))) = (&command, self.commands.last_mut()) {
            *last = command;
            return;
        }
        // Each step comes with a pause, which would keep it apart from the step before.
        if let (Command::Pause(true), [.., Command::Pause(true), Command::Step(..)]) = (&command, &self.commands[..]) {
            return;
        }
        let (Command::Seek(_, _, generation) | Command::SeekBy(_, _, generation) | Command::Step(_, generation)) = command else {
            self.commands.push(command);
            return;
        };
        self.stats.seek_generation = generation;
        // Of seeks or steps in a row, such as those of a key that is held down, only where they end counts.
        let command = match (self.commands.last(), command) {
            (Some(&Command::Seek(target, ..)), Command::SeekBy(offset, precision, _)) => {
                Command::Seek((target + offset).max(0.0), precision, generation)
            }
            (Some(&Command::SeekBy(before, ..)), Command::SeekBy(offset, precision, _)) => {
                Command::SeekBy(before + offset, precision, generation)
            }
            (Some(&Command::Step(before, _)), Command::Step(count, _)) => Command::Step(before + count, generation),
            (Some(Command::Seek(..) | Command::SeekBy(..) | Command::Step(..)), command @ Command::Seek(..)) => command,
            (_, command) => {
                self.commands.push(command);
                return;
            }
        };
        self.commands.pop();
        self.commands.push(command);
    }

    pub fn enable_video_preroll(&mut self) {
        self.prerolling_video = self.demux.has_video();
    }

    pub(crate) fn wait_for_window(&mut self) {
        self.wait_for_window = self.demux.has_video() && !self.demux.has_audio();
    }

    pub(crate) fn waiting_for_window(&self) -> bool {
        self.wait_for_window && self.stats.delivered != 0
    }

    pub(crate) fn start_window_clock(&mut self, now: f64) {
        if self.waiting_for_window() && !matches!(self.state(), State::Paused { .. }) {
            self.clock.set_paused(false, now);
        }
        self.wait_for_window = false;
    }

    pub fn state(&self) -> State {
        *self.machine.state()
    }

    pub fn stats(&self) -> Stats {
        Stats {
            decoded: self.video.decoded(),
            evicted: self.video.evicted(),
            frames_pending: self.pending_frames.len() as u64 + self.video.undrained(),
            ..self.stats
        }
    }

    fn present_frame(&mut self, frame: DecodedFrame, now: f64) -> Result<(), String> {
        let pts = frame.pts;
        match self.video_out.present(frame.pts, frame.id)? {
            PresentOutcome::Delivered => {
                self.stats.delivered += 1;
                if self.waiting_for_window() {
                    self.clock.seek_rebase(pts, now);
                    self.clock.set_paused(true, now);
                }
            }
            PresentOutcome::Missing => self.stats.missing += 1,
            PresentOutcome::Discarded => self.stats.discarded += 1,
        }
        self.stats.last_presented_pts_ns = Some((pts * 1e9).round() as i64);
        self.complete_seek();
        Ok(())
    }

    fn complete_seek(&mut self) {
        if let Some(generation) = self.in_flight_seek.take() {
            self.stats.seek_completed_generation = generation;
        }
    }

    fn note_audio_resumed(&mut self) {
        if self.in_flight_seek.is_some()
            && !self.demux.has_video()
            && self.audio_out.queued_seconds() > 0.0
        {
            self.complete_seek();
        }
    }

    /// Damage can make a decoder give out pictures in the wrong order.
    fn is_older_than_shown(&self, frame: &DecodedFrame) -> bool {
        self.damage.is_some() && self.stats.last_presented_pts_ns.is_some_and(|shown| frame.pts * 1e9 < shown as f64)
    }

    fn drop_late(&mut self, frame: DecodedFrame) {
        self.video.release(frame.id);
        self.stats.dropped_late += 1;
    }

    fn flush_video(&mut self) {
        let outstanding = self.pending_frames.len() as u64 + self.video.undrained();
        self.stats.flushed += outstanding;
        self.video.flush();
        self.decoded_run = None;
        self.video_finished = false;
        self.pending_frames.clear();
    }

    fn read_demux(&mut self) -> DemuxEvent {
        let event = self.demux.read();
        if let DemuxEvent::Packet(Packet { kind: StreamKind::Video, pts: Some(pts), duration, .. }) = &event
            && self.last_picture.is_none_or(|(last, _)| last < *pts)
        {
            let shown = self.last_picture.map_or(0.0, |(last, _)| pts - last);
            self.longest_picture = self.longest_picture.max(shown);
            self.last_picture = Some((*pts, duration.unwrap_or(0.0)));
        }
        event
    }

    /// Where the last picture ends, of those that were read. A length far beyond that of the others is damage.
    fn video_end(&self) -> f64 {
        let limit = if self.longest_picture > 0.0 {
            (self.longest_picture * LAST_PICTURE_RATIO).max(LAST_PICTURE_LIMIT)
        } else {
            f64::INFINITY
        };
        self.last_picture.map_or(0.0, |(pts, duration)| pts + duration.min(limit))
    }

    fn read(&mut self) -> DemuxEvent {
        let Some(event) = self.read_ahead.pop_front() else {
            return self.read_demux();
        };
        if let DemuxEvent::Packet(packet) = &event {
            self.read_ahead_bytes -= packet.payload.len();
            self.pictures_ahead -= usize::from(packet.kind == StreamKind::Video);
        }
        event
    }

    /// Whether the picture would soon stop while the sound has enough to play.
    fn video_search_wanted(&self, now: f64) -> bool {
        let due_by = self.clock.position(now) + VIDEO_LEAD * self.clock.speed().max(1.0);
        self.demux.has_video()
            && self.has_active_audio()
            && !self.prerolling_video
            && !self.video_finished
            && self.read_ahead_bytes < VIDEO_SEARCH_BYTES
            && self.pictures_ahead == 0
            && self.pending_frames.len() < AUDIO_SEARCH_FRAMES
            && self.pending_frames.back().is_none_or(|frame| frame.pts < due_by)
    }

    /// Decodes video ahead of sound that is not needed yet. A decoder can hold back more frames than fit in the time
    /// that the sound is read ahead. At the end of the file it gives them out, because the sound may play on for long.
    fn search_video(&mut self, now: f64) {
        let frames_before = self.pending_frames.len();
        let mut video_packets = 0;
        for _ in 0..VIDEO_SEARCH_PACKETS_PER_STEP {
            let has_new = self.pending_frames.len() > frames_before || video_packets == PUMP_PACKETS_PER_STEP;
            if has_new || !self.video_search_wanted(now) {
                return;
            }
            match self.read_demux() {
                DemuxEvent::Packet(packet) if packet.kind == StreamKind::Audio => {
                    self.keep(DemuxEvent::Packet(packet), false);
                }
                DemuxEvent::Packet(packet) => {
                    video_packets += usize::from(packet.kind == StreamKind::Video);
                    if self.feed(packet, now) {
                        return;
                    }
                }
                DemuxEvent::Damaged(message) => {
                    if self.leave_out(message) {
                        return;
                    }
                }
                end => {
                    self.read_ahead.push_back(end);
                    let frames = self.finish_video();
                    self.pending_frames.extend(frames);
                    if self.pending_frames.is_empty() {
                        self.complete_seek();
                    }
                }
            }
        }
    }

    /// Frames the video decoder still holds when the video ends. Playback can reach the end again after a seek
    /// already did, so only the first call after a flush finishes the decoder.
    fn finish_video(&mut self) -> Vec<DecodedFrame> {
        if !std::mem::replace(&mut self.video_finished, true) {
            match self.video.finish() {
                Ok(frames) => {
                    self.note_decoded(&frames);
                    return frames;
                }
                Err(message) => _ = self.leave_out(message),
            }
        }
        self.drain_video()
    }

    fn note_decoded(&mut self, frames: &[DecodedFrame]) {
        self.has_decoded |= !frames.is_empty();
        for DecodedFrame { pts, .. } in frames {
            let (first, _, count) = self.decoded_run.unwrap_or((*pts, *pts, 0));
            self.decoded_run = Some((first, *pts, count + 1));
        }
    }

    fn drain_video(&mut self) -> Vec<DecodedFrame> {
        match self.video.drain() {
            Ok(frames) => {
                self.note_decoded(&frames);
                frames
            }
            Err(message) => {
                self.leave_out(message);
                Vec::new()
            }
        }
    }

    /// Goes on after something that can't be read or decoded. Returns true if nothing at all could be, so that the
    /// file is given up.
    fn leave_out(&mut self, message: String) -> bool {
        self.stats.damaged += 1;
        self.damage.get_or_insert(message);
        !self.has_decoded && self.stats.damaged >= FRUITLESS_FAILURES && self.fail_fruitless()
    }

    /// Fails at the end if there was something to play, and none of it could be read or decoded.
    fn fail_fruitless(&mut self) -> bool {
        let Some(message) = self.damage.clone().filter(|_| !self.has_decoded) else {
            return false;
        };
        if *self.machine.state() != State::Error {
            self.fail(message);
        }
        true
    }

    /// The first thing that was left out because it can't be read or decoded.
    pub fn damage(&self) -> Option<&str> {
        self.damage.as_deref()
    }

    pub fn speed(&self) -> f64 {
        self.clock.speed()
    }

    pub fn failure(&self) -> Option<&str> {
        self.failure.as_deref()
    }

    pub fn demux(&self) -> &D {
        &self.demux
    }

    pub fn set_subs(&mut self, subs: Vec<EngineSub>) {
        self.subs = subs;
        for sub in &mut self.subs {
            sub.set_visible(self.subs_visible);
        }
        self.selected_sub = None;
        self.sub_cursor = 0.0;
    }

    pub fn subs(&self) -> &[EngineSub] {
        &self.subs
    }

    pub fn selected_sub(&self) -> Option<usize> {
        self.selected_sub
    }

    pub fn select_sub(&mut self, selected: Option<usize>) {
        if selected != self.selected_sub {
            self.selected_sub = selected.filter(|index| *index < self.subs.len());
            self.sub_cursor = 0.0;
            self.cues_due = self.cues_skipped && self.selected_sub_stream().is_some();
        }
    }

    pub fn add_sub(&mut self, sub: EngineSub) -> usize {
        let position = self.subs.len();
        let mut sub = sub;
        sub.set_visible(self.subs_visible);
        self.subs.push(sub);
        self.select_sub(Some(position));
        position
    }

    pub fn set_sub_visible(&mut self, visible: bool) {
        self.subs_visible = visible;
        for sub in &mut self.subs {
            sub.set_visible(visible);
        }
    }

    fn selected_sub_stream(&self) -> Option<usize> {
        self.selected_sub
            .and_then(|index| self.subs.get(index))
            .and_then(|sub| sub.source().stream)
    }

    fn has_embedded_subs(&self) -> bool {
        self.subs.iter().any(|sub| sub.source().stream.is_some())
    }

    /// Collects the cue for its track, selected or not, so that a track shows its cues as soon as it is selected.
    fn feed_sub(&mut self, packet: Packet) {
        let pts = stamp(packet.pts, &mut self.sub_cursor);
        let duration = packet.duration.unwrap_or(0.0).max(0.0);
        if let Some(sub) = self.subs.iter_mut().find(|sub| sub.source().stream == Some(packet.stream)) {
            sub.feed(&packet.payload, pts, duration);
        }
    }

    pub fn clock_position(&self, now: f64) -> f64 {
        self.clock.position(now)
    }

    pub fn subtitle_text(&self, now: f64) -> String {
        let position_ms = (self.clock.position(now) * 1000.0).round() as i64;
        self.selected_sub
            .and_then(|index| self.subs.get(index))
            .map(|sub| sub.text_at(position_ms))
            .unwrap_or_default()
    }

    pub fn audio_output(&self) -> &AO {
        &self.audio_out
    }

    pub fn audio_output_mut(&mut self) -> &mut AO {
        &mut self.audio_out
    }

    pub(crate) fn into_audio_output(self) -> AO {
        self.audio_out
    }

    pub(crate) fn video_decoder(&self) -> &V {
        &self.video
    }

    pub fn video_output(&self) -> &VO {
        &self.video_out
    }

    #[cfg(test)]
    pub fn test_handles(&mut self) -> (&mut D, &mut A, &mut V, &mut VO) {
        (
            &mut self.demux,
            &mut self.audio,
            &mut self.video,
            &mut self.video_out,
        )
    }

    pub fn open(&mut self) {
        let _ = self.machine.apply(Event::Open);
        let _ = self.machine.apply(Event::Opened);
        let _ = self.machine.apply(Event::Buffered);
    }

    pub fn step(&mut self, now: f64) {
        self.stats.steps += 1;
        self.observe(now);
        self.run_commands(now);
        if self.waiting_for_window() {
            return;
        }
        if std::mem::take(&mut self.cues_due)
            && matches!(self.machine.state(), State::Playing | State::Paused { .. } | State::Draining)
        {
            // If that fails, playback goes on without the cues.
            self.restart(self.clock.position(now), now);
        }
        self.observe(now);
        match *self.machine.state() {
            State::Playing => {
                self.pump_playing(now);
                if *self.machine.state() == State::Playing {
                    self.search_video(now);
                }
            }
            State::Draining => self.pump_draining(now),
            _ => self.observe(now),
        }
    }

    fn fail(&mut self, message: String) {
        self.stats.failures += 1;
        self.failure = Some(message.clone());
        self.machine.set_error(message);
        let _ = self.machine.apply(Event::Fail);
    }

    fn run_commands(&mut self, now: f64) {
        let commands = std::mem::take(&mut self.commands);
        for command in commands {
            let command = match command {
                Command::SeekBy(offset, precision, generation) => {
                    Command::Seek((self.clock.position(now) + offset).max(0.0), precision, generation)
                }
                Command::Step(count, generation) => {
                    let target = self.step_target(count, now);
                    if matches!(self.machine.state(), State::Error) { return; }
                    Command::Seek(target, SeekPrecision::Exact, generation)
                }
                command => command,
            };
            match command {
                Command::Pause(pause) => {
                    let event = if pause { Event::Pause } else { Event::Resume };
                    if self.machine.apply(event).is_ok() {
                        self.clock.set_paused(pause || self.waiting_for_window(), now);
                        self.audio_out.set_paused(pause);
                        if pause && self.in_flight_seek.is_some() {
                            if let Err(message) = self.present_paused(now) {
                                self.fail(message);
                                return;
                            }
                            self.complete_seek();
                        }
                    } else {
                        self.stats.commands_ignored += 1;
                    }
                }
                Command::Seek(target, precision, generation) => {
                    self.start_window_clock(now);
                    if !self.command_seek(target, precision, generation, now) {
                        self.stats.seeks_failed += 1;
                        self.stats.seek_failed_generation = generation;
                        // An earlier seek may still wait for its first frame, which then ends both.
                        let is_waiting = self.in_flight_seek.replace(generation).is_some();
                        if !is_waiting {
                            self.complete_seek();
                        }
                    }
                }
                Command::SeekBy(..) | Command::Step(..) => unreachable!("these have become seeks"),
                Command::SetSpeed(speed) => {
                    if matches!(
                        *self.machine.state(),
                        State::Playing | State::Paused { .. } | State::Draining | State::Ended
                    ) && speed.is_finite() && (0.01..=100.0).contains(&speed) {
                        if speed != self.clock.speed() {
                            self.observe(now);
                            let position = self.clock.position(now);
                            if self.has_active_audio() && *self.machine.state() != State::Ended {
                                self.restart_audio(position, now);
                                if matches!(self.machine.state(), State::Error) { return; }
                            }
                            if let Err(message) = self.audio_out.set_speed(speed) {
                                self.fail(message);
                                return;
                            }
                            self.clock.set_speed(speed, now);
                        }
                    } else {
                        self.stats.commands_ignored += 1;
                    }
                }
                Command::SwitchAudio(stream) => {
                    if matches!(
                        *self.machine.state(),
                        State::Playing | State::Paused { .. } | State::Draining
                    ) {
                        let info = self.demux.audio_info(stream);
                        match info {
                            Some(info) if self.audio.reconfigure(&info).is_ok() => {
                                self.demux.select_audio(stream);
                                if self.audio_disabled {
                                    self.audio_disabled = false;
                                    self.clock.use_audio_time(now);
                                }
                                self.observe(now);
                                let position = self.clock.position(now);
                                self.restart_audio(position, now);
                                if matches!(self.machine.state(), State::Error) { return; }
                            }
                            _ => self.stats.commands_ignored += 1,
                        }
                    } else {
                        self.stats.commands_ignored += 1;
                    }
                }
                Command::DisableAudio => {
                    if matches!(
                        *self.machine.state(),
                        State::Playing | State::Paused { .. } | State::Draining
                    ) {
                        self.audio_disabled = true;
                        self.leaving_audio = false;
                        self.demux.deselect_audio();
                        self.audio.flush();
                        self.audio_out.flush();
                        self.audio_backlog.clear();
                        self.startup_audio.clear();
                        self.clock.use_system_time(now);
                    } else {
                        self.stats.commands_ignored += 1;
                    }
                }
                Command::Close => {
                    self.flush_video();
                    let _ = self.machine.apply(Event::Close);
                    let _ = self.machine.apply(Event::Closed);
                }
            }
        }
    }

    /// The time of the picture that is `count` after the one that shows, or before it if that is negative.
    fn step_target(&mut self, count: i64, now: f64) -> f64 {
        let position = self.clock.position(now);
        if count > 0 {
            return self.later_picture(position, count, now).unwrap_or_else(|| position + self.picture_length());
        }
        if count == 0 {
            return position;
        }
        let shown = self.stats.last_presented_pts_ns.filter(|_| self.demux.has_video()).map(|shown| shown as f64 / 1e9);
        let Some(shown) = shown else {
            return (position + count as f64 * self.picture_length()).max(0.0);
        };
        // The latest picture before the target shows. For more than one step that is about in the middle of it.
        let back = if count == -1 { 2.0 * SEEK_TIME_ROUNDING } else { (-count as f64 - 0.5) * self.picture_length() };
        (shown.min(position) - back).max(0.0)
    }

    fn picture_length(&self) -> f64 {
        let average = self.decoded_run.filter(|(first, last, _)| last > first).map(|(first, last, count)| (last - first) / (count - 1) as f64);
        average.or(self.last_picture.map(|(_, length)| length).filter(|length| *length > 0.0)).unwrap_or(STEP_WITHOUT_PICTURE)
    }

    /// The time of the picture that is `count` after `position`, or of the last one if there are fewer. Reads on until
    /// it is decoded, and drops those before it.
    fn later_picture(&mut self, mut position: f64, mut count: i64, now: f64) -> Option<f64> {
        let mut found = None;
        for _ in 0..SEEK_PUMP_LIMIT {
            while let Some(index) = self.pending_frames.iter().position(|frame| frame.pts > position + SEEK_TIME_ROUNDING) {
                for frame in self.pending_frames.drain(..index) {
                    self.video.release(frame.id);
                    self.stats.flushed += 1;
                }
                position = self.pending_frames[0].pts;
                found = Some(position);
                count -= 1;
                if count == 0 {
                    return found;
                }
            }
            if !self.demux.has_video() || self.video_finished {
                break;
            }
            match self.read() {
                DemuxEvent::Packet(packet) => {
                    if self.feed(packet, now) {
                        break;
                    }
                }
                DemuxEvent::Damaged(message) => {
                    if self.leave_out(message) {
                        break;
                    }
                }
                DemuxEvent::Eof => {
                    self.eof_seen = true;
                    let frames = self.finish_video();
                    self.pending_frames.extend(frames);
                }
                DemuxEvent::Error(message) => {
                    self.fail(message);
                    break;
                }
            }
        }
        found
    }

    /// Starts the sound again at `position`, after a change to how it is played.
    fn restart_audio(&mut self, position: f64, now: f64) {
        if self.restart(position, now) {
            return;
        }
        // The packets of the sound that was dropped can't be read again, so there is a short silence.
        self.audio.flush();
        self.audio_out.flush();
        self.leaving_audio = false;
        self.audio_backlog.clear();
        self.startup_audio.clear();
        self.observe(now);
        self.output_cursor = position;
        self.clock.seek_rebase(position, now);
    }

    /// Reads and decodes again from `position`, where playback is. Returns false if the demuxer can't.
    fn restart(&mut self, position: f64, now: f64) -> bool {
        let pending = self.in_flight_seek;
        let stats = (self.stats.seeks_completed, self.stats.seek_completed_generation);
        let restarted = self.command_seek(position, SeekPrecision::Exact, self.stats.seek_generation, now);
        self.stats.seeks_completed = stats.0;
        self.stats.seek_completed_generation = stats.1;
        self.in_flight_seek = pending;
        restarted
    }

    /// Returns false if the demuxer can't seek and has reached `target`. Playback then goes on as if nothing was asked.
    fn command_seek(&mut self, target: f64, precision: SeekPrecision, generation: u64, now: f64) -> bool {
        if !self.machine.accepts(Event::Seek) {
            // This seek never completes, and nobody may wait for it. An open file refuses one only after a failure.
            self.stats.commands_ignored += 1;
            return true;
        }
        let sought = self.seek_demux(target).is_ok();
        if sought {
            self.last_picture = None;
            self.look_for_sound(target, precision);
        }
        // Everything after a later target is still to be read, so it is only slower to reach.
        if !sought && target <= self.audio_cursor.max(self.video_cursor) {
            return false;
        }
        self.start_at(target, sought, precision, generation, now);
        true
    }

    /// Goes on at `target`, or at the first keyframe that comes. If the demuxer has not `sought`, its next packets
    /// follow what was decoded.
    fn start_at(&mut self, target: f64, sought: bool, precision: SeekPrecision, generation: u64, now: f64) {
        let paused_drain = matches!(self.machine.state(), State::Paused { resume: PlayResume::Draining });
        if paused_drain { let _ = self.machine.apply(Event::Resume); }
        let _ = self.machine.apply(Event::Seek);
        if paused_drain { let _ = self.machine.apply(Event::Pause); }
        self.in_flight_seek = None;
        let resume = match *self.machine.state() {
            State::Seeking { resume } => resume,
            _ => SeekResume::Playing,
        };
        self.audio.flush();
        if sought {
            self.flush_video();
        }
        self.cues_skipped = self.has_embedded_subs() && self.selected_sub_stream().is_none();
        self.audio_out.flush();
        self.leaving_audio = false;
        self.observe(now);
        if self.has_active_audio() && !self.clock.is_audio_driven() {
            self.clock.use_audio_time(now);
        }
        self.audio_backlog.clear();
        self.startup_audio.clear();
        self.prerolling_video = false;
        self.output_cursor = target;
        if sought {
            self.audio_cursor = target;
            self.video_cursor = target;
        }
        self.eof_seen = false;
        self.clock.seek_rebase(target, now);

        let mut target = target;
        let mut keyframe_pending = sought && precision == SeekPrecision::Keyframe && self.demux.has_video();
        let mut have_audio = !self.demux.has_audio();
        // Of the frames that are left, the newest may be the one to show.
        let left = self.pending_frames.drain(..).collect();
        let mut have_video = self.queue_from(target, left) || !self.demux.has_video() || self.video_finished;
        let preroll_start = Instant::now();
        let mut sound_end = if sought { 0.0 } else { self.audio_cursor };
        for _ in 0..SEEK_PUMP_LIMIT {
            if have_audio && have_video {
                break;
            }
            if have_video
                && (self.audio_backlog.len() >= SEEK_PREROLL_CHUNKS as usize
                    || self.pending_frames.len() >= AUDIO_SEARCH_FRAMES)
            {
                break;
            }
            match self.read() {
                DemuxEvent::Packet(packet) => {
                    if keyframe_pending && packet.kind == StreamKind::Video {
                        keyframe_pending = false;
                        if let Some(pts) = packet.pts {
                            target = pts.max(0.0);
                            self.audio_cursor = target;
                            self.output_cursor = target;
                            self.video_cursor = target;
                        }
                    }
                    if let Some(pts) = packet.pts
                        && packet.kind == StreamKind::Audio
                        && packet.stream == self.demux.selected_audio()
                    {
                        sound_end = sound_end.max(pts + packet.duration.unwrap_or(0.0));
                    }
                    if self.route(packet, target, &mut have_audio, &mut have_video) {
                        return;
                    }
                    if have_audio && have_video {
                        break;
                    }
                }
                DemuxEvent::Damaged(message) => {
                    if self.leave_out(message) {
                        return;
                    }
                }
                DemuxEvent::Eof => {
                    self.eof_seen = true;
                    match self.audio.finish() {
                        Ok(chunks) => _ = self.queue_sound_from(target, chunks),
                        Err(message) => {
                            self.fail(message);
                            return;
                        }
                    }
                    let frames = self.finish_video();
                    self.queue_from(target, frames);
                    if self.fail_fruitless() {
                        return;
                    }
                    break;
                }
                DemuxEvent::Error(message) => {
                    self.fail(message);
                    return;
                }
            }
        }
        if self.eof_seen && self.audio_backlog.is_empty() {
            // Beyond the end is the end, or else it would take as long to come back.
            let end = self.demux.duration().max(sound_end).max(self.video_end());
            if end > 0.0 && target > end {
                target = end;
                self.output_cursor = target;
                self.audio_cursor = target;
                self.video_cursor = target;
            }
        }
        self.stats.seeks_completed += 1;
        self.in_flight_seek = Some(generation);
        self.clock
            .seek_rebase(target, now + preroll_start.elapsed().as_secs_f64());
        let _ = self.machine.apply(Event::SeekDone);
        if matches!(self.machine.state(), State::Paused { .. }) {
            // Without a seek, the right picture can be on screen already. Then only later ones are left.
            let is_shown = !sought && self.pending_frames.iter().all(|frame| frame.pts > target + SEEK_TIME_ROUNDING);
            if !is_shown && let Err(message) = self.present_paused(now) {
                self.fail(message);
                return;
            }
            self.complete_seek();
        }
        if self.video_finished && self.pending_frames.is_empty() {
            self.complete_seek();
        }
        if self.eof_seen && resume == SeekResume::Playing {
            let _ = self.machine.apply(Event::Eof);
        }
    }

    fn present_paused(&mut self, now: f64) -> Result<(), String> {
        let position = self.clock.position(now);
        let chosen = self
            .pending_frames
            .iter()
            .position(|frame| frame.pts > position + SEEK_TIME_ROUNDING)
            .map(|index| index.saturating_sub(1))
            .unwrap_or_else(|| self.pending_frames.len().saturating_sub(1));
        let stale: Vec<DecodedFrame> = self.pending_frames.drain(..chosen).collect();
        for frame in stale {
            self.drop_late(frame);
        }
        match self.pending_frames.pop_front() {
            Some(frame) => self.present_frame(frame, now),
            None => Ok(()),
        }
    }

    fn startup_audio_seconds(&self) -> f64 {
        self.startup_audio
            .iter()
            .map(chunk_duration)
            .sum()
    }

    fn begin_playback(&mut self, now: f64) -> Result<(), String> {
        self.prerolling_video = false;
        self.audio_backlog.extend(std::mem::take(&mut self.startup_audio));
        // Sound from before the first picture is left out, unless the picture is late because of damage.
        let picture = self.pending_frames.front().map(|frame| frame.pts);
        if picture.zip(self.first_video).is_some_and(|(picture, sent)| picture > sent + LOST_START) {
            self.stats.damaged += 1;
            self.damage.get_or_insert_with(|| "invalid data: the first pictures can't be decoded".to_owned());
        }
        let sound = self.audio_backlog.front().map(|chunk| chunk.pts).filter(|_| self.damage.is_some());
        if let Some(sound) = sound.filter(|sound| picture.is_some_and(|picture| *sound < picture)) {
            self.clock.seek_rebase(sound, now);
            self.output_cursor = sound;
        } else if let Some(frame) = self.pending_frames.pop_front() {
            let pts = frame.pts;
            self.present_frame(frame, now)?;
            self.clock.seek_rebase(pts, now);
            self.output_cursor = pts;
        }
        if self.feed_output() {
            return Ok(());
        }
        Ok(())
    }

    /// Moves the demuxer to `target`, and collects the cues before it if an embedded track is selected. If this
    /// fails, reading goes on where it was.
    fn seek_demux(&mut self, target: f64) -> Result<(), String> {
        if self.selected_sub_stream().is_none() {
            return self.seek_and_drop_read(target);
        }
        let start = (target - SUBTITLE_PRIME_WINDOW).max(0.0);
        self.seek_and_drop_read(start)?;
        self.sub_cursor = start;
        for _ in 0..SUBTITLE_PRIME_PACKETS {
            match self.read() {
                DemuxEvent::Packet(packet) if packet.kind == StreamKind::Subtitle => {
                    if packet.pts.is_some_and(|pts| pts > target) {
                        break;
                    }
                    self.feed_sub(packet);
                }
                DemuxEvent::Packet(packet) => {
                    if packet.pts.is_some_and(|pts| pts > target + SUBTITLE_PRIME_MARGIN) {
                        break;
                    }
                }
                DemuxEvent::Damaged(_) => {}
                DemuxEvent::Eof | DemuxEvent::Error(_) => break,
            }
        }
        // From the start again if need be, because the reading above may have gone past the target. If that fails
        // too, what comes next is still close to it.
        let _ = self.demux.seek(target).or_else(|_| self.demux.seek(start));
        Ok(())
    }

    /// Some files have the sound for a picture far before it, because the encoder held back the picture. A seek goes to
    /// a keyframe, so that sound would be missing. If it is, reading starts earlier, and of the picture what comes
    /// before the keyframe is dropped.
    fn look_for_sound(&mut self, target: f64, precision: SeekPrecision) {
        if !self.demux.has_video() || !self.has_active_audio() {
            return;
        }
        let Some((keyframe, sound)) = self.read_to_sound(target) else { return };
        let start = if precision == SeekPrecision::Keyframe { keyframe } else { target };
        let missing = sound - start;
        if missing <= SOUND_LEFT_OUT || self.demux.seek((start - missing - SOUND_MARGIN).max(0.0)).is_err() {
            return;
        }
        self.clear_read_ahead();
        self.last_picture = None;
        for _ in 0..SEEK_PUMP_LIMIT {
            match self.read_demux() {
                DemuxEvent::Packet(packet) if packet.kind == StreamKind::Video => {
                    if packet.pts.is_some_and(|pts| pts >= keyframe) {
                        // First, because it says where playback starts.
                        self.keep(DemuxEvent::Packet(packet), true);
                        return;
                    }
                }
                event @ DemuxEvent::Packet(_) => self.keep(event, false),
                DemuxEvent::Damaged(_) => {}
                DemuxEvent::Eof | DemuxEvent::Error(_) => break,
            }
        }
        // The keyframe isn't there any more, so this is damaged.
        self.clear_read_ahead();
        let _ = self.demux.seek(target);
    }

    /// Reads on until there is a picture and sound, and keeps it all for playback. Gives their times.
    fn read_to_sound(&mut self, target: f64) -> Option<(f64, f64)> {
        let (mut picture, mut sound) = (None, None);
        let mut has_picture = false;
        for _ in 0..SOUND_SEARCH_PACKETS {
            let event = self.read_demux();
            let mut is_over = !matches!(event, DemuxEvent::Packet(_));
            if let DemuxEvent::Packet(packet) = &event {
                match packet.kind {
                    StreamKind::Video => {
                        picture = picture.or(packet.pts.filter(|_| !has_picture));
                        has_picture = true;
                        is_over = packet.pts.is_some_and(|pts| pts > target + SOUND_SEARCH_SECONDS);
                    }
                    StreamKind::Audio if packet.stream == self.demux.selected_audio() => sound = sound.or(packet.pts),
                    _ => {}
                }
            }
            self.keep(event, false);
            if is_over || self.read_ahead_bytes > VIDEO_SEARCH_BYTES {
                break;
            }
            if let Some(sound) = sound.filter(|_| has_picture) {
                return picture.map(|picture| (picture, sound));
            }
        }
        None
    }

    /// Keeps what was read for later.
    fn keep(&mut self, event: DemuxEvent, is_first: bool) {
        if let DemuxEvent::Packet(packet) = &event {
            self.read_ahead_bytes += packet.payload.len();
            self.pictures_ahead += usize::from(packet.kind == StreamKind::Video);
        }
        if is_first {
            self.read_ahead.push_front(event);
        } else {
            self.read_ahead.push_back(event);
        }
    }

    fn clear_read_ahead(&mut self) {
        self.read_ahead.clear();
        self.read_ahead_bytes = 0;
        self.pictures_ahead = 0;
    }

    fn seek_and_drop_read(&mut self, seconds: f64) -> Result<(), String> {
        self.demux.seek(seconds).or_else(|error| {
            // Some readers refuse a time beyond the end. From close to the end, there is little left to read.
            let near_end = self.demux.duration() - END_MARGIN;
            if near_end <= 0.0 || seconds <= near_end {
                return Err(error);
            }
            self.demux.seek(near_end)
        })?;
        self.clear_read_ahead();
        Ok(())
    }

    /// Returns true if playback failed.
    fn route(
        &mut self,
        packet: Packet,
        target: f64,
        have_audio: &mut bool,
        have_video: &mut bool,
    ) -> bool {
        match packet.kind {
            StreamKind::Audio if !self.audio_disabled && packet.stream == self.demux.selected_audio() => {
                let pts = stamp(packet.pts, &mut self.audio_cursor);
                if pts + packet.duration.unwrap_or(0.0) < target - SEEK_AUDIO_PRIMING {
                    return false;
                }
                let mut packet = packet;
                packet.pts = Some(pts);
                if let Err(message) = self.audio.send(packet) && self.leave_out(message) {
                    return true;
                }
                // The packets follow each other, so the decoder joins them, however exact their times are.
                match self.audio.drain() {
                    Ok(chunks) => *have_audio |= self.queue_sound_from(target, chunks),
                    Err(message) => {
                        self.fail(message);
                        return true;
                    }
                }
            }
            StreamKind::Subtitle => self.feed_sub(packet),
            StreamKind::Video => {
                let pts = stamp(packet.pts, &mut self.video_cursor);
                let mut packet = packet;
                packet.pts = Some(pts);
                if let Err(message) = self.video.send(packet) && self.leave_out(message) {
                    return true;
                }
                let frames = self.drain_video();
                *have_video |= self.queue_from(target, frames);
            }
            _ => {}
        }
        *self.machine.state() == State::Error
    }

    /// Queues what is heard after a seek to `target`. Returns whether that is anything.
    fn queue_sound_from(&mut self, target: f64, chunks: Vec<AudioChunk>) -> bool {
        self.has_decoded |= !chunks.is_empty();
        let mut has_any = false;
        for chunk in chunks {
            let end = chunk.pts + chunk_duration(&chunk);
            self.audio_cursor = end;
            if end > target {
                has_any = true;
                self.audio_backlog.push_back(chunk);
            }
        }
        has_any
    }

    /// Queues the frame a seek to `target` lands on and those after it. Returns whether a frame at or after the target
    /// has arrived, because only then is the newest frame at or before it known.
    fn queue_from(&mut self, target: f64, frames: Vec<DecodedFrame>) -> bool {
        let mut reached = false;
        for frame in frames {
            self.video_cursor = self.video_cursor.max(frame.pts);
            reached |= frame.pts >= target - SEEK_TIME_ROUNDING;
            if frame.pts <= target + SEEK_TIME_ROUNDING {
                while let Some(earlier) = self.pending_frames.pop_front() {
                    self.drop_late(earlier);
                }
            }
            self.pending_frames.push_back(frame);
        }
        reached
    }

    fn feed_output(&mut self) -> bool {
        while self.audio_out.queued_seconds() < AUDIO_HIGH_WATER {
            match self.audio_out.pump() {
                Ok(true) => continue,
                Ok(false) => {},
                Err(message) => { self.fail(message); return true; }
            }
            let Some(mut chunk) = self.audio_backlog.pop_front() else {
                break;
            };
            let channels = chunk.channels as usize;
            let rate = chunk.rate as f64;
            if channels == 0 || rate == 0.0 || !chunk.pts.is_finite() || !self.output_cursor.is_finite() || chunk.samples.len() % channels != 0 {
                self.fail("invalid audio chunk format".to_string());
                return true;
            }
            let delta = ((chunk.pts - self.output_cursor) * rate).round() as i64;
            if delta > 0 {
                let frames = (delta as usize).min((rate * 0.04).ceil() as usize).max(1);
                let silence = AudioChunk { pts: self.output_cursor, stream: chunk.stream, channels: chunk.channels, rate: chunk.rate, samples: vec![0.0; frames * channels] };
                self.output_cursor += frames as f64 / rate;
                self.audio_backlog.push_front(chunk);
                if let Err(message) = self.audio_out.push(silence) {
                    self.fail(message);
                    return true;
                }
                continue;
            }
            if delta < 0 {
                let trim = delta.unsigned_abs().min((chunk.samples.len() / channels) as u64) as usize;
                chunk.samples.drain(..trim * channels);
                chunk.pts += trim as f64 / rate;
            }
            if chunk.samples.is_empty() {
                continue;
            }
            let frames = chunk.samples.len() / channels;
            let max_frames = (rate * 0.04 * self.clock.speed()).ceil().max(1.0) as usize;
            let frames = frames.min(max_frames);
            if frames < chunk.samples.len() / channels {
                let rest = chunk.samples.split_off(frames * channels);
                self.audio_backlog.push_front(AudioChunk {
                    pts: chunk.pts + frames as f64 / rate,
                    stream: chunk.stream,
                    channels: chunk.channels,
                    rate: chunk.rate,
                    samples: rest,
                });
            }
            self.output_cursor += frames as f64 / rate;
            if let Err(message) = self.audio_out.push(chunk) {
                self.fail(message);
                return true;
            }
        }
        self.note_audio_resumed();
        false
    }

    fn backlog_seconds(&self) -> f64 {
        self.audio_backlog.iter().map(chunk_duration).sum()
    }

    fn video_wanted(&self, now: f64) -> bool {
        if !self.demux.has_video() {
            return false;
        }
        let position = self.clock.position(now);
        !self.pending_frames.iter().any(|frame| frame.pts > position)
    }

    fn has_active_audio(&self) -> bool {
        !self.audio_disabled
            && self.demux.has_audio()
            && self.demux.selected_audio() != usize::MAX
    }

    fn audio_wanted(&self) -> bool {
        self.has_active_audio()
            && self.audio_backlog.is_empty()
            && self.audio_out.queued_seconds() < AUDIO_HIGH_WATER
            && self.pending_frames.len() < AUDIO_SEARCH_FRAMES
    }

    /// Plays on without sound where the audio track ends before the video or has a long gap.
    fn leave_audio(&mut self, now: f64) -> Result<(), String> {
        self.leaving_audio |= self.has_active_audio()
            && self.clock.is_audio_driven()
            && self.pending_frames.len() >= AUDIO_SEARCH_FRAMES
            && self.audio_backlog.is_empty()
            && self.audio_out.queued_seconds() < AUDIO_HIGH_WATER;
        if self.leaving_audio {
            self.audio_out.finish()?;
            if self.audio_out.drained() {
                self.leaving_audio = false;
                self.clock.use_system_time(now);
            }
        }
        Ok(())
    }

    /// Lets audio drive the clock again. Its output starts at the current position.
    fn return_to_audio(&mut self, now: f64) {
        self.audio_out.flush();
        self.output_cursor = self.clock.position(now);
        self.clock.use_audio_time(now);
    }

    fn packets_wanted(&self, now: f64) -> bool {
        !self.leaving_audio && self.backlog_seconds() < AUDIO_BACKLOG_LIMIT && (self.audio_wanted() || self.video_wanted(now))
    }

    pub fn next_wakeup(&self, now: f64) -> Option<f64> {
        let state = *self.machine.state();
        if !matches!(state, State::Playing | State::Draining) {
            return None;
        }
        let position = self.clock.position(now);
        let speed = self.clock.speed();
        let mut wait = f64::INFINITY;
        if let Some(frame) = self.pending_frames.front() {
            if frame.pts <= position {
                return Some(0.0);
            }
            if speed > 0.0 {
                wait = (frame.pts - position) / speed;
            }
        }
        if self.prerolling_video {
            return Some(0.0);
        }
        if state == State::Draining && self.pending_frames.is_empty() && speed > 0.0 && position < self.video_end() {
            wait = (self.video_end() - position) / speed;
        }
        if state == State::Playing && (self.packets_wanted(now) || self.video_search_wanted(now)) {
            return Some(0.0);
        }
        if self.has_active_audio() && self.clock.is_audio_driven() {
            let queued = self.audio_out.queued_seconds();
            wait = wait.min(if queued > AUDIO_LOW_WATER {
                queued - AUDIO_LOW_WATER
            } else {
                queued
            });
        }
        wait.is_finite().then_some(wait.max(0.0))
    }

    fn pump_playing(&mut self, now: f64) {
        if self.feed_output() {
            return;
        }
        if !self.prerolling_video && let Err(message) = self.leave_audio(now) {
            self.fail(message);
            return;
        }
        if !self.prerolling_video && !self.packets_wanted(now) {
            self.present_due(now);
            self.observe(now);
            return;
        }
        for _ in 0..PUMP_PACKETS_PER_STEP {
            let audio_before = self.stats.audio_chunks;
            let video_before = self.pending_frames.len();
            match self.read() {
                DemuxEvent::Packet(packet) => {
                    if self.feed(packet, now) {
                        return;
                    }
                }
                DemuxEvent::Damaged(message) => {
                    if self.leave_out(message) {
                        return;
                    }
                }
                DemuxEvent::Eof => {
                    self.eof_seen = true;
                    if self.prerolling_video {
                        self.prerolling_video = false;
                        self.audio_backlog.extend(std::mem::take(&mut self.startup_audio));
                    }
                    match self.audio.finish() {
                        Ok(chunks) => {
                            self.has_decoded |= !chunks.is_empty();
                            for chunk in chunks {
                                self.audio_backlog.push_back(chunk);
                                self.stats.audio_chunks += 1;
                            }
                        }
                        Err(message) => {
                            self.fail(message);
                            return;
                        }
                    }
                    let frames = self.finish_video();
                    self.pending_frames.extend(frames);
                    if self.fail_fruitless() {
                        return;
                    }
                    let _ = self.machine.apply(Event::Eof);
                    self.pump_draining(now);
                    return;
                }
                DemuxEvent::Error(message) => {
                    self.fail(message);
                    return;
                }
            }
            if self.pending_frames.len() != video_before
                || (!self.demux.has_video() && self.stats.audio_chunks != audio_before)
            {
                break;
            }
        }
        if self.feed_output() {
            return;
        }
        if self.prerolling_video {
            if (!self.pending_frames.is_empty()
                || self.startup_audio_seconds() >= PREROLL_AUDIO_LIMIT)
                && let Err(message) = self.begin_playback(now)
            {
                self.fail(message);
                return;
            }
            self.observe(now);
            return;
        }
        self.present_due(now);
        self.observe(now);
    }

    fn feed(&mut self, packet: Packet, now: f64) -> bool {
        match packet.kind {
            StreamKind::Audio if !self.audio_disabled && packet.stream == self.demux.selected_audio() => {
                let pts = stamp(packet.pts, &mut self.audio_cursor);
                let mut packet = packet;
                packet.pts = Some(pts);
                if let Err(message) = self.audio.send(packet) && self.leave_out(message) {
                    return true;
                }
                match self.audio.drain() {
                    Ok(chunks) => {
                        self.has_decoded |= !chunks.is_empty();
                        if !chunks.is_empty() && !self.clock.is_audio_driven() {
                            self.return_to_audio(now);
                        }
                        for chunk in chunks {
                            self.audio_cursor = chunk.pts + chunk_duration(&chunk);
                            if self.prerolling_video {
                                self.startup_audio.push_back(chunk);
                            } else {
                                self.audio_backlog.push_back(chunk);
                            }
                            self.stats.audio_chunks += 1;
                        }
                    }
                    Err(message) => {
                        self.fail(message);
                        return true;
                    }
                }
            }
            StreamKind::Video => {
                let pts = stamp(packet.pts, &mut self.video_cursor);
                let mut packet = packet;
                packet.pts = Some(pts);
                self.first_video.get_or_insert(pts);
                if let Err(message) = self.video.send(packet) && self.leave_out(message) {
                    return true;
                }
                for frame in self.drain_video() {
                    self.video_cursor = self.video_cursor.max(frame.pts);
                    self.pending_frames.push_back(frame);
                }
                return *self.machine.state() == State::Error;
            }
            StreamKind::Subtitle => self.feed_sub(packet),
            _ => {}
        }
        false
    }

    fn present_due(&mut self, now: f64) {
        let position = self.clock.position(now);
        while !self.waiting_for_window() && let Some(frame) = self.pending_frames.pop_front() {
            match judge_frame(frame.pts, position) {
                FrameVerdict::Wait => {
                    self.pending_frames.push_front(frame);
                    break;
                }
                // The last picture stays on screen after the end, so it shows even when it arrives late.
                FrameVerdict::DropLate if !(self.video_finished && self.pending_frames.is_empty() && !self.is_older_than_shown(&frame)) => {
                    self.drop_late(frame)
                }
                FrameVerdict::Present | FrameVerdict::DropLate => {
                    if let Err(message) = self.present_frame(frame, now) {
                        self.fail(message);
                        return;
                    }
                }
            }
        }
    }

    fn pump_draining(&mut self, now: f64) {
        match self.audio.drain() {
            Ok(chunks) => {
                for chunk in chunks {
                    self.audio_backlog.push_back(chunk);
                    self.stats.audio_chunks += 1;
                }
            }
            Err(message) => {
                self.fail(message);
                return;
            }
        }
        let frames = self.drain_video();
        self.pending_frames.extend(frames);
        if self.feed_output() {
            return;
        }
        if self.audio_backlog.is_empty() && self.audio_out.queued_seconds() < AUDIO_HIGH_WATER
            && let Err(message) = self.audio_out.finish()
        {
            self.fail(message);
            return;
        }
        let audio_drained = self.audio_backlog.is_empty() && self.audio_out.drained();
        let is_picture_due = self.clock.position(now) < self.video_end();
        if self.clock.is_audio_driven() && audio_drained && (is_picture_due || !self.pending_frames.is_empty()) {
            self.clock.use_system_time(now);
        }
        self.present_due(now);
        self.observe(now);
        // The last picture has a length too, such as that of a slide.
        if !self.waiting_for_window() && self.pending_frames.is_empty() && audio_drained && !is_picture_due {
            let _ = self.machine.apply(Event::Drained);
            // Sound that ends right at the target of a seek never plays.
            self.complete_seek();
        }
    }

    fn observe(&mut self, now: f64) {
        self.clock.observe_device(
            self.audio_out.device_position(),
            self.audio_out.queued_seconds(),
            now,
        );
    }
}

fn stamp(pts: Option<f64>, cursor: &mut f64) -> f64 {
    let stamped = pts.unwrap_or(*cursor);
    *cursor = stamped.max(*cursor);
    stamped
}

fn chunk_duration(chunk: &AudioChunk) -> f64 {
    if chunk.rate == 0 || chunk.channels == 0 {
        return 0.0;
    }
    chunk.samples.len() as f64 / (chunk.channels as f64 * chunk.rate as f64)
}
