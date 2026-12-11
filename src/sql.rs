//! SQL lexer, splitting a script into statements, and identifier quoting.
//!
//! The lexer works on bytes: all delimiters in SQL are ASCII, and the bytes
//! of multibyte UTF-8 characters (>= 0x80) count as part of a word,
//! so token boundaries never fall inside a character.

use crate::config::DriverKind;
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialect {
    Generic,
    Postgres,
    MySql,
    Sqlite,
}

impl From<DriverKind> for Dialect {
    fn from(d: DriverKind) -> Self {
        match d {
            DriverKind::Postgres => Dialect::Postgres,
            DriverKind::MySql => Dialect::MySql,
            DriverKind::Sqlite => Dialect::Sqlite,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tok {
    Space,
    LineComment,
    BlockComment,
    Str,
    QuotedIdent,
    Number,
    Word,
    Punct,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    pub kind: Tok,
    pub start: usize,
    pub end: usize,
}

fn is_word_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b >= 0x80
}

fn is_word_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80
}

/// Splits text into tokens that cover all of `src` without gaps.
pub fn tokenize(src: &str, d: Dialect) -> Vec<Token> {
    let s = src.as_bytes();
    let n = s.len();
    let mut out = Vec::new();
    let mut i = 0;
    while i < n {
        let start = i;
        let b = s[i];
        let kind = if b.is_ascii_whitespace() {
            while i < n && s[i].is_ascii_whitespace() {
                i += 1;
            }
            Tok::Space
        } else if (b == b'-' && s.get(i + 1) == Some(&b'-') && (d != Dialect::MySql || s.get(i + 2).is_none_or(|&c| c <= b' ' || c == 0x7F)))
            || (b == b'#' && d == Dialect::MySql)
        {
            // MySQL: `--` is a comment only if followed by a space or a control character; `5--1` is 5 - (-1)
            while i < n && s[i] != b'\n' {
                i += 1;
            }
            Tok::LineComment
        } else if b == b'/' && s.get(i + 1) == Some(&b'*') {
            i += 2;
            while i < n && !(s[i] == b'*' && s.get(i + 1) == Some(&b'/')) {
                i += 1;
            }
            i = (i + 2).min(n);
            Tok::BlockComment
        } else if b == b'\'' {
            i = scan_string(s, i, d == Dialect::MySql);
            Tok::Str
        } else if (b == b'e' || b == b'E') && s.get(i + 1) == Some(&b'\'') && d != Dialect::MySql {
            // E'...' is a PostgreSQL string with backslash escaping
            i = scan_string(s, i + 1, true);
            Tok::Str
        } else if b == b'"' || (b == b'`' && d != Dialect::Postgres) {
            // MySQL without ANSI_QUOTES: "…" is a string, and \" inside it does not close the quote
            i = scan_quoted(s, i, b, b == b'"' && d == Dialect::MySql);
            Tok::QuotedIdent
        } else if b == b'$'
            && d != Dialect::MySql
            && let Some(end) = scan_dollar(s, i)
        {
            i = end;
            Tok::Str
        } else if b.is_ascii_digit() || (b == b'.' && s.get(i + 1).is_some_and(|c| c.is_ascii_digit())) {
            while i < n && (s[i].is_ascii_alphanumeric() || s[i] == b'.') {
                // exponent: 1e-5
                if (s[i] == b'e' || s[i] == b'E') && matches!(s.get(i + 1), Some(b'-') | Some(b'+')) {
                    i += 1;
                }
                i += 1;
            }
            Tok::Number
        } else if is_word_start(b) {
            while i < n && is_word_char(s[i]) {
                i += 1;
            }
            Tok::Word
        } else {
            i += 1;
            Tok::Punct
        };
        out.push(Token { kind, start, end: i });
    }
    out
}

/// `i` points at the opening quote. Returns the position after the closing quote.
fn scan_string(s: &[u8], i: usize, backslash: bool) -> usize {
    scan_quoted(s, i, b'\'', backslash)
}

/// A string or quoted name `q`: a doubled quote stands for the quote itself, `\` (if enabled) escapes the next byte.
fn scan_quoted(s: &[u8], mut i: usize, q: u8, backslash: bool) -> usize {
    let n = s.len();
    i += 1;
    while i < n {
        match s[i] {
            b'\\' if backslash => i += 2,
            c if c == q && s.get(i + 1) == Some(&q) => i += 2,
            c if c == q => return i + 1,
            _ => i += 1,
        }
    }
    n
}

/// Whether a string (or quoted name) ends in the same place if the server reads `\` differently from `tokenize`:
/// NO_BACKSLASH_ESCAPES and ANSI_QUOTES in MySQL, standard_conforming_strings = off in PostgreSQL.
fn ends_the_same_either_way(src: &str, t: &Token, d: Dialect) -> bool {
    let s = src.as_bytes();
    let q = s[t.start];
    let ambiguous = match t.kind {
        Tok::Str => q == b'\'',
        Tok::QuotedIdent => q == b'"' && d == Dialect::MySql,
        _ => false,
    };
    !ambiguous || !src[t.start..t.end].contains('\\') || scan_quoted(s, t.start, q, true) == scan_quoted(s, t.start, q, false)
}

/// PostgreSQL dollar-quoted strings: `$$ ... $$`, `$tag$ ... $tag$`.
fn scan_dollar(s: &[u8], i: usize) -> Option<usize> {
    let n = s.len();
    let mut j = i + 1;
    if j < n && (s[j].is_ascii_alphabetic() || s[j] == b'_') {
        while j < n && (s[j].is_ascii_alphanumeric() || s[j] == b'_') {
            j += 1;
        }
    }
    if j >= n || s[j] != b'$' {
        return None; // this is a parameter such as $1, or just a sign
    }
    let tag = &s[i..=j];
    let mut k = j + 1;
    while k + tag.len() <= n {
        if &s[k..k + tag.len()] == tag {
            return Some(k + tag.len());
        }
        k += 1;
    }
    Some(n)
}

/// A single statement inside a script: a byte range without the terminating `;`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Statement {
    pub start: usize,
    pub end: usize,
}

impl Statement {
    pub fn text<'a>(&self, src: &'a str) -> &'a str {
        &src[self.start..self.end]
    }
}

fn upper_word(src: &str, t: &Token) -> String {
    src[t.start..t.end].to_ascii_uppercase()
}

/// Splits a script into statements.
///
/// Separators: `;` and a blank line (as in DBeaver's "smart" mode).
/// Inside `CREATE TRIGGER/FUNCTION/PROCEDURE` bodies, the nesting of
/// `BEGIN ... END` is tracked so that semicolons in the body do not split the statement.
pub fn split(src: &str, d: Dialect) -> Vec<Statement> {
    let toks = tokenize(src, d);
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    let mut end = 0usize;
    let mut depth = 0i32;
    let mut words: Vec<String> = Vec::new(); // the first words of the current statement
    let mut block = false;

    let mut flush = |start: &mut Option<usize>, end: usize, words: &mut Vec<String>, block: &mut bool, depth: &mut i32| {
        if let Some(s) = start.take() {
            out.push(Statement { start: s, end });
        }
        words.clear();
        *block = false;
        *depth = 0;
    };

    for (idx, t) in toks.iter().enumerate() {
        match t.kind {
            Tok::Space => {
                let blank = src[t.start..t.end].matches('\n').count() >= 2;
                if blank && depth == 0 && start.is_some() {
                    flush(&mut start, end, &mut words, &mut block, &mut depth);
                }
            }
            Tok::LineComment | Tok::BlockComment => {}
            Tok::Punct if &src[t.start..t.end] == ";" && depth == 0 => {
                flush(&mut start, end, &mut words, &mut block, &mut depth);
            }
            _ => {
                if start.is_none() {
                    start = Some(t.start);
                }
                end = t.end;
                if t.kind == Tok::Word {
                    let w = upper_word(src, t);
                    if words.len() < 6 {
                        words.push(w.clone());
                        if words[0] == "CREATE" && matches!(w.as_str(), "TRIGGER" | "FUNCTION" | "PROCEDURE" | "EVENT") {
                            block = true;
                        }
                    }
                    if block {
                        match w.as_str() {
                            "BEGIN" | "CASE" => depth += 1,
                            "END" => {
                                let next = toks[idx + 1..].iter().find(|t| !matches!(t.kind, Tok::Space | Tok::LineComment | Tok::BlockComment));
                                let closes_inner = next.is_some_and(|nt| {
                                    nt.kind == Tok::Word && matches!(upper_word(src, nt).as_str(), "IF" | "LOOP" | "WHILE" | "REPEAT")
                                });
                                if !closes_inner {
                                    depth = (depth - 1).max(0);
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
    }
    flush(&mut start, end, &mut words, &mut block, &mut depth);
    out
}

/// The statement under the caret (byte position `pos`).
pub fn statement_at(src: &str, stmts: &[Statement], pos: usize) -> Option<Statement> {
    if let Some(s) = stmts.iter().find(|s| pos >= s.start && pos <= s.end) {
        return Some(*s);
    }
    let prev = stmts.iter().rev().find(|s| s.end <= pos);
    let next = stmts.iter().find(|s| s.start >= pos);
    // Caret right after a statement on the same line (e.g. after `;`)
    if let Some(p) = prev
        && !src[p.end..pos].contains('\n')
    {
        return Some(*p);
    }
    // Caret on the separator line before the next statement
    if let Some(nx) = next
        && src[pos..nx.start].matches('\n').count() <= 1
    {
        return Some(*nx);
    }
    prev.or(next).copied()
}

/// The first keyword of a statement (skipping comments and parentheses).
pub fn first_keyword(sql: &str) -> String {
    tokenize(sql, Dialect::Generic).iter().find(|t| t.kind == Tok::Word).map(|t| upper_word(sql, t)).unwrap_or_default()
}

/// The first `n` words of a statement in upper case (comments and parentheses are skipped).
pub fn leading_words(sql: &str, n: usize) -> Vec<String> {
    tokenize(sql, Dialect::Generic).iter().filter(|t| t.kind == Tok::Word).take(n).map(|t| upper_word(sql, t)).collect()
}

/// The statement returns rows, and the console limit (like LIMIT) applies to it.
pub fn is_row_query(sql: &str) -> bool {
    matches!(first_keyword(sql).as_str(), "SELECT" | "WITH" | "VALUES" | "TABLE")
}

/// A conservative check before re-sending a statement for a page or a row count.
/// Side effects of arbitrary functions and views cannot be detected from the text.
pub fn can_replay_result(sql: &str, d: Dialect) -> bool {
    let tokens = tokenize(sql, d);
    let mut words = Vec::new();
    let mut ended = false;
    for t in &tokens {
        match t.kind {
            Tok::BlockComment if d == Dialect::MySql && (sql[t.start..t.end].starts_with("/*!") || sql[t.start..t.end].starts_with("/*M!")) => {
                return false;
            }
            // \ inside quotes: where a string ends is decided by the session mode (NO_BACKSLASH_ESCAPES, ANSI_QUOTES,
            // standard_conforming_strings) — the text alone cannot tell whether a second command follows it
            Tok::Str | Tok::QuotedIdent if !ends_the_same_either_way(sql, t, d) => {
                return false;
            }
            Tok::Space | Tok::LineComment | Tok::BlockComment => continue,
            Tok::Punct if &sql[t.start..t.end] == ";" => {
                if ended {
                    return false;
                }
                ended = true;
            }
            _ if ended => return false,
            Tok::Word => words.push(upper_word(sql, t)),
            _ => {}
        }
    }
    if !matches!(words.first().map(String::as_str), Some("SELECT" | "WITH" | "VALUES" | "TABLE")) {
        return false;
    }
    if words.iter().any(|w| matches!(w.as_str(), "INSERT" | "UPDATE" | "DELETE" | "MERGE" | "REPLACE" | "INTO")) {
        return false;
    }
    // PostgreSQL and MySQL: the locking variants FOR SHARE / FOR NO KEY UPDATE,
    // and MySQL's LOCK IN SHARE MODE.
    if words.windows(2).any(|w| w[0] == "FOR" && matches!(w[1].as_str(), "UPDATE" | "SHARE" | "NO" | "KEY"))
        || words.windows(4).any(|w| w == ["LOCK", "IN", "SHARE", "MODE"])
    {
        return false;
    }
    true
}

/// How a statement changes transaction state: `Some(true)` — opens one, `Some(false)` — ends one.
pub fn tx_effect(sql: &str) -> Option<bool> {
    let w = leading_words(sql, 6);
    let second = w.get(1).map(String::as_str);
    let chain = w.windows(2).any(|p| p[0] == "AND" && p[1] == "CHAIN");
    match w.first()?.as_str() {
        "BEGIN" | "START" => Some(true),
        "ROLLBACK" if second == Some("TO") || (matches!(second, Some("WORK" | "TRANSACTION")) && w.get(2).is_some_and(|s| s == "TO")) => None,
        "COMMIT" | "END" | "ABORT" | "ROLLBACK" => Some(chain),
        "PREPARE" if second == Some("TRANSACTION") => Some(false),
        _ => None,
    }
}

/// A statement that cannot run inside a transaction (manual transaction mode does not open one before it).
pub fn outside_transaction(sql: &str) -> bool {
    let w = leading_words(sql, 6);
    let second = w.get(1).map(String::as_str);
    match w.first().map(String::as_str) {
        Some("VACUUM") => true,
        Some("CREATE" | "DROP") if matches!(second, Some("DATABASE" | "TABLESPACE" | "SUBSCRIPTION")) => true,
        Some("ALTER") if matches!(second, Some("SYSTEM")) => true,
        Some("CREATE" | "DROP" | "REINDEX") => w.iter().any(|x| x == "CONCURRENTLY"),
        _ => false,
    }
}

/// Truncates a string to `max` characters, appending an ellipsis.
pub fn ellipsize(s: &str, max: usize) -> String {
    if s.chars().count() <= max { s.to_string() } else { format!("{}…", s.chars().take(max.saturating_sub(1)).collect::<String>().trim_end()) }
}

/// Result title from a comment directly above a statement (`-- …`, `# …`, or `/* … */`).
/// The comment must be on its own line, with no blank line before the statement;
/// the line closest to the statement containing a letter or a digit is taken (decoration lines made only
/// of dashes are skipped); for a block comment, its first such line from the top.
pub fn comment_title(src: &str, stmt_start: usize, d: Dialect, max_chars: usize) -> Option<String> {
    let before = src.get(..stmt_start)?;
    let toks = tokenize(before, d);
    let mut comments: Vec<&str> = Vec::new();
    let mut i = toks.len();
    loop {
        // gap between the comment and what follows: at most one newline
        if i > 0 && toks[i - 1].kind == Tok::Space {
            if before[toks[i - 1].start..toks[i - 1].end].matches('\n').count() > 1 {
                break;
            }
            i -= 1;
        }
        if i == 0 || !matches!(toks[i - 1].kind, Tok::LineComment | Tok::BlockComment) {
            break;
        }
        let t = toks[i - 1];
        // a comment at the end of the previous statement's line does not count
        let line_start = before[..t.start].rfind('\n').map(|k| k + 1).unwrap_or(0);
        if !before[line_start..t.start].trim().is_empty() {
            break;
        }
        comments.push(&before[t.start..t.end]);
        i -= 1;
        if t.kind == Tok::BlockComment {
            break;
        }
    }
    // comments are walked from the statement upward: the nearest line comment comes first,
    // while lines inside a block comment are still read top to bottom
    let text = comments.iter().find_map(|raw| {
        let body = if raw.starts_with("/*") { raw.trim_start_matches("/*").trim_end_matches("*/") } else { raw.trim_start_matches(['-', '#']) };
        body.lines().map(|l| l.trim().trim_start_matches('*').trim()).find(|l| l.chars().any(char::is_alphanumeric))
    })?;
    Some(ellipsize(text, max_chars))
}

/// Table name after the first FROM: `table` or `schema.table`.
pub fn guess_table(sql: &str) -> Option<String> {
    let toks = tokenize(sql, Dialect::Generic);
    let mut it = toks.iter().filter(|t| !matches!(t.kind, Tok::Space | Tok::LineComment | Tok::BlockComment));
    while let Some(t) = it.next() {
        if t.kind == Tok::Word && sql[t.start..t.end].eq_ignore_ascii_case("from") {
            let mut name = String::new();
            let mut expect_ident = true;
            for n in it.by_ref() {
                let s = &sql[n.start..n.end];
                match n.kind {
                    Tok::Word | Tok::QuotedIdent if expect_ident => {
                        name.push_str(s.trim_matches(|c| c == '"' || c == '`'));
                        expect_ident = false;
                    }
                    Tok::Punct if s == "." && !expect_ident => {
                        name.push('.');
                        expect_ident = true;
                    }
                    _ => break,
                }
            }
            return (!name.is_empty() && !name.ends_with('.')).then_some(name);
        }
    }
    None
}

/// Unquotes the inner text: a doubled quote is unescaped, as is `\` before a quote or a `\`.
fn auto_strip_quoted(inner: &str, q: char) -> String {
    let mut out = String::new();
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && matches!(chars.peek(), Some(&n) if n == q || n == '\\') {
            out.push(chars.next().unwrap());
        } else if c == q && chars.peek() == Some(&q) {
            chars.next();
            out.push(q);
        } else {
            out.push(c);
        }
    }
    out
}

/// Value of a string literal without quotes (including E'…' and PostgreSQL dollar-quoted strings).
fn auto_string_value(text: &str) -> String {
    if let Some(stripped) = text.strip_prefix('$') {
        // $$…$$ or $tag$…$tag$
        if let Some(end) = stripped.find('$') {
            let delim = &text[..end + 2];
            if text.len() >= delim.len() * 2 && text.ends_with(delim) {
                return text[delim.len()..text.len() - delim.len()].to_string();
            }
        }
        return text.to_string();
    }
    let (start, q) =
        if text.len() >= 2 && (text.starts_with("E'") || text.starts_with("e'")) { (2, '\'') } else { (1, text.chars().next().unwrap_or('\'')) };
    if text.len() > start && text.ends_with(q) { auto_strip_quoted(&text[start..text.len() - q.len_utf8()], q) } else { text.to_string() }
}

/// Name from an identifier token, without quotes.
fn auto_unquote(text: &str, kind: Tok) -> String {
    if kind == Tok::QuotedIdent && text.len() >= 2 {
        let q = text.chars().next().unwrap_or('"');
        auto_strip_quoted(&text[1..text.len() - q.len_utf8()], q)
    } else {
        text.to_string()
    }
}

/// A literal as a value in the title: a number (possibly signed), an unquoted string, NULL, TRUE, FALSE.
fn auto_literal(sql: &str, toks: &[Token], idxs: &[usize], d: Dialect) -> Option<String> {
    let txt = |i: usize| &sql[toks[i].start..toks[i].end];
    match idxs {
        [i] => {
            let t = &toks[*i];
            match t.kind {
                Tok::Number => Some(txt(*i).to_string()),
                Tok::Str => Some(auto_string_value(txt(*i))),
                Tok::QuotedIdent if d == Dialect::MySql && txt(*i).starts_with('"') => Some(auto_string_value(txt(*i))),
                Tok::Word if matches!(txt(*i).to_ascii_uppercase().as_str(), "NULL" | "TRUE" | "FALSE") => Some(txt(*i).to_string()),
                _ => None,
            }
        }
        [s, n] if toks[*s].kind == Tok::Punct && matches!(txt(*s), "-" | "+") && toks[*n].kind == Tok::Number => {
            Some(format!("{}{}", txt(*s), txt(*n)))
        }
        _ => None,
    }
}

/// Column at the start of a condition: `col`, `t.col`, `schema.t.col`, `"Col"` — returns the last name and how many tokens were consumed.
fn auto_column(sql: &str, toks: &[Token], idxs: &[usize]) -> Option<(String, usize)> {
    let txt = |i: usize| &sql[toks[i].start..toks[i].end];
    let first = toks[*idxs.first()?];
    if !matches!(first.kind, Tok::Word | Tok::QuotedIdent) {
        return None;
    }
    // a call such as lower(name) is not a column
    let mut name = auto_unquote(txt(idxs[0]), first.kind);
    let mut pos = 1;
    while pos + 1 < idxs.len()
        && toks[idxs[pos]].kind == Tok::Punct
        && txt(idxs[pos]) == "."
        && matches!(toks[idxs[pos + 1]].kind, Tok::Word | Tok::QuotedIdent)
    {
        name = auto_unquote(txt(idxs[pos + 1]), toks[idxs[pos + 1]].kind);
        pos += 2;
    }
    if pos < idxs.len() && toks[idxs[pos]].kind == Tok::Punct && txt(idxs[pos]) == "(" {
        return None;
    }
    Some((name, pos))
}

/// One WHERE condition rendered for a tab title, or None if the condition is unsuitable.
fn auto_condition(sql: &str, toks: &[Token], depths: &[i32], part: &[usize], d: Dialect) -> Option<String> {
    let txt = |i: usize| &sql[toks[i].start..toks[i].end];
    let is_word = |i: usize, w: &str| toks[i].kind == Tok::Word && txt(i).eq_ignore_ascii_case(w);
    let words: Vec<String> = part.iter().map(|&i| if toks[i].kind == Tok::Word { txt(i).to_ascii_uppercase() } else { String::new() }).collect();
    let (col, pos) = auto_column(sql, toks, part)?;
    let rest = &part[pos..];
    let rest_words = &words[pos..];
    if rest.is_empty() {
        return None;
    }
    // col IS [NOT] NULL
    if rest_words[0] == "IS" {
        return match rest_words {
            [_, w] if w == "NULL" => Some(format!("{col} IS NULL")),
            [_, n, w] if n == "NOT" && w == "NULL" => Some(format!("{col} IS NOT NULL")),
            _ => None,
        };
    }
    // col BETWEEN lo AND hi
    if rest_words[0] == "BETWEEN" {
        let and = rest[1..].iter().position(|&i| depths[i] == depths[rest[0]] && is_word(i, "AND"))? + 1;
        let lo = auto_literal(sql, toks, &rest[1..and], d)?;
        let hi = auto_literal(sql, toks, &rest[and + 1..], d)?;
        return Some(format!("{col}={}..{}", ellipsize(&lo, 16), ellipsize(&hi, 16)));
    }
    // col [NOT] IN (...)
    if rest_words[0] == "IN" || (rest_words[0] == "NOT" && rest_words.get(1).is_some_and(|w| w == "IN")) {
        let not_in = rest_words[0] == "NOT";
        let open = if not_in { 2 } else { 1 };
        if rest.len() < open + 2 || txt(rest[open]) != "(" || txt(rest[rest.len() - 1]) != ")" {
            return None;
        }
        let inner = &rest[open + 1..rest.len() - 1];
        if inner.is_empty() {
            return None;
        }
        let mut vals: Vec<String> = Vec::new();
        let mut cur: Vec<usize> = Vec::new();
        for &i in inner {
            if toks[i].kind == Tok::Punct && txt(i) == "," && depths[i] == depths[rest[open]] + 1 {
                vals.push(ellipsize(&auto_literal(sql, toks, &cur, d)?, 16));
                cur.clear();
            } else {
                cur.push(i);
            }
        }
        vals.push(ellipsize(&auto_literal(sql, toks, &cur, d)?, 16));
        let shown = if vals.len() > 3 { format!("{} +{}", vals[..3].join(","), vals.len() - 3) } else { vals.join(",") };
        return Some(if not_in { format!("{col} NOT IN {shown}") } else { format!("{col}={shown}") });
    }
    // col LIKE/ILIKE '…'
    if matches!(rest_words[0].as_str(), "LIKE" | "ILIKE") {
        let v = auto_literal(sql, toks, &rest[1..], d)?;
        return Some(format!("{col} LIKE {}", ellipsize(&v, 16)));
    }
    if rest_words[0] == "NOT" {
        return None;
    }
    // col <operator> value
    let (op, vstart) = if txt(rest[0]) == "=" && toks[rest[0]].kind == Tok::Punct && !(rest.get(1).is_some_and(|&i| txt(i) == "=")) {
        ("=", 1)
    } else if toks[rest[0]].kind == Tok::Punct && matches!(txt(rest[0]), "<" | ">" | "!") {
        match txt(rest[0]) {
            ">" if rest.get(1).is_some_and(|&i| txt(i) == "=") => (">=", 2),
            "<" if rest.get(1).is_some_and(|&i| txt(i) == "=") => ("<=", 2),
            "<" if rest.get(1).is_some_and(|&i| txt(i) == ">") => ("<>", 2),
            "!" if rest.get(1).is_some_and(|&i| txt(i) == "=") => ("!=", 2),
            ">" => (">", 1),
            "<" => ("<", 1),
            _ => return None,
        }
    } else {
        return None;
    };
    let v = auto_literal(sql, toks, &rest[vstart..], d)?;
    Some(format!("{col}{op}{}", ellipsize(&v, 16)))
}

/// Automatic result tab title: the table (or the select list without FROM) and simple WHERE conditions.
/// For example: `selling_books [book_id=355743]`, `orders + customers [status=paid]`, `version()`.
/// None for statements that are not SELECT/WITH and for a subquery in FROM.
pub fn auto_title(sql: &str, d: Dialect, max_chars: usize) -> Option<String> {
    let toks: Vec<Token> = tokenize(sql, d).into_iter().filter(|t| !matches!(t.kind, Tok::Space | Tok::LineComment | Tok::BlockComment)).collect();
    if toks.is_empty() {
        return None;
    }
    let txt = |i: usize| &sql[toks[i].start..toks[i].end];
    let is_word = |i: usize, w: &str| toks[i].kind == Tok::Word && txt(i).eq_ignore_ascii_case(w);
    let mut depths = vec![0i32; toks.len()];
    let mut depth = 0i32;
    for (i, t) in toks.iter().enumerate() {
        depths[i] = depth;
        if t.kind == Tok::Punct {
            match txt(i) {
                "(" => depth += 1,
                ")" => depth = (depth - 1).max(0),
                _ => {}
            }
        }
    }
    const END_WORDS: [&str; 11] = ["ORDER", "GROUP", "HAVING", "LIMIT", "OFFSET", "FETCH", "FOR", "WINDOW", "UNION", "INTERSECT", "EXCEPT"];
    let is_end = |i: usize| (toks[i].kind == Tok::Punct && txt(i) == ";") || END_WORDS.iter().any(|w| is_word(i, w));
    if !is_word(0, "SELECT") && !is_word(0, "WITH") {
        return None;
    }
    let from = (0..toks.len()).find(|&i| depths[i] == 0 && is_word(i, "FROM"));
    let Some(from) = from else {
        // No FROM: the select list of the main SELECT (for WITH — the first top-level SELECT)
        let sel = if is_word(0, "SELECT") { 0 } else { (0..toks.len()).find(|&i| depths[i] == 0 && is_word(i, "SELECT"))? };
        let mut list = String::new();
        let mut prev_end: Option<usize> = None;
        for i in (sel + 1)..toks.len() {
            if depths[i] == 0 && toks[i].kind == Tok::Punct && txt(i) == ";" {
                break;
            }
            if prev_end.is_some_and(|pe| pe < toks[i].start) {
                list.push(' ');
            }
            list.push_str(txt(i));
            prev_end = Some(toks[i].end);
        }
        if list.trim().is_empty() {
            return None;
        }
        return Some(ellipsize(list.trim(), max_chars));
    };
    // Tables from the top-level FROM: comma-separated and JOIN, a subquery as the first table — None
    let mut tables: Vec<String> = Vec::new();
    let mut expect = true;
    let mut i = from + 1;
    while i < toks.len() {
        if depths[i] != 0 {
            i += 1;
            continue;
        }
        if toks[i].kind == Tok::Punct && txt(i) == ";" {
            break;
        }
        if END_WORDS.iter().any(|w| is_word(i, w)) || is_word(i, "WHERE") {
            break;
        }
        if expect && (is_word(i, "LATERAL") || is_word(i, "ONLY")) {
            i += 1;
            continue;
        }
        if expect && toks[i].kind == Tok::Punct && txt(i) == "(" {
            if tables.is_empty() {
                return None;
            }
            // a subquery in a JOIN is not part of the title: its contents are deeper than zero and skipped
            // at the start of the loop, and the alias after the parenthesis is an ordinary word with expect = false
            expect = false;
            i += 1;
            continue;
        }
        if expect {
            if !matches!(toks[i].kind, Tok::Word | Tok::QuotedIdent) {
                if tables.is_empty() {
                    return None;
                }
                break;
            }
            let mut name = auto_unquote(txt(i), toks[i].kind);
            let mut j = i + 1;
            while j + 1 < toks.len()
                && depths[j] == 0
                && toks[j].kind == Tok::Punct
                && txt(j) == "."
                && matches!(toks[j + 1].kind, Tok::Word | Tok::QuotedIdent)
            {
                name = auto_unquote(txt(j + 1), toks[j + 1].kind);
                j += 2;
            }
            tables.push(name);
            i = j;
            expect = false;
            continue;
        }
        if (toks[i].kind == Tok::Punct && txt(i) == ",") || is_word(i, "JOIN") {
            expect = true;
        }
        i += 1;
    }
    if tables.is_empty() {
        return None;
    }
    let object = match tables.len() {
        1 => tables[0].clone(),
        2 => format!("{} + {}", tables[0], tables[1]),
        n => format!("{} +{}", tables[0], n - 1),
    };
    // Top-level WHERE and its end
    let Some(where_idx) = (from..toks.len()).find(|&i| depths[i] == 0 && is_word(i, "WHERE")) else {
        return Some(ellipsize(&object, max_chars));
    };
    let mut where_end = toks.len();
    for (i, &depth) in depths.iter().enumerate().skip(where_idx + 1) {
        if depth == 0 && is_end(i) {
            where_end = i;
            break;
        }
    }
    // Split WHERE by top-level AND; AND inside BETWEEN x AND y is not a separator
    let mut parts: Vec<Vec<usize>> = vec![Vec::new()];
    let mut between_pending = false;
    for (i, &depth) in depths.iter().enumerate().take(where_end).skip(where_idx + 1) {
        if depth == 0 && is_word(i, "AND") && !between_pending {
            parts.push(Vec::new());
            continue;
        }
        if depth == 0 && is_word(i, "BETWEEN") {
            between_pending = true;
        } else if depth == 0 && is_word(i, "AND") {
            between_pending = false;
        }
        parts.last_mut().unwrap().push(i);
    }
    let mut rendered: Vec<String> = Vec::new();
    let mut has_bad = false;
    for part in &parts {
        match auto_condition(sql, &toks, &depths, part, d) {
            Some(c) => rendered.push(c),
            None => has_bad = true,
        }
    }
    // First try all conditions, then drop them from the end, replacing the dropped part with …
    for keep in (0..=rendered.len()).rev() {
        let mut shown: Vec<&str> = rendered[..keep].iter().map(String::as_str).collect();
        if keep < rendered.len() || has_bad {
            shown.push("…");
        }
        let candidate = format!("{object} [{}]", shown.join(", "));
        if candidate.chars().count() <= max_chars {
            return Some(candidate);
        }
    }
    Some(ellipsize(&object, max_chars))
}

pub fn quote_ident(d: Dialect, s: &str) -> String {
    match d {
        Dialect::MySql => format!("`{}`", s.replace('`', "``")),
        _ => format!("\"{}\"", s.replace('"', "\"\"")),
    }
}

pub fn quote_literal(d: Dialect, s: &str) -> String {
    match d {
        Dialect::MySql => format!("'{}'", s.replace('\\', "\\\\").replace('\'', "''")),
        _ => format!("'{}'", s.replace('\'', "''")),
    }
}

pub fn qualified(d: Dialect, schema: &str, table: &str) -> String {
    if schema.is_empty() { quote_ident(d, table) } else { format!("{}.{}", quote_ident(d, schema), quote_ident(d, table)) }
}

/// A statement parameter asked for before execution: `:name`, `${name}`;
/// in MySQL and SQLite also `?`, in SQLite — `?NNN`, `@name`, `$name`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Param {
    /// How to display and remember the value: `:id`, `${id}`, `?1`
    pub name: String,
    pub range: Range<usize>,
}

/// Parameters in the statement text (outside strings and comments). `::` (a cast), `:=`, `a[1:n]` are not parameters.
pub fn params(sql: &str, d: Dialect) -> Vec<Param> {
    let toks: Vec<Token> = tokenize(sql, d).into_iter().filter(|t| t.kind != Tok::Space).collect();
    let txt = |t: &Token| &sql[t.start..t.end];
    let glued = |a: &Token, b: &Token| a.end == b.start;
    let mut out = Vec::new();
    let mut positional = 0;
    let mut i = 0;
    while i < toks.len() {
        let t = &toks[i];
        let next = toks.get(i + 1).filter(|n| glued(t, n));
        let prev = i.checked_sub(1).map(|j| &toks[j]).filter(|p| glued(p, t));
        if t.kind == Tok::Punct {
            match txt(t) {
                ":" => {
                    // a name, a number, or a bracket right before the colon means a[1:n], a label, or `::`
                    let after_value =
                        prev.is_some_and(|p| matches!(p.kind, Tok::Word | Tok::Number | Tok::QuotedIdent) || matches!(txt(p), ":" | ")" | "]"));
                    if !after_value && let Some(n) = next.filter(|n| n.kind == Tok::Word) {
                        out.push(Param { name: format!(":{}", txt(n)), range: t.start..n.end });
                        i += 2;
                        continue;
                    }
                }
                "$" => {
                    if let (Some(b), Some(w), Some(c)) = (next, toks.get(i + 2), toks.get(i + 3))
                        && txt(b) == "{"
                        && w.kind == Tok::Word
                        && glued(b, w)
                        && txt(c) == "}"
                        && glued(w, c)
                    {
                        out.push(Param { name: format!("${{{}}}", txt(w)), range: t.start..c.end });
                        i += 4;
                        continue;
                    }
                    if d == Dialect::Sqlite
                        && let Some(n) = next.filter(|n| n.kind == Tok::Word)
                    {
                        out.push(Param { name: format!("${}", txt(n)), range: t.start..n.end });
                        i += 2;
                        continue;
                    }
                }
                "@" if d == Dialect::Sqlite => {
                    if let Some(n) = next.filter(|n| n.kind == Tok::Word) {
                        out.push(Param { name: format!("@{}", txt(n)), range: t.start..n.end });
                        i += 2;
                        continue;
                    }
                }
                "?" if matches!(d, Dialect::MySql | Dialect::Sqlite) => {
                    if d == Dialect::Sqlite
                        && let Some(n) = next.filter(|n| n.kind == Tok::Number && txt(n).bytes().all(|b| b.is_ascii_digit()))
                    {
                        out.push(Param { name: format!("?{}", txt(n)), range: t.start..n.end });
                        i += 2;
                        continue;
                    }
                    positional += 1;
                    out.push(Param { name: format!("?{positional}"), range: t.start..t.end });
                }
                _ => {}
            }
        }
        i += 1;
    }
    out
}

/// Parameter substitutions in a statement: `(parameter range in the original text, length of the inserted value)`.
pub type Subs = Vec<(Range<usize>, usize)>;

/// Substitution into a statement: values are inserted as given (a string is written quoted).
/// Returns the text and the substitutions — for [`unsubstitute`].
pub fn substitute(sql: &str, params: &[Param], value: impl Fn(&str) -> String) -> (String, Subs) {
    let mut out = String::with_capacity(sql.len());
    let mut subs = Vec::new();
    let mut last = 0;
    for p in params {
        out.push_str(&sql[last..p.range.start]);
        let v = value(&p.name);
        subs.push((p.range.clone(), v.len()));
        out.push_str(&v);
        last = p.range.end;
    }
    out.push_str(&sql[last..]);
    (out, subs)
}

/// Position in the substituted text → position in the original (inside a substituted value — its parameter).
pub fn unsubstitute(pos: usize, subs: &[(Range<usize>, usize)]) -> usize {
    let mut delta = 0isize;
    for (r, len) in subs {
        let start = (r.start as isize + delta) as usize;
        if pos < start {
            break;
        }
        if pos < start + len {
            return r.start;
        }
        delta += *len as isize - r.len() as isize;
    }
    (pos as isize - delta).max(0) as usize
}

/// A DELETE or UPDATE without WHERE (and without LIMIT) — it would change every row of the table.
/// Returns the command (`DELETE` / `UPDATE`) and the table, as written in the statement.
pub fn unguarded_write(sql: &str, d: Dialect) -> Option<(String, String)> {
    let toks: Vec<Token> = tokenize(sql, d).into_iter().filter(|t| !matches!(t.kind, Tok::Space | Tok::LineComment | Tok::BlockComment)).collect();
    let up = |t: &Token| if t.kind == Tok::Word { sql[t.start..t.end].to_ascii_uppercase() } else { String::new() };
    let first = toks.first().map(up)?;
    // EXPLAIN without ANALYZE does not execute the statement
    if first == "EXPLAIN" && !toks.get(1).is_some_and(|t| up(t) == "ANALYZE") {
        return None;
    }
    let mut depth = 0i32;
    let mut main: Option<(usize, String)> = None;
    for (i, t) in toks.iter().enumerate() {
        match &sql[t.start..t.end] {
            "(" => depth += 1,
            ")" => depth -= 1,
            _ => {}
        }
        if depth != 0 || t.kind != Tok::Word {
            continue;
        }
        let w = up(t);
        match main {
            None => {
                let allowed = i == 0 || first == "WITH" || (first == "EXPLAIN" && i <= 2);
                match w.as_str() {
                    "DELETE" | "UPDATE" if allowed => main = Some((i, w)),
                    "SELECT" | "INSERT" | "MERGE" | "REPLACE" | "VALUES" | "TABLE" | "CREATE" | "ALTER" | "DROP" => return None,
                    _ if i == 0 && !matches!(w.as_str(), "WITH" | "EXPLAIN") => return None,
                    _ => {}
                }
            }
            Some(_) if matches!(w.as_str(), "WHERE" | "LIMIT") => return None,
            Some(_) => {}
        }
    }
    let (i, kind) = main?;
    let mut j = i + 1;
    if kind == "DELETE" {
        while j < toks.len() && up(&toks[j]) != "FROM" {
            j += 1;
        }
        j += 1;
    }
    while j < toks.len() && matches!(up(&toks[j]).as_str(), "ONLY" | "LOW_PRIORITY" | "IGNORE" | "QUICK" | "OR" | "ROLLBACK" | "ABORT" | "FAIL") {
        j += 1;
    }
    let mut name = String::new();
    while j < toks.len() && matches!(toks[j].kind, Tok::Word | Tok::QuotedIdent) {
        name.push_str(&sql[toks[j].start..toks[j].end]);
        if toks.get(j + 1).is_some_and(|t| &sql[t.start..t.end] == ".") {
            name.push('.');
            j += 2;
        } else {
            break;
        }
    }
    Some((kind, if name.is_empty() { "?".into() } else { name }))
}

/// Where in the statement the error is (byte), based on the server message text: "at offset N" (SQLite),
/// "near '…' at line N" (MySQL), `near "X"` (SQLite), the name of an unknown table or column.
/// PostgreSQL positions come from the driver itself (see `Driver::error_position`).
pub fn locate_error(stmt: &str, err: &str, d: Dialect) -> Option<usize> {
    let number = |s: &str| s.chars().take_while(char::is_ascii_digit).collect::<String>().parse::<usize>().ok();
    if let Some(i) = err.rfind(" at offset ")
        && let Some(n) = number(&err[i + 11..])
        && n <= stmt.len()
        && stmt.is_char_boundary(n)
    {
        return Some(n);
    }
    if let (Some(a), Some(b)) = (err.find("near '"), err.rfind("' at line "))
        && b >= a + 6
    {
        let snippet = &err[a + 6..b];
        let line = number(&err[b + 10..]).unwrap_or(1).max(1);
        let line_start = if line > 1 { stmt.match_indices('\n').nth(line - 2).map_or(0, |(i, _)| i + 1) } else { 0 };
        if snippet.is_empty() {
            return Some(stmt.trim_end().len());
        }
        // the server truncates the fragment — search for its beginning
        let head: String = snippet.chars().take(24).collect();
        if let Some(p) = stmt[line_start..].find(&head).or_else(|| stmt[line_start..].find(head.trim())) {
            return Some(line_start + p);
        }
    }
    let quoted = |pre: &str, close: char| -> Option<String> {
        let a = err.find(pre)? + pre.len();
        let rest = &err[a..];
        Some(rest[..rest.find(close)?].to_string())
    };
    let name = quoted("near \"", '"')
        .or_else(|| quoted("no such table: ", '\n').or_else(|| err.find("no such table: ").map(|a| err[a + 15..].trim().to_string())))
        .or_else(|| quoted("no such column: ", '\n').or_else(|| err.find("no such column: ").map(|a| err[a + 16..].trim().to_string())))
        .or_else(|| quoted("Unknown column '", '\''))
        .or_else(|| quoted("Table '", '\''))
        .or_else(|| quoted("relation \"", '"'))
        .or_else(|| quoted("column \"", '"'))?;
    let last = name.rsplit('.').next().unwrap_or(&name).trim().to_string();
    if last.is_empty() {
        return None;
    }
    let toks = tokenize(stmt, d);
    toks.iter()
        .find(|t| match t.kind {
            Tok::Word => stmt[t.start..t.end].eq_ignore_ascii_case(&last),
            Tok::QuotedIdent => stmt[t.start + 1..t.end.saturating_sub(1).max(t.start + 1)].eq_ignore_ascii_case(&last),
            _ => false,
        })
        .map(|t| t.start)
        .or_else(|| stmt.find(&last))
}

const KEYWORDS: &[&str] = &[
    "ADD",
    "ALL",
    "ALTER",
    "ANALYZE",
    "AND",
    "ANY",
    "ARRAY",
    "AS",
    "ASC",
    "AUTOINCREMENT",
    "AUTO_INCREMENT",
    "BEGIN",
    "BETWEEN",
    "BY",
    "CASCADE",
    "CASE",
    "CAST",
    "CHECK",
    "COLLATE",
    "COLUMN",
    "COMMENT",
    "COMMIT",
    "CONFLICT",
    "CONSTRAINT",
    "CREATE",
    "CROSS",
    "CURRENT_DATE",
    "CURRENT_TIMESTAMP",
    "CURSOR",
    "DATABASE",
    "DECLARE",
    "DEFAULT",
    "DELETE",
    "DESC",
    "DESCRIBE",
    "DISTINCT",
    "DO",
    "DROP",
    "DUPLICATE",
    "EACH",
    "ELSE",
    "END",
    "ENGINE",
    "ESCAPE",
    "EXCEPT",
    "EXECUTE",
    "EXISTS",
    "EXPLAIN",
    "FALSE",
    "FETCH",
    "FILTER",
    "FIRST",
    "FOR",
    "FOREIGN",
    "FROM",
    "FULL",
    "FUNCTION",
    "GRANT",
    "GROUP",
    "HAVING",
    "IF",
    "IGNORE",
    "ILIKE",
    "IN",
    "INDEX",
    "INNER",
    "INSERT",
    "INTERSECT",
    "INTERVAL",
    "INTO",
    "IS",
    "JOIN",
    "KEY",
    "LANGUAGE",
    "LATERAL",
    "LEFT",
    "LIKE",
    "LIMIT",
    "LOCK",
    "LOOP",
    "MATERIALIZED",
    "NATURAL",
    "NEXT",
    "NOT",
    "NOTHING",
    "NULL",
    "NULLS",
    "OF",
    "OFFSET",
    "ON",
    "ONLY",
    "OR",
    "ORDER",
    "OUTER",
    "OVER",
    "PARTITION",
    "PRAGMA",
    "PRIMARY",
    "PROCEDURE",
    "RECURSIVE",
    "REFERENCES",
    "REFRESH",
    "RELEASE",
    "RENAME",
    "REPLACE",
    "RESTRICT",
    "RETURN",
    "RETURNING",
    "RETURNS",
    "REVOKE",
    "RIGHT",
    "ROLLBACK",
    "ROW",
    "ROWS",
    "SAVEPOINT",
    "SCHEMA",
    "SELECT",
    "SEQUENCE",
    "SET",
    "SHOW",
    "SIMILAR",
    "SOME",
    "TABLE",
    "TEMP",
    "TEMPORARY",
    "THEN",
    "TO",
    "TRANSACTION",
    "TRIGGER",
    "TRUE",
    "TRUNCATE",
    "UNION",
    "UNIQUE",
    "UPDATE",
    "USE",
    "USING",
    "VACUUM",
    "VALUES",
    "VIEW",
    "WHEN",
    "WHERE",
    "WHILE",
    "WINDOW",
    "WITH",
];

const TYPES: &[&str] = &[
    "BIGINT",
    "BIGSERIAL",
    "BLOB",
    "BOOL",
    "BOOLEAN",
    "BYTEA",
    "CHAR",
    "CHARACTER",
    "DATE",
    "DATETIME",
    "DECIMAL",
    "DOUBLE",
    "FLOAT",
    "INT",
    "INTEGER",
    "JSON",
    "JSONB",
    "MONEY",
    "NUMERIC",
    "PRECISION",
    "REAL",
    "SERIAL",
    "SMALLINT",
    "TEXT",
    "TIME",
    "TIMESTAMP",
    "TIMESTAMPTZ",
    "TINYINT",
    "UUID",
    "VARCHAR",
    "VARYING",
    "ZONE",
];

pub fn is_keyword(upper: &str) -> bool {
    KEYWORDS.binary_search(&upper).is_ok()
}

pub fn is_type(upper: &str) -> bool {
    TYPES.binary_search(&upper).is_ok()
}

/// All keywords (upper case, alphabetical) — for autocompletion.
pub fn keywords() -> &'static [&'static str] {
    KEYWORDS
}

/// All types known to the lexer (upper case, alphabetical).
pub fn types() -> &'static [&'static str] {
    TYPES
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(src: &str, d: Dialect) -> Vec<String> {
        split(src, d).iter().map(|s| s.text(src).to_string()).collect()
    }

    #[test]
    fn keyword_tables_sorted() {
        assert!(KEYWORDS.windows(2).all(|w| w[0] < w[1]), "KEYWORDS is not sorted");
        assert!(TYPES.windows(2).all(|w| w[0] < w[1]), "TYPES is not sorted");
    }

    #[test]
    fn tokens_cover_input() {
        let src = "SELECT 'a;b', \"x\"\"y\" -- c;\n/* ; */ $$ ; $$ 1.5e-3 привет;";
        let toks = tokenize(src, Dialect::Postgres);
        let mut pos = 0;
        for t in &toks {
            assert_eq!(t.start, pos);
            pos = t.end;
        }
        assert_eq!(pos, src.len());
    }

    #[test]
    fn split_semicolons_and_quotes() {
        let src = "select 1; select ';' as x;\nselect \"a;b\" from t -- ; comment\n;";
        assert_eq!(texts(src, Dialect::Postgres), vec!["select 1", "select ';' as x", "select \"a;b\" from t"]);
    }

    #[test]
    fn split_blank_line() {
        let src = "select 1\n\nselect 2\nfrom t";
        assert_eq!(texts(src, Dialect::Generic), vec!["select 1", "select 2\nfrom t"]);
    }

    #[test]
    fn split_dollar_function() {
        let src = "CREATE FUNCTION f() RETURNS int AS $$\nBEGIN\n  RETURN 1;\n\nEND;\n$$ LANGUAGE plpgsql;\nselect f();";
        let parts = texts(src, Dialect::Postgres);
        assert_eq!(parts.len(), 2);
        assert!(parts[0].ends_with("plpgsql"));
    }

    #[test]
    fn split_sqlite_trigger() {
        let src = "CREATE TRIGGER t AFTER INSERT ON a BEGIN\n  UPDATE b SET x = 1;\n  DELETE FROM c;\nEND;\nSELECT 1;";
        let parts = texts(src, Dialect::Sqlite);
        assert_eq!(parts.len(), 2, "{parts:?}");
        assert!(parts[0].ends_with("END"));
    }

    #[test]
    fn split_mysql_procedure_with_if() {
        let src = "CREATE PROCEDURE p() BEGIN IF 1 THEN SELECT 1; END IF; SELECT 2; END; SELECT 3";
        let parts = texts(src, Dialect::MySql);
        assert_eq!(parts.len(), 2, "{parts:?}");
    }

    #[test]
    fn mysql_backslash_string() {
        let src = r"select 'it\'s; ok'; select 2";
        assert_eq!(texts(src, Dialect::MySql).len(), 2);
    }

    #[test]
    fn statement_under_cursor() {
        let src = "select 1;\nselect 2;  \n\nselect 3";
        let st = split(src, Dialect::Generic);
        let at = |p: usize| statement_at(src, &st, p).map(|s| s.text(src).to_string());
        assert_eq!(at(3).as_deref(), Some("select 1"));
        assert_eq!(at(9).as_deref(), Some("select 1")); // right after the `;`
        assert_eq!(at(src.find("2;").unwrap() + 4).as_deref(), Some("select 2"));
        assert_eq!(at(src.len()).as_deref(), Some("select 3"));
    }

    #[test]
    fn row_queries_and_transactions() {
        assert!(is_row_query("select 1"));
        assert!(is_row_query("  -- c\n(SELECT 1) UNION (SELECT 2)"));
        assert!(is_row_query("WITH x AS (SELECT 1) SELECT * FROM x"));
        assert!(!is_row_query("insert into t select * from s"));
        assert!(!is_row_query("explain select 1"));
        assert_eq!(tx_effect("begin"), Some(true));
        assert_eq!(tx_effect("START TRANSACTION"), Some(true));
        assert_eq!(tx_effect("commit"), Some(false));
        assert_eq!(tx_effect("end"), Some(false));
        assert_eq!(tx_effect("rollback"), Some(false));
        assert_eq!(tx_effect("ROLLBACK TO SAVEPOINT a"), None);
        assert_eq!(tx_effect("ROLLBACK WORK TO SAVEPOINT a"), None);
        assert_eq!(tx_effect("ROLLBACK TRANSACTION TO a"), None);
        assert_eq!(tx_effect("COMMIT AND CHAIN"), Some(true));
        assert_eq!(tx_effect("ROLLBACK WORK AND CHAIN"), Some(true));
        assert_eq!(tx_effect("COMMIT AND NO CHAIN"), Some(false));
        assert_eq!(tx_effect("ROLLBACK TRANSACTION AND NO CHAIN"), Some(false));
        assert_eq!(tx_effect("do $$ begin perform 1; end $$"), None);
        assert_eq!(tx_effect("select 1"), None);
    }

    #[test]
    fn replay_only_queries_without_explicit_writes_or_locks() {
        for sql in [
            "SELECT 1",
            "WITH x AS (SELECT 1) SELECT * FROM x",
            "VALUES (1)",
            "TABLE t",
            "SELECT '; update' /* DELETE */; -- ok",
            "SELECT \"update\" FROM t",
        ] {
            assert!(can_replay_result(sql, Dialect::Postgres), "{sql}");
        }
        for sql in [
            "INSERT INTO t VALUES (1) RETURNING *",
            "WITH x AS (DELETE FROM t RETURNING *) SELECT * FROM x",
            "WITH x AS (WITH y AS (UPDATE t SET a=1 RETURNING *) SELECT * FROM y) SELECT * FROM x",
            "SELECT * FROM t FOR SHARE",
            "SELECT * FROM t FOR NO KEY UPDATE",
            "SELECT * INTO new_table FROM t",
            "SELECT 1; DELETE FROM t",
            "SELECT 1;;",
        ] {
            assert!(!can_replay_result(sql, Dialect::Postgres), "{sql}");
        }
        assert!(can_replay_result("SELECT 'it''s; DELETE' # UPDATE\n", Dialect::MySql));
        assert!(!can_replay_result("SELECT * FROM t LOCK IN SHARE MODE", Dialect::MySql));
        assert!(!can_replay_result("SELECT 1 /*! INTO OUTFILE 'x' */", Dialect::MySql));
    }

    /// Where a string containing `\` ends is decided by the session mode, not the text. The result page is replayed
    /// only if no second command hides behind the string in any mode.
    #[test]
    fn replay_survives_any_backslash_mode() {
        let my = Dialect::MySql;
        let pg = Dialect::Postgres;
        // the same in every mode — replayable
        for (sql, d) in [
            (r"SELECT 'C:\path' AS p", my),
            (r"SELECT 'C:\\path', 'a\_b' AS p", my),
            (r#"SELECT "C:\path" AS p"#, my),
            (r"SELECT 'C:\path' AS p", pg),
            (r"SELECT E'it\'s; DELETE FROM t' AS p", pg),
            (r#"SELECT 1 AS "a\b""#, pg),
            ("SELECT 5 -- 1; DELETE FROM t", my),
            ("SELECT 5 --\t1; DELETE FROM t", my),
            ("SELECT 5 --", my),
            ("SELECT 5--1; DELETE FROM t", pg),
        ] {
            assert!(can_replay_result(sql, d), "{d:?}: {sql}");
        }
        // NO_BACKSLASH_ESCAPES, ANSI_QUOTES, standard_conforming_strings = off, or `--` without a space — not replayable
        for (sql, d) in [
            (r"SELECT 'a\'; DELETE FROM t; -- ' AS s", my),
            (r#"SELECT "x\"" AS s; DELETE FROM t"#, my),
            (r#"SELECT "x\""; DELETE FROM t; -- " AS s"#, my),
            (r"SELECT 'it\'s; DELETE' # UPDATE", my),
            ("SELECT 5--1;\nDELETE FROM t", my),
            ("SELECT 5---1; DELETE FROM t", my),
            (r"SELECT 'a\''; DELETE FROM t; SELECT ''", pg),
        ] {
            assert!(!can_replay_result(sql, d), "{d:?}: {sql}");
        }
        // statement splitting matches the server in normal mode
        assert_eq!(texts(r#"SELECT "x\"" AS s; DELETE FROM t"#, my).len(), 2);
        assert_eq!(texts("SELECT 5--1 AS s;\nDELETE FROM t", my).len(), 2);
        assert_eq!(texts("SELECT 5 -- 1 AS s;\nDELETE FROM t", my).len(), 1);
        assert_eq!(texts("SELECT 5--1 AS s;\nDELETE FROM t", pg).len(), 1);
    }

    #[test]
    fn titles_from_comments() {
        let src = "select 1;\n\n-- Активные книги\nselect * from books;\nselect 2; -- хвост\nselect 3;\n/* Отчёт\n   по городам */\nselect 4;\n-- первая\n-- вторая\nselect 5;\n-- далеко\n\nselect 6";
        let at = |needle: &str| comment_title(src, src.find(needle).unwrap(), Dialect::Generic, 40);
        assert_eq!(at("select * from books").as_deref(), Some("Активные книги"));
        assert_eq!(at("select 3").as_deref(), None, "a comment at the end of someone else's line does not count");
        assert_eq!(at("select 4").as_deref(), Some("Отчёт"));
        assert_eq!(at("select 5").as_deref(), Some("вторая"), "the line closest to the statement is taken");
        assert_eq!(at("select 6").as_deref(), None, "a blank line breaks the link");
        assert_eq!(at("select 1").as_deref(), None);
        assert_eq!(ellipsize("очень длинное название результата", 10), "очень дли…");
        assert_eq!(comment_title("# mysql\nselect 1", 8, Dialect::MySql, 40).as_deref(), Some("mysql"));
        // the title is the line right above the statement, decorations above it do not count
        let at_src = |s: &str| comment_title(s, s.find("select").unwrap(), Dialect::Generic, 40);
        let user = "-- --------------------\n-- восстановление подписки/продажи книги\n-- договоры автора\nselect * from docs_contracts;";
        assert_eq!(at_src(user).as_deref(), Some("договоры автора"));
        assert_eq!(at_src("-- Активные книги\n-- -------\nselect 1").as_deref(), Some("Активные книги"), "a decoration under the heading is skipped");
        assert_eq!(at_src("-- -----\n--\nselect 1").as_deref(), None, "decorations only — no title");
        assert_eq!(at_src("-- далеко\n\n-- близко\nselect 1").as_deref(), Some("близко"));
        assert_eq!(at_src("-- далеко\n\n-- ----\nselect 1").as_deref(), None, "do not go above a blank line");
        assert_eq!(at_src("/* ----\n Отчёт */\nselect 1").as_deref(), Some("Отчёт"));
        let my = "# первая\n# вторая\nselect 1";
        assert_eq!(comment_title(my, my.find("select").unwrap(), Dialect::MySql, 40).as_deref(), Some("вторая"));
    }

    #[test]
    fn auto_titles() {
        let at = |sql: &str| auto_title(sql, Dialect::Generic, 40);
        assert_eq!(at("SELECT * FROM selling_books WHERE book_id in (355743);").as_deref(), Some("selling_books [book_id=355743]"));
        assert_eq!(at("select * from selling_books where book_id in (1,2,3,4,5,6)").as_deref(), Some("selling_books [book_id=1,2,3 +3]"));
        // the full form is longer than 40 characters, so check the parse with a larger limit
        assert_eq!(
            auto_title("select * from orders where status = 'paid' and created_at >= '2026-01-01'", Dialect::Generic, 80).as_deref(),
            Some("orders [status=paid, created_at>=2026-01-01]")
        );
        assert_eq!(
            at("select * from orders where status = 'paid' and created_at >= '2026-01-01'").as_deref(),
            Some("orders [status=paid, …]"),
            "at a limit of 40 the second condition does not fit"
        );
        assert_eq!(at("select * from orders where total between 100 and 500").as_deref(), Some("orders [total=100..500]"));
        assert_eq!(at("select * from users where deleted_at is null").as_deref(), Some("users [deleted_at IS NULL]"));
        assert_eq!(at("select * from users where deleted_at is not null").as_deref(), Some("users [deleted_at IS NOT NULL]"));
        assert_eq!(at("select * from books where title like 'Война%'").as_deref(), Some("books [title LIKE Война%]"));
        assert_eq!(at("select * from books where title ilike 'Война%'").as_deref(), Some("books [title LIKE Война%]"));
        assert_eq!(at("select * from orders where id not in (1,2)").as_deref(), Some("orders [id NOT IN 1,2]"));
        assert_eq!(at("select * from orders where id <> 5").as_deref(), Some("orders [id<>5]"));
        assert_eq!(at("select * from orders where id != 5").as_deref(), Some("orders [id!=5]"));
        assert_eq!(at("select * from orders where id > -5").as_deref(), Some("orders [id>-5]"));
        assert_eq!(
            at("select * from orders o where o.customer_id = 42 and (a = 1 or b = 2)").as_deref(),
            Some("orders [customer_id=42, …]"),
            "the unparsed part is replaced by a single …"
        );
        assert_eq!(at("select * from users where lower(name) = 'x'").as_deref(), Some("users […]"));
        assert_eq!(at("select * from books.books").as_deref(), Some("books"), "the schema is stripped");
        assert_eq!(at("select * from \"My Table\"").as_deref(), Some("My Table"));
        assert_eq!(at("select * from orders o join customers c on c.id = o.customer_id").as_deref(), Some("orders + customers"));
        assert_eq!(
            at("select * from a join (select * from b) x on x.id = a.id join c on c.id = a.id where a.id = 1").as_deref(),
            Some("a + c [id=1]"),
            "a subquery in JOIN does not break FROM parsing"
        );
        assert_eq!(
            at("select * from orders o left join customers c on c.id = o.customer_id join items i on i.order_id = o.id").as_deref(),
            Some("orders +2")
        );
        assert_eq!(at("select * from a, b").as_deref(), Some("a + b"));
        assert_eq!(at("with t as (select * from y) select * from x where id = 1").as_deref(), Some("x [id=1]"), "the main statement's FROM is taken");
        assert_eq!(at("select version()").as_deref(), Some("version()"));
        assert_eq!(at("select 1 + 1").as_deref(), Some("1 + 1"));
        assert_eq!(at("select * from (select 1) t"), None);
        assert_eq!(at("show tables"), None);
        assert_eq!(at("insert into t values (1) returning *"), None);
        assert_eq!(auto_title("select * from `t` where `id` = 1", Dialect::MySql, 40).as_deref(), Some("t [id=1]"));
        assert_eq!(at("SELECT * FROM T WHERE ID IN (1)").as_deref(), Some("T [ID=1]"));
        assert_eq!(at("select * from orders where status = null and active = true").as_deref(), Some("orders [status=null, active=true]"));
        // truncation: conditions are dropped from the end, the result is no longer than max_chars and ends with …]
        let long = "select * from orders where alpha_column = 'aaaaaaaaaaaaaaaaaaaa' and beta_column = 'bbbbbbbbbbbbbbbbbbbb' \
                    and gamma_column = 'cccccccccccccccccccc'";
        let cut = auto_title(long, Dialect::Generic, 40).unwrap();
        assert!(cut.chars().count() <= 40, "{cut}");
        assert!(cut.ends_with("…]"), "{cut}");
        let cut2 =
            auto_title("select * from very_long_table_name_here where some_column = 'some quite long value here'", Dialect::Generic, 40).unwrap();
        assert!(cut2.chars().count() <= 40, "{cut2}");
    }

    #[test]
    fn table_names() {
        assert_eq!(guess_table("select * from books.books where id = 1").as_deref(), Some("books.books"));
        assert_eq!(guess_table("select o.id from orders o join customers c on c.id = o.cid").as_deref(), Some("orders"));
        assert_eq!(guess_table("select * from \"My Table\"").as_deref(), Some("My Table"));
        assert_eq!(guess_table("select 1").as_deref(), None);
        assert_eq!(guess_table("select * from (select 1) t").as_deref(), None);
    }

    #[test]
    fn quoting() {
        assert_eq!(quote_ident(Dialect::Postgres, "a\"b"), "\"a\"\"b\"");
        assert_eq!(quote_ident(Dialect::MySql, "a`b"), "`a``b`");
        assert_eq!(quote_literal(Dialect::MySql, "a'\\"), "'a''\\\\'");
        assert_eq!(first_keyword("  -- x\n insert into t values (1)"), "INSERT");
    }
}

#[cfg(test)]
mod run_check_tests {
    use super::*;

    fn names(sql: &str, d: Dialect) -> Vec<String> {
        params(sql, d).into_iter().map(|p| p.name).collect()
    }

    #[test]
    fn finds_parameters_but_not_casts_and_slices() {
        assert_eq!(names("SELECT * FROM t WHERE id = :id AND x::int > :min AND a[1:n] <> '' -- :c", Dialect::Postgres), [":id", ":min"]);
        assert_eq!(
            names("SELECT ${table_name}, ':x' FROM t WHERE a = ?", Dialect::Postgres),
            ["${table_name}"],
            "in PostgreSQL, ? is the jsonb operator"
        );
        assert_eq!(names("SELECT * FROM t WHERE a = ? AND b = ? AND @v := 1", Dialect::MySql), ["?1", "?2"], "@v in MySQL is a variable");
        assert_eq!(names("SELECT ?3, @a, $b, :c", Dialect::Sqlite), ["?3", "@a", "$b", ":c"]);
        assert_eq!(names("SELECT x FROM t WHERE l:LOOP", Dialect::Postgres), Vec::<String>::new());
    }

    #[test]
    fn substitutes_and_maps_positions_back() {
        let sql = "SELECT :a, :bb FROM t";
        let ps = params(sql, Dialect::Postgres);
        let (out, subs) = substitute(sql, &ps, |n| if n == ":a" { "'xyz'".into() } else { "1".into() });
        assert_eq!(out, "SELECT 'xyz', 1 FROM t");
        assert_eq!(unsubstitute(out.find("FROM").unwrap(), &subs), sql.find("FROM").unwrap());
        assert_eq!(unsubstitute(out.find("xyz").unwrap(), &subs), sql.find(":a").unwrap());
        assert_eq!(unsubstitute(3, &subs), 3);
    }

    #[test]
    fn detects_writes_without_where() {
        let d = Dialect::Postgres;
        assert_eq!(unguarded_write("DELETE FROM public.orders", d), Some(("DELETE".into(), "public.orders".into())));
        assert_eq!(unguarded_write("update \"Users\" set a = 1", d), Some(("UPDATE".into(), "\"Users\"".into())));
        assert_eq!(unguarded_write("WITH x AS (SELECT 1) DELETE FROM t", d), Some(("DELETE".into(), "t".into())));
        assert_eq!(unguarded_write("DELETE FROM t WHERE id = 1", d), None);
        assert_eq!(
            unguarded_write("UPDATE t SET a = (SELECT 1 WHERE true)", d),
            Some(("UPDATE".into(), "t".into())),
            "a WHERE in a subquery does not count"
        );
        assert_eq!(unguarded_write("UPDATE t SET a = 1 LIMIT 10", Dialect::MySql), None);
        assert_eq!(unguarded_write("INSERT INTO t VALUES (1) ON CONFLICT DO UPDATE SET a = 1", d), None);
        assert_eq!(unguarded_write("SELECT * FROM t FOR UPDATE", d), None);
        assert_eq!(unguarded_write("ALTER TABLE t ADD FOREIGN KEY (a) REFERENCES b ON DELETE CASCADE", d), None);
        assert_eq!(unguarded_write("EXPLAIN DELETE FROM t", d), None);
        assert_eq!(unguarded_write("EXPLAIN ANALYZE DELETE FROM t", d), Some(("DELETE".into(), "t".into())));
        assert_eq!(unguarded_write("DELETE t1 FROM t1 JOIN t2 ON t1.id = t2.id", Dialect::MySql), Some(("DELETE".into(), "t1".into())));
    }

    #[test]
    fn locates_errors_by_message() {
        let d = Dialect::MySql;
        let sql = "SELECT *\nFORM users";
        let my = "MySqlError { ERROR 1064 (42000): You have an error in your SQL syntax; check the manual that corresponds to your MySQL server version for the right syntax to use near 'FORM users' at line 2 }";
        assert_eq!(locate_error(sql, my, d), Some(9));
        // first line: line number 1 does not move the search before the start of the text
        let one = "You have an error in your SQL syntax; check the manual for the right syntax to use near 'FORM t' at line 1";
        assert_eq!(locate_error("SELECT * FORM t", one, d), Some(9));
        assert_eq!(locate_error("SELECT * FORM t", "… to use near '' at line 1", d), Some(15), "an empty fragment means the end of the statement");
        assert_eq!(locate_error("SELECT * FORM t", "near \"FORM\": syntax error in SELECT * FORM t at offset 9", Dialect::Sqlite), Some(9));
        assert_eq!(locate_error("SELECT x FROM t", "no such column: x", Dialect::Sqlite), Some(7));
        assert_eq!(locate_error("SELECT u.nam FROM users u", "Unknown column 'u.nam' in 'field list'", d), Some(9));
        assert_eq!(locate_error("SELECT 1", "connection lost", d), None);
    }
}
