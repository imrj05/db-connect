# DB Connect GPUI

A ground-up native GPUI rewrite of DB Connect. This repository currently contains only an application window, a sidebar, and a workspace placeholder. It cannot connect to databases, run queries, or manage data yet.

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

## Database tests

The PostgreSQL integration tests are ignored by default. Point them at a disposable database and run:

```sh
DB_HOST=127.0.0.1 DB_PORT=5432 DB_NAME=db_connect_test \
DB_USER=db_connect DB_PASSWORD=db_connect \
cargo test --test postgres -- --ignored
```

These tests connect, close, and reject a wrong password. Never point them at a database that holds data you care about.

## Next PostgreSQL milestones

1. Define and validate connection settings, with secure credential storage.
2. Connect to PostgreSQL asynchronously and surface connection errors and status.
3. Browse schemas and tables, then add a query editor and read-only results.
4. Add integration tests against a disposable PostgreSQL instance before supporting data changes.
