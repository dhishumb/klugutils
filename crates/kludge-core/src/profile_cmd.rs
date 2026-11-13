//! `kludge profile list | show | set | unset | import | export` - the
//! profiles from the command line (`kludge env ...` is the old name:
//! still accepted, with a note, for one release).
//!
//! Reads go straight to the database (SQLite in WAL mode: readers never
//! block). An import
//! goes through the running server when there is one
//! (`ClientMsg::EnvPut`), so every session's HTTP / Settings tab and child
//! environment re-read the profile; without a server it writes the store
//! directly (after the server's first-start work: seeding, the HTTP-env
//! migration and its cleanup). `set` / `unset` take the same two routes
//! with `ClientMsg::EnvEdit` (key-level, never creates a profile).
//!
//! `show` / `set` / `unset` follow the `cli_out` contract (data on
//! stdout, `--json`, exit 0 / 1 / 2). The secret rule: a value never
//! comes from argv (`set` reads stdin), is never printed without
//! `show --reveal` (masked as [`MASK`], the HTTP CLI's `show` rule:
//! flagged secret or a secret-looking key, `EnvVar::is_masked`), and
//! never logged.

use std::io::{IsTerminal, Read, Write};
use std::sync::Arc;

use color_eyre::eyre::eyre;
use kludge_ipc::{EnvEdit, EnvEdited};
use kludge_storage::{
    EnvProfile, EnvStore, KvStore, MASK, MergeCounts, SHARED_PROFILE, Section, is_valid_key,
    is_valid_profile_name, parse_sections, to_dotenv, to_sectioned_dotenv,
};

use crate::cli_out::{Args, EXIT_OK, EXIT_USAGE, Out, Usage, table};

/// Merge `.env` text into `profile` (created when missing): lines go to
/// part `section`, unless the text has `# [http]` / `# [env]` markers,
/// which split it. Every line must parse (bad lines are reported by
/// number and nothing is saved); existing keys are overwritten, new
/// secret-looking keys flagged. A key new to an existing profile is added,
/// empty, to the other profiles too (`EnvStore::save_edit`). Shared by the
/// CLI and the server's `EnvPut`.
pub(crate) fn import_text(
    store: &EnvStore,
    profile: &str,
    section: Section,
    text: &str,
) -> color_eyre::Result<MergeCounts> {
    if !is_valid_profile_name(profile) {
        return Err(eyre!(
            "bad profile name `{profile}` (letters, digits, - _ . only)"
        ));
    }
    let parsed = parse_sections(text, section);
    if !parsed.errors.is_empty() {
        return Err(eyre!(
            "profile `{profile}` not saved: {}",
            parsed.error_summary()
        ));
    }
    let mut p = store
        .load(profile)
        .map_err(|e| eyre!(e))?
        .unwrap_or_else(|| EnvProfile::new_seeded(profile));
    let mut c = MergeCounts::default();
    for s in Section::ALL {
        let m = p.merge_pairs(s, parsed.pairs(s));
        c.added += m.added;
        c.replaced += m.replaced;
        c.unchanged += m.unchanged;
    }
    store.save_edit(&p).map_err(|e| eyre!(e))?;
    Ok(c)
}

/// What `export` writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExportPart {
    One(Section),
    /// Both, under `# [http]` / `# [env]` markers.
    All,
}

/// `profile export`: one part (or both) as `.env` text (real values).
pub(crate) fn export_text(
    store: &EnvStore,
    profile: &str,
    part: ExportPart,
) -> color_eyre::Result<String> {
    match store.load(profile).map_err(|e| eyre!(e))? {
        Some(p) => Ok(match part {
            ExportPart::One(s) => to_dotenv(p.vars(s)),
            ExportPart::All => to_sectioned_dotenv(&p.http, &p.env),
        }),
        None => Err(eyre!("no profile `{profile}`")),
    }
}

/// `profile list`: one line per profile - name, http / env vars,
/// secrets, last saved.
pub(crate) fn list_lines(store: &EnvStore, starting: &str) -> color_eyre::Result<Vec<String>> {
    let all = store.load_all().map_err(|e| eyre!(e))?;
    if all.is_empty() {
        return Ok(vec!["no profiles yet".into()]);
    }
    let mut out = vec![format!(
        "{:<20} {:>5} {:>5} {:>8}  {}",
        "PROFILE", "HTTP", "ENV", "SECRETS", "LAST SAVED (UTC)"
    )];
    for p in all {
        let saved = store
            .saved_ms(&p.name)
            .ok()
            .flatten()
            .map(crate::config_cmd::format_utc)
            .unwrap_or_else(|| "-".into());
        let mark = if p.name == starting {
            "  ([profiles] active)"
        } else {
            ""
        };
        out.push(format!(
            "{:<20} {:>5} {:>5} {:>8}  {saved}{mark}",
            p.name,
            p.http.len(),
            p.env.len(),
            p.http
                .iter()
                .chain(p.env.iter())
                .filter(|v| v.secret)
                .count()
        ));
    }
    Ok(out)
}

/// Every verb's usage: the first line is the synopsis (the completions
/// read its flags), the rest says what it does.
pub(crate) const VERBS: &[(&str, &str)] = &[
    (
        "list",
        "kludge profile list\n\
         Profiles: http / env var counts, secrets, last saved.",
    ),
    (
        "show",
        "kludge profile show <name> [--http|--env|--all] [--reveal] [--json]\n\
         Every var as `part  KEY  value` (http part first, default --all);\n\
         secret values masked unless --reveal. --json gives the values exactly.",
    ),
    (
        "set",
        "kludge profile set <name> <KEY> [--http|--env] [--secret|--plain] [--json]\n\
         Create or overwrite KEY; the value comes from stdin, never argv (one\n\
         trailing newline dropped): printf %s VALUE | kludge profile set dev KEY.\n\
         Without --http / --env the part that has KEY; a new key needs one.",
    ),
    (
        "unset",
        "kludge profile unset <name> <KEY>... [--http|--env] [--json]\n\
         Remove the keys (each from the part that has it, without a flag);\n\
         one missing or in both parts and nothing is removed.",
    ),
    (
        "export",
        "kludge profile export <name> [--http|--env|--all]\n\
         Print a part as .env text (real values; default --env; --all marks\n\
         both with # [http] / # [env]).",
    ),
    (
        "import",
        "kludge profile import <name> <file> [--http|--env]\n\
         Merge a .env file (`-` = stdin) into a part (default --env;\n\
         # [http] / # [env] markers in the file win); existing keys are\n\
         overwritten, bad lines refused.",
    ),
];

/// The usage of `verb` (empty for an unknown one).
pub(crate) fn usage_of(verb: &str) -> &'static str {
    VERBS
        .iter()
        .find(|(v, _)| *v == verb)
        .map_or("", |(_, u)| u)
}

/// What `set` says when its stdin is a terminal (exit 2; it never
/// prompts).
pub(crate) const SET_NEEDS_STDIN: &str =
    "profile set: pipe the value on stdin (printf %s VALUE | kludge profile set ...)";

/// A parsed `show` / `set` / `unset`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Cmd {
    /// `part`: `None` = both.
    Show {
        profile: String,
        part: Option<Section>,
        reveal: bool,
        json: bool,
    },
    Set {
        profile: String,
        key: String,
        part: Option<Section>,
        secret: Option<bool>,
        json: bool,
    },
    Unset {
        profile: String,
        keys: Vec<String>,
        part: Option<Section>,
        json: bool,
    },
}

/// `--http` / `--env` (and `--all` where `all` is allowed: `None`, as
/// no flag is); two of them is a usage error.
fn part_flag(a: &mut Args, all: bool) -> Result<Option<Section>, Usage> {
    let http = a.flag(&["--http"]);
    let env = a.flag(&["--env"]);
    let every = all && a.flag(&["--all"]);
    match (http, env, every) {
        (false, false, _) => Ok(None),
        (true, false, false) => Ok(Some(Section::Http)),
        (false, true, false) => Ok(Some(Section::Env)),
        _ if all => Err(Usage("pick one of --http / --env / --all".into())),
        _ => Err(Usage("pick one of --http / --env".into())),
    }
}

/// Parse `verb`'s arguments (pure: a usage error answers before the store
/// opens).
pub(crate) fn parse_verb(verb: &str, args: &[String]) -> Result<Cmd, Usage> {
    let mut a = Args::new(args);
    let json = a.flag(&["--json"]);
    match verb {
        "show" => {
            let part = part_flag(&mut a, true)?;
            let reveal = a.flag(&["--reveal"]);
            let mut pos = a.positionals(1, 1)?;
            Ok(Cmd::Show {
                profile: pos.remove(0),
                part,
                reveal,
                json,
            })
        }
        "set" => {
            let part = part_flag(&mut a, false)?;
            let secret = a.flag(&["--secret"]);
            let plain = a.flag(&["--plain"]);
            if secret && plain {
                return Err(Usage("--secret and --plain together: pick one".into()));
            }
            let mut pos = a.positionals(2, 2)?;
            Ok(Cmd::Set {
                profile: pos.remove(0),
                key: pos.remove(0),
                part,
                secret: (secret || plain).then_some(secret),
                json,
            })
        }
        "unset" => {
            let part = part_flag(&mut a, false)?;
            let mut pos = a.positionals(2, usize::MAX)?;
            let profile = pos.remove(0);
            let mut keys: Vec<String> = Vec::new();
            for k in pos {
                if !keys.contains(&k) {
                    keys.push(k);
                }
            }
            Ok(Cmd::Unset {
                profile,
                keys,
                part,
                json,
            })
        }
        _ => Err(Usage(format!("no verb `{verb}`"))),
    }
}

/// Why an edit was refused: one line per problem, and whether it is a
/// usage error (exit 2: the caller has to name the part) or a failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Refusal {
    pub usage: bool,
    pub lines: Vec<String>,
}

impl Refusal {
    fn failed(line: String) -> Self {
        Self {
            usage: false,
            lines: vec![line],
        }
    }
}

/// The part a wire `section` names (`None`: "the part that has the key").
fn wire_part(section: &Option<String>) -> Result<Option<Section>, Refusal> {
    match section {
        None => Ok(None),
        Some(s) => Section::parse(s)
            .map(Some)
            .ok_or_else(|| Refusal::failed(format!("no profile part `{s}` (http or env)"))),
    }
}

/// Apply `edit` to `p` in memory. Every check comes first, so on a
/// refusal `p` is untouched (an `unset` with one bad key removes none).
pub(crate) fn apply_edit(p: &mut EnvProfile, edit: &EnvEdit) -> Result<EnvEdited, Refusal> {
    let has = |p: &EnvProfile, s: Section, k: &str| p.get(s, k).is_some();
    match edit {
        EnvEdit::Set {
            section,
            key,
            value,
            secret,
        } => {
            let part = wire_part(section)?;
            if !is_valid_key(key) {
                return Err(Refusal::failed(format!(
                    "bad key `{key}` (a letter or _, then letters, digits, _ . -)"
                )));
            }
            let part = match part {
                Some(s) => s,
                None => match (has(p, Section::Http, key), has(p, Section::Env, key)) {
                    (true, false) => Section::Http,
                    (false, true) => Section::Env,
                    (true, true) => {
                        return Err(Refusal {
                            usage: true,
                            lines: vec![format!(
                                "`{key}` is in both parts of profile `{}` - pass --http or --env",
                                p.name
                            )],
                        });
                    }
                    (false, false) => {
                        return Err(Refusal {
                            usage: true,
                            lines: vec![format!(
                                "`{key}` is not in profile `{}` yet - pass --http or --env to create it",
                                p.name
                            )],
                        });
                    }
                },
            };
            let created = !has(p, part, key);
            p.set(part, key, value);
            let var = p
                .vars_mut(part)
                .iter_mut()
                .find(|v| v.key == *key)
                .expect("the key was just set");
            if let Some(s) = secret {
                var.secret = *s;
            }
            Ok(EnvEdited::Set {
                section: part.label().into(),
                key: key.clone(),
                secret: var.secret,
                created,
            })
        }
        EnvEdit::Unset { section, keys } => {
            let part = wire_part(section)?;
            let mut plan: Vec<(Section, &str)> = Vec::new();
            let mut bad: Vec<String> = Vec::new();
            for k in keys {
                match part {
                    Some(s) if has(p, s, k) => plan.push((s, k)),
                    Some(s) => bad.push(format!(
                        "`{k}` is not in the {} part of profile `{}`",
                        s.label(),
                        p.name
                    )),
                    None => match (has(p, Section::Http, k), has(p, Section::Env, k)) {
                        (true, false) => plan.push((Section::Http, k)),
                        (false, true) => plan.push((Section::Env, k)),
                        (true, true) => bad.push(format!(
                            "`{k}` is in both parts of profile `{}` - pass --http or --env",
                            p.name
                        )),
                        (false, false) => bad.push(format!("`{k}` is not in profile `{}`", p.name)),
                    },
                }
            }
            if !bad.is_empty() {
                return Err(Refusal {
                    usage: false,
                    lines: bad,
                });
            }
            for (s, k) in &plan {
                p.remove(*s, k);
            }
            Ok(EnvEdited::Unset {
                removed: plan
                    .into_iter()
                    .map(|(s, k)| (s.label().to_string(), k.to_string()))
                    .collect(),
            })
        }
    }
}

/// Load `profile`, apply `edit`, save (history kept, the generation
/// bumped; a key `set` creates is added, empty, to the other profiles -
/// `EnvStore::save_edit`). Never creates a profile. Shared by the CLI's
/// no-server path and the server's `EnvEdit`.
pub(crate) fn edit_profile(
    store: &EnvStore,
    profile: &str,
    edit: &EnvEdit,
) -> Result<EnvEdited, Refusal> {
    let mut p = load_existing(store, profile)?;
    let done = apply_edit(&mut p, edit)?;
    store
        .save_edit(&p)
        .map_err(|e| Refusal::failed(format!("profile `{}` not saved: {e}", p.name)))?;
    Ok(done)
}

/// [`edit_profile`] with the refusal as one line: the server's reply and
/// the CLI's saver.
pub(crate) fn edit_wire(
    store: &EnvStore,
    profile: &str,
    edit: &EnvEdit,
) -> Result<EnvEdited, String> {
    edit_profile(store, profile, edit).map_err(|r| r.lines.join("; "))
}

fn load_existing(store: &EnvStore, profile: &str) -> Result<EnvProfile, Refusal> {
    match store.load(profile) {
        Ok(Some(p)) => Ok(p),
        Ok(None) => Err(Refusal::failed(format!("no profile `{profile}`"))),
        Err(e) => Err(Refusal::failed(e)),
    }
}

/// What an edit did, one line per part: `set http API_KEY (secret, new)`,
/// `unset http FOO, BAR`. Names and flags only, never a value.
pub(crate) fn edited_lines(done: &EnvEdited) -> Vec<String> {
    match done {
        EnvEdited::Set {
            section,
            key,
            secret,
            created,
        } => vec![format!(
            "set {section} {key} ({}, {})",
            if *secret { "secret" } else { "plain" },
            if *created { "new" } else { "updated" }
        )],
        EnvEdited::Unset { removed } => Section::ALL
            .iter()
            .filter_map(|s| {
                let keys: Vec<&str> = removed
                    .iter()
                    .filter(|(p, _)| p == s.label())
                    .map(|(_, k)| k.as_str())
                    .collect();
                (!keys.is_empty()).then(|| format!("unset {} {}", s.label(), keys.join(", ")))
            })
            .collect(),
    }
}

/// [`edited_lines`] on one line (the server log).
pub(crate) fn edited_line(done: &EnvEdited) -> String {
    edited_lines(done).join("; ")
}

/// `set`'s stdin: whether it is a terminal (then it is never read), and
/// the reader.
pub(crate) struct Stdin<'a> {
    pub tty: bool,
    pub read: &'a mut dyn Read,
}

/// Where `set` / `unset` save: through the server when one runs
/// (`client::env_edit`), else the store ([`edit_wire`]).
pub(crate) type Saver<'a> = &'a dyn Fn(&str, EnvEdit) -> Result<EnvEdited, String>;

/// A value on one text row: a line break shown as `\n` / `\r`.
fn one_line(v: &str) -> String {
    v.replace('\r', "\\r").replace('\n', "\\n")
}

/// `text` without one trailing `\n` (or `\r\n`).
fn strip_one_newline(mut text: String) -> String {
    if text.ends_with("\r\n") {
        text.truncate(text.len() - 2);
    } else if text.ends_with('\n') {
        text.pop();
    }
    text
}

/// Run a parsed verb over `store`: `stdin` for `set`, `save` for `set` /
/// `unset` (the store is only read here: a dry run of the edit gives the
/// exit code before `save` writes anything).
pub(crate) fn exec(store: &EnvStore, cmd: Cmd, stdin: Stdin<'_>, save: Saver<'_>) -> Out {
    match cmd {
        Cmd::Show {
            profile,
            part,
            reveal,
            json,
        } => show_out(store, &profile, part, reveal, json),
        Cmd::Set {
            profile,
            key,
            part,
            secret,
            json,
        } => {
            if stdin.tty {
                return Out {
                    notes: vec![SET_NEEDS_STDIN.into()],
                    usage: true,
                    ..Out::default()
                };
            }
            let mut buf = Vec::new();
            if let Err(e) = stdin.read.read_to_end(&mut buf) {
                return Out::failure(format!("profile set: read stdin: {e}"));
            }
            let Ok(value) = String::from_utf8(buf) else {
                return Out::failure("profile set: the value on stdin is not UTF-8");
            };
            let edit = EnvEdit::Set {
                section: part.map(|s| s.label().to_string()),
                key,
                value: strip_one_newline(value),
                secret,
            };
            edit_out(store, "set", &profile, edit, json, save)
        }
        Cmd::Unset {
            profile,
            keys,
            part,
            json,
        } => {
            let edit = EnvEdit::Unset {
                section: part.map(|s| s.label().to_string()),
                keys,
            };
            edit_out(store, "unset", &profile, edit, json, save)
        }
    }
}

fn show_out(
    store: &EnvStore,
    profile: &str,
    part: Option<Section>,
    reveal: bool,
    json: bool,
) -> Out {
    let p = match load_existing(store, profile) {
        Ok(p) => p,
        Err(r) => return Out::failure(format!("profile show: {}", r.lines.join("; "))),
    };
    let parts: Vec<Section> = part.map_or(Section::ALL.to_vec(), |s| vec![s]);
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut values: Vec<serde_json::Value> = Vec::new();
    let mut any_masked = false;
    for s in parts {
        for v in p.vars(s) {
            let hide = !reveal && v.is_masked();
            any_masked |= hide;
            let value = if hide { MASK } else { v.value.as_str() };
            rows.push(vec![s.label().into(), v.key.clone(), one_line(value)]);
            let mut row = serde_json::json!({
                "part": s.label(),
                "key": v.key,
                "value": value,
                "secret": v.secret,
                "masked": hide,
            });
            // Only when set: a key created in another profile, not filled
            // here (its value is empty and means nothing yet).
            if v.placeholder {
                row["placeholder"] = serde_json::Value::Bool(true);
            }
            values.push(row);
        }
    }
    let out = Out::data(json, serde_json::Value::Array(values), table(&rows));
    if any_masked {
        out.note(format!(
            "profile {}: secret values masked (--reveal shows them)",
            p.name
        ))
    } else {
        out
    }
}

/// `set` / `unset`: the dry run on the stored profile, then `save`.
fn edit_out(
    store: &EnvStore,
    verb: &str,
    profile: &str,
    edit: EnvEdit,
    json: bool,
    save: Saver<'_>,
) -> Out {
    let refused = |r: Refusal| {
        let lines: Vec<String> = r
            .lines
            .iter()
            .map(|l| format!("profile {verb}: {l}"))
            .collect();
        if r.usage {
            Out::usage_error(usage_of(verb), lines.join("\n"))
        } else {
            Out {
                notes: lines,
                failed: true,
                ..Out::default()
            }
        }
    };
    let mut p = match load_existing(store, profile) {
        Ok(p) => p,
        Err(r) => return refused(r),
    };
    let dry = match apply_edit(&mut p, &edit) {
        Ok(dry) => dry,
        Err(r) => return refused(r),
    };
    // The profiles a new key will be copied to (the store's rule), read
    // before the save; the stdout and JSON stay as they were.
    let copies = copied_to(store, &p.name, &dry);
    let done = match save(&p.name, edit) {
        Ok(done) => done,
        Err(why) => return Out::failure(format!("profile {verb}: {why}")),
    };
    let text: String = edited_lines(&done)
        .iter()
        .map(|l| format!("{l}\n"))
        .collect();
    let value = match &done {
        EnvEdited::Set {
            section,
            key,
            secret,
            created,
        } => serde_json::json!({
            "profile": p.name,
            "part": section,
            "key": key,
            "secret": secret,
            "created": created,
        }),
        EnvEdited::Unset { removed } => serde_json::json!({
            "profile": p.name,
            "removed": removed
                .iter()
                .map(|(s, k)| serde_json::json!({"part": s, "key": k}))
                .collect::<Vec<_>>(),
        }),
    };
    let out = Out::data(json, value, text);
    match (&done, copies.is_empty()) {
        (EnvEdited::Set { key, .. }, false) => {
            out.note(format!("also added {key} (empty) to {}", copies.join(", ")))
        }
        _ => out,
    }
}

/// The profiles `EnvStore::save_edit` will add a key that `dry` creates
/// to: every other profile but `shared` lacking it in that part (none
/// when the edit creates nothing or `profile` is `shared`).
fn copied_to(store: &EnvStore, profile: &str, dry: &EnvEdited) -> Vec<String> {
    let EnvEdited::Set {
        section,
        key,
        created: true,
        ..
    } = dry
    else {
        return Vec::new();
    };
    let Some(part) = Section::parse(section) else {
        return Vec::new();
    };
    if profile == SHARED_PROFILE {
        return Vec::new();
    }
    store
        .load_all()
        .unwrap_or_default()
        .into_iter()
        .filter(|o| o.name != profile && o.name != SHARED_PROFILE && o.get(part, key).is_none())
        .map(|o| o.name)
        .collect()
}

/// Parse and run `verb` over `store` (what `run` does after opening the
/// store; tests call it directly).
#[cfg(test)]
pub(crate) fn run_verb_with(
    store: &EnvStore,
    verb: &str,
    args: &[String],
    stdin: Stdin<'_>,
    save: Saver<'_>,
) -> Out {
    match parse_verb(verb, args) {
        Ok(cmd) => exec(store, cmd, stdin, save),
        Err(u) => Out::usage_error(usage_of(verb), format!("profile {verb}: {u}")),
    }
}

/// `kludge profile show | set | unset`: parse (a usage error answers
/// before the store opens), open, run, print; returns the exit code.
fn run_verb(verb: &str, args: &[String]) -> i32 {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        eprintln!("{}", usage_of(verb));
        return EXIT_OK;
    }
    let cmd = match parse_verb(verb, args) {
        Ok(cmd) => cmd,
        Err(u) => return Out::usage_error(usage_of(verb), format!("profile {verb}: {u}")).emit(),
    };
    let cli = match crate::config_cmd::open_store() {
        Ok(cli) => cli,
        Err(e) => return Out::failure(format!("profile {verb}: {e}")).emit(),
    };
    let store = EnvStore::new(cli.kv.clone());
    if !cli.server {
        for line in store.prepare() {
            eprintln!("kludge: {line}");
        }
    }
    let direct = |p: &str, e: EnvEdit| edit_wire(&store, p, &e);
    let server = |p: &str, e: EnvEdit| crate::client::env_edit(p, e).map_err(|e| e.to_string());
    let save: Saver<'_> = if cli.server { &server } else { &direct };
    let stdin = std::io::stdin();
    let tty = stdin.is_terminal();
    let mut lock = stdin.lock();
    exec(
        &store,
        cmd,
        Stdin {
            tty,
            read: &mut lock,
        },
        save,
    )
    .emit()
}

/// Split `--http` / `--env` / `--all` off `args`.
fn flags(args: &[String]) -> (Vec<&String>, Vec<&str>) {
    let (f, rest): (Vec<&String>, Vec<&String>) = args.iter().partition(|a| a.starts_with("--"));
    (rest, f.into_iter().map(String::as_str).collect())
}

/// Run `kludge profile <args>`; `alias` is the word typed (`env` is the
/// deprecated one).
pub fn run(args: &[String], alias: &str) -> color_eyre::Result<()> {
    if alias == "env" {
        eprintln!(
            "kludge: `kludge env` is now `kludge profile` (the old name goes in a later release)"
        );
    }
    let sub = args.first().map(String::as_str);
    if matches!(sub, None | Some("--help") | Some("-h") | Some("help")) {
        print_help();
        return Ok(());
    }
    if let Some(verb @ ("show" | "set" | "unset")) = sub {
        return crate::cli_out::exit(run_verb(verb, &args[1..]));
    }
    let (pos, fl) = flags(&args[1..]);
    let section = |default: Section| -> color_eyre::Result<Section> {
        match fl.as_slice() {
            [] => Ok(default),
            ["--http"] => Ok(Section::Http),
            ["--env"] => Ok(Section::Env),
            other => Err(eyre!(
                "profile: unexpected flags {other:?} (--http or --env)"
            )),
        }
    };
    let cli = crate::config_cmd::open_store()?;
    let kv: Arc<dyn KvStore> = cli.kv.clone();
    let store = EnvStore::new(kv);
    if !cli.server {
        for line in store.prepare() {
            eprintln!("kludge: {line}");
        }
    }
    match (sub, pos.as_slice()) {
        (Some("list"), []) if fl.is_empty() => {
            let starting = crate::config_hub::load_snapshot(
                &cli.store,
                &crate::config_hub::Overrides::from_env(),
            )
            .config
            .profiles
            .starting_profile()
            .to_string();
            for line in list_lines(&store, &starting)? {
                println!("{line}");
            }
            Ok(())
        }
        (Some("export"), [profile]) => {
            let part = match fl.as_slice() {
                ["--all"] => ExportPart::All,
                _ => ExportPart::One(section(Section::Env)?),
            };
            let mut out = std::io::stdout().lock();
            out.write_all(export_text(&store, profile, part)?.as_bytes())?;
            out.flush()?;
            Ok(())
        }
        (Some("import"), [profile, file]) => {
            let section = section(Section::Env)?;
            let text = if file.as_str() == "-" {
                let mut t = String::new();
                std::io::stdin().read_to_string(&mut t)?;
                t
            } else {
                std::fs::read_to_string(file).map_err(|e| eyre!("read {file}: {e}"))?
            };
            let (added, replaced, note) = if cli.server {
                let (a, r, _) = crate::client::env_put(profile, section, &text)?;
                (a, r, " (through the running server)")
            } else {
                let c = import_text(&store, profile, section, &text)?;
                (c.added, c.replaced, "")
            };
            eprintln!("profile `{profile}`: added {added}, replaced {replaced}{note}");
            Ok(())
        }
        _ => {
            // A usage error (exit 2); the wording is what callers that
            // feature-detect a verb look for ("unknown").
            print_help();
            eprintln!("profile: unknown or malformed subcommand - see above");
            crate::cli_out::exit(EXIT_USAGE)
        }
    }
}

/// `kludge profile --help`'s text (every verb from [`VERBS`]).
pub(crate) fn help_text() -> String {
    let mut out = String::from(
        "kludge profile - profiles (KEY=value sets, stored in ~/.kludge/kludge.db)\n\
         \n\
         A profile has two parts: http (the HTTP tab's {{KEY}}) and env (the\n\
         environment of what a session spawns: the inline terminal, chat !sh,\n\
         debug launches, git, the coder loop's test command).\n\
         \n\
         USAGE:\n",
    );
    for (_, usage) in VERBS {
        let mut lines = usage.lines();
        if let Some(first) = lines.next() {
            out.push_str(&format!("  {first}\n"));
        }
        for l in lines {
            out.push_str(&format!("      {l}\n"));
        }
    }
    out.push_str(
        "\n\
         show / set / unset: --json for JSON; exit 0 ok, 1 failed, 2 usage.\n\
         A secret value is never taken from argv, never printed without\n\
         show --reveal, never logged.\n\
         \n\
         Each session's active profile is its own (profile:<name> in the tab bar;\n\
         `s` in the Settings tab, Enter in the HTTP sidebar's Profiles view);\n\
         [profiles] active is where a session starts. With a server running,\n\
         import / set / unset save through it and every session re-reads.",
    );
    out
}

fn print_help() {
    eprintln!("{}", help_text());
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use kludge_storage::EnvVar;
    use serde_json::json;
    use std::cell::RefCell;

    fn store(tag: &str) -> (EnvStore, std::path::PathBuf) {
        let (kv, dir) = crate::config_hub::tests::temp_store(tag);
        let s = EnvStore::new(kv);
        s.prepare();
        (s, dir)
    }

    /// The seeded store plus profile `dev` with http `BASE_URL`,
    /// `API_KEY` (secret by the rule), `BOTH`, and env (after the seeded
    /// empty cloud keys) `DB_URL`, `API_TOKEN` (secret), `BOTH`. Also the
    /// raw handle, to compare the stored row byte for byte.
    pub(crate) fn fixture(tag: &str) -> (EnvStore, Arc<dyn KvStore>, std::path::PathBuf) {
        let (kv, dir) = crate::config_hub::tests::temp_store(tag);
        let s = EnvStore::new(kv.clone());
        s.prepare();
        import_text(
            &s,
            "dev",
            Section::Http,
            "BASE_URL=http://x\nAPI_KEY=k-123\nBOTH=h\n",
        )
        .unwrap();
        import_text(
            &s,
            "dev",
            Section::Env,
            "DB_URL=postgres://u@h/db\nAPI_TOKEN=tok-456\nBOTH=e\n",
        )
        .unwrap();
        (s, kv, dir)
    }

    fn words(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    /// `kludge profile <args>` over `s` with `input` piped on stdin and
    /// the no-server saver.
    pub(crate) fn verb(s: &EnvStore, args: &[&str], input: &str) -> Out {
        let mut r = input.as_bytes();
        let save = |p: &str, e: EnvEdit| edit_wire(s, p, &e);
        run_verb_with(
            s,
            args[0],
            &words(&args[1..]),
            Stdin {
                tty: false,
                read: &mut r,
            },
            &save,
        )
    }

    fn row(kv: &Arc<dyn KvStore>, name: &str) -> Vec<u8> {
        kv.get(kludge_storage::ENV_PROFILES_TABLE, name.as_bytes())
            .unwrap()
            .unwrap()
    }

    fn value_of(s: &EnvStore, part: Section, key: &str) -> Option<EnvVar> {
        s.load("dev").unwrap().unwrap().get(part, key).cloned()
    }

    fn json(out: &Out) -> serde_json::Value {
        serde_json::from_str(&out.stdout).unwrap_or_else(|e| panic!("{e}: {}", out.stdout))
    }

    /// A reader that must never be read (a terminal on stdin).
    struct NeverRead;

    impl Read for NeverRead {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            panic!("a terminal stdin was read");
        }
    }

    /// `show`: one `part  KEY  value` row per var, the http part first and
    /// each part in the profile's order; a secret (flagged, or a
    /// secret-looking key) is `********` in text and JSON unless
    /// `--reveal`; an empty secret shows empty; `--http` / `--env` pick a
    /// part, two of them is a usage error.
    #[test]
    fn show_masks_secrets_unless_revealed() {
        let (s, _kv, dir) = fixture("profile-show");
        let dev = s.load("dev").unwrap().unwrap();
        let order: Vec<(String, String)> = dev
            .http
            .iter()
            .map(|v| ("http".to_string(), v.key.clone()))
            .chain(dev.env.iter().map(|v| ("env".to_string(), v.key.clone())))
            .collect();

        let out = verb(&s, &["show", "dev"], "");
        assert_eq!(out.code(), EXIT_OK, "{:?}", out.notes);
        let rows: Vec<Vec<&str>> = out
            .stdout
            .lines()
            .map(|l| l.split_whitespace().collect())
            .collect();
        let got: Vec<(String, String)> = rows
            .iter()
            .map(|r| (r[0].to_string(), r[1].to_string()))
            .collect();
        assert_eq!(got, order, "the profile's order, http first");
        assert_eq!(rows[0], ["http", "BASE_URL", "http://x"]);
        assert_eq!(rows[1], ["http", "API_KEY", MASK]);
        assert!(rows.iter().any(|r| *r == ["env", "API_TOKEN", MASK]));
        assert!(
            rows.iter()
                .any(|r| *r == ["env", "DB_URL", "postgres://u@h/db"])
        );
        assert!(!out.stdout.contains("k-123") && !out.stdout.contains("tok-456"));
        assert!(
            out.notes.iter().any(|n| n.contains("--reveal")),
            "{:?}",
            out.notes
        );

        let out = verb(&s, &["show", "dev", "--json"], "");
        let v = json(&out);
        let arr = v.as_array().unwrap();
        assert_eq!(arr.len(), order.len());
        for (i, (part, key)) in order.iter().enumerate() {
            assert_eq!(
                (&arr[i]["part"], &arr[i]["key"]),
                (&json!(part), &json!(key))
            );
        }
        assert_eq!(
            arr[1],
            json!({"part": "http", "key": "API_KEY", "value": MASK, "secret": true, "masked": true})
        );
        let pw = arr.iter().find(|e| e["key"] == "CLOUD_PASSWORD").unwrap();
        assert_eq!(
            (&pw["value"], &pw["secret"], &pw["masked"]),
            (&json!(""), &json!(true), &json!(false)),
            "an empty secret hides nothing"
        );
        assert!(!out.stdout.contains("k-123") && !out.stdout.contains("tok-456"));

        let out = verb(&s, &["show", "dev", "--reveal"], "");
        assert!(out.stdout.contains("k-123") && out.stdout.contains("tok-456"));
        assert!(out.notes.is_empty(), "{:?}", out.notes);
        let v = json(&verb(&s, &["show", "dev", "--reveal", "--json"], ""));
        assert_eq!(v[1]["value"], "k-123");
        assert_eq!(v[1]["masked"], false);

        let http = verb(&s, &["show", "dev", "--http"], "");
        assert_eq!(http.stdout.lines().count(), dev.http.len());
        assert!(http.stdout.lines().all(|l| l.starts_with("http ")));
        let env = verb(&s, &["show", "dev", "--env", "--json"], "");
        assert_eq!(json(&env).as_array().unwrap().len(), dev.env.len());
        assert!(
            json(&env)
                .as_array()
                .unwrap()
                .iter()
                .all(|e| e["part"] == "env")
        );
        assert_eq!(
            verb(&s, &["show", "dev", "--all"], "").stdout,
            verb(&s, &["show", "dev"], "").stdout
        );
        let both = verb(&s, &["show", "dev", "--http", "--env"], "");
        assert_eq!(both.code(), EXIT_USAGE);
        assert!(both.stdout.is_empty());

        // A line break stays on its row in text; JSON has it exactly.
        verb(&s, &["set", "dev", "MULTI", "--env"], "a\nb\n");
        let out = verb(&s, &["show", "dev", "--env"], "");
        assert!(
            out.stdout.lines().any(|l| l.ends_with("a\\nb")),
            "{}",
            out.stdout
        );
        let v = json(&verb(&s, &["show", "dev", "--env", "--json"], ""));
        let m = v
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["key"] == "MULTI")
            .unwrap();
        assert_eq!(m["value"], "a\nb");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A profile that is not there: exit 1, one stderr line naming it
    /// (without the word a caller feature-detects a missing verb by).
    #[test]
    fn show_unknown_profile_is_exit_1() {
        let (s, _kv, dir) = fixture("profile-show-missing");
        for args in [&["show", "nope"][..], &["show", "nope", "--json"]] {
            let out = verb(&s, args, "");
            assert_eq!(out.code(), 1);
            assert_eq!(out.notes.len(), 1, "{:?}", out.notes);
            assert!(out.notes[0].contains("`nope`"), "{:?}", out.notes);
            assert!(!out.notes[0].contains("unknown"), "{:?}", out.notes);
            assert!(out.stdout.is_empty());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The value is stdin with exactly one trailing `\n` / `\r\n` taken
    /// off; an empty value is a value.
    #[test]
    fn set_reads_stdin_and_strips_one_newline() {
        let (s, _kv, dir) = fixture("profile-set-stdin");
        for (input, want) in [
            ("v\n\n", "v\n"),
            ("v\r\n", "v"),
            ("v", "v"),
            ("v\n", "v"),
            ("\n", ""),
            ("", ""),
            ("  spaced  \n", "  spaced  "),
        ] {
            let out = verb(&s, &["set", "dev", "DB_URL"], input);
            assert_eq!(out.code(), EXIT_OK, "{input:?}: {:?}", out.notes);
            assert_eq!(
                value_of(&s, Section::Env, "DB_URL").unwrap().value,
                want,
                "{input:?}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A new key's flag is `is_secret_key`'s; an existing key keeps its
    /// flag; `--secret` / `--plain` set it either way, and it sticks.
    #[test]
    fn set_new_key_follows_the_rule_existing_keeps_flag_flags_override() {
        let (s, _kv, dir) = fixture("profile-set-flags");
        let out = verb(&s, &["set", "dev", "NEW_TOKEN", "--env"], "x");
        assert_eq!(out.stdout, "set env NEW_TOKEN (secret, new)\n");
        assert!(value_of(&s, Section::Env, "NEW_TOKEN").unwrap().secret);
        let out = verb(&s, &["set", "dev", "PLAIN_THING", "--http"], "y");
        assert_eq!(out.stdout, "set http PLAIN_THING (plain, new)\n");
        assert!(!value_of(&s, Section::Http, "PLAIN_THING").unwrap().secret);

        // Existing keys keep their flag.
        let out = verb(&s, &["set", "dev", "API_KEY"], "k2");
        assert_eq!(out.stdout, "set http API_KEY (secret, updated)\n");
        let out = verb(&s, &["set", "dev", "BASE_URL"], "http://y");
        assert_eq!(out.stdout, "set http BASE_URL (plain, updated)\n");

        // The flags override, and the flag stays on the next plain set.
        let out = verb(&s, &["set", "dev", "BASE_URL", "--secret"], "http://z");
        assert_eq!(out.stdout, "set http BASE_URL (secret, updated)\n");
        verb(&s, &["set", "dev", "BASE_URL"], "http://w");
        assert!(value_of(&s, Section::Http, "BASE_URL").unwrap().secret);
        verb(&s, &["set", "dev", "API_TOKEN", "--plain"], "t");
        verb(&s, &["set", "dev", "API_TOKEN"], "t2");
        let tok = value_of(&s, Section::Env, "API_TOKEN").unwrap();
        assert_eq!((tok.value.as_str(), tok.secret), ("t2", false));
        let out = verb(&s, &["set", "dev", "MY_PASSWORD", "--env", "--plain"], "p");
        assert_eq!(out.stdout, "set env MY_PASSWORD (plain, new)\n");
        let out = verb(&s, &["set", "dev", "NOTE", "--http", "--secret"], "n");
        assert_eq!(out.stdout, "set http NOTE (secret, new)\n");

        let out = verb(&s, &["set", "DEV", "NEW_TWO", "--env", "--json"], "v");
        assert_eq!(
            json(&out),
            json!({"profile": "dev", "part": "env", "key": "NEW_TWO", "secret": false, "created": true})
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// No flag: the part that has the key; in both or in neither, exit 2
    /// asking for `--http` / `--env`, nothing changed.
    #[test]
    fn set_picks_the_part_or_asks() {
        let (s, kv, dir) = fixture("profile-set-part");
        assert_eq!(
            verb(&s, &["set", "dev", "API_KEY"], "a").stdout,
            "set http API_KEY (secret, updated)\n"
        );
        assert_eq!(value_of(&s, Section::Http, "API_KEY").unwrap().value, "a");
        assert_eq!(
            verb(&s, &["set", "dev", "DB_URL"], "d").stdout,
            "set env DB_URL (plain, updated)\n"
        );
        let before = row(&kv, "dev");
        for key in ["BOTH", "NEW_ONE"] {
            let out = verb(&s, &["set", "dev", key], "v");
            assert_eq!(out.code(), EXIT_USAGE, "{key}");
            let err = out.notes.join("\n");
            assert!(
                err.contains(key) && err.contains("--http or --env"),
                "{err}"
            );
            assert!(out.stdout.is_empty());
        }
        assert_eq!(row(&kv, "dev"), before, "nothing saved");
        let out = verb(&s, &["set", "dev", "BOTH", "--env"], "v");
        assert_eq!(out.stdout, "set env BOTH (plain, updated)\n");
        assert_eq!(value_of(&s, Section::Http, "BOTH").unwrap().value, "h");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A terminal on stdin is refused (exit 2) without reading it.
    #[test]
    fn set_refuses_a_terminal_stdin() {
        let (s, kv, dir) = fixture("profile-set-tty");
        let before = row(&kv, "dev");
        let save = |p: &str, e: EnvEdit| edit_wire(&s, p, &e);
        let out = run_verb_with(
            &s,
            "set",
            &words(&["dev", "API_KEY"]),
            Stdin {
                tty: true,
                read: &mut NeverRead,
            },
            &save,
        );
        assert_eq!(out.code(), EXIT_USAGE);
        assert_eq!(out.notes, [SET_NEEDS_STDIN]);
        assert!(out.stdout.is_empty());
        assert_eq!(row(&kv, "dev"), before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A bad key and a profile that is not there exit 1; `set` never
    /// creates a profile.
    #[test]
    fn set_bad_key_and_unknown_profile_exit_1() {
        let (s, kv, dir) = fixture("profile-set-bad");
        let before = row(&kv, "dev");
        for key in ["1BAD", "BAD KEY", "a=b"] {
            let out = verb(&s, &["set", "dev", key, "--env"], "v");
            assert_eq!(out.code(), 1, "{key}");
            assert!(out.notes.join("\n").contains(key), "{:?}", out.notes);
        }
        assert_eq!(row(&kv, "dev"), before);
        let out = verb(&s, &["set", "nope", "KEY", "--env"], "v");
        assert_eq!(out.code(), 1);
        assert_eq!(out.notes.len(), 1);
        assert!(out.notes[0].contains("`nope`"), "{:?}", out.notes);
        assert!(s.load("nope").unwrap().is_none(), "no profile created");
        let out = verb(&s, &["unset", "nope", "KEY"], "");
        assert_eq!(out.code(), 1);
        assert!(s.load("nope").unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Usage errors exit 2 before anything is read or written.
    #[test]
    fn secret_and_plain_together_is_usage() {
        let (s, kv, dir) = fixture("profile-usage");
        let before = row(&kv, "dev");
        for args in [
            &["set", "dev", "API_KEY", "--secret", "--plain"][..],
            &["set", "dev"],
            &["set", "dev", "A", "B"],
            &["set", "dev", "A", "--http", "--env"],
            &["set", "dev", "A", "--all"],
            &["set", "dev", "A", "--nope"],
            &["show"],
            &["show", "dev", "--secret"],
            &["unset", "dev"],
            &["unset", "dev", "A", "--reveal"],
        ] {
            let out = verb(&s, args, "v");
            assert_eq!(out.code(), EXIT_USAGE, "{args:?}: {:?}", out.notes);
            assert!(out.stdout.is_empty(), "{args:?}");
            assert!(
                out.notes
                    .join("\n")
                    .contains(usage_of(args[0]).lines().next().unwrap()),
                "{args:?}: the verb's usage on stderr"
            );
        }
        assert_eq!(
            parse_verb("set", &words(&["dev", "K", "--secret", "--plain"])),
            Err(Usage("--secret and --plain together: pick one".into()))
        );
        assert_eq!(row(&kv, "dev"), before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// One missing key and nothing is removed: the row is byte for byte
    /// what it was and every missing key is named. Then a good one removes
    /// each key from its part.
    #[test]
    fn unset_is_all_or_nothing() {
        let (s, kv, dir) = fixture("profile-unset");
        let before = row(&kv, "dev");
        let out = verb(
            &s,
            &["unset", "dev", "API_KEY", "NOPE", "DB_URL", "ALSO_NOPE"],
            "",
        );
        assert_eq!(out.code(), 1);
        assert!(out.stdout.is_empty());
        let err = out.notes.join("\n");
        assert!(
            err.contains("`NOPE`") && err.contains("`ALSO_NOPE`"),
            "{err}"
        );
        assert!(
            !err.contains("`API_KEY`") && !err.contains("`DB_URL`"),
            "{err}"
        );
        assert_eq!(row(&kv, "dev"), before, "byte-identical");
        // A key in the other part than the flag names counts as missing.
        let out = verb(&s, &["unset", "dev", "API_KEY", "DB_URL", "--http"], "");
        assert_eq!(out.code(), 1);
        assert!(
            out.notes
                .join("\n")
                .contains("`DB_URL` is not in the http part")
        );
        assert_eq!(row(&kv, "dev"), before);

        let out = verb(&s, &["unset", "dev", "DB_URL", "API_KEY", "API_KEY"], "");
        assert_eq!(out.code(), EXIT_OK, "{:?}", out.notes);
        assert_eq!(out.stdout, "unset http API_KEY\nunset env DB_URL\n");
        assert!(value_of(&s, Section::Http, "API_KEY").is_none());
        assert!(value_of(&s, Section::Env, "DB_URL").is_none());
        let out = verb(&s, &["unset", "dev", "BASE_URL", "--http", "--json"], "");
        assert_eq!(
            json(&out),
            json!({"profile": "dev", "removed": [{"part": "http", "key": "BASE_URL"}]})
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A key in both parts with no flag is a failure (exit 1, named); with
    /// one, only that part's var goes.
    #[test]
    fn unset_ambiguous_without_flag_is_exit_1() {
        let (s, kv, dir) = fixture("profile-unset-both");
        let before = row(&kv, "dev");
        let out = verb(&s, &["unset", "dev", "BOTH", "API_KEY"], "");
        assert_eq!(out.code(), 1);
        let err = out.notes.join("\n");
        assert!(
            err.contains("`BOTH`") && err.contains("both parts"),
            "{err}"
        );
        assert_eq!(row(&kv, "dev"), before);
        let out = verb(&s, &["unset", "dev", "BOTH", "--http"], "");
        assert_eq!(out.stdout, "unset http BOTH\n");
        assert!(value_of(&s, Section::Http, "BOTH").is_none());
        assert_eq!(value_of(&s, Section::Env, "BOTH").unwrap().value, "e");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Whatever `set` / `unset` print - text, JSON, a refusal - never
    /// holds the value.
    #[test]
    fn set_and_unset_never_print_the_value() {
        let (s, _kv, dir) = fixture("profile-no-value");
        let secret = "hunter2-S3CRET";
        let input = format!("{secret}\n");
        let mut outs = vec![
            verb(&s, &["set", "dev", "NEW_KEY", "--env"], &input),
            verb(&s, &["set", "dev", "NEW_KEY", "--json"], &input),
            verb(&s, &["set", "dev", "API_KEY", "--plain"], &input),
            verb(&s, &["set", "dev", "BOTH"], &input),
            verb(&s, &["set", "dev", "NOT_YET"], &input),
            verb(&s, &["set", "dev", "1BAD", "--env"], &input),
            verb(&s, &["set", "nope", "K", "--env"], &input),
            verb(&s, &["set", "dev", "K", "--secret", "--plain"], &input),
        ];
        let failing =
            |_: &str, _: EnvEdit| -> Result<EnvEdited, String> { Err("server: refused".into()) };
        let mut r = input.as_bytes();
        outs.push(run_verb_with(
            &s,
            "set",
            &words(&["dev", "API_KEY"]),
            Stdin {
                tty: false,
                read: &mut r,
            },
            &failing,
        ));
        outs.push(verb(&s, &["unset", "dev", "NEW_KEY", "API_KEY"], ""));
        outs.push(verb(&s, &["unset", "dev", "NEW_KEY", "--json"], ""));
        for out in &outs {
            assert!(!out.stdout.contains("hunter2"), "{}", out.stdout);
            assert!(
                !out.notes.iter().any(|n| n.contains("hunter2")),
                "{:?}",
                out.notes
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `set` on a key new to the profile adds it, empty, as a placeholder
    /// with the same secret flag, to the same part of every other profile
    /// but `shared` (one stderr line names them; stdout and JSON are as
    /// before, the value never printed); `show` prints a placeholder's
    /// value empty and adds `"placeholder": true` to its JSON row only.
    /// `shared` neither gets nor gives copies; a later `set` of the
    /// placeholder - even to empty - makes it an ordinary var.
    #[test]
    fn set_of_a_new_key_adds_it_empty_to_every_other_profile() {
        let (s, _kv, dir) = fixture("profile-set-copies");
        s.save(&EnvProfile::new(SHARED_PROFILE)).unwrap();
        let before: Vec<EnvProfile> = s.load_all().unwrap();
        let out = verb(&s, &["set", "dev", "NEW_TOKEN", "--http"], "s3cr3t-v\n");
        assert_eq!(out.code(), EXIT_OK, "{:?}", out.notes);
        assert_eq!(
            out.stdout, "set http NEW_TOKEN (secret, new)\n",
            "stdout unchanged"
        );
        assert_eq!(
            out.notes,
            ["also added NEW_TOKEN (empty) to local, qa, prod, sandbox"]
        );
        for name in ["local", "qa", "prod", "sandbox"] {
            let p = s.load(name).unwrap().unwrap();
            let v = p.get(Section::Http, "NEW_TOKEN").expect(name);
            assert!(v.placeholder && v.value.is_empty() && v.secret, "{name}");
        }
        let shared = s.load(SHARED_PROFILE).unwrap().unwrap();
        assert!(
            shared.get(Section::Http, "NEW_TOKEN").is_none(),
            "shared gets none"
        );
        // JSON: the same shape as before.
        let out = verb(&s, &["set", "dev", "OTHER", "--env", "--json"], "v\n");
        assert_eq!(
            json(&out),
            json!({"profile": "dev", "part": "env", "key": "OTHER", "secret": false, "created": true})
        );
        // `show`: empty value; the JSON flag only on placeholders.
        let out = verb(&s, &["show", "qa", "--http", "--json"], "");
        let rows = json(&out);
        let row = rows
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["key"] == "NEW_TOKEN")
            .unwrap()
            .clone();
        assert_eq!(
            row,
            json!({"part": "http", "key": "NEW_TOKEN", "value": "", "secret": true, "masked": false, "placeholder": true})
        );
        assert!(
            rows.as_array()
                .unwrap()
                .iter()
                .all(|r| r.get("placeholder").is_none_or(|f| *f == json!(true))),
            "the flag is only ever written as true: {rows}"
        );
        let dev_rows = json(&verb(&s, &["show", "dev", "--json"], ""));
        assert!(
            dev_rows
                .as_array()
                .unwrap()
                .iter()
                .all(|r| r.get("placeholder").is_none()),
            "no flag on ordinary vars: {dev_rows}"
        );
        // Updating an existing key copies nothing; a key created in
        // `shared` is not copied either.
        let out = verb(&s, &["set", "dev", "NEW_TOKEN"], "again\n");
        assert!(out.notes.is_empty(), "{:?}", out.notes);
        let out = verb(&s, &["set", "shared", "COMMON", "--http"], "c\n");
        assert!(out.notes.is_empty(), "{:?}", out.notes);
        assert!(
            s.load("qa")
                .unwrap()
                .unwrap()
                .get(Section::Http, "COMMON")
                .is_none()
        );
        // Filling the placeholder, even with empty, ends it.
        let out = verb(&s, &["set", "qa", "NEW_TOKEN"], "\n");
        assert_eq!(out.code(), EXIT_OK, "{:?}", out.notes);
        let qa = s.load("qa").unwrap().unwrap();
        assert!(!qa.get(Section::Http, "NEW_TOKEN").unwrap().placeholder);
        // Nothing but the new keys changed in the other profiles.
        for b in before.iter().filter(|b| b.name != "dev" && b.name != "qa") {
            let now = s.load(&b.name).unwrap().unwrap();
            let mut expect = b.clone();
            if b.name != SHARED_PROFILE {
                expect.add_placeholder(Section::Http, &EnvVar::new("NEW_TOKEN", "x"));
                expect.add_placeholder(Section::Env, &EnvVar::new("OTHER", ""));
            } else {
                expect.set(Section::Http, "COMMON", "c");
            }
            assert_eq!(now, expect, "{}", b.name);
        }
        for out in [
            verb(&s, &["show", "qa"], ""),
            verb(&s, &["show", "prod", "--json"], ""),
        ] {
            assert!(
                !out.stdout.contains("s3cr3t") && !out.notes.iter().any(|n| n.contains("s3cr3t"))
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `set` / `unset` write only through the saver (the server's
    /// `EnvEdit` when one runs): with a saver that records and writes
    /// nothing, the store is untouched and the saver got the edit; a
    /// saver's refusal is exit 1 with its reason.
    #[test]
    fn edits_go_through_the_saver() {
        let (s, kv, dir) = fixture("profile-saver");
        let before = row(&kv, "dev");
        let seen: RefCell<Vec<(String, EnvEdit)>> = RefCell::new(Vec::new());
        let record = |p: &str, e: EnvEdit| {
            seen.borrow_mut().push((p.to_string(), e));
            Ok(EnvEdited::Set {
                section: "http".into(),
                key: "API_KEY".into(),
                secret: true,
                created: false,
            })
        };
        let mut r = "new\n".as_bytes();
        let out = run_verb_with(
            &s,
            "set",
            &words(&["DEV", "API_KEY"]),
            Stdin {
                tty: false,
                read: &mut r,
            },
            &record,
        );
        assert_eq!(out.code(), EXIT_OK, "{:?}", out.notes);
        assert_eq!(row(&kv, "dev"), before, "the dry run wrote nothing");
        assert_eq!(
            *seen.borrow(),
            [(
                "dev".to_string(),
                EnvEdit::Set {
                    section: None,
                    key: "API_KEY".into(),
                    value: "new".into(),
                    secret: None,
                }
            )]
        );
        let refuse =
            |_: &str, _: EnvEdit| -> Result<EnvEdited, String> { Err("server says no".into()) };
        let out = run_verb_with(
            &s,
            "unset",
            &words(&["dev", "API_KEY"]),
            Stdin {
                tty: false,
                read: &mut "".as_bytes(),
            },
            &refuse,
        );
        assert_eq!(out.code(), 1);
        assert_eq!(out.notes, ["profile unset: server says no"]);
        assert_eq!(row(&kv, "dev"), before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The help lists every verb, and the server log line names keys only.
    #[test]
    fn the_help_lists_every_verb_and_the_log_line_has_no_value() {
        let help = help_text();
        for (verb, usage) in VERBS {
            assert!(help.contains(usage.lines().next().unwrap()), "{verb}");
        }
        assert_eq!(
            edited_line(&EnvEdited::Unset {
                removed: vec![
                    ("env".into(), "A".into()),
                    ("http".into(), "B".into()),
                    ("http".into(), "C".into()),
                ]
            }),
            "unset http B, C; unset env A"
        );
    }

    /// `profile import` / `export` round-trip a profile through a file
    /// (both parts with `--all`); import defaults to `env`; a bad line is
    /// refused with its number and nothing is saved.
    #[test]
    fn import_export_round_trip() {
        let (s, dir) = store("profile-cli");
        let text = "# exported\nDB_URL=postgres://u@h/db\nexport API_TOKEN=\"t o k\"\nEMPTY=\n";
        let c = import_text(&s, "dev", Section::Env, text).unwrap();
        assert_eq!((c.added, c.replaced), (3, 0));
        let dev = s.load("dev").unwrap().unwrap();
        let own = |p: &kludge_storage::EnvProfile| {
            p.env
                .iter()
                .filter(|v| !kludge_storage::CLOUD_SEED_KEYS.contains(&v.key.as_str()))
                .count()
        };
        assert_eq!(
            (dev.http.len(), own(&dev)),
            (0, 3),
            "env by default (next to the seeded cloud keys)"
        );
        import_text(&s, "dev", Section::Http, "BASE_URL=http://x\n").unwrap();

        let all = export_text(&s, "dev", ExportPart::All).unwrap();
        assert!(
            all.starts_with("# [http]\nBASE_URL=http://x\n# [env]\n"),
            "{all}"
        );
        assert_eq!(
            export_text(&s, "dev", ExportPart::One(Section::Http)).unwrap(),
            "BASE_URL=http://x\n"
        );
        let file = dir.join("dev.env");
        std::fs::write(&file, &all).unwrap();
        let c = import_text(
            &s,
            "qa",
            Section::Env,
            &std::fs::read_to_string(&file).unwrap(),
        )
        .unwrap();
        assert_eq!(c.added, 4);
        let (qa, dev) = (
            s.load("qa").unwrap().unwrap(),
            s.load("dev").unwrap().unwrap(),
        );
        assert!(
            qa.same_vars(&dev),
            "file round trip is lossless, parts and secret flags included"
        );
        assert!(dev.get(Section::Env, "API_TOKEN").unwrap().secret);

        let before = s.load("dev").unwrap().unwrap();
        let err = import_text(&s, "dev", Section::Env, "A=1\nB=2\nNOEQUALS\n").unwrap_err();
        assert!(err.to_string().contains("line 3"), "{err}");
        assert_eq!(s.load("dev").unwrap().unwrap(), before, "nothing saved");
        assert!(import_text(&s, "../x", Section::Env, "A=1\n").is_err());
        assert!(export_text(&s, "nope", ExportPart::All).is_err());

        // Names are case-insensitive: `QA` is `qa` for import and export.
        import_text(&s, "QA", Section::Http, "EXTRA=1\n").unwrap();
        assert!(
            s.list().unwrap().iter().all(|n| n != "QA"),
            "no second profile"
        );
        assert_eq!(
            export_text(&s, "QA", ExportPart::One(Section::Http)).unwrap(),
            export_text(&s, "qa", ExportPart::One(Section::Http)).unwrap()
        );
        assert!(
            export_text(&s, "QA", ExportPart::One(Section::Http))
                .unwrap()
                .contains("EXTRA=1")
        );

        // A new profile is created by import.
        import_text(&s, "staging", Section::Env, "HOST=s\n").unwrap();
        let lines = list_lines(&s, "local").unwrap();
        assert!(lines[0].starts_with("PROFILE"));
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("local") && l.contains("([profiles] active)"))
        );
        assert!(lines.iter().any(|l| l.starts_with("staging")));
        let dev = lines.iter().find(|l| l.starts_with("dev ")).unwrap();
        // 2 http (BASE_URL, and EXTRA: the key the `QA` import created,
        // copied here empty), 3 + the 9 seeded cloud keys env, 2 secrets
        // (API_TOKEN and the empty CLOUD_PASSWORD).
        assert!(dev.contains("    2    12        2"), "{dev}");
        let d = s.load("dev").unwrap().unwrap();
        assert!(d.get(Section::Http, "EXTRA").unwrap().placeholder);
        assert!(
            s.load("staging")
                .unwrap()
                .unwrap()
                .get(Section::Http, "EXTRA")
                .is_none(),
            "a profile made after the key was created does not get it"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
