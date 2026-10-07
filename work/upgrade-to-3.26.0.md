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
It is not lost. You will only copy *one* file out of it later.

## 2. Get the new version

    git fetch origin --tags
    git checkout -b work v3.26.0

You are now on a branch called `work`, sitting on the home release that
already contains your cloud fixes and the OAuth engine.

## 3. Put your preset table in (the one file)

The old table is inside your stash. Look at it to copy the values:

    git show "stash@{0}:crates/kludge-oauth/src/lib.rs" | less

(If the file was somewhere else in your version, find it with
`git show "stash@{0}" --stat | grep -i oauth`.)

Now open the new table:

    crates/kludge-oauth/src/presets.rs

Keep the file header. Replace the two example entries with your seven.
One entry looks like this - copy the shape, fill the words:

    Preset {
        name: "Saifr",
        key_prefix: "SAIFR",                 // profile keys become SAIFR_OAUTH_*
        grant: Grant::ClientCredentials,     // Azure is Grant::Password
        default_url: None,                   // or Some("https://.../token")
        default_host: Some("auth.example.internal"),
        default_token_path: Some("/oauth2/token"),
        default_scope: Some("api.read"),     // or None
        payload: Payload::Form,              // or Payload::Json
        extra_fields: &[],                   // Xtrac: &[("username", Field::Profile("XTRAC_OAUTH_USERNAME"))]
        fallback_ttl_secs: 3600,
    },

Save the file.

## 4. Check it

    cargo test -p kludge-oauth

Green = your table is good. Red = the message names the entry and the
rule it broke; fix and run again.

## 5. Install

    ./scripts/install.sh --upgrade
    kludge --version        # says 3.26.0

## 6. Keep your table as a commit (not a stash)

    git add crates/kludge-oauth/src/presets.rs
    git commit -m "work: oauth preset table"

From now on, when a new home version comes out:

    git fetch origin --tags
    git rebase v3.XX.0

That is the whole upgrade. Your one commit rides on top.

## 7. Try it

- Settings -> your profile -> `R` -> add the `<PREFIX>_OAUTH_*` keys for
  one preset -> `:w`.
- HTTP -> a request -> Auth -> OAuth 2.0 -> `Preset token` -> `Space`
  until it shows your preset -> `f`. Status should say the token was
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
- anything in `presets.rs` that didn't fit the `Preset` shape

## If something goes wrong

Nothing is lost: your old tree is `stash@{0}`. To go back exactly to
where you were:

    git checkout -        # back to your old branch
    git stash pop
