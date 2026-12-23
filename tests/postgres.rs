//! Integration tests for the PostgreSQL layer.
//!
//! These tests need a disposable PostgreSQL instance and are ignored by
//! default. Point the variables below at a throwaway database, then run:
//!
//! ```sh
//! DB_HOST=127.0.0.1 DB_PORT=5432 DB_NAME=db_connect_test \
//! DB_USER=db_connect DB_PASSWORD=db_connect \
//! cargo test --test postgres -- --ignored
//! ```

#[path = "common/query_export.rs"]
mod query_export;

use std::time::Duration;

use db_connect_gpui::db::ssh::{SshAuth, SshConfig, SshError};
use db_connect_gpui::db::{
    cancellable_read, Access, CellValue, Column, Condition, ConfigError, Connection,
    ConnectionConfig, DbError, ForeignKey, Operator, PageRequest, QueryError, RowInsert, RowUpdate,
    Sort, SortDirection, TableChanges, TableKind, TablePage, TlsMode,
};
use db_connect_gpui::sql::{complete, statements, Catalog};

const TIMEOUT: Duration = Duration::from_secs(5);

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL server"]
async fn export_beyond_query_row_limit() {
    use db_connect_gpui::export::{self, Destination, Format, Item, Options, Source};
    let db = connect_fixture().await;
    query_export::check(db.clone()).await;

    // A SELECT can still attempt a write. The server must refuse it.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sequence.csv");
    db.execute("create sequence db_connect_export_guard")
        .await
        .unwrap();
    let (_handle, cancellation) = cancellable_read();
    let result = export::run(
        db.clone(),
        vec![Item::Query {
            source: Source::rows("guard"),
            sql: "select nextval('db_connect_export_guard')".into(),
        }],
        vec![cancellation],
        Format::Csv,
        Options::default(),
        Destination::File(path.clone()),
        Default::default(),
    )
    .await;
    db.execute("drop sequence db_connect_export_guard")
        .await
        .unwrap();
    assert!(
        matches!(result, Err(export::Failure::Failed(message)) if message.contains("read-only"))
    );
    assert!(!path.exists());
}

fn from_env(password: &str) -> ConnectionConfig {
    let variable =
        |name: &str, fallback: &str| std::env::var(name).unwrap_or_else(|_| fallback.to_string());

    ConnectionConfig {
        host: variable("DB_HOST", "127.0.0.1"),
        port: variable("DB_PORT", "5432")
            .parse()
            .expect("DB_PORT must be a number"),
        database: variable("DB_NAME", "db_connect_test"),
        user: variable("DB_USER", "db_connect"),
        tls_mode: TlsMode::Disable,
        password: password.to_string(),
        extras: Default::default(),
    }
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn connects_and_closes() {
    let password = std::env::var("DB_PASSWORD").unwrap_or_else(|_| "db_connect".to_string());
    let connection = Connection::connect(from_env(&password), TIMEOUT)
        .await
        .unwrap_or_else(|error| panic!("could not connect: {error}"));

    assert!(!connection.is_closed());
    connection.close().await;
    assert!(connection.is_closed());
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn rejects_a_wrong_password() {
    let error = Connection::connect(from_env("definitely-not-the-password"), TIMEOUT)
        .await
        .err();

    assert!(
        matches!(&error, Some(DbError::Authentication(_))),
        "expected an authentication error, got {error:?}"
    );
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn lists_databases_and_opens_another_with_the_same_credentials() {
    let password = std::env::var("DB_PASSWORD").unwrap_or_else(|_| "db_connect".to_string());
    let config = from_env(&password);
    let connection = Connection::connect(config.clone(), TIMEOUT)
        .await
        .unwrap_or_else(|error| panic!("could not connect: {error}"));

    let databases = connection.databases().await.expect("databases");
    assert!(databases.contains(&config.database), "{databases:?}");
    assert!(
        !databases.iter().any(|name| name.starts_with("template")),
        "templates are left out: {databases:?}"
    );
    let mut sorted = databases.clone();
    sorted.sort();
    assert_eq!(databases, sorted);

    // `postgres` exists on every fresh server and allows CONNECT to PUBLIC;
    // the password and TLS mode carry over without being given again.
    let other = connection
        .connect_to("postgres", TIMEOUT)
        .await
        .unwrap_or_else(|error| panic!("could not open postgres: {error}"));
    let schemas = other.schemas().await.expect("schemas");
    assert!(schemas.contains(&"public".to_string()), "{schemas:?}");
    let name: u64 = other
        .execute("select current_database()")
        .await
        .expect("select");
    assert_eq!(name, 1);
    other.close().await;

    let missing = connection
        .connect_to("db_connect_no_such_database", TIMEOUT)
        .await
        .err();
    assert!(
        matches!(&missing, Some(DbError::Failed(_) | DbError::Unreachable(_))),
        "expected a refusal, got {missing:?}"
    );
    assert!(matches!(
        connection.connect_to(" ", TIMEOUT).await.err(),
        Some(DbError::Config(ConfigError::MissingDatabase))
    ));
    connection.close().await;
}

#[tokio::test]
async fn rejects_incomplete_settings_before_connecting() {
    let mut config = from_env("");
    config.host = "  ".to_string();

    let error = Connection::connect(config, TIMEOUT).await.err();

    assert!(
        matches!(&error, Some(DbError::Config(ConfigError::MissingHost))),
        "expected a missing-host error, got {error:?}"
    );
}

#[tokio::test]
#[ignore = "requires a PostgreSQL instance that accepts connections without a password"]
async fn connects_without_a_password() {
    let connection = Connection::connect(from_env(""), TIMEOUT)
        .await
        .unwrap_or_else(|error| panic!("could not connect without a password: {error}"));

    assert!(!connection.is_closed());
    connection.close().await;
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn lists_schemas_tables_and_views() {
    let password = std::env::var("DB_PASSWORD").unwrap_or_else(|_| "db_connect".to_string());
    let connection = Connection::connect(from_env(&password), TIMEOUT)
        .await
        .unwrap_or_else(|error| panic!("could not connect: {error}"));

    let schema = "db_connect_meta";
    connection
        .execute(&format!("drop schema if exists {schema} cascade"))
        .await
        .expect("could not clear the test schema");
    connection
        .execute(&format!("create schema {schema}"))
        .await
        .expect("could not create the test schema");
    connection
        .execute(&format!("create table {schema}.widgets (id int)"))
        .await
        .expect("could not create the test table");
    connection
        .execute(&format!(
            "create view {schema}.widget_view as select 1 as one"
        ))
        .await
        .expect("could not create the test view");

    let schemas = connection.schemas().await.expect("could not list schemas");
    assert!(schemas.iter().any(|name| name == schema));
    assert!(schemas.iter().any(|name| name == "public"));
    assert!(!schemas.iter().any(|name| name == "information_schema"));
    assert!(!schemas.iter().any(|name| name.starts_with("pg_")));

    let tables = connection
        .tables(schema)
        .await
        .expect("could not list tables");
    assert_eq!(tables.len(), 2, "got {tables:?}");
    assert!(tables
        .iter()
        .any(|table| table.name == "widgets" && table.kind == TableKind::BaseTable));
    assert!(tables
        .iter()
        .any(|table| table.name == "widget_view" && table.kind == TableKind::View));

    let missing = connection
        .tables("no_such_schema")
        .await
        .expect("could not list tables");
    assert!(missing.is_empty());

    connection
        .execute(&format!("drop schema {schema} cascade"))
        .await
        .expect("could not drop the test schema");
    connection.close().await;
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn table_checks_and_triggers_name_their_definitions() {
    let connection = connect_fixture().await;
    let schema = "DB Connect Rules";
    let q = db_connect_gpui::db::quote_ident(schema);
    connection
        .execute(&format!("drop schema if exists {q} cascade"))
        .await
        .expect("clear scratch schema");
    connection
        .execute(&format!("create schema {q}"))
        .await
        .expect("create scratch schema");

    let fixture = async {
        for sql in [
            format!(
                r#"create table {q}.products (
                    id int primary key, price numeric not null,
                    constraint products_price_check check (price >= 0),
                    constraint products_whole_row check (id < price)
                )"#
            ),
            format!(
                r#"create table {q}.orders (
                    id int primary key,
                    product_id int references {q}.products (id),
                    total numeric
                )"#
            ),
            format!(
                "create function {q}.audit_row() returns trigger language plpgsql as $$
                 begin return new; end $$"
            ),
            format!(
                "create trigger orders_audit before update on {q}.orders
                 for each row execute function {q}.audit_row()"
            ),
            format!(
                "create trigger orders_count after insert on {q}.orders
                 for each statement execute function {q}.audit_row()"
            ),
            format!(
                "create function {q}.audit_args() returns trigger language plpgsql as $$
                 begin return new; end $$"
            ),
            format!(
                "create trigger orders_args before delete on {q}.orders
                 for each row execute function {q}.audit_args('orders', 'del')"
            ),
            format!("alter table {q}.orders disable trigger orders_count"),
            format!(
                "create table {q}.events (
                    id int, placed_at timestamptz
                ) partition by range (placed_at)"
            ),
            format!(
                "create table {q}.events_2024 partition of {q}.events
                 for values from ('2024-01-01') to ('2025-01-01')"
            ),
            format!(
                "create trigger events_audit before insert on {q}.events
                 for each row execute function {q}.audit_row()"
            ),
        ] {
            connection.execute(&sql).await?;
        }
        let checks = connection.table_checks(schema, "products").await?;
        let triggers = connection.table_triggers(schema, "orders").await?;
        // The foreign key's own triggers are internal and must stay out.
        let referenced = connection.table_triggers(schema, "products").await?;
        // A partition carries a copy of its parent's trigger, not its own.
        let partition = connection.table_triggers(schema, "events_2024").await?;
        Ok::<_, DbError>((checks, triggers, referenced, partition))
    }
    .await;

    connection
        .execute(&format!("drop schema {q} cascade"))
        .await
        .expect("drop scratch schema");
    connection.close().await;

    let (checks, triggers, referenced, partition) = fixture.expect("read the rules");
    assert_eq!(
        checks
            .iter()
            .map(|check| (check.name.as_str(), &check.columns))
            .collect::<Vec<_>>(),
        [
            ("products_price_check", &vec!["price".to_string()]),
            (
                "products_whole_row",
                &vec!["id".to_string(), "price".to_string()]
            )
        ]
    );
    assert!(checks[0].definition.contains("CHECK"));
    assert!(checks[0].definition.contains("price"));

    assert!(
        referenced.is_empty(),
        "a foreign key's triggers are internal"
    );
    assert_eq!(triggers.len(), 3);
    assert_eq!(triggers[0].name, "orders_args");
    assert_eq!(triggers[0].event, "DELETE");
    assert_eq!(triggers[0].timing, "BEFORE");
    assert_eq!(
        triggers[0].statement,
        format!(r#"{q}.audit_args('orders', 'del')"#),
        "the call keeps its arguments and schema, as the definition shows"
    );
    assert!(triggers[0].enabled);

    assert_eq!(triggers[1].name, "orders_audit");
    assert_eq!(triggers[1].event, "UPDATE");
    assert_eq!(triggers[1].timing, "BEFORE");
    assert_eq!(triggers[1].statement, format!("{q}.audit_row()"));
    assert!(triggers[1]
        .definition
        .contains("CREATE TRIGGER orders_audit"));
    assert!(triggers[1].definition.contains("FOR EACH ROW"));

    assert_eq!(triggers[2].name, "orders_count");
    assert_eq!(triggers[2].event, "INSERT");
    assert_eq!(triggers[2].timing, "AFTER");
    assert!(!triggers[2].enabled, "a disabled trigger says so");
    assert!(triggers[2].definition.contains("FOR EACH STATEMENT"));

    assert!(
        partition.is_empty(),
        "a partition's copy of the parent's trigger is the parent's"
    );
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn table_ddl_recreates_orders_elsewhere() {
    let connection = connect_fixture().await;
    let schema = "DB Connect DDL";
    let copy = "DB Connect DDL Copy";
    let q = db_connect_gpui::db::quote_ident(schema);
    let q_copy = db_connect_gpui::db::quote_ident(copy);
    for sql in [
        format!("drop schema if exists {q} cascade"),
        format!("drop schema if exists {q_copy} cascade"),
        format!("create schema {q}"),
        format!("create schema {q_copy}"),
    ] {
        connection
            .execute(&sql)
            .await
            .expect("prepare scratch schemas");
    }

    let fixture = async {
        for sql in [
            format!(
                r#"create table {q}.customers (
                    id serial primary key, email text unique
                )"#
            ),
            format!(
                r#"create table {q}.orders (
                    id int generated by default as identity primary key,
                    customer_id int not null references {q}.customers (id),
                    total numeric(12,2) not null default 0,
                    tax numeric(12,2),
                    taxed_total numeric(12,2) generated always as (total + tax) stored not null,
                    placed_at timestamptz not null default now(),
                    constraint tax_within_total check (tax <= total)
                )"#
            ),
            format!("create index orders_customer_idx on {q}.orders (customer_id)"),
            format!("analyze {q}.orders"),
        ] {
            connection.execute(&sql).await?;
        }
        let ddl = connection.table_ddl(schema, "orders").await?;
        // The copy has a schema of its own, so each script names it there;
        // customers goes first, as the foreign key needs it.
        let customers = connection.table_ddl(schema, "customers").await?;
        let created = async {
            for source in [&customers.script, &ddl.script] {
                let script = source.replace(&format!("\"{schema}\""), &format!("\"{copy}\""));
                // Run it the way the SQL editor would: statement by statement.
                let statements = db_connect_gpui::sql::statements(&script)
                    .into_iter()
                    .map(|span| script[span].to_string())
                    .collect::<Vec<_>>();
                connection
                    .run_cancellable(
                        &statements,
                        1,
                        db_connect_gpui::db::cancellable_read().1,
                        Access::ReadWrite,
                    )
                    .await?;
            }
            Ok::<_, QueryError>(())
        }
        .await;
        let rebuilt_ddl = connection.table_ddl(copy, "orders").await?;
        Ok::<_, DbError>((ddl, customers, created, rebuilt_ddl))
    }
    .await;

    let (ddl, customers, created, rebuilt_ddl) = fixture.expect("write the DDL");
    created.expect("the script recreates the table");
    let original = connection.table_structure(schema, "orders").await;
    let rebuilt = connection.table_structure(copy, "orders").await;
    let original_indexes = connection.table_indexes(schema, "orders").await;
    let rebuilt_indexes = connection.table_indexes(copy, "orders").await;
    for sql in [
        format!("drop schema if exists {q} cascade"),
        format!("drop schema if exists {q_copy} cascade"),
    ] {
        connection
            .execute(&sql)
            .await
            .expect("drop scratch schemas");
    }
    connection.close().await;

    let original = original.expect("read the original");
    let rebuilt = rebuilt.expect("read the rebuilt table");
    let original_indexes = original_indexes.expect("read the original's indexes");
    let rebuilt_indexes = rebuilt_indexes.expect("read the rebuilt table's indexes");

    // A serial column's sequence is created and owned; an identity column's is
    // left to its own clause, so the script stays runnable twice.
    assert!(customers
        .script
        .contains("CREATE SEQUENCE IF NOT EXISTS \"DB Connect DDL\".customers_id_seq;"));
    assert!(customers.script.contains("OWNED BY"));
    assert!(
        !ddl.script.contains("CREATE SEQUENCE"),
        "an identity column has no sequence to create"
    );
    assert!(!rebuilt_ddl.script.contains("CREATE SEQUENCE"));
    assert!(ddl
        .script
        .contains("GENERATED ALWAYS AS ((total + tax)) STORED NOT NULL"));
    assert_eq!(
        ddl.script
            .lines()
            .filter(|line| line.contains("orders_customer_idx"))
            .count(),
        1,
        "one CREATE INDEX, with a semicolon and no double quoting"
    );
    // Defaults and references name the copy's own schema and sequence; the
    // structures themselves must read the same.
    let home = |text: &str| text.replace(copy, schema);
    let normalised = |columns: &[db_connect_gpui::db::StructureColumn]| {
        columns
            .iter()
            .map(|column| {
                (
                    column.name.clone(),
                    column.type_name.clone(),
                    column.nullable,
                    column.default.as_deref().map(home),
                    column
                        .foreign_keys
                        .iter()
                        .map(|key| home(key))
                        .collect::<Vec<_>>(),
                    column.checks.clone(),
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(normalised(&rebuilt), normalised(&original));
    assert_eq!(
        rebuilt_indexes
            .iter()
            .map(|index| (&index.name, &index.columns, index.unique))
            .collect::<Vec<_>>(),
        original_indexes
            .iter()
            .map(|index| (&index.name, &index.columns, index.unique))
            .collect::<Vec<_>>()
    );
    assert_eq!(ddl.estimated_rows, Some(0), "an analyzed, empty table");
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn table_indexes_list_orders_primary_key_and_customer_index() {
    let connection = connect_fixture().await;
    let schema = "DB Connect Indexes";
    let q = db_connect_gpui::db::quote_ident(schema);
    connection
        .execute(&format!("drop schema if exists {q} cascade"))
        .await
        .expect("clear scratch schema");
    connection
        .execute(&format!("create schema {q}"))
        .await
        .expect("create scratch schema");

    let fixture = async {
        for sql in [
            format!(
                r#"create table {q}.orders (
                    id int, customer_id int, placed_at timestamptz, total numeric(12,2),
                    primary key (id)
                )"#
            ),
            format!("create index orders_customer_idx on {q}.orders (customer_id)"),
            format!(
                "create unique index orders_recent_idx on {q}.orders (placed_at, id)
                 include (total) with (fillfactor = 70) where total > 0"
            ),
            format!("comment on index {q}.orders_customer_idx is 'Lookup by customer'"),
        ] {
            connection.execute(&sql).await?;
        }
        let indexes = connection.table_indexes(schema, "orders").await?;
        Ok::<_, DbError>(indexes)
    }
    .await;

    connection
        .execute(&format!("drop schema {q} cascade"))
        .await
        .expect("drop scratch schema");
    connection.close().await;

    let indexes = fixture.expect("read orders indexes");
    let names: Vec<_> = indexes.iter().map(|index| index.name.as_str()).collect();
    assert_eq!(
        names,
        ["orders_pkey", "orders_customer_idx", "orders_recent_idx"],
        "the primary key comes first"
    );

    let key = &indexes[0];
    assert!(key.unique);
    assert_eq!(key.columns, ["id"], "the primary key's column");

    let customer = &indexes[1];
    assert_eq!(customer.algorithm, "btree");
    assert!(!customer.unique);
    assert_eq!(customer.columns, ["customer_id"]);
    assert_eq!(customer.condition, None);
    assert!(customer.include.is_empty());
    assert_eq!(customer.comment.as_deref(), Some("Lookup by customer"));

    let recent = &indexes[2];
    assert!(recent.unique);
    assert_eq!(recent.columns, ["placed_at", "id"], "key columns in order");
    assert_eq!(recent.include, ["total"], "stored, not searched");
    assert_eq!(recent.condition.as_deref(), Some("(total > (0)::numeric)"));
    assert_eq!(recent.storage_parameters.as_deref(), Some("fillfactor=70"));
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn table_structure_matches_orders_columns_and_constraints() {
    let connection = connect_fixture().await;
    let schema = "DB Connect Structure";
    let q = db_connect_gpui::db::quote_ident(schema);
    connection
        .execute(&format!("drop schema if exists {q} cascade"))
        .await
        .expect("clear scratch schema");
    connection
        .execute(&format!("create schema {q}"))
        .await
        .expect("create scratch schema");

    let fixture = async {
        for sql in [
            format!("create domain {q}.required_text as text not null"),
            format!(
                r#"create table {q}."Customers" (
                    "Region ID" int, "Customer ID" int, "Legacy ID" int unique,
                    primary key ("Region ID", "Customer ID")
                )"#
            ),
            format!(
                r#"create table {q}.orders (
                    id int generated by default as identity,
                    region int, customer_id int, discarded text,
                    code varchar(12) default 'new',
                    total numeric(12,2) not null default 0, tax numeric(12,2),
                    taxed_total numeric(12,2) generated always as (total + tax) stored,
                    contact {q}.required_text,
                    primary key (region, id) include (code),
                    constraint b_pair foreign key (customer_id, region)
                        references {q}."Customers" ("Customer ID", "Region ID"),
                    constraint a_legacy foreign key (customer_id)
                        references {q}."Customers" ("Legacy ID"),
                    constraint b_tax check (tax <= total),
                    constraint a_total check (total >= 0)
                )"#
            ),
            format!("alter table {q}.orders drop column discarded"),
            format!("comment on column {q}.orders.code is 'Customer-facing code'"),
        ] {
            connection.execute(&sql).await?;
        }
        let columns = connection.table_structure(schema, "orders").await?;
        let reference = connection
            .run_statements(
                &[format!(
                    "select column_name,
                            case when domain_name is not null then format('%I.%I', domain_schema, domain_name)
                                 when data_type = 'character varying' then format('character varying(%s)', character_maximum_length)
                                 when data_type = 'numeric' then format('numeric(%s,%s)', numeric_precision, numeric_scale)
                                 else data_type::text end,
                            is_nullable, column_default
                     from information_schema.columns
                     where table_schema = '{schema}' and table_name = 'orders'
                     order by ordinal_position"
                )],
                20,
            )
            .await;
        let sequence = connection.table_structure(schema, "orders_id_seq").await?;
        Ok::<_, DbError>((columns, reference, sequence))
    }
    .await;

    connection
        .execute(&format!("drop schema {q} cascade"))
        .await
        .expect("drop scratch schema");
    connection.close().await;

    let (columns, reference, sequence) = fixture.expect("read orders fixture");
    assert!(sequence.is_empty(), "sequences aren't browsable tables");
    let names: Vec<_> = columns.iter().map(|column| column.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "id",
            "region",
            "customer_id",
            "code",
            "total",
            "tax",
            "taxed_total",
            "contact"
        ]
    );
    let reference = reference
        .expect("read information_schema")
        .result
        .expect("information_schema columns");
    assert_eq!(columns.len(), reference.rows.len());
    for (column, row) in columns.iter().zip(&reference.rows) {
        assert_eq!(row[0].as_deref(), Some(column.name.as_str()));
        assert_eq!(row[1].as_deref(), Some(column.type_name.as_str()));
        assert_eq!(
            row[2].as_deref(),
            Some(if column.nullable { "YES" } else { "NO" })
        );
        assert_eq!(row[3], column.default, "{}", column.name);
    }
    assert_eq!(
        columns
            .iter()
            .map(|column| column.key_position)
            .collect::<Vec<_>>(),
        [Some(2), Some(1), None, None, None, None, None, None],
        "key order isn't declaration order and excludes the INCLUDE column"
    );
    assert_eq!(
        columns[1].foreign_keys,
        [format!(r#"{q}."Customers"."Region ID""#)]
    );
    assert_eq!(
        columns[2].foreign_keys,
        [
            format!(r#"{q}."Customers"."Legacy ID""#),
            format!(r#"{q}."Customers"."Customer ID""#),
        ]
    );
    assert!(columns[3].foreign_keys.is_empty());
    assert_eq!(columns[4].checks.len(), 2);
    assert!(columns[4].checks[0].contains("total >="));
    assert!(columns[4].checks[1].contains("tax <= total"));
    assert_eq!(columns[5].checks, columns[4].checks[1..]);
    assert!(columns[6].checks.is_empty());
    assert_eq!(columns[3].comment.as_deref(), Some("Customer-facing code"));
    assert_eq!(columns[4].comment, None);
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn suggests_columns_from_live_metadata() {
    let password = std::env::var("DB_PASSWORD").unwrap_or_else(|_| "db_connect".to_string());
    let connection = Connection::connect(from_env(&password), TIMEOUT)
        .await
        .unwrap_or_else(|error| panic!("could not connect: {error}"));

    let schema = "db_connect_complete";
    connection
        .execute(&format!("drop schema if exists {schema} cascade"))
        .await
        .expect("could not clear the test schema");
    connection
        .execute(&format!("create schema {schema}"))
        .await
        .expect("could not create the test schema");
    connection
        .execute(&format!(
            "create table {schema}.widgets (
                 id serial primary key,
                 price numeric,
                 created_at timestamptz
             )"
        ))
        .await
        .expect("could not create the test table");

    let columns = connection
        .columns(schema, "widgets")
        .await
        .expect("could not list columns");
    assert_eq!(columns.len(), 3, "got {columns:?}");
    assert_eq!(columns[0].name, "id");
    assert_eq!(columns[0].type_name, "int4");
    assert!(columns[0].primary_key);
    assert_eq!(columns[1].type_name, "numeric");
    assert!(!columns[1].primary_key);
    assert_eq!(columns[2].type_name, "timestamptz");

    let mut catalog = Catalog::new();
    catalog.insert(schema, "widgets", columns);

    let sql = format!("select w. from {schema}.widgets w");
    let suggestions = complete(&catalog, &sql, "select w.".len());
    assert_eq!(suggestions[0].label, "*");
    assert_eq!(suggestions[0].detail.as_deref(), Some("widgets"));
    assert!(
        suggestions
            .iter()
            .any(|suggestion| suggestion.label == "created_at"
                && suggestion.detail.as_deref() == Some("timestamptz")),
        "got {:?}",
        suggestions.iter().map(|s| &s.label).collect::<Vec<_>>()
    );

    connection
        .execute(&format!("drop schema {schema} cascade"))
        .await
        .expect("could not drop the test schema");
    connection.close().await;
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn reads_rows_as_text_and_reports_truncation() {
    let password = std::env::var("DB_PASSWORD").unwrap_or_else(|_| "db_connect".to_string());
    let connection = Connection::connect(from_env(&password), TIMEOUT)
        .await
        .unwrap_or_else(|error| panic!("could not connect: {error}"));

    let schema = "db_connect_rows";
    for statement in [
        format!("drop schema if exists {schema} cascade"),
        format!("create schema {schema}"),
        format!(
            r#"create table {schema}."Odd ""Name""" (id int primary key, note text, tags int[], doc jsonb)"#
        ),
        format!(
            r#"insert into {schema}."Odd ""Name""" values
               (1, 'first', '{{1,2}}', '{{"a": 1}}'),
               (2, '', null, null),
               (3, null, '{{}}', '[]')"#
        ),
    ] {
        connection
            .execute(&statement)
            .await
            .unwrap_or_else(|error| panic!("{statement}: {error}"));
    }

    let set = connection
        .rows(schema, r#"Odd "Name""#, &[], 10)
        .await
        .expect("could not read rows");
    let names: Vec<_> = set
        .columns
        .iter()
        .map(|column| column.name.as_str())
        .collect();
    assert_eq!(names, ["id", "note", "tags", "doc"]);
    assert!(set.columns[0].primary_key);
    assert!(!set.truncated);
    assert_eq!(set.rows.len(), 3);

    let row = |id: &str| {
        set.rows
            .iter()
            .find(|row| row[0].as_deref() == Some(id))
            .unwrap_or_else(|| panic!("no row {id}"))
    };
    assert_eq!(row("1")[2].as_deref(), Some("{1,2}"));
    assert_eq!(row("1")[3].as_deref(), Some(r#"{"a": 1}"#));
    // An empty string and NULL stay different.
    assert_eq!(row("2")[1].as_deref(), Some(""));
    assert_eq!(row("3")[1], None);

    let capped = connection
        .rows(schema, r#"Odd "Name""#, &[], 2)
        .await
        .expect("could not read rows");
    assert_eq!(capped.rows.len(), 2);
    assert!(capped.truncated);

    connection
        .execute(&format!("drop schema {schema} cascade"))
        .await
        .expect("could not drop the test schema");
    connection.close().await;
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn filters_rows_with_typed_parameters() {
    let password = std::env::var("DB_PASSWORD").unwrap_or_else(|_| "db_connect".to_string());
    let connection = Connection::connect(from_env(&password), TIMEOUT)
        .await
        .unwrap_or_else(|error| panic!("could not connect: {error}"));

    let schema = "db_connect_filters";
    for statement in [
        format!("drop schema if exists {schema} cascade"),
        format!("create schema {schema}"),
        format!("create table {schema}.items (id int, label text, added date)"),
        format!(
            "insert into {schema}.items values
               (1, 'Apple', '2026-01-05'),
               (2, '50% off', '2026-02-10'),
               (10, 'apple pie', null),
               (11, 'x_y', '2026-03-01')"
        ),
    ] {
        connection
            .execute(&statement)
            .await
            .unwrap_or_else(|error| panic!("{statement}: {error}"));
    }

    let ids = |conditions: Vec<Condition>| {
        let connection = connection.clone();
        async move {
            let set = connection
                .rows(schema, "items", &conditions, 100)
                .await
                .unwrap_or_else(|error| panic!("{conditions:?}: {error}"));
            let mut ids: Vec<String> = set
                .rows
                .into_iter()
                .map(|row| row[0].clone().unwrap())
                .collect();
            ids.sort_by_key(|id| id.parse::<i32>().unwrap());
            ids
        }
    };
    let condition = |column: &str, operator, value: &str| Condition {
        column: column.to_string(),
        operator,
        value: value.to_string(),
    };

    // Compared as numbers, not text: "10" > "9" only numerically.
    assert_eq!(
        ids(vec![condition("id", Operator::Greater, "9")]).await,
        ["10", "11"]
    );
    // Dates compare as dates.
    assert_eq!(
        ids(vec![condition("added", Operator::Less, "2026-02-01")]).await,
        ["1"]
    );
    // Case-insensitive, and % and _ are literal.
    assert_eq!(
        ids(vec![condition("label", Operator::Contains, "APPLE")]).await,
        ["1", "10"]
    );
    assert_eq!(
        ids(vec![condition("label", Operator::Contains, "%")]).await,
        ["2"]
    );
    assert_eq!(
        ids(vec![condition("label", Operator::Contains, "_")]).await,
        ["11"]
    );
    assert_eq!(
        ids(vec![condition("added", Operator::IsNull, "")]).await,
        ["10"]
    );
    // Conditions combine with `and`.
    assert_eq!(
        ids(vec![
            condition("label", Operator::StartsWith, "apple"),
            condition("added", Operator::IsNotNull, ""),
        ])
        .await,
        ["1"]
    );

    // A value the column's type can't take is the server's error, not a crash.
    let error = connection
        .rows(
            schema,
            "items",
            &[condition("id", Operator::Equals, "abc")],
            100,
        )
        .await
        .expect_err("letters are not an integer");
    assert!(error.to_string().contains("integer"), "{error}");

    connection
        .execute(&format!("drop schema {schema} cascade"))
        .await
        .expect("could not drop the test schema");
    connection.close().await;
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn runs_typed_sql_read_only() {
    let password = std::env::var("DB_PASSWORD").unwrap_or_else(|_| "db_connect".to_string());
    let connection = Connection::connect(from_env(&password), TIMEOUT)
        .await
        .unwrap_or_else(|error| panic!("could not connect: {error}"));

    let schema = "db_connect_query";
    for statement in [
        format!("drop schema if exists {schema} cascade"),
        format!("create schema {schema}"),
        format!("create table {schema}.notes (id int, body text)"),
        format!("insert into {schema}.notes values (1, 'a'), (2, null), (3, 'c')"),
    ] {
        connection
            .execute(&statement)
            .await
            .unwrap_or_else(|error| panic!("{statement}: {error}"));
    }

    let run = |script: &str| {
        let pieces: Vec<String> = statements(script)
            .into_iter()
            .map(|range| script[range].to_string())
            .collect();
        let connection = connection.clone();
        async move { connection.run_statements(&pieces, 2).await }
    };
    let count = || async {
        let outcome = run(&format!("select count(*) from {schema}.notes"))
            .await
            .expect("count");
        outcome.result.unwrap().rows[0][0].clone().unwrap()
    };

    // Values come back as text; NULL stays NULL; the limit truncates.
    let outcome = run(&format!(
        "select id, body, now()::date as day from {schema}.notes order by id"
    ))
    .await
    .expect("select");
    let set = outcome.result.expect("rows");
    let names: Vec<_> = set.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["id", "body", "day"]);
    assert_eq!(set.columns[0].type_name, "int4");
    assert_eq!(
        set.rows,
        [
            vec![Some("1".into()), Some("a".into()), set.rows[0][2].clone()],
            vec![Some("2".into()), None, set.rows[1][2].clone()]
        ]
    );
    assert!(set.truncated);

    // A result with no rows still has its columns.
    let empty = run(&format!("select id from {schema}.notes where false"))
        .await
        .expect("empty select")
        .result
        .expect("columns");
    assert_eq!(empty.columns.len(), 1);
    assert!(empty.rows.is_empty());

    // Several statements: the last one with rows is shown.
    let outcome = run("select 1 as a; set search_path = public; select 2 as b")
        .await
        .expect("script");
    assert_eq!(outcome.statements, 3);
    assert_eq!(outcome.result.unwrap().columns[0].name, "b");

    // Writes are refused by the server.
    let error = run(&format!("insert into {schema}.notes values (9, 'x')"))
        .await
        .expect_err("a write must fail");
    assert!(error.message.contains("read-only"), "{error}");
    // Reported as a write, so the app can ask before running it with writes.
    assert!(error.writes);

    // Ending the transaction first doesn't help: each statement runs alone.
    let error = run(&format!(
        "commit; insert into {schema}.notes values (9, 'x')"
    ))
    .await
    .expect_err("a write after commit must fail");
    assert_eq!(error.statement, 2);
    assert!(error.message.contains("read-only"), "{error}");

    // Nor does switching read-only off inside the statement's transaction.
    let error = run(&format!(
        "set transaction read write; insert into {schema}.notes values (9, 'x')"
    ))
    .await
    .expect_err("still read-only");
    assert_eq!(error.statement, 1);
    assert!(
        error.message.contains("transaction read-write mode"),
        "{error}"
    );
    assert_eq!(count().await, "3");

    // A server error names the statement.
    let error = run("select 1; selec 2").await.expect_err("syntax error");
    assert_eq!((error.statement, error.total), (2, 2));
    assert!(!error.writes);
    assert!(
        error.to_string().starts_with("Statement 2 of 2:"),
        "{error}"
    );

    connection
        .execute(&format!("drop schema {schema} cascade"))
        .await
        .expect("could not drop the test schema");
    connection.close().await;
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn runs_typed_sql_with_writes_and_commits_each_statement() {
    let connection = connect_fixture().await;
    let schema = "db_connect_writes";
    for statement in [
        format!("drop schema if exists {schema} cascade"),
        format!("create schema {schema}"),
        format!("create table {schema}.notes (id int primary key, body text)"),
    ] {
        connection
            .execute(&statement)
            .await
            .unwrap_or_else(|error| panic!("{statement}: {error}"));
    }
    let run = |script: String| {
        let pieces: Vec<String> = statements(&script)
            .into_iter()
            .map(|range| script[range].to_string())
            .collect();
        let connection = connection.clone();
        async move {
            let (_handle, cancellation) = cancellable_read();
            connection
                .run_cancellable(&pieces, 1, cancellation, Access::ReadWrite)
                .await
        }
    };
    let count = || async {
        connection
            .run_statements(&[format!("select count(*) from {schema}.notes")], 1)
            .await
            .expect("count")
            .result
            .unwrap()
            .rows[0][0]
            .clone()
            .unwrap()
    };

    // Each statement commits; `returning` rows past the limit still commit.
    let outcome = run(format!(
        "insert into {schema}.notes values (1, 'a'); \
         insert into {schema}.notes values (2, 'b'), (3, 'c') returning id"
    ))
    .await
    .expect("insert");
    assert_eq!(outcome.statements, 2);
    assert!(outcome.result.expect("returned rows").truncated);
    assert_eq!(count().await, "3");

    // A failure stops the run: the statements before it stay committed, the
    // failing one is rolled back, and it is not reported as a write refusal.
    let error = run(format!(
        "delete from {schema}.notes where id = 3; \
         insert into {schema}.notes values (1, 'duplicate'); \
         delete from {schema}.notes"
    ))
    .await
    .expect_err("duplicate key");
    assert_eq!(error.statement, 2);
    assert!(!error.writes);
    assert_eq!(count().await, "2");

    connection
        .execute(&format!("drop schema {schema} cascade"))
        .await
        .expect("could not drop the test schema");
    connection.close().await;
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn exports_whole_tables_with_filters_sort_and_cancellation() {
    use db_connect_gpui::export::{
        self, Destination, Failure, Format, Item, Options, Progress, Source,
    };
    use std::sync::Arc;

    let connection = connect_fixture().await;
    let schema = "db_connect_export";
    for statement in [
        format!("drop schema if exists {schema} cascade"),
        format!("create schema {schema}"),
        format!("create table {schema}.items (id int primary key, label text, price numeric, meta jsonb)"),
        format!(
            "insert into {schema}.items select n, case when n % 10 = 0 then null else 'item ' || n end, \
             n * 1.5, jsonb_build_object('n', n) from generate_series(1, 2500) n"
        ),
        format!("create table {schema}.empty (id int)"),
    ] {
        connection
            .execute(&statement)
            .await
            .unwrap_or_else(|error| panic!("{statement}: {error}"));
    }
    let dir = tempfile::tempdir().unwrap();
    let table = |name: &str, conditions: Vec<Condition>, sort: Option<Sort>| Item::Table {
        source: Source::new(schema, name),
        conditions,
        sort,
    };
    let run = |items: Vec<Item>, format: Format, destination: Destination| {
        let connection = connection.clone();
        async move {
            let (handles, cancellations): (Vec<_>, Vec<_>) =
                items.iter().map(|_| cancellable_read()).unzip();
            let report = export::run(
                connection,
                items,
                cancellations,
                format,
                Options {
                    include_create_table: true,
                    ..Options::default()
                },
                destination,
                Arc::new(Progress::default()),
            )
            .await;
            drop(handles);
            report
        }
    };

    // Past the grid's 1,000-row page: every row, in key order.
    let csv = dir.path().join("items.csv");
    let report = run(
        vec![table("items", vec![], None)],
        Format::Csv,
        Destination::File(csv.clone()),
    )
    .await
    .expect("csv export");
    assert_eq!(report.rows(), 2500);
    let text = std::fs::read_to_string(&csv).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2501);
    assert_eq!(lines[0], "id,label,price,meta");
    assert_eq!(lines[1], "1,item 1,1.5,\"{\"\"n\"\": 1}\"");
    assert_eq!(lines[10], "10,,15.0,\"{\"\"n\"\": 10}\"");

    // The current view: its filters and sort, every matching row.
    let json = dir.path().join("view.json");
    let filtered = table(
        "items",
        vec![Condition {
            column: "id".into(),
            operator: Operator::Greater,
            value: "2490".into(),
        }],
        Some(Sort {
            column: "id".into(),
            direction: SortDirection::Descending,
        }),
    );
    run(
        vec![filtered],
        Format::Json,
        Destination::File(json.clone()),
    )
    .await
    .expect("json export");
    let parsed: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&json).unwrap()).unwrap();
    let rows = parsed.as_array().unwrap();
    assert_eq!(rows.len(), 10);
    assert_eq!(rows[0]["id"], 2500);
    assert_eq!(rows[0]["price"], serde_json::json!(3750.0));
    assert_eq!(rows[0]["meta"]["n"], 2500);

    // Several tables as CSV, one file each; an empty table still gets its header.
    let folder = dir.path().join("all");
    std::fs::create_dir(&folder).unwrap();
    let report = run(
        vec![table("items", vec![], None), table("empty", vec![], None)],
        Format::Csv,
        Destination::Folder(folder.clone()),
    )
    .await
    .expect("folder export");
    assert_eq!(report.files.len(), 2);
    assert_eq!(
        std::fs::read_to_string(folder.join(format!("{schema}.empty.csv"))).unwrap(),
        "id\n"
    );

    // The SQL file loads back into a copy of the table.
    let sql = dir.path().join("items.sql");
    run(
        vec![table("items", vec![], None)],
        Format::Sql,
        Destination::File(sql.clone()),
    )
    .await
    .expect("sql export");
    // Restore alongside the original, with a distinct primary key index name.
    let script = std::fs::read_to_string(&sql)
        .unwrap()
        .replace(
            &format!("\"{schema}\".\"items\""),
            &format!("\"{schema}\".\"copy\""),
        )
        .replace("items_pkey", "copy_pkey");
    let pieces: Vec<String> = statements(&script)
        .into_iter()
        .map(|range| script[range].to_string())
        .collect();
    let (_handle, cancellation) = cancellable_read();
    connection
        .run_cancellable(&pieces, 1, cancellation, Access::ReadWrite)
        .await
        .expect("the export loads");
    let same = connection
        .run_statements(
            &[format!(
                "select count(*) from (select * from {schema}.items except select * from {schema}.copy) d"
            )],
            1,
        )
        .await
        .unwrap();
    assert_eq!(same.result.unwrap().rows[0][0].as_deref(), Some("0"));

    // A cancelled export leaves no file behind.
    let cancelled = dir.path().join("cancelled.xlsx");
    let (handle, cancellation) = cancellable_read();
    handle.cancel();
    let failure = export::run(
        connection.clone(),
        vec![table("items", vec![], None)],
        vec![cancellation],
        Format::Xlsx,
        Options::default(),
        Destination::File(cancelled.clone()),
        Arc::new(Progress::default()),
    )
    .await
    .expect_err("cancelled");
    assert_eq!(failure, Failure::Cancelled);
    assert!(std::fs::read_dir(dir.path()).unwrap().all(|entry| !entry
        .unwrap()
        .file_name()
        .to_string_lossy()
        .contains("cancelled")));

    connection
        .execute(&format!("drop schema {schema} cascade"))
        .await
        .expect("could not drop the test schema");
    connection.close().await;
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn commits_grid_edits_in_one_transaction_or_none() {
    let connection = connect_fixture().await;
    let schema = "db_connect_edits";
    for statement in [
        format!("drop schema if exists {schema} cascade"),
        format!("create schema {schema}"),
        format!("create type {schema}.mood as enum ('ok', 'great')"),
        format!(
            "create table {schema}.people (id int primary key, name text, \
             mood {schema}.mood, score numeric default 0, tags text[])"
        ),
        format!(
            "insert into {schema}.people values \
             (1, 'Ada', 'ok', 1.5, '{{a}}'), (2, 'Grace', 'ok', 2, null)"
        ),
    ] {
        connection
            .execute(&statement)
            .await
            .unwrap_or_else(|error| panic!("{statement}: {error}"));
    }
    let cell = |column: &str, sql_type: &str, value: Option<&str>| CellValue {
        column: column.into(),
        sql_type: sql_type.into(),
        value: value.map(str::to_string),
    };
    let key = |id: &str| vec![cell("id", "integer", Some(id))];
    let updates = |updates: Vec<RowUpdate>| TableChanges {
        updates,
        ..Default::default()
    };
    let read = || async {
        connection
            .run_statements(
                &[format!(
                    "select id::text, name, mood::text, score::text, tags::text \
                     from {schema}.people order by id"
                )],
                10,
            )
            .await
            .expect("read back")
            .result
            .unwrap()
            .rows
    };

    // Two rows, typed values (an enum, a number, an array, NULL), one commit.
    let changed = connection
        .write_changes(
            schema,
            "people",
            &updates(vec![
                RowUpdate {
                    key: key("1"),
                    set: vec![
                        cell("name", "text", Some("Ada's")),
                        cell("mood", &format!("{schema}.mood"), Some("great")),
                        cell("tags", "text[]", Some("{a,b}")),
                    ],
                    ..Default::default()
                },
                RowUpdate {
                    key: key("2"),
                    set: vec![
                        cell("score", "numeric", Some("3.25")),
                        cell("name", "text", None),
                    ],
                    ..Default::default()
                },
            ]),
        )
        .await
        .expect("commit");
    assert_eq!(changed, 2);
    let committed = read().await;
    assert_eq!(
        committed[0],
        [
            Some("1".into()),
            Some("Ada's".into()),
            Some("great".into()),
            Some("1.5".into()),
            Some("{a,b}".into())
        ]
    );
    assert_eq!(committed[1][1], None);
    assert_eq!(committed[1][3].as_deref(), Some("3.25"));

    // A bad value in the second row rolls back the first row's change too.
    let error = connection
        .write_changes(
            schema,
            "people",
            &updates(vec![
                RowUpdate {
                    key: key("1"),
                    set: vec![cell("name", "text", Some("lost"))],
                    ..Default::default()
                },
                RowUpdate {
                    key: key("2"),
                    set: vec![cell("score", "numeric", Some("not a number"))],
                    ..Default::default()
                },
            ]),
        )
        .await
        .expect_err("bad numeric");
    assert!(error.to_string().contains("numeric"), "{error}");
    assert_eq!(read().await, committed);

    // A row that no longer exists stops the commit, naming the row.
    let error = connection
        .write_changes(
            schema,
            "people",
            &updates(vec![RowUpdate {
                key: key("9"),
                set: vec![cell("name", "text", Some("ghost"))],
                ..Default::default()
            }]),
        )
        .await
        .expect_err("missing row");
    assert_eq!(
        error.to_string(),
        "The row where id = 9 no longer exists. Nothing was saved."
    );

    // NULL and DEFAULT are keywords: the column's default is filled in by
    // the server, and the text "NULL" stays text.
    let changed = connection
        .write_changes(
            schema,
            "people",
            &updates(vec![RowUpdate {
                key: key("1"),
                set: vec![
                    cell("tags", "text[]", None),
                    cell("name", "text", Some("NULL")),
                ],
                defaults: vec!["score".into()],
            }]),
        )
        .await
        .expect("null and default");
    assert_eq!(changed, 1);
    let row = &read().await[0];
    assert_eq!(row[1].as_deref(), Some("NULL"));
    assert_eq!(row[3].as_deref(), Some("0"));
    assert_eq!(row[4], None);

    // Added rows: filled columns are sent, the rest take their defaults.
    connection
        .execute(&format!(
            "create table {schema}.notes (id serial primary key, body text not null, \
             created date not null default '2026-01-01', flag bool default true)"
        ))
        .await
        .expect("notes table");
    let changed = connection
        .write_changes(
            schema,
            "notes",
            &TableChanges {
                inserts: vec![
                    RowInsert {
                        values: vec![cell("body", "text", Some("first"))],
                    },
                    RowInsert {
                        values: vec![
                            cell("body", "text", Some("second")),
                            cell("flag", "boolean", None),
                        ],
                    },
                ],
                ..Default::default()
            },
        )
        .await
        .expect("insert");
    assert_eq!(changed, 2);
    let notes = connection
        .run_statements(
            &[format!(
                "select id::text, body, created::text, flag::text from {schema}.notes order by id"
            )],
            10,
        )
        .await
        .expect("read notes")
        .result
        .unwrap()
        .rows;
    assert_eq!(
        notes,
        [
            vec![
                Some("1".into()),
                Some("first".into()),
                Some("2026-01-01".into()),
                Some("true".into())
            ],
            vec![
                Some("2".into()),
                Some("second".into()),
                Some("2026-01-01".into()),
                None
            ],
        ],
        "the generated keys and defaults, and an explicit NULL"
    );
    // A row with every column left to its default breaks `not null`: the
    // whole commit, including the valid row before it, is rolled back.
    let error = connection
        .write_changes(
            schema,
            "notes",
            &TableChanges {
                inserts: vec![
                    RowInsert {
                        values: vec![cell("body", "text", Some("third"))],
                    },
                    RowInsert::default(),
                ],
                ..Default::default()
            },
        )
        .await
        .expect_err("not null");
    assert!(error.to_string().contains("null value"), "{error}");
    let count = connection
        .run_statements(&[format!("select count(*) from {schema}.notes")], 1)
        .await
        .expect("count")
        .result
        .unwrap()
        .rows[0][0]
        .clone();
    assert_eq!(count.as_deref(), Some("2"));

    // Deletes: every key must still be there, or nothing is deleted.
    let id = |id: &str| vec![cell("id", "integer", Some(id))];
    let error = connection
        .write_changes(
            schema,
            "notes",
            &TableChanges {
                deletes: vec![id("1"), id("99")],
                ..Default::default()
            },
        )
        .await
        .expect_err("a missing row");
    assert_eq!(
        error.to_string(),
        "1 of the 2 rows to delete no longer exist. Nothing was saved."
    );
    // Delete one row and add another, in one commit.
    let changed = connection
        .write_changes(
            schema,
            "notes",
            &TableChanges {
                deletes: vec![id("1")],
                inserts: vec![RowInsert {
                    values: vec![cell("body", "text", Some("third"))],
                }],
                ..Default::default()
            },
        )
        .await
        .expect("delete and insert");
    assert_eq!(changed, 2);
    let bodies = connection
        .run_statements(
            &[format!(
                "select (id > 2)::text || ':' || body from {schema}.notes order by id"
            )],
            10,
        )
        .await
        .expect("bodies")
        .result
        .unwrap()
        .rows;
    assert_eq!(
        bodies,
        [
            vec![Some("false:second".into())],
            vec![Some("true:third".into())]
        ],
        "row 1 deleted; the new row has a fresh key (sequences don't roll back)"
    );

    connection
        .execute(&format!("drop schema {schema} cascade"))
        .await
        .expect("could not drop the test schema");
    connection.close().await;
}

async fn connect_fixture() -> Connection {
    let password = std::env::var("DB_PASSWORD").unwrap_or_else(|_| "db_connect".into());
    Connection::connect(from_env(&password), TIMEOUT)
        .await
        .expect("fixture connection")
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn table_page_sorts_native_values_with_nulls_last_and_composite_key_ties() {
    let connection = connect_fixture().await;
    let schema = "db_connect_paging";
    let table = "Order Items";
    let score = r#"Rank "Value""#;
    for sql in [
        format!("drop schema if exists {schema} cascade"),
        format!("create schema {schema}"),
        format!(
            r#"create table {schema}."Order Items" (
                id int, bucket int, "Rank ""Value""" numeric, label text,
                primary key (bucket, id) include (label)
            )"#
        ),
        format!(
            r#"insert into {schema}."Order Items" values
                (6, 2, null, 'keep'), (10, 1, 2, 'keep'), (0, 1, 99, 'omit'),
                (2, 2, 2, 'keep'), (8, 1, null, 'keep'), (4, 1, 10, 'keep'), (2, 1, 2, 'KEEP')"#
        ),
    ] {
        connection
            .execute(&sql)
            .await
            .unwrap_or_else(|error| panic!("{sql}: {error}"));
    }

    let filters = [Condition {
        column: "label".into(),
        operator: Operator::StartsWith,
        value: "keep".into(),
    }];
    let mut sort = Sort {
        column: score.into(),
        direction: SortDirection::Descending,
    };
    for (offset, expected, has_more) in [
        (0, &[(4, 1), (2, 1)][..], true),
        (2, &[(10, 1), (2, 2)][..], true),
        (4, &[(8, 1), (6, 2)][..], false),
        (6, &[][..], false),
    ] {
        let (_handle, cancellation) = cancellable_read();
        let page = connection
            .table_page(
                schema,
                table,
                &filters,
                Some(&sort),
                offset,
                2,
                cancellation,
            )
            .await
            .expect("descending filtered page");
        assert!(page.pageable);
        assert_eq!(page_ids(&page), expected, "offset {offset}");
        assert_eq!(page.rows.truncated, has_more, "offset {offset}");
    }

    sort.direction = SortDirection::Ascending;
    let (_handle, cancellation) = cancellable_read();
    let page = connection
        .table_page(schema, table, &filters, Some(&sort), 0, 6, cancellation)
        .await
        .expect("ascending filtered page");
    assert_eq!(
        page_ids(&page),
        [(2, 1), (10, 1), (2, 2), (4, 1), (8, 1), (6, 2)]
    );

    let (_handle, cancellation) = cancellable_read();
    let page = connection
        .table_page(schema, table, &[], None, 0, 7, cancellation)
        .await
        .expect("default key order");
    assert_eq!(
        page_ids(&page),
        [(0, 1), (2, 1), (4, 1), (8, 1), (10, 1), (2, 2), (6, 2)]
    );
    assert!(!page.rows.truncated);
    let columns = connection.columns(schema, table).await.unwrap();
    let entries = connection.catalog().await.unwrap();
    let catalog = entries
        .iter()
        .find(|entry| entry.schema == schema && entry.table == table)
        .expect("catalog table");
    for columns in [&page.rows.columns, &columns, &catalog.columns] {
        assert_eq!(
            columns
                .iter()
                .map(|column| column.primary_key)
                .collect::<Vec<_>>(),
            [true, true, false, false],
            "INCLUDE columns are not part of the primary key"
        );
    }

    connection
        .execute(&format!("drop schema {schema} cascade"))
        .await
        .unwrap();
    connection.close().await;
}

fn page_ids(page: &TablePage) -> Vec<(i32, i32)> {
    page.rows
        .rows
        .iter()
        .map(|row| {
            let id = |index: usize| row[index].as_deref().unwrap().parse().unwrap();
            (id(0), id(1))
        })
        .collect()
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn table_page_requires_a_key_covering_the_scan() {
    let connection = connect_fixture().await;
    let schema = "db_connect_page_keys";
    for sql in [
        format!("drop schema if exists {schema} cascade"),
        format!("create schema {schema}"),
        format!("create table {schema}.no_pk (id int unique not null)"),
        format!("insert into {schema}.no_pk values (2), (1)"),
        format!("create view {schema}.preview as select id from {schema}.no_pk"),
        format!("create view {schema}.unsortable as select id, to_json(id) as payload from {schema}.no_pk"),
        format!("create table {schema}.parent (id int primary key)"),
        format!("create table {schema}.child (primary key (id)) inherits ({schema}.parent)"),
        format!("insert into {schema}.parent values (1), (3)"),
        format!("insert into {schema}.child values (1), (2)"),
        format!("create table {schema}.partitioned (id int primary key) partition by list (id)"),
        format!(
            "create table {schema}.part_10 partition of {schema}.partitioned for values in (10)"
        ),
        format!("create table {schema}.part_2 partition of {schema}.partitioned for values in (2)"),
        format!("insert into {schema}.partitioned values (10), (2)"),
    ] {
        connection
            .execute(&sql)
            .await
            .unwrap_or_else(|error| panic!("{sql}: {error}"));
    }

    let sort = Sort {
        column: "id".into(),
        direction: SortDirection::Ascending,
    };
    for (table, expected, has_more) in [
        ("no_pk", ["1", "2"], false),
        ("preview", ["1", "2"], false),
        ("parent", ["1", "1"], true),
    ] {
        let (_handle, cancellation) = cancellable_read();
        let page = connection
            .table_page(schema, table, &[], Some(&sort), 20, 2, cancellation)
            .await
            .expect("preview ignores the offset");
        assert!(!page.pageable, "{table}");
        let ids: Vec<_> = page
            .rows
            .rows
            .iter()
            .map(|row| row[0].as_deref().unwrap())
            .collect();
        assert_eq!(ids, expected, "{table}");
        assert_eq!(page.rows.truncated, has_more, "{table}");
    }

    let (_handle, cancellation) = cancellable_read();
    let unsupported = connection
        .table_page(
            schema,
            "unsortable",
            &[],
            Some(&Sort {
                column: "payload".into(),
                ..sort
            }),
            0,
            2,
            cancellation,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&unsupported, DbError::UnsupportedSort(column) if column == "payload"),
        "{unsupported}"
    );

    for (table, offset, expected) in [
        ("child", 1, "2"),
        ("partitioned", 1, "10"),
        ("part_2", 0, "2"),
    ] {
        let (_handle, cancellation) = cancellable_read();
        let page = connection
            .table_page(schema, table, &[], None, offset, 1, cancellation)
            .await
            .expect("key covers scan");
        assert!(page.pageable, "{table}");
        assert_eq!(page.rows.rows, [vec![Some(expected.into())]], "{table}");
        assert!(!page.rows.truncated, "{table}");
    }

    connection
        .execute(&format!("drop schema {schema} cascade"))
        .await
        .unwrap();
    connection.close().await;
}

async fn wait_for_sleep(observer: &Connection, tag: &str, active: bool) {
    let query = format!(
        "select 1 from pg_catalog.pg_stat_activity
         where wait_event = 'PgSleep' and strpos(query, '{tag}') > 0"
    );
    tokio::time::timeout(TIMEOUT, async {
        loop {
            if (observer
                .execute(&query)
                .await
                .expect("inspect sleeping backend")
                != 0)
                == active
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{tag} did not become active={active}"));
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn cancels_one_read_when_both_pool_slots_are_busy_and_disconnects_the_other() {
    let observer = connect_fixture().await;
    let connection = connect_fixture().await;
    let (handle, cancellation) = cancellable_read();
    let cancelled = tokio::spawn({
        let connection = connection.clone();
        async move {
            connection
                .run_cancellable(
                    &[
                        "select pg_sleep(60) /* explicit cancel */".into(),
                        "select 1/0".into(),
                    ],
                    1,
                    cancellation,
                    Access::ReadOnly,
                )
                .await
        }
    });
    let disconnected = tokio::spawn({
        let connection = connection.clone();
        async move {
            connection
                .run_statements(&["select pg_sleep(60) /* disconnect read */".into()], 1)
                .await
        }
    });

    wait_for_sleep(&observer, "explicit cancel", true).await;
    wait_for_sleep(&observer, "disconnect read", true).await;
    let started = std::time::Instant::now();
    handle.cancel();
    let error = tokio::time::timeout(TIMEOUT, cancelled)
        .await
        .expect("cancel did not finish")
        .expect("join cancel")
        .expect_err("read was cancelled");
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "cancel took {:?}",
        started.elapsed()
    );
    assert!(error.cancelled, "{error}");
    assert_eq!(error.statement, 1);
    wait_for_sleep(&observer, "explicit cancel", false).await;
    assert!(
        !disconnected.is_finished(),
        "cancel affected a different read"
    );
    assert_eq!(connection.execute("select 1").await.unwrap(), 1);

    tokio::time::timeout(TIMEOUT, connection.close())
        .await
        .expect("close did not finish");
    let error = disconnected
        .await
        .expect("join disconnected read")
        .expect_err("pool closed");
    assert!(error.cancelled, "{error}");
    wait_for_sleep(&observer, "disconnect read", false).await;
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn dropping_a_table_read_handle_stops_the_grid_query() {
    let observer = connect_fixture().await;
    observer
        .execute("create view public.db_connect_grid_cancel as select 1 as id from pg_sleep(60)")
        .await
        .expect("fixture view");
    let connection = connect_fixture().await;
    let (handle, cancellation) = cancellable_read();
    let pending = tokio::spawn(async move {
        connection
            .table_page(
                "public",
                "db_connect_grid_cancel",
                &[],
                None,
                0,
                1,
                cancellation,
            )
            .await
    });
    wait_for_sleep(&observer, "db_connect_grid_cancel", true).await;
    drop(handle);
    let result = tokio::time::timeout(TIMEOUT, pending)
        .await
        .expect("grid read did not stop")
        .unwrap();
    assert!(matches!(result, Err(DbError::Cancelled)), "{result:?}");
    wait_for_sleep(&observer, "db_connect_grid_cancel", false).await;
    observer
        .execute("drop view public.db_connect_grid_cancel")
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance and takes about 30 seconds"]
async fn times_out_a_read_and_keeps_the_connection_usable() {
    let connection = connect_fixture().await;
    let error = tokio::time::timeout(
        db_connect_gpui::db::READ_TIMEOUT + TIMEOUT,
        connection.run_statements(&["select pg_sleep(60)".into()], 1),
    )
    .await
    .expect("no server timeout")
    .expect_err("statement must time out");
    assert!(error.message.contains("statement timeout"), "{error}");
    assert_eq!(connection.execute("select 1").await.unwrap(), 1);
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance with CREATEROLE privileges"]
async fn a_restricted_role_can_read_and_cancel_but_cannot_write() {
    let admin = connect_fixture().await;
    for sql in [
        "create role db_connect_read_only login password 'fixture-password'",
        "create schema db_connect_role_test",
        "create table db_connect_role_test.items (id int)",
        "insert into db_connect_role_test.items values (1)",
        "grant usage on schema db_connect_role_test to db_connect_read_only",
        "grant select on db_connect_role_test.items to db_connect_read_only",
    ] {
        admin.execute(sql).await.expect("create restricted fixture");
    }
    let mut config = from_env("fixture-password");
    config.user = "db_connect_read_only".into();
    let reader = Connection::connect(config, TIMEOUT)
        .await
        .expect("connect as restricted role");
    assert_eq!(
        reader
            .execute("select id from db_connect_role_test.items")
            .await
            .unwrap(),
        1
    );
    // Use execute(), which doesn't start an app-enforced read-only transaction.
    let error = reader
        .execute("insert into db_connect_role_test.items values (2)")
        .await
        .expect_err("database role must reject the write");
    assert!(error.to_string().contains("permission denied"), "{error}");

    let (handle, cancellation) = cancellable_read();
    let pending = tokio::spawn({
        let reader = reader.clone();
        async move {
            reader
                .run_cancellable(
                    &["select pg_sleep(60) /* restricted cancel */".into()],
                    1,
                    cancellation,
                    Access::ReadOnly,
                )
                .await
        }
    });
    wait_for_sleep(&admin, "restricted cancel", true).await;
    drop(handle); // Closing its tab also cancels the read.
    let error = tokio::time::timeout(TIMEOUT, pending)
        .await
        .expect("cancel did not finish")
        .unwrap()
        .expect_err("read was cancelled");
    assert!(error.cancelled, "{error}");
    wait_for_sleep(&admin, "restricted cancel", false).await;
    reader.close().await;

    admin
        .execute("drop schema db_connect_role_test cascade")
        .await
        .unwrap();
    admin
        .execute("drop role db_connect_read_only")
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn loads_the_completion_catalog_in_one_query() {
    let password = std::env::var("DB_PASSWORD").unwrap_or_else(|_| "db_connect".to_string());
    let connection = Connection::connect(from_env(&password), TIMEOUT)
        .await
        .unwrap_or_else(|error| panic!("could not connect: {error}"));

    let schema = "db_connect_catalog";
    for statement in [
        format!("drop schema if exists {schema} cascade"),
        format!("create schema {schema}"),
        format!(
            r#"create table {schema}."Order Items" (id int primary key, "Qty" int, note text)"#
        ),
        format!(
            r#"create view {schema}.big_items as select id from {schema}."Order Items" where "Qty" > 9"#
        ),
    ] {
        connection
            .execute(&statement)
            .await
            .unwrap_or_else(|error| panic!("{statement}: {error}"));
    }

    let tables = connection
        .catalog()
        .await
        .expect("could not load the catalog");
    assert!(tables
        .iter()
        .all(|table| !table.schema.starts_with("pg_") && table.schema != "information_schema"));

    let items = tables
        .iter()
        .find(|table| table.schema == schema && table.table == "Order Items")
        .expect("the table");
    let names: Vec<_> = items
        .columns
        .iter()
        .map(|column| column.name.as_str())
        .collect();
    assert_eq!(names, ["id", "Qty", "note"]);
    assert!(items.columns[0].primary_key);
    assert_eq!(items.columns[1].type_name, "int4");

    let view = tables
        .iter()
        .find(|table| table.schema == schema && table.table == "big_items")
        .expect("the view");
    assert_eq!(view.columns.len(), 1);

    // The loaded catalog drives completion, quoting the odd name on insert.
    let mut catalog = Catalog::new();
    for table in tables {
        catalog.insert(table.schema, table.table, table.columns);
    }
    let search_path = connection
        .search_path()
        .await
        .expect("could not read the search path");
    assert!(!search_path.contains(&schema.to_string()));
    catalog.set_search_path(search_path);
    let suggestions = complete(&catalog, "select * from Ord", "select * from Ord".len());
    let table = suggestions
        .iter()
        .find(|s| s.label == "Order Items")
        .expect("the table is suggested");
    // The test schema isn't on the search path, so the name goes in qualified.
    assert_eq!(
        db_connect_gpui::sql::insert_text(table),
        format!("{schema}.\"Order Items\"")
    );

    connection
        .execute(&format!("drop schema {schema} cascade"))
        .await
        .expect("could not drop the test schema");
    connection.close().await;
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn alters_a_column_in_one_transaction_or_not_at_all() {
    use db_connect_gpui::db::{alter_column, ColumnDraft};

    let connection = connect_fixture().await;
    let schema = "db_connect_alter";
    for statement in [
        format!("drop schema if exists {schema} cascade"),
        format!("create schema {schema}"),
        format!("create table {schema}.orders (id int primary key, total numeric(12,2))"),
        format!("insert into {schema}.orders values (1, 9.5), (2, null)"),
    ] {
        connection.execute(&statement).await.expect("fixture");
    }
    let columns = || async {
        connection
            .table_structure(schema, "orders")
            .await
            .expect("structure")
    };
    let total = ColumnDraft::from(&columns().await[1]);
    assert_eq!(total.type_name, "numeric(12,2)");

    // Every field at once: type, default, comment, then the rename.
    let changed = ColumnDraft {
        name: "amount".into(),
        type_name: "numeric(14,2)".into(),
        nullable: true,
        default: Some("0".into()),
        comment: Some("Order's total".into()),
    };
    connection
        .run_ddl(&alter_column(schema, "orders", Some(&total), &changed))
        .await
        .expect("alter");
    let amount = &columns().await[1];
    assert_eq!(amount.name, "amount");
    assert_eq!(amount.type_name, "numeric(14,2)");
    assert_eq!(amount.default.as_deref(), Some("0"));
    assert_eq!(amount.comment.as_deref(), Some("Order's total"));

    // NOT NULL fails on row 2's NULL, so the comment before it is undone too.
    let refused = ColumnDraft {
        nullable: false,
        comment: Some("kept?".into()),
        ..changed.clone()
    };
    let statements = alter_column(schema, "orders", Some(&changed), &refused);
    assert_eq!(statements.len(), 2);
    let error = connection.run_ddl(&statements).await.expect_err("nulls");
    assert!(error.to_string().contains("null"), "{error}");
    let amount = &columns().await[1];
    assert!(amount.nullable);
    assert_eq!(amount.comment.as_deref(), Some("Order's total"));

    // A new column; a second statement typed into the type is refused whole.
    let note = ColumnDraft {
        name: "note".into(),
        type_name: "text".into(),
        nullable: true,
        default: None,
        comment: None,
    };
    connection
        .run_ddl(&alter_column(schema, "orders", None, &note))
        .await
        .expect("add");
    assert_eq!(columns().await[2].name, "note");
    let sneaky = ColumnDraft {
        name: "extra".into(),
        type_name: format!("text; drop table {schema}.orders"),
        ..note
    };
    connection
        .run_ddl(&alter_column(schema, "orders", None, &sneaky))
        .await
        .expect_err("two statements");
    assert_eq!(columns().await.len(), 3, "the table is still there");

    connection
        .execute(&format!("drop schema {schema} cascade"))
        .await
        .expect("drop schema");
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn adds_and_drops_an_index_that_the_reload_shows() {
    use db_connect_gpui::db::{create_index, drop_index, IndexDraft};

    let connection = connect_fixture().await;
    let schema = "db_connect_index";
    for statement in [
        format!("drop schema if exists {schema} cascade"),
        format!("create schema {schema}"),
        format!(
            "create table {schema}.orders (id int primary key, customer_id int, \
             status text, placed_at timestamptz)"
        ),
    ] {
        connection.execute(&statement).await.expect("fixture");
    }
    let names = || async {
        connection
            .table_indexes(schema, "orders")
            .await
            .expect("indexes")
            .into_iter()
            .map(|index| (index.name, index.columns, index.unique, index.constraint))
            .collect::<Vec<_>>()
    };

    let draft = IndexDraft {
        name: String::new(),
        columns: vec!["customer_id".into(), "placed_at".into()],
        unique: true,
        method: "btree".into(),
        condition: Some("status <> 'cancelled'".into()),
    };
    connection
        .run_ddl(&[create_index(schema, "orders", &draft)])
        .await
        .expect("create");
    let indexes = names().await;
    assert_eq!(
        indexes,
        [
            (
                "orders_pkey".to_string(),
                vec!["id".to_string()],
                true,
                Some("orders_pkey".to_string())
            ),
            (
                "orders_customer_id_placed_at_key".to_string(),
                vec!["customer_id".to_string(), "placed_at".to_string()],
                true,
                None
            ),
        ]
    );
    let partial = &connection.table_indexes(schema, "orders").await.unwrap()[1];
    assert_eq!(
        partial.condition.as_deref(),
        Some("(status <> 'cancelled'::text)")
    );

    connection
        .run_ddl(&[drop_index(schema, "orders_customer_id_placed_at_key")])
        .await
        .expect("drop");
    assert_eq!(names().await.len(), 1);
    // The primary key's index goes only with its constraint.
    let error = connection
        .run_ddl(&[drop_index(schema, "orders_pkey")])
        .await
        .expect_err("constraint");
    assert!(error.to_string().contains("constraint"), "{error}");

    connection
        .execute(&format!("drop schema {schema} cascade"))
        .await
        .expect("drop schema");
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn lists_materialized_views_and_functions_for_the_tree() {
    let connection = connect_fixture().await;
    let schema = "db_connect_tree";
    for statement in [
        format!("drop schema if exists {schema} cascade"),
        format!("create schema {schema}"),
        format!("create table {schema}.orders (id int primary key, customer int, paid bool)"),
        format!("create view {schema}.open_orders as select * from {schema}.orders where not paid"),
        format!(
            "create materialized view {schema}.paid_orders as \
             select * from {schema}.orders where paid"
        ),
        format!(
            "create function {schema}.order_count(customer integer) returns bigint \
             language sql as 'select count(*) from {schema}.orders o where o.customer = $1'"
        ),
        format!("create procedure {schema}.archive() language sql as 'select 1'"),
    ] {
        connection
            .execute(&statement)
            .await
            .unwrap_or_else(|error| panic!("{statement}: {error}"));
    }

    let tables = connection.tables(schema).await.expect("tables");
    let kinds: Vec<(&str, TableKind)> = tables
        .iter()
        .map(|table| (table.name.as_str(), table.kind))
        .collect();
    assert_eq!(
        kinds,
        [
            ("open_orders", TableKind::View),
            ("orders", TableKind::BaseTable),
            ("paid_orders", TableKind::MaterializedView),
        ]
    );

    let functions = connection.functions(schema).await.expect("functions");
    let listed: Vec<(&str, &str, Option<&str>)> = functions
        .iter()
        .map(|function| {
            (
                function.name.as_str(),
                function.arguments.as_str(),
                function.result.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        listed,
        [
            ("archive", "", None),
            ("order_count", "customer integer", Some("bigint")),
        ]
    );

    // A materialized view's columns read like a table's, without a key.
    let columns = connection
        .columns(schema, "paid_orders")
        .await
        .expect("columns");
    assert_eq!(columns.len(), 3);
    assert!(columns.iter().all(|column| !column.primary_key));
    let key: Vec<bool> = connection
        .columns(schema, "orders")
        .await
        .expect("columns")
        .iter()
        .map(|column| column.primary_key)
        .collect();
    assert_eq!(key, [true, false, false]);

    connection
        .execute(&format!("drop schema {schema} cascade"))
        .await
        .expect("drop schema");
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn follows_orders_customer_id_to_that_customer() {
    let connection = connect_fixture().await;
    let schema = "db_connect_keys";
    for statement in [
        format!("drop schema if exists {schema} cascade"),
        format!("create schema {schema}"),
        format!("create table {schema}.customers (id int primary key, name text)"),
        format!("create table {schema}.regions (code text, part int, primary key (code, part))"),
        format!(
            "create table {schema}.orders (id int primary key, \
             customer_id int references {schema}.customers(id), \
             region text, part int, \
             foreign key (region, part) references {schema}.regions(code, part))"
        ),
        format!("insert into {schema}.customers values (1, 'Ada'), (2, 'Grace'), (3, 'Linus')"),
        format!("insert into {schema}.orders values (10, 2, null, null)"),
    ] {
        connection
            .execute(&statement)
            .await
            .unwrap_or_else(|error| panic!("{statement}: {error}"));
    }

    // The two-column key to regions isn't one a cell can follow.
    let keys = connection
        .foreign_keys(schema, "orders")
        .await
        .expect("keys");
    assert_eq!(
        keys,
        [ForeignKey {
            column: "customer_id".into(),
            schema: schema.into(),
            table: "customers".into(),
            target: "id".into(),
        }]
    );
    assert!(connection
        .foreign_keys(schema, "customers")
        .await
        .expect("none")
        .is_empty());

    // Following order 10's customer_id (2) reads customers where id = 2.
    let (_handle, cancellation) = cancellable_read();
    let followed = Condition {
        column: keys[0].target.clone(),
        operator: Operator::Equals,
        value: "2".into(),
    };
    let page = connection
        .table_page(
            schema,
            &keys[0].table,
            &[followed],
            None,
            0,
            10,
            cancellation,
        )
        .await
        .expect("customer 2");
    assert_eq!(
        page.rows.rows,
        [vec![Some("2".to_string()), Some("Grace".to_string())]]
    );

    connection
        .execute(&format!("drop schema {schema} cascade"))
        .await
        .expect("clean up");
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn hidden_columns_are_not_read_but_still_filter_and_sort() {
    let connection = connect_fixture().await;
    let schema = "db_connect_hiding";
    for sql in [
        format!("drop schema if exists {schema} cascade"),
        format!("create schema {schema}"),
        format!(
            r#"create table {schema}.notes (
                id int primary key, title text, "Secret Note" text, score int
            )"#
        ),
        format!(
            r#"insert into {schema}.notes values
                (1, 'one', 'a', 30), (2, 'two', 'b', 10), (3, 'three', 'c', 20)"#
        ),
    ] {
        connection
            .execute(&sql)
            .await
            .unwrap_or_else(|error| panic!("{sql}: {error}"));
    }

    // "id" is the key: it stays, whatever the saved list says.
    let hidden = [
        "Secret Note".to_string(),
        "score".to_string(),
        "id".to_string(),
    ];
    let filters = [Condition {
        column: "Secret Note".into(),
        operator: Operator::NotEquals,
        value: "c".into(),
    }];
    let sort = Sort {
        column: "score".into(),
        direction: SortDirection::Ascending,
    };
    let (_handle, cancellation) = cancellable_read();
    let page = connection
        .table_page_showing(
            schema,
            "notes",
            PageRequest {
                conditions: &filters,
                sort: Some(&sort),
                offset: 0,
                limit: 10,
                hidden: &hidden,
            },
            cancellation,
        )
        .await
        .expect("page without hidden columns");
    let names = |columns: &[Column]| columns.iter().map(|c| c.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&page.rows.columns), ["id", "title"]);
    assert_eq!(
        names(&page.columns),
        ["id", "title", "Secret Note", "score"]
    );
    // Filtered and sorted by hidden columns: score 10 (two), then 30 (one).
    assert_eq!(
        page.rows.rows,
        [
            vec![Some("2".to_string()), Some("two".to_string())],
            vec![Some("1".to_string()), Some("one".to_string())],
        ]
    );
    assert!(page.pageable);

    connection
        .execute(&format!("drop schema {schema} cascade"))
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn each_statement_reports_its_own_outcome() {
    let connection = connect_fixture().await;
    let sent = [
        "select 1 union all select 2".to_string(),
        "select * from no_such_table_here".to_string(),
        "select 3".to_string(),
    ];
    let error = connection
        .run_statements(&sent, 100)
        .await
        .expect_err("the second statement fails");
    assert_eq!(error.statement, 2);
    // The first ran and the failed one is reported; the third was not sent.
    assert_eq!(error.steps.len(), 2);
    assert_eq!(error.steps[0].rows, Some(2));
    assert_eq!(error.steps[0].error, None);
    assert_eq!(error.steps[1].sql, "select * from no_such_table_here");
    assert!(error.steps[1]
        .error
        .as_deref()
        .is_some_and(|message| message.contains("no_such_table_here")));

    let outcome = connection
        .run_statements(
            &["select 1".to_string(), "show server_version".to_string()],
            100,
        )
        .await
        .expect("both run");
    assert_eq!(outcome.steps.len(), 2);
    assert!(outcome
        .steps
        .iter()
        .all(|step| step.rows == Some(1) && step.error.is_none()));
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn the_row_limit_caps_reading_without_changing_the_sql() {
    let connection = connect_fixture().await;
    let rows = |outcome: &db_connect_gpui::db::QueryOutcome| {
        let set = outcome.result.as_ref().expect("rows");
        (set.rows.len(), set.truncated)
    };
    let many = connection
        .run_statements(&["select generate_series(1, 500)".to_string()], 100)
        .await
        .unwrap();
    assert_eq!(rows(&many), (100, true));
    // The statement's own LIMIT stands, and isn't reported as cut off.
    let own = connection
        .run_statements(&["select generate_series(1, 500) limit 5".to_string()], 100)
        .await
        .unwrap();
    assert_eq!(rows(&own), (5, false));
    let none = connection
        .run_statements(&["select generate_series(1, 500)".to_string()], usize::MAX)
        .await
        .unwrap();
    assert_eq!(rows(&none), (500, false));
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn a_long_result_reads_whole_and_pages_in_three_hundreds() {
    use db_connect_gpui::result_pages::{page_count, page_range, range_label};
    let connection = connect_fixture().await;
    let outcome = connection
        .run_statements(
            &["select n from generate_series(1, 1500) n".to_string()],
            10_000,
        )
        .await
        .unwrap();
    let set = outcome.result.expect("rows");
    assert_eq!(set.rows.len(), 1_500);
    assert!(!set.truncated);
    assert_eq!(page_count(set.rows.len()), 5);
    for page in 0..5 {
        let range = page_range(set.rows.len(), page);
        let first = set.rows[range.clone()][0][0].clone();
        assert_eq!(first, Some((page * 300 + 1).to_string()), "page {page}");
        assert_eq!(range.len(), 300);
    }
    assert_eq!(
        range_label(set.rows.len(), 1, set.truncated),
        "Rows 301–600 of 1,500"
    );
    assert_eq!(
        range_label(set.rows.len(), 4, set.truncated),
        "Rows 1,201–1,500 of 1,500"
    );
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn typed_and_raw_sql_filters_join_with_and() {
    let connection = connect_fixture().await;
    let schema = "db_connect_raw_filters";
    for statement in [
        format!("drop schema if exists {schema} cascade"),
        format!("create schema {schema}"),
        format!("create table {schema}.orders (id serial primary key)"),
        format!("insert into {schema}.orders select generate_series(1, 8)"),
    ] {
        connection.execute(&statement).await.expect("fixture");
    }
    let conditions = [
        Condition {
            column: "id".into(),
            operator: Operator::Greater,
            value: "3".into(),
        },
        Condition {
            column: String::new(),
            operator: Operator::RawSql,
            value: "id % 2 = 0 or id in (1, 5)".into(),
        },
    ];
    let (_handle, cancellation) = cancellable_read();
    let page = connection
        .table_page(schema, "orders", &conditions, None, 0, 4, cancellation)
        .await
        .expect("filtered page");
    let ids: Vec<_> = page
        .rows
        .rows
        .iter()
        .map(|row| row[0].clone().unwrap())
        .collect();
    // Without parentheses around the raw OR, id 1 would slip past id > 3.
    assert_eq!(ids, ["4", "5", "6", "8"]);

    // Raw SQL can't write: table reads are read-only.
    let (_handle, cancellation) = cancellable_read();
    let error = connection
        .table_page(
            schema,
            "orders",
            &[Condition {
                column: String::new(),
                operator: Operator::RawSql,
                value: format!("nextval('{schema}.orders_id_seq') > 0"),
            }],
            None,
            0,
            1,
            cancellation,
        )
        .await
        .expect_err("a write in a read-only read");
    assert!(error.to_string().contains("read-only"), "{error}");
    connection
        .execute(&format!("drop schema {schema} cascade"))
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn a_sleeping_session_shows_up_and_kill_ends_it() {
    let connection = connect_fixture().await;
    let sleeper = connect_fixture().await;
    let sleeping = tokio::spawn(async move {
        sleeper
            .run_statements(
                &["select pg_sleep(30), 'db_connect_sleeper'".to_string()],
                1,
            )
            .await
    });
    // Wait for the sleep to reach the server.
    let mut pid = None;
    for _ in 0..50 {
        let sessions = connection.sessions().await.expect("sessions");
        let query = sessions
            .columns
            .iter()
            .position(|column| column.name == "query")
            .unwrap();
        pid = sessions
            .rows
            .iter()
            .find(|row| {
                row[query]
                    .as_deref()
                    .is_some_and(|sql| sql.contains("db_connect_sleeper"))
            })
            .and_then(|row| row[0].as_deref()?.parse::<i32>().ok());
        if pid.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let pid = pid.expect("the sleeping session is listed");
    assert!(connection.terminate(pid).await.expect("terminate"));
    let ended = tokio::time::timeout(Duration::from_secs(5), sleeping)
        .await
        .expect("the sleep ends at once")
        .unwrap();
    assert!(ended.is_err(), "the killed session's query fails");
    // Already gone: nothing to end.
    assert!(!connection.terminate(pid).await.expect("terminate again"));
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn creates_a_database_that_then_opens() {
    let connection = connect_fixture().await;
    let name = "db_connect_created";
    connection
        .execute(&format!("drop database if exists {name}"))
        .await
        .unwrap();
    connection.create_database(name).await.expect("create");
    assert!(connection
        .databases()
        .await
        .unwrap()
        .iter()
        .any(|db| db == name));
    let opened = connection
        .connect_to(name, TIMEOUT)
        .await
        .expect("the new database opens");
    opened.close().await;
    // A second time, the server says it exists.
    let error = connection.create_database(name).await.unwrap_err();
    assert!(error.to_string().contains("already exists"), "{error}");
    connection
        .execute(&format!("drop database {name}"))
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn reconnects_after_the_server_drops_the_connection() {
    let password = std::env::var("DB_PASSWORD").unwrap_or_else(|_| "db_connect".to_string());
    let dropped = Connection::connect(from_env(&password), TIMEOUT)
        .await
        .unwrap();
    let admin = Connection::connect(from_env(&password), TIMEOUT)
        .await
        .unwrap();

    // Name this connection's session, so only it is ended and the tests
    // running alongside keep theirs.
    dropped
        .execute("set application_name = 'db_connect_reconnect'")
        .await
        .unwrap();
    let ended = admin
        .execute(
            "select pg_terminate_backend(pid) from pg_stat_activity \
             where application_name = 'db_connect_reconnect'",
        )
        .await
        .unwrap();
    assert!(ended >= 1, "the marked session should have been ended");

    dropped.reconnect().await.unwrap();
    let read = dropped
        .run_statements(&["select 41 + 1 as answer".to_string()], 1)
        .await
        .unwrap();
    let rows = read.result.unwrap().rows;
    assert_eq!(rows[0][0].as_deref(), Some("42"));
    assert!(!dropped.is_closed());
}

/// An SSH server that forwards to the database, from `SSH_PORT`, `SSH_USER`
/// and `SSH_KEY` (a private key it accepts). Its key starts out unknown.
fn ssh_from_env(known_hosts: &std::path::Path) -> Option<SshConfig> {
    let port = std::env::var("SSH_PORT").ok()?.parse().ok()?;
    Some(SshConfig {
        host: "127.0.0.1".into(),
        port,
        user: std::env::var("SSH_USER").ok()?,
        auth: SshAuth::Key {
            path: std::env::var("SSH_KEY").ok()?.into(),
            passphrase: None,
        },
        known_hosts: Some(known_hosts.to_path_buf()),
        trust: None,
    })
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance and an SSH server (SSH_PORT, SSH_USER, SSH_KEY)"]
async fn connects_through_an_ssh_tunnel_after_trusting_its_key() {
    let dir = tempfile::tempdir().unwrap();
    let known_hosts = dir.path().join("known_hosts");
    let Some(ssh) = ssh_from_env(&known_hosts) else {
        eprintln!("skipped: set SSH_PORT, SSH_USER and SSH_KEY to run it");
        return;
    };
    let password = std::env::var("DB_PASSWORD").unwrap_or_else(|_| "db_connect".to_string());
    let mut config = from_env(&password);
    config.extras.ssh = Some(ssh.clone());

    // An unknown key stops the connection and names its fingerprint.
    let fingerprint = match Connection::connect(config.clone(), TIMEOUT).await {
        Err(DbError::Ssh(SshError::UnknownHost { fingerprint, .. })) => fingerprint,
        other => panic!("expected an unknown host key, got {:?}", other.err()),
    };
    assert!(fingerprint.starts_with("SHA256:"), "{fingerprint}");
    assert!(!known_hosts.exists());

    // Trusted, it is recorded, and the database answers through the tunnel.
    let mut trusted = config.clone();
    trusted.extras.ssh.as_mut().unwrap().trust = Some(fingerprint);
    let connection = Connection::connect(trusted, TIMEOUT).await.unwrap();
    let read = connection
        .run_statements(&["select current_database(), 6 * 7".to_string()], 1)
        .await
        .unwrap();
    let row = &read.result.unwrap().rows[0];
    assert_eq!(row[1].as_deref(), Some("42"));
    assert!(std::fs::read_to_string(&known_hosts)
        .unwrap()
        .contains("[127.0.0.1]:"));
    connection.close().await;

    // Known now, it connects without asking.
    let again = Connection::connect(config.clone(), TIMEOUT).await.unwrap();
    again.close().await;

    // A different key for the same host is refused, trust or not.
    let other_key =
        std::fs::read_to_string(format!("{}.pub", std::env::var("SSH_KEY").unwrap())).unwrap();
    let port = std::env::var("SSH_PORT").unwrap();
    std::fs::write(
        &known_hosts,
        format!("[127.0.0.1]:{port} {}\n", other_key.trim()),
    )
    .unwrap();
    match Connection::connect(config, TIMEOUT).await {
        Err(DbError::Ssh(SshError::HostKeyChanged { line, .. })) => assert_eq!(line, 1),
        other => panic!("expected a changed host key, got {:?}", other.err()),
    }
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn bootstrap_sql_runs_on_every_new_session() {
    let password = std::env::var("DB_PASSWORD").unwrap_or_else(|_| "db_connect".to_string());
    let mut config = from_env(&password);
    config.extras.bootstrap =
        "SET search_path TO db_connect_boot, public; SET datestyle = 'ISO, DMY'".into();
    let connection = Connection::connect(config.clone(), TIMEOUT).await.unwrap();
    let show = |connection: Connection| async move {
        let mut values = Vec::new();
        for setting in ["search_path", "datestyle"] {
            let read = connection
                .run_statements(&[format!("show {setting}")], 1)
                .await
                .unwrap();
            values.push(read.result.unwrap().rows[0][0].clone().unwrap());
        }
        values
    };
    // Both statements ran, as the editor sees them.
    assert_eq!(
        show(connection.clone()).await,
        ["db_connect_boot, public", "ISO, DMY"]
    );

    // ⌘K's other databases run it too.
    let other = connection.connect_to("postgres", TIMEOUT).await;
    if let Ok(other) = other {
        assert_eq!(show(other.clone()).await[1], "ISO, DMY");
        other.close().await;
    }
    connection.close().await;

    // A bootstrap the server refuses stops the connection with its error.
    config.extras.bootstrap = "SET no_such_setting = 1".into();
    let error = Connection::connect(config, TIMEOUT).await.err().unwrap();
    assert!(error.to_string().contains("no_such_setting"), "{error}");
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn a_one_second_query_timeout_stops_a_long_sleep() {
    let password = std::env::var("DB_PASSWORD").unwrap_or_else(|_| "db_connect".to_string());
    // Its own timeout, so the tests running beside it keep the default.
    let connection = Connection::connect(from_env(&password), TIMEOUT)
        .await
        .unwrap()
        .with_statement_timeout(Duration::from_secs(1));
    let started = std::time::Instant::now();
    let error = connection
        .run_statements(&["select pg_sleep(5)".to_string()], 1)
        .await
        .err()
        .expect("the timeout stops it");
    assert!(
        error.message.contains("statement timeout"),
        "{}",
        error.message
    );
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "{:?}",
        started.elapsed()
    );

    // The default every other connection uses follows Settings, read when
    // each read starts.
    assert_eq!(
        db_connect_gpui::db::statement_timeout(),
        Duration::from_secs(30)
    );
    connection.close().await;
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL instance"]
async fn a_table_is_counted_until_its_estimate_passes_the_threshold() {
    use db_connect_gpui::db::RowCount;
    let password = std::env::var("DB_PASSWORD").unwrap_or_else(|_| "db_connect".to_string());
    let connection = Connection::connect(from_env(&password), TIMEOUT)
        .await
        .unwrap();
    let schema = "db_connect_counting";
    connection
        .execute(&format!("drop schema if exists {schema} cascade"))
        .await
        .unwrap();
    connection
        .execute(&format!("create schema {schema}"))
        .await
        .unwrap();
    connection
        .execute(&format!(
            "create table {schema}.items as select n from generate_series(1, 2500) n"
        ))
        .await
        .unwrap();

    // Never analyzed: no estimate, so it is counted whatever the threshold.
    assert_eq!(
        connection.row_count(schema, "items", 0).await.unwrap(),
        RowCount::Exact(2500)
    );
    connection
        .execute(&format!("analyze {schema}.items"))
        .await
        .unwrap();
    assert_eq!(
        connection
            .row_count(schema, "items", 100_000)
            .await
            .unwrap(),
        RowCount::Exact(2500)
    );
    match connection.row_count(schema, "items", 1_000).await.unwrap() {
        RowCount::Estimated(estimate) => assert!((2000..=3000).contains(&estimate), "{estimate}"),
        exact => panic!("expected an estimate, got {exact:?}"),
    }
    connection
        .execute(&format!("drop schema {schema} cascade"))
        .await
        .unwrap();
}
