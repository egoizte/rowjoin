//! Find bar above the editor and the results table: query, "Aa" (case), "ab" (whole words),
//! ".*" (regular expression) toggles, match counter, and jumping to the previous and next match;
//! in the editor also replacement, in the table "show only rows with matches".

use super::icons::{self, Icon};
use super::theme::{self, Palette};
use crate::search::{FindOpts, MAX_MATCHES};
use egui::text::CCursorRange;
use egui::{Align, Event, EventFilter, Id, Key, Layout, Margin, Modifiers, Rect, Response, Sense, Stroke, TextEdit, Ui, pos2, vec2};

/// Which find bar field gets focus next frame.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Field {
    #[default]
    None,
    Query,
    Replace,
}

/// Find bar state.
#[derive(Clone, Default, Debug)]
pub struct FindBar {
    pub open: bool,
    pub query: String,
    pub replace: String,
    pub opts: FindOpts,
    /// The second row, replacement, is open (editor only)
    pub replace_open: bool,
    /// The table shows only rows with matches
    pub only_rows: bool,
    /// Focus a field and select its text
    pub focus: Field,
}

/// Where the find bar is shown.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Editor,
    Grid,
}

/// What was pressed in the find bar.
#[derive(Default, Debug)]
pub struct BarOut {
    pub next: bool,
    pub prev: bool,
    pub close: bool,
    pub replace: bool,
    pub replace_all: bool,
    /// The query or toggles changed: search again
    pub changed: bool,
    pub only_rows_changed: bool,
    /// Where the find bar was drawn
    pub rect: Option<Rect>,
}

/// Match count: current match index (from zero), total, and any regular expression error.
#[derive(Default)]
pub struct Count {
    pub current: Option<usize>,
    pub total: usize,
    pub error: Option<String>,
}

/// Last query in the program: a new find bar (in another tab) starts from it.
fn last_query_id() -> Id {
    Id::unique("find-last-query")
}

pub fn query_id(id: Id) -> Id {
    id.with("query")
}

pub fn replace_id(id: Id) -> Id {
    id.with("replace")
}

impl FindBar {
    /// Focus is in one of the find bar `id` fields (or was last frame: Esc drops focus before the code sees it).
    pub fn focused(ui: &Ui, id: Id) -> bool {
        let (q, r) = (query_id(id), replace_id(id));
        ui.memory(|m| m.has_focus(q) || m.has_focus(r))
    }

    /// Open (Ctrl+F) or switch to an already open bar. `seed` is the selected text: it becomes the query.
    /// Without it the previous query stays, and a new bar starts from the last query in the program.
    pub fn open_with(&mut self, ctx: &egui::Context, seed: Option<&str>, replace: bool) {
        match seed.filter(|s| !s.is_empty() && !s.contains('\n')) {
            Some(s) => self.query = s.to_string(),
            None if self.query.is_empty() => self.query = ctx.data(|d| d.get_temp::<String>(last_query_id())).unwrap_or_default(),
            None => {}
        }
        self.open = true;
        self.replace_open |= replace;
        self.focus = if replace && !self.query.is_empty() { Field::Replace } else { Field::Query };
    }

    /// Remember the query as the last searched one.
    pub fn remember(&self, ctx: &egui::Context) {
        if !self.query.is_empty() {
            ctx.data_mut(|d| d.insert_temp(last_query_id(), self.query.clone()));
        }
    }
}

/// F3 goes to the next match, Shift+F3 to the previous one. (`consume_key` without Shift in the pattern
/// would also take Shift+F3, so handle the Shift variant first.)
pub fn take_f3(ui: &Ui) -> (bool, bool) {
    ui.input_mut(|i| {
        let prev = i.consume_key(Modifiers::SHIFT, Key::F3);
        (i.consume_key(Modifiers::NONE, Key::F3), prev)
    })
}

/// Alt+C, Alt+W, Alt+R toggle case, whole word and regular expression (as in an IDE).
/// The letter must not reach the field: strip it from input in both the Latin and Russian layouts.
fn take_toggles(ui: &Ui, opts: &mut FindOpts) -> bool {
    ui.input_mut(|i| {
        let c = i.consume_key(Modifiers::ALT, Key::C);
        let w = i.consume_key(Modifiers::ALT, Key::W);
        let r = i.consume_key(Modifiers::ALT, Key::R);
        if c || w || r {
            i.events.retain(
                |e| !matches!(e, Event::Text(t) if matches!(t.as_str(), "c" | "C" | "с" | "С" | "w" | "W" | "ц" | "Ц" | "r" | "R" | "к" | "К")),
            );
        }
        opts.case ^= c;
        opts.word ^= w;
        opts.regex ^= r;
        c || w || r
    })
}

/// Toggle with a text label ("Aa", "ab", ".*"): when on, `selection` fill and an `accent` label.
fn toggle(ui: &mut Ui, p: &Palette, label: &str, underline: bool, on: &mut bool, tip: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(26.0, theme::us(24.0).max(24.0)), Sense::click());
    let r = rect.shrink2(vec2(1.0, 2.0));
    if *on {
        ui.painter().rect_filled(r, 4.0, p.selection);
    } else if resp.hovered() || resp.is_pointer_button_down_on() {
        ui.painter().rect_filled(r, 4.0, p.hover);
    }
    let color = if *on { p.accent } else { p.icon };
    let galley = ui.painter().layout_no_wrap(label.to_string(), theme::mono(theme::text_size::COMPACT), color);
    let at = rect.center() - galley.size() / 2.0;
    if underline {
        let y = at.y + galley.size().y - 1.0;
        ui.painter().hline((at.x - 1.0)..=(at.x + galley.size().x + 1.0), y, Stroke::new(1.0, color));
    }
    ui.painter().galley(at, galley, color);
    if resp.clicked() {
        *on = !*on;
    }
    resp.on_hover_text(tip)
}

/// Find bar input field. Enter, Esc and F3 never reach the field: the find bar handles them,
/// so focus stays in the field.
fn field(ui: &mut Ui, text: &mut String, id: Id, hint: String, width: f32, focus: bool) -> Response {
    if focus {
        let mut st = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
        st.cursor.set_char_range(Some(CCursorRange::select_all_str(text)));
        st.store(ui.ctx(), id);
        ui.memory_mut(|m| m.request_focus(id));
    }
    let edit = TextEdit::singleline(text).id(id).hint_text(hint).desired_width(width).font(egui::TextStyle::Monospace);
    let filter = edit.get_event_filter();
    ui.add(edit.event_filter(EventFilter { escape: true, ..filter }))
}

/// Counter "3 of 12", "No matches", or an expression error.
fn counter(ui: &mut Ui, p: &Palette, fb: &FindBar, c: &Count) {
    let total = if c.total >= MAX_MATCHES { format!("{MAX_MATCHES}+") } else { c.total.to_string() };
    let (text, color) = match (&c.error, c.total, c.current) {
        _ if fb.query.is_empty() => (String::new(), p.weak),
        (Some(_), _, _) => (t!("find-bad-regex"), p.red),
        (None, 0, _) => (t!("find-none"), p.weak),
        (None, _, Some(i)) => (t!("find-count", current = i + 1, total = total.as_str()), p.weak),
        (None, n, None) => (t!("find-total", n = n, total = total.as_str()), p.weak),
    };
    let font = theme::ui_font(theme::text_size::COMPACT);
    // the counter space is fixed so the buttons on the right do not jump while typing
    let galley = ui.painter().layout_no_wrap(text, font, color);
    let w = galley.size().x.max(theme::us(92.0));
    let (rect, resp) = ui.allocate_exact_size(vec2(w + 12.0, theme::us(24.0).max(24.0)), Sense::hover());
    ui.painter().galley(pos2(rect.left() + 6.0, rect.center().y - galley.size().y / 2.0), galley, color);
    if let Some(e) = &c.error {
        resp.on_hover_text(e);
    }
}

/// Draws the find bar across the full width of `ui` (above the editor or the table).
pub fn bar(ui: &mut Ui, p: &Palette, id: Id, fb: &mut FindBar, mode: Mode, count: &Count) -> BarOut {
    let mut out = BarOut::default();
    let (qid, rid) = (query_id(id), replace_id(id));
    let in_query = ui.memory(|m| m.has_focus(qid) || m.had_focus_last_frame(qid));
    let in_replace = ui.memory(|m| m.has_focus(rid) || m.had_focus_last_frame(rid));

    // ---- keys while focus is in the fields: before the fields themselves, so Enter does not defocus them
    if in_query || in_replace {
        // a pattern without Shift and Alt also matches presses with them: take the more specific ones first
        let (enter, shift_enter, all, esc) = ui.input_mut(|i| {
            let all = i.consume_key(Modifiers::COMMAND | Modifiers::ALT, Key::Enter);
            let shift_enter = i.consume_key(Modifiers::SHIFT, Key::Enter);
            (i.consume_key(Modifiers::NONE, Key::Enter), shift_enter, all, i.consume_key(Modifiers::NONE, Key::Escape))
        });
        if esc {
            out.close = true;
        }
        if in_query {
            out.next |= enter;
            out.prev |= shift_enter;
        } else {
            out.replace |= enter && mode == Mode::Editor;
        }
        out.replace_all |= all && mode == Mode::Editor;
        let (n, pv) = take_f3(ui);
        out.next |= n;
        out.prev |= pv;
        out.changed |= take_toggles(ui, &mut fb.opts);
    }

    let focus = std::mem::take(&mut fb.focus);
    let before = (fb.query.clone(), fb.opts);
    let field_w = theme::cs(240.0);
    let resp = egui::Frame::new().fill(p.panel).inner_margin(Margin::symmetric(6, 2)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing = vec2(1.0, 2.0);
        ui.horizontal(|ui| {
            if mode == Mode::Editor {
                let icon = if fb.replace_open { Icon::ChevronDown } else { Icon::ChevronRight };
                if icons::button_ex(ui, icon, true, Some(p.weak), &t!("find-toggle-replace")).clicked() {
                    fb.replace_open = !fb.replace_open;
                    if fb.replace_open {
                        fb.focus = Field::Replace;
                    }
                }
            }
            field(ui, &mut fb.query, qid, t!("find-hint"), field_w, focus == Field::Query);
            ui.add_space(4.0);
            toggle(ui, p, "Aa", false, &mut fb.opts.case, &t!("find-case"));
            toggle(ui, p, "ab", true, &mut fb.opts.word, &t!("find-word"));
            toggle(ui, p, ".*", false, &mut fb.opts.regex, &t!("find-regex"));
            counter(ui, p, fb, count);
            let any = count.total > 0;
            if icons::button_ex(ui, Icon::ArrowUp, any, None, &t!("find-prev")).clicked() {
                out.prev = true;
            }
            if icons::button_ex(ui, Icon::ArrowDown, any, None, &t!("find-next")).clicked() {
                out.next = true;
            }
            if mode == Mode::Grid {
                icons::separator(ui);
                let color = fb.only_rows.then_some(p.accent);
                if icons::button_ex(ui, Icon::Filter, true, color, &t!("find-only-rows")).clicked() {
                    fb.only_rows = !fb.only_rows;
                    out.only_rows_changed = true;
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if icons::button(ui, Icon::Close, &t!("find-close")).clicked() {
                    out.close = true;
                }
            });
        });
        if mode == Mode::Editor && fb.replace_open {
            ui.horizontal(|ui| {
                ui.allocate_exact_size(vec2(26.0, 1.0), Sense::hover());
                field(ui, &mut fb.replace, rid, t!("find-replace-hint"), field_w, focus == Field::Replace);
                ui.add_space(4.0);
                let any = count.total > 0;
                if icons::text_button(ui, &t!("find-replace"), false, any).on_hover_text(t!("find-replace-tip")).clicked() && any {
                    out.replace = true;
                }
                if icons::text_button(ui, &t!("find-replace-all"), false, any).on_hover_text(t!("find-replace-all-tip")).clicked() && any {
                    out.replace_all = true;
                }
            });
        }
    });
    let r: Rect = resp.response.rect;
    ui.painter().hline(r.x_range(), r.bottom(), Stroke::new(1.0, p.border));
    out.rect = Some(r);
    out.changed |= (fb.query.clone(), fb.opts) != before;
    if out.changed || out.next || out.prev {
        fb.remember(ui.ctx());
    }
    out
}
