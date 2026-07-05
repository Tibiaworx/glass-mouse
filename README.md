# Glass Mouse

An on-screen **virtual trackpad** for Linux handhelds — a from-scratch clone of
Windows [TouchMousePointer](https://www.lovesummertrue.com/touchmousepointer/)
for SteamOS / Bazzite in **Desktop Mode**.

It draws a translucent panel in a corner of the screen. Dragging a finger on
that panel moves the mouse cursor with *relative* motion (like a laptop
touchpad), so you get precise pointer control on a device that only has a
touchscreen. Taps become clicks; two fingers scroll.

## Why

Handhelds like the Steam Deck run a full KDE Plasma desktop in Desktop Mode, but
poking tiny UI targets directly with a finger is imprecise and your hand covers
what you're aiming at. A trackpad zone under your thumb fixes both: the cursor
is small and exact, and your hand stays out of the way at the edge of the
screen.

## Gestures

| Gesture | Action |
| --- | --- |
| One finger drag | Move cursor (with sensitivity + light acceleration) |
| One finger tap | Left click |
| Two finger tap | Right click |
| Three finger tap | Middle click |
| Two finger drag | Scroll (natural direction) |
| Four finger tap | Hide the pad (make it click-through) |

When the pad is hidden it becomes fully transparent and stops capturing input,
so you can reach whatever is underneath it — including the tray menu, which
otherwise opens *behind* the pad. Bring it back from the tray menu's **Show
pad** item.

## Tray menu

A system-tray icon (StatusNotifierItem) gives a live options menu:

- **Enabled** — pause/resume injection without quitting.
- **Show pad** — the hide toggle described above.
- **Sensitivity** — Low / Medium / High / Very High.
- **Pad side** — dock to the Left / Center / Right bottom corner.
- **Pad size** — Small / Medium / Large.
- **Quit**.

Side and size changes take effect immediately (the pad re-lays itself out).

## How it works

Glass Mouse is split into two halves that never assume the other's platform:

1. **Output engine** (`uinput_mouse.rs`) — a virtual mouse created through the
   Linux kernel's `uinput` device. Cursor motion, clicks and scroll are injected
   at the kernel input layer, so they work everywhere (X11, Wayland, and even
   gamescope) regardless of how the events were produced.

2. **Input source** (`overlay.rs`) — a `wlr-layer-shell` overlay surface that
   renders the pad and reads raw `wl_touch` events. This is the only part that
   needs a real Wayland compositor with a touchscreen (KDE Plasma on a
   handheld).

Between them sits **`gesture.rs`**, a pure, I/O-free gesture recogniser that
turns touch events into actions. Because it has no Wayland or kernel
dependencies, the whole gesture "brain" is unit-tested on any machine, including
one with no touchscreen.

```
touchscreen ──▶ overlay.rs (wl_touch) ──▶ gesture.rs (pure) ──▶ uinput_mouse.rs ──▶ kernel ──▶ cursor
                     ▲                                                   ▲
                tray.rs (live settings via Arc<Mutex<Shared>>) ─────────┘
```

The event loop is built on `calloop`, which lets the tray thread wake the
Wayland thread (over a channel) to re-lay out the pad when you change its side
or size from the menu.

### Why Rust

Both target OSes are **immutable** (read-only `/usr`), so the tool ships as a
single self-contained binary rather than an interpreter + system packages.
Wayland libraries are `dlopen`'d and the async stack is pure Rust, so the binary
is effectively libc-only and very portable.

## Scope

- **Target:** SteamOS and Bazzite handhelds, **Desktop Mode only** (KDE Plasma 6,
  Wayland).
- **Out of scope:** Gaming Mode / gamescope — that compositor is locked down and
  overlays can't run there.

## Building

```sh
cargo build --release
# binary at target/release/glass_mouse
```

## Running

```sh
glass_mouse            # or: glass_mouse run  — start the trackpad overlay + tray
glass_mouse --test-mouse   # inject a test cursor pattern to verify uinput works
```

`/dev/uinput` must be writable by your user. On Bazzite the desktop session
already grants this via a logind ACL, so nothing extra is needed. On distros
that don't, install the udev rule in
[`packaging/99-glass-mouse-uinput.rules`](packaging/99-glass-mouse-uinput.rules).

### Autostart

Install as a systemd **user** service so the pad and tray return after a reboot:

```sh
mkdir -p ~/.local/bin ~/.config/systemd/user
cp target/release/glass_mouse ~/.local/bin/
cp packaging/glass-mouse.service ~/.config/systemd/user/
systemctl --user enable --now glass-mouse.service
```

## Configuration

Optional. Copy [`packaging/config.conf.example`](packaging/config.conf.example)
to `~/.config/glass-mouse/config.conf` and edit. Every key is optional and
falls back to a built-in default; unknown keys are ignored, so an old binary
tolerates a newer config. Live tray changes override the file for the current
session.

## Project layout

| File | Responsibility |
| --- | --- |
| `src/main.rs` | CLI entry, wires the tray + overlay together |
| `src/overlay.rs` | Wayland layer-shell surface, touch input, event loop |
| `src/gesture.rs` | Pure gesture recognition (unit-tested) |
| `src/uinput_mouse.rs` | Kernel-level virtual mouse via `uinput` |
| `src/tray.rs` | StatusNotifierItem tray icon + options menu |
| `src/config.rs` | Config struct + zero-dependency file loader |
| `packaging/` | udev rule, systemd unit, example config |

## License

This project is licensed under the **GNU General Public License v3.0** — see the [LICENSE](LICENSE) file for full terms.

Copyright (C) 2026 Tibiaworx. You may use, modify, and distribute this software (including commercially), but any distributed derivative work must also be released as open source under the GPL.
