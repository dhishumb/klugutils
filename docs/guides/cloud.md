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
| `CLOUD_LOGIN_CMD` | A login command that prints temporary credentials (see [Account login](#account-login-a-credential-process)) |
| `CLOUD_USER`, `CLOUD_PASSWORD`, `CLOUD_ROLE`, `CLOUD_ACCOUNT` | Fill the login command's `{user}` `{password}` `{role}` `{account}` |
| `CLOUD_TOKEN_TTL_MIN` | Optional: how long to trust credentials printed without an `Expiration` (default 55) |
| `S3_ENDPOINT` | Optional: `http://localhost:9000` for MinIO / LocalStack (path-style) |
| `DYNAMODB_ENDPOINT` | Optional: `http://localhost:8000` for DynamoDB Local |

Static keys win when `AWS_ACCESS_KEY_ID` is set; otherwise
`CLOUD_LOGIN_CMD` picks the account login. With neither, the views
name both.

### Account login: a credential process

`CLOUD_LOGIN_CMD` follows AWS's
[`credential_process`](https://docs.aws.amazon.com/sdkref/latest/guide/feature-process-credentials.html)
contract: a command that prints one JSON object on stdout and exits 0.

```json
{
  "Version": 1,
  "AccessKeyId": "ASIA...",
  "SecretAccessKey": "...",
  "SessionToken": "...",
  "Expiration": "2026-09-30T14:00:00Z"
}
```

- `AccessKeyId` and `SecretAccessKey` are required; `SessionToken` and
  `Expiration` (RFC 3339, any offset; epoch seconds also accepted) are
  optional. `Version`, when present, must be `1`.
- Key spelling is forgiving: `accessKeyId`, `aws_access_key_id`,
  `AWS_ACCESS_KEY_ID` all work, and so does the
  `aws sts assume-role` output (`{"Credentials": {...}}`).
- No `Expiration`: the credentials are trusted for
  `CLOUD_TOKEN_TTL_MIN` minutes (default 55).

The command is a template. kludge fills these placeholders, each value
**single-quoted for the shell** (so don't add your own quotes), and runs
the result with `sh -c`:

| Placeholder | From | Required |
| --- | --- | --- |
| `{user}` | `CLOUD_USER` | only if the template uses it |
| `{password}` | `CLOUD_PASSWORD` | only if the template uses it |
| `{region}` | `AWS_REGION` (or `AWS_DEFAULT_REGION`) | `AWS_REGION` always is |
| `{role}` | `CLOUD_ROLE` | only if the template uses it |
| `{account}` | `CLOUD_ACCOUNT` | only if the template uses it |

A placeholder whose key is unset stops the login before anything runs,
naming the key (`set CLOUD_ROLE in the profile (CLOUD_LOGIN_CMD uses
it)`). Other text in braces is left alone.

How it runs:

- On a worker, the first time a call needs credentials, and again five
  minutes before they expire (the same cache as static keys: per
  terminal, per profile, in memory only). An edit to any of the keys
  above, or to the profile's env part, logs in again.
- The child gets the profile's **env** part exported (as every command
  a terminal spawns does), plus the five values above as
  `CLOUD_USER`, `CLOUD_PASSWORD`, `AWS_REGION`, `CLOUD_ROLE`,
  `CLOUD_ACCOUNT` - so a script can read `$CLOUD_PASSWORD` instead of
  taking it as an argument (arguments are visible in `ps`).
- 60 seconds at most; stdin is closed.
- stdout is parsed and never shown or logged. On a non-zero exit the
  error is the command's stderr (one line, the password masked as
  `***`): `CLOUD_LOGIN_CMD exited with code 1: <stderr>`.

An example: a script that reads an env file and assumes a role with the
AWS CLI.

```sh
#!/bin/sh
# ~/bin/work-login - prints credential-process JSON for kludge.
# Profile: CLOUD_LOGIN_CMD=~/bin/work-login {user} {role} {account} {region}
set -e
user=$1 role=$2 account=$3 region=$4
# The password comes from the environment, not argv. `my-sso-login`
# stands for however your organisation turns it into a token.
token=$(my-sso-login --user "$user" --password-env CLOUD_PASSWORD)
aws sts assume-role-with-web-identity \
  --region "$region" \
  --role-arn "arn:aws:iam::$account:role/$role" \
  --role-session-name "kludge-$user" \
  --web-identity-token "$token" \
  --query Credentials --output json \
| jq '{Version: 1} + .'
```

Any language works, as long as it prints the JSON: your existing
"singleton that refreshes" code can become a small CLI that prints its
current credentials. kludge does the refreshing; the command only has
to answer once.

### Valkey

| Key | |
| --- | --- |
| `VALKEY_URL` | `redis://[user[:password]@]host[:port][/db]`; `rediss://` for TLS. Wins when set |
| `VALKEY_HOST`, `VALKEY_PORT` (6379), `VALKEY_USER` | ElastiCache / MemoryDB IAM auth instead: the password is an IAM auth token signed with the AWS credentials above |
| `VALKEY_CACHE` | The replication group / cache name the token is for (default: the host's first label) |
| `VALKEY_SERVERLESS` | `true` for a serverless cache |
| `VALKEY_TLS` | `false` to connect without TLS in host mode (IAM auth needs TLS; the default is on) |

A view that can't run shows what to set instead of a list.

### Checking a profile: `kludge cloud check`

```
kludge cloud check [profile]
```

Resolves the profile's credentials (default: the `[profiles] active`
profile) and runs one read-only probe per configured service with the
real clients - S3 `ListBuckets`, DynamoDB `ListTables` (every page),
Valkey `PING` + `INFO server`. It needs no server and writes nothing.

```
kludge cloud check - profile `work`
credentials  ok    login command, expires 2026-09-30T14:00:00Z (54m left)  (812 ms)
s3           ok    ListBuckets: 3 buckets  (412 ms)
dynamodb     ok    ListTables: 12 tables  (230 ms)
valkey       skip: not configured (set VALKEY_URL, or VALKEY_HOST (+ VALKEY_PORT, VALKEY_USER))
result: ok
```

Each line is `ok`, `fail: <error>` or `skip: <why>` (not configured in
the profile), with its time. The credentials line names the source
(`static`, `login command`) and the expiry, never a value. A failed
login fails the AWS services without calling them
(`fail: no credentials (see above)`). The exit code is 1 when a
configured service fails, or when nothing is configured at all; else 0.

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

- An HTTP account login (an endpoint instead of a command): the
  `TokenExchange` trait is there for it.
- DynamoDB queries, Valkey writes, S3 multipart uploads and paging
  past the first MB of an object.
