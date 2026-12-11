# RowJoin

English | [Русский](README.ru.md)

RowJoin is a lightweight desktop database client for PostgreSQL, MySQL / MariaDB and SQLite, written in Rust with
[egui](https://github.com/emilk/egui). It ships as a single native executable (about 16 MB on Windows), with no Java and
no browser engine. It is made for everyday work with data: connect, find what you need, run SQL, export the result and
carefully fix values.

![RowJoin: a SQL script with a join and its result grid](docs/screenshot.png)

## Features

- Connection manager with folders, connection strings, SSL and SSH tunnels.
- Navigator for schemas, tables, views, columns, indexes, foreign keys, triggers, functions and sequences.
- Drag objects into the SQL editor and get ready-made SELECT, COUNT, INSERT, UPDATE and DELETE statements.
- Find a value across every table of a database.
- Tabbed SQL editor with syntax highlighting, smart completion, find and replace, SQL formatting and DataGrip-style editing.
- Query parameters, query history, go-to-table and a warning before DELETE or UPDATE without WHERE.
- Query plan (EXPLAIN) with an estimate or real execution, comparison and tips.
- Results grid with virtual scrolling, multi-column sorting, local filters, search and jump-to-column.
- Inline editing with type-aware cell editors, new and cloned rows, and a preview of every statement.
- Safe writes: one transaction, one-row checks, a mandatory preview for production databases and read-only mode.
- Import from CSV/TSV, Excel and JSON.
- Export to CSV, Excel, JSON, Markdown, SQL INSERT and SQL UPDATE.
- Auto or manual transactions per console and grid.
- Themes: light and dark, seven built-in palettes and your own TOML files.
- English and Russian interface, scalable fonts and a remembered window position.

The full list is in [docs/features.md](docs/features.md).

## Download

Ready-made builds are on the [Releases](https://github.com/egoizte/rowjoin/releases) page:

| System | File |
|---|---|
| Linux x86_64 | `rowjoin_<version>_amd64.deb` (Debian 12+, Ubuntu 22.04+) or `rowjoin-<version>-linux-x86_64.tar.gz` |
| Windows x86_64 | `rowjoin-<version>-windows-x86_64.zip` |
| macOS (Apple Silicon) | `rowjoin-<version>-macos-aarch64.tar.gz` |

The program is a single executable: unpack it anywhere and run it. The `.deb` package also adds a menu entry and an
icon: `sudo apt install ./rowjoin_<version>_amd64.deb`. The binary from the `.tar.gz` needs OpenSSL 3, which current
distributions have. `SHA256SUMS` lists the checksums of all files.

The builds are not signed yet:

- Windows SmartScreen may say "Windows protected your PC": choose **More info → Run anyway**.
- macOS blocks the first launch: run `xattr -d com.apple.quarantine rowjoin` once, or allow the program in
  **System Settings → Privacy & Security**.

There is no build for Intel Macs yet: build from source there (see [Building](#building)). What changed in each
version is in [CHANGELOG.md](CHANGELOG.md).

## Building

You need Rust (stable). On Windows, install Visual Studio Build Tools with the C++ workload; the window icon and file
details are embedded through `rc.exe` from the Windows SDK (see `build.rs`). On Linux you need the OpenSSL development
files and `pkg-config` (for example `libssl-dev` and `pkg-config` on Debian/Ubuntu) plus a graphical session (X11 or
Wayland). On macOS the Xcode command line tools are enough.

```bash
git clone https://github.com/egoizte/rowjoin.git
cd rowjoin
cargo run --release
```

The binary is `target/release/rowjoin` (`rowjoin.exe` on Windows); it can be copied anywhere.

Command line:

```bash
rowjoin path/to/database.db --sql "SELECT * FROM users LIMIT 10"
```

Demo SQLite database (customers, products, 3000 orders, a view):

```bash
cargo run --example demo_db -- demo.db
```

Tests:

```bash
cargo test
```

## Settings and data

Everything lives in the user's configuration folder, `RowJoin` inside `dirs::config_dir()`:

| System | Folder |
|---|---|
| Linux | `~/.config/RowJoin` |
| macOS | `~/Library/Application Support/RowJoin` |
| Windows | `%APPDATA%\RowJoin` |

- `rowjoin.json` — connections and the list of open tabs. It holds neither script texts nor passwords.
- `scripts/*.sql` — scripts, one file per console; the file name is the tab title.
  - The text saves itself: 2 seconds after an edit, when a tab closes and on exit. Writes go through a temporary file,
    so a crash never leaves a truncated script.
  - Closing a tab does not delete the file. Open it again with Open script… in the main menu; Scripts folder is there too.
  - Renaming a tab renames the file; if the name is taken, nothing changes.
  - Open script… opens any `.sql` from disk in a new tab, and edits are saved right into it. Save a copy as .sql… in the
    tab's context menu writes a copy, and the tab keeps its own file.
- `themes/*.toml` — custom themes (see [Themes](#themes)).
- `locales/*.ftl` — custom interface translations (see [Languages](#languages)).
- `history.jsonl` — query history.

The window position, monitor, size and maximized state are stored by eframe in `app.ron`:

| System | File |
|---|---|
| Linux | `~/.local/share/rowjoin/app.ron` (`$XDG_DATA_HOME/rowjoin/app.ron` when set) |
| macOS | `~/Library/Application Support/RowJoin/app.ron` |
| Windows | `%APPDATA%\RowJoin\data\app.ron` |

The window opens where it was closed; if that monitor is gone, on the main one. Delete the file to open on the main
monitor with the default size.

Passwords go to the system store when Save password is checked in the connection:

| System | Store |
|---|---|
| Windows | Credential Manager (entries `connection-….RowJoin`) |
| macOS | Keychain; the system asks for permission the first time |
| Linux | Secret Service: GNOME Keyring, KWallet, KeePassXC |

If there is no store (Linux without Secret Service, WSL, an SSH session), the checkbox is unavailable: the password is
asked when connecting and lives until the program closes. The same applies when the checkbox is cleared. A password
entered in the prompt is saved to the store after a successful login. Passwords do not travel with the settings file:
on another computer the program asks for them again.

The password store of this system can be checked with `cargo test os_store -- --ignored` (it creates, reads and deletes
a `connection-test-….RowJoin` entry).

## Themes

A theme is a TOML file with colors. To add your own, put the file in the `themes` folder next to the settings
(see [Settings and data](#settings-and-data)). The theme appears in the Theme window (main menu → Theme…) without
rebuilding the program. The same window has:

- **Themes folder** — open that folder (it is created on first use);
- **Reload** — pick up new and changed files without a restart;
- **Copy current** — write the current theme with all its keys into the folder and select it; then just change the colors.

Example: a dark theme based on Catppuccin with two colors replaced.

```toml
name = "Night"          # the theme is stored under this name in the settings
label = "Night"         # the name in the list (name if absent)
extends = "Catppuccin"  # where missing colors come from (Standard if absent)

[dark]
label = "Midnight"      # variant name: "Dark (Midnight)"; optional
editor = "#11111b"
kw = "#cba6f7"
```

Rules:

- A color is written as `"#rrggbb"`, with transparency as `"#rrggbbaa"`.
- Any key can be omitted: a missing color comes from the `extends` theme, from its `extends` and so on, and at the end of
  the chain from the standard theme. If the file has no `[light]` or `[dark]` section, that variant comes entirely from
  the base theme. Variant names (`label` in sections) are not inherited.
- A custom theme whose `name` matches a built-in one replaces it. Built-in names: `Standard`, `AtomOne`, `Catppuccin`,
  `Gruvbox`, `Nord`, `RosePine`, `TokyoNight`.
- An error in one file does not affect the others. An unknown key or an invalid color is skipped, and a file with a
  syntax error is skipped entirely. All remarks are shown in the Theme window.

Built-in themes live in [`assets/themes/`](assets/themes/); [`standard.toml`](assets/themes/standard.toml) contains
every key.

| Theme | Light | Dark | Color source |
|---|---|---|---|
| Atom One | One Light | One Dark | [atom/atom](https://github.com/atom/atom/tree/master/packages) (one-light/dark-syntax, -ui) |
| Catppuccin | Latte | Frappé | [catppuccin.com/palette](https://catppuccin.com/palette) |
| Gruvbox | medium contrast, muted accents | medium contrast, bright accents | [morhetz/gruvbox](https://github.com/morhetz/gruvbox) |
| Nord | built from the Nord palette* | Nord | [nordtheme.com](https://www.nordtheme.com/docs/colors-and-palettes) |
| Rosé Pine | Dawn | main variant | [rose-pine/rose-pine-palette](https://github.com/rose-pine/rose-pine-palette) |
| Tokyo Night | Day | Night | [folke/tokyonight.nvim](https://github.com/folke/tokyonight.nvim) |

\* Nord officially has only a dark theme. The light variation is built from the same palette: backgrounds from Snow
Storm, text from Polar Night, accent colors darkened without changing the hue just enough to stay readable on a light
background. Tokyo Night Day has another deviation: its main text `#3760bf` is slightly darker (`#3358b0`), because on
the panel background the original color falls short of 4.5:1 contrast. Where a color was mixed or darkened, a comment in
the theme file says so.

| Keys | What they color |
|---|---|
| `panel`, `editor`, `border`, `input_border` | panel backgrounds; editor and grid background; separators and frames; input field borders |
| `text`, `weak`, `disabled`, `gutter` | main text; secondary (labels, hints); disabled buttons; line numbers and `<null>` |
| `hover`, `selection`, `accent`, `on_accent` | hover highlight; selected item in the tree and lists; accent color; text on the accent fill |
| `caret_line`, `stmt_box` | the cursor line in the editor; the frame around the statement under the cursor |
| `find_match` | found text: search in the editor and in the grid (Ctrl+F) |
| `grid_line`, `grid_header`, `row_sel`, `cell_sel`, `cell_changed` | grid: grid lines; headers and row numbers; selected row; selected cell; changed cell not yet written |
| `green`, `red`, `orange`, `blue`, `violet` | icon and message colors: success, error, warning and keys, tables and databases, views |
| `kw`, `string`, `number`, `comment`, `func`, `ident`, `qident` | SQL highlighting: keywords, strings, numbers, comments, functions, names, quoted names |
| `widget`, `widget_hover`, `widget_active` | scrollbars, sliders, checkboxes: normal, hovered, pressed |
| `icon` | icons without their own color |
| `conn_swatch`, `conn_tint` | 7 connection colors each (no color, red, orange, yellow, green, blue, violet): the marker in the dialog and the background of rows and tabs; the first `conn_tint` color is not used |

## Languages

The interface is translated into English and Russian. The system language is selected by default (English if there is
no translation); you can change it in the settings (Ctrl+Alt+S), and it applies immediately.

Translations are written in [Fluent](https://projectfluent.org/fluent/guide/) and live in
[`assets/locales/`](assets/locales/). Adding a language does not require rebuilding the program:

1. Copy [`en.ftl`](assets/locales/en.ftl) into the `locales` folder next to the settings and name the file with the
   language code: `de.ftl`, `pt-BR.ftl`. The Translations folder button in the settings opens it.
2. Put the language's own name in `language-name = Deutsch` and translate the strings.
3. Press Reload and choose the language in the list.

You don't have to translate everything at once: strings missing from the file come from English, and the language list
shows how much is translated. A file with a built-in language code (`ru.ftl`, `en.ftl`) does not replace it entirely but
overrides individual strings. Errors in translation files are shown in the settings.

How strings work:

```ftl
# a simple string
nav-title = Datenbanken
# a parameter goes in braces with a $
conn-connected = { $name }: verbunden
# a number with plural forms: categories (one, few, many, other) as CLDR defines them for your language
rows-count = { $n ->
        [one] { $n } Zeile
       *[other] { $n } Zeilen
    }
```

A finished translation can be sent as a pull request: the file `assets/locales/<code>.ftl` and a line in `BUILTIN` in
`src/i18n.rs`. Tests check that `ru.ftl` and `en.ftl` have the same keys and parameters and that every key from the code
is in the translation.

In code, an interface string comes from the `t!("key")` macro or `t!("key", n = rows, name = table)`; new strings are
added to `ru.ftl` and `en.ftl` at once.

## Limitations

- No ER diagrams, schema comparison or live templates in the SQL editor.
- No other DBMS (MSSQL, ClickHouse, Oracle…).
- The encrypt-only SSL modes (If available, Required) do not verify the server certificate. Verify CA and Verify CA and
  host name do, using a CA file and optionally the system certificate store. For MySQL, verification trusts only the CA
  file, and Verify CA and host name cannot be used over an SSH tunnel (the driver would compare the certificate with
  127.0.0.1) — choose Verify CA there.
- In SQLite the query plan shows only how tables are read: no cost, row counts or timing.

## Contributing

Contributions are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md) for the project structure, the coding rules and how to
run the tests.

## License

RowJoin is licensed under the Apache License, Version 2.0. See [LICENSE](LICENSE).

## Third-party assets

Fonts:

- **Droid Sans Mono**, © 2007 Google Corporation, licensed under the Apache License 2.0. License text in
  `assets/fonts/DroidSansMono-LICENSE.txt`. Embedded unchanged.
- **JetBrains Mono**, © The JetBrains Mono Project Authors, licensed under the SIL Open Font License 1.1 —
  `assets/fonts/JetBrainsMono-OFL.txt`. Embedded unchanged in the executable.

Theme palettes:

- **Atom One** — [atom/atom](https://github.com/atom/atom), MIT.
- **Catppuccin** — [catppuccin.com](https://catppuccin.com/palette), MIT.
- **Gruvbox** — [morhetz/gruvbox](https://github.com/morhetz/gruvbox), MIT.
- **Nord** — [nordtheme.com](https://www.nordtheme.com), MIT.
- **Rosé Pine** — [rose-pine/rose-pine-palette](https://github.com/rose-pine/rose-pine-palette), MIT.
- **Tokyo Night** — [folke/tokyonight.nvim](https://github.com/folke/tokyonight.nvim), Apache-2.0.
