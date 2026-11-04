//! The quick-access cloud reads (`docs/plans/cli-quick-access.md`
//! section 8; `kl cloud s3 ls` is the subcommand, `kl cloud` alone the
//! tab): `login [--vault]`, `s3 ls` / `s3 get`, `ddb ls` / `ddb scan` /
//! `ddb get`, `valkey keys` / `valkey get`, `vault ls`. `login` resolves
//! the credentials and nothing else (no AWS call); its `--vault` Vault
//! login keeps the token in this process only. They follow the `cli_out` contract
//! (data on stdout, messages on stderr, `--json`, exit 0 / 1 / 2,
//! `--profile` / `--env`, default the `[profiles] active` one).
//!
//! Each is [`exec`] over a [`CloudCli`]: the store opened directly (no
//! server needed), a `CloudHub` of the CLI's own (its clients; mocks in
//! the tests), the profile's credentials resolved as `kludge cloud check`
//! resolves them (`auth::source_in`, the hub's `CredCache` over the
//! `cloud/creds` store - a valid stored set is used, a fresh login's set
//! stored: the only write). The calls are the Cloud tab's traits
//! (`ObjectStore`, `TableStore`, `KvBrowser`, `VaultHub::list`) and only
//! their reads: no verb calls `put` / `delete` / `put_item` /
//! `delete_item`, whatever `[cloud] allow_writes` says.
//!
//! The Valkey verbs take `--conn <name | aws:<name> | profile | url>`,
//! resolved by the providers reader's resolver
//! (`valkey_reader::valkey_access`); without it `[http.providers]
//! valkey`, then `profile`. A URL's password is masked in every message.
//! **`vault ls` prints paths, never values**: only `LIST` is called.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine;
use kludge_storage::KvStore;
use kludge_tab_cloud::auth::{self, CloudEnv};
use kludge_tab_cloud::aws::Access;
use kludge_tab_cloud::hub::CloudHub;
use kludge_tab_cloud::valkey::{self, Shape};
use kludge_tab_cloud::{dynamo, scoped, vault};
use serde_json::{Value, json};

use crate::cli_out::{Args, Out, Usage, json_text, table};
use crate::valkey_reader;

/// The verbs (`<service> <verb>`, and `login` alone) and their usage
/// lines.
pub(crate) const VERBS: &[(&str, &str)] = &[
    (
        "login",
        "kludge cloud login [profile] [--vault] [--profile p] [--json]\n\
         Resolve the profile's AWS credentials only (default: the [profiles]\n\
         active profile), as cloud check does: a stored set while it is valid,\n\
         else the login (CLOUD_LOGIN_CMD / the Ping login) runs and its set is\n\
         stored. No AWS call, no probe. Prints the source and the time left,\n\
         never a value. --vault also logs in to Vault (AWS IAM auth, when\n\
         VAULT_ADDRESS is set) and prints the lease; that token is never\n\
         printed or stored. Exit 1 when a login fails.",
    ),
    (
        "s3 ls",
        "kludge cloud s3 ls [bucket[/prefix]] [--all] [--profile p] [--json]\n\
         The buckets (the profile's S3_BUCKETS, else AWS_S3_BUCKET_PREFIXES,\n\
         when set - never listed then), or one page of a bucket's keys under\n\
         the prefix, grouped at `/`: size, modified, key (PRE for a prefix);\n\
         --all follows every continuation token.",
    ),
    (
        "s3 get",
        "kludge cloud s3 get <bucket/key> [-o file] [--profile p] [--json]\n\
         The object's bytes to stdout, or to the file with -o; --json prints\n\
         its size, type and body (text, or body_base64 when not UTF-8).",
    ),
    (
        "ddb ls",
        "kludge cloud ddb ls [--profile p] [--json]\n\
         The DynamoDB tables (the profile's DYNAMODB_TABLES, else\n\
         AWS_DYNAMODB_TABLES, when set - never listed then).",
    ),
    (
        "ddb scan",
        "kludge cloud ddb scan <table> [-n 50] [--raw] [--profile p] [--json]\n\
         The first n items, one JSON line each (plain values; --raw keeps\n\
         DynamoDB JSON).",
    ),
    (
        "ddb get",
        "kludge cloud ddb get <table> '<key json>' [--raw] [--profile p] [--json]\n\
         One item by its key: {\"pk\": \"user#1\", \"sk\": \"profile\"} (a string\n\
         is S, a number N) or DynamoDB JSON ({\"pk\": {\"S\": \"user#1\"}}).\n\
         Exit 1 when there is no such item.",
    ),
    (
        "valkey keys",
        "kludge cloud valkey keys [pattern] [-n 200] [--conn <c>] [--profile p] [--json]\n\
         The keys matching the pattern (SCAN MATCH, default *), sorted, at most\n\
         n. --conn: a stored connection's name, aws:<cache>, profile, or a\n\
         redis[s]:// URL; default [http.providers] valkey, else profile.",
    ),
    (
        "valkey get",
        "kludge cloud valkey get <key> [--conn <c>] [--profile p] [--json]\n\
         The value by its type: a string as stored, a hash's fields, a list's,\n\
         set's or zset's first 200 elements, a stream's newest 100 entries.\n\
         Exit 1 when there is no such key.",
    ),
    (
        "vault ls",
        "kludge cloud vault ls [path] [--profile p] [--json]\n\
         The secret paths under the path (the top level when none), folders\n\
         ending in /. Never a value: Vault is read-only, with no export.",
    ),
];

/// Every quick-access verb's usage, for `kludge cloud --help`.
pub(crate) fn help_lines() -> impl Iterator<Item = &'static str> {
    VERBS.iter().map(|(_, u)| *u)
}

/// `<service> <verb>` is a quick-access verb.
pub(crate) fn is_verb(service: &str, verb: &str) -> bool {
    VERBS.iter().any(|(v, _)| *v == format!("{service} {verb}"))
}

/// Verb `name`'s (`s3 ls`) usage lines.
pub(crate) fn usage_of(name: &str) -> &'static str {
    VERBS
        .iter()
        .find(|(v, _)| *v == name)
        .map_or("", |(_, u)| u)
}

/// A usage error of `name` (exit 2, its help on stderr; an unknown verb
/// gets every verb of its service).
fn usage(name: &str, u: Usage) -> Out {
    let help = match usage_of(name) {
        "" => {
            let service = name.split(' ').next().unwrap_or("");
            VERBS
                .iter()
                .filter(|(v, _)| v.split(' ').next() == Some(service))
                .map(|(_, u)| *u)
                .collect::<Vec<_>>()
                .join("\n")
        }
        u => u.to_string(),
    };
    Out::usage_error(&help, format_args!("cloud {}: {u}", name.trim()))
}

/// A parsed verb.
#[derive(Debug, Clone, PartialEq)]
enum Verb {
    /// `login [--vault]`: the credentials only (and a Vault login).
    Login {
        vault: bool,
    },
    S3Ls {
        bucket: String,
        prefix: String,
        all: bool,
    },
    S3Get {
        bucket: String,
        key: String,
        to: Option<PathBuf>,
    },
    DdbLs,
    DdbScan {
        table: String,
        n: usize,
        raw: bool,
    },
    DdbGet {
        table: String,
        key: Value,
        raw: bool,
    },
    ValkeyKeys {
        pattern: String,
        n: usize,
        conn: Option<String>,
    },
    ValkeyGet {
        key: String,
        conn: Option<String>,
    },
    VaultLs {
        path: String,
    },
}

/// A verb with the options every verb reads.
#[derive(Debug, Clone, PartialEq)]
struct Cmd {
    /// `s3 ls`, ...
    name: String,
    verb: Verb,
    json: bool,
    profile: Option<String>,
}

/// `bucket[/prefix]` (an `s3://` dropped).
fn split_s3(arg: &str) -> (String, String) {
    let a = arg.trim().trim_start_matches("s3://");
    match a.split_once('/') {
        Some((b, p)) => (b.to_string(), p.to_string()),
        None => (a.to_string(), String::new()),
    }
}

/// The DynamoDB attribute-value type names.
const AV_TYPES: &[&str] = &["S", "N", "B", "BOOL", "NULL", "SS", "NS", "BS", "L", "M"];

/// A key typed as JSON, as DynamoDB JSON: a value that already is one
/// (`{"S": ..}`) is kept, a string is `S`, a number `N`, a bool `BOOL`.
fn key_av(text: &str) -> Result<Value, Usage> {
    let v: Value = serde_json::from_str(text)
        .map_err(|e| Usage(format!("the key is not JSON ({e}): {text}")))?;
    let Value::Object(o) = v else {
        return Err(Usage("the key is a JSON object: {\"pk\": \"...\"}".into()));
    };
    if o.is_empty() {
        return Err(Usage("the key names no attribute".into()));
    }
    let mut out = serde_json::Map::new();
    for (k, v) in o {
        let av = match v {
            Value::String(s) => json!({ "S": s }),
            Value::Number(n) => json!({ "N": n.to_string() }),
            Value::Bool(b) => json!({ "BOOL": b }),
            Value::Object(t)
                if t.len() == 1 && t.keys().all(|k| AV_TYPES.contains(&k.as_str())) =>
            {
                Value::Object(t)
            }
            other => {
                return Err(Usage(format!(
                    "key attribute `{k}`: a string, a number or DynamoDB JSON, not {other}"
                )));
            }
        };
        out.insert(k, av);
    }
    Ok(Value::Object(out))
}

/// `kludge cloud <service> <verb> <args>` parsed (pure).
fn parse_verb(service: &str, verb: &str, args: &[String]) -> Result<Cmd, Usage> {
    let name = format!("{service} {verb}");
    let mut a = Args::new(args);
    let common = a.common()?;
    let verb = match name.as_str() {
        "s3 ls" => {
            let all = a.flag(&["--all"]);
            let (bucket, prefix) = a
                .positionals(0, 1)?
                .pop()
                .map(|t| split_s3(&t))
                .unwrap_or_default();
            Verb::S3Ls {
                bucket,
                prefix,
                all,
            }
        }
        "s3 get" => {
            let to = a.value(&["-o", "--output"])?.map(PathBuf::from);
            let (bucket, key) = split_s3(&a.positionals(1, 1)?.remove(0));
            if bucket.is_empty() || key.is_empty() {
                return Err(Usage("want <bucket/key>".into()));
            }
            Verb::S3Get { bucket, key, to }
        }
        "ddb ls" => {
            a.positionals(0, 0)?;
            Verb::DdbLs
        }
        "ddb scan" => {
            let n = a.number(&["-n", "--limit"], 50)?;
            let raw = a.flag(&["--raw"]);
            Verb::DdbScan {
                table: a.positionals(1, 1)?.remove(0),
                n,
                raw,
            }
        }
        "ddb get" => {
            let raw = a.flag(&["--raw"]);
            let mut pos = a.positionals(2, 2)?;
            let key = key_av(&pos.remove(1))?;
            Verb::DdbGet {
                table: pos.remove(0),
                key,
                raw,
            }
        }
        "valkey keys" => {
            let n = a.number(&["-n", "--limit"], 200)?;
            let conn = a.value(&["--conn"])?;
            let pattern = a.positionals(0, 1)?.pop().unwrap_or_else(|| "*".into());
            Verb::ValkeyKeys { pattern, n, conn }
        }
        "valkey get" => {
            let conn = a.value(&["--conn"])?;
            Verb::ValkeyGet {
                key: a.positionals(1, 1)?.remove(0),
                conn,
            }
        }
        "vault ls" => Verb::VaultLs {
            path: a.positionals(0, 1)?.pop().unwrap_or_default(),
        },
        _ => return Err(Usage(format!("unknown verb `{name}`"))),
    };
    Ok(Cmd {
        name,
        verb,
        json: common.json,
        profile: common.profile,
    })
}

/// `kludge cloud login [profile] [--vault] [--profile p] [--json]` parsed
/// (pure): the profile positional or `--profile` / `--env` (both only
/// when they agree).
fn parse_login(args: &[String]) -> Result<Cmd, Usage> {
    let mut a = Args::new(args);
    let common = a.common()?;
    let vault = a.flag(&["--vault"]);
    let positional = a.positionals(0, 1)?.pop();
    let profile = match (positional, common.profile) {
        (Some(p), Some(f)) if !p.eq_ignore_ascii_case(&f) => {
            return Err(Usage(format!(
                "two profiles (`{p}` and --profile `{f}`): give one"
            )));
        }
        (p, f) => p.or(f),
    };
    Ok(Cmd {
        name: "login".into(),
        verb: Verb::Login { vault },
        json: common.json,
        profile,
    })
}

/// What a verb runs against: the store, the runtime, the Cloud hub (its
/// clients and credential cache), this process's cwd and the config parts
/// it reads.
pub(crate) struct CloudCli {
    pub kv: Arc<dyn KvStore>,
    pub rt: tokio::runtime::Handle,
    pub hub: Arc<CloudHub>,
    pub cwd: PathBuf,
    /// `[profiles] active`: the profile when `--profile` is not given.
    pub default_profile: String,
    /// `[http.providers] valkey`: the Valkey verbs' default connection.
    pub providers_valkey: String,
    /// stdout is a terminal: a binary object is refused there.
    pub tty: bool,
    /// How long `CLOUD_LOGIN_CMD` may run (`auth::command::LOGIN_TIMEOUT`;
    /// the tests' is short).
    pub login_timeout: std::time::Duration,
}

impl CloudCli {
    /// The store opened here (no server needed), its config, and a Cloud
    /// hub of this process's own.
    fn open(rt: tokio::runtime::Handle) -> color_eyre::Result<Self> {
        let cli = crate::config_cmd::open_store()?;
        Ok(Self::over(
            cli.kv.clone(),
            &crate::config_hub::Overrides::from_env(),
            rt,
            CloudHub::new(cli.kv),
            std::env::current_dir()?,
            crate::cli_out::stdout_is_tty(),
        ))
    }

    /// Over the store `kv` (its config documents read with `ov`) and the
    /// clients of `hub`.
    fn over(
        kv: Arc<dyn KvStore>,
        ov: &crate::config_hub::Overrides,
        rt: tokio::runtime::Handle,
        hub: Arc<CloudHub>,
        cwd: PathBuf,
        tty: bool,
    ) -> Self {
        let snap =
            crate::config_hub::load_snapshot(&kludge_storage::ConfigStore::new(kv.clone()), ov);
        Self {
            kv,
            rt,
            hub,
            cwd,
            default_profile: snap.config.profiles.starting_profile(),
            providers_valkey: snap.config.http.providers.valkey.clone(),
            tty,
            login_timeout: auth::command::LOGIN_TIMEOUT,
        }
    }

    fn profile(&self, cmd: &Cmd) -> String {
        cmd.profile
            .as_deref()
            .map(str::to_ascii_lowercase)
            .unwrap_or_else(|| self.default_profile.clone())
    }

    /// Profile `name`'s env with AWS credentials (as `kludge cloud check`
    /// resolves them).
    fn aws_access(&self, name: &str) -> Result<Access, String> {
        let env = self.env_of(name)?;
        let creds = self.creds_for(name, &env)?;
        Ok(Access {
            env,
            creds: Some(creds),
        })
    }

    /// `env`'s credentials through the hub's `CredCache` over the
    /// `cloud/creds` store (`kludge cloud check`'s resolution): a valid
    /// stored set, else the source runs (the login command in this
    /// process's cwd, within `login_timeout`) and its set is stored.
    fn creds_for(&self, name: &str, env: &CloudEnv) -> Result<auth::Creds, String> {
        let Some(src) = auth::source_timed(env, &self.cwd, self.login_timeout) else {
            return Err(format!(
                "profile {name} has no AWS credentials: {}",
                auth::not_configured_reason(env)
            ));
        };
        self.rt
            .block_on(self.hub.creds().get(env, &*src))
            .map_err(|e| e.to_string())
    }

    fn env_of(&self, name: &str) -> Result<CloudEnv, String> {
        valkey_reader::profile_env(&self.kv, name)?
            .ok_or_else(|| format!("no profile `{name}` (see kludge profile list)"))
    }
}

/// A verb's answer: what it prints, and an object's bytes for stdout (`s3
/// get` with neither `-o` nor `--json`).
pub(crate) struct Reply {
    pub out: Out,
    pub raw: Option<Vec<u8>>,
}

impl From<Out> for Reply {
    fn from(out: Out) -> Self {
        Self { out, raw: None }
    }
}

impl Reply {
    /// Print it (the notes, then the data or the bytes) and return the
    /// exit code.
    fn emit(self) -> i32 {
        let code = self.out.emit();
        if let Some(bytes) = self.raw {
            use std::io::Write;
            let mut out = std::io::stdout().lock();
            let _ = out.write_all(&bytes);
            let _ = out.flush();
        }
        code
    }
}

/// Run `kludge cloud <service> <verb> <args>` (a usage error answers
/// before the store opens).
pub(crate) fn run(
    rt: tokio::runtime::Handle,
    service: &str,
    args: &[String],
) -> color_eyre::Result<()> {
    let verb = args.first().map(String::as_str).unwrap_or("");
    let cmd = match parse_verb(service, verb, args.get(1..).unwrap_or(&[])) {
        Ok(c) => c,
        Err(u) => {
            return crate::cli_out::exit(usage(&format!("{service} {verb}"), u).emit());
        }
    };
    let env = CloudCli::open(rt)?;
    crate::cli_out::exit(exec(&env, cmd).emit())
}

/// Run `kludge cloud login <args>` (a usage error answers before the
/// store opens).
pub(crate) fn run_login(rt: tokio::runtime::Handle, args: &[String]) -> color_eyre::Result<()> {
    let cmd = match parse_login(args) {
        Ok(c) => c,
        Err(u) => return crate::cli_out::exit(usage("login", u).emit()),
    };
    let env = CloudCli::open(rt)?;
    crate::cli_out::exit(exec(&env, cmd).emit())
}

/// `kludge cloud <service> <verb> <args>` (or `login <args>`) over `env`
/// (the tests').
#[cfg(test)]
pub(crate) fn run_reply(env: &CloudCli, args: &[String]) -> Reply {
    if args.first().map(String::as_str) == Some("login") {
        return match parse_login(&args[1..]) {
            Ok(cmd) => exec(env, cmd),
            Err(u) => usage("login", u).into(),
        };
    }
    let (service, verb) = (
        args.first().map(String::as_str).unwrap_or(""),
        args.get(1).map(String::as_str).unwrap_or(""),
    );
    match parse_verb(service, verb, args.get(2..).unwrap_or(&[])) {
        Ok(cmd) => exec(env, cmd),
        Err(u) => usage(&format!("{service} {verb}"), u).into(),
    }
}

/// [`run_reply`]'s printing half (`cli_out::tests`' table).
#[cfg(test)]
pub(crate) fn run_verb(env: &CloudCli, args: &[String]) -> Out {
    run_reply(env, args).out
}

/// Run a parsed verb.
fn exec(env: &CloudCli, cmd: Cmd) -> Reply {
    let name = cmd.name.clone();
    let fail = |e: String| Out::failure(format!("cloud {name}: {e}"));
    let profile = env.profile(&cmd);
    let json = cmd.json;
    let aws = || env.aws_access(&profile);
    match cmd.verb {
        Verb::Login { vault } => login(env, &profile, vault, json).into(),
        Verb::S3Ls {
            bucket,
            prefix,
            all,
        } => match aws().and_then(|a| s3_ls(env, &a, &bucket, &prefix, all, json)) {
            Ok(out) => out.into(),
            Err(e) => fail(e).into(),
        },
        Verb::S3Get { bucket, key, to } => match aws() {
            Err(e) => fail(e).into(),
            Ok(a) => s3_get(env, &a, &bucket, &key, to.as_deref(), json)
                .unwrap_or_else(|e| fail(e).into()),
        },
        Verb::DdbLs => {
            let r = aws().and_then(|a| {
                let named = scoped::named_tables(&a.env).map(|n| n.key);
                env.rt
                    .block_on(scoped::list_tables(&env.hub.backends(), &a))
                    .map(|(page, _)| (page, named))
            });
            match r {
                Err(e) => fail(e).into(),
                Ok((page, named)) => {
                    let text: String = page.names.iter().map(|n| format!("{n}\n")).collect();
                    let mut out = Out::data(json, json!(page.names), text);
                    if let Some(key) = named {
                        out = out.note(format!("cloud ddb ls: the tables named in {key}"));
                    }
                    out.into()
                }
            }
        }
        Verb::DdbScan { table, n, raw } => match aws().and_then(|a| ddb_scan(env, &a, &table, n)) {
            Err(e) => fail(e).into(),
            Ok((items, more)) => {
                let shown: Vec<Value> = items.iter().map(|i| item_shown(i, raw)).collect();
                let text: String = shown
                    .iter()
                    .map(|v| format!("{}\n", serde_json::to_string(v).unwrap_or_default()))
                    .collect();
                let count = shown.len();
                let mut out = Out::data(json, Value::Array(shown), text);
                if count == 0 {
                    out = out.note(format!("cloud ddb scan: no items in {table}"));
                } else if more {
                    out = out.note(format!(
                        "cloud ddb scan: the first {count} items of {table} (-n raises it)"
                    ));
                }
                out.into()
            }
        },
        Verb::DdbGet { table, key, raw } => {
            let r = aws().and_then(|a| {
                env.rt
                    .block_on(env.hub.backends().ddb.get_item(&a, &table, &key))
                    .map_err(|e| scoped::hint(e, "dynamodb:GetItem", &table))
            });
            match r {
                Err(e) => fail(e).into(),
                Ok(None) => fail(format!("no item in {table} with the key {key}")).into(),
                Ok(Some(item)) => {
                    let v = item_shown(&item, raw);
                    Out::data(json, v.clone(), json_text(&v)).into()
                }
            }
        }
        Verb::ValkeyKeys { pattern, n, conn } => {
            let conn = conn.unwrap_or_else(|| valkey_reader::default_conn(&env.providers_valkey));
            let label = valkey_reader::shown(&conn);
            match valkey_keys(env, &profile, &conn, &pattern, n) {
                Err(e) => fail(format!("valkey {label}: {e}")).into(),
                Ok((keys, more, note)) => {
                    let text: String = keys.iter().map(|k| format!("{k}\n")).collect();
                    let count = keys.len();
                    let mut out = Out::data(json, json!(keys), text);
                    // A cluster whose topology is not readable: one node.
                    if let Some(n) = note {
                        out = out.note(n);
                    }
                    if more {
                        out = out.note(format!(
                            "cloud valkey keys: the first {count} keys on {label} (-n raises it)"
                        ));
                    } else if count == 0 {
                        out = out.note(format!(
                            "cloud valkey keys: no key matches {pattern} on {label}"
                        ));
                    }
                    out.into()
                }
            }
        }
        Verb::ValkeyGet { key, conn } => {
            let conn = conn.unwrap_or_else(|| valkey_reader::default_conn(&env.providers_valkey));
            let label = valkey_reader::shown(&conn);
            let r = env.rt.block_on(async {
                let a = valkey_reader::valkey_access(
                    &env.hub,
                    env.kv.clone(),
                    profile.clone(),
                    conn.clone(),
                    &env.cwd,
                )
                .await?;
                valkey::inspect_typed(&*env.hub.backends().kv, &a, &key).await
            });
            match r {
                Err(e) => fail(format!("valkey {label}: {e}")).into(),
                Ok(t) if t.kind == "none" => fail(format!("no key `{key}` on {label}")).into(),
                Ok(t) => valkey_value(&t, &label, json).into(),
            }
        }
        Verb::VaultLs { path } => {
            let path = vault_dir(&path);
            match aws().and_then(|a| vault_ls(env, &a, &path)) {
                Err(e) => fail(e).into(),
                Ok(names) => {
                    let paths: Vec<String> = names.iter().map(|n| format!("{path}{n}")).collect();
                    let text: String = paths.iter().map(|p| format!("{p}\n")).collect();
                    let empty = paths.is_empty();
                    let out = Out::data(json, json!(paths), text);
                    if empty {
                        out.note(format!("cloud vault ls: nothing under `{path}`"))
                    } else {
                        out
                    }
                    .into()
                }
            }
        }
    }
}

/// `login`: the profile's credentials only - `cloud check`'s resolution
/// ([`CloudCli::creds_for`]: a valid stored set, else the login, stored),
/// no AWS call - and with `vault` Vault's AWS IAM login, whose token is
/// dropped when this returns. Prints the source and the expiry, never a
/// value.
fn login(env: &CloudCli, profile: &str, vault: bool, json: bool) -> Out {
    let fail = |e: String| Out::failure(format!("cloud login: {e}"));
    let cenv = match env.env_of(profile) {
        Ok(e) => e,
        Err(e) => return fail(e),
    };
    let creds = match env.creds_for(profile, &cenv) {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    let info = creds.info();
    let source = match (info.kind, info.stored) {
        (auth::CredKind::Static, _) => "static",
        (auth::CredKind::Token, true) => "stored",
        (auth::CredKind::Token, false) => "login",
    };
    let expires_at = info
        .expires_at
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    let mut text = match (info.kind, info.left(env.hub.creds().now())) {
        (auth::CredKind::Static, _) => "logged in: static keys\n".to_string(),
        (_, Some(left)) => format!("logged in: {source}, {left}\n"),
        (_, None) => format!("logged in: {source}\n"),
    };
    let mut value = json!({ "profile": profile, "source": source, "expires_at": expires_at });
    let mut vault_failed = None;
    if vault {
        match vault_login(env, cenv, creds) {
            Ok(lease) => {
                text.push_str(&format!("vault: ok, lease {lease}s\n"));
                value["vault"] = json!({ "ok": true, "lease_secs": lease });
            }
            Err(e) => {
                value["vault"] = json!({ "ok": false, "lease_secs": 0 });
                vault_failed = Some(format!("cloud login: vault: {e}"));
            }
        }
    }
    let out = Out::data(json, value, text);
    match vault_failed {
        Some(why) => Out {
            failed: true,
            ..out.note(why)
        },
        None => out,
    }
}

/// Vault's AWS IAM login with `creds` (always a new one); the lease in
/// seconds. The token never leaves this function.
fn vault_login(env: &CloudCli, cenv: CloudEnv, creds: auth::Creds) -> Result<u64, String> {
    let cfg = match vault::VaultConfig::from_env(&cenv) {
        None => return Err(format!("profile {} sets no VAULT_ADDRESS", cenv.profile)),
        Some(c) => c?,
    };
    let a = Access {
        env: cenv,
        creds: Some(creds),
    };
    let tok = env
        .rt
        .block_on(env.hub.vault().token(&cfg, &a, true))
        .map_err(|e| e.text)?;
    Ok(tok.lease.as_secs())
}

/// `s3 ls`: the buckets, or the keys under `bucket/prefix`.
fn s3_ls(
    env: &CloudCli,
    a: &Access,
    bucket: &str,
    prefix: &str,
    all: bool,
    json: bool,
) -> Result<Out, String> {
    let b = env.hub.backends();
    if bucket.is_empty() {
        let (buckets, configured) = env.rt.block_on(scoped::list_buckets(&b, a))?;
        let rows: Vec<Vec<String>> = buckets
            .iter()
            .map(|x| vec![x.name.clone(), x.created.clone()])
            .collect();
        let value: Vec<Value> = buckets
            .iter()
            .map(|x| json!({ "name": x.name, "created": x.created }))
            .collect();
        let out = Out::data(json, Value::Array(value), table(&rows));
        return Ok(if configured {
            let key = scoped::named_buckets(&a.env)
                .and_then(Result::ok)
                .map_or("the profile", |n| n.key);
            out.note(format!("cloud s3 ls: the buckets named in {key}"))
        } else {
            out
        });
    }
    let (mut rows, mut value) = (Vec::new(), Vec::new());
    let mut token: Option<String> = None;
    let more = loop {
        let page = env
            .rt
            .block_on(b.s3.list(a, bucket, prefix, Some("/"), token.as_deref()))
            .map_err(|e| scoped::hint(e, "s3:ListBucket", bucket))?;
        for p in &page.prefixes {
            rows.push(vec!["PRE".into(), String::new(), p.clone()]);
            value.push(json!({ "type": "prefix", "key": p }));
        }
        for o in &page.objects {
            rows.push(vec![o.size.to_string(), o.modified.clone(), o.key.clone()]);
            value.push(json!({
                "type": "object", "key": o.key, "size": o.size,
                "modified": o.modified, "etag": o.etag,
            }));
        }
        match page.next {
            Some(t) if all => token = Some(t),
            next => break next.is_some(),
        }
    };
    let empty = rows.is_empty();
    let mut out = Out::data(json, Value::Array(value), table(&rows));
    if more {
        out = out.note(format!(
            "cloud s3 ls: one page of s3://{bucket}/{prefix} (--all lists every page)"
        ));
    } else if empty {
        out = out.note(format!("cloud s3 ls: nothing under s3://{bucket}/{prefix}"));
    }
    Ok(out)
}

/// `s3 get`: `HEAD`, then the whole object in one ranged `GET`.
fn s3_get(
    env: &CloudCli,
    a: &Access,
    bucket: &str,
    key: &str,
    to: Option<&Path>,
    json: bool,
) -> Result<Reply, String> {
    let b = env.hub.backends();
    let what = format!("s3://{bucket}/{key}");
    let hinted = |e: String| scoped::hint(e, "s3:GetObject", &what);
    let meta = env.rt.block_on(b.s3.head(a, bucket, key)).map_err(hinted)?;
    let bytes = if meta.size == 0 {
        Vec::new()
    } else {
        env.rt
            .block_on(b.s3.get_range(a, bucket, key, 0, meta.size))
            .map_err(hinted)?
    };
    let mut value = json!({
        "bucket": bucket, "key": key, "size": bytes.len(),
        "content_type": meta.content_type, "modified": meta.modified,
    });
    if let Some(path) = to {
        let path = env.cwd.join(path);
        std::fs::write(&path, &bytes).map_err(|e| format!("write {}: {e}", path.display()))?;
        value["file"] = json!(path.display().to_string());
        let note = format!("cloud s3 get: {} bytes to {}", bytes.len(), path.display());
        return Ok(Out::data(json, value, String::new()).note(note).into());
    }
    if json {
        match std::str::from_utf8(&bytes) {
            Ok(s) => value["body"] = json!(s),
            Err(_) => {
                value["body_base64"] =
                    json!(base64::engine::general_purpose::STANDARD.encode(&bytes))
            }
        }
        return Ok(Out::data(true, value, String::new()).into());
    }
    if env.tty && std::str::from_utf8(&bytes).is_err() {
        return Err(format!(
            "{what} is binary ({} bytes): -o <file> writes it, or pipe it",
            bytes.len()
        ));
    }
    Ok(Reply {
        out: Out {
            value,
            ..Out::default()
        },
        raw: Some(bytes),
    })
}

/// `ddb scan`: up to `n` items (pages followed), and whether there were
/// more.
fn ddb_scan(
    env: &CloudCli,
    a: &Access,
    table: &str,
    n: usize,
) -> Result<(Vec<Value>, bool), String> {
    let ddb = env.hub.backends().ddb;
    let mut items = Vec::new();
    let mut start: Option<Value> = None;
    while items.len() < n {
        let want = u32::try_from(n - items.len()).unwrap_or(u32::MAX).min(1000);
        let page = env
            .rt
            .block_on(ddb.scan(a, table, None, want, start.as_ref()))
            .map_err(|e| scoped::hint(e, "dynamodb:Scan", table))?;
        items.extend(page.items);
        match page.next {
            Some(k) => start = Some(k),
            None => return Ok((items, false)),
        }
    }
    let more = items.len() > n || start.is_some();
    items.truncate(n);
    Ok((items, more))
}

/// An item as printed: plain values, or DynamoDB JSON with `raw`.
fn item_shown(item: &Value, raw: bool) -> Value {
    if raw {
        item.clone()
    } else {
        dynamo::plain_item(item)
    }
}

/// `valkey keys`: `SCAN MATCH pattern` pages until done or `n` keys;
/// the first `n` sorted, whether there were more, and the listing's note
/// (a cluster whose topology is not readable lists one node).
fn valkey_keys(
    env: &CloudCli,
    profile: &str,
    conn: &str,
    pattern: &str,
    n: usize,
) -> Result<(Vec<String>, bool, Option<String>), String> {
    env.rt.block_on(async {
        let a = valkey_reader::valkey_access(
            &env.hub,
            env.kv.clone(),
            profile.to_string(),
            conn.to_string(),
            &env.cwd,
        )
        .await?;
        let kv = env.hub.backends().kv;
        let mut keys = std::collections::BTreeSet::new();
        let mut cursor = valkey::ScanCursor::START;
        let mut note = None;
        loop {
            let page = kv.scan(&a, cursor, pattern, 1000).await?;
            note = note.or(page.note);
            keys.extend(page.keys);
            cursor = page.cursor;
            if !cursor.more() || keys.len() > n {
                break;
            }
        }
        let more = cursor.more() || keys.len() > n;
        Ok((keys.into_iter().take(n).collect(), more, note))
    })
}

/// A Valkey value by its type: the text (one element per line, aligned
/// columns for pairs) and the JSON; the type, TTL and size on stderr.
fn valkey_value(t: &valkey::Typed, label: &str, json: bool) -> Out {
    let lines = |v: &[String]| -> String { v.iter().map(|x| format!("{x}\n")).collect() };
    let (value, text) = match &t.shape {
        Shape::Text(s) => {
            let mut text = s.clone();
            if !text.ends_with('\n') {
                text.push('\n');
            }
            (json!(s), text)
        }
        Shape::Hash(pairs) => (
            Value::Object(pairs.iter().map(|(f, v)| (f.clone(), json!(v))).collect()),
            table(
                &pairs
                    .iter()
                    .map(|(f, v)| vec![f.clone(), v.clone()])
                    .collect::<Vec<_>>(),
            ),
        ),
        Shape::List { items, .. } | Shape::Set(items) => (json!(items), lines(items)),
        Shape::Zset { items, .. } => (
            Value::Array(
                items
                    .iter()
                    .map(|(m, s)| json!({ "member": m, "score": s }))
                    .collect(),
            ),
            table(
                &items
                    .iter()
                    .map(|(m, s)| vec![s.clone(), m.clone()])
                    .collect::<Vec<_>>(),
            ),
        ),
        Shape::Stream(entries) => (
            Value::Array(
                entries
                    .iter()
                    .map(|(id, f)| {
                        let fields: serde_json::Map<String, Value> =
                            f.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
                        json!({ "id": id, "fields": fields })
                    })
                    .collect(),
            ),
            entries
                .iter()
                .map(|(id, f)| {
                    let fields: Vec<String> = f.iter().map(|(k, v)| format!("{k}={v}")).collect();
                    format!("{id}  {}\n", fields.join(" "))
                })
                .collect(),
        ),
        Shape::Other(s) => (Value::Null, format!("{s}\n")),
    };
    let shown = match &t.shape {
        Shape::List { items, .. } | Shape::Set(items) => items.len(),
        Shape::Hash(p) => p.len(),
        Shape::Zset { items, .. } => items.len(),
        Shape::Stream(e) => e.len(),
        Shape::Text(_) | Shape::Other(_) => 0,
    };
    let truncated = t.next.is_some()
        || matches!(&t.shape, Shape::Stream(e) if t.len.is_some_and(|n| n > e.len() as i64));
    let ttl = match t.ttl {
        -1 => "no ttl".to_string(),
        s => format!("ttl {s}s"),
    };
    let size = match (t.kind.as_str(), t.len) {
        ("string", Some(n)) => format!("  {n} bytes"),
        (_, Some(n)) => format!("  {n} elements"),
        _ => String::new(),
    };
    let mut out = Out::data(
        json,
        json!({
            "key": t.key, "type": t.kind, "ttl": t.ttl, "len": t.len,
            "value": value, "truncated": truncated,
        }),
        text,
    )
    .note(format!("{}  {ttl}{size}  ({label})", t.kind));
    if truncated {
        out = out.note(format!(
            "cloud valkey get: the first {shown} (the Cloud tab pages the rest)"
        ));
    }
    out
}

/// `path` as a folder for `LIST`: no leading `/`, a trailing one unless
/// empty (the top level).
fn vault_dir(path: &str) -> String {
    let p = path.trim().trim_start_matches('/');
    if p.is_empty() || p.ends_with('/') {
        p.to_string()
    } else {
        format!("{p}/")
    }
}

/// `vault ls`: the names under `path` (`LIST` only - never a read).
fn vault_ls(env: &CloudCli, a: &Access, path: &str) -> Result<Vec<String>, String> {
    let cfg = match vault::VaultConfig::from_env(&a.env) {
        None => {
            return Err(format!("profile {} sets no VAULT_ADDRESS", a.env.profile));
        }
        Some(c) => c?,
    };
    env.rt
        .block_on(env.hub.vault().list(&cfg, a, path))
        .map_err(|e| e.text)
}

#[cfg(test)]
pub(crate) mod tests;
