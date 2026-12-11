//! MySQL / MariaDB through the `mysql` crate (text protocol).

use super::{
    Canceller, Cell, ColumnInfo, Driver, ForeignKey, Generated, IndexInfo, ResultSet, RoutineInfo, RoutineKind, SequenceInfo, SourceOf, TableInfo,
    TableKind, TriggerInfo, bytes_to_cell, err,
};
use crate::config::{ConnectionConfig, SslMode};
use crate::sql::{self, Dialect};
use mysql::prelude::Queryable;
use mysql::{Conn, Opts, OptsBuilder, Value};
use std::net::SocketAddr;
use std::time::Duration;

pub struct MyDriver {
    conn: Conn,
    opts: Opts,
    database: String,
}

/// "Rows matched: 1  Changed: 0  Warnings: 0" → 1 (how many rows the UPDATE matched).
pub(crate) fn rows_matched(info: &str) -> Option<u64> {
    info.split("Rows matched:").nth(1)?.split_whitespace().next()?.parse().ok()
}

/// The EXTRA field from information_schema.COLUMNS: `auto_increment`, `VIRTUAL GENERATED`, `STORED GENERATED`
/// (MariaDB also has `PERSISTENT GENERATED`). In MySQL 8, `DEFAULT_GENERATED` is merely a default value as
/// an expression (`DEFAULT CURRENT_TIMESTAMP`): the server substitutes it only if no value is given.
fn generated_from_extra(extra: &str) -> Generated {
    let e = extra.to_ascii_lowercase();
    if e.contains("auto_increment") {
        Generated::Counter
    } else if ["virtual generated", "stored generated", "persistent generated"].iter().any(|g| e.contains(g)) {
        Generated::Computed
    } else {
        Generated::No
    }
}

fn to_cell(v: Value) -> Cell {
    match v {
        Value::NULL => None,
        Value::Bytes(b) => Some(bytes_to_cell(&b)),
        Value::Int(i) => Some(i.to_string()),
        Value::UInt(u) => Some(u.to_string()),
        Value::Float(f) => Some(f.to_string()),
        Value::Double(d) => Some(d.to_string()),
        Value::Date(y, m, d, h, mi, s, us) => Some(if us > 0 {
            format!("{y:04}-{m:02}-{d:02} {h:02}:{mi:02}:{s:02}.{us:06}")
        } else {
            format!("{y:04}-{m:02}-{d:02} {h:02}:{mi:02}:{s:02}")
        }),
        Value::Time(neg, days, h, mi, s, us) => {
            let hours = days * 24 + u32::from(h);
            let sign = if neg { "-" } else { "" };
            Some(if us > 0 { format!("{sign}{hours:02}:{mi:02}:{s:02}.{us:06}") } else { format!("{sign}{hours:02}:{mi:02}:{s:02}") })
        }
    }
}

impl MyDriver {
    /// `via` is the local address of the SSH tunnel to connect to instead of the host.
    pub fn connect(cfg: &ConnectionConfig, password: &str, key_password: &str, via: Option<SocketAddr>) -> Result<Self, String> {
        let (host, port) = match via {
            Some(a) => (a.ip().to_string(), a.port()),
            None => (cfg.host.trim().to_string(), cfg.port),
        };
        let base = OptsBuilder::new()
            .ip_or_hostname(Some(host))
            .tcp_port(port)
            .user(Some(cfg.user.clone()))
            .pass(Some(password.to_string()))
            .db_name((!cfg.database.is_empty()).then(|| cfg.database.clone()))
            .tcp_connect_timeout(Some(Duration::from_secs(10)));
        let tls = super::tls::mysql_opts(cfg, key_password, via.is_some())?;

        let attempt = |ssl: bool| -> Result<(Conn, Opts), String> {
            let opts: Opts = base.clone().ssl_opts(if ssl { tls.clone() } else { None }).into();
            Conn::new(opts.clone()).map(|c| (c, opts)).map_err(err)
        };
        let (conn, opts) = match cfg.ssl {
            // "If available": try TLS, fall back to plain on failure.
            SslMode::Prefer => attempt(true).or_else(|_| attempt(false))?,
            _ => attempt(true)?,
        };
        Ok(Self { conn, opts, database: cfg.database.clone() })
    }

    fn rows(&mut self, q: &str) -> Result<Vec<Vec<Cell>>, String> {
        Ok(self.execute(q, 0, usize::MAX)?.rows)
    }

    fn lit(s: &str) -> String {
        sql::quote_literal(Dialect::MySql, s)
    }

    /// Warnings of the last statement: Warning and Error levels. Notes (Note — e.g. rounding of a
    /// DECIMAL) and deprecation messages (1287) do not corrupt data — they are not counted.
    fn warnings(&mut self, count: u16) -> Vec<String> {
        match self.conn.query::<(String, u32, String), _>("SHOW WARNINGS") {
            Ok(list) => list
                .into_iter()
                .filter(|(level, code, _)| !level.eq_ignore_ascii_case("Note") && *code != 1287)
                .map(|(level, code, msg)| format!("{level} {code}: {msg}"))
                .collect(),
            // If the list cannot be read, assume there are warnings: that is safer.
            Err(e) => vec![format!("{count} × warning ({e})")],
        }
    }

    /// Run a query, reading at most `max_rows` rows.
    fn run(&mut self, q: &str, skip: usize, max_rows: usize) -> Result<ResultSet, String> {
        let mut result = self.conn.query_iter(q).map_err(err)?;
        let mut rs = ResultSet { columns: result.columns().as_ref().iter().map(|c| c.name_str().into_owned()).collect(), ..Default::default() };
        if rs.columns.is_empty() {
            rs.affected = Some(result.affected_rows());
            // MySQL's affected_rows counts only rows actually changed; rows matched by UPDATE are reported in info.
            rs.matched = rows_matched(&result.info_str());
            let warnings = result.warnings();
            drop(result);
            if warnings > 0 {
                rs.warnings = self.warnings(warnings);
            }
            return Ok(rs);
        }
        let mut skipped = 0usize;
        for row in result.by_ref() {
            let row = row.map_err(err)?;
            if skipped < skip {
                skipped += 1;
                continue;
            }
            if rs.rows.len() >= max_rows {
                rs.truncated = true;
                break;
            }
            rs.rows.push(row.unwrap().into_iter().map(to_cell).collect());
        }
        // On drop of `result`, any unread rows (if any) are read to the end and discarded.
        Ok(rs)
    }
}

impl Driver for MyDriver {
    fn dialect(&self) -> Dialect {
        Dialect::MySql
    }

    fn is_base_table(&mut self, schema: &str, table: &str) -> Result<bool, String> {
        let kind: Option<String> = self
            .conn
            .exec_first("SELECT TABLE_TYPE FROM information_schema.TABLES WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?", (schema, table))
            .map_err(err)?;
        Ok(kind.as_deref() == Some("BASE TABLE"))
    }

    fn check_edit_table(&mut self, schema: &str, table: &str) -> Result<(), String> {
        // Edit text is sent in UTF-8. If after SET NAMES latin1/cp1251 the session treats it as another encoding,
        // the server recodes each byte as a separate character and writes mojibake, and on reading the same way
        // it comes back as the original text — the corruption is invisible in the grid. Hence UTF-8 only.
        let names: Option<(Option<String>, Option<String>, Option<String>)> =
            self.conn.query_first("SELECT @@character_set_client, @@character_set_connection, @@character_set_results").map_err(err)?;
        let (client, connection, results) = names.unwrap_or_default();
        for (var, cs) in [("character_set_client", client), ("character_set_connection", connection), ("character_set_results", results)] {
            let cs = cs.unwrap_or_else(|| "NULL".into());
            if !cs.to_ascii_lowercase().starts_with("utf8") {
                return Err(t!("db-edit-session-encoding", encoding = format!("{var} = {cs}"), fix = "SET NAMES utf8mb4"));
            }
        }
        let target = sql::qualified(Dialect::MySql, schema, table);
        // Hold the metadata lock until the end of the transaction, including between the check and the UPDATE.
        self.conn.query_drop(format!("SELECT 1 FROM {target} LIMIT 0")).map_err(err)?;
        let create: Option<(String, String)> = self.conn.query_first(format!("SHOW CREATE TABLE {target}")).map_err(err)?;
        if !create.is_some_and(|(_, ddl)| ddl.starts_with("CREATE TABLE ")) {
            return Err(t!("db-mysql-temp-shadow", target = target.to_string()));
        }
        let engines: Vec<(String, String, String)> = self
            .conn
            .exec(
                "SELECT e.ENGINE, e.TRANSACTIONS, e.SAVEPOINTS FROM information_schema.TABLES t
             JOIN information_schema.ENGINES e ON e.ENGINE = t.ENGINE
             WHERE t.TABLE_SCHEMA = ? AND t.TABLE_NAME = ? AND t.TABLE_TYPE = 'BASE TABLE'",
                (schema, table),
            )
            .map_err(err)?;
        match engines.as_slice() {
            [(_, transactions, savepoints)] if transactions == "YES" && savepoints == "YES" => Ok(()),
            [(engine, _, _)] => Err(t!("db-mysql-engine-no-rollback", engine = engine.to_string(), target = target.to_string())),
            _ => Err(t!("db-mysql-engine-unknown", target = target.to_string())),
        }
    }

    fn server_version(&mut self) -> String {
        let v = self.rows("SELECT VERSION()").ok().and_then(|r| r.first()?.first()?.clone()).unwrap_or_default();
        if v.to_lowercase().contains("mariadb") { format!("MariaDB {v}") } else { format!("MySQL {v}") }
    }

    fn execute(&mut self, q: &str, skip: usize, max_rows: usize) -> Result<ResultSet, String> {
        // sql_select_limit works like LIMIT (an explicit LIMIT in the query overrides it):
        // the server does not send extra rows. Take one more, to tell that there are more.
        let limited = max_rows != usize::MAX && sql::is_row_query(q);
        if limited {
            // The server still sends the skipped rows (MySQL has no client-side cursors), but no more than needed.
            let limit = skip.saturating_add(max_rows).saturating_add(1);
            self.conn.query_drop(format!("SET SESSION sql_select_limit = {limit}")).map_err(err)?;
        }
        let res = self.run(q, skip, max_rows);
        if limited {
            let _ = self.conn.query_drop("SET SESSION sql_select_limit = DEFAULT");
        }
        res
    }

    fn in_transaction(&mut self) -> Result<bool, String> {
        if self.conn.query_first::<u8, _>("SELECT @@session.autocommit").map_err(err)? == Some(0) {
            return Ok(true);
        }
        // In autocommit outside a transaction, the savepoint disappears when the statement finishes.
        // BEGIN here before the check is not allowed: it would commit someone else's transaction.
        let sp = super::savepoint_name();
        self.conn.query_drop(format!("SAVEPOINT {sp}")).map_err(err)?;
        match self.conn.query_drop(format!("RELEASE SAVEPOINT {sp}")) {
            Ok(()) => Ok(true),
            Err(mysql::Error::MySqlError(e)) if e.code == 1305 => Ok(false),
            Err(e) => Err(err(e)),
        }
    }

    fn count_rows(&mut self, q: &str) -> Result<u64, String> {
        if !sql::is_row_query(q) {
            return Err(t!("db-not-countable"));
        }
        // Fast path — COUNT(*) on the server; fails, for example, when column names are duplicated.
        let wrapped = format!("SELECT COUNT(*) FROM (\n{q}\n) AS rowjoin_count");
        if let Ok(Some(n)) = self.conn.query_first::<u64, _>(wrapped) {
            return Ok(n);
        }
        // Fallback path — read all rows without storing them.
        let mut result = self.conn.query_iter(q).map_err(err)?;
        let mut n = 0u64;
        for row in result.by_ref() {
            row.map_err(err)?;
            n += 1;
        }
        Ok(n)
    }

    fn schemas(&mut self) -> Result<Vec<String>, String> {
        Ok(self.rows("SHOW DATABASES")?.into_iter().filter_map(|r| r[0].clone()).collect())
    }

    fn default_schema(&mut self) -> Option<String> {
        if !self.database.is_empty() {
            return Some(self.database.clone());
        }
        self.rows("SELECT DATABASE()").ok()?.first()?.first()?.clone()
    }

    fn tables(&mut self, schema: &str) -> Result<Vec<TableInfo>, String> {
        // MariaDB sequences live in their own tree folder, not among the tables.
        let q = format!(
            "SELECT TABLE_NAME, TABLE_TYPE FROM information_schema.TABLES \
             WHERE TABLE_SCHEMA = {} AND TABLE_TYPE <> 'SEQUENCE' ORDER BY TABLE_NAME",
            Self::lit(schema)
        );
        Ok(self
            .rows(&q)?
            .into_iter()
            .map(|r| TableInfo {
                name: r[0].clone().unwrap_or_default(),
                kind: match r[1].as_deref() {
                    Some("VIEW") => TableKind::View,
                    Some("SYSTEM VIEW") => TableKind::System,
                    _ => TableKind::Table,
                },
            })
            .collect())
    }

    fn columns(&mut self, schema: &str, table: &str) -> Result<Vec<ColumnInfo>, String> {
        let q = format!(
            "SELECT COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE, COLUMN_DEFAULT, COLUMN_KEY, EXTRA \
             FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = {} AND TABLE_NAME = {} \
             ORDER BY ORDINAL_POSITION",
            Self::lit(schema),
            Self::lit(table)
        );
        Ok(self
            .rows(&q)?
            .into_iter()
            .map(|r| ColumnInfo {
                name: r[0].clone().unwrap_or_default(),
                data_type: r[1].clone().unwrap_or_default(),
                nullable: r[2].as_deref() == Some("YES"),
                default: r[3].clone(),
                primary_key: r[4].as_deref() == Some("PRI"),
                // enum('a','b') values are parsed from COLUMN_TYPE when editing.
                enum_values: Vec::new(),
                generated: generated_from_extra(r.get(5).and_then(|v| v.as_deref()).unwrap_or("")),
            })
            .collect())
    }

    fn foreign_keys(&mut self, schema: &str, table: &str) -> Result<Vec<ForeignKey>, String> {
        let (s, t) = (Self::lit(schema), Self::lit(table));
        let q = format!(
            "SELECT CONSTRAINT_NAME, TABLE_SCHEMA, TABLE_NAME, COLUMN_NAME, \
                    REFERENCED_TABLE_SCHEMA, REFERENCED_TABLE_NAME, REFERENCED_COLUMN_NAME \
             FROM information_schema.KEY_COLUMN_USAGE \
             WHERE REFERENCED_TABLE_NAME IS NOT NULL \
               AND ((TABLE_SCHEMA = {s} AND TABLE_NAME = {t}) OR (REFERENCED_TABLE_SCHEMA = {s} AND REFERENCED_TABLE_NAME = {t})) \
             ORDER BY TABLE_SCHEMA, TABLE_NAME, CONSTRAINT_NAME, ORDINAL_POSITION"
        );
        let mut out: Vec<ForeignKey> = Vec::new();
        for r in self.rows(&q)? {
            let v = |i: usize| r.get(i).cloned().flatten().unwrap_or_default();
            // Rows of a multi-column key come consecutively.
            match out.last_mut() {
                Some(fk) if fk.name == v(0) && fk.schema == v(1) && fk.table == v(2) => {
                    fk.columns.push(v(3));
                    fk.ref_columns.push(v(6));
                }
                _ => out.push(ForeignKey {
                    name: v(0),
                    schema: v(1),
                    table: v(2),
                    columns: vec![v(3)],
                    ref_schema: v(4),
                    ref_table: v(5),
                    ref_columns: vec![v(6)],
                }),
            }
        }
        Ok(out)
    }

    fn ddl(&mut self, schema: &str, table: &str) -> Result<String, String> {
        let r = self.rows(&format!("SHOW CREATE TABLE {}", sql::qualified(Dialect::MySql, schema, table)))?;
        r.into_iter().next().and_then(|r| r.get(1).cloned().flatten()).map(|s| format!("{s};")).ok_or_else(|| t!("db-ddl-not-received"))
    }

    fn indexes(&mut self, schema: &str, table: &str) -> Result<Vec<IndexInfo>, String> {
        let q = format!(
            "SELECT INDEX_NAME, NON_UNIQUE, COLUMN_NAME FROM information_schema.STATISTICS \
             WHERE TABLE_SCHEMA = {} AND TABLE_NAME = {} \
             ORDER BY INDEX_NAME <> 'PRIMARY', INDEX_NAME, SEQ_IN_INDEX",
            Self::lit(schema),
            Self::lit(table)
        );
        let mut out: Vec<IndexInfo> = Vec::new();
        for r in self.rows(&q)? {
            let name = r[0].clone().unwrap_or_default();
            // The functional part of an index (MySQL 8) has no column name.
            let col = r[2].clone().unwrap_or_else(|| t!("db-index-expression"));
            match out.last_mut() {
                Some(i) if i.name == name => i.columns.push(col),
                _ => out.push(IndexInfo { primary: name == "PRIMARY", unique: r[1].as_deref() == Some("0"), columns: vec![col], name }),
            }
        }
        Ok(out)
    }

    fn triggers(&mut self, schema: &str, table: &str) -> Result<Vec<TriggerInfo>, String> {
        let q = format!(
            "SELECT TRIGGER_NAME, ACTION_TIMING, EVENT_MANIPULATION, ACTION_STATEMENT FROM information_schema.TRIGGERS \
             WHERE EVENT_OBJECT_SCHEMA = {} AND EVENT_OBJECT_TABLE = {} ORDER BY TRIGGER_NAME",
            Self::lit(schema),
            Self::lit(table)
        );
        let id = |s: &str| sql::quote_ident(Dialect::MySql, s);
        Ok(self
            .rows(&q)?
            .into_iter()
            .map(|r| {
                let v = |i: usize| r.get(i).cloned().flatten().unwrap_or_default();
                let event = format!("{} {}", v(1), v(2));
                let source =
                    format!("CREATE TRIGGER {} {event} ON {} FOR EACH ROW\n{};", id(&v(0)), id(table), v(3).trim_end().trim_end_matches(';'));
                TriggerInfo { name: v(0), event, source }
            })
            .collect())
    }

    fn routines(&mut self, schema: &str) -> Result<Vec<RoutineInfo>, String> {
        // Arguments come from PARAMETERS (ORDINAL_POSITION 0 is the function result); IN/OUT direction exists only for procedures.
        let q = format!(
            "SELECT r.ROUTINE_NAME, r.ROUTINE_TYPE, r.DTD_IDENTIFIER, \
                    (SELECT GROUP_CONCAT(CONCAT_WS(' ', IF(r.ROUTINE_TYPE = 'PROCEDURE', p.PARAMETER_MODE, NULL), \
                                                   p.PARAMETER_NAME, p.DTD_IDENTIFIER) \
                                         ORDER BY p.ORDINAL_POSITION SEPARATOR ', ') \
                     FROM information_schema.PARAMETERS p \
                     WHERE p.SPECIFIC_SCHEMA = r.ROUTINE_SCHEMA AND p.SPECIFIC_NAME = r.SPECIFIC_NAME AND p.ORDINAL_POSITION > 0) \
             FROM information_schema.ROUTINES r \
             WHERE r.ROUTINE_SCHEMA = {} AND r.ROUTINE_TYPE IN ('FUNCTION', 'PROCEDURE') \
             ORDER BY r.ROUTINE_NAME",
            Self::lit(schema)
        );
        Ok(self
            .rows(&q)?
            .into_iter()
            .map(|r| {
                let kind = if r[1].as_deref() == Some("PROCEDURE") { RoutineKind::Procedure } else { RoutineKind::Function };
                RoutineInfo {
                    name: r[0].clone().unwrap_or_default(),
                    kind,
                    args: r[3].clone().unwrap_or_default(),
                    returns: if kind == RoutineKind::Function { r[2].clone().unwrap_or_default() } else { String::new() },
                    id: String::new(),
                }
            })
            .collect())
    }

    fn sequences(&mut self, schema: &str) -> Result<Vec<SequenceInfo>, String> {
        // Sequences exist only in MariaDB (since 10.3); in MySQL the query simply finds nothing.
        let q = format!(
            "SELECT TABLE_NAME FROM information_schema.TABLES WHERE TABLE_SCHEMA = {} AND TABLE_TYPE = 'SEQUENCE' ORDER BY TABLE_NAME",
            Self::lit(schema)
        );
        Ok(self.rows(&q)?.into_iter().map(|r| SequenceInfo { name: r[0].clone().unwrap_or_default(), data_type: String::new() }).collect())
    }

    fn source(&mut self, schema: &str, of: &SourceOf) -> Result<String, String> {
        // SHOW CREATE …: for a function and a procedure the text is in the third column, for a sequence in the second.
        let (q, col, name) = match of {
            SourceOf::Routine(r) => {
                let what = if r.kind == RoutineKind::Procedure { "PROCEDURE" } else { "FUNCTION" };
                (format!("SHOW CREATE {what} {}", sql::qualified(Dialect::MySql, schema, &r.name)), 2, &r.name)
            }
            SourceOf::Sequence(s) => (format!("SHOW CREATE SEQUENCE {}", sql::qualified(Dialect::MySql, schema, s)), 1, s),
        };
        let text = self.rows(&q)?.into_iter().next().and_then(|r| r.get(col).cloned().flatten());
        // Without rights on the object, the server returns a row but without the text.
        text.map(|s| format!("{};", s.trim_end().trim_end_matches(';'))).ok_or_else(|| t!("db-source-no-access", name = name.clone()))
    }

    fn resolve_schema(&mut self, _table: &str) -> Result<String, String> {
        // A table without a schema is looked up in the session's current database (USE in the console may have changed it).
        self.rows("SELECT DATABASE()")?.first().and_then(|r| r.first().cloned().flatten()).ok_or_else(|| t!("db-mysql-no-database"))
    }

    fn ping(&mut self) -> Result<(), String> {
        self.conn.ping().map_err(err)
    }

    fn set_schema(&mut self, schema: &str) -> Result<(), String> {
        self.conn.query_drop(format!("USE {}", sql::quote_ident(Dialect::MySql, schema))).map_err(err)
    }

    fn current_schema(&mut self) -> Option<String> {
        self.rows("SELECT DATABASE()").ok()?.first()?.first()?.clone()
    }

    fn canceller(&self) -> Canceller {
        let id = self.conn.connection_id();
        let opts = self.opts.clone();
        Canceller::new(move || {
            let opts = opts.clone();
            std::thread::spawn(move || {
                if let Ok(mut c) = Conn::new(opts) {
                    let _ = c.query_drop(format!("KILL QUERY {id}"));
                }
            });
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Generated, generated_from_extra, to_cell};
    use mysql::Value;

    #[test]
    fn time_preserves_microseconds_and_sign() {
        assert_eq!(to_cell(Value::Time(true, 1, 2, 3, 4, 42)).as_deref(), Some("-26:03:04.000042"));
        assert_eq!(to_cell(Value::Time(false, 0, 2, 3, 4, 0)).as_deref(), Some("02:03:04"));
    }

    #[test]
    fn extra_tells_counters_from_computed_columns_and_expression_defaults() {
        assert_eq!(generated_from_extra("auto_increment"), Generated::Counter);
        assert_eq!(generated_from_extra("VIRTUAL GENERATED"), Generated::Computed);
        assert_eq!(generated_from_extra("STORED GENERATED"), Generated::Computed);
        assert_eq!(generated_from_extra("PERSISTENT GENERATED"), Generated::Computed);
        // MySQL 8: a default value as an expression — it can be set explicitly.
        assert_eq!(generated_from_extra("DEFAULT_GENERATED"), Generated::No);
        assert_eq!(generated_from_extra("DEFAULT_GENERATED on update CURRENT_TIMESTAMP"), Generated::No);
        assert_eq!(generated_from_extra(""), Generated::No);
    }
}
