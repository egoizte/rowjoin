//! The "Plan" tab of the console results panel: the plan tree with a self-time bar and a row-count
//! estimate error, node details (table, indexes, statistics), tips with ready-made queries, comparison
//! with the previous plan and the server response as-is.

use super::editor;
use super::icons::{self, Icon};
use super::tabs::{editor_id, error_box, pill_tab, toolbar};
use super::theme::{self, Palette};
use crate::app::{Action, PlanState, RunRequest, SqlTab, TableView};
use crate::db::{ConnId, TableKind};
use crate::explain::{self, Level, Node, Plan, fmt_ms, fmt_num, fmt_pages};
use crate::sql::Dialect;
use egui::{Align, Align2, Color32, Layout, Margin, Rect, RichText, ScrollArea, Sense, Stroke, Ui, pos2, vec2};
use std::collections::HashSet;
use std::ops::Range;

/// What to do after rendering (when the plan is back in place and the tab can be touched as a whole).
enum Cmd {
    Select(usize),
    Find(usize),
    Open(usize),
    Insert(String),
    Copy(String),
}

#[allow(clippy::too_many_arguments)]
pub(super) fn show(
    ui: &mut Ui,
    p: &Palette,
    tab: u64,
    conn: Option<ConnId>,
    d: Dialect,
    s: &mut SqlTab,
    tint: Option<Color32>,
    in_tx: bool,
    actions: &mut Vec<Action>,
) {
    let busy = s.running.is_some();
    plan_toolbar(ui, p, tab, d, s, busy, tint, actions);
    if let Some(e) = &s.plan.error {
        error_box(ui, p, e);
        return;
    }
    let Some(plan) = s.plan.current.take() else {
        egui::Frame::new().fill(p.editor).inner_margin(12).show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(12.0).color(p.accent));
                ui.label(RichText::new(t!("plan-building")).color(p.weak));
            });
        });
        return;
    };
    let mut cmds = Vec::new();
    summary(ui, p, &plan);
    if s.plan.raw {
        raw_view(ui, p, &plan);
    } else if s.plan.compare
        && let Some(prev) = s.plan.previous.as_deref()
    {
        compare_view(ui, p, prev, &plan);
    } else {
        egui::Panel::right(egui::Id::unique(("plan-side", tab)))
            .resizable(true)
            .frame(egui::Frame::new().fill(p.panel).inner_margin(Margin::symmetric(10, 8)))
            .default_size(theme::us(360.0))
            .size_range(theme::us(240.0)..=theme::us(640.0))
            .show(ui, |ui| side(ui, p, &plan, &s.plan, conn.is_some(), in_tx, &mut cmds));
        egui::CentralPanel::no_frame()
            .frame(egui::Frame::new().fill(p.editor))
            .show(ui, |ui| tree(ui, p, tab, &plan, &mut s.plan, conn.is_some(), &mut cmds));
    }
    for cmd in cmds {
        match cmd {
            Cmd::Select(i) => select(ui, tab, &plan, &mut s.plan, i),
            Cmd::Find(i) => match find_in_text(&s.text, &plan, s.plan.offset, &plan.nodes[i]) {
                Some(r) => editor::select_bytes(ui.ctx(), editor_id(tab), &s.text, r),
                None => actions.push(Action::Notify(t!("plan-find-missing"), true)),
            },
            Cmd::Open(i) => {
                if let (Some(c), Some((schema, table))) = (conn, table_of(&plan, &plan.nodes[i])) {
                    actions.push(Action::OpenTable { conn: c, schema, table, kind: TableKind::Table, view: TableView::Columns });
                }
            }
            Cmd::Insert(q) => actions.push(Action::InsertSql(tab, q)),
            Cmd::Copy(q) => {
                ui.ctx().copy_text(q);
                actions.push(Action::Notify(t!("plan-copied-query"), false));
            }
        }
    }
    s.plan.current = Some(plan);
}

/// Selects a node: expands its ancestors and scrolls the tree to it.
fn select(ui: &Ui, tab: u64, plan: &Plan, st: &mut PlanState, i: usize) {
    st.selected = Some(i);
    let mut up = plan.nodes.get(i).and_then(|n| n.parent);
    while let Some(j) = up {
        st.collapsed.remove(&j);
        up = plan.nodes[j].parent;
    }
    ui.ctx().data_mut(|m| m.insert_temp(scroll_id(tab), true));
}

fn scroll_id(tab: u64) -> egui::Id {
    egui::Id::unique(("plan-scroll-to", tab))
}

#[allow(clippy::too_many_arguments)]
fn plan_toolbar(ui: &mut Ui, p: &Palette, tab: u64, d: Dialect, s: &mut SqlTab, busy: bool, tint: Option<Color32>, actions: &mut Vec<Action>) {
    let mut rerun: Option<bool> = None;
    let st = &mut s.plan;
    let has_plan = st.current.is_some();
    toolbar(ui, p, tint, |ui| {
        if icons::button_ex(ui, Icon::Refresh, !busy && has_plan, None, &t!("plan-rerun")).clicked() {
            rerun = Some(st.analyze);
        }
        if icons::button_ex(ui, Icon::Stop, busy, None, &t!("action-stop")).clicked() {
            actions.push(Action::Cancel(tab));
        }
        // SQLite does not run the query for a plan — nothing to choose
        if d != Dialect::Sqlite {
            icons::separator(ui);
            ui.spacing_mut().item_spacing.x = 4.0;
            if pill_tab(ui, p, None, &t!("plan-mode-estimate"), !st.analyze).on_hover_text(t!("plan-mode-estimate-tip")).clicked() && st.analyze {
                st.analyze = false;
                rerun = (has_plan && !busy).then_some(false);
            }
            let tip = if d == Dialect::Postgres { t!("plan-mode-analyze-tip-pg") } else { t!("plan-mode-analyze-tip-my") };
            if pill_tab(ui, p, None, &t!("plan-mode-analyze"), st.analyze).on_hover_text(tip).clicked() && !st.analyze {
                st.analyze = true;
                rerun = (has_plan && !busy).then_some(true);
            }
        }
        if st.previous.is_some() {
            icons::separator(ui);
            if pill_tab(ui, p, None, &t!("plan-compare"), st.compare).on_hover_text(t!("plan-compare-tip")).clicked() {
                st.compare = !st.compare;
                st.raw &= !st.compare;
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if icons::button_ex(ui, Icon::Copy, has_plan, None, &t!("plan-copy-raw")).clicked()
                && let Some(plan) = &st.current
            {
                ui.ctx().copy_text(plan.raw.clone());
                actions.push(Action::Notify(t!("plan-copied-raw"), false));
            }
            ui.spacing_mut().item_spacing.x = 4.0;
            if pill_tab(ui, p, None, &t!("plan-raw"), st.raw).clicked() {
                st.raw = !st.raw;
                st.compare &= !st.raw;
            }
        });
    });
    if let (Some(analyze), Some(plan)) = (rerun, &st.current) {
        let offset = st.offset.unwrap_or(0);
        let run = RunRequest {
            statements: vec![plan.sql.clone()],
            titles: vec![None],
            start: Some(offset),
            offsets: vec![offset],
            params_done: true,
            confirmed: true,
            explain: Some(analyze),
            ..Default::default()
        };
        actions.push(Action::RunSql(tab, run));
    }
}

/// Summary line above the tree: time, cost, reads; notes on the plan.
fn summary(ui: &mut Ui, p: &Palette, plan: &Plan) {
    let mut parts: Vec<String> = Vec::new();
    if plan.analyzed {
        if let Some(t) = plan.total_time() {
            parts.push(t!("plan-sum-exec", time = fmt_ms(t)));
        }
    } else {
        parts.push(t!("plan-sum-estimate"));
    }
    if let Some(t) = plan.planning_ms {
        parts.push(t!("plan-sum-planning", time = fmt_ms(t)));
    }
    if let Some(t) = plan.jit_ms {
        parts.push(t!("plan-sum-jit", time = fmt_ms(t)));
    }
    let trig: f64 = plan.triggers.iter().map(|t| t.ms).sum();
    if trig > 0.0 {
        parts.push(t!("plan-sum-triggers", time = fmt_ms(trig)));
    }
    if let Some(c) = plan.root_cost() {
        parts.push(t!("plan-sum-cost", cost = fmt_num(c)));
    }
    if let Some(root) = plan.nodes.first()
        && (root.hit.is_some() || root.read.is_some())
    {
        parts.push(t!("plan-sum-io", read = fmt_pages(root.read.unwrap_or(0.0)), hit = fmt_pages(root.hit.unwrap_or(0.0))));
    }
    egui::Frame::new().fill(p.editor).inner_margin(Margin { left: 12, right: 12, top: 6, bottom: 6 }).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.add(egui::Label::new(RichText::new(parts.join("   ·   ")).font(theme::ui_font(theme::text_size::COMPACT)).color(p.text)).wrap());
        for note in &plan.notes {
            ui.add(egui::Label::new(RichText::new(note).font(theme::ui_font(theme::text_size::CAPTION)).color(p.weak)).wrap());
        }
    });
    let r = ui.available_rect_before_wrap();
    ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, p.border));
}

fn raw_view(ui: &mut Ui, p: &Palette, plan: &Plan) {
    egui::Frame::new().fill(p.editor).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
        ui.set_min_size(ui.available_size());
        ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(&plan.raw).font(theme::mono(theme::text_size::COMPACT)).color(p.text)).selectable(true).extend());
        });
    });
}

// ---------------------------------------------------------------- tree

/// Tree column widths; zero — no such column (the plan has no such data).
struct Cols {
    op: f32,
    bar: f32,
    rows: f32,
    loops: f32,
    cost: f32,
    io: f32,
}

impl Cols {
    fn of(plan: &Plan, width: f32) -> Self {
        let u = theme::us(1.0);
        let bar = if plan.has_time() || plan.has_cost() { 150.0 * u } else { 0.0 };
        let rows = if plan.has_rows() { 170.0 * u } else { 0.0 };
        let loops = if plan.analyzed && plan.nodes.iter().any(|n| n.loops.is_some_and(|l| l > 1.0)) { 70.0 * u } else { 0.0 };
        let cost = if plan.has_cost() { 80.0 * u } else { 0.0 };
        let io = if plan.has_buffers() { 80.0 * u } else { 0.0 };
        let op = (width - bar - rows - loops - cost - io).max(240.0 * u);
        Self { op, bar, rows, loops, cost, io }
    }

    fn total(&self) -> f32 {
        self.op + self.bar + self.rows + self.loops + self.cost + self.io
    }
}

/// A node's share for the bar: self time, and without execution — self cost (the planner's estimate).
fn self_share(plan: &Plan, i: usize) -> f64 {
    let n = &plan.nodes[i];
    if plan.has_time() {
        return plan.share(n);
    }
    let (Some(c), Some(total)) = (n.cost, plan.root_cost()) else { return 0.0 };
    if total <= 0.0 {
        return 0.0;
    }
    let kids: f64 = n.children.iter().filter_map(|&k| plan.nodes[k].cost).sum();
    ((c - kids).max(0.0) / total).min(1.0)
}

fn share_color(p: &Palette, share: f64) -> Color32 {
    if share >= 0.5 {
        p.red
    } else if share >= 0.2 {
        p.orange
    } else {
        p.accent
    }
}

/// The most important tip for a node.
fn node_level(plan: &Plan, i: usize) -> Option<Level> {
    plan.tips.iter().filter(|t| t.node == Some(i)).map(|t| t.level).max()
}

/// Nodes in display order: a tree walk without descendants of collapsed nodes.
fn visible(plan: &Plan, collapsed: &HashSet<usize>) -> Vec<usize> {
    let mut out = Vec::with_capacity(plan.nodes.len());
    let mut stack: Vec<usize> = plan.nodes.iter().enumerate().filter(|(_, n)| n.parent.is_none()).map(|(i, _)| i).rev().collect();
    while let Some(i) = stack.pop() {
        out.push(i);
        if !collapsed.contains(&i) {
            stack.extend(plan.nodes[i].children.iter().rev());
        }
    }
    out
}

fn tree(ui: &mut Ui, p: &Palette, tab: u64, plan: &Plan, st: &mut PlanState, can_open: bool, cmds: &mut Vec<Cmd>) {
    let cols = Cols::of(plan, ui.available_width());
    let row_h = theme::us(22.0);
    let font = theme::ui_font(theme::text_size::COMPACT);
    let caption = theme::ui_font(theme::text_size::CAPTION);
    let indent = theme::us(14.0);
    let mut scroll_to = ui.ctx().data_mut(|m| m.remove_temp::<bool>(scroll_id(tab))).unwrap_or(false);
    ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        let width = cols.total().max(ui.available_width());

        // column headers
        let (hr, _) = ui.allocate_exact_size(vec2(width, row_h), Sense::hover());
        let hp = ui.painter_at(hr);
        hp.rect_filled(hr, 0.0, p.grid_header);
        hp.hline(hr.x_range(), hr.bottom() - 0.5, Stroke::new(1.0, p.grid_line));
        let mut x = hr.left();
        let head = |x: &mut f32, w: f32, text: String, right: bool| {
            if w > 0.0 {
                let (px, align) = if right { (*x + w - 8.0, Align2::RIGHT_CENTER) } else { (*x + 8.0, Align2::LEFT_CENTER) };
                hp.text(pos2(px, hr.center().y), align, text, caption.clone(), p.weak);
                *x += w;
            }
        };
        head(&mut x, cols.op, t!("plan-col-op"), false);
        head(&mut x, cols.bar, if plan.has_time() { t!("plan-col-self") } else { t!("plan-col-self-cost") }, false);
        head(&mut x, cols.rows, if plan.analyzed { t!("plan-col-rows") } else { t!("plan-col-est-rows") }, true);
        head(&mut x, cols.loops, t!("plan-col-loops"), true);
        head(&mut x, cols.cost, t!("plan-col-cost"), true);
        head(&mut x, cols.io, t!("plan-col-io"), true);

        for i in visible(plan, &st.collapsed) {
            let n = &plan.nodes[i];
            let (rect, resp) = ui.allocate_exact_size(vec2(width, row_h), Sense::click());
            let painter = ui.painter_at(rect);
            let selected = st.selected == Some(i);
            if selected {
                painter.rect_filled(rect, 0.0, p.row_sel);
            } else if resp.hovered() {
                painter.rect_filled(rect, 0.0, p.hover);
            }
            if selected && scroll_to {
                ui.scroll_to_rect(rect, Some(Align::Center));
                scroll_to = false;
            }
            let cy = rect.center().y;

            // operation: indent by depth, arrow, tip mark, name, table, index
            let mut x = rect.left() + 6.0 + n.depth as f32 * indent;
            let arrow = Rect::from_center_size(pos2(x + 6.0, cy), vec2(12.0, 12.0));
            if !n.children.is_empty() {
                let icon = if st.collapsed.contains(&i) { Icon::ChevronRight } else { Icon::ChevronDown };
                icons::paint(&painter, arrow, icon, p.weak);
            }
            x += 16.0;
            let op_clip = Rect::from_min_max(pos2(x, rect.top()), pos2(rect.left() + cols.op - 6.0, rect.bottom()));
            let cp = painter.with_clip_rect(op_clip);
            if let Some(level) = node_level(plan, i) {
                let (icon, color) = if level == Level::Warning { (Icon::Warning, p.orange) } else { (Icon::Info, p.blue) };
                icons::paint(&cp, Rect::from_center_size(pos2(x + 6.0, cy), vec2(13.0, 13.0)), icon, color);
                x += 18.0;
            }
            let color = if n.never_executed { p.weak } else { p.text };
            let r = cp.text(pos2(x, cy), Align2::LEFT_CENTER, &n.op, font.clone(), color);
            x = r.right() + 8.0;
            if let Some(label) = n.rel_label().filter(|_| !op_names_table(n)) {
                let r = cp.text(pos2(x, cy), Align2::LEFT_CENTER, label, font.clone(), p.blue);
                x = r.right() + 8.0;
            }
            if let Some(ix) = n.index.as_ref().filter(|ix| !n.op.contains(ix.as_str())) {
                let r = cp.text(pos2(x, cy), Align2::LEFT_CENTER, ix, font.clone(), p.weak);
                x = r.right() + 8.0;
            }
            if n.never_executed {
                cp.text(pos2(x, cy), Align2::LEFT_CENTER, t!("plan-never-executed"), caption.clone(), p.weak);
            }

            let mut cx = rect.left() + cols.op;
            // self-time bar (or cost)
            if cols.bar > 0.0 {
                let share = self_share(plan, i);
                let track = Rect::from_min_size(pos2(cx + 8.0, cy - 3.0), vec2(theme::us(56.0), 6.0));
                painter.rect_filled(track, 2.0, p.grid_line);
                if share > 0.0 {
                    let w = (track.width() * share as f32).max(2.0);
                    painter.rect_filled(Rect::from_min_size(track.min, vec2(w, track.height())), 2.0, share_color(p, share));
                }
                let text = match n.self_time {
                    Some(t) if plan.has_time() => fmt_ms(t),
                    _ => t!("plan-pct", v = fmt_num((share * 100.0).round())),
                };
                painter.text(pos2(track.right() + 8.0, cy), Align2::LEFT_CENTER, text, font.clone(), if share >= 0.2 { p.text } else { p.weak });
                cx += cols.bar;
            }
            // rows: actual, estimate and how many times the planner was off
            if cols.rows > 0.0 {
                let right = cx + cols.rows - 8.0;
                let loops = n.loops.unwrap_or(1.0).max(1.0);
                let est = n.est_rows.map(|e| e * loops);
                if plan.analyzed && !n.never_executed && n.rows.is_some() {
                    let mut x = right;
                    if let Some((factor, under)) = n.misestimate().filter(|(f, _)| *f >= 10.0) {
                        let color = if factor >= 100.0 { p.red } else { p.orange };
                        let badge = format!("×{}{}", fmt_num(factor.round()), if under { "↑" } else { "↓" });
                        let r = painter.text(pos2(x, cy), Align2::RIGHT_CENTER, badge, caption.clone(), color);
                        x = r.left() - 6.0;
                    }
                    if let Some(e) = est {
                        let r = painter.text(pos2(x, cy), Align2::RIGHT_CENTER, format!("/ {}", fmt_num(e)), font.clone(), p.weak);
                        x = r.left() - 4.0;
                    }
                    painter.text(pos2(x, cy), Align2::RIGHT_CENTER, fmt_num(n.total_rows().unwrap_or(0.0)), font.clone(), p.text);
                } else if let Some(e) = est {
                    painter.text(pos2(right, cy), Align2::RIGHT_CENTER, format!("≈ {}", fmt_num(e)), font.clone(), p.weak);
                }
                cx += cols.rows;
            }
            let mut num_col = |w: f32, v: Option<String>, color: Color32| {
                if w > 0.0 {
                    if let Some(v) = v {
                        painter.text(pos2(cx + w - 8.0, cy), Align2::RIGHT_CENTER, v, font.clone(), color);
                    }
                    cx += w;
                }
            };
            num_col(cols.loops, n.loops.filter(|l| *l != 1.0).map(fmt_num), p.text);
            num_col(cols.cost, n.cost.map(fmt_num), p.weak);
            let io = match (n.self_hit, n.self_read) {
                (None, None) => None,
                (h, r) => Some(h.unwrap_or(0.0) + r.unwrap_or(0.0)).filter(|v| *v > 0.0),
            };
            num_col(cols.io, io.map(fmt_pages), if n.self_read.unwrap_or(0.0) > 0.0 { p.orange } else { p.weak });

            // clicking the arrow collapses, clicking the row selects; double-clicking finds the table in the query
            if resp.clicked() {
                let on_arrow = resp.interact_pointer_pos().is_some_and(|q| arrow.expand(4.0).contains(q));
                if on_arrow && !n.children.is_empty() {
                    if !st.collapsed.remove(&i) {
                        st.collapsed.insert(i);
                    }
                } else {
                    st.selected = Some(i);
                }
            }
            if resp.double_clicked() && n.rel.is_some() {
                cmds.push(Cmd::Find(i));
            }
            resp.context_menu(|ui| {
                if n.rel.is_some() {
                    if ui.button(t!("plan-find")).clicked() {
                        cmds.push(Cmd::Find(i));
                        ui.close();
                    }
                    if can_open && table_of(plan, n).is_some() && ui.button(t!("plan-open-table")).clicked() {
                        cmds.push(Cmd::Open(i));
                        ui.close();
                    }
                    ui.separator();
                }
                if ui.button(t!("plan-expand-all")).clicked() {
                    st.collapsed.clear();
                    ui.close();
                }
                if ui.button(t!("plan-collapse-all")).clicked() {
                    st.collapsed = plan.nodes.iter().enumerate().filter(|(_, n)| n.depth > 0 && !n.children.is_empty()).map(|(i, _)| i).collect();
                    ui.close();
                }
            });
        }
    });
}

/// The operation name already names the table (MySQL: "Table scan on o", SQLite: "SCAN o") — a label with the real
/// name is needed only if the table appears there under an alias.
fn op_names_table(n: &Node) -> bool {
    let Some(r) = &n.rel else { return false };
    let words: Vec<&str> = n.op.split(|c: char| !(c.is_alphanumeric() || c == '_')).collect();
    words.contains(&r.name.as_str()) && r.alias.as_ref().is_none_or(|a| *a == r.name)
}

/// Schema and table name of the node for "Open table".
fn table_of(plan: &Plan, n: &Node) -> Option<(String, String)> {
    let st = plan.stats_of(n)?;
    Some((st.schema.clone(), st.name.clone()))
}

/// Where in the console text the node's table is: the place in the plan query plus the start of the query in the text.
/// If the text was edited so the query is no longer in it — `None`.
fn find_in_text(text: &str, plan: &Plan, offset: Option<usize>, n: &Node) -> Option<Range<usize>> {
    let rel = n.rel.as_ref()?;
    let base = offset.and_then(|o| text.get(o..).and_then(|rest| rest.find(&plan.sql)).map(|i| o + i)).or_else(|| text.find(&plan.sql))?;
    let same = |a: &str, b: &str| if plan.dialect == Dialect::Postgres { a == b } else { a.eq_ignore_ascii_case(b) };
    let mentions = crate::complete::table_mentions(&plan.sql, plan.dialect);
    let m = mentions
        .iter()
        .find(|m| matches!((&rel.alias, &m.alias), (Some(a), Some(b)) if same(a, b)))
        .or_else(|| mentions.iter().find(|m| same(&m.name, &rel.name)))?;
    Some(base + m.range.start..base + m.range.end)
}

// ---------------------------------------------------------------- details and tips

fn side(ui: &mut Ui, p: &Palette, plan: &Plan, st: &PlanState, can_open: bool, in_tx: bool, cmds: &mut Vec<Cmd>) {
    ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        match st.selected.and_then(|i| plan.nodes.get(i).map(|n| (i, n))) {
            Some((i, n)) => details(ui, p, plan, i, n, can_open, cmds),
            None => {
                ui.add(egui::Label::new(RichText::new(t!("plan-details-empty")).color(p.weak)).wrap());
            }
        }
        ui.add_space(4.0);
        let r = ui.available_rect_before_wrap();
        ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, p.border));
        ui.add_space(6.0);
        tips_list(ui, p, plan, st, in_tx, cmds);
    });
}

fn heading(ui: &mut Ui, p: &Palette, text: String) {
    ui.label(RichText::new(text).font(theme::ui_font(theme::text_size::BODY)).strong().color(p.text));
}

fn details(ui: &mut Ui, p: &Palette, plan: &Plan, i: usize, n: &Node, can_open: bool, cmds: &mut Vec<Cmd>) {
    let compact = theme::ui_font(theme::text_size::COMPACT);
    let mono = theme::mono(theme::text_size::COMPACT);
    heading(ui, p, n.op.clone());
    if let Some(label) = n.rel_label() {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(label).font(compact.clone()).color(p.blue));
            if let Some(ix) = &n.index {
                ui.label(RichText::new(ix).font(compact.clone()).color(p.weak));
            }
        });
        ui.horizontal(|ui| {
            if ui.button(RichText::new(t!("plan-find")).font(compact.clone())).on_hover_text(t!("plan-find-tip")).clicked() {
                cmds.push(Cmd::Find(i));
            }
            if can_open && table_of(plan, n).is_some() && ui.button(RichText::new(t!("plan-open-table")).font(compact.clone())).clicked() {
                cmds.push(Cmd::Open(i));
            }
        });
    }
    if let Some(help) = explain::op_help(n) {
        ui.add(egui::Label::new(RichText::new(help).font(compact.clone()).color(p.weak)).wrap());
    }

    // node numbers
    let mut rows: Vec<(String, String, Color32)> = Vec::new();
    if let Some(t) = n.time {
        rows.push((t!("plan-d-time"), fmt_ms(t), p.text));
    }
    if let Some(t) = n.self_time {
        let share = plan.share(n);
        rows.push((t!("plan-d-self"), format!("{} · {}", fmt_ms(t), t!("plan-pct", v = fmt_num((share * 100.0).round()))), share_color(p, share)));
    }
    if let Some(r) = n.total_rows().filter(|_| plan.analyzed) {
        rows.push((t!("plan-d-rows"), fmt_num(r), p.text));
    }
    if let Some(e) = n.est_rows {
        let total = e * n.loops.unwrap_or(1.0).max(1.0);
        let mut v = fmt_num(total);
        if let Some((f, under)) = n.misestimate().filter(|(f, _)| *f >= 2.0) {
            v.push_str(&format!(
                "  ({})",
                if under { t!("plan-d-under", factor = fmt_num(f.round())) } else { t!("plan-d-over", factor = fmt_num(f.round())) }
            ));
        }
        let color = match n.misestimate() {
            Some((f, _)) if f >= 100.0 => p.red,
            Some((f, _)) if f >= 10.0 => p.orange,
            _ => p.text,
        };
        rows.push((t!("plan-d-est"), v, color));
    }
    if let Some(l) = n.loops {
        rows.push((t!("plan-d-loops"), fmt_num(l), p.text));
    }
    if let Some(c) = n.cost {
        rows.push((t!("plan-d-cost"), fmt_num(c), p.text));
    }
    if let Some(r) = n.removed {
        rows.push((t!("plan-d-removed"), fmt_num(r), if r >= 1000.0 { p.orange } else { p.text }));
    }
    if n.self_hit.is_some() || n.self_read.is_some() {
        let v = format!("{} / {}", fmt_pages(n.self_hit.unwrap_or(0.0)), fmt_pages(n.self_read.unwrap_or(0.0)));
        rows.push((t!("plan-d-io"), v, p.text));
    }
    if !rows.is_empty() {
        egui::Grid::new(("plan-node-nums", i)).num_columns(2).spacing(vec2(12.0, 3.0)).show(ui, |ui| {
            for (k, v, color) in rows {
                ui.label(RichText::new(k).font(compact.clone()).color(p.weak));
                ui.label(RichText::new(v).font(compact.clone()).color(color));
                ui.end_row();
            }
        });
    }
    if let Some(f) = &n.filter {
        ui.label(RichText::new(t!("plan-d-filter")).font(compact.clone()).color(p.weak));
        code_block(ui, p, f);
    }

    // table: size, statistics, indexes
    if let Some(ts) = plan.stats_of(n) {
        let mut line = match (ts.rows, ts.bytes) {
            (Some(r), Some(b)) => t!("plan-d-table-stats", rows = fmt_num(r), size = explain::fmt_bytes(b)),
            (Some(r), None) => t!("plan-d-table-rows", rows = fmt_num(r)),
            _ => String::new(),
        };
        if let Some(when) = &ts.last_analyze {
            if !line.is_empty() {
                line.push_str(" · ");
            }
            line.push_str(&t!("plan-d-analyzed", when = when.clone()));
        } else if ts.never_analyzed {
            if !line.is_empty() {
                line.push_str(" · ");
            }
            line.push_str(&t!("plan-d-never-analyzed"));
        }
        ui.label(RichText::new(t!("plan-d-table")).font(compact.clone()).color(p.weak));
        if !line.is_empty() {
            ui.add(egui::Label::new(RichText::new(line).font(compact.clone()).color(p.text)).wrap());
        }
        if ts.indexes.is_empty() {
            ui.label(RichText::new(t!("plan-d-no-indexes")).font(compact.clone()).color(p.weak));
        } else {
            ui.label(RichText::new(t!("plan-d-indexes")).font(compact.clone()).color(p.weak));
            for ix in &ts.indexes {
                let used = n.index.as_deref().is_some_and(|u| u.eq_ignore_ascii_case(&ix.name));
                let text = format!("{} ({})", ix.name, ix.columns.join(", "));
                ui.add(egui::Label::new(RichText::new(text).font(mono.clone()).color(if used { p.green } else { p.text })).wrap());
            }
        }
    }

    // the node's other properties, as the DBMS named them
    if !n.props.is_empty() {
        egui::CollapsingHeader::new(RichText::new(t!("plan-d-props")).font(compact.clone()).color(p.weak)).id_salt(("plan-props", i)).show(
            ui,
            |ui| {
                egui::Grid::new(("plan-props-grid", i)).num_columns(2).spacing(vec2(10.0, 2.0)).show(ui, |ui| {
                    for (k, v) in &n.props {
                        ui.label(RichText::new(k).font(theme::ui_font(theme::text_size::CAPTION)).color(p.weak));
                        ui.add(egui::Label::new(RichText::new(v).font(theme::mono(theme::text_size::CAPTION)).color(p.text)).wrap());
                        ui.end_row();
                    }
                });
            },
        );
    }
}

fn code_block(ui: &mut Ui, p: &Palette, text: &str) {
    egui::Frame::new().fill(p.editor).stroke(Stroke::new(1.0, p.border)).corner_radius(4.0).inner_margin(6.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.add(egui::Label::new(RichText::new(text).font(theme::mono(theme::text_size::COMPACT)).color(p.text)).selectable(true).wrap());
    });
}

/// `in_tx` — a transaction is open in the console session: commands that do not run inside it get a warning.
fn tips_list(ui: &mut Ui, p: &Palette, plan: &Plan, st: &PlanState, in_tx: bool, cmds: &mut Vec<Cmd>) {
    let compact = theme::ui_font(theme::text_size::COMPACT);
    heading(ui, p, format!("{} ({})", t!("plan-tips"), plan.tips.len()));
    if plan.tips.is_empty() {
        ui.add(egui::Label::new(RichText::new(t!("plan-tips-none")).font(compact.clone()).color(p.weak)).wrap());
        return;
    }
    // tips for the selected node first
    let mut order: Vec<usize> = (0..plan.tips.len()).collect();
    order.sort_by_key(|&k| plan.tips[k].node != st.selected || st.selected.is_none());
    for k in order {
        let tip = &plan.tips[k];
        let mine = st.selected.is_some() && tip.node == st.selected;
        let fill = if mine { p.row_sel } else { p.editor };
        egui::Frame::new().fill(fill).stroke(Stroke::new(1.0, p.border)).corner_radius(6.0).inner_margin(8.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.horizontal_top(|ui| {
                let (icon, color) = if tip.level == Level::Warning { (Icon::Warning, p.orange) } else { (Icon::Info, p.blue) };
                let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                icons::paint(ui.painter(), r, icon, color);
                ui.vertical(|ui| {
                    ui.add(egui::Label::new(RichText::new(&tip.text).font(compact.clone()).color(p.text)).wrap());
                    if let Some(i) = tip.node
                        && let Some(n) = plan.nodes.get(i)
                    {
                        let label = match n.rel_label() {
                            Some(t) if !op_names_table(n) => format!("{} {t}", n.op),
                            _ => n.op.clone(),
                        };
                        let link = ui.add(
                            egui::Label::new(RichText::new(format!("→ {label}")).font(theme::ui_font(theme::text_size::CAPTION)).color(p.accent))
                                .truncate()
                                .sense(Sense::click()),
                        );
                        if link.clicked() {
                            cmds.push(Cmd::Select(i));
                        }
                        link.on_hover_cursor(egui::CursorIcon::PointingHand);
                    }
                    if let Some(fix) = &tip.fix {
                        code_block(ui, p, fix);
                        if in_tx && needs_no_transaction(fix, plan.dialect) {
                            ui.horizontal_top(|ui| {
                                let (r, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                                icons::paint(ui.painter(), r, Icon::Warning, p.orange);
                                ui.add(egui::Label::new(RichText::new(t!("plan-tip-open-tx")).font(compact.clone()).color(p.orange)).wrap());
                            });
                        }
                        ui.horizontal(|ui| {
                            if ui
                                .button(RichText::new(t!("plan-tip-insert")).font(compact.clone()))
                                .on_hover_text(t!("plan-tip-insert-tip"))
                                .clicked()
                            {
                                cmds.push(Cmd::Insert(fix.clone()));
                            }
                            if ui.button(RichText::new(t!("plan-tip-copy")).font(compact.clone())).clicked() {
                                cmds.push(Cmd::Copy(fix.clone()));
                            }
                        });
                    }
                });
            });
        });
    }
}

/// A tip's ready-made SQL will not run inside a transaction (`CREATE INDEX CONCURRENTLY`). The console's manual
/// mode does not open a transaction before such a command itself (`sql::outside_transaction`), but an already open one blocks it.
fn needs_no_transaction(fix: &str, d: Dialect) -> bool {
    crate::sql::split(fix, d).iter().any(|q| crate::sql::outside_transaction(&fix[q.start..q.end]))
}

// ---------------------------------------------------------------- comparison

fn compare_view(ui: &mut Ui, p: &Palette, before: &Plan, after: &Plan) {
    let compact = theme::ui_font(theme::text_size::COMPACT);
    egui::Frame::new().fill(p.editor).inner_margin(Margin::symmetric(14, 10)).show(ui, |ui| {
        ui.set_min_size(ui.available_size());
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            let norm = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
            if norm(&before.sql) != norm(&after.sql) {
                ui.add(egui::Label::new(RichText::new(t!("plan-cmp-other-query")).font(compact.clone()).color(p.orange)).wrap());
            }
            if before.analyzed != after.analyzed {
                ui.add(egui::Label::new(RichText::new(t!("plan-cmp-mixed")).font(compact.clone()).color(p.orange)).wrap());
            }
            let root = |pl: &Plan| pl.nodes.first().cloned().unwrap_or_default();
            let (rb, ra) = (root(before), root(after));
            // name, before, after, format
            type Metric = (String, Option<f64>, Option<f64>, fn(f64) -> String);
            let metrics: Vec<Metric> = vec![
                (t!("plan-cmp-exec"), before.total_time().filter(|_| before.analyzed), after.total_time().filter(|_| after.analyzed), fmt_ms),
                (t!("plan-cmp-planning"), before.planning_ms, after.planning_ms, fmt_ms),
                (t!("plan-cmp-cost"), before.root_cost(), after.root_cost(), fmt_num),
                (t!("plan-cmp-read"), rb.read, ra.read, fmt_pages),
                (t!("plan-cmp-hit"), rb.hit, ra.hit, fmt_pages),
                (t!("plan-cmp-rows"), rb.total_rows().filter(|_| before.analyzed), ra.total_rows().filter(|_| after.analyzed), fmt_num),
            ];
            egui::Grid::new("plan-compare").num_columns(4).spacing(vec2(24.0, 6.0)).show(ui, |ui| {
                for h in [t!("plan-cmp-metric"), t!("plan-cmp-before"), t!("plan-cmp-after"), t!("plan-cmp-change")] {
                    ui.label(RichText::new(h).font(theme::ui_font(theme::text_size::CAPTION)).color(p.weak));
                }
                ui.end_row();
                for (name, b, a, f) in metrics {
                    if b.is_none() && a.is_none() {
                        continue;
                    }
                    ui.label(RichText::new(name).font(compact.clone()).color(p.text));
                    ui.label(RichText::new(b.map(f).unwrap_or_else(|| "—".into())).font(compact.clone()).color(p.text));
                    ui.label(RichText::new(a.map(f).unwrap_or_else(|| "—".into())).font(compact.clone()).color(p.text));
                    let (text, color) = match (b, a) {
                        (Some(b), Some(a)) if b > 0.0 => {
                            // the sign — by the rounded value: do not show "−0 %"
                            let ch = ((a - b) / b * 100.0).round();
                            let sign = if ch > 0.0 {
                                "+"
                            } else if ch < 0.0 {
                                "−"
                            } else {
                                ""
                            };
                            let color = if ch <= -10.0 {
                                p.green
                            } else if ch >= 10.0 {
                                p.red
                            } else {
                                p.weak
                            };
                            (format!("{sign}{}", t!("plan-pct", v = fmt_num(ch.abs()))), color)
                        }
                        _ => ("—".to_string(), p.weak),
                    };
                    ui.label(RichText::new(text).font(compact.clone()).color(color));
                    ui.end_row();
                }
            });

            heading(ui, p, t!("plan-cmp-access"));
            let changes = explain::access_changes(before, after);
            if changes.is_empty() {
                ui.label(RichText::new(t!("plan-cmp-access-same")).font(compact.clone()).color(p.weak));
            } else {
                egui::Grid::new("plan-compare-access").num_columns(3).spacing(vec2(24.0, 4.0)).show(ui, |ui| {
                    for (table, was, now) in changes {
                        ui.label(RichText::new(table).font(compact.clone()).color(p.blue));
                        ui.label(RichText::new(was).font(compact.clone()).color(p.weak));
                        let better = now.contains("Index") || now.contains("index") || now.contains("SEARCH");
                        ui.label(RichText::new(format!("→ {now}")).font(compact.clone()).color(if better { p.green } else { p.text }));
                        ui.end_row();
                    }
                });
            }

            // the heaviest nodes "before" and "after": what changed in the time distribution
            let top = |pl: &Plan| -> Vec<(String, f64)> {
                let mut v: Vec<(String, f64)> = pl
                    .nodes
                    .iter()
                    .enumerate()
                    .map(|(i, n)| {
                        let label = match n.rel_label() {
                            Some(t) if !op_names_table(n) => format!("{} {t}", n.op),
                            _ => n.op.clone(),
                        };
                        (label, self_share(pl, i))
                    })
                    .filter(|(_, s)| *s >= 0.05)
                    .collect();
                v.sort_by(|a, b| b.1.total_cmp(&a.1));
                v.truncate(5);
                v
            };
            let (tb, ta) = (top(before), top(after));
            if !tb.is_empty() || !ta.is_empty() {
                heading(ui, p, t!("plan-cmp-heavy"));
                egui::Grid::new("plan-compare-heavy").num_columns(2).spacing(vec2(32.0, 4.0)).show(ui, |ui| {
                    ui.label(RichText::new(t!("plan-cmp-before")).font(theme::ui_font(theme::text_size::CAPTION)).color(p.weak));
                    ui.label(RichText::new(t!("plan-cmp-after")).font(theme::ui_font(theme::text_size::CAPTION)).color(p.weak));
                    ui.end_row();
                    for k in 0..tb.len().max(ta.len()) {
                        for side in [&tb, &ta] {
                            match side.get(k) {
                                Some((label, share)) => {
                                    let text = format!("{} · {}", t!("plan-pct", v = fmt_num((share * 100.0).round())), label);
                                    ui.label(RichText::new(text).font(compact.clone()).color(share_color(p, *share)));
                                }
                                None => {
                                    ui.label("");
                                }
                            }
                        }
                        ui.end_row();
                    }
                });
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::explain::{OpKind, Rel};

    fn node(op: &str, parent: Option<usize>, depth: usize) -> Node {
        Node { op: op.into(), parent, depth, ..Default::default() }
    }

    fn sample() -> Plan {
        let raw = r#"[{"Plan": {"Node Type": "Hash Join", "Join Type": "Inner", "Total Cost": 100, "Plan Rows": 10,
            "Plans": [
              {"Node Type": "Seq Scan", "Relation Name": "orders", "Alias": "o", "Total Cost": 60, "Plan Rows": 1000},
              {"Node Type": "Hash", "Total Cost": 30, "Plan Rows": 10,
               "Plans": [{"Node Type": "Seq Scan", "Relation Name": "customers", "Alias": "c", "Total Cost": 25, "Plan Rows": 10}]}
            ]}}]"#;
        let mut plan = explain::parse_pg(raw, false).unwrap();
        plan.sql = "select * from orders o join customers c on c.id = o.customer_id".into();
        plan
    }

    #[test]
    fn collapsed_subtrees_are_hidden() {
        let plan = sample();
        assert_eq!(visible(&plan, &HashSet::new()), vec![0, 1, 2, 3]);
        assert_eq!(visible(&plan, &HashSet::from([2])), vec![0, 1, 2]);
        assert_eq!(visible(&plan, &HashSet::from([0])), vec![0]);
    }

    #[test]
    fn estimate_bar_uses_own_cost() {
        let plan = sample();
        // join: 100 − 60 − 30 = 10 out of 100
        assert!((self_share(&plan, 0) - 0.10).abs() < 1e-9);
        assert!((self_share(&plan, 1) - 0.60).abs() < 1e-9);
        assert!((self_share(&plan, 2) - 0.05).abs() < 1e-9);
    }

    #[test]
    fn table_is_found_in_the_console_text() {
        let plan = sample();
        let text = format!("select 1;\n\nEXPLAIN {};\n", plan.sql);
        let offset = text.find("EXPLAIN");
        let r = find_in_text(&text, &plan, offset, &plan.nodes[3]).unwrap();
        assert_eq!(&text[r], "customers");
        let r = find_in_text(&text, &plan, offset, &plan.nodes[1]).unwrap();
        assert_eq!(&text[r], "orders");
        // the query is no longer in the text
        assert_eq!(find_in_text("select 2", &plan, Some(0), &plan.nodes[1]), None);
    }

    #[test]
    fn operation_that_names_the_table() {
        let mut n = node("Table scan on o", None, 0);
        n.rel = Some(Rel { schema: None, name: "orders".into(), alias: Some("o".into()) });
        assert!(!op_names_table(&n), "alias in the name — a label with the real name is needed");
        n.rel = Some(Rel { schema: None, name: "o".into(), alias: None });
        assert!(op_names_table(&n));
        let n = Node { kind: OpKind::FullScan, ..node("Seq Scan", None, 0) };
        assert!(!op_names_table(&n));
    }

    #[test]
    fn commands_that_an_open_transaction_breaks() {
        let pg = Dialect::Postgres;
        assert!(needs_no_transaction("CREATE INDEX CONCURRENTLY orders_status_idx ON public.orders (status);", pg));
        assert!(needs_no_transaction("VACUUM public.orders;", pg));
        assert!(!needs_no_transaction("CREATE INDEX orders_status_idx ON shop.orders (status);", pg));
        assert!(!needs_no_transaction("ANALYZE public.orders;", pg));
        assert!(!needs_no_transaction("SET work_mem = '64MB';", pg));
    }
}
