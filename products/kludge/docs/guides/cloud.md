# Cloud tab

The Cloud tab browses **Valkey** (and Redis), **S3**, **DynamoDB**,
**HashiCorp Vault** KV v2 secrets and **Lambda** functions with the
credentials of the profile active in this terminal. A sixth screen,
**Adapt**, joins one gateway provider across its stores. Bring the tab
forward with `<leader> <leader> c`. Every key is in
[keys.md](keys.md#cloud); `?` in the tab opens on the keys of the
state you are in.

```
 1 Valkey   2 S3   3 DynamoDB   4 Vault   5 Lambda            read-only
+ buckets  2 ---+ s3://logs/2024/  3 ----+ s3://logs/config.json  L1/4 -+
| assets        | 01/                    | 41 B  application/json  ...  |
| logs          | 02/                    | {                            |
|               | index.json      1.2 KB |   "level": "info",           |
+---------------+------------------------+------------------------------+
 profile:dev  region:us-east-1  creds:static  | last note or error
```

The strip at the top lists the five views and says whether writes are
on. Each view has three panes. The left one holds the top-level list
(Valkey connections and namespaces, buckets, tables, Vault
applications, Lambda functions). The middle one holds what the left
one opens (keys, prefixes and objects, items, a secret's folders, a
function's sections). The right one is the detail: a read-only vim
viewer of the value. The status row at the bottom shows the profile,
the region and the state of the login (`creds:static`,
`creds:token 54m left`, `creds:login failed`).

## Moving between views and panes

Press `1` Valkey, `2` S3, `3` DynamoDB, `4` Vault or `5` Lambda from a
list. Each view keeps its panes and cursors while you are away.
`]` and `[` move to the next and previous pane, `Enter` or `l` goes
deeper and `h` comes back.

In the detail every digit is a count, so press `[` (or `h` at column
0) to leave it before a digit switches views. `<leader> N` still
jumps to tab N. Adapt has no digit: it opens with `A` on a Valkey key.

## Setting up credentials

Everything comes from the active profile (Settings tab, Profiles;
`<leader> p` switches it). The tab reads the profile's env part, and a
key it leaves empty is read from the http part. Every profile already
has the cloud keys (`AWS_REGION`, `CLOUD_LOGIN_URL` and so on) in its env part, empty, so you fill in values
rather than remember names. On a "not configured" screen, `e` opens
the profile in the Settings tab and `R` tries the login again.

### Using static AWS keys

Set `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` and `AWS_REGION` in
the profile and you are done; the `CLOUD_*` keys stay empty. For
temporary keys add `AWS_SESSION_TOKEN`. The status row shows
`creds:static`.

### Logging in through Ping SSO

Set `AWS_REGION`, `CLOUD_LOGIN_URL` (your PingFederate start URL, the
"AWS" tile), `CLOUD_USER` and `CLOUD_PASSWORD`, plus `CLOUD_ROLE` and
`CLOUD_ACCOUNT` when Ping offers several roles. Open the Cloud tab:
kludge logs in as a browser would, assumes the role through STS, and
the status row goes from `creds:logging in` to `creds:token 54m left`.
The login refreshes itself shortly before it expires.

### Fixing a failed Ping login

The error names what happened and never the password. A short
reading of the common ones:

| Message | Means |
| --- | --- |
| `Ping rejected the login (user or password)` | The login page came back after posting the password |
| `Ping asks for a second factor ... not supported yet` | An OTP / PingID page: use `CLOUD_LOGIN_CMD` for now |
| `the SAML assertion offers N roles: set CLOUD_ROLE ...` | Several roles, none picked; the message lists them |
| `no role in the SAML assertion matches CLOUD_ROLE` | The role or account you set is not offered |
| `STS AssumeRoleWithSAML failed: <Code>` | STS refused, for example `AccessDenied` or a duration over the role's maximum |

### Logging in with your own command

`CLOUD_LOGIN_CMD` runs a command that prints AWS `credential_process`
JSON on stdout and exits 0; it wins over `CLOUD_LOGIN_URL`.

```json
{ "Version": 1, "AccessKeyId": "ASIA...", "SecretAccessKey": "...",
  "SessionToken": "...", "Expiration": "2026-09-30T14:00:00Z" }
```

`AccessKeyId` and `SecretAccessKey` are required. With no
`Expiration` the keys are trusted for `CLOUD_TOKEN_TTL_MIN` minutes
(55). The output of `aws sts assume-role` works as it is. kludge fills
the `{user}`, `{password}`, `{region}`, `{role}` and `{account}`
placeholders in the command from the profile.

### Placeholders in the login command

The command is a template run with `sh -c`. kludge fills these
placeholders, each single-quoted for the shell, so add no quotes of
your own:

| Placeholder | From |
| --- | --- |
| `{user}` | `CLOUD_USER` |
| `{password}` | `CLOUD_PASSWORD` (passed as `"$CLOUD_PASSWORD"`, so it stays out of `ps`) |
| `{region}` | `AWS_REGION` |
| `{role}` | `CLOUD_ROLE` |
| `{account}` | `CLOUD_ACCOUNT` |

A placeholder whose key is unset stops the login and names the key.
The command gets the profile's env part, has 60 seconds and no stdin,
and its stdout is never shown or logged. A failure shows its stderr
(one line, the password masked as `***`).

### When the login runs

The login starts when the Cloud tab comes forward and no valid set is
held, and again by itself once under five minutes remain. The set is
stored and reused by every terminal and after a server restart; an
edit to the profile logs in again. A failed login is not retried: fix
the profile, then `R`.

### Checking a profile from the shell

`kludge cloud check [profile]` resolves the profile's credentials and
runs one read-only probe per configured service with the real clients
(S3 `ListBuckets`, DynamoDB `ListTables`, Valkey `PING`), and exits 1
when a configured service fails:

```
kludge cloud check - profile `work`
credentials  ok    login command, expires 2026-09-30T14:00:00Z (54m left)
s3           ok    ListBuckets: 3 buckets  (412 ms)
dynamodb     ok    ListTables: 12 tables  (230 ms)
valkey       skip: not configured (...)
result: ok
```

It also probes Lambda and, with `VAULT_ADDRESS`, Vault (a login and a
`LIST`, never a secret). `--valkey <name>` probes one connection and
`--all-valkey` every one. `kludge cloud login [profile]` only logs in
(`--vault` adds Vault's login).

## Settings reference

### AWS profile keys

| Setting | Meaning |
| --- | --- |
| `AWS_REGION` | Required (`AWS_DEFAULT_REGION` also works) |
| `AWS_S3_REGION`, `AWS_DYNAMODB_REGION`, `AWS_LAMBDA_REGION` | That service's region, else `AWS_REGION` |
| `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_SESSION_TOKEN` | Static credentials |
| `CLOUD_LOGIN_URL` | Your PingFederate start URL |
| `CLOUD_LOGIN_CMD` | A login command; overrides `CLOUD_LOGIN_URL` |
| `CLOUD_USER`, `CLOUD_PASSWORD` | Your login (the password is a secret) |
| `CLOUD_ROLE`, `CLOUD_ACCOUNT` | The role (name or ARN) and the 12-digit account |
| `CLOUD_TOKEN_TTL_MIN` | Session length asked of STS, or how long to trust a command's keys (55) |
| `STS_ENDPOINT` | Another STS for the Ping login |
| `S3_ENDPOINT`, `DYNAMODB_ENDPOINT` | `http://localhost:9000` for MinIO or LocalStack, `http://localhost:8000` for DynamoDB Local |
| `LAMBDA_ENDPOINT`, `LOGS_ENDPOINT` | Other hosts for Lambda and CloudWatch Logs (LocalStack: `http://localhost:4566`) |

The source used: static keys when `AWS_ACCESS_KEY_ID` is set, else
`CLOUD_LOGIN_CMD`, else the Ping login. With none, each view names the
three. Empty means unset everywhere, so an empty seeded key never
overrides your shell's own `AWS_REGION`.

### Naming resources your role cannot list

| Setting | Meaning |
| --- | --- |
| `S3_BUCKETS` | Buckets to browse, comma or newline separated; `s3://logs/` reads as `logs`. `ListBuckets` is never called |
| `AWS_S3_BUCKET_PREFIXES` | Only when `ListBuckets` is refused: each prefix becomes `<prefix>-<account>-<region>` |
| `DYNAMODB_TABLES` | Tables to browse. `ListTables` is never called |
| `LAMBDA_FUNCTIONS` | Functions to list, names or ARNs. `ListFunctions` is never called |
| `ELASTICACHE_CACHES` | The caches in the Valkey `[aws]` section, `[name=]host[:port]` each |

### Valkey profile keys

| Setting | Meaning |
| --- | --- |
| `VALKEY_USER` | The IAM user every `[aws]` cache connects as (the `shared` profile's when the active one has none) |
| `VALKEY_URL` | Still used: `redis[s]://[user[:password]@]host[:port][/db]`; shows as the `profile` connection and wins when set |
| `VALKEY_HOST`, `VALKEY_PORT`, `VALKEY_CACHE`, `VALKEY_SERVERLESS` | Host mode with IAM auth: the host, port (6379), cache name for the token and a serverless flag |
| `VALKEY_TLS` | `false` connects without TLS in host mode (IAM auth needs TLS) |
| `VALKEY_TIMEOUT_MS` | Connect and read timeout, 100 to 120000 (5000) |

### Vault profile keys

| Setting | Meaning |
| --- | --- |
| `VAULT_ADDRESS` | The one required key: `https://vault.example:8200` |
| `VAULT_ROLE` | Default `<account>_<role name>` from `CLOUD_ROLE` / `CLOUD_ACCOUNT` |
| `VAULT_MOUNT`, `VAULT_KV_MOUNT` | The AWS auth mount (`aws`) and the KV v2 mount (`kv2`) |
| `VAULT_IAM_SERVER_ID` | The `iam_server_id_header_value` a mount wants |
| `VAULT_NAMESPACE`, `VAULT_CACERT` | A namespace; a PEM file of the CA that signed Vault's certificate |
| `AWS_STS_REGION` | The STS region to sign for; `global` signs for `sts.amazonaws.com` |

### The [cloud] settings

Set in the `config` document (Settings tab). A save applies live.

| Setting | Meaning |
| --- | --- |
| `allow_writes` | `true` turns on S3 and DynamoDB put and delete (default false) |
| `valkey_watch_secs` | How often `w` re-scans the keys (5); `0` turns `w` off |
| `value_search_max_keys` | Keys the Valkey `?` search reads (2000) |
| `lambda_log_lines` | Log lines the Lambda Logs section reads (200) |

## Connecting to Valkey

### Making a first ElastiCache connection with IAM auth

Set the AWS keys (or a login) and `AWS_REGION` in the profile, and
`VALKEY_USER` to the IAM user. Press `1`, put the cursor under `[aws]`
and press `n`. Type the alias, host and port, then `Enter`: the
endpoint is appended to the profile's `ELASTICACHE_CACHES`. `Enter` on
the new row connects with a signed IAM token over TLS; the status row
shows `valkey:aws:<name>`. With no `VALKEY_USER` it says `no IAM user -
set VALKEY_USER in the profile (or in shared)`.

### Adding a manual connection

For a host with a user and password, put the cursor under `[manual]`
and press `n`. Fill alias, host, port, user, password, timeout and TLS
(`Tab` between fields, `t` or `Left` / `Right` flips the section and
the TLS box), then `Enter`. A problem shows in the form's bottom
line. `e` edits a connection (the password stays `********` unless
you retype it), `d` then `y` removes it.

### Adding a connection from the shell

```
kludge cloud valkey list
kludge cloud valkey add orders --aws --iam --host clustercfg.orders.abc.use1.cache.amazonaws.com --user app
printf '%s\n' "$PW" | kludge cloud valkey add local --manual --host 127.0.0.1 --user me --password-stdin
kludge cloud valkey add local redis://:secret@127.0.0.1:6379/0 --manual
kludge cloud valkey rm local
```

`--aws --iam` writes a cache to the profile's `ELASTICACHE_CACHES`
(`--cache <name>` names the IAM token's cache). A password is read
from stdin only. `list` never prints a password.

### What a connect lists

`Enter` on a connection reads one `SCAN` page to draw the namespace
tree, selects the first group and lists only that group's keys, so a
huge server is never listed whole. `* all keys` under the connections
lists everything. A cluster-mode cache works through its
`clustercfg.` configuration endpoint: reads go to the primary owning
each key's slot and a scan walks every primary.

## Working with Valkey keys

### Finding a key in a big Valkey

Connect, then walk the tree in the left pane: `Enter` on a collapsed
namespace such as `adaptv2:` expands it, a second `Enter` lists its
keys in the middle. Type `/` and a word to filter by name live;
`Enter` also makes it the server-side `SCAN MATCH` (a bare word is
`*word*`, `user:*` is used as typed). `Esc` clears it. `G` loads every
remaining page, `m` the next one. The type and TTL badges fill in for
the rows on screen, so they appear a moment after the keys.

### Searching inside values

Press `?` in the keys, type some text and press `Enter`. kludge reads
each listed key (up to `[cloud] value_search_max_keys`) and keeps those whose
value contains the text, ignoring case. The title reads `?text: 3
hits` and the status row counts as it goes. `Esc` cancels, keeping the
hits so far; `Esc` again shows every key.

### Reading a value and filtering it with `.`

Move to a key and its value shows in the detail once the cursor
rests; `Enter` or `l` moves into it. A hash is a `field | value`
table, a list, set or sorted set shows 200 rows (`m` for more), a
stream its newest 100. In JSON, `.a.b[0]` shows just that path and `.`
alone clears it. In a table, `.` and some text keep only the rows
whose left column holds it.

### Zooming a row and taking a value away

A hash is read with `HGETALL` and shown as a `field | value` table. `Enter` on a row opens its value full size, pretty and
foldable when it is JSON (`z a` folds); `Esc` goes back to the table.
`v` or `V` then `y` copies a selection, `Y` the whole value, `y` in
the list the key name, and `s` exports the value to a file. `f` gives
the detail the whole tab.

### Watching keys change

Press `w` in the keys. Every `[cloud] valkey_watch_secs` the SCAN runs again
and the open value is read again; the title says `watch 5s`. Press `w`
again, or leave the view, to stop. Nothing is read while another tab
is in front.

### Refreshing without losing your place

`R` refreshes the pane you are in and moves nothing: the cursors, the
`/` filters, `SCAN MATCH` pattern, expanded nodes and the open value with
its view all stay. In the keys it SCANs again; in the detail it
re-reads the value (`(key gone)` if it was deleted); in the left pane
it re-reads the connections and the profile's `ELASTICACHE_CACHES`
without reconnecting.

## Browsing S3

### Browsing a bucket and downloading an object

Press `2`, move to a bucket and press `Enter`. In the middle pane
`Enter` descends into a prefix and `h` goes up; `/` filters by name.
`Enter` on an object shows its body: text and JSON directly
(foldable), binary as its size and first 256 bytes in hex. Only 1 MB
loads at first; `m` reads the next 1 MB, up to 16 MB. To save it, press
`s` in the detail, type a path and press `Enter`: the whole object is
written, and an existing file asks before it is overwritten.

### Exporting a listing

`s` in the middle pane writes the prefix listing, every page with the
filter applied, as CSV (`kind,key,size,modified,etag`). `y` copies
`s3://bucket/key`. `G` loads every page first when you want to see
them all.

### When a role cannot list buckets

If the bucket pane says access denied, name the buckets in
`S3_BUCKETS` in the profile; the pane then says `buckets 2
(configured)`. Opening a bucket or object the role may not read shows
the AWS error and a hint naming the permission, such as `s3:ListBucket`
or `s3:GetObject`.

## Browsing DynamoDB

### Scanning a table

Press `3`, move to a table and press `Enter`: its items scan into the
middle pane, 1000 a page (`n` or `m` loads the next, `G` all of them).
`Enter` on an item shows it as plain JSON; `r` there shows the raw,
attribute-typed form (`{"S": "Ada"}`). `y` copies the item as JSON.

### Filtering a scan

Type `/` and some text to filter the loaded items by any attribute's
text. Type a condition such as `status = "active" AND age > 30` and
`Enter` scans the table with it as a `FilterExpression`: the title
reads `orders (filter)`. Write literals directly, no placeholders;
`AND`, `OR`, `NOT`, `IN`, `BETWEEN`, `contains()`, `begins_with()` and
`size()` work, and a keyword clash goes in backticks. A mistake is
named by column. `Esc` clears the text, then the expression.

### Querying an index with Q

Press `Q` in the items. In the form pick the index (`Left` / `Right`:
the table or a secondary one), type the partition key value, choose a
sort-key condition and value, add an optional filter, a limit and the
order, then `Enter`. (A filter expression such as `status = "active" AND
age > 30` typed after `/` works too.) The results are titled `orders (query)`; `n`
loads the next page. `Q` reopens the form as you left it, `Esc` goes
back to the scan. A role refused `DescribeTable` can scan but not
query.

### Exporting items

`s` in the items opens the export form: choose all items of the scan,
filter or query (every page, the same request) or only the selected
one, JSON lines or CSV, then `Enter`. CSV puts the key attributes
first. `R` re-runs the scan, filter or query with the cursor kept.

### When a role cannot list tables

Name the tables in `DYNAMODB_TABLES`; the pane says `tables 3
(configured)` and `ListTables` is never called. A refused
`DescribeTable` does not stop the scan.

## Vault

The Vault view reads KV v2 secrets through Vault's AWS IAM auth and is
strictly read-only: no writes, no export, nothing copied into a profile.
Set `VAULT_ADDRESS` in the profile and press `4`. The login signs an
STS request with your AWS credentials and Vault replays it; the token
lives in memory only and renews itself.

### Opening an application's secrets

Press `a`, type the application number (`ap000001`) and `Enter`: its
tree lists in the middle and stays in the left list for this session
(`d` forgets it). Folders list lazily: `Enter` or `l` expands one,
`h` collapses it. `/` filters what is loaded and `R` re-lists. When
the policy may list the top level, those applications follow under
`--- all ---`.

### Revealing and copying a secret

`Enter` on a secret shows a `key | value` table with every value
`********`. Press `v` to reveal the row under the cursor or `V` every
row, `yy` to copy the real value of a revealed row, `Y` to copy every
key and value as JSON (refused while anything is masked). Leaving the
secret, stepping a version or switching views masks everything again,
and nothing revealed is kept anywhere.

### Stepping through versions

In a secret, `[` and `]` step to the previous and next version; the
title says `version N of M`, and a deleted one says so. `m` shows the
metadata JSON (versions and custom metadata, no values) and `m` again
the values, masked. `R` reads the secret again; `h` at column 0 or
`Esc` goes back to the tree.

### Reading a Vault error

Errors are one line with Vault's message, the request and the role,
for example `vault 403 LIST kv2/metadata/: permission denied`. A wrong
mount, role or server-id header is one message away from fixed; set
`VAULT_ROLE`, `VAULT_MOUNT` or `VAULT_IAM_SERVER_ID`. No token or
value is ever in a message.

## Lambda

### Opening a function

- `5` - the Lambda view: functions, environment variables, logs
- `Enter` - open the function under the cursor

Press `5` for the Lambda view. The left pane lists the functions (name,
runtime, memory, timeout, modified); `/` filters by name or runtime
and `y` copies the name. `Enter` on a function loads its sections at
once: Config, Environment, Tags, Versions, Aliases, Policy and Logs.
Each row fills in as its read lands (`...` loading, `!` failed, `-` not
permitted). `j` and `k` show a section in the detail; `Enter` goes
into it.

### Reading a function's environment variables

- `5` - the Lambda view in the cloud tab: look at a lambda function's env vars
- `v` / `V` - reveal a value / every value; `yy` copies a revealed one

Press `5`, open the function with `Enter`, move to Environment. Every
value shows `********`. `v` reveals the row under the cursor, `V`
every row, `yy` copies a revealed value and `Y` all of them as JSON
(refused while any is masked). `s` exports the environment with masked
values staying masked. Leaving the section, or the function, masks
them again.

### Reading a function's logs

Open the function and move to Logs. You see the last `lambda_log_lines`
(200) lines of `/aws/lambda/<name>`, oldest first, from a window that
widens (5 minutes, an hour, a day, a week) until it holds them; the
meta line names it. `/` and `n` search the lines, `R` reads them
again, `f` shows them full size and `s` exports a `.log` file.

### Config, tags, versions and policy

The other sections are JSON in the read-only viewer with `.` for a
path filter (`.Runtime`). Config hides the code location and every
environment value; Versions lists each published version; Policy says
`(no resource-based policy)` or which permission is missing. `R`
reads every section again; `h` goes back to the functions.

### When a role cannot list functions

Name the functions in `LAMBDA_FUNCTIONS` (names or ARNs) and the list
says `(configured)`. Lambda is read-only: no invoke and no change to
configuration, aliases or concurrency.

## Adapt

### Opening a provider

Adapt joins one gateway provider across its five DynamoDB stores
(provider, RBAC, installs, runtime registry, users) and its Valkey
hash. In the Valkey keys put the cursor on the provider's hash and
press `A`. The view opens titled `Adapt: <ProviderName> (<env>)  valkey
<connection>` - the connection the hash was read over; `Esc` or `[` on
the sections goes back. A key with no `metadata.provider_id` says `A:
not an Adapt provider hash` and stays. `R` reads everything again. If
you connect elsewhere while a hash is being read, its answer is dropped
and the status line says so: press `A` again. If the connection you
picked is removed elsewhere, the status line names it and the one used
now.

### Triage with the Health section

Move through the sections with `j` and `k`: Provider, Access, Installs,
Runtime (LIVE and STAGING), People, Cache and Health. Access lists the
RBAC roles and their users. Health shows `[warn]`, `[ok]`, or `[?]`
when a store it needs is missing: `LATEST` newer than LIVE, the LIVE install not completed,
a stale cache version, no RBAC record or no ADMIN, a disabled provider
with a LIVE runtime, or an expired installer key. `Enter` goes into a
section's items.

### Comparing a version with LATEST

In Provider, move to a numbered version such as `v3` and press `d`: its
`mappings` diff against `LATEST`, and `Esc` goes back. The record
itself starts with `mappings` folded (`z a` opens). People shows each
user with `apiKey` masked and the session token replaced by its claims.

### Exporting the provider

`s` writes the joined provider JSON (secrets masked, the hash's field
sizes but never its values) or, from a detail, what it shows. `y`
copies the provider id.

### How Adapt finds its tables

Nothing to configure: it takes the table list and picks, for each
store, the table whose name ends `-adapt-provider-store`,
`-adapt-rbac-store`, `-adapt-provider-install-store`,
`-adapt-runtime-registry` or `-adapt-user-store`. With two deployments
in one account the one with the most tables wins and the status line
names it. A store with no table says so in its own section; the rest
still load. `ADAPT_PROVIDER_TABLE`, `ADAPT_RBAC_TABLE`,
`ADAPT_INSTALL_TABLE`, `ADAPT_RUNTIME_TABLE`, `ADAPT_USER_TABLE` in the
profile override the pick. Adapt never scans a table.

## Exporting what you see

### Exporting from a pane

Press `s`: a small form asks for the path (relative to where the
terminal was launched; `~/` is home) and, where there is a choice,
the format (`Tab` to it, `Left` / `Right` to pick). It writes the S3
object body or listing, the DynamoDB items or item, the Valkey value
or the listed keys (JSON or JSON lines), a Lambda section or a
function list. It runs on a worker; `Esc` cancels and removes the
partial file, and an existing file asks `overwrite it?` first.

## Writes

### Turning writes on

The tab is read-only until you set, in the `config` document:

```toml
[cloud]
allow_writes = true
```

Then `D` on an S3 object or a DynamoDB item asks `delete ...? y/n`,
and `y` confirms. `P` in an S3 bucket asks for a local file (at most
5 MB) and the key, then `put <file> to s3://...? y/n`. `P` in a
DynamoDB table asks for an item as DynamoDB JSON, prefilled with the
item under the cursor, then confirms the same way. Any other key
cancels.

### What stays read-only

With `allow_writes = false` the keys say `read-only: set [cloud]
allow_writes = true to write` and nothing is sent. Valkey, Vault,
Lambda and Adapt have no writes at all. Exports write local files, so
they need no setting.

## Reading from the shell

`kl cloud` alone opens the tab. These verbs read without it, are
read-only whatever `allow_writes` says, use the profile's credentials
as `cloud check` does, and need no server:

```
kl cloud s3 ls [bucket[/prefix]] [--all]
kl cloud s3 get <bucket/key> [-o file]
kl cloud ddb ls
kl cloud ddb scan <table> [-n 50] [--raw]
kl cloud ddb get <table> '<key json>' [--raw]
kl cloud valkey keys [pattern] [-n 200] [--conn <c>]
kl cloud valkey get <key> [--conn <c>]
kl cloud vault ls [path]
```

Every verb takes `--profile` / `--env` (default the active profile)
and `--json`. Data goes to stdout and messages to stderr; exit 0, 1 on
a failure, 2 on a usage error.

### Downloading an S3 object from the shell

`kl cloud s3 get <bucket/key> [-o file]` writes the object's bytes to
a file with `-o`, or to stdout when piped (a binary object is refused
on a terminal). `kl cloud s3 ls [bucket[/prefix]] [--all]` lists one
page of keys; `--all` follows every continuation token.

### Reading DynamoDB and Valkey from the shell

`ddb scan` prints one plain JSON item per line (`--raw` keeps
DynamoDB JSON); `ddb get`'s key is plain JSON (`{"pk": "user#1"}`).
The Valkey verbs take `--conn`: a stored connection name,
`aws:<cache>`, `profile` or a `redis[s]://` URL, its password masked
in every message. `vault ls` prints paths and never a value.

## Stored credentials and logging out

A login's temporary credentials are stored so one login serves every
terminal and survives a restart, until they expire. Static keys are
never stored. To remove them:

```
kludge cloud logout [profile]
kludge cloud logout --all
```

The stored rows live in the `cloud/creds` table. A server running
drops its in-memory copies too; the Cloud tab in
front then logs in again. The DB view shows the stored rows with every
value as `********`.

## Safety

Credentials are fetched on a worker and never shown: the status row
names the kind and the time left. A Vault value or Lambda environment
value is masked until you reveal it and masked again when you leave.
There is no AWS SDK; requests are signed in kludge itself and Valkey
speaks RESP directly. The chat sees view names and counts only.

## Not yet

- An HTTP account login (an endpoint instead of a command).
- Valkey writes, S3 multipart uploads, hash paging (a hash is read whole).
- Valkey Cluster replica reads, sentinel and cross-slot commands.
- Vault engines other than KV v2 and auth methods other than AWS IAM.
- Lambda invoke, any Lambda write, live-tailing logs.
- Adapt writes (edits, installs, rollbacks).

## Limits

| What | Limit |
| --- | --- |
| A Valkey page | 1000 keys (`SCAN COUNT 1000`) |
| A Valkey list, set or sorted set in the detail | 200 a page (`m` more); a stream the last 100 entries; a hash whole |
| A Valkey value on a table row | 80 characters (`Enter` shows it whole) |
| `?` value search | `value_search_max_keys` keys (2000) |
| `G` | stops at 100,000 rows (`G` again goes on) |
| A DynamoDB page | 1000 items |
| A DynamoDB query page | the form's `limit` (100), one request |
| An S3 object in the detail | 1 MB at a time, 16 MB in all (`s` exports the whole) |
| An S3 put | 5 MB, one request |
| A Vault answer | 16 MB; a value on a table row 80 characters |
| The Lambda list | 2500 functions; log lines `lambda_log_lines` |
| An Adapt provider | 100 versions, 50 installs |
| Search hits in the detail | 10,000 |
