# DB Connect GPUI — implementation roadmap

Progress tracker for the GPUI rewrite. It answers one question: **what actually
works today**, and what is next.

- `[x]` done and verified
- `[ ]` not started, or not yet verified

Update this file in the same change that lands a feature: tick the box, add a line
to [Progress log](#progress-log), and move anything newly blocked into
[Known gaps](#known-gaps-and-risks).

## Where things stand — 2026-12-04

The repository is a **native shell with a working connection form**. It opens a
window with a sidebar, renders the component kit, and connects to PostgreSQL from
the UI. It cannot yet browse schemas or run queries.

The window and both connection outcomes were observed on macOS on 2026-12-03 against
a disposable PostgreSQL 16. Items marked `[x]` are implemented and pass the build,
the tests, and — where they are user-visible — that inspection.

| Area | State |
|---|---|
| Window, sidebar, connection form | rendered and inspected on macOS (1100×720, before the 2026-12-04 resize to 1200×750) |
| Theme tokens and component kit | in use by the shell and the dev gallery |
| PostgreSQL connect / close / timeout | implemented, tested at the library level |
| Connection form (connect / disconnect / errors) | observed against PostgreSQL 16 |
| Explorer (schemas, tables, views) | reads and renders them; expand click not exercised |
| Table data grid | read-only, first 1,000 rows, observed against PostgreSQL 16 by tests; UI not yet inspected |
| SQL queries | editor with completion, run current / all, read-only per statement, history, drafts and saved queries kept on disk |
| CI | not started |

Verification today: `cargo fmt --check` clean, `cargo check --all-targets` clean,
`cargo test` 199 passed (198 unit + 1 offline integration), 9 ignored integration tests
that need a database. Against `postgres:16-alpine`,
the connect, wrong-password, and schema-metadata tests pass; the passwordless test
needs a `trust` server and fails on a `scram` one by design.

## Phase 0 — Foundation

**Goal:** a reproducible native GPUI project.

- [x] Create a separate repository.
- [x] Initialize Cargo and a basic GPUI window.
- [x] Add a sidebar and workspace placeholder.
- [x] Copy branding assets.
- [x] Extract design tokens into `src/theme.rs`.
- [x] Build the component kit (`Panel`, `Button`, `EmptyState`, `ListRow`, `TextField`) and the `DB_CONNECT_GALLERY=1` dev screen.
- [x] Split `src/lib.rs` from `src/main.rs` so `tests/` can import the crate.
- [x] Debug-only env autoconnect (`DB_CONNECT_AUTOCONNECT=1`) so connected screens
  can be verified without typing; compiled out of release builds.
- [x] Run and visually inspect the app (2026-12-03).
- [x] Establish a first commit.
- [ ] Add CI for formatting, build, and tests.

**Acceptance:** a developer can follow the README and open the app on the supported
development platform. *Met on macOS: the app was built and run from the README steps.*

## Phase 1 — PostgreSQL connection

**Goal:** connect to a disposable local PostgreSQL database.

- [x] Add SQLx and the async runtime.
- [x] Bridge SQLx onto a Tokio runtime that the UI thread never blocks on (`src/db/runtime.rs`).
- [x] Validate connection settings before touching the network.
- [x] Redact passwords from `Debug` output and error messages.
- [x] Map PostgreSQL authentication failures (`28P01`, `28000`) to a distinct error.
- [x] Add a connect timeout (5 s, library level).
- [x] Connect and disconnect in the library (`Connection::connect` / `close`).
- [x] Build the connection form: host, port, database, user, password (masked).
- [x] Connect without a password, for servers that authenticate some other way.
- [x] Connect and disconnect from the UI.
- [x] Show connection, authentication, timeout, and validation errors in the UI.
- [x] Keep the UI responsive while connecting (`db::run` runs the work off the UI thread).
- [x] Expose a statement entry point (`Connection::execute`) for Phase 2 and 3.

**Acceptance:** a successful connection and an invalid-password failure are both
visible and tested. *Met on 2026-12-03: correct settings showed a green "Connected"
with a Disconnect action, a wrong password showed "PostgreSQL rejected these
credentials: password authentication failed for user \"db_connect\"", and the
connect, wrong-password, and no-password integration tests pass against disposable
PostgreSQL 16 servers. The form was driven by a temporary env-gated prefill and
auto-connect harness (since removed); the click path was hit only incidentally, when
clicks landed on the Connect button during capture.*

**Next step:** the [connection form](#next-step--connection-form) covers the UI half
of this phase.

### Next step — connection form

The first user-visible database feature: a form in `src/ui` that drives the existing
`db::Connection::connect` / `close` API. Nothing new is needed in `src/db`.

- [x] `src/ui/connections.rs` — a `ConnectionForm` entity holding the draft
  `ConnectionConfig`, one `Entity<TextField>` per field, and a status of
  `Idle | Connecting | Connected | Error(String)`.
- [x] Parse the port field into `u16`, reporting a bad value through
  `ConfigError::InvalidPort` instead of panicking.
- [x] Mask the password field (`TextField` gains a `.masked()` mode).
- [x] Connect: `cx.spawn` → `db::run(Connection::connect(config, TIMEOUT))` → update
  status and `cx.notify()`, never blocking the UI thread.
- [x] Hold the returned `Connection` in the form and call `close()` on disconnect and
  on form drop; show Connect/Disconnect according to the status.
- [x] Render the status and errors from `DbError`'s `Display` text, and disable the
  action while `Connecting`.
- [x] Render the form from `src/ui/workspace.rs` in place of the placeholder.
- [x] Test the mapping from form input to `ConnectionConfig` (including a
  non-numeric port) without a server.

**Acceptance:** with a disposable database, correct settings reach `Connected` and
Disconnect returns to `Idle`; a wrong password shows *"PostgreSQL rejected these
credentials"*; an unreachable host shows *"Could not reach the server"*; the window
stays responsive throughout. *Observed: `Connected` and the authentication failure.
Not yet observed: Disconnect returning to `Idle`, and the unreachable-host message.*

**Out of scope:** saved profiles, credential storage, TLS, and SSH.

## Phase 2 — Schema explorer

**Goal:** navigate real database structure.

- [x] Read schemas from the database (`Connection::schemas`).
- [x] Read tables and views from the database (`Connection::tables`).
- [x] List schemas in the explorer UI.
- [x] List tables and views in the explorer UI, marking views.
- [x] Expand and collapse a schema in the explorer UI.
- [x] Open a table in a tab (no rows yet: the grid is Phase 3).
- [ ] Show loading, empty, and error states — implemented, none observed yet.

**Acceptance:** explorer data matches the test database and updates correctly after
reconnecting. *Partly met: a disposable server's `public` schema, `widgets` table, and
`widget_view` view rendered correctly, including the expanded state. Not observed: the
expand/collapse click (the OS blocks synthetic input for this process, so the state
was driven programmatically instead), loading/empty/error states, and reconnect
behaviour.*

## Phase 3 — Read-only queries and results

**Goal:** complete the main database-client workflow.

- [x] Read column metadata for completion (`Connection::columns`, types and primary keys).
- [x] SQL completion engine (`src/sql/completion.rs`): scope from the statement, alias
  resolution, `*` for qualified tables, keywords, functions, ranking, string/comment
  suppression.
- [x] SQL editor view: multiline input, gutter, syntax colours, caret readout.
- [x] Completion popup wired to the engine, keyboard driven.
- [x] Load the catalog when a connection opens (one query, up to 100,000 columns).
- [x] Add SQL input (⌘T opens a query tab).
- [x] Run a query read-only: each statement alone in a `READ ONLY` transaction,
  rolled back. *A restricted role is still the stronger guarantee for production.*
- [x] Render column names and results (table browsing; SQL results reuse the grid).
- [x] Handle empty results and distinguish NULL from an empty string.
- [x] Limit results and display the limit (1,000 rows; "First 1,000 rows" in the footer).
- [ ] Support timeout and cancellation. *Timeout done for table reads (30s
  `statement_timeout`); no cancel control yet.*
- [x] Prevent stale results from appearing in the wrong tab (each tab owns its grid;
  closing a tab drops its read).

**Acceptance:** read queries work; a write attempt is rejected by the database, not
by keyword matching; query errors stay visible and do not crash the app.

## Phase 4 — Daily-use features

- [ ] Save connection profiles securely (OS credential store).
- [x] Add multiple tabs.
- [x] Add a command palette and keyboard shortcuts.
- [x] Add SQL highlighting and autocomplete.
- [x] Save query history and drafts.
- [x] Restore the workspace safely.

## Phase 5 — Additional engines and advanced features

- [ ] Add MySQL.
- [ ] Add SQLite.
- [ ] Design MongoDB and Redis experiences.
- [ ] Add SSH with host-key verification.
- [ ] Add editing, import/export, schema diff, and ER diagrams as needed.
- [ ] Add packaging, updates, and licensing if required.

## Cross-cutting tracks

### Security

- [x] Passwords never appear in logs, errors, or debug output.
- [ ] TLS support compiled in and made explicit per connection.
- [ ] Secrets held in the OS credential store.
- [ ] Read-only enforcement by database role, tested with write attempts.
- [ ] Secret redaction covers crash reports and exports.

### Testing

| Layer | Today |
|---|---|
| Unit | 198 tests: no completion after a number, palette fuzzy matching (order, case, word starts, byte offsets, whole names first) and grouping (empty query, schema-qualified tables, per-group caps, best match highlighted), window placement (back where it was, unplugged display, the display holding most of it, too big, hanging off an edge), workspace state (reopen, removal, unreadable file, defaults), sidebar tab keys, saved queries (reopen, unique ids after removal, per-database lists by name, update / rename / remove, suggested names), saved-list rows, schema-qualified table completion (off the search path, no search path, `schema.` lists its tables, quoted schemas), query drafts (reopen, per database, blank tabs, removal, unreadable file, no rewrite when unchanged), replace-by-rename writes, query history file (reopen order, damaged lines, the 500-run limit, clear, failures), history row wording and ages, recorded SQL, completion word start, quoting on insert, statement span for completion, SQL lexer (strings, quoted names, dollar quotes, nested comments) and statement splitting, statement under the caret, editor line movement and indentation, what Run sends, query outcome wording, query error wording, tab kinds, navigation history (back, forward, dropped forward entries, repeat visits, limit), filter `where` clauses (typed casts, literal `like` escaping, NULL checks, unknown columns), default filter operators, inspector field search and value display, grid column widths, cell movement, value display, footer wording, identifier quoting and the select statement, open-tab rules (reuse, close order), shell icon assets, text move/insert/delete for drag-and-drop, edit-menu enabling and keyboard order, settings validation, password redaction, error text, text editing (caret, selection, word movement, undo/redo grouping, graphemes, IME composition, UTF-16, masking, paste), form-to-config mapping, auth-failure wording, icon assets, SQL completion |
| Integration | 7 tests: offline validation, connect, wrong password, no password, schema metadata, completion from live metadata, table rows (text values, NULL vs empty, quoted names, truncation), filters (numeric and date comparison, literal `%`/`_`, NULL checks, `and`, bad input), typed SQL (text values, empty results keep columns, writes refused even after `commit` or `set transaction read write`, statement numbers in errors), the completion catalog (one query, views, primary keys, quoted names) — rows, filter, query, and catalog tests ran against Homebrew PostgreSQL 16 on 2026-12-04; that server trusts loopback, so `rejects_a_wrong_password` fails there by design |
| GPUI interaction | none |
| Manual platform checks | app run and form inspected on macOS; both connection outcomes seen (2026-12-03); saved queries driven end to end on macOS (save, edited dot, reopen, rename, delete, draft restore) with a scratch data folder (2026-12-04); workspace restore driven across a quit and a disconnect (2026-12-04) |

- [x] Run the ignored integration tests against a disposable database (2026-12-03),
  including a `trust` server for the passwordless case.
- [ ] Add read-only enforcement, timeout, cancellation, and disconnect-during-query tests (Phase 3).

### Design

- [x] Document the interface contract in [design.md](design.md): layout, colour, type,
  spacing, components, grid states, overlays, keyboard, accessibility, motion.
- [x] Add the tokens named in design.md §14 (`env_*`, `selection`, `surface_muted`,
  `border_subtle`, cell states), switch `accent` to blue, and move the shell to the
  light-first chrome.
- [x] Build the shell from design.md (toolbar, environment pill, navigation bar,
  sidebar and grid footers, tab strip, inspector).
- [ ] Welcome window and connection sheet (design.md §3); needs saved profiles.
- [x] Inspector: the selected row's fields in full, with field search.
- [x] Back / forward history in the navigation bar.
- [ ] Resizable sidebar and inspector.
- [x] Build the read-only data grid to design.md §8 (no editing, filters, paging,
  sorting, or column resizing yet).

### Platform and packaging

- [x] macOS development setup documented.
- [ ] Build on Windows.
- [ ] Build on Linux.
- [ ] Integrate branding assets into platform bundles.

## Decisions

| Decision | Status | Note |
|---|---|---|
| PostgreSQL before other engines | decided | MySQL next, after the core flow works |
| Build UI directly on GPUI | decided | revisit if text input or large grids prove insufficient |
| `sqlx` 0.8.6 on a dedicated Tokio runtime | decided | 0.9.1 requires exactly rustc 1.94.0 and is very new |
| No TLS in Phase 1 | decided | `ssl_mode(Prefer)`; servers requiring TLS fail loudly. Add `tls-rustls` with the connection form |
| Credentials in memory only for now | decided | profiles and keychain belong to Phase 4 |
| Env autoconnect for verification | decided | debug builds only (`cfg(debug_assertions)`), documented in the README |
| Icons: Heroicons via the `heroicons` crate | decided | type-checked names/variants; colour baked into the SVG per tone because GPUI 0.2.2 does not tint |
| Read-only first usable release | proposed | aligns with the safety model |
| macOS first only | proposed | do not promise parity until each platform builds |
| Import data from the Tauri app | open | needs a migration design before replacing the old app |
| Visual fidelity to the existing app | open | principles carried over; exact look undecided |

## Known gaps and risks

- **Only local, over-privileged servers have been exercised.** A Docker container
  with `scram` (authentication enforced) and a Homebrew PostgreSQL 16 whose
  `pg_hba.conf` trusts loopback (any password accepted). The connecting role is a
  superuser in both, so no read-only role, remote host, TLS, or IPv6-only host has
  been tried.
- **One window size has been inspected.** 1100×720 on one display; the new 1200×750
  default and 960×600 minimum, resizing, other displays, and high-DPI scaling are
  unchecked.
- **No TLS.** Remote servers that require TLS cannot be used.
- **The grid reads the first 1,000 rows only.** No paging or sorting yet,
  Arrow keys scroll rows into view but not columns. The inspector shows one row; it
  does not compare several selected rows (the grid selects one cell at a time).
- **Toolbar window drag is unverified.** On macOS the toolbar replaces the title bar
  (transparent title bar, traffic lights inside the toolbar). GPUI 0.2.2 has no
  window-drag call on macOS, so dragging relies on AppKit's own title bar strip.
- **The environment bar has no environment.** Connections carry none until saved
  profiles exist, so the bar is neutral and never says local, staging, or production.
- **`TextField` drag-and-drop is between fields only.** Text cannot be dragged in from
  or out to other apps: GPUI 0.2.2 exposes external drops for file paths only.
- **Query history, drafts, saved queries and open tabs are plain text on disk.**
  Open query tabs' text is kept in `drafts.json`, saved queries in
  `saved_queries.json`, table and query tab names in `workspace.json`, and
  every run's SQL in
  `history.jsonl` in the app's data folder (`~/Library/Application Support/DB
  Connect` on macOS), unencrypted, like TablePlus. Literals typed into a query
  (an email, a token in a `where`) are kept with it. Passwords never are. There is
  a Clear button but no setting to turn recording off yet.
- **Credential model unproven.** The old app's storage and SSH code must not be
  copied without review.

## How to verify

```sh
~/.cargo/bin/cargo fmt --check
~/.cargo/bin/cargo check --all-targets
~/.cargo/bin/cargo test

# library-level PostgreSQL tests against a throwaway database
DB_HOST=127.0.0.1 DB_PORT=5432 DB_NAME=db_connect_test \
DB_USER=db_connect DB_PASSWORD=db_connect \
~/.cargo/bin/cargo test --test postgres -- --ignored
```

## Progress log

- **2026-12-04** — Fix: typing a number in the SQL editor (`limit 25`, `1.5`) opened
  the completion list with every function and keyword, because a number left the
  word being completed empty. Nothing is offered right after a number or its
  decimal point now; names with digits (`t2`) still complete. 1 unit test; checked
  in the app.

- **2026-12-04** — Command palette. ⌘P, or the magnifying glass in the toolbar,
  opens "Open anything": one field over the connected database's tables, its saved
  queries, and the actions that make sense right now (run and save only in a query
  tab, filters only on a table, back / forward only with history, Disconnect only
  when connected). Typing matches fuzzily — letters in order, word starts and runs
  first, a whole name first of all; `sales ord` finds `sales.orders` — with matched
  letters in bold. Results are grouped tables, saved queries, actions, each capped;
  actions show their shortcut. ↑↓ move (wrapping), Enter or a click chooses, Esc, ⌘P
  or a click outside closes and gives focus back. While the catalog is still
  loading, the Tables group says so. Also ticked off multiple tabs and SQL
  highlighting / autocomplete, built earlier. The highlight starts on the best
  match anywhere, so `run` then Enter runs the statement rather than opening a
  table that happens to contain r, u, n.
  Fixed on the way: with nothing focused (just launched, after clicking a tab, after
  closing the palette) no workspace shortcut worked — ⌘P, ⌘T, ⌘W, ⌥⌘S… — because
  GPUI finds bindings along the path from the focused element. The workspace now
  has its own focus, taken whenever nothing else holds it. 9 unit tests; driven in
  the app (⌘P with nothing focused and from the editor, matching, Enter on a table
  and on Run, Esc returning focus, ⌘T).

- **2026-12-04** — Workspace restore. The window opens where and at the size it was
  left (or maximized), but only if most of it still lands on a connected display;
  otherwise it opens at the default size, centred, and it's shrunk to fit a smaller
  display. Full screen comes back as a window. The sidebar and inspector come back
  shown or hidden, with the same sidebar tab. Connecting to a server and database
  reopens its tabs (tables and queries, in strip order) with the same one in
  front. Restoring is safe: nothing connects by itself, no query runs, and only the
  front table reads its rows; the others read theirs when first shown (every table
  tab now loads lazily that way). A table dropped meanwhile shows its error with
  Try again. Query text still comes from the drafts. State is one `workspace.json`
  in the app's data folder. 10 unit tests; driven across a quit and relaunch, and
  a disconnect and reconnect.

- **2026-12-04** — Saved queries. ⌘S in a query tab saves it: the first time, a name
  field opens in the run bar with a name suggested from the first line (Enter saves,
  Esc cancels); after that ⌘S updates it. A saved tab is titled by its name and, when
  its text differs from what was saved, shows the amber dot and "Edited" in the run
  bar. Clicking the name renames it. The sidebar's Queries tab lists the connected
  database's saved queries by name; double-click, Enter, or Open brings one up (in
  the tab it's already open in, if any), and Delete asks once more. Deleting leaves
  an open tab's text as an unsaved query. Drafts remember which saved query a tab
  was, so a relaunch restores the name and the dot. Saved queries are one
  `saved_queries.json` in the app's data folder. Also fixed: the completion popup
  stayed open after focus left the editor. 6 unit tests; driven end to end in the
  app.

- **2026-12-04** — Fix: completion wrote table names PostgreSQL couldn't find.
  Accepting `orders` inserted the bare name, so on a database whose tables live in
  `sales`, `hr`, … rather than `public`, the query failed with `relation "orders"
  does not exist`. The catalog now loads the connection's search path
  (`current_schemas(false)`) and a table outside it goes in as `sales.orders`
  (quoted where needed: `"Big Shop"."Order Items"`). Typing `from sales.` now lists
  that schema's tables. 4 unit tests; the live catalog test checks the search path.

- **2026-12-04** — Query drafts. Open query tabs keep their text between launches.
  The text is saved half a second after typing stops, when a tab opens or closes, on
  disconnect, and on quit. Connecting to the same server and database again reopens
  those tabs with the same numbers and text; nothing runs until ⌘↵. Each database
  has its own drafts, blank tabs aren't kept, and closing a tab discards its draft.
  Drafts are one `drafts.json` in the app's data folder, written beside the old copy
  and renamed over it; the data folder and that write now live in `storage.rs`,
  shared with the history. 7 unit tests.

- **2026-12-04** — Query history. Every run from a query tab is recorded: the SQL
  that was sent, the server and database, when, how long, the row count, and the
  error if it failed. The sidebar's History tab lists the runs on the connected
  database, newest first, two lines each (`select * from orders;` /
  `1,000 rows · 12 ms · 5 min ago`, or `Failed · …` in red). Click selects, ↑ ↓
  move, a double click or Enter opens the SQL in a new query tab without running
  it, and Clear forgets the lot. Runs are appended as JSON lines to
  `history.jsonl` in the app's data folder (`DB_CONNECT_DATA_DIR` overrides it);
  the newest 500 are kept, and a damaged line costs only itself. 9 unit tests.

- **2026-12-04** — Completion popup. Typing a letter, digit, `_`, or `.` in the SQL
  editor opens a list under the word: columns of the tables in the statement, `*`
  and columns after `alias.`, tables after `from` / `join`, then functions and
  keywords, ranked by the existing engine. ↑ ↓ move, Enter or Tab accept, Esc
  closes, a click accepts; typing filters it and Backspace keeps it open; any other
  edit, a caret move, or scrolling closes it. A name that isn't a plain lowercase
  identifier is inserted quoted (`"Order Items"`). The engine reads only the
  statement around the caret. The catalog loads once per connection in one query
  (tables, views, materialised views, partitioned and foreign tables) and reaches
  tabs that are already open; until then only functions and keywords are offered.
  5 unit tests and one live-database test.

- **2026-12-04** — SQL editor. ⌘T or the tab strip's `+` opens a query tab: a
  multi-line editor (line numbers, keyword / string / number / comment colours,
  `line, column` readout, Tab indents, Enter keeps indentation, word and line
  movement, undo, input methods) over a run bar and a result grid. ⌘↵ runs the
  selection or the statement under the caret; ⇧⌘↵ runs them all. Statements are
  split by a PostgreSQL-aware lexer (strings, quoted names, dollar quotes, nested
  comments). Each statement runs alone in its own `READ ONLY` transaction with the
  30s timeout, after the server describes it as one command, so `commit; insert …`
  can't escape and writes are refused by PostgreSQL, not by keyword matching.
  Results come back as text through the simple query protocol; the last statement
  with rows is shown, columns are kept for empty results, and an error names its
  statement (`Statement 2 of 3: …`). The data grid became `ResultGrid`, shared by
  table and query tabs, and the inspector works on both. 31 unit tests and one
  live-database test.

- **2026-12-04** — Navigation history. The navigation bar's back and forward buttons
  (⌘[ and ⌘] on macOS, Alt+Left and Alt+Right elsewhere) move through the tables you
  visited, like a browser: opening a table from the sidebar or clicking its tab is a
  visit; a new visit after going back drops the forward entries; the tab that comes
  forward when another closes is not a visit. Going back to a table whose tab was
  closed opens it again. Up to 100 entries, cleared on disconnect. `History` with
  7 tests.

- **2026-12-04** — Filter bar. ⌘F or the footer's **Filters** button opens a row
  above the grid: enable checkbox, column, operator, value, `−`, `+`. Operators are
  `= ≠ < ≤ > ≥`, contains / doesn't contain / starts with / ends with
  (case-insensitive), and is / is not NULL; text columns default to contains, others
  to `=`. Nothing reloads until Apply or Enter, and "Applied" shows once the grid
  matches the rows. Values are always bound parameters; comparisons cast them to the
  column's type (`format_type`), so numbers and dates compare by value, and `%`,
  `_`, `\` match literally. A value the type refuses shows the server's message
  under the filters and keeps the rows. Removing the last filter clears them. The
  footer shows `Filters (2)`. 11 unit tests and one live-database test.

- **2026-12-04** — Debug builds pre-fill the connection form with the local test
  database (`db_connect_test`, user and password `db_connect`, the integration tests'
  fallbacks), so connecting is one Enter. `DB_CONNECT_HOST`, `_PORT`, `_DATABASE`,
  `_USER`, and `_PASSWORD` override a field; `DB_CONNECT_AUTOCONNECT` also connects.
  Release builds start empty and never read those variables; the values are not in
  the release binary.

- **2026-12-04** — Inspector. With a cell selected, the Details panel (⌥⌘I) lists
  that row's fields: name, type, a key icon on the primary key, and the whole value in
  monospace with its line breaks, so long text and JSON can be read in full (cut at
  20,000 characters, with a note). NULL is italic and muted. The field of the selected
  cell is highlighted; clicking another field selects its cell and focuses the grid,
  so ⌘C and the arrow keys carry on from there. A search box filters fields by name;
  it keeps its text across rows and tabs. 4 unit tests.

- **2026-12-04** — Read-only data grid. Opening a table reads its first 1,000 rows
  (`Connection::rows`) inside a `READ ONLY` transaction with a 30s statement timeout,
  always rolled back. Every value is cast to `::text` on the server, so any type
  displays as `psql` shows it and NULL stays distinct from `''`. The grid is
  virtualised (`uniform_list`), its header scrolls sideways with the rows, columns are
  sized from their header and the first 200 values (72–320px), and the primary key
  carries a key icon. Click selects a cell; arrows, ⌘↑ and ⌘↓ move; ⌘C copies the
  value. NULL is italic and muted. Loading, empty-table, and error states (with Try
  again) are in place; the footer says `42 rows`, `First 1,000 rows`, or `Row 3 of
  42`. 17 unit tests and one live-database test. A `db_connect_demo` schema (5,000
  orders, an empty table) was added to the local test database to look at it.

- **2026-12-04** — The main-window shell from design.md §3. The toolbar replaces the
  title bar on macOS and holds the sidebar toggle, the environment bar
  (`PostgreSQL : user@host:port : database : schema.table`, monospace), Disconnect,
  and the inspector toggle. The sidebar has Items / Queries / History tabs and a
  footer with the connected database. Clicking a table opens it in a tab (one tab per
  table, `⌘W` closes, the tree highlights the tab in front); the navigation bar shows
  a breadcrumb, with back / forward disabled until there is history. Data / Structure
  footer and the Details inspector show their empty states. `⌥⌘S` and `⌥⌘I` toggle
  the panels. New `IconButton` with a name tooltip; `OpenTabs` with 8 tests. design.md
  gains the welcome window, the tab views, pending changes, the cell viewer,
  production safety, query history, EXPLAIN, and recommendations for decisions 3, 5,
  and 6.

- **2026-12-04** — Drag-and-drop of selected text in `TextField`. Press on the
  selection and move to drag it; a caret shows where it will land, in the same field
  or another one. Dropping moves the text (Option on macOS, Ctrl elsewhere, copies
  instead); each field's change is one undo step, and the dropped text is selected.
  Pressing on the selection without moving places the caret, and Shift-click and
  double-click keep their meaning. A password can't be dragged out, and the source
  is left alone if it changed mid-drag. Built on GPUI's `on_drag` / `on_drop` with an
  invisible handle over the selection; `EditState` gains `insert_at`, `move_text`,
  and `delete_range` with 6 tests. The mouse handling itself is not tested.
- **2026-12-04** — Right-click menu on `TextField`: Undo, Redo, Cut, Copy, Paste,
  Select All, each with its shortcut shown. Items grey out when they can't apply
  (nothing selected, nothing to undo, an empty clipboard, and never Copy or Cut in a
  masked field). Right-clicking keeps a selection it lands in and otherwise moves the
  caret there. ↑/↓ move through enabled items, Enter runs one, Esc, a click outside,
  typing, or leaving the field closes it, and Enter never submits the form while it is
  open. Item rules and keyboard order live in `edit_menu.rs` with 4 tests; the
  drawing and mouse handling are not tested.
- **2026-12-04** — Enabled buttons are tab stops: Tab reaches Connect after the
  password field, Enter or Space clicks it (GPUI's own keyboard click), and the same
  2px outer focus ring as `TextField` shows it. A mouse click does not focus a button,
  so the ring appears only from the keyboard and a field keeps its focus. Disabled
  buttons are skipped. Not covered by a test.
- **2026-12-04** — `TextField` word movement and undo. ⌥←/⌥→ jump by word (Ctrl on
  Windows/Linux), with Shift to select; ⌥⌫/⌥⌦ delete a word and ⌘⌫ deletes to the
  start; double-click selects a word and triple-click everything. Words follow
  Unicode's rules, so `db.internal` and `user_name` are one word. ⌘Z/⌘⇧Z (and Ctrl-Y)
  undo and redo; a run of typing or of Backspace is one step, moving the caret starts a
  new one, paste and cut are always their own step, and 100 steps are kept. A masked
  field treats its value as one word, so word jumps go to the ends instead of
  revealing where the password's words break. 13 new tests in `text_edit.rs`; the
  key bindings themselves are not tested.
- **2026-12-04** — Enter in any connection field connects, like the Connect button:
  `TextField` emits `Submitted` on Enter (not while an input method is composing)
  and the form subscribes to all five fields. Enter while connecting or connected
  does nothing, because `connect` already ignores those states. Not covered by a test.
- **2026-12-04** — Tab and Shift-Tab move between text fields in drawn order and wrap
  around; Tab also works before anything has focus (handled at the workspace root).
  A field reached from the keyboard selects its contents, as native fields do; a click
  still places the caret. Uses GPUI's tab-stop map (`FocusHandle::tab_stop`), no
  explicit indices. Not covered by a test.
- **2026-12-04** — `TextField` rebuilt on GPUI's platform input handler (after
  GPUI's `examples/input.rs`): one shaped line positions the caret, paints the
  selection, and maps clicks, so the caret sits where the next character goes;
  ⌘C/⌘X/⌘V/⌘A, ←/→ with Shift, Home/End and ⌘←/⌘→, click and drag to select,
  double-click to select all, IME and the emoji picker; long values scroll to keep
  the caret visible. Pasted text loses trailing line breaks. A masked field shows one
  bullet per character, pastes, never copies or cuts, and answers the input system
  with bullets. Editing rules live in `text_edit.rs` with 13 tests; the view itself
  has no automated test.
- **2026-12-04** — Checked design.md against the installed TablePlus (main window,
  menus, Open Anything palette) and recorded it as design.md §17: palette moved to
  `⌘P` because TablePlus uses `⌘K` to open a database; nav rail dropped; the bottom
  bar split into a sidebar footer and a grid footer; navigation bar (back/forward,
  breadcrumb) and a row inspector added; the environment pill now names
  `schema.table`; the no-striping rule kept with its reason corrected. The grid,
  filter bar, and SQL editor were not seen, because the test database's `public`
  schema is empty.
- **2026-12-04** — Design-review quick wins: buttons and text fields at the 28px `md`
  height with 12px control text; a 2px `focus_ring` (accent @60%) outside focused text
  fields; neutral `disabled` / `disabled_text` (the old values were green-tinted
  leftovers); list rows fixed at 28px, single-line with a right-aligned detail, and a
  `selection_muted` tint for selected rows instead of the hover colour; sidebar
  sections scroll under a fixed header, with 11px semibold uppercase labels and
  tighter padding; the tree indents 16px; explorer loads carry a generation so a
  result from a closed connection is dropped; window opens at 1200×750 with a
  960×600 minimum. `cargo check`, `fmt`, and `test` pass; not yet inspected in the
  window, and the stale-load guard has no automated test.
- **2026-12-03** — Split the inline UI into `theme` + `ui/sidebar` + `ui/workspace`;
  added the component kit and gallery; added `sqlx`/`tokio`, the Tokio bridge,
  `ConnectionConfig` with validation and redaction, `DbError`, `Connection` with a
  timeout, the lib/bin split, and the integration test scaffold.
- **2026-12-03** — SQL completion: `Connection::columns` (pg_catalog, PostgreSQL type
  names, primary keys) and a pure completion engine in `src/sql/completion.rs` — 15
  unit tests and a live-metadata integration test. The tests caught three defects on
  the way: `where` was missing from the keyword list, `from a, b` lists were not parsed,
  and a trailing identifier was treated as a table position even when it was the word
  being typed. Not visible in the app yet: there is no editor or popup.
- **2026-12-03** — Applied design.md's token pass: blue `accent`/`selection` (AA on
  white), `env_local`/`env_staging`/`env_prod`, `surface_muted`, `border_subtle`,
  `cell_dirty_bg`, `cell_match`, `overlay_scrim`; light sidebar with a hairline border;
  sidebar section labels at 11px muted; icon tones renamed `Primary`/`Muted` because a
  light sidebar made the old surface-based tones identical. Verified in the window
  against the installed PostgreSQL.
- **2026-12-03** — Wrote `design.md`, the interface contract for the rewrite, from the
  TablePlus reference screenshots plus the Tauri app's `DESIGN.md`/`design-system.md`.
  It records the layout model, tokens, component anatomy, grid states, overlay
  patterns, keyboard map, accessibility requirements, an implementation map of what
  exists and what is missing, and four open decisions (chrome tone, accent hue, fonts,
  grid density).
- **2026-12-03** — Icons: added the `heroicons` crate (v2.2.0, no default
  features), an `AssetSource` that serves type-checked icons tinted per surface, and
  applied them to the sidebar brand, schema chevrons, and table rows, plus an Icons
  panel in the dev gallery. Verified in the window on both tones. Two GPUI 0.2.2
  constraints are documented in the README: assets must come from `AssetSource`, and
  an SVG is only painted when its element has a `text_color`.
- **2026-12-03** — Checked the app and the metadata tests against an installed
  Homebrew PostgreSQL 16 on `:5432` (`db_connect_test`): connected from the UI and
  listed `public`. The server trusts loopback, so any password is accepted there and
  `rejects_a_wrong_password` fails by design; the metadata test creates and drops its
  own schema, leaving the database unchanged.
- **2026-12-03** — Explorer: `src/ui/explorer.rs` mirrors the form's connection via an
  observer, loads schemas on attach, tables on expand, and renders a sidebar tree with
  `ListRow`'s new sidebar tone; `Connection` is now cheaply cloneable so the tree
  shares the form's pool. Verified against a disposable server; the expand click was
  driven programmatically because the OS blocks synthetic input here.
- **2026-12-03** — Replaced the throwaway verification harness with a documented
  debug-only autoconnect (`DB_CONNECT_AUTOCONNECT` plus `DB_CONNECT_*`), confirmed by
  running the app against a disposable server: the form pre-filled and reached
  `Connected` without any typing.
- **2026-12-03** — Phase 2 data layer: `Connection::execute`, `schemas()`, and
  `tables(schema)` in `src/db/metadata.rs`, hiding PostgreSQL's own schemas and
  distinguishing base tables from views; verified against a disposable server with a
  schema, table, and view created and dropped by the test.
- **2026-12-03** — Passwordless connections: the settings model already accepted an
  empty password, and `Connection::connect` succeeds with one against a `trust`
  server. Added an integration test for that path and a form-level unit test, and
  labelled the password field "(optional)" so the behaviour is discoverable, and an
  authentication failure now says when no password was sent at all.
- **2026-12-03** — Verified the form in the running app against a disposable
  PostgreSQL 16 (`postgres:16-alpine`, port 55432): a green "Connected" state with a
  Disconnect action, and the red server rejection for a wrong password. Both ignored
  integration tests pass against the same server. A temporary env-gated prefill and
  auto-connect harness drove the form (removed afterwards); the connection path is
  the same `ConnectionForm::connect` the button calls.
- **2026-12-03** — Connection form: `ConnectionForm` in `src/ui/connections.rs`
  calling `Connection::connect` / `close` through `db::run`; masked `TextField`;
  status, validation, and error display; `db::spawn` for closing a pool off the UI
  thread; 6 tests for form-to-config mapping. `Connection::connect` now takes the
  config by value to keep the spawned future `'static`.
