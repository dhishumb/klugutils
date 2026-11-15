# Cloud tab

Tab 4 browses **Valkey** (and Redis), **S3**, **DynamoDB**,
**HashiCorp Vault** KV v2 secrets (read-only, through Vault's AWS IAM
auth) and **Lambda** functions (read-only: configuration, environment,
tags, versions, aliases, policy, the last log lines) with the
credentials of the profile active in this terminal, and
joins one
gateway provider - picked by its Valkey hash - across its stores in the
**Adapt** view. It is an addon
(`tab-cloud`, on by default; `cargo build --no-default-features` leaves
it out).

```
 1 Valkey   2 S3   3 DynamoDB   4 Vault   5 Lambda            read-only
+ buckets  2 ---+ s3://logs/2024/  3 ----+ s3://logs/config.json  L1/4 -+
| assets        | 01/                    | 41 B  application/json  ...  |
| logs          | 02/                    | {                            |
|               | index.json      1.2 KB |   "level": "info",           |
+---------------+------------------------+------------------------------+
 profile:dev  region:us-east-1  creds:static  | last note or error
```

- The **strip** at the top: the five views (Adapt joins it while it is
  open), and whether writes are on.
- Three **panes** per view. **Left**: the top-level list - the Valkey
  connections (`[aws]`: the ElastiCache caches named in
  `ELASTICACHE_CACHES`; `[manual]`: typed in the app), then the
  namespace tree (`adaptv2:` > `dev:` > ..., from the keys seen so far),
  S3 buckets,
  DynamoDB tables. **Middle**: what the left one holds - the keys
  `SCAN MATCH` finds (with type and TTL), a bucket's prefixes and
  objects, a table's items. **Right**: the detail - a key's value, an
  object's body, an item or the table's description - in the HTTP
  tab's response viewer (folds, search, copy, a JSON path filter).
- The **status row**: the profile, the region, the credential state
  (`logging in (CLOUD_LOGIN_CMD)...`, `static`, `token 42m left`,
  `token 42m left (stored)`, `login failed`, `not configured`) and the last error or
  note (export and value-search progress shows here too).

## Setting it up

Everything comes from the active profile (Settings tab > Profiles, or
the HTTP tab's Profiles view; `profile:<name>` in the tab bar says which
one, `<leader> p` switches it). The tab reads the profile's **env**
part; a key the env part doesn't set (or leaves empty) is looked up in
its **http** part. Every profile already has the cloud keys in its env
part, empty - `AWS_REGION`, `CLOUD_LOGIN_URL`, `CLOUD_USER`, `CLOUD_PASSWORD` (a secret),
`CLOUD_ROLE`, `CLOUD_ACCOUNT`, `CLOUD_LOGIN_CMD`, `S3_BUCKETS`,
`DYNAMODB_TABLES` - so you fill in values rather than remember names
(profiles that predate a key get it once at startup: `S3_BUCKETS` /
`DYNAMODB_TABLES` by the `cloud_keys_v3` marker; a key you delete stays
deleted). The [Adapt](#adapt) view needs no key: the seven empty
`ADAPT_*` keys 3.29 added are removed once at startup (`cloud_keys_v5`;
a value you set stays). Valkey is mostly not a profile key: ElastiCache
caches are named in `ELASTICACHE_CACHES` (not seeded),
user / password connections are added in the Valkey view (`n`, see
below). The empty `VALKEY_URL`
that 3.18 seeded is removed once at startup; a `VALKEY_URL` you set is
never touched. Empty means unset
everywhere: here, in `{{KEY}}` (an empty seeded key doesn't substitute;
the `shared` profile's or a collection's value still can) and in what a
terminal spawns (an empty seeded key is not exported, so your shell's
own `AWS_REGION` survives). On a "not configured" screen, **`e`** opens
the profile in the Settings tab.

### AWS (S3, DynamoDB, Valkey IAM auth)

| Key | |
| --- | --- |
| `AWS_REGION` | Required (`AWS_DEFAULT_REGION` is an alias: either one) |
| `AWS_S3_REGION`, `AWS_DYNAMODB_REGION` | Optional: that service's region (endpoint and signature), else `AWS_REGION` |
| `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` | Static credentials |
| `AWS_SESSION_TOKEN` | Optional, with static temporary keys (sent as `x-amz-security-token`) |
| `CLOUD_LOGIN_URL` | Your PingFederate SSO start URL: kludge logs in itself (see [Account login: Ping SSO](#account-login-ping-sso)) |
| `CLOUD_LOGIN_CMD` | A login command that prints temporary credentials (see [Account login](#account-login-a-credential-process)); overrides `CLOUD_LOGIN_URL` |
| `CLOUD_USER`, `CLOUD_PASSWORD` | Your Ping login (or the login command's `{user}` `{password}`) |
| `CLOUD_ROLE`, `CLOUD_ACCOUNT` | Which role to assume: a role name or ARN, the 12-digit account (or the command's `{role}` `{account}`) |
| `CLOUD_TOKEN_TTL_MIN` | Optional: the Ping session length asked of STS, or how long to trust a command's credentials printed without an `Expiration` (default 55) |
| `STS_ENDPOINT` | Optional: another STS for the Ping login (`http(s)://host[:port]`; a VPC endpoint, a test fake) |
| `S3_ENDPOINT` | Optional: `http://localhost:9000` for MinIO / LocalStack (path-style) |
| `DYNAMODB_ENDPOINT` | Optional: `http://localhost:8000` for DynamoDB Local |
| `S3_BUCKETS`, `DYNAMODB_TABLES` | Optional: the buckets / tables to browse, for a role that may not list them (see [Resource-scoped roles](#resource-scoped-roles)) |
| `ELASTICACHE_CACHES` | The ElastiCache caches the Valkey view's `[aws]` section lists - the only source of its rows (see [Valkey connections](#valkey-connections)); not seeded |
| `AWS_S3_BUCKET_PREFIXES`, `AWS_S3_ACCOUNT`, `AWS_SAML_ACCOUNT`, `AWS_DYNAMODB_TABLES` | Optional fallbacks when the listing is refused (same section) |

Which source is used: static keys when `AWS_ACCESS_KEY_ID` is set;
else `CLOUD_LOGIN_CMD` when set (an explicit override); else the Ping
login when `CLOUD_LOGIN_URL` is set. With none, the views name all
three.

**Home (static keys) vs work (Ping SSO).** At home you usually have an
IAM user's keys: set `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` and
`AWS_REGION` and you are done - the `CLOUD_*` keys stay empty. At work
you log in as yourself through PingFederate: set

```
AWS_REGION=eu-west-1
CLOUD_LOGIN_URL=https://sso.example.com/idp/startSSO.ping?PartnerSpId=urn:amazon:webservices
CLOUD_USER=me@example.com
CLOUD_PASSWORD=...
CLOUD_ROLE=ReadOnly
CLOUD_ACCOUNT=123456789012
```

and kludge does the browser's part itself (below). `CLOUD_ROLE` /
`CLOUD_ACCOUNT` may be left empty when Ping offers you only one role.
If your login needs something kludge can't do, `CLOUD_LOGIN_CMD` (a
command that prints credential-process JSON) still works and wins over
the URL. Filling the `CLOUD_*` fields without a URL or a command logs
nothing in. The keys go in the `[env]` part of the active app profile
(`[http]` is read too). When something is missing, the "not configured"
screen and `kludge cloud check` name the case - account fields without
a login, a Ping URL without its user or password, a key id without its
secret, or no `AWS_REGION` - never a value.

### Account login: Ping SSO

With `CLOUD_LOGIN_URL` set, kludge logs in the way a browser would
(modelled on saml2aws's Ping provider), on a worker, with a 30 s timeout
per request:

1. `GET CLOUD_LOGIN_URL` - typically
   `https://<ping-host>/idp/startSSO.ping?PartnerSpId=urn:amazon:webservices`
   (the "AWS" tile of your Ping portal) - following up to 10 redirects
   and keeping Ping's cookies.
2. On the login page, the form with a password field is filled with
   `CLOUD_USER` / `CLOUD_PASSWORD` (Ping's `pf.username` / `pf.pass`)
   and posted with its hidden fields.
3. Pages that only carry hidden fields (Ping's "press Resume" /
   `pf.ok` pages, SAML relays) are submitted as their script would, up
   to 6 of them, until a page holds the `SAMLResponse`.
4. The SAML assertion's AWS roles are read and one is picked:
   `CLOUD_ROLE` (a role name, `path/name` or a full ARN) and
   `CLOUD_ACCOUNT` (12 digits; dashes ignored) must both match when set;
   with neither set and one role offered, that one.
5. STS `AssumeRoleWithSAML` at `https://sts.<AWS_REGION>.amazonaws.com/`
   (unsigned: the assertion is the proof) for `CLOUD_TOKEN_TTL_MIN`
   minutes when set, else the assertion's `SessionDuration`, else an
   hour (held to STS's 15 min .. 12 h). The keys are cached and stored
   as for any login.

The status row shows `creds:logging in (CLOUD_LOGIN_URL)...`;
`kludge cloud check` names the source `ping (CLOUD_LOGIN_URL)`. Every
failure says what happened, never the password or the assertion:

| Message | Means |
| --- | --- |
| `Ping rejected the login (user or password)` | The login page came back after posting the password |
| `Ping asks for a second factor (form fields: otp; page: ...) - not supported yet` | An OTP / PingID / device page: use `CLOUD_LOGIN_CMD` for now, and report the fields named |
| `unexpected Ping page: <title>, form fields: <names>` | A page kludge doesn't know: report the title and field names so the flow can be adapted |
| `Ping login stopped after 6 pass-through pages without a SAMLResponse (last: <title>)` | A loop of auto-submitting pages |
| `Ping redirected more than 10 times (last: <url without query>)` | A redirect loop |
| `Ping answered HTTP <code> at <url> (<title>)` / `Ping request to <url> failed: ...` | Ping itself is down or unreachable |
| `the SAML assertion offers N roles: set CLOUD_ROLE ... to pick one: <account/role>, ...` | Several roles, none picked |
| `no role in the SAML assertion matches CLOUD_ROLE; offered: <account/role>, ...` | The role or account set is not offered |
| `the SAML assertion is encrypted: ...` / `offers no AWS role` | The Ping-side AWS connection needs adjusting |
| `STS AssumeRoleWithSAML failed: <Code>: <Message>` | STS refused (e.g. `AccessDenied`, `InvalidIdentityToken`, a duration over the role's maximum) |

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

`{password}` is filled as `"$CLOUD_PASSWORD"`, not as the value: the
login runs with `CLOUD_PASSWORD` in its environment, so the password
never sits in `sh`'s command line, which any process on the machine can
read with `ps` (7.0). If your login tool takes it as an argument, it
still lands in *that* tool's argv; a tool that reads `$CLOUD_PASSWORD`
or stdin keeps it out of every command line.

How it runs:

- **Automatically, on entering the tab**: when the Cloud tab comes to
  the front (or its profile changes while it is in front) and no valid
  set is held, the login starts on a worker at once. The status row
  shows `creds:logging in (CLOUD_LOGIN_CMD)...`, then
  `creds:token 54m left` (or `token 54m left (stored)` when another
  terminal, an earlier run or `kludge cloud check` already logged in),
  `creds:static` for static keys, or `creds:login failed` with the
  error. The views' first listing waits for it instead of failing.
  Nothing runs while the tab is not in front.
- **Refreshed ahead of time**: while the tab is in front, the login runs
  again by itself once under five minutes remain, so a long session
  never meets an expired token mid-list. A token that lives less than
  five minutes is not re-fetched until it expires.
- **Kept until it expires, across terminals and restarts**: the
  generated set is stored (see [Stored credentials](#stored-credentials))
  and reused by every terminal and after a server restart. An edit to
  any of the keys above, or to the profile's env part, logs in again.
- A failed login is not retried on its own: fix the profile, then `R`.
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

### Resource-scoped roles

A role may be allowed to read some buckets and tables but not to list
the account's (`s3:ListAllMyBuckets`, `dynamodb:ListTables`). Name them
in the profile and the views list those instead:

| Key | |
| --- | --- |
| `S3_BUCKETS` | Comma- or newline-separated bucket names; `s3://logs/` is read as `logs`. Set: the bucket list, and `ListBuckets` is never called |
| `AWS_S3_BUCKET_PREFIXES` | Without `S3_BUCKETS`, only when `ListBuckets` answers `AccessDenied`: each prefix becomes `<prefix>-<account>-<region>` |
| `AWS_S3_ACCOUNT`, `AWS_SAML_ACCOUNT`, `CLOUD_ACCOUNT` | The `<account>` above: the first one set, in this order (dashes dropped) |
| `AWS_S3_REGION` | The `<region>` above (default `us-east-1`); also S3's region |
| `DYNAMODB_TABLES` | Comma- or newline-separated table names. Set: the table list, and `ListTables` is never called |
| `AWS_DYNAMODB_TABLES` | Without `DYNAMODB_TABLES`, only when `ListTables` answers `AccessDenied`: the table list (legacy name) |
| `ELASTICACHE_CACHES` | Comma- or newline-separated ElastiCache caches for the Valkey view's `[aws]` section, read like `S3_BUCKETS` (trimmed, blanks skipped, a `rediss://` prefix dropped): `[name=]host[:port]` each, port 6379 by default. The `[aws]` section's rows, tagged `(profile)`; nothing calls ElastiCache to list them. Serverless when the host has `.serverless.`; the IAM token's cache name is `name`, else the host's: the label before `.serverless.` without its `-<id>` (`my-cache-x1y2z3.serverless.use1...` is `my-cache`), the label after `clustercfg.` / `master.` / `replica.` (`clustercfg.orders.abc123...` is `orders`), else the first label. The `shared` profile's entries are listed too (`(shared)`). `n` in `[aws]` appends to it |

ElastiCache has no listing fallback: its caches are always named in
`ELASTICACHE_CACHES` (there is no discovery; with none named the header
reads `[aws]  none`).

A list from the profile says so in the pane's border: `buckets 2
(configured)` / `tables 3 (configured)`. Any other listing failure is
shown as it is, never replaced by the fallback; a refused listing with
no fallback says which key would help. Opening a bucket, an object or
a table the role may not read shows the AWS error code and request id
(never a credential) and a hint naming the permission, e.g.

```
s3 403 GET /logs/: AccessDenied: Access Denied (request id 4X2..) - hint: the role needs s3:ListBucket on logs
```

(`s3:GetObject` for an object, `dynamodb:Scan` for a table's items). A
refused `DescribeTable` does not stop the scan: the table opens with
its key schema unknown (the detail says why).

### Valkey (legacy profile keys)

Valkey connections are managed in the Valkey view (next section). A
profile that still sets these keys shows up there as the `profile`
connection; nothing else needs them.

| Key | |
| --- | --- |
| `VALKEY_URL` | `redis://[user[:password]@]host[:port][/db]`; `rediss://` for TLS. Wins when set |
| `VALKEY_HOST`, `VALKEY_PORT` (6379), `VALKEY_USER` | ElastiCache / MemoryDB IAM auth instead: the password is an IAM auth token signed with the AWS credentials above. `VALKEY_USER` is also the IAM user every `[aws]` row connects as (not legacy; the `shared` profile's when the active one has none) |
| `VALKEY_CACHE` | The replication group / cache name the token is for (default: the host's first label) |
| `VALKEY_SERVERLESS` | `true` for a serverless cache |
| `VALKEY_TLS` | `false` to connect without TLS in host mode (IAM auth needs TLS; the default is on) |
| `VALKEY_TIMEOUT_MS` | Connect (TCP + TLS) and read timeout, 100..120000 (default 5000) |

A view that can't run shows what to set instead of a list.

### Vault

| Key | |
| --- | --- |
| `VAULT_ADDRESS` | The one key: `https://vault.example:8200` (a trailing `/` or `/v1` is dropped) |

Everything else is derived or typed in the view. The login uses the
AWS credentials above (static keys, the login command or Ping SSO) and
the **role** `<account>_<role name>` of the role ARN - `CLOUD_ROLE` when
it is an ARN, else `arn:aws:iam::<CLOUD_ACCOUNT>:role/<CLOUD_ROLE>`.
For odd deployments only, these override:

| Key | Default |
| --- | --- |
| `VAULT_ROLE` | `<account>_<role name>` from `CLOUD_ROLE` / `CLOUD_ACCOUNT` |
| `VAULT_MOUNT` | `aws` (the AWS auth method's mount) |
| `VAULT_KV_MOUNT` | `kv2` |
| `VAULT_IAM_SERVER_ID` | none; the value a mount's `iam_server_id_header_value` wants (sent, and signed, as `X-Vault-AWS-IAM-Server-ID`) |
| `VAULT_NAMESPACE` | none (`X-Vault-Namespace`) |
| `VAULT_CACERT` | none; a PEM file of the CA that signed Vault's certificate |
| `AWS_STS_REGION` | `AWS_REGION`, else `us-east-1`; `global` signs for `sts.amazonaws.com` |

### Lambda

Nothing to set beyond the AWS credentials and region above. Optional:

| Key | |
| --- | --- |
| `LAMBDA_FUNCTIONS` | The functions to list when the role may read them but not `ListFunctions`: names or ARNs, comma or newline separated (`orders-api, arn:aws:lambda:us-east-1:123456789012:function:report`). Set, `ListFunctions` is never called; the list says `(configured)` |
| `AWS_LAMBDA_REGION` | The region of the functions and their CloudWatch logs (default: the credentials' / `AWS_REGION`) |
| `LAMBDA_ENDPOINT`, `LOGS_ENDPOINT` | Other hosts for the Lambda and CloudWatch Logs APIs (LocalStack: `http://localhost:4566`) |

`[cloud] lambda_log_lines` (200) is how many of a function's last log
lines the Logs section reads.

### Valkey connections

The Valkey view's left pane lists two sections, one source each:

| Section | Where the rows come from | Auth |
| --- | --- | --- |
| `[aws]` | the active profile's **`ELASTICACHE_CACHES`** and the `shared` profile's (see below) - nothing calls ElastiCache | IAM: a token presigned with the profile's credentials, TLS always |
| `[manual]` | the `cloud/valkey` table: alias, host, port, user, password, timeout, TLS, typed in the app | the typed user / password; TLS as set |

```
[aws]  3
    sess  sess-x1y2z3.serverless.use1.cache.amazonaws.com:6379  serverless  (profile)
    orders  clustercfg.orders.abc123.use1.cache.amazonaws.com:6379  cluster  (profile)
    jobs  master.jobs.def.use1.cache.amazonaws.com:6379  cluster  (shared)
[manual]  2
  @ profile  VALKEY_URL redis://...
    local  127.0.0.1:6379/0
*  all keys  42
+ session:  30
  user:  12
```

**ElastiCache caches are named in the profile.** `ELASTICACHE_CACHES`
is comma- or newline-separated, `[name=]host[:port]` each (port 6379 by
default; `rediss://` and a trailing `/` are dropped):

```
ELASTICACHE_CACHES = orders=clustercfg.orders.abc123.use1.cache.amazonaws.com, sess-x1y2z3.serverless.use1.cache.amazonaws.com:6379
```

An `[aws]` row is `name  host:port  serverless|cluster  (profile)` -
`(shared)` when it comes from the `shared` profile, whose entries every
profile lists too (the active profile's wins on the same endpoint).
There is no ElastiCache discovery (it was removed: the accounts it was
for never allow `elasticache:Describe*`), so nothing is asked of AWS to
list them; `R` re-reads the profile. With no entry the header reads
`[aws]  none`; the "No Valkey connection yet" screen and `?` name the
key and the entry format.

`Enter` on an `[aws]` row connects with IAM auth: the token is signed
for the **cache name** (the entry's `name=`, else the one its host
implies - see [Resource-scoped roles](#resource-scoped-roles)), with
`ResourceType=ServerlessCache` for a serverless host (`.serverless.`),
TLS on. The user is the profile's **`VALKEY_USER`** (the `shared`
profile's when the active one has none): an entry names no user. With
neither, `Enter` says `aws cache <name>: no IAM user - set VALKEY_USER
in the profile (or in shared)`.

`@` marks the connection this terminal uses; the status row says
`valkey:<name>` (`valkey:aws:<name>` for an `[aws]` row). A profile
that still sets `VALKEY_URL` or `VALKEY_HOST` (legacy) adds the
`profile` entry under the section its keys imply (`VALKEY_URL`:
`[manual]`; `VALKEY_HOST`: `[aws]`). Once connected the namespace tree
follows (see [The namespace tree](#the-namespace-tree)). With nothing
to list at all the view says so and points at `n`.

**A connect lists one group, not every key.** Connecting reads one
`SCAN` page (`COUNT 1000`; on a cluster, from the first primary that
has keys) to draw the tree, selects its first group (`session:` above)
and lists that group's keys (`SCAN MATCH session:*`, paged as ever).
When the sample has no group - no key with a `:`, or no key at all -
nothing is listed and the keys pane says `pick a group, or * for all
keys`. `*  all keys` is still the row under the connections: `Enter` on
it lists everything, as before. `Enter` again on the connection in use
keeps the group you were on (when the new sample still has it); another
connection starts on its own first group. `kl cloud valkey keys` still
lists `*` (`-n 200`).

| Key (left pane) | |
| --- | --- |
| `Enter` | Connect this terminal to it (another terminal keeps its own) |
| `n` | Add one, its section prefilled from the cursor (`manual` when it is on neither): in `[aws]` an `ELASTICACHE_CACHES` entry `[alias=]host[:port]` appended to the active profile (no row stored); in `[manual]` a stored connection |
| `e` | `[manual]`: edit it in the same form, prefilled; the password shows as `********` and is kept unless you change it. A profile `[aws]` entry: edit it (alias, host, port). On `profile`, open the profile in the Settings tab |
| `d` | Remove the stored connection / the profile entry (`y` confirms) |
| `R` | Re-read the stored list (a CLI change from another terminal) and the profile (its `ELASTICACHE_CACHES`), then the keys - nothing moves and the connection in use stays (see [Refreshing](#refreshing-r)) |

The form:

```
+ add a Valkey connection ------------------------------------------+
| alias      [local                                                ]|
| section     aws [manual]                                          |
| host       [127.0.0.1                                            ]|
| port       [6379                                                 ]|
| user       [me                                                   ]|
| password   [**********                                           ]|
| timeout ms [5000                                                 ]|
| TLS        [ ]                                                    |
| IAM auth   [ ] manual: n/a                                        |
| cache name manual: n/a                                            |
| serverless [ ] manual: n/a                                        |
|  Enter save   Tab next field   Esc cancel                         |
+-------------------------------------------------------------------+
```

`Tab` / `S-Tab` move between fields (a disabled one is skipped);
`t`, `Left` / `Right` flip the section and the TLS box (`y` / `n` set
it); `Enter` saves. With the section on `aws` only **alias** (the cache
name, optional: empty = the one the host implies), **host** and
**port** are typed - the rest reads what the entry gets (IAM token,
TLS on, the user from `VALKEY_USER`, serverless from the host) - and saving appends `alias=host:port` to the
profile's `ELASTICACHE_CACHES` (a repeated endpoint is refused).
Editing an entry keeps its section (and its profile: `shared` for a
`(shared)` row). A `[manual]` save checks the alias (non-empty, unique,
`letters digits - _ .`, not `profile`; stored lowercase), the host
(non-empty, no scheme or path), the port (1..65535) and the timeout
(100..120000 ms); a problem shows in the form's bottom line and the
form stays open. The timeout bounds the connect (TCP + TLS) and each
read. An empty user with a password sends `AUTH <password>`; a user
and a password `AUTH <user> <password>`; neither, no `AUTH` at all.

From a shell:

```
kludge cloud valkey list
kludge cloud valkey add orders --aws --iam --host clustercfg.orders.abc.use1.cache.amazonaws.com [--user app]
kludge cloud valkey add prod --aws --iam --host master.prod-cache-x.use1.cache.amazonaws.com --cache prod-cache
printf '%s\n' "$TOKEN" | kludge cloud valkey add tok --aws \
    --host cache-1.abc.cache.amazonaws.com --password-stdin
printf '%s\n' "$PW" | kludge cloud valkey add local --manual --host 127.0.0.1 \
    --user me --password-stdin [--tls|--no-tls] [--port 6379] [--timeout 5000] [--db 0]
kludge cloud valkey add local redis://:secret@127.0.0.1:6379/0 --manual   # a url still works
kludge cloud valkey rm local
```

`--aws --iam` writes `<name>=host:port` (`--cache <name>` for the
name) to the active profile's `ELASTICACHE_CACHES` - through the
server when one runs - and `--user` becomes `VALKEY_USER` when the
profile has none (else it is not kept, and said); `--serverless` is
accepted and read from the host. `--aws` with a password (the
cluster's auth token) stores a `[manual]` row with TLS on. A url is
parsed into the same fields (with no `--aws` / `--manual` the url
decides: `user:password@`, or a `redis[s]://` url with no user, is
`manual`; a bare `host[:port]` or `rediss://user@host` is `aws`).
`list` prints the stored rows (alias, section, `host:port`, `tls` /
`-`, `iam` / `-`, the user) and then the profile's entries (`aws`,
`tls  iam`, `VALKEY_USER`, `(profile <name>)`) - never a password.
`rm <name>` removes a stored row, else the active profile's entry of
that cache name.

**Upgrading from typed `[aws]` rows (v3.31 and before).** Once (a
`valkey_aws_converted_v1` marker row in `cloud/valkey`), on the first
read of the connections - a session's Valkey view, or a `kludge cloud
valkey` command with no server running - every stored `[aws]` row
goes: one with IAM auth becomes an `ELASTICACHE_CACHES` entry
`[name=]host:port` of the **`shared`** profile (made when missing; an
endpoint already listed once; `name=` is its cache name when that
differs from the one the host implies), and its user `shared`'s
`VALKEY_USER` when `shared` has none (else it is dropped and the
message names it); one with a password becomes a `[manual]` row with
TLS on, same alias. The status row says once `valkey: converted N aws
connection(s) into ELASTICACHE_CACHES (shared), M into [manual]`.
The same first read clears the rows of `cloud/valkey_aws`, the removed
discovery's cache.

### Valkey Cluster (configuration endpoints)

A cluster-mode cache works through its **configuration endpoint**
(`clustercfg.<name>....cache.amazonaws.com`) - name that, not a node.
On the first use of a connection kludge asks it `CLUSTER SLOTS`
(a standalone server answers `cluster support disabled` and nothing
else changes) and from then on:

- **Routing.** Every read with a key goes to the primary that owns the
  key's hash slot (CRC16 of the key, or of its `{hash tag}`); `PING` /
  `INFO` go to the endpoint. A screenful of badges is one pipeline per
  node it touches, the replies back in order; the detail keeps its own
  connection on each node, as on one server.
- **Redirects.** A `MOVED` (the slot changed hands) is retried on the
  node it names and the slot map is read again; an `ASK` (the slot is
  migrating) is retried there after `ASKING`, the owner kept. At most
  three redirects a command; then the error says `cluster redirect
  handling exhausted for slot N` - never a raw `MOVED` on screen.
- **The full scan.** `SCAN` walks every primary in `host:port` order,
  each to its end, so `*  all keys`, the tree, `G`, `R`, the watch, the
  value search, the export and `kl cloud valkey keys` cover the whole
  cluster. `MATCH` runs on each node; `COUNT` is a per-node hint. If
  the primaries change during a listing it starts again once (no row
  twice); a second change is an error - `R` lists again.
- **When the map cannot be read.** A user whose ACL refuses `CLUSTER
  SLOTS` (`NOPERM`), or a proxy that does not know the command, gets
  what 6.3.1 did and a little more: every read starts at the endpoint,
  a `MOVED` / `ASK` is still followed (same bound) and the slot it names
  is remembered, so the next read of that slot goes straight to its
  node. The key list covers only the node the endpoint reached: the
  status line says `cluster topology not readable (NOPERM): listing one
  node only` once, the keys pane's border `one node: topology not
  readable`, and `kl cloud valkey keys` prints the same line on stderr.
  Any other refusal is shown as an error.
- **Database 0 only.** A cluster has one database: a connection with
  another `db` is refused (`this is a cluster, which has database 0
  only`).
- **Auth.** Every node connection authenticates as the endpoint did:
  the same user and password, or a fresh IAM token for the same cache
  name and user (never the node's host); TLS checks the node's own
  name. Replicas are never read.

The map is kept in memory for 60 s per connection (shared by every
session on the server) and read again after a redirect or a broken
node connection.

### Checking a profile: `kludge cloud check`

```
kludge cloud check [profile] [--valkey <name> | --all-valkey]
```

Valkey is the profile's own connection, else the first stored one,
else the first `ELASTICACHE_CACHES` entry; `--valkey <name>` probes
that one (`profile` = the profile's own; a cache name = the profile's
entry, signed as `VALKEY_USER`) and
`--all-valkey` probes each, one `valkey:<name>` line apiece
(`valkey:aws:<name>` for an entry).

Resolves the profile's credentials (default: the `[profiles] active`
profile) and runs one read-only probe per configured service with the
real clients - S3 `ListBuckets`, DynamoDB `ListTables` (every page),
Valkey `PING` + `INFO server`. With `S3_BUCKETS` / `DYNAMODB_TABLES`
set it probes the first configured bucket (`ListObjectsV2`, one key)
and table (`DescribeTable`) instead, and the line says so:

```
s3           ok    ListObjectsV2 s3://logs (S3_BUCKETS, first of 2): 1 key  (95 ms)
dynamodb     ok    DescribeTable users (DYNAMODB_TABLES, first of 1): ACTIVE, 42 items  (61 ms)
```
 It needs no server. Stored temporary
credentials are used while valid (`login command, stored, 54m left`);
otherwise the login runs and its set is stored for the tab and the next
check - the only thing it writes.

```
kludge cloud check - profile `work`
credentials  ok    login command, expires 2026-09-30T14:00:00Z (54m left)  (812 ms)
s3           ok    ListBuckets: 3 buckets  (412 ms)
dynamodb     ok    ListTables: 12 tables  (230 ms)
valkey       skip: not configured (no connection: n in the Cloud tab's Valkey view, or kludge cloud valkey add <name> --aws|--manual --host <h>)
result: ok
```

There is no `elasticache` line: nothing calls ElastiCache (its caches
are the profile's `ELASTICACHE_CACHES`, probed as Valkey connections).

The `lambda` line counts the functions (`ListFunctions`, every page),
or with `LAMBDA_FUNCTIONS` reads each named one (`GetFunction`):

```
lambda       ok    ListFunctions: 14 functions  (220 ms)
lambda       ok    GetFunction orders-api, report (LAMBDA_FUNCTIONS): 2 of 2 ok  (140 ms)
lambda       fail: GetFunction orders-api, gone (LAMBDA_FUNCTIONS): 1 of 2 ok; gone: lambda 404 GetFunction: ResourceNotFoundException: Function not found: gone
lambda       skip: lambda:ListFunctions denied (name the functions in LAMBDA_FUNCTIONS): lambda 403 ListFunctions: AccessDeniedException: ...
```

A refused `ListFunctions` is a skip (the role may be scoped to some
functions), any other error a failure.

With `VAULT_ADDRESS` set there is a `vault` line: the login and a
`LIST` of the KV top level - never a secret read:

```
vault        ok    https://vault.example:8200 role 123456789012_reader lease 59m, top level: not permitted (type an ap number in the view)  (180 ms)
vault        fail: vault login 400 (auth/aws, role 123456789012_reader): missing header "X-Vault-AWS-IAM-Server-ID"
```

Each line is `ok`, `fail: <error>` or `skip: <why>` (not configured in
the profile), with its time. The credentials line names the source
(`static`, `login command`, `ping (CLOUD_LOGIN_URL)`) and the expiry,
never a value. A failed
login fails the AWS services without calling them
(`fail: no credentials (see above)`). The exit code is 1 when a
configured service fails, or when nothing is configured at all; else 0.

### Reading from the shell: `kl cloud <service> <verb>`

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

Quick reads without opening the tab (`kl cloud` alone opens it). They
are read-only whatever `[cloud] allow_writes` says, use the profile's
credentials the way `kludge cloud check` does (a stored login is
reused), and need no server. Every verb takes `--profile` / `--env`
(default `[profiles] active`) and `--json`; data goes to stdout,
messages to stderr; exit 0, 1 when it failed (not found, denied), 2 on
a usage error.

```
$ kl cloud s3 ls logs
PRE                            2024/
33   2024-02-01T00:00:00.000Z  config.json
5    2024-02-01T00:00:00.000Z  readme.txt
$ kl cloud ddb get users '{"pk": "user#1", "sk": "profile"}'
{
  "age": 36,
  "name": "Ada",
  "pk": "user#1",
  "sk": "profile"
}
$ kl cloud valkey get profile:1 --conn cache1
hash  no ttl  2 elements  (cache1)
name  Ada
role  admin
$ kl cloud vault ls ap000001/plat
ap000001/plat/tenant01/
ap000001/plat/tenant02/
```

- `s3 ls` lists one page of keys (a note says when there are more);
  `--all` follows every continuation token. With `S3_BUCKETS` in the
  profile the bucket list is those names, as in the view.
- `s3 get` writes the object's bytes as stored: to stdout when piped,
  to a file with `-o`; a binary object is refused on a terminal.
  `--json` gives `body` (text) or `body_base64`.
- `ddb scan` prints one JSON item per line with plain values; `--raw`
  keeps DynamoDB JSON. `ddb get`'s key is plain JSON (a string is `S`,
  a number `N`) or DynamoDB JSON (`{"pk": {"S": "user#1"}}`).
- The Valkey verbs take `--conn`: a stored connection's name,
  `aws:<cache>` (an `ELASTICACHE_CACHES` entry), `profile` (the
  profile's own `VALKEY_*`) or a `redis://` / `rediss://` URL - its
  password is masked in every message. Without it they use
  `[http.providers] valkey`, then `profile`. `valkey get` prints the
  first page of a collection (200 elements, a stream's newest 100) and
  says when there is more; the type, TTL and size go to stderr.
- **`vault ls` prints paths, never a value** - only `LIST` is sent. The
  Vault view is read-only with no export, and the CLI keeps that rule.

## Using it

### Everywhere

| Key | |
| --- | --- |
| `1` / `2` / `3` / `4` / `5` | Valkey / S3 / DynamoDB / Vault / Lambda, from the lists. The tab keeps plain `1`..`5`; `<leader> N` still jumps tabs, other digits (`6` and up) jump as usual. In the detail every digit is a count (leave it with `[` first; in Vault's secret `h` / `Esc`, since `[` / `]` step versions there). Each view keeps its panes, cursors and detail |
| `A` | In the Valkey keys: the [Adapt](#adapt) view on the provider whose hash is under the cursor - its only way in. A key whose hash has no `metadata.provider_id` says `A: not an Adapt provider hash (no metadata.provider_id)` and stays. `Esc` on the sections (nothing to close) or `[` from them goes back to Valkey |
| `]` / `[` | The next / previous pane: left, middle, detail (once something is open) |
| `s` | Export what the focused pane shows (see [Export](#export)) |
| `R` | Re-read the focused pane's level (the detail: the open key / object; the Valkey keys: the SCAN and the open value, in place; Valkey: see [Refreshing](#refreshing-r)) |
| `Esc` | Stop what is running first: an export, a value search, `G`'s loading. Otherwise the pane's own `Esc` |
| `D` / `P` | Delete / put (see [Writes](#writes)) |
| `F1` | Help (in the Valkey lists a plain `?` is the value search, in the detail the backward search; `F1` and `<leader> ?` still open help) |

### The lists (left and middle)

| Key | |
| --- | --- |
| `j` / `k`, arrows, `PgDn` / `PgUp`, `g` | Move |
| `Enter` / `l` / `Right` | Drill in: a namespace node expands (a second `Enter` lists its keys), a bucket or table fills the middle; a prefix descends; a key, object or item opens in the detail |
| `h` / `Left` / `Backspace` | Middle: up a prefix (S3); at the top, back to the left pane. The parent's cursor and scroll come back. Valkey left: collapse the namespace node (or its parent) |
| `/` | Filter, live as you type: buckets / tables / namespaces by name, S3 prefixes and objects by name, DynamoDB items by **any attribute's text**, Valkey keys by name. `Enter` keeps it (shown in the title), `Esc` clears it. Valkey: `Enter` also makes it the server-side `SCAN MATCH` (a bare word is `*word*` inside the namespace; `user:*` as written), with the local filter kept on top. DynamoDB items: `Enter` on a **condition expression** (`status = "active" AND age > 30`) scans the table with it as a `FilterExpression` instead (see [DynamoDB queries](#dynamodb-queries-and-filter-expressions)) |
| `?` | Valkey: search the **values** of the listed keys (`Enter` starts it) |
| `w` | Valkey keys: watch them - see [Watching keys](#watching-keys-w) |
| `G` | Middle: to the end, and keep loading pages until there are no more (`Esc` stops; 100,000 rows at most) |
| `m` | Middle: the next page now. Reaching the end of the list loads it too (DynamoDB: `n` too) |
| `Q` | DynamoDB items: the query form (see below) |
| `y` | Copy the row: the key / namespace, `s3://bucket/key`, the table, the item as JSON |
| `Esc` | Clear the filter (Valkey: and the `MATCH` pattern, and value-search hits) |

Counts in the middle title read `1000 of ?` while more pages exist
and the plain total once everything is in: SCAN cursors (1000 keys a
page), S3 continuation tokens (the server's 1000), DynamoDB
`LastEvaluatedKey` (1000 items a page, several requests when the 1 MB
response limit cuts one short).

### The namespace tree

The Valkey view's left pane groups the keys seen so far by **every** `:`
segment: `adaptv2:  734` expands to `dev:  12`, `rest:  722` and so on;
`+` marks a collapsed node with children, `-` an expanded one. A node
with no keys of its own and one child is one row (`adaptv2:rest:`), so
a deep single path is not five presses. `Enter` / `l` on a collapsed
node expands it; on an open or leaf node it lists the keys under that
whole prefix in the middle (`SCAN MATCH adaptv2:rest:*`). `h` collapses.
`/` searches every node, open or not. `*  all keys` stays first, but a
connect starts on the first group (see [Valkey
connections](#valkey-connections)). The
counts are of the keys the SCANs returned (no extra SCAN); after an
`R` (or a watch tick) the keys the pattern listed before and the fresh
listing lacks leave the tree once that listing is complete, so a count
shrinks and an emptied node goes (a cursor on it moves to its parent).

In the keys pane the type / TTL badges are read for the rows **on
screen** (one round trip per screenful, remembered while the list
lives; `R` reads them again, the old ones drawn until the new ones
answer), and moving the cursor shows the key's
value in the detail once it rests (120 ms) - on its own connection, so a
far-away server's detail is not queued behind badges.

### Watching keys (`w`)

For data that changes fast, `w` in the Valkey keys turns on a **watch**:
every `[cloud] valkey_watch_secs` (5) seconds the view runs the SCAN
again and, when a value is open in the detail, reads that value again
in place - exactly what `R` in the keys does (see
[Refreshing](#refreshing-r)). The keys' title says `watch 5s`; `w`
again (or leaving the view or the connection) stops it. It is not
synchronous: a tick is skipped while the last one's request is still
out, and a value about to be replaced by a cursor move's preview is not
read again. Only while the
Valkey view is in front: with another tab in front nothing is read, and
the watch picks up again on return. `valkey_watch_secs = 0` turns the
toggle off (`w` says so). In the detail `w` stays the word motion.

### Refreshing (`R`)

`R` in the Valkey view refreshes the level of the pane it is pressed in,
and moves nothing: the focus, every cursor and scroll position, the `/`
filters, the `SCAN MATCH` pattern (the namespace in force), the
expanded nodes and the open value with its view all stay.

| Pane | `R` reads again |
| --- | --- |
| Keys (middle) | **New keys**: the pattern in force SCANned again (one SCAN; the first page, as on entry). The cursor stays on its key by name (a gone key: the same row); badges stay drawn until read again; a value search's hits follow their keys; the tree follows the listing. The open value is read again in place |
| Detail (right) | **This key's value**, in place: the `.` path filter, the row filter, a zoomed row (the same field / index / member), a `/` search, the cursor, scroll, column, folds, a selection and full size are re-applied on the new value. Only a gone key changes the view: the title and the status say `(key gone)`. A zoomed row that went away goes back to the table and says so; a `.` path the new value lacks keeps the filter and says `no such path` |
| Left (connections + tree) | The stored connections and the profile (`[aws]` rows: its `ELASTICACHE_CACHES`), then what the keys pane's `R` does. When neither changed nothing else happens - no reconnect, the connection in use stays, `[aws]` ones included |

### The detail (right)

The HTTP tab's response viewer: a **read-only vim viewer**, like every
text pane in kludge. Whatever it shows - the value, the raw item, the
`.` filtered part, a `?` value-search hit - answers the same keys, so a
filtered result can be selected and copied without editing or saving
anything:

| Key | |
| --- | --- |
| `h j k l`, `w b e`, `W B E`, `0 ^ $` | Move the cursor (a cell); counts: `3j`, `2w` |
| `gg` / `G`, `{n}G`, `{ }`, `%` | Top / bottom / line `n`, paragraphs, the matching bracket |
| `PgDn` / `PgUp`, `zz` | A page down / up, the cursor line in the middle |
| `z a` / `z o` / `z c` / `z M` / `z R` | Fold the JSON block: toggle / open / close / all / none |
| `/` / `?`, `n` / `N` | Search the whole value forward / back (smart case; the count is in the title), next / previous hit (a hit inside a fold opens it) |
| `v` / `V`, `y` | Select characters / lines; copy them |
| `yy`, `y` + a motion, `Y` | Copy the line (a closed fold: its block), `yw` / `y$` ..., the whole value |
| `f` | Full size: the detail takes the tab (`f`, `q` or `Esc` back) |
| `.` | A JSON path filter: `.a.b[0]`, `["a b"]`; `.` alone (or `Esc`) clears it |
| `r` | DynamoDB item: the raw, attribute-typed JSON (`{"S": "Ada"}`) instead of the plain one |
| `m` | S3 object: read the next 1 MB. A Valkey list / set / sorted set: the next 200 |
| `Enter` | A Valkey table row (hash field, list / set element, sorted-set member, stream entry): its value full size, pretty JSON when it is JSON (`Esc` back to the table) |
| `.` (a Valkey table) | Only the rows whose left column (field, index, score, id) holds the text, ignoring case; empty (or `Esc`) shows all again |
| `z h` / `z l` | Scroll sideways (the view also follows the cursor) |
| `h` at column 0, `Backspace`, `Esc` | Back to the middle (`Esc` clears a selection, search or filter first) |

Nothing in the detail edits: `i a o d c x p u` do nothing, and the
title says `read-only` (`VISUAL read-only` / `V-LINE read-only` while
selecting).

- **Valkey**: the line above says the type, the TTL, the encoding
  (`OBJECT ENCODING`), the memory (`MEMORY USAGE`) and the length -
  each left out when the server refuses it (ElastiCache Serverless
  refuses some). The value is shown in its shape:

  | Type | Shown as | Read with |
  | --- | --- | --- |
  | string | as stored; pretty JSON when it is JSON | `GET` |
  | hash | `field \| value` | `HGETALL` |
  | list | `index \| value`, 200 at a time (`m` more) | `LRANGE` |
  | set | `index \| value`, 200 at a time (`m` more) | `SSCAN` |
  | sorted set | `score \| member`, 200 at a time (`m` more) | `ZRANGE ... WITHSCORES` |
  | stream | `id \| fields`, the last 100 entries, newest first | `XREVRANGE ... COUNT 100` |

  A value on a row is one line: JSON compacted, newlines shown as `\n`,
  cut at 80 characters with `...`. `Enter` on the row opens it whole
  (full size, pretty JSON, foldable); `Esc` goes back to the table.
  `.` filters the rows by their left column. The title counts the rows
  read (`200 of 450 (m more)`).

  ```
  | profile:1  L1/6 read-only | 4 of 4 ---------------- |
  | hash  no ttl  listpack  4 fields                     |
  | field | value                                        |
  | ------+------                                        |
  | name  | Ada                                          |
  | prefs | {"theme":"dark","size":12}                   |
  ```

  The key list shows each key's type badge (`str hash list set zset
  strm`) and TTL: `zset board  ttl 300s`.
- **S3**: the line above has the size, type, date and ETag. Text and
  JSON are shown directly (JSON pretty-printed, foldable); binary
  shows what it is, its size and the first 256 bytes in hex (`s`
  exports the body). Objects over 1 MB open with their first 1 MB;
  `m` reads the next range (up to 16 MB in the detail; once the whole
  object is in, JSON is laid out as JSON).
- **DynamoDB**: opening a table shows its description; an item opens
  as plain JSON (`{"S": "a"}` shown as `"a"`, numbers as numbers, sets
  as arrays); `r` shows it as stored.

Every list and every body is drawn a window at a time, so a 10k-key
list, a 100k-line JSON body or a 16 MB object scroll as fast as short
ones. Text that isn't printable ASCII is shown as `?` (control
characters as `.`); `y` copies the real text.

### DynamoDB queries and filter expressions

`Q` in a table's items opens the query form. `DescribeTable` (read
when the table opens) gives the key schema, the indexes and the key
types; a role refused `DescribeTable` can scan but not query.

```
+ query orders ------------------------------------------------------+
| index       table [by-status] by-total  by-customer-total          |
| status =   [open                                                  ]|
| created    [none] =  <  <=  >  >=  begins_with  between            |
| value      [-                                                     ]|
| and        [between only                                          ]|
| filter     [total > 10                                            ]|
| limit      [100                                                   ]|
| order      [asc] desc                                              |
| consistent [ ] global index: eventual only                         |
|  Enter query   Tab next field   Esc cancel                         |
+--------------------------------------------------------------------+
```

- **index**: the table or one of its global / local secondary indexes
  (`Left` / `Right`); the key names follow it.
- **`<partition key> =`**: the value. It is typed by the attribute's
  declared type (`S` / `N`), else a number when it reads as one;
  `"..."` forces a string.
- **sort key**: `none = < <= > >= begins_with between`, its value, and
  for `between` the second (`and`). An index with no sort key has none.
- **filter**: a condition expression on the other attributes (below).
- **limit**: items DynamoDB evaluates per request - one page (`n`
  loads the next, from `LastEvaluatedKey`).
- **order**: `asc` / `desc` (`ScanIndexForward`).
- **consistent**: a strongly consistent read (the table and local
  indexes; a global index is eventual only).

`Enter` runs it on a worker; the items pane shows the results titled
`orders (query)  50 of ?`, the status row and the pane's bottom border
say the condition and the counts (`50/50 scanned  n more  query
by-status: status = "open" and created >= 1100 | filter total > 10 |
desc`). `Q` again reopens the form as you left it. `Esc` (with no text
filter) goes back to the table's scan. `s` exports what the query
returns - every page, the same request.

**Filter expressions** are typed with literals - no placeholders:

```
status = "active" AND age > 30 AND contains(tags, "x")
(kind = "a" OR kind = "b") AND NOT attribute_exists(deleted_at)
size(items) >= 3 AND meta.owner.name <> "bot" AND items[0].sku IN ("x1", "x2")
price BETWEEN 10 AND 20 AND begins_with(sk, "order#") AND attribute_type(n, "N")
```

Comparisons `= <> != < <= > >=`, `BETWEEN .. AND ..`, `IN (...)`,
`AND` / `OR` / `NOT` (any case) and parentheses; the functions
`attribute_exists`, `attribute_not_exists`, `attribute_type`,
`begins_with`, `contains` and `size`; dotted paths and `[n]` list
indexes; literals `"text"` (or `'text'`), numbers, `true` / `false`,
`null`. A name that clashes with a keyword goes in backticks (`` `and`
``, `` `first name` ``). kludge sends the placeholder form DynamoDB
wants: every name aliased (`#n0`) - so reserved words like `status`,
`name` or `size` just work - and every literal a typed value (`:v0` ->
`{"S": "active"}`, `{"N": "30"}`, `{"BOOL": true}`, `{"NULL": true}`).
A mistake is named by column: `filter: col 7: expected a value ...`.

The same expressions work with `/` in the items pane: `Enter` on text
that parses scans the table with it as a `FilterExpression` (title
`orders (filter)`, the counts `125/250 scanned` - `Count` /
`ScannedCount`); text that doesn't parse stays the plain text filter of
the loaded items, and the status row says so (`plain-text filter of
the loaded items (not an expression: col 5: ...)`). `Esc` clears the
text filter first, then the expression (back to the scan).

### Valkey value search (`?`)

`?` asks for a text and searches the values of the keys the middle
pane lists (filter applied) - at most `[cloud] value_search_max_keys`
(2000) of them - on a worker: each key is read (`TYPE`, `TTL` and its
value) and kept when its value contains the text, ignoring case. The
middle then lists only the hits (`?text: 3 hits` in the title), and
the status row counts as it goes: `value search "text": 3 hit(s),
150/2000 key(s) checked`. `Esc` cancels (the hits so far stay); `Esc`
again shows every key.

### Export

`s` opens a small form: the path (relative to the directory the
terminal was launched from; `~/` is home) and, where there is a
choice, the format (`Tab` to it, `Left` / `Right` to choose). What it
writes depends on the pane:

| Pane | Writes | Formats |
| --- | --- | --- |
| S3 detail | the whole object body (read in 8 MB ranges) | as stored |
| S3 middle | the prefix listing, every page (the filter applied) | CSV: `kind,key,size,modified,etag` (`kind` is `prefix` / `object`) |
| DynamoDB detail | the item as shown (plain, or raw after `r`) | JSON |
| DynamoDB middle | every item of the table's scan, filter-expression scan or query (the same request, every page; the text filter applied), or the selected item | JSON lines (one plain item per line), or CSV (the key attributes first, then every other attribute name seen, sorted; nested values as JSON) |
| Valkey detail | the key's value: a string as stored, a collection as JSON (up to 1000 elements) | as stored / JSON |
| Valkey middle | the listed keys (filter and value-search hits applied) | JSON (an array of `{"key", "type", "ttl", "value"}`) or JSON lines |

The export runs on a worker with its progress in the status row;
`Esc` cancels it and removes the partial file. It never overwrites: a
file that exists asks `... exists: overwrite it?` first (`y`
overwrites, anything else leaves it). A CSV of a whole table keeps the
items in memory until the end (its columns need every item); JSON
lines streams.

## Vault

HashiCorp Vault KV v2, **strictly read-only**: the view is a window
onto a secret you would otherwise read through a debugger - no writes,
no export, no copy into a profile. Press **`4`**.

```
 1 Valkey   2 S3   3 DynamoDB   4 Vault                       read-only
 Vault: https://vault.example:8200  role 123456789012_reader  lease 59m
+ applications 1 --------+ ap000001  5 ----------+ (masked) ap000001/plat/te...  L3/5 +
| * ap000001             | - plat/               | version 3 of 3  created 2026-01-03  |
| --- all ---            |   - tenant01/         | key      | value                    |
| (top-level list not    |       db              | ---------+---------               |
|  permitted; type an ap |       userName        | password | ********                 |
|  number)               |   + tenant02/         | userName | ********                 |
```

**The login** (Vault's `aws` auth method, `iam` type): kludge signs an
STS `GetCallerIdentity` request with the profile's AWS credentials
(SigV4, the session token included; with `VAULT_IAM_SERVER_ID` that
header is signed too) and posts it to `<VAULT_ADDRESS>/v1/auth/<mount>/login`
as `{role, iam_http_request_method, iam_request_url, iam_request_body,
iam_request_headers}`; Vault replays it to STS. The request never goes
to AWS from kludge. The token is kept **in memory only**, shared by
every terminal on the server for the same profile, address and role,
until a minute before its lease ends; then it is renewed
(`renew-self`) when renewable, else a new login runs. Entering the view
costs two requests: the login and a `LIST` of the top level.

**Left: applications.** `a` asks for an application (an ap number,
`ap000001`); `Enter` lists `<kv>/metadata/<ap>/` and keeps it in the
list for this terminal's session (`d` forgets it). When the policy may
list the top level, its entries follow under `--- all ---`; when it
may not, that line says `(top-level list not permitted; type an ap
number)`. `R` here logs in again and re-lists.

**Middle: the tree** under the application. The platform folder is just
its first level. Folders are listed lazily, one `LIST` each when opened:
`Enter` / `l` expands a folder or opens a secret, `h` collapses (the
folder, or its parent), `/` filters what is loaded, `R` re-lists the
application and every opened folder, `y` copies a path.

**Right: the secret** as a `key | value` table in the read-only viewer,
every value `********`:

| Key | |
| --- | --- |
| `v` | Reveal / mask the value under the cursor |
| `V` | Reveal / mask every value of this secret |
| `yy` | Copy the **real** value of the revealed row under the cursor (the status line says so); a masked row's is refused |
| `Y` | Copy every key and value as JSON - refused while anything is masked |
| `[` / `]` | The previous / next version (`version N of M` above the table; a deleted one says so) |
| `m` | The metadata JSON (versions, custom metadata - no values); `m` again: the values, masked |
| `R` | Read the secret again |
| `h` at column 0 / `Esc` | Back to the tree |

A reveal never outlives the secret: another secret, a version step, the
focus leaving the detail or another view masks every value again, and
nothing revealed is kept anywhere. Motions and `/` search work over what
is shown, so a masked value can't be found by searching.

**Errors** are one line: Vault's `errors` (Vault never echoes
credentials there), the status, the request and the role -
`vault 403 LIST kv2/metadata/: permission denied (role
123456789012_reader)`, `vault login 400 (auth/aws, role ...): missing
header "X-Vault-AWS-IAM-Server-ID"` - so a wrong mount, role or
server-id header is one message away from fixed. No token, no value
is ever in a message, the chat context (paths and key counts only) or
a log.

## Lambda

The account's functions and one function read, **strictly read-only**:
no invoke, no write. Press **`5`**.

```
 1 Valkey   2 S3   3 DynamoDB   4 Vault   5 Lambda                       read-only
+ functions 3 ------------------------------+ orders-api ---+ (masked) env orders-api  L3/5 +
|   nightly-report nodejs20.x  128MB    3s 20| Config        | 3 variables (v reveals a row..|
| * orders-api     python3.12  256MB   30s 20| Environment  3| key         | value           |
|   thumbnailer    image      1024MB  900s 20| Tags  2       | ------------+---------        |
|                                           | Versions  3   | DB_HOST     | ********        |
|                                           | Aliases  1    | DB_PASSWORD | ********        |
|                                           | Policy        | LOG_LEVEL   | ********        |
|                                           | Logs  200     |                               |
```

**Left: the functions** - name, runtime (`image` for a container
image), memory, timeout, last modified - from `ListFunctions` (every
page), or `LAMBDA_FUNCTIONS` when set (a configured name shows
`(configured)` until it is opened). The list is shared by every
terminal on the server for 60 s; `R` lists again. `/` filters by name
or runtime, `y` copies the name, `s` exports the list as JSON.

**Middle: the sections** of the open function. `Enter` / `l` on a
function runs its five reads at once - `GetFunction` (Config,
Environment and Tags), `ListVersionsByFunction`, `ListAliases`,
`GetPolicy` and the logs - and Config shows first; each row fills in as
its read lands: `...` loading, `!` failed, `-` not permitted or absent,
`none` for no resource policy. `j` / `k` show a section in the detail as
the cursor lands on it; `Enter` / `l` / `]` go into it; `R` reads every
section again.

**Right: the detail**, the read-only viewer:

| Section | Shows |
| --- | --- |
| Config | `GetFunction`'s configuration as JSON - runtime, handler, role, memory, timeout, layers, VPC, ... - with every environment value `********` and the code location's presigned query hidden; the meta line `runtime  memory  timeout  modified` |
| Environment | A `key \| value` table, every value `********` (see below) |
| Tags | The tags as a JSON object |
| Versions | Every published version (and `$LATEST`) as JSON, environment values masked |
| Aliases | Every alias: name, version, routing, description |
| Policy | The resource-based policy document; `(no resource-based policy)`; refused: `not permitted: the role needs lambda:GetPolicy on <function>` |
| Logs | The last `[cloud] lambda_log_lines` (200) lines of `/aws/lambda/<name>`, oldest first, each `2026-10-09 12:34:56Z  <message>` |

In **Environment**:

| Key | |
| --- | --- |
| `v` | Reveal / mask the value under the cursor |
| `V` | Reveal / mask every value |
| `yy` | Copy the **real** value of the revealed row under the cursor; a masked row's is refused |
| `Y` | Copy every key and value as JSON - refused while anything is masked |
| `s` | Export the environment as JSON: masked values stay `********` |
| `R` | Read the function again |
| `h` at column 0 / `Esc` | Back to the sections |

A reveal lasts until you leave the section - another section or
function, the focus leaving the detail, another view masks every value
again (the Vault rule). Search and motions work over what is shown, so a
masked value can't be found by searching.

In **Logs**, `/` `?` `n` `N` search the lines, `R` reads them again,
`f` shows them full size and `s` exports a `.log` file. The lines come
from CloudWatch Logs `FilterLogEvents`, which reads forward in time, so
the view takes them from a window that widens - the last 5 minutes, an
hour, a day, a week - until it holds the lines asked for (at most ten
pages a window; past that the meta line says the newest may be
missing). The meta line names the window: `200 lines, last 5m`. A
function that never logged says `no log group /aws/lambda/<name>`; a
refused read says which permission (`logs:FilterLogEvents`) is missing.

`s` on a section exports it as shown: the JSON (environment values
masked), the environment with only the revealed rows real, the log
lines. Errors are one line, `lambda 403 GetPolicy: AccessDeniedException:
<message> (request id <id>)`; a refusal adds `- hint: the role needs
<permission> on <function>`. No environment value is ever in a message,
the chat context (names only) or a log, and nothing is written to disk
except what `s` exports.

## Adapt

One gateway provider, joined across its stores, **read-only**. The
gateway keeps each provider in five DynamoDB stores - the provider
store (`LATEST` = the editable record, numbered versions = immutable
snapshots), the RBAC store, the install history, the runtime registry
(`LIVE` / `STAGING`) and the user store - and serves it from a Valkey
hash `<ns>:<env>:<ProviderName>` whose `metadata` field names the
provider id. None of them is proof the others are current, so the view
shows each on its own and derives the flags from what it read.

Select the provider's hash in the Valkey keys and press **`A`**. The
view opens titled `Adapt: <ProviderName> (<env>)` (the env is the key's
second-to-last segment) and the view row shows ` Adapt ` after
`3 DynamoDB`; `Esc` or `[` on the sections goes back. A key whose hash
has no `metadata.provider_id` (or no hash) leaves you in Valkey with
`A: not an Adapt provider hash (no metadata.provider_id)`. `R` reads the
hash and every store again.

### The tables

Nothing to configure: the view takes the DynamoDB table list
(`DYNAMODB_TABLES` when the profile sets it, else `ListTables`; read
once and shared for a minute) and picks, for each store, the table whose
name ends with:

| Store | Suffix | Read by |
| --- | --- | --- |
| provider store | `-adapt-provider-store` | Query `id = <provider_id>`, newest first (`LATEST` + up to 100 versions) |
| RBAC store | `-adapt-rbac-store` | GetItem `entityId = <provider_id>` |
| install store | `-adapt-provider-install-store` | Query on `provider-id-index`, newest first (50); GetItem `install_id` for each id the registry names |
| runtime registry | `-adapt-runtime-registry` | Query `provider_id = <provider_id>` (LIVE / STAGING) |
| user store | `-adapt-user-store` | GetItem `userId` for each user id met |

When several tables match (two deployments in one account), the
deployment that has the most of the five wins - ties go to the one
whose name has the key's env as a word, then to the alphabetically
first - and the status line names it (`Adapt: 2 deployments match; using
<prefix>-adapt-* ...`). A store with no table reads `no table ending
-adapt-<x>` in its section and the rest still load. For an odd
deployment, `ADAPT_PROVIDER_TABLE`, `ADAPT_RBAC_TABLE`,
`ADAPT_INSTALL_TABLE`, `ADAPT_RUNTIME_TABLE`, `ADAPT_USER_TABLE` (and
`ADAPT_INDEX_INSTALL`) in the profile override the pick. Never a Scan.

### The panes

Sections | the section's items | the item (the read-only viewer: motions,
`/`, `V y`, `f`):

| Section | Items | Detail |
| --- | --- | --- |
| Provider | `LATEST`, `v3`, `v2`, ... (when, by whom) | the record, `mappings` folded (`z a` opens); **`d`** on a numbered version diffs its mappings against `LATEST` (`Esc` back) |
| Access | the RBAC roles (`ADMIN  1 user`, ...) and `BU / acl` | the role's users from the user store (`id  name  department  email`) and groups |
| Installs | `COMPLETED  v30  2h ago  by Given Family (id)`, newest first | `errorMessage` first when there is one, then the record |
| Runtime | `LIVE  v3  install <id>  2h ago`, `STAGING` (or `(none)`) | the registry row and the install record it names |
| People | every user id met, with where (`created`, `updated`, `installed x3`, `ADMIN`, `notify`) | the user record with **`apiKey` masked and the session token replaced by its claims** (name, email, department, employee id, expiry with `EXPIRED`, groups); `not in the user store` when there is none |
| Cache | the hash's fields (`field  size  preview`) | the value: JSON pretty-printed, `README` rendered as markdown |
| Health | the flags | all of them |

A store that fails says so in its own section; the others are unaffected.

### Health

`[warn]`, `[ok]`, or `[?]` when a store it needs is not in:

- `LATEST` newer than LIVE (or no LIVE runtime row);
- the LIVE install not COMPLETED;
- LIVE's version differs from the cache's `metadata.version` (stale);
- no RBAC record, or no ADMIN user;
- disabled, but with a LIVE runtime;
- a runtime `install_id` with no install record;
- an installer or admin whose API key or session has expired.

### Export

`s` (any pane): `provider` writes the joined JSON - the tables used,
every version, RBAC, runtime, installs, the users (masked as on
screen), the hash's field sizes and metadata (never its values), the
flags - or `section`, what the detail shows.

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
is sent. The Valkey view has no writes yet. Exports write local files,
not cloud data, so they don't need `allow_writes`.

### Stored credentials

A login's temporary credentials are written to the store, table
`cloud/creds`, one row per profile (access key id, secret, session
token, region, expiry, when obtained) - the same tradeoff as the AWS
CLI's `~/.aws/cli/cache`: one login serves every terminal and survives
a restart, and the secret sits on disk until it expires. Lookups go
memory, then the store, then the login command; a stored set is used
only while more than five minutes remain.

The memory is the server's, not the terminal's: every terminal attached
to one server shares the logged-in set, the Valkey connections (one per
connection and credentials, plus one for details; dropped after ten idle
minutes) and the bucket / table lists (for a minute; `R` on a list reads
it again). What each terminal picks - its profile, connection, cursors,
filters, forms - stays its own.

- The database file (`~/.kludge/kludge.db`, `$KLUDGE_DB_PATH`) is kept
  mode `0600`; an older looser one is tightened on open.
- The row is bound to the profile's login inputs by a salted, stretched
  hash (PBKDF2-HMAC-SHA256), never the inputs themselves: an edited
  profile's row is removed on the next lookup.
- Static keys are never written (they already live in the profile).
- Expired rows are removed (and the table compacted) when the server or
  a standalone session starts.
- The DB browser shows the table's rows with every value as `********`;
  `kludge db list` still counts them.

```
kludge cloud logout [profile]   # the profile's row (default: the active one)
kludge cloud logout --all       # every profile's
```

removes them and compacts the table (the store overwrites a deleted
row's bytes at delete time, and the compaction hands the freed pages
back). With
a server running it goes through the server, and every terminal drops
the copy it holds in memory; a Cloud tab in front then logs in again.

## Credentials and safety

- Credentials are fetched on a worker, never on the key path; generated
  ones are stored until they expire (above), static ones stay in the
  profile. Nothing else from the cloud is cached to disk.
- Secrets never reach the screen: the status row names the kind and the
  time left, the chat context names views and counts. A Vault value is
  masked until you reveal its row, and masked again when you leave the
  secret; the Vault token and values are never written to disk.
- No AWS SDK: requests are signed with SigV4 in kludge itself (checked
  against the AWS test-suite vectors), Valkey speaks RESP directly.

## Not yet

- An HTTP account login (an endpoint instead of a command): the
  `TokenExchange` trait is there for it.
- Valkey writes, S3 multipart uploads, hash paging (`HSCAN`: a hash is
  read whole).
- Valkey Cluster: replica reads (`READONLY`), sentinel, cross-slot
  multi-key commands, cluster pub/sub.
- Vault: other secret engines than KV v2, other auth methods than AWS
  IAM, a token cached across server restarts (by design: memory only).
- Lambda: invoking a function, any write (configuration, aliases,
  concurrency), live-tailing logs (`R` reads the last lines again),
  layers' and event-source mappings' own views.
- Adapt writes (edits, installs, rollbacks): the gateway's service
  orchestrates them; the view only reads. Artifactory itself (the view
  shows the ZIP path).

## Limits

| What | Limit |
| --- | --- |
| A Valkey page | 1000 keys (`SCAN COUNT 1000`, up to 20 calls a page; a cluster: per primary, empty pages skipped) |
| A Valkey Cluster redirect | 3 per command (`MOVED` / `ASK`); the slot map kept 60 s |
| A Valkey list / set / sorted set in the detail | 200 a page (`m` more); a stream: the last 100 entries; a hash: whole |
| A Valkey value on a table row | 80 characters (`Enter` shows it whole) |
| A DynamoDB query page | the form's `limit` (100), one request (`n` more) |
| `?` value search | `[cloud] value_search_max_keys` keys (2000) |
| `w` watch | the first SCAN page and the open value every `[cloud] valkey_watch_secs` (5 s) |
| An Adapt provider | 100 versions, 50 installs (newest first, one page) |
| A DynamoDB page | 1000 items (up to 20 requests) |
| `G` | stops at 100,000 rows (`G` again goes on) |
| An S3 object in the detail | 1 MB at a time, 16 MB in all (`s` exports the whole) |
| An S3 put | 5 MB, one request |
| A Vault answer | 16 MB; a value on a table row: 80 characters (`yy` copies it whole) |
| The Lambda list | 50 pages of 50 functions (2500); versions / aliases: 20 pages of 50 |
| Lambda log lines | `[cloud] lambda_log_lines` (200), from the narrowest of 5m / 1h / 1d / 7d that holds them, 10 pages a window |
| Search hits in the detail | 10,000 (the count says `10000+`) |
