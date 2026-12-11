//! Text search — in the script and in result cells: case-sensitive or not, whole words,
//! regular expressions. Matches are byte ranges in the string.

use regex::{Regex, RegexBuilder};
use std::ops::Range;

/// Stop searching after this many matches: the counter shows "10000+", highlighting and navigation use the matches found.
pub const MAX_MATCHES: usize = 10_000;

/// Search options (the toggles in the search bar).
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash, Debug)]
pub struct FindOpts {
    /// Match case
    pub case: bool,
    /// Whole words only
    pub word: bool,
    /// Query is a regular expression
    pub regex: bool,
}

pub struct Matcher {
    re: Regex,
    word: bool,
    regex: bool,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Matcher {
    /// `Ok(None)` — the query is empty, nothing to search for; `Err` — an error in the regular expression.
    pub fn new(query: &str, o: FindOpts) -> Result<Option<Self>, String> {
        if query.is_empty() {
            return Ok(None);
        }
        let pattern = if o.regex { query.to_string() } else { regex::escape(query) };
        let re = RegexBuilder::new(&pattern).case_insensitive(!o.case).multi_line(true).size_limit(1 << 22).build().map_err(|e| e.to_string())?;
        Ok(Some(Self { re, word: o.word, regex: o.regex }))
    }

    /// Match `m` is a separate word: at an edge where it starts or ends with a letter or digit,
    /// there are no other letters or digits ("id" is not found inside "user_id"). An edge made of a punctuation character ("(id") is not checked.
    fn whole_word(hay: &str, m: &Range<usize>) -> bool {
        let s = &hay[m.clone()];
        let first = s.chars().next().is_some_and(is_word);
        let last = s.chars().next_back().is_some_and(is_word);
        let before = hay[..m.start].chars().next_back().is_some_and(is_word);
        let after = hay[m.end..].chars().next().is_some_and(is_word);
        !(first && before) && !(last && after)
    }

    /// The next match starting no earlier than `from`. Empty matches (`^`, `a*`) are skipped.
    fn next_from(&self, hay: &str, mut from: usize) -> Option<Range<usize>> {
        while from <= hay.len() {
            let m = self.re.find_at(hay, from)?;
            let r = m.range();
            if !r.is_empty() && (!self.word || Self::whole_word(hay, &r)) {
                return Some(r);
            }
            // from the character after the start of the rejected match: a suitable match may start inside it
            from = r.start + hay[r.start..].chars().next().map_or(1, char::len_utf8);
        }
        None
    }

    /// All matches in order, without overlaps; at most `limit`.
    pub fn find_all(&self, hay: &str, limit: usize) -> Vec<Range<usize>> {
        let mut out = Vec::new();
        let mut from = 0;
        while out.len() < limit
            && let Some(r) = self.next_from(hay, from)
        {
            from = r.end;
            out.push(r);
        }
        out
    }

    pub fn is_match(&self, hay: &str) -> bool {
        self.next_from(hay, 0).is_some()
    }

    /// Replacement text for match `m`: for a regular expression, `$1` and `${name}` expand to groups.
    pub fn replacement(&self, hay: &str, m: &Range<usize>, with: &str) -> String {
        if !self.regex {
            return with.to_string();
        }
        match self.re.captures_at(hay, m.start).filter(|c| c.get(0).is_some_and(|g| g.range() == *m)) {
            Some(caps) => {
                let mut dst = String::new();
                caps.expand(with, &mut dst);
                dst
            }
            None => with.to_string(),
        }
    }
}

/// Index of the match to continue searching from, starting at position `at`: the first one that starts
/// no earlier than it, or the first one in the text if there is none (wrap-around search).
pub fn first_at_or_after(matches: &[Range<usize>], at: usize) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    Some(matches.partition_point(|m| m.start < at) % matches.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find<'a>(q: &str, o: FindOpts, hay: &'a str) -> Vec<&'a str> {
        let m = Matcher::new(q, o).unwrap().unwrap();
        m.find_all(hay, MAX_MATCHES).into_iter().map(|r| &hay[r]).collect()
    }

    const PLAIN: FindOpts = FindOpts { case: false, word: false, regex: false };

    #[test]
    fn plain_search_ignores_case_and_escapes_specials() {
        assert_eq!(find("select", PLAIN, "SELECT 1; select 2; Selection"), ["SELECT", "select", "Select"]);
        assert_eq!(find("a.b(", PLAIN, "a.b( axb("), ["a.b("], "the dot and the parenthesis are ordinary characters");
        assert_eq!(find("ПРИВЕТ", PLAIN, "привет Привет"), ["привет", "Привет"], "Cyrillic case");
        let case = FindOpts { case: true, ..PLAIN };
        assert_eq!(find("Id", case, "id Id ID"), ["Id"]);
    }

    #[test]
    fn whole_words_skip_parts_of_identifiers() {
        let w = FindOpts { word: true, ..PLAIN };
        assert_eq!(find("id", w, "id user_id idx (id) id2 ид"), ["id", "id"]);
        // an edge made of a punctuation character is not checked: "(id" is also found after a function name
        assert_eq!(find("(id", w, "count(id) (idx"), ["(id"]);
        // a rejected match does not hide a suitable match starting inside it
        assert_eq!(find("aa", w, "aaa aa"), ["aa"]);
    }

    #[test]
    fn regex_groups_and_errors() {
        let re = FindOpts { regex: true, ..PLAIN };
        assert_eq!(find(r"\d+", re, "a1 b22 c"), ["1", "22"]);
        assert_eq!(find("^sel", re, "select\n  sel\nsel"), ["sel", "sel"], "^ is the start of each line");
        assert_eq!(find("x*", re, "abc"), Vec::<&str>::new(), "empty matches do not count");
        assert!(Matcher::new("(", re).is_err());
        assert!(Matcher::new("", re).unwrap().is_none());
        let m = Matcher::new(r"(\w+)@(\w+)", re).unwrap().unwrap();
        let hay = "mail: bob@host";
        let r = m.find_all(hay, 10)[0].clone();
        assert_eq!(m.replacement(hay, &r, "$2.$1"), "host.bob");
        let plain = Matcher::new("bob", PLAIN).unwrap().unwrap();
        assert_eq!(plain.replacement(hay, &(6..9), "$1"), "$1", "without regular expressions, $ is an ordinary character");
    }

    #[test]
    fn limit_and_wraparound() {
        let m = Matcher::new("a", PLAIN).unwrap().unwrap();
        assert_eq!(m.find_all("aaaa", 3).len(), 3);
        let ms = m.find_all("a-a-a", 10);
        assert_eq!(first_at_or_after(&ms, 0), Some(0));
        assert_eq!(first_at_or_after(&ms, 1), Some(1));
        assert_eq!(first_at_or_after(&ms, 5), Some(0), "after the last one, back to the beginning");
        assert_eq!(first_at_or_after(&[], 0), None);
    }
}
