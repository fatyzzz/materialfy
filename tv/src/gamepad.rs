//! Gamepad: mini PCs, Raspberries and TV boxes that don't come with a remote.
use std::time::{Duration, Instant};

use crate::screens::Key;

const WAIT: Duration = Duration::from_millis(420);
const REPEATS: Duration = Duration::from_millis(90);
/// Past this the stick counts as an arrow; it only lets go well back to the center, otherwise it flickers at the edge.
const PRESSED: i32 = 18_000;
const RELEASED: i32 = 9_000;

/// SDL doesn't repeat a held button as it does with a key, so the repeat comes from here.
#[derive(Default)]
pub struct Gamepad {
    held: Option<(Key, Instant)>,
    /// arrow each axis of the left stick is holding
    axes: [Option<Key>; 2],
}

pub fn button(button: u8) -> Option<Key> {
    Some(match button {
        0 => Key::Ok,
        1 | 4 => Key::Back,
        2 => Key::PlayPause,
        3 | 6 => Key::Menu,
        9 => Key::Previous,
        10 => Key::NextTrack,
        11 => Key::Up,
        12 => Key::Down,
        13 => Key::Left,
        14 => Key::Right,
        _ => return None,
    })
}

impl Gamepad {
    pub fn was_pressed(&mut self, key: Key, now: Instant) {
        if matches!(key, Key::Up | Key::Down | Key::Left | Key::Right) {
            self.held = Some((key, now + WAIT));
        }
    }

    pub fn released(&mut self, key: Key) {
        self.held.take_if(|(held, _)| *held == key);
    }

    /// Left stick: 0 is the horizontal axis, 1 the vertical. Returns the arrow when it starts to count.
    pub fn stick(&mut self, axis: usize, value: i32, now: Instant) -> Option<Key> {
        let [less, more] = [[Key::Left, Key::Right], [Key::Up, Key::Down]].get(axis).copied()?;
        let new = match value {
            v if v <= -PRESSED => Some(less),
            v if v >= PRESSED => Some(more),
            v if v.abs() < RELEASED => None,
            _ => self.axes[axis],
        };
        let before = std::mem::replace(&mut self.axes[axis], new);
        if before == new {
            return None;
        }
        if let Some(key) = before {
            self.released(key);
        }
        if let Some(key) = new {
            self.was_pressed(key, now);
        }
        new
    }

    pub fn due_repeat(&mut self, now: Instant) -> Option<Key> {
        let (key, at) = self.held.as_mut().filter(|(_, at)| now >= *at)?;
        *at = now + REPEATS;
        Some(*key)
    }

    pub fn holding(&self) -> bool {
        self.held.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holding_repeats_and_the_stick_does_not_flicker() {
        let (mut m, zero) = (Gamepad::default(), Instant::now());
        assert_eq!(m.stick(1, 20_000, zero), Some(Key::Down));
        assert_eq!(m.stick(1, 15_000, zero), None, "still pressed");
        assert_eq!((m.due_repeat(zero), m.due_repeat(zero + WAIT), m.due_repeat(zero + WAIT)), (None, Some(Key::Down), None));
        assert_eq!(m.stick(1, 100, zero), None);
        assert!(!m.holding());
        m.was_pressed(Key::Ok, zero);
        assert!(!m.holding(), "holding OK opens options, it doesn't repeat");
        assert_eq!((m.stick(5, 30_000, zero), button(0), button(99)), (None, Some(Key::Ok), None));
    }
}
