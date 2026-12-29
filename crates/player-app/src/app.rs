use std::collections::HashMap;
use std::ffi::OsString;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use player_audio::sink::SinkKind;
use player_core::command::{
    Adjust, Command as CoreCommand, OscVisibility, OscVisibilityChange, SeekMode, SeekPrecision,
    Toggle,
    TrackKind as CoreTrackKind,
};
use player_core::input::{classify_input, InputPath};
use player_core::{eprintln, println};
use player_engine::video::PresentedFrame;
use player_engine::{
    EngineStatus, SchedulerEngine, SeekPrecision as EngineSeek, StartState, TrackKind,
};
use player_backend::engine::{EngineBackend, OverlayImage, DEFAULT_OSD_DURATION};
use player_output::{render_frame, FrameSpec, Gpu, GpuApi, Overlay, OverlayRect, Renderer};
use player_tui::{Control, Cover, Player as TuiPlayer, Snapshot, Track};

use crate::ipc::{self, IpcServer};
use crate::options::{self, Options, Start};
use crate::osc::{Chapter, Osc, Playback, Response};
use crate::playlist::{self, Playlist};
use crate::properties::{self, Probe};
use crate::terminal::printable;
use crate::value::NativeValue;
use crate::window::{HostEvent, HostWindow};

const GATE_FRAMES: u64 = 24;
const GATE_OVERLAY_INK: usize = 100;
const OVERLAY_MIN_INTERVAL: Duration = Duration::from_millis(16);
const LEFT_OUT_DURATION: Duration = Duration::from_secs(4);
const SUBTITLE_INTERVAL: Duration = Duration::from_millis(50);

struct Observer {
    name: String,
    last: Option<NativeValue>,
}

pub struct App {
    pub options: Options,
    pub playlist: Playlist,
    /// Nothing can play any more, whatever the file.
    is_broken: bool,
    pub probe: Option<Probe>,
    /// The sound tracks of each `--audio-file`.
    sound_files: Vec<Vec<player_media::StreamInfo>>,
    pub backend: Option<EngineBackend>,
    pub(crate) osc: Option<Osc>,
    pub ipc: Option<IpcServer>,
    pub paused: bool,
    pub speed: f64,
    pub volume: f64,
    pub muted: bool,
    pub fullscreen: bool,
    pub aid: Option<i64>,
    pub aid_disabled: bool,
    /// Whether the subtitles were turned off, which holds for the next files too.
    pub subs_disabled: bool,
    pub subs_visible: bool,
    pub eof_reached: bool,
    pub display: Option<(u32, u32)>,
    pub window_scale: f64,
    pub(crate) window: Option<HostWindow>,
    pub(crate) windowed_display: Option<(u32, u32)>,
    pub(crate) logical_display: Option<(u32, u32)>,
    last_frame: Option<PresentedFrame>,
    frame_serial: u64,
    presented_serial: u64,
    shown: u64,
    osd: Option<OverlayImage>,
    osd_size: (i32, i32),
    last_osd: Instant,
    rendered_osc: Option<u64>,
    rendered_message: bool,
    osd_error: Option<String>,
    gui: bool,
    applied_fullscreen: bool,
    /// Whether the window was full screen at the last look.
    seen_fullscreen: bool,
    /// The window shows black, because there is no picture.
    is_black: bool,
    presented_size: (i32, i32),
    gate_ready_at: Option<Instant>,
    last_gate_report: Instant,
    screenshot_index: u32,
    screenshot_renderer: Option<ScreenshotRenderer>,
    observers: HashMap<u64, Observer>,
    end_sent: bool,
    /// A seek was asked for at the end, and nothing has played since.
    leaving_end: bool,
    quit: bool,
    idle_sent: bool,
    pending_failure: Option<String>,
    /// It was said that a part of the current file is left out.
    damage_reported: bool,
    silence_reported: bool,
    /// How many playlist entries could not be opened.
    unopened: usize,
    /// Why a file did not play, for the terminal player to show, and whether a file has started since.
    failure: Option<(String, bool)>,
    /// The terminal player draws over what is printed to its terminal.
    on_terminal: bool,
    pending_pause: Option<bool>,
    seek_restarted: u64,
    deferred_events: Vec<NativeValue>,
    ready_events: Vec<NativeValue>,
}

impl App {
    pub fn new(options: Options) -> Self {
        let fullscreen = options.fullscreen.unwrap_or(false);
        let osc = (options.osc && !options.tui)
            .then(|| Osc::new(OscVisibility::Auto, Instant::now()));
        App {
            paused: options.pause,
            speed: 1.0,
            volume: options.volume,
            muted: options.muted,
            fullscreen,
            aid: None,
            aid_disabled: false,
            subs_disabled: options.sid.as_deref() == Some("no"),
            subs_visible: true,
            options,
            playlist: Playlist::new(),
            is_broken: false,
            probe: None,
            sound_files: Vec::new(),
            backend: None,
            osc,
            ipc: None,
            eof_reached: false,
            display: None,
            window_scale: 1.0,
            window: None,
            windowed_display: None,
            logical_display: None,
            last_frame: None,
            frame_serial: 0,
            presented_serial: 0,
            shown: 0,
            osd: None,
            osd_size: (0, 0),
            last_osd: Instant::now()
                .checked_sub(SUBTITLE_INTERVAL)
                .unwrap_or_else(Instant::now),
            rendered_osc: None,
            rendered_message: false,
            osd_error: None,
            gui: false,
            applied_fullscreen: fullscreen,
            seen_fullscreen: false,
            is_black: false,
            presented_size: (0, 0),
            gate_ready_at: None,
            last_gate_report: Instant::now(),
            screenshot_index: 0,
            screenshot_renderer: None,
            observers: HashMap::new(),
            end_sent: false,
            leaving_end: false,
            quit: false,
            idle_sent: false,
            pending_failure: None,
            damage_reported: false,
            silence_reported: false,
            unopened: 0,
            failure: None,
            on_terminal: false,
            pending_pause: None,
            seek_restarted: 0,
            deferred_events: Vec::new(),
            ready_events: Vec::new(),
        }
    }

    pub fn status(&self) -> EngineStatus {
        self.backend
            .as_ref()
            .map(EngineBackend::status)
            .unwrap_or_default()
    }

    pub fn set_paused(&mut self, paused: bool) -> Result<(), String> {
        self.paused = paused;
        self.pending_pause = Some(paused);
        if let Some(backend) = &self.backend {
            backend.set_paused(paused);
        }
        Ok(())
    }

    pub fn set_speed(&mut self, speed: f64) {
        self.speed = speed.clamp(0.01, 100.0);
        if let Some(backend) = &self.backend {
            backend.set_speed(self.speed);
        }
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 200.0) as f64;
        if let Some(backend) = &self.backend {
            backend.set_volume_percent(self.volume);
        }
    }

    pub fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
        if let Some(backend) = &self.backend {
            backend.set_muted(muted);
        }
    }

    pub fn select_audio(&mut self, id: i64) -> Result<(), String> {
        if self.probe.is_none() {
            return Ok(());
        }
        let position = usize::try_from(id - 1).unwrap_or(0);
        let codec = self.audio_streams().nth(position).ok_or_else(|| format!("no audio track {id}"))?.codec_name.clone();
        if let Some(backend) = &self.backend {
            backend.select_audio_id(id)?;
        }
        self.aid = Some(id);
        self.aid_disabled = false;
        if !self.options.quiet {
            println!("Using Symphonia for {}", printable(&codec));
        }
        Ok(())
    }

    pub fn disable_audio(&mut self) {
        self.aid = None;
        self.aid_disabled = true;
        if let Some(backend) = &self.backend {
            backend.disable_audio();
        }
    }

    pub fn auto_audio(&mut self) {
        self.aid_disabled = false;
        if self.aid.is_none() {
            self.aid = self.starting_audio();
        }
        if let Some(backend) = &self.backend
            && let Some(id) = self.aid
            && let Err(message) = backend.select_audio_id(id)
        {
            eprintln!("player: {}", printable(&message));
        }
    }

    /// The sound tracks of the file, and then those of `--audio-file`.
    fn audio_streams(&self) -> impl Iterator<Item = &player_media::StreamInfo> + Clone {
        let film = self.probe.iter().flat_map(|probe| &probe.streams);
        film.filter(|stream| stream.kind == player_media::StreamKind::Audio).chain(self.sound_files.iter().flatten())
    }

    /// The number of the sound track that a file starts with.
    fn starting_audio(&self) -> Option<i64> {
        let more = self.sound_files.iter().flatten().count();
        let film = self.audio_streams().count() - more;
        let position = match self.sound_files.first() {
            Some(first) => film + player_engine::tracks::starting(first.iter())?,
            None => player_engine::tracks::starting(self.audio_streams())?,
        };
        Some(position as i64 + 1)
    }

    /// The sound track that plays, or the one that would if the sound were on.
    pub fn audio_stream(&self) -> Option<&player_media::StreamInfo> {
        let position = self.aid.or_else(|| self.starting_audio())?.checked_sub(1)?;
        self.audio_streams().nth(position as usize)
    }

    pub fn select_sub(&mut self, id: Option<i64>) -> Result<(), String> {
        self.subs_disabled = id.is_none();
        let Some(backend) = &self.backend else {
            return Ok(());
        };
        match id {
            Some(id) => backend.select_sub_id(id),
            None => {
                backend.deselect_sub();
                Ok(())
            }
        }
    }

    pub fn select_starting_sub(&mut self) {
        self.subs_disabled = false;
        if let Some(backend) = &self.backend {
            backend.select_starting_sub();
        }
    }

    pub fn set_sub_visible(&mut self, visible: bool) {
        self.subs_visible = visible;
        if let Some(backend) = &mut self.backend {
            backend.set_sub_visible(visible);
        }
    }

    pub fn set_display(&mut self, width: u32, height: u32) {
        self.display = Some((width, height));
        if let Some(osc) = &mut self.osc {
            osc.resize(width, height);
        }
    }

    pub fn show_text(&mut self, text: &str, duration: Duration) {
        if let Some(backend) = &mut self.backend {
            backend.show_text(text, duration);
        }
    }

    pub fn set_osc_visibility(&mut self, change: OscVisibilityChange) -> Result<(), String> {
        let osc = self
            .osc
            .as_mut()
            .ok_or_else(|| "the OSC is disabled".to_owned())?;
        let mode = match change {
            OscVisibilityChange::Cycle => osc.visibility().next(),
            OscVisibilityChange::Set(mode) => mode,
        };
        osc.set_visibility(mode, Instant::now());
        self.show_text(&format!("OSC visibility: {}", mode.name()), DEFAULT_OSD_DURATION);
        Ok(())
    }

    fn unshown_frame(&self) -> u64 {
        if self.last_frame.is_some() && self.frame_serial != self.presented_serial {
            1
        } else {
            0
        }
    }

    fn superseded(drained: u64, shown_in_window: Option<u64>, unshown: u64) -> u64 {
        shown_in_window.map_or(0, |shown| drained.saturating_sub(shown + unshown))
    }

    pub fn dropped_frames(&self) -> u64 {
        let status = self.status();
        status.dropped_late
            + status.evicted
            + status.missing
            + Self::superseded(
                status.drained,
                self.gui.then_some(self.shown),
                self.unshown_frame(),
            )
    }

    pub(crate) fn presented_video_geometry(&self) -> Option<(u32, u32, player_output::VideoGeometry)> {
        self.last_frame.as_ref().map(|frame| (frame.width, frame.height, frame.geometry))
    }

    fn unload(&mut self) {
        self.shown = 0;
        self.presented_serial = self.frame_serial;
        self.backend = None;
        self.last_frame = None;
        self.probe = None;
        self.sound_files.clear();
        self.damage_reported = false;
        self.silence_reported = false;
        self.end_sent = false;
        self.leaving_end = false;
        self.eof_reached = false;
        self.pending_pause = None;
    }

    /// Play the first of `entries` that can be opened, and report the ones before it. Nothing plays if none can.
    fn play_first(&mut self, entries: impl Iterator<Item = usize>) -> Result<(), String> {
        for index in entries {
            self.playlist.set_current(Some(index));
            let error = match self.load_current() {
                Ok(()) => {
                    // It stays while the file after it plays, or it would be gone at once.
                    self.failure = self.failure.take().filter(|(_, is_old)| !is_old).map(|(text, _)| (text, true));
                    return Ok(());
                }
                Err(error) => error,
            };
            self.unload();
            match error {
                LoadError::Player(message) => {
                    self.is_broken = true;
                    return Err(message);
                }
                LoadError::Entry(message) => {
                    self.report_failure(&message);
                    self.unopened += 1;
                    self.defer_end_file("error");
                }
            }
        }
        Ok(())
    }

    /// How a file starts, and with which sound output.
    fn start_state(&self, audio_files: Vec<PathBuf>) -> Result<(SinkKind, StartState), String> {
        let sink = if self.options.null_audio || self.options.no_audio {
            SinkKind::Null
        } else if let Some(device) = &self.options.audio_device {
            let device = device.strip_prefix("alsa/").unwrap_or(device);
            SinkKind::Device(device.to_owned())
        } else {
            SinkKind::Default
        };
        let start = StartState {
            volume: (self.volume / 100.0) as f32,
            muted: self.muted,
            paused: self.paused,
            gpu_api: self.options.gpu_api,
            hwdec: options::hardware_request(&self.options.hwdec)?,
            audio_files,
        };
        Ok((sink, start))
    }

    /// Lets the next file of an album go on without a gap. What a file starts with besides the volume would interrupt it.
    fn prepare_next(&mut self) {
        let is_plain = !self.paused
            && self.pending_pause.is_none()
            && self.speed == 1.0
            && !self.aid_disabled
            && matches!(self.options.start, Start::Unset)
            && self.options.audio_files.is_empty()
            && self.options.sub_files.is_empty();
        let next = self.playlist.next_index().filter(|_| is_plain).and_then(|index| self.playlist.entry(index));
        let next = next.map(|entry| entry.path.clone()).zip(self.start_state(Vec::new()).ok());
        let Some(backend) = &mut self.backend else { return };
        match next {
            Some((path, (sink, start))) => backend.follow_with(&path, sink, start),
            None => backend.unfollow(),
        }
    }

    fn load_current(&mut self) -> Result<(), LoadError> {
        let follower = self.backend.take().and_then(EngineBackend::into_follower);
        self.unload();
        self.defer_event(ipc::event(
            "start-file",
            vec![("playlist_entry_id".to_owned(), NativeValue::Int(1))],
        ));
        let Some(entry) = self.playlist.current_entry().cloned() else {
            return Ok(());
        };
        let probe = properties::probe(&entry.path)
            .map_err(|error| LoadError::Entry(format!("failed to open {}: {error}", entry.path.display())))?;
        let (audio_files, sound_files) = open_sound_files(&self.options.audio_files);
        let has_audio = !sound_files.is_empty()
            || probe.streams.iter().any(|stream| stream.kind == player_media::StreamKind::Audio);
        let has_video = probe
            .streams
            .iter()
            .any(|stream| stream.kind == player_media::StreamKind::Video);
        let displays_video = probe.displays_video();
        if (displays_video || self.options.gui)
            && !self.gui
            && !self.options.tui
            && !self.options.null_video
            && !self.options.no_video
            && self.window.is_none()
        {
            self.open_window().map_err(LoadError::Player)?;
            self.gui = true;
        } else {
            let title = self.window_title();
            if let Some(window) = &mut self.window {
                window.set_title(&title);
            }
        }
        let (sink, start) = self.start_state(audio_files).map_err(LoadError::Player)?;
        let engine = if let Some((_, engine)) = follower.filter(|(path, _)| *path == entry.path) {
            Ok(engine)
        } else if self.options.tui
            || self.options.no_video
            || (has_audio && !displays_video && self.window.is_none())
        {
            SchedulerEngine::load_audio_only(&entry.path, sink, start)
        } else if self.options.null_video {
            SchedulerEngine::load_null_video(&entry.path, sink, start)
        } else if self.window.is_some() {
            SchedulerEngine::load_for_window(&entry.path, sink, start)
        } else {
            SchedulerEngine::load(&entry.path, sink, start)
        };
        let engine = match engine {
            Ok(engine) => engine,
            Err(error) => {
                if has_video {
                    self.defer_event(ipc::event("video-reconfig", Vec::new()));
                    self.defer_event(ipc::event("video-reconfig", Vec::new()));
                }
                return Err(LoadError::Entry(format!("failed to open {}: {error}", entry.path.display())));
            }
        };
        if has_audio {
            self.defer_event(ipc::event("audio-reconfig", Vec::new()));
            self.defer_event(ipc::event("audio-reconfig", Vec::new()));
        }
        self.backend = Some(EngineBackend::open(engine));
        if self.window.is_some() && !displays_video && !self.options.no_video && !self.options.null_video && !self.options.disable_art {
            self.last_frame = match crate::art::gui_cover(&entry.path) {
                Ok(frame) => frame,
                Err(error) => {
                    eprintln!("player: cannot display cover art: {}", printable(&error));
                    None
                }
            };
            if self.last_frame.is_some() {
                self.frame_serial += 1;
            }
        }
        self.probe = Some(probe);
        self.sound_files = sound_files;
        self.eof_reached = false;
        self.end_sent = false;
        self.leaving_end = false;
        self.idle_sent = false;
        self.pending_failure = None;
        self.seek_restarted = 0;
        self.aid = if self.aid_disabled { None } else { self.starting_audio() };
        if self.aid_disabled && let Some(backend) = &self.backend {
            backend.disable_audio();
        }
        if let Some(osc) = &mut self.osc {
            osc.start_file(Instant::now());
        }
        if !self.options.quiet {
            println!("Playing: {}", printable(&entry.path.to_string_lossy()));
        }
        self.report_left_out();
        if self.paused {
            self.set_paused(true).map_err(LoadError::Player)?;
        }
        self.set_volume(self.volume as f32);
        self.set_muted(self.muted);
        self.set_speed(self.speed);
        if let Some(backend) = &mut self.backend {
            backend.set_sub_visible(self.subs_visible);
            backend.select_starting_sub();
            // The last one that is added is selected.
            for file in &self.options.sub_files {
                if let Err(message) = backend.add_sub(file) {
                    eprintln!("player: cannot load subtitle {}: {}", printable(&file.to_string_lossy()), printable(&message));
                }
            }
            if self.subs_disabled {
                backend.deselect_sub();
            } else if let Some(Ok(id)) = self.options.sid.as_deref().map(str::parse::<i64>)
                && let Err(message) = backend.select_sub_id(id)
            {
                eprintln!("player: {}", printable(&message));
                backend.deselect_sub();
            }
        }
        match self.options.start {
            Start::Absolute(seconds) => self.seek_absolute(seconds),
            Start::Percent(percent) => match self.probe.as_ref().map_or(0.0, |probe| probe.duration) {
                duration if duration > 0.0 => self.seek_absolute(duration * percent / 100.0),
                _ => eprintln!("player: --start={percent}% has no effect: the length is unknown"),
            },
            Start::Relative(seconds) => self.seek_absolute(seconds.max(0.0)),
            Start::Unset => {}
        }
        self.log_streams();
        if let Some(template) = &self.options.term_playing_msg {
            println!("{}", expand_message(self, template));
        }
        self.defer_event(ipc::event("file-loaded", Vec::new()));
        let attached_video = self.probe.as_ref().is_some_and(|probe| {
            probe
                .streams
                .iter()
                .any(|stream| stream.attached && stream.kind == player_media::StreamKind::Video)
        });
        if attached_video {
            self.defer_event(ipc::event("video-reconfig", Vec::new()));
            if has_audio {
                self.defer_event(ipc::event("audio-reconfig", Vec::new()));
            }
            self.defer_event(ipc::event("video-reconfig", Vec::new()));
        } else {
            if has_audio {
                self.defer_event(ipc::event("audio-reconfig", Vec::new()));
            }
            if has_video {
                self.defer_event(ipc::event("video-reconfig", Vec::new()));
                self.defer_event(ipc::event("video-reconfig", Vec::new()));
            }
        }
        Ok(())
    }

    fn log_streams(&self) {
        if self.options.quiet || self.options.tui {
            return;
        }
        let Some(probe) = &self.probe else {
            return;
        };
        if probe.displays_video() {
            let output = if self.options.null_video || self.options.no_video {
                "null"
            } else {
                "gpu-next"
            };
            println!("VO: [{output}]");
        }
        if self.options.no_audio {
            return;
        }
        if let Some(audio) = self.audio_stream() {
            let output = if self.options.null_audio {
                "null"
            } else if cfg!(target_os = "macos") {
                "coreaudio"
            } else {
                "alsa"
            };
            println!("AO: [{output}]");
            if let Some(device) = self
                .options
                .audio_device
                .as_deref()
                .and_then(|device| device.strip_prefix("alsa/"))
            {
                println!("[ao/alsa] opening device '{device}'");
            }
            println!("Using Symphonia for {}", printable(&audio.codec_name));
        }
    }

    pub fn seek_absolute(&mut self, seconds: f64) {
        self.seek_to(seconds, EngineSeek::Exact);
    }

    pub fn seek_relative(&mut self, seconds: f64) {
        self.seek_by(seconds, EngineSeek::Exact);
    }

    fn seek_by(&mut self, seconds: f64, precision: EngineSeek) {
        self.seek(|backend| backend.seek_by(seconds, precision));
    }

    /// Pauses, and shows the next picture or the one before.
    fn step(&mut self, is_forward: bool) -> Result<(), String> {
        self.set_paused(true)?;
        self.seek(|backend| backend.step(is_forward));
        Ok(())
    }

    fn seek_to(&mut self, seconds: f64, precision: EngineSeek) {
        self.seek(|backend| backend.seek_to(seconds.max(0.0), precision));
    }

    fn seek(&mut self, ask: impl FnOnce(&EngineBackend)) {
        if let Some(completed) = self.unreported_seek_completion() {
            self.seek_restarted = completed;
            self.send_event(ipc::event("playback-restart", Vec::new()));
        }
        if let Some(backend) = &self.backend {
            ask(backend);
        }
        self.eof_reached = false;
        self.leaving_end |= self.end_sent;
        self.end_sent = false;
        self.send_event(ipc::event("seek", Vec::new()));
    }

    fn unreported_seek_completion(&self) -> Option<u64> {
        let completed = self.status().seek_completed_generation;
        (completed > self.seek_restarted).then_some(completed)
    }

    fn seek_completion_event(&mut self, status: &EngineStatus) -> Option<NativeValue> {
        if status.seek_generation > self.seek_restarted
            && status.seek_completed_generation >= status.seek_generation
        {
            self.seek_restarted = status.seek_generation;
            Some(ipc::event("playback-restart", Vec::new()))
        } else {
            None
        }
    }

    fn defer_eof_reconfigs(&mut self) {
        let (audio, video) = self
            .probe
            .as_ref()
            .map(|probe| {
                (
                    probe
                        .streams
                        .iter()
                        .any(|stream| stream.kind == player_media::StreamKind::Audio),
                    probe
                        .streams
                        .iter()
                        .any(|stream| stream.kind == player_media::StreamKind::Video),
                )
            })
            .unwrap_or((false, false));
        if audio {
            self.defer_event(ipc::event("audio-reconfig", Vec::new()));
        }
        if video {
            self.defer_event(ipc::event("video-reconfig", Vec::new()));
        }
    }

    fn loadfile(&mut self, path: &str, mode: &str) -> Result<(), String> {
        let entries = playlist::entries_for_path(path)?;
        match mode {
            "append" | "append-play" => {
                let first = self.playlist.count();
                self.playlist.append(entries);
                if mode == "append-play" && self.backend.is_none() {
                    self.play_first(first..self.playlist.count())?;
                }
            }
            _ if mode.starts_with("insert-at:") => {
                let index = mode["insert-at:".len()..]
                    .parse::<usize>()
                    .map_err(|_| "bad insert index".to_owned())?;
                if self.playlist.count() == 0 {
                    self.playlist.append(entries);
                } else {
                    self.playlist.insert(index, entries);
                }
            }
            "insert-next" => {
                let index = self.playlist.current().map(|index| index + 1).unwrap_or(0);
                self.playlist.insert(index, entries);
            }
            _ => {
                self.playlist.clear();
                self.playlist.append(entries);
                self.play_first(0..self.playlist.count())?;
            }
        }
        Ok(())
    }

    fn loadlist(&mut self, path: &str, mode: &str) -> Result<(), String> {
        let entries = playlist::read_playlist(path)?;
        match mode {
            "append" => self.playlist.append(entries),
            _ => {
                self.playlist.clear();
                self.playlist.append(entries);
                self.play_first(0..self.playlist.count())?;
            }
        }
        Ok(())
    }

    pub fn run(&mut self) -> Result<(), String> {
        self.options.sub_files = local_inputs(std::mem::take(&mut self.options.sub_files));
        self.options.audio_files = local_inputs(std::mem::take(&mut self.options.audio_files));
        if let Some(path) = &self.options.log_file {
            std::fs::File::create(path)
                .map_err(|error| format!("cannot create {}: {error}", path.display()))?;
        }
        let bundled = std::env::var("MPVBUNDLE").as_deref() == Ok("true");
        if self.options.files.is_empty() && self.options.playlists.is_empty() {
            if self.options.idle || self.options.tui || bundled {
                self.options.idle = true;
            } else {
                print!("{}", options::help());
                return Ok(());
            }
        }
        for item in self.options.items.clone() {
            match item {
                options::Item::File(file) => {
                    self.playlist.append(playlist::entries_for_path(&file)?);
                }
                options::Item::Playlist(list) => {
                    self.playlist.append(playlist::read_playlist(&list)?);
                }
            }
        }
        if self.options.gui_gate {
            self.options.gui = true;
            self.options.keep_open = true;
        }
        if !self.options.tui
            && !self.options.gui
            && !bundled
            && std::io::stdin().is_terminal()
            && std::io::stdout().is_terminal()
            && self.playlist.entries().first().is_some_and(|entry| {
                properties::probe(&entry.path).is_ok_and(|probe| probe.is_music())
            })
        {
            self.options.tui = true;
        }
        if self.options.tui {
            self.options.quiet = true;
        }
        if (self.options.gui && self.playlist.count() > 0) || bundled {
            self.open_window()?;
            self.gui = true;
        }
        if self.playlist.count() > 0 {
            self.play_first(0..self.playlist.count())?;
            if self.backend.is_none() && !self.options.idle {
                return self.unopened_result();
            }
        }
        if let Some(path) = &self.options.ipc {
            self.ipc = Some(IpcServer::bind(path)?);
        }
        if self.options.tui {
            self.options.quiet = true;
            self.on_terminal = true;
            let result = player_tui::run(self);
            self.on_terminal = false;
            self.shutdown();
            return result;
        }
        let mut last_status = Instant::now();
        loop {
            if self.quit {
                break;
            }
            let messages = self.ipc.as_mut().map(IpcServer::poll).unwrap_or_default();
            if !messages.is_empty() {
                for message in messages {
                    self.handle_ipc(message);
                }
                self.deliver_observers();
            }
            if self.gui {
                self.present_window()?;
            } else {
                self.tick()?;
            }
            if self.backend.is_none() && !self.quit && !self.options.idle && !self.options.tui {
                self.shutdown();
                return self.unopened_result();
            }
            if last_status.elapsed() >= Duration::from_millis(50) {
                last_status = Instant::now();
                self.deliver_observers();
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        self.shutdown();
        Ok(())
    }

    /// Playback has ended by itself. It is only a success if every entry could be opened.
    fn unopened_result(&self) -> Result<(), String> {
        match self.unopened {
            0 => Ok(()),
            1 => Err("a file could not be opened".to_owned()),
            count => Err(format!("{count} files could not be opened")),
        }
    }

    /// Files that are dropped on the window, or opened from the Finder. As in mpv, subtitles alone go to the film that
    /// plays. Fails if some of the paths have nothing to play, after the others were opened.
    fn open_files(&mut self, paths: Vec<String>, append: bool) -> Result<(), String> {
        let is_subtitle = |path: &String| Path::new(path).extension().is_some_and(|extension| extension.eq_ignore_ascii_case("srt"));
        if let Some(backend) = &self.backend
            && !paths.is_empty()
            && paths.iter().all(is_subtitle)
        {
            self.subs_disabled = false;
            return paths.iter().try_for_each(|path| backend.add_sub(path));
        }
        let mut entries = Vec::new();
        let mut failure = Ok(());
        for path in paths {
            match playlist::entries_for_path(&path) {
                Ok(found) => entries.extend(found),
                Err(message) => failure = Err(message),
            }
        }
        if !entries.is_empty() {
            self.open_entries(entries, append)?;
        }
        failure
    }

    fn open_entries(&mut self, entries: Vec<playlist::Entry>, append: bool) -> Result<(), String> {
        if append && self.playlist.count() > 0 {
            let first = self.playlist.count();
            for entry in entries {
                self.playlist.push(entry);
            }
            if self.backend.is_none() {
                self.play_first(first..self.playlist.count())?;
            }
            return Ok(());
        }
        self.playlist = Playlist::new();
        for entry in entries {
            self.playlist.push(entry);
        }
        self.play_first(0..self.playlist.count())
    }

    /// The title that a playlist gives the file, or its name.
    pub(crate) fn media_title(&self) -> Option<String> {
        let entry = self.playlist.current_entry()?;
        entry.title.clone().or_else(|| Some(entry.path.file_name()?.to_string_lossy().into_owned()))
    }

    /// A playlist can hold any text, and Wayland takes no nul byte and no title of 4 KiB.
    fn window_title(&self) -> String {
        let title: String = self.media_title().unwrap_or_default().chars().filter(|c| !c.is_control()).take(500).collect();
        if title.is_empty() { "player".to_owned() } else { title }
    }

    fn open_window(&mut self) -> Result<(), String> {
        let (width, height) = self.options.geometry.unwrap_or((1280, 720));
        let title = self.window_title();
        let mut window = HostWindow::open(&title, width.max(64), height.max(64), self.options.gpu_api)?;
        let fullscreen = self
            .options
            .fullscreen
            .unwrap_or(self.options.geometry.is_none());
        if fullscreen {
            window.set_fullscreen(true);
            self.fullscreen = true;
            self.applied_fullscreen = true;
        }
        self.display = Some((window.width().max(1) as u32, window.height().max(1) as u32));
        self.window = Some(window);
        Ok(())
    }

    /// Fails only if nothing can play any more. What else can't be done is told, and playback goes on.
    fn host_event(&mut self, event: HostEvent) -> Result<(), String> {
        let done = match event {
            HostEvent::Key { pressed: false, .. } => Ok(()),
            HostEvent::Key { name, .. } if name != "ESCAPE" => self.keypress(&name),
            HostEvent::Key { .. } if self.fullscreen => self.keypress("f"),
            HostEvent::Key { .. } => {
                self.quit = true;
                Ok(())
            }
            HostEvent::PointerMotion { x, y } => self.mouse_move(x, y),
            HostEvent::PointerButton { pressed } => self.pointer_button(pressed),
            HostEvent::Wheel { up } => self.wheel(up),
            HostEvent::PointerLeave => {
                if let Some(osc) = &mut self.osc {
                    osc.pointer_leave(Instant::now());
                }
                Ok(())
            }
            HostEvent::OpenFiles { paths, append } => self.open_files(paths, append),
        };
        match done {
            Err(message) if !self.is_broken => {
                self.tell(&message);
                Ok(())
            }
            done => done,
        }
    }

    /// Says on the terminal and over the picture what couldn't be done.
    fn tell(&mut self, message: &str) {
        eprintln!("player: {}", printable(message));
        self.show_text(message, LEFT_OUT_DURATION);
    }

    fn present_window(&mut self) -> Result<(), String> {
        let events = {
            let Some(window) = self.window.as_mut() else {
                return self.tick();
            };
            if window.poll()? {
                self.quit = true;
                return Ok(());
            }
            window.drain_input()?
        };
        for event in events {
            self.host_event(event)?;
        }
        self.tick()?;
        let plays_film = self.backend.is_some()
            && !self.paused
            && !self.eof_reached
            && self.probe.as_ref().is_some_and(properties::Probe::displays_video);
        if let Some(window) = &mut self.window {
            window.keep_awake(plays_film);
        }
        if let Some(is_fullscreen) = self.window.as_ref().map(HostWindow::fullscreen) {
            self.follow_fullscreen(is_fullscreen);
        }
        let wanted = self.fullscreen;
        if wanted != self.applied_fullscreen
            && let Some(window) = self.window.as_mut()
        {
            if wanted {
                self.windowed_display = self.display;
                self.logical_display = None;
            } else {
                self.logical_display = self.windowed_display;
            }
            window.set_fullscreen(wanted);
            self.applied_fullscreen = wanted;
        }
        let new_frames = self.frame_serial != self.presented_serial;
        let actual = self
            .window
            .as_ref()
            .map(|window| (window.width().max(1), window.height().max(1)))
            .unwrap_or((1, 1));
        if self.fullscreen {
            self.logical_display = None;
        }
        if let Some(logical) = self.logical_display
            && actual == (logical.0 as i32, logical.1 as i32)
        {
            self.logical_display = None;
        }
        let (width, height) = self
            .logical_display
            .map(|(width, height)| (width as i32, height as i32))
            .unwrap_or(actual);
        let size = (width, height);
        if self.display != Some((width as u32, height as u32)) {
            self.set_display(width as u32, height as u32);
        }
        let osd_changed = self.render_window_overlay(width as u32, height as u32);
        let wants_black = self.wants_black();
        if self.last_frame.is_some() && (new_frames || osd_changed || size != self.presented_size)
            || wants_black && (!self.is_black || osd_changed || size != self.presented_size)
        {
            let overlay = self.osd.as_ref().map(|image| Overlay {
                data: &image.rgba,
                stride: image.width as usize * 4,
                width: image.width as i32,
                height: image.height as i32,
                dst: OverlayRect {
                    x0: image.x as f32,
                    y0: image.y as f32,
                    x1: (image.x + image.width) as f32,
                    y1: (image.y + image.height) as f32,
                },
            });
            if let Some(window) = self.window.as_mut() {
                match &self.last_frame {
                    Some(frame) => window.present(frame, overlay.as_ref())?,
                    None => window.present_black(overlay.as_ref())?,
                }
                self.is_black = wants_black;
                if new_frames && !wants_black {
                    if self.shown == 0 && let Some(backend) = &self.backend {
                        backend.first_frame_presented();
                    }
                    self.shown += 1;
                }
                self.presented_serial = self.frame_serial;
                self.presented_size = size;
            }
        }
        if self.options.gui_gate {
            self.gui_gate(width, height)?;
        }
        Ok(())
    }

    /// The system has its own ways into full screen and out of it. A change that the player asked for comes later, so
    /// only a change in the window counts.
    fn follow_fullscreen(&mut self, is_fullscreen: bool) {
        if is_fullscreen != self.seen_fullscreen {
            self.seen_fullscreen = is_fullscreen;
            self.fullscreen = is_fullscreen;
            self.applied_fullscreen = is_fullscreen;
        }
    }

    /// Whether the window has nothing to show, as for music without a cover, or once nothing plays any more. Between
    /// two films the last picture stays.
    fn wants_black(&self) -> bool {
        self.last_frame.is_none()
            && match &self.probe {
                Some(probe) => !probe.displays_video(),
                None => self.backend.is_none() && self.options.idle,
            }
    }

    fn render_window_overlay(&mut self, width: u32, height: u32) -> bool {
        let Some(backend) = self.backend.as_mut() else {
            return self.osd.take().is_some();
        };
        let size = (width as i32, height as i32);
        let now = Instant::now();
        let since = now.duration_since(self.last_osd);
        if let Some(osc) = &mut self.osc {
            osc.layers();
        }
        let osc_revision = self.osc.as_ref().map(Osc::revision);
        let message = backend.has_message();
        let due = size != self.osd_size
            || (since >= OVERLAY_MIN_INTERVAL
                && (osc_revision != self.rendered_osc || message != self.rendered_message))
            || (since >= SUBTITLE_INTERVAL && (message || backend.subtitles_selected()));
        if !due {
            return false;
        }
        let osc = self.osc.as_mut().and_then(Osc::layers);
        let rendered = match backend.render_overlay(width, height, osc) {
            Ok(rendered) => {
                self.osd_error = None;
                rendered
            }
            Err(message) => {
                if self.osd_error.as_deref() != Some(message.as_str()) {
                    eprintln!("player: OSD render failed: {message}");
                    self.osd_error = Some(message);
                }
                None
            }
        };
        self.last_osd = now;
        self.rendered_osc = osc_revision;
        self.rendered_message = message;
        let changed = rendered != self.osd || size != self.osd_size;
        self.osd = rendered;
        self.osd_size = size;
        changed
    }

    fn gui_gate(&mut self, width: i32, height: i32) -> Result<(), String> {
        if let Some(osc) = &mut self.osc
            && osc.visibility() != OscVisibility::Always
        {
            osc.set_visibility(OscVisibility::Always, Instant::now());
        }
        let ink = self
            .osd
            .as_ref()
            .map(|image| image.rgba.as_chunks::<4>().0.iter().filter(|pixel| pixel[3] > 0).count())
            .unwrap_or(0);
        let status = self.status();
        if self.last_gate_report.elapsed() >= Duration::from_secs(1) {
            self.last_gate_report = Instant::now();
            let frames = self.window.as_ref().map(HostWindow::presented).unwrap_or(0);
            eprintln!(
                "player-gui gate: frames={frames} drained={} pos={:.2} ended={} error={:?} \
                 dims={}x{} tracks={} osd={}",
                status.delivered,
                status.position,
                status.ended,
                status.error,
                status.video_width,
                status.video_height,
                status.tracks.len(),
                self.osd.as_ref().map(|image| image.rgba.len()).unwrap_or(0),
            );
        }
        let frames = self.window.as_ref().map(HostWindow::presented).unwrap_or(0);
        let played_to_end = status.ended || status.position >= 2.5;
        if frames >= GATE_FRAMES && ink >= GATE_OVERLAY_INK && played_to_end {
            if self.gate_ready_at.is_none() {
                self.gate_ready_at = Some(Instant::now());
            } else if self
                .gate_ready_at
                .is_some_and(|ready| ready.elapsed() >= Duration::from_millis(200))
            {
                println!("player-gui gate: PASS frames={frames} overlay_ink={ink}");
                self.quit = true;
            }
        }
        if self.presented_size != (width, height) && self.gate_ready_at.is_some() {
            self.gate_ready_at = None;
        }
        Ok(())
    }

    fn shutdown(&mut self) {
        if !self.options.quiet {
            println!("Exiting... (Quit)");
        }
        self.send_event(ipc::event("shutdown", Vec::new()));
        self.unload();
    }

    pub fn tick(&mut self) -> Result<(), String> {
        self.flush_deferred();
        if let Some(message) = self.pending_failure.take() {
            self.report_failure(&message);
            self.defer_end_file("error");
            self.end_sent = true;
        }
        let Some(backend) = self.backend.as_ref() else {
            if self.options.idle && !self.idle_sent {
                self.defer_event(ipc::event("idle", Vec::new()));
                self.idle_sent = true;
            }
            return Ok(());
        };
        if let Some(frame) = backend.latest_frame() {
            let frame = if self.options.hwdec == "videotoolbox-copy" { frame.into_software()? } else { frame };
            self.last_frame = Some(frame);
            self.frame_serial += 1;
        }
        let status = backend.status();
        if let Some(event) = self.seek_completion_event(&status) {
            self.send_event(event);
        }
        if self
            .options
            .frames
            .is_some_and(|limit| status.delivered + status.discarded >= limit)
        {
            self.quit = true;
        }
        self.paused = match self.pending_pause {
            Some(target) if status.paused == target => {
                self.pending_pause = None;
                target
            }
            Some(_) => self.paused,
            None => status.paused,
        };
        self.update_osc(&status);
        let failed = status.failed || status.error.is_some();
        if let Some(damage) = status.damage.as_deref().filter(|_| !failed && !self.damage_reported) {
            self.damage_reported = true;
            self.report_damage(damage);
        }
        if let Some(cause) = status.silent_because.as_deref().filter(|_| !failed && !self.silence_reported) {
            self.silence_reported = true;
            self.report_silence(cause);
        }
        // Until the last seek is over, this may still be the end that was there before it. Every seek in an open
        // file gets there, unless the engine has failed.
        if !failed && !status.is_followed && status.seek_completed_generation < status.seek_generation {
            return Ok(());
        }
        self.sync_eof(status.ended, status.paused);
        if status.ended && !self.end_sent {
            self.end_sent = true;
            self.eof_reached = !failed;
            // The seek failed, so this is still the end that was reported.
            let stayed = std::mem::take(&mut self.leaving_end)
                && !failed
                && status.seek_failed_generation == status.seek_generation;
            if !stayed {
                self.report_end(status.error.as_deref(), failed);
            }
            // An engine that went on with an entry which was removed just then can't play this one again.
            let can_stay = !status.is_followed;
            let action = end_action(
                self.options.tui && can_stay,
                self.options.keep_open && can_stay,
                self.playlist.next_index().is_some(),
                status.error.is_some(),
                status.duration,
            );
            match action {
                EndAction::Pause => self.set_paused(true)?,
                EndAction::Next => self.playlist_next()?,
                EndAction::Replay if !stayed => self.seek_absolute(0.0),
                EndAction::Replay | EndAction::Unload => self.unload(),
            }
        } else if !status.ended {
            self.prepare_next();
        }
        Ok(())
    }

    fn report_end(&mut self, error: Option<&str>, failed: bool) {
        if error.is_some() {
            self.defer_event(ipc::event("playback-restart", Vec::new()));
        }
        self.defer_eof_reconfigs();
        self.defer_end_file(if failed { "error" } else { "eof" });
        if let Some(error) = error {
            self.report_failure(error);
        }
    }

    fn report_left_out(&mut self) {
        let Some(probe) = self.probe.as_ref().filter(|probe| !probe.left_out.is_empty()) else {
            return;
        };
        let message = format!("cannot play {}, so it is left out", printable(&probe.left_out.join(", ")));
        if !self.on_terminal || !std::io::stderr().is_terminal() {
            eprintln!("player: {message}");
        }
        self.show_text(&message, LEFT_OUT_DURATION);
        self.failure.get_or_insert((message, false));
    }

    fn report_silence(&mut self, cause: &str) {
        let message = printable(&format!("no sound: {cause}"));
        if !self.on_terminal || !std::io::stderr().is_terminal() {
            eprintln!("player: {message}");
        }
        self.show_text(&message, LEFT_OUT_DURATION);
        self.failure = Some((message, false));
    }

    fn report_damage(&mut self, damage: &str) {
        let name = self.playlist.current_entry().and_then(|entry| Some(entry.path.file_name()?.to_string_lossy().into_owned()));
        let message = printable(&format!("left out a damaged part of {}: {damage}", name.unwrap_or_default()));
        if !self.on_terminal || !std::io::stderr().is_terminal() {
            eprintln!("player: {message}");
        }
        self.failure = Some((message, false));
    }

    fn report_failure(&mut self, message: &str) {
        if !self.on_terminal || !std::io::stderr().is_terminal() {
            eprintln!("player: {}", printable(message));
        }
        // A long path would push the reason off the line.
        let short = self.playlist.current_entry().and_then(|entry| {
            let name = entry.path.file_name()?.to_string_lossy();
            Some(message.replacen(&*entry.path.to_string_lossy(), &name, 1))
        });
        self.failure = Some((printable(short.as_deref().unwrap_or(message)), false));
    }

    fn sync_eof(&mut self, ended: bool, paused: bool) {
        if !ended {
            self.end_sent = false;
            self.leaving_end = false;
            if !paused {
                self.eof_reached = false;
            }
        }
    }

    fn update_osc(&mut self, status: &EngineStatus) {
        if self.osc.is_none() {
            return;
        }
        let title = match properties::get(self, "media-title") {
            Ok(NativeValue::String(title)) => title,
            _ => String::new(),
        };
        let Some(osc) = self.osc.as_mut() else {
            return;
        };
        let count = |kind: TrackKind| status.tracks.iter().filter(|track| track.kind == kind).count();
        let playback = Playback {
            title,
            paused: self.paused,
            fullscreen: self.fullscreen,
            muted: self.muted,
            volume: self.volume,
            speed: self.speed,
            position: status.position,
            duration: self.probe.as_ref().map_or(status.duration, |probe| probe.duration),
            playlist_position: self.playlist.current().map_or(1, |index| index + 1),
            playlist_count: self.playlist.count(),
            chapters: self.probe.as_ref().map_or_else(Vec::new, |probe| {
                probe
                    .chapters
                    .iter()
                    .map(|chapter| Chapter {
                        time: chapter.start_seconds,
                        title: chapter.title.clone().unwrap_or_default(),
                    })
                    .collect()
            }),
            audio_tracks: count(TrackKind::Audio),
            sub_tracks: count(TrackKind::Subtitle),
            aid: if self.aid_disabled { None } else { self.aid },
            sid: status
                .tracks
                .iter()
                .find(|track| track.kind == TrackKind::Subtitle && track.selected)
                .map(|track| track.id as i64),
        };
        let (width, height) = self.display.unwrap_or((1280, 720));
        osc.update(playback, width, height, Instant::now());
    }

    fn deliver_observers(&mut self) {
        let names: Vec<(u64, String)> = self
            .observers
            .iter()
            .map(|(id, observer)| (*id, observer.name.clone()))
            .collect();
        for (id, name) in names {
            let Ok(value) = properties::get(self, &name) else {
                continue;
            };
            let changed = self
                .observers
                .get(&id)
                .and_then(|observer| observer.last.as_ref())
                != Some(&value);
            if changed {
                if let Some(observer) = self.observers.get_mut(&id) {
                    observer.last = Some(value.clone());
                }
                self.send_event(ipc::event(
                    "property-change",
                    vec![
                        ("id".to_owned(), NativeValue::Int(id as i64)),
                        ("name".to_owned(), NativeValue::String(name)),
                        ("data".to_owned(), value),
                    ],
                ));
            }
        }
    }

    fn send_event(&mut self, event: NativeValue) {
        if let Some(ipc) = self.ipc.as_mut() {
            ipc.send(&event);
        }
    }

    fn defer_end_file(&mut self, reason: &str) {
        self.defer_event(ipc::event(
            "end-file",
            vec![
                ("reason".to_owned(), NativeValue::String(reason.to_owned())),
                ("playlist_entry_id".to_owned(), NativeValue::Int(1)),
            ],
        ));
    }

    fn defer_event(&mut self, event: NativeValue) {
        self.deferred_events.push(event);
    }

    fn flush_deferred(&mut self) {
        let ready = std::mem::take(&mut self.ready_events);
        for event in ready {
            self.send_event(event);
        }
        self.ready_events = std::mem::take(&mut self.deferred_events);
    }

    fn handle_ipc(&mut self, message: NativeValue) {
        let NativeValue::Map(fields) = message else {
            return;
        };
        let request_id = fields.iter().find_map(|(name, value)| {
            if name == "request_id" {
                match value {
                    NativeValue::Int(id) => Some(*id),
                    _ => None,
                }
            } else {
                None
            }
        });
        if fields.iter().any(|(name, _)| name == "invalid") {
            return;
        }
        let Some((_, command)) = fields.iter().find(|(name, _)| name == "command") else {
            return;
        };
        let args = match command {
            NativeValue::Array(values) => values
                .iter()
                .filter_map(|value| match value {
                    NativeValue::String(text) => Some(text.clone()),
                    NativeValue::Int(number) => Some(number.to_string()),
                    NativeValue::Double(number) => Some(number.to_string()),
                    NativeValue::Bool(value) => Some(value.to_string()),
                    _ => None,
                })
                .collect::<Vec<_>>(),
            NativeValue::String(text) => {
                text.split_whitespace().map(str::to_owned).collect()
            }
            _ => return,
        };
        let result = self.command(&args);
        if let Some(request_id) = request_id {
            self.send_event(ipc::reply(request_id, result));
        }
    }

    fn command(&mut self, args: &[String]) -> Result<NativeValue, String> {
        match player_core::command::parse_args(args) {
            Ok(Some(command)) => {
                self.execute_core(command)?;
                return Ok(NativeValue::None);
            }
            Err(error) => return Err(error.to_string()),
            Ok(None) => {}
        }
        let Some((name, rest)) = args.split_first() else {
            return Err("empty command".to_owned());
        };
        match name.as_str() {
            "get_property" => {
                let property = rest.first().ok_or_else(|| "get_property needs a name".to_owned())?;
                properties::get(self, property)
            }
            "set_property" => {
                let property = rest.first().ok_or_else(|| "set_property needs a name".to_owned())?;
                let value = rest.get(1).cloned().unwrap_or_default();
                let value = parse_value(&value);
                properties::set(self, property, &value)?;
                Ok(NativeValue::None)
            }
            "set" => {
                let property = rest.first().ok_or_else(|| "set needs a property".to_owned())?;
                let value = rest.get(1).ok_or_else(|| "set needs a value".to_owned())?;
                properties::set(self, property, &parse_value(value))?;
                Ok(NativeValue::None)
            }
            "loadfile" => {
                let path = rest.first().ok_or_else(|| "loadfile needs a path".to_owned())?;
                let mode = rest.get(1).map(String::as_str).unwrap_or("replace");
                if let Err(message) = self.loadfile(path, mode) {
                    self.unload();
                    self.pending_failure = Some(message);
                }
                Ok(NativeValue::None)
            }
            "loadlist" => {
                let path = rest.first().ok_or_else(|| "loadlist needs a path".to_owned())?;
                let mode = rest.get(1).map(String::as_str).unwrap_or("replace");
                self.loadlist(path, mode)?;
                Ok(NativeValue::None)
            }
            "stop" => {
                self.unload();
                self.idle_sent = false;
                Ok(NativeValue::None)
            }
            "quit" | "quit-watch-later" => {
                self.quit = true;
                Ok(NativeValue::None)
            }
            "seek" => {
                let target = rest.first().ok_or_else(|| "seek needs a target".to_owned())?;
                let seconds = parse_time(target)?;
                let mode = rest.get(1).map(String::as_str).unwrap_or("relative");
                if mode.starts_with("absolute") {
                    self.seek_absolute(seconds);
                } else {
                    self.seek_relative(seconds);
                }
                Ok(NativeValue::None)
            }
            "cycle" => {
                let property = rest.first().ok_or_else(|| "cycle needs a property".to_owned())?;
                match property.as_str() {
                    "pause" => self.set_paused(!self.paused)?,
                    "mute" => self.set_muted(!self.muted),
                    "fullscreen" => self.fullscreen = !self.fullscreen,
                    "sub" => self.cycle_sub()?,
                    _ => return Err(format!("cannot cycle '{property}'")),
                }
                Ok(NativeValue::None)
            }
            "add" => {
                let property = rest.first().ok_or_else(|| "add needs a property".to_owned())?;
                let delta: f64 = rest
                    .get(1)
                    .ok_or_else(|| "add needs a delta".to_owned())?
                    .parse()
                    .map_err(|_| "invalid delta".to_owned())?;
                if property == "volume" {
                    self.set_volume((self.volume + delta) as f32);
                }
                if property == "speed" {
                    self.set_speed(self.speed + delta);
                }
                Ok(NativeValue::None)
            }
            "frame-step" => {
                self.step(true)?;
                Ok(NativeValue::None)
            }
            "frame-back-step" => {
                self.step(false)?;
                Ok(NativeValue::None)
            }
            "observe_property" => {
                let id: i64 = rest
                    .first()
                    .ok_or_else(|| "observe_property needs an id".to_owned())?
                    .parse()
                    .map_err(|_| "invalid observer id".to_owned())?;
                let property = rest
                    .get(1)
                    .ok_or_else(|| "observe_property needs a name".to_owned())?;
                self.observers.insert(
                    id as u64,
                    Observer {
                        name: property.clone(),
                        last: None,
                    },
                );
                Ok(NativeValue::None)
            }
            "unobserve_property" => {
                let id: i64 = rest
                    .first()
                    .ok_or_else(|| "unobserve_property needs an id".to_owned())?
                    .parse()
                    .map_err(|_| "invalid observer id".to_owned())?;
                self.observers.remove(&(id as u64));
                Ok(NativeValue::None)
            }
            "playlist-next" => {
                self.playlist_next()?;
                Ok(NativeValue::None)
            }
            "playlist-prev" => {
                self.playlist_previous()?;
                Ok(NativeValue::None)
            }
            "playlist-remove" => {
                let index: usize = rest
                    .first()
                    .ok_or_else(|| "playlist-remove needs an index".to_owned())?
                    .parse()
                    .map_err(|_| "invalid index".to_owned())?;
                self.playlist_remove(index)?;
                Ok(NativeValue::None)
            }
            "playlist-move" => {
                let from: usize = rest
                    .first()
                    .ok_or_else(|| "playlist-move needs a source".to_owned())?
                    .parse()
                    .map_err(|_| "invalid index".to_owned())?;
                let to: usize = rest
                    .get(1)
                    .ok_or_else(|| "playlist-move needs a target".to_owned())?
                    .parse()
                    .map_err(|_| "invalid index".to_owned())?;
                self.playlist.move_entry(from, to);
                Ok(NativeValue::None)
            }
            "playlist-clear" => {
                if self.backend.is_some() {
                    self.playlist.keep_current();
                } else {
                    self.playlist.clear();
                }
                Ok(NativeValue::None)
            }
            "playlist-play-index" => {
                let index: usize = rest
                    .first()
                    .ok_or_else(|| "playlist-play-index needs an index".to_owned())?
                    .parse()
                    .map_err(|_| "invalid index".to_owned())?;
                self.play_first(index..self.playlist.count())?;
                Ok(NativeValue::None)
            }
            "keypress" => {
                let key = rest.first().ok_or_else(|| "keypress needs a key".to_owned())?;
                self.keypress(key)?;
                Ok(NativeValue::None)
            }
            "keydown" | "keyup" => {
                let key = rest
                    .first()
                    .ok_or_else(|| format!("{name} needs a key"))?;
                if !key.eq_ignore_ascii_case("MBTN_LEFT") {
                    return Err(format!("{name} supports MBTN_LEFT only"));
                }
                self.pointer_button(name == "keydown")?;
                Ok(NativeValue::None)
            }
            "mouse" => {
                let x: f64 = rest
                    .first()
                    .ok_or_else(|| "mouse needs an x coordinate".to_owned())?
                    .parse()
                    .map_err(|_| "invalid mouse x".to_owned())?;
                let y: f64 = rest
                    .get(1)
                    .ok_or_else(|| "mouse needs a y coordinate".to_owned())?
                    .parse()
                    .map_err(|_| "invalid mouse y".to_owned())?;
                self.mouse_move(x, y)?;
                Ok(NativeValue::None)
            }
            "mouse-leave" => {
                if let Some(osc) = &mut self.osc {
                    osc.pointer_leave(Instant::now());
                }
                Ok(NativeValue::None)
            }
            "sub-add" => {
                let path = rest.first().ok_or_else(|| "sub-add needs a path".to_owned())?;
                if let Some(backend) = &self.backend {
                    backend.add_sub(path)?;
                }
                Ok(NativeValue::None)
            }
            "show-text" => {
                let text = rest
                    .first()
                    .ok_or_else(|| "show-text needs a text argument".to_owned())?;
                let duration = match rest.get(1).map(|value| value.parse::<i64>()) {
                    None => DEFAULT_OSD_DURATION,
                    Some(Ok(milliseconds)) if milliseconds < 0 => DEFAULT_OSD_DURATION,
                    Some(Ok(milliseconds)) => Duration::from_millis(milliseconds as u64),
                    Some(Err(_)) => return Err("show-text duration is not an integer".to_owned()),
                };
                self.show_text(text, duration);
                Ok(NativeValue::None)
            }
            "screenshot" => self.write_screenshot(None),
            "screenshot-to-file" => {
                let path = rest
                    .first()
                    .ok_or_else(|| "screenshot-to-file needs a path".to_owned())?;
                let content = match rest.get(1).map(String::as_str) {
                    None | Some("video") => ScreenshotContent::Video,
                    Some("window") => ScreenshotContent::Window,
                    Some(other) => {
                        return Err(format!("screenshot-to-file flags are video or window, not '{other}'"));
                    }
                };
                self.write_screenshot_with(Some(path), content)
            }
            _ => Err(format!("unknown command '{name}'")),
        }
    }

    fn write_screenshot(&mut self, path: Option<&str>) -> Result<NativeValue, String> {
        self.write_screenshot_with(path, ScreenshotContent::Video)
    }

    fn write_screenshot_with(
        &mut self,
        path: Option<&str>,
        content: ScreenshotContent,
    ) -> Result<NativeValue, String> {
        let Some(frame) = self.last_frame.as_ref() else {
            return Err("no video frame is available for a screenshot".to_owned());
        };
        let renderer = match &mut self.screenshot_renderer {
            Some(renderer) => renderer,
            slot @ None => slot.insert(ScreenshotRenderer::open(self.options.gpu_api)?),
        };
        let (width, height) = frame.geometry.display_size(frame.width, frame.height);
        let mut rgba = renderer.render(frame)?;
        if content == ScreenshotContent::Window {
            let backend = self
                .backend
                .as_mut()
                .ok_or_else(|| "no file is loaded".to_owned())?;
            let osc = self.osc.as_mut().and_then(Osc::layers);
            backend.compose(&mut rgba, width, height, osc)?;
        }
        let png = crate::png::encode_png(&rgba, width, height)?;
        match path {
            Some(path) => std::fs::write(path, png)
                .map_err(|error| format!("cannot write {path}: {error}"))?,
            None => {
                crate::png::write_automatic(Path::new("."), &mut self.screenshot_index, &png)?;
            }
        }
        Ok(NativeValue::None)
    }

    fn keypress(&mut self, key: &str) -> Result<(), String> {
        if key.eq_ignore_ascii_case("MBTN_LEFT") {
            self.pointer_button(true)?;
            return self.pointer_button(false);
        }
        if key.eq_ignore_ascii_case("WHEEL_UP") {
            return self.wheel(true);
        }
        if key.eq_ignore_ascii_case("WHEEL_DOWN") {
            return self.wheel(false);
        }
        match key {
            "SPACE" => self.set_paused(!self.paused)?,
            "f" => self.fullscreen = !self.fullscreen,
            "m" => self.set_muted(!self.muted),
            "[" => self.set_speed(self.speed - 0.1),
            "]" => self.set_speed(self.speed + 0.1),
            "." => {
                self.command(&["frame-step".to_owned()])?;
            }
            "q" => self.quit = true,
            "o" => {
                if self.osc.is_some() {
                    self.set_osc_visibility(OscVisibilityChange::Cycle)?;
                }
            }
            "j" => self.cycle_sub()?,
            "RIGHT" => self.seek_relative(5.0),
            "LEFT" => self.seek_relative(-5.0),
            "UP" => self.set_volume((self.volume + 2.0) as f32),
            "DOWN" => self.set_volume((self.volume - 2.0) as f32),
            "9" => self.set_volume((self.volume + 2.0) as f32),
            "0" => self.set_volume((self.volume - 2.0) as f32),
            "F7" => self.playlist_previous()?,
            "F8" => self.set_paused(!self.paused)?,
            "F9" => self.playlist_next()?,
            _ => {}
        }
        Ok(())
    }

    fn pointer_button(&mut self, pressed: bool) -> Result<(), String> {
        let response = self
            .osc
            .as_mut()
            .map_or(Response::Pass, |osc| osc.button(pressed));
        match response {
            Response::Command(command) => self.execute_core(command),
            Response::Pass | Response::Consumed => Ok(()),
        }
    }

    fn wheel(&mut self, up: bool) -> Result<(), String> {
        let response = self.osc.as_mut().map_or(Response::Pass, |osc| osc.wheel(up));
        match response {
            Response::Command(command) => self.execute_core(command),
            Response::Pass | Response::Consumed => Ok(()),
        }
    }

    fn mouse_move(&mut self, x: f64, y: f64) -> Result<(), String> {
        let response = self
            .osc
            .as_mut()
            .map_or(Response::Pass, |osc| osc.pointer_move(x, y, Instant::now()));
        match response {
            Response::Command(command) => self.execute_core(command),
            Response::Pass | Response::Consumed => Ok(()),
        }
    }

    fn execute_core(&mut self, command: CoreCommand) -> Result<(), String> {
        match command {
            CoreCommand::Pause(toggle) => {
                self.set_paused(toggle_value(toggle, self.paused))?;
            }
            CoreCommand::Fullscreen(toggle) => {
                self.fullscreen = toggle_value(toggle, self.fullscreen);
            }
            CoreCommand::Mute(toggle) => {
                self.set_muted(toggle_value(toggle, self.muted));
            }
            CoreCommand::Seek {
                amount,
                mode,
                precision,
            } => {
                let duration = self.probe.as_ref().map_or(0.0, |probe| probe.duration);
                if duration <= 0.0 && matches!(mode, SeekMode::AbsolutePercent | SeekMode::RelativePercent) {
                    return Err("cannot seek to a part of an unknown length".to_owned());
                }
                let precision = match precision {
                    SeekPrecision::Keyframes => EngineSeek::Keyframe,
                    SeekPrecision::Default | SeekPrecision::Exact => EngineSeek::Exact,
                };
                match mode {
                    SeekMode::Absolute => self.seek_to(amount, precision),
                    SeekMode::AbsolutePercent => self.seek_to(duration * amount / 100.0, precision),
                    SeekMode::Relative => self.seek_by(amount, precision),
                    SeekMode::RelativePercent => self.seek_by(duration * amount / 100.0, precision),
                }
            }
            CoreCommand::FrameStep(direction) => {
                self.step(direction > 0)?;
            }
            CoreCommand::Volume(adjust) => {
                let volume = match adjust {
                    Adjust::Set(value) => value,
                    Adjust::Add(delta) => self.volume + delta,
                };
                self.set_volume(volume as f32);
            }
            CoreCommand::Speed(adjust) => {
                let speed = match adjust {
                    Adjust::Set(value) => value,
                    Adjust::Add(delta) => self.speed + delta,
                };
                self.set_speed(speed);
            }
            CoreCommand::Stop => self.unload(),
            CoreCommand::Quit => self.quit = true,
            CoreCommand::LoadFile { path, mode } => {
                let mode = match mode {
                    player_core::command::LoadMode::Replace => "replace".to_owned(),
                    player_core::command::LoadMode::Append => "append".to_owned(),
                    player_core::command::LoadMode::InsertNext => "insert-next".to_owned(),
                    player_core::command::LoadMode::InsertAt(index) => {
                        format!("insert-at:{index}")
                    }
                };
                if let Err(message) = self.loadfile(&path, &mode) {
                    self.unload();
                    self.pending_failure = Some(message);
                }
            }
            CoreCommand::PlaylistNext => self.playlist_next()?,
            CoreCommand::PlaylistPrevious => self.playlist_previous()?,
            CoreCommand::Screenshot => {
                self.write_screenshot(None)?;
            }
            CoreCommand::SubtitleAdd(path) => {
                if let Some(backend) = &self.backend {
                    backend.add_sub(&path)?;
                }
            }
            CoreCommand::SelectTrack { kind, id } => match kind {
                CoreTrackKind::Audio => match id {
                    Some(id) => self.select_audio(id)?,
                    None => self.disable_audio(),
                },
                CoreTrackKind::Subtitle => match id {
                    Some(id) => self.select_sub(Some(id))?,
                    None => self.select_sub(None)?,
                },
                CoreTrackKind::Video => {
                    return Err("video track selection is not supported".to_owned());
                }
            },
            CoreCommand::SelectTrackAuto(kind) => match kind {
                CoreTrackKind::Audio => self.auto_audio(),
                CoreTrackKind::Subtitle => self.select_sub(None)?,
                CoreTrackKind::Video => {}
            },
            CoreCommand::CycleTrack(kind) => match kind {
                CoreTrackKind::Audio => self.cycle_audio()?,
                CoreTrackKind::Subtitle => self.cycle_sub()?,
                CoreTrackKind::Video => {}
            },
            CoreCommand::OscVisibility(change) => self.set_osc_visibility(change)?,
        }
        Ok(())
    }

    fn cycle_sub(&mut self) -> Result<(), String> {
        let status = self.status();
        let all = || status.tracks.iter().filter(|track| track.kind == TrackKind::Subtitle);
        // Those that can be shown.
        let subtitles: Vec<_> = all().filter(|track| track.sub_index.is_some()).collect();
        if subtitles.is_empty() && all().next().is_some() {
            return Err("these subtitles can't be shown: only SubRip is supported".to_owned());
        }
        let current = subtitles.iter().position(|track| track.selected);
        let next = match current {
            Some(index) if index + 1 < subtitles.len() => Some(index + 1),
            Some(_) => None,
            None => Some(0),
        };
        let id = next
            .and_then(|index| subtitles.get(index))
            .map(|track| track.id as i64);
        self.select_sub(id)
    }

    fn cycle_audio(&mut self) -> Result<(), String> {
        let status = self.status();
        let audios: Vec<_> = status
            .tracks
            .iter()
            .filter(|track| track.kind == TrackKind::Audio)
            .collect();
        if audios.is_empty() {
            return Err("no audio tracks".to_owned());
        }
        let current = self
            .aid
            .and_then(|id| audios.iter().position(|track| track.id as i64 == id));
        let next = match current {
            Some(index) if index + 1 < audios.len() => Some(index + 1),
            Some(_) if self.aid_disabled => None,
            Some(_) => None,
            None => Some(0),
        };
        match next.and_then(|index| audios.get(index)) {
            Some(track) => self.select_audio(track.id as i64),
            None => {
                self.disable_audio();
                Ok(())
            }
        }
    }

    fn tui_pump(&mut self) {
        let messages = self.ipc.as_mut().map(IpcServer::poll).unwrap_or_default();
        if !messages.is_empty() {
            for message in messages {
                self.handle_ipc(message);
            }
            self.deliver_observers();
        }
        if let Err(error) = self.tick() {
            eprintln!("player: {}", printable(&error));
            self.quit = true;
        }
    }

    fn playlist_next(&mut self) -> Result<(), String> {
        match self.playlist.next_index() {
            Some(next) => self.play_first(next..self.playlist.count()),
            None => Ok(()),
        }
    }

    /// Without the entry that plays, playback goes on with the one after it.
    fn playlist_remove(&mut self, index: usize) -> Result<(), String> {
        let is_playing = self.backend.is_some() && self.playlist.current() == Some(index);
        self.playlist.remove(index);
        if !is_playing {
            return Ok(());
        }
        self.unload();
        self.play_first(index..self.playlist.count())
    }

    fn playlist_previous(&mut self) -> Result<(), String> {
        match self.playlist.previous_index() {
            // With nothing to open further back, play on from here.
            Some(previous) => self.play_first((0..=previous).rev().chain(previous + 1..self.playlist.count())),
            None => Ok(()),
        }
    }
}

impl TuiPlayer for App {
    fn snapshot(&mut self) -> Snapshot {
        self.tui_pump();
        let status = self.status();
        let path = self
            .playlist
            .current_entry()
            .map(|entry| entry.path.clone())
            .unwrap_or_default();
        let probe = self.probe.as_ref();
        let title = metadata_value(probe, "title").unwrap_or_else(|| {
            path.file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_else(|| "NO FILE".to_owned())
        });
        let artist = ["artist", "album_artist", "albumartist"]
            .iter()
            .find_map(|key| metadata_value(probe, key))
            .unwrap_or_default();
        let album = metadata_value(probe, "album").unwrap_or_default();
        let year = ["date", "year"]
            .iter()
            .find_map(|key| metadata_value(probe, key))
            .map(|date| date.chars().take(4).collect())
            .unwrap_or_default();
        let format = probe
            .map(|probe| probe.format.clone())
            .unwrap_or_default();
        let duration = probe.map(|probe| probe.duration).unwrap_or(0.0);
        Snapshot {
            path: path.clone(),
            track: Track {
                title,
                artist,
                album,
                year,
                format,
            },
            pos: status.position,
            duration,
            playing: !self.paused && !path.as_os_str().is_empty(),
            volume: self.volume / 100.0,
            muted: self.muted,
            failure: self.failure.as_ref().map(|(text, _)| text.clone()),
        }
    }

    fn control(&mut self, control: Control) -> Result<(), String> {
        self.failure = None;
        match control {
            Control::Pause => self.set_paused(!self.paused),
            Control::Seek(delta) => {
                self.seek_relative(delta as f64);
                Ok(())
            }
            Control::Volume(delta) => {
                self.set_volume((self.volume + delta as f64).clamp(0.0, 100.0) as f32);
                Ok(())
            }
            Control::Mute => {
                self.set_muted(!self.muted);
                Ok(())
            }
            Control::Next => self.playlist_next(),
            Control::Previous => self.playlist_previous(),
            Control::Restart => {
                self.seek_absolute(0.0);
                Ok(())
            }
            Control::Quit => {
                self.quit = true;
                Ok(())
            }
        }
    }

    fn cover_art(&mut self, path: &Path) -> Option<Cover> {
        if self.options.disable_art {
            return None;
        }
        crate::art::cover_art(path)
    }

    fn shutdown(&mut self) -> bool {
        self.quit
    }
}

/// Fills in the `${property}` parts of `template`. The user wrote the template, so its own control characters are
/// kept; the values can come from a file, so theirs are not.
fn expand_message(app: &App, template: &str) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find('}') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let name = &after[..end];
        match properties::get(app, name) {
            Ok(NativeValue::String(value)) => out.push_str(&printable(&value)),
            Ok(NativeValue::Int(value)) => out.push_str(&value.to_string()),
            Ok(NativeValue::Double(value)) => out.push_str(&value.to_string()),
            Ok(NativeValue::Bool(value)) => out.push_str(if value { "yes" } else { "no" }),
            _ => {}
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

/// The files that can be played, and the sound tracks of each. The others are told of.
fn open_sound_files(paths: &[PathBuf]) -> (Vec<PathBuf>, Vec<Vec<player_media::StreamInfo>>) {
    let open = |path: &PathBuf| {
        let mut streams = properties::probe(path)?.streams;
        streams.retain(|stream| stream.kind == player_media::StreamKind::Audio);
        if streams.is_empty() { Err("it has no sound".to_owned()) } else { Ok((path.clone(), streams)) }
    };
    let tell = |path: &PathBuf, error: String| {
        eprintln!("player: cannot load audio {}: {}", printable(&path.to_string_lossy()), printable(&error));
    };
    paths.iter().filter_map(|path| open(path).map_err(|error| tell(path, error)).ok()).unzip()
}

fn local_inputs(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut kept = Vec::new();
    for path in paths {
        match classify_input(&path, false) {
            Ok(InputPath::Local(path)) => kept.push(path),
            Err(error) => eprintln!("{error}"),
        }
    }
    kept
}

fn metadata_value(probe: Option<&Probe>, name: &str) -> Option<String> {
    probe.and_then(|probe| {
        probe
            .metadata
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.clone())
            .filter(|value| !value.is_empty())
    })
}

fn parse_value(value: &str) -> NativeValue {
    match value {
        "yes" | "true" => NativeValue::Bool(true),
        "no" | "false" => NativeValue::Bool(false),
        _ => match value.parse::<i64>() {
            Ok(number) => NativeValue::Int(number),
            Err(_) => match value.parse::<f64>() {
                Ok(number) => NativeValue::Double(number),
                Err(_) => NativeValue::String(value.to_owned()),
            },
        },
    }
}

fn parse_time(value: &str) -> Result<f64, String> {
    if let Some(percent) = value.strip_suffix('%') {
        return percent
            .parse()
            .map_err(|_| "invalid percent".to_owned());
    }
    if let Some(rest) = value.strip_prefix('+') {
        return rest.parse().map_err(|_| "invalid time".to_owned());
    }
    if let Some(rest) = value.strip_prefix('-') {
        return Ok(-rest.parse::<f64>().map_err(|_| "invalid time".to_owned())?);
    }
    value.parse().map_err(|_| "invalid time".to_owned())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EndAction {
    Pause,
    Next,
    Replay,
    Unload,
}

#[derive(Debug)]
enum LoadError {
    /// This playlist entry cannot be opened. Another one may be fine.
    Entry(String),
    /// The player cannot go on, whatever the entry.
    Player(String),
}

fn end_action(tui: bool, keep_open: bool, has_next: bool, failed: bool, duration: f64) -> EndAction {
    if has_next {
        EndAction::Next
    } else if keep_open {
        EndAction::Pause
    } else if tui && !failed && duration > 0.0 {
        EndAction::Replay
    } else {
        EndAction::Unload
    }
}

fn toggle_value(toggle: Toggle, current: bool) -> bool {
    match toggle {
        Toggle::Toggle => !current,
        Toggle::Set(value) => value,
    }
}

#[cfg(target_os = "macos")]
pub fn run_program(args: &[OsString]) -> Result<(), String> {
    if let Some(result) = crate::thumbnail::run_subcommand(args) {
        return result;
    }
    if options::help_requested(args) {
        print!("{}", options::help());
        return Ok(());
    }
    let args = environment_args(args)?;
    if !may_open_window(&args) {
        return run(&args);
    }
    let mut result = Ok(());
    player_display::run_with_app_kit(|| result = run(&args))?;
    result
}

#[cfg(not(target_os = "macos"))]
pub fn run_program(args: &[OsString]) -> Result<(), String> {
    if let Some(result) = crate::thumbnail::run_subcommand(args) {
        return result;
    }
    if options::help_requested(args) {
        print!("{}", options::help());
        return Ok(());
    }
    run(&environment_args(args)?)
}

fn environment_args(args: &[OsString]) -> Result<Vec<OsString>, String> {
    let environment = std::env::var(options::ENVIRONMENT).ok();
    options::with_environment(environment.as_deref(), args)
}

#[cfg(target_os = "macos")]
fn may_open_window(args: &[OsString]) -> bool {
    options::parse(args).is_ok_and(|options| {
        !options.list_protocols && !options.tui && !options.null_video && !options.no_video
    })
}

pub fn run(args: &[OsString]) -> Result<(), String> {
    let options = match options::parse(args) {
        Ok(options) => options,
        Err(message) if message == "__version__" => {
            std::println!("player mpv-compatible {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Err(message) if message == "__help__" => {
            print!("{}", options::help());
            return Ok(());
        }
        Err(message) => return Err(message),
    };
    if options.list_protocols {
        std::println!("file://");
        return Ok(());
    }
    let mut app = App::new(options);
    app.run()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScreenshotContent {
    Video,
    Window,
}

struct ScreenshotRenderer {
    // Field order is the drop order: the renderer must be destroyed before the
    // GPU device that owns it.
    renderer: Renderer,
    device: Gpu,
}

impl ScreenshotRenderer {
    fn open(api: GpuApi) -> Result<Self, String> {
        let device = Gpu::headless(api)?;
        let renderer = device.create_renderer()?;
        Ok(ScreenshotRenderer { renderer, device })
    }

    fn render(&mut self, frame: &PresentedFrame) -> Result<Vec<u8>, String> {
        let (width, height) = frame.geometry.display_size(frame.width, frame.height);
        #[cfg(target_os = "macos")]
        if let Some(surface) = frame.surface()
            && let Some(image) = player_output::render_surface_frame(&self.device, &self.renderer,
                surface, FrameSpec::new(frame.layout, frame.color).with_geometry(frame.geometry),
                (frame.width as i32, frame.height as i32), (width as i32, height as i32))?
        {
            return Ok(image);
        }
        frame.with_software_planes(|layout, planes| {
            render_frame(
                &self.device, &self.renderer,
                FrameSpec::new(layout, frame.color).with_geometry(frame.geometry),
                planes, (width as i32, height as i32), None,
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_resize_reflows_osc_before_the_next_playback_update() {
        let mut app = App::new(Options::default());
        for (width, height) in [(1280, 720), (1024, 640)] {
            app.set_display(width, height);
            let (stable, dynamic) = app.osc.as_mut().unwrap().layers().unwrap();
            for layer in [stable, dynamic] {
                assert_eq!((layer.width, layer.height), (width, height));
            }
        }
    }

    #[test]
    fn unloading_clears_the_previous_files_frame() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.work/fixtures");
        let mut app = App::new(Options::default());
        app.last_frame = crate::art::gui_cover(root.join("audio-cover.flac").to_str().unwrap()).unwrap();
        assert!(app.last_frame.is_some());
        app.unload();
        assert!(app.last_frame.is_none());
        assert!(app.write_screenshot(None).is_err());
    }

    #[test]
    fn a_window_is_black_only_when_there_is_no_picture_to_come() {
        let mut app = App::new(Options { null_audio: true, null_video: true, quiet: true, idle: true, ..Options::default() });
        assert!(app.wants_black(), "nothing plays");
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.work/fixtures");
        for (name, is_black) in [("audio-flac.flac", true), ("audio-cover.flac", false), ("h264.mp4", false), ("audio-wav.wav", true)] {
            app.playlist = playlist::Playlist::default();
            app.playlist.push(playlist::Entry { path: root.join(name), title: None });
            app.playlist.set_current(Some(0));
            app.probe = Some(properties::probe(&root.join(name)).unwrap());
            app.last_frame = crate::art::gui_cover(root.join(name)).unwrap();
            assert_eq!(app.wants_black(), is_black, "{name}");
            app.unload();
        }
        app.options.idle = false;
        assert!(!app.wants_black(), "the last picture stays between two files");
    }

    #[test]
    fn a_window_has_the_title_of_what_plays() {
        let mut app = App::new(Options::default());
        assert_eq!(app.window_title(), "player");
        for (index, (title, wanted)) in [
            (None, "film.mkv".to_owned()),
            (Some("Der Film \u{e9}".to_owned()), "Der Film \u{e9}".to_owned()),
            (Some("a\0b\n".to_owned()), "ab".to_owned()),
            (Some("\u{1f600}".repeat(5000)), "\u{1f600}".repeat(500)),
        ]
        .into_iter()
        .enumerate()
        {
            app.playlist.push(playlist::Entry { path: "/films/film.mkv".into(), title });
            app.playlist.set_current(Some(index));
            assert_eq!(app.window_title(), wanted);
        }
    }

    #[test]
    fn full_screen_follows_the_window() {
        let mut app = App::new(Options::default());
        // The key asks for it, and the window follows a little later.
        (app.fullscreen, app.applied_fullscreen) = (true, true);
        app.follow_fullscreen(false);
        assert!(app.fullscreen, "not there yet");
        app.follow_fullscreen(true);
        assert!(app.fullscreen);
        // The system ends it.
        app.follow_fullscreen(false);
        assert_eq!((app.fullscreen, app.applied_fullscreen), (false, false));
        // The system starts it.
        app.follow_fullscreen(true);
        assert_eq!((app.fullscreen, app.applied_fullscreen), (true, true));
    }

    #[test]
    fn volume_mute_and_pause_stay_for_the_next_file() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.work/fixtures");
        let mut app = App::new(Options { null_audio: true, quiet: true, ..Options::default() });
        for name in ["audio-wav.wav", "audio-mono.wav"] {
            app.playlist.push(playlist::Entry { path: root.join(name), title: None });
        }
        app.playlist.set_current(Some(0));
        app.load_current().unwrap();
        app.set_volume(30.0);
        app.set_muted(true);
        app.set_paused(true).unwrap();
        app.playlist.set_current(Some(1));
        app.load_current().unwrap();
        assert_eq!((app.volume, app.muted, app.paused), (30.0, true, true));
        let status = app.status();
        assert!((status.volume - 0.3).abs() < 1e-6 && status.muted, "{status:?}");
    }

    fn fixture(name: &str) -> String {
        format!("{}/../player-media/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))
    }

    fn film_options() -> Options {
        let hwdec = "no".to_owned();
        Options { null_audio: true, null_video: true, quiet: true, pause: true, hwdec, ..Options::default() }
    }

    /// The state after all commands so far: only adding subtitles waits for the engine.
    fn settled(app: &App) -> EngineStatus {
        assert!(app.backend.as_ref().unwrap().add_sub("no-such-file.srt").is_err());
        app.status()
    }

    fn selected(status: &EngineStatus, kind: TrackKind) -> Option<usize> {
        status.tracks.iter().find(|track| track.kind == kind && track.selected).map(|track| track.id)
    }

    #[test]
    fn a_film_starts_with_the_tracks_that_it_marks() {
        let mut app = App::new(film_options());
        for (name, codec, subs) in [
            ("second-tracks.mkv", "aac", Some(2)),
            ("second-tracks.mp4", "aac", None),
            // Neither of these marks one alone.
            ("two-sounds.mkv", "aac", None),
        ] {
            app.open_files(vec![fixture(name)], false).unwrap();
            let id = if name == "two-sounds.mkv" { 1 } else { 2 };
            let status = settled(&app);
            assert_eq!((app.aid, selected(&status, TrackKind::Audio)), (Some(id), Some(id as usize)), "{name}");
            assert_eq!(selected(&status, TrackKind::Subtitle), subs, "{name}");
            assert_eq!(app.audio_stream().unwrap().codec_name, codec, "{name}");
        }
    }

    #[test]
    fn a_film_starts_with_the_sound_of_the_first_audio_file() {
        // The first two are left out: there is no such file, and no sound.
        let audio_files = ["none.mp3", "geometry-rotated.mp4", "mp3.mp4", "sound-96k.mp4"].map(|name| PathBuf::from(fixture(name)));
        let mut app = App::new(Options { audio_files: audio_files.to_vec(), ..film_options() });
        for (name, own) in [("second-tracks.mkv", 2), ("geometry-rotated.mp4", 0)] {
            app.open_files(vec![fixture(name)], false).unwrap();
            let check = |app: &App, id: i64, codec: &str| {
                let deadline = Instant::now() + Duration::from_secs(5);
                while selected(&app.status(), TrackKind::Audio) != Some(id as usize) {
                    assert!(Instant::now() < deadline, "{name}: track {id} never played");
                    std::thread::sleep(Duration::from_millis(5));
                }
                let status = app.status();
                assert_eq!(app.aid, Some(id), "{name}");
                assert_eq!(app.audio_stream().unwrap().codec_name, codec, "{name}");
                let external: Vec<bool> = status.tracks.iter().filter(|track| track.kind == TrackKind::Audio).map(|track| track.external).collect();
                assert_eq!(external, [vec![false; own as usize], vec![true; 2]].concat(), "{name}");
            };
            check(&app, own + 1, "mp3");
            app.select_audio(own + 2).unwrap();
            check(&app, own + 2, "aac");
            assert!(app.select_audio(own + 3).is_err());
        }
        app.select_audio(1).unwrap();
        app.open_files(vec![fixture("second-tracks.mkv")], false).unwrap();
        assert_eq!(app.aid, Some(3));
    }

    #[test]
    fn a_choice_of_subtitles_goes_before_what_the_film_marks() {
        let outside = std::env::temp_dir().join(format!("outside-{}.srt", std::process::id()));
        std::fs::write(&outside, "1\n00:00:00,000 --> 00:00:01,000\noutside\n").unwrap();
        for (sid, sub_files, wanted) in [
            (None, vec![], Some(2)),
            (Some("1"), vec![], Some(1)),
            (Some("no"), vec![], None),
            (Some("7"), vec![], None),
            (None, vec![outside.clone()], Some(3)),
            (Some("1"), vec![outside.clone()], Some(1)),
            (Some("no"), vec![outside.clone()], None),
        ] {
            let count = 2 + sub_files.len();
            let options = Options { sid: sid.map(str::to_owned), sub_files, ..film_options() };
            let mut app = App::new(options);
            app.open_files(vec![fixture("second-tracks.mkv")], false).unwrap();
            let status = settled(&app);
            assert_eq!(status.tracks.iter().filter(|track| track.kind == TrackKind::Subtitle).count(), count);
            assert_eq!(selected(&status, TrackKind::Subtitle), wanted, "{sid:?}, {count} subtitles");
        }
        std::fs::remove_file(outside).unwrap();
    }

    #[test]
    fn every_press_of_a_key_counts_while_the_player_is_busy() {
        let mut app = App::new(Options { volume: 40.0, ..film_options() });
        app.open_files(vec![fixture("chirp.mp4")], false).unwrap();
        for _ in 0..5 {
            for key in ["RIGHT", "LEFT", "UP", "]", "m"] {
                app.keypress(key).unwrap();
                app.tick().unwrap();
            }
        }
        let check = |app: &App| {
            assert_eq!((app.volume, (app.speed * 10.0).round(), app.muted), (50.0, 15.0, true));
        };
        check(&app);
        let deadline = Instant::now() + Duration::from_secs(5);
        while (app.status().volume - 0.5).abs() > 1e-6 || (app.status().speed - 1.5).abs() > 1e-6 || !app.status().muted {
            assert!(Instant::now() < deadline, "{:?}", app.status());
            app.tick().unwrap();
            std::thread::sleep(Duration::from_millis(5));
        }
        app.tick().unwrap();
        check(&app);
    }

    #[test]
    fn what_a_key_or_a_dropped_file_cannot_do_leaves_the_film_playing() {
        let folder = std::env::temp_dir().join(format!("dropped-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("empty")).unwrap();
        let path = |name: &str| folder.join(name).to_str().unwrap().to_owned();
        std::fs::write(path("outside.SRT"), "1\n00:00:00,000 --> 00:00:01,000\noutside\n").unwrap();
        std::fs::write(path("no-times.srt"), "text\n").unwrap();
        // The film's own subtitles are of a kind that no reader knows.
        let film = std::fs::read(fixture("second-tracks.mkv")).unwrap();
        let mut unknown = film.clone();
        let codec = b"S_TEXT/UTF8";
        for at in 0..unknown.len() - codec.len() {
            if unknown[at..].starts_with(codec) {
                unknown[at..][..codec.len()].copy_from_slice(b"S_TEXT/ASS\0");
            }
        }
        std::fs::write(path("unknown.mkv"), unknown).unwrap();

        let mut app = App::new(film_options());
        app.open_files(vec![path("unknown.mkv")], false).unwrap();
        let subtitle = |app: &App| selected(&settled(app), TrackKind::Subtitle);
        let drop = |app: &mut App, names: &[&str], append| {
            app.host_event(HostEvent::OpenFiles { paths: names.iter().map(|name| path(name)).collect(), append }).unwrap();
        };
        let key = |app: &mut App| app.host_event(HostEvent::Key { name: "j".to_owned(), pressed: true }).unwrap();
        key(&mut app);
        assert!(app.backend.as_mut().unwrap().has_message());
        assert_eq!(subtitle(&app), None);
        for names in [&["empty"][..], &["no-times.srt"]] {
            for append in [false, true] {
                drop(&mut app, names, append);
                assert_eq!((app.playlist.count(), app.backend.is_some(), app.unopened), (1, true, 0), "{names:?}");
            }
        }
        // Subtitles alone go to the film, and `j` passes over those that can't be shown.
        app.select_sub(None).unwrap();
        drop(&mut app, &["outside.SRT"], false);
        assert_eq!((app.playlist.count(), subtitle(&app), app.subs_disabled), (1, Some(3), false));
        key(&mut app);
        assert_eq!(subtitle(&app), None);
        key(&mut app);
        assert_eq!(subtitle(&app), Some(3));
        // What can be opened is, beside what can't.
        drop(&mut app, &["empty", "unknown.mkv"], true);
        assert_eq!((app.playlist.count(), app.backend.is_some()), (2, true));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn subtitles_that_are_turned_off_stay_off_for_the_next_file() {
        let mut app = App::new(film_options());
        app.open_files(vec![fixture("second-tracks.mkv"); 3], false).unwrap();
        assert_eq!(selected(&settled(&app), TrackKind::Subtitle), Some(2));
        app.select_sub(None).unwrap();
        app.set_sub_visible(false);
        app.playlist_next().unwrap();
        assert_eq!(selected(&settled(&app), TrackKind::Subtitle), None);
        assert!(!app.subs_visible && !app.backend.as_ref().unwrap().sub_visible());
        app.select_starting_sub();
        app.playlist_next().unwrap();
        assert_eq!(selected(&settled(&app), TrackKind::Subtitle), Some(2));
    }

    #[test]
    fn a_resumed_player_plays_the_next_file_in_spite_of_the_pause_option() {
        let sound = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.work/fixtures/audio-wav.wav");
        let mut app = App::new(Options { null_audio: true, quiet: true, pause: true, ..Options::default() });
        app.open_files(vec![sound.to_str().unwrap().to_owned(); 2], false).unwrap();
        assert!(app.paused);
        app.set_paused(false).unwrap();
        app.playlist_next().unwrap();
        assert_eq!((app.paused, app.playlist.current()), (false, Some(1)));
    }

    #[test]
    fn removing_the_playing_entry_plays_the_next_one() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.work/fixtures");
        let path = |name: &str| fixtures.join(name).to_str().unwrap().to_owned();
        let command = |app: &mut App, words: &[&str]| {
            app.command(&words.iter().map(|word| word.to_string()).collect::<Vec<_>>()).unwrap();
        };
        let mut app = App::new(Options { null_audio: true, quiet: true, ..Options::default() });
        app.open_files(vec![path("audio-wav.wav"), "/no/such/1.wav".to_owned(), path("audio-mono.wav")], false).unwrap();
        command(&mut app, &["playlist-remove", "0"]);
        let playing = |app: &App| app.backend.is_some().then(|| app.playlist.current_entry().unwrap().path.clone());
        assert_eq!((playing(&app), app.playlist.current(), app.unopened), (Some(path("audio-mono.wav").into()), Some(1), 1));
        command(&mut app, &["playlist-remove", "0"]);
        assert_eq!((playing(&app), app.playlist.current()), (Some(path("audio-mono.wav").into()), Some(0)));
        command(&mut app, &["playlist-remove", "0"]);
        assert_eq!((playing(&app), app.playlist.count()), (None, 0));
    }

    #[test]
    fn clearing_the_playlist_keeps_the_playing_entry() {
        let sound = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.work/fixtures/audio-wav.wav");
        let sound = sound.to_str().unwrap();
        let mut app = App::new(Options { null_audio: true, quiet: true, ..Options::default() });
        app.open_files(vec![sound.to_owned(); 3], false).unwrap();
        app.playlist_next().unwrap();
        app.command(&["playlist-clear".to_owned()]).unwrap();
        assert_eq!((app.backend.is_some(), app.playlist.count(), app.playlist.current()), (true, 1, Some(0)));
        app.loadfile(sound, "append").unwrap();
        assert_eq!(app.playlist.next_index(), Some(1));
        app.unload();
        app.command(&["playlist-clear".to_owned()]).unwrap();
        assert_eq!(app.playlist.count(), 0);
    }

    #[test]
    fn entries_that_cannot_be_opened_are_passed_over() {
        let sound = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.work/fixtures/audio-wav.wav");
        let mut app = App::new(Options { null_audio: true, quiet: true, ..Options::default() });
        for path in ["/no/such/1.wav", sound.to_str().unwrap(), "/no/such/2.wav", sound.to_str().unwrap(), "/no/such/3.wav"] {
            app.playlist.push(playlist::Entry { path: path.into(), title: None });
        }
        app.play_first(0..5).unwrap();
        assert_eq!((app.playlist.current(), app.backend.is_some(), app.unopened), (Some(1), true, 1));
        app.playlist_next().unwrap();
        assert_eq!((app.playlist.current(), app.backend.is_some(), app.unopened), (Some(3), true, 2));
        app.playlist_previous().unwrap();
        assert_eq!((app.playlist.current(), app.backend.is_some(), app.unopened), (Some(1), true, 3));
        // The first entry is bad, so there is nothing further back.
        app.playlist_previous().unwrap();
        assert_eq!((app.playlist.current(), app.backend.is_some(), app.unopened), (Some(1), true, 4));
        app.play_first(4..5).unwrap();
        assert_eq!((app.backend.is_some(), app.unopened), (false, 5));
        assert_eq!(app.unopened_result(), Err("5 files could not be opened".to_owned()));
    }

    #[test]
    fn the_terminal_player_says_why_a_file_does_not_play_until_a_key_or_the_file_after_next() {
        let sound = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.work/fixtures/audio-wav.wav");
        let sound = sound.to_str().unwrap();
        let mut app = App::new(Options { tui: true, null_audio: true, quiet: true, ..Options::default() });
        for path in [sound, "/no/such/2.wav", sound, sound, "/no/such/5\x1b.wav"] {
            app.playlist.push(playlist::Entry { path: path.into(), title: None });
        }
        let failure = |app: &mut App| TuiPlayer::snapshot(app).failure.unwrap_or_default();
        app.play_first(0..5).unwrap();
        assert_eq!(failure(&mut app), "");
        app.playlist_next().unwrap();
        assert_eq!(app.playlist.current(), Some(2));
        assert!(failure(&mut app).starts_with("failed to open 2.wav: "), "{}", failure(&mut app));
        app.playlist_next().unwrap();
        assert_eq!((app.playlist.current(), failure(&mut app)), (Some(3), String::new()));
        TuiPlayer::control(&mut app, Control::Next).unwrap();
        assert!(app.backend.is_none());
        assert!(failure(&mut app).starts_with("failed to open 5\\u{1b}.wav: "), "{}", failure(&mut app));
        TuiPlayer::control(&mut app, Control::Mute).unwrap();
        assert_eq!(failure(&mut app), "");
    }

    #[test]
    fn the_terminal_player_says_which_track_is_left_out() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../player-media/tests/fixtures/two-sounds.mkv");
        let mut app = App::new(Options { tui: true, null_audio: true, quiet: true, ..Options::default() });
        app.playlist.push(playlist::Entry { path: path.into(), title: None });
        app.play_first(0..1).unwrap();
        assert_eq!(TuiPlayer::snapshot(&mut app).failure.unwrap(), "cannot play track 2 (A_AC3), so it is left out");
        assert_eq!(app.probe.as_ref().unwrap().streams.len(), 2);
    }

    #[test]
    fn files_added_to_an_idle_player_start_at_the_first_that_opens() {
        let sound = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.work/fixtures/audio-wav.wav");
        let files = |names: &[&str]| names.iter().map(|name| name.to_string()).collect();
        let sound = sound.to_str().unwrap();
        let mut app = App::new(Options { null_audio: true, quiet: true, ..Options::default() });
        app.open_files(files(&["/no/such/1.wav"]), false).unwrap();
        assert_eq!((app.backend.is_some(), app.unopened), (false, 1));
        app.open_files(files(&["/no/such/2.wav", sound, sound, "/no/such/3.wav"]), true).unwrap();
        assert_eq!((app.playlist.current(), app.backend.is_some(), app.unopened), (Some(2), true, 2));
        // Files added while one plays only wait.
        app.open_files(files(&[sound]), true).unwrap();
        assert_eq!((app.playlist.current(), app.playlist.count(), app.unopened), (Some(2), 6, 2));
    }

    #[test]
    fn a_run_that_can_open_nothing_is_an_error() {
        let missing = |name: &str| options::Item::File(name.into());
        let options = Options {
            null_audio: true,
            null_video: true,
            quiet: true,
            files: vec!["/no/such/1.wav".into()],
            items: vec![missing("/no/such/1.wav"), missing("/no/such/2.wav")],
            ..Options::default()
        };
        assert_eq!(App::new(options).run(), Err("2 files could not be opened".to_owned()));
        assert_eq!(App::new(Options::default()).unopened_result(), Ok(()));
    }

    #[test]
    fn messages_escape_control_characters_from_the_file_but_not_from_the_template() {
        let mut app = App::new(Options::default());
        app.playlist.push(playlist::Entry { path: "/m/x\x1b[2J\u{9b}.flac".into(), title: Some("t\x07".to_owned()) });
        app.playlist.set_current(Some(0));
        assert_eq!(expand_message(&app, "\x1b[1m${filename}\x1b[0m\n${media-title}"), "\x1b[1mx\\u{1b}[2J\\u{9b}.flac\x1b[0m\nt\\u{7}");
    }

    #[test]
    fn a_name_that_is_not_utf8_is_shown_with_replacement_characters() {
        use std::os::unix::ffi::OsStrExt;
        let path = Path::new(std::ffi::OsStr::from_bytes(b"/m/caf\xe9.wav"));
        let mut app = App::new(Options { quiet: true, ..Options::default() });
        app.playlist.push(playlist::Entry { path: path.to_owned(), title: None });
        app.playlist.set_current(Some(0));
        assert_eq!(expand_message(&app, "${path} ${filename} ${media-title}"), "/m/caf\u{fffd}.wav caf\u{fffd}.wav caf\u{fffd}.wav");
        let snapshot = TuiPlayer::snapshot(&mut app);
        assert_eq!((snapshot.path.as_path(), snapshot.track.title.as_str()), (path, "caf\u{fffd}"));
        app.play_first(0..1).unwrap();
        let shown = TuiPlayer::snapshot(&mut app).failure.unwrap();
        assert!(shown.starts_with("failed to open caf\u{fffd}.wav: "), "{shown}");
    }

    #[test]
    fn disable_art_suppresses_the_tui_cover() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.work/fixtures");
        let path = root.join("audio-cover.flac");
        let mut enabled = App::new(Options::default());
        assert!(TuiPlayer::cover_art(&mut enabled, &path).is_some());
        let mut disabled = App::new(Options { disable_art: true, ..Options::default() });
        assert!(TuiPlayer::cover_art(&mut disabled, &path).is_none());
    }

    #[test]
    fn tui_replays_a_finished_track_with_no_next_entry() {
        assert_eq!(
            end_action(true, false, false, false, 180.0),
            EndAction::Replay
        );
    }

    /// In the terminal player the last file starts again, unless it is gone by then.
    #[test]
    fn the_end_is_reported_once_when_a_replay_fails() {
        let is_end = |event: &NativeValue| {
            matches!(event, NativeValue::Map(fields) if fields[0].1 == NativeValue::String("end-file".to_owned()))
        };
        let sound = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.work/fixtures/audio-wav.wav");
        let directory = std::env::temp_dir().join(format!("play-replay-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("sound.wav");
        for is_gone in [false, true] {
            std::fs::copy(&sound, &path).unwrap();
            let mut app = App::new(Options { tui: true, null_audio: true, quiet: true, ..Options::default() });
            app.playlist.push(playlist::Entry { path: path.clone(), title: None });
            app.playlist.set_current(Some(0));
            app.load_current().unwrap();
            app.seek_absolute(2.8);
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut ends = 0;
            loop {
                app.tick().unwrap();
                ends += app.deferred_events.iter().filter(|event| is_end(event)).count();
                let status = app.status();
                if is_gone && status.seek_completed_generation == 1 {
                    let _ = std::fs::remove_file(&path);
                }
                let is_over = if is_gone { app.backend.is_none() } else { ends > 0 && !status.ended && status.position < 1.0 };
                if is_over {
                    break;
                }
                assert!(Instant::now() < deadline, "{ends} {status:?}");
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(ends, 1, "is_gone {is_gone}");
        }
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn end_of_track_keeps_explicit_and_playlist_behaviour() {
        assert_eq!(
            end_action(true, true, false, false, 180.0),
            EndAction::Pause
        );
        assert_eq!(
            end_action(true, false, true, false, 180.0),
            EndAction::Next
        );
        // Only the last file is kept open.
        assert_eq!(
            end_action(false, true, true, false, 180.0),
            EndAction::Next
        );
        assert_eq!(
            end_action(false, false, false, false, 180.0),
            EndAction::Unload
        );
    }

    #[test]
    fn a_failed_or_empty_track_is_never_replayed() {
        assert_eq!(
            end_action(true, false, false, true, 180.0),
            EndAction::Unload
        );
        assert_eq!(end_action(true, false, false, false, 0.0), EndAction::Unload);
        assert_eq!(
            end_action(true, false, false, false, f64::NAN),
            EndAction::Unload
        );
    }

    #[test]
    fn in_flight_frames_are_not_counted_as_dropped() {
        assert_eq!(App::superseded(10, Some(8), 1), 1);
        assert_eq!(App::superseded(10, Some(10), 0), 0);
        assert_eq!(App::superseded(10, Some(8), 0), 2);
        assert_eq!(App::superseded(3, Some(5), 1), 0);
    }

    #[test]
    fn frames_drained_without_a_window_are_not_dropped() {
        assert_eq!(App::superseded(240, None, 0), 0);
    }

    #[test]
    fn leaving_the_end_rearms_the_next_end_of_track() {
        let mut app = App::new(Options::default());
        app.end_sent = true;
        app.eof_reached = true;
        app.sync_eof(true, false);
        assert!(app.end_sent && app.eof_reached);
        app.sync_eof(false, false);
        assert!(!app.end_sent && !app.eof_reached);
    }

    #[test]
    fn playback_restart_fires_once_per_completed_seek_generation() {
        let mut app = App::new(Options::default());
        let mut status = EngineStatus {
            seek_generation: 1,
            seek_completed_generation: 1,
            ..EngineStatus::default()
        };
        assert!(app.seek_completion_event(&status).is_some());
        assert!(app.seek_completion_event(&status).is_none());
        status.seek_generation = 2;
        status.seek_completed_generation = 1;
        assert!(
            app.seek_completion_event(&status).is_none(),
            "a newer seek has not completed yet"
        );
        status.seek_completed_generation = 2;
        assert!(app.seek_completion_event(&status).is_some());
        status.seek_generation = 4;
        status.seek_completed_generation = 4;
        assert!(
            app.seek_completion_event(&status).is_some(),
            "a superseded generation emits nothing while the newest completes once"
        );
        assert!(app.seek_completion_event(&status).is_none());
    }

    #[test]
    fn eof_reached_survives_the_keep_open_pause() {
        let mut app = App::new(Options::default());
        app.end_sent = true;
        app.eof_reached = true;
        app.sync_eof(false, true);
        assert!(app.eof_reached, "a keep-open pause does not leave the end");
        assert!(!app.end_sent);
        app.seek_absolute(0.0);
        assert!(!app.eof_reached, "a seek leaves the end");
    }
}
