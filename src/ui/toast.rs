//! Notifications in the bottom-right corner of the window.
//!
//! This is for what can't be missed or must be read in full: outcomes of background operations
//! (export to a file, writing edits to the DB, connection loss), failures saving settings, scripts and passwords,
//! notes at startup. Instant feedback for a just-performed action ("Copied",
//! "Nothing to undo") stays in the status bar — see guideline section 12.

use super::icons::{self, Icon};
use super::theme::{Palette, pal, text_size, us};
use egui::{Align2, Id, Margin, Order, Pos2, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// Background operation in progress: spinner; stays until the outcome replaces it
    Progress,
    Success,
    Info,
    /// Needs attention, but is not an error
    Warning,
    Error,
}

/// Button under the notification text.
#[derive(Clone, Debug, PartialEq)]
pub enum ToastAction {
    /// Open the file with the default program
    OpenFile(PathBuf),
    /// Open the folder with the file selected
    ShowInFolder(PathBuf),
    /// Copy the notification text (present on every error)
    Copy(String),
}

pub struct Toast {
    pub id: u64,
    pub level: Level,
    pub title: String,
    /// Second part, smaller and in `weak`: the database error text, a path
    pub detail: Option<String>,
    pub actions: Vec<ToastAction>,
    /// How many seconds are left to show; `None` means until closed
    left: Option<f32>,
    /// How many times this same message arrived
    repeats: u32,
}

impl Toast {
    pub fn action(&mut self, a: ToastAction) -> &mut Self {
        self.actions.push(a);
        self
    }
}

/// We show no more notifications at once: the oldest goes.
const MAX: usize = 5;
/// The notification fades out in the last fraction of a second.
const FADE: f32 = 0.25;
/// Margin from the window edge and between notifications.
const GAP: f32 = 8.0;
/// Long text is cut to this many lines and characters; the full text is in the tooltip.
const MAX_LINES: usize = 6;
const MAX_CHARS: usize = 400;

/// How long to show. Success and info last as long as it takes to read (≈ 15 chars per second, 4 to 12 s);
/// warnings, errors and running operations last until closed.
fn lifetime(level: Level, title: &str, detail: Option<&str>) -> Option<f32> {
    match level {
        Level::Success | Level::Info => {
            let chars = title.chars().count() + detail.map_or(0, |d| d.chars().count());
            Some((3.0 + chars as f32 / 15.0).clamp(4.0, 12.0))
        }
        Level::Progress | Level::Warning | Level::Error => None,
    }
}

#[derive(Default)]
pub struct Toasts {
    list: Vec<Toast>,
    next: u64,
    /// Last frame's time: the countdown runs only while the window is focused and the mouse is not over notifications
    last_time: Option<f64>,
}

impl Toasts {
    /// A number for a notification that will appear later (a running operation and its outcome are one notification).
    pub fn reserve(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    /// New notification. If the same one is already on screen, it moves to the bottom of the stack with a repeat count.
    pub fn push(&mut self, level: Level, title: impl Into<String>, detail: Option<String>) -> &mut Toast {
        let title = title.into();
        if let Some(i) = self.list.iter().position(|t| t.level == level && t.title == title && t.detail == detail) {
            let mut t = self.list.remove(i);
            t.repeats += 1;
            t.left = lifetime(level, &t.title, t.detail.as_deref());
            self.list.push(t);
            return self.list.last_mut().expect("just added");
        }
        let id = self.reserve();
        self.set(id, level, title, detail)
    }

    /// Show notification `id` or replace its content in place ("Saving…" → "Export finished").
    /// If the user already closed it, the outcome appears again.
    pub fn set(&mut self, id: u64, level: Level, title: impl Into<String>, detail: Option<String>) -> &mut Toast {
        let title = title.into();
        let left = lifetime(level, &title, detail.as_deref());
        let toast = Toast { id, level, title, detail, actions: Vec::new(), left, repeats: 1 };
        if let Some(i) = self.list.iter().position(|t| t.id == id) {
            self.list[i] = toast;
            return &mut self.list[i];
        }
        if self.list.len() >= MAX {
            // no room: the oldest goes, running operations last
            let i = self.list.iter().position(|t| t.level != Level::Progress).unwrap_or(0);
            self.list.remove(i);
        }
        self.list.push(toast);
        self.list.last_mut().expect("just added")
    }

    pub fn close(&mut self, id: u64) {
        self.list.retain(|t| t.id != id);
    }

    #[cfg(test)]
    pub fn list(&self) -> &[Toast] {
        &self.list
    }

    /// Draw the stack: bottom-right corner is `corner`, new notifications at the bottom. `avoid` is a floating
    /// pager: if it is under the stack, the stack rises above it. Returns the pressed buttons.
    pub fn show(&mut self, ctx: &egui::Context, corner: Pos2, avoid: Option<Rect>) -> Vec<ToastAction> {
        let now = ctx.input(|i| i.time);
        let dt = self.last_time.map_or(0.0, |t| (now - t) as f32).max(0.0);
        self.last_time = Some(now);
        let mut out = Vec::new();
        if self.list.is_empty() {
            return out;
        }
        let p = pal(ctx);
        let width = us(340.0);
        let mut bottom = corner.y;
        if let Some(r) = avoid
            && r.max.x > corner.x - width
            && r.min.x < corner.x
            && r.min.y < bottom
        {
            bottom = r.min.y - GAP;
        }
        let top_limit = ctx.content_rect().top() + 40.0;
        let (mut closed, mut hovered) = (Vec::new(), false);
        for t in self.list.iter().rev() {
            let resp = egui::Area::new(Id::unique(("toast", t.id)))
                .order(Order::Foreground)
                .pivot(Align2::RIGHT_BOTTOM)
                .fixed_pos(pos2(corner.x, bottom))
                .show(ctx, |ui| {
                    if let Some(left) = t.left {
                        ui.multiply_opacity((left / FADE).clamp(0.0, 1.0));
                    }
                    card(ui, &p, t, width, &mut out, &mut closed);
                })
                .response;
            hovered |= resp.contains_pointer();
            bottom = resp.rect.top() - GAP;
            if bottom < top_limit {
                break;
            }
        }
        self.list.retain(|t| !closed.contains(&t.id));
        let focused = ctx.input(|i| i.focused);
        if focused && !hovered {
            for t in &mut self.list {
                if let Some(left) = &mut t.left {
                    *left -= dt;
                }
            }
            self.list.retain(|t| t.left.is_none_or(|l| l > 0.0));
        }
        // request the next frame for the start of the soonest fade; while the window is not focused there is nothing to wait for:
        // regaining focus will trigger a frame itself
        if let Some(soonest) = self.list.iter().filter_map(|t| t.left).reduce(f32::min)
            && focused
        {
            if soonest <= FADE {
                ctx.request_repaint();
            } else {
                ctx.request_repaint_after(std::time::Duration::from_secs_f32(soonest - FADE));
            }
        }
        out
    }
}

/// One notification: icon, text, buttons, and "Close" on the right.
fn card(ui: &mut Ui, p: &Palette, t: &Toast, width: f32, out: &mut Vec<ToastAction>, closed: &mut Vec<u64>) {
    let margin = Margin { left: 10, right: 4, top: 4, bottom: 8 };
    egui::Frame::new()
        .fill(p.editor)
        .stroke(Stroke::new(1.0, p.input_border))
        .corner_radius(8)
        .inner_margin(margin)
        .shadow(ui.visuals().popup_shadow)
        .show(ui, |ui| {
            let inner = width - f32::from(margin.left) - f32::from(margin.right);
            ui.set_width(inner);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let row = us(24.0).max(24.0);
                let (r, _) = ui.allocate_exact_size(vec2(16.0, row), Sense::hover());
                let icon_rect = Rect::from_center_size(r.center(), vec2(14.0, 14.0));
                match t.level {
                    Level::Progress => {
                        egui::Spinner::new().size(12.0).color(p.accent).paint_at(ui, Rect::from_center_size(r.center(), vec2(12.0, 12.0)))
                    }
                    Level::Success => icons::paint(ui.painter(), icon_rect, Icon::Check, p.green),
                    Level::Info => icons::paint(ui.painter(), icon_rect, Icon::Info, p.icon),
                    Level::Warning => icons::paint(ui.painter(), icon_rect, Icon::Warning, p.orange),
                    Level::Error => icons::paint(ui.painter(), icon_rect, Icon::Cross, p.red),
                }
                let text_w = inner - 16.0 - icons::BUTTON_WIDTH - 2.0 * 8.0;
                ui.vertical(|ui| {
                    ui.set_width(text_w);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    // the first line of text is centered on the icon
                    ui.add_space(((row - ui.text_style_height(&egui::TextStyle::Body)) / 2.0).max(0.0));
                    let (mut title, cut) = clip(&t.title);
                    if t.repeats > 1 {
                        title.push_str(&format!("  ×{}", t.repeats));
                    }
                    let mut text = RichText::new(title).color(if t.level == Level::Error { p.red } else { p.text });
                    if t.detail.is_some() {
                        text = text.strong();
                    }
                    let resp = ui.add(egui::Label::new(text).wrap());
                    if cut {
                        resp.on_hover_text(&t.title);
                    }
                    if let Some(d) = &t.detail {
                        let (short, cut) = clip(d);
                        let resp = ui.add(egui::Label::new(RichText::new(short).color(p.weak).size(text_size::COMPACT)).wrap());
                        if cut {
                            resp.on_hover_text(d);
                        }
                    }
                    let copy = (t.level == Level::Error).then(|| {
                        ToastAction::Copy(match &t.detail {
                            Some(d) => format!("{}\n{d}", t.title),
                            None => t.title.clone(),
                        })
                    });
                    if !t.actions.is_empty() || copy.is_some() {
                        ui.add_space(2.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            // button text lines up under the notification text: the button's padding goes into the gap near the icon
                            ui.add_space(-7.0);
                            for a in t.actions.iter().chain(copy.iter()) {
                                if icons::text_button(ui, &action_label(a), false, true).clicked() {
                                    out.push(a.clone());
                                }
                            }
                        });
                    }
                });
                if icons::button(ui, Icon::Close, &t!("toast-close")).clicked() {
                    closed.push(t.id);
                }
            });
        });
}

fn action_label(a: &ToastAction) -> String {
    match a {
        ToastAction::OpenFile(_) => t!("toast-open-file"),
        ToastAction::ShowInFolder(_) => t!("toast-show-in-folder"),
        ToastAction::Copy(_) => t!("toast-copy"),
    }
}

/// Long text: the first `MAX_LINES` lines and no more than `MAX_CHARS` characters, then "…".
/// The second value says whether the text was cut (the full text is then in the tooltip).
fn clip(s: &str) -> (String, bool) {
    let lines: Vec<&str> = s.trim_end().lines().collect();
    let mut out = lines.iter().take(MAX_LINES).copied().collect::<Vec<_>>().join("\n");
    let mut cut = lines.len() > MAX_LINES;
    if out.chars().count() > MAX_CHARS {
        out = out.chars().take(MAX_CHARS).collect();
        cut = true;
    }
    if cut { (format!("{}…", out.trim_end()), true) } else { (out, false) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn success_fades_by_itself_errors_and_progress_stay() {
        assert!(lifetime(Level::Success, "Скопировано", None).is_some_and(|l| (4.0..=12.0).contains(&l)));
        assert!(lifetime(Level::Info, &"а".repeat(1000), None).is_some_and(|l| l == 12.0));
        assert_eq!(lifetime(Level::Error, "Не удалось", None), None);
        assert_eq!(lifetime(Level::Warning, "Внимание", None), None);
        assert_eq!(lifetime(Level::Progress, "Записываю…", None), None);
    }

    #[test]
    fn progress_turns_into_its_result_in_place() {
        let mut ts = Toasts::default();
        let job = ts.reserve();
        ts.set(job, Level::Progress, "Записываю…", None);
        ts.push(Level::Error, "Другое", None);
        ts.set(job, Level::Success, "Готово", None).action(ToastAction::ShowInFolder("a.csv".into()));
        assert_eq!(ts.list().len(), 2);
        assert_eq!(ts.list()[0].id, job);
        assert_eq!(ts.list()[0].title, "Готово");
        assert_eq!(ts.list()[0].actions, vec![ToastAction::ShowInFolder("a.csv".into())]);
        // a notification closed by the user: the outcome is shown again
        ts.close(job);
        ts.set(job, Level::Error, "Сбой", None);
        assert!(ts.list().iter().any(|t| t.id == job && t.title == "Сбой"));
    }

    #[test]
    fn repeated_message_is_counted_not_duplicated() {
        let mut ts = Toasts::default();
        let first = ts.push(Level::Error, "prod", Some("связь потеряна".into())).id;
        ts.push(Level::Info, "Другое", None);
        let again = ts.push(Level::Error, "prod", Some("связь потеряна".into())).id;
        assert_eq!(first, again);
        assert_eq!(ts.list().len(), 2);
        assert_eq!(ts.list()[1].repeats, 2, "a repeat moves to the bottom of the stack");
    }

    #[test]
    fn oldest_goes_first_when_full_but_running_operations_stay() {
        let mut ts = Toasts::default();
        let job = ts.reserve();
        ts.set(job, Level::Progress, "Записываю…", None);
        for i in 0..MAX {
            ts.push(Level::Error, format!("ошибка {i}"), None);
        }
        assert_eq!(ts.list().len(), MAX);
        assert!(ts.list().iter().any(|t| t.id == job));
        assert!(!ts.list().iter().any(|t| t.title == "ошибка 0"));
    }

    #[test]
    fn long_text_is_clipped_with_ellipsis() {
        assert_eq!(clip("коротко"), ("коротко".into(), false));
        let many = (1..=10).map(|i| i.to_string()).collect::<Vec<_>>().join("\r\n");
        assert_eq!(clip(&many), ("1\n2\n3\n4\n5\n6…".into(), true));
        let (long, cut) = clip(&"я".repeat(500));
        assert!(cut && long.chars().count() == MAX_CHARS + 1);
        assert_eq!(clip("строка\r\n"), ("строка".into(), false));
    }
}
