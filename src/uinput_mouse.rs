//! Kernel-level virtual mouse via /dev/uinput.
//!
//! Injects relative motion, button, and scroll events. Because uinput operates
//! below the display server, the synthesized cursor works identically under X11,
//! KDE Wayland, and gamescope — this is the portable half of Glass Mouse.

use std::io;

use evdev::{
    uinput::VirtualDevice, AttributeSet, EventType, InputEvent, KeyCode, RelativeAxisCode,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

impl MouseButton {
    fn key(self) -> KeyCode {
        match self {
            MouseButton::Left => KeyCode::BTN_LEFT,
            MouseButton::Right => KeyCode::BTN_RIGHT,
            MouseButton::Middle => KeyCode::BTN_MIDDLE,
        }
    }
}

pub struct VirtualMouse {
    device: VirtualDevice,
}

impl VirtualMouse {
    pub fn new() -> io::Result<Self> {
        let mut buttons = AttributeSet::<KeyCode>::new();
        buttons.insert(KeyCode::BTN_LEFT);
        buttons.insert(KeyCode::BTN_RIGHT);
        buttons.insert(KeyCode::BTN_MIDDLE);

        let mut axes = AttributeSet::<RelativeAxisCode>::new();
        axes.insert(RelativeAxisCode::REL_X);
        axes.insert(RelativeAxisCode::REL_Y);
        axes.insert(RelativeAxisCode::REL_WHEEL);
        axes.insert(RelativeAxisCode::REL_HWHEEL);

        let device = VirtualDevice::builder()?
            .name("Glass Mouse")
            .with_keys(&buttons)?
            .with_relative_axes(&axes)?
            .build()?;

        Ok(Self { device })
    }

    /// Move the cursor by a relative delta. evdev's `emit` appends the SYN_REPORT
    /// required to flush the batch, so X and Y land in the same frame.
    pub fn move_relative(&mut self, dx: i32, dy: i32) -> io::Result<()> {
        let mut events = Vec::with_capacity(2);
        if dx != 0 {
            events.push(InputEvent::new(
                EventType::RELATIVE.0,
                RelativeAxisCode::REL_X.0,
                dx,
            ));
        }
        if dy != 0 {
            events.push(InputEvent::new(
                EventType::RELATIVE.0,
                RelativeAxisCode::REL_Y.0,
                dy,
            ));
        }
        if events.is_empty() {
            return Ok(());
        }
        self.device.emit(&events)
    }

    pub fn button(&mut self, button: MouseButton, pressed: bool) -> io::Result<()> {
        let value = if pressed { 1 } else { 0 };
        let event = InputEvent::new(EventType::KEY.0, button.key().code(), value);
        self.device.emit(&[event])
    }

    pub fn click(&mut self, button: MouseButton) -> io::Result<()> {
        self.button(button, true)?;
        self.button(button, false)
    }

    /// Positive `vertical` scrolls up, positive `horizontal` scrolls right.
    pub fn scroll(&mut self, vertical: i32, horizontal: i32) -> io::Result<()> {
        let mut events = Vec::new();
        if vertical != 0 {
            events.push(InputEvent::new(
                EventType::RELATIVE.0,
                RelativeAxisCode::REL_WHEEL.0,
                vertical,
            ));
        }
        if horizontal != 0 {
            events.push(InputEvent::new(
                EventType::RELATIVE.0,
                RelativeAxisCode::REL_HWHEEL.0,
                horizontal,
            ));
        }
        if events.is_empty() {
            return Ok(());
        }
        self.device.emit(&events)
    }
}
