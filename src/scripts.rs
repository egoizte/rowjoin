//! Scripts on disk: each SQL console is a separate `.sql` file. New scripts live in the scripts folder
//! (`config::scripts_dir`), but a tab can also be bound to any `.sql` opened from disk.
//! Only the list of open tabs (`config::OpenScript`) stays in the config.

use std::path::{Path, PathBuf};

/// Writes text so that a failure doesn't leave a truncated file: to a temporary file alongside, then rename.
pub fn write(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp_name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    tmp_name.push(".tmp");
    let tmp = path.with_file_name(tmp_name);
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Write and read back: for migrating scripts from the old config, where an error would cost the text.
pub fn write_verified(path: &Path, text: &str) -> Result<(), String> {
    write(path, text).map_err(|e| e.to_string())?;
    match std::fs::read_to_string(path) {
        Ok(back) if back == text => Ok(()),
        Ok(_) => Err(t!("scripts-verify-failed")),
        Err(e) => Err(e.to_string()),
    }
}

/// File name for a tab title: without characters that are invalid in file names.
pub fn file_name(title: &str) -> String {
    format!("{}.sql", crate::export::file_stem(title))
}

/// Tab title for a file.
pub fn title_of(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// A free path in folder `dir` for title `title`: `title.sql`, `title (2).sql`, …
/// Existing files count as taken, as do `taken` — files of open tabs not yet written to disk.
pub fn free_path(dir: &Path, title: &str, taken: &[PathBuf]) -> PathBuf {
    let stem = crate::export::file_stem(title);
    (1..)
        .map(|n| if n == 1 { dir.join(format!("{stem}.sql")) } else { dir.join(format!("{stem} ({n}).sql")) })
        .find(|p| !p.exists() && !taken.iter().any(|t| same_path(t, p)))
        .expect("the name sequence is infinite")
}

/// Whether this is the same file (on Windows, file name case doesn't matter).
pub fn same_path(a: &Path, b: &Path) -> bool {
    if cfg!(windows) { a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase() } else { a == b }
}

/// How the path is stored in the config: a file from the scripts folder by name alone (the folder can move), the rest by full path.
pub fn to_config(path: &Path, dir: Option<&Path>) -> String {
    match (dir, path.parent(), path.file_name()) {
        (Some(d), Some(parent), Some(name)) if same_path(parent, d) => name.to_string_lossy().into_owned(),
        _ => path.display().to_string(),
    }
}

/// Back from the config: a file name is resolved inside the scripts folder.
pub fn from_config(file: &str, dir: Option<&Path>) -> Option<PathBuf> {
    let p = PathBuf::from(file);
    if p.is_absolute() { Some(p) } else { dir.map(|d| d.join(p)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_replaces_whole_file_and_leaves_no_temp() {
        let dir = std::env::temp_dir().join(format!("rowjoin-scripts-write-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        let path = dir.join("вложенная").join("скрипт.sql");
        write(&path, "select 1;\nselect 2;").unwrap();
        write(&path, "select 3;").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "select 3;");
        write_verified(&path, "select 4;").unwrap();
        let names: Vec<_> = std::fs::read_dir(path.parent().unwrap()).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(names, ["скрипт.sql"], "no temporary file is left behind");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn names_are_free_and_paths_round_trip_through_config() {
        let dir = std::env::temp_dir().join(format!("rowjoin-scripts-names-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("отчёт.sql"), "x").unwrap();
        let taken = vec![dir.join("отчёт (2).sql")];
        assert_eq!(free_path(&dir, "отчёт", &taken), dir.join("отчёт (3).sql"));
        assert_eq!(free_path(&dir, "a/b:c", &[]), dir.join("a_b_c.sql"));
        assert_eq!(title_of(&dir.join("отчёт (3).sql")), "отчёт (3)");
        let inside = dir.join("отчёт.sql");
        assert_eq!(to_config(&inside, Some(&dir)), "отчёт.sql");
        assert_eq!(from_config("отчёт.sql", Some(&dir)), Some(inside));
        let outside = std::env::temp_dir().join("где-то.sql");
        assert_eq!(from_config(&to_config(&outside, Some(&dir)), Some(&dir)), Some(outside));
        std::fs::remove_dir_all(&dir).ok();
    }
}
