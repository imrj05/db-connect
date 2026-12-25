# DB Connect GPUI

A native PostgreSQL, MySQL, MariaDB and SQLite client built with GPUI. Browse schemas and tables, filter rows, and run SQL with completion, history, and saved queries. Edits and SQL that writes are guarded by the connection's environment. Connection profiles support TLS and store saved passwords in the operating system's credential store.

[ROADMAP.md](ROADMAP.md) tracks what works today, phase by phase, and the decisions
behind it. [design.md](design.md) is the interface contract: layout, tokens, components,
grid states, and the gaps between that spec and the current code.

## Setup and run

Install a current stable Rust toolchain via [rustup](https://rustup.rs/) and the native build dependencies for your platform. GPUI's platform requirements are documented in the [GPUI repository](https://github.com/zed-industries/zed/tree/main/crates/gpui).

On macOS, install the full Xcode application; the standalone Xcode Command Line Tools are not sufficient for GPUI. Select Xcode's developer directory (adjust the path if Xcode is installed elsewhere):

```sh
sudo xcode-select --switch /Applications/Xcode.app/Contents/Developer
xcode-select --print-path
```

```sh
cargo run
```

If Cargo is not on your PATH, use `~/.cargo/bin/cargo run` instead. Check the project with `cargo fmt --check`, `cargo check`, and `cargo test`.

## Browse Redis

Choose **Browse Redis…** in Welcome. Enter a `redis://` URL, for example
`redis://localhost:6379/0`. The browser masks the URL and does
not save it. Use a trusted network: this connection does not use TLS.

**Scan** starts a pattern search (for example, `session:*`). **Scan more**
continues it, even if a batch had no matches. Select a key to see its
type, TTL when fetched, and value. Use **Next batch** for larger values
and **Refresh** to return to the first batch. Binary data appears as hex.

Access defaults to **Read only**. Choose an environment before connecting
to edit existing keys. Staging asks before each write. Production also
requires **Unlock writes**. Deletion always asks for confirmation.

Edit complete UTF-8 strings up to 16 KiB and existing text hash fields.
Binary values and partial strings remain view-only. Value edits preserve
the current expiry. **Set expiry** takes positive whole seconds; **Remove
expiry** makes the key persistent. Value edits and removing expiry require
Redis `EVAL` permission. String edits require Redis 6 or later (`KEEPTTL`).

## Browse MongoDB

Choose **Browse MongoDB…** in Welcome and paste a `mongodb://` URL. The
window masks the URL and does not save it. Select a database and
collection, then switch between **Grid** and **JSON**. Apply an Extended JSON
filter such as `{"status":"paid"}` or clear it to see all documents. Pages
show up to 50 documents in ascending `_id` order.

Access defaults to **Read only**. To edit, select the correct environment
before connecting. Local and Development save immediately. Staging asks
before each write. Production also requires **Unlock writes**. Deleting a
document always asks first. **Edit document** replaces the whole document
by its original `_id`, so it can overwrite concurrent edits. Leave the
canonical Extended JSON for `_id` unchanged. Escape cancels the edit.

## Opening a database

The Welcome window lists saved connections. Search or select a profile, then
double-click it or press Enter to open a separate workspace. Use **Create a
connection** (⌘N on macOS) to open the connection sheet, or **Edit** to change
the selected profile. **Test** checks the settings without opening a workspace.

To start from a connection URL, paste it into **From URL** at the top of the
sheet, or type it and press Enter: `postgresql://user:password@host:5432/db`
with `?sslmode=` (and `sslrootcert`, `sslcert`, `sslkey`) fills the fields it
names, then the URL field empties. A password in it goes to the Password field,
and from there only to the Keychain if you save it.

Each profile has an environment (Local, Development, Staging or Production),
which decides how writes are guarded, and may have a **Colour**. The colour
marks the profile's dot on Welcome and tints the toolbar's environment bar;
the environment's word is always shown beside it.

Welcome lists each profile with its name and `host : database`. Give profiles
a **Group** to list them under a heading of your own (groups come first, A to
Z); the rest are listed under their environment. The search box matches a
profile's name, host, database, user, environment or group.

### Over SSH

Turn on **Connect over SSH** in the connection sheet to reach a database that
only an SSH server can see. Give the SSH server, port (22 if left blank) and
user, then either a password or a **Private key** file (`~/` works) with its
passphrase, if it has one, in **SSH password**. Host and Port above are then
the database's address as the SSH server sees it, often `127.0.0.1` and 5432.
DB Connect signs in, listens on a free local port and carries the pool's
connections through the server; other databases opened with ⌘K go through
the same tunnel.

The SSH server's key is checked against `~/.ssh/known_hosts`. The first time,
a confirmation shows its fingerprint: **Trust and connect** records it and goes
on. A key that differs from the recorded one is refused. The SSH password or
passphrase is kept in the Keychain beside the database password when **Save
passwords** is on, never in `profiles.json`.

### Run on connect

**Run on connect** in the connection sheet holds SQL that runs on every new
session before it is used, such as `SET search_path TO app, public;`. Several
statements can be separated by `;`. It also runs for other databases opened
with ⌘K. If the server refuses it, connecting stops with the server's message.

Welcome stays open when a workspace opens. From a connected window, choose
**Open Connection** (⇧⌘K on macOS) to bring it back. Opening the same database
focuses its existing workspace. To apply a different TLS mode or environment to
that database, disconnect the existing workspace first.

To open another database on the same server, press ⌘K (Ctrl+K elsewhere),
click the database name at the bottom of the sidebar, or choose **Open
Database…** in the command palette. The list shows the databases you may
connect to (templates are left out); type to filter and press Enter. It opens
in its own window with the same user, password, TLS mode and environment, or
brings forward the window it's already open in. The password is reused from
the open connection, not read again from the Keychain.

**New…** beside **Open** in that list creates a database: type its name and
press Enter, and it opens in its own window. A local connection creates it at
once, staging and unlocked production ask first, and a locked production
window refuses.

⌘P (Ctrl+P elsewhere, or the toolbar's search button) opens Open Anything:
one list of tables, the server's other databases, saved queries, and the
commands that apply now with their shortcuts, each row with its own icon.
Type to rank them; Enter opens the best match.

⌘⇧K (Ctrl+Shift+K elsewhere, or **Open Connection…** in ⌘P) lists the saved
connections, grouped by environment with its colour. Choosing one opens it in
a window of its own with its saved password, or brings forward the window it
is already open in; the palette says if it can't connect.

## Layout

- `src/app.rs` — Welcome and workspace window setup.
- `src/ui/connections.rs` — the profile picker and connection sheet.
- `src/ui/workspace.rs` — one connected database's sidebar, tabs, and inspector.
- `src/ui/components/` — reusable primitives: `Panel`, `Button`, `EmptyState`, `ListRow`,
  `TextField`, `SearchField`, `Select`, `SegmentedControl`.
- `src/db/` — PostgreSQL access; SQLx futures run on the Tokio runtime in `src/db/runtime.rs`, never on the UI thread.
- `src/theme.rs` — color tokens; components never hardcode colors.

To inspect the component kit, run the development gallery:

```sh
DB_CONNECT_GALLERY=1 cargo run
```

## Icons

Icons come from [Heroicons](https://heroicons.com) through the `heroicons` crate
(v2.2.0), so icon names and variants are checked at compile time rather than at
runtime. `src/icons.rs` serves them to GPUI:

```rust
svg().path(IconKind::ChevronRight.path(IconTone::Sidebar))
```

Two GPUI 0.2.2 details shape that module. SVGs are resolved through `AssetSource`,
registered with `Application::with_assets`; and the renderer neither tints them nor
paints them unless the element has a `text_color`. Colour is therefore baked into
the SVG per surface tone (`IconTone::Canvas` / `IconTone::Sidebar`), and every icon
element still sets `text_color` so it is drawn.

## Development

Debug builds pre-fill new connection sheets with the local test database
(`localhost:5432`, database `db_connect_test`, user and password `db_connect`).
These settings can be overridden from the environment.
`DB_CONNECT_AUTOCONNECT` also opens a connected workspace on launch:

```sh
DB_CONNECT_AUTOCONNECT=1 DB_CONNECT_HOST=127.0.0.1 DB_CONNECT_PORT=55432 \
cargo run
```

`DB_CONNECT_OPEN_TABLE=schema.table` also opens that table in the new workspace,
which is the quickest way to look at the grid after a styling change:

```sh
DB_CONNECT_OPEN_TABLE=public.customers DB_CONNECT_AUTOCONNECT=1 cargo run
```

The variables are `DB_CONNECT_HOST`, `DB_CONNECT_PORT`, `DB_CONNECT_DATABASE`,
`DB_CONNECT_USER`, `DB_CONNECT_PASSWORD`, and `DB_CONNECT_AUTOCONNECT`. All of this is compiled out of release
builds: a shipped binary opens Welcome, never reads these variables, and does
not contain the test credentials.

Query history (`history.jsonl`), the open query tabs' drafts (`drafts.json`), saved
queries (`saved_queries.json`), and the window, panels and open tabs
(`workspace.json`) are written to the app's data folder (`~/Library/Application Support/DB Connect` on
macOS). Workspaces share those files in one app process; use a different data
folder for each concurrently running process. Set `DB_CONNECT_DATA_DIR` to keep
a debug run's files somewhere else:

```sh
DB_CONNECT_DATA_DIR=/tmp/db-connect cargo run
```

Saved connection profiles are kept in `profiles.json` in the same folder, without
passwords. A password you ask to keep goes to the operating system's credential
store (Keychain on macOS). Because each rebuild is a new binary, macOS may ask a
debug build for Keychain access once; choose Always Allow, or keep a debug run off
the Keychain entirely:

```sh
DB_CONNECT_SECRETS=memory cargo run
```

## Table browsing

In the sidebar, a schema lists its tables, views and materialized views, each
with its own icon, then its functions. The chevron beside a table shows its
columns and their types, with a key on the primary key. A single click shows a
table in one preview tab, its title in italics, which the next single click
replaces; double-click it (in the tree or on the tab), or edit a row, to keep it.
The pop-up beside the database name in the sidebar footer limits the tree to
one schema, or shows All Schemas; the choice is kept for each connection and
database. The **+** beside it opens **New table**: a name, a schema, and one row
per column (name, type, Not null, Key, default), with the `CREATE TABLE` they
make shown below as you type. **Create table…** asks you to confirm that exact
statement, the same way a Structure change does; the tree refreshes and the new
table opens. Types and defaults are SQL as typed (`text`, `numeric(12,2)`,
`now()`), so a type only MySQL has is refused by the server, and the dialog says
why with the definition still in front of you.

Each sidebar tab has its own search field. On Items it lists only the tables,
views and functions whose names match, with their groups open; on Queries it
matches a saved query's name or SQL; on History, the SQL. Every word typed
must match, ignoring case. History is grouped by day (Today, Yesterday, then
the date), and each run shows the local time it ran and its SQL in colour.

A cell in a one-column foreign key shows a →. Click it to open the table it
refers to, in a tab of its own, filtered to that row (`id = 4`); the filter
shows in the bar, where it can be changed or removed.

⌘L (Ctrl+L elsewhere, or **Jump to Column…** in ⌘P) lists the front grid's
columns with their types; type to filter, and Enter selects that column in
the current row and scrolls it into view.

⌘F, or the footer's **Filters**, opens a filter row: an on/off box, a column,
an operator, a value, and − / +. ⌘I adds a row after the one you're typing
in, ⌘B turns it off or on, and Enter or ⌘↵ applies them; enabled rows must
all match. Pick **raw SQL** as the operator to write the condition yourself
(`total > 2 * discount or note is null`): it's used as written, in brackets.
Table reads are read-only, so a raw condition can't change data.

⌥⌘F (Ctrl+Alt+F elsewhere), the footer's **Columns** button, or **Show or
Hide Columns…** in ⌘P lists the table's columns as a checklist with **Show
all** and **Hide all**. Unticked columns are not read from the server, though
filters and sorting can still use them; primary-key columns always stay. The
choice is kept per table and comes back next time.

Select a table column header to sort it on the server; select it again to
reverse the order. Filters and sorting return to page 1. Tables with a primary
key that covers all their rows have **Prev** and **Next** controls for 1,000-row
pages. Views and tables without such a key show at most the first 1,000 rows.
Pages reflect the current database, so edits from another session can shift
rows between pages. SQL editor results still stop at 1,000 rows.

The footer switches a table tab between **Data**, **Structure** (columns, with
types, defaults, keys, checks and comments), **Index** (its indexes) and **DDL**
(the table's CREATE script, with Copy). **Triggers** and **Checks** open as
panels under Structure and Index. These views are read-only and read the
catalog again each time they come to the front; Data keeps its pending edits.
In Structure, click a column to change its name, type, nullability, default or
comment, or use **+ Column** to add one; **Commit…** shows the `ALTER TABLE`
statements and runs them in one transaction once you confirm. In Index,
**+ Index** adds an index on the columns you name, and **Drop Index…** drops the
one you clicked, again after showing the statement.

## Exporting

Press ⇧⌘E (Ctrl+Shift+E elsewhere), use the export button in the toolbar, or
choose **Export…** in the command palette. On the left, pick what to export:

- **Current view**: the table in front with its filters and sort (every matching
  row, not just the page on screen), or all rows fetched by a query up to its
  selected limit. By default, export uses the fetched rows without rerunning SQL.
  For a truncated single `SELECT`, choose **Re-run and export all rows** to
  stream a fresh read-only result without the editor's row cap. This runs the
  original query, not later edits. Data may have changed, and any SQL `LIMIT`
  still applies. Batches, writes and statements with ambiguous separators
  are limited to the fetched rows.
- **Tables**: tick schemas and tables. A schema's box shows whether all, some,
  or none of its tables are ticked.

On the right, pick CSV, JSON, SQL (`INSERT` statements) or XLSX, and its options,
then **Export…** and choose where. Several tables as CSV go into a folder, one
file each; the other formats write one file. Rows stream from the server inside
a read-only transaction with no time limit, so tables of any size export; Cancel
(or Esc) stops it and removes the partial file. JSON and XLSX keep numbers,
booleans and JSON columns typed. In CSV, NULL is an empty field and empty text
is `""`. XLSX sheets hold at most 1,048,575 rows; the rest are counted and
reported.

SQL exports default to INSERTs. For tables, select **Include CREATE TABLE**
to write the definition before the rows, including for empty tables. Query
results are always INSERT-only. Check foreign-key dependencies and table order
before restoring. MySQL and MariaDB use the destination's current database,
include the server's `SHOW CREATE TABLE` definition without triggers, and
recompute generated columns. Non-NULL spatial values aren't supported in
MySQL or MariaDB SQL exports.

**Redact credential columns** is off by default. When enabled, it replaces
matching columns with NULL (blank cells in XLSX and the chosen NULL format
in CSV) and reports how many columns matched. Matching uses output names,
including query aliases, ignoring case and separators. It looks for
`password`, `passwd`, `secret`, `token`, `api_key`, `private_key`, `access_key`,
`credential`, `session_id`, `authorization`, or the exact name `pwd`.
SQL definitions are omitted because defaults and comments may contain
secrets. NULLs may prevent restoring into a NOT NULL column.

Review the file before sharing. This is not anonymization: names and headers
remain visible, unrelated columns can match, and secrets in other columns,
free text or nested JSON can be missed. The database and grid are unchanged.

The arrow keys move the selected cell, and the grid scrolls sideways as well as
up and down to keep it in view.

In a table with a primary key, press Enter or double-click a cell to edit it.
Enter or Tab keeps the new value (Tab moves to the next column, ↑ and ↓ to the
next row), and Esc puts the old one back. Edited cells turn amber with a mark in
the corner, and their rows get a dot. A bar above the footer counts the
changes. ⌘I or **+ Row** adds a row, green until it is committed; cells you
leave empty take the column's default. Delete (or Backspace) marks the selected
rows for deletion, struck through on red; Delete again takes the mark off.
⌥⌫ sets the selected cell to NULL and ⌥⇧⌫ to its column's default (Alt+Backspace
and Alt+Shift+Backspace elsewhere), for each selected row when there are several.
The inspector's fields can be edited too: click a value, type, and press Enter;
it becomes the same pending edit as the cell's.
**Review** shows the exact SQL a commit
runs, with **Copy**; **Commit** (⌘S) writes them all in one transaction and
reads the page again, and **Discard** (⌘⇧⌫, Ctrl+Shift+Backspace elsewhere) drops them. If any
statement fails, nothing is written, the edits stay, and the bar says why. On a
staging connection, or an unlocked production window, Commit first shows every
statement it will run; a locked production window can't commit. While edits are
pending, sorting, filtering and paging wait until you commit or discard.

Closing a tab, closing its window or disconnecting asks before discarding
pending changes. **Cancel** keeps the edits. Closing a clean tab does not
affect edits on other tabs. While a commit runs, the affected table cannot
be edited or closed. After a successful commit, editing resumes once fresh
rows load.

**Quitting** (**DB Connect > Quit**, or ⌘Q) checks every open workspace before
closing. If any table has pending changes, it asks once: **Cancel** keeps every
edit, and **Discard and quit** drops them all. If a commit is still running,
quitting waits until it finishes.

Query results, views and tables without a primary key are read-only, and
Enter there says why.

Press ⌘Y (Ctrl+Y elsewhere) to open the cell viewer, or double-click a cell in
read-only results: the whole value under the cell, JSON pretty-printed, with
**Copy**. The arrow keys move it from cell to cell; ⌘Y again or Esc closes it.
Very long values show their first 20,000 characters; Copy still takes all of it.

Press Space (or ⌘-click a cell) to select its row; press it again to unselect.
⌘⇧C (Ctrl+Shift+C elsewhere, or "Copy Rows as CSV" in the command palette)
copies the selected rows as CSV with a header line, or the current row if none
are selected. With rows selected, ⌘C copies them tab-separated, ready to paste
into a spreadsheet; otherwise it copies one cell. Esc clears the selection.
With two or more rows selected, the inspector describes them together: a value
they share is shown, and a field where they differ says "Multiple values" and
how many there are.

Drag a column header's right edge to resize the column, or double-click the
edge to fit it to its values. From the keyboard, ⌥⌘← and ⌥⌘→ narrow and widen
the selected cell's column (or the focused header's), and ⌥⌘0 fits it. A
resized column keeps its width through sorting, filtering, paging, and rerunning
a query. A table's column widths are also saved in `workspace.json` and come back
the next time you open that table, even after a relaunch. SQL result widths last
until the tab closes.

## Settings

**DB Connect > Settings…** (⌘,) opens the Settings window: panes in a sidebar
(General, Table, Editor, Fonts & Themes, Security, Keymap) and a search field
that narrows them to the settings whose names match. A change is saved at
once to `settings.json` in the data folder and applies to every window. A
settings file that can't be read is kept as `settings.json.bad`, and the
defaults are used.

**General**: **Query timeout** (30 seconds by default) is how long a table
read or a statement in the editor may run before the server stops it; a change
applies to the next statement in every window. **Keep connections alive**
runs `select 1` every minute in each open window so the server and firewalls
don't drop an idle connection.

**Table**: **Striped rows** tints every other row in table and query
results. **Row numbers** numbers the rows in the grid's left margin, counting
on from the page (page 2 starts at 1,001). Below the grid the footer says how
many rows the table has: an exact count, or the planner's estimate ("of about
2,000,000") for tables over **Estimate counts above** (100,000 rows by
default), where counting every row would be slow.

**Editor**: **Uppercase keywords** turns `select`, `from` and the other SQL
keywords uppercase as each word ends; names, strings and comments stay as
typed. **Close brackets and quotes** (on by default) adds the closer for
`(`, `[`, `'` and `"`, wraps a selection in them, and steps over a closer you
type. **Indent with tabs** makes Tab insert a tab instead of spaces, and
**Tab width** (2) is both the number of spaces and how wide a tab is drawn.

**Fonts & Themes**: **Appearance** is Auto (follow the system as it
changes), Light or Dark, and applies to every window at once.
The editor's font, size and line height, and the grid's font and size, can
be changed too; a preview shows each choice before you use it. Columns
already fitted keep their width when the grid's size changes.

**Security**: **Warn before changing every row** (on by default) asks before
an `UPDATE` or `DELETE` without a `WHERE` runs, on any database, local ones
included. The dialog names the table, and nothing runs until you confirm.

**Record query history** (also under **Security**, on by default) saves each
run's SQL and outcome in plain text. Turn it off to stop adding runs to History
in every window. Existing entries stay available until you clear them. Drafts
and saved queries are stored separately and are unaffected.

**Keymap**: click a command's shortcut and press a new one, with ⌘, ⌃ or ⌥.
A shortcut another command or the app already uses is refused, and the
pane says which. **Reset** puts the default back. Changes apply at once and
are kept in `settings.json`.

## MySQL and MariaDB

Choose **MySQL** or **MariaDB** at the top of the connection sheet, or paste
a `mysql://user:password@host:3306/database` URL into **From URL**. TLS
(`ssl-mode` in a URL), client certificates and SSH tunnels work as for
PostgreSQL. The connection's database is the one listed under Items; ⌘K
opens another database on the same server. Browsing, the SQL editor, row
edits, the DDL tab (`SHOW CREATE TABLE`) and the Process List work as for
PostgreSQL. A read-only run makes the session read-only, so MySQL refuses
writes itself; `SET GLOBAL` and `SET PERSIST` count as writes too.

In **Structure**, add a column or select one to change or drop it. In
**Index**, create a regular or unique BTREE index, or drop a non-primary
index. Review the SQL before committing: each change runs as one statement
and cannot be rolled back. The editor refuses changes it cannot safely
reproduce, including generated columns and `ON UPDATE` clauses. Use the
SQL editor for those definitions.

The live MySQL tests need a disposable server seeded with
[tests/mysql_seed.sql](tests/mysql_seed.sql):

```sh
MYSQL_HOST=127.0.0.1 MYSQL_PORT=3306 cargo test --test mysql -- --ignored
# For a separately seeded MariaDB server:
MYSQL_ENGINE=mariadb MYSQL_PORT=3307 cargo test --test mysql -- --ignored
```

## SQLite files

Choose **SQLite** at the top of the connection sheet and pick the file with
**Choose…**, or type its path (`~/` works). The file must exist: DB Connect
never creates one. Its tables and views are listed under `main`, and they
page, sort, filter and count as PostgreSQL tables do. Rows are edited in
the grid as on PostgreSQL; a table without a primary key is edited by its
`rowid`, shown as the first column. SQL runs in the editor under the same
write guard: a read-only run uses `PRAGMA query_only`, so SQLite refuses
writes itself.

In **Structure**, add, rename or drop columns, or change a type, default or
nullability. Review the SQL before committing. Changes that require copying
the table run in one transaction and can take time and extra disk space.
SQLite may convert existing values to the new type. The editor refuses
rebuilds of primary keys, tables with generated columns, `STRICT` or
`WITHOUT ROWID` tables, and definitions it cannot preserve safely.

In **Index**, create ordinary or unique indexes on one or more columns, or
drop a standalone index. Constraint-backed indexes are protected. Changes
that break foreign keys roll back.

## PostgreSQL connections and queries

Choose a **TLS** mode per profile. Use **Verify full** for remote servers: it
requires encryption and verifies the certificate chain against trusted roots and
the hostname against the Host field. **Require** encrypts without verifying the
server's identity. **Prefer** also skips identity verification and can fall back
to plaintext. **Disable** uses plaintext and is the default for new and older profiles.

With any mode but Disable, the sheet also takes PEM files (`~/` works): a **CA
certificate** that signed the server's certificate, for servers your system
doesn't already trust, and a **Client certificate** with its **Client key** for
servers that sign in by certificate. A certificate needs its key.

Use a dedicated database role with only the grants you need. Table reads run in
read-only transactions, and every statement has a server timeout (30 seconds
unless Settings says otherwise).

In a query tab, ⌘↵ (Ctrl+Enter) runs the statement under the caret, or the
selection, and ⇧⌘↵ runs them all. The Run button does the first; the chevron
beside it opens a menu with both. A `;` inside a string, a quoted name, a
dollar-quoted body or a comment doesn't end a statement.

The query tab's footer switches the results between **Data**, the rows of the
last statement that returned any, and **Message**: a line per statement with
its row count (or rows changed), its time, and the server's error on the one
that failed. Statements after a failure, or after a write you declined, show
as "Not run". **Chart** plots every row read: pick the x column and one or
more y columns (columns that hold numbers), and Line or Bar. Values that
aren't numbers leave a gap, and the chart says how many it skipped.

**Limit** in the run bar's status line sets how many rows of a result are
read: no limit, 100, 1,000 (the default) or 10,000. Your SQL is sent as
written, so a statement with its own `LIMIT` returns what it asks for. The
choice applies to every query tab and is kept between launches.

A result of more than 300 rows shows a page at a time: the footer says which
rows are on screen ("Rows 301–600 of 1,500") and has **Prev** and **Next**.
Exporting a query's results takes every row read, not just the page. The
footer's search button (the magnifying glass) finds text in every row read,
ignoring case: matching cells are tinted, "2 of 3" counts them, and Enter or
› selects the next one, turning to its page (‹ goes back). Escape closes it.

⌘I (Ctrl+I), or **Beautify SQL** in ⌘P, lays out the selection, or the whole
editor, one clause per line: a SELECT list one item per line, `AND` and `OR`
indented under `WHERE`, subqueries indented, and a blank line between
statements. Keywords become upper case; names, strings and comments stay as
written. ⌘Z undoes it in one step.

**Show Process List** in ⌘P lists the server's other client sessions: user,
database, application, client, state, how long the current query has run,
what it waits on, and its SQL. Select one and press **Kill…**: after you
confirm, `pg_terminate_backend` rolls back its transaction and disconnects
it. **Refresh** (⌘R) reads the list again.

If the server restarts or drops the connection, **Reconnect** in ⌘P gets the
window working again without closing any tab: it checks the server answers,
then reads the tree, completion and the tab in front again. The toolbar says
how it went. ⌘R (**Reload**) reads the table tab in front again, keeping its
filters and sort; it waits while edits are pending.

SQL in the editor runs one statement at a time, each in its own transaction.
What happens to a statement that writes depends on the profile's environment:

- **Local** and **Development**: it runs and commits.
- **Staging**: the run starts read-only. If PostgreSQL refuses a statement as a
  write, the editor stops there and a confirmation lists every statement left to
  run; **Run on *database*** runs them with writes, and **Cancel** (or Esc)
  writes nothing. Nothing in the dialog is focused when it opens, so a stray
  Enter can't confirm; Tab reaches the buttons.

Clearing the query history, deleting a saved query, and deleting a connection
ask in the same dialog first.
- **Production**: the window opens read-only (`READ-ONLY` in the environment bar),
  and a statement that writes is refused. The lock in the toolbar (or "Unlock
  Writes in This Window" in the command palette) unlocks writes for that window
  until it closes; each write then asks first, as on staging.

The app never decides from keywords whether SQL writes: PostgreSQL does, by
refusing it in a read-only transaction. A connection with no saved profile counts
as Local.
In the editor, the run button turns into **Cancel** while a run is going; it (or
⌘. on macOS, Ctrl+. elsewhere) stops the run. ⌘. also stops a table tab that is
still loading rows; the rows already shown stay, with **Retry**.
Cancellation needs an additional connection as the same role and permission to
signal that role's own backend. If the server rejects that connection or the
app cannot confirm cancellation, it reports that rather than claiming success.

## Database tests

[CI](.github/workflows/ci.yml) builds and tests on macOS and runs the PostgreSQL
suites against disposable PostgreSQL 16 servers. Live tests are ignored by
default. Never point them at a database that holds data you care about.

To run the SCRAM suite in Docker:

```sh
docker run -d --rm --name db-connect-test \
  -e POSTGRES_PASSWORD=db_connect -e POSTGRES_USER=db_connect -e POSTGRES_DB=db_connect_test \
  -p 127.0.0.1:55432:5432 postgres:16-alpine

DB_HOST=127.0.0.1 DB_PORT=55432 DB_NAME=db_connect_test \
DB_USER=db_connect DB_PASSWORD=db_connect \
cargo test --test postgres -- --ignored --skip connects_without_a_password

DB_HOST=127.0.0.1 DB_PORT=55432 DB_NAME=db_connect_test \
DB_USER=db_connect DB_PASSWORD=db_connect \
cargo test --lib two_live_workspaces_keep_their_drafts_separate -- --ignored

docker stop db-connect-test
```

`rejects_a_wrong_password` needs a server that actually checks passwords. A server
whose `pg_hba.conf` trusts `127.0.0.1` (the Homebrew default) accepts any password, so
that test fails there by design: it asserts what the server does, not what the client
sends.

For the passwordless case, start a separate disposable instance with
`POSTGRES_HOST_AUTH_METHOD=trust` and run
`cargo test --test postgres -- --ignored --exact connects_without_a_password`
with that instance's connection settings. See [`tests/postgres_tls.rs`](tests/postgres_tls.rs)
for the TLS fixtures.
