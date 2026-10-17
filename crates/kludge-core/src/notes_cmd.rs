//! `kludge notes import <dir> [--category-from-path] [--dry-run]` - a
//! folder of markdown (a OneNote export, an Obsidian vault) into the
//! Notes tab, with a per-file report. The import itself is
//! `kludge_tab_notes::import_dir` (the tab's `I` runs the same code).
//!
//! `kludge notes add --title <t> [--template decision] [--link
//! <repo:path#sym>]... [--tag <t>]... [--category <c>] [--body-file <f>|-]`
//! makes one note (K2; issei's way in): through the server when one runs
//! (`ClientMsg::NotesAdd`, so its resident model embeds), else the store
//! directly. `kludge_tab_notes::add_note` is the shared step.
//!
//! The repo hub notes (`kludge_tab_notes::hubs`) are made here too, after
//! an index run: [`materialise_hubs`] / [`hub_hook`].
//!
//! It writes the store directly, server or not: SQLite orders a second
//! process's writes on its busy timeout, and the notes need no
//! server-side reload beyond the Notes
//! list's `R` (each session reads the table when it lists it). Embedding
//! uses `[router.embeddings]` here, in this process.

use std::path::PathBuf;
use std::sync::Arc;

use color_eyre::eyre::eyre;
use kludge_agents::embeddings::EmbeddingClient;
use kludge_agents::index::Index;
use kludge_storage::{KvStore, VectorStore};
use kludge_tab_notes::{ImportOptions, NewNote, NoteStore, add_note, import_dir};

/// Run `kludge notes <args>`.
pub fn run(rt: tokio::runtime::Handle, args: &[String]) -> color_eyre::Result<()> {
    match args.first().map(String::as_str) {
        None | Some("--help") | Some("-h") | Some("help") => {
            print_help();
            Ok(())
        }
        // `kludge notes add --help` / `import -h`: the help, not an error.
        Some("import") | Some("add") if wants_help(&args[1..]) => {
            print_help();
            Ok(())
        }
        Some("import") => {
            let (dir, opts) = parse_import(&args[1..])?;
            import(rt, &dir, &opts)
        }
        Some("add") => {
            let draft = parse_add(&args[1..], &mut std::io::stdin().lock())?;
            add(rt, draft)
        }
        Some(other) => {
            print_help();
            Err(eyre!("notes: unknown subcommand `{other}` - see above"))
        }
    }
}

fn import(
    rt: tokio::runtime::Handle,
    dir: &std::path::Path,
    opts: &ImportOptions,
) -> color_eyre::Result<()> {
    let (config, warning) = crate::config_cmd::cli_config()?;
    if let Some(w) = warning {
        eprintln!("kludge: {w}");
    }
    let opened = crate::config_cmd::open_db()?;
    let embedder = Arc::new(kludge_agents::embeddings::EmbeddingClient::new(
        config.router.embeddings.clone(),
    ));
    let store = NoteStore::new(opened.kv.clone(), opened.vec.clone(), embedder, rt);
    let rep = import_dir(&store, dir, opts).map_err(|e| eyre!("notes import: {e}"))?;
    for l in rep.lines() {
        eprintln!("  {l}");
    }
    eprintln!("{}", rep.summary());
    if !opts.dry_run
        && crate::server::server_running()
        && !(rep.added.is_empty() && rep.updated.is_empty())
    {
        eprintln!("A server is running: R in the Notes list shows the new notes.");
    }
    Ok(())
}

/// `kludge notes add`: through the server when one runs, else here.
fn add(rt: tokio::runtime::Handle, draft: kludge_ipc::NoteDraft) -> color_eyre::Result<()> {
    let title = draft.title.clone();
    let id = if crate::server::server_running() {
        crate::client::notes_add(draft)?
    } else {
        let (config, warning) = crate::config_cmd::cli_config()?;
        if let Some(w) = warning {
            eprintln!("kludge: {w}");
        }
        let opened = crate::config_cmd::open_db()?;
        let embedder = Arc::new(EmbeddingClient::new(config.router.embeddings.clone()));
        add_with(
            opened.kv.clone(),
            opened.vec.clone(),
            embedder,
            rt,
            &config.notes,
            draft,
        )
        .map_err(|e| eyre!("notes add: {e}"))?
    };
    eprintln!("added note {title}");
    println!("{id}");
    Ok(())
}

/// The wire draft as the Notes tab's request.
fn new_note(d: kludge_ipc::NoteDraft) -> NewNote {
    NewNote {
        title: d.title,
        template: d.template,
        links: d.links,
        tags: d.tags,
        category: d.category,
        body: d.body,
    }
}

/// Make the note `draft` describes in the store (embedding with `embed`);
/// its id. Blocks: a thread, never a tokio task.
pub(crate) fn add_with(
    kv: Arc<dyn KvStore>,
    vec: Arc<dyn VectorStore>,
    embed: Arc<EmbeddingClient>,
    rt: tokio::runtime::Handle,
    cfg: &kludge_config::NotesConfig,
    draft: kludge_ipc::NoteDraft,
) -> Result<String, String> {
    let store = NoteStore::new(kv, vec, embed, rt);
    add_note(&store, &new_note(draft), cfg)
}

/// The repo hub notes from `index`'s `kg/repos` (`hubs::materialise`):
/// how many notes were written. Embeds: a worker or a control thread.
pub(crate) fn materialise_hubs(
    kv: Arc<dyn KvStore>,
    vec: Arc<dyn VectorStore>,
    embed: Arc<EmbeddingClient>,
    rt: tokio::runtime::Handle,
    index: &Index,
) -> usize {
    let hubs = index.hubs();
    if hubs.is_empty() {
        return 0;
    }
    let store = NoteStore::new(kv, vec, embed, rt);
    let n = kludge_tab_notes::hubs::materialise(&store, &hubs);
    if n > 0 {
        eprintln!("kludge: repo hubs: {n} note(s) written");
    }
    n
}

/// [`materialise_hubs`] as the hook every index run calls when it is done
/// (`IndexUpgrade::new`: the upgrade pass, the git watch, `!index`'s
/// worker, the CLI's `KgIndex`).
pub(crate) fn hub_hook(
    kv: Arc<dyn KvStore>,
    vec: Arc<dyn VectorStore>,
    embed: Arc<EmbeddingClient>,
    rt: tokio::runtime::Handle,
) -> crate::index_upgrade::RunHook {
    Arc::new(move |index: &Index| {
        materialise_hubs(kv.clone(), vec.clone(), embed.clone(), rt.clone(), index);
    })
}

/// The chat's `!design` decision-note writer: `add_note` with the
/// `decision` template over the store (the body replaces the template's
/// text). Embeds: the chat calls it on a worker.
pub(crate) fn decision_writer(
    kv: Arc<dyn KvStore>,
    vec: Arc<dyn VectorStore>,
    embed: Arc<EmbeddingClient>,
    rt: tokio::runtime::Handle,
) -> crate::chat::NoteWriter {
    Arc::new(
        move |title: &str,
              body: &str,
              links: &[String],
              tags: &[String],
              cfg: &kludge_config::NotesConfig| {
            let store = NoteStore::new(kv.clone(), vec.clone(), embed.clone(), rt.clone());
            let req = NewNote {
                title: title.to_string(),
                template: Some("decision".into()),
                links: links.to_vec(),
                tags: tags.to_vec(),
                category: None,
                body: Some(body.to_string()),
            };
            add_note(&store, &req, cfg)
        },
    )
}

/// A subcommand's first argument asks for the help text.
fn wants_help(rest: &[String]) -> bool {
    matches!(
        rest.first().map(String::as_str),
        Some("--help") | Some("-h") | Some("help")
    )
}

/// `--title <t> [--template <name>] [--link <l>]... [--tag <t>]...
/// [--category <c>] [--body-file <f>|-]` (`-` reads `stdin`).
fn parse_add(
    args: &[String],
    stdin: &mut dyn std::io::Read,
) -> color_eyre::Result<kludge_ipc::NoteDraft> {
    let mut d = kludge_ipc::NoteDraft::default();
    let mut it = args.iter();
    let value = |flag: &str, it: &mut std::slice::Iter<String>| {
        it.next()
            .cloned()
            .ok_or_else(|| eyre!("notes add: {flag} needs a value"))
    };
    while let Some(a) = it.next() {
        match a.as_str() {
            "--title" | "-t" => d.title = value(a, &mut it)?,
            "--template" => d.template = Some(value(a, &mut it)?),
            "--link" => d.links.push(
                value(a, &mut it)?
                    .trim_start_matches("[[")
                    .trim_end_matches("]]")
                    .to_string(),
            ),
            "--tag" => d.tags.push(value(a, &mut it)?),
            "--category" => d.category = Some(value(a, &mut it)?),
            "--body-file" => {
                let f = value(a, &mut it)?;
                let mut body = String::new();
                if f == "-" {
                    stdin.read_to_string(&mut body)?;
                } else {
                    body = std::fs::read_to_string(&f)
                        .map_err(|e| eyre!("notes add: --body-file {f}: {e}"))?;
                }
                d.body = Some(body);
            }
            s => return Err(eyre!("notes add: unknown argument `{s}`")),
        }
    }
    if d.title.trim().is_empty() {
        return Err(eyre!("notes add: needs --title"));
    }
    Ok(d)
}

/// `<dir> [--category-from-path] [--dry-run]`, the dir made absolute
/// against this process's cwd (the server's is not the user's).
fn parse_import(args: &[String]) -> color_eyre::Result<(PathBuf, ImportOptions)> {
    let mut dir = None;
    let mut opts = ImportOptions::default();
    for a in args {
        match a.as_str() {
            "--category-from-path" => opts.category_from_path = true,
            "--dry-run" | "-n" => opts.dry_run = true,
            s if s.starts_with('-') => return Err(eyre!("notes import: unknown flag `{s}`")),
            s if dir.is_none() => dir = Some(PathBuf::from(s)),
            s => return Err(eyre!("notes import: one folder only (also got `{s}`)")),
        }
    }
    let dir = dir.ok_or_else(|| eyre!("notes import: needs a folder"))?;
    let dir = if dir.is_absolute() {
        dir
    } else {
        std::env::current_dir()?.join(dir)
    };
    if !dir.is_dir() {
        return Err(eyre!("notes import: {} is not a folder", dir.display()));
    }
    Ok((dir, opts))
}

fn print_help() {
    eprintln!(
        "kludge notes - the Notes tab from the command line\n\
         \n\
         USAGE:\n  \
             kludge notes add --title <t> [--template decision] [--link <repo:path#sym>]...\n      \
                 [--tag <t>]... [--category <c>] [--body-file <f>|-]\n      \
                 One note; prints its id. --template decision fills the decision\n      \
                 template (yours, a template titled `decision`, else the built-in),\n      \
                 its {{{{links}}}} the --link targets; tagged decision and repo:<name>,\n      \
                 filed under [notes] decisions_category. --body-file replaces the\n      \
                 template's text (- reads stdin; the links are added under\n      \
                 ## Links). Through the server when one runs.\n  \
             kludge notes import <dir> [--category-from-path] [--dry-run]\n      \
                 Every .md / .markdown / .txt under <dir> (hidden entries skipped)\n      \
                 becomes a note: the title from front matter, else the first `# `\n      \
                 heading, else the file name; tags / category / pinned from front\n      \
                 matter (--category-from-path: a note without one takes its folder\n      \
                 path, a/b/c); images referenced by a relative path are attached;\n      \
                 [[links]] are kept; created / updated come from the file times.\n      \
                 A re-import updates the notes from the same files (never a second\n      \
                 copy) and skips unchanged ones. --dry-run reports, writes nothing.\n\
         \n\
         The report: `+` added, `~` updated, `-` skipped (with the reason), `!` a\n\
         warning (an image not found), then a summary line. The Notes list's `I`\n\
         runs the same import (with the category from the folder path)."
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_and_import_help_flags() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(wants_help(&a(&["--help"])));
        assert!(wants_help(&a(&["-h", "x"])));
        assert!(!wants_help(&a(&["--title", "t"])));
        assert!(!wants_help(&a(&[])));
    }

    #[test]
    fn import_args_parse() {
        let dir = std::env::temp_dir();
        let d = dir.to_string_lossy().into_owned();
        let (p, o) =
            parse_import(&[d.clone(), "--category-from-path".into(), "--dry-run".into()]).unwrap();
        assert_eq!(p, dir);
        assert!(o.category_from_path && o.dry_run);
        let (_, o) = parse_import(std::slice::from_ref(&d)).unwrap();
        assert!(!o.category_from_path && !o.dry_run);
        assert!(parse_import(&[]).is_err());
        assert!(parse_import(&[d.clone(), "--bad".into()]).is_err());
        assert!(parse_import(&[d.clone(), d]).is_err());
        assert!(parse_import(&["/no/such/kludge/dir".into()]).is_err());
    }

    fn args(s: &[&str]) -> Vec<String> {
        s.iter().map(|a| a.to_string()).collect()
    }

    #[test]
    fn add_args_parse() {
        let d = parse_add(
            &args(&[
                "--title",
                "Decision: retry",
                "--template",
                "decision",
                "--link",
                "kludge:src/a.rs#run",
                "--link",
                "[[web:src/b.ts]]",
                "--tag",
                "dap",
                "--category",
                "adr",
                "--body-file",
                "-",
            ]),
            &mut "the body\n".as_bytes(),
        )
        .unwrap();
        assert_eq!(d.title, "Decision: retry");
        assert_eq!(d.template.as_deref(), Some("decision"));
        assert_eq!(d.links, vec!["kludge:src/a.rs#run", "web:src/b.ts"]);
        assert_eq!(d.tags, vec!["dap"]);
        assert_eq!(d.category.as_deref(), Some("adr"));
        assert_eq!(d.body.as_deref(), Some("the body\n"));
        assert!(parse_add(&args(&["--tag", "x"]), &mut "".as_bytes()).is_err());
        assert!(parse_add(&args(&["--title"]), &mut "".as_bytes()).is_err());
        assert!(parse_add(&args(&["--title", "x", "--nope"]), &mut "".as_bytes()).is_err());
    }

    /// Plan section 5: `kludge notes add --template decision` against a
    /// temp store: the template filled, the tags, the category, the code
    /// link in `notes/code_links`.
    #[test]
    fn add_writes_a_decision_note_to_the_store() {
        let dir = std::env::temp_dir().join(format!("kludge-notes-add-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let rt = tokio::runtime::Runtime::new().unwrap();
        let db = Arc::new(kludge_storage::SqliteStore::open(dir.join("kludge.db")).unwrap());
        let embed = Arc::new(EmbeddingClient::with_fake_model(
            std::time::Duration::ZERO,
            std::time::Duration::ZERO,
        ));
        let draft = parse_add(
            &args(&[
                "--title",
                "Decision: one actor per adapter",
                "--template",
                "decision",
                "--link",
                "kludge:crates/kludge-dap/src/manager.rs#run_actor",
            ]),
            &mut "".as_bytes(),
        )
        .unwrap();
        let id = add_with(
            db.clone(),
            db.clone(),
            embed,
            rt.handle().clone(),
            &kludge_config::NotesConfig::default(),
            draft,
        )
        .unwrap();
        let rows = db.list(kludge_storage::NOTES_TABLE, 10).unwrap();
        let (_, p) = rows.iter().find(|(i, _)| *i == id).expect("the note");
        assert_eq!(p["title"], "Decision: one actor per adapter");
        assert_eq!(p["category"], "decisions");
        assert_eq!(p["tags"], serde_json::json!(["decision", "repo:kludge"]));
        let body = p["body_md"].as_str().unwrap();
        assert!(body.contains("## Options considered"), "{body}");
        assert!(body.contains("- [[kludge:crates/kludge-dap/src/manager.rs#run_actor]]"));
        let links = kludge_tab_api::code_links::rows_from(
            db.iter(kludge_tab_api::code_links::TABLE, 0, 100).unwrap(),
        );
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].refs[0].id, id);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
