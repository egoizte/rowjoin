//! Editor tabs (SQL consoles and tables) and the bottom results panel.

use super::db_badge::{self, DbBadge};
use super::icons::{self, Icon};
use super::theme::{self, Palette, pal};
use crate::app::{
    Action, App, ConsoleState, DataTx, Loadable, ResultTab, SqlTab, Tab, TabId, TabKind, TableTab, TableView, TxPanel, ValueTarget, ValueWindow,
};
use crate::complete::Catalog;
use crate::config::{ConnColor, SchemaSwitch, TxMode};
use crate::db::{ColumnInfo, ConnId, ResultSet, TableKind, fmt_duration};
use crate::edit::EditTarget;
use crate::sql::Dialect;
use crate::ui::grid::{Editing, GridState, RowCmd};
use crate::ui::{editor, grid, widgets};
use egui::{Align, Align2, Color32, Key, Layout, Margin, Modifiers, Pos2, Rect, RichText, ScrollArea, Sense, Stroke, Ui, pos2, vec2};

pub struct ConnInfo {
    pub id: ConnId,
    pub name: String,
    pub badge: DbBadge,
    pub color: ConnColor,
}

/// Page sizes in the pager; 0 means all rows.
const PAGE_SIZES: [usize; 7] = [100, 200, 500, 1000, 5000, 10_000, 0];

/// `.sql` file picker dialog; opens in the `dir` folder (the current script's folder or the scripts folder).
pub fn pick_script(dir: Option<&std::path::Path>) -> Option<std::path::PathBuf> {
    let mut d = rfd::FileDialog::new().add_filter("SQL", &["sql"]).add_filter(t!("file-filter-all"), &["*"]);
    if let Some(dir) = dir.filter(|d| d.exists()) {
        d = d.set_directory(dir);
    }
    d.pick_file()
}

fn page_size_label(n: usize) -> String {
    if n == 0 { t!("pager-all-rows") } else { grid::rows_count(n) }
}

/// Toolbar strip: background (connection color or the default) and a line at the bottom.
pub(super) fn toolbar(ui: &mut Ui, p: &Palette, tint: Option<Color32>, add: impl FnOnce(&mut Ui)) {
    let resp = egui::Frame::new().fill(tint.unwrap_or(p.panel)).inner_margin(Margin::symmetric(6, 2)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 1.0;
            add(ui);
        });
    });
    let r = resp.response.rect;
    ui.painter().hline(r.x_range(), r.bottom(), Stroke::new(1.0, p.border));
}

/// Editor tab: icon, text, close button. The active one stands out even among tabs of the same connection:
/// fill, border and a bottom bar in the `mark` color; the others have dimmed text and a paler connection color.
#[allow(clippy::too_many_arguments)]
fn editor_tab(
    ui: &mut Ui,
    p: &Palette,
    icon: Icon,
    text: &str,
    active: bool,
    tint: Option<Color32>,
    mark: Color32,
    busy: bool,
) -> (egui::Response, bool) {
    let font = theme::ui_font(theme::text_size::BODY);
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, p.text);
    let w = 10.0 + 16.0 + 6.0 + galley.size().x + 6.0 + 18.0 + 6.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(w, theme::us(30.0).max(30.0)), Sense::click_and_drag());
    let hovered = resp.hovered();
    let body = rect.shrink2(vec2(0.0, 3.0));
    let close = Rect::from_center_size(pos2(body.right() - 14.0, body.center().y), vec2(16.0, 16.0));
    let bg = if active {
        Some(tint.unwrap_or(p.selection))
    } else if hovered {
        Some(p.hover)
    } else {
        tint.map(|t| t.gamma_multiply(0.5))
    };
    if let Some(bg) = bg {
        ui.painter().rect_filled(body, 6.0, bg);
    }
    if active {
        let border = if tint.is_some() { p.input_border } else { p.accent.gamma_multiply(0.5) };
        ui.painter().rect_stroke(body, 6.0, Stroke::new(1.0, border), egui::StrokeKind::Inside);
        let bar = Rect::from_min_max(pos2(body.left() + 8.0, body.bottom() - 3.0), pos2(body.right() - 8.0, body.bottom() - 1.0));
        ui.painter().rect_filled(bar, 1.0, mark);
    }
    let ir = Rect::from_min_size(pos2(body.left() + 10.0, body.center().y - 8.0), vec2(16.0, 16.0));
    if busy {
        egui::Spinner::new().size(12.0).color(p.accent).paint_at(ui, ir);
    } else {
        icons::paint(ui.painter(), ir, icon, if icon == Icon::Console { p.accent } else { icon.color(p) });
    }
    let text_color = if active || hovered { p.text } else { p.weak };
    ui.painter().galley_with_override_text_color(pos2(ir.right() + 6.0, body.center().y - galley.size().y / 2.0), galley, text_color);
    let over_close = resp.hover_pos().is_some_and(|pp| close.expand(2.0).contains(pp));
    if active || hovered {
        if over_close {
            ui.painter().rect_filled(close.expand(2.0), 4.0, p.hover);
        }
        icons::paint(ui.painter(), close.shrink(2.5), Icon::Close, p.weak);
    }
    (resp.clone(), resp.clicked() && over_close)
}

/// Where the dragged tab will land: before which tab (`None` means at the end) and where to draw the line
/// (its top and bottom span the height of the row's tabs).
fn tab_drop_slot(tabs: &[(TabId, Rect)], pointer: Pos2) -> Option<(Option<TabId>, Pos2, Pos2)> {
    if tabs.is_empty() {
        return None;
    }
    // tabs wrap onto several rows: a row groups tabs with the same top
    let mut rows: Vec<Vec<&(TabId, Rect)>> = Vec::new();
    for t in tabs {
        match rows.last_mut() {
            Some(row) if (row[0].1.top() - t.1.top()).abs() < 1.0 => row.push(t),
            _ => rows.push(vec![t]),
        }
    }
    // the row under the pointer; above the first row use the first, below the last use the last
    let row_idx = rows
        .iter()
        .position(|row| pointer.y >= row[0].1.top() && pointer.y <= row[0].1.bottom())
        .unwrap_or(if pointer.y < rows[0][0].1.top() { 0 } else { rows.len() - 1 });
    let row = &rows[row_idx];
    let top = row.iter().map(|(_, r)| r.top()).fold(f32::INFINITY, f32::min);
    let bottom = row.iter().map(|(_, r)| r.bottom()).fold(f32::NEG_INFINITY, f32::max);
    let (before, x) = match row.iter().find(|(_, r)| r.center().x > pointer.x) {
        Some((id, r)) => (Some(*id), r.left() - 2.0),
        None => {
            // after the last tab in a row: before the first tab of the next row, or at the end of the last row
            let next = rows.get(row_idx + 1).and_then(|r| r.first()).map(|(id, _)| *id);
            (next, row.last()?.1.right())
        }
    };
    Some((before, pos2(x, top), pos2(x, bottom)))
}

/// Small tab without buttons (toggles such as "Data / Columns / DDL" and "Output").
pub(super) fn pill_tab(ui: &mut Ui, p: &Palette, icon: Option<Icon>, text: &str, active: bool) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(text.to_string(), theme::ui_font(theme::text_size::COMPACT), p.text);
    let icon_w = if icon.is_some() { 20.0 } else { 0.0 };
    let (rect, resp) = ui.allocate_exact_size(vec2(galley.size().x + 18.0 + icon_w, theme::us(26.0).max(26.0)), Sense::click());
    let body = rect.shrink2(vec2(0.0, 1.0));
    if active {
        ui.painter().rect_filled(body, 6.0, p.editor);
        ui.painter().rect_stroke(body, 6.0, Stroke::new(1.0, p.input_border), egui::StrokeKind::Inside);
    } else if resp.hovered() {
        ui.painter().rect_filled(body, 6.0, p.hover);
    }
    let mut x = body.left() + 9.0;
    if let Some(i) = icon {
        icons::paint(ui.painter(), Rect::from_min_size(pos2(x, body.center().y - 7.0), vec2(14.0, 14.0)), i, i.color(p));
        x += icon_w;
    }
    ui.painter().galley(pos2(x, body.center().y - galley.size().y / 2.0), galley, p.text);
    resp
}

/// Result tab: icon, title, and pin and close buttons (visible on hover).
/// Returns (response, pin click, close click).
fn result_tab(ui: &mut Ui, p: &Palette, r: &ResultTab, active: bool) -> (egui::Response, bool, bool) {
    let galley = ui.painter().layout_no_wrap(r.title.clone(), theme::ui_font(theme::text_size::COMPACT), p.text);
    let dirty = r.grid.is_dirty();
    let h = theme::us(26.0).max(26.0);
    let w = 9.0 + 14.0 + 6.0 + galley.size().x + 6.0 + 18.0 + 18.0 + 4.0 + if dirty { 10.0 } else { 0.0 };
    let (rect, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click());
    let body = rect.shrink2(vec2(0.0, 1.0));
    let hovered = resp.hovered();
    if active {
        ui.painter().rect_filled(body, 6.0, p.editor);
        ui.painter().rect_stroke(body, 6.0, Stroke::new(1.0, p.input_border), egui::StrokeKind::Inside);
    } else if hovered {
        ui.painter().rect_filled(body, 6.0, p.hover);
    }
    let cy = body.center().y;
    let ir = Rect::from_min_size(pos2(body.left() + 9.0, cy - 7.0), vec2(14.0, 14.0));
    if r.loading.is_some() {
        egui::Spinner::new().size(12.0).color(p.accent).paint_at(ui, ir);
    } else {
        icons::paint(ui.painter(), ir, Icon::Table, p.blue);
    }
    let text_right = ir.right() + 6.0 + galley.size().x;
    ui.painter().galley(pos2(ir.right() + 6.0, cy - galley.size().y / 2.0), galley, p.text);
    if dirty {
        // the dot means there are unsaved edits
        ui.painter().circle_filled(pos2(text_right + 7.0, cy), 3.0, p.orange);
    }
    let pin = Rect::from_center_size(pos2(body.right() - 31.0, cy), vec2(16.0, 16.0));
    let close = Rect::from_center_size(pos2(body.right() - 13.0, cy), vec2(16.0, 16.0));
    let pointer = resp.hover_pos();
    let over_pin = pointer.is_some_and(|pp| pin.expand(1.0).contains(pp));
    let over_close = pointer.is_some_and(|pp| close.expand(1.0).contains(pp));
    if r.pinned || hovered {
        if over_pin {
            ui.painter().rect_filled(pin.expand(1.0), 4.0, p.hover);
        }
        let (icon, c) = if r.pinned { (Icon::PinFilled, p.accent) } else { (Icon::Pin, p.weak) };
        icons::paint(ui.painter(), pin.shrink(2.0), icon, c);
    }
    if hovered || active {
        if over_close {
            ui.painter().rect_filled(close.expand(1.0), 4.0, p.hover);
        }
        icons::paint(ui.painter(), close.shrink(3.0), Icon::Close, p.weak);
    }
    let tip = if dirty {
        t!("tabs-result-unsaved")
    } else if r.pinned {
        t!("tabs-result-pinned")
    } else {
        t!("tabs-result-unpinned")
    };
    let resp = resp.on_hover_text(format!("{}\n\n{tip}", r.rs.sql));
    let clicked = resp.clicked();
    (resp, clicked && over_pin, clicked && over_close)
}

/// What was pressed in the edit block on the toolbar.
enum EditCmd {
    /// Add, clone or delete rows: the grid performs it
    Row(RowCmd),
    Revert,
    Preview,
    Commit,
    ClearFilters,
}

/// Edit buttons (add, clone and delete rows; revert, preview, apply) and state:
/// how much changed or why the view is read-only.
fn edit_buttons(ui: &mut Ui, p: &Palette, grid: &GridState, editing: Editing, prod: bool) -> Option<EditCmd> {
    let mut cmd = None;
    let dirty = grid.is_dirty();
    let saving = grid.is_committing();
    // rows: adding is always allowed, cloning and deleting need a selection; a disabled button says why
    let blocked = match editing {
        Editing::Yes(_) if saving => Some(t!("grid-saving-wait")),
        Editing::Yes(_) => None,
        Editing::ReadOnly(reason) => Some(t!("grid-readonly", reason = reason.to_string())),
        Editing::No => Some(String::new()),
    };
    let selected = grid.has_selection();
    let tip = |enabled: String, need_sel: String| match &blocked {
        Some(why) => why.clone(),
        None if !selected && !need_sel.is_empty() => need_sel,
        None => enabled,
    };
    let add_tip = tip(format!("{} ({})", t!("tabs-add-row"), widgets::keys::ADD_ROW), String::new());
    if icons::button_ex(ui, Icon::RowAdd, blocked.is_none(), None, &add_tip).clicked() {
        cmd = Some(EditCmd::Row(RowCmd::Add));
    }
    let clone_tip = tip(format!("{} ({})", t!("tabs-clone-rows"), widgets::keys::CLONE_ROW), t!("tabs-clone-rows-select"));
    if icons::button_ex(ui, Icon::RowClone, blocked.is_none() && selected, None, &clone_tip).clicked() {
        cmd = Some(EditCmd::Row(RowCmd::Clone));
    }
    let delete_tip = tip(format!("{} ({})", t!("tabs-delete-rows"), widgets::keys::DELETE), t!("tabs-delete-rows-select"));
    if icons::button_ex(ui, Icon::RowDelete, blocked.is_none() && selected, None, &delete_tip).clicked() {
        cmd = Some(EditCmd::Row(RowCmd::Delete));
    }
    icons::separator(ui);
    if icons::button_ex(ui, Icon::Revert, dirty && !saving, None, &t!("tabs-revert-all")).clicked() {
        cmd = Some(EditCmd::Revert);
    }
    if icons::button_ex(ui, Icon::Eye, dirty && !saving, None, &t!("tabs-preview-edits")).clicked() {
        cmd = Some(EditCmd::Preview);
    }
    let submit_tip = if prod { t!("tabs-apply-prod") } else { t!("tabs-apply") };
    if icons::button_ex(ui, Icon::Submit, dirty && !saving, None, &submit_tip).clicked() {
        cmd = Some(EditCmd::Commit);
    }
    ui.add_space(4.0);
    // without a primary key a row is matched by all columns: worth knowing before writing
    if let Editing::Yes(target) = editing
        && target.keyless
    {
        ui.label(RichText::new(t!("tabs-keyless")).color(p.orange)).on_hover_text(t!("tabs-keyless-tip"));
        ui.add_space(6.0);
    }
    if saving {
        ui.add(egui::Spinner::new().size(12.0).color(p.accent));
        ui.label(RichText::new(t!("tabs-saving")).color(p.weak));
    } else if dirty {
        let (n, rows, deleted, added) = (grid.edit_count(), grid.changed_rows(), grid.delete_count(), grid.add_count());
        let mut first = true;
        let mut gap = |ui: &mut Ui| {
            if !std::mem::take(&mut first) {
                ui.add_space(6.0);
            }
        };
        if n > 0 || (deleted == 0 && added == 0) {
            gap(ui);
            ui.label(RichText::new(t!("tabs-changed", n = n)).color(p.orange)).on_hover_text(t!("tabs-edits-tip", n = n, rows = rows));
        }
        if added > 0 {
            gap(ui);
            ui.label(RichText::new(t!("tabs-adding", n = added)).color(p.orange)).on_hover_text(t!("tabs-adding-tip", n = added));
        }
        if deleted > 0 {
            gap(ui);
            ui.label(RichText::new(t!("tabs-deleting", n = deleted)).color(p.red)).on_hover_text(t!("tabs-deleting-tip", n = deleted));
        }
    } else if let Editing::ReadOnly(reason) = editing {
        ui.label(RichText::new(t!("tabs-readonly")).color(p.weak)).on_hover_text(reason);
    }
    if grid.is_filtered() {
        ui.add_space(4.0);
        if icons::button_ex(ui, Icon::Filter, true, Some(p.accent), &t!("tabs-reset-filters")).clicked() {
            cmd = Some(EditCmd::ClearFilters);
        }
    }
    cmd
}

/// What was chosen in the transaction block on the toolbar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TxCmd {
    Mode(TxMode),
    /// Commit (true) or roll back
    End(bool),
}

/// Transaction block on the console toolbar and the data toolbars (result, table): transaction mode
/// (the "Tx: Auto" dropdown) and, with manual commit or an open transaction, "Commit transaction (COMMIT)",
/// "Roll back transaction (ROLLBACK)" and the "Transaction" badge. `commit_block` is why committing is not possible now.
fn tx_controls(ui: &mut Ui, p: &Palette, mode: TxMode, in_tx: bool, busy: bool, mode_tip: &str, commit_block: Option<String>) -> Option<TxCmd> {
    let mut cmd = None;
    let resp = icons::text_button(ui, &mode.button_label(), true, true).on_hover_text(mode_tip);
    egui::Popup::menu(&resp).show(|ui| {
        for m in TxMode::ALL {
            if ui.selectable_label(m == mode, m.label()).on_hover_text(m.tip()).clicked() {
                if m != mode {
                    cmd = Some(TxCmd::Mode(m));
                }
                ui.close();
            }
        }
    });
    if mode == TxMode::Manual || in_tx {
        let can = in_tx && !busy;
        let none = t!("console-tx-none");
        let commit_tip = match (&commit_block, in_tx) {
            (_, false) => none.clone(),
            (Some(why), true) => why.clone(),
            (None, true) => t!("console-commit"),
        };
        let rollback_tip = if in_tx { t!("console-rollback") } else { none };
        if icons::button_ex(ui, Icon::Commit, can && commit_block.is_none(), None, &commit_tip).clicked() {
            cmd = Some(TxCmd::End(true));
        }
        if icons::button_ex(ui, Icon::Rollback, can, None, &rollback_tip).clicked() {
            cmd = Some(TxCmd::End(false));
        }
        if in_tx {
            ui.label(RichText::new(t!("console-tx-open")).color(p.orange)).on_hover_text(t!("console-tx-tip"));
        }
    }
    cmd
}

fn push_tx(actions: &mut Vec<Action>, tab: u64, panel: TxPanel, cmd: TxCmd) {
    actions.push(match cmd {
        TxCmd::Mode(mode) => Action::SetTxMode { tab, panel, mode },
        TxCmd::End(commit) => Action::EndTransaction { tab, panel, commit },
    });
}

/// How the result relates to editing.
fn result_editing(edit: &Loadable<EditTarget>) -> Editing<'_> {
    match edit {
        Loadable::Loaded(t) => Editing::Yes(t),
        Loadable::Failed(e) => Editing::ReadOnly(e),
        _ => Editing::ReadOnly(t_static!("tabs-checking-editable")),
    }
}

/// How many page rows remain after local filters: "12 of 500 rows". With no filters, nothing:
/// the pager shows the row count.
fn filtered_label(grid: &GridState, n: usize) -> Option<String> {
    grid.is_filtered().then(|| t!("tabs-rows-filtered", shown = grid.visible_rows(), rows = grid::rows_count(n)))
}

/// Pager action.
pub enum PagerAction {
    First,
    Prev,
    Next,
    Last,
    Size(usize),
    Count,
}

/// Space the floating pager occupies below the last table row (including its edge offset).
const PAGER_SPACE: f32 = 44.0;

/// Floating pager at the bottom of the table: "|‹ ‹ 1–500 ▾ of 501+ › ›|".
#[allow(clippy::too_many_arguments)]
fn paginator(
    ui: &Ui,
    p: &Palette,
    id: egui::Id,
    area: Rect,
    offset: usize,
    shown: usize,
    page_size: usize,
    has_more: bool,
    total: Option<u64>,
    busy: bool,
    replayable: bool,
) -> Option<PagerAction> {
    if area.height() < 60.0 || area.width() < 260.0 {
        return None;
    }
    let mut act = None;
    let shown_at = egui::Area::new(id)
        .order(egui::Order::Middle)
        .pivot(Align2::CENTER_BOTTOM)
        .fixed_pos(pos2(area.center().x, area.bottom() - 12.0))
        .show(ui.ctx(), |ui| {
            egui::Frame::new()
                .fill(p.editor)
                .stroke(Stroke::new(1.0, p.input_border))
                .corner_radius(8)
                .inner_margin(Margin::symmetric(4, 1))
                .shadow(ui.visuals().popup_shadow)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        let back = offset > 0 && !busy && replayable;
                        let fwd = has_more && !busy && replayable;
                        let blocked = t!("pager-blocked");
                        if icons::button_ex(ui, Icon::First, back, None, &(if replayable { t!("pager-first") } else { blocked.clone() })).clicked() {
                            act = Some(PagerAction::First);
                        }
                        if icons::button_ex(ui, Icon::Prev, back, None, &(if replayable { t!("pager-prev") } else { blocked.clone() })).clicked() {
                            act = Some(PagerAction::Prev);
                        }
                        let range = if shown == 0 { "0".to_string() } else { format!("{}–{}", offset + 1, offset + shown) };
                        let resp = icons::text_button(ui, &range, true, !busy && replayable).on_hover_text(if replayable {
                            t!("pager-page-size")
                        } else {
                            blocked.clone()
                        });
                        egui::Popup::menu(&resp).show(|ui| {
                            for n in PAGE_SIZES {
                                if ui.selectable_label(page_size == n, page_size_label(n)).clicked() {
                                    act = Some(PagerAction::Size(n));
                                    ui.close();
                                }
                            }
                        });
                        let of = match total {
                            Some(t) => t!("pager-of", total = t),
                            None if has_more => t!("pager-of-more", total = offset + shown + 1),
                            None => t!("pager-of", total = offset + shown),
                        };
                        let can_count = total.is_none() && has_more && !busy && replayable;
                        let r = icons::text_button(ui, &of, false, true);
                        if r.on_hover_text(if replayable { t!("pager-count") } else { blocked.clone() }).clicked() && can_count {
                            act = Some(PagerAction::Count);
                        }
                        if icons::button_ex(ui, Icon::Next, fwd, None, &(if replayable { t!("pager-next") } else { blocked.clone() })).clicked() {
                            act = Some(PagerAction::Next);
                        }
                        if icons::button_ex(ui, Icon::Last, fwd, None, &(if replayable { t!("pager-last") } else { blocked.clone() })).clicked() {
                            act = Some(PagerAction::Last);
                        }
                    });
                });
        });
    // notifications in the bottom-right corner avoid the pager: remember where it is this frame
    let ctx = ui.ctx();
    // read the frame number before `data_mut`: it holds the context lock, and calling `ctx` inside it hangs forever
    let frame = ctx.cumulative_frame_nr();
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique(PAGER_RECT), (frame, shown_at.response.rect)));
    act
}

const PAGER_RECT: &str = "pager-rect";

/// Where in egui's memory the currently dragged tab is stored.
const TAB_DRAG: &str = "editor-tab-drag";

/// Where the floating pager is this frame (`None` if it is absent).
pub fn pager_rect(ctx: &egui::Context) -> Option<Rect> {
    ctx.data(|d| d.get_temp::<(u64, Rect)>(egui::Id::unique(PAGER_RECT))).filter(|(frame, _)| *frame == ctx.cumulative_frame_nr()).map(|(_, r)| r)
}

impl App {
    pub fn conn_infos(&self) -> Vec<ConnInfo> {
        self.store.connections.iter().map(|c| ConnInfo { id: c.id, name: c.name.clone(), badge: DbBadge::of(c), color: c.color }).collect()
    }

    fn tab_tint(&self, tab: &Tab, p: &Palette) -> Option<Color32> {
        tab.conn.and_then(|c| self.store.conn(c)).and_then(|c| p.tint(c.color))
    }

    pub fn tab_bar(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let p = pal(ui.ctx());
        let mut new_active = None;
        let infos = self.conn_infos();
        let drag_id = egui::Id::unique(TAB_DRAG);
        let mut tab_rects: Vec<(TabId, Rect)> = Vec::new();
        let resp = egui::Frame::new().fill(p.editor).inner_margin(Margin { left: 6, right: 6, top: 3, bottom: 2 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            // theme and settings on the right; tabs wrap without going under them
            let row_h = theme::us(30.0).max(30.0);
            let full = ui.available_rect_before_wrap();
            let side_w = 2.0 * 26.0 + 4.0;
            let side = Rect::from_min_size(pos2(full.right() - side_w, full.top()), vec2(side_w, row_h));
            let mut side_ui = ui.new_child(egui::UiBuilder::new().max_rect(side).layout(Layout::right_to_left(Align::Center)));
            side_ui.spacing_mut().item_spacing.x = 4.0;
            self.app_buttons(&mut side_ui, actions);
            let tabs_w = (full.width() - side_w - 8.0).max(0.0);
            ui.allocate_ui_with_layout(vec2(tabs_w, row_h), Layout::left_to_right(Align::Center).with_main_wrap(true), |ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, 0.0);
                for (i, t) in self.tabs.iter().enumerate() {
                    let info = t.conn.and_then(|c| infos.iter().find(|x| x.id == c));
                    let tint = info.and_then(|x| p.tint(x.color));
                    // the active tab's bar uses the saturated connection color, or the accent without one
                    let mark = info.filter(|_| tint.is_some()).map_or(p.accent, |x| p.swatch(x.color));
                    let title = match info {
                        Some(x) => format!("{} [{}]", t.title(), x.name),
                        None => t.title(),
                    };
                    let is_sql = matches!(t.kind, TabKind::Sql(_));
                    let icon = if is_sql { Icon::Console } else { Icon::Table };
                    let (resp, close) = editor_tab(ui, &p, icon, &title, i == self.active_tab, tint, mark, t.is_running());
                    tab_rects.push((t.id, resp.rect));
                    if resp.drag_started_by(egui::PointerButton::Primary) {
                        ui.data_mut(|d| d.insert_temp(drag_id, t.id));
                    }
                    if close || resp.middle_clicked() {
                        actions.push(Action::CloseTab(t.id));
                    } else if resp.double_clicked() && is_sql {
                        actions.push(Action::RenameTab(t.id));
                    } else if resp.clicked() {
                        new_active = Some(i);
                    }
                    let resp = match &t.kind {
                        TabKind::Sql(s) => resp.on_hover_text(match &s.file {
                            Some(f) => t!("tabs-script-file-tip", path = f.display().to_string()),
                            None => t!("tabs-rename-tip"),
                        }),
                        _ => resp,
                    };
                    resp.context_menu(|ui| {
                        if is_sql && ui.button(t!("action-rename")).clicked() {
                            actions.push(Action::RenameTab(t.id));
                            ui.close();
                        }
                        // the script saves itself to its file; a copy is written separately and the tab keeps its own file
                        if let TabKind::Sql(s) = &t.kind
                            && ui.button(t!("console-save-copy")).clicked()
                        {
                            ui.close();
                            if let Some(path) =
                                rfd::FileDialog::new().add_filter("SQL", &["sql"]).set_file_name(format!("{}.sql", s.title)).save_file()
                            {
                                match crate::scripts::write(&path, &s.text) {
                                    Ok(()) => actions.push(Action::Notify(t!("console-saved", path = path.display().to_string()), false)),
                                    Err(e) => {
                                        actions.push(Action::Toast(crate::ui::toast::Level::Error, t!("console-save-failed", error = e.to_string())))
                                    }
                                }
                            }
                        }
                        if ui.button(t!("button-close")).clicked() {
                            actions.push(Action::CloseTab(t.id));
                            ui.close();
                        }
                        if ui.button(t!("button-close-others")).clicked() {
                            actions.push(Action::CloseOtherTabs(t.id));
                            ui.close();
                        }
                    });
                }
                ui.allocate_ui_with_layout(vec2(28.0, theme::us(30.0).max(30.0)), Layout::left_to_right(Align::Center), |ui| {
                    if icons::button(ui, Icon::Plus, &t!("tabs-new-console-tip")).clicked() {
                        let conn = self.tabs.get(self.active_tab).and_then(|t| t.conn).or(self.store.connections.first().map(|c| c.id));
                        actions.push(Action::NewSqlTab(conn, String::new()));
                    }
                });
            });
            // tab dragging: the line shows the place, releasing reorders
            let mut dragging: Option<TabId> = ui.data(|d| d.get_temp(drag_id));
            if dragging.is_some_and(|tab| !self.tabs.iter().any(|t| t.id == tab)) {
                dragging = None;
                ui.data_mut(|d| d.remove_temp::<TabId>(drag_id));
            }
            // Esc cancels dragging and does not propagate further
            if dragging.is_some() && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                dragging = None;
                ui.data_mut(|d| d.remove_temp::<TabId>(drag_id));
            }
            if let Some(tab) = dragging {
                let (primary_down, pointer) = ui.input(|i| (i.pointer.primary_down(), i.pointer.interact_pos()));
                let strip = match tab_rects.iter().map(|(_, r)| *r).reduce(|a, b| a.union(b)) {
                    Some(u) => Rect::from_min_max(pos2(full.left(), u.top()), pos2(full.left() + tabs_w, u.bottom())),
                    None => Rect::from_min_size(full.min, vec2(tabs_w, row_h)),
                }
                .expand2(vec2(0.0, 12.0));
                let slot = pointer.filter(|pp| strip.contains(*pp)).and_then(|pp| tab_drop_slot(&tab_rects, pp));
                // the slot under a tab (before the next one or before itself) is not a reorder
                let current_before = self.tabs.iter().position(|t| t.id == tab).and_then(|i| self.tabs.get(i + 1)).map(|t| t.id);
                let changed = slot.is_some_and(|(before, _, _)| before != Some(tab) && before != current_before);
                if primary_down {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                    if changed && let Some((_, a, b)) = slot {
                        let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("editor-tab-drop")));
                        painter.vline(a.x, a.y..=b.y, Stroke::new(2.0, p.accent));
                    }
                } else {
                    ui.data_mut(|d| d.remove_temp::<TabId>(drag_id));
                    if changed && let Some((before, _, _)) = slot {
                        actions.push(Action::MoveTab { tab, before });
                    }
                }
            }
        });
        let r = resp.response.rect;
        ui.painter().hline(r.x_range(), r.bottom(), Stroke::new(1.0, p.border));
        if let Some(i) = new_active {
            self.active_tab = i;
        }
    }

    /// Contents of the active tab (SQL editor or table) in the central area.
    pub fn active_tab_ui(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let infos = self.conn_infos();
        let p = pal(ui.ctx());
        let Some(tab) = self.tabs.get(self.active_tab) else { return };
        let dialect = self.dialect(tab.conn);
        let tint = self.tab_tint(tab, &p);
        let prod = tab.conn.is_some_and(|c| self.is_prod(c));
        let state = self.console_state(tab.id);
        // a table tab uses the transaction of its data (a console keeps data in the results panel)
        let dtx = self.data_tx(tab.id, None);
        let Some(tab) = self.tabs.get_mut(self.active_tab) else { return };
        let Tab { id, conn, kind } = tab;
        // metadata for suggestions comes from this connection's navigator tree; for one never connected,
        // an empty catalog: suggestions will open the connection themselves once typing starts
        let never_connected = crate::app::ConnRuntime::default();
        let cat = (*conn).map(|c| self.rt.get(&c).unwrap_or(&never_connected) as &dyn Catalog);
        match kind {
            TabKind::Sql(s) => sql_tab(ui, &p, *id, conn, s, dialect, &infos, state.as_ref(), tint, cat, actions),
            TabKind::Table(t) => table_tab(ui, &p, *id, t, dialect, tint, prod, dtx, actions),
        }
    }

    /// Full-width bottom results panel (for the active SQL console).
    pub fn results_panel(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let p = pal(ui.ctx());
        let Some(tab) = self.tabs.get(self.active_tab) else { return };
        let tint = self.tab_tint(tab, &p);
        // production connections: each result has its own (the one it came from)
        let prod: Vec<ConnId> = self.store.connections.iter().map(|c| c.id).filter(|&c| self.is_prod(c)).collect();
        // transaction of the shown result: the tab's edit mode and the state of the session it came from
        let dialect = self.dialect(tab.conn);
        let dtx = match &tab.kind {
            TabKind::Sql(s) if !s.show_log && !s.show_plan && !s.results.is_empty() => {
                s.results.get(s.active.min(s.results.len() - 1)).and_then(|r| self.data_tx(tab.id, Some(r.id)))
            }
            _ => None,
        };
        let in_tx = self.console_in_tx(tab.id);
        let Some(tab) = self.tabs.get_mut(self.active_tab) else { return };
        let (id, conn) = (tab.id, tab.conn);
        let TabKind::Sql(s) = &mut tab.kind else { return };
        if !s.has_output() || s.results_hidden {
            return;
        }
        let avail = ui.available_height();
        egui::Panel::bottom("results-panel")
            .resizable(true)
            .frame(egui::Frame::new().fill(p.panel))
            .default_size(avail * 0.45)
            .size_range(120.0..=(avail - 160.0).max(140.0))
            .show(ui, |ui| sql_results(ui, &p, id, conn, dialect, s, tint, &prod, dtx, in_tx, actions));
    }
}

#[allow(clippy::too_many_arguments)]
/// Script tab editor (its state in egui's memory: cursor, undo, search).
pub fn editor_id(tab: u64) -> egui::Id {
    egui::Id::unique(("sql-editor", tab))
}

#[allow(clippy::too_many_arguments)]
fn sql_tab(
    ui: &mut Ui,
    p: &Palette,
    id: u64,
    conn: &mut Option<ConnId>,
    s: &mut SqlTab,
    d: Dialect,
    conns: &[ConnInfo],
    state: Option<&ConsoleState>,
    tint: Option<Color32>,
    cat: Option<&dyn Catalog>,
    actions: &mut Vec<Action>,
) {
    let editor_id = editor_id(id);
    let focused = ui.memory(|m| m.has_focus(editor_id));
    // plan without execution or with it (SQLite has no execution just for a plan, only estimation)
    let mut explain: Option<bool> = None;
    if focused {
        ui.input_mut(|i| {
            if i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::E) {
                explain = Some(false);
            } else if i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::A) {
                explain = Some(d != Dialect::Sqlite);
            }
        });
    }
    let (mut run_stmt, mut run_script) = if focused {
        ui.input_mut(|i| {
            let a = i.consume_key(Modifiers::COMMAND, Key::Enter);
            let b = i.consume_key(Modifiers::ALT, Key::X);
            if b {
                // Alt+X must not insert "x" into the text
                i.events.retain(|e| !matches!(e, egui::Event::Text(t) if matches!(t.as_str(), "x" | "X" | "ч" | "Ч")));
            }
            (a, b)
        })
    } else {
        (false, false)
    };
    let busy = s.running.is_some();

    toolbar(ui, p, tint, |ui| {
        // the toolbar has only run and stop. Files and renaming are in the menu; how many rows to request is
        // the page size in the result pager (also used for later runs, see `Action::ResultPage`)
        if icons::button_ex(ui, Icon::Run, !busy, None, &t!("console-run")).clicked() {
            run_stmt = true;
        }
        if icons::button_ex(ui, Icon::RunScript, !busy, None, &t!("console-run-script")).clicked() {
            run_script = true;
        }
        if icons::button_ex(ui, Icon::Plan, !busy, None, &t!("console-explain")).clicked() {
            explain = Some(false);
        }
        if d != Dialect::Sqlite {
            let tip = if d == Dialect::Postgres { t!("console-explain-analyze-pg") } else { t!("console-explain-analyze-my") };
            if icons::button_ex(ui, Icon::PlanAnalyze, !busy, None, &tip).clicked() {
                explain = Some(true);
            }
        }
        if icons::button_ex(ui, Icon::Stop, busy, None, &t!("action-stop")).clicked() {
            actions.push(Action::Cancel(id));
        }
        // transaction: the console mode always, and "Commit transaction (COMMIT)" and "Roll back transaction (ROLLBACK)"
        // with manual commit, or when the transaction was opened explicitly (BEGIN)
        if let Some(st) = state {
            icons::separator(ui);
            if let Some(cmd) = tx_controls(ui, p, st.tx, st.in_tx, busy, &t!("console-tx-mode-tip"), None) {
                push_tx(actions, id, TxPanel::Console, cmd);
            }
        }
        // connection and schema pickers on the right
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let current = conn.and_then(|c| conns.iter().find(|x| x.id == c));
            let label = current.map(|c| c.name.clone()).unwrap_or_else(|| t!("console-pick-connection"));
            let resp = icons::text_button(ui, &label, true, true).on_hover_text(t!("console-connection-tip"));
            let before = *conn;
            egui::Popup::menu(&resp).show(|ui| {
                for c in conns {
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                        db_badge::paint(ui.painter(), r, c.badge);
                        if ui.selectable_label(*conn == Some(c.id), &c.name).clicked() {
                            *conn = Some(c.id);
                            ui.close();
                        }
                    });
                }
            });
            if before != *conn {
                actions.push(Action::ConsoleConnChanged(id, before));
            }
            if let Some(c) = current {
                let (r, _) = ui.allocate_exact_size(vec2(18.0, 24.0), Sense::hover());
                db_badge::paint(ui.painter(), Rect::from_center_size(r.center(), vec2(16.0, 16.0)), c.badge);
            }
            if let Some(st) = state.filter(|st| st.switch != SchemaSwitch::Disable && Some(st.conn) == *conn) {
                schema_picker(ui, p, id, st, actions);
            }
        });
    });

    egui::CentralPanel::no_frame().frame(egui::Frame::new().fill(p.editor)).show(ui, |ui| {
        let running_from = s.running.and(s.run_start);
        // tables without a schema in the name are searched in the console's schema
        let scoped = cat.map(|c| crate::complete::InSchema { cat: c, schema: s.schema.as_deref() });
        let cat = scoped.as_ref().map(|c| c as &dyn Catalog);
        let out = editor::sql_editor(ui, editor_id, &mut s.text, d, s.exec_marker, running_from, cat, s.error_mark.as_ref());
        s.cursor_lc = out.cursor_lc;
        if out.changed {
            actions.push(Action::ScriptsChanged);
            // the text changed: the error position and the running statement's spans are no longer valid
            s.error_mark = None;
            s.run_spans.clear();
        }
        if let (Some(obj), Some(c)) = (out.goto, *conn) {
            let open = match obj {
                crate::complete::Object::Table { schema, name, kind } => {
                    Action::OpenTable { conn: c, schema, table: name, kind, view: crate::app::TableView::Data }
                }
                crate::complete::Object::Column { schema, table, .. } => {
                    Action::OpenTable { conn: c, schema, table, kind: crate::db::TableKind::Table, view: crate::app::TableView::Columns }
                }
            };
            actions.push(open);
        }
        if let Some(m) = out.notify {
            actions.push(Action::Notify(m, false));
        }
        if !out.needs.is_empty()
            && let Some(c) = *conn
        {
            actions.push(Action::LoadMeta(c, out.needs));
        }
    });

    if (run_stmt || run_script) && s.running.is_none() {
        let range = editor::cursor_range(ui, editor_id);
        actions.push(Action::RunSql(id, editor::pick_statements(&s.text, d, range, run_script)));
    } else if let Some(analyze) = explain
        && s.running.is_none()
    {
        // query plan for the statement under the cursor (or the first selected one)
        let range = editor::cursor_range(ui, editor_id);
        let run = crate::app::RunRequest { explain: Some(analyze), ..editor::pick_statements(&s.text, d, range, false) };
        actions.push(Action::RunSql(id, run));
    }
}

/// Current console schema picker (next to the connection).
fn schema_picker(ui: &mut Ui, p: &Palette, tab: u64, st: &ConsoleState, actions: &mut Vec<Action>) {
    icons::separator(ui);
    let label = st.schema.clone().unwrap_or_else(|| t!("console-schema-default"));
    let tip = if st.switch == SchemaSwitch::Automatic { t!("console-schema-tip-auto") } else { t!("console-schema-tip-manual") };
    let resp = icons::text_button(ui, &label, true, true).on_hover_text(tip);
    if resp.clicked() && st.schemas.is_none() {
        actions.push(Action::LoadSchemas(st.conn));
    }
    egui::Popup::menu(&resp).show(|ui| match &st.schemas {
        Some(list) if list.is_empty() => {
            ui.label(RichText::new(t!("console-schema-none")).color(p.weak));
        }
        Some(list) => {
            ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                for name in list {
                    if ui.selectable_label(st.schema.as_deref() == Some(name.as_str()), name).clicked() {
                        actions.push(Action::SetConsoleSchema(tab, name.clone()));
                        ui.close();
                    }
                }
            });
        }
        None => {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(12.0).color(p.accent));
                ui.label(RichText::new(if st.connected { t!("console-schema-loading") } else { t!("console-schema-connecting") }).color(p.weak));
            });
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn sql_results(
    ui: &mut Ui,
    p: &Palette,
    tab: u64,
    conn: Option<ConnId>,
    d: Dialect,
    s: &mut SqlTab,
    tint: Option<Color32>,
    prod: &[ConnId],
    dtx: Option<DataTx>,
    in_tx: bool,
    actions: &mut Vec<Action>,
) {
    // take the whole panel height, otherwise egui remembers it as "collapsed"
    ui.set_min_height(ui.available_height());
    ui.spacing_mut().item_spacing.y = 0.0;
    let show_plan = s.show_plan && (s.plan.has_any() || s.running.is_some());
    let show_log = !show_plan && (s.show_log || s.results.is_empty());

    // panel header with tabs
    egui::Frame::new().inner_margin(Margin { left: 10, right: 8, top: 3, bottom: 3 }).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.label(RichText::new(t!("results-title")).font(theme::ui_font(theme::text_size::BODY)).strong());
            ui.add_space(10.0);
            if pill_tab(ui, p, None, &t!("results-log"), show_log).clicked() {
                s.show_log = true;
                s.show_plan = false;
            }
            if (s.plan.has_any() || show_plan) && pill_tab(ui, p, Some(Icon::Plan), &t!("results-plan"), show_plan).clicked() {
                s.show_plan = true;
            }
            let mut select = None;
            for (i, r) in s.results.iter().enumerate() {
                let (resp, pin, close) = result_tab(ui, p, r, !show_log && !show_plan && s.active == i);
                if pin {
                    actions.push(Action::PinResult(tab, r.id));
                } else if close || resp.middle_clicked() {
                    actions.push(Action::CloseResult(tab, r.id));
                } else if resp.clicked() {
                    select = Some(i);
                }
                resp.context_menu(|ui| {
                    if ui.button(if r.pinned { t!("results-unpin") } else { t!("results-pin") }).clicked() {
                        actions.push(Action::PinResult(tab, r.id));
                        ui.close();
                    }
                    if ui.button(t!("button-close")).clicked() {
                        actions.push(Action::CloseResult(tab, r.id));
                        ui.close();
                    }
                });
            }
            if let Some(i) = select {
                s.active = i;
                s.show_log = false;
                s.show_plan = false;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                // hide the panel: results remain, Ctrl+R or the next run brings it back
                if icons::button(ui, Icon::Minimize, &t!("results-hide")).clicked() {
                    s.results_hidden = true;
                }
                // after execution the time appears in the editor next to the statement: do not repeat it here
                if let Some((_, started)) = s.running {
                    ui.label(RichText::new(t!("results-running", time = fmt_duration(started.elapsed()))).color(p.weak));
                    ui.add(egui::Spinner::new().size(12.0).color(p.accent));
                }
            });
        });
    });

    if show_plan {
        super::plan_view::show(ui, p, tab, conn, d, s, tint, in_tx, actions);
        return;
    }
    let busy = s.running.is_some();
    let active = if show_log { None } else { s.active.min(s.results.len().saturating_sub(1)).into() };
    let mut edit_cmd = None;
    let mut search = None;
    toolbar(ui, p, tint, |ui| {
        let current = active.and_then(|i| s.results.get(i));
        let page_busy = current.is_some_and(|r| r.loading.is_some());
        let dirty = current.is_some_and(|r| r.grid.is_dirty());
        let replayable = current.is_some_and(|r| r.rs.replayable);
        let refresh_tip = if !replayable && current.is_some() {
            t!("results-refresh-blocked")
        } else if dirty {
            t!("tabs-unsaved")
        } else {
            t!("results-refresh")
        };
        if icons::button_ex(ui, Icon::Refresh, !busy && !page_busy && !dirty && replayable, None, &refresh_tip).clicked()
            && let Some(r) = current
        {
            actions.push(Action::ResultPage { tab, result: r.id, offset: r.offset, page_size: r.page_size });
        }
        if icons::button_ex(ui, Icon::Stop, busy || page_busy, None, &t!("action-stop")).clicked() {
            actions.push(Action::Cancel(tab));
        }
        if let Some(r) = current.filter(|r| r.error.is_none()) {
            icons::separator(ui);
            edit_cmd = edit_buttons(ui, p, &r.grid, result_editing(&r.edit), prod.contains(&r.conn));
            // transaction mode for edits while the result is editable or its session has an open transaction
            if let Some(d) = dtx.filter(|d| d.in_tx || matches!(r.edit, Loadable::Loaded(_))) {
                icons::separator(ui);
                let block = dirty.then(|| t!("tx-commit-dirty"));
                let busy = busy || page_busy || r.grid.is_committing();
                if let Some(cmd) = tx_controls(ui, p, d.mode, d.in_tx, busy, &t!("data-tx-mode-tip"), block) {
                    push_tx(actions, tab, TxPanel::Data(Some(r.id)), cmd);
                }
            }
        }
        // export on the right; the pager shows the row count, the panel header shows the query time
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let exportable = current.is_some_and(|r| r.error.is_none() && r.rs.is_query());
            if icons::button_ex(ui, Icon::Export, exportable, None, &t!("results-export-tip")).clicked()
                && let Some(r) = current
            {
                actions.push(Action::OpenExport { tab, result: Some(r.id) });
            }
            if icons::button_ex(ui, Icon::Copy, current.is_some(), None, &t!("results-copy-page-excel")).clicked()
                && let Some(r) = current
            {
                ui.ctx().copy_text(grid::all_tsv(&r.rs));
                actions.push(Action::Notify(t!("results-copied-rows", n = r.rs.rows.len()), false));
            }
            // data search and column jump as buttons, not only Ctrl+F / Ctrl+G
            icons::separator(ui);
            search = Some(grid::search_buttons(ui, current.filter(|r| r.error.is_none() && r.rs.is_query()).map(|r| &r.grid)));
            if let Some(started) = current.and_then(|r| r.loading) {
                ui.add_space(6.0);
                ui.label(RichText::new(t!("results-loading", time = fmt_duration(started.elapsed()))).color(p.weak));
                ui.add(egui::Spinner::new().size(12.0).color(p.accent));
            } else if let Some(label) = current.and_then(|r| filtered_label(&r.grid, r.rs.rows.len())) {
                ui.add_space(6.0);
                ui.label(RichText::new(label).color(p.weak));
            }
        });
    });

    if show_log {
        log_view(ui, p, s);
        return;
    }
    let Some(i) = active else { return };
    let r = &mut s.results[i];
    let rid = r.id;
    match edit_cmd {
        Some(EditCmd::Row(c)) => r.grid.on_row_command(c),
        Some(EditCmd::Revert) => r.grid.revert_all(),
        Some(EditCmd::ClearFilters) => r.grid.clear_filters(&r.rs),
        Some(EditCmd::Preview) => actions.push(Action::PreviewEdits { tab, result: Some(rid) }),
        Some(EditCmd::Commit) => actions.push(Action::CommitEdits { tab, result: Some(rid) }),
        None => {}
    }
    if let Some(b) = search {
        r.grid.on_search_buttons(b);
    }
    if let Some(e) = &r.error {
        error_box(ui, p, e);
        return;
    }
    r.grid.set_bottom_space(PAGER_SPACE);
    let mut out = grid::show(ui, &r.rs, &mut r.grid, true, &[], result_editing(&r.edit));
    if out.export {
        actions.push(Action::OpenExport { tab, result: Some(rid) });
    }
    grid_requests(actions, tab, Some(rid), &mut out);
    if out.commit {
        actions.push(Action::CommitEdits { tab, result: Some(rid) });
    }
    if let Some((m, err)) = out.notify {
        actions.push(Action::Notify(m, err));
    }
    let pager = paginator(
        ui,
        p,
        egui::Id::unique(("result-pager", tab)),
        out.area,
        r.offset,
        r.rs.rows.len(),
        r.page_size,
        r.rs.truncated,
        r.total,
        busy || r.loading.is_some(),
        r.rs.replayable,
    );
    let (id, offset, ps, shown) = (r.id, r.offset, r.page_size, r.rs.rows.len());
    let page = |offset: usize, page_size: usize| Action::ResultPage { tab, result: id, offset, page_size };
    match pager {
        Some(PagerAction::First) => actions.push(page(0, ps)),
        Some(PagerAction::Prev) => actions.push(page(offset.saturating_sub(ps), ps)),
        // from the row after the last shown one: if page rows were deleted from the DB, the following ones shifted
        // into their place and `offset + ps` would skip them
        Some(PagerAction::Next) => actions.push(page(offset + shown, ps)),
        Some(PagerAction::Last) => match r.total {
            Some(t) if ps > 0 => actions.push(page((t.saturating_sub(1) as usize / ps) * ps, ps)),
            _ => actions.push(Action::ResultCount { tab, result: id, goto_last: true }),
        },
        Some(PagerAction::Size(n)) => actions.push(page(0, n)),
        Some(PagerAction::Count) => actions.push(Action::ResultCount { tab, result: id, goto_last: false }),
        None => {}
    }
}

fn log_view(ui: &mut Ui, p: &Palette, s: &SqlTab) {
    egui::Frame::new().fill(p.editor).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
        ui.set_min_size(ui.available_size());
        ScrollArea::vertical().auto_shrink([false, false]).stick_to_bottom(true).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            if s.log.is_empty() {
                ui.label(RichText::new(t!("results-log-empty")).color(p.weak));
            }
            for l in &s.log {
                ui.horizontal_top(|ui| {
                    ui.label(RichText::new(format!("[{}]", l.time)).font(theme::mono(theme::text_size::COMPACT)).color(p.weak));
                    let color = if l.ok { p.text } else { p.red };
                    ui.add(egui::Label::new(RichText::new(&l.text).font(theme::mono(theme::text_size::COMPACT)).color(color)).wrap());
                });
            }
        });
    });
}

fn columns_result(cols: &[ColumnInfo]) -> ResultSet {
    ResultSet {
        columns: vec!["#".into(), t!("columns-name"), t!("columns-type"), "null".into(), t!("columns-default"), t!("columns-key")],
        rows: cols
            .iter()
            .enumerate()
            .map(|(i, c)| {
                vec![
                    Some((i + 1).to_string()),
                    Some(c.name.clone()),
                    Some(c.data_type.clone()),
                    Some(if c.nullable { t!("columns-nullable-yes") } else { "NOT NULL".into() }),
                    c.default.clone(),
                    Some(if c.primary_key { "PK" } else { "" }.into()),
                ]
            })
            .collect(),
        ..Default::default()
    }
}

/// Table requests to the application: value window, "Copy as", follow foreign key.
/// `result` is the console result (`None` for a table tab).
fn grid_requests(actions: &mut Vec<Action>, tab: u64, result: Option<u64>, out: &mut grid::GridOutput) {
    if let Some(v) = out.open_value.take() {
        let target = v.cell.map(|(row, col)| ValueTarget { tab, result, row, col, generation: v.generation });
        actions.push(Action::OpenValue(ValueWindow::new(v.column, v.value, target, v.nullable, v.json)));
    }
    if let Some(c) = out.copy_as.take() {
        actions.push(Action::CopyAs(tab, result, c));
    }
    if let Some(goto) = out.goto.take() {
        actions.push(Action::FollowKey { tab, result, goto });
    }
    if let Some(value) = out.find_value.take() {
        actions.push(Action::FindValue { tab, result, value });
    }
}

#[allow(clippy::too_many_arguments)]
fn table_tab(
    ui: &mut Ui,
    p: &Palette,
    id: u64,
    t: &mut TableTab,
    d: Dialect,
    tint: Option<Color32>,
    prod: bool,
    dtx: Option<DataTx>,
    actions: &mut Vec<Action>,
) {
    ui.spacing_mut().item_spacing.y = 0.0;
    egui::Frame::new().fill(p.editor).inner_margin(Margin { left: 10, right: 8, top: 4, bottom: 4 }).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let (r, _) = ui.allocate_exact_size(vec2(18.0, 24.0), Sense::hover());
            let icon = if matches!(t.kind, crate::db::TableKind::View | crate::db::TableKind::MatView) { Icon::View } else { Icon::Table };
            icons::paint(ui.painter(), Rect::from_center_size(r.center(), vec2(16.0, 16.0)), icon, icon.color(p));
            ui.label(RichText::new(format!("{}.{}", t.schema, t.table)).font(theme::ui_font(theme::text_size::BODY)).strong());
            ui.label(RichText::new(t.kind.label()).color(p.weak));
            ui.add_space(14.0);
            let before = t.view;
            for (v, label) in
                [(TableView::Data, t!("table-view-data")), (TableView::Columns, t!("table-view-columns")), (TableView::Ddl, "DDL".to_string())]
            {
                if pill_tab(ui, p, None, &label, t.view == v).clicked() {
                    t.view = v;
                }
            }
            if before != t.view {
                actions.push(Action::LoadTableView(id));
            }
        });
    });
    ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top(), Stroke::new(1.0, p.border));

    match t.view {
        TableView::Data => table_data(ui, p, id, t, d, tint, prod, dtx, actions),
        TableView::Columns => match &t.columns {
            Loadable::Loaded(cols) => {
                let rs = columns_result(cols);
                grid::show(ui, &rs, &mut t.cols_grid, true, &[], Editing::No);
            }
            Loadable::Failed(e) => error_box(ui, p, e),
            _ => spinner_box(ui, p),
        },
        TableView::Ddl => match &t.ddl {
            Loadable::Loaded(ddl) => {
                toolbar(ui, p, tint, |ui| {
                    if icons::button(ui, Icon::Copy, &t!("table-copy-ddl")).clicked() {
                        ui.ctx().copy_text(ddl.clone());
                        actions.push(Action::Notify(t!("table-ddl-copied"), false));
                    }
                });
                egui::Frame::new().fill(p.editor).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                    ui.set_min_size(ui.available_size());
                    editor::code_view(ui, ("ddl", id), ddl, d);
                });
            }
            Loadable::Failed(e) => error_box(ui, p, e),
            _ => spinner_box(ui, p),
        },
    }
}

pub(super) fn error_box(ui: &mut Ui, p: &Palette, e: &str) {
    egui::Frame::new().fill(p.editor).inner_margin(12).show(ui, |ui| {
        ui.set_min_size(ui.available_size());
        ScrollArea::vertical().id_salt("err").show(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(e).color(p.red).font(theme::mono(theme::text_size::COMPACT))).selectable(true).wrap());
        });
    });
}

fn spinner_box(ui: &mut Ui, p: &Palette) {
    egui::Frame::new().fill(p.editor).inner_margin(12).show(ui, |ui| {
        ui.set_min_size(ui.available_size());
        ui.add(egui::Spinner::new().size(12.0).color(p.accent));
    });
}

#[allow(clippy::too_many_arguments)]
fn table_data(
    ui: &mut Ui,
    p: &Palette,
    id: u64,
    t: &mut TableTab,
    d: Dialect,
    tint: Option<Color32>,
    prod: bool,
    dtx: Option<DataTx>,
    actions: &mut Vec<Action>,
) {
    let busy = t.running.is_some();
    let dirty = t.grid.is_dirty();
    // where to write edits: both the data (its columns) and the table's column description (key, types)
    if t.edit.is_none()
        && let (Loadable::Loaded(cols), Loadable::Loaded(rs)) = (&t.columns, &t.data)
    {
        t.edit = Some(if matches!(t.kind, TableKind::Table | TableKind::Foreign) {
            // same parsing as for the console: columns are matched by position from SELECT *
            match crate::edit::parse_source(&rs.sql, d) {
                Some(q) if q.table == t.table => EditTarget::build(d, &t.schema, &q, &rs.columns, cols),
                _ => Err(t!("table-cannot-match")),
            }
        } else {
            Err(t!("table-kind-readonly", kind = t.kind.label()))
        });
    }
    let mut edit_cmd = None;
    let mut search = None;
    toolbar(ui, p, tint, |ui| {
        if icons::button_ex(ui, Icon::Refresh, !busy && !dirty, None, &(if dirty { t!("tabs-unsaved") } else { t!("action-refresh") })).clicked() {
            actions.push(Action::LoadTableData(id));
        }
        if icons::button_ex(ui, Icon::Stop, busy, None, &t!("action-stop")).clicked() {
            actions.push(Action::Cancel(id));
        }
        if matches!(t.data, Loadable::Loaded(_)) {
            icons::separator(ui);
            let editing = match &t.edit {
                Some(Ok(target)) => Editing::Yes(target),
                Some(Err(e)) => Editing::ReadOnly(e),
                None => Editing::ReadOnly(t_static!("table-loading-columns")),
            };
            edit_cmd = edit_buttons(ui, p, &t.grid, editing, prod);
            // transaction mode for edits, as in the console result (same button order)
            if let Some(dt) = dtx.filter(|dt| dt.in_tx || matches!(t.edit, Some(Ok(_)))) {
                icons::separator(ui);
                let block = dirty.then(|| t!("tx-commit-dirty"));
                if let Some(cmd) = tx_controls(ui, p, dt.mode, dt.in_tx, busy || t.grid.is_committing(), &t!("data-tx-mode-tip"), block) {
                    push_tx(actions, id, TxPanel::Data(None), cmd);
                }
            }
        }
        icons::separator(ui);
        ui.add_space(4.0);
        ui.label(RichText::new("WHERE").font(theme::mono(theme::text_size::COMPACT)).color(p.kw));
        // in a narrow window the field yields to the buttons on the right (export, copy, search, time)
        let filter_w = (ui.available_width() - 260.0).clamp(140.0, 320.0);
        let resp = ui.add(
            egui::TextEdit::singleline(&mut t.filter).hint_text(t!("table-filter-hint")).desired_width(filter_w).font(egui::TextStyle::Monospace),
        );
        if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) && !busy {
            if dirty {
                actions.push(Action::Notify(t!("tabs-unsaved"), true));
            } else {
                t.page = 0;
                t.count = None;
                actions.push(Action::LoadTableData(id));
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let rs = match &t.data {
                Loadable::Loaded(rs) => Some(rs),
                _ => None,
            };
            if icons::button_ex(ui, Icon::Export, rs.is_some(), None, &t!("results-export-tip")).clicked() {
                actions.push(Action::OpenExport { tab: id, result: None });
            }
            // writes are allowed only into a table, not a view
            if matches!(t.kind, TableKind::Table | TableKind::Foreign) && icons::button(ui, Icon::Import, &t!("import-tip")).clicked() {
                actions.push(Action::OpenImportTab(id));
            }
            if icons::button_ex(ui, Icon::Copy, rs.is_some(), None, &t!("table-copy-page")).clicked()
                && let Some(rs) = rs
            {
                ui.ctx().copy_text(grid::all_tsv(rs));
                actions.push(Action::Notify(t!("results-copied-rows", n = rs.rows.len()), false));
            }
            icons::separator(ui);
            search = Some(grid::search_buttons(ui, rs.map(|_| &t.grid)));
            if let Some((_, started)) = t.running {
                ui.add_space(6.0);
                ui.label(RichText::new(fmt_duration(started.elapsed())).color(p.weak));
                ui.add(egui::Spinner::new().size(12.0).color(p.accent));
            } else if let Some(rs) = rs {
                // the pager shows the row count; here we show the time and the remainder after local filters
                let time = fmt_duration(rs.elapsed);
                let text = match filtered_label(&t.grid, rs.rows.len()) {
                    Some(f) => format!("{f} · {time}"),
                    None => time,
                };
                ui.add_space(6.0);
                ui.label(RichText::new(text).color(p.weak));
            }
        });
    });

    match edit_cmd {
        Some(EditCmd::Row(c)) => t.grid.on_row_command(c),
        Some(EditCmd::Revert) => t.grid.revert_all(),
        Some(EditCmd::ClearFilters) => {
            if let Loadable::Loaded(rs) = &t.data {
                t.grid.clear_filters(rs);
            }
        }
        Some(EditCmd::Preview) => actions.push(Action::PreviewEdits { tab: id, result: None }),
        Some(EditCmd::Commit) => actions.push(Action::CommitEdits { tab: id, result: None }),
        None => {}
    }
    if let Some(b) = search {
        t.grid.on_search_buttons(b);
    }

    match &t.data {
        Loadable::Loaded(rs) => {
            let keys: Vec<String> = match &t.columns {
                Loadable::Loaded(c) => c.iter().filter(|c| c.primary_key).map(|c| c.name.clone()).collect(),
                _ => Vec::new(),
            };
            let editing = match &t.edit {
                Some(Ok(target)) => Editing::Yes(target),
                Some(Err(e)) => Editing::ReadOnly(e),
                None => Editing::ReadOnly(t_static!("table-loading-columns")),
            };
            t.grid.set_bottom_space(PAGER_SPACE);
            let mut out = grid::show(ui, rs, &mut t.grid, false, &keys, editing);
            // nothing has focus (the table was not clicked yet): Ctrl+F in a table tab searches the data
            // (the table handles Ctrl+G itself at any focus)
            if ui.memory(|m| m.focused().is_none() && m.top_modal_layer().is_none()) && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
                t.grid.open_find(ui.ctx());
            }
            if out.export {
                actions.push(Action::OpenExport { tab: id, result: None });
            }
            grid_requests(actions, id, None, &mut out);
            if out.commit {
                actions.push(Action::CommitEdits { tab: id, result: None });
            }
            if let Some((m, err)) = out.notify {
                actions.push(Action::Notify(m, err));
            }
            // server-side sorting: clicking a header → ORDER BY (a reload would lose edits)
            if out.header_clicked.is_some() && dirty {
                actions.push(Action::Notify(t!("tabs-unsaved"), true));
            } else if let Some(c) = out.header_clicked
                && !busy
            {
                // Shift+click adds a column to the sort (ORDER BY a, b), a plain click sorts by one
                crate::gridops::next_sort(&mut t.order, rs.columns[c].clone(), out.header_add);
                t.page = 0;
                actions.push(Action::LoadTableData(id));
            }
            let total = match &t.count {
                Some(Ok(n)) => n.parse::<u64>().ok(),
                _ => None,
            };
            let counting = matches!(&t.count, Some(Ok(n)) if n == "…");
            let mut pager = paginator(
                ui,
                p,
                egui::Id::unique(("table-pager", id)),
                out.area,
                t.page * t.page_size,
                rs.rows.len(),
                t.page_size,
                t.has_next,
                total,
                busy || counting,
                true,
            );
            if dirty && matches!(pager, Some(PagerAction::First | PagerAction::Prev | PagerAction::Next | PagerAction::Last | PagerAction::Size(_))) {
                actions.push(Action::Notify(t!("tabs-unsaved"), true));
                pager = None;
            }
            match pager {
                Some(PagerAction::First) => t.page = 0,
                Some(PagerAction::Prev) => t.page = t.page.saturating_sub(1),
                Some(PagerAction::Next) => t.page += 1,
                Some(PagerAction::Last) => match total {
                    Some(n) if t.page_size > 0 => t.page = n.saturating_sub(1) as usize / t.page_size,
                    _ => {
                        t.goto_last = true;
                        actions.push(Action::CountRows(id));
                    }
                },
                Some(PagerAction::Size(n)) => {
                    t.page_size = n;
                    t.page = 0;
                }
                Some(PagerAction::Count) => actions.push(Action::CountRows(id)),
                None => {}
            }
            if matches!(pager, Some(PagerAction::First | PagerAction::Prev | PagerAction::Next | PagerAction::Size(_)))
                || (matches!(pager, Some(PagerAction::Last)) && !t.goto_last)
            {
                actions.push(Action::LoadTableData(id));
            }
            if let Some(Err(e)) = &t.count {
                ui.painter().text(
                    pos2(out.area.left() + 12.0, out.area.bottom() - 14.0),
                    Align2::LEFT_BOTTOM,
                    t!("table-count-failed", error = e.lines().next().unwrap_or("")),
                    theme::ui_font(theme::text_size::COMPACT),
                    p.red,
                );
            }
        }
        Loadable::Failed(e) => error_box(ui, p, e),
        Loadable::Loading | Loadable::NotLoaded => spinner_box(ui, p),
    }
}

/// Breadcrumbs in the status line.
pub fn breadcrumbs(ui: &mut Ui, p: &Palette, parts: &[String]) {
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            let (r, _) = ui.allocate_exact_size(vec2(12.0, 20.0), Sense::hover());
            icons::paint(ui.painter(), Rect::from_center_size(r.center(), vec2(10.0, 10.0)), Icon::ChevronRight, p.weak);
        }
        ui.label(RichText::new(part).color(if i + 1 == parts.len() { p.text } else { p.weak }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression: the pager stored its position for notifications by calling `ctx` under the `data_mut` lock,
    /// so the first frame with a query result hung forever.
    #[test]
    fn paginator_frame_finishes_and_reports_its_rect() {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let ctx = egui::Context::default();
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1200.0, 700.0))), ..Default::default() };
            let mut rect = None;
            ctx.run_ui(input, |ui| {
                let p = pal(ui.ctx());
                let area = ui.max_rect();
                paginator(ui, &p, egui::Id::unique("pager-test"), area, 0, 500, 500, true, None, false, true);
                rect = pager_rect(ui.ctx());
            })
            .drop_without_applying_deltas();
            tx.send(rect).ok();
        });
        let rect = rx.recv_timeout(std::time::Duration::from_secs(10)).expect("the frame with the pager hung");
        assert!(rect.is_some(), "the pager did not report its position");
    }

    fn tab_rect(id: TabId, x: f32, y: f32) -> (TabId, Rect) {
        (id, Rect::from_min_size(pos2(x, y), vec2(100.0, 30.0)))
    }

    #[test]
    fn tab_drop_slot_follows_rows() {
        // one row: 10..110, 114..214, 218..318
        let row = [tab_rect(1, 10.0, 0.0), tab_rect(2, 114.0, 0.0), tab_rect(3, 218.0, 0.0)];
        let slot = |x: f32, y: f32| tab_drop_slot(&row, pos2(x, y));
        assert_eq!(slot(20.0, 10.0).map(|s| s.0), Some(Some(1)), "left of the first tab's center: before the first");
        let between = slot(200.0, 10.0).expect("there is a slot between the second and third");
        assert_eq!(between.0, Some(3), "between the second and third: before the third");
        assert_eq!(between.1.x, row[2].1.left() - 2.0, "the line is at the third tab's left edge, in the middle of the gap");
        assert_eq!((between.1.y, between.2.y), (0.0, 30.0), "the line spans the row's tab height");
        assert_eq!(slot(400.0, 10.0).map(|s| s.0), Some(None), "right of the last tab: at the end");

        // two rows: the second one below
        let two = [tab_rect(1, 10.0, 0.0), tab_rect(2, 114.0, 0.0), tab_rect(3, 10.0, 30.0), tab_rect(4, 114.0, 30.0)];
        assert_eq!(
            tab_drop_slot(&two, pos2(400.0, 10.0)).map(|s| s.0),
            Some(Some(3)),
            "after the last tab of the first row: before the first of the second"
        );
        assert_eq!(tab_drop_slot(&two, pos2(400.0, 40.0)).map(|s| s.0), Some(None), "right of the last tab of the second row: at the end");
        assert_eq!(tab_drop_slot(&two, pos2(400.0, -50.0)).map(|s| s.0), Some(Some(3)), "above the strip: the first row");
        assert_eq!(tab_drop_slot(&two, pos2(400.0, 200.0)).map(|s| s.0), Some(None), "below the strip: the last row");
        assert_eq!(tab_drop_slot(&[], pos2(0.0, 0.0)), None, "empty list");
    }
}
