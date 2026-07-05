mod config;
mod gesture;
mod overlay;
mod tray;
mod uinput_mouse;

use std::{thread, time::Duration};

use config::Config;
use uinput_mouse::{MouseButton, VirtualMouse};

fn main() {
    let arg = std::env::args().nth(1).unwrap_or_default();
    let result = match arg.as_str() {
        "--test-mouse" => test_mouse(),
        "" | "run" => run(),
        other => {
            eprintln!("glass_mouse: unknown argument '{other}'");
            eprintln!("  (no args) | run   start the trackpad overlay (Wayland/KDE)");
            eprintln!("  --test-mouse       inject a cursor pattern to verify uinput works");
            Ok(())
        }
    };
    if let Err(e) = result {
        eprintln!("glass_mouse: {e}");
        std::process::exit(1);
    }
}

/// Spawn the tray icon, then run the overlay on the main thread.
fn run() -> std::io::Result<()> {
    use ksni::blocking::TrayMethods;

    let cfg = Config::load();
    let shared = tray::Shared::from_config(&cfg);

    // Tray menu -> Wayland thread signal for live pad relayout.
    let (relayout_tx, relayout_rx) = calloop::channel::channel();

    // The tray runs on its own thread; keep the handle alive for the process
    // lifetime so it isn't dropped (which would remove the icon).
    let _tray_handle = match tray::GlassTray::new(shared.clone(), relayout_tx).spawn() {
        Ok(handle) => Some(handle),
        Err(e) => {
            eprintln!("glass_mouse: tray unavailable ({e}); continuing without it");
            None
        }
    };

    overlay::run(cfg, shared, relayout_rx)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))
}

/// Draws a slow square with the cursor, then a left click.
/// Watch your real cursor: if it moves, kernel-level injection is working.
fn test_mouse() -> std::io::Result<()> {
    let mut mouse = VirtualMouse::new()?;
    println!("Virtual mouse created. Waiting for the compositor to notice it...");
    thread::sleep(Duration::from_millis(700));

    println!("Drawing a square...");
    let step = 4;
    let legs = [(step, 0), (0, step), (-step, 0), (0, -step)];
    for (dx, dy) in legs {
        for _ in 0..40 {
            mouse.move_relative(dx, dy)?;
            thread::sleep(Duration::from_millis(8));
        }
    }

    println!("Left click.");
    mouse.click(MouseButton::Left)?;
    println!("Done.");
    Ok(())
}
