//! Pure operations on the result grid: parsing text pasted from Excel, selection summary,
//! multi-column sorting, JSON formatting without reordering keys.

use crate::db::Cell;
use std::cmp::Ordering;

/// Parses clipboard text into rows and cells, as Excel, LibreOffice and Google Sheets produce it:
/// cells separated by tabs, rows by newlines. A quoted cell (as a value containing a newline
/// or tab is copied) runs to the closing quote, `""` inside is one quote.
/// A quote not at the start of a cell is an ordinary character. A final newline is the end of the text, not an empty row.
pub fn parse_tsv(text: &str) -> Vec<Vec<String>> {
    if text.is_empty() {
        return Vec::new();
    }
    // an empty Excel cell is copied as "\r\n" — that is one empty cell, not nothing
    let text = text.strip_suffix('\n').map(|t| t.strip_suffix('\r').unwrap_or(t)).unwrap_or(text);
    let chars: Vec<char> = text.chars().collect();
    let mut rows = vec![Vec::new()];
    let mut i = 0;
    loop {
        let (cell, next) = read_cell(&chars, i);
        rows.last_mut().expect("row always exists").push(cell);
        i = next;
        match chars.get(i) {
            None => break,
            Some('\t') => i += 1,
            Some('\r') if chars.get(i + 1) == Some(&'\n') => {
                i += 2;
                rows.push(Vec::new());
            }
            Some(_) => {
                // '\n' or a lone '\r'
                i += 1;
                rows.push(Vec::new());
            }
        }
    }
    rows
}

/// The cell at position `i`: its text and where it ended (at a separator or at the end).
fn read_cell(chars: &[char], i: usize) -> (String, usize) {
    let plain = |from: usize| {
        let end = (from..chars.len()).find(|&k| matches!(chars[k], '\t' | '\n' | '\r')).unwrap_or(chars.len());
        (chars[from..end].iter().collect::<String>(), end)
    };
    if chars.get(i) != Some(&'"') {
        return plain(i);
    }
    let mut out = String::new();
    let mut k = i + 1;
    while k < chars.len() {
        if chars[k] == '"' {
            if chars.get(k + 1) == Some(&'"') {
                out.push('"');
                k += 2;
                continue;
            }
            // a closing quote counts only before a separator or at the end; otherwise the quotes were part of the text
            if matches!(chars.get(k + 1), None | Some('\t' | '\n' | '\r')) {
                return (out, k + 1);
            }
            return plain(i);
        }
        out.push(chars[k]);
        k += 1;
    }
    plain(i)
}

/// A clipboard value in a form Excel will parse back into a single cell:
/// containing a tab, a newline or a leading quote — quoted, with inner quotes doubled.
pub fn tsv_field(s: &str) -> String {
    if s.contains(['\t', '\n', '\r']) || s.starts_with('"') { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_string() }
}

/// Summary of the selected cells.
#[derive(Clone, Debug, PartialEq)]
pub struct Agg {
    /// Number of selected cells
    pub count: usize,
    /// How many of them are NULL
    pub nulls: usize,
    /// Sum, average, minimum and maximum — if all values (except NULL) are numbers
    pub num: Option<NumAgg>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NumAgg {
    pub sum: String,
    pub avg: String,
    pub min: String,
    pub max: String,
}

/// A decimal number without an exponent: mantissa and number of digits after the point.
fn parse_dec(s: &str) -> Option<(i128, u32)> {
    let (neg, body) = match s.strip_prefix('-') {
        Some(b) => (true, b),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    let (int, frac) = body.split_once('.').unwrap_or((body, ""));
    if int.is_empty() && frac.is_empty() || !int.bytes().all(|b| b.is_ascii_digit()) || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if int.len() + frac.len() > 30 {
        return None;
    }
    let digits = format!("{int}{frac}");
    let m: i128 = if digits.is_empty() { 0 } else { digits.parse().ok()? };
    Some((if neg { -m } else { m }, frac.len() as u32))
}

fn pow10(n: u32) -> Option<i128> {
    10i128.checked_pow(n)
}

/// The mantissa with `scale` digits after the point, as text, without trailing zeros in the fraction.
fn dec_text(m: i128, scale: u32, trim: bool) -> String {
    let neg = m < 0;
    let digits = m.unsigned_abs().to_string();
    let s = scale as usize;
    let (int, frac) = if digits.len() > s {
        (digits[..digits.len() - s].to_string(), digits[digits.len() - s..].to_string())
    } else {
        ("0".to_string(), format!("{}{digits}", "0".repeat(s - digits.len())))
    };
    let frac = if trim { frac.trim_end_matches('0').to_string() } else { frac };
    let mut out = String::new();
    if neg && (int != "0" || frac.bytes().any(|b| b != b'0')) {
        out.push('-');
    }
    out.push_str(&int);
    if !frac.is_empty() {
        out.push('.');
        out.push_str(&frac);
    }
    out
}

/// Division rounding halves away from zero.
fn div_round(a: i128, b: i128) -> i128 {
    let q = a / b;
    let r = a % b;
    if (r.abs() * 2) >= b.abs() { q + if (a < 0) != (b < 0) { -1 } else { 1 } } else { q }
}

/// Summarizes values: count, NULLs, and if all values are numbers — sum, average, minimum and maximum.
/// Numbers without an exponent are summed exactly (0.1 + 0.2 = 0.3); minimum and maximum keep
/// the form shown by the grid.
pub fn aggregate<'a>(values: impl Iterator<Item = &'a Cell>) -> Agg {
    let mut count = 0;
    let mut texts: Vec<&str> = Vec::new();
    for v in values {
        count += 1;
        if let Some(s) = v {
            texts.push(s.as_str());
        }
    }
    let nulls = count - texts.len();
    Agg { count, nulls, num: numeric_agg(&texts) }
}

fn numeric_agg(texts: &[&str]) -> Option<NumAgg> {
    if texts.is_empty() {
        return None;
    }
    let decs: Option<Vec<(i128, u32)>> = texts.iter().map(|s| parse_dec(s)).collect();
    if let Some(decs) = decs
        && let Some(agg) = exact_agg(texts, &decs)
    {
        return Some(agg);
    }
    let nums: Vec<f64> = texts.iter().map(|s| s.parse::<f64>().ok().filter(|x| x.is_finite())).collect::<Option<_>>()?;
    let sum: f64 = nums.iter().sum();
    let pick = |want: Ordering| {
        let mut best = 0;
        for (i, x) in nums.iter().enumerate() {
            if x.partial_cmp(&nums[best]) == Some(want) {
                best = i;
            }
        }
        texts[best].to_string()
    };
    Some(NumAgg { sum: sum.to_string(), avg: (sum / nums.len() as f64).to_string(), min: pick(Ordering::Less), max: pick(Ordering::Greater) })
}

fn exact_agg(texts: &[&str], decs: &[(i128, u32)]) -> Option<NumAgg> {
    let scale = decs.iter().map(|d| d.1).max()?;
    let aligned: Vec<i128> = decs.iter().map(|&(m, s)| m.checked_mul(pow10(scale - s)?)).collect::<Option<_>>()?;
    let sum = aligned.iter().try_fold(0i128, |acc, &x| acc.checked_add(x))?;
    // the average is computed four digits more precisely than the most precise values
    let extra = 4;
    let avg = div_round(sum.checked_mul(pow10(extra)?)?, aligned.len() as i128);
    let (mut lo, mut hi) = (0, 0);
    for (i, x) in aligned.iter().enumerate() {
        if *x < aligned[lo] {
            lo = i;
        }
        if *x > aligned[hi] {
            hi = i;
        }
    }
    Some(NumAgg { sum: dec_text(sum, scale, false), avg: dec_text(avg, scale + extra, true), min: texts[lo].to_string(), max: texts[hi].to_string() })
}

/// Sorting after clicking the header of column `key`. Without Shift (`add == false`) — by that column only:
/// ascending → descending → no sorting. With Shift — add the column to the sort
/// or cycle its place in it (ascending → descending → remove), leaving the others untouched.
pub fn next_sort<K: PartialEq>(sort: &mut Vec<(K, bool)>, key: K, add: bool) {
    let pos = sort.iter().position(|(k, _)| *k == key);
    if !add && !(sort.len() == 1 && pos == Some(0)) {
        sort.clear();
        sort.push((key, true));
        return;
    }
    match pos {
        Some(i) if sort[i].1 => sort[i].1 = false,
        Some(i) => {
            sort.remove(i);
        }
        None => sort.push((key, true)),
    }
}

/// Whether this is valid JSON.
pub fn is_json(s: &str) -> bool {
    !s.trim().is_empty() && serde_json::from_str::<serde::de::IgnoredAny>(s).is_ok()
}

/// JSON with indentation (two spaces). Only spaces and newlines change: key order,
/// number and string spelling stay as they were. `None` means not JSON.
pub fn json_pretty(s: &str) -> Option<String> {
    reformat_json(s, true)
}

/// JSON on one line, without spaces outside strings. `None` means not JSON.
pub fn json_compact(s: &str) -> Option<String> {
    reformat_json(s, false)
}

fn reformat_json(s: &str, pretty: bool) -> Option<String> {
    if !is_json(s) {
        return None;
    }
    let mut out = String::with_capacity(s.len() * 2);
    let mut depth = 0usize;
    let mut chars = s.chars().peekable();
    let newline = |out: &mut String, depth: usize| {
        out.push('\n');
        out.push_str(&"  ".repeat(depth));
    };
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                out.push('"');
                let mut escaped = false;
                for c in chars.by_ref() {
                    out.push(c);
                    if escaped {
                        escaped = false;
                    } else if c == '\\' {
                        escaped = true;
                    } else if c == '"' {
                        break;
                    }
                }
            }
            '{' | '[' => {
                out.push(c);
                while chars.peek().is_some_and(|c| c.is_whitespace()) {
                    chars.next();
                }
                // an empty object or array stays as it was, on one line
                if matches!(chars.peek(), Some('}' | ']')) {
                    out.push(chars.next().expect("closing bracket exists"));
                } else {
                    depth += 1;
                    if pretty {
                        newline(&mut out, depth);
                    }
                }
            }
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                if pretty {
                    newline(&mut out, depth);
                }
                out.push(c);
            }
            ',' => {
                out.push(',');
                if pretty {
                    newline(&mut out, depth);
                }
            }
            ':' => out.push_str(if pretty { ": " } else { ":" }),
            c if c.is_whitespace() => {}
            c => out.push(c),
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cells(v: &[Option<&str>]) -> Vec<Cell> {
        v.iter().map(|x| x.map(str::to_string)).collect()
    }

    #[test]
    fn excel_clipboard_is_split_into_rows_and_cells() {
        assert_eq!(parse_tsv("a\tb\r\nc\td\r\n"), [vec!["a", "b"], vec!["c", "d"]]);
        assert_eq!(parse_tsv("one"), [vec!["one"]]);
        assert_eq!(parse_tsv("x\n"), [vec!["x"]]);
        assert!(parse_tsv("").is_empty());
        assert_eq!(parse_tsv("\r\n"), [vec![""]], "an empty cell from Excel is one empty cell");
        // empty cells at the edges and in the middle
        assert_eq!(parse_tsv("\ta\t\n\t\t"), [vec!["", "a", ""], vec!["", "", ""]]);
        // Excel quotes a value containing a newline and quotes
        assert_eq!(parse_tsv("\"line 1\nline 2\"\t\"say \"\"hi\"\"\"\n2\t3"), [vec!["line 1\nline 2", "say \"hi\""], vec!["2", "3"]]);
        // a quote not at the start and an unclosed quote are just characters
        assert_eq!(parse_tsv("5\" pipe\t\"open"), [vec!["5\" pipe", "\"open"]]);
        assert_eq!(parse_tsv("\"a\"b\tc"), [vec!["\"a\"b", "c"]]);
    }

    #[test]
    fn copied_fields_round_trip_through_the_parser() {
        let values = ["plain", "two\nlines", "tab\there", "\"quoted\"", "inner \" quote", ""];
        let line = values.iter().map(|v| tsv_field(v)).collect::<Vec<_>>().join("\t");
        assert_eq!(parse_tsv(&line), [values.iter().map(|v| v.to_string()).collect::<Vec<_>>()]);
    }

    #[test]
    fn selection_summary_is_exact_for_decimals() {
        let a = aggregate(cells(&[Some("0.1"), Some("0.2"), None, Some("-1.25")]).iter());
        assert_eq!((a.count, a.nulls), (4, 1));
        let n = a.num.expect("numbers");
        assert_eq!(n.sum, "-0.95");
        assert_eq!(n.avg, "-0.316667");
        assert_eq!((n.min.as_str(), n.max.as_str()), ("-1.25", "0.2"));
        let n = aggregate(cells(&[Some("10"), Some("20"), Some("30")]).iter()).num.expect("numbers");
        assert_eq!((n.sum.as_str(), n.avg.as_str()), ("60", "20"));
        // exponent — via f64
        let n = aggregate(cells(&[Some("1e3"), Some("2")]).iter()).num.expect("numbers");
        assert_eq!((n.sum.as_str(), n.min.as_str(), n.max.as_str()), ("1002", "2", "1e3"));
        // text among numbers — no sums, but the count is there
        let a = aggregate(cells(&[Some("1"), Some("abc")]).iter());
        assert_eq!((a.count, a.num), (2, None));
        assert_eq!(aggregate(cells(&[None, None]).iter()).num, None);
        assert_eq!(aggregate(cells(&[Some("NaN")]).iter()).num, None);
    }

    #[test]
    fn shift_click_builds_a_multi_column_sort() {
        let mut s: Vec<(usize, bool)> = Vec::new();
        next_sort(&mut s, 1, false);
        assert_eq!(s, [(1, true)]);
        next_sort(&mut s, 1, false);
        assert_eq!(s, [(1, false)]);
        next_sort(&mut s, 1, false);
        assert!(s.is_empty());
        next_sort(&mut s, 1, false);
        next_sort(&mut s, 3, true);
        assert_eq!(s, [(1, true), (3, true)]);
        next_sort(&mut s, 3, true);
        assert_eq!(s, [(1, true), (3, false)]);
        next_sort(&mut s, 1, true);
        assert_eq!(s, [(1, false), (3, false)]);
        next_sort(&mut s, 1, true);
        assert_eq!(s, [(3, false)]);
        // a click without Shift on a column from several — sort by it only
        next_sort(&mut s, 2, true);
        next_sort(&mut s, 3, false);
        assert_eq!(s, [(3, true)]);
    }

    #[test]
    fn json_is_reformatted_without_reordering() {
        let src = r#"{"z":1,"a":[1, 2,{"k":"v, \"x\" : y"}],"e":{},"n":null}"#;
        assert_eq!(
            json_pretty(src).expect("JSON"),
            "{\n  \"z\": 1,\n  \"a\": [\n    1,\n    2,\n    {\n      \"k\": \"v, \\\"x\\\" : y\"\n    }\n  ],\n  \"e\": {},\n  \"n\": null\n}"
        );
        assert_eq!(json_compact(&json_pretty(src).expect("JSON")).expect("JSON"), src.replace(", 2", ",2"));
        assert_eq!(json_pretty("[ ]").as_deref(), Some("[]"));
        assert_eq!(json_pretty("12.50").as_deref(), Some("12.50"));
        assert!(json_pretty("{oops}").is_none());
        assert!(json_pretty("").is_none());
        assert!(!is_json("   "));
    }
}
