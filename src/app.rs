//! Application state, database event handling and user actions.

use crate::complete::{self, Need};
use crate::config::{
    self, Appearance, ConnColor, ConnectionConfig, DriverKind, OpenScript, SavedScript, SchemaSwitch, SessionMode, SshConfig, SslMode, Store, TxMode,
};
use crate::db::{
    self, Canceller, Cell, ColumnInfo, ConnId, ConnectSpec, ConsoleRun, Event, ExecOutcome, ForeignKey, Payload, ReqId, Request, ResultSet,
    SchemaObjects, SourceOf, TableDetails, TableInfo, TableKind, Waker, search,
};
use crate::edit::{self, EditTarget, ValueKind};
use crate::export;
use crate::i18n::Languages;
use crate::secrets;
use crate::sql::{self, Dialect};
use crate::sqlgen;
use crate::ui::conn_dialog::{ConnDialog, DialogResult};
use crate::ui::export_dialog::{ExportDialog, PREVIEW_ROWS, Source};
use crate::ui::grid::{self, GridState, rows_count};
use crate::ui::import_dialog::{self, ImportDialog};
use crate::ui::theme_file::{self, Themes};
use crate::ui::toast::{Level, ToastAction, Toasts};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

pub type TabId = u64;

pub enum Loadable<T> {
    NotLoaded,
    Loading,
    Loaded(T),
    Failed(String),
}

impl<T> Loadable<T> {
    pub fn is_not_loaded(&self) -> bool {
        matches!(self, Loadable::NotLoaded)
    }
}

pub struct SchemaNode {
    pub name: String,
    pub tables: Loadable<Vec<TableNode>>,
    /// Functions, procedures and sequences
    pub objects: Loadable<SchemaObjects>,
}

impl SchemaNode {
    pub fn new(name: String) -> Self {
        Self { name, tables: Loadable::NotLoaded, objects: Loadable::NotLoaded }
    }
}

pub struct TableNode {
    pub info: TableInfo,
    pub columns: Loadable<Vec<ColumnInfo>>,
    /// Indexes, foreign keys (both directions) and triggers
    pub details: Loadable<TableDetails>,
}

impl TableNode {
    pub fn new(info: TableInfo) -> Self {
        Self { info, columns: Loadable::NotLoaded, details: Loadable::NotLoaded }
    }
}

#[derive(Clone, PartialEq)]
pub enum ConnStatus {
    Disconnected,
    Connecting,
    Connected,
    Failed(String),
}

pub struct ConnRuntime {
    pub status: ConnStatus,
    pub session: Option<ConnId>,
    pub tx: Option<Sender<Request>>,
    pub canceller: Option<Canceller>,
    pub version: String,
    pub default_schema: Option<String>,
    pub schemas: Loadable<Vec<SchemaNode>>,
    /// Password for this run: entered on connect or in the dialog, or read from the keychain
    pub session_password: Option<String>,
    /// Password entered in the prompt for a connection with "save password": stored in the keychain after a successful login
    pub remember_password: bool,
    /// SSL client key password for this run
    pub key_password: Option<String>,
    /// SSL key password entered in the prompt: stored in the keychain after a successful login
    pub remember_key: bool,
    /// SSH password entered in the prompt: stored in the keychain after a successful login
    pub remember_ssh: bool,
    /// A transaction is open in the main session (per the last server response)
    pub in_tx: bool,
    /// The main session's transaction was opened by this tab's edit write (manual commit): closing the tab rolls it back
    pub tx_owner: Option<TabId>,
    /// Extra sessions: for reading schema and for consoles with their own session
    pub side: HashMap<Route, SideSession>,
    /// What we connected with: extra sessions open with the same passwords
    spec: Option<ConnectSpec>,
    /// Autocomplete tried to connect on its own but needs a password: it won't try again until a manual connect
    needs_login: bool,
}

/// Which connection session runs a query. How many there really are is decided by the connection's
/// session mode: in "single session" mode everything goes to the main one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Route {
    Main,
    /// Schema reading: tree, columns, DDL
    Meta,
    /// Console session
    Console(TabId),
    /// Value search across the database: slow, so always in its own session (except in-memory databases)
    Search,
    /// File import: slow and with its own transaction, so also in its own session (except in-memory databases)
    Import,
}

/// An extra connection session.
pub struct SideSession {
    pub session: ConnId,
    pub tx: Sender<Request>,
    pub canceller: Option<Canceller>,
    pub connected: bool,
    /// A transaction is open (per the last server response)
    pub in_tx: bool,
    /// The transaction was opened by this tab's edit write (manual commit)
    pub tx_owner: Option<TabId>,
}

impl Default for ConnRuntime {
    fn default() -> Self {
        Self {
            status: ConnStatus::Disconnected,
            session: None,
            tx: None,
            canceller: None,
            version: String::new(),
            default_schema: None,
            schemas: Loadable::NotLoaded,
            session_password: None,
            remember_password: false,
            key_password: None,
            remember_key: false,
            remember_ssh: false,
            in_tx: false,
            tx_owner: None,
            side: HashMap::new(),
            spec: None,
            needs_login: false,
        }
    }
}

impl ConnRuntime {
    /// Autocomplete state. Not-yet-loaded parts are loaded; autocomplete opens a closed connection itself,
    /// but never shows a password prompt mid-typing: it asks the user to connect.
    fn meta<'a, T, U>(&self, l: &'a Loadable<T>, f: impl FnOnce(&'a T) -> complete::Meta<U>) -> complete::Meta<U> {
        match (l, &self.status) {
            (Loadable::Loaded(v), _) => f(v),
            (Loadable::Loading, _) | (Loadable::NotLoaded, ConnStatus::Connecting) => complete::Meta::Loading,
            (Loadable::NotLoaded, ConnStatus::Connected) => complete::Meta::Missing,
            (Loadable::NotLoaded, ConnStatus::Disconnected) if self.needs_login => complete::Meta::Login,
            (Loadable::NotLoaded, ConnStatus::Disconnected) => complete::Meta::Offline,
            _ => complete::Meta::Unavailable,
        }
    }
}

/// Editor autocomplete takes metadata from the same tree as the navigator.
impl complete::Catalog for ConnRuntime {
    fn default_schema(&self) -> Option<&str> {
        self.default_schema.as_deref()
    }

    fn schemas(&self) -> complete::Meta<Vec<&str>> {
        self.meta(&self.schemas, |list| complete::Meta::Ready(list.iter().map(|s| s.name.as_str()).collect()))
    }

    fn tables(&self, schema: &str) -> complete::Meta<Vec<&TableInfo>> {
        self.meta(&self.schemas, |list| match list.iter().find(|s| s.name == schema) {
            Some(s) => self.meta(&s.tables, |t| complete::Meta::Ready(t.iter().map(|t| &t.info).collect())),
            None => complete::Meta::Unavailable,
        })
    }

    fn columns(&self, schema: &str, table: &str) -> complete::Meta<&[ColumnInfo]> {
        self.meta(&self.schemas, |list| match list.iter().find(|s| s.name == schema) {
            Some(s) => self.meta(&s.tables, |tables| match tables.iter().find(|t| t.info.name == table) {
                Some(t) => self.meta(&t.columns, |c| complete::Meta::Ready(c.as_slice())),
                None => complete::Meta::Unavailable,
            }),
            None => complete::Meta::Unavailable,
        })
    }

    fn foreign_keys(&self, schema: &str, table: &str) -> complete::Meta<&[ForeignKey]> {
        self.meta(&self.schemas, |list| match list.iter().find(|s| s.name == schema) {
            Some(s) => self.meta(&s.tables, |tables| match tables.iter().find(|t| t.info.name == table) {
                Some(t) => self.meta(&t.details, |d| complete::Meta::Ready(d.foreign_keys.as_slice())),
                None => complete::Meta::Unavailable,
            }),
            None => complete::Meta::Unavailable,
        })
    }
}

/// Marker for the last execution in the editor: a check/cross in the gutter and the time next to the query.
#[derive(Clone, Copy)]
pub struct ExecMarker {
    pub start_byte: usize,
    pub elapsed: Duration,
    pub ok: bool,
}

/// What to run in the console: queries, their names (from comments) and the position of the first in the text.
#[derive(Default)]
pub struct RunRequest {
    pub statements: Vec<String>,
    pub titles: Vec<Option<String>>,
    pub start: Option<usize>,
    /// Where each query starts in the console text (for marking the error position)
    pub offsets: Vec<usize>,
    /// Queries before parameter substitution (these are what history remembers); empty means there was nothing to substitute
    pub originals: Vec<String>,
    /// Parameter substitutions in each query, to map the error position back to the source text
    pub subs: Vec<sql::Subs>,
    /// Parameter values (`:id`, `?`, `${name}`) have been asked for
    pub params_done: bool,
    /// Running DELETE / UPDATE without WHERE is confirmed
    pub confirmed: bool,
    /// Build the plan of the first query (EXPLAIN) instead of running it: `Some(true)` with execution (ANALYZE)
    pub explain: Option<bool>,
}

/// Error position of the last run in the console text: a wavy line, with the message on hover.
#[derive(Clone)]
pub struct ErrorMark {
    pub pos: usize,
    pub message: String,
}

/// Query parameter values before running.
pub struct ParamsPrompt {
    pub tab: TabId,
    pub run: RunRequest,
    /// Names in order of appearance, without duplicates
    pub names: Vec<String>,
    pub values: Vec<String>,
    /// Focus the first field once, on open
    pub focus: bool,
}

/// Confirmation for DELETE / UPDATE without WHERE: it will change every row of the table.
pub struct UnsafeConfirm {
    pub tab: TabId,
    pub run: RunRequest,
    /// The statement and table of each such query
    pub writes: Vec<(String, String)>,
}

/// Where the value window writes the changed value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ValueTarget {
    pub tab: TabId,
    /// Console result; `None` means a table tab
    pub result: Option<u64>,
    /// Data row and result column
    pub row: usize,
    pub col: usize,
    /// Table data generation at the time the window opened: if it changed, the row may be different now
    pub generation: u64,
}

/// Cell value window (Shift+Enter): long text and JSON, with wrapping, indentation and editing.
pub struct ValueWindow {
    pub column: String,
    pub text: String,
    /// Value is NULL (checkbox in the window)
    pub null: bool,
    /// How the value looked on open (with JSON indentation): if unchanged, nothing is written
    pub shown: String,
    pub was_null: bool,
    /// The original value was single-line JSON, so write it back as a single line too
    pub compact_json: bool,
    /// `None` means view only
    pub target: Option<ValueTarget>,
    pub nullable: bool,
    pub wrap: bool,
    pub error: Option<String>,
    /// Focus the field once, on open
    pub focus: bool,
}

impl ValueWindow {
    /// `json` means a JSON column: the value is shown indented right away.
    pub fn new(column: String, value: Cell, target: Option<ValueTarget>, nullable: bool, json: bool) -> Self {
        let raw = value.clone().unwrap_or_default();
        let pretty = (json || raw.trim_start().starts_with(['{', '['])).then(|| crate::gridops::json_pretty(&raw)).flatten();
        let compact_json = pretty.is_some() && !raw.contains('\n');
        let text = pretty.unwrap_or(raw);
        Self {
            column,
            shown: text.clone(),
            text,
            null: value.is_none(),
            was_null: value.is_none(),
            compact_json,
            target,
            nullable,
            wrap: true,
            error: None,
            focus: true,
        }
    }

    pub fn changed(&self) -> bool {
        self.null != self.was_null || (!self.null && self.text != self.shown)
    }

    /// What to write into the cell: `None` means NULL. JSON that was single-line is written as a single line.
    pub fn value(&self) -> Option<String> {
        if self.null {
            return None;
        }
        Some(if self.compact_json { crate::gridops::json_compact(&self.text).unwrap_or_else(|| self.text.clone()) } else { self.text.clone() })
    }
}

/// WHERE condition for a foreign-key jump: `a = '1' AND b = 'x'`. Values are string literals:
/// the database casts them to the column type itself (in PostgreSQL an untyped literal fits numbers and uuid alike),
/// while an unquoted number would compare with a text column as a number ('007' = 7).
pub fn key_filter(d: Dialect, filter: &[(String, String)]) -> String {
    filter
        .iter()
        .map(|(c, v)| format!("{} = {}", edit::ident(d, c), edit::literal(d, &ValueKind::Text, &Some(v.clone()))))
        .collect::<Vec<_>>()
        .join(" AND ")
}

/// Query history window (Ctrl+Alt+E).
#[derive(Default)]
pub struct HistoryWindow {
    pub filter: String,
    /// Queries from all connections, not only the active console's connection
    pub all_conns: bool,
    /// Selected entry (index into `History::entries`)
    pub selected: Option<usize>,
    pub focus: bool,
    /// "Clear history" was pressed once; a second press clears it
    pub confirm_clear: bool,
}

/// Jump to a table by name (Ctrl+N).
#[derive(Default)]
pub struct GotoTable {
    pub query: String,
    pub selected: usize,
    pub focus: bool,
}

static RESULT_ID: AtomicU64 = AtomicU64::new(1);

/// Result tab in the bottom panel.
pub struct ResultTab {
    pub id: u64,
    /// Connection the result came from: paging and edits go there too,
    /// even if the console was later switched to another connection
    pub conn: ConnId,
    /// Session the rows were read in.
    pub session: Option<ConnId>,
    pub title: String,
    pub rs: ResultSet,
    pub grid: GridState,
    /// The next query does not replace a pinned tab
    pub pinned: bool,
    /// First row of the current page
    pub offset: usize,
    /// Rows per page; 0 means all rows
    pub page_size: usize,
    pub total: Option<u64>,
    pub loading: Option<Instant>,
    pub error: Option<String>,
    /// Whether the result is editable: source table and its columns (`Failed` is the read-only reason)
    pub edit: Loadable<EditTarget>,
    /// Foreign keys of the source table (read together with it): jumps to related rows
    pub fks: Option<Vec<crate::db::ForeignKey>>,
}

impl ResultTab {
    fn new(title: String, rs: ResultSet, page_size: usize, conn: ConnId) -> Self {
        let total = (!rs.truncated).then_some(rs.rows.len() as u64);
        Self {
            id: RESULT_ID.fetch_add(1, AtomicOrdering::Relaxed),
            conn,
            session: None,
            title,
            grid: GridState::new(&rs),
            rs,
            pinned: false,
            offset: 0,
            page_size,
            total,
            loading: None,
            error: None,
            edit: Loadable::NotLoaded,
            fks: None,
        }
    }
}

/// Preview window for changes before writing to the database.
pub struct EditPreview {
    pub tab: TabId,
    /// SQL console result tab; `None` means table tab data
    pub result: Option<u64>,
    pub dialect: Dialect,
    /// Where the changes go: "connection → schema.table"
    pub target: String,
    /// Production database (red marker): writing is only possible from here
    pub prod: bool,
    pub sql: String,
    pub statements: usize,
    /// How many rows the batch deletes (deletion cannot be undone, and the window warns about it)
    pub deletes: usize,
    /// Changes sent, waiting for a response
    pub busy: bool,
    pub error: Option<String>,
}

pub struct LogLine {
    pub time: String,
    pub text: String,
    pub ok: bool,
}

pub struct SqlTab {
    pub title: String,
    pub text: String,
    pub running: Option<(ReqId, Instant)>,
    pub run_start: Option<usize>,
    pub run_titles: Vec<Option<String>>,
    pub results: Vec<ResultTab>,
    pub active: usize,
    /// The "Output" tab (log) is shown instead of the result
    pub show_log: bool,
    /// Results panel hidden (the dash in its header or Ctrl+R). Results stay: the panel
    /// comes back with Ctrl+R or the next run
    pub results_hidden: bool,
    pub log: Vec<LogLine>,
    pub exec_marker: Option<ExecMarker>,
    pub cursor_lc: (usize, usize),
    pub error: Option<String>,
    pub max_rows: usize,
    /// Script file: the text is saved there automatically. `None` means an old script that lives in the config
    pub file: Option<PathBuf>,
    /// Text currently in the file: differs from `text` means there is something to save
    pub saved: String,
    /// Console schema (chosen in the panel or made current after a run); `None` means the connection's default schema
    pub schema: Option<String>,
    /// Console transaction mode chosen in its panel; `None` means as in the connection settings.
    /// Not persisted: after a restart the connection mode applies again
    pub tx: Option<TxMode>,
    /// Transaction mode for edits in console results; `None` means as in the connection settings
    pub result_tx: Option<TxMode>,
    /// Queries of the running execution: where each starts in the text and what was substituted for parameters.
    /// Reset when the text is edited: the error position can no longer be found
    pub run_spans: Vec<(usize, sql::Subs)>,
    /// Where the last run's error is in the text
    pub error_mark: Option<ErrorMark>,
    /// Query plan (the "Plan" tab of the results panel)
    pub plan: PlanState,
    /// The "Plan" tab is shown instead of the result or log
    pub show_plan: bool,
}

/// Console query plan: the latest and previous (for before/after comparison) and its tab state.
#[derive(Default)]
pub struct PlanState {
    pub current: Option<Box<crate::explain::Plan>>,
    pub previous: Option<Box<crate::explain::Plan>>,
    /// Error of the last build (the previous plan stays for comparison)
    pub error: Option<String>,
    /// Where the plan query started in the console text, for "Find in query"
    pub offset: Option<usize>,
    /// The same for the running build
    pub pending_offset: Option<usize>,
    /// Build with query execution (ANALYZE); chosen in the plan panel and applies to Ctrl+Shift+E
    pub analyze: bool,
    pub selected: Option<usize>,
    pub collapsed: HashSet<usize>,
    /// Comparison with the previous plan instead of the tree
    pub compare: bool,
    /// Raw server response instead of the tree
    pub raw: bool,
}

impl PlanState {
    pub fn has_any(&self) -> bool {
        self.current.is_some() || self.error.is_some()
    }
}

/// The console session as seen by its panel: transaction and schema.
pub struct ConsoleState {
    pub conn: ConnId,
    pub connected: bool,
    /// Console transaction mode (chosen in the panel or from the connection)
    pub tx: TxMode,
    pub in_tx: bool,
    pub switch: SchemaSwitch,
    /// Connection schemas, if already read
    pub schemas: Option<Vec<String>>,
    pub schema: Option<String>,
}

/// Transaction for the data panel (console result, table tab): edit write mode
/// and whether a transaction is open in the session the data was read in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DataTx {
    pub mode: TxMode,
    pub in_tx: bool,
}

/// Which panel controls the transaction: the console (session running its script) or the data (session that read it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TxPanel {
    Console,
    /// Console result (`Some(id)`) or table tab (`None`)
    Data(Option<u64>),
}

impl SqlTab {
    /// A script read from a file.
    pub fn from_file(path: PathBuf, text: String) -> Self {
        let mut s = Self::new(crate::scripts::title_of(&path), text.clone());
        s.file = Some(path);
        s.saved = text;
        s
    }

    pub fn new(title: String, text: String) -> Self {
        Self {
            title,
            text,
            running: None,
            run_start: None,
            run_titles: Vec::new(),
            results: Vec::new(),
            active: 0,
            show_log: false,
            results_hidden: false,
            log: Vec::new(),
            exec_marker: None,
            cursor_lc: (1, 1),
            error: None,
            max_rows: 500,
            file: None,
            saved: String::new(),
            schema: None,
            tx: None,
            result_tx: None,
            run_spans: Vec::new(),
            error_mark: None,
            plan: PlanState::default(),
            show_plan: false,
        }
    }

    /// There is something to show in the results panel: a query is running, or there are results, an error or a log.
    pub fn has_output(&self) -> bool {
        self.running.is_some() || !self.results.is_empty() || self.error.is_some() || !self.log.is_empty() || self.plan.has_any()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TableView {
    Data,
    Columns,
    Ddl,
}

pub struct TableTab {
    pub schema: String,
    pub table: String,
    pub kind: TableKind,
    pub view: TableView,
    pub data: Loadable<ResultSet>,
    pub grid: GridState,
    pub page: usize,
    pub page_size: usize,
    pub has_next: bool,
    pub filter: String,
    pub applied_filter: String,
    /// Server-side sorting: (column, ascending), in ORDER BY order
    pub order: Vec<(String, bool)>,
    /// Table foreign keys, outgoing and incoming (jumps to related rows)
    pub fks: Loadable<Vec<crate::db::ForeignKey>>,
    pub count: Option<Result<String, String>>,
    /// Jump to the last page after counting rows
    pub goto_last: bool,
    pub columns: Loadable<Vec<ColumnInfo>>,
    pub cols_grid: GridState,
    pub ddl: Loadable<String>,
    pub running: Option<(ReqId, Instant)>,
    /// Where to write data edits (computed once both data and columns are loaded)
    pub edit: Option<Result<EditTarget, String>>,
    pub session: Option<ConnId>,
    /// Transaction mode for edits chosen in the panel; `None` means as in the connection settings
    pub tx: Option<TxMode>,
}

impl TableTab {
    /// New table tab: `filter` is the WHERE condition it opens with (empty means all rows).
    pub fn new(schema: String, table: String, kind: TableKind, view: TableView, filter: String) -> Self {
        TableTab {
            schema,
            table,
            kind,
            view,
            data: Loadable::NotLoaded,
            grid: GridState::default(),
            page: 0,
            page_size: 200,
            has_next: false,
            filter,
            applied_filter: String::new(),
            order: Vec::new(),
            fks: Loadable::NotLoaded,
            count: None,
            goto_last: false,
            columns: Loadable::NotLoaded,
            cols_grid: GridState::default(),
            ddl: Loadable::NotLoaded,
            running: None,
            edit: None,
            session: None,
            tx: None,
        }
    }

    /// Row relations of this table by foreign keys, in the columns of the loaded data.
    /// A relation whose columns are missing from the data is not shown.
    pub fn links(&self, d: Dialect) -> Vec<grid::Link> {
        let (Loadable::Loaded(fks), Loadable::Loaded(rs)) = (&self.fks, &self.data) else { return Vec::new() };
        let names: Vec<Option<&str>> = rs.columns.iter().map(|c| Some(c.as_str())).collect();
        fk_links(d, &self.schema, &self.table, &names, fks)
    }
}

/// Foreign-key relations for result columns from table `schema.table`: `names` is the table column
/// for each result column (`None` means an expression). A relation only appears if all key columns are in the result.
pub fn fk_links(d: Dialect, schema: &str, table: &str, names: &[Option<&str>], fks: &[crate::db::ForeignKey]) -> Vec<grid::Link> {
    let same = |a: &str, b: &str| if d == Dialect::Postgres { a == b } else { a.eq_ignore_ascii_case(b) };
    let pos = |name: &String| names.iter().position(|c| c.is_some_and(|c| same(c, name)));
    let mut out = Vec::new();
    for fk in fks {
        if same(&fk.schema, schema)
            && same(&fk.table, table)
            && let Some(cols) = fk.columns.iter().map(pos).collect::<Option<Vec<_>>>()
        {
            out.push(grid::Link { cols, schema: fk.ref_schema.clone(), table: fk.ref_table.clone(), other: fk.ref_columns.clone(), incoming: false });
        }
        if same(&fk.ref_schema, schema)
            && same(&fk.ref_table, table)
            && let Some(cols) = fk.ref_columns.iter().map(pos).collect::<Option<Vec<_>>>()
        {
            out.push(grid::Link { cols, schema: fk.schema.clone(), table: fk.table.clone(), other: fk.columns.clone(), incoming: true });
        }
    }
    out
}

/// Console result relations, by the table its edits are written to.
fn result_links(d: Dialect, target: &EditTarget, fks: &[crate::db::ForeignKey]) -> Vec<grid::Link> {
    let names: Vec<Option<&str>> = target.cols.iter().map(|c| c.as_ref().map(|c| c.name.as_str())).collect();
    fk_links(d, &target.schema, &target.table, &names, fks)
}

// TableTab is much larger than SqlTab, but boxing it would touch every pattern match on this enum.
#[allow(clippy::large_enum_variant)]
pub enum TabKind {
    Sql(SqlTab),
    Table(TableTab),
}

pub struct Tab {
    pub id: TabId,
    pub conn: Option<ConnId>,
    pub kind: TabKind,
}

impl Tab {
    pub fn title(&self) -> String {
        match &self.kind {
            TabKind::Sql(s) => s.title.clone(),
            TabKind::Table(t) => t.table.clone(),
        }
    }
    pub fn is_running(&self) -> bool {
        match &self.kind {
            TabKind::Sql(s) => s.running.is_some() || s.results.iter().any(|r| r.loading.is_some() || r.grid.is_committing()),
            TabKind::Table(t) => t.running.is_some() || t.grid.is_committing(),
        }
    }
}

enum Pending {
    Schemas,
    Tables(String),
    Columns(String, String),
    Sql(TabId),
    /// Console query plan
    Plan(TabId),
    TableData(TabId),
    TableCount(TabId),
    TableColumns(TabId),
    /// Table foreign keys (outgoing and incoming), for jumps to related rows
    TableFks(TabId),
    TableDdl(TabId),
    Page(TabId, u64),
    Count(TabId, u64, bool),
    /// Source table columns of a result: (tab, result, table); the server determines the schema
    EditMeta(TabId, u64, String),
    /// Source table foreign keys of a console result
    ResultFks(TabId, u64),
    /// Edit write: (tab, result; None means table tab; data rows re-read after writing)
    Commit(TabId, Option<u64>, Vec<usize>),
    /// All query rows for export
    Export(Box<ExportJob>),
    /// COMMIT (true) or ROLLBACK from the console or data panel
    TxEnd(TabId, TxPanel, bool),
    /// Changing the console session's current schema
    Schema(TabId),
    /// Table indexes, foreign keys and triggers in the tree
    Details(String, String),
    /// Schema functions and sequences in the tree
    Objects(String),
    /// Schema object text into a new console
    Source,
    /// Columns for a template query: (schema, table, which query)
    Template(String, String, sqlgen::Template),
    /// Database value search finished
    Search,
    /// Table columns for the import dialog
    ImportMeta,
    /// Import written (or not)
    Import,
}

/// Export waiting for rows from the database or for a file write.
pub struct ExportJob {
    tab: TabId,
    /// SQL console result; `None` means a table tab
    result: Option<u64>,
    spec: export::Spec,
    columns: Vec<String>,
    /// `None` means to the clipboard
    file: Option<PathBuf>,
    /// Notification this export runs in (appears when the export goes to the background)
    toast: u64,
}

/// Export file written (or not) in a background thread.
struct ExportDone {
    toast: u64,
    path: PathBuf,
    /// `Ok`: "Export finished…" and, if the file did not open, why
    result: Result<(String, Option<String>), String>,
}

/// Actions from the UI. They accumulate during drawing and run afterwards,
/// so drawing never holds several mutable references to the state at once.
pub enum Action {
    NewConnection,
    EditConnection(ConnId),
    DuplicateConnection(ConnId),
    DeleteConnection(ConnId),
    Connect(ConnId),
    Disconnect(ConnId),
    Refresh(ConnId),
    LoadSchemas(ConnId),
    LoadTables(ConnId, String),
    LoadColumns(ConnId, String, String),
    /// Metadata for editor autocomplete: only not-yet-loaded parts are loaded
    LoadMeta(ConnId, Vec<Need>),
    NewSqlTab(Option<ConnId>, String),
    /// Insert a query into the console (from history): after the query under the cursor
    InsertSql(TabId, String),
    OpenTable {
        conn: ConnId,
        schema: String,
        table: String,
        kind: TableKind,
        view: TableView,
    },
    RunSql(TabId, RunRequest),
    RenameTab(TabId),
    /// Rename the script (together with its file)
    ApplyRename(TabId, String),
    /// Open a `.sql` file in a new tab (or jump to an already open one) with this connection
    OpenScriptFile(Option<ConnId>, PathBuf),
    /// Open the scripts folder
    OpenScriptsDir,
    PinResult(TabId, u64),
    CloseResult(TabId, u64),
    ResultPage {
        tab: TabId,
        result: u64,
        offset: usize,
        page_size: usize,
    },
    ResultCount {
        tab: TabId,
        result: u64,
        goto_last: bool,
    },
    Cancel(TabId),
    LoadTableData(TabId),
    CountRows(TabId),
    LoadTableView(TabId),
    CloseTab(TabId),
    CloseOtherTabs(TabId),
    /// Move an editor tab: insert before tab `before` (`None` means to the end)
    MoveTab {
        tab: TabId,
        before: Option<TabId>,
    },
    OpenSqliteFile(PathBuf),
    /// Cell value window
    OpenValue(ValueWindow),
    /// Write the value from the value window into the cell (`None` means NULL); on success the window closes
    SetCellValue(ValueTarget, Option<String>),
    /// "Copy as" from a result table: tab, console result (None means table tab), selection
    CopyAs(TabId, Option<u64>, grid::CopyAs),
    /// Foreign-key jump from a result table: the connection is the one the result came from
    FollowKey {
        tab: TabId,
        result: Option<u64>,
        goto: grid::Goto,
    },
    /// Search a cell value across the database: the connection is the one the result came from
    FindValue {
        tab: TabId,
        result: Option<u64>,
        value: String,
    },
    /// Open a table with rows matching a WHERE condition (foreign-key jump)
    OpenTableWhere {
        conn: ConnId,
        schema: String,
        table: String,
        filter: String,
    },
    /// Status line: (text, error)
    Notify(String, bool),
    /// Notification in the bottom-right corner
    Toast(Level, String),
    ScriptsChanged,
    ToggleNode(String),
    SelectNode(TreeSel),
    CollapseAll,
    SetDarkTheme(bool),
    /// Choose a theme by name (`ThemeInfo::name`)
    SetTheme(String),
    /// Re-read theme files from the user folder
    ReloadThemes,
    /// Open the user themes folder (creating it if needed)
    OpenThemeDir,
    /// Choose the UI language by code; `None` means as in the system
    SetLanguage(Option<String>),
    /// Re-read translation files from the user folder
    ReloadLanguages,
    /// Open the user translations folder (creating it if needed)
    OpenLanguageDir,
    /// Write the current theme to a new file in the themes folder and select that copy
    CopyTheme,
    SetConnColor(ConnId, ConnColor),
    /// Show UPDATE queries for unsaved edits (result: None means table tab)
    PreviewEdits {
        tab: TabId,
        result: Option<u64>,
    },
    /// Write edits to the database in one transaction
    CommitEdits {
        tab: TabId,
        result: Option<u64>,
    },
    /// Open the export dialog (result: None means table tab)
    OpenExport {
        tab: TabId,
        result: Option<u64>,
    },
    /// Import from a file into a table: pick a file, then the dialog
    OpenImport {
        conn: ConnId,
        schema: String,
        table: String,
    },
    /// Import into the tab's table
    OpenImportTab(TabId),
    /// Commit (`commit: true`) or roll back the console session's or data session's transaction
    EndTransaction {
        tab: TabId,
        panel: TxPanel,
        commit: bool,
    },
    /// Choose the transaction mode in the console or data panel (for data the mode is shared by all results of the tab)
    SetTxMode {
        tab: TabId,
        panel: TxPanel,
        mode: TxMode,
    },
    /// Choose the console's current schema
    SetConsoleSchema(TabId, String),
    /// The console's connection changed (was: the previous one): its session and schema are no longer needed
    ConsoleConnChanged(TabId, Option<ConnId>),
    /// Table indexes, foreign keys and triggers (tree, JOIN autocomplete)
    LoadDetails(ConnId, String, String),
    /// Schema functions, procedures and sequences
    LoadObjects(ConnId, String),
    /// Function or sequence text into a new console
    OpenSource {
        conn: ConnId,
        schema: String,
        of: SourceOf,
    },
    /// Template query from table columns into a new console
    SqlTemplate {
        conn: ConnId,
        schema: String,
        table: String,
        template: sqlgen::Template,
    },
    /// Move the connection into a folder (empty means no folder)
    SetConnFolder(ConnId, String),
    /// Rename the connections folder (an empty name removes it)
    RenameFolder(String, String),
    /// Remove the folder: its connections stay, they just leave the folder
    DeleteFolder(String),
    /// New connection: database type and folder preselected (the "Create" menu)
    NewConnectionIn {
        driver: DriverKind,
        mariadb: bool,
        folder: String,
    },
    /// Single-field window: new folder, rename folder, connection string
    OpenPrompt(PromptKind),
    /// Enter or the main button in this window
    SubmitPrompt,
    /// Which connection schemas to show in the tree (empty means all)
    SetVisibleSchemas(ConnId, Vec<String>),
    /// New connection from a connection string (pasted into the tree)
    NewConnectionFromUrl(String),
    /// Database value search window
    OpenValueSearch {
        conn: ConnId,
        /// Only this schema; `None` means all visible
        schema: Option<String>,
        needle: String,
    },
    StartValueSearch,
    StopValueSearch,
    CloseValueSearch,
}

/// Selected tree node.
#[derive(Clone, PartialEq, Debug)]
pub enum TreeSel {
    Conn(ConnId),
    Schema(ConnId, String),
    Table(ConnId, String, String, TableKind),
    Column(ConnId, String, String, String),
    /// Index, key, trigger, function, sequence or a folder of them: the tree node key
    Object(ConnId, String),
    /// Connections folder
    Folder(String),
}

impl TreeSel {
    /// The node's connection; a connections folder has none.
    pub fn conn(&self) -> Option<ConnId> {
        match self {
            TreeSel::Conn(c) | TreeSel::Schema(c, _) | TreeSel::Table(c, ..) | TreeSel::Column(c, ..) | TreeSel::Object(c, _) => Some(*c),
            TreeSel::Folder(_) => None,
        }
    }
}

pub fn conn_key(id: ConnId) -> String {
    format!("c{id}")
}
pub fn schema_key(id: ConnId, s: &str) -> String {
    format!("s{id}/{s}")
}
pub fn table_key(id: ConnId, s: &str, t: &str) -> String {
    format!("t{id}/{s}/{t}")
}
/// Connections folder. Folders are expanded by default: the key is stored in `App::tree_closed`.
pub fn folder_key(name: &str) -> String {
    format!("f{name}")
}

/// Single input field window.
pub struct TextPrompt {
    pub kind: PromptKind,
    pub text: String,
    /// Why the input is not acceptable (shown below the field)
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PromptKind {
    /// New folder; `conn` means also move this connection into it
    NewFolder { conn: Option<ConnId> },
    /// Rename folder
    RenameFolder(String),
    /// New connection from a connection string (URL)
    Url,
}

/// Database value search window.
pub struct ValueSearch {
    pub conn: ConnId,
    pub needle: String,
    pub mode: search::Mode,
    /// Only this schema; `None` means all visible schemas of the connection
    pub schema: Option<String>,
    /// Running or finished search
    pub job: Option<search::Job>,
    pub started: Option<Instant>,
    /// How long the finished search took
    pub took: Option<Duration>,
    pub focus: bool,
}

/// MySQL system databases: the "all schemas" search does not scan them.
pub const MYSQL_SYSTEM_SCHEMAS: [&str; 4] = ["information_schema", "mysql", "performance_schema", "sys"];

/// Text for the preview window: queries separated by a blank line, each ending with `;`.
pub fn preview_sql(stmts: &[String]) -> String {
    stmts.iter().map(|s| format!("{s};")).collect::<Vec<_>>().join("\n\n")
}

fn now_hms() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

pub struct PasswordPrompt {
    pub conn: ConnId,
    pub password: String,
    pub kind: SecretKind,
}

/// Which password is requested on connect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SecretKind {
    /// Database password
    Db,
    /// SSH password or key passphrase (SSH configuration number)
    Ssh(u64),
    /// SSL client key password
    SslKey,
}

impl PasswordPrompt {
    pub fn new(conn: ConnId, kind: SecretKind) -> Self {
        Self { conn, password: String::new(), kind }
    }
}

/// What to close after confirmation: it has changes not written to the database.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum CloseRequest {
    Tab(TabId),
    OtherTabs(TabId),
    Result(TabId, u64),
    App,
}

pub struct App {
    pub store: Store,
    pub rt: HashMap<ConnId, ConnRuntime>,
    pub tabs: Vec<Tab>,
    pub active_tab: usize,
    pub tree_filter: String,
    pub conn_dialog: Option<ConnDialog>,
    pub password_prompt: Option<PasswordPrompt>,
    pub delete_confirm: Option<ConnId>,
    pub close_confirm: Option<CloseRequest>,
    /// Exit confirmed: unsaved changes may be discarded
    pub allow_exit: bool,
    pub value_viewer: Option<ValueWindow>,
    pub show_about: bool,
    pub status: Option<(String, bool)>,
    /// Notifications in the bottom-right corner (see `ui::toast` for what goes there)
    pub toasts: Toasts,
    pub tree_open: HashSet<String>,
    /// Collapsed connection folders (folders are expanded by default)
    pub tree_closed: HashSet<String>,
    pub tree_sel: Option<TreeSel>,
    /// Database value search window
    pub value_search: Option<ValueSearch>,
    /// Single-field window (new folder, rename folder, URL)
    pub prompt: Option<TextPrompt>,
    pub show_settings: bool,
    /// Theme picker window
    pub show_theme: bool,
    /// Built-in and user themes
    pub themes: Themes,
    /// Built-in and user UI translations
    pub languages: Languages,
    /// Tab rename: (tab, new name)
    pub rename: Option<(TabId, String)>,
    /// Actually loaded fonts (UI, code)
    pub font_names: (String, String),
    pub edit_preview: Option<EditPreview>,
    pub export_dialog: Option<ExportDialog>,
    pub import_dialog: Option<ImportDialog>,
    /// Export file write results from background threads
    export_tx: Sender<ExportDone>,
    export_rx: Receiver<ExportDone>,
    next_tab: TabId,
    next_req: ReqId,
    next_session: ConnId,
    /// Session → (connection, which session it is)
    sessions: HashMap<ConnId, (ConnId, Route)>,
    /// Request → (connection, session, what we wait for)
    pending: HashMap<ReqId, (ConnId, ConnId, Pending)>,
    /// SSH passwords for this run (by SSH configuration number)
    ssh_secrets: HashMap<u64, String>,
    events_tx: Sender<Event>,
    events_rx: Receiver<Event>,
    waker: Waker,
    scripts_dirty: Option<Instant>,
    /// The script tab active last: its number is remembered in the config (`Store::active_script`).
    /// Table tabs are not remembered, so an open table keeps the script opened before it.
    last_script_tab: Option<TabId>,
    /// Scripts from the config are already spread across tabs (see `save_store`)
    scripts_in_tabs: bool,
    /// Folder where new script files are created; `None` means scripts live in the config as before (tests)
    pub scripts_dir: Option<PathBuf>,
    ctx: egui::Context,
    /// Window position: saved on exit so it opens in the same place
    pub window: crate::window_state::WindowTracker,
    /// Query parameter values before running
    pub params_prompt: Option<ParamsPrompt>,
    /// Last parameter values by name (prefilled into the window next time)
    pub param_values: HashMap<String, String>,
    pub unsafe_confirm: Option<UnsafeConfirm>,
    /// Executed console queries
    pub history: crate::history::History,
    pub history_window: Option<HistoryWindow>,
    pub goto_table: Option<GotoTable>,
}

/// Command-line arguments: `rowjoin [file.db] [--sql "query"]`.
#[derive(Default)]
pub struct Args {
    pub sqlite: Option<PathBuf>,
    pub sql: Option<String>,
}

impl Args {
    pub fn parse() -> Self {
        let mut a = Args::default();
        let mut it = std::env::args().skip(1);
        while let Some(arg) = it.next() {
            if arg == "--sql" {
                a.sql = it.next();
            } else if a.sqlite.is_none() {
                a.sqlite = Some(PathBuf::from(arg));
            }
        }
        a
    }
}

impl App {
    /// App without tabs and without reading/writing settings (the basis for `new` and for tests).
    fn blank(ctx: &egui::Context, store: Store) -> Self {
        let scripts_in_tabs = store.scripts.is_empty();
        let (events_tx, events_rx) = channel();
        let (export_tx, export_rx) = channel();
        let wake_ctx = ctx.clone();
        Self {
            store,
            rt: HashMap::new(),
            tabs: Vec::new(),
            active_tab: 0,
            tree_filter: String::new(),
            conn_dialog: None,
            password_prompt: None,
            delete_confirm: None,
            close_confirm: None,
            allow_exit: false,
            value_viewer: None,
            show_about: false,
            status: None,
            toasts: Toasts::default(),
            tree_open: HashSet::new(),
            tree_closed: HashSet::new(),
            tree_sel: None,
            value_search: None,
            prompt: None,
            show_settings: false,
            show_theme: false,
            themes: Themes::builtin(),
            languages: Languages::builtin(),
            rename: None,
            font_names: (String::new(), String::new()),
            edit_preview: None,
            export_dialog: None,
            import_dialog: None,
            export_tx,
            export_rx,
            next_tab: 1,
            next_req: 1,
            next_session: 1,
            sessions: HashMap::new(),
            pending: HashMap::new(),
            ssh_secrets: HashMap::new(),
            events_tx,
            events_rx,
            waker: Arc::new(move || wake_ctx.request_repaint()),
            scripts_dirty: None,
            last_script_tab: None,
            scripts_in_tabs,
            scripts_dir: None,
            ctx: ctx.clone(),
            window: Default::default(),
            params_prompt: None,
            param_values: HashMap::new(),
            unsafe_confirm: None,
            history: Default::default(),
            history_window: None,
            goto_table: None,
        }
    }

    pub fn new(ctx: &egui::Context, args: Args) -> Self {
        let mut app = Self::blank(ctx, config::load());
        // language first: all messages after this are already in it (choosing a language does not save settings)
        app.languages = Languages::load();
        app.activate_language();
        // translation file warnings were written before the language choice, so re-read them to have them in that language
        if !app.languages.problems.is_empty() {
            app.languages = Languages::load();
        }
        // scripts into tabs before anything that may save settings (password migration etc.)
        app.scripts_dir = config::scripts_dir();
        app.history = crate::history::History::load(config::app_dir().map(|d| d.join("history.jsonl")));
        app.restore_scripts();
        app.store.appearance.clamp();
        let a = app.store.appearance.clone();
        app.font_names = crate::ui::theme::install_fonts(ctx, &a);
        app.themes = Themes::load();
        app.apply_theme(&a);
        // startup warnings as notifications: they must be read in full, and none overwrites another
        for msg in [app.theme_problems_note(), app.language_problems_note()].into_iter().flatten() {
            app.toast(Level::Warning, msg);
        }
        // password migration from the old config
        if let Some((msg, error)) = app.migrate_passwords() {
            app.toast(if error { Level::Error } else { Level::Info }, msg);
        }
        #[cfg(debug_assertions)]
        app.debug_demo_toasts();
        ctx.set_zoom_factor(a.zoom);
        if let Some(path) = args.sqlite {
            let conn = app.open_sqlite(path);
            if let Some(q) = args.sql {
                let s = app.new_script(q.clone());
                let id = app.add_tab(Some(conn), TabKind::Sql(s));
                #[cfg_attr(not(debug_assertions), allow(unused_mut))]
                let mut run = crate::ui::editor::pick_statements(&q, Dialect::Sqlite, None, true);
                // debug: ROWJOIN_OPEN_PLAN builds the first query's plan instead of running it, and with `file=` does
                // nothing: the plan is taken from the file (see `debug_open_plan`)
                #[cfg(debug_assertions)]
                let plan_spec = std::env::var("ROWJOIN_OPEN_PLAN").ok();
                #[cfg(not(debug_assertions))]
                let plan_spec: Option<String> = None;
                if plan_spec.is_some() {
                    run.explain = Some(false);
                }
                if !plan_spec.is_some_and(|s| s.contains("file=")) {
                    app.handle(Action::RunSql(id, run));
                }
            }
            // debug: ROWJOIN_OPEN_SETTINGS=1 opens the settings window at startup
            #[cfg(debug_assertions)]
            if std::env::var("ROWJOIN_OPEN_SETTINGS").is_ok() {
                app.show_settings = true;
            }
            // debug: ROWJOIN_OPEN_THEME=1 opens the theme picker at startup
            #[cfg(debug_assertions)]
            if std::env::var("ROWJOIN_OPEN_THEME").is_ok() {
                app.show_theme = true;
            }
            // debug: ROWJOIN_OPEN_ABOUT=1 opens "Shortcuts and about" at startup
            #[cfg(debug_assertions)]
            if std::env::var("ROWJOIN_OPEN_ABOUT").is_ok() {
                app.show_about = true;
            }
            // debug: ROWJOIN_OPEN_HISTORY=1 opens query history at startup
            #[cfg(debug_assertions)]
            if std::env::var("ROWJOIN_OPEN_HISTORY").is_ok() {
                app.history_window = Some(HistoryWindow { focus: true, ..Default::default() });
            }
            // debug: ROWJOIN_OPEN_GOTO_TABLE="ord" opens the jump-to-table window with this query
            #[cfg(debug_assertions)]
            if let Ok(query) = std::env::var("ROWJOIN_OPEN_GOTO_TABLE") {
                app.goto_table = Some(GotoTable { query, focus: true, ..Default::default() });
            }
            // debug: ROWJOIN_OPEN_VALUE="text" opens the value viewer with this text
            #[cfg(debug_assertions)]
            if let Ok(value) = std::env::var("ROWJOIN_OPEN_VALUE") {
                app.value_viewer = Some(ValueWindow::new("note".into(), Some(value), None, true, false));
            }
            // debug: ROWJOIN_OPEN_TABLE="main.orders:ddl" opens a table tab at startup
            #[cfg(debug_assertions)]
            if let Ok(spec) = std::env::var("ROWJOIN_OPEN_TABLE") {
                let (name, view) = spec.split_once(':').unwrap_or((spec.as_str(), "data"));
                let (schema, table) = name.split_once('.').unwrap_or(("main", name));
                let view = match view {
                    "columns" => TableView::Columns,
                    "ddl" => TableView::Ddl,
                    _ => TableView::Data,
                };
                app.handle(Action::OpenTable { conn, schema: schema.into(), table: table.into(), kind: TableKind::Table, view });
            }
            // debug: ROWJOIN_OPEN_IMPORT="main.orders|C:\data\orders.csv" opens the import dialog with this file
            #[cfg(debug_assertions)]
            if let Ok(spec) = std::env::var("ROWJOIN_OPEN_IMPORT")
                && let Some((name, file)) = spec.split_once('|')
            {
                let (schema, table) = name.split_once('.').unwrap_or(("main", name));
                app.open_import_file(conn, schema.into(), table.into(), PathBuf::from(file));
            }
            // debug: ROWJOIN_OPEN_CONNECTION=general|options|ssh|ssh-edit opens the new connection dialog
            #[cfg(debug_assertions)]
            if let Ok(page) = std::env::var("ROWJOIN_OPEN_CONNECTION") {
                let mut cfg = ConnectionConfig::new(app.store.alloc_id(), DriverKind::Postgres);
                cfg.host = "db.example.com".into();
                cfg.ssh = config::SshTunnel { enabled: true, config: Some(1), local_port: 0 };
                let ssh = SshConfig { id: 1, host: "10.0.0.5".into(), user: "admin".into(), auth: config::SshAuth::KeyPair, ..Default::default() };
                app.conn_dialog = Some(ConnDialog::new(cfg, true).with_ssh(vec![ssh], HashSet::new()).with_folders(app.folders()).debug_page(&page));
            }
            // debug: ROWJOIN_CONNECT="connection name" connects at startup; the password for this run is
            // ROWJOIN_CONNECT_PASSWORD (it never reaches the keychain)
            #[cfg(debug_assertions)]
            if let Ok(name) = std::env::var("ROWJOIN_CONNECT")
                && let Some(id) = app.store.connections.iter().find(|c| c.name == name).map(|c| c.id)
            {
                if let Ok(pw) = std::env::var("ROWJOIN_CONNECT_PASSWORD") {
                    app.rt.entry(id).or_default().session_password = Some(pw);
                }
                app.connect(id);
            }
            // debug: ROWJOIN_OPEN_TREE="c1,s1/public,t1/public/orders,t1/public/orders#i" expands tree nodes
            // (keys are `conn_key`, `schema_key`, `table_key`; object folders use `#i`, `#f`, `#r`, `#g`, schemas use `#r`, `#q`);
            // ROWJOIN_TREE_FILTER is the filter text above the tree
            #[cfg(debug_assertions)]
            if let Ok(keys) = std::env::var("ROWJOIN_OPEN_TREE") {
                app.tree_open.extend(keys.split(',').map(|k| k.trim().to_string()).filter(|k| !k.is_empty()));
            }
            #[cfg(debug_assertions)]
            if let Ok(filter) = std::env::var("ROWJOIN_TREE_FILTER") {
                app.tree_filter = filter;
            }
            // debug: ROWJOIN_OPEN_PROMPT=folder|rename|url opens the field window (new folder, rename first folder, URL)
            #[cfg(debug_assertions)]
            if let Ok(kind) = std::env::var("ROWJOIN_OPEN_PROMPT") {
                let kind = match kind.as_str() {
                    "url" => PromptKind::Url,
                    "rename" => PromptKind::RenameFolder(app.folders().first().cloned().unwrap_or_default()),
                    _ => PromptKind::NewFolder { conn: None },
                };
                app.handle(Action::OpenPrompt(kind));
            }
            // debug: ROWJOIN_OPEN_VSEARCH="needle" opens value search on the first connection;
            // it starts once the connection opens (`debug_start_vsearch`)
            #[cfg(debug_assertions)]
            if let Ok(needle) = std::env::var("ROWJOIN_OPEN_VSEARCH")
                && let Some(conn) = app.store.connections.first().map(|c| c.id)
            {
                app.handle(Action::OpenValueSearch { conn, schema: None, needle });
            }
        }
        app
    }

    /// Connection marked red, a production database: edits are written only through the preview.
    pub fn is_prod(&self, id: ConnId) -> bool {
        self.store.conn(id).is_some_and(|c| c.color == ConnColor::Red)
    }

    pub fn conn_name(&self, id: ConnId) -> String {
        self.store.conn(id).map(|c| c.name.clone()).unwrap_or_else(|| "?".into())
    }

    fn edit_destination(&self, id: ConnId, table: &str) -> String {
        let Some(c) = self.store.conn(id) else { return table.to_string() };
        let endpoint = if c.driver == DriverKind::Sqlite { c.path.clone() } else { format!("{}:{}/{}", c.host, c.port, c.database) };
        format!("{} ({endpoint}) → {table}", c.name)
    }

    pub fn dialect(&self, conn: Option<ConnId>) -> Dialect {
        conn.and_then(|c| self.store.conn(c)).map(|c| Dialect::from(c.driver)).unwrap_or(Dialect::Generic)
    }

    /// Files of open script tabs.
    fn script_paths(&self) -> Vec<PathBuf> {
        self.tabs
            .iter()
            .filter_map(|t| match &t.kind {
                TabKind::Sql(s) => s.file.clone(),
                _ => None,
            })
            .collect()
    }

    /// New script "Script-N": N is the first number not taken by a tab or a file in the scripts folder.
    /// The file is created on the first save of non-empty text.
    pub fn new_script(&self, text: String) -> SqlTab {
        let taken = self.script_paths();
        let used_title = |title: &str| self.tabs.iter().any(|t| matches!(&t.kind, TabKind::Sql(s) if s.title == title));
        for n in 1.. {
            let title = t!("script-title", n = n);
            if used_title(&title) {
                continue;
            }
            let file = self.scripts_dir.as_ref().map(|d| d.join(crate::scripts::file_name(&title)));
            if file.as_ref().is_some_and(|f| f.exists() || taken.iter().any(|t| crate::scripts::same_path(t, f))) {
                continue;
            }
            let mut s = SqlTab::new(title, text);
            s.file = file;
            return s;
        }
        unreachable!("the row of numbers is infinite")
    }

    pub fn any_running(&self) -> bool {
        self.tabs.iter().any(Tab::is_running) || self.rt.values().any(|r| r.status == ConnStatus::Connecting)
    }

    fn add_tab(&mut self, conn: Option<ConnId>, kind: TabKind) -> TabId {
        let id = self.next_tab;
        self.next_tab += 1;
        self.tabs.push(Tab { id, conn, kind });
        self.active_tab = self.tabs.len() - 1;
        id
    }

    fn tab_mut(&mut self, id: TabId) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    /// Status line: instant feedback on the action just performed.
    fn notify(&mut self, msg: impl Into<String>, error: bool) {
        self.status = Some((msg.into(), error));
    }

    /// Notification in the bottom-right corner: a background result, a data write failure, something to read in full.
    fn toast(&mut self, level: Level, msg: impl Into<String>) {
        self.toasts.push(level, msg, None);
    }

    /// A notification button was pressed.
    pub fn toast_action(&mut self, a: ToastAction) {
        let res = match a {
            ToastAction::OpenFile(path) => export::open_in_shell(&path),
            ToastAction::ShowInFolder(path) => export::show_in_folder(&path),
            ToastAction::Copy(text) => {
                self.ctx.copy_text(text);
                return self.notify(t!("toast-copied"), false);
            }
        };
        if let Err(e) = res {
            self.notify(t!("file-open-failed", error = e.to_string()), true);
        }
    }

    /// Apply the chosen theme (light or dark variant) together with the styling of `a`.
    fn apply_theme(&self, a: &Appearance) {
        crate::ui::theme::apply(&self.ctx, &self.themes.get(&self.store.theme).colors, self.store.dark_theme, a);
    }

    /// Status-line message if errors were found in theme files.
    fn theme_problems_note(&self) -> Option<String> {
        let n = self.themes.problems.len();
        (n > 0).then(|| t!("theme-problems-note", n = n))
    }

    /// Status-line message if errors were found in translation files.
    fn language_problems_note(&self) -> Option<String> {
        let n = self.languages.problems.len();
        (n > 0).then(|| t!("lang-problems-note", n = n))
    }

    /// Rebuild the translation from the language setting (after choosing a language or re-reading files).
    fn activate_language(&self) {
        self.languages.activate(self.languages.pick(self.store.language.as_deref()));
    }

    /// Open a user folder (themes, translations), creating it if it does not exist.
    fn open_user_dir(dir: Option<PathBuf>) -> Result<(), String> {
        let dir = dir.ok_or_else(|| t!("error-no-config-dir"))?;
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        export::open_in_shell(&dir).map_err(|e| e.to_string())
    }

    /// How script tabs are remembered in the config: a tab with a file by file reference, without a file in full
    /// (the old format, only if the file could not be written). A new empty script without a file is not remembered.
    /// The third value is the index in the first list of the script worked with last (`last_script_tab`).
    fn persisted_scripts(&self) -> (Vec<OpenScript>, Vec<SavedScript>, Option<usize>) {
        let (mut open, mut inline, mut active) = (Vec::new(), Vec::new(), None);
        for t in &self.tabs {
            let TabKind::Sql(s) = &t.kind else { continue };
            match &s.file {
                Some(f) if f.exists() || !s.text.is_empty() => {
                    if self.last_script_tab == Some(t.id) {
                        active = Some(open.len());
                    }
                    open.push(OpenScript {
                        file: crate::scripts::to_config(f, self.scripts_dir.as_deref()),
                        conn_id: t.conn,
                        schema: s.schema.clone(),
                    })
                }
                Some(_) => {}
                None => inline.push(SavedScript { title: s.title.clone(), conn_id: t.conn, text: s.text.clone() }),
            }
        }
        (open, inline, active)
    }

    /// Remember which script tab is active now. If it changed, settings are saved with script autosave
    /// so that it opens on the next launch.
    fn track_active_script(&mut self) {
        let Some(t) = self.tabs.get(self.active_tab) else { return };
        if !matches!(t.kind, TabKind::Sql(_)) || self.last_script_tab == Some(t.id) {
            return;
        }
        self.last_script_tab = Some(t.id);
        if self.scripts_in_tabs {
            self.scripts_dirty.get_or_insert_with(Instant::now);
        }
    }

    /// Write changed scripts to disk (atomically). A new script creates no file while it is empty.
    fn flush_scripts(&mut self) {
        let mut errors = Vec::new();
        for t in &mut self.tabs {
            let TabKind::Sql(s) = &mut t.kind else { continue };
            let Some(path) = &s.file else { continue };
            if s.text == s.saved || (s.text.is_empty() && !path.exists()) {
                continue;
            }
            match crate::scripts::write(path, &s.text) {
                Ok(()) => s.saved = s.text.clone(),
                Err(e) => errors.push(t!("scripts-save-failed", file = path.display().to_string(), error = e.to_string())),
            }
        }
        if let Some(e) = errors.into_iter().next() {
            self.toast(Level::Error, e);
        }
    }

    /// Script tabs at startup: first files from the config list, then scripts from the old config,
    /// which are migrated into files in the scripts folder, each entry verified by reading it back.
    fn restore_scripts(&mut self) {
        let dir = self.scripts_dir.clone();
        let mut missing = Vec::new();
        // the script worked with last is active again; if its file is missing, the first tab is active
        let (active, mut active_tab) = (self.store.active_script.take(), None);
        for (i, o) in std::mem::take(&mut self.store.open_scripts).into_iter().enumerate() {
            let conn = o.conn_id.filter(|id| self.store.conn(*id).is_some());
            match crate::scripts::from_config(&o.file, dir.as_deref()).map(|p| (std::fs::read_to_string(&p), p)) {
                Some((Ok(text), path)) => {
                    let mut tab = SqlTab::from_file(path, text);
                    tab.schema = o.schema.filter(|_| conn.is_some());
                    self.add_tab(conn, TabKind::Sql(tab));
                    if active == Some(i) {
                        active_tab = Some(self.tabs.len() - 1);
                    }
                }
                Some((Err(_), path)) => missing.push(path.display().to_string()),
                None => missing.push(o.file),
            }
        }
        let (mut moved, mut failed) = (0, Vec::new());
        for s in std::mem::take(&mut self.store.scripts) {
            let conn = s.conn_id.filter(|id| self.store.conn(*id).is_some());
            let tab = match &dir {
                Some(dir) => {
                    let path = crate::scripts::free_path(dir, &s.title, &self.script_paths());
                    if s.text.is_empty() {
                        // empty script: the file is created once there is text
                        let mut tab = SqlTab::new(crate::scripts::title_of(&path), String::new());
                        tab.file = Some(path);
                        tab
                    } else {
                        match crate::scripts::write_verified(&path, &s.text) {
                            Ok(()) => {
                                moved += 1;
                                SqlTab::from_file(path, s.text)
                            }
                            Err(e) => {
                                failed.push(e);
                                SqlTab::new(s.title, s.text)
                            }
                        }
                    }
                }
                None => SqlTab::new(s.title, s.text),
            };
            self.add_tab(conn, TabKind::Sql(tab));
        }
        self.active_tab = active_tab.unwrap_or(0);
        self.last_script_tab = self.tabs.get(self.active_tab).map(|t| t.id);
        self.scripts_in_tabs = true;
        if !missing.is_empty() {
            self.toast(Level::Error, t!("scripts-missing", files = missing.join(", ")));
        }
        if moved > 0 {
            // the config now holds file references instead of text
            self.save_store();
            self.toast(Level::Info, t!("scripts-migrated", n = moved, dir = dir.as_deref().map(|d| d.display().to_string()).unwrap_or_default()));
        }
        if let Some(e) = failed.first() {
            self.toast(Level::Error, t!("scripts-migrate-failed", n = failed.len(), error = e.as_str()));
        }
    }

    /// Attach a `.sql` file from disk to a tab: if already open, jump to it; otherwise open it in a new tab.
    fn open_script_file(&mut self, conn: Option<ConnId>, path: PathBuf) {
        let open = self
            .tabs
            .iter()
            .position(|t| matches!(&t.kind, TabKind::Sql(s) if s.file.as_deref().is_some_and(|f| crate::scripts::same_path(f, &path))));
        if let Some(i) = open {
            self.active_tab = i;
            return;
        }
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                self.add_tab(conn, TabKind::Sql(SqlTab::from_file(path, text)));
                self.scripts_dirty.get_or_insert_with(Instant::now);
            }
            Err(e) => self.notify(t!("file-open-failed", error = e.to_string()), true),
        }
    }

    /// Rename a script together with its file. If a file with that name already exists, nothing changes.
    fn rename_script(&mut self, tab: TabId, name: &str) -> Result<(), String> {
        let Some(TabKind::Sql(s)) = self.tabs.iter_mut().find(|t| t.id == tab).map(|t| &mut t.kind) else { return Ok(()) };
        let Some(old) = s.file.clone() else {
            s.title = name.to_string();
            self.scripts_dirty.get_or_insert_with(Instant::now);
            return Ok(());
        };
        let new = old.with_file_name(crate::scripts::file_name(name));
        let same_file = crate::scripts::same_path(&old, &new);
        if !same_file && new.exists() {
            return Err(t!("scripts-rename-exists", file = crate::scripts::file_name(name)));
        }
        if old.exists() && old != new {
            std::fs::rename(&old, &new).map_err(|e| t!("scripts-rename-failed", error = e.to_string()))?;
        }
        s.title = crate::scripts::title_of(&new);
        s.file = Some(new);
        self.scripts_dirty.get_or_insert_with(Instant::now);
        Ok(())
    }

    fn save_store(&mut self) {
        // After startup scripts live in tabs: before EVERY settings write we save changed files
        // and take the tab list anew. But until scripts are spread across tabs, `store.open_scripts`
        // and `store.scripts` are the only record of them and must not be touched.
        if self.scripts_in_tabs {
            self.flush_scripts();
            (self.store.open_scripts, self.store.scripts, self.store.active_script) = self.persisted_scripts();
        }
        if let Err(e) = config::save(&self.store) {
            self.toast(Level::Error, t!("settings-save-failed", error = e.to_string()));
        }
    }

    fn open_sqlite(&mut self, path: PathBuf) -> ConnId {
        let p = path.display().to_string();
        let id = match self.store.connections.iter().find(|c| c.driver == DriverKind::Sqlite && c.path == p) {
            Some(c) => c.id,
            None => {
                let id = self.store.alloc_id();
                self.store.connections.push(ConnectionConfig::sqlite(id, &p));
                self.save_store();
                id
            }
        };
        self.handle(Action::Connect(id));
        id
    }

    // ---------- connection ----------

    /// Password for the connection: none for SQLite; then this run's password, then the saved one
    /// (the system keychain, or the settings file in an old config without one). `None` means ask the user.
    fn connection_password(&mut self, cfg: &ConnectionConfig) -> Option<String> {
        if cfg.driver == DriverKind::Sqlite {
            return Some(String::new());
        }
        if let Some(p) = self.rt.get(&cfg.id).and_then(|r| r.session_password.clone()) {
            return Some(p);
        }
        if !cfg.save_password {
            return None;
        }
        let saved = if !cfg.password.is_empty() {
            Some(cfg.password.clone())
        } else if cfg.secret_id.is_empty() {
            None
        } else {
            secrets::get(&cfg.secret_id).unwrap_or_else(|e| {
                self.toast(Level::Error, t!("secrets-read-failed", error = e));
                None
            })
        }?;
        self.rt.entry(cfg.id).or_default().session_password = Some(saved.clone());
        Some(saved)
    }

    /// Write the connection password to the system keychain (creating an entry if there was none).
    /// Settings must be saved afterwards: `secret_id` appears in them and the password leaves the file.
    fn store_secret(&mut self, id: ConnId, password: &str) -> Result<(), String> {
        let Some(c) = self.store.connections.iter_mut().find(|c| c.id == id) else { return Ok(()) };
        let created = c.secret_id.is_empty();
        if created {
            c.secret_id = secrets::new_id();
        }
        let sid = c.secret_id.clone();
        match secrets::set(&sid, password) {
            Ok(()) => {
                c.password.clear();
                Ok(())
            }
            Err(e) => {
                if created {
                    c.secret_id.clear();
                    let _ = secrets::delete(&sid);
                }
                Err(e)
            }
        }
    }

    /// Remove the connection password from the system keychain (e.g. "save password" was unchecked).
    fn forget_secret(&mut self, id: ConnId) {
        let Some(c) = self.store.connections.iter_mut().find(|c| c.id == id) else { return };
        if c.secret_id.is_empty() {
            return;
        }
        let sid = std::mem::take(&mut c.secret_id);
        if let Err(e) = secrets::delete(&sid) {
            self.toast(Level::Error, t!("secrets-delete-failed", error = e));
        }
    }

    /// Passwords from the old config (in plain text) into the system keychain.
    /// Returns a status-line message and an error flag.
    fn migrate_passwords(&mut self) -> Option<(String, bool)> {
        let legacy: Vec<ConnId> = self
            .store
            .connections
            .iter()
            .filter(|c| c.save_password && !c.password.is_empty() && c.driver != DriverKind::Sqlite)
            .map(|c| c.id)
            .collect();
        if legacy.is_empty() {
            return None;
        }
        if let Err(reason) = secrets::status() {
            return Some((t!("secrets-legacy-kept", n = legacy.len(), reason = reason), true));
        }
        let mut errors = Vec::new();
        for id in &legacy {
            let password = self.store.conn(*id).map(|c| c.password.clone()).unwrap_or_default();
            if let Err(e) = self.store_secret(*id, &password) {
                errors.push(e);
            }
        }
        self.save_store();
        match errors.first() {
            None => Some((t!("secrets-migrated", n = legacy.len()), false)),
            Some(e) => Some((t!("secrets-migrate-failed", n = errors.len(), error = e.as_str()), true)),
        }
    }

    /// This run's SSH password or the one saved in the system keychain. `None` means ask the user.
    fn ssh_secret(&mut self, ssh: &SshConfig) -> Option<String> {
        if let Some(s) = self.ssh_secrets.get(&ssh.id) {
            return Some(s.clone());
        }
        if !ssh.save_secret || ssh.secret_id.is_empty() {
            return None;
        }
        let saved = secrets::get(&ssh.secret_id).unwrap_or_else(|e| {
            self.toast(Level::Error, t!("secrets-read-failed", error = e));
            None
        })?;
        self.ssh_secrets.insert(ssh.id, saved.clone());
        Some(saved)
    }

    /// SSL client key password: this run's or from the keychain. `None` means ask the user.
    fn key_password(&mut self, cfg: &ConnectionConfig) -> Option<String> {
        if let Some(p) = self.rt.get(&cfg.id).and_then(|r| r.key_password.clone()) {
            return Some(p);
        }
        if !cfg.tls.save_key_password || cfg.tls.key_secret_id.is_empty() {
            return None;
        }
        let saved = secrets::get(&cfg.tls.key_secret_id).unwrap_or_else(|e| {
            self.toast(Level::Error, t!("secrets-read-failed", error = e));
            None
        })?;
        self.rt.entry(cfg.id).or_default().key_password = Some(saved.clone());
        Some(saved)
    }

    /// Everything for connecting: settings, SSH and passwords. If a password is missing, opens the
    /// prompt and returns `None`; after input the connection starts over.
    fn connect_spec(&mut self, cfg: &ConnectionConfig) -> Option<ConnectSpec> {
        let id = cfg.id;
        let Some(password) = self.connection_password(cfg) else {
            self.password_prompt = Some(PasswordPrompt::new(id, SecretKind::Db));
            return None;
        };
        let mut spec = ConnectSpec::new(cfg.clone(), password);
        // no SSH configuration: connecting will report it itself
        if let Some(ssh) = self.store.tunnel_of(cfg).cloned() {
            if ssh.needs_secret() {
                let Some(secret) = self.ssh_secret(&ssh) else {
                    self.password_prompt = Some(PasswordPrompt::new(id, SecretKind::Ssh(ssh.id)));
                    return None;
                };
                spec.ssh_secret = Some(secret);
            }
            spec.ssh = Some(ssh);
        }
        if cfg.driver != DriverKind::Sqlite && cfg.ssl != SslMode::Disable && cfg.tls.needs_key_password() {
            let Some(key) = self.key_password(cfg) else {
                self.password_prompt = Some(PasswordPrompt::new(id, SecretKind::SslKey));
                return None;
            };
            spec.key_password = key;
        }
        Some(spec)
    }

    fn connect(&mut self, id: ConnId) {
        let Some(cfg) = self.store.conn(id).cloned() else { return };
        if self.rt.get(&id).is_some_and(|rt| matches!(rt.status, ConnStatus::Connecting | ConnStatus::Connected)) {
            return;
        }
        let Some(spec) = self.connect_spec(&cfg) else { return };
        let rt = self.rt.entry(id).or_default();
        let session = self.next_session;
        self.next_session += 1;
        self.sessions.insert(session, (id, Route::Main));
        rt.status = ConnStatus::Connecting;
        rt.needs_login = false;
        rt.session = Some(session);
        rt.schemas = Loadable::NotLoaded;
        rt.in_tx = false;
        rt.tx_owner = None;
        rt.spec = Some(spec.clone());
        rt.tx = Some(db::spawn_connection(spec, session, self.events_tx.clone(), self.waker.clone()));
        for tab in &mut self.tabs {
            if tab.conn == Some(id)
                && let TabKind::Table(t) = &mut tab.kind
            {
                t.columns = Loadable::NotLoaded;
                t.fks = Loadable::NotLoaded;
                t.edit = None;
            }
        }
    }

    fn disconnect(&mut self, id: ConnId) {
        self.tree_open.remove(&conn_key(id));
        if let Some(rt) = self.rt.get_mut(&id) {
            if let Some(c) = &rt.canceller {
                c.cancel();
            }
            *rt = ConnRuntime { session_password: rt.session_password.take(), key_password: rt.key_password.take(), ..Default::default() };
        }
        self.fail_pending(id, &t!("conn-closed"));
        for tab in &mut self.tabs {
            if tab.conn == Some(id)
                && let TabKind::Table(t) = &mut tab.kind
            {
                t.columns = Loadable::NotLoaded;
                t.fks = Loadable::NotLoaded;
                t.edit = None;
            }
        }
    }

    /// All pending connection requests fail.
    fn fail_pending(&mut self, conn: ConnId, msg: &str) {
        self.fail_where(|c, _| c == conn, msg);
    }

    /// Pending requests of one session fail (the session closed or never opened).
    fn fail_session(&mut self, session: ConnId, msg: &str) {
        self.fail_where(|_, s| s == session, msg);
    }

    fn fail_where(&mut self, matches: impl Fn(ConnId, ConnId) -> bool, msg: &str) {
        let reqs: Vec<ReqId> = self.pending.iter().filter(|(_, (c, s, _))| matches(*c, *s)).map(|(r, _)| *r).collect();
        for r in reqs {
            if let Some((c, s, p)) = self.pending.remove(&r) {
                self.apply(c, Some(s), p, Err(msg.to_string()));
            }
        }
    }

    /// Which session will actually run a request meant for session `want`.
    pub fn route(&self, conn: ConnId, want: Route) -> Route {
        let cfg = self.store.conn(conn);
        let mode = cfg.map(ConnectionConfig::session_mode).unwrap_or_default();
        match (mode, want) {
            (SessionMode::Introspection, Route::Meta) | (SessionMode::Dedicated, Route::Console(_)) => want,
            (_, Route::Search | Route::Import) if !cfg.is_some_and(ConnectionConfig::in_memory) => want,
            _ => Route::Main,
        }
    }

    /// Session that runs a tab's requests: for a console its own session, for a table the main one.
    fn tab_route(&self, tab: TabId) -> Option<(ConnId, Route)> {
        let t = self.tabs.iter().find(|t| t.id == tab)?;
        let conn = t.conn?;
        let want = if matches!(t.kind, TabKind::Sql(_)) { Route::Console(tab) } else { Route::Main };
        Some((conn, self.route(conn, want)))
    }

    /// Open an extra session with the same settings and passwords as the main one.
    fn open_side(&mut self, conn: ConnId, route: Route) -> Option<()> {
        let rt = self.rt.get(&conn)?;
        if rt.side.contains_key(&route) {
            return Some(());
        }
        let spec = rt.spec.clone()?;
        let session = self.next_session;
        self.next_session += 1;
        self.sessions.insert(session, (conn, route));
        let tx = db::spawn_connection(spec, session, self.events_tx.clone(), self.waker.clone());
        self.rt.get_mut(&conn)?.side.insert(route, SideSession { session, tx, canceller: None, connected: false, in_tx: false, tx_owner: None });
        Some(())
    }

    /// Close an extra session (its open transaction is rolled back).
    fn close_side(&mut self, conn: ConnId, route: Route) {
        if let Some(s) = self.rt.get_mut(&conn).and_then(|r| r.side.remove(&route)) {
            if let Some(c) = &s.canceller {
                c.cancel();
            }
            self.fail_session(s.session, &t!("conn-closed"));
        }
    }

    fn send(&mut self, conn: ConnId, pending: Pending, make: impl FnOnce(ReqId) -> Request) -> Option<ReqId> {
        self.send_on(conn, Route::Main, pending, make)
    }

    /// Request into session `want` (if the connection's session mode provides it, otherwise into the main one).
    fn send_on(&mut self, conn: ConnId, want: Route, pending: Pending, make: impl FnOnce(ReqId) -> Request) -> Option<ReqId> {
        let st = self.rt.get(&conn).map(|r| r.status.clone());
        if !matches!(st, Some(ConnStatus::Connecting | ConnStatus::Connected)) {
            self.connect(conn);
        }
        let route = self.route(conn, want);
        if route != Route::Main {
            self.open_side(conn, route)?;
        }
        let rt = self.rt.get(&conn)?;
        let (tx, session) = match route {
            Route::Main => (rt.tx.as_ref()?, rt.session?),
            r => rt.side.get(&r).map(|s| (&s.tx, s.session))?,
        };
        let req = self.next_req;
        self.next_req += 1;
        tx.send(make(req)).ok()?;
        self.pending.insert(req, (conn, session, pending));
        Some(req)
    }

    /// Request into the session the result came from (paging, row count, edit write).
    fn send_to(&mut self, conn: ConnId, session: Option<ConnId>, pending: Pending, make: impl FnOnce(ReqId) -> Request) -> Option<ReqId> {
        let route = session.and_then(|s| self.sessions.get(&s)).filter(|(c, _)| *c == conn).map_or(Route::Main, |(_, r)| *r);
        self.send_on(conn, route, pending, make)
    }

    /// The session is alive and connected: results obtained in it can be paged and edited.
    fn session_alive(&self, conn: ConnId, session: ConnId) -> bool {
        let Some(rt) = self.rt.get(&conn) else { return false };
        (rt.status == ConnStatus::Connected && rt.session == Some(session)) || rt.side.values().any(|s| s.session == session && s.connected)
    }

    /// Remember whether a transaction is open in the session. Once closed, it has no owning tab anymore.
    fn set_session_tx(&mut self, conn: ConnId, session: Option<ConnId>, in_tx: bool) {
        let Some(rt) = self.rt.get_mut(&conn) else { return };
        if session.is_some() && rt.session == session {
            rt.in_tx = in_tx;
            if !in_tx {
                rt.tx_owner = None;
            }
        } else if let Some(s) = rt.side.values_mut().find(|s| Some(s.session) == session) {
            s.in_tx = in_tx;
            if !in_tx {
                s.tx_owner = None;
            }
        }
    }

    /// The session's transaction was opened by edit writes of tab `tab` (manual commit).
    fn set_session_tx_owner(&mut self, conn: ConnId, session: Option<ConnId>, tab: TabId) {
        let Some(rt) = self.rt.get_mut(&conn) else { return };
        if session.is_some() && rt.session == session {
            rt.tx_owner = Some(tab);
        } else if let Some(s) = rt.side.values_mut().find(|s| Some(s.session) == session) {
            s.tx_owner = Some(tab);
        }
    }

    /// Whether a transaction is open in session `session` of connection `conn` (per the last server response).
    fn session_in_tx(&self, conn: ConnId, session: Option<ConnId>) -> bool {
        let (Some(rt), Some(session)) = (self.rt.get(&conn), session) else { return false };
        if rt.session == Some(session) { rt.in_tx } else { rt.side.values().any(|s| s.session == session && s.in_tx) }
    }

    /// Transaction mode: chosen in the panel, or from the connection settings if never chosen there.
    fn tx_mode(&self, conn: ConnId, chosen: Option<TxMode>) -> TxMode {
        chosen.or_else(|| self.store.conn(conn).map(|c| c.options.tx)).unwrap_or_default()
    }

    /// Data panel transaction: the tab's edit write mode and whether a transaction is open where the data was read.
    pub fn data_tx(&self, tab: TabId, result: Option<u64>) -> Option<DataTx> {
        let t = self.tabs.iter().find(|t| t.id == tab)?;
        let chosen = match &t.kind {
            TabKind::Sql(s) => s.result_tx,
            TabKind::Table(tt) => tt.tx,
        };
        let (conn, session) = self.data_source(tab, result)?;
        Some(DataTx { mode: self.tx_mode(conn, chosen), in_tx: self.session_in_tx(conn, session) })
    }

    /// An open transaction started by this tab's edit write (manual commit), in any session.
    /// Its buttons are only on the tab's panel, so closing the tab rolls it back.
    pub fn data_owns_open_tx(&self, tab: TabId) -> bool {
        !self.owned_tx_sessions(tab).is_empty()
    }

    /// Sessions (connection, session) where a transaction started by tab `tab` edits is open.
    /// The console's own session does not count: it closes with the console (the server rolls back the transaction itself).
    fn owned_tx_sessions(&self, tab: TabId) -> Vec<(ConnId, ConnId)> {
        let mut out = Vec::new();
        for (&conn, rt) in &self.rt {
            if let Some(s) = rt.session.filter(|_| rt.in_tx && rt.tx_owner == Some(tab)) {
                out.push((conn, s));
            }
            for (route, s) in &rt.side {
                if *route != Route::Console(tab) && s.in_tx && s.tx_owner == Some(tab) {
                    out.push((conn, s.session));
                }
            }
        }
        out
    }

    /// The tab is closing: roll back the transactions its edits opened, since nothing else will finish them.
    fn rollback_owned_tx(&mut self, tab: TabId) {
        for (conn, session) in self.owned_tx_sessions(tab) {
            self.send_to(conn, Some(session), Pending::TxEnd(tab, TxPanel::Data(None), false), |req| Request::Execute {
                req,
                statements: vec!["ROLLBACK".into()],
                max_rows: 0,
                console: Some(ConsoleRun::default()),
            });
        }
    }

    /// Whether a transaction is open in the session running the console.
    pub fn console_in_tx(&self, tab: TabId) -> bool {
        let Some((conn, route)) = self.tab_route(tab) else { return false };
        let Some(rt) = self.rt.get(&conn) else { return false };
        match route {
            Route::Main => rt.in_tx,
            r => rt.side.get(&r).is_some_and(|s| s.in_tx),
        }
    }

    /// The console has its own session with an open transaction: closing the console means rolling it back.
    pub fn console_owns_open_tx(&self, tab: TabId) -> bool {
        self.tab_route(tab).is_some_and(|(_, r)| r == Route::Console(tab)) && self.console_in_tx(tab)
    }

    /// Read-only connection: edits in tables are not allowed.
    fn read_only(&self, conn: ConnId) -> bool {
        self.store.conn(conn).is_some_and(|c| c.options.read_only)
    }

    /// How to run the console script: which schema to restore and whether to find out the current one.
    /// Plan of the first query from `run` on the console session: the same temporary tables, schema and transaction are there.
    fn explain_run(&mut self, tab: TabId, conn: ConnId, run: RunRequest, analyze: bool) {
        let offset = run.offsets.first().copied();
        let Some(sql) = run.statements.into_iter().next() else { return };
        let Some(TabKind::Sql(s)) = self.tabs.iter().find(|t| t.id == tab).map(|t| &t.kind) else { return };
        let console = Some(self.console_run(conn, s.schema.clone()));
        let req = self.send_on(conn, Route::Console(tab), Pending::Plan(tab), |req| Request::Explain { req, sql, analyze, console });
        let asking_password = self.password_prompt.is_some();
        let Some(TabKind::Sql(s)) = self.tab_mut(tab).map(|t| &mut t.kind) else { return };
        s.results_hidden = false;
        s.show_plan = true;
        s.plan.analyze = analyze;
        match req {
            Some(r) => {
                s.running = Some((r, Instant::now()));
                s.run_start = offset;
                s.plan.pending_offset = offset;
                s.plan.error = None;
                s.error_mark = None;
            }
            None if !asking_password => s.plan.error = Some(t!("no-connection")),
            None => s.plan.error = Some(t!("console-enter-password")),
        }
    }

    fn console_run(&self, conn: ConnId, schema: Option<String>) -> ConsoleRun {
        let switch = self.store.conn(conn).map(ConnectionConfig::schema_switch).unwrap_or(SchemaSwitch::Disable);
        ConsoleRun { schema: schema.filter(|_| switch == SchemaSwitch::Automatic), report_schema: switch != SchemaSwitch::Disable, manual: false }
    }

    /// Console session state for its panel.
    pub fn console_state(&self, tab: TabId) -> Option<ConsoleState> {
        let t = self.tabs.iter().find(|t| t.id == tab)?;
        let TabKind::Sql(s) = &t.kind else { return None };
        let conn = t.conn?;
        let cfg = self.store.conn(conn)?;
        let rt = self.rt.get(&conn);
        let connected = rt.is_some_and(|r| r.status == ConnStatus::Connected);
        let schemas = match rt.map(|r| &r.schemas) {
            Some(Loadable::Loaded(list)) => Some(list.iter().map(|n| n.name.clone()).collect()),
            _ => None,
        };
        Some(ConsoleState {
            conn,
            connected,
            tx: self.tx_mode(conn, s.tx),
            in_tx: self.console_in_tx(tab),
            switch: cfg.schema_switch(),
            schemas,
            schema: s.schema.clone().or_else(|| rt.and_then(|r| r.default_schema.clone())),
        })
    }

    // ---------- events from database threads ----------

    pub fn poll_events(&mut self) {
        while let Ok(done) = self.export_rx.try_recv() {
            match done.result {
                Ok((msg, open_error)) => {
                    // the file was written but did not open: this needs attention, but it is not an export error
                    let level = if open_error.is_some() { Level::Warning } else { Level::Success };
                    self.toasts
                        .set(done.toast, level, msg, open_error)
                        .action(ToastAction::OpenFile(done.path.clone()))
                        .action(ToastAction::ShowInFolder(done.path));
                }
                Err(e) => {
                    self.toasts.set(done.toast, Level::Error, e, None);
                }
            }
        }
        while let Ok(ev) = self.events_rx.try_recv() {
            match ev {
                Event::Connected { conn, version, default_schema, canceller } => {
                    let Some((id, route)) = self.current_conn(conn) else { continue };
                    if route != Route::Main {
                        if let Some(s) = self.rt.get_mut(&id).and_then(|r| r.side.get_mut(&route)) {
                            s.connected = true;
                            s.canceller = Some(canceller);
                        }
                        continue;
                    }
                    // MariaDB goes through the MySQL driver: remember that it is MariaDB, so the icon is right even before connecting
                    let flavor_changed = self.store.connections.iter_mut().find(|c| c.id == id).is_some_and(|c| c.note_server_version(&version));
                    let rt = self.rt.entry(id).or_default();
                    rt.status = ConnStatus::Connected;
                    rt.version = version;
                    rt.default_schema = default_schema;
                    rt.canceller = Some(canceller);
                    // the prompt password worked, so it can now be saved
                    let remember = std::mem::take(&mut rt.remember_password).then(|| rt.session_password.clone()).flatten();
                    let remember_key = std::mem::take(&mut rt.remember_key).then(|| rt.key_password.clone()).flatten();
                    let remember_ssh = std::mem::take(&mut rt.remember_ssh);
                    // expand the connection node in the tree
                    self.tree_open.insert(conn_key(id));
                    let name = self.conn_name(id);
                    // the status line and the tree node tooltip show the server version
                    self.notify(t!("conn-connected", name = name.to_string()), false);
                    let mut saved = Vec::new();
                    if let Some(p) = remember {
                        saved.push(self.store_secret(id, &p));
                    }
                    if let Some(p) = remember_key {
                        saved.push(self.store_key_secret(id, &p));
                    }
                    if remember_ssh
                        && let Some(sid) = self.store.conn(id).and_then(|c| c.ssh.config)
                        && let Some(p) = self.ssh_secrets.get(&sid).cloned()
                    {
                        saved.push(self.store_ssh_secret(sid, &p));
                    }
                    if !saved.is_empty() || flavor_changed {
                        self.save_store();
                    }
                    if let Some(Err(e)) = saved.into_iter().find(Result::is_err) {
                        self.toast(Level::Error, t!("secrets-save-failed", error = e));
                    }
                }
                Event::ConnectFailed { conn, error } => {
                    let Some((id, route)) = self.current_conn(conn) else { continue };
                    let name = self.conn_name(id);
                    if route != Route::Main {
                        // an extra session failed to open: its requests will get the error
                        if let Some(rt) = self.rt.get_mut(&id) {
                            rt.side.remove(&route);
                        }
                        self.sessions.remove(&conn);
                        self.fail_session(conn, &error);
                        self.notify(format!("{name}: {error}"), true);
                        continue;
                    }
                    let ssh_id = self.store.conn(id).filter(|c| c.uses_ssh()).and_then(|c| c.ssh.config);
                    let rt = self.rt.entry(id).or_default();
                    // extra sessions opened with the same settings, so their errors are no longer needed
                    for (_, side) in rt.side.drain() {
                        self.sessions.remove(&side.session);
                    }
                    rt.status = ConnStatus::Failed(error.clone());
                    rt.tx = None;
                    rt.spec = None;
                    rt.session_password = None;
                    rt.key_password = None;
                    rt.remember_password = false;
                    rt.remember_key = false;
                    rt.remember_ssh = false;
                    // the SSH password may not have worked: next time use the keychain or ask again
                    if let Some(sid) = ssh_id {
                        self.ssh_secrets.remove(&sid);
                    }
                    self.fail_pending(id, &error);
                    // connecting may have taken long (SSH, timeout), so the outcome must not get lost in the status line
                    self.toasts.push(Level::Error, name.to_string(), Some(error));
                }
                Event::Response { req, result, .. } => {
                    if let Some((c, s, p)) = self.pending.remove(&req) {
                        self.apply(c, Some(s), p, result);
                    }
                }
                Event::Closed { conn, reason, lost } => {
                    if let Some((id, route)) = self.current_conn(conn) {
                        let rt = self.rt.entry(id).or_default();
                        match route {
                            Route::Main => {
                                if rt.status == ConnStatus::Connected {
                                    rt.status = ConnStatus::Disconnected;
                                    rt.tx = None;
                                    rt.canceller = None;
                                    rt.in_tx = false;
                                    rt.tx_owner = None;
                                }
                            }
                            r => {
                                rt.side.remove(&r);
                            }
                        }
                        // closed by itself while the user was busy with something else: idle timeout (main session) or lost connection
                        if let Some(why) = &reason
                            && (route == Route::Main || lost)
                        {
                            let name = self.conn_name(id);
                            self.toast(if lost { Level::Error } else { Level::Info }, format!("{name}: {why}"));
                        }
                    }
                    self.sessions.remove(&conn);
                    self.fail_session(conn, &reason.unwrap_or_else(|| t!("conn-closed")));
                }
            }
        }
    }

    /// Connection and session kind, if the event came from a session still needed.
    fn current_conn(&self, session: ConnId) -> Option<(ConnId, Route)> {
        let (id, route) = *self.sessions.get(&session)?;
        let rt = self.rt.get(&id)?;
        let current = match route {
            Route::Main => rt.session == Some(session),
            r => rt.side.get(&r).is_some_and(|s| s.session == session),
        };
        current.then_some((id, route))
    }

    /// Response of session `session` to connection request `conn`.
    fn apply(&mut self, conn: ConnId, session: Option<ConnId>, p: Pending, result: Result<Payload, String>) {
        match p {
            Pending::Schemas => {
                let Some(rt) = self.rt.get_mut(&conn) else { return };
                rt.schemas = match result {
                    Ok(Payload::Schemas(list)) => {
                        let default = rt.default_schema.clone().or_else(|| (list.len() == 1).then(|| list[0].clone()));
                        if let Some(d) = default.filter(|d| list.contains(d)) {
                            self.tree_open.insert(schema_key(conn, &d));
                        }
                        Loadable::Loaded(list.into_iter().map(SchemaNode::new).collect())
                    }
                    Err(e) => Loadable::Failed(e),
                    _ => return,
                };
            }
            Pending::Tables(schema) => {
                let Some(node) = self.schema_mut(conn, &schema) else { return };
                node.tables = match result {
                    Ok(Payload::Tables(list)) => Loadable::Loaded(list.into_iter().map(TableNode::new).collect()),
                    Err(e) => Loadable::Failed(e),
                    _ => return,
                };
            }
            Pending::Columns(schema, table) => {
                let Some(t) = self.table_node_mut(conn, &schema, &table) else { return };
                t.columns = match result {
                    Ok(Payload::Columns(c)) => Loadable::Loaded(c),
                    Err(e) => Loadable::Failed(e),
                    _ => return,
                };
            }
            Pending::Details(schema, table) => {
                let Some(t) = self.table_node_mut(conn, &schema, &table) else { return };
                t.details = match result {
                    Ok(Payload::TableDetails(d)) => Loadable::Loaded(d),
                    Err(e) => Loadable::Failed(e),
                    _ => return,
                };
            }
            Pending::Objects(schema) => {
                let Some(node) = self.schema_mut(conn, &schema) else { return };
                node.objects = match result {
                    Ok(Payload::SchemaObjects(o)) => Loadable::Loaded(o),
                    Err(e) => Loadable::Failed(e),
                    _ => return,
                };
            }
            Pending::Source => match result {
                Ok(Payload::Text(text)) => self.handle(Action::NewSqlTab(Some(conn), text)),
                Err(e) => self.toast(Level::Error, e),
                _ => {}
            },
            Pending::Template(schema, table, template) => match result {
                Ok(Payload::Columns(cols)) => {
                    let text = self.template_text(conn, &schema, &table, &cols, template);
                    if let Some(t) = self.table_node_mut(conn, &schema, &table) {
                        t.columns = Loadable::Loaded(cols);
                    }
                    self.handle(Action::NewSqlTab(Some(conn), text));
                }
                Err(e) => self.toast(Level::Error, e),
                _ => {}
            },
            Pending::Search => {
                // search finished: its session is no longer needed
                self.close_side(conn, Route::Search);
                if let Some(vs) = self.value_search.as_mut().filter(|v| v.conn == conn) {
                    vs.took = vs.started.map(|t| t.elapsed());
                    if let (Err(e), Some(job)) = (result, &vs.job)
                        && let Ok(mut p) = job.progress.lock()
                    {
                        p.errors.push(e);
                        p.finished = true;
                        p.stopped = true;
                    }
                }
            }
            Pending::ImportMeta => {
                let Some(d) = self.import_dialog.as_mut().filter(|d| d.conn == conn) else { return };
                match result {
                    Ok(Payload::TableMeta(_, cols, _)) => d.set_columns(Ok(cols)),
                    Err(e) => d.set_columns(Err(e)),
                    _ => {}
                }
            }
            Pending::Import => self.import_finished(conn, result),
            Pending::Plan(tab) => {
                let Some(TabKind::Sql(s)) = self.tab_mut(tab).map(|t| &mut t.kind) else { return };
                let elapsed = s.running.take().map(|(_, t)| t.elapsed()).unwrap_or_default();
                let time = now_hms();
                match result {
                    Ok(Payload::Plan(plan)) => {
                        let head: String = plan.sql.lines().next().unwrap_or("").trim().chars().take(120).collect();
                        s.log.push(LogLine { time, text: format!("{head}\n{}", t!("plan-log-done", time = db::fmt_duration(elapsed))), ok: true });
                        if let Some(old) = s.plan.current.replace(plan) {
                            s.plan.previous = Some(old);
                        }
                        s.plan.error = None;
                        s.plan.selected = None;
                        s.plan.collapsed.clear();
                        s.plan.offset = s.plan.pending_offset.take();
                    }
                    Err(e) => {
                        s.log.push(LogLine { time, text: e.clone(), ok: false });
                        s.plan.error = Some(e);
                    }
                    _ => return,
                }
                if s.log.len() > 500 {
                    s.log.drain(..s.log.len() - 500);
                }
                s.show_plan = true;
                s.results_hidden = false;
            }
            Pending::Sql(tab) => {
                let d = self.dialect(Some(conn));
                let Some(TabKind::Sql(s)) = self.tab_mut(tab).map(|t| &mut t.kind) else { return };
                let started = s.running.take().map(|(_, t)| t);
                let outcome = match result {
                    Ok(Payload::Exec(o)) => o,
                    Err(e) => ExecOutcome { error: Some(e), ..Default::default() },
                    _ => return,
                };
                if let Some(schema) = &outcome.schema {
                    s.schema = Some(schema.clone());
                }
                let in_tx = outcome.in_tx;
                let elapsed = started.map(|t| t.elapsed()).unwrap_or_default();
                let time = now_hms();
                for rs in &outcome.sets {
                    let first = rs.sql.lines().next().unwrap_or("").trim();
                    let head: String = first.chars().take(120).collect();
                    s.log.push(LogLine { time: time.clone(), text: format!("{head}\n{}", rs.summary()), ok: true });
                }
                if let Some(e) = &outcome.error {
                    s.log.push(LogLine { time: time.clone(), text: e.clone(), ok: false });
                }
                if s.log.len() > 500 {
                    s.log.drain(..s.log.len() - 500);
                }
                if let Some(start) = s.run_start {
                    s.exec_marker = Some(ExecMarker { start_byte: start, elapsed, ok: outcome.error.is_none() });
                }
                // unpinned result tabs are replaced by new ones, pinned ones stay;
                // tabs with unsaved edits also stay so the edits are not lost
                s.results.retain(|r| r.pinned || r.grid.is_dirty());
                let titles = std::mem::take(&mut s.run_titles);
                let mut new_ids = Vec::new();
                let mut n = 0;
                for (i, rs) in outcome.sets.into_iter().enumerate() {
                    if !rs.is_query() {
                        continue; // the INSERT/UPDATE outcome is visible in "Output"
                    }
                    n += 1;
                    let mut title = titles
                        .get(i)
                        .cloned()
                        .flatten()
                        .or_else(|| sql::auto_title(&rs.sql, d, crate::ui::editor::TITLE_CHARS))
                        .unwrap_or_else(|| t!("result-title", n = n));
                    if s.results.iter().any(|r| r.title == title) {
                        let base = title.clone();
                        let mut k = 2;
                        while s.results.iter().any(|r| r.title == format!("{base} ({k})")) {
                            k += 1;
                        }
                        title = format!("{base} ({k})");
                    }
                    let mut r = ResultTab::new(title, rs, s.max_rows, conn);
                    r.session = session;
                    new_ids.push(r.id);
                    s.results.push(r);
                }
                s.show_log = n == 0;
                s.show_plan = false;
                // the panel was hidden while the query ran: the arriving result brings it back
                s.results_hidden = false;
                s.active = s.results.len().saturating_sub(1);
                s.error_mark = outcome.error_at.zip(outcome.error.as_ref()).and_then(|((i, b), e)| {
                    let (start, subs) = s.run_spans.get(i)?;
                    let pos = start + sql::unsubstitute(b, subs);
                    (pos <= s.text.len() && s.text.is_char_boundary(pos)).then(|| ErrorMark { pos, message: e.clone() })
                });
                s.run_spans.clear();
                s.error = outcome.error;
                self.scripts_dirty.get_or_insert_with(Instant::now);
                if let Some(v) = in_tx {
                    self.set_session_tx(conn, session, v);
                }
                // whether results are editable: find the source table and its primary key
                for id in new_ids {
                    self.request_edit_meta(conn, tab, id);
                }
            }
            Pending::TxEnd(tab, panel, commit) => {
                let outcome = match result {
                    Ok(Payload::Exec(o)) => o,
                    Err(e) => ExecOutcome { error: Some(e), ..Default::default() },
                    _ => return,
                };
                if let Some(v) = outcome.in_tx {
                    self.set_session_tx(conn, session, v);
                }
                let time = now_hms();
                let msg = match (&outcome.error, outcome.sets.first()) {
                    (Some(e), _) => Err(e.clone()),
                    (None, Some(rs)) => Ok(rs.sql.clone()),
                    (None, None) => Ok(String::new()),
                };
                match self.tab_mut(tab).map(|t| &mut t.kind) {
                    Some(TabKind::Sql(s)) => {
                        s.running = None;
                        let (text, ok) = match &msg {
                            Ok(q) => (q.clone(), true),
                            Err(e) => (e.clone(), false),
                        };
                        s.log.push(LogLine { time, text, ok });
                    }
                    Some(TabKind::Table(tt)) => tt.running = None,
                    None => {}
                }
                let rolled_back = msg.is_ok() && !commit;
                match msg {
                    Ok(q) => self.notify(t!("console-tx-done", sql = q), false),
                    // COMMIT failed: the user thinks the data is written, so this must not be missed
                    Err(e) => self.toast(Level::Error, e),
                }
                // rollback from the data panel: the grid shows values written in the cancelled transaction, so re-read
                if rolled_back && let TxPanel::Data(result) = panel {
                    self.reload_after_rollback(tab, result);
                }
            }
            Pending::Schema(tab) => match result {
                Ok(Payload::Exec(o)) => {
                    if let Some(v) = o.in_tx {
                        self.set_session_tx(conn, session, v);
                    }
                    if let Some(TabKind::Sql(s)) = self.tab_mut(tab).map(|t| &mut t.kind)
                        && let Some(schema) = o.schema
                    {
                        s.schema = Some(schema);
                    }
                    self.scripts_dirty.get_or_insert_with(Instant::now);
                }
                Err(e) => self.notify(e, true),
                _ => {}
            },
            Pending::TableData(tab) => {
                let ro = self.read_only(conn);
                let d = self.dialect(Some(conn));
                let Some(TabKind::Table(t)) = self.tab_mut(tab).map(|t| &mut t.kind) else { return };
                t.running = None;
                t.data = match result {
                    Ok(Payload::Exec(o)) => match (o.error, o.sets.into_iter().next()) {
                        (Some(e), _) => Loadable::Failed(e),
                        (None, Some(mut rs)) => {
                            t.session = session;
                            t.has_next = t.page_size > 0 && rs.rows.len() > t.page_size;
                            if t.page_size > 0 {
                                rs.rows.truncate(t.page_size);
                            }
                            rs.truncated = false;
                            t.grid.prepare(&rs);
                            t.edit = ro.then(|| Err(t!("edit-read-only")));
                            t.grid.sort =
                                t.order.iter().filter_map(|(col, asc)| rs.columns.iter().position(|c| c == col).map(|i| (i, *asc))).collect();
                            Loadable::Loaded(rs)
                        }
                        (None, None) => Loadable::Failed(t!("error-empty-response")),
                    },
                    Err(e) => Loadable::Failed(e),
                    _ => return,
                };
                let links = t.links(d);
                t.grid.set_links(links);
            }
            Pending::TableFks(tab) => {
                let d = self.dialect(Some(conn));
                let Some(TabKind::Table(t)) = self.tab_mut(tab).map(|t| &mut t.kind) else { return };
                t.fks = match result {
                    Ok(Payload::ForeignKeys(k)) => Loadable::Loaded(k),
                    // without keys the table works as before: there are simply no jumps
                    Err(e) => Loadable::Failed(e),
                    _ => return,
                };
                let links = t.links(d);
                t.grid.set_links(links);
            }
            Pending::TableCount(tab) => {
                let Some(TabKind::Table(t)) = self.tab_mut(tab).map(|t| &mut t.kind) else { return };
                t.count = Some(match result {
                    Ok(Payload::Exec(o)) => match o.error {
                        Some(e) => Err(e),
                        None => Ok(o.sets.first().and_then(|r| r.rows.first()).and_then(|r| r.first().cloned().flatten()).unwrap_or_default()),
                    },
                    Err(e) => Err(e),
                    _ => return,
                });
                if t.goto_last {
                    t.goto_last = false;
                    let total = t.count.as_ref().and_then(|c| c.as_ref().ok()).and_then(|n| n.parse::<usize>().ok());
                    if let Some(n) = total
                        && t.page_size > 0
                    {
                        t.page = n.saturating_sub(1) / t.page_size;
                        self.handle(Action::LoadTableData(tab));
                    }
                }
            }
            Pending::Page(tab, id) => {
                let Some(TabKind::Sql(s)) = self.tab_mut(tab).map(|t| &mut t.kind) else { return };
                let Some(r) = s.results.iter_mut().find(|r| r.id == id) else { return };
                r.loading = None;
                match result {
                    Ok(Payload::Exec(o)) => match (o.error, o.sets.into_iter().next()) {
                        (Some(e), _) => r.error = Some(e),
                        (None, Some(rs)) => {
                            if !rs.truncated {
                                r.total = Some((r.offset + rs.rows.len()) as u64);
                            }
                            r.grid = GridState::new(&rs);
                            r.rs = rs;
                            r.edit = Loadable::NotLoaded;
                            r.error = None;
                            self.request_edit_meta(conn, tab, id);
                        }
                        (None, None) => r.error = Some(t!("error-empty-response")),
                    },
                    Err(e) => r.error = Some(e),
                    _ => {}
                }
            }
            Pending::Count(tab, id, goto_last) => {
                let Some(TabKind::Sql(s)) = self.tab_mut(tab).map(|t| &mut t.kind) else { return };
                let Some(r) = s.results.iter_mut().find(|r| r.id == id) else { return };
                r.loading = None;
                match result {
                    Ok(Payload::Count(n)) => {
                        r.total = Some(n);
                        if goto_last && r.page_size > 0 {
                            let offset = (n.saturating_sub(1) as usize / r.page_size) * r.page_size;
                            let page_size = r.page_size;
                            self.handle(Action::ResultPage { tab, result: id, offset, page_size });
                        }
                    }
                    Err(e) => r.error = Some(e),
                    _ => {}
                }
            }
            Pending::Export(job) => self.export_fetched(*job, result),
            Pending::TableColumns(tab) => {
                let ro = self.read_only(conn);
                let Some(TabKind::Table(t)) = self.tab_mut(tab).map(|t| &mut t.kind) else { return };
                t.edit = ro.then(|| Err(t!("edit-read-only")));
                t.columns = match result {
                    Ok(Payload::Columns(c)) => Loadable::Loaded(c),
                    Err(e) => Loadable::Failed(e),
                    _ => return,
                };
            }
            Pending::TableDdl(tab) => {
                let Some(TabKind::Table(t)) = self.tab_mut(tab).map(|t| &mut t.kind) else { return };
                t.ddl = match result {
                    Ok(Payload::Text(s)) => Loadable::Loaded(s),
                    Err(e) => Loadable::Failed(e),
                    _ => return,
                };
            }
            Pending::EditMeta(tab, id, table) => {
                let d = self.dialect(Some(conn));
                let Some(TabKind::Sql(s)) = self.tab_mut(tab).map(|t| &mut t.kind) else { return };
                let Some(r) = s.results.iter_mut().find(|r| r.id == id) else { return };
                r.edit = match result {
                    Ok(Payload::TableMeta(schema, cols, base)) => match edit::parse_source(&r.rs.sql, d) {
                        Some(q) => match EditTarget::build(d, &schema, &q, &r.rs.columns, &cols) {
                            // without a key a row is matched by all columns, which only works in a regular table
                            Ok(t) if t.keyless && !base => Loadable::Failed(t!("edit-view-no-key", table = format!("{}.{}", t.schema, t.table))),
                            Ok(t) => Loadable::Loaded(t),
                            Err(e) => Loadable::Failed(e),
                        },
                        None => Loadable::Failed(t!("edit-not-single-table")),
                    },
                    Err(e) => Loadable::Failed(t!("edit-columns-read-failed", table = table.to_string(), error = e.to_string())),
                    _ => return,
                };
                // foreign-key relations: table keys are read once per result (pages are the same table)
                let Loadable::Loaded(target) = &r.edit else { return };
                match &r.fks {
                    Some(fks) => {
                        let links = result_links(d, target, fks);
                        r.grid.set_links(links);
                    }
                    None => {
                        let (schema, table) = (target.schema.clone(), target.table.clone());
                        self.send_on(conn, Route::Meta, Pending::ResultFks(tab, id), |req| Request::ForeignKeys { req, schema, table });
                    }
                }
            }
            Pending::ResultFks(tab, id) => {
                let d = self.dialect(Some(conn));
                let Some(TabKind::Sql(s)) = self.tab_mut(tab).map(|t| &mut t.kind) else { return };
                let Some(r) = s.results.iter_mut().find(|r| r.id == id) else { return };
                let Ok(Payload::ForeignKeys(fks)) = result else { return };
                if let Loadable::Loaded(target) = &r.edit {
                    let links = result_links(d, target, &fks);
                    r.grid.set_links(links);
                }
                r.fks = Some(fks);
            }
            Pending::Commit(tab, res_id, rows) => {
                let outcome = match result {
                    Ok(Payload::Exec(o)) => o,
                    Err(e) => ExecOutcome { error: Some(e), ..Default::default() },
                    _ => return,
                };
                if let Some(v) = outcome.in_tx {
                    // there was no transaction, and one is open after the write: this write opened it (manual commit)
                    let opened = v && !self.session_in_tx(conn, session);
                    self.set_session_tx(conn, session, v);
                    if opened {
                        self.set_session_tx_owner(conn, session, tab);
                    }
                }
                let time = now_hms();
                let (mut removed, mut added) = (0, 0);
                let (msg, retry) = match self.edit_parts(tab, res_id) {
                    Some((conn, grid, rs, target)) => match &outcome.error {
                        None => {
                            // the grid shows what the database stored, not the entered text: otherwise the next edit
                            // of the same cell would compare against it and not find the row (while the eye would see different data).
                            // Re-read rows are substituted by index before deleted ones are removed.
                            let mut unread = 0;
                            (removed, added) = grid.commit_done(rs, |rs, new_rows| {
                                for (&r, fresh) in rows.iter().zip(&outcome.fresh) {
                                    if let Some(values) = fresh {
                                        target.apply_fresh(rs, r, values);
                                    }
                                }
                                // new rows are the batch's last statements: their row was returned by the INSERT itself (RETURNING)
                                // or by a read right after it; without it the grid lacks the server-generated key
                                let first = outcome.returned.len().saturating_sub(new_rows.len());
                                for (i, &r) in new_rows.iter().enumerate() {
                                    match outcome.returned.get(first + i).cloned().flatten() {
                                        Some(values) => target.apply_fresh(rs, r, &values),
                                        None => unread += 1,
                                    }
                                }
                            });
                            let updated = outcome.sets.len().saturating_sub(removed + added);
                            let done = match (updated, added, removed) {
                                (_, 0, 0) => rows_count(updated),
                                (0, 0, _) => t!("edits-deleted-rows", rows = rows_count(removed)),
                                (_, 0, _) => t!("edits-updated-deleted-rows", updated = rows_count(updated), deleted = rows_count(removed)),
                                _ => {
                                    let mut parts = Vec::new();
                                    if updated > 0 {
                                        parts.push(t!("edits-updated-rows", rows = rows_count(updated)));
                                    }
                                    parts.push(t!("edits-added-rows", rows = rows_count(added)));
                                    if removed > 0 {
                                        parts.push(t!("edits-deleted-rows", rows = rows_count(removed)));
                                    }
                                    parts.join(", ")
                                }
                            };
                            let mut notes: Vec<String> = outcome.note.iter().cloned().collect();
                            if unread > 0 {
                                notes.push(t!("edits-added-unread", n = unread));
                            }
                            (
                                Ok(if notes.is_empty() {
                                    t!("edits-saved-rows", rows = done.as_str())
                                } else {
                                    t!("edits-saved-rows-note", rows = done.as_str(), note = notes.join(" "))
                                }),
                                None,
                            )
                        }
                        Some(e) => {
                            grid.set_committing(false);
                            // the preview window will show the queries and the full error text
                            let stmts = target.batch(rs, grid.edits(), grid.deleted(), &grid.added_rows());
                            (Err(e.clone()), Some((target.dialect, conn, target.table_ref(), stmts, grid.delete_count())))
                        }
                    },
                    None => (outcome.error.clone().map_or_else(|| Ok(t!("edits-saved")), Err), None),
                };
                // deleted rows left the counters; in a table the following rows shifted into their place,
                // so the page is re-read, otherwise "Next" would skip them
                let mut reload = false;
                if removed > 0 || added > 0 {
                    let count = |v: u64| (v + added as u64).saturating_sub(removed as u64);
                    match self.tab_mut(tab).map(|t| &mut t.kind) {
                        Some(TabKind::Sql(s)) => {
                            if let Some(r) = s.results.iter_mut().find(|r| Some(r.id) == res_id) {
                                r.total = r.total.map(count);
                            }
                        }
                        Some(TabKind::Table(t)) => {
                            if let Some(Ok(n)) = &mut t.count
                                && let Ok(v) = n.parse::<u64>()
                            {
                                *n = count(v).to_string();
                            }
                            // added rows stay at the end of the page where they were added: re-read it
                            // only if a deletion shifted the following rows
                            reload = removed > 0 && t.has_next;
                        }
                        None => {}
                    }
                }
                if let Some(TabKind::Sql(s)) = self.tab_mut(tab).map(|t| &mut t.kind) {
                    for rs in &outcome.sets {
                        s.log.push(LogLine { time: time.clone(), text: format!("{}\n{}", rs.sql, rs.summary()), ok: true });
                    }
                    let text = match &msg {
                        Ok(m) => m.clone(),
                        Err(e) => format!("{}\n{e}", t!("edits-save-error")),
                    };
                    s.log.push(LogLine { time, text, ok: msg.is_ok() });
                }
                match msg {
                    Ok(m) => {
                        if self.edit_preview.as_ref().is_some_and(|p| p.tab == tab && p.result == res_id) {
                            self.edit_preview = None;
                        }
                        if reload {
                            self.handle(Action::LoadTableData(tab));
                        }
                        // edits happen often and the result is visible in the table itself, so a notification would be noise
                        self.notify(m, false);
                    }
                    Err(e) => {
                        let short = t!("edits-save-error-short", error = e.lines().next().unwrap_or(""));
                        if let Some((dialect, conn, table, stmts, deletes)) = retry {
                            let target = self.edit_destination(conn, &table);
                            let prod = self.is_prod(conn);
                            self.edit_preview = Some(EditPreview {
                                tab,
                                result: res_id,
                                dialect,
                                target,
                                prod,
                                sql: preview_sql(&stmts),
                                statements: stmts.len(),
                                deletes,
                                busy: false,
                                error: Some(e.clone()),
                            });
                            // the full error text is in the preview window, which opened again
                            self.notify(short, true);
                        } else {
                            self.toasts.push(Level::Error, short, e.contains('\n').then_some(e));
                        }
                    }
                }
            }
        }
    }

    /// Finds the source table of a SQL console result and requests its columns
    /// to determine whether the result is editable.
    /// Foreign keys of a table tab if not read yet (again after reconnecting).
    fn request_fks(&mut self, tab: TabId) {
        let Some(t) = self.tabs.iter().find(|t| t.id == tab) else { return };
        let (Some(conn), TabKind::Table(tt)) = (t.conn, &t.kind) else { return };
        if !tt.fks.is_not_loaded() || !matches!(tt.kind, TableKind::Table | TableKind::Foreign) {
            return;
        }
        let (schema, table) = (tt.schema.clone(), tt.table.clone());
        if let Some(TabKind::Table(tt)) = self.tab_mut(tab).map(|t| &mut t.kind) {
            tt.fks = Loadable::Loading;
        }
        if self.send_on(conn, Route::Meta, Pending::TableFks(tab), |req| Request::ForeignKeys { req, schema, table }).is_none()
            && let Some(TabKind::Table(tt)) = self.tab_mut(tab).map(|t| &mut t.kind)
        {
            tt.fks = Loadable::NotLoaded;
        }
    }

    fn request_edit_meta(&mut self, conn: ConnId, tab: TabId, result: u64) {
        let d = self.dialect(Some(conn));
        let ro = self.read_only(conn);
        let Some(TabKind::Sql(s)) = self.tab_mut(tab).map(|t| &mut t.kind) else { return };
        let Some(r) = s.results.iter_mut().find(|r| r.id == result) else { return };
        if ro {
            r.edit = Loadable::Failed(t!("edit-read-only"));
            return;
        }
        let Some((schema, table)) = edit::source_table(&r.rs.sql, d) else {
            r.edit = Loadable::Failed(t!("edit-not-single-table-detail"));
            return;
        };
        let Some(schema) = schema.or_else(|| r.rs.source_schema.clone()) else {
            r.edit = Loadable::Failed(t!("edit-schema-unknown"));
            return;
        };
        r.edit = Loadable::Loading;
        let t2 = table.clone();
        // in the same session the result came from: temporary tables are visible there too
        let session = r.session;
        if self.send_to(conn, session, Pending::EditMeta(tab, result, table), |req| Request::TableMeta { req, schema, table: t2 }).is_none()
            && let Some(TabKind::Sql(s)) = self.tab_mut(tab).map(|t| &mut t.kind)
            && let Some(r) = s.results.iter_mut().find(|r| r.id == result)
        {
            r.edit = Loadable::Failed(t!("edit-no-connection"));
        }
    }

    /// Table edits: (connection, table state, data, where to write).
    fn edit_parts(&mut self, tab: TabId, result: Option<u64>) -> Option<(ConnId, &mut GridState, &mut ResultSet, &EditTarget)> {
        let t = self.tabs.iter_mut().find(|t| t.id == tab)?;
        let tab_conn = t.conn;
        match (&mut t.kind, result) {
            (TabKind::Sql(s), Some(id)) => {
                let r = s.results.iter_mut().find(|r| r.id == id)?;
                let Loadable::Loaded(target) = &r.edit else { return None };
                // not the console's connection (it may have been switched), but where the rows came from
                Some((r.conn, &mut r.grid, &mut r.rs, target))
            }
            (TabKind::Table(tt), None) => {
                let Some(Ok(target)) = &tt.edit else { return None };
                let Loadable::Loaded(rs) = &mut tt.data else { return None };
                Some((tab_conn?, &mut tt.grid, rs, target))
            }
            _ => None,
        }
    }

    /// Why edits cannot be written right now, when [`Self::edit_parts`] found nothing.
    /// Doing nothing silently is not an option: the user would think the changes were written.
    fn edit_unavailable(&self, tab: TabId, result: Option<u64>) -> String {
        let Some(t) = self.tabs.iter().find(|t| t.id == tab) else { return t!("edits-target-gone") };
        match (&t.kind, result) {
            (TabKind::Sql(s), Some(id)) => match s.results.iter().find(|r| r.id == id).map(|r| &r.edit) {
                Some(Loadable::Failed(e)) => t!("edits-target-failed", reason = e.to_string()),
                Some(_) => t!("edits-target-loading"),
                None => t!("edits-target-gone"),
            },
            (TabKind::Table(tt), None) => match &tt.edit {
                Some(Err(e)) => t!("edits-target-failed", reason = e.to_string()),
                _ if t.conn.is_none() => t!("edits-no-connection"),
                _ => t!("edits-target-loading"),
            },
            _ => t!("edits-target-gone"),
        }
    }

    /// Session the table or result data was obtained in.
    fn data_session(&self, tab: TabId, result: Option<u64>) -> Option<ConnId> {
        let t = self.tabs.iter().find(|t| t.id == tab)?;
        match (&t.kind, result) {
            (TabKind::Sql(s), Some(id)) => s.results.iter().find(|r| r.id == id)?.session,
            (TabKind::Table(tt), None) => tt.session,
            _ => None,
        }
    }

    /// Connection and session where the table or console result data was obtained.
    fn data_source(&self, tab: TabId, result: Option<u64>) -> Option<(ConnId, Option<ConnId>)> {
        let t = self.tabs.iter().find(|t| t.id == tab)?;
        match (&t.kind, result) {
            (TabKind::Sql(s), Some(id)) => s.results.iter().find(|r| r.id == id).map(|r| (r.conn, r.session)),
            (TabKind::Table(tt), None) => Some((t.conn?, tt.session)),
            _ => None,
        }
    }

    fn fresh_data(&self, tab: TabId, result: Option<u64>) -> bool {
        match self.data_source(tab, result) {
            Some((c, Some(s))) => self.session_alive(c, s),
            _ => false,
        }
    }

    /// After a rollback from the data panel the grid shows values written in the cancelled transaction: re-read the data.
    /// If re-reading is impossible (unsaved edits, the query cannot be repeated), warn that the grid is stale.
    fn reload_after_rollback(&mut self, tab: TabId, result: Option<u64>) {
        let Some(t) = self.tabs.iter().find(|t| t.id == tab) else { return };
        match (&t.kind, result) {
            (TabKind::Table(tt), None) if !tt.grid.is_dirty() => self.handle(Action::LoadTableData(tab)),
            (TabKind::Sql(s), Some(id)) => {
                let Some(r) = s.results.iter().find(|r| r.id == id) else { return };
                if r.grid.is_dirty() || !r.rs.replayable {
                    self.notify(t!("tx-rollback-stale"), true);
                } else {
                    let (offset, page_size) = (r.offset, r.page_size);
                    self.handle(Action::ResultPage { tab, result: id, offset, page_size });
                }
            }
            (TabKind::Table(_), None) => self.notify(t!("tx-rollback-stale"), true),
            _ => {}
        }
    }

    /// The tab (a table or any console result) has changes not written to the database.
    /// This includes an open transaction in the console's own session and a transaction opened by
    /// the tab's edits under manual commit: closing the tab rolls them back.
    pub fn tab_has_unsaved_edits(&self, tab: TabId) -> bool {
        match self.tabs.iter().find(|t| t.id == tab).map(|t| &t.kind) {
            Some(TabKind::Sql(s)) => s.results.iter().any(|r| r.grid.is_dirty()) || self.console_owns_open_tx(tab) || self.data_owns_open_tx(tab),
            Some(TabKind::Table(t)) => t.grid.is_dirty() || self.data_owns_open_tx(tab),
            None => false,
        }
    }

    /// The table or the tab's results have edits not written to the database.
    pub fn tab_has_dirty_grid(&self, tab: TabId) -> bool {
        match self.tabs.iter().find(|t| t.id == tab).map(|t| &t.kind) {
            Some(TabKind::Sql(s)) => s.results.iter().any(|r| r.grid.is_dirty()),
            Some(TabKind::Table(t)) => t.grid.is_dirty(),
            None => false,
        }
    }

    /// Unsaved edits or an uncommitted transaction in any session.
    pub fn any_unsaved_edits(&self) -> bool {
        self.tabs.iter().any(|t| self.tab_has_unsaved_edits(t.id)) || self.rt.values().any(|r| r.in_tx || r.side.values().any(|s| s.in_tx))
    }

    pub fn close_tab(&mut self, tab: TabId) {
        // the script file stays on disk; before closing we flush what is not saved yet
        self.flush_scripts();
        if let Some(i) = self.tabs.iter().position(|t| t.id == tab) {
            if self.tabs[i].is_running() {
                self.handle(Action::Cancel(tab));
            }
            self.rollback_owned_tx(tab);
            if let Some(conn) = self.tabs[i].conn {
                self.close_side(conn, Route::Console(tab));
            }
            self.tabs.remove(i);
            if self.active_tab >= self.tabs.len() || self.active_tab > i {
                self.active_tab = self.active_tab.saturating_sub(1);
            }
            self.scripts_dirty.get_or_insert_with(Instant::now);
        }
    }

    /// Move an editor tab before another tab (`None` means to the end); the same tab stays active
    pub fn move_tab(&mut self, tab: TabId, before: Option<TabId>) {
        let Some(from) = self.tabs.iter().position(|t| t.id == tab) else { return };
        if before == Some(tab) {
            return;
        }
        if let Some(b) = before
            && !self.tabs.iter().any(|t| t.id == b)
        {
            return;
        }
        let active_id = self.tabs.get(self.active_tab).map(|t| t.id);
        let moved = self.tabs.remove(from);
        // find the `before` index after removal: ignore the shift from the removed tab
        let to = match before {
            Some(b) => self.tabs.iter().position(|t| t.id == b).unwrap_or(self.tabs.len()),
            None => self.tabs.len(),
        };
        self.tabs.insert(to, moved);
        if let Some(id) = active_id
            && let Some(i) = self.tabs.iter().position(|t| t.id == id)
        {
            self.active_tab = i;
        }
        // `to == from`: the tab was dropped in its own place, the order did not change
        if to != from {
            self.scripts_dirty.get_or_insert_with(Instant::now);
        }
    }

    pub fn close_other_tabs(&mut self, tab: TabId) {
        self.flush_scripts();
        let closing: Vec<(Option<ConnId>, TabId)> = self.tabs.iter().filter(|t| t.id != tab && !t.is_running()).map(|t| (t.conn, t.id)).collect();
        for (conn, id) in closing {
            self.rollback_owned_tx(id);
            if let Some(conn) = conn {
                self.close_side(conn, Route::Console(id));
            }
        }
        self.tabs.retain(|t| t.id == tab || t.is_running());
        self.active_tab = self.tabs.iter().position(|t| t.id == tab).unwrap_or(0);
        self.scripts_dirty.get_or_insert_with(Instant::now);
    }

    /// Hide or bring back the active script's results panel (Ctrl+R). Does not open an empty panel.
    pub fn toggle_results(&mut self) {
        if let Some(TabKind::Sql(s)) = self.tabs.get_mut(self.active_tab).map(|t| &mut t.kind)
            && s.has_output()
        {
            s.results_hidden = !s.results_hidden;
        }
    }

    pub fn close_result(&mut self, tab: TabId, id: u64) {
        if let Some(TabKind::Sql(s)) = self.tab_mut(tab).map(|t| &mut t.kind)
            && let Some(i) = s.results.iter().position(|r| r.id == id)
        {
            s.results.remove(i);
            if s.active > i || s.active >= s.results.len() {
                s.active = s.active.saturating_sub(1);
            }
            if s.results.is_empty() {
                s.show_log = true;
            }
        }
    }

    /// Tab or result name for the confirmation text.
    pub fn close_target_name(&self, req: CloseRequest) -> String {
        match req {
            CloseRequest::Tab(tab) => self.tabs.iter().find(|t| t.id == tab).map(Tab::title).unwrap_or_default(),
            CloseRequest::Result(tab, id) => match self.tabs.iter().find(|t| t.id == tab).map(|t| &t.kind) {
                Some(TabKind::Sql(s)) => s.results.iter().find(|r| r.id == id).map(|r| r.title.clone()).unwrap_or_default(),
                _ => String::new(),
            },
            CloseRequest::OtherTabs(_) | CloseRequest::App => String::new(),
        }
    }

    /// Unsaved edits in the result/table: reloading data would lose them.
    fn has_unsaved(&self, tab: TabId, result: Option<u64>) -> bool {
        match (self.tabs.iter().find(|t| t.id == tab).map(|t| &t.kind), result) {
            (Some(TabKind::Sql(s)), Some(id)) => s.results.iter().any(|r| r.id == id && r.grid.is_dirty()),
            (Some(TabKind::Table(t)), None) => t.grid.is_dirty(),
            _ => false,
        }
    }

    fn schema_mut(&mut self, conn: ConnId, schema: &str) -> Option<&mut SchemaNode> {
        match &mut self.rt.get_mut(&conn)?.schemas {
            Loadable::Loaded(list) => list.iter_mut().find(|s| s.name == schema),
            _ => None,
        }
    }

    fn table_node_mut(&mut self, conn: ConnId, schema: &str, table: &str) -> Option<&mut TableNode> {
        match &mut self.schema_mut(conn, schema)?.tables {
            Loadable::Loaded(list) => list.iter_mut().find(|t| t.info.name == table),
            _ => None,
        }
    }

    /// Object name for a template query: without schema if it is the connection's default schema.
    pub fn object_name(&self, conn: ConnId, schema: &str, name: &str) -> String {
        let d = self.store.conn(conn).map(|c| Dialect::from(c.driver)).unwrap_or(Dialect::Generic);
        let default = self.rt.get(&conn).and_then(|r| r.default_schema.as_deref());
        sqlgen::object_name(d, schema, name, default)
    }

    fn template_text(&self, conn: ConnId, schema: &str, table: &str, cols: &[ColumnInfo], template: sqlgen::Template) -> String {
        let d = self.store.conn(conn).map(|c| Dialect::from(c.driver)).unwrap_or(Dialect::Generic);
        sqlgen::table_template(d, &self.object_name(conn, schema, table), cols, template)
    }

    /// Schemas the "all schemas" search scans: those visible in the tree, minus MySQL system databases.
    pub fn search_schemas(&self, conn: ConnId) -> Vec<String> {
        let Some(Loadable::Loaded(list)) = self.rt.get(&conn).map(|r| &r.schemas) else { return Vec::new() };
        let visible = self.store.conn(conn).map(|c| c.visible_schemas.clone()).unwrap_or_default();
        let mysql = self.store.conn(conn).is_some_and(|c| c.driver == DriverKind::MySql);
        list.iter()
            .map(|s| s.name.clone())
            .filter(|s| visible.is_empty() || visible.contains(s))
            .filter(|s| !(mysql && MYSQL_SYSTEM_SCHEMAS.contains(&s.to_ascii_lowercase().as_str())))
            .collect()
    }

    /// Remember a connections folder: it stays in the tree even after all its connections leave it.
    fn remember_folder(&mut self, name: &str) {
        if !name.is_empty() && !self.store.folders.iter().any(|f| f == name) {
            self.store.folders.push(name.to_string());
        }
    }

    /// Connection the tab's result came from (for a table, its connection).
    fn result_conn(&self, tab: TabId, result: Option<u64>) -> Option<ConnId> {
        let t = self.tabs.iter().find(|t| t.id == tab)?;
        match (&t.kind, result) {
            (TabKind::Sql(s), Some(id)) => s.results.iter().find(|r| r.id == id).map(|r| r.conn),
            _ => t.conn,
        }
    }

    /// Stop the running value search: a flag for the table loop and cancellation of the current request.
    fn stop_value_search(&mut self) {
        let Some(vs) = &self.value_search else { return };
        let Some(job) = vs.job.as_ref().filter(|j| j.progress.lock().is_ok_and(|p| !p.finished)) else { return };
        job.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        let conn = vs.conn;
        let canceller = self.rt.get(&conn).and_then(|rt| match self.route(conn, Route::Search) {
            Route::Main => rt.canceller.clone(),
            r => rt.side.get(&r)?.canceller.clone(),
        });
        if let Some(c) = canceller {
            c.cancel();
        }
    }

    /// Loads autocomplete metadata along schema → tables → columns.
    /// Leaves loaded and loading parts alone; does nothing without a live connection.
    /// Autocomplete needs a closed connection: open it if all passwords are already available (this run's
    /// or from the keychain). We never show a password prompt mid-typing: autocomplete asks the user to connect.
    fn connect_for_completion(&mut self, id: ConnId) {
        if self.rt.get(&id).is_some_and(|r| r.needs_login || r.status != ConnStatus::Disconnected) {
            return;
        }
        let shown = self.password_prompt.take();
        self.connect(id);
        if self.password_prompt.take().is_some() {
            self.rt.entry(id).or_default().needs_login = true;
        }
        self.password_prompt = shown;
    }

    fn load_meta(&mut self, id: ConnId, needs: Vec<Need>) {
        if needs.contains(&Need::Connect) {
            self.connect_for_completion(id);
            return;
        }
        for need in needs {
            let Some(rt) = self.rt.get(&id).filter(|r| r.status == ConnStatus::Connected) else { return };
            let schemas = match &rt.schemas {
                Loadable::NotLoaded => {
                    self.handle(Action::LoadSchemas(id));
                    continue;
                }
                Loadable::Loaded(list) => list,
                _ => continue,
            };
            let action = match need {
                Need::Connect | Need::Schemas => None,
                Need::Tables(s) => match schemas.iter().find(|n| n.name == s) {
                    Some(n) if n.tables.is_not_loaded() => Some(Action::LoadTables(id, s)),
                    _ => None,
                },
                Need::Columns(s, t) => match schemas.iter().find(|n| n.name == s).map(|n| &n.tables) {
                    Some(Loadable::NotLoaded) => Some(Action::LoadTables(id, s)),
                    Some(Loadable::Loaded(tables)) => match tables.iter().find(|x| x.info.name == t) {
                        Some(x) if x.columns.is_not_loaded() => Some(Action::LoadColumns(id, s, t)),
                        _ => None,
                    },
                    _ => None,
                },
                Need::ForeignKeys(s, t) => match schemas.iter().find(|n| n.name == s).map(|n| &n.tables) {
                    Some(Loadable::NotLoaded) => Some(Action::LoadTables(id, s)),
                    Some(Loadable::Loaded(tables)) => match tables.iter().find(|x| x.info.name == t) {
                        Some(x) if x.details.is_not_loaded() => Some(Action::LoadDetails(id, s, t)),
                        _ => None,
                    },
                    _ => None,
                },
            };
            if let Some(a) = action {
                self.handle(a);
            }
        }
    }

    // ---------- actions ----------

    pub fn handle(&mut self, action: Action) {
        match action {
            Action::NewConnection => {
                let id = self.store.alloc_id();
                let ssh = self.ssh_for_dialog();
                self.conn_dialog = Some(
                    ConnDialog::new(ConnectionConfig::new(id, DriverKind::Postgres), true)
                        .with_ssh(ssh, self.ssh_in_use(id))
                        .with_folders(self.folders()),
                );
            }
            Action::EditConnection(id) => {
                if let Some(c) = self.config_for_dialog(id) {
                    let ssh = self.ssh_for_dialog();
                    self.conn_dialog = Some(ConnDialog::new(c, false).with_ssh(ssh, self.ssh_in_use(id)).with_folders(self.folders()));
                }
            }
            Action::DuplicateConnection(id) => {
                if let Some(mut c) = self.config_for_dialog(id) {
                    c.id = self.store.alloc_id();
                    c.name = self.copy_name(&c.name);
                    // a copy has its own keychain entry: a shared one would be deleted by removing
                    // either of the two connections or by unchecking "save password" on one
                    c.secret_id.clear();
                    c.tls.key_secret_id.clear();
                    let new_id = c.id;
                    let ssh = self.ssh_for_dialog();
                    let mut d = ConnDialog::new(c, true).with_ssh(ssh, self.ssh_in_use(new_id)).with_folders(self.folders());
                    d.copy_of = Some(id);
                    self.conn_dialog = Some(d);
                }
            }
            Action::DeleteConnection(id) => self.delete_confirm = Some(id),
            Action::Connect(id) => self.connect(id),
            Action::Disconnect(id) => self.disconnect(id),
            Action::Refresh(id) => {
                if let Some(rt) = self.rt.get_mut(&id) {
                    rt.schemas = Loadable::NotLoaded;
                }
                if !matches!(self.rt.get(&id).map(|r| &r.status), Some(ConnStatus::Connected | ConnStatus::Connecting)) {
                    self.connect(id);
                }
            }
            Action::LoadSchemas(id) => {
                if let Some(rt) = self.rt.get_mut(&id) {
                    rt.schemas = Loadable::Loading;
                }
                if self.send_on(id, Route::Meta, Pending::Schemas, |req| Request::Schemas { req }).is_none()
                    && let Some(rt) = self.rt.get_mut(&id)
                {
                    rt.schemas = Loadable::NotLoaded;
                }
            }
            Action::LoadTables(id, schema) => {
                if let Some(n) = self.schema_mut(id, &schema) {
                    n.tables = Loadable::Loading;
                }
                let s = schema.clone();
                // the request did not go out: do not leave the node stuck in "loading" forever
                if self.send_on(id, Route::Meta, Pending::Tables(schema.clone()), |req| Request::Tables { req, schema: s }).is_none()
                    && let Some(n) = self.schema_mut(id, &schema)
                {
                    n.tables = Loadable::NotLoaded;
                }
            }
            Action::LoadColumns(id, schema, table) => {
                let set = |app: &mut Self, state: Loadable<Vec<ColumnInfo>>| {
                    if let Some(t) = app.table_node_mut(id, &schema, &table) {
                        t.columns = state;
                    }
                };
                set(self, Loadable::Loading);
                let (s, t) = (schema.clone(), table.clone());
                if self
                    .send_on(id, Route::Meta, Pending::Columns(schema.clone(), table.clone()), |req| Request::Columns { req, schema: s, table: t })
                    .is_none()
                {
                    set(self, Loadable::NotLoaded);
                }
            }
            Action::LoadMeta(id, needs) => self.load_meta(id, needs),
            Action::LoadDetails(id, schema, table) => {
                let set = |app: &mut Self, state: Loadable<TableDetails>| {
                    if let Some(t) = app.table_node_mut(id, &schema, &table) {
                        t.details = state;
                    }
                };
                set(self, Loadable::Loading);
                let (s, t) = (schema.clone(), table.clone());
                if self
                    .send_on(id, Route::Meta, Pending::Details(schema.clone(), table.clone()), |req| Request::TableDetails {
                        req,
                        schema: s,
                        table: t,
                    })
                    .is_none()
                {
                    set(self, Loadable::NotLoaded);
                }
            }
            Action::LoadObjects(id, schema) => {
                if let Some(n) = self.schema_mut(id, &schema) {
                    n.objects = Loadable::Loading;
                }
                let s = schema.clone();
                if self.send_on(id, Route::Meta, Pending::Objects(schema.clone()), |req| Request::SchemaObjects { req, schema: s }).is_none()
                    && let Some(n) = self.schema_mut(id, &schema)
                {
                    n.objects = Loadable::NotLoaded;
                }
            }
            Action::OpenSource { conn, schema, of } => {
                self.send_on(conn, Route::Meta, Pending::Source, |req| Request::Source { req, schema, of });
            }
            Action::SqlTemplate { conn, schema, table, template } => {
                let loaded = match self.table_node_mut(conn, &schema, &table).map(|t| &t.columns) {
                    Some(Loadable::Loaded(cols)) => Some(cols.clone()),
                    _ => None,
                };
                match loaded {
                    Some(cols) => {
                        let text = self.template_text(conn, &schema, &table, &cols, template);
                        self.handle(Action::NewSqlTab(Some(conn), text));
                    }
                    None => {
                        let (s, t) = (schema.clone(), table.clone());
                        self.send_on(conn, Route::Meta, Pending::Template(schema, table, template), |req| Request::Columns {
                            req,
                            schema: s,
                            table: t,
                        });
                    }
                }
            }
            Action::SetConnFolder(id, folder) => {
                let folder = folder.trim().to_string();
                if let Some(c) = self.store.connections.iter_mut().find(|c| c.id == id) {
                    c.folder = folder.clone();
                    self.remember_folder(&folder);
                    // the connection was moved into a collapsed folder, so expand it so the connection does not disappear from view
                    self.tree_closed.remove(&folder_key(&folder));
                    self.save_store();
                }
            }
            Action::RenameFolder(old, new) => {
                let new = new.trim().to_string();
                if new.is_empty() {
                    return self.handle(Action::DeleteFolder(old));
                }
                for c in self.store.connections.iter_mut().filter(|c| c.folder == old) {
                    c.folder = new.clone();
                }
                self.store.folders.retain(|f| *f != old);
                self.remember_folder(&new);
                if self.tree_closed.remove(&folder_key(&old)) {
                    self.tree_closed.insert(folder_key(&new));
                }
                if self.tree_sel == Some(TreeSel::Folder(old)) {
                    self.tree_sel = Some(TreeSel::Folder(new));
                }
                self.save_store();
            }
            Action::DeleteFolder(name) => {
                for c in self.store.connections.iter_mut().filter(|c| c.folder == name) {
                    c.folder.clear();
                }
                self.store.folders.retain(|f| *f != name);
                self.tree_closed.remove(&folder_key(&name));
                if self.tree_sel == Some(TreeSel::Folder(name)) {
                    self.tree_sel = None;
                }
                self.save_store();
            }
            Action::NewConnectionIn { driver, mariadb, folder } => {
                let id = self.store.alloc_id();
                let mut cfg = ConnectionConfig::new(id, driver);
                cfg.mariadb = mariadb && driver == DriverKind::MySql;
                cfg.folder = folder;
                let ssh = self.ssh_for_dialog();
                self.conn_dialog = Some(ConnDialog::new(cfg, true).with_ssh(ssh, self.ssh_in_use(id)).with_folders(self.folders()));
            }
            Action::OpenPrompt(kind) => {
                let text = match &kind {
                    PromptKind::RenameFolder(old) => old.clone(),
                    _ => String::new(),
                };
                self.prompt = Some(TextPrompt { kind, text, error: None });
            }
            Action::SubmitPrompt => {
                let Some((kind, text)) = self.prompt.as_ref().map(|p| (p.kind.clone(), p.text.trim().to_string())) else { return };
                let exists = |app: &App, name: &str| app.folders().iter().any(|f| f == name);
                let outcome = match kind {
                    PromptKind::NewFolder { .. } | PromptKind::RenameFolder(_) if text.is_empty() => Err(t!("folder-need-name")),
                    PromptKind::NewFolder { conn: None } if exists(self, &text) => Err(t!("folder-exists", name = text.as_str())),
                    PromptKind::NewFolder { conn } => {
                        self.remember_folder(&text);
                        self.tree_closed.remove(&folder_key(&text));
                        match conn {
                            Some(id) => self.handle(Action::SetConnFolder(id, text.clone())),
                            None => self.save_store(),
                        }
                        self.tree_sel = Some(TreeSel::Folder(text));
                        Ok(())
                    }
                    PromptKind::RenameFolder(old) if text != old && exists(self, &text) => Err(t!("folder-exists", name = text.as_str())),
                    PromptKind::RenameFolder(old) => {
                        self.handle(Action::RenameFolder(old, text));
                        Ok(())
                    }
                    PromptKind::Url => match ConnectionConfig::new(0, DriverKind::Postgres).apply_url(&text) {
                        Ok(()) => {
                            self.handle(Action::NewConnectionFromUrl(text));
                            Ok(())
                        }
                        Err(e) => Err(e),
                    },
                };
                match outcome {
                    Ok(()) => self.prompt = None,
                    Err(e) => {
                        if let Some(p) = &mut self.prompt {
                            p.error = Some(e);
                        }
                    }
                }
            }
            Action::SetVisibleSchemas(id, list) => {
                if let Some(c) = self.store.connections.iter_mut().find(|c| c.id == id) {
                    c.visible_schemas = list;
                    self.save_store();
                }
            }
            Action::NewConnectionFromUrl(url) => {
                let id = self.store.alloc_id();
                let mut cfg = ConnectionConfig::new(id, DriverKind::Postgres);
                match cfg.apply_url(&url) {
                    Ok(()) => {
                        let ssh = self.ssh_for_dialog();
                        self.conn_dialog = Some(ConnDialog::new(cfg, true).with_ssh(ssh, self.ssh_in_use(id)).with_folders(self.folders()));
                    }
                    Err(e) => self.notify(e, true),
                }
            }
            Action::OpenValueSearch { conn, schema, needle } => {
                self.stop_value_search();
                self.value_search =
                    Some(ValueSearch { conn, needle, mode: search::Mode::Exact, schema, job: None, started: None, took: None, focus: true });
                // choosing a schema needs the list of schemas
                match self.rt.get(&conn).map(|r| (&r.status, r.schemas.is_not_loaded())) {
                    Some((ConnStatus::Connected, true)) => self.handle(Action::LoadSchemas(conn)),
                    Some((ConnStatus::Connected | ConnStatus::Connecting, _)) => {}
                    _ => self.connect(conn),
                }
            }
            Action::StartValueSearch => {
                let Some(vs) = &self.value_search else { return };
                let (conn, needle, mode) = (vs.conn, vs.needle.trim().to_string(), vs.mode);
                if needle.is_empty() || vs.job.as_ref().is_some_and(|j| j.progress.lock().is_ok_and(|p| !p.finished)) {
                    return;
                }
                let schemas = match &vs.schema {
                    Some(s) => vec![s.clone()],
                    None => self.search_schemas(conn),
                };
                if schemas.is_empty() {
                    return self.notify(t!("vsearch-no-schemas"), true);
                }
                let job = search::Job::new(schemas, needle, mode);
                let j = job.clone();
                if self.send_on(conn, Route::Search, Pending::Search, |req| Request::Search { req, job: j }).is_some()
                    && let Some(vs) = &mut self.value_search
                {
                    vs.job = Some(job);
                    vs.started = Some(Instant::now());
                    vs.took = None;
                } else {
                    self.notify(t!("vsearch-not-connected"), true);
                }
            }
            Action::StopValueSearch => self.stop_value_search(),
            Action::CloseValueSearch => {
                self.stop_value_search();
                self.value_search = None;
            }
            Action::NewSqlTab(conn, text) => {
                let s = self.new_script(text);
                self.add_tab(conn, TabKind::Sql(s));
                self.scripts_dirty.get_or_insert_with(Instant::now);
            }
            Action::OpenTable { conn, schema, table, kind, view } => {
                let existing = self
                    .tabs
                    .iter()
                    .position(|t| t.conn == Some(conn) && matches!(&t.kind, TabKind::Table(tt) if tt.schema == schema && tt.table == table));
                let id = match existing {
                    Some(i) => {
                        self.active_tab = i;
                        if let TabKind::Table(t) = &mut self.tabs[i].kind {
                            t.view = view;
                        }
                        self.tabs[i].id
                    }
                    None => self.add_tab(Some(conn), TabKind::Table(TableTab::new(schema, table, kind, view, String::new()))),
                };
                self.handle(Action::LoadTableView(id));
            }
            Action::FindValue { tab, result, value } => {
                if let Some(conn) = self.result_conn(tab, result) {
                    self.handle(Action::OpenValueSearch { conn, schema: None, needle: value });
                }
            }
            Action::FollowKey { tab, result, goto } => {
                let Some(conn) = self.result_conn(tab, result) else { return };
                let filter = key_filter(self.dialect(Some(conn)), &goto.filter);
                self.handle(Action::OpenTableWhere { conn, schema: goto.schema, table: goto.table, filter });
            }
            Action::OpenTableWhere { conn, schema, table, filter } => {
                let existing = self
                    .tabs
                    .iter()
                    .position(|t| t.conn == Some(conn) && matches!(&t.kind, TabKind::Table(tt) if tt.schema == schema && tt.table == table));
                match existing {
                    Some(i) => {
                        self.active_tab = i;
                        let id = self.tabs[i].id;
                        if self.has_unsaved(id, None) {
                            // do not discard edits: the tab is open but the condition does not change
                            self.notify(t!("tabs-unsaved"), true);
                            return;
                        }
                        if let TabKind::Table(t) = &mut self.tabs[i].kind {
                            t.view = TableView::Data;
                            t.filter = filter;
                            t.page = 0;
                            t.count = None;
                            t.data = Loadable::NotLoaded;
                        }
                        self.handle(Action::LoadTableView(id));
                    }
                    None => {
                        let id = self.add_tab(Some(conn), TabKind::Table(TableTab::new(schema, table, TableKind::Table, TableView::Data, filter)));
                        self.handle(Action::LoadTableView(id));
                    }
                }
            }
            Action::LoadTableView(tab) => {
                let Some(t) = self.tabs.iter().find(|t| t.id == tab) else { return };
                let (Some(conn), TabKind::Table(tt)) = (t.conn, &t.kind) else { return };
                let (schema, table) = (tt.schema.clone(), tt.table.clone());
                let need_columns = tt.columns.is_not_loaded() && matches!(tt.view, TableView::Data | TableView::Columns);
                if need_columns {
                    let (s2, t2) = (schema.clone(), table.clone());
                    if let Some(TabKind::Table(tt)) = self.tab_mut(tab).map(|t| &mut t.kind) {
                        tt.columns = Loadable::Loading;
                    }
                    self.send_on(conn, Route::Meta, Pending::TableColumns(tab), |req| Request::Columns { req, schema: s2, table: t2 });
                }
                self.request_fks(tab);
                let Some(TabKind::Table(tt)) = self.tabs.iter().find(|t| t.id == tab).map(|t| &t.kind) else { return };
                match tt.view {
                    TableView::Data if tt.data.is_not_loaded() => self.handle(Action::LoadTableData(tab)),
                    TableView::Ddl if tt.ddl.is_not_loaded() => {
                        if let Some(TabKind::Table(tt)) = self.tab_mut(tab).map(|t| &mut t.kind) {
                            tt.ddl = Loadable::Loading;
                        }
                        self.send_on(conn, Route::Meta, Pending::TableDdl(tab), |req| Request::Ddl { req, schema, table });
                    }
                    _ => {}
                }
            }
            Action::LoadTableData(tab) => {
                if self.has_unsaved(tab, None) {
                    self.notify(t!("tabs-unsaved"), true);
                    return;
                }
                // After reconnecting, columns must be read again.
                let columns = self.tabs.iter().find(|t| t.id == tab).and_then(|t| match &t.kind {
                    TabKind::Table(tt) if tt.columns.is_not_loaded() => Some((t.conn?, tt.schema.clone(), tt.table.clone())),
                    _ => None,
                });
                if let Some((conn, schema, table)) = columns {
                    if let Some(TabKind::Table(tt)) = self.tab_mut(tab).map(|t| &mut t.kind) {
                        tt.columns = Loadable::Loading;
                    }
                    if self.send_on(conn, Route::Meta, Pending::TableColumns(tab), |req| Request::Columns { req, schema, table }).is_none()
                        && let Some(TabKind::Table(tt)) = self.tab_mut(tab).map(|t| &mut t.kind)
                    {
                        tt.columns = Loadable::NotLoaded;
                    }
                }
                self.request_fks(tab);
                let d = self.tabs.iter().find(|t| t.id == tab).map(|t| self.dialect(t.conn)).unwrap_or(Dialect::Generic);
                let Some(t) = self.tab_mut(tab) else { return };
                let Some(conn) = t.conn else { return };
                let TabKind::Table(tt) = &mut t.kind else { return };
                tt.applied_filter = tt.filter.trim().to_string();
                let mut q = table_query(d, tt);
                // 0 means all rows, without LIMIT
                if tt.page_size > 0 {
                    q.push_str(&format!(" LIMIT {} OFFSET {}", tt.page_size + 1, tt.page * tt.page_size));
                }
                let max_rows = if tt.page_size > 0 { tt.page_size + 1 } else { 0 };
                tt.data = Loadable::Loading;
                let req = self.send(conn, Pending::TableData(tab), |req| Request::Execute { req, statements: vec![q], max_rows, console: None });
                if let Some(TabKind::Table(tt)) = self.tab_mut(tab).map(|t| &mut t.kind) {
                    tt.running = req.map(|r| (r, Instant::now()));
                    if req.is_none() {
                        tt.data = Loadable::Failed(t!("no-connection"));
                    }
                }
            }
            Action::CountRows(tab) => {
                let d = self.tabs.iter().find(|t| t.id == tab).map(|t| self.dialect(t.conn)).unwrap_or(Dialect::Generic);
                let Some(t) = self.tab_mut(tab) else { return };
                let Some(conn) = t.conn else { return };
                let TabKind::Table(tt) = &mut t.kind else { return };
                let mut q = format!("SELECT COUNT(*) FROM {}", sql::qualified(d, &tt.schema, &tt.table));
                if !tt.applied_filter.is_empty() {
                    q.push_str(&format!(" WHERE {}", tt.applied_filter));
                }
                tt.count = Some(Ok("…".into()));
                self.send(conn, Pending::TableCount(tab), |req| Request::Execute { req, statements: vec![q], max_rows: 1, console: None });
            }
            Action::RunSql(tab, mut run) => {
                let Some(t) = self.tabs.iter().find(|t| t.id == tab) else { return };
                let TabKind::Sql(s) = &t.kind else { return };
                if s.running.is_some() {
                    return;
                }
                let Some(conn) = t.conn else {
                    self.notify(t!("console-need-connection"), true);
                    return;
                };
                if run.statements.is_empty() {
                    self.notify(t!("console-nothing-to-run"), true);
                    return;
                }
                let d = self.dialect(Some(conn));
                // parameters `:id`, `?`, `${name}`: ask for values first
                if !run.params_done {
                    let mut names: Vec<String> = Vec::new();
                    for q in &run.statements {
                        for prm in sql::params(q, d) {
                            if !names.contains(&prm.name) {
                                names.push(prm.name);
                            }
                        }
                    }
                    if !names.is_empty() {
                        let values = names.iter().map(|n| self.param_values.get(n).cloned().unwrap_or_default()).collect();
                        self.params_prompt = Some(ParamsPrompt { tab, run, names, values, focus: true });
                        return;
                    }
                    run.params_done = true;
                }
                // the plan is built without executing writes (ANALYZE in PostgreSQL rolls back changes)
                if let Some(analyze) = run.explain {
                    self.explain_run(tab, conn, run, analyze);
                    return;
                }
                // DELETE / UPDATE without WHERE changes the whole table, so ask again
                if !run.confirmed {
                    let writes: Vec<(String, String)> = run.statements.iter().filter_map(|q| sql::unguarded_write(q, d)).collect();
                    if !writes.is_empty() {
                        self.unsafe_confirm = Some(UnsafeConfirm { tab, run, writes });
                        return;
                    }
                }
                let RunRequest { statements, titles, start, offsets, originals, mut subs, .. } = run;
                let remembered = if originals.is_empty() { statements.clone() } else { originals };
                subs.resize(offsets.len(), Vec::new());
                let spans: Vec<(usize, sql::Subs)> = offsets.into_iter().zip(subs).collect();
                let Some(TabKind::Sql(s)) = self.tabs.iter().find(|t| t.id == tab).map(|t| &t.kind) else { return };
                let max_rows = s.max_rows;
                let mut run = self.console_run(conn, s.schema.clone());
                run.manual = self.tx_mode(conn, s.tx) == TxMode::Manual;
                let console = Some(run);
                let req = self.send_on(conn, Route::Console(tab), Pending::Sql(tab), |req| Request::Execute { req, statements, max_rows, console });
                let asking_password = self.password_prompt.is_some();
                if let Some(TabKind::Sql(s)) = self.tab_mut(tab).map(|t| &mut t.kind) {
                    // a new run brings back a hidden panel: it shows progress, result or error
                    s.results_hidden = false;
                    match req {
                        Some(r) => {
                            s.running = Some((r, Instant::now()));
                            s.run_start = start;
                            s.run_titles = titles;
                            s.run_spans = spans;
                            s.error = None;
                            s.error_mark = None;
                        }
                        None if !asking_password => s.error = Some(t!("no-connection")),
                        None => s.error = Some(t!("console-enter-password")),
                    }
                }
                if req.is_some() {
                    let name = self.conn_name(conn);
                    for q in &remembered {
                        self.history.add(conn, &name, q);
                    }
                }
            }
            Action::InsertSql(tab, text) => {
                let Some(i) = self.tabs.iter().position(|t| t.id == tab) else { return };
                let d = self.dialect(self.tabs[i].conn);
                self.active_tab = i;
                let ctx = self.ctx.clone();
                if let TabKind::Sql(s) = &mut self.tabs[i].kind {
                    crate::ui::editor::insert_statement(&ctx, crate::ui::tabs::editor_id(tab), &mut s.text, &text, d);
                    s.error_mark = None;
                    s.run_spans.clear();
                }
                self.scripts_dirty.get_or_insert_with(Instant::now);
            }
            Action::Cancel(tab) => {
                let canceller = self.tab_route(tab).and_then(|(conn, route)| {
                    let rt = self.rt.get(&conn)?;
                    match route {
                        Route::Main => rt.canceller.clone(),
                        r => rt.side.get(&r)?.canceller.clone(),
                    }
                });
                if let Some(c) = canceller {
                    c.cancel();
                    self.notify(t!("console-cancel-sent"), false);
                }
            }
            // never silently discard changes not written to the database: ask first
            Action::CloseTab(tab) => {
                if self.tab_has_unsaved_edits(tab) {
                    self.close_confirm = Some(CloseRequest::Tab(tab));
                } else {
                    self.close_tab(tab);
                }
            }
            Action::CloseOtherTabs(tab) => {
                if self.tabs.iter().any(|t| t.id != tab && !t.is_running() && self.tab_has_unsaved_edits(t.id)) {
                    self.close_confirm = Some(CloseRequest::OtherTabs(tab));
                } else {
                    self.close_other_tabs(tab);
                }
            }
            Action::MoveTab { tab, before } => self.move_tab(tab, before),
            Action::OpenSqliteFile(path) => {
                let id = self.open_sqlite(path);
                self.handle(Action::NewSqlTab(Some(id), String::new()));
            }
            Action::OpenValue(w) => self.value_viewer = Some(w),
            Action::SetCellValue(target, value) => self.set_cell_value(target, value),
            Action::CopyAs(tab, result, copy) => self.copy_as(tab, result, copy),
            Action::OpenExport { tab, result } => self.open_export(tab, result),
            Action::OpenImport { conn, schema, table } => self.open_import(conn, schema, table),
            Action::OpenImportTab(tab) => {
                let target = self.tabs.iter().find(|t| t.id == tab).and_then(|t| match &t.kind {
                    TabKind::Table(tt) => Some((t.conn?, tt.schema.clone(), tt.table.clone())),
                    TabKind::Sql(_) => None,
                });
                if let Some((conn, schema, table)) = target {
                    self.open_import(conn, schema, table);
                }
            }
            Action::Notify(msg, err) => self.notify(msg, err),
            Action::Toast(level, msg) => self.toast(level, msg),
            Action::ScriptsChanged => {
                self.scripts_dirty.get_or_insert_with(Instant::now);
            }
            // connection folders are expanded until collapsed
            Action::ToggleNode(key) if key.starts_with('f') => {
                if !self.tree_closed.remove(&key) {
                    self.tree_closed.insert(key);
                }
            }
            Action::ToggleNode(key) => {
                if !self.tree_open.remove(&key) {
                    // expanding a disconnected connection connects it
                    if let Some(id) = key.strip_prefix('c').and_then(|s| s.parse::<ConnId>().ok())
                        && !matches!(self.rt.get(&id).map(|r| &r.status), Some(ConnStatus::Connected | ConnStatus::Connecting))
                    {
                        self.connect(id);
                    }
                    self.tree_open.insert(key);
                }
            }
            Action::SelectNode(sel) => self.tree_sel = Some(sel),
            Action::CollapseAll => {
                self.tree_open.clear();
                self.tree_closed = self.store.connections.iter().filter(|c| !c.folder.is_empty()).map(|c| folder_key(&c.folder)).collect();
            }
            Action::RenameTab(tab) => {
                if let Some(TabKind::Sql(s)) = self.tabs.iter().find(|t| t.id == tab).map(|t| &t.kind) {
                    self.rename = Some((tab, s.title.clone()));
                }
            }
            Action::ApplyRename(tab, name) => {
                let name = name.trim().to_string();
                if !name.is_empty()
                    && let Err(e) = self.rename_script(tab, &name)
                {
                    self.notify(e, true);
                }
            }
            Action::OpenScriptFile(conn, path) => self.open_script_file(conn, path),
            Action::OpenScriptsDir => {
                if let Err(e) = Self::open_user_dir(self.scripts_dir.clone()) {
                    self.notify(t!("scripts-dir-open-failed", error = e), true);
                }
            }
            Action::PinResult(tab, id) => {
                if let Some(TabKind::Sql(s)) = self.tab_mut(tab).map(|t| &mut t.kind)
                    && let Some(r) = s.results.iter_mut().find(|r| r.id == id)
                {
                    r.pinned = !r.pinned;
                }
            }
            Action::CloseResult(tab, id) => {
                if self.has_unsaved(tab, Some(id)) {
                    self.close_confirm = Some(CloseRequest::Result(tab, id));
                } else {
                    self.close_result(tab, id);
                }
            }
            Action::ResultPage { tab, result, offset, page_size } => {
                if !self.fresh_data(tab, Some(result)) {
                    self.notify(t!("pager-session-changed"), true);
                    return;
                }
                if self.has_unsaved(tab, Some(result)) {
                    self.notify(t!("tabs-unsaved"), true);
                    return;
                }
                let Some(t) = self.tab_mut(tab) else { return };
                let TabKind::Sql(s) = &mut t.kind else { return };
                let Some(r) = s.results.iter_mut().find(|r| r.id == result) else { return };
                if !r.rs.replayable {
                    self.notify(t!("pager-not-replayable-page"), true);
                    return;
                }
                let (conn, session) = (r.conn, r.session);
                let sql = r.rs.sql.clone();
                let source_schema = r.rs.source_schema.clone();
                let schema = s.schema.clone();
                if r.page_size != page_size {
                    r.total = None;
                }
                r.offset = offset;
                r.page_size = page_size;
                r.loading = Some(Instant::now());
                // the chosen page size also applies to the console's next queries
                s.max_rows = page_size;
                let schema = self.console_run(conn, schema).schema;
                let req = self.send_to(conn, session, Pending::Page(tab, result), |req| Request::Page {
                    req,
                    sql,
                    skip: offset,
                    max_rows: page_size,
                    source_schema,
                    schema,
                });
                if req.is_none()
                    && let Some(TabKind::Sql(s)) = self.tab_mut(tab).map(|t| &mut t.kind)
                    && let Some(r) = s.results.iter_mut().find(|r| r.id == result)
                {
                    r.loading = None;
                    r.error = Some(t!("no-connection"));
                }
            }
            Action::ResultCount { tab, result, goto_last } => {
                if !self.fresh_data(tab, Some(result)) {
                    self.notify(t!("pager-session-changed"), true);
                    return;
                }
                let Some(t) = self.tab_mut(tab) else { return };
                let TabKind::Sql(s) = &mut t.kind else { return };
                let Some(r) = s.results.iter_mut().find(|r| r.id == result) else { return };
                if !r.rs.replayable {
                    self.notify(t!("pager-not-replayable-count"), true);
                    return;
                }
                let (conn, session) = (r.conn, r.session);
                let sql = r.rs.sql.clone();
                let source_schema = r.rs.source_schema.clone();
                r.loading = Some(Instant::now());
                let schema = s.schema.clone();
                let schema = self.console_run(conn, schema).schema;
                if self
                    .send_to(conn, session, Pending::Count(tab, result, goto_last), |req| Request::Count { req, sql, source_schema, schema })
                    .is_none()
                    && let Some(TabKind::Sql(s)) = self.tab_mut(tab).map(|t| &mut t.kind)
                    && let Some(r) = s.results.iter_mut().find(|r| r.id == result)
                {
                    r.loading = None;
                }
            }
            Action::SetConnColor(id, color) => {
                if let Some(c) = self.store.connections.iter_mut().find(|c| c.id == id) {
                    c.color = color;
                    self.save_store();
                }
            }
            Action::SetDarkTheme(dark) => {
                self.store.dark_theme = dark;
                self.apply_theme(&self.store.appearance);
                self.save_store();
            }
            Action::SetTheme(theme) => {
                self.store.theme = theme;
                self.apply_theme(&self.store.appearance);
                self.save_store();
            }
            Action::ReloadThemes => {
                self.themes = Themes::load();
                self.apply_theme(&self.store.appearance);
                match self.theme_problems_note() {
                    Some(msg) => self.toast(Level::Warning, msg),
                    None => self.notify(t!("theme-reloaded"), false),
                }
            }
            Action::OpenThemeDir => {
                if let Err(e) = Self::open_user_dir(theme_file::user_dir()) {
                    self.notify(t!("theme-dir-open-failed", error = e), true);
                }
            }
            Action::CopyTheme => {
                let current = self.themes.get(&self.store.theme);
                let copied = theme_file::user_dir().ok_or_else(|| t!("error-no-config-dir")).and_then(|dir| self.themes.write_copy(current, &dir));
                match copied {
                    Ok((name, path)) => {
                        self.themes = Themes::load();
                        self.store.theme = name.clone();
                        self.apply_theme(&self.store.appearance);
                        self.save_store();
                        // a long hint on what to do next and the file path as a notification with an "Open" button
                        self.toasts
                            .push(Level::Info, t!("theme-copied", name = name, path = path.display().to_string()), None)
                            .action(ToastAction::OpenFile(path.clone()))
                            .action(ToastAction::ShowInFolder(path));
                    }
                    Err(e) => self.notify(t!("theme-copy-failed", error = e), true),
                }
            }
            Action::SetLanguage(code) => {
                self.store.language = code;
                self.activate_language();
                self.save_store();
            }
            Action::ReloadLanguages => {
                self.languages = Languages::load();
                self.activate_language();
                match self.language_problems_note() {
                    Some(msg) => self.toast(Level::Warning, msg),
                    None => self.notify(t!("lang-reloaded"), false),
                }
            }
            Action::OpenLanguageDir => {
                if let Err(e) = Self::open_user_dir(crate::i18n::user_dir()) {
                    self.notify(t!("lang-dir-open-failed", error = e), true);
                }
            }
            Action::PreviewEdits { tab, result } => {
                if !self.fresh_data(tab, result) {
                    self.notify(t!("edits-session-changed"), true);
                    return;
                }
                let Some((conn, grid, rs, target)) = self.edit_parts(tab, result) else {
                    let why = self.edit_unavailable(tab, result);
                    self.notify(why, true);
                    return;
                };
                let flushed = grid.flush_editor(rs, target);
                let stmts = target.batch(rs, grid.edits(), grid.deleted(), &grid.added_rows());
                let (dialect, table, deletes) = (target.dialect, target.table_ref(), grid.delete_count());
                if let Err(e) = flushed {
                    self.notify(e, true);
                } else if stmts.is_empty() && grid.is_dirty() {
                    self.notify(t!("edits-no-originals"), true);
                } else if stmts.is_empty() {
                    self.notify(t!("edits-none"), false);
                } else {
                    let target = self.edit_destination(conn, &table);
                    let prod = self.is_prod(conn);
                    self.edit_preview = Some(EditPreview {
                        tab,
                        result,
                        dialect,
                        target,
                        prod,
                        sql: preview_sql(&stmts),
                        statements: stmts.len(),
                        deletes,
                        busy: false,
                        error: None,
                    });
                }
            }
            Action::EndTransaction { tab, panel, commit } => {
                if self.tabs.iter().any(|t| t.id == tab && t.is_running()) {
                    return;
                }
                let sql = if commit { "COMMIT" } else { "ROLLBACK" };
                let make = |req| Request::Execute { req, statements: vec![sql.into()], max_rows: 0, console: Some(ConsoleRun::default()) };
                let pending = Pending::TxEnd(tab, panel, commit);
                let req = match panel {
                    TxPanel::Console => {
                        let Some(conn) = self.tabs.iter().find(|t| t.id == tab).and_then(|t| t.conn) else { return };
                        self.send_on(conn, Route::Console(tab), pending, make)
                    }
                    // into the session that read the data and wrote the edits; the transaction is already gone there (the session closed,
                    // it was finished from the console), so there is nothing to finish, and a request into a new session would report false success
                    TxPanel::Data(result) => {
                        let Some((conn, session)) = self.data_source(tab, result) else { return };
                        if !self.session_in_tx(conn, session) {
                            self.notify(t!("console-tx-none"), true);
                            return;
                        }
                        self.send_to(conn, session, pending, make)
                    }
                };
                match self.tab_mut(tab).map(|t| &mut t.kind) {
                    Some(TabKind::Sql(s)) => s.running = req.map(|r| (r, Instant::now())),
                    Some(TabKind::Table(tt)) => tt.running = req.map(|r| (r, Instant::now())),
                    None => {}
                }
            }
            Action::SetTxMode { tab, panel, mode } => {
                let Some(t) = self.tab_mut(tab) else { return };
                match (&mut t.kind, panel) {
                    (TabKind::Sql(s), TxPanel::Console) => s.tx = Some(mode),
                    (TabKind::Sql(s), TxPanel::Data(_)) => s.result_tx = Some(mode),
                    (TabKind::Table(tt), TxPanel::Data(_)) => tt.tx = Some(mode),
                    (TabKind::Table(_), TxPanel::Console) => return,
                }
                // switching the mode does not finish an open transaction: silently committing or rolling back someone else's
                // changes is not allowed: the user decides with the nearby buttons
                let open = match panel {
                    TxPanel::Console => self.console_in_tx(tab),
                    TxPanel::Data(result) => self.data_tx(tab, result).is_some_and(|d| d.in_tx),
                };
                if mode == TxMode::Auto && open {
                    self.notify(t!("tx-still-open"), false);
                }
            }
            Action::SetConsoleSchema(tab, schema) => {
                let Some(t) = self.tab_mut(tab) else { return };
                let conn = t.conn;
                let TabKind::Sql(s) = &mut t.kind else { return };
                s.schema = Some(schema.clone());
                self.scripts_dirty.get_or_insert_with(Instant::now);
                // a manual switch applies to the session at once; an automatic one before each run
                if let Some(conn) = conn
                    && self.store.conn(conn).is_some_and(|c| c.schema_switch() == SchemaSwitch::Manual)
                {
                    self.send_on(conn, Route::Console(tab), Pending::Schema(tab), |req| Request::SetSchema { req, schema });
                }
            }
            Action::ConsoleConnChanged(tab, before) => {
                if let Some(old) = before {
                    self.close_side(old, Route::Console(tab));
                }
                if let Some(TabKind::Sql(s)) = self.tab_mut(tab).map(|t| &mut t.kind) {
                    s.schema = None;
                    // transaction modes come from the new connection's settings again
                    s.tx = None;
                    s.result_tx = None;
                }
                self.scripts_dirty.get_or_insert_with(Instant::now);
            }
            Action::CommitEdits { tab, result } => {
                if !self.fresh_data(tab, result) {
                    self.notify(t!("edits-session-changed"), true);
                    return;
                }
                // production database (red marker) and any row deletion: the button and Ctrl+Enter only open
                // the preview, and "Apply" in it writes, that is, only after the queries are shown
                let Some((conn, deletes)) = self.edit_parts(tab, result).map(|(conn, grid, ..)| (conn, grid.delete_count())) else {
                    let why = self.edit_unavailable(tab, result);
                    self.notify(why, true);
                    return;
                };
                let preview = self.edit_preview.as_ref().filter(|p| p.tab == tab && p.result == result).map(|p| p.sql.clone());
                if (self.is_prod(conn) || deletes > 0) && preview.is_none() {
                    self.handle(Action::PreviewEdits { tab, result });
                    return;
                }
                let Some((conn, grid, rs, target)) = self.edit_parts(tab, result) else {
                    let why = self.edit_unavailable(tab, result);
                    self.notify(why, true);
                    return;
                };
                if grid.is_committing() {
                    return;
                }
                if let Err(e) = grid.flush_editor(rs, target) {
                    self.notify(e, true);
                    return;
                }
                let added = grid.added_rows();
                let stmts = target.batch(rs, grid.edits(), grid.deleted(), &added);
                // deleted rows are not re-read: they are gone
                let rows = grid.rows_to_reread();
                let reread: Vec<String> = rows.iter().map(|&r| target.reread(rs, grid.edits(), r).unwrap_or_default()).collect();
                // new rows are the batch's last statements; MySQL reads each right after its INSERT
                let mut fetch = vec![String::new(); stmts.len().saturating_sub(added.len())];
                fetch.extend(added.iter().map(|&r| target.inserted_fetch(&edit::new_row_values(grid.edits(), r)).unwrap_or_default()));
                let target = (target.schema.clone(), target.table.clone());
                if stmts.is_empty() && grid.is_dirty() {
                    self.notify(t!("edits-no-originals"), true);
                    return;
                }
                if stmts.is_empty() {
                    self.notify(t!("edits-none"), false);
                    return;
                }
                if preview.is_some_and(|shown| shown != preview_sql(&stmts)) {
                    self.handle(Action::PreviewEdits { tab, result });
                    return;
                }
                grid.set_committing(true);
                if let Some(pv) = self.edit_preview.as_mut().filter(|p| p.tab == tab && p.result == result) {
                    pv.busy = true;
                    pv.error = None;
                }
                let session = self.data_session(tab, result);
                // manual commit: changes stay in the open transaction until "Commit"
                let manual = self.data_tx(tab, result).is_some_and(|d| d.mode == TxMode::Manual);
                if self
                    .send_to(conn, session, Pending::Commit(tab, result, rows), |req| Request::Apply {
                        req,
                        statements: stmts,
                        target,
                        reread,
                        fetch,
                        manual,
                    })
                    .is_none()
                {
                    if let Some((_, grid, ..)) = self.edit_parts(tab, result) {
                        grid.set_committing(false);
                    }
                    if let Some(pv) = self.edit_preview.as_mut() {
                        pv.busy = false;
                    }
                    self.notify(t!("edits-no-connection"), true);
                }
            }
        }
    }

    /// Saving open scripts at most once every 2 seconds.
    pub fn autosave(&mut self, ctx: &egui::Context) {
        self.track_active_script();
        let Some(since) = self.scripts_dirty else { return };
        let wait = Duration::from_secs(2);
        if since.elapsed() < wait {
            ctx.request_repaint_after(wait - since.elapsed());
            return;
        }
        self.scripts_dirty = None;
        self.save_store();
    }

    /// The window is closing: write unsaved script edits immediately instead of waiting for the autosave delay.
    pub fn save_on_exit(&mut self) {
        // switched to another script right before closing: autosave may not have noticed yet
        self.track_active_script();
        if self.scripts_dirty.take().is_some() {
            self.save_store();
        } else {
            self.flush_scripts();
        }
    }

    /// Connection settings for the dialog. The password is masked in the dialog: it can be changed
    /// and checked with the "Test" button, so we fill in this run's password or the keychain one.
    fn config_for_dialog(&mut self, id: ConnId) -> Option<ConnectionConfig> {
        let mut c = self.store.conn(id).cloned()?;
        if let Some(p) = self.rt.get(&id).and_then(|r| r.session_password.clone()) {
            c.password = p;
        } else if c.password.is_empty() && c.save_password && !c.secret_id.is_empty() {
            match secrets::get(&c.secret_id) {
                Ok(p) => c.password = p.unwrap_or_default(),
                Err(e) => self.toast(Level::Error, t!("secrets-read-failed", error = e)),
            }
        }
        if c.tls.needs_key_password() {
            c.tls.key_password = self.key_password(&c.clone()).unwrap_or_default();
        }
        Some(c)
    }

    /// SSH configurations for the dialog, with this run's or keychain passwords (masked).
    fn ssh_for_dialog(&mut self) -> Vec<SshConfig> {
        let mut list = self.store.ssh.clone();
        for s in &mut list {
            if s.auth != config::SshAuth::Agent {
                s.secret = self.ssh_secret(&s.clone()).unwrap_or_default();
            }
        }
        list
    }

    /// SSH configurations used by other connections: they cannot be deleted.
    fn ssh_in_use(&self, except: ConnId) -> HashSet<u64> {
        self.store.connections.iter().filter(|c| c.id != except && c.ssh.enabled).filter_map(|c| c.ssh.config).collect()
    }

    /// SSL key password into the system keychain (creating an entry if there was none).
    fn store_key_secret(&mut self, id: ConnId, password: &str) -> Result<(), String> {
        let Some(c) = self.store.connections.iter_mut().find(|c| c.id == id) else { return Ok(()) };
        let created = c.tls.key_secret_id.is_empty();
        if created {
            c.tls.key_secret_id = format!("sslkey-{}", secrets::new_id());
        }
        let sid = c.tls.key_secret_id.clone();
        secrets::set(&sid, password).inspect_err(|_| {
            if created {
                c.tls.key_secret_id.clear();
            }
        })
    }

    fn forget_key_secret(&mut self, id: ConnId) {
        let Some(c) = self.store.connections.iter_mut().find(|c| c.id == id) else { return };
        if c.tls.key_secret_id.is_empty() {
            return;
        }
        let sid = std::mem::take(&mut c.tls.key_secret_id);
        if let Err(e) = secrets::delete(&sid) {
            self.toast(Level::Error, t!("secrets-delete-failed", error = e));
        }
    }

    /// SSH password into the system keychain.
    fn store_ssh_secret(&mut self, ssh_id: u64, secret: &str) -> Result<(), String> {
        let Some(s) = self.store.ssh.iter_mut().find(|s| s.id == ssh_id) else { return Ok(()) };
        let created = s.secret_id.is_empty();
        if created {
            s.secret_id = format!("ssh-{}", secrets::new_id());
        }
        let sid = s.secret_id.clone();
        secrets::set(&sid, secret).inspect_err(|_| {
            if created {
                s.secret_id.clear();
            }
        })
    }

    /// New SSH configuration list from the dialog: passwords go to the keychain and to this run's passwords,
    /// and entries of removed configurations are deleted from the keychain. Returns the numbers of changed configurations.
    fn save_ssh_list(&mut self, list: Vec<SshConfig>) -> HashSet<u64> {
        let mut changed = HashSet::new();
        let old = std::mem::take(&mut self.store.ssh);
        for o in &old {
            if !list.iter().any(|n| n.id == o.id) {
                changed.insert(o.id);
                self.ssh_secrets.remove(&o.id);
                if !o.secret_id.is_empty()
                    && let Err(e) = secrets::delete(&o.secret_id)
                {
                    self.toast(Level::Error, t!("secrets-delete-failed", error = e));
                }
            }
        }
        let mut errors = Vec::new();
        for mut n in list {
            let secret = std::mem::take(&mut n.secret);
            let before = old.iter().find(|o| o.id == n.id);
            let same =
                before.is_some_and(|o| o.host == n.host && o.port == n.port && o.user == n.user && o.auth == n.auth && o.key_file == n.key_file);
            if !same || self.ssh_secrets.get(&n.id).map(String::as_str).unwrap_or("") != secret {
                changed.insert(n.id);
            }
            let id = n.id;
            let keep = n.save_secret && n.auth != config::SshAuth::Agent && !secret.is_empty();
            let drop_saved = !keep && !n.secret_id.is_empty();
            let old_sid = if drop_saved { std::mem::take(&mut n.secret_id) } else { String::new() };
            self.store.ssh.push(n);
            if keep {
                if let Err(e) = self.store_ssh_secret(id, &secret) {
                    errors.push(e);
                }
            } else if drop_saved && let Err(e) = secrets::delete(&old_sid) {
                errors.push(e);
            }
            if secret.is_empty() {
                self.ssh_secrets.remove(&id);
            } else {
                self.ssh_secrets.insert(id, secret);
            }
        }
        if let Some(e) = errors.into_iter().next() {
            self.toast(Level::Error, t!("secrets-save-failed", error = e));
        }
        changed
    }

    /// Copy name: "Name (copy)", and if that exists, "Name (copy 2)", "Name (copy 3)"…
    fn copy_name(&self, name: &str) -> String {
        let taken = |n: &str| self.store.connections.iter().any(|c| c.name == n);
        let first = t!("conn-copy-name", name = name);
        if !taken(&first) {
            return first;
        }
        (2_u32..).map(|n| t!("conn-copy-name-n", name = name, n = n)).find(|s| !taken(s)).unwrap_or(first)
    }

    pub fn on_dialog_result(&mut self, r: DialogResult) {
        match r {
            DialogResult::Open => {}
            DialogResult::Cancel => self.conn_dialog = None,
            DialogResult::Save(mut cfg, ssh) => {
                self.remember_folder(&cfg.folder);
                let id = cfg.id;
                let copy_of = self.conn_dialog.as_ref().and_then(|d| d.copy_of);
                let old_password = self.rt.get(&id).and_then(|r| r.session_password.clone());
                let old_key = self.rt.get(&id).and_then(|r| r.key_password.clone()).unwrap_or_default();
                let ssh_changed = ssh.map(|list| self.save_ssh_list(list)).unwrap_or_default();
                let changed = self.store.conn(id).is_some_and(|old| {
                    !old.same_endpoint(&cfg)
                        || old_password.as_deref() != Some(cfg.password.as_str())
                        || (cfg.tls.needs_key_password() && old_key != cfg.tls.key_password)
                        || (cfg.uses_ssh() && cfg.ssh.config.is_some_and(|s| ssh_changed.contains(&s)))
                });
                // the password is not stored in settings: it goes to the system keychain (if it is saved)
                // and to this run's password
                let password = std::mem::take(&mut cfg.password);
                let key_password = std::mem::take(&mut cfg.tls.key_password);
                let save_key = cfg.tls.save_key_password && cfg.tls.needs_key_password() && !key_password.is_empty();
                let save = cfg.save_password && cfg.driver != DriverKind::Sqlite;
                match self.store.connections.iter_mut().find(|c| c.id == id) {
                    Some(c) => {
                        // the MariaDB flag is learned on connect, and the dialog copy may be stale;
                        // if the server changed, the next connection corrects the flag
                        cfg.mariadb = c.mariadb && cfg.driver == DriverKind::MySql;
                        *c = cfg;
                    }
                    None => {
                        // the copy goes right after the source connection, a new one to the end of the list
                        let conns = &mut self.store.connections;
                        let at = copy_of.and_then(|src| conns.iter().position(|c| c.id == src)).map_or(conns.len(), |i| i + 1);
                        conns.insert(at, cfg);
                    }
                }
                if save {
                    if let Err(e) = self.store_secret(id, &password) {
                        self.toast(Level::Error, t!("secrets-save-failed", error = e));
                    }
                } else {
                    self.forget_secret(id);
                }
                if save_key {
                    if let Err(e) = self.store_key_secret(id, &key_password) {
                        self.toast(Level::Error, t!("secrets-save-failed", error = e));
                    }
                } else {
                    self.forget_key_secret(id);
                }
                let session = (save || !password.is_empty()).then_some(password);
                let rt = self.rt.entry(id).or_default();
                rt.session_password = session;
                rt.key_password = (!key_password.is_empty()).then_some(key_password);
                self.save_store();
                self.conn_dialog = None;
                if changed && self.rt.get(&id).is_some_and(|r| r.tx.is_some()) {
                    self.disconnect(id);
                    self.connect(id);
                }
            }
        }
    }

    pub fn confirm_delete(&mut self, id: ConnId) {
        self.disconnect(id);
        self.forget_secret(id);
        self.forget_key_secret(id);
        self.rt.remove(&id);
        self.store.connections.retain(|c| c.id != id);
        // close table tabs of the removed connection and leave scripts without a connection
        self.tabs.retain(|t| t.conn != Some(id) || matches!(t.kind, TabKind::Sql(_)));
        for t in &mut self.tabs {
            if t.conn == Some(id) {
                t.conn = None;
            }
        }
        self.active_tab = self.active_tab.min(self.tabs.len().saturating_sub(1));
        self.save_store();
        self.scripts_dirty.get_or_insert_with(Instant::now);
    }

    /// Apply new font and scale settings (immediately, without a restart).
    pub fn set_appearance(&mut self, mut a: Appearance) {
        a.clamp();
        let old = self.store.appearance.clone();
        if a == old {
            return;
        }
        if a.ui_font != old.ui_font || a.code_font != old.code_font || a.crisp_text != old.crisp_text {
            self.font_names = crate::ui::theme::install_fonts(&self.ctx, &a);
        }
        if a.zoom != old.zoom {
            self.ctx.set_zoom_factor(a.zoom);
        }
        self.apply_theme(&a);
        self.store.appearance = a;
        self.scripts_dirty.get_or_insert_with(Instant::now);
    }

    /// The scale may have changed via egui's built-in keys (Ctrl +/−/0): remember it.
    pub fn sync_zoom(&mut self) {
        let z = self.ctx.zoom_factor();
        if (z - self.store.appearance.zoom).abs() > 0.001 {
            self.store.appearance.zoom = z;
            self.scripts_dirty.get_or_insert_with(Instant::now);
        }
    }

    /// Password from the prompt: for this run, and if it is saved, in the keychain after a successful login.
    pub fn submit_secret(&mut self, conn: ConnId, kind: SecretKind, secret: String) {
        let can_save = secrets::available();
        match kind {
            SecretKind::Db => {
                let remember = self.store.conn(conn).is_some_and(|c| c.save_password && c.driver != DriverKind::Sqlite) && can_save;
                let rt = self.rt.entry(conn).or_default();
                rt.session_password = Some(secret);
                rt.remember_password = remember;
            }
            SecretKind::SslKey => {
                let remember = self.store.conn(conn).is_some_and(|c| c.tls.save_key_password) && can_save;
                let rt = self.rt.entry(conn).or_default();
                rt.key_password = Some(secret);
                rt.remember_key = remember;
            }
            SecretKind::Ssh(sid) => {
                let remember = self.store.ssh_config(sid).is_some_and(|s| s.save_secret) && can_save;
                self.ssh_secrets.insert(sid, secret);
                self.rt.entry(conn).or_default().remember_ssh = remember;
            }
        }
        self.connect(conn);
    }

    /// Title and explanation of the password prompt.
    pub fn prompt_text(&self, pp: &PasswordPrompt) -> (String, String) {
        let name = self.store.conn(pp.conn).map(|c| c.name.clone()).unwrap_or_default();
        match pp.kind {
            SecretKind::Db => (t!("password-title"), t!("password-connection", name = name)),
            SecretKind::SslKey => (t!("password-ssl-key-title"), t!("password-ssl-key", name = name)),
            SecretKind::Ssh(sid) => {
                let ssh = self.store.ssh_config(sid);
                let target = ssh.map(SshConfig::label).unwrap_or_default();
                if ssh.is_some_and(|s| s.auth == config::SshAuth::KeyPair) {
                    (t!("password-ssh-key-title"), t!("password-ssh-key", target = target))
                } else {
                    (t!("password-ssh-title"), t!("password-ssh", target = target))
                }
            }
        }
    }
}

/// Table tab data without LIMIT: the applied WHERE filter and server-side sorting.
fn table_query(d: Dialect, tt: &TableTab) -> String {
    let mut q = format!("SELECT * FROM {}", sql::qualified(d, &tt.schema, &tt.table));
    if !tt.applied_filter.is_empty() {
        q.push_str(&format!(" WHERE {}", tt.applied_filter));
    }
    if !tt.order.is_empty() {
        let keys: Vec<String> =
            tt.order.iter().map(|(col, asc)| format!("{} {}", sql::quote_ident(d, col), if *asc { "ASC" } else { "DESC" })).collect();
        q.push_str(&format!(" ORDER BY {}", keys.join(", ")));
    }
    q
}

// ---------- export ----------

impl App {
    /// The result and its table on screen (row order, filters, edits).
    fn export_view(&self, tab: TabId, result: Option<u64>) -> Option<(&ResultSet, &GridState)> {
        match (&self.tabs.iter().find(|t| t.id == tab)?.kind, result) {
            (TabKind::Sql(s), Some(id)) => s.results.iter().find(|r| r.id == id && r.error.is_none()).map(|r| (&r.rs, &r.grid)),
            (TabKind::Table(tt), None) => match &tt.data {
                Loadable::Loaded(rs) => Some((rs, &tt.grid)),
                _ => None,
            },
            _ => None,
        }
    }

    fn open_export(&mut self, tab: TabId, result: Option<u64>) {
        match self.export_source(tab, result) {
            Some(src) => self.export_dialog = Some(ExportDialog::new(src, self.store.export.clone())),
            None => self.notify(t!("export-nothing"), true),
        }
    }

    /// Everything the export dialog needs to know about a result.
    fn export_source(&self, tab: TabId, result: Option<u64>) -> Option<Source> {
        let t = self.tabs.iter().find(|t| t.id == tab)?;
        let (rs, grid) = self.export_view(tab, result)?;
        if !rs.is_query() {
            return None;
        }
        let id_key = || rs.columns.iter().position(|c| c.eq_ignore_ascii_case("id")).into_iter().collect::<Vec<_>>();
        let from_target = |d: Dialect, t: &EditTarget| {
            let known = t.cols.iter().map(|c| c.as_ref().map(|c| c.kind.clone())).collect::<Vec<_>>();
            (known, export::table_ref(d, &t.schema, &t.table), t.key.clone())
        };
        let (title, dialect, known, table, key, all) = match &t.kind {
            TabKind::Sql(s) => {
                let r = s.results.iter().find(|r| Some(r.id) == result)?;
                let d = self.dialect(Some(r.conn));
                let (known, table, key) = match &r.edit {
                    Loadable::Loaded(target) => from_target(d, target),
                    _ => {
                        let table = edit::source_table(&rs.sql, d)
                            .map(|(schema, table)| export::table_ref(d, schema.as_deref().unwrap_or(""), &table))
                            .or_else(|| sql::guess_table(&rs.sql))
                            .unwrap_or_default();
                        (Vec::new(), table, id_key())
                    }
                };
                let all = (rs.truncated || r.offset > 0).then(|| {
                    if rs.replayable {
                        Ok(match r.total {
                            Some(n) => t!("export-all-query-rows-n", n = n),
                            None => t!("export-all-query-rows"),
                        })
                    } else {
                        Err(t!("export-not-replayable"))
                    }
                });
                (r.title.clone(), d, known, table, key, all)
            }
            TabKind::Table(tt) => {
                let d = self.dialect(t.conn);
                let table = export::table_ref(d, &tt.schema, &tt.table);
                let (known, table, key) = match (&tt.edit, &tt.columns) {
                    (Some(Ok(target)), _) => from_target(d, target),
                    (_, Loadable::Loaded(cols)) => {
                        let info = |name: &str| cols.iter().find(|c| c.name == name);
                        let known = rs.columns.iter().map(|n| info(n).map(|c| ValueKind::classify(d, &c.data_type, &c.enum_values))).collect();
                        let key: Vec<usize> =
                            rs.columns.iter().enumerate().filter(|(_, n)| info(n).is_some_and(|c| c.primary_key)).map(|(i, _)| i).collect();
                        (known, table, if key.is_empty() { id_key() } else { key })
                    }
                    _ => (Vec::new(), table, id_key()),
                };
                let all = (tt.has_next || tt.page > 0).then(|| {
                    let mut label = match tt.count.as_ref().and_then(|c| c.as_ref().ok()) {
                        Some(n) => t!("export-all-table-rows-n", n = n.as_str()),
                        None => t!("export-all-table-rows"),
                    };
                    if !tt.applied_filter.is_empty() {
                        label.push_str(&format!(" {}", t!("export-with-where")));
                    }
                    Ok(label)
                });
                (tt.table.clone(), d, known, table, key, all)
            }
        };
        let visible: Vec<usize> = (0..grid.visible_rows()).map(|i| grid.data_row(i)).collect();
        Some(Source {
            tab,
            result,
            title,
            dialect,
            columns: rs.columns.clone(),
            kinds: export::column_kinds(&known, rs.columns.len(), &rs.rows),
            known,
            table,
            key,
            sql: rs.sql.clone(),
            sample: visible.iter().take(PREVIEW_ROWS).map(|&i| rs.rows[i].clone()).collect(),
            loaded: visible.len(),
            all,
            filtered: grid.is_filtered() || !grid.sort.is_empty(),
            dirty: grid.is_dirty(),
        })
    }

    /// "Copy as": table selection to CSV, TSV, JSON, Markdown or SQL, as in export
    /// (the same dialect, table, types and key the export dialog would use).
    fn copy_as(&mut self, tab: TabId, result: Option<u64>, copy: grid::CopyAs) {
        let Some(src) = self.export_source(tab, result) else { return };
        let (format, delimiter) = match copy.format {
            grid::CopyFormat::Csv => (export::Format::Csv, export::Delimiter::Comma),
            grid::CopyFormat::Tsv => (export::Format::Csv, export::Delimiter::Tab),
            grid::CopyFormat::Json => (export::Format::Json, export::Delimiter::Comma),
            grid::CopyFormat::Markdown => (export::Format::Markdown, export::Delimiter::Comma),
            grid::CopyFormat::Insert => (export::Format::Insert, export::Delimiter::Comma),
            grid::CopyFormat::Update => (export::Format::Update, export::Delimiter::Comma),
        };
        let prefs =
            export::Prefs { format, delimiter, header: true, null_text: String::new(), transpose: false, multirow: false, ..Default::default() };
        let columns: Vec<String> = copy.columns.iter().filter_map(|&c| src.columns.get(c).cloned()).collect();
        let known = copy.columns.iter().map(|&c| src.known.get(c).cloned().flatten()).collect();
        let key = copy.columns.iter().enumerate().filter(|(_, c)| src.key.contains(c)).map(|(i, _)| i).collect();
        let spec = export::Spec { prefs, dialect: src.dialect, table: src.table.clone(), known, key, sql: src.sql.clone(), title: src.title.clone() };
        match export::render_text(&spec, &columns, &copy.rows) {
            Ok(text) => {
                // CSV writes Windows line endings, which are not wanted on the clipboard
                self.ctx.copy_text(text.replace("\r\n", "\n"));
                self.notify(t!("grid-copied-as", format = copy.format.label(), rows = rows_count(copy.rows.len())), false);
            }
            Err(e) => self.notify(e, true),
        }
    }

    /// Value from the value window into the cell (as an edit: written to the database with the other changes).
    fn set_cell_value(&mut self, at: ValueTarget, value: Option<String>) {
        let Some(t) = self.tabs.iter_mut().find(|t| t.id == at.tab) else { return };
        let res = match (&mut t.kind, at.result) {
            (TabKind::Table(tt), None) => match (&tt.data, &tt.edit) {
                (Loadable::Loaded(rs), Some(Ok(target))) => tt.grid.set_cell(rs, target, at.generation, at.row, at.col, value.as_deref()),
                _ => Err(t!("grid-value-stale")),
            },
            (TabKind::Sql(s), Some(id)) => match s.results.iter_mut().find(|r| r.id == id) {
                Some(r) => match &r.edit {
                    Loadable::Loaded(target) => r.grid.set_cell(&r.rs, target, at.generation, at.row, at.col, value.as_deref()),
                    _ => Err(t!("grid-value-stale")),
                },
                None => Err(t!("grid-value-stale")),
            },
            _ => Err(t!("grid-value-stale")),
        };
        match res {
            Ok(()) => {
                self.value_viewer = None;
                self.notify(t!("grid-value-set"), false);
            }
            Err(e) => {
                if let Some(w) = self.value_viewer.as_mut() {
                    w.error = Some(e);
                }
            }
        }
    }

    /// Debug: ROWJOIN_OPEN_FIND=query opens find in the script and in the first result once it arrives;
    /// ROWJOIN_FIND_FLAGS=case,word,regex,replace,rows are the toggles, the replacement string, "only rows with matches".
    #[cfg(debug_assertions)]
    pub fn debug_open_find(&mut self, ctx: &egui::Context) {
        static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if DONE.load(AtomicOrdering::Relaxed) {
            return;
        }
        let Ok(query) = std::env::var("ROWJOIN_OPEN_FIND") else {
            DONE.store(true, AtomicOrdering::Relaxed);
            return;
        };
        let flags = std::env::var("ROWJOIN_FIND_FLAGS").unwrap_or_default();
        let has = |f: &str| flags.split(',').any(|x| x.trim() == f);
        let opts = crate::search::FindOpts { case: has("case"), word: has("word"), regex: has("regex") };
        for t in &mut self.tabs {
            if let TabKind::Sql(s) = &mut t.kind
                && let Some(r) = s.results.first_mut().filter(|r| r.rs.is_query())
            {
                DONE.store(true, AtomicOrdering::Relaxed);
                crate::ui::editor::debug_open_find(ctx, egui::Id::unique(("sql-editor", t.id)), &query, opts, has("replace"));
                r.grid.debug_open_find(&r.rs, &query, opts, has("rows"));
                return;
            }
        }
    }

    /// Debug: ROWJOIN_OPEN_PLAN=comma-separated options sets the "Plan" tab view once the plan is ready:
    /// `select=N` selects a node, `compare` the comparison, `raw` the raw server response, `analyze` the "with execution" mode;
    /// `file=path` uses a PostgreSQL plan (EXPLAIN FORMAT JSON) from a file instead of building it, `prev=path` the previous one.
    #[cfg(debug_assertions)]
    pub fn debug_open_plan(&mut self) {
        static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if DONE.load(AtomicOrdering::Relaxed) {
            return;
        }
        let Ok(spec) = std::env::var("ROWJOIN_OPEN_PLAN") else {
            DONE.store(true, AtomicOrdering::Relaxed);
            return;
        };
        let opt = |k: &str| spec.split(',').find_map(|x| x.trim().strip_prefix(k).and_then(|v| v.strip_prefix('=')).map(str::to_string));
        let has = |k: &str| spec.split(',').any(|x| x.trim() == k);
        let load = |path: &str, sql: &str| -> Option<Box<crate::explain::Plan>> {
            let raw = std::fs::read_to_string(path).map_err(|e| eprintln!("ROWJOIN_OPEN_PLAN: {path}: {e}")).ok()?;
            let mut plan = crate::explain::parse_pg(&raw, raw.contains("Actual Total Time")).map_err(|e| eprintln!("ROWJOIN_OPEN_PLAN: {e}")).ok()?;
            plan.sql = sql.to_string();
            crate::explain::resolve_rels(&mut plan, sql);
            plan.tips = crate::explain::tips(&plan);
            Some(Box::new(plan))
        };
        // the last console is the one opened by the --sql run (earlier ones may have been restored from the config)
        for t in self.tabs.iter_mut().rev() {
            let TabKind::Sql(s) = &mut t.kind else { continue };
            if let Some(path) = opt("file") {
                let sql = sql::split(&s.text, Dialect::Postgres).first().map(|st| st.text(&s.text).to_string()).unwrap_or_default();
                s.plan.current = load(&path, &sql);
                s.plan.previous = opt("prev").and_then(|p| load(&p, &sql));
                s.plan.offset = Some(0);
                s.plan.error = None;
                s.show_plan = true;
            }
            if s.plan.current.is_none() || s.running.is_some() {
                continue;
            }
            DONE.store(true, AtomicOrdering::Relaxed);
            s.plan.selected = opt("select").and_then(|n| n.parse().ok());
            s.plan.compare = has("compare");
            s.plan.raw = has("raw");
            s.plan.analyze |= has("analyze");
            return;
        }
    }

    /// Debug: ROWJOIN_OPEN_GOTO_COLUMN=query opens the jump-to-column window in the first result once it arrives;
    /// `>query` jumps straight to the first matching column.
    #[cfg(debug_assertions)]
    pub fn debug_open_col_jump(&mut self) {
        static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if DONE.load(AtomicOrdering::Relaxed) {
            return;
        }
        let Ok(query) = std::env::var("ROWJOIN_OPEN_GOTO_COLUMN") else {
            DONE.store(true, AtomicOrdering::Relaxed);
            return;
        };
        for t in &mut self.tabs {
            if let TabKind::Sql(s) = &mut t.kind
                && let Some(r) = s.results.first_mut().filter(|r| r.rs.is_query())
            {
                DONE.store(true, AtomicOrdering::Relaxed);
                r.grid.debug_open_col_jump(&r.rs, &query);
                return;
            }
        }
    }

    /// Debug: ROWJOIN_OPEN_EDIT=column[:row] opens the cell editor in the first result
    /// as soon as it is clear the table is editable (for a date, together with the date picker).
    #[cfg(debug_assertions)]
    pub fn debug_open_edit(&mut self) {
        static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if DONE.load(AtomicOrdering::Relaxed) {
            return;
        }
        let Ok(spec) = std::env::var("ROWJOIN_OPEN_EDIT") else {
            DONE.store(true, AtomicOrdering::Relaxed);
            return;
        };
        let (col, row) = spec.split_once(':').map_or((spec.as_str(), 0), |(c, r)| (c, r.parse().unwrap_or(0)));
        for t in &mut self.tabs {
            if let TabKind::Sql(s) = &mut t.kind
                && let Some(r) = s.results.first_mut().filter(|r| r.rs.is_query())
            {
                match &r.edit {
                    Loadable::Loaded(target) => {
                        DONE.store(true, AtomicOrdering::Relaxed);
                        r.grid.debug_open_editor(&r.rs, target, row, col);
                    }
                    Loadable::Failed(e) => {
                        DONE.store(true, AtomicOrdering::Relaxed);
                        eprintln!("ROWJOIN_OPEN_EDIT: {e}");
                    }
                    _ => {}
                }
                return;
            }
        }
    }

    /// Debug: the ROWJOIN_OPEN_VSEARCH search starts once, as soon as the connection schemas are known.
    #[cfg(debug_assertions)]
    pub fn debug_start_vsearch(&mut self) {
        static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if DONE.load(AtomicOrdering::Relaxed) || std::env::var("ROWJOIN_OPEN_VSEARCH").is_err() {
            return;
        }
        let Some(conn) = self.value_search.as_ref().filter(|v| v.job.is_none()).map(|v| v.conn) else { return };
        if !self.search_schemas(conn).is_empty() {
            DONE.store(true, AtomicOrdering::Relaxed);
            self.handle(Action::StartValueSearch);
        }
    }

    /// Debug: ROWJOIN_OPEN_GRID=commands (see `GridState::debug_commands`) in the first result once it becomes
    /// clear whether it is editable: sorting, columns, summary, insert, edit view and the value window on a snapshot.
    #[cfg(debug_assertions)]
    pub fn debug_open_grid(&mut self) {
        static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if DONE.load(AtomicOrdering::Relaxed) {
            return;
        }
        let Ok(spec) = std::env::var("ROWJOIN_OPEN_GRID") else {
            DONE.store(true, AtomicOrdering::Relaxed);
            return;
        };
        for t in &mut self.tabs {
            let tab = t.id;
            if let TabKind::Sql(s) = &mut t.kind
                && let Some(r) = s.results.first_mut().filter(|r| r.rs.is_query())
            {
                let target = match &r.edit {
                    Loadable::Loaded(target) => Some(target),
                    Loadable::Failed(_) => None,
                    _ => return,
                };
                DONE.store(true, AtomicOrdering::Relaxed);
                if let Some(v) = r.grid.debug_commands(&r.rs, target, &spec) {
                    let at = v.cell.map(|(row, col)| ValueTarget { tab, result: Some(r.id), row, col, generation: v.generation });
                    self.value_viewer = Some(ValueWindow::new(v.column, v.value, at, v.nullable, v.json));
                }
                return;
            }
        }
    }

    /// Debug: ROWJOIN_OPEN_NEW_ROWS=rows (screen numbers, comma-separated, may be empty) clones them
    /// in the first result and adds an empty row as soon as it is clear the table is editable.
    #[cfg(debug_assertions)]
    pub fn debug_open_new_rows(&mut self) {
        static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if DONE.load(AtomicOrdering::Relaxed) {
            return;
        }
        let Ok(spec) = std::env::var("ROWJOIN_OPEN_NEW_ROWS") else {
            DONE.store(true, AtomicOrdering::Relaxed);
            return;
        };
        let rows: Vec<usize> = spec.split(',').filter_map(|r| r.trim().parse().ok()).collect();
        for t in &mut self.tabs {
            if let TabKind::Sql(s) = &mut t.kind
                && let Some(r) = s.results.first_mut().filter(|r| r.rs.is_query())
            {
                match &r.edit {
                    Loadable::Loaded(target) => {
                        DONE.store(true, AtomicOrdering::Relaxed);
                        r.grid.debug_new_rows(&r.rs, target, &rows);
                    }
                    Loadable::Failed(e) => {
                        DONE.store(true, AtomicOrdering::Relaxed);
                        eprintln!("ROWJOIN_OPEN_NEW_ROWS: {e}");
                    }
                    _ => {}
                }
                return;
            }
        }
    }

    /// Debug: ROWJOIN_DEMO_TOASTS=1 shows every kind of notification at startup, to see them without clicking.
    #[cfg(debug_assertions)]
    fn debug_demo_toasts(&mut self) {
        if std::env::var_os("ROWJOIN_DEMO_TOASTS").is_none() {
            return;
        }
        let path = PathBuf::from(r"C:\Users\demo\Documents\RowJoin\orders.csv");
        let rows = rows_count(1250);
        let done = t!("export-done", rows = rows.as_str(), path = path.display().to_string());
        self.toasts
            .push(Level::Warning, done.clone(), Some(t!("file-open-failed", error = "no application is associated with the file")))
            .action(ToastAction::OpenFile(path.clone()))
            .action(ToastAction::ShowInFolder(path.clone()));
        self.toasts.push(
            Level::Error,
            "local_pg",
            Some(
                "connection refused (os error 10061)\nIs the server running on host \"localhost\" and accepting TCP/IP connections on port 5432?"
                    .into(),
            ),
        );
        self.toasts.push(Level::Success, done, None).action(ToastAction::OpenFile(path.clone())).action(ToastAction::ShowInFolder(path));
        let job = self.toasts.reserve();
        self.toasts.set(job, Level::Progress, t!("export-loading-all"), None);
    }

    /// Debug: ROWJOIN_OPEN_EXPORT=csv|xlsx|insert|update opens the export dialog when the first result arrives.
    #[cfg(debug_assertions)]
    pub fn debug_open_export(&mut self) {
        static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if DONE.load(AtomicOrdering::Relaxed) {
            return;
        }
        let Ok(format) = std::env::var("ROWJOIN_OPEN_EXPORT") else {
            DONE.store(true, AtomicOrdering::Relaxed);
            return;
        };
        let first = self.tabs.iter().find_map(|t| match &t.kind {
            TabKind::Sql(s) => s.results.first().filter(|r| r.rs.is_query()).map(|r| (t.id, r.id)),
            _ => None,
        });
        let Some((tab, result)) = first else { return };
        DONE.store(true, AtomicOrdering::Relaxed);
        self.open_export(tab, Some(result));
        if let Some(d) = &mut self.export_dialog
            && let Some(f) = export::Format::ALL.into_iter().find(|f| format!("{f:?}").eq_ignore_ascii_case(&format))
        {
            d.set_format(f);
        }
    }

    /// Import into a table: first a file picker, then the dialog.
    fn open_import(&mut self, conn: ConnId, schema: String, table: String) {
        if self.read_only(conn) {
            return self.notify(t!("import-read-only"), true);
        }
        if let Some(path) = import_dialog::pick(&self.store.import, None) {
            self.open_import_file(conn, schema, table, path);
        }
    }

    /// Import dialog with the chosen file: the file is read in the background, table columns come from the schema-reading session.
    pub fn open_import_file(&mut self, conn: ConnId, schema: String, table: String, path: PathBuf) {
        let name = self.store.conn(conn).map(|c| c.name.clone()).unwrap_or_default();
        let d = self.dialect(Some(conn));
        let mut dlg = ImportDialog::new(conn, d, schema.clone(), table.clone(), &name, self.store.import.clone(), &path, Some(self.ctx.clone()));
        if self.send_on(conn, Route::Meta, Pending::ImportMeta, |req| Request::TableMeta { req, schema, table }).is_none() {
            dlg.set_columns(Err(t!("import-not-connected")));
        }
        self.import_dialog = Some(dlg);
    }

    /// "Import": writing in its own connection session.
    pub fn start_import(&mut self) {
        let Some(d) = &self.import_dialog else { return };
        let Some(job) = d.job() else { return };
        let (conn, prefs) = (d.conn, d.prefs_to_save());
        if self.store.import != prefs {
            self.store.import = prefs;
            // saved with the next autosave: save_store collects scripts from tabs
            self.scripts_dirty.get_or_insert_with(Instant::now);
        }
        let j = job.clone();
        let sent = self.send_on(conn, Route::Import, Pending::Import, |req| Request::Import { req, job: j });
        if let Some(d) = &mut self.import_dialog {
            match sent {
                Some(_) => d.start(job),
                None => d.fail(t!("import-not-connected")),
            }
        }
    }

    /// "Stop": a flag for the batch loop and cancellation of the current request.
    pub fn stop_import(&mut self) {
        let Some(job) = self.import_dialog.as_ref().and_then(ImportDialog::running) else { return };
        job.cancel.store(true, AtomicOrdering::Relaxed);
        let conn = self.import_dialog.as_ref().map_or(0, |d| d.conn);
        let canceller = self.rt.get(&conn).and_then(|rt| match self.route(conn, Route::Import) {
            Route::Main => rt.canceller.clone(),
            r => rt.side.get(&r)?.canceller.clone(),
        });
        if let Some(c) = canceller {
            c.cancel();
        }
    }

    /// Import finished: on success a notification and fresh data in open table tabs; on error, in the dialog.
    fn import_finished(&mut self, conn: ConnId, result: Result<Payload, String>) {
        // the import session is no longer needed
        self.close_side(conn, Route::Import);
        let target = self.import_dialog.as_ref().filter(|d| d.conn == conn && d.running().is_some()).map(|d| (d.schema.clone(), d.table.clone()));
        let report = match result {
            Ok(Payload::Imported(r)) => r,
            Ok(_) => return,
            Err(e) => {
                match self.import_dialog.as_mut().filter(|_| target.is_some()) {
                    Some(d) => d.fail(e),
                    None => {
                        self.toasts.push(Level::Error, t!("import-failed"), Some(e));
                    }
                }
                return;
            }
        };
        let Some((schema, table)) = target else { return };
        self.import_dialog = None;
        let rows = rows_count(report.inserted as usize);
        let msg = match report.deleted {
            Some(n) => t!("import-done-cleared", rows = rows.as_str(), table = table.as_str(), deleted = n),
            None => t!("import-done", rows = rows.as_str(), table = table.as_str()),
        };
        self.toasts.push(Level::Success, msg, report.note);
        let tabs: Vec<TabId> = self
            .tabs
            .iter()
            .filter(|t| t.conn == Some(conn))
            .filter(|t| matches!(&t.kind, TabKind::Table(tt) if tt.schema == schema && tt.table == table && matches!(tt.data, Loadable::Loaded(_)) && !tt.grid.is_dirty()))
            .map(|t| t.id)
            .collect();
        for tab in tabs {
            if let Some(TabKind::Table(tt)) = self.tab_mut(tab).map(|t| &mut t.kind) {
                tt.count = None;
            }
            self.handle(Action::LoadTableData(tab));
        }
    }

    /// Debug: ROWJOIN_IMPORT_RUN=1 starts the import from ROWJOIN_OPEN_IMPORT as soon as the dialog is ready.
    #[cfg(debug_assertions)]
    pub fn debug_run_import(&mut self) {
        static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if DONE.load(AtomicOrdering::Relaxed) || std::env::var("ROWJOIN_IMPORT_RUN").is_err() {
            return;
        }
        if self.import_dialog.as_ref().is_some_and(|d| d.job().is_some()) {
            DONE.store(true, AtomicOrdering::Relaxed);
            self.start_import();
        }
    }

    /// The dialog was closed with "Export to file" (to_file) or "Copy to clipboard".
    pub fn start_export(&mut self, to_file: bool) {
        let Some(d) = self.export_dialog.take() else { return };
        let path = d.path();
        let mut prefs = d.prefs.clone();
        if to_file && let Some(dir) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            prefs.dir = dir.display().to_string();
        }
        if self.store.export != prefs {
            self.store.export = prefs;
            // saved with the next autosave: save_store collects scripts from tabs
            self.scripts_dirty.get_or_insert_with(Instant::now);
        }
        let (tab, result) = (d.src.tab, d.src.result);
        let toast = self.toasts.reserve();
        let job = ExportJob { tab, result, spec: d.spec(), columns: d.src.columns.clone(), file: to_file.then_some(path), toast };
        if !d.fetch_all() {
            let Some((rs, grid)) = self.export_view(tab, result) else {
                return self.notify(t!("export-failed-closed"), true);
            };
            let rows = (0..grid.visible_rows()).map(|i| rs.rows[grid.data_row(i)].clone()).collect();
            return self.finish_export(job, rows, false);
        }
        // all rows: the query runs again, without a limit
        let fetch = self.tabs.iter().find(|t| t.id == tab).and_then(|t| match &t.kind {
            TabKind::Sql(s) => s
                .results
                .iter()
                .find(|r| Some(r.id) == result)
                .map(|r| (r.conn, r.session, r.rs.sql.clone(), r.rs.source_schema.clone(), s.schema.clone(), true)),
            TabKind::Table(tt) => t.conn.map(|c| (c, tt.session, table_query(self.dialect(Some(c)), tt), None, None, false)),
        });
        let Some((conn, session, sql, source_schema, schema, page)) = fetch else {
            return self.notify(t!("export-failed-closed"), true);
        };
        let schema = self.console_run(conn, schema).schema;
        let req = self.send_to(conn, session, Pending::Export(Box::new(job)), |req| {
            if page {
                Request::Page { req, sql, skip: 0, max_rows: 0, source_schema, schema }
            } else {
                Request::Execute { req, statements: vec![sql], max_rows: 0, console: None }
            }
        });
        match req {
            // an unlimited query may take long: from here the export lives in its own notification
            Some(_) => {
                self.toasts.set(toast, Level::Progress, t!("export-loading-all"), None);
            }
            None => self.notify(t!("export-failed-no-connection"), true),
        }
    }

    /// All query rows for the export have arrived.
    fn export_fetched(&mut self, job: ExportJob, result: Result<Payload, String>) {
        let toast = job.toast;
        let failed = move |app: &mut Self, msg: String| {
            app.toasts.set(toast, Level::Error, msg, None);
        };
        let rs = match result {
            Ok(Payload::Exec(o)) => match (o.error, o.sets.into_iter().next()) {
                (Some(e), _) => return failed(self, t!("export-failed", reason = e.lines().next().unwrap_or(""))),
                (None, Some(rs)) => rs,
                (None, None) => return failed(self, t!("export-failed-empty")),
            },
            Ok(_) => return self.toasts.close(job.toast),
            Err(e) => return failed(self, t!("export-failed", reason = e.to_string())),
        };
        if rs.columns != job.columns {
            return failed(self, t!("export-failed-columns-changed"));
        }
        // local filters and sorting as on screen
        let order = self.export_view(job.tab, job.result).map(|(_, g)| g.order_for(&rs));
        let mut rows = rs.rows;
        if let Some(order) = order
            && (order.len() != rows.len() || order.iter().enumerate().any(|(i, &r)| i != r))
        {
            let sorted: Vec<Vec<Cell>> = order.into_iter().map(|i| std::mem::take(&mut rows[i])).collect();
            rows = sorted;
        }
        self.finish_export(job, rows, true);
    }

    /// Rows are ready: to the clipboard immediately, to a file in a background thread.
    /// `background` means rows were loaded from the database and the export is already shown as a notification: the outcome goes there too.
    fn finish_export(&mut self, job: ExportJob, rows: Vec<Vec<Cell>>, background: bool) {
        let n = rows.len();
        let what = rows_count(n);
        let Some(path) = job.file else {
            let (level, msg) = match export::render_text(&job.spec, &job.columns, &rows) {
                Ok(text) => {
                    self.ctx.copy_text(text);
                    (Level::Success, t!("export-copied", rows = what.as_str()))
                }
                Err(e) => (Level::Error, e),
            };
            if background {
                self.toasts.set(job.toast, level, msg, None);
            } else {
                self.notify(msg, level == Level::Error);
            }
            return;
        };
        self.toasts.set(job.toast, Level::Progress, t!("export-writing", rows = what.as_str(), path = path.display().to_string()), None);
        let (tx, wake) = (self.export_tx.clone(), self.waker.clone());
        let (spec, columns, toast) = (job.spec, job.columns, job.toast);
        std::thread::spawn(move || {
            let result = export::write_file(&spec, &columns, &rows, &path).map(|()| {
                let msg = t!("export-done", rows = what.as_str(), path = path.display().to_string());
                let open_error = spec.prefs.open_after.then(|| export::open_in_shell(&path).err()).flatten();
                (msg, open_error.map(|e| t!("file-open-failed", error = e.to_string())))
            });
            tx.send(ExportDone { toast, path, result }).ok();
            wake();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(name: &str, data_type: &str, pk: bool) -> ColumnInfo {
        ColumnInfo {
            name: name.into(),
            data_type: data_type.into(),
            nullable: !pk,
            default: None,
            primary_key: pk,
            enum_values: vec![],
            generated: Default::default(),
        }
    }

    /// Console with a `select * from t` result (in-memory SQLite) and one unsaved edit.
    fn app_with_edit(color: ConnColor) -> (App, TabId, u64) {
        let mut store = Store::default();
        let mut c = ConnectionConfig::sqlite(1, ":memory:");
        c.color = color;
        store.connections.push(c);
        let mut app = App::blank(&egui::Context::default(), store);
        app.connect(1);
        let session = app.rt.get(&1).and_then(|r| r.session);
        app.rt.get_mut(&1).unwrap().status = ConnStatus::Connected;
        let tab = app.add_tab(Some(1), TabKind::Sql(SqlTab::new("t".into(), String::new())));
        let rs = ResultSet {
            sql: "select * from t".into(),
            columns: vec!["id".into(), "v".into()],
            rows: vec![vec![Some("1".into()), Some("a".into())]],
            ..Default::default()
        };
        let q = edit::parse_source(&rs.sql, Dialect::Sqlite).unwrap();
        let target = EditTarget::build(Dialect::Sqlite, "main", &q, &rs.columns, &[col("id", "integer", true), col("v", "text", false)]).unwrap();
        let mut r = ResultTab::new("t".into(), rs, 500, 1);
        r.session = session;
        r.edit = Loadable::Loaded(target);
        r.grid.test_edit(&r.rs, 0, 1, Some("b".into()));
        let id = r.id;
        let Some(TabKind::Sql(s)) = app.tab_mut(tab).map(|t| &mut t.kind) else { unreachable!() };
        s.results.push(r);
        (app, tab, id)
    }

    fn committing(app: &App, tab: TabId, id: u64) -> bool {
        match app.tabs.iter().find(|t| t.id == tab).map(|t| &t.kind) {
            Some(TabKind::Sql(s)) => s.results.iter().any(|r| r.id == id && r.grid.is_committing()),
            _ => false,
        }
    }

    #[test]
    fn red_connection_writes_only_from_preview() {
        let (mut app, tab, id) = app_with_edit(ConnColor::Red);
        // the "Apply" button and Ctrl+Enter come here too: for a production database they only open the preview
        app.handle(Action::CommitEdits { tab, result: Some(id) });
        let pv = app.edit_preview.as_ref().expect("preview opened");
        assert!(pv.prod, "the window knows the database is production and warns");
        assert!(pv.target.ends_with("(:memory:) → main.t"), "{}", pv.target);
        assert_eq!(pv.sql, "UPDATE main.t\nSET v = 'b'\nWHERE id = 1 AND v COLLATE BINARY = 'a';");
        assert!(!committing(&app, tab, id), "nothing sent");
        // "Write to production database" in the preview window
        app.handle(Action::CommitEdits { tab, result: Some(id) });
        assert!(committing(&app, tab, id), "writing after confirmation");
    }

    #[test]
    fn closing_with_unsaved_edits_asks_first_and_keeps_them_until_discarded() {
        // result tab
        let (mut app, tab, id) = app_with_edit(ConnColor::None);
        app.handle(Action::CloseResult(tab, id));
        assert_eq!(app.close_confirm, Some(CloseRequest::Result(tab, id)), "ask first");
        assert!(app.has_unsaved(tab, Some(id)), "changes are still there");
        app.close_result(tab, id); // Discard and close
        assert!(!app.tab_has_unsaved_edits(tab));

        // console tab and "Close others"
        let (mut app, tab, _) = app_with_edit(ConnColor::None);
        app.handle(Action::CloseTab(tab));
        assert_eq!(app.close_confirm, Some(CloseRequest::Tab(tab)));
        assert!(app.tabs.iter().any(|t| t.id == tab), "the tab is still there");
        assert_eq!(app.close_target_name(CloseRequest::Tab(tab)), "t");
        app.close_confirm = None;
        let other = app.add_tab(None, TabKind::Sql(SqlTab::new("x".into(), String::new())));
        app.handle(Action::CloseOtherTabs(other));
        assert_eq!(app.close_confirm, Some(CloseRequest::OtherTabs(other)));
        assert_eq!(app.tabs.len(), 2);
        assert!(app.any_unsaved_edits(), "exiting the program asks too");

        // without changes the tab closes immediately
        app.close_tab(tab);
        app.close_confirm = None;
        app.handle(Action::CloseTab(other));
        assert!(app.close_confirm.is_none());
        assert!(app.tabs.is_empty());
    }

    #[test]
    fn other_connections_write_directly() {
        for color in [ConnColor::None, ConnColor::Green, ConnColor::Orange] {
            let (mut app, tab, id) = app_with_edit(color);
            app.handle(Action::CommitEdits { tab, result: Some(id) });
            assert!(app.edit_preview.is_none(), "{color:?}: no preview");
            assert!(committing(&app, tab, id), "{color:?}: written immediately");
        }
    }

    /// All messages on screen: notifications (title and details) and the status line, as (text, error).
    fn messages(app: &App) -> Vec<(String, bool)> {
        let mut all: Vec<(String, bool)> = app
            .toasts
            .list()
            .iter()
            .map(|t| (format!("{} {}", t.title, t.detail.as_deref().unwrap_or("")).trim_end().to_string(), t.level == Level::Error))
            .collect();
        all.extend(app.status.clone());
        all
    }

    /// The newest notification, as (text, error).
    fn last_toast(app: &App) -> (String, bool) {
        let t = app.toasts.list().last().expect("there is a notification");
        (t.title.clone(), t.level == Level::Error)
    }

    /// Wait for message `want` in a notification or the status line (database responses and file writes come from other threads).
    /// An error also ends the wait: its text is returned.
    fn wait_message(app: &mut App, want: &str) -> String {
        let start = Instant::now();
        loop {
            app.poll_events();
            let all = messages(app);
            if let Some((m, _)) = all.iter().find(|(m, error)| m.contains(want) || *error) {
                return m.clone();
            }
            assert!(start.elapsed() < Duration::from_secs(20), "did not get {want}, messages: {all:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// SQLite file with 25 books (code '007' for the 7th, 'X' for the 20th) and an app connected to it.
    fn app_with_books(name: &str) -> (App, PathBuf) {
        let (dir, db) = books_db(name);
        let mut store = Store::default();
        store.connections.push(ConnectionConfig::sqlite(1, &db.display().to_string()));
        let mut app = App::blank(&egui::Context::default(), store);
        app.connect(1);
        app.rt.get_mut(&1).unwrap().status = ConnStatus::Connected;
        (app, dir)
    }

    /// SQLite file with 25 books: (folder, file).
    fn books_db(name: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("rowjoin-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("books.db");
        std::fs::remove_file(&db).ok();
        {
            let c = rusqlite::Connection::open(&db).unwrap();
            c.execute_batch("create table books(id integer primary key, title text, price real, code text)").unwrap();
            for i in 1..=25 {
                let code = match i {
                    7 => Some("007"),
                    20 => Some("X"),
                    _ => None,
                };
                c.execute("insert into books values (?1, ?2, ?3, ?4)", rusqlite::params![i, format!("Книга {i}"), i as f64 * 1.5, code]).unwrap();
            }
        }
        (dir, db)
    }

    /// Tab bar and active tab in headless egui: a frame, actions from it, responses from database threads.
    /// Returns the frame's labels (from all layers, including the tooltip window).
    fn tabs_frame(app: &mut App, t: &mut f64, events: Vec<egui::Event>) -> Vec<String> {
        tabs_frame_at(app, t, events).into_iter().map(|(s, _)| s).collect()
    }

    /// The same, with each label's position on a 1200×800 screen.
    fn tabs_frame_at(app: &mut App, t: &mut f64, events: Vec<egui::Event>) -> Vec<(String, egui::Rect)> {
        fn walk(s: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
            match s {
                egui::Shape::Text(t) => out.push((t.galley.text().to_string(), t.visual_bounding_rect())),
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0));
        let input = egui::RawInput { screen_rect: Some(screen), events, time: Some(*t), ..Default::default() };
        *t += 0.05;
        let ctx = app.ctx.clone();
        let mut actions = Vec::new();
        let out = ctx.run_ui(input, |ui| {
            // as in the window: results at the bottom full width, with tabs and the script above them
            app.results_panel(ui, &mut actions);
            app.tab_bar(ui, &mut actions);
            app.active_tab_ui(ui, &mut actions);
        });
        for a in actions {
            app.handle(a);
        }
        app.poll_events();
        let mut texts = Vec::new();
        out.shapes.iter().for_each(|c| walk(&c.shape, &mut texts));
        out.drop_without_applying_deltas();
        texts
    }

    /// A new script for connection 1 with focus in the editor, as after clicking into it.
    fn focused_new_script(app: &mut App, t: &mut f64) {
        app.handle(Action::NewSqlTab(Some(1), String::new()));
        let editor = egui::Id::unique(("sql-editor", app.tabs[app.active_tab].id));
        tabs_frame(app, t, vec![]);
        app.ctx.memory_mut(|m| m.request_focus(editor));
        for _ in 0..5 {
            tabs_frame(app, t, vec![]);
        }
    }

    /// Type text character by character and draw frames until `want` appears on screen.
    fn type_until_painted(app: &mut App, t: &mut f64, typed: &str, want: &str) {
        for ch in typed.chars() {
            tabs_frame(app, t, vec![egui::Event::Text(ch.to_string())]);
        }
        let start = Instant::now();
        while !tabs_frame(app, t, vec![]).iter().any(|s| s == want) {
            assert!(start.elapsed() < Duration::from_secs(20), "nothing {want} on screen");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn results_panel_closes_and_comes_back() {
        let (mut app, _dir) = app_with_books("results-hide");
        let mut t = 1.0;
        app.handle(Action::NewSqlTab(Some(1), String::new()));
        let tab = app.tabs[0].id;
        let title = t!("results-title");
        let header = |texts: Vec<(String, egui::Rect)>| texts.into_iter().find(|(s, _)| *s == title).map(|(_, r)| r);
        assert!(header(tabs_frame_at(&mut app, &mut t, vec![])).is_none(), "an empty script needs no panel");
        app.toggle_results();
        assert!(!sql_tab(&mut app, 0).results_hidden, "Ctrl+R does not hide a panel that is not there");

        let run = |app: &mut App, t: &mut f64| {
            app.handle(Action::RunSql(tab, RunRequest { statements: vec!["select * from books".into()], titles: vec![None], ..Default::default() }));
            let start = Instant::now();
            while sql_tab(app, 0).running.is_some() {
                tabs_frame(app, t, vec![]);
                assert!(start.elapsed() < Duration::from_secs(20), "the query did not run");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        run(&mut app, &mut t);
        let at = header(tabs_frame_at(&mut app, &mut t, vec![])).expect("the panel is visible after running");

        // the dash is on the right of the panel header (header padding right 8)
        let dash = egui::pos2(1200.0 - 8.0 - crate::ui::icons::BUTTON_WIDTH / 2.0, at.center().y);
        let press =
            |pressed| egui::Event::PointerButton { pos: dash, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        tabs_frame(&mut app, &mut t, vec![egui::Event::PointerMoved(dash)]);
        tabs_frame(&mut app, &mut t, vec![press(true)]);
        tabs_frame(&mut app, &mut t, vec![press(false)]);
        assert!(sql_tab(&mut app, 0).results_hidden, "the dash hid the panel");
        assert!(header(tabs_frame_at(&mut app, &mut t, vec![])).is_none());
        assert_eq!(sql_tab(&mut app, 0).results.len(), 1, "the result is still there");

        app.toggle_results();
        assert!(header(tabs_frame_at(&mut app, &mut t, vec![])).is_some(), "Ctrl+R brought the panel back");
        app.toggle_results();
        assert!(header(tabs_frame_at(&mut app, &mut t, vec![])).is_none(), "and hid it again");
        run(&mut app, &mut t);
        assert!(header(tabs_frame_at(&mut app, &mut t, vec![])).is_some(), "a new run brings the panel back");
    }

    #[test]
    fn page_size_picked_in_the_pager_limits_the_next_runs() {
        // there is no separate "Limit" on the panel: the page size in the paginator sets how many rows to request
        let (mut app, _dir) = app_with_books("pager-limit");
        app.handle(Action::NewSqlTab(Some(1), String::new()));
        let tab = app.tabs[0].id;
        let rows = |app: &App| console_tab(app, tab).results.last().map(|r| (r.rs.rows.len(), r.page_size, r.rs.truncated));
        run_in(&mut app, tab, "select * from books").unwrap();
        assert_eq!(rows(&app), Some((25, 500, false)), "500 rows by default");

        let id = console_tab(&app, tab).results[0].id;
        app.handle(Action::ResultPage { tab, result: id, offset: 0, page_size: 10 }); // paginator: "10" in the list
        let start = Instant::now();
        while console_tab(&app, tab).results[0].loading.is_some() {
            app.poll_events();
            assert!(start.elapsed() < Duration::from_secs(20), "the page did not arrive");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(rows(&app), Some((10, 10, true)));

        run_in(&mut app, tab, "select * from books").unwrap();
        assert_eq!(rows(&app), Some((10, 10, true)), "the next run requests the same amount");
    }

    #[test]
    fn new_script_suggests_tables() {
        let (mut app, _dir) = app_with_books("new-script-complete");
        let mut t = 1.0;
        focused_new_script(&mut app, &mut t);
        type_until_painted(&mut app, &mut t, "select * from b", "books");
    }

    #[test]
    fn typing_in_a_script_opens_its_connection_for_suggestions() {
        let (_dir, db) = books_db("complete-connects");
        let store = Store { connections: vec![ConnectionConfig::sqlite(1, &db.display().to_string())], ..Default::default() };
        let mut app = App::blank(&egui::Context::default(), store);
        let mut t = 1.0;
        focused_new_script(&mut app, &mut t);
        assert!(!app.rt.contains_key(&1), "clicking into the editor does not connect yet");
        type_until_painted(&mut app, &mut t, "select * from b", "books");
        assert!(app.rt[&1].status == ConnStatus::Connected);
    }

    #[test]
    fn suggestions_never_ask_for_a_password() {
        let mut c = pg(1);
        (c.host, c.port) = ("127.0.0.1".into(), 1);
        let mut app = App::blank(&egui::Context::default(), Store { connections: vec![c], ..Default::default() });
        let mut t = 1.0;
        focused_new_script(&mut app, &mut t);
        type_until_painted(&mut app, &mut t, "select * from o", &t!("completion-connect"));
        assert!(app.password_prompt.is_none(), "no password prompt opens mid-typing");
        assert!(app.rt[&1].status == ConnStatus::Disconnected && app.rt[&1].needs_login);
        // connected manually (with a password): the flag is cleared, so next time autocomplete tries on its own again
        app.rt.get_mut(&1).unwrap().session_password = Some("pw".into());
        app.connect(1);
        assert!(!app.rt[&1].needs_login);
    }

    #[test]
    fn export_table_tab_all_rows_uses_where_and_server_order() {
        let (mut app, dir) = app_with_books("table-export");
        app.handle(Action::OpenTable { conn: 1, schema: "main".into(), table: "books".into(), kind: TableKind::Table, view: TableView::Data });
        let tab = app.tabs[0].id;
        let loaded = |app: &App| match &app.tabs[0].kind {
            TabKind::Table(tt) => !matches!(tt.data, Loadable::Loading | Loadable::NotLoaded) && !matches!(tt.columns, Loadable::Loading),
            _ => false,
        };
        let wait = |app: &mut App| {
            let start = Instant::now();
            while !loaded(app) {
                app.poll_events();
                assert!(start.elapsed() < Duration::from_secs(20), "table data did not arrive");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        wait(&mut app);
        // a 5-row page, filter and sorting on the server
        if let TabKind::Table(tt) = &mut app.tabs[0].kind {
            tt.page_size = 5;
            tt.filter = "id > 3".into();
            tt.order = vec![("id".into(), false)];
        }
        app.handle(Action::LoadTableData(tab));
        wait(&mut app);
        app.handle(Action::OpenExport { tab, result: None });
        let d = app.export_dialog.as_mut().expect("dialog is open");
        assert_eq!(d.src.loaded, 5);
        assert_eq!(d.src.all, Some(Ok("Все строки таблицы (с фильтром WHERE)".into())));
        assert_eq!(d.table, "books", "schema main is not needed in SQLite");
        assert_eq!(d.spec().key, vec![0], "the key is the table's primary key");
        assert_eq!(d.src.known[2], Some(ValueKind::Decimal), "price type comes from table metadata");
        d.set_format(export::Format::Csv);
        let out = dir.join("books.csv");
        d.path = out.display().to_string();
        app.start_export(true);
        let msg = wait_message(&mut app, "Экспорт завершён");
        assert!(msg.contains("22 строки"), "{msg}");
        // loading rows and writing the file are one notification, with the outcome and buttons
        assert_eq!(app.toasts.list().len(), 1, "{:?}", messages(&app));
        let t = &app.toasts.list()[0];
        assert_eq!(t.level, Level::Success);
        assert_eq!(t.actions, vec![ToastAction::OpenFile(out.clone()), ToastAction::ShowInFolder(out.clone())]);
        let text = std::fs::read_to_string(&out).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 23, "header + id 4..25");
        assert_eq!(lines[0], "id,title,price,code");
        assert_eq!(lines[1], "25,Книга 25,37.5,");
        assert_eq!(lines[22], "4,Книга 4,6.0,");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Table tab: after a deletion the page is re-read, so the following rows take the place of the deleted ones.
    #[test]
    fn foreign_keys_lead_to_related_rows_and_keyless_tables_are_editable() {
        let dir = std::env::temp_dir().join(format!("rowjoin-fk-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("fk.db");
        std::fs::remove_file(&db).ok();
        {
            let c = rusqlite::Connection::open(&db).unwrap();
            c.execute_batch(
                "create table authors(id integer primary key, name text);
                 create table books(id integer primary key, title text, author_id integer references authors(id));
                 create table notes(msg text, n integer);
                 insert into authors values (1, 'Ann'), (2, 'Bob');
                 insert into books values (10, 'A', 1), (11, 'B', 2), (12, 'C', 2), (13, 'D', null);
                 insert into notes values ('x', 1), ('y', 2), ('y', 2);",
            )
            .unwrap();
        }
        let mut store = Store::default();
        store.connections.push(ConnectionConfig::sqlite(1, &db.display().to_string()));
        let mut app = App::blank(&egui::Context::default(), store);
        app.connect(1);
        app.rt.get_mut(&1).unwrap().status = ConnStatus::Connected;
        fn index(app: &App, name: &str) -> usize {
            app.tabs.iter().position(|t| matches!(&t.kind, TabKind::Table(tt) if tt.table == name)).unwrap()
        }
        fn table<'a>(app: &'a App, name: &str) -> &'a TableTab {
            match &app.tabs[index(app, name)].kind {
                TabKind::Table(tt) => tt,
                _ => unreachable!(),
            }
        }
        fn ids(app: &App, name: &str) -> Vec<String> {
            match &table(app, name).data {
                Loadable::Loaded(rs) => rs.rows.iter().map(|r| r[0].clone().unwrap_or_default()).collect(),
                _ => Vec::new(),
            }
        }
        // the tab's data, columns and foreign keys arrived
        let wait = |app: &mut App, name: &str| {
            let start = Instant::now();
            loop {
                app.poll_events();
                let i = index(app, name);
                if let TabKind::Table(tt) = &app.tabs[i].kind
                    && matches!(tt.data, Loadable::Loaded(_))
                    && matches!(tt.columns, Loadable::Loaded(_))
                    && matches!(tt.fks, Loadable::Loaded(_) | Loadable::Failed(_))
                {
                    return;
                }
                assert!(start.elapsed() < Duration::from_secs(20), "tab {name} did not load");
                std::thread::sleep(Duration::from_millis(20));
            }
        };

        app.handle(Action::OpenTable { conn: 1, schema: "main".into(), table: "books".into(), kind: TableKind::Table, view: TableView::Data });
        wait(&mut app, "books");
        let books = app.tabs[index(&app, "books")].id;
        let to_authors = grid::Link { cols: vec![2], schema: "main".into(), table: "authors".into(), other: vec!["id".into()], incoming: false };
        assert_eq!(table(&app, "books").grid.links(), &[to_authors]);

        // key jump: a new tab with a condition on the key
        let goto = grid::Goto { schema: "main".into(), table: "authors".into(), filter: vec![("id".into(), "2".into())] };
        app.handle(Action::FollowKey { tab: books, result: None, goto });
        wait(&mut app, "authors");
        assert_eq!(table(&app, "authors").filter, "id = '2'");
        assert_eq!(ids(&app, "authors"), vec!["2"]);
        let from_books = grid::Link { cols: vec![0], schema: "main".into(), table: "books".into(), other: vec!["author_id".into()], incoming: true };
        assert_eq!(table(&app, "authors").grid.links(), &[from_books]);
        // back: "referencing rows": the open books tab gets a new condition
        let authors = app.tabs[index(&app, "authors")].id;
        let goto = grid::Goto { schema: "main".into(), table: "books".into(), filter: vec![("author_id".into(), "2".into())] };
        app.handle(Action::FollowKey { tab: authors, result: None, goto });
        wait(&mut app, "books");
        assert_eq!(app.tabs.len(), 2, "the table tab is not duplicated");
        assert_eq!(app.active_tab, index(&app, "books"));
        assert_eq!(ids(&app, "books"), vec!["11", "12"]);

        // "Copy as": rows and columns as in the selection
        let copy = grid::CopyAs { format: grid::CopyFormat::Markdown, columns: vec![0, 2], rows: vec![vec![Some("11".into()), Some("2".into())]] };
        app.handle(Action::CopyAs(books, None, copy));
        assert!(messages(&app).iter().any(|(m, e)| !e && m.contains("Markdown")), "{:?}", messages(&app));

        // the value window writes into the cell as an edit; a stale one does not
        let i = index(&app, "authors");
        if let TabKind::Table(tt) = &mut app.tabs[i].kind
            && let (Loadable::Loaded(cols), Loadable::Loaded(rs)) = (&tt.columns, &tt.data)
        {
            let q = edit::parse_source(&rs.sql, Dialect::Sqlite).unwrap();
            tt.edit = Some(EditTarget::build(Dialect::Sqlite, &tt.schema, &q, &rs.columns, cols));
        }
        let generation = table(&app, "authors").grid.generation();
        let at = ValueTarget { tab: authors, result: None, row: 0, col: 1, generation };
        app.value_viewer = Some(ValueWindow::new("name".into(), Some("Bob".into()), Some(at), true, false));
        app.handle(Action::SetCellValue(at, Some("Robert".into())));
        assert!(app.value_viewer.is_none());
        assert_eq!(table(&app, "authors").grid.edits().get(&(0, 1)), Some(&Some("Robert".into())));
        app.value_viewer = Some(ValueWindow::new("name".into(), Some("Bob".into()), Some(at), true, false));
        app.handle(Action::SetCellValue(ValueTarget { generation: generation + 1, ..at }, Some("x".into())));
        assert!(app.value_viewer.as_ref().is_some_and(|w| w.error.as_deref().is_some_and(|e| e.contains("обновились"))));
        app.value_viewer = None;

        // table without a primary key: a row is matched by all columns
        app.handle(Action::OpenTable { conn: 1, schema: "main".into(), table: "notes".into(), kind: TableKind::Table, view: TableView::Data });
        wait(&mut app, "notes");
        let notes = app.tabs[index(&app, "notes")].id;
        let edit_cell = |app: &mut App, row: usize, col: usize, v: &str| {
            let i = index(app, "notes");
            if let TabKind::Table(tt) = &mut app.tabs[i].kind
                && let (Loadable::Loaded(cols), Loadable::Loaded(rs)) = (&tt.columns, &tt.data)
            {
                let q = edit::parse_source(&rs.sql, Dialect::Sqlite).unwrap();
                let target = EditTarget::build(Dialect::Sqlite, &tt.schema, &q, &rs.columns, cols).unwrap();
                assert!(target.keyless);
                tt.edit = Some(Ok(target));
                tt.grid.test_edit(rs, row, col, Some(v.into()));
            }
        };
        let commit = |app: &mut App, want: &str| {
            app.status = None;
            app.handle(Action::CommitEdits { tab: notes, result: None });
            if app.edit_preview.is_some() {
                app.handle(Action::CommitEdits { tab: notes, result: None });
            }
            let start = Instant::now();
            loop {
                app.poll_events();
                if let Some((m, _)) = messages(app).into_iter().find(|(m, _)| m.contains(want)) {
                    return m;
                }
                assert!(start.elapsed() < Duration::from_secs(20), "did not get {want}: {:?}", messages(app));
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        let notes_rows = || -> Vec<(String, i64)> {
            let c = rusqlite::Connection::open(&db).unwrap();
            c.prepare("select msg, n from notes order by rowid")
                .unwrap()
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap()
                .map(Result::unwrap)
                .collect()
        };
        edit_cell(&mut app, 0, 0, "z");
        commit(&mut app, "Изменения записаны");
        assert_eq!(notes_rows(), vec![("z".into(), 1), ("y".into(), 2), ("y".into(), 2)]);
        // exact duplicates: more than one row matches, so nothing is written
        let i = index(&app, "notes");
        if let TabKind::Table(tt) = &mut app.tabs[i].kind {
            tt.grid.revert_all();
        }
        edit_cell(&mut app, 1, 1, "3");
        let msg = commit(&mut app, "задел бы");
        assert!(msg.contains("задел бы 2"), "{msg}");
        assert_eq!(notes_rows(), vec![("z".into(), 1), ("y".into(), 2), ("y".into(), 2)]);
        drop(app);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn table_tab_delete_rereads_the_page() {
        let (mut app, dir) = app_with_books("table-delete");
        let db = dir.join("books.db");
        app.handle(Action::OpenTable { conn: 1, schema: "main".into(), table: "books".into(), kind: TableKind::Table, view: TableView::Data });
        let tab = app.tabs[0].id;
        let wait = |app: &mut App| {
            let start = Instant::now();
            loop {
                app.poll_events();
                if let TabKind::Table(tt) = &app.tabs[0].kind
                    && matches!(tt.data, Loadable::Loaded(_))
                    && matches!(tt.columns, Loadable::Loaded(_))
                {
                    return;
                }
                assert!(start.elapsed() < Duration::from_secs(20), "table data did not arrive");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        let ids = |app: &App| match &app.tabs[0].kind {
            TabKind::Table(TableTab { data: Loadable::Loaded(rs), .. }) => rs.rows.iter().map(|r| r[0].clone().unwrap()).collect::<Vec<_>>(),
            _ => Vec::new(),
        };
        wait(&mut app);
        if let TabKind::Table(tt) = &mut app.tabs[0].kind {
            tt.page_size = 5;
            tt.order = vec![("id".into(), true)];
        }
        app.handle(Action::LoadTableData(tab));
        wait(&mut app);
        assert_eq!(ids(&app), vec!["1", "2", "3", "4", "5"]);
        // the edit target is built by the tab UI (tabs.rs): the same here
        if let TabKind::Table(tt) = &mut app.tabs[0].kind
            && let (Loadable::Loaded(cols), Loadable::Loaded(rs)) = (&tt.columns, &tt.data)
        {
            let q = edit::parse_source(&rs.sql, Dialect::Sqlite).unwrap();
            tt.edit = Some(EditTarget::build(Dialect::Sqlite, &tt.schema, &q, &rs.columns, cols));
            assert!(tt.has_next);
            tt.grid.test_delete(&[1, 3]);
        }
        app.handle(Action::CommitEdits { tab, result: None });
        assert!(app.edit_preview.as_ref().is_some_and(|p| p.deletes == 2 && p.sql.matches("DELETE FROM main.books").count() == 2));
        app.handle(Action::CommitEdits { tab, result: None });
        let msg = wait_message(&mut app, "Изменения записаны");
        assert_eq!(msg, "Изменения записаны в БД: удалено 2 строки");
        wait(&mut app);
        assert_eq!(ids(&app), vec!["1", "3", "5", "6", "7"], "page re-read, ids 6 and 7 not lost");
        let c = rusqlite::Connection::open(&db).unwrap();
        let left: Vec<i64> =
            c.prepare("select id from books order by id").unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
        assert_eq!(left, (1..=25).filter(|i| *i != 2 && *i != 4).collect::<Vec<_>>());
        drop(c);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Number of data rows in a table tab (0 means not loaded yet).
    fn table_rows(app: &App, tab: TabId) -> usize {
        match app.tabs.iter().find(|t| t.id == tab).map(|t| &t.kind) {
            Some(TabKind::Table(tt)) => match &tt.data {
                Loadable::Loaded(rs) => rs.rows.len(),
                _ => 0,
            },
            _ => 0,
        }
    }

    /// The import dialog is ready: table columns obtained, file read, it can start.
    fn wait_import_ready(app: &mut App) {
        let start = Instant::now();
        loop {
            app.poll_events();
            let d = app.import_dialog.as_mut().expect("import dialog is open");
            d.refresh();
            if d.job().is_some() {
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "dialog is not ready: {:?}", d.problem());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn count_books(db: &std::path::Path) -> i64 {
        rusqlite::Connection::open(db).unwrap().query_row("select count(*) from books", [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn import_from_csv_writes_rows_and_refreshes_the_table_tab() {
        let (mut app, dir) = app_with_books("app-import");
        let db = dir.join("books.db");
        app.handle(Action::OpenTable { conn: 1, schema: "main".into(), table: "books".into(), kind: TableKind::Table, view: TableView::Data });
        let tab = app.tabs.last().unwrap().id;
        let start = Instant::now();
        while table_rows(&app, tab) == 0 {
            assert!(start.elapsed() < Duration::from_secs(20), "the table tab did not load");
            app.poll_events();
            std::thread::sleep(Duration::from_millis(20));
        }
        let before = table_rows(&app, tab);

        let csv = dir.join("new.csv");
        std::fs::write(&csv, "title;price;code\r\nНовая;2,5;N1\r\n\"С ; внутри\";;\r\n").unwrap();
        app.open_import_file(1, "main".into(), "books".into(), csv.clone());
        wait_import_ready(&mut app);
        assert_eq!(app.import_dialog.as_ref().unwrap().map, vec![None, Some(0), Some(1), Some(2)]);
        app.start_import();
        assert_eq!(wait_message(&mut app, "Импортировано"), "Импортировано 2 строки в «books»");
        assert!(app.import_dialog.is_none(), "the dialog is closed after success");
        assert_eq!(count_books(&db), 27);
        let c = rusqlite::Connection::open(&db).unwrap();
        let last: (String, Option<f64>, Option<String>) =
            c.query_row("select title, price, code from books where id = 27", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
        assert_eq!(last, ("С ; внутри".to_string(), None, None));
        // the open table tab was re-read, the file's folder remembered
        let start = Instant::now();
        while table_rows(&app, tab) != before + 2 {
            assert!(start.elapsed() < Duration::from_secs(20), "tab not re-read: {} rows", table_rows(&app, tab));
            app.poll_events();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(app.store.import.dir, dir.display().to_string());
        assert!(app.scripts_dirty.is_some(), "settings will be saved with autosave");

        // duplicate key: nothing written, the error is in the dialog with the row number
        let dup = dir.join("dup.csv");
        std::fs::write(&dup, "id,title\n100,Сто\n1,Дубль\n").unwrap();
        app.open_import_file(1, "main".into(), "books".into(), dup);
        wait_import_ready(&mut app);
        app.start_import();
        let start = Instant::now();
        let error = loop {
            app.poll_events();
            if let Some(e) = app.import_dialog.as_ref().and_then(|d| d.error()) {
                break e.to_string();
            }
            assert!(start.elapsed() < Duration::from_secs(20), "the import did not finish");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(error.starts_with("Строка 3:") && error.contains("UNIQUE"), "{error}");
        assert!(error.contains("ничего не изменилось"), "{error}");
        assert_eq!(count_books(&db), 27);
        assert!(app.rt[&1].side.is_empty(), "the import session is closed");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn export_all_rows_keeps_local_filter_and_sort() {
        let (mut app, dir) = app_with_books("app-export");
        let tab = app.add_tab(Some(1), TabKind::Sql(SqlTab::new("t".into(), String::new())));
        // first page of 10 rows, as after running with a limit
        let sql = "select id, title, price, code from books order by id";
        let page: Vec<Vec<Cell>> = (1..=10)
            .map(|i| vec![Some(i.to_string()), Some(format!("Книга {i}")), Some(format!("{}", i as f64 * 1.5)), (i == 7).then(|| "007".into())])
            .collect();
        let rs = ResultSet {
            sql: sql.into(),
            source_schema: Some("main".into()),
            replayable: true,
            truncated: true,
            columns: vec!["id".into(), "title".into(), "price".into(), "code".into()],
            rows: page,
            ..Default::default()
        };
        let mut r = ResultTab::new("Книги".into(), rs, 10, 1);
        // on screen: only code IS NULL or '007', by descending id
        r.grid.test_view(&r.rs, Some((3, vec![None, Some("007".into())])), Some((0, false)));
        let id = r.id;
        let Some(TabKind::Sql(s)) = app.tab_mut(tab).map(|t| &mut t.kind) else { unreachable!() };
        s.results.push(r);

        app.handle(Action::OpenExport { tab, result: Some(id) });
        let d = app.export_dialog.as_mut().expect("dialog is open");
        assert_eq!(d.src.loaded, 10);
        assert!(d.fetch_all(), "there are more rows: all are exported by default");
        assert_eq!(d.table, "books");
        assert_eq!(d.spec().key, vec![0], "the default key is the id column");
        assert_eq!(d.src.sample[0][0].as_deref(), Some("10"), "the preview is in screen order");
        d.prefs.format = export::Format::Insert;
        let out = dir.join("Выгрузки").join("books.sql");
        d.path = out.display().to_string();
        app.start_export(true);
        assert!(app.export_dialog.is_none());
        let msg = wait_message(&mut app, "Экспорт завершён");
        assert!(msg.contains("24 строки"), "{msg}");
        let text = std::fs::read_to_string(&out).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 24, "25 rows minus the filtered code = 'X'");
        assert_eq!(lines[0], "INSERT INTO books (id, title, price, code) VALUES (25, 'Книга 25', 37.5, NULL);");
        assert!(lines.contains(&"INSERT INTO books (id, title, price, code) VALUES (7, 'Книга 7', 10.5, '007');"), "{text}");
        assert!(!text.contains("'X'"));
        // settings remembered and will go to the config with autosave
        assert_eq!(app.store.export.format, export::Format::Insert);
        assert_eq!(PathBuf::from(&app.store.export.dir), dir.join("Выгрузки"));
        assert!(app.scripts_dirty.is_some());

        // only loaded rows, to the clipboard
        app.handle(Action::OpenExport { tab, result: Some(id) });
        let d = app.export_dialog.as_mut().unwrap();
        assert_eq!(d.prefs.format, export::Format::Insert, "the dialog opens with previous settings");
        d.prefs.format = export::Format::Csv;
        d.all_rows = false;
        app.start_export(false);
        assert_eq!(app.status.as_ref().unwrap().0, "Скопировано в буфер обмена: 10 строк");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// While it is unknown whether the table is editable (or it is not), "Save" does not stay silent:
    /// otherwise the user would think the changes were written.
    #[test]
    fn save_explains_why_it_cannot_write_yet() {
        let set_edit = |app: &mut App, tab: TabId, id: u64, edit: Loadable<EditTarget>| {
            let Some(TabKind::Sql(s)) = app.tab_mut(tab).map(|t| &mut t.kind) else { unreachable!() };
            s.results.iter_mut().find(|r| r.id == id).unwrap().edit = edit;
        };
        let (mut app, tab, id) = app_with_edit(ConnColor::None);
        set_edit(&mut app, tab, id, Loadable::Loading);
        app.handle(Action::CommitEdits { tab, result: Some(id) });
        assert!(!committing(&app, tab, id));
        assert!(app.has_unsaved(tab, Some(id)), "edits are still there");
        let (msg, error) = app.status.clone().expect("there is a message");
        assert!(error && msg.contains("не записаны") && msg.contains("проверяется"), "{msg}");

        app.status = None;
        set_edit(&mut app, tab, id, Loadable::Failed("нет первичного ключа".into()));
        app.handle(Action::PreviewEdits { tab, result: Some(id) });
        assert!(app.edit_preview.is_none());
        let (msg, error) = app.status.clone().expect("there is a message");
        assert!(error && msg.contains("нет первичного ключа"), "{msg}");

        // the result is gone already: also not silent
        app.status = None;
        app.handle(Action::CommitEdits { tab, result: Some(id + 100) });
        assert!(app.status.as_ref().is_some_and(|(_, e)| *e), "{:?}", app.status);
    }

    /// Deleting rows from a console result, the whole path as a user would: mark, "Apply"
    /// (always through the preview), writing to a real SQLite file, the response, the grid and the next page.
    #[test]
    fn deleting_rows_asks_first_and_deletes_exactly_them() {
        use crate::db::Driver;
        let (mut app, dir) = app_with_books("app-delete");
        let db = dir.join("books.db");
        let tab = app.add_tab(Some(1), TabKind::Sql(SqlTab::new("t".into(), String::new())));
        // first page of 10 rows, exactly as the driver would read it
        let sql = "select id, title, price, code from books order by id";
        let mut drv = crate::db::sqlite::SqliteDriver::open(&db.display().to_string(), false).unwrap();
        let rs = crate::db::run_script(&mut drv, &[sql.into()], 10).sets.pop().unwrap();
        let cols = drv.columns("main", "books").unwrap();
        drop(drv);
        assert!(rs.truncated);
        let target = EditTarget::build(Dialect::Sqlite, "main", &edit::parse_source(sql, Dialect::Sqlite).unwrap(), &rs.columns, &cols).unwrap();
        let mut r = ResultTab::new("Книги".into(), rs, 10, 1);
        r.session = app.rt.get(&1).and_then(|c| c.session);
        r.edit = Loadable::Loaded(target);
        r.grid.test_edit(&r.rs, 0, 1, Some("Новая".into()));
        r.grid.test_edit(&r.rs, 2, 1, Some("не запишется".into()));
        r.grid.test_delete(&[2, 4]);
        let id = r.id;
        let Some(TabKind::Sql(s)) = app.tab_mut(tab).map(|t| &mut t.kind) else { unreachable!() };
        s.results.push(r);
        let result = |app: &App| -> (Vec<String>, bool, Option<u64>) {
            let Some(TabKind::Sql(s)) = app.tabs.iter().find(|t| t.id == tab).map(|t| &t.kind) else { unreachable!() };
            let r = s.results.iter().find(|r| r.id == id).unwrap();
            (r.rs.rows.iter().map(|row| row[0].clone().unwrap()).collect(), r.grid.is_dirty(), r.total)
        };
        let in_file = || -> Vec<String> {
            let c = rusqlite::Connection::open(&db).unwrap();
            let mut st = c.prepare("select id || ':' || title from books order by id").unwrap();
            st.query_map([], |row| row.get(0)).unwrap().map(Result::unwrap).collect()
        };
        let before = in_file();

        // an ordinary (non-production) database, but there is a deletion: "Apply" only opens the preview
        app.handle(Action::CommitEdits { tab, result: Some(id) });
        let pv = app.edit_preview.as_ref().expect("a deletion is always shown first");
        assert!(!pv.prod);
        assert_eq!(pv.deletes, 2);
        assert_eq!(
            pv.sql,
            "UPDATE main.books\nSET title = 'Новая'\nWHERE id = 1 AND title COLLATE BINARY = 'Книга 1';\n\n\
             DELETE FROM main.books\nWHERE id = 3 AND title COLLATE BINARY = 'Книга 3' AND price = 4.5 AND code IS NULL;\n\n\
             DELETE FROM main.books\nWHERE id = 5 AND title COLLATE BINARY = 'Книга 5' AND price = 7.5 AND code IS NULL;"
        );
        assert!(!committing(&app, tab, id), "nothing sent");
        assert_eq!(in_file(), before);

        app.handle(Action::CommitEdits { tab, result: Some(id) });
        assert!(committing(&app, tab, id));
        let msg = wait_message(&mut app, "Изменения записаны");
        assert_eq!(msg, "Изменения записаны в БД: изменено 1 строка, удалено 2 строки");
        assert!(app.edit_preview.is_none());
        let mut expected = before.clone();
        expected.retain(|r| !r.starts_with("3:") && !r.starts_with("5:"));
        expected[0] = "1:Новая".into();
        assert_eq!(in_file(), expected, "exactly these changes in the file");
        let (ids, dirty, _) = result(&app);
        assert_eq!(ids, vec!["1", "2", "4", "6", "7", "8", "9", "10"]);
        assert!(!dirty);

        // the row was changed in another session, so its DELETE finds nothing and the whole batch is not written
        rusqlite::Connection::open(&db).unwrap().execute("update books set price = 0 where id = 7", []).unwrap();
        let before = in_file();
        let Some(TabKind::Sql(s)) = app.tab_mut(tab).map(|t| &mut t.kind) else { unreachable!() };
        s.results.iter_mut().find(|r| r.id == id).unwrap().grid.test_delete(&[3, 4]); // id 6 and 7
        app.status = None;
        app.toasts = Toasts::default();
        app.handle(Action::CommitEdits { tab, result: Some(id) });
        app.handle(Action::CommitEdits { tab, result: Some(id) });
        wait_message(&mut app, "Изменения записаны");
        let (msg, error) = app.status.clone().unwrap();
        assert!(error && msg.contains("Не удалось записать"), "{msg}");
        let pv = app.edit_preview.as_ref().expect("preview with an error");
        assert!(pv.error.as_deref().is_some_and(|e| e.contains("строка не найдена") && e.contains("отменён")), "{:?}", pv.error);
        assert_eq!(in_file(), before, "row 6 is still there too");
        let (ids, dirty, _) = result(&app);
        assert_eq!(ids.len(), 8);
        assert!(dirty, "marks remain, so you can refresh the data and decide again");
        app.edit_preview = None;
        let Some(TabKind::Sql(s)) = app.tab_mut(tab).map(|t| &mut t.kind) else { unreachable!() };
        s.results.iter_mut().find(|r| r.id == id).unwrap().grid.revert_all();

        // the next page starts at the row after the last shown: nothing is skipped
        let offset = 8;
        app.handle(Action::ResultPage { tab, result: id, offset, page_size: 10 });
        let start = Instant::now();
        while result(&app).0.first().map(String::as_str) != Some("11") {
            app.poll_events();
            assert!(start.elapsed() < Duration::from_secs(20), "page did not arrive: {:?}", result(&app).0);
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(result(&app).0, (11..=20).map(|i| i.to_string()).collect::<Vec<_>>());
        std::fs::remove_dir_all(&dir).ok();
    }

    /// New rows are written with INSERTs without a preview (there are no deletions), and the grid ends up with
    /// what the server assigned: SQLite's counter key (rowid) comes back via RETURNING.
    #[test]
    fn added_rows_are_inserted_and_show_the_assigned_key() {
        use crate::db::Driver;
        let (mut app, dir) = app_with_books("app-insert");
        let db = dir.join("books.db");
        let tab = app.add_tab(Some(1), TabKind::Sql(SqlTab::new("t".into(), String::new())));
        let sql = "select id, title, price, code from books order by id";
        let mut drv = crate::db::sqlite::SqliteDriver::open(&db.display().to_string(), false).unwrap();
        let rs = crate::db::run_script(&mut drv, &[sql.into()], 10).sets.pop().unwrap();
        let cols = drv.columns("main", "books").unwrap();
        drop(drv);
        assert_eq!(cols[0].generated, crate::db::Generated::Counter, "integer primary key is an alias for rowid");
        let target = EditTarget::build(Dialect::Sqlite, "main", &edit::parse_source(sql, Dialect::Sqlite).unwrap(), &rs.columns, &cols).unwrap();
        let mut r = ResultTab::new("Книги".into(), rs, 10, 1);
        r.session = app.rt.get(&1).and_then(|c| c.session);
        let full = r.grid.test_add(&target);
        r.grid.test_edit(&r.rs, full, 1, Some("Новая книга".into()));
        r.grid.test_edit(&r.rs, full, 2, Some("12.5".into()));
        let empty = r.grid.test_add(&target);
        r.grid.test_edit(&r.rs, 0, 1, Some("Правка".into()));
        r.edit = Loadable::Loaded(target);
        let id = r.id;
        let Some(TabKind::Sql(s)) = app.tab_mut(tab).map(|t| &mut t.kind) else { unreachable!() };
        s.results.push(r);
        assert_eq!((full, empty), (10, 11));

        app.handle(Action::CommitEdits { tab, result: Some(id) });
        assert!(app.edit_preview.is_none(), "no deletions means it writes immediately");
        let msg = wait_message(&mut app, "Изменения записаны");
        assert_eq!(msg, "Изменения записаны в БД: изменено 1 строка, добавлено 2 строки");
        let c = rusqlite::Connection::open(&db).unwrap();
        let last: Vec<String> = c
            .prepare("select id || ':' || coalesce(title, '-') || ':' || coalesce(price, '-') from books where id = 1 or id > 25 order by id")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(last, vec!["1:Правка:1.5", "26:Новая книга:12.5", "27:-:-"]);

        let Some(TabKind::Sql(s)) = app.tabs.iter().find(|t| t.id == tab).map(|t| &t.kind) else { unreachable!() };
        let r = s.results.iter().find(|r| r.id == id).unwrap();
        assert!(!r.grid.is_dirty());
        assert_eq!(r.rs.rows.len(), 12);
        assert_eq!(r.rs.rows[10], vec![Some("26".into()), Some("Новая книга".into()), Some("12.5".into()), None], "the server issued the key");
        assert_eq!(r.rs.rows[11][0].as_deref(), Some("27"));
        assert_eq!(r.grid.visible_rows(), 12, "written rows are ordinary result rows");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn stale_result_cannot_be_written_or_replayed() {
        let (mut app, tab, id) = app_with_edit(ConnColor::None);
        app.rt.get_mut(&1).unwrap().session = Some(999);
        app.handle(Action::CommitEdits { tab, result: Some(id) });
        assert!(!committing(&app, tab, id));
        assert!(app.has_unsaved(tab, Some(id)));
        app.handle(Action::ResultCount { tab, result: id, goto_last: false });
        assert!(app.status.as_ref().unwrap().0.contains("другом сеансе"));
    }

    /// PostgreSQL connection for password tests: it never connects, the test injects events.
    fn pg(id: u64) -> ConnectionConfig {
        let mut c = ConnectionConfig::new(id, DriverKind::Postgres);
        c.name = format!("pg{id}");
        c
    }

    /// The connection is "in progress": as if `connect` already started session `session`.
    fn connecting(app: &mut App, id: ConnId, session: ConnId) {
        app.sessions.insert(session, (id, Route::Main));
        let rt = app.rt.entry(id).or_default();
        rt.session = Some(session);
        rt.status = ConnStatus::Connecting;
    }

    #[test]
    fn plaintext_passwords_move_to_the_secret_store() {
        let mut store = Store::default();
        let mut old = pg(1);
        old.password = "старый".into();
        old.save_password = true;
        store.connections = vec![old, pg(2)];
        let mut app = App::blank(&egui::Context::default(), store);
        let (msg, error) = app.migrate_passwords().unwrap();
        assert!(!error && msg.contains("1 подключения перенесён"), "{msg}");
        let c = app.store.conn(1).unwrap().clone();
        assert!(c.password.is_empty() && !c.secret_id.is_empty());
        assert_eq!(secrets::get(&c.secret_id).unwrap().as_deref(), Some("старый"));
        let json = serde_json::to_string(&app.store).unwrap();
        assert!(!json.contains("старый") && !json.contains("\"password\""), "{json}");
        assert!(app.migrate_passwords().is_none(), "nothing left to migrate the second time");
        // on connect the password comes from the keychain, without a prompt
        assert_eq!(app.connection_password(&c).as_deref(), Some("старый"));
        let other = app.store.conn(2).unwrap().clone();
        assert_eq!(app.connection_password(&other), None, "no password anywhere, so ask");
    }

    #[test]
    fn without_a_secret_store_old_plaintext_stays_and_new_passwords_live_only_for_the_session() {
        secrets::TEST_UNAVAILABLE.with(|u| u.set(true));
        let mut store = Store::default();
        let mut old = pg(1);
        old.password = "старый".into();
        old.save_password = true;
        store.connections.push(old);
        let mut app = App::blank(&egui::Context::default(), store);
        let (msg, error) = app.migrate_passwords().unwrap();
        assert!(error && msg.contains("открытым текстом"), "{msg}");
        assert_eq!(app.store.conn(1).unwrap().password, "старый", "we do not touch the file");
        assert!(!ConnectionConfig::new(2, DriverKind::Postgres).save_password, "the checkbox is off by default");
        // the connection was edited: the checkbox is off, the password is only for this run
        let mut cfg = app.store.conn(1).unwrap().clone();
        cfg.save_password = false;
        cfg.password = "новый".into();
        app.on_dialog_result(DialogResult::Save(cfg, None));
        let c = app.store.conn(1).unwrap();
        assert!(c.password.is_empty() && c.secret_id.is_empty());
        assert_eq!(app.rt.get(&1).unwrap().session_password.as_deref(), Some("новый"));
        secrets::TEST_UNAVAILABLE.with(|u| u.set(false));
    }

    #[test]
    fn dialog_keeps_the_password_in_the_store_and_forgets_it_when_unchecked() {
        let mut app = App::blank(&egui::Context::default(), Store::default());
        let mut cfg = pg(1);
        cfg.password = "секрет".into();
        cfg.save_password = true;
        app.on_dialog_result(DialogResult::Save(cfg, None));
        let c = app.store.conn(1).unwrap().clone();
        assert!(c.password.is_empty(), "the password is not in the settings");
        let sid = c.secret_id.clone();
        assert_eq!(secrets::get(&sid).unwrap().as_deref(), Some("секрет"));
        // in a new run the dialog shows the keychain password
        app.rt.clear();
        app.handle(Action::EditConnection(1));
        assert_eq!(app.conn_dialog.as_ref().unwrap().cfg.password, "секрет");
        // the checkbox was cleared, so the keychain entry is deleted
        let mut cfg = c.clone();
        cfg.save_password = false;
        app.on_dialog_result(DialogResult::Save(cfg, None));
        assert!(app.store.conn(1).unwrap().secret_id.is_empty());
        assert_eq!(secrets::get(&sid).unwrap(), None);
        assert_eq!(app.rt.get(&1).unwrap().session_password, None, "no password set and not saved, so ask on connect");
    }

    #[test]
    fn password_from_the_prompt_is_saved_only_after_a_successful_login() {
        let store = Store { connections: vec![pg(1), pg(2)], ..Default::default() };
        let mut app = App::blank(&egui::Context::default(), store);
        for (id, session) in [(1, 71), (2, 72)] {
            connecting(&mut app, id, session);
            let rt = app.rt.get_mut(&id).unwrap();
            rt.session_password = Some(format!("из окна {id}"));
            rt.remember_password = true;
        }
        app.events_tx.send(Event::ConnectFailed { conn: 71, error: "неверный пароль".into() }).unwrap();
        app.events_tx.send(Event::Connected { conn: 72, version: "test".into(), default_schema: None, canceller: Canceller::new(|| {}) }).unwrap();
        app.poll_events();
        assert!(app.store.conn(1).unwrap().secret_id.is_empty(), "failed login, so we do not save");
        assert!(!app.rt.get(&1).unwrap().remember_password);
        let sid = app.store.conn(2).unwrap().secret_id.clone();
        assert_eq!(secrets::get(&sid).unwrap().as_deref(), Some("из окна 2"));
        assert!(!app.rt.get(&2).unwrap().remember_password);
    }

    /// Regression: startup password migration saved settings before scripts reached tabs,
    /// and wrote an empty script list to the config.
    #[test]
    fn saving_during_startup_keeps_the_scripts_from_the_config() {
        let mut old = pg(1);
        old.password = "старый".into();
        old.save_password = true;
        let script = SavedScript { title: "мой скрипт".into(), conn_id: Some(1), text: "select 1".into() };
        let store = Store { connections: vec![old], scripts: vec![script], ..Default::default() };
        // a settings write before scripts are spread across tabs
        let mut app = App::blank(&egui::Context::default(), store.clone());
        assert!(app.migrate_passwords().is_some());
        assert_eq!(app.store.scripts.len(), 1, "the only copy of scripts was not overwritten");
        // startup order: tabs first, then anything that may save settings
        let mut app = App::blank(&egui::Context::default(), store);
        app.restore_scripts();
        assert!(app.migrate_passwords().is_some());
        assert_eq!(app.store.scripts.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(), ["мой скрипт"]);
        assert_eq!(app.persisted_scripts().1.len(), 1);
    }

    /// MariaDB is recognized by version on connect and remembered; the settings write
    /// does not lose scripts, and a stale connection copy in the dialog does not reset the flag.
    #[test]
    fn mariadb_is_remembered_on_connect_without_losing_scripts() {
        let mut maria = ConnectionConfig::new(1, DriverKind::MySql);
        maria.name = "local_mariadb".into();
        let script = SavedScript { title: "мой скрипт".into(), conn_id: Some(1), text: "select 1".into() };
        let store = Store { connections: vec![maria], scripts: vec![script], ..Default::default() };
        let mut app = App::blank(&egui::Context::default(), store);
        app.restore_scripts();
        // the dialog was opened before connecting: its copy has no flag yet
        let stale = app.store.conn(1).unwrap().clone();
        let connected = |app: &mut App, session: ConnId, version: &str| {
            connecting(app, 1, session);
            app.events_tx
                .send(Event::Connected { conn: session, version: version.into(), default_schema: None, canceller: Canceller::new(|| {}) })
                .unwrap();
            app.poll_events();
        };
        connected(&mut app, 71, "MariaDB 11.8.2-MariaDB-ubu2404");
        assert!(app.store.conn(1).unwrap().mariadb);
        assert_eq!(crate::ui::db_badge::DbBadge::of(app.store.conn(1).unwrap()), crate::ui::db_badge::DbBadge::MariaDb);
        assert_eq!(app.store.scripts.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(), ["мой скрипт"], "scripts are still there");
        app.on_dialog_result(DialogResult::Save(stale, None));
        assert!(app.store.conn(1).unwrap().mariadb, "the dialog with an old copy did not reset the flag");
        // the same address now runs MySQL, so the flag is cleared
        connected(&mut app, 72, "MySQL 8.0.36");
        assert!(!app.store.conn(1).unwrap().mariadb);
    }

    /// Scripts folder for the test; removed at the end.
    struct ScriptsDir(PathBuf);

    impl ScriptsDir {
        fn new(name: &str) -> Self {
            let d = std::env::temp_dir().join(format!("rowjoin-app-scripts-{name}-{}", std::process::id()));
            std::fs::remove_dir_all(&d).ok();
            std::fs::create_dir_all(&d).unwrap();
            Self(d)
        }
    }

    impl Drop for ScriptsDir {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    fn app_with_scripts(store: Store, dir: &ScriptsDir) -> App {
        let mut app = App::blank(&egui::Context::default(), store);
        app.scripts_dir = Some(dir.0.clone());
        app.restore_scripts();
        app
    }

    fn sql_tab(app: &mut App, i: usize) -> &mut SqlTab {
        match &mut app.tabs[i].kind {
            TabKind::Sql(s) => s,
            _ => panic!("tab {i} is not a script"),
        }
    }

    #[test]
    fn new_script_is_saved_to_its_own_file() {
        let dir = ScriptsDir::new("new");
        std::fs::write(dir.0.join("Скрипт-1.sql"), "чужой").unwrap();
        let mut app = app_with_scripts(Store::default(), &dir);
        app.handle(Action::NewSqlTab(None, String::new()));
        assert_eq!(sql_tab(&mut app, 0).title, "Скрипт-2", "the number whose file already exists is skipped");
        let path = sql_tab(&mut app, 0).file.clone().unwrap();
        app.save_store();
        assert!(!path.exists() && app.store.open_scripts.is_empty(), "an empty script creates no file");
        sql_tab(&mut app, 0).text = "select 1;".into();
        app.save_store();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "select 1;");
        assert_eq!(app.store.open_scripts, [OpenScript { file: "Скрипт-2.sql".into(), conn_id: None, schema: None }]);
        assert!(app.store.scripts.is_empty(), "there are no script texts in the config");
        assert_eq!(std::fs::read_to_string(dir.0.join("Скрипт-1.sql")).unwrap(), "чужой");
    }

    #[test]
    fn scripts_from_an_old_config_move_to_files_and_reopen_from_them() {
        let dir = ScriptsDir::new("migrate");
        let scripts = vec![
            SavedScript { title: "отчёт".into(), conn_id: None, text: "select 1;".into() },
            SavedScript { title: "отчёт".into(), conn_id: None, text: "select 2;".into() },
            SavedScript { title: "пустой".into(), conn_id: None, text: String::new() },
        ];
        let app = app_with_scripts(Store { scripts, ..Default::default() }, &dir);
        assert_eq!(std::fs::read_to_string(dir.0.join("отчёт.sql")).unwrap(), "select 1;");
        assert_eq!(std::fs::read_to_string(dir.0.join("отчёт (2).sql")).unwrap(), "select 2;");
        assert!(!dir.0.join("пустой.sql").exists());
        assert_eq!(app.tabs.iter().map(|t| t.title()).collect::<Vec<_>>(), ["отчёт", "отчёт (2)", "пустой"]);
        assert!(app.store.scripts.is_empty(), "after migrating texts the config has none");
        assert_eq!(app.store.open_scripts.len(), 2);
        let (msg, error) = last_toast(&app);
        assert!(!error && msg.contains("2 скрипта перенесены"), "{msg}");
        // next launch: tabs open from files
        let mut again = app_with_scripts(Store { open_scripts: app.store.open_scripts.clone(), ..Default::default() }, &dir);
        assert_eq!(again.tabs.len(), 2);
        assert_eq!(sql_tab(&mut again, 1).text, "select 2;");
    }

    #[test]
    fn if_script_files_cannot_be_written_the_scripts_stay_in_the_config() {
        let dir = ScriptsDir::new("blocked");
        // a file sits where the scripts folder should be: nothing can be created in it
        let blocked = dir.0.join("не папка");
        std::fs::write(&blocked, "").unwrap();
        let script = SavedScript { title: "важный".into(), conn_id: None, text: "select 42;".into() };
        let mut app = App::blank(&egui::Context::default(), Store { scripts: vec![script], ..Default::default() });
        app.scripts_dir = Some(blocked);
        app.restore_scripts();
        assert!(last_toast(&app).1, "the error is shown");
        app.save_store();
        assert_eq!(app.store.scripts.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(), ["select 42;"], "the text stayed in the config");
    }

    #[test]
    fn missing_script_files_are_reported_and_skipped() {
        let dir = ScriptsDir::new("missing");
        std::fs::write(dir.0.join("есть.sql"), "select 1;").unwrap();
        let open_scripts = vec![
            OpenScript { file: "есть.sql".into(), conn_id: None, schema: None },
            OpenScript { file: "нет.sql".into(), conn_id: None, schema: None },
        ];
        let app = app_with_scripts(Store { open_scripts, ..Default::default() }, &dir);
        assert_eq!(app.tabs.len(), 1);
        let (msg, error) = last_toast(&app);
        assert!(error && msg.contains("нет.sql"), "{msg}");
    }

    #[test]
    fn the_script_worked_on_last_is_active_after_restart() {
        let dir = ScriptsDir::new("active");
        for f in ["а.sql", "б.sql", "в.sql"] {
            std::fs::write(dir.0.join(f), "select 1;").unwrap();
        }
        let open = |f: &str| OpenScript { file: f.into(), conn_id: None, schema: None };
        let mut app = app_with_scripts(Store { open_scripts: vec![open("а.sql"), open("б.sql"), open("в.sql")], ..Default::default() }, &dir);
        assert_eq!(app.active_tab, 0, "no active script in the old config, so the first tab");
        // switched to the second script and closed the window at once
        app.active_tab = 1;
        app.save_on_exit();
        assert_eq!(app.store.active_script, Some(1));
        let again = app_with_scripts(app.store.clone(), &dir);
        assert_eq!(again.tabs[again.active_tab].title(), "б");
        // a table is last, so the script opened before it is remembered
        app.handle(Action::OpenTable { conn: 7, schema: "main".into(), table: "t".into(), kind: TableKind::Table, view: TableView::Ddl });
        assert!(matches!(app.tabs[app.active_tab].kind, TabKind::Table(_)));
        app.save_on_exit();
        app.save_store(); // settings are also written for other reasons (theme, connections)
        assert_eq!(app.store.active_script, Some(1));
        // the active script's file is gone, so the first tab is active, not the one that shifted into its place
        std::fs::remove_file(dir.0.join("б.sql")).unwrap();
        let after = app_with_scripts(app.store.clone(), &dir);
        assert_eq!(after.tabs.iter().map(|t| t.title()).collect::<Vec<_>>(), ["а", "в"]);
        assert_eq!(after.active_tab, 0);
    }

    #[test]
    fn moving_a_tab_keeps_the_active_one_and_marks_scripts_dirty() {
        let mut app = App::blank(&egui::Context::default(), Store::default());
        let a = app.add_tab(None, TabKind::Sql(SqlTab::new("а".into(), String::new())));
        let b = app.add_tab(None, TabKind::Sql(SqlTab::new("б".into(), String::new())));
        let c = app.add_tab(None, TabKind::Sql(SqlTab::new("в".into(), String::new())));
        let d = app.add_tab(None, TabKind::Sql(SqlTab::new("г".into(), String::new())));
        app.active_tab = 1; // the second tab is active
        let titles = |app: &App| app.tabs.iter().map(|t| t.title()).collect::<Vec<_>>();
        let active = |app: &App| app.tabs[app.active_tab].id;

        // forward: the fourth tab moves before the first
        app.scripts_dirty = None;
        app.move_tab(d, Some(a));
        assert_eq!(titles(&app), ["г", "а", "б", "в"], "the tab moved before the first one");
        assert_eq!(active(&app), b, "the active tab is the same");
        assert!(app.scripts_dirty.is_some(), "reordering marks scripts dirty, so the new order reaches the config");

        // backward, to the end
        app.scripts_dirty = None;
        app.move_tab(d, None);
        assert_eq!(titles(&app), ["а", "б", "в", "г"], "`None` puts the tab at the end");
        assert_eq!(active(&app), b, "the active tab is the same");
        assert!(app.scripts_dirty.is_some(), "reordering marks scripts dirty");

        // own place: a tab before the one after it, the last to the end
        app.scripts_dirty = None;
        app.move_tab(a, Some(b));
        app.move_tab(c, Some(d));
        app.move_tab(d, None);
        assert_eq!(titles(&app), ["а", "б", "в", "г"], "dropping in its own place does not change the order");
        assert!(app.scripts_dirty.is_none(), "dropping in its own place does not mark scripts dirty");

        // meaningless reorders change nothing
        app.move_tab(a, Some(a));
        app.move_tab(9999, Some(a));
        app.move_tab(a, Some(9999));
        assert_eq!(titles(&app), ["а", "б", "в", "г"], "nonexistent tabs neither change the order nor move to the end");
        assert!(app.scripts_dirty.is_none(), "nonexistent tabs do not mark scripts dirty");

        // move the active tab itself: it stays active
        app.move_tab(b, Some(d));
        assert_eq!(titles(&app), ["а", "в", "б", "г"], "the active tab moved forward");
        assert_eq!(active(&app), b, "the same tab is still active");
        assert!(app.scripts_dirty.is_some(), "reordering marks scripts dirty");
        app.move_tab(b, None);
        assert_eq!(titles(&app), ["а", "в", "г", "б"], "the active tab moved to the end");
        assert_eq!(active(&app), b, "the same tab is still active");
    }

    #[test]
    fn moved_scripts_reopen_in_the_new_order() {
        let dir = ScriptsDir::new("move");
        for f in ["а.sql", "б.sql", "в.sql"] {
            std::fs::write(dir.0.join(f), "select 1;").unwrap();
        }
        let open = |f: &str| OpenScript { file: f.into(), conn_id: None, schema: None };
        let mut app = app_with_scripts(Store { open_scripts: vec![open("а.sql"), open("б.sql"), open("в.sql")], ..Default::default() }, &dir);
        app.active_tab = 1; // the second tab is active
        let a = app.tabs[0].id;
        let v = app.tabs[2].id;
        // the third tab moves before the first: the order becomes third, first, second
        app.handle(Action::MoveTab { tab: v, before: Some(a) });
        assert_eq!(app.tabs.iter().map(|t| t.title()).collect::<Vec<_>>(), ["в", "а", "б"], "tabs reordered");
        assert_eq!(app.tabs[app.active_tab].title(), "б", "the active tab is the same");
        app.save_on_exit();
        let files: Vec<_> = app.store.open_scripts.iter().map(|s| s.file.as_str()).collect();
        assert_eq!(files, ["в.sql", "а.sql", "б.sql"], "scripts in the new order");
        assert_eq!(app.store.active_script, Some(2), "the active script is the same but under a new number");
        // next launch: tabs open in the new order and with the same active one
        let again = app_with_scripts(app.store.clone(), &dir);
        assert_eq!(again.tabs.iter().map(|t| t.title()).collect::<Vec<_>>(), ["в", "а", "б"], "tabs opened in the new order");
        assert_eq!(again.tabs[again.active_tab].title(), "б", "the active tab is the same after restart");
    }

    #[test]
    fn rename_moves_the_file_and_never_overwrites_another() {
        let dir = ScriptsDir::new("rename");
        std::fs::write(dir.0.join("занято.sql"), "чужой").unwrap();
        let mut app = app_with_scripts(Store::default(), &dir);
        app.handle(Action::NewSqlTab(None, "select 1;".into()));
        app.save_store();
        let tab = app.tabs[0].id;
        let old = sql_tab(&mut app, 0).file.clone().unwrap();
        app.handle(Action::ApplyRename(tab, "отчёт".into()));
        assert_eq!(sql_tab(&mut app, 0).title, "отчёт");
        assert!(!old.exists());
        assert_eq!(std::fs::read_to_string(dir.0.join("отчёт.sql")).unwrap(), "select 1;");
        app.handle(Action::ApplyRename(tab, "занято".into()));
        assert_eq!(sql_tab(&mut app, 0).title, "отчёт", "the name is taken, so we do not rename");
        assert!(app.status.as_ref().unwrap().0.contains("занято.sql"));
        assert_eq!(std::fs::read_to_string(dir.0.join("занято.sql")).unwrap(), "чужой");
    }

    #[test]
    fn closing_a_tab_saves_pending_text_and_keeps_the_file() {
        let dir = ScriptsDir::new("close");
        let mut app = app_with_scripts(Store::default(), &dir);
        app.handle(Action::NewSqlTab(None, String::new()));
        sql_tab(&mut app, 0).text = "select 'не потерять';".into();
        let path = sql_tab(&mut app, 0).file.clone().unwrap();
        let tab = app.tabs[0].id;
        app.handle(Action::CloseTab(tab));
        assert!(app.tabs.is_empty());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "select 'не потерять';");
        // open again: the same tab with the same file, no duplicate the second time
        app.handle(Action::OpenScriptFile(None, path.clone()));
        app.handle(Action::OpenScriptFile(None, path));
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(sql_tab(&mut app, 0).text, "select 'не потерять';");
    }

    #[test]
    fn deleting_a_connection_deletes_its_password() {
        let mut app = App::blank(&egui::Context::default(), Store::default());
        let mut cfg = pg(1);
        cfg.password = "секрет".into();
        cfg.save_password = true;
        app.on_dialog_result(DialogResult::Save(cfg, None));
        let sid = app.store.conn(1).unwrap().secret_id.clone();
        assert!(secrets::get(&sid).unwrap().is_some());
        app.confirm_delete(1);
        assert_eq!(secrets::get(&sid).unwrap(), None);
    }

    #[test]
    fn duplicate_is_a_new_connection_next_to_the_original_with_its_own_password_entry() {
        let mut app = App::blank(&egui::Context::default(), Store::default());
        let mut cfg = pg(1);
        cfg.password = "секрет".into();
        cfg.save_password = true;
        cfg.database = "shop".into();
        cfg.color = ConnColor::Red;
        app.on_dialog_result(DialogResult::Save(cfg, None));
        app.on_dialog_result(DialogResult::Save(pg(2), None));
        let src_sid = app.store.conn(1).unwrap().secret_id.clone();
        // as in a new run: the password comes from the keychain
        app.rt.clear();

        // cancel creates nothing
        app.handle(Action::DuplicateConnection(1));
        app.on_dialog_result(DialogResult::Cancel);
        assert_eq!(app.store.connections.len(), 2);

        app.handle(Action::DuplicateConnection(1));
        let d = app.conn_dialog.as_ref().unwrap();
        assert!(d.is_new);
        let copy = d.cfg.clone();
        assert!(copy.id != 1 && copy.id != 2, "new id: {}", copy.id);
        assert_eq!(copy.name, t!("conn-copy-name", name = "pg1"));
        assert_eq!((copy.database.as_str(), copy.password.as_str()), ("shop", "секрет"));
        assert!(copy.color == ConnColor::Red && copy.save_password);
        assert!(copy.secret_id.is_empty(), "the copy gets its own keychain entry");
        app.on_dialog_result(DialogResult::Save(copy.clone(), None));

        let ids: Vec<_> = app.store.connections.iter().map(|c| c.id).collect();
        assert_eq!(ids, [1, copy.id, 2], "the copy right after the source");
        let sid = app.store.conn(copy.id).unwrap().secret_id.clone();
        assert!(!sid.is_empty() && sid != src_sid);
        assert_eq!(secrets::get(&sid).unwrap().as_deref(), Some("секрет"));

        // the next copy gets a free name
        app.handle(Action::DuplicateConnection(1));
        assert_eq!(app.conn_dialog.as_ref().unwrap().cfg.name, t!("conn-copy-name-n", name = "pg1", n = 2_u32));
        app.on_dialog_result(DialogResult::Cancel);

        // deleting the copy does not touch the source password
        app.confirm_delete(copy.id);
        assert_eq!(secrets::get(&sid).unwrap(), None);
        assert_eq!(secrets::get(&src_sid).unwrap().as_deref(), Some("секрет"));
    }

    // ---------- sessions, transactions, SSH and SSL ----------

    /// SQLite file with table t(v) = 1 and an app with session mode `mode`.
    fn app_with_sessions(name: &str, mode: SessionMode, tx: TxMode) -> (App, PathBuf) {
        let dir = std::env::temp_dir().join(format!("rowjoin-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("s.db");
        std::fs::remove_file(&db).ok();
        rusqlite::Connection::open(&db).unwrap().execute_batch("create table t(v integer); insert into t values (1)").unwrap();
        let mut cfg = ConnectionConfig::sqlite(1, &db.display().to_string());
        cfg.options.sessions = mode;
        cfg.options.tx = tx;
        let app = App::blank(&egui::Context::default(), Store { connections: vec![cfg], ..Default::default() });
        (app, dir)
    }

    /// Console text and running the whole script, as with Alt+X.
    fn run_script_text(app: &mut App, tab: TabId, text: &str) {
        if let Some(TabKind::Sql(s)) = app.tab_mut(tab).map(|t| &mut t.kind) {
            s.text = text.into();
        }
        let run = crate::ui::editor::pick_statements(text, Dialect::Sqlite, None, true);
        app.handle(Action::RunSql(tab, run));
    }

    #[test]
    fn console_asks_params_confirms_unguarded_writes_and_marks_errors() {
        let (mut app, dir) = app_with_books("params");
        let tab = new_console(&mut app);
        let text = "select title from books where id = :id";
        run_script_text(&mut app, tab, text);
        let pp = app.params_prompt.as_mut().expect("asks for :id");
        assert_eq!(pp.names, [":id"]);
        pp.values[0] = "7".into();
        app.submit_params();
        wait_console(&mut app, tab);
        let s = console_tab(&app, tab);
        assert_eq!(s.error, None);
        assert_eq!(s.results.last().and_then(|r| r.rs.rows.first()).and_then(|r| r[0].clone()), Some("Книга 7".into()));
        assert_eq!(app.history.entries.last().map(|e| e.sql.as_str()), Some(text), "history keeps the query with the parameter, not the value");
        assert_eq!(app.param_values.get(":id").map(String::as_str), Some("7"), "the value is suggested next time");

        // DELETE without WHERE: confirmation first
        run_script_text(&mut app, tab, "delete from books");
        assert!(app.unsafe_confirm.is_some());
        assert!(console_tab(&app, tab).running.is_none(), "does not run without confirmation");
        app.unsafe_confirm = None;
        assert_eq!(run_in(&mut app, tab, "select count(*) from books"), Ok(Some("25".into())));

        // error position: SQLite names the table, so mark it in the script's second query
        let text = "select 1;\nselect * from nope";
        run_script_text(&mut app, tab, text);
        wait_console(&mut app, tab);
        let mark = console_tab(&app, tab).error_mark.clone().expect("error position found");
        assert_eq!(mark.pos, text.find("nope").unwrap());
        std::fs::remove_dir_all(dir).ok();
    }

    fn new_console(app: &mut App) -> TabId {
        app.handle(Action::NewSqlTab(Some(1), String::new()));
        app.tabs.last().unwrap().id
    }

    fn console_tab(app: &App, tab: TabId) -> &SqlTab {
        match &app.tabs.iter().find(|t| t.id == tab).unwrap().kind {
            TabKind::Sql(s) => s,
            _ => panic!("not a console"),
        }
    }

    fn wait_console(app: &mut App, tab: TabId) {
        let start = Instant::now();
        while console_tab(app, tab).running.is_some() {
            app.poll_events();
            assert!(start.elapsed() < Duration::from_secs(20), "the console did not get a response");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Run a query in the console: the first cell of the last result or an error.
    fn run_in(app: &mut App, tab: TabId, sql: &str) -> Result<Option<String>, String> {
        app.handle(Action::RunSql(
            tab,
            RunRequest { statements: vec![sql.into()], titles: vec![None], params_done: true, confirmed: true, ..Default::default() },
        ));
        wait_console(app, tab);
        let s = console_tab(app, tab);
        match &s.error {
            Some(e) => Err(e.clone()),
            None => Ok(s.results.last().and_then(|r| r.rs.rows.first()).and_then(|r| r[0].clone())),
        }
    }

    fn result_session(app: &App, tab: TabId) -> Option<ConnId> {
        console_tab(app, tab).results.last()?.session
    }

    #[test]
    fn dedicated_sessions_keep_console_transactions_apart() {
        let (mut app, dir) = app_with_sessions("dedicated", SessionMode::Dedicated, TxMode::Manual);
        let (a, b) = (new_console(&mut app), new_console(&mut app));
        assert_eq!(run_in(&mut app, a, "insert into t values (2)"), Ok(None));
        assert!(app.console_in_tx(a) && !app.console_in_tx(b));
        // the second console is in its own session: it does not see the uncommitted row
        assert_eq!(run_in(&mut app, b, "select count(*) from t"), Ok(Some("1".into())));
        let rt = &app.rt[&1];
        let (sa, sb) = (rt.side[&Route::Console(a)].session, rt.side[&Route::Console(b)].session);
        assert_ne!(sa, sb);
        assert!(rt.session.is_some_and(|m| m != sa && m != sb), "consoles are not in the main session");
        // the result remembers the session it came from: paging and edits go there too
        assert_eq!(result_session(&app, b), Some(sb));
        assert!(app.fresh_data(b, console_tab(&app, b).results.last().map(|r| r.id)));
        // closing a console with an open transaction only after confirmation
        app.handle(Action::CloseTab(a));
        assert_eq!(app.close_confirm, Some(CloseRequest::Tab(a)));
        assert!(app.any_unsaved_edits());
        app.close_confirm = None;
        // the second console's read transaction holds the file, so roll it back first
        app.handle(Action::EndTransaction { tab: b, panel: TxPanel::Console, commit: false });
        wait_console(&mut app, b);
        app.handle(Action::EndTransaction { tab: a, panel: TxPanel::Console, commit: true });
        wait_console(&mut app, a);
        assert!(!app.console_in_tx(a) && !app.console_in_tx(b));
        assert_eq!(run_in(&mut app, b, "select count(*) from t"), Ok(Some("2".into())));
        // a closed console also closes its session
        app.handle(Action::CloseTab(a));
        assert!(app.close_confirm.is_none());
        assert!(!app.rt[&1].side.contains_key(&Route::Console(a)));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn console_plan_keeps_the_previous_one_for_comparison() {
        let (mut app, dir) = app_with_books("plan");
        let tab = new_console(&mut app);
        let explain = |app: &mut App, sql: &str| {
            let run = RunRequest {
                statements: vec![sql.into()],
                titles: vec![None],
                offsets: vec![0],
                start: Some(0),
                explain: Some(true),
                ..Default::default()
            };
            app.handle(Action::RunSql(tab, run));
            wait_console(app, tab);
        };
        // nothing is written just to build a plan, and we do not ask again as before DELETE without WHERE
        explain(&mut app, "delete from books where price > 0");
        assert!(app.unsafe_confirm.is_none());
        let s = console_tab(&app, tab);
        assert!(s.show_plan && s.plan.error.is_none(), "{:?}", s.plan.error);
        assert!(s.plan.current.as_ref().is_some_and(|p| !p.nodes.is_empty()));
        assert!(s.plan.analyze, "the with-execution mode is checked on the plan tab");
        assert_eq!(run_in(&mut app, tab, "select count(*) from books"), Ok(Some("25".into())));
        assert!(!console_tab(&app, tab).show_plan, "an ordinary run shows the result");

        explain(&mut app, "EXPLAIN QUERY PLAN select * from books where code = 'X';");
        let s = console_tab(&app, tab);
        assert!(s.show_plan);
        let plan = s.plan.current.as_ref().unwrap();
        assert_eq!(plan.sql, "select * from books where code = 'X'");
        assert!(plan.stats_of(&plan.nodes[0]).is_some_and(|t| t.rows == Some(25.0)), "{:?}", plan.tables);
        assert!(s.plan.previous.as_ref().is_some_and(|p| p.sql.starts_with("delete")));
        assert!(s.log.last().is_some_and(|l| l.ok));

        // the error is on the plan tab, the previous plan stays for comparison
        explain(&mut app, "select * from nowhere");
        let s = console_tab(&app, tab);
        assert!(s.plan.error.as_deref().is_some_and(|e| e.contains("nowhere")), "{:?}", s.plan.error);
        assert!(s.plan.current.is_some());
        assert!(!s.log.last().unwrap().ok);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn open_transaction_warns_under_a_command_that_cannot_run_in_one() {
        let (mut app, dir) = app_with_books("plan-tx");
        let tab = new_console(&mut app);
        let raw = r#"[{"Plan": {"Node Type": "Seq Scan", "Relation Name": "books", "Total Cost": 10, "Plan Rows": 25}}]"#;
        let mut plan = crate::explain::parse_pg(raw, false).unwrap();
        plan.tips.push(crate::explain::Tip {
            level: crate::explain::Level::Warning,
            node: Some(0),
            text: "Индекс поможет".into(),
            fix: Some("CREATE INDEX CONCURRENTLY books_code_idx ON books (code);".into()),
            weight: 1.0,
        });
        let warning = t!("plan-tip-open-tx");
        let mut t = 0.0;
        let mut painted = |app: &mut App| {
            let i = app.tabs.iter().position(|x| x.id == tab).unwrap();
            let s = sql_tab(app, i);
            s.plan.current = Some(Box::new(plan.clone()));
            s.show_plan = true;
            let mut seen = false;
            for _ in 0..3 {
                seen |= tabs_frame(app, &mut t, vec![]).contains(&warning);
            }
            seen
        };
        assert!(!painted(&mut app), "no transaction, so CONCURRENTLY runs");
        assert!(run_in(&mut app, tab, "begin").is_ok());
        assert!(app.console_in_tx(tab));
        assert!(painted(&mut app), "an open transaction blocks CONCURRENTLY");
        assert!(run_in(&mut app, tab, "rollback").is_ok());
        assert!(!painted(&mut app));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn single_and_introspection_modes_route_requests() {
        let (mut app, dir) = app_with_sessions("single", SessionMode::Single, TxMode::Auto);
        let tab = new_console(&mut app);
        assert_eq!(run_in(&mut app, tab, "select v from t"), Ok(Some("1".into())));
        assert!(app.rt[&1].side.is_empty());
        assert_eq!(result_session(&app, tab), app.rt[&1].session);
        assert!(!app.console_in_tx(tab), "autocommit, so no transaction");
        std::fs::remove_dir_all(dir).ok();

        let (mut app, dir) = app_with_sessions("introspection", SessionMode::Introspection, TxMode::Auto);
        let tab = new_console(&mut app);
        assert_eq!(run_in(&mut app, tab, "select v from t"), Ok(Some("1".into())));
        assert!(app.rt[&1].side.is_empty(), "the console is in the main session");
        app.handle(Action::LoadSchemas(1));
        let start = Instant::now();
        while !matches!(app.rt[&1].schemas, Loadable::Loaded(_)) {
            app.poll_events();
            assert!(start.elapsed() < Duration::from_secs(20), "schemas not read");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(app.rt[&1].side.contains_key(&Route::Meta), "schema reading is in a separate session");
        assert_eq!(result_session(&app, tab), app.rt[&1].session);
        // disconnecting closes all sessions
        app.handle(Action::Disconnect(1));
        assert!(app.rt[&1].side.is_empty());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn manual_transaction_in_a_single_session_and_read_only_editing() {
        let (mut app, dir) = app_with_sessions("manual-single", SessionMode::Single, TxMode::Manual);
        let tab = new_console(&mut app);
        assert_eq!(run_in(&mut app, tab, "delete from t"), Ok(None));
        assert!(app.console_in_tx(tab));
        let state = app.console_state(tab).unwrap();
        assert!(state.tx == TxMode::Manual && state.in_tx && state.connected);
        assert_eq!(state.switch, SchemaSwitch::Disable, "SQLite has no schema choice");
        app.handle(Action::EndTransaction { tab, panel: TxPanel::Console, commit: false });
        wait_console(&mut app, tab);
        assert!(!app.console_in_tx(tab));
        assert_eq!(run_in(&mut app, tab, "select count(*) from t"), Ok(Some("1".into())), "the deletion rolled back");
        assert!(console_tab(&app, tab).log.iter().any(|l| l.text == "ROLLBACK"));
        std::fs::remove_dir_all(dir).ok();

        let (mut app, dir) = app_with_sessions("read-only", SessionMode::Single, TxMode::Auto);
        app.store.connections[0].options.read_only = true;
        let tab = new_console(&mut app);
        assert!(run_in(&mut app, tab, "insert into t values (5)").is_err());
        assert_eq!(run_in(&mut app, tab, "select v from t"), Ok(Some("1".into())));
        match &console_tab(&app, tab).results[0].edit {
            Loadable::Failed(e) => assert_eq!(e, &t!("edit-read-only")),
            _ => panic!("a read-only connection result must not be editable"),
        }
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn console_tx_mode_is_per_tab_and_never_ends_an_open_transaction() {
        let (mut app, dir) = app_with_sessions("tx-mode", SessionMode::Dedicated, TxMode::Auto);
        let (a, b) = (new_console(&mut app), new_console(&mut app));
        assert_eq!(app.console_state(a).unwrap().tx, TxMode::Auto, "connection mode by default");
        app.handle(Action::SetTxMode { tab: a, panel: TxPanel::Console, mode: TxMode::Manual });
        assert_eq!(app.console_state(a).unwrap().tx, TxMode::Manual);
        assert_eq!(app.console_state(b).unwrap().tx, TxMode::Auto, "another console has its own mode");
        assert_eq!(console_tab(&app, a).result_tx, None, "the edit mode in results is separate");
        assert_eq!(run_in(&mut app, a, "insert into t values (2)"), Ok(None));
        assert!(app.console_in_tx(a), "manual commit: the insert waits for \"Commit\"");
        assert_eq!(run_in(&mut app, b, "select count(*) from t"), Ok(Some("1".into())), "another session does not see it");
        // switching to autocommit does not finish an open transaction: the user decides
        app.handle(Action::SetTxMode { tab: a, panel: TxPanel::Console, mode: TxMode::Auto });
        assert!(app.console_in_tx(a));
        assert_eq!(app.status, Some((t!("tx-still-open"), false)));
        app.handle(Action::EndTransaction { tab: a, panel: TxPanel::Console, commit: true });
        wait_console(&mut app, a);
        assert!(!app.console_in_tx(a));
        assert_eq!(run_in(&mut app, a, "insert into t values (3)"), Ok(None));
        assert!(!app.console_in_tx(a), "autocommit: the insert is committed immediately");
        assert_eq!(run_in(&mut app, b, "select count(*) from t"), Ok(Some("3".into())));
        // another connection: its settings' mode again
        app.handle(Action::SetTxMode { tab: a, panel: TxPanel::Console, mode: TxMode::Manual });
        app.handle(Action::SetTxMode { tab: a, panel: TxPanel::Data(None), mode: TxMode::Manual });
        app.handle(Action::ConsoleConnChanged(a, Some(1)));
        assert_eq!((console_tab(&app, a).tx, console_tab(&app, a).result_tx), (None, None));
        std::fs::remove_dir_all(dir).ok();
    }

    /// books table tab with loaded data and columns.
    fn open_books_table(app: &mut App) -> TabId {
        app.handle(Action::OpenTable { conn: 1, schema: "main".into(), table: "books".into(), kind: TableKind::Table, view: TableView::Data });
        let tab = app.tabs.last().unwrap().id;
        wait_table(app, tab);
        tab
    }

    /// Wait until the table tab is idle and its data and columns are loaded.
    fn wait_table(app: &mut App, tab: TabId) {
        let start = Instant::now();
        loop {
            app.poll_events();
            if let Some(TabKind::Table(tt)) = app.tabs.iter().find(|t| t.id == tab).map(|t| &t.kind)
                && tt.running.is_none()
                && !tt.grid.is_committing()
                && matches!(tt.data, Loadable::Loaded(_))
                && matches!(tt.columns, Loadable::Loaded(_))
            {
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "the table tab did not get a response");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Edit a book title in row `row` of a table tab and write it (Ctrl+Enter). The edit target is built by
    /// the tab UI (tabs.rs), and anew after re-reading data; the same here.
    fn save_title(app: &mut App, tab: TabId, row: usize, title: &str) {
        if let Some(TabKind::Table(tt)) = app.tab_mut(tab).map(|t| &mut t.kind)
            && let (Loadable::Loaded(cols), Loadable::Loaded(rs)) = (&tt.columns, &tt.data)
        {
            if tt.edit.is_none() {
                let q = edit::parse_source(&rs.sql, Dialect::Sqlite).unwrap();
                tt.edit = Some(EditTarget::build(Dialect::Sqlite, &tt.schema, &q, &rs.columns, cols));
            }
            tt.grid.test_edit(rs, row, 1, Some(title.into()));
        }
        app.handle(Action::CommitEdits { tab, result: None });
        wait_table(app, tab);
    }

    fn grid_title(app: &App, tab: TabId, row: usize) -> Option<String> {
        match app.tabs.iter().find(|t| t.id == tab).map(|t| &t.kind) {
            Some(TabKind::Table(TableTab { data: Loadable::Loaded(rs), .. })) => rs.rows[row][1].clone(),
            _ => None,
        }
    }

    #[test]
    fn table_edits_in_manual_mode_wait_for_commit_or_rollback() {
        let (mut app, dir) = app_with_books("tx-table");
        let db = dir.join("books.db");
        let title = |id: i64| -> String {
            rusqlite::Connection::open(&db).unwrap().query_row("select title from books where id = ?1", [id], |r| r.get(0)).unwrap()
        };
        let tab = open_books_table(&mut app);
        assert_eq!(app.data_tx(tab, None), Some(DataTx { mode: TxMode::Auto, in_tx: false }), "connection mode by default");
        let mut t = 0.0;
        // the first frame builds the edit target, in the second the mode is already on the panel
        tabs_frame(&mut app, &mut t, vec![]);
        assert!(tabs_frame(&mut app, &mut t, vec![]).contains(&t!("tx-button-auto")), "the mode is visible on the table panel");

        app.handle(Action::SetTxMode { tab, panel: TxPanel::Data(None), mode: TxMode::Manual });
        save_title(&mut app, tab, 0, "Правка");
        assert_eq!(app.data_tx(tab, None), Some(DataTx { mode: TxMode::Manual, in_tx: true }));
        assert!(app.status.as_ref().is_some_and(|(m, e)| !e && m.contains(&t!("db-edits-in-open-tx"))), "{:?}", app.status);
        assert_eq!(grid_title(&app, tab, 0).as_deref(), Some("Правка"));
        assert_eq!(title(1), "Книга 1", "before committing, other sessions see the previous value");
        assert!(app.data_owns_open_tx(tab) && app.tab_has_unsaved_edits(tab));
        let texts = tabs_frame(&mut app, &mut t, vec![]);
        assert!(texts.contains(&t!("tx-button-manual")) && texts.contains(&t!("console-tx-open")), "{texts:?}");

        // "Commit" on the table panel
        app.handle(Action::EndTransaction { tab, panel: TxPanel::Data(None), commit: true });
        wait_table(&mut app, tab);
        assert_eq!(app.data_tx(tab, None).map(|d| d.in_tx), Some(false));
        assert!(!app.data_owns_open_tx(tab));
        assert_eq!(title(1), "Правка");

        // "Roll back": the edit is gone from both the database and the grid (data re-read)
        save_title(&mut app, tab, 1, "Откат");
        assert_eq!(grid_title(&app, tab, 1).as_deref(), Some("Откат"));
        app.handle(Action::EndTransaction { tab, panel: TxPanel::Data(None), commit: false });
        wait_table(&mut app, tab);
        wait_table(&mut app, tab);
        let start = Instant::now();
        while grid_title(&app, tab, 1).as_deref() != Some("Книга 2") {
            app.poll_events();
            assert!(start.elapsed() < Duration::from_secs(20), "the grid was not re-read after rollback");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(title(2), "Книга 2");
        assert!(!app.data_tx(tab, None).unwrap().in_tx);

        // closing a tab with an uncommitted edit only after confirmation; closing rolls the transaction back
        save_title(&mut app, tab, 2, "Брошено");
        app.handle(Action::CloseTab(tab));
        assert_eq!(app.close_confirm, Some(CloseRequest::Tab(tab)));
        app.close_confirm = None;
        app.close_tab(tab);
        let start = Instant::now();
        while app.rt[&1].in_tx {
            app.poll_events();
            assert!(start.elapsed() < Duration::from_secs(20), "the closed tab's transaction was not rolled back");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(title(3), "Книга 3");
        assert!(!app.any_unsaved_edits());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn auto_mode_commits_table_edits_and_a_console_transaction_is_not_the_tables() {
        let (mut app, dir) = app_with_books("tx-table-auto");
        let db = dir.join("books.db");
        let title = |id: i64| -> String {
            rusqlite::Connection::open(&db).unwrap().query_row("select title from books where id = ?1", [id], |r| r.get(0)).unwrap()
        };
        let tab = open_books_table(&mut app);
        save_title(&mut app, tab, 0, "Сразу");
        assert_eq!(title(1), "Сразу", "autocommit: written and committed");
        assert!(!app.data_tx(tab, None).unwrap().in_tx);
        // the console opened the transaction (same main session): table edits go into it via a savepoint,
        // but the transaction owner is not the table: closing it rolls back nothing
        let console = new_console(&mut app);
        assert_eq!(run_in(&mut app, console, "begin"), Ok(None));
        save_title(&mut app, tab, 1, "В чужой транзакции");
        assert!(app.data_tx(tab, None).unwrap().in_tx && !app.data_owns_open_tx(tab));
        app.handle(Action::CloseTab(tab));
        assert!(app.close_confirm.is_none(), "the console's transaction, not the table's");
        assert!(app.console_in_tx(console));
        app.handle(Action::EndTransaction { tab: console, panel: TxPanel::Console, commit: true });
        wait_console(&mut app, console);
        assert_eq!(title(2), "В чужой транзакции");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn console_schema_is_kept_per_tab_and_sent_only_in_automatic_mode() {
        let mut c = pg(1);
        c.options.switch_schema = SchemaSwitch::Automatic;
        let mut app = App::blank(&egui::Context::default(), Store { connections: vec![c], ..Default::default() });
        let tab = new_console(&mut app);
        app.handle(Action::SetConsoleSchema(tab, "sales".into()));
        assert_eq!(console_tab(&app, tab).schema.as_deref(), Some("sales"));
        let run = app.console_run(1, console_tab(&app, tab).schema.clone());
        assert_eq!(run.schema.as_deref(), Some("sales"));
        assert!(run.report_schema);
        app.store.connections[0].options.switch_schema = SchemaSwitch::Manual;
        assert_eq!(app.console_run(1, Some("sales".into())).schema, None, "manual, so we do not restore the schema");
        app.store.connections[0].options.switch_schema = SchemaSwitch::Disable;
        assert!(!app.console_run(1, None).report_schema);
        // another connection: the previous schema does not fit
        app.handle(Action::ConsoleConnChanged(tab, Some(1)));
        assert_eq!(console_tab(&app, tab).schema, None);
        // the console schema is saved together with the open script list
        let o: OpenScript = serde_json::from_str(r#"{"file":"a.sql","conn_id":1,"schema":"sales"}"#).unwrap();
        assert_eq!(o.schema.as_deref(), Some("sales"));
        let o: OpenScript = serde_json::from_str(r#"{"file":"a.sql"}"#).unwrap();
        assert_eq!(o.schema, None);
        assert!(!serde_json::to_string(&o).unwrap().contains("schema"));
    }

    #[test]
    fn ssh_and_ssl_key_passwords_are_asked_for_once_per_run() {
        let mut c = pg(1);
        c.host = "127.0.0.1".into();
        c.port = 1;
        c.ssh = config::SshTunnel { enabled: true, config: Some(3), local_port: 0 };
        let ssh = SshConfig {
            id: 3,
            host: "127.0.0.1".into(),
            port: 1,
            user: "u".into(),
            auth: config::SshAuth::Password,
            save_secret: false,
            ..Default::default()
        };
        let mut app = App::blank(&egui::Context::default(), Store { connections: vec![c], ssh: vec![ssh], ..Default::default() });
        app.rt.entry(1).or_default().session_password = Some("db".into());
        app.connect(1);
        let pp = app.password_prompt.take().expect("ask for the SSH password");
        assert_eq!(pp.kind, SecretKind::Ssh(3));
        assert_eq!(app.prompt_text(&pp).0, t!("password-ssh-title"));
        assert!(app.rt[&1].status == ConnStatus::Disconnected, "we do not connect without a password");
        app.submit_secret(1, SecretKind::Ssh(3), "ssh-pw".into());
        let spec = app.rt[&1].spec.clone().unwrap();
        assert_eq!((spec.password.as_str(), spec.ssh_secret.as_deref()), ("db", Some("ssh-pw")));
        assert_eq!(spec.ssh.map(|s| s.id), Some(3));
        assert!(!app.rt[&1].remember_ssh, "\"save\" is off, so we do not write to the keychain");

        // PKCS#12 client certificate: the key password is needed; the SSH password is already available for this run
        app.handle(Action::Disconnect(1));
        app.store.connections[0].tls.client_cert = "client.p12".into();
        app.connect(1);
        let pp = app.password_prompt.take().expect("ask for the SSL key password");
        assert_eq!(pp.kind, SecretKind::SslKey);
        app.submit_secret(1, SecretKind::SslKey, "key-pw".into());
        let spec = app.rt[&1].spec.clone().unwrap();
        assert_eq!((spec.ssh_secret.as_deref(), spec.key_password.as_str()), (Some("ssh-pw"), "key-pw"));
        assert!(app.rt[&1].remember_key, "the key's \"save\" is on by default");

        // SSL is off, so the key password is not needed
        app.handle(Action::Disconnect(1));
        app.rt.get_mut(&1).unwrap().key_password = None;
        app.store.connections[0].ssl = SslMode::Disable;
        app.connect(1);
        assert!(app.password_prompt.is_none());
    }

    #[test]
    fn failed_login_forgets_the_passwords_of_this_run() {
        let mut c = pg(1);
        c.ssh = config::SshTunnel { enabled: true, config: Some(3), local_port: 0 };
        c.tls.client_cert = "client.p12".into();
        let ssh = SshConfig { id: 3, host: "h".into(), user: "u".into(), auth: config::SshAuth::Password, ..Default::default() };
        let mut app = App::blank(&egui::Context::default(), Store { connections: vec![c], ssh: vec![ssh], ..Default::default() });
        connecting(&mut app, 1, 81);
        let rt = app.rt.get_mut(&1).unwrap();
        rt.session_password = Some("db".into());
        rt.key_password = Some("key".into());
        app.ssh_secrets.insert(3, "ssh".into());
        app.events_tx.send(Event::ConnectFailed { conn: 81, error: "нет".into() }).unwrap();
        app.poll_events();
        let rt = &app.rt[&1];
        assert!(rt.session_password.is_none() && rt.key_password.is_none());
        assert!(!app.ssh_secrets.contains_key(&3));
        assert!(matches!(rt.status, ConnStatus::Failed(_)));
    }

    #[test]
    fn dialog_keeps_ssh_secrets_in_the_store_and_removes_deleted_configs() {
        let mut c = pg(1);
        c.ssh = config::SshTunnel { enabled: true, config: Some(4), local_port: 0 };
        let mut app = App::blank(&egui::Context::default(), Store { connections: vec![pg(2)], ..Default::default() });
        let ssh =
            SshConfig { id: 4, host: "jump".into(), user: "u".into(), auth: config::SshAuth::Password, secret: "p4".into(), ..Default::default() };
        app.on_dialog_result(DialogResult::Save(c.clone(), Some(vec![ssh])));
        let saved = app.store.ssh_config(4).unwrap().clone();
        assert!(saved.secret.is_empty(), "the password is not in the settings");
        assert!(saved.secret_id.starts_with("ssh-"));
        assert_eq!(secrets::get(&saved.secret_id).unwrap().as_deref(), Some("p4"));
        assert_eq!(app.ssh_secrets.get(&4).map(String::as_str), Some("p4"));
        assert!(!serde_json::to_string(&app.store).unwrap().contains("p4"));
        // in the dialog the password is masked again
        assert_eq!(app.ssh_for_dialog()[0].secret, "p4");
        assert_eq!(app.ssh_in_use(2), HashSet::from([4]), "connection 1 uses the configuration");
        // the configuration was deleted, and so was the keychain entry
        c.ssh.enabled = false;
        app.on_dialog_result(DialogResult::Save(c, Some(Vec::new())));
        assert!(app.store.ssh.is_empty());
        assert_eq!(secrets::get(&saved.secret_id).unwrap(), None);
        assert!(app.ssh_secrets.is_empty());
    }
    /// Wait until the condition holds (database responses come from other threads).
    fn wait_until(app: &mut App, what: &str, done: impl Fn(&App) -> bool) {
        let start = Instant::now();
        while !done(app) {
            app.poll_events();
            assert!(start.elapsed() < Duration::from_secs(20), "did not get: {what}; messages: {:?}", messages(app));
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Database browser frame in headless egui: labels with their positions; frame actions are executed.
    fn nav_frame(app: &mut App, t: &mut f64, events: Vec<egui::Event>) -> Vec<(String, egui::Rect)> {
        fn walk(s: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
            match s {
                egui::Shape::Text(t) => out.push((t.galley.text().to_string(), t.visual_bounding_rect())),
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(360.0, 900.0));
        let input = egui::RawInput { screen_rect: Some(screen), events, time: Some(*t), ..Default::default() };
        *t += 0.05;
        let ctx = app.ctx.clone();
        let mut actions = Vec::new();
        let out = ctx.run_ui(input, |ui| app.navigator(ui, &mut actions));
        for a in actions {
            app.handle(a);
        }
        app.poll_events();
        let mut texts = Vec::new();
        out.shapes.iter().for_each(|c| walk(&c.shape, &mut texts));
        out.drop_without_applying_deltas();
        texts
    }

    /// Drag with the mouse in browser frames from `from` to `to` and release.
    fn nav_drag(app: &mut App, t: &mut f64, from: egui::Pos2, to: egui::Pos2) {
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        nav_frame(app, t, vec![egui::Event::PointerMoved(from)]);
        nav_frame(app, t, vec![button(from, true)]);
        for k in 1..=4 {
            nav_frame(app, t, vec![egui::Event::PointerMoved(from + (to - from) * (k as f32 / 4.0))]);
        }
        nav_frame(app, t, vec![button(to, false)]);
        nav_frame(app, t, vec![]);
    }

    fn table_node<'a>(app: &'a App, table: &str) -> Option<&'a TableNode> {
        let Some(Loadable::Loaded(schemas)) = app.rt.get(&1).map(|r| &r.schemas) else { return None };
        let Loadable::Loaded(tables) = &schemas.iter().find(|s| s.name == "main")?.tables else { return None };
        tables.iter().find(|t| t.info.name == table)
    }

    #[test]
    fn navigator_shows_keys_and_triggers_generates_sql_and_finds_values() {
        let dir = std::env::temp_dir().join(format!("rowjoin-nav-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("nav.db");
        std::fs::remove_file(&db).ok();
        {
            let c = rusqlite::Connection::open(&db).unwrap();
            c.execute_batch(
                "create table authors(id integer primary key, name text not null, born date);
                 create table books(id integer primary key, title text not null, author_id integer references authors(id), price real default 0);
                 create unique index books_title on books(title);
                 create table log(msg text);
                 create trigger books_ai after insert on books begin insert into log values ('added'); end;
                 insert into authors values (1, 'Ann', null), (2, 'Bob', null);
                 insert into books values (10, 'Bob and Ann', 1, 5), (11, 'B', 2, 7);",
            )
            .unwrap();
        }
        let mut store = Store::default();
        store.connections.push(ConnectionConfig::sqlite(1, &db.display().to_string()));
        let mut app = App::blank(&egui::Context::default(), store);
        app.connect(1);
        wait_until(&mut app, "connection", |a| a.rt.get(&1).is_some_and(|r| r.status == ConnStatus::Connected));

        // tree: schema → table → indexes, keys, triggers
        app.handle(Action::LoadSchemas(1));
        wait_until(&mut app, "schemas", |a| matches!(a.rt.get(&1).map(|r| &r.schemas), Some(Loadable::Loaded(_))));
        app.handle(Action::LoadTables(1, "main".into()));
        wait_until(&mut app, "tables", |a| table_node(a, "books").is_some());
        app.handle(Action::LoadDetails(1, "main".into(), "books".into()));
        wait_until(&mut app, "indexes and keys", |a| table_node(a, "books").is_some_and(|t| matches!(t.details, Loadable::Loaded(_))));
        let Loadable::Loaded(det) = &table_node(&app, "books").unwrap().details else { unreachable!() };
        let indexes: Vec<(&str, bool, bool)> = det.indexes.iter().map(|i| (i.name.as_str(), i.unique, i.primary)).collect();
        assert!(indexes.contains(&("books_title", true, false)), "{indexes:?}");
        assert!(det.indexes.iter().any(|i| i.primary && i.columns == ["id"]), "{indexes:?}");
        assert!(
            det.foreign_keys.iter().any(|f| f.table == "books" && f.ref_table == "authors" && f.columns == ["author_id"]),
            "{:?}",
            det.foreign_keys
        );
        assert_eq!(det.triggers.iter().map(|t| (t.name.as_str(), t.event.as_str())).collect::<Vec<_>>(), [("books_ai", "AFTER INSERT")]);
        assert!(det.triggers[0].source.contains("insert into log"), "{}", det.triggers[0].source);
        // SQLite has no functions or sequences, so empty folders are not shown
        app.handle(Action::LoadObjects(1, "main".into()));
        wait_until(&mut app, "schema objects", |a| {
            let Some(Loadable::Loaded(s)) = a.rt.get(&1).map(|r| &r.schemas) else { return false };
            matches!(&s[0].objects, Loadable::Loaded(o) if o.routines.is_empty() && o.sequences.is_empty())
        });

        // SQL templates from the tree: the default schema is not needed in the name
        assert_eq!(app.object_name(1, "main", "books"), "books");
        app.handle(Action::SqlTemplate { conn: 1, schema: "main".into(), table: "books".into(), template: sqlgen::Template::Insert });
        wait_until(&mut app, "INSERT template", |a| !a.tabs.is_empty());
        let insert = sql_tab(&mut app, 0).text.clone();
        assert!(insert.starts_with("INSERT INTO books (title, author_id)"), "SQLite fills key and default columns itself: {insert}");
        app.handle(Action::SqlTemplate { conn: 1, schema: "main".into(), table: "books".into(), template: sqlgen::Template::Update });
        assert_eq!(app.tabs.len(), 2, "columns are already loaded, so the template is immediate");
        let update = sql_tab(&mut app, 1).text.clone();
        assert!(update.starts_with("UPDATE books\nSET title = ") && update.contains("WHERE id = "), "{update}");

        // value search across the database
        app.handle(Action::OpenValueSearch { conn: 1, schema: None, needle: "Bob".into() });
        app.handle(Action::StartValueSearch);
        let job = app.value_search.as_ref().and_then(|v| v.job.clone()).expect("search started");
        wait_until(&mut app, "search", |a| a.value_search.as_ref().is_some_and(|v| v.took.is_some()));
        assert!(job.progress.lock().unwrap().finished);
        let hits: Vec<(String, String, u64)> =
            job.progress.lock().unwrap().hits.iter().map(|h| (h.table.clone(), h.column.clone(), h.rows)).collect();
        assert_eq!(hits, [("authors".to_string(), "name".to_string(), 1)], "exact match: only the author name");
        app.value_search.as_mut().unwrap().mode = search::Mode::Contains;
        app.handle(Action::StartValueSearch);
        let job = app.value_search.as_ref().and_then(|v| v.job.clone()).unwrap();
        wait_until(&mut app, "substring search", |a| a.value_search.as_ref().is_some_and(|v| v.took.is_some()));
        let mut tables: Vec<String> = job.progress.lock().unwrap().hits.iter().map(|h| format!("{}.{}", h.table, h.column)).collect();
        tables.sort();
        assert_eq!(tables, ["authors.name", "books.title"]);
        let hit = job.progress.lock().unwrap().hits.iter().find(|h| h.table == "books").cloned().unwrap();
        app.handle(Action::OpenTableWhere { conn: 1, schema: hit.schema, table: hit.table, filter: hit.filter });
        assert!(app.tabs.iter().any(|t| matches!(&t.kind, TabKind::Table(tt) if tt.table == "books")), "a hit opens as a table");
        app.handle(Action::CloseValueSearch);
        assert!(app.value_search.is_none());

        // connection folders
        app.handle(Action::SetConnFolder(1, " Работа ".into()));
        assert_eq!(app.store.connections[0].folder, "Работа");
        assert_eq!(app.folders(), ["Работа"]);
        app.handle(Action::RenameFolder("Работа".into(), "Прод".into()));
        assert_eq!(app.folders(), ["Прод"]);
        app.handle(Action::RenameFolder("Прод".into(), String::new()));
        assert!(app.folders().is_empty(), "the folder was removed, the connection stayed");
        assert_eq!(app.store.connections.len(), 1);
        // the "New folder" window: an empty name and a duplicate do not pass, an empty folder stays in the tree
        app.handle(Action::OpenPrompt(PromptKind::NewFolder { conn: None }));
        app.handle(Action::SubmitPrompt);
        assert!(app.prompt.as_ref().is_some_and(|p| p.error.is_some()), "no name, so a hint, and the window stays open");
        app.prompt.as_mut().unwrap().text = " Архив ".into();
        app.handle(Action::SubmitPrompt);
        assert!(app.prompt.is_none());
        assert_eq!(app.folders(), ["Архив"]);
        assert_eq!(app.tree_sel, Some(TreeSel::Folder("Архив".into())));
        assert!(app.store.connections[0].folder.is_empty(), "connections untouched");
        app.handle(Action::OpenPrompt(PromptKind::NewFolder { conn: None }));
        app.prompt.as_mut().unwrap().text = "Архив".into();
        app.handle(Action::SubmitPrompt);
        assert!(app.prompt.as_ref().and_then(|p| p.error.as_deref()).is_some_and(|e| e.contains("Архив")));
        app.prompt = None;
        // new folder from the connection menu: the connection goes into it right away
        app.handle(Action::OpenPrompt(PromptKind::NewFolder { conn: Some(1) }));
        app.prompt.as_mut().unwrap().text = "Тест".into();
        app.handle(Action::SubmitPrompt);
        assert_eq!(app.store.connections[0].folder, "Тест");
        assert_eq!(app.folders(), ["Архив", "Тест"]);
        // rename: a taken name is not allowed
        app.handle(Action::OpenPrompt(PromptKind::RenameFolder("Тест".into())));
        assert_eq!(app.prompt.as_ref().unwrap().text, "Тест", "the field holds the previous name");
        app.prompt.as_mut().unwrap().text = "Архив".into();
        app.handle(Action::SubmitPrompt);
        assert!(app.prompt.as_ref().is_some_and(|p| p.error.is_some()));
        app.prompt.as_mut().unwrap().text = "Работа".into();
        app.handle(Action::SubmitPrompt);
        assert_eq!(app.store.connections[0].folder, "Работа");
        assert_eq!(app.folders(), ["Архив", "Работа"]);
        // the connection left the folder but the folder stayed; "Remove folder" removes it
        app.handle(Action::SetConnFolder(1, String::new()));
        assert_eq!(app.folders(), ["Архив", "Работа"]);
        app.handle(Action::DeleteFolder("Работа".into()));
        assert_eq!(app.folders(), ["Архив"]);
        assert_eq!(app.store.folders, ["Архив"], "folders are saved in settings");
        // "Create ▸ Connection ▸ MariaDB" in the selected folder
        app.handle(Action::NewConnectionIn { driver: DriverKind::MySql, mariadb: true, folder: "Архив".into() });
        let d = app.conn_dialog.take().expect("dialog");
        assert_eq!((d.cfg.driver, d.cfg.mariadb, d.cfg.folder.as_str(), d.cfg.port), (DriverKind::MySql, true, "Архив", 3306));
        // connection string: unparsable gives an error in the window, a valid one opens the connection dialog
        app.handle(Action::OpenPrompt(PromptKind::Url));
        app.prompt.as_mut().unwrap().text = "oracle://x".into();
        app.handle(Action::SubmitPrompt);
        assert!(app.prompt.as_ref().is_some_and(|p| p.error.is_some()) && app.conn_dialog.is_none());
        app.prompt.as_mut().unwrap().text = "mysql://bob@10.1.1.1/crm".into();
        app.handle(Action::SubmitPrompt);
        assert!(app.prompt.is_none());
        assert_eq!(app.conn_dialog.take().map(|d| (d.cfg.host, d.cfg.database)), Some(("10.1.1.1".to_string(), "crm".to_string())));
        // connection string from the clipboard: the new connection dialog with parsed fields
        app.handle(Action::NewConnectionFromUrl("postgresql://kate@db.local:6543/shop?sslmode=require".into()));
        let d = app.conn_dialog.as_ref().expect("dialog");
        assert_eq!((d.cfg.host.as_str(), d.cfg.port, d.cfg.user.as_str(), d.cfg.database.as_str()), ("db.local", 6543, "kate", "shop"));
        assert!(d.is_new);
        app.conn_dialog = None;
        app.handle(Action::NewConnectionFromUrl("это не адрес".into()));
        assert!(app.conn_dialog.is_none());
        assert!(messages(&app).iter().any(|(_, error)| *error), "{:?}", messages(&app));

        // the whole tree: folder → connection → schema → table with columns, indexes, keys and triggers
        app.handle(Action::SetConnFolder(1, "Работа".into()));
        let books = table_key(1, "main", "books");
        for k in [conn_key(1), schema_key(1, "main"), books.clone(), format!("{books}#i"), format!("{books}#f"), format!("{books}#g")] {
            app.tree_open.insert(k);
        }
        let mut t = 1.0;
        let mut texts = Vec::new();
        for _ in 0..4 {
            texts = nav_frame(&mut app, &mut t, vec![]);
        }
        let has = |s: &str| texts.iter().any(|(x, _)| x == s);
        for s in ["Работа", "books", "authors", "title", "books_title", "books_ai", "after insert"] {
            assert!(has(s), "no {s} in the tree: {:?}", texts.iter().map(|(x, _)| x.as_str()).collect::<Vec<_>>());
        }
        let row_y = |s: &str| texts.iter().find(|(x, _)| x == s).map(|(_, r)| r.center().y).unwrap();
        assert!(row_y("Работа") < row_y("books") && row_y("title") < row_y("books_title"), "folder on top, indexes under columns");
        assert!(texts.iter().any(|(x, _)| x.contains("→ authors")), "the key shows what it references");
        // a collapsed folder hides connections
        app.handle(Action::ToggleNode(folder_key("Работа")));
        let texts = nav_frame(&mut app, &mut t, vec![]);
        assert!(texts.iter().any(|(x, _)| x == "Работа") && !texts.iter().any(|(x, _)| x == "books"));
        app.handle(Action::ToggleNode(folder_key("Работа")));
        // a table row can be dragged: the name goes to the editor
        let texts = nav_frame(&mut app, &mut t, vec![]);
        let at = texts.iter().find(|(x, _)| x == "authors").map(|(_, r)| r.center()).unwrap();
        let press = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        nav_frame(&mut app, &mut t, vec![egui::Event::PointerMoved(at)]);
        nav_frame(&mut app, &mut t, vec![press(true)]);
        for dx in [4.0, 12.0, 30.0] {
            nav_frame(&mut app, &mut t, vec![egui::Event::PointerMoved(at + egui::vec2(dx, 0.0))]);
        }
        let dragged = egui::DragAndDrop::payload::<crate::ui::navigator::TreeDrag>(&app.ctx).map(|d| d.0.clone());
        assert_eq!(dragged.as_deref(), Some("authors"));
        nav_frame(&mut app, &mut t, vec![press(false)]);
        nav_frame(&mut app, &mut t, vec![]);

        // a connection is dragged onto the empty folder, so it moves there; onto free space below the tree, so it leaves the folder
        let texts = nav_frame(&mut app, &mut t, vec![]);
        assert!(texts.iter().any(|(x, _)| x.starts_with("Пусто") || x.starts_with("Empty")), "an empty folder shows a hint");
        let pos =
            |texts: &[(String, egui::Rect)], s: &str| texts.iter().find(|(x, _)| x == s).map(|(_, r)| r.center()).unwrap_or_else(|| panic!("no {s}"));
        let (from, to) = (pos(&texts, "nav.db"), pos(&texts, "Архив"));
        nav_drag(&mut app, &mut t, from, to);
        assert_eq!(app.store.connections[0].folder, "Архив");
        let texts = nav_frame(&mut app, &mut t, vec![]);
        nav_drag(&mut app, &mut t, pos(&texts, "nav.db"), egui::pos2(120.0, 890.0));
        assert!(app.store.connections[0].folder.is_empty(), "dropped outside folders, so no folder");
        assert_eq!(app.folders(), ["Архив", "Работа"], "folders stayed");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn plus_menu_creates_a_folder_typed_from_the_keyboard() {
        let mut app = App::blank(&egui::Context::default(), Store::default());
        let mut t = 1.0;
        // frame: the browser and the field window, as in the program
        let mut frame = |app: &mut App, events: Vec<egui::Event>| -> Vec<(String, egui::Rect)> {
            fn walk(s: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
                match s {
                    egui::Shape::Text(t) => out.push((t.galley.text().to_string(), t.visual_bounding_rect())),
                    egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                    _ => {}
                }
            }
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 700.0))),
                events,
                time: Some(t),
                ..Default::default()
            };
            t += 0.05;
            let ctx = app.ctx.clone();
            let mut actions = Vec::new();
            let out = ctx.run_ui(input, |ui| {
                egui::Panel::left("nav").exact_size(320.0).show(ui, |ui| app.navigator(ui, &mut actions));
                app.prompt_ui(ui.ctx());
            });
            for a in actions {
                app.handle(a);
            }
            let mut texts = Vec::new();
            out.shapes.iter().for_each(|c| walk(&c.shape, &mut texts));
            out.drop_without_applying_deltas();
            texts
        };
        let click = |pos| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() },
                egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() },
            ]
        };
        let texts = frame(&mut app, vec![]);
        let find = |texts: &[(String, egui::Rect)], s: &str| texts.iter().find(|(x, _)| x == s).map(|(_, r)| *r);
        // the "+" is the first button of the row between the title and the filter line
        let title = find(&texts, &t!("nav-title")).expect("title");
        let filter = find(&texts, &t!("nav-filter-hint")).expect("filter");
        let plus = egui::pos2(4.0 + crate::ui::icons::BUTTON_WIDTH / 2.0 + 8.0, (title.bottom() + filter.top()) / 2.0);
        frame(&mut app, click(plus));
        let texts = frame(&mut app, vec![]);
        let item = find(&texts, &t!("new-menu-folder"))
            .unwrap_or_else(|| panic!("the Create menu did not open: {:?}", texts.iter().map(|(x, _)| x.as_str()).collect::<Vec<_>>()));
        assert!(find(&texts, &t!("new-menu-connection")).is_some() && find(&texts, &t!("new-menu-url")).is_some());
        frame(&mut app, click(item.center()));
        assert_eq!(app.prompt.as_ref().map(|p| p.kind.clone()), Some(PromptKind::NewFolder { conn: None }));
        // the window opened, so type right away without clicking the field
        frame(&mut app, vec![]);
        frame(&mut app, vec![egui::Event::Text("Отчёты".into())]);
        assert_eq!(app.prompt.as_ref().map(|p| p.text.as_str()), Some("Отчёты"), "focus is in the field");
        frame(
            &mut app,
            vec![egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }],
        );
        assert!(app.prompt.is_none(), "Enter creates the folder and closes the window");
        assert_eq!(app.folders(), ["Отчёты"]);
        let texts = frame(&mut app, vec![]);
        assert!(find(&texts, "Отчёты").is_some() && find(&texts, &t!("folder-empty")).is_some(), "the empty folder is visible in the tree");
    }
}
