//! Pure trackpad gesture recognition — no Wayland, no I/O.
//!
//! Fed raw touch events (down / motion / up, each with an id, surface-local
//! position, and millisecond timestamp), it emits [`Action`]s for the output
//! engine to apply. Keeping this layer pure means the whole gesture "brain" is
//! unit-testable on any machine, including one with no touchscreen.
//!
//! Supported gestures:
//! - one finger drag  -> cursor motion (with sensitivity + light acceleration)
//! - one finger tap   -> left click
//! - two finger tap   -> right click
//! - two finger drag  -> scroll (natural direction: content follows the fingers)
//! - three finger tap -> middle click

use std::collections::HashMap;

use crate::config::Config;
use crate::uinput_mouse::MouseButton;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Move(i32, i32),
    Click(MouseButton),
    /// (vertical_notches, horizontal_notches); positive vertical = scroll up.
    Scroll(i32, i32),
    /// Toggle the pad between visible/capturing and hidden/click-through, so a
    /// window beneath it (e.g. the tray menu) can be reached. Emitted by a
    /// four-finger tap; the pad is un-hidden again from the tray menu.
    ToggleHidden,
}

struct Point {
    start: (f64, f64),
    last: (f64, f64),
}

pub struct Gestures {
    cfg: Config,
    points: HashMap<i32, Point>,
    last_centroid: Option<(f64, f64)>,

    // Per-touch-sequence state (a sequence spans first-finger-down to last-up).
    seq_start_ms: u32,
    seq_max_points: usize,
    seq_moved: bool,

    // Sub-pixel / sub-notch carry so slow motion isn't quantized away.
    move_carry: (f64, f64),
    scroll_carry: (f64, f64),
}

impl Gestures {
    pub fn new(cfg: Config) -> Self {
        Self {
            cfg,
            points: HashMap::new(),
            last_centroid: None,
            seq_start_ms: 0,
            seq_max_points: 0,
            seq_moved: false,
            move_carry: (0.0, 0.0),
            scroll_carry: (0.0, 0.0),
        }
    }

    pub fn set_sensitivity(&mut self, sensitivity: f64) {
        self.cfg.sensitivity = sensitivity;
    }

    fn centroid(&self) -> Option<(f64, f64)> {
        let n = self.points.len();
        if n == 0 {
            return None;
        }
        let (mut sx, mut sy) = (0.0, 0.0);
        for p in self.points.values() {
            sx += p.last.0;
            sy += p.last.1;
        }
        Some((sx / n as f64, sy / n as f64))
    }

    pub fn down(&mut self, id: i32, pos: (f64, f64), time: u32) {
        if self.points.is_empty() {
            self.seq_start_ms = time;
            self.seq_max_points = 0;
            self.seq_moved = false;
            self.move_carry = (0.0, 0.0);
            self.scroll_carry = (0.0, 0.0);
        }
        self.points.insert(id, Point { start: pos, last: pos });
        self.seq_max_points = self.seq_max_points.max(self.points.len());
        // Re-baseline the centroid so changing finger count doesn't cause a jump.
        self.last_centroid = self.centroid();
    }

    pub fn motion(&mut self, id: i32, pos: (f64, f64), _time: u32) -> Vec<Action> {
        let threshold = self.cfg.tap_move_threshold;
        match self.points.get_mut(&id) {
            Some(p) => {
                p.last = pos;
                if dist(p.start, pos) > threshold {
                    self.seq_moved = true;
                }
            }
            None => return Vec::new(),
        }

        let centroid = match self.centroid() {
            Some(c) => c,
            None => return Vec::new(),
        };
        let prev = self.last_centroid.unwrap_or(centroid);
        let delta = (centroid.0 - prev.0, centroid.1 - prev.1);
        self.last_centroid = Some(centroid);

        match self.points.len() {
            1 => self.cursor_move(delta),
            2 => self.scroll(delta),
            _ => Vec::new(),
        }
    }

    pub fn up(&mut self, id: i32, time: u32) -> Vec<Action> {
        self.points.remove(&id);

        let mut actions = Vec::new();
        if self.points.is_empty() {
            let duration = time.wrapping_sub(self.seq_start_ms);
            if !self.seq_moved && duration <= self.cfg.tap_max_ms {
                match self.seq_max_points {
                    1 => actions.push(Action::Click(MouseButton::Left)),
                    2 => actions.push(Action::Click(MouseButton::Right)),
                    3 => actions.push(Action::Click(MouseButton::Middle)),
                    4 => actions.push(Action::ToggleHidden),
                    _ => {}
                }
            }
            self.last_centroid = None;
        } else {
            // Re-baseline so lifting one of several fingers doesn't jump the cursor.
            self.last_centroid = self.centroid();
        }
        actions
    }

    pub fn cancel(&mut self) {
        self.points.clear();
        self.last_centroid = None;
        self.seq_moved = false;
    }

    fn cursor_move(&mut self, delta: (f64, f64)) -> Vec<Action> {
        let speed = (delta.0 * delta.0 + delta.1 * delta.1).sqrt();
        let gain = self.cfg.sensitivity + self.cfg.acceleration * speed;
        let fx = delta.0 * gain + self.move_carry.0;
        let fy = delta.1 * gain + self.move_carry.1;
        let ix = fx.trunc();
        let iy = fy.trunc();
        self.move_carry = (fx - ix, fy - iy);
        if ix == 0.0 && iy == 0.0 {
            return Vec::new();
        }
        vec![Action::Move(ix as i32, iy as i32)]
    }

    fn scroll(&mut self, delta: (f64, f64)) -> Vec<Action> {
        let pitch = self.cfg.scroll_pixels_per_notch;
        self.scroll_carry.0 += delta.1; // vertical driven by y
        self.scroll_carry.1 += delta.0; // horizontal driven by x

        // Natural scrolling: fingers moving up (dy < 0) scrolls the wheel up (+).
        let v = (self.scroll_carry.0 / pitch).trunc();
        let h = (self.scroll_carry.1 / pitch).trunc();
        self.scroll_carry.0 -= v * pitch;
        self.scroll_carry.1 -= h * pitch;

        let vn = -v as i32;
        let hn = h as i32;
        if vn == 0 && hn == 0 {
            return Vec::new();
        }
        vec![Action::Scroll(vn, hn)]
    }
}

fn dist(a: (f64, f64), b: (f64, f64)) -> f64 {
    let dx = a.0 - b.0;
    let dy = a.1 - b.1;
    (dx * dx + dy * dy).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> Config {
        Config { sensitivity: 1.0, acceleration: 0.0, ..Config::default() }
    }

    #[test]
    fn single_finger_drag_moves_cursor() {
        let mut g = Gestures::new(cfg());
        g.down(0, (100.0, 100.0), 0);
        let a = g.motion(0, (120.0, 130.0), 10);
        assert_eq!(a, vec![Action::Move(20, 30)]);
    }

    #[test]
    fn quick_tap_is_left_click() {
        let mut g = Gestures::new(cfg());
        g.down(0, (50.0, 50.0), 0);
        let a = g.up(0, 80);
        assert_eq!(a, vec![Action::Click(MouseButton::Left)]);
    }

    #[test]
    fn moved_finger_does_not_click() {
        let mut g = Gestures::new(cfg());
        g.down(0, (50.0, 50.0), 0);
        let _ = g.motion(0, (90.0, 50.0), 20);
        let a = g.up(0, 80);
        assert!(a.is_empty());
    }

    #[test]
    fn slow_tap_beyond_timeout_does_not_click() {
        let mut g = Gestures::new(cfg());
        g.down(0, (50.0, 50.0), 0);
        let a = g.up(0, 500);
        assert!(a.is_empty());
    }

    #[test]
    fn two_finger_tap_is_right_click() {
        let mut g = Gestures::new(cfg());
        g.down(0, (40.0, 40.0), 0);
        g.down(1, (80.0, 40.0), 5);
        let a0 = g.up(0, 60);
        assert!(a0.is_empty());
        let a1 = g.up(1, 70);
        assert_eq!(a1, vec![Action::Click(MouseButton::Right)]);
    }

    #[test]
    fn three_finger_tap_is_middle_click() {
        let mut g = Gestures::new(cfg());
        g.down(0, (40.0, 40.0), 0);
        g.down(1, (80.0, 40.0), 2);
        g.down(2, (120.0, 40.0), 4);
        assert!(g.up(0, 40).is_empty());
        assert!(g.up(1, 45).is_empty());
        let a = g.up(2, 50);
        assert_eq!(a, vec![Action::Click(MouseButton::Middle)]);
    }

    #[test]
    fn four_finger_tap_toggles_hidden() {
        let mut g = Gestures::new(cfg());
        g.down(0, (40.0, 40.0), 0);
        g.down(1, (80.0, 40.0), 2);
        g.down(2, (120.0, 40.0), 4);
        g.down(3, (160.0, 40.0), 6);
        assert!(g.up(0, 40).is_empty());
        assert!(g.up(1, 45).is_empty());
        assert!(g.up(2, 50).is_empty());
        let a = g.up(3, 55);
        assert_eq!(a, vec![Action::ToggleHidden]);
    }

    #[test]
    fn two_finger_drag_up_scrolls_up() {
        let mut c = cfg();
        c.scroll_pixels_per_notch = 10.0;
        let mut g = Gestures::new(c);
        g.down(0, (40.0, 200.0), 0);
        g.down(1, (80.0, 200.0), 0);
        // Finger 0 up 20px moves the centroid up 10px -> 1 notch this event.
        let a0 = g.motion(0, (40.0, 180.0), 10);
        assert_eq!(a0, vec![Action::Scroll(1, 0)]);
        // Finger 1 up 20px moves the centroid up another 10px -> 1 more notch.
        let a1 = g.motion(1, (80.0, 180.0), 10);
        assert_eq!(a1, vec![Action::Scroll(1, 0)]);
    }
}
