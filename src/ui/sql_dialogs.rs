//! Console windows: query parameter values, confirmation of DELETE / UPDATE without WHERE,
//! query history (Ctrl+Alt+E) and jumping to a table by name (Ctrl+N).

use super::db_badge::{self, DbBadge};
use super::editor;
use super::icons::{self, Icon};
use super::theme::{self, pal};
use super::widgets::{self, gap};
use crate::app::{Action, App, ConnStatus, GotoTable, HistoryWindow, Loadable, TabKind, TableView};
use crate::complete::Need;
use crate::db::{ConnId, TableKind};
use crate::sql;
use egui::{Align, Align2, Id, Key, Layout, Modal, Modifiers, RichText, ScrollArea, Sense, TextEdit, pos2, vec2};

/// Table entry for the jump window.
struct Found {
    conn: ConnId,
    conn_name: String,
    badge: DbBadge,
    schema: String,
    name: String,
    kind: TableKind,
}

impl App {
    pub(super) fn open_goto_table(&mut self, ctx: &egui::Context) {
        self.goto_table = Some(GotoTable { focus: true, ..Default::default() });
        ctx.memory_mut(|m| m.stop_text_input());
    }

    pub(super) fn open_history(&mut self, ctx: &egui::Context) {
        if self.history_window.is_none() {
            self.history_window = Some(HistoryWindow { focus: true, ..Default::default() });
        }
        ctx.memory_mut(|m| m.stop_text_input());
    }

    /// Console windows, every frame (they draw themselves only when open).
    pub(super) fn sql_dialogs(&mut self, ctx: &egui::Context) {
        self.params_window(ctx);
        self.unsafe_window(ctx);
        self.history_ui(ctx);
        self.goto_table_ui(ctx);
    }

    fn params_window(&mut self, ctx: &egui::Context) {
        let Some(pp) = &mut self.params_prompt else { return };
        let (mut submit, mut cancel) = (false, false);
        let mono = theme::mono(theme::text_size::BODY);
        let weak = pal(ctx).weak;
        let resp = Modal::new(Id::unique("query-params")).show(ctx, |ui| {
            ui.set_width(480.0);
            widgets::dialog_title(ui, t!("params-title"));
            ui.add(egui::Label::new(RichText::new(t!("params-hint")).color(weak)).wrap());
            ui.add_space(gap::AFTER_TITLE);
            // the value field stretches to the right edge of the window
            let name_w = pp.names.iter().map(|n| ui.fonts_mut(|f| f.layout_no_wrap(n.clone(), mono.clone(), weak).size().x)).fold(0.0, f32::max);
            let field_w = (ui.available_width() - name_w - 12.0).max(160.0);
            egui::Grid::new("params").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                for (i, name) in pp.names.iter().enumerate() {
                    ui.label(RichText::new(name).font(mono.clone()));
                    let r = ui.add(TextEdit::singleline(&mut pp.values[i]).font(mono.clone()).desired_width(field_w));
                    if i == 0 && pp.focus {
                        r.request_focus();
                        pp.focus = false;
                    }
                    ui.end_row();
                }
            });
            let enter = ui.input(|i| i.key_pressed(Key::Enter));
            ui.add_space(gap::BEFORE_BUTTONS);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if widgets::primary_button(ui, true, t!("params-run")).clicked() || enter {
                    submit = true;
                }
                if ui.button(t!("button-cancel")).clicked() {
                    cancel = true;
                }
            });
        });
        if submit {
            self.submit_params();
        } else if cancel || resp.should_close() {
            self.params_prompt = None;
        }
    }

    /// Substitute the parameter values and run.
    pub(crate) fn submit_params(&mut self) {
        let Some(pp) = self.params_prompt.take() else { return };
        for (n, v) in pp.names.iter().zip(&pp.values) {
            self.param_values.insert(n.clone(), v.clone());
        }
        let conn = self.tabs.iter().find(|t| t.id == pp.tab).and_then(|t| t.conn);
        let d = self.dialect(conn);
        let value = |name: &str| pp.names.iter().position(|n| n == name).map(|i| pp.values[i].clone()).unwrap_or_default();
        let mut run = pp.run;
        let (mut stmts, mut subs) = (Vec::new(), Vec::new());
        for q in &run.statements {
            let (text, sb) = sql::substitute(q, &sql::params(q, d), value);
            stmts.push(text);
            subs.push(sb);
        }
        run.originals = std::mem::replace(&mut run.statements, stmts);
        run.subs = subs;
        run.params_done = true;
        self.handle(Action::RunSql(pp.tab, run));
    }

    fn unsafe_window(&mut self, ctx: &egui::Context) {
        let Some(uc) = &self.unsafe_confirm else { return };
        let lines: Vec<String> = uc
            .writes
            .iter()
            .map(
                |(kind, table)| {
                    if kind == "DELETE" { t!("unsafe-delete", table = table.clone()) } else { t!("unsafe-update", table = table.clone()) }
                },
            )
            .collect();
        let p = pal(ctx);
        let (mut run, mut cancel) = (false, false);
        let resp = Modal::new(Id::unique("unsafe-write")).show(ctx, |ui| {
            ui.set_width(420.0);
            widgets::dialog_title(ui, t!("unsafe-title"));
            ui.add_space(gap::AFTER_TITLE);
            for l in &lines {
                ui.label(l);
            }
            ui.add_space(gap::GROUP);
            ui.label(RichText::new(t!("unsafe-hint")).color(p.weak));
            ui.add_space(gap::BEFORE_BUTTONS);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if widgets::danger_button(ui, true, t!("unsafe-run")).clicked() {
                    run = true;
                }
                if ui.button(t!("button-cancel")).clicked() {
                    cancel = true;
                }
            });
        });
        if run && let Some(uc) = self.unsafe_confirm.take() {
            let mut r = uc.run;
            r.confirmed = true;
            self.handle(Action::RunSql(uc.tab, r));
        } else if cancel || resp.should_close() {
            self.unsafe_confirm = None;
        }
    }

    fn history_ui(&mut self, ctx: &egui::Context) {
        let Some(mut hw) = self.history_window.take() else { return };
        let p = pal(ctx);
        let active = self.tabs.get(self.active_tab);
        let active_conn = active.and_then(|t| t.conn);
        let console = active.filter(|t| matches!(t.kind, TabKind::Sql(_))).map(|t| t.id);
        let only_conn = active_conn.filter(|_| !hw.all_conns);
        let q = hw.filter.to_lowercase();
        let shown: Vec<usize> = (0..self.history.entries.len())
            .rev()
            .filter(|&i| {
                let e = &self.history.entries[i];
                only_conn.is_none_or(|c| e.conn == c) && (q.is_empty() || e.sql.to_lowercase().contains(&q))
            })
            .take(500)
            .collect();
        if hw.selected.is_none_or(|s| !shown.contains(&s)) {
            hw.selected = shown.first().copied();
        }
        let mono = theme::mono(theme::text_size::COMPACT);
        let small = theme::ui_font(theme::text_size::CAPTION);
        let title = t!("history-title");
        let (mut close, mut insert, mut copy, mut clear) = (false, false, false, false);
        egui::Window::new(title.as_str())
            .id(Id::unique("history"))
            .title_bar(false)
            .default_size([760.0, 520.0])
            .resizable(true)
            .pivot(Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .show(ctx, |ui| {
                close = widgets::window_title(ui, title.as_str());
                ui.add_space(gap::AFTER_TITLE);
                // arrows and Enter go to the list, even when focus is in the search field
                let (down, up, enter) = ui.input_mut(|i| {
                    (i.consume_key(Modifiers::NONE, Key::ArrowDown), i.consume_key(Modifiers::NONE, Key::ArrowUp), i.key_pressed(Key::Enter))
                });
                ui.horizontal(|ui| {
                    let r = ui.add(TextEdit::singleline(&mut hw.filter).hint_text(t!("history-search")).desired_width(320.0));
                    if hw.focus {
                        r.request_focus();
                        hw.focus = false;
                    }
                    if active_conn.is_some() {
                        widgets::checkbox(ui, &mut hw.all_conns, t!("history-all-conns"));
                    }
                });
                let pos = hw.selected.and_then(|s| shown.iter().position(|&x| x == s));
                let mut moved = false;
                if !shown.is_empty() && (down || up) {
                    let i = match pos {
                        Some(i) if down => (i + 1).min(shown.len() - 1),
                        Some(i) => i.saturating_sub(1),
                        None => 0,
                    };
                    hw.selected = Some(shown[i]);
                    moved = true;
                }
                if enter && hw.selected.is_some() {
                    insert = true;
                }
                ui.add_space(gap::GROUP);
                let list_h = (ui.available_height() * 0.5).max(120.0);
                ScrollArea::vertical().id_salt("history-list").max_height(list_h).min_scrolled_height(list_h).auto_shrink([false, false]).show(
                    ui,
                    |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        if shown.is_empty() {
                            let msg = if self.history.entries.is_empty() { t!("history-empty") } else { t!("history-none-found") };
                            ui.label(RichText::new(msg).color(p.weak));
                        }
                        for &i in &shown {
                            let e = &self.history.entries[i];
                            let (r, row) = ui.allocate_exact_size(vec2(ui.available_width(), theme::us(24.0).round()), Sense::click());
                            if hw.selected == Some(i) {
                                ui.painter().rect_filled(r, 4.0, p.selection);
                                if moved {
                                    ui.scroll_to_rect(r, None);
                                }
                            }
                            let when = crate::history::when(e.t);
                            let painter = ui.painter_at(r);
                            let x = r.left() + 6.0;
                            painter.text(pos2(x, r.center().y), Align2::LEFT_CENTER, &when, small.clone(), p.weak);
                            let mut x2 = x + theme::us(112.0);
                            if only_conn.is_none() {
                                let w = painter.text(pos2(x2, r.center().y), Align2::LEFT_CENTER, &e.conn_name, small.clone(), p.weak).width();
                                x2 += w.max(theme::us(90.0)) + 10.0;
                            }
                            let first: String = e.sql.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(300).collect();
                            painter.text(pos2(x2, r.center().y), Align2::LEFT_CENTER, first, mono.clone(), p.text);
                            if row.clicked() {
                                hw.selected = Some(i);
                            }
                            if row.double_clicked() {
                                hw.selected = Some(i);
                                insert = true;
                            }
                        }
                    },
                );
                ui.add_space(gap::GROUP);
                ui.horizontal(|ui| {
                    let some = hw.selected.is_some();
                    if widgets::primary_button(ui, some, t!("history-insert")).clicked() {
                        insert = true;
                    }
                    if ui.add_enabled(some, egui::Button::new(t!("action-copy"))).clicked() {
                        copy = true;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let label = if hw.confirm_clear { t!("history-clear-confirm") } else { t!("history-clear") };
                        if widgets::danger_button(ui, !self.history.entries.is_empty(), label).clicked() {
                            if hw.confirm_clear {
                                clear = true;
                            }
                            hw.confirm_clear = !hw.confirm_clear;
                        }
                    });
                });
                ui.add_space(gap::GROUP);
                if let Some(e) = hw.selected.and_then(|i| self.history.entries.get(i)) {
                    let d = self.dialect(self.store.conn(e.conn).map(|c| c.id));
                    editor::code_view(ui, "history-preview", &e.sql, d);
                }
                if ui.input(|i| i.key_pressed(Key::Escape)) {
                    close = true;
                }
            });
        let picked = hw.selected.and_then(|i| self.history.entries.get(i)).cloned();
        if clear {
            self.history.clear();
            hw.selected = None;
            hw.confirm_clear = false;
        }
        if copy && let Some(e) = &picked {
            ctx.copy_text(e.sql.clone());
            self.handle(Action::Notify(t!("history-copied"), false));
        }
        if insert && let Some(e) = picked {
            close = true;
            match console {
                Some(tab) => self.handle(Action::InsertSql(tab, e.sql)),
                None => {
                    let conn = self.store.conn(e.conn).map(|c| c.id);
                    self.handle(Action::NewSqlTab(conn, e.sql));
                }
            }
        }
        if !close {
            self.history_window = Some(hw);
        }
    }

    fn goto_table_ui(&mut self, ctx: &egui::Context) {
        let Some(mut g) = self.goto_table.take() else { return };
        let p = pal(ctx);
        // tables from all connected databases; load whatever is missing
        let active_conn = self.tabs.get(self.active_tab).and_then(|t| t.conn);
        let mut found: Vec<Found> = Vec::new();
        let mut needs: Vec<(ConnId, Vec<Need>)> = Vec::new();
        let (mut connected, mut loading) = (false, false);
        for c in &self.store.connections {
            let Some(rt) = self.rt.get(&c.id).filter(|r| r.status == ConnStatus::Connected) else { continue };
            connected = true;
            let mut n = Vec::new();
            match &rt.schemas {
                Loadable::Loaded(list) => {
                    for sch in list {
                        match &sch.tables {
                            Loadable::Loaded(ts) => found.extend(ts.iter().map(|t| Found {
                                conn: c.id,
                                conn_name: c.name.clone(),
                                badge: DbBadge::of(c),
                                schema: sch.name.clone(),
                                name: t.info.name.clone(),
                                kind: t.info.kind,
                            })),
                            Loadable::NotLoaded => {
                                n.push(Need::Tables(sch.name.clone()));
                                loading = true;
                            }
                            Loadable::Loading => loading = true,
                            Loadable::Failed(_) => {}
                        }
                    }
                }
                Loadable::NotLoaded => {
                    n.push(Need::Schemas);
                    loading = true;
                }
                Loadable::Loading => loading = true,
                Loadable::Failed(_) => {}
            }
            if !n.is_empty() {
                needs.push((c.id, n));
            }
        }
        for (c, n) in needs {
            self.handle(Action::LoadMeta(c, n));
        }
        let q = g.query.trim().to_lowercase();
        let words: Vec<&str> = q.split_whitespace().collect();
        let mut shown: Vec<(u8, &Found)> = found
            .iter()
            .filter_map(|f| {
                let name = f.name.to_lowercase();
                let full = format!("{}.{name}", f.schema.to_lowercase());
                if !words.iter().all(|w| full.contains(w)) {
                    return None;
                }
                let rank = match words.last() {
                    None => 2,
                    Some(w) if name == *w => 0,
                    Some(w) if name.starts_with(w) => 1,
                    Some(w) if name.contains(w) => 2,
                    _ => 3,
                };
                Some((rank, f))
            })
            .collect();
        shown.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| (Some(b.1.conn) == active_conn).cmp(&(Some(a.1.conn) == active_conn)))
                .then_with(|| a.1.name.len().cmp(&b.1.name.len()))
                .then_with(|| a.1.name.cmp(&b.1.name))
        });
        shown.truncate(300);
        let several = self.store.connections.iter().filter(|c| self.rt.get(&c.id).is_some_and(|r| r.status == ConnStatus::Connected)).count() > 1;
        let mono = theme::mono(theme::text_size::BODY);
        let small = theme::ui_font(theme::text_size::CAPTION);
        let mut open: Option<(usize, bool)> = None;
        let resp = Modal::new(Id::unique("goto-table")).show(ctx, |ui| {
            ui.set_width(560.0);
            widgets::dialog_title(ui, t!("goto-title"));
            widgets::dialog_subtitle(ui, t!("goto-hint"));
            ui.add_space(gap::AFTER_TITLE);
            let (down, up, enter, shift) = ui.input_mut(|i| {
                (
                    i.consume_key(Modifiers::NONE, Key::ArrowDown),
                    i.consume_key(Modifiers::NONE, Key::ArrowUp),
                    i.key_pressed(Key::Enter),
                    i.modifiers.shift,
                )
            });
            let r = ui.add(TextEdit::singleline(&mut g.query).hint_text(t!("goto-search")).font(mono.clone()).desired_width(f32::INFINITY));
            if g.focus || !r.has_focus() {
                r.request_focus();
                g.focus = false;
            }
            if r.changed() {
                g.selected = 0;
            }
            let n = shown.len();
            let mut moved = false;
            if n > 0 && (down || up) {
                g.selected = if down { (g.selected + 1).min(n - 1) } else { g.selected.saturating_sub(1) };
                moved = true;
            }
            g.selected = g.selected.min(n.saturating_sub(1));
            ui.add_space(gap::GROUP);
            let row_h = theme::us(26.0).round();
            // the list height is set explicitly: otherwise scrolling uses the previous frame's size and clips rows
            let list_h = row_h * shown.len().min(12) as f32;
            ScrollArea::vertical().max_height(list_h).min_scrolled_height(list_h).auto_shrink([false, true]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (i, (_, f)) in shown.iter().enumerate() {
                    let (r, row) = ui.allocate_exact_size(vec2(ui.available_width(), row_h), Sense::click());
                    let painter = ui.painter_at(r);
                    if i == g.selected {
                        painter.rect_filled(r, 4.0, p.selection);
                        if moved {
                            ui.scroll_to_rect(r, None);
                        }
                    }
                    let icon = if f.kind == TableKind::Table { Icon::Table } else { Icon::View };
                    icons::paint(&painter, egui::Rect::from_center_size(pos2(r.left() + 14.0, r.center().y), vec2(14.0, 14.0)), icon, p.icon);
                    painter.text(pos2(r.left() + 30.0, r.center().y), Align2::LEFT_CENTER, &f.name, mono.clone(), p.text);
                    let place = if several { format!("{} · {}", f.schema, f.conn_name) } else { f.schema.clone() };
                    painter.text(pos2(r.right() - 30.0, r.center().y), Align2::RIGHT_CENTER, place, small.clone(), p.weak);
                    db_badge::paint(&painter, egui::Rect::from_center_size(pos2(r.right() - 14.0, r.center().y), vec2(16.0, 16.0)), f.badge);
                    if row.clicked() {
                        open = Some((i, false));
                    }
                }
            });
            if shown.is_empty() {
                let msg = if !connected {
                    t!("goto-no-connections")
                } else if loading {
                    t!("completion-loading")
                } else {
                    t!("goto-none-found")
                };
                ui.label(RichText::new(msg).color(p.weak));
            }
            if enter && n > 0 {
                open = Some((g.selected, shift));
            }
        });
        if loading {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
        if let Some((i, structure)) = open
            && let Some((_, f)) = shown.get(i)
        {
            let view = if structure { TableView::Columns } else { TableView::Data };
            let action = Action::OpenTable { conn: f.conn, schema: f.schema.clone(), table: f.name.clone(), kind: f.kind, view };
            self.handle(action);
            return;
        }
        if !resp.should_close() {
            self.goto_table = Some(g);
        }
    }
}
