# DB Connect GPUI — implementation roadmap

Progress tracker for the GPUI rewrite. It answers one question: **what actually
works today**, and what is next.

- `[x]` done and verified
- `[ ]` not started, or not yet verified

Update this file in the same change that lands a feature: tick the box, add a line
to [Progress log](#progress-log), and move anything newly blocked into
[Known gaps](#known-gaps-and-risks).

## Where things stand — 2026-12-13

DB Connect is a native **PostgreSQL, MySQL, MariaDB and SQLite** client.
It browses tables, edits rows and runs SQL. Staging asks before writes and
production opens locked. All four SQL engines support column and index changes.

See [Remaining work](#remaining-work) for the current backlog.

The table below distinguishes automated coverage from hands-on UI checks.

| Area | State |
|---|---|
| Welcome and workspace windows | both rendered on macOS with a live PostgreSQL connection; sheet keyboard flow exercised in GPUI's test harness |
| Theme tokens and component kit | in use by the shell and the dev gallery |
| PostgreSQL connect / close / timeout | implemented, tested at the library level |
| Connection form (connect / disconnect / errors) | observed against PostgreSQL 16 |
| Explorer (schemas, tables, views) | reads and renders them; expand click not exercised |
| Table data grid | Server-side filtering and sorting, paging, pending row edits, SQL preview, commit and discard. Columns resize by drag, double-click and keyboard. |
| SQL queries | Completion, run current / all, configurable row limit, 300-row pages, optional history, drafts and saved queries. |
| Production safety | read-only production with a per-window lock, staging confirmation in a modal, local/dev writes; locked, unlocked and confirmed runs and Don't run driven on macOS against PostgreSQL 16 |
| Open database (⌘K) | lists the server's databases, opens one in its own window or focuses it; driven on macOS against PostgreSQL 16 |
| Grid row selection and copy | Space / ⌘-click to select rows, ⌘⇧C as CSV, ⌘C tab-separated; keys covered in GPUI's test harness, driven on macOS |
| Confirmation modal | writes, Clear history, deleting a saved query and deleting a profile; mouse and keyboard (Tab, Enter, Esc) driven on macOS |
| Query cancellation and timeout | Live PostgreSQL tests cover cancellation and timeout. Cancel was exercised on macOS (S-008); the shortcut still needs a manual check. |
| Sidebar and inspector resizing | sizing and persistence unit-tested; native drag and keyboard interaction not yet inspected |
| CI | macOS workflow configured; hosted result unverified. Local formatting check reports existing differences. |

Earlier test runs are recorded by date in the [progress log](#progress-log).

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
- [x] Add macOS CI for formatting, build, and offline and live tests.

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
- [x] Implement explorer loading, empty and error states (manual checks pending).

**Acceptance:** explorer data matches the test database and updates correctly after
reconnecting. The expanded schema was rendered programmatically. Reconnect
was verified after a server restart (S-042); manual explorer checks remain.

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
- [x] Display a configurable editor row limit (1,000 by default, or 100, 10,000 or no limit).
- [x] Support timeout and cancellation. The default timeout is 30s per statement.
  The editor has Cancel (⌘. on macOS, Ctrl+. elsewhere).
  Closing a tab or disconnecting also requests cancellation; live-tested.
- [x] Prevent stale results from appearing in the wrong tab (each tab owns its grid;
  closing a tab drops its read).

**Acceptance:** read queries work; a write attempt is rejected by the database, not
by keyword matching; query errors stay visible and do not crash the app.

## Phase 4 — Daily-use features

- [x] Save connection profiles securely (OS credential store).
- [x] Add multiple tabs.
- [x] Add a command palette and keyboard shortcuts.
- [x] Add SQL highlighting and autocomplete.
- [x] Save query history and drafts.
- [x] Restore the workspace safely.

## Phase 5 — Additional engines and advanced features

- [x] Add MySQL and MariaDB support (S-075–078; tested against MySQL).
- [x] Add SQLite (S-071–074).
- [x] Add SSH with host-key verification (S-052).
- [x] Edit rows and export CSV, JSON, SQL inserts and XLSX.

See [Remaining work](#remaining-work) for NoSQL, import, schema tools and packaging.

## Cross-cutting tracks

### Security

- [x] Passwords never appear in logs, errors, or debug output.
- [x] TLS support compiled in and made explicit per connection and saved profile.
- [x] Secrets held in the OS credential store.
- [x] Test database-role enforcement with a SELECT-only role and a write attempt
  outside the app's read-only transaction. Production roles remain server-managed.
- [x] Let people stop recording query history in Settings > Security.

### Testing

| Layer | Today |
|---|---|
| Library | Offline Rust and GPUI tests; the Keychain round trip is opt-in. |
| Integration | SQLite uses temporary files. PostgreSQL and MySQL have disposable server fixtures for live tests. |
| GPUI interaction | Keyboard sheet dismissal and focus return, credential preservation, and keyboard sorting on horizontally scrolled headers. A live test covers duplicate-window reuse, draft isolation, and restore without execution. |
| Manual platform checks | app run and form inspected on macOS; both connection outcomes seen (2026-12-03); saved queries driven end to end on macOS (save, edited dot, reopen, rename, delete, draft restore) with a scratch data folder (2026-12-04); workspace restore driven across a quit and a disconnect (2026-12-04) |

- [x] Run the ignored integration tests against a disposable database (2026-12-03),
  including a `trust` server for the passwordless case.
- [x] Add read-only enforcement, timeout, cancellation, and disconnect-during-query tests (Phase 3).

### Design

- [x] Document the interface contract in [design.md](design.md): layout, colour, type,
  spacing, components, grid states, overlays, keyboard, accessibility, motion.
- [x] Add the tokens named in design.md §14 (`env_*`, `selection`, `surface_muted`,
  `border_subtle`, cell states), switch `accent` to blue, and move the shell to the
  light-first chrome.
- [x] Build the shell from design.md (toolbar, environment pill, navigation bar,
  sidebar and grid footers, tab strip, inspector).
- [x] Welcome window and connection sheet (design.md §3); workspaces share
  in-process persistence without sharing a database connection or tab state.
- [x] Inspector: the selected row's fields in full, with field search.
- [x] Back / forward history in the navigation bar.
- [x] Add resizable sidebar and inspector with saved widths (unit-tested).
- [x] Build the read-only data grid with filters.
- [x] Add server-side table sorting and paging with a stable primary-key order.
- [x] Add grid column resizing (drag, double-click to fit, keyboard).

### Platform and packaging

- [x] macOS development setup documented.
- [x] Configure macOS CI with PostgreSQL and MySQL fixtures.

## Shipped features

- [x] Production safety (§10): opens read-only, a toolbar lock to unlock writes,
  `READ-ONLY` in the environment bar, and a confirmation for staging (2026-12-05).
- [x] Grid confirmation names the destination (`Commit to billing`); the footer uses `Commit`.
- [x] Grid column resizing (2026-12-05).
- [x] Save column widths between launches (table tabs, 2026-12-05).
- [x] Cell viewer: `⌘Y`, double-click, or the palette (2026-12-05).
- [x] Grid keyboard: `Space` to select rows, `⌘⇧C` to copy as CSV (2026-12-05).
- [x] `⌘K` to open a database on the same server (2026-12-05).
- [x] Export sheet: tables or the current view to CSV, JSON, SQL or XLSX (2026-12-05).
- [x] Overlays: the confirmation modal, for writes and destructive actions (2026-12-05).
- [x] Inspector for more than one selected row (2026-12-05).
- [x] Horizontal arrow-key scrolling in the grid (2026-12-05).
- [x] Edit a cell in the grid, kept as a pending edit (S-001, 2026-12-06).
- [x] Commit or discard pending edits with ⌘S (S-002, 2026-12-06).
- [x] Review the SQL of pending edits before committing (S-003, 2026-12-06).
- [x] Add a row with ⌘I or + Row (S-004, 2026-12-06).
- [x] Delete selected rows (S-005, 2026-12-06).
- [x] Set a cell to NULL or its default (S-006, 2026-12-06).
- [x] Edit fields in the inspector (S-007, 2026-12-06).
- [x] Cancel a running query or a slow table load with ⌘. (S-008, 2026-12-06).
- [x] Structure, Index and DDL views, with Checks and Triggers panels (S-010 to S-013, 2026-12-06).
- [x] New table dialog: columns defined without SQL, statement preview, confirmed before it runs.
- [x] Add or change a column from the Structure view (S-014, 2026-12-06).
- [x] Add or drop an index from the Index view (S-015, 2026-12-06).
- [x] Columns, functions and materialized views in the sidebar tree (S-020, 2026-12-06).
- [x] Preview a table with a single click (S-021, 2026-12-06).
- [x] Switch schema from the sidebar footer (S-022, 2026-12-06).
- [x] Search each sidebar tab; history grouped by day (S-023, 2026-12-07).
- [x] Follow a foreign key from a cell (S-024, 2026-12-07).
- [x] Open Anything: tables, databases, saved queries and commands in ⌘P (S-025, 2026-12-07).
- [x] Switch to a saved connection with ⌘⇧K (S-026, 2026-12-07).
- [x] Jump to a column with ⌘L (S-027, 2026-12-07).
- [x] Choose the columns to show with ⌥⌘F (S-028, 2026-12-07).
- [x] Split Run button with Run Current and Run All (S-030, 2026-12-07).
- [x] Message view: each statement's outcome (S-031, 2026-12-07).
- [x] Row limit pop-up for the editor (S-032, 2026-12-07).
- [x] Page through SQL editor results in 300s and export every row fetched, not just the visible page (S-033, 2026-12-07).
- [x] Beautify SQL with ⌘I (S-034, 2026-12-07).
- [x] Filter rows with ⌘I / ⌘B / ⌘↵ and raw SQL conditions (S-035, 2026-12-07).
- [x] Chart a query result as lines or bars (S-036, 2026-12-07).
- [x] Search within query results (S-037, 2026-12-07).
- [x] Process List: see and kill server sessions (S-040, 2026-12-07).
- [x] Create a database from ⌘K's New… (S-041, 2026-12-07).
- [x] Reconnect after the server drops the connection; ⌘R reloads the table tab (S-042, 2026-12-07).
- [x] A colour for each connection, on Welcome and in the toolbar (S-050, 2026-12-07).
- [x] Group connections on Welcome; rows show `host : database` (S-051, 2026-12-07).
- [x] Connect over SSH, with known_hosts checking (S-052, 2026-12-07).
- [x] Run SQL on every new session (S-053, 2026-12-07).
- [x] TLS client certificates and a custom CA (S-054, 2026-12-07).
- [x] Fill the connection sheet from a `postgresql://` URL (S-055, 2026-12-07).
- [x] A Settings window (⌘,) with panes and search, saved to `settings.json` (S-060, 2026-12-07).
- [x] Settings: query timeout and keep-alive (S-061, 2026-12-07).
- [x] Settings: striped rows, row numbers and estimated counts (S-062, 2026-12-07).
- [x] Settings: uppercase keywords, closed brackets, tabs or spaces (S-063, 2026-12-08).
- [x] Row numbers count from the page's first row, not from 1 on every page
  (table and query results; S-062, 2026-12-07).
- [x] Dark theme from the same tokens, with Auto, Light and Dark (S-064, 2026-12-08).
- [x] Engines behind one `Connection`, with capabilities per engine (S-070, 2026-12-08).
- [x] Pick an engine on the connection sheet; open and browse a SQLite file
  (S-071, S-072, 2026-12-08).
- [x] SQL and row edits on a SQLite file, under the same write guard (S-073,
  S-074, 2026-12-08).
- [x] MySQL and MariaDB: connect (password, TLS, SSH, `mysql://`), browse,
  run SQL under the write guard, edit rows, structure, DDL and the Process
  List (S-075 to S-078, 2026-12-08).
- [x] Settings > Keymap: change a shortcut, or reset it (S-067, 2026-12-08).
- [x] Warn before UPDATE or DELETE without WHERE, on any database (S-066, 2026-12-08).
- [x] Settings: editor and grid fonts, with a preview (S-065, 2026-12-08).
- [x] Turn query history recording off and back on (2026-12-13).
- [x] Ask before dropping pending edits on tab close, window close, disconnect
  or quitting the app from any workspace. Block edits during commit and until
  fresh rows arrive after success (2026-12-13).

## Remaining work

[Stories](docs/STORIES.md) marks M1–M7 and S-070–S-083 complete. The next
data task is defining redaction for future crash reports.

### Engines

- [x] S-079: [MongoDB and Redis browser designs](docs/design-nosql.md).
- [x] S-080: browse MongoDB from Welcome in a read-only window with Grid, JSON, filters and paging.
- [x] S-081: add, edit and delete MongoDB documents with environment-based confirmation.
- [x] S-082: browse Redis keys by pattern, type and TTL, with paged value previews.
- [x] S-083: edit existing Redis text strings, hash fields and expiration or delete keys with environment safeguards.
- [x] Add column and index changes on MySQL and MariaDB.
- [x] Add SQLite column and index editing with transactional rebuilds for supported definitions.

### Data, security and interface

- [x] Optional `CREATE TABLE` for PostgreSQL and SQLite table exports. Query results remain INSERT-only.
- [x] Support MySQL and MariaDB syntax and optional table definitions in SQL exports. Query results remain INSERT-only.
- [x] Offer a read-only rerun of a truncated single SELECT to stream results
  beyond the editor's row limit. Fetched rows remain the default.
- [x] Offer opt-in credential-column redaction across CSV, JSON, SQL and XLSX exports.
- [ ] Define how to redact secrets in any future crash reports.
- [x] Share `SearchField` instead of a box per screen: one icon, one padding and
  one matching rule for the sidebar, inspector, table columns, indexes, Settings
  and Welcome.
- [x] Share `Select`: one box, row height, hover and tick for the row limit,
  the Run menu, a filter's column and operator, and the schema picker.
- [ ] Share `Select` with the connection sheet's TLS picker, which also moves a
  highlight with the arrow keys.
- [x] Share `SegmentedControl`: one track, segment and focus ring for the
  export format, a connection's environment and a setting's choices.
- [ ] Share `Badge`, `Modal` and `Sheet` instead of per-screen
  implementations.
- [ ] Name font, spacing and radius tokens. Resolve fonts, grid density and
  the monospace tree decision in [design.md](design.md) §16.

### Verification

- [x] Run the MySQL integration suite on a MariaDB server (13 tests passed on MariaDB 13.1.2).
- [ ] Check explorer loading, empty and error states and expand/collapse by mouse.
- [ ] Check Disconnect returning to Idle and the unreachable-host message.
- [ ] Cancel a running query with ⌘. in the app (the Cancel button was verified).
- [ ] Resize the sidebar and inspector by dragging and with the keyboard.
- [ ] Exercise the Welcome window and connection sheet end to end with the mouse.
- [ ] Check toolbar dragging, window sizes, multiple displays and high-DPI scaling.
- [ ] Confirm a GitHub-hosted CI run.

### Platform and later work

- [ ] Build on Windows and Linux and verify each OS credential store.
- [ ] Package platform bundles with icons and decide on updates and licensing.
- [ ] Decide whether to migrate data from the Tauri app.
- [ ] Later: data import, schema diff, ER diagrams, database-wide search,
  roles and grants, split panes, named query parameters and a metrics board
  (see [Later](docs/STORIES.md#later)).

## Decisions

| Decision | Status | Note |
|---|---|---|
| PostgreSQL before other engines | decided | SQLite and MySQL/MariaDB followed; MongoDB and Redis browsing and editing are available. |
| Build UI directly on GPUI | decided | revisit if text input or large grids prove insufficient |
| `sqlx` 0.8.6 on a dedicated Tokio runtime | decided | 0.9.1 requires exactly rustc 1.94.0 and is very new |
| Explicit per-profile TLS | decided | Rustls with trusted roots for Verify full; Disable preserves older profiles' plaintext behavior |
| Saved passwords in the OS credential store only | decided | `keyring` 3 (Keychain, Credential Manager, Secret Service); `profiles.json` records only whether one is kept |
| Env autoconnect for verification | decided | debug builds only (`cfg(debug_assertions)`), documented in the README |
| Icons: Heroicons via the `heroicons` crate | decided | type-checked names/variants; colour baked into the SVG per tone because GPUI 0.2.2 does not tint |
| Writes guarded by environment | decided (2026-12-05) | replaces "read-only first": local/dev write, staging confirms, production locked per window; the server, not keywords, says what writes |
| macOS first only | proposed | do not promise parity until each platform builds |
| Import data from the Tauri app | open | needs a migration design before replacing the old app |
| Visual fidelity to the existing app | open | principles carried over; exact look undecided |

## Known gaps and risks

- **Dock or forced termination bypasses the Quit prompt.** GPUI 0.2.2's macOS
  platform cannot cancel OS termination, so only the app's Quit command and
  ⌘Q go through the pending-edit check.
- **A commit finds rows by the key it read.** A row whose key changed or that
  was deleted since stops the commit (nothing is written); a row whose other
  columns changed since is overwritten with the edited values.

- **Persistence is shared within one process.** Concurrent app processes must
  use different data folders. Ambiguous legacy keys for targets containing a
  slash are not reused, to avoid restoring another target's saved SQL.
- **Only local PostgreSQL instances have been exercised.** SCRAM, trust, a
  restricted role, and TLS have live coverage; remote and IPv6-only hosts remain untested.
- **One window size has been inspected.** 1100×720 on one display; the new 1200×750
  default and 960×600 minimum, resizing, other displays, and high-DPI scaling are
  unchecked.
- **PostgreSQL and MySQL cancellation need a spare server connection.** SQLx 0.8 doesn't
  expose protocol cancellation. The app signs in as the same role to stop its
  own read backend. A role or server connection limit, restricted activity data,
  or a proxy routing the control connection elsewhere can prevent confirmation.
- **Table paging needs a stable key.** PostgreSQL views, unkeyed tables and
  ordinary inheritance parents get a sortable 1,000-row preview. SQLite can
  use `rowid`. Deep offsets can be slow and concurrent writes can shift rows.
  The editor pages in memory; choosing No limit can use substantial memory.
- **Toolbar window drag is unverified.** On macOS the toolbar replaces the title bar
  (transparent title bar, traffic lights inside the toolbar). GPUI 0.2.2 has no
  window-drag call on macOS, so dragging relies on AppKit's own title bar strip.
- **Guarded SQL is not a multi-statement transaction.** Environment checks
  apply to grid edits as well as editor SQL. On staging and unlocked production
  a writing statement can reach the server twice: once read-only (refused), once
  confirmed. Reads before it ran read-only and their rows aren't shown. Statements run in their own
  transactions, so `begin … commit` typed in the editor doesn't group them, and
  commands that refuse a transaction block (`vacuum`, `create index
  concurrently`) fail. A write confirmed and then cancelled may or may not have
  committed, depending on whether the server finished first.
- **Debug builds may ask for Keychain access after a rebuild.** A saved password's
  Keychain item trusts the binary that wrote it; a rebuilt debug binary is a
  different one, so macOS asks once ("Always Allow" settles it).
  `DB_CONNECT_SECRETS=memory` keeps a debug run off the Keychain entirely.
- **`TextField` drag-and-drop is between fields only.** Text cannot be dragged in from
  or out to other apps: GPUI 0.2.2 exposes external drops for file paths only.
- **Query history, drafts, saved queries, open tabs and column widths are plain text on disk.**
  Open query tabs' text is kept in `drafts.json`, saved queries in
  `saved_queries.json`, and open tabs in `workspace.json`. By default
  `history.jsonl` also stores SQL, including any sensitive literals. Turn off
  **Settings > Security > Record query history** to stop new entries. Use
  **Clear** to remove existing runs for the current database. Neither action
  affects drafts or saved queries.
- **Credential model only partly proven.** Passwords live in the OS store and a
  live round trip passed on macOS (2026-12-05); Windows and Linux stores are
  compiled in but untried. The old app's storage and SSH code must not be copied
  without review.

## How to verify

```sh
~/.cargo/bin/cargo fmt --check
~/.cargo/bin/cargo check --all-targets --locked
~/.cargo/bin/cargo build --locked
~/.cargo/bin/cargo test --locked

# library-level tests against a throwaway PostgreSQL server with SCRAM
DB_HOST=127.0.0.1 DB_PORT=55432 DB_NAME=db_connect_test \
DB_USER=db_connect DB_PASSWORD=db_connect \
~/.cargo/bin/cargo test --locked --test postgres -- --ignored --skip connects_without_a_password
```

## Progress log

- **2026-12-23** — MySQL and MariaDB Structure and Index editors now preview
  and run one DDL statement per confirmation. Unsupported column attributes
  block edits rather than being lost. Verified column and index round trips
  and the full MySQL suite on MySQL 26.10.0 and MariaDB 13.1.2.

- **2026-12-13** — Protected pending grid edits on workspace Quit (⌘Q and the
  app menu) as well as tab close, workspace close and disconnect. The prompt
  totals edits across every workspace; Cancel keeps them, and Discard and quit
  clears them before asking macOS to terminate. A saving workspace blocks the
  action. GPUI tests cover another workspace's edits, multi-workspace discard,
  and a clean quit. `cargo test --locked`: 490 passed, 58 ignored.

- **2026-12-13** — Protected pending grid edits on tab close, workspace close
  and disconnect. Cancel keeps the changes. A commit freezes editing until
  it fails or the updated page loads. GPUI tests cover the close decisions,
  background tabs, cancellation, discard and the grid's commit lock.

- **2026-12-13** — Added **Record query history** in Settings > Security.
  Recording defaults to on for existing profiles. Runs started or finished
  with recording off are omitted from both the sidebar and `history.jsonl`.
  GPUI tests cover the saved checkbox, held writes, preserving previous runs
  and resuming recording. `cargo test --locked`: 486 passed, 58 ignored.
  Reconciled the backlog with the completed stories through S-078.

- **2026-12-08** — MySQL and MariaDB (S-075 to S-078). The Engine picker
  adds MySQL and MariaDB (port 3306), and `mysql://` and `mariadb://` URLs
  fill the sheet, `ssl-mode`, `ssl-ca`, `ssl-cert` and `ssl-key` included.
  `db::mysql` connects with a password, TLS or an SSH tunnel; a plain
  connection is tried first, so a wrong port or password says so instead of
  "pool timed out", and an empty password is sent as none. The current
  database is the one schema in the explorer, and ⌘K opens another on the
  server (system databases left out). Pages read every value as text
  (`12.50`, dates, `x'…'` for binary, bits as numbers), filters bind `?`,
  names are quoted with backticks, NULLs sort last, and a large table's
  count is InnoDB's estimate. Structure, indexes, checks, triggers,
  functions and procedures come from `information_schema`; the DDL tab
  shows `SHOW CREATE TABLE` (or `VIEW`) and the triggers. The editor runs
  each statement alone in a read-only session and transaction, so MySQL
  refuses writes and DDL with SQLSTATE 25006, as PostgreSQL does; `SET
  GLOBAL` and `SET PERSIST`, which MySQL allows there, count as writes.
  Each statement is prepared first, so only one runs. The timeout and
  Cancel send `KILL QUERY` from a second connection, and a run they stop is
  reported as stopped even when `SLEEP()` returns normally. Grid edits use
  backticks and `?` in order, with `DEFAULT`, and every statement must find
  its rows. The Process List reads `information_schema.processlist`, and
  Kill sends `KILL`. Also: Export now pages through SQLite and MySQL tables
  (it was PostgreSQL-only), and "The server rejected these credentials"
  no longer names PostgreSQL. Tests: 12 live MySQL tests on a scratch
  MySQL server (`tests/mysql_seed.sql`), now also in CI, URL and statement
  unit tests, and a SQLite export test; the PostgreSQL live suite is
  unchanged. Checked in the dev app on a staging profile: open, browse
  every type, DDL, ⌘K to another database, and the missing-WHERE warning
  in the editor (cancelled; nothing written).
- **2026-12-08** — SQL and row edits on SQLite (S-073, S-074). The editor
  runs each statement alone in a transaction, as on PostgreSQL; a read-only
  run also sets `PRAGMA query_only`, so SQLite itself refuses a write, and
  that refusal is the editor's usual question on staging (Run on shop.db) or
  refusal on locked production. SQLite has no statement timeout: a progress
  handler checks a flag every 2,000 steps, which the timeout and Cancel set,
  so a runaway query really stops and rolls back. Results read numbers,
  text, reals (`99.0`) and blobs (`x'…'`) as SQLite prints them. Grid edits
  write `update … where "id" = ?1`-style statements with numbered
  parameters and no casts, previewed with their values; a table without a
  primary key is read with `rowid` first and edited by it. Every statement
  must change the rows it names or the transaction rolls back, as before,
  and foreign keys are enforced. Setting a column to its default is refused
  for SQLite. Messages name a file by its file name, not its path. Tests: 8
  more live SQLite tests (write guard, results, timeout, cancel, edits by
  key and rowid, a vanished row, bound values), the SQLite statements, and a
  GPUI test that edits a cell and reviews SQLite's statement; the PostgreSQL
  live suite is unchanged. Checked in the dev app on a staging `shop.db`:
  an insert asked first and committed, and a select read every type. A grid
  cell edit couldn't be typed through background control, so the GPUI test
  covers it.
- **2026-12-08** — SQLite browsing (S-071, S-072). The connection sheet
  starts with an **Engine** picker (PostgreSQL, SQLite). A SQLite profile has
  a **Database file** with **Choose…** in place of host, port, user, password,
  TLS and SSH; a port at one engine's default moves to the other's, and the
  database field starts over between a server and a file. Profiles store
  `engine` only when it isn't PostgreSQL, so older files read unchanged.
  `db::sqlite` connects to an existing file (never creates one), with
  foreign keys on and a 5-second busy timeout, and reads tables and views
  from `main`, columns, foreign keys, indexes, the `CREATE` statements and
  exact counts; pages are keyed by the primary key or `rowid`, filters bind
  `?` values, and blobs show as `x'…'`. Welcome rows carry the engine's
  badge (SL), and a file goes by its name in the bar, breadcrumb and footer.
  Until S-073 and S-074, a SQLite window hides row edits, column and index
  changes, ⌘K's databases, the Process List and the row estimate. Fixed in
  passing: a saved profile was validated before its options were applied.
  Tests: 6 SQLite tests on temporary files (run without a server), profile
  compatibility and file names; the PostgreSQL live suite is unchanged (38
  pass; the wrong-password test needs a password-checking server). Checked
  in the dev app on a scratch `shop.db`: new SQLite connection, Test, Save,
  Welcome row, open, page, Structure, DDL.
- **2026-12-08** — Engine backends (S-070), the first of milestone M8 (more
  engines: MySQL/MariaDB, SQLite, MongoDB and Redis; stories S-070 to
  S-083). `db::Engine` names the six engines with their label, badge and
  default port, and `Capabilities` says what each has (SQL, schemas,
  databases, sessions, triggers, row edits, a server or a file, TLS, SSH),
  so the interface can hide what an engine lacks in one place.
  `Connection` now holds a `Backend` instead of a bare `PgPool`; the
  PostgreSQL code reaches its pool through one accessor, so each new engine
  must say what it does there. Nothing a person sees changed. Tests: the
  capability table and the engine names; the PostgreSQL live suite is
  unchanged (38 pass, the known trust-auth case aside).

- **2026-12-08** — Change a shortcut (S-067). `keymap.rs` lists 16
  commands (workspace and query tab) with their defaults; custom shortcuts
  are saved in `settings.json` as command id → keystroke, and a command's
  own default is stored as nothing. Settings > Keymap shows each with its
  shortcut as a Mac menu writes it (⇧⌘K); clicking one records the next key
  press through a keystroke interceptor, which takes it before any binding
  does, so ⌘W is recorded rather than closing the window. Esc stops; a key
  without ⌘, ⌃ or ⌥ is refused, and so is one another command or the app
  (Quit, Copy…) already has, naming it ("⌘T is already New query tab.").
  Reset goes back to the default. GPUI runs the most recently added binding
  of a keystroke, so a change clears the keymap and binds everything again
  from one `bind_all_keys`, with the custom shortcuts in place of the
  defaults. Found in the dev app: a save from the Settings window didn't
  redraw it until the next input, as with the appearance switch, because
  the rebind ran from the settings observer and queued more window
  refreshes; it now runs inside `update_settings`, before its redraw.
  Tests: overrides, broken entries, clashes, modifiers, labels, a restart
  through `SettingsFile`, and a GPUI test that records a clash, a bare key,
  a valid key and Esc. Checked in the dev app: ⌥⌘R for Reload survived a
  relaunch; with New query tab on ⌥⌘N, ⌘T opened nothing and ⌥⌘N opened
  Query 3; Reset put both back.

- **2026-12-08** — Warn before UPDATE or DELETE without WHERE (S-066).
  `sql::unbounded_write` reads a statement's tokens: an `UPDATE` or `DELETE
  FROM` with no `WHERE` at the top level (one inside a subquery doesn't
  count; strings and comments are skipped) gives back its table. Before a
  run starts, the query tab looks for one; if it finds one it holds the
  whole run in the same `Confirm` state a held write uses, so the workspace
  asks with the confirmation modal. The modal says "This deletes every row
  of orders", why, and the environment, and confirms with "Delete every
  row" or "Update every row"; confirming runs the statements read-write.
  This happens on local databases too, and on unlocked production; a locked
  window refuses the write anyway, so it isn't asked there. Settings >
  Security turns it off. A statement starting with `WITH` isn't looked into.
  Tests: flagged and unflagged statements, subqueries, comments and strings,
  and the modal's wording. Checked in the dev app: `delete from invoices` on
  the staging scratch profile opened the modal naming invoices; Cancel left
  "Not run", and the table still had its 2 rows.

- **2026-12-08** — Editor and grid fonts (S-065). Settings > Fonts & Themes
  picks the editor's font (Menlo, Monaco, Courier New or Andale Mono, which
  every Mac has), size (9–24 pt) and line height (12–40 pt), and the grid's
  font and size (10–16 pt, so values still fit the 28-point rows). A
  preview under each draws sample text in the choice, the editor's with its
  SQL colours, through a new `Preview` control. The editor reads its metrics
  each render and keeps the line height for mapping clicks; the grid fits
  new columns with its character-width estimate scaled to the size, while
  widths already fitted or saved stay as they are. Tests: a GPUI test that
  the preview grows by three lines' worth as the size and line height rise.
  Checked in the dev app: 18 pt Monaco on 24 pt lines in the preview and in
  the editor, with the caret landing where clicked; the font row was cut
  off in the 760-point Settings window, so the label column and segment
  padding were tightened until it fit. The scratch settings are back to the
  defaults.

- **2026-12-08** — Light and dark (S-064). Settings > Fonts & Themes has
  **Appearance**: Auto (default), Light or Dark, as a new segmented `Choice`
  control. `Theme` gained `light()` and `dark()`, and `Theme::default()`
  reads a process-wide flag, so the 52 places that ask for the theme as they
  draw follow without plumbing. Every window watches its own appearance, so
  Auto follows the system as it changes. Icons are tinted as assets load and
  GPUI caches them by path, so dark icons are served from `icons/dark/…`.
  Syntax colours became their own tokens (`code_keyword`, `code_string`):
  the blue accent is too dark to read as text on the dark canvas. Tests:
  WCAG contrast checks on 15 text and selection pairs in both themes, which
  caught muted sidebar text at 4.4:1 in the light theme (now `0x646b78`,
  4.8:1). A bug found in the dev app: choosing Dark in Settings redrew that
  window in the old palette, because the theme flipped in the settings
  observer, after the redraw; `update_settings` now applies it first.
  Checked in the dev app: Welcome, the workspace, the orders grid and the
  editor in dark, a live switch to Light and back, and Auto coming up dark
  at launch on a dark system. A window hidden behind another one keeps its
  old look until it is uncovered, as macOS doesn't redraw it before then.

- **2026-12-08** — Editor behaviour (S-063). Settings > Editor has
  **Uppercase keywords** (off), **Close brackets and quotes** (on), **Indent
  with tabs** (off) and **Tab width** (2). The rules live in
  `ui/components/typing.rs` and work on `EditState`, so they are unit tested
  without a window: `(` and `[` bring their closer and wrap a selection, a
  quote pairs only where a string can start (not in `don't` or inside a
  string or comment), and typing the closer steps over it. A keyword is
  uppercased when the next character ends the word, in the same change as
  that character, so one Undo takes back both; names after `.`, strings and
  comments are left alone. GPUI draws a tab character with no width of its
  own, so each line is shaped with its tabs widened to the next stop, and a
  byte-offset map keeps the caret, the selection and clicks on the text's
  own offsets. Tests: typing rules, undo, indent units and the tab map.
  Checked in the dev app: `select count(*) from orders where status =
  'paid` came out as `SELECT count(*) FROM orders WHERE status = 'paid'`, and
  Tab drew four columns wide. The scratch folder had been emptied, so the
  scratch server, profiles and dev bundle were rebuilt from the same seed.

- **2026-12-07** — Grid display options (S-062). Settings > Table has
  **Striped rows** (off), **Row numbers** (on) and **Estimate counts above**
  (100,000 rows). The grid reads them as it draws, so a change shows in every
  window at once; with numbers off the gutter shrinks to the 16-point strip
  that holds edit marks. The gutter now counts from the page's first row in
  table and query results, so page 2 starts at 1,001. A table read without a
  filter is followed by a count: `Connection::row_count` uses the planner's
  `reltuples` when it is above the setting and runs `count(*)` in a read
  transaction otherwise, and the footer reads "of 1,500" or "of about
  2,000,000". Tests: a GPUI test that the gutter follows the setting and
  counts on from the page, and a live test that a table is counted exactly
  until its estimate passes the threshold. Checked in the dev app: stripes on
  and numbers off redrew the orders grid at once; page 2 read 1,001 onward
  and "Page 2 · 500 rows of 1,500". The scratch settings are back to the
  defaults.

- **2026-12-07** — Query timeout and keep-alive (S-061). The statement
  timeout is now a process-wide value (`db::set_statement_timeout`, read as
  each read transaction starts), set from Settings at launch and whenever
  Settings changes (`observe_global`); `Connection::with_statement_timeout`
  overrides it for one handle, which the live test uses so the tests beside
  it keep 30 seconds. sqlx 0.8 has no TCP keepalive option, so keep-alive is
  a workspace task that runs `select 1` every minute while the setting is
  on. Tests: a live test that a 1-second timeout stops `pg_sleep(5)` within
  four seconds with the server's "statement timeout" message. Checked in the
  dev app: Settings opened with 25 (read back from the file), five `−`
  clicks reached 1 second, and `select pg_sleep(5)` in a query tab failed
  with "canceling statement due to statement timeout"; the scratch setting
  was put back to 30.
- **2026-12-07** — Settings window (S-060). New `settings.rs`: `Settings`
  (a GPUI global, `serde(default)` so older and newer files load) and
  `SettingsFile`, which writes `settings.json` atomically and sets a file it
  can't read aside as `settings.json.bad`. `update_settings` saves and
  redraws every window. The app now has a menu bar (app menu: Settings… ⌘,
  and Quit ⌘Q) and global `OpenSettings` and `Quit` actions. The new
  `ui/settings_window.rs` lists six panes, with search over pane names,
  setting labels and help. Settings are declared as `Item`s (pane, label,
  help, a `Toggle` or a `Number` stepper), so later stories add rows without
  new layout. General lists the query timeout and keep-alive; S-061 makes
  them take effect. Tests: save and reload, missing and unknown fields, a
  broken file set aside, every pane listed, search narrowing to General,
  Keymap or nothing, and a change saved. Checked in the dev app: Settings…
  from the menu bar, `−` saved 25 seconds to the scratch `settings.json`,
  and "alive" narrowed the list to the keep-alive row.
- **2026-12-07** — Import from a URL (S-055). New `db::url::parse` reads
  `postgres[ql]://user:password@host:port/db?…` with percent-escapes, an
  `[IPv6]` host, and `sslmode`, `sslrootcert`, `sslcert`, `sslkey`, `host`,
  `port`, `user`, `password` and `dbname`; `allow` reads as Prefer and
  `verify-ca` as Verify full. Several hosts are refused. The sheet's new
  **From URL** field fills the fields a URL names when text is pasted (more
  than one character arrives at once) or on Enter, which also reports a URL
  that doesn't read; then it empties, so a password isn't left on show. The
  password only goes to the Password field, and so to the credential store
  if saved. Tests: parser cases (full URL, short ones, IPv6 and parameters,
  each kind of mistake) and a GPUI test that typing waits, a paste fills,
  and the saved `profiles.json` has no password while the store does.
  Checked in the dev app: a typed scratch URL filled 127.0.0.1:55432 on
  Enter, and Test said "The connection works."
- **2026-12-07** — Client certificates (S-054). `ConnectExtras` gained
  `ca_file`, `cert_file` and `key_file`, passed to sqlx's `ssl_root_cert`,
  `ssl_client_cert` and `ssl_client_key` (so ⌘K's other databases use them
  too). Validation refuses a certificate without its key and files with TLS
  off. Profiles keep the paths as written (`ProfileOptions::apply` expands
  `~/`); the sheet shows **CA certificate**, **Client certificate** and
  **Client key** under TLS once a mode other than Disable is chosen, and a
  profile saved with TLS off drops them. Tests: a live test against a scratch
  cluster on port 55434 that only allows `hostssl … cert` (its own CA, a
  `localhost` server certificate, a client certificate with CN=db_connect):
  no certificate is refused, the right one signs in and `pg_stat_ssl` shows
  its DN, another CN is refused, and a lone certificate fails validation; a
  GPUI test of the files appearing with TLS, the key rule and `~/`. Checked
  in the dev app: Verify full with the scratch files on 55434 said "The
  connection works." Noted: in the background, the TLS pop-up opens with
  Space and is driven by the arrow keys; a click on it didn't open it.
- **2026-12-07** — Run on connect (S-053). `ConnectExtras.bootstrap` is run by
  the pool's `after_connect` on each session it opens, as a simple query, so
  `;`-separated statements all run; `Connection` keeps it for ⌘K's other
  databases. Because the pool retries a failing `after_connect` until it
  times out, the bootstrap first runs once on a probe session, and a refusal
  is shown as "Run on connect failed: <server message>". The profile stores
  it as `bootstrap`, and the sheet has a **Run on connect** field. Note that
  the editor's reads set their own `statement_timeout`, so a bootstrap value
  for it doesn't show there. Tests: a live test that `search_path` and
  `DateStyle` from the bootstrap are in effect for the editor's reads and for
  another database, and that a bad setting names itself; the sheet test
  saves and reloads the text. Checked in the dev app: `SET datestyle = 'ISO,
  DMY'` on the scratch "Billing staging" profile, then `show datestyle` in a
  query tab showed `ISO, DMY`.
- **2026-12-07** — Connect over SSH (S-052). New `db::ssh` on `russh`
  (with `ring`, as sqlx's TLS already uses; no aws-lc): `ssh::open` signs in
  with a password or a key file, listens on 127.0.0.1:0 and forwards each
  accepted socket through a `direct-tcpip` channel. `ConnectionConfig` gained
  `extras: ConnectExtras { ssh }`; `Connection` keeps the `Tunnel` in an
  `Arc` beside its pool, and `connect_to` (⌘K) shares it. The host key is
  checked with `check_known_hosts_path`: unknown keys fail with
  `SshError::UnknownHost { fingerprint }`, and a retry carrying that
  fingerprint as `trust` records it; a changed key fails with
  `HostKeyChanged`. The sheet has **Connect over SSH** and its fields; the
  profile stores `SshSettings` (no secret) and the SSH password or passphrase
  goes to the credential store as `profile-<id>-ssh`. An unknown key opens a
  confirmation with the fingerprint, then retries Test, Connect or the
  double-clicked profile. `DB_CONNECT_KNOWN_HOSTS` points a dev run at its
  own known_hosts. Tests: a live test through a user-level `sshd` in the
  scratch folder (unknown → trusted → read 42 → known → changed key refused),
  a GPUI test of the section's validation, saving and separate secrets, and
  redaction of the SSH password in `Debug`. Checked in the dev app: Test
  asked to trust the scratch sshd's key (fingerprint matched `ssh-keygen -l`),
  then "The connection works."; the key went to the scratch known_hosts. Not
  covered: keyboard-interactive sign-in, SSH agents and jump hosts.
- **2026-12-07** — Groups on Welcome (S-051). `ProfileOptions.group` names a
  heading; `Profiles::grouped` now returns `Heading`s: the person's groups
  first (A to Z, matched whatever their case, a blank group counting as
  none), then the environments for profiles in no group. A row in a named
  group carries its environment's word, so the environment still shows. Rows
  are two lines: the name, then `host : database`, with a "PG" badge. Search
  already matched name, host, database and user; it now matches the group
  too. Tests: grouping order and case, a blank group, host search, and the
  sheet saving a trimmed group. Checked in the dev app: "Billing staging" in
  group "Billing", and a host search narrowing and emptying the list.
- **2026-12-07** — Connection colour (S-050). The environment already serves
  as the tag and drives the write rules; a profile can now also have a
  colour, one of eight `Swatch`es or none. New per-profile settings go in
  `ProfileOptions`, flattened into the profile in `profiles.json` and
  defaulted, so older files load unchanged and an unset colour writes no key.
  The connection sheet has a Colour row under Environment; the Welcome row's
  dot and the toolbar's environment bar (tinted, with a ring) use it, and the
  environment word keeps its own colour. Tests: the colour survives
  reopening and leaves the write guard alone, and a GPUI test clicks a swatch,
  saves, and finds it on the profile and its `Target`. Checked in the dev
  app: teal on the scratch "Billing staging" profile.
- **2026-12-07** — Reconnect and Reload (S-042). **Reconnect** in ⌘P runs
  `Connection::reconnect`, a `select 1`: the pool tests each idle connection
  before lending it, so sessions the server dropped are replaced and the same
  `Connection` (and every tab holding it) works again. The toolbar says
  "Reconnecting…", then "Reconnected" for three seconds, or the error with a
  **Reconnect** button. On success the explorer re-reads its tree (keeping
  what is expanded), completion's catalog is read again, and the tab in front
  reloads. **Reload** (⌘R, offered when a table tab is in front) reads the
  page on screen again with its filters and sort, or the read that failed;
  pending edits keep it from replacing their rows. A live test names its
  session with `application_name`, ends it from a second connection, and
  checks that `reconnect` and a read then work. Checked in the dev app: after
  restarting the scratch server, Reconnect kept both tabs, and Reload read the
  orders page again.
- **2026-12-07** — Create a database from ⌘K (S-041). The palette can offer
  **New…** beside **Open** (`with_new_item`); pressing it turns the field into
  "Name of the new database" with a hint, and Enter (or **Create**) emits
  `PaletteEvent::Create`. `Connection::create_database` runs
  `create database "name"` outside a transaction, as PostgreSQL requires. The
  workspace follows the environment's write guard: local creates at once,
  staging and unlocked production ask through the confirmation modal with the
  exact statement, locked production refuses in the picker. Once created it
  opens like any ⌘K choice; a failure brings the picker back with the
  server's message. `TextField::set_placeholder` is new. Tests: the quoted
  statement, a GPUI test of New… then a name then Enter, and a live test that
  creates a database, connects to it, gets "already exists" the second time,
  and drops it. On macOS, staging asked, then `app_check_db` opened in a new
  window (dropped afterwards).

- **2026-12-07** — See and stop running queries (S-040). `Connection::sessions`
  reads `pg_stat_activity` (client backends other than the one asking) and
  `Connection::terminate` calls `pg_terminate_backend`, both through the
  read-only statement runner. **Show Process List** in ⌘P opens a sheet with
  the sessions in a grid, **Refresh** (⌘R), **Kill…** for the selected row,
  and **Dismiss** (Esc). Kill goes through the confirmation modal, which
  names the session, what it runs and the exact statement. Tests: the
  confirmation text, a GPUI test that Kill needs a selection and hands on its
  session, and a live test that a `pg_sleep` from another connection is
  listed, ends when killed, and reports "already ended" the second time. On
  macOS a scratch `psql` sleeper showed up and Kill ended it.

- **2026-12-07** — Search within results (S-037). A search button in the query
  footer opens a field; each keystroke finds the text in every row read
  (`grid::find_cells`, case-insensitive, row by row, NULL never matching).
  The grid tints matching cells on its page; "n of m" counts them; Enter or ›
  steps to the next (‹ the previous), wrapping, and turns to the page that
  holds it before selecting and revealing the cell. Escape or the button
  closes it and clears the tint. Tests: matching, and a GPUI test that steps
  through three matches on two pages and wraps. On macOS, "150" in a
  1,500-row series found 3 and the second Enter showed 1150 on rows 901–1,200.

- **2026-12-07** — Chart a result (S-036). The results switch is now Data /
  Message / Chart. Chart shows chips for the x column (it starts on the first
  column that isn't numbers), the y columns (any column whose values are
  mostly numbers, each in its series colour), and Line / Bar, then plots
  every row read on a GPUI `canvas`: gridlines, bars from zero or lines that
  break at gaps, the y-axis labelled on the left (`1.02M`) and the first and
  last x labels below. The public `chart` module builds the series and counts
  values that aren't finite numbers; the view says how many were skipped.
  With no y column picked it says "Pick a y-axis column to draw a chart."
  Tests: series building, skipping and bounds, numeric detection, axis
  labels, and a GPUI test of the empty state, picking y columns and Bar. On
  macOS, orders by status drew four bars.

- **2026-12-07** — Build a filter from several conditions (S-035). The filter
  bar already had rows with an on/off box, column, operator, value and − / +.
  New: ⌘I adds a row after the focused one (same column), ⌘B turns the
  focused row on or off, ⌘↵ applies; and a **raw SQL** operator whose value
  is a condition used as written, in brackets, with no column picker.
  `where_clause` joins enabled rows with AND, keeps typed values as numbered
  parameters, and skips an empty raw row. The operator list now fits all 13
  operators. Tests: the WHERE built from typed and raw rows, a GPUI test of
  ⌘I, ⌘B, a raw row and ⌘↵, and a live test that `id > 3` and a raw `or`
  combine correctly and that a raw condition can't write. On macOS the
  operator list showed "raw SQL" at the end.

- **2026-12-07** — Beautify SQL (S-034). `sql::format` re-spaces the lexer's
  tokens: keywords upper-cased, operator characters that touched kept as one
  (`::`, `->>`), clauses on their own lines, SELECT and SET lists one item per
  line, `AND`/`OR` indented under WHERE and HAVING (not BETWEEN's `AND`),
  `(SELECT …)` and `WITH x AS (…)` indented as blocks, a blank line between
  statements, and a line comment always ending its line. It never joins two
  pieces into `--` or `/*`. ⌘I in a query tab, or **Beautify SQL** in ⌘P,
  formats the selection or the whole text as one undo step. Tests: eight
  samples keep every token and format to themselves again, layouts for
  clauses, joins, casts, signs, subqueries and comments, and a GPUI test of
  ⌘I then ⌘Z. On macOS, ⌘P → Beautify SQL laid out four statements.

- **2026-12-07** — Page through SQL editor results (S-033). The query tab
  keeps every row read (up to the editor's limit) and hands the grid one
  300-row page; the footer shows "Rows 301–600 of 1,500" (a `+` when the limit
  cut it short) with **Prev** and **Next**. The paging math lives in the
  public `result_pages` module. Exporting a query's results now takes
  `QueryView::result_rows`, every row read, not the grid's page. Tests: page
  ranges and labels, a GPUI test that pages a 1,500-row result and stops at
  the last page, and a live test that reads a 1,500-row series whole and
  checks each page's first row. On macOS, Next moved from 1–300 to 301–600.
  The row number gutter restarts at 1 on each page (noted in the backlog).

- **2026-12-07** — Set a row limit for the editor (S-032). A **Limit** pop-up
  beside the caret readout offers No limit, 100, 1,000 (default) and 10,000
  rows. The limit caps how many rows are read from a result; the SQL is never
  rewritten, so a statement's own `LIMIT` stands and isn't reported as cut
  off. The choice is saved as `query_row_limit` in `workspace.json` (0 for
  none) and given to every open query tab. Tests: the saved values, a GPUI
  test that picks 100 rows from the pop-up, and a live test of a 500-row
  series read at 100, with its own `LIMIT 5`, and with no limit.

- **2026-12-07** — See every statement's outcome in Message (S-031). `run_read`
  records a `StatementOutcome` per statement sent (SQL, rows returned or
  changed, time, error) on both `QueryOutcome` and `QueryError`. The query tab
  keeps a line per statement, adding "Not run" for those after a failure, a
  locked write or a declined one, and its footer gained a **Data / Message**
  switch. Chart joins the switch with S-036. Tests: `message_lines` (rows,
  rows changed, OK, the error, Not run) and a live test that a failing second
  statement reports two steps with its error. On macOS, three statements with
  a missing table in the middle showed 2 rows, the error and Not run.

- **2026-12-07** — Run all statements or only the current one (S-030). The
  query bar's two run buttons became one split button: **Run current ⌘↵** and
  a chevron whose menu lists Run Current Statement (⌘↵) and Run All
  Statements (⇧⌘↵). `Button` gained `join(Join::Left | Join::Right)` for the
  halves (square inner corners, a seam line) and a trailing `icon`. Finding
  the statement under the caret was already done by `sql::statement_at`; a
  new test covers `;` inside a string, a comment, a dollar-quoted body and a
  quoted name. Tests: that lexer test and a GPUI test that clicks the chevron
  then Run All Statements. On macOS the menu opened under the chevron.

- **2026-12-07** — Choose the columns to show (S-028). ⌥⌘F, the footer's
  **Columns** button, or "Show or Hide Columns…" in ⌘P opens a checklist above
  the footer: "n of m shown", **Show all**, **Hide all**, and a box per column.
  Hidden columns are left out of the SELECT (`table_page_showing` with a
  `PageRequest`), but filters and sorting can still use them, and `TablePage`
  now carries every column for the filter bar and the checklist. Primary-key
  columns are always read and their boxes are disabled: edits find rows by the
  whole key. The choice is saved per connection, database and table in
  `workspace.json` (`hidden_columns`) and restored before the first read; the
  footer shows "Columns (n hidden)". Pending edits block the change, as for
  filters. Tests: toggling and Hide all helpers, saving per table, a GPUI test
  of ⌥⌘F, a click on a box, Hide all and Show all, and a live test that hidden
  columns are not read but still filter and sort. On macOS, a saved hidden
  `placed_at` stayed hidden after a restart with `id` kept. A background click
  can't reach a deferred overlay, so the GPUI test covers the clicks.
  The disabled checkbox now draws its tick.

- **2026-12-07** — Jump to a column (S-027). ⌘L opens the palette with the
  front grid's columns (table tab or query results), each with its type and a
  column icon, filtering as you type. Choosing one selects it in the current
  row (the first, when none is) and scrolls sideways just enough to show it,
  through the same `revealed_offset` the arrow keys use; focus goes back to
  the grid. ⌘P lists "Jump to Column…" with ⌘L when a grid has columns.
  Tests: a GPUI test that jumping to the off-screen column scrolls by
  `revealed_offset` (to the pixel) and keeps the selected row, and the column
  list's filtering. On macOS, "plac" found `placed_at` and Enter selected it.

- **2026-12-07** — Switch connections with ⌘⇧K (S-026). ⌘⇧K, which used to
  bring up the Welcome window, now opens a palette of saved connections,
  grouped by environment like the Welcome list, each with its environment's
  colour dot and `database on host` (or "This window"). Choosing one brings
  forward the window it's open in, or connects with its saved password and
  opens a new window, the palette saying "Connecting…" or why it couldn't. A
  profile for this window's database under another environment or TLS mode
  is refused there, since one window holds one database. ⌘P lists "Open
  Connection…" with ⇧⌘K. The palettes now track which one is open
  (`PaletteKind`), so each shortcut closes its own and replaces another. Tests:
  the list's order, colours and "This window"; a profile's target and that a
  password is only read when kept. On macOS, Scratch postgres opened a Local
  window, choosing it again focused that window, and Billing prod said it
  clashed with this window. Also fixed a race in the S-022 schema pop-up test:
  the real schema read could land after the test's schemas.

- **2026-12-07** — Open Anything (S-025). ⌘P's list now holds the server's
  other databases too, read fresh each time it opens and added when they
  arrive, between tables and saved queries; choosing one opens it as ⌘K does,
  with the palette staying up to say "Opening…" or why it couldn't. Results
  are grouped tables, databases, saved queries, then commands (with their
  shortcuts), best match first in each group. Views and materialized views
  still show the table icon in the palette: the completion catalog it lists
  from doesn't record a relation's kind. Tests: one list ranking all four
  kinds with shortcuts and icons, and the current database left out. On
  macOS, the palette listed `postgres` under Databases and ranked `orders`
  first for "ord".

- **2026-12-07** — Follow a foreign key (S-024). A table tab reads its
  one-column foreign keys with its first page (`Connection::foreign_keys`);
  their cells, when they hold a saved value, show a → that opens the
  referenced table in a kept tab, on its Data pane, filtered to `target =
  value`. The filter appears as a row in the bar (rows given before the
  columns are known wait for them), and the filtered read starts before the
  tab comes forward, so the whole table is never read first. Pending edits
  there keep their rows, as for any filter. Keys over several columns aren't
  followed. Tests: a live test that lists `orders.customer_id` →
  `customers.id` (and skips a two-column key) and reads customer 2; a GPUI
  test that only non-NULL key cells get an arrow and clicking it follows
  without selecting; the filter bar waiting for columns. On macOS, order 3's
  arrow opened customers showing Customer 4 with `id = 4` applied.

- **2026-12-07** — Sidebar search and history by day (S-023). Each sidebar tab
  has its own search field under the tabs. Items lists only matching tables,
  views and functions, opening their schema and Functions group (schemas with
  no match are left out); Queries matches a saved query's name or SQL; History
  matches the SQL. A search needs every word, ignoring case. History is grouped
  under Today, Yesterday or the date, each run showing its local time
  (`HH:MM`), its outcome and its SQL coloured like the editor; it now uses a
  variable-height list so headings fit. Local dates come from `jiff` (the
  system time zone). Tests: the word matcher, saved-query search by name and
  SQL, local times, day names and headings. On macOS, with seeded history over
  four days, all three searches narrowed their lists.

- **2026-12-06** — Schema pop-up in the sidebar footer (S-022). Beside the
  database name, a pop-up lists All Schemas and then each schema; it opens
  upward and closes on a click elsewhere. Choosing a schema lists only its
  objects, one level up and without its row; All Schemas lists them all
  again. The choice is saved per connection and database in the workspace
  file and restored at launch; a saved schema that no longer exists lists them
  all. Tests: which schemas are shown, the saved choice surviving a reopen per
  database, and a GPUI test that clicks through the pop-up. On macOS, a saved
  choice restored the tree to one schema. Choosing from the open list could not
  be clicked there, because background clicks reach an open overlay at
  (-1, -1), so the GPUI test covers it.

- **2026-12-06** — Preview tabs (S-021). A single click on a table in the tree
  shows it in one preview tab, its title in italics; the next single click
  replaces that tab in place (and drops its view) instead of adding one. A
  table that already has a tab is just brought forward. A double-click in the
  tree, a double-click on the tab, or an edit in its grid keeps it as an
  ordinary tab, so pending edits are never replaced. The palette's Open Table,
  back / forward, and tabs restored at launch open kept tabs. The rules live
  in `OpenTabs` (plain data): 3 unit tests, and a GPUI test that an edit keeps
  a preview; driven on macOS: invoices then order_items in one italic tab,
  double-clicks keeping each.

- **2026-12-06** — The sidebar tree (S-020). A schema lists tables, views and
  materialized views, each with its own icon (views and materialized views also
  say so), then a Functions group with a count. A relation's chevron shows its
  columns with their types and a key on the primary key, without opening it;
  clicking the name still opens it. Tables are now read from `pg_class`, as
  `information_schema.tables` leaves materialized views out, and a
  materialized view's Structure reads its columns. Functions and procedures
  come from `pg_proc`, leaving out aggregates, window functions and extension
  members; their arguments show only to tell overloads apart, since the
  sidebar is narrow, and they can't be opened yet. ListRow gained a
  disclosure chevron that toggles apart from the row's click. 2 unit tests, a
  live test; driven on macOS with a throwaway schema, since dropped.

- **2026-12-06** — Add or drop an index (S-015); M2 is done. **+ Index** opens an
  editor under the Index grid (columns, name, unique, method, condition), and
  Enter or **Commit…** asks to run `create [unique] index … using … (…) [where
  …]`; left blank, the name is made from the table and columns (`_idx`, or
  `_key` when unique). Clicking an index selects it for **Drop Index…**, which
  asks to run `drop index`; an index that backs a constraint (a primary key)
  can't be dropped on its own, and the view says which constraint to drop
  instead. Both go through the same confirmation as column changes, always,
  and the grid reads the indexes again after. Known gaps: columns are names,
  not expressions, and the index is built inside the transaction, not
  `CONCURRENTLY`, so it blocks writes to the table while it builds. 2 unit
  tests, 2 GPUI tests, a live test; driven on macOS: added `orders_status_idx`,
  was refused dropping `orders_pkey`, dropped `orders_status_idx`.

- **2026-12-06** — Add or change a column (S-014). Clicking a column in the
  Structure view opens an editor under the grid (name, type, nullable,
  default, comment), and **+ Column** opens it empty. Enter or **Commit…**
  builds the `ALTER TABLE` statements for the fields that changed (type,
  nullability, default and comment under the old name, the rename last; a new
  column is one `add column` and its comment) and always asks first, in any
  environment; a locked production window shows them without running. They
  run in one transaction, each as one prepared statement, so a failure (NOT
  NULL over existing NULLs) leaves the table as it was, and a `;` typed into
  the type can't run a second statement. Names are quoted; the type and the
  default are SQL as typed. 5 unit tests, 2 GPUI tests, a live test; driven on
  macOS: a comment on `orders.total`, confirmed, then removed with psql.

- **2026-12-06** — A table's structure (S-010 to S-013). The footer's Data /
  Structure / Index control and a DDL button switch a table tab between four
  views; each reads the catalog in a read-only transaction when it comes to the
  front, and Data keeps its rows, selection and pending edits meanwhile.
  **Structure** lists every column (type, nullability, default, foreign key,
  check, comment) under primary-key chips and a column search. **Index** lists
  each index (algorithm, uniqueness, columns, condition, include list,
  storage, comment), the primary key first. **DDL** shows the CREATE script
  assembled from the catalog (owned sequences, columns, constraints, indexes no
  constraint covers), highlighted and numbered, with Copy and the planner's row
  estimate. **Checks** and **Triggers** open as panels under Index and
  Structure. Unit and GPUI tests, plus live tests that match `orders` against
  the catalog and recreate it from the script elsewhere; driven on macOS:
  orders' Structure, Index, Checks and DDL. Known gap: the script names types
  and referenced tables as PostgreSQL prints them for the current search path,
  so a type or table outside it is schema-qualified and one inside it is not.

- **2026-12-06** — Cancel a running query (S-008); M1 is done. The query tab
  already stopped a run with ⌘. and a Cancel button; now the run button itself
  turns into Cancel while a run is going (Run all is disabled beside it). A
  table tab's read can be cancelled too: ⌘. (Ctrl+. elsewhere), a Cancel
  button in the footer while a page loads, or one under "Loading …" on the
  first read. The server read stops at once, the rows already shown stay, and
  a muted banner says "Loading cancelled." with Retry, which reads that page
  again. "Cancel Query" is in the command palette while something runs. 1 GPUI
  test; the live cancel test now asserts the server stops within a second;
  driven on macOS: `select pg_sleep(30)`, Cancel, "Query cancelled".

- **2026-12-06** — Edit fields in the inspector (S-007). On a table that can be
  edited, each inspector value sits in a box under its name and type; clicking
  it opens an editor there with the value selected. Enter, or clicking away,
  keeps what was typed as a pending edit of that cell, the same edit the grid
  makes, so a grid edit and an inspector edit of one cell are one change, and
  typing the value read back drops it. Esc puts the value back. With several
  rows selected, a field they disagree on opens empty with "Multiple values"
  and sets every selected row, skipping rows to delete; a box left as it opened
  changes nothing. A field with a pending edit is tinted amber, as its cell is.
  Query results, views, and keyless tables keep plain values. 2 GPUI tests;
  driven on macOS: editing notes in the inspector, Review, Discard.

- **2026-12-06** — Set a cell to NULL or its default (S-006). ⌥⌫ sets the
  selected cell to NULL and ⌥⇧⌫ to its column's default (Alt+Backspace and
  Alt+Shift+Backspace elsewhere), also as "Set Cell to NULL" and "Set Cell to
  Default" in the command palette; with rows selected, that column of each, and
  rows to delete are skipped. A pending edit is now NULL, DEFAULT, or text, so
  the text "NULL" stays text. Commits write `null` and `default` as keywords,
  never as bound values: `set "note" = null, "status" = default`, and an
  added row's NULL cell goes into its `INSERT` as `null` while a DEFAULT one is
  left out. The cell draws a muted NULL or italic DEFAULT with the pending
  tint; Enter and Enter on it keeps it as it is rather than an empty string.
  4 unit tests, 2 GPUI tests, and the live test extended (a default filled in
  by the server, NULL, and the text "NULL"); driven on macOS: ⌥⌫ and ⌥⇧⌫ on
  products, Review, Discard.

- **2026-12-06** — Delete rows (S-005). Delete or Backspace marks the selected rows
  (Space, ⌘-click), or the current one, for deletion: struck through on red with
  a red dot in the gutter, and each counts as one change. Delete again on rows
  that are all marked takes the mark off. A marked row's cell edits are dropped
  and it can't be edited (Enter says how to keep it); an added row is removed
  outright. A commit runs the updates, then one `DELETE … WHERE key IN (…)` (a
  row comparison for a composite key), then the inserts, so a row can be
  deleted and one with its key added in one commit; the delete must remove
  exactly the rows it names, or nothing is saved ("1 of the 2 rows to delete no
  longer exist"). Added and deleted rows keep their tint under the pointer. The
  confirmation now counts statements, not rows. 6 unit tests, 2 GPUI tests, and
  the live test extended (a missing key refusing the delete; delete and insert
  in one commit); driven on macOS: marking two rows, Review, unmarking one,
  Discard.

- **2026-12-06** — Add a row (S-004). ⌘I or **+ Row** (in the footer, by the
  pager) adds an empty row after the others and edits its first column outside
  the key, which usually fills itself in. The row is tinted green with a `+` in
  the gutter, its untouched cells say DEFAULT, and it counts as one change. A
  commit sends updates and then one `INSERT` per added row naming only the
  filled columns (`default values` when none are), so serial keys and column
  defaults apply; it all runs in the same single transaction. Discard drops
  added rows, and a selection on one. `db/write.rs` now builds a
  `TableChanges` (updates and inserts) into one list of statements that both the
  commit and the Review preview come from. 4 unit tests, 1 GPUI test, and the
  live test extended (generated keys, defaults, explicit NULL, a NOT NULL
  failure rolling back the row before it); driven on macOS: ⌘I, Tab across
  columns, Commit through the staging modal, and the new row read back as id 61.

- **2026-12-06** — Review pending edits (S-003). Review in the pending bar opens the
  confirmation modal with every statement a commit runs, on any connection: on a
  locked production window too, where the verb is held back with the reason. The
  preview is made from the statement that is sent, each `$n::text` parameter
  replaced in one pass by its quoted value (`'O''Brien'::text`, `null::integer`),
  so it can't differ from what runs and a value that looks like a parameter stays
  as typed. Every confirmation now draws its statements as highlighted SQL (the
  editor's colours, via `sql_highlights`) and can offer Copy, which puts the
  statements on the clipboard ready to run; the editor's held writes offer it too.
  Tab visits Copy, Cancel, and the verb only when it can be pressed. 3 unit tests
  and 3 GPUI tests; driven on macOS: Review, Copy (checked on the clipboard),
  Cancel keeping the edits, Discard.

- **2026-12-06** — Commit or discard edits (S-002). With pending edits a 32px bar
  above the footer counts them, with Discard (⌘⇧⌫) and Commit (⌘S, which keeps an
  open editor's value first). Each changed row becomes one `UPDATE … SET … WHERE
  key = …` with every value bound as text and cast to the column's own type
  (`$1::text::integer`, enums, arrays, NULL), all in one transaction that commits
  only if each statement changed exactly one row. A failure writes nothing,
  keeps the edits, and the bar gives the server's reason ("Nothing was saved:
  invalid input syntax for type numeric"); a vanished row is named by its key.
  Local connections commit at once; staging and unlocked production show the
  confirmation modal with every statement, values written in, and a verb naming
  the database ("Commit to billing"); locked production disables Commit and
  says to unlock. After a commit the page is read again. Sorting, filtering and
  paging are refused while edits are pending. New: `db/write.rs`,
  `DbError::Refused`, and a test-only `Connection::unconnected`. 6 unit tests, 4
  GPUI tests, and a live test (typed values, rollback of every row on one bad
  value, a missing row); driven on macOS against the staging-tagged scratch
  connection: commit through the modal, a refused value, the sort guard, and
  Discard.

- **2026-12-06** — Edit a cell (S-001 in [docs/STORIES.md](docs/STORIES.md)). In a
  table whose primary key identifies its rows, Enter or a double-click opens an
  editor in the selected cell with the value selected. Enter or Tab keeps the new
  value as a pending edit (Tab moves right, ↑ and ↓ keep it and move), a click
  elsewhere keeps it too, and Esc reverts. A pending cell is amber with a 1px
  ring and a corner mark, its row has a dot in the gutter, the inspector and the
  copies show the new value, and the footer counts "N changes". Each edit records
  the table, the row's key as read, the column, and the old and new values;
  editing back to the read value drops it, and an untouched NULL stays NULL.
  Nothing reaches the server: commit is S-002. Query results, views and keyless
  tables stay read-only, and Enter there says why in the footer; a double-click
  there still opens the cell viewer. New: `grid/edits.rs` and an inline mode for
  `TextField`. 7 unit tests and 6 GPUI tests (one proved to fail without the
  double-click focus fix); driven on macOS against the scratch server, which still
  holds the original value.

- **2026-12-05** — Arrow keys scroll the grid sideways. ← and → (and every
  other move) now scroll the header and rows together, as little as needed, to
  keep the selected cell in view: a column wider than the view shows its left
  edge, and the first column brings the row numbers back. Query results had no
  sideways scroll handle at all; every grid now has one, and a focused table
  header uses the same reveal. 2 new unit tests (the offset arithmetic, and the
  keys on query results in GPUI's harness); driven on macOS against PostgreSQL
  16 with a 10-column query. No database code changed, so the live suite
  wasn't rerun.
- **2026-12-05** — Inspector for several rows. With two or more rows selected
  (Space or ⌘-click), the inspector describes them together, as Finder's Get
  Info does: the header says "2 rows", a value they all share is shown, and a
  field where they differ reads "Multiple values · 2 distinct" (NULL counts as
  one value). One selected row, or none, still shows the current row; Esc goes
  back to it. Field search and clicking a field work as before. 3 new unit
  tests, one selecting rows with the keys in GPUI's harness; driven on macOS
  against PostgreSQL 16. No database code changed, so the live suite wasn't
  rerun.
- **2026-12-05** — ⌘K opens a database. ⌘K, the database name in the sidebar
  footer, or Open Database… in the palette lists the databases on this server
  that the user may connect to (`pg_database`: connectable, not templates,
  `has_database_privilege(…, 'CONNECT')`), with "This window" on the current
  one. Enter opens the choice in its own window with the same user, password,
  TLS mode and environment (`Connection::connect_to` reuses the pool's connect
  options, so the Keychain isn't read again), or brings forward the window it's
  already open in. While it connects the list says "Opening analytics…"; a
  refusal stays there in red. The palette gained a general note line and
  replaceable items for this. Window titles now name the database too ("Billing
  staging · analytics — DB Connect"). Also fixed: palette row icons never drew
  (GPUI paints an SVG only with a text colour), and the cell viewer painted over
  the palette, export sheet and confirmation; it now shows only while the grid
  has focus, like Quick Look, and comes back when they close. 1 unit and 1 live
  test; driven on macOS against PostgreSQL 16 with a second database.
- **2026-12-05** — Grid row selection and copy. In a table or a query's results,
  Space selects the current row and again unselects it; ⌘-click does the same
  with the mouse, so several rows can be picked. Selected rows take the
  selected-row tint and accent bar, and the footer counts them ("2 of 2 rows
  selected"). ⌘⇧C, or "Copy Rows as CSV" in the palette, copies them as CSV
  with a header line (the current row when none are selected); ⌘C copies them
  tab-separated for a spreadsheet, and still copies one cell when none are
  selected. Quoting matches the export sheet's CSV (`csv_field`), so NULL is
  an empty field and empty text is `""`. Esc clears them once the cell viewer
  is closed. 3 new unit tests, one driving the keys in GPUI's harness; driven on
  macOS against PostgreSQL 16 (the copied CSV checked from the clipboard). The
  inspector still shows one row when several are selected.
- **2026-12-05** — Confirmation modal (design.md §9). One modal (`src/ui/confirm.rs`)
  now asks before anything that can't be taken back: a write held on staging or
  unlocked production (replacing the inline panel), Clear in the History tab (it
  had no confirmation), deleting a saved query and deleting a connection profile
  (both were a two-step "Confirm delete" button). It says what will happen, names
  the environment, lists every statement still to run for a write, and confirms
  with a verb: Run on billing, Clear 3 runs, Delete query, Delete connection.
  Nothing inside is focused when it opens, so an Enter meant for the editor can't
  confirm; Tab moves between Cancel and the verb and stays inside; Esc cancels and
  focus goes back. `Button` gained `track_focus` so the modal can move focus
  between its buttons. 5 new unit tests; all four flows driven on macOS with the
  mouse and the keyboard against PostgreSQL 16 and a scratch data folder.
- **2026-12-05** — Export sheet. ⇧⌘E, the toolbar's export button, or Export… in
  the palette opens a sheet: on the left, Current view (the front table with its
  filters and sort, or a query tab's shown rows) or a tree of schemas and tables
  with tri-state checkboxes; on the right, CSV, JSON, SQL or XLSX and their
  options. Export… asks where with the system save panel (a folder for several
  CSVs), then streams every row from the server in a read-only transaction with
  no statement timeout, writing as rows arrive (XLSX in constant-memory mode),
  with a live row count and Cancel. Files are written as `.part` and renamed when
  complete, so a cancelled or failed export leaves nothing half-written, and an
  older file of that name survives. JSON keeps numbers (every digit), booleans
  and JSON columns typed; CSV tells NULL from empty text; SQL batches rows per
  INSERT and loads back into an identical table (live-tested); XLSX names sheets
  within Excel's rules and counts rows past its limit. New: `rust_xlsxwriter`
  (MIT/Apache) and a tri-state `Checkbox` component. Also fixed: checkbox ticks
  were invisible (GPUI paints an SVG only with a text colour), including the
  connection form's Save-password box. 15 unit tests and a live test; driven on
  macOS (current view, schema tick, XLSX and CSV, save panel, the done screen).

- **2026-12-05** — Cell viewer. ⌘Y, a double-click, or "Show Cell Value" in the
  palette opens a popover under the selected cell with its whole value: JSON
  pretty-printed (keys in the server's order), long text wrapped and scrollable,
  a heading with the column, type, and line and character counts, and Copy for
  the full value. It follows the selection as the arrows move it; ⌘Y again or
  Esc closes it (Esc does its usual job when no viewer is open), and new rows
  close it. Values past 20,000 characters are cut, with a note. 3 unit tests and
  2 GPUI harness tests; driven on macOS on a `jsonb` and a long `text` column.

- **2026-12-05** — Column widths are saved between launches. When a resize
  finishes (a drag released, a key step, a fit), the table's chosen widths go into
  `workspace.json` under its database, schema and table; opening that table again,
  in this or a later launch, applies them before the rows arrive. A drag writes
  once, not per pointer move, and a press that doesn't move writes nothing. The
  200 most recently resized tables per database are kept. SQL results aren't
  saved, since their columns change per query. 2 unit tests and a GPUI harness
  test; driven across a quit and relaunch on macOS.

- **2026-12-05** — Grid column resizing. Each header has a grab strip on its
  right edge: drag it to set the width (40–1,200px), double-click it to fit the
  column to its header and values, past the usual 320px cap. ⌥⌘← / ⌥⌘→ narrow or
  widen the selected cell's column (or the focused header's) by 16px, and ⌥⌘0
  fits it. Pressing the edge never sorts the column. Widths are kept by column
  name while the tab is open, so a sort, filter, new page, or rerun keeps them;
  they aren't saved between launches. Works for table tabs and SQL results. 2 unit
  tests and 2 GPUI harness tests (a simulated drag that must not sort, widths
  surviving new rows, double-press fit, keyboard steps). Driven on macOS: drag,
  double-click fit, header sort afterwards, and ⌥⌘→ on a focused header.

- **2026-12-05** — Production safety, with writes in the SQL editor. Until now every
  statement ran read-only. Now it depends on the profile's environment: local and
  development statements run and commit, one transaction each; staging runs start
  read-only, and when PostgreSQL refuses a statement as a write (`25006`) the run
  stops there and the results area asks — "Statement 2 of 3 writes to billing",
  the statement, **Run on billing** or **Don't run**; confirming runs it and the
  rest with writes. Production windows open read-only: the environment bar says
  `READ-ONLY`, a write is refused with a note pointing at the new toolbar lock, and
  the lock (or the palette's Unlock / Lock Writes) opens writes for that window
  only, never saved; each write then asks as on staging. Locking again withdraws a
  pending confirmation. The run bar now says "1 row changed" for an update or
  delete. 4 unit tests and a live test of committed writes (a failure rolls back
  only its own statement); the existing read-only test now also checks the write
  flag. Driven on macOS against PostgreSQL 16: locked refusal, unlock, confirm
  (row changed), staging Don't run (row unchanged) and confirm.

- **2026-12-05** — Added native PostgreSQL table sorting and 1,000-row pages.
  The primary key establishes order and breaks sort ties; the pager reads one
  extra row rather than counting the table. Filters and sorts restart at page 1,
  and a failed read leaves the last successful page visible. Live checks cover
  native numeric order, NULLs, composite keys, exact boundaries, and preview-only
  tables. GPUI checks cover keyboard sorting and the unchanged SQL result cap.

- **2026-12-05** — Added Welcome with searchable profiles, recent access, and a
  connection sheet. Opening a database creates a separate workspace; reopening
  an already-connected target with the same TLS mode and environment focuses
  that window. Tabs, drafts, and history stay scoped to their target, and closing
  a workspace flushes pending saves. Observed Welcome plus a live workspace on
  macOS. Keyboard sheet flow and two-workspace restore passed in GPUI's test
  harness; native mouse interaction was not exercised.

- **2026-12-05** — Added macOS CI with disposable SCRAM, trust, and TLS fixtures;
  added explicit TLS modes to the connection form and saved profiles; added query
  cancellation and live tests for timeout, disconnect, and a least-privilege role;
  and added mouse and keyboard pane sizing with workspace persistence. The CI
  commands and all live fixtures passed locally. Interactive UI checks remain open.

- **2026-12-05** — Saved connection profiles. The connection screen now has a
  Connections column: saved profiles grouped by environment (LOCAL, DEV, STAGING,
  PROD headings, a dot in the environment's colour, the name, PG); click to load
  one into the form, double-click to connect, New for a blank form. The form adds
  a name, an environment picker (Local / Development / Staging / Production), and
  "Save password in Keychain"; Test connects and disconnects to check the
  settings; Save (or Save changes) keeps the profile; Delete asks once more. The
  password goes only to the OS credential store (`keyring` 3: Keychain on macOS)
  under `profile-<id>`; `profiles.json` holds the rest and never a password, and
  ids are never reused so a new profile can't inherit an old Keychain item. The
  last profile connected to is selected at launch, without connecting. Connected,
  the environment bar leads with the environment word in its colour and the
  profile's name; production fills the bar red; the sidebar footer dot follows.
  The separate welcome window (design.md §3) is still to come; until then this is
  the main window's connection screen. 7 unit tests and an ignored Keychain round
  trip (passed); driven in the app with an in-memory store (save, Test, connect
  to a production profile, relaunch, delete).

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
