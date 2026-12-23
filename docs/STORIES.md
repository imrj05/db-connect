# DB Connect stories

A backlog to bring DB Connect up to the reference database client walked in
[screens/INDEX.md](screens/INDEX.md) (2026-12-06). DB Connect already has the
core: connections with TLS and the Keychain, the explorer, a paged grid with
filters and sorting, the cell viewer, the inspector, the SQL editor with
completion, history and saved queries, the palette, ⌘K, export, and the
confirmation modal (see [ROADMAP.md](../ROADMAP.md)). These stories cover
what the reference has and DB Connect lacks.

Checks: `[unit]` cargo test, `[live]` an ignored test against the scratch
server, `[snap]` a screenshot of the running app compared with the named
reference screen, `[manual]` a person tries it.

Every milestone ends with an app you can use for a day. Inside a milestone,
stories that others depend on come first. "Screens:" names the reference
screenshots in `docs/screens/`.

## M1 Edit data

Editing is the largest gap: the reference is a read-write table editor.

### S-001 Edit a cell in the grid
As the user, I double-click a cell (or press Return), type a new value and
press Return. The cell shows the pending value in a changed colour.
Screens: 10-customers-grid.jpg, 17-orders-grid.jpg
Acceptance:
- [snap] A changed cell is tinted and its row is marked changed in the gutter.
- [unit] A pending edit records table, primary key, column, old value and new value.
- [unit] Editing is refused, with a reason in the footer, on a view or a table without a primary key.
- [manual] Esc while editing restores the old value.
Status: done (2026-12-06)

### S-002 Commit or discard pending changes
As the user, I press ⌘S to commit every pending change in the tab, or
⌘⇧Delete to discard them.
Screens: 10-customers-grid.jpg
Depends: S-001
Acceptance:
- [unit] Pending edits become one `UPDATE … WHERE pk = $n` per row, with bound parameters, run in one transaction.
- [live] A committed edit is read back from the server; a failed one rolls back every statement and keeps the edits pending.
- [self] On staging the confirmation modal lists the statements and its verb names the environment; on locked production ⌘S is disabled.
- [snap] The footer shows "N changes" with Commit and Discard buttons while edits are pending.
Status: done (2026-12-06)

### S-003 Preview the SQL of pending changes
As the user, I open Preview to see the exact statements a commit will run.
Screens: 10-customers-grid.jpg
Depends: S-002
Acceptance:
- [snap] A sheet lists the statements in a read-only, highlighted editor, with a Copy button.
- [unit] The preview text matches the statements that commit runs.
Status: done (2026-12-06)

### S-004 Add a row
As the user, I press ⌘I (or + Row) to append an empty row, fill it, and
commit it.
Screens: 10-customers-grid.jpg
Depends: S-002
Acceptance:
- [unit] A new row becomes an `INSERT` that leaves out the columns left empty, so server defaults apply.
- [live] A committed row shows its generated key after the reload.
- [snap] The new row is tinted green until it is committed.
Status: done (2026-12-06)

### S-005 Delete selected rows
As the user, I mark rows and press Delete; they are struck through until I
commit.
Screens: 10-customers-grid.jpg
Depends: S-002
Acceptance:
- [unit] Marked rows become `DELETE … WHERE pk IN (…)`.
- [snap] Rows that will be deleted are struck through and tinted red.
Status: done (2026-12-06)

### S-006 Set a cell to NULL or to its default
As the user, I set a cell to NULL or to the column default from the cell's
menu or with a shortcut.
Screens: 11-table-details.jpg
Depends: S-001
Acceptance:
- [unit] NULL and DEFAULT are written as keywords, not strings.
- [snap] The pending cell shows NULL drawn muted.
Status: done (2026-12-06). There is no cell menu yet: the command palette
offers "Set Cell to NULL" and "Set Cell to Default" instead.

### S-007 Edit fields in the inspector
As the user, I change a field in the inspector and it becomes a pending edit
in the grid.
Screens: 11-table-details.jpg
Depends: S-001
Acceptance:
- [snap] Each inspector field is an editable box with its type label.
- [unit] An inspector edit and a grid edit of the same cell are one pending change.
Status: done (2026-12-06)

### S-008 Cancel a running query
As the user, I press ⌘. or a Cancel button while a query runs.
Screens: 26-open-anything.jpg
Acceptance:
- [live] Cancel stops a `pg_sleep(30)` within a second, and the tab shows "Cancelled".
- [snap] The run button turns into Cancel while a query runs.
Status: done (2026-12-06). The query tab says "Query cancelled"; a table tab
says "Loading cancelled".

## M2 Structure

### S-010 See a table's columns in the Structure view
As the user, I switch the footer to Structure and see every column's name,
type, nullability, default, foreign key, check and comment.
Screens: 12-structure.jpg
Acceptance:
- [live] The columns match `information_schema.columns` for `orders`.
- [snap] Primary-key chips sit above the grid, with a column search field.
Status: done (2026-12-06). Structure is read-only and refreshes when brought into view.

### S-011 See a table's indexes
As the user, I switch the footer to Index and see each index's name,
algorithm, uniqueness, columns, condition and include list.
Screens: 13-index.jpg
Depends: S-010
Acceptance:
- [live] `orders_customer_idx` and the primary key show with the right columns.
- [snap] The Index view matches the reference's layout.
Status: done (2026-12-06). The Index view is read-only and refreshes when brought into view.

### S-012 Read a table's CREATE script
As the user, I press DDL in the Structure view and read the full CREATE
script, with Copy.
Screens: 15-ddl.jpg
Depends: S-010
Acceptance:
- [live] The script recreates the table on a fresh database (columns, keys, indexes, checks).
- [snap] A popover shows the highlighted script and an estimated row count.
Status: done (2026-12-06). The script fills the tab as the reference draws it,
with Copy and "Estimated rows" along the bottom, rather than a popover.

### S-013 See check constraints and triggers
As the user, I open Checks and Triggers from the Structure and Index footers.
Screens: 14-checks.jpg, 16-triggers.jpg
Depends: S-010
Acceptance:
- [live] A check added to `products` and a trigger on `orders` are listed with their definitions.
- [snap] Each popover shows a list and the selected item's definition.
Status: done (2026-12-06). They open as panels under Index and Structure, as the
reference draws them: Checks lists every definition, Triggers shows the
selected trigger's definition beside the list.

### S-014 Add or change a column
As the user, I edit a row in the Structure view (or add one with + Column)
and commit it as an `ALTER TABLE`.
Screens: 12-structure.jpg
Depends: S-010, S-002
Acceptance:
- [unit] Name, type, null, default and comment edits become the matching `ALTER TABLE` statements.
- [self] The commit goes through the confirmation modal, which lists the statements.
Status: done (2026-12-06). One column at a time: the editor opens under the grid.

### S-015 Add or drop an index
As the user, I add an index with + Index, or delete one, and commit it.
Screens: 13-index.jpg
Depends: S-011, S-002
Acceptance:
- [unit] It becomes `CREATE INDEX` or `DROP INDEX`, named, on the chosen columns.
- [live] The new index appears after the reload.
Status: done (2026-12-06). Columns are names only (no expressions); the index
is built without CONCURRENTLY, inside the commit's transaction.

## M3 Navigate

### S-020 See columns, functions and materialized views in the tree
As the user, I expand a table in the sidebar to see its columns and types,
and I see functions and materialized views in their own groups.
Screens: 09-tree-expanded.jpg
Acceptance:
- [live] `paid_orders` is listed as a materialized view and `order_count` as a function.
- [snap] Columns show their type, the primary key has a key mark, and each kind has its own icon.
Status: done (2026-12-06). Functions are listed, not opened; their arguments
show only to tell overloads apart.

### S-021 Preview a table with a single click
As the user, I single-click tables to look through them in one preview tab,
and double-click (or edit) to keep the tab.
Screens: 10-customers-grid.jpg
Acceptance:
- [unit] A preview tab is replaced by the next single click and kept by a double-click or an edit.
- [snap] The preview tab's title is italic.
Status: done (2026-12-06). Restored tabs come back kept; the palette's Open
Table keeps too.

### S-022 Switch schema from the sidebar footer
As the user, I pick a schema from the sidebar footer and the tree shows only
that schema.
Screens: 08-workspace-empty.jpg
Acceptance:
- [snap] The footer shows the schema pop-up next to +.
- [unit] The choice is saved per connection and database.
Status: done

### S-023 Find saved queries and history in the sidebar
As the user, I switch the sidebar to Queries or History and search them.
Screens: 23-sidebar-queries.jpg, 24-sidebar-history.jpg
Acceptance:
- [snap] The sidebar has Items, Queries and History tabs, each with a search field.
- [snap] History is grouped by day, and each entry shows its time and coloured SQL.
- [unit] Search matches the name and the SQL text.
Status: done

### S-024 Follow a foreign key from a cell
As the user, I click the → in a foreign-key cell to open the referenced row.
Screens: 17-orders-grid.jpg
Acceptance:
- [live] Following `orders.customer_id` opens `customers` filtered to that id.
- [snap] Foreign-key cells show a →.
Status: done

### S-025 Jump to anything
As the user, I press ⌘P (Open Anything) and type to jump to a table, a
database, a saved query or a command.
Screens: 26-open-anything.jpg
Acceptance:
- [unit] One list ranks tables, databases, saved queries and commands, with their shortcuts.
- [snap] The palette matches the reference layout, with an icon per row.
Status: done

### S-026 Switch to another saved connection with ⌘⇧K
As the user, I press ⌘⇧K and pick a saved connection to open in a new
workspace.
Screens: 26-open-anything.jpg, 01-welcome.jpg
Acceptance:
- [snap] The palette lists saved connections with their tag colour.
- [manual] Picking one opens a workspace window, or focuses it if it is already open.
Status: done

### S-027 Jump to a column
As the user, I press ⌘L, type a column name and the grid scrolls to it.
Screens: 18-filters-columns-menu.jpg
Acceptance:
- [unit] It reuses `revealed_offset` to scroll the column into view.
- [snap] A small list of the columns filters as I type.
Status: done

### S-028 Choose the columns to show
As the user, I press ⌥⌘F and untick the columns I don't want in the grid.
Screens: 18-filters-columns-menu.jpg
Acceptance:
- [unit] Hidden columns are saved per table and left out of the SELECT.
- [snap] A checklist popover with Show all and Hide all.
Status: done

## M4 Query

### S-030 Run all statements or only the current one
As the user, I press ⌘↵ to run the statement under the caret, or use the
run menu to run all of them.
Screens: 19-sql-empty.jpg
Acceptance:
- [unit] The current statement is found by caret position, across comments and strings.
- [snap] A split Run button with a menu.
Status: done

### S-031 See every statement's outcome in Message
As the user, I switch the results to Message and see each statement's
status, row count and time.
Screens: 21-sql-message.jpg
Depends: S-030
Acceptance:
- [live] Three statements produce three lines, with the error on the one that failed.
- [snap] A Data / Message / Chart switch in the results footer.
Status: done

### S-032 Set a row limit for the editor
As the user, I pick a limit (none, 100, 1,000, 10,000) from the editor's
status line.
Screens: 19-sql-empty.jpg
Acceptance:
- [unit] The limit is applied without rewriting SQL that already has a LIMIT.
- [snap] A limit pop-up in the editor status line.
Status: done

### S-033 Page through SQL editor results
As the user, I page through a result larger than one page.
Screens: 20-sql-results.jpg
Acceptance:
- [live] A 1,500-row query pages in 300s, with the right range in the footer.
Status: done

### S-034 Beautify SQL
As the user, I press ⌘I in the editor to reformat the SQL.
Screens: 19-sql-empty.jpg
Acceptance:
- [unit] Formatting keeps every token, comment and string, and is idempotent.
Status: done

### S-035 Build a filter from several conditions
As the user, I add filter rows (⌘I), turn them on and off (⌘B), switch one
to raw SQL, and apply all of them (⌘↵).
Screens: 18-filters-columns-menu.jpg
Acceptance:
- [unit] Enabled rows join with AND into one parameterised WHERE; raw SQL is used as written.
- [snap] Each row has an on/off box, a column, an operator, a value, and − / +.
Status: done

### S-036 Chart a result
As the user, I switch the results to Chart, pick the x and y columns, and
see a line or bar chart.
Screens: 22-sql-chart.jpg
Depends: S-031
Acceptance:
- [unit] Picking numeric y columns and an x column builds the series; non-numeric values are skipped and counted.
- [snap] The empty state says to pick a y-axis.
Status: done

### S-037 Search within results
As the user, I press the search button in the results footer and matching
cells are highlighted.
Screens: 20-sql-results.jpg
Acceptance:
- [unit] Matching is case-insensitive across the loaded rows; next and previous move the selection.
Status: done

## M5 Server

### S-040 See and stop running queries
As the user, I open Process List to see the server's sessions, and kill one.
Screens: 28-process-list.jpg
Acceptance:
- [live] A `pg_sleep` session from another connection shows up, and Kill ends it via `pg_terminate_backend`.
- [self] Kill asks first, through the confirmation modal.
- [snap] A sheet with a grid, Refresh, Kill and Dismiss.
Status: done

### S-041 Create a database from ⌘K
As the user, I press New… in the database picker, name the database, and
it opens.
Screens: 27-open-database.jpg
Acceptance:
- [live] `CREATE DATABASE` runs, and the new database opens in the workspace.
- [snap] New… sits next to Open.
Status: done

### S-042 Reconnect, or reload the current tab
As the user, I use Connection > Reconnect after the server dropped me, and
reload the current tab with ⌘R.
Screens: 08-workspace-empty.jpg
Acceptance:
- [live] After the server restarts, Reconnect gets the workspace working again without closing tabs.
Status: done

## M6 Connections

### S-050 Tag a connection and give it a colour
As the user, I set a connection's tag (local, dev, staging, production) and
a colour, and the environment pill and Welcome row use them.
Screens: 06-pg-connection.jpg, 08-workspace-empty.jpg
Acceptance:
- [unit] The tag drives the existing environment rules (writes, lock).
- [snap] A swatch row and a tag pop-up in the form; the pill is tinted.
Status: done

### S-051 Group and search connections on the Welcome window
As the user, I put connections into groups and search them by name or host.
Screens: 01-welcome.jpg
Acceptance:
- [unit] Groups are saved in `profiles.json`; search matches name, host and database.
- [snap] Rows show an engine badge, the name, and `host : database`.
Status: done

### S-052 Connect over SSH
As the user, I turn on Over SSH and give the server, user, and a password or
key.
Screens: 07-pg-connection-ssh.jpg
Acceptance:
- [unit] The host key is checked against known_hosts, and an unknown key asks first.
- [live] Connecting through a local sshd forward reaches the scratch server.
- [snap] The SSH section appears under the form when the toggle is on.
Status: done

### S-053 Run bootstrap commands on connect
As the user, I write SQL (such as `SET search_path`) that runs every time
the connection opens.
Screens: 06-pg-connection.jpg
Acceptance:
- [live] A `SET` in the bootstrap is in effect in the editor.
Status: done

### S-054 Use client certificates
As the user, I pick a key, a certificate and a CA file for TLS.
Screens: 06-pg-connection.jpg
Acceptance:
- [live] A server that requires a client certificate accepts the connection.
Status: done

### S-055 Import a connection from a URL
As the user, I paste a `postgresql://` URL to fill in the form.
Screens: 05-driver-picker.jpg
Acceptance:
- [unit] Host, port, user, database and `sslmode` are parsed; the password goes to the Keychain, never to a file.
Status: done

## M7 Settings and look

### S-060 Open a Settings window
As the user, I press ⌘, and see panes listed in a sidebar.
Screens: 30-settings-general.jpg
Acceptance:
- [snap] A Settings window with a pane list and a search field.
- [unit] Settings are saved in the data folder and read at launch.
Status: done

### S-061 Set the query timeout and keep-alive
As the user, I set the query timeout and choose whether to keep connections
alive.
Screens: 30-settings-general.jpg
Depends: S-060
Acceptance:
- [live] A timeout of 1 second stops `pg_sleep(5)`.
Status: done

### S-062 Choose grid display options
As the user, I turn striped rows and row numbers on or off, and choose the
row count above which counts are estimated.
Screens: 31-settings-table.jpg
Depends: S-060
Acceptance:
- [snap] The grid with stripes and row numbers off and on.
Status: done

### S-063 Choose editor behaviour
As the user, I choose uppercase keywords, auto-closed brackets, and tabs or
spaces with a width.
Screens: 32-settings-editor.jpg
Depends: S-060
Acceptance:
- [unit] Typing `(` inserts `()` when closing is on; Tab inserts the chosen indent.
Status: done

### S-064 Switch between light and dark
As the user, I pick Auto, Light or Dark, and the whole app follows.
Screens: 33-settings-fonts-themes.jpg
Depends: S-060
Acceptance:
- [snap] Welcome, the workspace and the editor in dark mode.
- [unit] Both themes pass the contrast checks on text and selection tokens.
Status: done

### S-065 Choose the editor and grid fonts
As the user, I choose the font, size and line height for the editor and the
grid, with a preview.
Screens: 33-settings-fonts-themes.jpg
Depends: S-064
Acceptance:
- [snap] The preview updates as the size changes.
Status: done

### S-066 Warn before UPDATE or DELETE without WHERE
As the user, I get a confirmation when a statement would change every row,
even on a local connection.
Screens: 34-settings-security.jpg
Acceptance:
- [unit] `update t set x = 1` and `delete from t` are flagged; `… where …` is not.
- [self] The confirmation modal names the table.
Status: done

### S-067 Change a shortcut
As the user, I record a new shortcut for a command in the Keymap pane, or
reset it.
Screens: 36-settings-keymap.jpg
Depends: S-060
Acceptance:
- [unit] Custom bindings override defaults and survive a restart; a clash is reported.
Status: done

## M8 More engines

PostgreSQL is the only engine today: `Connection` wraps a Postgres pool and
every catalog query is Postgres SQL. These stories put each engine behind the
same `Connection`, with a capability list so the interface hides what an
engine doesn't have (SQLite has no schemas, users or sessions; Redis has no
tables). MySQL/MariaDB and SQLite use sqlx, which the app already depends on;
MongoDB and Redis are not SQL and get their own browsers.

### S-070 Put PostgreSQL behind an engine backend
As the user, nothing changes: the app still connects to PostgreSQL. Inside,
`Connection` dispatches to a backend per engine, and each engine says what it
supports.
Acceptance:
- [unit] Every existing test passes, and each engine's capabilities are listed.
- [live] The PostgreSQL live suite passes unchanged.
Status: done

### S-071 Pick an engine for a new connection
As the user, I pick PostgreSQL, MySQL, MariaDB, SQLite, MongoDB or Redis
first, and the sheet shows that engine's fields (a file for SQLite; host,
port and user for servers). Welcome rows carry the engine's badge.
Screens: 05-driver-picker.jpg, 06-pg-connection.jpg
Depends: S-070
Acceptance:
- [unit] A profile saved before engines existed loads as PostgreSQL.
- [snap] The picker, and the SQLite sheet with its file field.
Note: the picker lists only the engines that connect so far (PostgreSQL and
SQLite); each later engine joins it with its own connect story.
Status: done

### S-072 Open a SQLite file and browse it
As the user, I open a `.sqlite` or `.db` file and see its tables and views,
open one in the grid, sort, filter and page it.
Depends: S-071
Acceptance:
- [live] A scratch file's tables list, page and count, with NULLs and blobs shown.
Status: done

### S-073 Run SQL on SQLite
As the user, I run statements on a SQLite file in the editor, with results,
messages, history and the same write guard by environment.
Depends: S-072
Acceptance:
- [live] A write on a staging file waits for confirmation; on a local one it commits.
Status: done

### S-074 Edit rows and see the structure of a SQLite table
As the user, I edit, add and delete rows, and see the columns, indexes and
`CREATE` statement of a SQLite table.
Depends: S-072
Acceptance:
- [live] An edit commits; a table without a primary key is edited by `rowid`.
- [unit] Names are quoted with `"` and values bound, never pasted.
Note: setting a column back to its default is refused (SQLite's `UPDATE`
has no `default`). SQLite column and index changes are available from the
Structure and Index panes.
Status: done

### S-075 Connect to MySQL or MariaDB
As the user, I connect to MySQL or MariaDB with a password, TLS, an SSH
tunnel, or a `mysql://` URL.
Depends: S-071
Acceptance:
- [live] Connect to the scratch MySQL server; a wrong port says so.
- [unit] `mysql://` URLs fill the sheet.
Note: tested against MySQL; MariaDB uses the same driver and SQL, and its
one known difference (no `statistics.expression`) is avoided, but no
MariaDB server has been run yet.
Status: done

### S-076 Browse MySQL databases and tables
As the user, I see the server's databases and their tables and views, open
one in the grid, and sort, filter and page it.
Depends: S-075
Acceptance:
- [live] Tables list with their columns and keys; a page reads with NULLs, dates and decimals as text.
- [unit] Names are quoted with backticks.
Status: done

### S-077 Run SQL on MySQL
As the user, I run statements on MySQL with the statement timeout, cancel
and the write guard.
Depends: S-076
Acceptance:
- [live] A long `SELECT SLEEP(5)` stops at a 1-second timeout and can be cancelled.
Status: done

### S-078 Edit MySQL rows and see a table's structure
As the user, I edit, add and delete rows, and see the columns, indexes and
`SHOW CREATE TABLE` of a MySQL table, and the process list.
Depends: S-076
Acceptance:
- [live] An edit commits; the DDL tab shows `SHOW CREATE TABLE`; a query is killed from the process list.
Status: done

### S-079 Design the MongoDB and Redis browsers
As the user of a document or key-value store, I get screens that fit it: a
collection of documents, and a key list by pattern with each key's type.
Depends: S-071
Acceptance:
- [manual] `docs/design-nosql.md` sketches both browsers, their words and keys, and is agreed.
Status: done

### S-080 Browse MongoDB collections
As the user, I connect with a `mongodb://` URL, see databases and
collections, and page a collection's documents as a grid or as JSON with a
filter.
Depends: S-079
Acceptance:
- [live] A scratch collection pages; a `{"status": "paid"}` filter narrows it.
Status: done

### S-081 Edit MongoDB documents
As the user, I edit a document as JSON, add one and delete one, with the
confirmation by environment.
Depends: S-080
Acceptance:
- [live] An edited document is replaced by `_id`; invalid JSON is refused with its position.
Status: done

### S-082 Browse Redis keys
As the user, I connect to Redis, list keys by pattern with their type and
TTL, and see a value by type (string, hash, list, set, sorted set).
Depends: S-079
Acceptance:
- [live] `SCAN` pages through scratch keys; each type's value shows.
Status: done

### S-083 Edit Redis keys
As the user, I set a string, change a hash field, set or clear a TTL, and
delete a key, with the confirmation by environment.
Depends: S-082
Acceptance:
- [live] Each change shows on the next read; deleting asks first on staging.
Status: done

## Later

- Import CSV, JSON or an SQL dump into a table (File > Import).
- Search across every table in a database (Tools > Search in Database).
- Database user management (roles and grants).
- ER diagram (Tools > Show Diagram).
- Split pane right, and more than one workspace in a window.
- Query parameters (`:name` variables) in the editor.
- Metrics board: pinned charts that refresh (29-metrics-board.jpg).

## Dropped

- 02-backups.jpg, 03-new-schedule.jpg, 04-schedule-scripts.jpg: scheduled
  backups. `pg_dump` and cron do this better than a client.
- 25-assistant.jpg, 37-settings-ai-agent.jpg: the in-app AI chat. Not a goal
  for a personal client.
- 38-settings-mcp.jpg: the built-in MCP server. An agent CLI is a later,
  separate decision.
- 35-settings-connections.jpg: shared connection folders and sync. Only
  needed for teams.
- 39-settings-about.jpg: licence, beta channel and vendor links.
- Licence and purchase prompts, and the passcode lock (34-settings-security.jpg,
  passcode half). The OS account protects the app.
- Theme import from git or files, and plugins.
- The 20 engines other than PostgreSQL, MySQL and SQLite.
