//! Connection creation/editing dialog: the "General", "Options" and "SSH/SSL" tabs
//! and the nested SSH configuration window (shared by all connections).

use super::icons::{self, Icon};
use super::theme;
use super::widgets::{self, form_grid, gap, keys};
use crate::config::{self, ConnColor, ConnectionConfig, DriverKind, SchemaSwitch, SessionMode, SshAuth, SshConfig, SslMode, TxMode};
use crate::db::{self, ConnectSpec};
use egui::{DragValue, Id, Modal, RichText, TextEdit, Ui, UiBuilder};
use std::collections::HashSet;
use std::sync::mpsc::{Receiver, channel};

/// Time zones for quick selection; any other may be entered.
const TIME_ZONES: [&str; 16] = [
    "UTC",
    "Europe/Kaliningrad",
    "Europe/Moscow",
    "Europe/Samara",
    "Asia/Yekaterinburg",
    "Asia/Omsk",
    "Asia/Almaty",
    "Asia/Tashkent",
    "Asia/Novosibirsk",
    "Asia/Krasnoyarsk",
    "Asia/Irkutsk",
    "Asia/Vladivostok",
    "Europe/London",
    "Europe/Berlin",
    "America/New_York",
    "Asia/Shanghai",
];

#[derive(Clone, Copy, PartialEq)]
enum Page {
    General,
    Options,
    SshSsl,
}

pub struct ConnDialog {
    pub cfg: ConnectionConfig,
    pub is_new: bool,
    /// The dialog creates a copy of this connection: the new one will appear in the list right after it
    pub copy_of: Option<db::ConnId>,
    /// SSH configurations (shared by all connections), edited right from here
    ssh: Vec<SshConfig>,
    /// The list of SSH configurations was changed: on save it will replace the previous one
    ssh_dirty: bool,
    /// Configurations used by other connections: they cannot be deleted
    ssh_used: HashSet<u64>,
    ssh_edit: Option<SshEditor>,
    page: Page,
    test: Option<Receiver<Result<String, String>>>,
    test_result: Option<Result<String, String>>,
    error: Option<String>,
    /// Focus the first field on open (once)
    focus: bool,
    /// Connection string (URL): mirrors the settings while the field is not focused
    url: String,
    /// Why the entered URL could not be parsed
    url_error: Option<String>,
    /// The URL field was focused in the previous frame: do not overwrite its text
    url_focused: bool,
    /// Existing connection folders, for selection
    folders: Vec<String>,
}

// the value lives for one frame, so boxing the large variant is pointless
#[allow(clippy::large_enum_variant)]
pub enum DialogResult {
    Open,
    /// Save the connection; `Some` is the new list of SSH configurations
    Save(ConnectionConfig, Option<Vec<SshConfig>>),
    Cancel,
}

/// SSH configuration editing window.
struct SshEditor {
    cfg: SshConfig,
    is_new: bool,
    test: Option<Receiver<Result<String, String>>>,
    test_result: Option<Result<String, String>>,
    error: Option<String>,
    focus: bool,
}

enum SshOutcome {
    Save(SshConfig),
    Delete(u64),
    Cancel,
}

impl SshEditor {
    fn new(cfg: SshConfig, is_new: bool) -> Self {
        Self { cfg, is_new, test: None, test_result: None, error: None, focus: true }
    }

    fn validate(&self) -> Result<(), String> {
        let c = &self.cfg;
        if c.host.trim().is_empty() {
            return Err(t!("conn-need-host"));
        }
        if c.user.trim().is_empty() {
            return Err(t!("conn-need-user"));
        }
        Ok(())
    }

    fn show(&mut self, ctx: &egui::Context, used: bool) -> Option<SshOutcome> {
        if let Some(rx) = &self.test
            && let Ok(r) = rx.try_recv()
        {
            self.test_result = Some(r);
            self.test = None;
        }
        let p = theme::pal(ctx);
        let mut out = None;
        // before the window: `should_close` consumes Esc, and after it the press is no longer visible
        let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let resp = Modal::new(Id::unique("ssh-config")).show(ctx, |ui| {
            ui.set_width(480.0);
            widgets::dialog_title(ui, if self.is_new { t!("ssh-dialog-new") } else { t!("ssh-dialog-edit") });
            ui.add_space(gap::AFTER_TITLE);
            // the window keeps the height of the tallest sign-in method: switching methods does not change its size
            let form_h = tallest_variant(ui, "ssh-form-size", SshAuth::ALL, |ui, auth| {
                let mut probe = self.cfg.clone();
                probe.auth = *auth;
                ssh_form(ui, &p, &mut probe, &mut false);
            });
            fill_to(ui, form_h, |ui| ssh_form(ui, &p, &mut self.cfg, &mut self.focus));
            status_slot(ui, &p, self.error.as_deref(), self.test.is_some(), &self.test_result);
            let save_key = ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter));
            ui.horizontal(|ui| {
                if ui.add_enabled(self.test.is_none(), egui::Button::new(t!("ssh-test"))).clicked() {
                    match self.validate() {
                        Ok(()) => {
                            self.error = None;
                            self.test_result = None;
                            let (tx, rx) = channel();
                            let cfg = self.cfg.clone();
                            let ctx = ui.ctx().clone();
                            std::thread::spawn(move || {
                                let secret = (!cfg.secret.is_empty()).then(|| cfg.secret.clone());
                                let _ = tx.send(crate::db::ssh::test(&cfg, secret));
                                ctx.request_repaint();
                            });
                            self.test = Some(rx);
                        }
                        Err(e) => self.error = Some(e),
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::primary_button(ui, true, t!("button-save")).on_hover_text(keys::RUN).clicked() || save_key {
                        match self.validate() {
                            Ok(()) => out = Some(SshOutcome::Save(self.cfg.clone())),
                            Err(e) => self.error = Some(e),
                        }
                    }
                    if ui.button(t!("button-cancel")).clicked() {
                        out = Some(SshOutcome::Cancel);
                    }
                    if !self.is_new {
                        let del = widgets::danger_button(ui, !used, t!("ssh-delete"));
                        if del.on_disabled_hover_text(t!("ssh-delete-used")).clicked() {
                            out = Some(SshOutcome::Delete(self.cfg.id));
                        }
                    }
                });
            });
        });
        if out.is_none() && esc && resp.should_close() {
            out = Some(SshOutcome::Cancel);
        }
        out
    }
}

impl ConnDialog {
    pub fn new(cfg: ConnectionConfig, is_new: bool) -> Self {
        Self {
            cfg,
            is_new,
            copy_of: None,
            ssh: Vec::new(),
            ssh_dirty: false,
            ssh_used: HashSet::new(),
            ssh_edit: None,
            page: Page::General,
            test: None,
            test_result: None,
            error: None,
            focus: true,
            url: String::new(),
            url_error: None,
            url_focused: false,
            folders: Vec::new(),
        }
    }

    /// Folders that connections already have: offered by the drop-down list.
    pub fn with_folders(mut self, folders: Vec<String>) -> Self {
        self.folders = folders;
        self
    }

    /// SSH configurations for selection and editing; `used` are those in use by other connections.
    pub fn with_ssh(mut self, list: Vec<SshConfig>, used: HashSet<u64>) -> Self {
        self.ssh = list;
        self.ssh_used = used;
        self
    }

    /// Debug: open the requested tab immediately (`ROWJOIN_OPEN_CONNECTION`).
    #[cfg(debug_assertions)]
    pub fn debug_page(mut self, page: &str) -> Self {
        self.page = match page {
            "options" => Page::Options,
            "ssh" | "ssh-edit" => Page::SshSsl,
            _ => Page::General,
        };
        if page == "ssh-edit" {
            self.ssh_edit = self.ssh.first().cloned().map(|s| SshEditor::new(s, false));
        }
        self
    }

    fn validate(&mut self) -> Result<(), String> {
        let c = &mut self.cfg;
        c.folder = c.folder.trim().to_string();
        match c.driver {
            DriverKind::Sqlite => {
                if c.path.trim().is_empty() {
                    return Err(t!("conn-need-sqlite-file"));
                }
            }
            _ => {
                if c.host.trim().is_empty() {
                    return Err(t!("conn-need-host"));
                }
                if c.user.trim().is_empty() {
                    return Err(t!("conn-need-user"));
                }
                if c.ssh.enabled && !c.ssh.config.is_some_and(|id| self.ssh.iter().any(|s| s.id == id)) {
                    self.page = Page::SshSsl;
                    return Err(t!("conn-need-ssh-config"));
                }
            }
        }
        if c.name.trim().is_empty() {
            c.name = match c.driver {
                DriverKind::Sqlite => ConnectionConfig::sqlite(0, &c.path).name,
                _ if c.database.is_empty() => c.host.clone(),
                _ => format!("{} @ {}", c.database, c.host),
            };
        }
        Ok(())
    }

    /// What a connection test needs: the settings, the SSH configuration and the entered passwords.
    fn test_spec(&self) -> ConnectSpec {
        let mut spec = ConnectSpec::new(self.cfg.clone(), self.cfg.password.clone());
        if self.cfg.uses_ssh()
            && let Some(ssh) = self.cfg.ssh.config.and_then(|id| self.ssh.iter().find(|s| s.id == id))
        {
            spec.ssh_secret = (!ssh.secret.is_empty()).then(|| ssh.secret.clone());
            spec.ssh = Some(ssh.clone());
        }
        spec.key_password = self.cfg.tls.key_password.clone();
        spec
    }

    pub fn show(&mut self, ctx: &egui::Context) -> DialogResult {
        if let Some(rx) = &self.test
            && let Ok(r) = rx.try_recv()
        {
            self.test_result = Some(r);
            self.test = None;
        }
        let p = theme::pal(ctx);
        let mut result = DialogResult::Open;
        // before the window: `should_close` consumes Esc, and after it the press is no longer visible
        let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let resp = Modal::new(Id::unique("conn-dialog")).show(ctx, |ui| {
            ui.set_width(480.0);
            widgets::dialog_title(ui, if self.is_new { t!("conn-dialog-new") } else { t!("conn-dialog-edit") });
            ui.add_space(gap::AFTER_TITLE);
            let sqlite = self.cfg.driver == DriverKind::Sqlite;
            if sqlite && self.page == Page::SshSsl {
                self.page = Page::General;
            }
            let mut pages = vec![(Page::General, t!("conn-page-general")), (Page::Options, t!("conn-page-options"))];
            if !sqlite {
                pages.push((Page::SshSsl, t!("conn-page-ssh-ssl")));
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for (page, label) in &pages {
                    if super::tabs::pill_tab(ui, &p, None, label, self.page == *page).clicked() {
                        self.page = *page;
                    }
                }
            });
            ui.add_space(gap::GROUP);
            // the window keeps the height of the tallest tab: switching tabs does not change its size;
            // the visible tab, not the invisible measurement, puts focus in the first field
            let focus = std::mem::take(&mut self.focus);
            let body_h = tallest_variant(ui, "conn-page-size", pages.iter().map(|(page, _)| *page), |ui, page| self.page_ui(ui, &p, *page));
            self.focus = focus;
            fill_to(ui, body_h, |ui| self.page_ui(ui, &p, self.page));

            let tested = self.test_result.clone().map(|r| r.map(|v| t!("conn-test-ok", version = v)));
            status_slot(ui, &p, self.error.as_deref().or(self.url_error.as_deref()), self.test.is_some(), &tested);
            // form: the main action is Ctrl+Enter, Enter is left to the fields; while the SSH window is open, it is the main one
            let save_key = self.ssh_edit.is_none() && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter));
            ui.horizontal(|ui| {
                if ui.add_enabled(self.test.is_none(), egui::Button::new(t!("conn-test"))).clicked() {
                    match self.validate() {
                        Ok(()) => {
                            self.error = None;
                            self.test_result = None;
                            let (tx, rx) = channel();
                            let spec = self.test_spec();
                            let ctx = ui.ctx().clone();
                            std::thread::spawn(move || {
                                let _ = tx.send(db::test_connection(&spec));
                                ctx.request_repaint();
                            });
                            self.test = Some(rx);
                        }
                        Err(e) => self.error = Some(e),
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::primary_button(ui, true, t!("button-save")).on_hover_text(keys::RUN).clicked() || save_key {
                        match self.validate() {
                            Ok(()) => result = DialogResult::Save(self.cfg.clone(), self.ssh_dirty.then(|| self.ssh.clone())),
                            Err(e) => self.error = Some(e),
                        }
                    }
                    if ui.button(t!("button-cancel")).clicked() {
                        result = DialogResult::Cancel;
                    }
                });
            });
        });

        if let Some(ed) = &mut self.ssh_edit {
            let used = self.ssh_used.contains(&ed.cfg.id);
            match ed.show(ctx, used) {
                None => {}
                Some(SshOutcome::Cancel) => self.ssh_edit = None,
                Some(SshOutcome::Save(s)) => {
                    self.cfg.ssh.config = Some(s.id);
                    self.cfg.ssh.enabled = true;
                    match self.ssh.iter_mut().find(|x| x.id == s.id) {
                        Some(x) => *x = s,
                        None => self.ssh.push(s),
                    }
                    self.ssh_dirty = true;
                    self.ssh_edit = None;
                }
                Some(SshOutcome::Delete(id)) => {
                    self.ssh.retain(|x| x.id != id);
                    if self.cfg.ssh.config == Some(id) {
                        self.cfg.ssh.config = self.ssh.first().map(|s| s.id);
                    }
                    self.ssh_dirty = true;
                    self.ssh_edit = None;
                }
            }
        } else if matches!(result, DialogResult::Open) && esc && resp.should_close() {
            result = DialogResult::Cancel;
        }
        result
    }

    fn page_ui(&mut self, ui: &mut Ui, p: &theme::Palette, page: Page) {
        match page {
            Page::General => self.general_page(ui, p),
            Page::Options => self.options_page(ui, p),
            Page::SshSsl => self.ssh_ssl_page(ui, p),
        }
    }

    fn general_page(&mut self, ui: &mut Ui, p: &theme::Palette) {
        let field_w = field_width(ui);
        // while the URL is not being edited, it mirrors the form fields; the invisible tab measurement does not touch it
        let visible = ui.is_visible();
        if visible && !self.url_focused {
            self.url = self.cfg.url();
        }
        let c = &mut self.cfg;
        let folders = &self.folders;
        let (url, url_error, url_focused) = (&mut self.url, &mut self.url_error, &mut self.url_focused);
        form_grid("conn-grid").show(ui, |ui| {
            ui.label(t!("conn-field-driver"));
            let before = c.driver;
            widgets::combo("conn-driver").selected_text(c.driver.label()).width(field_w).show_ui(ui, |ui| {
                for d in DriverKind::ALL {
                    ui.selectable_value(&mut c.driver, d, d.label());
                }
            });
            if before != c.driver {
                if c.port == before.default_port() || c.port == 0 {
                    c.port = c.driver.default_port();
                }
                let fresh = ConnectionConfig::new(0, c.driver);
                if c.user.is_empty() || c.user == ConnectionConfig::new(0, before).user {
                    c.user = fresh.user;
                }
            }
            ui.end_row();

            ui.label(t!("conn-field-name"));
            let name = ui.add(TextEdit::singleline(&mut c.name).hint_text(t!("conn-field-name-hint")).desired_width(field_w));
            if std::mem::take(&mut self.focus) {
                name.request_focus();
            }
            ui.end_row();

            ui.label(t!("conn-field-folder"));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                ui.add(TextEdit::singleline(&mut c.folder).hint_text(t!("conn-field-folder-hint")).desired_width(width_before_icons(ui, field_w, 1)));
                let pick = icons::button_ex(ui, Icon::ChevronDown, !folders.is_empty(), None, &t!("conn-field-folder-pick"));
                egui::Popup::menu(&pick).show(|ui| {
                    for f in folders {
                        if ui.selectable_label(c.folder == *f, f).clicked() {
                            c.folder = f.clone();
                        }
                    }
                });
            });
            ui.end_row();

            ui.label(t!("conn-field-color"));
            ui.horizontal(|ui| {
                for col in ConnColor::ALL {
                    let (r, resp) = ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::click());
                    let fill = p.swatch(col);
                    if col == ConnColor::None {
                        ui.painter().circle_stroke(r.center(), 7.5, egui::Stroke::new(1.5, fill));
                        ui.painter()
                            .line_segment([r.center() + egui::vec2(-5.0, 5.0), r.center() + egui::vec2(5.0, -5.0)], egui::Stroke::new(1.5, fill));
                    } else {
                        ui.painter().circle_filled(r.center(), 8.0, fill);
                    }
                    if c.color == col {
                        ui.painter().circle_stroke(r.center(), 10.5, egui::Stroke::new(1.5, p.text));
                    }
                    if resp.on_hover_text(col.label()).clicked() {
                        c.color = col;
                    }
                }
            });
            ui.end_row();

            if c.driver == DriverKind::Sqlite {
                ui.label(t!("conn-field-file"));
                file_field(ui, &mut c.path, field_w, &t!("conn-field-file-hint"), &[("SQLite", &["db", "sqlite", "sqlite3", "db3"])]);
                ui.end_row();
                ui.label("");
                ui.label(RichText::new(t!("conn-file-created")).small().color(p.weak));
                ui.end_row();
            } else {
                ui.label(t!("conn-field-host"));
                ui.horizontal(|ui| {
                    ui.add(TextEdit::singleline(&mut c.host).desired_width(field_w - theme::us(92.0)));
                    ui.label(t!("conn-field-port"));
                    ui.add(DragValue::new(&mut c.port).range(1..=65535));
                });
                ui.end_row();

                ui.label(t!("conn-field-database"));
                let hint = if c.driver == DriverKind::Postgres { "postgres".to_string() } else { t!("conn-optional") };
                ui.add(TextEdit::singleline(&mut c.database).hint_text(hint).desired_width(field_w));
                ui.end_row();

                ui.label(t!("conn-field-user"));
                ui.add(TextEdit::singleline(&mut c.user).desired_width(field_w));
                ui.end_row();

                ui.label(t!("conn-field-password"));
                ui.add(TextEdit::singleline(&mut c.password).password(true).desired_width(field_w));
                ui.end_row();

                ui.label("");
                save_secret_check(ui, &mut c.save_password, t!("conn-save-password"));
                ui.end_row();
            }

            // connection string: a pasted URL is spread over the fields, editing the fields changes the URL
            ui.label("URL");
            let hint = match c.driver {
                DriverKind::Sqlite => "sqlite:C:/data/app.db",
                DriverKind::MySql => "mysql://user@host:3306/db",
                DriverKind::Postgres => "postgresql://user@host:5432/db",
            };
            let r = ui.add(TextEdit::singleline(url).hint_text(hint).desired_width(field_w)).on_hover_text(t!("conn-field-url-tip"));
            if r.changed() {
                let mut next = c.clone();
                match next.apply_url(url) {
                    Ok(()) => {
                        *c = next;
                        *url_error = None;
                    }
                    Err(e) => *url_error = Some(e),
                }
            }
            if visible {
                *url_focused = r.has_focus();
                if r.lost_focus() {
                    *url_error = None;
                }
            }
            ui.end_row();
        });
    }

    fn options_page(&mut self, ui: &mut Ui, p: &theme::Palette) {
        let field_w = field_width(ui);
        let sqlite = self.cfg.driver == DriverKind::Sqlite;
        let in_memory = self.cfg.in_memory();
        let o = &mut self.cfg.options;
        form_grid("conn-options").show(ui, |ui| {
            ui.label("");
            widgets::checkbox(ui, &mut o.read_only, t!("conn-opt-read-only")).on_hover_text(t!("conn-opt-read-only-tip"));
            ui.end_row();

            ui.label(t!("conn-opt-tx"));
            widgets::combo("conn-tx")
                .selected_text(o.tx.label())
                .width(field_w)
                .show_ui(ui, |ui| {
                    for m in TxMode::ALL {
                        ui.selectable_value(&mut o.tx, m, m.label());
                    }
                })
                .response
                .on_hover_text(t!("conn-opt-tx-tip"));
            ui.end_row();

            ui.label(t!("conn-opt-switch"));
            ui.add_enabled_ui(!sqlite, |ui| {
                widgets::combo("conn-switch")
                    .selected_text(o.switch_schema.label())
                    .width(field_w)
                    .show_ui(ui, |ui| {
                        for m in SchemaSwitch::ALL {
                            ui.selectable_value(&mut o.switch_schema, m, m.label());
                        }
                    })
                    .response
                    .on_hover_text(t!("conn-opt-switch-tip"))
                    .on_disabled_hover_text(t!("conn-opt-not-sqlite"));
            });
            ui.end_row();

            ui.label(t!("conn-opt-time-zone"));
            ui.add_enabled_ui(!sqlite, |ui| {
                ui.horizontal(|ui| {
                    ui.add(
                        TextEdit::singleline(&mut o.time_zone)
                            .hint_text(t!("conn-opt-time-zone-hint"))
                            .desired_width(width_before_icons(ui, field_w, 1)),
                    )
                    .on_hover_text(t!("conn-opt-time-zone-tip"))
                    .on_disabled_hover_text(t!("conn-opt-not-sqlite"));
                    let resp = icons::button(ui, Icon::ChevronDown, &t!("conn-opt-time-zone-pick"));
                    egui::Popup::menu(&resp).show(|ui| {
                        if ui.button(t!("conn-opt-time-zone-server")).clicked() {
                            o.time_zone.clear();
                            ui.close();
                        }
                        let local = chrono::Local::now().format("%:z").to_string();
                        if ui.button(t!("conn-opt-time-zone-local", offset = local.as_str())).clicked() {
                            o.time_zone = local;
                            ui.close();
                        }
                        ui.separator();
                        for z in TIME_ZONES {
                            if ui.selectable_label(o.time_zone == z, z).clicked() {
                                o.time_zone = z.to_string();
                                ui.close();
                            }
                        }
                    });
                });
            });
            ui.end_row();

            ui.label("");
            ui.add_enabled_ui(!sqlite, |ui| {
                ui.horizontal(|ui| {
                    widgets::checkbox(ui, &mut o.keep_alive, t!("conn-opt-keep-alive")).on_disabled_hover_text(t!("conn-opt-not-sqlite"));
                    ui.add_enabled(o.keep_alive, DragValue::new(&mut o.keep_alive_secs).range(5..=3600));
                    ui.label(t!("conn-opt-seconds"));
                });
            });
            ui.end_row();

            ui.label("");
            ui.horizontal(|ui| {
                widgets::checkbox(ui, &mut o.auto_disconnect, t!("conn-opt-auto-disconnect")).on_hover_text(t!("conn-opt-auto-disconnect-tip"));
                ui.add_enabled(o.auto_disconnect, DragValue::new(&mut o.auto_disconnect_secs).range(10..=86400));
                ui.label(t!("conn-opt-seconds"));
            });
            ui.end_row();

            ui.label(t!("conn-opt-sessions"));
            ui.horizontal(|ui| {
                ui.add_enabled_ui(!in_memory, |ui| {
                    widgets::combo("conn-sessions")
                        .selected_text(o.sessions.label())
                        .width(field_w - theme::us(30.0))
                        .show_ui(ui, |ui| {
                            for m in SessionMode::ALL {
                                ui.selectable_value(&mut o.sessions, m, m.label());
                            }
                        })
                        .response
                        .on_disabled_hover_text(t!("conn-opt-sessions-memory"));
                });
                ui.label(RichText::new("?").strong().color(p.weak)).on_hover_text(t!("conn-opt-sessions-tip"));
            });
            ui.end_row();

            ui.label(t!("conn-opt-startup"));
            ui.add(
                TextEdit::multiline(&mut o.startup_script)
                    .code_editor()
                    .font(egui::TextStyle::Monospace)
                    .hint_text(t!("conn-opt-startup-hint"))
                    .desired_rows(4)
                    .desired_width(field_w),
            )
            .on_hover_text(t!("conn-opt-startup-tip"));
            ui.end_row();
        });
    }

    fn ssh_ssl_page(&mut self, ui: &mut Ui, p: &theme::Palette) {
        let field_w = field_width(ui);
        let mut open_editor = None;
        let mysql = self.cfg.driver == DriverKind::MySql;
        // one grid for both sections: SSH and SSL labels in one column
        form_grid("conn-ssh-ssl").show(ui, |ui| {
            let c = &mut self.cfg;
            ui.label(RichText::new(t!("conn-ssh-section")).strong());
            if widgets::checkbox(ui, &mut c.ssh.enabled, t!("conn-ssh-use")).changed() && c.ssh.enabled && c.ssh.config.is_none() {
                c.ssh.config = self.ssh.first().map(|s| s.id);
                if c.ssh.config.is_none() {
                    open_editor = Some(SshEditor::new(new_ssh(&self.ssh), true));
                }
            }
            ui.end_row();

            ui.label(t!("conn-ssh-config"));
            ui.add_enabled_ui(c.ssh.enabled, |ui| {
                ui.horizontal(|ui| {
                    let current = c.ssh.config.and_then(|id| self.ssh.iter().find(|s| s.id == id));
                    let text = current.map(SshConfig::label).unwrap_or_else(|| t!("conn-ssh-none"));
                    widgets::combo("conn-ssh-config").selected_text(text).width(width_before_icons(ui, field_w, 3)).show_ui(ui, |ui| {
                        for s in &self.ssh {
                            ui.selectable_value(&mut c.ssh.config, Some(s.id), s.label());
                        }
                    });
                    if icons::button_ex(ui, Icon::Edit, current.is_some(), None, &t!("conn-ssh-edit")).clicked()
                        && let Some(s) = current
                    {
                        open_editor = Some(SshEditor::new(s.clone(), false));
                    }
                    if icons::button(ui, Icon::Plus, &t!("conn-ssh-new")).clicked() {
                        open_editor = Some(SshEditor::new(new_ssh(&self.ssh), true));
                    }
                    if icons::button_ex(ui, Icon::Copy, current.is_some(), None, &t!("conn-ssh-copy")).clicked()
                        && let Some(s) = current
                    {
                        let mut copy = s.clone();
                        copy.id = config::next_ssh_id(&self.ssh);
                        copy.secret_id.clear();
                        open_editor = Some(SshEditor::new(copy, true));
                    }
                });
            });
            ui.end_row();

            ui.label(t!("conn-ssh-local-port"));
            ui.add_enabled_ui(c.ssh.enabled, |ui| {
                ui.add(
                    DragValue::new(&mut c.ssh.local_port)
                        .range(0..=65535)
                        .custom_formatter(|v, _| if v == 0.0 { t!("conn-ssh-port-auto") } else { format!("{v}") })
                        .custom_parser(|s| if s.trim().is_empty() || s.trim().starts_with('<') { Some(0.0) } else { s.trim().parse().ok() }),
                )
                .on_hover_text(t!("conn-ssh-local-port-tip"));
            });
            ui.end_row();

            // the gap between sections is inside the cells of the first SSL row (add_space directly in a grid is not allowed,
            // and an empty grid row ends up above the group indent)
            let group_cell = |ui: &mut Ui, add: &mut dyn FnMut(&mut Ui)| {
                ui.vertical(|ui| {
                    ui.add_space(gap::GROUP);
                    ui.horizontal(|ui| add(ui));
                });
            };
            group_cell(ui, &mut |ui| {
                ui.label(RichText::new(t!("conn-ssl-section")).strong());
            });
            let mut on = c.ssl != SslMode::Disable;
            let mut changed = false;
            group_cell(ui, &mut |ui| changed = widgets::checkbox(ui, &mut on, t!("conn-ssl-use")).changed());
            if changed {
                c.ssl = if on { SslMode::Prefer } else { SslMode::Disable };
            }
            ui.end_row();

            let on = c.ssl != SslMode::Disable;
            ui.label(t!("conn-ssl-mode"));
            ui.add_enabled_ui(on, |ui| {
                widgets::combo("conn-ssl-mode").selected_text(c.ssl.label()).width(field_w).show_ui(ui, |ui| {
                    for m in SslMode::ENABLED {
                        ui.selectable_value(&mut c.ssl, m, m.label());
                    }
                });
            });
            ui.end_row();

            let verifies = c.ssl.verifies();
            let t = &mut c.tls;
            ui.label(t!("conn-ssl-ca"));
            ui.add_enabled_ui(on, |ui| {
                file_field(ui, &mut t.ca_file, field_w, &t!("conn-ssl-ca-hint"), &[(&t!("conn-ssl-cert-files"), &["pem", "crt", "cer", "der"])])
            });
            ui.end_row();

            ui.label("");
            ui.add_enabled_ui(on && verifies && !mysql, |ui| {
                widgets::checkbox(ui, &mut t.system_roots, t!("conn-ssl-system-roots"))
                    .on_hover_text(t!("conn-ssl-system-roots-tip"))
                    .on_disabled_hover_text(if mysql { t!("conn-ssl-system-roots-mysql") } else { t!("conn-ssl-system-roots-off") });
            });
            ui.end_row();

            ui.label(t!("conn-ssl-client-cert"));
            ui.add_enabled_ui(on, |ui| {
                file_field(
                    ui,
                    &mut t.client_cert,
                    field_w,
                    &t!("conn-optional"),
                    &[(&t!("conn-ssl-cert-files"), &["pem", "crt", "cer", "p12", "pfx"])],
                )
            });
            ui.end_row();

            let pkcs12 = t.is_pkcs12();
            ui.label(t!("conn-ssl-client-key"));
            ui.add_enabled_ui(on && !pkcs12 && !t.client_cert.trim().is_empty(), |ui| {
                file_field(ui, &mut t.client_key, field_w, &t!("conn-ssl-client-key-hint"), &[(&t!("conn-ssl-key-files"), &["pem", "key"])])
            });
            ui.end_row();

            ui.label(t!("conn-ssl-key-password"));
            ui.add_enabled_ui(on && pkcs12, |ui| {
                ui.add(TextEdit::singleline(&mut t.key_password).password(true).desired_width(field_w))
                    .on_disabled_hover_text(t!("conn-ssl-key-password-tip"));
            });
            ui.end_row();

            ui.label("");
            ui.add_enabled_ui(on && pkcs12, |ui| {
                save_secret_check(ui, &mut t.save_key_password, t!("conn-save-password"));
            });
            ui.end_row();
        });
        if let Some(ed) = open_editor {
            self.ssh_edit = Some(ed);
        }
        ui.add_space(6.0);
        let hint = if mysql { t!("conn-ssl-hint-mysql") } else { t!("conn-ssl-hint") };
        ui.add(egui::Label::new(RichText::new(hint).small().color(p.weak)).wrap());
    }
}

/// Field width: everything that remains to the right of the labels.
fn field_width(ui: &Ui) -> f32 {
    (ui.available_width() - widgets::form_label_width() - 12.0).max(theme::us(220.0))
}

/// Width of a field followed in the same row by `n` icon buttons: the row is exactly as wide as the other fields.
fn width_before_icons(ui: &Ui, field_w: f32, n: usize) -> f32 {
    field_w - n as f32 * (icons::BUTTON_WIDTH + ui.spacing().item_spacing.x)
}

/// New SSH configuration: the default key, the current system user.
fn new_ssh(list: &[SshConfig]) -> SshConfig {
    SshConfig {
        id: config::next_ssh_id(list),
        user: std::env::var("USERNAME").or_else(|_| std::env::var("USER")).unwrap_or_default(),
        auth: SshAuth::KeyPair,
        ..Default::default()
    }
}

/// Field with a file path and a "Browse…" button.
fn file_field(ui: &mut Ui, path: &mut String, width: f32, hint: &str, filters: &[(&str, &[&str])]) {
    let browse = t!("conn-browse");
    // the field is exactly what remains after the button: the row is no wider than the other fields and does not stretch the window
    let text_w =
        egui::WidgetText::from(browse.as_str()).into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, egui::TextStyle::Button).size().x;
    let field_w = width - text_w - 2.0 * ui.spacing().button_padding.x - ui.spacing().item_spacing.x;
    ui.horizontal(|ui| {
        ui.add(TextEdit::singleline(path).hint_text(hint).desired_width(field_w));
        if ui.button(browse).clicked() {
            let mut dlg = rfd::FileDialog::new();
            for (name, ext) in filters {
                dlg = dlg.add_filter(*name, ext);
            }
            if let Some(p) = dlg.add_filter(t!("file-filter-all"), &["*"]).pick_file() {
                *path = p.display().to_string();
            }
        }
    });
}

/// The "Save password" checkbox: without a system store it is unavailable, and the password is asked for when connecting.
fn save_secret_check(ui: &mut Ui, value: &mut bool, text: impl Into<egui::WidgetText>) {
    match crate::secrets::status() {
        Ok(()) => {
            widgets::checkbox(ui, value, text).on_hover_text(crate::secrets::store_tip());
        }
        Err(reason) => {
            *value = false;
            ui.add_enabled(false, widgets::Check::new(value, text)).on_disabled_hover_text(t!("secrets-unavailable-tip", reason = reason));
        }
    }
}

/// SSH configuration fields. `focus` focuses the first field (once).
fn ssh_form(ui: &mut Ui, p: &theme::Palette, c: &mut SshConfig, focus: &mut bool) {
    let field_w = field_width(ui);
    form_grid("ssh-grid").show(ui, |ui| {
        ui.label(t!("conn-field-host"));
        ui.horizontal(|ui| {
            let host = ui.add(TextEdit::singleline(&mut c.host).desired_width(field_w - theme::us(92.0)));
            if std::mem::take(focus) {
                host.request_focus();
            }
            ui.label(t!("conn-field-port"));
            ui.add(DragValue::new(&mut c.port).range(1..=65535));
        });
        ui.end_row();

        ui.label(t!("conn-field-user"));
        ui.add(TextEdit::singleline(&mut c.user).desired_width(field_w));
        ui.end_row();

        ui.label(t!("ssh-field-auth"));
        widgets::combo("ssh-auth").selected_text(c.auth.label()).width(field_w).show_ui(ui, |ui| {
            for a in SshAuth::ALL {
                ui.selectable_value(&mut c.auth, a, a.label());
            }
        });
        ui.end_row();

        match c.auth {
            SshAuth::Password => {
                ui.label(t!("conn-field-password"));
                ui.add(TextEdit::singleline(&mut c.secret).password(true).desired_width(field_w));
                ui.end_row();
                ui.label("");
                save_secret_check(ui, &mut c.save_secret, t!("conn-save-password"));
                ui.end_row();
            }
            SshAuth::KeyPair => {
                ui.label(t!("ssh-field-key"));
                file_field(ui, &mut c.key_file, field_w, &crate::db::ssh::default_key_hint(), &[]);
                ui.end_row();
                ui.label(t!("ssh-field-passphrase"));
                ui.add(TextEdit::singleline(&mut c.secret).password(true).hint_text(t!("ssh-passphrase-hint")).desired_width(field_w));
                ui.end_row();
                ui.label("");
                save_secret_check(ui, &mut c.save_secret, t!("ssh-save-passphrase"));
                ui.end_row();
            }
            SshAuth::Agent => {
                ui.label("");
                ui.label(RichText::new(t!("ssh-agent-hint")).small().color(p.weak));
                ui.end_row();
            }
        }
    });
}

/// The height of the tallest content variant (tabs, sign-in methods): each variant is laid out
/// invisibly in place of the content. An invisible `Ui` takes no input, and its elements have their own ids.
fn tallest_variant<T>(ui: &mut Ui, salt: &str, variants: impl IntoIterator<Item = T>, mut draw: impl FnMut(&mut Ui, &T)) -> f32 {
    let rect = ui.available_rect_before_wrap();
    let mut tallest: f32 = 0.0;
    for (i, v) in variants.into_iter().enumerate() {
        let mut probe = ui.new_child(UiBuilder::new().max_rect(rect).invisible().id_salt((salt, i)));
        draw(&mut probe, &v);
        // same as for visible content: from the start to the cursor after the last row
        tallest = tallest.max(probe.cursor().top() - rect.top());
    }
    tallest
}

/// Draws the content and pads with empty space up to `height`.
fn fill_to(ui: &mut Ui, height: f32, draw: impl FnOnce(&mut Ui)) {
    let top = ui.cursor().top();
    draw(ui);
    let used = ui.cursor().top() - top;
    if used < height {
        ui.add_space(height - used);
    }
}

/// The row above the buttons: the form validation error and the result of "Test connection", then a gap before the buttons.
/// Space for one message is always reserved: the buttons do not shift when it appears.
fn status_slot(ui: &mut Ui, p: &theme::Palette, error: Option<&str>, running: bool, result: &Option<Result<String, String>>) {
    ui.add_space(gap::GROUP);
    let line = tallest_variant(ui, "status-size", [()], |ui, _| {
        widgets::status_line(ui, true, "Ag");
    });
    fill_to(ui, line, |ui| {
        if let Some(e) = error {
            widgets::status_line(ui, false, e);
        }
        test_status(ui, p, running, result);
    });
    ui.add_space(gap::BEFORE_BUTTONS);
}

/// Result of the "Test connection" button: a spinner while the test is running, then success or an error.
fn test_status(ui: &mut Ui, p: &theme::Palette, running: bool, result: &Option<Result<String, String>>) {
    match (running, result) {
        (true, _) => {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(12.0).color(p.accent));
                ui.label(RichText::new(t!("conn-testing")).color(p.weak));
            });
        }
        (false, Some(Ok(v))) => {
            widgets::status_line(ui, true, v.clone());
        }
        (false, Some(Err(e))) => {
            widgets::status_line(ui, false, e.clone());
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(shape: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
        match shape {
            egui::Shape::Text(t) => out.push((t.galley.text().to_string(), t.visual_bounding_rect())),
            egui::Shape::Vec(v) => v.iter().for_each(|s| texts(s, out)),
            _ => {}
        }
    }

    /// A window in a headless egui context: where on screen the label `text` is after several frames
    /// (the first frames are spent by egui measuring the window and new grids).
    struct Harness {
        ctx: egui::Context,
        t: f64,
        _scale: std::sync::MutexGuard<'static, ()>,
    }

    impl Harness {
        fn new() -> Self {
            let scale = theme::TEST_SCALE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            Self { ctx: egui::Context::default(), t: 0.0, _scale: scale }
        }

        fn text_top(&mut self, text: &str, mut draw: impl FnMut(&egui::Context)) -> f32 {
            let mut found = Vec::new();
            for _ in 0..4 {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0))),
                    time: Some(self.t),
                    ..Default::default()
                };
                self.t += 0.05;
                let out = self.ctx.run_ui(input, |ui| draw(ui.ctx()));
                found.clear();
                out.shapes.iter().for_each(|s| texts(&s.shape, &mut found));
                out.drop_without_applying_deltas();
            }
            found.into_iter().find(|(t, _)| t == text).map(|(_, r)| r.top()).unwrap_or_else(|| panic!("{text:?} is not on screen"))
        }
    }

    fn same(tops: &[f32]) -> bool {
        tops.iter().all(|y| (y - tops[0]).abs() < 0.5)
    }

    #[test]
    fn switching_tabs_keeps_the_buttons_in_place() {
        let mut h = Harness::new();
        let mut d = ConnDialog::new(ConnectionConfig::new(0, DriverKind::Postgres), true);
        let save = t!("button-save");
        let mut tops = Vec::new();
        for page in [Page::General, Page::Options, Page::SshSsl, Page::General] {
            d.page = page;
            tops.push(h.text_top(&save, |ctx| {
                d.show(ctx);
            }));
        }
        assert!(same(&tops), "buttons shift when switching tabs: {tops:?}");

        // the "Test connection" result appears in the reserved row
        d.test_result = Some(Err("connection refused".into()));
        tops.push(h.text_top(&save, |ctx| {
            d.show(ctx);
        }));
        assert!(same(&tops), "the test message shifts the buttons: {tops:?}");
    }

    #[test]
    fn escape_cancels_the_dialog() {
        let mut h = Harness::new();
        let mut d = ConnDialog::new(ConnectionConfig::new(0, DriverKind::Postgres), true);
        h.text_top(&t!("button-save"), |ctx| {
            d.show(ctx);
        });
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0))),
            time: Some(h.t),
            events: vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let mut result = DialogResult::Open;
        h.ctx.run_ui(input, |ui| result = d.show(ui.ctx())).drop_without_applying_deltas();
        assert!(matches!(result, DialogResult::Cancel));
    }

    #[test]
    fn switching_ssh_auth_keeps_the_buttons_in_place() {
        let mut h = Harness::new();
        let mut ed = SshEditor::new(SshConfig { id: 1, host: "10.0.0.5".into(), user: "admin".into(), ..Default::default() }, false);
        let save = t!("button-save");
        let mut tops = Vec::new();
        for auth in SshAuth::ALL {
            ed.cfg.auth = auth;
            tops.push(h.text_top(&save, |ctx| {
                ed.show(ctx, false);
            }));
        }
        assert!(same(&tops), "buttons shift when the sign-in method changes: {tops:?}");
    }
}
