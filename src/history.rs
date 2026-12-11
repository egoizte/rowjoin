//! Console query history (Ctrl+Alt+E): what was executed, on which connection and when.
//!
//! Stored in a separate file next to the settings (`history.jsonl`, one record per line): a new record
//! is appended at the end, and the file is rewritten in full only when it grows to twice the limit.
//! The same query on the same connection is stored once — repeating it moves it to the top.

use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::PathBuf;

/// How many entries to keep.
pub const MAX: usize = 1000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// Execution time, Unix seconds
    pub t: i64,
    /// Connection number and its name at execution time
    pub conn: u64,
    pub conn_name: String,
    pub sql: String,
}

#[derive(Default)]
pub struct History {
    /// Oldest first
    pub entries: Vec<Entry>,
    /// `None`: in memory only (tests)
    path: Option<PathBuf>,
    /// Lines in the file (including duplicates, which collapse on read)
    lines: usize,
}

impl History {
    pub fn load(path: Option<PathBuf>) -> Self {
        let mut lines = 0;
        let mut entries: Vec<Entry> = Vec::new();
        if let Some(text) = path.as_ref().and_then(|p| std::fs::read_to_string(p).ok()) {
            for line in text.lines().filter(|l| !l.trim().is_empty()) {
                lines += 1;
                if let Ok(e) = serde_json::from_str::<Entry>(line) {
                    entries.retain(|x| !(x.conn == e.conn && x.sql == e.sql));
                    entries.push(e);
                }
            }
        }
        if entries.len() > MAX {
            entries.drain(..entries.len() - MAX);
        }
        let mut h = Self { entries, path, lines };
        if h.lines > 2 * MAX {
            h.rewrite();
        }
        h
    }

    /// Records an executed query.
    pub fn add(&mut self, conn: u64, conn_name: &str, sql: &str) {
        let sql = sql.trim();
        if sql.is_empty() {
            return;
        }
        let e = Entry { t: chrono::Utc::now().timestamp(), conn, conn_name: conn_name.to_string(), sql: sql.to_string() };
        self.entries.retain(|x| !(x.conn == conn && x.sql == sql));
        self.entries.push(e.clone());
        if self.entries.len() > MAX {
            self.entries.drain(..self.entries.len() - MAX);
        }
        self.append(&e);
        if self.lines > 2 * MAX {
            self.rewrite();
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.rewrite();
    }

    fn append(&mut self, e: &Entry) {
        let Some(path) = &self.path else { return };
        let Ok(line) = serde_json::to_string(e) else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        // History isn't worth disrupting work: if it fails to save, it stays in memory until exit
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path)
            && writeln!(f, "{line}").is_ok()
        {
            self.lines += 1;
        }
    }

    fn rewrite(&mut self) {
        let Some(path) = &self.path else { return };
        let text: String = self.entries.iter().filter_map(|e| serde_json::to_string(e).ok()).map(|l| l + "\n").collect();
        if crate::scripts::write(path, &text).is_ok() {
            self.lines = self.entries.len();
        }
    }
}

/// Entry time for the list: today shows hours and minutes, otherwise the date too.
pub fn when(t: i64) -> String {
    let Some(dt) = chrono::DateTime::from_timestamp(t, 0) else { return String::new() };
    let local = dt.with_timezone(&chrono::Local);
    if local.date_naive() == chrono::Local::now().date_naive() {
        local.format("%H:%M").to_string()
    } else {
        local.format("%d.%m.%Y %H:%M").to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rowjoin-history-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("history.jsonl")
    }

    #[test]
    fn adds_dedups_and_reloads() {
        let path = temp("reload");
        let mut h = History::load(Some(path.clone()));
        h.add(1, "local", "select 1");
        h.add(1, "local", "select 2");
        h.add(2, "prod", "select 1");
        h.add(1, "local", " select 1 ");
        let sqls: Vec<(u64, &str)> = h.entries.iter().map(|e| (e.conn, e.sql.as_str())).collect();
        assert_eq!(sqls, [(1, "select 2"), (2, "select 1"), (1, "select 1")], "a repeat moves to the top, another connection is kept separate");
        let back = History::load(Some(path.clone()));
        assert_eq!(back.entries, h.entries, "the file is read in the same order, duplicates collapse");
        let mut back = back;
        back.clear();
        assert!(History::load(Some(path.clone())).entries.is_empty());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn compacts_when_file_grows() {
        let path = temp("compact");
        let mut h = History::load(Some(path.clone()));
        for i in 0..(2 * MAX + 5) {
            h.add(1, "c", &format!("select {}", i % (MAX + 10)));
        }
        assert!(h.entries.len() <= MAX);
        let lines = std::fs::read_to_string(&path).unwrap().lines().count();
        assert!(lines <= 2 * MAX, "file rewritten: {lines} lines");
        let back = History::load(Some(path.clone()));
        assert_eq!(back.entries.last().map(|e| e.sql.clone()), h.entries.last().map(|e| e.sql.clone()));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
