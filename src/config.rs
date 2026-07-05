//! Tunables for the trackpad. Defaults are chosen for a handheld screen; a
//! config-file loader is layered on top in a later step.

/// Which bottom corner (or center) the trackpad docks to. Right suits a
/// right thumb on a handheld; left for the other hand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PadSide {
    Left,
    Right,
    Center,
}

#[derive(Clone, Copy, Debug)]
pub struct Config {
    /// Trackpad panel size in logical pixels.
    pub pad_width: u32,
    pub pad_height: u32,
    /// Which bottom corner the panel docks to.
    pub pad_side: PadSide,
    /// Gap from the anchored screen edges, in logical pixels.
    pub margin: i32,

    /// Cursor travel per unit of finger travel. >1 moves faster than the finger.
    pub sensitivity: f64,
    /// Extra multiplier applied as finger speed rises (0.0 disables acceleration).
    pub acceleration: f64,

    /// A touch that moves less than this (logical px) and lifts within
    /// `tap_max_ms` counts as a tap, not a drag.
    pub tap_move_threshold: f64,
    pub tap_max_ms: u32,

    /// Finger travel (logical px) that emits one scroll notch in two-finger mode.
    pub scroll_pixels_per_notch: f64,
}

impl Config {
    /// Load `~/.config/glass-mouse/config.conf` over the defaults. The format is
    /// one `key = value` per line, `#` for comments. Unknown keys are ignored so
    /// an old binary tolerates a newer config. A missing file just yields defaults.
    pub fn load() -> Self {
        let mut cfg = Config::default();
        let Some(path) = config_path() else {
            return cfg;
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            return cfg;
        };
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or("").trim();
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let (key, value) = (key.trim(), value.trim());
            match key {
                "pad_width" => set_u32(&mut cfg.pad_width, value),
                "pad_height" => set_u32(&mut cfg.pad_height, value),
                "pad_side" => {
                    cfg.pad_side = match value.to_ascii_lowercase().as_str() {
                        "left" => PadSide::Left,
                        "center" | "centre" => PadSide::Center,
                        _ => PadSide::Right,
                    }
                }
                "margin" => set_i32(&mut cfg.margin, value),
                "sensitivity" => set_f64(&mut cfg.sensitivity, value),
                "acceleration" => set_f64(&mut cfg.acceleration, value),
                "tap_move_threshold" => set_f64(&mut cfg.tap_move_threshold, value),
                "tap_max_ms" => set_u32(&mut cfg.tap_max_ms, value),
                "scroll_pixels_per_notch" => set_f64(&mut cfg.scroll_pixels_per_notch, value),
                _ => {}
            }
        }
        cfg
    }
}

fn config_path() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config")))?;
    Some(base.join("glass-mouse").join("config.conf"))
}

fn set_f64(slot: &mut f64, value: &str) {
    if let Ok(v) = value.parse() {
        *slot = v;
    }
}
fn set_u32(slot: &mut u32, value: &str) {
    if let Ok(v) = value.parse() {
        *slot = v;
    }
}
fn set_i32(slot: &mut i32, value: &str) {
    if let Ok(v) = value.parse() {
        *slot = v;
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            pad_width: 640,
            pad_height: 360,
            pad_side: PadSide::Right,
            margin: 24,
            sensitivity: 1.6,
            acceleration: 0.4,
            tap_move_threshold: 10.0,
            tap_max_ms: 250,
            scroll_pixels_per_notch: 24.0,
        }
    }
}
