//! MongoDB browsing and single-document writes. Run these futures on the database runtime.

use std::{future::Future, time::Duration};

use bson::{doc, Bson, Document, RawDocumentBuf};
use futures_util::TryStreamExt;
use mongodb::{options::Collation, Client};
use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::Value;
use tokio::time::timeout;

pub const PAGE_SIZE: usize = 50;

#[derive(Clone)]
pub struct Mongo(Client);

#[derive(Debug, Default)]
pub struct Page {
    pub documents: Vec<Value>,
    pub has_next: bool,
    // Extended JSON is ambiguous: a literal document can look like a type wrapper.
    originals: Vec<Document>,
}

impl Page {
    fn push(&mut self, document: Document) {
        self.documents
            .push(Bson::Document(document.clone()).into_canonical_extjson());
        self.originals.push(document);
    }

    fn target(&self, index: usize) -> Result<(&Document, Document), String> {
        let original = self
            .originals
            .get(index)
            .ok_or("Select a document first.")?;
        let id = original.get("_id").ok_or("Document has no _id.")?;
        Ok((original, doc! { "_id": { "$eq": id.clone() } }))
    }
}

/// Construct through the validating methods, not arbitrary write filters.
#[derive(Debug)]
pub enum Change {
    #[non_exhaustive]
    Insert { document: Document },
    #[non_exhaustive]
    Replace {
        filter: Document,
        replacement: Document,
    },
    #[non_exhaustive]
    Delete { filter: Document },
}

impl Change {
    pub fn insert(text: &str) -> Result<Self, String> {
        Ok(Self::Insert {
            document: parse_document(text, None)?,
        })
    }

    pub fn replace(page: &Page, index: usize, text: &str) -> Result<Self, String> {
        let (original, filter) = page.target(index)?;
        let replacement = parse_document(text, Some(original))?;
        Ok(Self::Replace {
            filter,
            replacement,
        })
    }

    pub fn delete(page: &Page, index: usize) -> Result<Self, String> {
        let (_, filter) = page.target(index)?;
        Ok(Self::Delete { filter })
    }
}

impl Mongo {
    pub async fn connect(uri: String) -> Result<(Mongo, Vec<String>), String> {
        if !uri.starts_with("mongodb://") {
            return Err("Use a mongodb:// connection URL.".into());
        }
        request(
            Duration::from_secs(10),
            "connect or list databases",
            async {
                let client = Client::with_uri_str(uri).await?;
                let mut names = client.list_database_names().await?;
                names.sort_unstable();
                Ok((Mongo(client), names))
            },
        )
        .await
    }

    pub async fn collections(&self, database: &str) -> Result<Vec<String>, String> {
        request(super::statement_timeout(), "list collections", async {
            let mut names = self.0.database(database).list_collection_names().await?;
            names.sort_unstable();
            Ok(names)
        })
        .await
    }

    pub async fn write(
        &self,
        database: &str,
        collection: &str,
        change: Change,
    ) -> Result<(), String> {
        let target = self
            .0
            .database(database)
            .collection::<RawDocumentBuf>(collection);
        // Do not let a collection's case-insensitive collation match another string ID.
        let exact = Collation::builder().locale("simple".to_owned()).build();
        let count = timeout(super::statement_timeout(), async {
            Ok::<_, mongodb::error::Error>(match change {
                Change::Insert { document } => {
                    target
                        .insert_one(RawDocumentBuf::try_from(document)?)
                        .await?;
                    1
                }
                Change::Replace {
                    filter,
                    replacement,
                } => {
                    target
                        .replace_one(filter, RawDocumentBuf::try_from(replacement)?)
                        .collation(exact)
                        .upsert(false)
                        .await?
                        .matched_count
                }
                Change::Delete { filter } => {
                    target
                        .delete_one(filter)
                        .collation(exact)
                        .await?
                        .deleted_count
                }
            })
        })
        .await
        .map_err(|_| "MongoDB write timed out. It may have been applied. Refresh before retrying.")?
        .map_err(|_| "Could not confirm MongoDB write. Refresh before retrying.")?;
        if count == 0 {
            return Err("Document no longer exists. Refresh and try again.".into());
        }
        Ok(())
    }

    /// Fetch a zero-based page in canonical Extended JSON.
    pub async fn page(
        &self,
        database: &str,
        collection: &str,
        filter: &str,
        page: usize,
    ) -> Result<Page, String> {
        let filter = parse_filter(filter)?;
        let skip = page
            .checked_mul(PAGE_SIZE)
            .filter(|&n| n <= i64::MAX as usize)
            .ok_or("Page number is too large.")?;
        let duration = super::statement_timeout();
        request(duration, "read documents", async {
            let mut cursor = self
                .0
                .database(database)
                .collection::<RawDocumentBuf>(collection)
                .find(filter)
                .sort(doc! { "_id": 1 })
                .skip(skip as u64)
                .limit((PAGE_SIZE + 1) as i64)
                .max_time(duration)
                .await?;
            let mut result = Page::default();
            while let Some(document) = cursor.try_next().await? {
                if result.documents.len() == PAGE_SIZE {
                    result.has_next = true;
                    break;
                }
                result.push(Document::try_from(document)?);
            }
            Ok(result)
        })
        .await
    }
}

// Bound the entire operation, including cursor batches. Driver errors can contain URI or query data.
async fn request<T>(
    duration: Duration,
    action: &str,
    operation: impl Future<Output = mongodb::error::Result<T>>,
) -> Result<T, String> {
    timeout(duration, operation)
        .await
        .map_err(|_| "MongoDB request timed out.")?
        .map_err(|_| format!("Could not {action} in MongoDB."))
}

// Value's default deserializer silently accepts duplicate keys, even inside arrays.
struct Unique(Value);

impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(UniqueVisitor)
    }
}

struct UniqueVisitor;

impl<'de> Visitor<'de> for UniqueVisitor {
    type Value = Unique;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("JSON with unique field names")
    }

    fn visit_unit<E>(self) -> Result<Unique, E> {
        Ok(Unique(Value::Null))
    }
    fn visit_bool<E>(self, v: bool) -> Result<Unique, E> {
        Ok(Unique(v.into()))
    }
    fn visit_i64<E>(self, v: i64) -> Result<Unique, E> {
        Ok(Unique(v.into()))
    }
    fn visit_u64<E>(self, v: u64) -> Result<Unique, E> {
        Ok(Unique(v.into()))
    }
    fn visit_f64<E>(self, v: f64) -> Result<Unique, E> {
        Ok(Unique(v.into()))
    }
    fn visit_str<E>(self, v: &str) -> Result<Unique, E> {
        Ok(Unique(v.into()))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Unique, A::Error> {
        let mut items = Vec::new();
        while let Some(Unique(item)) = seq.next_element()? {
            items.push(item);
        }
        Ok(Unique(Value::Array(items)))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Unique, A::Error> {
        let mut fields = serde_json::Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if fields.contains_key(&key) {
                return Err(de::Error::custom("duplicate field"));
            }
            if key.contains('\0') {
                return Err(de::Error::custom("invalid field"));
            }
            let Unique(value) = map.next_value()?;
            fields.insert(key, value);
        }
        Ok(Unique(Value::Object(fields)))
    }
}

fn parse_document(text: &str, original: Option<&Document>) -> Result<Document, String> {
    let Unique(value) = serde_json::from_str(text).map_err(|err| {
        let reason = if err.to_string().starts_with("duplicate field") {
            "Duplicate JSON field"
        } else {
            "Invalid JSON"
        };
        format!(
            "{reason} at line {}, column {}.",
            err.line(),
            err.column().max(1)
        )
    })?;
    let prefix = &text[..text.len() - text.trim_start().len()];
    let start = format!(
        "line {}, column {}",
        prefix.matches('\n').count() + 1,
        prefix.rsplit('\n').next().unwrap_or_default().len() + 1
    );
    let invalid = |_| format!("Invalid Extended JSON in document starting at {start}.");
    let Value::Object(fields) = value else {
        return Err(format!("Expected a document object at {start}."));
    };
    if let Some(old) = original {
        if fields.get("_id") != Some(&old["_id"].clone().into_canonical_extjson()) {
            return Err("The original _id must be present and unchanged.".into());
        }
        return edited_document(fields, old).map_err(invalid);
    }
    match Bson::try_from(fields).map_err(invalid)? {
        Bson::Document(document) => Ok(document),
        _ => Err(format!("Expected a document object at {start}.")),
    }
}

fn edited_document(
    fields: serde_json::Map<String, Value>,
    old: &Document,
) -> bson::error::Result<Document> {
    let mut result = Document::new();
    for (key, value) in fields {
        let item = edited_bson(value, old.get(&key))?;
        result.insert(key, item);
    }
    Ok(result)
}

// Keep the actual BSON for unchanged subtrees, including literal Extended JSON lookalikes.
fn edited_bson(value: Value, original: Option<&Bson>) -> bson::error::Result<Bson> {
    if let Some(old) = original {
        if value == old.clone().into_canonical_extjson() {
            return Ok(old.clone());
        }
    }
    match (value, original) {
        (Value::Object(fields), Some(Bson::Document(old)))
            if !fields
                .keys()
                .any(|k| k.starts_with('$') && !old.contains_key(k)) =>
        {
            edited_document(fields, old).map(Bson::Document)
        }
        (Value::Array(items), Some(Bson::Array(old))) => items
            .into_iter()
            .enumerate()
            .map(|(i, item)| edited_bson(item, old.get(i)))
            .collect::<Result<_, _>>()
            .map(Bson::Array),
        (value, _) => Bson::try_from(value),
    }
}

fn parse_filter(filter: &str) -> Result<Document, String> {
    if filter.trim().is_empty() {
        return Ok(Document::new());
    }
    let value: Value = serde_json::from_str(filter).map_err(|err| {
        format!(
            "Invalid JSON at line {}, column {}.",
            err.line(),
            err.column()
        )
    })?;
    match Bson::try_from(value).map_err(|_| "Invalid MongoDB Extended JSON.")? {
        Bson::Document(document) => Ok(document),
        _ => Err("Filter must be an Extended JSON object.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bson::oid::ObjectId;

    #[test]
    fn rejects_invalid_writes_without_echoing_values() {
        for text in [
            "",
            " \n",
            "[]",
            "null",
            "42",
            r#"{"$numberInt":"1"}"#,
            r#"{"x":{"$oid":"secret"}}"#,
            r#"{"secret":1,"secret":2}"#,
            r#"{"a":[{"x":1,"\u0078":2}]}"#,
            "{\n  secret}",
        ] {
            let error = Change::insert(text).err().expect("invalid document");
            assert!(
                error.contains("line") && error.contains("column"),
                "{error}"
            );
            assert!(!error.contains("secret"));
        }
        let error = Change::insert("{\n  \"secret\":1,\n  \"secret\":2}").unwrap_err();
        assert!(
            error.contains("Duplicate JSON field at line 3, column"),
            "{error}"
        );
        let error = Change::insert("{\n  bad}").err().unwrap();
        assert!(error.contains("line 2, column 3"));
        assert!(Change::insert(r#"{"n":{"$numberLong":"42"}}"#).is_ok());
    }

    #[test]
    fn changes_keep_original_bson_and_require_immutable_id() {
        let id = doc! { "z": 42_i64, "a": 1 };
        let mut page = Page::default();
        page.push(doc! { "_id": id.clone(), "nested": [{ "literal": {"$oid": "0123456789abcdef01234567"}, "x": 0 }] });
        let mut edited = page.documents[0].clone();
        edited["nested"][0]["x"] = Value::from(1);
        let Change::Replace {
            filter,
            replacement,
        } = Change::replace(&page, 0, &edited.to_string()).unwrap()
        else {
            panic!()
        };
        assert_eq!(filter, doc! { "_id": { "$eq": id.clone() } });
        assert_eq!(
            replacement
                .get_document("_id")
                .unwrap()
                .keys()
                .collect::<Vec<_>>(),
            ["z", "a"]
        );
        assert_eq!(
            replacement["nested"],
            Bson::Array(vec![Bson::Document(
                doc! { "literal": {"$oid": "0123456789abcdef01234567"}, "x": 1 }
            )])
        );
        let Change::Delete { filter: deletion } = Change::delete(&page, 0).unwrap() else {
            panic!()
        };
        assert_eq!(deletion, filter);
        for text in ["{}", r#"{"_id":null}"#, r#"{"_id":{"z":42,"a":1}}"#] {
            assert!(Change::replace(&page, 0, text).is_err());
        }
        assert!(Change::delete(&page, 1).is_err());
        page.push(doc! {});
        assert!(Change::delete(&page, 1).is_err());
    }

    #[test]
    fn literal_wrapper_id_cannot_become_an_object_id_or_query() {
        for id in [
            doc! { "$oid": "0123456789abcdef01234567" },
            doc! { "$ne": null },
        ] {
            let mut page = Page::default();
            let raw = RawDocumentBuf::try_from(doc! { "_id": id.clone(), "x": false }).unwrap();
            page.push(Document::try_from(raw).unwrap());
            let mut edited = page.documents[0].clone();
            edited["x"] = Value::Bool(true);
            let Change::Replace {
                filter,
                replacement,
            } = Change::replace(&page, 0, &edited.to_string()).unwrap()
            else {
                panic!()
            };
            assert_eq!(filter, doc! { "_id": { "$eq": id.clone() } });
            assert_eq!(replacement.get_document("_id").unwrap(), &id);
        }
    }

    #[test]
    fn blank_and_typed_filters() {
        assert_eq!(parse_filter(" \n").unwrap(), doc! {});
        let filter = parse_filter(
            r#"{"_id":{"$oid":"0123456789abcdef01234567"},"n":{"$gt":{"$numberLong":"42"}}}"#,
        )
        .unwrap();
        assert_eq!(
            filter,
            doc! { "_id": ObjectId::parse_str("0123456789abcdef01234567").unwrap(),
            "n": { "$gt": 42_i64 } }
        );
    }

    #[test]
    fn rejects_non_documents_and_invalid_extended_json() {
        for filter in [
            "[]",
            "null",
            "42",
            r#"{"x":{"$oid":"bad"}}"#,
            r#"{"$numberInt":"1"}"#,
        ] {
            assert!(parse_filter(filter).is_err(), "{filter}");
        }
        let error = parse_filter("{\n  bad}").unwrap_err();
        assert!(error.contains("line 2") && error.contains("column 3"));
    }

    #[tokio::test]
    async fn invalid_uris_do_not_echo_credentials() {
        for uri in [
            "https://user:secret@localhost",
            "mongodb://user:secret@localhost:bad",
        ] {
            let error = Mongo::connect(uri.into()).await.err().unwrap();
            assert!(!error.contains("user") && !error.contains("secret"));
        }
    }
}
