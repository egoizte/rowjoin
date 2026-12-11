//! Importing data into a table: reading a file (CSV and other delimited text files, Excel, JSON),
//! mapping file columns to table columns and converting values to SQL literals.
//! Writing to the DB — `db::import`: all rows are checked first, then one transaction.

use crate::db::ColumnInfo;
use crate::edit::{self, EditCol, Unset, ValueKind};
use crate::export::Delimiter;
use crate::sql::Dialect;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A value from the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Src {
    /// An unquoted empty field, an empty Excel cell: NULL or an empty string — decided by the column (see [`value`])
    Empty,
    /// Explicit NULL: the text "NULL as" in CSV, `null` or a missing key in JSON
    Null,
    Text(String),
}

static EMPTY: Src = Src::Empty;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Format {
    #[default]
    Csv,
    Excel,
    Json,
}

impl Format {
    pub const ALL: [Format; 3] = [Format::Csv, Format::Excel, Format::Json];

    pub fn label(self) -> &'static str {
        match self {
            Format::Csv => "CSV / TSV",
            Format::Excel => "Excel (xlsx, xls, ods)",
            Format::Json => "JSON",
        }
    }

    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            Format::Csv => &["csv", "tsv", "txt", "tab", "psv"],
            Format::Excel => &["xlsx", "xlsm", "xlsb", "xls", "ods"],
            Format::Json => &["json", "jsonl", "ndjson"],
        }
    }

    /// Format by file extension; an unknown extension — CSV.
    pub fn of_path(path: &Path) -> Format {
        let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        Format::ALL.into_iter().find(|f| f.extensions().contains(&ext.as_str())).unwrap_or_default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf16Le,
    Utf16Be,
    Windows1251,
}

impl Encoding {
    pub const ALL: [Encoding; 4] = [Encoding::Utf8, Encoding::Windows1251, Encoding::Utf16Le, Encoding::Utf16Be];

    pub fn label(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf16Le => "UTF-16 LE",
            Encoding::Utf16Be => "UTF-16 BE",
            Encoding::Windows1251 => "Windows-1251",
        }
    }

    /// By the BOM; without it — UTF-8 if the bytes read as UTF-8, otherwise Windows-1251
    /// (this is how Excel saves CSV on Russian Windows).
    pub fn detect(bytes: &[u8]) -> Encoding {
        if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) || std::str::from_utf8(bytes).is_ok() {
            Encoding::Utf8
        } else if bytes.starts_with(&[0xFF, 0xFE]) {
            Encoding::Utf16Le
        } else if bytes.starts_with(&[0xFE, 0xFF]) {
            Encoding::Utf16Be
        } else {
            Encoding::Windows1251
        }
    }

    /// The file text without the BOM.
    pub fn decode(self, bytes: &[u8]) -> Result<String, String> {
        let enc = match self {
            Encoding::Utf8 => {
                let body = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(bytes);
                return String::from_utf8(body.to_vec()).map_err(|e| {
                    let line = body[..e.utf8_error().valid_up_to()].iter().filter(|b| **b == b'\n').count() + 1;
                    t!("import-not-utf8", line = line)
                });
            }
            Encoding::Utf16Le => encoding_rs::UTF_16LE,
            Encoding::Utf16Be => encoding_rs::UTF_16BE,
            Encoding::Windows1251 => encoding_rs::WINDOWS_1251,
        };
        let (text, bad) = enc.decode_with_bom_removal(bytes);
        if bad {
            return Err(t!("import-bad-encoding", encoding = self.label()));
        }
        Ok(text.into_owned())
    }
}

/// Import dialog settings remembered between runs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// Folder the file was last taken from
    pub dir: String,
    /// The first row of CSV and of an Excel sheet — column names
    pub header: bool,
    /// CSV field text that means NULL (empty — only an empty field)
    pub null_text: String,
}

impl Default for Prefs {
    fn default() -> Self {
        Self { dir: String::new(), header: true, null_text: String::new() }
    }
}

/// How to read the file.
#[derive(Clone, Debug, PartialEq)]
pub struct ReadOpts {
    pub path: PathBuf,
    pub format: Format,
    /// `None` — detect from the file
    pub delimiter: Option<Delimiter>,
    pub encoding: Option<Encoding>,
    pub header: bool,
    pub null_text: String,
    /// Excel sheet; `None` — the first one
    pub sheet: Option<String>,
}

/// The rows read.
#[derive(Debug, Default)]
pub struct Data {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Src>>,
    /// Where each data row starts in the file: text or sheet line number (from 1), for a JSON array — record number
    pub lines: Vec<u32>,
    /// Numbers in `lines` are JSON array records, not lines
    pub records: bool,
    /// Column names taken from the file (header, JSON keys) — match by name, not by order
    pub named: bool,
    /// Shortest and longest data row (fields): differing counts usually mean a wrong delimiter
    pub widths: (usize, usize),
}

impl Data {
    pub fn get(&self, row: usize, col: usize) -> &Src {
        self.rows.get(row).and_then(|r| r.get(col)).unwrap_or(&EMPTY)
    }

    /// Where data row `i` is in the file — for error messages.
    pub fn at(&self, i: usize) -> String {
        let n = self.lines.get(i).copied().unwrap_or(0);
        if self.records { t!("import-at-record", n = n) } else { t!("import-at-line", n = n) }
    }

    /// Data rows `first..=last` — for batched error messages.
    pub fn span(&self, first: usize, last: usize) -> String {
        if first == last {
            return self.at(first);
        }
        let (from, to) = (self.lines.get(first).copied().unwrap_or(0), self.lines.get(last).copied().unwrap_or(0));
        if self.records { t!("import-at-records", from = from, to = to) } else { t!("import-at-lines", from = from, to = to) }
    }
}

/// The file is read: rows and what was detected while reading.
#[derive(Clone, Debug)]
pub struct Loaded {
    pub data: Arc<Data>,
    pub delimiter: Delimiter,
    pub encoding: Encoding,
    pub sheets: Vec<String>,
    pub sheet: String,
}

pub fn read(o: &ReadOpts) -> Result<Loaded, String> {
    match o.format {
        Format::Csv => {
            let bytes = std::fs::read(&o.path).map_err(|e| e.to_string())?;
            let encoding = o.encoding.unwrap_or_else(|| Encoding::detect(&bytes));
            let text = encoding.decode(&bytes)?;
            drop(bytes);
            let delimiter = o.delimiter.unwrap_or_else(|| detect_delimiter(&text, &o.null_text));
            let (rows, lines) = parse_csv(&text, delimiter.char(), &o.null_text, usize::MAX)?;
            let data = table(rows, lines, o.header);
            Ok(Loaded { data: Arc::new(data), delimiter, encoding, sheets: Vec::new(), sheet: String::new() })
        }
        Format::Excel => read_excel(o),
        Format::Json => {
            let bytes = std::fs::read(&o.path).map_err(|e| e.to_string())?;
            let encoding = o.encoding.unwrap_or_else(|| Encoding::detect(&bytes));
            let data = parse_json(&encoding.decode(&bytes)?, o.header)?;
            Ok(Loaded { data: Arc::new(data), delimiter: Delimiter::Comma, encoding, sheets: Vec::new(), sheet: String::new() })
        }
    }
}

/// CSV records (RFC 4180) and the text line number each starts at. A quoted field may contain
/// the delimiter, a newline and a doubled quote; line endings are CRLF, LF or CR; empty lines are skipped.
/// An unquoted empty field is [`Src::Empty`], a field equal to `null_text` without quotes is [`Src::Null`]; a quoted
/// field is always text. `limit` is how many records to read (for delimiter detection).
pub fn parse_csv(text: &str, delim: char, null_text: &str, limit: usize) -> Result<(Vec<Vec<Src>>, Vec<u32>), String> {
    let mut rows = Vec::new();
    let mut lines = Vec::new();
    let mut rec: Vec<Src> = Vec::new();
    let mut field = String::new();
    // the field started with a quote; currently inside quotes
    let (mut quoted, mut in_quotes) = (false, false);
    let mut line: u32 = 1;
    let mut rec_line: u32 = 1;
    let finish = |field: &mut String, quoted: bool, rec: &mut Vec<Src>| {
        let s = std::mem::take(field);
        rec.push(if quoted {
            Src::Text(s)
        } else if s.is_empty() {
            Src::Empty
        } else if !null_text.is_empty() && s == null_text {
            Src::Null
        } else {
            Src::Text(s)
        });
    };
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if in_quotes {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => in_quotes = false,
                _ => {
                    if c == '\n' || (c == '\r' && chars.peek() != Some(&'\n')) {
                        line += 1;
                    }
                    field.push(c);
                }
            }
            continue;
        }
        match c {
            '"' if field.is_empty() && !quoted => {
                quoted = true;
                in_quotes = true;
            }
            '\r' | '\n' => {
                if c == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                if !rec.is_empty() || !field.is_empty() || quoted {
                    finish(&mut field, quoted, &mut rec);
                    rows.push(std::mem::take(&mut rec));
                    lines.push(rec_line);
                    if rows.len() >= limit {
                        return Ok((rows, lines));
                    }
                }
                quoted = false;
                line += 1;
                rec_line = line;
            }
            c if c == delim => {
                finish(&mut field, quoted, &mut rec);
                quoted = false;
            }
            // a quote in the middle of an unquoted field and text after a closing quote — as-is (as Excel reads it)
            _ => field.push(c),
        }
    }
    if in_quotes {
        return Err(t!("import-unclosed-quote", line = rec_line));
    }
    if !rec.is_empty() || !field.is_empty() || quoted {
        finish(&mut field, quoted, &mut rec);
        rows.push(rec);
        lines.push(rec_line);
    }
    Ok((rows, lines))
}

/// The delimiter under which the file's first rows split into the same and largest number of fields.
pub fn detect_delimiter(text: &str, null_text: &str) -> Delimiter {
    let mut best = (Delimiter::Comma, (false, 0usize));
    for d in [Delimiter::Tab, Delimiter::Semicolon, Delimiter::Comma, Delimiter::Pipe] {
        let Ok((rows, _)) = parse_csv(text, d.char(), null_text, 50) else { continue };
        let Some(first) = rows.first().map(Vec::len) else { continue };
        let score = (rows.iter().all(|r| r.len() == first), first);
        if first > 1 && score > best.1 {
            best = (d, score);
        }
    }
    best.0
}

/// File rows as a table: column names from the first row (or "Column N"), the rest is data.
fn table(mut rows: Vec<Vec<Src>>, mut lines: Vec<u32>, header: bool) -> Data {
    let names: Vec<String> = if header && !rows.is_empty() {
        lines.remove(0);
        rows.remove(0)
            .into_iter()
            .map(|v| match v {
                Src::Text(s) => s.trim().to_string(),
                Src::Empty | Src::Null => String::new(),
            })
            .collect()
    } else {
        Vec::new()
    };
    let widths = (rows.iter().map(Vec::len).min().unwrap_or(0), rows.iter().map(Vec::len).max().unwrap_or(0));
    let width = names.len().max(widths.1);
    let columns = (0..width).map(|i| names.get(i).filter(|n| !n.is_empty()).cloned().unwrap_or_else(|| t!("import-column-n", n = i + 1))).collect();
    Data { columns, rows, lines, records: false, named: header, widths }
}

fn read_excel(o: &ReadOpts) -> Result<Loaded, String> {
    use calamine::Reader;
    let mut wb = calamine::open_workbook_auto(&o.path).map_err(|e| e.to_string())?;
    let sheets = wb.sheet_names();
    let sheet = match &o.sheet {
        Some(s) if sheets.contains(s) => s.clone(),
        Some(s) => return Err(t!("import-sheet-missing", sheet = s.as_str())),
        None => sheets.first().cloned().ok_or_else(|| t!("import-no-sheets"))?,
    };
    let range = wb.worksheet_range(&sheet).map_err(|e| e.to_string())?;
    let first = range.start().map_or(0, |(r, _)| r);
    let mut rows = Vec::new();
    let mut lines = Vec::new();
    for (i, row) in range.rows().enumerate() {
        let mut vals: Vec<Src> = row.iter().map(excel_value).collect();
        while vals.last() == Some(&Src::Empty) {
            vals.pop();
        }
        // empty sheet rows are skipped, like empty CSV lines
        if !vals.is_empty() {
            rows.push(vals);
            lines.push(first + i as u32 + 1);
        }
    }
    let data = table(rows, lines, o.header);
    Ok(Loaded { data: Arc::new(data), delimiter: Delimiter::Comma, encoding: Encoding::Utf8, sheets, sheet })
}

fn excel_value(v: &calamine::Data) -> Src {
    use calamine::Data as X;
    match v {
        X::Empty => Src::Empty,
        X::String(s) if s.is_empty() => Src::Empty,
        X::String(s) => Src::Text(s.clone()),
        X::Int(i) => Src::Text(i.to_string()),
        X::Float(f) => Src::Text(number_text(*f)),
        X::Bool(b) => Src::Text(b.to_string()),
        X::DateTime(dt) => Src::Text(excel_datetime(dt)),
        X::DateTimeIso(s) => Src::Text(s.replacen('T', " ", 1)),
        X::DurationIso(s) => Src::Text(s.clone()),
        X::Error(e) => Src::Text(e.to_string()),
    }
}

/// An Excel number as text: an integer without ".0", a fraction in its shortest exact form, without an exponent.
fn number_text(f: f64) -> String {
    if f.fract() == 0.0 && f.abs() < 1e15 { format!("{}", f as i64) } else { format!("{f}") }
}

/// Excel date and time as text "YYYY-MM-DD[ HH:MM:SS[.mmm]]"; time without a date (and durations) — "HH:MM:SS".
fn excel_datetime(dt: &calamine::ExcelDateTime) -> String {
    let v = dt.as_f64();
    if dt.is_duration() || (0.0..1.0).contains(&v) {
        let ms = (v * 86_400_000.0).round() as i64;
        let (h, m, s, milli) = (ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000);
        return if milli > 0 { format!("{h:02}:{m:02}:{s:02}.{milli:03}") } else { format!("{h:02}:{m:02}:{s:02}") };
    }
    let (y, mo, d, h, mi, s, ms) = dt.to_ymd_hms_milli();
    match (h, mi, s, ms) {
        (0, 0, 0, 0) => format!("{y:04}-{mo:02}-{d:02}"),
        (_, _, _, 0) => format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}"),
        _ => format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}.{ms:03}"),
    }
}

/// A JSON record: an object is pairs in key order (a plain `serde_json::Value` sorts them).
enum Rec {
    Obj(Vec<(String, serde_json::Value)>),
    Arr(Vec<serde_json::Value>),
    Other,
}

impl<'de> Deserialize<'de> for Rec {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = Rec;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("JSON")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut m: A) -> Result<Rec, A::Error> {
                let mut v = Vec::new();
                while let Some(e) = m.next_entry::<String, serde_json::Value>()? {
                    v.push(e);
                }
                Ok(Rec::Obj(v))
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut s: A) -> Result<Rec, A::Error> {
                let mut v = Vec::new();
                while let Some(e) = s.next_element::<serde_json::Value>()? {
                    v.push(e);
                }
                Ok(Rec::Arr(v))
            }
            fn visit_bool<E>(self, _: bool) -> Result<Rec, E> {
                Ok(Rec::Other)
            }
            fn visit_i64<E>(self, _: i64) -> Result<Rec, E> {
                Ok(Rec::Other)
            }
            fn visit_u64<E>(self, _: u64) -> Result<Rec, E> {
                Ok(Rec::Other)
            }
            fn visit_f64<E>(self, _: f64) -> Result<Rec, E> {
                Ok(Rec::Other)
            }
            fn visit_str<E>(self, _: &str) -> Result<Rec, E> {
                Ok(Rec::Other)
            }
            fn visit_unit<E>(self) -> Result<Rec, E> {
                Ok(Rec::Other)
            }
        }
        d.deserialize_any(V)
    }
}

/// Records are a JSON array or JSON Lines (one object per line). Columns are object keys in order of appearance;
/// an array of arrays — columns by position, the first row holds names if `header`.
pub fn parse_json(text: &str, header: bool) -> Result<Data, String> {
    let text = text.trim_start_matches('\u{feff}');
    let bad = |e: serde_json::Error, line: usize| t!("import-json-error", line = line, error = e.to_string());
    let (recs, lines, records): (Vec<Rec>, Vec<u32>, bool) = if text.trim_start().starts_with('[') {
        let recs: Vec<Rec> = serde_json::from_str(text).map_err(|e| {
            let line = e.line();
            bad(e, line)
        })?;
        let n = recs.len() as u32;
        (recs, (1..=n).collect(), true)
    } else {
        let mut recs = Vec::new();
        let mut lines = Vec::new();
        for (i, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            recs.push(serde_json::from_str::<Rec>(line).map_err(|e| bad(e, i + 1))?);
            lines.push(i as u32 + 1);
        }
        (recs, lines, false)
    };
    let shown = |n: u32| if records { t!("import-at-record", n = n) } else { t!("import-at-line", n = n) };
    let value = |v: serde_json::Value| match v {
        serde_json::Value::Null => Src::Null,
        serde_json::Value::String(s) => Src::Text(s),
        serde_json::Value::Number(n) => Src::Text(n.to_string()),
        serde_json::Value::Bool(b) => Src::Text(b.to_string()),
        other => Src::Text(other.to_string()),
    };
    if recs.iter().all(|r| matches!(r, Rec::Arr(_))) && !recs.is_empty() {
        let rows: Vec<Vec<Src>> =
            recs.into_iter().map(|r| if let Rec::Arr(v) = r { v.into_iter().map(value).collect() } else { Vec::new() }).collect();
        let mut data = table(rows, lines, header);
        data.records = records;
        return Ok(data);
    }
    let mut columns: Vec<String> = Vec::new();
    let mut objs = Vec::with_capacity(recs.len());
    for (rec, line) in recs.into_iter().zip(&lines) {
        let Rec::Obj(pairs) = rec else { return Err(t!("import-json-not-object", at = shown(*line))) };
        for (k, _) in &pairs {
            if !columns.contains(k) {
                columns.push(k.clone());
            }
        }
        objs.push(pairs);
    }
    let rows: Vec<Vec<Src>> = objs
        .into_iter()
        .map(|pairs| {
            let mut row = vec![Src::Null; columns.len()];
            for (k, v) in pairs {
                if let Some(i) = columns.iter().position(|c| *c == k) {
                    row[i] = value(v);
                }
            }
            row
        })
        .collect();
    let w = columns.len();
    Ok(Data { columns, rows, lines, records, named: true, widths: (w, w) })
}

/// Table columns in the form value editing understands.
pub fn table_columns(d: Dialect, cols: &[ColumnInfo]) -> Vec<EditCol> {
    cols.iter()
        .map(|c| EditCol {
            name: c.name.clone(),
            data_type: c.data_type.clone(),
            kind: ValueKind::classify(d, &c.data_type, &c.enum_values),
            nullable: c.nullable,
            default: c.default.clone(),
            generated: c.generated,
        })
        .collect()
}

/// Which file column fills each table column: by name (ignoring case, spaces and "_")
/// or, if the file has no names, by position. Read-only columns are not filled.
pub fn auto_map(targets: &[EditCol], source: &[String], by_name: bool) -> Vec<Option<usize>> {
    let norm = |s: &str| s.trim().to_lowercase().chars().filter(|c| !matches!(c, ' ' | '_' | '-')).collect::<String>();
    targets
        .iter()
        .enumerate()
        .map(|(i, t)| {
            if !t.writable() {
                None
            } else if by_name {
                let name = t.name.to_lowercase();
                source.iter().position(|s| s.trim().to_lowercase() == name).or_else(|| source.iter().position(|s| norm(s) == norm(&t.name)))
            } else {
                (i < source.len()).then_some(i)
            }
        })
        .collect()
}

/// What a table column receives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    /// No value is set: the server assigns it (a counter or DEFAULT)
    Omit,
    Null,
    /// The value as the cell stores it after editing
    Set(String),
}

/// The file value for a table column. An empty field is NULL; in a required column — the default value,
/// and without one, in a text column — an empty string. An explicit NULL in a required column without a default is an error.
/// Text is checked the same way as cell input (`edit::parse_input`), plus familiar Excel notations:
/// a "DD.MM.YYYY" date, "TRUE"/"FALSE" in Russian, a zero time on a date.
pub fn value(d: Dialect, col: &EditCol, v: &Src) -> Result<Value, String> {
    let defaulted = col.unset() != Unset::Null;
    let null = || {
        if col.nullable {
            Ok(Value::Null)
        } else if defaulted {
            Ok(Value::Omit)
        } else {
            Err(t!("edit-required"))
        }
    };
    match v {
        Src::Null => null(),
        Src::Empty if col.kind == ValueKind::Text && !col.nullable && !defaulted => Ok(Value::Set(String::new())),
        Src::Empty => null(),
        Src::Text(s) if col.kind != ValueKind::Text && s.trim().is_empty() => null(),
        Src::Text(s) => match edit::parse_input(d, &col.kind, col.nullable, &normalize(&col.kind, s))? {
            Some(v) => Ok(Value::Set(v)),
            None => null(),
        },
    }
}

/// SQL literal of a value; `None` — the column does not appear in the INSERT.
pub fn literal(d: Dialect, col: &EditCol, v: &Value) -> Option<String> {
    match v {
        Value::Omit => None,
        Value::Null => Some("NULL".into()),
        Value::Set(s) => Some(edit::literal(d, &col.kind, &Some(s.clone()))),
    }
}

fn normalize<'a>(kind: &ValueKind, s: &'a str) -> Cow<'a, str> {
    let t = s.trim();
    match kind {
        ValueKind::Date | ValueKind::DateTime => {
            let (date, time) = match t.split_once([' ', 'T']) {
                Some((a, b)) => (a, Some(b.trim())),
                None => (t, None),
            };
            let date = dotted_date(date).map_or(Cow::Borrowed(date), Cow::Owned);
            match time {
                // for a date column a zero time is dropped: this is how Excel and exports write "just a date"
                Some(tm) if *kind == ValueKind::Date && zero_time(tm) => date,
                Some(tm) => Cow::Owned(format!("{date} {tm}")),
                None => date,
            }
        }
        ValueKind::Bool => match t.to_lowercase().as_str() {
            "истина" => Cow::Borrowed("true"),
            "ложь" => Cow::Borrowed("false"),
            _ => Cow::Borrowed(s),
        },
        _ => Cow::Borrowed(s),
    }
}

/// "DD.MM.YYYY" (day and month one or two digits) → "YYYY-MM-DD".
fn dotted_date(s: &str) -> Option<String> {
    let mut p = s.split('.');
    let (d, m, y) = (p.next()?, p.next()?, p.next()?);
    let digits = |s: &str, lo: usize, hi: usize| (lo..=hi).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit());
    (p.next().is_none() && digits(d, 1, 2) && digits(m, 1, 2) && digits(y, 4, 4)).then(|| format!("{y}-{m:0>2}-{d:0>2}"))
}

fn zero_time(t: &str) -> bool {
    let t = t.strip_suffix('Z').unwrap_or(t);
    t.starts_with("00:00") && t.bytes().all(|b| matches!(b, b'0' | b':' | b'.'))
}

/// INSERT for batch rows: consecutive rows with the same set of given columns — one statement
/// `INSERT … VALUES (…), (…)`. A column without a value (`None`) does not appear in the statement — the server fills it.
/// Returns statements with the first row number (in `rows`) and the row count.
pub fn insert_statements(d: Dialect, table: &str, names: &[String], rows: &[Vec<Option<String>>]) -> Vec<(String, usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < rows.len() {
        let mask: Vec<bool> = rows[i].iter().map(Option::is_some).collect();
        let cols: Vec<String> = names.iter().zip(&mask).filter(|(_, m)| **m).map(|(n, _)| edit::ident(d, n)).collect();
        if cols.is_empty() {
            // all columns are default: such a row cannot be combined with others
            out.push((
                if d == Dialect::MySql { format!("INSERT INTO {table} () VALUES ()") } else { format!("INSERT INTO {table} DEFAULT VALUES") },
                i,
                1,
            ));
            i += 1;
            continue;
        }
        let start = i;
        let mut sql = format!("INSERT INTO {table} ({})\nVALUES ", cols.join(", "));
        while i < rows.len() && rows[i].iter().map(Option::is_some).eq(mask.iter().copied()) {
            if i > start {
                sql.push_str(",\n       ");
            }
            sql.push('(');
            sql.push_str(&rows[i].iter().flatten().map(String::as_str).collect::<Vec<_>>().join(", "));
            sql.push(')');
            i += 1;
        }
        out.push((sql, start, i - start));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Generated;

    fn t(s: &str) -> Src {
        Src::Text(s.into())
    }

    fn col(name: &str, kind: ValueKind, nullable: bool, default: Option<&str>, generated: Generated) -> EditCol {
        EditCol { name: name.into(), data_type: String::new(), kind, nullable, default: default.map(Into::into), generated }
    }

    #[test]
    fn csv_quotes_newlines_and_empty_fields() {
        let text = "id;name;note\r\n1;\"Кавычка \"\" и ;\";\r\n\r\n2;\"две\nстроки\";NULL\n3;\"\";x\"y\n";
        let (rows, lines) = parse_csv(text, ';', "NULL", usize::MAX).unwrap();
        assert_eq!(lines, vec![1, 2, 4, 6], "an empty line is skipped, a line with a newline inside quotes is one record");
        assert_eq!(rows[1], vec![t("1"), t("Кавычка \" и ;"), Src::Empty]);
        assert_eq!(rows[2], vec![t("2"), t("две\nстроки"), Src::Null]);
        // "" inside quotes is an empty string, not NULL; a quote in the middle of a field — as-is
        assert_eq!(rows[3], vec![t("3"), t(""), t("x\"y")]);
        // last line without a newline and a lone CR
        let (rows, lines) = parse_csv("a,b\rc,\"d\"", ',', "", usize::MAX).unwrap();
        assert_eq!(rows, vec![vec![t("a"), t("b")], vec![t("c"), t("d")]]);
        assert_eq!(lines, vec![1, 2]);
        // "NULL as" in quotes is text
        assert_eq!(parse_csv("\"NULL\",NULL", ',', "NULL", 9).unwrap().0, vec![vec![t("NULL"), Src::Null]]);
        assert!(parse_csv("a,\"b\n\nc", ',', "", usize::MAX).unwrap_err().contains("строке 1"));
    }

    #[test]
    fn delimiter_and_encoding_are_detected() {
        assert_eq!(detect_delimiter("name;price\nA;1,5\nB;2,5\n", ""), Delimiter::Semicolon);
        assert_eq!(detect_delimiter("a,b,c\n1,2,3\n", ""), Delimiter::Comma);
        assert_eq!(detect_delimiter("a\tb\n\"x,y\"\t2\n", ""), Delimiter::Tab);
        assert_eq!(detect_delimiter("a|b\n1|2", ""), Delimiter::Pipe);
        assert_eq!(detect_delimiter("одна колонка\nзначение\n", ""), Delimiter::Comma);

        let (cp1251, _, _) = encoding_rs::WINDOWS_1251.encode("Имя;Цена\nКнига;1,5");
        assert_eq!(Encoding::detect(&cp1251), Encoding::Windows1251);
        assert_eq!(Encoding::Windows1251.decode(&cp1251).unwrap(), "Имя;Цена\nКнига;1,5");
        assert!(Encoding::Utf8.decode(&cp1251).unwrap_err().contains("UTF-8"));
        let bom = [&[0xEF, 0xBB, 0xBF][..], "id\n".as_bytes()].concat();
        assert_eq!(Encoding::detect(&bom), Encoding::Utf8);
        assert_eq!(Encoding::Utf8.decode(&bom).unwrap(), "id\n");
        let utf16: Vec<u8> = [0xFF, 0xFE].into_iter().chain("a;б".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        assert_eq!(Encoding::detect(&utf16), Encoding::Utf16Le);
        assert_eq!(Encoding::Utf16Le.decode(&utf16).unwrap(), "a;б");
    }

    #[test]
    fn header_names_and_ragged_rows() {
        let (rows, lines) = parse_csv(" id , ,name\n1,2\n3,4,5,6\n", ',', "", usize::MAX).unwrap();
        let data = table(rows, lines, true);
        assert_eq!(data.columns, vec!["id", "Колонка 2", "name", "Колонка 4"]);
        assert_eq!(data.lines, vec![2, 3]);
        assert_eq!(data.widths, (2, 4));
        assert_eq!(data.get(0, 3), &Src::Empty);
        assert_eq!(data.at(1), "Строка 3");
        let (rows, lines) = parse_csv("1,2\n", ',', "", usize::MAX).unwrap();
        let data = table(rows, lines, false);
        assert_eq!(data.columns, vec!["Колонка 1", "Колонка 2"]);
        assert!(!data.named);
    }

    #[test]
    fn json_arrays_and_lines_keep_key_order() {
        let data = parse_json("\u{feff}[{\"z\": 1, \"a\": \"x\", \"j\": {\"k\": [1]}}, {\"a\": null, \"new\": true}]", true).unwrap();
        assert_eq!(data.columns, vec!["z", "a", "j", "new"]);
        assert_eq!(data.rows[0], vec![t("1"), t("x"), t("{\"k\":[1]}"), Src::Null]);
        assert_eq!(data.rows[1], vec![Src::Null, Src::Null, Src::Null, t("true")]);
        assert_eq!(data.at(1), "Запись 2");
        let data = parse_json("{\"id\": 1}\n\n{\"id\": 2.5}\n", true).unwrap();
        assert_eq!(data.lines, vec![1, 3]);
        assert_eq!(data.rows[1], vec![t("2.5")]);
        let data = parse_json("[[\"id\", \"name\"], [1, \"a\"]]", true).unwrap();
        assert_eq!(data.columns, vec!["id", "name"]);
        assert_eq!(data.rows, vec![vec![t("1"), t("a")]]);
        assert!(parse_json("[1, 2]", true).unwrap_err().contains("Запись 1"));
        assert!(parse_json("{\"id\": 1}\n{oops}\n", true).unwrap_err().contains("строке 2"));
    }

    #[test]
    fn columns_are_matched_by_name_or_position() {
        let targets = vec![
            col("id", ValueKind::Int, false, None, Generated::Counter),
            col("full_name", ValueKind::Text, true, None, Generated::No),
            col("total", ValueKind::Decimal, true, None, Generated::Computed),
            col("Price", ValueKind::Decimal, true, None, Generated::No),
        ];
        let source: Vec<String> = ["PRICE", "Full Name", "id", "total"].iter().map(|s| s.to_string()).collect();
        assert_eq!(auto_map(&targets, &source, true), vec![Some(2), Some(1), None, Some(0)]);
        assert_eq!(auto_map(&targets, &source[..2], false), vec![Some(0), Some(1), None, None]);
    }

    #[test]
    fn values_follow_the_column() {
        let d = Dialect::Postgres;
        let text_nn = col("t", ValueKind::Text, false, None, Generated::No);
        let text_null = col("t", ValueKind::Text, true, None, Generated::No);
        let int_def = col("n", ValueKind::Int, false, Some("0"), Generated::No);
        let counter = col("id", ValueKind::Int, false, Some("nextval('s')"), Generated::Counter);
        let int_nn = col("n", ValueKind::Int, false, None, Generated::No);
        // an empty field: NULL, the default or an empty string — decided by the column
        assert_eq!(value(d, &text_null, &Src::Empty), Ok(Value::Null));
        assert_eq!(value(d, &text_nn, &Src::Empty), Ok(Value::Set(String::new())));
        assert_eq!(value(d, &int_def, &Src::Empty), Ok(Value::Omit));
        assert_eq!(value(d, &counter, &t(" ")), Ok(Value::Omit));
        assert!(value(d, &int_nn, &Src::Empty).unwrap_err().contains("NOT NULL"));
        // an explicit NULL in a required text column is an error, not an empty string
        assert!(value(d, &text_nn, &Src::Null).is_err());
        assert_eq!(value(d, &text_null, &t("  как есть ")), Ok(Value::Set("  как есть ".into())));
        // checks — as for cell input
        assert!(value(d, &int_nn, &t("1.5")).is_err());
        let dec = col("p", ValueKind::Decimal, true, None, Generated::No);
        assert_eq!(value(d, &dec, &t("1,5")), Ok(Value::Set("1.5".into())));
        assert!(value(d, &dec, &t("1,000")).unwrap_err().contains("Неоднозначно"));
        assert_eq!(literal(d, &dec, &Value::Set("1.5".into())).as_deref(), Some("1.5"));
        assert_eq!(literal(d, &text_null, &Value::Set("it's".into())).as_deref(), Some("'it''s'"));
        assert_eq!(literal(d, &int_def, &Value::Omit), None);
        assert_eq!(literal(d, &text_null, &Value::Null).as_deref(), Some("NULL"));
    }

    #[test]
    fn excel_habits_are_understood() {
        let d = Dialect::Sqlite;
        let date = col("d", ValueKind::Date, true, None, Generated::No);
        let dt = col("dt", ValueKind::DateTime, true, None, Generated::No);
        let b = col("b", ValueKind::Bool, true, None, Generated::No);
        assert_eq!(value(d, &date, &t("6.12.2026")), Ok(Value::Set("2026-12-06".into())));
        assert_eq!(value(d, &date, &t("2026-12-06 00:00:00")), Ok(Value::Set("2026-12-06".into())));
        assert!(value(d, &date, &t("2026-12-06 10:30")).is_err(), "a time on a date is not silently dropped");
        assert!(value(d, &date, &t("31.02.2026")).is_err());
        assert!(value(d, &date, &t("12/06/2026")).is_err(), "MM/DD or DD/MM is ambiguous");
        assert_eq!(value(d, &dt, &t("06.12.2026 10:30:05")), Ok(Value::Set("2026-12-06 10:30:05".into())));
        assert_eq!(value(d, &dt, &t("2026-12-06T10:30:05")), Ok(Value::Set("2026-12-06 10:30:05".into())));
        assert_eq!(value(d, &b, &t("ИСТИНА")), Ok(Value::Set("1".into())));
        assert_eq!(value(d, &b, &t("ложь")), Ok(Value::Set("0".into())));
        assert_eq!(number_text(42.0), "42");
        assert_eq!(number_text(-0.5), "-0.5");
        assert_eq!(number_text(0.1 + 0.2), "0.30000000000000004");
        assert_eq!(number_text(1e20), "100000000000000000000");
    }

    #[test]
    fn statements_group_rows_with_the_same_columns() {
        let names: Vec<String> = vec!["id".into(), "name".into()];
        let s = |v: &str| Some(v.to_string());
        let rows = vec![vec![s("1"), s("'a'")], vec![s("2"), s("NULL")], vec![None, s("'c'")], vec![None, None], vec![s("5"), s("'e'")]];
        let st = insert_statements(Dialect::Postgres, "public.t", &names, &rows);
        assert_eq!(st.len(), 4);
        assert_eq!(st[0], ("INSERT INTO public.t (id, name)\nVALUES (1, 'a'),\n       (2, NULL)".to_string(), 0, 2));
        assert_eq!(st[1], ("INSERT INTO public.t (name)\nVALUES ('c')".to_string(), 2, 1));
        assert_eq!(st[2], ("INSERT INTO public.t DEFAULT VALUES".to_string(), 3, 1));
        assert_eq!(st[3].1, 4);
        assert_eq!(insert_statements(Dialect::MySql, "t", &names, &[vec![None, None]])[0].0, "INSERT INTO t () VALUES ()");
        // column names are quoted when needed
        let st = insert_statements(Dialect::Postgres, "t", &["Order".to_string()], &[vec![s("1")]]);
        assert_eq!(st[0].0, "INSERT INTO t (\"Order\")\nVALUES (1)");
    }

    #[test]
    fn format_follows_the_extension() {
        assert_eq!(Format::of_path(Path::new("C:/x/data.TSV")), Format::Csv);
        assert_eq!(Format::of_path(Path::new("книга.xlsx")), Format::Excel);
        assert_eq!(Format::of_path(Path::new("dump.jsonl")), Format::Json);
        assert_eq!(Format::of_path(Path::new("noext")), Format::Csv);
    }
}
