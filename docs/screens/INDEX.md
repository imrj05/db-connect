# Reference app screen index

A walk through the reference database client (PostgreSQL only), taken on
2026-12-06 against the scratch server (127.0.0.1:55432, `db_connect_test`,
sample tables `customers`, `products`, `orders`, `order_items`, `invoices`).

The screenshots are JPEGs kept out of git (`docs/screens/*.jpg` in
`.gitignore`). This file records structure and behavior only: no text, logo
or icon is taken from the app.

## Welcome and connections

### 01-welcome.jpg

Page: Welcome window. Reached from: app launch.
Layout: a narrow left pane (app mark, version, licence actions, a sync
action) and a wide right pane holding two tabs: Connections and Backups.
Elements: a toolbar with a new connection button, a new group button and a
search field. Each connection row shows an engine badge, the name, and a
`host : database` line.
Actions: open a connection (double-click), create one, group connections,
search them.
Shortcuts seen: none.

### 02-backups.jpg

Page: Backups tab of the Welcome window. Reached from: Welcome > Backups.
Layout: a list of backup schedules with an empty state.
Actions: create a schedule.

### 03-new-schedule.jpg

Page: Backup schedule editor. Reached from: Backups > new schedule.
Layout: a form. It has a name; a repeat rule (daily plus a time); toggles for
notify and auto start; a source (a connection, or a folder with advanced
options); and a destination.
Actions: edit, run.
Note: creating a schedule saves an untitled one at once.

### 04-schedule-scripts.jpg

Page: The schedule editor's scripts section.
Layout: tabs for Before and After backup scripts, a timeout in seconds, and a
Test button.

### 05-driver-picker.jpg

Page: New connection sheet, step 1. Reached from: Welcome > +.
Layout: a search field over a grid of 23 database engines, each one an icon
tile. The footer holds Cancel, Import, New Group and Create.
Actions: pick an engine, import connections from a file or URL.

### 06-pg-connection.jpg

Page: PostgreSQL connection form. Reached from: the driver picker > Create.
Layout: a two-column form.
- Identity: name, a status colour (6 swatches), a tag (local, dev, staging,
  production), and a safe-mode level.
- Server: host or socket, port, user, password with a "store in keychain"
  pop-up, database, extra options, and bootstrap commands.
- TLS: an SSL mode pop-up, a negotiation pop-up, and key, certificate and CA
  certificate file pickers.
- Footer: Over SSH toggle, Save, Test, Connect.

### 07-pg-connection-ssh.jpg

Page: The same form with Over SSH on.
Layout: an extra section with the SSH server, port, user, password, a
use-SSH-key toggle and a private key picker.

## Workspace

### 08-workspace-empty.jpg

Page: A connected workspace with no tab open.
Layout:
- Toolbar, left: sidebar toggle, a few action icons, a lock, a database
  button and an SQL button.
- Toolbar, centre: a full-width environment pill, tinted by the connection's
  tag, reading `TAG | engine version : connection : database : current tab`.
- Toolbar, right: a warning badge, reload, metrics, an Open Anything button,
  and bottom and right panel toggles.
- Sidebar: Items, Queries and History tabs; a search field with a filter
  button; the object tree; a footer with + ▾ and a schema pop-up.
- Centre: an empty-state illustration.
- Right panel: Details and Assistant tabs.

### 09-tree-expanded.jpg

Page: The sidebar tree expanded.
Elements: groups for functions and tables. Tables, views and materialized
views each have their own icon. Expanding a table lists its columns with
their types, and a key mark on the primary key.

### 10-customers-grid.jpg

Page: A table tab showing data. Reached from: a single click on a table.
Layout:
- Tab bar: a single click opens an italic preview tab, which the next single
  click replaces. Back and forward buttons sit before the tabs and a split
  toggle after them.
- Grid: striped rows; NULL drawn muted; a → on foreign-key cells; a stepper
  on enum and timestamp cells.
- Footer: a Data / Structure / Index segmented control, `+ Row`, a row range
  ("1-300 of N rows", pages of 300), Filters, Columns, previous and next
  page, and settings.

### 11-table-details.jpg

Page: The right panel's Details tab with a table selected.
Elements: the table's total, data and index size, and its comment. With a row
selected it lists every field as an editable value with a type label.

### 12-structure.jpg

Page: Structure view. Reached from: footer > Structure.
Layout: a header with the name, primary-key chips and a column search field.
Below it is an editable grid with these columns: #, name, type, nullable,
check, default, foreign key and comment.
Footer: + Column, Triggers, DDL.

### 13-index.jpg

Page: Index view. Reached from: footer > Index.
Layout: an editable grid with these columns: name, algorithm, unique, columns,
condition, include, storage parameters and comment.
Footer: + Index, Checks.

### 14-checks.jpg

Page: Check constraints popover. Reached from: Index view > Checks.
Elements: a list of check constraints and + Check.

### 15-ddl.jpg

Page: DDL popover. Reached from: Structure > DDL.
Elements: the table's full CREATE script in a read-only editor, with an
estimated row count.

### 16-triggers.jpg

Page: Triggers popover. Reached from: Structure > Triggers.
Elements: a trigger list, a body editor, and + Trigger.

### 17-orders-grid.jpg

Page: A grid with foreign keys and an enum. Same layout as 10.

### 18-filters-columns-menu.jpg

Page: Filter bar and Columns menu. Reached from: footer > Filters, or ⌘F.
Layout:
- Each filter row: an on/off checkbox, a column or Raw SQL pop-up, an operator,
  a value, Apply, and − / +.
- A second row: settings, Export, SQL, the filter shortcuts, Clear, and an
  Apply All pull-down.
- Filter shortcuts: show ⌘F, insert ⌘I, remove ⌘⇧I, apply all ⌘↩, move up and
  down ⌘↑ / ⌘↓, toggle ⌘B, exit Esc.
Columns menu: choose the columns to show (⌥⌘F), jump to a column (⌘L), and
search and replace within the table.

## SQL editor

### 19-sql-empty.jpg

Page: An SQL query tab.
Layout:
- Editor with line numbers.
- Status line: line, column and character position.
- A limit pop-up (none, or a row count).
- Beautify (⌘I).
- A Run Current split button (⌘↵) whose menu offers Run All.

### 20-sql-results.jpg

Page: Results below the editor.
Layout: a result grid. Its footer has a Data / Message / Chart segmented
control, the run time, the row count, pin, search, and Export.
After a run the environment pill reports how many statements ran.

### 21-sql-message.jpg

Page: Results > Message. One line per statement, with its status and row
count.

### 22-sql-chart.jpg

Page: Results > Chart.
Elements: Styles, y-axis and x-axis pickers, an empty state that says to pick
a y-axis, "Add to Metrics Board", and Reset.

### 23-sidebar-queries.jpg

Page: Sidebar > Queries. The saved (favourite) queries, with a search field.
The empty state says to right-click to add one.

### 24-sidebar-history.jpg

Page: Sidebar > History. Past statements grouped by day, each with its time
and its SQL in colour, with a search field.

### 25-assistant.jpg

Page: Right panel > Assistant. An AI chat with an add-context button, a
prompt field, and a provider and model picker.

### 26-open-anything.jpg

Page: Open Anything palette. Reached from: Navigate > Open Anything.
Elements: a search field over tables, databases and files, and a list of
commands with their shortcuts:
- Open connection ⌘⇧K, open database ⌘K, cancel running queries ⌘.
- Workspace overview ⌘⇧\, settings ⌘,
- Without shortcuts: sync, diagram, metrics board, legacy backup and restore,
  user management, customize toolbar, and MCP server and activity.

### 27-open-database.jpg

Page: Open database sheet. Reached from: ⌘K.
Elements: a search field, a list of the server's databases, Cancel, New…
(create a database) and Open.

### 28-process-list.jpg

Page: Running queries sheet. Reached from: Tools > Process List.
Elements: a grid of the server's activity rows (database, pid, user,
application, client, query start, state, query), with Dismiss, Refresh and
Kill.

### 29-metrics-board.jpg

Page: Metrics board. Reached from: Tools > Show Metrics Board.
Layout: it opens as a new window tab. A left list holds the boards with a
search field. On the right is a dotted canvas for chart widgets. Toolbar
buttons: add, lock, database, status, grid and assistant.

## Settings

### 30-settings-general.jpg

General settings:
- Application: language, reopen workspaces at startup, what ⌘T opens, report
  crashes.
- Connections: query timeout in seconds, keep the connection alive.
- CSV: delimiter, quoting, line break, decimal separator.

### 31-settings-table.jpg

Table settings:
- Data rendering: auto-hide scrollers, striped rows, line numbers in tables
  and in results, estimate the count above N rows, PostGIS geometry as WKT.
- Export: reveal the folder after an export.

### 32-settings-editor.jpg

Editor settings:
- SQL editor: autosave queries, uppercase keywords, close brackets and
  quotes, the completion key, and the key-binding set.
- Indentation: spaces or tabs, width, and indent type.
- Query parameters: enable them, look inside strings, the variable format
  (with an example).

### 33-settings-fonts-themes.jpg

Fonts and themes, with SQL Editor / Data Table / Application tabs:
- A font pop-up, size and line height, and a live preview.
- A theme list: system, light and dark, plus built-in dark and light themes.
- A token colour table (comment, number, strings, keyword, identifier,
  function, current-query, selection, error and bracket backgrounds), each
  with a hex value and a swatch.
- Footer: add theme, restore defaults.

### 34-settings-security.jpg

Security settings:
- Safe mode: the default level for new connections, unlock with Touch ID, and
  warn before UPDATE or DELETE without WHERE.
- Passcode: enable it, unlock with Touch ID, auto-lock delay, change passcode.

### 35-settings-connections.jpg

Connection storage settings: sources (this Mac, plus shared folders you
add), and the folders for connections, queries and history, and other
state.

### 36-settings-keymap.jpg

Keymap settings: every command grouped (Navigate, Table grid, SQL editor, and
more), each with a recordable shortcut and a Reset button.

### 37-settings-ai-agent.jpg

AI agent settings: show or hide the Assistant tab, a list of providers, and
each provider's name, key, host and path.

### 38-settings-mcp.jpg

MCP server settings:
- Enable the server, its status and activity, and the port.
- TLS remote access, and approval for unsafe queries.
- Token generation, and install buttons for agent clients.

### 39-settings-about.jpg

About: the version, beta updates, auto-update, check for updates, and links.

---

## Navigation map

- **Welcome window**: a connection, which opens the workspace window; + opens
  the driver picker, then the connection form; the Backups tab opens the
  schedule editor.
- **Workspace sidebar**
  - Items: the object tree; a table opens a preview tab (Data), a function
    opens its definition; the schema pop-up switches schema.
  - Queries: a saved query opens in an SQL tab.
  - History: a statement opens in an SQL tab.
- **Table tab footer**: Data, Structure (with Triggers and DDL popovers) and
  Index (with a Checks popover); Filters opens the filter bar; Columns opens
  its menu.
- **SQL tab**: the results' Data, Message and Chart tabs; Chart > Add to
  Metrics Board.
- **Right panel**: Details (the table, or the selected rows) and Assistant.
- **Toolbar**: the environment pill (tag colour, location breadcrumb); lock
  (safe mode); database (⌘K sheet); SQL (new query tab); metrics (metrics
  board); ⌘ (Open Anything); and the panel toggles.
- **Sheets**: open database (⌘K), open connection (⌘⇧K), process list, and
  the database user manager.

## Command map

| Menu | Items (shortcut where seen) |
| --- | --- |
| App | About, register licence, check for updates, Settings ⌘,, Services, Hide, Hide others, Show all, Quit, Quit and keep windows |
| File | Open…, Open recent, Save as…, New workspace, New SQL viewer, Export ▸ (tables…; this table with column selection…), Import ▸ (CSV, JSON, SQL dump), Close, Close all |
| Edit | Undo, Redo, Commit (⌘S), Discard, Preview, Add row (⌘I in grid), Duplicate rows, Cut, Copy, Copy selected cells, Paste, Paste to selected cells, Select word, Select all words, Delete, Select all, Toggle line comment ⌘/, Toggle block comment ⌥⌘/, Font size ⌘= / ⌘-, Find, Transformations, the system items |
| View | Show tab bar, Show all tabs, Toggle sidebars, Full screen |
| Tools | Process list, Show diagram, Show metrics board, User management, Search in database…, Sync database…, Backup / restore (legacy), Schedule task history, Run custom script, Manage plugins |
| Connection | New…, Edit…, Open a database ⌘K, Open a connection ⌘⇧K, Run current ⌘↵, Run all, View using encoding, Reload workspace, Reload current tab, Reconnect, Disconnect |
| Theme | Auto, Light, Dark, several named themes, more themes, import from git or files, theme settings |
| Navigate | Open anything, Jump…, New tab ⌘T, Close tab ⌘W, Show table data ⌃⌘[, Show table structure ⌃⌘], Next / previous pane ⌥⌘] / ⌥⌘[, Back, Forward, Next / previous tab ⌘] / ⌘[, Tab at index, Next / previous workspace ⇧⌘] / ⇧⌘[, Split pane right |
| Window | The standard items, and the connection list |
| Help | Changelog, SSH and script log, contact, report a bug |

Other shortcuts: Beautify ⌘I (editor), cancel queries ⌘., columns to show
⌥⌘F, jump to a column ⌘L, workspace overview ⇧⌘\, filter bar keys as listed
under 18.

## Data model guess

- **Connection**: id, name, engine, group, status colour, tag (environment),
  safe-mode level, host or socket, port, user, password storage choice,
  database, options, bootstrap SQL, TLS mode, negotiation, key, certificate,
  CA, SSH (on, server, port, user, password or key).
- **Group**: name, connections.
- **Backup schedule**: name, repeat rule, time, notify, auto start, source,
  destination, before and after scripts, timeout, status.
- **Workspace**: connection, database, schema, tabs, panel visibility.
- **Tab**: kind (table data, structure, SQL, function), preview flag, back and
  forward history, split.
- **Table filter**: enabled, column or raw SQL, operator, value, order.
- **Saved query**: name, SQL, connection.
- **History entry**: time, SQL, connection, database.
- **Chart**: style, x column, y columns; board placement.
- **Metrics board**: name, widgets (chart, query, refresh).
- **Theme**: name, light or dark, token colours, fonts per area.
- **Keymap**: command, shortcut.
- **AI provider**: name, key, host, path, model.
- **Settings**: general, table, editor, security (safe mode, passcode),
  storage folders, MCP server.
