//! Results table: virtual scrolling, grid, sorting, local per-column filters,
//! cell selection (including a range in one column), copying, and editing values with the column type taken into account.

use super::col_jump::{self, ColJump};
use super::find::{self, Count, Field, FindBar, Mode};
use super::icons::{self, Icon};
use super::theme::{self, Palette, pal};
use super::widgets;
use crate::db::{Cell, Generated, ResultSet};
use crate::edit::{self, EditCol, EditTarget, Unset, ValueKind};
use crate::search::{MAX_MATCHES, Matcher};
use egui::text::{CCursor, CCursorRange, LayoutJob, TextFormat};
use egui::{
    Align, Align2, Color32, Event, Frame, Id, Key, Label, Layout, Margin, Modifiers, Order, Pos2, Rect, RichText, ScrollArea, Sense, Stroke,
    TextEdit, TextStyle, Ui, pos2, vec2,
};
use egui_extras::{Column, TableBuilder};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

static GENERATION: AtomicU64 = AtomicU64::new(1);

const SAMPLE_ROWS: usize = 200;
const MAX_CELL_CHARS: usize = 300;
fn row_h() -> f32 {
    theme::cs(26.0).round()
}

/// Estimate of the char width before the first frame: about 0.6 em for monospace table fonts.
/// Exact widths are measured by `GridState::measure_widths` with the real font.
fn char_w() -> f32 {
    theme::cs(theme::text_size::BODY * 0.6)
}

/// How many characters of a value to take into account for the column width.
const WIDTH_CHARS: usize = 60;
/// Cell text padding: 7 px on the left (as in `show`), the same on the right, plus room for rounding.
const CELL_PAD: f32 = 16.0;
/// Space in the header besides the name: key icon on the left (6 + 14 + 5 px), funnel and sort arrow on the right (40 px),
/// gap before the funnel.
const HEAD_PAD: f32 = 25.0 + 40.0 + 4.0;

/// Whether the table can be edited.
#[derive(Clone, Copy)]
pub enum Editing<'a> {
    /// Service table (for example, a list of columns) — editing is not provided
    No,
    /// Editing is not allowed; the reason is shown on attempt
    ReadOnly(&'a str),
    Yes(&'a EditTarget),
}

impl<'a> Editing<'a> {
    fn target(self) -> Option<&'a EditTarget> {
        match self {
            Editing::Yes(t) => Some(t),
            _ => None,
        }
    }
}

/// Selection: cells of one column or whole rows; rows are screen indexes.
#[derive(Clone)]
struct Selection {
    col: usize,
    rows: BTreeSet<usize>,
    anchor: usize,
    cursor: usize,
    /// Whole rows (click on the row number): all their cells are selected, `col` is where the cursor was,
    /// arrows start from there
    whole: bool,
}

impl Selection {
    fn single(row: usize, col: usize) -> Self {
        Self { col, rows: BTreeSet::from([row]), anchor: row, cursor: row, whole: false }
    }

    /// Whole row.
    fn row(row: usize, col: usize) -> Self {
        Self { whole: true, ..Self::single(row, col) }
    }

    /// Cell (screen row, column) — in a column cell selection (not whole rows).
    fn has_cell(&self, row: usize, col: usize) -> bool {
        !self.whole && self.col == col && self.rows.contains(&row)
    }

    /// Ctrl+click: add a row to the selection or remove it (the last one stays).
    fn toggle(&mut self, row: usize) {
        if !self.rows.remove(&row) || self.rows.is_empty() {
            self.rows.insert(row);
        }
        self.anchor = row;
        self.cursor = row;
    }

    fn extend_to(&mut self, to: usize) {
        let (a, b) = (self.anchor.min(to), self.anchor.max(to));
        self.rows = (a..=b).collect();
        self.cursor = to;
    }
}

/// Open cell editor.
struct CellEditor {
    col: usize,
    /// Screen row where the editor is
    row: usize,
    /// Data rows the value will be written to (the whole selection in the column)
    targets: Vec<usize>,
    orig: Cell,
    text: String,
    /// List item for boolean values and enums
    choice: usize,
    started: bool,
    /// Input started with a character: cursor at the end, otherwise select all
    caret_end: bool,
    /// The value was given explicitly (keyboard input, picked in the date window). Without this, an editor
    /// closed with the original text writes nothing: for a multi-cell selection it
    /// shows the value of only one of them.
    explicit: bool,
    /// In the previous frame the keyboard was in the date window (its field or list), not in the cell field
    pick_focus: bool,
    /// List of values (booleans, enums), not a text field
    list: bool,
}

impl CellEditor {
    /// There is something to write: the text changed, or the value was given explicitly for several cells
    /// (for a multi-cell selection the editor shows the value of only one of them).
    fn changed(&self) -> bool {
        !self.list && (self.text != self.orig.as_deref().unwrap_or("") || (self.explicit && self.targets.len() > 1))
    }
}

/// Local filter window for a column's values.
struct FilterPopup {
    col: usize,
    values: Vec<(Cell, usize)>,
    /// The column is numeric — values are compared as numbers
    numeric: bool,
    /// Sort by count: `Some(false)` — frequent first, `Some(true)` — rare first, `None` — by value
    by_count: Option<bool>,
    search: String,
    pos: Pos2,
    fresh: bool,
}

impl FilterPopup {
    /// Click on the "Count" header: frequent first → rare first → by value again,
    /// in a cycle, like table headers.
    fn cycle_count_sort(&mut self) {
        self.by_count = match self.by_count {
            None => Some(false),
            Some(false) => Some(true),
            Some(true) => None,
        };
        self.sort();
    }

    fn sort(&mut self) {
        let numeric = self.numeric;
        match self.by_count {
            None => self.values.sort_by(|a, b| cmp_cells(&a.0, &b.0, numeric)),
            // on equal counts — by value, so the order does not depend on previous clicks
            Some(asc) => self.values.sort_by(|a, b| {
                let by_n = if asc { a.1.cmp(&b.1) } else { b.1.cmp(&a.1) };
                by_n.then_with(|| cmp_cells(&a.0, &b.0, numeric))
            }),
        }
    }

    /// Numbers of values matching the search string, in the current order.
    fn matching(&self) -> Vec<usize> {
        let q = self.search.to_lowercase();
        self.values
            .iter()
            .enumerate()
            .filter(|(_, (v, _))| q.is_empty() || v.as_deref().unwrap_or("null").to_lowercase().contains(&q))
            .map(|(i, _)| i)
            .collect()
    }
}

/// Cells where the find-bar query matched (cache, until the query, data, or row order changes).
struct Hits {
    key: u64,
    matcher: Option<Matcher>,
    error: Option<String>,
    /// (screen row, column) in display order
    cells: Vec<(usize, usize)>,
    set: HashSet<(usize, usize)>,
}

/// Cell text for searching — as on screen: NULL is searched as `<null>`.
fn cell_text(v: &Cell) -> &str {
    v.as_deref().unwrap_or("<null>")
}

/// One operation for Ctrl+Z: cells and their previous edit state (None — there was no edit),
/// rows with their previous delete mark, and new rows (number in `GridState::added`) with their previous "row exists" flag.
#[derive(Default)]
struct UndoBatch {
    cells: Vec<((usize, usize), Option<Cell>)>,
    rows: Vec<(usize, bool)>,
    added: Vec<(usize, bool)>,
}

/// Row action from the toolbar above the table; [`show`] performs it in the same frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowCmd {
    /// New row at the end of the table (Alt+Insert)
    Add,
    /// Copies of the selected rows at the end of the table (Ctrl+D); counters and computed columns — `<generated>`
    Clone,
    /// Mark the selected rows for deletion or clear the mark (Delete); remove a new row
    Delete,
}

/// A row's link to another table by foreign key — its columns are already in this result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    /// Result columns — in key column order
    pub cols: Vec<usize>,
    /// The other table: the one this row references, and for an incoming link — the one referencing it
    pub schema: String,
    pub table: String,
    /// Columns of the other table — in the same order as `cols`
    pub other: Vec<String>,
    /// Incoming link: the other table references this one
    pub incoming: bool,
}

/// Follow a foreign key: open table `schema.table` with rows where the columns equal the values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Goto {
    pub schema: String,
    pub table: String,
    pub filter: Vec<(String, String)>,
}

/// How to copy the selection ("Copy as").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyFormat {
    Csv,
    Tsv,
    Json,
    Markdown,
    Insert,
    Update,
}

impl CopyFormat {
    pub const ALL: [CopyFormat; 6] =
        [CopyFormat::Csv, CopyFormat::Tsv, CopyFormat::Json, CopyFormat::Markdown, CopyFormat::Insert, CopyFormat::Update];

    pub fn label(self) -> &'static str {
        match self {
            CopyFormat::Csv => "CSV",
            CopyFormat::Tsv => "TSV (Excel)",
            CopyFormat::Json => "JSON",
            CopyFormat::Markdown => "Markdown",
            CopyFormat::Insert => "SQL INSERT",
            CopyFormat::Update => "SQL UPDATE",
        }
    }
}

/// "Copy as": result columns and rows — values as the table shows them (with edits).
pub struct CopyAs {
    pub format: CopyFormat,
    pub columns: Vec<usize>,
    pub rows: Vec<Vec<Cell>>,
}

/// Open a cell value in a separate window (Shift+Enter, double-click on a read-only cell).
#[derive(Clone, Debug)]
pub struct ValueOpen {
    pub column: String,
    pub value: Cell,
    /// Data row and column to write the changed value to; `None` — view only
    pub cell: Option<(usize, usize)>,
    pub nullable: bool,
    /// JSON column: the window immediately shows the value indented
    pub json: bool,
    /// Table data generation: if it changed, the row may be a different one
    pub generation: u64,
}

#[derive(Default)]
pub struct GridState {
    /// Sorting: (column, ascending) — the first is primary, the following ones break ties
    pub sort: Vec<(usize, bool)>,
    sel: Option<Selection>,
    /// Data rows in display order (after filters and sorting)
    order: Vec<usize>,
    rows_len: usize,
    numeric: Vec<bool>,
    widths: Vec<f32>,
    /// Font scale the widths were computed for
    widths_scale: f32,
    /// Widths are still estimated by character count — measure them with the real font in the nearest frame
    widths_rough: bool,
    /// Changes with new data, to reset column widths
    generation: u64,
    client_sort: bool,
    /// Local filters: allowed values by column (empty — no filter)
    filters: Vec<HashSet<Cell>>,
    filter_popup: Option<FilterPopup>,
    /// Unsaved edits: (data row, column) → new value
    edits: BTreeMap<(usize, usize), Cell>,
    /// Data rows marked for deletion (deleted from the DB when changes are written).
    /// Their edits stay here in case the mark is cleared, but are not written
    deleted: BTreeSet<usize>,
    /// New rows not yet written to the DB: the k-th one is data row `rows_len + k` (past the end of the result),
    /// on screen — always at the end, in addition order. `false` — the row was removed (Delete); Ctrl+Z brings it back.
    /// Values are in `edits`; whatever is missing there will be assigned by the server (`<generated>`, `<default>`, NULL)
    added: Vec<bool>,
    /// Toolbar button above the table: what to do with rows in the nearest [`show`]
    row_cmd: Option<RowCmd>,
    /// Edit history for Ctrl+Z
    undo: Vec<UndoBatch>,
    editor: Option<CellEditor>,
    committing: bool,
    dragging: bool,
    /// Dragging over row numbers — whole rows are selected
    dragging_rows: bool,
    scroll_to: Option<usize>,
    /// The last click was on the table — keys control it
    active: bool,
    /// Find in the table (Ctrl+F)
    find: FindBar,
    hits: Option<Hits>,
    /// "Show only rows with matches" — a condition for the row order, like local filters
    row_filter: Option<Matcher>,
    /// Found cell to scroll horizontally to its column when it is drawn
    /// (the row may still be off-screen — its scroll happens a frame later)
    hscroll_cell: Option<(usize, usize)>,
    /// The query changed — select the first found cell from the current position
    find_reveal: bool,
    /// Go to a column by name (Ctrl+G)
    col_jump: ColJump,
    /// Toolbar buttons above the table were pressed: open or close find, the go-to-column window
    find_toggle: bool,
    jump_toggle: bool,
    /// Go-to-column button in the toolbar above the table in this frame: clicking it is not a click past the window
    jump_btn: Option<Rect>,
    /// The go-to window was opened by a toolbar button — and sits under it
    jump_under_btn: bool,
    /// Column to scroll horizontally to (by its header — it is always visible), and whether to
    /// put it in the middle (go to by name) or just show it at the edge (arrows)
    hscroll_col: Option<(usize, bool)>,
    /// Column jumped to by name, and when: it flashes briefly so it can be seen
    col_flash: Option<(usize, f64)>,
    /// First and last screen rows, fully visible (from the previous frame)
    view_rows: Option<(usize, usize)>,
    /// Space under the last row (px): the floating pager is there, rows scroll above it
    bottom_space: f32,
    /// Column widths as the table showed them in the previous frame (including manual stretching)
    shown_widths: Vec<f32>,
    /// A row was added: check whether `<generated>` and other placeholders fit in their columns
    refit: bool,
    /// Column order on screen (data columns); empty — as in the result
    col_order: Vec<usize>,
    /// Hidden columns (data columns)
    hidden: BTreeSet<usize>,
    /// Names of the columns whose order and hidden set are remembered: a new result with the same columns keeps them
    layout_names: Vec<String>,
    /// Changes with column order and set: the table takes their widths again
    layout_gen: u64,
    /// A column header is being dragged (data column)
    col_drag: Option<usize>,
    /// Record view: result rows as columns, columns as rows
    transposed: bool,
    /// Foreign-key links (the app sets them when it learns the table's keys)
    links: Vec<Link>,
    /// Selection summary: key (selection and edits) and text
    agg_cache: Option<(u64, Option<String>)>,
    /// Cell whose context menu was opened in record view (screen row, column)
    menu_cell: Option<(usize, usize)>,
}

/// Column highlight after a jump: holds, then fades.
const FLASH_HOLD: f64 = 0.5;
const FLASH_FADE: f64 = 1.0;

fn flash_alpha(dt: f64) -> f32 {
    (1.0 - ((dt - FLASH_HOLD) / FLASH_FADE).clamp(0.0, 1.0)) as f32
}

pub struct GridOutput {
    pub header_clicked: Option<usize>,
    /// Click on a header with Shift — add the column to the sort
    pub header_add: bool,
    pub open_value: Option<ValueOpen>,
    /// "Copy as" — the app builds the text (it knows the dialect, table, and column types)
    pub copy_as: Option<CopyAs>,
    /// Foreign-key navigation
    pub goto: Option<Goto>,
    /// Where the table is drawn (for the pager on top of it)
    pub area: Rect,
    /// Ctrl+Enter was pressed — apply the changes to the DB
    pub commit: bool,
    /// Status-bar message: (text, is-error)
    pub notify: Option<(String, bool)>,
    /// The "Export data…" item was chosen in the context menu
    pub export: bool,
    /// "Find in database": where else the cell value occurs
    pub find_value: Option<String>,
}

enum HeaderCmd {
    Filter(usize, Pos2),
    ClearFilter(usize),
    ClearAll,
    SelectColumn(usize),
    Sort(usize, bool),
    Hide(usize),
    Show(usize),
    ShowAll,
    /// Move a column before another one (`None` — to the end)
    Move(usize, Option<usize>),
}

enum MenuCmd {
    Edit(usize, usize),
    SetNull(usize, usize),
    Revert(usize, usize),
    /// Mark the selection's rows for deletion or clear the mark
    Delete(usize, usize),
    /// The same from the row-number menu: the selection is whole rows
    DeleteRows,
    /// Clone the selection's rows (or the cell's row if the click was not on the selection)
    Clone(usize, usize),
    /// The same from the row-number menu
    CloneRows,
    AddRow,
    Copy(usize, usize),
    FilterBy(usize, Cell),
    /// Open the value in a separate window
    Open(usize, usize),
    CopyAs(usize, usize, CopyFormat),
    Paste(usize, usize),
    Transpose,
}

fn est_width(s: &str) -> f32 {
    s.chars().take(WIDTH_CHARS).count() as f32 * char_w() + CELL_PAD
}

impl GridState {
    pub fn new(rs: &ResultSet) -> Self {
        let mut s = Self { client_sort: true, ..Default::default() };
        s.prepare(rs);
        s
    }

    /// Recompute the service data for a new result (edits and filters are reset).
    pub fn prepare(&mut self, rs: &ResultSet) {
        let n = rs.columns.len();
        let sample = &rs.rows[..rs.rows.len().min(SAMPLE_ROWS)];
        self.numeric = (0..n)
            .map(|c| {
                let mut any = false;
                let all = sample.iter().all(|r| match r.get(c).and_then(|v| v.as_deref()) {
                    None => true,
                    Some(v) => {
                        any = true;
                        v.parse::<f64>().is_ok()
                    }
                });
                any && all
            })
            .collect();
        self.widths = (0..n)
            .map(|c| {
                let head = est_width(&rs.columns[c]) - CELL_PAD + HEAD_PAD;
                let body = sample.iter().filter_map(|r| r.get(c).and_then(|v| v.as_deref())).map(est_width).fold(0.0f32, f32::max);
                head.max(body).clamp(70.0, 420.0)
            })
            .collect();
        self.widths_scale = theme::code_scale();
        self.widths_rough = true;
        self.rows_len = rs.rows.len();
        self.order = (0..rs.rows.len()).collect();
        self.filters = vec![HashSet::new(); n];
        self.filter_popup = None;
        self.sel = None;
        self.sort.clear();
        // column order and hidden columns — while the columns are the same (next page, refresh, same query)
        if self.layout_names != rs.columns {
            self.col_order.clear();
            self.hidden.clear();
            self.layout_names = rs.columns.clone();
        }
        self.col_drag = None;
        self.agg_cache = None;
        self.edits.clear();
        self.deleted.clear();
        self.added.clear();
        self.row_cmd = None;
        self.undo.clear();
        self.editor = None;
        self.committing = false;
        self.dragging = false;
        self.dragging_rows = false;
        self.scroll_to = None;
        // the find bar stays open with the same query, and "Show only rows with matches" —
        // is a filter, and is reset together with the rest
        self.hits = None;
        self.row_filter = None;
        self.find.only_rows = false;
        self.hscroll_cell = None;
        self.col_jump.open = false;
        self.hscroll_col = None;
        self.col_flash = None;
        self.view_rows = None;
        self.generation = GENERATION.fetch_add(1, AtomicOrdering::Relaxed);
    }

    fn passes(&self, rs: &ResultSet, r: usize, skip: Option<usize>) -> bool {
        self.filters.iter().enumerate().all(|(c, set)| set.is_empty() || Some(c) == skip || rs.rows[r].get(c).is_some_and(|v| set.contains(v)))
            && self.row_filter.as_ref().is_none_or(|m| rs.rows[r].iter().any(|v| m.is_match(cell_text(v))))
    }

    /// Ctrl+F over the table: open the find bar or go to it.
    pub fn open_find(&mut self, ctx: &egui::Context) {
        self.find.open_with(ctx, None, false);
        self.find_reveal = true;
    }

    /// Open the go-to-column-by-name window; `back` is the field to return focus to on Esc,
    /// `under_btn` — opened by a toolbar button (the window will sit under it).
    fn open_col_jump(&mut self, back: Option<Id>, under_btn: bool) {
        if self.editor.is_none() {
            self.col_jump.open(back);
            self.jump_under_btn = under_btn;
        }
    }

    fn jump_id(&self) -> Id {
        Id::unique(("grid-goto-column", self.generation))
    }

    /// Search buttons from the toolbar above the table ([`search_buttons`]); call every frame before [`show`].
    pub fn on_search_buttons(&mut self, b: SearchButtons) {
        self.find_toggle |= b.find;
        self.jump_toggle |= b.jump;
        self.jump_btn = Some(b.jump_rect);
        if b.transpose {
            self.toggle_transposed();
        }
    }

    /// Debug (ROWJOIN_OPEN_GOTO_COLUMN): open the go-to-column window with a query,
    /// and with a leading `>` — jump straight to the first match (the highlight then stays on — for a screenshot).
    #[cfg(debug_assertions)]
    pub fn debug_open_col_jump(&mut self, rs: &ResultSet, query: &str) {
        match query.strip_prefix('>') {
            Some(q) => {
                if let Some(&(c, _)) = col_jump::rank(&rs.columns, q).first() {
                    self.jump_to_column(c, f64::INFINITY);
                }
            }
            None => self.col_jump.open_with(query),
        }
    }

    /// Debug (ROWJOIN_OPEN_EDIT): open a cell editor — screen row, column by name.
    /// This way the date window is visible in a screenshot without clicks.
    #[cfg(debug_assertions)]
    pub fn debug_open_editor(&mut self, rs: &ResultSet, target: &EditTarget, row: usize, col: &str) {
        let Some(c) = rs.columns.iter().position(|n| n == col) else { return };
        if row < self.order.len() {
            self.active = true;
            self.sel = Some(Selection::single(row, c));
            if let Err(e) = self.begin_edit(rs, target, None) {
                eprintln!("ROWJOIN_OPEN_EDIT: {e}");
            }
        }
    }

    /// Debug (ROWJOIN_OPEN_GRID): commands separated by `;` — show in a screenshot, without clicks, sorting,
    /// hidden and moved columns, the selection summary, paste, record view, the value window.
    /// `hide:col`, `move:col:before_col`, `sort:col[:desc]` (add to the sort), `sel:col:from-to`,
    /// `paste:col:row:text` (`\t` and `\n` are a tab and a newline), `record`, `value:col:row`.
    /// The value window — in the return value.
    #[cfg(debug_assertions)]
    pub fn debug_commands(&mut self, rs: &ResultSet, target: Option<&EditTarget>, spec: &str) -> Option<ValueOpen> {
        let n = rs.columns.len();
        let col = |name: &str| rs.columns.iter().position(|c| c == name);
        let mut open = None;
        for cmd in spec.split(';').map(str::trim).filter(|c| !c.is_empty()) {
            let parts: Vec<&str> = cmd.splitn(4, ':').collect();
            match parts.as_slice() {
                ["hide", c] => {
                    if let Some(c) = col(c) {
                        self.hide_col(c, n);
                    }
                }
                ["move", c, before] => {
                    if let Some(c) = col(c) {
                        self.move_col(c, col(before), n);
                    }
                }
                ["sort", c, rest @ ..] => {
                    if let Some(c) = col(c) {
                        self.sort.retain(|(x, _)| *x != c);
                        self.sort.push((c, rest.first() != Some(&"desc")));
                        self.rebuild_order(rs);
                    }
                }
                ["sel", c, range] => {
                    let (a, b) = range.split_once('-').unwrap_or((range, range));
                    if let (Some(c), Ok(a), Ok(b)) = (col(c), a.parse::<usize>(), b.parse::<usize>()) {
                        let rows: BTreeSet<usize> = (a.min(b)..=a.max(b)).filter(|&r| r < self.order.len()).collect();
                        if let (Some(&first), Some(&last)) = (rows.first(), rows.last()) {
                            self.active = true;
                            self.sel = Some(Selection { col: c, rows, anchor: first, cursor: last, whole: false });
                        }
                    }
                }
                ["paste", c, r, text] => {
                    if let (Some(c), Ok(r), Some(t)) = (col(c), r.parse::<usize>(), target) {
                        self.sel = Some(Selection::single(r, c));
                        match self.paste(rs, t, &text.replace("\\t", "\t").replace("\\n", "\n")) {
                            Ok(m) => eprintln!("ROWJOIN_OPEN_GRID: {m}"),
                            Err(e) => eprintln!("ROWJOIN_OPEN_GRID: {e}"),
                        }
                    }
                }
                ["record"] => self.toggle_transposed(),
                ["value", c, r] => {
                    if let (Some(c), Ok(r)) = (col(c), r.parse::<usize>())
                        && r < self.order.len()
                    {
                        self.sel = Some(Selection::single(r, c));
                        open = Some(self.value_request(rs, target, r, c));
                    }
                }
                _ => eprintln!("ROWJOIN_OPEN_GRID: unknown command {cmd}"),
            }
        }
        open
    }

    /// Debug (ROWJOIN_OPEN_NEW_ROWS): clone the screen rows `rows` and add an empty one —
    /// the new rows are visible in a screenshot without clicks.
    #[cfg(debug_assertions)]
    pub fn debug_new_rows(&mut self, rs: &ResultSet, target: &EditTarget, rows: &[usize]) {
        let rows: Vec<usize> = rows.iter().copied().filter(|&r| r < self.order.len()).collect();
        if let Some(&first) = rows.first() {
            self.sel = Some(Selection { col: 0, rows: rows.iter().copied().collect(), anchor: first, cursor: first, whole: true });
            self.clone_rows(rs, target);
        }
        self.add_row(target);
    }

    /// Go to a column: select its cell in the current row (if it is on screen, otherwise in the first visible one),
    /// scroll to the column and flash it briefly.
    fn jump_to_column(&mut self, col: usize, now: f64) {
        // a hidden column is jumped to in order to see it — it is on screen again
        if self.hidden.remove(&col) {
            self.layout_changed(self.layout_names.len());
        }
        let n = self.order.len();
        if n > 0 && self.editor.is_none() {
            let row = match (self.sel.as_ref().map(|s| s.cursor), self.view_rows) {
                (Some(r), Some((a, b))) if (a..=b).contains(&r) => r,
                (_, Some((a, _))) => a,
                (Some(r), None) => r,
                (None, None) => 0,
            };
            self.sel = Some(Selection::single(row.min(n - 1), col));
        }
        self.hscroll_col = Some((col, true));
        self.col_flash = Some((col, now));
        self.active = true;
    }

    /// Debug (ROWJOIN_OPEN_FIND): open find in the table with a query, without focus in the field.
    #[cfg(debug_assertions)]
    pub fn debug_open_find(&mut self, rs: &ResultSet, query: &str, opts: crate::search::FindOpts, only_rows: bool) {
        self.find = FindBar { open: true, query: query.into(), opts, only_rows, ..Default::default() };
        self.find_reveal = true;
        self.apply_row_filter(rs);
    }

    /// Cache key for matches: the query and everything the screen cells depend on.
    fn hits_key(&self, rs: &ResultSet) -> u64 {
        let mut h = std::hash::DefaultHasher::new();
        (&self.find.query, self.find.opts, self.generation, rs.rows.len(), rs.columns.len()).hash(&mut h);
        (&self.order, &self.edits, &self.deleted, &self.added, self.layout_gen).hash(&mut h);
        h.finish()
    }

    /// Find cells matching the query (in display order), if something changed since last time.
    fn refresh_hits(&mut self, rs: &ResultSet) {
        if !self.find.open || self.find.query.is_empty() {
            self.hits = None;
            return;
        }
        let key = self.hits_key(rs);
        if self.hits.as_ref().is_some_and(|h| h.key == key) {
            return;
        }
        let (matcher, error) = match Matcher::new(&self.find.query, self.find.opts) {
            Ok(m) => (m, None),
            Err(e) => (None, Some(e)),
        };
        let mut cells = Vec::new();
        let cols = self.visible_cols(rs.columns.len());
        if let Some(m) = &matcher {
            'rows: for (ri, &di) in self.order.iter().enumerate() {
                for &ci in &cols {
                    // for a delete-marked row on screen — the DB values
                    if m.is_match(cell_text(self.shown_value(rs, di, ci))) {
                        cells.push((ri, ci));
                        if cells.len() >= MAX_MATCHES {
                            break 'rows;
                        }
                    }
                }
            }
        }
        let set = cells.iter().copied().collect();
        self.hits = Some(Hits { key, matcher, error, cells, set });
    }

    /// Rebuild the row order, keeping the selection on the same data row (if it is still visible).
    fn rebuild_order_keep_sel(&mut self, rs: &ResultSet) {
        let keep = self.sel.as_ref().map(|s| (self.data_row(s.cursor), s.col, s.whole));
        self.rebuild_order(rs);
        if let Some((d, c, whole)) = keep
            && let Some(r) = self.order.iter().position(|&x| x == d)
        {
            self.sel = Some(Selection { whole, ..Selection::single(r, c) });
            self.scroll_to = Some(r);
        }
    }

    /// "Show only rows with matches": the condition from the current query (or clearing it) and the new row order.
    fn apply_row_filter(&mut self, rs: &ResultSet) {
        let before = self.row_filter.is_some();
        self.row_filter = if self.find.open && self.find.only_rows { Matcher::new(&self.find.query, self.find.opts).ok().flatten() } else { None };
        if before || self.row_filter.is_some() {
            self.rebuild_order_keep_sel(rs);
        }
    }

    /// Close the find bar: the highlight and "Show only rows with matches" are cleared, keys go back to the table.
    fn close_find(&mut self, rs: &ResultSet) {
        self.find.open = false;
        self.find.only_rows = false;
        self.apply_row_filter(rs);
        self.hits = None;
        self.active = true;
    }

    /// Row order of `rs` with the current filters and sorting (if the table itself sorts).
    /// `rs` may also be another result with the same columns — for example, all query rows for export.
    pub fn order_for(&self, rs: &ResultSet) -> Vec<usize> {
        let same = self.filters.len() == rs.columns.len();
        let mut order: Vec<usize> = (0..rs.rows.len()).filter(|&r| !same || self.passes(rs, r, None)).collect();
        let keys: Vec<(usize, bool, bool)> = self
            .sort
            .iter()
            .filter(|(c, _)| *c < rs.columns.len())
            .map(|&(c, asc)| (c, asc, self.numeric.get(c).copied().unwrap_or(false)))
            .collect();
        if self.client_sort && same && !keys.is_empty() {
            order.sort_by(|&a, &b| {
                keys.iter()
                    .map(|&(c, asc, numeric)| {
                        let o = cmp_cells(&rs.rows[a][c], &rs.rows[b][c], numeric);
                        if asc { o } else { o.reverse() }
                    })
                    .find(|o| o.is_ne())
                    .unwrap_or(Ordering::Equal)
            });
        }
        order
    }

    /// Columns on screen in order (data columns): with reordering applied and hidden ones removed.
    pub fn visible_cols(&self, n: usize) -> Vec<usize> {
        let order: Vec<usize> = if self.col_order.len() == n { self.col_order.clone() } else { (0..n).collect() };
        order.into_iter().filter(|c| !self.hidden.contains(c)).collect()
    }

    /// How many columns are hidden.
    #[cfg(test)]
    pub fn hidden_count(&self) -> usize {
        self.hidden.len()
    }

    /// The column order or set changed: manually stretched widths are kept, the table is rebuilt,
    /// the selection moves from a hidden column to the nearest visible one.
    fn layout_changed(&mut self, n: usize) {
        if self.shown_widths.len() == self.widths.len() {
            self.widths = self.shown_widths.clone();
        }
        self.layout_gen += 1;
        self.hits = None;
        let cols = self.visible_cols(n);
        if let Some(s) = self.sel.as_mut()
            && !cols.contains(&s.col)
            && let Some(&c) = cols.iter().min_by_key(|&&c| c.abs_diff(s.col))
        {
            s.col = c;
        }
        if self.editor.as_ref().is_some_and(|e| self.hidden.contains(&e.col)) {
            self.editor = None;
        }
    }

    /// Hide a column; the last visible one cannot be hidden (`false`).
    fn hide_col(&mut self, c: usize, n: usize) -> bool {
        if self.visible_cols(n).len() <= 1 {
            return false;
        }
        self.hidden.insert(c);
        self.layout_changed(n);
        true
    }

    fn show_col(&mut self, c: usize, n: usize) {
        if self.hidden.remove(&c) {
            self.layout_changed(n);
        }
    }

    fn show_all_cols(&mut self, n: usize) {
        if !self.hidden.is_empty() {
            self.hidden.clear();
            self.layout_changed(n);
        }
    }

    /// Move column `c` before column `before` (`None` — to the end).
    fn move_col(&mut self, c: usize, before: Option<usize>, n: usize) {
        let mut order: Vec<usize> = if self.col_order.len() == n { self.col_order.clone() } else { (0..n).collect() };
        let Some(from) = order.iter().position(|&x| x == c) else { return };
        order.remove(from);
        let at = before.and_then(|b| order.iter().position(|&x| x == b)).unwrap_or(order.len());
        order.insert(at, c);
        if order != self.col_order && !(self.col_order.is_empty() && order.iter().copied().eq(0..n)) {
            self.col_order = order;
            self.layout_changed(n);
        }
    }

    /// Neighbouring visible column: `step` is how many columns to the right (negative — to the left), up to the edge.
    fn col_step(&self, c: usize, step: isize, n: usize) -> usize {
        let cols = self.visible_cols(n);
        let Some(pos) = cols.iter().position(|&x| x == c) else { return cols.first().copied().unwrap_or(0) };
        cols[(pos as isize + step).clamp(0, cols.len() as isize - 1) as usize]
    }

    /// Record view (rows and columns swapped).
    #[cfg(test)]
    pub fn is_transposed(&self) -> bool {
        self.transposed
    }

    pub fn toggle_transposed(&mut self) {
        self.transposed = !self.transposed;
        self.editor = None;
        self.active = true;
        if let Some(s) = &self.sel {
            self.scroll_to = Some(s.cursor);
        }
    }

    /// Foreign-key links of this result's table (navigation to linked rows).
    pub fn set_links(&mut self, links: Vec<Link>) {
        self.links = links;
    }

    #[cfg(test)]
    pub fn links(&self) -> &[Link] {
        &self.links
    }

    /// Data generation: changes with every new result.
    #[cfg(test)]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Selection cells: (data row, column) in display order.
    fn selected_cells(&self, ncols: usize) -> Vec<(usize, usize)> {
        let Some(s) = &self.sel else { return Vec::new() };
        let cols = if s.whole { self.visible_cols(ncols) } else { vec![s.col] };
        s.rows.iter().flat_map(|&r| cols.iter().map(move |&c| (r, c))).map(|(r, c)| (self.data_row(r), c)).collect()
    }

    /// Selection summary for the bar below the table: count, and for numbers — sum, average, minimum, and maximum.
    /// `None` — fewer than two cells are selected.
    pub fn selection_summary(&mut self, rs: &ResultSet) -> Option<String> {
        let mut h = std::hash::DefaultHasher::new();
        if let Some(s) = &self.sel {
            (s.col, &s.rows, s.whole).hash(&mut h);
        }
        (self.generation, &self.edits, &self.order, &self.hidden, &self.col_order, rs.rows.len()).hash(&mut h);
        let key = h.finish();
        if let Some((k, text)) = &self.agg_cache
            && *k == key
        {
            return text.clone();
        }
        let cells = self.selected_cells(rs.columns.len());
        let text = (cells.len() > 1).then(|| {
            let agg = crate::gridops::aggregate(cells.iter().map(|&(di, c)| self.shown_value(rs, di, c)));
            let mut parts = vec![t!("grid-agg-count", n = agg.count)];
            if let Some(n) = agg.num {
                parts.push(t!("grid-agg-sum", value = n.sum));
                parts.push(t!("grid-agg-avg", value = n.avg));
                parts.push(t!("grid-agg-min", value = n.min));
                parts.push(t!("grid-agg-max", value = n.max));
            }
            if agg.nulls > 0 {
                parts.push(t!("grid-agg-nulls", n = agg.nulls));
            }
            parts.join(" · ")
        });
        self.agg_cache = Some((key, text.clone()));
        text
    }

    /// Cell value window (screen row, column): editing, if the table can be edited and the cell can be changed.
    fn value_request(&self, rs: &ResultSet, target: Option<&EditTarget>, ri: usize, ci: usize) -> ValueOpen {
        let di = self.data_row(ri);
        let col = target.and_then(|t| t.col(ci));
        let editable = col.is_some_and(|c| c.writable()) && !self.deleted.contains(&di) && !self.committing;
        ValueOpen {
            column: rs.columns[ci].clone(),
            value: self.shown_value(rs, di, ci).clone(),
            cell: editable.then_some((di, ci)),
            nullable: col.is_none_or(|c| c.nullable),
            json: col.is_some_and(|c| c.kind == ValueKind::Json),
            generation: self.generation,
        }
    }

    /// Write a value from the value window into a cell (data row, column): validation is the same as for the cell editor.
    /// Error — the value does not fit the column or the data is already different.
    pub fn set_cell(
        &mut self,
        rs: &ResultSet,
        target: &EditTarget,
        generation: u64,
        di: usize,
        ci: usize,
        value: Option<&str>,
    ) -> Result<(), String> {
        if generation != self.generation {
            return Err(t!("grid-value-stale"));
        }
        if self.committing {
            return Err(t!("grid-saving-wait"));
        }
        if self.deleted.contains(&di) {
            return Err(t!("grid-row-marked-deleted"));
        }
        let col = target.col(ci).filter(|c| c.writable()).ok_or_else(|| t!("grid-value-readonly"))?;
        let v = match value {
            None if col.nullable => None,
            None => return Err(t!("grid-value-not-null", column = col.name.clone())),
            Some(text) => edit::parse_input(target.dialect, &col.kind, col.nullable, text)?,
        };
        // an empty string in a text column is an empty string, not NULL: NULL is set separately
        let v = match (value, v) {
            (Some(""), None) if col.kind == ValueKind::Text => Some(String::new()),
            (_, v) => v,
        };
        self.apply_value(rs, ci, &[di], v);
        Ok(())
    }

    /// Paste from the clipboard (Ctrl+V): a block of cells — from the cursor cell rightward (over on-screen columns)
    /// and downward; a single value — into all selected cells. If there are more rows than remain to the end, the missing ones
    /// are added as new rows. Each value is validated as on input; if any one does not fit, nothing changes.
    /// Read-only columns are skipped. One operation for Ctrl+Z. Ok — a status-bar message.
    fn paste(&mut self, rs: &ResultSet, target: &EditTarget, text: &str) -> Result<String, String> {
        let block = crate::gridops::parse_tsv(text);
        let Some(s) = self.sel.clone() else { return Err(t!("grid-paste-select")) };
        if block.is_empty() {
            return Err(t!("grid-paste-empty"));
        }
        if self.committing {
            return Err(t!("grid-saving-wait"));
        }
        let ncols = rs.columns.len();
        let cols = self.visible_cols(ncols);
        let start_col = cols.iter().position(|&c| c == s.col).unwrap_or(0);
        // (screen row or a new row past the end, column, text)
        let mut cells: Vec<(usize, usize, &str)> = Vec::new();
        let single = block.len() == 1 && block[0].len() == 1;
        if single && (s.rows.len() > 1 || s.whole) {
            let targets: Vec<usize> = if s.whole { cols.clone() } else { vec![s.col] };
            for &r in &s.rows {
                for &c in &targets {
                    cells.push((r, c, block[0][0].as_str()));
                }
            }
        } else {
            let top = s.rows.first().copied().unwrap_or(s.cursor);
            for (i, line) in block.iter().enumerate() {
                for (j, v) in line.iter().enumerate() {
                    let Some(&c) = cols.get(start_col + j) else { break };
                    cells.push((top + i, c, v.as_str()));
                }
            }
            let too_wide = block.iter().map(Vec::len).max().unwrap_or(0) > cols.len() - start_col;
            if too_wide {
                return Err(t!("grid-paste-too-wide", n = cols.len() - start_col));
            }
        }
        let nrows = self.order.len();
        let extra = cells.iter().map(|c| c.0 + 1).max().unwrap_or(0).saturating_sub(nrows);
        // validate everything first, then change
        let mut values: Vec<(usize, usize, Cell)> = Vec::new();
        let mut skipped = 0;
        for &(r, c, text) in &cells {
            let Some(col) = target.col(c).filter(|col| col.writable()) else {
                skipped += 1;
                continue;
            };
            if r < nrows && self.deleted.contains(&self.data_row(r)) {
                return Err(t!("grid-row-marked-deleted"));
            }
            let v = edit::parse_input(target.dialect, &col.kind, col.nullable, text)
                .map_err(|e| t!("grid-paste-bad-value", row = r + 1, column = rs.columns[c].clone(), error = e))?;
            values.push((r, c, v));
        }
        if values.is_empty() {
            return Err(t!("grid-paste-readonly"));
        }
        let mut batch = UndoBatch::default();
        let mut new_rows: Vec<usize> = Vec::new();
        for _ in 0..extra {
            new_rows.push(self.push_row(Vec::new(), &mut batch));
        }
        let mut count = 0;
        for (r, c, v) in values {
            let di = if r < nrows { self.data_row(r) } else { new_rows[r - nrows] };
            let key = (di, c);
            let prev = self.edits.get(&key).cloned();
            let next = if self.is_new(di) {
                Some(v)
            } else {
                let Some(orig) = rs.rows.get(di).and_then(|row| row.get(c)) else { continue };
                (*orig != v).then_some(v)
            };
            count += 1;
            if prev != next {
                match &next {
                    Some(x) => self.edits.insert(key, x.clone()),
                    None => self.edits.remove(&key),
                };
                batch.cells.push((key, prev));
            }
        }
        if !batch.cells.is_empty() || !batch.added.is_empty() {
            self.undo.push(batch);
        }
        if extra > 0 {
            self.sync_added();
        }
        let mut msg = t!("grid-pasted", n = count);
        if extra > 0 {
            msg.push_str(&format!(" · {}", t!("grid-pasted-rows", n = extra)));
        }
        if skipped > 0 {
            msg.push_str(&format!(" · {}", t!("grid-pasted-skipped", n = skipped)));
        }
        Ok(msg)
    }

    /// "Copy all with headers (TSV)": the header and rows as the table shows them (order, filters, on-screen columns) — TSV.
    fn all_text(&self, rs: &ResultSet) -> String {
        let cols = self.visible_cols(rs.columns.len());
        let mut out = cols.iter().map(|&c| rs.columns[c].as_str()).collect::<Vec<_>>().join("\t");
        for &di in &self.order {
            out.push('\n');
            out.push_str(&cols.iter().map(|&c| tsv_escape(self.shown_value(rs, di, c))).collect::<Vec<_>>().join("\t"));
        }
        out
    }

    /// "Copy as": the selection's cells with values as the table shows them.
    fn copy_as(&self, rs: &ResultSet, format: CopyFormat) -> Option<CopyAs> {
        let s = self.sel.as_ref()?;
        let columns = if s.whole { self.visible_cols(rs.columns.len()) } else { vec![s.col] };
        let rows = s.rows.iter().map(|&r| columns.iter().map(|&c| self.shown_value(rs, self.data_row(r), c).clone()).collect()).collect();
        Some(CopyAs { format, columns, rows })
    }

    /// Follow a link from screen row `ri`; `None` — NULLs in the key columns (the row references nothing).
    fn goto_link(&self, rs: &ResultSet, link: &Link, ri: usize) -> Option<Goto> {
        let di = self.data_row(ri);
        let filter = link
            .cols
            .iter()
            .zip(&link.other)
            .map(|(&c, name)| self.shown_value(rs, di, c).clone().map(|v| (name.clone(), v)))
            .collect::<Option<Vec<_>>>()?;
        Some(Goto { schema: link.schema.clone(), table: link.table.clone(), filter })
    }

    /// Row order on screen: filters, then sorting. An open editor moves
    /// together with its row (its position is the screen row); if a filter hid it — it closes.
    fn rebuild_order(&mut self, rs: &ResultSet) {
        let editing = self.editor.as_ref().map(|e| self.data_row(e.row));
        self.order = self.order_for(rs);
        // filters and sorting do not touch new rows: they are at the end, in addition order
        self.order.extend(self.added_rows());
        self.sel = None;
        match editing.and_then(|d| self.order.iter().position(|&x| x == d)) {
            Some(row) => {
                if let Some(ed) = self.editor.as_mut() {
                    ed.row = row;
                    ed.started = false;
                    ed.caret_end = true;
                }
                self.scroll_to = Some(row);
            }
            None => self.editor = None,
        }
    }

    /// The data row corresponding to a screen row.
    pub fn data_row(&self, display_row: usize) -> usize {
        self.order.get(display_row).copied().unwrap_or(display_row)
    }

    /// How many result rows are visible after local filters (new rows — at the end of the order — do not count:
    /// `data_row(0..visible_rows())` — result rows only).
    pub fn visible_rows(&self) -> usize {
        self.order.len() - self.add_count()
    }

    /// New row (not yet written to the DB): a data row past the end of the result.
    fn is_new(&self, di: usize) -> bool {
        di >= self.rows_len
    }

    /// New rows (data rows) in addition order.
    pub fn added_rows(&self) -> Vec<usize> {
        self.added.iter().enumerate().filter(|(_, alive)| **alive).map(|(k, _)| self.rows_len + k).collect()
    }

    /// How many new rows will be added.
    pub fn add_count(&self) -> usize {
        self.added.iter().filter(|a| **a).count()
    }

    /// Whether there is a selection (for the "Clone" and "Delete" buttons).
    pub fn has_selection(&self) -> bool {
        self.sel.as_ref().is_some_and(|s| !s.rows.is_empty())
    }

    /// Toolbar button above the table; performed in the nearest [`show`].
    pub fn on_row_command(&mut self, cmd: RowCmd) {
        self.row_cmd = Some(cmd);
    }

    /// Space under the last row for the floating pager (px): the rows the table scrolls to
    /// (a new row, the cursor) end up above it, not under it.
    pub fn set_bottom_space(&mut self, px: f32) {
        self.bottom_space = px;
    }

    /// New rows are at the end of the display order again (after adding, deleting, Ctrl+Z). The editor rides
    /// along with its row (if it was removed — the editor closes); the selection stays within the table.
    fn sync_added(&mut self) {
        let editing = self.editor.as_ref().map(|e| self.data_row(e.row));
        let n = self.rows_len;
        self.order.retain(|&d| d < n);
        self.order.extend(self.added_rows());
        match editing.map(|d| self.order.iter().position(|&x| x == d)) {
            Some(Some(row)) => {
                if let Some(ed) = self.editor.as_mut() {
                    ed.row = row;
                }
            }
            Some(None) => self.editor = None,
            None => {}
        }
        let len = self.order.len();
        if let Some(mut s) = self.sel.take() {
            s.rows.retain(|&r| r < len);
            self.sel = match s.rows.last().copied() {
                None => (len > 0).then(|| Selection { whole: s.whole, ..Selection::single(s.cursor.min(len - 1), s.col) }),
                Some(last) => {
                    s.cursor = s.cursor.min(last);
                    s.anchor = s.anchor.min(last);
                    Some(s)
                }
            };
        }
    }

    pub fn is_filtered(&self) -> bool {
        self.filters.iter().any(|f| !f.is_empty()) || self.row_filter.is_some()
    }

    pub fn clear_filters(&mut self, rs: &ResultSet) {
        self.filters.iter_mut().for_each(HashSet::clear);
        self.filter_popup = None;
        self.find.only_rows = false;
        self.row_filter = None;
        self.rebuild_order(rs);
    }

    /// There is something not yet written to the database: edits or an open editor with changed text
    /// (a reload, another page, or closing the tab would lose it too).
    pub fn is_dirty(&self) -> bool {
        !self.edits.is_empty() || !self.deleted.is_empty() || self.add_count() > 0 || self.editor.as_ref().is_some_and(CellEditor::changed)
    }

    /// How many result-row cells will be changed (edits of delete-marked rows are not written;
    /// [`Self::add_count`] counts new-row values).
    pub fn edit_count(&self) -> usize {
        self.edits.keys().filter(|k| !self.is_new(k.0) && !self.deleted.contains(&k.0)).count()
    }

    pub fn changed_rows(&self) -> usize {
        self.edits.keys().map(|k| k.0).filter(|&r| !self.is_new(r) && !self.deleted.contains(&r)).collect::<BTreeSet<_>>().len()
    }

    /// How many rows are marked for deletion.
    pub fn delete_count(&self) -> usize {
        self.deleted.len()
    }

    pub fn edits(&self) -> &BTreeMap<(usize, usize), Cell> {
        &self.edits
    }

    /// Data rows marked for deletion.
    pub fn deleted(&self) -> &BTreeSet<usize> {
        &self.deleted
    }

    /// Data rows to re-read after writing: changed and not deleted ones
    /// (INSERT itself returns new rows — see `ExecOutcome::returned`).
    pub fn rows_to_reread(&self) -> Vec<usize> {
        self.edits.keys().map(|k| k.0).filter(|&r| !self.is_new(r) && !self.deleted.contains(&r)).collect::<BTreeSet<_>>().into_iter().collect()
    }

    pub fn is_committing(&self) -> bool {
        self.committing
    }

    pub fn set_committing(&mut self, on: bool) {
        self.committing = on;
    }

    /// Undo all unsaved edits, delete marks, and new rows.
    pub fn revert_all(&mut self) {
        self.edits.clear();
        self.deleted.clear();
        self.undo.clear();
        self.editor = None;
        self.added.clear();
        self.sync_added();
    }

    /// Changes are written to the DB: edits move into the result data, new rows are appended
    /// to its end (with the entered values; `refresh` fills in what the server assigned), `refresh`
    /// substitutes the re-read rows — it gets the appended rows' numbers, still pre-deletion indexes, —
    /// then the deleted rows are removed from the result. Sorting, filters, and column widths stay,
    /// appended rows stay in the same places at the end. Returns how many rows were removed and added.
    pub fn commit_done(&mut self, rs: &mut ResultSet, refresh: impl FnOnce(&mut ResultSet, &[usize])) -> (usize, usize) {
        let deleted = std::mem::take(&mut self.deleted);
        let base = self.rows_len;
        let fresh = self.added_rows();
        // new row → the row appended to the result
        let mut moved: HashMap<usize, usize> = HashMap::new();
        if base == rs.rows.len() {
            for &v in &fresh {
                let row = (0..rs.columns.len()).map(|c| self.edits.get(&(v, c)).cloned().flatten()).collect();
                moved.insert(v, rs.rows.len());
                rs.rows.push(row);
            }
        }
        for ((r, c), v) in std::mem::take(&mut self.edits) {
            if r >= base || deleted.contains(&r) {
                continue;
            }
            if let Some(cell) = rs.rows.get_mut(r).and_then(|row| row.get_mut(c)) {
                *cell = v;
            }
        }
        let added: Vec<usize> = fresh.iter().filter_map(|v| moved.get(v).copied()).collect();
        self.order = self.order.iter().filter_map(|&d| if d < base { Some(d) } else { moved.get(&d).copied() }).collect();
        self.added.clear();
        self.rows_len = rs.rows.len();
        rs.total_rows = rs.total_rows.map(|t| t + added.len() as u64);
        refresh(rs, &added);
        let removed = self.remove_rows(rs, &deleted);
        self.undo.clear();
        self.editor = None;
        self.committing = false;
        (removed, added.len())
    }

    /// Remove data rows from the result, keeping the display order of the rest.
    fn remove_rows(&mut self, rs: &mut ResultSet, rows: &BTreeSet<usize>) -> usize {
        let before = rs.rows.len();
        let mut i = 0;
        rs.rows.retain(|_| {
            let keep = !rows.contains(&i);
            i += 1;
            keep
        });
        let removed = before - rs.rows.len();
        if removed > 0 {
            let gone: Vec<usize> = rows.iter().copied().filter(|&r| r < before).collect();
            self.order = self.order.iter().copied().filter(|r| !rows.contains(r)).map(|r| r - gone.partition_point(|&g| g < r)).collect();
            self.rows_len = rs.rows.len();
            self.sel = None;
            self.filter_popup = None;
            rs.total_rows = rs.total_rows.map(|t| t.saturating_sub(removed as u64));
        }
        removed
    }

    /// Append the value from the open editor (before applying or previewing).
    pub fn flush_editor(&mut self, rs: &ResultSet, target: &EditTarget) -> Result<(), String> {
        match &self.editor {
            Some(ed) if target.col(ed.col).is_some_and(|c| !c.kind.is_choice()) => self.finish_text(rs, target, true),
            Some(_) => {
                self.editor = None;
                Ok(())
            }
            None => Ok(()),
        }
    }

    /// Cell value with edits applied. For a new row, an unspecified value is NULL (on screen it shows instead
    /// what the server will assign — see [`new_cell_text`]).
    fn value<'a>(&'a self, rs: &'a ResultSet, di: usize, ci: usize) -> &'a Cell {
        static NULL: Cell = None;
        self.edits.get(&(di, ci)).or_else(|| rs.rows.get(di).and_then(|r| r.get(ci))).unwrap_or(&NULL)
    }

    /// Value as the grid shows it: for a delete-marked row — from the DB (DELETE looks it up by it).
    fn shown_value<'a>(&'a self, rs: &'a ResultSet, di: usize, ci: usize) -> &'a Cell {
        match rs.rows.get(di).and_then(|r| r.get(ci)) {
            Some(v) if self.deleted.contains(&di) => v,
            _ => self.value(rs, di, ci),
        }
    }

    /// Row as the grid shows it — TSV for "Copy row (TSV)".
    fn row_text(&self, rs: &ResultSet, di: usize) -> String {
        self.visible_cols(rs.columns.len()).into_iter().map(|c| tsv_escape(self.shown_value(rs, di, c))).collect::<Vec<_>>().join("\t")
    }

    /// Write a value into the `targets` cells of column `col` (as one Ctrl+Z operation).
    /// Delete-marked rows, and any cells while writing is in progress, do not change.
    fn apply_value(&mut self, rs: &ResultSet, col: usize, targets: &[usize], v: Cell) {
        if self.committing {
            return;
        }
        let mut batch = Vec::new();
        for &di in targets {
            if self.deleted.contains(&di) {
                continue;
            }
            let key = (di, col);
            let prev = self.edits.get(&key).cloned();
            let next = if self.is_new(di) {
                // a new row has no original value: an explicitly given one (even NULL) goes into INSERT
                if !self.added.get(di - self.rows_len).copied().unwrap_or(false) || col >= rs.columns.len() {
                    continue;
                }
                Some(v.clone())
            } else {
                let Some(orig) = rs.rows.get(di).and_then(|r| r.get(col)) else { continue };
                (*orig != v).then(|| v.clone())
            };
            if prev != next {
                match &next {
                    Some(x) => self.edits.insert(key, x.clone()),
                    None => self.edits.remove(&key),
                };
                batch.push((key, prev));
            }
        }
        if !batch.is_empty() {
            self.undo.push(UndoBatch { cells: batch, ..Default::default() });
        }
    }

    fn undo_last(&mut self) -> bool {
        let Some(batch) = self.undo.pop() else { return false };
        for (key, prev) in batch.cells.into_iter().rev() {
            match prev {
                Some(v) => self.edits.insert(key, v),
                None => self.edits.remove(&key),
            };
        }
        for (r, was) in batch.rows.into_iter().rev() {
            if was {
                self.deleted.insert(r);
            } else {
                self.deleted.remove(&r);
            }
        }
        if !batch.added.is_empty() {
            for (k, was) in batch.added.into_iter().rev() {
                if let Some(a) = self.added.get_mut(k) {
                    *a = was;
                }
            }
            self.sync_added();
        }
        true
    }

    /// Mark data rows for deletion, or clear the mark if all of them are already marked
    /// (as one Ctrl+Z operation). New rows are not marked but removed: they are not in the DB yet.
    fn toggle_delete(&mut self, rows: &[usize]) {
        let (fresh, rows): (Vec<usize>, Vec<usize>) = rows.iter().partition(|&&r| self.is_new(r));
        let restore = !rows.is_empty() && rows.iter().all(|r| self.deleted.contains(r));
        let mut batch = UndoBatch::default();
        for &r in &rows {
            let was = self.deleted.contains(&r);
            if restore {
                self.deleted.remove(&r);
                batch.rows.push((r, true));
            } else if !was {
                self.deleted.insert(r);
                batch.rows.push((r, false));
            }
        }
        for &r in &fresh {
            let k = r - self.rows_len;
            if self.added.get(k) == Some(&true) {
                self.added[k] = false;
                batch.added.push((k, true));
                // values go into history: Ctrl+Z will bring the row back with them
                let keys: Vec<(usize, usize)> = self.edits.range((r, 0)..(r + 1, 0)).map(|(k, _)| *k).collect();
                for key in keys {
                    let v = self.edits.remove(&key);
                    batch.cells.push((key, v));
                }
            }
        }
        if !batch.added.is_empty() {
            self.sync_added();
        }
        if !batch.rows.is_empty() || !batch.added.is_empty() {
            self.undo.push(batch);
        }
    }

    /// New row at the end of the table: `values` are the given values (for a clone — the source row's values),
    /// the rest will be assigned by the server. The new row's data row.
    fn push_row(&mut self, values: Vec<(usize, Cell)>, batch: &mut UndoBatch) -> usize {
        let k = self.added.len();
        let di = self.rows_len + k;
        self.added.push(true);
        self.refit = true;
        batch.added.push((k, false));
        for (c, v) in values {
            batch.cells.push(((di, c), None));
            self.edits.insert((di, c), v);
        }
        di
    }

    /// Select the new rows (they are at the end) and show the first: whole rows, if whole rows were cloned.
    fn select_new(&mut self, count: usize, col: usize, whole: bool) {
        let len = self.order.len();
        if count == 0 || len < count {
            return;
        }
        let first = len - count;
        self.sel = Some(Selection { col, rows: (first..len).collect(), anchor: first, cursor: first, whole });
        self.scroll_to = Some(first);
        self.hscroll_col = Some((col, false));
        self.active = true;
    }

    /// Add an empty row (Alt+Insert, "+" in the toolbar) and select in it the first column entered manually:
    /// typing starts from there.
    fn add_row(&mut self, target: &EditTarget) {
        let mut batch = UndoBatch::default();
        self.push_row(Vec::new(), &mut batch);
        self.undo.push(batch);
        self.sync_added();
        let col =
            (0..target.cols.len()).find(|&i| target.col(i).is_some_and(|c| c.kind != ValueKind::Binary && c.generated == Generated::No)).unwrap_or(0);
        self.select_new(1, col, false);
    }

    /// Clone the selected rows (Ctrl+D): copies at the end of the table, in display order, with values
    /// as seen in the grid. Counters and computed columns are not copied — the server assigns them
    /// (`<generated>`), binary ones either (the grid only shows their preview). `false` — nothing to clone.
    fn clone_rows(&mut self, rs: &ResultSet, target: &EditTarget) -> bool {
        let Some((col, whole, rows)) = self.sel.as_ref().map(|s| (s.col, s.whole, s.rows.iter().map(|&r| self.data_row(r)).collect::<Vec<_>>()))
        else {
            return false;
        };
        if rows.is_empty() {
            return false;
        }
        let mut batch = UndoBatch::default();
        for &di in &rows {
            let values: Vec<(usize, Cell)> = (0..rs.columns.len())
                .filter(|&c| target.col(c).is_some_and(|ec| ec.kind != ValueKind::Binary && ec.generated == Generated::No))
                // an unspecified value of a new row stays unspecified
                .filter(|&c| !self.is_new(di) || self.edits.contains_key(&(di, c)))
                .map(|c| (c, self.shown_value(rs, di, c).clone()))
                .collect();
            self.push_row(values, &mut batch);
        }
        self.undo.push(batch);
        self.sync_added();
        self.select_new(rows.len(), col, whole);
        true
    }

    fn selected_data_rows(&self) -> Vec<usize> {
        self.sel.as_ref().map(|s| s.rows.iter().map(|&r| self.data_row(r)).collect()).unwrap_or_default()
    }

    fn revert_selection(&mut self) {
        let Some(col) = self.sel.as_ref().map(|s| s.col) else { return };
        let mut batch = Vec::new();
        for di in self.selected_data_rows() {
            if let Some(v) = self.edits.remove(&(di, col)) {
                batch.push(((di, col), Some(v)));
            }
        }
        if !batch.is_empty() {
            self.undo.push(UndoBatch { cells: batch, ..Default::default() });
        }
    }

    /// Selection text for Ctrl+C. One cell — the value as is; several — as TSV that Excel
    /// splits into cells (values with a newline or a tab — quoted), columns as on screen.
    fn selection_text(&self, rs: &ResultSet) -> String {
        let Some(s) = &self.sel else { return String::new() };
        let cell = |r: usize, c: usize| self.value(rs, self.data_row(r), c);
        let cols = if s.whole { self.visible_cols(rs.columns.len()) } else { vec![s.col] };
        if let (false, [r]) = (s.whole, s.rows.iter().copied().collect::<Vec<_>>().as_slice()) {
            return cell(*r, s.col).clone().unwrap_or_default();
        }
        let field = |r: usize, c: usize| crate::gridops::tsv_field(cell(r, c).as_deref().unwrap_or(""));
        s.rows.iter().map(|&r| cols.iter().map(|&c| field(r, c)).collect::<Vec<_>>().join("\t")).collect::<Vec<_>>().join("\n")
    }

    /// Select a cell if it is not in the selection yet (right-click, menu commands).
    fn ensure_selected(&mut self, ri: usize, ci: usize) {
        if !self.sel.as_ref().is_some_and(|s| s.has_cell(ri, ci)) {
            self.sel = Some(Selection::single(ri, ci));
        }
    }

    /// Select a whole row if it is not among the selected rows yet (right-click on the number).
    fn ensure_row_selected(&mut self, ri: usize) {
        if !self.sel.as_ref().is_some_and(|s| s.whole && s.rows.contains(&ri)) {
            let col = self.sel.as_ref().map_or(0, |s| s.col);
            self.sel = Some(Selection::row(ri, col));
        }
    }

    /// Open the editor for the selection; `typed` is what the input started with.
    fn begin_edit(&mut self, rs: &ResultSet, target: &EditTarget, typed: Option<String>) -> Result<(), String> {
        let Some((col_i, row)) = self.sel.as_ref().map(|s| (s.col, s.cursor)) else { return Ok(()) };
        if self.committing {
            return Err(t!("grid-saving-wait"));
        }
        if self.deleted.contains(&self.data_row(row)) {
            return Err(t!("grid-row-marked-deleted"));
        }
        let Some(col) = target.col(col_i) else {
            return Err(t!("grid-not-table-column", column = rs.columns[col_i].as_str(), table = target.table.to_string()));
        };
        if col.kind == ValueKind::Binary {
            return Err(t!("edit-binary-readonly"));
        }
        if col.generated == Generated::Computed {
            return Err(t!("edit-computed-readonly", column = col.name.as_str()));
        }
        let targets = self.selected_data_rows();
        let orig = self.value(rs, self.data_row(row), col_i).clone();
        let list = choices(target, col);
        let mut choice = choice_index(col, &orig, &list);
        if col.kind.is_choice()
            && let Some(t) = &typed
        {
            // the list does not write right away: input only picks an item (t/f/1/0 — for booleans,
            // the start of the value — for enums); Enter or a click writes it
            let t = t.trim().to_lowercase();
            let by_bool = if col.kind == ValueKind::Bool { edit::bool_value(&t).map(|b| usize::from(!b)) } else { None };
            if let Some(i) = by_bool.or_else(|| list.iter().position(|(l, _)| l.to_lowercase().starts_with(&t))) {
                choice = i;
            }
        }
        let caret_end = typed.is_some();
        let text = if col.kind.is_choice() { String::new() } else { typed.unwrap_or_else(|| orig.clone().unwrap_or_default()) };
        let list = col.kind.is_choice();
        self.editor = Some(CellEditor {
            col: col_i,
            row,
            targets,
            orig,
            text,
            choice,
            started: false,
            caret_end,
            explicit: caret_end,
            pick_focus: false,
            list,
        });
        self.scroll_to = Some(row);
        Ok(())
    }

    /// Write the text from the editor. On error the editor stays open if `keep_on_error`.
    fn finish_text(&mut self, rs: &ResultSet, target: &EditTarget, keep_on_error: bool) -> Result<(), String> {
        let Some(ed) = self.editor.take() else { return Ok(()) };
        let Some(col) = target.col(ed.col) else { return Ok(()) };
        // opened and closed without changing anything — NULL stays NULL, and for a multi-cell selection
        // values are not collapsed to the cursor row's value
        if !ed.changed() {
            return Ok(());
        }
        match edit::parse_input(target.dialect, &col.kind, col.nullable, &ed.text) {
            Ok(v) => {
                self.apply_value(rs, ed.col, &ed.targets, v);
                Ok(())
            }
            Err(e) => {
                if keep_on_error {
                    self.editor = Some(ed);
                }
                Err(e)
            }
        }
    }

    fn finish_choice(&mut self, rs: &ResultSet, target: &EditTarget, idx: usize) {
        let Some(ed) = self.editor.take() else { return };
        let Some(col) = target.col(ed.col) else { return };
        if let Some((_, v)) = choices(target, col).into_iter().nth(idx) {
            self.apply_value(rs, ed.col, &ed.targets, v);
        }
    }

    fn open_filter(&mut self, rs: &ResultSet, col: usize, pos: Pos2) {
        let mut counts: HashMap<&Cell, usize> = HashMap::new();
        for r in 0..rs.rows.len() {
            if self.passes(rs, r, Some(col)) {
                *counts.entry(&rs.rows[r][col]).or_default() += 1;
            }
        }
        let numeric = self.numeric.get(col).copied().unwrap_or(false);
        let values: Vec<(Cell, usize)> = counts.into_iter().map(|(v, n)| (v.clone(), n)).collect();
        let mut fp = FilterPopup { col, values, numeric, by_count: None, search: String::new(), pos, fresh: true };
        fp.sort();
        self.filter_popup = Some(fp);
    }

    /// Column widths from the table font: the header and the widest value among the first rows.
    /// A value's width is the sum of its characters' widths: each character is laid out once, rather than each
    /// value as a whole, and a monospace font has no kerning that this sum would miss.
    fn measure_widths(&mut self, ctx: &egui::Context, rs: &ResultSet) {
        let font = theme::mono(theme::text_size::BODY);
        let sample = &rs.rows[..rs.rows.len().min(SAMPLE_ROWS)];
        let mut glyphs: HashMap<char, f32> = HashMap::new();
        self.widths = ctx.fonts_mut(|f| {
            let mut text_w = |s: &str| -> f32 {
                s.chars()
                    .take(WIDTH_CHARS)
                    .map(|c| {
                        // newlines in a cell are shown with the ¶ sign (`one_line`)
                        let c = if c == '\n' || c == '\r' { '¶' } else { c };
                        *glyphs.entry(c).or_insert_with(|| f.layout_no_wrap(c.to_string(), font.clone(), Color32::WHITE).size().x)
                    })
                    .sum()
            };
            (0..rs.columns.len())
                .map(|c| {
                    let head = text_w(&rs.columns[c]) + HEAD_PAD;
                    let body = sample.iter().filter_map(|r| r.get(c).and_then(|v| v.as_deref())).map(&mut text_w).fold(0.0f32, f32::max);
                    head.max(body + CELL_PAD).clamp(70.0, 420.0)
                })
                .collect()
        });
        self.widths_scale = theme::code_scale();
        self.widths_rough = false;
    }
}

#[cfg(test)]
impl GridState {
    /// Edit a cell bypassing the UI — for app-logic tests.
    pub fn test_edit(&mut self, rs: &ResultSet, row: usize, col: usize, v: Cell) {
        self.apply_value(rs, col, &[row], v);
    }

    /// Mark data rows for deletion bypassing the UI — for app-logic tests.
    pub fn test_delete(&mut self, rows: &[usize]) {
        self.toggle_delete(rows);
    }

    /// New row bypassing the UI — for app-logic tests. Returns its data row.
    pub fn test_add(&mut self, target: &EditTarget) -> usize {
        self.add_row(target);
        self.rows_len + self.added.len() - 1
    }

    /// Local filter and sorting bypassing the UI — for app-logic tests.
    pub fn test_view(&mut self, rs: &ResultSet, filter: Option<(usize, Vec<Cell>)>, sort: Option<(usize, bool)>) {
        if let Some((col, values)) = filter {
            self.filters[col] = values.into_iter().collect();
        }
        self.sort = sort.into_iter().collect();
        self.rebuild_order(rs);
    }
}

/// Options for boolean columns and enums: (label, value).
fn choices(target: &EditTarget, col: &EditCol) -> Vec<(String, Cell)> {
    let d = target.dialect;
    let mut v: Vec<(String, Cell)> = match &col.kind {
        ValueKind::Bool => vec![("true".into(), Some(edit::bool_repr(d, true).into())), ("false".into(), Some(edit::bool_repr(d, false).into()))],
        ValueKind::Enum(vals) => vals.iter().map(|s| (s.clone(), Some(s.clone()))).collect(),
        _ => Vec::new(),
    };
    if col.nullable {
        v.push(("NULL".into(), None));
    }
    v
}

fn choice_index(col: &EditCol, cur: &Cell, list: &[(String, Cell)]) -> usize {
    list.iter()
        .position(|(_, v)| match (&col.kind, v, cur) {
            (ValueKind::Bool, Some(a), Some(b)) => edit::bool_value(a) == edit::bool_value(b),
            _ => v == cur,
        })
        .unwrap_or(0)
}

fn cmp_cells(a: &Cell, b: &Cell, numeric: bool) -> Ordering {
    match (a, b) {
        (None, None) => Ordering::Equal,
        (None, _) => Ordering::Less,
        (_, None) => Ordering::Greater,
        (Some(x), Some(y)) if numeric => {
            x.parse::<f64>().unwrap_or(f64::NAN).partial_cmp(&y.parse::<f64>().unwrap_or(f64::NAN)).unwrap_or(Ordering::Equal)
        }
        (Some(x), Some(y)) => x.cmp(y),
    }
}

/// Cell value with highlighted search matches.
fn marked(s: &str, marks: &[Range<usize>], font: &egui::FontId, color: Color32, bg: Color32) -> LayoutJob {
    let mut job = LayoutJob::default();
    let fmt = |background| TextFormat { font_id: font.clone(), color, background, ..Default::default() };
    let mut at = 0;
    for m in marks {
        job.append(&s[at..m.start], 0.0, fmt(Color32::TRANSPARENT));
        job.append(&s[m.clone()], 0.0, fmt(bg));
        at = m.end;
    }
    job.append(&s[at..], 0.0, fmt(Color32::TRANSPARENT));
    job
}

fn one_line(s: &str) -> String {
    let mut out: String = s.chars().take(MAX_CELL_CHARS).map(|c| if c == '\n' || c == '\r' { '¶' } else { c }).collect();
    if s.chars().count() > MAX_CELL_CHARS {
        out.push('…');
    }
    out
}

/// Menu item "Clone row / Clone N rows".
fn clone_rows_label(n: usize) -> String {
    if n == 1 { t!("grid-menu-clone-row") } else { t!("grid-menu-clone-rows", n = n) }
}

/// Menu item "Delete row / Delete N rows", or "Keep row" if all of them are already marked for deletion.
fn delete_rows_label(p: &Palette, restore: bool, n: usize) -> RichText {
    let label = match (restore, n) {
        (true, 1) => t!("grid-menu-restore-row"),
        (true, n) => t!("grid-menu-restore-rows", n = n),
        (false, 1) => t!("grid-menu-delete-row"),
        (false, n) => t!("grid-menu-delete-rows", n = n),
    };
    if restore { RichText::new(label) } else { RichText::new(label).color(p.red) }
}

fn tsv_escape(v: &Cell) -> String {
    v.as_deref().unwrap_or("").replace(['\t', '\n', '\r'], " ")
}

pub fn row_tsv(rs: &ResultSet, row: usize) -> String {
    rs.rows[row].iter().map(tsv_escape).collect::<Vec<_>>().join("\t")
}

pub fn all_tsv(rs: &ResultSet) -> String {
    let mut out = rs.columns.join("\t");
    for r in 0..rs.rows.len() {
        out.push('\n');
        out.push_str(&row_tsv(rs, r));
    }
    out
}

/// Label of a value in the filter and the menu.
fn value_text(v: &Cell, p: &Palette, font: egui::FontId) -> RichText {
    match v.as_deref() {
        None => RichText::new("<null>").font(font).color(p.gutter),
        Some("") => RichText::new(t!("grid-empty-value")).font(font).color(p.gutter),
        Some(s) => RichText::new(sql_short(s, 60)).font(font).color(p.ident),
    }
}

fn sql_short(s: &str, max: usize) -> String {
    crate::sql::ellipsize(&one_line(s), max)
}

/// Keys while a cell editor is open.
fn editor_keys(ui: &mut Ui, rs: &ResultSet, st: &mut GridState, t: &EditTarget, editor_id: Id, out: &mut GridOutput) {
    let Some((col_i, row)) = st.editor.as_ref().map(|e| (e.col, e.row)) else { return };
    let Some(col) = t.col(col_i) else {
        st.editor = None;
        return;
    };
    let choice = col.kind.is_choice();
    // a day or month list is open in the date window: the keys belong to it (Esc closes only the list)
    if !choice && egui::Popup::is_any_open(ui.ctx()) {
        return;
    }
    // egui itself clears focus on Esc even before this frame — check the press and the previous frame's focus.
    // Esc in another field does not discard what was typed into the cell; in a date-window field it does, as in the cell itself
    let focused = ui.memory(|m| m.has_focus(editor_id));
    let in_picker = st.editor.as_ref().is_some_and(|e| e.pick_focus);
    if ui.input(|i| i.key_pressed(Key::Escape)) && (choice || focused || in_picker || ui.memory(|m| m.had_focus_last_frame(editor_id))) {
        st.editor = None;
        return;
    }
    if !choice && !focused {
        return;
    }
    let (commit, enter, up, down) = ui.input_mut(|i| {
        (
            i.consume_key(Modifiers::COMMAND, Key::Enter),
            i.consume_key(Modifiers::NONE, Key::Enter),
            i.consume_key(Modifiers::NONE, Key::ArrowUp),
            i.consume_key(Modifiers::NONE, Key::ArrowDown),
        )
    });
    if choice {
        let n = choices(t, col).len();
        let Some(ed) = st.editor.as_mut() else { return };
        if up {
            ed.choice = ed.choice.saturating_sub(1);
        }
        if down {
            ed.choice = (ed.choice + 1).min(n.saturating_sub(1));
        }
        if enter || commit {
            let i = ed.choice;
            st.finish_choice(rs, t, i);
            out.commit = commit;
        }
        return;
    }
    if !(commit || enter || up || down) {
        return;
    }
    match st.finish_text(rs, t, true) {
        Ok(()) => {
            ui.memory_mut(|m| m.surrender_focus(editor_id));
            out.commit = commit;
            if up || down {
                let last = st.order.len().saturating_sub(1);
                let to = if up { row.saturating_sub(1) } else { (row + 1).min(last) };
                st.sel = Some(Selection::single(to, col_i));
                st.scroll_to = Some(to);
            }
        }
        Err(e) => out.notify = Some((e, true)),
    }
}

/// The editor value is invalid, but an attempt was made to leave it (click elsewhere, sorting, editing another
/// cell): the typed text is not discarded — the editor stays in place and regains focus,
/// until the value is fixed or Esc is pressed.
fn keep_invalid_editor(st: &mut GridState, error: String, out: &mut GridOutput) {
    if let Some(ed) = st.editor.as_mut() {
        ed.started = false;
        ed.caret_end = true;
        st.scroll_to = Some(ed.row);
    }
    st.dragging = false;
    out.notify = Some((t!("grid-value-not-saved", error = error), true));
}

/// Before an action that will close the editor or move its row: write what was typed.
/// `false` — the value is invalid, the editor stays, the action cannot be performed.
fn settle_editor(st: &mut GridState, rs: &ResultSet, target: Option<&EditTarget>, out: &mut GridOutput) -> bool {
    let Some(t) = target else { return true };
    match st.flush_editor(rs, t) {
        Ok(()) => true,
        Err(e) => {
            keep_invalid_editor(st, e, out);
            false
        }
    }
}

/// Add, clone, or delete rows — by a toolbar button, from a menu, Alt+Insert, Ctrl+D.
/// `true` — an open editor with an invalid value prevented it.
fn row_command(ui: &Ui, st: &mut GridState, rs: &ResultSet, editing: Editing, cmd: RowCmd, out: &mut GridOutput) -> bool {
    let t = match editing {
        Editing::Yes(t) => t,
        Editing::ReadOnly(reason) => {
            out.notify = Some((t!("grid-readonly", reason = reason.to_string()), false));
            return false;
        }
        Editing::No => return false,
    };
    if st.committing {
        out.notify = Some((t!("grid-saving-wait"), false));
        return false;
    }
    if !settle_editor(st, rs, Some(t), out) {
        return true;
    }
    st.active = true;
    match cmd {
        RowCmd::Add => st.add_row(t),
        RowCmd::Clone => {
            if !st.clone_rows(rs, t) {
                out.notify = Some((t!("grid-select-rows-to-clone"), false));
            }
        }
        RowCmd::Delete => {
            let rows = st.selected_data_rows();
            if rows.is_empty() {
                out.notify = Some((t!("grid-select-rows-to-delete"), false));
            } else {
                st.toggle_delete(&rows);
            }
        }
    }
    ui.ctx().request_repaint();
    false
}

/// What to show in an unspecified new-row cell — what the server will assign; a column not from the table — empty.
fn new_cell_text(col: Option<&EditCol>) -> String {
    match col.map(EditCol::unset) {
        Some(Unset::Generated) => t!("grid-new-generated"),
        Some(Unset::Default) => t!("grid-new-default"),
        Some(Unset::Null) => "<null>".into(),
        None => String::new(),
    }
}

/// Table keys: movement, selection, starting an edit, undo.
fn grid_keys(ui: &mut Ui, rs: &ResultSet, st: &mut GridState, editing: Editing, page_rows: usize, out: &mut GridOutput) {
    let Some((col, cursor)) = st.sel.as_ref().map(|s| (s.col, s.cursor)) else { return };
    let (nrows, ncols) = (st.order.len(), rs.columns.len());
    if nrows == 0 || ncols == 0 {
        return;
    }
    let (m, up, down, left, right, pgup, pgdn, home, end, f2, space) = ui.input(|i| {
        (
            i.modifiers,
            i.key_pressed(Key::ArrowUp),
            i.key_pressed(Key::ArrowDown),
            i.key_pressed(Key::ArrowLeft),
            i.key_pressed(Key::ArrowRight),
            i.key_pressed(Key::PageUp),
            i.key_pressed(Key::PageDown),
            i.key_pressed(Key::Home),
            i.key_pressed(Key::End),
            i.key_pressed(Key::F2),
            i.key_pressed(Key::Space),
        )
    });
    // in record view records go left to right, fields top to bottom
    let (up, down, left, right) = if st.transposed { (left, right, up, down) } else { (up, down, left, right) };
    // Shift+Enter — the value in a separate window: long text and JSON are easier to view and edit there
    if ui.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::Enter)) {
        out.open_value = Some(st.value_request(rs, editing.target(), cursor, col));
        return;
    }
    let (undo, all) = ui.input(|i| (i.modifiers.command && i.key_pressed(Key::Z), i.modifiers.command && i.key_pressed(Key::A)));
    let last = nrows - 1;
    if up || down || pgup || pgdn || (m.command && (home || end)) {
        let to = if up {
            cursor.saturating_sub(1)
        } else if down {
            (cursor + 1).min(last)
        } else if pgup {
            cursor.saturating_sub(page_rows)
        } else if pgdn {
            (cursor + page_rows).min(last)
        } else if home {
            0
        } else {
            last
        };
        match st.sel.as_mut() {
            Some(s) if m.shift => s.extend_to(to),
            _ => st.sel = Some(Selection::single(to, col)),
        }
        st.scroll_to = Some(to);
        return;
    }
    if left || right || home || end {
        let c = if left {
            st.col_step(col, -1, ncols)
        } else if right {
            st.col_step(col, 1, ncols)
        } else if home {
            st.col_step(col, isize::MIN / 2, ncols)
        } else {
            st.col_step(col, isize::MAX / 2, ncols)
        };
        st.sel = Some(Selection::single(cursor, c));
        // the cell may have gone off-screen — show it, as when moving by rows
        st.scroll_to = Some(cursor);
        st.hscroll_col = Some((c, false));
        return;
    }
    if all {
        // the whole column, and if whole rows are selected — all rows
        let whole = st.sel.as_ref().is_some_and(|s| s.whole);
        st.sel = Some(Selection { col, rows: (0..nrows).collect(), anchor: 0, cursor, whole });
        return;
    }
    let typed: Option<String> = ui.input(|i| {
        let s: String = i.events.iter().filter_map(|e| if let Event::Text(t) = e { Some(t.as_str()) } else { None }).collect();
        (!s.trim().is_empty() && !i.modifiers.command).then_some(s)
    });
    let enter = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
    let delete = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Delete));
    // a write is already in progress: changing now would diverge from what is being written
    if st.committing && (undo || delete || space || enter || f2 || typed.is_some()) {
        out.notify = Some((t!("grid-saving-wait"), false));
        return;
    }
    if undo {
        if !st.undo_last() {
            out.notify = Some((t!("grid-nothing-to-undo"), false));
        }
        return;
    }
    let whole = st.sel.as_ref().is_some_and(|s| s.whole);
    match editing {
        Editing::Yes(_) if delete => {
            let rows = st.selected_data_rows();
            st.toggle_delete(&rows);
        }
        // whole rows are not edited: one column's value into all their cells is not what is expected
        Editing::Yes(_) if whole => {}
        Editing::Yes(t) => {
            let kind = t.col(col).filter(|c| c.writable()).map(|c| &c.kind);
            if space && kind == Some(&ValueKind::Bool) {
                let cur = st.value(rs, st.data_row(cursor), col).clone();
                let next = !cur.as_deref().and_then(edit::bool_value).unwrap_or(false);
                let rows = st.selected_data_rows();
                st.apply_value(rs, col, &rows, Some(edit::bool_repr(t.dialect, next).into()));
            } else if st.transposed {
                // in record view there is no input field in the cell — the value is edited in the window
                if enter || f2 {
                    out.open_value = Some(st.value_request(rs, Some(t), cursor, col));
                }
            } else if enter || f2 || typed.is_some() {
                if typed.is_some() {
                    // the character is already in the editor — do not let it into the field again
                    ui.input_mut(|i| i.events.retain(|e| !matches!(e, Event::Text(_))));
                }
                if let Err(e) = st.begin_edit(rs, t, typed) {
                    out.notify = Some((e, true));
                }
            }
        }
        Editing::ReadOnly(reason) if enter || f2 || delete || typed.is_some() => {
            out.notify = Some((t!("grid-readonly", reason = reason.to_string()), false))
        }
        _ => {}
    }
}

/// Popup window at a cell: below it, or above it if it does not fit below, so as not to cover the cell itself.
/// The height is taken from the previous frame (`guess` — while the window has not been shown yet).
fn popup_near(ctx: &egui::Context, area: egui::Area, id: Id, cell: Rect, guess: f32) -> egui::Area {
    let h = ctx.memory(|m| m.area_rect(id)).map_or(guess, |r| r.height());
    let screen = ctx.content_rect();
    let below = screen.bottom() - cell.bottom();
    let above = cell.top() - screen.top();
    let area = area.order(Order::Foreground).constrain(true);
    if below < h + 4.0 && above > below {
        area.pivot(Align2::LEFT_BOTTOM).fixed_pos(cell.left_top() - vec2(0.0, 2.0))
    } else {
        area.pivot(Align2::LEFT_TOP).fixed_pos(cell.left_bottom() + vec2(0.0, 2.0))
    }
}

/// Year, month, day
type Ymd = (i32, u32, u32);
/// Hours, minutes, seconds
type Hms = (u32, u32, u32);

/// What was done in the date window during the frame.
struct DatePick {
    /// The window and the lists open in it: clicking them does not close the editor
    rects: Vec<Rect>,
    /// New date and time (the time — for a datetime)
    set: Option<(Ymd, Option<Hms>)>,
    /// Enter in a window field — write the value; Ctrl+Enter — and send the changes to the DB
    enter: bool,
    commit: bool,
    /// Keyboard in the window: in its field, on a list button, or in an open list
    focus: bool,
}

fn local_today() -> Ymd {
    use chrono::Datelike;
    let d = chrono::Local::now().date_naive();
    (d.year(), d.month(), d.day())
}

/// Date window under the cell: day and month as drop-down lists, the year, and for a datetime also hours,
/// minutes and seconds — as numeric fields with arrows. Values are taken from the cell text, so
/// typing into the cell and picking in the window agree; an empty or incomplete value — from today.
fn date_picker(ui: &Ui, text: &str, cell: Rect, with_time: bool, id: Id) -> DatePick {
    let ctx = ui.ctx();
    let (y, m, d) = edit::date_prefix(text).unwrap_or_else(local_today);
    let d = d.min(edit::days_in_month(y, m));
    let (h, mi, s, _) = if with_time { edit::time_of(text) } else { (0, 0, 0, String::new()) };
    let (mut ny, mut nm, mut nd) = (y, m, d);
    let (mut nh, mut nmi, mut ns) = (h as i32, mi as i32, s as i32);
    let mut out = DatePick { rects: vec![], set: None, enter: false, commit: false, focus: false };
    // picked an item or changed a field — even to the same value: this is how today's date is set for an empty cell
    let mut touched = false;
    let mut lists: Vec<Id> = vec![];
    let mut spins: Vec<widgets::SpinOut> = vec![];
    // for hours, minutes, and seconds 00 follows 59; the year has no edge
    let spin = |ui: &mut Ui, key: &str, v: &mut i32, range: std::ops::RangeInclusive<i32>, digits: usize| {
        widgets::spin(ui, id.with(key), v, range, digits, digits == 2)
    };
    let guess = if with_time { 74.0 } else { 42.0 };
    let area = popup_near(ctx, egui::Area::new(id), id, cell, guess).show(ctx, |ui| {
        Frame::menu(ui.style()).inner_margin(Margin::same(8)).show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 8.0);
            let p = pal(ui.ctx());
            ui.horizontal(|ui| {
                let font = TextStyle::Button.resolve(ui.style());
                let text_w = |s: String| ui.painter().layout_no_wrap(s, font.clone(), p.text).size().x;
                // list width — for the longest item, paddings, and the chevron
                let pad = ui.spacing().button_padding.x * 2.0 + ui.spacing().icon_width + ui.spacing().icon_spacing;
                let (day_w, month_w) = (text_w("00".into()), (1..=12).map(|n| text_w(month_of(n))).fold(0.0, f32::max));
                let opened = id.with("day-opened");
                let day =
                    widgets::combo(id.with("day")).selected_text(nd.to_string()).width(day_w + pad).height(theme::us(300.0)).show_ui(ui, |ui| {
                        // a just-opened list is scrolled to the selected day (first frame of the window — measuring)
                        let frames = ui.data(|dt| dt.get_temp::<u8>(opened)).unwrap_or(0);
                        for n in 1..=edit::days_in_month(ny, nm) {
                            let r = ui.selectable_value(&mut nd, n, n.to_string());
                            touched |= r.clicked();
                            if n == nd && frames < 2 {
                                r.scroll_to_me(Some(Align::Center));
                            }
                        }
                        ui.data_mut(|dt| dt.insert_temp(opened, frames.saturating_add(1)));
                    });
                if day.inner.is_none() {
                    ui.data_mut(|dt| dt.remove::<u8>(opened));
                }
                lists.push(day.response.id);
                let month =
                    widgets::combo(id.with("month")).selected_text(month_of(nm)).width(month_w + pad).height(f32::INFINITY).show_ui(ui, |ui| {
                        for n in 1..=12 {
                            touched |= ui.selectable_value(&mut nm, n, month_of(n)).clicked();
                        }
                    });
                lists.push(month.response.id);
                spins.push(spin(ui, "year", &mut ny, 1..=9999, 4));
            });
            if with_time {
                ui.horizontal(|ui| {
                    spins.push(spin(ui, "hour", &mut nh, 0..=23, 2));
                    ui.label(":");
                    spins.push(spin(ui, "minute", &mut nmi, 0..=59, 2));
                    ui.label(":");
                    spins.push(spin(ui, "second", &mut ns, 0..=59, 2));
                });
            }
        });
    });
    for o in spins {
        touched |= o.changed || o.enter || o.commit;
        out.enter |= o.enter;
        out.commit |= o.commit;
    }
    out.rects.push(area.response.rect);
    // an open list is a separate egui layer (`ComboBox` stores it under `id.with("popup")`)
    let mut layers = vec![area.response.layer_id];
    for b in lists {
        if egui::ComboBox::is_open(ctx, b) {
            let popup = b.with("popup");
            layers.push(egui::LayerId::new(Order::Foreground, popup));
            out.rects.extend(ctx.memory(|mm| mm.area_rect(popup)));
        }
    }
    out.focus = ctx.memory(|mm| mm.focused()).and_then(|f| ctx.read_response(f)).is_some_and(|r| layers.contains(&r.layer_id));
    // the 31st in a month with fewer days is the last day
    let nd = nd.min(edit::days_in_month(ny, nm));
    if touched || (ny, nm, nd, nh, nmi, ns) != (y, m, d, h as i32, mi as i32, s as i32) {
        let time = with_time.then_some((nh as u32, nmi as u32, ns as u32));
        out.set = Some(((ny, nm, nd), time));
    }
    out
}

/// Month in a date: in Russian the genitive form, in English — "November".
fn month_of(n: u32) -> String {
    t!("calendar-month-of", m = n as usize)
}

/// The "Count" header in the filter window: clicking sorts by it, the arrow is like on table headers.
fn count_header(ui: &mut Ui, p: &Palette, by_count: Option<bool>) -> egui::Response {
    let text = t!("grid-filter-count");
    let galley = ui.painter().layout_no_wrap(text.clone(), egui::TextStyle::Body.resolve(ui.style()), p.weak);
    let arrow = 12.0;
    let size = vec2(galley.size().x + 3.0 + arrow, galley.size().y.max(arrow));
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &text));
    let hot = resp.hovered();
    let text_pos = pos2(rect.left(), rect.center().y - galley.size().y / 2.0);
    ui.painter().galley_with_override_text_color(text_pos, galley, if hot { p.text } else { p.weak });
    let ar = Rect::from_center_size(pos2(rect.right() - arrow / 2.0, rect.center().y), vec2(arrow, arrow));
    match by_count {
        Some(true) => icons::paint(ui.painter(), ar, Icon::SortAsc, p.accent),
        Some(false) => icons::paint(ui.painter(), ar, Icon::SortDesc, p.accent),
        None if hot => icons::paint(ui.painter(), ar, Icon::Sort, p.gutter),
        None => {}
    }
    resp
}

/// Local filter window. Returns (filter changed, close, window rect).
fn filter_popup(ui: &Ui, p: &Palette, fp: &mut FilterPopup, set: &mut HashSet<Cell>, name: &str, id: Id) -> (bool, bool, Rect) {
    let mut changed = false;
    let mut close = false;
    let area = egui::Area::new(id).order(Order::Foreground).fixed_pos(fp.pos).constrain(true).show(ui.ctx(), |ui| {
        Frame::menu(ui.style()).inner_margin(Margin::same(8)).show(ui, |ui| {
            ui.set_width(270.0);
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            ui.label(RichText::new(t!("grid-filter-title", column = name.to_string())).strong());
            ui.add_space(4.0);
            let search = ui.add(TextEdit::singleline(&mut fp.search).hint_text(t!("grid-filter-search")).desired_width(f32::INFINITY));
            if fp.fresh {
                search.request_focus();
            }
            let mut shown = fp.matching();
            ui.add_space(4.0);
            let mut all = !shown.is_empty() && shown.iter().all(|&i| set.contains(&fp.values[i].0));
            let mut resorted = false;
            ui.horizontal(|ui| {
                if super::widgets::checkbox(ui, &mut all, RichText::new(t!("grid-filter-value")).color(p.weak)).changed() {
                    for &i in &shown {
                        let v = &fp.values[i].0;
                        if all {
                            set.insert(v.clone());
                        } else {
                            set.remove(v);
                        }
                    }
                    changed = true;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if count_header(ui, p, fp.by_count).clicked() {
                        fp.cycle_count_sort();
                        resorted = true;
                    }
                });
            });
            // list row numbers — in the new order already in this frame
            if resorted {
                shown = fp.matching();
            }
            ui.separator();
            let font = theme::mono(theme::text_size::COMPACT);
            let row_height = ui.spacing().interact_size.y;
            ScrollArea::vertical().max_height(300.0).auto_shrink([false, true]).show_rows(ui, row_height, shown.len(), |ui, range| {
                for &i in &shown[range] {
                    let (v, n) = &fp.values[i];
                    ui.horizontal(|ui| {
                        let mut on = set.contains(v);
                        if super::widgets::checkbox(ui, &mut on, value_text(v, p, font.clone())).changed() {
                            if on {
                                set.insert(v.clone());
                            } else {
                                set.remove(v);
                            }
                            changed = true;
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(RichText::new(n.to_string()).color(p.weak)));
                    });
                }
            });
            if shown.is_empty() {
                ui.label(RichText::new(t!("grid-filter-nothing")).color(p.weak));
            }
            ui.separator();
            ui.horizontal(|ui| {
                if ui.add_enabled(!set.is_empty(), egui::Button::new(t!("button-reset"))).clicked() {
                    set.clear();
                    changed = true;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button(t!("button-close")).clicked() {
                        close = true;
                    }
                });
            });
            ui.add(Label::new(RichText::new(t!("grid-filter-hint")).small().color(p.weak)).wrap());
        });
    });
    (changed, close, area.response.rect)
}

/// Close the find bar; focus leaves its fields to nowhere (keys go back to the table).
fn shut_find(ui: &Ui, rs: &ResultSet, st: &mut GridState, find_id: Id) {
    st.close_find(rs);
    ui.memory_mut(|m| {
        m.surrender_focus(find::query_id(find_id));
        m.surrender_focus(find::replace_id(find_id));
    });
}

/// Find bar above the table and navigation over found cells (selection, scroll to the cell).
/// Returns where the bar is drawn (a click on it does not take the keys from the table).
fn find_ui(ui: &mut Ui, p: &Palette, rs: &ResultSet, st: &mut GridState, keys_free: bool) -> Option<Rect> {
    let find_id = ui.scope_id().with("grid-find");
    let in_bar = st.find.open && FindBar::focused(ui, find_id);
    let owns = keys_free && st.active;
    if (owns || in_bar) && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
        st.open_find(ui.ctx());
    }
    // the search button in the toolbar above the table opens and closes the bar — a frame later: a field that got
    // focus in the frame when the mouse button was released, egui immediately gives it away ("click past the field")
    if st.find_toggle && ui.input(|i| i.pointer.any_pressed() || i.pointer.any_released()) {
        ui.ctx().request_repaint();
    } else if std::mem::take(&mut st.find_toggle) {
        if st.find.open {
            shut_find(ui, rs, st, find_id);
            return None;
        }
        st.open_find(ui.ctx());
    }
    let mut nav = 0i32;
    if owns && st.editor.is_none() {
        let (next, prev) = find::take_f3(ui);
        if (next || prev) && !st.find.open {
            // F3 without a find bar — with the last query, the keys stay with the table
            st.find.open_with(ui.ctx(), None, false);
            st.find.focus = Field::None;
        }
        nav += i32::from(next) - i32::from(prev);
        if st.find.open && st.filter_popup.is_none() && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            st.close_find(rs);
        }
    }
    if !st.find.open {
        return None;
    }
    st.refresh_hits(rs);
    let count = match st.hits.as_ref() {
        Some(h) => Count {
            current: st.sel.as_ref().and_then(|s| h.cells.binary_search(&(s.cursor, s.col)).ok()),
            total: h.cells.len(),
            error: h.error.clone(),
        },
        None => Count::default(),
    };
    let out = find::bar(ui, p, find_id, &mut st.find, Mode::Grid, &count);
    if out.changed || out.only_rows_changed {
        st.apply_row_filter(rs);
        st.refresh_hits(rs);
        st.find_reveal = true;
        ui.ctx().request_repaint();
    }
    nav += i32::from(out.next) - i32::from(out.prev);
    if out.close {
        shut_find(ui, rs, st, find_id);
        return out.rect;
    }
    // navigation starts from the selected cell: the query changed — the first match from it, F3 / Enter — the next one
    if (nav != 0 || st.find_reveal)
        && st.editor.is_none()
        && let Some(h) = st.hits.as_ref()
        && !h.cells.is_empty()
    {
        let n = h.cells.len();
        let at = st.sel.as_ref().map(|s| (s.cursor, s.col));
        let i = match (nav.signum(), at) {
            (0, Some(a)) => h.cells.partition_point(|&c| c < a) % n,
            (1, Some(a)) => h.cells.partition_point(|&c| c <= a) % n,
            (-1, Some(a)) => (h.cells.partition_point(|&c| c < a) + n - 1) % n,
            (-1, None) => n - 1,
            _ => 0,
        };
        let (r, c) = h.cells[i];
        st.sel = Some(Selection::single(r, c));
        st.scroll_to = Some(r);
        st.hscroll_cell = Some((r, c));
        st.active = true;
        st.find_reveal = false;
    }
    out.rect
}

/// Draws the table. With `client_sort` it sorts itself on a header click,
/// otherwise it only reports which header was clicked. `key_cols` are the primary-key columns.
pub fn show(ui: &mut Ui, rs: &ResultSet, st: &mut GridState, client_sort: bool, key_cols: &[String], editing: Editing) -> GridOutput {
    let mut out = GridOutput {
        header_clicked: None,
        header_add: false,
        open_value: None,
        copy_as: None,
        goto: None,
        area: ui.available_rect_before_wrap(),
        commit: false,
        notify: None,
        export: false,
        find_value: None,
    };
    if st.widths.len() != rs.columns.len() || st.rows_len != rs.rows.len() {
        st.prepare(rs);
    } else if (st.widths_scale - theme::code_scale()).abs() > 0.01 {
        // the font changed — recompute the widths, keeping sorting and selection
        st.widths_rough = true;
        st.generation = GENERATION.fetch_add(1, AtomicOrdering::Relaxed);
    }
    // before the table remembers the initial column widths
    if st.widths_rough {
        st.measure_widths(ui.ctx(), rs);
    }
    st.client_sort = client_sort;
    let target = editing.target();
    if target.is_none() {
        st.editor = None;
    }
    let p = pal(ui.ctx());
    let ncols = rs.columns.len();
    let line = Stroke::new(1.0, p.grid_line);
    let mono = theme::mono(theme::text_size::BODY);
    let editor_id = Id::unique(("grid-cell-editor", st.generation));
    let (pressed, primary_down, mods, pointer) =
        ui.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down(), i.modifiers, i.pointer.interact_pos()));
    let keys_free = ui.memory(|m| m.focused().is_none() && m.top_modal_layer().is_none());
    // ---- find (Ctrl+F, F3): find bar above the table, the table below it
    let find_rect = find_ui(ui, &p, rs, st, keys_free);
    // ---- go to a column by name: the window is drawn after the table, under its corner (or under the toolbar button).
    // Ctrl+G no longer needs the table to own it — it works from the SQL editor too, and before the first click on the table
    let jump_id = st.jump_id();
    if std::mem::take(&mut st.jump_toggle) {
        if st.col_jump.open {
            st.col_jump.close(ui.ctx(), jump_id);
        } else {
            st.open_col_jump(None, true);
        }
    }
    if !st.col_jump.open && ui.memory(|m| m.top_modal_layer().is_none()) && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::G)) {
        st.open_col_jump(ui.memory(|m| m.focused()), false);
    }
    out.area = ui.available_rect_before_wrap();
    let page_rows = ((out.area.height() / row_h()) as usize).saturating_sub(2).max(1);

    // ---- keyboard ----
    // a row can be added and cloned from an open editor too: what was typed is written first
    if st.active && ui.memory(|m| m.top_modal_layer().is_none() && (keys_free || m.has_focus(editor_id))) {
        let (add, clone) = ui.input_mut(|i| (i.consume_key(Modifiers::ALT, Key::Insert), i.consume_key(Modifiers::COMMAND, Key::D)));
        if add {
            st.row_cmd = Some(RowCmd::Add);
        } else if clone {
            st.row_cmd = Some(RowCmd::Clone);
        }
    }
    if let Some(t) = target
        && st.editor.is_some()
    {
        editor_keys(ui, rs, st, t, editor_id, &mut out);
    } else if keys_free && st.active {
        grid_keys(ui, rs, st, editing, page_rows, &mut out);
    }
    // toolbar buttons above the table and the shortcuts above — before counting the screen rows
    if let Some(cmd) = st.row_cmd.take() {
        row_command(ui, st, rs, editing, cmd, &mut out);
        if st.editor.is_none() {
            ui.memory_mut(|m| m.surrender_focus(editor_id));
        }
    }
    if keys_free && st.is_dirty() && !st.committing && st.editor.is_none() && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter)) {
        out.commit = true;
    }
    // Ctrl+B — to the row the foreign-key value references (like go-to-object in the editor)
    if keys_free && st.active && st.editor.is_none() && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::B)) {
        follow_link(rs, st, &mut out);
    }

    let nrows = st.order.len();
    let cols = st.visible_cols(ncols);
    let num_w = rs.rows.len().max(1).to_string().len() as f32 * theme::cs(7.5) + 22.0;
    let changed_rows: HashSet<usize> = st.edits.keys().map(|k| k.0).collect();
    let deleted_rows: BTreeSet<usize> = st.deleted.clone();
    let mut header_cmd: Option<HeaderCmd> = None;
    let mut menu: Option<MenuCmd> = None;
    let mut click: Option<(usize, usize)> = None;
    let mut drag_over: Option<(usize, usize)> = None;
    let mut sec_click: Option<(usize, usize)> = None;
    let mut dbl: Option<(usize, usize)> = None;
    let mut editor_rect: Option<Rect> = None;
    let mut editor_lost = false;
    // the cell with a just-opened editor — scroll horizontally to it
    let mut hscroll_to: Option<Rect> = None;
    let mut hscroll_center = false;
    let now = ui.input(|i| i.time);
    let flash = st.col_flash.and_then(|(c, t0)| Some((c, flash_alpha(now - t0))).filter(|(_, a)| *a > 0.0));
    if flash.is_some() {
        ui.ctx().request_repaint();
    } else {
        st.col_flash = None;
    }
    let mut corner = Rect::NOTHING;
    let mut corner_clicked = false;
    let mut corner_hot = false;
    // where the table rows are visible (below the header): the pinned row numbers lie there
    let mut body_clip = Rect::NOTHING;
    // visible row numbers: the screen row and where its number is drawn; clicking the number selects the row
    let mut num_rows: Vec<(usize, Rect)> = Vec::new();
    let mut num_click: Option<usize> = None;
    let mut num_drag_over: Option<usize> = None;
    let (mut first_full, mut last_full) = (None, None);
    // empty rows under the last one: the floating pager is over them, the last row scrolls up above it
    let pad = if st.bottom_space > 0.0 { (st.bottom_space / row_h()).ceil() as usize } else { 0 };
    // a row was added: widen the column where the (`<generated>`) placeholder does not fit; the other widths,
    // including manually stretched ones, stay
    let mut refit_widths = false;
    if std::mem::take(&mut st.refit)
        && let Some(t) = target
        && st.shown_widths.len() == st.widths.len()
    {
        let font = theme::mono(theme::text_size::BODY);
        let mut widths = st.shown_widths.clone();
        for (i, w) in widths.iter_mut().enumerate() {
            let text = new_cell_text(t.col(i));
            if text.is_empty() {
                continue;
            }
            let need = ui.ctx().fonts_mut(|f| f.layout_no_wrap(text, font.clone(), Color32::WHITE).size().x) + CELL_PAD;
            if *w + 0.5 < need {
                *w = need;
                refit_widths = true;
            }
        }
        if refit_widths {
            st.widths = widths;
        }
    }
    let mut header_widths = vec![0.0f32; rs.columns.len()];
    // headers on screen (for dragging a column): the column and where its header is
    let mut head_rects: Vec<(usize, Rect)> = Vec::new();

    if st.transposed {
        let mut io = CellIo { click: &mut click, drag_over: &mut drag_over, sec_click: &mut sec_click, dbl: &mut dbl, menu: &mut menu };
        transposed_body(ui, &p, rs, st, target, key_cols, pressed, primary_down, &mut io, &mut out);
    } else {
        egui::Frame::new().fill(p.editor).show(ui, |ui| {
            ScrollArea::horizontal().id_salt(("grid-h", st.generation)).auto_shrink([false, false]).show(ui, |ui| {
                let view = ui.clip_rect();
                // row numbers are pinned: on horizontal scroll their cells and the header corner are drawn at the left edge
                // of the area — after the row's other cells, on top of the ones that scrolled under them. The border is then darker
                let pin = move |r: Rect| r.translate(vec2((view.left() - r.left()).max(0.0), 0.0));
                let edge = move |r: Rect| if r.left() < view.left() - 0.5 { Stroke::new(1.0, p.border) } else { line };
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                // TableBuilder draws the column-stretch handles over the whole height of the area, even below
                // the last row. We hide the idle handle: cell borders are drawn below, row by row,
                // and on hover and drag the handle lights up with its own colors.
                // Popup menus and tooltips take the context style; this does not affect them.
                ui.visuals_mut().widgets.noninteractive.bg_stroke = Stroke::NONE;
                let mut tb = TableBuilder::new(ui)
                    .id_salt(("grid", st.generation, st.layout_gen))
                    .striped(false)
                    .resizable(true)
                    .sense(Sense::click())
                    .auto_shrink([false, false])
                    .min_scrolled_height(0.0)
                    .cell_layout(Layout::left_to_right(Align::Center))
                    // without clipping to the cell: pinned numbers are drawn not where the cell is (`exact` clips)
                    .column(Column::exact(num_w).clip(false));
                for &c in &cols {
                    tb = tb.column(Column::initial(st.widths[c]).at_least(40.0).clip(true));
                }
                if let Some(r) = st.scroll_to.take()
                    && r < nrows
                {
                    // downward — with a margin: the row ends up above the pager, not under it; upward — as is
                    let above = st.view_rows.is_some_and(|(first, _)| r <= first);
                    tb = tb.scroll_to_row(if above { r } else { (r + pad).min(nrows + pad - 1) }, None);
                }
                if refit_widths {
                    tb.reset();
                }
                tb.header(row_h() + 2.0, |mut header| {
                    // the corner (above the row numbers) is drawn after the column headers; clicks on it are caught after the table
                    let mut corner_cell = None;
                    header.col(|ui| {
                        let r = ui.max_rect();
                        corner = pin(r);
                        corner_hot = ui.rect_contains_pointer(corner);
                        corner_cell = Some((ui.painter().clone(), r));
                    });
                    for &i in &cols {
                        let name = &rs.columns[i];
                        let sort_pos = st.sort.iter().position(|(c, _)| *c == i);
                        let sorted = sort_pos.map(|k| st.sort[k].1);
                        // a column's number in the sort — only when sorting by several columns
                        let sort_no = sort_pos.filter(|_| st.sort.len() > 1).map(|k| k + 1);
                        let filtered = st.filters.get(i).is_some_and(|f| !f.is_empty());
                        let is_key = match target {
                            Some(t) => t.is_key(i),
                            None => key_cols.iter().any(|k| k == name),
                        };
                        let col_info = target.and_then(|t| t.col(i));
                        let sel_col = st.sel.as_ref().is_some_and(|s| !s.whole && s.col == i);
                        let flash_a = flash.filter(|(c, _)| *c == i).map(|(_, a)| a);
                        let mut funnel = Rect::NOTHING;
                        let mut head = None;
                        let (_, cell_resp) = header.col(|ui| {
                            header_widths[i] = ui.max_rect().width();
                            let r = ui.max_rect();
                            // the header of a column in the selection is highlighted, like the selected row's number on the left
                            ui.painter().rect_filled(r, 0.0, if sel_col { p.row_sel } else { p.grid_header });
                            if let Some(a) = flash_a {
                                ui.painter().rect_filled(r, 0.0, p.accent.gamma_multiply(0.3 * a));
                            }
                            ui.painter().hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1.0, p.border));
                            ui.painter().vline(r.right() - 0.5, r.y_range(), line);
                            if let Some(a) = flash_a {
                                ui.painter().hline(r.x_range(), r.bottom() - 1.0, Stroke::new(2.0, p.accent.gamma_multiply(a)));
                            }
                            let hovered = ui.rect_contains_pointer(r);
                            // the icon is only on the key column: the same icon on every column says nothing
                            let text_left = if is_key {
                                let ir = Rect::from_min_size(pos2(r.left() + 6.0, r.center().y - 7.0), vec2(14.0, 14.0));
                                icons::paint(ui.painter(), ir, Icon::Key, p.orange);
                                ir.right() + 5.0
                            } else {
                                r.left() + 7.0
                            };
                            let text_clip = Rect::from_min_max(pos2(text_left, r.top()), pos2(r.right() - 40.0, r.bottom()));
                            ui.painter().with_clip_rect(text_clip.intersect(ui.clip_rect())).text(
                                pos2(text_clip.left(), r.center().y),
                                Align2::LEFT_CENTER,
                                name,
                                mono.clone(),
                                p.text,
                            );
                            funnel = Rect::from_center_size(pos2(r.right() - 30.0, r.center().y), vec2(13.0, 13.0));
                            if filtered {
                                icons::paint(ui.painter(), funnel, Icon::Filter, p.accent);
                            } else if hovered {
                                icons::paint(ui.painter(), funnel, Icon::Filter, p.gutter);
                            }
                            let sr = Rect::from_center_size(pos2(r.right() - 12.0, r.center().y), vec2(12.0, 12.0));
                            match sorted {
                                Some(true) => icons::paint(ui.painter(), sr, Icon::SortAsc, p.accent),
                                Some(false) => icons::paint(ui.painter(), sr, Icon::SortDesc, p.accent),
                                None if hovered => icons::paint(ui.painter(), sr, Icon::Sort, p.gutter),
                                None => {}
                            }
                            if let Some(n) = sort_no {
                                ui.painter().text(
                                    pos2(sr.right() + 1.0, sr.bottom() + 1.0),
                                    Align2::RIGHT_BOTTOM,
                                    n.to_string(),
                                    theme::ui_font(theme::text_size::CAPTION * 0.85),
                                    p.accent,
                                );
                            }
                            // on top of the header cell — click (sorting, funnel), menu, and column dragging;
                            // the right edge is left to the column-width handle
                            head = Some(ui.interact(
                                r.with_max_x(r.right() - 5.0),
                                Id::unique(("grid-head", st.generation, i)),
                                Sense::click_and_drag(),
                            ));
                        });
                        let resp = head.unwrap_or(cell_resp);
                        head_rects.push((i, resp.rect));
                        if resp.drag_started() {
                            st.col_drag = Some(i);
                        }
                        // in the first frame of a new table the header cells have no space yet — scroll a frame later
                        if let Some((c, center)) = st.hscroll_col
                            && c == i
                            && resp.rect.is_finite()
                        {
                            // to the middle — only if the column is not fully visible (row numbers cover it on the left):
                            // a visible one needs no moving
                            hscroll_to = Some(resp.rect);
                            hscroll_center = center && (resp.rect.left() < view.left() + num_w || resp.rect.right() > view.right());
                            st.hscroll_col = None;
                        }
                        if resp.clicked() {
                            if resp.interact_pointer_pos().is_some_and(|pp| funnel.expand(4.0).contains(pp)) {
                                header_cmd = Some(HeaderCmd::Filter(i, pos2(funnel.left() - 8.0, resp.rect.bottom() + 2.0)));
                            } else {
                                out.header_clicked = Some(i);
                                out.header_add = mods.shift;
                            }
                        }
                        resp.context_menu(|ui| {
                            if ui.button(t!("grid-menu-filter")).clicked() {
                                header_cmd = Some(HeaderCmd::Filter(i, pos2(funnel.left() - 8.0, resp.rect.bottom() + 2.0)));
                                ui.close();
                            }
                            if filtered && ui.button(t!("grid-menu-reset-filter")).clicked() {
                                header_cmd = Some(HeaderCmd::ClearFilter(i));
                                ui.close();
                            }
                            if st.filters.iter().any(|f| !f.is_empty()) && ui.button(t!("grid-menu-reset-filters")).clicked() {
                                header_cmd = Some(HeaderCmd::ClearAll);
                                ui.close();
                            }
                            ui.separator();
                            if client_sort {
                                if ui.button(t!("grid-menu-sort-asc")).clicked() {
                                    header_cmd = Some(HeaderCmd::Sort(i, true));
                                    ui.close();
                                }
                                if ui.button(t!("grid-menu-sort-desc")).clicked() {
                                    header_cmd = Some(HeaderCmd::Sort(i, false));
                                    ui.close();
                                }
                                ui.separator();
                            }
                            if ui.add(egui::Button::new(t!("grid-menu-select-column")).shortcut_text(super::widgets::keys::SELECT_COLUMN)).clicked() {
                                header_cmd = Some(HeaderCmd::SelectColumn(i));
                                ui.close();
                            }
                            if ui.button(t!("grid-menu-copy-column-name")).clicked() {
                                ui.ctx().copy_text(name.clone());
                                ui.close();
                            }
                            ui.separator();
                            if ui.add_enabled(cols.len() > 1, egui::Button::new(t!("grid-menu-hide-column"))).clicked() {
                                header_cmd = Some(HeaderCmd::Hide(i));
                                ui.close();
                            }
                            if !st.hidden.is_empty() {
                                ui.menu_button(t!("grid-menu-hidden-columns", n = st.hidden.len()), |ui| {
                                    for &c in &st.hidden {
                                        if ui.button(RichText::new(&rs.columns[c]).font(mono.clone())).clicked() {
                                            header_cmd = Some(HeaderCmd::Show(c));
                                            ui.close();
                                        }
                                    }
                                    ui.separator();
                                    if ui.button(t!("grid-menu-show-all-columns")).clicked() {
                                        header_cmd = Some(HeaderCmd::ShowAll);
                                        ui.close();
                                    }
                                });
                            }
                        });
                        let mut tip = name.clone();
                        match col_info {
                            Some(c) => {
                                tip.push_str(&format!("\n{} · {}{}", c.data_type, c.kind.label(), if c.nullable { "" } else { " · NOT NULL" }))
                            }
                            None if target.is_some() => tip.push_str(&format!("\n{}", t!("grid-computed-column"))),
                            None => {}
                        }
                        tip.push_str(&format!("\n\n{}", t!("grid-header-tip")));
                        if st.col_drag.is_none() {
                            resp.on_hover_text(tip);
                        }
                    }
                    if let Some((painter, laid)) = corner_cell {
                        let r = corner;
                        painter.rect_filled(r, 0.0, p.grid_header);
                        painter.hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1.0, p.border));
                        painter.vline(r.right() - 0.5, r.y_range(), edge(laid));
                        // go to a column by name: in a wide table the right column cannot be found by eye.
                        // The same icon and size as the button in the toolbar above the table
                        let on = st.col_jump.open || corner_hot;
                        let icon = Rect::from_center_size(r.center(), vec2(16.0, 16.0));
                        icons::paint(&painter, icon, Icon::GotoColumn, if on { p.accent } else { p.gutter });
                    }
                })
                .body(|body| {
                    body.rows(row_h(), nrows + pad, |mut row| {
                        let ri = row.index();
                        if ri >= nrows {
                            // space under the pager: an empty cell sets the row height, there is no hover highlight
                            row.set_hovered(false);
                            row.col(|_| {});
                            return;
                        }
                        let di = st.data_row(ri);
                        let row_selected = st.sel.as_ref().is_some_and(|s| s.rows.contains(&ri));
                        let row_whole = row_selected && st.sel.as_ref().is_some_and(|s| s.whole);
                        let row_deleted = deleted_rows.contains(&di);
                        let row_changed = !row_deleted && changed_rows.contains(&di);
                        // a new row: it is not in the DB yet — the whole row is in the changed-cell color
                        let row_new = st.is_new(di);
                        // the row number is drawn after its cells (pinned — see `pin`)
                        let mut num_cell = None;
                        row.col(|ui| {
                            let r = ui.max_rect();
                            let clip = ui.clip_rect();
                            if r.top() >= clip.top() - 0.5 && r.bottom() <= clip.bottom() + 0.5 {
                                first_full.get_or_insert(ri);
                                last_full = Some(ri);
                            }
                            body_clip = clip;
                            num_cell = Some((ui.painter().clone(), r));
                        });
                        for &ci in &cols {
                            let in_sel = row_selected && st.sel.as_ref().is_some_and(|s| s.whole || s.col == ci);
                            let edited = !row_deleted && st.edits.contains_key(&(di, ci));
                            // for a delete-marked row — the DB values: DELETE looks it up by them
                            let value: Cell = st.shown_value(rs, di, ci).clone();
                            let is_editing = st.editor.as_ref().is_some_and(|e| e.row == ri && e.col == ci);
                            let col_info = target.and_then(|t| t.col(ci));
                            // the new row's value is unspecified: on screen — what the server will assign
                            let unset = row_new && !edited;
                            let shown = value.as_deref().map(one_line);
                            let hit = st.hits.as_ref().is_some_and(|h| h.set.contains(&(ri, ci)));
                            // in a selected found cell it is visible where exactly it matched
                            let marks: Vec<Range<usize>> = match (&shown, st.hits.as_ref().and_then(|h| h.matcher.as_ref())) {
                                (Some(s), Some(m)) if hit && in_sel && !row_deleted => m.find_all(s, 32),
                                _ => Vec::new(),
                            };
                            let (_, resp) = row.col(|ui| {
                                let r = ui.max_rect();
                                let bg = if in_sel {
                                    p.cell_sel
                                } else if hit {
                                    p.find_match
                                } else if row_deleted {
                                    p.cell_deleted
                                } else if edited || row_new {
                                    p.cell_changed
                                } else if row_selected {
                                    p.row_sel
                                } else {
                                    p.editor
                                };
                                ui.painter().rect_filled(r, 0.0, bg);
                                if let Some((_, a)) = flash.filter(|(c, _)| *c == ci) {
                                    ui.painter().rect_filled(r, 0.0, p.accent.gamma_multiply(0.12 * a));
                                }
                                ui.painter().vline(r.right() - 0.5, r.y_range(), line);
                                ui.painter().hline(r.x_range(), r.bottom() - 0.5, line);
                                if edited && !row_new {
                                    ui.painter().rect_filled(Rect::from_min_size(r.min, vec2(2.0, r.height() - 1.0)), 0.0, p.green);
                                }
                                if is_editing && let Some(c) = col_info {
                                    editor_rect = Some(r);
                                    // the column may be off-screen — scroll to the cell after the table
                                    if st.editor.as_ref().is_some_and(|e| !e.started) {
                                        hscroll_to = Some(r);
                                    }
                                    if !c.kind.is_choice()
                                        && let Some(ed) = st.editor.as_mut()
                                    {
                                        if !ed.started {
                                            let mut state = TextEdit::load_state(ui.ctx(), editor_id).unwrap_or_default();
                                            let range = if ed.caret_end {
                                                CCursorRange::one(CCursor::end_of_str(&ed.text))
                                            } else {
                                                CCursorRange::select_all_str(&ed.text)
                                            };
                                            state.cursor.set_char_range(Some(range));
                                            state.store(ui.ctx(), editor_id);
                                            ui.memory_mut(|m| m.request_focus(editor_id));
                                            ed.started = true;
                                        }
                                        let err = edit::parse_input(
                                            target.map_or(crate::sql::Dialect::Generic, |t| t.dialect),
                                            &c.kind,
                                            c.nullable,
                                            &ed.text,
                                        )
                                        .err();
                                        let kind_hint = c.kind.hint();
                                        let hint = if !kind_hint.is_empty() {
                                            kind_hint
                                        } else if unset {
                                            new_cell_text(Some(c))
                                        } else if ed.orig.is_none() {
                                            "<null>".to_string()
                                        } else {
                                            String::new()
                                        };
                                        let te = TextEdit::singleline(&mut ed.text)
                                            .id(editor_id)
                                            .font(mono.clone())
                                            .text_color(p.text)
                                            .hint_text(hint)
                                            .frame(Frame::new().fill(p.editor).stroke(Stroke::new(1.5, if err.is_some() { p.red } else { p.accent })))
                                            .margin(Margin::symmetric(6, 0))
                                            .align(if c.kind.is_numeric() { Align2::RIGHT_CENTER } else { Align2::LEFT_CENTER })
                                            .desired_width(r.width());
                                        let resp = ui.put(r.shrink(1.0), te);
                                        if let Some(e) = err {
                                            resp.show_tooltip_text(e);
                                        }
                                        if resp.lost_focus() {
                                            editor_lost = true;
                                        }
                                        return;
                                    }
                                    ui.painter().rect_stroke(r.shrink(1.0), 0.0, Stroke::new(1.5, p.accent), egui::StrokeKind::Inside);
                                }
                                let mut text = match &shown {
                                    _ if unset => RichText::new(new_cell_text(col_info)).font(mono.clone()).color(p.gutter),
                                    None => RichText::new("<null>").font(mono.clone()).color(p.gutter),
                                    Some(s) => RichText::new(s.as_str()).font(mono.clone()).color(p.ident),
                                };
                                if row_deleted {
                                    text = text.strikethrough().color(p.weak);
                                }
                                let label = match &shown {
                                    Some(s) if !marks.is_empty() => Label::new(marked(s, &marks, &mono, p.ident, p.find_match)),
                                    _ => Label::new(text),
                                };
                                let label = label.selectable(false).truncate();
                                // `<generated>` for a numeric key — on the right, where the number will stand
                                let generated = unset && col_info.is_some_and(|c| c.unset() == Unset::Generated);
                                if st.numeric[ci] && (value.is_some() || generated) {
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.add_space(7.0);
                                        ui.add(label);
                                    });
                                } else {
                                    ui.add_space(7.0);
                                    ui.add(label);
                                }
                            });
                            if st.hscroll_cell == Some((ri, ci)) {
                                hscroll_to = Some(resp.rect);
                                st.hscroll_cell = None;
                            }
                            if !is_editing {
                                // press — only if the cell is on top (`hovered`): a scrollbar may be over it
                                // (floating, over the bottom row) and the pinned row numbers, while `contains_pointer`
                                // is true for all widgets under the pointer. Dragging — by `contains_pointer`: while dragging,
                                // egui considers only what is being dragged to be hovered
                                if pressed && resp.hovered() {
                                    click = Some((ri, ci));
                                }
                                if st.dragging && primary_down && resp.contains_pointer() {
                                    drag_over = Some((ri, ci));
                                }
                                if resp.secondary_clicked() {
                                    sec_click = Some((ri, ci));
                                }
                                if resp.double_clicked() {
                                    dbl = Some((ri, ci));
                                }
                            }
                            resp.context_menu(|ui| {
                                if let Some(cmd) = cell_menu(ui, &p, st, rs, target, &deleted_rows, ri, ci, &mut out) {
                                    menu = Some(cmd);
                                }
                            });
                        }
                        if let Some((painter, laid)) = num_cell {
                            let r = pin(laid);
                            num_rows.push((ri, r));
                            let bg = if row_whole {
                                p.cell_sel
                            } else if row_selected {
                                p.row_sel
                            } else {
                                p.grid_header
                            };
                            painter.rect_filled(r, 0.0, bg);
                            if row_deleted || row_changed || row_new {
                                let mark = if row_deleted { p.red } else { p.green };
                                painter.rect_filled(Rect::from_min_size(r.min, vec2(3.0, r.height())), 0.0, mark);
                            }
                            painter.vline(r.right() - 0.5, r.y_range(), edge(laid));
                            painter.hline(r.x_range(), r.bottom() - 0.5, line);
                            painter.text(
                                pos2(r.right() - 7.0, r.center().y),
                                Align2::RIGHT_CENTER,
                                (ri + 1).to_string(),
                                theme::mono(theme::text_size::COMPACT),
                                p.gutter,
                            );
                        }
                    });
                });
                // the pinned corner and row numbers are drawn over the cells — and clicks on them must not reach
                // the cells under them: the pointer takes the widget created later
                if corner.is_finite() {
                    let resp = ui.interact(corner, Id::unique(("grid-corner", st.generation)), Sense::click());
                    corner_clicked = resp.clicked();
                    resp.on_hover_text(t!("grid-goto-column-tip"));
                    if body_clip.is_finite() {
                        let numbers = Rect::from_x_y_ranges(corner.x_range(), body_clip.y_range());
                        let resp = ui.interact(numbers, Id::unique(("grid-row-numbers", st.generation)), Sense::click_and_drag());
                        // the row under the pointer — by height: the drag may stray sideways onto cells
                        let row_at = |pp: Pos2| num_rows.iter().find(|(_, r)| r.y_range().contains(pp.y)).map(|&(ri, _)| ri);
                        if pressed && resp.hovered() {
                            num_click = pointer.and_then(row_at);
                        }
                        if st.dragging_rows && primary_down {
                            num_drag_over = pointer.and_then(row_at);
                        }
                        if resp.secondary_clicked()
                            && let Some(ri) = pointer.and_then(row_at)
                        {
                            st.active = true;
                            st.ensure_row_selected(ri);
                        }
                        resp.context_menu(|ui| {
                            let Some(s) = st.sel.as_ref().filter(|s| s.whole) else {
                                ui.close();
                                return;
                            };
                            let n = s.rows.len();
                            let copy = if n > 1 { t!("grid-menu-copy-rows", n = n) } else { t!("grid-menu-copy-row") };
                            if ui.add(egui::Button::new(copy).shortcut_text(super::widgets::keys::COPY)).clicked() {
                                ui.ctx().copy_text(st.selection_text(rs));
                                ui.close();
                            }
                            if target.is_some() {
                                ui.separator();
                                if ui.add(egui::Button::new(t!("grid-menu-add-row")).shortcut_text(super::widgets::keys::ADD_ROW)).clicked() {
                                    menu = Some(MenuCmd::AddRow);
                                    ui.close();
                                }
                                if ui.add(egui::Button::new(clone_rows_label(n)).shortcut_text(super::widgets::keys::CLONE_ROW)).clicked() {
                                    menu = Some(MenuCmd::CloneRows);
                                    ui.close();
                                }
                                let restore = s.rows.iter().all(|&r| deleted_rows.contains(&st.data_row(r)));
                                let label = delete_rows_label(&p, restore, n);
                                if ui.add(egui::Button::new(label).shortcut_text(super::widgets::keys::DELETE)).clicked() {
                                    menu = Some(MenuCmd::DeleteRows);
                                    ui.close();
                                }
                            }
                        });
                    }
                }
                // the table's internal (vertical) scroll takes scroll requests in both directions,
                // so horizontal scrolling is requested here, outside it. Row numbers cover a column on the left —
                // it must end up to the right of them (the first one — together with them)
                if let Some(r) = hscroll_to {
                    ui.scroll_to_rect(r.with_min_x(r.left() - num_w), hscroll_center.then_some(Align::Center));
                }
            });
        });
    }
    st.view_rows = first_full.zip(last_full);
    if !st.transposed && !cols.is_empty() && cols.iter().all(|&c| header_widths[c] > 0.0) {
        if st.shown_widths.len() != ncols {
            st.shown_widths = st.widths.clone();
        }
        for &c in &cols {
            st.shown_widths[c] = header_widths[c];
        }
    }
    // header dragging: the column lands where it was released (a line shows the place)
    if let Some(dragged) = st.col_drag {
        let slot = pointer.and_then(|pp| {
            let before = head_rects.iter().find(|(_, r)| pp.x < r.center().x).map(|&(c, _)| c);
            let x = match before {
                Some(c) => head_rects.iter().find(|(x, _)| *x == c).map(|(_, r)| r.left()),
                None => head_rects.last().map(|(_, r)| r.right()),
            }?;
            Some((before, x))
        });
        if primary_down {
            if let Some((_, x)) = slot {
                let top = head_rects.first().map_or(out.area.top(), |(_, r)| r.top());
                let painter = ui.ctx().layer_painter(egui::LayerId::new(Order::Foreground, Id::unique("grid-col-drop")));
                painter.vline(x, top..=out.area.bottom(), Stroke::new(2.0, p.accent));
            }
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        } else {
            st.col_drag = None;
            if let Some((before, _)) = slot
                && before != Some(dragged)
            {
                header_cmd = Some(HeaderCmd::Move(dragged, before));
            }
        }
    }

    let mut popup_rects: Vec<Rect> = Vec::new();
    // an invalid value kept the editor open — the selection stays with it
    let sel_before = st.sel.clone();
    let mut refused = false;

    // ---- mouse: selection ----
    if let Some((ri, ci)) = click {
        st.active = true;
        ui.memory_mut(|m| {
            if let Some(f) = m.focused()
                && f != editor_id
            {
                m.surrender_focus(f);
            }
        });
        match st.sel.as_mut() {
            Some(s) if mods.shift && !s.whole && s.col == ci => s.extend_to(ri),
            Some(s) if mods.command && !s.whole && s.col == ci => s.toggle(ri),
            _ => {
                st.sel = Some(Selection::single(ri, ci));
                st.dragging = true;
            }
        }
    }
    if let Some((ri, ci)) = drag_over
        && let Some(s) = st.sel.as_mut()
        && !s.whole
        && s.col == ci
        && s.cursor != ri
    {
        s.extend_to(ri);
    }
    if !primary_down {
        st.dragging = false;
    }
    // click on a number — a whole row; Shift — a row range, Ctrl — add or remove a row, dragging — a range
    if let Some(ri) = num_click {
        st.active = true;
        ui.memory_mut(|m| {
            if let Some(f) = m.focused()
                && f != editor_id
            {
                m.surrender_focus(f);
            }
        });
        let col = st.sel.as_ref().map_or(0, |s| s.col);
        match st.sel.as_mut() {
            Some(s) if mods.shift => {
                s.whole = true;
                s.extend_to(ri);
            }
            Some(s) if mods.command && s.whole => s.toggle(ri),
            _ => {
                st.sel = Some(Selection::row(ri, col));
                st.dragging_rows = true;
            }
        }
    }
    if let Some(ri) = num_drag_over
        && let Some(s) = st.sel.as_mut()
        && s.whole
        && s.cursor != ri
    {
        s.extend_to(ri);
    }
    if !primary_down {
        st.dragging_rows = false;
    }
    if let Some((ri, ci)) = sec_click {
        st.active = true;
        st.ensure_selected(ri, ci);
    }
    if let Some((ri, ci)) = dbl {
        match target {
            Some(t) if t.col(ci).is_some_and(|c| c.writable()) && !st.transposed => {
                if settle_editor(st, rs, target, &mut out) {
                    st.ensure_selected(ri, ci);
                    if let Err(e) = st.begin_edit(rs, t, None) {
                        out.notify = Some((e, true));
                    }
                } else {
                    refused = true;
                }
            }
            _ => {
                st.ensure_selected(ri, ci);
                out.open_value = Some(st.value_request(rs, target, ri, ci));
            }
        }
    }

    // ---- context menu commands ----
    if let Some(cmd) = menu {
        st.active = true;
        let open_cmd = matches!(cmd, MenuCmd::Open(..));
        match cmd {
            // a write is already in progress: changing now would diverge from what is being written
            MenuCmd::Edit(..) | MenuCmd::SetNull(..) | MenuCmd::Revert(..) | MenuCmd::Delete(..) | MenuCmd::DeleteRows if st.committing => {
                out.notify = Some((t!("grid-saving-wait"), false));
            }
            MenuCmd::AddRow => refused |= row_command(ui, st, rs, editing, RowCmd::Add, &mut out),
            MenuCmd::CloneRows => refused |= row_command(ui, st, rs, editing, RowCmd::Clone, &mut out),
            MenuCmd::Clone(ri, ci) => {
                if settle_editor(st, rs, target, &mut out) {
                    st.ensure_selected(ri, ci);
                    row_command(ui, st, rs, editing, RowCmd::Clone, &mut out);
                } else {
                    refused = true;
                }
            }
            MenuCmd::DeleteRows => {
                if settle_editor(st, rs, target, &mut out) {
                    let rows = st.selected_data_rows();
                    st.toggle_delete(&rows);
                } else {
                    refused = true;
                }
            }
            MenuCmd::Delete(ri, ci) => {
                if settle_editor(st, rs, target, &mut out) {
                    st.ensure_selected(ri, ci);
                    let rows = st.selected_data_rows();
                    st.toggle_delete(&rows);
                } else {
                    refused = true;
                }
            }
            // in record view there is no input field in the cell — editing in the value window
            MenuCmd::Open(ri, ci) | MenuCmd::Edit(ri, ci)
                if st.transposed || !matches!(target, Some(t) if t.col(ci).is_some_and(|c| c.writable())) || open_cmd =>
            {
                if settle_editor(st, rs, target, &mut out) {
                    st.ensure_selected(ri, ci);
                    out.open_value = Some(st.value_request(rs, target, ri, ci));
                } else {
                    refused = true;
                }
            }
            MenuCmd::Open(..) => {}
            MenuCmd::CopyAs(ri, ci, format) => {
                st.ensure_selected(ri, ci);
                out.copy_as = st.copy_as(rs, format);
            }
            MenuCmd::Paste(ri, ci) => {
                // egui reads the clipboard only on request: the text will arrive as a paste event in the next frame
                st.ensure_selected(ri, ci);
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            }
            MenuCmd::Transpose => st.toggle_transposed(),
            MenuCmd::Edit(ri, ci) => {
                if settle_editor(st, rs, target, &mut out) {
                    st.ensure_selected(ri, ci);
                    if let Some(t) = target
                        && let Err(e) = st.begin_edit(rs, t, None)
                    {
                        out.notify = Some((e, true));
                    }
                } else {
                    refused = true;
                }
            }
            MenuCmd::SetNull(ri, ci) => {
                st.ensure_selected(ri, ci);
                let rows = st.selected_data_rows();
                st.apply_value(rs, ci, &rows, None);
            }
            MenuCmd::Revert(ri, ci) => {
                st.ensure_selected(ri, ci);
                st.revert_selection();
            }
            MenuCmd::Copy(ri, ci) => {
                st.ensure_selected(ri, ci);
                ui.ctx().copy_text(st.selection_text(rs));
            }
            MenuCmd::FilterBy(ci, v) => {
                if settle_editor(st, rs, target, &mut out) {
                    st.filters[ci] = HashSet::from([v]);
                    st.rebuild_order(rs);
                } else {
                    refused = true;
                }
            }
        }
    }

    // ---- editor: finishing ----
    if let Some(t) = target
        && let Some((col_i, started)) = st.editor.as_ref().map(|e| (e.col, e.started))
        && let Some(c) = t.col(col_i)
    {
        if !c.kind.is_choice() {
            let mut keep = false;
            // date window under the cell; working in it does not close the editor
            if matches!(c.kind, ValueKind::Date | ValueKind::DateTime)
                && let Some(r) = editor_rect
                && let Some(text) = st.editor.as_ref().map(|e| e.text.clone())
            {
                // Esc with an open list closes only the list; egui itself took focus from the cell field — restore it
                let list_esc = egui::Popup::is_any_open(ui.ctx()) && ui.input(|i| i.key_pressed(Key::Escape));
                if list_esc {
                    ui.memory_mut(|m| m.request_focus(editor_id));
                }
                let pick = date_picker(ui, &text, r, c.kind == ValueKind::DateTime, Id::unique(("grid-calendar", st.generation)));
                popup_rects.extend(pick.rects.iter().copied());
                let released = ui.input(|i| i.pointer.primary_released());
                let touched = (pressed || released) && pointer.is_some_and(|pp| pick.rects.iter().any(|x| x.contains(pp)));
                let cell_focused = ui.memory(|m| m.has_focus(editor_id));
                keep = touched || pick.focus || pick.set.is_some() || list_esc;
                if let Some(ed) = st.editor.as_mut() {
                    if let Some((date, time)) = pick.set {
                        ed.text = edit::set_date_time(&ed.text, date, time);
                        // a pick in the window — the value is given explicitly (and for the whole selection)
                        ed.explicit = true;
                    }
                    if !pick.focus && (pick.set.is_some() || (touched && released)) {
                        // a click in the window not on its field: the keyboard goes back to the cell field, cursor at the end of the text
                        ed.caret_end = true;
                        ed.started = false;
                    }
                    // the keyboard left the window but not into the cell (Tab past the last field, a click on another panel) —
                    // the value is written, as when leaving the cell field
                    if ed.pick_focus && !pick.focus && !cell_focused && !keep {
                        editor_lost = true;
                    }
                    ed.pick_focus = pick.focus;
                }
                // Enter in a window field writes, like Enter in the cell
                if pick.enter || pick.commit {
                    keep = true;
                    match st.finish_text(rs, t, true) {
                        Ok(()) => {
                            ui.memory_mut(|m| {
                                if let Some(f) = m.focused() {
                                    m.surrender_focus(f);
                                }
                            });
                            out.commit = pick.commit;
                        }
                        Err(e) => out.notify = Some((e, true)),
                    }
                }
            }
            // a click past the field, or the editor's row scrolled out of view — write the value;
            // an invalid value is not thrown away: the editor stays until it is fixed or Esc is pressed
            // (a click on another cell — already on press: egui clears focus only on release,
            // and by then the selection would have moved to the new cell)
            let clicked_away = click.is_some() && started;
            if !keep
                && (editor_lost || clicked_away || (started && editor_rect.is_none()))
                && let Err(e) = st.finish_text(rs, t, true)
            {
                keep_invalid_editor(st, e, &mut out);
                refused = true;
            }
        } else if let Some(r) = editor_rect {
            // value list under the cell
            let list = choices(t, c);
            let mut picked = None;
            let current = st.editor.as_ref().map_or(0, |e| e.choice);
            let mut hover = None;
            let choice_id = Id::unique(("grid-choice", st.generation));
            let area = popup_near(ui.ctx(), egui::Area::new(choice_id), choice_id, r, 90.0).show(ui.ctx(), |ui| {
                Frame::menu(ui.style()).show(ui, |ui| {
                    ui.set_min_width(r.width().max(140.0));
                    // items span the full list width: a click right of the text also selects
                    ui.with_layout(Layout::top_down_justified(Align::Min), |ui| {
                        for (i, (label, v)) in list.iter().enumerate() {
                            let text = RichText::new(label).font(mono.clone()).color(if v.is_none() { p.gutter } else { p.text });
                            let resp = ui.selectable_label(i == current, text);
                            if resp.clicked() {
                                picked = Some(i);
                            }
                            if resp.hovered() {
                                hover = Some(i);
                            }
                        }
                    });
                });
            });
            popup_rects.push(area.response.rect);
            let outside = pressed && pointer.is_some_and(|pp| !area.response.rect.contains(pp) && !r.contains(pp));
            if let Some(i) = picked {
                st.finish_choice(rs, t, i);
            } else if outside && started {
                st.editor = None;
            } else if let Some(ed) = st.editor.as_mut() {
                ed.started = true;
                if let Some(h) = hover {
                    ed.choice = h;
                }
            }
        } else if started {
            // the row with the list scrolled out of view. An editor opened in this frame
            // (double-click, menu) has not been drawn yet — do not close it
            st.editor = None;
        }
    }
    // how many cells will receive the value
    if let (Some(r), Some(ed)) = (editor_rect, &st.editor)
        && ed.targets.len() > 1
    {
        let n = ed.targets.len();
        let painter = ui.ctx().layer_painter(egui::LayerId::new(Order::Foreground, Id::unique("grid-mass-badge")));
        let galley = painter.layout_no_wrap(t!("grid-mass-edit-badge", n = n), theme::ui_font(theme::text_size::CAPTION), p.on_accent);
        let size = galley.size() + vec2(10.0, 4.0);
        let rect = Rect::from_min_size(pos2(r.right() - size.x, r.top() - size.y - 2.0), size);
        painter.rect_filled(rect, 4.0, p.accent);
        painter.galley(rect.min + vec2(5.0, 2.0), galley, p.on_accent);
    }

    // ---- header: sorting, filters ----
    // they change the rows on screen — write the open editor first
    if header_cmd.as_ref().is_some_and(|c| !matches!(c, HeaderCmd::SelectColumn(_))) && !settle_editor(st, rs, target, &mut out) {
        header_cmd = None;
        refused = true;
    }
    if let Some(cmd) = header_cmd {
        st.active = true;
        match cmd {
            HeaderCmd::Filter(c, pos) => st.open_filter(rs, c, pos),
            HeaderCmd::ClearFilter(c) => {
                st.filters[c].clear();
                st.rebuild_order(rs);
            }
            HeaderCmd::ClearAll => st.clear_filters(rs),
            HeaderCmd::SelectColumn(c) => {
                if nrows > 0 {
                    st.sel = Some(Selection { col: c, rows: (0..nrows).collect(), anchor: 0, cursor: 0, whole: false });
                }
            }
            HeaderCmd::Sort(c, asc) => {
                st.sort = vec![(c, asc)];
                st.rebuild_order(rs);
            }
            HeaderCmd::Hide(c) => {
                st.hide_col(c, ncols);
            }
            HeaderCmd::Show(c) => st.show_col(c, ncols),
            HeaderCmd::ShowAll => st.show_all_cols(ncols),
            HeaderCmd::Move(c, before) => st.move_col(c, before, ncols),
        }
    }
    // and sorting on the server (reloading the data) must not discard what was typed
    if out.header_clicked.is_some() && !settle_editor(st, rs, target, &mut out) {
        out.header_clicked = None;
        refused = true;
    }
    if client_sort && let Some(c) = out.header_clicked {
        st.active = true;
        crate::gridops::next_sort(&mut st.sort, c, out.header_add);
        st.rebuild_order(rs);
    }
    if let Some(fp) = st.filter_popup.as_mut() {
        let col = fp.col;
        let id = Id::unique(("grid-filter", st.generation));
        let (changed, close, rect) = filter_popup(ui, &p, fp, &mut st.filters[col], &rs.columns[col], id);
        popup_rects.push(rect);
        let esc = ui.input(|i| i.key_pressed(Key::Escape));
        let outside = pressed && !fp.fresh && pointer.is_some_and(|pp| !rect.contains(pp));
        fp.fresh = false;
        if close || esc || outside {
            st.filter_popup = None;
        }
        if changed {
            st.rebuild_order(rs);
        }
    }
    // ---- go-to-column window: the corner icon opens and closes it
    if corner_clicked {
        if st.col_jump.open {
            st.col_jump.close(ui.ctx(), jump_id);
        } else {
            st.open_col_jump(None, false);
        }
    }
    let jump_btn = st.jump_btn.take();
    if st.col_jump.open {
        let info = |c: usize| match target {
            Some(t) => (t.is_key(c), t.col(c).map(|ci| ci.data_type.clone())),
            None => (key_cols.iter().any(|k| *k == rs.columns[c]), None),
        };
        let at = match jump_btn.filter(|_| st.jump_under_btn) {
            Some(b) => (b.right_bottom() + vec2(0.0, 2.0), Align2::RIGHT_TOP),
            // from the table area, not from the header corner: in the first frame of a new table the header is not drawn yet
            None => (pos2(out.area.left() + 2.0, out.area.top() + row_h() + 4.0), Align2::LEFT_TOP),
        };
        let res = col_jump::popup(ui, &p, jump_id, &mut st.col_jump, &rs.columns, at, &info);
        popup_rects.push(res.rect);
        // a click on the corner icon or the toolbar button closes the window itself when the button is released
        let toggles = |pp: Pos2| corner.contains(pp) || jump_btn.is_some_and(|b| b.contains(pp));
        if let Some(c) = res.jump {
            st.jump_to_column(c, now);
        } else if pressed && pointer.is_some_and(|pp| !res.rect.contains(pp) && !toggles(pp)) {
            st.col_jump.close(ui.ctx(), jump_id);
        }
    }
    if refused {
        st.sel = sel_before;
    }

    // Ctrl+C copies the selected cells, if focus is not in a text field
    if keys_free && st.active && st.sel.is_some() && ui.input(|i| i.events.iter().any(|e| matches!(e, Event::Copy))) {
        ui.ctx().copy_text(st.selection_text(rs));
    }
    // Ctrl+V (and "Paste" from the menu) — clipboard values into cells, starting from the selected one
    let pasted = ui.input(|i| i.events.iter().find_map(|e| if let Event::Paste(t) = e { Some(t.clone()) } else { None }));
    if let Some(text) = pasted.filter(|_| keys_free && st.active && st.sel.is_some() && st.editor.is_none()) {
        out.notify = Some(match editing {
            Editing::Yes(t) => match st.paste(rs, t, &text) {
                Ok(msg) => (msg, false),
                Err(e) => (e, true),
            },
            Editing::ReadOnly(reason) => (t!("grid-readonly", reason = reason.to_string()), false),
            Editing::No => (t!("grid-paste-not-here"), false),
        });
    }
    // selection summary — bottom left, on the bar under the rows (the same bar as the floating pager)
    if let Some(text) = st.selection_summary(rs) {
        summary_badge(ui, &p, out.area, st.bottom_space, &text);
    }
    // a click outside the table — the keys no longer belong to it
    if pressed
        && let Some(pp) = pointer
        && !out.area.contains(pp)
        && !popup_rects.iter().any(|r| r.contains(pp))
        && !find_rect.is_some_and(|r| r.contains(pp))
    {
        st.active = false;
    }
    out
}

/// Ctrl+B: go to the row referenced by the foreign-key value in the cell under the cursor.
fn follow_link(rs: &ResultSet, st: &GridState, out: &mut GridOutput) {
    let Some((ri, ci)) = st.sel.as_ref().map(|s| (s.cursor, s.col)) else { return };
    match st.links.iter().find(|l| !l.incoming && l.cols.contains(&ci)) {
        Some(l) => match st.goto_link(rs, l, ri) {
            Some(g) => out.goto = Some(g),
            None => out.notify = Some((t!("grid-fk-null"), false)),
        },
        None => out.notify = Some((t!("grid-fk-none", column = rs.columns[ci].clone()), false)),
    }
}

/// Link label: table and key columns — `orders (customer_id)`.
fn link_label(l: &Link) -> String {
    format!("{} ({})", l.table, l.other.join(", "))
}

/// Cell context menu (screen row `ri`, column `ci`) — shared by the table and record views.
/// Commands that change the table are returned and performed after drawing; copying, export,
/// the value window, and key navigation — immediately (via `out`).
#[allow(clippy::too_many_arguments)]
fn cell_menu(
    ui: &mut Ui,
    p: &Palette,
    st: &GridState,
    rs: &ResultSet,
    target: Option<&EditTarget>,
    deleted_rows: &BTreeSet<usize>,
    ri: usize,
    ci: usize,
    out: &mut GridOutput,
) -> Option<MenuCmd> {
    let mut menu = None;
    let di = st.data_row(ri);
    let value = st.shown_value(rs, di, ci).clone();
    let col_info = target.and_then(|t| t.col(ci));
    let writable = col_info.is_some_and(|c| c.writable());
    let sel_n = st.sel.as_ref().filter(|s| s.has_cell(ri, ci)).map_or(1, |s| s.rows.len());
    let item = |ui: &mut Ui, label: String, key: &str| ui.add(egui::Button::new(label).shortcut_text(key)).clicked();
    if let Some(c) = col_info.filter(|c| c.writable()) {
        let edit_label = if sel_n > 1 { t!("grid-menu-edit-cells", n = sel_n) } else { t!("grid-menu-edit") };
        if item(ui, edit_label, super::widgets::keys::EDIT) {
            menu = Some(MenuCmd::Edit(ri, ci));
        }
        if c.nullable && ui.button(t!("grid-menu-set-null")).clicked() {
            menu = Some(MenuCmd::SetNull(ri, ci));
        }
        if !st.edits.is_empty() && ui.button(t!("grid-menu-revert")).clicked() {
            menu = Some(MenuCmd::Revert(ri, ci));
        }
    }
    if target.is_some() {
        // the rows the item acts on: the selection, if the click was on it, otherwise this row
        let rows: Vec<usize> = match st.sel.as_ref().filter(|s| s.has_cell(ri, ci)) {
            Some(s) => s.rows.iter().map(|&r| st.data_row(r)).collect(),
            None => vec![di],
        };
        // row items — in a separate group after the cell items
        if writable {
            ui.separator();
        }
        if item(ui, t!("grid-menu-add-row"), super::widgets::keys::ADD_ROW) {
            menu = Some(MenuCmd::AddRow);
        }
        if item(ui, clone_rows_label(rows.len()), super::widgets::keys::CLONE_ROW) {
            menu = Some(MenuCmd::Clone(ri, ci));
        }
        let restore = rows.iter().all(|r| deleted_rows.contains(r));
        if ui.add(egui::Button::new(delete_rows_label(p, restore, rows.len())).shortcut_text(super::widgets::keys::DELETE)).clicked() {
            menu = Some(MenuCmd::Delete(ri, ci));
        }
    }
    ui.separator();
    let copy_label = if sel_n > 1 { t!("grid-menu-copy-values", n = sel_n) } else { t!("grid-menu-copy-value") };
    if item(ui, copy_label, super::widgets::keys::COPY) {
        menu = Some(MenuCmd::Copy(ri, ci));
    }
    ui.menu_button(t!("grid-menu-copy-as"), |ui| {
        for f in CopyFormat::ALL {
            if ui.button(f.label()).clicked() {
                menu = Some(MenuCmd::CopyAs(ri, ci, f));
                ui.close();
            }
        }
    });
    // copying without a command to the table — right here, and the menu closes by itself
    let copied = if ui.button(t!("grid-menu-copy-row")).clicked() {
        Some(st.row_text(rs, di))
    } else if ui.button(t!("grid-menu-copy-column-name")).clicked() {
        Some(rs.columns[ci].clone())
    } else if ui.button(t!("grid-menu-copy-all")).clicked() {
        Some(st.all_text(rs))
    } else {
        None
    };
    if let Some(text) = copied {
        ui.ctx().copy_text(text);
        ui.close();
    }
    if writable && item(ui, t!("grid-menu-paste"), super::widgets::keys::PASTE) {
        menu = Some(MenuCmd::Paste(ri, ci));
    }
    if ui.button(t!("grid-menu-export")).clicked() {
        out.export = true;
    }
    ui.separator();
    let shown = match value.as_deref() {
        None => "<null>".to_string(),
        Some(s) => format!("«{}»", sql_short(s, 30)),
    };
    if ui.button(t!("grid-menu-filter-by", value = shown.as_str())).clicked() {
        menu = Some(MenuCmd::FilterBy(ci, value.clone()));
    }
    if let Some(v) = value.as_deref().map(str::trim).filter(|v| !v.is_empty() && v.len() <= 500 && !v.contains('\n'))
        && ui.button(t!("grid-menu-find-in-db", value = shown.as_str())).on_hover_text(t!("grid-menu-find-in-db-tip")).clicked()
    {
        out.find_value = Some(v.to_string());
        ui.close();
    }
    let open_label = if writable && !deleted_rows.contains(&di) { t!("grid-menu-edit-value") } else { t!("grid-menu-show-value") };
    if item(ui, open_label, super::widgets::keys::OPEN_VALUE) {
        menu = Some(MenuCmd::Open(ri, ci));
    }
    // linked rows by foreign keys
    let outgoing: Vec<&Link> = st.links.iter().filter(|l| !l.incoming && l.cols.contains(&ci)).collect();
    let incoming: Vec<&Link> = st.links.iter().filter(|l| l.incoming).collect();
    if !outgoing.is_empty() || !incoming.is_empty() {
        ui.separator();
    }
    for (k, l) in outgoing.iter().enumerate() {
        let goto = st.goto_link(rs, l, ri);
        let label = t!("grid-menu-goto-ref", table = link_label(l));
        let resp = ui.add_enabled(goto.is_some(), egui::Button::new(label).shortcut_text(if k == 0 { super::widgets::keys::FOLLOW_KEY } else { "" }));
        if resp.on_disabled_hover_text(t!("grid-fk-null")).clicked() {
            out.goto = goto;
            ui.close();
        }
    }
    if !incoming.is_empty() {
        ui.menu_button(t!("grid-menu-referencing"), |ui| {
            for l in &incoming {
                let goto = st.goto_link(rs, l, ri);
                if ui.add_enabled(goto.is_some(), egui::Button::new(link_label(l))).clicked() {
                    out.goto = goto;
                    ui.close();
                }
            }
        });
    }
    ui.separator();
    let transpose_label = if st.transposed { t!("grid-menu-table-view") } else { t!("grid-menu-record-view") };
    if ui.button(transpose_label).clicked() {
        menu = Some(MenuCmd::Transpose);
    }
    if menu.is_some() || out.export {
        ui.close();
    }
    menu
}

/// Selection summary in the table corner: on the bar under the rows, left of the floating pager
/// (if it does not fit — truncated with an ellipsis, in full — in the tooltip).
fn summary_badge(ui: &Ui, p: &Palette, area: Rect, bottom_space: f32, text: &str) {
    let font = theme::ui_font(theme::text_size::COMPACT);
    // the pager sits in the middle of the bar and is about 340 px wide
    let room = if bottom_space > 0.0 { area.center().x - 180.0 - area.left() } else { area.width() } - 36.0;
    if room < 80.0 {
        return;
    }
    let mut job = LayoutJob::simple_singleline(text.to_string(), font, p.text);
    job.wrap = egui::text::TextWrapping { max_width: room, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    let size = galley.size() + vec2(16.0, 8.0);
    let rect = Rect::from_min_size(pos2(area.left() + 10.0, area.bottom() - 12.0 - size.y), size);
    let layer = egui::LayerId::new(Order::Middle, Id::unique("grid-summary"));
    let painter = ui.ctx().layer_painter(layer).with_clip_rect(area);
    painter.rect_filled(rect, 6.0, p.editor);
    painter.rect_stroke(rect, 6.0, Stroke::new(1.0, p.input_border), egui::StrokeKind::Inside);
    painter.galley(rect.min + vec2(8.0, 4.0), galley, p.text);
    if ui.rect_contains_pointer(rect) {
        egui::Tooltip::always_open(ui.ctx().clone(), ui.layer_id(), Id::unique("grid-summary-tip"), egui::PopupAnchor::Pointer).show(|ui| {
            ui.label(text);
        });
    }
}

/// Where the table reports cell clicks to (they are handled after drawing).
struct CellIo<'a> {
    click: &'a mut Option<(usize, usize)>,
    drag_over: &'a mut Option<(usize, usize)>,
    sec_click: &'a mut Option<(usize, usize)>,
    dbl: &'a mut Option<(usize, usize)>,
    menu: &'a mut Option<MenuCmd>,
}

/// Record view: fields as rows (names pinned on the left), records as columns (numbers pinned on top).
/// Only the visible part is drawn manually: there can be thousands of records, and TableBuilder draws all columns.
/// Editing values — in the value window (Enter, double-click).
#[allow(clippy::too_many_arguments)]
fn transposed_body(
    ui: &mut Ui,
    p: &Palette,
    rs: &ResultSet,
    st: &mut GridState,
    target: Option<&EditTarget>,
    key_cols: &[String],
    pressed: bool,
    primary_down: bool,
    io: &mut CellIo,
    out: &mut GridOutput,
) {
    let cols = st.visible_cols(rs.columns.len());
    let nrec = st.order.len();
    let rh = row_h();
    let head_h = rh + 2.0;
    let mono = theme::mono(theme::text_size::BODY);
    let small = theme::mono(theme::text_size::COMPACT);
    let line = Stroke::new(1.0, p.grid_line);
    let name_w = cols.iter().map(|&c| est_width(&rs.columns[c]) + 18.0).fold(110.0f32, f32::max).min(280.0);
    let rec_w = cols.iter().filter_map(|&c| st.widths.get(c).copied()).fold(0.0f32, f32::max).clamp(160.0, 340.0);
    let total = vec2(name_w + nrec as f32 * rec_w, head_h + cols.len() as f32 * rh + st.bottom_space);
    let deleted_rows = st.deleted.clone();
    let mods = ui.input(|i| i.modifiers);
    let pointer = ui.input(|i| i.pointer.interact_pos());
    egui::Frame::new().fill(p.editor).show(ui, |ui| {
        ScrollArea::both().id_salt(("grid-t", st.generation)).auto_shrink([false, false]).show_viewport(ui, |ui, vp| {
            let (rect, resp) = ui.allocate_exact_size(total, Sense::click_and_drag());
            let origin = rect.min;
            let clip = ui.clip_rect();
            let painter = ui.painter().clone();
            let range = |from: f32, to: f32, start: f32, step: f32, n: usize| {
                let a = ((from - start) / step).floor().max(0.0) as usize;
                let b = (((to - start) / step).ceil().max(0.0) as usize).min(n);
                a.min(b)..b
            };
            let recs = range(vp.left(), vp.right(), name_w, rec_w, nrec);
            let fields = range(vp.top(), vp.bottom(), head_h, rh, cols.len());
            let cell_rect =
                |ri: usize, fi: usize| Rect::from_min_size(origin + vec2(name_w + ri as f32 * rec_w, head_h + fi as f32 * rh), vec2(rec_w, rh));
            // the cursor went past the edge (arrows, go-to-column) — scroll to it, not under the pinned edges
            if st.scroll_to.is_some() || st.hscroll_col.is_some() {
                if let Some((cursor, col)) = st.sel.as_ref().map(|s| (s.cursor, s.col))
                    && let Some(fi) = cols.iter().position(|&c| c == col)
                    && cursor < nrec
                {
                    let r = cell_rect(cursor, fi);
                    ui.scroll_to_rect(Rect::from_min_max(r.min - vec2(name_w, head_h), r.max + vec2(0.0, st.bottom_space.min(rh * 2.0))), None);
                }
                st.scroll_to = None;
                st.hscroll_col = None;
            }
            for ri in recs.clone() {
                let di = st.data_row(ri);
                let row_sel = st.sel.as_ref().is_some_and(|s| s.rows.contains(&ri));
                let deleted = deleted_rows.contains(&di);
                let new = st.is_new(di);
                for fi in fields.clone() {
                    let ci = cols[fi];
                    let r = cell_rect(ri, fi);
                    let in_sel = row_sel && st.sel.as_ref().is_some_and(|s| s.whole || s.col == ci);
                    let edited = !deleted && st.edits.contains_key(&(di, ci));
                    let hit = st.hits.as_ref().is_some_and(|h| h.set.contains(&(ri, ci)));
                    let bg = if in_sel {
                        p.cell_sel
                    } else if hit {
                        p.find_match
                    } else if deleted {
                        p.cell_deleted
                    } else if edited || new {
                        p.cell_changed
                    } else if row_sel {
                        p.row_sel
                    } else {
                        p.editor
                    };
                    painter.rect_filled(r, 0.0, bg);
                    painter.vline(r.right() - 0.5, r.y_range(), line);
                    painter.hline(r.x_range(), r.bottom() - 0.5, line);
                    if edited && !new {
                        painter.rect_filled(Rect::from_min_size(r.min, vec2(2.0, r.height() - 1.0)), 0.0, p.green);
                    }
                    let value = st.shown_value(rs, di, ci);
                    let (text, color) = match value {
                        _ if new && !edited => (new_cell_text(target.and_then(|t| t.col(ci))), p.gutter),
                        None => ("<null>".to_string(), p.gutter),
                        Some(s) => (one_line(s), p.ident),
                    };
                    let tclip = r.shrink2(vec2(7.0, 0.0)).intersect(clip);
                    let numeric = st.numeric.get(ci).copied().unwrap_or(false) && value.is_some();
                    let (at, align) = if numeric {
                        (pos2(tclip.right(), r.center().y), Align2::RIGHT_CENTER)
                    } else {
                        (pos2(tclip.left(), r.center().y), Align2::LEFT_CENTER)
                    };
                    let shown = painter.with_clip_rect(tclip).text(at, align, text, mono.clone(), if deleted { p.weak } else { color });
                    if deleted {
                        painter.with_clip_rect(tclip).hline(shown.x_range(), r.center().y, Stroke::new(1.0, p.weak));
                    }
                }
            }
            // record numbers — pinned on top
            let head_y = clip.top();
            for ri in recs {
                let di = st.data_row(ri);
                let x = cell_rect(ri, 0).left();
                let r = Rect::from_min_size(pos2(x, head_y), vec2(rec_w, head_h));
                let sel = st.sel.as_ref().filter(|s| s.rows.contains(&ri));
                let bg = match sel {
                    Some(s) if s.whole => p.cell_sel,
                    Some(_) => p.row_sel,
                    None => p.grid_header,
                };
                painter.rect_filled(r, 0.0, bg);
                if deleted_rows.contains(&di) || st.is_new(di) || st.edits.keys().any(|k| k.0 == di) {
                    let mark = if deleted_rows.contains(&di) { p.red } else { p.green };
                    painter.rect_filled(Rect::from_min_size(r.min, vec2(r.width(), 3.0)), 0.0, mark);
                }
                painter.vline(r.right() - 0.5, r.y_range(), line);
                painter.hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1.0, p.border));
                painter.text(pos2(r.left() + 7.0, r.center().y), Align2::LEFT_CENTER, (ri + 1).to_string(), small.clone(), p.gutter);
            }
            // field names — pinned on the left
            let name_x = clip.left();
            for fi in fields {
                let ci = cols[fi];
                let r = Rect::from_min_size(pos2(name_x, cell_rect(0, fi).top()), vec2(name_w, rh));
                let sel_col = st.sel.as_ref().is_some_and(|s| !s.whole && s.col == ci);
                painter.rect_filled(r, 0.0, if sel_col { p.row_sel } else { p.grid_header });
                painter.vline(r.right() - 0.5, r.y_range(), Stroke::new(1.0, p.border));
                painter.hline(r.x_range(), r.bottom() - 0.5, line);
                let is_key = match target {
                    Some(t) => t.is_key(ci),
                    None => key_cols.iter().any(|k| *k == rs.columns[ci]),
                };
                let left = if is_key {
                    let ir = Rect::from_min_size(pos2(r.left() + 6.0, r.center().y - 7.0), vec2(14.0, 14.0));
                    icons::paint(&painter, ir, Icon::Key, p.orange);
                    ir.right() + 5.0
                } else {
                    r.left() + 7.0
                };
                let tclip = Rect::from_min_max(pos2(left, r.top()), pos2(r.right() - 4.0, r.bottom())).intersect(clip);
                painter.with_clip_rect(tclip).text(pos2(left, r.center().y), Align2::LEFT_CENTER, &rs.columns[ci], mono.clone(), p.text);
            }
            let corner = Rect::from_min_size(clip.min, vec2(name_w, head_h));
            painter.rect_filled(corner, 0.0, p.grid_header);
            painter.vline(corner.right() - 0.5, corner.y_range(), Stroke::new(1.0, p.border));
            painter.hline(corner.x_range(), corner.bottom() - 0.5, Stroke::new(1.0, p.border));
            // what is under the pointer: a cell, a record number (the whole record), or nothing
            let cell_at = |pp: Pos2| -> Option<(usize, usize)> {
                if !clip.contains(pp) || pp.x < clip.left() + name_w || pp.y < clip.top() + head_h {
                    return None;
                }
                let c = pp - origin;
                let (ri, fi) = (((c.x - name_w) / rec_w).floor(), ((c.y - head_h) / rh).floor());
                (ri >= 0.0 && fi >= 0.0 && (ri as usize) < nrec && (fi as usize) < cols.len()).then(|| (ri as usize, cols[fi as usize]))
            };
            let record_at = |pp: Pos2| -> Option<usize> {
                let on_head = clip.contains(pp) && pp.y < clip.top() + head_h && pp.x >= clip.left() + name_w;
                let ri = ((pp.x - origin.x - name_w) / rec_w).floor();
                (on_head && ri >= 0.0 && (ri as usize) < nrec).then_some(ri as usize)
            };
            if let Some(pp) = pointer {
                if pressed && resp.hovered() {
                    if let Some(cell) = cell_at(pp) {
                        *io.click = Some(cell);
                    } else if let Some(ri) = record_at(pp) {
                        // a record number — the whole record, like a row number in the normal view
                        st.active = true;
                        let col = st.sel.as_ref().map_or(cols.first().copied().unwrap_or(0), |s| s.col);
                        match st.sel.as_mut() {
                            Some(s) if mods.shift => {
                                s.whole = true;
                                s.extend_to(ri);
                            }
                            Some(s) if mods.command && s.whole => s.toggle(ri),
                            _ => st.sel = Some(Selection::row(ri, col)),
                        }
                    }
                }
                if st.dragging && primary_down && resp.contains_pointer() {
                    *io.drag_over = cell_at(pp);
                }
                if resp.secondary_clicked() {
                    st.menu_cell = cell_at(pp);
                    *io.sec_click = st.menu_cell;
                }
                if resp.double_clicked() {
                    *io.dbl = cell_at(pp);
                }
            }
            resp.context_menu(|ui| match st.menu_cell {
                Some((ri, ci)) if ri < nrec => {
                    if let Some(cmd) = cell_menu(ui, p, st, rs, target, &deleted_rows, ri, ci, out) {
                        *io.menu = Some(cmd);
                    }
                }
                _ => ui.close(),
            });
        });
    });
}

/// Row count with the word in the right form: "1 row", "5 rows" (plural forms depend on the locale).
pub fn rows_count(n: usize) -> String {
    t!("rows-count", n = n)
}

/// Presses of the search buttons above the table.
#[derive(Clone, Copy)]
pub struct SearchButtons {
    find: bool,
    jump: bool,
    jump_rect: Rect,
    transpose: bool,
}

/// Buttons above the table: find in the data (Ctrl+F) and go to a column by name (Ctrl+G) — so they are
/// discoverable without hotkeys. For a right-to-left toolbar: find sits left of go-to.
/// `st` is the result table (`None` — buttons disabled); pass the presses to [`GridState::on_search_buttons`].
pub fn search_buttons(ui: &mut Ui, st: Option<&GridState>) -> SearchButtons {
    let p = pal(ui.ctx());
    let on = |open: bool| open.then_some(p.accent);
    let transposed = st.is_some_and(|s| s.transposed);
    let tip = if transposed { t!("grid-table-view-tip") } else { t!("grid-record-view-tip") };
    let transpose = icons::button_ex(ui, Icon::Transpose, st.is_some(), on(transposed), &tip);
    let jump = icons::button_ex(ui, Icon::GotoColumn, st.is_some(), on(st.is_some_and(|s| s.col_jump.open)), &t!("grid-goto-column-tip"));
    let find = icons::button_ex(ui, Icon::Search, st.is_some(), on(st.is_some_and(|s| s.find.open)), &t!("grid-find-tip"));
    SearchButtons { find: find.clicked(), jump: jump.clicked(), jump_rect: jump.rect, transpose: transpose.clicked() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rs() -> ResultSet {
        ResultSet {
            columns: vec!["id".into(), "name".into()],
            rows: vec![vec![Some("10".into()), Some("b,\"x\"".into())], vec![Some("9".into()), None], vec![Some("100".into()), Some("a".into())]],
            ..Default::default()
        }
    }

    #[test]
    fn numeric_sort_and_nulls() {
        let r = rs();
        let mut st = GridState::new(&r);
        assert_eq!(st.numeric, vec![true, false]);
        st.sort = vec![(0, true)];
        st.rebuild_order(&r);
        assert_eq!(st.order, vec![1, 0, 2]); // 9, 10, 100 — as numbers, not strings
        st.sort = vec![(1, true)];
        st.rebuild_order(&r);
        assert_eq!(st.order[0], 1); // NULL first
    }

    #[test]
    fn filter_values_sort_by_count_in_cycle() {
        let r = ResultSet {
            columns: vec!["city".into()],
            rows: [Some("b"), Some("a"), Some("b"), Some("c"), None, Some("b"), Some("a")].map(|v| vec![v.map(String::from)]).to_vec(),
            ..Default::default()
        };
        let mut st = GridState::new(&r);
        st.open_filter(&r, 0, Pos2::ZERO);
        let fp = st.filter_popup.as_mut().unwrap();
        let order = |fp: &FilterPopup| fp.values.iter().map(|(v, n)| (v.as_deref().unwrap_or("<null>").to_string(), *n)).collect::<Vec<_>>();
        let by_value = vec![("<null>".to_string(), 1), ("a".into(), 2), ("b".into(), 3), ("c".into(), 1)];
        assert_eq!(order(fp), by_value);
        fp.cycle_count_sort();
        // frequent first, on ties — by value (NULL before the rest)
        assert_eq!(order(fp), vec![("b".to_string(), 3), ("a".into(), 2), ("<null>".into(), 1), ("c".into(), 1)]);
        fp.cycle_count_sort();
        assert_eq!(order(fp), vec![("<null>".to_string(), 1), ("c".into(), 1), ("a".into(), 2), ("b".into(), 3)]);
        fp.cycle_count_sort();
        assert_eq!((fp.by_count, order(fp)), (None, by_value));
        // search gives numbers in the current order
        fp.cycle_count_sort();
        fp.search = "B".into();
        assert_eq!(fp.matching(), vec![0]);
    }

    /// Column width from the real table font: a long value (a time with microseconds) is fully visible.
    #[test]
    fn column_width_fits_values_in_table_font() {
        let _scale = theme::TEST_SCALE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let long = "2025-02-07 09:17:00.123456";
        let r = ResultSet {
            columns: vec!["id".into(), "created_at".into()],
            rows: (0..30).map(|i| vec![Some(i.to_string()), Some(long.replace("07", &format!("{:02}", i % 28 + 1)))]).collect(),
            ..Default::default()
        };
        let mut st = GridState::new(&r);
        let ctx = egui::Context::default();
        for _ in 0..2 {
            ctx.run_ui(egui::RawInput::default(), |ui| {
                show(ui, &r, &mut st, true, &[], Editing::No);
            })
            .drop_without_applying_deltas();
        }
        let text = ctx.fonts_mut(|f| f.layout_no_wrap(long.into(), theme::mono(theme::text_size::BODY), Color32::WHITE).size().x);
        // cell text starts 7 px from the edge, the same gap is needed on the right
        assert!(st.widths[1] >= text + 14.0, "width {} for text {text}", st.widths[1]);
        assert!(st.widths[1] <= text + 30.0, "no extra room: width {} for text {text}", st.widths[1]);
    }

    #[test]
    fn local_filters_and_sort() {
        let r = rs();
        let mut st = GridState::new(&r);
        st.filters[1] = HashSet::from([None, Some("a".into())]);
        st.sort = vec![(0, false)];
        st.rebuild_order(&r);
        assert_eq!(st.order, vec![2, 1], "the row with \"b\" is hidden, the rest by descending id");
        assert!(st.is_filtered());
        // values for the filter window are computed without that column's own filter
        st.open_filter(&r, 1, Pos2::ZERO);
        assert_eq!(st.filter_popup.as_ref().unwrap().values.len(), 3);
        st.clear_filters(&r);
        assert_eq!(st.visible_rows(), 3);
    }

    #[test]
    fn edits_undo_and_commit() {
        let r = rs();
        let mut st = GridState::new(&r);
        st.apply_value(&r, 0, &[1, 2], Some("7".into()));
        assert_eq!(st.edit_count(), 2);
        assert_eq!(st.changed_rows(), 2);
        // restored the original value — the edit disappears
        st.apply_value(&r, 0, &[1], Some("9".into()));
        assert_eq!(st.edit_count(), 1);
        assert!(st.undo_last());
        assert_eq!(st.edits().get(&(1, 0)), Some(&Some("7".into())));
        let mut saved = r.clone();
        st.commit_done(&mut saved, |_, _| {});
        assert!(!st.is_dirty());
        assert_eq!(saved.rows[1][0].as_deref(), Some("7"));
        assert_eq!(saved.rows[2][0].as_deref(), Some("7"));
        assert_eq!(saved.rows[0][0].as_deref(), Some("10"));
    }

    #[test]
    fn commit_removes_exactly_the_deleted_rows_and_keeps_the_view() {
        let r = ResultSet {
            columns: vec!["id".into(), "name".into()],
            rows: (1..=6).map(|i| vec![Some(i.to_string()), Some(if i % 2 == 1 { "a" } else { "b" }.into())]).collect(),
            total_rows: Some(6),
            ..Default::default()
        };
        let mut st = GridState::new(&r);
        st.test_view(&r, Some((1, vec![Some("a".into())])), Some((0, false)));
        assert_eq!(st.order, vec![4, 2, 0], "id 5, 3, 1");
        st.apply_value(&r, 1, &[2], Some("правка удаляемой".into()));
        st.toggle_delete(&[2]);
        st.apply_value(&r, 1, &[4], Some("введено".into()));
        st.apply_value(&r, 1, &[2], Some("после отметки".into()));
        assert_eq!(st.edits().get(&(2, 1)), Some(&Some("правка удаляемой".into())), "a delete-marked row does not change");
        assert_eq!((st.edit_count(), st.changed_rows(), st.delete_count()), (1, 1, 1), "an edit of a delete-marked row does not count");
        assert_eq!(st.rows_to_reread(), vec![4]);

        let mut saved = r.clone();
        // re-read values arrive by pre-deletion indexes
        let (removed, _) = st.commit_done(&mut saved, |rs, _| rs.rows[4][1] = Some("из базы".into()));
        assert_eq!(removed, 1);
        let ids: Vec<&str> = saved.rows.iter().map(|r| r[0].as_deref().unwrap()).collect();
        assert_eq!(ids, vec!["1", "2", "4", "5", "6"], "exactly row id 3 is gone");
        assert_eq!(saved.rows[3][1].as_deref(), Some("из базы"), "the re-read value landed in row id 5, not in its neighbour");
        assert_eq!(saved.total_rows, Some(5));
        assert!(!st.is_dirty());
        // filter and sorting remain, the display order is recomputed for the new indexes
        assert_eq!(st.order, vec![3, 0], "id 5, 1");
        assert_eq!(st.sort, vec![(0, false)]);
        assert!(st.is_filtered());
        assert_eq!(st.rows_len, saved.rows.len(), "show() will not reset the view via prepare()");
    }

    #[test]
    fn delete_key_marks_rows_and_ctrl_z_brings_them_back() {
        let mut h = Harness::new();
        h.click(h.cell(1, 1), Modifiers::NONE);
        h.click(h.cell(3, 1), Modifiers::SHIFT);
        h.key(Key::Delete, Modifiers::NONE);
        assert_eq!(h.st.deleted().iter().copied().collect::<Vec<_>>(), vec![1, 2, 3]);
        assert!(h.st.is_dirty());
        let sql = h.target.batch(&h.rs, h.st.edits(), h.st.deleted(), &[]);
        assert_eq!(sql.len(), 3);
        assert_eq!(
            sql[0],
            "DELETE FROM books.books\nWHERE id = 101 AND (concat(title) COLLATE \"C\") = ('Книга 1'::text COLLATE \"C\") AND price = 99.00 AND in_stock = FALSE"
        );
        assert!(sql.iter().all(|s| s.starts_with("DELETE FROM books.books\nWHERE id = 10")), "{sql:?}");

        // all selected are already marked — Delete clears the mark; Ctrl+Z steps back
        h.key(Key::Delete, Modifiers::NONE);
        assert!(h.st.deleted().is_empty() && !h.st.is_dirty());
        h.key(Key::Z, Modifiers::COMMAND);
        assert_eq!(h.st.delete_count(), 3);
        h.key(Key::Z, Modifiers::COMMAND);
        assert_eq!(h.st.delete_count(), 0);
        let out = h.key(Key::Z, Modifiers::COMMAND);
        assert!(out.notify.is_some_and(|(m, _)| m.contains("Нечего")));

        // a marked row cannot be changed by typing, Enter, or space on a boolean cell
        h.click(h.cell(2, 1), Modifiers::NONE);
        h.key(Key::Delete, Modifiers::NONE);
        let out = h.key(Key::Enter, Modifiers::NONE);
        assert!(out.notify.is_some_and(|(m, _)| m.contains("помечена на удаление")));
        assert!(h.st.editor.is_none());
        h.frame(vec![Event::Text("x".into())], Modifiers::NONE);
        assert!(h.st.editor.is_none());
        h.double_click(h.cell(2, 1));
        assert!(h.st.editor.is_none(), "a double-click does not open the editor either");
        h.click(h.cell(2, 3), Modifiers::NONE);
        h.key(Key::Space, Modifiers::NONE);
        assert!(h.st.edits().is_empty());
        // a selection spanning a marked and a normal row: space changes only the normal one
        h.click(h.cell(2, 3), Modifiers::NONE);
        h.click(h.cell(3, 3), Modifiers::SHIFT);
        h.key(Key::Space, Modifiers::NONE);
        assert_eq!(h.st.edits().keys().copied().collect::<Vec<_>>(), vec![(3, 3)]);
        // the row can be un-marked and edited again
        h.click(h.cell(2, 1), Modifiers::NONE);
        h.key(Key::Delete, Modifiers::NONE);
        assert_eq!(h.st.delete_count(), 0);
        h.key(Key::Enter, Modifiers::NONE);
        assert!(h.st.editor.is_some());
    }

    #[test]
    fn sorted_view_deletes_the_rows_shown_not_their_positions() {
        let mut h = Harness::new();
        // by descending id: on screen 104, 103, 102…
        h.st.test_view(&h.rs, None, Some((0, false)));
        h.click(h.cell(0, 1), Modifiers::NONE);
        h.click(h.cell(1, 1), Modifiers::SHIFT);
        h.key(Key::Delete, Modifiers::NONE);
        assert_eq!(h.st.deleted().iter().copied().collect::<Vec<_>>(), vec![3, 4], "data rows id 103 and 104");
        let sql = h.target.batch(&h.rs, h.st.edits(), h.st.deleted(), &[]).join("\n");
        assert!(sql.contains("id = 103") && sql.contains("id = 104") && !sql.contains("id = 100"), "{sql}");
    }

    #[test]
    fn nothing_changes_while_saving() {
        let mut h = Harness::new();
        h.click(h.cell(1, 1), Modifiers::NONE);
        h.key(Key::Delete, Modifiers::NONE);
        h.st.set_committing(true);
        for (key, mods) in [(Key::Delete, Modifiers::NONE), (Key::Z, Modifiers::COMMAND), (Key::Enter, Modifiers::NONE), (Key::F2, Modifiers::NONE)] {
            let out = h.key(key, mods);
            assert!(out.notify.is_some_and(|(m, _)| m.contains("записываются")), "{key:?}");
        }
        h.click(h.cell(3, 3), Modifiers::NONE);
        h.key(Key::Space, Modifiers::NONE);
        h.double_click(h.cell(3, 1));
        assert!(h.st.editor.is_none() && h.st.edits().is_empty());
        assert_eq!(h.st.deleted().iter().copied().collect::<Vec<_>>(), vec![1], "marks do not change while writing");
    }

    /// Carelessness with a filter: Ctrl+A and Shift+click in a filtered grid take only visible
    /// rows — rows hidden by the filter are neither changed nor deleted, even after the filter is later removed.
    #[test]
    fn filtered_view_never_touches_hidden_rows() {
        let mut h = Harness::new();
        // in stock (in_stock = t) — data rows 0, 2, 4 (id 100, 102, 104)
        h.st.test_view(&h.rs, Some((3, vec![Some("t".into())])), None);
        h.frame(vec![], Modifiers::NONE);
        assert_eq!(h.st.visible_rows(), 3);
        h.click(h.cell(0, 2), Modifiers::NONE);
        h.key(Key::A, Modifiers::COMMAND);
        h.frame(vec![Event::Text("5".into())], Modifiers::NONE);
        h.frame(vec![], Modifiers::NONE);
        h.key(Key::Enter, Modifiers::NONE);
        assert_eq!(h.st.edits().keys().copied().collect::<Vec<_>>(), vec![(0, 2), (2, 2), (4, 2)], "Ctrl+A — visible rows only");
        h.key(Key::Z, Modifiers::COMMAND);
        assert!(!h.st.is_dirty());

        // Shift+click from the first to the last visible row, then Delete
        h.click(h.cell(0, 1), Modifiers::NONE);
        h.click(h.cell(2, 1), Modifiers::SHIFT);
        h.key(Key::Delete, Modifiers::NONE);
        assert_eq!(h.st.deleted().iter().copied().collect::<Vec<_>>(), vec![0, 2, 4]);
        // filter removed — hidden rows are still untouched, the SQL has only the visible rows' keys
        h.st.clear_filters(&h.rs);
        h.frame(vec![], Modifiers::NONE);
        let sql = h.target.batch(&h.rs, h.st.edits(), h.st.deleted(), &[]).join("\n");
        for id in ["100", "102", "104"] {
            assert!(sql.contains(&format!("WHERE id = {id} ")), "{sql}");
        }
        assert!(!sql.contains("id = 101") && !sql.contains("id = 103"), "{sql}");
    }

    /// Sorting between edits: each edit stays with its data row, not with the screen position.
    #[test]
    fn sorting_between_edits_keeps_each_edit_on_its_row() {
        let mut h = Harness::new();
        let type_in = |h: &mut Harness, row: usize, col: usize, text: &str| {
            h.click(h.cell(row, col), Modifiers::NONE);
            h.frame(vec![Event::Text(text.into())], Modifiers::NONE);
            h.frame(vec![], Modifiers::NONE);
            h.key(Key::Enter, Modifiers::NONE);
        };
        type_in(&mut h, 1, 2, "1"); // id 101
        h.st.test_view(&h.rs, None, Some((0, false))); // 104, 103, 102, 101, 100
        h.frame(vec![], Modifiers::NONE);
        type_in(&mut h, 1, 2, "2"); // second screen row — now id 103
        // sort by the edited column and edit the second screen row again
        h.st.test_view(&h.rs, None, Some((2, true)));
        h.frame(vec![], Modifiers::NONE);
        let shown = h.st.data_row(1);
        type_in(&mut h, 1, 1, "по цене");
        let mut want = BTreeMap::new();
        want.insert((1, 2), Some("1".to_string()));
        want.insert((3, 2), Some("2".to_string()));
        want.insert((shown, 1), Some("по цене".to_string()));
        assert_eq!(h.st.edits(), &want);
        let sql = h.target.statements(&h.rs, h.st.edits());
        let of = |id: usize| sql.iter().find(|s| s.contains(&format!("WHERE id = {id} "))).cloned().unwrap_or_default();
        assert!(of(101).contains("price = 1\n") && of(103).contains("price = 2\n"), "{sql:#?}");
        assert!(of(100 + shown).contains("title = 'по цене'"), "{sql:#?}");
        assert_eq!(sql.len(), if shown == 1 || shown == 3 { 2 } else { 3 }, "{sql:#?}");
    }

    /// Group edit over a selection containing a delete-marked row: its value
    /// does not change, DELETE looks up the original values, and Ctrl+Z restores exactly the previous state.
    #[test]
    fn mass_edit_over_a_row_marked_for_deletion() {
        let mut h = Harness::new();
        h.click(h.cell(1, 1), Modifiers::NONE);
        h.key(Key::Delete, Modifiers::NONE);
        h.click(h.cell(0, 2), Modifiers::NONE);
        h.click(h.cell(2, 2), Modifiers::SHIFT);
        h.frame(vec![Event::Text("7".into())], Modifiers::NONE);
        h.frame(vec![], Modifiers::NONE);
        h.key(Key::Enter, Modifiers::NONE);
        assert_eq!(h.st.edits().keys().copied().collect::<Vec<_>>(), vec![(0, 2), (2, 2)]);
        let sql = h.target.batch(&h.rs, h.st.edits(), h.st.deleted(), &[]);
        assert_eq!(sql.len(), 3, "{sql:?}");
        assert!(sql[2].starts_with("DELETE FROM books.books\nWHERE id = 101 ") && sql[2].contains("price = 99.00"), "{}", sql[2]);
        h.key(Key::Z, Modifiers::COMMAND);
        assert!(h.st.edits().is_empty());
        assert_eq!(h.st.deleted().iter().copied().collect::<Vec<_>>(), vec![1], "the delete mark is a separate undo step");
        h.key(Key::Z, Modifiers::COMMAND);
        assert!(!h.st.is_dirty());
    }

    /// Driving real mouse and keyboard events through the table in a windowless egui.
    struct Harness {
        ctx: egui::Context,
        t: f64,
        rs: ResultSet,
        st: GridState,
        target: EditTarget,
        /// Panel above the table, as above it in the window: an input field (instead of the SQL editor) and search buttons
        bar: Option<String>,
        last_bar: Option<SearchButtons>,
        /// What was drawn in the last frame, in order
        shapes: Vec<egui::epaint::ClippedShape>,
        /// cell coordinates depend on the global font scale — do not let other tests change it
        _scale: std::sync::MutexGuard<'static, ()>,
    }

    /// Input field in the stand's panel
    const BAR_EDIT: &str = "test-editor";

    impl Harness {
        fn new() -> Self {
            let scale = theme::TEST_SCALE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let cols = vec![
                crate::db::ColumnInfo {
                    name: "id".into(),
                    data_type: "integer".into(),
                    nullable: false,
                    default: None,
                    primary_key: true,
                    enum_values: vec![],
                    generated: Default::default(),
                },
                crate::db::ColumnInfo {
                    name: "title".into(),
                    data_type: "text".into(),
                    nullable: true,
                    default: None,
                    primary_key: false,
                    enum_values: vec![],
                    generated: Default::default(),
                },
                crate::db::ColumnInfo {
                    name: "price".into(),
                    data_type: "numeric(10,2)".into(),
                    nullable: true,
                    default: None,
                    primary_key: false,
                    enum_values: vec![],
                    generated: Default::default(),
                },
                crate::db::ColumnInfo {
                    name: "in_stock".into(),
                    data_type: "boolean".into(),
                    nullable: false,
                    default: None,
                    primary_key: false,
                    enum_values: vec![],
                    generated: Default::default(),
                },
            ];
            let rs = ResultSet {
                sql: "select * from books.books".into(),
                columns: vec!["id".into(), "title".into(), "price".into(), "in_stock".into()],
                rows: (0..5)
                    .map(|i| {
                        vec![
                            Some(format!("{}", 100 + i)),
                            Some(format!("Книга {i}")),
                            Some("99.00".into()),
                            Some(if i % 2 == 0 { "t" } else { "f" }.into()),
                        ]
                    })
                    .collect(),
                ..Default::default()
            };
            drop(scale);
            Self::with(cols, rs)
        }

        /// Stand with an arbitrary PostgreSQL table (schema books); the first column is the key.
        fn with(cols: Vec<crate::db::ColumnInfo>, rs: ResultSet) -> Self {
            let scale = theme::TEST_SCALE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let q = edit::parse_source(&rs.sql, crate::sql::Dialect::Postgres).unwrap();
            let target = EditTarget::build(crate::sql::Dialect::Postgres, "books", &q, &rs.columns, &cols).unwrap();
            let st = GridState::new(&rs);
            let mut h = Self { ctx: egui::Context::default(), t: 1.0, rs, st, target, bar: None, last_bar: None, shapes: vec![], _scale: scale };
            h.frame(vec![], Modifiers::NONE);
            h
        }

        fn frame(&mut self, events: Vec<Event>, modifiers: Modifiers) -> GridOutput {
            let mut all = vec![Event::ModifiersChanged(modifiers)];
            all.extend(events);
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 700.0))),
                events: all,
                time: Some(self.t),
                ..Default::default()
            };
            self.t += 0.05;
            let mut out = None;
            let mut last = None;
            let (rs, st, target, bar) = (&self.rs, &mut self.st, &self.target, &mut self.bar);
            let mut full = self.ctx.run_ui(input, |ui| {
                // panel before the table, as in the window; right of the middle, so the window under the button fits
                if let Some(text) = bar.as_mut() {
                    let b = egui::Area::new(Id::unique("test-bar"))
                        .fixed_pos(pos2(800.0, 250.0))
                        .show(ui.ctx(), |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 0.0;
                                ui.add(TextEdit::singleline(text).id(Id::unique(BAR_EDIT)).desired_width(100.0));
                                search_buttons(ui, Some(st))
                            })
                            .inner
                        })
                        .inner;
                    st.on_search_buttons(b);
                    last = Some(b);
                }
                out = Some(show(ui, rs, st, true, &[], Editing::Yes(target)))
            });
            self.shapes = std::mem::take(&mut full.shapes);
            full.drop_without_applying_deltas();
            self.last_bar = last;
            out.unwrap()
        }

        /// What is visible on top at a point: text or "rect" (fill, frame) — the last thing drawn there.
        fn top_shape_at(&self, pt: Pos2) -> Option<String> {
            use egui::epaint::Shape;
            self.shapes.iter().filter(|s| s.clip_rect.contains(pt)).fold(None, |top, s| match &s.shape {
                Shape::Rect(r) if r.rect.contains(pt) => Some("rect".to_string()),
                Shape::Text(t) if Rect::from_min_size(t.pos, t.galley.size()).contains(pt) => Some(t.galley.text().to_string()),
                _ => top,
            })
        }

        /// Where the visible text `s` is on screen (the first one).
        fn text_rect(&self, s: &str) -> Option<Rect> {
            use egui::epaint::Shape;
            self.shapes.iter().find_map(|c| match &c.shape {
                Shape::Text(t) if t.galley.text() == s && c.clip_rect.max.x > t.pos.x => Some(Rect::from_min_size(t.pos, t.galley.size())),
                _ => None,
            })
        }

        fn text_x(&self, s: &str) -> Option<f32> {
            self.text_rect(s).map(|r| r.left())
        }

        fn num_w(&self) -> f32 {
            self.rs.rows.len().to_string().len() as f32 * theme::cs(7.5) + 22.0
        }

        /// Centers of the panel buttons: go-to-column and find (left to right in the stand).
        fn bar_buttons(&self) -> (Pos2, Pos2) {
            let j = self.last_bar.expect("panel drawn").jump_rect;
            (j.center(), j.center() + vec2(j.width(), 0.0))
        }

        fn bar_focused(&self) -> bool {
            self.ctx.memory(|m| m.has_focus(Id::unique(BAR_EDIT)))
        }

        /// Center of a cell (screen row, column).
        fn cell(&self, row: usize, col: usize) -> Pos2 {
            let x = self.num_w() + self.st.widths[..col].iter().sum::<f32>() + self.st.widths[col] / 2.0;
            pos2(x, row_h() + 2.0 + row_h() * row as f32 + row_h() / 2.0)
        }

        fn click(&mut self, pos: Pos2, modifiers: Modifiers) -> GridOutput {
            let button = |pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers };
            self.frame(vec![Event::PointerMoved(pos)], modifiers);
            self.frame(vec![button(true)], modifiers);
            let out = self.frame(vec![button(false)], modifiers);
            self.t += 1.0; // so the next click does not become a double-click
            out
        }

        fn key(&mut self, key: Key, modifiers: Modifiers) -> GridOutput {
            self.frame(vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }], modifiers)
        }

        /// Double-click as the system sends it: two presses in a row in the same place.
        fn double_click(&mut self, pos: Pos2) {
            let button = |pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            self.frame(vec![Event::PointerMoved(pos)], Modifiers::NONE);
            self.frame(vec![button(true)], Modifiers::NONE);
            self.frame(vec![button(false)], Modifiers::NONE);
            self.frame(vec![button(true)], Modifiers::NONE);
            self.frame(vec![button(false)], Modifiers::NONE);
            self.t += 1.0;
        }

        fn area_rect(&self, name: &str) -> Option<Rect> {
            let layer = egui::LayerId::new(Order::Foreground, Id::unique((name, self.st.generation)));
            self.ctx.memory(|m| m.areas().is_visible(&layer).then(|| m.area_rect(layer.id)).flatten())
        }
    }

    impl Harness {
        fn sel_cell(&self) -> Option<(usize, usize)> {
            self.st.sel.as_ref().map(|s| (s.cursor, s.col))
        }

        /// The selected screen rows and whether they are selected whole.
        fn sel_rows(&self) -> Option<(Vec<usize>, bool)> {
            self.st.sel.as_ref().map(|s| (s.rows.iter().copied().collect(), s.whole))
        }

        /// Center of a row number (screen row).
        fn num(&self, row: usize) -> Pos2 {
            pos2(self.num_w() / 2.0, self.cell(row, 0).y)
        }

        fn type_find(&mut self, s: &str) {
            self.frame(vec![Event::Text(s.into())], Modifiers::NONE);
            self.frame(vec![], Modifiers::NONE);
        }
    }

    #[test]
    fn find_selects_matches_and_walks_them() {
        let mut h = Harness::new();
        h.click(h.cell(1, 0), Modifiers::NONE);
        h.key(Key::F, Modifiers::COMMAND);
        assert!(h.st.find.open, "Ctrl+F over the table opens find in it");
        h.frame(vec![], Modifiers::NONE);
        h.type_find("книга");
        assert!(h.st.editor.is_none() && !h.st.is_dirty(), "what was typed went to the find field, not into a cell");
        assert_eq!(h.st.hits.as_ref().map(|x| x.cells.len()), Some(5), "case is ignored");
        assert_eq!(h.sel_cell(), Some((1, 1)), "the first match — from the selected cell");
        h.key(Key::Enter, Modifiers::NONE);
        assert_eq!(h.sel_cell(), Some((2, 1)));
        h.key(Key::Enter, Modifiers::SHIFT);
        assert_eq!(h.sel_cell(), Some((1, 1)));
        h.key(Key::F3, Modifiers::SHIFT);
        assert_eq!(h.sel_cell(), Some((0, 1)));
        h.key(Key::F3, Modifiers::SHIFT);
        assert_eq!(h.sel_cell(), Some((4, 1)), "before the first — further from the end");
        // regular expression: only keys 102 and 104
        h.key(Key::R, Modifiers::ALT);
        h.key(Key::A, Modifiers::COMMAND); // select the query in the field — the next input will replace it
        h.type_find("^10[24]$");
        let cells = h.st.hits.as_ref().map(|x| x.cells.clone());
        assert_eq!(cells, Some(vec![(2, 0), (4, 0)]));
        // Esc closes find, the keys go back to the table
        h.key(Key::Escape, Modifiers::NONE);
        assert!(!h.st.find.open && h.st.hits.is_none());
        let at = h.sel_cell().unwrap();
        h.key(Key::ArrowDown, Modifiers::NONE);
        assert_eq!(h.sel_cell(), Some((at.0 + 1, at.1).min((4, at.1))), "the arrows move the selection again");
    }

    #[test]
    fn only_matching_rows_is_a_filter_and_closing_removes_it() {
        let mut h = Harness::new();
        h.click(h.cell(0, 0), Modifiers::NONE);
        h.key(Key::F, Modifiers::COMMAND);
        h.frame(vec![], Modifiers::NONE);
        h.type_find("3");
        h.st.find.only_rows = true;
        h.st.apply_row_filter(&h.rs);
        assert_eq!(h.st.visible_rows(), 1, "the row with 103 and \"Book 3\" remains");
        assert!(h.st.is_filtered(), "the row counter and the \"Reset all filters\" button see it");
        assert_eq!(h.st.order_for(&h.rs), vec![3], "export with local filters — the same rows");
        h.frame(vec![], Modifiers::NONE);
        assert_eq!(h.st.hits.as_ref().map(|x| x.cells.clone()), Some(vec![(0, 0), (0, 1)]));
        // the query changed — the filter follows it
        h.type_find("1");
        assert_eq!(h.st.visible_rows(), 0, "\"31\" is in no row");
        h.key(Key::Escape, Modifiers::NONE);
        assert!(!h.st.find.open);
        assert_eq!(h.st.visible_rows(), 5, "closed find — the filter is cleared");
        assert!(!h.st.is_filtered());
    }

    #[test]
    fn find_sees_unsaved_edits_and_null() {
        let mut h = Harness::new();
        h.st.edits.insert((2, 1), Some("Словарь".into()));
        h.st.edits.insert((3, 2), None);
        h.click(h.cell(0, 0), Modifiers::NONE);
        h.key(Key::F, Modifiers::COMMAND);
        h.frame(vec![], Modifiers::NONE);
        h.type_find("словарь");
        assert_eq!(h.st.hits.as_ref().map(|x| x.cells.clone()), Some(vec![(2, 1)]), "searching finds what is on screen — with edits");
        h.key(Key::A, Modifiers::COMMAND); // select the query in the field — the next input will replace it
        h.type_find("null");
        assert_eq!(h.st.hits.as_ref().map(|x| x.cells.clone()), Some(vec![(3, 2)]), "NULL is found as <null>");
    }

    #[test]
    fn double_click_opens_text_editor() {
        let mut h = Harness::new();
        h.double_click(h.cell(2, 1));
        assert_eq!(h.st.editor.as_ref().map(|e| e.text.as_str()), Some("Книга 2"));
    }

    #[test]
    fn bool_cell_postgres_choice_with_mouse_and_keys() {
        let mut h = Harness::new();
        // double-click on a boolean cell opens the value list
        h.double_click(h.cell(0, 3));
        assert!(h.st.editor.is_some(), "the boolean cell editor is open");
        h.frame(vec![], Modifiers::NONE);
        h.frame(vec![], Modifiers::NONE);
        let list = h.area_rect("grid-choice").expect("the true/false list is visible");
        // with the mouse: the second item is false. Items are the same height, with menu padding above and below
        let margin = h.ctx.global_style().spacing.menu_margin;
        let item_h = (list.height() - f32::from(margin.top) - f32::from(margin.bottom)) / 2.0;
        let at = pos2(list.center().x, list.top() + f32::from(margin.top) + item_h * 1.5);
        // a click right of an item's text — the item spans the full list width
        let out = h.click(pos2(list.right() - 12.0, at.y), Modifiers::NONE);
        assert!(out.notify.is_none(), "{:?}", out.notify);
        assert!(h.st.editor.is_none(), "the pick closed the list");
        assert_eq!(h.st.edits().get(&(0, 3)), Some(&Some("f".into())), "PostgreSQL stores false as f");
        assert_eq!(
            h.target.statements(&h.rs, h.st.edits()),
            vec!["UPDATE books.books\nSET in_stock = FALSE\nWHERE id = 100 AND in_stock = TRUE".to_string()]
        );

        // with the keyboard: Enter opens the list, arrow up — true, Enter — write
        h.click(h.cell(1, 3), Modifiers::NONE);
        h.key(Key::Enter, Modifiers::NONE);
        assert!(h.st.editor.is_some());
        h.key(Key::ArrowUp, Modifiers::NONE);
        h.key(Key::Enter, Modifiers::NONE);
        assert_eq!(h.st.edits().get(&(1, 3)), Some(&Some("t".into())));

        // space toggles the value in all selected cells
        h.click(h.cell(2, 3), Modifiers::NONE);
        h.click(h.cell(4, 3), Modifiers::SHIFT);
        h.key(Key::Space, Modifiers::NONE);
        assert_eq!(h.st.edits().get(&(2, 3)), Some(&Some("f".into())));
        assert_eq!(h.st.edits().get(&(3, 3)), None, "row 4 was already f — no edit");
        assert_eq!(h.st.edits().get(&(4, 3)), Some(&Some("f".into())));
    }

    /// F2/Enter on a multi-cell selection shows the value of the cursor row.
    /// Closing the editor without changing anything is not an edit: different column values must not
    /// collapse into one (neither Enter, nor a click elsewhere, nor "Done" in the calendar).
    #[test]
    fn multi_cell_editor_closed_unchanged_writes_nothing() {
        let mut h = Harness::new();
        // the rows have different titles
        h.click(h.cell(0, 1), Modifiers::NONE);
        h.click(h.cell(2, 1), Modifiers::SHIFT);
        h.key(Key::F2, Modifiers::NONE);
        assert_eq!(h.st.editor.as_ref().map(|e| (e.text.as_str(), e.targets.len())), Some(("Книга 2", 3)));
        h.frame(vec![], Modifiers::NONE);
        h.key(Key::Enter, Modifiers::NONE);
        assert!(h.st.editor.is_none());
        assert!(!h.st.is_dirty(), "F2 + Enter without typing overwrote the selection: {:?}", h.st.edits);

        // Enter opens the editor, a second Enter closes it — also without edits
        h.key(Key::Enter, Modifiers::NONE);
        assert!(h.st.editor.is_some());
        h.frame(vec![], Modifiers::NONE);
        h.key(Key::Enter, Modifiers::NONE);
        assert!(!h.st.is_dirty(), "Enter, Enter overwrote the selection: {:?}", h.st.edits);

        // cursor on NULL: empty editor text does not turn the other values into empty strings
        h.rs.rows[2][1] = None;
        h.st.prepare(&h.rs);
        h.click(h.cell(0, 1), Modifiers::NONE);
        h.click(h.cell(2, 1), Modifiers::SHIFT);
        h.key(Key::F2, Modifiers::NONE);
        h.frame(vec![], Modifiers::NONE);
        h.key(Key::Enter, Modifiers::NONE);
        assert!(!h.st.is_dirty(), "NULL under the cursor wiped the selection: {:?}", h.st.edits);

        // but an explicitly typed value is written to all cells, even if it equals the cursor row's value
        h.click(h.cell(0, 2), Modifiers::NONE);
        h.click(h.cell(2, 2), Modifiers::SHIFT);
        h.frame(vec![Event::Text("5".into())], Modifiers::NONE);
        h.frame(vec![], Modifiers::NONE);
        h.key(Key::Enter, Modifiers::NONE);
        assert_eq!(h.st.edit_count(), 3, "{:?}", h.st.edits);
        h.st.revert_all();
        h.rs.rows[0][2] = Some("5".into());
        h.st.prepare(&h.rs);
        h.click(h.cell(1, 2), Modifiers::NONE);
        h.click(h.cell(0, 2), Modifiers::SHIFT);
        h.frame(vec![Event::Text("5".into())], Modifiers::NONE);
        h.frame(vec![], Modifiers::NONE);
        h.key(Key::Enter, Modifiers::NONE);
        assert_eq!(h.st.edits().keys().copied().collect::<Vec<_>>(), vec![(1, 2)], "typed \"5\" (cursor row also \"5\") goes to the rest");
    }

    #[test]
    fn mass_edit_in_column_with_mouse_and_keys() {
        let mut h = Harness::new();
        // click on the price in the first row, Shift+click on the third — a range in the column is selected
        h.click(h.cell(0, 2), Modifiers::NONE);
        h.click(h.cell(2, 2), Modifiers::SHIFT);
        let sel = h.st.sel.as_ref().expect("selection");
        assert_eq!((sel.col, sel.rows.iter().copied().collect::<Vec<_>>()), (2, vec![0, 1, 2]));

        // keyboard input opens the editor with the value right away, Enter writes it to all three cells
        h.frame(vec![Event::Text("109,5".into())], Modifiers::NONE);
        assert_eq!(h.st.editor.as_ref().map(|e| e.text.as_str()), Some("109,5"));
        h.frame(vec![], Modifiers::NONE);
        h.key(Key::Enter, Modifiers::NONE);
        assert!(h.st.editor.is_none(), "the editor is closed");
        assert_eq!(h.st.edit_count(), 3);
        assert!(h.st.edits.values().all(|v| v.as_deref() == Some("109.5")), "the comma became a dot: {:?}", h.st.edits);
        let sql = h.target.statements(&h.rs, h.st.edits());
        assert_eq!(sql.len(), 3);
        assert_eq!(sql[0], "UPDATE books.books\nSET price = 109.5\nWHERE id = 100 AND price = 99.00");

        // Ctrl+Z undoes the whole group edit, typing again — three edits again
        h.key(Key::Z, Modifiers::COMMAND);
        assert!(!h.st.is_dirty());
        h.click(h.cell(1, 2), Modifiers::NONE);
        h.click(h.cell(3, 2), Modifiers::SHIFT);
        h.key(Key::F2, Modifiers::NONE);
        assert_eq!(h.st.editor.as_ref().map(|e| e.targets.len()), Some(3));
        // an invalid number: the editor stays open, a message arrives
        if let Some(ed) = h.st.editor.as_mut() {
            ed.text = "12 руб".into();
        }
        h.frame(vec![], Modifiers::NONE);
        let out = h.key(Key::Enter, Modifiers::NONE);
        assert!(out.notify.is_some_and(|(_, err)| err));
        assert!(h.st.editor.is_some());
        h.key(Key::Escape, Modifiers::NONE);
        assert!(h.st.editor.is_none() && !h.st.is_dirty(), "Esc cancels the input");

        // double-click on text — edit one cell, Ctrl+Enter right from the editor asks to write to the DB
        let p = h.cell(4, 1);
        let button = |pressed| Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        h.frame(vec![Event::PointerMoved(p)], Modifiers::NONE);
        h.frame(vec![button(true), button(false), button(true), button(false)], Modifiers::NONE);
        assert_eq!(h.st.editor.as_ref().map(|e| (e.text.as_str(), e.targets.clone())), Some(("Книга 4", vec![4])));
        h.frame(vec![], Modifiers::NONE);
        if let Some(ed) = h.st.editor.as_mut() {
            ed.text = "Новая".into();
        }
        let out = h.key(Key::Enter, Modifiers::COMMAND);
        assert!(out.commit, "Ctrl+Enter in the editor — write the changes");
        assert_eq!(h.st.edits().get(&(4, 1)), Some(&Some("Новая".into())));
        let mut saved = h.rs.clone();
        h.st.commit_done(&mut saved, |_, _| {});
        assert_eq!(saved.rows[4][1].as_deref(), Some("Новая"));

        // Ctrl+Enter without an open editor also asks to write — if there is anything to write
        h.click(h.cell(0, 1), Modifiers::NONE);
        assert!(!h.key(Key::Enter, Modifiers::COMMAND).commit, "nothing to write");
        h.frame(vec![Event::Text("X".into())], Modifiers::NONE);
        h.frame(vec![], Modifiers::NONE);
        h.key(Key::Enter, Modifiers::NONE);
        assert!(h.st.is_dirty());
        assert!(h.key(Key::Enter, Modifiers::COMMAND).commit, "there is an edit — Ctrl+Enter writes");
        // arrows move the selection, Shift+arrow extends it in the column, Ctrl+A — the whole column
        h.key(Key::ArrowDown, Modifiers::SHIFT);
        h.key(Key::ArrowDown, Modifiers::SHIFT);
        assert_eq!(h.st.sel.as_ref().map(|s| (s.col, s.rows.len())), Some((1, 3)));
        h.key(Key::A, Modifiers::COMMAND);
        assert_eq!(h.st.sel.as_ref().map(|s| s.rows.len()), Some(5));
    }

    /// Invalid input does not vanish silently: a click elsewhere, a double-click on another cell, and sorting
    /// do not close the editor until the value is fixed (then it is written) or Esc is pressed.
    #[test]
    fn invalid_input_is_never_dropped_silently() {
        let mut h = Harness::new();
        let editor_id = |h: &Harness| Id::unique(("grid-cell-editor", h.st.generation));
        h.click(h.cell(0, 2), Modifiers::NONE);
        h.frame(vec![Event::Text("1".into())], Modifiers::NONE);
        h.frame(vec![], Modifiers::NONE);
        if let Some(ed) = h.st.editor.as_mut() {
            ed.text = "12 руб".into();
        }
        h.frame(vec![], Modifiers::NONE);
        assert!(h.st.is_dirty(), "an open editor with changed text is unsaved");

        // click on another cell: the text stays, selection and focus are with the editor
        h.click(h.cell(3, 1), Modifiers::NONE);
        h.frame(vec![], Modifiers::NONE);
        let ed = h.st.editor.as_ref().expect("the editor did not close");
        assert_eq!((ed.text.as_str(), ed.targets.clone()), ("12 руб", vec![0]));
        assert_eq!(h.st.sel.as_ref().map(|s| (s.cursor, s.col)), Some((0, 2)), "the selection did not move");
        assert!(h.ctx.memory(|m| m.has_focus(editor_id(&h))), "focus returned to the editor");
        assert_eq!(h.st.edit_count(), 0);

        // a double-click on another cell does not open an editor there over the typed text
        h.double_click(h.cell(2, 1));
        h.frame(vec![], Modifiers::NONE);
        assert_eq!(h.st.editor.as_ref().map(|e| (e.text.as_str(), e.col)), Some(("12 руб", 2)));

        // a click on a header does not sort
        let num_w = h.rs.rows.len().to_string().len() as f32 * theme::cs(7.5) + 22.0;
        let header = pos2(num_w + h.st.widths[0] + 30.0, (row_h() + 2.0) / 2.0);
        let out = h.click(header, Modifiers::NONE);
        assert!(out.header_clicked.is_none(), "and no server sorting was requested");
        assert_eq!(h.st.sort, vec![], "sorting cancelled");
        assert_eq!(h.st.editor.as_ref().map(|e| e.text.as_str()), Some("12 руб"));

        // fixed it — a header click writes the value and sorts
        h.frame(vec![], Modifiers::NONE);
        if let Some(ed) = h.st.editor.as_mut() {
            ed.text = "12".into();
        }
        h.click(header, Modifiers::NONE);
        assert!(h.st.editor.is_none());
        assert_eq!(h.st.edits().get(&(0, 2)), Some(&Some("12".into())));
        assert_eq!(h.st.sort, vec![(1, true)]);

        // Esc discards the input — explicitly
        h.click(h.cell(1, 2), Modifiers::NONE);
        h.frame(vec![Event::Text("x".into())], Modifiers::NONE);
        h.frame(vec![], Modifiers::NONE);
        h.click(h.cell(4, 1), Modifiers::NONE);
        assert!(h.st.editor.is_some());
        h.frame(vec![], Modifiers::NONE);
        h.key(Key::Escape, Modifiers::NONE);
        assert!(h.st.editor.is_none() && h.st.edit_count() == 1, "{:?}", h.st.edits);

        // a valid value is written on clicking another cell, the selection moves there
        h.click(h.cell(2, 1), Modifiers::NONE);
        h.frame(vec![Event::Text("Новое".into())], Modifiers::NONE);
        h.frame(vec![], Modifiers::NONE);
        let data_row = h.st.data_row(2);
        h.click(h.cell(4, 2), Modifiers::NONE);
        assert!(h.st.editor.is_none());
        assert_eq!(h.st.edits().get(&(data_row, 1)), Some(&Some("Новое".into())));
        assert_eq!(h.st.sel.as_ref().map(|s| (s.cursor, s.col)), Some((4, 2)));
    }

    /// The row order was changed from outside the table ("Reset all filters" button in the panel) — the open
    /// editor moves along with its row instead of closing silently.
    #[test]
    fn editor_follows_its_row_when_order_changes() {
        let mut h = Harness::new();
        h.st.test_view(&h.rs.clone(), None, Some((0, false)));
        h.frame(vec![], Modifiers::NONE);
        h.click(h.cell(1, 1), Modifiers::NONE);
        h.frame(vec![Event::Text("Z".into())], Modifiers::NONE);
        h.frame(vec![], Modifiers::NONE);
        let data_row = h.st.data_row(1);
        h.st.sort = vec![];
        let rs = h.rs.clone();
        h.st.clear_filters(&rs);
        let ed = h.st.editor.as_ref().expect("editor open");
        assert_eq!((h.st.data_row(ed.row), ed.text.as_str()), (data_row, "Z"));
        h.frame(vec![], Modifiers::NONE);
        h.frame(vec![], Modifiers::NONE);
        h.key(Key::Enter, Modifiers::NONE);
        assert_eq!(h.st.edits().get(&(data_row, 1)), Some(&Some("Z".into())));
    }

    #[test]
    fn header_funnel_opens_local_filter() {
        let mut h = Harness::new();
        let w = h.st.widths[1];
        let num_w = h.rs.rows.len().to_string().len() as f32 * theme::cs(7.5) + 22.0;
        let col_right = num_w + h.st.widths[0] + w;
        // the funnel is left of the sort arrow at the header's right edge
        let out = h.click(pos2(col_right - 30.0, (row_h() + 2.0) / 2.0), Modifiers::NONE);
        assert!(out.header_clicked.is_none(), "a click on the funnel does not sort");
        let fp = h.st.filter_popup.as_ref().expect("filter window open");
        assert_eq!((fp.col, fp.values.len()), (1, 5));
        h.frame(vec![], Modifiers::NONE);
        h.frame(vec![], Modifiers::NONE);
        let layer = egui::LayerId::new(Order::Foreground, Id::unique(("grid-filter", h.st.generation)));
        assert!(h.ctx.memory(|m| m.areas().is_visible(&layer)), "the filter window is drawn");
        // a click on the header past the funnel — sorting
        let out = h.click(pos2(num_w + h.st.widths[0] + 30.0, (row_h() + 2.0) / 2.0), Modifiers::NONE);
        assert_eq!(out.header_clicked, Some(1));
        assert_eq!(h.st.sort, vec![(1, true)]);
    }

    fn col(name: &str, data_type: &str, pk: bool, nullable: bool) -> crate::db::ColumnInfo {
        crate::db::ColumnInfo {
            name: name.into(),
            data_type: data_type.into(),
            nullable,
            default: None,
            primary_key: pk,
            enum_values: vec![],
            generated: Default::default(),
        }
    }

    /// Wide table: a key and 59 columns (the 45th — customer_email), together much wider than the stand's window.
    fn wide_harness() -> Harness {
        wide_harness_rows(5)
    }

    fn wide_harness_rows(n: usize) -> Harness {
        let mut names: Vec<String> = vec!["id".into()];
        names.extend((1..60).map(|i| format!("field_{i:02}")));
        names[45] = "customer_email".into();
        let cols = names.iter().enumerate().map(|(i, n)| col(n, if i == 0 { "integer" } else { "text" }, i == 0, i != 0)).collect();
        let rows = (0..n).map(|r| (0..names.len()).map(|i| Some(if i == 0 { r.to_string() } else { format!("v{r}") })).collect()).collect();
        Harness::with(cols, ResultSet { sql: "select * from books".into(), columns: names, rows, ..Default::default() })
    }

    /// Let the scroll animations finish.
    fn settle(h: &mut Harness, frames: usize) {
        for _ in 0..frames {
            h.frame(vec![], Modifiers::NONE);
        }
    }

    #[test]
    fn ctrl_g_jumps_to_a_column_by_part_of_its_name() {
        let mut h = wide_harness();
        h.click(h.cell(2, 1), Modifiers::NONE);
        h.key(Key::G, Modifiers::COMMAND);
        assert!(h.st.col_jump.open, "Ctrl+G over the table opens go-to-column");
        h.frame(vec![], Modifiers::NONE);
        h.type_find("email");
        assert!(h.st.editor.is_none() && !h.st.is_dirty(), "what was typed went to the field, not into a cell");
        h.key(Key::Enter, Modifiers::NONE);
        assert!(!h.st.col_jump.open, "Enter jumps and closes the window");
        assert_eq!(h.sel_cell(), Some((2, 45)), "the same row, the found column");
        assert!(h.st.col_flash.is_some_and(|(c, _)| c == 45), "the column is highlighted");
        settle(&mut h, 20);
        // a column that was not visible ended up in the middle of the window: a click at the center hits it
        h.click(pos2(600.0, h.cell(3, 0).y), Modifiers::NONE);
        assert_eq!(h.sel_cell(), Some((3, 45)));
        h.key(Key::ArrowRight, Modifiers::NONE);
        assert_eq!(h.sel_cell(), Some((3, 46)), "the keys are back with the table");
        settle(&mut h, 20);
        assert!(h.st.col_flash.is_none(), "the highlight fades");
    }

    #[test]
    fn arrows_pick_another_match_and_the_query_is_kept_selected() {
        let mut h = wide_harness();
        h.click(h.cell(0, 0), Modifiers::NONE);
        h.key(Key::G, Modifiers::COMMAND);
        h.frame(vec![], Modifiers::NONE);
        h.type_find("field 1");
        h.key(Key::ArrowDown, Modifiers::NONE);
        h.key(Key::ArrowDown, Modifiers::NONE);
        h.key(Key::ArrowUp, Modifiers::NONE);
        h.key(Key::Enter, Modifiers::NONE);
        assert_eq!(h.sel_cell(), Some((0, 11)), "the second of field_10…field_19: a space instead of _ does not hinder");
        // Ctrl+G again — the previous query is selected, typing replaces it
        h.key(Key::G, Modifiers::COMMAND);
        h.frame(vec![], Modifiers::NONE);
        h.type_find("ID");
        h.key(Key::Enter, Modifiers::NONE);
        assert_eq!(h.sel_cell(), Some((0, 0)));
    }

    #[test]
    fn corner_icon_toggles_the_list_and_escape_or_a_click_outside_closes_it() {
        let mut h = wide_harness();
        let corner = pos2(5.0, (row_h() + 2.0) / 2.0);
        h.click(corner, Modifiers::NONE);
        assert!(h.st.col_jump.open, "the corner icon opens the window");
        h.frame(vec![], Modifiers::NONE);
        assert!(h.area_rect("grid-goto-column").is_some(), "the window is drawn");
        h.key(Key::Escape, Modifiers::NONE);
        assert!(!h.st.col_jump.open, "Esc closes the window");
        assert!(h.st.sel.is_none(), "and selects nothing");
        h.click(corner, Modifiers::NONE);
        assert!(h.st.col_jump.open);
        h.click(corner, Modifiers::NONE);
        assert!(!h.st.col_jump.open, "a second click on the icon closes the window");
        h.click(corner, Modifiers::NONE);
        h.frame(vec![], Modifiers::NONE);
        assert!(h.ctx.memory(|m| m.focused()).is_some(), "and on reopening by click, focus is in the window's field");
        let popup = h.area_rect("grid-goto-column").expect("the window is drawn");
        let cell = h.cell(4, 4);
        assert!(!popup.contains(cell));
        h.click(cell, Modifiers::NONE);
        assert!(!h.st.col_jump.open, "a click past the window closes it");
        assert_eq!(h.sel_cell(), Some((4, 4)), "and lands in the table");
    }

    #[test]
    fn list_and_jump_work_in_the_first_frame_of_a_new_result() {
        // a new result: in the first frame the table does not draw the header yet (there is no corner)
        let mut h = wide_harness();
        h.st.prepare(&h.rs);
        h.st.debug_open_col_jump(&h.rs, "ship");
        settle(&mut h, 3);
        let popup = h.area_rect("grid-goto-column").expect("the window is drawn");
        assert!(popup.is_finite() && popup.left() < 10.0, "window at the table's left edge: {popup:?}");
        h.st.prepare(&h.rs);
        h.st.debug_open_col_jump(&h.rs, ">email");
        settle(&mut h, 20);
        h.click(pos2(600.0, h.cell(1, 0).y), Modifiers::NONE);
        assert_eq!(h.sel_cell(), Some((1, 45)), "a jump from the first frame also scrolled to the column");
    }

    #[test]
    fn moving_along_a_row_keeps_the_selected_cell_in_view() {
        let mut h = wide_harness();
        h.click(h.cell(1, 0), Modifiers::NONE);
        h.key(Key::End, Modifiers::NONE);
        assert_eq!(h.sel_cell(), Some((1, 59)));
        settle(&mut h, 20);
        // the last column is shown at the window's right edge
        h.click(pos2(1150.0, h.cell(1, 0).y), Modifiers::NONE);
        assert_eq!(h.sel_cell(), Some((1, 59)));
        h.key(Key::Home, Modifiers::NONE);
        settle(&mut h, 20);
        // and again from the very beginning, together with the row numbers
        h.click(h.cell(0, 1), Modifiers::NONE);
        assert_eq!(h.sel_cell(), Some((0, 1)));
    }

    #[test]
    fn row_numbers_and_the_corner_stay_pinned_while_scrolled_sideways() {
        let mut h = wide_harness();
        h.click(h.cell(1, 0), Modifiers::NONE);
        h.key(Key::End, Modifiers::NONE);
        settle(&mut h, 20);
        assert_eq!(h.sel_cell(), Some((1, 59)));
        // the third row's number — at the left edge, over the cells that scrolled under it
        let y = h.cell(2, 0).y;
        assert_eq!(h.top_shape_at(pos2(h.num_w() - 10.0, y)).as_deref(), Some("3"), "the row number is pinned and visible");
        // a click on the number selects the row, not the cell hidden under it; the corner still opens the jump
        h.click(pos2(5.0, y), Modifiers::NONE);
        assert_eq!(h.sel_rows(), Some((vec![2], true)), "a click on the pinned number selects the whole row");
        assert_eq!(h.sel_cell(), Some((2, 59)), "the cursor column stayed the same");
        h.click(pos2(5.0, (row_h() + 2.0) / 2.0), Modifiers::NONE);
        assert!(h.st.col_jump.open, "the pinned corner opens go-to-column even after scrolling sideways");
    }

    #[test]
    fn row_number_selects_whole_rows_with_shift_ctrl_and_drag() {
        let mut h = Harness::new();
        h.click(h.num(2), Modifiers::NONE);
        assert_eq!(h.sel_rows(), Some((vec![2], true)), "a click on the number — a whole row");
        assert_eq!(h.st.selection_text(&h.rs), "102\tКнига 2\t99.00\tt", "Ctrl+C copies the row as TSV");
        h.click(h.num(4), Modifiers::SHIFT);
        assert_eq!(h.sel_rows(), Some((vec![2, 3, 4], true)), "Shift — a row range");
        h.click(h.num(3), Modifiers::COMMAND);
        assert_eq!(h.sel_rows(), Some((vec![2, 4], true)), "Ctrl — remove a row from the selection");
        // typing does not open the editor: one value is not written into all columns of a row
        h.frame(vec![Event::Text("x".into())], Modifiers::NONE);
        assert!(h.st.editor.is_none() && !h.st.is_dirty());
        h.key(Key::Delete, Modifiers::NONE);
        assert_eq!(h.st.deleted().iter().copied().collect::<Vec<_>>(), vec![2, 4], "Delete marks the selected rows");
        h.key(Key::Delete, Modifiers::NONE);
        assert!(h.st.deleted().is_empty());
        // dragging over the numbers — a row range
        let (a, b) = (h.num(0), h.num(3));
        let button = |pos, pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        h.frame(vec![Event::PointerMoved(a)], Modifiers::NONE);
        h.frame(vec![button(a, true)], Modifiers::NONE);
        h.frame(vec![Event::PointerMoved(pos2(a.x, (a.y + b.y) / 2.0))], Modifiers::NONE);
        h.frame(vec![Event::PointerMoved(b)], Modifiers::NONE);
        h.frame(vec![button(b, false)], Modifiers::NONE);
        h.t += 1.0;
        assert_eq!(h.sel_rows(), Some((vec![0, 1, 2, 3], true)), "dragging over the numbers");
        // an arrow — a cell again, a click on a cell — the same
        h.key(Key::ArrowRight, Modifiers::NONE);
        assert_eq!((h.sel_rows(), h.sel_cell()), (Some((vec![3], false)), Some((3, 1))));
        h.click(h.num(1), Modifiers::NONE);
        h.click(h.cell(0, 2), Modifiers::NONE);
        assert_eq!(h.sel_rows(), Some((vec![0], false)));
    }

    #[test]
    fn right_click_on_a_row_number_selects_it_unless_already_selected() {
        let mut h = Harness::new();
        let right = |h: &mut Harness, pos| {
            let b = |pressed| Event::PointerButton { pos, button: egui::PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
            h.frame(vec![Event::PointerMoved(pos)], Modifiers::NONE);
            h.frame(vec![b(true)], Modifiers::NONE);
            h.frame(vec![b(false)], Modifiers::NONE);
            h.t += 1.0;
        };
        h.click(h.num(1), Modifiers::NONE);
        h.click(h.num(3), Modifiers::SHIFT);
        let (n2, n4) = (h.num(2), h.num(4));
        right(&mut h, n2);
        assert_eq!(h.sel_rows(), Some((vec![1, 2, 3], true)), "a right-click on a selected row does not change the selection");
        h.frame(vec![], Modifiers::NONE);
        let item = h.text_rect(&t!("grid-menu-delete-rows", n = 3)).expect("in the number menu — \"Delete 3 rows\"");
        h.click(item.center(), Modifiers::NONE);
        assert_eq!(h.st.deleted().iter().copied().collect::<Vec<_>>(), vec![1, 2, 3], "the menu item marks the rows");
        right(&mut h, n4);
        assert_eq!(h.sel_rows(), Some((vec![4], true)), "on another one — selects it");
        h.frame(vec![], Modifiers::NONE);
        assert!(h.text_rect(&t!("grid-menu-delete-row")).is_some(), "and the menu — for it alone");
    }

    #[test]
    fn dragging_the_horizontal_scroll_bar_keeps_the_selection() {
        // more rows than fit: cells are under the scrollbar at the bottom
        let mut h = wide_harness_rows(40);
        h.click(h.num(1), Modifiers::NONE);
        assert_eq!(h.sel_rows(), Some((vec![1], true)));
        let before = h.text_x("field_01").expect("the header is visible");
        // the scrollbar floats — over the bottom row, at the bottom edge of the stand's window
        let (a, b) = (pos2(300.0, 695.0), pos2(700.0, 695.0));
        let button = |pos, pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        h.frame(vec![Event::PointerMoved(a)], Modifiers::NONE);
        h.frame(vec![button(a, true)], Modifiers::NONE);
        h.frame(vec![Event::PointerMoved(pos2(500.0, 695.0))], Modifiers::NONE);
        h.frame(vec![Event::PointerMoved(b)], Modifiers::NONE);
        h.frame(vec![button(b, false)], Modifiers::NONE);
        settle(&mut h, 5);
        assert!(h.text_x("field_01").is_none_or(|x| x < before - 100.0), "the table scrolled sideways");
        assert_eq!(h.sel_rows(), Some((vec![1], true)), "a press on the scrollbar is not a click on the cell under it");
    }

    #[test]
    fn walking_left_stops_the_cell_right_of_the_pinned_numbers() {
        let mut h = wide_harness();
        h.click(h.cell(0, 0), Modifiers::NONE);
        h.key(Key::End, Modifiers::NONE);
        settle(&mut h, 20);
        for _ in 0..50 {
            h.key(Key::ArrowLeft, Modifiers::NONE);
            settle(&mut h, 4);
        }
        settle(&mut h, 20);
        assert_eq!(h.sel_cell(), Some((0, 9)));
        // the column ended up right after the row numbers, not under them (the name in the header is 7 from its edge)
        let left = h.text_x("field_09").expect("the column header is visible") - 7.0;
        assert!(left >= h.num_w() - 0.5, "the left edge of column {left} is under the row numbers (up to {})", h.num_w());
    }

    #[test]
    fn ctrl_g_works_from_another_field_and_escape_returns_there() {
        let mut h = wide_harness();
        h.bar = Some(String::new());
        settle(&mut h, 2);
        h.ctx.memory_mut(|m| m.request_focus(Id::unique(BAR_EDIT)));
        h.frame(vec![], Modifiers::NONE);
        assert!(h.bar_focused(), "focus in the field above the table — as in the SQL editor after running a query");
        h.key(Key::G, Modifiers::COMMAND);
        assert!(h.st.col_jump.open, "Ctrl+G opens go-to-column even though the table was not clicked");
        h.frame(vec![], Modifiers::NONE);
        h.type_find("email");
        assert_eq!(h.bar.as_deref(), Some(""), "what was typed went to the go-to window, not into the field");
        h.key(Key::Escape, Modifiers::NONE);
        assert!(!h.st.col_jump.open);
        h.frame(vec![], Modifiers::NONE);
        assert!(h.bar_focused(), "Esc returns focus to where it was");
        h.key(Key::G, Modifiers::COMMAND);
        h.frame(vec![], Modifiers::NONE);
        h.key(Key::Enter, Modifiers::NONE);
        assert_eq!(h.sel_cell(), Some((0, 45)), "with the previous query — to the first visible row");
        h.frame(vec![], Modifiers::NONE);
        assert!(!h.bar_focused(), "after the jump the keys belong to the table");
        h.key(Key::ArrowRight, Modifiers::NONE);
        assert_eq!(h.sel_cell(), Some((0, 46)));
    }

    #[test]
    fn bar_buttons_toggle_find_and_the_column_list_under_the_button() {
        let mut h = wide_harness();
        h.bar = Some(String::new());
        settle(&mut h, 2);
        let (jump, find) = h.bar_buttons();
        h.click(find, Modifiers::NONE);
        h.frame(vec![], Modifiers::NONE);
        assert!(h.st.find.open, "the find button opens the find bar");
        h.type_find("v3");
        assert_eq!(h.sel_cell(), Some((3, 1)), "and input goes into it");
        h.click(find, Modifiers::NONE);
        h.frame(vec![], Modifiers::NONE);
        assert!(!h.st.find.open, "a second click on the button closes the bar");

        h.click(jump, Modifiers::NONE);
        assert!(h.st.col_jump.open, "the go-to button opens the window");
        h.frame(vec![], Modifiers::NONE);
        let popup = h.area_rect("grid-goto-column").expect("the window is drawn");
        let btn = h.last_bar.unwrap().jump_rect;
        assert!((popup.right() - btn.right()).abs() < 1.0 && popup.top() >= btn.bottom(), "window under the button: {popup:?}, button {btn:?}");
        h.click(jump, Modifiers::NONE);
        assert!(!h.st.col_jump.open, "a second click on the button closes the window instead of reopening it");
        h.click(jump, Modifiers::NONE);
        h.frame(vec![], Modifiers::NONE);
        h.type_find("email");
        h.key(Key::Enter, Modifiers::NONE);
        assert_eq!(h.sel_cell().map(|(_, c)| c), Some(45), "a jump from the window under the button");
    }

    fn dates_harness() -> Harness {
        let cols = vec![
            col("id", "integer", true, false),
            col("published", "date", false, true),
            col("updated_at", "timestamp with time zone", false, false),
        ];
        let rs = ResultSet {
            sql: "select id, published, updated_at from books".into(),
            columns: vec!["id".into(), "published".into(), "updated_at".into()],
            rows: (0..4)
                .map(|i| vec![Some(format!("{}", i + 1)), Some(format!("2024-03-1{i}")), Some(format!("2024-03-1{i} 10:20:30.5+03"))])
                .collect(),
            ..Default::default()
        };
        Harness::with(cols, rs)
    }

    impl Harness {
        fn editor_text(&self) -> Option<&str> {
            self.st.editor.as_ref().map(|e| e.text.as_str())
        }

        fn cell_focused(&self) -> bool {
            self.ctx.memory(|m| m.has_focus(Id::unique(("grid-cell-editor", self.st.generation))))
        }

        /// Open the date editor by double-click and wait for the window under the cell.
        fn open_date(&mut self, row: usize, col: usize) -> Rect {
            self.double_click(self.cell(row, col));
            self.frame(vec![], Modifiers::NONE);
            self.frame(vec![], Modifiers::NONE);
            self.area_rect("grid-calendar").expect("the date window under the cell is visible")
        }

        /// Click on the visible text `s` and two frames, so an opened list has time to appear.
        fn click_text(&mut self, s: &str) -> GridOutput {
            let at = self.text_rect(s).unwrap_or_else(|| panic!("\"{s}\" is not drawn")).center();
            let out = self.click(at, Modifiers::NONE);
            self.frame(vec![], Modifiers::NONE);
            self.frame(vec![], Modifiers::NONE);
            out
        }

        /// Arrow of the numeric field currently holding the number `s`: up or down.
        fn spin_arrow(&self, s: &str, up: bool) -> Pos2 {
            let t = self.text_rect(s).unwrap_or_else(|| panic!("the field \"{s}\" is not drawn"));
            // field: 6 on the left, text (+2), 4, arrows 14 — half of the field height 24 with 2 padding
            pos2(t.right() + 2.0 + 4.0 + 7.0, t.center().y + if up { -5.5 } else { 5.5 })
        }

        /// Where the text `s` is visible — all places, in drawing order.
        fn text_rects(&self, s: &str) -> Vec<Rect> {
            use egui::epaint::Shape;
            let rects = self.shapes.iter().filter_map(|c| match &c.shape {
                Shape::Text(t) if t.galley.text() == s && c.clip_rect.contains(t.pos + t.galley.size() / 2.0) => {
                    Some(Rect::from_min_size(t.pos, t.galley.size()))
                }
                _ => None,
            });
            rects.collect()
        }

        fn type_text(&mut self, s: &str) {
            self.frame(vec![Event::Text(s.into())], Modifiers::NONE);
            self.frame(vec![], Modifiers::NONE);
        }
    }

    #[test]
    fn date_window_picks_day_and_month_from_lists() {
        let mut h = dates_harness();
        let win = h.open_date(0, 1);
        assert_eq!(h.editor_text(), Some("2024-03-10"));
        let cell = h.cell(0, 1);
        assert!(win.top() > cell.y && win.left() <= cell.x, "window under the cell: {win:?}");
        assert!(h.text_rect("марта").is_some() && h.text_rect("2024").is_some(), "day, month in the genitive case, and year");
        assert!(h.text_rect("30").is_none(), "a date without a time has no time fields");

        // day list: picking changes the cell value, the editor stays, the keyboard is with the cell
        h.click_text("10");
        let list = h.text_rect("12").expect("the day list is open");
        assert!(!win.contains(list.center()), "the list is on top, below the window");
        h.click_text("12");
        assert_eq!(h.editor_text(), Some("2024-03-12"));
        assert!(h.cell_focused(), "after picking, the keyboard is back with the cell field");
        assert_eq!(h.st.edit_count(), 0, "nothing is written until Enter is pressed");

        // Esc with an open list closes only the list
        h.click_text("марта");
        assert!(h.text_rect("мая").is_some(), "the month list is open");
        h.key(Key::Escape, Modifiers::NONE);
        h.frame(vec![], Modifiers::NONE);
        assert!(h.text_rect("мая").is_none() && h.st.editor.is_some(), "the list closed, not the editor");
        h.click_text("марта");
        h.click_text("мая");
        assert_eq!(h.editor_text(), Some("2024-05-12"));
        h.key(Key::Enter, Modifiers::NONE);
        assert!(h.st.editor.is_none());
        assert_eq!(h.st.edits().get(&(0, 1)), Some(&Some("2024-05-12".into())));
        assert_eq!(
            h.target.statements(&h.rs, h.st.edits()),
            vec!["UPDATE books.books\nSET published = '2024-05-12'\nWHERE id = 1 AND published = '2024-03-10'".to_string()]
        );

        // the 31st in a month with fewer days becomes the last day
        h.open_date(1, 1);
        h.frame(vec![Event::Text("2024-01-31".into())], Modifiers::NONE);
        h.frame(vec![], Modifiers::NONE);
        // a long day list opens scrolled to the selected day
        h.click_text("31");
        assert_eq!(h.text_rects("31").len(), 2, "the 31st is visible both on the button and in the list");
        h.key(Key::Escape, Modifiers::NONE);
        h.frame(vec![], Modifiers::NONE);
        assert_eq!(h.text_rects("31").len(), 1);
        h.click_text("января");
        h.click_text("февраля");
        assert_eq!(h.editor_text(), Some("2024-02-29"));
        h.key(Key::Escape, Modifiers::NONE);
        assert!(h.st.editor.is_none() && h.st.edits().get(&(1, 1)).is_none(), "Esc writes nothing");

        // empty cell: the window shows today, picking the same month sets today's date
        h.open_date(2, 1);
        h.key(Key::Delete, Modifiers::NONE);
        h.frame(vec![], Modifiers::NONE);
        assert_eq!(h.editor_text(), Some(""));
        let (y, m, d) = local_today();
        h.click_text(&month_of(m));
        // the same month in the open list (the first such text is on the list button itself)
        let item = h.text_rects(&month_of(m)).last().copied().expect("the month list is open");
        h.click(item.center(), Modifiers::NONE);
        assert_eq!(h.editor_text().map(String::from), Some(format!("{y:04}-{m:02}-{d:02}")));
    }

    #[test]
    fn datetime_window_spins_change_time_and_keep_fraction_and_zone() {
        let mut h = dates_harness();
        h.open_date(1, 2);
        assert_eq!(h.editor_text(), Some("2024-03-11 10:20:30.5+03"));
        // arrows: a click changes the number by one, the keyboard stays with the cell
        h.click(h.spin_arrow("10", true), Modifiers::NONE);
        assert_eq!(h.editor_text(), Some("2024-03-11 11:20:30.5+03"));
        h.frame(vec![], Modifiers::NONE);
        assert!(h.cell_focused());
        h.click(h.spin_arrow("2024", false), Modifiers::NONE);
        assert_eq!(h.editor_text(), Some("2023-03-11 11:20:30.5+03"));

        // typing in a field: the whole number is selected, the value applies once both digits are typed
        h.click_text("20");
        assert!(!h.cell_focused() && h.st.editor.as_ref().is_some_and(|e| e.pick_focus), "the keyboard is in the minutes field");
        h.type_text("4");
        assert_eq!(h.editor_text(), Some("2023-03-11 11:20:30.5+03"), "one digit is not a number yet");
        h.type_text("5");
        assert_eq!(h.editor_text(), Some("2023-03-11 11:45:30.5+03"));
        h.key(Key::ArrowUp, Modifiers::NONE);
        assert_eq!(h.editor_text(), Some("2023-03-11 11:46:30.5+03"), "up in the field is plus a minute, not moving by rows");
        assert_eq!(h.st.edit_count(), 0);
        // Enter in a window field writes, like Enter in the cell
        h.key(Key::Enter, Modifiers::NONE);
        assert!(h.st.editor.is_none());
        assert_eq!(h.st.edits().get(&(1, 2)), Some(&Some("2023-03-11 11:46:30.5+03".into())));
        assert!(h.ctx.memory(|m| m.focused().is_none()), "the keys are with the table again");

        // seconds wrap around: 00 follows 59
        h.open_date(2, 2);
        h.click_text("30");
        h.type_text("59");
        h.key(Key::ArrowUp, Modifiers::NONE);
        assert_eq!(h.editor_text(), Some("2024-03-12 10:20:00.5+03"));
        // Esc in a window field discards what was typed, like Esc in the cell
        h.key(Key::Escape, Modifiers::NONE);
        assert!(h.st.editor.is_none() && h.st.edits().get(&(2, 2)).is_none());
    }

    #[test]
    fn leaving_the_date_window_for_another_field_or_cell_saves_the_value() {
        let mut h = dates_harness();
        h.bar = Some(String::new());
        h.frame(vec![], Modifiers::NONE);
        h.open_date(0, 2);
        h.click_text("20");
        h.type_text("07");
        assert_eq!(h.editor_text(), Some("2024-03-10 10:07:30.5+03"));
        // a click on another field: the keyboard left the window — the value is written, as when leaving the cell
        let bar = h.last_bar.expect("panel drawn").jump_rect.left_center() - vec2(50.0, 0.0);
        h.click(bar, Modifiers::NONE);
        assert!(h.bar_focused(), "focus is in another field");
        assert!(h.st.editor.is_none());
        assert_eq!(h.st.edits().get(&(0, 2)), Some(&Some("2024-03-10 10:07:30.5+03".into())));

        // a click on another cell from a window field also writes
        h.open_date(3, 2);
        h.click_text("2024");
        h.type_text("2025");
        assert_eq!(h.editor_text(), Some("2025-03-13 10:20:30.5+03"), "the year applies once all four digits are typed");
        h.click(h.cell(0, 0), Modifiers::NONE);
        assert!(h.st.editor.is_none());
        assert_eq!(h.st.edits().get(&(3, 2)), Some(&Some("2025-03-13 10:20:30.5+03".into())));
    }

    #[test]
    fn typing_on_bool_cell_only_selects_until_enter() {
        let mut h = Harness::new();
        h.click(h.cell(0, 3), Modifiers::NONE);
        h.frame(vec![Event::Text("f".into())], Modifiers::NONE);
        assert_eq!(h.st.editor.as_ref().map(|e| e.choice), Some(1), "\"f\" selects false");
        assert!(!h.st.is_dirty(), "typing itself writes nothing");
        h.key(Key::Enter, Modifiers::NONE);
        assert_eq!(h.st.edits().get(&(0, 3)), Some(&Some("f".into())));
        // Esc closes the list without writing
        h.click(h.cell(2, 3), Modifiers::NONE);
        h.frame(vec![Event::Text("0".into())], Modifiers::NONE);
        h.key(Key::Escape, Modifiers::NONE);
        assert!(h.st.editor.is_none());
        assert_eq!(h.st.edits().get(&(2, 3)), None);
    }

    #[test]
    fn tsv_rows() {
        let r = rs();
        assert_eq!(row_tsv(&r, 1), "9\t");
        assert!(all_tsv(&r).starts_with("id\tname\n"));
    }

    #[test]
    fn russian_plural() {
        assert_eq!(rows_count(1), "1 строка");
        assert_eq!(rows_count(3), "3 строки");
        assert_eq!(rows_count(11), "11 строк");
        assert_eq!(rows_count(22), "22 строки");
        assert_eq!(rows_count(92), "92 строки");
        assert_eq!(rows_count(100), "100 строк");
    }

    /// Stand where id is a counter (serial) and in_stock has a default value.
    fn serial_harness() -> Harness {
        let mut h = Harness::new();
        h.target.cols[0].as_mut().unwrap().generated = Generated::Counter;
        h.target.cols[3].as_mut().unwrap().default = Some("false".into());
        h.frame(vec![], Modifiers::NONE);
        h
    }

    impl Harness {
        /// Frames until the smooth scrolling finishes.
        fn settle(&mut self) {
            for _ in 0..20 {
                self.frame(vec![], Modifiers::NONE);
            }
        }

        fn insert_sql(&self) -> Vec<String> {
            self.target.batch(&self.rs, self.st.edits(), self.st.deleted(), &self.st.added_rows())
        }

        /// Where the visible text `s` is on screen — accounting for galley alignment (for right-aligned text, `pos` is the right edge).
        fn text_bounds(&self, s: &str) -> Option<Rect> {
            use egui::epaint::Shape;
            self.shapes.iter().find_map(|c| match &c.shape {
                Shape::Text(t) if t.galley.text() == s => Some(t.galley.rect.translate(t.pos.to_vec2())),
                _ => None,
            })
        }

        /// Type text into the selected cell and write it (Enter).
        fn type_value(&mut self, s: &str) {
            self.frame(vec![Event::Text(s.into())], Modifiers::NONE);
            self.key(Key::Enter, Modifiers::NONE);
        }
    }

    #[test]
    fn alt_insert_adds_a_row_at_the_end_and_shows_what_the_server_assigns() {
        let mut h = serial_harness();
        // by descending id: 104, 103… — a new row is still at the end
        h.st.test_view(&h.rs, None, Some((0, false)));
        h.click(h.cell(1, 2), Modifiers::NONE);
        h.key(Key::Insert, Modifiers::ALT);
        assert_eq!(h.st.add_count(), 1);
        assert_eq!(h.st.order, vec![4, 3, 2, 1, 0, 5]);
        assert_eq!(h.st.visible_rows(), 5, "an unsaved row is not included in the export");
        assert_eq!(h.sel_cell(), Some((5, 1)), "the cursor is in the first manually entered column (id is a counter)");
        assert!(h.st.is_dirty());
        assert_eq!(h.insert_sql(), vec!["INSERT INTO books.books DEFAULT VALUES\nRETURNING id, title, price, in_stock".to_string()]);

        // unspecified cells show what the server will assign; the counter is at the right edge, like numbers
        h.frame(vec![], Modifiers::NONE);
        let row_y = h.cell(5, 0).y;
        let at = |h: &Harness, s: &str| h.text_bounds(s).unwrap_or_else(|| panic!("no {s}"));
        let generated = at(&h, "<generated>");
        assert!((generated.center().y - row_y).abs() < row_h() / 2.0, "in a new row");
        let id_right = h.num_w() + h.st.widths[0];
        assert!(generated.right() > id_right - 12.0 && generated.right() <= id_right, "{generated:?} with the right edge at {id_right}");
        assert!(generated.left() >= h.num_w(), "fits in the column: {generated:?}");
        assert!((at(&h, "<default>").center().x - h.cell(5, 3).x).abs() < h.st.widths[3] / 2.0, "in_stock DEFAULT false");
        assert!((at(&h, "<null>").center().y - row_y).abs() < row_h() / 2.0);

        h.type_value("Новая");
        assert_eq!(h.st.edits().get(&(5, 1)), Some(&Some("Новая".into())));
        assert_eq!(h.st.edit_count(), 0, "new-row values are not result-row edits");
        assert_eq!(h.insert_sql(), vec!["INSERT INTO books.books (title)\nVALUES ('Новая')\nRETURNING id, title, price, in_stock".to_string()]);

        // written: the row is appended to the result with what the server returned, and stays in its place
        let mut saved = h.rs.clone();
        let (removed, added) = h.st.commit_done(&mut saved, |rs, new| {
            assert_eq!(new, &[5]);
            assert_eq!(rs.rows[5], vec![None, Some("Новая".into()), None, None], "before the server reply — what was typed");
            rs.rows[5] = vec![Some("105".into()), Some("Новая".into()), None, Some("f".into())];
        });
        assert_eq!((removed, added), (0, 1));
        assert_eq!(h.st.order, vec![4, 3, 2, 1, 0, 5]);
        assert_eq!((h.st.visible_rows(), h.st.add_count()), (6, 0));
        assert!(!h.st.is_dirty());
        h.rs = saved;
        h.frame(vec![], Modifiers::NONE);
        assert_eq!(h.st.rows_len, 6, "the view is not reset");
        assert!(h.text_rect("105").is_some() && h.text_rect("<generated>").is_none());
    }

    #[test]
    fn ctrl_d_clones_selected_rows_to_the_end_without_counters() {
        let mut h = serial_harness();
        h.click(h.num(1), Modifiers::NONE);
        h.click(h.num(2), Modifiers::SHIFT);
        h.key(Key::D, Modifiers::COMMAND);
        assert_eq!(h.st.add_count(), 2);
        assert_eq!(h.sel_rows(), Some((vec![5, 6], true)), "the copies are selected whole, like the originals");
        assert!(!h.st.edits().contains_key(&(5, 0)), "the counter is not copied — the server will assign it");
        assert_eq!(
            h.insert_sql(),
            vec![
                "INSERT INTO books.books (title, price, in_stock)\nVALUES ('Книга 1', 99.00, FALSE)\nRETURNING id, title, price, in_stock"
                    .to_string(),
                "INSERT INTO books.books (title, price, in_stock)\nVALUES ('Книга 2', 99.00, TRUE)\nRETURNING id, title, price, in_stock".to_string(),
            ]
        );

        // a copy of an edited row — with the edit; a copy of a new row — without what was not specified in it
        h.click(h.cell(0, 1), Modifiers::NONE);
        h.type_value("Правка");
        h.click(h.cell(0, 1), Modifiers::NONE);
        h.key(Key::D, Modifiers::COMMAND);
        assert_eq!(h.st.edits().get(&(7, 1)), Some(&Some("Правка".into())));
        assert_eq!(h.sel_cell(), Some((7, 1)), "the copy is selected, in the same column");
        h.click(h.cell(0, 2), Modifiers::NONE);
        h.key(Key::Insert, Modifiers::ALT);
        h.type_value("Только название");
        h.click(h.cell(8, 2), Modifiers::NONE);
        h.key(Key::D, Modifiers::COMMAND);
        assert_eq!(edit::new_row_values(h.st.edits(), 9), BTreeMap::from([(1, Some("Только название".to_string()))]));
        assert_eq!(h.st.add_count(), 5);

        // Ctrl+Z removes the copies in one step
        h.key(Key::Z, Modifiers::COMMAND);
        assert_eq!(h.st.add_count(), 4);
        assert_eq!(h.st.order.len(), 9);
        for _ in 0..4 {
            h.key(Key::Z, Modifiers::COMMAND);
        }
        assert_eq!(h.st.add_count(), 2, "the edit, the insert, and the copy are all undone");
        h.key(Key::Z, Modifiers::COMMAND);
        h.key(Key::Z, Modifiers::COMMAND);
        assert!(!h.st.is_dirty() && h.st.order.len() == 5);
    }

    #[test]
    fn delete_removes_a_new_row_and_ctrl_z_brings_it_back_with_values() {
        let mut h = serial_harness();
        h.click(h.cell(0, 1), Modifiers::NONE);
        h.key(Key::Insert, Modifiers::ALT);
        h.type_value("x");
        assert_eq!(h.st.edits().get(&(5, 1)), Some(&Some("x".into())));
        // a result row is marked, a new one is removed: it is not in the DB yet
        h.click(h.cell(4, 1), Modifiers::NONE);
        h.click(h.cell(5, 1), Modifiers::SHIFT);
        h.key(Key::Delete, Modifiers::NONE);
        assert_eq!(h.st.add_count(), 0);
        assert_eq!(h.st.deleted().iter().copied().collect::<Vec<_>>(), vec![4]);
        assert!(h.st.edits().is_empty());
        assert_eq!(h.st.order.len(), 5);
        assert_eq!(h.sel_rows(), Some((vec![4], false)), "the selection does not go past the end of the table");

        h.key(Key::Z, Modifiers::COMMAND);
        assert_eq!(h.st.add_count(), 1);
        assert!(h.st.deleted().is_empty());
        assert_eq!(h.st.edits().get(&(5, 1)), Some(&Some("x".into())), "the row came back with what was typed");
        h.key(Key::Z, Modifiers::COMMAND);
        assert!(h.st.edits().is_empty() && h.st.add_count() == 1);
        h.key(Key::Z, Modifiers::COMMAND);
        assert!(!h.st.is_dirty());
        assert_eq!(h.st.order, vec![0, 1, 2, 3, 4]);

        // a removed row leaves a slot (for Ctrl+Z); a new row was removed from the middle of the new-rows list —
        // the rest shift, the editor rides along with its row
        for _ in 0..3 {
            h.key(Key::Insert, Modifiers::ALT);
        }
        assert_eq!(h.st.order, vec![0, 1, 2, 3, 4, 6, 7, 8]);
        h.click(h.cell(7, 1), Modifiers::NONE);
        h.frame(vec![Event::Text("z".into())], Modifiers::NONE);
        assert_eq!(h.st.editor.as_ref().map(|e| e.row), Some(7));
        h.st.toggle_delete(&[7]);
        assert_eq!(h.st.order, vec![0, 1, 2, 3, 4, 6, 8]);
        assert_eq!(h.st.editor.as_ref().map(|e| e.row), Some(6));
        assert_eq!(h.st.added_rows(), vec![6, 8]);
    }

    /// A computed column is edited neither by typing nor by menu; in a new row the server assigns it.
    #[test]
    fn computed_column_is_read_only_and_generated_in_new_rows() {
        let mut h = serial_harness();
        h.target.cols[2].as_mut().unwrap().generated = Generated::Computed;
        h.click(h.cell(0, 2), Modifiers::NONE);
        let out = h.key(Key::Enter, Modifiers::NONE);
        assert!(out.notify.is_some_and(|(m, _)| m.contains("price") && m.contains("вычисляет сервер")));
        assert!(h.st.editor.is_none());
        h.frame(vec![Event::Text("5".into())], Modifiers::NONE);
        assert!(h.st.editor.is_none() && h.st.edits().is_empty());
        h.double_click(h.cell(0, 2));
        assert!(h.st.editor.is_none(), "a double-click shows the value, not the editor");
        h.click(h.num(0), Modifiers::NONE);
        h.key(Key::D, Modifiers::COMMAND);
        assert_eq!(edit::new_row_values(h.st.edits(), 5).keys().copied().collect::<Vec<_>>(), vec![1, 3], "no counter or computed column");
        h.frame(vec![], Modifiers::NONE);
        let generated = h.shapes.iter().filter(|c| matches!(&c.shape, egui::epaint::Shape::Text(t) if t.galley.text() == "<generated>")).count();
        assert_eq!(generated, 2, "id and price");
    }

    /// The bottom of the table is covered by the floating pager: the last and new rows scroll up above it,
    /// and the column widens so that `<generated>` fits entirely (the other widths do not change).
    #[test]
    fn last_and_new_rows_scroll_clear_of_the_pager() {
        let mut h = serial_harness();
        h.rs.rows = (0..80).map(|i| vec![Some(format!("{}", 100 + i)), Some(format!("Книга {i}")), Some("99.00".into()), Some("t".into())]).collect();
        h.st = GridState::new(&h.rs);
        h.st.set_bottom_space(44.0);
        h.settle();
        let pager_top = 700.0 - 44.0;
        h.click(h.cell(0, 1), Modifiers::NONE);
        h.key(Key::End, Modifiers::COMMAND);
        h.settle();
        let last = h.text_bounds("Книга 79").expect("the last row is on screen");
        assert!(last.bottom() <= pager_top, "{last:?} — under the pager");

        let before = h.st.shown_widths.clone();
        h.key(Key::Insert, Modifiers::ALT);
        h.settle();
        let g = h.text_bounds("<generated>").expect("the new row is on screen");
        assert!(g.bottom() <= pager_top, "{g:?} — under the pager");
        let full = h.ctx.fonts_mut(|f| f.layout_no_wrap("<generated>".into(), theme::mono(theme::text_size::BODY), Color32::WHITE).size().x);
        assert!(g.width() >= full - 0.5, "<generated> clipped: {} of {full}", g.width());
        assert!(h.st.shown_widths[0] >= full + CELL_PAD - 0.5 && before[0] < full + CELL_PAD, "{before:?} → {:?}", h.st.shown_widths);
        let same = h.st.shown_widths[1..].iter().zip(&before[1..]).all(|(a, b)| (a - b).abs() < 0.01);
        assert!(same, "the other columns are as they were: {before:?} → {:?}", h.st.shown_widths);
        // upward — as usual: the first row goes to the top, not `pad` rows lower
        h.key(Key::Home, Modifiers::COMMAND);
        h.settle();
        assert!(h.text_bounds("Книга 0").is_some_and(|r| r.top() < row_h() * 2.5));
    }

    #[test]
    fn row_commands_from_toolbar_and_editor() {
        let mut h = serial_harness();
        // with no selection there is nothing to clone or delete, adding is allowed
        h.st.on_row_command(RowCmd::Clone);
        assert!(h.frame(vec![], Modifiers::NONE).notify.is_some_and(|(m, _)| m.contains("клонировать")));
        h.st.on_row_command(RowCmd::Delete);
        assert!(h.frame(vec![], Modifiers::NONE).notify.is_some_and(|(m, _)| m.contains("удалить")));
        h.st.on_row_command(RowCmd::Add);
        h.frame(vec![], Modifiers::NONE);
        assert_eq!((h.st.add_count(), h.sel_cell()), (1, Some((5, 1))));
        assert!(h.st.active, "the panel button makes the table active: typing is possible right away");
        h.st.on_row_command(RowCmd::Clone);
        h.frame(vec![], Modifiers::NONE);
        assert_eq!(h.st.add_count(), 2);
        h.st.on_row_command(RowCmd::Delete);
        h.frame(vec![], Modifiers::NONE);
        assert_eq!(h.st.add_count(), 1);

        // from an open editor: what was typed is written first
        h.click(h.cell(0, 1), Modifiers::NONE);
        h.frame(vec![Event::Text("abc".into())], Modifiers::NONE);
        assert!(h.st.editor.is_some());
        h.key(Key::Insert, Modifiers::ALT);
        assert!(h.st.editor.is_none());
        assert_eq!(h.st.edits().get(&(0, 1)), Some(&Some("abc".into())));
        assert_eq!(h.st.add_count(), 2);
        // an invalid editor value — the row is not added
        h.click(h.cell(0, 2), Modifiers::NONE);
        h.frame(vec![Event::Text("abc".into())], Modifiers::NONE);
        h.key(Key::Insert, Modifiers::ALT);
        assert!(h.st.editor.is_some());
        assert_eq!(h.st.add_count(), 2);
        h.key(Key::Escape, Modifiers::NONE);

        // while writing — nothing
        h.st.set_committing(true);
        let out = h.key(Key::Insert, Modifiers::ALT);
        assert!(out.notify.is_some_and(|(m, _)| m.contains("записываются")));
        assert_eq!(h.st.add_count(), 2);
        h.st.set_committing(false);
        h.st.revert_all();
        assert!(!h.st.is_dirty() && h.st.order.len() == 5);
    }

    #[test]
    fn paste_fills_a_block_and_adds_rows() {
        let mut h = Harness::new();
        h.click(h.cell(3, 1), Modifiers::NONE);
        // a 3×2 block from Excel: two rows to the end of the table, the third is new
        let out = h.frame(vec![Event::Paste("A\t1.5\nB\t2\nC\t3\n".into())], Modifiers::NONE);
        let (msg, err) = out.notify.expect("a paste message");
        assert!(!err && msg.contains('6') && msg.contains("добавлено строк: 1"), "{msg}");
        assert_eq!(h.st.edits().get(&(3, 1)), Some(&Some("A".into())));
        assert_eq!(h.st.edits().get(&(4, 1)), Some(&Some("B".into())));
        assert_eq!(h.st.edits().get(&(5, 1)), Some(&Some("C".into())));
        assert!(h.st.edits().contains_key(&(3, 2)) && h.st.edits().contains_key(&(5, 2)));
        assert_eq!(h.st.add_count(), 1);
        // one Ctrl+Z operation — both the values and the new row
        h.key(Key::Z, Modifiers::COMMAND);
        assert!(!h.st.is_dirty() && h.st.add_count() == 0);

        // a value does not fit the column — nothing changes
        h.click(h.cell(0, 2), Modifiers::NONE);
        let out = h.frame(vec![Event::Paste("1\nabc".into())], Modifiers::NONE);
        assert!(out.notify.is_some_and(|(m, e)| e && m.contains("Строка 2")));
        assert!(!h.st.is_dirty());
        // there is no room right of the last column
        h.click(h.cell(0, 3), Modifiers::NONE);
        let out = h.frame(vec![Event::Paste("t\tf".into())], Modifiers::NONE);
        assert!(out.notify.is_some_and(|(m, e)| e && m.contains("шире")));
        // one value — into all selected cells
        h.click(h.cell(0, 1), Modifiers::NONE);
        h.click(h.cell(2, 1), Modifiers::SHIFT);
        h.frame(vec![Event::Paste("Z".into())], Modifiers::NONE);
        assert_eq!(h.st.edits().len(), 3);
        assert!(h.st.edits().values().all(|v| v.as_deref() == Some("Z")));
    }

    #[test]
    fn copy_takes_raw_value_or_tsv_of_shown_columns() {
        let mut h = Harness::new();
        h.st.set_cell(&h.rs, &h.target, h.st.generation, 1, 1, Some("tab\there")).unwrap();
        h.click(h.cell(1, 1), Modifiers::NONE);
        assert_eq!(h.st.selection_text(&h.rs), "tab\there", "one value — as is");
        h.click(h.cell(2, 1), Modifiers::SHIFT);
        assert_eq!(h.st.selection_text(&h.rs), "\"tab\there\"\nКнига 2", "several — TSV as Excel reads it");
        // a hidden column is not copied; "Copy as" — values with edits
        assert!(h.st.hide_col(2, 4));
        h.click(h.num(1), Modifiers::NONE);
        let row = h.st.selection_text(&h.rs);
        assert!(row.starts_with("101\t\"tab\there\"\t") && row.matches('\t').count() == 3, "{row}");
        let copy = h.st.copy_as(&h.rs, CopyFormat::Json).unwrap();
        assert_eq!(copy.columns, vec![0, 1, 3]);
        assert_eq!(copy.rows[0][1].as_deref(), Some("tab\there"));
    }

    #[test]
    fn columns_hide_and_move() {
        let mut h = Harness::new();
        assert!(h.st.hide_col(1, 4));
        assert_eq!(h.st.visible_cols(4), vec![0, 2, 3]);
        assert_eq!(h.st.hidden_count(), 1);
        h.st.move_col(3, Some(0), 4);
        assert_eq!(h.st.visible_cols(4), vec![3, 0, 2]);
        assert!(h.st.all_text(&h.rs).starts_with("in_stock\tid\tprice\n"));
        h.frame(vec![], Modifiers::NONE);
        assert!(h.text_rect("title").is_none(), "the hidden column is not on screen");
        assert!(h.text_x("in_stock").unwrap() < h.text_x("id").unwrap(), "the moved column is first");
        // arrows walk over the on-screen columns
        h.click(pos2(h.text_rect("in_stock").unwrap().center().x, h.cell(0, 0).y), Modifiers::NONE);
        assert_eq!(h.sel_cell(), Some((0, 3)));
        h.key(Key::ArrowRight, Modifiers::NONE);
        assert_eq!(h.sel_cell(), Some((0, 0)));
        h.key(Key::End, Modifiers::NONE);
        assert_eq!(h.sel_cell(), Some((0, 2)));
        // the last visible column cannot be hidden; "Show all" returns the hidden ones to their places
        assert!(h.st.hide_col(0, 4) && h.st.hide_col(2, 4));
        assert!(!h.st.hide_col(3, 4));
        h.st.show_all_cols(4);
        assert_eq!(h.st.visible_cols(4), vec![3, 0, 1, 2]);
    }

    #[test]
    fn header_drag_moves_a_column() {
        let mut h = Harness::new();
        let from = h.text_rect("price").unwrap().center();
        let to = pos2(h.num_w() + 6.0, from.y);
        let press = |pos, pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        h.frame(vec![Event::PointerMoved(from)], Modifiers::NONE);
        h.frame(vec![press(from, true)], Modifiers::NONE);
        for i in 1..=6 {
            let p = from + (to - from) * (i as f32 / 6.0);
            h.frame(vec![Event::PointerMoved(p)], Modifiers::NONE);
        }
        h.frame(vec![press(to, false)], Modifiers::NONE);
        h.frame(vec![], Modifiers::NONE);
        assert_eq!(h.st.visible_cols(4), vec![2, 0, 1, 3]);
        assert!(h.st.sort.is_empty(), "dragging is not a click: sorting did not engage");
    }

    #[test]
    fn shift_click_sorts_by_several_columns() {
        let mut h = Harness::new();
        h.click(h.text_rect("in_stock").unwrap().center(), Modifiers::NONE);
        assert_eq!(h.st.sort, vec![(3, true)]);
        h.click(h.text_rect("id").unwrap().center(), Modifiers::SHIFT);
        assert_eq!(h.st.sort, vec![(3, true), (0, true)]);
        assert_eq!(h.st.order, vec![1, 3, 0, 2, 4], "f, then t; within — by id");
        h.click(h.text_rect("id").unwrap().center(), Modifiers::SHIFT);
        assert_eq!(h.st.sort, vec![(3, true), (0, false)]);
        assert_eq!(h.st.order, vec![3, 1, 4, 2, 0]);
        // headers show the column's number in the sort
        assert!(h.text_rect("2").is_some());
        // a click without Shift — by one column again
        h.click(h.text_rect("title").unwrap().center(), Modifiers::NONE);
        assert_eq!(h.st.sort, vec![(1, true)]);
    }

    #[test]
    fn selection_summary_sums_numbers() {
        let mut h = Harness::new();
        h.click(h.cell(0, 2), Modifiers::NONE);
        assert_eq!(h.st.selection_summary(&h.rs), None, "one cell — no summary");
        h.click(h.cell(4, 2), Modifiers::SHIFT);
        let text = h.st.selection_summary(&h.rs).unwrap();
        assert!(text.contains("Кол-во: 5") && text.contains("Сумма: 495.00"), "{text}");
        h.frame(vec![], Modifiers::NONE);
        assert!(h.shapes.iter().any(|c| matches!(&c.shape, egui::epaint::Shape::Text(t) if t.galley.text().contains("495.00"))), "summary drawn");
        // the text — count and NULL only
        h.st.set_cell(&h.rs, &h.target, h.st.generation, 0, 1, None).unwrap();
        h.click(h.cell(0, 1), Modifiers::NONE);
        h.click(h.cell(2, 1), Modifiers::SHIFT);
        let text = h.st.selection_summary(&h.rs).unwrap();
        assert!(text.contains("Кол-во: 3") && text.contains("NULL: 1") && !text.contains("Сумма"), "{text}");
    }

    #[test]
    fn record_view_swaps_rows_and_columns() {
        let mut h = Harness::new();
        h.click(h.cell(0, 0), Modifiers::NONE);
        h.st.toggle_transposed();
        assert!(h.st.is_transposed());
        h.frame(vec![], Modifiers::NONE);
        assert!(h.text_rect("Книга 3").is_some(), "records as columns");
        // down — the next field, right — the next record
        h.key(Key::ArrowDown, Modifiers::NONE);
        assert_eq!(h.sel_cell(), Some((0, 1)));
        h.key(Key::ArrowRight, Modifiers::NONE);
        assert_eq!(h.sel_cell(), Some((1, 1)));
        // typing does not open an in-cell editor, Enter and Shift+Enter — the value window
        h.frame(vec![Event::Text("x".into())], Modifiers::NONE);
        assert!(h.st.editor.is_none() && !h.st.is_dirty());
        let out = h.key(Key::Enter, Modifiers::SHIFT);
        let v = out.open_value.expect("value window");
        assert_eq!((v.column.as_str(), v.value.as_deref(), v.cell), ("title", Some("Книга 1"), Some((1, 1))));
        h.st.toggle_transposed();
        h.frame(vec![], Modifiers::NONE);
        assert_eq!(h.sel_cell(), Some((1, 1)), "the selection is the same in both views");
    }

    #[test]
    fn value_window_writes_like_the_cell_editor() {
        let mut h = Harness::new();
        let generation = h.st.generation;
        h.st.set_cell(&h.rs, &h.target, generation, 0, 1, Some("строка 1\nстрока 2")).unwrap();
        assert_eq!(h.st.edits().get(&(0, 1)), Some(&Some("строка 1\nстрока 2".into())));
        h.st.set_cell(&h.rs, &h.target, generation, 1, 1, Some("")).unwrap();
        assert_eq!(h.st.edits().get(&(1, 1)), Some(&Some(String::new())), "an empty string is not NULL");
        assert!(h.st.set_cell(&h.rs, &h.target, generation, 0, 3, None).unwrap_err().contains("NULL"));
        assert!(h.st.set_cell(&h.rs, &h.target, generation, 0, 2, Some("abc")).is_err());
        assert!(h.st.set_cell(&h.rs, &h.target, generation + 1, 0, 1, Some("x")).unwrap_err().contains("обновились"));
        // the value window from the menu and Shift+Enter; for a JSON column — indented
        h.click(h.cell(2, 1), Modifiers::NONE);
        let out = h.key(Key::Enter, Modifiers::SHIFT);
        assert!(out.open_value.is_some_and(|v| v.cell == Some((2, 1)) && v.nullable && !v.json));
    }

    #[test]
    fn ctrl_b_follows_a_foreign_key() {
        let mut h = Harness::new();
        h.st.set_links(vec![Link { cols: vec![0], schema: "books".into(), table: "authors".into(), other: vec!["id".into()], incoming: false }]);
        assert_eq!(h.st.links().len(), 1);
        h.click(h.cell(2, 0), Modifiers::NONE);
        let out = h.key(Key::B, Modifiers::COMMAND);
        assert_eq!(out.goto, Some(Goto { schema: "books".into(), table: "authors".into(), filter: vec![("id".into(), "102".into())] }));
        h.click(h.cell(2, 1), Modifiers::NONE);
        let out = h.key(Key::B, Modifiers::COMMAND);
        assert!(out.goto.is_none() && out.notify.is_some_and(|(m, _)| m.contains("внешнего ключа")));
    }
}
