//! SQL editor: highlighting, line numbers, current line, a box around the statement under the cursor,
//! execution marker (a check in the gutter and the time next to the statement), suggestions (autocomplete),
//! line and comment editing, bracket pairs, formatting, error underlines, and jumping to a table.

use super::find::{self, Count, Field, FindBar, Mode};
use super::icons::{self, Icon};
use super::theme::{self, Palette, pal};
use crate::app::{ErrorMark, ExecMarker, RunRequest};
use crate::complete::{self, Catalog, Completion, Kind, Meta, Need, Object, Star};
use crate::db::fmt_duration;
use crate::search::{self, MAX_MATCHES, Matcher};
use crate::sql::{self, Dialect, Tok};
use crate::textops::{self, Sel};
use egui::epaint::text::CharIndex;
use egui::text::{CCursor, CCursorRange, LayoutJob, TextFormat};
use egui::{
    Align, Align2, Color32, Event, EventFilter, FontId, Id, InputState, Key, LayerId, Modifiers, Order, Pos2, Rect, ScrollArea, Sense, Shape, Stroke,
    StrokeKind, SurrenderFocusOn, TextBuffer, TextEdit, Ui, pos2, vec2,
};
use std::ops::Range;
use std::sync::Arc;

/// Colors SQL into `LayoutJob`.
pub fn highlight(p: &Palette, src: &str, d: Dialect, font: FontId) -> LayoutJob {
    let toks = sql::tokenize(src, d);
    let mut job = LayoutJob::default();
    let line_height = theme::sql_line_height();
    job.first_row_min_height = line_height.unwrap_or_default();
    for (i, t) in toks.iter().enumerate() {
        let text = &src[t.start..t.end];
        let mut italics = false;
        let color = match t.kind {
            Tok::Space | Tok::Punct => p.ident,
            Tok::LineComment | Tok::BlockComment => {
                italics = true;
                p.comment
            }
            Tok::Str => p.string,
            Tok::QuotedIdent => p.qident,
            Tok::Number => p.number,
            Tok::Word => {
                let up = text.to_ascii_uppercase();
                let next_is_paren = toks.get(i + 1).is_some_and(|n| &src[n.start..n.end] == "(");
                if sql::is_keyword(&up) || sql::is_type(&up) {
                    p.kw
                } else if next_is_paren {
                    italics = true;
                    p.func
                } else {
                    p.ident
                }
            }
        };
        let mut fmt = TextFormat::simple(font.clone(), color);
        fmt.line_height = line_height;
        fmt.italics = italics;
        job.append(text, 0.0, fmt);
    }
    job
}

/// Read-only: highlighted SQL (DDL etc.).
pub fn code_view(ui: &mut Ui, id_salt: impl std::hash::Hash + std::fmt::Debug, text: &str, d: Dialect) {
    let p = pal(ui.ctx());
    ScrollArea::both().id_salt(id_salt).auto_shrink([false, false]).show(ui, |ui| {
        let job = highlight(&p, text, d, theme::mono(theme::text_size::BODY));
        let galley = ui.ctx().fonts_mut(|f| f.layout_job(job));
        ui.add(egui::Label::new(galley).selectable(true));
    });
}

pub struct EditorOutput {
    pub changed: bool,
    pub cursor_lc: (usize, usize),
    /// Metadata the suggestions were missing (load it and repaint)
    pub needs: Vec<Need>,
    /// Message for the status line (for example, how many replacements were made)
    pub notify: Option<String>,
    /// Open a table (Ctrl+B, Ctrl+click on a name)
    pub goto: Option<Object>,
}

/// Editor search state between frames (in egui's temporary memory).
#[derive(Clone, Default)]
struct EdFind {
    bar: FindBar,
    /// Start of the current match (byte). Matches are searched anew each frame (the text may have changed),
    /// the current one is the first from here; while the query is being typed, this is also where the search started.
    at: usize,
    /// The current match changed: select it in the editor and scroll to it
    reveal: bool,
}

/// Matches of the find bar query in the text.
#[derive(Default)]
struct Found {
    matcher: Option<Matcher>,
    matches: Vec<Range<usize>>,
    error: Option<String>,
}

fn search_text(text: &str, bar: &FindBar) -> Found {
    match Matcher::new(&bar.query, bar.opts) {
        Ok(Some(m)) => Found { matches: m.find_all(text, MAX_MATCHES), matcher: Some(m), error: None },
        Ok(None) => Found::default(),
        Err(e) => Found { error: Some(e), ..Default::default() },
    }
}

/// Selected text (if anything is selected).
fn selected_text(text: &str, r: CCursorRange) -> Option<String> {
    let cr = r.as_sorted_char_range();
    let (a, b) = (char_to_byte(text, cr.start.0), char_to_byte(text, cr.end.0));
    (a < b).then(|| text[a..b].to_string())
}

/// Editor selection in bytes (ordered).
fn selection_bytes(text: &str, r: CCursorRange) -> Range<usize> {
    let cr = r.as_sorted_char_range();
    char_to_byte(text, cr.start.0)..char_to_byte(text, cr.end.0)
}

/// Replacement via find. Ctrl+Z in the editor restores the previous text in one step: we record the previous
/// state as an undo point (the editor itself would not record it, since focus is in the find bar at that time).
/// `reps` are in ascending order and do not overlap.
fn replace_ranges(ctx: &egui::Context, id: Id, text: &mut String, reps: &[(Range<usize>, String)]) {
    let Some((first, with)) = reps.first() else { return };
    let mut st = TextEdit::load_state(ctx, id).unwrap_or_default();
    let mut undoer = st.undoer();
    let before = st.cursor.char_range().unwrap_or_else(|| CCursorRange::one(CCursor::new(0)));
    undoer.add_undo(&(before, text.clone()));
    let caret_byte = first.start + with.len();
    for (r, s) in reps.iter().rev() {
        text.replace_range(r.clone(), s);
    }
    st.set_undoer(undoer);
    st.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(text[..caret_byte].chars().count()))));
    st.store(ctx, id);
}

/// What to insert at `at`: the name and spaces so it does not stick to neighboring words.
fn drop_text(text: &str, at: usize, name: &str) -> String {
    let word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '"' | '`' | '$' | ')');
    let mut out = String::new();
    if text[..at].chars().next_back().is_some_and(word) {
        out.push(' ');
    }
    out.push_str(name);
    if text[at..].chars().next().is_some_and(word) {
        out.push(' ');
    }
    out
}

/// Select a match in the editor (and Esc from the find bar leaves it selected, so typing replaces it right away).
fn select_range(ctx: &egui::Context, id: Id, text: &str, r: &Range<usize>) {
    let mut st = TextEdit::load_state(ctx, id).unwrap_or_default();
    let (a, b) = (text[..r.start].chars().count(), text[..r.end].chars().count());
    st.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(a), CCursor::new(b))));
    st.store(ctx, id);
}

/// Rectangles of match `m` (one per line). Line wrapping is off: a text line is a layout row.
fn match_rects(galley: &egui::Galley, origin: Pos2, text: &str, line_starts: &[usize], m: &Range<usize>) -> Vec<Rect> {
    let line_of = |b: usize| line_starts.partition_point(|&s| s <= b).saturating_sub(1);
    let (l0, l1) = (line_of(m.start), line_of(m.end));
    let mut out = Vec::new();
    for (line, (row, &start)) in galley.rows.iter().zip(line_starts).enumerate().take(l1 + 1).skip(l0) {
        let x = |col: usize| row.pos.x + row.row.x_offset(CharIndex(col));
        let xa = if line == l0 { x(text[start..m.start].chars().count()) } else { row.pos.x };
        // the match continues on the next line: include the newline
        let xb = if line == l1 { x(text[start..m.end].chars().count()) } else { row.rect().right() + 4.0 };
        if xb > xa {
            let r = row.rect();
            out.push(Rect::from_x_y_ranges(xa..=xb, r.y_range()).translate(origin.to_vec2()));
        }
    }
    out
}

fn line_of(text: &str, byte: usize) -> usize {
    text.as_bytes()[..byte.min(text.len())].iter().filter(|&&b| b == b'\n').count()
}

/// Suggestion popup state between frames (in egui's temporary memory).
#[derive(Clone, Default)]
struct Popup {
    open: bool,
    /// Opened manually (Ctrl+Space): shown even for an empty word
    explicit: bool,
    /// Start of the word the popup is open for: when the cursor moves to another word, the popup closes
    anchor: Option<usize>,
    selected: usize,
    /// Typed prefix at which the suggestion was selected: typing further resets the selection to the first
    prefix: String,
    /// Word for which the popup was closed with Esc: while it is being completed, the popup does not reopen on its own
    dismissed: Option<usize>,
    /// Selection moved with the keyboard: scroll the list to it
    scroll: bool,
}

/// Cursor position (byte) if there is no selection.
fn caret_byte(text: &str, r: Option<CCursorRange>) -> Option<usize> {
    let r = r?;
    (r.primary.index == r.secondary.index).then(|| char_to_byte(text, r.primary.index.0))
}

/// Suggestions if the popup should be visible right now.
fn visible(text: &str, caret: Option<usize>, d: Dialect, cat: Option<&dyn Catalog>, pop: &mut Popup) -> Option<Completion> {
    let c = complete::complete(text, caret?, d, cat)?;
    match pop.anchor {
        None => pop.anchor = Some(c.start),
        Some(a) if a != c.start => return None,
        Some(_) => {}
    }
    if !pop.explicit {
        let short = c.prefix.chars().count() < c.auto_min && !(c.qualified && c.prefix.is_empty());
        // the only suggestion is what is already typed: nothing to show
        let done = c.items.len() == 1 && c.items[0].insert == text[c.start..c.end];
        if pop.dismissed == Some(c.start) || short || done {
            return None;
        }
    }
    if c.items.is_empty() && !c.loading && !c.login {
        return None;
    }
    if pop.prefix != c.prefix {
        pop.prefix = c.prefix.clone();
        pop.selected = 0;
    }
    pop.selected = pop.selected.min(c.items.len().saturating_sub(1));
    Some(c)
}

/// Key presses without modifiers (Shift+arrows and Ctrl+Enter stay with the editor and shortcuts).
fn take_key(i: &mut InputState, key: Key) -> usize {
    let mut n = 0;
    i.events.retain(|e| {
        let hit = matches!(e, Event::Key { key: k, pressed: true, modifiers, .. } if *k == key && modifiers.is_none());
        n += usize::from(hit);
        !hit
    });
    n
}

fn has_key(i: &InputState, key: Key) -> bool {
    i.events.iter().any(|e| matches!(e, Event::Key { key: k, pressed: true, modifiers, .. } if *k == key && modifiers.is_none()))
}

/// Inserts a suggestion in place of the word under the cursor and places the cursor after it.
fn apply(ctx: &egui::Context, id: Id, text: &mut String, c: &Completion, it: &complete::Item) {
    text.replace_range(c.start..c.end, &it.insert);
    let mut at = c.start + it.insert.len();
    for _ in 0..it.back {
        at = text[..at].char_indices().next_back().map_or(c.start, |(i, _)| i);
    }
    let mut st = TextEdit::load_state(ctx, id).unwrap_or_default();
    st.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(text[..at].chars().count()))));
    st.store(ctx, id);
}

fn item_icon(painter: &egui::Painter, p: &Palette, r: Rect, it: &complete::Item) {
    let glyph = |g: &str, c: Color32| {
        painter.text(r.center(), Align2::CENTER_CENTER, g, theme::ui_font(theme::text_size::CAPTION), c);
    };
    match it.kind {
        Kind::Column if it.key => icons::paint(painter, r, Icon::Key, p.orange),
        Kind::Column => icons::paint(painter, r, Icon::Column, p.icon),
        Kind::Table | Kind::Alias => icons::paint(painter, r, Icon::Table, p.icon),
        Kind::View => icons::paint(painter, r, Icon::View, p.icon),
        Kind::Schema => icons::paint(painter, r, Icon::Schema, p.icon),
        Kind::Function => glyph("ƒ", p.func),
        Kind::Keyword => glyph("K", p.kw),
        Kind::Type => glyph("T", p.number),
        Kind::Join => icons::paint(painter, r, Icon::ForeignKey, p.blue),
    }
}

/// Suggestion popup below the word (or above it if there is no room below). Returns which suggestion was clicked.
fn popup_ui(ui: &Ui, p: &Palette, pop: &mut Popup, c: &Completion, word: Rect, popup_id: Id) -> Option<usize> {
    let ctx = ui.ctx();
    let font = theme::mono(theme::text_size::BODY);
    let small = theme::ui_font(theme::text_size::CAPTION);
    let row_h = theme::us(22.0).round();
    let painter = ui.painter();
    let measure = |s: &str, f: &FontId| painter.layout_no_wrap(s.to_string(), f.clone(), Color32::WHITE).size().x;
    let label_w = c.items.iter().take(60).map(|it| measure(&it.label, &font)).fold(0.0, f32::max);
    let detail_w = c.items.iter().take(60).map(|it| measure(&it.detail, &small)).fold(0.0, f32::max);
    let w = (28.0 + label_w + 24.0 + detail_w + 10.0).clamp(theme::us(220.0), theme::us(560.0));

    // estimate the height beforehand to decide whether to open down or up
    let rows = c.items.len().min(10) as f32 + if c.loading || c.login { 1.0 } else { 0.0 };
    let h = ctx.memory(|m| m.area_rect(popup_id)).map_or(rows * row_h + 12.0, |r| r.height());
    let screen = ctx.content_rect();
    let left = word.left() - 30.0;
    let area = egui::Area::new(popup_id).order(Order::Foreground).constrain(true);
    let area = if screen.bottom() - word.bottom() < h + 4.0 && word.top() - screen.top() > screen.bottom() - word.bottom() {
        area.pivot(Align2::LEFT_BOTTOM).fixed_pos(pos2(left, word.top() - 2.0))
    } else {
        area.pivot(Align2::LEFT_TOP).fixed_pos(pos2(left, word.bottom() + 2.0))
    };

    let mut clicked = None;
    area.show(ctx, |ui| {
        egui::Frame::popup(ui.style()).inner_margin(4).show(ui, |ui| {
            ui.set_width(w);
            ui.spacing_mut().item_spacing.y = 0.0;
            // the list height is set explicitly: otherwise scrolling uses the previous frame's size
            // and after the suggestions change (columns finished loading) some rows get clipped
            let list_h = row_h * c.items.len().min(10) as f32;
            ScrollArea::vertical().id_salt("list").max_height(list_h).min_scrolled_height(list_h).auto_shrink([false, true]).show(ui, |ui| {
                let moved = ui.input(|i| i.pointer.is_moving());
                let prefix = c.prefix.to_lowercase();
                for (i, it) in c.items.iter().enumerate() {
                    let (r, resp) = ui.allocate_exact_size(vec2(w, row_h), Sense::click());
                    if resp.hovered() && moved {
                        pop.selected = i;
                    }
                    let painter = ui.painter();
                    if i == pop.selected {
                        painter.rect_filled(r, 4.0, p.selection);
                        if pop.scroll {
                            ui.scroll_to_rect(r, None);
                        }
                    }
                    item_icon(painter, p, Rect::from_center_size(pos2(r.left() + 12.0, r.center().y), vec2(14.0, 14.0)), it);
                    // the typed part of the name is drawn in the accent color
                    let color = match it.kind {
                        Kind::Keyword | Kind::Type => p.kw,
                        Kind::Function => p.func,
                        _ => p.text,
                    };
                    let mut job = LayoutJob::default();
                    let split = if !prefix.is_empty() && it.label.to_lowercase().starts_with(&prefix) {
                        it.label.char_indices().nth(prefix.chars().count()).map_or(it.label.len(), |(b, _)| b)
                    } else {
                        0
                    };
                    job.append(&it.label[..split], 0.0, TextFormat::simple(font.clone(), p.accent));
                    job.append(&it.label[split..], 0.0, TextFormat::simple(font.clone(), color));
                    let galley = ui.ctx().fonts_mut(|f| f.layout_job(job));
                    painter.galley(pos2(r.left() + 26.0, r.center().y - galley.size().y / 2.0), galley, color);
                    if !it.detail.is_empty() {
                        painter.text(pos2(r.right() - 6.0, r.center().y), Align2::RIGHT_CENTER, &it.detail, small.clone(), p.weak);
                    }
                    if resp.clicked() {
                        clicked = Some(i);
                    }
                }
            });
            if c.loading {
                ui.horizontal(|ui| {
                    ui.set_height(row_h);
                    ui.add_space(6.0);
                    ui.add(egui::Spinner::new().size(12.0).color(p.accent));
                    ui.label(egui::RichText::new(t!("completion-loading")).font(small.clone()).color(p.weak));
                });
            } else if c.login {
                // the connection is waiting for a password: do not open the password dialog in the middle of typing
                ui.horizontal(|ui| {
                    ui.set_height(row_h);
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new(t!("completion-connect")).font(small.clone()).color(p.weak));
                });
            }
        });
    });
    pop.scroll = false;
    clicked
}

// ---- text editing via keyboard shortcuts ----

/// Keyboard shortcut matched by logical or physical key: on the Russian layout Ctrl+/ arrives as a period.
fn take_combo(i: &mut InputState, mods: Modifiers, key: Key) -> bool {
    let mut hit = false;
    i.events.retain(|e| {
        let m = matches!(e, Event::Key { key: k, physical_key, pressed: true, modifiers, .. }
            if modifiers.matches_exact(mods) && (*k == key || *physical_key == Some(key)));
        hit |= m;
        !m
    });
    hit
}

/// Editor selection in bytes: `anchor` is where the selection started, `head` is where the cursor is.
fn sel_of(text: &str, r: CCursorRange) -> Sel {
    Sel { anchor: char_to_byte(text, r.secondary.index.0), head: char_to_byte(text, r.primary.index.0) }
}

fn set_sel(st: &mut egui::text_edit::TextEditState, text: &str, s: Sel) {
    let c = |b: usize| CCursor::new(text[..b.min(text.len())].chars().count());
    st.cursor.set_char_range(Some(CCursorRange::two(c(s.anchor), c(s.head))));
}

/// Edit with an undo point: Ctrl+Z restores the previous text in one step.
fn commit(ctx: &egui::Context, id: Id, text: &mut String, ch: textops::Change) {
    let mut st = TextEdit::load_state(ctx, id).unwrap_or_default();
    let mut undoer = st.undoer();
    let before = st.cursor.char_range().unwrap_or_else(|| CCursorRange::one(CCursor::new(0)));
    undoer.add_undo(&(before, text.clone()));
    *text = ch.text;
    set_sel(&mut st, text, ch.sel);
    st.set_undoer(undoer);
    st.store(ctx, id);
}

/// Edit made while typing (bracket pair): undo happens together with the typed text around it.
fn commit_typed(ctx: &egui::Context, id: Id, text: &mut String, ch: textops::Change) {
    let mut st = TextEdit::load_state(ctx, id).unwrap_or_default();
    *text = ch.text;
    set_sel(&mut st, text, ch.sel);
    st.store(ctx, id);
}

fn store_sel(ctx: &egui::Context, id: Id, text: &str, s: Sel) {
    let mut st = TextEdit::load_state(ctx, id).unwrap_or_default();
    set_sel(&mut st, text, s);
    st.store(ctx, id);
}

fn text_hash(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

/// Position of `p` from the old text in the new one, if the texts differ only in whitespace: after the same number of
/// non-whitespace characters.
fn map_significant(old: &str, new: &str, p: usize) -> usize {
    let n = old[..p.min(old.len())].chars().filter(|c| !c.is_whitespace()).count();
    if n == 0 {
        return 0;
    }
    let mut seen = 0;
    for (i, c) in new.char_indices() {
        if !c.is_whitespace() {
            seen += 1;
            if seen == n {
                return i + c.len_utf8();
            }
        }
    }
    new.len()
}

/// Ctrl+Alt+L: format the selected lines (the whole text without a selection). The cursor stays on the same character.
fn reformat(text: &str, sel: Sel, d: Dialect) -> Option<textops::Change> {
    let r = sel.range();
    let (a, b) = if r.is_empty() {
        (0, text.len())
    } else {
        let a = textops::line_start(text, r.start);
        let b = if r.end > a && text[..r.end].ends_with('\n') { r.end - 1 } else { textops::line_end(text, r.end) };
        (a, b)
    };
    let src = &text[a..b];
    let out = crate::format::format(src, d)?;
    if out == src {
        return None;
    }
    let new = format!("{}{out}{}", &text[..a], &text[b..]);
    let map = |p: usize| map_significant(text, &new, p);
    let sel = if r.is_empty() { Sel::caret(map(sel.head)) } else { Sel { anchor: map(sel.anchor), head: map(sel.head) } };
    Some(textops::Change { text: new, sel })
}

/// Chain of selection extensions (Ctrl+W) so Ctrl+Shift+W can walk back through the same steps.
#[derive(Clone, Default)]
struct Extend {
    hash: u64,
    /// Selections before each extension
    stack: Vec<Sel>,
    /// Selection after the last extension: if the cursor moved, the chain starts over
    last: Option<Sel>,
}

/// Object info popup (Ctrl+Q) state between frames.
#[derive(Clone)]
struct Doc {
    at: usize,
    hash: u64,
}

/// `*` expansion waiting for columns to load.
#[derive(Clone)]
struct StarWait {
    at: usize,
    hash: u64,
    since: f64,
}

/// Unknown names in the text: recomputed when the text changes and once a second (tables finished loading).
#[derive(Clone, Default)]
struct Diags {
    hash: u64,
    at: f64,
    list: Arc<Vec<complete::Diag>>,
}

fn problem_text(pr: &complete::Unknown) -> String {
    match pr {
        complete::Unknown::Schema(name) => t!("diag-unknown-schema", name = name.clone()),
        complete::Unknown::Table(name) => t!("diag-unknown-table", name = name.clone()),
        complete::Unknown::Column { column, table } => t!("diag-unknown-column", column = column.clone(), table = table.clone()),
    }
}

/// Wavy line under the text.
fn squiggle(painter: &egui::Painter, r: Rect, color: Color32) {
    let y = r.bottom() - 1.0;
    let mut pts = Vec::new();
    let mut x = r.left();
    let mut up = false;
    while x <= r.right() + 0.1 {
        pts.push(pos2(x, if up { y - 2.0 } else { y }));
        x += 2.0;
        up = !up;
    }
    if pts.len() >= 2 {
        painter.add(Shape::line(pts, Stroke::new(1.0, color)));
    }
}

/// Info about the table or column under the cursor (Ctrl+Q).
fn doc_ui(ui: &Ui, p: &Palette, at: Rect, obj: &Object, cat: &dyn Catalog, needs: &mut Vec<Need>, popup_id: Id) {
    let mono = theme::mono(theme::text_size::BODY);
    let small = theme::ui_font(theme::text_size::CAPTION);
    egui::Area::new(popup_id).order(Order::Foreground).constrain(true).pivot(Align2::LEFT_TOP).fixed_pos(pos2(at.left(), at.bottom() + 2.0)).show(
        ui.ctx(),
        |ui| {
            egui::Frame::popup(ui.style()).inner_margin(8).show(ui, |ui| {
                ui.set_max_width(theme::us(520.0));
                let col_line = |ui: &mut Ui, c: &crate::db::ColumnInfo| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.label(egui::RichText::new(&c.name).font(mono.clone()).color(p.text));
                        ui.label(egui::RichText::new(&c.data_type).font(mono.clone()).color(p.kw));
                        let mut flags = Vec::new();
                        if c.primary_key {
                            flags.push("PK".to_string());
                        }
                        if !c.nullable {
                            flags.push("NOT NULL".to_string());
                        }
                        if let Some(dv) = &c.default {
                            flags.push(format!("DEFAULT {dv}"));
                        }
                        if !flags.is_empty() {
                            ui.label(egui::RichText::new(flags.join("  ")).font(small.clone()).color(p.weak));
                        }
                    });
                };
                match obj {
                    Object::Table { schema, name, kind } => {
                        let what = match kind {
                            crate::db::TableKind::Table => t!("doc-table"),
                            _ => t!("doc-view"),
                        };
                        ui.label(egui::RichText::new(format!("{what} {schema}.{name}")).font(small.clone()).color(p.weak));
                        ui.add_space(4.0);
                        match cat.columns(schema, name) {
                            Meta::Ready(cols) => {
                                const SHOWN: usize = 40;
                                for c in cols.iter().take(SHOWN) {
                                    col_line(ui, c);
                                }
                                if cols.len() > SHOWN {
                                    ui.label(egui::RichText::new(t!("doc-more", n = cols.len() - SHOWN)).font(small.clone()).color(p.weak));
                                }
                            }
                            Meta::Missing | Meta::Loading => {
                                needs.push(Need::Columns(schema.clone(), name.clone()));
                                ui.horizontal(|ui| {
                                    ui.add(egui::Spinner::new().size(12.0).color(p.accent));
                                    ui.label(egui::RichText::new(t!("completion-loading")).font(small.clone()).color(p.weak));
                                });
                            }
                            _ => {}
                        }
                    }
                    Object::Column { schema, table, column } => {
                        ui.label(egui::RichText::new(format!("{} {schema}.{table}", t!("doc-column-of"))).font(small.clone()).color(p.weak));
                        ui.add_space(4.0);
                        if let Meta::Ready(cols) = cat.columns(schema, table)
                            && let Some(c) = cols.iter().find(|c| &c.name == column)
                        {
                            col_line(ui, c);
                        }
                    }
                }
            });
        },
    );
}

/// Insert a statement after the one under the cursor (separated by a blank line) and select it, for query history.
pub fn insert_statement(ctx: &egui::Context, id: Id, text: &mut String, sql_text: &str, d: Dialect) {
    let st = TextEdit::load_state(ctx, id);
    let caret = st.as_ref().and_then(|s| s.cursor.char_range()).map_or(text.len(), |r| char_to_byte(text, r.primary.index.0));
    let stmts = sql::split(text, d);
    let (at, semi) = match sql::statement_at(text, &stmts, caret) {
        Some(s) => {
            // a `;` after the statement: insert after it and append it to the inserted text too
            let rest = &text[s.end..];
            let after = rest.trim_start_matches([' ', '\t']).starts_with(';');
            let end = if after { s.end + rest.find(';').unwrap_or(0) + 1 } else { s.end };
            (end, after || text[s.start..s.end].ends_with(';'))
        }
        None => (text.len(), false),
    };
    let body = sql_text.trim();
    let body = if semi && !body.ends_with(';') { format!("{body};") } else { body.to_string() };
    let before = &text[..at];
    let lead = if before.trim().is_empty() || before.ends_with("\n\n") {
        String::new()
    } else if before.ends_with('\n') {
        "\n".to_string()
    } else {
        "\n\n".to_string()
    };
    let start = at + lead.len();
    let mut new = text.clone();
    new.insert_str(at, &format!("{lead}{body}"));
    let ch = textops::Change { sel: Sel { anchor: start, head: start + body.len() }, text: new };
    commit(ctx, id, text, ch);
    ctx.memory_mut(|m| m.request_focus(id));
    ctx.data_mut(|m| m.insert_temp(id.with("reveal"), true));
}

/// Select a piece of text (bytes) and show it: "Find in statement" on the plan tab.
pub fn select_bytes(ctx: &egui::Context, id: Id, text: &str, range: std::ops::Range<usize>) {
    if range.end > text.len() || !text.is_char_boundary(range.start) || !text.is_char_boundary(range.end) {
        return;
    }
    store_sel(ctx, id, text, Sel { anchor: range.start, head: range.end });
    ctx.data_mut(|m| m.insert_temp(id.with("focus_later"), true));
    ctx.request_repaint();
}

/// Multiline SQL editor. `cat` is connection metadata for suggestions
/// (without it only keywords and functions are suggested).
#[allow(clippy::too_many_arguments)]
pub fn sql_editor(
    ui: &mut Ui,
    id: Id,
    text: &mut String,
    d: Dialect,
    marker: Option<ExecMarker>,
    running_from: Option<usize>,
    cat: Option<&dyn Catalog>,
    error: Option<&ErrorMark>,
) -> EditorOutput {
    let p = pal(ui.ctx());
    let font = theme::mono(theme::text_size::BODY);
    let mut changed = false;
    let mut cursor_lc = (1, 1);
    let mut needs = Vec::new();
    let lines = text.split('\n').count().max(1);
    let digits = lines.to_string().len().max(2) as f32;
    let gutter_w = digits * theme::cs(8.0) + 34.0;

    // ---- suggestions: handle keys before the editor so arrows, Enter, Tab and Esc go to the popup
    let pop_id = id.with("complete");
    let popup_id = pop_id.with("popup");
    let mut pop: Popup = ui.data(|m| m.get_temp(pop_id)).unwrap_or_default();
    let focused = ui.memory(|m| m.has_focus(id));
    if !focused {
        pop.open = false;
    }
    if focused && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Space)) {
        pop = Popup { open: true, explicit: true, ..Default::default() };
    }
    if pop.open {
        match visible(text, caret_byte(text, cursor_range(ui, id)), d, cat, &mut pop) {
            Some(c) => {
                let n = c.items.len();
                let mut accept = false;
                ui.input_mut(|i| {
                    if take_key(i, Key::Escape) > 0 {
                        pop.open = false;
                        pop.dismissed = Some(c.start);
                        return;
                    }
                    if n == 0 {
                        return;
                    }
                    let down = take_key(i, Key::ArrowDown);
                    let up = take_key(i, Key::ArrowUp);
                    let page_down = take_key(i, Key::PageDown);
                    let page_up = take_key(i, Key::PageUp);
                    if down + up + page_down + page_up > 0 {
                        let sel = (pop.selected + down + n - up % n) % n;
                        pop.selected = (sel + 9 * page_down).min(n - 1).saturating_sub(9 * page_up);
                        pop.scroll = true;
                    }
                    if take_key(i, Key::Tab) > 0 {
                        accept = true;
                    } else if has_key(i, Key::Enter) {
                        // the suggestion matches what is typed: Enter simply inserts a newline
                        let it = &c.items[pop.selected];
                        if it.insert == text[c.start..c.end] && it.back == 0 {
                            pop.open = false;
                        } else {
                            take_key(i, Key::Enter);
                            accept = true;
                        }
                    }
                });
                if accept {
                    let it = &c.items[pop.selected];
                    apply(ui.ctx(), id, text, &c, it);
                    changed = true;
                    // right after FROM / JOIN show tables immediately
                    pop = if it.chain { Popup { open: true, explicit: true, ..Default::default() } } else { Popup::default() };
                }
            }
            None => pop.open = false,
        }
    }
    // while the popup is open, clicking it must not take focus away from the editor
    let pointer_on_popup =
        pop.open && ui.ctx().pointer_interact_pos().and_then(|pos| ui.ctx().layer_id_at(pos)) == Some(LayerId::new(Order::Foreground, popup_id));
    let mut clicked: Option<(Completion, usize)> = None;
    // name dragged from the tree: (byte to insert at; text)
    let mut dropped: Option<(usize, String)> = None;

    // ---- find and replace: Ctrl+F, Ctrl+H, F3; the find bar sits above the text
    let mut notify = None;
    let find_id = id.with("find");
    let mut fs: EdFind = ui.data(|m| m.get_temp(find_id)).unwrap_or_default();
    let in_bar = fs.bar.open && FindBar::focused(ui, find_id);
    // nothing has focus: Ctrl+F in a script tab searches the script
    let free = ui.memory(|m| m.focused().is_none() && m.top_modal_layer().is_none());
    let sel = cursor_range(ui, id);
    let mut nav = 0i32;
    if focused || in_bar || free {
        // Ctrl+H in an egui text field deletes a character: intercept it before the editor
        let (f, h) = ui.input_mut(|i| (i.consume_key(Modifiers::COMMAND, Key::F), i.consume_key(Modifiers::COMMAND, Key::H)));
        if f || h {
            let seed = if focused { sel.and_then(|r| selected_text(text, r)) } else { None };
            fs.bar.open_with(ui.ctx(), seed.as_deref(), h);
            if !in_bar {
                fs.at = sel.map_or(0, |r| selection_bytes(text, r).start);
            }
            fs.reveal = true;
        }
    }
    if focused {
        let (next, prev) = find::take_f3(ui);
        if (next || prev) && !fs.bar.open {
            // F3 without a find bar: continue with the last query, focus stays in the text
            fs.bar.open_with(ui.ctx(), None, false);
            fs.bar.focus = Field::None;
        }
        nav += i32::from(next) - i32::from(prev);
        // Esc in the text closes the find bar (unless it closed the suggestion popup)
        if fs.bar.open && ui.input_mut(|i| take_key(i, Key::Escape) > 0) {
            fs.bar.open = false;
        }
    }
    let mut found = if fs.bar.open { search_text(text, &fs.bar) } else { Found::default() };
    let mut cur = search::first_at_or_after(&found.matches, fs.at);
    if fs.bar.open {
        let count = Count { current: cur, total: found.matches.len(), error: found.error.clone() };
        let out = find::bar(ui, &p, find_id, &mut fs.bar, Mode::Editor, &count);
        nav += i32::from(out.next) - i32::from(out.prev);
        if out.changed {
            found = search_text(text, &fs.bar);
            cur = search::first_at_or_after(&found.matches, fs.at);
            fs.reveal = true;
            ui.ctx().request_repaint();
        }
        if out.replace
            && let (Some(c), Some(m)) = (cur, found.matcher.as_ref())
        {
            let r = found.matches[c].clone();
            let with = m.replacement(text, &r, &fs.bar.replace);
            replace_ranges(ui.ctx(), id, text, &[(r.clone(), with.clone())]);
            changed = true;
            // next is after the inserted text, even if it matches the query itself
            fs.at = r.start + with.len();
            found = search_text(text, &fs.bar);
            cur = search::first_at_or_after(&found.matches, fs.at);
            fs.reveal = true;
        }
        if out.replace_all
            && let Some(m) = found.matcher.as_ref()
            && !found.matches.is_empty()
        {
            let reps: Vec<(Range<usize>, String)> = found.matches.iter().map(|r| (r.clone(), m.replacement(text, r, &fs.bar.replace))).collect();
            replace_ranges(ui.ctx(), id, text, &reps);
            changed = true;
            notify = Some(t!("find-replaced", n = reps.len()));
            found = search_text(text, &fs.bar);
            cur = search::first_at_or_after(&found.matches, fs.at);
        }
        if out.close {
            fs.bar.open = false;
            // without focus egui collapses the selection to the cursor: select the match again
            // so it can be typed over right away
            if let Some(c) = cur {
                select_range(ui.ctx(), id, text, &found.matches[c]);
            }
            ui.memory_mut(|m| m.request_focus(id));
        }
    }
    // navigation: from the selection in the text (it holds the current match, or the cursor if it was moved)
    if nav != 0 && !found.matches.is_empty() {
        let n = found.matches.len();
        let s = cursor_range(ui, id).map_or(fs.at..fs.at, |r| selection_bytes(text, r));
        // while focus is in the find bar, a selected match in the text collapses to a cursor at its end
        let s = match cur.map(|c| &found.matches[c]) {
            Some(m) if s.is_empty() && s.start == m.end => m.clone(),
            _ => s,
        };
        let i = if nav > 0 {
            search::first_at_or_after(&found.matches, s.end).unwrap_or(0)
        } else {
            (found.matches.partition_point(|m| m.start < s.start) + n - 1) % n
        };
        cur = Some(i);
        fs.at = found.matches[i].start;
        fs.reveal = true;
    }
    let mut scroll_to_match = None;
    if fs.bar.open && fs.reveal {
        if let Some(c) = cur {
            select_range(ui.ctx(), id, text, &found.matches[c]);
            scroll_to_match = Some(found.matches[c].clone());
            // the query is being refined further: search from the start of this match
            fs.at = found.matches[c].start;
        }
        fs.reveal = false;
    }
    // ---- keyboard editing: lines, comments, case, selection, formatting; bracket pairs
    let mut goto: Option<Object> = None;
    let mut reveal = ui.data_mut(|m| m.remove_temp::<bool>(id.with("reveal"))).unwrap_or(false);
    // the selection came from outside via a click (`select_bytes`): focus once the mouse button is released,
    // otherwise egui drops it immediately because of the click outside the editor
    if ui.data(|m| m.get_temp::<bool>(id.with("focus_later"))).unwrap_or(false) {
        if ui.input(|i| !i.pointer.any_down() && !i.pointer.any_released()) {
            ui.data_mut(|m| m.remove_temp::<bool>(id.with("focus_later")));
            ui.memory_mut(|m| m.request_focus(id));
            reveal = true;
        } else {
            ui.ctx().request_repaint();
        }
    }
    let doc_id = id.with("doc");
    let star_id = id.with("star");
    let mut doc: Option<Doc> = ui.data(|m| m.get_temp(doc_id)).flatten();
    let mut star_wait: Option<StarWait> = ui.data(|m| m.get_temp(star_id)).flatten();
    let now = ui.input(|i| i.time);
    if !focused {
        doc = None;
    }
    if focused {
        let sel = cursor_range(ui, id).map_or(Sel::caret(text.len()), |r| sel_of(text, r));
        let ctx = ui.ctx().clone();
        // Esc closes the info popup (Ctrl+Q)
        if doc.is_some() && ui.input_mut(|i| take_key(i, Key::Escape) > 0) {
            doc = None;
        }
        let cmd = Modifiers::COMMAND;
        let (line_c, block_c, dup, del, mv_up, mv_down, fmt, case, ext, shrink, star, go, quick) = ui.input_mut(|i| {
            (
                take_combo(i, cmd, Key::Slash),
                take_combo(i, cmd | Modifiers::SHIFT, Key::Slash),
                take_combo(i, cmd, Key::D),
                take_combo(i, cmd, Key::Y),
                take_combo(i, Modifiers::ALT | Modifiers::SHIFT, Key::ArrowUp),
                take_combo(i, Modifiers::ALT | Modifiers::SHIFT, Key::ArrowDown),
                take_combo(i, cmd | Modifiers::ALT, Key::L),
                take_combo(i, cmd | Modifiers::SHIFT, Key::U),
                take_combo(i, cmd, Key::W),
                take_combo(i, cmd | Modifiers::SHIFT, Key::W),
                take_combo(i, Modifiers::ALT, Key::Enter),
                take_combo(i, cmd, Key::B),
                take_combo(i, cmd, Key::Q),
            )
        });
        if fmt || star {
            // Alt and Ctrl+Alt (AltGr) type a character: it must not end up in the text
            ui.input_mut(|i| i.events.retain(|e| !matches!(e, Event::Text(_))));
        }
        let mut change = None;
        if line_c {
            change = Some(textops::toggle_line_comment(text, sel, d));
        } else if block_c {
            change = Some(textops::toggle_block_comment(text, sel, d));
        } else if dup {
            change = Some(textops::duplicate(text, sel));
        } else if del {
            change = Some(textops::delete_lines(text, sel));
        } else if mv_up || mv_down {
            change = textops::move_lines(text, sel, mv_up);
        } else if case {
            change = textops::toggle_case(text, sel, d);
        } else if fmt {
            change = reformat(text, sel, d);
            if change.is_none() && crate::format::format(text, d).is_none() {
                notify = Some(t!("format-failed"));
            }
        }
        if let Some(ch) = change {
            commit(&ctx, id, text, ch);
            changed = true;
            reveal = true;
            pop.open = false;
        }
        // Ctrl+W / Ctrl+Shift+W: extend the selection to word, expression, brackets, statement, and back
        let ext_id = id.with("extend");
        let mut chain: Extend = ui.data(|m| m.get_temp(ext_id)).unwrap_or_default();
        let hash = text_hash(text);
        if chain.hash != hash || chain.last != Some(sel) {
            chain = Extend { hash, ..Default::default() };
        }
        if ext && let Some(next) = textops::extend_selection(text, sel, d) {
            chain.stack.push(sel);
            chain.last = Some(next);
            store_sel(&ctx, id, text, next);
            reveal = true;
        } else if shrink && let Some(prev) = chain.stack.pop() {
            chain.last = Some(prev);
            store_sel(&ctx, id, text, prev);
            reveal = true;
        }
        ui.data_mut(|m| m.insert_temp(ext_id, chain));
        if go && let Some(cat) = cat {
            match complete::object_at(text, sel.head, d, cat) {
                Some(o) if o.object.is_some() => goto = o.object,
                Some(o) if o.loading || !o.needs.is_empty() => {
                    needs.extend(o.needs);
                    notify = Some(t!("completion-loading"));
                }
                _ => notify = Some(t!("goto-nothing")),
            }
        }
        if quick {
            doc = Some(Doc { at: sel.head, hash: text_hash(text) });
        }
        if star {
            star_wait = match cat {
                Some(_) => Some(StarWait { at: sel.head, hash: text_hash(text), since: now }),
                None => {
                    notify = Some(t!("console-need-connection"));
                    None
                }
            };
        }
        // bracket and quote pairs: only when exactly one character was typed this frame and nothing else
        let single = ui.input(|i| {
            let texts: Vec<&String> = i.events.iter().filter_map(|e| if let Event::Text(t) = e { Some(t) } else { None }).collect();
            let other = i.events.iter().any(|e| {
                matches!(e, Event::Paste(_) | Event::Ime(_))
                    || matches!(e, Event::Key { key: Key::Backspace | Key::Delete | Key::Enter | Key::Tab, pressed: true, .. })
            });
            match texts.as_slice() {
                [t] if !other && t.chars().count() == 1 => t.chars().next(),
                _ => None,
            }
        });
        if let Some(ch) = single
            && let Some(change) = textops::type_char(text, sel, ch, d)
        {
            ui.input_mut(|i| i.events.retain(|e| !matches!(e, Event::Text(_))));
            commit_typed(&ctx, id, text, change);
            changed = true;
            // the word may have been wrapped in brackets: suggestions for it are no longer needed
            if !ch.is_alphanumeric() {
                pop.open = false;
            }
        }
        if sel.is_empty()
            && ui.input(|i| has_key(i, Key::Backspace))
            && let Some(change) = textops::backspace_pair(text, sel)
        {
            ui.input_mut(|i| take_key(i, Key::Backspace));
            commit_typed(&ctx, id, text, change);
            changed = true;
        }
    }
    // Alt+Enter on `*`: columns may still be loading: wait for them (at most 10 s, while the text is unchanged)
    if let Some(w) = star_wait.take()
        && let Some(cat) = cat
        && text_hash(text) == w.hash
        && now - w.since < 10.0
    {
        match complete::expand_star(text, w.at, d, cat) {
            Some(Star::Ready { range, insert }) => {
                let mut new = text.clone();
                new.replace_range(range.clone(), &insert);
                let end = range.start + insert.len();
                commit(ui.ctx(), id, text, textops::Change { text: new, sel: Sel::caret(end) });
                changed = true;
                reveal = true;
            }
            Some(Star::Loading(n)) => {
                needs.extend(n);
                star_wait = Some(w);
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
            }
            Some(Star::Fail(msg)) => notify = Some(msg),
            None => notify = Some(t!("star-not-here")),
        }
    }
    let find_open = fs.bar.open;
    let line_starts: Vec<usize> = if find_open && !found.matches.is_empty() {
        std::iter::once(0).chain(text.match_indices('\n').map(|(i, _)| i + 1)).collect()
    } else {
        Vec::new()
    };

    let diag_id = id.with("diag");
    let diags: Arc<Vec<complete::Diag>> = match cat {
        Some(cat) => {
            let mut dc: Diags = ui.data(|m| m.get_temp(diag_id)).unwrap_or_default();
            let hash = text_hash(text);
            if dc.hash != hash || now - dc.at > 1.0 {
                let (list, more) = complete::diagnostics(text, d, cat);
                needs.extend(more);
                dc = Diags { hash, at: now, list: Arc::new(list) };
                ui.data_mut(|m| m.insert_temp(diag_id, dc.clone()));
            }
            dc.list
        }
        None => Arc::default(),
    };
    let all_lines: Vec<usize> = std::iter::once(0).chain(text.match_indices('\n').map(|(i, _)| i + 1)).collect();
    let doc_popup = id.with("doc-popup");

    ScrollArea::both().id_salt(id.with("scroll")).auto_shrink([false, false]).show(ui, |ui| {
        let avail = ui.available_size();
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let (gutter, _) = ui.allocate_exact_size(vec2(gutter_w, avail.y.max(10.0)), Sense::hover());
            let bg_idx = ui.painter().add(Shape::Noop);
            // match highlighting: above the cursor line, below the text
            let find_idx = ui.painter().add(Shape::Noop);
            // bracket pair at the cursor
            let bracket_idx = ui.painter().add(Shape::Noop);

            let mut layouter = |ui: &Ui, buf: &dyn TextBuffer, _wrap: f32| -> Arc<egui::Galley> {
                let mut job = highlight(&p, buf.as_str(), d, font.clone());
                job.wrap.max_width = f32::INFINITY;
                ui.ctx().fonts_mut(|f| f.layout_job(job))
            };
            let edit = TextEdit::multiline(text)
                .id(id)
                .code_editor()
                .lock_focus(true)
                .frame(egui::Frame::NONE)
                .margin(egui::Margin { left: 6, right: 40, top: 4, bottom: 40 })
                .desired_width(f32::INFINITY)
                .min_size(vec2(avail.x - gutter_w, avail.y))
                .layouter(&mut layouter);
            // with the suggestion popup or find bar open, Esc closes them instead of defocusing the editor
            let filter = edit.get_event_filter();
            let edit = edit.event_filter(EventFilter { escape: filter.escape || pop.open || find_open, ..filter });
            let surrender = ui.ctx().options(|o| o.input_options.surrender_focus_on);
            if pointer_on_popup {
                ui.ctx().options_mut(|o| o.input_options.surrender_focus_on = SurrenderFocusOn::Never);
            }
            let out = edit.show(ui);
            ui.ctx().options_mut(|o| o.input_options.surrender_focus_on = surrender);
            let typed = out.response.changed();
            changed |= typed;

            // suggestions open on their own when a name is typed or a dot is entered
            let has_focus = out.response.has_focus();
            let trigger = has_focus
                && typed
                && ui
                    .input(|i| i.events.iter().rev().find_map(|e| if let Event::Text(t) = e { t.chars().last() } else { None }))
                    .is_some_and(|ch| ch.is_alphanumeric() || ch == '_' || ch == '.');
            if trigger && !pop.open {
                pop = Popup { open: true, dismissed: pop.dismissed, ..Default::default() };
            }

            let galley = &out.galley;
            let origin = out.galley_pos;
            let row_rect = |line: usize| -> Option<Rect> { galley.rows.get(line).map(|r| r.rect().translate(origin.to_vec2())) };
            let full_x = gutter.right()..=out.response.rect.right().max(ui.clip_rect().right());

            // dragging from the tree: the line shows where the name will go; insertion happens after drawing
            if let Some(pp) = ui.ctx().pointer_hover_pos().filter(|pp| out.response.rect.contains(*pp)) {
                if out.response.dnd_hover_payload::<super::navigator::TreeDrag>().is_some() {
                    let caret = galley.pos_from_cursor(galley.cursor_from_pos(pp - origin)).translate(origin.to_vec2());
                    ui.painter().vline(caret.left(), caret.y_range(), Stroke::new(2.0, p.accent));
                }
                if let Some(drop) = out.response.dnd_release_payload::<super::navigator::TreeDrag>() {
                    let at = char_to_byte(text, galley.cursor_from_pos(pp - origin).index.0);
                    dropped = Some((at, drop.0.clone()));
                }
            }

            // the cursor moved out of view after an edit (line move, duplication, selection extension): scroll to it
            if reveal && let Some(r) = out.cursor_range.or_else(|| cursor_range(ui, id)) {
                let caret = galley.pos_from_cursor(r.primary).translate(origin.to_vec2());
                if !ui.clip_rect().contains_rect(caret) {
                    ui.scroll_to_rect(caret.expand2(vec2(40.0, 20.0)), None);
                }
            }

            // bracket pair at the cursor; an unmatched bracket gets a red outline
            if has_focus
                && let Some(cb) = caret_byte(text, out.cursor_range.or_else(|| cursor_range(ui, id)))
                && let Some((a, b)) = textops::bracket_pair(text, cb, d)
            {
                let mut shapes = Vec::new();
                match b {
                    Some(b) => {
                        for at in [a, b] {
                            for r in match_rects(galley, origin, text, &all_lines, &(at..at + 1)) {
                                shapes.push(Shape::rect_filled(r, 2.0, p.find_match));
                            }
                        }
                    }
                    None => {
                        for r in match_rects(galley, origin, text, &all_lines, &(a..a + 1)) {
                            shapes.push(Shape::rect_stroke(r, 2.0, Stroke::new(1.0, p.red), StrokeKind::Inside));
                        }
                    }
                }
                ui.painter().set(bracket_idx, Shape::Vec(shapes));
            }

            // unknown names and the server error position: wavy line, text on hover
            let hover = ui.input(|i| i.pointer.hover_pos()).filter(|h| ui.clip_rect().contains(*h));
            let mut tip: Option<String> = None;
            // token at the server error position (or the next one after whitespace)
            let err = error.filter(|e| e.pos <= text.len()).map(|e| {
                let toks = sql::tokenize(text, d);
                let range = toks.iter().find(|t| t.end > e.pos && t.kind != Tok::Space).map(|t| t.start.max(e.pos)..t.end).unwrap_or(e.pos..e.pos);
                (e, range)
            });
            // the server already marked the same place: do not draw our own underline
            let under_error = |r: &Range<usize>| err.as_ref().is_some_and(|(_, er)| r.start < er.end.max(er.start + 1) && er.start < r.end);
            for dg in diags.iter().filter(|dg| dg.range.end <= text.len() && !under_error(&dg.range)) {
                for r in match_rects(galley, origin, text, &all_lines, &dg.range) {
                    squiggle(ui.painter(), r, p.orange);
                    if hover.is_some_and(|h| r.expand2(vec2(0.0, 2.0)).contains(h)) {
                        tip = Some(problem_text(&dg.problem));
                    }
                }
            }
            if let Some((e, range)) = err {
                // at the end of the text: a mark one character wide
                let mut rects = match_rects(galley, origin, text, &all_lines, &range);
                if rects.is_empty() {
                    let at = galley.pos_from_cursor(CCursor::new(text[..range.start].chars().count())).translate(origin.to_vec2());
                    rects.push(Rect::from_min_size(at.min, vec2(theme::cs(8.0), at.height())));
                }
                for r in rects {
                    squiggle(ui.painter(), r, p.red);
                    if hover.is_some_and(|h| r.expand2(vec2(0.0, 2.0)).contains(h)) {
                        tip = Some(e.message.clone());
                    }
                }
            }
            if let Some(t) = tip {
                out.response.show_tooltip_text(t);
            }

            // Ctrl+hover: the table or column name is underlined, a click opens the table
            let ctrl = ui.input(|i| i.modifiers.command && !i.modifiers.shift && !i.modifiers.alt);
            if ctrl
                && let Some(cat) = cat
                && let Some(h) = hover.filter(|h| out.response.rect.contains(*h))
            {
                let c = galley.cursor_from_pos(h - origin);
                let at = char_to_byte(text, c.index.0);
                if let Some(o) = complete::object_at(text, at, d, cat) {
                    needs.extend(o.needs.iter().cloned());
                    if let Some(obj) = o.object {
                        for r in match_rects(galley, origin, text, &all_lines, &o.range) {
                            ui.painter().hline(r.x_range(), r.bottom() - 1.0, Stroke::new(1.0, p.accent));
                        }
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        if out.response.clicked() {
                            goto = Some(obj);
                        }
                    }
                }
            }

            // object info (Ctrl+Q): while the cursor is on the same name and the text is unchanged
            if let (Some(dc), Some(cat)) = (doc.clone(), cat) {
                let caret = caret_byte(text, out.cursor_range.or_else(|| cursor_range(ui, id)));
                let found = (text_hash(text) == dc.hash).then(|| complete::object_at(text, dc.at, d, cat)).flatten();
                let nothing = found.is_none() && text_hash(text) == dc.hash;
                match found {
                    Some(o) if caret.is_some_and(|c| o.range.start <= c && c <= o.range.end) => {
                        needs.extend(o.needs.iter().cloned());
                        match &o.object {
                            Some(obj) => {
                                let word = galley.pos_from_cursor(CCursor::new(text[..o.range.start].chars().count())).translate(origin.to_vec2());
                                doc_ui(ui, &p, word, obj, cat, &mut needs, doc_popup);
                            }
                            None if o.loading || !o.needs.is_empty() => {}
                            None => {
                                notify = Some(t!("goto-nothing"));
                                doc = None;
                            }
                        }
                    }
                    _ => {
                        if nothing {
                            notify = Some(t!("goto-nothing"));
                        }
                        doc = None;
                    }
                }
            } else if doc.is_some() {
                doc = None;
            }

            // current line
            let cursor = out.cursor_range.or_else(|| cursor_range(ui, id));
            let cursor_byte = cursor.map(|c| char_to_byte(text, c.primary.index.0));
            if let Some(cb) = cursor_byte {
                let line = line_of(text, cb);
                let col = text[..cb].rsplit('\n').next().map(|s| s.chars().count()).unwrap_or(0);
                cursor_lc = (line + 1, col + 1);
                if let Some(r) = row_rect(line) {
                    let hl = Rect::from_x_y_ranges(full_x.clone(), r.y_range());
                    ui.painter().set(bg_idx, egui::epaint::RectShape::filled(hl, 0.0, p.caret_line));
                }
            }

            // matches: only on visible lines
            if !line_starts.is_empty() {
                let clip = ui.clip_rect();
                let first = galley.rows.partition_point(|r| origin.y + r.rect().bottom() < clip.top());
                let last = galley.rows.partition_point(|r| origin.y + r.rect().top() <= clip.bottom());
                let (from, to) = (line_starts.get(first).copied().unwrap_or(text.len()), line_starts.get(last).copied().unwrap_or(text.len()));
                let mut shapes = Vec::new();
                let start = found.matches.partition_point(|m| m.end < from);
                for (i, m) in found.matches.iter().enumerate().skip(start).take_while(|(_, m)| m.start <= to) {
                    for r in match_rects(galley, origin, text, &line_starts, m) {
                        shapes.push(Shape::rect_filled(r, 2.0, p.find_match));
                        if cur == Some(i) {
                            shapes.push(Shape::rect_stroke(r, 2.0, Stroke::new(1.0, p.accent), StrokeKind::Outside));
                        }
                    }
                }
                ui.painter().set(find_idx, Shape::Vec(shapes));
            }
            // the current match is outside the visible area: scroll to it (to the center)
            if let Some(m) = &scroll_to_match {
                let rects = match_rects(galley, origin, text, &line_starts, m);
                if let Some(r) = rects.into_iter().reduce(|a, b| a.union(b))
                    && !ui.clip_rect().contains_rect(r)
                {
                    ui.scroll_to_rect(r.expand2(vec2(40.0, 0.0)), Some(Align::Center));
                }
            }

            // box around the statement under the cursor
            if let Some(cb) = cursor_byte
                && !text.trim().is_empty()
            {
                let stmts = sql::split(text, d);
                if let Some(s) = sql::statement_at(text, &stmts, cb)
                    && s.start <= cb
                    && cb <= s.end + 1
                {
                    let (l0, l1) = (line_of(text, s.start), line_of(text, s.end));
                    let right = (l0..=l1).filter_map(row_rect).map(|r| r.right()).fold(origin.x, f32::max);
                    if let (Some(a), Some(b)) = (row_rect(l0), row_rect(l1)) {
                        let start_x = galley.pos_from_cursor(CCursor::new(text[..s.start].chars().count())).left() + origin.x;
                        let left = if l0 == l1 { start_x } else { origin.x };
                        let r = Rect::from_min_max(pos2(left - 3.0, a.top()), pos2(right + 4.0, b.bottom()));
                        ui.painter().rect_stroke(r, 4.0, Stroke::new(1.0, p.stmt_box), StrokeKind::Outside);
                    }
                }
            }

            // gutter: line numbers and execution marks
            let painter = ui.painter();
            painter.vline(gutter.right() - 1.0, gutter.y_range(), Stroke::new(1.0, p.border.gamma_multiply(0.6)));
            let clip = ui.clip_rect();
            let current_line = cursor_lc.0 - 1;
            for (i, row) in galley.rows.iter().enumerate() {
                let r = row.rect().translate(origin.to_vec2());
                if r.bottom() < clip.top() || r.top() > clip.bottom() {
                    continue;
                }
                let color = if i == current_line { p.weak } else { p.gutter };
                painter.text(pos2(gutter.right() - 24.0, r.center().y), Align2::RIGHT_CENTER, (i + 1).to_string(), font.clone(), color);
            }
            let mark_rect = |line: usize| row_rect(line).map(|r| Rect::from_center_size(pos2(gutter.right() - 12.0, r.center().y), vec2(14.0, 14.0)));
            if let Some(start) = running_from.filter(|s| *s <= text.len())
                && let Some(mr) = mark_rect(line_of(text, start))
            {
                egui::Spinner::new().size(12.0).color(p.accent).paint_at(ui, mr);
            } else if let Some(m) = marker.filter(|m| m.start_byte <= text.len()) {
                let line = line_of(text, m.start_byte);
                if let Some(mr) = mark_rect(line) {
                    let (icon, c) = if m.ok { (Icon::Check, p.green) } else { (Icon::Cross, p.red) };
                    icons::paint(ui.painter(), mr, icon, c);
                }
                if let Some(r) = row_rect(line) {
                    ui.painter().text(
                        pos2(r.right() + 18.0, r.center().y),
                        Align2::LEFT_CENTER,
                        fmt_duration(m.elapsed),
                        theme::ui_font(theme::text_size::CAPTION),
                        p.weak,
                    );
                }
            }

            // suggestion popup
            if pop.open && has_focus {
                let caret = caret_byte(text, out.cursor_range);
                let mut shown = visible(text, caret, d, cat, &mut pop);
                if shown.is_none() && trigger {
                    // the popup was open for the previous word (`c` → `c.`): reopen it for the new one
                    pop = Popup { open: true, dismissed: pop.dismissed, ..Default::default() };
                    shown = visible(text, caret, d, cat, &mut pop);
                }
                match shown {
                    Some(c) => {
                        needs.extend(c.needs.iter().cloned());
                        let word = galley.pos_from_cursor(CCursor::new(text[..c.start].chars().count())).translate(origin.to_vec2());
                        // the word scrolled out of view: do not draw the popup, but do not close it either
                        if ui.clip_rect().intersects(word)
                            && let Some(i) = popup_ui(ui, &p, &mut pop, &c, word, popup_id)
                        {
                            clicked = Some((c, i));
                        }
                    }
                    None => pop.open = false,
                }
            } else if has_focus && let Some(cat) = cat {
                // load schemas and tables ahead of time so the first suggestion does not wait
                needs.extend(complete::prefetch(cat));
            }
        });
    });

    if let Some((at, name)) = dropped {
        let ins = drop_text(text, at, &name);
        replace_ranges(ui.ctx(), id, text, &[(at..at, ins)]);
        changed = true;
        ui.memory_mut(|m| m.request_focus(id));
    }
    // click on a suggestion: change the text after drawing so the frame does not mix the old and new layout
    if let Some((c, i)) = clicked {
        let it = &c.items[i];
        apply(ui.ctx(), id, text, &c, it);
        changed = true;
        pop = if it.chain { Popup { open: true, explicit: true, ..Default::default() } } else { Popup::default() };
        ui.memory_mut(|m| m.request_focus(id));
        ui.ctx().request_repaint();
    }
    ui.data_mut(|m| {
        m.insert_temp(pop_id, pop);
        m.insert_temp(find_id, fs);
        m.insert_temp(doc_id, doc);
        m.insert_temp(star_id, star_wait);
    });
    EditorOutput { changed, cursor_lc, needs, notify, goto }
}

/// Debug (ROWJOIN_OPEN_FIND): open the find bar of editor `id` with a query.
#[cfg(debug_assertions)]
pub fn debug_open_find(ctx: &egui::Context, id: Id, query: &str, opts: search::FindOpts, replace: bool) {
    let mut fs = EdFind { reveal: true, ..Default::default() };
    fs.bar = FindBar { open: true, query: query.into(), opts, replace_open: replace, focus: Field::Query, ..Default::default() };
    ctx.data_mut(|d| d.insert_temp(id.with("find"), fs));
}

/// Last cursor/selection position in the editor (even if focus moved to a button).
pub fn cursor_range(ui: &Ui, id: Id) -> Option<CCursorRange> {
    TextEdit::load_state(ui.ctx(), id).and_then(|s| s.cursor.char_range())
}

pub fn char_to_byte(s: &str, ci: usize) -> usize {
    s.char_indices().nth(ci).map(|(b, _)| b).unwrap_or(s.len())
}

/// Maximum length of a result tab title: from the comment above the statement or the automatic one.
pub const TITLE_CHARS: usize = 60;

/// What to run: the selected text, the statement under the cursor, or the whole script.
/// Each statement gets a title from the comment above it (if any).
pub fn pick_statements(text: &str, d: Dialect, range: Option<CCursorRange>, whole_script: bool) -> RunRequest {
    let mut run = RunRequest::default();
    let mut push = |start: usize, sql_text: &str| {
        run.start.get_or_insert(start);
        run.offsets.push(start);
        run.statements.push(sql_text.to_string());
        run.titles.push(sql::comment_title(text, start, d, TITLE_CHARS));
    };
    let (src, base) = match range {
        _ if whole_script => (text, 0),
        Some(r) => {
            let cr = r.as_sorted_char_range();
            let (a, b) = (char_to_byte(text, cr.start.0), char_to_byte(text, cr.end.0));
            if a != b {
                (&text[a..b], a)
            } else {
                let stmts = sql::split(text, d);
                if let Some(st) = sql::statement_at(text, &stmts, a) {
                    push(st.start, st.text(text));
                }
                return run;
            }
        }
        None => {
            if let Some(st) = sql::split(text, d).first() {
                push(st.start, st.text(text));
            }
            return run;
        }
    };
    for st in sql::split(src, d) {
        push(base + st.start, st.text(src));
    }
    run
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::complete::Meta;
    use crate::db::{ColumnInfo, TableInfo, TableKind};
    use egui::text_edit::TextEditState;
    use egui::{Pos2, RawInput};

    /// An SQLite catalog with two tables; only users has columns.
    struct Cat {
        tables: Vec<TableInfo>,
        cols: Vec<ColumnInfo>,
        /// columns not loaded yet
        missing: bool,
    }

    impl Catalog for Cat {
        fn default_schema(&self) -> Option<&str> {
            Some("main")
        }
        fn schemas(&self) -> Meta<Vec<&str>> {
            Meta::Ready(vec!["main"])
        }
        fn tables(&self, _: &str) -> Meta<Vec<&TableInfo>> {
            Meta::Ready(self.tables.iter().collect())
        }
        fn columns(&self, _: &str, t: &str) -> Meta<&[ColumnInfo]> {
            match t {
                _ if self.missing => Meta::Missing,
                "users" => Meta::Ready(&self.cols),
                _ => Meta::Ready(&[]),
            }
        }
    }

    fn col(name: &str, ty: &str) -> ColumnInfo {
        ColumnInfo {
            name: name.into(),
            data_type: ty.into(),
            nullable: true,
            default: None,
            primary_key: name == "id",
            enum_values: vec![],
            generated: Default::default(),
        }
    }

    /// Editor in a windowless egui context: real keyboard and mouse events.
    struct Harness {
        ctx: egui::Context,
        t: f64,
        id: Id,
        text: String,
        cat: Cat,
        out: Option<EditorOutput>,
        _scale: std::sync::MutexGuard<'static, ()>,
    }

    impl Harness {
        /// Editor with text, focus, and the cursor at the end.
        fn new(text: &str) -> Self {
            let scale = theme::TEST_SCALE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let cat = Cat {
                tables: ["users", "user_roles"].iter().map(|n| TableInfo { name: n.to_string(), kind: TableKind::Table }).collect(),
                cols: vec![col("id", "INTEGER"), col("name", "TEXT"), col("email", "TEXT")],
                missing: false,
            };
            let mut h = Self { ctx: egui::Context::default(), t: 1.0, id: Id::unique("ed"), text: text.into(), cat, out: None, _scale: scale };
            h.frame(vec![]);
            h.ctx.memory_mut(|m| m.request_focus(h.id));
            let mut st = TextEditState::default();
            st.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(text.chars().count()))));
            st.store(&h.ctx, h.id);
            h.frame(vec![]);
            h
        }

        fn frame(&mut self, events: Vec<Event>) {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 700.0))),
                events,
                time: Some(self.t),
                ..Default::default()
            };
            self.t += 0.05;
            let (id, text, cat) = (self.id, &mut self.text, &self.cat);
            let mut out = None;
            self.ctx
                .run_ui(input, |ui| out = Some(sql_editor(ui, id, text, Dialect::Sqlite, None, None, Some(cat as &dyn Catalog), None)))
                .drop_without_applying_deltas();
            self.out = out;
        }

        fn type_text(&mut self, s: &str) {
            for ch in s.chars() {
                self.frame(vec![Event::Text(ch.to_string())]);
            }
            self.frame(vec![]); // the popup appears after the pass in which it is measured
        }

        fn key(&mut self, key: Key, modifiers: Modifiers) {
            self.frame(vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }]);
            self.frame(vec![]);
        }

        fn popup(&self) -> Option<Rect> {
            let layer = LayerId::new(Order::Foreground, self.id.with("complete").with("popup"));
            let st: Option<Popup> = self.ctx.data(|d| d.get_temp(self.id.with("complete")));
            let open = st.is_some_and(|s| s.open);
            self.ctx.memory(|m| (open && m.areas().is_visible(&layer)).then(|| m.area_rect(layer.id)).flatten())
        }

        fn focused(&self) -> bool {
            self.ctx.memory(|m| m.has_focus(self.id))
        }
    }

    #[test]
    fn dropping_a_name_from_the_tree_inserts_it_at_the_pointer() {
        for (text, want) in [("SELECT * FROM ", "SELECT * FROM books"), ("SELECT * FROM", "SELECT * FROM books")] {
            let mut h = Harness::new(text);
            // past the end of the line: the name goes at its end, with a space added if missing
            let at = Pos2::new(990.0, 6.0);
            egui::DragAndDrop::set_payload(&h.ctx, crate::ui::navigator::TreeDrag("books".into()));
            h.frame(vec![Event::PointerMoved(at)]);
            assert_eq!(h.text, text, "text is unchanged while dragging");
            h.frame(vec![Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE }]);
            assert_eq!(h.text, want);
            assert!(h.out.as_ref().is_some_and(|o| o.changed));
            assert!(egui::DragAndDrop::payload::<crate::ui::navigator::TreeDrag>(&h.ctx).is_none(), "payload taken");
        }
        assert_eq!(drop_text("a=", 2, "x"), "x");
        assert_eq!(drop_text("count(*)", 8, "x"), " x");
        assert_eq!(drop_text("ab", 1, "x"), " x ");
    }

    #[test]
    fn typing_opens_popup_and_enter_inserts() {
        let mut h = Harness::new("SELECT * FROM ");
        assert!(h.popup().is_none());
        h.type_text("us");
        assert!(h.popup().is_some(), "typed the start of a name: suggestions opened");
        h.key(Key::Enter, Modifiers::NONE);
        assert_eq!(h.text, "SELECT * FROM users");
        assert!(h.popup().is_none());
        assert!(h.focused());
    }

    #[test]
    fn arrows_select_and_tab_accepts() {
        let mut h = Harness::new("SELECT * FROM users WHERE ");
        h.type_text("e");
        assert!(h.popup().is_some());
        // arrows move the selection in the popup, not the cursor in the text
        h.key(Key::ArrowDown, Modifiers::NONE);
        h.key(Key::ArrowUp, Modifiers::NONE);
        h.key(Key::Tab, Modifiers::NONE);
        assert_eq!(h.text, "SELECT * FROM users WHERE email");
    }

    #[test]
    fn escape_closes_but_keeps_focus() {
        let mut h = Harness::new("SELECT * FROM ");
        h.type_text("us");
        assert!(h.popup().is_some());
        h.key(Key::Escape, Modifiers::NONE);
        assert!(h.popup().is_none());
        assert!(h.focused(), "Esc closes the popup, focus stays in the editor");
        // complete the same word: the popup does not come back on its own
        h.type_text("e");
        assert!(h.popup().is_none());
        assert_eq!(h.text, "SELECT * FROM use");
        // Ctrl+Space opens it again
        h.key(Key::Space, Modifiers::COMMAND);
        assert!(h.popup().is_some());
        h.key(Key::Enter, Modifiers::NONE);
        assert_eq!(h.text, "SELECT * FROM users");
    }

    #[test]
    fn enter_on_exact_match_makes_newline() {
        let mut h = Harness::new("SELECT * FROM users WHERE ");
        h.type_text("id");
        assert!(h.popup().is_some(), "other suggestions match \"id\", so the popup is open");
        h.key(Key::Enter, Modifiers::NONE);
        assert_eq!(h.text, "SELECT * FROM users WHERE id\n", "what is typed already matches the suggestion: Enter inserts a newline");
    }

    #[test]
    fn ctrl_space_and_chain_after_from() {
        let mut h = Harness::new("SELECT * ");
        h.type_text("FR");
        h.key(Key::Enter, Modifiers::NONE);
        assert_eq!(h.text, "SELECT * FROM ");
        assert!(h.popup().is_some(), "tables are suggested right after FROM");
        h.key(Key::ArrowDown, Modifiers::NONE);
        h.key(Key::Enter, Modifiers::NONE);
        assert_eq!(h.text, "SELECT * FROM user_roles");
        drop(h); // the harness holds the scale lock: a second harness would wait for it forever

        let mut h = Harness::new("SELECT * FROM users u WHERE u.");
        assert!(h.popup().is_none());
        h.key(Key::Space, Modifiers::COMMAND);
        assert!(h.popup().is_some());
        h.key(Key::Enter, Modifiers::NONE);
        assert_eq!(h.text, "SELECT * FROM users u WHERE u.id");
    }

    #[test]
    fn dot_reopens_popup_for_the_next_word() {
        let mut h = Harness::new("SELECT * FROM users u WHERE ");
        h.type_text("u");
        assert!(h.popup().is_some(), "there are suggestions for \"u\": the alias, UPPER…");
        h.type_text(".");
        assert!(h.popup().is_some(), "the dot closes the previous word's popup and opens columns");
        h.type_text("em");
        h.key(Key::Enter, Modifiers::NONE);
        assert_eq!(h.text, "SELECT * FROM users u WHERE u.email");
    }

    #[test]
    fn dot_opens_columns_and_functions_get_parens() {
        let mut h = Harness::new("SELECT * FROM users u WHERE u");
        h.type_text(".");
        assert!(h.popup().is_some(), "the dot after the alias opens columns");
        h.type_text("na");
        h.key(Key::Enter, Modifiers::NONE);
        assert_eq!(h.text, "SELECT * FROM users u WHERE u.name");
        drop(h);

        let mut h = Harness::new("SELECT ");
        h.type_text("coun");
        h.key(Key::Enter, Modifiers::NONE);
        assert_eq!(h.text, "SELECT count()");
        // cursor inside the brackets
        h.type_text("*");
        assert_eq!(h.text, "SELECT count(*)");
    }

    #[test]
    fn click_on_suggestion_accepts() {
        let mut h = Harness::new("SELECT * FROM ");
        h.type_text("u");
        let r = h.popup().expect("popup is open");
        // second row of the list: user_roles
        let row_h = theme::us(22.0).round();
        let pos = pos2(r.left() + 60.0, r.top() + 4.0 + row_h * 1.5);
        let button = |pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        h.frame(vec![Event::PointerMoved(pos)]);
        h.frame(vec![button(true)]);
        h.frame(vec![button(false)]);
        h.frame(vec![]);
        assert_eq!(h.text, "SELECT * FROM user_roles");
        assert!(h.focused(), "focus is in the editor after the click");
        assert!(h.popup().is_none());
    }

    impl Harness {
        fn find(&self) -> EdFind {
            self.ctx.data(|d| d.get_temp::<EdFind>(self.id.with("find"))).unwrap_or_default()
        }

        /// Selection in the editor, in bytes.
        fn selection(&self) -> Option<Range<usize>> {
            TextEdit::load_state(&self.ctx, self.id).and_then(|s| s.cursor.char_range()).map(|r| selection_bytes(&self.text, r))
        }

        /// Current search match (without focus egui collapses a selection in the text to the cursor).
        fn current(&self) -> Option<Range<usize>> {
            let fs = self.find();
            let found = search_text(&self.text, &fs.bar);
            search::first_at_or_after(&found.matches, fs.at).map(|i| found.matches[i].clone())
        }

        fn select(&mut self, r: Range<usize>) {
            select_range(&self.ctx, self.id, &self.text, &r);
            self.frame(vec![]);
        }
    }

    #[test]
    fn ctrl_f_finds_from_caret_and_enter_walks_matches() {
        let mut h = Harness::new("select 1;\nSELECT 2;\nselect 3;");
        h.key(Key::F, Modifiers::COMMAND);
        assert!(h.find().bar.open);
        assert!(!h.focused(), "focus is in the find field");
        h.type_text("select");
        assert_eq!(h.find().bar.query, "select", "the typed text went into the find field, not the text");
        // the cursor was at the end of the text: the search wrapped around to the first match
        assert_eq!(h.current(), Some(0..6));
        h.key(Key::Enter, Modifiers::NONE);
        assert_eq!(h.current(), Some(10..16), "Enter goes to the next match (case-insensitive)");
        h.key(Key::F3, Modifiers::NONE);
        assert_eq!(h.current(), Some(20..26));
        h.key(Key::Enter, Modifiers::NONE);
        assert_eq!(h.current(), Some(0..6), "after the last one, back to the first");
        h.key(Key::Enter, Modifiers::SHIFT);
        assert_eq!(h.current(), Some(20..26), "Shift+Enter goes back");
        assert_eq!(h.text, "select 1;\nSELECT 2;\nselect 3;");
        // Alt+C toggles case sensitivity: two matches remain
        h.key(Key::C, Modifiers::ALT);
        assert!(h.find().bar.opts.case);
        h.key(Key::Enter, Modifiers::NONE);
        assert_eq!(h.current(), Some(0..6), "SELECT 2 is skipped");
    }

    #[test]
    fn escape_returns_to_text_with_match_selected() {
        let mut h = Harness::new("SELECT id, user_id FROM t WHERE id = 1");
        // the selection becomes the query
        h.select(7..9);
        h.key(Key::F, Modifiers::COMMAND);
        assert_eq!(h.find().bar.query, "id");
        h.key(Key::W, Modifiers::ALT);
        h.key(Key::Enter, Modifiers::NONE);
        assert_eq!(h.current(), Some(32..34), "whole word: id inside user_id is skipped");
        h.key(Key::Escape, Modifiers::NONE);
        assert!(!h.find().bar.open);
        assert!(h.focused(), "Esc returns focus to the text");
        assert_eq!(h.selection(), Some(32..34), "the match is selected in the text");
        h.type_text("x");
        assert_eq!(h.text, "SELECT id, user_id FROM t WHERE x = 1", "the match is selected: typing replaces it");
        drop(h);

        // Esc in the text itself also closes the find bar, focus stays
        let mut h = Harness::new("select 1");
        h.key(Key::F, Modifiers::COMMAND);
        h.type_text("1");
        h.key(Key::Escape, Modifiers::NONE);
        h.key(Key::F3, Modifiers::NONE);
        assert!(h.find().bar.open, "F3 from the text opens find with the previous query");
        assert!(h.focused(), "and leaves focus in the text");
        h.key(Key::Escape, Modifiers::NONE);
        assert!(!h.find().bar.open);
        assert!(h.focused());
    }

    #[test]
    fn replace_one_then_all_and_undo_restores() {
        let mut h = Harness::new("a1 a2 a3");
        h.key(Key::H, Modifiers::COMMAND);
        assert!(h.find().bar.replace_open);
        assert_eq!(h.text, "a1 a2 a3", "Ctrl+H does not delete a character in the text");
        h.type_text("a");
        h.key(Key::H, Modifiers::COMMAND); // a query exists: focus moves to the replace field
        h.type_text("b");
        assert_eq!(h.find().bar.replace, "b");
        h.key(Key::Enter, Modifiers::NONE);
        assert_eq!(h.text, "b1 a2 a3", "Enter in the replace field replaces the current match");
        assert_eq!(h.current(), Some(3..4), "and moves to the next one");
        h.key(Key::Enter, Modifiers::COMMAND | Modifiers::ALT);
        assert_eq!(h.text, "b1 b2 b3");
        h.key(Key::Escape, Modifiers::NONE);
        assert!(h.focused());
        h.key(Key::Z, Modifiers::COMMAND);
        assert_eq!(h.text, "b1 a2 a3", "Ctrl+Z undoes \"Replace all\" in one step");
        h.key(Key::Z, Modifiers::COMMAND);
        assert_eq!(h.text, "a1 a2 a3");
        drop(h);

        // regex groups in the replacement
        let mut h = Harness::new("x = 10, y = 20");
        h.key(Key::H, Modifiers::COMMAND);
        h.key(Key::R, Modifiers::ALT);
        h.type_text(r"(\w) = (\d+)");
        h.key(Key::H, Modifiers::COMMAND);
        h.type_text("$2 = $1");
        h.key(Key::Enter, Modifiers::COMMAND | Modifiers::ALT);
        assert_eq!(h.text, "10 = x, 20 = y");
    }

    #[test]
    fn bad_regex_finds_nothing_and_keeps_text() {
        let mut h = Harness::new("select (1)");
        h.key(Key::F, Modifiers::COMMAND);
        h.key(Key::R, Modifiers::ALT);
        h.type_text("(");
        assert_eq!(h.current(), None, "error in the expression: nothing found");
        assert_eq!(h.text, "select (1)");
        h.key(Key::R, Modifiers::ALT);
        assert_eq!(h.current(), Some(7..8), "without regex, \"(\" is an ordinary character");
    }

    #[test]
    fn missing_columns_are_requested() {
        let mut h = Harness::new("SELECT * FROM users u WHERE u");
        h.cat.missing = true;
        h.type_text(".");
        assert!(h.popup().is_some(), "while columns load, the popup shows loading");
        let needs = h.out.as_ref().map(|o| o.needs.clone()).unwrap_or_default();
        assert_eq!(needs, [Need::Columns("main".into(), "users".into())]);
    }

    // ---- keyboard editing ----

    fn press(h: &mut Harness, key: Key, physical: Option<Key>, modifiers: Modifiers) {
        h.frame(vec![Event::Key { key, physical_key: physical, pressed: true, repeat: false, modifiers }]);
    }

    #[test]
    fn ctrl_slash_comments_lines_and_undo_restores() {
        let mut h = Harness::new("select 1\nfrom users");
        h.key(Key::Slash, Modifiers::COMMAND);
        assert_eq!(h.text, "select 1\n-- from users");
        // Russian layout: the logical key is period, the physical key is "/"
        press(&mut h, Key::Period, Some(Key::Slash), Modifiers::COMMAND);
        h.frame(vec![]);
        assert_eq!(h.text, "select 1\nfrom users");
        h.key(Key::Z, Modifiers::COMMAND);
        assert_eq!(h.text, "select 1\n-- from users", "Ctrl+Z undoes the edit in one step");
        h.key(Key::Slash, Modifiers::COMMAND | Modifiers::SHIFT);
        assert!(h.text.contains("/**/"), "Ctrl+Shift+/ without a selection inserts an empty block comment: {}", h.text);
    }

    #[test]
    fn ctrl_y_deletes_and_ctrl_d_duplicates_lines() {
        let mut h = Harness::new("a\nb\nc");
        h.select(2..2);
        h.key(Key::Y, Modifiers::COMMAND);
        assert_eq!(h.text, "a\nc", "Ctrl+Y deletes the line instead of restoring the undone edit");
        h.key(Key::D, Modifiers::COMMAND);
        assert_eq!(h.text, "a\nc\nc");
        h.key(Key::ArrowUp, Modifiers::ALT | Modifiers::SHIFT);
        assert_eq!(h.text, "a\nc\nc");
        h.select(0..0);
        h.key(Key::ArrowDown, Modifiers::ALT | Modifiers::SHIFT);
        assert_eq!(h.text, "c\na\nc");
        h.key(Key::U, Modifiers::COMMAND | Modifiers::SHIFT);
        assert_eq!(h.text, "c\nA\nc", "Ctrl+Shift+U changes the case of the word instead of deleting the line");
    }

    #[test]
    fn brackets_and_quotes_close_themselves() {
        let mut h = Harness::new("select ");
        h.type_text("(");
        assert_eq!(h.text, "select ()");
        h.type_text("1");
        assert_eq!(h.text, "select (1)");
        h.type_text(")");
        assert_eq!(h.text, "select (1)", "the closing bracket is stepped over");
        assert_eq!(h.selection(), Some(10..10));
        drop(h);

        let mut h = Harness::new("select ");
        h.type_text("'");
        assert_eq!(h.text, "select ''");
        h.key(Key::Backspace, Modifiers::NONE);
        assert_eq!(h.text, "select ", "Backspace between paired quotes removes both");
    }

    #[test]
    fn ctrl_w_extends_and_ctrl_shift_w_shrinks() {
        let mut h = Harness::new("select coalesce(u.name, 'x') from users u");
        h.select(19..19);
        h.key(Key::W, Modifiers::COMMAND);
        assert_eq!(h.selection(), Some(18..22));
        h.key(Key::W, Modifiers::COMMAND);
        assert_eq!(h.selection(), Some(16..22));
        h.key(Key::W, Modifiers::COMMAND | Modifiers::SHIFT);
        assert_eq!(h.selection(), Some(18..22));
        assert_eq!(h.text, "select coalesce(u.name, 'x') from users u", "Ctrl+W does not delete the word");
    }

    #[test]
    fn ctrl_alt_l_formats_and_alt_enter_expands_star() {
        let mut h = Harness::new("select id, name from users where id = 1");
        h.key(Key::L, Modifiers::COMMAND | Modifiers::ALT);
        assert_eq!(h.text, "select id, name\nfrom users\nwhere id = 1");
        drop(h);

        let mut h = Harness::new("select * from users");
        h.select(8..8);
        h.key(Key::Enter, Modifiers::ALT);
        assert_eq!(h.text, "select id, name, email from users");
    }

    #[test]
    fn ctrl_b_opens_table_and_unknown_names_are_found() {
        let mut h = Harness::new("select * from users");
        h.select(16..16);
        press(&mut h, Key::B, None, Modifiers::COMMAND);
        let goto = h.out.as_ref().and_then(|o| o.goto.clone());
        assert_eq!(goto, Some(Object::Table { schema: "main".into(), name: "users".into(), kind: TableKind::Table }));
        drop(h);

        let mut h = Harness::new("select u.nam from userz, users u");
        h.frame(vec![]);
        let diags: Diags = h.ctx.data(|d| d.get_temp(h.id.with("diag"))).unwrap_or_default();
        let problems: Vec<complete::Unknown> = diags.list.iter().map(|d| d.problem.clone()).collect();
        assert_eq!(problems, [complete::Unknown::Table("userz".into()), complete::Unknown::Column { column: "nam".into(), table: "users".into() }]);
    }
}
