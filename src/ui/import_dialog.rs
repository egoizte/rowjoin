//! The dialog for importing data from a file into a table: the file and its format on the left, table columns,
//! what fills them, and the first rows as they will be written on the right. The file is read in the background;
//! writing goes through `db::import` in a separate session: all rows are checked first, then one transaction.

use super::icons::{self, Icon};
use super::theme::{self, Palette, pal};
use super::widgets::{self, keys};
use crate::db::import::{Job, Phase};
use crate::db::{ColumnInfo, ConnId, Generated};
use crate::edit::{EditCol, Unset};
use crate::export::Delimiter;
use crate::import::{self, Encoding, Format, Loaded, Prefs, ReadOpts, Src, Value};
use crate::sql::Dialect;
use egui::{Align, Id, Key, Label, Layout, Modal, Modifiers, RichText, Sense, Stroke, Ui, vec2};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const PREVIEW_ROWS: usize = 10;
const LEFT_W: f32 = 330.0;
const RIGHT_W: f32 = 620.0;
const BODY_H: f32 = 470.0;
/// Column width in the mapping
const COL_W: f32 = 150.0;
/// Width of fields in the left form (to the right of the labels)
const FIELD_W: f32 = 170.0;

pub enum Outcome {
    Import,
    Stop,
    Cancel,
}

type Slot = Arc<Mutex<Option<Result<Loaded, String>>>>;

/// What the inputs were when the import failed: while nothing changed, its error is shown.
type Inputs = (Option<ReadOpts>, Vec<Option<usize>>, bool);

pub struct ImportDialog {
    pub conn: ConnId,
    dialect: Dialect,
    pub schema: String,
    pub table: String,
    subtitle: String,
    pub prefs: Prefs,
    pub path: String,
    pub format: Format,
    /// The user's choice; `None` — as detected from the file
    pub delimiter: Option<Delimiter>,
    pub encoding: Option<Encoding>,
    pub sheet: Option<String>,
    /// Delete all table rows before importing (not remembered between runs)
    pub clear: bool,
    /// Table columns; `None` — still loading
    columns: Option<Result<Vec<EditCol>, String>>,
    /// The file column for each table column
    pub map: Vec<Option<usize>>,
    /// Which file columns `map` was built for: a new file has different columns — remap
    mapped_for: Option<Vec<String>>,
    /// The parameters the file is being read or was read with
    read_opts: Option<ReadOpts>,
    reading: Option<Slot>,
    loaded: Option<Result<Loaded, String>>,
    ctx: Option<egui::Context>,
    running: Option<(Job, Instant)>,
    /// How the previous run ended (error or stop) and with which inputs
    error: Option<(String, Inputs)>,
}

impl ImportDialog {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        conn: ConnId,
        dialect: Dialect,
        schema: String,
        table: String,
        conn_name: &str,
        prefs: Prefs,
        path: &Path,
        ctx: Option<egui::Context>,
    ) -> Self {
        let shown = crate::export::table_ref(dialect, &schema, &table);
        let mut d = Self {
            conn,
            dialect,
            subtitle: if conn_name.is_empty() { shown } else { format!("{shown} · {conn_name}") },
            schema,
            table,
            prefs,
            path: path.display().to_string(),
            format: Format::of_path(path),
            delimiter: None,
            encoding: None,
            sheet: None,
            clear: false,
            columns: None,
            map: Vec::new(),
            mapped_for: None,
            read_opts: None,
            reading: None,
            loaded: None,
            ctx,
            running: None,
            error: None,
        };
        d.refresh();
        d
    }

    fn wanted(&self) -> Option<ReadOpts> {
        let path = PathBuf::from(self.path.trim());
        path.is_file().then(|| ReadOpts {
            path,
            format: self.format,
            delimiter: self.delimiter,
            encoding: self.encoding,
            header: self.prefs.header,
            null_text: self.prefs.null_text.clone(),
            sheet: self.sheet.clone(),
        })
    }

    /// Re-reads the file if it or the read parameters changed, and picks up what was read.
    pub fn refresh(&mut self) {
        let want = self.wanted();
        if let Some(opts) = want.clone().filter(|w| Some(w) != self.read_opts.as_ref()) {
            let slot: Slot = Arc::default();
            let (s, ctx) = (slot.clone(), self.ctx.clone());
            let started = std::thread::Builder::new().name("import-read".into()).spawn(move || {
                let r = import::read(&opts);
                if let Ok(mut g) = s.lock() {
                    *g = Some(r);
                }
                if let Some(c) = ctx {
                    c.request_repaint();
                }
            });
            match started {
                Ok(_) => self.reading = Some(slot),
                Err(e) => {
                    self.reading = None;
                    self.loaded = Some(Err(e.to_string()));
                }
            }
            self.read_opts = want;
        }
        let done = self.reading.as_ref().and_then(|s| s.lock().ok()?.take());
        if let Some(r) = done {
            self.reading = None;
            self.loaded = Some(r);
            self.remap();
        }
    }

    /// The file is still being read.
    #[cfg(test)]
    pub fn is_reading(&self) -> bool {
        self.reading.is_some()
    }

    /// Table columns arrived (or could not be obtained).
    pub fn set_columns(&mut self, r: Result<Vec<ColumnInfo>, String>) {
        let r = r.and_then(|c| if c.is_empty() { Err(t!("import-no-columns")) } else { Ok(import::table_columns(self.dialect, &c)) });
        self.columns = Some(r);
        self.mapped_for = None;
        self.remap();
    }

    fn remap(&mut self) {
        let (Some(Ok(cols)), Some(Ok(l))) = (&self.columns, &self.loaded) else { return };
        if self.mapped_for.as_ref() == Some(&l.data.columns) && self.map.len() == cols.len() {
            return;
        }
        self.map = import::auto_map(cols, &l.data.columns, l.data.named);
        self.mapped_for = Some(l.data.columns.clone());
    }

    /// Table columns and the read file — if everything is ready and the file was read with the current parameters.
    fn ready(&self) -> Result<(&[EditCol], &Loaded), String> {
        if self.path.trim().is_empty() {
            return Err(t!("import-need-file"));
        }
        let cols = match &self.columns {
            None => return Err(t!("import-loading-columns")),
            Some(Err(e)) => return Err(t!("import-columns-failed", error = e.as_str())),
            Some(Ok(c)) => c,
        };
        if !Path::new(self.path.trim()).is_file() {
            return Err(t!("import-file-missing"));
        }
        if self.reading.is_some() || self.read_opts != self.wanted() {
            return Err(t!("import-reading"));
        }
        match &self.loaded {
            Some(Ok(l)) => Ok((cols, l)),
            Some(Err(e)) => Err(t!("import-read-failed", error = e.as_str())),
            None => Err(t!("import-reading")),
        }
    }

    /// Why import is currently impossible (for the hint and the disabled button).
    pub fn problem(&self) -> Option<String> {
        let (cols, l) = match self.ready() {
            Ok(r) => r,
            Err(e) => return Some(e),
        };
        if l.data.rows.is_empty() {
            return Some(t!("import-no-rows"));
        }
        if !self.map.iter().any(Option::is_some) {
            return Some(t!("import-nothing-mapped"));
        }
        if let Some((c, _)) = cols.iter().zip(&self.map).find(|(c, m)| m.is_none() && c.writable() && !c.nullable && c.unset() == Unset::Null) {
            return Some(t!("import-required-unmapped", column = c.name.as_str()));
        }
        // the first rows — right away; writing checks all the rest before the first DB query
        for i in 0..l.data.rows.len().min(PREVIEW_ROWS) {
            for (c, m) in cols.iter().zip(&self.map) {
                if let Some(src) = m
                    && let Err(e) = import::value(self.dialect, c, l.data.get(i, *src))
                {
                    return Some(t!("import-bad-value", at = l.data.at(i), column = c.name.as_str(), error = e));
                }
            }
        }
        None
    }

    /// What to write: file rows and the columns to fill. `None` — import is currently impossible.
    pub fn job(&self) -> Option<Job> {
        if self.running.is_some() || self.problem().is_some() {
            return None;
        }
        let (cols, l) = self.ready().ok()?;
        let mapped = cols.iter().zip(&self.map).filter_map(|(c, m)| Some((c.clone(), (*m)?))).collect();
        Some(Job::new(self.schema.clone(), self.table.clone(), l.data.clone(), mapped, self.clear))
    }

    /// Import sent for writing.
    pub fn start(&mut self, job: Job) {
        self.error = None;
        self.running = Some((job, Instant::now()));
    }

    /// Import failed or was stopped: the window stays open to fix and retry.
    pub fn fail(&mut self, e: String) {
        self.running = None;
        self.error = Some((e, self.inputs()));
    }

    pub fn running(&self) -> Option<&Job> {
        self.running.as_ref().map(|(j, _)| j)
    }

    fn inputs(&self) -> Inputs {
        (self.read_opts.clone(), self.map.clone(), self.clear)
    }

    /// Error of the previous run, if nothing changed since.
    pub fn error(&self) -> Option<&str> {
        self.error.as_ref().filter(|(_, i)| *i == self.inputs()).map(|(e, _)| e.as_str())
    }

    /// What to remember for next time: the file's folder and the read parameters.
    pub fn prefs_to_save(&self) -> Prefs {
        let mut p = self.prefs.clone();
        if let Some(dir) = Path::new(self.path.trim()).parent().filter(|d| !d.as_os_str().is_empty()) {
            p.dir = dir.display().to_string();
        }
        p
    }

    pub fn show(&mut self, ctx: &egui::Context) -> Option<Outcome> {
        if self.ctx.is_none() {
            self.ctx = Some(ctx.clone());
        }
        self.refresh();
        let p = pal(ctx);
        let running = self.running.is_some();
        if running {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        // before the window: `should_close` absorbs Esc, and after it clicks are no longer visible
        let esc = ctx.input(|i| i.key_pressed(Key::Escape));
        let mut out = None;
        let resp = Modal::new(Id::unique("import-dialog")).show(ctx, |ui| {
            ui.set_width(LEFT_W + 14.0 + RIGHT_W);
            widgets::dialog_title(ui, t!("import-title"));
            widgets::dialog_subtitle(ui, &self.subtitle);
            ui.add_space(widgets::gap::AFTER_TITLE);
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(vec2(LEFT_W, BODY_H), Layout::top_down(Align::Min), |ui| {
                    ui.set_min_size(vec2(LEFT_W, BODY_H));
                    ui.add_enabled_ui(!running, |ui| self.settings(ui, &p));
                });
                ui.add_space(14.0);
                ui.allocate_ui_with_layout(vec2(RIGHT_W, BODY_H), Layout::top_down(Align::Min), |ui| {
                    ui.set_min_size(vec2(RIGHT_W, BODY_H));
                    ui.add_enabled_ui(!running, |ui| self.mapping(ui, &p));
                });
            });
            let problem = self.problem();
            // write progress, the previous run's error or why starting is impossible — above the buttons, there is always room
            ui.add_space(widgets::gap::GROUP);
            let top = ui.cursor().top();
            self.status(ui, &p, problem.as_deref());
            let line = ui.spacing().interact_size.y + ui.spacing().item_spacing.y;
            let used = ui.cursor().top() - top;
            if used < line {
                ui.add_space(line - used);
            }
            ui.add_space(widgets::gap::BEFORE_BUTTONS);
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if running {
                        if ui.button(t!("import-stop")).clicked() {
                            out = Some(Outcome::Stop);
                        }
                        return;
                    }
                    let ok = problem.is_none();
                    // deleting rows is a dangerous action: a red button, named as such
                    let main = if self.clear {
                        widgets::danger_button(ui, ok, t!("import-start-clear"))
                    } else {
                        widgets::primary_button(ui, ok, t!("import-start"))
                    };
                    if main.on_hover_text(keys::RUN).on_disabled_hover_text(problem.as_deref().unwrap_or("")).clicked() {
                        out = Some(Outcome::Import);
                    }
                    if ui.button(t!("button-cancel")).clicked() {
                        out = Some(Outcome::Cancel);
                    }
                });
            });
            if !running && problem.is_none() && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter)) {
                out = Some(Outcome::Import);
            }
        });
        // the form has entered data: a click outside the window does not close it, only Esc; during writing Esc stops
        if out.is_none() && esc && resp.should_close() {
            out = Some(if running { Outcome::Stop } else { Outcome::Cancel });
        }
        self.refresh();
        out
    }

    fn status(&self, ui: &mut Ui, p: &Palette, problem: Option<&str>) {
        if let Some((job, started)) = &self.running {
            let pr = job.progress.lock().map(|g| g.clone()).unwrap_or_default();
            let text = match pr.phase {
                Phase::Check => t!("import-checking", done = pr.done, total = pr.total),
                Phase::Write => t!("import-writing", done = pr.done, total = pr.total),
                Phase::Commit => t!("import-committing"),
            };
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(12.0).color(p.accent));
                ui.label(RichText::new(text).color(p.weak));
                ui.label(RichText::new(crate::db::fmt_duration(started.elapsed())).color(p.weak));
            });
        } else if let Some(e) = self.error() {
            // first line — what happened, the full text (server reply, rollback) — in the hint
            widgets::status_line(ui, false, e.lines().next().unwrap_or_default()).on_hover_text(e);
        } else if let Some(pr) = problem {
            widgets::status_line(ui, false, pr);
        }
    }

    fn settings(&mut self, ui: &mut Ui, p: &Palette) {
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.label(t!("import-file"));
        ui.horizontal(|ui| {
            let w = LEFT_W - ui.spacing().interact_size.y - ui.spacing().item_spacing.x - 2.0;
            widgets::path_field(ui, "import-path", &mut self.path, w);
            if icons::button(ui, Icon::Open, &t!("import-pick-file")).clicked() {
                self.pick_file();
            }
        });
        ui.add_space(4.0);
        let loaded = match &self.loaded {
            Some(Ok(l)) => Some(l.clone()),
            _ => None,
        };
        widgets::form_grid("import-form").show(ui, |ui| {
            ui.label(t!("import-format"));
            let mut format = self.format;
            widgets::combo("import-format").width(FIELD_W).selected_text(format.label()).show_ui(ui, |ui| {
                for f in Format::ALL {
                    ui.selectable_value(&mut format, f, f.label());
                }
            });
            if format != self.format {
                self.format = format;
                self.sheet = None;
            }
            ui.end_row();
            match self.format {
                Format::Csv => {
                    ui.label(t!("import-delimiter"));
                    let shown = self.delimiter.or(loaded.as_ref().map(|l| l.delimiter)).unwrap_or_default();
                    let mut pick = shown;
                    widgets::combo("import-delim").width(FIELD_W).selected_text(shown.label()).show_ui(ui, |ui| {
                        for d in Delimiter::ALL {
                            ui.selectable_value(&mut pick, d, d.label());
                        }
                    });
                    if pick != shown {
                        self.delimiter = Some(pick);
                    }
                    ui.end_row();
                    self.encoding_row(ui, loaded.as_ref());
                    ui.label(t!("import-null-as"));
                    ui.add(egui::TextEdit::singleline(&mut self.prefs.null_text).desired_width(FIELD_W).hint_text(t!("import-null-hint")));
                    ui.end_row();
                }
                Format::Excel => {
                    ui.label(t!("import-sheet"));
                    let sheets = loaded.as_ref().map(|l| l.sheets.clone()).unwrap_or_default();
                    let shown = self.sheet.clone().or(loaded.as_ref().map(|l| l.sheet.clone())).unwrap_or_default();
                    let mut pick = shown.clone();
                    widgets::combo("import-sheet").width(FIELD_W).selected_text(shown.as_str()).show_ui(ui, |ui| {
                        for s in &sheets {
                            ui.selectable_value(&mut pick, s.clone(), s.as_str());
                        }
                    });
                    if pick != shown {
                        self.sheet = Some(pick);
                    }
                    ui.end_row();
                }
                Format::Json => self.encoding_row(ui, loaded.as_ref()),
            }
        });
        if self.format != Format::Json {
            widgets::checkbox(ui, &mut self.prefs.header, t!("import-header"));
        }
        let note = match self.format {
            Format::Csv => t!("import-csv-note"),
            Format::Excel => t!("import-excel-note"),
            Format::Json => t!("import-json-note"),
        };
        ui.add(Label::new(RichText::new(note).color(p.weak)).wrap());

        ui.add_space(8.0);
        if self.reading.is_some() {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(12.0).color(p.accent));
                ui.label(RichText::new(t!("import-reading")).color(p.weak));
            });
        } else if let Some(l) = &loaded {
            ui.label(RichText::new(t!("import-rows", n = l.data.rows.len())).color(p.weak));
            let (min, max) = l.data.widths;
            if min != max && self.format != Format::Json {
                ui.add(Label::new(RichText::new(t!("import-ragged", min = min, max = max)).color(p.orange)).wrap());
            }
        }
        if let Some(Ok(cols)) = &self.columns {
            for (c, m) in cols.iter().zip(&self.map) {
                if m.is_some() && c.generated == Generated::Counter {
                    ui.add(Label::new(RichText::new(t!("import-counter-mapped", column = c.name.as_str())).color(p.orange)).wrap());
                }
            }
        }
        ui.add_space(8.0);
        widgets::checkbox(ui, &mut self.clear, t!("import-clear"));
        if self.clear {
            ui.add(Label::new(RichText::new(t!("import-clear-warning", table = self.table.as_str())).color(p.red)).wrap());
        }
    }

    fn encoding_row(&mut self, ui: &mut Ui, loaded: Option<&Loaded>) {
        ui.label(t!("import-encoding"));
        let shown = self.encoding.or(loaded.map(|l| l.encoding)).unwrap_or(Encoding::Utf8);
        let mut pick = shown;
        widgets::combo("import-encoding").width(FIELD_W).selected_text(shown.label()).show_ui(ui, |ui| {
            for e in Encoding::ALL {
                ui.selectable_value(&mut pick, e, e.label());
            }
        });
        if pick != shown {
            self.encoding = Some(pick);
        }
        ui.end_row();
    }

    fn pick_file(&mut self) {
        if let Some(path) = pick(&self.prefs, Some(Path::new(self.path.trim()))) {
            self.set_path(&path);
        }
    }

    /// A different file: format by extension, delimiter, encoding and sheet — detected anew from the file.
    pub fn set_path(&mut self, path: &Path) {
        self.path = path.display().to_string();
        self.format = Format::of_path(path);
        self.delimiter = None;
        self.encoding = None;
        self.sheet = None;
    }

    fn mapping(&mut self, ui: &mut Ui, p: &Palette) {
        ui.label(t!("import-mapping"));
        ui.add_space(4.0);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), BODY_H - 30.0), Sense::hover());
        ui.painter().rect_filled(rect, 4.0, p.editor);
        ui.painter().rect_stroke(rect, 4.0, Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
        let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(8.0)));
        let ui = &mut inner;
        let cols = match &self.columns {
            None => {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(12.0).color(p.accent));
                    ui.label(RichText::new(t!("import-loading-columns")).color(p.weak));
                });
                return;
            }
            Some(Err(e)) => {
                ui.add(Label::new(RichText::new(t!("import-columns-failed", error = e.as_str())).color(p.red)).wrap());
                return;
            }
            Some(Ok(c)) => c.clone(),
        };
        if self.map.len() != cols.len() {
            self.map = vec![None; cols.len()];
        }
        let loaded = match &self.loaded {
            Some(Ok(l)) => Some(l.clone()),
            _ => None,
        };
        let source: Vec<String> = loaded.as_ref().map(|l| l.data.columns.clone()).unwrap_or_default();
        let mono = theme::mono(theme::text_size::COMPACT);
        let row_h = ui.spacing().interact_size.y;
        // a cell exactly as wide as the column: long text is cut with an ellipsis, in full — in the hint
        let cell = |ui: &mut Ui, text: RichText, tip: Option<&str>| {
            ui.allocate_ui_with_layout(vec2(COL_W, row_h), Layout::left_to_right(Align::Center), |ui| {
                ui.set_min_width(COL_W);
                let r = ui.add(Label::new(text).truncate());
                if let Some(t) = tip {
                    r.on_hover_text(t);
                }
            });
        };
        // scroll bars are always visible: columns past the right edge also need mapping and checking,
        // and egui's floating bar appears only under the mouse
        ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
        egui::ScrollArea::both().id_salt("import-map").auto_shrink([false, false]).show(ui, |ui| {
            egui::Grid::new("import-map-grid").striped(true).spacing(vec2(12.0, 4.0)).show(ui, |ui| {
                for c in &cols {
                    cell(ui, RichText::new(&c.name).font(mono.clone()).strong().color(p.text), Some(&c.name));
                }
                ui.end_row();
                for c in &cols {
                    cell(ui, RichText::new(&c.data_type).font(mono.clone()).color(p.weak), None);
                }
                ui.end_row();
                for (i, c) in cols.iter().enumerate() {
                    if !c.writable() {
                        cell(ui, RichText::new(t!("import-read-only-col")).color(p.weak), None);
                        continue;
                    }
                    let cur = self.map[i];
                    let text = cur.and_then(|s| source.get(s).cloned()).unwrap_or_else(|| t!("import-skip"));
                    let mut pick = cur;
                    widgets::combo(("import-col", i)).width(COL_W).selected_text(text).show_ui(ui, |ui| {
                        ui.selectable_value(&mut pick, None, t!("import-skip"));
                        for (k, name) in source.iter().enumerate() {
                            ui.selectable_value(&mut pick, Some(k), name.as_str());
                        }
                    });
                    self.map[i] = pick;
                }
                ui.end_row();
                let Some(l) = &loaded else { return };
                for r in 0..l.data.rows.len().min(PREVIEW_ROWS) {
                    for (i, c) in cols.iter().enumerate() {
                        let placeholder = match c.unset() {
                            Unset::Generated => t!("grid-new-generated"),
                            Unset::Default => t!("grid-new-default"),
                            Unset::Null => "<null>".to_string(),
                        };
                        let Some(s) = self.map[i] else {
                            // the server fills the column; a required one without a default is an error (also the line above the buttons)
                            let required = c.writable() && !c.nullable && c.unset() == Unset::Null;
                            cell(ui, RichText::new(placeholder).font(mono.clone()).color(if required { p.red } else { p.gutter }), None);
                            continue;
                        };
                        let src = l.data.get(r, s);
                        match import::value(self.dialect, c, src) {
                            Ok(Value::Set(v)) => cell(ui, RichText::new(v.as_str()).font(mono.clone()).color(p.text), Some(&v)),
                            Ok(Value::Null) => cell(ui, RichText::new("<null>").font(mono.clone()).color(p.gutter), None),
                            Ok(Value::Omit) => cell(ui, RichText::new(placeholder).font(mono.clone()).color(p.gutter), None),
                            Err(e) => {
                                let raw = match src {
                                    Src::Text(s) => s.clone(),
                                    Src::Empty => String::new(),
                                    Src::Null => "<null>".into(),
                                };
                                cell(ui, RichText::new(raw).font(mono.clone()).color(p.red), Some(&e));
                            }
                        }
                    }
                    ui.end_row();
                }
            });
        });
        if let Some(l) = &loaded {
            ui.add_space(4.0);
            ui.label(RichText::new(t!("import-preview-first", rows = l.data.rows.len().min(PREVIEW_ROWS))).color(p.weak));
        }
    }
}

/// File picker for import; starts in the current file's folder or the one used last time.
pub fn pick(prefs: &Prefs, current: Option<&Path>) -> Option<PathBuf> {
    let all: Vec<&str> = Format::ALL.iter().flat_map(|f| f.extensions().iter().copied()).collect();
    let mut d = rfd::FileDialog::new().add_filter(t!("import-file-filter"), &all);
    for f in Format::ALL {
        d = d.add_filter(f.label(), f.extensions());
    }
    let last = PathBuf::from(&prefs.dir);
    let dir = current
        .and_then(Path::parent)
        .filter(|d| d.is_dir())
        .map(Path::to_path_buf)
        .or_else(|| (!prefs.dir.is_empty() && last.is_dir()).then_some(last))
        .or_else(dirs::document_dir);
    if let Some(dir) = dir {
        d = d.set_directory(dir);
    }
    d.pick_file()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Generated;

    fn column(name: &str, data_type: &str, nullable: bool, default: Option<&str>, generated: Generated) -> ColumnInfo {
        ColumnInfo {
            name: name.into(),
            data_type: data_type.into(),
            nullable,
            default: default.map(Into::into),
            primary_key: name == "id",
            enum_values: Vec::new(),
            generated,
        }
    }

    fn books() -> Vec<ColumnInfo> {
        vec![
            column("id", "INTEGER", true, None, Generated::Counter),
            column("title", "TEXT", false, None, Generated::No),
            column("price", "NUMERIC", true, None, Generated::No),
            column("code", "TEXT", false, Some("'none'"), Generated::No),
        ]
    }

    fn file(name: &str, text: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rowjoin-import-dialog-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        path
    }

    fn dialog(path: &Path) -> ImportDialog {
        let mut d = ImportDialog::new(1, Dialect::Sqlite, "main".into(), "books".into(), "demo", Prefs::default(), path, None);
        d.set_columns(Ok(books()));
        wait(&mut d);
        d
    }

    fn wait(d: &mut ImportDialog) {
        let start = Instant::now();
        d.refresh();
        while d.is_reading() {
            assert!(start.elapsed() < Duration::from_secs(10), "the file was not read");
            std::thread::sleep(Duration::from_millis(5));
            d.refresh();
        }
    }

    #[test]
    fn columns_are_matched_and_checked_before_writing() {
        let path = file("match.csv", "Title;price;extra\nПервая;1,5;x\nВторая;;y\n");
        let mut d = dialog(&path);
        assert_eq!(d.map, vec![None, Some(0), Some(1), None], "by name ignoring case; an extra file column is not needed");
        assert_eq!(d.problem(), None);
        let job = d.job().unwrap();
        assert_eq!(job.cols.iter().map(|(c, s)| (c.name.as_str(), *s)).collect::<Vec<_>>(), vec![("title", 0), ("price", 1)]);
        assert_eq!(job.data.rows.len(), 2);
        // without a header — by position, and the first row becomes data
        d.prefs.header = false;
        wait(&mut d);
        assert_eq!(d.map, vec![Some(0), Some(1), Some(2), None]);
        let p = d.problem().unwrap();
        assert!(p.starts_with("Строка 1, колонка «id»"), "{p}");
        // a required column without a file column
        d.prefs.header = true;
        wait(&mut d);
        d.map[1] = None;
        assert!(d.problem().unwrap().contains("«title» обязательна"));
        d.map[1] = Some(0);
        d.map[2] = Some(2);
        assert!(d.problem().unwrap().starts_with("Строка 2, колонка «price»"));
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn errors_stay_until_something_changes() {
        let path = file("errors.csv", "title\nА\n");
        let mut d = dialog(&path);
        let job = d.job().unwrap();
        d.start(job);
        assert!(d.job().is_none(), "a second import cannot start while the first is running");
        d.fail("Строка 2: повтор\n\nТранзакция отменена".into());
        assert_eq!(d.error(), Some("Строка 2: повтор\n\nТранзакция отменена"));
        d.clear = true;
        assert_eq!(d.error(), None);
        assert!(d.prefs_to_save().dir.ends_with(&format!("rowjoin-import-dialog-{}", std::process::id())));
        // no file — so it says
        d.path = path.with_extension("нет").display().to_string();
        assert_eq!(d.problem().as_deref(), Some("Файл не найден"));
        std::fs::remove_file(&path).ok();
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

        fn frame(&mut self, d: &mut ImportDialog, events: Vec<egui::Event>) -> (Option<Outcome>, Vec<(String, egui::Rect)>) {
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

        fn find(&mut self, d: &mut ImportDialog, text: &str) -> Option<egui::Pos2> {
            self.frame(d, vec![]).1.into_iter().find(|(t, _)| t == text).map(|(_, r)| r.center())
        }

        fn click(&mut self, d: &mut ImportDialog, pos: egui::Pos2) -> Option<Outcome> {
            let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            let a = self.frame(d, vec![egui::Event::PointerMoved(pos)]).0;
            let b = self.frame(d, vec![button(true)]).0;
            let c = self.frame(d, vec![button(false)]).0;
            a.or(b).or(c)
        }
    }

    #[test]
    fn mapping_combos_buttons_and_escape_inside_the_modal() {
        let path = file("modal.csv", "title;price\nПервая;1,5\nВторая;2\n");
        let mut d = dialog(&path);
        let mut h = Harness::new();
        h.frame(&mut d, vec![]);
        // preview: values as they will be written, and what the server assigns
        let shown = h.frame(&mut d, vec![]).1;
        for want in ["1.5", "Вторая", "<generated>", "<default>", "Строк данных: 2", "CSV / TSV", "Точка с запятой  ;"]
        {
            assert!(shown.iter().any(|(t, _)| t == want), "no \"{want}\" on screen: {:?}", shown.iter().map(|(t, _)| t).collect::<Vec<_>>());
        }
        // leave column price unset: choose "— leave unset" in its list
        let combos: Vec<egui::Pos2> = shown.iter().filter(|(t, _)| t == "price").map(|(_, r)| r.center()).collect();
        let price_combo = *combos.last().expect("price column list");
        h.click(&mut d, price_combo);
        let skip = h.frame(&mut d, vec![]).1.into_iter().rev().find(|(t, _)| t == "— не заполнять").map(|(_, r)| r.center()).unwrap();
        h.click(&mut d, skip);
        assert_eq!(d.map, vec![None, Some(0), None, None]);
        // deleting rows makes the button dangerous and names it as such
        let clear = h.find(&mut d, "Удалить все строки таблицы перед импортом").unwrap();
        h.click(&mut d, clear);
        assert!(d.clear);
        let go = h.find(&mut d, "Удалить строки и импортировать").expect("button with deletion");
        assert!(matches!(h.click(&mut d, go), Some(Outcome::Import)));
        // writing is running: "Stop", Esc also stops
        let job = d.job().unwrap();
        d.start(job);
        let stop = h.find(&mut d, "Остановить").unwrap();
        assert!(matches!(h.click(&mut d, stop), Some(Outcome::Stop)));
        let esc = egui::Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        assert!(matches!(h.frame(&mut d, vec![esc.clone()]).0, Some(Outcome::Stop)));
        d.fail("Импорт остановлен".into());
        assert!(matches!(h.frame(&mut d, vec![esc]).0, Some(Outcome::Cancel)));
        // a long path: without focus its end with the file name is shown; a click edits with the cursor at the end
        let shown = h.frame(&mut d, vec![]).1;
        let (text, rect) = shown.iter().find(|(t, _)| t.ends_with("modal.csv")).expect("file path on screen").clone();
        assert!(text.starts_with('…') || text == d.path, "{text}");
        h.click(&mut d, rect.center());
        h.frame(&mut d, vec![]);
        h.frame(&mut d, vec![egui::Event::Text("x".into())]);
        assert!(d.path.ends_with("modal.csvx"), "{}", d.path);
        std::fs::remove_file(&path).ok();
    }
}
