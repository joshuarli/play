//! What a held key, a turned wheel and a pointer at rest ask for, from the events of a window.

use std::time::{Duration, Instant};

/// Whether a key does its work over and over while it is held. One that switches something does it once.
pub fn repeats(key: &str) -> bool {
    matches!(key, "LEFT" | "RIGHT" | "UP" | "DOWN" | "9" | "0" | "[" | "]" | ".")
}

/// Repeats the key that is held down. A Wayland compositor only says how fast.
pub struct KeyRepeat {
    delay: Duration,
    interval: Option<Duration>,
    held: Option<(String, Instant)>,
}

impl Default for KeyRepeat {
    fn default() -> Self {
        Self { delay: Duration::from_millis(500), interval: Some(Duration::from_millis(40)), held: None }
    }
}

impl KeyRepeat {
    /// So many a second, after so many milliseconds. With a rate of 0 no key repeats.
    pub fn set(&mut self, rate: i32, delay: i32) {
        self.delay = Duration::from_millis(delay.max(0) as u64);
        self.interval = (rate > 0).then(|| Duration::from_secs(1) / rate as u32);
    }

    pub fn press(&mut self, key: &str, now: Instant) {
        self.held = (repeats(key) && self.interval.is_some()).then(|| (key.to_owned(), now + self.delay));
    }

    pub fn release(&mut self, key: &str) {
        self.held.take_if(|(held, _)| held == key);
    }

    pub fn release_all(&mut self) {
        self.held = None;
    }

    /// The held key, if it is time for it again. What a slow round missed isn't made up for.
    pub fn due(&mut self, now: Instant) -> Option<String> {
        let interval = self.interval?;
        let (key, at) = self.held.as_mut().filter(|(_, at)| *at <= now)?;
        *at = now + interval;
        Some(key.clone())
    }
}

/// How far a wheel turns, or fingers move on a touchpad, for one step. A notch of a wheel is 10 or 15.
const STEP: f64 = 10.0;

/// Turns small movements of a touchpad into steps, of which each notch of a wheel is one.
#[derive(Default)]
pub struct Wheel {
    turned: f64,
}

impl Wheel {
    /// Returns whether a step goes down, by the sign of `distance`, if there is one.
    pub fn turn(&mut self, distance: f64) -> Option<bool> {
        if self.turned * distance < 0.0 {
            self.turned = 0.0;
        }
        self.turned += distance;
        if self.turned.abs() < STEP {
            return None;
        }
        let is_down = self.turned > 0.0;
        self.turned = if distance.abs() >= STEP { 0.0 } else { self.turned - STEP.copysign(self.turned) };
        Some(is_down)
    }

    /// The fingers are off the touchpad, or the pointer is off the window.
    pub fn stop(&mut self) {
        self.turned = 0.0;
    }
}

/// How long the pointer stays over a film after it has moved.
const POINTER_REST: Duration = Duration::from_secs(1);

/// Tells when to hide the pointer, and when to show it again.
#[derive(Default)]
pub struct PointerRest {
    /// When it last did something in the window. None if it is outside.
    active: Option<Instant>,
    is_hidden: bool,
}

impl PointerRest {
    /// Returns whether to show it.
    pub fn act(&mut self, now: Instant) -> bool {
        self.active = Some(now);
        std::mem::take(&mut self.is_hidden)
    }

    pub fn leave(&mut self) -> bool {
        self.active = None;
        std::mem::take(&mut self.is_hidden)
    }

    /// Returns whether to hide it.
    pub fn is_due(&mut self, now: Instant) -> bool {
        let is_due = !self.is_hidden && self.active.is_some_and(|active| now.duration_since(active) >= POINTER_REST);
        self.is_hidden |= is_due;
        is_due
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_held_key_repeats_until_it_is_let_go() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut keys = KeyRepeat::default();
        keys.set(25, 400);
        keys.press("RIGHT", at(0));
        let count = |keys: &mut KeyRepeat, from: u64, to: u64| (from..to).step_by(5).filter(|ms| keys.due(at(*ms)).is_some()).count();
        assert_eq!(count(&mut keys, 0, 400), 0);
        assert_eq!(count(&mut keys, 400, 1400), 25);
        keys.release("LEFT");
        assert_eq!(keys.due(at(1440)).as_deref(), Some("RIGHT"));
        // A round that took a second brings one more press, not 25.
        assert_eq!(count(&mut keys, 2440, 2445), 1);
        keys.release("RIGHT");
        assert_eq!(count(&mut keys, 2500, 4000), 0);
        // The newest key counts, and one that switches something doesn't repeat.
        keys.press("UP", at(4000));
        keys.press("SPACE", at(4100));
        assert_eq!(count(&mut keys, 4100, 6000), 0);
        keys.press("UP", at(6000));
        keys.release_all();
        assert_eq!(count(&mut keys, 6000, 8000), 0);
        keys.set(0, 400);
        keys.press("UP", at(8000));
        assert_eq!(count(&mut keys, 8000, 9000), 0);
    }

    #[test]
    fn the_pointer_hides_at_rest_and_comes_back() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut pointer = PointerRest::default();
        assert!(!pointer.is_due(at(5000)), "it is outside");
        assert!(!pointer.act(at(5000)), "it shows already");
        assert!(!pointer.is_due(at(5900)));
        assert!(pointer.is_due(at(6000)));
        assert!(!pointer.is_due(at(9000)), "it is hidden already");
        assert!(pointer.act(at(9000)));
        assert!(!pointer.is_due(at(9500)));
        assert!(!pointer.leave());
        assert!(!pointer.is_due(at(20000)));
    }

    #[test]
    fn a_wheel_steps_once_a_notch_and_a_touchpad_by_the_distance() {
        let steps = |moves: &[f64]| {
            let mut wheel = Wheel::default();
            moves.iter().filter_map(|distance| wheel.turn(*distance)).collect::<Vec<_>>()
        };
        for notch in [10.0, 15.0, 120.0] {
            assert_eq!(steps(&[notch; 4]), [true; 4]);
            assert_eq!(steps(&[-notch, notch]), [false, true]);
        }
        // Forty small movements are 60 long together, not forty steps.
        assert_eq!(steps(&[1.5; 40]), [true; 6]);
        assert_eq!(steps(&[-1.5; 40]), [false; 6]);
        // A change of direction starts anew.
        assert_eq!(steps(&[9.0, -9.0, -1.0]), [false]);
        let mut wheel = Wheel::default();
        assert_eq!(wheel.turn(9.0), None);
        wheel.stop();
        assert_eq!(wheel.turn(9.0), None);
    }
}
