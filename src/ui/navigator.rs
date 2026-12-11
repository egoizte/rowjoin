//! Database navigator: folders → connections → schemas → tables → columns, indexes, keys, triggers;
//! a schema also has functions and sequences. Data is loaded on expansion.
//! A table, column or function name can be dragged into the SQL editor.

use super::db_badge::{self, DbBadge};
use super::icons::{self, Icon};
use super::theme::{self, Palette, pal};
use crate::app::{
    Action, App, ConnStatus, Loadable, PromptKind, SchemaNode, TableNode, TableView, TreeSel, conn_key, folder_key, schema_key, table_key,
};
use crate::config::{ConnColor, ConnectionConfig, DriverKind};
use crate::db::{ConnId, RoutineKind, SourceOf, TableKind};
use crate::sql::Dialect;
use crate::sqlgen::{self, Template};
use egui::{Align2, Color32, Id, Rect, Response, ScrollArea, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

fn row_h() -> f32 {
    theme::us(24.0).round().max(22.0)
}
const INDENT: f32 = 18.0;

/// What is dragged from the tree into the editor: a name ready for a query.
#[derive(Clone, Debug)]
pub struct TreeDrag(pub String);

/// A connection being dragged into a folder (or out of a folder, onto free tree space).
#[derive(Clone, Copy, Debug)]
pub struct ConnDrag(pub ConnId);

/// Highlight for a row a connection can be dropped onto.
fn drop_highlight(ui: &Ui, p: &Palette, resp: &Response) {
    ui.painter().rect_stroke(resp.rect.shrink2(vec2(4.0, 1.0)), 4.0, Stroke::new(1.5, p.accent), StrokeKind::Inside);
}

/// Database types for the "New ▸ Connection" menu and "New connection" on a folder.
fn driver_items(ui: &mut Ui, actions: &mut Vec<Action>, folder: &str) {
    for (label, driver, mariadb) in [
        ("PostgreSQL", DriverKind::Postgres, false),
        ("MySQL", DriverKind::MySql, false),
        ("MariaDB", DriverKind::MySql, true),
        ("SQLite", DriverKind::Sqlite, false),
    ] {
        if ui.button(label).clicked() {
            actions.push(Action::NewConnectionIn { driver, mariadb, folder: folder.to_string() });
            ui.close();
        }
    }
}

enum RowIcon {
    Icon(Icon, Option<Color32>),
    Badge(DbBadge),
}

struct Row<'a> {
    depth: usize,
    expandable: bool,
    open: bool,
    selected: bool,
    bg: Option<Color32>,
    icon: RowIcon,
    label: &'a str,
    badge: Option<String>,
    weak: bool,
    status: Option<Color32>,
    /// The row can be dragged into the editor
    draggable: bool,
}

impl<'a> Row<'a> {
    fn new(depth: usize, icon: RowIcon, label: &'a str, bg: Option<Color32>) -> Self {
        Self { depth, expandable: false, open: false, selected: false, bg, icon, label, badge: None, weak: false, status: None, draggable: false }
    }
}

/// A tree row. Returns the response and whether the expand arrow was clicked.
fn tree_row(ui: &mut Ui, p: &Palette, row: Row) -> (Response, bool) {
    let w = ui.available_width();
    let sense = if row.draggable { Sense::click_and_drag() } else { Sense::click() };
    let (rect, resp) = ui.allocate_exact_size(vec2(w, row_h()), sense);
    if !ui.is_rect_visible(rect) {
        return (resp, false);
    }
    let painter = ui.painter();
    if let Some(bg) = row.bg {
        painter.rect_filled(rect, 0.0, bg);
    }
    let inner = rect.shrink2(vec2(4.0, 1.0));
    if row.selected {
        painter.rect_filled(inner, 4.0, p.selection);
    } else if resp.hovered() {
        painter.rect_filled(inner, 4.0, p.hover.gamma_multiply(if row.bg.is_some() { 0.6 } else { 1.0 }));
    }
    let cy = rect.center().y;
    let mut x = rect.left() + 6.0 + row.depth as f32 * INDENT;
    let chev = Rect::from_center_size(pos2(x + 8.0, cy), vec2(16.0, 16.0));
    if row.expandable {
        icons::paint(painter, chev.shrink(1.5), if row.open { Icon::ChevronDown } else { Icon::ChevronRight }, p.weak);
    }
    x += 18.0;
    let ir = Rect::from_min_size(pos2(x, cy - 8.0), vec2(16.0, 16.0));
    match row.icon {
        RowIcon::Icon(i, c) => icons::paint(painter, ir, i, c.unwrap_or(i.color(p))),
        RowIcon::Badge(b) => db_badge::paint(painter, ir, b),
    }
    if let Some(sc) = row.status {
        let c = pos2(ir.right() - 1.0, ir.bottom() - 1.0);
        painter.circle_filled(c, 4.0, row.bg.unwrap_or(p.panel));
        painter.circle_filled(c, 2.8, sc);
    }
    x += 22.0;
    let color = if row.weak { p.weak } else { p.text };
    let r = painter.text(pos2(x, cy), Align2::LEFT_CENTER, row.label, theme::ui_font(theme::text_size::BODY), color);
    if let Some(b) = row.badge {
        painter.text(pos2(r.right() + 6.0, cy + 0.5), Align2::LEFT_CENTER, b, theme::ui_font(theme::text_size::CAPTION), p.weak);
    }
    let chev_clicked = row.expandable && resp.clicked() && resp.interact_pointer_pos().is_some_and(|pp| chev.expand(3.0).contains(pp));
    (resp, chev_clicked)
}

/// Start dragging a tree row: `text` goes into the editor.
fn drag_source(resp: &Response, text: impl FnOnce() -> String) {
    if resp.drag_started() {
        egui::DragAndDrop::set_payload(&resp.ctx, TreeDrag(text()));
    }
}

/// Service row: a "Loading…" label or an error.
fn message_row(ui: &mut Ui, p: &Palette, depth: usize, bg: Option<Color32>, text: &str, error: bool, spinner: bool) {
    let w = ui.available_width();
    let galley_w = (w - (30.0 + depth as f32 * INDENT)) / theme::ui_scale();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, row_h()), Sense::hover());
    if let Some(bg) = bg {
        ui.painter().rect_filled(rect, 0.0, bg);
    }
    let x = rect.left() + 30.0 + depth as f32 * INDENT;
    if spinner {
        egui::Spinner::new().size(12.0).color(p.accent).paint_at(ui, Rect::from_center_size(pos2(x + 6.0, rect.center().y), vec2(12.0, 12.0)));
    }
    let first = text.lines().next().unwrap_or("");
    let shown: String = first.chars().take((galley_w / 6.5).max(10.0) as usize).collect();
    ui.painter().text(
        pos2(x + if spinner { 18.0 } else { 0.0 }, rect.center().y),
        Align2::LEFT_CENTER,
        shown,
        theme::ui_font(theme::text_size::COMPACT),
        if error { p.red } else { p.weak },
    );
    if error {
        resp.on_hover_text(text);
    }
}

fn status_color(p: &Palette, st: Option<&ConnStatus>) -> Option<Color32> {
    match st {
        Some(ConnStatus::Connected) => Some(p.green),
        Some(ConnStatus::Connecting) => Some(p.orange),
        Some(ConnStatus::Failed(_)) => Some(p.red),
        _ => None,
    }
}

/// A connection string worth offering as a new connection (rather than random text).
fn looks_like_url(s: &str) -> bool {
    let mut probe = ConnectionConfig::new(0, crate::config::DriverKind::Postgres);
    let t = s.trim();
    !t.contains('\n')
        && t.len() < 2000
        && (t.contains("://") || t.starts_with("jdbc:") || t.starts_with("sqlite:") || t.contains("host="))
        && probe.apply_url(t).is_ok()
}

/// A group of objects (indexes, triggers, functions…) under a table or schema.
struct Group {
    key: String,
    label: String,
    count: usize,
    depth: usize,
    bg: Option<Color32>,
    conn: ConnId,
}

impl App {
    pub fn navigator(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let p = pal(ui.ctx());
        // tools window header
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            // main menu in the top-left corner of the window, above the "New connection…" button
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.add_space(4.0);
            self.main_menu(ui, actions);
            ui.label(egui::RichText::new(t!("nav-title")).font(theme::ui_font(theme::text_size::BODY)).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icons::button(ui, Icon::Collapse, &t!("nav-collapse-all")).clicked() {
                    actions.push(Action::CollapseAll);
                }
            });
        });
        // toolbar
        let sel_conn = self.tree_sel.as_ref().and_then(TreeSel::conn).filter(|c| self.store.conn(*c).is_some());
        let sel_connected =
            sel_conn.and_then(|c| self.rt.get(&c)).is_some_and(|r| matches!(r.status, ConnStatus::Connected | ConnStatus::Connecting));
        let sel_table = match &self.tree_sel {
            Some(TreeSel::Table(c, s, t, k)) => Some((*c, s.clone(), t.clone(), *k)),
            _ => None,
        };
        let sel_schema = match &self.tree_sel {
            Some(TreeSel::Schema(_, s) | TreeSel::Table(_, s, ..) | TreeSel::Column(_, s, ..)) => Some(s.clone()),
            _ => None,
        };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 1.0;
            ui.add_space(4.0);
            // "+" is the "New" menu: a connection of a given type, from a string, an SQLite file, a folder
            let plus = icons::button(ui, Icon::Plus, &t!("nav-new-tip"));
            let corner = plus.rect.right_bottom() + vec2(-3.0, -3.0);
            ui.painter().add(egui::Shape::convex_polygon(vec![corner + vec2(0.0, -4.0), corner, corner + vec2(-4.0, 0.0)], p.weak, Stroke::NONE));
            // debug: ROWJOIN_OPEN_NEW_MENU=1 opens this menu at startup (for screenshots)
            #[cfg(debug_assertions)]
            {
                static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                if std::env::var("ROWJOIN_OPEN_NEW_MENU").is_ok()
                    && ui.ctx().cumulative_pass_nr() > 2
                    && !DONE.swap(true, std::sync::atomic::Ordering::Relaxed)
                {
                    egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&plus));
                }
            }
            egui::Popup::menu(&plus).show(|ui| self.new_menu(ui, actions));
            if icons::button_ex(ui, Icon::Edit, sel_conn.is_some(), None, &t!("nav-connection-properties")).clicked()
                && let Some(c) = sel_conn
            {
                actions.push(Action::EditConnection(c));
            }
            if icons::button_ex(ui, Icon::Refresh, sel_conn.is_some(), None, &t!("action-refresh")).clicked()
                && let Some(c) = sel_conn
            {
                actions.push(Action::Refresh(c));
            }
            if icons::button_ex(ui, Icon::Power, sel_connected, None, &t!("action-disconnect")).clicked()
                && let Some(c) = sel_conn
            {
                actions.push(Action::Disconnect(c));
            }
            icons::separator(ui);
            if icons::button_ex(ui, Icon::Console, sel_conn.is_some(), None, &t!("action-new-console")).clicked() {
                actions.push(Action::NewSqlTab(sel_conn, String::new()));
            }
            if icons::button_ex(ui, Icon::Table, sel_table.is_some(), None, &t!("action-open-table-data")).clicked()
                && let Some((conn, schema, table, kind)) = sel_table.clone()
            {
                actions.push(Action::OpenTable { conn, schema, table, kind, view: TableView::Data });
            }
            if icons::text_button(ui, "DDL", false, sel_table.is_some()).on_hover_text(t!("nav-ddl-tip")).clicked()
                && let Some((conn, schema, table, kind)) = sel_table
            {
                actions.push(Action::OpenTable { conn, schema, table, kind, view: TableView::Ddl });
            }
            if icons::button_ex(ui, Icon::Search, sel_conn.is_some(), None, &t!("nav-find-value-tip")).clicked()
                && let Some(conn) = sel_conn
            {
                actions.push(Action::OpenValueSearch { conn, schema: sel_schema, needle: String::new() });
            }
        });
        // search
        ui.add_space(2.0);
        egui::Frame::new()
            .fill(p.editor)
            .stroke(Stroke::new(1.0, p.border))
            .corner_radius(4.0)
            .inner_margin(egui::Margin::symmetric(6, 2))
            .outer_margin(egui::Margin::symmetric(6, 0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(14.0, 20.0), Sense::hover());
                    icons::paint(ui.painter(), Rect::from_center_size(r.center(), vec2(14.0, 14.0)), Icon::Search, p.weak);
                    ui.add(
                        egui::TextEdit::singleline(&mut self.tree_filter)
                            .hint_text(t!("nav-filter-hint"))
                            .frame(egui::Frame::NONE)
                            .desired_width(f32::INFINITY),
                    );
                });
            });
        ui.add_space(4.0);

        // a connection string from the clipboard (Ctrl+V over the tree) is a new connection
        let over_tree = ui.ui_contains_pointer();
        if over_tree
            && ui.memory(|m| m.focused().is_none())
            && let Some(text) = ui.input(|i| i.events.iter().find_map(|e| if let egui::Event::Paste(t) = e { Some(t.clone()) } else { None }))
            && looks_like_url(&text)
        {
            actions.push(Action::NewConnectionFromUrl(text.trim().to_string()));
        }

        let folders = self.folders();
        if self.store.connections.is_empty() && folders.is_empty() {
            ui.add_space(16.0);
            ui.vertical_centered(|ui| {
                ui.label(egui::RichText::new(t!("nav-no-connections")).color(p.weak));
                if ui.link(t!("nav-create-connection")).clicked() {
                    actions.push(Action::NewConnection);
                }
                ui.label(egui::RichText::new(t!("nav-drop-sqlite")).small().color(p.weak));
                ui.label(egui::RichText::new(t!("nav-paste-url")).small().color(p.weak));
            });
            return;
        }

        let filter = self.tree_filter.trim().to_lowercase();
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            // first folders (alphabetically), then connections without a folder
            for f in &folders {
                if self.folder_node(ui, &p, f, actions) {
                    let mut empty = true;
                    for cfg in self.store.connections.iter().filter(|c| &c.folder == f) {
                        empty = false;
                        self.connection_node(ui, &p, cfg.id, 1, &filter, actions);
                    }
                    if empty {
                        message_row(ui, &p, 1, None, &t!("folder-empty"), false, false);
                    }
                }
            }
            for cfg in self.store.connections.iter().filter(|c| c.folder.is_empty()) {
                self.connection_node(ui, &p, cfg.id, 0, &filter, actions);
            }
            // a connection dropped onto free space under the tree leaves its folder
            let rest = ui.available_rect_before_wrap();
            let bottom = ui.clip_rect().bottom();
            if rest.top() < bottom {
                let zone = ui.interact(Rect::from_min_max(rest.min, pos2(rest.right(), bottom)), Id::unique("tree-free-space"), Sense::hover());
                if let Some(d) = zone.dnd_release_payload::<ConnDrag>()
                    && self.store.conn(d.0).is_some_and(|c| !c.folder.is_empty())
                {
                    actions.push(Action::SetConnFolder(d.0, String::new()));
                }
            }
        });

        // the dragged name or connection, next to the pointer
        let dragged = egui::DragAndDrop::payload::<TreeDrag>(ui.ctx())
            .map(|d| (d.0.clone(), true))
            .or_else(|| egui::DragAndDrop::payload::<ConnDrag>(ui.ctx()).map(|d| (self.conn_name(d.0), false)));
        if let Some((text, mono)) = dragged
            && let Some(pp) = ui.ctx().pointer_interact_pos()
        {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            egui::Area::new(Id::unique("tree-drag")).order(egui::Order::Tooltip).fixed_pos(pp + vec2(14.0, 8.0)).interactable(false).show(
                ui.ctx(),
                |ui| {
                    let text = egui::RichText::new(text);
                    egui::Frame::popup(ui.style()).show(ui, |ui| ui.label(if mono { text.monospace() } else { text }));
                },
            );
        }
    }

    /// Connection folders in alphabetical order: both created ones (including empty) and those specified on connections.
    pub fn folders(&self) -> Vec<String> {
        let mut v: Vec<String> =
            self.store.folders.iter().cloned().chain(self.store.connections.iter().map(|c| c.folder.clone())).filter(|f| !f.is_empty()).collect();
        v.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| a.cmp(b)));
        v.dedup();
        v
    }

    /// The folder a new connection will go into: the selected one, or the folder of the selected connection.
    fn selected_folder(&self) -> String {
        match &self.tree_sel {
            Some(TreeSel::Folder(f)) => f.clone(),
            Some(s) => s.conn().and_then(|c| self.store.conn(c)).map(|c| c.folder.clone()).unwrap_or_default(),
            None => String::new(),
        }
    }

    /// The "New" menu: on the "+" button above the tree and in the main menu.
    pub(super) fn new_menu(&self, ui: &mut Ui, actions: &mut Vec<Action>) {
        ui.set_min_width(theme::us(240.0));
        let folder = self.selected_folder();
        let label = if folder.is_empty() { t!("new-menu-connection") } else { t!("new-menu-connection-in", folder = folder.as_str()) };
        ui.menu_button(label, |ui| driver_items(ui, actions, &folder));
        if ui.button(t!("new-menu-url")).clicked() {
            actions.push(Action::OpenPrompt(PromptKind::Url));
            ui.close();
        }
        if ui.button(t!("action-open-sqlite")).clicked() {
            if let Some(path) = super::pick_sqlite() {
                actions.push(Action::OpenSqliteFile(path));
            }
            ui.close();
        }
        ui.separator();
        if ui.button(t!("new-menu-folder")).clicked() {
            actions.push(Action::OpenPrompt(PromptKind::NewFolder { conn: None }));
            ui.close();
        }
    }

    /// A connection-folder row; returns whether it is expanded.
    fn folder_node(&self, ui: &mut Ui, p: &Palette, name: &str, actions: &mut Vec<Action>) -> bool {
        let key = folder_key(name);
        let open = !self.tree_closed.contains(&key);
        let count = self.store.connections.iter().filter(|c| c.folder == name).count();
        let sel = TreeSel::Folder(name.to_string());
        let mut row = Row::new(0, RowIcon::Icon(Icon::Folder, Some(p.icon)), name, None);
        row.expandable = true;
        row.open = open;
        row.selected = self.tree_sel.as_ref() == Some(&sel);
        row.badge = Some(count.to_string());
        let (resp, chev) = tree_row(ui, p, row);
        if resp.clicked() || resp.secondary_clicked() {
            actions.push(Action::SelectNode(sel));
        }
        if chev || resp.double_clicked() {
            actions.push(Action::ToggleNode(key));
        }
        // a connection dropped on a folder moves into it
        if resp.dnd_hover_payload::<ConnDrag>().is_some() {
            drop_highlight(ui, p, &resp);
        }
        if let Some(d) = resp.dnd_release_payload::<ConnDrag>() {
            actions.push(Action::SetConnFolder(d.0, name.to_string()));
        }
        resp.context_menu(|ui| {
            ui.menu_button(t!("folder-menu-new-connection"), |ui| driver_items(ui, actions, name));
            if ui.button(t!("folder-menu-rename")).clicked() {
                actions.push(Action::OpenPrompt(PromptKind::RenameFolder(name.to_string())));
                ui.close();
            }
            ui.separator();
            if ui.button(t!("nav-folder-ungroup")).on_hover_text(t!("nav-folder-ungroup-tip")).clicked() {
                actions.push(Action::DeleteFolder(name.to_string()));
                ui.close();
            }
        });
        open
    }

    fn connection_node(&self, ui: &mut Ui, p: &Palette, id: ConnId, base: usize, filter: &str, actions: &mut Vec<Action>) {
        let Some(cfg) = self.store.conn(id) else { return };
        let rt = self.rt.get(&id);
        let status = rt.map(|r| &r.status);
        let connected = matches!(status, Some(ConnStatus::Connected | ConnStatus::Connecting));
        let key = conn_key(id);
        let open = self.tree_open.contains(&key);
        let bg = p.tint(cfg.color);
        let visible = |s: &SchemaNode| cfg.visible_schemas.is_empty() || cfg.visible_schemas.contains(&s.name);
        let badge = match rt.map(|r| &r.schemas) {
            Some(Loadable::Loaded(s)) if connected => Some(s.iter().filter(|s| visible(s)).count().to_string()),
            _ => None,
        };
        let mut row = Row::new(base, RowIcon::Badge(DbBadge::of(cfg)), &cfg.name, bg);
        row.expandable = true;
        row.open = open;
        row.selected = self.tree_sel == Some(TreeSel::Conn(id));
        row.badge = badge;
        row.status = status_color(p, status);
        row.draggable = true;
        let (resp, chev) = tree_row(ui, p, row);
        if resp.drag_started() {
            egui::DragAndDrop::set_payload(&resp.ctx, ConnDrag(id));
        }
        // another connection was dropped on this one: it moves into its folder (or out of a folder)
        let other = |d: &ConnDrag| d.0 != id && self.store.conn(d.0).is_some_and(|c| c.folder != cfg.folder);
        if resp.dnd_hover_payload::<ConnDrag>().is_some_and(|d| other(&d)) {
            drop_highlight(ui, p, &resp);
        }
        if let Some(d) = resp.dnd_release_payload::<ConnDrag>().filter(|d| other(d)) {
            actions.push(Action::SetConnFolder(d.0, cfg.folder.clone()));
        }
        let resp = resp.on_hover_text(format!(
            "{}\n{}",
            cfg.summary(),
            rt.map(|r| r.version.clone()).filter(|v| !v.is_empty()).unwrap_or_else(|| t!("nav-not-connected"))
        ));
        if resp.clicked() || resp.secondary_clicked() {
            actions.push(Action::SelectNode(TreeSel::Conn(id)));
        }
        if chev || resp.double_clicked() {
            actions.push(Action::ToggleNode(key.clone()));
        }
        resp.context_menu(|ui| {
            if connected {
                if ui.button(t!("action-disconnect")).clicked() {
                    actions.push(Action::Disconnect(id));
                    ui.close();
                }
            } else if ui.button(t!("nav-connect")).clicked() {
                actions.push(Action::Connect(id));
                ui.close();
            }
            if ui.button(t!("action-refresh")).clicked() {
                actions.push(Action::Refresh(id));
                ui.close();
            }
            if ui.button(t!("action-new-console")).clicked() {
                actions.push(Action::NewSqlTab(Some(id), String::new()));
                ui.close();
            }
            if ui.button(t!("nav-find-value")).clicked() {
                actions.push(Action::OpenValueSearch { conn: id, schema: None, needle: String::new() });
                ui.close();
            }
            ui.separator();
            if let Some(Loadable::Loaded(schemas)) = rt.map(|r| &r.schemas) {
                ui.menu_button(t!("nav-menu-schemas"), |ui| self.schemas_menu(ui, cfg, schemas, actions));
            }
            ui.menu_button(t!("nav-menu-folder"), |ui| {
                for f in self.folders() {
                    if ui.selectable_label(cfg.folder == f, &f).clicked() {
                        actions.push(Action::SetConnFolder(id, f));
                        ui.close();
                    }
                }
                if !cfg.folder.is_empty() && ui.button(t!("nav-folder-none")).clicked() {
                    actions.push(Action::SetConnFolder(id, String::new()));
                    ui.close();
                }
                ui.separator();
                if ui.button(t!("nav-folder-new-item")).clicked() {
                    actions.push(Action::OpenPrompt(PromptKind::NewFolder { conn: Some(id) }));
                    ui.close();
                }
            });
            ui.menu_button(t!("nav-menu-color"), |ui| {
                for c in ConnColor::ALL {
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
                        ui.painter().circle_filled(r.center(), 5.0, p.swatch(c));
                        if ui.selectable_label(cfg.color == c, c.label()).clicked() {
                            actions.push(Action::SetConnColor(id, c));
                            ui.close();
                        }
                    });
                }
            });
            if ui.button(t!("nav-menu-properties")).clicked() {
                actions.push(Action::EditConnection(id));
                ui.close();
            }
            if ui.button(t!("nav-menu-duplicate")).clicked() {
                actions.push(Action::DuplicateConnection(id));
                ui.close();
            }
            if ui.button(t!("nav-menu-delete")).clicked() {
                actions.push(Action::DeleteConnection(id));
                ui.close();
            }
        });

        if !open {
            return;
        }
        let Some(rt) = rt else { return };
        match &rt.status {
            ConnStatus::Connecting => {
                return message_row(ui, p, base + 1, bg, &t!("nav-connecting"), false, true);
            }
            ConnStatus::Failed(e) => return message_row(ui, p, base + 1, bg, e, true, false),
            ConnStatus::Disconnected => return,
            ConnStatus::Connected => {}
        }
        match &rt.schemas {
            Loadable::NotLoaded => actions.push(Action::LoadSchemas(id)),
            Loadable::Loading => message_row(ui, p, base + 1, bg, &t!("loading"), false, true),
            Loadable::Failed(e) => message_row(ui, p, base + 1, bg, e, true, false),
            Loadable::Loaded(schemas) => {
                let d = Dialect::from(cfg.driver);
                for s in schemas.iter().filter(|s| visible(s)) {
                    self.schema_node(ui, p, id, s, base + 1, d, bg, filter, actions);
                }
                // hidden schemas: a reminder row; clicking it lets you choose which to show
                let hidden = schemas.iter().filter(|s| !visible(s)).count();
                if hidden > 0 {
                    let label = t!("nav-schemas-hidden", n = hidden);
                    let mut row = Row::new(base + 1, RowIcon::Icon(Icon::Eye, Some(p.weak)), &label, bg);
                    row.weak = true;
                    let (resp, _) = tree_row(ui, p, row);
                    let resp = resp.on_hover_text(t!("nav-schemas-hidden-tip"));
                    egui::Popup::menu(&resp).show(|ui| self.schemas_menu(ui, cfg, schemas, actions));
                }
            }
        }
    }

    /// Checkboxes for which schemas to show in the tree.
    fn schemas_menu(&self, ui: &mut Ui, cfg: &ConnectionConfig, schemas: &[SchemaNode], actions: &mut Vec<Action>) {
        let all: Vec<&str> = schemas.iter().map(|s| s.name.as_str()).collect();
        let shown: Vec<&str> = all.iter().copied().filter(|s| cfg.visible_schemas.is_empty() || cfg.visible_schemas.iter().any(|v| v == s)).collect();
        if ui.add_enabled(!cfg.visible_schemas.is_empty(), egui::Button::new(t!("nav-schemas-all"))).clicked() {
            actions.push(Action::SetVisibleSchemas(cfg.id, Vec::new()));
            ui.close();
        }
        ui.separator();
        ScrollArea::vertical().max_height(theme::us(320.0)).show(ui, |ui| {
            for s in &all {
                let mut on = shown.contains(s);
                // do not hide the last visible schema: an empty tree looks like an error
                let last = on && shown.len() == 1;
                if ui.add_enabled(!last, egui::Checkbox::new(&mut on, *s)).changed() {
                    let next: Vec<String> = all.iter().filter(|x| if *x == s { on } else { shown.contains(x) }).map(|x| x.to_string()).collect();
                    let list = if next.len() == all.len() { Vec::new() } else { next };
                    actions.push(Action::SetVisibleSchemas(cfg.id, list));
                }
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn schema_node(
        &self,
        ui: &mut Ui,
        p: &Palette,
        id: ConnId,
        s: &SchemaNode,
        depth: usize,
        d: Dialect,
        bg: Option<Color32>,
        filter: &str,
        actions: &mut Vec<Action>,
    ) {
        let skey = schema_key(id, &s.name);
        let sopen = self.tree_open.contains(&skey);
        let sel = TreeSel::Schema(id, s.name.clone());
        let mut row = Row::new(depth, RowIcon::Icon(Icon::Schema, None), &s.name, bg);
        row.expandable = true;
        row.open = sopen;
        row.selected = self.tree_sel.as_ref() == Some(&sel);
        row.badge = match &s.tables {
            Loadable::Loaded(t) => Some(t.len().to_string()),
            _ => None,
        };
        row.draggable = true;
        let (resp, chev) = tree_row(ui, p, row);
        drag_source(&resp, || crate::edit::ident(d, &s.name));
        if resp.clicked() || resp.secondary_clicked() {
            actions.push(Action::SelectNode(sel));
        }
        if chev || resp.double_clicked() {
            actions.push(Action::ToggleNode(skey.clone()));
        }
        resp.context_menu(|ui| {
            if ui.button(t!("action-new-console")).clicked() {
                actions.push(Action::NewSqlTab(Some(id), String::new()));
                ui.close();
            }
            if ui.button(t!("nav-find-value-schema")).clicked() {
                actions.push(Action::OpenValueSearch { conn: id, schema: Some(s.name.clone()), needle: String::new() });
                ui.close();
            }
            if ui.button(t!("nav-copy-name")).clicked() {
                ui.ctx().copy_text(crate::edit::ident(d, &s.name));
                ui.close();
            }
        });
        if !sopen {
            return;
        }
        let matches = |name: &str| filter.is_empty() || name.to_lowercase().contains(filter);
        match &s.tables {
            Loadable::NotLoaded => actions.push(Action::LoadTables(id, s.name.clone())),
            Loadable::Loading => message_row(ui, p, depth + 1, bg, &t!("loading"), false, true),
            Loadable::Failed(e) => message_row(ui, p, depth + 1, bg, e, true, false),
            Loadable::Loaded(tables) => {
                let mut shown = 0;
                for t in tables.iter().filter(|t| matches(&t.info.name)) {
                    shown += 1;
                    self.table_node(ui, p, id, &s.name, t, depth + 1, d, bg, actions);
                }
                let objects_shown = match &s.objects {
                    Loadable::Loaded(o) => o.routines.iter().any(|r| matches(&r.name)) || o.sequences.iter().any(|q| matches(&q.name)),
                    _ => false,
                };
                if shown == 0 && !objects_shown {
                    let msg = if tables.is_empty() { t!("nav-no-tables") } else { t!("nothing-found") };
                    message_row(ui, p, depth + 1, bg, &msg, false, false);
                }
            }
        }
        // functions and sequences, in their own folders after the tables
        match &s.objects {
            Loadable::NotLoaded => actions.push(Action::LoadObjects(id, s.name.clone())),
            Loadable::Failed(e) => message_row(ui, p, depth + 1, bg, &t!("nav-objects-failed", error = e.lines().next().unwrap_or("")), true, false),
            Loadable::Loading => {}
            Loadable::Loaded(o) => {
                let routines: Vec<_> = o.routines.iter().filter(|r| matches(&r.name)).collect();
                let group =
                    Group { key: format!("{skey}#r"), label: t!("nav-group-routines"), count: routines.len(), depth: depth + 1, bg, conn: id };
                if !routines.is_empty() && self.group_row(ui, p, &group, actions) {
                    for r in routines {
                        let okey = format!("{}/{}({})", group.key, r.name, r.args);
                        let detail = match r.kind {
                            RoutineKind::Procedure => t!("nav-procedure"),
                            RoutineKind::Function => format!("→ {}", r.returns),
                        };
                        let label = format!("{}({})", r.name, r.args);
                        let (resp, double) = self.object_row(ui, p, id, &okey, depth + 2, Icon::Function, &label, Some(detail), bg, actions);
                        let name = || self.object_name(id, &s.name, &r.name);
                        drag_source(&resp, name);
                        let source = || Action::OpenSource { conn: id, schema: s.name.clone(), of: SourceOf::Routine(r.clone()) };
                        if double {
                            actions.push(source());
                        }
                        resp.context_menu(|ui| {
                            if ui.button(t!("nav-open-source")).clicked() {
                                actions.push(source());
                                ui.close();
                            }
                            if ui.button(t!("nav-sql-call")).clicked() {
                                actions.push(Action::NewSqlTab(Some(id), sqlgen::call(d, &name(), r)));
                                ui.close();
                            }
                            if ui.button(t!("nav-copy-name")).clicked() {
                                ui.ctx().copy_text(name());
                                ui.close();
                            }
                        });
                    }
                }
                let sequences: Vec<_> = o.sequences.iter().filter(|q| matches(&q.name)).collect();
                let group =
                    Group { key: format!("{skey}#q"), label: t!("nav-group-sequences"), count: sequences.len(), depth: depth + 1, bg, conn: id };
                if !sequences.is_empty() && self.group_row(ui, p, &group, actions) {
                    for q in sequences {
                        let okey = format!("{}/{}", group.key, q.name);
                        let detail = (!q.data_type.is_empty()).then(|| q.data_type.clone());
                        let (resp, double) = self.object_row(ui, p, id, &okey, depth + 2, Icon::Sequence, &q.name, detail, bg, actions);
                        let name = || self.object_name(id, &s.name, &q.name);
                        drag_source(&resp, name);
                        let source = || Action::OpenSource { conn: id, schema: s.name.clone(), of: SourceOf::Sequence(q.name.clone()) };
                        if double {
                            actions.push(source());
                        }
                        resp.context_menu(|ui| {
                            if ui.button(t!("nav-open-source")).clicked() {
                                actions.push(source());
                                ui.close();
                            }
                            if ui.button(t!("nav-sql-nextval")).clicked() {
                                actions.push(Action::NewSqlTab(Some(id), sqlgen::next_value(d, &name())));
                                ui.close();
                            }
                            if ui.button(t!("nav-copy-name")).clicked() {
                                ui.ctx().copy_text(name());
                                ui.close();
                            }
                        });
                    }
                }
            }
        }
    }

    /// An object-group row; returns whether it is expanded.
    fn group_row(&self, ui: &mut Ui, p: &Palette, g: &Group, actions: &mut Vec<Action>) -> bool {
        let open = self.tree_open.contains(&g.key);
        let sel = TreeSel::Object(g.conn, g.key.clone());
        let mut row = Row::new(g.depth, RowIcon::Icon(Icon::Folder, None), &g.label, g.bg);
        row.expandable = true;
        row.open = open;
        row.selected = self.tree_sel.as_ref() == Some(&sel);
        row.badge = Some(g.count.to_string());
        let (resp, chev) = tree_row(ui, p, row);
        if resp.clicked() || resp.secondary_clicked() {
            actions.push(Action::SelectNode(sel));
        }
        if chev || resp.double_clicked() {
            actions.push(Action::ToggleNode(g.key.clone()));
        }
        open
    }

    /// An object row (index, key, trigger, function…): the response and a double click.
    #[allow(clippy::too_many_arguments)]
    fn object_row(
        &self,
        ui: &mut Ui,
        p: &Palette,
        conn: ConnId,
        key: &str,
        depth: usize,
        icon: Icon,
        label: &str,
        badge: Option<String>,
        bg: Option<Color32>,
        actions: &mut Vec<Action>,
    ) -> (Response, bool) {
        let sel = TreeSel::Object(conn, key.to_string());
        // the panel is narrow: the full label is in the tooltip
        let tip = badge.as_ref().map(|b| format!("{label}\n{b}"));
        let mut row = Row::new(depth, RowIcon::Icon(icon, None), label, bg);
        row.selected = self.tree_sel.as_ref() == Some(&sel);
        row.badge = badge;
        row.draggable = true;
        let (resp, _) = tree_row(ui, p, row);
        let resp = match tip {
            Some(t) => resp.on_hover_text(t),
            None => resp,
        };
        if resp.clicked() || resp.secondary_clicked() {
            actions.push(Action::SelectNode(sel));
        }
        let double = resp.double_clicked();
        (resp, double)
    }

    #[allow(clippy::too_many_arguments)]
    fn table_node(
        &self,
        ui: &mut Ui,
        p: &Palette,
        conn: ConnId,
        schema: &str,
        t: &TableNode,
        depth: usize,
        d: Dialect,
        bg: Option<Color32>,
        actions: &mut Vec<Action>,
    ) {
        let key = table_key(conn, schema, &t.info.name);
        let open = self.tree_open.contains(&key);
        let sel = TreeSel::Table(conn, schema.to_string(), t.info.name.clone(), t.info.kind);
        let icon = match t.info.kind {
            TableKind::View | TableKind::MatView => Icon::View,
            _ => Icon::Table,
        };
        let mut row = Row::new(depth, RowIcon::Icon(icon, None), &t.info.name, bg);
        row.expandable = true;
        row.open = open;
        row.selected = self.tree_sel.as_ref() == Some(&sel);
        row.weak = t.info.kind == TableKind::System;
        row.draggable = true;
        let (resp, chev) = tree_row(ui, p, row);
        let full = || self.object_name(conn, schema, &t.info.name);
        drag_source(&resp, full);
        let open_action = |view| Action::OpenTable { conn, schema: schema.to_string(), table: t.info.name.clone(), kind: t.info.kind, view };
        if resp.clicked() || resp.secondary_clicked() {
            actions.push(Action::SelectNode(sel));
        }
        if chev {
            actions.push(Action::ToggleNode(key.clone()));
        } else if resp.double_clicked() {
            actions.push(open_action(TableView::Data));
        }
        resp.context_menu(|ui| {
            if ui.button(t!("nav-open-data")).clicked() {
                actions.push(open_action(TableView::Data));
                ui.close();
            }
            if ui.button(t!("nav-structure")).clicked() {
                actions.push(open_action(TableView::Columns));
                ui.close();
            }
            if ui.button("DDL").clicked() {
                actions.push(open_action(TableView::Ddl));
                ui.close();
            }
            ui.separator();
            let full = full();
            if ui.button("SQL: SELECT * …").clicked() {
                actions.push(Action::NewSqlTab(Some(conn), format!("SELECT *\nFROM {full}\nLIMIT 100;")));
                ui.close();
            }
            if ui.button("SQL: SELECT COUNT(*)").clicked() {
                actions.push(Action::NewSqlTab(Some(conn), format!("SELECT COUNT(*) FROM {full};")));
                ui.close();
            }
            // only a table can be written to (a view may or may not allow it)
            if matches!(t.info.kind, TableKind::Table | TableKind::Foreign) {
                for template in Template::ALL {
                    if ui.button(template.label()).clicked() {
                        actions.push(Action::SqlTemplate { conn, schema: schema.to_string(), table: t.info.name.clone(), template });
                        ui.close();
                    }
                }
                ui.separator();
                if ui.button(t!("import-menu")).clicked() {
                    actions.push(Action::OpenImport { conn, schema: schema.to_string(), table: t.info.name.clone() });
                    ui.close();
                }
            }
            if ui.button(t!("nav-copy-name")).clicked() {
                ui.ctx().copy_text(full);
                ui.close();
            }
        });
        if !open {
            return;
        }
        match &t.columns {
            Loadable::NotLoaded => actions.push(Action::LoadColumns(conn, schema.to_string(), t.info.name.clone())),
            Loadable::Loading => message_row(ui, p, depth + 1, bg, &t!("loading"), false, true),
            Loadable::Failed(e) => message_row(ui, p, depth + 1, bg, e, true, false),
            Loadable::Loaded(cols) => {
                for c in cols {
                    let sel = TreeSel::Column(conn, schema.to_string(), t.info.name.clone(), c.name.clone());
                    let mut row = Row::new(depth + 1, RowIcon::Icon(if c.primary_key { Icon::Key } else { Icon::Column }, None), &c.name, bg);
                    row.selected = self.tree_sel.as_ref() == Some(&sel);
                    row.badge = Some(c.data_type.to_lowercase());
                    row.draggable = true;
                    let (resp, _) = tree_row(ui, p, row);
                    drag_source(&resp, || crate::edit::ident(d, &c.name));
                    if resp.clicked() {
                        actions.push(Action::SelectNode(sel));
                    }
                }
            }
        }
        // indexes, keys and triggers belong to tables; views never have them
        if !matches!(t.info.kind, TableKind::Table | TableKind::MatView | TableKind::Foreign | TableKind::System) {
            return;
        }
        match &t.details {
            Loadable::NotLoaded => actions.push(Action::LoadDetails(conn, schema.to_string(), t.info.name.clone())),
            Loadable::Failed(e) => message_row(ui, p, depth + 1, bg, &t!("nav-objects-failed", error = e.lines().next().unwrap_or("")), true, false),
            Loadable::Loading => {}
            Loadable::Loaded(det) => {
                let group =
                    |kind: &str, label: String, count: usize| Group { key: format!("{key}#{kind}"), label, count, depth: depth + 1, bg, conn };
                let item = depth + 2;

                let g = group("i", t!("nav-group-indexes"), det.indexes.len());
                if !det.indexes.is_empty() && self.group_row(ui, p, &g, actions) {
                    for i in &det.indexes {
                        let mut detail = format!("({})", i.columns.join(", "));
                        if i.unique && !i.primary {
                            detail = format!("unique {detail}");
                        }
                        let icon = if i.primary { Icon::Key } else { Icon::Index };
                        let (resp, _) =
                            self.object_row(ui, p, conn, &format!("{}/{}", g.key, i.name), item, icon, &i.name, Some(detail), bg, actions);
                        drag_source(&resp, || crate::edit::ident(d, &i.name));
                        resp.context_menu(|ui| {
                            if ui.button(t!("nav-copy-name")).clicked() {
                                ui.ctx().copy_text(crate::edit::ident(d, &i.name));
                                ui.close();
                            }
                        });
                    }
                }

                let own = |fk: &&crate::db::ForeignKey| fk.schema == schema && fk.table == t.info.name;
                let outgoing: Vec<_> = det.foreign_keys.iter().filter(own).collect();
                let incoming: Vec<_> = det.foreign_keys.iter().filter(|fk| fk.ref_schema == schema && fk.ref_table == t.info.name).collect();
                let g = group("f", t!("nav-group-fks"), outgoing.len());
                if !outgoing.is_empty() && self.group_row(ui, p, &g, actions) {
                    for fk in outgoing {
                        let target = if fk.ref_schema == schema { fk.ref_table.clone() } else { format!("{}.{}", fk.ref_schema, fk.ref_table) };
                        let detail = format!("({}) → {target} ({})", fk.columns.join(", "), fk.ref_columns.join(", "));
                        let (resp, double) = self.object_row(
                            ui,
                            p,
                            conn,
                            &format!("{}/{}", g.key, fk.name),
                            item,
                            Icon::ForeignKey,
                            &fk.name,
                            Some(detail),
                            bg,
                            actions,
                        );
                        drag_source(&resp, || crate::edit::ident(d, &fk.name));
                        let goto = || Action::OpenTable {
                            conn,
                            schema: fk.ref_schema.clone(),
                            table: fk.ref_table.clone(),
                            kind: TableKind::Table,
                            view: TableView::Data,
                        };
                        if double {
                            actions.push(goto());
                        }
                        resp.context_menu(|ui| {
                            if ui.button(t!("nav-open-table", table = target.as_str())).clicked() {
                                actions.push(goto());
                                ui.close();
                            }
                            if ui.button(t!("nav-copy-name")).clicked() {
                                ui.ctx().copy_text(crate::edit::ident(d, &fk.name));
                                ui.close();
                            }
                        });
                    }
                }
                let g = group("r", t!("nav-group-refs"), incoming.len());
                if !incoming.is_empty() && self.group_row(ui, p, &g, actions) {
                    for fk in incoming {
                        let source = if fk.schema == schema { fk.table.clone() } else { format!("{}.{}", fk.schema, fk.table) };
                        let label = format!("{source} ({})", fk.columns.join(", "));
                        let okey = format!("{}/{}.{}.{}", g.key, fk.schema, fk.table, fk.name);
                        let (resp, double) = self.object_row(ui, p, conn, &okey, item, Icon::Table, &label, Some(fk.name.clone()), bg, actions);
                        drag_source(&resp, || self.object_name(conn, &fk.schema, &fk.table));
                        let goto = || Action::OpenTable {
                            conn,
                            schema: fk.schema.clone(),
                            table: fk.table.clone(),
                            kind: TableKind::Table,
                            view: TableView::Data,
                        };
                        if double {
                            actions.push(goto());
                        }
                        resp.context_menu(|ui| {
                            if ui.button(t!("nav-open-table", table = source.as_str())).clicked() {
                                actions.push(goto());
                                ui.close();
                            }
                        });
                    }
                }

                let g = group("g", t!("nav-group-triggers"), det.triggers.len());
                if !det.triggers.is_empty() && self.group_row(ui, p, &g, actions) {
                    for tr in &det.triggers {
                        let (resp, double) = self.object_row(
                            ui,
                            p,
                            conn,
                            &format!("{}/{}", g.key, tr.name),
                            item,
                            Icon::Trigger,
                            &tr.name,
                            Some(tr.event.to_lowercase()),
                            bg,
                            actions,
                        );
                        drag_source(&resp, || crate::edit::ident(d, &tr.name));
                        let source = || Action::NewSqlTab(Some(conn), tr.source.clone());
                        if double {
                            actions.push(source());
                        }
                        resp.context_menu(|ui| {
                            if ui.button(t!("nav-open-source")).clicked() {
                                actions.push(source());
                                ui.close();
                            }
                            if ui.button(t!("nav-copy-name")).clicked() {
                                ui.ctx().copy_text(crate::edit::ident(d, &tr.name));
                                ui.close();
                            }
                        });
                    }
                }
            }
        }
    }
}
