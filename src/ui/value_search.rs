//! The "Find value in database" window: which tables and columns contain this ID or text.
//! The search runs in a separate session; the window shows progress and hits, and a click opens the rows.

use super::icons::{self, Icon};
use super::theme::{self, pal};
use super::widgets::{self, gap};
use crate::app::{Action, App, ConnStatus};
use crate::db::{self, search::Mode};
use egui::{Align, Align2, Id, Key, Layout, RichText, ScrollArea, Sense, TextEdit, pos2, vec2};
use std::time::Duration;

impl App {
    pub(super) fn value_search_ui(&mut self, ctx: &egui::Context) {
        let Some(mut vs) = self.value_search.take() else { return };
        let Some(cfg) = self.store.conn(vs.conn) else { return };
        let p = pal(ctx);
        let conn = vs.conn;
        let mut actions = Vec::new();
        let rt = self.rt.get(&conn);
        let state = rt.map(|r| &r.status);
        let connected = matches!(state, Some(ConnStatus::Connected));
        // the schema picker needs the list of schemas
        if connected && rt.is_some_and(|r| r.schemas.is_not_loaded()) {
            actions.push(Action::LoadSchemas(conn));
        }
        let schemas = self.search_schemas(conn);
        let prog = vs.job.as_ref().and_then(|j| j.progress.lock().ok().map(|p| p.clone()));
        let running = prog.as_ref().is_some_and(|p| !p.finished);
        if running {
            ctx.request_repaint_after(Duration::from_millis(100));
        }

        let title = t!("vsearch-title");
        let mut close = false;
        egui::Window::new(title.as_str())
            .id(Id::unique("value-search"))
            .title_bar(false)
            .default_size([640.0, 460.0])
            .min_width(460.0)
            .resizable(true)
            .pivot(Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .show(ctx, |ui| {
                close = widgets::window_title(ui, format!("{title} — {}", cfg.name));
                ui.add_space(gap::AFTER_TITLE);
                let mut start = false;
                // button on the right, field takes the rest; the row is as tall as the field, not the whole window
                let row = vec2(ui.available_width(), ui.spacing().interact_size.y.max(theme::us(26.0)));
                ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
                    if running {
                        if ui.button(t!("vsearch-stop")).clicked() {
                            actions.push(Action::StopValueSearch);
                        }
                    } else if widgets::primary_button(ui, connected && !vs.needle.trim().is_empty(), t!("vsearch-find")).clicked() {
                        start = true;
                    }
                    let r = ui.add_enabled(
                        !running,
                        TextEdit::singleline(&mut vs.needle).hint_text(t!("vsearch-hint")).desired_width(ui.available_width()),
                    );
                    if std::mem::take(&mut vs.focus) {
                        r.request_focus();
                    }
                    if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        start = true;
                    }
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add_enabled_ui(!running, |ui| {
                        ui.label(t!("vsearch-mode"));
                        let label = |m: Mode| if m == Mode::Exact { t!("vsearch-mode-exact") } else { t!("vsearch-mode-contains") };
                        widgets::combo("vsearch-mode").selected_text(label(vs.mode)).show_ui(ui, |ui| {
                            for m in [Mode::Exact, Mode::Contains] {
                                ui.selectable_value(&mut vs.mode, m, label(m));
                            }
                        });
                        ui.add_space(12.0);
                        ui.label(t!("vsearch-scope"));
                        let all = t!("vsearch-scope-all", n = schemas.len());
                        let shown = vs.schema.clone().unwrap_or_else(|| all.clone());
                        widgets::combo("vsearch-scope").selected_text(shown).width(theme::us(200.0)).show_ui(ui, |ui| {
                            ui.selectable_value(&mut vs.schema, None, all.as_str());
                            for s in &schemas {
                                ui.selectable_value(&mut vs.schema, Some(s.clone()), s.as_str());
                            }
                        });
                    });
                });
                if start && connected && !running && !vs.needle.trim().is_empty() {
                    actions.push(Action::StartValueSearch);
                }
                ui.add_space(gap::GROUP);

                // search progress or connection state
                ui.horizontal(|ui| {
                    match (state, &prog) {
                        (Some(ConnStatus::Connecting), _) => {
                            ui.add(egui::Spinner::new().size(12.0).color(p.accent));
                            ui.label(RichText::new(t!("nav-connecting")).color(p.weak));
                        }
                        (Some(ConnStatus::Failed(e)), _) => {
                            widgets::status_line(ui, false, e.lines().next().unwrap_or("").to_string());
                        }
                        (Some(ConnStatus::Disconnected) | None, _) => {
                            ui.label(RichText::new(t!("vsearch-not-connected")).color(p.weak));
                        }
                        (_, Some(pr)) if !pr.finished => {
                            ui.add(egui::Spinner::new().size(12.0).color(p.accent));
                            let text = if pr.total == 0 {
                                t!("vsearch-listing")
                            } else {
                                t!("vsearch-progress", done = pr.done, total = pr.total, table = pr.current.as_str())
                            };
                            ui.label(RichText::new(text).color(p.weak));
                        }
                        (_, Some(pr)) => {
                            // the final response arrives a little after the search marks itself finished
                            let took = vs.took.or_else(|| vs.started.map(|t| t.elapsed())).map(db::fmt_duration).unwrap_or_default();
                            let tables = {
                                let mut t: Vec<(&str, &str)> = pr.hits.iter().map(|h| (h.schema.as_str(), h.table.as_str())).collect();
                                t.dedup();
                                t.len()
                            };
                            let text = if pr.stopped {
                                t!("vsearch-stopped", done = pr.done, total = pr.total, tables = tables)
                            } else if pr.hits.is_empty() {
                                t!("vsearch-none", total = pr.total, took = took.as_str())
                            } else {
                                t!("vsearch-done", tables = tables, total = pr.total, took = took.as_str())
                            };
                            widgets::status_line(ui, !pr.stopped || pr.errors.is_empty(), text);
                        }
                        _ => {
                            ui.label(RichText::new(t!("vsearch-intro")).color(p.weak));
                        }
                    }
                    if let Some(pr) = prog.as_ref().filter(|pr| !pr.errors.is_empty()) {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let list: Vec<&str> = pr.errors.iter().take(30).map(String::as_str).collect();
                            ui.label(RichText::new(t!("vsearch-errors", n = pr.errors.len())).color(p.red)).on_hover_text(list.join("\n"));
                        });
                    }
                });
                ui.add_space(gap::GROUP);

                // hits: table, column, row count
                let mono = theme::mono(theme::text_size::COMPACT);
                let small = theme::ui_font(theme::text_size::CAPTION);
                let body = theme::ui_font(theme::text_size::BODY);
                ScrollArea::vertical().id_salt("vsearch-hits").auto_shrink([false, false]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let Some(pr) = &prog else { return };
                    let single_schema = pr.hits.iter().all(|h| Some(&h.schema) == pr.hits.first().map(|f| &f.schema));
                    for h in &pr.hits {
                        let (r, row) = ui.allocate_exact_size(vec2(ui.available_width(), theme::us(26.0).round()), Sense::click());
                        if row.hovered() {
                            ui.painter().rect_filled(r, 4.0, p.hover);
                        }
                        let painter = ui.painter_at(r);
                        let cy = r.center().y;
                        icons::paint(
                            &painter,
                            egui::Rect::from_center_size(pos2(r.left() + 14.0, cy), vec2(16.0, 16.0)),
                            Icon::Table,
                            Icon::Table.color(&p),
                        );
                        let name = if single_schema { h.table.clone() } else { format!("{}.{}", h.schema, h.table) };
                        let w = painter.text(pos2(r.left() + 30.0, cy), Align2::LEFT_CENTER, &name, body.clone(), p.text).width();
                        painter.text(pos2(r.left() + 30.0 + w + 10.0, cy), Align2::LEFT_CENTER, &h.column, mono.clone(), p.func);
                        painter.text(pos2(r.right() - 8.0, cy), Align2::RIGHT_CENTER, t!("vsearch-rows", n = h.rows), small.clone(), p.weak);
                        let row = row.on_hover_text(t!("vsearch-open-tip", filter = h.filter.as_str()));
                        if row.clicked() {
                            actions.push(Action::OpenTableWhere { conn, schema: h.schema.clone(), table: h.table.clone(), filter: h.filter.clone() });
                        }
                    }
                });
                if ui.input(|i| i.key_pressed(Key::Escape)) && !egui::Popup::is_any_open(ui.ctx()) {
                    close = true;
                }
            });
        self.value_search = Some(vs);
        if close {
            actions.push(Action::CloseValueSearch);
        }
        for a in actions {
            self.handle(a);
        }
    }
}
