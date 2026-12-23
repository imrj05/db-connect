//! Integration tests for the SQLite layer. Each test makes its own file in
//! a temporary folder, so they need no server and run with the rest.

use std::time::Duration;

use db_connect_gpui::db::{
    cancellable_read, Access, CellValue, ConfigError, RowInsert, RowUpdate, TableChanges, Connection, ConnectionConfig, Engine, Operator, Condition,
    PageRequest, RowCount, Sort, SortDirection, TableKind, TlsMode,
};

const TIMEOUT: Duration = Duration::from_secs(5);

fn config(path: &std::path::Path) -> ConnectionConfig {
    let mut config = ConnectionConfig {
        host: String::new(),
        port: 0,
        database: path.display().to_string(),
        user: String::new(),
        password: String::new(),
        tls_mode: TlsMode::Disable,
        extras: Default::default(),
    };
    config.extras.engine = Engine::Sqlite;
    config
}

/// A file with a small shop: customers, and orders that point at them.
async fn shop() -> (tempfile::TempDir, Connection) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shop.db");
    std::fs::File::create(&path).unwrap();
    let connection = Connection::connect(config(&path), TIMEOUT).await.unwrap();
    for statement in [
        "create table customers (id integer primary key, name text not null, note blob)",
        "create table orders (id integer primary key, customer_id integer references customers(id), total real)",
        "create index orders_by_customer on orders(customer_id)",
        "create view big_orders as select * from orders where total > 50",
        "insert into customers (name, note) values ('Ada', x'cafe'), ('Grace', null), ('Linus', null)",
        "insert into orders (customer_id, total) values (1, 10.5), (1, 99), (2, 75), (3, 5)",
    ] {
        connection.execute(statement).await.unwrap();
    }
    (dir, connection)
}

#[tokio::test]
async fn a_missing_file_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let error = Connection::connect(config(&dir.path().join("nope.db")), TIMEOUT)
        .await
        .err()
        .expect("no file, no connection");
    assert!(error.to_string().contains("nope.db"), "{error}");
    assert!(!dir.path().join("nope.db").exists(), "nothing is created");
}

#[test]
fn a_file_is_all_it_needs() {
    let mut empty = config(std::path::Path::new(""));
    empty.database.clear();
    assert!(matches!(empty.validate(), Err(ConfigError::MissingFile)));
    assert!(config(std::path::Path::new("/tmp/x.db")).validate().is_ok());
}

#[tokio::test]
async fn lists_tables_and_views_in_main() {
    let (_dir, connection) = shop().await;
    assert_eq!(connection.engine(), Engine::Sqlite);
    assert_eq!(connection.schemas().await.unwrap(), vec!["main".to_string()]);
    let tables = connection.tables("main").await.unwrap();
    let names: Vec<_> = tables.iter().map(|t| (t.name.as_str(), t.kind)).collect();
    assert!(names.contains(&("customers", TableKind::BaseTable)), "{names:?}");
    assert!(names.contains(&("orders", TableKind::BaseTable)));
    assert!(names.contains(&("big_orders", TableKind::View)));
    connection.close().await;
}

#[tokio::test]
async fn reads_a_sorted_filtered_page() {
    let (_dir, connection) = shop().await;
    let sort = Sort { column: "total".into(), direction: SortDirection::Descending };
    let conditions = [Condition {
        column: "total".into(),
        operator: Operator::Greater,
        value: "6".into(),
    }];
    let (_handle, cancellation) = cancellable_read();
    let page = connection
        .table_page_showing(
            "main",
            "orders",
            PageRequest { conditions: &conditions, sort: Some(&sort), offset: 0, limit: 2, hidden: &[] },
            cancellation,
        )
        .await
        .unwrap();
    assert!(page.pageable);
    let totals: Vec<_> = page.rows.rows.iter().map(|row| row[2].clone()).collect();
    assert_eq!(totals, vec![Some("99.0".into()), Some("75.0".into())]);
    assert!(page.rows.truncated, "a third order matched");
    assert_eq!(
        connection.row_count("main", "orders", 1000).await.unwrap(),
        RowCount::Exact(4)
    );
}

#[tokio::test]
async fn shows_blobs_as_hex_and_contains_matches_text() {
    let (_dir, connection) = shop().await;
    let conditions = [Condition {
        column: "name".into(),
        operator: Operator::Contains,
        value: "a".into(),
    }];
    let (_handle, cancellation) = cancellable_read();
    let page = connection
        .table_page_showing(
            "main",
            "customers",
            PageRequest { conditions: &conditions, sort: None, offset: 0, limit: 10, hidden: &[] },
            cancellation,
        )
        .await
        .unwrap();
    let names: Vec<_> = page.rows.rows.iter().map(|row| row[1].clone().unwrap()).collect();
    assert_eq!(names, vec!["Ada", "Grace"]);
    assert_eq!(page.rows.rows[0][2].as_deref(), Some("x'CAFE'"));
    assert_eq!(page.rows.rows[1][2], None);
}

#[tokio::test]
async fn sqlite_create_table_rebuild_changes_only_the_default_for_future_rows() {
    use db_connect_gpui::db::ColumnDraft;
    let (_dir, db) = shop().await;
    db.execute(
        r#"CREATE TABLE labels (id INTEGER PRIMARY KEY, "last, first" TEXT DEFAULT 'Doe, Jane', note TEXT DEFAULT 'a,b')"#,
    )
    .await
    .unwrap();
    db.execute("INSERT INTO labels DEFAULT VALUES")
        .await
        .unwrap();
    let before = ColumnDraft::from(&db.table_structure("main", "labels").await.unwrap()[1]);
    let after = ColumnDraft {
        default: Some("'O''Brien, Sam'".into()),
        ..before.clone()
    };
    let plan = db
        .sqlite_column_plan("labels", Some(&before), Some(&after))
        .await
        .unwrap();
    assert!(plan.statements()[0].starts_with("CREATE TABLE"));
    assert_eq!(
        db.table_structure("main", "labels").await.unwrap()[1]
            .default
            .as_deref(),
        Some("'Doe, Jane'")
    );

    db.apply_sqlite_plan(plan).await.unwrap();
    db.execute("INSERT INTO labels DEFAULT VALUES")
        .await
        .unwrap();
    assert_eq!(
        page(&db, "labels").await.rows.rows,
        [
            vec![
                Some("1".into()),
                Some("Doe, Jane".into()),
                Some("a,b".into())
            ],
            vec![
                Some("2".into()),
                Some("O'Brien, Sam".into()),
                Some("a,b".into())
            ],
        ]
    );
}

#[tokio::test]
async fn describes_structure_keys_and_ddl() {
    let (_dir, connection) = shop().await;
    let columns = connection.columns("main", "orders").await.unwrap();
    assert_eq!(columns[0].name, "id");
    assert!(columns[0].primary_key);
    let keys = connection.foreign_keys("main", "orders").await.unwrap();
    assert_eq!(keys.len(), 1, "{keys:?}");
    let indexes = connection.table_indexes("main", "orders").await.unwrap();
    assert!(format!("{indexes:?}").contains("orders_by_customer"), "{indexes:?}");
    let ddl = connection.table_ddl("main", "orders").await.unwrap();
    assert!(ddl.script.to_lowercase().contains("create table orders"), "{}", ddl.script);
    assert!(ddl.script.contains("orders_by_customer"));
    let catalog = connection.catalog().await.unwrap();
    assert!(catalog.len() >= 3);
}

fn sql(text: &str) -> Vec<String> {
    vec![text.to_string()]
}

#[tokio::test]
async fn a_read_only_run_refuses_writes_and_a_write_run_commits() {
    let (_dir, connection) = shop().await;
    let insert = sql("insert into customers (name) values ('Edsger')");
    let (_handle, cancellation) = cancellable_read();
    let error = connection
        .run_cancellable(&insert, 100, cancellation, Access::ReadOnly)
        .await
        .expect_err("read-only refuses the insert");
    assert!(error.writes, "{error}");
    let count = |connection: Connection| async move {
        let outcome = connection
            .run_statements(&sql("select count(*) as n from customers"), 10)
            .await
            .unwrap();
        outcome.result.unwrap().rows[0][0].clone().unwrap()
    };
    assert_eq!(count(connection.clone()).await, "3");

    let (_handle, cancellation) = cancellable_read();
    let outcome = connection
        .run_cancellable(&insert, 100, cancellation, Access::ReadWrite)
        .await
        .unwrap();
    assert_eq!(outcome.rows_affected, 1);
    assert_eq!(count(connection.clone()).await, "4");
    // Read-only is put back on the pooled connection after a write run.
    let error = connection.run_statements(&insert, 10).await.err().unwrap();
    assert!(error.writes);
}

#[tokio::test]
async fn editor_results_have_columns_types_and_text() {
    let (_dir, connection) = shop().await;
    let outcome = connection
        .run_statements(
            &sql("select customers.id, name, note, total from customers join orders on orders.customer_id = customers.id order by orders.id"),
            2,
        )
        .await
        .unwrap();
    let rows = outcome.result.unwrap();
    let names: Vec<_> = rows.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["id", "name", "note", "total"]);
    assert_eq!(rows.rows[0], vec![Some("1".into()), Some("Ada".into()), Some("x'CAFE'".into()), Some("10.5".into())]);
    assert_eq!(rows.rows[1][3].as_deref(), Some("99.0"));
    assert!(rows.truncated, "four orders, two read");
    // No rows still has columns.
    let empty = connection
        .run_statements(&sql("select name from customers where 0"), 10)
        .await
        .unwrap()
        .result
        .unwrap();
    assert_eq!(empty.columns.len(), 1);
    assert!(empty.rows.is_empty());
}

/// A query that keeps SQLite busy for a long time.
const SLOW: &str = "with recursive n(i) as (select 1 union all select i + 1 from n) select count(*) from n";

#[tokio::test]
async fn a_slow_statement_stops_at_the_timeout() {
    let (_dir, connection) = shop().await;
    let connection = connection.with_statement_timeout(Duration::from_millis(200));
    let started = std::time::Instant::now();
    let error = connection.run_statements(&sql(SLOW), 10).await.err().unwrap();
    assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
    assert!(error.message.contains("timed out"), "{error}");
    // The connection still works.
    assert!(connection.run_statements(&sql("select 1"), 10).await.is_ok());
}

#[tokio::test]
async fn cancel_stops_a_running_statement() {
    let (_dir, connection) = shop().await;
    let (handle, cancellation) = cancellable_read();
    let run = {
        let connection = connection.clone();
        tokio::spawn(async move {
            connection
                .run_cancellable(&sql(SLOW), 10, cancellation, Access::ReadOnly)
                .await
        })
    };
    tokio::time::sleep(Duration::from_millis(150)).await;
    handle.cancel();
    let error = tokio::time::timeout(Duration::from_secs(3), run)
        .await
        .expect("stops quickly")
        .unwrap()
        .err()
        .unwrap();
    assert!(error.cancelled, "{error}");
}

fn cell(column: &str, value: Option<&str>) -> CellValue {
    CellValue { column: column.into(), sql_type: String::new(), value: value.map(str::to_string) }
}

async fn page(connection: &Connection, table: &str) -> db_connect_gpui::db::TablePage {
    let (_handle, cancellation) = cancellable_read();
    connection
        .table_page_showing(
            "main",
            table,
            PageRequest { conditions: &[], sort: None, offset: 0, limit: 50, hidden: &[] },
            cancellation,
        )
        .await
        .unwrap()
}

#[tokio::test]
async fn edits_commit_by_primary_key() {
    let (_dir, connection) = shop().await;
    // Foreign keys are on: Linus has an order, so he stays.
    let linus = TableChanges { deletes: vec![vec![cell("id", Some("3"))]], ..Default::default() };
    let error = connection.write_changes("main", "customers", &linus).await.err().unwrap();
    assert!(error.to_string().contains("FOREIGN KEY"), "{error}");
    connection.execute("insert into customers (name) values ('Temp')").await.unwrap();
    let changes = TableChanges {
        updates: vec![RowUpdate {
            key: vec![cell("id", Some("2"))],
            set: vec![cell("name", Some("Grace H.")), cell("note", None)],
            defaults: Vec::new(),
        }],
        deletes: vec![vec![cell("id", Some("4"))]],
        inserts: vec![RowInsert { values: vec![cell("name", Some("Barbara"))] }],
    };
    assert_eq!(connection.write_changes("main", "customers", &changes).await.unwrap(), 3);
    let rows = page(&connection, "customers").await.rows.rows;
    let names: Vec<_> = rows.iter().map(|row| row[1].clone().unwrap()).collect();
    assert_eq!(names, ["Ada", "Grace H.", "Linus", "Barbara"]);
}

#[tokio::test]
async fn a_table_without_a_key_is_edited_by_rowid() {
    let (_dir, connection) = shop().await;
    connection.execute("create table notes (body text)").await.unwrap();
    connection.execute("insert into notes values ('one'), ('two'), ('two')").await.unwrap();
    let before = page(&connection, "notes").await;
    assert!(before.pageable);
    assert_eq!(before.rows.columns[0].name, "rowid");
    assert!(before.rows.columns[0].primary_key);
    assert_eq!(before.rows.rows[1], vec![Some("2".into()), Some("two".into())]);

    let changes = TableChanges {
        updates: vec![RowUpdate {
            key: vec![cell("rowid", Some("2"))],
            set: vec![cell("body", Some("deux"))],
            defaults: Vec::new(),
        }],
        deletes: vec![vec![cell("rowid", Some("3"))]],
        inserts: Vec::new(),
    };
    connection.write_changes("main", "notes", &changes).await.unwrap();
    let after: Vec<_> = page(&connection, "notes").await.rows.rows.iter().map(|row| row[1].clone().unwrap()).collect();
    assert_eq!(after, ["one", "deux"], "only the duplicate that was picked changed");
}

#[tokio::test]
async fn a_missing_row_or_a_default_saves_nothing() {
    let (_dir, connection) = shop().await;
    let gone = TableChanges {
        updates: vec![
            RowUpdate { key: vec![cell("id", Some("1"))], set: vec![cell("name", Some("Changed"))], defaults: Vec::new() },
            RowUpdate { key: vec![cell("id", Some("99"))], set: vec![cell("name", Some("Nobody"))], defaults: Vec::new() },
        ],
        ..Default::default()
    };
    let error = connection.write_changes("main", "customers", &gone).await.err().unwrap();
    assert!(error.to_string().contains("no longer exists"), "{error}");
    assert_eq!(page(&connection, "customers").await.rows.rows[0][1].as_deref(), Some("Ada"), "rolled back");

    let default = TableChanges {
        updates: vec![RowUpdate { key: vec![cell("id", Some("1"))], set: Vec::new(), defaults: vec!["note".into()] }],
        ..Default::default()
    };
    let error = connection.write_changes("main", "customers", &default).await.err().unwrap();
    assert!(error.to_string().contains("default"), "{error}");
}

#[tokio::test]
async fn values_are_bound_never_pasted() {
    let (_dir, connection) = shop().await;
    let sneaky = "x'); drop table orders; --";
    let changes = TableChanges {
        inserts: vec![RowInsert { values: vec![cell("name", Some(sneaky))] }],
        ..Default::default()
    };
    connection.write_changes("main", "customers", &changes).await.unwrap();
    let rows = page(&connection, "customers").await.rows.rows;
    assert_eq!(rows.last().unwrap()[1].as_deref(), Some(sneaky));
    assert!(connection.tables("main").await.unwrap().iter().any(|t| t.name == "orders"));
}

/// Collects what an export writes.
#[derive(Default)]
struct Collected {
    columns: Vec<String>,
    rows: Vec<Vec<Option<String>>>,
}

impl db_connect_gpui::db::RowSink for Collected {
    fn columns(&mut self, columns: &[db_connect_gpui::db::Column]) -> Result<(), String> {
        self.columns = columns.iter().map(|column| column.name.clone()).collect();
        Ok(())
    }

    fn row(&mut self, values: &[Option<String>]) -> Result<(), String> {
        self.rows.push(values.to_vec());
        Ok(())
    }
}

#[tokio::test]
async fn sql_export_can_recreate_populated_and_empty_tables() {
    use db_connect_gpui::export::{self, Destination, Format, Item, Options, Source};

    let (dir, connection) = shop().await;
    connection
        .execute("create table notes (body text)")
        .await
        .unwrap();
    connection
        .execute("insert into notes values ('it''s here')")
        .await
        .unwrap();
    connection
        .execute("create table empty (id integer)")
        .await
        .unwrap();
    let path = dir.path().join("dump.sql");
    for include_create_table in [false, true] {
        let items = ["notes", "empty"].map(|name| Item::Table {
            source: Source::new("main", name),
            conditions: vec![],
            sort: None,
        });
        let (_handles, cancellations): (Vec<_>, Vec<_>) =
            items.iter().map(|_| cancellable_read()).unzip();
        export::run(
            connection.clone(),
            items.into(),
            cancellations,
            Format::Sql,
            Options {
                include_create_table,
                ..Options::default()
            },
            Destination::File(path.clone()),
            Default::default(),
        )
        .await
        .unwrap();
        let script = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            script.matches("CREATE TABLE").count(),
            if include_create_table { 2 } else { 0 }
        );
    }
    for table in ["notes", "empty"] {
        connection
            .execute(&format!("drop table {table}"))
            .await
            .unwrap();
    }
    connection
        .execute(&std::fs::read_to_string(path).unwrap())
        .await
        .unwrap();
    assert_eq!(
        connection
            .execute("delete from notes where body = 'it''s here'")
            .await
            .unwrap(),
        1
    );
    assert_eq!(connection.execute("delete from empty").await.unwrap(), 0);
}

#[tokio::test]
async fn exports_every_row_without_the_rowid() {
    let (_dir, connection) = shop().await;
    connection.execute("create table lines (body text)").await.unwrap();
    connection
        .execute("with recursive n(i) as (select 1 union all select i + 1 from n where i < 12000) insert into lines select 'line ' || i from n")
        .await
        .unwrap();
    let (_handle, cancellation) = cancellable_read();
    let mut sink = Collected::default();
    let count = connection
        .export_rows("main", "lines", &[], None, cancellation, &mut sink)
        .await
        .unwrap();
    assert_eq!(count, 12_000);
    assert_eq!(sink.columns, ["body"]);
    assert_eq!(sink.rows[11_999], vec![Some("line 12000".to_string())]);

    let (handle, cancellation) = cancellable_read();
    handle.cancel();
    let mut sink = Collected::default();
    let error = connection
        .export_rows("main", "lines", &[], None, cancellation, &mut sink)
        .await
        .err()
        .unwrap();
    assert!(matches!(error, db_connect_gpui::db::DbError::Cancelled));
}
