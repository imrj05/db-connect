# DB Connect GPUI

A ground-up native GPUI rewrite of DB Connect. It currently opens a window with a sidebar and a PostgreSQL connection form that can connect and disconnect. It cannot browse schemas, run queries, or manage data yet.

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

## Layout

- `src/app.rs` — window setup.
- `src/ui/workspace.rs` — the root view: sidebar plus main content area.
- `src/ui/components/` — reusable primitives: `Panel`, `Button`, `EmptyState`, `ListRow`, `TextField`.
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

Debug builds pre-fill the connection form with the local test database
(`localhost:5432`, database `db_connect_test`, user and password `db_connect`), so
pressing Enter connects. Any field can be overridden from the environment, and
`DB_CONNECT_AUTOCONNECT` also connects on launch:

```sh
DB_CONNECT_AUTOCONNECT=1 DB_CONNECT_HOST=127.0.0.1 DB_CONNECT_PORT=55432 \
cargo run
```

The variables are `DB_CONNECT_HOST`, `DB_CONNECT_PORT`, `DB_CONNECT_DATABASE`,
`DB_CONNECT_USER`, and `DB_CONNECT_PASSWORD`. All of this is compiled out of release
builds: a shipped binary starts with an empty form, never reads these variables, and
does not contain the test values.

Query history (`history.jsonl`), the open query tabs' drafts (`drafts.json`), saved
queries (`saved_queries.json`), and the window, panels and open tabs
(`workspace.json`) are written to the app's data folder (`~/Library/Application Support/DB Connect` on
macOS). Set `DB_CONNECT_DATA_DIR` to keep a debug run's files somewhere else:

```sh
DB_CONNECT_DATA_DIR=/tmp/db-connect cargo run
```

## Database tests

The PostgreSQL integration tests are ignored by default. Point them at a disposable database and run:

A throwaway server, if you have Docker:

```sh
docker run -d --rm --name db-connect-test \
  -e POSTGRES_PASSWORD=db_connect -e POSTGRES_USER=db_connect -e POSTGRES_DB=db_connect_test \
  -p 55432:5432 postgres:16-alpine

DB_HOST=127.0.0.1 DB_PORT=55432 DB_NAME=db_connect_test \
DB_USER=db_connect DB_PASSWORD=db_connect \
cargo test --test postgres -- --ignored

docker stop db-connect-test
```

`rejects_a_wrong_password` needs a server that actually checks passwords. A server
whose `pg_hba.conf` trusts `127.0.0.1` (the Homebrew default) accepts any password, so
that test fails there by design: it asserts what the server does, not what the client
sends.

These tests connect, close, reject a wrong password, and connect without a password. The password may be left blank for servers that authenticate some other way, such as a `trust` or peer setup; `POSTGRES_HOST_AUTH_METHOD=trust` on the container above simulates that. Never point these tests at a database that holds data you care about.

## Next PostgreSQL milestones

1. Define and validate connection settings, with secure credential storage.
2. Connect to PostgreSQL asynchronously and surface connection errors and status.
3. Browse schemas and tables, then add a query editor and read-only results.
4. Add integration tests against a disposable PostgreSQL instance before supporting data changes.
