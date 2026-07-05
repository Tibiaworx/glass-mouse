//! Wayland glue: a wlr-layer-shell surface that renders a translucent trackpad
//! panel and forwards `wl_touch` events into [`Gestures`]. This is the only part
//! that needs a real Wayland compositor + touchscreen (KDE Plasma on a handheld),
//! so it stays deliberately thin — all decision logic lives in `gesture.rs`.

use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, Region},
    delegate_compositor, delegate_layer, delegate_output, delegate_registry, delegate_seat,
    delegate_shm, delegate_touch,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{touch::TouchHandler, Capability, SeatHandler, SeatState},
    shell::{
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
        WaylandSurface,
    },
    shm::{slot::SlotPool, Shm, ShmHandler},
};
use wayland_client::{
    globals::registry_queue_init,
    protocol::{wl_output, wl_seat, wl_shm, wl_surface, wl_touch},
    Connection, QueueHandle,
};

use calloop::EventLoop;
use calloop_wayland_source::WaylandSource;

use std::sync::{Arc, Mutex};

use crate::config::{Config, PadSide};
use crate::gesture::{Action, Gestures};
use crate::tray::Shared;
use crate::uinput_mouse::VirtualMouse;

/// Corner radius of the pad, in logical pixels. Purely cosmetic.
const CORNER_RADIUS: f32 = 22.0;
/// Width of the brighter edge band hugging the rounded outline.
const BORDER: f32 = 2.0;

/// Paints the translucent pad into `canvas` (premultiplied ARGB8888, `w`x`h`)
/// with rounded corners: a dim fill, a brighter border, and fully transparent
/// pixels beyond the rounded outline. The outer edge is lightly anti-aliased so
/// the curves look smooth instead of stair-stepped.
fn fill_rounded_pad(canvas: &mut [u8], w: u32, h: u32) {
    let (fw, fh) = (w as f32, h as f32);
    let radius = CORNER_RADIUS.min(fw / 2.0).min(fh / 2.0);
    let (cx, cy) = (fw / 2.0, fh / 2.0);
    let (hw, hh) = (fw / 2.0, fh / 2.0);

    canvas.chunks_exact_mut(4).enumerate().for_each(|(i, px)| {
        let fx = (i as u32 % w) as f32 + 0.5;
        let fy = (i as u32 / w) as f32 + 0.5;

        // Signed distance to a rounded rectangle: <0 inside, ~0 on the edge.
        let qx = (fx - cx).abs() - (hw - radius);
        let qy = (fy - cy).abs() - (hh - radius);
        let sdf = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt()
            + qx.max(qy).min(0.0)
            - radius;

        // Anti-alias the outer edge over a ~1px band.
        let coverage = (0.5 - sdf).clamp(0.0, 1.0);
        if coverage <= 0.0 {
            px.copy_from_slice(&[0, 0, 0, 0]);
            return;
        }

        // Brighter band along the outline, dim fill within.
        let (a, r, g, b) = if sdf > -BORDER {
            (0xA0u32, 0x60u32, 0x60u32, 0x70u32)
        } else {
            (0x40u32, 0x28u32, 0x28u32, 0x30u32)
        };
        // Scale the premultiplied channels by coverage to keep the edge smooth.
        let s = |c: u32| ((c as f32) * coverage) as u32;
        let color = (s(a) << 24) | (s(r) << 16) | (s(g) << 8) | s(b);
        px.copy_from_slice(&color.to_le_bytes());
    });
}

/// Maps a pad side + margin to the layer-shell anchor and (right, bottom, left)
/// margins. Shared by initial layout and live relayout so they can't drift.
fn layout_params(side: PadSide, margin: i32) -> (Anchor, i32, i32, i32) {
    match side {
        PadSide::Right => (Anchor::BOTTOM | Anchor::RIGHT, margin, margin, 0),
        PadSide::Left => (Anchor::BOTTOM | Anchor::LEFT, 0, margin, margin),
        PadSide::Center => (Anchor::BOTTOM, 0, margin, 0),
    }
}

pub fn run(
    cfg: Config,
    shared: Arc<Mutex<Shared>>,
    relayout: calloop::channel::Channel<()>,
) -> Result<(), Box<dyn std::error::Error>> {
    let debug = std::env::var_os("GLASS_MOUSE_DEBUG").is_some();

    let mouse = VirtualMouse::new()?;
    if debug {
        eprintln!("[glass_mouse] virtual mouse created");
    }

    let conn = Connection::connect_to_env()?;
    let (globals, event_queue) = registry_queue_init(&conn)?;
    let qh = event_queue.handle();

    let compositor = CompositorState::bind(&globals, &qh)?;
    let layer_shell = LayerShell::bind(&globals, &qh)?;
    let shm = Shm::bind(&globals, &qh)?;

    let surface = compositor.create_surface(&qh);
    let layer =
        layer_shell.create_layer_surface(&qh, surface, Layer::Top, Some("glass_mouse"), None);
    let (anchor, right_margin, bottom_margin, left_margin) = layout_params(cfg.pad_side, cfg.margin);
    layer.set_anchor(anchor);
    layer.set_margin(0, right_margin, bottom_margin, left_margin);
    layer.set_keyboard_interactivity(KeyboardInteractivity::None);
    layer.set_size(cfg.pad_width, cfg.pad_height);
    layer.commit();

    let pool = SlotPool::new((cfg.pad_width * cfg.pad_height * 4) as usize, &shm)?;

    // An empty region: assigned as the surface input region, it makes the pad
    // click-through (no pointer/touch) while hidden. `None` restores full capture.
    let empty_region = Region::new(&compositor)?;

    let mut app = GlassMouse {
        registry_state: RegistryState::new(&globals),
        seat_state: SeatState::new(&globals, &qh),
        output_state: OutputState::new(&globals, &qh),
        shm,
        pool,
        layer,
        empty_region,
        width: cfg.pad_width,
        height: cfg.pad_height,
        first_configure: true,
        exit: false,
        hidden: false,
        touch: None,
        mouse,
        gestures: Gestures::new(cfg),
        shared,
        debug,
    };

    if debug {
        eprintln!(
            "[glass_mouse] layer surface committed ({}x{}), waiting for compositor configure",
            cfg.pad_width, cfg.pad_height
        );
    }

    let mut event_loop: EventLoop<GlassMouse> = EventLoop::try_new()?;
    let handle = event_loop.handle();

    // Feed Wayland events into the loop.
    WaylandSource::new(conn, event_queue).insert(handle.clone())?;

    // Tray-driven layout changes arrive here and trigger a relayout.
    handle
        .insert_source(relayout, |event, _, app| {
            if let calloop::channel::Event::Msg(()) = event {
                app.relayout();
            }
        })
        .map_err(|e| format!("failed to register relayout source: {e}"))?;

    while !app.exit {
        event_loop.dispatch(None, &mut app)?;
    }
    Ok(())
}

struct GlassMouse {
    registry_state: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    shm: Shm,
    pool: SlotPool,
    layer: LayerSurface,
    empty_region: Region,
    width: u32,
    height: u32,
    first_configure: bool,
    exit: bool,
    hidden: bool,
    touch: Option<wl_touch::WlTouch>,
    mouse: VirtualMouse,
    gestures: Gestures,
    shared: Arc<Mutex<Shared>>,
    debug: bool,
}

impl GlassMouse {
    /// Pull current runtime tunables from the tray-shared state.
    /// Returns whether input injection is currently enabled.
    fn sync_shared(&mut self) -> bool {
        let (enabled, sensitivity) = {
            let s = self.shared.lock().unwrap();
            (s.enabled, s.sensitivity)
        };
        self.gestures.set_sensitivity(sensitivity);
        enabled
    }

    fn apply(&mut self, actions: Vec<Action>) {
        for action in actions {
            if self.debug {
                eprintln!("[glass_mouse] action {action:?}");
            }
            match action {
                Action::Move(dx, dy) => {
                    let _ = self.mouse.move_relative(dx, dy);
                }
                Action::Click(button) => {
                    let _ = self.mouse.click(button);
                }
                Action::Scroll(v, h) => {
                    let _ = self.mouse.scroll(v, h);
                }
                Action::ToggleHidden => {
                    self.shared.lock().unwrap().hidden = true;
                    self.relayout();
                }
            }
        }
    }

    /// Re-lay out the pad from the current tray-shared layout tunables, then
    /// redraw. The compositor honors the requested nonzero size, so drawing
    /// immediately (rather than waiting for a configure) is safe.
    fn relayout(&mut self) {
        let (side, w, h, margin, hidden) = {
            let s = self.shared.lock().unwrap();
            (s.pad_side, s.pad_width, s.pad_height, s.margin, s.hidden)
        };
        let (anchor, right, bottom, left) = layout_params(side, margin);
        self.layer.set_anchor(anchor);
        self.layer.set_margin(0, right, bottom, left);
        self.layer.set_size(w, h);
        self.width = w;
        self.height = h;
        self.hidden = hidden;

        // An empty input region = click-through; `None` = capture the whole pad.
        let surface = self.layer.wl_surface();
        if hidden {
            surface.set_input_region(Some(self.empty_region.wl_region()));
        } else {
            surface.set_input_region(None);
        }

        if self.debug {
            eprintln!("[glass_mouse] relayout -> {side:?} {w}x{h} margin {margin} hidden={hidden}");
        }
        self.draw();
    }

    fn draw(&mut self) {
        let (w, h) = (self.width, self.height);
        let stride = w as i32 * 4;
        let (buffer, canvas) = self
            .pool
            .create_buffer(w as i32, h as i32, stride, wl_shm::Format::Argb8888)
            .expect("create buffer");

        // When hidden the whole buffer is fully transparent so the pad vanishes.
        if self.hidden {
            canvas.fill(0);
        } else {
            fill_rounded_pad(canvas, w, h);
        }

        self.layer.wl_surface().damage_buffer(0, 0, w as i32, h as i32);
        buffer.attach_to(self.layer.wl_surface()).expect("attach buffer");
        self.layer.commit();
    }
}

impl TouchHandler for GlassMouse {
    fn down(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _touch: &wl_touch::WlTouch,
        _serial: u32,
        time: u32,
        _surface: wl_surface::WlSurface,
        id: i32,
        position: (f64, f64),
    ) {
        if !self.sync_shared() {
            self.gestures.cancel();
            return;
        }
        if self.debug {
            eprintln!("[glass_mouse] down id={id} @ {position:?}");
        }
        self.gestures.down(id, position, time);
    }

    fn up(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _touch: &wl_touch::WlTouch,
        _serial: u32,
        time: u32,
        id: i32,
    ) {
        if !self.sync_shared() {
            self.gestures.cancel();
            return;
        }
        if self.debug {
            eprintln!("[glass_mouse] up id={id}");
        }
        let actions = self.gestures.up(id, time);
        self.apply(actions);
    }

    fn motion(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _touch: &wl_touch::WlTouch,
        time: u32,
        id: i32,
        position: (f64, f64),
    ) {
        if !self.sync_shared() {
            self.gestures.cancel();
            return;
        }
        let actions = self.gestures.motion(id, position, time);
        self.apply(actions);
    }

    fn shape(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _touch: &wl_touch::WlTouch,
        _id: i32,
        _major: f64,
        _minor: f64,
    ) {
    }

    fn orientation(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _touch: &wl_touch::WlTouch,
        _id: i32,
        _orientation: f64,
    ) {
    }

    fn cancel(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, _touch: &wl_touch::WlTouch) {
        self.gestures.cancel();
    }
}

impl SeatHandler for GlassMouse {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}

    fn new_capability(
        &mut self,
        _conn: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Touch && self.touch.is_none() {
            if let Ok(touch) = self.seat_state.get_touch(qh, &seat) {
                self.touch = Some(touch);
            }
        }
    }

    fn remove_capability(
        &mut self,
        _conn: &Connection,
        _: &QueueHandle<Self>,
        _: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Touch {
            if let Some(touch) = self.touch.take() {
                touch.release();
            }
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl LayerShellHandler for GlassMouse {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface) {
        self.exit = true;
    }

    fn configure(
        &mut self,
        _: &Connection,
        _qh: &QueueHandle<Self>,
        _: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _serial: u32,
    ) {
        if configure.new_size.0 != 0 && configure.new_size.1 != 0 {
            self.width = configure.new_size.0;
            self.height = configure.new_size.1;
        }
        if self.first_configure {
            self.first_configure = false;
            if self.debug {
                eprintln!(
                    "[glass_mouse] configured {}x{}, drawing pad — it should now be visible",
                    self.width, self.height
                );
            }
        }
        self.draw();
    }
}

impl CompositorHandler for GlassMouse {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: i32,
    ) {
    }

    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }

    fn frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: u32,
    ) {
    }

    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for GlassMouse {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl ShmHandler for GlassMouse {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for GlassMouse {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState, SeatState];
}

delegate_compositor!(GlassMouse);
delegate_output!(GlassMouse);
delegate_shm!(GlassMouse);
delegate_seat!(GlassMouse);
delegate_touch!(GlassMouse);
delegate_layer!(GlassMouse);
delegate_registry!(GlassMouse);

#[cfg(test)]
mod tests {
    use super::fill_rounded_pad;

    /// Alpha byte of pixel (x, y) in an ARGB8888 little-endian buffer.
    fn alpha(buf: &[u8], w: u32, x: u32, y: u32) -> u8 {
        buf[((y * w + x) * 4 + 3) as usize]
    }

    #[test]
    fn corners_transparent_center_filled() {
        let (w, h) = (200u32, 120u32);
        let mut buf = vec![0xFFu8; (w * h * 4) as usize];
        fill_rounded_pad(&mut buf, w, h);

        // The extreme corner sits outside the rounded outline -> fully clear.
        assert_eq!(alpha(&buf, w, 0, 0), 0);
        assert_eq!(alpha(&buf, w, w - 1, h - 1), 0);
        // The center is inside the fill -> visible.
        assert!(alpha(&buf, w, w / 2, h / 2) > 0);
        // A mid-edge point (not a corner) is inside -> visible.
        assert!(alpha(&buf, w, w / 2, 0) > 0);
    }
}
