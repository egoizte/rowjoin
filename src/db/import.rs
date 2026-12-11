//! Writing import rows into a table. First all values are checked — a file error is found before the first
//! query to the DB. Then one transaction: batches of `INSERT … VALUES (…), (…)`, and on any error, stop, or
//! mismatch (the server inserted a different number of rows, MySQL sent a warning) everything is rolled back.

use super::Driver;
use crate::edit::EditCol;
use crate::export;
use crate::import::{self, Data};
use crate::sql::Dialect;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Rows and SQL bytes in one batch (MySQL 5.7 has a default max_allowed_packet of 4 MB).
const BATCH_ROWS: usize = 500;
const BATCH_BYTES: usize = 1 << 20;
/// Batch savepoint: after an error we roll back to it to find the row the server failed on.
const BATCH_SAVEPOINT: &str = "rowjoin_import";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    /// Checking values; nothing has been sent to the database yet.
    #[default]
    Check,
    Write,
    Commit,
}

#[derive(Clone, Debug, Default)]
pub struct Progress {
    pub phase: Phase,
    pub done: usize,
    pub total: usize,
}

#[derive(Clone, Debug)]
pub struct Job {
    pub schema: String,
    pub table: String,
    pub data: Arc<Data>,
    /// Fillable table columns and the file column number for each.
    pub cols: Vec<(EditCol, usize)>,
    /// Delete all rows of the table before importing — in the same transaction.
    pub clear: bool,
    pub progress: Arc<Mutex<Progress>>,
    pub cancel: Arc<AtomicBool>,
}

impl Job {
    pub fn new(schema: String, table: String, data: Arc<Data>, cols: Vec<(EditCol, usize)>, clear: bool) -> Self {
        Self { schema, table, data, cols, clear, progress: Arc::default(), cancel: Arc::default() }
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn set(&self, phase: Phase, done: usize) {
        if let Ok(mut p) = self.progress.lock() {
            *p = Progress { phase, done, total: self.data.rows.len() };
        }
    }

    /// Literals of row `i` over the fillable columns; `None` means the server will assign the value.
    fn row(&self, d: Dialect, i: usize) -> Result<Vec<Option<String>>, String> {
        self.cols
            .iter()
            .map(|(col, src)| {
                import::value(d, col, self.data.get(i, *src))
                    .map(|v| import::literal(d, col, &v))
                    .map_err(|e| t!("import-bad-value", at = self.data.at(i), column = col.name.as_str(), error = e))
            })
            .collect()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub inserted: u64,
    /// How many rows were deleted before the import (if clearing the table was requested).
    pub deleted: Option<u64>,
    /// The import ran inside the user's open transaction and is not committed yet.
    pub note: Option<String>,
}

pub fn run(drv: &mut dyn Driver, job: &Job) -> Result<Report, String> {
    let d = drv.dialect();
    let total = job.data.rows.len();
    // 1. All values — before the first query to the DB.
    for i in 0..total {
        if i % 1000 == 0 {
            if job.cancelled() {
                return Err(t!("import-stopped"));
            }
            job.set(Phase::Check, i);
        }
        job.row(d, i)?;
    }
    job.set(Phase::Write, 0);

    // 2. One transaction; if the user already opened one — a savepoint, and we do not finish it.
    let nested = drv.in_transaction().map_err(|e| t!("db-tx-state-failed", error = e))?;
    let (begin, commit, rollback) = if nested {
        let sp = super::savepoint_name();
        (format!("SAVEPOINT {sp}"), format!("RELEASE SAVEPOINT {sp}"), vec![format!("ROLLBACK TO SAVEPOINT {sp}"), format!("RELEASE SAVEPOINT {sp}")])
    } else {
        ("BEGIN".to_string(), "COMMIT".to_string(), vec!["ROLLBACK".to_string()])
    };
    let exec = |drv: &mut dyn Driver, q: &str| drv.execute(q, 0, usize::MAX);
    // Rollback; if it fails too — report it, otherwise the user would think nothing was written.
    let abort = |drv: &mut dyn Driver, why: String| -> String {
        let undo = rollback.iter().try_for_each(|q| exec(drv, q).map(drop));
        match undo {
            Ok(()) => format!("{why}\n\n{}", t!("import-rolled-back")),
            Err(e) if nested => format!("{why}\n\n{}", t!("db-edits-tx-lost", error = e)),
            Err(e) => format!("{why}\n\n{}", t!("db-edits-rollback-failed", error = e)),
        }
    };
    exec(drv, &begin).map_err(|e| t!("db-tx-begin-failed", error = e))?;
    // A non-UTF-8 session would silently garble the text (see Driver::check_edit_table).
    if let Err(e) = drv.check_edit_table(&job.schema, &job.table) {
        return Err(abort(drv, e));
    }
    let table = export::table_ref(d, &job.schema, &job.table);
    let mut deleted = None;
    if job.clear {
        match exec(drv, &format!("DELETE FROM {table}")) {
            Ok(rs) => deleted = Some(rs.affected.unwrap_or(0)),
            Err(e) => return Err(abort(drv, t!("import-clear-failed", error = e))),
        }
    }
    let names: Vec<String> = job.cols.iter().map(|(c, _)| c.name.clone()).collect();
    let mut i = 0;
    while i < total {
        if job.cancelled() {
            return Err(abort(drv, t!("import-stopped")));
        }
        let first = i;
        let mut batch = Vec::new();
        let mut bytes = 0;
        while i < total && batch.len() < BATCH_ROWS && bytes < BATCH_BYTES {
            // Already checked; an error here would only occur if the file were changed on the fly, and it is in memory.
            let row = match job.row(d, i) {
                Ok(r) => r,
                Err(e) => return Err(abort(drv, e)),
            };
            bytes += row.iter().flatten().map(|v| v.len() + 2).sum::<usize>();
            batch.push(row);
            i += 1;
        }
        if let Err(e) = exec(drv, &format!("SAVEPOINT {BATCH_SAVEPOINT}")) {
            return Err(abort(drv, t!("import-statement-failed", error = e)));
        }
        let at = |k: usize| job.data.at(first + k);
        let range = |off: usize, n: usize| job.data.span(first + off, first + off + n - 1);
        for (sql, off, n) in import::insert_statements(d, &table, &names, &batch) {
            match exec(drv, &sql) {
                Ok(rs) => {
                    let problem = match rs.affected {
                        Some(k) if k != n as u64 => Some(t!("import-server-rows", got = k, want = n)),
                        None => Some(t!("db-edit-rows-unknown")),
                        // The server stored something other than what was in the file (truncated a string, clamped a number, zeroed a date).
                        _ if !rs.warnings.is_empty() => Some(t!("db-edit-server-warnings", warnings = rs.warnings.join("\n"))),
                        _ => None,
                    };
                    if let Some(p) = problem {
                        return Err(abort(drv, t!("import-rows-problem", at = range(off, n), problem = p)));
                    }
                }
                Err(e) => {
                    if job.cancelled() {
                        return Err(abort(drv, t!("import-stopped")));
                    }
                    let mut why = t!("import-rows-problem", at = range(off, n), problem = e);
                    // Which row? Roll back to the start of the batch and try the same rows one by one (in PostgreSQL after an error
                    // the transaction is aborted — without a savepoint retrying is impossible).
                    if off + n > 1 && exec(drv, &format!("ROLLBACK TO SAVEPOINT {BATCH_SAVEPOINT}")).is_ok() {
                        for k in 0..off + n {
                            let one = import::insert_statements(d, &table, &names, &batch[k..=k]);
                            if let Err(e) = exec(drv, &one[0].0) {
                                why = t!("import-rows-problem", at = at(k), problem = e);
                                break;
                            }
                        }
                    }
                    return Err(abort(drv, why));
                }
            }
        }
        if let Err(e) = exec(drv, &format!("RELEASE SAVEPOINT {BATCH_SAVEPOINT}")) {
            return Err(abort(drv, t!("import-statement-failed", error = e)));
        }
        job.set(Phase::Write, i);
    }
    if job.cancelled() {
        return Err(abort(drv, t!("import-stopped")));
    }
    job.set(Phase::Commit, total);
    if let Err(e) = exec(drv, &commit) {
        let mut msg = t!("db-commit-unconfirmed", error = e);
        if let Err(r) = rollback.iter().try_for_each(|q| exec(drv, q).map(drop)) {
            msg.push_str(&format!("\n{}", t!("db-rollback-error", error = r)));
        }
        return Err(msg);
    }
    Ok(Report { inserted: total as u64, deleted, note: nested.then(|| t!("db-edits-in-open-tx")) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::sqlite::SqliteDriver;
    use crate::import::{ReadOpts, Src};

    fn driver() -> SqliteDriver {
        let mut drv = SqliteDriver::open(":memory:", false).unwrap();
        drv.execute(
            "CREATE TABLE books (id INTEGER PRIMARY KEY, title TEXT NOT NULL, price NUMERIC CHECK (price >= 0), \
             added DATE, code TEXT NOT NULL DEFAULT 'none', UNIQUE (title))",
            0,
            usize::MAX,
        )
        .unwrap();
        drv.execute("INSERT INTO books (title, price) VALUES ('Старая', 1)", 0, usize::MAX).unwrap();
        drv
    }

    fn job(drv: &mut SqliteDriver, csv: &str, clear: bool) -> Job {
        let (rows, lines) = import::parse_csv(csv, ';', "", usize::MAX).unwrap();
        let columns = drv.columns("main", "books").unwrap();
        let targets = import::table_columns(Dialect::Sqlite, &columns);
        let source = ["id", "title", "price", "added", "code"].map(String::from);
        let map = import::auto_map(&targets, &source, true);
        let cols = targets.into_iter().zip(map).filter_map(|(c, m)| Some((c, m?))).collect();
        let data = Data { columns: source.to_vec(), rows, lines, records: false, named: true, widths: (5, 5) };
        Job::new("main".into(), "books".into(), Arc::new(data), cols, clear)
    }

    fn titles(drv: &mut SqliteDriver) -> Vec<String> {
        let rs = drv
            .execute(
                "SELECT id || ':' || title || ':' || coalesce(price, 'NULL') || ':' || coalesce(added, 'NULL') || ':' || code FROM books ORDER BY id",
                0,
                usize::MAX,
            )
            .unwrap();
        rs.rows.into_iter().map(|r| r[0].clone().unwrap()).collect()
    }

    #[test]
    fn rows_are_inserted_in_one_transaction() {
        let mut drv = driver();
        let j = job(&mut drv, ";Первая;1,5;06.12.2026;\n7;\"Вторая; с разделителем\";;;x\n", false);
        let r = run(&mut drv, &j).unwrap();
        assert_eq!(r, Report { inserted: 2, deleted: None, note: None });
        // An empty id is a counter, an empty required column with a default takes the default, an empty date is NULL.
        assert_eq!(titles(&mut drv), vec!["1:Старая:1:NULL:none", "2:Первая:1.5:2026-12-06:none", "7:Вторая; с разделителем:NULL:NULL:x"]);
        assert!(!drv.in_transaction().unwrap());
        let p = j.progress.lock().unwrap().clone();
        assert_eq!((p.phase, p.done, p.total), (Phase::Commit, 2, 2));
    }

    #[test]
    fn a_bad_value_is_found_before_anything_is_written() {
        let mut drv = driver();
        let j = job(&mut drv, "1;А;1\n2;Б;дорого\n", false);
        let e = run(&mut drv, &j).unwrap_err();
        assert!(e.starts_with("Строка 2, колонка «price»:"), "{e}");
        assert_eq!(titles(&mut drv), vec!["1:Старая:1:NULL:none"]);
    }

    #[test]
    fn a_server_error_rolls_everything_back_and_names_the_row() {
        let mut drv = driver();
        // 600 rows — two batches; the error (a duplicate title) is in the second one.
        let mut csv: String = (0..600).map(|i| format!(";Книга {i};{i}\n")).collect();
        csv.push_str(";Книга 3;1\n");
        let j = job(&mut drv, &csv, true);
        let e = run(&mut drv, &j).unwrap_err();
        assert!(e.starts_with("Строка 601:"), "{e}");
        assert!(e.contains("UNIQUE"), "{e}");
        assert!(e.contains("ничего не изменилось"), "{e}");
        // Everything was rolled back, including the deletion.
        assert_eq!(titles(&mut drv), vec!["1:Старая:1:NULL:none"]);
        assert!(!drv.in_transaction().unwrap());
    }

    #[test]
    fn clear_table_and_stop() {
        let mut drv = driver();
        let j = job(&mut drv, "5;Новая;2\n", true);
        assert_eq!(run(&mut drv, &j).unwrap().deleted, Some(1));
        assert_eq!(titles(&mut drv), vec!["5:Новая:2:NULL:none"]);
        let j = job(&mut drv, "6;Ещё;3\n", false);
        j.cancel.store(true, Ordering::Relaxed);
        assert_eq!(run(&mut drv, &j).unwrap_err(), "Импорт остановлен");
        assert_eq!(titles(&mut drv).len(), 1);
    }

    #[test]
    fn inside_an_open_transaction_only_a_savepoint_is_used() {
        let mut drv = driver();
        drv.execute("BEGIN", 0, usize::MAX).unwrap();
        let j = job(&mut drv, "9;В транзакции;1\n", false);
        let r = run(&mut drv, &j).unwrap();
        assert!(r.note.is_some());
        assert!(drv.in_transaction().unwrap(), "the user's transaction is not finished");
        drv.execute("ROLLBACK", 0, usize::MAX).unwrap();
        assert_eq!(titles(&mut drv).len(), 1);
        // An error inside an open transaction rolls back only the import.
        drv.execute("BEGIN", 0, usize::MAX).unwrap();
        drv.execute("INSERT INTO books (title) VALUES ('Своя')", 0, usize::MAX).unwrap();
        let j = job(&mut drv, ";Своя;1\n", false);
        assert!(run(&mut drv, &j).is_err());
        assert!(drv.in_transaction().unwrap());
        assert_eq!(titles(&mut drv).len(), 2, "the user's own row remained");
        drv.execute("ROLLBACK", 0, usize::MAX).unwrap();
    }

    #[test]
    fn file_on_disk_goes_through_read() {
        let dir = std::env::temp_dir().join(format!("rowjoin-import-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("books.csv");
        let (bytes, _, _) = encoding_rs::WINDOWS_1251.encode("id;title;price\r\n10;Книга;1,25\r\n");
        std::fs::write(&path, &bytes).unwrap();
        let opts = ReadOpts {
            path: path.clone(),
            format: import::Format::Csv,
            delimiter: None,
            encoding: None,
            header: true,
            null_text: String::new(),
            sheet: None,
        };
        let l = import::read(&opts).unwrap();
        assert_eq!(l.encoding, import::Encoding::Windows1251);
        assert_eq!(l.delimiter, crate::export::Delimiter::Semicolon);
        assert_eq!(l.data.columns, vec!["id", "title", "price"]);
        assert_eq!(l.data.rows[0][1], Src::Text("Книга".into()));
        std::fs::remove_dir_all(&dir).ok();
    }
}
