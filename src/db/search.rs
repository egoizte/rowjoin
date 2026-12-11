//! Search for a value across all tables ("where does this ID live"): one query per table, counting for each
//! suitable column in how many rows it matched. Progress is visible to the UI via the shared `Progress`; stop it with the `cancel` flag.

use super::{ColumnInfo, Driver, TableKind};
use crate::edit::{self, ValueKind};
use crate::sql::{self, Dialect};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// The column value equals the needle.
    #[default]
    Exact,
    /// The column text contains the needle (case-insensitive where the DBMS supports it).
    Contains,
}

/// A match: a table column and the number of rows containing the needle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub schema: String,
    pub table: String,
    pub column: String,
    pub rows: u64,
    /// The WHERE condition that shows these rows.
    pub filter: String,
}

#[derive(Clone, Debug, Default)]
pub struct Progress {
    /// Total number of tables (known once all schemas have been listed).
    pub total: usize,
    pub done: usize,
    /// The table currently being scanned.
    pub current: String,
    pub hits: Vec<Hit>,
    /// Tables that could not be scanned: "schema.table: error".
    pub errors: Vec<String>,
    pub finished: bool,
    pub stopped: bool,
}

#[derive(Clone, Debug)]
pub struct Job {
    pub schemas: Vec<String>,
    pub needle: String,
    pub mode: Mode,
    pub progress: Arc<Mutex<Progress>>,
    pub cancel: Arc<AtomicBool>,
}

impl Job {
    pub fn new(schemas: Vec<String>, needle: String, mode: Mode) -> Self {
        Self { schemas, needle, mode, progress: Arc::default(), cancel: Arc::default() }
    }
}

/// PostgreSQL string types: they are compared as-is, the rest via `::text`.
fn pg_string(data_type: &str) -> bool {
    let t = data_type.trim().to_ascii_lowercase();
    let base = t.split('(').next().unwrap_or("").trim();
    matches!(base, "text" | "character varying" | "varchar" | "character" | "char" | "bpchar" | "citext" | "name")
}

fn is_uuid(s: &str) -> bool {
    let hex = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_hexdigit());
    let parts: Vec<&str> = s.split('-').collect();
    match parts.as_slice() {
        [a] => a.len() == 32 && hex(a),
        [a, b, c, d, e] => [a.len(), b.len(), c.len(), d.len(), e.len()] == [8, 4, 4, 4, 12] && parts.iter().all(|p| hex(p)),
        _ => false,
    }
}

/// The needle as a SQL number — only a plain notation (no spaces, currency signs, or group separators).
fn as_number(s: &str, integer: bool) -> Option<&str> {
    let body = s.strip_prefix('-').unwrap_or(s);
    let ok = if integer {
        !body.is_empty() && body.chars().all(|c| c.is_ascii_digit())
    } else {
        let mut parts = body.splitn(2, '.');
        let (a, b) = (parts.next().unwrap_or(""), parts.next());
        (!a.is_empty() || b.is_some_and(|b| !b.is_empty()))
            && a.chars().all(|c| c.is_ascii_digit())
            && b.is_none_or(|b| b.chars().all(|c| c.is_ascii_digit()))
    };
    ok.then_some(s)
}

/// The "contains" LIKE pattern: `%`, `_`, and `\` in the needle are escaped.
fn like_pattern(d: Dialect, needle: &str) -> String {
    let mut p = String::from("%");
    for c in needle.chars() {
        if matches!(c, '%' | '_' | '\\') {
            p.push('\\');
        }
        p.push(c);
    }
    p.push('%');
    format!("{} ESCAPE {}", sql::quote_literal(d, &p), sql::quote_literal(d, "\\"))
}

/// Search condition for a column; `None` means comparing this column against such a value makes no sense (or is not allowed).
pub fn condition(d: Dialect, c: &ColumnInfo, needle: &str, mode: Mode) -> Option<String> {
    let col = edit::ident(d, &c.name);
    let kind = ValueKind::classify(d, &c.data_type, &c.enum_values);
    let lit = || sql::quote_literal(d, needle);
    let text_of = || match d {
        Dialect::Postgres => format!("{col}::text"),
        Dialect::MySql => format!("CAST({col} AS CHAR)"),
        _ => col.clone(),
    };
    let like = |expr: String| {
        let op = if d == Dialect::Postgres { "ILIKE" } else { "LIKE" };
        format!("{expr} {op} {}", like_pattern(d, needle))
    };
    let number = |integer: bool| as_number(needle.trim(), integer).map(|n| format!("{col} = {n}"));
    if d == Dialect::Sqlite {
        // Types in SQLite are loose: comparing with a string itself coerces it to a number in a numeric column.
        return match kind {
            ValueKind::Binary => None,
            _ if mode == Mode::Exact => Some(format!("{col} = {}", lit())),
            _ => Some(like(col)),
        };
    }
    match (kind, mode) {
        (ValueKind::Binary | ValueKind::Bool | ValueKind::Date | ValueKind::Time | ValueKind::DateTime, _) => None,
        (ValueKind::Int, _) => number(true),
        (ValueKind::Decimal, _) => number(false),
        (ValueKind::Uuid, Mode::Exact) => is_uuid(needle.trim()).then(|| format!("{col} = {}", sql::quote_literal(d, needle.trim()))),
        (ValueKind::Json, Mode::Exact) => None,
        (ValueKind::Uuid | ValueKind::Json, Mode::Contains) => Some(like(text_of())),
        (ValueKind::Enum(_), Mode::Exact) if d == Dialect::Postgres => Some(format!("{} = {}", text_of(), lit())),
        (ValueKind::Enum(_), Mode::Contains) if d == Dialect::Postgres => Some(like(text_of())),
        // bytea is text for the grid (shown as \x…), but searching it for a string is pointless.
        (_, _) if d == Dialect::Postgres && c.data_type.eq_ignore_ascii_case("bytea") => None,
        (_, Mode::Exact) if d == Dialect::Postgres && !pg_string(&c.data_type) => Some(format!("{} = {}", text_of(), lit())),
        (_, Mode::Contains) if d == Dialect::Postgres && !pg_string(&c.data_type) => Some(like(text_of())),
        (_, Mode::Exact) => Some(format!("{col} = {}", lit())),
        (_, Mode::Contains) => Some(like(col)),
    }
}

/// Query for a table: one column per condition — how many rows satisfy it.
pub fn table_query(d: Dialect, schema: &str, table: &str, conds: &[String]) -> String {
    let counts: Vec<String> = conds.iter().map(|c| format!("COUNT(CASE WHEN {c} THEN 1 END)")).collect();
    let any: Vec<String> = conds.iter().map(|c| format!("({c})")).collect();
    let from = if schema.is_empty() { edit::ident(d, table) } else { format!("{}.{}", edit::ident(d, schema), edit::ident(d, table)) };
    format!("SELECT {} FROM {from} WHERE {}", counts.join(", "), any.join(" OR "))
}

pub fn run(drv: &mut dyn Driver, job: &Job) {
    let d = drv.dialect();
    let cancelled = || job.cancel.load(Ordering::Relaxed);
    let update = |f: &mut dyn FnMut(&mut Progress)| {
        if let Ok(mut p) = job.progress.lock() {
            f(&mut p);
        }
    };
    let mut tables = Vec::new();
    for s in &job.schemas {
        if cancelled() {
            break;
        }
        update(&mut |p| p.current = s.clone());
        match drv.tables(s) {
            // Skip views and foreign tables: they repeat the same data or belong to a foreign server.
            Ok(list) => {
                tables.extend(list.into_iter().filter(|t| matches!(t.kind, TableKind::Table | TableKind::MatView)).map(|t| (s.clone(), t.name)))
            }
            Err(e) => update(&mut |p| p.errors.push(format!("{s}: {e}"))),
        }
    }
    let total = tables.len();
    update(&mut |p| p.total = total);
    for (s, t) in tables {
        if cancelled() {
            break;
        }
        let name = format!("{s}.{t}");
        update(&mut |p| p.current = name.clone());
        let found = drv.columns(&s, &t).and_then(|cols| {
            let conds: Vec<(String, String)> =
                cols.iter().filter_map(|c| condition(d, c, &job.needle, job.mode).map(|cond| (c.name.clone(), cond))).collect();
            if conds.is_empty() {
                return Ok(Vec::new());
            }
            let list: Vec<String> = conds.iter().map(|(_, c)| c.clone()).collect();
            let rs = drv.execute(&table_query(d, &s, &t, &list), 0, usize::MAX)?;
            let row = rs.rows.into_iter().next().unwrap_or_default();
            Ok(conds
                .into_iter()
                .zip(row)
                .filter_map(|((column, filter), n)| {
                    let rows = n.and_then(|n| n.parse::<u64>().ok()).unwrap_or(0);
                    (rows > 0).then(|| Hit { schema: s.clone(), table: t.clone(), column, rows, filter })
                })
                .collect())
        });
        match found {
            Ok(hits) => update(&mut |p| {
                p.hits.extend(hits.iter().cloned());
                p.done += 1;
            }),
            // A cancelled query is not a table error.
            Err(_) if cancelled() => break,
            Err(e) => update(&mut |p| {
                p.errors.push(format!("{name}: {}", e.lines().next().unwrap_or("")));
                p.done += 1;
            }),
        }
    }
    let stopped = cancelled();
    update(&mut |p| {
        p.finished = true;
        p.stopped = stopped;
        p.current.clear();
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Generated;

    fn col(name: &str, t: &str) -> ColumnInfo {
        ColumnInfo {
            name: name.into(),
            data_type: t.into(),
            nullable: true,
            default: None,
            primary_key: false,
            enum_values: Vec::new(),
            generated: Generated::No,
        }
    }

    #[test]
    fn conditions_follow_column_types() {
        let pg = Dialect::Postgres;
        assert_eq!(condition(pg, &col("id", "integer"), "42", Mode::Exact).as_deref(), Some("id = 42"));
        assert_eq!(condition(pg, &col("id", "integer"), "4a", Mode::Exact), None);
        assert_eq!(condition(pg, &col("price", "numeric(10,2)"), "-1.5", Mode::Exact).as_deref(), Some("price = -1.5"));
        assert_eq!(condition(pg, &col("name", "text"), "O'Brien", Mode::Exact).as_deref(), Some("name = 'O''Brien'"));
        assert_eq!(condition(pg, &col("Name", "character varying(20)"), "x", Mode::Exact).as_deref(), Some("\"Name\" = 'x'"));
        assert_eq!(condition(pg, &col("name", "text"), "50%_", Mode::Contains).as_deref(), Some("name ILIKE '%50\\%\\_%' ESCAPE '\\'"));
        assert_eq!(condition(pg, &col("tags", "text[]"), "vip", Mode::Exact).as_deref(), Some("tags::text = 'vip'"));
        assert_eq!(condition(pg, &col("doc", "jsonb"), "vip", Mode::Contains).as_deref(), Some("doc::text ILIKE '%vip%' ESCAPE '\\'"));
        assert_eq!(condition(pg, &col("doc", "jsonb"), "vip", Mode::Exact), None);
        assert_eq!(condition(pg, &col("blob", "bytea"), "x", Mode::Contains), None);
        assert_eq!(condition(pg, &col("at", "timestamp with time zone"), "2026", Mode::Exact), None);
        let u = "0b5c3a1e-2f4d-4a6b-8c9d-0e1f2a3b4c5d";
        assert_eq!(condition(pg, &col("uid", "uuid"), u, Mode::Exact), Some(format!("uid = '{u}'")));
        assert_eq!(condition(pg, &col("uid", "uuid"), "42", Mode::Exact), None);
        let mut e = col("state", "mood");
        e.enum_values = vec!["ok".into()];
        assert_eq!(condition(pg, &e, "bad", Mode::Exact).as_deref(), Some("state::text = 'bad'"));

        let my = Dialect::MySql;
        assert_eq!(condition(my, &col("name", "varchar(50)"), "a\\b", Mode::Exact).as_deref(), Some("name = 'a\\\\b'"));
        assert_eq!(condition(my, &col("name", "varchar(50)"), "x", Mode::Contains).as_deref(), Some("name LIKE '%x%' ESCAPE '\\\\'"));
        assert_eq!(condition(my, &col("doc", "json"), "x", Mode::Contains).as_deref(), Some("CAST(doc AS CHAR) LIKE '%x%' ESCAPE '\\\\'"));
        assert_eq!(condition(my, &col("data", "blob"), "x", Mode::Contains), None);

        let lite = Dialect::Sqlite;
        assert_eq!(condition(lite, &col("id", "INTEGER"), "42", Mode::Exact).as_deref(), Some("id = '42'"));
        assert_eq!(condition(lite, &col("data", "BLOB"), "42", Mode::Exact), None);
    }

    #[test]
    fn one_query_counts_every_column() {
        let q = table_query(Dialect::Postgres, "public", "Order", &["id = 1".into(), "name = '1'".into()]);
        assert_eq!(
            q,
            "SELECT COUNT(CASE WHEN id = 1 THEN 1 END), COUNT(CASE WHEN name = '1' THEN 1 END) FROM public.\"Order\" WHERE (id = 1) OR (name = '1')"
        );
    }

    #[test]
    fn search_in_sqlite_finds_rows_and_stops_on_request() {
        let mut drv = crate::db::sqlite::SqliteDriver::open(":memory:", false).unwrap();
        for q in [
            "CREATE TABLE customers (id INTEGER PRIMARY KEY, name TEXT, email TEXT)",
            "CREATE TABLE orders (id INTEGER PRIMARY KEY, customer_id INTEGER, note TEXT, data BLOB)",
            "CREATE VIEW v AS SELECT * FROM customers",
            "INSERT INTO customers VALUES (1, 'Ann', 'ann@x.io'), (42, 'Bob', 'bob@x.io')",
            "INSERT INTO orders VALUES (1, 42, 'для 42', NULL), (2, 42, NULL, NULL), (3, 1, 'id 42?', NULL)",
        ] {
            drv.execute(q, 0, usize::MAX).unwrap();
        }
        let job = Job::new(vec!["main".into()], "42".into(), Mode::Exact);
        run(&mut drv, &job);
        let p = job.progress.lock().unwrap().clone();
        assert!(p.finished && !p.stopped && p.errors.is_empty(), "{p:?}");
        assert_eq!(p.total, 2, "the view is not scanned");
        let got: Vec<(String, String, u64)> = p.hits.iter().map(|h| (h.table.clone(), h.column.clone(), h.rows)).collect();
        assert_eq!(got, vec![("customers".into(), "id".into(), 1), ("orders".into(), "customer_id".into(), 2)]);
        // The match condition selects exactly these rows.
        let rs = drv.execute(&format!("SELECT count(*) FROM orders WHERE {}", p.hits[1].filter), 0, usize::MAX).unwrap();
        assert_eq!(rs.rows[0][0].as_deref(), Some("2"));

        let job = Job::new(vec!["main".into()], "42".into(), Mode::Contains);
        run(&mut drv, &job);
        let p = job.progress.lock().unwrap().clone();
        let notes = p.hits.iter().find(|h| h.table == "orders" && h.column == "note").map(|h| h.rows);
        assert_eq!(notes, Some(2));

        let job = Job::new(vec!["main".into()], "42".into(), Mode::Exact);
        job.cancel.store(true, Ordering::Relaxed);
        run(&mut drv, &job);
        let p = job.progress.lock().unwrap().clone();
        assert!(p.finished && p.stopped && p.hits.is_empty());
    }
}
