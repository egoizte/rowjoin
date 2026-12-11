//! Jump to a column by name (Ctrl+G, a button in the toolbar above the table, or the icon in its top-left corner): in a wide result
//! a column is easier to find by part of its name than by eye. Separators in the name do not matter:
//! "created at" and "createdat" both find `created_at`.

use super::icons::{self, Icon};
use super::theme::{self, Palette};
use egui::text::{CCursorRange, LayoutJob, TextFormat};
use egui::{Align2, EventFilter, Frame, Id, Key, Modifiers, Order, Pos2, Rect, RichText, ScrollArea, Sense, TextEdit, Ui, pos2, vec2};
use std::ops::Range;

/// How many list rows are visible without scrolling
const VISIBLE: usize = 12;

/// Column jump window.
#[derive(Default)]
pub struct ColJump {
    pub open: bool,
    /// The query persists until the next open (there it is selected, so typing replaces it)
    query: String,
    /// Selected item: index among the found ones
    cursor: usize,
    /// Just opened: focus in the field, query selected
    fresh: bool,
    /// Selection moved with the keyboard: scroll the list to it
    scroll: bool,
    /// List scroll offset from the previous frame
    offset: f32,
    /// Where focus was before the window (for example, the SQL editor): Esc returns it there
    back: Option<Id>,
}

impl ColJump {
    /// Open the window; `back` is the focused widget to return to on Esc.
    pub fn open(&mut self, back: Option<Id>) {
        self.open = true;
        self.cursor = 0;
        self.fresh = true;
        self.scroll = true;
        self.back = back;
    }

    /// Close without jumping; keys go back to the table.
    pub fn close(&mut self, ctx: &egui::Context, id: Id) {
        self.open = false;
        self.back = None;
        ctx.memory_mut(|m| m.surrender_focus(field_id(id)));
    }

    /// Debug: open with a query.
    #[cfg(debug_assertions)]
    pub fn open_with(&mut self, query: &str) {
        self.open(None);
        self.query = query.into();
    }
}

fn field_id(id: Id) -> Id {
    id.with("query")
}

fn is_sep(c: char) -> bool {
    matches!(c, '_' | ' ' | '-' | '.')
}

/// Name without separators, lowercased; each character carries its bytes in the original name.
fn fold(s: &str) -> Vec<(char, Range<usize>)> {
    s.char_indices().filter(|(_, c)| !is_sep(*c)).flat_map(|(i, c)| c.to_lowercase().map(move |l| (l, i..i + c.len_utf8()))).collect()
}

/// A word starts at byte `at`: preceded by a separator, or it is an uppercase letter after a lowercase one (`createdAt`).
fn word_start(name: &str, at: usize) -> bool {
    let cur = name[at..].chars().next();
    match name[..at].chars().next_back() {
        None => true,
        Some(b) => is_sep(b) || (b.is_lowercase() && cur.is_some_and(char::is_uppercase)),
    }
}

/// Columns matching the query: (column index, matched name bytes). First a full name match, then the name prefix,
/// a word start inside the name, then the rest; ties keep table order. An empty query matches all columns.
pub fn rank(columns: &[String], query: &str) -> Vec<(usize, Range<usize>)> {
    let q: Vec<char> = fold(query).into_iter().map(|(c, _)| c).collect();
    if q.is_empty() {
        return (0..columns.len()).map(|i| (i, 0..0)).collect();
    }
    let mut found: Vec<(u8, usize, Range<usize>)> = Vec::new();
    for (i, name) in columns.iter().enumerate() {
        let f = fold(name);
        let mut best: Option<(u8, Range<usize>)> = None;
        for k in 0..(f.len() + 1).saturating_sub(q.len()) {
            if !f[k..k + q.len()].iter().zip(&q).all(|((a, _), b)| a == b) {
                continue;
            }
            let tier = match k {
                0 if f.len() == q.len() => 0,
                0 => 1,
                _ if word_start(name, f[k].1.start) => 2,
                _ => 3,
            };
            if best.as_ref().is_none_or(|(t, _)| tier < *t) {
                best = Some((tier, f[k].1.start..f[k + q.len() - 1].1.end));
            }
            if tier < 3 {
                break; // nothing better can be found further along the name
            }
        }
        if let Some((tier, r)) = best {
            found.push((tier, i, r));
        }
    }
    found.sort_by_key(|(tier, i, _)| (*tier, *i));
    found.into_iter().map(|(_, i, r)| (i, r)).collect()
}

pub struct Out {
    /// Jump to this column (the window closes)
    pub jump: Option<usize>,
    /// Close without jumping (Esc, Ctrl+G)
    pub close: bool,
    pub rect: Rect,
}

/// Window with a query field and a list of matching columns; `at` is the window point set by `pivot`
/// (top-left corner under the table corner, top-right under the toolbar button).
/// `info` describes a column: whether it is a key and its type, if known.
pub fn popup(
    ui: &Ui,
    p: &Palette,
    id: Id,
    st: &mut ColJump,
    columns: &[String],
    (at, pivot): (Pos2, Align2),
    info: &dyn Fn(usize) -> (bool, Option<String>),
) -> Out {
    let ctx = ui.ctx();
    let field_id = field_id(id);
    let font = theme::mono(theme::text_size::BODY);
    let small = theme::ui_font(theme::text_size::CAPTION);
    let row_h = theme::us(22.0).round();
    let mut out = Out { jump: None, close: false, rect: Rect::NOTHING };

    let mut found = rank(columns, &st.query);
    // handle keys before the field: it does not need arrows, Enter or Esc, and focus must stay in it.
    // Focus may have been in the field last frame too: egui drops freshly gained focus on Esc before the code sees it
    if ctx.memory(|m| m.has_focus(field_id) || m.had_focus_last_frame(field_id)) {
        let (up, down, pgup, pgdn, enter, esc, again) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::ArrowUp),
                i.consume_key(Modifiers::NONE, Key::ArrowDown),
                i.consume_key(Modifiers::NONE, Key::PageUp),
                i.consume_key(Modifiers::NONE, Key::PageDown),
                i.consume_key(Modifiers::NONE, Key::Enter),
                i.consume_key(Modifiers::NONE, Key::Escape),
                i.consume_key(Modifiers::COMMAND, Key::G),
            )
        });
        let n = found.len();
        if n > 0 && (up || down || pgup || pgdn) {
            st.cursor = if up {
                (st.cursor + n - 1) % n
            } else if down {
                (st.cursor + 1) % n
            } else if pgup {
                st.cursor.saturating_sub(VISIBLE - 1)
            } else {
                (st.cursor + VISIBLE - 1).min(n - 1)
            };
            st.scroll = true;
        }
        if enter {
            match found.get(st.cursor) {
                Some((c, _)) => out.jump = Some(*c),
                None => out.close = true,
            }
        }
        out.close |= esc || again;
    }

    let painter = ui.painter();
    let measure = |s: &str, f: &egui::FontId| painter.layout_no_wrap(s.to_string(), f.clone(), p.text).size().x;
    let num_w = measure(&columns.len().to_string(), &small) + 12.0;
    let name_w = columns.iter().take(300).map(|c| measure(c, &font)).fold(0.0, f32::max);
    let detail_w = (0..columns.len().min(300)).filter_map(|c| info(c).1).map(|d| measure(&d, &small)).fold(0.0, f32::max);
    let w = (num_w + 22.0 + name_w + 24.0 + detail_w + 8.0).clamp(theme::us(260.0), theme::us(520.0));

    let area = egui::Area::new(id).order(Order::Foreground).pivot(pivot).fixed_pos(at).constrain(true).show(ctx, |ui| {
        Frame::popup(ui.style()).inner_margin(6).show(ui, |ui| {
            ui.set_width(w);
            // in the first frame the window only measures itself and the field does not accept focus yet; in the click frame
            // (corner icon, toolbar button) egui would immediately give focus to a field not under the mouse, so wait for the next
            let clicking = ctx.input(|i| i.pointer.any_pressed() || i.pointer.any_released());
            if st.fresh && (ui.is_sizing_pass() || clicking) {
                ctx.request_repaint();
            } else if st.fresh {
                let mut ts = TextEdit::load_state(ctx, field_id).unwrap_or_default();
                ts.cursor.set_char_range(Some(CCursorRange::select_all_str(&st.query)));
                ts.store(ctx, field_id);
                ctx.memory_mut(|m| m.request_focus(field_id));
                st.fresh = false;
            }
            // Esc and Tab stay with the field (otherwise egui drops its focus), they are handled above
            let edit = TextEdit::singleline(&mut st.query)
                .id(field_id)
                .hint_text(t!("grid-goto-column-hint"))
                .desired_width(f32::INFINITY)
                .font(font.clone())
                .lock_focus(true);
            let filter = edit.get_event_filter();
            if ui.add(edit.event_filter(EventFilter { escape: true, ..filter })).changed() {
                found = rank(columns, &st.query);
                st.cursor = 0;
                st.scroll = true;
            }
            ui.add_space(4.0);
            let n = found.len();
            st.cursor = st.cursor.min(n.saturating_sub(1));
            if n == 0 {
                ui.add_sized(vec2(w, row_h), egui::Label::new(RichText::new(t!("find-none")).color(p.weak)));
                return;
            }
            let list_h = row_h * n.min(VISIBLE) as f32;
            if st.scroll {
                // bring the selected item into the visible part of the list
                let top = st.cursor as f32 * row_h;
                st.offset = st.offset.min(top).max(top + row_h - list_h);
            }
            let mut sa = ScrollArea::vertical().id_salt("list").max_height(list_h).min_scrolled_height(list_h).auto_shrink([false, true]);
            if st.scroll {
                sa = sa.vertical_scroll_offset(st.offset);
                st.scroll = false;
            }
            let moved = ui.input(|i| i.pointer.is_moving());
            // show_rows adds item spacing to the row height: without it the list is exactly list_h
            ui.spacing_mut().item_spacing.y = 0.0;
            let shown = sa.show_rows(ui, row_h, n, |ui, range| {
                for k in range {
                    let (ci, m) = &found[k];
                    let (r, resp) = ui.allocate_exact_size(vec2(w, row_h), Sense::click());
                    if resp.hovered() && moved {
                        st.cursor = k;
                    }
                    let painter = ui.painter();
                    if k == st.cursor {
                        painter.rect_filled(r, 4.0, p.selection);
                    }
                    painter.text(pos2(r.left() + num_w - 4.0, r.center().y), Align2::RIGHT_CENTER, (ci + 1).to_string(), small.clone(), p.gutter);
                    let (key, detail) = info(*ci);
                    let mut x = r.left() + num_w + 6.0;
                    if key {
                        icons::paint(painter, Rect::from_min_size(pos2(x, r.center().y - 7.0), vec2(14.0, 14.0)), Icon::Key, p.orange);
                    }
                    x += 18.0;
                    let mut right = r.right() - 6.0;
                    if let Some(d) = detail {
                        let dr = painter.text(pos2(right, r.center().y), Align2::RIGHT_CENTER, d, small.clone(), p.weak);
                        right = dr.left() - 12.0;
                    }
                    // the matched part of the name is drawn in the accent color
                    let name = &columns[*ci];
                    let mut job = LayoutJob::default();
                    job.append(&name[..m.start], 0.0, TextFormat::simple(font.clone(), p.text));
                    job.append(&name[m.clone()], 0.0, TextFormat::simple(font.clone(), p.accent));
                    job.append(&name[m.end..], 0.0, TextFormat::simple(font.clone(), p.text));
                    job.wrap.max_width = (right - x).max(20.0);
                    job.wrap.max_rows = 1;
                    job.wrap.break_anywhere = true;
                    let galley = ui.ctx().fonts_mut(|f| f.layout_job(job));
                    painter.galley(pos2(x, r.center().y - galley.size().y / 2.0), galley, p.text);
                    if resp.clicked() {
                        out.jump = Some(*ci);
                    }
                    resp.on_hover_text(name);
                }
            });
            st.offset = shown.state.clamped_offset().y;
        });
    });
    out.rect = area.response.rect;
    if out.jump.is_some() || out.close {
        let back = st.back.take();
        st.close(ctx, id);
        // Esc returns to where the window was opened from (the SQL editor); after a jump keys go to the table
        if out.close
            && let Some(back) = back
        {
            ctx.memory_mut(|m| m.request_focus(back));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(cols: &[&str], q: &str) -> Vec<String> {
        let cols: Vec<String> = cols.iter().map(|s| s.to_string()).collect();
        rank(&cols, q).into_iter().map(|(i, r)| format!("{}[{}]", cols[i], &cols[i][r])).collect()
    }

    #[test]
    fn exact_then_prefix_then_word_then_inside() {
        let cols = ["user_id", "id", "paid", "identity", "valid_id", "createdAt"];
        assert_eq!(names(&cols, "id"), ["id[id]", "identity[id]", "user_id[id]", "valid_id[id]", "paid[id]"]);
        assert_eq!(names(&cols, "ID"), names(&cols, "id"), "case does not matter");
        assert_eq!(names(&cols, "at"), ["createdAt[At]"], "camelCase also counts as a word start");
    }

    #[test]
    fn separators_do_not_matter() {
        let cols = ["created_at", "updated_at", "creator"];
        assert_eq!(names(&cols, "created at"), ["created_at[created_at]"]);
        assert_eq!(names(&cols, "createdat"), ["created_at[created_at]"]);
        assert_eq!(names(&["created_at", "creator"], "d_a"), ["created_at[d_a]"], "a query with a separator matches through it too");
        assert_eq!(names(&cols, "  "), ["created_at[]", "updated_at[]", "creator[]"], "empty query: all columns in order");
    }

    #[test]
    fn word_start_beats_an_earlier_inside_match() {
        // in "renamed" "name" is inside the word, while in "x_name" a word starts with it
        let cols = ["renamed", "x_name"];
        assert_eq!(names(&cols, "name"), ["x_name[name]", "renamed[name]"]);
        // one name keeps its best position: a word start rather than the first occurrence
        assert_eq!(names(&["aname_name"], "name"), ["aname_name[name]"]);
        let cols = vec!["aname_name".to_string()];
        assert_eq!(rank(&cols, "name"), [(0, 6..10)]);
    }

    #[test]
    fn cyrillic_and_case_folding() {
        assert_eq!(names(&["Дата_Создания", "сумма"], "дата с"), ["Дата_Создания[Дата_С]"]);
    }
}
