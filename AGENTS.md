# RowJoin — guide for coding agents

RowJoin is a lightweight desktop database client (PostgreSQL, MySQL / MariaDB, SQLite) written in Rust with egui / eframe 0.37.
Features and settings: `README.md` and `docs/features.md`. Building, tests and project layout: `CONTRIBUTING.md`.
UI rules: `docs/ui-guidelines.md`.

## Build and test

- `cargo test` runs all tests. Tests marked `#[ignore]` talk to live databases from `docker/` (`src/db/live_tests.rs`)
  or to the OS secret store (`src/secrets.rs`); don't run them unless asked.
- `cargo check` is the quick build check.
- Format with `cargo fmt` (`rustfmt.toml`: lines up to 150 characters, short structs and call chains on one line).
- Environment-specific setup (toolchain location, shared target directory) is given in your task or in local notes;
  follow it if present.

## Code rules

- Comments and doc comments are in English.
- Tests live in the same file, in `#[cfg(test)] mod tests`.
- Every user-visible string goes through Fluent (`t!`): add the key to both `assets/locales/en.ftl` and
  `assets/locales/ru.ftl`.
- Colors come only from the theme (`src/ui/theme.rs`, `assets/themes/`). No color literals in UI code.
- Red is reserved for errors, stopping, deleting and production databases.
- Russian UI wording follows section 15 of `docs/ui-guidelines.md`: «подключение», not «соединение»; «колонка», not
  «столбец»; «применить» or «записать в БД», not «сохранить»; «ё» everywhere; object names in «ёлочки».
- Helper scripts are written in Go, not Python.
- A user-visible change adds a one-line entry under `## [Unreleased]` in `CHANGELOG.md`. Don't change the version in
  `Cargo.toml`: that happens only at release (see "Releasing" in `CONTRIBUTING.md`).

## Delegated subtasks

If another agent handed you a subtask:

- Do only that subtask. Don't touch files outside it and don't start other agents.
- `cargo test` (or the check named in the task) must pass before you report.
- If the environment is broken (toolchain missing, the project doesn't build or tests fail before your changes),
  stop and report it instead of working around it: the fix belongs to whoever set up the task.
- Git: in a separate worktree, commit the result on your branch; in the main checkout, don't commit.
- Report: changed files, what was done, the last lines of the check output, what didn't work and why.
  If a test failed, say so.
