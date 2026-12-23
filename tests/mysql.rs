//! Integration tests for the MySQL layer.
//!
//! These need a disposable MySQL or MariaDB server with the seed in
//! `tests/mysql_seed.sql`, and are ignored by default. Point the variables
//! below at it, then run:
//!
//! ```sh
//! MYSQL_HOST=127.0.0.1 MYSQL_PORT=3306 MYSQL_DB=db_connect_test \
//! MYSQL_USER=db_connect MYSQL_PASSWORD=db_connect \
//! cargo test --test mysql -- --ignored
//! ```
//!
//! Tests that write make a table of their own, so they can run together.

#[path = "common/query_export.rs"]
mod query_export;

use std::time::Duration;

use db_connect_gpui::db::{
    cancellable_read, Access, CellValue, Condition, Connection, ConnectionConfig, DbError, Engine,
    Operator, PageRequest, RowCount, RowInsert, RowUpdate, Sort, SortDirection, TableChanges,
    TableKind, TablePage, TlsMode,
};

const TIMEOUT: Duration = Duration::from_secs(5);

#[tokio::test]
#[ignore = "requires a disposable MySQL server"]
async fn export_beyond_query_row_limit() {
    let db = connect().await;
    query_export::check(db).await;
}

fn config() -> ConnectionConfig {
    let variable =
        |name: &str, fallback: &str| std::env::var(name).unwrap_or_else(|_| fallback.to_string());
    let mut config = ConnectionConfig {
        host: variable("MYSQL_HOST", "127.0.0.1"),
        port: variable("MYSQL_PORT", "3306")
            .parse()
            .expect("MYSQL_PORT must be a number"),
        database: variable("MYSQL_DB", "db_connect_test"),
        user: variable("MYSQL_USER", "db_connect"),
        password: variable("MYSQL_PASSWORD", "db_connect"),
        tls_mode: TlsMode::Disable,
        extras: Default::default(),
    };
    config.extras.engine = match std::env::var("MYSQL_ENGINE").as_deref() {
        Ok("mariadb") => Engine::MariaDb,
        _ => Engine::MySql,
    };
    config
}

async fn connect() -> Connection {
    Connection::connect(config(), TIMEOUT)
        .await
        .unwrap_or_else(|error| panic!("could not connect: {error}"))
}

fn database() -> String {
    config().database
}

fn sql(text: &str) -> Vec<String> {
    vec![text.to_string()]
}

async fn page(connection: &Connection, table: &str, request: PageRequest<'_>) -> TablePage {
    let (_handle, cancellation) = cancellable_read();
    connection
        .table_page_showing(&database(), table, request, cancellation)
        .await
        .unwrap()
}

fn everything() -> PageRequest<'static> {
    PageRequest {
        conditions: &[],
        sort: None,
        offset: 0,
        limit: 100,
        hidden: &[],
    }
}

/// A table of the test's own, dropped first in case a run stopped early.
async fn scratch_table(connection: &Connection, name: &str) {
    connection
        .execute(&format!("drop table if exists {name}"))
        .await
        .unwrap();
    connection
        .execute(&format!(
            "create table {name} (id int primary key auto_increment, body varchar(50), \
             n int default 7)"
        ))
        .await
        .unwrap();
    connection
        .execute(&format!(
            "insert into {name} (body) values ('one'), ('two'), ('three')"
        ))
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "requires a disposable MySQL server"]
async fn connects_and_says_what_went_wrong() {
    let connection = connect().await;
    assert_eq!(connection.engine(), config().extras.engine);
    connection.close().await;
    assert!(connection.is_closed());

    let mut wrong_port = config();
    wrong_port.port = 1;
    let error = Connection::connect(wrong_port, TIMEOUT)
        .await
        .err()
        .unwrap();
    assert!(matches!(error, DbError::Unreachable(_)), "{error:?}");

    let mut wrong_password = config();
    wrong_password.password = "definitely-not-the-password".into();
    let error = Connection::connect(wrong_password, TIMEOUT)
        .await
        .err()
        .unwrap();
    assert!(matches!(error, DbError::Authentication(_)), "{error:?}");
}

#[tokio::test]
#[ignore = "requires a disposable MySQL server"]
async fn an_account_without_a_password_connects() {
    let admin = connect().await;
    admin
        .execute("create user if not exists 'no_password'@'%' identified by ''")
        .await
        .unwrap();
    admin
        .execute(&format!(
            "grant select on `{}`.* to 'no_password'@'%'",
            database()
        ))
        .await
        .unwrap();
    let mut config = config();
    config.user = "no_password".into();
    config.password = String::new();
    let result = Connection::connect(config, TIMEOUT).await;
    admin.execute("drop user 'no_password'@'%'").await.unwrap();
    result.unwrap_or_else(|error| panic!("{error}"));
}

#[tokio::test]
#[ignore = "requires a disposable MySQL server"]
async fn lists_the_database_its_tables_and_the_others() {
    let connection = connect().await;
    assert_eq!(connection.schemas().await.unwrap(), vec![database()]);
    let databases = connection.databases().await.unwrap();
    assert!(databases.contains(&database()) && databases.contains(&"reports".to_string()));
    assert!(
        !databases.contains(&"mysql".to_string()),
        "system databases are left out"
    );
    let tables = connection.tables(&database()).await.unwrap();
    let kinds: Vec<_> = tables.iter().map(|t| (t.name.as_str(), t.kind)).collect();
    assert!(kinds.contains(&("customers", TableKind::BaseTable)));
    assert!(kinds.contains(&("big_orders", TableKind::View)));
    let functions = connection.functions(&database()).await.unwrap();
    let names: Vec<_> = functions
        .iter()
        .map(|f| (f.name.as_str(), f.result.is_some()))
        .collect();
    assert!(names.contains(&("order_total", true)), "{names:?}");
    assert!(
        names.contains(&("recent_orders", false)),
        "a procedure returns nothing"
    );

    // ⌘K: another database on the same server.
    let reports = connection.connect_to("reports", TIMEOUT).await.unwrap();
    assert_eq!(
        reports.schemas().await.unwrap(),
        vec!["reports".to_string()]
    );
}

#[tokio::test]
#[ignore = "requires a disposable MySQL server"]
async fn a_page_reads_every_type_as_text() {
    let connection = connect().await;
    let page = page(&connection, "customers", everything()).await;
    assert!(page.pageable);
    let names: Vec<_> = page.rows.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(
        names,
        ["id", "name", "email", "joined", "credit", "avatar", "active"]
    );
    assert!(page.columns[0].primary_key);
    let ada = &page.rows.rows[0];
    assert_eq!(ada[3].as_deref(), Some("2026-01-02"), "a date");
    assert_eq!(
        ada[4].as_deref(),
        Some("12.50"),
        "a decimal keeps its scale"
    );
    assert_eq!(ada[5].as_deref(), Some("x'CAFE'"), "a blob as hex");
    assert_eq!(ada[6].as_deref(), Some("1"), "a bit as a number");
    assert_eq!(page.rows.rows[1][2], None, "NULL stays NULL");
    assert_eq!(
        connection
            .row_count(&database(), "orders", 100_000)
            .await
            .unwrap(),
        RowCount::Exact(4)
    );
}

#[tokio::test]
#[ignore = "requires a disposable MySQL server"]
async fn sorts_filters_and_pages() {
    let connection = connect().await;
    let sort = Sort {
        column: "total".into(),
        direction: SortDirection::Descending,
    };
    let conditions = [Condition {
        column: "total".into(),
        operator: Operator::Greater,
        value: "9".into(),
    }];
    let request = PageRequest {
        conditions: &conditions,
        sort: Some(&sort),
        offset: 0,
        limit: 2,
        hidden: &[],
    };
    let page = page(&connection, "orders", request).await;
    let totals: Vec<_> = page
        .rows
        .rows
        .iter()
        .map(|row| row[2].clone().unwrap())
        .collect();
    assert_eq!(totals, ["199.00", "75.25"]);
    assert!(page.rows.truncated, "10.50 is on the next page");

    let like = [Condition {
        column: "email".into(),
        operator: Operator::Contains,
        value: "linus".into(),
    }];
    let request = PageRequest {
        conditions: &like,
        ..everything()
    };
    let found = self::page(&connection, "customers", request).await;
    assert_eq!(found.rows.rows.len(), 1);
    assert_eq!(found.rows.rows[0][1].as_deref(), Some("Linus"));

    // A view has no key: a preview, not pages.
    assert!(
        !self::page(&connection, "big_orders", everything())
            .await
            .pageable
    );
}

#[tokio::test]
#[ignore = "requires a disposable MySQL or MariaDB server"]
async fn edits_columns_and_indexes_with_single_statement_ddl() {
    use db_connect_gpui::db::{mysql_alter, mysql_index, ColumnDraft, IndexDraft};

    let connection = connect().await;
    let db = database();
    let table = "ddl_roundtrip";
    scratch_table(&connection, table).await;
    assert!(connection.capabilities().alter_structure);
    let draft = ColumnDraft {
        name: "customer`name".into(),
        type_name: "varchar(32) character set utf8mb4 collate utf8mb4_bin".into(),
        nullable: false,
        default: Some("'O''Brien'".into()),
        comment: Some("customer's display name".into()),
    };
    let add = mysql_alter::alter_column(&db, table, None, &draft).unwrap();
    assert!(connection
        .run_ddl(&[add[0].clone(), add[0].clone()])
        .await
        .is_err());
    let bad = format!("{}; drop table ddl_roundtrip", add[0]);
    assert!(connection.run_ddl(&[bad]).await.is_err());
    connection.run_ddl(&add).await.unwrap();
    let columns = connection.table_structure(&db, table).await.unwrap();
    let before = columns.last().unwrap();
    let changed = ColumnDraft {
        name: "customer".into(),
        type_name: "varchar(64)".into(),
        nullable: true,
        ..ColumnDraft::from(before)
    };
    let alter = mysql_alter::alter_column(&db, table, Some(before), &changed).unwrap();
    assert_eq!(alter.len(), 1);
    assert!(alter[0].contains("collate utf8mb4_bin"), "{alter:?}");
    connection.run_ddl(&alter).await.unwrap();
    let columns = connection.table_structure(&db, table).await.unwrap();
    let after = columns.last().unwrap();
    assert_eq!(ColumnDraft::from(after), changed);
    assert_eq!(after.comment, draft.comment);
    connection
        .execute("insert into ddl_roundtrip (body) values ('four')")
        .await
        .unwrap();
    let rows = page(&connection, table, everything()).await;
    assert_eq!(rows.rows.rows.len(), 4);
    assert!(rows
        .rows
        .rows
        .iter()
        .all(|row| row[3].as_deref() == Some("O'Brien")));

    let index = IndexDraft {
        name: "by`customer".into(),
        columns: vec!["customer".into(), "id".into()],
        unique: true,
        method: "btree".into(),
        condition: None,
    };
    let create = mysql_index::create_index(&db, table, &index).unwrap();
    connection.run_ddl(&[create]).await.unwrap();
    let indexes = connection.table_indexes(&db, table).await.unwrap();
    assert!(indexes
        .iter()
        .any(|i| i.name == index.name && i.columns == index.columns && i.unique));
    let drop_index = mysql_index::drop_index(&db, table, &index.name);
    connection.run_ddl(&[drop_index]).await.unwrap();
    assert_eq!(connection.table_indexes(&db, table).await.unwrap().len(), 1);
    let drop_column = mysql_alter::drop_column(&db, table, &changed.name);
    connection.run_ddl(&[drop_column]).await.unwrap();
    assert_eq!(
        connection.table_structure(&db, table).await.unwrap().len(),
        3
    );
    connection
        .execute("drop table ddl_roundtrip")
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "requires a disposable MySQL server"]
async fn describes_structure_keys_indexes_and_ddl() {
    let connection = connect().await;
    let db = database();
    let structure = connection.table_structure(&db, "orders").await.unwrap();
    assert_eq!(structure[0].key_position, Some(1));
    assert_eq!(structure[1].foreign_keys, [format!("{db}.customers.id")]);
    let keys = connection.foreign_keys(&db, "orders").await.unwrap();
    assert_eq!(keys[0].table, "customers");
    let indexes = connection.table_indexes(&db, "orders").await.unwrap();
    let names: Vec<_> = indexes.iter().map(|index| index.name.as_str()).collect();
    assert_eq!(names[0], "PRIMARY");
    assert!(names.contains(&"orders_by_customer"), "{names:?}");
    let ddl = connection.table_ddl(&db, "orders").await.unwrap();
    assert!(
        ddl.script.starts_with("CREATE TABLE `orders`"),
        "{}",
        ddl.script
    );
    assert!(
        ddl.script.contains("CREATE TRIGGER `orders_touch`"),
        "{}",
        ddl.script
    );
    assert!(connection
        .table_ddl(&db, "big_orders")
        .await
        .unwrap()
        .script
        .contains("VIEW"));
    let checks = connection.table_checks(&db, "orders").await.unwrap();
    assert_eq!(checks[0].columns, ["total"]);
    let triggers = connection.table_triggers(&db, "orders").await.unwrap();
    assert_eq!(
        (triggers[0].timing.as_str(), triggers[0].event.as_str()),
        ("BEFORE", "UPDATE")
    );
    let catalog = connection.catalog().await.unwrap();
    assert!(catalog
        .iter()
        .any(|table| table.table == "customers" && table.columns.len() == 7));
}

#[tokio::test]
#[ignore = "requires a disposable MySQL server"]
async fn a_read_only_run_refuses_writes_ddl_and_settings() {
    let connection = connect().await;
    scratch_table(&connection, "editor_guard").await;
    for statement in [
        "insert into editor_guard (body) values ('four')",
        "create table editor_sneaky (a int)",
        "drop table editor_guard",
        "set global max_connections = 200",
    ] {
        let error = connection
            .run_statements(&sql(statement), 10)
            .await
            .err()
            .unwrap();
        assert!(error.writes, "{statement}: {error}");
    }
    let tables = connection.tables(&database()).await.unwrap();
    assert!(!tables.iter().any(|t| t.name == "editor_sneaky"));

    let (_handle, cancellation) = cancellable_read();
    let outcome = connection
        .run_cancellable(
            &sql("insert into editor_guard (body) values ('four')"),
            10,
            cancellation,
            Access::ReadWrite,
        )
        .await
        .unwrap();
    assert_eq!(outcome.rows_affected, 1);
    let count = connection
        .run_statements(&sql("select count(*) as n from editor_guard"), 10)
        .await
        .unwrap();
    assert_eq!(count.result.unwrap().rows[0][0].as_deref(), Some("4"));
    // The session went back to the pool read-write: a plain write works.
    connection.execute("drop table editor_guard").await.unwrap();
}

#[tokio::test]
#[ignore = "requires a disposable MySQL server"]
async fn editor_results_read_as_text_with_columns() {
    let connection = connect().await;
    let outcome = connection
        .run_statements(
            &sql("select id, name, avatar, active, credit, joined from customers order by id"),
            2,
        )
        .await
        .unwrap();
    let rows = outcome.result.unwrap();
    assert_eq!(rows.columns.len(), 6);
    assert_eq!(
        rows.rows[0],
        vec![
            Some("1".into()),
            Some("Ada".into()),
            Some("x'CAFE'".into()),
            Some("1".into()),
            Some("12.50".into()),
            Some("2026-01-02".into()),
        ]
    );
    assert!(rows.truncated);
    let empty = connection
        .run_statements(&sql("select name from customers where false"), 10)
        .await
        .unwrap()
        .result
        .unwrap();
    assert_eq!(empty.columns.len(), 1);
    // Two statements in one piece are refused, not run.
    assert!(connection
        .run_statements(&sql("select 1; select 2"), 10)
        .await
        .is_err());
}

#[tokio::test]
#[ignore = "requires a disposable MySQL server"]
async fn a_slow_statement_stops_at_the_timeout_and_on_cancel() {
    let connection = connect()
        .await
        .with_statement_timeout(Duration::from_secs(1));
    let started = std::time::Instant::now();
    let error = connection
        .run_statements(&sql("select sleep(5)"), 10)
        .await
        .err()
        .unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "{:?}",
        started.elapsed()
    );
    assert!(error.message.contains("timed out"), "{error}");
    assert!(connection
        .run_statements(&sql("select 1"), 10)
        .await
        .is_ok());

    let connection = connect().await;
    let (handle, cancellation) = cancellable_read();
    let run = {
        let connection = connection.clone();
        tokio::spawn(async move {
            connection
                .run_cancellable(&sql("select sleep(5)"), 10, cancellation, Access::ReadOnly)
                .await
        })
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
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
    CellValue {
        column: column.into(),
        sql_type: String::new(),
        value: value.map(str::to_string),
    }
}

#[tokio::test]
#[ignore = "requires a disposable MySQL server"]
async fn edits_commit_by_key_and_a_vanished_row_saves_nothing() {
    let connection = connect().await;
    scratch_table(&connection, "editor_edits").await;
    let changes = TableChanges {
        updates: vec![
            RowUpdate {
                key: vec![cell("id", Some("1"))],
                set: vec![cell("body", Some("It's one"))],
                defaults: Vec::new(),
            },
            // The same value again still finds its row.
            RowUpdate {
                key: vec![cell("id", Some("2"))],
                set: vec![cell("body", Some("two"))],
                defaults: vec!["n".into()],
            },
        ],
        deletes: vec![vec![cell("id", Some("3"))]],
        inserts: vec![RowInsert {
            values: vec![cell("body", Some("x'); drop table customers; --"))],
        }],
    };
    assert_eq!(
        connection
            .write_changes(&database(), "editor_edits", &changes)
            .await
            .unwrap(),
        4
    );
    let rows = page(&connection, "editor_edits", everything())
        .await
        .rows
        .rows;
    let bodies: Vec<_> = rows.iter().map(|row| row[1].clone().unwrap()).collect();
    assert_eq!(bodies, ["It's one", "two", "x'); drop table customers; --"]);
    assert_eq!(rows[1][2].as_deref(), Some("7"), "back to its default");

    let gone = TableChanges {
        updates: vec![
            RowUpdate {
                key: vec![cell("id", Some("1"))],
                set: vec![cell("body", Some("changed"))],
                defaults: Vec::new(),
            },
            RowUpdate {
                key: vec![cell("id", Some("99"))],
                set: vec![cell("body", Some("nobody"))],
                defaults: Vec::new(),
            },
        ],
        ..Default::default()
    };
    let error = connection
        .write_changes(&database(), "editor_edits", &gone)
        .await
        .err()
        .unwrap();
    assert!(error.to_string().contains("no longer exists"), "{error}");
    let rows = page(&connection, "editor_edits", everything())
        .await
        .rows
        .rows;
    assert_eq!(rows[0][1].as_deref(), Some("It's one"), "rolled back");
    connection.execute("drop table editor_edits").await.unwrap();
}

#[tokio::test]
#[ignore = "requires a disposable MySQL server"]
async fn the_process_list_shows_and_kills_a_session() {
    let connection = connect().await;
    let other = connect().await;
    let busy = {
        let other = other.clone();
        tokio::spawn(async move { other.execute("select sleep(10)").await })
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    let sessions = connection.sessions().await.unwrap();
    assert_eq!(sessions.columns[0].name, "pid");
    let sleeping = sessions
        .rows
        .iter()
        .find(|row| {
            row[8]
                .as_deref()
                .is_some_and(|query| query.contains("sleep(10)"))
        })
        .expect("the sleeping session is listed");
    let pid: i32 = sleeping[0].as_deref().unwrap().parse().unwrap();
    assert!(connection.terminate(pid).await.unwrap());
    let ended = tokio::time::timeout(Duration::from_secs(3), busy)
        .await
        .expect("killed")
        .unwrap();
    assert!(ended.is_err());
    assert!(!connection.terminate(pid).await.unwrap(), "it's gone");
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
#[ignore = "requires a disposable MySQL server"]
async fn exports_every_row_of_a_table_and_a_view() {
    let connection = connect().await;
    let (_handle, cancellation) = cancellable_read();
    let mut sink = Collected::default();
    let count = connection
        .export_rows(&database(), "customers", &[], None, cancellation, &mut sink)
        .await
        .unwrap();
    assert_eq!(count, 3);
    assert_eq!(sink.columns.len(), 7);
    assert_eq!(sink.rows[0][5].as_deref(), Some("x'CAFE'"));
    let (_handle, cancellation) = cancellable_read();
    let mut sink = Collected::default();
    let count = connection
        .export_rows(
            &database(),
            "big_orders",
            &[],
            None,
            cancellation,
            &mut sink,
        )
        .await
        .unwrap();
    assert_eq!(count, 1);
}

#[tokio::test]
#[ignore = "requires a disposable MySQL server"]
async fn sql_export_restores_tables_and_keeps_query_results_insert_only() {
    use db_connect_gpui::export::{self, Destination, Format, Item, Options, Source};

    let db = connect().await;
    let drop_tables = "drop table if exists export_data, export_empty, export_result";
    db.execute(drop_tables).await.unwrap();
    db.execute(
        "create table export_data (
        id int primary key, `a``b` text, bytes blob, flag bit(3), amount decimal(25,3),
        doubled int generated always as (id * 2) stored) charset=utf8mb4",
    )
    .await
    .unwrap();
    db.execute("create table export_empty (id int primary key)")
        .await
        .unwrap();
    db.execute("create table export_result (bytes blob)")
        .await
        .unwrap();
    db.execute(
        "insert into export_data (id,`a``b`,bytes,flag,amount) values
        (1,concat('it''s ',char(92,110,10,0),'🍵'),x'00FF',5,12345678901234567890.123),
        (2,'',x'',0,null),(3,null,null,null,null)",
    )
    .await
    .unwrap();
    let original = page(&db, "export_data", everything()).await.rows;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("dump.sql");
    let config = config();
    let restore = sqlx::mysql::MySqlConnectOptions::new()
        .host(&config.host)
        .port(config.port)
        .username(&config.user)
        .password(&config.password)
        .database(&config.database);
    let pool = sqlx::MySqlPool::connect_with(restore).await.unwrap();
    for include_create_table in [false, true] {
        let mut items = ["export_data", "export_empty"]
            .map(|name| Item::Table {
                source: Source::new(database(), name),
                conditions: vec![],
                sort: None,
            })
            .to_vec();
        let rows = db
            .run_statements(&sql("select bytes from export_data where id=1"), 10)
            .await
            .unwrap()
            .result
            .unwrap();
        items.push(Item::Rows {
            source: Source::rows("export_result"),
            rows,
        });
        let (_handles, cancellations): (Vec<_>, Vec<_>) =
            items.iter().map(|_| cancellable_read()).unzip();
        export::run(
            db.clone(),
            items,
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
        assert!(!script.contains("standard_conforming_strings"));
        assert!(script.contains("INSERT INTO `export_data` (`id`, `a``b`"));
        assert_eq!(
            script.matches("CREATE TABLE").count(),
            if include_create_table { 2 } else { 0 }
        );
        db.execute("delete from export_result").await.unwrap();
        db.execute(if include_create_table {
            "drop table export_data, export_empty"
        } else {
            "delete from export_data"
        })
        .await
        .unwrap();
        let mut conn = pool.acquire().await.unwrap();
        if include_create_table {
            sqlx::query("set session sql_mode = 'STRICT_TRANS_TABLES,NO_BACKSLASH_ESCAPES'")
                .execute(&mut *conn)
                .await
                .unwrap();
        }
        sqlx::raw_sql(&script).execute(&mut *conn).await.unwrap();
        assert_eq!(
            page(&db, "export_data", everything()).await.rows.rows,
            original.rows
        );
        assert!(page(&db, "export_empty", everything())
            .await
            .rows
            .rows
            .is_empty());
        assert_eq!(
            page(&db, "export_result", everything()).await.rows.rows,
            [vec![Some("x'00FF'".into())]]
        );
    }
    db.execute(drop_tables).await.unwrap();
}
