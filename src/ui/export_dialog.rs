//! The "Export data" dialog: format, its settings, which rows, the file and a preview (like DataGrip).

use super::editor;
use super::grid;
use super::icons::{self, Icon};
use super::theme::{self, Palette, pal};
use super::widgets::{self, keys};
use crate::app::TabId;
use crate::db::Cell;
use crate::edit::ValueKind;
use crate::export::{self, Delimiter, Format, Prefs, Spec};
use crate::sql::Dialect;
use egui::{Align, Id, Key, Layout, Modal, Modifiers, RichText, Sense, Stroke, Ui, vec2};
use std::path::PathBuf;

/// Rows in the preview.
pub const PREVIEW_ROWS: usize = 10;
const LEFT_W: f32 = 340.0;
const BODY_H: f32 = 470.0;

/// What is exported: everything the dialog needs to know about the result.
pub struct Source {
    pub tab: TabId,
    /// Tab of the SQL console result; None — a table tab
    pub result: Option<u64>,
    pub title: String,
    pub dialect: Dialect,
    pub columns: Vec<String>,
    /// Column types from table metadata (None — unknown)
    pub known: Vec<Option<ValueKind>>,
    /// Default table for INSERT / UPDATE
    pub table: String,
    /// Default key columns for UPDATE
    pub key: Vec<usize>,
    pub sql: String,
    /// First rows in display order — for the preview
    pub sample: Vec<Vec<Cell>>,
    /// Column types over all loaded rows (so the preview matches the export)
    pub kinds: Vec<ValueKind>,
    /// How many rows are visible now: the page after local filters
    pub loaded: usize,
    /// Export all rows: Ok(label) — possible, Err(reason) — not; None — all rows already loaded
    pub all: Option<Result<String, String>>,
    pub filtered: bool,
    pub dirty: bool,
}

pub enum Outcome {
    Export,
    Copy,
    Cancel,
}

pub struct ExportDialog {
    pub src: Source,
    pub prefs: Prefs,
    pub path: String,
    pub table: String,
    /// Whether the column is marked as an UPDATE key
    pub key: Vec<bool>,
    /// Export all rows of the query, not only the loaded ones
    pub all_rows: bool,
}

/// Export folder: the last used one, otherwise "Documents".
fn default_dir(prefs: &Prefs) -> PathBuf {
    let last = PathBuf::from(&prefs.dir);
    if !prefs.dir.is_empty() && last.is_dir() {
        return last;
    }
    dirs::document_dir().or_else(dirs::home_dir).unwrap_or_else(|| PathBuf::from("."))
}

impl ExportDialog {
    pub fn new(src: Source, prefs: Prefs) -> Self {
        let path = default_dir(&prefs).join(format!("{}.{}", export::file_stem(&src.title), prefs.format.ext()));
        let key = (0..src.columns.len()).map(|i| src.key.contains(&i)).collect();
        Self { path: path.display().to_string(), table: src.table.clone(), key, all_rows: matches!(src.all, Some(Ok(_))), src, prefs }
    }

    pub fn path(&self) -> PathBuf {
        PathBuf::from(self.path.trim())
    }

    /// Export all rows of the query (requires a repeat query to the DB).
    pub fn fetch_all(&self) -> bool {
        self.all_rows && matches!(self.src.all, Some(Ok(_)))
    }

    /// Export settings without rows.
    pub fn spec(&self) -> Spec {
        Spec {
            prefs: self.prefs.clone(),
            dialect: self.src.dialect,
            table: self.table.clone(),
            known: self.src.known.clone(),
            key: self.key.iter().enumerate().filter(|(_, k)| **k).map(|(i, _)| i).collect(),
            sql: self.src.sql.clone(),
            title: self.src.title.clone(),
        }
    }

    /// Changing the format also changes the file extension.
    pub fn set_format(&mut self, f: Format) {
        let old = self.prefs.format.ext();
        self.prefs.format = f;
        let path = self.path();
        let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase());
        if ext.is_none() || ext.as_deref() == Some(old) || ext.as_deref().is_some_and(|e| Format::ALL.iter().any(|f| f.ext() == e)) {
            self.path = path.with_extension(f.ext()).display().to_string();
        }
    }

    /// Why export is currently impossible (for the hint and the disabled button).
    fn problem(&self) -> Option<String> {
        if self.path.trim().is_empty() {
            return Some(t!("export-need-file"));
        }
        // SQL formats check the table and key before the rows
        export::render_text(&self.spec(), &self.src.columns, &[]).err().filter(|_| self.prefs.format.is_sql())
    }

    pub fn show(&mut self, ctx: &egui::Context) -> Option<Outcome> {
        let p = pal(ctx);
        let mut out = None;
        // before the window: `should_close` absorbs Esc, and after it clicks are no longer visible
        let esc = ctx.input(|i| i.key_pressed(Key::Escape));
        let resp = Modal::new(Id::unique("export-dialog")).show(ctx, |ui| {
            ui.set_width(LEFT_W + 600.0);
            widgets::dialog_title(ui, t!("export-title"));
            widgets::dialog_subtitle(ui, &self.src.title);
            ui.add_space(widgets::gap::AFTER_TITLE);
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(vec2(LEFT_W, BODY_H), Layout::top_down(Align::Min), |ui| {
                    ui.set_min_size(vec2(LEFT_W, BODY_H));
                    self.settings(ui, &p);
                });
                ui.add_space(14.0);
                ui.vertical(|ui| self.preview(ui, &p));
            });
            let problem = self.problem();
            let binary = self.prefs.format.is_binary();
            // a validation error — above the buttons, with a cross: there is always room for it, the buttons do not jump;
            // a secondary action — on the left, the primary one — far right
            ui.add_space(widgets::gap::GROUP);
            let top = ui.cursor().top();
            if let Some(pr) = &problem {
                widgets::status_line(ui, false, pr.as_str());
            }
            let line = ui.spacing().interact_size.y + ui.spacing().item_spacing.y;
            let used = ui.cursor().top() - top;
            if used < line {
                ui.add_space(line - used);
            }
            ui.add_space(widgets::gap::BEFORE_BUTTONS);
            ui.horizontal(|ui| {
                let copy = ui
                    .add_enabled(problem.is_none() && !binary, egui::Button::new(t!("export-copy-clipboard")))
                    .on_disabled_hover_text(if binary { t!("export-xlsx-binary") } else { problem.clone().unwrap_or_default() });
                if copy.clicked() {
                    out = Some(Outcome::Copy);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let export = widgets::primary_button(ui, problem.is_none(), t!("export-to-file"))
                        .on_hover_text(keys::RUN)
                        .on_disabled_hover_text(problem.as_deref().unwrap_or(""));
                    if export.clicked() {
                        out = Some(Outcome::Export);
                    }
                    if ui.button(t!("button-cancel")).clicked() {
                        out = Some(Outcome::Cancel);
                    }
                });
            });
            if problem.is_none() && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter)) {
                out = Some(Outcome::Export);
            }
        });
        // the form has entered data: a click outside the window does not close it, only Esc
        if out.is_none() && esc && resp.should_close() {
            out = Some(Outcome::Cancel);
        }
        out
    }

    fn settings(&mut self, ui: &mut Ui, p: &Palette) {
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.label(t!("export-format"));
        let mut new_format = None;
        widgets::combo("export-format").width(LEFT_W - 20.0).selected_text(self.prefs.format.label()).show_ui(ui, |ui| {
            for f in Format::ALL {
                if ui.selectable_label(self.prefs.format == f, f.label()).clicked() {
                    new_format = Some(f);
                }
            }
        });
        if let Some(f) = new_format {
            self.set_format(f);
        }
        ui.add_space(4.0);
        match self.prefs.format {
            Format::Csv => {
                widgets::checkbox(ui, &mut self.prefs.header, t!("export-header"));
                widgets::checkbox(ui, &mut self.prefs.transpose, t!("export-transpose"));
                ui.horizontal(|ui| {
                    ui.label(t!("export-delimiter"));
                    widgets::combo("export-delim").width(190.0).selected_text(self.prefs.delimiter.label()).show_ui(ui, |ui| {
                        for d in Delimiter::ALL {
                            ui.selectable_value(&mut self.prefs.delimiter, d, d.label());
                        }
                    });
                });
                ui.horizontal(|ui| {
                    ui.label(t!("export-null-as"));
                    ui.add(egui::TextEdit::singleline(&mut self.prefs.null_text).desired_width(120.0).hint_text(t!("export-null-hint")));
                });
            }
            Format::Json => {
                ui.label(RichText::new(t!("export-json-note")).color(p.weak));
            }
            Format::Markdown => {
                ui.horizontal(|ui| {
                    ui.label(t!("export-null-as"));
                    ui.add(egui::TextEdit::singleline(&mut self.prefs.null_text).desired_width(120.0).hint_text(t!("export-null-hint")));
                });
            }
            Format::Xlsx => {
                widgets::checkbox(ui, &mut self.prefs.header, t!("export-header"));
                widgets::checkbox(ui, &mut self.prefs.transpose, t!("export-transpose"));
                widgets::checkbox(ui, &mut self.prefs.query_sheet, t!("export-query-sheet"));
                ui.label(RichText::new(t!("export-xlsx-note")).color(p.weak));
            }
            Format::Insert | Format::Update => {
                ui.horizontal(|ui| {
                    ui.label(t!("export-table"));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.table)
                            .desired_width(LEFT_W - 90.0)
                            .font(theme::mono(theme::text_size::BODY))
                            .hint_text("schema.table"),
                    );
                });
                if self.prefs.format == Format::Insert {
                    ui.horizontal(|ui| {
                        widgets::checkbox(ui, &mut self.prefs.multirow, t!("export-multirow"));
                        ui.add_enabled(self.prefs.multirow, egui::DragValue::new(&mut self.prefs.batch).range(2..=10_000).speed(10.0));
                    });
                } else {
                    ui.label(t!("export-update-key"));
                    egui::Frame::new().stroke(Stroke::new(1.0, p.border)).corner_radius(4.0).inner_margin(6.0).show(ui, |ui| {
                        ui.set_width(LEFT_W - 22.0);
                        egui::ScrollArea::vertical().id_salt("export-key").max_height(130.0).show(ui, |ui| {
                            for (i, name) in self.src.columns.iter().enumerate() {
                                widgets::checkbox(ui, &mut self.key[i], RichText::new(name).font(theme::mono(theme::text_size::BODY)));
                            }
                        });
                    });
                    ui.label(RichText::new(t!("export-update-set")).color(p.weak));
                }
            }
        }

        ui.add_space(8.0);
        ui.label(t!("export-rows"));
        let page = t!("export-scope-loaded", rows = grid::rows_count(self.src.loaded));
        match &self.src.all {
            None => {
                ui.label(RichText::new(t!("export-scope-all-loaded", rows = grid::rows_count(self.src.loaded))).color(p.weak));
            }
            Some(all) => {
                widgets::radio_value(ui, &mut self.all_rows, false, page);
                match all {
                    Ok(label) => {
                        widgets::radio_value(ui, &mut self.all_rows, true, label.as_str()).on_hover_text(t!("export-all-rows-tip"));
                    }
                    Err(why) => {
                        ui.add_enabled(false, widgets::Radio::new(false, t!("export-all-query-rows"))).on_disabled_hover_text(why.as_str());
                    }
                }
            }
        }
        if self.src.filtered {
            ui.label(RichText::new(t!("export-local-filters")).color(p.weak));
        }
        if self.src.dirty {
            ui.label(RichText::new(t!("export-unsaved-edits")).color(p.orange));
        }

        ui.add_space(8.0);
        ui.label(t!("export-file"));
        ui.horizontal(|ui| {
            widgets::path_field(ui, "export-path", &mut self.path, LEFT_W - 50.0);
            if icons::button(ui, Icon::Open, &t!("export-pick-file")).clicked() {
                self.pick_file();
            }
        });
        let path = self.path();
        if path.is_file() {
            ui.label(RichText::new(t!("export-file-exists")).color(p.orange));
        }
        widgets::checkbox(ui, &mut self.prefs.open_after, t!("export-open-after"));
    }

    fn pick_file(&mut self) {
        let f = self.prefs.format;
        let current = self.path();
        let mut d = rfd::FileDialog::new().add_filter(f.label(), &[f.ext()]);
        if let Some(dir) = current.parent().filter(|d| d.is_dir()) {
            d = d.set_directory(dir);
        }
        if let Some(name) = current.file_name() {
            d = d.set_file_name(name.to_string_lossy());
        }
        if let Some(path) = d.save_file() {
            self.path = path.display().to_string();
        }
    }

    fn preview(&self, ui: &mut Ui, p: &Palette) {
        let n = self.src.sample.len();
        ui.label(t!("export-preview-first", rows = grid::rows_count(n)));
        ui.add_space(4.0);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), BODY_H - 30.0), Sense::hover());
        ui.painter().rect_filled(rect, 4.0, p.editor);
        ui.painter().rect_stroke(rect, 4.0, Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
        let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(8.0)));
        let ui = &mut inner;
        if self.prefs.format.is_binary() {
            sample_table(ui, p, &self.spec(), &self.src.columns, &self.src.sample);
            return;
        }
        // types — over all loaded rows, not the ten shown
        let mut spec = self.spec();
        spec.known = self.src.kinds.iter().cloned().map(Some).collect();
        match export::render_text(&spec, &self.src.columns, &self.src.sample) {
            Ok(text) if self.prefs.format.is_sql() => editor::code_view(ui, "export-preview", &text, self.src.dialect),
            Ok(text) => {
                let text = text.replace("\r\n", "\n").replace('\t', "    ");
                egui::ScrollArea::both().id_salt("export-preview-csv").auto_shrink([false, false]).show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(text).font(theme::mono(theme::text_size::BODY)).color(p.text)).extend().selectable(true));
                });
            }
            Err(e) => {
                ui.label(RichText::new(e).color(p.red));
            }
        }
    }
}

/// Excel preview: the first rows as a table, as they will lie on the sheet.
fn sample_table(ui: &mut Ui, p: &Palette, spec: &Spec, columns: &[String], rows: &[Vec<Cell>]) {
    let font = theme::mono(theme::text_size::COMPACT);
    let cell = |v: Option<&str>| match v {
        None => RichText::new("").font(font.clone()),
        Some(s) => {
            let short: String = s.chars().take(40).collect();
            RichText::new(if short.len() < s.len() { format!("{short}…") } else { short }).font(font.clone()).color(p.text)
        }
    };
    let head = |s: &str| RichText::new(s).font(font.clone()).strong().color(p.text);
    egui::ScrollArea::both().id_salt("export-preview-xlsx").auto_shrink([false, false]).show(ui, |ui| {
        egui::Grid::new("export-xlsx-grid").striped(true).spacing(vec2(14.0, 4.0)).show(ui, |ui| {
            if spec.prefs.transpose {
                for (c, name) in columns.iter().enumerate() {
                    if spec.prefs.header {
                        ui.label(head(name));
                    }
                    for r in rows {
                        ui.label(cell(r.get(c).and_then(|v| v.as_deref())));
                    }
                    ui.end_row();
                }
            } else {
                if spec.prefs.header {
                    for name in columns {
                        ui.label(head(name));
                    }
                    ui.end_row();
                }
                for r in rows {
                    for c in 0..columns.len() {
                        ui.label(cell(r.get(c).and_then(|v| v.as_deref())));
                    }
                    ui.end_row();
                }
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> Source {
        Source {
            tab: 1,
            result: Some(1),
            title: "Активные книги".into(),
            dialect: Dialect::Postgres,
            columns: vec!["id".into(), "title".into()],
            known: vec![],
            table: "public.books".into(),
            key: vec![0],
            sql: "select id, title from books".into(),
            sample: vec![vec![Some("1".into()), Some("Книга".into())]],
            kinds: vec![ValueKind::Decimal, ValueKind::Text],
            loaded: 1,
            all: Some(Ok("Все строки запроса".into())),
            filtered: false,
            dirty: false,
        }
    }

    /// The dialog in a headless egui context: real mouse events, searching widgets by on-screen text.
    struct Harness {
        ctx: egui::Context,
        t: f64,
        _scale: std::sync::MutexGuard<'static, ()>,
    }

    fn texts(shape: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
        match shape {
            egui::Shape::Text(t) => out.push((t.galley.text().to_string(), t.visual_bounding_rect())),
            egui::Shape::Vec(v) => v.iter().for_each(|s| texts(s, out)),
            _ => {}
        }
    }

    impl Harness {
        fn new() -> Self {
            let scale = theme::TEST_SCALE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            Self { ctx: egui::Context::default(), t: 0.0, _scale: scale }
        }

        fn frame(&mut self, d: &mut ExportDialog, events: Vec<egui::Event>) -> (Option<Outcome>, Vec<(String, egui::Rect)>) {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1400.0, 900.0))),
                events,
                time: Some(self.t),
                ..Default::default()
            };
            self.t += 0.05;
            let mut res = None;
            let out = self.ctx.run_ui(input, |ui| res = d.show(ui.ctx()));
            let mut found = Vec::new();
            out.shapes.iter().for_each(|s| texts(&s.shape, &mut found));
            out.drop_without_applying_deltas();
            (res, found)
        }

        /// Center of the label `text` on screen (after an empty frame).
        fn find(&mut self, d: &mut ExportDialog, text: &str) -> Option<egui::Pos2> {
            self.frame(d, vec![]).1.into_iter().find(|(t, _)| t == text).map(|(_, r)| r.center())
        }

        fn click(&mut self, d: &mut ExportDialog, pos: egui::Pos2) -> Option<Outcome> {
            let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            let a = self.frame(d, vec![egui::Event::PointerMoved(pos)]).0;
            let b = self.frame(d, vec![button(true)]).0;
            let c = self.frame(d, vec![button(false)]).0;
            a.or(b).or(c)
        }
    }

    #[test]
    fn combo_boxes_and_buttons_work_inside_the_modal() {
        let mut h = Harness::new();
        let mut d = ExportDialog::new(source(), Prefs { dir: std::env::temp_dir().display().to_string(), ..Default::default() });
        h.frame(&mut d, vec![]);
        let csv = h.find(&mut d, "CSV").expect("format choice on screen");
        assert!(h.click(&mut d, csv).is_none());
        let xlsx = h.find(&mut d, "Excel (xlsx)").expect("format list opened over the modal window");
        h.click(&mut d, xlsx);
        assert_eq!(d.prefs.format, Format::Xlsx);
        assert!(d.path.ends_with(".xlsx"), "{}", d.path);
        // the "Query on a separate sheet" checkbox
        let sheet = h.find(&mut d, "Запрос на отдельном листе").unwrap();
        h.click(&mut d, sheet);
        assert!(d.prefs.query_sheet);
        // "Loaded" instead of "All rows of the query"
        let page = h.find(&mut d, "Загруженные — 1 строка").unwrap();
        h.click(&mut d, page);
        assert!(!d.fetch_all());
        let export = h.find(&mut d, "Экспорт в файл").unwrap();
        assert!(matches!(h.click(&mut d, export), Some(Outcome::Export)));
        let cancel = h.find(&mut d, "Отмена").unwrap();
        assert!(matches!(h.click(&mut d, cancel), Some(Outcome::Cancel)));
    }

    #[test]
    fn escape_cancels() {
        let mut h = Harness::new();
        let mut d = ExportDialog::new(source(), Prefs { dir: std::env::temp_dir().display().to_string(), ..Default::default() });
        h.frame(&mut d, vec![]);
        h.frame(&mut d, vec![]);
        let esc = egui::Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        assert!(matches!(h.frame(&mut d, vec![esc]).0, Some(Outcome::Cancel)));
    }

    #[test]
    fn format_switch_changes_extension_and_checks_sql_settings() {
        let prefs = Prefs { dir: std::env::temp_dir().display().to_string(), ..Default::default() };
        let mut d = ExportDialog::new(source(), prefs);
        assert!(d.path.ends_with("Активные книги.csv"), "{}", d.path);
        assert!(d.fetch_all(), "by default — all rows, as in DataGrip");
        d.set_format(Format::Xlsx);
        assert!(d.path.ends_with("Активные книги.xlsx"));
        d.set_format(Format::Update);
        assert!(d.path.ends_with("Активные книги.sql"));
        assert_eq!(d.spec().key, vec![0]);
        assert_eq!(d.problem(), None);
        d.key[0] = false;
        assert!(d.problem().unwrap().contains("ключа"));
        d.key[0] = true;
        d.table.clear();
        assert!(d.problem().unwrap().contains("таблицу"));
        // the user's own extension is left untouched
        d.path = "C:\\out\\dump.txt".into();
        d.set_format(Format::Csv);
        assert_eq!(d.path, "C:\\out\\dump.txt");
        d.path = "  ".into();
        assert_eq!(d.problem().as_deref(), Some("Укажите файл"));
    }
}
