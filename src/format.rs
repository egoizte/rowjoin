//! SQL formatting (Ctrl+Alt+L): each statement clause (SELECT, FROM, WHERE, JOIN…) starts on a new line,
//! long lists and conditions put one element per line, subqueries are indented.
//!
//! Only spaces and line breaks change: words, strings, comments, and case stay as they were.
//! A space never appears where there was none (except after a comma) — so `N'…'`, `::`, and `:name` are not torn apart.
//! Text between statements (`;`, blank lines, comments) is untouched, and there are no blank lines inside a statement:
//! a blank line separates statements. If, after formatting, the tokens or the number of statements differ
//! from the originals, the text is left unchanged (`None`).

use crate::sql::{self, Dialect, Tok};
use std::ops::Range;

/// Line width up to which a list or condition stays on one line.
const WIDTH: usize = 100;
/// A subquery shorter than this stays in parentheses on the same line.
const SUBQUERY_INLINE: usize = 60;
const IND: &str = "    ";

/// Formats the text; `None` — formatting would change something other than whitespace (do not change).
pub fn format(text: &str, d: Dialect) -> Option<String> {
    let stmts = sql::split(text, d);
    let mut out = String::with_capacity(text.len() + text.len() / 4);
    let mut last = 0;
    for s in &stmts {
        out.push_str(&text[last..s.start]);
        let line = &text[text[..s.start].rfind('\n').map_or(0, |i| i + 1)..s.start];
        let base = if line.trim().is_empty() { line } else { "" };
        out.push_str(&statement(&text[s.start..s.end], d, base));
        last = s.end;
    }
    out.push_str(&text[last..]);
    (signature(text, d) == signature(&out, d) && sql::split(&out, d).len() == stmts.len()).then_some(out)
}

fn signature(text: &str, d: Dialect) -> Vec<&str> {
    sql::tokenize(text, d).into_iter().filter(|t| t.kind != Tok::Space).map(|t| &text[t.start..t.end]).collect()
}

/// A statement token (without spaces).
struct T<'a> {
    kind: Tok,
    text: &'a str,
    /// The word in upper case
    up: String,
    /// Whitespace / a newline preceded the token
    ws: bool,
    nl: bool,
    /// The word may be a keyword: not a name after `.`, `:`, `@`, `$`
    kw: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    /// No splitting: LIMIT, INSERT INTO, text before the first clause
    Simple,
    /// Comma-separated list: SELECT, GROUP BY, ORDER BY, SET, VALUES, WITH, RETURNING
    List,
    /// Condition over AND / OR: WHERE, HAVING
    Cond,
    /// FROM: tables separated by commas and JOIN
    From,
    /// UNION / INTERSECT / EXCEPT
    SetOp,
}

struct Seg {
    head: Range<usize>,
    body: Range<usize>,
    kind: Kind,
}

/// A list item: its tokens, the comma after it, and comments on the same line after the comma.
struct Item {
    range: Range<usize>,
    sep: Option<usize>,
    trail: Range<usize>,
}

fn statement(src: &str, d: Dialect, base: &str) -> String {
    let toks = sql::tokenize(src, d);
    let mut t: Vec<T> = Vec::new();
    let (mut ws, mut nl) = (false, false);
    for tk in &toks {
        let text = &src[tk.start..tk.end];
        if tk.kind == Tok::Space {
            ws = true;
            nl |= text.contains('\n');
            continue;
        }
        let sigil = t.last().is_some_and(|p| !ws && p.kind == Tok::Punct && matches!(p.text, "." | ":" | "@" | "$" | "#" | "&"));
        let up = if tk.kind == Tok::Word { text.to_ascii_uppercase() } else { String::new() };
        t.push(T { kind: tk.kind, text, kw: tk.kind == Tok::Word && !sigil, up, ws, nl });
        (ws, nl) = (false, false);
    }
    // leave function, procedure, and trigger bodies (BEGIN … END) as written
    let words: Vec<&str> = t.iter().filter(|x| x.kind == Tok::Word).take(6).map(|x| x.up.as_str()).collect();
    if words.first() == Some(&"CREATE") && words.iter().any(|w| matches!(*w, "FUNCTION" | "PROCEDURE" | "TRIGGER" | "EVENT")) {
        return src.to_string();
    }
    let clauses = words.first().is_some_and(|w| {
        matches!(*w, "SELECT" | "WITH" | "INSERT" | "UPDATE" | "DELETE" | "REPLACE" | "MERGE" | "VALUES" | "TABLE" | "EXPLAIN" | "CREATE")
    });
    let n = t.len();
    let mut f = F { t, out: String::new(), base: base.to_string(), pending_nl: false, clauses };
    f.level(0..n, 0);
    f.out
}

struct F<'a> {
    t: Vec<T<'a>>,
    out: String,
    base: String,
    /// After a line comment or `;`, the next token starts on a new line
    pending_nl: bool,
    /// Split into clauses (for DDL and similar — only whitespace and long parenthesized groups)
    clauses: bool,
}

impl F<'_> {
    fn is(&self, k: usize, p: &str) -> bool {
        self.t[k].kind == Tok::Punct && self.t[k].text == p
    }
    fn kw(&self, k: usize, w: &str) -> bool {
        self.t[k].kw && self.t[k].up == w
    }
    fn comment(&self, k: usize) -> bool {
        matches!(self.t[k].kind, Tok::LineComment | Tok::BlockComment)
    }
    /// The next significant token (not a comment) in `k..end`.
    fn sig(&self, k: usize, end: usize) -> Option<usize> {
        (k..end).find(|&j| !self.comment(j))
    }
    /// The previous significant token before `k`, no earlier than `from`.
    fn sig_before(&self, k: usize, from: usize) -> Option<usize> {
        (from..k).rev().find(|&j| !self.comment(j))
    }
    /// The matching `)` for the `(` at `k` (within `end`).
    fn close(&self, k: usize, end: usize) -> Option<usize> {
        let mut depth = 0;
        for j in k..end {
            if self.is(j, "(") {
                depth += 1;
            } else if self.is(j, ")") {
                depth -= 1;
                if depth == 0 {
                    return Some(j);
                }
            }
        }
        None
    }

    fn col(&self) -> usize {
        self.out.rsplit('\n').next().map_or(0, |l| l.chars().count())
    }
    fn at_bol(&self) -> bool {
        self.out.rsplit('\n').next().is_none_or(|l| l.trim().is_empty())
    }

    /// New line with indentation. Never insert a blank line inside a statement — only fix the indentation.
    fn newline(&mut self, ind: usize) {
        self.pending_nl = false;
        if self.out.is_empty() {
            return; // the first line's indentation is in the text before the statement
        }
        if self.at_bol() {
            let ls = self.out.rfind('\n').map_or(0, |i| i + 1);
            if ls == 0 {
                return;
            }
            self.out.truncate(ls);
        } else {
            self.out.push('\n');
        }
        self.out.push_str(&self.base);
        for _ in 0..ind {
            self.out.push_str(IND);
        }
    }

    /// Whether a space is needed before token `k` (on one line).
    fn space_before(&self, k: usize) -> bool {
        if k == 0 {
            return false;
        }
        let (p, c) = (&self.t[k - 1], &self.t[k]);
        let punct = |x: &T, s: &str| x.kind == Tok::Punct && x.text == s;
        if punct(p, ",") {
            return true;
        }
        if [",", ";", ")", "]", "."].iter().any(|s| punct(c, s)) || punct(p, ".") || punct(p, "(") || punct(p, "[") {
            return false;
        }
        if punct(c, "(")
            && p.kw
            && matches!(
                p.up.as_str(),
                "IN" | "EXISTS"
                    | "AS"
                    | "ON"
                    | "USING"
                    | "FROM"
                    | "JOIN"
                    | "AND"
                    | "OR"
                    | "NOT"
                    | "SELECT"
                    | "WHERE"
                    | "BY"
                    | "WHEN"
                    | "THEN"
                    | "ELSE"
                    | "RETURNING"
                    | "OVER"
                    | "FILTER"
                    | "UNION"
                    | "INTERSECT"
                    | "EXCEPT"
                    | "LATERAL"
                    | "CONFLICT"
            )
        {
            return true;
        }
        c.ws
    }

    /// Emits token `k` (a continuation line uses indentation `ind`).
    fn token(&mut self, k: usize, ind: usize) {
        let kind = self.t[k].kind;
        if self.pending_nl {
            self.newline(ind);
        } else if matches!(kind, Tok::LineComment | Tok::BlockComment) && self.t[k].nl && !self.at_bol() {
            // a comment on its own line stays there
            self.newline(ind);
        } else if !self.out.is_empty() && !self.at_bol() {
            let space = match kind {
                Tok::LineComment => true,
                Tok::BlockComment => self.t[k].ws,
                _ => self.space_before(k),
            };
            if space {
                self.out.push(' ');
            }
        }
        self.out.push_str(self.t[k].text);
        if kind == Tok::LineComment || self.is(k, ";") {
            self.pending_nl = true;
        }
    }

    /// Comments on the same line as the previous token stay at its end. Returns where they ended.
    fn trail(&mut self, mut k: usize, end: usize, ind: usize) -> usize {
        while k < end && self.comment(k) && !self.t[k].nl {
            self.token(k, ind);
            k += 1;
        }
        k
    }

    /// On one line (`None` — impossible: a line comment, `;`, a multiline string, or a long subquery).
    fn inline(&self, r: Range<usize>) -> Option<String> {
        let mut s = String::new();
        let mut k = r.start;
        while k < r.end {
            let tk = &self.t[k];
            if tk.kind == Tok::LineComment || self.is(k, ";") || tk.text.contains('\n') {
                return None;
            }
            let lead = k > r.start && self.space_before(k);
            if self.is(k, "(")
                && let Some(c) = self.close(k, r.end)
            {
                let inner = self.inline(k + 1..c)?;
                if self.subquery(k, c) && inner.chars().count() > SUBQUERY_INLINE {
                    return None;
                }
                if lead {
                    s.push(' ');
                }
                s.push('(');
                s.push_str(&inner);
                s.push(')');
                k = c + 1;
                continue;
            }
            if lead || (k > r.start && tk.kind == Tok::BlockComment && tk.ws) {
                s.push(' ');
            }
            s.push_str(tk.text);
            k += 1;
        }
        Some(s)
    }

    /// Parentheses `(o … c)` are a subquery.
    fn subquery(&self, o: usize, c: usize) -> bool {
        self.sig(o + 1, c).is_some_and(|j| self.kw(j, "SELECT") || self.kw(j, "WITH"))
    }

    /// Whether `len` characters fit after the current position (separated by a space).
    fn fits(&self, len: usize) -> bool {
        self.col() + 1 + len <= WIDTH
    }

    // ---- clauses ----

    /// Clause start at `k`: (end of the head, kind).
    fn clause(&self, k: usize, end: usize, first: bool, main_seen: bool, update: bool) -> Option<(usize, Kind)> {
        if !self.t[k].kw {
            return None;
        }
        let next = |j: usize| self.sig(j + 1, end);
        let next_kw = |j: usize, ws: &[&str]| next(j).filter(|&n| ws.iter().any(|w| self.kw(n, w)));
        let prev = self.sig_before(k, 0);
        let after_on = prev.is_some_and(|p| self.kw(p, "ON"));
        match self.t[k].up.as_str() {
            "SELECT" => {
                if prev.is_some_and(|p| self.is(p, ",") || self.kw(p, "GRANT") || self.kw(p, "REVOKE")) {
                    return None;
                }
                let mut h = k + 1;
                if let Some(n) = next_kw(k, &["DISTINCT", "ALL"]) {
                    h = n + 1;
                    if self.kw(n, "DISTINCT")
                        && let Some(o) = next_kw(n, &["ON"])
                        && let Some(p) = next(o)
                        && self.is(p, "(")
                        && let Some(c) = self.close(p, end)
                    {
                        h = c + 1;
                    }
                }
                Some((h, Kind::List))
            }
            "FROM" => Some((k + 1, Kind::From)),
            "WHERE" | "HAVING" => Some((k + 1, Kind::Cond)),
            "GROUP" | "ORDER" => next_kw(k, &["BY"]).map(|n| (n + 1, Kind::List)),
            "LIMIT" | "OFFSET" | "FETCH" | "WINDOW" => Some((k + 1, Kind::Simple)),
            "UNION" | "INTERSECT" | "EXCEPT" => Some((next_kw(k, &["ALL", "DISTINCT"]).map_or(k + 1, |n| n + 1), Kind::SetOp)),
            "RETURNING" => Some((k + 1, Kind::List)),
            // VALUES(col) in ON DUPLICATE KEY UPDATE is a function, not a clause
            "VALUES" if !prev.is_some_and(|p| self.t[p].kind == Tok::Punct && !self.is(p, ")")) => Some((k + 1, Kind::List)),
            "SET" if update => Some((k + 1, Kind::List)),
            "WITH" if first => Some((next_kw(k, &["RECURSIVE"]).map_or(k + 1, |n| n + 1), Kind::List)),
            "INSERT" | "REPLACE" | "MERGE" if !main_seen => {
                let mut h = k + 1;
                while let Some(n) =
                    next_kw(h - 1, &["IGNORE", "OR", "REPLACE", "ABORT", "FAIL", "ROLLBACK", "LOW_PRIORITY", "DELAYED", "HIGH_PRIORITY", "INTO"])
                {
                    h = n + 1;
                    if self.kw(n, "INTO") {
                        break;
                    }
                }
                Some((h, Kind::Simple))
            }
            "UPDATE" if !main_seen && !after_on => Some((k + 1, Kind::Simple)),
            "DELETE" if !main_seen && !after_on => Some((next_kw(k, &["FROM"]).map_or(k + 1, |n| n + 1), Kind::Simple)),
            "ON" => {
                if let Some(n) = next_kw(k, &["CONFLICT"]) {
                    return Some((n + 1, Kind::Simple));
                }
                let dup = next_kw(k, &["DUPLICATE"])?;
                let key = next_kw(dup, &["KEY"])?;
                let upd = next_kw(key, &["UPDATE"])?;
                Some((upd + 1, Kind::List))
            }
            "DO" if !first => next_kw(k, &["UPDATE", "NOTHING"]).map(|n| (n + 1, Kind::Simple)),
            "FOR" => next_kw(k, &["UPDATE", "SHARE", "NO", "KEY"]).map(|n| (n + 1, Kind::Simple)),
            _ => None,
        }
    }

    /// Clauses at level `r` (outside parentheses).
    fn segments(&self, r: Range<usize>) -> Vec<Seg> {
        let mut heads: Vec<(usize, usize, Kind)> = Vec::new();
        if self.clauses {
            let first = self.sig(r.start, r.end);
            let (mut depth, mut main_seen, mut update) = (0i32, false, false);
            let mut k = r.start;
            while k < r.end {
                if self.is(k, "(") {
                    depth += 1;
                } else if self.is(k, ")") {
                    depth -= 1;
                } else if depth == 0
                    && let Some((h, kind)) = self.clause(k, r.end, Some(k) == first, main_seen, update)
                {
                    let w = self.t[k].up.as_str();
                    main_seen |= matches!(w, "SELECT" | "INSERT" | "UPDATE" | "DELETE" | "REPLACE" | "MERGE" | "VALUES");
                    update |= w == "UPDATE" || (h > k + 1 && self.kw(h - 1, "UPDATE"));
                    heads.push((k, h, kind));
                    k = h;
                    continue;
                }
                k += 1;
            }
        }
        // comments on their own lines right before a clause belong to it, at its indentation
        let seg_start = |kw: usize| {
            let mut s = kw;
            while s > r.start && self.comment(s - 1) && self.t[s - 1].nl {
                s -= 1;
            }
            s
        };
        let mut segs = Vec::new();
        let first_start = heads.first().map_or(r.end, |h| seg_start(h.0));
        if first_start > r.start {
            segs.push(Seg { head: r.start..r.start, body: r.start..first_start, kind: Kind::Simple });
        }
        for (i, &(kw, h, kind)) in heads.iter().enumerate() {
            let end = heads.get(i + 1).map_or(r.end, |n| seg_start(n.0));
            segs.push(Seg { head: seg_start(kw)..h, body: h..end, kind });
        }
        segs
    }

    /// Statement level: clauses on new lines at indentation `ind`.
    fn level(&mut self, r: Range<usize>, ind: usize) {
        let segs = self.segments(r);
        for (i, s) in segs.iter().enumerate() {
            if i > 0 {
                self.newline(ind);
            }
            for k in s.head.clone() {
                self.token(k, ind);
            }
            self.body(s, ind);
        }
    }

    fn body(&mut self, s: &Seg, ind: usize) {
        if s.body.is_empty() {
            return;
        }
        let flat = self.inline(s.body.clone()).map(|f| f.chars().count());
        let fits = flat.is_some_and(|n| self.fits(n));
        match s.kind {
            Kind::Simple | Kind::SetOp => self.item(s.body.clone(), ind),
            _ if fits && !(s.kind == Kind::From && self.has_join(s.body.clone())) => self.item(s.body.clone(), ind),
            Kind::List => {
                let start = self.trail(s.body.start, s.body.end, ind);
                for it in self.split_commas(start..s.body.end) {
                    if it.range.is_empty() && it.sep.is_none() {
                        continue;
                    }
                    self.newline(ind + 1);
                    self.list_item(&it, ind + 1);
                }
            }
            Kind::Cond => {
                let start = self.trail(s.body.start, s.body.end, ind);
                for (n, (op, r)) in self.split_and_or(start..s.body.end).into_iter().enumerate() {
                    if n > 0 {
                        self.newline(ind + 1);
                    }
                    if let Some(op) = op {
                        self.token(op, ind + 1);
                    }
                    // the first condition is on the WHERE line: its continuation is indented from it
                    self.item(r, if n == 0 { ind } else { ind + 1 });
                }
            }
            Kind::From => {
                let start = self.trail(s.body.start, s.body.end, ind);
                for (n, (join, it)) in self.split_from(start..s.body.end).into_iter().enumerate() {
                    if n > 0 {
                        if join {
                            self.newline(ind);
                        } else {
                            self.newline(ind + 1);
                        }
                    }
                    if join { self.join(&it, ind) } else { self.list_item(&it, if n == 0 { ind } else { ind + 1 }) }
                }
            }
        }
    }

    fn list_item(&mut self, it: &Item, ind: usize) {
        self.item(it.range.clone(), ind);
        if let Some(c) = it.sep {
            self.token(c, ind);
        }
        for k in it.trail.clone() {
            self.token(k, ind);
        }
    }

    /// JOIN …: on one line, or, if too long, ON on a new line.
    fn join(&mut self, it: &Item, ind: usize) {
        let r = it.range.clone();
        let long = !self.inline(r.clone()).is_some_and(|f| self.fits(f.chars().count()));
        let on = long.then(|| self.depth0(r.clone()).find(|&k| self.kw(k, "ON"))).flatten();
        match on {
            Some(on) => {
                self.item(r.start..on, ind);
                self.newline(ind + 1);
                self.item(on..r.end, ind + 1);
            }
            None => self.item(r, ind),
        }
        if let Some(c) = it.sep {
            self.token(c, ind);
        }
        for k in it.trail.clone() {
            self.token(k, ind);
        }
    }

    /// Tokens of the range outside parentheses.
    fn depth0(&self, r: Range<usize>) -> impl Iterator<Item = usize> + '_ {
        let mut depth = 0i32;
        r.filter(move |&k| {
            if self.is(k, "(") {
                depth += 1;
                false
            } else if self.is(k, ")") {
                depth -= 1;
                false
            } else {
                depth == 0
            }
        })
    }

    fn has_join(&self, r: Range<usize>) -> bool {
        self.depth0(r).any(|k| self.kw(k, "JOIN") || self.kw(k, "STRAIGHT_JOIN"))
    }

    /// Comma-separated items (outside parentheses).
    fn split_commas(&self, r: Range<usize>) -> Vec<Item> {
        let mut out = Vec::new();
        let mut start = r.start;
        let commas: Vec<usize> = self.depth0(r.clone()).filter(|&k| self.is(k, ",")).collect();
        for c in commas {
            let mut e = c + 1;
            while e < r.end && self.comment(e) && !self.t[e].nl {
                e += 1;
            }
            out.push(Item { range: start..c, sep: Some(c), trail: c + 1..e });
            start = e;
        }
        out.push(Item { range: start..r.end, sep: None, trail: r.end..r.end });
        out
    }

    /// Condition split by top-level AND / OR (AND inside BETWEEN … AND … does not split).
    fn split_and_or(&self, r: Range<usize>) -> Vec<(Option<usize>, Range<usize>)> {
        let mut out = Vec::new();
        let (mut start, mut op) = (r.start, None);
        let mut between = false;
        for k in self.depth0(r.clone()).collect::<Vec<_>>() {
            if self.kw(k, "BETWEEN") {
                between = true;
            } else if self.kw(k, "AND") && between {
                between = false;
            } else if self.kw(k, "AND") || self.kw(k, "OR") {
                out.push((op, start..k));
                op = Some(k);
                start = k + 1;
            }
        }
        out.push((op, start..r.end));
        out
    }

    /// FROM: comma-separated items and JOIN (the flag marks an item starting with JOIN).
    fn split_from(&self, r: Range<usize>) -> Vec<(bool, Item)> {
        const JOIN_WORDS: [&str; 9] = ["NATURAL", "LEFT", "RIGHT", "FULL", "INNER", "CROSS", "OUTER", "JOIN", "STRAIGHT_JOIN"];
        let sig: Vec<usize> = self.depth0(r.clone()).filter(|&k| !self.comment(k)).collect();
        let mut cuts: Vec<(usize, bool)> = Vec::new(); // (item start, JOIN)
        let mut i = 0;
        while i < sig.len() {
            let k = sig[i];
            if self.is(k, ",") {
                cuts.push((k, false));
            } else if JOIN_WORDS.iter().any(|w| self.kw(k, w)) {
                let mut j = i;
                while j < sig.len() && JOIN_WORDS.iter().any(|w| self.kw(sig[j], w)) && !self.kw(sig[j], "JOIN") && !self.kw(sig[j], "STRAIGHT_JOIN")
                {
                    j += 1;
                }
                if j < sig.len() && (self.kw(sig[j], "JOIN") || self.kw(sig[j], "STRAIGHT_JOIN")) {
                    cuts.push((k, true));
                    i = j + 1;
                    continue;
                }
            }
            i += 1;
        }
        let mut out = Vec::new();
        let mut start = r.start;
        let mut join = false;
        for (k, is_join) in cuts {
            if is_join {
                out.push((join, Item { range: start..k, sep: None, trail: k..k }));
                start = k;
                join = true;
            } else {
                let mut e = k + 1;
                while e < r.end && self.comment(e) && !self.t[e].nl {
                    e += 1;
                }
                out.push((join, Item { range: start..k, sep: Some(k), trail: k + 1..e }));
                start = e;
                join = false;
            }
        }
        out.push((join, Item { range: start..r.end, sep: None, trail: r.end..r.end }));
        out
    }

    /// Expression: on one line, and parentheses that do not fit as a block (a subquery indented, a list one item per line).
    fn item(&mut self, r: Range<usize>, ind: usize) {
        let mut k = r.start;
        while k < r.end {
            if self.is(k, "(")
                && let Some(c) = self.close(k, r.end)
            {
                self.group(k, c, ind);
                k = c + 1;
            } else {
                self.token(k, ind);
                k += 1;
            }
        }
    }

    fn group(&mut self, o: usize, c: usize, ind: usize) {
        let sub = self.subquery(o, c);
        if let Some(flat) = self.inline(o..c + 1)
            && self.fits(flat.chars().count())
        {
            for k in o..=c {
                self.token(k, ind);
            }
            return;
        }
        self.token(o, ind);
        if sub {
            self.newline(ind + 1);
            self.level(o + 1..c, ind + 1);
            self.newline(ind);
            self.token(c, ind);
            return;
        }
        let items = self.split_commas(o + 1..c);
        if items.len() > 1 {
            for it in &items {
                self.newline(ind + 1);
                self.list_item(it, ind + 1);
            }
            self.newline(ind);
        } else {
            self.item(o + 1..c, ind);
        }
        self.token(c, ind);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(s: &str) -> String {
        format(s, Dialect::Postgres).expect("formats successfully")
    }

    #[test]
    fn clauses_on_new_lines() {
        assert_eq!(fmt("select id, name from users where id = 1 order by name"), "select id, name\nfrom users\nwhere id = 1\norder by name");
        assert_eq!(
            fmt("SELECT u.id FROM users u LEFT JOIN orders o ON o.user_id = u.id WHERE o.total > 10 GROUP BY u.id HAVING count(*) > 1 LIMIT 5"),
            "SELECT u.id\nFROM users u\nLEFT JOIN orders o ON o.user_id = u.id\nWHERE o.total > 10\nGROUP BY u.id\nHAVING count(*) > 1\nLIMIT 5"
        );
    }

    #[test]
    fn long_lists_and_conditions_break() {
        let src = "SELECT customer_id, first_name, last_name, email, phone_number, created_at, updated_at, last_login_at, status FROM customers WHERE status = 'active' AND created_at > now() - interval '30 days' AND email LIKE '%@example.com' AND phone_number IS NOT NULL";
        assert_eq!(
            fmt(src),
            "SELECT\n    customer_id,\n    first_name,\n    last_name,\n    email,\n    phone_number,\n    created_at,\n    updated_at,\n    last_login_at,\n    status\nFROM customers\nWHERE status = 'active'\n    AND created_at > now() - interval '30 days'\n    AND email LIKE '%@example.com'\n    AND phone_number IS NOT NULL"
        );
        // AND inside BETWEEN is not broken onto a new line
        let src =
            "SELECT 1 FROM t WHERE a BETWEEN 1 AND 2 AND b = 3 AND ccccccccccccccccccccccccccccccccc = 4 AND dddddddddddddddddddddddddddddddd = 5";
        assert!(fmt(src).contains("WHERE a BETWEEN 1 AND 2\n    AND b = 3"), "{}", fmt(src));
    }

    #[test]
    fn subqueries_indent() {
        assert_eq!(fmt("select * from (select id from t) s"), "select *\nfrom (select id from t) s");
        let src = "SELECT * FROM users WHERE id IN (SELECT user_id FROM orders WHERE total > 100 AND created_at > '2024-01-01' GROUP BY user_id)";
        assert_eq!(
            fmt(src),
            "SELECT *\nFROM users\nWHERE id IN (\n    SELECT user_id\n    FROM orders\n    WHERE total > 100 AND created_at > '2024-01-01'\n    GROUP BY user_id\n)"
        );
    }

    #[test]
    fn dml_statements() {
        assert_eq!(fmt("insert into t (a, b) values (1, 2)"), "insert into t (a, b)\nvalues (1, 2)");
        assert_eq!(fmt("update t set a = 1, b = 2 where id = 3"), "update t\nset a = 1, b = 2\nwhere id = 3");
        assert_eq!(fmt("delete from t where id = 3"), "delete from t\nwhere id = 3");
        assert_eq!(
            fmt("with x as (select 1 as a) select a from x union all select 2"),
            "with x as (select 1 as a)\nselect a\nfrom x\nunion all\nselect 2"
        );
        assert_eq!(
            fmt("insert into t (id, a) values (1, 2) on conflict (id) do update set a = excluded.a"),
            "insert into t (id, a)\nvalues (1, 2)\non conflict (id)\ndo update\nset a = excluded.a"
        );
    }

    #[test]
    fn keeps_tokens_and_glued_parts() {
        // no space appears inside x::int, :name, N'…', etc.
        let src = "SELECT x::int, :name, a<>b, E'\\n' FROM t WHERE c=1";
        assert_eq!(fmt(src), "SELECT x::int, :name, a<>b, E'\\n'\nFROM t\nWHERE c=1");
        // extra spaces around parentheses and commas are removed
        assert_eq!(fmt("SELECT count( * ) , max ( x ) FROM t"), "SELECT count(*), max (x)\nFROM t");
    }

    #[test]
    fn comments_stay() {
        assert_eq!(fmt("SELECT a, -- первая\n b FROM t"), "SELECT\n    a, -- первая\n    b\nFROM t");
        assert_eq!(fmt("SELECT a\n-- откуда\nFROM t"), "SELECT a\n-- откуда\nFROM t");
        assert_eq!(fmt("SELECT a FROM t -- хвост\nWHERE x = 1"), "SELECT a\nFROM t -- хвост\nWHERE x = 1");
    }

    #[test]
    fn statements_stay_separate() {
        let src = "select 1;\nselect 2\n\n-- третий\n  select a from t where b = 1;";
        assert_eq!(fmt(src), "select 1;\nselect 2\n\n-- третий\n  select a\n  from t\n  where b = 1;");
    }

    #[test]
    fn ddl_and_blocks() {
        let src = "CREATE TABLE accounts (id bigint PRIMARY KEY, owner_name text NOT NULL, email text UNIQUE, balance numeric(12, 2) DEFAULT 0)";
        assert_eq!(
            fmt(src),
            "CREATE TABLE accounts (\n    id bigint PRIMARY KEY,\n    owner_name text NOT NULL,\n    email text UNIQUE,\n    balance numeric(12, 2) DEFAULT 0\n)"
        );
        // do not touch the function body
        let f = "CREATE FUNCTION f() RETURNS int AS $$\n  select   1\n$$ LANGUAGE sql";
        assert_eq!(fmt(f), f);
        // GRANT SELECT is not a SELECT clause
        assert_eq!(fmt("GRANT SELECT, INSERT ON t TO bob"), "GRANT SELECT, INSERT ON t TO bob");
        // ON DELETE in DDL is not DELETE
        assert_eq!(
            fmt("ALTER TABLE a ADD FOREIGN KEY (b) REFERENCES c (d) ON DELETE CASCADE"),
            "ALTER TABLE a ADD FOREIGN KEY (b) REFERENCES c (d) ON DELETE CASCADE"
        );
    }

    #[test]
    fn idempotent() {
        for src in [
            "SELECT customer_id, first_name, last_name, email, phone_number, created_at, updated_at, status FROM customers WHERE status = 'active' AND x = 1",
            "SELECT * FROM users WHERE id IN (SELECT user_id FROM orders WHERE total > 100 AND created_at > '2024-01-01' GROUP BY user_id)",
            "select a, -- c\n b from t join u on u.id = t.id where x between 1 and 2",
        ] {
            let once = fmt(src);
            assert_eq!(fmt(&once), once);
        }
    }

    #[test]
    fn extracts_and_functions_are_not_clauses() {
        assert_eq!(
            fmt("SELECT extract(year FROM ts), substring(s FROM 2 FOR 3) FROM t"),
            "SELECT extract(year FROM ts), substring(s FROM 2 FOR 3)\nFROM t"
        );
    }
}
