### English translation of RowJoin.
### Format: Fluent, https://projectfluent.org/fluent/guide/
### To add your language, copy this file — see README, section “Languages”.

# The language's own name, shown in Settings.
language-name = English

## Languages and translations

lang-problem-file-name = { $file }: the file name must be a language code, e.g. de.ftl or pt-BR.ftl
lang-problem-read = { $file }: cannot read: { $error }
lang-problem-syntax = { $file }, line { $line }: { $error }
lang-problem-duplicate = { $file }: this language is already defined in { $first }; the file is skipped
lang-problem-no-name = { $file }: there is no language-name message, so the language is shown by its code
lang-problems-note =
    Translation files: { $n ->
        [one] { $n } issue
       *[other] { $n } issues
    }, see Settings for details
lang-reloaded = The list of languages has been reloaded
lang-dir-open-failed = Cannot open the translations folder: { $error }
settings-section-language = Language and translations
settings-language = Language
settings-language-auto = System default: { $language }
settings-language-missing = { $code } (file not found)
settings-language-coverage = { $language }: { $percent }% translated
settings-translations = Translations
settings-translations-folder = Translations folder
settings-translations-folder-tip =
    A <language code>.ftl file from here appears in the list of languages, e.g. de.ftl
    { $dir }
settings-translations-reload = Reload
settings-translations-reload-tip = Read the translation files again after editing or adding them

## Themes

theme-problems-note =
    Theme files: { $n ->
        [one] { $n } issue
       *[other] { $n } issues
    }, see the Theme window for details
theme-reloaded = The list of themes has been reloaded
theme-dir-open-failed = Cannot open the themes folder: { $error }
theme-copied = Theme “{ $name }” created: { $path }. Change its colors and press Reload.
theme-copy-failed = Cannot create the theme file: { $error }
theme-file-need-section = a [{ $key }] section is expected
theme-file-unknown-key = unknown key
theme-file-no-name = the theme has no name: add a line name = "…"
theme-file-need-string = a quoted string is expected
theme-file-need-color = a color like "#rrggbb" or "#rrggbbaa" is expected, found { $value }
theme-file-need-colors = a list of 7 colors like "#rrggbb" is expected
theme-file-duplicate = { $file }: theme “{ $name }” is already defined in { $first }; this file is skipped
theme-file-no-base = { $file }: extends: there is no theme “{ $base }”, missing colors are taken from the standard theme
theme-copy-name = { $label } (copy)
theme-copy-name-n = { $label } (copy { $n })
theme-file-header = # RowJoin theme. The file format is described in README, section “Themes”.
theme-file-header-hint = # Change the colors, save the file and press Reload in the Theme window.
theme-window-title = Theme
theme-palette = Palette
theme-missing = { $name } (file not found)
theme-variant = Variant
theme-light = Light
theme-dark = Dark
theme-custom = Custom themes
theme-folder = Themes folder
theme-folder-tip =
    {"*"}.toml files from here appear in the list of palettes
    { $dir }
theme-reload = Reload
theme-reload-tip = Read the theme files again after editing or adding them
theme-copy = Copy current
theme-copy-tip = Write the current theme to the themes folder as a starting point
theme-problems = Theme file issues
theme-standard = Standard

## Common

error-no-config-dir = the settings folder was not found
button-done = Done
button-reset = Reset
button-close = Close
window-close = Close (Esc)
rows-count = { $n } { $n ->
        [one] row
       *[other] rows
    }
button-cancel = Cancel
button-save = Save
file-filter-all = All files
loading = Loading…
nothing-found = Nothing found
action-new-connection = New connection…
action-new-console = New SQL console
action-refresh = Refresh
action-disconnect = Disconnect
action-open-table-data = Open table data
action-stop = Stop
action-rename = Rename…
button-close-others = Close others
file-open-failed = Cannot open the file: { $error }
action-open-sqlite = Open SQLite file…
action-copy = Copy
action-delete = Delete
action-rename-button = Rename
preview-section = Preview
no-connection = No connection
error-empty-response = empty response
settings-save-failed = Cannot save the settings: { $error }

## Connections

conn-ssl-disable = Disabled
conn-ssl-prefer = If available
conn-ssl-require = Required
conn-color-none = No color
conn-color-red = Red (production)
conn-color-orange = Orange
conn-color-yellow = Yellow
conn-color-green = Green (test)
conn-color-blue = Blue
conn-color-violet = Violet
conn-need-sqlite-file = Specify the SQLite database file
conn-need-host = Specify the host
conn-need-user = Specify the user
conn-dialog-new = New connection
conn-dialog-edit = Connection settings
conn-copy-name = { $name } (copy)
conn-copy-name-n = { $name } (copy { $n })
conn-field-driver = Database
conn-field-name = Name
conn-field-name-hint = filled in automatically
conn-field-color = Color
conn-field-file = File
conn-field-file-hint = path to .db / .sqlite
conn-browse = Browse…
conn-file-created = If the file does not exist, it will be created
conn-field-host = Host
conn-field-port = Port
conn-field-database = Database name
conn-optional = optional
conn-field-user = User
conn-field-password = Password
conn-field-folder = Folder
conn-field-folder-hint = no folder
conn-field-folder-pick = Pick an existing folder
conn-field-url-tip = Connection string: paste a URL (postgresql://, mysql://, mariadb://, sqlite:, jdbc:…) and the fields fill in. The password is not shown here.
conn-url-bad = Cannot read this connection string
conn-url-scheme = Unknown connection string type: { $scheme }
conn-testing = Testing the connection…
conn-test-ok = Success: { $version }
conn-test = Test connection
conn-closed = The connection is closed
conn-connected = { $name }: connected

## Autocompletion

completion-table = table
completion-function = function
completion-type = type
completion-schema = schema
completion-loading = Loading metadata…
completion-connect = Connect to see tables

## SQL editor: unknown names, object info, * expansion, formatting

diag-unknown-schema = Unknown schema { $name }
diag-unknown-table = Unknown table { $name }
diag-unknown-column = Table { $table } has no column { $column }
doc-table = Table
doc-view = View
doc-column-of = Column of
doc-more = …and { $n } more
goto-nothing = No table or column under the cursor
star-not-here = Alt+Enter expands * — put the cursor on * in a SELECT list
star-no-tables = The query has no tables to expand * into
star-subquery = { $name } is a subquery or CTE: its columns are not known
star-unknown-table = Unknown table { $name }
format-failed = Couldn't format: the statement wasn't recognized

## Query parameters and unguarded writes

params-title = Query parameters
params-hint = Values are inserted into the query as written: quote strings, e.g. 'abc'.
params-run = Run
unsafe-title = Change every row?
unsafe-delete = DELETE without WHERE will delete every row of { $table }.
unsafe-update = UPDATE without WHERE will change every row of { $table }.
unsafe-hint = Add WHERE to change only the rows you need.
unsafe-run = Run anyway

## Query history

history-title = Query history
history-search = Search
history-all-conns = All connections
history-empty = Nothing has been run yet
history-none-found = Nothing found
history-insert = Insert into console
history-clear = Clear history
history-clear-confirm = Click again to clear
history-copied = Query copied

## Go to table

goto-title = Go to table
goto-hint = Enter — data, Shift+Enter — structure
goto-search = Table name
goto-no-connections = Connect to a database to see its tables here
goto-none-found = No such table

## Database

db-ddl-not-found = DDL for { $table } was not found
db-index-expression = (expression)
db-sequence-unused = not used yet
db-source-no-access = No access to the source of { $name }
db-source-unsupported = This database cannot show the source of the object
db-mysql-temp-shadow = Cannot confirm the permanent table { $target }. Check whether a temporary table hides it.
db-mysql-engine-no-rollback = The { $engine } engine of table { $target } does not guarantee that changes can be rolled back
db-mysql-engine-unknown = Cannot determine the engine of table { $target }
db-edit-session-encoding = The session is not using UTF-8 ({ $encoding }): edited text would be stored garbled, and the grid would not show it. Run { $fix } and save again.
db-ddl-not-received = DDL was not received
db-mysql-no-database = No database is selected: specify the schema in the query (database.table)
db-not-countable = Rows can be counted only for SELECT queries
db-pg-detail = Detail: { $detail }
db-pg-hint = Hint: { $hint }
db-pg-position = Position: { $position }
db-object-not-found = { $name } was not found
db-pg-table-not-in-search-path = Table { $table } was not found in search_path
db-kind-table = table
db-kind-view = view
db-kind-matview = materialized view
db-kind-foreign = foreign table
db-kind-system = system
db-replay-forbidden = This query cannot be re-run while browsing the result
db-replay-schema-changed = The source schema has changed or is unknown. Run the original query again in the console.
db-statement-failed =
    Statement { $index } of { $total }:
    { $error }
db-tx-state-failed = Cannot check the transaction state: { $error }
db-edits-rolled-back = The batch of changes has been rolled back.
db-edits-rollback-failed = Cannot roll back the batch: { $error }. Check the data before retrying.
db-edits-tx-lost = Cannot return to the savepoint: { $error }. The server seems to have rolled back the whole transaction, so the changes made in it before saving are gone too. Check the data before you continue.
db-tx-begin-failed = Cannot start a transaction: { $error }
db-edit-row-not-found = the row with the original values was not found: the data has been changed or deleted — by another session, a trigger or a foreign key (cascade, SET NULL) after earlier statements of this batch. Compare your changes with fresh data or save related rows separately
db-edit-row-not-unique = the statement would affect { $n } { $n ->
        [one] row
       *[other] rows
    } instead of one: the key is not unique
db-edit-rows-unknown = the server did not report how many rows were changed
db-edit-insert-skipped = the server did not insert the row: a trigger or a rule cancelled it
db-edit-server-warnings = the server would store something other than what was entered and sent a warning (this happens when sql_mode lacks STRICT_TRANS_TABLES): { $warnings }
db-commit-unconfirmed = The commit was not confirmed: { $error }. Check the data before retrying.
db-rollback-error = Rollback error: { $error }
db-edits-in-open-tx = The changes are in an open transaction and not committed yet: press Commit (COMMIT) or Rollback (ROLLBACK).
bytes-count = { $n } { $n ->
        [one] byte
       *[other] bytes
    }
db-edit-statement-problem =
    Statement { $index } of { $total }: { $problem }.
    { $sql }
db-edit-bad-statement =
    Internal error: expected an UPDATE or DELETE with WHERE or a single-row INSERT, got:
    { $sql }
db-edit-bad-fetch =
    Internal error: expected a SELECT, got:
    { $sql }

## Query results

result-summary-limited-total = Showing { $n } of { $total } { $total ->
        [one] row
       *[other] rows
    } (limit) · { $time }
result-summary-limited = Showing the first { $n } { $n ->
        [one] row
       *[other] rows
    }; there are more (console limit) · { $time }
result-summary-rows = { $n } { $n ->
        [one] row
       *[other] rows
    } · { $time }
result-summary-affected = Rows affected: { $n } · { $time }
result-summary-done = Done · { $time }
duration-ms = { $ms } ms
duration-s-ms = { $s } s { $ms } ms

## Editing data

value-kind-int = integer
value-kind-decimal = number
value-kind-bool = boolean
value-kind-date = date
value-kind-time = time
value-kind-datetime = date and time
value-kind-enum = enumeration
value-kind-text = text
value-kind-binary = binary data
value-hint-int = integer
value-hint-decimal = number, e.g. 109.00
value-hint-date = YYYY-MM-DD
value-hint-time = HH:MM:SS
value-hint-datetime = YYYY-MM-DD HH:MM:SS
edit-required = A value is required: the column is NOT NULL
edit-binary-readonly = Binary data cannot be edited here
edit-computed-readonly = { $column } is computed by the server (GENERATED) and cannot be set by hand
edit-need-int = An integer is expected
edit-need-decimal = A number is expected, e.g. 109.00
edit-ambiguous-comma = Ambiguous: is “{ $value }” { $fraction } or { $thousands }? Type the number with a dot or without a separator
edit-need-bool = true or false is expected
edit-need-date = A date in the YYYY-MM-DD format
edit-need-time = A time in the HH:MM:SS format
edit-need-datetime = A date and time in the YYYY-MM-DD HH:MM:SS format
edit-bad-json = Invalid JSON: { $error }
edit-need-uuid = A UUID is expected: 32 hexadecimal digits
edit-allowed-values = Allowed values: { $values }
edit-table-not-found = Table { $table } was not found
edit-columns-mismatch = Cannot match the result columns ({ $result }) with the columns of table { $table } ({ $expected }), so the result cannot be edited
edit-no-primary-key = Table { $table } has no primary key and no shown columns to identify its rows by
edit-view-no-key = { $table } is a view without a primary key, so its rows cannot be identified
edit-key-column-missing = The result has no primary key column “{ $column }” (taken as is, without expressions)
edit-binary-key = The key contains a binary value: only its text representation is available in the result
edit-not-single-table = the result is not from a single table
edit-not-single-table-detail = the result is not from a single table (a join, grouping, subquery or UNION)
edit-columns-read-failed = cannot read the columns of { $table }: { $error }
edit-schema-unknown = cannot determine the schema at the time of reading
edit-no-connection = no connection

## Export

export-delim-comma = Comma  ,
export-delim-semicolon = Semicolon  ;
export-delim-tab = Tab
export-delim-pipe = Vertical bar  |
export-need-table = Specify the table for the statements
export-need-key = Mark the key columns: UPDATE uses them to find the row (WHERE)
export-all-key = All columns are marked as key, so there is nothing to update
export-xlsx-no-preview = Excel is a binary format and cannot be shown as text
export-sheet-query = Query
export-sheet-result = Result
export-xlsx-too-big = An Excel sheet holds at most { $max_rows } rows and { $max_cols } columns, but { $rows } × { $cols } are needed
export-xlsx-write-failed = Cannot write the Excel file: { $error }
export-mkdir-failed = Cannot create the folder { $dir }: { $error }
export-write-failed = Cannot write the file: { $error }
export-scope-loaded = Loaded: { $rows }
export-scope-all-loaded = All rows: { $rows }
export-preview-first = Preview (first { $rows }):
export-need-file = Specify the file
export-title = Export data
export-copy-clipboard = Copy to clipboard
export-xlsx-binary = Excel is a binary format
export-to-file = Export to file
export-format = Format:
export-json-note = An array of objects: numbers and booleans unquoted, JSON columns nested, NULL as null
export-header = Column headers
export-transpose = Transpose (columns as rows)
export-delimiter = Delimiter:
export-null-as = NULL as:
export-null-hint = empty string
export-query-sheet = Query on a separate sheet
export-xlsx-note = Numbers and dates are written as Excel values, NULL as an empty cell
export-table = Table:
export-multirow = Several rows per INSERT, up to
export-update-key = Key for WHERE (used to find the row):
export-update-set = The other columns go to SET
export-rows = Rows:
export-all-rows-tip = The query runs again, without the row limit
export-all-query-rows = All rows of the query
export-local-filters = Local filters and sorting of the table are applied
export-unsaved-edits = Unsaved changes are not exported
export-file = File:
export-pick-file = Choose file…
export-file-exists = The file exists and will be overwritten
export-open-after = Open the file after export
export-nothing = Nothing to export: the result has no rows
export-all-query-rows-n = All rows of the query: { $n }
export-not-replayable = The query cannot be safely run again, so only the loaded rows will be exported
export-all-table-rows-n = All rows of the table: { $n }
export-all-table-rows = All rows of the table
export-with-where = (with the WHERE filter)
export-failed = Export failed: { $reason }
export-failed-closed = Export failed: the result is already closed
export-loading-all = Export: loading all rows…
export-failed-no-connection = Export failed: no connection to the database
export-failed-empty = Export failed: empty response
export-failed-columns-changed = Export failed: the result columns have changed; open the export again
export-copied = Copied to the clipboard: { $rows }
export-writing = Export: writing { $rows } to { $path }…
export-done = Export finished: { $rows } → { $path }
toast-close = Dismiss
toast-open-file = Open
toast-show-in-folder = Show in folder
toast-copy = Copy
toast-copied = Notification text copied

## Import

import-title = Import data
import-menu = Import data…
import-tip = Import data from a file… (CSV, Excel, JSON)
import-file-filter = Data
import-file = File:
import-pick-file = Choose file…
import-format = Format:
import-delimiter = Delimiter:
import-encoding = Encoding:
import-sheet = Sheet:
import-header = First row contains column names
import-null-as = NULL as:
import-null-hint = empty field only
import-csv-note = An empty field is NULL; in a required text column it is an empty string. A quoted "" is always an empty string.
import-excel-note = Numbers and dates are taken as Excel values, an empty cell is NULL.
import-json-note = An array of objects or one object per line (JSON Lines): keys are column names, null is NULL.
import-clear = Delete all table rows before importing
import-clear-warning = All rows of “{ $table }” will be deleted in the same transaction as the import
import-mapping = Table columns and what fills them:
import-skip = — leave unset
import-read-only-col = read-only
import-preview-first = First rows ({ $rows }) as they will be written
import-rows = Data rows: { $n }
import-reading = Reading the file…
import-loading-columns = Loading table columns…
import-columns-failed = Cannot get the table columns: { $error }
import-no-columns = the table was not found or has no columns
import-read-failed = Cannot read the file: { $error }
import-need-file = Choose a file
import-file-missing = File not found
import-no-rows = The file has no data rows
import-nothing-mapped = Choose file columns for the table columns
import-required-unmapped = Column “{ $column }” is required (NOT NULL without a default): choose a file column for it
import-ragged = Rows have different numbers of fields ({ $min }–{ $max }), check the delimiter
import-counter-mapped = “{ $column }” is a counter, but its values will come from the file
import-start = Import
import-start-clear = Delete rows and import
import-stop = Stop
import-checking = Checking data: { $done } of { $total }
import-writing = Writing to the database: { $done } of { $total }
import-committing = Committing the transaction…
import-done = Imported { $rows } into “{ $table }”
import-done-cleared = Imported { $rows } into “{ $table }”, old rows deleted: { $deleted }
import-failed = Import failed
import-stopped = Import stopped
import-rolled-back = The transaction was rolled back: nothing in the table has changed.
import-read-only = The connection is read-only, import is not available
import-not-connected = No connection to the database
import-at-line = Line { $n }
import-at-record = Record { $n }
import-at-lines = Lines { $from }–{ $to }
import-at-records = Records { $from }–{ $to }
import-bad-value = { $at }, column “{ $column }”: { $error }
import-rows-problem = { $at }: { $problem }
import-server-rows = the server inserted { $got } of { $want }
import-statement-failed = Cannot run a query: { $error }
import-clear-failed = Cannot delete the table rows: { $error }
import-unclosed-quote = unclosed quote on line { $line }
import-not-utf8 = the file is not UTF-8 (line { $line }), choose another encoding
import-bad-encoding = the file cannot be read as { $encoding }, choose another encoding
import-json-error = JSON error on line { $line }: { $error }
import-json-not-object = { $at }: an object or an array was expected
import-sheet-missing = sheet “{ $sheet }” not found
import-no-sheets = the workbook has no sheets
import-column-n = Column { $n }

## Result grid

grid-not-table-column = “{ $column }” is not a column of table { $table } and cannot be changed
grid-empty-value = <empty>
grid-nothing-to-undo = Nothing to undo
grid-readonly = Read-only: { $reason }
grid-saving-wait = The changes are being saved to the database — you can change the grid when saving is done
grid-row-marked-deleted = The row is marked for deletion — unmark it first (Delete) to change it
grid-select-rows-to-clone = Select the rows to clone
grid-select-rows-to-delete = Select the rows to delete
grid-new-generated = <generated>
grid-new-default = <default>
calendar-month-of = { $m ->
        [1] January
        [2] February
        [3] March
        [4] April
        [5] May
        [6] June
        [7] July
        [8] August
        [9] September
        [10] October
        [11] November
       *[12] December
    }
grid-filter-title = Local filter: { $column }
grid-filter-search = search values
grid-filter-value = Value
grid-filter-count = Count
grid-filter-nothing = Nothing found
grid-filter-hint = Checked values stay; if nothing is checked, all rows are shown
grid-menu-filter = Filter by values…
grid-menu-reset-filter = Reset column filter
grid-menu-reset-filters = Reset all filters
grid-menu-sort-asc = Sort ascending
grid-menu-sort-desc = Sort descending
grid-menu-select-column = Select column
grid-menu-copy-column-name = Copy column name
grid-computed-column = Computed column, read-only
grid-header-tip = Click to sort (Shift+click adds a column), drag to move, funnel to filter by values
grid-goto-column-tip = Go to a column by name (Ctrl+G)
grid-find-tip = Find in results (Ctrl+F)
grid-goto-column-hint = column name
grid-menu-edit-cells = Edit { $n } { $n ->
        [one] cell
       *[other] cells
    }…
grid-menu-edit = Edit…
grid-menu-set-null = Set NULL
grid-menu-revert = Revert changes in selected cells
grid-menu-delete-row = Delete row
grid-menu-delete-rows = Delete { $n } { $n ->
        [one] row
       *[other] rows
    }
grid-menu-restore-row = Keep row
grid-menu-restore-rows = Keep { $n } { $n ->
        [one] row
       *[other] rows
    }
grid-menu-add-row = Add row
grid-menu-clone-row = Clone row
grid-menu-clone-rows = Clone { $n } { $n ->
        [one] row
       *[other] rows
    }
grid-menu-copy-values = Copy values ({ $n })
grid-menu-copy-value = Copy value
grid-menu-copy-row = Copy row (TSV)
grid-menu-copy-rows = Copy { $n } { $n ->
        [one] row
       *[other] rows
    } (TSV)
grid-menu-copy-all = Copy all with headers (TSV)
grid-menu-export = Export data…
grid-menu-filter-by = Show only { $value }
grid-menu-find-in-db = Find { $value } in the database…
grid-menu-find-in-db-tip = Search every table of the connection for this value
grid-menu-show-value = Show value…
grid-value-not-saved = The value was not saved: { $error }
grid-mass-edit-badge = To { $n } { $n ->
        [one] cell
       *[other] cells
    }
grid-agg-count = Count: { $n }
grid-agg-sum = Sum: { $value }
grid-agg-avg = Avg: { $value }
grid-agg-min = Min: { $value }
grid-agg-max = Max: { $value }
grid-agg-nulls = NULL: { $n }
grid-copied-as = Copied as { $format }: { $rows }
grid-fk-none = Column “{ $column }” has no foreign key
grid-fk-null = The key column is NULL — the row references nothing
grid-menu-copy-as = Copy as
grid-menu-paste = Paste
grid-menu-edit-value = Edit in window…
grid-menu-goto-ref = Go to { $table }
grid-menu-referencing = Referencing rows
grid-menu-table-view = Table view
grid-menu-record-view = Record view
grid-menu-hide-column = Hide column
grid-menu-hidden-columns = Hidden columns ({ $n })
grid-menu-show-all-columns = Show all
grid-table-view-tip = Table view: records as rows
grid-record-view-tip = Record view: fields top to bottom, records as columns
grid-paste-select = Select the cell to paste into
grid-paste-empty = The clipboard is empty
grid-paste-too-wide = The data is wider than the table: only { $n } { $n ->
        [one] column fits
       *[other] columns fit
    } right of the selected cell
grid-paste-bad-value = Row { $row }, column “{ $column }”: { $error }
grid-paste-readonly = All target columns are read-only
grid-paste-not-here = Paste works in a table that can be edited
grid-pasted = Pasted { $n } { $n ->
        [one] value
       *[other] values
    }
grid-pasted-rows = { $n } { $n ->
        [one] row
       *[other] rows
    } added
grid-pasted-skipped = { $n } read-only skipped
grid-value-stale = The table data has changed — open the value again
grid-value-readonly = This cell can't be changed
grid-value-not-null = Column “{ $column }” doesn't allow NULL
grid-value-set = Value set — it goes to the database with the other changes
value-apply = Apply
value-wrap = Wrap lines
value-json-pretty = Format JSON
value-json-compact = One line
value-not-json = Not valid JSON — can't format it
value-readonly = read-only
value-stats = { $chars } chars · { $lines } { $lines ->
        [one] line
       *[other] lines
    }

## Find and replace (Ctrl+F, Ctrl+H) in the script and in the grid

find-hint = find
find-replace-hint = replace with
find-case = Match case (Alt+C)
find-word = Match whole word (Alt+W)
find-regex = Regular expression (Alt+R)
find-prev = Previous match (Shift+F3)
find-next = Next match (F3)
find-close = Close search (Esc)
find-toggle-replace = Replace (Ctrl+H)
find-only-rows = Show only rows with matches
find-replace = Replace
find-replace-all = Replace all
find-replace-tip = Replace the current match and go to the next one (Enter in the replace field)
find-replace-all-tip = Replace all matches in the script (Ctrl+Alt+Enter)
find-bad-regex = Invalid expression
find-none = No matches
find-count = { $current } of { $total }
find-total = { $total } { $n ->
        [one] match
       *[other] matches
    }
find-replaced = Replaced: { $n }

## Saving edits

edit-preview-statements = { $n } { $n ->
        [one] statement
       *[other] statements
    } in one transaction. Saving checks the key and the original values of the changed fields.
edits-saved = The changes have been saved to the database
edits-saved-rows = Changes saved to the database: { $rows }
edits-saved-rows-note = Saved: { $rows }. { $note }
edits-deleted-rows = { $rows } deleted
edits-updated-deleted-rows = { $updated } changed, { $deleted } deleted
edits-updated-rows = { $rows } changed
edits-added-rows = { $rows } added
edits-added-unread = { $n } added { $n ->
        [one] row
       *[other] rows
    } could not be read back: the values assigned by the server (key, defaults) are not shown in the grid — refresh the data.
edits-save-error = Cannot save the changes:
edits-save-error-short = Cannot save the changes: { $error }
edits-session-changed = The data came from another session: refresh it before saving
edits-no-originals = The original values to check the changes were not found. Refresh the table data.
edits-none = No unsaved changes
edits-no-connection = No connection: the changes were not saved
edits-target-loading = The changes were not saved: still checking whether the table can be edited. Try again in a moment
edits-target-failed = The changes were not saved: { $reason }
edits-target-gone = The changes were not saved: the result was closed or replaced

## Tabs and panels

tabs-edits-tip = { $n } { $n ->
        [one] cell
       *[other] cells
    } changed in { $rows } { $rows ->
        [one] row
       *[other] rows
    }.
    Ctrl+Enter saves to the database, Ctrl+Z undoes the last change.
tabs-rows-filtered = { $shown } of { $rows }
pager-all-rows = All rows
tabs-result-unsaved = There are unsaved changes: running the query again keeps this tab until you apply or discard them
tabs-result-pinned = Pinned: the next query opens a new tab
tabs-result-unpinned = The next query replaces this tab; pin it to keep it
tabs-unsaved = There are unsaved changes: apply (Ctrl+Enter) or discard them
tabs-revert-all = Discard all unsaved changes
tabs-preview-edits = Preview changes: the SQL that will run
tabs-apply-prod = Apply changes (Ctrl+Enter). Production database: a preview opens first, and you can save only from it.
tabs-apply = Apply changes to the database (Ctrl+Enter)
tabs-saving = Saving…
tabs-changed = Changed: { $n }
tabs-deleting = To delete: { $n }
tabs-deleting-tip = { $n } { $n ->
        [one] row is
       *[other] rows are
    } marked for deletion. They are deleted from the database when you save the changes — a preview of the statements opens first. To unmark: Delete or Ctrl+Z.
tabs-adding = To add: { $n }
tabs-adding-tip = { $n } new { $n ->
        [one] row is
       *[other] rows are
    } not in the database yet. They are inserted when you save the changes. To remove: Delete or Ctrl+Z.
tabs-add-row = Add row
tabs-clone-rows = Clone the selected rows
tabs-clone-rows-select = Clone rows: select them first
tabs-delete-rows = Delete the selected rows or unmark them
tabs-delete-rows-select = Delete rows: select them first
tabs-readonly = Read-only
tabs-keyless = No primary key
tabs-keyless-tip = The table has no primary key: UPDATE and DELETE find the row by the values of all columns. If more than one row matches (full duplicates), nothing is written.
tabs-reset-filters = Reset local filters
tabs-checking-editable = Checking whether the result can be edited…
pager-blocked = Paging is unavailable: running the query again may change data
pager-first = First page
pager-prev = Previous page
pager-next = Next page
pager-last = Last page
pager-page-size = Rows per page
pager-of = of { $total }
pager-of-more = of { $total }+
pager-count = Count all rows
tabs-rename-tip = Double-click to rename
tabs-new-console-tip = New SQL console (Ctrl+])
pager-session-changed = The data came from another session: run the original query again
pager-not-replayable-page = This query cannot be safely re-run to load a page
pager-not-replayable-count = This query cannot be safely re-run to count rows

## Database explorer

nav-title = Databases
nav-collapse-all = Collapse all
nav-connection-properties = Connection properties…
nav-ddl-tip = DDL of the selected table
nav-filter-hint = Filter tables
nav-no-connections = No connections yet
nav-create-connection = Create a connection
nav-drop-sqlite = or drop an SQLite file into the window
nav-not-connected = Not connected
nav-connect = Connect
nav-menu-color = Color
nav-menu-properties = Properties…
nav-menu-duplicate = Duplicate…
nav-menu-delete = Delete…
nav-connecting = Connecting…
nav-no-tables = No tables
nav-open-data = Open data
nav-structure = Structure
nav-copy-name = Copy name
nav-paste-url = or paste a connection string (Ctrl+V)
nav-find-value = Find value in database…
nav-find-value-schema = Find value in this schema…
nav-find-value-tip = Find a value in all tables of the connection
nav-menu-folder = Move to folder
nav-menu-schemas = Shown schemas
nav-folder-none = No folder
nav-folder-ungroup = Remove folder
nav-folder-ungroup-tip = The connections stay and move out of the folder
menu-new = New
nav-new-tip = New: connection, folder…
new-menu-connection = Connection
new-menu-connection-in = Connection in “{ $folder }”
new-menu-url = Connection from URL…
new-menu-folder = Folder…
nav-folder-new-item = New folder…
folder-menu-new-connection = New connection
folder-menu-rename = Rename…
folder-empty = Empty — drag a connection here
folder-new-title = New folder
folder-rename-title = Rename folder
folder-name = Folder name
folder-need-name = Enter a folder name
folder-exists = Folder “{ $name }” already exists
folder-new-moves = Connection “{ $name }” will move into this folder
url-prompt-title = Connection from URL
url-prompt-label = Connection string
url-prompt-note = postgresql://, mysql://, mariadb://, sqlite:path, jdbc:… or host=… dbname=… — the fields fill in; check them in the next window
prompt-create = Create
prompt-continue = Next
nav-schemas-all = Show all
nav-schemas-hidden = { $n } hidden { $n ->
        [one] schema
       *[other] schemas
    }
nav-schemas-hidden-tip = Choose which schemas to show
nav-group-indexes = Indexes
nav-group-fks = Foreign keys
nav-group-refs = Referenced by
nav-group-triggers = Triggers
nav-group-routines = Functions and procedures
nav-group-sequences = Sequences
nav-objects-failed = Could not load: { $error }
nav-procedure = procedure
nav-open-source = Open source
nav-open-table = Open { $table }
nav-sql-call = SQL: call
nav-sql-nextval = SQL: next value
vsearch-title = Find value in database
vsearch-hint = ID, e-mail, any text
vsearch-find = Find
vsearch-stop = Stop
vsearch-mode = Match:
vsearch-mode-exact = Exact value
vsearch-mode-contains = Contains text
vsearch-scope = Where:
vsearch-scope-all = All schemas ({ $n })
vsearch-intro = Looks through every table: one query per table over the columns where the value can occur. On a big database this takes a while; you can stop it.
vsearch-listing = Listing tables…
vsearch-progress = Table { $done } of { $total }: { $table }
vsearch-done = Found in { $tables } of { $total } tables, { $took }
vsearch-none = Not found in { $total } tables, { $took }
vsearch-stopped = Stopped: { $done } of { $total } tables checked, found in { $tables }
vsearch-errors = { $n ->
        [one] { $n } error
       *[other] { $n } errors
    }
vsearch-rows = { $n } { $n ->
        [one] row
       *[other] rows
    }
vsearch-open-tip = Open the rows: WHERE { $filter }
vsearch-no-schemas = No schemas to search
vsearch-not-connected = The connection is not open

## SQL console

console-run = Run the statement under the cursor or the selection (Ctrl+Enter)
console-run-script = Run the whole script (Alt+X)
console-saved = Saved: { $path }
console-save-failed = Cannot save: { $error }
console-pick-connection = Choose a connection
console-connection-tip = Console connection
results-title = Results
results-log = Output
results-unpin = Unpin
results-pin = Pin
results-running = Running… { $time }
results-loading = Loading… { $time }
results-refresh-blocked = Refresh is unavailable: running the query again may change data
results-refresh = Run this tab's query again
results-copy-page-excel = Copy the page as TSV (pastes into Excel)
results-copied-rows = Rows copied: { $n }
results-export-tip = Export data… (CSV, Excel, SQL INSERT / UPDATE)
results-log-empty = The query log will appear here
results-hide = Hide the results panel (Ctrl+R)
script-title = Script-{ $n }
result-title = Result { $n }
console-need-connection = Choose a connection for the script
console-nothing-to-run = Nothing to run: the cursor is not on a statement
console-enter-password = Enter the password and run again
console-cancel-sent = Cancellation requested

## Table tab

columns-name = Column
columns-type = Type
columns-default = Default
columns-key = Key
columns-nullable-yes = yes
table-view-data = Data
table-view-columns = Columns
table-copy-ddl = Copy DDL
table-ddl-copied = DDL copied
table-cannot-match = cannot match the result with the table
table-kind-readonly = { $kind }: read-only
table-loading-columns = Loading the column description…
table-filter-hint = condition, e.g. id > 10
table-copy-page = Copy the page as TSV
table-count-failed = Cannot count rows: { $error }

## Main window

welcome-drop-hint = You can also drop an SQLite file into the window
menu-main = Main menu
menu-settings = Settings…
menu-theme = Theme…
menu-light-theme = Light theme
menu-dark-theme = Dark theme
menu-about = Shortcuts and about
menu-exit = Exit
toolbar-settings = Settings… (Ctrl+Alt+S)
crumb-no-connection = No connection
crumb-consoles = Consoles

## Dialogs

rename-script-title = Rename script
delete-connection-title = Delete the connection?
delete-connection-text = “{ $name }” will be removed from the list. The database itself does not change.
password-title = Password
password-connection = Connection “{ $name }”
value-viewer-title = Value: { $title }
edit-preview-title = Preview changes
edit-preview-prod-warning = Production database (red marker): check the connection, the table and every statement. You can save only from here.
edit-preview-saving = Saving…
edit-preview-save-prod = Save to production
edit-preview-apply = Apply
edit-preview-apply-deletes = Delete { $n } { $n ->
        [one] row
       *[other] rows
    } and apply
edit-preview-deletes-warning = { $n } { $n ->
        [one] row will be
       *[other] rows will be
    } deleted — this cannot be undone after saving. A row is deleted only if all its values in the database match the ones shown; otherwise nothing in the batch is saved.
edit-preview-copy-sql = Copy SQL
close-unsaved-title = Discard unsaved changes?
close-unsaved-tab = The tab “{ $name }” has changes that are not written to the database. Closing it discards them. To write them, choose Cancel and press Ctrl+Enter.
close-unsaved-result = The result “{ $name }” has changes that are not written to the database. Closing it discards them. To write them, choose Cancel and press Ctrl+Enter.
close-unsaved-tabs = Some of the tabs being closed have changes that are not written to the database. Closing the tabs discards them.
close-unsaved-app = There are changes that are not written to the database. Quitting discards them.
close-discard = Discard and close
close-discard-quit = Discard and quit

## About

about-version = Version { $version } · Rust + egui
about-settings-file = Settings: { $path }
hotkey-run = Run the statement under the cursor / the selection
hotkey-run-script = Run the whole script
hotkey-new-console = New SQL console
hotkey-results = Hide or show the results panel
hotkey-copy = Copy the selected cells
hotkey-double-click = On a table: data; on a cell: edit (or show) the value
hotkey-edit = Edit the value; with a selection in a column, in all its cells
hotkey-range = Select a range in a column; Ctrl+click: separate cells
hotkey-select-column = Select the whole column
hotkey-save = In a grid: save changes to the database
hotkey-undo = In a grid: undo the last change
hotkey-delete-rows = In a grid: mark the selected rows for deletion or unmark them
hotkey-paste = In a grid: paste values from the clipboard (Excel, TSV)
hotkey-open-value = In a grid: the cell value in a window (long text, JSON)
hotkey-follow-key = In a grid: go to the row the foreign key references
hotkey-key-add-sort = Shift+click a header
hotkey-add-sort = In a grid: sort by several columns
hotkey-add-row = In a grid: add a row at the end
hotkey-clone-rows = In a grid: clone the selected rows
hotkey-close-tab = On a tab: close it
hotkey-settings = Settings: fonts, zoom
hotkey-code-size = Over the editor or a grid: code font size
hotkey-zoom = Zoom the whole window
hotkey-find = Find in the script or in the grid, wherever the focus is
hotkey-replace = Find and replace in the script
hotkey-find-next = Next / previous match
hotkey-goto-column = Go to a column of the grid by name
hotkey-key-double-click = Double-click
hotkey-key-edit = F2 / Enter / typing
hotkey-key-range = Shift+click, drag
hotkey-key-middle = Middle button
hotkey-key-wheel = Ctrl+wheel
hotkey-comment = In the SQL editor — comment or uncomment lines
hotkey-block-comment = Wrap the selection in a block comment or unwrap it
hotkey-duplicate-line = In the SQL editor — duplicate the line or selection
hotkey-delete-line = In the SQL editor — delete the line
hotkey-move-line = Move lines up or down
hotkey-redo = Redo (Ctrl+Y deletes a line in the SQL editor)
hotkey-format = Format SQL: the selection or the whole script
hotkey-case = Toggle upper / lower case
hotkey-extend-selection = Extend the selection: word, expression, brackets, statement — and back
hotkey-expand-star = On * in SELECT — list the columns
hotkey-key-goto-object = Ctrl+B / Ctrl+click
hotkey-goto-object = On a table or column name — open the table
hotkey-quick-doc = Columns of the table under the cursor
hotkey-goto-table = Go to a table by name
hotkey-history = Query history
hotkey-key-drag = Drag from the tree
hotkey-drag-name = Table, column or function name into SQL; a connection onto a folder
hotkey-paste-url = Over the tree: new connection from the connection string on the clipboard

## Settings

settings-title = Settings
settings-section-ui = Interface
settings-font = Font
settings-size = Size
settings-section-code = Editor and grids
settings-font-proportional = The font is not monospaced: digits in grid columns may not line up
settings-wheel-hint = Ctrl+mouse wheel over the editor or a grid also changes the size
settings-smoothing = Smoothing
settings-smoothing-auto = Auto
settings-smoothing-crisp = Crisp
settings-smoothing-soft = Soft
settings-smoothing-hint = In Auto mode, crisp smoothing is used at 100% display scaling and soft smoothing at 125% and above
settings-section-window = Window
settings-zoom = Zoom
settings-zoom-hint = Zoom scales everything, icons included. Keys: Ctrl+Plus, Ctrl+Minus, Ctrl+0.
settings-reset = Reset to defaults
font-auto = Auto
font-auto-used = Auto ({ $font })
font-monospace = Monospaced
font-proportional = Proportional
size-default = default
preview-ui-sample = Databases · Results · Connection
preview-sql-sample =
    SELECT id, name FROM customers
    WHERE city = 'London'; -- example
font-builtin = Built-in

## Passwords

secrets-store-windows = The password is kept in Windows Credential Manager
secrets-store-macos = The password is kept in the macOS Keychain
secrets-store-linux = The password is kept in the system password store
secrets-unavailable-tip =
    There is no password store in this system, so the password will be asked for when connecting.
    { $reason }
secrets-verify-failed = the saved password cannot be read back
secrets-read-failed = Cannot read the password from the system password store: { $error }
secrets-save-failed = The password was not saved in the system password store: { $error }
secrets-delete-failed = Cannot delete the password from the system password store: { $error }
secrets-migrated = { $n ->
        [one] The password of { $n } connection was
       *[other] The passwords of { $n } connections were
    } moved from the settings file to the system password store
secrets-migrate-failed = Cannot move passwords to the system password store ({ $n }); they stay in the settings file: { $error }
secrets-legacy-kept = Passwords of connections ({ $n }) stay in the settings file as plain text: there is no password store in this system ({ $reason })

## Scripts

scripts-verify-failed = the written file does not match the script text
scripts-save-failed = Cannot save the script { $file }: { $error }
scripts-missing = Script files not found, their tabs were not opened: { $files }
scripts-migrated = { $n ->
        [one] { $n } script was
       *[other] { $n } scripts were
    } moved from the settings file to separate files: { $dir }
scripts-migrate-failed = Cannot save scripts as separate files ({ $n }); they stay in the settings file: { $error }
scripts-rename-exists = The file { $file } already exists; choose another name
scripts-rename-failed = Cannot rename the script file: { $error }
scripts-dir-open-failed = Cannot open the scripts folder: { $error }
menu-open-script = Open script…
menu-scripts-folder = Scripts folder
menu-history = Query history
menu-goto-table = Go to table…
tabs-script-file-tip =
    { $path }
    Double-click to rename
console-save-copy = Save a copy as .sql…

## Connection settings: options, SSH/SSL, sessions

conn-page-general = General
conn-page-options = Options
conn-page-ssh-ssl = SSH/SSL
conn-ssl-verify-ca = Verify CA
conn-ssl-verify-full = Verify CA and host name
conn-need-ssh-config = Choose or create an SSH configuration
conn-opt-read-only = Read-only
conn-opt-read-only-tip = The session is read-only: the server rejects changes and table editing is off
conn-opt-tx = Transactions
conn-opt-tx-tip =
    Auto — every statement and every saved grid edit is committed at once.
    Manual — console statements and saved edits stay in an open transaction until you press Commit or Rollback.
    This is the default: consoles and tables can switch it on their toolbar.
conn-tx-auto = Auto
conn-tx-manual = Manual
conn-opt-switch = Console schema
conn-opt-switch-tip =
    Automatic — each console keeps its own schema, restored before every run.
    Manual — picking a schema changes the session's current schema right away.
    Don't switch — consoles have no schema picker.
conn-switch-auto = Automatic
conn-switch-manual = Manual
conn-switch-off = Don't switch
conn-opt-not-sqlite = Not needed for SQLite
conn-opt-time-zone = Time zone
conn-opt-time-zone-hint = server default
conn-opt-time-zone-tip = A name (Europe/London) or an offset (+01:00). MySQL understands names only if the server has its time zone tables loaded.
conn-opt-time-zone-pick = Pick a time zone
conn-opt-time-zone-server = Server default
conn-opt-time-zone-local = This computer ({ $offset })
conn-opt-keep-alive = Check the connection every
conn-opt-auto-disconnect = Disconnect when idle for
conn-opt-auto-disconnect-tip = A session without queries is closed — unless it has an open transaction
conn-opt-seconds = s
conn-opt-sessions = Sessions
conn-sessions-single = Single session
conn-sessions-introspection = Separate for metadata
conn-sessions-dedicated = One per console
conn-opt-sessions-tip =
    Single session — consoles, tables and the tree share one server connection.
    Separate for metadata — the tree, columns and DDL are read in a second session, so a long query doesn't block them.
    One per console — each console has its own transactions, schema and temporary tables; a long query in one doesn't hold the others.
conn-opt-sessions-memory = An in-memory database exists in a single session only
conn-opt-startup = Startup script
conn-opt-startup-hint = SET … ;
conn-opt-startup-tip = Runs in every new session right after connecting. An error in it fails the connection.
conn-ssh-section = SSH
conn-ssh-use = Use SSH tunnel
conn-ssh-config = Configuration
conn-ssh-none = not selected
conn-ssh-edit = Edit SSH configuration…
conn-ssh-new = New SSH configuration…
conn-ssh-copy = Copy SSH configuration…
conn-ssh-local-port = Local port
conn-ssh-port-auto = <dynamic>
conn-ssh-local-port-tip = Port on this computer the tunnel listens on; 0 picks any free port
conn-ssl-section = SSL
conn-ssl-use = Use SSL
conn-ssl-mode = Mode
conn-ssl-ca = CA file
conn-ssl-ca-hint = .pem / .crt file
conn-ssl-cert-files = Certificates
conn-ssl-key-files = Keys
conn-ssl-system-roots = Trust the system certificate store
conn-ssl-system-roots-tip = Besides the CA file, trust the certificates Windows trusts
conn-ssl-system-roots-off = Only used when the server certificate is verified
conn-ssl-system-roots-mysql = For MySQL, trust comes from the CA file only
conn-ssl-client-cert = Client certificate
conn-ssl-client-key = Client key
conn-ssl-client-key-hint = if the key isn't in the certificate file
conn-ssl-key-password = Key password
conn-ssl-key-password-tip = Needed for a PKCS#12 certificate (.p12, .pfx)
conn-ssl-hint = Client certificate: PEM with a key (PKCS#8 or PKCS#1) or a password-protected PKCS#12 archive (.p12, .pfx).
conn-ssl-hint-mysql = For MySQL the client certificate must be a PKCS#12 archive (.p12, .pfx).
conn-time-zone-failed = Could not set time zone “{ $zone }”: { $error }
conn-startup-failed =
    Error in the startup script:
    { $sql }
    { $error }
conn-read-only-failed = Could not make the session read-only: { $error }
conn-idle-closed = disconnected after being idle ({ $secs } s)
conn-lost = connection lost: { $error }
db-read-only = Read-only connection: changes are not written
db-schema-switch-failed = Could not make “{ $schema }” the current schema: { $error }
edit-read-only = Read-only connection
close-open-tx-tab = Console “{ $name }” has an open transaction. Closing it rolls the changes back. To keep them, press Cancel, then Commit.
close-open-tx-data = Edits from “{ $name }” are saved in a transaction that is not committed. Closing the tab rolls the transaction back, together with anything other tabs ran in it. To keep the changes, press Cancel, then Commit.
console-commit = Commit transaction (COMMIT)
console-rollback = Roll back transaction (ROLLBACK)
console-tx-none = No open transaction
console-tx-open = Transaction
console-tx-tip = Other sessions see the changes only after commit
console-tx-done = Done: { $sql }
tx-button-auto = Tx: Auto
tx-button-manual = Tx: Manual
tx-auto-tip = Every statement is committed at once
tx-manual-tip = Changes stay in a transaction until you press Commit or Rollback
console-tx-mode-tip = Console transaction mode. Defaults to the connection setting
data-tx-mode-tip =
    Transaction mode for grid edits. Auto — saved changes are committed at once.
    Manual — they stay in an open transaction until you press Commit or Rollback.
    Defaults to the connection setting.
tx-still-open = The transaction stays open: commit or roll it back
tx-commit-dirty = Save the grid edits into the transaction first (Ctrl+Enter), then commit
tx-rollback-stale = The transaction was rolled back, but the data here was not re-read and may differ from the database: refresh it or run the query again
console-schema-default = Schema
console-schema-tip-auto = Console schema: made current before every run
console-schema-tip-manual = Current session schema
console-schema-none = No schemas
console-schema-loading = Reading schemas…
console-schema-connecting = Connecting…
password-ssh-title = SSH password
password-ssh = SSH { $target }
password-ssh-key-title = SSH key passphrase
password-ssh-key = Key for SSH { $target }
password-ssl-key-title = SSL key password
password-ssl-key = Client certificate of connection “{ $name }”

ssh-dialog-new = New SSH configuration
ssh-dialog-edit = SSH configuration
ssh-field-auth = Authentication
ssh-auth-password = Password
ssh-auth-key = Key pair
ssh-auth-agent = Agent (OpenSSH, Pageant)
ssh-field-key = Private key file
ssh-field-passphrase = Passphrase
ssh-passphrase-hint = if the key is encrypted
ssh-save-passphrase = Save passphrase
ssh-agent-hint = Keys come from the OpenSSH agent for Windows or Pageant
ssh-test = Test SSH
ssh-delete = Delete
ssh-delete-used = Other connections use this configuration
ssh-test-ok = SSH: logged in ({ $who })
ssh-test-ok-new-key =
    SSH: logged in ({ $who })
    Server key remembered: { $fingerprint }
ssh-timeout = SSH { $host }: the server did not respond in time
ssh-local-port-failed = Could not bind local port { $port }: { $error }
ssh-channel-failed = SSH: could not open a channel to { $target }: { $error }
ssh-host-certificate = SSH: server certificates are not supported
ssh-host-key-changed =
    SSH { $host }: the server key has changed. Someone may be impersonating the server.
    New key: { $fingerprint }
    If the change is expected, remove line { $line } in { $file }.
ssh-known-hosts-failed = SSH: could not read or write { $file }: { $error }
ssh-connect-failed = SSH: could not connect to { $host }: { $error }
ssh-auth-error = SSH: login error: { $error }
ssh-key-encrypted = The SSH key is encrypted: enter its passphrase
ssh-key-passphrase-wrong = Wrong SSH key passphrase: { $error }
ssh-key-read-failed = Could not read SSH key { $file }: { $error }
ssh-auth-failed = SSH: the server rejected { $who } ({ $method })
ssh-agent-failed = SSH agent: { $error }
ssh-agent-empty = The SSH agent has no keys
ssh-agent-unavailable =
    SSH agent is not available.
    OpenSSH: { $openssh }
    Pageant: { $pageant }
ssh-config-missing = The SSH tunnel is on, but no configuration is selected

tls-no-trust = To verify the server certificate, set a CA file or allow the system store
tls-setup-failed = Could not set up SSL: { $error }
tls-mysql-full-over-ssh = MySQL over an SSH tunnel cannot verify the host name: choose “Verify CA”
tls-mysql-needs-pkcs12 = MySQL needs the client certificate as PKCS#12 (.p12, .pfx)
tls-file-read-failed = Could not read { $file }: { $error }
tls-ca-bad = CA certificate { $file } is unreadable: { $error }
tls-ca-empty = No certificates in { $file }
tls-pkcs12-bad = Could not open { $file } (wrong password?): { $error }
tls-client-cert-empty = No client certificate in { $file }
tls-key-not-pem = Key { $file } is not PEM
tls-client-key-bad = The client key doesn't fit: { $error }
tls-key-encrypted = Encrypted PEM keys aren't supported: use an unencrypted key or PKCS#12
tls-key-ec = SEC1 EC keys aren't supported: convert to PKCS#8 (openssl pkcs8 -topk8 -nocrypt)
tls-key-unknown = No PEM private key found in the key file
conn-save-password = Save password

## Query plan (EXPLAIN)

console-explain = Plan of the statement under the cursor, without executing it (Ctrl+Shift+E)
console-explain-analyze-pg = Analyze: execute the statement under the cursor and show the plan with actual time and row counts (Ctrl+Shift+A). Its changes are rolled back (ROLLBACK)
console-explain-analyze-my = Analyze: execute the statement under the cursor and show the plan with actual time and row counts (Ctrl+Shift+A). Statements that write aren't executed — they get an estimate
hotkey-explain = Plan of the statement under the cursor (without executing it)
hotkey-explain-analyze = Analyze the statement under the cursor (plan with execution)
results-plan = Plan
decimal-separator = .
thousands-separator = ,
plan-unit-b = { $v } B
plan-unit-kb = { $v } KB
plan-unit-mb = { $v } MB
plan-unit-gb = { $v } GB
plan-unit-ms = { $v } ms
plan-unit-s = { $v } s
plan-pct = { $v }%
plan-parse-failed = Couldn't parse the server's answer: { $error }
plan-empty-query = There's no statement to build a plan for
plan-empty-answer = The server returned no plan
plan-rollback-failed = The plan is built, but its changes couldn't be rolled back: { $error }
plan-log-done = Plan built in { $time }
plan-note-rolled-back = The statement was executed for the plan; its changes were rolled back.
plan-note-write-estimate = The statement changes data. MySQL and MariaDB don't execute it for a plan — this is an estimate without execution.
plan-note-old-mysql = { $version } has no EXPLAIN ANALYZE (MySQL 8.0.18 or newer is needed) — this is an estimate without execution.
plan-note-sqlite = SQLite reports only how tables are read: no cost, row counts or timing.
plan-sqlite-empty = SQLite showed no plan steps: the statement reads no tables or empties a whole table (DELETE without WHERE)

plan-building = Building the plan…
plan-rerun = Build the plan of this statement again
plan-mode-estimate = Estimate
plan-mode-estimate-tip = Plan without executing the statement: the planner's estimates
plan-mode-analyze = With execution
plan-mode-analyze-tip-pg = Execute the statement and show actual time and row counts. Its changes are rolled back (ROLLBACK)
plan-mode-analyze-tip-my = Execute the statement and show actual time and row counts. Statements that write aren't executed — they get an estimate
plan-compare = Compare with previous
plan-compare-tip = Compare with this console's previous plan: time, cost, reads and how tables are read
plan-raw = Server answer
plan-copy-raw = Copy the server's answer
plan-copied-raw = Server answer copied
plan-copied-query = Statement copied
plan-col-op = Operation
plan-col-self = Own time
plan-col-self-cost = Cost share
plan-col-rows = Rows: actual / estimate
plan-col-est-rows = Rows (estimate)
plan-col-loops = Loops
plan-col-cost = Cost
plan-col-io = Reads
plan-never-executed = never executed
plan-expand-all = Expand all
plan-collapse-all = Collapse all
plan-find = Find in statement
plan-find-tip = Select the table in the statement text (double-click a node)
plan-find-missing = The statement in the console has changed — the table wasn't found
plan-open-table = Open table
plan-sum-exec = Execution: { $time }
plan-sum-estimate = Estimate without execution
plan-sum-planning = Planning: { $time }
plan-sum-jit = JIT: { $time }
plan-sum-triggers = Triggers: { $time }
plan-sum-cost = Cost: { $cost }
plan-sum-io = Read: { $read } from disk, { $hit } from cache
plan-details-empty = Select a plan node to see its details
plan-d-time = Time incl. children
plan-d-self = Own time
plan-d-rows = Rows (actual)
plan-d-est = Rows (estimate)
plan-d-under = { $factor }× fewer than actual
plan-d-over = { $factor }× more than actual
plan-d-loops = Loops
plan-d-cost = Cost
plan-d-removed = Removed by filter
plan-d-io = Reads: cache / disk
plan-d-filter = Condition
plan-d-props = All node properties
plan-d-table = Table
plan-d-table-stats = about { $rows } rows, { $size }
plan-d-table-rows = about { $rows } rows
plan-d-analyzed = statistics from { $when }
plan-d-never-analyzed = statistics never collected
plan-d-indexes = Indexes
plan-d-no-indexes = No indexes
plan-tips = Tips
plan-tips-none = No obvious problems in the plan
plan-tip-insert = Insert into console
plan-tip-insert-tip = Insert the statement into the console after the current one; it isn't executed
plan-tip-copy = Copy
plan-tip-open-tx = A transaction is open in the console, and this command can't run inside a transaction. Commit or roll it back first.
plan-cmp-metric = Metric
plan-cmp-before = Before
plan-cmp-after = After
plan-cmp-change = Change
plan-cmp-exec = Execution time
plan-cmp-planning = Planning
plan-cmp-cost = Cost
plan-cmp-read = Read from disk
plan-cmp-hit = Read from cache
plan-cmp-rows = Result rows
plan-cmp-access = How tables are read
plan-cmp-access-same = The way tables are read hasn't changed
plan-cmp-heavy = Heaviest operations
plan-cmp-other-query = The plans are for different statements.
plan-cmp-mixed = One plan was built with execution and the other without: times aren't comparable.

plan-tip-sort-disk = The sort didn't fit in memory and spilled to disk ({ $size }). With a larger work_mem it will run in memory.
plan-tip-hash-batches = The hash table didn't fit in memory and was split into { $batches } batches. With a larger work_mem it will fit whole.
plan-tip-hashagg-disk = The aggregation didn't fit in memory and spilled { $size } to disk. With a larger work_mem it will run in memory.
plan-tip-temp-files = The operation writes temporary files: { $size }.
plan-tip-misestimate-under = The planner expected { $est } rows but got { $act } — { $factor }× more. With an error like this it may pick the wrong join or table order.
plan-tip-misestimate-over = The planner expected { $est } rows but got { $act } — { $factor }× fewer. With an error like this it may pick the wrong join or table order.
plan-tip-misestimate-table = If the table's statistics are stale, refresh them.
plan-tip-misestimate-join = A common cause is correlated condition columns: the planner treats them as independent.
plan-tip-misestimate-histogram = A histogram on the condition columns shows the planner how the values are distributed.
plan-tip-filter-scan = Table { $table } is read in full and the filter discards { $pct }% of rows ({ $removed } of { $read }).
plan-tip-scan-estimate = Table { $table } (about { $rows } rows) is read in full for a condition.
plan-tip-index-candidate = An index on { $columns } would let it read only the rows it needs.
plan-tip-index-unused = There is an index { $index } on { $column }, but the planner didn't pick it: the condition matches too many rows, the column is wrapped in a function or cast, or the statistics are stale.
plan-tip-filter-index = Index { $index } finds extra rows: the filter after it discards { $pct }% ({ $removed }). An index that also covers the filter columns would pick the rows directly.
plan-tip-loop-scan = Table { $table } is read in full { $loops } times — once per row of the join's outer input.
plan-tip-lossy = The bitmap didn't fit in work_mem and became lossy: { $blocks } pages were rechecked in full.
plan-tip-heap-fetches = Index Only Scan went to the table { $fetches } times: the visibility map is stale. VACUUM will update it.
plan-tip-workers = { $launched } of { $planned } parallel workers were launched: not enough were free (max_parallel_workers).
plan-tip-sqlite-auto-index = SQLite builds a temporary index every time the statement runs. A permanent index avoids that.
plan-tip-sqlite-temp-btree = A temporary B-tree for { $what }: rows are ordered separately, without an index.
plan-tip-sqlite-correlated = The correlated subquery runs again for every row of the outer query.
plan-tip-sqlite-scan = Table { $table } ({ $rows } rows) is read in full.
plan-tip-never-analyzed = Statistics were never collected for table { $table }: the planner guesses row counts.
plan-tip-stale-stats = Statistics of table { $table } are stale: { $pct }% of rows changed since the last ANALYZE.
plan-tip-dead-rows = Table { $table } has { $pct }% dead rows, and reads go through them too. VACUUM will reclaim the space.
plan-tip-jit = JIT compilation took { $time } — { $pct }% of the statement's time. It doesn't pay off for short statements.
plan-tip-fk-trigger = Checking foreign key { $name } took { $time } ({ $pct }% of the time). An index on the key columns of the referencing table usually helps.
plan-tip-trigger = Trigger { $name } took { $time } ({ $pct }% of the statement's time).
plan-tip-cache = { $pct }% of pages ({ $size }) were read from disk, not from cache. A second run is usually faster.

plan-op-full-scan = Reads every row of the table in order. Fine for small tables or when most rows are needed.
plan-op-index-only = Takes the data straight from the index without visiting the table.
plan-op-bitmap-index = Uses the index to build a map of pages holding the needed rows.
plan-op-bitmap-heap = Reads table pages from the map built by the index, in their on-disk order.
plan-op-auto-index = SQLite builds a temporary index for the duration of the statement.
plan-op-index-scan = Finds the needed rows through an index.
plan-op-nested-loop = For each row of the outer input, looks for matches in the inner one. Good when there are few outer rows and the inner ones are found by index.
plan-op-hash-join = Builds a hash table from one input and probes it with the other. Good for large joins without a suitable index.
plan-op-merge-join = Merges two inputs ordered by the join key.
plan-op-hash = Builds a hash table for a join.
plan-op-sort = Orders the rows. Writes to disk if they don't fit in memory.
plan-op-aggregate = Groups rows and computes aggregates.
plan-op-limit = Returns the first rows and stops reading.
plan-op-gather = Collects rows from parallel workers.
plan-op-materialize = Stores an intermediate result to read it again.
plan-op-memoize = Remembers results of the inner input for repeated keys.
plan-op-filter = Discards rows that don't match the condition.
plan-op-cte = Reads the result of a CTE (WITH).
plan-op-modify = Changes table rows.
