//! Live tests for editing data from the result table against the servers in `docker/`.
//!
//! Start the servers: `docker compose -f docker/compose.yaml --profile legacy up -d`
//! Run:               `cargo test live_ -- --ignored --test-threads=1`
//!
//! The path matches the app: SELECT → schema from the server → table columns → `EditTarget` →
//! UPDATE/DELETE by key with old-value checks → `apply_changes` (transaction, exactly one row).
//! Each test works in its own `it_*` tables (copies of the docker fixtures) and drops them at the end —
//! the shared test data stays untouched. An unreachable server is skipped with a SKIP note.

use super::*;
use crate::config::{ConnectionConfig, DriverKind, SslMode};
use crate::edit::{self, EditTarget, Unset, ValueKind};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Srv {
    Pg,
    My84,
    Maria,
    My57,
}

const ALL: [Srv; 4] = [Srv::Pg, Srv::My84, Srv::Maria, Srv::My57];
const MYSQLS: [Srv; 3] = [Srv::My84, Srv::Maria, Srv::My57];

impl Srv {
    fn name(self) -> &'static str {
        match self {
            Srv::Pg => "PostgreSQL 17",
            Srv::My84 => "MySQL 8.4",
            Srv::Maria => "MariaDB 11.8",
            Srv::My57 => "MySQL 5.7",
        }
    }

    fn connect(self) -> Option<Box<dyn Driver>> {
        self.connect_as("rowjoin", "rowjoin")
    }

    /// root is only needed for CREATE TRIGGER in MySQL (with binlog on, SUPER is required).
    fn connect_as(self, user: &str, password: &str) -> Option<Box<dyn Driver>> {
        let (driver, port, db) = match self {
            Srv::Pg => (DriverKind::Postgres, 5432, "rowjoin_test"),
            Srv::My84 => (DriverKind::MySql, 3309, "rowjoin_edge"),
            Srv::Maria => (DriverKind::MySql, 3307, "rowjoin_edge"),
            Srv::My57 => (DriverKind::MySql, 3308, "rowjoin_edge"),
        };
        let mut cfg = ConnectionConfig::new(1, driver);
        cfg.host = "127.0.0.1".into();
        cfg.port = port;
        cfg.user = user.into();
        cfg.database = db.into();
        cfg.ssl = SslMode::Disable;
        match open_driver(&cfg, password) {
            Ok(d) => Some(d),
            Err(e) => {
                eprintln!("SKIP {}: {e}", self.name());
                None
            }
        }
    }
}

/// Test sandbox: a dedicated schema in PostgreSQL, prefixed tables in rowjoin_edge in MySQL.
struct Sandbox {
    srv: Srv,
    prefix: String,
}

impl Sandbox {
    fn new(srv: Srv, drv: &mut dyn Driver, name: &str) -> Self {
        let sb = Sandbox { srv, prefix: format!("it_{name}") };
        sb.drop_all(drv);
        if srv == Srv::Pg {
            exec(drv, &format!("CREATE SCHEMA {}", sb.prefix));
        }
        sb
    }

    /// Qualified name of a sandbox table.
    fn t(&self, table: &str) -> String {
        match self.srv {
            Srv::Pg => format!("{}.{}", self.prefix, sql::quote_ident(Dialect::Postgres, table)),
            _ => format!("rowjoin_edge.{}", sql::quote_ident(Dialect::MySql, &format!("{}_{table}", self.prefix))),
        }
    }

    fn schema(&self) -> String {
        match self.srv {
            Srv::Pg => self.prefix.clone(),
            _ => "rowjoin_edge".into(),
        }
    }

    /// Table name without the schema (as reported by the catalog).
    fn bare(&self, table: &str) -> String {
        match self.srv {
            Srv::Pg => table.to_string(),
            _ => format!("{}_{table}", self.prefix),
        }
    }

    fn drop_all(&self, drv: &mut dyn Driver) {
        match self.srv {
            Srv::Pg => {
                let _ = drv.execute(&format!("DROP SCHEMA IF EXISTS {} CASCADE", self.prefix), 0, usize::MAX);
            }
            _ => {
                // foreign keys between sandbox tables must not prevent dropping them in any order
                let _ = drv.execute("SET FOREIGN_KEY_CHECKS = 0", 0, usize::MAX);
                let like = format!("{}\\_%", self.prefix.replace('_', "\\_"));
                let names = drv
                    .execute(
                        &format!("SELECT TABLE_NAME FROM information_schema.TABLES WHERE TABLE_SCHEMA = 'rowjoin_edge' AND TABLE_NAME LIKE '{like}'"),
                        0,
                        usize::MAX,
                    )
                    .map(|r| r.rows)
                    .unwrap_or_default();
                for n in names.into_iter().filter_map(|r| r[0].clone()) {
                    let _ = drv.execute(&format!("DROP TABLE IF EXISTS rowjoin_edge.{}", sql::quote_ident(Dialect::MySql, &n)), 0, usize::MAX);
                }
                let _ = drv.execute("SET FOREIGN_KEY_CHECKS = 1", 0, usize::MAX);
            }
        }
    }
}

/// CREATE TRIGGER in MySQL runs as root (see `Srv::connect_as`).
fn exec_trigger(srv: Srv, drv: &mut dyn Driver, q: &str) {
    if srv == Srv::Pg {
        exec(drv, q);
    } else {
        let mut root = srv.connect_as("root", "rowjoin_root").expect("root");
        exec(root.as_mut(), q);
    }
}

fn exec(drv: &mut dyn Driver, q: &str) -> ResultSet {
    drv.execute(q, 0, usize::MAX).unwrap_or_else(|e| panic!("{q}\n→ {e}"))
}

fn rows(drv: &mut dyn Driver, q: &str) -> Vec<Vec<Cell>> {
    exec(drv, q).rows
}

fn one(drv: &mut dyn Driver, q: &str) -> Cell {
    rows(drv, q).into_iter().next().and_then(|r| r.into_iter().next()).flatten()
}

/// Query result and edit target — exactly as the app receives them
/// (`App::request_edit_meta` + `Payload::TableMeta` handling).
fn load(drv: &mut dyn Driver, q: &str) -> (ResultSet, Result<EditTarget, String>) {
    let d = drv.dialect();
    let mut out = run_script(drv, &[q.to_string()], 0);
    assert!(out.error.is_none(), "{q}\n→ {:?}", out.error);
    let rs = out.sets.pop().unwrap();
    let target = (|| {
        let (schema, table) = edit::source_table(q, d).ok_or("not a single table")?;
        let schema = schema.or_else(|| rs.source_schema.clone()).ok_or("schema unknown")?;
        let cols = drv.columns(&schema, &table)?;
        let sq = edit::parse_source(q, d).ok_or("not a single table")?;
        let t = EditTarget::build(d, &schema, &sq, &rs.columns, &cols)?;
        // as in the app: without a key only a plain table is editable, not a view
        if t.keyless && !drv.is_base_table(&schema, &table)? {
            return Err(format!("{schema}.{table}: view without a key"));
        }
        Ok(t)
    })();
    (rs, target)
}

fn load_ok(drv: &mut dyn Driver, q: &str) -> (ResultSet, EditTarget) {
    let (rs, t) = load(drv, q);
    (rs, t.unwrap_or_else(|e| panic!("{q}: the result must be editable: {e}")))
}

/// Write edits the same way as "Save" in the app (without re-reading rows).
fn save(drv: &mut dyn Driver, t: &EditTarget, rs: &ResultSet, edits: &BTreeMap<(usize, usize), Cell>) -> ExecOutcome {
    let stmts = t.statements(rs, edits);
    assert!(!stmts.is_empty(), "edits did not turn into statements: {edits:?}");
    apply_changes(drv, &t.schema, &t.table, &stmts)
}

/// "Save" end to end, like `Action::CommitEdits` + response handling: write, re-read rows,
/// move edits into the grid data (`GridState::commit_done`) and apply the re-read values.
fn save_and_refresh(drv: &mut dyn Driver, t: &EditTarget, rs: &mut ResultSet, edits: BTreeMap<(usize, usize), Cell>) -> ExecOutcome {
    let rows: Vec<usize> = edits.keys().map(|&(r, _)| r).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    let reread: Vec<String> = rows.iter().map(|&r| t.reread(rs, &edits, r).unwrap_or_default()).collect();
    let mut out = save(drv, t, rs, &edits);
    if out.error.is_none() {
        out.fresh = reread_rows(drv, &reread);
        for ((r, c), v) in edits {
            rs.rows[r][c] = v;
        }
        for (&r, fresh) in rows.iter().zip(&out.fresh) {
            assert!(fresh.is_some(), "row {r} was not re-read: {}", reread[0]);
            t.apply_fresh(rs, r, fresh.as_deref().unwrap());
        }
    }
    out
}

fn col(rs: &ResultSet, name: &str) -> usize {
    rs.columns.iter().position(|c| c == name).unwrap_or_else(|| panic!("no column {name} in {:?}", rs.columns))
}

/// What the user typed → cell value (input validation, as in the cell editor).
fn typed(t: &EditTarget, c: usize, text: &str) -> Result<Cell, String> {
    let ec = t.col(c).unwrap_or_else(|| panic!("column {c} is not editable"));
    edit::parse_input(t.dialect, &ec.kind, ec.nullable, text)
}

fn short(s: &str) -> String {
    let one: String = s.chars().take(160).collect();
    if s.chars().count() > 160 { format!("{one}…") } else { one }
}

fn first_line(e: &str) -> String {
    short(&e.replace('\n', " ⏎ "))
}

/// Exact snapshot of the table for "before/after" comparison: PostgreSQL — the whole row as text,
/// MySQL — values as text, binary and spatial values as hex.
fn snapshot(drv: &mut dyn Driver, srv: Srv, schema: &str, table: &str, order: &str) -> Vec<Vec<Cell>> {
    match srv {
        Srv::Pg => rows(drv, &format!("SELECT t::text FROM {}.{} t ORDER BY {order}", schema, sql::quote_ident(Dialect::Postgres, table))),
        _ => {
            let cols = drv.columns(schema, table).unwrap();
            let list = cols
                .iter()
                .map(|c| {
                    let name = sql::quote_ident(Dialect::MySql, &c.name);
                    let ty = c.data_type.to_ascii_lowercase();
                    let binary = ValueKind::classify(Dialect::MySql, &c.data_type, &[]) == ValueKind::Binary
                        || ["geometry", "point", "linestring", "polygon", "multi", "geomcollection", "geometrycollection"]
                            .iter()
                            .any(|g| ty.starts_with(g));
                    if binary { format!("HEX({name})") } else { name }
                })
                .collect::<Vec<_>>()
                .join(", ");
            rows(drv, &format!("SELECT {list} FROM {} ORDER BY {order}", sql::qualified(Dialect::MySql, schema, table)))
        }
    }
}

fn diff(before: &[Vec<Cell>], after: &[Vec<Cell>]) -> Vec<String> {
    let mut out = Vec::new();
    if before.len() != after.len() {
        out.push(format!("row count {} → {}", before.len(), after.len()));
    }
    for (i, (b, a)) in before.iter().zip(after).enumerate() {
        for (j, (x, y)) in b.iter().zip(a).enumerate() {
            if x != y {
                out.push(format!("row {i}, column {j}: {:?} → {:?}", x.as_deref().map(short), y.as_deref().map(short)));
            }
        }
    }
    out
}

/// "Write the same value": each editable cell with its own value as the grid showed it.
/// Checks both halves of an edit: WHERE with the old value finds the row (otherwise the cell
/// could never be saved), and SET with the shown text does not change the data (otherwise editing
/// a neighbouring cell or repeating a value corrupts the stored value).
fn identity_roundtrip(drv: &mut dyn Driver, srv: Srv, select: &str, schema: &str, table: &str, order: &str) -> Vec<String> {
    let (rs, t) = load_ok(drv, select);
    let before = snapshot(drv, srv, schema, table, order);
    let mut fails = Vec::new();
    for r in 0..rs.rows.len() {
        for c in 0..rs.columns.len() {
            let Some(ec) = t.col(c) else { continue };
            if ec.kind == ValueKind::Binary {
                continue;
            }
            // a MySQL "zero" date cannot be written in strict mode — that is a server refusal, not an edit bug
            // (fixing such a date is covered by live_mysql_zero_dates_can_be_fixed)
            if srv != Srv::Pg && rs.rows[r][c].as_deref().is_some_and(|v| v.starts_with("0000-00-00")) {
                continue;
            }
            let mut edits = BTreeMap::new();
            edits.insert((r, c), rs.rows[r][c].clone());
            let out = save(drv, &t, &rs, &edits);
            if let Some(e) = out.error {
                fails.push(format!("row {r}, {} ({}): {}", rs.columns[c], ec.data_type, first_line(&e)));
            }
        }
        // re-reading after the write finds exactly this row and returns what the grid showed
        let mut edits = BTreeMap::new();
        edits.insert((r, t.key[0]), rs.rows[r][t.key[0]].clone());
        match t.reread(&rs, &edits, r).map(|q| reread_rows(drv, &[q])) {
            Some(v) if v[0].is_some() => {
                let mut again = rs.clone();
                t.apply_fresh(&mut again, r, v[0].as_deref().unwrap());
                if again.rows[r] != rs.rows[r] {
                    fails.push(format!("row {r}: re-read values differ from the ones shown"));
                }
            }
            _ => fails.push(format!("row {r}: cannot be re-read after writing")),
        }
    }
    let after = snapshot(drv, srv, schema, table, order);
    fails.extend(diff(&before, &after).into_iter().map(|d| format!("DATA CHANGED: {d}")));
    fails
}

fn report(title: &str, fails: &[String]) {
    if fails.is_empty() {
        eprintln!("OK   {title}");
    } else {
        eprintln!("FAIL {title}:");
        for f in fails {
            eprintln!("       {f}");
        }
    }
}

// ───────────────────────────── 1. "Write the same value" on all types ─────────────────────────────

#[test]
#[ignore = "needs the servers from docker/"]
fn live_identity_roundtrip_all_types() {
    let mut all_fails = Vec::new();
    for srv in ALL {
        let Some(mut drv) = srv.connect() else { continue };
        let drv = drv.as_mut();
        let sb = Sandbox::new(srv, drv, "rt");
        let t = sb.t("all_types");
        match srv {
            Srv::Pg => {
                exec(drv, &format!("CREATE TABLE {t} (LIKE types.all_types INCLUDING ALL)"));
                exec(drv, &format!("INSERT INTO {t} SELECT * FROM types.all_types"));
            }
            _ => {
                exec(drv, &format!("CREATE TABLE {t} LIKE rowjoin_types.all_types"));
                // the row with "zero" dates can only be inserted without strict mode — as in docker/mysql/20-types.sql
                exec(drv, "SET SESSION sql_mode = ''");
                exec(drv, &format!("INSERT INTO {t} SELECT * FROM rowjoin_types.all_types"));
                exec(drv, "SET SESSION sql_mode = DEFAULT");
            }
        }
        let fails = identity_roundtrip(drv, srv, &format!("SELECT * FROM {t}"), &sb.schema(), &sb.bare("all_types"), "id");
        report(&format!("{}: all types", srv.name()), &fails);
        all_fails.extend(fails.into_iter().map(|f| format!("{}: {f}", srv.name())));

        // long and "invisible" values, quotes in names
        let lv = sb.t("long_values");
        let src = if srv == Srv::Pg { "edge.long_values" } else { "rowjoin_edge.long_values" };
        match srv {
            Srv::Pg => exec(drv, &format!("CREATE TABLE {lv} (LIKE {src} INCLUDING ALL)")),
            _ => exec(drv, &format!("CREATE TABLE {lv} LIKE {src}")),
        };
        exec(drv, &format!("INSERT INTO {lv} SELECT * FROM {src}"));
        let fails = identity_roundtrip(drv, srv, &format!("SELECT * FROM {lv}"), &sb.schema(), &sb.bare("long_values"), "id");
        report(&format!("{}: long_values", srv.name()), &fails);
        all_fails.extend(fails.into_iter().map(|f| format!("{}: {f}", srv.name())));

        let mc = sb.t("Mixed Case Table");
        let src = if srv == Srv::Pg { "edge.\"Mixed Case Table\"" } else { "rowjoin_edge.`Mixed Case Table`" };
        match srv {
            Srv::Pg => exec(drv, &format!("CREATE TABLE {mc} (LIKE {src} INCLUDING ALL)")),
            _ => exec(drv, &format!("CREATE TABLE {mc} LIKE {src}")),
        };
        exec(drv, &format!("INSERT INTO {mc} SELECT * FROM {src}"));
        let order = if srv == Srv::Pg { "\"Id\"" } else { "`Id`" };
        let fails = identity_roundtrip(drv, srv, &format!("SELECT * FROM {mc}"), &sb.schema(), &sb.bare("Mixed Case Table"), order);
        report(&format!("{}: Mixed Case Table", srv.name()), &fails);
        all_fails.extend(fails.into_iter().map(|f| format!("{}: {f}", srv.name())));

        sb.drop_all(drv);
    }
    assert!(all_fails.is_empty(), "\n{}", all_fails.join("\n"));
}

// ───────────────────────────── 2. Typed input for every type ─────────────────────────────

/// One check: what the user typed and what must end up in the database (`None` expected means error and rollback).
struct Case {
    column: &'static str,
    input: &'static str,
    /// Expected value in the database (as the server returns it), `Err(())` means the edit must be rejected
    expect: Result<Option<&'static str>, ()>,
}

const fn ok(column: &'static str, input: &'static str, stored: &'static str) -> Case {
    Case { column, input, expect: Ok(Some(stored)) }
}
const fn null(column: &'static str, input: &'static str) -> Case {
    Case { column, input, expect: Ok(None) }
}
const fn rejected(column: &'static str, input: &'static str) -> Case {
    Case { column, input, expect: Err(()) }
}

/// Edits row id=1 for each case; after every edit checks the value in the database,
/// that row id=2 and the other columns are untouched, that the grid shows the saved value,
/// and then re-edits the same cell from the grid data (the user fixed it again without re-running the query).
fn run_cases(drv: &mut dyn Driver, srv: Srv, table_q: &str, schema: &str, bare: &str, cases: &[Case]) -> Vec<String> {
    let select = format!("SELECT * FROM {table_q} ORDER BY id");
    let mut fails = Vec::new();
    for case in cases {
        let (mut rs, t) = load_ok(drv, &select);
        let c = col(&rs, case.column);
        let before = snapshot(drv, srv, schema, bare, "id");
        let value = typed(&t, c, case.input);
        let outcome = value.clone().map(|v| {
            let mut edits = BTreeMap::new();
            edits.insert((0, c), v);
            (save_and_refresh(drv, &t, &mut rs, edits), ())
        });
        let after = snapshot(drv, srv, schema, bare, "id");
        let what = format!("{} ← {:?}", case.column, short(case.input));
        match (&case.expect, outcome) {
            (Err(()), Err(_)) => {}
            (Err(()), Ok((out, _))) if out.error.is_some() => {
                if before != after {
                    fails.push(format!("{what}: error, but the data changed: {:?}", diff(&before, &after)));
                }
            }
            (Err(()), Ok(_)) => {
                let now = one(drv, &format!("SELECT {} FROM {table_q} WHERE id = 1", ident_for(srv, case.column)));
                fails.push(format!("{what}: must be rejected, but stored {:?}", now.as_deref().map(short)));
            }
            (Ok(_), Err(e)) => fails.push(format!("{what}: input rejected by the editor: {e}")),
            (Ok(_), Ok((out, _))) if out.error.is_some() => fails.push(format!("{what}: write error: {}", first_line(out.error.as_deref().unwrap()))),
            (Ok(exp), Ok((_, ()))) => {
                let now = one(drv, &format!("SELECT {} FROM {table_q} WHERE id = 1", ident_for(srv, case.column)));
                if now.as_deref() != *exp {
                    fails.push(format!("{what}: in the database {:?}, expected {:?}", now.as_deref().map(short), exp.map(short)));
                }
                // nothing but this cell changed
                let changed: Vec<String> = diff(&before, &after);
                let expected_changes = if srv == Srv::Pg { 1 } else { usize::from(before[0][c] != after[0][c]) };
                if changed.len() > expected_changes || before.get(1) != after.get(1) {
                    fails.push(format!("{what}: extra changes: {changed:?}"));
                }
                // after saving, the grid shows what is stored in the database
                if rs.rows[0][c] != now {
                    fails.push(format!(
                        "{what}: the grid after saving shows {:?}, but the database has {:?}",
                        rs.rows[0][c].as_deref().map(short),
                        now.as_deref().map(short)
                    ));
                }
                // re-edit the same cell from the grid data after saving
                let mut again = BTreeMap::new();
                again.insert((0, c), rs.rows[1][c].clone());
                if again[&(0, c)] != rs.rows[0][c] {
                    let out = save(drv, &t, &rs, &again);
                    if let Some(e) = out.error {
                        fails.push(format!("{what}: re-editing after saving failed: {}", first_line(&e)));
                    }
                }
            }
        }
        // restore row 1 (a copy of row 2 with id=1 is not needed — we restore from the backup)
        restore(drv, srv, table_q);
    }
    fails
}

fn ident_for(srv: Srv, name: &str) -> String {
    sql::quote_ident(if srv == Srv::Pg { Dialect::Postgres } else { Dialect::MySql }, name)
}

/// Restore rows from `<table>_bak` (created by the test next to the main table).
fn restore(drv: &mut dyn Driver, srv: Srv, table_q: &str) {
    let bak = bak_name(srv, table_q);
    exec(drv, &format!("DELETE FROM {table_q}"));
    exec(drv, &format!("INSERT INTO {table_q} SELECT * FROM {bak}"));
}

fn bak_name(srv: Srv, table_q: &str) -> String {
    match srv {
        Srv::Pg => format!("{}_bak\"", table_q.trim_end_matches('"')),
        _ => format!("{}_bak`", table_q.trim_end_matches('`')),
    }
}

#[test]
#[ignore = "needs the servers from docker/"]
fn live_typed_values_postgres() {
    let srv = Srv::Pg;
    let Some(mut drv) = srv.connect() else { return };
    let drv = drv.as_mut();
    let sb = Sandbox::new(srv, drv, "pgtypes");
    let t = sb.t("v");
    exec(drv, "CREATE TYPE it_pgtypes.mood AS ENUM ('рад', 'грустно')");
    exec(
        drv,
        &format!(
            "CREATE TABLE {t} (id integer PRIMARY KEY, c_int integer, c_big bigint, c_num numeric(12,2), c_real real, c_double double precision, \
             c_money money, c_bool boolean, c_char char(5), c_vc varchar(5), c_text text, c_nn text NOT NULL DEFAULT 'x', c_bytea bytea, \
             c_date date, c_time time, c_timetz timetz, c_ts timestamp, c_tstz timestamptz, c_interval interval, c_uuid uuid, c_json json, \
             c_jsonb jsonb, c_xml xml, c_inet inet, c_arr integer[], c_tarr text[], c_enum it_pgtypes.mood, c_dom types.email)"
        ),
    );
    exec(
        drv,
        &format!(
            "INSERT INTO {t} VALUES (1, 1, 1, 1.00, 0.5, 0.5, 1, true, 'a', 'a', 'a', 'a', '\\x00', '2025-01-01', '10:00', '10:00+00', \
             '2025-01-01 10:00', '2025-01-01 10:00+00', '1 day', '00000000-0000-0000-0000-000000000001', '{{}}', '{{}}', '<a/>', '10.0.0.1', \
             '{{1}}', '{{a}}', 'рад', 'a@b'), \
             (2, 2, 2, 2.00, 2.5, 2.5, 2, false, 'b', 'b', 'b', 'b', '\\x01', '2025-01-02', '11:00', '11:00+00', \
             '2025-01-02 11:00', '2025-01-02 11:00+00', '2 days', '00000000-0000-0000-0000-000000000002', '[]', '[]', '<b/>', '10.0.0.2', \
             '{{2}}', '{{b}}', 'грустно', 'c@d')"
        ),
    );
    exec(drv, &format!("CREATE TABLE {} AS SELECT * FROM {t}", bak_name(srv, &t)));
    let long = "0123456789".repeat(100_000);
    let long: &'static str = Box::leak(long.into_boxed_str());
    let cases = [
        ok("c_int", "42", "42"),
        ok("c_int", "-2147483648", "-2147483648"),
        rejected("c_int", "2147483648"),
        rejected("c_int", "12a"),
        ok("c_big", "9223372036854775807", "9223372036854775807"),
        ok("c_num", "109,5", "109.50"),
        ok("c_num", "1e3", "1000.00"),
        ok("c_num", "-0.005", "-0.01"),
        ok("c_real", "0.1", "0.1"),
        ok("c_real", "3.4e38", "3.4e+38"),
        ok("c_double", "0.1", "0.1"),
        ok("c_double", "1e-300", "1e-300"),
        ok("c_double", "NaN", "NaN"),
        ok("c_money", "1234.5", "$1,234.50"),
        ok("c_bool", "false", "f"),
        ok("c_bool", "да", "t"),
        ok("c_char", "ab", "ab   "),
        rejected("c_vc", "abcdef"),
        ok("c_vc", "абвгд", "абвгд"),
        ok("c_text", "O'Hara \\ \"q\" ; DROP TABLE x; --", "O'Hara \\ \"q\" ; DROP TABLE x; --"),
        ok("c_text", "\\x41 \\n \\\\ E'\\''", "\\x41 \\n \\\\ E'\\''"),
        ok("c_text", "строка1\nстрока2\r\n\tтаб", "строка1\nстрока2\r\n\tтаб"),
        ok("c_text", "👨‍👩‍👧 🇰🇿 مرحبا שלום й\u{0306} \u{200B}\u{FEFF}\u{00A0}", "👨‍👩‍👧 🇰🇿 مرحبا שלום й\u{0306} \u{200B}\u{FEFF}\u{00A0}"),
        ok("c_text", "   ", "   "),
        ok("c_text", "", ""),
        ok("c_text", long, long),
        rejected("c_nn", "\u{0}"),
        ok("c_bytea", "\\x00ff10", "\\x00ff10"),
        ok("c_bytea", "hello", "\\x68656c6c6f"),
        ok("c_date", "2024-02-29", "2024-02-29"),
        rejected("c_date", "2023-02-29"),
        ok("c_date", "infinity", "infinity"),
        null("c_date", ""),
        ok("c_time", "23:59:59.999999", "23:59:59.999999"),
        ok("c_timetz", "10:00+03", "10:00:00+03"),
        ok("c_ts", "2024-01-01 10:00:00", "2024-01-01 10:00:00"),
        ok("c_tstz", "2024-01-01 10:00:00+05", "2024-01-01 05:00:00+00"),
        ok("c_interval", "1 day 02:00", "1 day 02:00:00"),
        ok("c_uuid", "A0EEBC99-9C0B-4EF8-BB6D-6BB9BD380A11", "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11"),
        rejected("c_uuid", "not-a-uuid"),
        ok("c_json", "{\"b\":1,  \"a\":\"\\n\"}", "{\"b\":1,  \"a\":\"\\n\"}"),
        ok("c_jsonb", "{\"b\":1,  \"a\":2}", "{\"a\": 2, \"b\": 1}"),
        rejected("c_jsonb", "{oops"),
        ok("c_xml", "<x>1 &amp; 2</x>", "<x>1 &amp; 2</x>"),
        ok("c_inet", "192.168.0.1/24", "192.168.0.1/24"),
        ok("c_arr", "{1,2,3}", "{1,2,3}"),
        ok("c_tarr", "{\"с \\\"кавычкой\\\"\",NULL,\"a,b\"}", "{\"с \\\"кавычкой\\\"\",NULL,\"a,b\"}"),
        ok("c_enum", "грустно", "грустно"),
        rejected("c_enum", "злой"),
        rejected("c_dom", "не-почта"),
    ];
    let fails = run_cases(drv, srv, &t, &sb.schema(), "v", &cases);
    report("PostgreSQL: typed values", &fails);

    // NULL: allowed in a nullable column ("Set NULL" menu item), an error and rollback in NOT NULL
    let (rs, tg) = load_ok(drv, &format!("SELECT * FROM {t} ORDER BY id"));
    let mut edits = BTreeMap::new();
    edits.insert((0, col(&rs, "c_text")), None);
    assert!(save(drv, &tg, &rs, &edits).error.is_none());
    assert_eq!(one(drv, &format!("SELECT c_text IS NULL FROM {t} WHERE id = 1")).as_deref(), Some("t"));
    let mut edits = BTreeMap::new();
    edits.insert((1, col(&rs, "c_text")), Some("ok".into()));
    edits.insert((0, col(&rs, "c_nn")), None);
    let out = save(drv, &tg, &rs, &edits);
    assert!(out.error.is_some(), "NOT NULL must reject NULL");
    assert_eq!(one(drv, &format!("SELECT c_text FROM {t} WHERE id = 2")).as_deref(), Some("b"), "the whole batch rolls back");

    sb.drop_all(drv);
    assert!(fails.is_empty(), "\n{}", fails.join("\n"));
}

#[test]
#[ignore = "needs the servers from docker/"]
fn live_typed_values_mysql() {
    let mut all = Vec::new();
    for srv in MYSQLS {
        let Some(mut drv) = srv.connect() else { continue };
        let drv = drv.as_mut();
        let sb = Sandbox::new(srv, drv, "mytypes");
        let t = sb.t("v");
        exec(
            drv,
            &format!(
                "CREATE TABLE {t} (id INT PRIMARY KEY, c_tiny TINYINT, c_utiny TINYINT UNSIGNED, c_int INT, c_ubig BIGINT UNSIGNED, \
                 c_dec DECIMAL(12,2), c_float FLOAT, c_double DOUBLE, c_bool BOOLEAN, c_char CHAR(5), c_vc VARCHAR(5), c_text MEDIUMTEXT, \
                 c_nn VARCHAR(20) NOT NULL DEFAULT 'x', c_date DATE, c_time TIME(6), c_dt DATETIME(6), c_ts TIMESTAMP(3) NULL DEFAULT NULL, \
                 c_year YEAR, c_enum ENUM('рад','грустно'), c_set SET('red','green','blue'), c_json JSON, c_latin VARCHAR(20) CHARACTER SET latin1) \
                 ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci"
            ),
        );
        exec(
            drv,
            &format!(
                "INSERT INTO {t} VALUES (1, 1, 1, 1, 1, 1.00, 0.5, 0.5, 1, 'a', 'a', 'a', 'a', '2025-01-01', '10:00', '2025-01-01 10:00', \
                 '2025-01-01 10:00', 2025, 'рад', 'red', '{{}}', 'a'), \
                 (2, 2, 2, 2, 2, 2.00, 2.5, 2.5, 0, 'b', 'b', 'b', 'b', '2025-01-02', '11:00', '2025-01-02 11:00', \
                 '2025-01-02 11:00', 2026, 'грустно', 'blue', '[]', 'b')"
            ),
        );
        exec(drv, &format!("CREATE TABLE {} AS SELECT * FROM {t}", bak_name(srv, &t)));
        let long = "0123456789".repeat(100_000);
        let long: &'static str = Box::leak(long.into_boxed_str());
        let cases = [
            ok("c_tiny", "-128", "-128"),
            rejected("c_tiny", "128"),
            rejected("c_utiny", "-1"),
            ok("c_ubig", "18446744073709551615", "18446744073709551615"),
            ok("c_dec", "109,5", "109.50"),
            ok("c_float", "0.1", "0.1"),
            ok("c_double", "0.1", "0.1"),
            ok("c_double", "1e-300", "1e-300"),
            ok("c_bool", "нет", "0"),
            ok("c_char", "ab", "ab"),
            rejected("c_vc", "abcdef"),
            ok("c_vc", "абвгд", "абвгд"),
            ok("c_text", "O'Hara \\ \"q\" ; DROP TABLE x; --", "O'Hara \\ \"q\" ; DROP TABLE x; --"),
            ok("c_text", "\\0 \\n \\\\ \\' \\Z \\%", "\\0 \\n \\\\ \\' \\Z \\%"),
            ok("c_text", "строка1\nстрока2\r\n\tтаб", "строка1\nстрока2\r\n\tтаб"),
            ok("c_text", "до\u{0}после \u{1A}", "до\u{0}после \u{1A}"),
            ok("c_text", "👨‍👩‍👧 🇰🇿 مرحبا שלום й\u{0306} \u{200B}\u{FEFF}\u{00A0}", "👨‍👩‍👧 🇰🇿 مرحبا שלום й\u{0306} \u{200B}\u{FEFF}\u{00A0}"),
            ok("c_text", "", ""),
            ok("c_text", long, long),
            ok("c_date", "2024-02-29", "2024-02-29"),
            rejected("c_date", "2023-02-29"),
            null("c_date", ""),
            ok("c_time", "-12:30:00", "-12:30:00.000000"),
            ok("c_dt", "2024-01-01 10:00:00.123456", "2024-01-01 10:00:00.123456"),
            ok("c_ts", "2024-01-01 10:00:00.5", "2024-01-01 10:00:00.500"),
            ok("c_year", "1999", "1999"),
            ok("c_enum", "грустно", "грустно"),
            rejected("c_enum", "злой"),
            ok("c_set", "red,green", "red,green"),
            ok("c_json", "{\"a\": \"\\n\", \"b\": 1}", "{\"a\": \"\\n\", \"b\": 1}"),
            rejected("c_json", "{oops"),
            ok("c_latin", "café", "café"),
            rejected("c_latin", "кириллица"),
        ];
        let fails = run_cases(drv, srv, &t, &sb.schema(), &sb.bare("v"), &cases);
        report(&format!("{}: typed values", srv.name()), &fails);
        all.extend(fails.into_iter().map(|f| format!("{}: {f}", srv.name())));

        // no-backslash-escape mode: literals must not depend on the server mode
        exec(drv, "SET SESSION sql_mode = CONCAT(@@sql_mode, ',NO_BACKSLASH_ESCAPES,ANSI_QUOTES')");
        let fails =
            run_cases(drv, srv, &t, &sb.schema(), &sb.bare("v"), &[ok("c_text", "a\\b\\\\c\\'d", "a\\b\\\\c\\'d"), ok("c_vc", "'\"`", "'\"`")]);
        report(&format!("{}: NO_BACKSLASH_ESCAPES + ANSI_QUOTES", srv.name()), &fails);
        all.extend(fails.into_iter().map(|f| format!("{}: {f}", srv.name())));
        exec(drv, "SET SESSION sql_mode = DEFAULT");

        sb.drop_all(drv);
    }
    assert!(all.is_empty(), "\n{}", all.join("\n"));
}

// ───────────────────────────── 3. Conflicts and batch rollback ─────────────────────────────

fn simple_table(drv: &mut dyn Driver, srv: Srv, t: &str) {
    let text = if srv == Srv::Pg { "text" } else { "VARCHAR(100)" };
    exec(drv, &format!("CREATE TABLE {t} (id INT PRIMARY KEY, title {text} NOT NULL, note {text}, qty INT CHECK (qty >= 0))"));
    exec(drv, &format!("INSERT INTO {t} VALUES (1, 'один', 'n1', 1), (2, 'два', 'n2', 2), (3, 'три', NULL, 3)"));
}

#[test]
#[ignore = "needs the servers from docker/"]
fn live_conflicts_roll_back_whole_batch() {
    for srv in ALL {
        let (Some(mut a), Some(mut b)) = (srv.connect(), srv.connect()) else { continue };
        let (drv, other) = (a.as_mut(), b.as_mut());
        let sb = Sandbox::new(srv, drv, "conf");
        let t = sb.t("t");
        simple_table(drv, srv, &t);
        let select = format!("SELECT * FROM {t} ORDER BY id");
        let titles = |d: &mut dyn Driver| rows(d, &format!("SELECT title, note, qty FROM {t} ORDER BY id"));
        let initial = titles(drv);

        // (a) another session changed the same cell after the read → the whole batch rolls back
        let (rs, tg) = load_ok(drv, &select);
        exec(other, &format!("UPDATE {t} SET title = 'чужая правка' WHERE id = 2"));
        let mut edits = BTreeMap::new();
        edits.insert((0, col(&rs, "title")), Some("моя 1".into()));
        edits.insert((1, col(&rs, "title")), Some("моя 2".into()));
        let out = save(drv, &tg, &rs, &edits);
        assert!(out.error.is_some(), "{}: conflict not detected", srv.name());
        let now = titles(drv);
        assert_eq!(now[0], initial[0], "{}: the first edit of the batch must roll back", srv.name());
        assert_eq!(now[1][0].as_deref(), Some("чужая правка"), "{}: the other session's edit must not be lost", srv.name());
        exec(other, &format!("UPDATE {t} SET title = 'два' WHERE id = 2"));

        // (b) another session changed ANOTHER column of the same row → our edit succeeds and does not overwrite theirs
        let (rs, tg) = load_ok(drv, &select);
        exec(other, &format!("UPDATE {t} SET note = 'чужая' WHERE id = 1"));
        let mut edits = BTreeMap::new();
        edits.insert((0, col(&rs, "title")), Some("моя".into()));
        let out = save(drv, &tg, &rs, &edits);
        assert!(out.error.is_none(), "{}: {:?}", srv.name(), out.error);
        assert_eq!(titles(drv)[0], vec![Some("моя".into()), Some("чужая".into()), Some("1".into())], "{}", srv.name());
        exec(other, &format!("UPDATE {t} SET title = 'один', note = 'n1' WHERE id = 1"));

        // (c) the row was deleted → error, the batch rolls back
        let (rs, tg) = load_ok(drv, &select);
        exec(other, &format!("DELETE FROM {t} WHERE id = 3"));
        let mut edits = BTreeMap::new();
        edits.insert((0, col(&rs, "note")), Some("x".into()));
        edits.insert((2, col(&rs, "note")), Some("y".into()));
        assert!(save(drv, &tg, &rs, &edits).error.is_some(), "{}", srv.name());
        assert_eq!(titles(drv)[0], initial[0], "{}", srv.name());
        exec(other, &format!("INSERT INTO {t} VALUES (3, 'три', NULL, 3)"));

        // (d) a server error in the middle of the batch (CHECK) → rollback
        let (rs, tg) = load_ok(drv, &select);
        let mut edits = BTreeMap::new();
        edits.insert((0, col(&rs, "qty")), Some("10".into()));
        edits.insert((1, col(&rs, "qty")), Some("-1".into()));
        edits.insert((2, col(&rs, "qty")), Some("30".into()));
        let out = save(drv, &tg, &rs, &edits);
        // MySQL 5.7 does not enforce CHECK — there the batch succeeds
        if srv == Srv::My57 {
            assert!(out.error.is_none());
            exec(drv, &format!("UPDATE {t} SET qty = id"));
        } else {
            assert!(out.error.is_some(), "{}", srv.name());
            assert_eq!(titles(drv), initial, "{}", srv.name());
        }

        // (e) the key in the selection was changed (key edit) and the second cell of the same row is edited right after
        let (rs, tg) = load_ok(drv, &select);
        let mut edits = BTreeMap::new();
        edits.insert((0, col(&rs, "id")), Some("10".into()));
        edits.insert((0, col(&rs, "title")), Some("десять".into()));
        let out = save(drv, &tg, &rs, &edits);
        assert!(out.error.is_none(), "{}: {:?}", srv.name(), out.error);
        assert_eq!(one(drv, &format!("SELECT title FROM {t} WHERE id = 10")).as_deref(), Some("десять"), "{}", srv.name());
        assert_eq!(one(drv, &format!("SELECT COUNT(*) FROM {t}")).as_deref(), Some("3"), "{}", srv.name());

        // (f) editing the key to an already used value → uniqueness error and rollback
        let (rs, tg) = load_ok(drv, &select);
        let mut edits = BTreeMap::new();
        edits.insert((0, col(&rs, "note")), Some("до ошибки".into()));
        edits.insert((1, col(&rs, "id")), Some("2".into()));
        assert!(save(drv, &tg, &rs, &edits).error.is_some(), "{}", srv.name());
        assert_eq!(one(drv, &format!("SELECT note FROM {t} WHERE id = 2")).as_deref(), Some("n2"), "{}", srv.name());

        eprintln!("OK   {}: conflicts and rollback", srv.name());
        sb.drop_all(drv);
    }
}

#[test]
#[ignore = "needs the servers from docker/"]
fn live_triggers_generated_and_refusals() {
    for srv in ALL {
        let Some(mut d) = srv.connect() else { continue };
        let drv = d.as_mut();
        let pg = srv == Srv::Pg;
        let edge = if pg { "edge" } else { "rowjoin_edge" };
        let sb = Sandbox::new(srv, drv, "trg");

        // copies of the edge tables — the shared data stays untouched even if the rollback fails
        let locked = sb.t("locked_rows");
        let generated = sb.t("generated_cols");
        if pg {
            exec(drv, &format!("CREATE TABLE {locked} (LIKE edge.locked_rows INCLUDING ALL)"));
            exec(drv, &format!("CREATE TRIGGER it_guard BEFORE UPDATE OR DELETE ON {locked} FOR EACH ROW EXECUTE FUNCTION edge.reject_locked()"));
            exec(drv, &format!("CREATE TABLE {generated} (LIKE edge.generated_cols INCLUDING ALL)"));
            exec(drv, &format!("INSERT INTO {generated} (price, qty) SELECT price, qty FROM edge.generated_cols ORDER BY id"));
        } else {
            exec(drv, &format!("CREATE TABLE {locked} LIKE rowjoin_edge.locked_rows"));
            exec_trigger(
                srv,
                drv,
                &format!(
                    "CREATE TRIGGER {} BEFORE UPDATE ON {locked} FOR EACH ROW BEGIN IF OLD.locked THEN \
                     SIGNAL SQLSTATE '45000' SET MESSAGE_TEXT = 'Строка заблокирована: снимите флаг locked'; END IF; END",
                    sb.bare("guard")
                ),
            );
            exec(drv, &format!("CREATE TABLE {generated} LIKE rowjoin_edge.generated_cols"));
            exec(drv, &format!("INSERT INTO {generated} (id, price, qty) SELECT id, price, qty FROM rowjoin_edge.generated_cols"));
        }
        exec(drv, &format!("INSERT INTO {locked} SELECT * FROM {edge}.locked_rows"));

        // the trigger refuses the edit of row 2: the three-row batch rolls back as a whole
        let before = rows(drv, &format!("SELECT * FROM {locked} ORDER BY id"));
        let (rs, tg) = load_ok(drv, &format!("SELECT * FROM {locked} ORDER BY id"));
        let mut edits = BTreeMap::new();
        for r in 0..3 {
            edits.insert((r, col(&rs, "title")), Some(format!("правка {r}")));
        }
        let out = save(drv, &tg, &rs, &edits);
        assert!(out.error.as_deref().is_some_and(|e| e.contains("аблокирована")), "{}: {:?}", srv.name(), out.error);
        assert_eq!(rows(drv, &format!("SELECT * FROM {locked} ORDER BY id")), before, "{}: rollback", srv.name());

        // generated column: the server catalog names it as such — the app itself does not write the edit
        let before = rows(drv, &format!("SELECT * FROM {generated} ORDER BY id"));
        let (rs, tg) = load_ok(drv, &format!("SELECT * FROM {generated} ORDER BY id"));
        assert!(tg.col(col(&rs, "total")).is_some_and(|c| !c.writable()), "{}: total — GENERATED", srv.name());
        let mut edits = BTreeMap::new();
        edits.insert((0, col(&rs, "price")), Some("1.00".into()));
        edits.insert((0, col(&rs, "total")), Some("999.00".into()));
        assert!(tg.statements(&rs, &edits).is_empty(), "{}: a generated column cannot be written", srv.name());
        // bypassing the app, the server would refuse as well
        let forced = format!("UPDATE {generated} SET total = 999.00 WHERE id = {}", rs.rows[0][col(&rs, "id")].as_deref().unwrap());
        assert!(apply_changes(drv, &tg.schema, &tg.table, &[forced]).error.is_some(), "{}", srv.name());
        assert_eq!(rows(drv, &format!("SELECT * FROM {generated} ORDER BY id")), before, "{}", srv.name());
        // a regular column of the same table is editable, the generated one is recomputed by the server
        let mut edits = BTreeMap::new();
        edits.insert((0, col(&rs, "qty")), Some("10".into()));
        assert!(save(drv, &tg, &rs, &edits).error.is_none(), "{}", srv.name());

        // join, DISTINCT, key under an alias, two sources — read-only
        // (a table without a primary key is edited by all columns — live_keyless_tables_and_foreign_keys)
        for q in [
            format!("SELECT e.* FROM {edge}.employees e JOIN {edge}.departments d ON d.id = e.department_id"),
            format!("SELECT DISTINCT * FROM {edge}.departments"),
            format!("SELECT id AS department_id, name, upper(name) AS id FROM {edge}.departments"),
            format!("SELECT * FROM {edge}.customers, {edge}.departments"),
        ] {
            assert!(load(drv, &q).1.is_err(), "{}: {q} must be read-only", srv.name());
        }
        let view = if pg { "SELECT * FROM public.order_totals LIMIT 5" } else { "SELECT * FROM rowjoin_test.order_totals LIMIT 5" };
        assert!(load(drv, view).1.is_err(), "{}: a view without a key is read-only", srv.name());

        // MyISAM: the edit is rejected by the table check, nothing changes
        if !pg {
            let t = sb.t("myisam");
            exec(drv, &format!("CREATE TABLE {t} (id INT PRIMARY KEY, title VARCHAR(100) NOT NULL) ENGINE=MyISAM"));
            exec(drv, &format!("INSERT INTO {t} VALUES (1, 'a'), (2, 'b')"));
            let (rs, tg) = load_ok(drv, &format!("SELECT * FROM {t} ORDER BY id"));
            let mut edits = BTreeMap::new();
            edits.insert((0, col(&rs, "title")), Some("нельзя".into()));
            let out = save(drv, &tg, &rs, &edits);
            assert!(out.error.is_some(), "{}: MyISAM must be rejected", srv.name());
            assert_eq!(one(drv, &format!("SELECT title FROM {t} WHERE id = 1")).as_deref(), Some("a"), "{}", srv.name());
        }
        eprintln!("OK   {}: triggers, generated columns, refusals", srv.name());
        sb.drop_all(drv);
    }
}

#[test]
#[ignore = "needs the servers from docker/"]
fn live_audited_trigger_and_stale_grid() {
    // the trigger changes version/updated_at: after saving, the grid re-reads the row and shows their new
    // values, while an edit from a stale grid (someone else changed the row) is rejected
    for srv in ALL {
        let Some(mut d) = srv.connect() else { continue };
        let drv = d.as_mut();
        let sb = Sandbox::new(srv, drv, "aud");
        let t = sb.t("audited");
        let src = if srv == Srv::Pg { "edge.audited" } else { "rowjoin_edge.audited" };
        if srv == Srv::Pg {
            exec(drv, &format!("CREATE TABLE {t} (LIKE {src} INCLUDING ALL)"));
            exec(drv, &format!("CREATE TRIGGER it_touch BEFORE UPDATE ON {t} FOR EACH ROW EXECUTE FUNCTION edge.touch_audited()"));
        } else {
            exec(drv, &format!("CREATE TABLE {t} LIKE {src}"));
            exec_trigger(
                srv,
                drv,
                &format!(
                    "CREATE TRIGGER {} BEFORE UPDATE ON {t} FOR EACH ROW SET NEW.version = OLD.version + 1, NEW.updated_at = CURRENT_TIMESTAMP(6)",
                    sb.bare("touch")
                ),
            );
        }
        exec(drv, &format!("INSERT INTO {t} SELECT * FROM {src}"));
        let (mut rs, tg) = load_ok(drv, &format!("SELECT * FROM {t} ORDER BY id"));
        let mut edits = BTreeMap::new();
        edits.insert((0, col(&rs, "title")), Some("первая".into()));
        assert!(save_and_refresh(drv, &tg, &mut rs, edits).error.is_none());
        // the trigger changed version — the grid shows the new value from the database
        assert_eq!(rs.rows[0][col(&rs, "version")].as_deref(), Some("2"), "{}", srv.name());
        let mut edits = BTreeMap::new();
        edits.insert((0, col(&rs, "title")), Some("вторая".into()));
        assert!(save_and_refresh(drv, &tg, &mut rs, edits).error.is_none(), "{}: re-edit of the same cell", srv.name());
        // version from the grid is current — editing it succeeds (the trigger sets its own anyway)
        let mut edits = BTreeMap::new();
        edits.insert((0, col(&rs, "version")), Some("100".into()));
        assert!(save_and_refresh(drv, &tg, &mut rs, edits).error.is_none(), "{}", srv.name());
        assert_eq!(rs.rows[0][col(&rs, "version")].as_deref(), Some("4"), "{}", srv.name());
        // but if someone else changed the version, an edit from the stale grid is rejected
        exec(drv, &format!("UPDATE {t} SET title = 'чужая' WHERE id = 1"));
        let mut edits = BTreeMap::new();
        edits.insert((0, col(&rs, "version")), Some("100".into()));
        let out = save(drv, &tg, &rs, &edits);
        assert!(out.error.is_some(), "{}: version in the grid is stale — the write must be rejected", srv.name());
        assert_eq!(one(drv, &format!("SELECT version FROM {t} WHERE id = 1")).as_deref(), Some("5"), "{}", srv.name());
        eprintln!("OK   {}: audited trigger", srv.name());
        sb.drop_all(drv);
    }
}

// ───────────────────────────── 4. Open user transaction ─────────────────────────────

#[test]
#[ignore = "needs the servers from docker/"]
fn live_user_transaction_uses_savepoint() {
    for srv in ALL {
        let (Some(mut a), Some(mut b)) = (srv.connect(), srv.connect()) else { continue };
        let (drv, other) = (a.as_mut(), b.as_mut());
        let sb = Sandbox::new(srv, drv, "tx");
        let t = sb.t("t");
        simple_table(drv, srv, &t);
        let select = format!("SELECT * FROM {t} ORDER BY id");
        let note = |d: &mut dyn Driver, id: i32| one(d, &format!("SELECT note FROM {t} WHERE id = {id}"));

        // the user opened a transaction in the console and already changed something
        assert!(run_script(drv, &["BEGIN".into()], 0).error.is_none());
        exec(drv, &format!("UPDATE {t} SET note = 'польз.' WHERE id = 3"));
        let (rs, tg) = load_ok(drv, &select);
        let mut edits = BTreeMap::new();
        edits.insert((0, col(&rs, "note")), Some("из таблицы".into()));
        let out = save(drv, &tg, &rs, &edits);
        assert!(out.error.is_none() && out.note.is_some(), "{}: {out:?}", srv.name());
        assert!(drv.in_transaction().unwrap(), "{}: the user's transaction must stay open", srv.name());
        assert_eq!(note(other, 1).as_deref(), Some("n1"), "{}: before the user's COMMIT nobody sees the edit", srv.name());

        // an error in the batch inside the user's transaction: rollback to the savepoint, their changes intact
        let mut edits = BTreeMap::new();
        edits.insert((1, col(&rs, "note")), Some("тоже".into()));
        edits.insert((2, col(&rs, "title")), Some("x".into()));
        edits.insert((2, col(&rs, "qty")), Some("-5".into()));
        let mut rs2 = rs.clone();
        rs2.rows[2][col(&rs, "note")] = Some("польз.".into());
        let out = save(drv, &tg, &rs2, &edits);
        if srv != Srv::My57 {
            assert!(out.error.is_some(), "{}", srv.name());
            assert!(drv.in_transaction().unwrap(), "{}: after rollback to the savepoint the transaction is still open", srv.name());
            assert_eq!(note(drv, 2).as_deref(), Some("n2"), "{}", srv.name());
            assert_eq!(note(drv, 3).as_deref(), Some("польз."), "{}", srv.name());
            assert_eq!(note(drv, 1).as_deref(), Some("из таблицы"), "{}", srv.name());
        }
        assert!(run_script(drv, &["ROLLBACK".into()], 0).error.is_none());
        assert_eq!(note(drv, 1).as_deref(), Some("n1"), "{}: the user's ROLLBACK also cancels the edits from the table", srv.name());
        assert_eq!(note(drv, 3), None, "{}", srv.name());

        // MySQL: autocommit=0 is a user transaction too
        if srv != Srv::Pg {
            exec(drv, "SET autocommit = 0");
            let (rs, tg) = load_ok(drv, &select);
            let mut edits = BTreeMap::new();
            edits.insert((0, col(&rs, "note")), Some("ac0".into()));
            let out = save(drv, &tg, &rs, &edits);
            assert!(out.error.is_none() && out.note.is_some(), "{}: {out:?}", srv.name());
            assert_eq!(note(other, 1).as_deref(), Some("n1"), "{}", srv.name());
            exec(drv, "COMMIT");
            assert_eq!(note(other, 1).as_deref(), Some("ac0"), "{}", srv.name());
            exec(drv, "SET autocommit = 1");
        }

        // PostgreSQL: the user's transaction is in an error state — the write is rejected, nothing is committed
        if srv == Srv::Pg {
            assert!(run_script(drv, &["BEGIN".into()], 0).error.is_none());
            let _ = drv.execute("SELECT 1/0", 0, usize::MAX);
            let (rs, tg) = (rs.clone(), tg.clone());
            let mut edits = BTreeMap::new();
            edits.insert((1, col(&rs, "note")), Some("в сломанной".into()));
            let out = save(drv, &tg, &rs, &edits);
            assert!(out.error.is_some(), "PG: aborted transaction");
            let _ = drv.execute("ROLLBACK", 0, usize::MAX);
            assert_eq!(note(drv, 2).as_deref(), Some("n2"));
        }
        eprintln!("OK   {}: user transaction", srv.name());
        sb.drop_all(drv);
    }
}

/// Manual commit on the data panel: a write opens a transaction and does not commit it; the next writes
/// go into the same transaction; COMMIT and ROLLBACK finish everything at once; an error in the batch rolls back the transaction we opened.
#[test]
#[ignore = "needs the servers from docker/"]
fn live_manual_commit_keeps_table_edits_in_a_transaction() {
    for srv in ALL {
        let (Some(mut a), Some(mut b)) = (srv.connect(), srv.connect()) else { continue };
        let (drv, other) = (a.as_mut(), b.as_mut());
        let sb = Sandbox::new(srv, drv, "mtx");
        let t = sb.t("t");
        simple_table(drv, srv, &t);
        let select = format!("SELECT * FROM {t} ORDER BY id");
        let note = |d: &mut dyn Driver, id: i32| one(d, &format!("SELECT note FROM {t} WHERE id = {id}"));
        let save_manual = |d: &mut dyn Driver, tg: &EditTarget, rs: &ResultSet, edits: &BTreeMap<(usize, usize), Cell>| {
            apply_changes_tx(d, &tg.schema, &tg.table, &tg.statements(rs, edits), &[], true)
        };
        let name = srv.name();

        // first write: there was no transaction — we opened one without committing
        assert!(!drv.in_transaction().unwrap(), "{name}");
        let (rs, tg) = load_ok(drv, &select);
        let nc = col(&rs, "note");
        let out = save_manual(drv, &tg, &rs, &BTreeMap::from([((0, nc), Some("ручная".into()))]));
        assert!(out.error.is_none() && out.note.is_some(), "{name}: {out:?}");
        assert!(drv.in_transaction().unwrap(), "{name}: the transaction must stay open");
        assert_eq!(note(other, 1).as_deref(), Some("n1"), "{name}: before COMMIT another session sees the old value");
        // second write into the same transaction (via a savepoint); this session's console sees both
        let (rs, tg) = load_ok(drv, &select);
        let out = save_manual(drv, &tg, &rs, &BTreeMap::from([((1, nc), Some("ещё".into()))]));
        assert!(out.error.is_none(), "{name}: {out:?}");
        assert!(drv.in_transaction().unwrap(), "{name}");
        assert_eq!((note(drv, 1).as_deref(), note(drv, 2).as_deref()), (Some("ручная"), Some("ещё")), "{name}");
        assert_eq!(note(other, 2).as_deref(), Some("n2"), "{name}");
        assert!(run_script(drv, &["COMMIT".into()], 0).error.is_none());
        assert!(!drv.in_transaction().unwrap(), "{name}");
        assert_eq!((note(other, 1).as_deref(), note(other, 2).as_deref()), (Some("ручная"), Some("ещё")), "{name}: COMMIT persisted both writes");

        // ROLLBACK cancels what was written
        let (rs, tg) = load_ok(drv, &select);
        let out = save_manual(drv, &tg, &rs, &BTreeMap::from([((2, nc), Some("откат".into()))]));
        assert!(out.error.is_none() && drv.in_transaction().unwrap(), "{name}: {out:?}");
        assert!(run_script(drv, &["ROLLBACK".into()], 0).error.is_none());
        assert_eq!(note(drv, 3), None, "{name}: ROLLBACK cancelled the write");

        // conflict in the second row of the batch: the transaction we opened rolls back as a whole and is not left hanging
        let (mut rs, tg) = load_ok(drv, &select);
        rs.rows[1][nc] = Some("устарело".into());
        let out = save_manual(drv, &tg, &rs, &BTreeMap::from([((0, nc), Some("x".into())), ((1, nc), Some("y".into()))]));
        assert!(out.error.is_some(), "{name}: row 2 changed — the batch is not written");
        assert!(!drv.in_transaction().unwrap(), "{name}: the transaction rolled back");
        assert_eq!((note(other, 1).as_deref(), note(other, 2).as_deref()), (Some("ручная"), Some("ещё")), "{name}");
        eprintln!("OK   {name}: manual commit of edits");
        sb.drop_all(drv);
    }
}

// ───────────────────────────── 5. Names, schemas, keys ─────────────────────────────

#[test]
#[ignore = "needs the servers from docker/"]
fn live_schema_is_bound_at_read_time() {
    for srv in ALL {
        let Some(mut d) = srv.connect() else { continue };
        let drv = d.as_mut();
        if srv == Srv::Pg {
            let a = Sandbox::new(srv, drv, "sa");
            let b = Sandbox::new(srv, drv, "sb");
            for (sb, v) in [(&a, "из A"), (&b, "из B")] {
                exec(drv, &format!("CREATE TABLE {} (id int PRIMARY KEY, v text)", sb.t("same")));
                exec(drv, &format!("INSERT INTO {} VALUES (1, '{v}')", sb.t("same")));
            }
            exec(drv, "SET search_path = it_sa, public");
            let (rs, tg) = load_ok(drv, "SELECT * FROM same");
            assert_eq!(tg.schema, "it_sa");
            exec(drv, "SET search_path = it_sb, public");
            let mut edits = BTreeMap::new();
            edits.insert((0, 1), Some("правка".into()));
            assert!(save(drv, &tg, &rs, &edits).error.is_none());
            assert_eq!(one(drv, "SELECT v FROM it_sa.same").as_deref(), Some("правка"));
            assert_eq!(one(drv, "SELECT v FROM it_sb.same").as_deref(), Some("из B"));
            // a temporary table with the same name does not intercept the UPDATE
            exec(drv, "SET search_path = it_sa, public");
            let (rs, tg) = load_ok(drv, "SELECT * FROM same");
            exec(drv, "CREATE TEMP TABLE same (id int PRIMARY KEY, v text)");
            exec(drv, "INSERT INTO same VALUES (1, 'правка')");
            let mut edits = BTreeMap::new();
            edits.insert((0, 1), Some("снова".into()));
            assert!(save(drv, &tg, &rs, &edits).error.is_none());
            assert_eq!(one(drv, "SELECT v FROM it_sa.same").as_deref(), Some("снова"));
            assert_eq!(one(drv, "SELECT v FROM pg_temp.same").as_deref(), Some("правка"));
            exec(drv, "DROP TABLE pg_temp.same");
            exec(drv, "SET search_path = DEFAULT");
            a.drop_all(drv);
            b.drop_all(drv);
        } else {
            let sb = Sandbox::new(srv, drv, "sch");
            let t = sb.t("same");
            exec(drv, &format!("CREATE TABLE {t} (id int PRIMARY KEY, v varchar(20))"));
            exec(drv, &format!("INSERT INTO {t} VALUES (1, 'из edge')"));
            exec(drv, "USE rowjoin_edge");
            let bare = sql::quote_ident(Dialect::MySql, &sb.bare("same"));
            let (rs, tg) = load_ok(drv, &format!("SELECT * FROM {bare}"));
            assert_eq!(tg.schema, "rowjoin_edge");
            exec(drv, "USE rowjoin_empty");
            exec(drv, &format!("CREATE TABLE {bare} (id int PRIMARY KEY, v varchar(20))"));
            exec(drv, &format!("INSERT INTO {bare} VALUES (1, 'из empty')"));
            let mut edits = BTreeMap::new();
            edits.insert((0, 1), Some("правка".into()));
            assert!(save(drv, &tg, &rs, &edits).error.is_none());
            assert_eq!(one(drv, &format!("SELECT v FROM {t}")).as_deref(), Some("правка"));
            assert_eq!(one(drv, &format!("SELECT v FROM rowjoin_empty.{bare}")).as_deref(), Some("из empty"));
            exec(drv, &format!("DROP TABLE rowjoin_empty.{bare}"));
            // a temporary table with the same name in the same database: the write is rejected, not redirected into it
            exec(drv, "USE rowjoin_edge");
            let (rs, tg) = load_ok(drv, &format!("SELECT * FROM {bare}"));
            exec(drv, &format!("CREATE TEMPORARY TABLE {bare} (id int PRIMARY KEY, v varchar(20))"));
            exec(drv, &format!("INSERT INTO {bare} VALUES (1, 'правка')"));
            let mut edits = BTreeMap::new();
            edits.insert((0, 1), Some("во временную?".into()));
            assert!(save(drv, &tg, &rs, &edits).error.is_some(), "{}: the temporary table shadows the real one", srv.name());
            exec(drv, &format!("DROP TEMPORARY TABLE {bare}"));
            assert_eq!(one(drv, &format!("SELECT v FROM {t}")).as_deref(), Some("правка"));
            sb.drop_all(drv);
        }
        eprintln!("OK   {}: schema is bound at read time", srv.name());
    }
}

#[test]
#[ignore = "needs the servers from docker/"]
fn live_odd_identifiers_composite_and_uuid_keys() {
    for srv in ALL {
        let Some(mut d) = srv.connect() else { continue };
        let drv = d.as_mut();
        let pg = srv == Srv::Pg;
        let sb = Sandbox::new(srv, drv, "names");
        let q = |s: &str| ident_for(srv, s);

        // Cyrillic, spaces, reserved words, quotes in names
        let t = sb.t("Сотрудники \"и\" `всё`");
        let text = if pg { "text" } else { "varchar(100)" };
        exec(
            drv,
            &format!(
                "CREATE TABLE {t} ({} int PRIMARY KEY, {} {text}, {} {text}, {} {text}, {} int)",
                q("ид"),
                q("Имя и \"фамилия\""),
                q("select"),
                q("back`tick"),
                q("Order")
            ),
        );
        exec(drv, &format!("INSERT INTO {t} VALUES (1, 'a', 'b', 'c', 1), (2, 'd', 'e', 'f', 2)"));
        let (rs, tg) = load_ok(drv, &format!("SELECT * FROM {t}"));
        let mut edits = BTreeMap::new();
        for c in 1..5 {
            edits.insert((0, c), Some(format!("{}", 10 + c)));
        }
        edits.insert((1, 0), Some("20".into()));
        let out = save(drv, &tg, &rs, &edits);
        assert!(out.error.is_none(), "{}: {:?}", srv.name(), out.error);
        let now = rows(drv, &format!("SELECT * FROM {t} ORDER BY 1"));
        assert_eq!(now[0], vec![Some("1".into()), Some("11".into()), Some("12".into()), Some("13".into()), Some("14".into())], "{}", srv.name());
        assert_eq!(now[1][0].as_deref(), Some("20"), "{}", srv.name());

        // composite key: editing one key part and a regular column
        let t = sb.t("comp");
        exec(drv, &format!("CREATE TABLE {t} (a int, b {text}, v {text}, PRIMARY KEY (a, b))"));
        exec(drv, &format!("INSERT INTO {t} VALUES (1, 'x', 'p'), (1, 'y', 'q'), (2, 'x', 'r')"));
        let (rs, tg) = load_ok(drv, &format!("SELECT v, b, a FROM {t} ORDER BY a, b"));
        assert_eq!(tg.key.len(), 2);
        let mut edits = BTreeMap::new();
        edits.insert((1, 1), Some("z".into()));
        edits.insert((1, 0), Some("Q".into()));
        assert!(save(drv, &tg, &rs, &edits).error.is_none(), "{}", srv.name());
        assert_eq!(
            rows(drv, &format!("SELECT a, b, v FROM {t} ORDER BY a, b")),
            vec![
                vec![Some("1".into()), Some("x".into()), Some("p".into())],
                vec![Some("1".into()), Some("z".into()), Some("Q".into())],
                vec![Some("2".into()), Some("x".into()), Some("r".into())]
            ],
            "{}",
            srv.name()
        );

        // UUID in the key and the case of key values (MySQL: case-insensitive string comparison)
        let t = sb.t("uuid");
        if pg {
            exec(drv, &format!("CREATE TABLE {t} (id uuid PRIMARY KEY, v text)"));
        } else {
            exec(drv, &format!("CREATE TABLE {t} (id char(36) PRIMARY KEY, v varchar(10))"));
        }
        exec(drv, &format!("INSERT INTO {t} VALUES ('a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11', 'x'), ('b0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11', 'y')"));
        let (rs, tg) = load_ok(drv, &format!("SELECT * FROM {t} ORDER BY id"));
        let mut edits = BTreeMap::new();
        edits.insert((0, 1), Some("X".into()));
        assert!(save(drv, &tg, &rs, &edits).error.is_none(), "{}", srv.name());
        assert_eq!(one(drv, &format!("SELECT v FROM {t} WHERE id = 'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11'")).as_deref(), Some("X"));
        assert_eq!(one(drv, &format!("SELECT v FROM {t} WHERE id = 'b0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11'")).as_deref(), Some("y"));

        // one column twice in the selection and reordered columns
        let t = sb.t("dup");
        exec(drv, &format!("CREATE TABLE {t} (id int PRIMARY KEY, a {text}, b {text})"));
        exec(drv, &format!("INSERT INTO {t} VALUES (1, 'a1', 'b1'), (2, 'a2', 'b2')"));
        let (rs, tg) = load_ok(drv, &format!("SELECT b, id, a, b FROM {t} ORDER BY id"));
        let mut edits = BTreeMap::new();
        edits.insert((1, 0), Some("B2".into()));
        edits.insert((1, 2), Some("A2".into()));
        assert!(save(drv, &tg, &rs, &edits).error.is_none(), "{}", srv.name());
        assert_eq!(
            rows(drv, &format!("SELECT a, b FROM {t} ORDER BY id")),
            vec![vec![Some("a1".into()), Some("b1".into())], vec![Some("A2".into()), Some("B2".into())]],
            "{}",
            srv.name()
        );

        // partitioned table: editing the partition key moves the row to another partition
        let t = sb.t("parts");
        if pg {
            exec(drv, &format!("CREATE TABLE {t} (id int, logdate date, sensor text, PRIMARY KEY (id, logdate)) PARTITION BY RANGE (logdate)"));
            exec(drv, &format!("CREATE TABLE it_names.parts_h1 PARTITION OF {t} FOR VALUES FROM ('2025-01-01') TO ('2025-07-01')"));
            exec(drv, &format!("CREATE TABLE it_names.parts_h2 PARTITION OF {t} FOR VALUES FROM ('2025-07-01') TO ('2026-01-01')"));
        } else {
            exec(
                drv,
                &format!(
                    "CREATE TABLE {t} (id int, logdate date, sensor varchar(10), PRIMARY KEY (id, logdate)) \
                     PARTITION BY RANGE COLUMNS (logdate) (PARTITION h1 VALUES LESS THAN ('2025-07-01'), PARTITION h2 VALUES LESS THAN (MAXVALUE))"
                ),
            );
        }
        exec(drv, &format!("INSERT INTO {t} VALUES (1, '2025-02-01', 'a'), (2, '2025-03-01', 'b')"));
        let (rs, tg) = load_ok(drv, &format!("SELECT * FROM {t} ORDER BY id"));
        let mut edits = BTreeMap::new();
        edits.insert((0, col(&rs, "logdate")), Some("2025-12-31".into()));
        edits.insert((0, col(&rs, "sensor")), Some("IT".into()));
        assert!(save(drv, &tg, &rs, &edits).error.is_none(), "{}", srv.name());
        assert_eq!(
            rows(drv, &format!("SELECT id, logdate, sensor FROM {t} ORDER BY id")),
            vec![
                vec![Some("1".into()), Some("2025-12-31".into()), Some("IT".into())],
                vec![Some("2".into()), Some("2025-03-01".into()), Some("b".into())]
            ],
            "{}",
            srv.name()
        );
        if pg {
            assert_eq!(one(drv, &format!("SELECT tableoid::regclass::text FROM {t} WHERE id = 1")).as_deref(), Some("it_names.parts_h2"));
        }

        eprintln!("OK   {}: names, composite and UUID keys, partitions", srv.name());
        sb.drop_all(drv);
    }
}

// ───────────────────────────── 6. MySQL without strict mode ─────────────────────────────

/// Without STRICT_* the server silently truncates and substitutes values (warning only).
/// An edit from the table must not "successfully" write something other than what the user typed.
#[test]
#[ignore = "needs the servers from docker/"]
fn live_mysql_non_strict_mode_never_silently_alters_values() {
    let mut fails = Vec::new();
    for srv in MYSQLS {
        let Some(mut d) = srv.connect() else { continue };
        let drv = d.as_mut();
        let sb = Sandbox::new(srv, drv, "lax");
        let t = sb.t("t");
        exec(
            drv,
            &format!("CREATE TABLE {t} (id int PRIMARY KEY, vc varchar(5), ti tinyint, d date, e enum('a','b'), dec2 decimal(5,2)) ENGINE=InnoDB"),
        );
        exec(drv, &format!("INSERT INTO {t} VALUES (1, 'abc', 1, '2025-01-01', 'a', 1.00)"));
        exec(drv, "SET SESSION sql_mode = ''");
        for (column, value) in [("vc", "abcdefgh"), ("ti", "1000"), ("d", "2023-02-30"), ("dec2", "123456.789")] {
            let (rs, tg) = load_ok(drv, &format!("SELECT * FROM {t}"));
            let before = rows(drv, &format!("SELECT * FROM {t}"));
            let mut edits = BTreeMap::new();
            edits.insert((0, col(&rs, column)), typed(&tg, col(&rs, column), value).unwrap());
            let out = save(drv, &tg, &rs, &edits);
            let after = rows(drv, &format!("SELECT * FROM {t}"));
            if out.error.is_none() {
                let stored = after[0][col(&rs, column)].clone();
                if stored.as_deref() != Some(value) {
                    fails.push(format!("{}: {column} ← {value:?} 'saved', but the database has {stored:?}", srv.name()));
                }
            } else if before != after {
                fails.push(format!("{}: {column}: error, but the data changed", srv.name()));
            }
            exec(drv, &format!("UPDATE {t} SET vc = 'abc', ti = 1, d = '2025-01-01', e = 'a', dec2 = 1.00"));
        }
        exec(drv, "SET SESSION sql_mode = DEFAULT");
        sb.drop_all(drv);
    }
    report("MySQL without strict mode", &fails);
    assert!(fails.is_empty(), "\n{}", fails.join("\n"));
}

/// Zero dates (inserted in the old non-strict mode) must stay editable in strict mode:
/// a neighbouring column of such a row can be fixed and the zero date itself replaced with a normal one.
#[test]
#[ignore = "needs the servers from docker/"]
fn live_mysql_zero_dates_can_be_fixed() {
    let mut fails = Vec::new();
    for srv in MYSQLS {
        let Some(mut d) = srv.connect() else { continue };
        let drv = d.as_mut();
        let sb = Sandbox::new(srv, drv, "zero");
        let t = sb.t("t");
        exec(drv, &format!("CREATE TABLE {t} (id int PRIMARY KEY, d date, dt datetime, note varchar(20)) ENGINE=InnoDB"));
        exec(drv, "SET SESSION sql_mode = ''");
        exec(drv, &format!("INSERT INTO {t} VALUES (1, '0000-00-00', '0000-00-00 00:00:00', 'a'), (2, '0000-00-00', '0000-00-00 00:00:00', 'b')"));
        exec(drv, "SET SESSION sql_mode = DEFAULT");
        let q = format!("SELECT * FROM {t} ORDER BY id");
        for (column, value) in [("note", "поправлено"), ("d", "2024-05-01"), ("dt", "2024-05-01 10:20:30")] {
            let (mut rs, tg) = load_ok(drv, &q);
            let before = rows(drv, &q);
            let c = col(&rs, column);
            let mut edits = BTreeMap::new();
            edits.insert((0, c), typed(&tg, c, value).unwrap());
            let out = save_and_refresh(drv, &tg, &mut rs, edits);
            let after = rows(drv, &q);
            match &out.error {
                Some(e) => fails.push(format!("{}: {column} ← {value:?} in a row with a zero date: {}", srv.name(), first_line(e))),
                None => {
                    if after[0][c].as_deref() != Some(value) {
                        fails.push(format!("{}: {column} ← {value:?}, but the database has {:?}", srv.name(), after[0][c]));
                    }
                    let mut expected = before.clone();
                    expected[0][c] = Some(value.into());
                    if after != expected {
                        fails.push(format!("{}: {column}: other values were touched: {:?} → {:?}", srv.name(), before, after));
                    }
                    if rs.rows != after {
                        fails.push(format!("{}: {column}: grid after saving {:?}, in the database {:?}", srv.name(), rs.rows, after));
                    }
                }
            }
        }
        sb.drop_all(drv);
    }
    report("MySQL: zero dates", &fails);
    assert!(fails.is_empty(), "\n{}", fails.join("\n"));
}

// ───────────────────────────── 7. Deleting rows ─────────────────────────────

/// "Save" with rows marked for deletion — the same statements as in the preview
/// (`EditTarget::batch`: first UPDATE the remaining rows, then DELETE the marked ones).
fn save_batch(drv: &mut dyn Driver, t: &EditTarget, rs: &ResultSet, edits: &BTreeMap<(usize, usize), Cell>, deleted: &[usize]) -> ExecOutcome {
    let deleted: BTreeSet<usize> = deleted.iter().copied().collect();
    let stmts = t.batch(rs, edits, &deleted, &[]);
    assert!(!stmts.is_empty(), "marks did not turn into statements: {deleted:?}");
    apply_changes(drv, &t.schema, &t.table, &stmts)
}

fn delete(drv: &mut dyn Driver, t: &EditTarget, rs: &ResultSet, rows: &[usize]) -> ExecOutcome {
    save_batch(drv, t, rs, &BTreeMap::new(), rows)
}

/// Table for deletion: rows identical in everything but the key; NULL and the empty string; case.
fn del_table(drv: &mut dyn Driver, srv: Srv, t: &str) {
    let text = if srv == Srv::Pg { "text" } else { "VARCHAR(100)" };
    exec(drv, &format!("CREATE TABLE {t} (id INT PRIMARY KEY, title {text} NOT NULL, note {text}, qty INT)"));
    exec(
        drv,
        &format!(
            "INSERT INTO {t} VALUES (1, 'один', 'n', 1), (2, 'два', 'n', 2), (3, 'три', NULL, 3), (4, 'двойник', 'same', 7), \
             (5, 'двойник', 'same', 7), (6, 'Двойник', 'same', 7), (7, 'семь', NULL, NULL), (8, 'восемь', '', 0)"
        ),
    );
}

/// All rows of the table by key — for the "expected / actual" comparison.
fn all_rows(drv: &mut dyn Driver, t: &str) -> Vec<Vec<Cell>> {
    rows(drv, &format!("SELECT * FROM {t} ORDER BY 1"))
}

/// Rows without those whose first column (the key) is one of `ids`.
fn minus(rows: &[Vec<Cell>], ids: &[&str]) -> Vec<Vec<Cell>> {
    rows.iter().filter(|r| !ids.contains(&r[0].as_deref().unwrap_or(""))).cloned().collect()
}

fn first_col(rows: &[Vec<Cell>]) -> Vec<String> {
    rows.iter().map(|r| r[0].clone().unwrap_or_default()).collect()
}

fn copy_table(drv: &mut dyn Driver, srv: Srv, dst: &str, src: &str) {
    if srv == Srv::Pg {
        exec(drv, &format!("CREATE TABLE {dst} (LIKE {src} INCLUDING ALL)"));
        exec(drv, &format!("INSERT INTO {dst} SELECT * FROM {src}"));
    } else {
        exec(drv, &format!("CREATE TABLE {dst} LIKE {src}"));
        // rows with "zero" dates can only be inserted without strict mode — as in docker/mysql/20-types.sql
        exec(drv, "SET SESSION sql_mode = ''");
        exec(drv, &format!("INSERT INTO {dst} SELECT * FROM {src}"));
        exec(drv, "SET SESSION sql_mode = DEFAULT");
    }
}

#[test]
#[ignore = "needs the servers from docker/"]
fn live_delete_removes_exactly_the_marked_rows() {
    for srv in ALL {
        let Some(mut d) = srv.connect() else { continue };
        let drv = d.as_mut();
        let name = srv.name();
        let sb = Sandbox::new(srv, drv, "del");
        let t = sb.t("t");
        let twin = sb.t("twin");
        del_table(drv, srv, &t);
        del_table(drv, srv, &twin);
        let twin_rows = all_rows(drv, &twin);
        let select = format!("SELECT * FROM {t} ORDER BY id");

        // (a) three rows from the middle: one with NULL and a twin of a neighbouring row in everything but the key
        let before = all_rows(drv, &t);
        let (rs, tg) = load_ok(drv, &select);
        let out = delete(drv, &tg, &rs, &[1, 2, 4]);
        assert!(out.error.is_none(), "{name}: {:?}", out.error);
        assert_eq!(out.sets.len(), 3, "{name}: one statement per row");
        let mut expected = minus(&before, &["2", "3", "5"]);
        assert_eq!(all_rows(drv, &t), expected, "{name}: (a)");

        // (b) one batch edits one row and deletes another; an edit of the marked row is not written
        let (rs, tg) = load_ok(drv, &select);
        assert_eq!(first_col(&rs.rows), ["1", "4", "6", "7", "8"], "{name}");
        let mut edits = BTreeMap::new();
        edits.insert((0, col(&rs, "title")), Some("первая".into()));
        edits.insert((1, col(&rs, "note")), Some("не должна записаться".into()));
        let out = save_batch(drv, &tg, &rs, &edits, &[1]);
        assert!(out.error.is_none(), "{name}: {:?}", out.error);
        expected[0][1] = Some("первая".into());
        expected = minus(&expected, &["4"]);
        assert_eq!(all_rows(drv, &t), expected, "{name}: (b)");

        // (c) subset of columns, filter, reverse order: the row that was shown is deleted, not the position
        let (rs, tg) = load_ok(drv, &format!("SELECT note, id FROM {t} WHERE qty IS NULL OR qty = 0 ORDER BY id DESC"));
        assert_eq!(rs.rows.iter().map(|r| r[1].clone().unwrap()).collect::<Vec<_>>(), ["8", "7"], "{name}");
        let out = delete(drv, &tg, &rs, &[0]);
        assert!(out.error.is_none(), "{name}: {:?}", out.error);
        expected = minus(&expected, &["8"]);
        assert_eq!(all_rows(drv, &t), expected, "{name}: (c) the row with the empty string was deleted, the neighbouring NULL is intact");

        // (d) result page (LIMIT/OFFSET): the row number is within the page
        let (rs, tg) = load_ok(drv, &format!("SELECT * FROM {t} ORDER BY id LIMIT 2 OFFSET 1"));
        assert_eq!(first_col(&rs.rows), ["6", "7"], "{name}");
        let out = delete(drv, &tg, &rs, &[1]);
        assert!(out.error.is_none(), "{name}: {:?}", out.error);
        expected = minus(&expected, &["7"]);
        assert_eq!(all_rows(drv, &t), expected, "{name}: (d)");

        // (e) all rows of the result at once
        let (rs, tg) = load_ok(drv, &select);
        let every: Vec<usize> = (0..rs.rows.len()).collect();
        let out = delete(drv, &tg, &rs, &every);
        assert!(out.error.is_none(), "{name}: {:?}", out.error);
        assert!(all_rows(drv, &t).is_empty(), "{name}: (e)");

        // the neighbouring table with the same data is untouched
        assert_eq!(all_rows(drv, &twin), twin_rows, "{name}: neighbouring table");
        eprintln!("OK   {name}: exactly the marked rows are deleted");
        sb.drop_all(drv);
    }
}

/// Each row in its own batch from the result read once at the start (as in the grid,
/// where rows are marked one by one). WHERE must find exactly this row for any value types,
/// and the remaining rows must stay exactly as they were after every deletion.
fn delete_one_by_one(drv: &mut dyn Driver, srv: Srv, select: &str, schema: &str, table: &str, order: &str) -> Vec<String> {
    let (rs, t) = load_ok(drv, select);
    let orig = snapshot(drv, srv, schema, table, order);
    if orig.len() != rs.rows.len() || orig.is_empty() {
        return vec![format!("the result has {} rows, the table has {}", rs.rows.len(), orig.len())];
    }
    let mut fails = Vec::new();
    let mut left: Vec<usize> = (0..orig.len()).collect();
    for r in 0..rs.rows.len() {
        let out = delete(drv, &t, &rs, &[r]);
        match out.error {
            Some(e) => fails.push(format!("row {r} was not deleted: {}", first_line(&e))),
            None => left.retain(|&i| i != r),
        }
        let expected: Vec<Vec<Cell>> = left.iter().map(|&i| orig[i].clone()).collect();
        let now = snapshot(drv, srv, schema, table, order);
        let d = diff(&expected, &now);
        if !d.is_empty() {
            fails.extend(d.into_iter().map(|d| format!("EXTRA CHANGE after row {r}: {d}")));
            break;
        }
    }
    fails
}

#[test]
#[ignore = "needs the servers from docker/"]
fn live_delete_row_by_row_on_every_type() {
    let mut all_fails = Vec::new();
    for srv in ALL {
        let Some(mut d) = srv.connect() else { continue };
        let drv = d.as_mut();
        let pg = srv == Srv::Pg;
        let sb = Sandbox::new(srv, drv, "delty");
        let edge = if pg { "edge" } else { "rowjoin_edge" };
        let mut check = |drv: &mut dyn Driver, title: &str, table: &str, order: &str| {
            let fails = delete_one_by_one(drv, srv, &format!("SELECT * FROM {} ORDER BY {order}", sb.t(table)), &sb.schema(), &sb.bare(table), order);
            report(&format!("{}: row-by-row deletion, {title}", srv.name()), &fails);
            all_fails.extend(fails.into_iter().map(|f| format!("{}: {title}: {f}", srv.name())));
        };

        copy_table(drv, srv, &sb.t("all_types"), if pg { "types.all_types" } else { "rowjoin_types.all_types" });
        check(drv, "all types", "all_types", "id");
        copy_table(drv, srv, &sb.t("long_values"), &format!("{edge}.long_values"));
        check(drv, "long_values", "long_values", "id");
        copy_table(drv, srv, &sb.t("Mixed Case Table"), &format!("{edge}.{}", ident_for(srv, "Mixed Case Table")));
        check(drv, "Mixed Case Table", "Mixed Case Table", &ident_for(srv, "Id"));

        // rows that are easy to confuse: case, trailing space, '' vs NULL, quotes and backslash
        let text = if pg { "text" } else { "VARCHAR(200)" };
        let values = ["a", "a ", "A", "", "O'Hara \\ \"q\" ; --", "строка1\nстрока2\r\n\tтаб", "👨‍👩‍👧 й\u{0306} \u{200B}", "a\\b\\\\c\\'d"];
        let mut tuples: Vec<String> = values.iter().enumerate().map(|(i, v)| format!("({}, '{}')", i + 1, v.replace('\'', "''"))).collect();
        tuples.push(format!("({}, NULL)", values.len() + 1));
        let modes: &[&str] = if pg { &[""] } else { &["", ",NO_BACKSLASH_ESCAPES,ANSI_QUOTES"] };
        for (i, mode) in modes.iter().enumerate() {
            let table = format!("tricky{i}");
            exec(drv, &format!("CREATE TABLE {} (id INT PRIMARY KEY, s {text})", sb.t(&table)));
            // backslash is literal, as in PostgreSQL
            if !pg {
                exec(drv, "SET SESSION sql_mode = CONCAT(@@sql_mode, ',NO_BACKSLASH_ESCAPES')");
            }
            exec(drv, &format!("INSERT INTO {} VALUES {}", sb.t(&table), tuples.join(", ")));
            if !pg {
                exec(drv, "SET SESSION sql_mode = DEFAULT");
                exec(drv, &format!("SET SESSION sql_mode = CONCAT(@@sql_mode, '{mode}')"));
            }
            check(drv, &format!("lookalike rows{mode}"), &table, "id");
            if !pg {
                exec(drv, "SET SESSION sql_mode = DEFAULT");
            }
        }
        sb.drop_all(drv);
    }
    assert!(all_fails.is_empty(), "\n{}", all_fails.join("\n"));
}

#[test]
#[ignore = "needs the servers from docker/"]
fn live_delete_conflicts_roll_back_whole_batch() {
    for srv in ALL {
        let (Some(mut a), Some(mut b)) = (srv.connect(), srv.connect()) else { continue };
        let (drv, other) = (a.as_mut(), b.as_mut());
        let name = srv.name();
        let sb = Sandbox::new(srv, drv, "delconf");
        let t = sb.t("t");
        let select = format!("SELECT * FROM {t} ORDER BY id");
        let reset = |drv: &mut dyn Driver| {
            exec(drv, &format!("DROP TABLE IF EXISTS {t}"));
            del_table(drv, srv, &t);
        };
        let not_found = |e: &Option<String>| e.as_deref().is_some_and(|e| e.contains("строка не найдена") && e.contains("отменён"));

        // another session changed the marked row after the read — including changes a plain
        // comparison would miss: case (MySQL collation), trailing space (PAD SPACE), NULL ↔ ''.
        // Row 1 in the same batch is unrelated — it must not be deleted either.
        for (set, r, id) in [
            ("title = 'чужая правка'", 1, 2),
            ("title = 'Двойник'", 3, 4),
            ("note = 'same '", 4, 5),
            ("qty = 8", 5, 6),
            ("note = ''", 6, 7),
            ("note = NULL", 7, 8),
            ("id = 20", 1, 2),
        ] {
            reset(drv);
            let (rs, tg) = load_ok(drv, &select);
            exec(other, &format!("UPDATE {t} SET {set} WHERE id = {id}"));
            let changed = all_rows(drv, &t);
            let out = delete(drv, &tg, &rs, &[0, r]);
            assert!(not_found(&out.error), "{name}: {set}: conflict not detected: {:?}", out.error);
            assert_eq!(all_rows(drv, &t), changed, "{name}: {set}: nothing must be deleted");
        }

        // the row was deleted (or its key changed) and another one with the same key was inserted
        for change in [format!("DELETE FROM {t} WHERE id = 3"), format!("UPDATE {t} SET id = 30 WHERE id = 3")] {
            reset(drv);
            let (rs, tg) = load_ok(drv, &select);
            exec(other, &change);
            exec(other, &format!("INSERT INTO {t} VALUES (3, 'новая', NULL, 3)"));
            let changed = all_rows(drv, &t);
            let out = delete(drv, &tg, &rs, &[0, 2]);
            assert!(not_found(&out.error), "{name}: {change}: {:?}", out.error);
            assert_eq!(all_rows(drv, &t), changed, "{name}: {change}");
        }
        // the row was simply deleted
        reset(drv);
        let (rs, tg) = load_ok(drv, &select);
        exec(other, &format!("DELETE FROM {t} WHERE id = 3"));
        let changed = all_rows(drv, &t);
        assert!(not_found(&delete(drv, &tg, &rs, &[2, 3]).error), "{name}: the row was already deleted");
        assert_eq!(all_rows(drv, &t), changed, "{name}");

        // a batch of an edit and a deletion: a deletion conflict rolls back the edit too
        reset(drv);
        let (rs, tg) = load_ok(drv, &select);
        exec(other, &format!("UPDATE {t} SET qty = 99 WHERE id = 8"));
        let changed = all_rows(drv, &t);
        let mut edits = BTreeMap::new();
        edits.insert((0, col(&rs, "title")), Some("правка до конфликта".into()));
        assert!(not_found(&save_batch(drv, &tg, &rs, &edits, &[7]).error), "{name}: edit + deletion");
        assert_eq!(all_rows(drv, &t), changed, "{name}: the edit must roll back");

        // a change to a column not in the selection does not block the deletion: the row is found by key
        // and shown values — the ones the user saw when marking it
        reset(drv);
        let (rs, tg) = load_ok(drv, &format!("SELECT id, title FROM {t} ORDER BY id"));
        exec(other, &format!("UPDATE {t} SET qty = 99 WHERE id = 2"));
        let changed = all_rows(drv, &t);
        let out = delete(drv, &tg, &rs, &[1]);
        assert!(out.error.is_none(), "{name}: {:?}", out.error);
        assert_eq!(all_rows(drv, &t), minus(&changed, &["2"]), "{name}");

        eprintln!("OK   {name}: deletion conflicts roll back the whole batch");
        sb.drop_all(drv);
    }
}

#[test]
#[ignore = "needs the servers from docker/"]
fn live_delete_with_foreign_keys() {
    for srv in ALL {
        let Some(mut d) = srv.connect() else { continue };
        let drv = d.as_mut();
        let name = srv.name();
        let sb = Sandbox::new(srv, drv, "delfk");
        let text = if srv == Srv::Pg { "text" } else { "VARCHAR(100)" };
        let (parent, cascade, setnull, restrict) = (sb.t("parent"), sb.t("kids_cascade"), sb.t("kids_setnull"), sb.t("kids_restrict"));
        exec(drv, &format!("CREATE TABLE {parent} (id INT PRIMARY KEY, name {text} NOT NULL)"));
        for (t, rule) in [(&cascade, "ON DELETE CASCADE"), (&setnull, "ON DELETE SET NULL"), (&restrict, "")] {
            exec(drv, &format!("CREATE TABLE {t} (id INT PRIMARY KEY, parent_id INT, FOREIGN KEY (parent_id) REFERENCES {parent} (id) {rule})"));
        }
        exec(drv, &format!("INSERT INTO {parent} VALUES (1, 'п1'), (2, 'п2'), (3, 'п3'), (4, 'п4')"));
        exec(drv, &format!("INSERT INTO {cascade} VALUES (10, 1), (11, 1), (12, 2), (13, 4)"));
        exec(drv, &format!("INSERT INTO {setnull} VALUES (20, 1), (21, 3)"));
        exec(drv, &format!("INSERT INTO {restrict} VALUES (30, 3)"));
        let pairs = |drv: &mut dyn Driver, t: &str| -> Vec<(String, Option<String>)> {
            rows(drv, &format!("SELECT id, parent_id FROM {t} ORDER BY id")).into_iter().map(|r| (r[0].clone().unwrap(), r[1].clone())).collect()
        };
        let p = |id: &str, parent: Option<&str>| (id.to_string(), parent.map(str::to_string));
        let select = format!("SELECT * FROM {parent} ORDER BY id");

        // (a) the parent has cascade and SET NULL children: cascade children go with it, other children stay intact
        let (rs, tg) = load_ok(drv, &select);
        let out = delete(drv, &tg, &rs, &[0]);
        assert!(out.error.is_none(), "{name}: {:?}", out.error);
        assert_eq!(first_col(&all_rows(drv, &parent)), ["2", "3", "4"], "{name}");
        assert_eq!(pairs(drv, &cascade), [p("12", Some("2")), p("13", Some("4"))], "{name}");
        assert_eq!(pairs(drv, &setnull), [p("20", None), p("21", Some("3"))], "{name}");

        // (b) the second in the batch hits a foreign key without cascade → the whole batch rolls back, including the first one's cascade
        let (rs, tg) = load_ok(drv, &select);
        let out = delete(drv, &tg, &rs, &[0, 1]);
        assert!(out.error.is_some(), "{name}: deleting a parent referenced without cascade must be rejected");
        assert_eq!(first_col(&all_rows(drv, &parent)), ["2", "3", "4"], "{name}");
        assert_eq!(pairs(drv, &cascade), [p("12", Some("2")), p("13", Some("4"))], "{name}: the first one's cascade rolled back");
        assert_eq!(pairs(drv, &restrict), [p("30", Some("3"))], "{name}");

        // (c) the same parents without references succeed
        let out = delete(drv, &tg, &rs, &[0, 2]);
        assert!(out.error.is_none(), "{name}: {:?}", out.error);
        assert_eq!(first_col(&all_rows(drv, &parent)), ["3"], "{name}");
        assert!(pairs(drv, &cascade).is_empty(), "{name}");
        assert_eq!(pairs(drv, &setnull), [p("20", None), p("21", Some("3"))], "{name}");

        // (d) self-reference with SET NULL: a manager and a subordinate in one batch. Deleting the manager
        // nulls the subordinate's manager_id — its row is no longer the one in the grid, and the batch is
        // cancelled as a whole (nothing deleted). Done one by one, they are deleted.
        let emp = sb.t("emp");
        exec(
            drv,
            &format!(
                "CREATE TABLE {emp} (id INT PRIMARY KEY, name {text}, manager_id INT, FOREIGN KEY (manager_id) REFERENCES {emp} (id) ON DELETE SET NULL)"
            ),
        );
        exec(drv, &format!("INSERT INTO {emp} VALUES (1, 'начальник', NULL), (2, 'подчинённый', 1), (3, 'другой', 1)"));
        let before = all_rows(drv, &emp);
        let (rs, tg) = load_ok(drv, &format!("SELECT * FROM {emp} ORDER BY id"));
        let out = delete(drv, &tg, &rs, &[0, 1]);
        assert!(out.error.as_deref().is_some_and(|e| e.contains("строка не найдена")), "{name}: {:?}", out.error);
        assert_eq!(all_rows(drv, &emp), before, "{name}: nothing deleted");
        assert!(delete(drv, &tg, &rs, &[1]).error.is_none(), "{name}");
        let (rs, tg) = load_ok(drv, &format!("SELECT * FROM {emp} ORDER BY id"));
        assert!(delete(drv, &tg, &rs, &[0]).error.is_none(), "{name}");
        assert_eq!(all_rows(drv, &emp), [vec![Some("3".into()), Some("другой".into()), None]], "{name}");

        eprintln!("OK   {name}: foreign keys (CASCADE, SET NULL, RESTRICT, self-referencing)");
        sb.drop_all(drv);
    }
}

#[test]
#[ignore = "needs the servers from docker/"]
fn live_delete_inside_user_transaction() {
    for srv in ALL {
        let (Some(mut a), Some(mut b)) = (srv.connect(), srv.connect()) else { continue };
        let (drv, other) = (a.as_mut(), b.as_mut());
        let name = srv.name();
        let sb = Sandbox::new(srv, drv, "deltx");
        let t = sb.t("t");
        del_table(drv, srv, &t);
        let select = format!("SELECT * FROM {t} ORDER BY id");
        let count = |d: &mut dyn Driver| one(d, &format!("SELECT COUNT(*) FROM {t}")).unwrap();

        // open transaction: the deletion is visible only inside it, the user's ROLLBACK brings the rows back
        assert!(run_script(drv, &["BEGIN".into()], 0).error.is_none());
        let (rs, tg) = load_ok(drv, &select);
        let out = delete(drv, &tg, &rs, &[0, 1]);
        assert!(out.error.is_none() && out.note.is_some(), "{name}: {out:?}");
        assert!(drv.in_transaction().unwrap(), "{name}: the user's transaction must stay open");
        assert_eq!((count(drv), count(other)), ("6".to_string(), "8".to_string()), "{name}");
        assert!(run_script(drv, &["ROLLBACK".into()], 0).error.is_none());
        assert_eq!(count(drv), "8", "{name}: the user's ROLLBACK brings the deleted rows back");

        // the user's COMMIT persists
        assert!(run_script(drv, &["BEGIN".into()], 0).error.is_none());
        let (rs, tg) = load_ok(drv, &select);
        assert!(delete(drv, &tg, &rs, &[0]).error.is_none(), "{name}");
        assert!(run_script(drv, &["COMMIT".into()], 0).error.is_none());
        assert_eq!(count(other), "7", "{name}");

        // conflict inside the user's transaction: rollback to the savepoint, their changes intact
        assert!(run_script(drv, &["BEGIN".into()], 0).error.is_none());
        let (rs, tg) = load_ok(drv, &select);
        exec(drv, &format!("UPDATE {t} SET note = 'польз.' WHERE id = 3"));
        let out = delete(drv, &tg, &rs, &[0, 1]);
        assert!(out.error.is_some(), "{name}: row 3 changed after the read");
        assert!(drv.in_transaction().unwrap(), "{name}: after rollback to the savepoint the transaction is open");
        assert_eq!(count(drv), "7", "{name}: the first row of the batch was not deleted");
        assert_eq!(one(drv, &format!("SELECT note FROM {t} WHERE id = 3")).as_deref(), Some("польз."), "{name}");
        assert!(run_script(drv, &["ROLLBACK".into()], 0).error.is_none());

        eprintln!("OK   {name}: deletion inside a user transaction");
        sb.drop_all(drv);
    }
}

#[test]
#[ignore = "needs the servers from docker/"]
fn live_delete_refused_by_triggers_and_engines() {
    for srv in ALL {
        let Some(mut d) = srv.connect() else { continue };
        let drv = d.as_mut();
        let name = srv.name();
        let pg = srv == Srv::Pg;
        let sb = Sandbox::new(srv, drv, "delref");

        // the trigger forbids deleting a locked row: the three-row batch rolls back as a whole
        let locked = sb.t("locked_rows");
        if pg {
            exec(drv, &format!("CREATE TABLE {locked} (LIKE edge.locked_rows INCLUDING ALL)"));
            exec(drv, &format!("CREATE TRIGGER it_guard BEFORE UPDATE OR DELETE ON {locked} FOR EACH ROW EXECUTE FUNCTION edge.reject_locked()"));
        } else {
            exec(drv, &format!("CREATE TABLE {locked} LIKE rowjoin_edge.locked_rows"));
            exec_trigger(
                srv,
                drv,
                &format!(
                    "CREATE TRIGGER {} BEFORE DELETE ON {locked} FOR EACH ROW BEGIN IF OLD.locked THEN \
                     SIGNAL SQLSTATE '45000' SET MESSAGE_TEXT = 'Строка заблокирована: снимите флаг locked'; END IF; END",
                    sb.bare("guard")
                ),
            );
        }
        exec(drv, &format!("INSERT INTO {locked} SELECT * FROM {}.locked_rows", if pg { "edge" } else { "rowjoin_edge" }));
        let before = all_rows(drv, &locked);
        let (rs, tg) = load_ok(drv, &format!("SELECT * FROM {locked} ORDER BY id"));
        let out = delete(drv, &tg, &rs, &[0, 1, 2]);
        assert!(out.error.as_deref().is_some_and(|e| e.contains("аблокирована")), "{name}: {:?}", out.error);
        assert_eq!(all_rows(drv, &locked), before, "{name}: rollback");
        assert!(delete(drv, &tg, &rs, &[0, 2]).error.is_none(), "{name}");
        assert_eq!(first_col(&all_rows(drv, &locked)), ["2"], "{name}");

        if pg {
            // a BEFORE DELETE trigger returning NULL silently skips the row — that is not "deleted"
            let t = sb.t("skip");
            exec(drv, &format!("CREATE TABLE {t} (id int PRIMARY KEY, v text)"));
            exec(drv, &format!("INSERT INTO {t} VALUES (1, 'a'), (2, 'b'), (3, 'c')"));
            exec(
                drv,
                "CREATE FUNCTION it_delref.skip_two() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF OLD.id = 2 THEN RETURN NULL; END IF; RETURN OLD; END $$",
            );
            exec(drv, &format!("CREATE TRIGGER it_skip BEFORE DELETE ON {t} FOR EACH ROW EXECUTE FUNCTION it_delref.skip_two()"));
            let (rs, tg) = load_ok(drv, &format!("SELECT * FROM {t} ORDER BY id"));
            let out = delete(drv, &tg, &rs, &[0, 1]);
            assert!(out.error.as_deref().is_some_and(|e| e.contains("строка не найдена")), "PG: {:?}", out.error);
            assert_eq!(first_col(&all_rows(drv, &t)), ["1", "2", "3"], "PG: the deletion of the first row rolled back");
            // DO INSTEAD rule ("soft delete"): the server reports DELETE 0 — the batch is cancelled
            exec(drv, &format!("ALTER TABLE {t} ADD COLUMN gone boolean NOT NULL DEFAULT false"));
            exec(drv, &format!("DROP TRIGGER it_skip ON {t}"));
            exec(drv, &format!("CREATE RULE it_soft AS ON DELETE TO {t} DO INSTEAD UPDATE {t} SET gone = true WHERE id = OLD.id"));
            let (rs, tg) = load_ok(drv, &format!("SELECT * FROM {t} ORDER BY id"));
            let out = delete(drv, &tg, &rs, &[2]);
            assert!(out.error.is_some(), "PG: DO INSTEAD: {:?}", out.error);
            assert_eq!(one(drv, &format!("SELECT count(*) FROM {t} WHERE NOT gone")).as_deref(), Some("3"), "PG: the rule rolled back");
        } else {
            // MyISAM without transactions: the deletion is rejected by the table check, rows stay
            let t = sb.t("myisam");
            exec(drv, &format!("CREATE TABLE {t} (id INT PRIMARY KEY, title VARCHAR(100) NOT NULL) ENGINE=MyISAM"));
            exec(drv, &format!("INSERT INTO {t} VALUES (1, 'a'), (2, 'b')"));
            let (rs, tg) = load_ok(drv, &format!("SELECT * FROM {t} ORDER BY id"));
            assert!(delete(drv, &tg, &rs, &[0]).error.is_some(), "{name}: MyISAM must be rejected");
            assert_eq!(first_col(&all_rows(drv, &t)), ["1", "2"], "{name}");
        }

        eprintln!("OK   {name}: refusals by triggers, rules and engines");
        sb.drop_all(drv);
    }
}

#[test]
#[ignore = "needs the servers from docker/"]
fn live_delete_odd_names_composite_uuid_and_partitions() {
    for srv in ALL {
        let Some(mut d) = srv.connect() else { continue };
        let drv = d.as_mut();
        let name = srv.name();
        let pg = srv == Srv::Pg;
        let sb = Sandbox::new(srv, drv, "deln");
        let q = |s: &str| ident_for(srv, s);
        let text = if pg { "text" } else { "varchar(100)" };

        // Cyrillic, spaces, reserved words, quotes in names; rows 1 and 2 are identical in everything but the key
        let t = sb.t("Сотрудники \"и\" `всё`");
        exec(
            drv,
            &format!(
                "CREATE TABLE {t} ({} int PRIMARY KEY, {} {text}, {} {text}, {} {text})",
                q("ид"),
                q("Имя и \"фамилия\""),
                q("select"),
                q("back`tick")
            ),
        );
        exec(drv, &format!("INSERT INTO {t} VALUES (1, 'a', 'b', 'c'), (2, 'a', 'b', 'c'), (3, 'g', 'h', 'i')"));
        let (rs, tg) = load_ok(drv, &format!("SELECT * FROM {t} ORDER BY {}", q("ид")));
        assert!(delete(drv, &tg, &rs, &[1]).error.is_none(), "{name}");
        assert_eq!(first_col(&all_rows(drv, &t)), ["1", "3"], "{name}: names");

        // composite key, columns in a different order: (1, y) and (2, x) are deleted, not (1, x) or (2, y)
        let t = sb.t("comp");
        exec(drv, &format!("CREATE TABLE {t} (a int, b {text}, v {text}, PRIMARY KEY (a, b))"));
        exec(drv, &format!("INSERT INTO {t} VALUES (1, 'x', 'p'), (1, 'y', 'q'), (2, 'x', 'q'), (2, 'y', 'q')"));
        let (rs, tg) = load_ok(drv, &format!("SELECT v, b, a FROM {t} ORDER BY a, b"));
        assert_eq!(tg.key.len(), 2, "{name}");
        assert!(delete(drv, &tg, &rs, &[1, 2]).error.is_none(), "{name}");
        assert_eq!(
            rows(drv, &format!("SELECT a, b FROM {t} ORDER BY a, b")),
            [vec![Some("1".into()), Some("x".into())], vec![Some("2".into()), Some("y".into())]],
            "{name}: composite key"
        );

        // UUID in the key
        let t = sb.t("uuid");
        exec(drv, &format!("CREATE TABLE {t} (id {} PRIMARY KEY, v {text})", if pg { "uuid" } else { "char(36)" }));
        exec(
            drv,
            &format!(
                "INSERT INTO {t} VALUES ('a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11', 'x'), ('b0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11', 'x'), \
                 ('c0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11', 'x')"
            ),
        );
        let (rs, tg) = load_ok(drv, &format!("SELECT * FROM {t} ORDER BY id"));
        assert!(delete(drv, &tg, &rs, &[1]).error.is_none(), "{name}");
        assert_eq!(
            first_col(&rows(drv, &format!("SELECT id FROM {t} ORDER BY id"))),
            ["a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11", "c0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11"],
            "{name}: UUID"
        );

        // partitioned table: one row from each partition in one batch
        let t = sb.t("parts");
        if pg {
            exec(drv, &format!("CREATE TABLE {t} (id int, logdate date, sensor text, PRIMARY KEY (id, logdate)) PARTITION BY RANGE (logdate)"));
            exec(drv, &format!("CREATE TABLE it_deln.parts_h1 PARTITION OF {t} FOR VALUES FROM ('2025-01-01') TO ('2025-07-01')"));
            exec(drv, &format!("CREATE TABLE it_deln.parts_h2 PARTITION OF {t} FOR VALUES FROM ('2025-07-01') TO ('2026-01-01')"));
        } else {
            exec(
                drv,
                &format!(
                    "CREATE TABLE {t} (id int, logdate date, sensor varchar(10), PRIMARY KEY (id, logdate)) \
                     PARTITION BY RANGE COLUMNS (logdate) (PARTITION h1 VALUES LESS THAN ('2025-07-01'), PARTITION h2 VALUES LESS THAN (MAXVALUE))"
                ),
            );
        }
        exec(drv, &format!("INSERT INTO {t} VALUES (1, '2025-02-01', 'a'), (2, '2025-03-01', 'b'), (3, '2025-08-01', 'c'), (4, '2025-09-01', 'd')"));
        let (rs, tg) = load_ok(drv, &format!("SELECT * FROM {t} ORDER BY id"));
        assert!(delete(drv, &tg, &rs, &[1, 2]).error.is_none(), "{name}");
        assert_eq!(first_col(&rows(drv, &format!("SELECT id FROM {t} ORDER BY id"))), ["1", "4"], "{name}: partitions");

        eprintln!("OK   {name}: deletion — names, composite and UUID keys, partitions");
        sb.drop_all(drv);
    }
}

/// Connection settings for server `srv` (as in `Srv::connect_as`).
fn live_cfg(srv: Srv) -> ConnectionConfig {
    let (driver, port, db) = match srv {
        Srv::Pg => (DriverKind::Postgres, 5432, "rowjoin_test"),
        Srv::My84 => (DriverKind::MySql, 3309, "rowjoin_edge"),
        Srv::Maria => (DriverKind::MySql, 3307, "rowjoin_edge"),
        Srv::My57 => (DriverKind::MySql, 3308, "rowjoin_edge"),
    };
    let mut cfg = ConnectionConfig::new(1, driver);
    cfg.host = "127.0.0.1".into();
    cfg.port = port;
    cfg.user = "rowjoin".into();
    cfg.database = db.into();
    cfg.ssl = SslMode::Disable;
    cfg
}

/// Through an SSH tunnel (an in-process test SSH server) to the docker servers. Each session applies
/// the time zone, the startup script and read-only mode; two sessions (like consoles with their own
/// session) go through one tunnel.
#[test]
#[ignore = "needs the servers from docker/"]
fn live_ssh_tunnel_and_session_options() {
    use crate::config::SshTunnel;
    use crate::db::ssh::tests as ssh_test;
    let ssh_port = ssh_test::start_server(42);
    let mut fails = Vec::new();
    for srv in ALL {
        let Some(mut admin) = srv.connect() else { continue };
        let pg = srv == Srv::Pg;
        let probe = "it_ssh_probe";
        let _ = admin.execute(&format!("DROP TABLE IF EXISTS {probe}"), 0, 0);
        exec(admin.as_mut(), &format!("CREATE TABLE {probe} (id int)"));

        let mut cfg = live_cfg(srv);
        cfg.ssh = SshTunnel { enabled: true, config: Some(1), local_port: 0 };
        cfg.options.read_only = true;
        // MySQL understands time zone names only if their tables are loaded on the server
        cfg.options.time_zone = if pg { "Europe/Moscow".into() } else { "+03:00".into() };
        cfg.options.startup_script = if pg { "SET application_name = 'rowjoin-live';".into() } else { "SET @rowjoin_live = 42;".into() };
        let mut spec = ConnectSpec::new(cfg, "rowjoin".into());
        spec.ssh = Some(ssh_test::ssh_config(ssh_port));
        spec.ssh_secret = Some(ssh_test::PASSWORD.into());
        let sessions = (open_session(&spec), open_session(&spec));
        let (mut a, mut b) = match sessions {
            (Ok(a), Ok(b)) => (a, b),
            (Err(e), _) | (_, Err(e)) => {
                fails.push(format!("{}: failed to connect through the tunnel: {e}", srv.name()));
                continue;
            }
        };
        let (tz, script) = if pg {
            ("SELECT current_setting('TimeZone')", "SELECT current_setting('application_name')")
        } else {
            ("SELECT @@session.time_zone", "SELECT @rowjoin_live")
        };
        let want_tz = if pg { "Europe/Moscow" } else { "+03:00" };
        for (n, s) in [("A", &mut a), ("B", &mut b)] {
            let drv = s.drv.as_mut();
            if one(drv, tz).as_deref() != Some(want_tz) {
                fails.push(format!("{} {n}: time zone {:?}", srv.name(), one(drv, tz)));
            }
            if one(drv, script).as_deref() != Some(if pg { "rowjoin-live" } else { "42" }) {
                fails.push(format!("{} {n}: startup script was not executed", srv.name()));
            }
            if drv.execute(&format!("INSERT INTO {probe} VALUES (1)"), 0, 0).is_ok() {
                fails.push(format!("{} {n}: write succeeded in read-only mode", srv.name()));
            }
            let _ = drv.execute("ROLLBACK", 0, 0);
        }
        // manual transactions: BEGIN before the console query, the transaction state is visible
        let mut rw = live_cfg(srv);
        rw.ssh = SshTunnel { enabled: true, config: Some(1), local_port: 0 };
        let mut spec = ConnectSpec::new(rw, "rowjoin".into());
        spec.ssh = Some(ssh_test::ssh_config(ssh_port));
        spec.ssh_secret = Some(ssh_test::PASSWORD.into());
        match open_session(&spec) {
            Ok(mut s) => {
                let out = run_script_tx(s.drv.as_mut(), &[format!("INSERT INTO {probe} VALUES (2)")], 0, true);
                if out.error.is_some() || !s.drv.in_transaction().unwrap_or(false) {
                    fails.push(format!("{}: manual transaction did not open: {:?}", srv.name(), out.error));
                }
                // another session does not see the uncommitted row
                if one(admin.as_mut(), &format!("SELECT count(*) FROM {probe}")).as_deref() != Some("0") {
                    fails.push(format!("{}: row is visible before commit", srv.name()));
                }
                let _ = s.drv.execute("ROLLBACK", 0, 0);
            }
            Err(e) => fails.push(format!("{}: {e}", srv.name())),
        }
        drop((a, b));
        exec(admin.as_mut(), &format!("DROP TABLE {probe}"));
        eprintln!("OK   {}: SSH tunnel, session options", srv.name());
    }
    report("SSH tunnel and session options", &fails);
}

// ───────────────────────────── 8. Edge cases: values, keys, sessions, races ─────────────────────────────

/// Strings that break naive escaping: quotes and backslashes in any combination,
/// "injections", comments and $$ strings, newlines, control and invisible characters, quote lookalikes,
/// composite emoji, RTL, the words NULL/DEFAULT.
const NASTY: &[&str] = &[
    "",
    " ",
    "  пробелы по краям  ",
    "'",
    "''",
    "'''",
    "\\",
    "\\\\",
    "\\'",
    "'\\",
    "конец\\",
    "\\x41\\0\\n\\t\\Z\\%\\_\\b",
    "'; DROP TABLE canary; --",
    "\\'; DROP TABLE canary; --",
    "' OR '1'='1",
    "x' WHERE 1=1; DELETE FROM canary; --",
    "$$",
    "$$; DELETE FROM canary; $$",
    "$a$ ' $a$",
    "*/ DELETE FROM canary; /*",
    "/* ' */",
    "-- '",
    "--'",
    "# '\n; DELETE FROM canary; #",
    ";",
    "\"",
    "\"\"; DROP TABLE canary; --",
    "`",
    "a`b\"c'd\\e",
    "строка 1\nстрока 2",
    "crlf\r\nend\r",
    "\tтаб",
    "\u{1b}[31mкрасный\u{1b}[0m",
    "\u{7f}\u{1}\u{1f}",
    "’ ʼ ‘ “ ” ‛ ′ ″ ＇ ＂",
    "\u{FEFF}bom",
    "a\u{200B}b\u{200D}c\u{2060}",
    "\u{202E}gnp.exe",
    "e\u{301}",
    "👨\u{200D}👩\u{200D}👧\u{200D}👦 🏳\u{FE0F}\u{200D}🌈",
    "𝕳𝖊𝖑𝖑𝖔 𝟘𝟙",
    "привет, «мир» — ёЁ",
    "中文 日本語 한국어 العربية עברית",
    "café naïve ½ € £ ©",
    "%_",
    "?",
    "$1 :name @var {fn now()}",
    "N'x' X'41' _utf8mb4 X'41' E'\\\\' U&'\\0041'",
    "NULL",
    "null",
    "DEFAULT",
];

/// Values to write through the grid: nasty strings, long repetitions of quotes and backslashes, NUL.
fn nasty_values() -> Vec<String> {
    let mut v: Vec<String> = NASTY.iter().map(|s| s.to_string()).collect();
    v.extend(["'".repeat(3000), "\\".repeat(3000), "'\\".repeat(2000), format!("{}'", "я".repeat(5000)), "a\u{0}b".to_string()]);
    v
}

fn hex(s: &str) -> String {
    s.bytes().map(|b| format!("{b:02X}")).collect()
}

/// Values of column `v` byte by byte (hex) by key — so the check does not depend on the session encoding.
fn hex_by_id(drv: &mut dyn Driver, srv: Srv, t: &str) -> BTreeMap<String, String> {
    let q = match srv {
        Srv::Pg => format!("SELECT id::text, upper(encode(convert_to(v, 'UTF8'), 'hex')) FROM {t}"),
        _ => format!("SELECT id, HEX(v) FROM {t}"),
    };
    rows(drv, &q).into_iter().map(|r| (r[0].clone().unwrap(), r[1].clone().unwrap_or_else(|| "NULL".into()))).collect()
}

fn check_hex(fails: &mut Vec<String>, label: &str, stage: &str, got: &BTreeMap<String, String>, want: &BTreeMap<String, String>, values: &[String]) {
    if got.len() != want.len() {
        fails.push(format!("{label}, {stage}: {} rows instead of {}", got.len(), want.len()));
    }
    for (id, w) in want {
        if got.get(id) != Some(w) {
            let v = id.parse::<usize>().ok().and_then(|i| values.get(i.wrapping_sub(1))).map(|s| short(&format!("{s:?}"))).unwrap_or_default();
            let g = got.get(id).map(|s| short(s)).unwrap_or_else(|| "no such row".into());
            fails.push(format!("{label}, {stage}: id {id}, value {v}: in the database {g}, expected {}", short(w)));
        }
    }
}

/// Any value is written to the database byte for byte — or not written at all. Under any session settings:
/// standard_conforming_strings, client encoding, NO_BACKSLASH_ESCAPES, ANSI, non-strict mode, SET NAMES.
/// Each value goes through three steps: writing over a simple one, editing over it (it is old — in WHERE)
/// and deleting the row. Next to it is a canary table that "injections" from the values try to delete.
#[test]
#[ignore = "needs the servers from docker/"]
fn live_nasty_text_is_written_exactly_or_refused_in_every_session_mode() {
    let values = nasty_values();
    let mut fails = Vec::new();
    for srv in ALL {
        let Some(mut d) = srv.connect() else { continue };
        let drv = d.as_mut();
        let sb = Sandbox::new(srv, drv, "nasty");
        let (t, canary) = (sb.t("t"), sb.t("canary"));
        let text = if srv == Srv::Pg { "text" } else { "LONGTEXT" };
        exec(drv, &format!("CREATE TABLE {canary} (id INT PRIMARY KEY, v VARCHAR(20))"));
        exec(drv, &format!("INSERT INTO {canary} VALUES (1, 'жив')"));
        let (modes, reset): (&[&str], &[&str]) = match srv {
            Srv::Pg => (
                &["", "SET standard_conforming_strings = off", "SET client_encoding = 'WIN1251'"],
                &["RESET standard_conforming_strings", "RESET client_encoding"],
            ),
            _ => (
                &[
                    "",
                    "SET SESSION sql_mode = CONCAT(@@sql_mode, ',NO_BACKSLASH_ESCAPES')",
                    "SET SESSION sql_mode = 'ANSI'",
                    "SET SESSION sql_mode = ''",
                    "SET NAMES latin1",
                    "SET NAMES cp1251",
                    "SET NAMES utf8",
                ],
                &["SET SESSION sql_mode = DEFAULT", "SET NAMES utf8mb4"],
            ),
        };
        for mode in modes {
            let label = format!("{} [{}]", srv.name(), if mode.is_empty() { "default" } else { mode });
            let mut refused = 0;
            exec(drv, &format!("DROP TABLE IF EXISTS {t}"));
            exec(drv, &format!("CREATE TABLE {t} (id INT PRIMARY KEY, v {text})"));
            let seed: Vec<String> = (1..=values.len()).map(|i| format!("({i}, 'seed')")).collect();
            exec(drv, &format!("INSERT INTO {t} VALUES {}", seed.join(", ")));
            if !mode.is_empty() {
                exec(drv, mode);
            }
            // client encoding is not UTF-8: the grid cannot read such values — only writing is checked
            let readable = !mode.contains("client_encoding");
            let select = format!("SELECT * FROM {t} ORDER BY id");
            let mut expect: BTreeMap<String, String> = (1..=values.len()).map(|i| (i.to_string(), hex("seed"))).collect();

            // 1. write over a simple value
            let (rs, tg) = load_ok(drv, &select);
            let vc = col(&rs, "v");
            for (r, v) in values.iter().enumerate() {
                let mut edits = BTreeMap::new();
                edits.insert((r, vc), Some(v.clone()));
                match save(drv, &tg, &rs, &edits).error {
                    None => {
                        expect.insert((r + 1).to_string(), hex(v));
                    }
                    Some(_) => refused += 1,
                }
            }
            check_hex(&mut fails, &label, "write", &hex_by_id(drv, srv, &t), &expect, &values);

            if readable {
                // 2. the value is now old — it is in WHERE; the edit finds exactly this row
                let (rs, tg) = load_ok(drv, &select);
                for r in 0..rs.rows.len() {
                    let id = rs.rows[r][0].clone().unwrap();
                    let new = format!("{}✓", values[r]);
                    let mut edits = BTreeMap::new();
                    edits.insert((r, vc), Some(new.clone()));
                    match save(drv, &tg, &rs, &edits).error {
                        None => {
                            expect.insert(id, hex(&new));
                        }
                        Some(_) => refused += 1,
                    }
                }
                check_hex(&mut fails, &label, "edit on top", &hex_by_id(drv, srv, &t), &expect, &values);

                // 3. delete every second row one by one: exactly that row disappears
                let (rs, tg) = load_ok(drv, &select);
                for r in (0..rs.rows.len()).step_by(2) {
                    let id = rs.rows[r][0].clone().unwrap();
                    match delete(drv, &tg, &rs, &[r]).error {
                        None => {
                            expect.remove(&id);
                        }
                        Some(_) => refused += 1,
                    }
                }
                check_hex(&mut fails, &label, "deletion", &hex_by_id(drv, srv, &t), &expect, &values);
            }
            for q in reset {
                exec(drv, q);
            }
            if one(drv, &format!("SELECT v FROM {canary} WHERE id = 1")).as_deref() != Some("жив") {
                fails.push(format!("{label}: CANARY DAMAGED"));
            }
            eprintln!("     {label}: refused {refused}");
        }
        eprintln!("OK   {}: nasty values", srv.name());
        sb.drop_all(drv);
    }
    report("nasty values in every session mode", &fails);
    assert!(fails.is_empty(), "\n{}", fails.join("\n"));
}

/// Keys that look the same or almost the same in the grid: case, spaces and tabs, NFC/NFD, invisible
/// characters, Cyrillic instead of Latin, ß/ss, İ. Edit and delete touch exactly the row that is shown.
#[test]
#[ignore = "needs the servers from docker/"]
fn live_lookalike_keys_hit_exactly_one_row() {
    let keys = ["a", "A", "a ", " a", "а", "a\u{200B}", "\u{FEFF}a", "é", "e\u{301}", "ß", "ss", "İ", "i\u{307}", "a\t", "a\u{a0}"];
    for srv in ALL {
        let Some(mut d) = srv.connect() else { continue };
        let drv = d.as_mut();
        let dialect = drv.dialect();
        let name = srv.name();
        let sb = Sandbox::new(srv, drv, "look");
        let t = sb.t("t");
        let ty = if srv == Srv::Pg { "text" } else { "VARCHAR(20) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin" };
        exec(drv, &format!("CREATE TABLE {t} (k {ty} PRIMARY KEY, n INT NOT NULL)"));
        let mut present = Vec::new();
        for (i, k) in keys.iter().enumerate() {
            // utf8mb4_bin in MySQL pads with spaces when comparing: "a" and "a " are one key there
            let lit = edit::literal(dialect, &ValueKind::Text, &Some(k.to_string()));
            if drv.execute(&format!("INSERT INTO {t} VALUES ({lit}, {i})"), 0, usize::MAX).is_ok() {
                present.push((*k, i));
            }
        }
        let by_key = |d: &mut dyn Driver| -> BTreeMap<String, String> {
            let q = match srv {
                Srv::Pg => format!("SELECT upper(encode(convert_to(k, 'UTF8'), 'hex')), n::text FROM {t}"),
                _ => format!("SELECT HEX(k), n FROM {t}"),
            };
            rows(d, &q).into_iter().map(|r| (r[0].clone().unwrap(), r[1].clone().unwrap())).collect()
        };
        let select = format!("SELECT * FROM {t} ORDER BY n");
        for &(k, i) in &present {
            let mut want = by_key(drv);
            let (rs, tg) = load_ok(drv, &select);
            let r = rs.rows.iter().position(|row| row[1].as_deref() == Some(i.to_string().as_str())).unwrap();
            assert_eq!(rs.rows[r][0].as_deref(), Some(k), "{name}: the grid showed a different key");
            let mut edits = BTreeMap::new();
            edits.insert((r, col(&rs, "n")), Some((100 + i).to_string()));
            let out = save(drv, &tg, &rs, &edits);
            assert!(out.error.is_none(), "{name}: {k:?}: {:?}", out.error);
            want.insert(hex(k), (100 + i).to_string());
            assert_eq!(by_key(drv), want, "{name}: editing key {k:?} touched another row");
        }
        for &(k, i) in &present {
            let mut want = by_key(drv);
            let (rs, tg) = load_ok(drv, &select);
            let r = rs.rows.iter().position(|row| row[1].as_deref() == Some((100 + i).to_string().as_str())).unwrap();
            let out = delete(drv, &tg, &rs, &[r]);
            assert!(out.error.is_none(), "{name}: {k:?}: {:?}", out.error);
            want.remove(&hex(k));
            assert_eq!(by_key(drv), want, "{name}: deleting key {k:?} touched another row");
        }
        eprintln!("OK   {name}: lookalike keys ({} of {} coexist in one table)", present.len(), keys.len());
        sb.drop_all(drv);
    }
}

/// Key shuffles in one batch: swap, chain, a key into the value of a deleted row, composite key.
/// The batch either succeeds as a whole or not at all — no partial edits remain.
#[test]
#[ignore = "needs the servers from docker/"]
fn live_key_shuffles_in_one_batch_never_half_apply() {
    for srv in ALL {
        let Some(mut d) = srv.connect() else { continue };
        let drv = d.as_mut();
        let name = srv.name();
        let sb = Sandbox::new(srv, drv, "shuf");
        let t = sb.t("t");
        simple_table(drv, srv, &t);
        let select = format!("SELECT * FROM {t} ORDER BY id");
        let state = |d: &mut dyn Driver| rows(d, &format!("SELECT id, title FROM {t} ORDER BY id"));
        let pair = |id: &str, title: &str| vec![Some(id.to_string()), Some(title.to_string())];
        let ids = |e: &[(usize, &str)], c: usize| e.iter().map(|&(r, v)| ((r, c), Some(v.to_string()))).collect::<BTreeMap<_, _>>();

        // (a) swap 1 ↔ 2 without a temporary value: the first UPDATE hits an existing key
        let initial = state(drv);
        let (rs, tg) = load_ok(drv, &select);
        let idc = col(&rs, "id");
        assert!(save(drv, &tg, &rs, &ids(&[(0, "2"), (1, "1")], idc)).error.is_some(), "{name}");
        assert_eq!(state(drv), initial, "{name}: (a)");

        // (b) shift as a chain in grid row order: 1 → 10, then 2 → 1
        let out = save(drv, &tg, &rs, &ids(&[(0, "10"), (1, "1")], idc));
        assert!(out.error.is_none(), "{name}: {:?}", out.error);
        assert_eq!(state(drv), vec![pair("1", "два"), pair("3", "три"), pair("10", "один")], "{name}: (b)");

        // (c) the same chain in reverse: row 0 (id 1) → 3, taken by row 1 — both edits roll back
        let (rs, tg) = load_ok(drv, &select);
        let before = state(drv);
        let mut edits = ids(&[(0, "3"), (1, "30")], idc);
        edits.insert((2, col(&rs, "title")), Some("не должна записаться".into()));
        assert!(save(drv, &tg, &rs, &edits).error.is_some(), "{name}");
        assert_eq!(state(drv), before, "{name}: (c)");

        // (d) a row key into the key of a row marked for deletion in the same batch: UPDATE runs before DELETE
        assert!(save_batch(drv, &tg, &rs, &ids(&[(0, "3")], idc), &[1]).error.is_some(), "{name}");
        assert_eq!(state(drv), before, "{name}: (d) — no deletion either");

        // (e) composite key: one part yields someone else's full key — rejected; both parts into a free one — succeeds
        let c = sb.t("comp");
        exec(drv, &format!("CREATE TABLE {c} (a INT, b INT, v VARCHAR(10), PRIMARY KEY (a, b))"));
        exec(drv, &format!("INSERT INTO {c} VALUES (1, 1, 'x'), (1, 2, 'y'), (2, 1, 'z')"));
        let comp = |d: &mut dyn Driver| rows(d, &format!("SELECT a, b, v FROM {c} ORDER BY a, b"));
        let start = comp(drv);
        let (rs, tg) = load_ok(drv, &format!("SELECT * FROM {c} ORDER BY a, b"));
        let mut edits = BTreeMap::new();
        edits.insert((2, col(&rs, "v")), Some("до ошибки".into()));
        edits.insert((0, col(&rs, "b")), Some("2".into()));
        assert!(save(drv, &tg, &rs, &edits).error.is_some(), "{name}");
        assert_eq!(comp(drv), start, "{name}: (e)");
        let mut edits = BTreeMap::new();
        edits.insert((0, col(&rs, "a")), Some("2".into()));
        edits.insert((0, col(&rs, "b")), Some("2".into()));
        assert!(save(drv, &tg, &rs, &edits).error.is_none(), "{name}");
        let s = |a: &str, b: &str, v: &str| vec![Some(a.to_string()), Some(b.to_string()), Some(v.to_string())];
        assert_eq!(comp(drv), vec![s("1", "2", "y"), s("2", "1", "z"), s("2", "2", "x")], "{name}: (e)");

        eprintln!("OK   {name}: key shuffles");
        sb.drop_all(drv);
    }
}

/// Editing a parent key and references: ON UPDATE cascade moves children, RESTRICT and a missing parent
/// roll back the whole batch, a self-cascade — all or nothing.
#[test]
#[ignore = "needs the servers from docker/"]
fn live_update_with_foreign_keys() {
    for srv in ALL {
        let Some(mut d) = srv.connect() else { continue };
        let drv = d.as_mut();
        let name = srv.name();
        let sb = Sandbox::new(srv, drv, "fku");
        let (p, cc, cr, emp) = (sb.t("parent"), sb.t("child_cascade"), sb.t("child_restrict"), sb.t("emp"));
        exec(drv, &format!("CREATE TABLE {p} (id INT PRIMARY KEY, name VARCHAR(20))"));
        exec(drv, &format!("CREATE TABLE {cc} (id INT PRIMARY KEY, pid INT, FOREIGN KEY (pid) REFERENCES {p}(id) ON UPDATE CASCADE)"));
        exec(drv, &format!("CREATE TABLE {cr} (id INT PRIMARY KEY, pid INT, FOREIGN KEY (pid) REFERENCES {p}(id) ON UPDATE RESTRICT)"));
        exec(drv, &format!("INSERT INTO {p} VALUES (1, 'a'), (2, 'b'), (3, 'c')"));
        exec(drv, &format!("INSERT INTO {cc} VALUES (10, 1), (11, 1)"));
        exec(drv, &format!("INSERT INTO {cr} VALUES (20, 2)"));
        let parents = |d: &mut dyn Driver| rows(d, &format!("SELECT id, name FROM {p} ORDER BY id"));
        let pids = |d: &mut dyn Driver, t: &str| first_col(&rows(d, &format!("SELECT pid FROM {t} ORDER BY id")));

        // (a) parent key with cascade: children move with it, the counter sees one row
        let (rs, tg) = load_ok(drv, &format!("SELECT * FROM {p} ORDER BY id"));
        let mut edits = BTreeMap::new();
        edits.insert((0, col(&rs, "id")), Some("100".into()));
        let out = save(drv, &tg, &rs, &edits);
        assert!(out.error.is_none(), "{name}: {:?}", out.error);
        assert_eq!(pids(drv, &cc), ["100", "100"], "{name}: (a)");

        // (b) a harmless edit, then a parent key under RESTRICT — both roll back
        let before = parents(drv);
        let (rs, tg) = load_ok(drv, &format!("SELECT * FROM {p} ORDER BY id DESC"));
        assert_eq!(first_col(&rs.rows), ["100", "3", "2"], "{name}");
        let mut edits = BTreeMap::new();
        edits.insert((1, col(&rs, "name")), Some("не должна записаться".into()));
        edits.insert((2, col(&rs, "id")), Some("200".into()));
        assert!(save(drv, &tg, &rs, &edits).error.is_some(), "{name}: RESTRICT");
        assert_eq!(parents(drv), before, "{name}: (b)");
        assert_eq!(pids(drv, &cr), ["2"], "{name}");

        // (c) a reference to a missing parent
        let (rs, tg) = load_ok(drv, &format!("SELECT * FROM {cc} ORDER BY id"));
        let mut edits = BTreeMap::new();
        edits.insert((0, col(&rs, "pid")), Some("999".into()));
        assert!(save(drv, &tg, &rs, &edits).error.is_some(), "{name}: no parent 999");
        assert_eq!(pids(drv, &cc), ["100", "100"], "{name}: (c)");

        // (d) self-reference with cascade: PostgreSQL moves subordinates, MySQL forbids such a cascade —
        // in both cases without partial changes
        exec(drv, &format!("CREATE TABLE {emp} (id INT PRIMARY KEY, boss INT, FOREIGN KEY (boss) REFERENCES {emp}(id) ON UPDATE CASCADE)"));
        exec(drv, &format!("INSERT INTO {emp} VALUES (1, NULL)"));
        exec(drv, &format!("INSERT INTO {emp} VALUES (2, 1), (3, 1)"));
        let staff = |d: &mut dyn Driver| rows(d, &format!("SELECT id, boss FROM {emp} ORDER BY id"));
        let before = staff(drv);
        let (rs, tg) = load_ok(drv, &format!("SELECT * FROM {emp} ORDER BY id"));
        let mut edits = BTreeMap::new();
        edits.insert((0, col(&rs, "id")), Some("10".into()));
        let out = save(drv, &tg, &rs, &edits);
        let after = staff(drv);
        match out.error {
            None => {
                assert_eq!(first_col(&after), ["2", "3", "10"], "{name}");
                assert_eq!(after.iter().map(|r| r[1].clone()).collect::<Vec<_>>(), vec![Some("10".into()), Some("10".into()), None], "{name}");
            }
            Some(_) => assert_eq!(after, before, "{name}: refused without partial changes"),
        }
        eprintln!(
            "OK   {name}: foreign keys when editing a key ({})",
            if after != before { "self-cascade applied" } else { "self-cascade rejected" }
        );
        sb.drop_all(drv);
    }
}

/// The edit was silently skipped (a BEFORE trigger returned NULL, a DO INSTEAD NOTHING rule) — that is not "saved":
/// the batch rolls back. If the trigger substituted a value, after the write the grid shows what is in the database.
#[test]
#[ignore = "needs the servers from docker/"]
fn live_silently_skipped_update_is_not_reported_as_saved() {
    for srv in ALL {
        let Some(mut d) = srv.connect() else { continue };
        let drv = d.as_mut();
        let name = srv.name();
        let sb = Sandbox::new(srv, drv, "skip");
        let t = sb.t("t");
        simple_table(drv, srv, &t);
        let select = format!("SELECT * FROM {t} ORDER BY id");
        let state = |d: &mut dyn Driver| rows(d, &format!("SELECT title, note FROM {t} ORDER BY id"));
        let initial = state(drv);
        if srv == Srv::Pg {
            let s = sb.schema();
            exec(
                drv,
                &format!(
                    "CREATE FUNCTION {s}.skip_two() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF OLD.id = 2 THEN RETURN NULL; END IF; RETURN NEW; END $$"
                ),
            );
            exec(drv, &format!("CREATE TRIGGER skip_two BEFORE UPDATE ON {t} FOR EACH ROW EXECUTE FUNCTION {s}.skip_two()"));
            let (rs, tg) = load_ok(drv, &select);
            let mut edits = BTreeMap::new();
            edits.insert((0, col(&rs, "title")), Some("первая".into()));
            edits.insert((1, col(&rs, "title")), Some("пропущенная".into()));
            let e = save(drv, &tg, &rs, &edits).error.expect("the trigger skipped the row — this is not a save");
            assert!(e.contains("строка не найдена"), "{name}: {e}");
            assert_eq!(state(drv), initial, "{name}: the first edit of the batch rolled back");
            exec(drv, &format!("DROP TRIGGER skip_two ON {t}"));

            exec(drv, &format!("CREATE RULE keep_three AS ON UPDATE TO {t} WHERE OLD.id = 3 DO INSTEAD NOTHING"));
            let (rs, tg) = load_ok(drv, &select);
            let mut edits = BTreeMap::new();
            edits.insert((0, col(&rs, "note")), Some("первая".into()));
            edits.insert((2, col(&rs, "note")), Some("по правилу — никуда".into()));
            assert!(save(drv, &tg, &rs, &edits).error.is_some(), "{name}: DO INSTEAD NOTHING rule");
            assert_eq!(state(drv), initial, "{name}");
        } else {
            // the trigger returns the old value: the row is found (Rows matched: 1) but not changed
            exec_trigger(
                srv,
                drv,
                &format!("CREATE TRIGGER {} BEFORE UPDATE ON {t} FOR EACH ROW SET NEW.title = IF(OLD.id = 2, OLD.title, NEW.title)", sb.bare("keep")),
            );
            let (mut rs, tg) = load_ok(drv, &select);
            let tc = col(&rs, "title");
            let mut edits = BTreeMap::new();
            edits.insert((1, tc), Some("подменят".into()));
            edits.insert((0, tc), Some("первая".into()));
            let out = save_and_refresh(drv, &tg, &mut rs, edits);
            assert!(out.error.is_none(), "{name}: {:?}", out.error);
            assert_eq!(rs.rows[1][tc].as_deref(), Some("два"), "{name}: the grid shows the value from the database, not the typed one");
            assert_eq!(rs.rows[0][tc].as_deref(), Some("первая"), "{name}");
        }
        eprintln!("OK   {name}: silently skipped edit");
        sb.drop_all(drv);
    }
}

/// The lock wait expired on the third row of the batch: the first two are not left written (in MySQL
/// a timeout by default rolls back only the statement itself — the app must roll back the batch). Inside
/// the user's transaction — rollback to the savepoint, their own changes intact.
#[test]
#[ignore = "needs the servers from docker/"]
fn live_lock_timeout_mid_batch_rolls_back_everything() {
    for srv in ALL {
        let (Some(mut a), Some(mut b)) = (srv.connect(), srv.connect()) else { continue };
        let (drv, other) = (a.as_mut(), b.as_mut());
        let name = srv.name();
        let sb = Sandbox::new(srv, drv, "lock");
        let t = sb.t("t");
        simple_table(drv, srv, &t);
        exec(drv, if srv == Srv::Pg { "SET lock_timeout = '300ms'" } else { "SET SESSION innodb_lock_wait_timeout = 1" });
        let select = format!("SELECT * FROM {t} ORDER BY id");
        let notes = |d: &mut dyn Driver| rows(d, &format!("SELECT note FROM {t} ORDER BY id"));
        let initial = notes(drv);
        let begin = |d: &mut dyn Driver| assert!(run_script(d, &["BEGIN".into()], 0).error.is_none());
        let rollback = |d: &mut dyn Driver| assert!(run_script(d, &["ROLLBACK".into()], 0).error.is_none());

        // (a) another open transaction holds row 3
        begin(other);
        exec(other, &format!("UPDATE {t} SET qty = 30 WHERE id = 3"));
        let (rs, tg) = load_ok(drv, &select);
        let nc = col(&rs, "note");
        let edits: BTreeMap<_, _> = (0..3).map(|r| ((r, nc), Some(format!("моя {r}")))).collect();
        assert!(save(drv, &tg, &rs, &edits).error.is_some(), "{name}: the lock wait must expire");
        assert_eq!(notes(drv), initial, "{name}: the first rows of the batch rolled back");
        assert!(!drv.in_transaction().unwrap(), "{name}");
        rollback(other);

        // (b) the same inside the user's transaction
        begin(drv);
        exec(drv, &format!("UPDATE {t} SET title = 'своё' WHERE id = 1"));
        begin(other);
        exec(other, &format!("UPDATE {t} SET qty = 30 WHERE id = 3"));
        let (rs, tg) = load_ok(drv, &select);
        let edits: BTreeMap<_, _> = (1..3).map(|r| ((r, nc), Some(format!("моя {r}")))).collect();
        assert!(save(drv, &tg, &rs, &edits).error.is_some(), "{name}");
        assert!(drv.in_transaction().unwrap(), "{name}: the user's transaction is alive");
        assert_eq!(one(drv, &format!("SELECT title FROM {t} WHERE id = 1")).as_deref(), Some("своё"), "{name}: their change is intact");
        assert_eq!(notes(drv), initial, "{name}: the edit of row 2 rolled back to the savepoint");
        rollback(drv);
        rollback(other);
        eprintln!("OK   {name}: lock timeout in the middle of a batch");
        sb.drop_all(drv);
    }
}

/// A deadlock while writing a batch inside the user's transaction. Whoever becomes the victim,
/// there is no partial batch. If the victim is our transaction and the server rolled it back entirely
/// (InnoDB does that), the user must learn that their earlier changes in this transaction are gone too.
#[test]
#[ignore = "needs the servers from docker/"]
fn live_deadlock_inside_user_transaction() {
    for srv in ALL {
        let (Some(mut a), Some(mut b)) = (srv.connect(), srv.connect()) else { continue };
        let name = srv.name();
        let sb = Sandbox::new(srv, a.as_mut(), "dead");
        let t = sb.t("t");
        let text = if srv == Srv::Pg { "text" } else { "VARCHAR(100)" };
        exec(a.as_mut(), &format!("CREATE TABLE {t} (id INT PRIMARY KEY, title {text}, note {text}, qty INT)"));
        let vals: Vec<String> = (1..=20).map(|i| format!("({i}, 't{i}', 'n{i}', {i})")).collect();
        exec(a.as_mut(), &format!("INSERT INTO {t} VALUES {}", vals.join(", ")));
        let select = format!("SELECT * FROM {t} ORDER BY id");
        // b is "heavier" (many changed rows) — InnoDB picks a as the victim; PostgreSQL picks the one waiting longer (also a)
        assert!(run_script(b.as_mut(), &["BEGIN".into()], 0).error.is_none());
        exec(b.as_mut(), &format!("UPDATE {t} SET qty = qty + 1 WHERE id >= 10"));
        exec(b.as_mut(), &format!("UPDATE {t} SET note = 'b' WHERE id = 2"));
        // a: the user's transaction with their own edit, then "Save" of rows 1 and 2 — waits for row 2
        assert!(run_script(a.as_mut(), &["BEGIN".into()], 0).error.is_none());
        exec(a.as_mut(), &format!("UPDATE {t} SET title = 'своё' WHERE id = 3"));
        let (rs, tg) = load_ok(a.as_mut(), &select);
        let nc = col(&rs, "note");
        let edits: BTreeMap<_, _> = (0..2).map(|r| ((r, nc), Some(format!("моя {r}")))).collect();
        let worker = std::thread::spawn(move || {
            let out = save(a.as_mut(), &tg, &rs, &edits);
            (a, out)
        });
        std::thread::sleep(Duration::from_millis(500));
        // b requests row 1 already held by a — deadlock
        let b_res = b.execute(&format!("UPDATE {t} SET note = 'b' WHERE id = 1"), 0, usize::MAX);
        let (mut a, out) = worker.join().unwrap();
        let drv = a.as_mut();
        match &out.error {
            Some(e) => {
                assert!(b_res.is_ok(), "{name}: the victim is a, b should have succeeded: {b_res:?}");
                let notes = rows(drv, &format!("SELECT note FROM {t} WHERE id <= 2 ORDER BY id"));
                assert_eq!(notes, vec![vec![Some("n1".into())], vec![Some("n2".into())]], "{name}: partial batch");
                if drv.in_transaction().unwrap() {
                    assert_eq!(
                        one(drv, &format!("SELECT title FROM {t} WHERE id = 3")).as_deref(),
                        Some("своё"),
                        "{name}: the user's transaction is intact"
                    );
                    eprintln!("     {name}: victim — the batch, the user transaction is intact");
                } else {
                    // the server rolled back the whole user transaction — this must be said plainly
                    assert!(e.contains("всю транзакцию"), "{name}: the user will not learn that their earlier changes are gone too:\n{e}");
                    eprintln!("     {name}: victim — the whole user transaction, and the message says so");
                }
            }
            None => {
                assert!(b_res.is_err(), "{name}: both sides could not succeed");
                eprintln!("     {name}: victim — the other session, the batch was written inside the user transaction");
            }
        }
        let _ = drv.execute("ROLLBACK", 0, usize::MAX);
        let _ = b.execute("ROLLBACK", 0, usize::MAX);
        eprintln!("OK   {name}: deadlock");
        sb.drop_all(drv);
    }
}

/// The grid is stale and the user did not notice: rows read in a transaction that was then rolled back;
/// a column was dropped; columns were renamed crosswise; a row was deleted and re-inserted with the same key.
/// The write never lands where the user did not look — refusal, data intact.
#[test]
#[ignore = "needs the servers from docker/"]
fn live_stale_grid_never_writes_where_the_user_did_not_look() {
    for srv in ALL {
        let (Some(mut a), Some(mut b)) = (srv.connect(), srv.connect()) else { continue };
        let (drv, other) = (a.as_mut(), b.as_mut());
        let name = srv.name();
        let sb = Sandbox::new(srv, drv, "stale");
        let t = sb.t("t");
        let select = format!("SELECT * FROM {t} ORDER BY id");
        let fresh = |d: &mut dyn Driver| {
            exec(d, &format!("DROP TABLE IF EXISTS {t}"));
            simple_table(d, srv, &t);
        };
        let row_of = |rs: &ResultSet, id: &str| rs.rows.iter().position(|r| r[0].as_deref() == Some(id)).unwrap();
        let edit1 = |rs: &ResultSet, r: usize, c: &str, v: &str| {
            let mut e = BTreeMap::new();
            e.insert((r, col(rs, c)), Some(v.to_string()));
            e
        };

        // (a) read inside a transaction that was rolled back: the "ghost" and a temporary value
        fresh(drv);
        assert!(run_script(drv, &["BEGIN".into()], 0).error.is_none());
        exec(drv, &format!("INSERT INTO {t} VALUES (9, 'призрак', NULL, 9)"));
        exec(drv, &format!("UPDATE {t} SET title = 'временно' WHERE id = 1"));
        let (rs, tg) = load_ok(drv, &select);
        assert!(run_script(drv, &["ROLLBACK".into()], 0).error.is_none());
        let before = all_rows(drv, &t);
        let (r9, r1) = (row_of(&rs, "9"), row_of(&rs, "1"));
        assert!(save(drv, &tg, &rs, &edit1(&rs, r9, "note", "x")).error.is_some(), "{name}: the ghost row does not exist");
        assert!(delete(drv, &tg, &rs, &[r9]).error.is_some(), "{name}");
        assert!(save(drv, &tg, &rs, &edit1(&rs, r1, "title", "x")).error.is_some(), "{name}: the temporary value was rolled back");
        assert!(delete(drv, &tg, &rs, &[r1]).error.is_some(), "{name}");
        assert_eq!(all_rows(drv, &t), before, "{name}: (a)");

        // (b) a column was dropped after the read — the batch (and the edit of another row) rolls back
        fresh(drv);
        let titles = |d: &mut dyn Driver| first_col(&rows(d, &format!("SELECT title FROM {t} ORDER BY id")));
        let before = titles(drv);
        let (rs, tg) = load_ok(drv, &select);
        exec(other, &format!("ALTER TABLE {t} DROP COLUMN note"));
        let mut edits = edit1(&rs, 0, "title", "не должна записаться");
        edits.insert((1, col(&rs, "note")), Some("в удалённую колонку".into()));
        assert!(save(drv, &tg, &rs, &edits).error.is_some(), "{name}: (b)");
        assert_eq!(titles(drv), before, "{name}: (b)");

        // (c) columns were swapped by name: "title" now stores the former notes
        fresh(drv);
        let (rs, tg) = load_ok(drv, &select);
        if srv == Srv::Pg {
            for q in ["RENAME COLUMN title TO tmp", "RENAME COLUMN note TO title", "RENAME COLUMN tmp TO note"] {
                exec(other, &format!("ALTER TABLE {t} {q}"));
            }
        } else {
            for q in ["CHANGE title tmp VARCHAR(100) NOT NULL", "CHANGE note title VARCHAR(100) NULL", "CHANGE tmp note VARCHAR(100) NOT NULL"] {
                exec(other, &format!("ALTER TABLE {t} {q}"));
            }
        }
        let before = all_rows(drv, &t);
        assert!(save(drv, &tg, &rs, &edit1(&rs, 0, "title", "x")).error.is_some(), "{name}: (c) title");
        assert!(save(drv, &tg, &rs, &edit1(&rs, 2, "note", "y")).error.is_some(), "{name}: (c) note IS NULL");
        assert!(delete(drv, &tg, &rs, &[1]).error.is_some(), "{name}: (c) delete");
        assert_eq!(all_rows(drv, &t), before, "{name}: (c)");

        // (d) the row was deleted and re-inserted with the same key but different content
        fresh(drv);
        let (rs, tg) = load_ok(drv, &select);
        exec(other, &format!("DELETE FROM {t} WHERE id = 2"));
        exec(other, &format!("INSERT INTO {t} VALUES (2, 'чужая', 'другая', 2)"));
        let before = all_rows(drv, &t);
        assert!(delete(drv, &tg, &rs, &[1]).error.is_some(), "{name}: (d) delete someone else's row");
        assert!(save(drv, &tg, &rs, &edit1(&rs, 1, "title", "моя")).error.is_some(), "{name}: (d) title");
        assert!(save(drv, &tg, &rs, &edit1(&rs, 1, "note", "моя")).error.is_some(), "{name}: (d) note");
        assert_eq!(all_rows(drv, &t), before, "{name}: (d)");

        eprintln!("OK   {name}: stale grid");
        sb.drop_all(drv);
    }
}

/// Tables differing only in name case (`t` and `T`): an edit from one never writes into the other.
/// In MySQL on Linux (lower_case_table_names = 0) both live in one database; in PostgreSQL — `t` and `"T"`.
#[test]
#[ignore = "needs the servers from docker/"]
fn live_case_twin_tables_never_mix() {
    for srv in ALL {
        let Some(mut d) = srv.connect() else { continue };
        let drv = d.as_mut();
        let name = srv.name();
        let sb = Sandbox::new(srv, drv, "twin");
        let (lo, up) = (sb.t("t"), sb.t("T"));
        exec(drv, &format!("CREATE TABLE {lo} (id INT PRIMARY KEY, v VARCHAR(20))"));
        if let Err(e) = drv.execute(&format!("CREATE TABLE {up} (id INT PRIMARY KEY, w INT, v VARCHAR(20))"), 0, usize::MAX) {
            eprintln!("SKIP {name}: no case-twin tables ({e})");
            sb.drop_all(drv);
            continue;
        }
        exec(drv, &format!("INSERT INTO {lo} VALUES (1, 'lo')"));
        exec(drv, &format!("INSERT INTO {up} VALUES (1, 5, 'UP')"));
        let v_of = |d: &mut dyn Driver, t: &str| one(d, &format!("SELECT v FROM {t} WHERE id = 1"));
        let mut cases = vec![
            (format!("SELECT * FROM {lo}"), lo.clone(), up.clone()),
            (format!("SELECT v, id FROM {lo}"), lo.clone(), up.clone()),
            (format!("SELECT * FROM {up}"), up.clone(), lo.clone()),
            (format!("SELECT id, v FROM {up}"), up.clone(), lo.clone()),
        ];
        if srv != Srv::Pg {
            // without the database name — a table of the session's current database
            cases.push((format!("SELECT * FROM {}", lo.split_once('.').unwrap().1), lo.clone(), up.clone()));
            cases.push((format!("SELECT * FROM {}", up.split_once('.').unwrap().1), up.clone(), lo.clone()));
        }
        let mut refused = Vec::new();
        for (select, mine, theirs) in &cases {
            let (mine_before, theirs_before) = (v_of(drv, mine), v_of(drv, theirs));
            let (rs, tg) = load(drv, select);
            let tg = match tg {
                Ok(tg) => tg,
                Err(e) => {
                    refused.push(format!("{select}: {}", first_line(&e)));
                    continue;
                }
            };
            let mut edits = BTreeMap::new();
            edits.insert((0, col(&rs, "v")), Some("новое".into()));
            let out = save(drv, &tg, &rs, &edits);
            assert_eq!(v_of(drv, theirs), theirs_before, "{name}: {select} wrote into the twin table");
            if out.error.is_none() {
                assert_eq!(v_of(drv, mine).as_deref(), Some("новое"), "{name}: {select}");
                let lit = edit::literal(drv.dialect(), &ValueKind::Text, &mine_before);
                exec(drv, &format!("UPDATE {mine} SET v = {lit} WHERE id = 1"));
            } else {
                assert_eq!(v_of(drv, mine), mine_before, "{name}: {select}");
                refused.push(format!("{select}: {}", first_line(out.error.as_deref().unwrap())));
            }
        }
        for r in &refused {
            eprintln!("     {name}: read-only — {r}");
        }
        eprintln!("OK   {name}: case-twin tables");
        sb.drop_all(drv);
    }
}

/// Thousands of edits in one batch: a conflict in the last row rolls back all the previous ones.
#[test]
#[ignore = "needs the servers from docker/"]
fn live_huge_batch_is_all_or_nothing() {
    let n = 2000;
    for srv in ALL {
        let (Some(mut a), Some(mut b)) = (srv.connect(), srv.connect()) else { continue };
        let (drv, other) = (a.as_mut(), b.as_mut());
        let name = srv.name();
        let sb = Sandbox::new(srv, drv, "huge");
        let t = sb.t("t");
        exec(drv, &format!("CREATE TABLE {t} (id INT PRIMARY KEY, v VARCHAR(20))"));
        let vals: Vec<String> = (1..=n).map(|i| format!("({i}, 'v{i}')")).collect();
        exec(drv, &format!("INSERT INTO {t} VALUES {}", vals.join(", ")));
        let changed = |d: &mut dyn Driver| one(d, &format!("SELECT COUNT(*) FROM {t} WHERE v = 'new'")).unwrap();
        let (rs, tg) = load_ok(drv, &format!("SELECT * FROM {t} ORDER BY id"));
        let vc = col(&rs, "v");
        let edits: BTreeMap<_, _> = (0..n).map(|r| ((r, vc), Some("new".to_string()))).collect();
        exec(other, &format!("UPDATE {t} SET v = 'чужое' WHERE id = {n}"));
        let started = std::time::Instant::now();
        let out = save(drv, &tg, &rs, &edits);
        let e = out.error.expect("the last row was changed by another session");
        assert!(e.contains(&format!("{n} из {n}")), "{name}: {}", first_line(&e));
        assert_eq!(changed(drv), "0", "{name}: none of the {n} rows must remain changed");
        let (rs, tg) = load_ok(drv, &format!("SELECT * FROM {t} ORDER BY id"));
        let out = save(drv, &tg, &rs, &edits);
        assert!(out.error.is_none(), "{name}: {:?}", out.error.map(|e| first_line(&e)));
        assert_eq!(changed(drv), n.to_string(), "{name}");
        eprintln!("OK   {name}: batch of {n} edits — all or nothing ({:.1?})", started.elapsed());
        sb.drop_all(drv);
    }
}

/// MySQL lexical quirks (a double-quoted string with \", `--` without a space, `/*! … */`, \' in a string):
/// the console runs what the user wrote, but no result "page" replays the write.
#[test]
#[ignore = "needs the servers from docker/"]
fn live_mysql_quirks_never_make_a_page_rerun_a_write() {
    for srv in MYSQLS {
        let Some(mut d) = srv.connect() else { continue };
        let drv = d.as_mut();
        let name = srv.name();
        let sb = Sandbox::new(srv, drv, "replay");
        let t = sb.t("t");
        exec(drv, &format!("CREATE TABLE {t} (id INT PRIMARY KEY, v VARCHAR(20))"));
        let reset = |d: &mut dyn Driver| {
            exec(d, &format!("DELETE FROM {t}"));
            exec(d, &format!("INSERT INTO {t} VALUES (1, 'a'), (2, 'b'), (3, 'c')"));
        };
        for script in [
            format!("SELECT \"x\\\"\" AS s; DELETE FROM {t} WHERE id = 1"),
            format!("SELECT 5--1 AS s;\nDELETE FROM {t} WHERE id = 1"),
            format!("SELECT 1 AS s /*!; DELETE FROM {t} WHERE id = 1 */"),
            format!("SELECT 'a\\'; DELETE FROM {t} WHERE id = 1; -- ' AS s"),
        ] {
            reset(drv);
            let stmts: Vec<String> = sql::split(&script, Dialect::MySql).iter().map(|s| s.text(&script).to_string()).collect();
            let out = run_script(drv, &stmts, 0);
            let deleted = first_col(&all_rows(drv, &t)) != ["1", "2", "3"];
            reset(drv);
            // the "next page" — replaying each result the app considers safe
            for rs in out.sets.iter().filter(|r| r.is_query() && r.replayable) {
                let _ = drv.execute(&rs.sql, 0, 10);
            }
            assert_eq!(first_col(&all_rows(drv, &t)), ["1", "2", "3"], "{name}: the result page replayed the write\n{script}\n→ {stmts:?}");
            eprintln!("     {name}: {} → {} statements, DELETE executed: {deleted}", short(&script.replace('\n', " ")), stmts.len());
        }
        eprintln!("OK   {name}: replaying a result does not replay the write");
        sb.drop_all(drv);
    }
}

// ───────────────────────────── New and cloned rows ─────────────────────────────

/// "Save" with new rows, like `Action::CommitEdits`: the `EditTarget::batch` package (UPDATE, DELETE,
/// then INSERT) and, for MySQL, reading each written row right after its INSERT.
fn save_new(drv: &mut dyn Driver, t: &EditTarget, rs: &ResultSet, edits: &BTreeMap<(usize, usize), Cell>, added: &[usize]) -> ExecOutcome {
    let stmts = t.batch(rs, edits, &BTreeSet::new(), added);
    assert!(!stmts.is_empty(), "new rows did not turn into statements: {edits:?}");
    let mut fetch = vec![String::new(); stmts.len() - added.len()];
    fetch.extend(added.iter().map(|&r| t.inserted_fetch(&edit::new_row_values(edits, r)).unwrap_or_default()));
    apply_changes_tx(drv, &t.schema, &t.table, &stmts, &fetch, false)
}

#[test]
#[ignore = "needs the servers from docker/"]
fn live_insert_new_and_cloned_rows() {
    for srv in ALL {
        let Some(mut d) = srv.connect() else { continue };
        let drv = d.as_mut();
        let name = srv.name();
        let pg = srv == Srv::Pg;
        let sb = Sandbox::new(srv, drv, "ins");
        let t = sb.t("t");
        if pg {
            exec(
                drv,
                &format!(
                    "CREATE TABLE {t} (id SERIAL PRIMARY KEY, title text NOT NULL, note text DEFAULT 'дефолт', qty INT, total INT GENERATED ALWAYS AS (qty * 2) STORED)"
                ),
            );
            exec(
                drv,
                &format!(
                    "CREATE FUNCTION {}.mark() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
                IF NEW.title = 'пропуск' THEN RETURN NULL; END IF; \
                IF NEW.title = 'триггер' THEN NEW.note := NEW.note || '!'; END IF; RETURN NEW; END $$",
                    sb.schema()
                ),
            );
            exec(drv, &format!("CREATE TRIGGER mark BEFORE INSERT ON {t} FOR EACH ROW EXECUTE FUNCTION {}.mark()", sb.schema()));
        } else {
            exec(
                drv,
                &format!(
                    "CREATE TABLE {t} (id INT AUTO_INCREMENT PRIMARY KEY, title VARCHAR(100) NOT NULL, note VARCHAR(100) DEFAULT 'дефолт', qty INT, total INT GENERATED ALWAYS AS (qty * 2) VIRTUAL)"
                ),
            );
            exec_trigger(
                srv,
                drv,
                &format!(
                    "CREATE TRIGGER {} BEFORE INSERT ON {t} FOR EACH ROW SET NEW.note = IF(NEW.title = 'триггер', CONCAT(NEW.note, '!'), NEW.note)",
                    sb.bare("mark")
                ),
            );
        }
        exec(drv, &format!("INSERT INTO {t} (title, note, qty) VALUES ('один', 'n', 1), ('два', NULL, 2)"));
        let select = format!("SELECT * FROM {t} ORDER BY id");
        let (rs, tg) = load_ok(drv, &select);
        let [id, title, note, qty, total] = ["id", "title", "note", "qty", "total"].map(|c| col(&rs, c));
        let unset = |c: usize| tg.col(c).map(|c| c.unset());
        assert_eq!(unset(id), Some(Unset::Generated), "{name}: counter");
        assert_eq!(unset(total), Some(Unset::Generated), "{name}: generated");
        assert_eq!(unset(note), Some(Unset::Default), "{name}");
        assert_eq!(unset(qty), Some(Unset::Null), "{name}: without DEFAULT — NULL");

        // (a) a new row with some columns, a clone of row 0 (without the counter and generated column, like Ctrl+D),
        //     a row with an explicit NULL instead of the default and a row changed by the trigger
        let n = rs.rows.len();
        let mut edits = BTreeMap::new();
        edits.insert((n, title), Some("новая".to_string()));
        edits.insert((n, qty), Some("5".to_string()));
        for c in [title, note, qty] {
            edits.insert((n + 1, c), rs.rows[0][c].clone());
        }
        edits.insert((n + 2, title), Some("с NULL".to_string()));
        edits.insert((n + 2, note), None);
        edits.insert((n + 3, title), Some("триггер".to_string()));
        edits.insert((n + 3, note), Some("т".to_string()));
        let added = [n, n + 1, n + 2, n + 3];
        let out = save_new(drv, &tg, &rs, &edits, &added);
        assert!(out.error.is_none(), "{name}: {:?}", out.error);
        let in_db = all_rows(drv, &t);
        let s = |v: &str| Some(v.to_string());
        assert_eq!(
            in_db[2..],
            [
                vec![s("3"), s("новая"), s("дефолт"), s("5"), s("10")],
                vec![s("4"), s("один"), s("n"), s("1"), s("2")],
                vec![s("5"), s("с NULL"), None, None, None],
                vec![s("6"), s("триггер"), s("т!"), None, None],
            ],
            "{name}: (a)"
        );
        // the grid receives what the server wrote: key, DEFAULT, generated column, trigger change
        let returned: Vec<Vec<Cell>> =
            out.returned.iter().map(|r| r.clone().unwrap_or_else(|| panic!("{name}: row not read: {:?}", out.returned))).collect();
        assert_eq!(returned, in_db[2..], "{name}: RETURNING / read after INSERT");

        // (b) the key is set explicitly, then the counter again: each row is found by its own read
        let (rs, tg) = load_ok(drv, &select);
        let n = rs.rows.len();
        let mut edits = BTreeMap::new();
        edits.insert((n, id), Some("100".to_string()));
        edits.insert((n, title), Some("сто".to_string()));
        edits.insert((n + 1, title), Some("после ста".to_string()));
        let out = save_new(drv, &tg, &rs, &edits, &[n, n + 1]);
        assert!(out.error.is_none(), "{name}: {:?}", out.error);
        let after = all_rows(drv, &t);
        let by_title = |tt: &str| after.iter().find(|r| r[1].as_deref() == Some(tt)).cloned();
        assert_eq!(out.returned[0], by_title("сто"), "{name}: (b) explicit key");
        assert_eq!(out.returned[1], by_title("после ста"), "{name}: (b) counter after the explicit key");

        // (c) edit, delete and insert in one package; an insert error (NOT NULL) rolls back everything
        let (rs, tg) = load_ok(drv, &select);
        let before = all_rows(drv, &t);
        let n = rs.rows.len();
        let mut edits = BTreeMap::new();
        edits.insert((0, note), Some("правка".to_string()));
        edits.insert((n, qty), Some("1".to_string()));
        let stmts = tg.batch(&rs, &edits, &BTreeSet::from([1]), &[n]);
        assert_eq!(stmts.len(), 3, "{name}: {stmts:?}");
        let fetch = vec![String::new(), String::new(), tg.inserted_fetch(&edit::new_row_values(&edits, n)).unwrap_or_default()];
        let out = apply_changes_tx(drv, &tg.schema, &tg.table, &stmts, &fetch, false);
        assert!(out.error.as_deref().is_some_and(|e| e.contains("Запрос 3 из 3")), "{name}: {:?}", out.error);
        assert!(out.returned.is_empty(), "{name}");
        assert_eq!(all_rows(drv, &t), before, "{name}: (c) full rollback");
        assert!(!drv.in_transaction().unwrap(), "{name}");

        // (d) PostgreSQL: the trigger cancelled the insert (RETURN NULL) — that is an error, not a silent success
        if pg {
            let mut edits = BTreeMap::new();
            edits.insert((n, title), Some("пропуск".to_string()));
            let out = save_new(drv, &tg, &rs, &edits, &[n]);
            assert!(out.error.as_deref().is_some_and(|e| e.contains("не вставил")), "{name}: {:?}", out.error);
            assert_eq!(all_rows(drv, &t), before, "{name}: (d)");
        }

        // (e) an empty row: DEFAULT VALUES / () VALUES () — the server assigns all columns
        let nullable = sb.t("nullable");
        exec(
            drv,
            &format!("CREATE TABLE {nullable} (id {} PRIMARY KEY, v VARCHAR(10) DEFAULT 'x')", if pg { "SERIAL" } else { "INT AUTO_INCREMENT" }),
        );
        let (rs, tg) = load_ok(drv, &format!("SELECT * FROM {nullable}"));
        let out = save_new(drv, &tg, &rs, &BTreeMap::new(), &[0]);
        assert!(out.error.is_none(), "{name}: {:?}", out.error);
        assert_eq!(out.returned, vec![Some(vec![s("1"), s("x")])], "{name}: (e)");
        assert_eq!(all_rows(drv, &nullable), vec![vec![s("1"), s("x")]], "{name}: (e)");

        eprintln!("OK   {name}: new and cloned rows, server-assigned key, batch rollback");
        sb.drop_all(drv);
    }
}

// ───────────────────────────── Keyless tables and foreign keys ─────────────────────────────

/// A table without a primary key: a row is found by all columns; full duplicates are not edited (the write
/// would find more than one row and roll back). A view without a key is read-only.
/// Foreign keys: outgoing, incoming, self-reference and a composite key — in column order.
#[test]
#[ignore = "needs the servers from docker/"]
fn live_keyless_tables_and_foreign_keys() {
    let v = |x: &str| -> Cell { Some(x.into()) };
    for srv in ALL {
        let Some(mut d) = srv.connect() else { continue };
        let drv = d.as_mut();
        let name = srv.name();
        let pg = srv == Srv::Pg;
        let edge = if pg { "edge" } else { "rowjoin_edge" };
        let sb = Sandbox::new(srv, drv, "keyless");
        let log = sb.t("log");
        copy_table(drv, srv, &log, &format!("{edge}.no_pk_log"));
        let select = format!("SELECT * FROM {log} ORDER BY logged_at, level");
        let (rs, tg) = load_ok(drv, &select);
        assert!(tg.keyless && tg.key.is_empty(), "{name}");
        let (msg, lvl) = (col(&rs, "message"), col(&rs, "level"));
        let warn = rs.rows.iter().position(|r| r[lvl].as_deref() == Some("WARN")).unwrap();
        let info = rs.rows.iter().position(|r| r[lvl].as_deref() == Some("INFO")).unwrap();
        let error = rs.rows.iter().position(|r| r[lvl].as_deref() == Some("ERROR")).unwrap();

        // the only row is edited and re-read
        let mut rs2 = rs.clone();
        let out = save_and_refresh(drv, &tg, &mut rs2, BTreeMap::from([((warn, msg), v("Очень медленный запрос"))]));
        assert!(out.error.is_none(), "{name}: {:?}", out.error);
        assert_eq!(one(drv, &format!("SELECT message FROM {log} WHERE level = 'WARN'")), v("Очень медленный запрос"), "{name}");
        // full duplicates (and with NULL) — rollback, nothing changes
        let before = all_rows(drv, &log);
        for (row, value) in [(info, "изменено"), (error, "не NULL")] {
            let out = save(drv, &tg, &rs2, &BTreeMap::from([((row, msg), v(value))]));
            assert!(out.error.as_deref().is_some_and(|e| e.contains('2')), "{name}: duplicates must roll back: {:?}", out.error);
            assert_eq!(all_rows(drv, &log), before, "{name}");
        }
        let out = delete(drv, &tg, &rs2, &[info]);
        assert!(out.error.is_some(), "{name}: one of the duplicates cannot be deleted");
        assert_eq!(all_rows(drv, &log), before, "{name}");
        // but the only row can be; a new row is an INSERT as usual
        let out = delete(drv, &tg, &rs2, &[warn]);
        assert!(out.error.is_none(), "{name}: {:?}", out.error);
        let lt = col(&rs, "logged_at");
        let fresh = BTreeMap::from([((rs2.rows.len(), lt), v("2025-05-02 09:00:00")), ((rs2.rows.len(), lvl), v("DEBUG"))]);
        let out = save_new(drv, &tg, &rs2, &fresh, &[rs2.rows.len()]);
        assert!(out.error.is_none(), "{name}: {:?}", out.error);
        assert_eq!(rows(drv, &format!("SELECT level FROM {log} ORDER BY logged_at, level")).len(), 5, "{name}");

        // a view without a key is read-only
        let view = sb.t("log_view");
        // the sandbox DROP TABLE does not drop the view — we remove it ourselves
        let _ = drv.execute(&format!("DROP VIEW IF EXISTS {view}"), 0, usize::MAX);
        exec(drv, &format!("CREATE VIEW {view} AS SELECT * FROM {log}"));
        let err = load(drv, &format!("SELECT * FROM {view}")).1.unwrap_err();
        assert!(err.contains("view"), "{name}: {err}");
        exec(drv, &format!("DROP VIEW {view}"));

        // foreign keys from docker: employees → departments, manager → employee (self-reference)
        let fks = drv.foreign_keys(edge, "employees").unwrap();
        let find = |fks: &[ForeignKey], col: &str| fks.iter().find(|k| k.columns == [col]).cloned();
        let dep = find(&fks, "department_id").unwrap_or_else(|| panic!("{name}: no department_id key: {fks:?}"));
        assert_eq!(
            (dep.table.as_str(), dep.ref_table.as_str(), dep.ref_columns.as_slice()),
            ("employees", "departments", ["id".to_string()].as_slice()),
            "{name}"
        );
        assert_eq!(dep.ref_schema, edge, "{name}");
        let mgr = find(&fks, "manager_id").unwrap_or_else(|| panic!("{name}: no manager_id key: {fks:?}"));
        assert_eq!(mgr.ref_table, "employees", "{name}");
        let incoming = drv.foreign_keys(edge, "departments").unwrap();
        assert!(incoming.iter().any(|k| k.table == "employees" && k.columns == ["department_id"]), "{name}: incoming key: {incoming:?}");

        // composite key: columns are in key order, not alphabetical
        let (parent, child) = (sb.t("parent"), sb.t("child"));
        exec(drv, &format!("CREATE TABLE {parent} (b INT NOT NULL, a INT NOT NULL, PRIMARY KEY (b, a))"));
        exec(drv, &format!("CREATE TABLE {child} (id INT PRIMARY KEY, pz INT, pa INT, FOREIGN KEY (pz, pa) REFERENCES {parent} (b, a))"));
        let fks = drv.foreign_keys(&sb.schema(), &sb.bare("child")).unwrap();
        assert_eq!(fks.len(), 1, "{name}: {fks:?}");
        assert_eq!(
            (fks[0].columns.clone(), fks[0].ref_columns.clone()),
            (vec!["pz".to_string(), "pa".into()], vec!["b".to_string(), "a".into()]),
            "{name}"
        );
        assert_eq!(fks[0].ref_table, sb.bare("parent"), "{name}");
        let back = drv.foreign_keys(&sb.schema(), &sb.bare("parent")).unwrap();
        assert_eq!(back, fks, "{name}: the same key — from the parent side");

        eprintln!("OK   {name}: keyless edit, refusal on duplicates, foreign keys");
        sb.drop_all(drv);
    }
}

// ───────────────────────────── Explorer: indexes, triggers, functions, value search ─────────────────────────────

/// MySQL functions and procedures live outside tables: the sandbox does not drop them — we remove them ourselves (as root).
fn drop_nav_routines(srv: Srv, prefix: &str) {
    if srv == Srv::Pg {
        return;
    }
    let mut root = srv.connect_as("root", "rowjoin_root").expect("root");
    for q in [format!("DROP FUNCTION IF EXISTS rowjoin_edge.{prefix}_add_one"), format!("DROP PROCEDURE IF EXISTS rowjoin_edge.{prefix}_noop")] {
        exec(root.as_mut(), &q);
    }
}

#[test]
#[ignore = "needs the servers from docker/"]
fn live_navigator_metadata_and_value_search() {
    for srv in ALL {
        let Some(mut d) = srv.connect() else { continue };
        let drv = d.as_mut();
        let name = srv.name();
        let pg = srv == Srv::Pg;
        let sb = Sandbox::new(srv, drv, "nav");
        drop_nav_routines(srv, &sb.prefix);
        let schema = sb.schema();
        let (authors, books) = (sb.t("authors"), sb.t("books"));
        let uuid = if pg { "uuid" } else { "CHAR(36)" };
        exec(drv, &format!("CREATE TABLE {authors} (id INT PRIMARY KEY, name VARCHAR(50) NOT NULL, code {uuid})"));
        exec(
            drv,
            &format!(
                "CREATE TABLE {books} (id INT PRIMARY KEY, title VARCHAR(100), author_id INT, FOREIGN KEY (author_id) REFERENCES {authors} (id))"
            ),
        );
        exec(drv, &format!("CREATE UNIQUE INDEX {} ON {books} (title)", sb.bare("books_title")));
        let expr_index = matches!(srv, Srv::Pg | Srv::My84);
        if pg {
            exec(drv, &format!("CREATE INDEX books_lower ON {books} (lower(title))"));
        } else if expr_index {
            exec(drv, &format!("CREATE INDEX {} ON {books} ((lower(title)))", sb.bare("books_lower")));
        }
        exec(drv, &format!("INSERT INTO {authors} VALUES (42, 'Zyx-42', 'c0ffee00-0000-4000-8000-000000000042'), (7, 'Ann', NULL)"));
        exec(drv, &format!("INSERT INTO {books} VALUES (1, 'Book of Zyx-42', 42), (2, 'Other', 42), (3, 'Ann''s', 7)"));
        if pg {
            exec(drv, &format!("CREATE FUNCTION {schema}.touch() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END $$"));
            exec(drv, &format!("CREATE TRIGGER books_bi BEFORE INSERT ON {books} FOR EACH ROW EXECUTE FUNCTION {schema}.touch()"));
            exec(drv, &format!("CREATE FUNCTION {schema}.add_one(x integer) RETURNS integer LANGUAGE sql AS 'SELECT x + 1'"));
            exec(drv, &format!("CREATE PROCEDURE {schema}.noop(a text) LANGUAGE sql AS 'SELECT 1'"));
            exec(drv, &format!("CREATE SEQUENCE {schema}.nav_seq START 5"));
        } else {
            exec_trigger(
                srv,
                drv,
                &format!("CREATE TRIGGER {} BEFORE INSERT ON {books} FOR EACH ROW SET NEW.title = TRIM(NEW.title)", sb.bare("books_bi")),
            );
            // MySQL returns a function's text only to its owner (DEFINER) — the function is ours, the procedure is root's
            exec_trigger(
                srv,
                drv,
                &format!("CREATE DEFINER = `rowjoin`@`%` FUNCTION rowjoin_edge.{}_add_one(x INT) RETURNS INT DETERMINISTIC RETURN x + 1", sb.prefix),
            );
            exec_trigger(srv, drv, &format!("CREATE PROCEDURE rowjoin_edge.{}_noop(IN a VARCHAR(10)) BEGIN END", sb.prefix));
            if srv == Srv::Maria {
                exec(drv, &format!("CREATE SEQUENCE {} START WITH 5", sb.t("seq")));
            }
        }
        let mine = |n: &str| pg || n.starts_with(&sb.prefix);

        // indexes: primary key, unique, expression
        let idx = drv.indexes(&schema, &sb.bare("books")).unwrap();
        let shown: Vec<String> = idx
            .iter()
            .map(|i| format!("{}{}{} ({})", i.name, if i.primary { " pk" } else { "" }, if i.unique { " uniq" } else { "" }, i.columns.join(", ")))
            .collect();
        assert!(idx.first().is_some_and(|i| i.primary && i.unique && i.columns == ["id"]), "{name}: primary key first: {shown:?}");
        assert!(idx.iter().any(|i| i.name == sb.bare("books_title") && i.unique && !i.primary && i.columns == ["title"]), "{name}: {shown:?}");
        if expr_index {
            let e = idx.iter().find(|i| i.name.ends_with("books_lower")).unwrap_or_else(|| panic!("{name}: {shown:?}"));
            assert!(
                !e.unique && e.columns.len() == 1 && !e.columns[0].is_empty() && e.columns[0] != "title",
                "{name}: expression instead of a column: {shown:?}"
            );
        }

        // triggers
        let trg = drv.triggers(&schema, &sb.bare("books")).unwrap();
        assert_eq!(
            trg.iter().map(|t| (t.name.clone(), t.event.clone())).collect::<Vec<_>>(),
            [(sb.bare("books_bi"), "BEFORE INSERT".to_string())],
            "{name}"
        );
        assert!(trg[0].source.to_uppercase().contains("CREATE TRIGGER"), "{name}: {}", trg[0].source);
        if pg {
            assert!(trg[0].source.contains("RETURN NEW"), "{name}: the function text is attached to the trigger: {}", trg[0].source);
        } else {
            assert!(trg[0].source.contains("TRIM(NEW.title)"), "{name}: {}", trg[0].source);
        }
        assert!(drv.triggers(&schema, &sb.bare("authors")).unwrap().is_empty(), "{name}");

        // functions and procedures
        let routines: Vec<RoutineInfo> = drv.routines(&schema).unwrap().into_iter().filter(|r| mine(&r.name)).collect();
        let shown: Vec<String> = routines.iter().map(|r| format!("{:?} {}({}) → {}", r.kind, r.name, r.args, r.returns)).collect();
        let add_one = routines.iter().find(|r| r.name.ends_with("add_one")).unwrap_or_else(|| panic!("{name}: {shown:?}"));
        assert_eq!(add_one.kind, RoutineKind::Function, "{name}");
        assert!(add_one.args.to_lowercase().contains("x int"), "{name}: {shown:?}");
        assert!(add_one.returns.to_lowercase().starts_with("int"), "{name}: {shown:?}");
        let noop = routines.iter().find(|r| r.name.ends_with("noop")).unwrap_or_else(|| panic!("{name}: {shown:?}"));
        assert_eq!(noop.kind, RoutineKind::Procedure, "{name}");
        if pg {
            assert!(
                !routines.iter().any(|r| r.name == "touch") || routines.iter().any(|r| r.name == "touch" && r.returns == "trigger"),
                "{name}: {shown:?}"
            );
        }
        let text = drv.source(&schema, &SourceOf::Routine(add_one.clone())).unwrap();
        assert!(text.contains("add_one") && text.contains("x + 1"), "{name}: {text}");
        let foreign = match drv.source(&schema, &SourceOf::Routine(noop.clone())) {
            Ok(text) => {
                assert!(text.to_uppercase().contains("PROCEDURE"), "{name}: {text}");
                "someone else's procedure text is visible"
            }
            Err(e) => {
                assert!(!pg && e.contains(&noop.name), "{name}: someone else's procedure — a clear refusal: {e}");
                "someone else's procedure text — 'access denied'"
            }
        };

        // sequences: in PostgreSQL and MariaDB; MariaDB does not list them among tables
        let seqs: Vec<String> = drv.sequences(&schema).unwrap().into_iter().map(|q| q.name).filter(|n| mine(n)).collect();
        match srv {
            Srv::Pg | Srv::Maria => {
                let seq = if pg { "nav_seq".to_string() } else { sb.bare("seq") };
                assert_eq!(seqs, std::slice::from_ref(&seq), "{name}");
                let text = drv.source(&schema, &SourceOf::Sequence(seq.clone())).unwrap();
                assert!(text.to_uppercase().contains("CREATE SEQUENCE") && text.contains('5'), "{name}: {text}");
                let tables = drv.tables(&schema).unwrap();
                assert!(!tables.iter().any(|t| t.name == seq), "{name}: a sequence is not a table");
            }
            _ => assert!(seqs.is_empty(), "{name}: {seqs:?}"),
        }

        // value search: exact, substring, number, uuid; the hit condition shows the same rows
        let ours = [sb.bare("authors"), sb.bare("books")];
        let search = |drv: &mut dyn Driver, needle: &str, mode: search::Mode| {
            let job = search::Job::new(vec![schema.clone()], needle.into(), mode);
            search::run(drv, &job);
            let p = job.progress.lock().unwrap().clone();
            assert!(p.finished && !p.stopped, "{name}: {needle}");
            assert!(p.errors.is_empty(), "{name}: \"{needle}\" — errors: {:?}", p.errors);
            assert!(p.done == p.total && p.total >= 2, "{name}: {} of {}", p.done, p.total);
            let mut hits: Vec<search::Hit> = p.hits.into_iter().filter(|h| ours.contains(&h.table)).collect();
            hits.sort_by(|a, b| (&a.table, &a.column).cmp(&(&b.table, &b.column)));
            hits
        };
        let short = |h: &[search::Hit]| {
            h.iter().map(|h| format!("{}.{}={}", h.table.trim_start_matches(&format!("{}_", sb.prefix)), h.column, h.rows)).collect::<Vec<_>>()
        };
        let hits = search(drv, "Zyx-42", search::Mode::Exact);
        assert_eq!(short(&hits), ["authors.name=1"], "{name}");
        let hits = search(drv, "zyx-42", search::Mode::Contains);
        assert_eq!(short(&hits), ["authors.name=1", "books.title=1"], "{name}: case-insensitive");
        for h in &hits {
            let n = one(drv, &format!("SELECT COUNT(*) FROM {} WHERE {}", sb.t(h.table.trim_start_matches(&format!("{}_", sb.prefix))), h.filter));
            assert_eq!(n.as_deref(), Some(h.rows.to_string().as_str()), "{name}: {}", h.filter);
        }
        let hits = search(drv, "42", search::Mode::Exact);
        assert_eq!(short(&hits), ["authors.id=1", "books.author_id=2"], "{name}: a number — in numeric columns");
        let hits = search(drv, "C0FFEE00-0000-4000-8000-000000000042", search::Mode::Exact);
        assert_eq!(short(&hits), ["authors.code=1"], "{name}: PostgreSQL compares uuid by value, MySQL CHAR(36) by case-insensitive collation");
        let hits = search(drv, "Ann's", search::Mode::Exact);
        assert_eq!(short(&hits), ["books.title=1"], "{name}: quote in the needle");
        let hits = search(drv, "%", search::Mode::Contains);
        assert!(hits.is_empty(), "{name}: % is searched literally: {:?}", short(&hits));

        // all database schemas, with every column type from the docker fixtures: no search query fails
        let all: Vec<String> = drv
            .schemas()
            .unwrap()
            .into_iter()
            .filter(|s| {
                !s.starts_with("pg_") && !["information_schema", "mysql", "performance_schema", "sys"].contains(&s.to_ascii_lowercase().as_str())
            })
            .collect();
        for (needle, mode) in
            [("1", search::Mode::Exact), ("2024-01-01", search::Mode::Exact), ("zz'%_", search::Mode::Contains), ("-1.5e3", search::Mode::Exact)]
        {
            let job = search::Job::new(all.clone(), needle.into(), mode);
            search::run(drv, &job);
            let p = job.progress.lock().unwrap().clone();
            assert!(p.finished && p.errors.is_empty(), "{name}: \"{needle}\" over {all:?}: {:?}", p.errors);
        }

        // metadata of all tables and schemas of these fixtures reads without errors
        let mut counted = (0, 0, 0, 0);
        for sc in &all {
            counted.2 += drv.routines(sc).unwrap_or_else(|e| panic!("{name}: functions {sc}: {e}")).len();
            counted.3 += drv.sequences(sc).unwrap_or_else(|e| panic!("{name}: sequences {sc}: {e}")).len();
            for t in drv.tables(sc).unwrap() {
                counted.0 += drv.indexes(sc, &t.name).unwrap_or_else(|e| panic!("{name}: indexes {sc}.{}: {e}", t.name)).len();
                counted.1 += drv.triggers(sc, &t.name).unwrap_or_else(|e| panic!("{name}: triggers {sc}.{}: {e}", t.name)).len();
            }
        }
        eprintln!(
            "     {name}: across all schemas — {} indexes, {} triggers, {} functions, {} sequences",
            counted.0, counted.1, counted.2, counted.3
        );

        // cancellation: the flag before the start — not a single table
        let job = search::Job::new(vec![schema.clone()], "Zyx-42".into(), search::Mode::Exact);
        job.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        search::run(drv, &job);
        let p = job.progress.lock().unwrap().clone();
        assert!(p.finished && p.stopped && p.hits.is_empty(), "{name}: {p:?}");

        eprintln!("OK   {name}: {} indexes, trigger, {} functions ({foreign}), {} sequences, search", idx.len(), routines.len(), seqs.len());
        drop_nav_routines(srv, &sb.prefix);
        sb.drop_all(drv);
    }
}

// ───────────────────────────── Error position in the statement text ─────────────────────────────

/// PostgreSQL reports the error position (in characters, adjusted for the cursor's service prefix);
/// for MySQL and MariaDB the position is found from the message text. The answer is the script statement number and the byte in it.
#[test]
#[ignore = "needs the servers from docker/"]
fn live_error_position_points_into_statement() {
    for srv in ALL {
        let Some(mut d) = srv.connect() else { continue };
        let drv = d.as_mut();
        for q in ["select 'привет', nocol_xyz from information_schema.tables", "select * from information_schema.tables where nocol_xyz = 1"] {
            let out = run_script_tx(drv, &["select 1".into(), q.into()], 0, false);
            assert!(out.error.is_some(), "{}: {q}", srv.name());
            assert_eq!(out.error_at, Some((1, q.find("nocol_xyz").unwrap())), "{}: {q}: {:?}", srv.name(), out.error);
        }
        let q = "select * fromm information_schema.tables";
        let out = run_script_tx(drv, &[q.into()], 0, false);
        let at = out.error_at.map(|(_, b)| &q[b..]);
        assert!(at.is_some(), "{}: syntax error without a position: {:?}", srv.name(), out.error);
        eprintln!("OK   {}: error location found; syntax error starting at {}", srv.name(), at.unwrap_or(""));
    }
}

// ---------- Import from a file ----------

/// Import file in a temporary folder → rows as the dialog would read them.
fn import_data(name: &str, text: &str) -> std::sync::Arc<crate::import::Data> {
    let dir = std::env::temp_dir().join(format!("rowjoin-live-import-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    let opts = crate::import::ReadOpts {
        format: crate::import::Format::of_path(&path),
        path,
        delimiter: None,
        encoding: None,
        header: true,
        null_text: String::new(),
        sheet: None,
    };
    crate::import::read(&opts).expect("the file reads").data
}

/// Import job: columns mapped by name, as in the dialog.
fn import_job(drv: &mut dyn Driver, sb: &Sandbox, table: &str, data: std::sync::Arc<crate::import::Data>, clear: bool) -> import::Job {
    let d = drv.dialect();
    let cols = drv.columns(&sb.schema(), &sb.bare(table)).expect("columns");
    let targets = crate::import::table_columns(d, &cols);
    let map = crate::import::auto_map(&targets, &data.columns, data.named);
    let mapped = targets.into_iter().zip(map).filter_map(|(c, m)| Some((c, m?))).collect();
    import::Job::new(sb.schema(), sb.bare(table), data, mapped, clear)
}

#[test]
#[ignore = "needs the servers from docker/"]
fn live_import_typed_values_rollback_and_batches() {
    for srv in ALL {
        let Some(mut a) = srv.connect() else { continue };
        let drv = a.as_mut();
        let sb = Sandbox::new(srv, drv, "imp");
        let t = sb.t("t");
        let pg = srv == Srv::Pg;
        if pg {
            exec(
                drv,
                &format!(
                    "CREATE TABLE {t} (id serial PRIMARY KEY, title text NOT NULL, price numeric(10,2), qty int NOT NULL DEFAULT 0, \
                     flag boolean, born date, seen timestamp, meta jsonb, uid uuid, note varchar(5), \
                     total numeric GENERATED ALWAYS AS (price * qty) STORED)"
                ),
            );
        } else {
            exec(
                drv,
                &format!(
                    "CREATE TABLE {t} (id INT AUTO_INCREMENT PRIMARY KEY, title VARCHAR(100) NOT NULL, price DECIMAL(10,2), qty INT NOT NULL DEFAULT 0, \
                     flag TINYINT(1), born DATE, seen DATETIME, meta JSON, uid CHAR(36), note VARCHAR(5), \
                     total DECIMAL(12,2) GENERATED ALWAYS AS (price * qty) STORED)"
                ),
            );
        }
        let all = |d: &mut dyn Driver| rows(d, &format!("SELECT title, price, qty, flag, born, seen, meta, uid, note, total FROM {t} ORDER BY id"));

        // (a) types, quotes, backslash, emoji, Excel habits; the generated column is not filled
        let csv = "title;price;qty;flag;born;seen;meta;uid;note;total\r\n\
                   \"Кавычка \"\" и ; разделитель\";1,5;2;да;06.12.2026;2026-12-06 10:30:05;\"{\"\"a\"\": [1, \"\"б\"\"]}\";550E8400-E29B-41D4-A716-446655440000;abc;999\r\n\
                   C:\\temp\\it's;;;ложь;2026-01-31;06.12.2026 00:00;;;;\r\n\
                   Эмодзи 😀;0;;1;;;null;;12345;\r\n";
        let job = import_job(drv, &sb, "t", import_data("types.csv", csv), false);
        assert!(job.cols.iter().all(|(c, _)| c.name != "total"), "{}: the generated column is not filled", srv.name());
        let r = import::run(drv, &job).unwrap_or_else(|e| panic!("{}: {e}", srv.name()));
        assert_eq!((r.inserted, r.deleted), (3, None), "{}", srv.name());
        let (yes, no) = if pg { ("t", "f") } else { ("1", "0") };
        let uid = if pg { "550e8400-e29b-41d4-a716-446655440000" } else { "550E8400-E29B-41D4-A716-446655440000" };
        let s = |v: &str| Some(v.to_string());
        let got = all(drv);
        let meta = got[0][6].clone().unwrap_or_default().replace(' ', "");
        assert_eq!(meta, "{\"a\":[1,\"б\"]}", "{}", srv.name());
        let want = vec![
            vec![
                s("Кавычка \" и ; разделитель"),
                s("1.50"),
                s("2"),
                s(yes),
                s("2026-12-06"),
                s("2026-12-06 10:30:05"),
                got[0][6].clone(),
                s(uid),
                s("abc"),
                s("3.00"),
            ],
            vec![s("C:\\temp\\it's"), None, s("0"), s(no), s("2026-01-31"), s("2026-12-06 00:00:00"), None, None, None, None],
            vec![s("Эмодзи 😀"), s("0.00"), s("0"), s(yes), None, None, s("null"), None, s("12345"), s("0.00")],
        ];
        assert_eq!(got, want, "{}", srv.name());
        assert!(!drv.in_transaction().unwrap(), "{}: the transaction is finished", srv.name());

        // (b) an over-long value in the third line of the file: the server refused, nothing was written
        let job = import_job(drv, &sb, "t", import_data("long.csv", "title;note\nА;a\nБ;abcdef\n"), false);
        let e = import::run(drv, &job).unwrap_err();
        assert!(e.starts_with("Строка 3:"), "{}: {e}", srv.name());
        assert!(e.contains("ничего не изменилось"), "{}: {e}", srv.name());
        assert_eq!(all(drv).len(), 3, "{}", srv.name());

        // (c) MySQL without strict mode: it would truncate the string with a warning — refusal, not silent corruption
        if !pg {
            exec(drv, "SET SESSION sql_mode = ''");
            let job = import_job(drv, &sb, "t", import_data("long2.csv", "title;note\nВ;abcdef\n"), false);
            let e = import::run(drv, &job).unwrap_err();
            assert!(e.contains("предупреждение"), "{}: {e}", srv.name());
            assert_eq!(all(drv).len(), 3, "{}", srv.name());
            exec(drv, "SET SESSION sql_mode = DEFAULT");
        }

        // (d) 700 rows with explicit ids — two batches; a repeated key in the second: exactly this row is found, everything rolls back
        let mut big = String::from("id,title,qty\n");
        for i in 0..700 {
            let id = if i == 650 { 110 } else { 100 + i };
            big.push_str(&format!("{id},Книга {i},{i}\n"));
        }
        let job = import_job(drv, &sb, "t", import_data("dup.csv", &big), false);
        let e = import::run(drv, &job).unwrap_err();
        assert!(e.starts_with("Строка 652:"), "{}: {e}", srv.name());
        assert_eq!(all(drv).len(), 3, "{}: the first batches rolled back too", srv.name());

        // (e) the same rows without the repeat — and clearing the table in the same transaction
        let big = big.replace("110,Книга 650,", "750,Книга 650,");
        let job = import_job(drv, &sb, "t", import_data("big.csv", &big), true);
        let r = import::run(drv, &job).unwrap_or_else(|e| panic!("{}: {e}", srv.name()));
        assert_eq!((r.inserted, r.deleted), (700, Some(3)), "{}", srv.name());
        assert_eq!(one(drv, &format!("SELECT COUNT(*) FROM {t}")).as_deref(), Some("700"), "{}", srv.name());
        assert_eq!(one(drv, &format!("SELECT title FROM {t} WHERE id = 750")).as_deref(), Some("Книга 650"), "{}", srv.name());

        // (f) inside an open user transaction — a savepoint, the transaction stays open
        exec(drv, "BEGIN");
        let job = import_job(drv, &sb, "t", import_data("tx.csv", "title\nВ транзакции\n"), false);
        let r = import::run(drv, &job).unwrap_or_else(|e| panic!("{}: {e}", srv.name()));
        assert!(r.note.is_some() && drv.in_transaction().unwrap(), "{}", srv.name());
        exec(drv, "ROLLBACK");
        assert_eq!(one(drv, &format!("SELECT COUNT(*) FROM {t}")).as_deref(), Some("700"), "{}", srv.name());

        eprintln!("OK   {}: import — types, server refusal, warnings, batches, clearing, user transaction", srv.name());
        sb.drop_all(drv);
    }
}

// ───────────────────────────── query plan (EXPLAIN) ─────────────────────────────

/// The plan on every server: format per version, real table names instead of aliases, table statistics,
/// an index tip, ANALYZE of a write statement (PostgreSQL — with rollback, MySQL — not executed),
/// the user's transaction stays as it was, comparison before and after creating an index.
#[test]
#[ignore = "needs the servers from docker/"]
fn live_explain_plans_tips_and_rollback() {
    for srv in ALL {
        let Some(mut drv) = srv.connect() else { continue };
        let drv = drv.as_mut();
        let sb = Sandbox::new(srv, drv, "explain");
        let pg = srv == Srv::Pg;
        let name = srv.name();
        let (d10, cust, ord) = (sb.t("d10"), sb.t("customers"), sb.t("orders"));
        exec(drv, &format!("CREATE TABLE {d10} (n INT)"));
        exec(drv, &format!("INSERT INTO {d10} VALUES (0),(1),(2),(3),(4),(5),(6),(7),(8),(9)"));
        exec(drv, &format!("CREATE TABLE {cust} (id INT PRIMARY KEY, name VARCHAR(40))"));
        exec(drv, &format!("CREATE TABLE {ord} (id INT PRIMARY KEY, customer_id INT, status VARCHAR(10), amount INT)"));
        exec(drv, &format!("INSERT INTO {cust} SELECT a.n * 10 + b.n, 'c' FROM {d10} a, {d10} b"));
        // 20,000 orders, 1 % of them 'new'
        for base in [0, 10000] {
            exec(
                drv,
                &format!(
                    "INSERT INTO {ord} SELECT {base} + a.n * 1000 + b.n * 100 + c.n * 10 + e.n, b.n * 10 + e.n, \
                     CASE WHEN c.n = 0 AND e.n = 0 THEN 'new' ELSE 'done' END, e.n FROM {d10} a, {d10} b, {d10} c, {d10} e"
                ),
            );
        }
        let analyze_tables = |drv: &mut dyn Driver| {
            for t in [&cust, &ord] {
                if pg {
                    exec(drv, &format!("ANALYZE {t}"));
                } else {
                    rows(drv, &format!("ANALYZE TABLE {t}"));
                }
            }
        };
        analyze_tables(drv);
        let count = |drv: &mut dyn Driver, q: &str| one(drv, q).unwrap_or_default();
        let q = format!("SELECT o.id, c.name FROM {ord} o JOIN {cust} c ON c.id = o.customer_id WHERE o.status = 'new'");

        // estimate: the orders scan node is named by its real name, table statistics found
        let p = explain::plan(drv, &q, false).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(!p.analyzed, "{name}");
        let scan = p
            .nodes
            .iter()
            .find(|n| n.rel.as_ref().is_some_and(|r| r.name == sb.bare("orders")))
            .unwrap_or_else(|| panic!("{name}: no orders table node\n{}", p.raw));
        let st = p.stats_of(scan).unwrap_or_else(|| panic!("{name}: no table statistics: {:?}", p.tables));
        assert_eq!(st.schema, sb.schema(), "{name}");
        assert!(st.columns.iter().any(|c| c == "status") && st.rows.is_some(), "{name}: {st:?}");
        assert!(st.indexes.iter().any(|i| i.primary), "{name}: {st:?}");

        // with execution: time (except MySQL 5.7 — there an estimate with an explanation) and an index tip on status
        let p = explain::plan(drv, &q, true).unwrap_or_else(|e| panic!("{name}: {e}"));
        if srv == Srv::My57 {
            assert!(!p.analyzed && !p.notes.is_empty(), "{name}: {:?}", p.notes);
        } else {
            assert!(p.analyzed && p.total_time().is_some_and(|t| t > 0.0), "{name}\n{}", p.raw);
        }
        let index_tip = p.tips.iter().find(|t| t.fix.as_deref().is_some_and(|f| f.starts_with("CREATE INDEX") && f.contains("(status)")));
        assert!(index_tip.is_some(), "{name}: {:#?}\n{}", p.tips, p.raw);

        // ANALYZE of a write statement: the data does not change, no transaction is left
        let del = format!("DELETE FROM {ord} WHERE status = 'new'");
        let p = explain::plan(drv, &del, true).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(p.analyzed, pg, "{name}: in MySQL the write is not executed just for the plan");
        assert!(!p.notes.is_empty(), "{name}");
        assert_eq!(count(drv, &format!("SELECT COUNT(*) FROM {ord}")), "20000", "{name}");
        assert!(!drv.in_transaction().unwrap(), "{name}");

        // in the user's transaction: it stays open, its changes are in place
        exec(drv, "BEGIN");
        exec(drv, &format!("INSERT INTO {cust} VALUES (1000, 'tx')"));
        explain::plan(drv, &del, true).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(drv.in_transaction().unwrap(), "{name}");
        assert_eq!(count(drv, &format!("SELECT COUNT(*) FROM {cust} WHERE id = 1000")), "1", "{name}");
        assert_eq!(count(drv, &format!("SELECT COUNT(*) FROM {ord}")), "20000", "{name}");
        if pg {
            // a query error does not break the user's transaction (everything ran inside a savepoint)
            assert!(explain::plan(drv, "SELECT * FROM nowhere_at_all", false).is_err());
            assert_eq!(count(drv, "SELECT 1"), "1", "{name}");
        }
        exec(drv, "ROLLBACK");
        assert_eq!(count(drv, &format!("SELECT COUNT(*) FROM {cust} WHERE id = 1000")), "0", "{name}");

        // before and after the index: the orders access path changed, the index tip disappeared
        let before = explain::plan(drv, &q, true).unwrap_or_else(|e| panic!("{name}: {e}"));
        exec(drv, &format!("CREATE INDEX it_explain_status ON {ord} (status)"));
        analyze_tables(drv);
        let after = explain::plan(drv, &q, true).unwrap_or_else(|e| panic!("{name}: {e}"));
        let changes = crate::explain::access_changes(&before, &after);
        assert!(changes.iter().any(|(t, _, _)| *t == sb.bare("orders")), "{name}: {changes:?}\n{}", after.raw);
        assert!(
            !after.tips.iter().any(|t| t.fix.as_deref().is_some_and(|f| f.starts_with("CREATE INDEX") && f.contains("(status)"))),
            "{name}: {:#?}",
            after.tips
        );

        eprintln!("OK   {name}: plan — estimate, execution, index tip, write rollback, user transaction, comparison ({changes:?})");
        sb.drop_all(drv);
    }
}
