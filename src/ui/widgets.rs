//! Shared interface elements following the guideline (docs/ui-guidelines.md, "Element states" and "Elements" sections).
//! A new dialog or panel is assembled from these instead of styling buttons and checkboxes on its own.

use super::icons::{self, Icon};
use super::theme::{self, pal, text_size};
use egui::text::{CCursor, CCursorRange};
use egui::{
    Align2, Button, ComboBox, Event, Frame, Id, Key, Margin, Modifiers, MouseWheelUnit, Rect, Response, RichText, Role, Sense, Stroke, StrokeKind,
    TextEdit, TextStyle, TextWrapMode, Ui, Vec2, Widget, WidgetInfo, WidgetText, pos2, vec2,
};
use std::ops::RangeInclusive;

/// Keyboard shortcuts that the code shows itself (tooltips, `shortcut_text`).
/// In translated texts shortcuts are written the same way: `Ctrl+Enter`, without spaces.
pub mod keys {
    /// Run the query; apply changes; the main action of a complex dialog
    pub const RUN: &str = "Ctrl+Enter";
    pub const RUN_SCRIPT: &str = "Alt+X";
    /// Query plan under the cursor without executing (EXPLAIN)
    pub const EXPLAIN: &str = "Ctrl+Shift+E";
    /// Plan with the query executed (EXPLAIN ANALYZE)
    pub const EXPLAIN_ANALYZE: &str = "Ctrl+Shift+A";
    pub const NEW_CONSOLE: &str = "Ctrl+]";
    /// Hide or restore the script results panel
    pub const RESULTS: &str = "Ctrl+R";
    pub const UNDO: &str = "Ctrl+Z";
    pub const ZOOM: &str = "Ctrl+Plus / Ctrl+Minus / Ctrl+0";
    pub const SETTINGS: &str = "Ctrl+Alt+S";
    pub const SELECT_COLUMN: &str = "Ctrl+A";
    pub const COPY: &str = "Ctrl+C";
    pub const EDIT: &str = "F2";
    /// In the table: mark rows for deletion or clear the mark
    pub const DELETE: &str = "Delete";
    /// In the table: a new row at the end
    pub const ADD_ROW: &str = "Alt+Insert";
    /// In the table: copies of the selected rows at the end
    pub const CLONE_ROW: &str = "Ctrl+D";
    /// Search in the script or table — wherever focus is
    pub const FIND: &str = "Ctrl+F";
    pub const REPLACE: &str = "Ctrl+H";
    pub const FIND_NEXT: &str = "F3 / Shift+F3";
    /// In the table: jump to a column by name
    pub const GOTO_COLUMN: &str = "Ctrl+G";
    /// In the SQL editor: line and block comment
    pub const COMMENT: &str = "Ctrl+/";
    pub const BLOCK_COMMENT: &str = "Ctrl+Shift+/";
    /// In the SQL editor: duplicate, delete, move lines
    pub const DUPLICATE_LINE: &str = "Ctrl+D";
    pub const DELETE_LINE: &str = "Ctrl+Y";
    pub const MOVE_LINE: &str = "Alt+Shift+Up / Alt+Shift+Down";
    /// Redo (Ctrl+Y deletes a line in the editor)
    pub const REDO: &str = "Ctrl+Shift+Z";
    /// Format SQL
    pub const FORMAT: &str = "Ctrl+Alt+L";
    /// Change the case of the selection
    pub const CASE: &str = "Ctrl+Shift+U";
    /// Extend the selection and shrink it back
    pub const EXTEND_SELECTION: &str = "Ctrl+W / Ctrl+Shift+W";
    /// Expand `*` into a column list
    pub const EXPAND_STAR: &str = "Alt+Enter";
    /// Information about the table or column under the cursor
    pub const QUICK_DOC: &str = "Ctrl+Q";
    /// Jump to a table by name
    pub const GOTO_TABLE: &str = "Ctrl+N";
    /// Console query history
    pub const HISTORY: &str = "Ctrl+Alt+E";
    /// Paste values from the clipboard into table cells
    pub const PASTE: &str = "Ctrl+V";
    /// Cell value in a separate window
    pub const OPEN_VALUE: &str = "Shift+Enter";
    /// Jump to the row referenced by a foreign key
    pub const FOLLOW_KEY: &str = "Ctrl+B";
}

#[cfg(debug_assertions)]
thread_local! {
    static FORCED: std::cell::Cell<Option<u8>> = const { std::cell::Cell::new(None) };
}

/// Debug (gallery): draw elements as if hovered (`Some(1)`) or pressed (`Some(2)`).
#[cfg(debug_assertions)]
pub fn force_state<R>(state: Option<u8>, f: impl FnOnce() -> R) -> R {
    FORCED.with(|c| c.set(state));
    let r = f();
    FORCED.with(|c| c.set(None));
    r
}

/// State shade taking the gallery override into account.
fn forced(shade: u8) -> u8 {
    #[cfg(debug_assertions)]
    if let Some(s) = FORCED.with(|c| c.get()) {
        return s;
    }
    shade
}

/// Spacing in dialogs (guideline section 4): the same for all windows.
pub mod gap {
    /// From the title (and its second line) to the content
    pub const AFTER_TITLE: f32 = 8.0;
    /// Between content groups
    pub const GROUP: f32 = 8.0;
    /// Before the row of buttons
    pub const BEFORE_BUTTONS: f32 = 12.0;
}

/// Window title for modal and tool windows. The text is not selectable: the window is dragged by its title.
pub fn dialog_title(ui: &mut Ui, text: impl Into<String>) -> Response {
    ui.add(egui::Label::new(RichText::new(text).font(theme::ui_font(text_size::TITLE)).strong()).selectable(false))
}

/// Width of the label column: the same in every form and tab so fields line up.
pub fn form_label_width() -> f32 {
    theme::us(140.0)
}

/// "Label — field" form grid: 12 horizontal, 8 vertical, labels in the [`form_label_width`] column.
pub fn form_grid(id_salt: impl egui::AsIdSalt) -> egui::Grid {
    egui::Grid::new(id_salt).num_columns(2).spacing([12.0, 8.0]).min_col_width(form_label_width())
}

/// Second title line in the `weak` color: connection name, data source.
pub fn dialog_subtitle(ui: &mut Ui, text: impl Into<String>) -> Response {
    ui.add(egui::Label::new(RichText::new(text).color(pal(ui.ctx()).weak)).selectable(false).truncate())
}

/// Tool-window title: the same as a modal's, with "Close (Esc)" on the right.
/// Such windows don't show egui's title bar (`title_bar(false)`). Returns `true` if the close button was clicked.
pub fn window_title(ui: &mut Ui, text: impl Into<String>) -> bool {
    window_title_with(ui, text, |_| {})
}

/// The same as [`window_title`], plus window icon buttons to the left of the close button (`extra` draws them right to left).
pub fn window_title_with(ui: &mut Ui, text: impl Into<String>, extra: impl FnOnce(&mut Ui)) -> bool {
    let text = text.into();
    ui.horizontal(|ui| {
        dialog_title(ui, text);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let close = icons::button(ui, Icon::Close, &t!("window-close")).clicked();
            extra(ui);
            close
        })
        .inner
    })
    .inner
}

/// The window's primary button: `accent` fill, `on_accent` text; darker fill when hovered or pressed.
pub fn primary_button(ui: &mut Ui, enabled: bool, text: impl Into<String>) -> Response {
    let text = text.into();
    let p = pal(ui.ctx());
    // last frame's state: the fill color is needed before the button is drawn
    let key = ui.scope_id().with(("primary-button", text.as_str()));
    let shade: u8 = ui.data(|d| d.get_temp(key)).unwrap_or(0);
    let button = Button::new(RichText::new(text).strong().color(p.on_accent)).fill(theme::shade(p.accent, forced(shade)));
    let resp = ui.add_enabled(enabled, button);
    let now = if !enabled {
        0
    } else if resp.is_pointer_button_down_on() {
        2
    } else {
        u8::from(resp.hovered())
    };
    if now != shade {
        ui.data_mut(|d| d.insert_temp(key, now));
        ui.ctx().request_repaint();
    }
    resp
}

/// Destructive-action button (delete, write to a production database): red text.
pub fn danger_button(ui: &mut Ui, enabled: bool, text: impl Into<String>) -> Response {
    let p = pal(ui.ctx());
    ui.add_enabled(enabled, Button::new(RichText::new(text.into()).color(p.red)))
}

/// Dropdown with the same chevron as text buttons and the tree.
pub fn combo(id_salt: impl egui::AsIdSalt) -> ComboBox<'static> {
    ComboBox::from_id_salt(id_salt).icon(|ui, rect, _visuals, _open| {
        let p = pal(ui.ctx());
        let c = if ui.is_enabled() { p.weak } else { p.disabled };
        icons::paint(ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(12.0)), Icon::ChevronDown, c);
    })
}

/// What happened to the numeric field [`spin`] this frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct SpinOut {
    /// The value changed: via arrows, wheel, ↑/↓ or fully typed in
    pub changed: bool,
    /// Enter in the field; the typed value has already been applied
    pub enter: bool,
    /// Ctrl+Enter in the field
    pub commit: bool,
}

/// Numeric field with arrows on the right. Digits are typed on the keyboard: the value is applied as soon as
/// all `digits` digits are entered, on Enter and when leaving the field. ↑/↓, the mouse wheel and the arrows change it
/// by one; `wrap` makes the value wrap around at the range edge (hours, minutes).
pub fn spin(ui: &mut Ui, id: Id, value: &mut i32, range: RangeInclusive<i32>, digits: usize, wrap: bool) -> SpinOut {
    let p = pal(ui.ctx());
    let (lo, hi) = (*range.start(), *range.end());
    let step = |v: i32, d: i32| if wrap { lo + (v - lo + d).rem_euclid(hi - lo + 1) } else { v.saturating_add(d).clamp(lo, hi) };
    let shown = |v: i32| format!("{v:0digits$}");
    let (field, buf_id, fresh_id, wheel_id) = (id.with("field"), id.with("buf"), id.with("fresh"), id.with("wheel"));
    let mut out = SpinOut::default();
    let before = *value;
    let focused = ui.memory(|m| m.has_focus(field));
    let mut buf: String = if focused { ui.data(|d| d.get_temp(buf_id)).unwrap_or_else(|| shown(*value)) } else { shown(*value) };
    // typed but not yet applied — the arrows count from it
    let base = |buf: &str, v: i32| buf.parse::<i32>().map_or(v, |n| n.clamp(lo, hi));

    let font = TextStyle::Body.resolve(ui.style());
    let text_w = ui.painter().layout_no_wrap("0".repeat(digits), font, p.text).size().x + 2.0;
    let arrows_w = 14.0;
    let (rect, _) = ui.allocate_exact_size(vec2(6.0 + text_w + 4.0 + arrows_w + 2.0, ui.spacing().interact_size.y), Sense::hover());

    // keys before the field: otherwise ↑/↓ move the cursor in it and Enter drops focus
    let mut delta = 0;
    if focused {
        let (commit, enter, up, down) = ui.input_mut(|i| {
            (
                i.consume_key(Modifiers::COMMAND, Key::Enter),
                i.consume_key(Modifiers::NONE, Key::Enter),
                i.count_and_consume_key(Modifiers::NONE, Key::ArrowUp),
                i.count_and_consume_key(Modifiers::NONE, Key::ArrowDown),
            )
        });
        (out.commit, out.enter) = (commit, enter);
        delta += up as i32 - down as i32;
    }
    if ui.rect_contains_pointer(rect) {
        let wheel: f32 = ui.input(|i| {
            i.events
                .iter()
                .map(|e| match e {
                    Event::MouseWheel { unit: MouseWheelUnit::Point, delta, .. } => delta.y / 50.0,
                    Event::MouseWheel { delta, .. } => delta.y,
                    _ => 0.0,
                })
                .sum()
        });
        if wheel != 0.0 {
            let acc = ui.data(|d| d.get_temp::<f32>(wheel_id)).unwrap_or(0.0) + wheel;
            ui.data_mut(|d| d.insert_temp(wheel_id, acc.fract()));
            delta += acc.trunc() as i32;
            // the wheel changes the value instead of scrolling what is under the window
            ui.input_mut(|i| i.smooth_scroll_delta = Vec2::ZERO);
        }
    }

    ui.painter().rect(rect, 4.0, p.editor, Stroke::new(1.0, if focused { p.accent } else { p.input_border }), StrokeKind::Inside);
    let text_rect = Rect::from_min_size(rect.min + vec2(6.0, 0.0), vec2(text_w, rect.height()));
    let edit = TextEdit::singleline(&mut buf)
        .id(field)
        .frame(Frame::NONE)
        .margin(Margin::ZERO)
        .char_limit(digits)
        .return_key(None)
        .desired_width(text_w)
        .align(Align2::LEFT_CENTER);
    // the field goes in a child Ui: the whole spin's space is already allocated, `ui.put` would move the row cursor back
    let resp = ui.new_child(egui::UiBuilder::new().max_rect(text_rect)).put(text_rect, edit);
    buf.retain(|c| c.is_ascii_digit());
    if resp.gained_focus() {
        buf = shown(*value);
        ui.data_mut(|d| d.insert_temp(fresh_id, true));
    }
    if resp.changed() && buf.len() == digits && buf.parse::<i32>().is_ok_and(|n| range.contains(&n)) {
        *value = base(&buf, *value);
    }
    if resp.lost_focus() || out.enter || out.commit {
        *value = base(&buf, *value);
        buf = shown(*value);
    }

    // arrows: top and bottom halves of the strip on the right. They take no focus and don't give it to the field
    let arrows = Rect::from_min_max(pos2(rect.right() - 2.0 - arrows_w, rect.top() + 2.0), rect.right_bottom() - vec2(2.0, 2.0));
    for (half, icon, d) in
        [(arrows.split_top_bottom_at_fraction(0.5).0, Icon::ChevronUp, 1), (arrows.split_top_bottom_at_fraction(0.5).1, Icon::ChevronDown, -1)]
    {
        let r = ui.interact(half, id.with(d), Sense::CLICK);
        if r.hovered() || r.is_pointer_button_down_on() {
            ui.painter().rect_filled(half, 3.0, if r.is_pointer_button_down_on() { p.selection } else { p.hover });
        }
        icons::paint(ui.painter(), Rect::from_center_size(half.center(), Vec2::splat(10.0)), icon, if r.hovered() { p.text } else { p.weak });
        if r.clicked() {
            delta += d;
            if focused {
                // clicking an arrow dropped focus from the field — restore it
                ui.memory_mut(|m| m.request_focus(field));
                ui.data_mut(|d| d.insert_temp(fresh_id, true));
            }
        }
    }
    if delta != 0 {
        *value = step(base(&buf, *value), delta);
        buf = shown(*value);
        if focused {
            ui.data_mut(|d| d.insert_temp(fresh_id, true));
        }
    }
    out.changed = *value != before;

    // the field got focus or the number changed via an arrow — select all so typing replaces the number.
    // After a click, once the button is released: a mouse drag would otherwise clear the selection immediately
    let has_focus = ui.memory(|m| m.has_focus(field));
    if has_focus && ui.data(|d| d.get_temp::<bool>(fresh_id)).unwrap_or(false) && !ui.input(|i| i.pointer.any_down()) {
        let mut state = TextEdit::load_state(ui.ctx(), field).unwrap_or_default();
        state.cursor.set_char_range(Some(CCursorRange::select_all_str(&buf)));
        state.store(ui.ctx(), field);
        ui.data_mut(|d| d.remove::<bool>(fresh_id));
        ui.ctx().request_repaint();
    }
    if has_focus {
        ui.data_mut(|d| d.insert_temp(buf_id, buf));
    } else {
        ui.data_mut(|d| {
            d.remove::<String>(buf_id);
            d.remove::<bool>(fresh_id);
        });
    }
    out
}

/// Result of an action next to where it was made: a `Check`/`Cross` icon and text.
pub fn status_line(ui: &mut Ui, ok: bool, text: impl Into<String>) -> Response {
    let p = pal(ui.ctx());
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(14.0, 18.0), Sense::hover());
        let (icon, c) = if ok { (Icon::Check, p.green) } else { (Icon::Cross, p.red) };
        icons::paint(ui.painter(), Rect::from_center_size(r.center(), vec2(12.0, 12.0)), icon, c);
        ui.label(RichText::new(text.into()).color(if ok { p.text } else { p.red }))
    })
    .inner
}

/// File path field. Without focus a long path is shown from the end — "…\folder\file.csv": the file name matters more
/// than the start of the path, and egui's single-line field without focus always shows the start. The full path is in the tooltip.
/// A click or Tab opens a normal text field with the cursor at the end.
pub fn path_field(ui: &mut Ui, id_salt: impl egui::AsIdSalt, path: &mut String, width: f32) -> Response {
    let id = ui.make_persistent_id(id_salt);
    if ui.memory(|m| m.has_focus(id)) {
        return ui.add(TextEdit::singleline(path).id(id).desired_width(width));
    }
    let font = TextStyle::Body.resolve(ui.style());
    let painter = ui.painter().clone();
    // space for the text: without the field's inner margins (the theme sets those) and with some slack
    let short = elide_start(path, width - 20.0, |s| painter.layout_no_wrap(s.to_string(), font.clone(), egui::Color32::WHITE).size().x);
    let mut shown = short.as_deref().unwrap_or(path.as_str());
    let mut resp = ui.add(TextEdit::singleline(&mut shown).id(id.with("shown")).desired_width(width).text_color(pal(ui.ctx()).text));
    if short.is_some() {
        resp = resp.on_hover_text(path.as_str());
    }
    // focus the real field once the button is released: releasing over a field that did not exist
    // last frame, egui treats as a click elsewhere and drops focus
    if resp.has_focus() && !ui.input(|i| i.pointer.any_down()) {
        let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
        state.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(path.chars().count()))));
        state.store(ui.ctx(), id);
        ui.memory_mut(|m| m.request_focus(id));
        ui.ctx().request_repaint();
    }
    resp
}

/// Text truncated from the start to width `room`: "…" and the longest tail that fits.
/// We try to cut at a path separator so a whole folder name remains; `None` means it fits entirely.
fn elide_start(text: &str, room: f32, width: impl Fn(&str) -> f32) -> Option<String> {
    if width(text) <= room {
        return None;
    }
    let at_separators = text.match_indices(['\\', '/']).map(|(i, _)| i);
    let anywhere = text.char_indices().map(|(i, _)| i).skip(1);
    at_separators.chain(anywhere).map(|i| format!("…{}", &text[i..])).find(|s| width(s) <= room).or_else(|| Some("…".to_string()))
}

/// Checkbox: `editor` background and `input_border` frame; when checked, `accent` fill and an `on_accent` check mark.
pub struct Check<'a> {
    value: &'a mut bool,
    text: WidgetText,
}

impl<'a> Check<'a> {
    pub fn new(value: &'a mut bool, text: impl Into<WidgetText>) -> Self {
        Self { value, text: text.into() }
    }
}

impl Widget for Check<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let on = *self.value;
        let (mut resp, mark) = toggle(ui, self.text, Role::CheckBox, on, false);
        if resp.clicked() {
            *self.value = !on;
            resp.mark_changed();
        }
        if let Some((painter, r, c)) = mark
            && *self.value
        {
            let pt = |x: f32, y: f32| pos2(r.left() + r.width() * x, r.top() + r.height() * y);
            painter.add(egui::Shape::line(vec![pt(0.24, 0.52), pt(0.43, 0.71), pt(0.77, 0.32)], Stroke::new(1.6, c)));
        }
        resp
    }
}

/// Radio button: like a checkbox but round; when selected, `accent` fill and an `on_accent` dot.
pub struct Radio {
    selected: bool,
    text: WidgetText,
}

impl Radio {
    pub fn new(selected: bool, text: impl Into<WidgetText>) -> Self {
        Self { selected, text: text.into() }
    }
}

impl Widget for Radio {
    fn ui(self, ui: &mut Ui) -> Response {
        let (resp, mark) = toggle(ui, self.text, Role::RadioButton, self.selected, true);
        if let Some((painter, r, c)) = mark
            && self.selected
        {
            painter.circle_filled(r.center(), r.width() * 0.18, c);
        }
        resp
    }
}

pub fn checkbox(ui: &mut Ui, value: &mut bool, text: impl Into<WidgetText>) -> Response {
    ui.add(Check::new(value, text))
}

/// Radio button that writes `value` into `current` when selected.
pub fn radio_value<T: PartialEq>(ui: &mut Ui, current: &mut T, value: T, text: impl Into<WidgetText>) -> Response {
    let mut resp = ui.add(Radio::new(*current == value, text));
    if resp.clicked() && *current != value {
        *current = value;
        resp.mark_changed();
    }
    resp
}

/// Shared part of the checkbox and radio button: space, label, box in the requested state.
/// Returns where and in what color to draw the mark.
fn toggle(ui: &mut Ui, text: WidgetText, kind: Role, on: bool, round: bool) -> (Response, Option<(egui::Painter, Rect, egui::Color32)>) {
    let p = pal(ui.ctx());
    let size = theme::us(14.0).round();
    let gap = 6.0;
    let label = text.text().to_string();
    let galley = text.into_galley(ui, Some(TextWrapMode::Extend), f32::INFINITY, TextStyle::Body);
    let h = ui.spacing().interact_size.y.max(galley.size().y);
    let (rect, resp) = ui.allocate_exact_size(vec2(size + gap + galley.size().x, h), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(kind, ui.is_enabled(), on, &label));
    if !ui.is_rect_visible(rect) {
        return (resp, None);
    }
    let enabled = ui.is_enabled();
    // a disabled Ui draws everything at 50% opacity itself, like the built-in widgets
    let shade = if !enabled {
        0
    } else if resp.is_pointer_button_down_on() {
        2
    } else {
        forced(u8::from(resp.hovered()))
    };
    let r = Rect::from_center_size(pos2(rect.left() + size / 2.0, rect.center().y), Vec2::splat(size));
    let (fill, stroke) = if on {
        let c = theme::shade(p.accent, shade);
        (c, c)
    } else {
        let border = match shade {
            2 => p.widget_active,
            1 => p.widget_hover,
            _ => p.input_border,
        };
        (p.editor, border)
    };
    let stroke = if resp.has_focus() && !on { p.accent } else { stroke };
    let painter = ui.painter().clone();
    if round {
        painter.circle(r.center(), size / 2.0, fill, Stroke::new(1.0, stroke));
    } else {
        painter.rect(r, 4.0, fill, Stroke::new(1.0, stroke), StrokeKind::Inside);
    }
    if resp.has_focus() && on {
        painter.rect_stroke(r.expand(2.0), 6.0, Stroke::new(1.0, p.accent), StrokeKind::Inside);
    }
    painter.galley(pos2(r.right() + gap, rect.center().y - galley.size().y / 2.0), galley, p.text);
    (resp, Some((painter, r, p.on_accent)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_paths_keep_the_file_name() {
        let w = |s: &str| s.chars().count() as f32;
        let path = r"C:\Users\demo\Documents\Выгрузки\products.csv";
        assert_eq!(elide_start(path, 100.0, w), None);
        // cut at a separator: a whole folder name, then the file name
        assert_eq!(elide_start(path, 30.0, w).as_deref(), Some(r"…\Выгрузки\products.csv"));
        assert_eq!(elide_start(path, 20.0, w).as_deref(), Some(r"…\products.csv"));
        // the file name alone doesn't fit — the tail of the name
        assert_eq!(elide_start(path, 8.0, w).as_deref(), Some("…cts.csv"));
        assert_eq!(elide_start("/home/u/a.csv", 0.5, w).as_deref(), Some("…"));
    }
}
