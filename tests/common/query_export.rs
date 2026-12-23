use db_connect_gpui::{
    db::{cancellable_read, Connection},
    export::{self, Destination, Format, Item, Options, Source},
};

pub async fn check(db: Connection) {
    let sql = "select 1 as n union all select 2 union all select 3 order by n limit 2";
    let complete = db.run_statements(&[sql.into()], 2).await.unwrap();
    assert!(complete.export_sql().is_none());
    let batch = db
        .run_statements(&["select 1".into(), sql.into()], 1)
        .await
        .unwrap();
    assert!(batch.export_sql().is_none());
    let outcome = db.run_statements(&[sql.into()], 1).await.unwrap();
    let original = outcome.export_sql().unwrap().to_owned();
    let rows = outcome.result.unwrap();
    assert!(rows.truncated);
    let source = Source::rows("result");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("result.csv");
    let run = |item, cancellation| {
        export::run(
            db.clone(),
            vec![item],
            vec![cancellation],
            Format::Csv,
            Options::default(),
            Destination::File(path.clone()),
            Default::default(),
        )
    };
    let (_handle, cancel) = cancellable_read();
    run(
        Item::Rows {
            source: source.clone(),
            rows,
        },
        cancel,
    )
    .await
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(&path)
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        ["n", "1"]
    );

    let query = |sql| Item::Query {
        source: source.clone(),
        sql,
    };
    let (_handle, cancel) = cancellable_read();
    run(query(original), cancel).await.unwrap();
    assert_eq!(
        std::fs::read_to_string(&path)
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        ["n", "1", "2"]
    );

    let (_handle, cancel) = cancellable_read();
    run(query("select 1 as n where 1=0".into()), cancel)
        .await
        .unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap().trim(), "n");

    for invalid in [
        "select 1; select 2",
        "delete from missing returning id",
        "select 1 into outfile 'x'",
    ] {
        let (_handle, cancel) = cancellable_read();
        assert!(run(query(invalid.into()), cancel).await.is_err());
    }
    let (handle, cancel) = cancellable_read();
    drop(handle);
    assert_eq!(
        run(query(sql.into()), cancel).await,
        Err(export::Failure::Cancelled)
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap().trim(), "n");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}
