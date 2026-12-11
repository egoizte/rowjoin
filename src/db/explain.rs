//! Running EXPLAIN in the console session: the format depends on the DBMS and its version, ANALYZE rolls back
//! changes, and table information from the plan feeds the tips. Parsing the answer, tips, and plan comparison live in `crate::explain`.
//!
//! The console session is needed so the plan sees the same thing as the console queries: temporary tables,
//! search_path, an open transaction. Therefore nothing here may change the session state:
//! - PostgreSQL: everything (both EXPLAIN and catalog reads) runs inside BEGIN … ROLLBACK, and inside a
//!   user-opened transaction inside SAVEPOINT … ROLLBACK TO: an error in a service query will not spoil the
//!   user's transaction, and changes from EXPLAIN ANALYZE of a write query are rolled back;
//! - MySQL and MariaDB: a write query is not executed at all just for a plan — BEGIN there would commit an open
//!   transaction, and rollback does not undo MyISAM tables; an estimate without execution is shown instead.

use super::{Driver, savepoint_name};
use crate::explain::{self, Plan, TableStats};
use crate::sql::{self, Dialect};

const ALL: usize = usize::MAX;

/// How many plan tables to look up in detail in the catalog (for tips): do not wait long on huge queries.
const MAX_TABLES: usize = 16;

/// The plan for query `q`. `analyze` executes the query for its actual time and row count.
pub fn plan(drv: &mut dyn Driver, q: &str, analyze: bool) -> Result<Plan, String> {
    let d = drv.dialect();
    let q = explain::strip_explain(q.trim().trim_end_matches(';').trim_end(), d).trim();
    if q.is_empty() {
        return Err(t!("plan-empty-query"));
    }
    if d == Dialect::Postgres { with_rollback(drv, |drv| build(drv, q, analyze)) } else { build(drv, q, analyze) }
}

fn build(drv: &mut dyn Driver, q: &str, analyze: bool) -> Result<Plan, String> {
    let mut plan = match drv.dialect() {
        Dialect::Postgres => postgres(drv, q, analyze)?,
        Dialect::MySql => mysql(drv, q, analyze)?,
        _ => sqlite(drv, q)?,
    };
    plan.sql = q.to_string();
    explain::resolve_rels(&mut plan, q);
    plan.tables = table_stats(drv, &plan);
    plan.tips = explain::tips(&plan);
    Ok(plan)
}

/// Run `f` and roll back everything it changed: BEGIN … ROLLBACK, and in an open transaction
/// SAVEPOINT … ROLLBACK TO … RELEASE (the user's transaction stays as it was). PostgreSQL and SQLite only:
/// BEGIN in MySQL commits an open transaction.
fn with_rollback<T>(drv: &mut dyn Driver, f: impl FnOnce(&mut dyn Driver) -> Result<T, String>) -> Result<T, String> {
    let open = drv.in_transaction()?;
    let sp = savepoint_name();
    if open {
        drv.execute(&format!("SAVEPOINT {sp}"), 0, ALL)?;
    } else {
        drv.execute("BEGIN", 0, ALL)?;
    }
    let res = f(drv);
    let undo = if open {
        drv.execute(&format!("ROLLBACK TO SAVEPOINT {sp}"), 0, ALL).and_then(|_| drv.execute(&format!("RELEASE SAVEPOINT {sp}"), 0, ALL))
    } else {
        drv.execute("ROLLBACK", 0, ALL)
    };
    match (res, undo) {
        (Err(e), _) => Err(e),
        (Ok(_), Err(e)) => Err(t!("plan-rollback-failed", error = e)),
        (Ok(v), Ok(_)) => Ok(v),
    }
}

/// The EXPLAIN answer text: the first column of all rows (usually a single cell).
fn answer(drv: &mut dyn Driver, sql: &str) -> Result<String, String> {
    let rs = drv.execute(sql, 0, ALL)?;
    let text = rs.rows.into_iter().filter_map(|r| r.into_iter().next().flatten()).collect::<Vec<_>>().join("\n");
    if text.trim().is_empty() { Err(t!("plan-empty-answer")) } else { Ok(text) }
}

fn postgres(drv: &mut dyn Driver, q: &str, analyze: bool) -> Result<Plan, String> {
    let opts = if analyze { "ANALYZE, BUFFERS, FORMAT JSON" } else { "FORMAT JSON" };
    let raw = answer(drv, &format!("EXPLAIN ({opts}) {q}"))?;
    let mut plan = explain::parse_pg(&raw, analyze)?;
    if analyze && !explain::is_read_query(q, Dialect::Postgres) {
        plan.notes.push(t!("plan-note-rolled-back"));
    }
    Ok(plan)
}

/// Version numbers from a server string: "MySQL 8.0.36-0ubuntu…" → (8, 0, 36).
fn version_numbers(v: &str) -> (u32, u32, u32) {
    let digits = v.split(|c: char| !c.is_ascii_digit() && c != '.').find(|s| s.contains('.')).unwrap_or("");
    let mut it = digits.split('.').map(|p| p.parse().unwrap_or(0));
    (it.next().unwrap_or(0), it.next().unwrap_or(0), it.next().unwrap_or(0))
}

fn mysql(drv: &mut dyn Driver, q: &str, mut analyze: bool) -> Result<Plan, String> {
    let version = drv.server_version();
    let maria = version.starts_with("MariaDB");
    let mut notes = Vec::new();
    if analyze && !explain::is_read_query(q, Dialect::MySql) {
        notes.push(t!("plan-note-write-estimate"));
        analyze = false;
    }
    let json = |drv: &mut dyn Driver, analyze: bool| -> Result<Plan, String> {
        let sql = if analyze { format!("ANALYZE FORMAT=JSON {q}") } else { format!("EXPLAIN FORMAT=JSON {q}") };
        explain::parse_my_json(&answer(drv, &sql)?, analyze)
    };
    let mut plan = if maria {
        json(drv, analyze)?
    } else {
        let v = version_numbers(&version);
        if analyze && v < (8, 0, 18) {
            notes.push(t!("plan-note-old-mysql", version = version.clone()));
            analyze = false;
        }
        if analyze {
            explain::parse_my_tree(&answer(drv, &format!("EXPLAIN ANALYZE {q}"))?, true)?
        } else if v >= (8, 0, 16) {
            // The tree is clearer, but not for all queries (INSERT … VALUES in older 8.0) — then JSON.
            match answer(drv, &format!("EXPLAIN FORMAT=TREE {q}")) {
                Ok(raw) => explain::parse_my_tree(&raw, false)?,
                Err(_) => json(drv, false)?,
            }
        } else {
            json(drv, false)?
        }
    };
    plan.notes.extend(notes);
    Ok(plan)
}

fn sqlite(drv: &mut dyn Driver, q: &str) -> Result<Plan, String> {
    let rs = drv.execute(&format!("EXPLAIN QUERY PLAN {q}"), 0, ALL)?;
    let int = |r: &[Option<String>], i: usize| r.get(i).cloned().flatten().and_then(|s| s.trim().parse::<i64>().ok()).unwrap_or(0);
    let rows: Vec<(i64, i64, String)> = rs.rows.iter().map(|r| (int(r, 0), int(r, 1), r.get(3).cloned().flatten().unwrap_or_default())).collect();
    let mut plan = explain::parse_sqlite(&rows)?;
    plan.notes.push(t!("plan-note-sqlite"));
    Ok(plan)
}

/// Plan tables: columns, indexes, size, and statistics. Whatever could not be learned is skipped: tips
/// without that information are simply more cautious.
fn table_stats(drv: &mut dyn Driver, plan: &Plan) -> Vec<TableStats> {
    let d = plan.dialect;
    let mut seen: Vec<(Option<String>, String)> = Vec::new();
    for r in plan.nodes.iter().filter_map(|n| n.rel.as_ref()) {
        let key = (r.schema.clone(), r.name.clone());
        if !seen.contains(&key) {
            seen.push(key);
        }
    }
    seen.truncate(MAX_TABLES);
    let mut out = Vec::new();
    for (schema, name) in seen {
        let Some(schema) = schema.or_else(|| drv.resolve_schema(&name).ok()) else { continue };
        let Ok(columns) = drv.columns(&schema, &name) else { continue };
        if columns.is_empty() {
            continue;
        }
        let mut st =
            TableStats { schema: schema.clone(), name: name.clone(), columns: columns.into_iter().map(|c| c.name).collect(), ..Default::default() };
        st.indexes = drv.indexes(&schema, &name).unwrap_or_default();
        match d {
            Dialect::Postgres => postgres_stats(drv, &mut st),
            Dialect::MySql => mysql_stats(drv, &mut st),
            _ => sqlite_stats(drv, &mut st),
        }
        out.push(st);
    }
    out
}

/// The first row of a service query answer; on error, no row.
fn row(drv: &mut dyn Driver, sql: &str) -> Option<Vec<Option<String>>> {
    drv.execute(sql, 0, ALL).ok()?.rows.into_iter().next()
}

fn cell_num(r: &[Option<String>], i: usize) -> Option<f64> {
    r.get(i).cloned().flatten().and_then(|s| s.trim().parse().ok())
}

fn postgres_stats(drv: &mut dyn Driver, st: &mut TableStats) {
    let d = Dialect::Postgres;
    let sql = format!(
        "SELECT c.reltuples, pg_total_relation_size(c.oid), \
         to_char(GREATEST(s.last_analyze, s.last_autoanalyze), 'YYYY-MM-DD HH24:MI'), \
         s.relid IS NOT NULL AND s.last_analyze IS NULL AND s.last_autoanalyze IS NULL AND c.relkind IN ('r', 'p', 'm'), \
         s.n_mod_since_analyze, s.n_live_tup, s.n_dead_tup \
         FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
         LEFT JOIN pg_stat_all_tables s ON s.relid = c.oid \
         WHERE n.nspname = {} AND c.relname = {}",
        sql::quote_literal(d, &st.schema),
        sql::quote_literal(d, &st.name)
    );
    let Some(r) = row(drv, &sql) else { return };
    st.rows = cell_num(&r, 0).filter(|n| *n >= 0.0);
    st.bytes = cell_num(&r, 1);
    st.last_analyze = r.get(2).cloned().flatten();
    st.never_analyzed = r.get(3).cloned().flatten().as_deref() == Some("t");
    st.modified = cell_num(&r, 4);
    st.live = cell_num(&r, 5);
    st.dead = cell_num(&r, 6);
}

fn mysql_stats(drv: &mut dyn Driver, st: &mut TableStats) {
    let d = Dialect::MySql;
    let (schema, name) = (sql::quote_literal(d, &st.schema), sql::quote_literal(d, &st.name));
    if let Some(r) = row(
        drv,
        &format!(
            "SELECT TABLE_ROWS, DATA_LENGTH + INDEX_LENGTH FROM information_schema.TABLES WHERE TABLE_SCHEMA = {schema} AND TABLE_NAME = {name}"
        ),
    ) {
        st.rows = cell_num(&r, 0);
        st.bytes = cell_num(&r, 1);
    }
    // InnoDB statistics; without rights on the mysql database we cannot learn them.
    if let Some(r) = row(
        drv,
        &format!(
            "SELECT DATE_FORMAT(last_update, '%Y-%m-%d %H:%i') FROM mysql.innodb_table_stats WHERE database_name = {schema} AND table_name = {name}"
        ),
    ) {
        st.last_analyze = r.into_iter().next().flatten();
    }
}

fn sqlite_stats(drv: &mut dyn Driver, st: &mut TableStats) {
    let d = Dialect::Sqlite;
    let schema = sql::quote_ident(d, &st.schema);
    // After ANALYZE, the first number in sqlite_stat1 is the row count; without it, count (SQLite is a nearby file, this is fast).
    let stat = row(drv, &format!("SELECT stat FROM {schema}.sqlite_stat1 WHERE tbl = {} LIMIT 1", sql::quote_literal(d, &st.name)))
        .and_then(|r| r.into_iter().next().flatten())
        .and_then(|s| s.split_whitespace().next().and_then(|n| n.parse().ok()));
    st.rows = stat.or_else(|| row(drv, &format!("SELECT count(*) FROM {}", sql::qualified(d, &st.schema, &st.name))).and_then(|r| cell_num(&r, 0)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::sqlite::SqliteDriver;
    use crate::explain::{Level, OpKind};

    fn books() -> SqliteDriver {
        let mut drv = SqliteDriver::open(":memory:", false).unwrap();
        for q in [
            "create table authors(id integer primary key, name text)",
            "create table books(id integer primary key, author_id integer, title text, year integer)",
            "insert into authors(name) values ('a'), ('b')",
            "insert into books(author_id, title, year) values (1, 'x', 2001), (2, 'y', 2002)",
        ] {
            drv.execute(q, 0, ALL).unwrap();
        }
        drv
    }

    #[test]
    fn sqlite_plan_with_stats_and_tips() {
        let mut drv = books();
        let plan =
            plan(&mut drv, "EXPLAIN QUERY PLAN select * from books b join authors a on a.id = b.author_id where b.year = 2001;", true).unwrap();
        assert_eq!(plan.sql, "select * from books b join authors a on a.id = b.author_id where b.year = 2001");
        let scan = plan.nodes.iter().find(|n| n.kind == OpKind::FullScan).expect("books is read in full");
        assert_eq!(scan.rel.as_ref().map(|r| (r.name.as_str(), r.alias.as_deref())), Some(("books", Some("b"))));
        let st = plan.stats_of(scan).expect("information about books");
        assert_eq!(st.rows, Some(2.0));
        assert!(st.columns.contains(&"author_id".to_string()));
        assert!(plan.notes.iter().any(|n| !n.is_empty()));
        assert!(plan.tips.iter().all(|t| t.level <= Level::Warning));
    }

    #[test]
    fn sqlite_write_query_is_not_executed() {
        let mut drv = books();
        let plan = plan(&mut drv, "delete from books where year < 2002", true).unwrap();
        assert!(!plan.nodes.is_empty());
        let rs = drv.execute("select count(*) from books", 0, ALL).unwrap();
        assert_eq!(rs.rows[0][0].as_deref(), Some("2"), "EXPLAIN QUERY PLAN executes nothing");
        assert!(!drv.in_transaction().unwrap());
    }

    #[test]
    fn versions() {
        assert_eq!(version_numbers("MySQL 8.0.36-0ubuntu0.22.04.1"), (8, 0, 36));
        assert_eq!(version_numbers("MariaDB 10.11.6-MariaDB-1:10.11.6+maria~ubu2204"), (10, 11, 6));
        assert_eq!(version_numbers("MySQL 5.7.44"), (5, 7, 44));
    }
}
