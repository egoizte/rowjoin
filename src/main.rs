// Don't show the console window in release builds
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// First: the t! macro is needed by all other modules
#[macro_use]
mod i18n;

mod app;
mod complete;
mod config;
mod db;
mod edit;
mod explain;
mod export;
mod format;
mod gridops;
mod history;
mod import;
mod scripts;
mod search;
mod secrets;
mod sql;
mod sqlgen;
mod textops;
mod ui;
#[cfg(all(windows, debug_assertions))]
mod vdesktop;
mod window_state;

use std::sync::Arc;

/// Window and taskbar icon: "Linked frames", a 256×256 PNG from assets/.
/// The vector source is assets/icon.svg; icon.ico and icon-256.png are rendered from it.
fn icon() -> egui::IconData {
    eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon-256.png")).expect("assets/icon-256.png must be a valid PNG")
}

/// Whether eframe may clamp the window size to the largest monitor before the window exists.
///
/// On Wayland with fractional scaling that clamp is wrong: eframe divides the monitor size by
/// winit's integer wl_output scale (2 at 110%), so a 1920×1200 panel would cap the window at
/// 960×600. There the window is fitted to its monitor after it appears instead (see `window_state`).
/// Everywhere else the clamp is kept: an oversized window may not appear at all (Windows) or crash
/// the system (X11), and the scale factor eframe divides by is correct there.
fn clamp_size_to_monitor_size() -> bool {
    !(cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some())
}

fn main() -> eframe::Result {
    let args = app::Args::parse();
    // The size is for the first launch: after that eframe opens the window where it was closed (persist_window)
    let viewport = egui::ViewportBuilder::default()
        .with_title(config::APP_NAME)
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([760.0, 480.0])
        .with_clamp_size_to_monitor_size(clamp_size_to_monitor_size())
        .with_drag_and_drop(true)
        .with_icon(Arc::new(icon()));
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    // Debug: ROWJOIN_DESKTOP=N puts the window on another virtual desktop (src/vdesktop.rs)
    #[cfg(all(windows, debug_assertions))]
    let options = vdesktop::adjust(options);
    eframe::run_native(
        config::APP_NAME,
        options,
        Box::new(move |cc| {
            // The window is still hidden: move it before the first frame, otherwise it flashes on the current desktop
            #[cfg(all(windows, debug_assertions))]
            vdesktop::apply(cc);
            let mut app = app::App::new(&cc.egui_ctx, args);
            app.window = window_state::WindowTracker::restored(cc.storage);
            Ok(Box::new(app))
        }),
    )
}
