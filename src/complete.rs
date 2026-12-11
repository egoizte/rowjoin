//! Autocompletion in the SQL editor: what to suggest at the caret position.
//!
//! The analysis is approximate and works on lexer tokens, without a full parser.
//! The words before the caret determine the context: a table name, an expression (columns, functions),
//! a keyword, a type, or a name after a dot (`u.` — an alias's columns, `public.` — a schema's tables).
//! The visible tables come from FROM / JOIN / UPDATE / INTO of the current statement — together with their aliases.
//!
//! [`Catalog`] provides the metadata. Whatever is still missing from it goes into [`Completion::needs`]:
//! the UI loads it and recomputes the suggestions when the data arrives.

use crate::db::{ColumnInfo, ForeignKey, TableInfo, TableKind};
use crate::sql::{self, Dialect, Tok};
use std::ops::Range;

/// Metadata state in the catalog.
pub enum Meta<T> {
    Ready(T),
    /// Already loading
    Loading,
    /// Not requested yet — needs loading
    Missing,
    /// The connection is not open yet: suggestions will open it themselves ([`Need::Connect`])
    Offline,
    /// The connection is not open and needs a password: suggestions ask to connect
    Login,
    /// Nowhere to get it from: a load or connection error, or no such object
    Unavailable,
}

/// Source of metadata for suggestions (the connection navigator tree).
pub trait Catalog {
    /// The schema in which the server looks for tables named without a schema.
    fn default_schema(&self) -> Option<&str>;
    fn schemas(&self) -> Meta<Vec<&str>>;
    fn tables(&self, schema: &str) -> Meta<Vec<&TableInfo>>;
    /// `table` is the exact name from [`Catalog::tables`].
    fn columns(&self, schema: &str, table: &str) -> Meta<&[ColumnInfo]>;
    /// The table's foreign keys in both directions (for `JOIN … ON` suggestions).
    fn foreign_keys(&self, _schema: &str, _table: &str) -> Meta<&[ForeignKey]> {
        Meta::Unavailable
    }
}

/// A catalog where tables named without a schema are looked up in another schema — the console schema.
pub struct InSchema<'a> {
    pub cat: &'a dyn Catalog,
    /// `None` — the connection's default schema
    pub schema: Option<&'a str>,
}

impl Catalog for InSchema<'_> {
    fn default_schema(&self) -> Option<&str> {
        self.schema.or_else(|| self.cat.default_schema())
    }
    fn schemas(&self) -> Meta<Vec<&str>> {
        self.cat.schemas()
    }
    fn tables(&self, schema: &str) -> Meta<Vec<&TableInfo>> {
        self.cat.tables(schema)
    }
    fn columns(&self, schema: &str, table: &str) -> Meta<&[ColumnInfo]> {
        self.cat.columns(schema, table)
    }
    fn foreign_keys(&self, schema: &str, table: &str) -> Meta<&[ForeignKey]> {
        self.cat.foreign_keys(schema, table)
    }
}

/// What to load so that suggestions become more complete.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Need {
    /// Open the connection (without a password prompt)
    Connect,
    Schemas,
    Tables(String),
    Columns(String, String),
    /// The table's foreign keys (schema, table)
    ForeignKeys(String, String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Column,
    /// A table alias from FROM / JOIN
    Alias,
    Table,
    View,
    Schema,
    Function,
    Keyword,
    Type,
    /// A join by foreign key: `orders o ON o.customer_id = c.id`, or the condition itself after ON
    Join,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub label: String,
    /// Hint on the right: the column type, "table", "schema"…
    pub detail: String,
    pub kind: Kind,
    /// The column is part of the primary key
    pub key: bool,
    /// What to insert instead of the word under the caret
    pub insert: String,
    /// How many characters to move the caret back after insertion (inside a function's parentheses)
    pub back: usize,
    /// Show suggestions again right after insertion (tables after FROM)
    pub chain: bool,
    tier: u8,
    prio: u8,
}

pub struct Completion {
    /// Replaceable text range (bytes): the whole word under the caret
    pub start: usize,
    pub end: usize,
    /// The typed part of the word (without the opening quote)
    pub prefix: String,
    pub items: Vec<Item>,
    pub needs: Vec<Need>,
    /// Part of the metadata is still loading — the list will grow
    pub loading: bool,
    /// No metadata until a password connection is made: the suggestion popup asks to connect
    pub login: bool,
    /// Suggestions after a dot: shown even with an empty prefix
    pub qualified: bool,
    /// How many typed characters before suggestions pop up by themselves.
    /// Where only keywords are expected — from two: a one-letter alias must not turn into UNION on Enter.
    pub auto_min: usize,
}

/// Do not show more than this: nobody scrolls through a long list anyway.
const MAX_ITEMS: usize = 200;

/// A significant token (without spaces and comments).
#[derive(Clone, Debug)]
struct Sig<'a> {
    kind: Tok,
    start: usize,
    end: usize,
    text: &'a str,
    /// The word in upper case (empty for other tokens)
    up: String,
}

impl Sig<'_> {
    fn is(&self, s: &str) -> bool {
        self.kind == Tok::Punct && self.text == s
    }
    fn word(&self, w: &str) -> bool {
        self.kind == Tok::Word && self.up == w
    }
    fn is_name(&self) -> bool {
        self.kind == Tok::QuotedIdent || self.kind == Tok::Word
    }
    /// The name without quotes.
    fn name(&self) -> String {
        if self.kind == Tok::QuotedIdent { unquote(self.text) } else { self.text.to_string() }
    }
}

fn unquote(s: &str) -> String {
    let Some(q) = s.chars().next() else { return String::new() };
    let body = &s[q.len_utf8()..];
    let body = body.strip_suffix(q).unwrap_or(body);
    let qq: String = [q, q].iter().collect();
    body.replace(&qq, &q.to_string())
}

/// A table from FROM / JOIN / UPDATE / INTO. A subquery has no name, only an alias.
#[derive(Clone, Debug, Default, PartialEq)]
struct TableRef {
    schema: Option<String>,
    name: String,
    alias: Option<String>,
}

impl TableRef {
    /// How to refer to it in a statement: its alias or its name.
    fn qualifier(&self) -> &str {
        self.alias.as_deref().unwrap_or(&self.name)
    }
}

#[derive(Debug, PartialEq)]
enum Ctx {
    /// Start of the statement
    Start,
    /// A table name is expected
    Table,
    /// An expression: columns, functions
    Column,
    /// After an expression a keyword is expected; the field holds the word starting the clause (FROM, WHERE…)
    AfterExpr(String),
    /// Name after a dot: `u.` / `public.` / `public.users.`
    Qualified(Vec<String>),
    /// Column list of `INSERT INTO t (…)`
    InsertColumns(TableRef),
    Type,
    Keyword,
    /// Nothing to suggest (e.g. inventing an alias after AS)
    Nothing,
}

/// Suggestions for position `cursor` (byte). `None` — the caret is in a string, a comment, or a number.
pub fn complete(text: &str, cursor: usize, d: Dialect, cat: Option<&dyn Catalog>) -> Option<Completion> {
    let mut cursor = cursor.min(text.len());
    while !text.is_char_boundary(cursor) {
        cursor -= 1;
    }
    let toks = sql::tokenize(text, d);
    let bytes = text.as_bytes();
    let at = toks.iter().find(|t| t.start < cursor && cursor <= t.end);
    let mut quoted = false;
    let (start, end, prefix) = match at {
        Some(t) if t.kind == Tok::Word => (t.start, t.end, &text[t.start..cursor]),
        Some(t) if t.kind == Tok::Number || t.kind == Tok::LineComment => return None,
        Some(t) if matches!(t.kind, Tok::Str | Tok::BlockComment | Tok::QuotedIdent) => {
            let len = t.end - t.start;
            let last = bytes[t.end - 1];
            let closed = match t.kind {
                Tok::BlockComment => len >= 4 && text[t.start..t.end].ends_with("*/"),
                Tok::Str => len >= 2 && (last == b'\'' || last == b'$'),
                _ => len >= 2 && last == bytes[t.start],
            };
            if cursor < t.end || !closed {
                if t.kind != Tok::QuotedIdent {
                    return None;
                }
                // quoted name: replace from the opening quote to the end of the word (and the closing quote, if it follows right after)
                quoted = true;
                let q = bytes[t.start];
                let mut e = cursor;
                while e < text.len() && is_ident_byte(bytes[e]) {
                    e += 1;
                }
                if e < text.len() && bytes[e] == q {
                    e += 1;
                }
                (t.start, e, &text[t.start + 1..cursor])
            } else {
                (cursor, cursor, "")
            }
        }
        _ => (cursor, cursor, ""),
    };

    let (s0, s1) = statement_bounds(text, &toks, d, start);
    let sig: Vec<Sig> = toks
        .iter()
        .filter(|t| t.start >= s0 && t.end <= s1.max(end) && !matches!(t.kind, Tok::Space | Tok::LineComment | Tok::BlockComment))
        .filter(|t| !(t.start == start && start != end)) // the word being completed does not take part in the analysis
        .map(|t| Sig {
            kind: t.kind,
            start: t.start,
            end: t.end,
            text: &text[t.start..t.end],
            up: if t.kind == Tok::Word { text[t.start..t.end].to_ascii_uppercase() } else { String::new() },
        })
        .collect();
    let before: Vec<Sig> = sig.iter().filter(|s| s.end <= start).cloned().collect();
    let (refs, ctes) = scope(&sig);
    let ctx = context(&before, start);

    let mut g = Gen {
        d,
        cat,
        prefix: prefix.to_lowercase(),
        raw_prefix: prefix.to_string(),
        quoted,
        next_paren: text[end..].starts_with('('),
        next_space: text[end..].starts_with(|c: char| c.is_whitespace()),
        items: Vec::new(),
        needs: Vec::new(),
        loading: false,
        login: false,
    };
    let mut auto_min = 1;
    let qualified = matches!(ctx, Ctx::Qualified(_));
    match &ctx {
        Ctx::Start => {
            auto_min = 2;
            g.keywords(0, starters(d));
            g.all_keywords(3);
        }
        Ctx::Table => {
            if before.last().is_some_and(|s| s.word("JOIN")) {
                g.join_tables(&refs, &ctes, 0);
            }
            for c in &ctes {
                g.push(c, "CTE", Kind::Table, false, g.ident(c), 0);
            }
            if let Some(cat) = cat {
                if let Some(ds) = cat.default_schema() {
                    let ds = ds.to_string();
                    g.tables(&ds, 0);
                }
                g.schemas(1);
            }
        }
        Ctx::Column => {
            if before.last().is_some_and(|s| s.word("ON"))
                && let Some(joined) = joined_before_on(&before)
            {
                g.join_conditions(&joined, &refs, &ctes, 0);
            }
            g.columns_in_scope(&refs, &ctes, 0);
            for r in &refs {
                if let Some(a) = &r.alias {
                    g.push(a, &r.name, Kind::Alias, false, g.ident(a), 1);
                } else if !r.name.is_empty() {
                    g.push(&r.name, &t!("completion-table"), Kind::Table, false, g.ident(&r.name), 1);
                }
            }
            g.functions(2);
            g.all_keywords(3);
            if refs.is_empty()
                && let Some(ds) = cat.and_then(|c| c.default_schema()).map(str::to_string)
            {
                g.tables(&ds, 4);
            }
        }
        Ctx::AfterExpr(clause) => {
            auto_min = 2;
            g.keywords(0, &after_expr(clause, d));
            g.all_keywords(3);
        }
        Ctx::Keyword => {
            auto_min = 2;
            g.all_keywords(3);
        }
        Ctx::Type => g.types(),
        Ctx::Qualified(quals) => g.qualified(quals, &refs, &ctes),
        Ctx::InsertColumns(r) => {
            if let Some((schema, t)) = g.resolve(r) {
                g.columns(&schema, &t, None, 0);
            }
        }
        Ctx::Nothing => {}
    }

    let Gen { mut items, needs, loading, login, .. } = g;
    // an exact match is promoted only within its own group: typed `to` in ORDER BY
    // is the start of the column `total`, not the keyword TO
    items.sort_by_key(|it| (it.tier.max(1), it.prio, it.tier));
    let mut seen = std::collections::HashSet::new();
    items.retain(|it| seen.insert((it.label.to_lowercase(), it.insert.clone())));
    items.truncate(MAX_ITEMS);
    Some(Completion { start, end, prefix: prefix.to_string(), items, needs, loading, login, qualified, auto_min })
}

/// What to load ahead of time while the caret just sits in the editor: the schemas and the default schema's tables.
/// A closed connection is not opened here: clicking into the editor is not yet a reason to connect — typing is.
pub fn prefetch(cat: &dyn Catalog) -> Vec<Need> {
    let mut out = Vec::new();
    if let Meta::Missing = cat.schemas() {
        out.push(Need::Schemas);
    }
    if let Some(ds) = cat.default_schema()
        && let Meta::Missing = cat.tables(ds)
    {
        out.push(Need::Tables(ds.to_string()));
    }
    out
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80
}

/// Bounds of the statement containing the caret (as in `sql::split`). A caret after the end of a statement
/// with no `;` or blank line in between continues that statement.
fn statement_bounds(text: &str, toks: &[sql::Token], d: Dialect, pos: usize) -> (usize, usize) {
    let stmts = sql::split(text, d);
    if let Some(s) = stmts.iter().find(|s| s.start <= pos && pos <= s.end) {
        return (s.start, s.end);
    }
    match stmts.iter().rev().find(|s| s.end <= pos) {
        Some(p) if !separated(text, toks, p.end, pos) => (p.start, pos),
        _ => (pos, pos),
    }
}

/// Whether a statement separator lies between the positions: `;` or a blank line.
fn separated(text: &str, toks: &[sql::Token], a: usize, b: usize) -> bool {
    toks.iter().filter(|t| t.end > a && t.start < b).any(|t| match t.kind {
        Tok::Punct => &text[t.start..t.end] == ";",
        Tok::Space => text[t.start.max(a)..t.end.min(b)].matches('\n').count() >= 2,
        _ => false,
    })
}

/// Index of the closing parenthesis for the `(` at position `i` (or the last token if there is none).
fn matching_paren(sig: &[Sig], i: usize) -> usize {
    let mut depth = 0;
    for (k, s) in sig.iter().enumerate().skip(i) {
        if s.is("(") {
            depth += 1;
        } else if s.is(")") {
            depth -= 1;
            if depth == 0 {
                return k;
            }
        }
    }
    sig.len().saturating_sub(1)
}

/// Words after a table name that cannot be an alias.
fn is_alias(s: &Sig) -> bool {
    match s.kind {
        Tok::QuotedIdent => true,
        Tok::Word => !sql::is_keyword(&s.up) && !matches!(s.up.as_str(), "LIMIT" | "OFFSET" | "FORCE" | "STRAIGHT_JOIN" | "TABLESAMPLE" | "INDEXED"),
        _ => false,
    }
}

/// Tables (with aliases) and CTE names mentioned in the statement.
fn scope(sig: &[Sig]) -> (Vec<TableRef>, Vec<String>) {
    let n = sig.len();
    let mut refs: Vec<TableRef> = Vec::new();
    let mut ctes = Vec::new();
    for i in 0..n {
        let s = &sig[i];
        // WITH name [(columns)] AS (
        let after_with = i > 0 && (sig[i - 1].word("WITH") || sig[i - 1].word("RECURSIVE") || sig[i - 1].is(","));
        if after_with && s.is_name() && !(s.kind == Tok::Word && sql::is_keyword(&s.up)) {
            let mut j = i + 1;
            if j < n && sig[j].is("(") {
                j = matching_paren(sig, j) + 1;
            }
            if j + 1 < n && sig[j].word("AS") && (sig[j + 1].is("(") || sig[j + 1].word("NOT") || sig[j + 1].word("MATERIALIZED")) {
                ctes.push(s.name());
            }
        }
        if s.kind != Tok::Word || !matches!(s.up.as_str(), "FROM" | "JOIN" | "UPDATE" | "INTO" | "TABLE") {
            continue;
        }
        let from_like = matches!(s.up.as_str(), "FROM" | "JOIN");
        let list = matches!(s.up.as_str(), "FROM" | "UPDATE");
        let mut j = i + 1;
        loop {
            while j < n && (sig[j].word("ONLY") || sig[j].word("LATERAL") || sig[j].word("IF") || sig[j].word("NOT") || sig[j].word("EXISTS")) {
                j += 1;
            }
            if j >= n {
                break;
            }
            let mut r = TableRef::default();
            if sig[j].is("(") {
                // subquery: tables inside it are found separately; only the alias is needed here
                j = matching_paren(sig, j) + 1;
            } else if sig[j].is_name() && !(sig[j].kind == Tok::Word && sql::is_keyword(&sig[j].up)) {
                let mut parts = vec![sig[j].name()];
                j += 1;
                while j + 1 < n && sig[j].is(".") && sig[j + 1].is_name() {
                    parts.push(sig[j + 1].name());
                    j += 2;
                }
                if j < n && sig[j].is("(") {
                    if from_like {
                        // a function in FROM: generate_series(…) — its columns are not in the catalog
                        j = matching_paren(sig, j) + 1;
                        parts.clear();
                    } else {
                        // INSERT INTO t (columns), CREATE TABLE t (…): there is no alias
                        if let Some(name) = parts.pop() {
                            refs.push(TableRef { schema: parts.pop(), name, alias: None });
                        }
                        break;
                    }
                }
                if let Some(name) = parts.pop() {
                    r.name = name;
                    r.schema = parts.pop();
                }
            } else {
                break;
            }
            if j < n && sig[j].word("AS") {
                j += 1;
            }
            if j < n && is_alias(&sig[j]) {
                r.alias = Some(sig[j].name());
                j += 1;
                if j < n && sig[j].is("(") {
                    j = matching_paren(sig, j) + 1; // AS t(a, b)
                }
            }
            if (!r.name.is_empty() || r.alias.is_some()) && !refs.contains(&r) {
                refs.push(r);
            }
            if list && j < n && sig[j].is(",") {
                j += 1;
                continue;
            }
            break;
        }
    }
    (refs, ctes)
}

/// The table joined by `JOIN [schema.]table [AS] [alias] ON` before the caret.
fn joined_before_on(before: &[Sig]) -> Option<TableRef> {
    let on = before.len().checked_sub(1)?;
    let join = (on.saturating_sub(6)..on).rev().find(|&k| before[k].word("JOIN"))?;
    let part = &before[join + 1..on];
    let mut parts = Vec::new();
    let mut i = 0;
    while i < part.len() && part[i].is_name() && !(part[i].kind == Tok::Word && sql::is_keyword(&part[i].up)) {
        parts.push(part[i].name());
        i += 1;
        if i + 1 < part.len() && part[i].is(".") {
            i += 1;
        } else {
            break;
        }
    }
    let name = parts.pop()?;
    if i < part.len() && part[i].word("AS") {
        i += 1;
    }
    let alias = (i < part.len() && is_alias(&part[i])).then(|| part[i].name());
    Some(TableRef { schema: parts.pop(), name, alias })
}

/// An alias from the first letters of the name's words (`order_items` → `oi`), not colliding with taken ones.
fn make_alias(table: &str, taken: &[String]) -> String {
    let base: String =
        table.split(['_', ' ', '-']).filter_map(|w| w.chars().next()).flat_map(char::to_lowercase).filter(|c| c.is_alphanumeric()).collect();
    let base = if base.is_empty() || base.chars().next().is_some_and(|c| c.is_ascii_digit()) { "t".to_string() } else { base };
    let free = |a: &str| !taken.iter().any(|t| eq_ic(t, a)) && !sql::is_keyword(&a.to_ascii_uppercase());
    if free(&base) {
        return base;
    }
    (2..).map(|n| format!("{base}{n}")).find(|a| free(a)).unwrap_or(base)
}

/// A link between a table and another by foreign key: column pairs (this table's, the other's).
struct Link {
    schema: String,
    table: String,
    pairs: Vec<(String, String)>,
    name: String,
}

/// Words after which a table name follows.
fn table_word(w: &str) -> bool {
    matches!(w, "FROM" | "JOIN" | "UPDATE" | "INTO" | "TABLE" | "ONLY" | "LATERAL" | "TRUNCATE" | "DESCRIBE")
}

/// Words after which an expression follows.
fn expr_word(w: &str) -> bool {
    matches!(
        w,
        "SELECT"
            | "DISTINCT"
            | "WHERE"
            | "AND"
            | "OR"
            | "NOT"
            | "ON"
            | "BY"
            | "HAVING"
            | "SET"
            | "WHEN"
            | "THEN"
            | "ELSE"
            | "CASE"
            | "RETURNING"
            | "IN"
            | "LIKE"
            | "ILIKE"
            | "BETWEEN"
            | "ALL"
            | "ANY"
            | "SOME"
            | "RETURN"
            | "VALUES"
            | "USING"
            | "LIMIT"
            | "OFFSET"
    )
}

/// Keywords that start a clause: they show where we are (in SELECT, FROM, WHERE…).
fn clause_word(w: &str) -> bool {
    matches!(
        w,
        "SELECT"
            | "FROM"
            | "JOIN"
            | "WHERE"
            | "ON"
            | "USING"
            | "BY"
            | "HAVING"
            | "LIMIT"
            | "OFFSET"
            | "SET"
            | "VALUES"
            | "INTO"
            | "UPDATE"
            | "RETURNING"
            | "UNION"
            | "EXCEPT"
            | "INTERSECT"
            | "WHEN"
            | "THEN"
            | "ELSE"
            | "CASE"
            | "AND"
            | "OR"
            | "TABLE"
            | "WITH"
    )
}

fn is_operator(s: &Sig) -> bool {
    s.kind == Tok::Punct && matches!(s.text, "=" | "<" | ">" | "!" | "+" | "-" | "*" | "/" | "%" | "|" | "^" | "&" | "~" | "(")
}

/// If the `(` at position `k` opens the column list of `INSERT INTO [schema.]table (`, — this table.
fn insert_target(before: &[Sig], k: usize) -> Option<TableRef> {
    let mut parts = Vec::new();
    let mut m = k;
    while m > 0 && before[m - 1].is_name() {
        parts.push(before[m - 1].name());
        m -= 1;
        if m > 1 && before[m - 1].is(".") {
            m -= 1;
        } else {
            break;
        }
    }
    if parts.is_empty() || m == 0 || !before[m - 1].word("INTO") {
        return None;
    }
    let name = parts.remove(0);
    Some(TableRef { schema: parts.first().cloned(), name, alias: None })
}

fn context(before: &[Sig], start: usize) -> Ctx {
    let n = before.len();
    let Some(last) = before.last() else { return Ctx::Start };

    // name after a dot (the dot right next to the word)
    if last.is(".") && last.end == start {
        let mut quals = Vec::new();
        let mut k = n - 1;
        while k > 0 {
            let id = &before[k - 1];
            if !id.is_name() || id.end != before[k].start {
                break;
            }
            quals.push(id.name());
            if k >= 2 && before[k - 2].is(".") && before[k - 2].end == id.start {
                k -= 2;
            } else {
                break;
            }
        }
        quals.reverse();
        return if quals.is_empty() { Ctx::Nothing } else { Ctx::Qualified(quals) };
    }
    // PostgreSQL cast: x::
    if last.is(":") && n >= 2 && before[n - 2].is(":") && before[n - 2].end == last.start {
        return Ctx::Type;
    }

    // the nearest clause at the same parenthesis level, and the opening parenthesis enclosing the caret
    let mut depth = 0;
    let mut clause = String::new();
    let mut container = None;
    for k in (0..n).rev() {
        let s = &before[k];
        if s.is(")") {
            depth += 1;
        } else if s.is("(") {
            if depth == 0 {
                container = Some(k);
                break;
            }
            depth -= 1;
        } else if depth == 0 && s.kind == Tok::Word && clause_word(&s.up) {
            clause = s.up.clone();
            break;
        }
    }
    let in_cast = container.is_some_and(|k| k > 0 && before[k - 1].word("CAST"));

    if last.kind == Tok::Word && (sql::is_keyword(&last.up) || sql::is_type(&last.up)) {
        let w = last.up.as_str();
        return match w {
            "EXISTS" if n >= 2 && before[n - 2].word("IF") => Ctx::Table,
            "DESC" if n == 1 => Ctx::Table,
            _ if table_word(w) => Ctx::Table,
            _ if expr_word(w) => Ctx::Column,
            "AS" if in_cast => Ctx::Type,
            "AS" => Ctx::Nothing,
            _ if sql::is_type(w) && !sql::is_keyword(w) => Ctx::Keyword,
            "NULL" | "TRUE" | "FALSE" | "END" | "ASC" | "DESC" | "CURRENT_DATE" | "CURRENT_TIMESTAMP" => Ctx::AfterExpr(clause),
            _ => Ctx::Keyword,
        };
    }
    if last.is(",") || last.is("(") {
        if let Some(k) = container {
            if let Some(r) = insert_target(before, k) {
                return Ctx::InsertColumns(r);
            }
            return Ctx::Column;
        }
        return if matches!(clause.as_str(), "FROM" | "UPDATE") { Ctx::Table } else { Ctx::Column };
    }
    if is_operator(last) {
        // SELECT * / t.* is not multiplication: FROM or a comma is expected next
        let star = last.is("*") && (n < 2 || before[n - 2].word("SELECT") || before[n - 2].is(",") || before[n - 2].is("."));
        return if star { Ctx::AfterExpr(clause) } else { Ctx::Column };
    }
    if last.is(";") {
        return Ctx::Start;
    }
    Ctx::AfterExpr(clause)
}

/// Words that start a statement.
fn starters(d: Dialect) -> &'static [&'static str] {
    match d {
        Dialect::Postgres => &[
            "SELECT",
            "INSERT INTO",
            "UPDATE",
            "DELETE FROM",
            "WITH",
            "CREATE TABLE",
            "ALTER TABLE",
            "DROP TABLE",
            "TRUNCATE",
            "EXPLAIN",
            "BEGIN",
            "COMMIT",
            "ROLLBACK",
            "SET",
            "SHOW",
            "VACUUM",
            "ANALYZE",
            "GRANT",
            "REFRESH MATERIALIZED VIEW",
        ],
        Dialect::MySql => &[
            "SELECT",
            "INSERT INTO",
            "UPDATE",
            "DELETE FROM",
            "WITH",
            "CREATE TABLE",
            "ALTER TABLE",
            "DROP TABLE",
            "TRUNCATE",
            "EXPLAIN",
            "BEGIN",
            "COMMIT",
            "ROLLBACK",
            "SET",
            "SHOW",
            "USE",
            "DESCRIBE",
            "GRANT",
        ],
        Dialect::Sqlite => &[
            "SELECT",
            "INSERT INTO",
            "UPDATE",
            "DELETE FROM",
            "WITH",
            "CREATE TABLE",
            "ALTER TABLE",
            "DROP TABLE",
            "EXPLAIN",
            "BEGIN",
            "COMMIT",
            "ROLLBACK",
            "PRAGMA",
            "VACUUM",
            "ANALYZE",
        ],
        Dialect::Generic => &["SELECT", "INSERT INTO", "UPDATE", "DELETE FROM", "WITH", "CREATE TABLE", "ALTER TABLE", "DROP TABLE"],
    }
}

/// Which keywords are most likely after an expression in this clause.
fn after_expr(clause: &str, d: Dialect) -> Vec<&'static str> {
    let mut v: Vec<&str> = match clause {
        "SELECT" => vec!["FROM", "AS", "OVER"],
        "FROM" | "JOIN" => vec![
            "WHERE",
            "JOIN",
            "LEFT JOIN",
            "INNER JOIN",
            "RIGHT JOIN",
            "CROSS JOIN",
            "ON",
            "USING",
            "AS",
            "GROUP BY",
            "ORDER BY",
            "LIMIT",
            "UNION",
            "UNION ALL",
        ],
        "UPDATE" => vec!["SET"],
        "INTO" => vec!["VALUES", "SELECT"],
        "WHERE" | "AND" | "OR" | "ON" | "HAVING" | "WHEN" => {
            vec!["AND", "OR", "IS NULL", "IS NOT NULL", "IN", "NOT IN", "LIKE", "BETWEEN", "THEN", "GROUP BY", "ORDER BY", "LIMIT"]
        }
        "BY" => vec!["ASC", "DESC", "LIMIT", "OFFSET", "HAVING"],
        "SET" => vec!["WHERE", "RETURNING"],
        "THEN" | "ELSE" => vec!["WHEN", "ELSE", "END"],
        "CASE" => vec!["WHEN"],
        "LIMIT" => vec!["OFFSET"],
        "VALUES" => vec!["RETURNING"],
        _ => vec![],
    };
    if matches!(clause, "WHERE" | "AND" | "OR" | "ON" | "HAVING" | "WHEN") && d == Dialect::Postgres {
        v.push("ILIKE");
    }
    if clause == "ON" {
        v.extend(["WHERE", "JOIN", "LEFT JOIN", "INNER JOIN"]);
    }
    if clause == "BY" && d != Dialect::MySql {
        v.extend(["NULLS FIRST", "NULLS LAST"]);
    }
    v
}

/// Compound keywords: inserted as a whole.
const COMPOUND: &[&str] = &[
    "GROUP BY",
    "ORDER BY",
    "PARTITION BY",
    "LEFT JOIN",
    "RIGHT JOIN",
    "INNER JOIN",
    "FULL JOIN",
    "CROSS JOIN",
    "INSERT INTO",
    "DELETE FROM",
    "PRIMARY KEY",
    "FOREIGN KEY",
    "IS NULL",
    "IS NOT NULL",
    "NOT NULL",
    "NOT IN",
    "NOT EXISTS",
    "UNION ALL",
    "CREATE TABLE",
    "CREATE INDEX",
    "CREATE VIEW",
    "ALTER TABLE",
    "DROP TABLE",
    "IF EXISTS",
    "IF NOT EXISTS",
    "ON CONFLICT",
    "ON DUPLICATE KEY UPDATE",
    "NULLS FIRST",
    "NULLS LAST",
    "DEFAULT VALUES",
];

/// Whether a keyword exists in the dialect (the lexer's shared list mixes dialects).
fn kw_in_dialect(kw: &str, d: Dialect) -> bool {
    use Dialect::*;
    let only: &[Dialect] = match kw {
        "AUTOINCREMENT" | "PRAGMA" => &[Sqlite],
        "AUTO_INCREMENT" | "ENGINE" | "DUPLICATE" | "DESCRIBE" | "USE" | "ON DUPLICATE KEY UPDATE" => &[MySql],
        "ILIKE" | "SIMILAR" | "MATERIALIZED" | "REFRESH" | "REFRESH MATERIALIZED VIEW" => &[Postgres],
        "CONFLICT" | "ON CONFLICT" | "NOTHING" | "NULLS" | "NULLS FIRST" | "NULLS LAST" | "DEFAULT VALUES" | "VACUUM" => &[Postgres, Sqlite],
        "FULL JOIN" => &[Postgres, Sqlite],
        "SHOW" => &[Postgres, MySql],
        _ => return true,
    };
    d == Generic || only.contains(&d)
}

/// Words after which a table name follows next: suggestions reopen after insertion.
fn chains(kw: &str) -> bool {
    matches!(kw.rsplit(' ').next(), Some("FROM" | "JOIN" | "INTO" | "UPDATE")) || matches!(kw, "ALTER TABLE" | "DROP TABLE" | "TRUNCATE")
}

const FUNCS_COMMON: &[&str] = &[
    "ABS",
    "AVG",
    "CAST",
    "COALESCE",
    "COUNT",
    "DENSE_RANK",
    "FIRST_VALUE",
    "LAG",
    "LAST_VALUE",
    "LEAD",
    "LENGTH",
    "LOWER",
    "LTRIM",
    "MAX",
    "MIN",
    "NTILE",
    "NULLIF",
    "RANK",
    "REPLACE",
    "ROUND",
    "ROW_NUMBER",
    "RTRIM",
    "SUBSTR",
    "SUM",
    "TRIM",
    "UPPER",
];
const FUNCS_PG: &[&str] = &[
    "AGE",
    "ARRAY_AGG",
    "ARRAY_LENGTH",
    "BOOL_AND",
    "BOOL_OR",
    "CEIL",
    "CONCAT",
    "CONCAT_WS",
    "CURRENT_SETTING",
    "CURRVAL",
    "DATE_PART",
    "DATE_TRUNC",
    "EXTRACT",
    "FLOOR",
    "FORMAT",
    "GENERATE_SERIES",
    "GEN_RANDOM_UUID",
    "GREATEST",
    "INITCAP",
    "JSON_AGG",
    "JSON_BUILD_OBJECT",
    "JSONB_AGG",
    "JSONB_BUILD_OBJECT",
    "LEAST",
    "LEFT",
    "LPAD",
    "MD5",
    "MOD",
    "NEXTVAL",
    "NOW",
    "PG_SIZE_PRETTY",
    "PG_TOTAL_RELATION_SIZE",
    "POSITION",
    "POWER",
    "RANDOM",
    "REGEXP_REPLACE",
    "REVERSE",
    "RIGHT",
    "RPAD",
    "SETVAL",
    "SPLIT_PART",
    "SQRT",
    "STRING_AGG",
    "SUBSTRING",
    "TO_CHAR",
    "TO_DATE",
    "TO_TIMESTAMP",
    "UNNEST",
];
const FUNCS_MYSQL: &[&str] = &[
    "CEIL",
    "CHAR_LENGTH",
    "CONCAT",
    "CONCAT_WS",
    "CONVERT",
    "CURDATE",
    "CURTIME",
    "DATABASE",
    "DATE_ADD",
    "DATE_FORMAT",
    "DATE_SUB",
    "DATEDIFF",
    "DAY",
    "FIND_IN_SET",
    "FLOOR",
    "FORMAT",
    "FROM_UNIXTIME",
    "GREATEST",
    "GROUP_CONCAT",
    "HOUR",
    "IF",
    "IFNULL",
    "INSTR",
    "JSON_ARRAY",
    "JSON_ARRAYAGG",
    "JSON_EXTRACT",
    "JSON_OBJECT",
    "JSON_OBJECTAGG",
    "JSON_UNQUOTE",
    "LAST_DAY",
    "LAST_INSERT_ID",
    "LEAST",
    "LEFT",
    "LOCATE",
    "LPAD",
    "MD5",
    "MINUTE",
    "MOD",
    "MONTH",
    "NOW",
    "POWER",
    "RAND",
    "REGEXP_REPLACE",
    "RIGHT",
    "RPAD",
    "SECOND",
    "SHA2",
    "SQRT",
    "STR_TO_DATE",
    "SUBSTRING",
    "SUBSTRING_INDEX",
    "TIMESTAMPDIFF",
    "UNIX_TIMESTAMP",
    "UUID",
    "VERSION",
    "YEAR",
];
const FUNCS_SQLITE: &[&str] = &[
    "CHANGES",
    "CHAR",
    "CONCAT",
    "DATE",
    "DATETIME",
    "FORMAT",
    "GLOB",
    "GROUP_CONCAT",
    "HEX",
    "IFNULL",
    "IIF",
    "INSTR",
    "JSON",
    "JSON_ARRAY",
    "JSON_EXTRACT",
    "JSON_GROUP_ARRAY",
    "JSON_GROUP_OBJECT",
    "JSON_OBJECT",
    "JULIANDAY",
    "LAST_INSERT_ROWID",
    "PRINTF",
    "QUOTE",
    "RANDOM",
    "STRFTIME",
    "TIME",
    "TOTAL",
    "TYPEOF",
    "UNICODE",
    "UNIXEPOCH",
    "ZEROBLOB",
];

const TYPES_PG: &[&str] = &[
    "BIGINT",
    "BIGSERIAL",
    "BOOLEAN",
    "BYTEA",
    "CHAR",
    "CIDR",
    "DATE",
    "DOUBLE PRECISION",
    "INET",
    "INTEGER",
    "INTERVAL",
    "JSON",
    "JSONB",
    "MONEY",
    "NUMERIC",
    "REAL",
    "SERIAL",
    "SMALLINT",
    "TEXT",
    "TIME",
    "TIMESTAMP",
    "TIMESTAMPTZ",
    "UUID",
    "VARCHAR",
    "XML",
];
const TYPES_MYSQL: &[&str] = &[
    "BIGINT",
    "BINARY",
    "BIT",
    "BLOB",
    "BOOLEAN",
    "CHAR",
    "DATE",
    "DATETIME",
    "DECIMAL",
    "DOUBLE",
    "ENUM",
    "FLOAT",
    "INT",
    "JSON",
    "LONGBLOB",
    "LONGTEXT",
    "MEDIUMINT",
    "MEDIUMTEXT",
    "SMALLINT",
    "TEXT",
    "TIME",
    "TIMESTAMP",
    "TINYINT",
    "UNSIGNED",
    "VARBINARY",
    "VARCHAR",
    "YEAR",
];
const TYPES_SQLITE: &[&str] = &["ANY", "BLOB", "INTEGER", "NUMERIC", "REAL", "TEXT"];

/// Case like the typed text: `sel` → `select`, `Sel`/`SEL`/empty → `SELECT`.
fn case_like(prefix: &str, word: &str) -> String {
    let mut letters = prefix.chars().filter(|c| c.is_alphabetic()).peekable();
    if letters.peek().is_some() && letters.all(|c| c.is_lowercase()) { word.to_lowercase() } else { word.to_string() }
}

/// How well it matches: 0 — exact match, 1 — starts with the typed text,
/// 2 — a part of the name starts with the typed text (`id` → `user_id`), 3 — merely contains it.
fn tier(label: &str, prefix: &str) -> Option<u8> {
    if prefix.is_empty() {
        return Some(1);
    }
    let l = label.to_lowercase();
    if l == prefix {
        Some(0)
    } else if l.starts_with(prefix) {
        Some(1)
    } else if l.match_indices(prefix).any(|(i, _)| i > 0 && matches!(l.as_bytes()[i - 1], b'_' | b' ' | b'.')) {
        Some(2)
    } else if prefix.chars().count() >= 2 && l.contains(prefix) {
        Some(3)
    } else {
        None
    }
}

/// Whether a name needs quotes.
fn needs_quotes(d: Dialect, name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else { return true };
    // PostgreSQL folds unquoted names to lower case — upper-case ASCII letters require quotes
    let ok_char = |c: char| {
        c == '_' || c == '$' || c.is_ascii_digit() || !c.is_ascii() || (c.is_ascii_alphabetic() && (d != Dialect::Postgres || c.is_ascii_lowercase()))
    };
    let first_ok = first == '_' || !first.is_ascii() || (first.is_ascii_alphabetic() && ok_char(first));
    !first_ok || !chars.all(ok_char) || is_reserved(&name.to_ascii_uppercase())
}

/// Reserved words: they cannot be used as unquoted names.
fn is_reserved(up: &str) -> bool {
    matches!(
        up,
        "ALL"
            | "AND"
            | "ANY"
            | "AS"
            | "ASC"
            | "BETWEEN"
            | "BY"
            | "CASE"
            | "CAST"
            | "CHECK"
            | "COLUMN"
            | "CONSTRAINT"
            | "CREATE"
            | "CROSS"
            | "DEFAULT"
            | "DELETE"
            | "DESC"
            | "DISTINCT"
            | "DROP"
            | "ELSE"
            | "END"
            | "EXCEPT"
            | "EXISTS"
            | "FALSE"
            | "FETCH"
            | "FOR"
            | "FOREIGN"
            | "FROM"
            | "FULL"
            | "GRANT"
            | "GROUP"
            | "HAVING"
            | "IN"
            | "INNER"
            | "INSERT"
            | "INTERSECT"
            | "INTO"
            | "IS"
            | "JOIN"
            | "KEY"
            | "LEFT"
            | "LIKE"
            | "LIMIT"
            | "NATURAL"
            | "NOT"
            | "NULL"
            | "OFFSET"
            | "ON"
            | "OR"
            | "ORDER"
            | "OUTER"
            | "PRIMARY"
            | "REFERENCES"
            | "RIGHT"
            | "SELECT"
            | "TABLE"
            | "THEN"
            | "TO"
            | "TRUE"
            | "UNION"
            | "UNIQUE"
            | "UPDATE"
            | "USER"
            | "USING"
            | "VALUES"
            | "WHEN"
            | "WHERE"
            | "WITH"
    )
}

fn eq_ic(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// Suggestion builder.
struct Gen<'a> {
    d: Dialect,
    cat: Option<&'a dyn Catalog>,
    /// The typed text in lower case — for comparison
    prefix: String,
    raw_prefix: String,
    /// An opening quote was typed: insert the name quoted
    quoted: bool,
    next_paren: bool,
    next_space: bool,
    items: Vec<Item>,
    needs: Vec<Need>,
    loading: bool,
    login: bool,
}

impl Gen<'_> {
    fn need(&mut self, n: Need) {
        self.loading = true;
        if !self.needs.contains(&n) {
            self.needs.push(n);
        }
    }

    /// No metadata because the connection is not open (`login` — it needs a password).
    fn offline(&mut self, login: bool) {
        if login {
            self.login = true;
        } else {
            self.need(Need::Connect);
        }
    }

    fn ident(&self, name: &str) -> String {
        if self.quoted || needs_quotes(self.d, name) { sql::quote_ident(self.d, name) } else { name.to_string() }
    }

    fn push(&mut self, label: &str, detail: &str, kind: Kind, key: bool, insert: String, prio: u8) {
        let Some(tier) = tier(label, &self.prefix) else { return };
        self.items.push(Item { label: label.to_string(), detail: detail.to_string(), kind, key, insert, back: 0, chain: false, tier, prio });
    }

    fn keyword(&mut self, kw: &str, prio: u8) {
        // inside quotes a name is typed, not a keyword
        if self.quoted || !kw_in_dialect(kw, self.d) {
            return;
        }
        let Some(tier) = tier(kw, &self.prefix) else { return };
        let chain = chains(kw);
        let space = (chain || COMPOUND.contains(&kw) && kw.ends_with(" BY")) && !self.next_space;
        let mut insert = case_like(&self.raw_prefix, kw);
        if space {
            insert.push(' ');
        }
        self.items.push(Item { label: kw.to_string(), detail: String::new(), kind: Kind::Keyword, key: false, insert, back: 0, chain, tier, prio });
    }

    fn keywords(&mut self, prio: u8, list: &[&str]) {
        for kw in list {
            self.keyword(kw, prio);
        }
    }

    fn all_keywords(&mut self, prio: u8) {
        self.keywords(prio, sql::keywords());
        self.keywords(prio, COMPOUND);
    }

    fn functions(&mut self, prio: u8) {
        if self.quoted {
            return;
        }
        let extra = match self.d {
            Dialect::Postgres => FUNCS_PG,
            Dialect::MySql => FUNCS_MYSQL,
            Dialect::Sqlite => FUNCS_SQLITE,
            Dialect::Generic => &[],
        };
        let mut all: Vec<&str> = FUNCS_COMMON.iter().chain(extra).copied().collect();
        all.sort_unstable();
        all.dedup();
        for f in all {
            let Some(tier) = tier(f, &self.prefix) else { continue };
            let name = case_like(&self.raw_prefix, f);
            let (insert, back) = if self.next_paren { (name, 0) } else { (format!("{name}()"), 1) };
            self.items.push(Item {
                label: f.to_string(),
                detail: t!("completion-function"),
                kind: Kind::Function,
                key: false,
                insert,
                back,
                chain: false,
                tier,
                prio,
            });
        }
    }

    fn types(&mut self) {
        let list = match self.d {
            Dialect::Postgres => TYPES_PG,
            Dialect::MySql => TYPES_MYSQL,
            Dialect::Sqlite => TYPES_SQLITE,
            Dialect::Generic => sql::types(),
        };
        for t in list {
            if let Some(tier) = tier(t, &self.prefix) {
                let insert = case_like(&self.raw_prefix, t);
                self.items.push(Item {
                    label: t.to_string(),
                    detail: t!("completion-type"),
                    kind: Kind::Type,
                    key: false,
                    insert,
                    back: 0,
                    chain: false,
                    tier,
                    prio: 0,
                });
            }
        }
    }

    fn schemas(&mut self, prio: u8) {
        let Some(cat) = self.cat else { return };
        match cat.schemas() {
            Meta::Ready(list) => {
                for s in list {
                    let ins = self.ident(s);
                    self.push(s, &t!("completion-schema"), Kind::Schema, false, ins, prio);
                }
            }
            Meta::Missing => self.need(Need::Schemas),
            Meta::Loading => self.loading = true,
            Meta::Offline => self.offline(false),
            Meta::Login => self.offline(true),
            Meta::Unavailable => {}
        }
    }

    fn tables(&mut self, schema: &str, prio: u8) {
        let Some(cat) = self.cat else { return };
        match cat.tables(schema) {
            Meta::Ready(list) => {
                for t in list {
                    let kind = if matches!(t.kind, TableKind::View | TableKind::MatView) { Kind::View } else { Kind::Table };
                    // system tables come last
                    let p = if t.kind == TableKind::System { prio + 1 } else { prio };
                    let ins = self.ident(&t.name);
                    self.push(&t.name, &t.kind.label(), kind, false, ins, p);
                }
            }
            Meta::Missing => self.need(Need::Tables(schema.to_string())),
            Meta::Loading => self.loading = true,
            Meta::Offline => self.offline(false),
            Meta::Login => self.offline(true),
            Meta::Unavailable => {}
        }
    }

    /// The exact schema name (ignoring the case of the typed text).
    fn canon_schema(&mut self, s: &str) -> Option<String> {
        match self.cat?.schemas() {
            Meta::Ready(list) => list.iter().find(|x| **x == s).or_else(|| list.iter().find(|x| eq_ic(x, s))).map(|x| x.to_string()),
            Meta::Missing => {
                self.need(Need::Schemas);
                None
            }
            Meta::Loading => {
                self.loading = true;
                None
            }
            Meta::Offline => {
                self.offline(false);
                None
            }
            Meta::Login => {
                self.offline(true);
                None
            }
            Meta::Unavailable => None,
        }
    }

    /// Finds a table in the catalog: (schema, exact name).
    fn resolve(&mut self, r: &TableRef) -> Option<(String, String)> {
        let cat = self.cat?;
        if r.name.is_empty() {
            return None;
        }
        let find = |list: &[&TableInfo]| -> Option<String> {
            list.iter().find(|t| t.name == r.name).or_else(|| list.iter().find(|t| eq_ic(&t.name, &r.name))).map(|t| t.name.clone())
        };
        let first = match &r.schema {
            Some(s) => self.canon_schema(s)?,
            None => cat.default_schema()?.to_string(),
        };
        match cat.tables(&first) {
            Meta::Ready(list) => {
                if let Some(t) = find(&list) {
                    return Some((first, t));
                }
            }
            Meta::Missing => {
                self.need(Need::Tables(first));
                return None;
            }
            Meta::Loading => {
                self.loading = true;
                return None;
            }
            Meta::Offline => {
                self.offline(false);
                return None;
            }
            Meta::Login => {
                self.offline(true);
                return None;
            }
            Meta::Unavailable => {}
        }
        // no schema in the name: the table may be in another schema from search_path — check the already loaded ones
        if r.schema.is_none()
            && let Meta::Ready(schemas) = cat.schemas()
        {
            for s in schemas {
                if let Meta::Ready(list) = cat.tables(s)
                    && let Some(t) = find(&list)
                {
                    return Some((s.to_string(), t));
                }
            }
        }
        None
    }

    /// A table's columns. `qual` qualifies the column name on insertion (if it appears in several tables).
    fn columns(&mut self, schema: &str, table: &str, qual: Option<(&str, &str)>, prio: u8) {
        let Some(cat) = self.cat else { return };
        match cat.columns(schema, table) {
            Meta::Ready(cols) => {
                for c in cols {
                    let mut detail = c.data_type.to_lowercase();
                    let mut insert = self.ident(&c.name);
                    if let Some((q, shown)) = qual {
                        detail = format!("{detail} · {shown}");
                        if !q.is_empty() {
                            insert = format!("{}.{insert}", self.ident(q));
                        }
                    }
                    self.push(&c.name, &detail, Kind::Column, c.primary_key, insert, prio);
                }
            }
            Meta::Missing => self.need(Need::Columns(schema.to_string(), table.to_string())),
            Meta::Loading => self.loading = true,
            Meta::Offline => self.offline(false),
            Meta::Login => self.offline(true),
            Meta::Unavailable => {}
        }
    }

    /// Columns of all statement tables. If a column name appears in several, insert it with an alias.
    fn columns_in_scope(&mut self, refs: &[TableRef], ctes: &[String], prio: u8) {
        let mut resolved: Vec<(&TableRef, String, String)> = Vec::new();
        for r in refs {
            if r.schema.is_none() && ctes.iter().any(|c| eq_ic(c, &r.name)) {
                continue;
            }
            if let Some((s, t)) = self.resolve(r) {
                resolved.push((r, s, t));
            }
        }
        let Some(cat) = self.cat else { return };
        let several = resolved.len() > 1;
        let mut count: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        if several {
            for (_, s, t) in &resolved {
                if let Meta::Ready(cols) = cat.columns(s, t) {
                    for c in cols {
                        *count.entry(c.name.to_lowercase()).or_default() += 1;
                    }
                }
            }
        }
        for (r, s, t) in &resolved {
            if several {
                // qualify only ambiguous ones: a separate pass over this table's columns
                if let Meta::Ready(cols) = cat.columns(s, t) {
                    for c in cols {
                        let ambiguous = count.get(&c.name.to_lowercase()).copied().unwrap_or(0) > 1;
                        let mut insert = self.ident(&c.name);
                        if ambiguous {
                            insert = format!("{}.{insert}", self.ident(r.qualifier()));
                        }
                        let detail = format!("{} · {}", c.data_type.to_lowercase(), r.qualifier());
                        self.push(&c.name, &detail, Kind::Column, c.primary_key, insert, prio);
                    }
                    continue;
                }
                self.columns(s, t, Some(("", r.qualifier())), prio);
            } else {
                self.columns(s, t, None, prio);
            }
        }
    }

    /// Links of a table to others by foreign keys — in both directions.
    fn links(&mut self, schema: &str, table: &str) -> Vec<Link> {
        let Some(cat) = self.cat else { return Vec::new() };
        let zip = |a: &[String], b: &[String]| a.iter().cloned().zip(b.iter().cloned()).collect::<Vec<_>>();
        match cat.foreign_keys(schema, table) {
            Meta::Ready(list) => {
                let mut out = Vec::new();
                for fk in list {
                    if eq_ic(&fk.schema, schema) && eq_ic(&fk.table, table) {
                        out.push(Link {
                            schema: fk.ref_schema.clone(),
                            table: fk.ref_table.clone(),
                            pairs: zip(&fk.columns, &fk.ref_columns),
                            name: fk.name.clone(),
                        });
                    }
                    if eq_ic(&fk.ref_schema, schema) && eq_ic(&fk.ref_table, table) {
                        out.push(Link {
                            schema: fk.schema.clone(),
                            table: fk.table.clone(),
                            pairs: zip(&fk.ref_columns, &fk.columns),
                            name: fk.name.clone(),
                        });
                    }
                }
                out
            }
            Meta::Missing => {
                self.need(Need::ForeignKeys(schema.to_string(), table.to_string()));
                Vec::new()
            }
            Meta::Loading => {
                self.loading = true;
                Vec::new()
            }
            Meta::Offline => {
                self.offline(false);
                Vec::new()
            }
            Meta::Login => {
                self.offline(true);
                Vec::new()
            }
            Meta::Unavailable => Vec::new(),
        }
    }

    /// Statement tables that were found in the catalog (excluding CTEs).
    fn resolved<'r>(&mut self, refs: &'r [TableRef], ctes: &[String]) -> Vec<(&'r TableRef, String, String)> {
        let mut out = Vec::new();
        for r in refs {
            if r.schema.is_none() && ctes.iter().any(|c| eq_ic(c, &r.name)) {
                continue;
            }
            if let Some((s, t)) = self.resolve(r) {
                out.push((r, s, t));
            }
        }
        out
    }

    /// After JOIN: tables linked by a foreign key to those already mentioned — with the ON condition right away.
    fn join_tables(&mut self, refs: &[TableRef], ctes: &[String], prio: u8) {
        let resolved = self.resolved(refs, ctes);
        let default = self.cat.and_then(|c| c.default_schema()).map(str::to_string);
        // aliases — if every statement table already has one
        let aliases = !refs.is_empty() && refs.iter().all(|r| r.alias.is_some());
        let taken: Vec<String> = refs.iter().map(|r| r.qualifier().to_string()).collect();
        for (r, s, t) in resolved {
            for l in self.links(&s, &t) {
                let name = if default.as_deref() == Some(l.schema.as_str()) {
                    self.ident(&l.table)
                } else {
                    format!("{}.{}", self.ident(&l.schema), self.ident(&l.table))
                };
                // the same table again (a self-reference) without an alias would be ambiguous
                let alias = (aliases || eq_ic(&l.table, r.qualifier())).then(|| make_alias(&l.table, &taken));
                let q = alias.clone().unwrap_or_else(|| l.table.clone());
                let cond: Vec<String> = l
                    .pairs
                    .iter()
                    .map(|(mine, theirs)| format!("{}.{} = {}.{}", self.ident(&q), self.ident(theirs), self.ident(r.qualifier()), self.ident(mine)))
                    .collect();
                let text = match &alias {
                    Some(a) => format!("{name} {a} ON {}", cond.join(" AND ")),
                    None => format!("{name} ON {}", cond.join(" AND ")),
                };
                self.push(&text, &l.name, Kind::Join, false, text.clone(), prio);
            }
        }
    }

    /// After `JOIN table ON`: foreign-key conditions between it and the statement's other tables.
    fn join_conditions(&mut self, joined: &TableRef, refs: &[TableRef], ctes: &[String], prio: u8) {
        let Some((js, jt)) = self.resolve(joined) else { return };
        let others: Vec<(&TableRef, String, String)> = self.resolved(refs, ctes).into_iter().filter(|(r, _, _)| *r != joined).collect();
        for l in self.links(&js, &jt) {
            for (r, s, t) in &others {
                if !(eq_ic(&l.schema, s) && eq_ic(&l.table, t)) {
                    continue;
                }
                let cond: Vec<String> = l
                    .pairs
                    .iter()
                    .map(|(mine, theirs)| {
                        format!("{}.{} = {}.{}", self.ident(joined.qualifier()), self.ident(mine), self.ident(r.qualifier()), self.ident(theirs))
                    })
                    .collect();
                let text = cond.join(" AND ");
                self.push(&text, &l.name, Kind::Join, false, text.clone(), prio);
            }
        }
    }

    /// Name after a dot.
    fn qualified(&mut self, quals: &[String], refs: &[TableRef], ctes: &[String]) {
        if quals.len() >= 2 {
            let (s, t) = (&quals[quals.len() - 2], &quals[quals.len() - 1]);
            let r = TableRef { schema: Some(s.clone()), name: t.clone(), alias: None };
            if let Some((schema, table)) = self.resolve(&r) {
                self.columns(&schema, &table, None, 0);
            }
            return;
        }
        let q = &quals[0];
        // an alias or a table from the statement
        let r = refs
            .iter()
            .find(|r| r.alias.as_deref().is_some_and(|a| eq_ic(a, q)))
            .or_else(|| refs.iter().find(|r| r.alias.is_none() && eq_ic(&r.name, q)))
            .cloned();
        if let Some(r) = r {
            if r.schema.is_none() && ctes.iter().any(|c| eq_ic(c, &r.name)) {
                return;
            }
            if let Some((schema, table)) = self.resolve(&r) {
                self.columns(&schema, &table, None, 0);
                return;
            }
            // not found: `FROM audit.|` is a schema being typed right now
        }
        // a schema
        if let Some(cat) = self.cat
            && let Meta::Ready(list) = cat.schemas()
            && let Some(s) = list.iter().find(|x| eq_ic(x, q))
        {
            let s = s.to_string();
            self.tables(&s, 0);
            return;
        }
        // a default-schema table not yet mentioned in FROM
        let r = TableRef { schema: None, name: q.clone(), alias: None };
        if let Some((schema, table)) = self.resolve(&r) {
            self.columns(&schema, &table, None, 0);
        } else if let Some(cat) = self.cat
            && let Meta::Missing = cat.schemas()
        {
            self.need(Need::Schemas);
        }
    }
}

// ---- go to object (Ctrl+B), object hint (Ctrl+Q), expand `*` (Alt+Enter), unknown names ----

/// A database object.
#[derive(Clone, Debug, PartialEq)]
pub enum Object {
    Table { schema: String, name: String, kind: TableKind },
    Column { schema: String, table: String, column: String },
}

/// The name under the caret: where it is in the text and what it is, if found in the catalog.
pub struct ObjectAt {
    pub range: Range<usize>,
    pub object: Option<Object>,
    /// What was missing to find it (load it and ask again)
    pub needs: Vec<Need>,
    pub loading: bool,
}

impl<'a> Gen<'a> {
    /// A builder without typed text — for looking up tables and columns in the catalog.
    fn bare(d: Dialect, cat: &'a dyn Catalog) -> Self {
        Gen {
            d,
            cat: Some(cat),
            prefix: String::new(),
            raw_prefix: String::new(),
            quoted: false,
            next_paren: false,
            next_space: false,
            items: Vec::new(),
            needs: Vec::new(),
            loading: false,
            login: false,
        }
    }

    /// Column `col` of a statement table (the exact catalog name).
    fn column_of(&mut self, r: &TableRef, col: &str) -> Option<Object> {
        let cat = self.cat?;
        let (s, t) = self.resolve(r)?;
        match cat.columns(&s, &t) {
            Meta::Ready(cols) => {
                let c = cols.iter().find(|c| c.name == col).or_else(|| cols.iter().find(|c| eq_ic(&c.name, col)))?;
                Some(Object::Column { schema: s, table: t, column: c.name.clone() })
            }
            Meta::Missing => {
                self.need(Need::Columns(s, t));
                None
            }
            Meta::Loading => {
                self.loading = true;
                None
            }
            _ => None,
        }
    }

    fn table_of(&mut self, r: &TableRef) -> Option<Object> {
        let cat = self.cat?;
        let (schema, name) = self.resolve(r)?;
        let kind = match cat.tables(&schema) {
            Meta::Ready(list) => list.iter().find(|t| t.name == name).map_or(TableKind::Table, |t| t.kind),
            _ => TableKind::Table,
        };
        Some(Object::Table { schema, name, kind })
    }
}

/// Significant tokens of the statement containing position `pos`.
fn statement_sig<'a>(text: &'a str, toks: &[sql::Token], d: Dialect, pos: usize) -> Vec<Sig<'a>> {
    let (s0, s1) = statement_bounds(text, toks, d, pos);
    toks.iter().filter(|t| t.start >= s0 && t.end <= s1).filter_map(|t| sig_of(text, t)).collect()
}

fn sig_of<'a>(text: &'a str, t: &sql::Token) -> Option<Sig<'a>> {
    if matches!(t.kind, Tok::Space | Tok::LineComment | Tok::BlockComment) {
        return None;
    }
    let s = &text[t.start..t.end];
    Some(Sig { kind: t.kind, start: t.start, end: t.end, text: s, up: if t.kind == Tok::Word { s.to_ascii_uppercase() } else { String::new() } })
}

/// A statement alias or table with this name.
fn find_ref<'r>(refs: &'r [TableRef], q: &str) -> Option<&'r TableRef> {
    refs.iter()
        .find(|r| r.alias.as_deref().is_some_and(|a| eq_ic(a, q)))
        .or_else(|| refs.iter().find(|r| r.alias.is_none() && eq_ic(&r.name, q)))
        .or_else(|| refs.iter().find(|r| !r.name.is_empty() && eq_ic(&r.name, q)))
}

/// What the name under the caret is (byte `pos`): a table, an alias (its table), or a column.
pub fn object_at(text: &str, pos: usize, d: Dialect, cat: &dyn Catalog) -> Option<ObjectAt> {
    let toks = sql::tokenize(text, d);
    let glued_dot = |a: usize, b: usize| a < b && b < toks.len() && toks[b].start == toks[a].end;
    let is_dot = |k: usize| toks[k].kind == Tok::Punct && &text[toks[k].start..toks[k].end] == ".";
    let is_name = |k: usize| {
        let t = &toks[k];
        let dotted = (k > 0 && is_dot(k - 1) && toks[k - 1].end == t.start) || (k + 1 < toks.len() && is_dot(k + 1) && toks[k + 1].start == t.end);
        t.kind == Tok::QuotedIdent || (t.kind == Tok::Word && (dotted || !sql::is_keyword(&text[t.start..t.end].to_ascii_uppercase())))
    };
    let idx = (0..toks.len()).find(|&k| toks[k].start <= pos && pos <= toks[k].end && is_name(k))?;
    let mut first = idx;
    while first >= 2 && is_dot(first - 1) && glued_dot(first - 1, first) && is_name(first - 2) && glued_dot(first - 2, first - 1) {
        first -= 2;
    }
    let mut last = idx;
    while last + 2 < toks.len() && is_dot(last + 1) && glued_dot(last, last + 1) && is_name(last + 2) && glued_dot(last + 1, last + 2) {
        last += 2;
    }
    let name = |k: usize| {
        let s = &text[toks[k].start..toks[k].end];
        if toks[k].kind == Tok::QuotedIdent { unquote(s) } else { s.to_string() }
    };
    let parts: Vec<String> = (first..=last).step_by(2).map(name).collect();
    let at = (idx - first) / 2;
    let sig = statement_sig(text, &toks, d, pos);
    let (refs, ctes) = scope(&sig);
    let is_cte = |r: &TableRef| r.name.is_empty() || (r.schema.is_none() && ctes.iter().any(|c| eq_ic(c, &r.name)));
    let mut g = Gen::bare(d, cat);
    let n = parts.len();
    let object = match (n, at) {
        (1, _) => {
            let p = &parts[0];
            match find_ref(&refs, p).filter(|r| !is_cte(r)).cloned() {
                Some(r) => g.table_of(&r),
                None => {
                    let mut found = None;
                    for r in refs.iter().filter(|r| !is_cte(r)) {
                        found = g.column_of(r, p);
                        if found.is_some() {
                            break;
                        }
                    }
                    found.or_else(|| g.table_of(&TableRef { schema: None, name: p.clone(), alias: None }))
                }
            }
        }
        (2, 0) => find_ref(&refs, &parts[0]).filter(|r| !is_cte(r)).cloned().and_then(|r| g.table_of(&r)),
        (2, _) => match find_ref(&refs, &parts[0]).cloned() {
            Some(r) if is_cte(&r) => None,
            Some(r)
                if r.schema.is_some() || g.table_of(&TableRef { schema: Some(parts[0].clone()), name: parts[1].clone(), alias: None }).is_none() =>
            {
                g.column_of(&r, &parts[1])
            }
            _ => g.table_of(&TableRef { schema: Some(parts[0].clone()), name: parts[1].clone(), alias: None }),
        },
        _ if at + 2 == n => g.table_of(&TableRef { schema: Some(parts[n - 3].clone()), name: parts[n - 2].clone(), alias: None }),
        _ if at + 1 == n => {
            let r = TableRef { schema: Some(parts[n - 3].clone()), name: parts[n - 2].clone(), alias: None };
            g.column_of(&r, &parts[n - 1])
        }
        _ => None,
    };
    Some(ObjectAt { range: toks[idx].start..toks[idx].end, object, needs: g.needs, loading: g.loading })
}

/// Tokens at the same parenthesis level as token `at` (nested parentheses are only `(` and `)`).
fn level_sig<'a>(sig: &[Sig<'a>], at: usize) -> Vec<Sig<'a>> {
    let mut depth = 0;
    let mut open = None;
    for k in (0..at).rev() {
        if sig[k].is(")") {
            depth += 1;
        } else if sig[k].is("(") {
            if depth == 0 {
                open = Some(k);
                break;
            }
            depth -= 1;
        }
    }
    let (a, b) = match open {
        Some(o) => (o + 1, matching_paren(sig, o)),
        None => (0, sig.len()),
    };
    let mut out = Vec::new();
    let mut depth = 0;
    for s in sig.get(a..b.max(a)).unwrap_or(&[]) {
        if s.is("(") {
            if depth == 0 {
                out.push(s.clone());
            }
            depth += 1;
        } else if s.is(")") {
            depth -= 1;
            if depth == 0 {
                out.push(s.clone());
            }
        } else if depth == 0 {
            out.push(s.clone());
        }
    }
    out
}

/// What came of the `*` under the caret.
#[derive(Debug, PartialEq)]
pub enum Star {
    /// Replace the range with a column list
    Ready { range: Range<usize>, insert: String },
    /// Columns not loaded yet
    Loading(Vec<Need>),
    /// Cannot expand — why
    Fail(String),
}

/// Alt+Enter on `*` (or `t.*`) in a SELECT list: the column list of the statement's tables. `None` — the caret is not on such a star.
pub fn expand_star(text: &str, pos: usize, d: Dialect, cat: &dyn Catalog) -> Option<Star> {
    let toks = sql::tokenize(text, d);
    let star = toks.iter().find(|t| t.kind == Tok::Punct && &text[t.start..t.end] == "*" && t.start <= pos && pos <= t.end)?;
    let sig = statement_sig(text, &toks, d, pos);
    let si = sig.iter().position(|s| s.start == star.start)?;
    let qual = (si >= 2 && sig[si - 1].is(".") && sig[si - 1].end == sig[si].start && sig[si - 2].is_name() && sig[si - 2].end == sig[si - 1].start)
        .then(|| sig[si - 2].name());
    if qual.is_none() {
        let prev = si.checked_sub(1).map(|j| &sig[j]);
        // count(*) and multiplication are not a column list
        if !prev.is_some_and(|p| p.word("SELECT") || p.word("DISTINCT") || p.word("ALL") || p.is(",")) {
            return None;
        }
    }
    let level = level_sig(&sig, si);
    let (refs, ctes) = scope(&level);
    let refs: Vec<TableRef> = match &qual {
        Some(q) => find_ref(&refs, q).cloned().into_iter().collect(),
        None => refs,
    };
    if refs.is_empty() {
        return Some(Star::Fail(t!("star-no-tables")));
    }
    let mut g = Gen::bare(d, cat);
    let several = refs.len() > 1 || qual.is_some();
    let mut parts = Vec::new();
    for r in &refs {
        if r.name.is_empty() || (r.schema.is_none() && ctes.iter().any(|c| eq_ic(c, &r.name))) {
            return Some(Star::Fail(t!("star-subquery", name = r.qualifier().to_string())));
        }
        let Some((s, t)) = g.resolve(r) else {
            if g.loading || g.login || !g.needs.is_empty() {
                continue;
            }
            return Some(Star::Fail(t!("star-unknown-table", name = r.name.clone())));
        };
        match cat.columns(&s, &t) {
            Meta::Ready(cols) => {
                let q = g.ident(r.qualifier());
                for c in cols {
                    let id = g.ident(&c.name);
                    parts.push(if several { format!("{q}.{id}") } else { id });
                }
            }
            Meta::Missing => g.need(Need::Columns(s, t)),
            Meta::Loading => g.loading = true,
            Meta::Offline => g.offline(false),
            Meta::Login => g.offline(true),
            Meta::Unavailable => return Some(Star::Fail(t!("star-unknown-table", name = t))),
        }
    }
    if g.login {
        return Some(Star::Fail(t!("completion-connect")));
    }
    if g.loading || !g.needs.is_empty() {
        return Some(Star::Loading(g.needs));
    }
    let range = if qual.is_some() { sig[si - 2].start..sig[si].end } else { sig[si].start..sig[si].end };
    Some(Star::Ready { range, insert: parts.join(", ") })
}

/// What is wrong with a name in the statement.
#[derive(Clone, Debug, PartialEq)]
pub enum Unknown {
    Schema(String),
    Table(String),
    Column { column: String, table: String },
}

/// The underlined place in the text.
#[derive(Clone, Debug, PartialEq)]
pub struct Diag {
    pub range: Range<usize>,
    pub problem: Unknown,
}

/// A table mentioned in the statement: name, schema, alias, and place in the text.
#[derive(Clone, Debug, PartialEq)]
pub struct Mention {
    pub schema: Option<String>,
    pub name: String,
    pub alias: Option<String>,
    pub range: Range<usize>,
}

/// Statement tables from FROM / JOIN / UPDATE / INSERT INTO (the query plan matches aliases against them).
pub fn table_mentions(text: &str, d: Dialect) -> Vec<Mention> {
    let toks = sql::tokenize(text, d);
    let sig: Vec<Sig> = toks.iter().filter_map(|t| sig_of(text, t)).collect();
    placed_refs(&sig).into_iter().map(|r| Mention { schema: r.schema.map(|s| s.0), name: r.name, alias: r.alias, range: r.range }).collect()
}

/// A table from FROM / JOIN / UPDATE / INSERT INTO with its place in the text.
struct PlacedRef {
    schema: Option<(String, Range<usize>, bool)>,
    name: String,
    range: Range<usize>,
    quoted: bool,
    alias: Option<String>,
}

/// Statement tables with their places in the text. Only where they are definitely tables: FROM and JOIN at statement level
/// (not `extract(year FROM x)`), UPDATE at the start, INTO after INSERT / REPLACE.
fn placed_refs(sig: &[Sig]) -> Vec<PlacedRef> {
    let n = sig.len();
    let mut out = Vec::new();
    let mut parens: Vec<bool> = Vec::new(); // parentheses: a subquery?
    let first = sig.first().map(|s| s.up.as_str()).unwrap_or("");
    let mut i = 0;
    while i < n {
        let s = &sig[i];
        if s.is("(") {
            parens.push(sig.get(i + 1).is_some_and(|x| x.word("SELECT") || x.word("WITH")));
            i += 1;
            continue;
        }
        if s.is(")") {
            parens.pop();
            i += 1;
            continue;
        }
        let query_level = parens.last().is_none_or(|q| *q);
        let prev = i.checked_sub(1).map(|j| sig[j].up.as_str()).unwrap_or("");
        let start = query_level
            && s.kind == Tok::Word
            && match s.up.as_str() {
                "FROM" | "JOIN" => true,
                "UPDATE" => i == 0 || (first == "WITH" && !matches!(prev, "KEY" | "DO" | "FOR" | "ON")),
                "INTO" => matches!(prev, "INSERT" | "REPLACE" | "IGNORE"),
                _ => false,
            };
        if !start {
            i += 1;
            continue;
        }
        let list = s.word("FROM");
        let mut j = i + 1;
        loop {
            while j < n && (sig[j].word("ONLY") || sig[j].word("LATERAL")) {
                j += 1;
            }
            if j >= n {
                break;
            }
            let mut alias_ok = true;
            if sig[j].is("(") {
                j = matching_paren(sig, j) + 1;
            } else if sig[j].is_name() && !(sig[j].kind == Tok::Word && sql::is_keyword(&sig[j].up)) {
                let mut parts = vec![j];
                j += 1;
                while j + 1 < n && sig[j].is(".") && sig[j + 1].is_name() {
                    parts.push(j + 1);
                    j += 2;
                }
                if j < n && sig[j].is("(") {
                    // a function in FROM, INSERT INTO t (columns)
                    let into = s.word("INTO");
                    j = matching_paren(sig, j) + 1;
                    if !into {
                        parts.clear();
                    }
                    alias_ok = !into;
                }
                if (1..=2).contains(&parts.len()) {
                    let last = &sig[parts[parts.len() - 1]];
                    let schema = (parts.len() == 2).then(|| {
                        let sc = &sig[parts[0]];
                        (sc.name(), sc.start..sc.end, sc.kind == Tok::QuotedIdent)
                    });
                    out.push(PlacedRef {
                        schema,
                        name: last.name(),
                        range: last.start..last.end,
                        quoted: last.kind == Tok::QuotedIdent,
                        alias: None,
                    });
                }
            } else {
                break;
            }
            if alias_ok {
                if j < n && sig[j].word("AS") {
                    j += 1;
                }
                if j < n && is_alias(&sig[j]) {
                    if let Some(last) = out.last_mut().filter(|r| r.alias.is_none() && r.range.end <= sig[j].start) {
                        last.alias = Some(sig[j].name());
                    }
                    j += 1;
                    if j < n && sig[j].is("(") {
                        j = matching_paren(sig, j) + 1;
                    }
                }
            }
            if list && j < n && sig[j].is(",") {
                j += 1;
                continue;
            }
            break;
        }
        i = j.max(i + 1);
    }
    out
}

/// Tables and views created by the script itself (CREATE TABLE / VIEW): they are not in the catalog yet.
fn created_names(text: &str, toks: &[sql::Token]) -> Vec<String> {
    let sig: Vec<Sig> = toks.iter().filter_map(|t| sig_of(text, t)).collect();
    let mut out = Vec::new();
    for (i, s) in sig.iter().enumerate() {
        if !s.word("CREATE") {
            continue;
        }
        let mut j = i + 1;
        while j < sig.len()
            && matches!(sig[j].up.as_str(), "OR" | "REPLACE" | "TEMP" | "TEMPORARY" | "UNLOGGED" | "GLOBAL" | "LOCAL" | "MATERIALIZED")
        {
            j += 1;
        }
        if !(j < sig.len() && (sig[j].word("TABLE") || sig[j].word("VIEW"))) {
            continue;
        }
        j += 1;
        while j < sig.len() && matches!(sig[j].up.as_str(), "IF" | "NOT" | "EXISTS") {
            j += 1;
        }
        while j + 2 < sig.len() && sig[j].is_name() && sig[j + 1].is(".") {
            j += 2;
        }
        if let Some(n) = sig.get(j).filter(|n| n.is_name()) {
            out.push(n.name().to_lowercase());
        }
    }
    out
}

/// System schemas that are not in the navigator list.
fn system_schema(d: Dialect, s: &str) -> bool {
    let l = s.to_lowercase();
    match d {
        Dialect::Postgres => l.starts_with("pg_") || l == "information_schema",
        Dialect::MySql => matches!(l.as_str(), "information_schema" | "performance_schema" | "mysql" | "sys"),
        Dialect::Sqlite => matches!(l.as_str(), "temp" | "main"),
        Dialect::Generic => true,
    }
}

/// System tables without a schema in the name (always visible, but not in the navigator).
fn system_table(d: Dialect, name: &str) -> bool {
    let l = name.to_lowercase();
    match d {
        Dialect::Postgres => l.starts_with("pg_"),
        Dialect::Sqlite => l.starts_with("sqlite_") || l.starts_with("pragma_"),
        Dialect::MySql => l == "dual",
        Dialect::Generic => true,
    }
}

/// Names missing from the catalog: schemas, tables, and dotted columns (`u.name`).
/// Only flag what the catalog is sure about: the schema's tables are loaded and the name is not among them.
/// Also returns what should be loaded (the connection is not opened for this).
pub fn diagnostics(text: &str, d: Dialect, cat: &dyn Catalog) -> (Vec<Diag>, Vec<Need>) {
    let toks = sql::tokenize(text, d);
    let created = created_names(text, &toks);
    let mut g = Gen::bare(d, cat);
    let mut out = Vec::new();
    // PostgreSQL: quoted names are case-sensitive; the rest are not
    let same = |cand: &str, want: &str, quoted: bool| if quoted && d == Dialect::Postgres { cand == want } else { eq_ic(cand, want) };
    for st in sql::split(text, d) {
        let sig: Vec<Sig> = toks.iter().filter(|t| t.start >= st.start && t.end <= st.end).filter_map(|t| sig_of(text, t)).collect();
        if !sig.first().is_some_and(|f| matches!(f.up.as_str(), "SELECT" | "WITH" | "INSERT" | "UPDATE" | "DELETE" | "REPLACE")) {
            continue;
        }
        let (_, ctes) = scope(&sig);
        let refs = placed_refs(&sig);
        for r in &refs {
            if r.schema.is_none() && (ctes.iter().any(|c| eq_ic(c, &r.name)) || created.contains(&r.name.to_lowercase()) || system_table(d, &r.name))
            {
                continue;
            }
            let schema = match &r.schema {
                Some((s, range, quoted)) => match cat.schemas() {
                    Meta::Ready(list) => match list.iter().find(|x| same(x, s, *quoted)) {
                        Some(x) => x.to_string(),
                        None => {
                            if !system_schema(d, s) {
                                out.push(Diag { range: range.clone(), problem: Unknown::Schema(s.clone()) });
                            }
                            continue;
                        }
                    },
                    Meta::Missing => {
                        g.need(Need::Schemas);
                        continue;
                    }
                    _ => continue,
                },
                None => match cat.default_schema() {
                    Some(ds) => ds.to_string(),
                    None => continue,
                },
            };
            match cat.tables(&schema) {
                Meta::Ready(list) => {
                    if list.iter().any(|t| same(&t.name, &r.name, r.quoted)) {
                        continue;
                    }
                    // no schema: the table may be in another schema from search_path — check the loaded ones
                    if r.schema.is_none()
                        && let Meta::Ready(all) = cat.schemas()
                    {
                        if all.iter().any(|s| matches!(cat.tables(s), Meta::Ready(l) if l.iter().any(|t| same(&t.name, &r.name, r.quoted)))) {
                            continue;
                        }
                        // PostgreSQL: do not flag while tables of all schemas are not loaded — load them
                        if d == Dialect::Postgres {
                            let mut pending = false;
                            for s in &all {
                                match cat.tables(s) {
                                    Meta::Missing => {
                                        g.need(Need::Tables(s.to_string()));
                                        pending = true;
                                    }
                                    Meta::Loading => pending = true,
                                    _ => {}
                                }
                            }
                            if pending {
                                continue;
                            }
                        }
                    }
                    // PostgreSQL partitions and sequences do not appear in the navigator: orders_2024 belongs to orders, orders_id_seq
                    let lower = r.name.to_lowercase();
                    if d == Dialect::Postgres && list.iter().any(|t| lower.starts_with(&format!("{}_", t.name.to_lowercase()))) {
                        continue;
                    }
                    let shown = match &r.schema {
                        Some((s, _, _)) => format!("{s}.{}", r.name),
                        None => r.name.clone(),
                    };
                    out.push(Diag { range: r.range.clone(), problem: Unknown::Table(shown) });
                }
                Meta::Missing => g.need(Need::Tables(schema)),
                _ => {}
            }
        }
        // dotted columns: alias.column
        for k in 2..sig.len() {
            let (x, dot, y) = (&sig[k - 2], &sig[k - 1], &sig[k]);
            if !(x.is_name() && dot.is(".") && y.is_name() && x.end == dot.start && dot.end == y.start) {
                continue;
            }
            let before_dot = k >= 3 && sig[k - 3].is(".") && sig[k - 3].end == x.start;
            let after = sig.get(k + 1).is_some_and(|z| (z.is(".") || z.is("(")) && z.start == y.end);
            if before_dot || after {
                continue;
            }
            let q = x.name();
            let matching: Vec<&PlacedRef> = refs.iter().filter(|r| r.alias.as_deref().map_or(eq_ic(&r.name, &q), |a| eq_ic(a, &q))).collect();
            let [r] = matching.as_slice() else { continue };
            if r.schema.is_none() && ctes.iter().any(|c| eq_ic(c, &r.name)) {
                continue;
            }
            let tr = TableRef { schema: r.schema.as_ref().map(|s| s.0.clone()), name: r.name.clone(), alias: None };
            let before = (g.needs.len(), g.loading);
            let Some((s, t)) = g.resolve(&tr) else { continue };
            if (g.needs.len(), g.loading) != before {
                continue;
            }
            match cat.columns(&s, &t) {
                Meta::Ready(cols) => {
                    let col = y.name();
                    let quoted = y.kind == Tok::QuotedIdent;
                    if !cols.iter().any(|c| same(&c.name, &col, quoted)) {
                        out.push(Diag { range: y.start..y.end, problem: Unknown::Column { column: col, table: t } });
                    }
                }
                Meta::Missing => g.need(Need::Columns(s, t)),
                _ => {}
            }
        }
    }
    let needs = g.needs.into_iter().filter(|n| *n != Need::Connect).collect();
    (out, needs)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A table and its columns; `None` — "not loaded yet".
    type TestTable = (TableInfo, Option<Vec<ColumnInfo>>);

    /// In-memory catalog: schema → tables → columns.
    struct Cat {
        default: Option<String>,
        schemas: Vec<(String, Vec<TestTable>)>,
        /// All foreign keys; `None` — "not loaded yet"
        fks: Option<Vec<ForeignKey>>,
    }

    fn fk(name: &str, table: &str, cols: &[&str], ref_table: &str, ref_cols: &[&str]) -> ForeignKey {
        let v = |c: &[&str]| c.iter().map(|s| s.to_string()).collect();
        ForeignKey {
            name: name.into(),
            schema: "public".into(),
            table: table.into(),
            columns: v(cols),
            ref_schema: "public".into(),
            ref_table: ref_table.into(),
            ref_columns: v(ref_cols),
        }
    }

    fn col(name: &str, ty: &str) -> ColumnInfo {
        ColumnInfo {
            name: name.into(),
            data_type: ty.into(),
            nullable: true,
            default: None,
            primary_key: name == "id",
            enum_values: vec![],
            generated: Default::default(),
        }
    }

    fn table(name: &str, cols: &[(&str, &str)]) -> TestTable {
        (TableInfo { name: name.into(), kind: TableKind::Table }, Some(cols.iter().map(|(n, t)| col(n, t)).collect()))
    }

    fn demo() -> Cat {
        Cat {
            default: Some("public".into()),
            schemas: vec![
                (
                    "public".into(),
                    vec![
                        table("users", &[("id", "integer"), ("name", "text"), ("email", "text"), ("created_at", "timestamp")]),
                        table("orders", &[("id", "integer"), ("user_id", "integer"), ("total", "numeric")]),
                        table("Mixed Case", &[("Weird Col", "text")]),
                    ],
                ),
                ("audit".into(), vec![table("log", &[("id", "bigint"), ("message", "text")])]),
            ],
            fks: Some(vec![fk("orders_user_id_fkey", "orders", &["user_id"], "users", &["id"])]),
        }
    }

    impl Catalog for Cat {
        fn default_schema(&self) -> Option<&str> {
            self.default.as_deref()
        }
        fn schemas(&self) -> Meta<Vec<&str>> {
            Meta::Ready(self.schemas.iter().map(|(s, _)| s.as_str()).collect())
        }
        fn tables(&self, schema: &str) -> Meta<Vec<&TableInfo>> {
            match self.schemas.iter().find(|(s, _)| s == schema) {
                Some((_, t)) => Meta::Ready(t.iter().map(|(i, _)| i).collect()),
                None => Meta::Unavailable,
            }
        }
        fn columns(&self, schema: &str, table: &str) -> Meta<&[ColumnInfo]> {
            let Some((_, ts)) = self.schemas.iter().find(|(s, _)| s == schema) else { return Meta::Unavailable };
            match ts.iter().find(|(t, _)| t.name == table) {
                Some((_, Some(c))) => Meta::Ready(c),
                Some((_, None)) => Meta::Missing,
                None => Meta::Unavailable,
            }
        }
        fn foreign_keys(&self, _schema: &str, _table: &str) -> Meta<&[ForeignKey]> {
            match &self.fks {
                Some(list) => Meta::Ready(list),
                None => Meta::Missing,
            }
        }
    }

    #[test]
    fn join_suggests_related_tables_with_their_condition() {
        let cat = demo();
        // every statement table has an alias — the new one gets one too
        let c = run("SELECT * FROM users u JOIN |", &cat);
        assert_eq!(first(&c, Kind::Join), ["orders o ON o.user_id = u.id"]);
        assert_eq!(c.items[0].kind, Kind::Join, "related tables come first");
        assert!(first(&c, Kind::Table).contains(&"orders"), "the ordinary table list remains");
        // without aliases — by names; the typed name prefix filters
        let c = run("select * from orders left join us|", &cat);
        assert_eq!(first(&c, Kind::Join), ["users ON users.id = orders.user_id"]);
        // a taken alias is not reused
        let c = run("SELECT * FROM users o JOIN |", &cat);
        assert_eq!(first(&c, Kind::Join), ["orders o2 ON o2.user_id = o.id"]);
        // after ON — the condition itself
        let c = run("SELECT * FROM users u JOIN orders AS o ON |", &cat);
        assert_eq!(first(&c, Kind::Join), ["o.user_id = u.id"]);
        assert_eq!(c.items[0].kind, Kind::Join);
        // keys not loaded yet — they will be loaded
        let mut cat = demo();
        cat.fks = None;
        let c = run("SELECT * FROM users u JOIN |", &cat);
        assert!(first(&c, Kind::Join).is_empty());
        assert!(c.needs.contains(&Need::ForeignKeys("public".into(), "users".into())), "{:?}", c.needs);
    }

    #[test]
    fn self_reference_gets_its_own_alias() {
        let mut cat = demo();
        cat.schemas[0].1.push(table("staff", &[("id", "integer"), ("manager_id", "integer")]));
        cat.fks = Some(vec![fk("staff_manager_fkey", "staff", &["manager_id"], "staff", &["id"])]);
        let c = run("SELECT * FROM staff JOIN |", &cat);
        assert_eq!(first(&c, Kind::Join), ["staff s ON s.id = staff.manager_id", "staff s ON s.manager_id = staff.id"]);
        assert_eq!(make_alias("order_items", &["oi".into(), "OI2".into()]), "oi3");
        assert_eq!(make_alias("2024_sales", &[]), "t");
        assert_eq!(make_alias("order_record", &[]), "or2", "a keyword is not taken as an alias");
    }

    /// `|` in the text is the caret.
    fn run(src: &str, cat: &Cat) -> Completion {
        run_d(src, cat, Dialect::Postgres)
    }

    fn run_d(src: &str, cat: &Cat, d: Dialect) -> Completion {
        let pos = src.find('|').expect("caret");
        let text = src.replace('|', "");
        complete(&text, pos, d, Some(cat)).expect("suggestions")
    }

    fn labels(c: &Completion) -> Vec<&str> {
        c.items.iter().map(|i| i.label.as_str()).collect()
    }

    fn first(c: &Completion, kind: Kind) -> Vec<&str> {
        c.items.iter().filter(|i| i.kind == kind).map(|i| i.label.as_str()).collect()
    }

    #[test]
    fn tables_after_from_and_join() {
        let cat = demo();
        let c = run("SELECT * FROM us|", &cat);
        assert_eq!(c.items[0].label, "users");
        assert_eq!((c.start, c.end), (14, 16));
        let c = run("SELECT * FROM users u JOIN |", &cat);
        assert_eq!(first(&c, Kind::Table), ["users", "orders", "Mixed Case"]);
        assert!(labels(&c).contains(&"audit"), "schemas are suggested too");
        assert!(first(&c, Kind::Keyword).is_empty(), "after JOIN a table is expected, not a keyword");
        // a table with a space and capitals is quoted
        let c = run("select * from mix|", &cat);
        assert_eq!(c.items[0].insert, "\"Mixed Case\"");
    }

    #[test]
    fn columns_of_alias_after_dot() {
        let cat = demo();
        let c = run("SELECT u.| FROM users u", &cat);
        assert!(c.qualified);
        assert_eq!(labels(&c), ["id", "name", "email", "created_at"]);
        assert!(c.items[0].key);
        let c = run("SELECT o.us| FROM users u JOIN orders AS o ON o.user_id = u.id", &cat);
        assert_eq!(labels(&c), ["user_id"]);
        // a table name without an alias, and a table not yet in FROM
        assert_eq!(labels(&run("SELECT orders.t| FROM orders", &cat)), ["total"]);
        assert_eq!(labels(&run("SELECT users.em|", &cat)), ["email"]);
    }

    #[test]
    fn schema_qualified_names() {
        let cat = demo();
        assert_eq!(labels(&run("SELECT * FROM audit.|", &cat)), ["log"]);
        assert_eq!(labels(&run("SELECT audit.log.m| FROM audit.log", &cat)), ["message"]);
        assert_eq!(labels(&run("SELECT l.| FROM audit.log l", &cat)), ["id", "message"]);
        assert_eq!(labels(&run("SELECT \"Mixed Case\".| FROM \"Mixed Case\"", &cat)), ["Weird Col"]);
    }

    #[test]
    fn columns_in_expressions() {
        let cat = demo();
        let c = run("SELECT * FROM users WHERE na|", &cat);
        assert_eq!(c.items[0].label, "name");
        assert_eq!(c.items[0].kind, Kind::Column);
        // columns from the statement outrank functions and keywords
        let c = run("SELECT | FROM users", &cat);
        assert_eq!(c.items[0].label, "id");
        assert!(first(&c, Kind::Function).contains(&"COUNT"));
        // UPDATE … SET and ORDER BY
        assert_eq!(run("UPDATE users SET em|", &cat).items[0].label, "email");
        assert_eq!(run("SELECT * FROM orders ORDER BY to|", &cat).items[0].label, "total");
        // part of a name: id → user_id
        let c = run("SELECT * FROM orders WHERE id|", &cat);
        assert_eq!(&labels(&c)[..2], ["id", "user_id"]);
    }

    #[test]
    fn ambiguous_columns_get_qualified() {
        let cat = demo();
        let c = run("SELECT i| FROM users u JOIN orders o ON o.user_id = u.id", &cat);
        let ids: Vec<&str> = c.items.iter().filter(|i| i.label == "id").map(|i| i.insert.as_str()).collect();
        assert_eq!(ids, ["u.id", "o.id"]);
        let c = run("SELECT tot| FROM users u JOIN orders o ON o.user_id = u.id", &cat);
        assert_eq!(c.items[0].insert, "total", "do not qualify an unambiguous column");
        assert_eq!(c.items[0].detail, "numeric · o");
    }

    #[test]
    fn insert_column_list() {
        let cat = demo();
        assert_eq!(labels(&run("INSERT INTO users (|", &cat)), ["id", "name", "email", "created_at"]);
        assert_eq!(labels(&run("INSERT INTO users (id, em|", &cat)), ["email"]);
    }

    #[test]
    fn keywords_and_case() {
        let cat = demo();
        let c = run("sel|", &cat);
        assert_eq!(c.items[0].label, "SELECT");
        assert_eq!(c.items[0].insert, "select");
        assert_eq!(c.auto_min, 2);
        let c = run("SELECT * FROM users wh|", &cat);
        assert_eq!(c.items[0].insert, "where");
        let c = run("SELECT * FROM users WH|", &cat);
        assert_eq!(c.items[0].insert, "WHERE");
        // after FROM — a space, and table suggestions right away
        let c = run("SELECT * FR|", &cat);
        let from = c.items.iter().find(|i| i.label == "FROM").unwrap();
        assert_eq!(from.insert, "FROM ");
        assert!(from.chain);
        let c = run("SELECT * FROM users ORDER |", &cat);
        assert!(labels(&c).contains(&"BY"));
        let c = run("SELECT * FROM users or|", &cat);
        assert!(labels(&c).contains(&"ORDER BY"));
        // dialect: ILIKE only in PostgreSQL
        assert!(!labels(&run_d("SELECT * FROM users WHERE name il|", &cat, Dialect::MySql)).contains(&"ILIKE"));
        assert_eq!(run("SELECT * FROM users WHERE name il|", &cat).items[0].label, "ILIKE");
    }

    #[test]
    fn functions_insert_parens() {
        let cat = demo();
        let c = run("SELECT cou| FROM users", &cat);
        let f = c.items.iter().find(|i| i.label == "COUNT").unwrap();
        assert_eq!((f.insert.as_str(), f.back), ("count()", 1));
        let c = run("SELECT cou|(*) FROM users", &cat);
        let f = c.items.iter().find(|i| i.label == "COUNT").unwrap();
        assert_eq!((f.insert.as_str(), f.back), ("count", 0));
    }

    #[test]
    fn types_after_cast() {
        let cat = demo();
        assert_eq!(run("SELECT id::int|", &cat).items[0].label, "INTEGER");
        assert_eq!(run("SELECT CAST(id AS tex|", &cat).items[0].label, "TEXT");
    }

    #[test]
    fn nothing_inside_strings_and_comments() {
        let cat = demo();
        let none = |s: &str| {
            let pos = s.find('|').unwrap();
            complete(&s.replace('|', ""), pos, Dialect::Postgres, Some(&cat)).is_none()
        };
        assert!(none("SELECT 'us|"));
        assert!(none("SELECT 'us|' FROM users"));
        assert!(none("-- from us|"));
        assert!(none("/* us| */"));
        assert!(none("SELECT 12|"));
        assert!(!none("SELECT 'x' |"));
    }

    #[test]
    fn quoted_prefix() {
        let cat = demo();
        let c = run("SELECT * FROM \"Mi|", &cat);
        assert_eq!(c.prefix, "Mi");
        assert_eq!(c.items[0].insert, "\"Mixed Case\"");
        assert_eq!((c.start, c.end), (14, 17));
        // a closing quote right after the word is replaced too
        let c = run("SELECT * FROM \"us|\"", &cat);
        assert_eq!((c.start, c.end), (14, 18));
        assert_eq!(c.items[0].insert, "\"users\"");
    }

    #[test]
    fn statement_under_cursor_only() {
        let cat = demo();
        // an alias from a neighbouring statement is not visible
        let c = run("SELECT * FROM orders o;\nSELECT o.| FROM users", &cat);
        assert!(c.items.is_empty());
        // after `;` a new statement starts
        let c = run("SELECT 1; |", &cat);
        assert!(labels(&c).starts_with(&["SELECT"]));
        // a blank line also separates
        let c = run("SELECT * FROM users\n\nup|", &cat);
        assert_eq!(c.items[0].label, "UPDATE");
        // the statement continues on the next line
        let c = run("SELECT *\nFROM users\nWHERE |", &cat);
        assert_eq!(c.items[0].label, "id");
    }

    #[test]
    fn cte_names_and_subquery_aliases() {
        let cat = demo();
        let c = run("WITH recent AS (SELECT * FROM orders) SELECT * FROM rec|", &cat);
        assert_eq!(c.items[0].label, "recent");
        assert_eq!(c.items[0].detail, "CTE");
        // columns of subquery tables are suggested too
        let c = run("SELECT * FROM (SELECT * FROM orders) s WHERE tot|", &cat);
        assert_eq!(c.items[0].label, "total");
    }

    #[test]
    fn missing_metadata_is_requested() {
        let mut cat = demo();
        cat.schemas[0].1[1].1 = None; // columns of orders are not loaded
        let c = run("SELECT o.| FROM orders o", &cat);
        assert!(c.loading);
        assert_eq!(c.needs, [Need::Columns("public".into(), "orders".into())]);
        // without a catalog — only keywords and functions
        let c = complete("SELECT co", 9, Dialect::Postgres, None).unwrap();
        assert_eq!(c.items[0].label, "COALESCE");
        assert!(c.needs.is_empty());
    }

    #[test]
    fn alias_position_shows_keywords_from_two_chars() {
        let cat = demo();
        let c = run("SELECT * FROM users u|", &cat);
        assert_eq!(c.auto_min, 2, "a one-letter alias does not open suggestions by itself");
        assert!(labels(&c).contains(&"UNION"));
        // after AS an alias is being invented — nothing to suggest
        assert!(run("SELECT * FROM users AS |", &cat).items.is_empty());
    }

    #[test]
    fn mysql_backticks() {
        let mut cat = demo();
        cat.default = Some("public".into());
        let c = run_d("SELECT * FROM `mi|", &cat, Dialect::MySql);
        assert_eq!(c.items[0].insert, "`Mixed Case`");
        // in MySQL the case of unquoted names does not matter
        assert!(!needs_quotes(Dialect::MySql, "Users"));
        assert!(needs_quotes(Dialect::Postgres, "Users"));
        assert!(needs_quotes(Dialect::Postgres, "order"));
        assert!(!needs_quotes(Dialect::Postgres, "заказы"));
    }

    // ---- object under the caret, expand *, unknown names ----

    fn obj(src: &str, cat: &Cat) -> Option<Object> {
        let pos = src.find('|').expect("caret");
        object_at(&src.replace('|', ""), pos, Dialect::Postgres, cat).and_then(|o| o.object)
    }

    fn table_obj(schema: &str, name: &str) -> Option<Object> {
        Some(Object::Table { schema: schema.into(), name: name.into(), kind: TableKind::Table })
    }

    fn col_obj(schema: &str, table: &str, column: &str) -> Option<Object> {
        Some(Object::Column { schema: schema.into(), table: table.into(), column: column.into() })
    }

    #[test]
    fn objects_under_cursor() {
        let cat = demo();
        assert_eq!(obj("SELECT * FROM us|ers u", &cat), table_obj("public", "users"));
        assert_eq!(obj("SELECT u|.name FROM users u", &cat), table_obj("public", "users"), "an alias — its table");
        assert_eq!(obj("SELECT u.na|me FROM users u", &cat), col_obj("public", "users", "name"));
        assert_eq!(obj("SELECT tot|al FROM orders", &cat), col_obj("public", "orders", "total"));
        assert_eq!(obj("SELECT * FROM audit.l|og", &cat), table_obj("audit", "log"));
        assert_eq!(obj("SELECT public.users.em|ail FROM public.users", &cat), col_obj("public", "users", "email"));
        assert_eq!(obj("SELECT nothing|here FROM users", &cat), None);
        assert!(object_at("SELECT 1 FROM t", 11, Dialect::Postgres, &cat).is_none(), "a keyword is not a name");
    }

    fn star(src: &str, cat: &Cat) -> Option<Star> {
        let pos = src.find('|').expect("caret");
        expand_star(&src.replace('|', ""), pos, Dialect::Postgres, cat)
    }

    #[test]
    fn star_expands_to_columns() {
        let cat = demo();
        assert_eq!(star("SELECT *| FROM orders", &cat), Some(Star::Ready { range: 7..8, insert: "id, user_id, total".into() }));
        assert_eq!(
            star("SELECT u.*| FROM users u JOIN orders o ON o.user_id = u.id", &cat),
            Some(Star::Ready { range: 7..10, insert: "u.id, u.name, u.email, u.created_at".into() })
        );
        assert_eq!(
            star("SELECT |* FROM audit.log l, orders", &cat),
            Some(Star::Ready { range: 7..8, insert: "l.id, l.message, orders.id, orders.user_id, orders.total".into() })
        );
        // the outer statement's star does not see subquery tables
        assert!(matches!(star("SELECT *| FROM (SELECT id FROM users) s", &cat), Some(Star::Fail(_))));
        assert_eq!(star("SELECT count(*|) FROM users", &cat), None, "count(*) is not expanded");
        assert_eq!(star("SELECT 2 *| 3", &cat), None);
        let mut cat = demo();
        cat.schemas[0].1[1].1 = None;
        assert_eq!(star("SELECT *| FROM orders", &cat), Some(Star::Loading(vec![Need::Columns("public".into(), "orders".into())])));
    }

    fn diags(src: &str, cat: &Cat) -> Vec<(String, Unknown)> {
        diagnostics(src, Dialect::Postgres, cat).0.into_iter().map(|d| (src[d.range].to_string(), d.problem)).collect()
    }

    #[test]
    fn unknown_names_are_reported() {
        let cat = demo();
        assert_eq!(diags("SELECT * FROM userz", &cat), [("userz".to_string(), Unknown::Table("userz".into()))]);
        assert_eq!(
            diags("SELECT u.nam, o.total FROM users u JOIN orders o ON o.user_id = u.id", &cat),
            [("nam".to_string(), Unknown::Column { column: "nam".into(), table: "users".into() })]
        );
        assert_eq!(diags("SELECT * FROM nope.log", &cat), [("nope".to_string(), Unknown::Schema("nope".into()))]);
        assert_eq!(diags("SELECT * FROM audit.lg", &cat), [("lg".to_string(), Unknown::Table("audit.lg".into()))]);
        // in FROM, flag nothing for functions, CTEs, system tables, and tables created by the script
        let ok = [
            "SELECT extract(year FROM created_at) FROM users",
            "WITH x AS (SELECT 1) SELECT * FROM x",
            "SELECT * FROM generate_series(1, 3) g",
            "SELECT * FROM pg_stat_activity",
            "SELECT * FROM information_schema.tables",
            "CREATE TEMP TABLE tmp (a int);\nSELECT * FROM tmp",
            "SELECT * FROM \"Mixed Case\" m WHERE m.\"Weird Col\" = 1",
            "SELECT * FROM orders_2024",
            "INSERT INTO users (id) VALUES (1) ON CONFLICT (id) DO UPDATE SET name = excluded.name",
            "SELECT * FROM users u WHERE EXISTS (SELECT 1 FROM orders o WHERE o.user_id = u.id)",
        ];
        for src in ok {
            assert!(diags(src, &cat).is_empty(), "{src}: {:?}", diags(src, &cat));
        }
        // PostgreSQL: a quoted name is case-sensitive
        assert_eq!(diags("SELECT * FROM \"Users\"", &cat), [("\"Users\"".to_string(), Unknown::Table("Users".into()))]);
    }

    #[test]
    fn unknown_check_asks_for_metadata() {
        let mut cat = demo();
        cat.schemas[0].1[0].1 = None;
        let (d, needs) = diagnostics("SELECT u.nam FROM users u", Dialect::Postgres, &cat);
        assert!(d.is_empty(), "columns are not loaded — do not flag");
        assert_eq!(needs, [Need::Columns("public".into(), "users".into())]);
    }

    #[test]
    fn unqualified_name_waits_for_every_schema_in_postgres() {
        /// Tables of the audit schema are not loaded yet.
        struct NoAudit(Cat);
        impl Catalog for NoAudit {
            fn default_schema(&self) -> Option<&str> {
                self.0.default_schema()
            }
            fn schemas(&self) -> Meta<Vec<&str>> {
                self.0.schemas()
            }
            fn tables(&self, schema: &str) -> Meta<Vec<&TableInfo>> {
                if schema == "audit" { Meta::Missing } else { self.0.tables(schema) }
            }
            fn columns(&self, schema: &str, table: &str) -> Meta<&[ColumnInfo]> {
                self.0.columns(schema, table)
            }
        }
        let cat = NoAudit(demo());
        let (d, needs) = diagnostics("SELECT * FROM log", Dialect::Postgres, &cat);
        assert!(d.is_empty(), "the table may be in audit via search_path — its tables are not loaded yet");
        assert_eq!(needs, [Need::Tables("audit".into())]);
        // MySQL looks up an unqualified table only in the current database
        let (d, _) = diagnostics("SELECT * FROM log", Dialect::MySql, &cat);
        assert_eq!(d.len(), 1);
    }
}
