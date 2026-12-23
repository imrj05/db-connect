//! Redis browser and edits to existing keys. Cursors are opaque to callers; zero starts or ends a scan.

use redis::{aio::MultiplexedConnection, cmd, pipe, AsyncConnectionConfig, Client, RedisError};
use std::{fmt::Write, time::Duration};

const PAGE: u64 = 100;
const CHUNK: usize = 16 * 1024;
// Redis adds the current epoch to a signed millisecond duration. Leave headroom
// so a wrapped deadline cannot delete the key.
pub(crate) const MAX_EXPIRY_SECONDS: u64 = i64::MAX as u64 / 2000;
const TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone)]
pub struct Redis(MultiplexedConnection);

#[derive(Clone)]
pub struct Key {
    pub name: Vec<u8>,
    pub kind: String,
    /// Remaining seconds, or -1 for persistent keys.
    pub ttl: i64,
}

pub struct Scan {
    pub keys: Vec<Key>,
    pub cursor: u64,
}

pub struct Preview {
    pub key: Key,
    pub rows: Vec<(String, String)>,
    /// Hash: one raw UTF-8 (field, value) per row, or None for binary data.
    /// Complete text string: one Some((empty field, value)). Otherwise empty.
    pub editable: Vec<Option<(String, String)>>,
    pub cursor: u64,
}

/// An edit to an existing key. Value edits preserve the key's expiry.
pub enum Change {
    SetString(String),
    /// Use the exact existing field from [`Preview::editable`], not display text.
    SetField {
        field: String,
        value: String,
    },
    /// Positive seconds from now.
    SetExpiry(u64),
    Persist,
    Delete,
}

fn text(bytes: &[u8]) -> Option<&str> {
    std::str::from_utf8(bytes)
        .ok()
        .filter(|s| !s.contains('\0'))
}

fn editable_pair(field: &[u8], value: &[u8]) -> Option<(String, String)> {
    Some((text(field)?.to_owned(), text(value)?.to_owned()))
}

pub fn display(bytes: &[u8]) -> String {
    if let Some(text) = text(bytes) {
        return text.to_owned();
    }
    let mut hex = String::from("0x");
    for byte in bytes {
        write!(hex, "{byte:02x}").unwrap();
    }
    hex
}

fn client(uri: &str) -> Result<Client, String> {
    const INVALID: &str = "Expected redis://[user:password@]host[:port][/database]";
    let address = uri.strip_prefix("redis://").ok_or(INVALID)?;
    let (authority, db) = address.split_once('/').unwrap_or((address, ""));
    if authority.is_empty()
        || address.contains(['?', '#'])
        || !db.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(INVALID.into());
    }
    Client::open(uri).map_err(|_| INVALID.into())
}

// Neither parser errors nor server messages are safe to show verbatim.
fn error(err: RedisError) -> String {
    if err.is_timeout() {
        return "Redis request timed out".into();
    }
    match err.code() {
        Some("NOAUTH" | "WRONGPASS") => "Redis authentication failed",
        Some("NOPERM") => "Redis permission denied",
        Some("WRONGTYPE") => "Key type changed. Refresh and try again.",
        _ => "Redis request failed. Check the connection and credentials.",
    }
    .into()
}

const UNKNOWN_WRITE: &str = "Redis write outcome unknown. Refresh the key before retrying.";

fn write_error(err: RedisError) -> String {
    match err.code() {
        Some("NOAUTH" | "WRONGPASS" | "NOPERM" | "WRONGTYPE") => error(err),
        Some("READONLY") => "Redis is read-only.".into(),
        _ => UNKNOWN_WRITE.into(),
    }
}

// Check and mutate in one server operation. Like DEL and EXPIRE, return 0
// for a missing key and 1 for success (including an already persistent key).
const EDIT: &str = r#"
local key = KEYS[1]
local kind = redis.call('TYPE', key).ok
if kind == 'none' then return 0 end
if ARGV[1] == 'persist' then
    redis.call('PERSIST', key)
elseif kind ~= ARGV[1] then
    return -1
elseif kind == 'string' then
    redis.call('SET', key, ARGV[2], 'KEEPTTL')
else
    if redis.call('HEXISTS', key, ARGV[2]) == 0 then return -2 end
    redis.call('HSET', key, ARGV[2], ARGV[3])
end
return 1
"#;

fn write_command(key: &[u8], change: Change) -> Result<redis::Cmd, String> {
    let mut command = redis::Cmd::new();
    let eval = ("EVAL", EDIT, 1, key);
    match change {
        Change::SetString(value) => command.arg(eval).arg("string").arg(value),
        Change::SetField { field, value } => command.arg(eval).arg("hash").arg(field).arg(value),
        Change::Persist => command.arg(eval).arg("persist"),
        Change::SetExpiry(seconds) => {
            if !(1..=MAX_EXPIRY_SECONDS).contains(&seconds) {
                return Err("Expiry must be positive and within the supported range.".into());
            }
            command.arg("EXPIRE").arg(key).arg(seconds)
        }
        Change::Delete => command.arg("DEL").arg(key),
    };
    Ok(command)
}

fn metadata(name: Vec<u8>, kind: String, ttl: i64) -> Option<Key> {
    (kind != "none" && ttl >= -1).then_some(Key { name, kind, ttl })
}

impl Redis {
    pub async fn connect(uri: String) -> Result<Self, String> {
        let config = AsyncConnectionConfig::new()
            .set_connection_timeout(Some(TIMEOUT))
            .set_response_timeout(Some(TIMEOUT));
        let mut conn = client(&uri)?
            .get_multiplexed_async_connection_with_config(&config)
            .await
            .map_err(error)?;
        cmd("PING")
            .query_async::<String>(&mut conn)
            .await
            .map_err(error)?;
        Ok(Self(conn))
    }

    /// Atomically edit an existing key without retrying ambiguous failures.
    /// Value edits require the expected type, not an unchanged previous value.
    /// Value edits and Persist require EVAL; SetString needs Redis 6+ (KEEPTTL).
    pub async fn write(&self, key: &[u8], change: Change) -> Result<(), String> {
        let result = write_command(key, change)?
            .query_async::<i64>(&mut self.0.clone())
            .await
            .map_err(write_error)?;
        match result {
            1 => Ok(()),
            0 => Err("Key no longer exists.".into()),
            -1 => Err("Key type changed. Refresh and try again.".into()),
            -2 => Err("Hash field no longer exists.".into()),
            _ => Err(UNKNOWN_WRITE.into()),
        }
    }

    pub async fn scan(&self, pattern: &str, cursor: u64) -> Result<Scan, String> {
        let mut conn = self.0.clone();
        let (cursor, names): (u64, Vec<Vec<u8>>) = cmd("SCAN")
            .arg(cursor)
            .arg("MATCH")
            .arg(pattern)
            .arg("COUNT")
            .arg(PAGE)
            .query_async(&mut conn)
            .await
            .map_err(error)?;
        let mut keys = Vec::with_capacity(names.len());
        // COUNT is a hint. Bound each metadata pipeline independently.
        for batch in names.chunks(PAGE as usize) {
            let mut pipeline = pipe();
            for name in batch {
                pipeline.cmd("TYPE").arg(name).cmd("TTL").arg(name);
            }
            let info: Vec<(String, i64)> = pipeline.query_async(&mut conn).await.map_err(error)?;
            keys.extend(
                batch
                    .iter()
                    .zip(info)
                    .filter_map(|(name, (kind, ttl))| metadata(name.clone(), kind, ttl)),
            );
        }
        Ok(Scan { keys, cursor })
    }

    pub async fn preview(&self, key: &[u8], cursor: u64) -> Result<Option<Preview>, String> {
        let mut conn = self.0.clone();
        let kind: String = cmd("TYPE")
            .arg(key)
            .query_async(&mut conn)
            .await
            .map_err(error)?;
        if kind == "none" {
            return Ok(None);
        }
        // Check TTL after the read in the same pipeline: a missing string and
        // an empty string both produce an empty GETRANGE reply.
        let mut p = pipe();
        let mut rows = Vec::new();
        let mut editable = Vec::new();
        let mut next = 0;
        let ttl = match kind.as_str() {
            "string" => {
                let (bytes, ttl): (Vec<u8>, i64) = p
                    .cmd("GETRANGE")
                    .arg(key)
                    .arg(cursor)
                    .arg(cursor.saturating_add(CHUNK as u64))
                    .cmd("TTL")
                    .arg(key)
                    .query_async(&mut conn)
                    .await
                    .map_err(error)?;
                let len = chunk_len(&bytes);
                if len < bytes.len() {
                    next = cursor + len as u64;
                } else if cursor == 0 {
                    if let Some(pair) = editable_pair(b"", &bytes) {
                        editable.push(Some(pair));
                    }
                }
                rows.push((String::new(), display(&bytes[..len])));
                ttl
            }
            "list" => {
                let (values, ttl): (Vec<Vec<u8>>, i64) = p
                    .cmd("LRANGE")
                    .arg(key)
                    .arg(cursor)
                    .arg(cursor.saturating_add(PAGE))
                    .cmd("TTL")
                    .arg(key)
                    .query_async(&mut conn)
                    .await
                    .map_err(error)?;
                if values.len() > PAGE as usize {
                    next = cursor + PAGE;
                }
                for (index, value) in (cursor..).zip(values).take(PAGE as usize) {
                    rows.push((index.to_string(), display(&value)));
                }
                ttl
            }
            "hash" | "set" | "zset" => {
                // SCAN-family commands can return an entire compact encoding;
                // never truncate its reply or the next cursor would skip rows.
                let command = match kind.as_str() {
                    "hash" => "HSCAN",
                    "set" => "SSCAN",
                    _ => "ZSCAN",
                };
                let ((more, items), ttl): ((u64, Vec<Vec<u8>>), i64) = p
                    .cmd(command)
                    .arg(key)
                    .arg(cursor)
                    .arg("COUNT")
                    .arg(PAGE)
                    .cmd("TTL")
                    .arg(key)
                    .query_async(&mut conn)
                    .await
                    .map_err(error)?;
                next = more;
                let width = if kind == "set" { 1 } else { 2 };
                for item in items.chunks(width) {
                    if kind == "hash" {
                        editable.push(item.get(1).and_then(|value| editable_pair(&item[0], value)));
                    }
                    rows.push((
                        display(&item[0]),
                        item.get(1).map(|v| display(v)).unwrap_or_default(),
                    ));
                }
                ttl
            }
            _ => cmd("TTL")
                .arg(key)
                .query_async(&mut conn)
                .await
                .map_err(error)?,
        };
        Ok(metadata(key.to_vec(), kind, ttl).map(|key| Preview {
            key,
            rows,
            editable,
            cursor: next,
        }))
    }
}

fn chunk_len(bytes: &[u8]) -> usize {
    if bytes.len() <= CHUNK {
        return bytes.len();
    }
    // Avoid hex-rendering an otherwise valid string split inside a code point.
    match std::str::from_utf8(&bytes[..CHUNK]) {
        Err(e) if e.error_len().is_none() => e.valid_up_to(),
        _ => CHUNK,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_preserves_text_and_hex_encodes_binary() {
        assert_eq!(display("café".as_bytes()), "café");
        assert_eq!(display(b"\x00A\xff"), "0x0041ff");
        assert_eq!(display(b"a\0b"), "0x610062");
    }

    #[test]
    fn editable_pairs_preserve_text_but_never_hex_fallbacks() {
        assert_eq!(
            editable_pair(b"0xff", " \né\t".as_bytes()),
            Some(("0xff".into(), " \né\t".into()))
        );
        assert_eq!(editable_pair(b"", b""), Some(Default::default()));
        for binary in [b"\xff", b"\0"] {
            assert_eq!(editable_pair(binary, b"text"), None);
            assert_eq!(editable_pair(b"field", binary), None);
        }
    }

    #[test]
    fn edit_passes_binary_key_and_raw_field_as_separate_arguments() {
        let key = b"\xff\0";
        let change = Change::SetField {
            field: " é ".into(),
            value: String::new(),
        };
        let command = write_command(key, change).unwrap();
        let expected = cmd("EVAL")
            .arg(EDIT)
            .arg(1)
            .arg(key.as_slice())
            .arg("hash")
            .arg(" é ")
            .arg("")
            .get_packed_command();
        assert_eq!(command.get_packed_command(), expected);
    }

    #[test]
    fn expiry_rejects_zero_and_overflow_before_sending() {
        for seconds in [0, i64::MAX as u64 / 1000, u64::MAX] {
            assert!(write_command(b"key", Change::SetExpiry(seconds)).is_err());
        }
        assert!(write_command(b"key", Change::SetExpiry(1)).is_ok());
    }

    #[test]
    fn ambiguous_write_errors_do_not_echo_details_or_suggest_retrying() {
        let err = std::io::Error::new(std::io::ErrorKind::TimedOut, "secret");
        let message = write_error(err.into());
        assert!(!message.contains("secret"));
        assert!(message.contains("unknown"));
    }

    #[test]
    fn string_pages_keep_complete_utf8_characters() {
        let text = format!("{}🦀", "a".repeat(CHUNK - 1));
        assert_eq!(chunk_len(&text.as_bytes()[..=CHUNK]), CHUNK - 1);
        assert_eq!(chunk_len(&[255; CHUNK + 1]), CHUNK);
        assert_eq!(chunk_len(b""), 0);
    }

    #[test]
    fn rejects_unsupported_uris_without_echoing_credentials() {
        for uri in [
            "rediss://:secret@host",
            "unix:///secret",
            "redis://:secret@host/bad",
            "redis://host/0?password=secret",
            "redis:///secret",
        ] {
            let error = client(uri).err().expect("unsupported URI");
            assert!(!error.contains("secret"));
        }
        assert!(client("redis://user:p%40ss@localhost:6379/3").is_ok());
    }

    #[test]
    fn filters_missing_keys_without_losing_persistent_or_expiring_keys() {
        assert!(metadata(vec![], "none".into(), -1).is_none());
        assert!(metadata(vec![], "list".into(), -2).is_none());
        for ttl in [-1, 0, 30] {
            let key = metadata(vec![255], "string".into(), ttl).unwrap();
            assert_eq!(key.name, [255]);
            assert_eq!(key.ttl, ttl);
        }
    }
}
