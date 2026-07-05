//! System tray icon (StatusNotifierItem) with an options menu.
//!
//! Runs on its own thread via ksni. The menu mutates [`Shared`] — runtime state
//! read by the Wayland/gesture thread each touch event — so changes take effect
//! on the next interaction without any cross-thread plumbing beyond the mutex.

use std::sync::{Arc, Mutex};

use ksni::menu::{CheckmarkItem, MenuItem, RadioGroup, RadioItem, StandardItem, SubMenu};

use crate::config::{Config, PadSide};

/// State shared between the tray thread and the input thread.
pub struct Shared {
    /// When false, touches are recognized but no mouse events are injected.
    pub enabled: bool,
    pub sensitivity: f64,
    /// Layout tunables the tray can change live; the overlay re-lays out on a
    /// `relayout` signal when these change.
    pub pad_side: PadSide,
    pub pad_width: u32,
    pub pad_height: u32,
    pub margin: i32,
    /// When true the pad is unmapped from input (click-through) and drawn
    /// transparent, so a window beneath it can be used. Toggled off from here,
    /// on by a four-finger tap on the pad.
    pub hidden: bool,
}

impl Shared {
    pub fn from_config(cfg: &Config) -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self {
            enabled: true,
            sensitivity: cfg.sensitivity,
            pad_side: cfg.pad_side,
            pad_width: cfg.pad_width,
            pad_height: cfg.pad_height,
            margin: cfg.margin,
            hidden: false,
        }))
    }
}

/// Sensitivity presets exposed as radio options.
const SENSITIVITY: [(&str, f64); 4] =
    [("Low", 1.0), ("Medium", 1.6), ("High", 2.2), ("Very High", 3.0)];

/// Pad-side radio options, in menu order.
const PAD_SIDES: [(&str, PadSide); 3] =
    [("Left", PadSide::Left), ("Center", PadSide::Center), ("Right", PadSide::Right)];

/// Pad-size presets (label, width, height), in menu order.
const PAD_SIZES: [(&str, u32, u32); 3] =
    [("Small", 480, 270), ("Medium", 640, 360), ("Large", 800, 450)];

pub struct GlassTray {
    shared: Arc<Mutex<Shared>>,
    /// Wakes the Wayland thread to re-lay out the pad after a menu change.
    relayout: calloop::channel::Sender<()>,
}

impl GlassTray {
    pub fn new(shared: Arc<Mutex<Shared>>, relayout: calloop::channel::Sender<()>) -> Self {
        Self { shared, relayout }
    }

    /// Preset index whose value is closest to the current sensitivity.
    fn sensitivity_index(&self) -> usize {
        let current = self.shared.lock().unwrap().sensitivity;
        SENSITIVITY
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                (a.1 - current).abs().total_cmp(&(b.1 - current).abs())
            })
            .map(|(i, _)| i)
            .unwrap_or(1)
    }

    /// Index of the currently selected pad side.
    fn pad_side_index(&self) -> usize {
        let current = self.shared.lock().unwrap().pad_side;
        PAD_SIDES.iter().position(|(_, s)| *s == current).unwrap_or(2)
    }

    /// Index of the pad-size preset matching the current width, else Medium.
    fn pad_size_index(&self) -> usize {
        let w = self.shared.lock().unwrap().pad_width;
        PAD_SIZES.iter().position(|(_, pw, _)| *pw == w).unwrap_or(1)
    }
}

impl ksni::Tray for GlassTray {
    fn id(&self) -> String {
        "glass_mouse".into()
    }

    fn icon_name(&self) -> String {
        "input-mouse".into()
    }

    fn title(&self) -> String {
        "Glass Mouse".into()
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let (enabled, hidden) = {
            let s = self.shared.lock().unwrap();
            (s.enabled, s.hidden)
        };
        vec![
            StandardItem {
                label: "Glass Mouse".into(),
                enabled: false,
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            CheckmarkItem {
                label: "Enabled".into(),
                checked: enabled,
                activate: Box::new(|this: &mut Self| {
                    let mut s = this.shared.lock().unwrap();
                    s.enabled = !s.enabled;
                }),
                ..Default::default()
            }
            .into(),
            CheckmarkItem {
                label: "Show pad".into(),
                checked: !hidden,
                activate: Box::new(|this: &mut Self| {
                    {
                        let mut s = this.shared.lock().unwrap();
                        s.hidden = !s.hidden;
                    }
                    let _ = this.relayout.send(());
                }),
                ..Default::default()
            }
            .into(),
            sensitivity_submenu(self.sensitivity_index()),
            pad_side_submenu(self.pad_side_index()),
            pad_size_submenu(self.pad_size_index()),
            MenuItem::Separator,
            StandardItem {
                label: "Quit".into(),
                icon_name: "application-exit".into(),
                activate: Box::new(|_| std::process::exit(0)),
                ..Default::default()
            }
            .into(),
        ]
    }
}

/// "Sensitivity" submenu. Applies on the next touch event (no relayout needed).
fn sensitivity_submenu(selected: usize) -> MenuItem<GlassTray> {
    let group = RadioGroup {
        selected,
        select: Box::new(|this: &mut GlassTray, index| {
            this.shared.lock().unwrap().sensitivity = SENSITIVITY[index].1;
        }),
        options: SENSITIVITY
            .iter()
            .map(|(label, _)| RadioItem { label: (*label).into(), ..Default::default() })
            .collect(),
        ..Default::default()
    };
    SubMenu { label: "Sensitivity".into(), submenu: vec![group.into()], ..Default::default() }.into()
}

/// "Pad side" submenu. Signals a relayout so the pad moves immediately.
fn pad_side_submenu(selected: usize) -> MenuItem<GlassTray> {
    let group = RadioGroup {
        selected,
        select: Box::new(|this: &mut GlassTray, index| {
            this.shared.lock().unwrap().pad_side = PAD_SIDES[index].1;
            let _ = this.relayout.send(());
        }),
        options: PAD_SIDES
            .iter()
            .map(|(label, _)| RadioItem { label: (*label).into(), ..Default::default() })
            .collect(),
        ..Default::default()
    };
    SubMenu { label: "Pad side".into(), submenu: vec![group.into()], ..Default::default() }.into()
}

/// "Pad size" submenu. Signals a relayout so the pad resizes immediately.
fn pad_size_submenu(selected: usize) -> MenuItem<GlassTray> {
    let group = RadioGroup {
        selected,
        select: Box::new(|this: &mut GlassTray, index| {
            let (_, w, h) = PAD_SIZES[index];
            let mut s = this.shared.lock().unwrap();
            s.pad_width = w;
            s.pad_height = h;
            drop(s);
            let _ = this.relayout.send(());
        }),
        options: PAD_SIZES
            .iter()
            .map(|(label, _, _)| RadioItem { label: (*label).into(), ..Default::default() })
            .collect(),
        ..Default::default()
    };
    SubMenu { label: "Pad size".into(), submenu: vec![group.into()], ..Default::default() }.into()
}
