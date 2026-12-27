use crate::held::{PointerRest, Wheel};
#[cfg(target_os = "linux")]
use crate::held::KeyRepeat;
#[cfg(target_os = "macos")]
use crate::held::repeats;
use player_engine::video::PresentedFrame;
use player_output::{ColorSpec, GpuApi, Overlay, PixelLayout, Plane, VideoGeometry};

#[cfg(target_os = "linux")]
use player_display::{InputEvent, Window};
#[cfg(target_os = "macos")]
use player_display::{MacInput, MacWindow};

pub enum HostEvent {
    Key { name: String, pressed: bool },
    PointerMotion { x: f64, y: f64 },
    PointerButton { pressed: bool },
    Wheel { up: bool },
    PointerLeave,
    OpenFiles { paths: Vec<String>, append: bool },
}

pub struct HostWindow {
    #[cfg(target_os = "linux")]
    window: Window,
    #[cfg(target_os = "macos")]
    window: MacWindow,
    #[cfg(target_os = "linux")]
    keys: KeyRepeat,
    wheel: Wheel,
    pointer: PointerRest,
    is_awake: bool,
    presented: u64,
}

impl HostWindow {
    pub fn open(title: &str, width: i32, height: i32, api: GpuApi) -> Result<Self, String> {
        #[cfg(target_os = "linux")]
        {
            let GpuApi::Vulkan = api;
            let window = Window::open(title, width, height)?;
            Ok(HostWindow {
                window,
                keys: KeyRepeat::default(),
                wheel: Wheel::default(),
                pointer: PointerRest::default(),
                is_awake: false,
                presented: 0,
            })
        }
        #[cfg(target_os = "macos")]
        {
            let window = MacWindow::open(title, width, height, api)?;
            Ok(HostWindow {
                window,
                wheel: Wheel::default(),
                pointer: PointerRest::default(),
                is_awake: false,
                presented: 0,
            })
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            let _ = (title, width, height, api);
            Err("no window backend for this platform".to_owned())
        }
    }

    pub fn width(&self) -> i32 {
        self.window.width()
    }

    pub fn height(&self) -> i32 {
        self.window.height()
    }

    pub fn presented(&self) -> u64 {
        self.presented
    }

    pub fn set_title(&mut self, title: &str) {
        self.window.set_title(title);
    }

    pub fn fullscreen(&self) -> bool {
        self.window.fullscreen()
    }

    pub fn set_fullscreen(&mut self, fullscreen: bool) {
        self.window.set_fullscreen(fullscreen);
    }

    pub fn resize(&mut self, width: i32, height: i32) {
        self.window.resize(width, height);
    }

    pub fn poll(&mut self) -> Result<bool, String> {
        self.window.poll()
    }

    /// Keeps the screen on while a film plays.
    pub fn keep_awake(&mut self, awake: bool) {
        if std::mem::replace(&mut self.is_awake, awake) != awake {
            self.window.keep_awake(awake);
        }
    }

    pub fn drain_input(&mut self) -> Result<Vec<HostEvent>, String> {
        let events = self.read_input()?;
        let now = std::time::Instant::now();
        for event in &events {
            let shows = match event {
                HostEvent::PointerMotion { .. } | HostEvent::PointerButton { .. } | HostEvent::Wheel { .. } => self.pointer.act(now),
                HostEvent::PointerLeave => self.pointer.leave(),
                HostEvent::Key { .. } | HostEvent::OpenFiles { .. } => false,
            };
            if shows {
                self.window.show_pointer(true);
            }
        }
        if self.pointer.is_due(now) {
            self.window.show_pointer(false);
        }
        Ok(events)
    }

    fn read_input(&mut self) -> Result<Vec<HostEvent>, String> {
        #[cfg(target_os = "linux")]
        {
            let now = std::time::Instant::now();
            let mut events = Vec::new();
            for event in self.window.drain_input()? {
                match event {
                    InputEvent::Key { code, pressed } => {
                        if let Some(name) = gui_key_name(code) {
                            if pressed {
                                self.keys.press(&name, now);
                            } else {
                                self.keys.release(&name);
                            }
                            events.push(HostEvent::Key { name, pressed });
                        }
                    }
                    InputEvent::KeyRepeat { rate, delay } => self.keys.set(rate, delay),
                    InputEvent::KeyboardLeave => self.keys.release_all(),
                    InputEvent::PointerMotion { x, y } => events.push(HostEvent::PointerMotion { x, y }),
                    InputEvent::PointerButton { button: BTN_LEFT, pressed } => events.push(HostEvent::PointerButton { pressed }),
                    InputEvent::PointerButton { .. } => {}
                    InputEvent::PointerAxis { vertical, value } => {
                        if let Some(is_down) = Some(value).filter(|_| vertical).and_then(|value| self.wheel.turn(value)) {
                            events.push(HostEvent::Wheel { up: !is_down });
                        }
                    }
                    InputEvent::PointerAxisStop => self.wheel.stop(),
                    InputEvent::PointerLeave => {
                        self.wheel.stop();
                        events.push(HostEvent::PointerLeave);
                    }
                }
            }
            events.extend(self.keys.due(now).map(|name| HostEvent::Key { name, pressed: true }));
            Ok(events)
        }
        #[cfg(target_os = "macos")]
        {
            let mut events = Vec::new();
            for event in self.window.drain_input() {
                match event {
                    MacInput::Key {
                        key_code, pressed, repeat, ..
                    } => {
                        if let Some(name) = gui_key_name(key_code as u32).filter(|name| !repeat || repeats(name)) {
                            events.push(HostEvent::Key { name, pressed });
                        }
                    }
                    MacInput::PointerMotion { x, y } => {
                        events.push(HostEvent::PointerMotion { x, y });
                    }
                    MacInput::PointerButton { x, y, pressed } => {
                        events.push(HostEvent::PointerMotion { x, y });
                        events.push(HostEvent::PointerButton { pressed });
                    }
                    MacInput::Scroll { delta_y } => {
                        // It counts the other way round here.
                        if let Some(is_down) = self.wheel.turn(-delta_y) {
                            events.push(HostEvent::Wheel { up: !is_down });
                        }
                    }
                    MacInput::PointerLeave => {
                        self.wheel.stop();
                        events.push(HostEvent::PointerLeave);
                    }
                    MacInput::OpenFiles { paths, append } => {
                        events.push(HostEvent::OpenFiles { paths, append });
                    }
                }
            }
            Ok(events)
        }
    }

    /// Shows black, where there is no picture.
    pub fn present_black(&mut self, overlay: Option<&Overlay<'_>>) -> Result<(), String> {
        const SIZE: usize = 16;
        let plane = Plane { data: &[0; SIZE * SIZE * 4], stride: SIZE * 4, width: SIZE as i32, height: SIZE as i32 };
        self.window.present_planes(PixelLayout::Rgba8, ColorSpec::bt709_full(), &[plane], VideoGeometry::default(), overlay)
    }

    pub fn present(
        &mut self,
        frame: &PresentedFrame,
        overlay: Option<&Overlay<'_>>,
    ) -> Result<(), String> {
        if frame.width == 0 || frame.height == 0 {
            return Ok(());
        }
        #[cfg(target_os = "macos")]
        if let Some(surface) = frame.surface() {
            let spec = player_output::FrameSpec::new(frame.layout, frame.color).with_geometry(frame.geometry);
            self.window.present_surface(surface, spec,
                (frame.width as i32, frame.height as i32), overlay,
                |gpu, renderer, target, size| {
                    frame.with_software_planes(|layout, planes| {
                        let spec = player_output::FrameSpec::new(layout, frame.color).with_geometry(frame.geometry);
                        let target = player_output::RenderTarget {
                            tex: target.fbo, width: size.0, height: size.1, flipped: target.flipped,
                        };
                        player_output::render_to_target(gpu, renderer, spec, planes, target, overlay)
                    })
                })?;
            self.presented += 1;
            return Ok(());
        }
        frame.with_software_planes(|layout, planes| {
            self.window.present_planes(layout, frame.color, planes, frame.geometry, overlay)
        })?;
        self.presented += 1;
        Ok(())
    }
}

#[cfg(target_os = "linux")]
const BTN_LEFT: u32 = 0x110;

#[cfg(target_os = "linux")]
fn gui_key_name(code: u32) -> Option<String> {
    let base = code & 0xffff;
    let name = match base {
        57 => "SPACE",
        16 => "q",
        1 => "ESCAPE",
        33 => "f",
        105 => "LEFT",
        106 => "RIGHT",
        103 => "UP",
        108 => "DOWN",
        50 => "m",
        24 => "o",
        36 => "j",
        52 => ".",
        10 => "9",
        11 => "0",
        26 => "[",
        27 => "]",
        65 => "F7",
        66 => "F8",
        67 => "F9",
        _ => return None,
    };
    Some(name.to_owned())
}

#[cfg(target_os = "macos")]
fn gui_key_name(code: u32) -> Option<String> {
    let base = code & 0xffff;
    let name = match base {
        49 => "SPACE",
        12 => "q",
        53 => "ESCAPE",
        3 => "f",
        123 => "LEFT",
        124 => "RIGHT",
        126 => "UP",
        125 => "DOWN",
        46 => "m",
        31 => "o",
        38 => "j",
        47 => ".",
        25 => "9",
        29 => "0",
        33 => "[",
        30 => "]",
        98 => "F7",
        100 => "F8",
        101 => "F9",
        _ => return None,
    };
    Some(name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every key that the player tells of has to reach it from the window.
    #[test]
    fn every_key_of_the_player_has_a_place_on_the_keyboard() {
        let names: Vec<String> = (0..256).filter_map(gui_key_name).collect();
        for key in [
            "SPACE", "q", "ESCAPE", "f", "m", "o", "j", ".", "9", "0", "[", "]", "LEFT", "RIGHT", "UP", "DOWN", "F7", "F8", "F9",
        ] {
            assert_eq!(names.iter().filter(|name| *name == key).count(), 1, "{key}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn media_function_keys_map_to_f7_f8_f9() {
        assert_eq!(gui_key_name(98).as_deref(), Some("F7"));
        assert_eq!(gui_key_name(100).as_deref(), Some("F8"));
        assert_eq!(gui_key_name(101).as_deref(), Some("F9"));
    }
}
