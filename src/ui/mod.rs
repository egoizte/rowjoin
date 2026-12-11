//! Main window: top bar, DB explorer, tabs, status bar and modal windows.

pub mod col_jump;
pub mod conn_dialog;
pub mod db_badge;
pub mod editor;
pub mod export_dialog;
pub mod find;
#[cfg(debug_assertions)]
mod gallery;
pub mod grid;
pub mod icons;
pub mod import_dialog;
pub mod navigator;
mod plan_view;
mod sql_dialogs;
pub mod tabs;
pub mod theme;
pub mod theme_file;
pub mod toast;
mod value_search;
pub mod widgets;

use crate::app::{Action, App, CloseRequest, PromptKind, TabKind};
use crate::config::Appearance;
use crate::sql::Dialect;
use egui::{Align, Id, Key, Layout, Margin, Modal, Modifiers, Rect, RichText, Sense, Stroke, Ui, vec2};
use icons::Icon;
use theme::pal;
use widgets::gap;

impl eframe::App for App {
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_on_exit();
    }

    /// eframe has already saved the window as it sees it now (garbage for a minimized one);
    /// we replace it with the record from per-frame observation, see `window_state`.
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        if let Some(s) = self.window.settings() {
            eframe::set_value(storage, crate::window_state::STORAGE_KEY, &s);
        }
    }

    /// We don't persist egui widget state between runs: everything needed lives in rowjoin.json.
    fn persist_egui_memory(&self) -> bool {
        false
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.poll_events();
        #[cfg(debug_assertions)]
        self.debug_open_export();
        #[cfg(debug_assertions)]
        self.debug_run_import();
        #[cfg(debug_assertions)]
        self.debug_open_find(ui.ctx());
        #[cfg(debug_assertions)]
        self.debug_open_col_jump();
        #[cfg(debug_assertions)]
        self.debug_open_edit();
        #[cfg(debug_assertions)]
        self.debug_open_new_rows();
        #[cfg(debug_assertions)]
        self.debug_open_grid();
        #[cfg(debug_assertions)]
        self.debug_start_vsearch();
        #[cfg(debug_assertions)]
        self.debug_open_plan();
        let ctx = ui.ctx().clone();
        let zoom = ctx.zoom_factor();
        ctx.input(|i| self.window.observe(i.viewport(), zoom));
        self.window.fit_to_monitor_once(&ctx);
        if let Some(names) = theme::refresh_for_dpi(&ctx, &self.themes.get(&self.store.theme).colors, self.store.dark_theme, &self.store.appearance) {
            self.font_names = names;
        }
        #[cfg(debug_assertions)]
        if gallery::enabled() {
            gallery::show(ui);
            return;
        }
        // exit with changes not written to the database only after confirmation
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_exit && self.any_unsaved_edits() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.close_confirm = Some(CloseRequest::App);
        }
        let p = pal(&ctx);
        let mut actions = Vec::new();

        // SQLite files dragged into the window
        for f in ctx.input(|i| i.raw.dropped_files.clone()) {
            let path = f.path().to_path_buf();
            if !path.as_os_str().is_empty() {
                actions.push(Action::OpenSqliteFile(path));
            }
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::ALT, Key::S)) {
            self.open_settings(&ctx);
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::CloseBracket)) {
            actions.push(Action::NewSqlTab(self.console_conn(), String::new()));
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::R)) {
            self.toggle_results();
        }
        // jump to table and history don't go on top of another modal window
        let no_modal = ctx.memory(|m| m.top_modal_layer().is_none());
        if no_modal && ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::N)) {
            self.open_goto_table(&ctx);
        }
        if no_modal && ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::ALT, Key::E)) {
            // Ctrl+Alt is AltGr: on some layouts it types a character, which must not reach the text
            ctx.input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Text(_))));
            self.open_history(&ctx);
        }

        // There is no separate header: the main menu is in the tree's title, theme and settings are on the right of the tab bar.
        let status_top = egui::Panel::bottom("status")
            .frame(egui::Frame::new().fill(p.panel).inner_margin(Margin::symmetric(10, 3)))
            .show(ui, |ui| self.status_bar(ui))
            .response
            .rect
            .top();
        // results span the full window width, under the tree and editor
        self.results_panel(ui, &mut actions);
        egui::Panel::left("navigator")
            .resizable(true)
            .frame(egui::Frame::new().fill(p.panel))
            .default_size(300.0)
            .size_range(200.0..=640.0)
            .show(ui, |ui| self.navigator(ui, &mut actions));
        let central = egui::CentralPanel::no_frame()
            .frame(egui::Frame::new().fill(p.editor))
            .show(ui, |ui| {
                // the tab bar is always there: it also holds the theme and settings buttons
                let spacing = ui.spacing().item_spacing;
                ui.spacing_mut().item_spacing.y = 0.0;
                self.tab_bar(ui, &mut actions);
                if self.tabs.is_empty() {
                    ui.spacing_mut().item_spacing = spacing;
                    welcome(ui, self.console_conn(), &mut actions);
                } else {
                    self.active_tab_ui(ui, &mut actions);
                }
            })
            .response
            .rect;

        self.close_window_on_escape(&ctx);
        self.modals(&ctx);
        self.sql_dialogs(&ctx);
        self.value_search_ui(&ctx);
        self.settings_window(&ctx);
        self.theme_window(&ctx);
        // notifications in the bottom-right corner, above the status bar; edge margin like the pager
        let corner = egui::pos2(ctx.content_rect().right() - 12.0, status_top - 12.0);
        for a in self.toasts.show(&ctx, corner, tabs::pager_rect(&ctx)) {
            self.toast_action(a);
        }

        for a in actions {
            self.handle(a);
        }
        // Ctrl + mouse wheel over the editor/table — code font size
        let zoom = ctx.input(|i| i.zoom_delta());
        if (zoom - 1.0).abs() > 1e-4 && ctx.pointer_hover_pos().is_some_and(|pos| central.contains(pos)) {
            let mut a = self.store.appearance.clone();
            a.code_size *= zoom;
            self.set_appearance(a);
        }
        self.sync_zoom();
        self.autosave(&ctx);
        if self.any_running() {
            // refresh the execution timer
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }
}

fn welcome(ui: &mut Ui, console_conn: Option<crate::db::ConnId>, actions: &mut Vec<Action>) {
    let p = pal(ui.ctx());
    ui.vertical_centered(|ui| {
        ui.add_space(ui.available_height() * 0.28);
        ui.label(RichText::new("RowJoin").size(30.0).strong());
        ui.label(RichText::new("PostgreSQL · MySQL · SQLite").color(p.weak));
        ui.add_space(22.0);
        for (icon, text, action) in
            [(Icon::Plus, t!("action-new-connection"), 0), (Icon::Open, t!("action-open-sqlite"), 1), (Icon::Console, t!("action-new-console"), 2)]
        {
            let resp = ui
                .horizontal(|ui| {
                    ui.add_space((ui.available_width() - 230.0).max(0.0) / 2.0);
                    let (r, resp) = ui.allocate_exact_size(vec2(230.0, 30.0), Sense::click());
                    if resp.hovered() {
                        ui.painter().rect_filled(r, 6.0, p.hover);
                    }
                    icons::paint(ui.painter(), Rect::from_min_size(r.left_center() + vec2(10.0, -8.0), vec2(16.0, 16.0)), icon, p.accent);
                    ui.painter().text(
                        r.left_center() + vec2(36.0, 0.0),
                        egui::Align2::LEFT_CENTER,
                        text,
                        theme::ui_font(theme::text_size::BODY),
                        p.text,
                    );
                    resp
                })
                .inner;
            if resp.clicked() {
                match action {
                    0 => actions.push(Action::NewConnection),
                    1 => {
                        if let Some(path) = pick_sqlite() {
                            actions.push(Action::OpenSqliteFile(path));
                        }
                    }
                    _ => actions.push(Action::NewSqlTab(console_conn, String::new())),
                }
            }
        }
        ui.add_space(18.0);
        ui.label(RichText::new(t!("welcome-drop-hint")).small().color(p.weak));
    });
}

pub(super) fn pick_sqlite() -> Option<std::path::PathBuf> {
    rfd::FileDialog::new().add_filter("SQLite", &["db", "sqlite", "sqlite3", "db3"]).add_filter(t!("file-filter-all"), &["*"]).pick_file()
}

impl App {
    /// Main menu button (in the tree's title, in the top-left corner of the window).
    fn main_menu(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let menu = icons::button(ui, Icon::Menu, &t!("menu-main"));
        egui::Popup::menu(&menu).show(|ui| {
            ui.set_min_width(240.0);
            // "New ▸" is the same menu as the "+" button above the tree
            ui.menu_button(t!("menu-new"), |ui| self.new_menu(ui, actions));
            if ui.add(egui::Button::new(t!("action-new-console")).shortcut_text(widgets::keys::NEW_CONSOLE)).clicked() {
                actions.push(Action::NewSqlTab(self.console_conn(), String::new()));
                ui.close();
            }
            if ui.add(egui::Button::new(t!("menu-history")).shortcut_text(widgets::keys::HISTORY)).clicked() {
                self.open_history(ui.ctx());
                ui.close();
            }
            if ui.add(egui::Button::new(t!("menu-goto-table")).shortcut_text(widgets::keys::GOTO_TABLE)).clicked() {
                self.open_goto_table(ui.ctx());
                ui.close();
            }
            if ui.button(t!("menu-open-script")).clicked() {
                let conn = self.tabs.get(self.active_tab).and_then(|t| t.conn);
                if let Some(path) = tabs::pick_script(self.scripts_dir.as_deref()) {
                    actions.push(Action::OpenScriptFile(conn, path));
                }
                ui.close();
            }
            if ui.button(t!("menu-scripts-folder")).clicked() {
                actions.push(Action::OpenScriptsDir);
                ui.close();
            }
            ui.separator();
            if ui.add(egui::Button::new(t!("menu-settings")).shortcut_text(widgets::keys::SETTINGS)).clicked() {
                self.open_settings(ui.ctx());
                ui.close();
            }
            if ui.button(t!("menu-theme")).clicked() {
                self.show_theme = true;
                ui.close();
            }
            let dark = self.store.dark_theme;
            if ui.button(if dark { t!("menu-light-theme") } else { t!("menu-dark-theme") }).clicked() {
                actions.push(Action::SetDarkTheme(!dark));
                ui.close();
            }
            if ui.button(t!("menu-about")).clicked() {
                self.show_about = true;
                ui.close();
            }
            ui.separator();
            if ui.button(t!("menu-exit")).clicked() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
        });
    }

    /// Theme and settings buttons at the right edge of the tab bar (ui flows right to left).
    fn app_buttons(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        if icons::button(ui, Icon::Gear, &t!("toolbar-settings")).clicked() {
            self.open_settings(ui.ctx());
        }
        let dark = self.store.dark_theme;
        if icons::button(ui, if dark { Icon::Sun } else { Icon::Moon }, &(if dark { t!("menu-light-theme") } else { t!("menu-dark-theme") }))
            .clicked()
        {
            actions.push(Action::SetDarkTheme(!dark));
        }
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        let p = pal(ui.ctx());
        let top = ui.max_rect().top() - 3.0;
        ui.painter().hline(ui.max_rect().x_range(), top, Stroke::new(1.0, p.border));
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let active = self.tabs.get(self.active_tab);
            let crumbs: Vec<String> = match active {
                Some(t) => {
                    let conn = t.conn.map(|c| self.conn_name(c)).unwrap_or_else(|| t!("crumb-no-connection"));
                    match &t.kind {
                        TabKind::Sql(s) => vec![t!("crumb-consoles"), conn, s.title.clone()],
                        TabKind::Table(tt) => vec![conn, tt.schema.clone(), tt.table.clone()],
                    }
                }
                None => vec!["RowJoin".into()],
            };
            tabs::breadcrumbs(ui, &p, &crumbs);
            if let Some((msg, err)) = &self.status {
                ui.add_space(18.0);
                let (r, _) = ui.allocate_exact_size(vec2(14.0, 18.0), Sense::hover());
                let (icon, c) = if *err { (Icon::Cross, p.red) } else { (Icon::Check, p.green) };
                icons::paint(ui.painter(), Rect::from_center_size(r.center(), vec2(12.0, 12.0)), icon, c);
                ui.label(RichText::new(first_line(msg)).color(if *err { p.red } else { p.weak })).on_hover_text(msg);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                ui.label(RichText::new(concat!("RowJoin ", env!("CARGO_PKG_VERSION"))).color(p.weak));
                if let Some(t) = active {
                    if let Some(v) = t.conn.and_then(|c| self.rt.get(&c)).map(|r| r.version.clone()).filter(|v| !v.is_empty()) {
                        ui.label(RichText::new(v).color(p.weak));
                    }
                    if let TabKind::Sql(s) = &t.kind {
                        ui.label(RichText::new(format!("{}:{}", s.cursor_lc.0, s.cursor_lc.1)).color(p.weak));
                    }
                }
            });
        });
    }

    fn modals(&mut self, ctx: &egui::Context) {
        let p = pal(ctx);
        if let Some(d) = &mut self.conn_dialog {
            let r = d.show(ctx);
            self.on_dialog_result(r);
        }

        if let Some(d) = &mut self.export_dialog {
            match d.show(ctx) {
                Some(export_dialog::Outcome::Export) => self.start_export(true),
                Some(export_dialog::Outcome::Copy) => self.start_export(false),
                Some(export_dialog::Outcome::Cancel) => self.export_dialog = None,
                None => {}
            }
        }

        if let Some(d) = &mut self.import_dialog {
            match d.show(ctx) {
                Some(import_dialog::Outcome::Import) => self.start_import(),
                Some(import_dialog::Outcome::Stop) => self.stop_import(),
                Some(import_dialog::Outcome::Cancel) => self.import_dialog = None,
                None => {}
            }
        }

        if let Some((tab, name)) = &mut self.rename {
            let tab = *tab;
            let mut submit = false;
            let mut cancel = false;
            Modal::new(Id::unique("rename-tab")).show(ctx, |ui| {
                ui.set_width(380.0);
                widgets::dialog_title(ui, t!("rename-script-title"));
                ui.add_space(gap::AFTER_TITLE);
                let resp = ui.add(egui::TextEdit::singleline(name).desired_width(f32::INFINITY));
                resp.request_focus();
                submit = ui.input(|i| i.key_pressed(Key::Enter));
                cancel = ui.input(|i| i.key_pressed(Key::Escape));
                ui.add_space(gap::BEFORE_BUTTONS);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::primary_button(ui, true, t!("action-rename-button")).clicked() {
                        submit = true;
                    }
                    if ui.button(t!("button-cancel")).clicked() {
                        cancel = true;
                    }
                });
            });
            if submit {
                let name = name.clone();
                self.rename = None;
                self.handle(Action::ApplyRename(tab, name));
            } else if cancel {
                self.rename = None;
            }
        }

        self.prompt_ui(ctx);

        if let Some(id) = self.delete_confirm {
            let name = self.conn_name(id);
            let mut close = false;
            let resp = Modal::new(Id::unique("delete-confirm")).show(ctx, |ui| {
                ui.set_width(380.0);
                widgets::dialog_title(ui, t!("delete-connection-title"));
                ui.add_space(gap::AFTER_TITLE);
                ui.label(t!("delete-connection-text", name = name.to_string()));
                ui.add_space(gap::BEFORE_BUTTONS);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::danger_button(ui, true, t!("action-delete")).clicked() {
                        self.confirm_delete(id);
                        close = true;
                    }
                    if ui.button(t!("button-cancel")).clicked() {
                        close = true;
                    }
                });
            });
            if close || resp.should_close() {
                self.delete_confirm = None;
            }
        }

        if let Some(req) = self.close_confirm {
            let text = match req {
                // a transaction is open in a console with its own session (and there are no edits in the results)
                CloseRequest::Tab(tab) if self.console_owns_open_tx(tab) && !self.tab_has_dirty_grid(tab) => {
                    t!("close-open-tx-tab", name = self.close_target_name(req))
                }
                // tab edits were written into a transaction (manual commit) that hasn't been committed yet
                CloseRequest::Tab(tab) if self.data_owns_open_tx(tab) && !self.tab_has_dirty_grid(tab) => {
                    t!("close-open-tx-data", name = self.close_target_name(req))
                }
                CloseRequest::Tab(_) => t!("close-unsaved-tab", name = self.close_target_name(req)),
                CloseRequest::Result(..) => t!("close-unsaved-result", name = self.close_target_name(req)),
                CloseRequest::OtherTabs(_) => t!("close-unsaved-tabs"),
                CloseRequest::App => t!("close-unsaved-app"),
            };
            let button = if req == CloseRequest::App { t!("close-discard-quit") } else { t!("close-discard") };
            let (mut discard, mut cancel) = (false, false);
            let resp = Modal::new(Id::unique("close-confirm")).show(ctx, |ui| {
                ui.set_width(380.0);
                widgets::dialog_title(ui, t!("close-unsaved-title"));
                ui.add_space(gap::AFTER_TITLE);
                ui.label(text);
                ui.add_space(gap::BEFORE_BUTTONS);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::danger_button(ui, true, button).clicked() {
                        discard = true;
                    }
                    if ui.button(t!("button-cancel")).clicked() {
                        cancel = true;
                    }
                });
            });
            if discard {
                self.close_confirm = None;
                match req {
                    CloseRequest::Tab(tab) => self.close_tab(tab),
                    CloseRequest::OtherTabs(tab) => self.close_other_tabs(tab),
                    CloseRequest::Result(tab, id) => self.close_result(tab, id),
                    CloseRequest::App => {
                        self.allow_exit = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
            } else if cancel || resp.should_close() {
                self.close_confirm = None;
            }
        }

        if let Some(text) = self.password_prompt.as_ref().map(|pp| self.prompt_text(pp))
            && let Some(pp) = &mut self.password_prompt
        {
            let (conn, kind) = (pp.conn, pp.kind);
            let (title, label) = text;
            let mut submit = None;
            let mut cancel = false;
            Modal::new(Id::unique("password-prompt")).show(ctx, |ui| {
                ui.set_width(380.0);
                widgets::dialog_title(ui, title);
                widgets::dialog_subtitle(ui, label);
                ui.add_space(gap::AFTER_TITLE);
                let resp = ui.add(egui::TextEdit::singleline(&mut pp.password).password(true).desired_width(f32::INFINITY));
                resp.request_focus();
                let enter = ui.input(|i| i.key_pressed(Key::Enter));
                ui.add_space(gap::BEFORE_BUTTONS);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::primary_button(ui, true, t!("nav-connect")).clicked() || enter {
                        submit = Some(pp.password.clone());
                    }
                    if ui.button(t!("button-cancel")).clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                        cancel = true;
                    }
                });
            });
            if let Some(pw) = submit {
                self.password_prompt = None;
                self.submit_secret(conn, kind, pw);
            } else if cancel {
                self.password_prompt = None;
            }
        }

        if self.value_viewer.is_some() {
            self.value_window(ctx);
        }

        if let Some(pv) = &self.edit_preview {
            let (tab, result, busy) = (pv.tab, pv.result, pv.busy);
            let mut submit = false;
            let mut close = false;
            let resp = Modal::new(Id::unique("edit-preview")).show(ctx, |ui| {
                ui.set_width(700.0);
                widgets::dialog_title(ui, t!("edit-preview-title"));
                // where the changes will go is the main thing to check before writing
                ui.label(RichText::new(&pv.target).font(theme::mono(theme::text_size::BODY)).strong().color(if pv.prod { p.red } else { p.text }));
                if pv.prod {
                    ui.label(RichText::new(t!("edit-preview-prod-warning")).color(p.red));
                }
                if pv.deletes > 0 {
                    ui.label(RichText::new(t!("edit-preview-deletes-warning", n = pv.deletes)).color(p.red));
                }
                let n = pv.statements;
                ui.label(RichText::new(t!("edit-preview-statements", n = n)).color(p.weak));
                ui.add_space(gap::AFTER_TITLE);
                let lines = pv.sql.lines().count().max(1) as f32;
                let h = (lines * theme::cs(theme::text_size::BODY) * 1.4 + 20.0).clamp(90.0, 380.0);
                let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
                ui.painter().rect_filled(rect, 4.0, p.editor);
                ui.painter().rect_stroke(rect, 4.0, Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
                let mut code = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(8.0)));
                editor::code_view(&mut code, "edit-preview-sql", &pv.sql, pv.dialect);
                if let Some(e) = &pv.error {
                    ui.add_space(gap::GROUP);
                    egui::ScrollArea::vertical().id_salt("edit-preview-error").max_height(140.0).show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(e).color(p.red).font(theme::mono(theme::text_size::COMPACT))).selectable(true).wrap());
                    });
                }
                ui.add_space(gap::BEFORE_BUTTONS);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let label = match (busy, pv.prod, pv.deletes) {
                        (true, ..) => t!("edit-preview-saving"),
                        (false, true, _) => t!("edit-preview-save-prod"),
                        (false, false, 0) => t!("edit-preview-apply"),
                        (false, false, n) => t!("edit-preview-apply-deletes", n = n),
                    };
                    // writing to a production database and deleting rows are destructive, the rest is primary
                    let danger = pv.prod || pv.deletes > 0;
                    let save = if danger { widgets::danger_button(ui, !busy, label) } else { widgets::primary_button(ui, !busy, label) };
                    if save.on_hover_text(widgets::keys::RUN).clicked() {
                        submit = true;
                    }
                    if ui.add_enabled(!busy, egui::Button::new(t!("button-cancel"))).clicked() {
                        close = true;
                    }
                    if busy {
                        ui.add(egui::Spinner::new().size(12.0).color(p.accent));
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        if icons::button(ui, Icon::Copy, &t!("edit-preview-copy-sql")).clicked() {
                            ui.ctx().copy_text(pv.sql.clone());
                        }
                    });
                });
            });
            if !busy {
                if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter)) {
                    submit = true;
                }
                if resp.should_close() {
                    close = true;
                }
            }
            if submit {
                self.handle(Action::CommitEdits { tab, result });
            } else if close {
                self.edit_preview = None;
            }
        }

        if self.show_about {
            let mut close = false;
            egui::Window::new("RowJoin")
                .id(Id::unique("about"))
                .title_bar(false)
                .resizable(false)
                .pivot(egui::Align2::CENTER_CENTER)
                .default_pos(ctx.content_rect().center())
                .show(ctx, |ui| {
                    close = widgets::window_title(ui, "RowJoin");
                    widgets::dialog_subtitle(ui, t!("about-version", version = env!("CARGO_PKG_VERSION")));
                    ui.add_space(gap::AFTER_TITLE);
                    // many shortcuts — the list scrolls so the window stays on screen
                    let list_h = (ctx.content_rect().height() * 0.65).max(200.0);
                    egui::ScrollArea::vertical().max_height(list_h).auto_shrink([true, true]).show(ui, |ui| {
                        egui::Grid::new("hotkeys").num_columns(2).spacing([18.0, 6.0]).show(ui, |ui| {
                            for (k, v) in [
                                (widgets::keys::RUN.to_string(), t!("hotkey-run")),
                                (widgets::keys::RUN_SCRIPT.to_string(), t!("hotkey-run-script")),
                                (widgets::keys::EXPLAIN.to_string(), t!("hotkey-explain")),
                                (widgets::keys::EXPLAIN_ANALYZE.to_string(), t!("hotkey-explain-analyze")),
                                (widgets::keys::NEW_CONSOLE.to_string(), t!("hotkey-new-console")),
                                (widgets::keys::RESULTS.to_string(), t!("hotkey-results")),
                                (widgets::keys::COPY.to_string(), t!("hotkey-copy")),
                                (widgets::keys::FIND.to_string(), t!("hotkey-find")),
                                (widgets::keys::REPLACE.to_string(), t!("hotkey-replace")),
                                (widgets::keys::FIND_NEXT.to_string(), t!("hotkey-find-next")),
                                (widgets::keys::GOTO_COLUMN.to_string(), t!("hotkey-goto-column")),
                                (widgets::keys::COMMENT.to_string(), t!("hotkey-comment")),
                                (widgets::keys::BLOCK_COMMENT.to_string(), t!("hotkey-block-comment")),
                                (widgets::keys::DUPLICATE_LINE.to_string(), t!("hotkey-duplicate-line")),
                                (widgets::keys::DELETE_LINE.to_string(), t!("hotkey-delete-line")),
                                (widgets::keys::MOVE_LINE.to_string(), t!("hotkey-move-line")),
                                (widgets::keys::REDO.to_string(), t!("hotkey-redo")),
                                (widgets::keys::FORMAT.to_string(), t!("hotkey-format")),
                                (widgets::keys::CASE.to_string(), t!("hotkey-case")),
                                (widgets::keys::EXTEND_SELECTION.to_string(), t!("hotkey-extend-selection")),
                                (widgets::keys::EXPAND_STAR.to_string(), t!("hotkey-expand-star")),
                                (t!("hotkey-key-goto-object"), t!("hotkey-goto-object")),
                                (widgets::keys::QUICK_DOC.to_string(), t!("hotkey-quick-doc")),
                                (widgets::keys::GOTO_TABLE.to_string(), t!("hotkey-goto-table")),
                                (widgets::keys::HISTORY.to_string(), t!("hotkey-history")),
                                (t!("hotkey-key-drag"), t!("hotkey-drag-name")),
                                (widgets::keys::PASTE.to_string(), t!("hotkey-paste-url")),
                                (t!("hotkey-key-double-click"), t!("hotkey-double-click")),
                                (t!("hotkey-key-edit"), t!("hotkey-edit")),
                                (t!("hotkey-key-range"), t!("hotkey-range")),
                                (widgets::keys::SELECT_COLUMN.to_string(), t!("hotkey-select-column")),
                                (widgets::keys::RUN.to_string(), t!("hotkey-save")),
                                (widgets::keys::UNDO.to_string(), t!("hotkey-undo")),
                                (widgets::keys::ADD_ROW.to_string(), t!("hotkey-add-row")),
                                (widgets::keys::CLONE_ROW.to_string(), t!("hotkey-clone-rows")),
                                (widgets::keys::DELETE.to_string(), t!("hotkey-delete-rows")),
                                (widgets::keys::PASTE.to_string(), t!("hotkey-paste")),
                                (widgets::keys::OPEN_VALUE.to_string(), t!("hotkey-open-value")),
                                (widgets::keys::FOLLOW_KEY.to_string(), t!("hotkey-follow-key")),
                                (t!("hotkey-key-add-sort"), t!("hotkey-add-sort")),
                                (t!("hotkey-key-middle"), t!("hotkey-close-tab")),
                                (widgets::keys::SETTINGS.to_string(), t!("hotkey-settings")),
                                (t!("hotkey-key-wheel"), t!("hotkey-code-size")),
                                (widgets::keys::ZOOM.to_string(), t!("hotkey-zoom")),
                            ] {
                                ui.label(RichText::new(k).font(theme::mono(theme::text_size::COMPACT)));
                                ui.label(v);
                                ui.end_row();
                            }
                        });
                    });
                    ui.add_space(gap::GROUP);
                    if let Some(path) = crate::config::config_path() {
                        ui.label(RichText::new(t!("about-settings-file", path = path.display().to_string())).small().color(p.weak));
                    }
                });
            if close {
                self.show_about = false;
            }
        }
    }
}

impl App {
    /// Cell value window (Shift+Enter): long text and indented JSON. For an editable cell it also has
    /// editing, NULL and writing to the table (like a normal cell edit: sent to the database with the other changes).
    fn value_window(&mut self, ctx: &egui::Context) {
        let p = pal(ctx);
        let Some(w) = self.value_viewer.as_mut() else { return };
        let editable = w.target.is_some();
        let (mut close, mut apply) = (false, false);
        // Ctrl+Enter writes: consume it before the input field, otherwise it inserts a newline
        if editable && ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter)) {
            apply = true;
        }
        let heading = t!("value-viewer-title", title = w.column.as_str());
        egui::Window::new(heading.as_str())
            .id(Id::unique("value-viewer"))
            .title_bar(false)
            .default_size([640.0, 420.0])
            .min_size([360.0, 200.0])
            .resizable(true)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .show(ctx, |ui| {
                let copy = if w.null { String::new() } else { w.text.clone() };
                if widgets::window_title_with(ui, heading.as_str(), |ui| {
                    if icons::button(ui, Icon::Copy, &t!("action-copy")).clicked() {
                        ui.ctx().copy_text(copy);
                    }
                }) {
                    close = true;
                }
                ui.add_space(gap::AFTER_TITLE);
                ui.horizontal(|ui| {
                    // JSON indented or on a single line (a JSON column opens already indented)
                    if !w.null && w.text.trim_start().starts_with(['{', '[']) {
                        for (label, pretty) in [(t!("value-json-pretty"), true), (t!("value-json-compact"), false)] {
                            if ui.button(label).clicked() {
                                let f = if pretty { crate::gridops::json_pretty(&w.text) } else { crate::gridops::json_compact(&w.text) };
                                match f {
                                    Some(s) => {
                                        w.text = s;
                                        w.error = None;
                                    }
                                    None => w.error = Some(t!("value-not-json")),
                                }
                            }
                        }
                    }
                    widgets::checkbox(ui, &mut w.wrap, t!("value-wrap"));
                    // NULL for a column without NOT NULL; already NULL (new row) means the checkbox can be cleared
                    if editable && (w.nullable || w.null) && widgets::checkbox(ui, &mut w.null, "NULL").changed() {
                        w.error = None;
                    }
                });
                ui.add_space(4.0);
                // below the field: the status line (size, "read-only") and the buttons
                let reserve = 44.0 + if w.error.is_some() { 24.0 } else { 0.0 };
                let (wrap, null) = (w.wrap, w.null);
                let font = theme::mono(theme::text_size::BODY);
                let color = if null { p.weak } else { p.text };
                let mut layouter = |ui: &Ui, buf: &dyn egui::TextBuffer, width: f32| {
                    let job = egui::text::LayoutJob::simple(buf.as_str().to_owned(), font.clone(), color, if wrap { width } else { f32::INFINITY });
                    ui.ctx().fonts_mut(|f| f.layout_job(job))
                };
                let scroll = if wrap { egui::ScrollArea::vertical() } else { egui::ScrollArea::both() };
                scroll.id_salt("value-text").auto_shrink([false, false]).max_height((ui.available_height() - reserve).max(60.0)).show(ui, |ui| {
                    // read-only (and NULL): the text can be selected and copied but not changed
                    let mut shown: &str;
                    let buf: &mut dyn egui::TextBuffer = if editable && !null {
                        &mut w.text
                    } else {
                        shown = w.text.as_str();
                        &mut shown
                    };
                    let resp = ui.add(
                        egui::TextEdit::multiline(buf)
                            .code_editor()
                            .desired_width(f32::INFINITY)
                            .min_size(ui.available_size())
                            .hint_text(if null { "NULL" } else { "" })
                            .layouter(&mut layouter),
                    );
                    if std::mem::take(&mut w.focus) && editable && !null {
                        resp.request_focus();
                    }
                    if resp.changed() {
                        w.error = None;
                    }
                });
                if let Some(e) = &w.error {
                    ui.add_space(4.0);
                    ui.label(RichText::new(e).color(p.red));
                }
                ui.add_space(gap::BEFORE_BUTTONS);
                ui.horizontal(|ui| {
                    let mut stats = if w.null {
                        "NULL".to_string()
                    } else {
                        t!("value-stats", chars = w.text.chars().count(), lines = w.text.lines().count().max(1))
                    };
                    if !editable {
                        stats = format!("{stats} · {}", t!("value-readonly"));
                    }
                    ui.label(RichText::new(stats).color(p.weak));
                    if editable {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if widgets::primary_button(ui, true, t!("value-apply")).on_hover_text(widgets::keys::RUN).clicked() {
                                apply = true;
                            }
                            if ui.button(t!("button-cancel")).clicked() {
                                close = true;
                            }
                        });
                    }
                });
            });
        if apply {
            match self.value_viewer.as_ref().map(|w| (w.changed(), w.target, w.value())) {
                Some((true, Some(target), value)) => self.handle(Action::SetCellValue(target, value)),
                _ => self.value_viewer = None,
            }
        } else if close {
            self.value_viewer = None;
        }
    }

    /// Connection for a new console: the active tab's, otherwise the first in the list.
    /// One rule for Ctrl+], the main menu and the welcome screen.
    fn console_conn(&self) -> Option<crate::db::ConnId> {
        self.tabs.get(self.active_tab).and_then(|t| t.conn).or(self.store.connections.first().map(|c| c.id))
    }

    /// Opens the settings window. Text input stops so the next Esc closes the window.
    fn open_settings(&mut self, ctx: &egui::Context) {
        self.show_settings = true;
        ctx.memory_mut(|m| m.stop_text_input());
    }

    /// Esc closes a tool window: the topmost open one (value, theme, settings, "About").
    /// Does nothing while Esc is needed by a modal, an open popup or an input field.
    fn close_window_on_escape(&mut self, ctx: &egui::Context) {
        let modal = self.rename.is_some()
            || self.delete_confirm.is_some()
            || self.close_confirm.is_some()
            || self.password_prompt.is_some()
            || self.edit_preview.is_some()
            || self.conn_dialog.is_some()
            || self.export_dialog.is_some()
            || self.import_dialog.is_some()
            || self.params_prompt.is_some()
            || self.unsafe_confirm.is_some()
            || self.goto_table.is_some()
            || self.prompt.is_some();
        if modal || egui::Popup::is_any_open(ctx) || ctx.egui_wants_keyboard_input() || !ctx.input(|i| i.key_pressed(Key::Escape)) {
            return;
        }
        let windows = [
            (Id::unique("value-viewer"), self.value_viewer.is_some()),
            (Id::unique("theme-window"), self.show_theme),
            (Id::unique("settings"), self.show_settings),
            (Id::unique("about"), self.show_about),
            (Id::unique("history"), self.history_window.is_some()),
            (Id::unique("value-search"), self.value_search.is_some()),
        ];
        let top = ctx.top_layer_id().map(|l| l.id);
        let Some(target) =
            windows.iter().find(|(id, open)| *open && Some(*id) == top).or_else(|| windows.iter().find(|(_, open)| *open)).map(|(id, _)| *id)
        else {
            return;
        };
        if target == windows[0].0 {
            self.value_viewer = None;
        } else if target == windows[1].0 {
            self.show_theme = false;
        } else if target == windows[2].0 {
            self.show_settings = false;
        } else if target == windows[3].0 {
            self.show_about = false;
        } else if target == windows[4].0 {
            self.history_window = None;
        } else {
            self.handle(Action::CloseValueSearch);
        }
    }

    /// Single-field window: new folder, rename folder, connection string.
    /// The field is focused, Enter creates, Esc cancels; why a value is rejected appears below the field.
    pub(crate) fn prompt_ui(&mut self, ctx: &egui::Context) {
        let Some(kind) = self.prompt.as_ref().map(|p| p.kind.clone()) else { return };
        let moving = match &kind {
            PromptKind::NewFolder { conn: Some(c) } => Some(self.conn_name(*c)),
            _ => None,
        };
        let (title, label, button, hint) = match &kind {
            PromptKind::NewFolder { .. } => (t!("folder-new-title"), t!("folder-name"), t!("prompt-create"), ""),
            PromptKind::RenameFolder(_) => (t!("folder-rename-title"), t!("folder-name"), t!("action-rename-button"), ""),
            PromptKind::Url => (t!("url-prompt-title"), t!("url-prompt-label"), t!("prompt-continue"), "postgresql://user@host:5432/db"),
        };
        let Some(pr) = &mut self.prompt else { return };
        let (mut submit, mut cancel) = (false, false);
        Modal::new(Id::unique("text-prompt")).show(ctx, |ui| {
            ui.set_width(420.0);
            widgets::dialog_title(ui, title);
            ui.add_space(gap::AFTER_TITLE);
            ui.label(label);
            let resp = ui.add(egui::TextEdit::singleline(&mut pr.text).hint_text(hint).desired_width(f32::INFINITY));
            resp.request_focus();
            if resp.changed() {
                pr.error = None;
            }
            submit = ui.input(|i| i.key_pressed(Key::Enter));
            cancel = ui.input(|i| i.key_pressed(Key::Escape));
            if let Some(name) = &moving {
                ui.label(RichText::new(t!("folder-new-moves", name = name.as_str())).small().color(pal(ui.ctx()).weak));
            }
            if kind == PromptKind::Url {
                ui.label(RichText::new(t!("url-prompt-note")).small().color(pal(ui.ctx()).weak));
            }
            if let Some(e) = &pr.error {
                ui.add_space(4.0);
                widgets::status_line(ui, false, e.clone());
            }
            ui.add_space(gap::BEFORE_BUTTONS);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if widgets::primary_button(ui, !pr.text.trim().is_empty(), button).clicked() {
                    submit = true;
                }
                if ui.button(t!("button-cancel")).clicked() {
                    cancel = true;
                }
            });
        });
        if submit {
            self.handle(Action::SubmitPrompt);
        } else if cancel {
            self.prompt = None;
        }
    }

    fn settings_window(&mut self, ctx: &egui::Context) {
        if !self.show_settings {
            return;
        }
        let p = pal(ctx);
        let mut a = self.store.appearance.clone();
        let mut lang = self.store.language.clone();
        let mut action = None;
        let mut done = false;
        let (ui_used, code_used) = self.font_names.clone();
        egui::Window::new(t!("settings-title"))
            .id(Id::unique("settings"))
            .title_bar(false)
            .resizable(false)
            .default_width(480.0)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .show(ctx, |ui| {
                if widgets::window_title(ui, t!("settings-title")) {
                    done = true;
                }
                ui.spacing_mut().item_spacing.y = 6.0;
                section(ui, &p, &t!("settings-section-language"));
                widgets::form_grid("set-lang").show(ui, |ui| {
                    ui.label(t!("settings-language"));
                    let auto = t!("settings-language-auto", language = self.languages.pick(None).name.as_str());
                    let shown = match &lang {
                        None => auto.clone(),
                        Some(code) => {
                            self.languages.find(code).map(language_title).unwrap_or_else(|| t!("settings-language-missing", code = code.as_str()))
                        }
                    };
                    widgets::combo("set-language").selected_text(shown).width(230.0).show_ui(ui, |ui| {
                        ui.selectable_value(&mut lang, None, auto);
                        for l in self.languages.list() {
                            let item = ui.selectable_value(&mut lang, Some(l.code.clone()), language_title(l));
                            if let Some(path) = &l.path {
                                item.on_hover_text(path.display().to_string());
                            }
                        }
                    });
                    ui.end_row();
                    ui.label(t!("settings-translations"));
                    ui.horizontal(|ui| {
                        let dir = crate::i18n::user_dir().map(|d| d.display().to_string()).unwrap_or_default();
                        if ui.button(t!("settings-translations-folder")).on_hover_text(t!("settings-translations-folder-tip", dir = dir)).clicked() {
                            action = Some(Action::OpenLanguageDir);
                        }
                        if ui.button(t!("settings-translations-reload")).on_hover_text(t!("settings-translations-reload-tip")).clicked() {
                            action = Some(Action::ReloadLanguages);
                        }
                    });
                    ui.end_row();
                });
                if !self.languages.problems.is_empty() {
                    egui::ScrollArea::vertical().id_salt("lang-problems").max_height(100.0).show(ui, |ui| {
                        for msg in &self.languages.problems {
                            ui.label(RichText::new(msg).color(p.red).small());
                        }
                    });
                }

                section(ui, &p, &t!("settings-section-ui"));
                widgets::form_grid("set-ui").show(ui, |ui| {
                    ui.label(t!("settings-font"));
                    font_combo(ui, "set-ui-font", &mut a.ui_font, theme::available_ui_fonts(), &ui_used);
                    ui.end_row();
                    ui.label(t!("settings-size"));
                    size_row(ui, &mut a.ui_size, Appearance::UI_SIZES, Appearance::default().ui_size);
                    ui.end_row();
                });

                section(ui, &p, &t!("settings-section-code"));
                widgets::form_grid("set-code").show(ui, |ui| {
                    ui.label(t!("settings-font"));
                    code_font_combo(ui, &mut a.code_font, &code_used);
                    ui.end_row();
                    ui.label(t!("settings-size"));
                    size_row(ui, &mut a.code_size, Appearance::CODE_SIZES, Appearance::default().code_size);
                    ui.end_row();
                });
                if theme::is_proportional(&code_used) {
                    ui.label(RichText::new(t!("settings-font-proportional")).small().color(p.orange));
                }
                ui.label(RichText::new(t!("settings-wheel-hint")).small().color(p.weak));
                widgets::form_grid("set-aa").show(ui, |ui| {
                    ui.label(t!("settings-smoothing"));
                    ui.horizontal(|ui| {
                        widgets::radio_value(ui, &mut a.crisp_text, None, t!("settings-smoothing-auto"));
                        widgets::radio_value(ui, &mut a.crisp_text, Some(true), t!("settings-smoothing-crisp"));
                        widgets::radio_value(ui, &mut a.crisp_text, Some(false), t!("settings-smoothing-soft"));
                    });
                    ui.end_row();
                });
                ui.label(RichText::new(t!("settings-smoothing-hint")).small().color(p.weak));

                section(ui, &p, &t!("settings-section-window"));
                widgets::form_grid("set-win").show(ui, |ui| {
                    ui.label(t!("settings-zoom"));
                    ui.horizontal(|ui| {
                        if step_button(ui, "−").clicked() {
                            a.zoom = ((a.zoom - 0.1) * 10.0).round() / 10.0;
                        }
                        ui.label(RichText::new(format!("{:.0}%", a.zoom * 100.0)).font(theme::mono(theme::text_size::BODY)));
                        if step_button(ui, "+").clicked() {
                            a.zoom = ((a.zoom + 0.1) * 10.0).round() / 10.0;
                        }
                        if (a.zoom - 1.0).abs() > 0.001 && ui.link("100%").clicked() {
                            a.zoom = 1.0;
                        }
                    });
                    ui.end_row();
                });
                ui.label(RichText::new(t!("settings-zoom-hint")).small().color(p.weak));

                section(ui, &p, &t!("preview-section"));
                preview(ui, &p);

                ui.add_space(gap::BEFORE_BUTTONS);
                ui.horizontal(|ui| {
                    if ui.button(t!("settings-reset")).clicked() {
                        a = Appearance::default();
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::primary_button(ui, true, t!("button-done")).clicked() {
                            done = true;
                        }
                    });
                });
            });
        if done {
            self.show_settings = false;
        }
        self.set_appearance(a);
        if lang != self.store.language {
            self.handle(Action::SetLanguage(lang));
        }
        if let Some(act) = action {
            self.handle(act);
        }
    }

    /// "Theme" window: palette (dropdown) and light/dark variant; applied immediately.
    /// Custom themes are files in the themes folder: open it, reload it, or start from a copy of the current theme.
    fn theme_window(&mut self, ctx: &egui::Context) {
        if !self.show_theme {
            return;
        }
        let p = pal(ctx);
        let mut dark = self.store.dark_theme;
        let mut theme = self.store.theme.clone();
        let mut action = None;
        let mut done = false;
        egui::Window::new(t!("theme-window-title"))
            .id(Id::unique("theme-window"))
            .title_bar(false)
            .resizable(false)
            .default_width(480.0)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .show(ctx, |ui| {
                if widgets::window_title(ui, t!("theme-window-title")) {
                    done = true;
                }
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.add_space(gap::AFTER_TITLE);
                widgets::form_grid("theme-grid").show(ui, |ui| {
                    ui.label(t!("theme-palette"));
                    let shown = match self.themes.find(&theme) {
                        Some(t) => t.title(),
                        None => t!("theme-missing", name = theme.as_str()),
                    };
                    widgets::combo("theme-palette").selected_text(shown).width(230.0).show_ui(ui, |ui| {
                        for t in self.themes.list() {
                            let item = ui.selectable_value(&mut theme, t.name.clone(), t.title());
                            if let Some(path) = &t.path {
                                item.on_hover_text(path.display().to_string());
                            }
                        }
                    });
                    ui.end_row();
                    ui.label(t!("theme-variant"));
                    ui.horizontal(|ui| {
                        let info = self.themes.get(&theme);
                        let title = |base: &str, flavor: &Option<String>| match flavor {
                            Some(f) => format!("{base} ({f})"),
                            None => base.to_string(),
                        };
                        widgets::radio_value(ui, &mut dark, false, title(&t!("theme-light"), &info.light_label));
                        widgets::radio_value(ui, &mut dark, true, title(&t!("theme-dark"), &info.dark_label));
                    });
                    ui.end_row();
                    ui.label(t!("theme-custom"));
                    ui.horizontal(|ui| {
                        let dir = theme_file::user_dir().map(|d| d.display().to_string()).unwrap_or_default();
                        let buttons = [
                            (t!("theme-folder"), t!("theme-folder-tip", dir = dir.as_str()), Action::OpenThemeDir),
                            (t!("theme-reload"), t!("theme-reload-tip"), Action::ReloadThemes),
                            (t!("theme-copy"), t!("theme-copy-tip"), Action::CopyTheme),
                        ];
                        for (label, tip, act) in buttons {
                            if ui.button(label).on_hover_text(tip).clicked() {
                                action = Some(act);
                            }
                        }
                    });
                    ui.end_row();
                });

                if !self.themes.problems.is_empty() {
                    section(ui, &p, &t!("theme-problems"));
                    egui::ScrollArea::vertical().max_height(120.0).show(ui, |ui| {
                        for msg in &self.themes.problems {
                            ui.label(RichText::new(msg).color(p.red).small());
                        }
                    });
                }

                section(ui, &p, &t!("preview-section"));
                preview(ui, &p);

                ui.add_space(gap::BEFORE_BUTTONS);
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::primary_button(ui, true, t!("button-done")).clicked() {
                            done = true;
                        }
                    });
                });
            });
        if done {
            self.show_theme = false;
        }
        if dark != self.store.dark_theme {
            self.handle(Action::SetDarkTheme(dark));
        }
        if theme != self.store.theme {
            self.handle(Action::SetTheme(theme));
        }
        if let Some(a) = action {
            self.handle(a);
        }
    }
}

/// Language name in the list; for an incomplete translation, how many lines are already translated.
fn language_title(l: &crate::i18n::Language) -> String {
    if l.coverage < 1.0 {
        t!("settings-language-coverage", language = l.name.as_str(), percent = (l.coverage * 100.0).floor() as u32)
    } else {
        l.name.clone()
    }
}

/// Interface and highlighted-SQL sample in the current fonts and colors.
fn preview(ui: &mut Ui, p: &theme::Palette) {
    egui::Frame::new().fill(p.editor).stroke(Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(10).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(t!("preview-ui-sample")).font(theme::ui_font(theme::text_size::BODY)));
        ui.add_space(4.0);
        let sample = t!("preview-sql-sample");
        let job = editor::highlight(p, &sample, Dialect::Postgres, theme::mono(theme::text_size::BODY));
        let galley = ui.ctx().fonts_mut(|f| f.layout_job(job));
        ui.label(galley);
    });
}

fn section(ui: &mut Ui, p: &theme::Palette, title: &str) {
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).strong());
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 12.0), Sense::hover());
        ui.painter().hline(r.x_range(), r.center().y, Stroke::new(1.0, p.border));
    });
}

/// Font name to display: the built-in one is stored in settings under the constant name `BUILTIN_FONT`,
/// but labeled in the interface language.
fn font_title(name: &str) -> String {
    if name == theme::BUILTIN_FONT { t!("font-builtin") } else { name.to_string() }
}

/// What to show in the closed font list: the selected font or "Auto (which one is used)".
fn font_shown(value: &str, used: &str) -> String {
    if value.is_empty() { t!("font-auto-used", font = font_title(used)) } else { font_title(value) }
}

fn font_combo(ui: &mut Ui, id: &str, value: &mut String, available: &[&str], used: &str) {
    widgets::combo(id).selected_text(font_shown(value, used)).width(230.0).show_ui(ui, |ui| {
        ui.selectable_value(value, String::new(), t!("font-auto"));
        for f in available {
            ui.selectable_value(value, f.to_string(), *f);
        }
        ui.selectable_value(value, theme::BUILTIN_FONT.to_string(), t!("font-builtin"));
    });
}

fn code_font_combo(ui: &mut Ui, value: &mut String, used: &str) {
    widgets::combo("set-code-font").selected_text(font_shown(value, used)).width(230.0).show_ui(ui, |ui| {
        ui.selectable_value(value, String::new(), t!("font-auto"));
        ui.label(RichText::new(t!("font-monospace")).small().color(pal(ui.ctx()).weak));
        for f in theme::available_code_fonts() {
            ui.selectable_value(value, f.to_string(), *f);
        }
        ui.selectable_value(value, theme::BUILTIN_FONT.to_string(), t!("font-builtin"));
        ui.separator();
        ui.label(RichText::new(t!("font-proportional")).small().color(pal(ui.ctx()).weak));
        for f in theme::available_ui_fonts() {
            ui.selectable_value(value, f.to_string(), *f);
        }
    });
}

/// "−" / "+" step button next to a value: square, one for all such rows.
fn step_button(ui: &mut Ui, text: &str) -> egui::Response {
    let side = theme::us(24.0).max(24.0);
    ui.add(egui::Button::new(text).min_size(vec2(side, side)))
}

fn size_row(ui: &mut Ui, v: &mut f32, range: std::ops::RangeInclusive<f32>, default: f32) {
    ui.horizontal(|ui| {
        if step_button(ui, "−").clicked() {
            *v = (*v - 1.0).round();
        }
        ui.add(egui::Slider::new(v, range).step_by(0.5).fixed_decimals(1));
        if step_button(ui, "+").clicked() {
            *v = (*v + 1.0).round();
        }
        if (*v - default).abs() > 0.01 && ui.link(t!("size-default")).clicked() {
            *v = default;
        }
    });
}

fn first_line(s: &str) -> String {
    let l = s.lines().next().unwrap_or("");
    if l.chars().count() > 140 { format!("{}…", l.chars().take(140).collect::<String>()) } else { l.to_string() }
}
