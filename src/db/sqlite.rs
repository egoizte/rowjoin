use super::{
    Canceller, Cell, ColumnInfo, Driver, ForeignKey, Generated, IndexInfo, ResultSet, TableInfo, TableKind, TriggerInfo, bytes_preview, err,
};
use crate::sql::{self, Dialect};
use rusqlite::{Connection, types::ValueRef};

pub struct SqliteDriver {
    conn: Connection,
}

impl SqliteDriver {
    /// `read_only` — the file is opened read-only (and is not created if it does not exist).
    pub fn open(path: &str, read_only: bool) -> Result<Self, String> {
        use rusqlite::OpenFlags;
        let path = path.trim();
        let conn = if path.is_empty() || path == ":memory:" {
            Connection::open_in_memory()
        } else if read_only {
            Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NO_MUTEX)
        } else {
            Connection::open(path)
        }
        .map_err(err)?;
        Ok(Self { conn })
    }

    fn q(s: &str) -> String {
        sql::quote_ident(Dialect::Sqlite, s)
    }
}

fn format_real(f: f64) -> String {
    if f.is_finite() && f.fract() == 0.0 && f.abs() < 1e15 { format!("{f:.1}") } else { f.to_string() }
}

fn to_cell(v: ValueRef<'_>) -> Cell {
    match v {
        ValueRef::Null => None,
        ValueRef::Integer(i) => Some(i.to_string()),
        ValueRef::Real(f) => Some(format_real(f)),
        ValueRef::Text(t) => Some(String::from_utf8_lossy(t).into_owned()),
        ValueRef::Blob(b) => Some(bytes_preview(b)),
    }
}

fn is_dml(sql: &str) -> bool {
    matches!(sql::first_keyword(sql).as_str(), "INSERT" | "UPDATE" | "DELETE" | "REPLACE" | "WITH")
}

/// When a trigger fires, from the CREATE TRIGGER text: "BEFORE INSERT", "AFTER UPDATE OF price".
/// Without BEFORE / AFTER / INSTEAD OF, SQLite treats the trigger as BEFORE.
fn trigger_event(create: &str) -> String {
    let toks = sql::tokenize(create, Dialect::Sqlite);
    let words: Vec<String> = toks
        .iter()
        .filter(|t| !matches!(t.kind, sql::Tok::Space | sql::Tok::LineComment | sql::Tok::BlockComment))
        .map(|t| if t.kind == sql::Tok::Word { create[t.start..t.end].to_ascii_uppercase() } else { String::new() })
        .collect();
    let Some(ev) = words.iter().position(|w| matches!(w.as_str(), "INSERT" | "UPDATE" | "DELETE")) else { return String::new() };
    let timing = match ev.checked_sub(1).map(|i| words[i].as_str()) {
        Some("BEFORE") => "BEFORE",
        Some("AFTER") => "AFTER",
        Some("OF") => "INSTEAD OF",
        _ => "BEFORE",
    };
    format!("{timing} {}", words[ev])
}

impl Driver for SqliteDriver {
    fn dialect(&self) -> Dialect {
        Dialect::Sqlite
    }
    fn server_version(&mut self) -> String {
        format!("SQLite {}", rusqlite::version())
    }

    fn execute(&mut self, sql: &str, skip: usize, max_rows: usize) -> Result<ResultSet, String> {
        let mut stmt = self.conn.prepare(sql).map_err(err)?;
        let ncols = stmt.column_count();
        let mut rs = ResultSet::default();
        if ncols == 0 {
            stmt.raw_execute().map_err(err)?;
            if is_dml(sql) {
                rs.affected = Some(self.conn.changes());
            }
            return Ok(rs);
        }
        rs.columns = stmt.column_names().map(String::from).collect();
        let mut rows = stmt.query([]).map_err(err)?;
        let mut skipped = 0usize;
        while let Some(row) = rows.next().map_err(err)? {
            if skipped < skip {
                skipped += 1;
                continue;
            }
            if rs.rows.len() >= max_rows {
                rs.truncated = true;
                break;
            }
            let mut out = Vec::with_capacity(ncols);
            for i in 0..ncols {
                out.push(to_cell(row.get_ref(i).map_err(err)?));
            }
            rs.rows.push(out);
        }
        Ok(rs)
    }

    fn count_rows(&mut self, sql: &str) -> Result<u64, String> {
        if !sql::is_row_query(sql) {
            return Err(t!("db-not-countable"));
        }
        // SQLite runs in-process: just walk the rows without storing them.
        let mut stmt = self.conn.prepare(sql).map_err(err)?;
        let mut rows = stmt.query([]).map_err(err)?;
        let mut n = 0u64;
        while rows.next().map_err(err)?.is_some() {
            n += 1;
        }
        Ok(n)
    }

    fn schemas(&mut self) -> Result<Vec<String>, String> {
        let rs = self.execute("PRAGMA database_list", 0, usize::MAX)?;
        Ok(rs.rows.into_iter().filter_map(|r| r.get(1).cloned().flatten()).filter(|n| n != "temp").collect())
    }

    fn default_schema(&mut self) -> Option<String> {
        Some("main".into())
    }

    fn tables(&mut self, schema: &str) -> Result<Vec<TableInfo>, String> {
        let q = format!(
            "SELECT name, type FROM {}.sqlite_master WHERE type IN ('table','view') \
             ORDER BY name LIKE 'sqlite\\_%' ESCAPE '\\', name",
            Self::q(schema)
        );
        let rs = self.execute(&q, 0, usize::MAX)?;
        Ok(rs
            .rows
            .into_iter()
            .map(|r| {
                let name = r[0].clone().unwrap_or_default();
                let kind = if name.starts_with("sqlite_") {
                    TableKind::System
                } else if r[1].as_deref() == Some("view") {
                    TableKind::View
                } else {
                    TableKind::Table
                };
                TableInfo { name, kind }
            })
            .collect())
    }

    fn columns(&mut self, schema: &str, table: &str) -> Result<Vec<ColumnInfo>, String> {
        // cid, name, type, notnull, dflt_value, pk, hidden. table_info does not show computed columns,
        // but SELECT * returns them — then the result columns would not match the table columns.
        // hidden: 1 — a hidden column of a virtual table (absent from SELECT *), 2 and 3 — computed
        let q = format!("PRAGMA {}.table_xinfo({})", Self::q(schema), Self::q(table));
        let rs = self.execute(&q, 0, usize::MAX)?;
        let rows: Vec<Vec<Cell>> = rs.rows.into_iter().filter(|r| r.get(6).and_then(|h| h.as_deref()) != Some("1")).collect();
        // INTEGER PRIMARY KEY is an alias for rowid: without a value SQLite assigns the next number itself
        // (except for WITHOUT ROWID tables: there the key is required).
        let pks: Vec<&Vec<Cell>> = rows.iter().filter(|r| r[5].as_deref().is_some_and(|p| p != "0")).collect();
        let rowid_alias = match pks.as_slice() {
            [pk] if pk[2].as_deref().is_some_and(|t| t.eq_ignore_ascii_case("INTEGER")) => {
                let wr: Option<i64> =
                    self.conn.query_row("SELECT wr FROM pragma_table_list WHERE schema = ?1 AND name = ?2", [schema, table], |row| row.get(0)).ok();
                (wr == Some(0)).then(|| pk[1].clone().unwrap_or_default())
            }
            _ => None,
        };
        Ok(rows
            .into_iter()
            .map(|r| {
                let name = r[1].clone().unwrap_or_default();
                let generated = if matches!(r.get(6).and_then(|h| h.as_deref()), Some("2" | "3")) {
                    Generated::Computed
                } else if rowid_alias.as_deref() == Some(name.as_str()) {
                    Generated::Counter
                } else {
                    Generated::No
                };
                ColumnInfo {
                    data_type: r[2].clone().unwrap_or_default(),
                    nullable: r[3].as_deref() == Some("0"),
                    default: r[4].clone(),
                    primary_key: r[5].as_deref().is_some_and(|p| p != "0"),
                    enum_values: Vec::new(),
                    generated,
                    name,
                }
            })
            .collect())
    }

    fn foreign_keys(&mut self, schema: &str, table: &str) -> Result<Vec<ForeignKey>, String> {
        // Keys of all tables in the schema where the table is either side of the relationship (references can only be within a schema).
        let lit = |s: &str| sql::quote_literal(Dialect::Sqlite, s);
        let q = format!(
            "SELECT m.name, f.id, f.\"table\", f.\"from\", f.\"to\" FROM {}.sqlite_master m \
             JOIN pragma_foreign_key_list(m.name, {}) f \
             WHERE m.type = 'table' AND (m.name = {t} COLLATE NOCASE OR f.\"table\" = {t} COLLATE NOCASE) \
             ORDER BY m.name, f.id, f.seq",
            Self::q(schema),
            lit(schema),
            t = lit(table)
        );
        let rs = self.execute(&q, 0, usize::MAX)?;
        let mut out: Vec<(String, ForeignKey)> = Vec::new();
        for r in rs.rows {
            let v = |i: usize| r.get(i).cloned().flatten();
            let (owner, id) = (v(0).unwrap_or_default(), v(1).unwrap_or_default());
            let to = v(4);
            match out.last_mut() {
                Some((key, fk)) if *key == format!("{owner}\u{1}{id}") => {
                    fk.columns.push(v(3).unwrap_or_default());
                    fk.ref_columns.extend(to);
                }
                _ => out.push((
                    format!("{owner}\u{1}{id}"),
                    ForeignKey {
                        name: format!("fk_{owner}_{id}"),
                        schema: schema.to_string(),
                        table: owner,
                        columns: vec![v(3).unwrap_or_default()],
                        ref_schema: schema.to_string(),
                        ref_table: v(2).unwrap_or_default(),
                        ref_columns: to.into_iter().collect(),
                    },
                )),
            }
        }
        let mut keys: Vec<ForeignKey> = out.into_iter().map(|(_, fk)| fk).collect();
        // REFERENCES t without columns is a reference to the primary key of t.
        for fk in keys.iter_mut().filter(|fk| fk.ref_columns.is_empty()) {
            let q = format!("PRAGMA {}.table_info({})", Self::q(schema), Self::q(&fk.ref_table));
            let mut pk: Vec<(i64, String)> = self
                .execute(&q, 0, usize::MAX)?
                .rows
                .into_iter()
                .filter_map(|r| Some((r.get(5)?.as_deref()?.parse::<i64>().ok().filter(|&n| n > 0)?, r.get(1)?.clone()?)))
                .collect();
            pk.sort();
            fk.ref_columns = pk.into_iter().map(|(_, c)| c).collect();
        }
        Ok(keys.into_iter().filter(|fk| !fk.columns.is_empty() && fk.columns.len() == fk.ref_columns.len()).collect())
    }

    fn is_base_table(&mut self, schema: &str, table: &str) -> Result<bool, String> {
        let kind: Option<String> = self
            .conn
            .query_row("SELECT type FROM pragma_table_list WHERE schema = ?1 AND name = ?2 COLLATE NOCASE", [schema, table], |row| row.get(0))
            .ok();
        Ok(kind.as_deref() == Some("table"))
    }

    fn ddl(&mut self, schema: &str, table: &str) -> Result<String, String> {
        let q = format!(
            "SELECT sql FROM {}.sqlite_master WHERE tbl_name = {} AND sql IS NOT NULL \
             ORDER BY type NOT IN ('table','view'), name",
            Self::q(schema),
            sql::quote_literal(Dialect::Sqlite, table)
        );
        let rs = self.execute(&q, 0, usize::MAX)?;
        let parts: Vec<String> = rs.rows.into_iter().filter_map(|r| r[0].clone()).map(|s| format!("{s};")).collect();
        if parts.is_empty() {
            return Err(t!("db-ddl-not-found", table = table.to_string()));
        }
        Ok(parts.join("\n\n"))
    }

    fn indexes(&mut self, schema: &str, table: &str) -> Result<Vec<IndexInfo>, String> {
        let lit = |s: &str| sql::quote_literal(Dialect::Sqlite, s);
        let q = format!("SELECT name, \"unique\", origin FROM pragma_index_list({}, {}) ORDER BY origin <> 'pk', name", lit(table), lit(schema));
        let list = self.execute(&q, 0, usize::MAX)?.rows;
        let mut out = Vec::new();
        for r in list {
            let name = r[0].clone().unwrap_or_default();
            // `name` is empty for an expression column (and for rowid).
            let q = format!("SELECT name FROM pragma_index_info({}, {}) ORDER BY seqno", lit(&name), lit(schema));
            let columns =
                self.execute(&q, 0, usize::MAX)?.rows.into_iter().map(|c| c[0].clone().unwrap_or_else(|| t!("db-index-expression"))).collect();
            out.push(IndexInfo { primary: r[2].as_deref() == Some("pk"), unique: r[1].as_deref() == Some("1"), columns, name });
        }
        // INTEGER PRIMARY KEY is the rowid itself; such a key has no separate index.
        if !out.iter().any(|i| i.primary) {
            let q = format!("SELECT name FROM pragma_table_info({}, {}) WHERE pk > 0 ORDER BY pk", lit(table), lit(schema));
            let pk: Vec<String> = self.execute(&q, 0, usize::MAX)?.rows.into_iter().filter_map(|r| r[0].clone()).collect();
            if !pk.is_empty() {
                out.insert(0, IndexInfo { name: "PRIMARY KEY".into(), columns: pk, unique: true, primary: true });
            }
        }
        Ok(out)
    }

    fn triggers(&mut self, schema: &str, table: &str) -> Result<Vec<TriggerInfo>, String> {
        let q = format!(
            "SELECT name, sql FROM {}.sqlite_master WHERE type = 'trigger' AND tbl_name = {} COLLATE NOCASE ORDER BY name",
            Self::q(schema),
            sql::quote_literal(Dialect::Sqlite, table)
        );
        Ok(self
            .execute(&q, 0, usize::MAX)?
            .rows
            .into_iter()
            .map(|r| {
                let source = r[1].clone().unwrap_or_default();
                TriggerInfo { name: r[0].clone().unwrap_or_default(), event: trigger_event(&source), source: format!("{};", source.trim_end()) }
            })
            .collect())
    }

    fn canceller(&self) -> Canceller {
        let h = self.conn.get_interrupt_handle();
        Canceller::new(move || h.interrupt())
    }

    fn in_transaction(&mut self) -> Result<bool, String> {
        Ok(!self.conn.is_autocommit())
    }

    fn resolve_schema(&mut self, table: &str) -> Result<String, String> {
        // temp, main, then attached databases in ATTACH order.
        self.conn
            .query_row(
                "SELECT t.schema FROM pragma_table_list t JOIN pragma_database_list d ON d.name = t.schema
             WHERE t.name = ?1 COLLATE NOCASE ORDER BY (t.schema = 'temp') DESC, d.seq LIMIT 1",
                [table],
                |row| row.get(0),
            )
            .map_err(err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trigger_timing_comes_from_its_text() {
        assert_eq!(trigger_event("CREATE TRIGGER t AFTER INSERT ON a BEGIN SELECT 1; END"), "AFTER INSERT");
        assert_eq!(trigger_event("create temp trigger if not exists \"after\" update of x on a begin select 1; end"), "BEFORE UPDATE");
        assert_eq!(trigger_event("CREATE TRIGGER v_ins INSTEAD OF DELETE ON v BEGIN SELECT 1; END"), "INSTEAD OF DELETE");
        assert_eq!(trigger_event("CREATE TRIGGER before_x BEFORE DELETE ON a BEGIN SELECT 1; END"), "BEFORE DELETE");
    }

    #[test]
    fn indexes_keys_and_triggers_of_a_table() {
        let mut d = SqliteDriver::open(":memory:", false).unwrap();
        for q in [
            "CREATE TABLE a (id INTEGER PRIMARY KEY, code TEXT UNIQUE, x INT, y INT)",
            "CREATE INDEX a_xy ON a (x, y)",
            "CREATE INDEX a_expr ON a (lower(code))",
            "CREATE TABLE b (k1 TEXT, k2 TEXT, PRIMARY KEY (k1, k2))",
            "CREATE TRIGGER a_ins AFTER INSERT ON a BEGIN SELECT 1; END",
            "CREATE TRIGGER a_upd BEFORE UPDATE OF x ON a BEGIN SELECT 1; END",
        ] {
            d.execute(q, 0, usize::MAX).unwrap();
        }
        let idx = d.indexes("main", "a").unwrap();
        let got: Vec<(&str, Vec<&str>, bool, bool)> =
            idx.iter().map(|i| (i.name.as_str(), i.columns.iter().map(String::as_str).collect(), i.unique, i.primary)).collect();
        let expr = t!("db-index-expression");
        assert_eq!(
            got,
            vec![
                ("PRIMARY KEY", vec!["id"], true, true),
                ("a_expr", vec![expr.as_str()], false, false),
                ("a_xy", vec!["x", "y"], false, false),
                ("sqlite_autoindex_a_1", vec!["code"], true, false),
            ]
        );
        let idx = d.indexes("main", "b").unwrap();
        assert_eq!(idx.len(), 1);
        assert!(idx[0].primary && idx[0].unique && idx[0].columns == ["k1", "k2"], "{idx:?}");

        let tr = d.triggers("main", "A").unwrap();
        let got: Vec<(&str, &str)> = tr.iter().map(|t| (t.name.as_str(), t.event.as_str())).collect();
        assert_eq!(got, vec![("a_ins", "AFTER INSERT"), ("a_upd", "BEFORE UPDATE")]);
        assert!(tr[0].source.starts_with("CREATE TRIGGER a_ins") && tr[0].source.ends_with("END;"));
    }
}
