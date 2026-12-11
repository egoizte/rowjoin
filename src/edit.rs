//! Editing results: column types, validation of entered values,
//! SQL literals and generation of UPDATE and DELETE by primary key, INSERT of new rows.

use crate::db::{Cell, ColumnInfo, Generated, ResultSet};
use crate::sql::{self, Dialect, Tok, Token};
use std::collections::{BTreeMap, BTreeSet};

/// The value type of a column: determines the cell editor and input validation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ValueKind {
    Int,
    Decimal,
    Bool,
    Date,
    Time,
    DateTime,
    Json,
    Uuid,
    Enum(Vec<String>),
    Text,
    /// Binary data arrives as a preview, so it isn't editable
    Binary,
}

impl ValueKind {
    /// The type from a database catalog column description (`integer`, `numeric(10,2)`, `tinyint(1)`, `enum('a','b')`…).
    pub fn classify(d: Dialect, data_type: &str, enum_values: &[String]) -> Self {
        if !enum_values.is_empty() {
            return ValueKind::Enum(enum_values.to_vec());
        }
        if let Some(v) = parse_mysql_enum(data_type) {
            return ValueKind::Enum(v);
        }
        let t = data_type.trim().to_ascii_lowercase();
        let base = t.split(['(', ' ']).next().unwrap_or("");
        match base {
            "bool" | "boolean" => ValueKind::Bool,
            "tinyint" if d == Dialect::MySql && t.starts_with("tinyint(1)") => ValueKind::Bool,
            "int" | "integer" | "bigint" | "smallint" | "tinyint" | "mediumint" | "int2" | "int4" | "int8" | "serial" | "bigserial"
            | "smallserial" | "serial2" | "serial4" | "serial8" | "year" => ValueKind::Int,
            "numeric" | "decimal" | "dec" | "fixed" | "real" | "double" | "float" | "float4" | "float8" => ValueKind::Decimal,
            "date" => ValueKind::Date,
            "time" | "timetz" => ValueKind::Time,
            "timestamp" | "timestamptz" | "datetime" => ValueKind::DateTime,
            "json" | "jsonb" => ValueKind::Json,
            "uuid" => ValueKind::Uuid,
            "blob" | "tinyblob" | "mediumblob" | "longblob" | "binary" | "varbinary" | "bit" if d != Dialect::Postgres => ValueKind::Binary,
            // MySQL spatial types arrive in an internal binary form (SRID + WKB)
            "geometry" | "point" | "linestring" | "polygon" | "multipoint" | "multilinestring" | "multipolygon" | "geometrycollection"
            | "geomcollection"
                if d == Dialect::MySql =>
            {
                ValueKind::Binary
            }
            _ => ValueKind::Text,
        }
    }

    pub fn is_numeric(&self) -> bool {
        matches!(self, ValueKind::Int | ValueKind::Decimal)
    }

    /// The value is picked from a list rather than typed as text.
    pub fn is_choice(&self) -> bool {
        matches!(self, ValueKind::Bool | ValueKind::Enum(_))
    }

    pub fn label(&self) -> String {
        match self {
            ValueKind::Int => t!("value-kind-int"),
            ValueKind::Decimal => t!("value-kind-decimal"),
            ValueKind::Bool => t!("value-kind-bool"),
            ValueKind::Date => t!("value-kind-date"),
            ValueKind::Time => t!("value-kind-time"),
            ValueKind::DateTime => t!("value-kind-datetime"),
            ValueKind::Json => "JSON".into(),
            ValueKind::Uuid => "UUID".into(),
            ValueKind::Enum(_) => t!("value-kind-enum"),
            ValueKind::Text => t!("value-kind-text"),
            ValueKind::Binary => t!("value-kind-binary"),
        }
    }

    /// Hint in an empty editor field.
    pub fn hint(&self) -> String {
        match self {
            ValueKind::Int => t!("value-hint-int"),
            ValueKind::Decimal => t!("value-hint-decimal"),
            ValueKind::Date => t!("value-hint-date"),
            ValueKind::Time => t!("value-hint-time"),
            ValueKind::DateTime => t!("value-hint-datetime"),
            ValueKind::Json => "JSON".into(),
            ValueKind::Uuid => "xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx".into(),
            _ => String::new(),
        }
    }
}

/// `enum('new','reserved')` from MySQL COLUMN_TYPE → list of values.
fn parse_mysql_enum(t: &str) -> Option<Vec<String>> {
    let t = t.trim();
    if !t.get(..5)?.eq_ignore_ascii_case("enum(") || !t.ends_with(')') {
        return None;
    }
    let inner = &t[5..t.len() - 1];
    let mut out = Vec::new();
    let mut chars = inner.chars().peekable();
    loop {
        while chars.peek().is_some_and(|c| *c == ',' || c.is_whitespace()) {
            chars.next();
        }
        if chars.next()? != '\'' {
            return None;
        }
        let mut v = String::new();
        loop {
            match chars.next()? {
                '\'' if chars.peek() == Some(&'\'') => {
                    chars.next();
                    v.push('\'');
                }
                '\'' => break,
                '\\' => v.push(chars.next()?),
                c => v.push(c),
            }
        }
        out.push(v);
        if chars.peek().is_none() {
            return Some(out);
        }
    }
}

/// How the database shows a boolean (that's also how it's stored in the cell after editing).
pub fn bool_repr(d: Dialect, b: bool) -> &'static str {
    match (d, b) {
        (Dialect::Postgres, true) => "t",
        (Dialect::Postgres, false) => "f",
        (_, true) => "1",
        (_, false) => "0",
    }
}

pub fn bool_value(s: &str) -> Option<bool> {
    match s.trim().to_lowercase().as_str() {
        "t" | "true" | "1" | "y" | "yes" | "on" | "да" => Some(true),
        "f" | "false" | "0" | "n" | "no" | "off" | "нет" => Some(false),
        _ => None,
    }
}

fn digits(s: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())
}

fn is_date(s: &str) -> bool {
    let p: Vec<&str> = s.split('-').collect();
    p.len() == 3 && digits(p[0], 4, 4) && digits(p[1], 1, 2) && digits(p[2], 1, 2)
}

/// `HH:MM[:SS[.frac]]` and possibly a time zone at the end.
/// A sign and up to three hour digits are for TIME in MySQL (range -838:59:59 to 838:59:59); the server checks the range.
fn is_time(s: &str) -> bool {
    let s = s.strip_prefix('-').unwrap_or(s);
    let end = s.find(|c: char| !(c.is_ascii_digit() || c == ':' || c == '.')).unwrap_or(s.len());
    let (clock, tz) = s.split_at(end);
    let tz = tz.trim();
    // a sign with no digits ("12:00+") is an unfinished input, not a time zone
    let offset = |z: &str| z.len() > 1 && z.starts_with(['+', '-']) && z[1..].bytes().all(|b| b.is_ascii_digit() || b == b':');
    if !(tz.is_empty() || tz.eq_ignore_ascii_case("z") || offset(tz)) {
        return false;
    }
    let (hms, frac) = clock.split_once('.').unwrap_or((clock, ""));
    let p: Vec<&str> = hms.split(':').collect();
    (p.len() == 2 || p.len() == 3) && digits(p[0], 1, 3) && p[1..].iter().all(|x| digits(x, 2, 2)) && frac.bytes().all(|b| b.is_ascii_digit())
}

/// The date exists in the calendar. Needed for SQLite: there nothing else checks "2024-02-30"
/// (PostgreSQL and MySQL reject nonexistent dates themselves).
fn calendar_date(s: &str) -> bool {
    let p: Vec<u32> = s.split('-').filter_map(|x| x.parse().ok()).collect();
    let [y, m, d] = p[..] else { return false };
    (1..=days_in_month(y as i32, m)).contains(&d)
}

/// Days in a month accounting for leap years; 0 means there is no month with that number.
pub fn days_in_month(y: i32, m: u32) -> u32 {
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => 0,
    }
}

/// Time of day (hours 0–23, minutes and seconds 0–59) for SQLite, for the same reason.
fn clock_time(s: &str) -> bool {
    if s.starts_with('-') {
        return false;
    }
    let end = s.find(|c: char| !(c.is_ascii_digit() || c == ':')).unwrap_or(s.len());
    let p: Vec<u32> = s[..end].split(':').filter_map(|x| x.parse().ok()).collect();
    p.first().is_some_and(|&h| h <= 23) && p[1..].iter().all(|&x| x <= 59)
}

/// UUID: 32 hex digits in a row or in 8-4-4-4-12 groups. A dash in the wrong place is a
/// typo: SQLite and CHAR(36) in MySQL would store such a string as is.
fn is_uuid(s: &str) -> bool {
    let hex = |p: &str| p.bytes().all(|b| b.is_ascii_hexdigit());
    if s.len() == 32 {
        return hex(s);
    }
    let p: Vec<&str> = s.split('-').collect();
    p.len() == 5 && [8, 4, 4, 4, 12].iter().zip(&p).all(|(&n, x)| x.len() == n && hex(x))
}

/// "1,000": a comma and exactly three digits after it. This writes both a fraction (1,000 = 1) and a thousand
/// with a group separator (1,000 = 1000), so which number was meant can't be guessed.
fn ambiguous_comma(t: &str) -> bool {
    let body = t.strip_prefix(['-', '+']).unwrap_or(t);
    let Some((int, frac)) = body.split_once(',') else { return false };
    let all_digits = |x: &str| x.bytes().all(|b| b.is_ascii_digit());
    frac.len() == 3 && all_digits(frac) && (1..=3).contains(&int.len()) && all_digits(int) && !int.starts_with('0')
}

/// A number in a form that can be put into SQL without quotes.
fn is_plain_number(s: &str) -> bool {
    let s = s.strip_prefix(['-', '+']).unwrap_or(s);
    let (mant, exp) = match s.find(['e', 'E']) {
        Some(i) => (&s[..i], Some(&s[i + 1..])),
        None => (s, None),
    };
    let (int, frac) = mant.split_once('.').unwrap_or((mant, ""));
    let mant_ok = (!int.is_empty() || !frac.is_empty()) && int.bytes().all(|b| b.is_ascii_digit()) && frac.bytes().all(|b| b.is_ascii_digit());
    let exp_ok = exp.is_none_or(|e| {
        let e = e.strip_prefix(['-', '+']).unwrap_or(e);
        !e.is_empty() && e.bytes().all(|b| b.is_ascii_digit())
    });
    mant_ok && exp_ok
}

/// Validates the entered text and converts it to a cell value.
/// Empty input in a non-text column is NULL (if the column allows it).
pub fn parse_input(d: Dialect, kind: &ValueKind, nullable: bool, text: &str) -> Result<Cell, String> {
    let t = text.trim();
    // in SQLite nothing but the app checks dates and times
    let lite = d == Dialect::Sqlite;
    let empty = || {
        if nullable { Ok(None) } else { Err(t!("edit-required")) }
    };
    match kind {
        ValueKind::Text => Ok(Some(text.to_string())),
        ValueKind::Binary => Err(t!("edit-binary-readonly")),
        _ if t.is_empty() => empty(),
        ValueKind::Int => {
            let body = t.strip_prefix(['-', '+']).unwrap_or(t);
            // integer columns are no wider than 64 bits (BIGINT UNSIGNED is 20 digits); SQLite would silently turn
            // an oversized number into REAL with lost digits, so for it we use the exact INTEGER range
            let fits = digits(body, 1, 20) && (d != Dialect::Sqlite || t.parse::<i64>().is_ok());
            if fits { Ok(Some(t.trim_start_matches('+').to_string())) } else { Err(t!("edit-need-int")) }
        }
        ValueKind::Decimal => {
            if ambiguous_comma(t) {
                return Err(t!("edit-ambiguous-comma", value = t.to_string(), fraction = t.replace(',', "."), thousands = t.replace(',', "")));
            }
            // a comma as a decimal separator is familiar for the Russian keyboard layout
            let v = if t.contains(',') && !t.contains('.') { t.replace(',', ".") } else { t.to_string() };
            if is_plain_number(&v) || (d == Dialect::Postgres && ["nan", "infinity", "-infinity"].contains(&v.to_lowercase().as_str())) {
                Ok(Some(v))
            } else {
                Err(t!("edit-need-decimal"))
            }
        }
        ValueKind::Bool => match bool_value(t) {
            Some(b) => Ok(Some(bool_repr(d, b).to_string())),
            None => Err(t!("edit-need-bool")),
        },
        ValueKind::Date => {
            if (is_date(t) && (!lite || calendar_date(t)))
                || (d == Dialect::Postgres && ["infinity", "-infinity"].contains(&t.to_lowercase().as_str()))
            {
                Ok(Some(t.to_string()))
            } else {
                Err(t!("edit-need-date"))
            }
        }
        ValueKind::Time => {
            if is_time(t) && (!lite || clock_time(t)) {
                Ok(Some(t.to_string()))
            } else {
                Err(t!("edit-need-time"))
            }
        }
        ValueKind::DateTime => {
            let ok = match t.split_once([' ', 'T']) {
                Some((date, time)) => is_date(date) && is_time(time.trim()) && (!lite || (calendar_date(date) && clock_time(time.trim()))),
                None => {
                    (is_date(t) && (!lite || calendar_date(t)))
                        || (d == Dialect::Postgres && ["infinity", "-infinity", "now"].contains(&t.to_lowercase().as_str()))
                }
            };
            if ok { Ok(Some(t.to_string())) } else { Err(t!("edit-need-datetime")) }
        }
        ValueKind::Json => match serde_json::from_str::<serde_json::Value>(t) {
            Ok(_) => Ok(Some(t.to_string())),
            Err(e) => Err(t!("edit-bad-json", error = e.to_string())),
        },
        ValueKind::Uuid => {
            if is_uuid(t) {
                Ok(Some(t.to_lowercase()))
            } else {
                Err(t!("edit-need-uuid"))
            }
        }
        ValueKind::Enum(vals) => {
            if vals.iter().any(|v| v == t) {
                Ok(Some(t.to_string()))
            } else {
                Err(t!("edit-allowed-values", values = vals.join(", ")))
            }
        }
    }
}

/// The date at the start of a value, "YYYY-MM-DD…", for the date picker.
pub fn date_prefix(s: &str) -> Option<(i32, u32, u32)> {
    let d = s.trim().get(..10)?;
    let p: Vec<&str> = d.split('-').collect();
    if p.len() != 3 || !digits(p[0], 4, 4) || !digits(p[1], 2, 2) || !digits(p[2], 2, 2) {
        return None;
    }
    let (m, day) = (p[1].parse().ok()?, p[2].parse().ok()?);
    ((1..=12).contains(&m) && (1..=31).contains(&day)).then_some((p[0].parse().ok()?, m, day))
}

/// Time from a datetime value: hours, minutes, seconds and the "tail" (fractional seconds, time zone).
pub fn time_of(s: &str) -> (u32, u32, u32, String) {
    let t = s.trim().split_once([' ', 'T']).map_or("", |(_, t)| t.trim());
    let end = t.find(|c: char| !(c.is_ascii_digit() || c == ':')).unwrap_or(t.len());
    let (clock, rest) = t.split_at(end);
    let mut it = clock.split(':').map(|x| x.parse::<u32>().unwrap_or(0));
    let (h, m, sec) = (it.next().unwrap_or(0), it.next().unwrap_or(0), it.next().unwrap_or(0));
    (h.min(23), m.min(59), sec.min(59), rest.to_string())
}

/// A date-time value from the date picker (`time` is for datetime).
/// Fractional seconds and the time zone from the previous value `s` are preserved.
pub fn set_date_time(s: &str, (y, m, d): (i32, u32, u32), time: Option<(u32, u32, u32)>) -> String {
    let date = format!("{y:04}-{m:02}-{d:02}");
    match time {
        None => date,
        Some((h, mi, sec)) => format!("{date} {h:02}:{mi:02}:{sec:02}{}", time_of(s).3),
    }
}

/// A string literal that reads the same under any server settings.
/// The backslash is ambiguous: in PostgreSQL its meaning depends on standard_conforming_strings,
/// in MySQL on the NO_BACKSLASH_ESCAPES mode. So such strings are written in a form where its meaning is fixed.
fn text_literal(d: Dialect, s: &str) -> String {
    if s.contains('\\') {
        match d {
            // in E'...' the backslash is always an escape character, so double it
            Dialect::Postgres => {
                return format!("E'{}'", s.replace('\\', "\\\\").replace('\'', "''"));
            }
            // a hexadecimal string in utf8mb4 doesn't depend on the server mode
            Dialect::MySql => {
                return format!("_utf8mb4 X'{}'", s.bytes().map(|b| format!("{b:02X}")).collect::<String>());
            }
            _ => {}
        }
    }
    sql::quote_literal(d, s)
}

/// A floating-point column (real/double/float): its value can't be compared with a decimal literal.
fn is_float(data_type: &str) -> bool {
    let t = data_type.trim().to_ascii_lowercase();
    let base = t.split(['(', ' ']).next().unwrap_or("");
    matches!(base, "real" | "double" | "float" | "float4" | "float8")
}

/// MySQL compares a column with a literal by converting the literal to its type, which is
/// imprecise for FLOAT, and for dates strict mode rejects an UPDATE with a zero date in the condition (error 1292).
/// Such columns are compared as text, the same text shown in the grid.
fn mysql_compare_as_text(d: Dialect, data_type: &str) -> bool {
    let t = data_type.trim().to_ascii_lowercase();
    let base = t.split(['(', ' ']).next().unwrap_or("");
    d == Dialect::MySql && (is_float(data_type) || matches!(base, "date" | "datetime" | "timestamp"))
}

/// SQLite: a column with no declared type converts nothing, so the number 5 doesn't equal the literal '5',
/// even though both look like "5" in the grid. Such columns are compared as text.
fn sqlite_untyped(d: Dialect, data_type: &str) -> bool {
    d == Dialect::Sqlite && data_type.trim().is_empty()
}

/// SQL literal for a cell value.
pub fn literal(d: Dialect, kind: &ValueKind, v: &Cell) -> String {
    let Some(s) = v else { return "NULL".into() };
    match kind {
        ValueKind::Bool => match (bool_value(s), d) {
            (Some(b), Dialect::Postgres) => if b { "TRUE" } else { "FALSE" }.into(),
            (Some(b), _) => if b { "1" } else { "0" }.into(),
            (None, _) => text_literal(d, s),
        },
        ValueKind::Int | ValueKind::Decimal if is_plain_number(s.trim()) => s.trim().to_string(),
        _ => text_literal(d, s),
    }
}

/// An identifier without quotes when they aren't needed (like DataGrip), otherwise quoted.
pub fn ident(d: Dialect, s: &str) -> String {
    let word_char = |c: char| c == '_' || c.is_ascii_digit() || if d == Dialect::Postgres { c.is_ascii_lowercase() } else { c.is_ascii_alphabetic() };
    let simple = s.chars().next().is_some_and(|c| !c.is_ascii_digit() && word_char(c)) && s.chars().all(word_char);
    let upper = s.to_ascii_uppercase();
    if simple && !sql::is_keyword(&upper) && !sql::is_type(&upper) { s.to_string() } else { sql::quote_ident(d, s) }
}

/// A result column that can be edited.
#[derive(Clone, Debug)]
pub struct EditCol {
    pub name: String,
    pub data_type: String,
    pub kind: ValueKind,
    pub nullable: bool,
    /// The default value (an expression as the server showed it)
    pub default: Option<String>,
    pub generated: Generated,
}

/// What a new row's column gets if no value is set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unset {
    /// The server assigns it: a counter or a computed column
    Generated,
    /// The default value
    Default,
    Null,
}

impl EditCol {
    /// The value can be set by hand: binary columns show only a preview in the grid, and computed ones
    /// (GENERATED … AS) are calculated by the server.
    pub fn writable(&self) -> bool {
        self.kind != ValueKind::Binary && self.generated != Generated::Computed
    }

    pub fn unset(&self) -> Unset {
        // MariaDB shows an implicit "DEFAULT NULL" as the string NULL, PostgreSQL as NULL::type
        let null_default = |d: &str| {
            let d = d.trim();
            d.eq_ignore_ascii_case("null") || d.get(..6).is_some_and(|p| p.eq_ignore_ascii_case("null::"))
        };
        match (&self.generated, self.default.as_deref()) {
            (Generated::Counter | Generated::Computed, _) => Unset::Generated,
            (_, Some(d)) if !null_default(d) => Unset::Default,
            _ => Unset::Null,
        }
    }
}

/// Where and how to write result changes.
#[derive(Clone, Debug)]
pub struct EditTarget {
    pub dialect: Dialect,
    pub schema: String,
    pub table: String,
    /// For each result column, the table column (None for a computed expression, read-only)
    pub cols: Vec<Option<EditCol>>,
    /// Result columns that make up the primary key
    pub key: Vec<usize>,
    /// The table has no primary key: the row is found by the values of all columns (except binary ones).
    /// The write checks that exactly one row was found, otherwise it rolls back, so exact duplicates can't be edited this way.
    pub keyless: bool,
}

impl EditTarget {
    /// Maps result columns to table columns by their positions in the select list:
    /// `*` expands to the table columns in order, and only a column taken as is can be edited
    /// (`price`, `b.price`). Expressions and renames (`user_id AS id`) are read-only: otherwise UPDATE
    /// would write the value into the wrong column or find the wrong row. If the positions don't match, editing is refused.
    pub fn build(d: Dialect, schema: &str, q: &SourceQuery, result_cols: &[String], table_cols: &[ColumnInfo]) -> Result<Self, String> {
        let table = q.table.as_str();
        let shown = if schema.is_empty() { table.to_string() } else { format!("{schema}.{table}") };
        if table_cols.is_empty() {
            return Err(t!("edit-table-not-found", table = shown.to_string()));
        }
        // in PostgreSQL names are already in the server's form (unquoted means lowercase), so compare exactly;
        // in MySQL and SQLite column names are case-insensitive
        let same = |a: &str, b: &str| {
            if d == Dialect::Postgres { a == b } else { a.eq_ignore_ascii_case(b) }
        };
        let find = |name: &str| table_cols.iter().position(|c| same(&c.name, name));
        let mut expected: Vec<Option<usize>> = Vec::new();
        for item in &q.items {
            match item {
                SelectItem::All => expected.extend((0..table_cols.len()).map(Some)),
                SelectItem::Column { qualifier, name } => {
                    let ok = qualifier.as_deref().is_none_or(|x| same(x, table) || q.alias.as_deref().is_some_and(|a| same(x, a)));
                    expected.push(if ok { find(name) } else { None });
                }
                SelectItem::Expr => expected.push(None),
            }
        }
        if expected.len() != result_cols.len() {
            return Err(t!("edit-columns-mismatch", result = result_cols.len(), table = shown.to_string(), expected = expected.len()));
        }
        let cols: Vec<Option<EditCol>> = expected
            .iter()
            .zip(result_cols)
            .map(|(e, rc)| {
                let c = &table_cols[(*e)?];
                // the name in the result must match the table column, otherwise it isn't it
                same(&c.name, rc).then(|| EditCol {
                    name: c.name.clone(),
                    data_type: c.data_type.clone(),
                    kind: ValueKind::classify(d, &c.data_type, &c.enum_values),
                    nullable: c.nullable,
                    default: c.default.clone(),
                    generated: c.generated,
                })
            })
            .collect();
        let keyless = table_cols.iter().all(|c| !c.primary_key);
        // without a key the row is found by the columns shown: at least one must be comparable
        if keyless && !cols.iter().flatten().any(|c| c.kind != ValueKind::Binary) {
            return Err(t!("edit-no-primary-key", table = shown.to_string()));
        }
        let mut key = Vec::new();
        for (ti, k) in table_cols.iter().enumerate().filter(|(_, c)| c.primary_key) {
            match (0..cols.len()).find(|&i| expected[i] == Some(ti) && cols[i].is_some()) {
                Some(i) => key.push(i),
                None => {
                    return Err(t!("edit-key-column-missing", column = k.name.to_string()));
                }
            }
        }
        if key.iter().any(|&i| cols[i].as_ref().is_some_and(|c| c.kind == ValueKind::Binary)) {
            return Err(t!("edit-binary-key"));
        }
        Ok(Self { dialect: d, schema: schema.to_string(), table: table.to_string(), cols, key, keyless })
    }

    pub fn col(&self, i: usize) -> Option<&EditCol> {
        self.cols.get(i).and_then(|c| c.as_ref())
    }

    pub fn is_key(&self, i: usize) -> bool {
        self.key.contains(&i)
    }

    pub fn table_ref(&self) -> String {
        let d = self.dialect;
        if self.schema.is_empty() && d != Dialect::Sqlite {
            ident(d, &self.table)
        } else {
            let schema = if self.schema.is_empty() { "main" } else { &self.schema };
            format!("{}.{}", ident(d, schema), ident(d, &self.table))
        }
    }

    /// UPDATE for each changed row: `edits` is (data row, column) → new value.
    pub fn statements(&self, rs: &ResultSet, edits: &BTreeMap<(usize, usize), Cell>) -> Vec<String> {
        let d = self.dialect;
        let mut by_row: BTreeMap<usize, Vec<(usize, &EditCol, &Cell)>> = BTreeMap::new();
        for (&(r, c), v) in edits {
            let Some(col) = self.col(c).filter(|col| col.writable()) else { return Vec::new() };
            if r >= rs.rows.len() || rs.rows[r].get(c).is_none() {
                return Vec::new();
            }
            by_row.entry(r).or_default().push((c, col, v));
        }
        let mut out = Vec::new();
        for (r, sets) in by_row {
            // one table column may appear twice in the result, so take the last value
            let mut assign: Vec<(String, String, usize)> = Vec::new();
            for (index, col, v) in sets {
                let pair = (ident(d, &col.name), literal(d, &col.kind, v), index);
                match assign.iter_mut().find(|(n, _, _)| *n == pair.0) {
                    Some(slot) => *slot = pair,
                    None => assign.push(pair),
                }
            }
            let set = assign.iter().map(|(n, v, _)| format!("{n} = {v}")).collect::<Vec<_>>().join(",\n    ");
            let Some(cond) = self.row_condition(&rs.rows[r], assign.iter().map(|(_, _, i)| *i)) else { return Vec::new() };
            out.push(format!("UPDATE {}\nSET {set}\nWHERE {cond}", self.table_ref()));
        }
        out
    }

    /// DELETE for each row in `rows` (data rows). The row is found by the key and by all table columns
    /// as the grid showed them: if someone changed it since it was read, DELETE won't find it and
    /// the whole batch rolls back instead of deleting something the user didn't see. Binary columns (only a preview
    /// in the grid) aren't compared. `None` means at least one row can't be identified unambiguously.
    pub fn delete_statements(&self, rs: &ResultSet, rows: &BTreeSet<usize>) -> Option<Vec<String>> {
        let compared = self.compared_columns();
        rows.iter()
            .map(|&r| {
                let row = rs.rows.get(r)?;
                let cond = self.row_condition(row, compared.iter().copied())?;
                Some(format!("DELETE FROM {}\nWHERE {cond}", self.table_ref()))
            })
            .collect()
    }

    /// The whole write batch: UPDATE of changed rows, then DELETE of rows marked for deletion
    /// (their edits aren't written since the row is deleted anyway, and its DELETE looks for the original values),
    /// then INSERT of new rows `added` (data rows past the end of `rs`, their values in `edits`;
    /// after DELETE so a new row can take a deleted row's key).
    /// Empty if something didn't turn into a query: then nothing is written.
    pub fn batch(&self, rs: &ResultSet, edits: &BTreeMap<(usize, usize), Cell>, deleted: &BTreeSet<usize>, added: &[usize]) -> Vec<String> {
        let kept: BTreeMap<(usize, usize), Cell> =
            edits.iter().filter(|((r, _), _)| *r < rs.rows.len() && !deleted.contains(r)).map(|(k, v)| (*k, v.clone())).collect();
        let mut out = if kept.is_empty() { Vec::new() } else { self.statements(rs, &kept) };
        if !kept.is_empty() && out.is_empty() {
            return Vec::new();
        }
        match self.delete_statements(rs, deleted) {
            Some(deletes) => out.extend(deletes),
            None => return Vec::new(),
        }
        for &r in added {
            match self.insert_statement(&new_row_values(edits, r)) {
                Some(q) if r >= rs.rows.len() => out.push(q),
                _ => return Vec::new(),
            }
        }
        out
    }

    /// List of columns reread after writing: result columns from the table, in order.
    fn select_list(&self) -> String {
        self.table_columns().map(|(_, c)| ident(self.dialect, &c.name)).collect::<Vec<_>>().join(", ")
    }

    /// INSERT of a new row: `values` are the result columns set explicitly (the rest get what
    /// the server assigns: default value, counter, NULL). PostgreSQL and SQLite return
    /// the written row immediately (RETURNING with the same columns as [`Self::reread`]); MySQL doesn't, it reads it via
    /// [`Self::inserted_fetch`]. `None` means the column isn't from the table, is binary or computed.
    pub fn insert_statement(&self, values: &BTreeMap<usize, Cell>) -> Option<String> {
        let d = self.dialect;
        // one table column may appear twice in the result, so take the last value
        let mut names: Vec<String> = Vec::new();
        let mut lits: Vec<String> = Vec::new();
        for (&c, v) in values {
            let col = self.col(c).filter(|col| col.writable())?;
            let (name, lit) = (ident(d, &col.name), literal(d, &col.kind, v));
            match names.iter().position(|n| *n == name) {
                Some(i) => lits[i] = lit,
                None => {
                    names.push(name);
                    lits.push(lit);
                }
            }
        }
        let table = self.table_ref();
        let mut q = match (names.is_empty(), d) {
            (true, Dialect::MySql) => format!("INSERT INTO {table} () VALUES ()"),
            (true, _) => format!("INSERT INTO {table} DEFAULT VALUES"),
            (false, _) => format!("INSERT INTO {table} ({})\nVALUES ({})", names.join(", "), lits.join(", ")),
        };
        if matches!(d, Dialect::Postgres | Dialect::Sqlite) {
            q.push_str(&format!("\nRETURNING {}", self.select_list()));
        }
        Some(q)
    }

    /// MySQL (no RETURNING): the SELECT that reads the written row right after the INSERT from
    /// [`Self::insert_statement`]. The key is either set explicitly, or for a counter without a value it's LAST_INSERT_ID() of the same session
    /// (so the query runs before the next INSERT). `None` means other dialects, or the server assigned
    /// the key differently (trigger, DEFAULT): the row can't be found and the entered value stays in the grid.
    pub fn inserted_fetch(&self, values: &BTreeMap<usize, Cell>) -> Option<String> {
        let d = self.dialect;
        if d != Dialect::MySql || self.key.is_empty() {
            return None;
        }
        let mut cond = Vec::new();
        for &k in &self.key {
            let col = self.col(k)?;
            let name = ident(d, &col.name);
            // the value could also be set in another result column with the same table column, take the last one
            let given = values.iter().rev().find(|(c, _)| self.col(**c).is_some_and(|x| x.name == col.name)).map(|(_, v)| v);
            match given {
                Some(Some(v)) => cond.push(if mysql_compare_as_text(d, &col.data_type) {
                    format!("CAST({name} AS CHAR) = {}", text_literal(d, v))
                } else {
                    format!("{name} = {}", literal(d, &col.kind, &Some(v.clone())))
                }),
                // NULL in AUTO_INCREMENT also means "issue the next number"
                Some(None) | None if col.generated == Generated::Counter => cond.push(format!("{name} = LAST_INSERT_ID()")),
                _ => return None,
            }
        }
        Some(format!("SELECT {} FROM {} WHERE {}", self.select_list(), self.table_ref(), cond.join(" AND ")))
    }

    /// Columns by whose values a row can be identified: from the table and not binary (binary ones show only a preview in the grid).
    fn compared_columns(&self) -> Vec<usize> {
        self.table_columns().filter(|(_, c)| c.kind != ValueKind::Binary).map(|(i, _)| i).collect()
    }

    /// WHERE condition for row `row`: the key and the exact values of columns in `extra` as the grid
    /// showed them; for a table without a key, the exact values of all columns. `None` means the row can't be identified.
    fn row_condition(&self, row: &[Cell], extra: impl Iterator<Item = usize>) -> Option<String> {
        let d = self.dialect;
        if self.key.is_empty() && !self.keyless {
            return None;
        }
        let all = if self.keyless { self.compared_columns() } else { Vec::new() };
        let mut conditions = Vec::new();
        for k in self.key.iter().copied().chain(all).chain(extra) {
            let col = self.col(k)?;
            let value = row.get(k)?;
            let name = ident(d, &col.name);
            let mut add = |c: String| {
                if !conditions.contains(&c) {
                    conditions.push(c);
                }
            };
            let Some(shown) = value else {
                add(format!("{name} IS NULL"));
                continue;
            };
            let value = literal(d, &col.kind, value);
            let text_like = matches!(col.kind, ValueKind::Text | ValueKind::Enum(_) | ValueKind::Json | ValueKind::Uuid | ValueKind::Binary);
            let float = is_float(&col.data_type);
            let as_text = mysql_compare_as_text(d, &col.data_type) || sqlite_untyped(d, &col.data_type);
            // Plain equality by key is for index lookup. The exact comparison below catches
            // changes that equality misses (case under a case-insensitive collation, etc.).
            // Where equality with a literal is unreliable (float, MySQL dates), the key is found by exact comparison.
            if self.is_key(k) && !as_text {
                add(format!("{name} = {}", if float && d == Dialect::Postgres { text_literal(d, shown) } else { value.clone() }));
            }
            // The value is compared as the grid showed it, so the row is found
            // only if nothing in it changed since it was read.
            let exact = match d {
                // concat() yields text through the type's output function, exactly as in the query result;
                // the ::text cast trims spaces from char(n) and appends a mask to inet
                Dialect::Postgres if text_like => {
                    if shown.is_empty() {
                        add(format!("{name} IS NOT NULL")); // concat(NULL) is an empty string too
                    }
                    format!("(concat({name}) COLLATE \"C\") = ({value}::text COLLATE \"C\")")
                }
                // a quoted literal gets the column type: real '0.1' is the same number, but 0.1 (numeric) isn't
                Dialect::Postgres if float => format!("{name} = {}", text_literal(d, shown)),
                // byte by byte in utf8mb4: the column may be latin1 etc., while the literal arrives as utf8mb4
                Dialect::MySql if text_like => format!("CAST(CONVERT({name} USING utf8mb4) AS BINARY) = CAST({value} AS BINARY)"),
                // FLOAT widens to DOUBLE when compared with a number and isn't equal to it, and strict mode
                // treats '0000-00-00' in an UPDATE condition as an error; text is the same as in the grid
                Dialect::MySql if as_text => format!("CAST({name} AS CHAR) = {}", text_literal(d, shown)),
                Dialect::Sqlite if as_text => format!("CAST({name} AS TEXT) = {}", text_literal(d, shown)),
                Dialect::Sqlite if text_like => format!("{name} COLLATE BINARY = {value}"),
                _ => format!("{name} = {value}"),
            };
            add(exact);
        }
        Some(conditions.join(" AND "))
    }

    /// Result columns taken from the table, in the order [`Self::reread`] returns them.
    fn table_columns(&self) -> impl Iterator<Item = (usize, &EditCol)> {
        self.cols.iter().enumerate().filter_map(|(i, c)| c.as_ref().map(|c| (i, c)))
    }

    /// Query that rereads row `r` after writing: the server may not have kept exactly the entered text
    /// (round a number, normalize JSON, pad char(n) with spaces, change columns via a trigger).
    /// The key accounts for its own edit. `None` means there is nothing to reread with.
    pub fn reread(&self, rs: &ResultSet, edits: &BTreeMap<(usize, usize), Cell>, r: usize) -> Option<String> {
        let d = self.dialect;
        let row = rs.rows.get(r)?;
        let list = self.select_list();
        if self.keyless {
            // without a key, by all values after editing; if the server didn't keep exactly the entered text
            // (or there are several such rows), the row isn't found and the entered value stays in the grid
            let mut after = row.clone();
            for (&(_, c), v) in edits.range((r, 0)..(r + 1, 0)) {
                *after.get_mut(c)? = v.clone();
            }
            let cond = self.row_condition(&after, std::iter::empty())?;
            return Some(format!("SELECT {list} FROM {} WHERE {cond}", self.table_ref()));
        }
        if self.key.is_empty() {
            return None;
        }
        let mut cond = Vec::new();
        for &k in &self.key {
            let col = self.col(k)?;
            let v = edits.get(&(r, k)).unwrap_or(row.get(k)?).as_deref()?;
            let name = ident(d, &col.name);
            cond.push(if mysql_compare_as_text(d, &col.data_type) {
                format!("CAST({name} AS CHAR) = {}", text_literal(d, v))
            } else if sqlite_untyped(d, &col.data_type) {
                format!("CAST({name} AS TEXT) = {}", text_literal(d, v))
            } else if is_float(&col.data_type) {
                format!("{name} = {}", text_literal(d, v))
            } else {
                format!("{name} = {}", literal(d, &col.kind, &Some(v.to_string())))
            });
        }
        Some(format!("SELECT {list} FROM {} WHERE {}", self.table_ref(), cond.join(" AND ")))
    }

    /// Put into row `r` the values reread by [`Self::reread`].
    pub fn apply_fresh(&self, rs: &mut ResultSet, r: usize, fresh: &[Cell]) {
        let cols: Vec<usize> = self.table_columns().map(|(i, _)| i).collect();
        if fresh.len() != cols.len() {
            return;
        }
        if let Some(row) = rs.rows.get_mut(r) {
            for (c, v) in cols.into_iter().zip(fresh) {
                if let Some(cell) = row.get_mut(c) {
                    *cell = v.clone();
                }
            }
        }
    }
}

/// Values of new row `r` (a data row past the end of the result): column → value, only those set explicitly.
pub fn new_row_values(edits: &BTreeMap<(usize, usize), Cell>, r: usize) -> BTreeMap<usize, Cell> {
    edits.range((r, 0)..(r + 1, 0)).map(|(&(_, c), v)| (c, v.clone())).collect()
}

fn unquote(s: &str) -> String {
    let q = s.chars().next().unwrap_or('"');
    let inner = s.get(1..s.len().saturating_sub(1)).unwrap_or("");
    inner.replace(&format!("{q}{q}"), &q.to_string())
}

/// An item of the select list of a simple query.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SelectItem {
    /// `*` or `t.*`
    All,
    /// A column as is: `price`, `b.price`, `schema.table.price`
    Column { qualifier: Option<String>, name: String },
    /// Expression, rename, literal: read-only
    Expr,
}

/// A simple query against one table: where the rows come from and what is selected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceQuery {
    pub schema: Option<String>,
    pub table: String,
    pub alias: Option<String>,
    pub items: Vec<SelectItem>,
}

/// A name from a token: unquoted in PostgreSQL it's lowercased (as the server does).
fn ident_of(t: &Token, src: &str, d: Dialect) -> Option<String> {
    let text = &src[t.start..t.end];
    match t.kind {
        Tok::Word if d == Dialect::Postgres => Some(text.to_lowercase()),
        Tok::Word => Some(text.to_string()),
        Tok::QuotedIdent => Some(unquote(text)),
        _ => None,
    }
}

/// Words that look like a column name but aren't one.
const NOT_COLUMNS: [&str; 13] = [
    "NULL",
    "TRUE",
    "FALSE",
    "DEFAULT",
    "CURRENT_DATE",
    "CURRENT_TIME",
    "CURRENT_TIMESTAMP",
    "LOCALTIME",
    "LOCALTIMESTAMP",
    "CURRENT_USER",
    "SESSION_USER",
    "USER",
    "CURRENT_SCHEMA",
];

fn select_item(item: &[&Token], src: &str, d: Dialect) -> SelectItem {
    let text = |t: &Token| &src[t.start..t.end];
    let dot = |t: &Token| t.kind == Tok::Punct && text(t) == ".";
    let star = |t: &Token| t.kind == Tok::Punct && text(t) == "*";
    let name = |t: &Token| {
        if t.kind == Tok::Word && NOT_COLUMNS.contains(&text(t).to_ascii_uppercase().as_str()) {
            return None;
        }
        ident_of(t, src, d)
    };
    match item {
        [s] if star(s) => SelectItem::All,
        [q, p, s] if dot(p) && star(s) && name(q).is_some() => SelectItem::All,
        [c] => name(c).map_or(SelectItem::Expr, |name| SelectItem::Column { qualifier: None, name }),
        [q, p, c] if dot(p) => match (name(q), name(c)) {
            (Some(q), Some(name)) => SelectItem::Column { qualifier: Some(q), name },
            _ => SelectItem::Expr,
        },
        [_, p1, q, p2, c] if dot(p1) && dot(p2) => match (name(q), name(c)) {
            (Some(q), Some(name)) => SelectItem::Column { qualifier: Some(q), name },
            _ => SelectItem::Expr,
        },
        _ => SelectItem::Expr,
    }
}

/// Parses a simple query `SELECT … FROM [schema.]table [alias] [WHERE/ORDER/LIMIT …]`.
/// For joins, groupings, UNION, subqueries in FROM, etc. returns None: such a result is read-only.
pub fn parse_source(src: &str, d: Dialect) -> Option<SourceQuery> {
    let toks: Vec<Token> =
        sql::tokenize(src, d).into_iter().filter(|t| !matches!(t.kind, Tok::Space | Tok::LineComment | Tok::BlockComment)).collect();
    let text = |t: &Token| &src[t.start..t.end];
    let word = |t: &Token| (t.kind == Tok::Word).then(|| text(t).to_ascii_uppercase());
    if word(toks.first()?).as_deref() != Some("SELECT") {
        return None;
    }
    let mut depth = 0i32;
    let mut from = None;
    for (i, t) in toks.iter().enumerate() {
        if t.kind == Tok::Punct {
            match text(t) {
                "(" => depth += 1,
                ")" => depth -= 1,
                _ => {}
            }
            continue;
        }
        if depth != 0 {
            continue;
        }
        match word(t).as_deref() {
            Some("JOIN" | "UNION" | "INTERSECT" | "EXCEPT" | "GROUP" | "HAVING" | "DISTINCT" | "WINDOW" | "INTO" | "LATERAL" | "ONLY") => {
                return None;
            }
            Some("FROM") if from.is_none() => from = Some(i),
            Some("FROM") => return None,
            _ => {}
        }
    }
    let from = from?;
    if depth != 0 {
        return None;
    }

    // select list: items separated by commas at the top level of parentheses
    let mut items = Vec::new();
    let mut cur: Vec<&Token> = Vec::new();
    let mut depth = 0i32;
    for t in &toks[1..from] {
        if t.kind == Tok::Punct {
            match text(t) {
                "(" => depth += 1,
                ")" => depth -= 1,
                "," if depth == 0 => {
                    if cur.is_empty() {
                        return None;
                    }
                    items.push(select_item(&cur, src, d));
                    cur.clear();
                    continue;
                }
                _ => {}
            }
        }
        cur.push(t);
    }
    if cur.is_empty() {
        return None;
    }
    items.push(select_item(&cur, src, d));

    let mut i = from + 1;
    let mut parts = Vec::new();
    loop {
        parts.push(ident_of(toks.get(i)?, src, d)?);
        i += 1;
        if toks.get(i).is_some_and(|t| t.kind == Tok::Punct && text(t) == ".") {
            i += 1;
            continue;
        }
        break;
    }
    const AFTER: [&str; 6] = ["WHERE", "ORDER", "LIMIT", "OFFSET", "FETCH", "FOR"];
    let is_end = |t: Option<&Token>| match t {
        None => true,
        Some(t) if t.kind == Tok::Punct => text(t) == ";",
        Some(t) => word(t).is_some_and(|w| AFTER.contains(&w.as_str())),
    };
    let mut alias = None;
    if !is_end(toks.get(i)) {
        // alias: `t`, `AS t`
        if toks.get(i).and_then(word).as_deref() == Some("AS") {
            i += 1;
        }
        let t = toks.get(i)?;
        if !matches!(t.kind, Tok::Word | Tok::QuotedIdent) {
            return None;
        }
        alias = ident_of(t, src, d);
        i += 1;
        if !is_end(toks.get(i)) {
            return None;
        }
    }
    let table = parts.pop()?;
    let schema = parts.pop();
    // database.schema.table (three parts) is allowed only as a full name in PostgreSQL
    if parts.len() > usize::from(d == Dialect::Postgres) {
        return None;
    }
    Some(SourceQuery { schema, table, alias, items })
}

/// The table a simple query takes rows from (see [`parse_source`]).
pub fn source_table(src: &str, d: Dialect) -> Option<(Option<String>, String)> {
    parse_source(src, d).map(|q| (q.schema, q.table))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(name: &str, t: &str, pk: bool, nullable: bool) -> ColumnInfo {
        ColumnInfo {
            name: name.into(),
            data_type: t.into(),
            nullable,
            default: None,
            primary_key: pk,
            enum_values: Vec::new(),
            generated: Default::default(),
        }
    }

    #[test]
    fn classifies_types() {
        let k = |d, t| ValueKind::classify(d, t, &[]);
        assert_eq!(k(Dialect::Postgres, "integer"), ValueKind::Int);
        assert_eq!(k(Dialect::Postgres, "numeric(10,2)"), ValueKind::Decimal);
        assert_eq!(k(Dialect::Postgres, "double precision"), ValueKind::Decimal);
        assert_eq!(k(Dialect::Postgres, "boolean"), ValueKind::Bool);
        assert_eq!(k(Dialect::Postgres, "timestamp without time zone"), ValueKind::DateTime);
        assert_eq!(k(Dialect::Postgres, "time with time zone"), ValueKind::Time);
        assert_eq!(k(Dialect::Postgres, "interval"), ValueKind::Text, "interval is not int");
        assert_eq!(k(Dialect::Postgres, "integer[]"), ValueKind::Text, "array as text");
        assert_eq!(k(Dialect::Postgres, "jsonb"), ValueKind::Json);
        assert_eq!(k(Dialect::Postgres, "character varying(255)"), ValueKind::Text);
        assert_eq!(k(Dialect::MySql, "tinyint(1)"), ValueKind::Bool);
        assert_eq!(k(Dialect::MySql, "tinyint(4)"), ValueKind::Int);
        assert_eq!(k(Dialect::MySql, "bigint(20) unsigned"), ValueKind::Int);
        assert_eq!(k(Dialect::MySql, "decimal(10,2)"), ValueKind::Decimal);
        assert_eq!(k(Dialect::MySql, "datetime"), ValueKind::DateTime);
        assert_eq!(k(Dialect::MySql, "longblob"), ValueKind::Binary);
        assert_eq!(k(Dialect::MySql, "enum('new','re''served')"), ValueKind::Enum(vec!["new".into(), "re'served".into()]));
        assert_eq!(k(Dialect::Sqlite, "INTEGER"), ValueKind::Int);
        assert_eq!(k(Dialect::Sqlite, ""), ValueKind::Text);
        assert_eq!(ValueKind::classify(Dialect::Postgres, "status", &["a".into()]), ValueKind::Enum(vec!["a".into()]));
    }

    #[test]
    fn validates_input() {
        let pg = Dialect::Postgres;
        assert_eq!(parse_input(pg, &ValueKind::Int, true, " 42 "), Ok(Some("42".into())));
        assert!(parse_input(pg, &ValueKind::Int, true, "4.2").is_err());
        assert_eq!(parse_input(pg, &ValueKind::Int, true, ""), Ok(None), "empty is NULL");
        assert!(parse_input(pg, &ValueKind::Int, false, "").is_err(), "NOT NULL");
        assert_eq!(parse_input(pg, &ValueKind::Decimal, true, "109,5"), Ok(Some("109.5".into())));
        assert_eq!(parse_input(pg, &ValueKind::Decimal, true, "1e-3"), Ok(Some("1e-3".into())));
        assert!(parse_input(pg, &ValueKind::Decimal, true, "12a").is_err());
        assert_eq!(parse_input(pg, &ValueKind::Bool, true, "да"), Ok(Some("t".into())));
        assert_eq!(parse_input(Dialect::MySql, &ValueKind::Bool, true, "false"), Ok(Some("0".into())));
        assert!(parse_input(pg, &ValueKind::Date, true, "2024-02-30").is_ok(), "the database checks the days itself");
        assert!(parse_input(pg, &ValueKind::Date, true, "30.02.2024").is_err());
        assert!(parse_input(pg, &ValueKind::DateTime, true, "2024-02-01 10:20:30.123+03").is_ok());
        assert!(parse_input(pg, &ValueKind::DateTime, true, "2024-02-01T10:20").is_ok());
        assert!(parse_input(pg, &ValueKind::DateTime, true, "2024-02-01 25").is_err());
        assert!(parse_input(pg, &ValueKind::Time, true, "9:05:00").is_ok());
        assert!(parse_input(pg, &ValueKind::Json, true, "{\"a\": [1, 2]}").is_ok());
        assert!(parse_input(pg, &ValueKind::Json, true, "{a: 1}").is_err());
        assert!(parse_input(pg, &ValueKind::Uuid, true, "A0EEBC99-9C0B-4EF8-BB6D-6BB9BD380A11").is_ok());
        assert!(parse_input(pg, &ValueKind::Uuid, true, "a0eebc99").is_err());
        let e = ValueKind::Enum(vec!["new".into(), "reserved".into()]);
        assert!(parse_input(pg, &e, true, "reserved").is_ok());
        assert!(parse_input(pg, &e, true, "other").is_err());
        assert_eq!(parse_input(pg, &ValueKind::Text, false, ""), Ok(Some(String::new())), "for text, empty is an empty string");
    }

    #[test]
    fn literals_and_identifiers() {
        let pg = Dialect::Postgres;
        assert_eq!(literal(pg, &ValueKind::Decimal, &Some("109.00".into())), "109.00");
        assert_eq!(literal(pg, &ValueKind::Decimal, &Some("NaN".into())), "'NaN'");
        assert_eq!(literal(pg, &ValueKind::Text, &Some("O'Hara".into())), "'O''Hara'");
        assert_eq!(literal(pg, &ValueKind::Bool, &Some("t".into())), "TRUE");
        assert_eq!(literal(Dialect::MySql, &ValueKind::Bool, &Some("t".into())), "1");
        assert_eq!(literal(pg, &ValueKind::Int, &None), "NULL");
        assert_eq!(ident(pg, "price"), "price");
        assert_eq!(ident(pg, "Price"), "\"Price\"");
        assert_eq!(ident(pg, "order"), "\"order\"");
        assert_eq!(ident(Dialect::MySql, "Price"), "Price");
        assert_eq!(ident(Dialect::MySql, "user id"), "`user id`");
    }

    /// Edit target for a query, as the app builds it: SQL parsing plus table columns.
    fn target_for(d: Dialect, schema: &str, sql: &str, result: &[&str], cols: &[ColumnInfo]) -> Result<EditTarget, String> {
        let q = parse_source(sql, d).ok_or("query is not from a single table")?;
        let result: Vec<String> = result.iter().map(|s| s.to_string()).collect();
        EditTarget::build(d, schema, &q, &result, cols)
    }

    fn books() -> Vec<ColumnInfo> {
        vec![
            col("id", "integer", true, false),
            col("user_id", "integer", false, false),
            col("title", "text", false, true),
            col("price", "numeric(10,2)", false, true),
        ]
    }

    #[test]
    fn builds_updates_by_primary_key() {
        let cols = vec![col("id", "integer", true, false), col("title", "text", false, true), col("price", "numeric(10,2)", false, true)];
        let rs = ResultSet {
            columns: vec!["id".into(), "title".into(), "price".into(), "upper".into()],
            rows: vec![
                vec![Some("437794".into()), Some("Книга".into()), Some("99.00".into()), None],
                vec![Some("438101".into()), Some("It's".into()), Some("99.00".into()), None],
            ],
            ..Default::default()
        };
        let t = target_for(
            Dialect::Postgres,
            "books",
            "select id, title, price, upper(title) from books.books",
            &["id", "title", "price", "upper"],
            &cols,
        )
        .unwrap();
        assert!(t.col(3).is_none(), "a computed column is read-only");
        assert_eq!(t.key, vec![0]);
        let mut edits = BTreeMap::new();
        edits.insert((0, 2), Some("109.00".into()));
        edits.insert((1, 2), Some("109.00".into()));
        edits.insert((1, 1), None);
        let s = t.statements(&rs, &edits);
        assert_eq!(
            s,
            vec![
                "UPDATE books.books\nSET price = 109.00\nWHERE id = 437794 AND price = 99.00".to_string(),
                "UPDATE books.books\nSET title = NULL,\n    price = 109.00\nWHERE id = 438101 AND (concat(title) COLLATE \"C\") = ('It''s'::text COLLATE \"C\") AND price = 99.00".to_string(),
            ]
        );

        // composite key and an edit of the key itself: WHERE gets the old value
        let cols = vec![col("a", "int", true, false), col("b", "varchar(10)", true, false), col("v", "int", false, true)];
        let rs = ResultSet {
            columns: vec!["a".into(), "b".into(), "v".into()],
            rows: vec![vec![Some("1".into()), Some("x".into()), Some("5".into())]],
            ..Default::default()
        };
        let t = target_for(Dialect::MySql, "shop", "select * from shop.Items", &["a", "b", "v"], &cols).unwrap();
        let mut edits = BTreeMap::new();
        edits.insert((0, 0), Some("2".into()));
        assert_eq!(
            t.statements(&rs, &edits),
            vec![
                "UPDATE shop.Items\nSET a = 2\nWHERE a = 1 AND b = 'x' AND CAST(CONVERT(b USING utf8mb4) AS BINARY) = CAST('x' AS BINARY)"
                    .to_string()
            ]
        );
    }

    #[test]
    fn builds_deletes_by_key_and_every_shown_value() {
        // the key and all table columns as the grid showed them; a computed column isn't part of the condition
        let cols = vec![col("id", "integer", true, false), col("title", "text", false, true), col("price", "numeric(10,2)", false, true)];
        let rs = ResultSet {
            columns: vec!["id".into(), "title".into(), "price".into(), "upper".into()],
            rows: vec![
                vec![Some("437794".into()), Some("Книга".into()), Some("99.00".into()), Some("КНИГА".into())],
                vec![Some("438101".into()), None, Some("99.00".into()), None],
                vec![Some("438102".into()), Some("".into()), None, Some("".into())],
            ],
            ..Default::default()
        };
        let t = target_for(
            Dialect::Postgres,
            "books",
            "select id, title, price, upper(title) from books.books",
            &["id", "title", "price", "upper"],
            &cols,
        )
        .unwrap();
        assert_eq!(
            t.delete_statements(&rs, &BTreeSet::from([0, 1, 2])).unwrap(),
            vec![
                "DELETE FROM books.books\nWHERE id = 437794 AND (concat(title) COLLATE \"C\") = ('Книга'::text COLLATE \"C\") AND price = 99.00".to_string(),
                "DELETE FROM books.books\nWHERE id = 438101 AND title IS NULL AND price = 99.00".to_string(),
                "DELETE FROM books.books\nWHERE id = 438102 AND title IS NOT NULL AND (concat(title) COLLATE \"C\") = (''::text COLLATE \"C\") AND price IS NULL"
                    .to_string(),
            ]
        );
        assert_eq!(t.delete_statements(&rs, &BTreeSet::new()), Some(Vec::new()));
        assert_eq!(t.delete_statements(&rs, &BTreeSet::from([0, 3])), None, "no such row in the data: nothing is deleted");

        // composite key, a binary column (only a preview in the grid, not compared), float in MySQL compared as text
        let cols = vec![
            col("a", "int", true, false),
            col("b", "varchar(10)", true, false),
            col("data", "blob", false, true),
            col("v", "float", false, true),
        ];
        let rs = ResultSet {
            columns: vec!["a".into(), "b".into(), "data".into(), "v".into()],
            rows: vec![vec![Some("1".into()), Some("x".into()), Some("<4 байта>".into()), Some("0.1".into())]],
            ..Default::default()
        };
        let t = target_for(Dialect::MySql, "shop", "select * from shop.Items", &["a", "b", "data", "v"], &cols).unwrap();
        assert_eq!(
            t.delete_statements(&rs, &BTreeSet::from([0])).unwrap(),
            vec![
                "DELETE FROM shop.Items\nWHERE a = 1 AND b = 'x' AND CAST(CONVERT(b USING utf8mb4) AS BINARY) = CAST('x' AS BINARY) AND CAST(v AS CHAR) = '0.1'"
                    .to_string()
            ]
        );

        // SQLite: an untyped column stores 5 as a number, so compare as text, as shown
        let cols = vec![col("id", "INTEGER", true, false), col("n", "", false, true), col("s", "TEXT", false, true)];
        let rs = ResultSet {
            columns: vec!["id".into(), "n".into(), "s".into()],
            rows: vec![vec![Some("1".into()), Some("5".into()), Some("a".into())]],
            ..Default::default()
        };
        let t = target_for(Dialect::Sqlite, "main", "select * from t", &["id", "n", "s"], &cols).unwrap();
        assert_eq!(
            t.delete_statements(&rs, &BTreeSet::from([0])).unwrap(),
            vec!["DELETE FROM main.t\nWHERE id = 1 AND CAST(n AS TEXT) = '5' AND s COLLATE BINARY = 'a'".to_string()]
        );
    }

    #[test]
    fn batch_updates_first_and_never_writes_edits_of_deleted_rows() {
        let cols = vec![col("id", "integer", true, false), col("v", "text", false, true)];
        let rs = ResultSet {
            columns: vec!["id".into(), "v".into(), "upper".into()],
            rows: vec![vec![Some("1".into()), Some("a".into()), None], vec![Some("2".into()), Some("b".into()), None]],
            ..Default::default()
        };
        let t = target_for(Dialect::Sqlite, "main", "select id, v, upper(v) from t", &["id", "v", "upper"], &cols).unwrap();
        let mut edits = BTreeMap::new();
        edits.insert((0, 1), Some("x".into()));
        edits.insert((1, 1), Some("y".into()));
        assert_eq!(
            t.batch(&rs, &edits, &BTreeSet::from([0]), &[]),
            vec![
                "UPDATE main.t\nSET v = 'y'\nWHERE id = 2 AND v COLLATE BINARY = 'b'".to_string(),
                "DELETE FROM main.t\nWHERE id = 1 AND v COLLATE BINARY = 'a'".to_string(),
            ],
            "edits to a deleted row aren't written: its DELETE looks for the original value"
        );
        assert_eq!(t.batch(&rs, &edits, &BTreeSet::new(), &[]).len(), 2);
        assert_eq!(
            t.batch(&rs, &BTreeMap::new(), &BTreeSet::from([1]), &[]),
            vec!["DELETE FROM main.t\nWHERE id = 2 AND v COLLATE BINARY = 'b'".to_string()]
        );
        // if any part of the batch isn't built, nothing is written, deletions included
        assert!(t.batch(&rs, &edits, &BTreeSet::from([0, 5]), &[]).is_empty());
        let mut bad = BTreeMap::new();
        bad.insert((1, 2), Some("вычисляемая".into()));
        assert!(t.batch(&rs, &bad, &BTreeSet::from([0]), &[]).is_empty());
    }

    fn values(pairs: &[(usize, Option<&str>)]) -> BTreeMap<usize, Cell> {
        pairs.iter().map(|(c, v)| (*c, v.map(String::from))).collect()
    }

    /// A new row: only the set columns go into INSERT (the server assigns the rest), and PostgreSQL and SQLite
    /// return the written row immediately with the same columns that UPDATE rereads.
    #[test]
    fn inserts_only_given_columns_and_returns_the_row() {
        let mut cols = vec![
            col("id", "integer", true, false),
            col("title", "text", false, true),
            col("price", "numeric(10,2)", false, true),
            col("data", "bytea", false, true),
        ];
        cols[0].generated = Generated::Counter;
        let rs = ResultSet {
            columns: vec!["id".into(), "title".into(), "price".into(), "upper".into(), "data".into()],
            rows: vec![vec![Some("1".into()), Some("a".into()), None, None, None]],
            ..Default::default()
        };
        let sql = "select id, title, price, upper(title), data from books.books";
        let t = target_for(Dialect::Postgres, "books", sql, &["id", "title", "price", "upper", "data"], &cols).unwrap();
        assert_eq!(
            t.insert_statement(&values(&[(1, Some("O'Hara")), (2, None)])).as_deref(),
            Some("INSERT INTO books.books (title, price)\nVALUES ('O''Hara', NULL)\nRETURNING id, title, price, data"),
            "an explicit NULL goes into the INSERT; unset columns don't"
        );
        assert_eq!(
            t.insert_statement(&values(&[(0, Some("7"))])).as_deref(),
            Some("INSERT INTO books.books (id)\nVALUES (7)\nRETURNING id, title, price, data")
        );
        assert_eq!(t.insert_statement(&BTreeMap::new()).as_deref(), Some("INSERT INTO books.books DEFAULT VALUES\nRETURNING id, title, price, data"));
        assert_eq!(t.insert_statement(&values(&[(3, Some("x"))])), None, "a computed result column");
        assert_eq!(
            t.insert_statement(&values(&[(4, Some("\\x00"))])).as_deref(),
            Some("INSERT INTO books.books (data)\nVALUES (E'\\\\x00')\nRETURNING id, title, price, data"),
            "bytea in PostgreSQL as text, the way the server shows it"
        );
        assert_eq!(t.inserted_fetch(&BTreeMap::new()), None, "PostgreSQL reads the row via RETURNING");

        // in the batch INSERT goes last; the result row isn't new, so nothing is written
        let edits = BTreeMap::from([((0, 1), Some("b".to_string())), ((1, 1), Some("новая".to_string())), ((2, 2), Some("5".to_string()))]);
        let b = t.batch(&rs, &edits, &BTreeSet::new(), &[1, 2]);
        assert_eq!(b.len(), 3, "{b:?}");
        assert!(b[0].starts_with("UPDATE books.books\nSET title = 'b'\nWHERE id = 1"), "{}", b[0]);
        assert_eq!(b[1], "INSERT INTO books.books (title)\nVALUES ('новая')\nRETURNING id, title, price, data");
        assert_eq!(b[2], "INSERT INTO books.books (price)\nVALUES (5)\nRETURNING id, title, price, data");
        assert_eq!(t.batch(&rs, &BTreeMap::new(), &BTreeSet::new(), &[3]).len(), 1, "an empty new row is DEFAULT VALUES");
        assert!(t.batch(&rs, &edits, &BTreeSet::new(), &[0]).is_empty());
        let bad = BTreeMap::from([((1, 3), Some("x".to_string()))]);
        assert!(t.batch(&rs, &bad, &BTreeSet::from([0]), &[1]).is_empty(), "the INSERT isn't built, so deletions aren't written either");

        // SQLite: also DEFAULT VALUES and RETURNING
        let lite = target_for(Dialect::Sqlite, "main", "select * from t", &["id", "title"], &cols[..2]).unwrap();
        assert_eq!(lite.insert_statement(&BTreeMap::new()).as_deref(), Some("INSERT INTO main.t DEFAULT VALUES\nRETURNING id, title"));
        assert_eq!(
            lite.insert_statement(&values(&[(1, Some("x"))])).as_deref(),
            Some("INSERT INTO main.t (title)\nVALUES ('x')\nRETURNING id, title")
        );
    }

    /// MySQL: no RETURNING, so the written row is read by a SELECT on the explicitly set key, or for a counter
    /// without a value by LAST_INSERT_ID() of the same session.
    #[test]
    fn mysql_reads_inserted_row_by_key_or_last_insert_id() {
        let mut cols = vec![col("id", "int", true, false), col("title", "varchar(50)", false, true)];
        cols[0].generated = Generated::Counter;
        let t = target_for(Dialect::MySql, "shop", "select id, title from shop.items", &["id", "title"], &cols).unwrap();
        assert_eq!(t.insert_statement(&BTreeMap::new()).as_deref(), Some("INSERT INTO shop.items () VALUES ()"));
        assert_eq!(t.insert_statement(&values(&[(1, Some("x"))])).as_deref(), Some("INSERT INTO shop.items (title)\nVALUES ('x')"));
        let last = Some("SELECT id, title FROM shop.items WHERE id = LAST_INSERT_ID()");
        assert_eq!(t.inserted_fetch(&values(&[(1, Some("x"))])).as_deref(), last);
        assert_eq!(t.inserted_fetch(&values(&[(0, None)])).as_deref(), last, "NULL in AUTO_INCREMENT also means the next number");
        assert_eq!(t.inserted_fetch(&values(&[(0, Some("7"))])).as_deref(), Some("SELECT id, title FROM shop.items WHERE id = 7"));

        // the key isn't a counter: if set, look it up; if not, the row can't be found
        let plain = vec![col("code", "varchar(10)", true, false), col("title", "varchar(50)", false, true)];
        let t = target_for(Dialect::MySql, "shop", "select * from shop.codes", &["code", "title"], &plain).unwrap();
        assert_eq!(t.inserted_fetch(&values(&[(1, Some("x"))])), None);
        assert_eq!(t.inserted_fetch(&values(&[(0, Some("A'1"))])).as_deref(), Some("SELECT code, title FROM shop.codes WHERE code = 'A''1'"));
        // a binary column can't be set: the grid shows only its preview
        let blob = vec![col("id", "int", true, false), col("data", "blob", false, true)];
        let t = target_for(Dialect::MySql, "shop", "select * from shop.files", &["id", "data"], &blob).unwrap();
        assert_eq!(t.insert_statement(&values(&[(1, Some("x"))])), None);
        assert!(t.insert_statement(&values(&[(0, Some("1"))])).is_some());
    }

    /// A computed column (GENERATED … AS) is calculated by the server: neither UPDATE nor INSERT sets it.
    #[test]
    fn computed_columns_are_never_written() {
        let mut cols = vec![col("id", "integer", true, false), col("qty", "integer", false, true), col("total", "integer", false, true)];
        cols[2].generated = Generated::Computed;
        let rs = ResultSet {
            columns: vec!["id".into(), "qty".into(), "total".into()],
            rows: vec![vec![Some("1".into()), Some("2".into()), Some("4".into())]],
            ..Default::default()
        };
        let t = target_for(Dialect::Postgres, "s", "select * from s.t", &["id", "qty", "total"], &cols).unwrap();
        assert!(!t.col(2).unwrap().writable() && t.col(1).unwrap().writable());
        assert!(t.statements(&rs, &BTreeMap::from([((0, 2), Some("5".to_string()))])).is_empty());
        assert_eq!(t.insert_statement(&values(&[(2, Some("5"))])), None);
        assert_eq!(t.statements(&rs, &BTreeMap::from([((0, 1), Some("3".to_string()))])).len(), 1, "the neighboring column is written");
        assert!(t.batch(&rs, &BTreeMap::new(), &BTreeSet::from([0]), &[])[0].ends_with("AND total = 4"), "DELETE also finds the row by it");
    }

    /// What an unset column of a new row gets: the grid shows this instead of a value.
    #[test]
    fn unset_column_gets_counter_default_or_null() {
        let ec = |default: Option<&str>, generated| EditCol {
            name: "c".into(),
            data_type: "integer".into(),
            kind: ValueKind::Int,
            nullable: true,
            default: default.map(String::from),
            generated,
        };
        assert_eq!(ec(None, Generated::Counter).unset(), Unset::Generated);
        assert_eq!(ec(Some("nextval('t_id_seq'::regclass)"), Generated::Counter).unset(), Unset::Generated);
        assert_eq!(ec(None, Generated::Computed).unset(), Unset::Generated);
        assert_eq!(ec(Some("0"), Generated::No).unset(), Unset::Default);
        assert_eq!(ec(Some("CURRENT_TIMESTAMP"), Generated::No).unset(), Unset::Default);
        assert_eq!(ec(None, Generated::No).unset(), Unset::Null);
        assert_eq!(ec(Some("NULL"), Generated::No).unset(), Unset::Null, "MariaDB: implicit DEFAULT NULL");
        assert_eq!(ec(Some("NULL::character varying"), Generated::No).unset(), Unset::Null, "PostgreSQL: DEFAULT NULL::type");
        assert_eq!(ec(Some("'NULL'"), Generated::No).unset(), Unset::Default, "the string 'NULL' is a real value");
    }

    /// The old value is compared as the grid showed it: otherwise a row with such
    /// a value could never be saved (the server answers "row not found"). Verified on live
    /// servers in `db::live_tests`.
    #[test]
    fn original_values_compare_as_shown() {
        let row = |vals: &[Option<&str>]| ResultSet {
            columns: (0..vals.len()).map(|i| format!("c{i}")).collect(),
            rows: vec![vals.iter().map(|v| v.map(str::to_string)).collect()],
            ..Default::default()
        };
        let where_of = |d: Dialect, cols: &[ColumnInfo], rs: &ResultSet, edit_col: usize| {
            let names: Vec<&str> = rs.columns.iter().map(String::as_str).collect();
            let t = target_for(d, "s", "select * from t", &names, cols).unwrap();
            let mut edits = BTreeMap::new();
            edits.insert((0, edit_col), Some("1".into()));
            let sql = t.statements(rs, &edits).join("");
            sql.split_once("WHERE ").unwrap().1.to_string()
        };
        let pg = Dialect::Postgres;
        let mysql = Dialect::MySql;
        // char(n) is shown with spaces, inet without the /128 mask: ::text would give different text
        let cols = vec![col("c0", "integer", true, false), col("c1", "character(5)", false, true), col("c2", "inet", false, true)];
        let rs = row(&[Some("1"), Some("ab   "), Some("::1")]);
        assert_eq!(where_of(pg, &cols, &rs, 1), "c0 = 1 AND (concat(c1) COLLATE \"C\") = ('ab   '::text COLLATE \"C\")");
        assert_eq!(where_of(pg, &cols, &rs, 2), "c0 = 1 AND (concat(c2) COLLATE \"C\") = ('::1'::text COLLATE \"C\")");
        // empty string: concat(NULL) is empty too, so NULL is handled separately
        let rs = row(&[Some("1"), Some(""), None]);
        assert_eq!(where_of(pg, &cols, &rs, 1), "c0 = 1 AND c1 IS NOT NULL AND (concat(c1) COLLATE \"C\") = (''::text COLLATE \"C\")");

        // float: real 0.1 ≠ 0.1 (numeric) in PostgreSQL, FLOAT 0.1 ≠ 0.1 (double) in MySQL
        let cols = vec![col("c0", "integer", true, false), col("c1", "real", false, true), col("c2", "double precision", false, true)];
        let rs = row(&[Some("1"), Some("0.1"), Some("3.4e+38")]);
        assert_eq!(where_of(pg, &cols, &rs, 1), "c0 = 1 AND c1 = '0.1'");
        assert_eq!(where_of(pg, &cols, &rs, 2), "c0 = 1 AND c2 = '3.4e+38'");
        let cols = vec![col("c0", "int", true, false), col("c1", "float", false, true), col("c2", "decimal(10,2)", false, true)];
        let rs = row(&[Some("1"), Some("0.1"), Some("0.10")]);
        assert_eq!(where_of(mysql, &cols, &rs, 1), "c0 = 1 AND CAST(c1 AS CHAR) = '0.1'");
        assert_eq!(where_of(mysql, &cols, &rs, 2), "c0 = 1 AND c2 = 0.10", "DECIMAL is compared as a number");
        // floating-point key: in MySQL not by equality with a number, but by the same exact comparison
        let cols = vec![col("c0", "float", true, false), col("c1", "int", false, true)];
        let rs = row(&[Some("0.1"), Some("5")]);
        assert_eq!(where_of(mysql, &cols, &rs, 1), "CAST(c0 AS CHAR) = '0.1' AND c1 = 5");
        let cols = vec![col("c0", "real", true, false), col("c1", "int", false, true)];
        assert_eq!(where_of(pg, &cols, &rs, 1), "c0 = '0.1' AND c1 = 5");

        // MySQL dates: strict mode rejects '0000-00-00' in an UPDATE condition, so compare as text
        let cols = vec![
            col("c0", "int", true, false),
            col("c1", "date", false, true),
            col("c2", "datetime(3)", false, true),
            col("c3", "time", false, true),
        ];
        let rs = row(&[Some("1"), Some("0000-00-00"), Some("2024-05-01 10:20:30.125"), Some("-01:00:00")]);
        assert_eq!(where_of(mysql, &cols, &rs, 1), "c0 = 1 AND CAST(c1 AS CHAR) = '0000-00-00'");
        assert_eq!(where_of(mysql, &cols, &rs, 2), "c0 = 1 AND CAST(c2 AS CHAR) = '2024-05-01 10:20:30.125'");
        assert_eq!(where_of(mysql, &cols, &rs, 3), "c0 = 1 AND c3 = '-01:00:00'");
        let cols = vec![col("c0", "int", true, false), col("c1", "date", false, true)];
        let rs = row(&[Some("1"), Some("2024-05-01")]);
        assert_eq!(where_of(pg, &cols, &rs, 1), "c0 = 1 AND c1 = '2024-05-01'", "PostgreSQL has no zero dates");
    }

    #[test]
    fn input_ranges_and_mysql_specifics() {
        let k = |d, t| ValueKind::classify(d, t, &[]);
        // MySQL spatial types arrive as binary, read-only; in PostgreSQL point is text
        assert_eq!(k(Dialect::MySql, "point"), ValueKind::Binary);
        assert_eq!(k(Dialect::MySql, "geometry"), ValueKind::Binary);
        assert_eq!(k(Dialect::Postgres, "point"), ValueKind::Text);
        // TIME in MySQL is a signed interval with hours beyond a day
        let my = Dialect::MySql;
        assert!(parse_input(my, &ValueKind::Time, true, "-12:30:00").is_ok());
        assert!(parse_input(my, &ValueKind::Time, true, "838:59:59.000000").is_ok());
        assert!(parse_input(my, &ValueKind::Time, true, "1:2").is_err());
        // integers: no longer than 64 bits; SQLite would turn a larger number into REAL with lost digits
        assert!(parse_input(my, &ValueKind::Int, true, "18446744073709551615").is_ok());
        assert!(parse_input(my, &ValueKind::Int, true, "123456789012345678901").is_err());
        assert!(parse_input(Dialect::Sqlite, &ValueKind::Int, true, "9223372036854775807").is_ok());
        assert!(parse_input(Dialect::Sqlite, &ValueKind::Int, true, "9223372036854775808").is_err());
    }

    #[test]
    fn refuses_unidentifiable_rows() {
        let no_pk = vec![col("id", "integer", false, false), col("data", "blob", false, true)];
        assert!(target_for(Dialect::MySql, "s", "select id from t", &["id"], &no_pk).unwrap().keyless);
        // without a key and without columns to identify the row (the grid shows only a preview for blob), read-only
        assert!(target_for(Dialect::MySql, "s", "select data from t", &["data"], &no_pk).unwrap_err().contains("первичного ключа"));
        let pk = vec![col("id", "integer", true, false), col("v", "text", false, true)];
        assert!(target_for(Dialect::Postgres, "s", "select v from t", &["v"], &pk).unwrap_err().contains("«id»"));
        assert!(target_for(Dialect::Postgres, "s", "select v from t", &["v"], &[]).unwrap_err().contains("не найдена"));
    }

    #[test]
    fn keyless_rows_are_found_by_every_value() {
        let cols = vec![col("code", "text", false, false), col("qty", "integer", false, true), col("blob", "bytea", false, true)];
        let t = target_for(Dialect::Postgres, "public", "select * from t", &["code", "qty", "blob"], &cols).unwrap();
        assert!(t.keyless && t.key.is_empty());
        let rs = ResultSet {
            columns: vec!["code".into(), "qty".into(), "blob".into()],
            rows: vec![vec![Some("a".into()), None, Some("\\x00".into())]],
            ..Default::default()
        };
        let mut edits = BTreeMap::new();
        edits.insert((0, 1), Some("5".into()));
        let update = t.statements(&rs, &edits);
        assert_eq!(update.len(), 1);
        // both unchanged columns and the former NULL; bytea in PostgreSQL is shown in full, so it's compared
        assert!(update[0].contains("SET qty = 5"), "{}", update[0]);
        assert!(update[0].contains("(concat(code) COLLATE \"C\") = ('a'::text COLLATE \"C\")"), "{}", update[0]);
        assert!(update[0].contains("qty IS NULL"), "{}", update[0]);
        assert!(update[0].contains("concat(\"blob\")"), "{}", update[0]);
        // reread by the values after editing
        let reread = t.reread(&rs, &edits, 0).unwrap();
        assert!(reread.contains("qty = 5") && !reread.contains("IS NULL"), "{reread}");
        let delete = t.delete_statements(&rs, &BTreeSet::from([0])).unwrap();
        assert!(delete[0].starts_with("DELETE FROM public.t\nWHERE ") && delete[0].contains("qty IS NULL"), "{}", delete[0]);
        // a new row: INSERT as usual; in MySQL there is no way to reread it
        let values = BTreeMap::from([(0, Some("b".to_string()))]);
        assert!(t.insert_statement(&values).unwrap().starts_with("INSERT INTO public.t (code)"));
        let my_cols = vec![col("code", "text", false, false), col("qty", "integer", false, true), col("blob", "blob", false, true)];
        let my = target_for(Dialect::MySql, "db", "select * from t", &["code", "qty", "blob"], &my_cols).unwrap();
        // for MySQL blob the grid shows a preview, so it isn't used to find the row
        assert!(!my.delete_statements(&rs, &BTreeSet::from([0])).unwrap()[0].contains("blob"));
        assert_eq!(my.inserted_fetch(&values), None);
    }

    #[test]
    fn checks_original_values_and_rejects_incomplete_rows() {
        let cols = vec![col("id", "integer", true, false), col("name", "text", false, true), col("doc", "json", false, true)];
        let rs = ResultSet {
            columns: vec!["id".into(), "name".into(), "doc".into()],
            rows: vec![vec![Some("1".into()), None, Some("{\"x\":1}".into())]],
            ..Default::default()
        };
        let mut edits = BTreeMap::new();
        edits.insert((0, 1), Some("new".into()));
        edits.insert((0, 2), Some("{}".into()));
        let pg = target_for(Dialect::Postgres, "public", "select * from t", &["id", "name", "doc"], &cols).unwrap();
        let sql = pg.statements(&rs, &edits).join("");
        assert!(sql.contains("name IS NULL"));
        assert!(sql.contains("(concat(doc) COLLATE \"C\") = ('{\"x\":1}'::text COLLATE \"C\")"));
        let mysql = target_for(Dialect::MySql, "db", "select * from t", &["id", "name", "doc"], &cols).unwrap();
        assert!(mysql.statements(&rs, &edits).join("").contains("CAST(CONVERT(doc USING utf8mb4) AS BINARY) = CAST('{\"x\":1}' AS BINARY)"));
        let sqlite = target_for(Dialect::Sqlite, "main", "select * from t", &["id", "name", "doc"], &cols).unwrap();
        let sql = sqlite.statements(&rs, &edits).join("");
        assert!(sql.starts_with("UPDATE main.t"));
        assert!(sql.contains("doc COLLATE BINARY ="));
        let short = ResultSet { rows: vec![vec![]], ..rs };
        assert!(pg.statements(&short, &edits).is_empty());
    }

    #[test]
    fn renamed_columns_never_become_the_key() {
        let pg = Dialect::Postgres;
        // user_id under the name id: trusting the name, UPDATE would find someone else's row
        let e = target_for(pg, "public", "select user_id as id, title from books", &["id", "title"], &books()).unwrap_err();
        assert!(e.contains("«id»"), "{e}");
        let e = target_for(pg, "public", "select user_id id, title from books", &["id", "title"], &books()).unwrap_err();
        assert!(e.contains("«id»"), "an alias without AS too: {e}");
        // a type cast is an expression too
        assert!(target_for(pg, "public", "select id::text, title from books", &["id", "title"], &books()).is_err());

        // a substitution next to the real key: the key is the real id column, not the renamed one
        let t = target_for(pg, "public", "select user_id as id, id, title from books", &["id", "id", "title"], &books()).unwrap();
        assert_eq!(t.key, vec![1]);
        assert!(t.col(0).is_none(), "a renamed column isn't editable");
        let rs = ResultSet {
            columns: vec!["id".into(), "id".into(), "title".into()],
            rows: vec![vec![Some("777".into()), Some("5".into()), Some("x".into())]],
            ..Default::default()
        };
        let mut edits = BTreeMap::new();
        edits.insert((0, 2), Some("y".into()));
        assert_eq!(
            t.statements(&rs, &edits),
            vec!["UPDATE public.books\nSET title = 'y'\nWHERE id = 5 AND (concat(title) COLLATE \"C\") = ('x'::text COLLATE \"C\")".to_string()]
        );

        // a value of one column under another column's name: not editable
        let t = target_for(pg, "public", "select title as price, id from books", &["price", "id"], &books()).unwrap();
        assert!(t.col(0).is_none());
        // `*` and an expression with the same name: only the column from `*` is edited
        let t =
            target_for(pg, "public", "select *, upper(title) as title from books", &["id", "user_id", "title", "price", "title"], &books()).unwrap();
        assert!(t.col(2).is_some() && t.col(4).is_none());
    }

    #[test]
    fn column_mapping_checks() {
        let pg = Dialect::Postgres;
        // the column count doesn't match (table changed, hidden columns, etc.), editing is refused
        let e = target_for(pg, "public", "select * from books", &["id", "user_id", "title"], &books()).unwrap_err();
        assert!(e.contains("сопоставить"), "{e}");
        // someone else's qualifier
        assert!(target_for(pg, "public", "select x.id, title from books b", &["id", "title"], &books()).is_err());
        // its own alias and table name
        assert!(target_for(pg, "public", "select b.id, b.title from books b", &["id", "title"], &books()).is_ok());
        assert!(target_for(pg, "public", "select books.id, title from public.books", &["id", "title"], &books()).is_ok());
        // PostgreSQL: unquoted means lowercase
        assert!(target_for(pg, "public", "select ID, Title from Books", &["id", "title"], &books()).is_ok());
        let mixed = vec![col("id", "integer", true, false), col("Title", "text", false, true)];
        let t = target_for(pg, "public", "select id, \"Title\" from t", &["id", "Title"], &mixed).unwrap();
        assert!(t.col(1).is_some());
        let t = target_for(pg, "public", "select id, Title from t", &["id", "title"], &mixed).unwrap();
        assert!(t.col(1).is_none(), "unquoted Title is title, there is no other column");
        // MySQL: column names are case-insensitive
        let t = target_for(Dialect::MySql, "shop", "select ID, TITLE from books", &["ID", "TITLE"], &books()).unwrap();
        assert!(t.col(1).is_some());
        // NULL, TRUE etc. aren't columns
        let t = target_for(pg, "public", "select id, null, title from books", &["id", "?column?", "title"], &books()).unwrap();
        assert!(t.col(1).is_none());
        // ONLY in PostgreSQL isn't a table name
        assert!(parse_source("select * from only books", pg).is_none());
    }

    #[test]
    fn backslashes_survive_any_server_mode() {
        let pg = Dialect::Postgres;
        assert_eq!(literal(pg, &ValueKind::Text, &Some("C:\\temp\\it's".into())), "E'C:\\\\temp\\\\it''s'");
        assert_eq!(literal(pg, &ValueKind::Text, &Some("обычный 'текст'".into())), "'обычный ''текст'''");
        assert_eq!(literal(Dialect::MySql, &ValueKind::Text, &Some("a\\b".into())), "_utf8mb4 X'615C62'");
        assert_eq!(literal(Dialect::MySql, &ValueKind::Text, &Some("it's".into())), "'it''s'");
        assert_eq!(literal(Dialect::Sqlite, &ValueKind::Text, &Some("a\\b".into())), "'a\\b'", "in SQLite a backslash is not special");
    }

    #[test]
    fn calendar_helpers() {
        assert_eq!(date_prefix("2024-02-29 10:20:30+03"), Some((2024, 2, 29)));
        assert_eq!(date_prefix("2024-2-9"), None);
        assert_eq!(date_prefix("2024-13-01"), None);
        assert_eq!(time_of("2024-02-29 10:20:30.5+03"), (10, 20, 30, ".5+03".into()));
        assert_eq!(time_of("2024-02-29"), (0, 0, 0, String::new()));
        assert_eq!(set_date_time("2024-02-29 10:20:30.5+03", (2025, 1, 7), Some((10, 20, 30))), "2025-01-07 10:20:30.5+03");
        assert_eq!(set_date_time("2024-02-29T10:20:30Z", (2024, 2, 29), Some((23, 5, 0))), "2024-02-29 23:05:00Z");
        assert_eq!(set_date_time("", (2025, 1, 7), Some((0, 0, 0))), "2025-01-07 00:00:00");
        assert_eq!(set_date_time("2024-02-29", (2025, 12, 31), None), "2025-12-31");
        assert_eq!((days_in_month(2024, 2), days_in_month(2025, 2), days_in_month(1900, 2), days_in_month(2000, 2)), (29, 28, 28, 29));
        assert_eq!((days_in_month(2025, 4), days_in_month(2025, 12), days_in_month(2025, 13)), (30, 31, 0));
    }

    #[test]
    fn finds_source_table() {
        let pg = Dialect::Postgres;
        let st = |s: &str| source_table(s, pg);
        assert_eq!(st("select * from books.books where user_id = 10782259"), Some((Some("books".into()), "books".into())));
        assert_eq!(st("SELECT id, price FROM Books b ORDER BY id"), Some((None, "books".into())), "unquoted goes to lowercase");
        assert_eq!(st("select * from \"My Table\" as t limit 10;"), Some((None, "My Table".into())));
        assert_eq!(
            st("select * from t where id in (select id from u join v on true)"),
            Some((None, "t".into())),
            "a subquery doesn't get in the way"
        );
        assert_eq!(st("select extract(year from d), id from t"), Some((None, "t".into())));
        assert_eq!(st("-- комментарий\nselect * from t"), Some((None, "t".into())));
        assert_eq!(st("select * from a join b on a.id = b.id"), None);
        assert_eq!(st("select * from a, b"), None);
        assert_eq!(st("select g, count(*) from t group by g"), None);
        assert_eq!(st("select distinct g from t"), None);
        assert_eq!(st("select 1 union select 2"), None);
        assert_eq!(st("with x as (select 1) select * from x"), None);
        assert_eq!(st("select * from (select 1) s"), None);
        assert_eq!(st("update t set a = 1"), None);
        assert_eq!(source_table("select * from `shop`.`Items` i", Dialect::MySql), Some((Some("shop".into()), "Items".into())));
    }

    // ───────────── edge cases: nasty values and names, careless input ─────────────

    /// Nasty strings: everything that breaks escaping (quotes, backslashes, comments,
    /// $$-strings, ";", NUL, unicode) and thousands of deterministically shuffled combinations of the same characters.
    fn nasty_strings() -> Vec<String> {
        let mut v: Vec<String> = [
            "",
            "'",
            "''",
            "\\",
            "\\'",
            "'\\",
            "конец\\",
            "\\\\'",
            "'; DROP TABLE t; --",
            "\\'; DROP TABLE t; --",
            "' OR '1'='1",
            "$$",
            "$a$'$a$",
            "*/",
            "/*",
            "--",
            "#",
            ";",
            "\"",
            "`",
            "\u{0}",
            "a\u{0}'",
            "\n",
            "\r\n",
            "’ʼ“＇",
            "e\u{301}",
            "👨\u{200D}👩",
            "привет",
            "E'",
            "X'41'",
            "_utf8mb4'",
            "N'",
            "U&'\\0041'",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let alphabet =
            ['\'', '\\', '"', '`', ';', '-', '/', '*', '$', '#', '\n', '\r', 'a', 'я', '\0', ' ', 'E', 'X', '_', '(', ')', '?', '%', '😀', '\u{301}'];
        let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for _ in 0..3000 {
            let len = (next() % 12) as usize + 1;
            v.push((0..len).map(|_| alphabet[(next() % alphabet.len() as u64) as usize]).collect());
        }
        v
    }

    /// String literals of a query as the server reads them: '…' ('' inside), E'…' (escape is only
    /// a doubled backslash), hexadecimal X'…'. An unterminated literal or a lone quote
    /// inside is a panic: it means the value escaped the literal.
    fn decoded_literals(q: &str, d: Dialect) -> Vec<String> {
        let toks: Vec<Token> = sql::tokenize(q, d).into_iter().filter(|t| t.kind != Tok::Space).collect();
        let mut out = Vec::new();
        for (i, t) in toks.iter().enumerate() {
            if t.kind != Tok::Str {
                continue;
            }
            let text = &q[t.start..t.end];
            if i > 0 && q[toks[i - 1].start..toks[i - 1].end].eq_ignore_ascii_case("X") {
                let hex = &text[1..text.len() - 1];
                let bytes: Vec<u8> = (0..hex.len()).step_by(2).map(|j| u8::from_str_radix(&hex[j..j + 2], 16).unwrap()).collect();
                out.push(String::from_utf8(bytes).expect("UTF-8 in X'…'"));
                continue;
            }
            let (body, backslash) = match text.strip_prefix(['E', 'e']) {
                Some(rest) if d != Dialect::MySql => (rest, true),
                _ => (text, d == Dialect::MySql),
            };
            assert!(body.len() >= 2 && body.starts_with('\'') && body.ends_with('\''), "unterminated literal: {text:?} in {q:?}");
            let mut s = String::new();
            let mut it = body[1..body.len() - 1].chars();
            while let Some(c) = it.next() {
                match c {
                    '\\' if backslash => {
                        assert_eq!(it.next(), Some('\\'), "escape sequence not from the generator in {q:?}");
                        s.push('\\');
                    }
                    '\'' => {
                        assert_eq!(it.next(), Some('\''), "a lone quote inside the literal in {q:?}");
                        s.push('\'');
                    }
                    c => s.push(c),
                }
            }
            out.push(s);
        }
        out
    }

    /// Query shape without values: literals are "?", quoted names are "#". The literal's written form
    /// (`_utf8mb4 X'…'`, `_utf8mb4'…'`, `E'…'`) is "?" too. A comment in a generated query is an error.
    fn skeleton(q: &str, d: Dialect) -> String {
        let toks: Vec<Token> = sql::tokenize(q, d).into_iter().filter(|t| t.kind != Tok::Space).collect();
        let text = |t: &Token| &q[t.start..t.end];
        let mut out = Vec::new();
        for (i, t) in toks.iter().enumerate() {
            let next_is_str = |k: usize| toks.get(i + k).is_some_and(|n| n.kind == Tok::Str);
            match t.kind {
                Tok::Word if text(t).eq_ignore_ascii_case("_utf8mb4") && (next_is_str(1) || next_is_str(2)) => {}
                Tok::Word if text(t).eq_ignore_ascii_case("X") && next_is_str(1) => {}
                Tok::Str => out.push("?".to_string()),
                Tok::QuotedIdent => out.push("#".to_string()),
                Tok::LineComment | Tok::BlockComment => panic!("comment in a generated query: {q:?}"),
                _ => out.push(text(t).to_ascii_uppercase()),
            }
        }
        out.join(" ")
    }

    const DIALECTS: [Dialect; 3] = [Dialect::Postgres, Dialect::MySql, Dialect::Sqlite];

    /// Whatever the user typed and whatever is in the cell, it becomes exactly one string literal in the query:
    /// the shape of UPDATE and DELETE is the same for any value, there is no ";" outside literals, the query is one,
    /// and the literal reads back into exactly that value. Otherwise the value would become part of the SQL.
    #[test]
    fn any_value_stays_exactly_one_literal() {
        for d in DIALECTS {
            let cols = vec![col("id", "integer", true, false), col("v", "text", false, true), col("w", "text", false, true)];
            let t = target_for(d, "s", "select * from t", &["id", "v", "w"], &cols).unwrap();
            let rs_of = |v: &str| ResultSet {
                columns: vec!["id".into(), "v".into(), "w".into()],
                rows: vec![vec![Some("1".into()), Some(v.to_string()), Some("w".into())]],
                ..Default::default()
            };
            let update = |old: &str, new: &str| {
                let mut edits = BTreeMap::new();
                edits.insert((0, 1), Some(new.to_string()));
                let s = t.statements(&rs_of(old), &edits);
                assert_eq!(s.len(), 1);
                s[0].clone()
            };
            let delete = |old: &str| t.delete_statements(&rs_of(old), &BTreeSet::from([0])).unwrap().remove(0);
            for s in nasty_strings() {
                // an empty string in PostgreSQL adds "IS NOT NULL", so compare with the same harmless case
                let plain = if s.is_empty() { "" } else { "a" };
                for (q, benign) in [(update(&s, "b"), update(plain, "b")), (update("a", &s), update("a", "b")), (delete(&s), delete(plain))] {
                    assert_eq!(skeleton(&q, d), skeleton(&benign, d), "{d:?}: value {s:?} changed the query shape:\n{q}");
                    assert_eq!(sql::split(&q, d).len(), 1, "{d:?}: {q:?}");
                    assert!(decoded_literals(&q, d).contains(&s), "{d:?}: value {s:?} doesn't read back from\n{q}");
                }
            }
        }
    }

    /// Schema, table and column names from the catalog don't become part of the SQL either: always one quoted name.
    #[test]
    fn any_name_stays_exactly_one_identifier() {
        let names = [
            "a\"b",
            "a`b",
            "a;b",
            "x\"; DROP TABLE t; --",
            "x`; DROP TABLE t; --",
            "a'b",
            "a\\b",
            "\"",
            "`",
            "--x",
            "x/*",
            "Ünï cødé",
            "Сотрудники",
            "select",
            "1abc",
            "$x",
        ];
        for d in DIALECTS {
            let unquote_ident = |s: &str| {
                let q = if d == Dialect::MySql { '`' } else { '"' };
                assert!(s.len() >= 2 && s.starts_with(q) && s.ends_with(q), "{s}");
                s[1..s.len() - 1].replace(&format!("{q}{q}"), &q.to_string())
            };
            let shape = |name: &str| {
                let cols = vec![col("id", "integer", true, false), col(name, "text", false, true)];
                let q = SourceQuery { schema: Some(name.to_string()), table: name.to_string(), alias: None, items: vec![SelectItem::All] };
                let t = EditTarget::build(d, name, &q, &["id".to_string(), name.to_string()], &cols).unwrap();
                let rs =
                    ResultSet { columns: vec!["id".into(), name.into()], rows: vec![vec![Some("1".into()), Some("x".into())]], ..Default::default() };
                let mut edits = BTreeMap::new();
                edits.insert((0, 1), Some("y".into()));
                let mut all = t.statements(&rs, &edits);
                all.extend(t.delete_statements(&rs, &BTreeSet::from([0])).unwrap());
                all.extend(t.reread(&rs, &edits, 0));
                all
            };
            // a harmless name that also needs quotes gives the same query shape
            let benign = shape("Q Q");
            for name in names {
                for (q, b) in shape(name).iter().zip(&benign) {
                    assert_eq!(skeleton(q, d), skeleton(b, d), "{d:?}: name {name:?} changed the query shape:\n{q}");
                    assert_eq!(sql::split(q, d).len(), 1, "{d:?}: {q:?}");
                    let idents: Vec<String> =
                        sql::tokenize(q, d).iter().filter(|t| t.kind == Tok::QuotedIdent).map(|t| unquote_ident(&q[t.start..t.end])).collect();
                    assert!(idents.iter().filter(|i| *i == name).count() >= 3, "{d:?}: {name:?} → {idents:?}\n{q}");
                }
            }
        }
    }

    /// Careless input doesn't silently turn into a different number, date or UUID: the editor refuses.
    #[test]
    fn careless_input_is_refused_not_reinterpreted() {
        let (pg, my, lite) = (Dialect::Postgres, Dialect::MySql, Dialect::Sqlite);
        let dec = |d, s: &str| parse_input(d, &ValueKind::Decimal, true, s);
        let int = |d, s: &str| parse_input(d, &ValueKind::Int, true, s);
        // "1,000": a thousand with a group separator or one whole? Writing 1 instead of 1000 would corrupt data
        for s in ["1,000", "12,345", "100,000", "-1,000", "+2,500", " 7,000 "] {
            for d in DIALECTS {
                let e = dec(d, s).unwrap_err();
                assert!(e.contains("Неоднозначно"), "{s}: {e}");
            }
        }
        // unambiguous cases with a comma work as before
        assert_eq!(dec(pg, "1,5"), Ok(Some("1.5".into())));
        assert_eq!(dec(pg, "12,50"), Ok(Some("12.50".into())));
        assert_eq!(dec(pg, "0,125"), Ok(Some("0.125".into())));
        assert_eq!(dec(pg, "1234,567"), Ok(Some("1234.567".into())), "groups of three digits aren't written this way");
        assert_eq!(dec(pg, "1,0000"), Ok(Some("1.0000".into())));
        assert_eq!(dec(pg, "1.000"), Ok(Some("1.000".into())), "with a dot it's unambiguous");
        // group separators, foreign digits, units of measure: not a number
        for s in [
            "1 000",
            "1\u{a0}000",
            "1,000,000",
            "1.000,5",
            "1,000.5",
            "1.2.3",
            ".",
            "-",
            "+",
            "e5",
            "1e",
            "1e+",
            "0x1F",
            "١٫٥",
            "１２",
            "∞",
            "1/2",
            "½",
            "12%",
            "$5",
            "5 руб",
            "NaN",
        ] {
            assert!(dec(my, s).is_err(), "{s:?}");
        }
        // integers: digits only, no rounding, separators or exponent
        for s in ["1.0", "1,0", "1e3", "1 000", "1,000", "0x10", "--5", "+-5", "5-", "١٢", "１２", "12abc", "٣", "1_000"] {
            for d in DIALECTS {
                assert!(int(d, s).is_err(), "{d:?}: {s:?}");
            }
        }
        assert_eq!(int(pg, "+007"), Ok(Some("007".into())));
        // text is taken literally: "NULL" is a string, leading and trailing spaces and tabs stay
        assert_eq!(parse_input(pg, &ValueKind::Text, true, "NULL"), Ok(Some("NULL".into())));
        assert_eq!(literal(pg, &ValueKind::Text, &Some("NULL".into())), "'NULL'");
        assert_eq!(parse_input(pg, &ValueKind::Text, true, "  a \t"), Ok(Some("  a \t".into())));
        // boolean: what isn't recognized isn't false
        for s in ["2", "-1", "истина", "yes!", "tru", "o"] {
            assert!(parse_input(pg, &ValueKind::Bool, true, s).is_err(), "{s}");
        }
        // UUID: dashes only in their places
        assert!(parse_input(lite, &ValueKind::Uuid, true, "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11").is_ok());
        assert!(parse_input(lite, &ValueKind::Uuid, true, "A0EEBC999C0B4EF8BB6D6BB9BD380A11").is_ok());
        for s in [
            "a0eebc999-c0b-4ef8-bb6d-6bb9bd380a11",
            "a0eebc99-9c0b-4ef8-bb6d6-bb9bd380a11",
            "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a1g",
            "a0eebc99–9c0b–4ef8–bb6d–6bb9bd380a11",
            "{a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11}",
            "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11-",
        ] {
            assert!(parse_input(lite, &ValueKind::Uuid, true, s).is_err(), "{s}");
        }
        // time: a sign with no digits at the end is an unfinished time zone
        for s in ["12:00+", "12:00-", "12:00 +", "12:00:00Z+"] {
            assert!(parse_input(pg, &ValueKind::Time, true, s).is_err(), "{s}");
        }
        assert!(parse_input(pg, &ValueKind::Time, true, "12:00+03").is_ok());
    }

    /// SQLite stores anything: an app is the only thing that checks a nonexistent date or time.
    /// In PostgreSQL and MySQL the server still checks the days (see `validates_input`).
    #[test]
    fn sqlite_dates_and_times_are_checked_by_the_app() {
        let ok = |k: &ValueKind, s: &str| parse_input(Dialect::Sqlite, k, true, s).is_ok();
        for s in ["2024-02-29", "2000-02-29", "1999-12-31", "2024-1-9"] {
            assert!(ok(&ValueKind::Date, s), "{s}");
        }
        for s in ["2023-02-29", "1900-02-29", "2024-02-30", "2024-04-31", "2024-13-01", "2024-00-10", "2024-01-00", "2024-01-32"] {
            assert!(!ok(&ValueKind::Date, s), "{s}");
            assert!(!ok(&ValueKind::DateTime, &format!("{s} 10:00:00")), "{s}");
            assert!(!ok(&ValueKind::DateTime, s), "{s}");
        }
        assert!(ok(&ValueKind::DateTime, "2024-02-29 23:59:59.999"));
        assert!(ok(&ValueKind::DateTime, "2024-02-29T00:00"));
        for s in ["2024-01-01 24:01", "2024-01-01 10:60", "2024-01-01 10:00:61", "2024-01-01 99:00", "2024-01-01 -01:00"] {
            assert!(!ok(&ValueKind::DateTime, s), "{s}");
        }
        assert!(ok(&ValueKind::Time, "23:59:59"));
        for s in ["10:60", "10:00:61", "25:00", "-01:00", "838:00:00"] {
            assert!(!ok(&ValueKind::Time, s), "{s}");
        }
        assert!(parse_input(Dialect::Postgres, &ValueKind::Date, true, "2024-02-30").is_ok(), "PostgreSQL will check it itself");
        assert!(parse_input(Dialect::MySql, &ValueKind::Time, true, "838:00:00").is_ok(), "TIME in MySQL is an interval");
    }
}
