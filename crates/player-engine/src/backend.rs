use crate::sched::{SeekPrecision, 
    AudioChunk, AudioDecoder, AudioOutput, Command, DemuxEvent, Demuxer, Packet, Scheduler,
    StreamKind,
};
use crate::state::State;
use crate::sub::{EngineSub, TrackInfo, TrackKind};
use crate::video::{EngineVideo, EngineVideoOutput, PresentedFrame};
use player_audio::decode::PacketDecoder;
use player_audio::sink::{AudioSink, NullSink, SinkKind};
use player_audio::steady::SteadySink;
use player_core::eprintln;
use player_output::GpuApi;
use player_media::{MediaError, MediaSession, Packet as MediaPacket, StreamInfo, StreamKind as MediaKind};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const PRESENTED_CHANNEL_DEPTH: usize = 4;
const STATUS_PUBLISH_INTERVAL: f64 = 0.010;
const MAX_WAIT_SECONDS: f64 = 0.05;

/// Reading ends after this many failures in a row. A damaged table can fail for each sample it lists.
const READ_FAILURES: usize = 10_000;
/// No gap is longer after the stated end of a file, in seconds.
const TIME_GAP_LIMIT: f64 = 10.0;

/// Reads a file. The film's, or one of `--audio-file`.
struct Reader {
    session: MediaSession,
    duration: f64,
    /// What comes after the damage that was just told of.
    after_damage: Option<DemuxEvent>,
    /// The latest time of what was read, or the last seek's target.
    latest: f64,
}

impl Reader {
    fn new(session: MediaSession) -> Self {
        let duration = session.duration_seconds().unwrap_or(0.0).max(0.0);
        Self { session, duration, after_damage: None, latest: 0.0 }
    }

    /// Whether waiting for this time would hold up the end, because it's damaged. A file can be longer than it says, so
    /// what goes on from the packets before is right.
    fn is_out_of_reach(&self, seconds: f64) -> bool {
        self.duration > 0.0 && seconds > self.duration.max(self.latest) + TIME_GAP_LIMIT
    }

    /// The next packet of the streams that have a kind.
    fn read(&mut self, kind_of: impl Fn(usize) -> Option<StreamKind>) -> DemuxEvent {
        if let Some(event) = self.after_damage.take() {
            return event;
        }
        let mut damage = None;
        let mut failures = 0;
        let event = loop {
            match self.session.read_packet() {
                Err(MediaError::Damaged(message)) => {
                    damage.get_or_insert(message);
                    failures += 1;
                    if failures == READ_FAILURES {
                        break DemuxEvent::Eof;
                    }
                }
                Err(MediaError::Eof) => break DemuxEvent::Eof,
                Err(other) => break DemuxEvent::Error(other.to_string()),
                Ok(packet) => {
                    let Some(kind) = kind_of(packet.stream_index) else { continue };
                    let has_damaged_time = packet.pts_seconds.is_some_and(|pts| self.is_out_of_reach(pts));
                    if has_damaged_time {
                        damage.get_or_insert_with(|| "invalid data: a time long after the end".to_owned());
                    } else if kind != StreamKind::Subtitle {
                        self.latest = self.latest.max(packet.pts_seconds.unwrap_or(0.0));
                    }
                    break DemuxEvent::Packet(Packet {
                        stream: packet.stream_index,
                        kind,
                        pts: packet.pts_seconds.filter(|_| !has_damaged_time),
                        pts_ticks: packet.pts_ticks.filter(|_| !has_damaged_time),
                        duration: packet.duration_seconds,
                        trim: packet.trim_seconds,
                        payload: packet.data,
                        part: packet.part,
                    });
                }
            }
        };
        match damage {
            Some(message) => {
                self.after_damage = Some(event);
                DemuxEvent::Damaged(message)
            }
            None => event,
        }
    }

    fn seek(&mut self, seconds: f64) -> Result<(), String> {
        self.session.seek_seconds(seconds.max(0.0)).map_err(|error| error.to_string())?;
        self.after_damage = None;
        self.latest = seconds;
        Ok(())
    }
}

/// A file with more sound for the film.
struct SoundFile {
    reader: Reader,
    name: String,
    /// Its streams are numbered from here, after those of the files before.
    first: usize,
    /// Read ahead, to find out whether the film's next packet comes before it.
    next: Option<DemuxEvent>,
    /// It was chosen just now, and hasn't been moved to where the film is.
    is_behind: bool,
}

pub struct EngineDemux {
    film: Reader,
    /// Read ahead, as for the sound file.
    next: Option<DemuxEvent>,
    sounds: Vec<SoundFile>,
    /// Those of the film, and then those of the sound files.
    audio_streams: Vec<usize>,
    selected: Option<usize>,
    selected_video: Option<usize>,
    sub_streams: Vec<usize>,
}

impl EngineDemux {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, String> {
        Self::open_with(path.as_ref(), true, &[])
    }

    /// Starts with the first sound file, if there is one.
    fn open_with(path: &Path, include_video: bool, sound_files: &[PathBuf]) -> Result<Self, String> {
        let mut session = MediaSession::open(path).map_err(|err| err.to_string())?;
        let mut audio = Vec::new();
        let mut selected_video = None;
        let mut subs = Vec::new();
        let streams = crate::tracks::readable(&mut session)?.streams;
        let starting = crate::tracks::starting(streams.iter().filter(|stream| stream.kind == MediaKind::Audio));
        for stream in streams {
            match stream.kind {
                MediaKind::Video
                    if include_video && !stream.attached && selected_video.is_none() =>
                {
                    selected_video = Some(stream.index)
                }
                MediaKind::Audio => audio.push(stream.index),
                MediaKind::Subtitle => subs.push(stream.index),
                _ => {}
            }
        }
        let mut selected = starting.and_then(|position| audio.get(position)).copied();
        let mut sounds = Vec::new();
        let mut first = stream_count(&session);
        for path in sound_files {
            let mut session = MediaSession::open(path).map_err(|error| format!("{}: {error}", path.display()))?;
            let mut streams = crate::tracks::readable(&mut session)?.streams;
            streams.retain(|stream| stream.kind == MediaKind::Audio);
            if let Some(position) = crate::tracks::starting(streams.iter()) && sounds.is_empty() {
                selected = Some(first + streams[position].index);
            }
            audio.extend(streams.iter().map(|stream| first + stream.index));
            let count = stream_count(&session);
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            sounds.push(SoundFile { reader: Reader::new(session), name, first, next: None, is_behind: false });
            first += count;
        }
        if selected.is_none() && !include_video {
            return Err(format!("{} has no audio stream", path.display()));
        }
        if selected.is_none() && selected_video.is_none() {
            return Err(format!("{} has no playable streams", path.display()));
        }
        Ok(EngineDemux {
            film: Reader::new(session),
            next: None,
            sounds,
            audio_streams: audio,
            selected,
            selected_video,
            sub_streams: subs,
        })
    }

    pub fn audio_streams(&self) -> &[usize] {
        &self.audio_streams
    }

    pub fn selected_audio_stream(&self) -> Option<usize> {
        self.selected
    }

    pub fn sub_streams(&self) -> &[usize] {
        &self.sub_streams
    }

    pub fn sub_info(&self, index: usize) -> Option<StreamInfo> {
        self.film.session
            .streams()
            .into_iter()
            .find(|stream| stream.index == index && stream.kind == MediaKind::Subtitle)
    }

    pub fn stream_info(&self, index: usize) -> Option<StreamInfo> {
        let Some(at) = self.sound_file(index) else { return stream_info(&self.film.session, index) };
        let file = &self.sounds[at];
        stream_info(&file.reader.session, index - file.first).map(|info| StreamInfo {
            index,
            title: info.title.or_else(|| Some(file.name.clone())),
            ..info
        })
    }

    /// Which of the sound files has this stream.
    fn sound_file(&self, stream: usize) -> Option<usize> {
        self.sounds.iter().rposition(|file| file.first <= stream)
    }

    /// How many numbers the streams of all files take.
    fn stream_numbers(&self) -> usize {
        self.sounds.last().map_or(0, |file| file.first) + stream_count(self.sounds.last().map_or(self.session(), |file| &file.reader.session))
    }

    pub fn session(&self) -> &MediaSession {
        &self.film.session
    }

    pub fn selected_video(&self) -> Option<usize> {
        self.selected_video
    }

    pub fn duration(&self) -> f64 {
        self.film.duration
    }

    fn read_film(&mut self) -> DemuxEvent {
        if let Some(event) = self.next.take() {
            return event;
        }
        // It can be a sound file too, of which nothing plays now.
        let is_silent = self.selected.is_some_and(|stream| self.sound_file(stream).is_some());
        if is_silent && self.selected_video.is_none() && self.sub_streams.is_empty() {
            return DemuxEvent::Eof;
        }
        let Self { selected, selected_video, sub_streams, .. } = self;
        self.film.read(|stream| {
            if Some(stream) == *selected {
                Some(StreamKind::Audio)
            } else if Some(stream) == *selected_video {
                Some(StreamKind::Video)
            } else {
                sub_streams.contains(&stream).then_some(StreamKind::Subtitle)
            }
        })
    }
}

/// With the pictures that a session doesn't count as tracks.
fn stream_count(session: &MediaSession) -> usize {
    session.track_count() + session.streams().iter().filter(|stream| stream.attached).count()
}

fn stream_info(session: &MediaSession, index: usize) -> Option<StreamInfo> {
    session
        .streams()
        .into_iter()
        .find(|stream| stream.index == index && stream.kind == MediaKind::Audio)
}

impl Demuxer for EngineDemux {
    fn has_audio(&self) -> bool {
        self.selected.is_some()
    }

    fn duration(&self) -> f64 {
        self.film.duration
    }

    fn has_video(&self) -> bool {
        self.selected_video.is_some()
    }

    fn read(&mut self) -> DemuxEvent {
        let Some((at, selected)) = self.selected.and_then(|stream| Some((self.sound_file(stream)?, stream))) else {
            return self.read_film();
        };
        let film = self.read_film();
        let file = &mut self.sounds[at];
        let sound = file.next.take().unwrap_or_else(|| {
            let event = file.reader.read(|stream| (file.first + stream == selected).then_some(StreamKind::Audio));
            match event {
                DemuxEvent::Packet(packet) => DemuxEvent::Packet(Packet { stream: selected, ..packet }),
                // Its drive may be gone. The film goes on without it.
                DemuxEvent::Error(message) => {
                    file.reader.after_damage = Some(DemuxEvent::Eof);
                    DemuxEvent::Damaged(format!("{}: {message}", file.name))
                }
                other => other,
            }
        });
        let is_sound_first = match (&film, &sound) {
            (_, DemuxEvent::Damaged(_) | DemuxEvent::Error(_)) => true,
            (DemuxEvent::Damaged(_) | DemuxEvent::Error(_), _) | (_, DemuxEvent::Eof) => false,
            (DemuxEvent::Eof, _) => true,
            (DemuxEvent::Packet(picture), DemuxEvent::Packet(sound)) => {
                sound.pts.unwrap_or(file.reader.latest) < picture.pts.unwrap_or(self.film.latest)
            }
        };
        if is_sound_first {
            self.next = Some(film);
            sound
        } else {
            file.next = Some(sound);
            film
        }
    }

    fn seek(&mut self, seconds: f64) -> Result<(), String> {
        let moved = self.film.seek(seconds);
        if moved.is_ok() {
            self.next = None;
        }
        let Some(at) = self.selected.and_then(|stream| self.sound_file(stream)) else { return moved };
        // If the film can't move, the sound that goes with it stays too.
        if moved.is_err() && !self.sounds[at].is_behind {
            return moved;
        }
        // The film may go on from an earlier picture, and then the sound does too.
        let film = self.read_film();
        let start = match &film {
            DemuxEvent::Packet(packet) if moved.is_ok() => packet.pts.map_or(seconds, |pts| pts.min(seconds)),
            _ => seconds,
        };
        self.next = Some(film);
        let file = &mut self.sounds[at];
        file.is_behind = false;
        // If this fails, the film goes on without it.
        file.next = file.reader.seek(start).err().map(|_| DemuxEvent::Eof);
        moved
    }

    fn select_audio(&mut self, stream: usize) {
        if self.audio_streams.contains(&stream) {
            let before = self.selected.and_then(|stream| self.sound_file(stream));
            self.selected = Some(stream);
            if let Some(at) = self.sound_file(stream).filter(|at| Some(*at) != before) {
                self.sounds[at].is_behind = true;
            }
        }
    }

    fn deselect_audio(&mut self) {
        self.selected = None;
    }

    fn selected_audio(&self) -> usize {
        self.selected.unwrap_or(usize::MAX)
    }

    fn audio_info(&self, stream: usize) -> Option<StreamInfo> {
        if self.audio_streams.contains(&stream) {
            self.stream_info(stream)
        } else {
            None
        }
    }
}

pub struct EngineAudio {
    core: Option<PacketDecoder>,
    outbox: VecDeque<AudioChunk>,
    stream: usize,
    channels: u16,
    rate: u32,
    layout: player_audio::mix::Layout,
}

impl EngineAudio {
    fn open(info: &StreamInfo, target_rate: u32, layout: player_audio::mix::Layout) -> Result<Self, String> {
        let core = PacketDecoder::open_with_layout(info, target_rate, layout)?;
        Ok(EngineAudio {
            channels: core.target_layout().channels() as u16,
            layout: core.target_layout(),
            rate: core.target_rate(),
            core: Some(core),
            outbox: VecDeque::new(),
            stream: info.index,
        })
    }

    pub fn silent(rate: u32) -> Self {
        EngineAudio {
            core: None,
            outbox: VecDeque::new(),
            stream: usize::MAX,
            channels: 2,
            rate,
            layout: player_audio::mix::Layout::Stereo,
        }
    }

    pub fn reconfigure(&mut self, info: &StreamInfo) -> Result<(), String> {
        let core = PacketDecoder::open_with_layout(info, self.rate, self.layout)?;
        self.channels = core.target_layout().channels() as u16;
        self.layout = core.target_layout();
        self.stream = info.index;
        self.outbox.clear();
        self.core = Some(core);
        Ok(())
    }
}

impl AudioDecoder for EngineAudio {
    fn send(&mut self, packet: Packet) -> Result<(), String> {
        let Some(core) = self.core.as_mut() else {
            return Ok(());
        };
        let media = MediaPacket {
            stream_index: packet.stream,
            pts_seconds: packet.pts,
            dts_seconds: None,
            duration_seconds: packet.duration,
            pts_ticks: packet.pts_ticks,
            dts_ticks: None,
            duration_ticks: None,
            trim_seconds: packet.trim,
            time_base: (1, 1),
            keyframe: false,
            data: packet.payload,
            part: packet.part,
        };
        for ready in core.feed(&media)? {
            self.outbox.push_back(AudioChunk {
                pts: ready.pts,
                stream: self.stream,
                channels: self.channels,
                rate: self.rate,
                samples: ready.samples,
            });
        }
        Ok(())
    }

    fn drain(&mut self) -> Result<Vec<AudioChunk>, String> {
        Ok(self.outbox.drain(..).collect())
    }

    fn finish(&mut self) -> Result<Vec<AudioChunk>, String> {
        if let Some(core) = self.core.as_mut()
            && let Some(ready) = core.finish()?
        {
            self.outbox.push_back(AudioChunk {
                pts: ready.pts,
                stream: self.stream,
                channels: self.channels,
                rate: self.rate,
                samples: ready.samples,
            });
        }
        Ok(self.outbox.drain(..).collect())
    }

    fn flush(&mut self) {
        if let Some(core) = self.core.as_mut() {
            core.reset();
        }
        self.outbox.clear();
    }

    fn reconfigure(&mut self, info: &StreamInfo) -> Result<(), String> {
        EngineAudio::reconfigure(self, info)
    }
}

pub struct EngineOutput {
    sink: Box<dyn AudioSink>,
    written: u64,
    volume: f32,
    muted: bool,
    stretch: player_audio::stretch::TimeStretch,
    finishing: bool,
    /// Another file may go on where this one ends, so the device isn't told of the end.
    is_followed: bool,
}

impl EngineOutput {
    fn new(sink: Box<dyn AudioSink>, start: &StartState) -> Self {
        EngineOutput {
            stretch: player_audio::stretch::TimeStretch::new(sink.rate(), sink.channels()),
            sink,
            finishing: false,
            is_followed: false,
            written: 0,
            volume: start.volume,
            muted: start.muted,
        }
    }

    /// Whether all is written, and the next file could go on now.
    fn awaits_follower(&self) -> bool {
        self.is_followed && self.finishing && self.stretch.finished()
    }

    pub fn queued_seconds(&self) -> f64 {
        seconds(self.sink.queued_frames(), self.sink.rate())
    }

    pub fn device_position(&self) -> f64 {
        (seconds(self.written, self.sink.rate()) - self.queued_seconds()).max(0.0)
    }

    pub fn underruns(&self) -> u64 {
        self.sink.underruns()
    }

    /// Why nothing is heard, if no device takes the sound.
    pub fn silent_because(&self) -> Option<&str> {
        self.sink.silent_because()
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume;
    }

    pub fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
    }
}

fn seconds(frames: u64, rate: u32) -> f64 {
    if rate == 0 {
        return 0.0;
    }
    frames as f64 / rate as f64
}

impl AudioOutput for EngineOutput {
    fn push(&mut self, mut chunk: AudioChunk) -> Result<(), String> {
        let gain = if self.muted { 0.0 } else { self.volume };
        if gain != 1.0 {
            for sample in chunk.samples.iter_mut() {
                *sample *= gain;
            }
        }
        let mut processed = Vec::new();
        self.stretch.push(&chunk.samples, &mut processed)?;
        if !processed.is_empty() {
            self.sink.write(&processed)?;
            self.written += (processed.len() / self.sink.channels().max(1)) as u64;
        }
        Ok(())
    }

    fn queued_seconds(&self) -> f64 {
        self.queued_seconds()
    }

    fn device_position(&self) -> f64 {
        self.device_position()
    }

    fn set_paused(&mut self, paused: bool) {
        if paused {
            let _ = self.sink.pause();
        } else {
            let _ = self.sink.resume();
        }
    }

    fn set_speed(&mut self, speed: f64) -> Result<(), String> {
        self.stretch.reset(speed)
    }

    fn pump(&mut self) -> Result<bool, String> {
        let mut samples = Vec::new();
        self.stretch.pump(&mut samples);
        if samples.is_empty() { return Ok(false); }
        self.sink.write(&samples)?;
        self.written += (samples.len() / self.sink.channels()) as u64;
        Ok(true)
    }

    fn flush(&mut self) {
        self.finishing = false;
        self.stretch.discard();
        self.written = self.written.saturating_sub(self.sink.queued_frames());
        let _ = self.sink.flush();
    }

    fn finish(&mut self) -> Result<(), String> {
        self.finishing = true;
        let mut tail = Vec::new();
        self.stretch.finish(&mut tail);
        if !tail.is_empty() {
            self.sink.write(&tail)?;
            self.written += (tail.len() / self.sink.channels().max(1)) as u64;
        }
        if self.stretch.finished() && !self.is_followed { self.sink.finish()?; }
        Ok(())
    }

    fn drained(&self) -> bool {
        self.finishing && self.stretch.finished() && self.sink.queued_frames() == 0
    }
}

#[derive(Debug, Clone)]
pub struct EngineStatus {
    pub position: f64,
    pub duration: f64,
    pub speed: f64,
    pub volume: f32,
    pub muted: bool,
    pub paused: bool,
    /// Terminal: the scheduler reached `Ended` or `Error`.
    pub ended: bool,
    /// Terminal by failure: the scheduler reached `Error`.
    pub failed: bool,
    /// The next file goes on where this one ended.
    pub is_followed: bool,
    pub decoded: u64,
    pub delivered: u64,
    pub dropped_late: u64,
    pub evicted: u64,
    pub missing: u64,
    pub discarded: u64,
    pub flushed: u64,
    pub frames_pending: u64,
    pub steps: u64,
    pub seek_generation: u64,
    pub seek_completed_generation: u64,
    /// The last seek that left playback where it was.
    pub seek_failed_generation: u64,
    pub drained: u64,
    pub audio_underruns: u64,
    pub estimated_vf_fps: Option<f64>,
    pub video_output: Option<&'static str>,
    pub audio_output: Option<&'static str>,
    pub hardware_decoder: Option<player_media::HwRequest>,
    pub video_width: u32,
    pub video_height: u32,
    pub error: Option<String>,
    /// The first thing that was left out because it can't be read or decoded.
    pub damage: Option<String>,
    /// Why the film plays without its sound, if no device takes that.
    pub silent_because: Option<String>,
    pub subtitle_text: String,
    pub tracks: Vec<TrackInfo>,
}

impl Default for EngineStatus {
    fn default() -> Self {
        EngineStatus {
            position: 0.0,
            duration: 0.0,
            speed: 1.0,
            volume: 1.0,
            muted: false,
            paused: false,
            ended: false,
            failed: false,
            is_followed: false,
            decoded: 0,
            delivered: 0,
            dropped_late: 0,
            evicted: 0,
            missing: 0,
            discarded: 0,
            flushed: 0,
            frames_pending: 0,
            steps: 0,
            seek_generation: 0,
            seek_completed_generation: 0,
            seek_failed_generation: 0,
            drained: 0,
            audio_underruns: 0,
            estimated_vf_fps: None,
            video_output: None,
            audio_output: None,
            hardware_decoder: None,
            video_width: 0,
            video_height: 0,
            error: None,
            damage: None,
            silent_because: None,
            subtitle_text: String::new(),
            tracks: Vec::new(),
        }
    }
}

enum WorkerCommand {
    FirstFramePresented,
    SetPaused(bool),
    Seek(f64, SeekPrecision, u64),
    SeekBy(f64, SeekPrecision, u64),
    Step(i64, u64),
    SetSpeed(f64),
    SetVolume(f32),
    SetMuted(bool),
    SelectAudio(usize),
    DisableAudio,
    Stop,
    SelectSub(Option<usize>),
    AddSub(PathBuf, mpsc::Sender<Result<(), String>>),
    SetSubVisible(bool),
    Follow(Option<Box<WorkerFile>>),
}

pub struct SchedulerEngine {
    commands: mpsc::Sender<WorkerCommand>,
    state: Arc<Mutex<EngineStatus>>,
    frames: Option<mpsc::Receiver<PresentedFrame>>,
    drained: AtomicU64,
    seek_generation: AtomicU64,
    /// A file that follows another one has none before it is taken on its own.
    worker: Option<thread::JoinHandle<()>>,
    /// The file that was asked for to follow this one.
    asked_to_follow: Option<(PathBuf, StartState)>,
    successor: Arc<Mutex<Successor>>,
}

/// Where the worker leaves the file that it went on with. Only that file can be taken over, whatever was asked for since.
#[derive(Default)]
struct Successor {
    /// Nobody holds the file before any more, so none may go on.
    is_unwanted: bool,
    file: Option<(PathBuf, SchedulerEngine)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StartState {
    pub volume: f32,
    pub muted: bool,
    pub paused: bool,
    pub gpu_api: GpuApi,
    pub hwdec: player_media::HwRequest,
    /// Files with more sound for the film, which starts with the first of them.
    pub audio_files: Vec<PathBuf>,
}

impl Default for StartState {
    fn default() -> Self {
        StartState {
            volume: 1.0,
            muted: false,
            paused: false,
            gpu_api: GpuApi::default(),
            hwdec: player_media::HwRequest::None,
            audio_files: Vec::new(),
        }
    }
}

impl SchedulerEngine {
    pub fn load(path: impl AsRef<Path>, kind: SinkKind, start: StartState) -> Result<Self, String> {
        Self::start(path.as_ref(), kind, start, VideoMode::Frames)
    }

    /// For a window that calls `first_frame_presented` after submitting the first picture.
    pub fn load_for_window(path: impl AsRef<Path>, kind: SinkKind, start: StartState) -> Result<Self, String> {
        Self::start(path.as_ref(), kind, start, VideoMode::Window)
    }

    pub fn load_null_video(path: impl AsRef<Path>, kind: SinkKind, start: StartState) -> Result<Self, String> {
        Self::start(path.as_ref(), kind, start, VideoMode::Discard)
    }

    pub fn load_audio_only(path: impl AsRef<Path>, kind: SinkKind, start: StartState) -> Result<Self, String> {
        Self::start(path.as_ref(), kind, start, VideoMode::AudioOnly)
    }

    fn start(
        path: &Path,
        kind: SinkKind,
        start: StartState,
        video_mode: VideoMode,
    ) -> Result<Self, String> {
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        let (mut engine, setup, links) = Self::prepare(path, kind, start, video_mode);
        let announce = Announce::Ready(ready_tx);
        let worker = thread::Builder::new()
            .name("player-scheduler".to_string())
            .spawn(move || {
                work((setup, links, announce));
            })
            .map_err(|err| format!("scheduler worker failed to start: {err}"))?;
        match ready_rx.recv() {
            Ok(Ok(())) => {
                engine.worker = Some(worker);
                Ok(engine)
            }
            Ok(Err(message)) => {
                let _ = worker.join();
                Err(message)
            }
            Err(_) => {
                let _ = worker.join();
                Err("scheduler worker died before reporting readiness".to_string())
            }
        }
    }

    fn prepare(
        path: &Path,
        kind: SinkKind,
        start: StartState,
        video_mode: VideoMode,
    ) -> (Self, WorkerSetup, WorkerLinks) {
        let (command_tx, command_rx) = mpsc::channel::<WorkerCommand>();
        // Bounded: present blocks when the consumer falls behind instead of
        // buffering frames without limit.
        let (frames_tx, frames_rx) = mpsc::sync_channel(PRESENTED_CHANNEL_DEPTH);
        let start = StartState {
            volume: start.volume.clamp(0.0, 2.0),
            ..start
        };
        let state = Arc::new(Mutex::new(EngineStatus {
            volume: start.volume,
            muted: start.muted,
            paused: start.paused,
            ..EngineStatus::default()
        }));
        let setup = WorkerSetup { path: path.to_owned(), kind, start, video_mode };
        let links = WorkerLinks { commands: command_rx, state: state.clone(), frames_tx };
        let engine = SchedulerEngine {
            commands: command_tx,
            state,
            frames: Some(frames_rx),
            drained: AtomicU64::new(0),
            seek_generation: AtomicU64::new(0),
            worker: None,
            asked_to_follow: None,
            successor: Arc::default(),
        };
        (engine, setup, links)
    }

    /// Lets this file go on without a gap where the one that plays ends, if both have only sound, and of the same form.
    pub fn follow_with(&mut self, path: &Path, kind: SinkKind, start: StartState) {
        if self.asked_to_follow.as_ref().is_some_and(|(asked, with)| asked == path && *with == start) {
            return;
        }
        let (engine, setup, links) = Self::prepare(path, kind, start.clone(), VideoMode::Discard);
        let announce = Announce::Followed(Box::new(Followed {
            before: self.state.clone(),
            successor: self.successor.clone(),
            path: path.to_owned(),
            engine,
        }));
        self.send(WorkerCommand::Follow(Some(Box::new((setup, links, announce)))));
        self.asked_to_follow = Some((path.to_owned(), start));
    }

    pub fn unfollow(&mut self) {
        if self.asked_to_follow.take().is_some() {
            self.send(WorkerCommand::Follow(None));
        }
    }

    /// The file that goes on where this one ended, if one does. What was changed since then still has to be told to it.
    pub fn into_follower(mut self) -> Option<(PathBuf, Self)> {
        let (path, mut engine) = lock(&self.successor).file.take()?;
        engine.worker = self.worker.take();
        Some((path, engine))
    }

    fn send(&self, command: WorkerCommand) {
        let _ = self.commands.send(command);
    }

    /// Starts a silent window's clock once the first picture has reached the swapchain.
    pub fn first_frame_presented(&self) {
        self.send(WorkerCommand::FirstFramePresented);
    }

    pub fn set_paused(&self, paused: bool) {
        self.send(WorkerCommand::SetPaused(paused));
    }

    pub fn seek(&self, seconds: f64, precision: SeekPrecision) {
        self.send(WorkerCommand::Seek(seconds.max(0.0), precision, self.next_seek()));
    }

    /// From where playback is after the seeks that were asked for before.
    pub fn seek_by(&self, seconds: f64, precision: SeekPrecision) {
        self.send(WorkerCommand::SeekBy(seconds, precision, self.next_seek()));
    }

    /// To the next picture, or to the one before.
    pub fn step(&self, is_forward: bool) {
        self.send(WorkerCommand::Step(if is_forward { 1 } else { -1 }, self.next_seek()));
    }

    fn next_seek(&self) -> u64 {
        self.seek_generation.fetch_add(1, Ordering::Relaxed) + 1
    }

    pub fn set_speed(&self, speed: f64) {
        self.send(WorkerCommand::SetSpeed(speed.max(0.0)));
    }

    pub fn set_volume(&self, volume: f32) {
        self.send(WorkerCommand::SetVolume(volume.clamp(0.0, 2.0)));
    }

    pub fn set_muted(&self, muted: bool) {
        self.send(WorkerCommand::SetMuted(muted));
    }

    pub fn select_sub(&self, selected: Option<usize>) {
        self.send(WorkerCommand::SelectSub(selected));
    }

    pub fn add_sub(&self, path: impl AsRef<Path>) -> Result<(), String> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.send(WorkerCommand::AddSub(path.as_ref().to_owned(), reply_tx));
        reply_rx
            .recv_timeout(Duration::from_secs(30))
            .map_err(|_| "subtitle load timed out".to_owned())?
    }

    pub fn set_sub_visible(&self, visible: bool) {
        self.send(WorkerCommand::SetSubVisible(visible));
    }

    pub fn select_audio(&self, stream: usize) {
        self.send(WorkerCommand::SelectAudio(stream));
    }

    pub fn disable_audio(&self) {
        self.send(WorkerCommand::DisableAudio);
    }

    pub fn snapshot(&self) -> EngineStatus {
        let mut status = self
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone();
        status.drained = self.drained.load(Ordering::Relaxed);
        status.seek_generation = self.seek_generation.load(Ordering::Relaxed);
        status
    }

    pub fn drain_frames(&self) -> Vec<PresentedFrame> {
        let mut frames = Vec::new();
        if let Some(rx) = self.frames.as_ref() {
            while let Ok(frame) = rx.try_recv() {
                frames.push(frame);
            }
        }
        self.drained
            .fetch_add(frames.len() as u64, Ordering::Relaxed);
        frames
    }
}

impl Drop for SchedulerEngine {
    fn drop(&mut self) {
        // Drop the receiver first: a worker blocked in present unblocks with
        // a send error instead of hanging the join below.
        drop(self.frames.take());
        let _ = self.commands.send(WorkerCommand::Stop);
        // The worker may have gone on with another file, or be about to.
        let next = {
            let mut successor = lock(&self.successor);
            successor.is_unwanted = true;
            successor.file.take()
        };
        drop(next);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

type EngineScheduler = Scheduler<EngineDemux, EngineAudio, EngineVideo, EngineOutput, EngineVideoOutput>;

type BuiltWorker = (
    EngineScheduler,
    f64,
    u32,
    u32,
    Option<&'static str>,
    Option<&'static str>,
    Option<SoundForm>,
);

#[derive(Clone, Copy, PartialEq, Eq)]
enum VideoMode {
    AudioOnly,
    Discard,
    Frames,
    Window,
}

struct WorkerSetup {
    path: PathBuf,
    kind: SinkKind,
    start: StartState,
    video_mode: VideoMode,
}

struct WorkerLinks {
    commands: mpsc::Receiver<WorkerCommand>,
    state: Arc<Mutex<EngineStatus>>,
    frames_tx: mpsc::SyncSender<PresentedFrame>,
}

/// Who is told that a file plays.
enum Announce {
    Ready(mpsc::Sender<Result<(), String>>),
    Followed(Box<Followed>),
}

/// What is needed to hand a file over to whoever holds the one before.
struct Followed {
    before: Arc<Mutex<EngineStatus>>,
    successor: Arc<Mutex<Successor>>,
    path: PathBuf,
    engine: SchedulerEngine,
}

impl Announce {
    /// Whether anyone still waits for the file.
    fn tell(self, outcome: Result<(), String>) -> bool {
        match self {
            Announce::Ready(ready) => ready.send(outcome).is_ok(),
            Announce::Followed(followed) => {
                let Followed { before, successor, path, engine } = *followed;
                let mut successor = lock(&successor);
                if successor.is_unwanted {
                    return false;
                }
                successor.file = Some((path, engine));
                drop(successor);
                update(&before, |status| (status.ended, status.is_followed) = (true, true));
                true
            }
        }
    }
}

/// The layout and the rate of a file's sound. The device may not take them as they are.
type SoundForm = (player_audio::mix::Layout, i32);

/// The file that follows, open and ready to go on.
struct Follow {
    demux: EngineDemux,
    audio: EngineAudio,
    /// With the end of the file before still in it.
    sink: Box<dyn AudioSink>,
    form: SoundForm,
}

/// A file for the worker.
type WorkerFile = (WorkerSetup, WorkerLinks, Announce);

/// The sound that a file starts with.
fn sound_form(demux: &EngineDemux, selected: usize) -> Result<(StreamInfo, SoundForm), String> {
    let info = demux.stream_info(selected).ok_or("no usable audio format")?;
    let layout = player_audio::decode::target_layout(&info)?;
    let rate = info.sample_rate;
    Ok((info, (layout, rate)))
}

/// Opens a file that can go on without a gap: one with only sound, and of the same form.
fn open_follower(setup: &WorkerSetup, form: SoundForm, sink: &dyn AudioSink) -> Option<(EngineDemux, EngineAudio)> {
    let demux = EngineDemux::open_with(&setup.path, setup.video_mode != VideoMode::AudioOnly, &setup.start.audio_files).ok()?;
    let selected = demux.selected_audio_stream().filter(|_| demux.selected_video().is_none())?;
    let (info, next_form) = sound_form(&demux, selected).ok()?;
    if next_form != form {
        return None;
    }
    let audio = EngineAudio::open(&info, sink.rate(), output_layout(sink).ok()?).ok()?;
    Some((demux, audio))
}

fn output_layout(sink: &dyn AudioSink) -> Result<player_audio::mix::Layout, String> {
    match sink.channels() {
        1 => Ok(player_audio::mix::Layout::Mono),
        2 => Ok(player_audio::mix::Layout::Stereo),
        count => Err(format!("unsupported playback layout with {count} channels")),
    }
}

/// Plays a file, and then those that follow it.
fn work(file: WorkerFile) {
    let mut next = Some((file, None));
    while let Some((file, before)) = next {
        next = run_worker(file, before);
    }
}

/// Plays one file. Gives the next one if that goes on where this one ends.
fn run_worker((setup, links, announce): WorkerFile, before: Option<Follow>) -> Option<(WorkerFile, Option<Follow>)> {
    let WorkerSetup { path, kind, start, video_mode } = setup;
    let WorkerLinks { commands, state, frames_tx } = links;
    let mut guard = PanicGuard {
        state: state.clone(),
        clean: false,
    };
    let build = || -> Result<BuiltWorker, String> {
        let (demux, audio, sink, form) = match before {
            Some(Follow { demux, audio, sink, form }) => (demux, audio, sink, Some(form)),
            None => {
                let demux = EngineDemux::open_with(&path, video_mode != VideoMode::AudioOnly, &start.audio_files)?;
                if let Some(selected) = demux.selected_audio_stream() {
                    let (info, form) = sound_form(&demux, selected).map_err(|error| format!("{}: {error}", path.display()))?;
                    let (layout, rate) = form;
                    let open = move |channels, rate| player_audio::open_sink(&kind, channels, rate, layout.channel_mask());
                    let has_picture = demux.selected_video().is_some();
                    let sink = SteadySink::open(Box::new(open), layout.channels(), rate.max(1) as u32, has_picture)?;
                    let audio = EngineAudio::open(&info, sink.rate(), output_layout(&sink)?)?;
                    (demux, audio, Box::new(sink) as Box<dyn AudioSink>, Some(form))
                } else {
                    let open = |channels, rate| Ok(Box::new(NullSink::new(channels, rate)) as Box<dyn AudioSink>);
                    let sink = SteadySink::open(Box::new(open), 2, 48_000, true)?;
                    let rate = sink.rate();
                    (demux, EngineAudio::silent(rate), Box::new(sink) as Box<dyn AudioSink>, None)
                }
            }
        };
        let duration = demux.duration();
        // Only sound without a picture can go on in the next file.
        let form = form.filter(|_| demux.selected_video().is_none());
        let audio_output = demux.selected_audio_stream().map(|_| sink.backend_name());
        let output = EngineOutput::new(sink, &start);
        let (video, video_out, video_output) = match demux.selected_video() {
            Some(stream) => {
                let (decoder, fallback) = EngineVideo::open(demux.session(), stream, start.hwdec)?;
                if let Some(reason) = fallback {
                    eprintln!("player: hardware decoding unavailable, using software: {reason}");
                }
                let shared = decoder.shared();
                if matches!(video_mode, VideoMode::Frames | VideoMode::Window) {
                    (
                        decoder,
                        EngineVideoOutput::open(shared, frames_tx),
                        Some("gpu-next"),
                    )
                } else {
                    (
                        decoder,
                        EngineVideoOutput::null(shared, frames_tx),
                        Some("null"),
                    )
                }
            }
            None => {
                let decoder = EngineVideo::passive();
                let shared = decoder.shared();
                (
                    decoder,
                    EngineVideoOutput::passive(shared, frames_tx),
                    None,
                )
            }
        };
        let (video_width, video_height) = demux
            .selected_video()
            .and_then(|index| {
                demux
                    .session()
                    .streams()
                    .into_iter()
                    .find(|stream| stream.index == index)
            })
            .map(|info| (info.width.max(0) as u32, info.height.max(0) as u32))
            .unwrap_or((0, 0));
        let mut scheduler = EngineScheduler::new(demux, audio, video, output, video_out);
        scheduler.enable_video_preroll();
        if video_mode == VideoMode::Window && !start.paused {
            scheduler.wait_for_window();
        }
        let mut subs = Vec::new();
        for stream in scheduler.demux().sub_streams().to_vec() {
            let Some(info) = scheduler.demux().sub_info(stream) else {
                continue;
            };
            let Ok(sub) = EngineSub::open_embedded(&info) else {
                continue;
            };
            subs.push(sub);
        }
        scheduler.set_subs(subs);
        scheduler.open();
        if start.paused {
            scheduler.send(Command::Pause(true));
            scheduler.send(Command::Seek(0.0, SeekPrecision::Exact, 0));
        }
        Ok((
            scheduler,
            duration,
            video_width,
            video_height,
            audio_output,
            video_output,
            form,
        ))
    };
    let (mut worker, duration, video_width, video_height, audio_output, video_output, form) =
        match build() {
            Ok((
                scheduler,
                duration,
                video_width,
                video_height,
                audio_output,
                video_output,
                form,
            )) => (
                Worker {
                    scheduler,
                    volume: start.volume,
                    muted: start.muted,
                    fps: FpsMeter::new(),
                },
                duration,
                video_width,
                video_height,
                audio_output,
                video_output,
                form,
            ),
            Err(message) => {
                update(&state, |status| status.error = Some(message.clone()));
                announce.tell(Err(message));
                guard.clean = true;
                return None;
            }
        };
    update(&state, |status| {
        status.duration = duration;
        status.video_width = video_width;
        status.video_height = video_height;
        status.audio_output = audio_output;
        status.video_output = video_output;
        status.tracks = track_list(&worker.scheduler);
    });
    if !announce.tell(Ok(())) {
        guard.clean = true;
        return None;
    }
    let start = Instant::now();
    let mut stopped = false;
    let mut received = None;
    let mut follower: Option<Box<WorkerFile>> = None;
    // The file that follows, if it was opened and then something came first.
    let mut opened = None;
    let mut published_at = f64::NEG_INFINITY;
    while !stopped {
        let now = start.elapsed().as_secs_f64();
        while let Some(command) = received.take().or_else(|| commands.try_recv().ok()) {
            match command {
                WorkerCommand::Stop => {
                    stopped = true;
                    break;
                }
                WorkerCommand::Follow(next) => {
                    worker.scheduler.audio_output_mut().is_followed = next.is_some() && form.is_some();
                    if next.as_ref().map(|file| &file.0.path) != follower.as_ref().map(|file| &file.0.path) {
                        opened = None;
                    }
                    follower = next;
                }
                command => worker.apply(&state, now, command),
            }
            published_at = f64::NEG_INFINITY;
        }
        if stopped {
            break;
        }
        let is_all_written = |worker: &Worker| {
            worker.scheduler.state() == State::Draining && worker.scheduler.audio_output().awaits_follower()
        };
        // If the next file was slow to open, the device has run dry, and a step would end this one.
        if opened.is_none() || !is_all_written(&worker) {
            worker.scheduler.step(now);
        }
        if is_all_written(&worker)
            && let (Some(form), Some(next)) = (form, follower.take())
        {
            opened = opened.take().or_else(|| open_follower(&next.0, form, &*worker.scheduler.audio_output().sink));
            #[cfg(test)]
            tests::during_hand_over(tests::HandOver::Opened);
            // That can take a while. What was asked for meanwhile, like a pause, is for this file, so it comes first.
            received = commands.try_recv().ok();
            if received.is_some() {
                follower = Some(next);
                continue;
            }
            if let Some((demux, audio)) = opened.take() {
                #[cfg(test)]
                tests::during_hand_over(tests::HandOver::Decided);
                guard.clean = true;
                let sink = worker.scheduler.into_audio_output().sink;
                return Some((*next, Some(Follow { demux, audio, sink, form })));
            }
            // It is opened again after the end, with all that belongs to a new file.
            worker.scheduler.audio_output_mut().is_followed = false;
        }
        let now = start.elapsed().as_secs_f64();
        let waiting = parked(worker.scheduler.state()) || worker.scheduler.waiting_for_window();
        if now - published_at >= STATUS_PUBLISH_INTERVAL || waiting {
            worker.publish(&state, now);
            published_at = now;
        }
        if waiting {
            received = commands.recv().ok();
            stopped = received.is_none();
            continue;
        }
        let deadline = worker
            .scheduler
            .next_wakeup(now)
            .unwrap_or(MAX_WAIT_SECONDS);
        let publish_due = (published_at + STATUS_PUBLISH_INTERVAL - now).max(0.0);
        let wait = deadline
            .min(publish_due)
            .clamp(0.0, MAX_WAIT_SECONDS);
        match commands.recv_timeout(Duration::from_secs_f64(wait)) {
            Ok(command) => received = Some(command),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => stopped = true,
        }
    }
    guard.clean = true;
    None
}

fn parked(state: State) -> bool {
    matches!(state, State::Paused { .. } | State::Ended | State::Error)
}

fn terminal_flags(state: State) -> (bool, bool) {
    (
        matches!(state, State::Ended | State::Error),
        matches!(state, State::Error),
    )
}

const FPS_DISCONTINUITY_SECONDS: f64 = 0.5;
const FPS_MINIMUM_SPAN_SECONDS: f64 = 0.5;

struct FpsMeter {
    origin: Option<(f64, u64)>,
    last: Option<(f64, u64)>,
    position: f64,
    value: Option<f64>,
}

impl FpsMeter {
    fn new() -> Self {
        FpsMeter {
            origin: None,
            last: None,
            position: 0.0,
            value: None,
        }
    }

    fn observe(&mut self, sample: f64, presented: u64) {
        if sample < self.position - 0.001
            || sample - self.position > FPS_DISCONTINUITY_SECONDS
        {
            self.origin = None;
            self.last = None;
            self.value = None;
            self.position = sample;
            return;
        }
        self.position = sample;
        if presented == 0 {
            return;
        }
        match self.last {
            None => {
                self.origin = Some((sample, presented));
                self.last = Some((sample, presented));
                return;
            }
            Some((_, count)) if presented <= count => return,
            Some(_) => {}
        }
        self.last = Some((sample, presented));
        let Some((origin_position, origin_presented)) = self.origin else {
            return;
        };
        let span = sample - origin_position;
        let intervals = presented - origin_presented;
        if span >= FPS_MINIMUM_SPAN_SECONDS && intervals >= 1 {
            self.value = Some(intervals as f64 / span);
        }
    }

    fn value(&self) -> Option<f64> {
        self.value
    }
}

struct Worker {
    scheduler: EngineScheduler,
    volume: f32,
    muted: bool,
    fps: FpsMeter,
}

impl Worker {
    fn apply(&mut self, state: &Arc<Mutex<EngineStatus>>, now: f64, command: WorkerCommand) {
        match command {
            WorkerCommand::FirstFramePresented => self.scheduler.start_window_clock(now),
            WorkerCommand::SetPaused(paused) => self.scheduler.send(Command::Pause(paused)),
            WorkerCommand::Seek(seconds, precision, generation) => {
                self.scheduler.send(Command::Seek(seconds, precision, generation))
            }
            WorkerCommand::SeekBy(offset, precision, generation) => {
                self.scheduler.send(Command::SeekBy(offset, precision, generation))
            }
            WorkerCommand::Step(count, generation) => self.scheduler.send(Command::Step(count, generation)),
            WorkerCommand::SetSpeed(speed) => self.scheduler.send(Command::SetSpeed(speed)),
            WorkerCommand::SetVolume(volume) => {
                self.volume = volume;
                self.scheduler.audio_output_mut().set_volume(volume);
            }
            WorkerCommand::SetMuted(muted) => {
                self.muted = muted;
                self.scheduler.audio_output_mut().set_muted(muted);
            }
            WorkerCommand::SelectAudio(stream) => self.scheduler.send(Command::SwitchAudio(stream)),
            WorkerCommand::DisableAudio => self.scheduler.send(Command::DisableAudio),
            WorkerCommand::Stop | WorkerCommand::Follow(_) => {}
            WorkerCommand::SelectSub(selected) => self.scheduler.select_sub(selected),
            WorkerCommand::AddSub(path, reply) => {
                let result = EngineSub::open_external(&path)
                    .map(|sub| {
                        self.scheduler.add_sub(sub);
                    });
                self.publish(state, now);
                let _ = reply.send(result);
            }
            WorkerCommand::SetSubVisible(visible) => self.scheduler.set_sub_visible(visible),
        }
    }

    fn publish(&mut self, state: &Arc<Mutex<EngineStatus>>, now: f64) {
        let position = self.scheduler.clock_position(now);
        let paused = matches!(self.scheduler.state(), State::Paused { .. });
        let (ended, failed) = terminal_flags(self.scheduler.state());
        let error = self.scheduler.failure().map(str::to_string);
        let damage = self.scheduler.damage().map(str::to_string);
        let silent_because = self.scheduler.audio_output().silent_because().map(str::to_string);
        let sink_name = self.scheduler.audio_output().sink.backend_name();
        let stats = self.scheduler.stats();
        let fps_sample = stats
            .last_presented_pts_ns
            .map(|nanos| nanos as f64 / 1e9)
            .unwrap_or(position);
        self.fps
            .observe(fps_sample, stats.delivered + stats.discarded);
        let estimated_vf_fps = self.fps.value();
        let audio_underruns = self.scheduler.audio_output().underruns();
        let (volume, muted) = (self.volume, self.muted);
        let tracks = track_list(&self.scheduler);
        let subtitle_text = self.scheduler.subtitle_text(now);
        update(state, |status| {
            status.hardware_decoder = self.scheduler.video_decoder().active_hardware();
            status.position = position;
            status.speed = self.scheduler.speed();
            status.paused = paused;
            status.ended = ended;
            status.failed = failed;
            status.error = error;
            status.damage = damage;
            status.silent_because = silent_because;
            status.audio_output = status.audio_output.map(|_| sink_name);
            status.decoded = stats.decoded;
            status.delivered = stats.delivered;
            status.dropped_late = stats.dropped_late;
            status.evicted = stats.evicted;
            status.missing = stats.missing;
            status.discarded = stats.discarded;
            status.flushed = stats.flushed;
            status.frames_pending = stats.frames_pending;
            status.steps = stats.steps;
            status.seek_completed_generation = stats.seek_completed_generation;
            status.seek_failed_generation = stats.seek_failed_generation;
            status.estimated_vf_fps = estimated_vf_fps;
            status.audio_underruns = audio_underruns;
            status.volume = volume;
            status.muted = muted;
            status.subtitle_text = subtitle_text;
            status.tracks = tracks;
        });
    }
}

fn track_list(scheduler: &EngineScheduler) -> Vec<TrackInfo> {
    let demux = scheduler.demux();
    let mut tracks = Vec::new();
    for (position, stream) in demux.audio_streams().iter().enumerate() {
        let info = demux.stream_info(*stream);
        let file = demux.sound_file(*stream);
        tracks.push(TrackInfo {
            id: position + 1,
            kind: TrackKind::Audio,
            src_id: stream + 1,
            codec: info
                .as_ref()
                .map(|info| info.codec_name.clone())
                .unwrap_or_else(|| "unknown".to_owned()),
            language: info.as_ref().and_then(|info| info.language.clone()),
            title: info.as_ref().and_then(|info| info.title.clone()),
            selected: *stream == demux.selected_audio(),
            default: info.is_some_and(|info| info.default),
            external: file.is_some(),
            sub_index: None,
        });
    }
    if let Some(stream) = demux.selected_video() {
        let codec = demux
            .session()
            .streams()
            .into_iter()
            .find(|candidate| candidate.index == stream)
            .map(|info| info.codec_name)
            .unwrap_or_else(|| "unknown".to_owned());
        tracks.push(TrackInfo {
            id: 1,
            kind: TrackKind::Video,
            src_id: stream + 1,
            codec,
            language: None,
            title: None,
            selected: true,
            default: true,
            external: false,
            sub_index: None,
        });
    }
    let mut sub_id = 0;
    let external_base = demux.stream_numbers() + 1;
    let mut external_order = 0;
    for stream in demux.sub_streams() {
        sub_id += 1;
        let info = demux.sub_info(*stream);
        let position = scheduler
            .subs()
            .iter()
            .position(|sub| sub.source().stream == Some(*stream));
        tracks.push(TrackInfo {
            id: sub_id,
            kind: TrackKind::Subtitle,
            src_id: stream + 1,
            codec: info
                .as_ref()
                .map(|info| info.codec_name.clone())
                .unwrap_or_else(|| "unknown".to_owned()),
            language: info.as_ref().and_then(|info| info.language.clone()),
            title: info.as_ref().and_then(|info| info.title.clone()),
            selected: position.is_some_and(|index| scheduler.selected_sub() == Some(index)),
            default: info.is_some_and(|info| info.default),
            external: false,
            sub_index: position,
        });
    }
    for (offset, sub) in scheduler.subs().iter().enumerate() {
        if sub.source().stream.is_some() {
            continue;
        }
        sub_id += 1;
        external_order += 1;
        tracks.push(TrackInfo {
            id: sub_id,
            kind: TrackKind::Subtitle,
            src_id: external_base + external_order,
            codec: crate::sub::SUBRIP_CODEC.to_owned(),
            language: sub.source().language.clone(),
            title: sub.source().title.clone(),
            selected: scheduler.selected_sub() == Some(offset),
            default: false,
            external: true,
            sub_index: Some(offset),
        });
    }
    tracks
}

fn lock<T>(shared: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn update(state: &Arc<Mutex<EngineStatus>>, apply: impl FnOnce(&mut EngineStatus)) {
    if let Ok(mut guard) = state.lock() {
        apply(&mut guard);
    }
}

struct PanicGuard {
    state: Arc<Mutex<EngineStatus>>,
    clean: bool,
}

impl Drop for PanicGuard {
    fn drop(&mut self) {
        if !self.clean {
            update(&self.state, |status| {
                status.error = Some("scheduler worker died".to_string());
                status.ended = true;
                status.failed = true;
            });
        }
    }
}

#[cfg(test)]
mod damage;

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::Duration as StdDuration;

    struct QueueSink {
        queued: u64,
    }

    impl AudioSink for QueueSink {
        fn write(&mut self, frames: &[f32]) -> Result<(), String> {
            self.queued += (frames.len() / 2) as u64;
            Ok(())
        }
        fn channels(&self) -> usize {
            2
        }
        fn rate(&self) -> u32 {
            48_000
        }
        fn queued_frames(&self) -> u64 {
            self.queued
        }
        fn pause(&mut self) -> Result<(), String> {
            Ok(())
        }
        fn resume(&mut self) -> Result<(), String> {
            Ok(())
        }
        fn flush(&mut self) -> Result<(), String> {
            self.queued = 0;
            Ok(())
        }
    }

    struct SampleSink(std::rc::Rc<std::cell::RefCell<Vec<f32>>>);

    impl AudioSink for SampleSink {
        fn write(&mut self, frames: &[f32]) -> Result<(), String> { self.0.borrow_mut().extend_from_slice(frames); Ok(()) }
        fn channels(&self) -> usize { 1 }
        fn rate(&self) -> u32 { 8000 }
        fn queued_frames(&self) -> u64 { 0 }
        fn pause(&mut self) -> Result<(), String> { Ok(()) }
        fn resume(&mut self) -> Result<(), String> { Ok(()) }
        fn flush(&mut self) -> Result<(), String> { Ok(()) }
    }

    #[test]
    fn engine_audio_forwards_both_resampled_spans_at_a_gap() {
        let info = StreamInfo {
            index: 0, kind: player_media::StreamKind::Audio, codec_name: "pcm_s16le".to_string(), profile: -99,
            width: 0, height: 0, sample_rate: 44_100, channels: 1, time_base: (1, 44_100),
            duration_seconds: None, extradata: Vec::new(), channel_mask: 0,
            attached: false, default: false, forced: false, language: None, title: None,
            ..Default::default()
        };
        let packet = |pts: f64, value: i16| Packet {
            stream: 0, kind: StreamKind::Audio, pts: Some(pts), pts_ticks: None, duration: Some(0.01),
            payload: (0..441).flat_map(|_| value.to_le_bytes()).collect(),
            part: None, trim: (0.0, 0.0),
        };
        let mut audio = EngineAudio::open(&info, 48_000, player_audio::mix::Layout::Mono).unwrap();
        audio.send(packet(1.0, 12_000)).unwrap();
        let first = audio.drain().unwrap();
        audio.send(packet(1.25, -12_000)).unwrap();
        let spans = audio.drain().unwrap();
        assert_eq!(spans.len(), 2);
        assert!((spans[0].pts - (first[0].pts + first[0].samples.len() as f64 / 48_000.0)).abs() < 1e-10);
        assert!(spans[0].samples.iter().all(|sample| *sample > 0.36));
        assert_eq!(spans[1].pts, 1.25);
        assert!(spans[1].samples.iter().all(|sample| *sample < -0.36));
    }

    #[test]
    fn output_speed_changes_device_duration_without_changing_pitch() {
        let input: Vec<f32> = (0..8000).map(|i| (2.0 * std::f32::consts::PI * 200.0 * i as f32 / 8000.0).sin()).collect();
        for speed in [0.5, 1.0, 2.0] {
            let samples = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let mut output = EngineOutput::new(Box::new(SampleSink(samples.clone())), &StartState::default());
            output.set_speed(speed).unwrap();
            for (index, chunk) in input.chunks(320).enumerate() {
                output.push(AudioChunk { pts: index as f64 * 0.04, stream: 0, channels: 1, rate: 8000, samples: chunk.to_vec() }).unwrap();
                while output.pump().unwrap() {}
            }
            while !output.drained() { output.finish().unwrap(); }
            let samples = samples.borrow();
            assert_eq!(samples.len(), (8000.0_f64 / speed).round() as usize);
            assert!((output.device_position() - 1.0 / speed).abs() < 0.0001);
            let body = &samples[samples.len()/4..samples.len()*3/4];
            let crossings = body.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
            let pitch = crossings as f64 * 8000.0 / body.len() as f64;
            assert!((pitch - 200.0).abs() < 5.0, "{speed}: {pitch} Hz");
        }
    }

    #[test]
    fn unavailable_hardware_request_decodes_and_reports_software_fallback() {
        let request = if cfg!(target_os = "macos") {
            player_media::HwRequest::VaApi
        } else {
            player_media::HwRequest::VideoToolbox
        };
        let engine = SchedulerEngine::load_null_video(&fixture("h264.mp4"), SinkKind::Null,
            StartState { hwdec: request, paused: true, ..StartState::default() }).unwrap();
        let status = poll_until(&engine, StdDuration::from_secs(5), |status| status.decoded > 0);
        assert!(!status.failed, "{:?}", status.error);
        assert!(status.decoded > 0);
        assert_eq!(status.hardware_decoder, Some(player_media::HwRequest::None));
    }

    #[test]
    fn flushing_queued_audio_keeps_the_device_position() {
        let mut output = EngineOutput::new(Box::new(QueueSink { queued: 0 }), &StartState::default());
        output
            .push(AudioChunk {
                pts: 0.0,
                stream: 0,
                channels: 2,
                rate: 48_000,
                samples: vec![0.0; 24_000 * 2],
            })
            .expect("chunk queues");
        assert!(output.device_position().abs() < 1e-9);
        AudioOutput::flush(&mut output);
        assert!(
            output.device_position().abs() < 1e-9,
            "flushing unplayed audio moved the device clock to {}",
            output.device_position()
        );
    }

    fn fixtures() -> PathBuf {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .expect("workspace root");
        let dir = root.join(".work/fixtures");
        assert!(
            dir.join("audio-wav.wav").is_file(),
            "run tests/fixtures/gen.sh first"
        );
        dir
    }

    #[test]
    fn a_command_during_a_wait_is_applied_without_waiting_it_out() {
        let engine = SchedulerEngine::load_null_video(
            &fixture("vfr.mkv"),
            SinkKind::Null,
            StartState::default(),
        )
        .expect("engine loads a video-only clip");
        let playing = poll_until(&engine, StdDuration::from_secs(10), |status| {
            status.steps > 4 && !status.paused && !status.ended
        });
        let steps_before = playing.steps;
        let issued = Instant::now();
        engine.set_paused(true);
        let paused = poll_until(&engine, StdDuration::from_secs(10), |status| status.paused);
        let observed = issued.elapsed();
        let bound = StdDuration::from_secs_f64(MAX_WAIT_SECONDS * 6.0);
        assert!(
            observed < bound,
            "the pause waited {observed:?} past the command"
        );
        assert!(
            paused.steps > steps_before,
            "the worker did not step after the command: {steps_before} -> {}",
            paused.steps
        );
    }

    #[test]
    fn terminal_flags_keep_failure_apart_from_a_clean_end() {
        assert_eq!(terminal_flags(State::Ended), (true, false));
        assert_eq!(terminal_flags(State::Error), (true, true));
        assert_eq!(terminal_flags(State::Playing), (false, false));
        assert_eq!(terminal_flags(State::Paused { resume: crate::state::PlayResume::Playing }), (false, false));
    }

    fn fixture(name: &str) -> String {
        fixtures().join(name).to_string_lossy().into_owned()
    }

    fn poll_until(engine: &SchedulerEngine, timeout: StdDuration, ready: impl Fn(&EngineStatus) -> bool) -> EngineStatus {
        let deadline = Instant::now() + timeout;
        loop {
            let _ = engine.drain_frames();
            let status = engine.snapshot();
            if ready(&status) {
                return status;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting: {status:?}"
            );
            thread::sleep(StdDuration::from_millis(5));
        }
    }

    fn media_fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../player-media/tests/fixtures").join(name)
    }

    #[test]
    fn the_sound_of_another_file_is_read_beside_the_film() {
        // Pictures and sound for four seconds, another film as long, and sound for two seconds.
        let sounds = ["chirp.mkv", "packed-sound.mkv"].map(media_fixture);
        let mut demux = EngineDemux::open_with(&media_fixture("chirp.mp4"), true, &sounds).unwrap();
        let [own, long, short] = demux.audio_streams().try_into().unwrap();
        assert_eq!(demux.selected_audio(), long);
        assert_eq!([own, long, short].map(|stream| demux.stream_info(stream).unwrap().index), [own, long, short]);
        let codec = |stream| demux.stream_info(stream).unwrap().codec_name;
        assert_eq!([own, long, short].map(codec), ["aac", "mp3", "vorbis"]);
        assert_eq!(demux.stream_info(long).unwrap().title.as_deref(), Some("chirp.mkv"));
        assert_eq!(demux.duration(), 4.0);

        // From the start, and then after a seek with each choice of the sound.
        for (choice, start, sound_end) in [
            (None, 0.0, 3.9), (Some(long), 2.0, 3.9), (Some(short), 1.0, 1.9), (Some(own), 1.0, 3.9), (Some(long), 0.0, 3.9),
            // The sound ends before this.
            (Some(short), 3.0, f64::NEG_INFINITY),
        ] {
            if let Some(stream) = choice {
                demux.select_audio(stream);
                demux.seek(start).unwrap();
            }
            let selected = demux.selected_audio();
            let mut firsts = [None; 2];
            let mut pictures = 0;
            let (mut picture, mut sound) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
            loop {
                let event = demux.read();
                if let DemuxEvent::Packet(packet) = &event {
                    let first = &mut firsts[usize::from(packet.kind == StreamKind::Audio)];
                    *first = first.or(packet.pts);
                }
                match event {
                    DemuxEvent::Packet(packet) if packet.kind == StreamKind::Video => {
                        pictures += 1;
                        picture = packet.pts.unwrap().max(picture);
                        // The sound for this time has been read, unless it ended.
                        assert!(pictures == 1 || sound > picture.min(sound_end) - 0.2, "{choice:?}: sound at {sound}, picture at {picture}");
                    }
                    DemuxEvent::Packet(packet) => {
                        assert_eq!(packet.stream, selected);
                        // The later sounds of a packed block have no time of their own.
                        sound = packet.pts.unwrap_or(sound);
                        assert!(pictures == 0 || picture > sound.min(3.9) - 0.4, "{choice:?}: sound at {sound}, picture at {picture}");
                    }
                    DemuxEvent::Eof => break,
                    other => panic!("{other:?}"),
                }
            }
            if let [Some(picture), Some(sound)] = firsts && sound_end > picture {
                assert!(sound <= picture + 0.05, "{choice:?}: the first picture at {picture}, and the first sound at {sound}");
            }
            assert!(pictures > 0 && picture > 3.8, "{choice:?}: {pictures} pictures up to {picture}");
            assert!(sound >= sound_end, "{choice:?}: sound up to {sound}");
        }
    }

    #[test]
    fn the_sound_of_another_file_starts_where_a_film_is_that_cannot_seek() {
        let film = std::env::temp_dir().join(format!("gone-{}.mp4", std::process::id()));
        std::fs::copy(media_fixture("chirp.mp4"), &film).unwrap();
        let mut demux = EngineDemux::open_with(&film, true, &[media_fixture("chirp.mkv")]).unwrap();
        let [own, other] = demux.audio_streams().try_into().unwrap();
        demux.select_audio(own);
        while !matches!(demux.read(), DemuxEvent::Eof) {}
        // Only a file that is still there can be read again from an earlier place.
        std::fs::remove_file(film).unwrap();
        demux.select_audio(other);
        assert!(demux.seek(3.0).is_err());
        let mut times = Vec::new();
        while let DemuxEvent::Packet(packet) = demux.read() {
            assert_eq!(packet.stream, other);
            times.push(packet.pts.unwrap());
        }
        assert!((2.8..=3.0).contains(&times[0]) && *times.last().unwrap() > 3.9, "{times:?}");
        // Without a new choice it stays where it is, as the film does.
        assert!(demux.seek(1.0).is_err());
        assert!(matches!(demux.read(), DemuxEvent::Eof));
    }

    #[test]
    fn a_film_goes_on_without_a_sound_file_that_cannot_be_read_any_more() {
        let mut demux = EngineDemux::open_with(&media_fixture("chirp.mp4"), true, &[media_fixture("chirp.mkv")]).unwrap();
        let (mut sounds, mut pictures, mut told) = (0, 0, Vec::new());
        loop {
            match demux.read() {
                DemuxEvent::Packet(packet) if packet.kind == StreamKind::Video => pictures += 1,
                DemuxEvent::Packet(_) => {
                    sounds += 1;
                    if sounds == 20 {
                        demux.sounds[0].reader.after_damage = Some(DemuxEvent::Error("the drive is gone".to_owned()));
                    }
                }
                DemuxEvent::Damaged(message) => told.push(message),
                DemuxEvent::Eof => break,
                DemuxEvent::Error(message) => panic!("{message}"),
            }
        }
        assert_eq!((sounds, told), (20, vec!["chirp.mkv: the drive is gone".to_owned()]));
        let mut alone = EngineDemux::open(media_fixture("chirp.mp4")).unwrap();
        let mut all = 0;
        loop {
            match alone.read() {
                DemuxEvent::Packet(packet) => all += usize::from(packet.kind == StreamKind::Video),
                _ => break,
            }
        }
        assert_eq!(pictures, all);
    }

    #[test]
    fn a_silent_film_plays_with_the_sound_of_another_file() {
        let film = media_fixture("geometry-rotated.mp4");
        let start = StartState { audio_files: vec![media_fixture("mp3.mp4")], ..StartState::default() };
        for load in [SchedulerEngine::load_null_video, SchedulerEngine::load_audio_only] {
            let engine = load(&film, SinkKind::Null, start.clone()).unwrap();
            let status = poll_until(&engine, StdDuration::from_secs(10), |status| status.ended);
            assert!(status.error.is_none(), "{status:?}");
            let sound = status.tracks.iter().find(|track| track.kind == TrackKind::Audio).unwrap();
            assert!(sound.external && sound.selected && sound.codec == "mp3", "{sound:?}");
        }
    }

    /// Keeps what is written, and counts how often it had run empty before or was told of an end.
    struct TapeSink {
        null: NullSink,
        tape: Arc<Mutex<(Vec<f32>, u32)>>,
    }

    impl AudioSink for TapeSink {
        fn write(&mut self, frames: &[f32]) -> Result<(), String> {
            let mut tape = self.tape.lock().unwrap();
            tape.1 += u32::from(!tape.0.is_empty() && self.null.queued_frames() == 0);
            tape.0.extend(frames);
            self.null.write(frames)
        }
        fn channels(&self) -> usize { self.null.channels() }
        fn rate(&self) -> u32 { self.null.rate() }
        fn queued_frames(&self) -> u64 { self.null.queued_frames() }
        fn pause(&mut self) -> Result<(), String> { self.null.pause() }
        fn resume(&mut self) -> Result<(), String> { self.null.resume() }
        fn flush(&mut self) -> Result<(), String> { self.null.flush() }
        fn finish(&mut self) -> Result<(), String> {
            self.tape.lock().unwrap().1 += 1;
            Ok(())
        }
    }

    /// A mono file with 16 bits.
    fn write_wav(name: &str, rate: u32, samples: &[i16]) -> PathBuf {
        let path = std::env::temp_dir().join(format!("{}-{name}.wav", std::process::id()));
        let size = samples.len() as u32 * 2;
        let mut bytes = [b"RIFF".as_slice(), &(36 + size).to_le_bytes(), b"WAVEfmt ", &16u32.to_le_bytes(), &[1, 0, 1, 0]].concat();
        bytes.extend([rate.to_le_bytes(), (rate * 2).to_le_bytes()].concat());
        bytes.extend([&[2, 0, 16, 0], b"data".as_slice(), &size.to_le_bytes()].concat());
        bytes.extend(samples.iter().flat_map(|sample| sample.to_le_bytes()));
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn the_next_song_follows_without_a_gap() {
        let music: Vec<i16> = (0..24_000).map(|at| (at * 7 % 30_000 + 1) as i16).collect();
        let (first, second) = (write_wav("first", 48_000, &music[..14_321]), write_wav("second", 48_000, &music[14_321..]));
        let (mut engine, setup, links) = SchedulerEngine::prepare(&first, SinkKind::Null, StartState::default(), VideoMode::Discard);
        let (ready, _is_ready) = mpsc::channel();
        engine.follow_with(&second, SinkKind::Null, StartState::default());
        let ending = thread::spawn(move || {
            let (path, engine) = loop {
                if engine.snapshot().is_followed {
                    break engine.into_follower().expect("a file follows");
                }
                thread::sleep(StdDuration::from_millis(2));
            };
            let status = poll_until(&engine, StdDuration::from_secs(5), |status| status.ended);
            (path, status)
        });
        let demux = EngineDemux::open(&first).unwrap();
        let (info, form) = sound_form(&demux, demux.selected_audio_stream().unwrap()).unwrap();
        let tape = Arc::new(Mutex::new((Vec::new(), 0)));
        let sink = Box::new(TapeSink { null: NullSink::new(1, 48_000), tape: tape.clone() });
        let audio = EngineAudio::open(&info, 48_000, form.0).unwrap();
        let follow = Some(Follow { demux, audio, sink, form });
        let (next, follow) = run_worker((setup, links, Announce::Ready(ready)), follow).expect("the second file follows");
        assert_eq!(tape.lock().unwrap().1, 0, "the device was told of an end");
        assert!(run_worker(next, follow).is_none());
        let (path, status) = ending.join().unwrap();
        assert_eq!(path, second);
        assert!((status.position - 9_679.0 / 48_000.0).abs() < 0.02, "the second file ends at {}", status.position);
        let tape = tape.lock().unwrap();
        assert_eq!(tape.0.len(), music.len());
        assert!(tape.0.iter().zip(&music).all(|(heard, sample)| (heard * 32_768.0 - f32::from(*sample)).abs() < 0.01));
        for path in [first, second] {
            std::fs::remove_file(path).unwrap();
        }
    }

    /// The sound of a film that is played from the start, and from `seek` on once it runs.
    fn heard(film: &Path, seek: Option<f64>) -> Vec<f32> {
        let (ready, _is_ready) = mpsc::channel();
        let (engine, setup, links) = SchedulerEngine::prepare(film, SinkKind::Null, StartState::default(), VideoMode::Discard);
        let demux = EngineDemux::open(film).unwrap();
        let (info, form) = sound_form(&demux, demux.selected_audio_stream().unwrap()).unwrap();
        let audio = EngineAudio::open(&info, 48_000, form.0).unwrap();
        let tape = Arc::new(Mutex::new((Vec::new(), 0)));
        let sink = Box::new(TapeSink { null: NullSink::new(1, 48_000), tape: tape.clone() });
        let person = thread::spawn(move || {
            if let Some(seek) = seek {
                poll_until(&engine, StdDuration::from_secs(5), |status| status.position > 0.2);
                engine.seek(seek, SeekPrecision::Exact);
            }
            poll_until(&engine, StdDuration::from_secs(10), |status| status.ended)
        });
        assert!(run_worker((setup, links, Announce::Ready(ready)), Some(Follow { demux, audio, sink, form })).is_none());
        let status = person.join().unwrap();
        assert!(status.error.is_none() && status.damage.is_none(), "{status:?}");
        std::mem::take(&mut tape.lock().unwrap().0)
    }

    /// The pictures of two of these are 0.8 s behind their sound in the file, so a keyframe comes after the sound for it.
    #[test]
    fn the_sound_after_a_seek_is_whole() {
        let films = ["chirp.mkv", "late-picture.mkv", "late-picture-no-index.mkv"];
        let runs = films.map(|film| [None, Some(0.0), Some(1.1), Some(2.2)].map(|seek| (film, seek)));
        let runs: Vec<_> = runs.into_iter().flatten().map(|(film, seek)| (film, seek, thread::spawn(move || heard(&media_fixture(film), seek)))).collect();
        let runs: Vec<_> = runs.into_iter().map(|(film, seek, run)| (film, seek, run.join().unwrap())).collect();
        let whole = &runs[0].2;
        for (film, seek, tape) in &runs {
            // The times in an MKV are rounded to 1 ms, so a seek can be off by that.
            let from = seek.map_or(0, |seek| (seek * 48_000.0).round() as usize + 48);
            let (end, tail) = (&whole[from..], &tape[tape.len().saturating_sub(whole.len() - from)..]);
            assert_eq!(tail.len(), end.len(), "{film} {seek:?}");
            let worst = tail.iter().zip(end).map(|(heard, sound)| (heard - sound).abs()).fold(0.0, f32::max);
            // An MP3 packet can need the ones before it, so the first ones after a seek are not exact.
            assert!(worst < 0.02, "{film} {seek:?}: the sound differs by {worst}");
        }
    }

    /// Where a file is about to follow another one.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub(super) enum HandOver {
        /// The file that follows is open.
        Opened,
        /// Nothing can hold it back now, but nobody knows of it yet.
        Decided,
    }

    type Interruption = (HandOver, Box<dyn FnOnce()>);

    thread_local! {
        static INTERRUPTION: std::cell::RefCell<Option<Interruption>> = const { std::cell::RefCell::new(None) };
    }

    /// Lets a test act right then, in the thread of the worker.
    pub(super) fn during_hand_over(at: HandOver) {
        let interruption = INTERRUPTION.with_borrow_mut(|next| next.take_if(|(when, _)| *when == at));
        if let Some((_, act)) = interruption {
            act();
        }
    }

    /// The part of the player that asks for the files.
    struct Person {
        engine: Option<SchedulerEngine>,
        start: StartState,
        next: Option<PathBuf>,
        is_paused: bool,
    }

    impl Person {
        fn ask_for_next(&mut self) {
            let Some(engine) = &mut self.engine else { return };
            match self.next.as_ref().filter(|_| !self.is_paused) {
                Some(next) => engine.follow_with(next, SinkKind::Null, self.start.clone()),
                None => engine.unfollow(),
            }
        }

        fn tell_all(&self) {
            let Some(engine) = &self.engine else { return };
            engine.set_volume(self.start.volume);
            engine.set_muted(self.start.muted);
            engine.set_paused(self.is_paused);
        }
    }

    /// Plays a file that another one is to follow. When that is about to happen, `act` is done. Gives the file that did
    /// follow, and what it was like at first and at its end.
    fn interrupted(files: &[PathBuf; 3], at: HandOver, act: fn(&mut Person, &PathBuf)) -> Option<(PathBuf, EngineStatus, EngineStatus)> {
        let (mut engine, setup, links) = SchedulerEngine::prepare(&files[0], SinkKind::Null, StartState::default(), VideoMode::AudioOnly);
        engine.follow_with(&files[1], SinkKind::Null, StartState::default());
        let person = Person { engine: Some(engine), start: StartState::default(), next: Some(files[1].clone()), is_paused: false };
        let shared = Arc::new(Mutex::new(person));
        let (ready, _is_ready) = mpsc::channel();
        let (over, is_over) = mpsc::channel();
        let (acting, third) = (shared.clone(), files[2].clone());
        let mut person = shared.lock().unwrap();
        let worker = thread::spawn(move || {
            let act = move || {
                let mut person = acting.lock().unwrap();
                act(&mut person, &third);
                person.ask_for_next();
            };
            INTERRUPTION.set(Some((at, Box::new(act))));
            work((setup, links, Announce::Ready(ready)));
            assert!(INTERRUPTION.take().is_none(), "nothing followed");
            over.send(()).unwrap();
        });
        person.engine.as_mut().unwrap().worker = Some(worker);
        drop(person);
        let wait = |what: &str, is_there: &dyn Fn(&EngineStatus) -> bool| {
            let deadline = Instant::now() + StdDuration::from_secs(5);
            loop {
                let mut person = shared.lock().unwrap();
                let status = person.engine.as_ref()?.snapshot();
                if is_there(&status) {
                    return Some(status);
                }
                assert!(Instant::now() < deadline, "{what}: {status:?}");
                if status.paused && person.is_paused {
                    // It was in time for the first file, whose end is still in the device. The person goes on.
                    assert!(status.position > 0.0, "{status:?}");
                    person.is_paused = false;
                    person.tell_all();
                }
                person.ask_for_next();
                drop(person);
                thread::sleep(StdDuration::from_millis(1));
            }
        };
        let followed = wait("the first file ends", &|status| status.ended).and_then(|status| {
            let mut person = shared.lock().unwrap();
            let next = person.engine.take().unwrap().into_follower();
            assert_eq!(next.is_some(), status.is_followed);
            let (path, engine) = next?;
            person.engine = Some(engine).filter(|_| person.next.as_ref() == Some(&path));
            person.next = None;
            person.tell_all();
            let is_paused = person.is_paused;
            drop(person);
            let Some(first) = wait("the second file is as asked for", &|status| status.paused == is_paused && status.seek_generation == 0) else {
                return Some((path, EngineStatus::default(), EngineStatus::default()));
            };
            thread::sleep(StdDuration::from_millis(20));
            {
                let mut person = shared.lock().unwrap();
                assert!(!is_paused || person.engine.as_ref().unwrap().snapshot().position < 0.1);
                person.is_paused = false;
                person.tell_all();
            }
            let last = wait("the second file ends", &|status| status.ended).unwrap();
            Some((path, first, last))
        });
        shared.lock().unwrap().engine = None;
        is_over.recv_timeout(StdDuration::from_secs(5)).expect("the worker ends");
        followed
    }

    #[test]
    fn what_is_asked_for_while_a_file_is_about_to_follow_holds() {
        let files = ["asked-1", "asked-2", "asked-3"].map(|name| write_wav(name, 48_000, &[9; 9_600]));
        let [_, second, third] = files.clone();
        let run = |at, act: fn(&mut Person, &PathBuf)| interrupted(&files, at, act);
        for at in [HandOver::Opened, HandOver::Decided] {
            let changed = run(at, |person, _| {
                (person.start.volume, person.start.muted) = (0.5, true);
                person.tell_all();
            });
            let (path, _, last) = changed.expect("a file follows");
            assert!(path == second && last.volume == 0.5 && last.muted && (last.position - 0.2).abs() < 0.02, "{at:?}: {last:?}");

            let paused = run(at, |person, _| {
                person.is_paused = true;
                person.tell_all();
            });
            let (path, first, last) = paused.expect("a file follows");
            assert!(path == second && first.paused == (at == HandOver::Decided) && !last.paused, "{at:?}: {first:?}, {last:?}");

            let sought = run(at, |person, _| person.engine.as_ref().unwrap().seek(0.05, SeekPrecision::Exact));
            assert!(sought.is_some_and(|(path, ..)| path == second), "{at:?}");

            // Once it is decided, the file that follows isn't the one that was asked for last, so that is opened anew.
            let other = run(at, |person, third| person.next = Some(third.clone()));
            assert_eq!(other.map(|(path, ..)| path), Some(if at == HandOver::Opened { &third } else { &second }).cloned(), "{at:?}");
            let none = run(at, |person, _| person.next = None);
            assert_eq!(none.map(|(path, ..)| path), Some(&second).filter(|_| at == HandOver::Decided).cloned(), "{at:?}");

            let closed = run(at, |person, _| {
                // It waits for the worker, which is here.
                let engine = person.engine.take();
                thread::spawn(move || drop(engine));
                thread::sleep(StdDuration::from_millis(50));
            });
            assert!(closed.is_none(), "{at:?}");
        }
        for path in files {
            std::fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn a_file_of_another_form_does_not_follow() {
        let (first, other_rate) = (write_wav("form", 48_000, &[9; 9_600]), write_wav("rate", 44_100, &[9; 9_600]));
        for next in [&other_rate, &PathBuf::from(fixture("h264.mp4")), &PathBuf::from("/nothing.wav")] {
            let mut engine = SchedulerEngine::load_audio_only(&first, SinkKind::Null, StartState::default()).unwrap();
            engine.follow_with(next, SinkKind::Null, StartState::default());
            let status = poll_until(&engine, StdDuration::from_secs(5), |status| status.ended);
            assert!(!status.is_followed && !status.failed, "{next:?}");
            assert!((status.position - 0.2).abs() < 0.02, "{next:?}: the file ends at {}", status.position);
            assert!(engine.into_follower().is_none());
        }
        // One that isn't wanted any more doesn't either, and a seek back from the end still works.
        let mut engine = SchedulerEngine::load_audio_only(&first, SinkKind::Null, StartState::default()).unwrap();
        engine.follow_with(&first, SinkKind::Null, StartState::default());
        engine.unfollow();
        assert!(!poll_until(&engine, StdDuration::from_secs(5), |status| status.ended).is_followed);
        engine.seek(0.1, SeekPrecision::Exact);
        assert!(!poll_until(&engine, StdDuration::from_secs(5), |status| !status.ended).failed);
        for path in [first, other_rate] {
            std::fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn plays_to_end_with_null_sink() {
        let engine = SchedulerEngine::load(&fixture("audio-wav.wav"), SinkKind::Null, StartState::default()).expect("engine loads");
        let status = poll_until(&engine, StdDuration::from_secs(10), |status| status.ended);
        assert!(status.error.is_none(), "unexpected error: {:?}", status.error);
        assert!((2.5..3.6).contains(&status.position), "position {}", status.position);
        assert!(status.duration > 0.0);
    }

    #[test]
    fn start_state_applies_before_any_audio_plays() {
        let start = StartState {
            volume: 0.25,
            muted: true,
            paused: true,
            ..StartState::default()
        };
        let engine = SchedulerEngine::load(&fixture("audio-wav.wav"), SinkKind::Null, start.clone())
            .expect("engine loads");
        let first = engine.snapshot();
        assert!(first.paused && first.muted, "start state is visible at once: {first:?}");
        assert!((first.volume - 0.25).abs() < 1e-6);
        std::thread::sleep(StdDuration::from_millis(300));
        let later = engine.snapshot();
        assert!(later.paused, "engine left the paused start");
        assert!(later.position < 0.01, "paused start advanced to {}", later.position);

        let video = SchedulerEngine::load(&fixture("h264.mp4"), SinkKind::Null, start)
            .expect("video engine loads");
        let shown = poll_until(&video, StdDuration::from_secs(5), |status| status.delivered > 0);
        assert!(shown.paused && shown.position < 0.05, "paused start shows the first frame: {shown:?}");
    }

    #[test]
    fn audio_only_load_plays_video_files_without_presenting() {
        let engine = SchedulerEngine::load_audio_only(&fixture("h264.mp4"), SinkKind::Null, StartState::default())
            .expect("engine loads video audio");
        let status = poll_until(&engine, StdDuration::from_secs(15), |status| status.ended);
        assert!(status.error.is_none(), "unexpected error: {:?}", status.error);
        assert!(status.duration > 0.0);
        assert_eq!(status.delivered, 0, "audio-only load delivered video");
        assert!(status.position > 2.0, "position {}", status.position);
    }

    #[test]
    fn pause_freezes_position() {
        let engine = SchedulerEngine::load(&fixture("audio-flac.flac"), SinkKind::Null, StartState::default()).expect("engine loads");
        engine.set_paused(true);
        thread::sleep(StdDuration::from_millis(100));
        let frozen = engine.snapshot();
        assert!(frozen.paused);
        let first = frozen.position;
        thread::sleep(StdDuration::from_millis(100));
        let second = engine.snapshot().position;
        assert_eq!(first, second);
        engine.set_paused(false);
        let status = poll_until(&engine, StdDuration::from_secs(10), |status| status.ended);
        assert!(status.position > first);
    }

    #[test]
    fn seek_moves_position() {
        let engine = SchedulerEngine::load(&fixture("audio-mp3.mp3"), SinkKind::Null, StartState::default()).expect("engine loads");
        engine.set_paused(true);
        engine.seek(2.0, SeekPrecision::Exact);
        let status = poll_until(&engine, StdDuration::from_secs(10), |status| {
            (status.position - 2.0).abs() < 0.05
        });
        assert!(status.paused);
    }

    #[test]
    #[cfg_attr(
        target_os = "linux",
        ignore = "static-pie test binaries cannot call the container Vulkan loader; run with RUSTFLAGS=\"-C target-feature=-crt-static\""
    )]
    fn seek_video_while_paused_lands_exactly() {
        let engine =
            SchedulerEngine::load(&fixture("h264.mp4"), SinkKind::Null, StartState::default()).expect("engine loads video");
        engine.set_paused(true);
        let paused = poll_until(&engine, StdDuration::from_secs(10), |status| status.paused);
        assert!(paused.paused);
        engine.seek(1.0, SeekPrecision::Exact);
        let deadline = Instant::now() + StdDuration::from_secs(10);
        let mut frames = Vec::new();
        let status = loop {
            frames.extend(engine.drain_frames());
            let status = engine.snapshot();
            if (status.position - 1.0).abs() < 0.05 && !frames.is_empty() {
                break status;
            }
            assert!(Instant::now() < deadline, "timed out waiting: {status:?}");
            thread::sleep(StdDuration::from_millis(5));
        };
        assert!(status.error.is_none(), "unexpected error: {:?}", status.error);
        assert!(!status.ended, "engine ended early: {status:?}");
        assert!((status.position - 1.0).abs() < 0.05);
        let frame = frames.last().expect("paused seek presented a frame");
        assert!(
            (frame.pts - 1.0).abs() < 0.15,
            "paused seek presented frame {}",
            frame.pts
        );
    }

    fn pause_and_seek(engine: &SchedulerEngine, seconds: f64) {
        engine.set_paused(true);
        poll_until(engine, StdDuration::from_secs(10), |status| status.paused);
        engine.seek(seconds, SeekPrecision::Exact);
        poll_until(engine, StdDuration::from_secs(10), |status| {
            (status.position - seconds).abs() < 0.05
        });
    }

    fn subtitle_at(engine: &SchedulerEngine, seconds: f64) -> String {
        pause_and_seek(engine, seconds);
        engine.snapshot().subtitle_text
    }

    fn wait_for_subtitle(engine: &SchedulerEngine, expected: &str) {
        poll_until(engine, StdDuration::from_secs(10), |status| status.subtitle_text == expected);
    }

    #[test]
    fn external_srt_cues_follow_selection_visibility_and_seeks() {
        let engine =
            SchedulerEngine::load(&fixture("audio-wav.wav"), SinkKind::Null, StartState::default()).expect("engine loads");
        pause_and_seek(&engine, 0.0);
        engine.add_sub(&fixture("external.srt")).expect("srt loads");
        let status = poll_until(&engine, StdDuration::from_secs(5), |status| {
            status.tracks.iter().any(|track| track.kind == TrackKind::Subtitle)
        });
        let sub = status
            .tracks
            .iter()
            .find(|track| track.kind == TrackKind::Subtitle)
            .expect("sub track listed");
        assert_eq!(sub.codec, "subrip");
        assert!(sub.selected, "added subs auto-select");
        assert_eq!(sub.sub_index, Some(0));
        assert_eq!(subtitle_at(&engine, 0.6), "Hello from SubRip.");
        assert_eq!(subtitle_at(&engine, 2.9), "");
        assert_eq!(subtitle_at(&engine, 1.7), "Second cue.");
        engine.select_sub(None);
        wait_for_subtitle(&engine, "");
        engine.select_sub(Some(0));
        wait_for_subtitle(&engine, "Second cue.");
        engine.set_sub_visible(false);
        wait_for_subtitle(&engine, "");
        engine.set_sub_visible(true);
        assert_eq!(subtitle_at(&engine, 0.6), "Hello from SubRip.");
        assert!(!engine.snapshot().ended);
    }

    #[test]
    fn subtitle_files_other_than_srt_are_rejected() {
        let engine =
            SchedulerEngine::load(&fixture("audio-wav.wav"), SinkKind::Null, StartState::default()).expect("engine loads");
        for file in ["external.ass", "external.vtt", "audio-wav.wav"] {
            let error = engine.add_sub(&fixture(file)).expect_err(file);
            assert!(error.contains("only SubRip"), "{file}: {error}");
        }
        assert!(engine.snapshot().tracks.iter().all(|track| track.kind != TrackKind::Subtitle));
    }

    #[test]
    fn embedded_subs_prime_on_a_paused_seek_before_playback() {
        let engine = SchedulerEngine::load_null_video(&fixture("h264-embedded-srt.mkv"), SinkKind::Null, StartState::default())
            .expect("engine loads video with subs");
        engine.set_paused(true);
        poll_until(&engine, StdDuration::from_secs(10), |status| status.paused);
        engine.select_sub(Some(0));
        poll_until(&engine, StdDuration::from_secs(10), |status| {
            status.tracks.iter().any(|track| track.kind == TrackKind::Subtitle && track.selected)
        });
        let text = subtitle_at(&engine, 1.0);
        assert!(engine.snapshot().error.is_none());
        assert_eq!(text, "Hello from SubRip.");
    }

    #[test]
    fn embedded_subs_show_at_cue_time() {
        let engine = SchedulerEngine::load_null_video(&fixture("h264-embedded-srt.mkv"), SinkKind::Null, StartState::default())
            .expect("engine loads video with subs");
        engine.select_sub(Some(0));
        poll_until(&engine, StdDuration::from_secs(30), |status| status.ended);
        let status = engine.snapshot();
        let sub = status
            .tracks
            .iter()
            .find(|track| track.kind == TrackKind::Subtitle)
            .expect("embedded sub listed");
        assert_eq!(sub.codec, "subrip");
        assert!(sub.selected, "embedded subs auto-select");
        assert_eq!(subtitle_at(&engine, 0.6), "Hello from SubRip.");
        assert_eq!(subtitle_at(&engine, 2.81), "");
        assert_eq!(subtitle_at(&engine, 1.8), "Second cue.");
    }

    /// The cues last from 0.2 to 1.5 s and from 1.6 to 2.8 s.
    #[test]
    fn embedded_subs_follow_playback_and_a_seek_during_it() {
        let start = StartState { paused: true, ..StartState::default() };
        let engine = SchedulerEngine::load_null_video(&fixture("h264-embedded-srt.mkv"), SinkKind::Null, start)
            .expect("engine loads video with subs");
        engine.select_sub(Some(0));
        poll_until(&engine, StdDuration::from_secs(10), |status| {
            status.tracks.iter().any(|track| track.kind == TrackKind::Subtitle && track.selected)
        });
        // Plays until `ready`, and returns the cues that were shown, in order.
        let play = |ready: &dyn Fn(&EngineStatus) -> bool| {
            let shown = std::cell::RefCell::new(Vec::<String>::new());
            poll_until(&engine, StdDuration::from_secs(10), |status| {
                let at = status.position;
                let due = if (0.2..1.5).contains(&at) {
                    "Hello from SubRip."
                } else if (1.6..2.8).contains(&at) {
                    "Second cue."
                } else {
                    ""
                };
                let is_near_a_change = [0.2, 1.5, 1.6, 2.8].iter().any(|change| (at - change).abs() < 0.002);
                assert!(is_near_a_change || status.subtitle_text == due, "at {at}: {:?}", status.subtitle_text);
                let mut shown = shown.borrow_mut();
                if !status.subtitle_text.is_empty() && shown.last() != Some(&status.subtitle_text) {
                    shown.push(status.subtitle_text.clone());
                }
                ready(status)
            });
            shown.into_inner()
        };
        engine.set_paused(false);
        assert_eq!(play(&|status| status.position > 1.8), ["Hello from SubRip.", "Second cue."]);
        engine.seek(0.7, SeekPrecision::Exact);
        poll_until(&engine, StdDuration::from_secs(10), |status| {
            status.seek_generation == 1 && status.seek_completed_generation == 1
        });
        assert_eq!(play(&|status| status.ended), ["Hello from SubRip.", "Second cue."]);
    }

    #[test]
    fn embedded_subtitles_in_other_formats_are_listed_but_not_selectable() {
        let engine = SchedulerEngine::load(&fixture("h264-movtext.mp4"), SinkKind::Null, StartState::default())
            .expect("engine loads video with movtext");
        let status = poll_until(&engine, StdDuration::from_secs(10), |status| {
            status.tracks.iter().any(|track| track.kind == TrackKind::Subtitle)
        });
        let sub = status
            .tracks
            .iter()
            .find(|track| track.kind == TrackKind::Subtitle)
            .expect("movtext listed");
        assert_eq!(sub.codec, "mov_text");
        assert_eq!(sub.sub_index, None);
        assert!(!sub.selected);
    }

    #[test]
    fn seek_after_end_restarts() {
        let engine = SchedulerEngine::load(&fixture("audio-mono.wav"), SinkKind::Null, StartState::default()).expect("engine loads");
        poll_until(&engine, StdDuration::from_secs(10), |status| status.ended);
        engine.seek(0.0, SeekPrecision::Exact);
        let status = poll_until(&engine, StdDuration::from_secs(10), |status| {
            !status.ended && status.position > 0.5
        });
        assert!(status.error.is_none());
    }

    #[test]
    #[cfg_attr(
        target_os = "linux",
        ignore = "static-pie test binaries cannot call the container Vulkan loader; run with RUSTFLAGS=\"-C target-feature=-crt-static\""
    )]
    fn plays_video_through_renderer() {
        let engine =
            SchedulerEngine::load(&fixture("h264.mp4"), SinkKind::Null, StartState::default()).expect("engine loads video");
        let deadline = Instant::now() + StdDuration::from_secs(30);
        let mut frames = Vec::new();
        let status = loop {
            frames.extend(engine.drain_frames());
            let status = engine.snapshot();
            if status.ended || status.error.is_some() {
                break status;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting: {status:?}"
            );
            thread::sleep(StdDuration::from_millis(5));
        };
        frames.extend(engine.drain_frames());
        assert!(status.error.is_none(), "unexpected error: {:?}", status.error);
        assert_eq!(
            (status.video_width, status.video_height),
            (320, 240),
            "status carries the selected video dims"
        );
        assert_eq!(status.video_output, Some("gpu-next"));
        assert_eq!(status.audio_output, Some("null"));
        assert!(status.delivered > 0, "no frames delivered");
        assert!(
            frames.len() > 24,
            "only {} frames delivered; delivered {} dropped {} at pos {}",
            frames.len(),
            status.delivered,
            status.dropped_late,
            status.position
        );
        for frame in &frames {
            assert_eq!((frame.width, frame.height), (320, 240));
            let planes = frame.planes().expect("planes derive");
            assert_eq!(planes.len(), 3, "yuv420p frames carry three planes");
            assert_eq!((planes[0].width, planes[0].height), (320, 240));
            assert_eq!((planes[1].width, planes[1].height), (160, 120));
            assert_eq!((planes[2].width, planes[2].height), (160, 120));
        }
        let varied = frames.iter().any(|frame| {
            let planes = frame.planes().expect("planes derive");
            let (min, max) = planes[0]
                .data
                .iter()
                .fold((255u8, 0u8), |(lo, hi), &b| (lo.min(b), hi.max(b)));
            max - min > 16
        });
        assert!(varied, "frames carry no picture");
        assert_eq!(
            status.delivered as usize,
            frames.len(),
            "every delivered frame is drained exactly once"
        );
    }

    #[test]
    fn a_null_output_is_named_and_the_frame_rate_is_measured() {
        let engine = SchedulerEngine::load_null_video(
            &fixture("h264.mp4"),
            SinkKind::Null,
            StartState::default(),
        )
        .expect("engine loads");
        let named = poll_until(&engine, StdDuration::from_secs(5), |status| {
            status.video_output.is_some() && status.audio_output.is_some()
        });
        assert_eq!(named.video_output, Some("null"));
        assert_eq!(named.audio_output, Some("null"));
        let measured = poll_until(&engine, StdDuration::from_secs(10), |status| {
            status.position >= 1.0 && status.estimated_vf_fps.is_some()
        });
        let fps = measured.estimated_vf_fps.expect("frame rate measured");
        assert!(
            (fps - 24.0).abs() <= 1.2,
            "estimated frame rate {fps} is not within 5% of 24"
        );
        assert_eq!(measured.audio_underruns, 0, "the null sink has no underruns");
    }

    /// Both files hold 180 frames at 60 fps. The audio of one ends after 0.5 s. The audio of the other is missing from
    /// 0.5 to 2 s. Either way more frames follow than the video decoder keeps.
    #[test]
    fn video_plays_in_full_when_its_audio_ends_early_or_has_a_gap() {
        for name in ["short-audio.mkv", "audio-gap.mkv"] {
            let engine = SchedulerEngine::load_null_video(&fixture(name), SinkKind::Null, StartState::default()).expect("engine loads");
            let started = Instant::now();
            let status = poll_until(&engine, StdDuration::from_secs(10), |status| status.ended);
            let took = started.elapsed().as_secs_f64();
            assert!(status.error.is_none(), "{name}: {status:?}");
            assert_eq!((status.evicted, status.missing), (0, 0), "{name}: {status:?}");
            assert_eq!(status.discarded + status.dropped_late, 180, "{name}: {status:?}");
            assert!((2.8..4.0).contains(&took), "{name} lasts 3 s and played for {took} s: {status:?}");
        }
    }

    /// Two pictures of a second each, without sound.
    #[test]
    fn the_last_picture_stays_for_its_time() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../player-media/tests/fixtures/slides.mp4");
        let engine = SchedulerEngine::load_null_video(path, SinkKind::Null, StartState::default()).expect("engine loads");
        let started = Instant::now();
        let status = poll_until(&engine, StdDuration::from_secs(10), |status| status.ended);
        let took = started.elapsed().as_secs_f64();
        assert!(status.error.is_none(), "{status:?}");
        assert!((1.9..3.0).contains(&took), "two seconds played for {took} s: {status:?}");
    }

    /// The video ends after 24 frames, and the sound plays for 7 s more. The decoder holds back the last frames.
    #[test]
    fn the_last_frames_show_in_time_when_the_sound_runs_on() {
        let engine = SchedulerEngine::load_null_video(&fixture("short-video.mkv"), SinkKind::Null, StartState::default()).expect("engine loads");
        let status = poll_until(&engine, StdDuration::from_secs(10), |status| status.position >= 1.2);
        assert!(status.error.is_none() && !status.ended, "{status:?}");
        assert_eq!((status.evicted, status.missing), (0, 0), "{status:?}");
        assert_eq!(status.discarded + status.dropped_late, 24, "{status:?}");
        assert!(status.dropped_late <= 4, "{status:?}");
    }

    /// A null output that counts the frames that carry sound.
    struct ListeningSink {
        null: NullSink,
        sound: std::rc::Rc<std::cell::Cell<u64>>,
    }

    impl AudioSink for ListeningSink {
        fn write(&mut self, frames: &[f32]) -> Result<(), String> {
            if frames.iter().any(|sample| sample.abs() > 0.01) {
                self.sound.set(self.sound.get() + (frames.len() / self.null.channels()) as u64);
            }
            self.null.write(frames)
        }
        fn channels(&self) -> usize {
            self.null.channels()
        }
        fn rate(&self) -> u32 {
            self.null.rate()
        }
        fn queued_frames(&self) -> u64 {
            self.null.queued_frames()
        }
        fn pause(&mut self) -> Result<(), String> {
            self.null.pause()
        }
        fn resume(&mut self) -> Result<(), String> {
            self.null.resume()
        }
        fn flush(&mut self) -> Result<(), String> {
            self.null.flush()
        }
    }

    #[test]
    fn sound_comes_back_in_time_after_a_gap() {
        let demux = EngineDemux::open(&fixture("audio-gap.mkv")).expect("file opens");
        let info = demux.stream_info(demux.selected_audio_stream().expect("audio stream")).expect("audio format");
        let rate = info.sample_rate as u32;
        let audio = EngineAudio::open(&info, rate, player_audio::mix::Layout::Stereo).expect("audio decoder");
        let sound = std::rc::Rc::new(std::cell::Cell::new(0));
        let output = EngineOutput::new(Box::new(ListeningSink { null: NullSink::new(2, rate), sound: sound.clone() }), &StartState::default());
        let stream = demux.selected_video().expect("video stream");
        let (video, _) = EngineVideo::open(demux.session(), stream, player_media::HwRequest::None).expect("video decoder");
        let (frames_tx, _frames_rx) = mpsc::sync_channel(PRESENTED_CHANNEL_DEPTH);
        let video_out = EngineVideoOutput::null(video.shared(), frames_tx);
        let mut scheduler = EngineScheduler::new(demux, audio, video, output, video_out);
        scheduler.enable_video_preroll();
        scheduler.open();
        // The time in the file up to which audio was queued when a step wrote sound, and how much sound that was.
        let mut written: Vec<(f64, f64)> = Vec::new();
        let start = Instant::now();
        while !parked(scheduler.state()) {
            let now = start.elapsed().as_secs_f64();
            assert!(now < 10.0, "playback never ended: {:?}", scheduler.stats());
            let before = sound.get();
            scheduler.step(now);
            if sound.get() > before {
                let queued_to = scheduler.clock_position(now) + scheduler.audio_output().queued_seconds();
                written.push((queued_to, seconds(sound.get() - before, rate)));
            }
            let wait = scheduler.next_wakeup(start.elapsed().as_secs_f64()).unwrap_or(MAX_WAIT_SECONDS);
            thread::sleep(Duration::from_secs_f64(wait.clamp(0.0, STATUS_PUBLISH_INTERVAL)));
        }
        assert_eq!(scheduler.state(), State::Ended, "{:?}", scheduler.failure());
        let heard = |from: f64, to: f64| -> f64 {
            written.iter().filter(|(at, _)| (from..to).contains(at)).map(|(_, seconds)| seconds).sum()
        };
        assert!((heard(0.0, 0.7) - 0.5).abs() < 0.1, "{written:?}");
        assert_eq!(heard(0.7, 1.9), 0.0, "{written:?}");
        assert!((heard(1.9, 3.2) - 1.0).abs() < 0.1, "{written:?}");
    }

    /// The last frame of these 24 fps files starts at 2.958 s, so the seek lands on it.
    #[test]
    fn a_paused_seek_to_the_last_frame_shows_it() {
        for name in ["h264.mp4", "hevc.mkv"] {
            let start = StartState { paused: true, ..StartState::default() };
            let engine = SchedulerEngine::load_null_video(&fixture(name), SinkKind::Null, start).expect("engine loads");
            let before = poll_until(&engine, StdDuration::from_secs(10), |status| status.discarded > 0);
            engine.seek(2.97, SeekPrecision::Exact);
            let after = poll_until(&engine, StdDuration::from_secs(10), |status| {
                status.seek_generation > before.seek_generation && status.seek_completed_generation == status.seek_generation
            });
            assert!(after.error.is_none() && after.paused, "{name}: {after:?}");
            assert_eq!(after.discarded, before.discarded + 1, "{name}: {after:?}");
        }
    }

    #[test]
    fn a_film_plays_without_a_sound_device_and_music_does_not() {
        let no_device = || SinkKind::Device("pcmC4294967295D0p".to_owned());
        let engine = SchedulerEngine::load_null_video(&fixture("h264.mp4"), no_device(), StartState::default()).expect("the film loads");
        let status = poll_until(&engine, StdDuration::from_secs(10), |status| status.position >= 0.5);
        assert!(status.error.is_none() && status.discarded > 0, "{status:?}");
        assert!(status.silent_because.is_some(), "{status:?}");
        assert_eq!(status.audio_output, Some("null"));
        assert!(SchedulerEngine::load(fixture("audio-wav.wav"), no_device(), StartState::default()).is_err());
        let engine = SchedulerEngine::load_null_video(&fixture("h264.mp4"), SinkKind::Null, StartState::default()).expect("the film loads");
        let status = poll_until(&engine, StdDuration::from_secs(10), |status| status.position >= 0.1);
        assert_eq!(status.silent_because, None);
    }

    #[test]
    fn rejects_missing_files() {
        assert!(SchedulerEngine::load("/no/such/file.wav", SinkKind::Null, StartState::default()).is_err());
    }
}
