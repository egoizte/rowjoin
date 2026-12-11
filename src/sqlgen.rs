//! Template queries from the tree: INSERT / UPDATE / DELETE over a table's columns, a function call, the next value
//! of a sequence. Values are placeholders based on the column type: they still need to be replaced.

use crate::db::{ColumnInfo, Generated, RoutineInfo, RoutineKind};
use crate::edit::{self, ValueKind};
use crate::sql::{self, Dialect};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Template {
    Insert,
    Update,
    Delete,
}

impl Template {
    pub const ALL: [Template; 3] = [Template::Insert, Template::Update, Template::Delete];

    pub fn label(self) -> &'static str {
        match self {
            Template::Insert => "SQL: INSERT …",
            Template::Update => "SQL: UPDATE …",
            Template::Delete => "SQL: DELETE …",
        }
    }
}

/// Object name for a query: the schema is omitted if it is the default schema; quotes only where needed.
pub fn object_name(d: Dialect, schema: &str, name: &str, default_schema: Option<&str>) -> String {
    if schema.is_empty() || default_schema == Some(schema) {
        edit::ident(d, name)
    } else {
        format!("{}.{}", edit::ident(d, schema), edit::ident(d, name))
    }
}

/// Placeholder value for a column. `insert`: DEFAULT for a column with a default value, NULL for a nullable one.
fn placeholder(d: Dialect, c: &ColumnInfo, insert: bool) -> String {
    if insert && c.default.is_some() {
        return "DEFAULT".into();
    }
    if insert && c.nullable {
        return "NULL".into();
    }
    match ValueKind::classify(d, &c.data_type, &c.enum_values) {
        ValueKind::Int | ValueKind::Decimal => "0".into(),
        ValueKind::Bool if d == Dialect::Sqlite => "0".into(),
        ValueKind::Bool => "false".into(),
        ValueKind::Date => "CURRENT_DATE".into(),
        ValueKind::Time => "CURRENT_TIME".into(),
        ValueKind::DateTime => "CURRENT_TIMESTAMP".into(),
        ValueKind::Json => "'{}'".into(),
        ValueKind::Uuid if d == Dialect::Postgres => "gen_random_uuid()".into(),
        ValueKind::Enum(v) if !v.is_empty() => sql::quote_literal(d, &v[0]),
        _ => "''".into(),
    }
}

/// Columns that are written: the server assigns counters and computed columns.
fn writable(c: &ColumnInfo) -> bool {
    c.generated == Generated::No
}

/// Row condition: by the primary key, or by the first column if there is none.
fn where_clause(d: Dialect, cols: &[ColumnInfo]) -> String {
    let mut key: Vec<&ColumnInfo> = cols.iter().filter(|c| c.primary_key).collect();
    if key.is_empty() {
        key = cols.iter().take(1).collect();
    }
    let parts: Vec<String> = key.iter().map(|c| format!("{} = {}", edit::ident(d, &c.name), placeholder(d, c, false))).collect();
    if parts.is_empty() { "WHERE 1 = 0".into() } else { format!("WHERE {}", parts.join("\n  AND ")) }
}

pub fn table_template(d: Dialect, name: &str, cols: &[ColumnInfo], kind: Template) -> String {
    match kind {
        Template::Insert => {
            // in SQLite, DEFAULT is not written in VALUES: such columns are simply not listed
            let list: Vec<&ColumnInfo> = cols.iter().filter(|c| writable(c) && !(d == Dialect::Sqlite && c.default.is_some())).collect();
            if list.is_empty() {
                return format!("INSERT INTO {name} DEFAULT VALUES;");
            }
            let names: Vec<String> = list.iter().map(|c| edit::ident(d, &c.name)).collect();
            let values: Vec<String> = list.iter().map(|c| placeholder(d, c, true)).collect();
            if list.len() <= 3 {
                return format!("INSERT INTO {name} ({})\nVALUES ({});", names.join(", "), values.join(", "));
            }
            // long list: one value per line, with the column it belongs to next to it
            let w = values.iter().map(|v| v.chars().count()).max().unwrap_or(0) + 1;
            let lines: Vec<String> = list
                .iter()
                .zip(&values)
                .enumerate()
                .map(|(i, (c, v))| {
                    let v = if i + 1 < list.len() { format!("{v},") } else { v.clone() };
                    format!("    {v:<w$} -- {} {}", c.name, c.data_type.to_lowercase())
                })
                .collect();
            format!("INSERT INTO {name} (\n    {}\n) VALUES (\n{}\n);", names.join(",\n    "), lines.join("\n"))
        }
        Template::Update => {
            let set: Vec<String> = cols
                .iter()
                .filter(|c| writable(c) && !c.primary_key)
                .map(|c| format!("{} = {}", edit::ident(d, &c.name), placeholder(d, c, false)))
                .collect();
            let set = if set.is_empty() { "-- ?".to_string() } else { set.join(",\n    ") };
            format!("UPDATE {name}\nSET {set}\n{};", where_clause(d, cols))
        }
        Template::Delete => format!("DELETE FROM {name}\n{};", where_clause(d, cols)),
    }
}

/// Top-level comma-separated arguments: `a numeric(10,2), b text` is two arguments.
fn split_args(args: &str) -> Vec<String> {
    let mut out = Vec::new();
    let (mut depth, mut cur) = (0i32, String::new());
    for ch in args.chars() {
        match ch {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                out.push(std::mem::take(&mut cur).trim().to_string());
                continue;
            }
            _ => {}
        }
        cur.push(ch);
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim().to_string());
    }
    out
}

/// Function or procedure call: `SELECT f(NULL /* a integer */);`, `CALL p(…);`.
pub fn call(d: Dialect, name: &str, r: &RoutineInfo) -> String {
    let args: Vec<String> = split_args(&r.args)
        .into_iter()
        // A function's OUT argument is not passed (a PostgreSQL procedure has it in the call)
        .filter(|a| !(r.kind == RoutineKind::Function && a.to_ascii_uppercase().starts_with("OUT ")))
        .map(|a| format!("NULL /* {} */", a.replace("*/", "* /")))
        .collect();
    let args = args.join(", ");
    match r.kind {
        RoutineKind::Procedure => format!("CALL {name}({args});"),
        // a function returning a set of rows is read as a table
        RoutineKind::Function if d == Dialect::Postgres && (r.returns.starts_with("SETOF ") || r.returns.starts_with("TABLE(")) => {
            format!("SELECT *\nFROM {name}({args});")
        }
        RoutineKind::Function => format!("SELECT {name}({args});"),
    }
}

/// The next value of a sequence.
pub fn next_value(d: Dialect, name: &str) -> String {
    match d {
        Dialect::Postgres => format!("SELECT nextval({});", sql::quote_literal(d, name)),
        _ => format!("SELECT NEXTVAL({name});"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(name: &str, t: &str, pk: bool, nullable: bool, default: Option<&str>, generated: Generated) -> ColumnInfo {
        ColumnInfo {
            name: name.into(),
            data_type: t.into(),
            nullable,
            default: default.map(Into::into),
            primary_key: pk,
            enum_values: Vec::new(),
            generated,
        }
    }

    fn orders() -> Vec<ColumnInfo> {
        vec![
            col("id", "integer", true, false, Some("nextval('orders_id_seq'::regclass)"), Generated::Counter),
            col("customer_id", "integer", false, false, None, Generated::No),
            col("status", "text", false, false, Some("'new'::text"), Generated::No),
            col("note", "text", false, true, None, Generated::No),
            col("created_at", "timestamp with time zone", false, false, None, Generated::No),
            col("total", "numeric(10,2)", false, false, None, Generated::Computed),
        ]
    }

    #[test]
    fn names_skip_the_default_schema_and_quote_only_when_needed() {
        let pg = Dialect::Postgres;
        assert_eq!(object_name(pg, "public", "orders", Some("public")), "orders");
        assert_eq!(object_name(pg, "audit", "Log", Some("public")), "audit.\"Log\"");
        assert_eq!(object_name(Dialect::MySql, "shop", "order", None), "shop.`order`");
    }

    #[test]
    fn insert_lists_what_the_server_does_not_assign() {
        let pg = Dialect::Postgres;
        let short = &orders()[..4];
        assert_eq!(
            table_template(pg, "orders", short, Template::Insert),
            "INSERT INTO orders (customer_id, status, note)\nVALUES (0, DEFAULT, NULL);"
        );
        assert_eq!(
            table_template(pg, "orders", &orders(), Template::Insert),
            "INSERT INTO orders (\n    customer_id,\n    status,\n    note,\n    created_at\n) VALUES (\n    \
             0,                 -- customer_id integer\n    \
             DEFAULT,           -- status text\n    \
             NULL,              -- note text\n    \
             CURRENT_TIMESTAMP  -- created_at timestamp with time zone\n);"
        );
        // SQLite does not understand DEFAULT in VALUES — do not list the column with a default
        let lite = vec![col("id", "INTEGER", true, false, None, Generated::Counter), col("flag", "BOOLEAN", false, false, Some("0"), Generated::No)];
        assert_eq!(table_template(Dialect::Sqlite, "t", &lite, Template::Insert), "INSERT INTO t DEFAULT VALUES;");
    }

    #[test]
    fn update_and_delete_find_the_row_by_key() {
        let pg = Dialect::Postgres;
        assert_eq!(
            table_template(pg, "orders", &orders(), Template::Update),
            "UPDATE orders\nSET customer_id = 0,\n    status = '',\n    note = '',\n    created_at = CURRENT_TIMESTAMP\nWHERE id = 0;"
        );
        assert_eq!(table_template(pg, "orders", &orders(), Template::Delete), "DELETE FROM orders\nWHERE id = 0;");
        let pair = vec![col("a", "text", true, false, None, Generated::No), col("b", "int", true, false, None, Generated::No)];
        assert_eq!(table_template(Dialect::MySql, "m", &pair, Template::Delete), "DELETE FROM m\nWHERE a = ''\n  AND b = 0;");
        // without a key — by the first column
        let nokey = vec![col("page", "text", false, true, None, Generated::No)];
        assert_eq!(table_template(pg, "visits", &nokey, Template::Delete), "DELETE FROM visits\nWHERE page = '';");
    }

    #[test]
    fn calls_pass_a_placeholder_per_argument() {
        let f =
            |kind, args: &str, returns: &str| RoutineInfo { name: "f".into(), kind, args: args.into(), returns: returns.into(), id: String::new() };
        let pg = Dialect::Postgres;
        assert_eq!(
            call(pg, "f", &f(RoutineKind::Function, "a numeric(10,2), b text", "numeric")),
            "SELECT f(NULL /* a numeric(10,2) */, NULL /* b text */);"
        );
        assert_eq!(call(pg, "f", &f(RoutineKind::Function, "", "SETOF orders")), "SELECT *\nFROM f();");
        assert_eq!(
            call(pg, "p", &f(RoutineKind::Procedure, "IN id integer, OUT n integer", "")),
            "CALL p(NULL /* IN id integer */, NULL /* OUT n integer */);"
        );
        assert_eq!(call(Dialect::MySql, "shop.f", &f(RoutineKind::Function, "x int", "int")), "SELECT shop.f(NULL /* x int */);");
        assert_eq!(next_value(pg, "audit.seq"), "SELECT nextval('audit.seq');");
        assert_eq!(next_value(Dialect::MySql, "shop.seq"), "SELECT NEXTVAL(shop.seq);");
    }
}
