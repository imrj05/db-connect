//! Set MONGODB_TEST_URI to a disposable server and run `cargo test --test mongo -- --ignored`.

use bson::{doc, oid::ObjectId};
use db_connect_gpui::db::mongo::{Change, Mongo};
use mongodb::Client;
use serde_json::json;

#[tokio::test]
#[ignore = "creates and drops a scratch database on MONGODB_TEST_URI"]
async fn write_documents_by_original_id() -> Result<(), String> {
    let uri = std::env::var("MONGODB_TEST_URI").expect("set MONGODB_TEST_URI");
    let client = Client::with_uri_str(&uri)
        .await
        .map_err(|_| "Invalid test URI")?;
    let name = format!("db_connect_test_{}", ObjectId::new());
    let db = client.database(&name);
    let result = async {
        let (mongo, _) = Mongo::connect(uri).await?;
        let text = r#"{"_id":{"z":{"$numberLong":"7"},"a":1},"secret":"private-value"}"#;
        mongo.write(&name, "items", Change::insert(text)?).await?;
        let duplicate = mongo.write(&name, "items", Change::insert(text)?).await;
        let page = mongo.page(&name, "items", "", 0).await?;
        let mut edited = page
            .documents
            .first()
            .ok_or("Missing inserted document")?
            .clone();
        edited
            .as_object_mut()
            .ok_or("Expected an object")?
            .remove("secret");
        edited["updated"] = json!(true);
        // Identical replacement is still a match and must succeed.
        for _ in 0..2 {
            mongo
                .write(
                    &name,
                    "items",
                    Change::replace(&page, 0, &edited.to_string())?,
                )
                .await?;
        }
        let stored = db
            .collection::<bson::Document>("items")
            .find_one(doc! { "_id": { "z": 7_i64, "a": 1 } })
            .await
            .map_err(|_| "Read failed")?;
        mongo
            .write(&name, "items", Change::delete(&page, 0)?)
            .await?;
        let missing_delete = mongo.write(&name, "items", Change::delete(&page, 0)?).await;
        let missing_replace = mongo
            .write(
                &name,
                "items",
                Change::replace(&page, 0, &edited.to_string())?,
            )
            .await;
        let remaining = mongo.page(&name, "items", "", 0).await?;
        Ok::<_, String>((
            duplicate,
            stored,
            missing_delete,
            missing_replace,
            remaining,
        ))
    }
    .await;
    db.drop()
        .await
        .map_err(|_| "Could not drop scratch database")?;
    let (duplicate, stored, missing_delete, missing_replace, remaining) = result?;
    assert!(!duplicate.unwrap_err().contains("private-value"));
    assert_eq!(
        stored,
        Some(doc! { "_id": { "z": 7_i64, "a": 1 }, "updated": true })
    );
    for missing in [missing_delete, missing_replace] {
        assert!(missing.unwrap_err().contains("no longer exists"));
    }
    assert!(remaining.documents.is_empty());
    Ok(())
}

#[tokio::test]
#[ignore = "creates and drops a scratch database on MONGODB_TEST_URI"]
async fn browse_and_filter_documents() -> Result<(), String> {
    let uri = std::env::var("MONGODB_TEST_URI").expect("set MONGODB_TEST_URI");
    let client = Client::with_uri_str(&uri)
        .await
        .map_err(|_| "Invalid test URI")?;
    let name = format!("db_connect_test_{}", ObjectId::new());
    let db = client.database(&name);
    let marker = ObjectId::new();
    let result = async {
        db.collection::<bson::Document>("items")
            .insert_many(
                (0..51)
                    .rev()
                    .map(|i| doc! { "_id": i, "n": i as i64, "marker": marker }),
            )
            .await
            .map_err(|_| "Could not seed scratch collection")?;
        let (mongo, databases) = Mongo::connect(uri).await?;
        let collections = mongo.collections(&name).await?;
        let first = mongo.page(&name, "items", "", 0).await?;
        let second = mongo.page(&name, "items", "{}", 1).await?;
        let filter = json!({"marker": {"$oid": marker.to_hex()}, "_id": {"$gt": 0}});
        let filtered = mongo.page(&name, "items", &filter.to_string(), 0).await?;
        Ok::<_, String>((databases, collections, first, second, filtered))
    }
    .await;
    db.drop()
        .await
        .map_err(|_| "Could not drop scratch database")?;
    let (databases, collections, first, second, filtered) = result?;
    assert!(databases.contains(&name));
    assert_eq!(collections, ["items"]);
    assert_eq!(first.documents.len(), 50);
    assert!(first.has_next);
    assert_eq!(first.documents[0]["_id"], json!({"$numberInt": "0"}));
    assert_eq!(first.documents[49]["n"], json!({"$numberLong": "49"}));
    assert_eq!(second.documents.len(), 1);
    assert!(!second.has_next);
    assert_eq!(second.documents[0]["_id"], json!({"$numberInt": "50"}));
    assert_eq!(filtered.documents.len(), 50);
    assert!(!filtered.has_next);
    assert_eq!(filtered.documents[0]["_id"], json!({"$numberInt": "1"}));
    Ok(())
}
