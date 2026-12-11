//! Exporting results: CSV, Excel (xlsx), JSON, Markdown, SQL INSERT and SQL UPDATE.
//! Only export formatting lives here; the dialog is in `ui::export_dialog`, launching in `app`.

use crate::db::Cell;
use crate::edit::{self, ValueKind};
use crate::sql::Dialect;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Export format.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Format {
    #[default]
    Csv,
    Xlsx,
    Json,
    Markdown,
    Insert,
    Update,
}

impl Format {
    pub const ALL: [Format; 6] = [Format::Csv, Format::Xlsx, Format::Json, Format::Markdown, Format::Insert, Format::Update];

    pub fn label(self) -> &'static str {
        match self {
            Format::Csv => "CSV",
            Format::Xlsx => "Excel (xlsx)",
            Format::Json => "JSON",
            Format::Markdown => "Markdown",
            Format::Insert => "SQL INSERT",
            Format::Update => "SQL UPDATE",
        }
    }

    pub fn ext(self) -> &'static str {
        match self {
            Format::Csv => "csv",
            Format::Xlsx => "xlsx",
            Format::Json => "json",
            Format::Markdown => "md",
            Format::Insert | Format::Update => "sql",
        }
    }

    /// Binary format: no text preview and no copying to the clipboard.
    pub fn is_binary(self) -> bool {
        self == Format::Xlsx
    }

    pub fn is_sql(self) -> bool {
        matches!(self, Format::Insert | Format::Update)
    }
}

/// CSV field delimiter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Delimiter {
    #[default]
    Comma,
    Semicolon,
    Tab,
    Pipe,
}

impl Delimiter {
    pub const ALL: [Delimiter; 4] = [Delimiter::Comma, Delimiter::Semicolon, Delimiter::Tab, Delimiter::Pipe];

    pub fn char(self) -> char {
        match self {
            Delimiter::Comma => ',',
            Delimiter::Semicolon => ';',
            Delimiter::Tab => '\t',
            Delimiter::Pipe => '|',
        }
    }

    pub fn label(self) -> String {
        match self {
            Delimiter::Comma => t!("export-delim-comma"),
            Delimiter::Semicolon => t!("export-delim-semicolon"),
            Delimiter::Tab => t!("export-delim-tab"),
            Delimiter::Pipe => t!("export-delim-pipe"),
        }
    }
}

/// Export settings; stored in the config between runs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub format: Format,
    /// Folder of the last export
    pub dir: String,
    /// Row with column names (CSV, Excel)
    pub header: bool,
    pub delimiter: Delimiter,
    /// How to write NULL in CSV
    pub null_text: String,
    /// Columns as rows, rows as columns (CSV, Excel)
    pub transpose: bool,
    /// Query text on a separate Excel sheet
    pub query_sheet: bool,
    /// Several rows in one INSERT
    pub multirow: bool,
    /// Rows in one INSERT
    pub batch: usize,
    /// Open the file after exporting
    pub open_after: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            format: Format::Csv,
            dir: String::new(),
            header: true,
            delimiter: Delimiter::Comma,
            null_text: String::new(),
            transpose: false,
            query_sheet: false,
            multirow: false,
            batch: 100,
            open_after: false,
        }
    }
}

/// Everything needed for export, except the rows themselves.
#[derive(Clone, Debug)]
pub struct Spec {
    pub prefs: Prefs,
    pub dialect: Dialect,
    /// Table for INSERT / UPDATE — as entered by the user
    pub table: String,
    /// Known column types (from table metadata); None — the type is inferred from values
    pub known: Vec<Option<ValueKind>>,
    /// Key columns for the WHERE in UPDATE
    pub key: Vec<usize>,
    /// Query text (the "Query" sheet in Excel)
    pub sql: String,
    /// Excel sheet name
    pub title: String,
}

/// A number without leading zeros, an exponent or spaces: such a value can be written in SQL without quotes
/// and in Excel as a number without losing its form (with "007" or "+7…" the leading characters would be lost).
fn is_number(s: &str) -> bool {
    let t = s.strip_prefix('-').unwrap_or(s);
    let (int, frac) = match t.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (t, None),
    };
    !int.is_empty()
        && int.bytes().all(|b| b.is_ascii_digit())
        && (int == "0" || !int.starts_with('0'))
        && frac.is_none_or(|f| !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit()))
}

/// Excel stores numbers as doubles: more than 15 significant digits loses precision, so those are written as text.
fn fits_double(s: &str) -> bool {
    s.bytes().filter(u8::is_ascii_digit).skip_while(|&b| b == b'0').count() <= 15
}

/// Year, month, day and, if present, time (hours, minutes, seconds with fractions).
type DateTimeParts = (u16, u8, u8, Option<(u16, u8, f64)>);

/// Date `YYYY-MM-DD` and time `HH:MM[:SS[.fraction]]`, if present; with a time zone — None (Excel cannot express it).
fn parse_datetime(s: &str) -> Option<DateTimeParts> {
    let b = s.as_bytes();
    let num = |r: std::ops::Range<usize>| -> Option<u32> {
        let part = s.get(r)?;
        part.bytes().all(|c| c.is_ascii_digit()).then(|| part.parse().ok())?
    };
    if b.len() < 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let date = (y as u16, m as u8, d as u8);
    if b.len() == 10 {
        return Some((date.0, date.1, date.2, None));
    }
    if !matches!(b[10], b' ' | b'T') || b.len() < 16 || b[13] != b':' {
        return None;
    }
    let (h, mi) = (num(11..13)?, num(14..16)?);
    let sec = if b.len() == 16 {
        0.0
    } else {
        let rest = s.get(16..)?.strip_prefix(':')?;
        let (whole, frac) = rest.split_once('.').unwrap_or((rest, ""));
        if whole.len() != 2 || !whole.bytes().all(|c| c.is_ascii_digit()) || !frac.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        rest.parse::<f64>().ok()?
    };
    if h > 23 || mi > 59 || sec >= 60.0 {
        return None;
    }
    Some((date.0, date.1, date.2, Some((h as u16, mi as u8, sec))))
}

/// Type of each column: from metadata, otherwise from values — a number, a date or a datetime
/// if all non-empty values in the column look that way; text otherwise.
pub fn column_kinds(known: &[Option<ValueKind>], columns: usize, rows: &[Vec<Cell>]) -> Vec<ValueKind> {
    (0..columns)
        .map(|c| {
            if let Some(Some(k)) = known.get(c) {
                return k.clone();
            }
            let (mut any, mut number, mut date, mut datetime) = (false, true, true, true);
            for v in rows.iter().filter_map(|r| r.get(c).and_then(|v| v.as_deref())) {
                any = true;
                number &= is_number(v);
                let dt = parse_datetime(v);
                date &= dt.is_some_and(|d| d.3.is_none());
                datetime &= dt.is_some_and(|d| d.3.is_some());
                if !number && !date && !datetime {
                    break;
                }
            }
            match (any, number, date, datetime) {
                (true, true, _, _) => ValueKind::Decimal,
                (true, _, true, _) => ValueKind::Date,
                (true, _, _, true) => ValueKind::DateTime,
                _ => ValueKind::Text,
            }
        })
        .collect()
}

/// Export rows in tabular form, honoring the header and transposition; None — NULL.
fn lines<'a>(p: &Prefs, columns: &'a [String], rows: &'a [Vec<Cell>]) -> Box<dyn Iterator<Item = Vec<Option<&'a str>>> + 'a> {
    let header = p.header;
    if p.transpose {
        Box::new((0..columns.len()).map(move |c| {
            let mut line = Vec::with_capacity(rows.len() + 1);
            if header {
                line.push(Some(columns[c].as_str()));
            }
            line.extend(rows.iter().map(|r| r.get(c).and_then(|v| v.as_deref())));
            line
        }))
    } else {
        let head = header.then(|| columns.iter().map(|c| Some(c.as_str())).collect::<Vec<_>>());
        Box::new(head.into_iter().chain(rows.iter().map(|r| r.iter().map(|v| v.as_deref()).collect())))
    }
}

fn csv(p: &Prefs, columns: &[String], rows: &[Vec<Cell>]) -> String {
    let d = p.delimiter.char();
    let field = |s: &str| {
        // commas and semicolons are quoted under any delimiter: this way the file opens correctly in Excel in any locale
        if s.contains([',', ';', '"', '\n', '\r', d]) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_string() }
    };
    let mut out = String::new();
    for line in lines(p, columns, rows) {
        for (i, v) in line.iter().enumerate() {
            if i > 0 {
                out.push(d);
            }
            out.push_str(&field(v.unwrap_or(&p.null_text)));
        }
        out.push_str("\r\n");
    }
    out
}

fn table_name(spec: &Spec) -> Result<&str, String> {
    let t = spec.table.trim();
    if t.is_empty() { Err(t!("export-need-table")) } else { Ok(t) }
}

fn inserts(spec: &Spec, columns: &[String], rows: &[Vec<Cell>]) -> Result<String, String> {
    let table = table_name(spec)?;
    let d = spec.dialect;
    let kinds = column_kinds(&spec.known, columns.len(), rows);
    let cols = columns.iter().map(|c| edit::ident(d, c)).collect::<Vec<_>>().join(", ");
    let values = |r: &Vec<Cell>| {
        let vals = (0..columns.len()).map(|c| edit::literal(d, &kinds[c], r.get(c).unwrap_or(&None))).collect::<Vec<_>>();
        format!("({})", vals.join(", "))
    };
    let mut out = String::new();
    if spec.prefs.multirow {
        for chunk in rows.chunks(spec.prefs.batch.max(1)) {
            out.push_str(&format!("INSERT INTO {table} ({cols})\nVALUES "));
            for (i, r) in chunk.iter().enumerate() {
                if i > 0 {
                    out.push_str(",\n       ");
                }
                out.push_str(&values(r));
            }
            out.push_str(";\n");
        }
    } else {
        for r in rows {
            out.push_str(&format!("INSERT INTO {table} ({cols}) VALUES {};\n", values(r)));
        }
    }
    Ok(out)
}

fn updates(spec: &Spec, columns: &[String], rows: &[Vec<Cell>]) -> Result<String, String> {
    let table = table_name(spec)?;
    let key: Vec<usize> = spec.key.iter().copied().filter(|&k| k < columns.len()).collect();
    if key.is_empty() {
        return Err(t!("export-need-key"));
    }
    let set_cols: Vec<usize> = (0..columns.len()).filter(|c| !key.contains(c)).collect();
    if set_cols.is_empty() {
        return Err(t!("export-all-key"));
    }
    let d = spec.dialect;
    let kinds = column_kinds(&spec.known, columns.len(), rows);
    let names: Vec<String> = columns.iter().map(|c| edit::ident(d, c)).collect();
    let mut out = String::new();
    for r in rows {
        let cell = |c: usize| r.get(c).unwrap_or(&None);
        let set = set_cols.iter().map(|&c| format!("{} = {}", names[c], edit::literal(d, &kinds[c], cell(c)))).collect::<Vec<_>>();
        let cond = key
            .iter()
            .map(|&c| match cell(c) {
                None => format!("{} IS NULL", names[c]),
                v => format!("{} = {}", names[c], edit::literal(d, &kinds[c], v)),
            })
            .collect::<Vec<_>>();
        out.push_str(&format!("UPDATE {table} SET {} WHERE {};\n", set.join(", "), cond.join(" AND ")));
    }
    Ok(out)
}

/// A number in JSON spelling: `-?(0|[1-9]\d*)(\.\d+)?([eE][+-]?\d+)?`. NaN, Infinity, `007`, `.5` are not.
fn is_json_number(s: &str) -> bool {
    let b = s.strip_prefix('-').unwrap_or(s).as_bytes();
    let digits = |from: usize| (from..b.len()).take_while(|&i| b[i].is_ascii_digit()).count();
    let int = digits(0);
    if int == 0 || (int > 1 && b[0] == b'0') {
        return false;
    }
    let mut i = int;
    if b.get(i) == Some(&b'.') {
        let n = digits(i + 1);
        if n == 0 {
            return false;
        }
        i += 1 + n;
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(b.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        let n = digits(i);
        if n == 0 {
            return false;
        }
        i += n;
    }
    i == b.len()
}

/// A cell value in JSON: numbers as numbers, booleans as true/false, a JSON column as JSON itself
/// (on one line), everything else as a string; NULL as null.
fn json_value(kind: &ValueKind, v: &Cell) -> String {
    let Some(s) = v else { return "null".into() };
    let text = || serde_json::to_string(s).unwrap_or_else(|_| "null".into());
    match kind {
        ValueKind::Int | ValueKind::Decimal if is_json_number(s) => s.clone(),
        ValueKind::Bool => edit::bool_value(s).map_or_else(text, |b| b.to_string()),
        ValueKind::Json => crate::gridops::json_compact(s).unwrap_or_else(text),
        _ => text(),
    }
}

/// An array of objects, one object per line: `[{"id": 1, "name": "Ann"}, …]`.
fn json(spec: &Spec, columns: &[String], rows: &[Vec<Cell>]) -> String {
    let kinds = column_kinds(&spec.known, columns.len(), rows);
    let names: Vec<String> = columns.iter().map(|c| serde_json::to_string(c).unwrap_or_default()).collect();
    let mut out = String::from("[");
    for (i, r) in rows.iter().enumerate() {
        out.push_str(if i == 0 { "\n  {" } else { ",\n  {" });
        for (c, name) in names.iter().enumerate() {
            if c > 0 {
                out.push_str(", ");
            }
            out.push_str(&format!("{name}: {}", json_value(&kinds[c], r.get(c).unwrap_or(&None))));
        }
        out.push('}');
    }
    out.push_str(if rows.is_empty() { "]\n" } else { "\n]\n" });
    out
}

/// Markdown table (GFM): the header row is always present, numeric columns are right-aligned.
/// `|` in values is escaped, newlines become `<br>`; NULL becomes `null_text`.
fn markdown(spec: &Spec, columns: &[String], rows: &[Vec<Cell>]) -> String {
    let kinds = column_kinds(&spec.known, columns.len(), rows);
    let cell = |s: &str| s.replace('|', "\\|").replace("\r\n", "<br>").replace(['\n', '\r'], "<br>");
    let line = |vals: Vec<String>| format!("| {} |\n", vals.join(" | "));
    let mut out = line(columns.iter().map(|c| cell(c)).collect());
    out.push_str(&line(kinds.iter().map(|k| if k.is_numeric() { "---:".to_string() } else { "---".to_string() }).collect()));
    for r in rows {
        out.push_str(&line((0..columns.len()).map(|c| cell(r.get(c).and_then(|v| v.as_deref()).unwrap_or(&spec.prefs.null_text))).collect()));
    }
    out
}

/// Export text (CSV, JSON, Markdown or SQL).
pub fn render_text(spec: &Spec, columns: &[String], rows: &[Vec<Cell>]) -> Result<String, String> {
    match spec.prefs.format {
        Format::Csv => Ok(csv(&spec.prefs, columns, rows)),
        Format::Json => Ok(json(spec, columns, rows)),
        Format::Markdown => Ok(markdown(spec, columns, rows)),
        Format::Insert => inserts(spec, columns, rows),
        Format::Update => updates(spec, columns, rows),
        Format::Xlsx => Err(t!("export-xlsx-no-preview")),
    }
}

const XLSX_MAX_ROWS: usize = 1_048_576;
const XLSX_MAX_COLS: usize = 16_384;
const XLSX_MAX_CHARS: usize = 32_767;

/// Excel sheet name: up to 31 characters, without `[]:*?/\`.
fn sheet_name(title: &str) -> String {
    let s: String = title.chars().filter(|c| !"[]:*?/\\".contains(*c) && !c.is_control()).take(31).collect();
    let s = s.trim().trim_matches('\'').trim().to_string();
    if s.is_empty() || s == t!("export-sheet-query") { t!("export-sheet-result") } else { s }
}

fn clip(s: &str) -> &str {
    match s.char_indices().nth(XLSX_MAX_CHARS) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

struct Formats {
    bold: rust_xlsxwriter::Format,
    date: rust_xlsxwriter::Format,
    datetime: rust_xlsxwriter::Format,
}

fn write_cell(
    ws: &mut rust_xlsxwriter::Worksheet,
    r: u32,
    c: u16,
    v: Option<&str>,
    kind: &ValueKind,
    f: &Formats,
) -> Result<(), rust_xlsxwriter::XlsxError> {
    use rust_xlsxwriter::ExcelDateTime;
    // NULL — an empty cell
    let Some(s) = v else { return Ok(()) };
    match kind {
        ValueKind::Int | ValueKind::Decimal if is_number(s) && fits_double(s) => {
            if let Ok(n) = s.parse::<f64>() {
                ws.write_number(r, c, n)?;
                return Ok(());
            }
        }
        ValueKind::Bool => {
            if let Some(b) = edit::bool_value(s) {
                ws.write_boolean(r, c, b)?;
                return Ok(());
            }
        }
        ValueKind::Date | ValueKind::DateTime => {
            if let Some((y, m, d, time)) = parse_datetime(s) {
                let dt = ExcelDateTime::from_ymd(y, m, d).and_then(|dt| match time {
                    Some((h, mi, sec)) => dt.and_hms(h, mi, sec).map(|dt| (dt, &f.datetime)),
                    None => Ok((dt, &f.date)),
                });
                if let Ok((dt, fmt)) = dt {
                    ws.write_datetime_with_format(r, c, &dt, fmt)?;
                    return Ok(());
                }
            }
        }
        _ => {}
    }
    ws.write_string(r, c, clip(s))?;
    Ok(())
}

/// An Excel workbook: a data sheet (bold frozen header) and, optionally, a "Query" sheet.
pub fn write_xlsx(spec: &Spec, columns: &[String], rows: &[Vec<Cell>], path: &Path) -> Result<(), String> {
    use rust_xlsxwriter::{Format as XFormat, Workbook};
    let p = &spec.prefs;
    let head = usize::from(p.header);
    let (out_rows, out_cols) = if p.transpose { (columns.len(), rows.len() + head) } else { (rows.len() + head, columns.len()) };
    if out_rows > XLSX_MAX_ROWS || out_cols > XLSX_MAX_COLS {
        return Err(t!("export-xlsx-too-big", max_rows = XLSX_MAX_ROWS, max_cols = XLSX_MAX_COLS, rows = out_rows, cols = out_cols));
    }
    let kinds = column_kinds(&spec.known, columns.len(), rows);
    let f = Formats {
        bold: XFormat::new().set_bold(),
        date: XFormat::new().set_num_format("yyyy-mm-dd"),
        datetime: XFormat::new().set_num_format("yyyy-mm-dd hh:mm:ss"),
    };
    let err = |e: rust_xlsxwriter::XlsxError| t!("export-xlsx-write-failed", error = e.to_string());
    let mut wb = Workbook::new();
    {
        // rows are written in order — the sheet is flushed to a temporary file and does not hold everything in memory
        let ws = wb.add_worksheet_with_low_memory().map_err(err)?;
        ws.set_name(sheet_name(&spec.title)).map_err(err)?;
        // column widths — from the first rows, in characters
        let mut widths = vec![0usize; out_cols];
        let mut seen = |c: usize, r: usize, s: &str| {
            if r < 1000 {
                widths[c] = widths[c].max(s.chars().count());
            }
        };
        if p.transpose {
            for (c, name) in columns.iter().enumerate() {
                if p.header {
                    ws.write_string_with_format(c as u32, 0, clip(name), &f.bold).map_err(err)?;
                    seen(0, c, name);
                }
                for (i, row) in rows.iter().enumerate() {
                    let v = row.get(c).and_then(|v| v.as_deref());
                    write_cell(ws, c as u32, (i + head) as u16, v, &kinds[c], &f).map_err(err)?;
                    seen(i + head, c, v.unwrap_or(""));
                }
            }
            if p.header {
                ws.set_freeze_panes(0, 1).map_err(err)?;
            }
        } else {
            if p.header {
                for (c, name) in columns.iter().enumerate() {
                    ws.write_string_with_format(0, c as u16, clip(name), &f.bold).map_err(err)?;
                    seen(c, 0, name);
                }
                ws.set_freeze_panes(1, 0).map_err(err)?;
            }
            for (i, row) in rows.iter().enumerate() {
                for (c, kind) in kinds.iter().enumerate() {
                    let v = row.get(c).and_then(|v| v.as_deref());
                    write_cell(ws, (i + head) as u32, c as u16, v, kind, &f).map_err(err)?;
                    seen(c, i + head, v.unwrap_or(""));
                }
            }
        }
        for (c, w) in widths.iter().enumerate() {
            ws.set_column_width(c as u16, (*w as f64 + 2.0).clamp(6.0, 60.0)).map_err(err)?;
        }
    }
    if p.query_sheet {
        let ws = wb.add_worksheet();
        ws.set_name(t!("export-sheet-query")).map_err(err)?;
        ws.write_string_with_format(0, 0, clip(&spec.sql), &XFormat::new().set_text_wrap()).map_err(err)?;
        ws.set_column_width(0, 120).map_err(err)?;
    }
    wb.save(path).map_err(err)
}

/// Writes the export to a file (the folder is created if needed).
pub fn write_file(spec: &Spec, columns: &[String], rows: &[Vec<Cell>], path: &Path) -> Result<(), String> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| t!("export-mkdir-failed", dir = dir.display().to_string(), error = e.to_string()))?;
    }
    if spec.prefs.format == Format::Xlsx {
        return write_xlsx(spec, columns, rows, path);
    }
    let text = render_text(spec, columns, rows)?;
    std::fs::write(path, text).map_err(|e| t!("export-write-failed", error = e.to_string()))
}

/// Table name for export statements: `schema.table`, the `main` schema in SQLite is omitted.
pub fn table_ref(d: Dialect, schema: &str, table: &str) -> String {
    if schema.is_empty() || (d == Dialect::Sqlite && schema == "main") {
        edit::ident(d, table)
    } else {
        format!("{}.{}", edit::ident(d, schema), edit::ident(d, table))
    }
}

/// File name from a result title: without characters forbidden in Windows.
pub fn file_stem(title: &str) -> String {
    let s: String = title.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c }).take(80).collect();
    let s = s.trim().trim_end_matches('.').trim();
    if s.is_empty() { "export".into() } else { s.to_string() }
}

/// Opens a file with the default application (Excel, an editor…).
pub fn open_in_shell(path: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    let cmd = "explorer";
    #[cfg(target_os = "macos")]
    let cmd = "open";
    #[cfg(all(unix, not(target_os = "macos")))]
    let cmd = "xdg-open";
    std::process::Command::new(cmd).arg(path).spawn().map(|_| ())
}

/// Shows a file in its folder: Explorer and Finder select it, on Linux the folder itself opens.
pub fn show_in_folder(path: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Explorer understands only `/select,"path"` as a single argument — without the escaping `arg` would add
        std::process::Command::new("explorer").raw_arg(format!("/select,\"{}\"", path.display())).spawn().map(|_| ())
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open").arg("-R").arg(path).spawn().map(|_| ())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        open_in_shell(path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn s(v: &str) -> Cell {
        Some(v.into())
    }

    fn data() -> (Vec<String>, Vec<Vec<Cell>>) {
        let cols = vec!["id".to_string(), "author".into(), "price".into(), "code".into()];
        let rows = vec![
            vec![s("7109"), s("Ника Лукина"), s("199.90"), s("007")],
            vec![s("7108"), s("Кавычка ' и ; запятая, \"тут\""), None, s("12")],
            vec![s("7107"), s(""), s("-5"), None],
        ];
        (cols, rows)
    }

    fn spec(format: Format, d: Dialect) -> Spec {
        Spec {
            prefs: Prefs { format, ..Default::default() },
            dialect: d,
            table: "public.books".into(),
            known: vec![],
            key: vec![0],
            sql: "select * from books".into(),
            title: "Книги".into(),
        }
    }

    #[test]
    fn numbers_and_dates_are_recognized() {
        for ok in ["0", "7109", "-5", "199.90", "0.5", "-0.25"] {
            assert!(is_number(ok), "{ok}");
        }
        for bad in ["007", "+7", "1e5", ".5", "5.", "", "-", "1 000", "12a", "00.5"] {
            assert!(!is_number(bad), "{bad}");
        }
        assert!(fits_double("123456789012345") && !fits_double("1234567890123456"));
        assert_eq!(parse_datetime("2026-11-30"), Some((2026, 11, 30, None)));
        assert_eq!(parse_datetime("2026-11-30 12:05"), Some((2026, 11, 30, Some((12, 5, 0.0)))));
        assert_eq!(parse_datetime("2026-11-30T12:05:07.5"), Some((2026, 11, 30, Some((12, 5, 7.5)))));
        for bad in ["2026-11-30 12:05:07+03", "2026-13-01", "2026/11/30", "2026-11-30 25:00", "26-11-30"] {
            assert_eq!(parse_datetime(bad), None, "{bad}");
        }
        let (cols, rows) = data();
        let kinds = column_kinds(&[], cols.len(), &rows);
        assert_eq!(kinds, vec![ValueKind::Decimal, ValueKind::Text, ValueKind::Decimal, ValueKind::Text]);
        // a known type from metadata beats inference
        let kinds = column_kinds(&[Some(ValueKind::Text)], cols.len(), &rows);
        assert_eq!(kinds[0], ValueKind::Text);
        let dates = vec![vec![s("2026-01-02"), s("2026-01-02 10:00:00")], vec![None, s("2026-01-03 11:30:00")]];
        assert_eq!(column_kinds(&[], 2, &dates), vec![ValueKind::Date, ValueKind::DateTime]);
    }

    #[test]
    fn csv_options() {
        let (cols, rows) = data();
        let mut sp = spec(Format::Csv, Dialect::Postgres);
        let text = render_text(&sp, &cols, &rows).unwrap();
        assert_eq!(text, "id,author,price,code\r\n7109,Ника Лукина,199.90,007\r\n7108,\"Кавычка ' и ; запятая, \"\"тут\"\"\",,12\r\n7107,,-5,\r\n");
        sp.prefs.header = false;
        sp.prefs.delimiter = Delimiter::Tab;
        sp.prefs.null_text = "NULL".into();
        let text = render_text(&sp, &cols, &rows[..2]).unwrap();
        assert_eq!(text, "7109\tНика Лукина\t199.90\t007\r\n7108\t\"Кавычка ' и ; запятая, \"\"тут\"\"\"\tNULL\t12\r\n");
        sp.prefs.header = true;
        sp.prefs.transpose = true;
        sp.prefs.delimiter = Delimiter::Semicolon;
        let text = render_text(&sp, &cols, &rows[..1]).unwrap();
        assert_eq!(text, "id;7109\r\nauthor;Ника Лукина\r\nprice;199.90\r\ncode;007\r\n");
    }

    #[test]
    fn json_and_markdown() {
        let (cols, rows) = data();
        let text = render_text(&spec(Format::Json, Dialect::Postgres), &cols, &rows).unwrap();
        assert_eq!(
            text,
            "[\n  {\"id\": 7109, \"author\": \"Ника Лукина\", \"price\": 199.90, \"code\": \"007\"},\n  \
             {\"id\": 7108, \"author\": \"Кавычка ' и ; запятая, \\\"тут\\\"\", \"price\": null, \"code\": \"12\"},\n  \
             {\"id\": 7107, \"author\": \"\", \"price\": -5, \"code\": null}\n]\n"
        );
        assert!(serde_json::from_str::<serde_json::Value>(&text).is_ok(), "{text}");
        assert_eq!(render_text(&spec(Format::Json, Dialect::Postgres), &cols, &[]).unwrap(), "[]\n");
        // types from metadata: booleans as true/false, JSON as a nested value, not a string
        let mut sp = spec(Format::Json, Dialect::Postgres);
        sp.known = vec![Some(ValueKind::Int), Some(ValueKind::Bool), Some(ValueKind::Json), Some(ValueKind::Int)];
        let typed = vec![vec![s("1"), s("t"), s("{\"a\": [1, 2]}"), s("1e999x")]];
        let names: Vec<String> = ["id", "ok", "doc", "n"].iter().map(|c| c.to_string()).collect();
        assert_eq!(render_text(&sp, &names, &typed).unwrap(), "[\n  {\"id\": 1, \"ok\": true, \"doc\": {\"a\":[1,2]}, \"n\": \"1e999x\"}\n]\n");

        let text = render_text(&spec(Format::Markdown, Dialect::Postgres), &cols, &rows).unwrap();
        assert_eq!(
            text,
            "| id | author | price | code |\n| ---: | --- | ---: | --- |\n| 7109 | Ника Лукина | 199.90 | 007 |\n\
             | 7108 | Кавычка ' и ; запятая, \"тут\" |  | 12 |\n| 7107 |  | -5 |  |\n"
        );
        let mut sp = spec(Format::Markdown, Dialect::Postgres);
        sp.prefs.null_text = "NULL".into();
        let odd = vec![vec![s("a|b\nc"), None]];
        let names = vec!["x|y".to_string(), "z".to_string()];
        assert_eq!(render_text(&sp, &names, &odd).unwrap(), "| x\\|y | z |\n| --- | --- |\n| a\\|b<br>c | NULL |\n");
    }

    #[test]
    fn insert_statements() {
        let (cols, rows) = data();
        let sp = spec(Format::Insert, Dialect::Postgres);
        let text = render_text(&sp, &cols, &rows[..2]).unwrap();
        assert_eq!(
            text,
            "INSERT INTO public.books (id, author, price, code) VALUES (7109, 'Ника Лукина', 199.90, '007');\n\
             INSERT INTO public.books (id, author, price, code) VALUES (7108, 'Кавычка '' и ; запятая, \"тут\"', NULL, '12');\n"
        );
        let mut sp = spec(Format::Insert, Dialect::MySql);
        sp.table = "`books`".into();
        sp.prefs.multirow = true;
        sp.prefs.batch = 2;
        let text = render_text(&sp, &cols[..1], &rows).unwrap();
        assert_eq!(text, "INSERT INTO `books` (id)\nVALUES (7109),\n       (7108);\nINSERT INTO `books` (id)\nVALUES (7107);\n");
        // keyword names and names with capital letters are quoted
        let sp = spec(Format::Insert, Dialect::Postgres);
        let text = render_text(&sp, &["order".to_string(), "Name".into()], &[vec![s("1"), s("x")]]).unwrap();
        assert_eq!(text, "INSERT INTO public.books (\"order\", \"Name\") VALUES (1, 'x');\n");
        // a backslash in PostgreSQL goes into E'…' (as when editing cells)
        let text = render_text(&sp, &cols[1..2], &[vec![s("a\\b")]]).unwrap();
        assert_eq!(text, "INSERT INTO public.books (author) VALUES (E'a\\\\b');\n");
    }

    #[test]
    fn update_statements() {
        let (cols, rows) = data();
        let mut sp = spec(Format::Update, Dialect::Sqlite);
        sp.table = "books".into();
        let text = render_text(&sp, &cols[..3], &rows[..2]).unwrap();
        assert_eq!(
            text,
            "UPDATE books SET author = 'Ника Лукина', price = 199.90 WHERE id = 7109;\n\
             UPDATE books SET author = 'Кавычка '' и ; запятая, \"тут\"', price = NULL WHERE id = 7108;\n"
        );
        // a composite key, NULL in the key
        sp.key = vec![0, 3];
        let text = render_text(&sp, &cols, &rows[2..]).unwrap();
        assert_eq!(text, "UPDATE books SET author = '', price = -5 WHERE id = 7107 AND code IS NULL;\n");
        sp.key = vec![];
        assert!(render_text(&sp, &cols, &rows).unwrap_err().contains("ключа"));
        sp.key = vec![0, 1, 2, 3];
        assert!(render_text(&sp, &cols, &rows).unwrap_err().contains("обновлять нечего"));
        sp.key = vec![0];
        sp.table = "  ".into();
        assert!(render_text(&sp, &cols, &rows).unwrap_err().contains("таблицу"));
    }

    fn xlsx_part(path: &Path, name: &str) -> String {
        let mut zip = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
        let mut out = String::new();
        zip.by_name(name).unwrap().read_to_string(&mut out).unwrap();
        out
    }

    #[test]
    fn xlsx_types_header_and_query_sheet() {
        let dir = std::env::temp_dir().join(format!("rowjoin-export-{}", std::process::id()));
        let path = dir.join("вложенная папка").join("книги.xlsx");
        let (mut cols, mut rows) = data();
        cols.push("added".into());
        let dates = ["2026-11-30 12:05:00", "2026-11-29 08:00:00", "2026-11-28 23:59:59"];
        for (r, d) in rows.iter_mut().zip(dates) {
            r.push(s(d));
        }
        let mut sp = spec(Format::Xlsx, Dialect::Postgres);
        sp.prefs.query_sheet = true;
        write_file(&sp, &cols, &rows, &path).unwrap();
        let sheet = xlsx_part(&path, "xl/worksheets/sheet1.xml");
        // numbers as numbers, "007" as text, NULL as an empty cell, a date as a number with a format
        assert!(sheet.contains("<v>7109</v>") && sheet.contains("<v>199.9</v>") && sheet.contains("<v>-5</v>"), "{sheet}");
        assert!(sheet.contains("<pane ySplit=\"1\""), "header is frozen: {sheet}");
        assert!(sheet.contains("<v>46356.50347222"), "datetime as an Excel number: {sheet}");
        let strings = xlsx_part(&path, "xl/sharedStrings.xml");
        assert!(strings.contains("Ника Лукина") && strings.contains("007") && strings.contains("author"), "{strings}");
        let book = xlsx_part(&path, "xl/workbook.xml");
        assert!(book.contains("name=\"Книги\"") && book.contains("name=\"Запрос\""), "{book}");
        assert!(xlsx_part(&path, "xl/sharedStrings.xml").contains("select * from books"));

        // transposition: column names — in the first column
        sp.prefs.transpose = true;
        sp.prefs.query_sheet = false;
        write_file(&sp, &cols, &rows, &path).unwrap();
        let sheet = xlsx_part(&path, "xl/worksheets/sheet1.xml");
        assert!(sheet.contains("<pane xSplit=\"1\""), "{sheet}");
        assert!(sheet.contains("<c r=\"B1\"") && sheet.contains("<c r=\"D1\""), "id in the first row, 3 values: {sheet}");

        // sheet limit
        let wide: Vec<String> = (0..XLSX_MAX_COLS + 1).map(|i| format!("c{i}")).collect();
        sp.prefs.transpose = false;
        assert!(write_xlsx(&sp, &wide, &[], &path).unwrap_err().contains("16384"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn csv_file_has_no_bom_and_names_are_safe() {
        let dir = std::env::temp_dir().join(format!("rowjoin-export-csv-{}", std::process::id()));
        let path = dir.join("out.csv");
        let (cols, rows) = data();
        let sp = spec(Format::Csv, Dialect::Postgres);
        write_file(&sp, &cols, &rows, &path).unwrap();
        assert!(std::fs::read(&path).unwrap().starts_with(b"id,"));
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(file_stem("Активные: книги / 2026?"), "Активные_ книги _ 2026_");
        assert_eq!(file_stem("  ...  "), "export");
        assert_eq!(sheet_name("a[b]:c*d?e/f\\g"), "abcdefg");
        assert_eq!(sheet_name("Запрос"), "Результат");
        assert_eq!(sheet_name(&"я".repeat(40)).chars().count(), 31);
    }

    #[test]
    fn prefs_old_config_with_bom_still_reads() {
        // an old config with a bom field still reads: unknown fields are ignored
        let prefs: Prefs = serde_json::from_str(r#"{"bom": true, "header": false}"#).unwrap();
        assert!(!prefs.header);
    }
}
