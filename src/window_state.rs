//! Remembers where the window was: monitor, position, size and maximized state, to reopen there.
//!
//! eframe itself restores the window (the `persistence` feature): before showing it, it places the window at the saved
//! physical desktop pixels and clamps it entirely to the monitor it
//! overlaps the most; if that monitor no longer exists, to the primary one.
//!
//! What to write is decided here. eframe reads the window geometry at write time (every 30 s
//! and on exit), and that has two problems:
//! - for a minimized window, Windows reports position -32000 and size 0: close it minimized from the taskbar
//!   and the window reopens tiny in the corner of the primary monitor;
//! - for a maximized window, eframe stores the "normal" geometry from the last write: move the window
//!   to another monitor and maximize it there before the next write, and it reopens on the old monitor.
//!
//! So the geometry is tracked every frame, and in `App::save` (which eframe calls right after
//! its own write) eframe's key is overwritten.

use egui::{Pos2, Rect, Vec2, ViewportInfo};
use serde::{Deserialize, Serialize};

/// The key under which eframe stores the window (`STORAGE_WINDOW_KEY`, not exported).
pub const STORAGE_KEY: &str = "window";

/// A copy of `egui_winit::WindowGeometry`: same fields and meaning, otherwise eframe will not read the entry
/// (the `matches_egui_winit_format` test checks compatibility).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
struct Geometry {
    /// Top-left corner of the window frame in physical desktop pixels
    outer_position_pixels: Option<Pos2>,
    /// Scale factor (DPI) of the monitor the window was on
    scale_factor: f32,
    /// Client area size in OS logical pixels. eframe restores the window before
    /// the application applies its own zoom, i.e. at zoom 1, so zoom is not included here.
    inner_size_points: Vec2,
}

/// A copy of `egui_winit::WindowSettings`.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    normal_geometry: Geometry,
    fullscreen: bool,
    maximized: bool,
}

/// The inner size the window should be resized to so that it fits its monitor, or `None` when it
/// already fits, when its size or the monitor size is unknown, or when it is minimized, maximized
/// or fullscreen. All sizes are in egui points, so no conversion is needed.
fn fit_to_monitor(vp: &ViewportInfo) -> Option<Vec2> {
    if vp.minimized == Some(true) || vp.maximized == Some(true) || vp.fullscreen == Some(true) {
        return None;
    }
    let inner = vp.inner_rect?.size();
    let monitor = vp.monitor_size?;
    if inner.x <= monitor.x && inner.y <= monitor.y { None } else { Some(inner.min(monitor)) }
}

#[derive(Default)]
pub struct WindowTracker {
    /// The last position of the window in the normal state (not minimized and not maximized)
    normal: Option<Geometry>,
    /// Whether the window is maximized, from the last frame where it was not minimized
    maximized: bool,
    /// The frame of the maximized window in physical pixels and its monitor's scale factor
    maximized_on: Option<(Rect, f32)>,
    /// Whether the one-time fit to the monitor (see `fit_to_monitor_once`) has been done
    fitted: bool,
}

impl WindowTracker {
    /// The initial state, what eframe read at startup.
    pub fn restored(storage: Option<&dyn eframe::Storage>) -> Self {
        let saved: Option<Settings> = storage.and_then(|s| eframe::get_value(s, STORAGE_KEY));
        Self { normal: saved.map(|s| s.normal_geometry), maximized: saved.is_some_and(|s| s.maximized), maximized_on: None, fitted: false }
    }

    /// Call every frame. `zoom` is the current egui zoom (`Context::zoom_factor`).
    pub fn observe(&mut self, vp: &ViewportInfo, zoom: f32) {
        // A minimized window has no position: keep what it was before minimizing
        if vp.minimized == Some(true) || vp.fullscreen == Some(true) {
            return;
        }
        let (Some(outer), Some(inner), Some(scale)) = (vp.outer_rect, vp.inner_rect, vp.native_pixels_per_point) else {
            return;
        };
        // egui reports rectangles in points: physical pixels / (zoom × monitor scale factor)
        let px = |p: Pos2| (p.to_vec2() * zoom * scale).to_pos2();
        if vp.maximized == Some(true) {
            self.maximized = true;
            self.maximized_on = Some((Rect::from_min_max(px(outer.min), px(outer.max)), scale));
        } else {
            self.maximized = false;
            self.normal = Some(Geometry { outer_position_pixels: Some(px(outer.min)), scale_factor: scale, inner_size_points: inner.size() * zoom });
        }
    }

    /// Once, after the window has appeared, resize it to its monitor when it is larger than the
    /// monitor: this replaces the size clamp eframe cannot be trusted with on Wayland (see
    /// `crate::clamp_size_to_monitor_size`). Runs on the first frame where both the window size
    /// and the monitor size are known, whether or not a resize was needed.
    pub fn fit_to_monitor_once(&mut self, ctx: &egui::Context) {
        if self.fitted {
            return;
        }
        let mut vp = ctx.input(|i| i.viewport().clone());
        if vp.inner_rect.is_none() {
            // winit reports no window position on Wayland, so `inner_rect` is always `None` there.
            // The size alone is all the fit needs, and egui-winit sets `screen_rect` from the
            // actual window size.
            vp.inner_rect = ctx.input(|i| i.raw.screen_rect);
        }
        if vp.inner_rect.is_none() || vp.monitor_size.is_none() {
            return;
        }
        self.fitted = true;
        if let Some(size) = fit_to_monitor(&vp) {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
        }
    }

    /// What to write to eframe storage; `None` means the window has not been seen yet.
    pub fn settings(&self) -> Option<Settings> {
        let mut normal = self.normal?;
        if self.maximized
            && let Some((area, scale)) = self.maximized_on
        {
            // The normal geometry may be left over from another monitor: the window was maximized where it
            // was never normal (dragged there maximized, or Win+Shift+arrow). Then
            // place the normal window at the centre of the monitor it is maximized on: eframe will maximize it there.
            let center = normal.outer_position_pixels.map(|p| p + normal.inner_size_points * normal.scale_factor / 2.0);
            if !center.is_some_and(|c| area.contains(c)) {
                let free = (area.size() - normal.inner_size_points * scale).max(Vec2::ZERO);
                normal.outer_position_pixels = Some(area.min + free / 2.0);
                normal.scale_factor = scale;
            }
        }
        Some(Settings { normal_geometry: normal, fullscreen: false, maximized: self.maximized })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::Storage;
    use egui::{pos2, vec2};
    use std::collections::HashMap;

    #[derive(Default)]
    struct MemStorage(HashMap<String, String>);

    impl Storage for MemStorage {
        fn get_string(&self, key: &str) -> Option<String> {
            self.0.get(key).cloned()
        }
        fn set_string(&mut self, key: &str, value: String) {
            self.0.insert(key.to_owned(), value);
        }
        fn remove_string(&mut self, key: &str) {
            self.0.remove(key);
        }
        fn flush(&mut self) {}
    }

    /// A frame with a window: rectangles in points, as egui reports them.
    fn frame(outer: Rect, inner: Rect, scale: f32, maximized: bool) -> ViewportInfo {
        ViewportInfo {
            outer_rect: Some(outer),
            inner_rect: Some(inner),
            native_pixels_per_point: Some(scale),
            minimized: Some(false),
            maximized: Some(maximized),
            fullscreen: Some(false),
            ..Default::default()
        }
    }

    /// Same as `frame`, on a monitor of the given size in points.
    fn frame_on_monitor(outer: Rect, inner: Rect, scale: f32, maximized: bool, monitor: Vec2) -> ViewportInfo {
        ViewportInfo { monitor_size: Some(monitor), ..frame(outer, inner, scale, maximized) }
    }

    fn minimized() -> ViewportInfo {
        ViewportInfo { native_pixels_per_point: Some(1.0), minimized: Some(true), maximized: Some(false), ..Default::default() }
    }

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::from_min_size(pos2(x, y), vec2(w, h))
    }

    /// eframe must read our entry as its own, field for field: otherwise the window silently opens at the default.
    #[test]
    fn matches_egui_winit_format() {
        let mut t = WindowTracker::default();
        t.observe(&frame(rect(2000.0, 100.0, 1296.0, 839.0), rect(2008.0, 131.0, 1280.0, 800.0), 1.5, false), 1.0);
        let ours = t.settings().unwrap();

        let mut st = MemStorage::default();
        eframe::set_value(&mut st, STORAGE_KEY, &ours);
        let theirs: egui_winit::WindowSettings = eframe::get_value(&st, STORAGE_KEY).expect("eframe did not read the entry");
        assert_eq!(theirs.inner_size_points(), vec2(1280.0, 800.0));
        eframe::set_value(&mut st, "theirs", &theirs);
        assert_eq!(st.get_string("theirs"), st.get_string(STORAGE_KEY));

        // and the other way round: read what eframe writes
        let back: Settings = eframe::get_value(&st, "theirs").unwrap();
        assert_eq!(back, ours);
    }

    #[test]
    fn stores_physical_pixels_and_size_without_zoom() {
        let mut t = WindowTracker::default();
        // monitor at 150%, app zoom 1.25: one point = 1.875 physical pixels
        t.observe(&frame(rect(1600.0, 80.0, 700.0, 450.0), rect(1604.0, 96.0, 692.0, 430.0), 1.5, false), 1.25);
        let g = t.settings().unwrap().normal_geometry;
        assert_eq!(g.outer_position_pixels, Some(pos2(3000.0, 150.0)));
        assert_eq!(g.scale_factor, 1.5);
        assert_eq!(g.inner_size_points, vec2(865.0, 537.5));
    }

    #[test]
    fn minimized_window_keeps_last_position() {
        let mut t = WindowTracker::default();
        t.observe(&frame(rect(2000.0, 100.0, 816.0, 539.0), rect(2008.0, 131.0, 800.0, 500.0), 1.0, false), 1.0);
        t.observe(&minimized(), 1.0);
        let s = t.settings().unwrap();
        assert!(!s.maximized);
        assert_eq!(s.normal_geometry.outer_position_pixels, Some(pos2(2000.0, 100.0)));
        assert_eq!(s.normal_geometry.inner_size_points, vec2(800.0, 500.0));
    }

    #[test]
    fn minimized_from_maximized_stays_maximized() {
        let mut t = WindowTracker::default();
        t.observe(&frame(rect(1930.0, 50.0, 816.0, 539.0), rect(1938.0, 81.0, 800.0, 500.0), 1.0, false), 1.0);
        t.observe(&frame(rect(1912.0, -8.0, 1936.0, 1056.0), rect(1920.0, 23.0, 1920.0, 1017.0), 1.0, true), 1.0);
        t.observe(&minimized(), 1.0);
        let s = t.settings().unwrap();
        assert!(s.maximized);
        assert_eq!(s.normal_geometry.outer_position_pixels, Some(pos2(1930.0, 50.0)));
    }

    #[test]
    fn maximized_on_other_monitor_moves_normal_geometry_there() {
        let mut t = WindowTracker::default();
        // a normal window on the primary 1920×1080 monitor (100%)
        t.observe(&frame(rect(100.0, 100.0, 816.0, 539.0), rect(108.0, 131.0, 800.0, 500.0), 1.0, false), 1.0);
        // maximized on the second monitor, 2560×1440 on the right (200%): 1280×720 in points
        let s = 2.0;
        let outer = Rect::from_min_max(pos2(1912.0, -8.0) / s, pos2(4488.0, 1448.0) / s);
        let inner = Rect::from_min_max(pos2(1920.0, 23.0) / s, pos2(4480.0, 1440.0) / s);
        t.observe(&frame(outer, inner, s, true), 1.0);

        let st = t.settings().unwrap();
        assert!(st.maximized);
        let g = st.normal_geometry;
        assert_eq!(g.scale_factor, 2.0);
        let pos = g.outer_position_pixels.unwrap();
        // centred on the second monitor: a 1600×1000 physical-pixel window, (2576 - 1600) / 2 and (1456 - 1000) / 2 from the corner
        assert_eq!(pos, pos2(1912.0 + 488.0, -8.0 + 228.0));
        assert_eq!(g.inner_size_points, vec2(800.0, 500.0));
    }

    #[test]
    fn maximized_on_same_monitor_keeps_normal_geometry() {
        let mut t = WindowTracker::default();
        t.observe(&frame(rect(2100.0, 200.0, 816.0, 539.0), rect(2108.0, 231.0, 800.0, 500.0), 1.0, false), 1.0);
        t.observe(&frame(rect(1912.0, -8.0, 1936.0, 1056.0), rect(1920.0, 23.0, 1920.0, 1017.0), 1.0, true), 1.0);
        let g = t.settings().unwrap().normal_geometry;
        assert_eq!(g.outer_position_pixels, Some(pos2(2100.0, 200.0)));
    }

    #[test]
    fn fit_to_monitor_none_when_window_fits() {
        let vp = frame_on_monitor(rect(0.0, 0.0, 1024.0, 724.0), rect(8.0, 31.0, 1000.0, 700.0), 1.0, false, vec2(1280.0, 800.0));
        assert_eq!(fit_to_monitor(&vp), None);
    }

    #[test]
    fn fit_to_monitor_clamps_width_only() {
        let vp = frame_on_monitor(rect(0.0, 0.0, 1624.0, 724.0), rect(8.0, 31.0, 1600.0, 700.0), 1.0, false, vec2(1280.0, 800.0));
        assert_eq!(fit_to_monitor(&vp), Some(vec2(1280.0, 700.0)));
    }

    #[test]
    fn fit_to_monitor_clamps_both_dimensions() {
        let vp = frame_on_monitor(rect(0.0, 0.0, 1624.0, 924.0), rect(8.0, 31.0, 1600.0, 900.0), 1.0, false, vec2(1280.0, 800.0));
        assert_eq!(fit_to_monitor(&vp), Some(vec2(1280.0, 800.0)));
    }

    #[test]
    fn fit_to_monitor_none_when_maximized_fullscreen_or_minimized() {
        let inner = rect(8.0, 31.0, 1600.0, 900.0);
        let maximized = frame_on_monitor(rect(0.0, 0.0, 1624.0, 924.0), inner, 1.0, true, vec2(1280.0, 800.0));
        assert_eq!(fit_to_monitor(&maximized), None);

        let mut fullscreen = frame_on_monitor(rect(0.0, 0.0, 1624.0, 924.0), inner, 1.0, false, vec2(1280.0, 800.0));
        fullscreen.fullscreen = Some(true);
        assert_eq!(fit_to_monitor(&fullscreen), None);

        let mut minimized = frame_on_monitor(rect(0.0, 0.0, 1624.0, 924.0), inner, 1.0, false, vec2(1280.0, 800.0));
        minimized.minimized = Some(true);
        assert_eq!(fit_to_monitor(&minimized), None);
    }

    #[test]
    fn fit_to_monitor_none_without_monitor_size() {
        let vp = frame(rect(0.0, 0.0, 1624.0, 924.0), rect(8.0, 31.0, 1600.0, 900.0), 1.0, false);
        assert_eq!(vp.monitor_size, None);
        assert_eq!(fit_to_monitor(&vp), None);
    }

    #[test]
    fn restored_settings_used_until_window_is_seen() {
        let mut st = MemStorage::default();
        let saved = Settings {
            normal_geometry: Geometry {
                outer_position_pixels: Some(pos2(2200.0, 300.0)),
                scale_factor: 1.25,
                inner_size_points: vec2(1000.0, 700.0),
            },
            fullscreen: false,
            maximized: true,
        };
        eframe::set_value(&mut st, STORAGE_KEY, &saved);
        let t = WindowTracker::restored(Some(&st));
        assert_eq!(t.settings(), Some(saved));
        assert_eq!(WindowTracker::default().settings(), None);
    }
}
