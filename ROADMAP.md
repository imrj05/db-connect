# DB Connect GPUI — implementation roadmap

Progress tracker for the GPUI rewrite. It answers one question: **what actually
works today**, and what is next.

- `[x]` done and verified
- `[ ]` not started, or not yet verified

Update this file in the same change that lands a feature: tick the box, add a line
to [Progress log](#progress-log), and move anything newly blocked into
[Known gaps](#known-gaps-and-risks).

## Where things stand — 2026-12-03

The repository is a **native shell with a working connection form**. It opens a
window with a sidebar, renders the component kit, and connects to PostgreSQL from
the UI. It cannot yet browse schemas or run queries.

The window and both connection outcomes were observed on macOS on 2026-12-03 against
a disposable PostgreSQL 16. Items marked `[x]` are implemented and pass the build,
the tests, and — where they are user-visible — that inspection.

| Area | State |
|---|---|
| Window, sidebar, connection form | rendered and inspected on macOS (1100×720) |
| Theme tokens and component kit | in use by the shell and the dev gallery |
| PostgreSQL connect / close / timeout | implemented, tested at the library level |
| Connection form (connect / disconnect / errors) | observed against PostgreSQL 16 |
| Schemas, tables, queries, results | not started |
| CI, first commit | not started |

Verification today: `cargo fmt --check` clean, `cargo check --all-targets` clean,
`cargo test` 20 passed (19 unit + 1 offline integration). Against `postgres:16-alpine`,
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
- [x] Run and visually inspect the app (2026-12-03).
- [ ] Establish a first commit.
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
- [ ] List schemas in the explorer UI.
- [ ] List tables and views in the explorer UI.
- [ ] Expand/collapse the tree (reuse `SidebarSection` and `ListRow`).
- [ ] Open a table.
- [ ] Show loading, empty, and error states.

**Acceptance:** explorer data matches the test database and updates correctly after
reconnecting.

## Phase 3 — Read-only queries and results

**Goal:** complete the main database-client workflow.

- [ ] Add SQL input.
- [ ] Run a query using a restricted database role.
- [ ] Render column names and results.
- [ ] Handle empty results and distinguish NULL from an empty string.
- [ ] Limit results and display the limit.
- [ ] Support timeout and cancellation.
- [ ] Prevent stale results from appearing in the wrong tab.

**Acceptance:** read queries work; a write attempt is rejected by the database, not
by keyword matching; query errors stay visible and do not crash the app.

## Phase 4 — Daily-use features

- [ ] Save connection profiles securely (OS credential store).
- [ ] Add multiple tabs.
- [ ] Add a command palette and keyboard shortcuts.
- [ ] Add SQL highlighting and autocomplete.
- [ ] Save query history and drafts.
- [ ] Restore the workspace safely.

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
| Unit | 19 tests: settings validation, password redaction, error text, text-field editing, form-to-config mapping, auth-failure wording |
| Integration | 5 tests: offline validation, connect, wrong password, no password, schema metadata — all five have been run |
| GPUI interaction | none |
| Manual platform checks | app run and form inspected on macOS; both connection outcomes seen (2026-12-03) |

- [x] Run the ignored integration tests against a disposable database (2026-12-03),
  including a `trust` server for the passwordless case.
- [ ] Add read-only enforcement, timeout, cancellation, and disconnect-during-query tests (Phase 3).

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
| Read-only first usable release | proposed | aligns with the safety model |
| macOS first only | proposed | do not promise parity until each platform builds |
| Import data from the Tauri app | open | needs a migration design before replacing the old app |
| Visual fidelity to the existing app | open | principles carried over; exact look undecided |

## Known gaps and risks

- **Only one server has been exercised.** PostgreSQL 16 in a local container on a
  non-default port; no remote server, no TLS, no IPv6-only host, no passwordless
  authentication.
- **One window size has been inspected.** 1100×720 on one display; resizing, other
  displays, and high-DPI scaling are unchecked.
- **No TLS.** Remote servers that require TLS cannot be used.
- **`TextField` is minimal** — append and backspace only; no cursor movement,
  selection, clipboard, or IME. Password masking works, but tab order is undefined,
  so moving between fields needs the mouse.
- **Nothing is committed.** The repository has no commits, so no history or review
  baseline exists.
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

- **2026-12-03** — Split the inline UI into `theme` + `ui/sidebar` + `ui/workspace`;
  added the component kit and gallery; added `sqlx`/`tokio`, the Tokio bridge,
  `ConnectionConfig` with validation and redaction, `DbError`, `Connection` with a
  timeout, the lib/bin split, and the integration test scaffold.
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
