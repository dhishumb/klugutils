# Cloud tab

Tab 4 browses **Valkey** (and Redis), **S3** and **DynamoDB** with the
credentials of the profile active in this terminal. It is an addon
(`tab-cloud`, on by default; `cargo build --no-default-features` leaves
it out).

```
 1 Valkey   2 S3   3 DynamoDB                                read-only
+ s3://logs/2024/  3 -------------+ s3://logs/2024/01/app.log ---------+
| 01/                             | size: 18 B (18 bytes)              |
| 02/                             | type: text/plain                   |
| index.json               1.2 KB |                                    |
+---------------------------------+------------------------------------+
 profile:dev  region:us-east-1  creds:static  | last error
```

- The **strip** at the top: the three views, and whether writes are on.
- **Left**: the list - keys, buckets / prefixes / objects, tables /
  items. **Right**: the thing under the cursor.
- The **status row**: the profile, the region, the credential state
  (`static`, `token 42m left`, `not configured`) and the last error or
  note.

## Setting it up

Everything comes from the active profile (Settings tab > Profiles, or
the HTTP tab's Profiles view; `profile:<name>` in the tab bar says which
one). The tab reads the profile's **env** part; a key the env part
doesn't set (or leaves empty) is looked up in its **http** part.

### AWS (S3, DynamoDB, Valkey IAM auth)

| Key | |
| --- | --- |
| `AWS_REGION` | Required (`AWS_DEFAULT_REGION` also works) |
| `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` | Static credentials |
| `AWS_SESSION_TOKEN` | Optional, with static temporary keys |
| `CLOUD_USER`, `CLOUD_PASSWORD` | The account login: exchanged for temporary IAM credentials. **Not wired yet** - the tab answers `account login flow not specified yet` |
| `S3_ENDPOINT` | Optional: `http://localhost:9000` for MinIO / LocalStack (path-style) |
| `DYNAMODB_ENDPOINT` | Optional: `http://localhost:8000` for DynamoDB Local |

Static keys win when `AWS_ACCESS_KEY_ID` is set; otherwise
`CLOUD_USER` picks the account login.

### Valkey

| Key | |
| --- | --- |
| `VALKEY_URL` | `redis://[user[:password]@]host[:port][/db]`; `rediss://` for TLS. Wins when set |
| `VALKEY_HOST`, `VALKEY_PORT` (6379), `VALKEY_USER` | ElastiCache / MemoryDB IAM auth instead: the password is an IAM auth token signed with the AWS credentials above |
| `VALKEY_CACHE` | The replication group / cache name the token is for (default: the host's first label) |
| `VALKEY_SERVERLESS` | `true` for a serverless cache |
| `VALKEY_TLS` | `false` to connect without TLS in host mode (IAM auth needs TLS; the default is on) |

A view that can't run shows what to set instead of a list.

## Using it

| Key | |
| --- | --- |
| `1` / `2` / `3` | Valkey / S3 / DynamoDB. The tab keeps plain `1`..`3`; `<leader> N` still jumps tabs, other digits jump as usual |
| `]` / `[` | Next / previous view |
| `j` / `k`, `g` / `G`, `PgDn` / `PgUp` | Move in the list, or scroll the detail when it has focus |
| `Enter` / `l` | Open: a key; a bucket, a prefix, an object; a table, an item |
| `h` / `Esc` | From the detail, back to the list; in the list, up a level (a prefix's parent, the bucket list, the table list) |
| `/` | Filter. Valkey: the `SCAN MATCH` pattern, run on the server (`user` means `*user*`; `user:*` as written). S3 / DynamoDB: a substring filter on the rows loaded |
| `y` | Copy: the row (key, `s3://bucket/key`, table, the item as JSON), or the whole value from the detail |
| `R` | Re-read the current level |
| `m` | More: the next `SCAN` batch, S3 page or DynamoDB page (the title says `+ (m more)`) |
| `D` / `P` | Delete / put (see Writes) |

- **Valkey**: `SCAN` a thousand keys at a time; a key opens as its
  type and TTL with the value - a string (pretty JSON when it is
  JSON), a hash's `field = value` rows, a list, a set, a sorted set's
  `score member` (collections up to 1000 elements).
- **S3**: buckets, then a bucket's prefixes (`dir/`) and objects under
  the current prefix. An object opens as its size, type, date and ETag
  and the first 1 MB of its body (JSON pretty-printed; binary as hex).
- **DynamoDB**: tables, then a table's description and the first
  hundred items of a scan, key attributes first; an item opens as
  plain JSON (`{"S": "a"}` shown as `"a"`).

Lists and bodies are drawn a window at a time, so a 10k-key list
scrolls as fast as a short one. Text that isn't printable ASCII is
shown as `?` (control characters as `.`); `y` copies the real text.

## Writes

Off by default. With

```toml
[cloud]
allow_writes = true
```

in the `config` document (Settings tab; a save applies it live):

- `D` on an S3 object or a DynamoDB item asks `delete ...? y/n`.
- `P` in an S3 bucket asks for a local file (relative to where the
  terminal was launched; at most 5 MB) and the key (prefilled with the
  current prefix; empty or ending `/` appends the file's name), then
  `put <file> to s3://...? y/n`.
- `P` in a DynamoDB table asks for an item in DynamoDB JSON
  (prefilled with the item under the cursor), then `put item ...? y/n`.

After a write the level re-reads. With `allow_writes = false` the keys
say `read-only: set [cloud] allow_writes = true to write` and nothing
is sent. The Valkey view has no writes yet.

## Credentials and safety

- Credentials are fetched on a worker the first time a call needs them,
  kept **in memory only**, per terminal and per profile, and refreshed
  five minutes before they expire. Editing the profile's keys logs in
  again. Nothing from the cloud is cached to disk.
- Secrets never reach the screen: the status row names the kind and the
  time left, the chat context names views and counts.
- No AWS SDK: requests are signed with SigV4 in kludge itself (checked
  against the AWS test-suite vectors), Valkey speaks RESP directly.

## Not yet

- The account login (`CLOUD_USER` / `CLOUD_PASSWORD`): the flow -
  endpoint, request, token lifetime, refresh - is still to be
  specified; everything around it (the cache, expiry, refresh) is in
  place.
- DynamoDB queries, Valkey writes, S3 multipart uploads and paging
  past the first MB of an object.
