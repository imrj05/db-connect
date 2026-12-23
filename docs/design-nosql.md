# MongoDB and Redis browsers (S-079)

S-080 opens a dedicated read-only window from Welcome, with one active collection at a time. Access defaults to read-only. S-081 enables writes only when the user selects an environment before connecting; production starts locked and deletion always asks first. Browsing is read-only in S-080 and S-082; editing follows separately.

## MongoDB · S-080

Connect with a `mongodb://` URL. Show databases and collections in the sidebar. Opening a collection shows its name above the filter.

```text
shop              orders                       [Grid | JSON]
  customers       Filter {"status":"paid"}           [Apply]
▸ orders          _id         status     total   │ Document
                  …a4         paid       42      │ { … }
                  …b7         paid       19      │
                  Documents 1–50            [Previous] [Next]
```

- Filter accepts a MongoDB Extended JSON object, not shell commands. Blank means `{}`. Apply starts at page one. On invalid input, show the position below the field and keep the last results.
- Fetch 50 documents plus one to detect another page, ordered by `_id`. Grid columns are the top-level fields on the page, `_id` first. Distinguish missing fields from `null`. Select a row to inspect nested data.
- JSON shows the same page as Extended JSON, preserving BSON types. Switching views keeps the filter, page and selection. Distinguish an empty collection from no matches; offer **Clear filter** for the latter.
- S-081: **Add document**, **Edit document**, **Delete document**. Validate JSON before saving. Replace by the original, immutable `_id`; report a missing document rather than inserting it.

## Redis · S-082

Use the connection’s logical database. List keys as stored, without inferring folders from colons.

```text
Keys    Pattern session:*     [Scan]     │ session:42
Key                 Type       TTL       │ Hash
session:42          hash       3m 12s    │ Field       Value
session:77          string     No expiry │ user        42
2 keys found               [Scan more]   │ role        editor
```

- Start with `*`. Use `SCAN MATCH`, never `KEYS`. **Scan more** appends unique keys using the returned cursor. A batch can be empty; only cursor zero means complete. A new scan resets the list. Show **No matching keys** only after completion.
- Show type and remaining TTL when fetched. Distinguish persistent keys from expired ones. If a selected key disappears, clear its value and report **Key no longer exists**.
- Show strings as text with a binary fallback, hashes as field/value, lists as index/value, sets as members and sorted sets as member/score. Bound previews and offer more for long values. For other types show metadata without guessing a format.
- S-083: **Edit string**, **Edit field**, **Set expiry**, **Remove expiry**, **Delete key**. Only complete text strings and existing text hash fields are editable. Refresh after a successful edit; remove a deleted key from the list. As with MongoDB, access defaults to read-only, production starts locked, and deletion always asks first.

## Controls and safeguards

⌘F focuses Filter or Pattern. Return in a single-line field or ⌘Return applies it. ↑/↓ selects a document or key. Tab reaches the view switch, inspector and paging buttons; Space activates a focused button. ⌘. cancels a pending read; Esc cancels an edit. Use Ctrl in place of ⌘ on Windows and Linux.

Keep the last successful results visible on read errors and offer **Retry**. Ignore stale responses after a filter or tab change. Honor read-only connections and the existing environment confirmation rules for writes. Never show credentials in a tab title or error.

**Defaults:** Grid for MongoDB and explicit **Scan more** rather than automatic full scans for Redis.
