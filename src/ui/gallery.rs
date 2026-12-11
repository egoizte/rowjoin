//! Debug: a gallery of interface elements in all states — for the guideline (docs/ui-guidelines.md)
//! and for checking themes. Enabled by ROWJOIN_OPEN_GALLERY=1 in a debug build
//! and shown instead of the main window.
//!
//! Hover and press can't be produced without a mouse, so these states of built-in widgets
//! are drawn by substituting `widgets.inactive` with `hovered`/`active`/`open` — that way egui picks
//! the same colors as on a real hover.

use super::db_badge;
use super::icons::{self, Icon};
use super::theme::{self, Palette, pal};
use super::widgets;
use egui::style::WidgetVisuals;
use egui::{Button, Color32, Rect, RichText, Sense, Ui, Vec2, vec2};
use std::sync::OnceLock;

/// Gallery page: ROWJOIN_OPEN_GALLERY=1 — buttons and fields, =2 — checkboxes, menus, messages, palette.
fn page() -> Option<u8> {
    static PAGE: OnceLock<Option<u8>> = OnceLock::new();
    *PAGE.get_or_init(|| std::env::var("ROWJOIN_OPEN_GALLERY").ok().map(|v| if v.trim() == "2" { 2 } else { 1 }))
}

pub fn enabled() -> bool {
    page().is_some()
}

#[derive(Clone, Copy)]
enum State {
    Normal,
    Hovered,
    Active,
    Open,
    Disabled,
}

const STATES: [(State, &str); 4] =
    [(State::Normal, "normal"), (State::Hovered, "hover"), (State::Active, "press / focus"), (State::Disabled, "disabled")];

/// Draws `add` as if the widget were in state `s`.
fn in_state(ui: &mut Ui, s: State, add: impl FnOnce(&mut Ui)) {
    ui.scope(|ui| {
        let w = ui.visuals().widgets.clone();
        let forced: Option<WidgetVisuals> = match s {
            State::Hovered => Some(w.hovered),
            State::Active => Some(w.active),
            State::Open => Some(w.open),
            State::Normal | State::Disabled => None,
        };
        if let Some(f) = forced {
            ui.visuals_mut().widgets.inactive = f;
        }
        if matches!(s, State::Disabled) {
            ui.disable();
        }
        let own = match s {
            State::Hovered => Some(1),
            State::Active => Some(2),
            _ => None,
        };
        widgets::force_state(own, || add(ui));
    });
}

fn section(ui: &mut Ui, p: &Palette, title: &str) {
    ui.add_space(14.0);
    ui.label(RichText::new(title).font(theme::ui_font(13.0)).strong());
    ui.add_space(4.0);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(r.x_range(), r.center().y, egui::Stroke::new(1.0, p.border));
    ui.add_space(6.0);
}

fn caption(ui: &mut Ui, p: &Palette, text: &str) {
    ui.label(RichText::new(text).font(theme::ui_font(11.0)).color(p.weak));
}

/// Row "name — element in each state".
fn state_row(ui: &mut Ui, p: &Palette, name: &str, mut add: impl FnMut(&mut Ui)) {
    caption(ui, p, name);
    for (s, _) in STATES {
        in_state(ui, s, &mut add);
    }
    ui.end_row();
}

fn header(ui: &mut Ui, p: &Palette) {
    ui.label("");
    for (_, name) in STATES {
        caption(ui, p, name);
    }
    ui.end_row();
}

fn icon_hovered(ui: &mut Ui, p: &Palette, icon: Icon) {
    // mirrors icons::button_ex for a hovered button
    let (rect, _) = ui.allocate_exact_size(vec2(26.0, theme::us(24.0).max(24.0)), Sense::hover());
    ui.painter().rect_filled(rect, 4.0, p.hover);
    icons::paint(ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(16.0)), icon, icon.color(p));
}

fn swatch(ui: &mut Ui, p: &Palette, name: &str, c: Color32) {
    ui.vertical(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(76.0, 30.0), Sense::hover());
        ui.painter().rect(r, 4.0, c, egui::Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
        caption(ui, p, name);
    });
}

pub fn show(ui: &mut Ui) {
    let p = pal(ui.ctx());
    egui::CentralPanel::default().frame(egui::Frame::new().fill(p.panel).inner_margin(16)).show(ui, |ui| {
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.label(RichText::new("Element gallery").font(theme::ui_font(17.0)).strong());
            caption(ui, &p, "Hover and press states of built-in widgets are shown by substituting the style, without a mouse");
            if page() == Some(2) {
                page_two(ui, &p);
                return;
            }

            section(ui, &p, "Buttons");
            egui::Grid::new("g-buttons").spacing([18.0, 10.0]).show(ui, |ui| {
                header(ui, &p);
                state_row(ui, &p, "normal", |ui| {
                    let _ = ui.button("Cancel");
                });
                state_row(ui, &p, "primary (primary_button)", |ui| {
                    let enabled = ui.is_enabled();
                    widgets::primary_button(ui, enabled, "Save");
                });
                state_row(ui, &p, "primary, different text", |ui| {
                    let enabled = ui.is_enabled();
                    widgets::primary_button(ui, enabled, "Export to file");
                });
                state_row(ui, &p, "danger (danger_button)", |ui| {
                    let enabled = ui.is_enabled();
                    widgets::danger_button(ui, enabled, "Delete");
                });
                state_row(ui, &p, "selectable, selected", |ui| {
                    ui.add(Button::selectable(true, "Light"));
                });
                state_row(ui, &p, "selectable, not selected", |ui| {
                    ui.add(Button::selectable(false, "Dark"));
                });
            });

            section(ui, &p, "Toolbar buttons");
            egui::Grid::new("g-icons").spacing([18.0, 10.0]).show(ui, |ui| {
                ui.label("");
                for name in ["normal", "hover", "disabled"] {
                    caption(ui, &p, name);
                }
                ui.end_row();
                let icons = [
                    Icon::Run,
                    Icon::RunScript,
                    Icon::Stop,
                    Icon::Refresh,
                    Icon::Plus,
                    Icon::Edit,
                    Icon::Copy,
                    Icon::Export,
                    Icon::Import,
                    Icon::Filter,
                    Icon::Submit,
                    Icon::Revert,
                ];
                caption(ui, &p, "icons::button_ex");
                ui.horizontal(|ui| {
                    for i in icons {
                        icons::button_ex(ui, i, true, None, "");
                    }
                });
                ui.horizontal(|ui| {
                    for i in icons {
                        icon_hovered(ui, &p, i);
                    }
                });
                ui.horizontal(|ui| {
                    for i in icons {
                        icons::button_ex(ui, i, false, None, "");
                    }
                });
                ui.end_row();
                caption(ui, &p, "icons::text_button,\nicons::separator");
                ui.horizontal(|ui| {
                    icons::text_button(ui, "100 rows", true, true);
                    icons::separator(ui);
                    icons::text_button(ui, "DDL", false, true);
                });
                ui.label("");
                ui.horizontal(|ui| {
                    icons::text_button(ui, "100 rows", true, false);
                });
                ui.end_row();
            });

            section(ui, &p, "DBMS badges (db_badge::paint)");
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 18.0;
                for bg in [None, Some(p.selection), Some(p.hover)] {
                    ui.vertical(|ui| {
                        for badge in db_badge::DbBadge::ALL {
                            let (r, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
                            if let Some(bg) = bg {
                                ui.painter().rect_filled(r, 4.0, bg);
                            }
                            db_badge::paint(ui.painter(), Rect::from_center_size(r.center(), Vec2::splat(16.0)), badge);
                        }
                    });
                }
            });

            section(ui, &p, "Input fields and selection");
            egui::Grid::new("g-inputs").spacing([18.0, 10.0]).show(ui, |ui| {
                header(ui, &p);
                state_row(ui, &p, "TextEdit, empty", |ui| {
                    let mut s = String::new();
                    ui.add(egui::TextEdit::singleline(&mut s).hint_text("filled in automatically").desired_width(170.0));
                });
                state_row(ui, &p, "TextEdit, filled", |ui| {
                    let mut s = "localhost".to_string();
                    ui.add(egui::TextEdit::singleline(&mut s).desired_width(170.0));
                });
                state_row(ui, &p, "ComboBox", |ui| {
                    widgets::combo(ui.next_auto_id()).selected_text("PostgreSQL").width(170.0).show_ui(ui, |_| {});
                });
                state_row(ui, &p, "DragValue", |ui| {
                    let mut v = 5432;
                    ui.add(egui::DragValue::new(&mut v));
                });
                state_row(ui, &p, "widgets::spin", |ui| {
                    let mut v = 2026;
                    let id = ui.next_auto_id();
                    widgets::spin(ui, id, &mut v, 1..=9999, 4, false);
                });
                state_row(ui, &p, "Slider", |ui| {
                    let mut v = 0.6;
                    ui.add(egui::Slider::new(&mut v, 0.0..=1.0).show_value(false));
                });
                caption(ui, &p, "TextEdit focused\n(real focus)");
                let mut s = "select 1".to_string();
                let r = ui.add(egui::TextEdit::singleline(&mut s).desired_width(170.0));
                r.request_focus();
                caption(ui, &p, "ComboBox open\n(style substituted)");
                in_state(ui, State::Open, |ui| {
                    widgets::combo("g-open").selected_text("PostgreSQL").width(170.0).show_ui(ui, |_| {});
                });
                ui.end_row();
            });
        });
    });
}

fn page_two(ui: &mut Ui, p: &Palette) {
    let p = *p;
    {
        {
            section(ui, &p, "Checkboxes and radio buttons");
            egui::Grid::new("g-checks").spacing([18.0, 10.0]).show(ui, |ui| {
                header(ui, &p);
                state_row(ui, &p, "Checkbox, unchecked", |ui| {
                    let mut b = false;
                    widgets::checkbox(ui, &mut b, "Heading");
                });
                state_row(ui, &p, "Checkbox, checked", |ui| {
                    let mut b = true;
                    widgets::checkbox(ui, &mut b, "Heading");
                });
                state_row(ui, &p, "Radio, not selected", |ui| {
                    ui.add(widgets::Radio::new(false, "Current page"));
                });
                state_row(ui, &p, "Radio, selected", |ui| {
                    ui.add(widgets::Radio::new(true, "All rows"));
                });
                state_row(ui, &p, "selectable_label", |ui| {
                    ui.horizontal(|ui| {
                        let _ = ui.selectable_label(true, "Data");
                        let _ = ui.selectable_label(false, "Columns");
                    });
                });
            });

            section(ui, &p, "Menu, tooltip, link, waiting");
            ui.horizontal_top(|ui| {
                egui::Frame::menu(ui.style()).show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.set_width(230.0);
                        let item = |text: &'static str, keys: &'static str| {
                            Button::new(text).shortcut_text(keys).frame_when_inactive(false).min_size(vec2(230.0, 0.0))
                        };
                        ui.add(item("New connection…", ""));
                        in_state(ui, State::Hovered, |ui| {
                            ui.add(item("New SQL console", "Ctrl+]"));
                        });
                        ui.separator();
                        ui.add(item("Settings…", "Ctrl+Alt+S"));
                        ui.add_enabled(false, item("Unavailable item", ""));
                    });
                });
                ui.add_space(16.0);
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_max_width(260.0);
                    ui.label("Run the query under the cursor or the selection (Ctrl+Enter)");
                });
                ui.add_space(16.0);
                ui.vertical(|ui| {
                    let _ = ui.link("Create connection");
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new().size(12.0).color(p.accent));
                        ui.label(RichText::new("loading…").color(p.weak));
                    });
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new().size(12.0).color(p.accent));
                        caption(ui, &p, "spinner inline");
                    });
                });
            });

            section(ui, &p, "Messages");
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(14.0, 18.0), Sense::hover());
                icons::paint(ui.painter(), Rect::from_center_size(r.center(), vec2(12.0, 12.0)), Icon::Check, p.green);
                ui.label(RichText::new("Connected: demo (SQLite 3.46)").color(p.weak));
                ui.add_space(24.0);
                let (r, _) = ui.allocate_exact_size(vec2(14.0, 18.0), Sense::hover());
                icons::paint(ui.painter(), Rect::from_center_size(r.center(), vec2(12.0, 12.0)), Icon::Cross, p.red);
                ui.label(RichText::new("Failed to save settings: no access").color(p.red));
            });
            ui.horizontal(|ui| {
                widgets::status_line(ui, true, "Connection works: SQLite 3.46");
                ui.add_space(24.0);
                ui.label(RichText::new("The file already exists and will be overwritten").color(p.orange));
                ui.add_space(24.0);
                ui.label(RichText::new("explanation in weak color").color(p.weak));
            });

            section(ui, &p, "Palette");
            ui.horizontal_wrapped(|ui| {
                for (name, c) in [
                    ("panel", p.panel),
                    ("editor", p.editor),
                    ("border", p.border),
                    ("input_border", p.input_border),
                    ("hover", p.hover),
                    ("selection", p.selection),
                    ("accent", p.accent),
                    ("row_sel", p.row_sel),
                    ("cell_sel", p.cell_sel),
                    ("cell_changed", p.cell_changed),
                    ("cell_deleted", p.cell_deleted),
                    ("widget", p.widget),
                    ("widget_hover", p.widget_hover),
                    ("widget_active", p.widget_active),
                    ("text", p.text),
                    ("weak", p.weak),
                    ("disabled", p.disabled),
                    ("green", p.green),
                    ("red", p.red),
                    ("orange", p.orange),
                    ("blue", p.blue),
                    ("violet", p.violet),
                ] {
                    swatch(ui, &p, name, c);
                }
            });
        }
    }
}
