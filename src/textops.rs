//! Keyboard editing of SQL editor text, as in an IDE: comments (Ctrl+/, Ctrl+Shift+/),
//! lines (duplicate, delete, move), paired brackets and quotes, case, selection extension.
//!
//! The functions are pure: they take text and a selection and return new text and a selection. Positions are bytes.

use crate::sql::{self, Dialect, Tok, Token};
use std::ops::Range;

/// Selection: `anchor` is where the selection started, `head` is where the caret is. Empty means just a caret.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sel {
    pub anchor: usize,
    pub head: usize,
}

impl Sel {
    pub fn caret(p: usize) -> Self {
        Self { anchor: p, head: p }
    }
    pub fn range(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }
    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }
}

/// The new text and selection after an edit.
#[derive(Debug, PartialEq)]
pub struct Change {
    pub text: String,
    pub sel: Sel,
}

/// Start of the line containing byte `p`.
pub fn line_start(text: &str, p: usize) -> usize {
    text[..p].rfind('\n').map_or(0, |i| i + 1)
}

/// End of the line containing byte `p` (the `\n` position or the end of the text).
pub fn line_end(text: &str, p: usize) -> usize {
    text[p..].find('\n').map_or(text.len(), |i| p + i)
}

/// Lines under the selection: from the start of the first to the end of the last (without `\n`).
/// A selection ending at the very start of a line does not include that line.
fn covered_lines(text: &str, sel: Sel) -> Range<usize> {
    let r = sel.range();
    let end = if r.end > r.start && line_start(text, r.end) == r.end { r.end - 1 } else { r.end };
    line_start(text, r.start)..line_end(text, end)
}

/// Line starts of the range `lines` (from `covered_lines`).
fn line_starts(text: &str, lines: &Range<usize>) -> Vec<usize> {
    let mut out = vec![lines.start];
    out.extend(text[lines.start..lines.end].match_indices('\n').map(|(i, _)| lines.start + i + 1));
    out
}

/// Character index in the line (column) for byte `p`.
fn column(text: &str, p: usize) -> usize {
    text[line_start(text, p)..p].chars().count()
}

/// Byte of column `col` in the line starting at `ls` (no further than the end of the line).
fn at_column(text: &str, ls: usize, col: usize) -> usize {
    let le = line_end(text, ls);
    text[ls..le].char_indices().nth(col).map_or(le, |(i, _)| ls + i)
}

/// Position after the replacements. An insertion exactly at the position shifts it right, except for `left` — the start of the selection:
/// this way the selection captures text inserted at its edges (e.g. `/*` and `*/` around the selection).
fn map_pos(edits: &[(Range<usize>, String)], p: usize, left: bool) -> usize {
    let mut delta = 0isize;
    for (r, s) in edits {
        let insert_here = r.start == r.end && p == r.start;
        if p >= r.end && !(insert_here && left) {
            delta += s.len() as isize - r.len() as isize;
        } else if p > r.start {
            return (r.start as isize + delta) as usize + (p - r.start).min(s.len());
        } else {
            break;
        }
    }
    (p as isize + delta) as usize
}

/// Applies the replacements (in increasing order, without overlaps) and shifts the selection along with them.
fn apply(text: &str, edits: &[(Range<usize>, String)], sel: Sel) -> Change {
    let mut out = String::with_capacity(text.len() + 16);
    let mut last = 0;
    for (r, s) in edits {
        out.push_str(&text[last..r.start]);
        out.push_str(s);
        last = r.end;
    }
    out.push_str(&text[last..]);
    let sel = if sel.is_empty() {
        Sel::caret(map_pos(edits, sel.head, false))
    } else {
        let r = sel.range();
        let (a, b) = (map_pos(edits, r.start, true), map_pos(edits, r.end, false));
        if sel.anchor <= sel.head { Sel { anchor: a, head: b } } else { Sel { anchor: b, head: a } }
    };
    Change { text: out, sel }
}

/// Line indentation (spaces and tabs).
fn indent_len(line: &str) -> usize {
    line.len() - line.trim_start_matches([' ', '\t']).len()
}

/// Ctrl+/: comment out the lines under the selection (`-- ` at the common indentation) or, if all of them
/// are commented out, uncomment them. Without a selection the caret moves to the next line —
/// pressing Ctrl+/ again comments out consecutive lines.
pub fn toggle_line_comment(text: &str, sel: Sel, d: Dialect) -> Change {
    let lines = covered_lines(text, sel);
    let info: Vec<(usize, usize)> = line_starts(text, &lines)
        .into_iter()
        .map(|s| {
            let e = line_end(text, s);
            (s, s + indent_len(&text[s..e]))
        })
        .collect();
    let blank = |&(s, ind): &(usize, usize)| ind == line_end(text, s);
    let filled: Vec<(usize, usize)> = info.iter().copied().filter(|l| !blank(l)).collect();
    let marker = |at: usize| -> Option<usize> {
        let rest = &text[at..];
        if rest.starts_with("--") {
            Some(2)
        } else if d == Dialect::MySql && rest.starts_with('#') {
            Some(1)
        } else {
            None
        }
    };
    let mut edits = Vec::new();
    if !filled.is_empty() && filled.iter().all(|&(_, ind)| marker(ind).is_some()) {
        for &(s, ind) in &filled {
            let mut end = ind + marker(ind).unwrap_or(0);
            if text[end..line_end(text, s)].starts_with(' ') {
                end += 1;
            }
            edits.push((ind..end, String::new()));
        }
    } else {
        let targets = if filled.is_empty() { info } else { filled };
        let common = targets.iter().map(|&(s, ind)| ind - s).min().unwrap_or(0);
        for &(s, _) in &targets {
            edits.push((s + common..s + common, "-- ".to_string()));
        }
    }
    let mut ch = apply(text, &edits, sel);
    if sel.is_empty() {
        let le = line_end(&ch.text, ch.sel.head);
        if le < ch.text.len() {
            ch.sel = Sel::caret(at_column(&ch.text, le + 1, column(text, sel.head)));
        }
    }
    ch
}

/// Ctrl+Shift+/: wrap the selection in `/* */` (or remove such a wrapper); without a selection,
/// remove the block comment under the caret or insert an empty `/**/` with the caret inside.
pub fn toggle_block_comment(text: &str, sel: Sel, d: Dialect) -> Change {
    let r = sel.range();
    if !r.is_empty() {
        let s = &text[r.clone()];
        let a = r.start + (s.len() - s.trim_start().len());
        let b = r.end - (s.len() - s.trim_end().len());
        let inner = &text[a..b];
        if inner.len() >= 4 && inner.starts_with("/*") && inner.ends_with("*/") {
            return apply(text, &[(a..a + 2, String::new()), (b - 2..b, String::new())], sel);
        }
        return apply(text, &[(r.start..r.start, "/*".into()), (r.end..r.end, "*/".into())], sel);
    }
    let p = sel.head;
    let toks = sql::tokenize(text, d);
    if let Some(t) = toks.iter().find(|t| t.kind == Tok::BlockComment && t.start < p && p < t.end) {
        let mut edits = vec![(t.start..t.start + 2, String::new())];
        if t.end - t.start >= 4 && text[t.start..t.end].ends_with("*/") {
            edits.push((t.end - 2..t.end, String::new()));
        }
        return apply(text, &edits, sel);
    }
    let mut ch = apply(text, &[(p..p, "/**/".into())], sel);
    ch.sel = Sel::caret(p + 2);
    ch
}

/// Ctrl+D: duplicate the line (the caret moves to the copy) or the selection (the copy is selected).
pub fn duplicate(text: &str, sel: Sel) -> Change {
    let r = sel.range();
    let mut out = text.to_string();
    if !r.is_empty() {
        let copy = text[r.clone()].to_string();
        out.insert_str(r.end, &copy);
        return Change { text: out, sel: Sel { anchor: r.end, head: r.end + copy.len() } };
    }
    let lines = covered_lines(text, sel);
    let block = text[lines.clone()].to_string();
    out.insert_str(lines.end, &format!("\n{block}"));
    Change { text: out, sel: Sel::caret(sel.head + block.len() + 1) }
}

/// Ctrl+Y: delete the lines under the selection. The caret stays in the same column.
pub fn delete_lines(text: &str, sel: Sel) -> Change {
    let lines = covered_lines(text, sel);
    let col = column(text, sel.head);
    let (a, b) = if lines.end < text.len() {
        (lines.start, lines.end + 1)
    } else if lines.start > 0 {
        (lines.start - 1, lines.end)
    } else {
        (0, text.len())
    };
    let mut out = text.to_string();
    out.replace_range(a..b, "");
    let ls = line_start(&out, a.min(out.len()));
    let p = at_column(&out, ls, col);
    Change { text: out, sel: Sel::caret(p) }
}

/// Alt+Shift+↑/↓: move the lines under the selection one line up or down.
pub fn move_lines(text: &str, sel: Sel, up: bool) -> Option<Change> {
    let lines = covered_lines(text, sel);
    let block = &text[lines.clone()];
    let mut out = text.to_string();
    if up {
        if lines.start == 0 {
            return None;
        }
        let prev_start = line_start(text, lines.start - 1);
        let prev = &text[prev_start..lines.start - 1];
        let shift = prev.len() + 1;
        out.replace_range(prev_start..lines.end, &format!("{block}\n{prev}"));
        Some(Change { text: out, sel: Sel { anchor: sel.anchor - shift, head: sel.head - shift } })
    } else {
        if lines.end >= text.len() {
            return None;
        }
        let next_end = line_end(text, lines.end + 1);
        let next = &text[lines.end + 1..next_end];
        let shift = next.len() + 1;
        out.replace_range(lines.start..next_end, &format!("{next}\n{block}"));
        // last line without a newline: the position after the block cannot go past the end of the text
        let len = out.len();
        Some(Change { text: out, sel: Sel { anchor: (sel.anchor + shift).min(len), head: (sel.head + shift).min(len) } })
    }
}

/// The word (a name, a number, a quoted name) under the caret or right next to it.
pub fn word_at(text: &str, p: usize, d: Dialect) -> Option<Range<usize>> {
    let toks = sql::tokenize(text, d);
    let wordy = |t: &&Token| matches!(t.kind, Tok::Word | Tok::QuotedIdent | Tok::Number);
    toks.iter().filter(wordy).find(|t| t.start <= p && p <= t.end).map(|t| t.start..t.end)
}

/// Ctrl+Shift+U: toggle the case of the selection (or the word under the caret): lowercase letters present — to upper case, otherwise to lower case.
pub fn toggle_case(text: &str, sel: Sel, d: Dialect) -> Option<Change> {
    let r = if sel.is_empty() { word_at(text, sel.head, d)? } else { sel.range() };
    let s = &text[r.clone()];
    let new = if s.chars().any(char::is_lowercase) { s.to_uppercase() } else { s.to_lowercase() };
    if new == s {
        return None;
    }
    let mut out = text.to_string();
    out.replace_range(r.clone(), &new);
    let end = r.start + new.len();
    let sel = if sel.is_empty() {
        Sel::caret(if new.len() == s.len() { sel.head } else { end })
    } else if sel.anchor <= sel.head {
        Sel { anchor: r.start, head: end }
    } else {
        Sel { anchor: end, head: r.start }
    };
    Some(Change { text: out, sel })
}

/// Range without whitespace at the edges.
fn trimmed(text: &str, r: Range<usize>) -> Range<usize> {
    let s = &text[r.clone()];
    let a = r.start + (s.len() - s.trim_start().len());
    let b = r.end - (s.len() - s.trim_end().len());
    if a <= b { a..b } else { r.start..r.start }
}

/// Ctrl+W: the next larger "meaningful" selection encompassing the current one:
/// word → dotted name → line contents → list item → parenthesized contents → parentheses → statement → whole text.
pub fn extend_selection(text: &str, sel: Sel, d: Dialect) -> Option<Sel> {
    let r = sel.range();
    let toks = sql::tokenize(text, d);
    let covers = |c: &Range<usize>| c.start <= r.start && r.end <= c.end;
    let mut cands: Vec<Range<usize>> = Vec::new();
    for t in &toks {
        if t.kind == Tok::Space || (r.is_empty() && t.kind == Tok::Punct) {
            continue;
        }
        let tr = t.start..t.end;
        if !covers(&tr) {
            continue;
        }
        if matches!(t.kind, Tok::Str | Tok::QuotedIdent) && t.end - t.start >= 2 {
            let q = text.as_bytes()[t.start];
            let closed = text.as_bytes()[t.end - 1] == if q == b'$' { b'$' } else { q };
            if closed && q != b'$' && q != b'e' && q != b'E' {
                cands.push(t.start + 1..t.end - 1);
            }
        }
        cands.push(tr);
    }
    // dotted names: schema.table.column
    let mut i = 0;
    while i < toks.len() {
        if matches!(toks[i].kind, Tok::Word | Tok::QuotedIdent) {
            let start = toks[i].start;
            let mut j = i;
            while j + 2 < toks.len()
                && toks[j + 1].kind == Tok::Punct
                && &text[toks[j + 1].start..toks[j + 1].end] == "."
                && toks[j + 1].start == toks[j].end
                && matches!(toks[j + 2].kind, Tok::Word | Tok::QuotedIdent | Tok::Punct)
                && toks[j + 2].start == toks[j + 1].end
            {
                j += 2;
            }
            if j > i {
                cands.push(start..toks[j].end);
            }
            i = j + 1;
        } else {
            i += 1;
        }
    }
    // parentheses, their contents, and list items inside them
    // (opening position, start of the current item, start of the function name right before the parenthesis)
    let mut stack: Vec<(usize, usize, Option<usize>)> = Vec::new();
    for (k, t) in toks.iter().enumerate() {
        if t.kind != Tok::Punct {
            continue;
        }
        match &text[t.start..t.end] {
            "(" | "[" | "{" => {
                let call = k.checked_sub(1).map(|j| &toks[j]).filter(|w| w.kind == Tok::Word && w.end == t.start).map(|w| w.start);
                stack.push((t.start, t.end, call));
            }
            "," => {
                if let Some(top) = stack.last_mut() {
                    cands.push(trimmed(text, top.1..t.start));
                    top.1 = t.end;
                }
            }
            ")" | "]" | "}" => {
                if let Some((open, item, call)) = stack.pop() {
                    if item > open + 1 {
                        cands.push(trimmed(text, item..t.start));
                    }
                    cands.push(trimmed(text, open + 1..t.start));
                    cands.push(open..t.end);
                    if let Some(c) = call {
                        cands.push(c..t.end);
                    }
                }
            }
            _ => {}
        }
    }
    for s in sql::split(text, d) {
        cands.push(s.start..s.end);
    }
    cands.push(trimmed(text, 0..text.len()));
    cands.push(0..text.len());
    let best = cands.into_iter().filter(|c| covers(c) && c.len() > r.len()).min_by_key(|c| c.len())?;
    Some(if sel.anchor <= sel.head { Sel { anchor: best.start, head: best.end } } else { Sel { anchor: best.end, head: best.start } })
}

/// The bracket at the caret (right after it, otherwise right before it) and its match (`None` — there is none).
pub fn bracket_pair(text: &str, p: usize, d: Dialect) -> Option<(usize, Option<usize>)> {
    let toks = sql::tokenize(text, d);
    let br: Vec<(usize, u8)> = toks
        .iter()
        .filter(|t| t.kind == Tok::Punct && matches!(text.as_bytes()[t.start], b'(' | b')' | b'[' | b']' | b'{' | b'}'))
        .map(|t| (t.start, text.as_bytes()[t.start]))
        .collect();
    let idx = br.iter().position(|&(s, _)| s == p).or_else(|| br.iter().position(|&(s, _)| s + 1 == p))?;
    let (pos, c) = br[idx];
    let (open, close) = match c {
        b'(' | b')' => (b'(', b')'),
        b'[' | b']' => (b'[', b']'),
        _ => (b'{', b'}'),
    };
    let mut depth = 0i32;
    let found = if c == open {
        br[idx..].iter().find(|&&(_, x)| {
            depth += i32::from(x == open) - i32::from(x == close);
            depth == 0
        })
    } else {
        br[..=idx].iter().rev().find(|&&(_, x)| {
            depth += i32::from(x == close) - i32::from(x == open);
            depth == 0
        })
    };
    Some((pos, found.map(|&(s, _)| s)))
}

fn closing(open: char) -> char {
    match open {
        '(' => ')',
        '[' => ']',
        '{' => '}',
        q => q,
    }
}

/// The caret is inside a string, a quoted name, or a comment (not at their edge).
fn inside_literal(toks: &[Token], text: &str, p: usize) -> bool {
    toks.iter().any(|t| match t.kind {
        Tok::Str | Tok::QuotedIdent | Tok::BlockComment => t.start < p && p < t.end,
        // a line comment extends to the end of the line: a caret at its end is also inside
        Tok::LineComment => t.start < p && p <= t.end && !text[t.start..p].contains('\n'),
        _ => false,
    })
}

/// A character `ch` was typed: paired brackets and quotes. `None` — ordinary input (the editor inserts the character itself).
/// - `(`, `[`, `{`, and a quote before a space, the end of a line, or a closing bracket are inserted as a pair;
/// - with a selection, they wrap it;
/// - a closing character before the same closing character simply steps over it.
pub fn type_char(text: &str, sel: Sel, ch: char, d: Dialect) -> Option<Change> {
    let quote = match ch {
        '\'' | '"' => true,
        '`' => d != Dialect::Postgres,
        '(' | '[' | '{' | ')' | ']' | '}' => false,
        _ => return None,
    };
    let r = sel.range();
    let opens = quote || matches!(ch, '(' | '[' | '{');
    if !r.is_empty() {
        if !opens {
            return None;
        }
        let close = closing(ch).to_string();
        return Some(apply(text, &[(r.start..r.start, ch.to_string()), (r.end..r.end, close)], sel));
    }
    let p = sel.head;
    let toks = sql::tokenize(text, d);
    let next = text[p..].chars().next();
    let prev = text[..p].chars().next_back();
    let insert_pair = |p: usize| {
        let mut out = text.to_string();
        out.insert(p, ch);
        out.insert(p + ch.len_utf8(), closing(ch));
        Some(Change { text: out, sel: Sel::caret(p + ch.len_utf8()) })
    };
    let step_over = || Some(Change { text: text.to_string(), sel: Sel::caret(p + ch.len_utf8()) });
    let free_after = next.is_none_or(|c| c.is_whitespace() || matches!(c, ')' | ']' | '}' | ',' | ';'));
    if quote {
        // caret before the closing quote of its own string
        if next == Some(ch) && toks.iter().any(|t| matches!(t.kind, Tok::Str | Tok::QuotedIdent) && t.start < p && t.end == p + ch.len_utf8()) {
            return step_over();
        }
        if inside_literal(&toks, text, p) {
            return None;
        }
        let glued = prev.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == ch);
        return if !glued && free_after { insert_pair(p) } else { None };
    }
    if inside_literal(&toks, text, p) {
        return None;
    }
    if matches!(ch, '(' | '[' | '{') {
        return if free_after { insert_pair(p) } else { None };
    }
    // closing: step over the same character if the statement has at least as many closing brackets as opening ones
    if next != Some(ch) {
        return None;
    }
    let open = match ch {
        ')' => '(',
        ']' => '[',
        _ => '{',
    };
    let stmts = sql::split(text, d);
    let scope = sql::statement_at(text, &stmts, p).map_or(0..text.len(), |s| s.start..s.end.max(p + 1));
    let (mut opened, mut closed) = (0, 0);
    for t in toks.iter().filter(|t| t.kind == Tok::Punct && t.start >= scope.start && t.end <= scope.end) {
        let c = text.as_bytes()[t.start] as char;
        opened += usize::from(c == open);
        closed += usize::from(c == ch);
    }
    if closed >= opened { step_over() } else { None }
}

/// Backspace between a pair: `(|)`, `'|'`, etc. — both characters are deleted.
pub fn backspace_pair(text: &str, sel: Sel) -> Option<Change> {
    if !sel.is_empty() {
        return None;
    }
    let p = sel.head;
    let prev = text[..p].chars().next_back()?;
    let next = text[p..].chars().next()?;
    let pair = matches!((prev, next), ('(', ')') | ('[', ']') | ('{', '}') | ('\'', '\'') | ('"', '"') | ('`', '`'));
    if !pair {
        return None;
    }
    let a = p - prev.len_utf8();
    let mut out = text.to_string();
    out.replace_range(a..p + next.len_utf8(), "");
    Some(Change { text: out, sel: Sel::caret(a) })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Text with the caret `|` or a selection `[...]` (`[` is the anchor, `]` is the head; `]...[` is a backwards selection).
    fn parse(s: &str) -> (String, Sel) {
        if let Some(c) = s.find('|') {
            return (s.replacen('|', "", 1), Sel::caret(c));
        }
        let a = s.find('[').expect("marker");
        let text = s.replacen('[', "", 1);
        let b = text.find(']').expect("marker");
        (text.replacen(']', "", 1), Sel { anchor: a.min(b), head: if a < b { b } else { a } })
    }

    fn show(c: &Change) -> String {
        let mut s = c.text.clone();
        if c.sel.is_empty() {
            s.insert(c.sel.head, '|');
        } else {
            let r = c.sel.range();
            s.insert(r.end, ']');
            s.insert(r.start, '[');
        }
        s
    }

    fn run(f: impl Fn(&str, Sel) -> Change, input: &str) -> String {
        let (t, s) = parse(input);
        show(&f(&t, s))
    }

    #[test]
    fn line_comment_toggles_and_moves_down() {
        let f = |t: &str, s| toggle_line_comment(t, s, Dialect::Postgres);
        assert_eq!(run(f, "SELECT 1|\nFROM t"), "-- SELECT 1\nFROM t|");
        assert_eq!(run(f, "SE|LECT 1\nFROM t"), "-- SELECT 1\nFR|OM t");
        assert_eq!(run(f, "-- SELECT 1|\nFROM t"), "SELECT 1\nFROM t|");
        // several lines: common indentation, blank lines untouched
        assert_eq!(run(f, "[  a\n\n    b]"), "[  -- a\n\n  --   b]");
        assert_eq!(run(f, "[  -- a\n\n  --   b]"), "[  a\n\n    b]");
        // mixed — comment them all
        assert_eq!(run(f, "[-- a\nb]"), "[-- -- a\n-- b]");
        // a selection up to the start of the next line does not include it
        assert_eq!(run(f, "[a\n]b"), "[-- a\n]b");
        // MySQL: # is also a comment
        let my = |t: &str, s| toggle_line_comment(t, s, Dialect::MySql);
        assert_eq!(run(my, "#x|"), "x|");
    }

    #[test]
    fn block_comment_wraps_and_unwraps() {
        let f = |t: &str, s| toggle_block_comment(t, s, Dialect::Postgres);
        assert_eq!(run(f, "SELECT [a, b] FROM t"), "SELECT [/*a, b*/] FROM t");
        assert_eq!(run(f, "SELECT [/*a, b*/] FROM t"), "SELECT [a, b] FROM t");
        assert_eq!(run(f, "SELECT /*a|*/ 1"), "SELECT a| 1");
        assert_eq!(run(f, "SELECT |1"), "SELECT /*|*/1");
    }

    #[test]
    fn duplicate_delete_and_move_lines() {
        assert_eq!(run(duplicate, "a\nb|c\nd"), "a\nbc\nb|c\nd");
        assert_eq!(run(duplicate, "x [ab] y"), "x ab[ab] y");
        assert_eq!(run(delete_lines, "a\nbc|d\ne"), "a\ne|");
        assert_eq!(run(delete_lines, "a\nb|"), "a|");
        assert_eq!(run(delete_lines, "on|ly"), "|");
        let up = |t: &str, s| move_lines(t, s, true).unwrap();
        let down = |t: &str, s| move_lines(t, s, false).unwrap();
        assert_eq!(run(up, "a\nb|\nc"), "b|\na\nc");
        assert_eq!(run(down, "a\nb|\nc"), "a\nc\nb|");
        // last line without a newline: the selection does not go past the end of the text
        assert_eq!(run(down, "[a\nb\n]c"), "c\n[a\nb]");
        assert!(move_lines("a\nb", Sel::caret(0), true).is_none());
        assert!(move_lines("a\nb", Sel::caret(3), false).is_none());
    }

    #[test]
    fn delete_keeps_column() {
        assert_eq!(run(delete_lines, "abc\nde|f\nghij"), "abc\ngh|ij");
    }

    #[test]
    fn case_toggles_word_or_selection() {
        let f = |t: &str, s| toggle_case(t, s, Dialect::Postgres).unwrap();
        assert_eq!(run(f, "sel|ect 1"), "SEL|ECT 1");
        assert_eq!(run(f, "SEL|ECT 1"), "sel|ect 1");
        assert_eq!(run(f, "[select x] from"), "[SELECT X] from");
    }

    #[test]
    fn extend_selection_grows_step_by_step() {
        let text = "SELECT coalesce(u.name, 'x') FROM users u";
        let p = text.find("name").unwrap() + 2;
        let mut sel = Sel::caret(p);
        let mut seen = Vec::new();
        while let Some(s) = extend_selection(text, sel, Dialect::Postgres) {
            seen.push(text[s.range()].to_string());
            sel = s;
        }
        assert_eq!(seen, ["name", "u.name", "u.name, 'x'", "(u.name, 'x')", "coalesce(u.name, 'x')", text]);
    }

    #[test]
    fn extend_selection_inside_string() {
        let text = "SELECT 'hello world'";
        let p = text.find("world").unwrap();
        let s = extend_selection(text, Sel::caret(p), Dialect::Postgres).unwrap();
        assert_eq!(&text[s.range()], "hello world");
        let s = extend_selection(text, s, Dialect::Postgres).unwrap();
        assert_eq!(&text[s.range()], "'hello world'");
    }

    #[test]
    fn brackets_pair_up() {
        let t = "f(a, (b)) )";
        assert_eq!(bracket_pair(t, 1, Dialect::Postgres), Some((1, Some(8))));
        assert_eq!(bracket_pair(t, 9, Dialect::Postgres), Some((8, Some(1))));
        assert_eq!(bracket_pair(t, 10, Dialect::Postgres), Some((10, None)));
        assert_eq!(bracket_pair("'(' x", 1, Dialect::Postgres), None, "a bracket in a string is not a bracket");
    }

    #[test]
    fn typing_pairs_and_steps_over() {
        let d = Dialect::Postgres;
        let ty = |s: &str, ch| {
            let (t, sel) = parse(s);
            type_char(&t, sel, ch, d).map(|c| show(&c))
        };
        assert_eq!(ty("SELECT count|", '(').as_deref(), Some("SELECT count(|)"));
        assert_eq!(ty("SELECT count(|)", ')').as_deref(), Some("SELECT count()|"));
        assert_eq!(ty("SELECT |x", '('), None, "before a word — ordinary input");
        assert_eq!(ty("WHERE a = |", '\'').as_deref(), Some("WHERE a = '|'"));
        assert_eq!(ty("WHERE a = 'abc|'", '\'').as_deref(), Some("WHERE a = 'abc'|"));
        assert_eq!(ty("WHERE a = 'it|s'", '\''), None, "inside a string — ordinary input");
        assert_eq!(ty("WHERE don|", '\''), None, "right next to a word — ordinary input");
        assert_eq!(ty("SELECT [a + b]", '(').as_deref(), Some("SELECT [(a + b)]"));
        assert_eq!(ty("-- note |", '('), None, "in a comment — ordinary input");
        // an extra closing bracket is not stepped over when there are more opening ones
        assert_eq!(ty("f((a|)", ')'), None);
        assert_eq!(ty("SELECT |", '`'), None, "in PostgreSQL a backtick is not a quote");
    }

    #[test]
    fn backspace_removes_empty_pair() {
        assert_eq!(backspace_pair("f(|)".replace('|', "").as_str(), Sel::caret(2)).map(|c| show(&c)).as_deref(), Some("f|"));
        assert!(backspace_pair("f(a)", Sel::caret(3)).is_none());
    }
}
