# Contributing to RowJoin

Thanks for your interest. RowJoin is a lightweight desktop database client for PostgreSQL, MySQL/MariaDB and SQLite,
written in Rust with egui/eframe.

## Prerequisites

- Stable Rust through [rustup](https://rustup.rs/) (the crate uses edition 2024).
- On Linux, the system packages that follow from the dependencies in `Cargo.toml`: `native-tls` needs OpenSSL, so install
  `libssl-dev` and `pkg-config` (for example `sudo apt install libssl-dev pkg-config`).
- For the live database tests, Docker with the Compose plugin (see `docker/README.md`).
- A recent Git: the repository uses SHA-256 object IDs. `git clone` picks the format up by itself, but tools built on
  libgit2 and older Git versions may fail to open the repository.

## Build and run

```bash
cargo run
cargo build --release
```

A SQLite demo database (customers, products, 3000 orders, a view) for trying the UI:

```bash
cargo run --example demo_db -- demo.db
```

## Tests

The usual run:

```bash
cargo test
```

Some tests are marked `#[ignore]` because they need external services:

- Live database tests in `src/db/live_tests.rs` edit data on the servers from `docker/`. Start them first
  (`docker compose -f docker/compose.yaml --profile legacy up -d`, see `docker/README.md`) and run:

  ```bash
  cargo test live_ -- --ignored --test-threads=1
  ```

- The system password store test (it creates, reads and deletes a `connection-test-….RowJoin` entry):

  ```bash
  cargo test os_store -- --ignored
  ```

## Code style

- Formatting follows `rustfmt.toml` (`max_width = 150`, `use_small_heuristics = "Max"`). Run `cargo fmt` before committing.
- Comments and doc comments are in English.
- Tests live in the same file as the code, in `#[cfg(test)] mod tests`.
- Helper scripts are written in Go (not Python).

## UI rules

- Every visible string goes through Fluent with the `t!` macro, and each key exists in both
  `assets/locales/en.ftl` and `assets/locales/ru.ftl`.
- Colors come from the theme only (`src/ui/theme.rs`, `assets/themes/`); there are no color literals in UI code.
- Red is reserved for errors, stopping, deletion and production databases.
- The detailed rules are in `docs/ui-guidelines.md`; section 15 there is the Russian translation glossary.

## Translations and themes

Your own `.ftl` translation files and `.toml` theme files go into the settings folder; see the
[Languages](README.md#languages) and [Themes](README.md#themes) sections of the README.

To add a built-in language, put the `.ftl` file in `assets/locales/` and add it to the `BUILTIN` array in `src/i18n.rs`.

## Debug environment variables

These variables help when checking the UI. All of them are read only in debug builds (`cfg(debug_assertions)`),
so they do nothing in a release binary.

| Variable | What it does | Value |
|---|---|---|
| `ROWJOIN_CONFIG_DIR` | Use this folder instead of the user settings folder (keeps real settings untouched) | path |
| `ROWJOIN_DESKTOP` | Move the window to another Windows virtual desktop; Windows only | desktop number |
| `ROWJOIN_CONNECT` | Connect to a saved connection at startup | connection name |
| `ROWJOIN_CONNECT_PASSWORD` | Password for that connection for this run (it is not stored) | text |
| `ROWJOIN_DEMO_TOASTS` | Show notifications of every kind at startup | set, e.g. `1` |
| `ROWJOIN_FIND_FLAGS` | Flags for `ROWJOIN_OPEN_FIND`: toggles, replace text, matched-rows-only | comma list: `case,word,regex,replace,rows` |
| `ROWJOIN_IMPORT_RUN` | Run the import opened by `ROWJOIN_OPEN_IMPORT` once the dialog is ready | set, e.g. `1` |
| `ROWJOIN_OPEN_ABOUT` | Open the shortcuts/about window at startup | set |
| `ROWJOIN_OPEN_CONNECTION` | Open the new connection dialog on a page | `general`, `options`, `ssh` or `ssh-edit` |
| `ROWJOIN_OPEN_EDIT` | Open the cell editor in the first result | `column[:row]` |
| `ROWJOIN_OPEN_EXPORT` | Open the export dialog when the first result arrives | `csv`, `xlsx`, `insert` or `update` |
| `ROWJOIN_OPEN_FIND` | Open search in the script and in the first result | query text |
| `ROWJOIN_OPEN_GALLERY` | Show the widget gallery instead of the main window | `1` buttons and fields, `2` checks, menus, messages, palette |
| `ROWJOIN_OPEN_GOTO_COLUMN` | Open column jump in the first result | query text |
| `ROWJOIN_OPEN_GOTO_TABLE` | Open the go-to-table window | query text |
| `ROWJOIN_OPEN_GRID` | Run grid commands in the first result | commands separated by `;` |
| `ROWJOIN_OPEN_HISTORY` | Open query history at startup | set |
| `ROWJOIN_OPEN_IMPORT` | Open the import dialog with a file | `schema.table\|file` |
| `ROWJOIN_OPEN_NEW_MENU` | Open the tree's "New" menu at startup | set |
| `ROWJOIN_OPEN_NEW_ROWS` | Clone rows in the first result and add an empty one | screen row numbers, comma separated (may be empty) |
| `ROWJOIN_OPEN_PLAN` | Build or load the plan tab instead of running the query | `select=N`, `compare`, `raw`, `analyze`, `file=path`, `prev=path` |
| `ROWJOIN_OPEN_PROMPT` | Open a prompt window | `folder`, `rename` or `url` |
| `ROWJOIN_OPEN_SETTINGS` | Open the settings window at startup | set |
| `ROWJOIN_OPEN_TABLE` | Open a table tab at startup | `schema.table[:view]` |
| `ROWJOIN_OPEN_THEME` | Open the theme window at startup | set |
| `ROWJOIN_OPEN_TREE` | Expand tree nodes | comma-separated keys |
| `ROWJOIN_OPEN_VALUE` | Open the value viewer with this text | text |
| `ROWJOIN_OPEN_VSEARCH` | Open find-value-in-database on the first connection | search text |
| `ROWJOIN_TEXT` | Compare text smoothing variants | `default`, `crisp`, `g100`, `g90`, `g80`, `g70` |
| `ROWJOIN_TREE_FILTER` | Text of the tree filter | text |

There is also the `screenshot` cargo feature. It enables eframe's screenshot support, and with
`EFRAME_SCREENSHOT_TO=<file.png>` the window is saved to that file (used for UI checks without a display grab):

```bash
EFRAME_SCREENSHOT_TO=/tmp/rowjoin.png cargo run --features screenshot
```

## Project layout

| File | What is inside |
|---|---|
| `src/main.rs` | Entry point: window options and icon, eframe startup |
| `src/app.rs` | Application state, database event handling and user actions |
| `src/config.rs` | Saved connections and scripts (JSON in the user settings folder), SSH/SSL settings |
| `src/i18n.rs` | UI translations: the `t!` macro, loading built-in and user `.ftl` files, language choice |
| `src/scripts.rs` | Script files: atomic writes, free names, paths in the config |
| `src/secrets.rs` | Passwords in the system store (`keyring` crate): Windows, macOS, Linux; in tests an in-memory store |
| `src/window_state.rs` | What to remember about the window position (eframe restores it) |
| `src/history.rs` | Query history of the console (`history.jsonl`) |
| `src/sql.rs` | SQL lexer, splitting a script into statements, escaping |
| `src/search.rs` | Text search: case, whole words, regular expressions, replacement with groups |
| `src/complete.rs` | Autocompletion: context under the cursor, query tables and aliases, ranking suggestions; object under the cursor (Ctrl+B, Ctrl+Q), `*` expansion, unknown names |
| `src/textops.rs` | Editor text operations: comments, lines, case, selection expansion, matching brackets |
| `src/format.rs` | SQL formatting (Ctrl+Alt+L): whitespace and line breaks only, checking that the statements did not change |
| `src/sqlgen.rs` | SQL templates from the tree: INSERT / UPDATE / DELETE, function call, `nextval` |
| `src/edit.rs` | Result editing: column types, input validation, UPDATE generation, finding the source table of a query |
| `src/export.rs` | Result export: CSV, Excel (xlsx), JSON, Markdown, SQL INSERT and SQL UPDATE |
| `src/import.rs` | Data import into a table: reading the file (CSV and other delimited text, Excel, JSON), mapping file columns to table columns, converting values to SQL literals |
| `src/explain.rs` | Query plan (EXPLAIN): parsing into a common node tree, per-node time and row estimate error, tips, comparing two plans |
| `src/gridops.rs` | Pure result-grid operations: parsing text pasted from Excel, selection summary, multi-column sort, JSON formatting without reordering keys |
| `src/vdesktop.rs` | Debug: `ROWJOIN_DESKTOP=N` moves the window to another Windows virtual desktop |
| `src/db/mod.rs` | Common driver interface, a background thread per connection, the request/event protocol |
| `src/db/postgres.rs` | PostgreSQL through `tokio-postgres`, a simple text protocol (any type arrives as a string) |
| `src/db/mysql.rs` | MySQL / MariaDB through the `mysql` crate |
| `src/db/sqlite.rs` | SQLite through `rusqlite` (the library is built into the exe) |
| `src/db/ssh.rs` | SSH tunnel: a local port on 127.0.0.1 whose connections go through the SSH server to the database server (`direct-tcpip`, like `ssh -L`) |
| `src/db/tls.rs` | Driver TLS from the "SSH/SSL" tab settings: what to check on the server certificate, which CAs to trust, which certificate to present |
| `src/db/search.rs` | Find a value in all tables: conditions by column type, one query per table, progress and stopping |
| `src/db/import.rs` | Writing imported rows into a table: all values are checked first, then one transaction in batches |
| `src/db/explain.rs` | Running EXPLAIN in the console session: format by DBMS and version, ANALYZE with rollback, plan table details |
| `src/db/live_tests.rs` | Live tests of result editing on the servers from `docker/` (`#[ignore]`) |
| `src/db/testdata/` | Certificates and keys for the TLS tests |
| `src/ui/` | The window: navigator, tabs, editor, table, dialogs |
| `src/ui/mod.rs` | Main window: top bar, database explorer, tabs, status line and modal windows |
| `src/ui/navigator.rs` | Database explorer: folders → connections → schemas → tables → columns, indexes, keys, triggers; functions and sequences per schema |
| `src/ui/tabs.rs` | Editor tabs (SQL consoles and tables) and the result panel |
| `src/ui/editor.rs` | SQL editor: highlighting, line numbers, current line, statement box, completion, editing, brackets, formatting, error underlines |
| `src/ui/grid.rs` | Result table: virtual scrolling, grid, sorting, local column filters, cell selection, copying and typed editing |
| `src/ui/find.rs` | Search bar above the editor and table (Ctrl+F, Ctrl+H) |
| `src/ui/col_jump.rs` | Jump to a result column by name (Ctrl+G): ranking matches and the list window |
| `src/ui/value_search.rs` | The "Find value in database" window: search progress and hits |
| `src/ui/sql_dialogs.rs` | Console windows: query parameters, confirmation of a write without WHERE, history (Ctrl+Alt+E), go-to-table (Ctrl+N) |
| `src/ui/db_badge.rs` | DBMS type badge in the tree and on the console: PG, MY, MA (MariaDB is recognized on connect), SQ |
| `src/ui/widgets.rs` | Shared guideline widgets: primary and danger buttons, checkbox, radio, dropdown, keyboard shortcuts |
| `src/ui/gallery.rs` | Debug showcase of every widget in every state (`ROWJOIN_OPEN_GALLERY=1` or `2`) |
| `src/ui/conn_dialog.rs` | Connection create/edit dialog: "General", "Options", "SSH/SSL" tabs and the nested SSH configuration window |
| `src/ui/export_dialog.rs` | The "Export data" dialog: format, its settings, which rows, file and preview |
| `src/ui/import_dialog.rs` | Import dialog: the file and its format on the left, table columns and what fills them on the right, with a preview |
| `src/ui/plan_view.rs` | The "Plan" tab of the console result panel: plan tree, node details, tips, comparison with the previous plan, raw server answer |
| `src/ui/theme.rs` | IDE-like look: themes (each with a light and dark palette), fonts, widget style |
| `src/ui/theme_file.rs` | Reading themes from TOML: built-in and from the user folder, color inheritance (`extends`) |
| `src/ui/icons.rs` | Vector 16×16 icons drawn with egui primitives, and flat toolbar buttons |
| `src/ui/toast.rs` | Notifications in the bottom-right corner of the window |
| `assets/themes/` | Built-in themes |
| `assets/locales/` | Built-in translations (Fluent): `ru.ftl`, `en.ftl` |

## Commit messages

Write commit messages in English, for example `Fix cell editor on NULL values`.

## Versions and changelog

RowJoin follows [Semantic Versioning](https://semver.org/). For a desktop program the "API" is what users rely on:
the settings file, saved connections and scripts, command line options and familiar behaviour.

- **Patch** (1.0.1): bug fixes only.
- **Minor** (1.1.0): new features; existing settings and data keep working.
- **Major** (2.0.0): a change that breaks something users rely on, for example settings that can no longer be read
  without a migration, or a removed feature.

The version lives only in `Cargo.toml`; the program shows it from `CARGO_PKG_VERSION`. A user-visible change adds
a line to `## [Unreleased]` in [CHANGELOG.md](CHANGELOG.md) in the same commit, one line per entry.

## Releasing

1. Choose the new version from the entries under `## [Unreleased]`.
2. Set `version` in `Cargo.toml` and run `cargo build` so that `Cargo.lock` follows.
3. In `CHANGELOG.md` rename `## [Unreleased]` to `## [X.Y.Z] - YYYY-MM-DD`, add an empty `## [Unreleased]` above it
   and update the links at the end of the file.
4. Commit as `Release X.Y.Z`, push to `main` and wait for CI.
5. Tag and push the tag: `git tag -s vX.Y.Z -m "RowJoin X.Y.Z" && git push origin vX.Y.Z` (`-s` signs the tag; leave
   it out if you don't sign).
6. The Release workflow (`.github/workflows/release.yml`) checks that the tag matches `Cargo.toml` and that
   `CHANGELOG.md` has the section, builds Linux, Windows and macOS binaries and a `.deb` package, writes `SHA256SUMS`
   and creates a **draft** GitHub Release with the changelog section as its notes. Check the files and publish the draft.

Archive names carry the version, for example `rowjoin-1.1.0-linux-x86_64.tar.gz` and `rowjoin_1.1.0_amd64.deb`.
To try the builds without releasing, run the workflow by hand (Actions → Release → Run workflow): it builds everything
and keeps the files as workflow artifacts, without a release.

Linux builds run in an `ubuntu:22.04` container, so the binary works with the glibc and OpenSSL 3 of Ubuntu 22.04+
and Debian 12+.

The Debian package is described in `[package.metadata.deb]` in `Cargo.toml` (built with
[cargo-deb](https://github.com/kornelski/cargo-deb)); the desktop entry is `packaging/linux/rowjoin.desktop`.
To build the package locally: `cargo install cargo-deb`, then `cargo deb`.
