//! REDIS_TEST_URI must point to a disposable Redis. Run `cargo test --test redis -- --ignored`.

use bson::oid::ObjectId;
use db_connect_gpui::db::redis::{Change, Redis};
use redis::{cmd, pipe, Client};
use std::collections::{BTreeMap, BTreeSet};

#[tokio::test]
#[ignore = "writes scratch keys on REDIS_TEST_URI"]
async fn redis_browse() -> Result<(), String> {
    let uri = std::env::var("REDIS_TEST_URI").expect("set REDIS_TEST_URI");
    let mut seed = Client::open(uri.as_str())
        .map_err(|_| "Invalid test URI")?
        .get_multiplexed_async_connection_with_config(
            &redis::AsyncConnectionConfig::new()
                .set_connection_timeout(Some(std::time::Duration::from_secs(10)))
                .set_response_timeout(Some(std::time::Duration::from_secs(10))),
        )
        .await
        .map_err(|_| "Test connection failed")?;
    let db = Redis::connect(uri).await?;
    let prefix = format!("db-connect:{}:", ObjectId::new());
    let mut binary = prefix.as_bytes().to_vec();
    binary.push(255);
    let text = format!("{}é{}", "a".repeat(16383), "b".repeat(18000));
    let mut setup = pipe();
    setup
        .cmd("SET")
        .arg(&binary)
        .arg(&text)
        .arg("EX")
        .arg(300)
        .ignore();
    let mut expected = BTreeSet::from([binary.clone()]);
    let mut expected_rows = BTreeMap::new();
    for i in 0..650 {
        let key = format!("{prefix}{i}");
        expected.insert(key.as_bytes().to_vec());
        setup.cmd("SET").arg(key).arg(i).arg("EX").arg(300).ignore();
        expected_rows.insert(i.to_string(), (i + 10).to_string());
    }
    for (kind, command) in [
        ("list", "RPUSH"),
        ("set", "SADD"),
        ("hash", "HSET"),
        ("zset", "ZADD"),
    ] {
        let name = format!("{prefix}{kind}");
        expected.insert(name.as_bytes().to_vec());
        setup.cmd(command).arg(name);
        for i in 0..650 {
            match kind {
                "hash" => setup.arg(i).arg(i + 10),
                "zset" => setup.arg(i + 10).arg(i),
                "list" => setup.arg(i + 10),
                _ => setup.arg(i),
            };
        }
        setup.ignore();
    }
    setup
        .query_async::<()>(&mut seed)
        .await
        .map_err(|_| "Failed to seed test keys")?;
    let mut cursor = 0;
    let mut found = BTreeSet::new();
    let mut pages = 0;
    loop {
        let page = db.scan(&format!("{prefix}*"), cursor).await?;
        pages += 1;
        for key in page.keys {
            if key.kind == "string" {
                assert!((0..=300).contains(&key.ttl));
            } else {
                assert_eq!(key.ttl, -1);
            }
            found.insert(key.name);
        }
        cursor = page.cursor;
        if cursor == 0 {
            break;
        }
    }
    assert!(pages > 1);
    assert_eq!(found, expected);
    let mut value = String::new();
    loop {
        let page = db.preview(&binary, cursor).await?.ok_or("Missing string")?;
        assert_eq!(page.key.name, binary);
        assert!(page.editable.is_empty());
        assert_eq!(page.rows[0].0, "");
        value.push_str(&page.rows[0].1);
        cursor = page.cursor;
        if cursor == 0 {
            break;
        }
    }
    assert_eq!(value, text);
    for kind in ["list", "set", "hash", "zset"] {
        let name = format!("{prefix}{kind}");
        let mut rows = BTreeMap::new();
        loop {
            let page = db
                .preview(name.as_bytes(), cursor)
                .await?
                .ok_or("Missing collection")?;
            assert_eq!(page.key.kind, kind);
            if kind == "hash" {
                assert!(page
                    .editable
                    .iter()
                    .map(Option::as_ref)
                    .eq(page.rows.iter().map(Some)));
            } else {
                assert!(page.editable.is_empty());
            }
            rows.extend(page.rows);
            cursor = page.cursor;
            if cursor == 0 {
                break;
            }
        }
        if kind == "set" {
            assert!(rows.values().all(String::is_empty));
            assert!(rows.keys().eq(expected_rows.keys()));
        } else {
            assert_eq!(rows, expected_rows);
        }
    }
    let hash = format!("{prefix}hash");
    let hash = hash.as_bytes();
    let field = " \té\n ";
    let set_field = |field: &str| Change::SetField {
        field: field.into(),
        value: "new\nvalue ".into(),
    };
    assert!(db.write(&binary, set_field(field)).await.is_err());
    assert!(db
        .write(hash, Change::SetString("wrong".into()))
        .await
        .is_err());
    assert!(db.write(hash, set_field(field)).await.is_err());
    for seconds in [0, u64::MAX] {
        assert!(db.write(&binary, Change::SetExpiry(seconds)).await.is_err());
    }
    db.write(&binary, Change::SetString(" café\n".into()))
        .await?;
    let page = db
        .preview(&binary, 0)
        .await?
        .ok_or("Missing edited string")?;
    assert_eq!(page.editable, [Some((String::new(), " café\n".into()))]);
    assert!((1..=300).contains(&page.key.ttl));
    db.write(&binary, Change::Persist).await?;
    assert_eq!(db.preview(&binary, 0).await?.unwrap().key.ttl, -1);
    db.write(&binary, Change::Delete).await?;
    assert!(db.preview(&binary, 0).await?.is_none());
    for change in [
        Change::SetString("missing".into()),
        set_field(field),
        Change::SetExpiry(1),
        Change::Persist,
        Change::Delete,
    ] {
        assert!(db.write(&binary, change).await.is_err());
    }
    assert!(db.preview(&binary, 0).await?.is_none());

    // A binary field and its literal hex lookalike must not share an edit target.
    let scratch = format!("{prefix}fields");
    let scratch = scratch.as_bytes();
    expected.insert(scratch.to_vec());
    let full = "é".repeat(9000);
    cmd("HSET")
        .arg(scratch)
        .arg(field)
        .arg(&full)
        .arg(b"\xff".as_slice())
        .arg("binary")
        .arg("0xff")
        .arg("literal")
        .arg("nul")
        .arg("a\0b")
        .query_async::<usize>(&mut seed)
        .await
        .map_err(|_| "Failed to seed fields")?;
    db.write(scratch, Change::SetExpiry(120)).await?;
    for (edit, value) in [(false, &full[..]), (true, "new\nvalue ")] {
        if edit {
            db.write(scratch, set_field(field)).await?;
        }
        let mut fields = BTreeMap::new();
        loop {
            let page = db.preview(scratch, cursor).await?.ok_or("Missing hash")?;
            assert!((1..=120).contains(&page.key.ttl));
            assert_eq!(page.editable.len(), page.rows.len());
            fields.extend(page.rows.into_iter().zip(page.editable));
            cursor = page.cursor;
            if cursor == 0 {
                break;
            }
        }
        assert_eq!(fields.len(), 4);
        assert_eq!(fields[&("0xff".into(), "binary".into())], None);
        assert_eq!(fields[&("nul".into(), "0x610062".into())], None);
        for row in [
            ("0xff".into(), "literal".into()),
            (field.into(), value.into()),
        ] {
            assert_eq!(fields[&row].as_ref(), Some(&row));
        }
    }
    cmd("DEL")
        .arg(expected.into_iter().collect::<Vec<_>>())
        .query_async::<usize>(&mut seed)
        .await
        .map_err(|_| "Test cleanup failed")?;
    assert!(db.preview(&binary, 0).await?.is_none());
    Ok(())
}
