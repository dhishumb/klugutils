# Tomorrow at work: moving to v3.26.0 (the short version)

Read top to bottom. Every step is one thing. Don't skip the "save your
stuff" step.

## 1. Save what you have

In the work kludge clone:

    git status
    git stash push -u -m "work-3.25.5-before-3.26"
    git stash list

You should see your new stash at the top. Everything you did at work
(the old oauth crate, the presets, the cloud fixes) is now in that stash.
It is not lost. You will only read the preset values out of it later.

## 2. Get the new version

    git fetch origin --tags
    git checkout -b work v3.26.0

You are now on a branch called `work`, sitting on the home release that
already contains your cloud fixes and the OAuth engine.

## 3. Put your presets in the profile (no file to edit)

Newer home versions have **no preset table** in the code: a preset is
just a key prefix in the HTTP profile, and every value lives in the DB.
So use the newest home tag in step 2 (the one whose CHANGELOG says "the
`presets.rs` overlay is gone"), not v3.26.0, and there is nothing to
copy into the source.

The old table is inside your stash. Look at it to read the values:

    git show "stash@{0}:crates/kludge-oauth/src/lib.rs" | less

(If the file was somewhere else in your version, find it with
`git show "stash@{0}" --stat | grep -i oauth`.)

Write one block of `KEY=value` lines per preset into a file, say
`~/presets.env`. Each old `Preset { .. }` field becomes a key:

| old field | key | leave it out when |
| --- | --- | --- |
| `key_prefix: "SAIFR"` | the prefix itself: `SAIFR_OAUTH_...` | - |
| `name: "Saifr"` | `SAIFR_OAUTH_NAME=Saifr` | the name is the prefix title-cased (`SAIFR` -> `Saifr`, `B2B` / `DX` / `ESG` / `JWT` stay) |
| (display order) | `SAIFR_OAUTH_ORDER=5` | you don't mind alphabetical |
| `grant: Grant::Password` | `SAIFR_OAUTH_GRANT=password` | USERNAME and PASSWORD are both set (implies it) or it is client credentials |
| `default_url: Some("...")` | `SAIFR_OAUTH_URL=...` | - |
| `default_host: Some("...")` | `SAIFR_OAUTH_HOST=...` (`https://...` is fine as is) | - |
| `default_token_path: Some("...")` | `SAIFR_OAUTH_TOKEN_PATH=...` | it is `/oauth2/token` |
| `default_scope: Some("...")` | `SAIFR_OAUTH_SCOPE=...` | - |
| `payload: Payload::Json` | `SAIFR_OAUTH_PAYLOAD=json` | form |
| `extra_fields: &[("aud", Field::Const("x"))]` | `SAIFR_OAUTH_EXTRA=aud=x` (several: `a=1,b=2`; a comma in a value: `\,`) | - |
| `extra_fields: &[("username", Field::Profile("XTRAC_OAUTH_USERNAME"))]` | `XTRAC_OAUTH_EXTRA=username={{XTRAC_OAUTH_USERNAME}}` | - |
| `("audience", Field::Profile("AUDIENCE"))` | `SAIFR_OAUTH_AUDIENCE=...` | - |
| `fallback_ttl_secs: 900` | `SAIFR_OAUTH_TTL_SECS=900` | it is 3600 |

plus the keys you already had in the profile (`_CLIENT_ID`,
`_CLIENT_SECRET`, `_USERNAME`, `_PASSWORD`). `docs/guides/http.md`
("Token presets") has a full seven-preset example block.

Then load the file into the `shared` profile's `[http]` part:

    kludge profile import shared ~/presets.env --http

(or open Settings / the HTTP tab's Profiles view -> `shared` -> put the
cursor in `[http]` -> `p` pastes the copied block -> `w`). Existing keys
are overwritten; delete `~/presets.env` afterwards - it has secrets.

## 4. Check it

HTTP -> a request -> Auth -> OAuth 2.0: the `Preset token` row lists
all seven on one line. Move onto each with `Right`; a preset missing a
key says which in the status line (`preset Azure: set
AZURE_OAUTH_CLIENT_ID in the HTTP profile`).

## 5. Install

    ./scripts/install.sh --upgrade
    kludge --version

## 6. Nothing to keep in git

There is no work commit any more: your presets are rows in the DB, so a
new home version is just

    git fetch origin --tags
    git checkout vX.Y.Z

and the presets come along. Drop the old `work: oauth preset table`
commit if you made one.

## 7. Try it

- Settings -> your profile -> `R` -> add the `<PREFIX>_OAUTH_*` keys for
  one preset -> `:w`.
- HTTP -> a request -> Auth -> OAuth 2.0 -> `Preset token` -> `Right`
  until your preset is in brackets -> `f`. Status should say the token was
  fetched; the Headers tab shows `Authorization  Bearer ********`.
- Cloud: in the profile set `S3_BUCKETS=bucket-one,bucket-two` (and
  `DYNAMODB_TABLES=...`) if your role can't list; set `CLOUD_LOGIN_URL`
  to the Ping start URL. Then:

      kludge cloud check <profile>

- Valkey IAM connection: `e` on it -> fill `cache name`.

## 8. Send home

Copy these lines (they never contain secrets) into tomorrow's message:

- the `credentials:` line from `kludge cloud check <profile>`
- any `Ping ...` / `unexpected Ping page ...` error text
- any preset error (`set X_OAUTH_... in the HTTP profile`, HTTP status)
- any old preset field that didn't fit a key in the step 3 table

## If something goes wrong

Nothing is lost: your old tree is `stash@{0}`. To go back exactly to
where you were:

    git checkout -        # back to your old branch
    git stash pop
