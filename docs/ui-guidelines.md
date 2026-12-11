English | [Русский](ui-guidelines.ru.md)

# RowJoin UI Guidelines

Rules for anyone changing the interface: new windows, buttons, messages, texts. Theme and translation authors will find the "Color" and "Texts" sections useful. The full feature list is in [features.md](features.md), and the overview and build instructions are in [README.md](../README.md).

Status: effective since 1 December 2026; the code has been brought in line with these rules. Where the code disagreed with itself, the option that occurred more often, or was safer for the data, was chosen. Record new discrepancies in the last section.

## 1. Principles

1. **User data is never lost.** Script text lives in files and saves itself. Unsaved edits in a table must not be discarded silently: the action either refuses and explains what to do, or asks. Closing a tab does not delete a file.
2. **Writing to the database is a deliberate act.** A connection's red marker means a production database: edits go there only through a preview. A dangerous action is visible both by color and by wording.
3. **Dense and calm, like an IDE.** Flat icons, 1 px lines; the accent color is only for focus, selection, and the main action.
4. **Nothing is hardcoded.** Colors come from the palette, texts through `t!`, sizes through the `us()`/`cs()` scale. Then themes, translations, and scaling work without touching the core.
5. **One action — one name.** The same icon, the same verb, the same shortcut in the main menu, on the toolbar, in the context menu, and in the tooltip.
6. **State is always visible.** A query is running — a spinner, the elapsed time, and a "Stop" button. A button is disabled — the tooltip says why. A list is empty — it says so.

## 2. Color

The palette is obtained as follows: `let p = theme::pal(ui.ctx());`. Values are set by theme files (`assets/themes/*.toml`); the full set of keys is in `standard.toml`.

Rules:

- UI code contains no `Color32::from_rgb(…)` and no `Color32::WHITE`. Exceptions: DBMS brand colors (`navigator::driver_color`) with white text on them, and shadows (black with transparency).
- Secondary text is `.color(p.weak)`, not `.weak()`: `weak()` takes egui's color, not the theme's.
- Color is not the only carrier of meaning: an error is a red color **and** an icon or a word.
- New token: a field in `Palette` (the `palette!` macro in `theme.rs`), values in both sections of `standard.toml`, a row in [README.md](../README.md#themes), "Themes" section. If it is a text color, add a pair to the contrast test in `theme.rs`.

| Role | Tokens | Where |
|---|---|---|
| Surfaces | `panel`, `editor`, `grid_header` | panels and side windows; editor, tables, windows; grid headers and row numbers |
| Lines | `border`, `input_border`, `grid_line` | separators and frames; field and window frames; the grid |
| Text | `text`, `weak`, `disabled`, `gutter` | primary; secondary (tips, time, breadcrumbs); disabled; line numbers and `<null>` |
| Interaction | `hover`, `selection`, `accent`, `on_accent` | hover background; selection; focus, active element, primary button, link; text on an `accent` fill |
| Grid | `row_sel`, `cell_sel`, `cell_changed`, `cell_deleted` | the selected row; the selected cell; a changed cell not yet written; a row marked for deletion (not yet deleted from the database) |
| Editor | `caret_line`, `stmt_box`, `kw` … `qident` | the current line; the frame of the statement under the cursor; SQL syntax highlighting |
| Search | `find_match` | matched text in the editor, matched cells in the grid; the current match in the editor also gets an `accent` frame, in the grid a cell selection |
| Semantic | `green`, `red`, `orange`, `blue`, `violet` | see below |
| egui widgets | `widget`, `widget_hover`, `widget_active`, `icon` | sliders, checkboxes; icons without their own color |
| Connections | `conn_swatch`, `conn_tint` | the connection's color marker; the background of its tabs and rows |

Semantic colors:

- **red** — error, stop, deletion, production database. Nothing else;
- **orange** — needs attention but is not an error: unsaved changes, a warning, a key column;
- **green** — success, "run", "write to the database";
- **blue and violet** — object types (table, schema, view);
- `accent` is not used for statuses.

## 3. Fonts

The interface uses `theme::ui_font(size)`, code and data use `theme::mono(size)`. Sizes are given for the base scale of 13 px; the user's scale is applied inside.

| Step | Size | Where |
|---|---|---|
| Caption | ui 11 (`TextStyle::Small`) | badges, hints under fields, group headers in lists |
| Compact | ui 12.5 | result tabs and pill tabs, panel text buttons, calendar |
| Primary | ui 13 (`Body`, `Button`) | everything else |
| Dialog title | ui 15, `strong()` | the first line of a modal window |
| Heading | ui 17 (`Heading`) | window titles, if needed |
| Data | mono 13 | editor, grid cells |
| Data, secondary | mono 12.5 | log, filter, SQL preview, line numbers |

Do not introduce other sizes (exception: the large inscription on the start screen). The steps should become constants in `theme.rs`, so numbers are not written in every file.

- `strong()` — headings, the primary button, the name of the current object.
- Italics — only in SQL highlighting.
- A long single-line string is truncated with an ellipsis (`Label::truncate`); the full text is in the tooltip.

## 4. Sizes and spacing

Everything related to text is computed through the scale: `theme::us()` for the interface, `theme::cs()` for the editor and the grid. Line thickness is not scaled.

| What | Value |
|---|---|
| Control height | 24, not less than 24 even at a reduced scale (`us(24.0).max(24.0)`) |
| Icon button | 26 × 24, icon 16 |
| Tree row | 24 |
| Grid row | 26 (via `cs`) |
| Autocomplete hint row | 22 |
| Editor tab strip | 30; result tabs and pill tabs — 26 |
| Spacing step | 2 · 4 · 6 · 8 · 12 · 16 |
| Tree level indent | 18 |
| Rounding | 4 — fields, buttons, backgrounds, frames; 6 — tabs, menus; 8 — windows and floating panels |
| Lines | 1 px; the frame of the edited cell and focus — 1.5 |
| Shadows | only for windows, menus, and floating panels (set in `theme.rs`) |

In dialogs: 8 from the title to the content, 8 between groups, 12 before the button row (the `widgets::gap` constants). "Label — field" grid: 12 horizontally, 8 vertically, one label-column width across all forms (`widgets::form_grid`). A field followed in its row by a button or an icon is narrowed by exactly its width: the row is no wider than the other fields.

Modal window widths: 380 — a confirmation or a single input field; 480 — a form; 700 — a preview; wider — as the content requires (export).

## 5. Surfaces and layers

The interface is built from three layers, no more.

| Layer | Background | Border | Shadow | Where |
|---|---|---|---|---|
| Frame | `panel` | `border` separators, 1 px | none | toolbars, tree, headers, status line |
| Content | `editor` | `border` | none | editor, grid, input fields, buttons |
| Floating | `editor` | `input_border` | for menus, tooltips, and floating panels — `popup_shadow`, for windows — `window_shadow` | menus, tooltips, autocomplete, windows, pager, notifications |

- A connection's color (`conn_tint`) replaces `panel` on a tab's toolbar, on the tabs themselves, and on the tree rows of that connection. The content — the editor and the grid — stays on `editor`.
- Only the floating layer has a shadow. There is always exactly one frame, 1 px: two adjacent frames are never drawn.

## 6. Element states

A common model for all interactive elements.

| State | Appearance |
|---|---|
| Normal | An element with an outline has an `editor` background and an `input_border` frame; a flat element (icon button, menu item, tab, tree row) has no background |
| Hover | `hover` background; a flat element gets a `hover` backing with rounding 4 |
| Pressed | `selection` background, `accent` frame |
| Keyboard focus | `accent` frame, 1 px. In egui, focus and pressed are one state |
| Selected | in lists and menus — `selection` background; in the grid — `row_sel` and `cell_sel`; a tab or pill tab looks like the floating layer: `editor` background (or the connection color) and a frame |
| Open (a list is expanded) | `hover` background |
| Disabled | 50% transparency — for built-in egui widgets and for the checkboxes and radio buttons from `widgets.rs`; for icon buttons and panel text buttons — the `disabled` color |
| Error | `red` frame or text |
| Changed but not written | `cell_changed` background and a green stripe on the left |
| Marked for deletion but not deleted | `cell_deleted` background, a 3 px red stripe at the row number, the original values struck through in `weak`; editing such a row is unavailable |
| New row, not yet written | the whole row — `cell_changed` background, a 3 px green stripe at the row number (no stripes on cells); unset cells show in `gutter` what the server will assign: `<generated>`, `<default>`, or `<null>` |

Rules:

- Hover and pressed do not change the element's size or position (`expansion` is 0).
- Every interactive element responds to hover. A filled button does too: on hover `accent` is slightly darker, on press even darker. Shades are computed from `accent` in code, so themes do not have to define extra colors.
- Selected and focused are distinguishable in both the light and the dark theme: selection by fill, focus by frame.

## 7. Elements

All elements in all states are shown by the debug gallery:

```powershell
$env:ROWJOIN_OPEN_GALLERY = "1"; cargo run
```

`"2"` opens the second page: checkboxes, menus, messages, the palette. Style changes and new themes are checked on the gallery. Hover and pressed states of built-in widgets are shown there by substituting the style, without a mouse.

Ready-made elements are in `src/ui/widgets.rs`: `primary_button`, `danger_button`, `dialog_title`, `dialog_subtitle`, `window_title`, `form_grid`, `checkbox` and `Check`, `radio_value` and `Radio`, `combo`, `status_line`, the `gap` spacings, the `keys` shortcuts. A new dialog is assembled from them.

| Element | Construction | States |
|---|---|---|
| Button (`ui.button`) | `editor` background, `input_border` frame, rounding 4, padding 8 × 3, height 24 | hover — `hover` background; pressed and focus — `selection` background and `accent` frame; disabled — 50% |
| Primary button | `accent` fill, `on_accent` text, `strong()` | hover and pressed — darker `accent`; disabled — 50% |
| Danger button | like a normal button, `red` text | as a normal button |
| Icon button (`icons::button_ex`) | no background, icon 16 in a 26 × 24 box | hover — `hover` backing, rounding 4; disabled — `disabled` icon; active mode (e.g. filter) — `accent` icon |
| Panel text button (`icons::text_button`) | no background, 12.5 text and a `weak` chevron | hover — `hover` backing; disabled — `disabled` text |
| Input field (`TextEdit`) | `editor` background, `input_border` frame, rounding 4; the in-field hint is `weak` | hover — unchanged; focus — `accent` frame and a `text`-colored cursor; read-only — no background |
| Dropdown (`ComboBox`) | like a button, chevron on the right | hover — `hover`; open — `hover`; items like menu items, the selected one — `selection` background |
| Numeric field (`DragValue`) | like a button; on click it becomes an input field | as a button and an input field |
| Numeric field with arrows (`widgets::spin`: year, hours, minutes in the date window) | like an input field; two chevron arrows on the right, `weak`, one above the other, width fit for the given number of digits | focus — `accent` frame, the whole number selected, typing replaces it; arrow under the mouse — `hover` backing, pressed — `selection`; ↑/↓ and the mouse wheel — ±1; the number is applied when all digits are typed, on Enter, and when leaving the field |
| Checkbox, radio button | a 14 square with rounding up to 4, a 14 circle; `editor` background, `input_border` frame | hover — darker frame; checked — `accent` fill, check mark or dot in `on_accent`; disabled — 50% |
| View switcher (`pill_tab`: "Data / Columns / DDL", "Results / Output") | height 26, no background | hover — `hover`; selected — `editor` background, `input_border` frame |
| Editor tab | height 30, rounding 6, icon 16, text 13 | normal — `weak` text, on a colored connection the background is its color at 50%; hover — `hover` and `text` text; active — `selection` background (or the connection color), a frame, `text` text, and a 2 px stripe at the bottom: the connection's `conn_swatch`, or `accent` if it has no color. This makes the active tab visible even among tabs of one connection; the close cross is visible on the active and the hovered tab |
| Result tab | height 26, like a view switcher | plus a pin icon and an `orange` dot if there are unsaved changes |
| Tree row | height 24, level indent 18, icon 16 | hover — `hover` backing (weaker on a colored connection background); selected — `selection` backing, rounding 4 |
| Grid cell | height 26, monospace 13, padding 7, numbers right-aligned | selected row — `row_sel`, cell — `cell_sel`; editing — `accent` frame 1.5, error — `red` 1.5; changed — `cell_changed` and a `green` stripe 2 px; marked for deletion — `cell_deleted` background, struck-through `weak` text, and a `red` stripe 3 px at the row number; new row — `cell_changed` and a `green` stripe 3 px at the row number; NULL — `<null>` in `gutter`; unset in a new row — `<generated>` (right-aligned in a numeric column), `<default>`, `<null>` in `gutter` |
| Menu | `Frame::menu`: `editor` background, `input_border` frame, rounding 6, padding 6, shadow | item without a frame; hover — `hover`; shortcut on the right in `weak`; `border` separator |
| Tooltip | `Frame::popup`: like a menu | — |
| Window, modal window | `editor` background, `input_border` frame, rounding 8, padding 14, window shadow | — |
| Floating panel (pager) | rounding 8, shadow; space is left under the last grid row for it (`PAGER_SPACE` in `tabs.rs`): the last and new rows scroll above the pager | — |
| Scrollbar | floating: 2 px, 10 px on hover; `widget` color | hover — `widget_hover`; dragging — `widget_active` |
| Link | `accent` text | hover and focus — underlined |
| Separator | a `border` line 1 px; on a toolbar — the vertical `icons::separator` | — |
| Spinner | 12, `accent` color | — |
| Status line | `panel` background; icon 12 and the first line of the message | success — `Check` in `green` and `weak` text; error — `Cross` and `red` text |

The view switcher (`pill_tab`) and list selection (`selectable_label`) are different elements. The switcher changes what is shown in the area. List selection chooses a value: a dropdown item or a menu item.

## 8. Icons

- Icons only from `icons.rs`: vector, 16 × 16 grid, 1.3 line, drawn with egui primitives. A new icon is a new `Icon` variant and its geometry in the same grid.
- `Icon::color` provides the default color (for some icons it is semantic). Override it only to show a state, e.g. an active filter is highlighted with `accent`.
- Sizes: 16 — toolbars, tree, tabs; 14 — compact places (result tabs, switchers, status line); 12 — chevrons and indicators.
- Unicode symbols instead of icons (✔, ✖) are not used: the user's font may not have them.

| Icon | Meaning |
|---|---|
| `Run`, `RunScript`, `Stop` | run a query, run a script, stop |
| `Refresh` | re-read data from the database |
| `Plus`, `Edit` | create; properties or rename |
| `Open`, `Copy`, `Export` | open a file, copy, export |
| `Filter` | local filter (and "show only rows with matches" in search) |
| `ArrowUp`, `ArrowDown` | previous and next search match |
| `RowAdd`, `RowClone`, `RowDelete` | add a row, clone the selected rows, mark them for deletion (`RowDelete` is `red`); on the data toolbar — before `Revert`, `Eye`, `Submit`, as a separate group |
| `Eye`, `Submit`, `Revert` | preview changes, apply to the database, revert changes |
| `Commit`, `Rollback` | commit and roll back a transaction (COMMIT, ROLLBACK); not `Check` and not `Revert`: on the result toolbar they stand next to "Apply" and "Revert" |
| `Pin`, `PinFilled` | pin a result |
| `Close` | close a tab or a window |
| `Minimize` | hide a panel without closing its content (the results panel) |
| `Check`, `Cross` | "success" and "error" statuses |

## 9. Buttons and toolbars

- **Icon button** — `icons::button` or `icons::button_ex(…, enabled, color, …)`. A tooltip is required: it is the button's name for the user. If the button is disabled for a non-obvious reason, the tooltip explains the reason. This is already done for "Refresh" with unsaved edits.
- **Text button on a toolbar** — `icons::text_button`, for dropdown values (page size, connection).
- **Dialog button** — `ui.button`.
- **Primary dialog button** — one per window: `accent` fill, `on_accent` text, `strong()`. A **dangerous** one (delete, write to a production database) has red text. They are drawn by `widgets::primary_button` and `widgets::danger_button`, not each dialog in its own way.

Toolbar, left to right:

1. execution: "Run", "Script", "Stop";
2. object actions: copy, export.

Keep the SQL editor toolbar short: only "Run", "Script", and "Stop" are on it, and after the separator — the transaction mode ("Tx: Auto" / "Tx: Manual", `icons::text_button`) and the transaction buttons while a transaction is open or manual commit is on. Files and renaming belong in the main menu and the tab menu, not as icons. How many rows to request is set by the page size in the result pager: the size chosen there also applies to subsequent script runs; there is no separate "Limit" on the toolbar.

On the right — context: connection, time, row count. Groups are separated by `icons::separator`. On similar toolbars (query result and table data) the button order is the same.

The transaction block is the same on the console toolbar and on data toolbars (query result, table data) — `tx_controls` in `tabs.rs`: the mode, "Commit", "Rollback", the orange "Transaction" label while it is open. On a data toolbar it stands immediately after the edit buttons and is visible while the data can be edited or a transaction is open in its session. The default mode comes from the connection settings; changing the mode does not end an open transaction.

## 10. Menus

- The main menu and context menus are `Popup::menu` and `context_menu`; after choosing an item the menu closes (`ui.close()`).
- A shortcut is shown via `shortcut_text`, not in the item's text.
- `separator` divides groups. A dangerous item ("Delete…") comes last.
- An item that is available in this place is disabled (`add_enabled`). An item that makes no sense here is not shown (e.g. "Set NULL" for a `NOT NULL` column).
- The grid cell menu, in groups separated by separators: cell editing ("Edit…", "Set NULL", "Revert changes in selected cells"); rows ("Add row", "Clone row" or "Clone N rows", "Delete" — it only marks, writing is separate); copying and export; filter and value viewing. In the row-number menu — copying and the same row items.

## 11. Dialogs

Two kinds:

- **Modal window** (`egui::Modal`) — an answer is needed: a confirmation, input, a form, a write preview.
- **Tool window** (`egui::Window`) — does not hinder work: settings, theme, value viewing, "About".

Layout of a modal window, top to bottom:

1. Title — `widgets::dialog_title` (`ui_font(15).strong()`, on the left, no icon). If needed, a second line — `widgets::dialog_subtitle` in `weak`: the connection name, the data source.
2. Content. Forms use a "label — field" grid.
3. Validation error — above the buttons, on the left: `status_line` (a cross and red text).
4. Button row on the right: **[Cancel] [Primary]**, the primary one at the far right. Additional actions ("Test connection", "Copy SQL", "Copy to clipboard") — at the left edge.

A tool window is laid out the same way, except the title is `widgets::window_title`: the same text on the left and a "Close (Esc)" button on the right in the same line; window icon buttons (e.g. "Copy") — to the left of it. The egui title bar is not shown (`title_bar(false)`): the titles of all windows look alike. A tool window opens in the center and is dragged by its free space.

The window size does not jump:

- a window with tabs or content variants (connection tabs, SSH login method) keeps the height of its tallest variant: switching does not change the window size and does not shift the buttons;
- if a message appears under a "Test" button or above the button row, space for one line is always there;
- a field is not hidden but disabled when its value is currently not needed (SSL is off — the SSL fields are visible but unavailable).

Keys and focus:

- **Esc** — cancel in any modal window and tool window. A tool window closes on Esc if no text is being entered at that moment and no list is expanded; of several, the topmost closes.
- **Enter** — the primary action if the window has only single-line fields (renaming, password).
- **Ctrl+Enter** — the primary action in complex windows: a form, export, a write preview. The shortcut is stated in the primary button's tooltip.
- A window opened for input (renaming, password, connection) puts focus in the first field. Other windows do not touch focus.
- Clicking outside a window closes it only if there is nothing to lose in it (a confirmation, a preview). A click outside does not close a form with entered data.

While an action is running, the primary button is disabled, with a spinner and text ("Saving…") beside it. "Cancel" is available if the operation can be interrupted.

## 12. Messages and confirmations

| Channel | When |
|---|---|
| Status line, `notify(msg, error)` | an instant response to a just-performed action — the user is looking at the same place: connected, copied, "Saved: { $path }" on Ctrl+S, "Replaced: { $n }", a refusal ("Nothing to undo", "There are unsaved changes: apply (Ctrl+Enter) or discard them"). The message stays until the next one; the first line is visible, the whole text is in the tooltip |
| Notification, `toast(level, msg)` (`ui::toast`) | something that must not be missed or must be read in full (see below) |
| In place | the error belongs to a specific place: a query error in the results panel, a tree node error, a validation error in a dialog. This is better than the status line and a notification |
| Modal confirmation | only an irreversible destructive action: deleting a connection, writing a batch that deletes rows (an SQL preview with a red warning and a `danger_button`) |

A notification is a card in the bottom-right corner, above the status line (12 offset, like the pager; if the pager is under the stack, it stands above it). New ones at the bottom, no more than five. The following goes there:

- **the outcome of a background operation** that finished while the user was busy with something else: an export to a file (one notification from "Export: loading all rows…" to "Export finished: { $rows } → { $path }" with "Open" and "Show in folder" buttons), a failed write of edits to the database if the preview window did not open again (a successful write goes to the status line: editing is frequent, the result is visible in the grid), a COMMIT/ROLLBACK failure, a connection error, a broken connection, and a disconnect for idleness;
- **a failure to write user data** — settings, a script file, a password in the store: this must not be overwritten by the next status-line message;
- **something that must be read in full or acted on**: remarks at startup (settings and password migration, errors in theme and translation files), a created theme copy with its file path.

Appearance and lifetime:

| Kind | Icon | How long it stays |
|---|---|---|
| Operation in progress | `accent` spinner | until its outcome replaces it — in the same place |
| Success | `Check`, `green` | fades itself: 3 s + 1 s per 15 characters, from 4 to 12 s |
| Information | `Info`, `icon` | the same |
| Warning | `Warning`, `orange` | until dismissed |
| Error | `Cross`, `red`, red text, a "Copy" button | until dismissed |

- The countdown runs only while the window has focus and the mouse is not over the notifications: an outcome that arrived while the user was in another program will wait for them.
- A repeat of the same message does not spawn copies: the notification moves to the bottom and gets a "×N" counter.
- The headline is the message itself; the second line (`weak`, `COMPACT`) holds details: the database error text. Long text is cut to 6 lines, in full in the tooltip.

- An action whose result is not immediately visible is confirmed: copying to the clipboard in the status line, writing a file by notification.
- An action that would lose unsaved work is not performed silently:
  - refreshing and paging refuse and explain what to do: "There are unsaved changes: apply (Ctrl+Enter) or discard them";
  - closing a tab, "Close others", and quitting the program ask: "Discard and close" (or "Discard and quit") or "Cancel". Changes cannot be written directly from this window: writing to a production database goes only through a preview. So the user presses "Cancel" and applies the changes in the usual way.
- A database error text is shown as is, inside the wrapper "Cannot …: { $error }" (e.g. "Cannot open the file: { $error }").

## 13. Empty states and waiting

- Any area with a list or data shows an empty state: text in `weak` and, if possible, an action link. Example — a tree without connections.
- Loading: a size-12 spinner in `accent` and text in `weak` ("Loading…").
- A long operation: the run button is disabled, "Stop" is enabled, time is running. Cancellation is `Action::Cancel`.

## 14. Keyboard and mouse

Current shortcuts:

| Where | Shortcut | Action |
|---|---|---|
| Everywhere | `Ctrl+]` | new console |
| | `Ctrl+R` | hide or show the script results panel (hide is the same as the dash in its header); a new run brings back a hidden panel |
| | `Ctrl+Alt+S` | settings |
| | `Ctrl+Plus`, `Ctrl+Minus`, `Ctrl+0` | zoom |
| | `Ctrl+wheel` | font size over the editor or the grid |
| | `Ctrl+F` | search where the focus is: in the script or in the grid (without focus — in the tab content) |
| | `F3`, `Shift+F3` | next and previous match; in the search field the same — `Enter` and `Shift+Enter` |
| | `Alt+C`, `Alt+W`, `Alt+R` | in the search field: match case, whole word, regular expression |
| | `Esc` | close the search row (focus returns to the text or the grid) |
| Editor | `Ctrl+Enter` | run the statement under the cursor or the selection |
| | `Alt+X` | run the whole script |
| | `Ctrl+Space` | hints; `Tab` or `Enter` — accept, `Esc` — close |
| | `Ctrl+H` | find and replace; `Enter` in the replace field — replace the current match, `Ctrl+Alt+Enter` — replace all |
| Grid | arrows, `PageUp`/`PageDown`, `Home`/`End`, `Ctrl+Home`/`Ctrl+End` | movement; with `Shift` — selection in a column |
| | `Ctrl+G` | go to a column by name — at any focus, including from the editor (the same — the column button in the toolbar above the grid and the icon in its top-left corner); arrows and `Enter` — choose, `Esc` — close and return focus to where it was |
| | `F2`, `Enter`, or typing a character | edit a cell; `Enter` — write into the cell, `Esc` — cancel |
| | `Ctrl+Enter` | apply changes to the database |
| | `Ctrl+A`, `Ctrl+C`, `Ctrl+Z`, `Space` | select a column, copy, undo, toggle a boolean value |
| | `Alt+Insert`, `Ctrl+D` | add a row at the end of the grid; clone the selected rows (copies at the end); also work from an open cell editor — what was typed is written first |
| | `Delete` | mark the selected rows for deletion or unmark them; remove an unsaved new row |
| Dialogs | `Esc`, `Enter`, `Ctrl+Enter` | see section 11 |

Mouse: a double click opens or changes the main object (a table — its data, a tab — renaming, a cell — editing, a node — expand). The middle button closes a tab. A right click selects the element and opens the menu.

Rules:

- `Ctrl+Enter` everywhere means "run" or "apply" in the current context.
- Spelling: `Ctrl+Enter`, `Ctrl+Alt+S` — no spaces, key names in Latin. Mouse: "Ctrl+click", "Ctrl+wheel".
- In a tooltip the shortcut stands in parentheses at the end: "Run the whole script (Alt+X)". In a menu — via `shortcut_text`. It is not written into button text.
- A shortcut and a menu item do the same thing.
- A new shortcut is added to the list in the "Shortcuts and about" window. First check that it is not taken.
- Shortcuts that the code shows itself (tooltips, `shortcut_text`, the shortcuts window) are taken from `widgets::keys`, not written as literals.

## 15. Texts

### What gets translated

All visible text goes through `t!`/`t_static!` and exists in `ru.ftl` and `en.ftl`. Not translated:

- SQL keywords and identifiers: `SELECT`, `WHERE`, `DDL`, `NULL`, `NOT NULL`, `PK`;
- product and format names: PostgreSQL, SQLite, SSL, UTF-8, CSV;
- syntax examples (`schema.table`).

### Rules

This subsection also covers the Russian wording, so Russian examples are kept where the rule is about the Russian language; general examples use the real English strings from `en.ftl`.

- **Buttons and menu items** — a verb in the infinitive: «Открыть» ("Open"; `menu-open-script` is "Open script…"), «Сохранить копию в .sql…» ("Save a copy as .sql…"). A noun — only for windows and sections: «Настройки…» ("Settings…"), «Тема…» ("Theme…").
- **Ellipsis "…"** (a single character) is used when another step is needed after the click: a dialog, a file choice, a confirmation. One action is written identically everywhere: in the menu, on the button, in the context menu, in the icon tooltip. A button that acts inside the dialog itself ("Delete", "Rename") and a window title are written without an ellipsis.
- **Case.** Capitalized: labels, headings, tooltips, messages. Lowercase: hints inside fields (`hint_text`) and fragments substituted into other messages (`{ $error }`, `{ $reason }`) — they have no final period either. Type labels (table, function, data type) in autocomplete hints and column descriptions are also lowercase, like data («таблица», «функция», «тип» — "table", "function", "type").
- **Assembly from pieces.** An interface string is not assembled in code from Russian or English words: even a service message about a query goes through translation.
- **Period.** Not used in a single sentence. In a text of two or more sentences it is used after each.
- **Errors**: "Cannot <what to do>: { $error }" (e.g. "Cannot open the file: { $error }"). If the cause is known in advance, describe the situation and the way out: "The file { $file } already exists; choose another name" (`scripts-rename-exists`).
- **Quotes.** Russian «ёлочки» (angle quotes) — around user object names: «{ $name }». In the English strings, curly quotes are used instead (“{ $name }”). Straight quotes — only in code and format examples.
- **Dash and ё.** In Russian, an em dash " — " with spaces; the letter "ё" everywhere, never "е" in its place; in ranges an en dash "–" without spaces («из 30»-style ranges such as "между 3–5"). These three rules are specific to Russian texts.
- **Number** — through a Fluent choice (`{ $n -> [one] … }`, with Russian additionally needing the [few] and [many] forms); strings are not glued together in code.
- In `en.ftl` the rules are the same, with sentence case: "Open script…", not "Open Script…".

### Russian UI glossary

The table below records the Russian wording rules for a Russian translator. Russian terms are kept as written in `ru.ftl`; the explanations are in English. "We write" is the prescribed Russian wording, "We don't write" is the wording to avoid.

| Concept | We write | We don't write |
|---|---|---|
| a connection to a database | подключение | соединение (that word is used for a JOIN) |
| a tab with the SQL editor | консоль; its file is a скрипт | |
| a table column | колонка | столбец |
| saving a file or settings | сохранить | записать |
| sending changes to the database | применить, записать в БД | сохранить |
| data from the database anew | обновить | перечитать |
| files from disk anew | перечитать | обновить |
| unloading to a file or the clipboard | экспорт | |
| not yet sent to the database | несохранённые изменения | правки |
| a NULL value in data | `<null>`; in actions — `NULL` («Задать NULL») | |

**English UI wording.** The wording consistently used in `en.ftl` (only what is actually visible there):

- a connection — "connection" (`action-new-connection` = "New connection…", `no-connection` = "No connection"), never the Russian "соединение" sense;
- the SQL editor tab — "console" (`action-new-console` = "New SQL console"); its file — "script" (`menu-open-script` = "Open script…", `console-save-copy` = "Save a copy as .sql…");
- a table column — "column" (`columns-name` = "Column");
- saving a file or settings — "Save" (`button-save` = "Save", `console-saved` = "Saved: { $path }", `settings-save-failed` = "Cannot save the settings: { $error }");
- sending changes to the database — the buttons say "Apply" (`value-apply` = "Apply", `tabs-apply` = "Apply changes to the database (Ctrl+Enter)", `edit-preview-apply` = "Apply"), while result messages say the changes were saved ("The changes have been saved to the database", `tabs-saving` = "Saving…");
- data from the database anew — "Refresh" (`action-refresh` = "Refresh"); files from disk anew — "Reload" (`theme-reload` = "Reload", `settings-translations-reload` = "Reload");
- unloading to a file or the clipboard — "Export" (`export-title` = "Export data");
- not yet sent to the database — "unsaved changes" (`tabs-unsaved` = "There are unsaved changes: apply (Ctrl+Enter) or discard them");
- a NULL value in data — `<null>`; in actions — "Set NULL" (`grid-menu-set-null`);
- transactions — "Commit" / "Rollback" (`console-commit` = "Commit transaction (COMMIT)"), and the mode button reads "Tx: Auto" / "Tx: Manual" (`tx-button-auto`, `tx-button-manual`).

## 16. Scale and accessibility

- Sizes related to text go through `us()`/`cs()`; a control is never below 24.
- A test in `theme.rs` checks contrast: text on its background at least 4.5, `on_accent` on `accent` and `weak` on `panel` at least 3, SQL highlighting at least 2. A new text color is added to the test.
- An icon button without a tooltip is unacceptable.
- In the grid, the editor, and dialogs, everything done with the mouse is also done with the keyboard.

## 17. UI change checklist

- [ ] Colors from the palette, no `Color32` literals.
- [ ] Buttons, checkboxes, radio buttons, lists, and window titles — from `widgets.rs`.
- [ ] Texts through `t!`, present in `ru.ftl` and `en.ftl`, written according to section 15.
- [ ] Sizes through `us()`/`cs()`, values from the scale in section 4.
- [ ] Icon buttons have a tooltip; disabled ones state the reason.
- [ ] Dialog: Esc, Enter, or Ctrl+Enter, focus in the first field, button order; the title from `widgets.rs`, `gap` spacings; the size does not change when switching tabs and when messages appear.
- [ ] Unsaved data is not lost; writing to a production database goes through a preview.
- [ ] There is an empty state and a waiting indicator.
- [ ] A new shortcut — in the "Shortcuts and about" window.
- [ ] Checked on the gallery and in the program window, in the light and dark themes, at a reduced and an increased scale.

## 18. Deviations from the guidelines

All discrepancies found on 1 December 2026 have been fixed. A check on 3 December 2026 found and fixed: the egui title bar on tool windows (the title differed from modal windows), the jumping height of the connection dialog and the SSH window, accent icons in export and preview headers, inconsistent spacings in dialogs, mismatching label columns in "Settings", a validation error without an icon. Record new ones here: the file, the place, and which rule is violated.

Conscious exceptions:

- DBMS brand colors and white text on them — not from the palette (`db_badge::DbBadge::color`);
- the large inscription on the start screen (30 px) — outside the font scale;
- the "ƒ", "K", "T" badges in autocomplete hints — letters, not icons;
- the search-row toggles "Aa", "ab", ".*" — text labels, as in an IDE (`find::toggle`);
- lowercase-starting strings: a continuation of a phrase («из 30», «или перетащите файл SQLite в окно» — "of 30", "or drop an SQLite file into the window"), type labels, fragments for substitution;
- geometry inside icons (`icons.rs`) — its own roundings and line thicknesses.
