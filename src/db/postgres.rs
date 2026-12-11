//! PostgreSQL through tokio-postgres (simple query protocol).
//!
//! The text protocol returns any value as a string in PostgreSQL's canonical form —
//! there is no need to decode every type (numeric, arrays, intervals, json...).
//! Rows are read as a stream: rows beyond the limit are discarded without using memory.

use super::{
    Canceller, Cell, ColumnInfo, Driver, ForeignKey, Generated, IndexInfo, ResultSet, RoutineInfo, RoutineKind, SequenceInfo, SourceOf, TableInfo,
    TableKind, TriggerInfo, err,
};
use crate::config::{ConnectionConfig, SslMode};
use crate::sql::{self, Dialect};
use futures_util::{StreamExt, pin_mut};
use postgres_native_tls::MakeTlsConnector;
use std::net::SocketAddr;
use std::time::Duration;
use tokio_postgres::config::SslMode as PgSsl;
use tokio_postgres::error::SqlState;
use tokio_postgres::{Client, Config, NoTls, SimpleQueryMessage};

pub struct PgDriver {
    rt: tokio::runtime::Runtime,
    client: Client,
    tls: Option<MakeTlsConnector>,
    /// The user opened a transaction themselves (BEGIN) — tracked from the executed queries.
    in_tx: bool,
}

const CURSOR: &str = "rowjoin_cursor";
const SAVEPOINT: &str = "rowjoin_savepoint";

/// Cursor commands: skip `skip` rows and read `fetch` (None means all remaining rows).
pub fn fetch_commands(skip: usize, fetch: Option<usize>) -> String {
    let mut c = String::new();
    if skip > 0 {
        c.push_str(&format!("MOVE FORWARD {skip} IN {CURSOR};\n"));
    }
    match fetch {
        Some(n) => c.push_str(&format!("FETCH FORWARD {n} FROM {CURSOR};")),
        None => c.push_str(&format!("FETCH ALL FROM {CURSOR};")),
    }
    c
}

/// SQL for working with a query through a server-side cursor (`commands` are FETCH/MOVE).
/// Outside a transaction the cursor lives in its own short transaction, inside a user transaction
/// under a savepoint, so that an error does not break the user's transaction.
/// Returns the text and the length of the service prefix (for recomputing the error position).
pub fn cursor_script(q: &str, commands: &str, in_user_tx: bool) -> (String, usize) {
    let (open, close) = if in_user_tx {
        (format!("SAVEPOINT {SAVEPOINT};\n"), format!("RELEASE SAVEPOINT {SAVEPOINT};"))
    } else {
        ("BEGIN;\n".to_string(), "COMMIT;".to_string())
    };
    let prefix = format!("{open}DECLARE {CURSOR} NO SCROLL CURSOR FOR\n");
    // A newline before `;` — in case the query ends with a line comment.
    let script = format!("{prefix}{q}\n;\n{commands}\nCLOSE {CURSOR};\n{close}");
    (script, prefix.chars().count())
}

thread_local! {
    /// Where in the query the error of the last failed call is (characters from the start of the query, zero-based) — see `Driver::error_position`.
    static LAST_POS: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

fn pg_err(e: tokio_postgres::Error) -> String {
    pg_err_at(e, 0)
}

/// Error text; `offset` is how many characters of service SQL precede the user's query.
fn pg_err_at(e: tokio_postgres::Error, offset: usize) -> String {
    let Some(db) = e.as_db_error() else {
        // For connection errors, the useful cause is in `source()`.
        let mut msg = e.to_string();
        let mut src = std::error::Error::source(&e);
        while let Some(s) = src {
            msg.push_str(&format!(": {s}"));
            src = s.source();
        }
        return msg;
    };
    let mut msg = format!("{}: {}", db.severity(), db.message());
    if let Some(d) = db.detail() {
        msg.push_str(&format!("\n{}", t!("db-pg-detail", detail = d.to_string())));
    }
    if let Some(h) = db.hint() {
        msg.push_str(&format!("\n{}", t!("db-pg-hint", hint = h.to_string())));
    }
    let mut at = None;
    if let Some(tokio_postgres::error::ErrorPosition::Original(p)) = db.position() {
        let p = *p as usize;
        let p = if p > offset { p - offset } else { p };
        msg.push_str(&format!("\n{}", t!("db-pg-position", position = p)));
        at = p.checked_sub(1);
    }
    LAST_POS.set(at);
    msg.push_str(&format!("\nSQL state: {}", db.code().code()));
    msg
}

impl PgDriver {
    /// `via` is the local address of the SSH tunnel: connect to it, while the host name is kept for certificate verification.
    pub fn connect(cfg: &ConnectionConfig, password: &str, key_password: &str, via: Option<SocketAddr>) -> Result<Self, String> {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(err)?;
        let mut pc = Config::new();
        pc.host(cfg.host.trim());
        match via {
            Some(a) => pc.hostaddr(a.ip()).port(a.port()),
            None => pc.port(cfg.port),
        };
        pc.user(&cfg.user)
            .dbname(if cfg.database.is_empty() { "postgres" } else { &cfg.database })
            .application_name("RowJoin")
            .connect_timeout(Duration::from_secs(10));
        if !password.is_empty() {
            pc.password(password);
        }
        let (client, tls) = match cfg.ssl {
            SslMode::Disable => {
                pc.ssl_mode(PgSsl::Disable);
                let (client, conn) = rt.block_on(pc.connect(NoTls)).map_err(pg_err)?;
                rt.spawn(conn);
                (client, None)
            }
            mode => {
                pc.ssl_mode(if mode == SslMode::Prefer { PgSsl::Prefer } else { PgSsl::Require });
                let tls = MakeTlsConnector::new(super::tls::connector(cfg, key_password)?);
                let (client, conn) = rt.block_on(pc.connect(tls.clone())).map_err(pg_err)?;
                rt.spawn(conn);
                (client, Some(tls))
            }
        };
        Ok(Self { rt, client, tls, in_tx: false })
    }

    fn rows(&mut self, q: &str) -> Result<Vec<Vec<Cell>>, String> {
        Ok(self.execute(q, 0, usize::MAX)?.rows)
    }

    fn lit(s: &str) -> String {
        sql::quote_literal(Dialect::Postgres, s)
    }

    /// Server version number (`server_version_num`: 170002 etc.); 0 means it could not be learned.
    fn version_num(&mut self) -> Result<u32, String> {
        Ok(self.rows("SELECT current_setting('server_version_num')")?.first().and_then(|r| r[0].as_deref()?.parse().ok()).unwrap_or(0))
    }

    /// The first cell of the first row.
    fn scalar(&mut self, q: &str) -> Result<Option<String>, String> {
        Ok(self.rows(q)?.into_iter().next().and_then(|r| r.into_iter().next().flatten()))
    }
    /// A plain simple query; rows beyond `max_rows` are discarded (but the server still sends them).
    fn run_simple(&mut self, q: &str, skip: usize, max_rows: usize) -> Result<ResultSet, String> {
        let client = &self.client;
        self.rt.block_on(async move {
            let stream = client.simple_query_raw(q).await.map_err(pg_err)?;
            pin_mut!(stream);
            let mut rs = ResultSet::default();
            let mut skipped = 0usize;
            while let Some(msg) = stream.next().await {
                match msg {
                    Ok(SimpleQueryMessage::RowDescription(cols)) => {
                        rs.columns = cols.iter().map(|c| c.name().to_string()).collect();
                    }
                    Ok(SimpleQueryMessage::Row(row)) => {
                        if skipped < skip {
                            skipped += 1;
                            continue;
                        }
                        if rs.rows.len() < max_rows {
                            if rs.columns.is_empty() {
                                rs.columns = row.columns().iter().map(|c| c.name().to_string()).collect();
                            }
                            rs.rows.push((0..row.columns().len()).map(|i| row.get(i).map(str::to_string)).collect());
                        } else {
                            rs.truncated = true;
                        }
                    }
                    Ok(SimpleQueryMessage::CommandComplete(n)) => {
                        if rs.is_query() {
                            rs.total_rows = Some(n);
                        } else {
                            rs.affected = Some(n);
                        }
                    }
                    Ok(_) => {}
                    Err(e) => {
                        // A cancellation after the limit has already been reached is not an error.
                        if rs.truncated && e.code() == Some(&SqlState::QUERY_CANCELED) {
                            break;
                        }
                        return Err(pg_err(e));
                    }
                }
            }
            Ok(rs)
        })
    }

    /// Reads a page through a server-side cursor: the server does not send skipped or extra rows.
    /// `Ok(None)` means a cursor is not supported for this query.
    fn run_cursor(&mut self, q: &str, skip: usize, max_rows: usize) -> Result<Option<ResultSet>, String> {
        let fetch = (max_rows != usize::MAX).then(|| max_rows + 1);
        Ok(self.run_in_cursor(q, &fetch_commands(skip, fetch))?.map(|(mut rs, _)| {
            if rs.rows.len() > max_rows {
                rs.rows.truncate(max_rows);
                rs.truncated = true;
            }
            rs
        }))
    }

    /// Executes `commands` on the cursor for a query. Returns the rows and the largest number
    /// from the server replies (for MOVE — how many rows were passed). `Ok(None)` means the cursor is not supported.
    fn run_in_cursor(&mut self, q: &str, commands: &str) -> Result<Option<(ResultSet, u64)>, String> {
        let in_user_tx = self.in_tx;
        let (script, offset) = cursor_script(q, commands, in_user_tx);
        let client = &self.client;
        let out = self.rt.block_on(async move {
            let stream = client.simple_query_raw(&script).await?;
            pin_mut!(stream);
            let mut rs = ResultSet::default();
            let mut done = 0u64;
            while let Some(msg) = stream.next().await {
                match msg? {
                    SimpleQueryMessage::CommandComplete(n) => done = done.max(n),
                    SimpleQueryMessage::RowDescription(cols) => {
                        rs.columns = cols.iter().map(|c| c.name().to_string()).collect();
                    }
                    SimpleQueryMessage::Row(row) => {
                        if rs.columns.is_empty() {
                            rs.columns = row.columns().iter().map(|c| c.name().to_string()).collect();
                        }
                        rs.rows.push((0..row.columns().len()).map(|i| row.get(i).map(str::to_string)).collect());
                    }
                    _ => {}
                }
            }
            Ok::<_, tokio_postgres::Error>((rs, done))
        });
        match out {
            Ok(r) => Ok(Some(r)),
            Err(e) => {
                let cleanup =
                    if in_user_tx { format!("ROLLBACK TO SAVEPOINT {SAVEPOINT}; RELEASE SAVEPOINT {SAVEPOINT};") } else { "ROLLBACK;".to_string() };
                let _ = self.run_simple(&cleanup, 0, 0);
                if e.code() == Some(&SqlState::FEATURE_NOT_SUPPORTED) {
                    return Ok(None);
                }
                Err(pg_err_at(e, offset))
            }
        }
    }
}

/// When a trigger fires — from the bits of `pg_trigger.tgtype`: "BEFORE INSERT OR UPDATE".
fn pg_trigger_event(t: u16) -> String {
    let timing = if t & 2 != 0 {
        "BEFORE"
    } else if t & 64 != 0 {
        "INSTEAD OF"
    } else {
        "AFTER"
    };
    let events: Vec<&str> =
        [(4, "INSERT"), (16, "UPDATE"), (8, "DELETE"), (32, "TRUNCATE")].into_iter().filter(|(b, _)| t & b != 0).map(|(_, e)| e).collect();
    format!("{timing} {}", events.join(" OR "))
}

impl Driver for PgDriver {
    fn dialect(&self) -> Dialect {
        Dialect::Postgres
    }
    fn error_position(&mut self) -> Option<usize> {
        LAST_POS.take()
    }
    fn is_base_table(&mut self, schema: &str, table: &str) -> Result<bool, String> {
        let lit = |s: &str| sql::quote_literal(Dialect::Postgres, s);
        let q = format!(
            "SELECT c.relkind::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = {} AND c.relname = {}",
            lit(schema),
            lit(table)
        );
        // r — table, p — partitioned, f — foreign (an FDW writes to its own table).
        Ok(self.rows(&q)?.first().and_then(|r| r[0].clone()).is_some_and(|k| matches!(k.as_str(), "r" | "p" | "f")))
    }
    fn check_edit_table(&mut self, _schema: &str, _table: &str) -> Result<(), String> {
        // Edit text is sent in UTF-8. After SET client_encoding = 'WIN1251' the server would read its bytes
        // as WIN1251 characters and write mojibake, without saying anything.
        let enc = self.rows("SELECT current_setting('client_encoding')")?.first().and_then(|r| r[0].clone()).unwrap_or_default();
        if !enc.eq_ignore_ascii_case("UTF8") {
            return Err(t!("db-edit-session-encoding", encoding = format!("client_encoding = {enc}"), fix = "RESET client_encoding"));
        }
        Ok(())
    }
    fn server_version(&mut self) -> String {
        match self.rows("SHOW server_version") {
            Ok(r) => format!("PostgreSQL {}", r.first().and_then(|r| r[0].clone()).unwrap_or_default()),
            Err(_) => "PostgreSQL".into(),
        }
    }

    fn execute(&mut self, q: &str, skip: usize, max_rows: usize) -> Result<ResultSet, String> {
        let res = if sql::is_row_query(q) && (max_rows != usize::MAX || skip > 0) {
            match self.run_cursor(q, skip, max_rows)? {
                Some(rs) => Ok(rs),
                // A cursor is not supported for such a query (e.g. WITH ... DELETE) — execute it as-is.
                None => self.run_simple(q, skip, max_rows),
            }
        } else {
            self.run_simple(q, skip, max_rows)
        };
        if let Some(open) = sql::tx_effect(q)
            && (res.is_ok() || !open)
        {
            self.in_tx = open;
        }
        res
    }

    fn count_rows(&mut self, q: &str) -> Result<u64, String> {
        if !sql::is_row_query(q) {
            return Err(t!("db-not-countable"));
        }
        // MOVE FORWARD ALL walks all rows on the server and reports their number, sending nothing back.
        match self.run_in_cursor(q, &format!("MOVE FORWARD ALL IN {CURSOR};"))? {
            Some((_, n)) => Ok(n),
            None => Ok(self.run_simple(q, 0, 0)?.total_rows.unwrap_or(0)),
        }
    }

    fn schemas(&mut self) -> Result<Vec<String>, String> {
        let r = self.rows(
            "SELECT nspname FROM pg_catalog.pg_namespace \
             WHERE nspname !~ '^pg_' AND nspname <> 'information_schema' ORDER BY nspname",
        )?;
        Ok(r.into_iter().filter_map(|r| r[0].clone()).collect())
    }

    fn default_schema(&mut self) -> Option<String> {
        self.rows("SELECT current_schema()").ok()?.first()?.first()?.clone()
    }

    fn tables(&mut self, schema: &str) -> Result<Vec<TableInfo>, String> {
        let q = format!(
            "SELECT c.relname, c.relkind FROM pg_catalog.pg_class c \
             JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = {} AND c.relkind IN ('r','p','v','m','f') AND NOT c.relispartition \
             ORDER BY c.relname",
            Self::lit(schema)
        );
        Ok(self
            .rows(&q)?
            .into_iter()
            .map(|r| TableInfo {
                name: r[0].clone().unwrap_or_default(),
                kind: match r[1].as_deref() {
                    Some("v") => TableKind::View,
                    Some("m") => TableKind::MatView,
                    Some("f") => TableKind::Foreign,
                    _ => TableKind::Table,
                },
            })
            .collect())
    }

    fn columns(&mut self, schema: &str, table: &str) -> Result<Vec<ColumnInfo>, String> {
        // identity — since PostgreSQL 10, computed columns — since 12: older servers have no such fields in pg_attribute.
        let version: u32 =
            self.rows("SELECT current_setting('server_version_num')")?.first().and_then(|r| r[0].as_deref()?.parse().ok()).unwrap_or(0);
        let identity = if version >= 100_000 { "a.attidentity <> ''" } else { "false" };
        let computed = if version >= 120_000 { "a.attgenerated <> ''" } else { "false" };
        let q = format!(
            "SELECT a.attname, pg_catalog.format_type(a.atttypid, a.atttypmod), NOT a.attnotnull, \
                    pg_catalog.pg_get_expr(d.adbin, d.adrelid), \
                    EXISTS (SELECT 1 FROM pg_catalog.pg_index i \
                            WHERE i.indrelid = a.attrelid AND i.indisprimary AND a.attnum = ANY(i.indkey)), \
                    (SELECT json_agg(e.enumlabel ORDER BY e.enumsortorder)::text \
                     FROM pg_catalog.pg_enum e WHERE e.enumtypid = a.atttypid), \
                    {identity}, {computed} \
             FROM pg_catalog.pg_attribute a \
             JOIN pg_catalog.pg_class c ON c.oid = a.attrelid \
             JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
             LEFT JOIN pg_catalog.pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
             WHERE n.nspname = {} AND c.relname = {} AND a.attnum > 0 AND NOT a.attisdropped \
             ORDER BY a.attnum",
            Self::lit(schema),
            Self::lit(table)
        );
        Ok(self
            .rows(&q)?
            .into_iter()
            .map(|r| {
                let default = r[3].clone();
                let flag = |i: usize| r.get(i).and_then(|v| v.as_deref()) == Some("t");
                // serial is DEFAULT nextval(…).
                let generated = if flag(7) {
                    Generated::Computed
                } else if flag(6) || default.as_deref().is_some_and(|d| d.starts_with("nextval(")) {
                    Generated::Counter
                } else {
                    Generated::No
                };
                ColumnInfo {
                    name: r[0].clone().unwrap_or_default(),
                    data_type: r[1].clone().unwrap_or_default(),
                    nullable: r[2].as_deref() == Some("t"),
                    default,
                    primary_key: r[4].as_deref() == Some("t"),
                    enum_values: r.get(5).cloned().flatten().and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default(),
                    generated,
                }
            })
            .collect())
    }

    fn foreign_keys(&mut self, schema: &str, table: &str) -> Result<Vec<ForeignKey>, String> {
        // Partition copies hold copies of the parent's key (conparentid, since PostgreSQL 11): they are not needed.
        let version: u32 =
            self.rows("SELECT current_setting('server_version_num')")?.first().and_then(|r| r[0].as_deref()?.parse().ok()).unwrap_or(0);
        let own = if version >= 110_000 { "AND c.conparentid = 0" } else { "" };
        let cols = |key: &str, rel: &str| {
            format!(
                "(SELECT json_agg(a.attname ORDER BY k.i) FROM unnest(c.{key}) WITH ORDINALITY k(n, i) \
                  JOIN pg_catalog.pg_attribute a ON a.attrelid = c.{rel} AND a.attnum = k.n)::text"
            )
        };
        let (s, t) = (Self::lit(schema), Self::lit(table));
        let q = format!(
            "SELECT c.conname, ns.nspname, cl.relname, {}, nf.nspname, clf.relname, {} \
             FROM pg_catalog.pg_constraint c \
             JOIN pg_catalog.pg_class cl ON cl.oid = c.conrelid JOIN pg_catalog.pg_namespace ns ON ns.oid = cl.relnamespace \
             JOIN pg_catalog.pg_class clf ON clf.oid = c.confrelid JOIN pg_catalog.pg_namespace nf ON nf.oid = clf.relnamespace \
             WHERE c.contype = 'f' {own} AND ((ns.nspname = {s} AND cl.relname = {t}) OR (nf.nspname = {s} AND clf.relname = {t})) \
             ORDER BY c.conname",
            cols("conkey", "conrelid"),
            cols("confkey", "confrelid")
        );
        let list = |v: &Option<String>| -> Vec<String> { v.as_deref().and_then(|j| serde_json::from_str(j).ok()).unwrap_or_default() };
        Ok(self
            .rows(&q)?
            .into_iter()
            .map(|r| ForeignKey {
                name: r[0].clone().unwrap_or_default(),
                schema: r[1].clone().unwrap_or_default(),
                table: r[2].clone().unwrap_or_default(),
                columns: list(&r[3]),
                ref_schema: r[4].clone().unwrap_or_default(),
                ref_table: r[5].clone().unwrap_or_default(),
                ref_columns: list(&r[6]),
            })
            .filter(|fk| !fk.columns.is_empty() && fk.columns.len() == fk.ref_columns.len())
            .collect())
    }

    fn indexes(&mut self, schema: &str, table: &str) -> Result<Vec<IndexInfo>, String> {
        // pg_get_indexdef(index, n) — the n-th column of the index, or its expression.
        let q = format!(
            "SELECT ic.relname, i.indisunique, i.indisprimary, \
                    (SELECT json_agg(pg_catalog.pg_get_indexdef(i.indexrelid, k.n, true) ORDER BY k.n) \
                     FROM generate_series(1, i.indnatts::int) k(n))::text \
             FROM pg_catalog.pg_index i \
             JOIN pg_catalog.pg_class ic ON ic.oid = i.indexrelid \
             JOIN pg_catalog.pg_class c ON c.oid = i.indrelid \
             JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = {} AND c.relname = {} \
             ORDER BY NOT i.indisprimary, ic.relname",
            Self::lit(schema),
            Self::lit(table)
        );
        Ok(self
            .rows(&q)?
            .into_iter()
            .map(|r| IndexInfo {
                name: r[0].clone().unwrap_or_default(),
                unique: r[1].as_deref() == Some("t"),
                primary: r[2].as_deref() == Some("t"),
                columns: r[3].as_deref().and_then(|j| serde_json::from_str(j).ok()).unwrap_or_default(),
            })
            .collect())
    }

    fn triggers(&mut self, schema: &str, table: &str) -> Result<Vec<TriggerInfo>, String> {
        // Alongside the trigger text, the text of its function: what it does is visible only there.
        let q = format!(
            "SELECT t.tgname, t.tgtype, pg_catalog.pg_get_triggerdef(t.oid, true), pg_catalog.pg_get_functiondef(t.tgfoid) \
             FROM pg_catalog.pg_trigger t \
             JOIN pg_catalog.pg_class c ON c.oid = t.tgrelid \
             JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = {} AND c.relname = {} AND NOT t.tgisinternal \
             ORDER BY t.tgname",
            Self::lit(schema),
            Self::lit(table)
        );
        Ok(self
            .rows(&q)?
            .into_iter()
            .map(|r| {
                let mut source = format!("{};", r[2].clone().unwrap_or_default());
                if let Some(f) = r[3].as_deref() {
                    source.push_str(&format!("\n\n{};\n", f.trim_end()));
                }
                TriggerInfo {
                    name: r[0].clone().unwrap_or_default(),
                    event: pg_trigger_event(r[1].as_deref().and_then(|t| t.parse().ok()).unwrap_or(0)),
                    source,
                }
            })
            .collect())
    }

    fn routines(&mut self, schema: &str) -> Result<Vec<RoutineInfo>, String> {
        // prokind — since PostgreSQL 11 (procedures appeared there too); extension functions are not shown.
        let (kind, filter) = if self.version_num()? >= 110_000 {
            ("p.prokind::text", "p.prokind IN ('f','p')")
        } else {
            ("'f'", "NOT p.proisagg AND NOT p.proiswindow")
        };
        let q = format!(
            "SELECT p.proname, {kind}, pg_catalog.pg_get_function_identity_arguments(p.oid), \
                    pg_catalog.pg_get_function_result(p.oid), p.oid \
             FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace \
             WHERE n.nspname = {} AND {filter} \
               AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_depend d \
                               WHERE d.classid = 'pg_catalog.pg_proc'::regclass AND d.objid = p.oid AND d.deptype = 'e') \
             ORDER BY p.proname, 3",
            Self::lit(schema)
        );
        Ok(self
            .rows(&q)?
            .into_iter()
            .map(|r| {
                let kind = if r[1].as_deref() == Some("p") { RoutineKind::Procedure } else { RoutineKind::Function };
                RoutineInfo {
                    name: r[0].clone().unwrap_or_default(),
                    kind,
                    args: r[2].clone().unwrap_or_default(),
                    returns: if kind == RoutineKind::Function { r[3].clone().unwrap_or_default() } else { String::new() },
                    id: r[4].clone().unwrap_or_default(),
                }
            })
            .collect())
    }

    fn sequences(&mut self, schema: &str) -> Result<Vec<SequenceInfo>, String> {
        // The sequence type is stored in pg_sequence — since PostgreSQL 10.
        let (ty, join) = if self.version_num()? >= 100_000 {
            ("pg_catalog.format_type(s.seqtypid, NULL)", "JOIN pg_catalog.pg_sequence s ON s.seqrelid = c.oid")
        } else {
            ("'bigint'", "")
        };
        let q = format!(
            "SELECT c.relname, {ty} FROM pg_catalog.pg_class c \
             JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace {join} \
             WHERE n.nspname = {} AND c.relkind = 'S' ORDER BY c.relname",
            Self::lit(schema)
        );
        Ok(self
            .rows(&q)?
            .into_iter()
            .map(|r| SequenceInfo { name: r[0].clone().unwrap_or_default(), data_type: r[1].clone().unwrap_or_default() })
            .collect())
    }

    fn source(&mut self, schema: &str, of: &SourceOf) -> Result<String, String> {
        match of {
            SourceOf::Routine(r) => {
                if r.id.is_empty() || !r.id.chars().all(|c| c.is_ascii_digit()) {
                    return Err(t!("db-object-not-found", name = r.name.clone()));
                }
                let def = self.scalar(&format!("SELECT pg_catalog.pg_get_functiondef({})", r.id))?;
                def.map(|d| format!("{};\n", d.trim_end())).ok_or_else(|| t!("db-object-not-found", name = r.name.clone()))
            }
            SourceOf::Sequence(name) => {
                if self.version_num()? < 100_000 {
                    return Err(t!("db-source-unsupported"));
                }
                let full = sql::qualified(Dialect::Postgres, schema, name);
                let q = format!(
                    "SELECT pg_catalog.format_type(s.seqtypid, NULL), s.seqstart, s.seqincrement, s.seqmin, s.seqmax, s.seqcache, s.seqcycle \
                     FROM pg_catalog.pg_sequence s JOIN pg_catalog.pg_class c ON c.oid = s.seqrelid \
                     JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
                     WHERE n.nspname = {} AND c.relname = {}",
                    Self::lit(schema),
                    Self::lit(name)
                );
                let r = self.rows(&q)?.into_iter().next().ok_or_else(|| t!("db-object-not-found", name = full.clone()))?;
                let v = |i: usize| r.get(i).cloned().flatten().unwrap_or_default();
                let mut out = format!(
                    "CREATE SEQUENCE {full}\n    AS {}\n    START WITH {}\n    INCREMENT BY {}\n    MINVALUE {}\n    MAXVALUE {}\n    CACHE {}{};",
                    v(0),
                    v(1),
                    v(2),
                    v(3),
                    v(4),
                    v(5),
                    if v(6) == "t" { "\n    CYCLE" } else { "" }
                );
                // The current value is read from the sequence itself: rights are needed for that.
                if let Ok(rows) = self.rows(&format!("SELECT last_value, is_called FROM {full}"))
                    && let Some(r) = rows.first()
                {
                    let last = r[0].clone().unwrap_or_default();
                    let note = if r.get(1).cloned().flatten().as_deref() == Some("t") { last } else { t!("db-sequence-unused") };
                    out.push_str(&format!("\n-- last_value: {note}"));
                }
                Ok(out)
            }
        }
    }

    fn ddl(&mut self, schema: &str, table: &str) -> Result<String, String> {
        let full = sql::qualified(Dialect::Postgres, schema, table);
        let q = format!(
            "SELECT c.oid, c.relkind FROM pg_catalog.pg_class c \
             JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = {} AND c.relname = {}",
            Self::lit(schema),
            Self::lit(table)
        );
        let r = self.rows(&q)?;
        let row = r.first().ok_or_else(|| t!("db-object-not-found", name = full.to_string()))?;
        let oid = row[0].clone().unwrap_or_default();
        let kind = row[1].clone().unwrap_or_default();

        if kind == "v" || kind == "m" {
            let def = self.rows(&format!("SELECT pg_catalog.pg_get_viewdef({oid}, true)"))?;
            let body = def.first().and_then(|r| r[0].clone()).unwrap_or_default();
            let head = if kind == "m" { "CREATE MATERIALIZED VIEW" } else { "CREATE OR REPLACE VIEW" };
            return Ok(format!("{head} {full} AS\n{}", body.trim_end().trim_end_matches(';').to_string() + ";"));
        }

        let mut lines: Vec<String> = self
            .columns(schema, table)?
            .into_iter()
            .map(|c| {
                let mut l = format!("    {} {}", sql::quote_ident(Dialect::Postgres, &c.name), c.data_type);
                if !c.nullable {
                    l.push_str(" NOT NULL");
                }
                if let Some(d) = c.default {
                    l.push_str(&format!(" DEFAULT {d}"));
                }
                l
            })
            .collect();
        let cons = self.rows(&format!(
            "SELECT conname, pg_catalog.pg_get_constraintdef(oid, true) FROM pg_catalog.pg_constraint \
             WHERE conrelid = {oid} \
             ORDER BY CASE contype WHEN 'p' THEN 0 WHEN 'u' THEN 1 WHEN 'f' THEN 2 ELSE 3 END, conname"
        ))?;
        for c in cons {
            lines.push(format!(
                "    CONSTRAINT {} {}",
                sql::quote_ident(Dialect::Postgres, c[0].as_deref().unwrap_or("")),
                c[1].as_deref().unwrap_or("")
            ));
        }
        let mut out = format!("CREATE TABLE {full} (\n{}\n);", lines.join(",\n"));
        let idx = self.rows(&format!(
            "SELECT pg_catalog.pg_get_indexdef(i.indexrelid) FROM pg_catalog.pg_index i \
             WHERE i.indrelid = {oid} \
               AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_constraint k WHERE k.conindid = i.indexrelid) \
             ORDER BY 1"
        ))?;
        for i in idx.into_iter().filter_map(|r| r[0].clone()) {
            out.push_str(&format!("\n\n{i};"));
        }
        Ok(out)
    }

    fn canceller(&self) -> Canceller {
        let token = self.client.cancel_token();
        let tls = self.tls.clone();
        Canceller::new(move || {
            let token = token.clone();
            let tls = tls.clone();
            std::thread::spawn(move || {
                let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
                let _ = match tls {
                    Some(t) => rt.block_on(token.cancel_query(t)),
                    None => rt.block_on(token.cancel_query(NoTls)),
                };
            });
        })
    }

    fn in_transaction(&mut self) -> Result<bool, String> {
        let sp = super::savepoint_name();
        let probe = format!("SAVEPOINT {sp}; RELEASE SAVEPOINT {sp}");
        match self.rt.block_on(self.client.batch_execute(&probe)) {
            Ok(()) => Ok(true),
            Err(e) if e.code() == Some(&SqlState::NO_ACTIVE_SQL_TRANSACTION) => Ok(false),
            Err(e) => Err(pg_err(e)),
        }
    }

    fn resolve_schema(&mut self, table: &str) -> Result<String, String> {
        // to_regclass looks up the name in this same session's search_path — exactly where the SELECT in the console found it.
        let q = format!(
            "SELECT n.nspname FROM pg_catalog.pg_class c \
             JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
             WHERE c.oid = pg_catalog.to_regclass({})",
            Self::lit(&sql::quote_ident(Dialect::Postgres, table))
        );
        self.rows(&q)?
            .first()
            .and_then(|r| r.first().cloned().flatten())
            .ok_or_else(|| t!("db-pg-table-not-in-search-path", table = table.to_string()))
    }

    fn ping(&mut self) -> Result<(), String> {
        // An empty query; an error inside an aborted transaction is not a lost connection.
        let res = self.rt.block_on(self.client.simple_query(""));
        match res {
            Err(e) if self.client.is_closed() => Err(pg_err(e)),
            _ => Ok(()),
        }
    }

    fn set_schema(&mut self, schema: &str) -> Result<(), String> {
        // public stays in the path: extension functions usually live there.
        let mut path = sql::quote_ident(Dialect::Postgres, schema);
        if schema != "public" {
            path.push_str(", public");
        }
        self.run_simple(&format!("SET search_path TO {path}"), 0, usize::MAX).map(|_| ())
    }

    fn current_schema(&mut self) -> Option<String> {
        self.rows("SELECT current_schema()").ok()?.first()?.first()?.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trigger_event_from_type_bits() {
        // ROW | BEFORE | INSERT | UPDATE
        assert_eq!(pg_trigger_event(1 | 2 | 4 | 16), "BEFORE INSERT OR UPDATE");
        assert_eq!(pg_trigger_event(8), "AFTER DELETE");
        assert_eq!(pg_trigger_event(1 | 64 | 4), "INSTEAD OF INSERT");
        assert_eq!(pg_trigger_event(32), "AFTER TRUNCATE");
    }

    #[test]
    fn cursor_script_outside_and_inside_transaction() {
        let (sql, offset) = cursor_script("select * from t -- хвост", &fetch_commands(0, Some(501)), false);
        assert!(sql.starts_with("BEGIN;\nDECLARE rowjoin_cursor NO SCROLL CURSOR FOR\nselect * from t -- хвост\n;"));
        assert!(sql.contains("FETCH FORWARD 501 FROM rowjoin_cursor;"));
        assert!(sql.trim_end().ends_with("COMMIT;"));
        assert_eq!(&sql[..offset], "BEGIN;\nDECLARE rowjoin_cursor NO SCROLL CURSOR FOR\n");

        assert_eq!(fetch_commands(1000, Some(501)), "MOVE FORWARD 1000 IN rowjoin_cursor;\nFETCH FORWARD 501 FROM rowjoin_cursor;");
        assert_eq!(fetch_commands(0, None), "FETCH ALL FROM rowjoin_cursor;");
        let (sql, _) = cursor_script("select 1", &fetch_commands(0, Some(11)), true);
        assert!(sql.starts_with("SAVEPOINT rowjoin_savepoint;"));
        assert!(sql.trim_end().ends_with("RELEASE SAVEPOINT rowjoin_savepoint;"));
        assert!(!sql.contains("BEGIN") && !sql.contains("COMMIT"));
    }
}
