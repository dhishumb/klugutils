//! `kludge db list | delete | drop | compact | clear-history |
//! clear-index | vacuum` - look after the store (`~/.kludge/kludge.db`,
//! one SQLite file).
//!
//! Reads (`list`, the counts a confirmation shows) go straight to the
//! database. Writes go through the running server when there is one
//! (`ClientMsg::DbOp` -> [`perform`]), so its open handles and every
//! session see them; without one they run here, on a directly opened
//! store. Every destructive command first prints what it will do and
//! then needs `--yes` (not a terminal) or a typed `y` (a terminal); a
//! `drop` of a table with rows needs the table's name typed instead
//! ([`confirm_needed`]). `config/docs` and `env/profiles` hold the
//! user's config and profiles: `drop` refuses them without `--force`,
//! and so does [`perform`] on the server side.
//!
//! `compact` hands the pages deleted rows freed back to the file system
//! (`PRAGMA incremental_vacuum` for one table, `VACUUM` - the file
//! rewritten - for all); deleted rows' bytes are zeroed at delete time
//! (`secure_delete`), so compaction only gives space back.

use std::io::{BufRead, IsTerminal, Write};
use std::sync::Arc;

use color_eyre::eyre::eyre;
use kludge_ipc::DbOp;
use kludge_storage::{
    CompactReport, DOCS_TABLE, ENV_HISTORY_TABLE, ENV_PROFILES_TABLE, HISTORY_TABLE, KvStore,
};

/// Tables `drop` refuses without `--force`: they hold the user's config.
pub(crate) const PROTECTED: [&str; 2] = [DOCS_TABLE, ENV_PROFILES_TABLE];

/// The HTTP tab's request log (keys: big-endian unix ms).
const HTTP_HISTORY_TABLE: &str = "http/history";

/// The coder index's tables are every table under these (the chunks and
/// their meta, the symbols, names, edges and version of 5.0).
const INDEX_PREFIXES: [&str; 2] = ["coder/index/", "kg/"];

/// Default `--keep` for `clear-history`.
pub(crate) const HISTORY_KEEP_DEFAULT: usize = 5;

/// What a command needs before it runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Confirm {
    /// Nothing: not destructive.
    No,
    /// `--yes`, or `y` typed at a terminal.
    Yes,
    /// `--yes`, or this exact text typed at a terminal.
    TypeName(String),
    /// Never (without a flag the op lacks).
    Refuse(String),
}

/// True for the tables `drop` protects.
pub(crate) fn is_protected(table: &str) -> bool {
    PROTECTED.contains(&table)
}

/// The confirmation `op` needs; `rows` is the table's row count (for
/// `drop`). Pure - the CLI's rules in one place.
pub(crate) fn confirm_needed(op: &DbOp, rows: usize) -> Confirm {
    match op {
        DbOp::Compact { .. } => Confirm::No,
        DbOp::Drop { table, force } if is_protected(table) && !force => Confirm::Refuse(format!(
            "`{table}` holds your {} - drop it with --force (export a bundle first: `kludge config bundle export`)",
            if table == DOCS_TABLE {
                "config documents"
            } else {
                "profiles"
            }
        )),
        DbOp::Drop { table, .. } if rows > 0 => Confirm::TypeName(table.clone()),
        DbOp::Drop { .. }
        | DbOp::Delete { .. }
        | DbOp::ClearHistory { .. }
        | DbOp::ClearIndex
        | DbOp::Vacuum => Confirm::Yes,
    }
}

/// Whether to go ahead: `yes` is `--yes`, `tty` whether stdin is a
/// terminal, `answer` what was typed there (asked only when needed).
pub(crate) fn confirmed(
    c: &Confirm,
    yes: bool,
    tty: bool,
    answer: impl FnOnce(&str) -> Option<String>,
) -> Result<bool, String> {
    let want = match c {
        Confirm::No => return Ok(true),
        Confirm::Refuse(why) => return Err(why.clone()),
        _ if yes => return Ok(true),
        _ if !tty => return Err("not a terminal: pass --yes to go ahead".into()),
        Confirm::Yes => "y",
        Confirm::TypeName(n) => n.as_str(),
    };
    let prompt = match c {
        Confirm::TypeName(n) => format!("type `{n}` to go ahead: "),
        _ => "go ahead? [y/N] ".to_string(),
    };
    let got = answer(&prompt).unwrap_or_default();
    let got = got.trim();
    Ok(got == want || (want == "y" && got.eq_ignore_ascii_case("yes")))
}

/// `1.2 KiB` / `3.4 MiB`.
pub(crate) fn human_bytes(b: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    let mut v = b as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{b} B")
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

/// `db list`: table, rows, size; then the total.
pub(crate) fn list_lines(kv: &dyn KvStore) -> Result<Vec<String>, String> {
    let stats = kv.tables_with_stats()?;
    let w = stats.iter().map(|t| t.name.len()).max().unwrap_or(5).max(5);
    let mut out = vec![format!("{:<w$}  {:>9}  {:>10}", "TABLE", "ROWS", "SIZE")];
    let (mut rows, mut bytes) = (0usize, 0u64);
    for t in &stats {
        rows += t.rows;
        bytes += t.bytes_on_disk.unwrap_or(0);
        let mark = if is_protected(&t.name) {
            "  (config)"
        } else {
            ""
        };
        out.push(format!(
            "{:<w$}  {:>9}  {:>10}{mark}",
            t.name,
            t.rows,
            t.bytes_on_disk
                .map(human_bytes)
                .unwrap_or_else(|| "-".into())
        ));
    }
    out.push(format!(
        "{:<w$}  {:>9}  {:>10}",
        format!("total ({} tables)", stats.len()),
        rows,
        human_bytes(bytes)
    ));
    let orphans = kv.orphans()?;
    if !orphans.is_empty() {
        out.push(format!(
            "{} leftover(s) of tables that are gone: {} (`kludge db vacuum`)",
            orphans.len(),
            orphans.join(", ")
        ));
    }
    Ok(out)
}

/// `db list`'s tail for the SQLite store: the full-text indexes (derived
/// from their tables, so not droppable) and the file's size.
pub(crate) fn file_lines(db: &kludge_storage::SqliteStore) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for (name, rows, bytes) in db.text_index_stats()? {
        out.push(format!(
            "{name}: {rows} row(s), {} of text (full-text index)",
            human_bytes(bytes)
        ));
    }
    if let Some(p) = db.path() {
        out.push(format!(
            "{}: {} on disk (with its write-ahead log)",
            p.display(),
            human_bytes(db.size_on_disk())
        ));
    }
    Ok(out)
}

fn history_groups(table: &str) -> bool {
    table != HTTP_HISTORY_TABLE
}

/// Per table, the keys of the rows to delete.
pub(crate) type Victims = Vec<(&'static str, Vec<Vec<u8>>)>;

/// The history rows `clear-history` would delete, per table: every row
/// beyond the newest `keep` per document / profile (keys `<name>/<ms>`),
/// or of the whole HTTP log (keys big-endian ms).
pub(crate) fn history_victims(
    kv: &dyn KvStore,
    which: Option<&str>,
    keep: usize,
) -> Result<Victims, String> {
    let tables: Vec<&'static str> = match which {
        None => vec![HISTORY_TABLE, ENV_HISTORY_TABLE, HTTP_HISTORY_TABLE],
        Some("config") => vec![HISTORY_TABLE],
        Some("profiles") => vec![ENV_HISTORY_TABLE],
        Some("http") => vec![HTTP_HISTORY_TABLE],
        Some(w) => return Err(format!("unknown history `{w}` (config, profiles or http)")),
    };
    let mut out = Vec::new();
    for t in tables {
        let mut keys = kv.iter_keys(t, 0, usize::MAX)?;
        let mut victims = Vec::new();
        if history_groups(t) {
            let mut groups: std::collections::BTreeMap<String, Vec<(u64, Vec<u8>)>> =
                Default::default();
            for k in keys {
                let s = String::from_utf8_lossy(&k).into_owned();
                let Some((name, ms)) = s.rsplit_once('/') else {
                    continue;
                };
                let Ok(ms) = ms.parse::<u64>() else { continue };
                groups.entry(name.to_string()).or_default().push((ms, k));
            }
            for (_, mut rows) in groups {
                rows.sort_by_key(|(ms, _)| std::cmp::Reverse(*ms));
                victims.extend(rows.into_iter().skip(keep).map(|(_, k)| k));
            }
        } else {
            keys.sort();
            let n = keys.len().saturating_sub(keep);
            victims.extend(keys.into_iter().take(n));
        }
        out.push((t, victims));
    }
    Ok(out)
}

fn index_tables(kv: &dyn KvStore) -> Result<Vec<String>, String> {
    Ok(kv
        .tables()?
        .into_iter()
        .filter(|t| {
            kludge_agents::index::INDEX_TABLES.contains(&t.as_str())
                || INDEX_PREFIXES.iter().any(|p| t.starts_with(p))
        })
        .collect())
}

fn compact_line(r: &CompactReport) -> String {
    match (r.bytes_before, r.bytes_after) {
        (Some(b), Some(a)) => format!(
            "compacted `{}`: {} -> {} ({} free page(s) released)",
            r.table,
            human_bytes(b),
            human_bytes(a),
            r.versions_removed
        ),
        _ => format!("compacted `{}`", r.table),
    }
}

/// What `op` will do, for the line printed before the confirmation.
pub(crate) fn describe(kv: &dyn KvStore, op: &DbOp) -> Result<String, String> {
    Ok(match op {
        DbOp::Delete {
            table,
            key,
            prefix: false,
        } => {
            format!("delete row `{key}` from `{table}`")
        }
        DbOp::Delete {
            table,
            key,
            prefix: true,
        } => {
            let n = kv
                .iter_keys(table, 0, usize::MAX)?
                .iter()
                .filter(|k| k.starts_with(key.as_bytes()))
                .count();
            format!("delete {n} row(s) whose key starts with `{key}` from `{table}`")
        }
        DbOp::Drop { table, .. } => {
            let rows = kv.len(table)?;
            format!("drop table `{table}` ({rows} row(s))")
        }
        DbOp::Compact { table: Some(t) } => format!("compact `{t}`"),
        DbOp::Compact { table: None } => "compact the database (VACUUM)".into(),
        DbOp::ClearHistory { which, keep } => {
            let v = history_victims(kv, which.as_deref(), *keep)?;
            let parts: Vec<String> = v
                .iter()
                .map(|(t, k)| format!("{} from `{t}`", k.len()))
                .collect();
            format!(
                "delete history rows beyond the newest {keep}: {}",
                parts.join(", ")
            )
        }
        DbOp::ClearIndex => {
            let ts = index_tables(kv)?;
            let rows: usize = ts.iter().map(|t| kv.len(t).unwrap_or(0)).sum();
            format!(
                "empty the coder index ({rows} row(s) in {}); `!index` rebuilds it",
                if ts.is_empty() {
                    "no tables".to_string()
                } else {
                    ts.join(", ")
                }
            )
        }
        DbOp::Vacuum => {
            let o = kv.orphans()?;
            format!(
                "remove {} leftover(s) of tables that are gone{}",
                o.len(),
                if o.is_empty() {
                    String::new()
                } else {
                    format!(": {}", o.join(", "))
                }
            )
        }
    })
}

/// Run `op` against `kv` and say what happened. The one place the
/// writes happen - the server's `DbOp` handler and the no-server CLI both
/// call it - so the protections hold whoever asks.
pub(crate) fn perform(kv: &dyn KvStore, op: &DbOp) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    // Stored cloud credentials removed (`kludge cloud logout`, a db
    // delete / drop): once they are gone, the sessions in this process
    // drop their copies.
    let creds = matches!(op, DbOp::Delete { table, .. } | DbOp::Drop { table, .. }
        if table == kludge_storage::CLOUD_CREDS_TABLE);
    match op {
        DbOp::Delete { table, key, prefix } => {
            let n = if *prefix {
                kv.delete_where_prefix(table, key.as_bytes())?
            } else {
                kv.delete_row(table, key.as_bytes())?
            };
            out.push(format!("deleted {n} row(s) from `{table}`"));
            if n > 0 {
                out.push(format!(
                    "the space comes back with `kludge db compact {table}`"
                ));
            }
        }
        DbOp::Drop { table, force } => {
            if let Confirm::Refuse(why) = confirm_needed(op, 0) {
                return Err(why);
            }
            let rows = kv.len(table)?;
            kv.drop_table(table)?;
            out.push(format!(
                "dropped `{table}` ({rows} row(s)){}",
                if *force { " (--force)" } else { "" }
            ));
        }
        DbOp::Compact { table: Some(t) } => out.push(compact_line(&kv.compact(t)?)),
        DbOp::Compact { table: None } => {
            let rs = kv.compact_all()?;
            let (b, a): (u64, u64) = rs.iter().fold((0, 0), |(b, a), r| {
                (
                    b + r.bytes_before.unwrap_or(0),
                    a + r.bytes_after.unwrap_or(0),
                )
            });
            for r in &rs {
                out.push(compact_line(r));
            }
            out.push(format!("total: {} -> {}", human_bytes(b), human_bytes(a)));
        }
        DbOp::ClearHistory { which, keep } => {
            for (t, keys) in history_victims(kv, which.as_deref(), *keep)? {
                for k in &keys {
                    kv.delete(t, k)?;
                }
                out.push(format!("`{t}`: deleted {} row(s)", keys.len()));
                if !keys.is_empty() {
                    out.push(compact_line(&kv.compact(t)?));
                }
            }
        }
        DbOp::ClearIndex => {
            for t in index_tables(kv)? {
                let rows = kv.len(&t)?;
                kv.clear(&t)?;
                out.push(format!("`{t}`: cleared {rows} row(s)"));
                out.push(compact_line(&kv.compact(&t)?));
            }
            if out.is_empty() {
                out.push("no coder index tables".into());
            }
        }
        DbOp::Vacuum => {
            let gone = kv.vacuum_orphans()?;
            out.push(format!("removed {} leftover(s)", gone.len()));
            out.extend(gone.into_iter().map(|n| format!("  {n}")));
        }
    }
    if creds {
        kludge_storage::bump_cloud_creds_generation();
    }
    Ok(out)
}

/// Split `--yes` / `--force` / `--prefix` / `--keep N` off `args`.
struct Flags {
    yes: bool,
    force: bool,
    prefix: bool,
    keep: usize,
    pos: Vec<String>,
}

fn flags(args: &[String]) -> color_eyre::Result<Flags> {
    let mut f = Flags {
        yes: false,
        force: false,
        prefix: false,
        keep: HISTORY_KEEP_DEFAULT,
        pos: Vec::new(),
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--yes" | "-y" => f.yes = true,
            "--force" => f.force = true,
            "--prefix" => f.prefix = true,
            "--keep" => {
                f.keep = it
                    .next()
                    .and_then(|n| n.parse().ok())
                    .ok_or_else(|| eyre!("db: --keep needs a number"))?
            }
            s if s.starts_with("--") => return Err(eyre!("db: unknown flag {s}")),
            _ => f.pos.push(a.clone()),
        }
    }
    Ok(f)
}

pub(crate) fn ask(prompt: &str) -> Option<String> {
    eprint!("{prompt}");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line).ok()?;
    Some(line)
}

/// Run `kludge db <args>`.
pub fn run(args: &[String]) -> color_eyre::Result<()> {
    let sub = args.first().map(String::as_str);
    if matches!(sub, None | Some("--help") | Some("-h") | Some("help")) {
        print_help();
        return Ok(());
    }
    if let Some(s) = sub
        && crate::migrate::is_restore_subcommand(s)
    {
        return crate::migrate::run_restore(&args[1..]);
    }
    let f = flags(&args[1..])?;
    let pos: Vec<&str> = f.pos.iter().map(String::as_str).collect();
    let op = match (sub, pos.as_slice()) {
        (Some("list"), []) => None,
        (Some("delete"), [table, key]) => Some(DbOp::Delete {
            table: table.to_string(),
            key: key.to_string(),
            prefix: f.prefix,
        }),
        (Some("drop"), [table]) => Some(DbOp::Drop {
            table: table.to_string(),
            force: f.force,
        }),
        (Some("compact"), rest) if rest.len() <= 1 => Some(DbOp::Compact {
            table: rest.first().map(|s| s.to_string()),
        }),
        (Some("clear-history"), rest) if rest.len() <= 1 => Some(DbOp::ClearHistory {
            which: rest.first().map(|s| s.to_string()),
            keep: f.keep,
        }),
        (Some("clear-index"), []) => Some(DbOp::ClearIndex),
        (Some("vacuum"), []) => Some(DbOp::Vacuum),
        _ => {
            print_help();
            return Err(eyre!("db: unknown or malformed subcommand - see above"));
        }
    };
    let opened = crate::config_cmd::open_db()?;
    let kv: Arc<dyn KvStore> = opened.kv.clone();
    let Some(op) = op else {
        for l in list_lines(&*kv).map_err(|e| eyre!(e))? {
            println!("{l}");
        }
        if let Some(db) = &opened.sqlite {
            for l in file_lines(db).map_err(|e| eyre!(e))? {
                println!("{l}");
            }
        }
        return Ok(());
    };
    let rows = match &op {
        DbOp::Drop { table, .. } => kv.len(table).map_err(|e| eyre!(e))?,
        _ => 0,
    };
    let need = confirm_needed(&op, rows);
    if need != Confirm::No {
        eprintln!("db: will {}", describe(&*kv, &op).map_err(|e| eyre!(e))?);
    }
    let tty = std::io::stdin().is_terminal();
    if !confirmed(&need, f.yes, tty, ask).map_err(|e| eyre!("db: {e}"))? {
        eprintln!("db: nothing done");
        return Ok(());
    }
    let lines = if crate::server::server_running() {
        drop(kv);
        drop(opened);
        crate::client::db_op(op)?
    } else {
        perform(&*kv, &op).map_err(|e| eyre!("db: {e}"))?
    };
    for l in lines {
        println!("{l}");
    }
    Ok(())
}

fn print_help() {
    eprintln!(
        "kludge db - look after the store (~/.kludge/kludge.db, $KLUDGE_DB_PATH)\n\
         \n\
         USAGE:\n  \
             kludge db list                        Tables: rows, bytes; the full-text\n                                        indexes; the file's size.\n  \
             kludge db delete <table> <key> [--prefix]\n                                        Delete a row (every row whose key starts\n                                        with <key>, with --prefix).\n  \
             kludge db drop <table> [--force]      Drop a table. A table with rows needs its\n                                        name typed; config/docs and env/profiles\n                                        need --force.\n  \
             kludge db compact [table]             Give the space deleted rows held back to\n                                        the file system (no table: VACUUM).\n  \
             kludge db clear-history [config|profiles|http] [--keep N]\n                                        Keep the newest N (5) history rows per\n                                        document / profile / of the HTTP log.\n  \
             kludge db clear-index                 Empty the coder index (`!index` rebuilds).\n  \
             kludge db vacuum                      Remove leftovers of tables that are gone.\n  \
             kludge db {restore}             Put an old-store backup back (see below).\n\
         \n\
         Destructive commands print what they will do, then need `y` typed (a\n\
         terminal) or --yes (a script). With a server running they run through\n\
         it, so every session sees the result.\n\
         \n\
         {restore_help}",
        restore = crate::migrate::restore_usage(),
        restore_help = crate::migrate::restore_help(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drop_op(t: &str, force: bool) -> DbOp {
        DbOp::Drop {
            table: t.into(),
            force,
        }
    }

    #[test]
    fn confirm_rules() {
        assert_eq!(
            confirm_needed(&DbOp::Compact { table: None }, 0),
            Confirm::No
        );
        assert_eq!(
            confirm_needed(
                &DbOp::Delete {
                    table: "t".into(),
                    key: "k".into(),
                    prefix: true
                },
                0
            ),
            Confirm::Yes
        );
        assert_eq!(confirm_needed(&drop_op("t", false), 0), Confirm::Yes);
        assert_eq!(
            confirm_needed(&drop_op("t", false), 3),
            Confirm::TypeName("t".into())
        );
        for t in PROTECTED {
            assert!(matches!(
                confirm_needed(&drop_op(t, false), 0),
                Confirm::Refuse(m) if m.contains("--force")
            ));
            assert_eq!(
                confirm_needed(&drop_op(t, true), 2),
                Confirm::TypeName(t.to_string()),
                "--force still wants the name typed"
            );
        }
        for op in [
            DbOp::ClearHistory {
                which: None,
                keep: 5,
            },
            DbOp::ClearIndex,
            DbOp::Vacuum,
        ] {
            assert_eq!(confirm_needed(&op, 0), Confirm::Yes);
        }
    }

    #[test]
    fn confirmation_answers() {
        let never = |_: &str| -> Option<String> { panic!("asked") };
        assert_eq!(confirmed(&Confirm::No, false, false, never), Ok(true));
        assert!(confirmed(&Confirm::Refuse("no".into()), true, true, never).is_err());
        assert_eq!(confirmed(&Confirm::Yes, true, false, never), Ok(true));
        assert_eq!(
            confirmed(&Confirm::TypeName("t".into()), true, false, never),
            Ok(true),
            "--yes answers every prompt"
        );
        assert!(
            confirmed(&Confirm::Yes, false, false, never)
                .unwrap_err()
                .contains("--yes"),
            "no terminal and no --yes: refused, nothing asked"
        );
        let say = |s: &'static str| move |_: &str| Some(format!("{s}\n"));
        assert_eq!(confirmed(&Confirm::Yes, false, true, say("y")), Ok(true));
        assert_eq!(confirmed(&Confirm::Yes, false, true, say("YES")), Ok(true));
        assert_eq!(confirmed(&Confirm::Yes, false, true, say("n")), Ok(false));
        assert_eq!(confirmed(&Confirm::Yes, false, true, say("")), Ok(false));
        let name = Confirm::TypeName("http/history".into());
        assert_eq!(confirmed(&name, false, true, say("y")), Ok(false));
        assert_eq!(confirmed(&name, false, true, say("http/history")), Ok(true));
    }

    fn kv(tag: &str) -> (Arc<dyn KvStore>, std::path::PathBuf) {
        crate::config_hub::tests::temp_store(tag)
    }

    #[test]
    fn perform_refuses_protected_drops_and_runs_the_rest() {
        let (kv, dir) = kv("db-perform");
        kv.put(DOCS_TABLE, b"config", b"[editor]\n").unwrap();
        kv.put("scratch", b"a/1", b"x").unwrap();
        kv.put("scratch", b"a/2", b"x").unwrap();
        kv.put("scratch", b"b/1", b"x").unwrap();
        assert!(
            perform(&*kv, &drop_op(DOCS_TABLE, false))
                .unwrap_err()
                .contains("--force")
        );
        assert_eq!(kv.len(DOCS_TABLE).unwrap(), 1, "still there");
        let d = describe(
            &*kv,
            &DbOp::Delete {
                table: "scratch".into(),
                key: "a/".into(),
                prefix: true,
            },
        )
        .unwrap();
        assert!(d.contains("delete 2 row(s)"), "{d}");
        let l = perform(
            &*kv,
            &DbOp::Delete {
                table: "scratch".into(),
                key: "a/".into(),
                prefix: true,
            },
        )
        .unwrap();
        assert_eq!(l[0], "deleted 2 row(s) from `scratch`");
        let l = perform(&*kv, &DbOp::Compact { table: None }).unwrap();
        assert!(l.last().unwrap().starts_with("total:"), "{l:?}");
        let l = perform(&*kv, &drop_op("scratch", false)).unwrap();
        assert_eq!(l[0], "dropped `scratch` (1 row(s))");
        assert!(!kv.tables().unwrap().contains(&"scratch".to_string()));
        let lines = list_lines(&*kv).unwrap();
        assert!(lines[0].starts_with("TABLE"));
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("config/docs") && l.ends_with("(config)"))
        );
        assert!(lines.iter().any(|l| l.starts_with("total (")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn clear_history_keeps_the_newest_n_per_document() {
        let (kv, dir) = kv("db-history");
        for ms in 1..=8u64 {
            kv.put(HISTORY_TABLE, format!("config/{ms}").as_bytes(), b"t")
                .unwrap();
        }
        for ms in 1..=3u64 {
            kv.put(HISTORY_TABLE, format!("profile:work/{ms}").as_bytes(), b"t")
                .unwrap();
        }
        for ms in 1..=7u64 {
            kv.put(HTTP_HISTORY_TABLE, &ms.to_be_bytes(), b"{}")
                .unwrap();
        }
        let op = DbOp::ClearHistory {
            which: None,
            keep: 5,
        };
        let d = describe(&*kv, &op).unwrap();
        assert!(d.contains("3 from `config/history`"), "{d}");
        assert!(d.contains("2 from `http/history`"), "{d}");
        perform(&*kv, &op).unwrap();
        let mut left: Vec<String> = kv
            .iter_keys(HISTORY_TABLE, 0, usize::MAX)
            .unwrap()
            .into_iter()
            .map(|k| String::from_utf8(k).unwrap())
            .collect();
        left.sort();
        assert_eq!(
            left,
            [
                "config/4",
                "config/5",
                "config/6",
                "config/7",
                "config/8",
                "profile:work/1",
                "profile:work/2",
                "profile:work/3"
            ]
        );
        let mut http = kv.iter_keys(HTTP_HISTORY_TABLE, 0, usize::MAX).unwrap();
        http.sort();
        assert_eq!(
            http.first().unwrap(),
            &3u64.to_be_bytes().to_vec(),
            "oldest two went"
        );
        assert_eq!(http.len(), 5);
        assert!(history_victims(&*kv, Some("bogus"), 5).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn bytes_read_as_people_write_them() {
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(1536), "1.5 KiB");
        assert_eq!(human_bytes(3 * 1024 * 1024), "3.0 MiB");
    }

    /// `clear-index` empties the 5.0 tables too (`kg/*`), and the
    /// full-text indexes over them go with them.
    #[test]
    fn clear_index_empties_the_kg_tables() {
        let dir = crate::search::test_dir("db-clear-kg");
        let db = Arc::new(kludge_storage::SqliteStore::open(dir.join("kludge.db")).unwrap());
        let ix = kludge_agents::index::Index::new(
            db.clone(),
            db.clone(),
            Arc::new(kludge_kg::HashEmbedder),
            Default::default(),
        );
        let root = crate::search::test_dir("db-clear-kg-repo");
        std::fs::write(
            root.join("a.py"),
            "def load_user(uid):\n    return uid\n\n\ndef main():\n    return load_user(1)\n",
        )
        .unwrap();
        std::fs::write(root.join("b.py"), "from a import load_user\nload_user(2)\n").unwrap();
        ix.index_repo(&root).unwrap();
        let kv: Arc<dyn KvStore> = db.clone();
        assert!(kv.len("kg/symbols").unwrap() > 0);
        let lines = perform(kv.as_ref(), &DbOp::ClearIndex).unwrap();
        for t in kludge_agents::index::INDEX_TABLES {
            assert_eq!(kv.len(t).unwrap_or(0), 0, "{t}: {lines:?}");
        }
        assert!(
            lines.iter().any(|l| l.starts_with("`kg/symbols`: cleared")),
            "{lines:?}"
        );
        let ts = kv.text_search().unwrap();
        assert!(ts.search("kg/symbols", "load_user", 5).unwrap().is_empty());
        assert!(ts.search("kg/chunks", "load_user", 5).unwrap().is_empty());
    }
}
