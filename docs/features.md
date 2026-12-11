# RowJoin Features

English | [Русский](features.ru.md)

## Connections and navigator

- Connection manager (create, edit, delete, test connection), SSL for PostgreSQL and MySQL.
- Navigator: connection → schemas → tables / views → columns; data loads when you expand a node, and there is a filter by name.
  - Besides columns, a table has folders for **Indexes** (primary key, unique, expression), **Foreign keys**
    (where it points; double-click opens that table), **Referenced by** and **Triggers** (double-click shows the trigger
    text, in PostgreSQL together with its function). A schema shows, after its tables, **Functions and procedures** (arguments
    and the result type; double-click shows the `CREATE …` text, the menu has a call template) and **Sequences** (PostgreSQL,
    MariaDB: the text in PostgreSQL with the current value, a `nextval` template). Empty folders are not shown.
  - Table menu: SELECT, COUNT and **INSERT / UPDATE / DELETE** templates — with the table's columns and placeholder values
    by type (`DEFAULT`, `NULL`, `0`, `CURRENT_DATE`…); computed columns are skipped, UPDATE and DELETE go by primary key.
    The default schema is omitted from the name.
  - A table, column, function or schema can be **dragged into the SQL editor**: the name (quoted if needed) is inserted
    where you drop it, and a line shows the place.
  - The **+** button above the tree (and **New** in the main menu) opens the New menu: a connection of the needed type
    (PostgreSQL, MySQL, MariaDB, SQLite; it goes into the selected folder), a connection from a URL, an SQLite file, a **folder**.
  - Connections are arranged in **folders**: drag a connection onto a folder with the mouse (onto free space under the tree
    to take it out), or use **Move to folder** in its menu, or the Folder field in its properties. A folder can be empty;
    its menu creates a new connection in it, renames it or removes it (the connections stay). Folders are sorted
    alphabetically before connections without a folder.
  - **Shown schemas** in the connection menu chooses which schemas appear in the tree (the rest collapse into a
    “N hidden schemas” line); a value search “in all schemas” looks only at the visible ones.
  - **Connection string**: the URL field in the connection properties (`postgresql://user@host:5432/db?sslmode=require`,
    `mysql://`, `mariadb://`, `sqlite:path`, `jdbc:…`) — a pasted address fills the fields, editing the fields changes
    the address; the password is not shown in it. **Ctrl+V** over the tree with a connection string on the clipboard creates
    a new connection.
  - **Find value in database** (the connection or schema menu, the search button above the tree, Find … in the database…
    in the result cell menu): where a given ID or text lives. For each table, one `COUNT(CASE WHEN …)` query over the columns
    where the value can occur (a number in numeric ones, a uuid in uuid ones, text in text ones), either **Exact value**
    or **Contains text** (case-insensitive). The search runs in a separate session, shows its progress and can be stopped;
    clicking a hit opens the table with the matching rows.

## SQL editor

- SQL editor in tabs: syntax highlighting, line numbers, opening and saving `.sql`.
  - **Ctrl+Enter** — run the statement under the cursor or the selected text;
  - **Alt+X** — run the whole script (each statement gets its own result tab);
  - statements are separated by `;` or a blank line; function bodies (`$$…$$`, `BEGIN…END`) are not split.
  - Completion suggestions pop up by themselves while you type a name or a dot; **Ctrl+Space** calls them by hand.
    After FROM / JOIN / UPDATE / INTO — tables and schemas; in expressions — the query's table columns (aliases taken into
    account), functions and keywords; `u.` — the alias's columns, `public.` — the schema's tables; in `INSERT INTO t (` — the
    columns of t; after `::` and `CAST(… AS` — types. Arrows choose, **Enter** / **Tab** insert, **Esc** closes.
    If a column name exists in several tables, it is inserted with an alias; names with capitals, spaces or matching
    a keyword are quoted. Metadata comes from the navigator tree (what is missing is loaded).
    After `JOIN`, tables linked by a foreign key to those already mentioned come first, with the condition ready:
    `orders o ON o.user_id = u.id` (an alias if the other tables have them or the table references itself);
    after `JOIN orders o ON` — the condition itself.
    When the script's connection is closed, suggestions open it by themselves as soon as you start typing; if it needs
    a password, the password window does not pop up in the middle of typing — the suggestions ask you to connect.
  - **Ctrl+F** — find in the script, **Ctrl+H** — find and replace. Matches are highlighted, the current one is selected;
    **Enter** / **F3** — next, **Shift+Enter** / **Shift+F3** — previous, with a “3 of 12” counter.
    The **Aa** (match case, Alt+C), **ab** (whole word, Alt+W) and **.*** (regular expression, Alt+R; `$1`, `${name}` work
    in the replacement) toggles. Replace all is undone with a single Ctrl+Z. **Esc** returns to the text and the match stays selected.
  - Editing like in DataGrip: **Ctrl+/** comments lines out (`--`, and `#` is understood in MySQL) or uncomments them,
    **Ctrl+Shift+/** wraps in a `/* */` block comment; **Ctrl+D** duplicates the line or selection, **Ctrl+Y** deletes
    the line (bring back the undone one with **Ctrl+Shift+Z**), **Alt+Shift+↑/↓** moves lines; **Ctrl+Shift+U** switches case;
    **Ctrl+W** extends the selection (word → `u.name` → list element → brackets → function call → statement → whole text),
    **Ctrl+Shift+W** shrinks it back. Brackets and quotes close themselves (typing the closing one steps over it, Backspace
    between an empty pair removes both), the matching bracket at the cursor is highlighted, and an unmatched bracket gets
    a red frame.
  - **Ctrl+Alt+L** formats SQL: the selected lines or the whole script. Only spaces and line breaks change (word case stays),
    every statement starts on a new line, long lists and conditions get one item per line, subqueries are indented.
    If the formatted text would parse differently (other tokens or another statement count), it is left unchanged.
  - **Alt+Enter** on `*` in a SELECT list replaces it with the query's table columns (`t.*` with one table's columns).
  - Unknown tables, schemas and dotted columns (`u.nam`) are underlined with an orange squiggle, the text in a tooltip.
    The check is cautious: only what the metadata is sure about (a schema's tables are loaded and the name is not among
    them); CTEs, tables from a `CREATE TABLE` in the same script, system tables and PostgreSQL sections are not marked.
  - A statement error is marked in the text with a red squiggle: PostgreSQL reports the position itself; in MySQL / MariaDB
    and SQLite the place is found from the message (`near '…'`, `Unknown column '…'`, `no such table: …`). Once the text
    is fixed, the mark disappears.
  - **Ctrl+B** or **Ctrl+click** on a table name opens its data, on a column opens the table structure (the name is underlined
    while Ctrl is held); **Ctrl+Q** shows the columns of the table under the cursor (type, key, NOT NULL, DEFAULT).
  - Parameters `:name`, `${name}`, `?` (MySQL, SQLite), `?1`, `@name`, `$name` (SQLite): before running, their values are
    asked for, inserted into the text as written (strings in quotes) and remembered until next time.
  - DELETE or UPDATE without WHERE (and without LIMIT) asks before running: it will change every row of the table.
  - **Ctrl+Alt+E** — query history: what ran, on which connection and when (the last thousand, in `history.jsonl` next to
    the settings); search, preview, Insert into console — after the statement under the cursor.
  - **Ctrl+N** — go to a table by name across all connected databases: **Enter** — data, **Shift+Enter** — structure.

## Query plan

- **Ctrl+Shift+E** — the plan of the statement under the cursor without executing it: the planner's estimate.
- **Ctrl+Shift+A** — the plan with execution: the statement runs and the plan shows actual time and row counts. In PostgreSQL
  its changes are rolled back (ROLLBACK); in MySQL / MariaDB statements that write are not executed and get an estimate.
- The **Plan** tab: a tree of operations with own time, cost share, rows (actual / estimate), loops, cost and reads; node
  details, Expand all / Collapse all, search in the statement text, comparison with the previous plan, tips and the server
  answer as is.
- In SQLite the plan shows only how tables are read: no cost, row counts or timing.

## Results and grid

- Results appear in the bottom panel across the full width of the window. Each result is a tab: its title comes from the
  comment line right above the statement (`-- Active books` or `/* … */`, up to 60 characters; lines of dashes alone are
  skipped), otherwise it is assembled from the query: table and simple WHERE conditions —
  `selling_books [book_id=355743]`, `orders + customers [status=paid, …]`. Identical titles get a number: ` (2)`, ` (3)`.
  Unpinned tabs are replaced by the next run, pinned ones (pin on hover) stay; the cross closes a tab.
  The panel itself is hidden by the dash at the right of its title or by **Ctrl+R**; the results stay — Ctrl+R brings
  the panel back, and so does the next run.
- The pager under the grid: `|‹ ‹ 1–500 ▾ of 501+ › ›|` — page through, change the page size up to All rows, click
  “of 501+” to count all rows (in PostgreSQL without transferring the data, through a cursor).
- Scripts can be renamed: double-click a tab or use its context menu; editor tabs are reordered by dragging.
- Result grid: virtual scrolling (row numbers stay in place when scrolling sideways), selection of cells
  (click, Shift+click or drag — a range in a column, Ctrl+click — separate cells, Ctrl+A — the whole column, arrows)
  and of whole rows (click a row number, with Shift, Ctrl or drag for several; Ctrl+C copies them as TSV,
  Delete marks them for deletion, right-click a number for the menu). `NULL` is shown separately from an empty string.
  - sorting by clicking a header, **Shift+click** adds a column (sorting by several columns, headers show the order
    number); in a table tab this becomes `ORDER BY a, b` on the server;
  - columns can be reordered by dragging a header and hidden (header menu: Hide column, Hidden columns);
    copying, search and Copy all use the columns as on screen;
  - a summary of the selection in the bottom left corner: count, and for numbers sum, average, minimum and maximum
    (exactly, without `float` rounding), plus the number of `NULL`s;
  - **Ctrl+C** copies one value as is, several as TSV for Excel; the Copy as menu offers CSV, TSV, JSON, Markdown,
    SQL INSERT, SQL UPDATE (types, table and key are the same as in export);
  - **Ctrl+V** pastes from Excel or TSV: a block of cells from the selected cell right and down (new rows are added when
    there are not enough), a single value into all selected cells; everything is validated as on input, one operation for Ctrl+Z;
  - **Shift+Enter** (or double-click on a read-only cell) opens the value window: long text with or without wrapping,
    JSON indented or on one line, NULL; if the cell is editable, it is edited there with Apply (**Ctrl+Enter**);
  - record view (a button above the grid or the cell menu): fields top to bottom, records as columns; arrows, copying
    and the value window work the same;
  - foreign keys: the cell menu has Go to … (**Ctrl+B**) for the row the value references and Referencing rows for the
    tables that reference this row; a table tab opens with a `WHERE` filter on the key.
- Search in results: **Ctrl+F** over the grid (or in a table tab) or the search button in the panel above it — matching cells
  are highlighted, Enter / F3 select the next one and scroll to it (the selected one shows exactly where it matched); the same
  toggles as in the editor. It searches what is on screen: including unsaved edits, `NULL` as `<null>`.
  The funnel in the search row means Show only rows with matches: it works as a local filter (row counter, export).
- Jump to a column in a wide result: **Ctrl+G** (also from the SQL editor; `Esc` returns there), the column button in the
  panel above the grid or the same icon in its top left corner — a list of columns with a search by part of the name.
  Separators don't matter: “created at” and “createdat” both find `created_at`; a whole name, the start of a name and the
  start of a word rank higher. Arrows and **Enter** jump: the grid scrolls to the column, its cell in the current row is
  selected, and the column is briefly highlighted. The header of a column with a selection is highlighted, and the
  left/right arrows, Home and End scroll the grid to the selected cell.

## Export and import

- Data export (the button on the result panel or Export data… in the table context menu) — a dialog like DataGrip's:
  - formats **CSV**, **Excel (xlsx)**, **JSON** (an array of objects), **Markdown** (a table), **SQL INSERT**, **SQL UPDATE**;
    on the right, a preview of the first 10 rows;
  - CSV: header, delimiter (`,` `;` tab `|`), how to write `NULL`, transpose;
  - Excel: numbers and dates as Excel values, `NULL` as an empty cell, a bold frozen header, transpose, the query text
    on a separate sheet;
  - INSERT: table (by default the query's source), optionally several rows per INSERT;
    UPDATE: key columns for WHERE (by default the primary key), the other columns go to SET;
    literals as when editing cells (numbers unquoted, `E'…'` for a backslash in PostgreSQL);
  - rows: the loaded page or **all rows of the query** (the query runs again without a limit; for a table tab
    with its WHERE filter and sorting). Local filters and table sorting are applied;
  - the file is written in the background, the folder and settings are remembered; you can open the file right away
    or copy the text to the clipboard.
- Data import into a table (Import data… in the table context menu or the button on a table tab's panel):
  - files **CSV/TSV** (delimiter and encoding — UTF-8, UTF-16, Windows-1251 — are detected automatically), **Excel**
    (xlsx, xlsm, xlsb, xls, ods; sheet selection) and **JSON** (an array of objects, an array of arrays or JSON Lines);
  - file columns are matched to table columns by name (ignoring case, spaces, `_` and `-`) or by order; on the right,
    a preview of the first 10 rows as they will be written: `<generated>`, `<default>`, `<null>`, value errors in red.
    Computed columns are not filled, a counter (serial, AUTO_INCREMENT) only if you choose it;
  - an empty field is `NULL`, in a required column the default value, in a required text column without a default an empty
    string; a quoted `""` is always an empty string. Excel habits are understood: `1,5`, `06.12.2026`, `TRUE`/`FALSE`;
  - all rows are checked before writing; the write is one transaction (inside the user's open transaction, a savepoint)
    in batches of 500 rows. A server refusal names the file row, and nothing in the table changes; MySQL warnings
    (truncation, value substitution) also stop the import;
  - optionally delete all table rows before importing (in the same transaction); the import can be stopped, and the open
    table tab is reloaded after it.

## Filters and data view

- Local filter per column: the funnel in the header opens a list of values with counts and search, checked values stay
  (like DataGrip). Filters of different columns combine; Show only … is in the cell menu.
- Table view: data page by page, a `WHERE` filter, server-side sorting, `COUNT(*)`, the column structure and DDL.

## Editing data

- Data editing works in a table tab and in a SQL console result if the query is simple (`SELECT … FROM table [WHERE …]`
  without JOIN, GROUP BY, DISTINCT, UNION) and the result contains the table's primary key. For a table without a primary
  key, the row is found by the values of all columns — the panel warns No primary key; full duplicates cannot be changed
  that way (the write would find more than one row and roll back):
  - double-click, F2, Enter or simply typing opens the cell editor; with a selection in a column, the value is written to all its cells;
  - the editor depends on the column type: numbers (a comma becomes a dot), JSON and UUID are validated on input;
    dates and timestamps get a calendar under the cell (for a timestamp the time and time zone are preserved, Now inserts
    the offset); boolean columns and enumerations (`enum` in MySQL and PostgreSQL) get a value list: double-click or Enter
    opens it, `t`/`f`/`1`/`0` picks an item, Enter or a click writes it, Space toggles true/false in all selected cells;
    Set NULL is in the menu;
  - new rows: **Alt+Insert** or the **+** button on the panel adds an empty row, **Ctrl+D** clones the selected ones
    (like DataGrip). New rows go to the end of the table; unset cells show what the server will assign:
    `<generated>` for a counter (serial, identity, AUTO_INCREMENT, SQLite rowid) and computed columns,
    `<default>` for the default value, `<null>`. A clone copies the values as they appear in the grid, except counters
    and computed columns. Delete removes an unsaved row, Ctrl+Z brings it back with its values;
  - after writing, a new row shows what the server saved (key, defaults, trigger changes):
    INSERT … RETURNING in PostgreSQL and SQLite, a read by key or `LAST_INSERT_ID()` in MySQL;
  - computed columns (`GENERATED … AS`) are read-only;
  - changed cells are highlighted, Ctrl+Z undoes the last change, the ↶ button undoes all;
  - closing a tab or quitting while changes are not written to the database is possible only after confirming
    Discard: they are never lost silently;
  - the eye button shows where the changes will go (connection and table) and which UPDATE, DELETE and INSERT will run;
    apply with the ↑ button or **Ctrl+Enter**. For connections with a red marker (production databases) the button and
    Ctrl+Enter always open a preview first, and you can write only from it (Save to production).
- Protection against data corruption while editing:
  - result columns are matched to the table by their position in the select list: only a column taken as is can be edited;
    expressions and renames (`user_id AS id`, `id::text`) are read-only, and a row is never searched by them;
  - the server determines the table's schema when the query has none, in the same session (search_path in PostgreSQL,
    the current database in MySQL);
  - changes go to the connection where the result came from, even if the console was switched afterwards;
  - all UPDATE, DELETE and INSERT run in one transaction; each must affect exactly one row: if the row was deleted,
    the key changed or is not unique, or a trigger cancelled the insert, everything rolls back. Inside a transaction opened
    by the user, the write goes through a SAVEPOINT and the transaction is not finished (the program warns about this);
  - rows with backslashes are written in a form independent of server settings (`E'…'` in PostgreSQL,
    `_utf8mb4 X'…'` in MySQL).

## Transactions and running queries

- Transaction mode — **Tx: Auto** or **Tx: Manual** (like Tx: Auto / Manual in DataGrip), separately for the console and
  for grid edits (console result, table tab); by default it comes from the connection settings:
  - manual: console statements and saved edits stay in an open transaction until you press ✓ Commit or ↺ Roll back
    on the same panel; after a rollback, data-panel edits are reloaded;
  - changing the mode does not finish an open transaction; a tab whose edits wait for a commit can be closed only after
    confirmation — closing rolls the transaction back.
- Queries run in a background thread: the interface does not freeze, and a query can be stopped (⏹).
- How many rows are requested is set by the page size in the result pager (500 by default); the chosen size applies to
  later runs of the script too. It works like `LIMIT`: extra rows are not requested from the server (PostgreSQL — a server
  cursor, MySQL — `sql_select_limit`, SQLite — reading stops). Your own `LIMIT` in the query wins.
- Each SQL console is a separate `.sql` file: the text saves itself a couple of seconds after an edit and on exit,
  and open tabs are restored on the next launch (see Settings and data).
- An SQLite file can be dropped into the window or passed on the command line.

## Look, fonts and language

- A JetBrains-IDE look: light and dark themes (the toggle in the top right), hand-drawn icons, the Standard, **Atom One**,
  **Catppuccin**, **Gruvbox**, **Nord**, **Rosé Pine**, **Tokyo Night** palettes and your own from files
  (see Themes), and a connection color (red for production, green for test, and so on) that highlights it in the tree,
  tabs and panels.
- The interface is available in English and Russian (the system language by default); other languages are added with
  translation files (see Languages).
- Settings (the gear in the top right or **Ctrl+Alt+S**): interface font and size, editor and grid font and size, window
  zoom, theme. Everything applies immediately and is saved. In Auto mode the editor and grid font is **Droid Sans Mono**
  at 100% display scaling and **JetBrains Mono** at 125% and above. Both are embedded in the program.
  You can also choose system fonts (Cascadia, Consolas…) and even proportional ones
  like Inter / Segoe UI. The interface font is Inter or
  Segoe UI from the system.
  **Ctrl+mouse wheel** over the editor or grid changes the code font size, **Ctrl+Plus / Ctrl+Minus / Ctrl+0** change the
  window zoom. The settings, theme and value windows close on **Esc**.
  Auto smoothing picks the mode when the window moves to another monitor. At 100% display scaling strokes snap to the pixel
  grid; at 125% and above soft smoothing is used. Each mode can be chosen by hand.
  The egui renderer antialiases shapes in grayscale.
- In the editor: the current line is highlighted, a frame surrounds the statement under the cursor, ✓/✗ and the execution
  time sit next to the statement; results have an Output tab with the execution log.
