//! Database access layer: the common driver interface and a background thread per connection.
//!
//! The UI never waits for the database: requests go to the connection thread over a channel,
//! results come back as events, after which the UI redraws.

pub mod explain;
pub mod import;
pub mod mysql;
pub mod postgres;
pub mod search;
pub mod sqlite;
pub mod ssh;
pub mod tls;

use crate::config::{ConnOptions, ConnectionConfig, DriverKind, SshConfig};
use crate::sql::{self, Dialect};
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

/// A cell value in text form; `None` is NULL.
pub type Cell = Option<String>;

#[derive(Clone, Debug, Default)]
pub struct ResultSet {
    pub sql: String,
    /// Schema of the implicitly specified table at the moment the rows were received.
    pub source_schema: Option<String>,
    pub replayable: bool,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Cell>>,
    /// Number of affected rows for INSERT/UPDATE/DELETE.
    pub affected: Option<u64>,
    /// The result was truncated by the row limit.
    pub truncated: bool,
    /// Total row count, if the driver knows it (PostgreSQL reports it even when truncated).
    pub total_rows: Option<u64>,
    pub elapsed: Duration,
    /// How many rows an UPDATE matched, if the driver distinguishes that from changed rows (MySQL counts only changed ones).
    pub matched: Option<u64>,
    /// Server warnings for INSERT/UPDATE/DELETE (MySQL without strict mode reports this way
    /// that it truncated or substituted the stored value). Notes (Note) do not belong here.
    pub warnings: Vec<String>,
}

impl ResultSet {
    pub fn is_query(&self) -> bool {
        !self.columns.is_empty()
    }

    pub fn summary(&self) -> String {
        let ms = fmt_duration(self.elapsed);
        if self.is_query() {
            let n = self.rows.len();
            match (self.truncated, self.total_rows) {
                (true, Some(total)) => t!("result-summary-limited-total", n = n, total = total, time = ms.as_str()),
                (true, None) => {
                    t!("result-summary-limited", n = n, time = ms.as_str())
                }
                _ => t!("result-summary-rows", n = n, time = ms.as_str()),
            }
        } else if let Some(a) = self.affected {
            t!("result-summary-affected", n = a, time = ms.as_str())
        } else {
            t!("result-summary-done", time = ms.as_str())
        }
    }
}

pub fn fmt_duration(d: Duration) -> String {
    let ms = d.as_millis();
    if ms < 1000 { t!("duration-ms", ms = ms as u64) } else { t!("duration-s-ms", s = (ms / 1000) as u64, ms = (ms % 1000) as u64) }
}

/// Result of running a script: successful results and, possibly, an error on one of the queries.
#[derive(Clone, Debug, Default)]
pub struct ExecOutcome {
    pub sets: Vec<ResultSet>,
    pub error: Option<String>,
    /// A note attached to a successful result (e.g. that the changes stayed in an open transaction).
    pub note: Option<String>,
    /// Rows re-read after writing edits (one per re-read query; `None` means it failed).
    pub fresh: Vec<Option<Vec<Cell>>>,
    /// The row returned by each edit statement: the inserted INSERT row (RETURNING, or a read right after it —
    /// see `Request::Apply::fetch`); `None` means the statement returns no rows.
    pub returned: Vec<Option<Vec<Cell>>>,
    /// Whether a transaction is open after execution (for the console: the "Commit"/"Roll back" buttons); `None` means it was not checked.
    pub in_tx: Option<bool>,
    /// The session's current schema after execution (for the schema picker in the console); `None` means it was not checked.
    pub schema: Option<String>,
    /// Where the error is: the script statement number and the byte in its text (the server gave the position, or it was found from the message).
    pub error_at: Option<(usize, usize)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableKind {
    Table,
    View,
    MatView,
    Foreign,
    System,
}

impl TableKind {
    pub fn label(self) -> String {
        match self {
            TableKind::Table => t!("db-kind-table"),
            TableKind::View => t!("db-kind-view"),
            TableKind::MatView => t!("db-kind-matview"),
            TableKind::Foreign => t!("db-kind-foreign"),
            TableKind::System => t!("db-kind-system"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct TableInfo {
    pub name: String,
    pub kind: TableKind,
}

#[derive(Clone, Debug)]
pub struct ColumnInfo {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    pub default: Option<String>,
    pub primary_key: bool,
    /// Allowed enumeration values (enum in PostgreSQL); for MySQL they are parsed from `data_type`.
    pub enum_values: Vec<String>,
    /// The server assigns the value if none is given (a new row in the grid shows `<generated>`).
    pub generated: Generated,
}

/// A foreign key: the `columns` of table `schema.table` reference the `ref_columns` of table `ref_schema.ref_table`
/// (columns are in key order).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForeignKey {
    pub name: String,
    pub schema: String,
    pub table: String,
    pub columns: Vec<String>,
    pub ref_schema: String,
    pub ref_table: String,
    pub ref_columns: Vec<String>,
}

/// Who assigns the value of a new row's column.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Generated {
    #[default]
    No,
    /// A counter: AUTO_INCREMENT, serial, identity, INTEGER PRIMARY KEY (rowid) in SQLite.
    Counter,
    /// A computed column (GENERATED ALWAYS AS …).
    Computed,
}

/// A table index (the primary key and unique constraints are indexes too).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexInfo {
    pub name: String,
    /// Columns in order; for an expression index, the expression text.
    pub columns: Vec<String>,
    pub unique: bool,
    pub primary: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TriggerInfo {
    pub name: String,
    /// When it fires: "BEFORE INSERT", "AFTER UPDATE OR DELETE"…
    pub event: String,
    /// The CREATE TRIGGER text.
    pub source: String,
}

/// What the tree shows under a table's columns. Foreign keys in both directions, as in `Driver::foreign_keys`.
#[derive(Clone, Debug, Default)]
pub struct TableDetails {
    pub indexes: Vec<IndexInfo>,
    pub foreign_keys: Vec<ForeignKey>,
    pub triggers: Vec<TriggerInfo>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoutineKind {
    Function,
    Procedure,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoutineInfo {
    pub name: String,
    pub kind: RoutineKind,
    /// Arguments without parentheses, as the server shows them: `a integer, b text`.
    pub args: String,
    /// The function's result type; empty for a procedure.
    pub returns: String,
    /// Which overload exactly (oid in PostgreSQL); empty means the name suffices.
    pub id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SequenceInfo {
    pub name: String,
    pub data_type: String,
}

/// Schema objects besides tables.
#[derive(Clone, Debug, Default)]
pub struct SchemaObjects {
    pub routines: Vec<RoutineInfo>,
    pub sequences: Vec<SequenceInfo>,
}

/// An object whose text should be opened in the console.
#[derive(Clone, Debug)]
pub enum SourceOf {
    Routine(RoutineInfo),
    Sequence(String),
}

/// Cancelling a running query from another thread.
#[derive(Clone)]
pub struct Canceller(Arc<dyn Fn() + Send + Sync>);

impl Canceller {
    pub fn new(f: impl Fn() + Send + Sync + 'static) -> Self {
        Self(Arc::new(f))
    }
    pub fn cancel(&self) {
        (self.0)()
    }
}

pub trait Driver: Send {
    fn dialect(&self) -> Dialect;
    /// Where the error of the last failed `execute` is, if the server gave it: characters from the start of the query, zero-based.
    fn error_position(&mut self) -> Option<usize> {
        None
    }
    fn check_edit_table(&mut self, _schema: &str, _table: &str) -> Result<(), String> {
        Ok(())
    }
    fn server_version(&mut self) -> String;
    /// Execute ONE query: skip `skip` rows and read at most `max_rows`.
    /// For row queries the limit works on the server, like LIMIT/OFFSET.
    fn execute(&mut self, sql: &str, skip: usize, max_rows: usize) -> Result<ResultSet, String>;
    /// How many rows the query returns in total (only for SELECT and similar).
    fn count_rows(&mut self, sql: &str) -> Result<u64, String>;
    fn schemas(&mut self) -> Result<Vec<String>, String>;
    fn default_schema(&mut self) -> Option<String>;
    fn tables(&mut self, schema: &str) -> Result<Vec<TableInfo>, String>;
    fn columns(&mut self, schema: &str, table: &str) -> Result<Vec<ColumnInfo>, String>;
    /// Foreign keys where the table references others, and where others reference it.
    fn foreign_keys(&mut self, _schema: &str, _table: &str) -> Result<Vec<ForeignKey>, String> {
        Ok(Vec::new())
    }
    /// A regular table, not a view: rows of a table without a primary key are found by all columns,
    /// whereas a view must not be edited that way (an UPDATE through it may not reach the table or may touch other rows).
    fn is_base_table(&mut self, _schema: &str, _table: &str) -> Result<bool, String> {
        Ok(true)
    }
    fn ddl(&mut self, schema: &str, table: &str) -> Result<String, String>;
    /// Table indexes: primary key first.
    fn indexes(&mut self, _schema: &str, _table: &str) -> Result<Vec<IndexInfo>, String> {
        Ok(Vec::new())
    }
    fn triggers(&mut self, _schema: &str, _table: &str) -> Result<Vec<TriggerInfo>, String> {
        Ok(Vec::new())
    }
    /// Schema functions and procedures (excluding those built into extensions).
    fn routines(&mut self, _schema: &str) -> Result<Vec<RoutineInfo>, String> {
        Ok(Vec::new())
    }
    fn sequences(&mut self, _schema: &str) -> Result<Vec<SequenceInfo>, String> {
        Ok(Vec::new())
    }
    /// The CREATE … text of a schema object.
    fn source(&mut self, _schema: &str, _of: &SourceOf) -> Result<String, String> {
        Err(t!("db-source-unsupported"))
    }
    fn canceller(&self) -> Canceller;
    /// The user opened a transaction themselves — table edits are then written through a SAVEPOINT.
    fn in_transaction(&mut self) -> Result<bool, String>;
    /// In which schema the server finds a table named without a schema — the same way the just-executed SELECT found it
    /// (search_path in PostgreSQL, the current database in MySQL).
    fn resolve_schema(&mut self, table: &str) -> Result<String, String>;
    /// Connectivity check (keep-alive). An error means the connection is lost.
    fn ping(&mut self) -> Result<(), String> {
        Ok(())
    }
    /// Make a schema current (search_path in PostgreSQL, USE in MySQL).
    fn set_schema(&mut self, _schema: &str) -> Result<(), String> {
        Ok(())
    }
    /// The session's current schema; `None` means the DBMS has no such notion or it could not be learned.
    fn current_schema(&mut self) -> Option<String> {
        None
    }
}

fn savepoint_name() -> String {
    use std::hash::{BuildHasher, RandomState};
    format!("rowjoin_{:016x}", RandomState::new().hash_one(()))
}

/// A driver without a tunnel and without session settings (for tests against live databases).
#[cfg(test)]
pub fn open_driver(cfg: &ConnectionConfig, password: &str) -> Result<Box<dyn Driver>, String> {
    open_driver_via(cfg, password, "", None)
}

/// A driver; `via` is the local address of the SSH tunnel to the server.
pub fn open_driver_via(cfg: &ConnectionConfig, password: &str, key_password: &str, via: Option<SocketAddr>) -> Result<Box<dyn Driver>, String> {
    Ok(match cfg.driver {
        DriverKind::Sqlite => Box::new(sqlite::SqliteDriver::open(&cfg.path, cfg.options.read_only)?),
        DriverKind::Postgres => Box::new(postgres::PgDriver::connect(cfg, password, key_password, via)?),
        DriverKind::MySql => Box::new(mysql::MyDriver::connect(cfg, password, key_password, via)?),
    })
}

/// Everything needed to connect: settings, the SSH configuration, and this run's passwords.
#[derive(Clone)]
pub struct ConnectSpec {
    pub cfg: ConnectionConfig,
    /// The tunnel's SSH configuration (if it is enabled).
    pub ssh: Option<SshConfig>,
    pub password: String,
    /// The SSH password or the key passphrase.
    pub ssh_secret: Option<String>,
    /// The SSL client key password.
    pub key_password: String,
}

impl ConnectSpec {
    pub fn new(cfg: ConnectionConfig, password: String) -> Self {
        Self { cfg, ssh: None, password, ssh_secret: None, key_password: String::new() }
    }
}

/// An open session: the driver and the tunnel it goes through (the tunnel closes with the last session).
pub struct Session {
    pub drv: Box<dyn Driver>,
    _tunnel: Option<Arc<ssh::Tunnel>>,
}

/// Connect: tunnel (if needed), driver, session settings, and the startup script.
pub fn open_session(spec: &ConnectSpec) -> Result<Session, String> {
    let cfg = &spec.cfg;
    let tunnel = if cfg.uses_ssh() {
        let ssh = spec.ssh.clone().ok_or_else(|| t!("ssh-config-missing"))?;
        Some(ssh::open(ssh::TunnelSpec {
            ssh,
            secret: spec.ssh_secret.clone(),
            target_host: cfg.host.trim().to_string(),
            target_port: cfg.port,
            local_port: cfg.ssh.local_port,
            known_hosts: ssh::KnownHosts::standard(),
        })?)
    } else {
        None
    };
    let via = tunnel.as_ref().map(|t| t.local);
    let mut drv = open_driver_via(cfg, &spec.password, &spec.key_password, via).map_err(|e| match tunnel.as_ref().and_then(|t| t.last_error()) {
        // The driver sees only a broken connection; the cause is in the tunnel.
        Some(why) => format!("{e}\n{why}"),
        None => e,
    })?;
    init_session(drv.as_mut(), &cfg.options)?;
    Ok(Session { drv, _tunnel: tunnel })
}

/// Session settings after connecting: time zone, startup script, manual MySQL transactions,
/// and "read-only" last (it does not interfere with the startup script).
pub fn init_session(drv: &mut dyn Driver, o: &ConnOptions) -> Result<(), String> {
    let d = drv.dialect();
    let tz = o.time_zone.trim();
    if !tz.is_empty() && d != Dialect::Sqlite {
        let q = match d {
            Dialect::MySql => format!("SET time_zone = {}", sql::quote_literal(d, tz)),
            _ => format!("SET TIME ZONE {}", sql::quote_literal(d, tz)),
        };
        drv.execute(&q, 0, usize::MAX).map_err(|e| t!("conn-time-zone-failed", zone = tz.to_string(), error = e))?;
    }
    let script = o.startup_script.as_str();
    for stmt in sql::split(script, d) {
        let q = stmt.text(script);
        drv.execute(q, 0, usize::MAX).map_err(|e| t!("conn-startup-failed", sql = sql::ellipsize(q.trim(), 80), error = e))?;
    }
    // Manual commit — BEGIN before console queries (`run_script_tx`), the same for all DBMSs:
    // `SET autocommit = 0` in MySQL would keep the transaction open after reading the tree or a table too.
    if o.read_only {
        let q = match d {
            Dialect::Postgres => "SET SESSION CHARACTERISTICS AS TRANSACTION READ ONLY",
            Dialect::MySql => "SET SESSION TRANSACTION READ ONLY",
            // The file is opened read-only anyway; this also covers databases attached via ATTACH.
            _ => "PRAGMA query_only = ON",
        };
        drv.execute(q, 0, usize::MAX).map_err(|e| t!("conn-read-only-failed", error = e))?;
    }
    Ok(())
}

pub type ConnId = u64;
pub type ReqId = u64;

/// A console run: which schema to restore, and what to report after execution.
#[derive(Clone, Debug, Default)]
pub struct ConsoleRun {
    /// Make the schema current before the run (automatic schema switching).
    pub schema: Option<String>,
    /// Report the current schema after execution (the console has a schema picker).
    pub report_schema: bool,
    /// Manual commit (the console's transaction mode): open a transaction before a query outside one;
    /// the changes wait for "Commit". Each console has its own mode, so it travels with the request, not the session.
    pub manual: bool,
}

pub enum Request {
    Execute {
        req: ReqId,
        statements: Vec<String>,
        max_rows: usize,
        /// A console run; `None` means a service request (table tab data, export).
        console: Option<ConsoleRun>,
    },
    /// A result page: the same query, starting from row `skip`.
    Page {
        req: ReqId,
        sql: String,
        source_schema: Option<String>,
        skip: usize,
        max_rows: usize,
        /// The console schema to restore before the query.
        schema: Option<String>,
    },
    /// The total row count of the query.
    Count {
        req: ReqId,
        sql: String,
        source_schema: Option<String>,
        schema: Option<String>,
    },
    /// Make a schema current (the schema picker in the console).
    SetSchema {
        req: ReqId,
        schema: String,
    },
    Schemas {
        req: ReqId,
    },
    Tables {
        req: ReqId,
        schema: String,
    },
    Columns {
        req: ReqId,
        schema: String,
        table: String,
    },
    Ddl {
        req: ReqId,
        schema: String,
        table: String,
    },
    /// Changes from a result table: all statements in one transaction.
    Apply {
        req: ReqId,
        target: (String, String),
        statements: Vec<String>,
        /// After writing — re-read the changed rows (an empty string means do not re-read).
        reread: Vec<String>,
        /// One per statement in `statements`: a SELECT that, right after that statement, in the same transaction,
        /// reads the row it wrote (MySQL: an INSERT without RETURNING, keyed by LAST_INSERT_ID()); an empty string means not needed.
        fetch: Vec<String>,
        /// Manual commit (the data panel's transaction mode): do not commit, leave the transaction open.
        manual: bool,
    },
    /// Metadata of the source determined when the rows were read.
    TableMeta {
        req: ReqId,
        schema: String,
        table: String,
    },
    /// A table's foreign keys: its references to others and others' references to it.
    ForeignKeys {
        req: ReqId,
        schema: String,
        table: String,
    },
    /// A table's indexes, foreign keys, and triggers.
    TableDetails {
        req: ReqId,
        schema: String,
        table: String,
    },
    /// A schema's functions, procedures, and sequences.
    SchemaObjects {
        req: ReqId,
        schema: String,
    },
    /// The text of a schema object (functions, sequences).
    Source {
        req: ReqId,
        schema: String,
        of: SourceOf,
    },
    /// Search for a value across all tables; progress is in `job.progress`.
    Search {
        req: ReqId,
        job: search::Job,
    },
    /// Import file rows into a table in one transaction; progress in `job.progress`, stopping via `job.cancel`.
    Import {
        req: ReqId,
        job: import::Job,
    },
    /// The plan of a console query (EXPLAIN). `analyze` executes the query for its actual time and row count:
    /// in PostgreSQL changes are rolled back, in MySQL and MariaDB a write query is not executed (see `explain`).
    Explain {
        req: ReqId,
        sql: String,
        analyze: bool,
        console: Option<ConsoleRun>,
    },
}

pub enum Payload {
    Exec(ExecOutcome),
    Count(u64),
    Schemas(Vec<String>),
    Tables(Vec<TableInfo>),
    Columns(Vec<ColumnInfo>),
    Text(String),
    /// The schema, columns, and whether it is a regular table (not a view).
    TableMeta(String, Vec<ColumnInfo>, bool),
    ForeignKeys(Vec<ForeignKey>),
    TableDetails(TableDetails),
    SchemaObjects(SchemaObjects),
    /// The search is finished (or stopped); what was found is in `Job::progress`.
    SearchDone,
    /// The import is written and committed.
    Imported(import::Report),
    /// The query plan.
    Plan(Box<crate::explain::Plan>),
}

pub enum Event {
    Connected {
        conn: ConnId,
        version: String,
        default_schema: Option<String>,
        canceller: Canceller,
    },
    ConnectFailed {
        conn: ConnId,
        error: String,
    },
    Response {
        req: ReqId,
        result: Result<Payload, String>,
    },
    /// The session is closed; `reason` means it closed by itself (idle, lost connection), not on command;
    /// `lost` means the connection was lost (an error, not a regular idle close).
    Closed {
        conn: ConnId,
        reason: Option<String>,
        lost: bool,
    },
}

/// How to serve a session: read-only, connectivity checks, and closing when idle.
/// The transaction mode comes with each request (`ConsoleRun::manual`, `Request::Apply::manual`).
#[derive(Clone, Debug, Default)]
pub struct ServeOpts {
    pub read_only: bool,
    pub keep_alive: Option<Duration>,
    pub idle_close: Option<Duration>,
}

impl ServeOpts {
    pub fn new(o: &ConnOptions) -> Self {
        let secs = |on: bool, s: u32| (on && s > 0).then(|| Duration::from_secs(s.into()));
        Self {
            read_only: o.read_only,
            keep_alive: secs(o.keep_alive, o.keep_alive_secs),
            idle_close: secs(o.auto_disconnect, o.auto_disconnect_secs),
        }
    }
}

/// Why serving a session ended.
#[derive(Debug, PartialEq)]
pub enum ServeEnd {
    /// The request channel is closed: disconnected, or the session is no longer needed.
    Closed,
    /// Closed after being idle.
    Idle(Duration),
    /// The connectivity check failed.
    Lost(String),
}

impl ServeEnd {
    pub fn reason(&self) -> Option<String> {
        match self {
            ServeEnd::Closed => None,
            ServeEnd::Idle(d) => Some(t!("conn-idle-closed", secs = d.as_secs())),
            ServeEnd::Lost(e) => Some(t!("conn-lost", error = e.as_str())),
        }
    }
}

/// UI wake-up: called after each event is sent.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// Starts the connection thread. Closing the returned `Sender` ends the thread.
///
/// `session` is the unique session number: events of the old thread after
/// reconnecting can be told apart from events of the new one.
pub fn spawn_connection(spec: ConnectSpec, session: ConnId, events: Sender<Event>, wake: Waker) -> Sender<Request> {
    let (tx, rx) = channel::<Request>();
    let conn = session;
    let opts = ServeOpts::new(&spec.cfg.options);
    let _ = std::thread::Builder::new().name(format!("db-conn-{conn}")).spawn(move || {
        let send = |e: Event| {
            let _ = events.send(e);
            wake();
        };
        let mut s = match open_session(&spec) {
            Ok(s) => s,
            Err(error) => return send(Event::ConnectFailed { conn, error }),
        };
        let drv = s.drv.as_mut();
        send(Event::Connected { conn, version: drv.server_version(), default_schema: drv.default_schema(), canceller: drv.canceller() });
        let end = serve(drv, &rx, &opts, |req, result, _elapsed| send(Event::Response { req, result }));
        // Close the session (and the tunnel, if nobody else needs it) before messaging the UI.
        drop(s);
        send(Event::Closed { conn, reason: end.reason(), lost: matches!(end, ServeEnd::Lost(_)) });
    });
    tx
}

/// The request handling loop (separate, so it can be tested without the UI).
pub fn serve(
    drv: &mut dyn Driver,
    rx: &Receiver<Request>,
    opts: &ServeOpts,
    mut reply: impl FnMut(ReqId, Result<Payload, String>, Duration),
) -> ServeEnd {
    let mut last_used = Instant::now();
    let mut last_ping = Instant::now();
    // A transaction was open after the last console run: check whether it was closed.
    let mut known_tx = false;
    loop {
        // The nearest deadline: a connectivity check or an idle close.
        let deadline = [opts.keep_alive.map(|k| last_ping + k), opts.idle_close.map(|i| last_used + i)].into_iter().flatten().min();
        let request = match deadline {
            None => match rx.recv() {
                Ok(r) => r,
                Err(_) => return ServeEnd::Closed,
            },
            Some(at) => match rx.recv_timeout(at.saturating_duration_since(Instant::now())) {
                Ok(r) => r,
                Err(RecvTimeoutError::Disconnected) => return ServeEnd::Closed,
                Err(RecvTimeoutError::Timeout) => {
                    if let Some(idle) = opts.idle_close
                        && last_used.elapsed() >= idle
                    {
                        // Do not close with an open transaction: its changes would be lost.
                        if !drv.in_transaction().unwrap_or(true) {
                            return ServeEnd::Idle(idle);
                        }
                        last_used = Instant::now();
                    }
                    if let Some(k) = opts.keep_alive
                        && last_ping.elapsed() >= k
                    {
                        if let Err(e) = drv.ping() {
                            return ServeEnd::Lost(e);
                        }
                        last_ping = Instant::now();
                    }
                    continue;
                }
            },
        };
        let started = Instant::now();
        let (req, result) = match request {
            Request::Execute { req, statements, max_rows, console } => {
                let mut out = ExecOutcome::default();
                if let Some(s) = console.as_ref().and_then(|c| c.schema.as_deref())
                    && let Err(e) = drv.set_schema(s)
                {
                    out.error = Some(t!("db-schema-switch-failed", schema = s, error = e));
                }
                let manual = console.as_ref().is_some_and(|c| c.manual);
                if out.error.is_none() {
                    out = run_script_tx(drv, &statements, max_rows, manual);
                }
                if let Some(c) = &console {
                    // Check the transaction state only when it could have changed: that is an extra query to the server.
                    if manual || known_tx || statements.iter().any(|q| sql::tx_effect(q).is_some()) {
                        out.in_tx = drv.in_transaction().ok();
                        known_tx = out.in_tx.unwrap_or(known_tx);
                    }
                    if c.report_schema {
                        out.schema = drv.current_schema();
                    }
                }
                (req, Ok(Payload::Exec(out)))
            }
            Request::SetSchema { req, schema } => {
                let res = drv
                    .set_schema(&schema)
                    .map(|()| Payload::Exec(ExecOutcome { schema: drv.current_schema(), in_tx: drv.in_transaction().ok(), ..Default::default() }));
                (req, res)
            }
            Request::Page { req, sql, source_schema, skip, max_rows, schema } => {
                let limit = if max_rows == 0 { usize::MAX } else { max_rows };
                let out = match restore_schema(drv, schema.as_deref())
                    .and_then(|()| check_replay(drv, &sql, source_schema.as_deref()))
                    .and_then(|()| drv.execute(&sql, skip, limit))
                {
                    Ok(mut rs) => {
                        rs.sql = sql;
                        rs.source_schema = source_schema;
                        rs.replayable = true;
                        rs.elapsed = started.elapsed();
                        ExecOutcome { sets: vec![rs], ..Default::default() }
                    }
                    Err(e) => ExecOutcome { error: Some(e), ..Default::default() },
                };
                (req, Ok(Payload::Exec(out)))
            }
            Request::Count { req, sql, source_schema, schema } => (
                req,
                restore_schema(drv, schema.as_deref())
                    .and_then(|()| check_replay(drv, &sql, source_schema.as_deref()))
                    .and_then(|()| drv.count_rows(&sql))
                    .map(Payload::Count),
            ),
            Request::Schemas { req } => (req, drv.schemas().map(Payload::Schemas)),
            Request::Tables { req, schema } => (req, drv.tables(&schema).map(Payload::Tables)),
            Request::Columns { req, schema, table } => (req, drv.columns(&schema, &table).map(Payload::Columns)),
            Request::Ddl { req, schema, table } => (req, drv.ddl(&schema, &table).map(Payload::Text)),
            Request::Explain { req, sql, analyze, console } => {
                let res = match console.as_ref().and_then(|c| c.schema.as_deref()) {
                    Some(s) => drv.set_schema(s).map_err(|e| t!("db-schema-switch-failed", schema = s, error = e)),
                    None => Ok(()),
                }
                .and_then(|()| explain::plan(drv, &sql, analyze))
                .map(|p| Payload::Plan(Box::new(p)));
                (req, res)
            }
            Request::Apply { req, statements, target, reread, fetch, manual } => {
                if opts.read_only {
                    (req, Ok(Payload::Exec(ExecOutcome { error: Some(t!("db-read-only")), ..Default::default() })))
                } else {
                    let mut out = apply_changes_tx(drv, &target.0, &target.1, &statements, &fetch, manual);
                    if out.error.is_none() {
                        out.fresh = reread_rows(drv, &reread);
                    }
                    // With manual commit the transaction stays open — the panel needs "Commit" and "Roll back".
                    out.in_tx = drv.in_transaction().ok();
                    known_tx = out.in_tx.unwrap_or(known_tx);
                    (req, Ok(Payload::Exec(out)))
                }
            }
            Request::TableMeta { req, schema, table } => {
                // Whether it is a table or a view matters only if there is no primary key.
                let res = drv.columns(&schema, &table).map(|c| {
                    let base = c.iter().any(|c| c.primary_key) || drv.is_base_table(&schema, &table).unwrap_or(false);
                    Payload::TableMeta(schema, c, base)
                });
                (req, res)
            }
            Request::ForeignKeys { req, schema, table } => (req, drv.foreign_keys(&schema, &table).map(Payload::ForeignKeys)),
            Request::TableDetails { req, schema, table } => (req, table_details(drv, &schema, &table).map(Payload::TableDetails)),
            Request::SchemaObjects { req, schema } => {
                let res = drv.routines(&schema).and_then(|routines| {
                    let sequences = drv.sequences(&schema)?;
                    Ok(Payload::SchemaObjects(SchemaObjects { routines, sequences }))
                });
                (req, res)
            }
            Request::Source { req, schema, of } => (req, drv.source(&schema, &of).map(Payload::Text)),
            Request::Search { req, job } => {
                search::run(drv, &job);
                (req, Ok(Payload::SearchDone))
            }
            Request::Import { req, job } => {
                if opts.read_only {
                    (req, Err(t!("db-read-only")))
                } else {
                    (req, import::run(drv, &job).map(Payload::Imported))
                }
            }
        };
        reply(req, result, started.elapsed());
        last_used = Instant::now();
        last_ping = last_used;
    }
}

fn table_details(drv: &mut dyn Driver, schema: &str, table: &str) -> Result<TableDetails, String> {
    Ok(TableDetails { indexes: drv.indexes(schema, table)?, foreign_keys: drv.foreign_keys(schema, table)?, triggers: drv.triggers(schema, table)? })
}

fn restore_schema(drv: &mut dyn Driver, schema: Option<&str>) -> Result<(), String> {
    match schema {
        Some(s) => drv.set_schema(s).map_err(|e| t!("db-schema-switch-failed", schema = s, error = e)),
        None => Ok(()),
    }
}

fn check_replay(drv: &mut dyn Driver, q: &str, original_schema: Option<&str>) -> Result<(), String> {
    if !sql::can_replay_result(q, drv.dialect()) {
        return Err(t!("db-replay-forbidden"));
    }
    if let Some((None, table)) = crate::edit::source_table(q, drv.dialect()) {
        let current = drv.resolve_schema(&table)?;
        if original_schema != Some(current.as_str()) {
            return Err(t!("db-replay-schema-changed"));
        }
    }
    Ok(())
}

#[cfg(test)]
pub fn run_script(drv: &mut dyn Driver, statements: &[String], max_rows: usize) -> ExecOutcome {
    run_script_tx(drv, statements, max_rows, false)
}

/// A console script. `manual` means manual transactions: before a query outside a transaction, one is opened,
/// and the changes wait for "Commit". It is not opened for transaction control commands or for those that
/// cannot run in a transaction (VACUUM, CREATE DATABASE, etc.).
pub fn run_script_tx(drv: &mut dyn Driver, statements: &[String], max_rows: usize, manual: bool) -> ExecOutcome {
    let limit = if max_rows == 0 { usize::MAX } else { max_rows };
    let mut out = ExecOutcome::default();
    let mut in_tx: Option<bool> = None;
    for (i, sql) in statements.iter().enumerate() {
        let started = Instant::now();
        let effect = sql::tx_effect(sql);
        if manual && effect.is_none() && !sql::outside_transaction(sql) {
            let active = match in_tx {
                Some(v) => v,
                None => drv.in_transaction().unwrap_or(true),
            };
            if !active && let Err(e) = drv.execute("BEGIN", 0, usize::MAX) {
                out.error = Some(t!("db-tx-begin-failed", error = e));
                break;
            }
            in_tx = Some(true);
        }
        let res = drv.execute(sql, 0, limit);
        if let Some(open) = effect
            && (res.is_ok() || !open)
        {
            in_tx = Some(open);
        }
        match res {
            Ok(mut rs) => {
                if rs.is_query() {
                    rs.replayable = sql::can_replay_result(sql, drv.dialect());
                    if let Some((None, table)) = crate::edit::source_table(sql, drv.dialect()) {
                        rs.source_schema = drv.resolve_schema(&table).ok();
                    }
                }
                rs.sql = sql.clone();
                rs.elapsed = started.elapsed();
                out.sets.push(rs);
            }
            Err(e) => {
                let at = drv
                    .error_position()
                    .map(|c| sql.char_indices().nth(c).map_or(sql.len(), |(b, _)| b))
                    .or_else(|| sql::locate_error(sql, &e, drv.dialect()));
                out.error_at = at.map(|b| (i, b));
                out.error = Some(if statements.len() > 1 {
                    t!("db-statement-failed", index = i + 1, total = statements.len(), error = e.as_str())
                } else {
                    e
                });
                break;
            }
        }
    }
    out
}

/// A generated edit statement: one UPDATE or DELETE with a top-level WHERE condition
/// (a word in a string literal or in a nested SELECT does not count), or a single-row INSERT
/// (`VALUES` or `DEFAULT VALUES`, without SELECT, ON CONFLICT / ON DUPLICATE KEY, SET). PostgreSQL (simple query)
/// and MySQL execute all statements in the string, while the "exactly one row" check sees only the first —
/// therefore ";" and comments (servers see their boundaries differently) are not allowed at all:
/// the generator never builds them, and if they appear, a value has escaped its literal.
fn is_row_change(q: &str, d: Dialect) -> bool {
    let kw = sql::first_keyword(q);
    let insert = kw == "INSERT";
    if kw != "UPDATE" && kw != "DELETE" && !insert {
        return false;
    }
    let mut depth = 0i32;
    let (mut where_on_top, mut values_on_top) = (false, false);
    for t in sql::tokenize(q, d) {
        let text = &q[t.start..t.end];
        match t.kind {
            sql::Tok::LineComment | sql::Tok::BlockComment => return false,
            sql::Tok::Punct if text == ";" => return false,
            sql::Tok::Punct if text == "(" => depth += 1,
            sql::Tok::Punct if text == ")" => depth -= 1,
            sql::Tok::Word if depth == 0 && text.eq_ignore_ascii_case("WHERE") => where_on_top = true,
            sql::Tok::Word if depth == 0 && text.eq_ignore_ascii_case("VALUES") => values_on_top = true,
            // INSERT … SELECT, ON CONFLICT DO UPDATE / ON DUPLICATE KEY UPDATE, INSERT … SET, WITH …
            sql::Tok::Word
                if insert && depth == 0 && ["SELECT", "ON", "SET", "WITH", "UPDATE", "DELETE"].iter().any(|w| text.eq_ignore_ascii_case(w)) =>
            {
                return false;
            }
            _ => {}
        }
        if depth < 0 {
            return false;
        }
    }
    depth == 0 && if insert { values_on_top && !where_on_top } else { where_on_top }
}

/// Reading a row right after an INSERT (`Request::Apply::fetch`): one SELECT without ";" or comments.
fn is_plain_select(q: &str, d: Dialect) -> bool {
    sql::first_keyword(q) == "SELECT"
        && sql::tokenize(q, d)
            .iter()
            .all(|t| !matches!(t.kind, sql::Tok::LineComment | sql::Tok::BlockComment) && !(t.kind == sql::Tok::Punct && &q[t.start..t.end] == ";"))
}

/// Applies table changes and commits them right away — see [`apply_changes_tx`]. For tests: the application
/// always passes the transaction mode explicitly.
#[cfg(test)]
pub fn apply_changes(drv: &mut dyn Driver, schema: &str, table: &str, statements: &[String]) -> ExecOutcome {
    apply_changes_tx(drv, schema, table, statements, &[], false)
}

/// Applies table changes: all statements in one transaction, rolled back on the first error.
/// If the user already opened a transaction, work through a SAVEPOINT and do not finish it.
/// `keep_open` is manual commit: open the transaction but do not commit it — the user will finish it.
/// Each statement is a single-row UPDATE or DELETE by primary key, or a single-row INSERT: if it
/// affected not exactly one row (the row was deleted or changed, the key was changed, the key is not unique), everything rolls back.
/// `fetch` — one per statement (or empty): a SELECT reading the written row right after the statement,
/// before the next INSERT replaces LAST_INSERT_ID(); what it reads goes to `returned`, like a RETURNING row.
pub fn apply_changes_tx(drv: &mut dyn Driver, schema: &str, table: &str, statements: &[String], fetch: &[String], keep_open: bool) -> ExecOutcome {
    let mut out = ExecOutcome::default();
    // Only generated UPDATE, DELETE, and INSERT statements arrive here; anything else is a bug, do not execute it.
    let d = drv.dialect();
    if let Some(bad) = statements.iter().find(|q| !is_row_change(q, d)) {
        out.error = Some(t!("db-edit-bad-statement", sql = bad.as_str()));
        return out;
    }
    if let Some(bad) = fetch.iter().find(|q| !q.is_empty() && !is_plain_select(q, d)) {
        out.error = Some(t!("db-edit-bad-fetch", sql = bad.as_str()));
        return out;
    }
    let nested = match drv.in_transaction() {
        Ok(active) => active,
        Err(e) => {
            out.error = Some(t!("db-tx-state-failed", error = e.to_string()));
            return out;
        }
    };
    // `commit: None` — leave the transaction opened here open (manual commit).
    let (begin, commit, rollback) = if nested {
        let sp = savepoint_name();
        (
            format!("SAVEPOINT {sp}"),
            Some(format!("RELEASE SAVEPOINT {sp}")),
            vec![format!("ROLLBACK TO SAVEPOINT {sp}"), format!("RELEASE SAVEPOINT {sp}")],
        )
    } else {
        ("BEGIN".to_string(), (!keep_open).then(|| "COMMIT".to_string()), vec!["ROLLBACK".to_string()])
    };
    // Rollback; if it fails too — report it, otherwise the user would think everything is clean.
    let undo = |drv: &mut dyn Driver| -> Result<(), String> {
        for q in &rollback {
            drv.execute(q, 0, usize::MAX)?;
        }
        Ok(())
    };
    let abort = |drv: &mut dyn Driver, why: String| -> String {
        match undo(drv) {
            Ok(()) => format!("{why}\n\n{}", t!("db-edits-rolled-back")),
            // The savepoint is gone: the server ended the user's whole transaction
            // (InnoDB on a deadlock, a broken connection) — the user's earlier changes are gone too.
            Err(e) if nested => format!("{why}\n\n{}", t!("db-edits-tx-lost", error = e.to_string())),
            Err(e) => format!("{why}\n\n{}", t!("db-edits-rollback-failed", error = e.to_string())),
        }
    };
    if let Err(e) = drv.execute(&begin, 0, usize::MAX) {
        out.error = Some(t!("db-tx-begin-failed", error = e.to_string()));
        return out;
    }
    if let Err(e) = drv.check_edit_table(schema, table) {
        out.error = Some(abort(drv, e));
        return out;
    }
    let total = statements.len();
    for (i, sql) in statements.iter().enumerate() {
        let started = Instant::now();
        let n = i + 1;
        match drv.execute(sql, 0, usize::MAX) {
            Ok(mut rs) => {
                let insert = sql::first_keyword(sql) == "INSERT";
                // INSERT … RETURNING returns the written row: as many rows as it returned, that many were inserted.
                let rows = if rs.is_query() { Some(rs.rows.len() as u64) } else { rs.matched.or(rs.affected) };
                let problem = match rows {
                    Some(1) if rs.warnings.is_empty() => None,
                    // The server stored something other than what was entered (truncated a string, clamped a number into range, zeroed a date).
                    Some(1) => Some(t!("db-edit-server-warnings", warnings = rs.warnings.join("\n"))),
                    Some(0) if insert => Some(t!("db-edit-insert-skipped")),
                    Some(0) => Some(t!("db-edit-row-not-found")),
                    Some(k) => Some(t!("db-edit-row-not-unique", n = k)),
                    None => Some(t!("db-edit-rows-unknown")),
                };
                if let Some(p) = problem {
                    out.sets.clear();
                    out.returned.clear();
                    out.error = Some(abort(drv, t!("db-edit-statement-problem", index = n, total = total, problem = p, sql = sql.as_str())));
                    return out;
                }
                let returned = match fetch.get(i).filter(|q| !q.is_empty()) {
                    // Do not skip a read error: in PostgreSQL it would abort the transaction, and COMMIT would silently
                    // become ROLLBACK — the user would think everything was written.
                    Some(q) => match drv.execute(q, 0, usize::MAX) {
                        Ok(mut f) => (f.rows.len() == 1).then(|| f.rows.remove(0)),
                        Err(e) => {
                            out.sets.clear();
                            out.returned.clear();
                            out.error = Some(abort(drv, t!("db-statement-failed", index = n, total = total, error = e.as_str())));
                            return out;
                        }
                    },
                    None => (rs.is_query() && rs.rows.len() == 1).then(|| rs.rows[0].clone()),
                };
                out.returned.push(returned);
                rs.sql = sql.clone();
                rs.elapsed = started.elapsed();
                out.sets.push(rs);
            }
            Err(e) => {
                out.sets.clear();
                out.returned.clear();
                out.error = Some(abort(drv, t!("db-statement-failed", index = n, total = total, error = e.as_str())));
                return out;
            }
        }
    }
    if let Some(commit) = &commit
        && let Err(e) = drv.execute(commit, 0, usize::MAX)
    {
        out.sets.clear();
        out.returned.clear();
        let mut msg = t!("db-commit-unconfirmed", error = e.to_string());
        if let Err(rollback_error) = undo(drv) {
            msg.push_str(&format!("\n{}", t!("db-rollback-error", error = rollback_error.to_string())));
        }
        out.error = Some(msg);
        return out;
    }
    if nested || commit.is_none() {
        out.note = Some(t!("db-edits-in-open-tx"));
    }
    out
}

/// Re-read rows after writing — in the same session, so changes inside the user's open
/// transaction are visible too. An error or not exactly one row — `None`: the grid keeps the entered values.
pub fn reread_rows(drv: &mut dyn Driver, queries: &[String]) -> Vec<Option<Vec<Cell>>> {
    queries
        .iter()
        .map(|q| {
            if q.is_empty() {
                return None;
            }
            let mut rows = drv.execute(q, 0, usize::MAX).ok()?.rows;
            (rows.len() == 1).then(|| rows.remove(0))
        })
        .collect()
}

/// Test a connection without starting the UI background thread: tunnel, driver, session settings.
pub fn test_connection(spec: &ConnectSpec) -> Result<String, String> {
    let mut s = open_session(spec)?;
    Ok(s.drv.server_version())
}

/// A short representation of binary data.
pub fn bytes_preview(b: &[u8]) -> String {
    const MAX: usize = 32;
    let hex: String = b.iter().take(MAX).map(|x| format!("{x:02X}")).collect();
    if b.len() > MAX { format!("0x{hex}… ({})", t!("bytes-count", n = b.len())) } else { format!("0x{hex}") }
}

pub fn bytes_to_cell(b: &[u8]) -> String {
    match std::str::from_utf8(b) {
        Ok(s) => s.to_string(),
        Err(_) => bytes_preview(b),
    }
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[cfg(test)]
mod live_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_loop_with_sqlite() {
        let mut drv = sqlite::SqliteDriver::open(":memory:", false).unwrap();
        let (tx, rx) = channel();
        tx.send(Request::Execute {
            req: 1,
            statements: vec![
                "create table t(id integer primary key, name text not null, price real default 1.5)".into(),
                "insert into t(name, price) values ('a', 2), ('b', null), ('в', 3.25)".into(),
                "select * from t order by id".into(),
                "select broken from".into(),
                "select 1".into(),
            ],
            max_rows: 2,
            console: None,
        })
        .unwrap();
        tx.send(Request::Tables { req: 2, schema: "main".into() }).unwrap();
        tx.send(Request::Columns { req: 3, schema: "main".into(), table: "t".into() }).unwrap();
        tx.send(Request::Ddl { req: 4, schema: "main".into(), table: "t".into() }).unwrap();
        drop(tx);
        let mut got = Vec::new();
        serve(&mut drv, &rx, &ServeOpts::default(), |req, res, _| got.push((req, res)));
        assert_eq!(got.len(), 4);

        let Ok(Payload::Exec(out)) = &got[0].1 else { panic!("expected Exec") };
        assert_eq!(out.sets.len(), 3, "the script must stop at the error");
        assert_eq!(out.sets[1].affected, Some(3));
        let sel = &out.sets[2];
        assert_eq!(sel.columns, vec!["id", "name", "price"]);
        assert_eq!(sel.rows.len(), 2);
        assert!(sel.truncated);
        assert_eq!(sel.rows[0], vec![Some("1".into()), Some("a".into()), Some("2.0".into())]);
        assert_eq!(sel.rows[1][2], None);
        assert!(out.error.as_deref().unwrap().starts_with("Запрос 4 из 5"));

        let Ok(Payload::Tables(t)) = &got[1].1 else { panic!() };
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].name, "t");
        let Ok(Payload::Columns(c)) = &got[2].1 else { panic!() };
        assert_eq!(c.len(), 3);
        assert!(c[0].primary_key && !c[1].nullable);
        assert_eq!(c[2].default.as_deref(), Some("1.5"));
        let Ok(Payload::Text(ddl)) = &got[3].1 else { panic!() };
        assert!(ddl.to_lowercase().starts_with("create table t("), "{ddl}");
    }

    #[test]
    fn pages_and_count_with_sqlite() {
        let mut drv = sqlite::SqliteDriver::open(":memory:", false).unwrap();
        drv.execute("create table n(v integer)", 0, usize::MAX).unwrap();
        drv.execute("insert into n with recursive c(x) as (select 1 union all select x+1 from c where x < 10) select x from c", 0, usize::MAX)
            .unwrap();
        let (tx, rx) = channel();
        tx.send(Request::Page {
            req: 1,
            source_schema: Some("main".into()),
            sql: "select v from n order by v".into(),
            skip: 3,
            max_rows: 4,
            schema: None,
        })
        .unwrap();
        tx.send(Request::Page {
            req: 2,
            source_schema: Some("main".into()),
            sql: "select v from n order by v".into(),
            skip: 8,
            max_rows: 4,
            schema: None,
        })
        .unwrap();
        tx.send(Request::Page {
            req: 3,
            source_schema: Some("main".into()),
            sql: "select v from n order by v".into(),
            skip: 0,
            max_rows: 0,
            schema: None,
        })
        .unwrap();
        tx.send(Request::Count { req: 4, source_schema: Some("main".into()), sql: "select v from n where v > 2".into(), schema: None }).unwrap();
        tx.send(Request::Count { req: 5, source_schema: Some("main".into()), sql: "delete from n".into(), schema: None }).unwrap();
        drop(tx);
        let mut got = Vec::new();
        serve(&mut drv, &rx, &ServeOpts::default(), |req, res, _| got.push((req, res)));
        let page = |i: usize| match &got[i].1 {
            Ok(Payload::Exec(o)) => o.sets[0].clone(),
            _ => panic!("expected a page"),
        };
        let p1 = page(0);
        assert_eq!(p1.rows.iter().map(|r| r[0].clone().unwrap()).collect::<Vec<_>>(), vec!["4", "5", "6", "7"]);
        assert!(p1.truncated, "there are more rows after 7");
        let p2 = page(1);
        assert_eq!(p2.rows.len(), 2);
        assert!(!p2.truncated, "the last page");
        assert_eq!(page(2).rows.len(), 10, "0 — all rows");
        assert!(matches!(got[3].1, Ok(Payload::Count(8))));
        assert!(got[4].1.is_err(), "DELETE cannot be counted (and must not be executed)");
        assert_eq!(drv.count_rows("select * from n").unwrap(), 10);
    }

    #[test]
    fn apply_changes_commits_or_rolls_back() {
        let mut drv = sqlite::SqliteDriver::open(":memory:", false).unwrap();
        drv.execute("create table t(id integer primary key, v text, g integer)", 0, usize::MAX).unwrap();
        drv.execute("insert into t values (1, 'a', 1), (2, 'b', 1), (3, 'c', 2)", 0, usize::MAX).unwrap();
        let vals = |drv: &mut sqlite::SqliteDriver| {
            drv.execute("select v from t order by id", 0, usize::MAX).unwrap().rows.into_iter().map(|r| r[0].clone().unwrap()).collect::<Vec<_>>()
        };

        let ok = apply_changes(&mut drv, "main", "t", &["update t set v = 'x' where id = 1".into(), "update t set v = 'y' where id = 3".into()]);
        assert!(ok.error.is_none(), "{:?}", ok.error);
        assert_eq!(ok.sets.len(), 2);
        assert_eq!(vals(&mut drv), vec!["x", "b", "y"]);
        assert!(!drv.in_transaction().unwrap(), "the transaction must be finished");

        // An error in the second statement rolls back the first one too.
        let bad = apply_changes(&mut drv, "main", "t", &["update t set v = 'z' where id = 1".into(), "update nope set v = 1 where id = 1".into()]);
        assert!(bad.error.as_deref().unwrap().starts_with("Запрос 2 из 2"));
        assert_eq!(vals(&mut drv), vec!["x", "b", "y"]);
        assert!(!drv.in_transaction().unwrap());

        // A non-unique "key" touches two rows — also a rollback.
        let wide = apply_changes(&mut drv, "main", "t", &["update t set v = 'w' where g = 1".into()]);
        assert!(wide.error.as_deref().unwrap().contains("2 строк"), "{:?}", wide.error);
        assert_eq!(vals(&mut drv), vec!["x", "b", "y"]);

        // Inside a user transaction — through a SAVEPOINT, the transaction stays open.
        drv.execute("begin", 0, usize::MAX).unwrap();
        let nested = apply_changes(&mut drv, "main", "t", &["update t set v = 'n' where id = 2".into()]);
        assert!(nested.error.is_none(), "{:?}", nested.error);
        assert!(nested.note.as_deref().is_some_and(|n| n.contains("COMMIT")), "the user must know the transaction is not finished");
        assert!(drv.in_transaction().unwrap());
        drv.execute("rollback", 0, usize::MAX).unwrap();
        assert_eq!(vals(&mut drv), vec!["x", "b", "y"]);

        // The row was deleted between loading and writing: the UPDATE did not find it — the rest roll back too.
        let gone = apply_changes(&mut drv, "main", "t", &["update t set v = 'q' where id = 1".into(), "update t set v = 'q' where id = 99".into()]);
        let e = gone.error.unwrap();
        assert!(e.contains("строка не найдена") && e.contains("Пакет изменений отменён"), "{e}");
        assert_eq!(vals(&mut drv), vec!["x", "b", "y"]);
        assert!(!drv.in_transaction().unwrap());

        // Only UPDATE and DELETE with WHERE get here — everything else is not executed at all.
        let evil = apply_changes(&mut drv, "main", "t", &["update t set v = 'e' where id = 1".into(), "delete from t".into()]);
        assert!(evil.error.unwrap().contains("ожидался UPDATE"));
        assert_eq!(vals(&mut drv), vec!["x", "b", "y"]);
    }

    /// New rows: INSERT … RETURNING returns what the server assigned (counter, DEFAULT) — one row
    /// per batch statement; a read query (MySQL) reads the row right after its INSERT, and its error
    /// rolls back the whole batch.
    #[test]
    fn apply_changes_inserts_rows_and_returns_what_the_server_assigned() {
        let mut drv = sqlite::SqliteDriver::open(":memory:", false).unwrap();
        drv.execute("create table t(id integer primary key, v text default 'dflt', n integer not null)", 0, usize::MAX).unwrap();
        drv.execute("insert into t values (1, 'a', 1)", 0, usize::MAX).unwrap();
        let all = |drv: &mut sqlite::SqliteDriver| {
            drv.execute("select id, v, n from t order by id", 0, usize::MAX)
                .unwrap()
                .rows
                .into_iter()
                .map(|r| r.into_iter().map(Option::unwrap_or_default).collect::<Vec<_>>().join(":"))
                .collect::<Vec<_>>()
        };
        let row = |vals: &[&str]| Some(vals.iter().map(|v| Some(v.to_string())).collect::<Vec<_>>());

        let stmts = [
            "UPDATE main.t\nSET v = 'b'\nWHERE id = 1".to_string(),
            "INSERT INTO main.t (n)\nVALUES (5)\nRETURNING id, v, n".into(),
            "INSERT INTO main.t (v, n)\nVALUES ('x', 6)\nRETURNING id, v, n".into(),
        ];
        let out = apply_changes_tx(&mut drv, "main", "t", &stmts, &[], false);
        assert!(out.error.is_none(), "{:?}", out.error);
        assert_eq!(out.returned, vec![None, row(&["2", "dflt", "5"]), row(&["3", "x", "6"])]);
        assert_eq!(all(&mut drv), vec!["1:b:1", "2:dflt:5", "3:x:6"]);
        assert!(!drv.in_transaction().unwrap());

        // A read query after an INSERT (how MySQL reads): found the row — it is in the answer, not found — None.
        let stmts = ["INSERT INTO main.t (n)\nVALUES (7)".to_string(), "INSERT INTO main.t (n)\nVALUES (8)".into()];
        let fetch = ["SELECT id, v, n FROM main.t WHERE id = last_insert_rowid()".to_string(), "SELECT id, v, n FROM main.t WHERE id = 100".into()];
        let out = apply_changes_tx(&mut drv, "main", "t", &stmts, &fetch, false);
        assert!(out.error.is_none(), "{:?}", out.error);
        assert_eq!(out.returned, vec![row(&["4", "dflt", "7"]), None]);

        // A NOT NULL violation and a read error roll back the whole batch, including what came before them.
        for (stmts, fetch) in [
            (vec!["DELETE FROM main.t\nWHERE id = 1".to_string(), "INSERT INTO main.t (v)\nVALUES ('no n')".into()], vec![]),
            (
                vec!["DELETE FROM main.t\nWHERE id = 1".to_string(), "INSERT INTO main.t (n)\nVALUES (9)".into()],
                vec![String::new(), "SELECT id FROM main.missing WHERE id = 1".into()],
            ),
        ] {
            let out = apply_changes_tx(&mut drv, "main", "t", &stmts, &fetch, false);
            assert!(out.error.as_deref().is_some_and(|e| e.contains("Запрос 2 из 2")), "{:?}", out.error);
            assert!(out.returned.is_empty() && out.sets.is_empty());
            assert_eq!(all(&mut drv), vec!["1:b:1", "2:dflt:5", "3:x:6", "4:dflt:7", "5:dflt:8"]);
            assert!(!drv.in_transaction().unwrap());
        }
        // Only a SELECT may be a read query.
        let out = apply_changes_tx(
            &mut drv,
            "main",
            "t",
            &["INSERT INTO main.t (n)\nVALUES (9)".to_string()],
            &["DELETE FROM main.t WHERE id = 1".to_string()],
            false,
        );
        assert!(out.error.as_deref().is_some_and(|e| e.contains("ожидался SELECT")), "{:?}", out.error);
        assert_eq!(all(&mut drv).len(), 5);
    }

    #[test]
    fn apply_changes_deletes_exactly_the_rows_it_names() {
        let mut drv = sqlite::SqliteDriver::open(":memory:", false).unwrap();
        drv.execute("pragma foreign_keys = on", 0, usize::MAX).unwrap();
        drv.execute("create table t(id integer primary key, v text, g integer)", 0, usize::MAX).unwrap();
        drv.execute("insert into t values (1, 'a', 1), (2, 'b', 1), (3, 'c', 2), (4, 'd', 2), (5, 'e', 3)", 0, usize::MAX).unwrap();
        let rows = |drv: &mut sqlite::SqliteDriver, q: &str| {
            drv.execute(q, 0, usize::MAX)
                .unwrap()
                .rows
                .into_iter()
                .map(|r| r.into_iter().map(Option::unwrap_or_default).collect::<Vec<_>>().join(":"))
                .collect::<Vec<_>>()
        };
        let all = |drv: &mut sqlite::SqliteDriver| rows(drv, "select id, v, g from t order by id");

        // An edit and a deletion in one batch.
        let ok = apply_changes(&mut drv, "main", "t", &["update t set v = 'x' where id = 1".into(), "delete from t where id = 3 and v = 'c'".into()]);
        assert!(ok.error.is_none(), "{:?}", ok.error);
        assert_eq!(ok.sets.len(), 2);
        assert_eq!(ok.sets[1].affected, Some(1));
        assert_eq!(all(&mut drv), vec!["1:x:1", "2:b:1", "4:d:2", "5:e:3"]);
        assert!(!drv.in_transaction().unwrap());

        // A DELETE would touch two rows — the whole batch rolls back, including the deletion before it.
        let wide = apply_changes(&mut drv, "main", "t", &["delete from t where id = 5".into(), "delete from t where g = 1".into()]);
        assert!(wide.error.as_deref().unwrap().contains("2 строк"), "{:?}", wide.error);
        assert_eq!(all(&mut drv), vec!["1:x:1", "2:b:1", "4:d:2", "5:e:3"]);

        // The row was already deleted or changed (condition on the old value) — nothing is deleted.
        let gone = apply_changes(&mut drv, "main", "t", &["delete from t where id = 5".into(), "delete from t where id = 3".into()]);
        assert!(gone.error.unwrap().contains("строка не найдена"));
        let changed = apply_changes(&mut drv, "main", "t", &["delete from t where id = 2 and v = 'old'".into()]);
        assert!(changed.error.unwrap().contains("строка не найдена"));
        assert_eq!(all(&mut drv), vec!["1:x:1", "2:b:1", "4:d:2", "5:e:3"]);
        assert!(!drv.in_transaction().unwrap());

        // Without WHERE (or with WHERE only in a comment or a string) and any other statements are not executed at all.
        for evil in [
            "delete from t",
            "delete from t -- where id = 1",
            "delete from t /* where */",
            "update t set v = 'where'",
            // INSERT — only a single row from VALUES.
            "insert into t select * from t",
            "insert into t (id, v, g) values (1, 'x', 1) on conflict (id) do update set v = 'where'",
            "insert into t set id = 9",
            "insert into t default values; delete from t where id = 1",
            "insert into t values (9, 'a', 9) -- ",
            "drop table t",
            "with x as (select 1) delete from t where id = 1",
            "",
        ] {
            let out = apply_changes(&mut drv, "main", "t", &["delete from t where id = 5".into(), evil.into()]);
            assert!(out.error.as_deref().is_some_and(|e| e.contains("ожидался UPDATE или DELETE")), "{evil}: {:?}", out.error);
        }
        assert_eq!(all(&mut drv), vec!["1:x:1", "2:b:1", "4:d:2", "5:e:3"]);

        // Cascade: the database itself deletes related rows (ON DELETE CASCADE), the counter sees only the table row.
        drv.execute("create table child(id integer primary key, t_id integer references t(id) on delete cascade)", 0, usize::MAX).unwrap();
        drv.execute("create table keep(id integer primary key, t_id integer references t(id) on delete restrict)", 0, usize::MAX).unwrap();
        drv.execute("insert into child values (10, 1), (11, 1), (12, 2)", 0, usize::MAX).unwrap();
        drv.execute("insert into keep values (20, 4)", 0, usize::MAX).unwrap();
        let cascade = apply_changes(&mut drv, "main", "t", &["delete from t where id = 1".into()]);
        assert!(cascade.error.is_none(), "{:?}", cascade.error);
        assert_eq!(rows(&mut drv, "select id from child order by id"), vec!["12"]);
        // RESTRICT: the database refuses — the previous deletion is rolled back too.
        let restricted = apply_changes(&mut drv, "main", "t", &["delete from t where id = 5".into(), "delete from t where id = 4".into()]);
        assert!(restricted.error.as_deref().unwrap().contains("Запрос 2 из 2"), "{:?}", restricted.error);
        assert_eq!(all(&mut drv), vec!["2:b:1", "4:d:2", "5:e:3"]);

        // Inside a user transaction the deletion stays uncommitted.
        drv.execute("begin", 0, usize::MAX).unwrap();
        let nested = apply_changes(&mut drv, "main", "t", &["delete from t where id = 5".into()]);
        assert!(nested.error.is_none() && nested.note.is_some(), "{:?}", nested.error);
        assert!(drv.in_transaction().unwrap());
        drv.execute("rollback", 0, usize::MAX).unwrap();
        assert_eq!(all(&mut drv), vec!["2:b:1", "4:d:2", "5:e:3"]);
    }

    #[test]
    fn mysql_matched_rows_from_info() {
        assert_eq!(mysql::rows_matched("Rows matched: 1  Changed: 0  Warnings: 0"), Some(1));
        assert_eq!(mysql::rows_matched("Rows matched: 0  Changed: 0  Warnings: 0"), Some(0));
        assert_eq!(mysql::rows_matched(""), None);
    }

    #[test]
    fn conflict_rolls_back_batch_and_schema_is_bound_at_read() {
        use crate::edit::{EditTarget, parse_source};
        use std::collections::BTreeMap;

        let mut drv = sqlite::SqliteDriver::open(":memory:", false).unwrap();
        let select = "select id, name from items order by id";
        let script = [
            "create table items(id integer primary key, name text collate nocase, qty integer)",
            "insert into items values(1,'one',0),(2,'two',0)",
            select,
            "create temp table items(id integer primary key, name text, qty integer)",
            "insert into temp.items values(1,'one',0),(2,'two',0)",
        ]
        .map(String::from);
        let out = run_script(&mut drv, &script, 0);
        assert!(out.error.is_none(), "{:?}", out.error);
        let rs = &out.sets[2];
        assert_eq!(rs.source_schema.as_deref(), Some("main"));
        assert!(check_replay(&mut drv, select, rs.source_schema.as_deref()).is_err());
        let cols = drv.columns("main", "items").unwrap();
        let target = EditTarget::build(Dialect::Sqlite, "main", &parse_source(select, Dialect::Sqlite).unwrap(), &rs.columns, &cols).unwrap();
        let edits = BTreeMap::from([((0, 1), Some("a".into())), ((1, 1), Some("b".into()))]);
        let updates = target.statements(rs, &edits);
        drv.execute("update main.items set name='TWO' where id=2", 0, 0).unwrap();
        let failed = apply_changes(&mut drv, "main", "items", &updates);
        assert!(failed.error.is_some());
        assert_eq!(drv.execute("select name from main.items where id=1", 0, 10).unwrap().rows[0][0].as_deref(), Some("one"));
        drv.execute("update main.items set name='two', qty=3 where id=2", 0, 0).unwrap();
        assert!(apply_changes(&mut drv, "main", "items", &updates).error.is_none());
        let row = drv.execute("select m.name, m.qty, t.name from main.items m join temp.items t using(id) where id=2", 0, 1).unwrap();
        assert_eq!(row.rows[0], [Some("b".into()), Some("3".into()), Some("two".into())]);
    }

    #[test]
    fn returning_result_is_never_executed_by_page_or_count() {
        let mut drv = sqlite::SqliteDriver::open(":memory:", false).unwrap();
        let q = "update items set qty = qty + 1 returning qty";
        let out = run_script(&mut drv, &["create table items(qty integer)", "insert into items values(0)", q].map(String::from), 5);
        assert!(out.error.is_none());
        assert!(!out.sets[2].replayable);
        let (tx, rx) = channel();
        tx.send(Request::Page { req: 1, sql: q.into(), skip: 0, max_rows: 10, source_schema: None, schema: None }).unwrap();
        tx.send(Request::Count { req: 2, sql: q.into(), source_schema: None, schema: None }).unwrap();
        drop(tx);
        serve(&mut drv, &rx, &ServeOpts::default(), |_, reply, _| match reply {
            Ok(Payload::Exec(out)) => assert!(out.error.is_some()),
            Err(_) => (),
            _ => panic!("re-running the query must be rejected"),
        });
        assert_eq!(drv.execute("select qty from items", 0, 1).unwrap().rows[0][0].as_deref(), Some("1"));
    }

    /// The whole edit chain on a real database: query → table and schema from the server → matching columns →
    /// UPDATE → transaction → data in the database.
    #[test]
    fn edit_chain_end_to_end_with_sqlite() {
        use crate::edit::{EditTarget, parse_source};
        use crate::sql::Dialect;
        use std::collections::BTreeMap;

        let mut drv = sqlite::SqliteDriver::open(":memory:", false).unwrap();
        for q in [
            "create table books(id integer primary key, user_id integer not null, title text not null, price numeric(10,2), \
             in_stock boolean not null default 1, published date, meta json)",
            "insert into books values (1, 7, 'Первая', 99, 1, '2024-01-01', '{\"pages\": 100}'), \
             (2, 7, 'Вторая', 129, 1, null, null), (3, 8, 'Чужая', 50, 0, null, null)",
        ] {
            drv.execute(q, 0, usize::MAX).unwrap();
        }
        let d = Dialect::Sqlite;
        let sql = "select * from books where user_id = 7 order by id";
        let rs = run_script(&mut drv, &[sql.into()], 0).sets.pop().unwrap();

        // Metadata — the same way the application asks for it: the server determines the schema.
        let (tx, rx) = channel();
        tx.send(Request::TableMeta { req: 1, schema: rs.source_schema.clone().unwrap(), table: "books".into() }).unwrap();
        drop(tx);
        let mut got = Vec::new();
        serve(&mut drv, &rx, &ServeOpts::default(), |_, res, _| got.push(res));
        let Ok(Payload::TableMeta(schema, cols, true)) = got.remove(0) else { panic!("expected table columns") };
        assert_eq!(schema, "main");
        let q = parse_source(sql, d).unwrap();
        let target = EditTarget::build(d, &schema, &q, &rs.columns, &cols).unwrap();

        let tricky = "Кавычка ' и обратная \\ черта; DROP TABLE books; --";
        let mut edits = BTreeMap::new();
        edits.insert((0, 2), Some(tricky.to_string())); // title
        edits.insert((0, 3), Some("109.5".to_string())); // price
        edits.insert((0, 4), Some("0".to_string())); // in_stock
        edits.insert((0, 5), Some("2024-03-21".to_string())); // published
        edits.insert((1, 6), Some("{\"pages\": 250}".to_string())); // meta
        edits.insert((1, 3), None); // price → NULL
        let stmts = target.statements(&rs, &edits);
        assert_eq!(stmts.len(), 2, "one row — one UPDATE");
        let out = apply_changes(&mut drv, "main", "books", &stmts);
        assert!(out.error.is_none(), "{:?}\n{stmts:#?}", out.error);

        let now = drv.execute("select title, price, in_stock, published, meta from books order by id", 0, usize::MAX).unwrap().rows;
        assert_eq!(
            now[0],
            vec![Some(tricky.into()), Some("109.5".into()), Some("0".into()), Some("2024-03-21".into()), Some("{\"pages\": 100}".into())]
        );
        assert_eq!(now[1], vec![Some("Вторая".into()), None, Some("1".into()), None, Some("{\"pages\": 250}".into())]);
        assert_eq!(now[2], vec![Some("Чужая".into()), Some("50".into()), Some("0".into()), None, None], "the other user's row is untouched");
        assert_eq!(drv.execute("select count(*) from books", 0, usize::MAX).unwrap().rows[0][0].as_deref(), Some("3"));

        // A key substituted via an alias — editing is forbidden before any queries.
        let alias = "select user_id as id, title from books";
        let mut rs2 = drv.execute(alias, 0, usize::MAX).unwrap();
        rs2.sql = alias.into();
        let err = EditTarget::build(d, "main", &parse_source(alias, d).unwrap(), &rs2.columns, &cols).unwrap_err();
        assert!(err.contains("«id»"), "{err}");

        // A temporary table with the same name shadows main — take the same schema as SELECT does.
        drv.execute("create temp table books(id integer primary key, title text)", 0, usize::MAX).unwrap();
        assert_eq!(drv.resolve_schema("books").unwrap(), "temp");
    }

    #[test]
    fn previews() {
        assert_eq!(bytes_preview(&[0xde, 0xad]), "0xDEAD");
        assert_eq!(bytes_to_cell(b"ok"), "ok");
        assert!(bytes_to_cell(&[0xff; 40]).ends_with("(40 байт)"));
    }

    fn console() -> Option<ConsoleRun> {
        Some(ConsoleRun::default())
    }

    fn exec_req(req: ReqId, sql: &str, console: Option<ConsoleRun>) -> Request {
        Request::Execute { req, statements: vec![sql.into()], max_rows: 100, console }
    }

    #[test]
    fn idle_session_closes_unless_a_transaction_is_open() {
        let mut drv = sqlite::SqliteDriver::open(":memory:", false).unwrap();
        let idle = Duration::from_millis(80);
        let opts = ServeOpts { idle_close: Some(idle), keep_alive: Some(Duration::from_millis(20)), ..Default::default() };
        let (_tx, rx) = channel::<Request>();
        let started = Instant::now();
        assert_eq!(serve(&mut drv, &rx, &opts, |_, _, _| {}), ServeEnd::Idle(idle));
        assert!(started.elapsed() >= idle);
        assert!(ServeEnd::Idle(idle).reason().is_some() && ServeEnd::Closed.reason().is_none());

        // The transaction is open — the session waits until it is closed.
        let (tx, rx) = channel();
        tx.send(exec_req(1, "begin", console())).unwrap();
        let closer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(tx);
        });
        let mut in_tx = None;
        let end = serve(&mut drv, &rx, &opts, |_, r, _| {
            if let Ok(Payload::Exec(o)) = r {
                in_tx = o.in_tx;
            }
        });
        closer.join().unwrap();
        assert_eq!(end, ServeEnd::Closed);
        assert_eq!(in_tx, Some(true), "BEGIN from the console — report the open transaction");
    }

    fn manual_console() -> Option<ConsoleRun> {
        Some(ConsoleRun { manual: true, ..Default::default() })
    }

    #[test]
    fn manual_transactions_wrap_console_statements_only() {
        let mut drv = sqlite::SqliteDriver::open(":memory:", false).unwrap();
        drv.execute("create table t(v integer)", 0, usize::MAX).unwrap();
        let (tx, rx) = channel();
        tx.send(exec_req(1, "insert into t values (1)", manual_console())).unwrap();
        tx.send(exec_req(2, "rollback", manual_console())).unwrap();
        tx.send(exec_req(3, "insert into t values (2)", manual_console())).unwrap();
        tx.send(exec_req(4, "commit", manual_console())).unwrap();
        // Not from the console (table tab data) — without BEGIN.
        tx.send(exec_req(5, "insert into t values (3)", None)).unwrap();
        // VACUUM cannot run in a transaction — do not wrap it.
        tx.send(exec_req(6, "vacuum", manual_console())).unwrap();
        // The mode belongs to the request: an autocommit console in the same session does not open a transaction.
        tx.send(exec_req(7, "insert into t values (4)", console())).unwrap();
        drop(tx);
        let mut got = Vec::new();
        serve(&mut drv, &rx, &ServeOpts::default(), |req, r, _| match r {
            Ok(Payload::Exec(o)) => got.push((req, o.in_tx, o.error)),
            other => panic!("{req}: {:?}", other.err()),
        });
        assert_eq!(got[0], (1, Some(true), None), "INSERT in manual mode opens a transaction");
        assert_eq!(got[1], (2, Some(false), None));
        assert_eq!(got[2], (3, Some(true), None));
        assert_eq!(got[3], (4, Some(false), None));
        assert_eq!(got[4], (5, None, None));
        assert_eq!(got[5], (6, Some(false), None));
        assert_eq!(got[6], (7, None, None), "autocommit: the transaction state did not change — do not ask");
        assert!(!drv.in_transaction().unwrap());
        let rows = drv.execute("select v from t order by v", 0, usize::MAX).unwrap().rows;
        assert_eq!(rows, vec![vec![Some("2".into())], vec![Some("3".into())], vec![Some("4".into())]], "only the first insert was rolled back");
    }

    /// Manual commit of table edits: the transaction stays open until it is finished;
    /// an error rolls back everything, the transaction does not stay dangling.
    #[test]
    fn manual_apply_keeps_the_transaction_open() {
        let mut drv = sqlite_with("(1, 'a'), (2, 'b')");
        let ok = apply_changes_tx(&mut drv, "main", "t", &["update t set v = 'x' where id = 1".into()], &[], true);
        assert!(ok.error.is_none(), "{:?}", ok.error);
        assert!(ok.note.as_deref().is_some_and(|n| n.contains("COMMIT")), "the user must know the changes are not committed");
        assert!(drv.in_transaction().unwrap(), "COMMIT was not executed");
        // The next write in the same transaction — through a savepoint, the transaction is still open.
        let more = apply_changes_tx(&mut drv, "main", "t", &["update t set v = 'y' where id = 2".into()], &[], true);
        assert!(more.error.is_none() && drv.in_transaction().unwrap());
        drv.execute("rollback", 0, usize::MAX).unwrap();
        assert_eq!(sqlite_rows(&mut drv), ["1:a", "2:b"], "ROLLBACK undid both writes");

        let bad = apply_changes_tx(
            &mut drv,
            "main",
            "t",
            &["update t set v = 'z' where id = 1".into(), "update t set v = 'z' where id = 9".into()],
            &[],
            true,
        );
        assert!(bad.error.is_some());
        assert!(!drv.in_transaction().unwrap(), "the transaction we opened was rolled back entirely");
        assert_eq!(sqlite_rows(&mut drv), ["1:a", "2:b"]);

        // Through a session: the reply reports the open transaction, the next console run sees it.
        let (tx, rx) = channel();
        let apply = |req, manual| Request::Apply {
            req,
            statements: vec!["update t set v = 'w' where id = 1".into()],
            target: ("main".into(), "t".into()),
            reread: vec![],
            fetch: vec![],
            manual,
        };
        tx.send(apply(1, true)).unwrap();
        tx.send(exec_req(2, "select count(*) from t", console())).unwrap();
        tx.send(exec_req(3, "commit", console())).unwrap();
        tx.send(apply(4, false)).unwrap();
        drop(tx);
        let mut got = Vec::new();
        serve(&mut drv, &rx, &ServeOpts::default(), |req, r, _| match r {
            Ok(Payload::Exec(o)) => got.push((req, o.in_tx, o.error)),
            other => panic!("{req}: {:?}", other.err()),
        });
        assert_eq!(got[0], (1, Some(true), None));
        assert_eq!(got[1], (2, Some(true), None), "the console in the same session learns that a transaction is open");
        assert_eq!(got[2], (3, Some(false), None));
        assert_eq!(got[3], (4, Some(false), None), "autocommit: written and committed");
        assert!(!drv.in_transaction().unwrap());
        assert_eq!(sqlite_rows(&mut drv), ["1:w", "2:b"]);
    }

    #[test]
    fn read_only_session_refuses_writes() {
        let dir = std::env::temp_dir().join(format!("rowjoin-ro-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ro.db");
        std::fs::remove_file(&path).ok();
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch("create table t(id integer primary key, v text); insert into t values (1, 'a')")
            .unwrap();
        let mut cfg = ConnectionConfig::sqlite(1, &path.display().to_string());
        cfg.options.read_only = true;
        let mut s = open_session(&ConnectSpec::new(cfg.clone(), String::new())).unwrap();
        let drv = s.drv.as_mut();
        assert_eq!(drv.execute("select v from t", 0, 10).unwrap().rows, vec![vec![Some("a".into())]]);
        assert!(drv.execute("insert into t values (2, 'b')", 0, 10).is_err());
        let (tx, rx) = channel();
        tx.send(Request::Apply {
            req: 1,
            statements: vec!["update t set v = 'x' where id = 1".into()],
            target: ("main".into(), "t".into()),
            reread: vec![],
            fetch: vec![],
            manual: false,
        })
        .unwrap();
        drop(tx);
        let mut err = None;
        serve(drv, &rx, &ServeOpts::new(&cfg.options), |_, r, _| {
            if let Ok(Payload::Exec(o)) = r {
                err = o.error;
            }
        });
        assert_eq!(err.as_deref(), Some(t!("db-read-only").as_str()));
        // No file — in read-only mode it is not created.
        cfg.path = dir.join("missing.db").display().to_string();
        assert!(open_session(&ConnectSpec::new(cfg, String::new())).is_err());
        assert!(!dir.join("missing.db").exists());
    }

    #[test]
    fn startup_script_runs_in_every_session_and_its_error_fails_the_connection() {
        let mut cfg = ConnectionConfig::sqlite(1, ":memory:");
        cfg.options.startup_script = "create temp table hello(v text);\ninsert into hello values ('привет');".into();
        let mut s = open_session(&ConnectSpec::new(cfg.clone(), String::new())).unwrap();
        assert_eq!(s.drv.execute("select v from hello", 0, 10).unwrap().rows, vec![vec![Some("привет".into())]]);
        cfg.options.startup_script = "select 1;\nselect * from nowhere".into();
        let e = open_session(&ConnectSpec::new(cfg, String::new())).err().unwrap();
        assert!(e.contains("select * from nowhere") && e.contains("nowhere"), "{e}");
    }

    #[test]
    fn tunnel_is_required_when_ssh_is_on() {
        let mut cfg = ConnectionConfig::new(1, DriverKind::Postgres);
        cfg.ssh.enabled = true;
        cfg.ssh.config = Some(5);
        let e = open_session(&ConnectSpec::new(cfg, String::new())).err().unwrap();
        assert_eq!(e, t!("ssh-config-missing"));
    }

    #[test]
    fn serve_opts_follow_connection_options() {
        let mut o = ConnOptions::default();
        let s = ServeOpts::new(&o);
        assert!(!s.read_only && s.keep_alive.is_none() && s.idle_close.is_none());
        o.read_only = true;
        o.keep_alive = true;
        o.keep_alive_secs = 60;
        o.auto_disconnect = true;
        o.auto_disconnect_secs = 0;
        let s = ServeOpts::new(&o);
        assert!(s.read_only);
        assert_eq!(s.keep_alive, Some(Duration::from_secs(60)));
        assert_eq!(s.idle_close, None, "0 seconds — do not close");
    }

    // ───────────── write edge cases (SQLite; the same on live servers — in live_tests) ─────────────

    fn sqlite_with(rows: &str) -> sqlite::SqliteDriver {
        let mut drv = sqlite::SqliteDriver::open(":memory:", false).unwrap();
        drv.execute("create table t(id integer primary key, v text)", 0, usize::MAX).unwrap();
        drv.execute(&format!("insert into t values {rows}"), 0, usize::MAX).unwrap();
        drv
    }

    fn sqlite_rows(drv: &mut sqlite::SqliteDriver) -> Vec<String> {
        let rows = drv.execute("select id, v from t order by id", 0, usize::MAX).unwrap().rows;
        rows.into_iter().map(|r| r.into_iter().map(|c| c.unwrap_or_else(|| "∅".into())).collect::<Vec<_>>().join(":")).collect()
    }

    /// Last line of defence: if a statement turned out to contain a second statement (a value escaped its literal),
    /// a comment, or WHERE only in a nested SELECT, the batch is not executed at all. PostgreSQL and MySQL
    /// would execute all statements in the string, while the "exactly one row" check would see only the first.
    #[test]
    fn apply_changes_refuses_smuggled_statements() {
        let mut drv = sqlite_with("(1, 'a'), (2, 'b')");
        for evil in [
            "update t set v = 'x' where id = 1; delete from t",
            "update t set v = 'x' where id = 1;",
            "delete from t where id = 1; drop table t",
            "update t set v = 'x' where id = 1 -- хвост",
            "update t set v = 'x' /* где-то */ where id = 1",
            "update t set v = (select 'x' where 1 = 1)",
            "delete from t where id in (select id from t where 1 = 1) or (1 = 1",
            "update t set v = 'x' where id = 1)",
            "update t set v = 'where'; where",
        ] {
            let out = apply_changes(&mut drv, "main", "t", &["update t set v = 'ok' where id = 2".into(), evil.into()]);
            assert!(out.error.as_deref().is_some_and(|e| e.contains("ожидался UPDATE или DELETE")), "{evil}: {:?}", out.error);
            assert_eq!(sqlite_rows(&mut drv), ["1:a", "2:b"], "{evil}");
        }
        // Generated statements (including with parentheses and the word WHERE in a string) pass.
        let out = apply_changes(&mut drv, "main", "t", &["UPDATE main.t\nSET v = 'where; --'\nWHERE id = 1 AND (v COLLATE BINARY = 'a')".into()]);
        assert!(out.error.is_none(), "{:?}", out.error);
        assert_eq!(sqlite_rows(&mut drv), ["1:where; --", "2:b"]);
    }

    /// Values with NUL, control characters, and "dangerous" text are written exactly as-is or not
    /// written at all (never truncated or replaced by something else).
    #[test]
    fn odd_values_are_written_exactly_or_not_at_all() {
        use crate::edit::{EditTarget, parse_source};
        use std::collections::BTreeMap;
        let d = Dialect::Sqlite;
        for v in ["a\u{0}b", "\u{0}", "конец\\", "'); DELETE FROM t; --", "\u{1b}[2J\u{7f}", "\r\n\t", "e\u{301}👨\u{200D}👩"] {
            let mut drv = sqlite_with("(1, 'a'), (2, 'b')");
            let sql = "select * from t order by id";
            let rs = run_script(&mut drv, &[sql.into()], 0).sets.pop().unwrap();
            let cols = drv.columns("main", "t").unwrap();
            let target = EditTarget::build(d, "main", &parse_source(sql, d).unwrap(), &rs.columns, &cols).unwrap();
            let mut edits = BTreeMap::new();
            edits.insert((0, 1), Some(v.to_string()));
            let out = apply_changes(&mut drv, "main", "t", &target.statements(&rs, &edits));
            let stored = drv.execute("select hex(v) from t where id = 1", 0, usize::MAX).unwrap().rows[0][0].clone().unwrap();
            let want: String = v.bytes().map(|b| format!("{b:02X}")).collect();
            match out.error {
                None => assert_eq!(stored, want, "{v:?}: something else was written"),
                Some(_) => assert_eq!(stored, "61", "{v:?}: refused, but the row changed"),
            }
            assert_eq!(sqlite_rows(&mut drv)[1], "2:b", "{v:?}: neighboring row");
        }
    }

    /// A large batch — all or nothing: a conflict in the last of thousands of statements rolls back all previous ones.
    #[test]
    fn huge_batch_is_all_or_nothing() {
        let n = 5000;
        let mut drv = sqlite::SqliteDriver::open(":memory:", false).unwrap();
        drv.execute("create table t(id integer primary key, v text)", 0, usize::MAX).unwrap();
        drv.execute(
            &format!("insert into t with recursive c(x) as (select 1 union all select x + 1 from c where x < {n}) select x, 'v' || x from c"),
            0,
            usize::MAX,
        )
        .unwrap();
        let mut stmts: Vec<String> = (1..=n).map(|i| format!("UPDATE main.t\nSET v = 'new'\nWHERE id = {i} AND v COLLATE BINARY = 'v{i}'")).collect();
        // The last row was "changed in another session" — its old value is no longer the same.
        drv.execute(&format!("update t set v = 'чужое' where id = {n}"), 0, usize::MAX).unwrap();
        let started = Instant::now();
        let out = apply_changes(&mut drv, "main", "t", &stmts);
        assert!(
            out.error.as_deref().is_some_and(|e| e.contains(&format!("Запрос {n} из {n}"))),
            "{:?}",
            out.error.map(|e| e.chars().take(200).collect::<String>())
        );
        let changed = drv.execute("select count(*) from t where v = 'new'", 0, usize::MAX).unwrap().rows[0][0].clone();
        assert_eq!(changed.as_deref(), Some("0"), "none of the {n} rows must remain changed");
        assert!(!drv.in_transaction().unwrap());
        // Without the conflict — all at once.
        stmts.pop();
        let out = apply_changes(&mut drv, "main", "t", &stmts);
        assert!(out.error.is_none(), "{:?}", out.error);
        let changed = drv.execute("select count(*) from t where v = 'new'", 0, usize::MAX).unwrap().rows[0][0].clone();
        assert_eq!(changed, Some((n - 1).to_string()));
        assert!(started.elapsed() < Duration::from_secs(30), "{:?}", started.elapsed());
    }

    /// Key shuffles in one batch: swapping two keys, a key into the value of a row deleted in the same
    /// batch — the database refuses, and no partial edit remains.
    #[test]
    fn key_shuffles_in_one_batch_never_half_apply() {
        use crate::edit::{EditTarget, parse_source};
        use std::collections::{BTreeMap, BTreeSet};
        let d = Dialect::Sqlite;
        let sql = "select * from t order by id";
        let setup = || {
            let mut drv = sqlite_with("(1, 'a'), (2, 'b'), (3, 'c')");
            let rs = run_script(&mut drv, &[sql.into()], 0).sets.pop().unwrap();
            let cols = drv.columns("main", "t").unwrap();
            let target = EditTarget::build(d, "main", &parse_source(sql, d).unwrap(), &rs.columns, &cols).unwrap();
            (drv, rs, target)
        };
        let key_edits = |pairs: &[(usize, &str)]| pairs.iter().map(|&(r, v)| ((r, 0), Some(v.to_string()))).collect::<BTreeMap<_, _>>();

        // Swap 1 ↔ 2: the first UPDATE bumps into a still-existing key.
        let (mut drv, rs, t) = setup();
        let out = apply_changes(&mut drv, "main", "t", &t.batch(&rs, &key_edits(&[(0, "2"), (1, "1")]), &BTreeSet::new(), &[]));
        assert!(out.error.is_some());
        assert_eq!(sqlite_rows(&mut drv), ["1:a", "2:b", "3:c"]);

        // A chained shift in grid row order (1 → 10, 2 → 1) goes through entirely.
        let (mut drv, rs, t) = setup();
        let out = apply_changes(&mut drv, "main", "t", &t.batch(&rs, &key_edits(&[(0, "10"), (1, "1")]), &BTreeSet::new(), &[]));
        assert!(out.error.is_none(), "{:?}", out.error);
        assert_eq!(sqlite_rows(&mut drv), ["1:b", "3:c", "10:a"]);

        // A row's key into the key of a row marked for deletion: the UPDATE goes before the DELETE → refusal, and no deletion either.
        let (mut drv, rs, t) = setup();
        let out = apply_changes(&mut drv, "main", "t", &t.batch(&rs, &key_edits(&[(0, "2")]), &BTreeSet::from([1]), &[]));
        assert!(out.error.is_some());
        assert_eq!(sqlite_rows(&mut drv), ["1:a", "2:b", "3:c"]);

        // Editing a row's key and value, then deleting the row by its new key — also impossible in one batch:
        // DELETE looks for the original values, which no longer exist.
        let (mut drv, rs, t) = setup();
        let mut edits = key_edits(&[(0, "7")]);
        edits.insert((0, 1), Some("z".into()));
        let out = apply_changes(&mut drv, "main", "t", &t.batch(&rs, &edits, &BTreeSet::new(), &[]));
        assert!(out.error.is_none(), "{:?}", out.error);
        let out = apply_changes(&mut drv, "main", "t", &t.batch(&rs, &BTreeMap::new(), &BTreeSet::from([0]), &[]));
        assert!(out.error.as_deref().is_some_and(|e| e.contains("строка не найдена")), "the grid is stale: {:?}", out.error);
        assert_eq!(sqlite_rows(&mut drv), ["2:b", "3:c", "7:z"]);
    }
}
