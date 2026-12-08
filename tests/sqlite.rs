//! Integration tests for the SQLite layer. Each test makes its own file in
//! a temporary folder, so they need no server and run with the rest.

use std::time::Duration;

use db_connect_gpui::db::{
    cancellable_read, ConfigError, Connection, ConnectionConfig, Engine, Operator, Condition,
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
