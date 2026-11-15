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
//! The quick-access verbs (`docs/plans/cli-quick-access.md` section 7;
//! `kl notes ls` is the subcommand, `kl notes` alone the tab) - `ls`,
//! `show`, `search [--related]`, `daily`, `links` - are read-only peeks
//! that follow the `cli_out` contract (data on stdout, messages on
//! stderr, `--json`, exit 0 / 1 / 2). Each is [`run_verb`] over a
//! [`NotesEnv`]: the store opened directly (no server needed), the config
//! read only when the verb needs it (`daily`: `[notes] templates`;
//! `search --related`: `[router.embeddings]`, which embeds the query in
//! this process like `kg search`). The rules are the tab's
//! (`kludge_tab_notes::cli`).
//!
//! `import` and `add` write the store directly, server or not: SQLite orders a second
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
use kludge_tab_notes::cli::{NoteRecord, TitleMatch};
use kludge_tab_notes::{ImportOptions, NewNote, NoteStore, add_note, import_dir};
use serde_json::json;

use crate::cli_out::{Args, Out, Usage, table};

/// Run `kludge notes <args>`.
pub fn run(rt: tokio::runtime::Handle, args: &[String]) -> color_eyre::Result<()> {
    match args.first().map(String::as_str) {
        None | Some("--help") | Some("-h") | Some("help") => {
            print_help();
            Ok(())
        }
        Some(verb) if is_verb(verb) && wants_help(&args[1..]) => {
            eprintln!("{}", usage_of(verb));
            Ok(())
        }
        Some(verb) if is_verb(verb) => {
            // A usage error answers before the store opens.
            let mut cmd = match parse_verb(verb, &args[1..]) {
                Ok(c) => c,
                Err(u) => return crate::cli_out::exit(usage(verb, u).emit()),
            };
            if let Err(out) = stdin_query(&mut cmd, &mut crate::stdin_query::RealStdin) {
                return crate::cli_out::exit(out.emit());
            }
            let env = NotesEnv::open(rt, &cmd)?;
            crate::cli_out::exit(exec(&env, cmd).emit())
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

/// The quick-access verbs and their usage lines (`kludge notes <verb>`'s
/// help on a usage error; `print_help` lists them all).
pub(crate) const VERBS: &[(&str, &str)] = &[
    (
        "ls",
        "kludge notes ls [--category c] [-n 20] [--json]\n\
         The notes, newest first: title  category  updated. --category keeps\n\
         one category and the ones under it; -n 0 lists every note.",
    ),
    (
        "show",
        "kludge notes show <title|id> [--raw] [--json]\n\
         One note, rendered for the terminal (80 columns when piped); --raw\n\
         prints the stored markdown. The title matches exactly, then as an id,\n\
         then in any case, then as a unique prefix; an ambiguous one lists the\n\
         candidates and exits 1.",
    ),
    (
        "search",
        "kludge notes search <query|-> [--related] [-n 20] [--json]\n\
         Full text (titles, bodies, tags; every word, best first): title  snippet.\n\
         --related is the vector search (embeds the query here, with\n\
         [router.embeddings]): score  title.",
    ),
    (
        "daily",
        "kludge notes daily [--raw] [--json]\n\
         Today's note (Daily/YYYY-MM-DD), or the `daily` template's text when\n\
         there is none yet (exit 1 when there is no template either).",
    ),
    (
        "links",
        "kludge notes links <title|id> [--json]\n\
         Who links a note: `back` rows (the linking note and line), then the\n\
         code links it makes (`code` rows, notes/code_links).",
    ),
];

fn is_verb(word: &str) -> bool {
    VERBS.iter().any(|(v, _)| *v == word)
}

/// Verb `verb`'s usage lines.
pub(crate) fn usage_of(verb: &str) -> &'static str {
    VERBS
        .iter()
        .find(|(v, _)| *v == verb)
        .map_or("", |(_, u)| u)
}

/// A usage error of `verb` (exit 2, its help on stderr).
fn usage(verb: &str, u: Usage) -> Out {
    Out::usage_error(usage_of(verb), format_args!("notes {verb}: {u}"))
}

/// A parsed quick-access verb.
#[derive(Debug, Clone, PartialEq)]
enum Verb {
    Ls {
        category: Option<String>,
        /// 0 = every note.
        n: usize,
    },
    Show {
        title: String,
        raw: bool,
    },
    Search {
        query: String,
        related: bool,
        n: usize,
    },
    Daily {
        raw: bool,
    },
    Links {
        title: String,
    },
}

/// A verb and `--json`.
#[derive(Debug, Clone, PartialEq)]
struct Cmd {
    verb: Verb,
    json: bool,
}

impl Cmd {
    /// It reads the config (`[notes] templates`, `[router.embeddings]`).
    fn needs_config(&self) -> bool {
        matches!(
            self.verb,
            Verb::Daily { .. } | Verb::Search { related: true, .. }
        )
    }
}

/// `search -`'s query from `input` (7.1, `stdin_query`), before the
/// store opens.
fn stdin_query(
    cmd: &mut Cmd,
    input: &mut dyn crate::stdin_query::QueryInput,
) -> Result<(), Out> {
    match &mut cmd.verb {
        Verb::Search { query, .. } => crate::stdin_query::resolve(query, input),
        _ => Ok(()),
    }
}

/// `kludge notes <verb> <args>` parsed (pure). A title or a query is
/// every positional joined by a space (`kl notes show Meeting notes`).
fn parse_verb(verb: &str, args: &[String]) -> Result<Cmd, Usage> {
    let mut a = Args::new(args);
    // `--profile` is accepted like every verb's; notes have none.
    let json = a.common()?.json;
    let words = |a: Args| -> Result<String, Usage> { Ok(a.positionals(1, usize::MAX)?.join(" ")) };
    let verb = match verb {
        "ls" => {
            let category = a.value(&["--category", "-c"])?;
            let n = a.number(&["-n", "--limit"], 20)?;
            a.positionals(0, 0)?;
            Verb::Ls { category, n }
        }
        "show" => Verb::Show {
            raw: a.flag(&["--raw"]),
            title: words(a)?,
        },
        "search" => {
            let related = a.flag(&["--related"]);
            let n = a.number(&["-n", "--limit"], 20)?;
            Verb::Search {
                // 7.1: `-` alone reads the query from stdin.
                query: crate::stdin_query::query_words(&a.positionals(1, usize::MAX)?)?,
                related,
                n,
            }
        }
        "daily" => {
            let raw = a.flag(&["--raw"]);
            a.positionals(0, 0)?;
            Verb::Daily { raw }
        }
        "links" => Verb::Links { title: words(a)? },
        other => return Err(Usage(format!("unknown verb `{other}`"))),
    };
    Ok(Cmd { verb, json })
}

/// What a verb runs against: the store, `[notes] templates`, an embedder
/// (only for `search --related`), the width to render at and the time.
pub(crate) struct NotesEnv {
    pub kv: Arc<dyn KvStore>,
    pub vec: Arc<dyn VectorStore>,
    pub rt: tokio::runtime::Handle,
    /// `[notes] templates` (the `daily` template's category).
    pub templates: String,
    pub embedder: Option<Arc<EmbeddingClient>>,
    /// Columns a note renders at: the terminal's, 80 when piped.
    pub width: usize,
    /// Unix seconds: "today" for `daily`.
    pub now: i64,
}

impl NotesEnv {
    /// The store opened here (no server needed); the config only when
    /// `cmd` reads it, an embedder only for `search --related`.
    fn open(rt: tokio::runtime::Handle, cmd: &Cmd) -> color_eyre::Result<Self> {
        let opened = crate::config_cmd::open_db()?;
        let mut templates = kludge_config::NotesConfig::default().templates;
        let mut embedder = None;
        if cmd.needs_config() {
            let store = kludge_storage::ConfigStore::new(opened.kv.clone());
            let snap =
                crate::config_hub::load_snapshot(&store, &crate::config_hub::Overrides::from_env());
            templates = snap.config.notes.templates.clone();
            if matches!(cmd.verb, Verb::Search { related: true, .. }) {
                embedder = Some(Arc::new(EmbeddingClient::new(
                    snap.config.router.embeddings.clone(),
                )));
            }
        }
        let width = if crate::cli_out::stdout_is_tty() {
            crossterm::terminal::size().map_or(80, |(w, _)| usize::from(w))
        } else {
            80
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        Ok(Self {
            kv: opened.kv.clone(),
            vec: opened.vec.clone(),
            rt,
            templates,
            embedder,
            width,
            now,
        })
    }
}

/// `kludge notes <verb> <args>` over `env`: parsed, run, printed into an
/// [`Out`] (a usage error is exit 2 with the verb's help). `run` does the
/// same in two steps, so a usage error answers before the store opens.
#[cfg(test)]
pub(crate) fn run_verb(env: &NotesEnv, args: &[String]) -> Out {
    let verb = args.first().map(String::as_str).unwrap_or("");
    match parse_verb(verb, args.get(1..).unwrap_or(&[])) {
        Ok(cmd) => exec(env, cmd),
        Err(u) => usage(verb, u),
    }
}

/// `s`, ending in a newline (unless empty).
fn with_newline(mut s: String) -> String {
    if !s.is_empty() && !s.ends_with('\n') {
        s.push('\n');
    }
    s
}

/// `markdown` laid out for `width` columns, as plain text.
fn rendered(markdown: &str, width: usize) -> String {
    let r = kludge_buffer::markdown::layout(markdown, width);
    let mut out = String::new();
    for row in r.text.split('\n') {
        out.push_str(row.trim_end());
        out.push('\n');
    }
    out
}

/// The note `arg` names, or the failure: not found, or the candidates
/// of an ambiguous title (on stderr, exit 1).
fn resolve<'a>(notes: &'a [NoteRecord], verb: &str, arg: &str) -> Result<&'a NoteRecord, Out> {
    match kludge_tab_notes::cli::find_note(notes, arg) {
        TitleMatch::One(i) => Ok(&notes[i]),
        TitleMatch::NotFound => Err(Out::failure(format!("notes {verb}: no note `{arg}`"))),
        TitleMatch::Ambiguous(ix) => {
            let mut out = Out::failure(format!(
                "notes {verb}: `{arg}` matches {} notes - name one (a title or an id):",
                ix.len()
            ));
            out.value = json!({
                "candidates": ix.iter().map(|&i| json!({"id": notes[i].id, "title": notes[i].title})).collect::<Vec<_>>(),
            });
            for &i in &ix {
                out = out.note(format!("  {}  ({})", notes[i].title, notes[i].id));
            }
            Err(out)
        }
    }
}

/// Run a parsed verb.
fn exec(env: &NotesEnv, cmd: Cmd) -> Out {
    use kludge_tab_notes::cli;
    let json = cmd.json;
    let notes = cli::all_notes(&*env.vec);
    match cmd.verb {
        Verb::Ls { category, n } => {
            let rows: Vec<&NoteRecord> = notes
                .iter()
                .filter(|r| {
                    category
                        .as_deref()
                        .is_none_or(|c| cli::in_category(&r.category, c))
                })
                .take(if n == 0 { usize::MAX } else { n })
                .collect();
            let text = table(
                &rows
                    .iter()
                    .map(|r| {
                        vec![
                            r.title.clone(),
                            r.category.clone(),
                            cli::local_time(r.updated_at),
                        ]
                    })
                    .collect::<Vec<_>>(),
            );
            let value = json!(
                rows.iter()
                    .map(|r| json!({
                        "id": r.id,
                        "title": r.title,
                        "category": r.category,
                        "tags": r.tags,
                        "pinned": r.pinned,
                        "created_at": r.created_at,
                        "updated_at": r.updated_at,
                        "updated": cli::local_time(r.updated_at),
                    }))
                    .collect::<Vec<_>>()
            );
            let out = Out::data(json, value, text);
            match (rows.is_empty(), category) {
                (false, _) => out,
                (true, Some(c)) => out.note(format!("notes ls: no notes in category `{c}`")),
                (true, None) => out.note("notes ls: no notes"),
            }
        }
        Verb::Show { title, raw } => match resolve(&notes, "show", &title) {
            Err(out) => out,
            Ok(r) => {
                let text = if raw {
                    with_newline(r.body_md.clone())
                } else {
                    rendered(&r.document(), env.width)
                };
                Out::data(json, json!(r), text)
            }
        },
        Verb::Search { query, related, n } => {
            if related {
                related_out(env, &query, n, json)
            } else {
                match cli::search(&*env.kv, &notes, &query, n) {
                    Err(e) => Out::failure(format!("notes search: {e}")),
                    Ok(hits) => {
                        let text = table(
                            &hits
                                .iter()
                                .map(|h| vec![h.title.clone(), h.snippet.clone()])
                                .collect::<Vec<_>>(),
                        );
                        let empty = hits.is_empty();
                        let out = Out::data(json, json!(hits), text);
                        if empty {
                            out.note(format!("notes search: nothing matches `{query}`"))
                        } else {
                            out
                        }
                    }
                }
            }
        }
        Verb::Daily { raw } => match cli::daily(&notes, &env.templates, env.now) {
            None => Out::failure(format!(
                "notes daily: no note for {} yet, and no `daily` template in the `{}` category",
                cli::local_time(env.now).get(..10).unwrap_or_default(),
                env.templates
            )),
            Some(d) => {
                let text = if raw {
                    with_newline(d.body_md.clone())
                } else {
                    rendered(&cli::document(&d.title, &d.body_md), env.width)
                };
                let out = Out::data(json, json!(d), text);
                if d.from_template {
                    out.note(format!(
                        "notes daily: no note for {} yet - the `daily` template's text \
                         (<leader> d in the Notes tab makes it)",
                        d.title
                    ))
                } else {
                    out
                }
            }
        },
        Verb::Links { title } => match resolve(&notes, "links", &title) {
            Err(out) => out,
            Ok(r) => {
                let back = cli::backlinks(&notes, r);
                let code = cli::code_links_of(&*env.kv, &r.id);
                let mut rows: Vec<Vec<String>> = back
                    .iter()
                    .map(|b| {
                        vec![
                            "back".into(),
                            b.source_title.clone(),
                            format!("line {}", b.line),
                            b.text.clone(),
                        ]
                    })
                    .collect();
                rows.extend(code.iter().map(|c| {
                    vec![
                        "code".into(),
                        c.target(),
                        format!("line {}", c.line),
                        String::new(),
                    ]
                }));
                let value = json!({
                    "id": r.id,
                    "title": r.title,
                    "backlinks": back,
                    "code_links": code,
                });
                let out = Out::data(json, value, table(&rows));
                if rows.is_empty() {
                    out.note(format!(
                        "notes links: no note links `{}` and it links no code",
                        r.title
                    ))
                } else {
                    out
                }
            }
        },
    }
}

/// `search --related`: the query embedded here (the notes' model), then
/// the nearest notes. When the vector half fails - no embedder, the
/// model missing or down, the notes another dimension, the table busy
/// re-embedding - the full-text hits answer instead (`fts_notes`, any
/// word of the query): the same rows, `"vectors": false` on each in
/// JSON, `text` in the score column, and `kludge: vectors unavailable:
/// <reason>; text matches only` on stderr, exit 0. Exit 1 only when the
/// text side finds nothing either.
fn related_out(env: &NotesEnv, query: &str, n: usize, json: bool) -> Out {
    let hits = (|| {
        let embedder = env.embedder.clone().ok_or("no embedder".to_string())?;
        if let Some(why) = embedder.unavailable_reason() {
            return Err(why);
        }
        let q = query.to_string();
        let v = env
            .rt
            .block_on(async move { embedder.embed(&q).await })
            .map_err(|e| format!("embed: {e}"))?;
        kludge_tab_notes::cli::related(&*env.vec, &v, n)
    })();
    match hits {
        Ok(hits) => {
            let text = table(
                &hits
                    .iter()
                    .map(|h| vec![format!("{:.3}", h.score), h.title.clone()])
                    .collect::<Vec<_>>(),
            );
            Out::data(json, json!(hits), text)
        }
        Err(why) => {
            let hits = related_text_fallback(env, query, n);
            if hits.is_empty() {
                return Out::failure(format!(
                    "notes search --related: {why}; and nothing matches `{query}` in the text"
                ));
            }
            let text = table(
                &hits
                    .iter()
                    .map(|h| vec!["text".to_string(), h.title.clone()])
                    .collect::<Vec<_>>(),
            );
            let rows: Vec<serde_json::Value> = hits
                .iter()
                .map(|h| {
                    let mut v = json!(h);
                    v["vectors"] = json!(false);
                    v
                })
                .collect();
            Out::data(json, serde_json::Value::Array(rows), text).note(format!(
                "kludge: {}",
                kludge_kg::vectors_unavailable_line(&why)
            ))
        }
    }
}

/// `--related`'s fallback: the notes matching any word of `query` worth
/// matching (`fts_notes`, BM25 order), as related rows scored 0.
fn related_text_fallback(
    env: &NotesEnv,
    query: &str,
    n: usize,
) -> Vec<kludge_tab_notes::cli::RelatedMatch> {
    let Some(ts) = env.kv.text_search() else {
        return Vec::new();
    };
    let terms = kludge_kg::text_terms(query);
    if terms.is_empty() || n == 0 {
        return Vec::new();
    }
    ts.search_any(kludge_storage::NOTES_TABLE, &terms, n)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|t| {
            let v = env
                .kv
                .get(kludge_storage::NOTES_TABLE, t.id.as_bytes())
                .ok()
                .flatten()?;
            let p: serde_json::Value = serde_json::from_slice(&v).ok()?;
            let field = |k: &str| p.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
            Some(kludge_tab_notes::cli::RelatedMatch {
                id: t.id,
                title: field("title"),
                category: field("category"),
                score: 0.0,
            })
        })
        .collect()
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
    eprintln!("{}", help_text());
}

/// `kludge notes --help`: add and import, then the quick-access verbs.
fn help_text() -> String {
    let mut verbs = String::from(
        "\n\nQUICK ACCESS (`kl notes <verb>`; `kl notes` alone opens the tab). Read-only;\n\
         data goes to stdout, messages to stderr; --json on every verb; exit 0 ok,\n\
         1 failed (no such note, an ambiguous title), 2 usage:",
    );
    for (_, u) in VERBS {
        for line in u.lines() {
            let indent = if line.starts_with("kludge notes") {
                "  "
            } else {
                "      "
            };
            verbs.push('\n');
            verbs.push_str(indent);
            verbs.push_str(line);
        }
    }
    format!("{}{verbs}", import_add_help())
}

fn import_add_help() -> String {
    format!(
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
    )
}

#[cfg(test)]
pub(crate) mod tests {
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

    /// A temp SQLite store with five notes (the fake embedding model), the
    /// last one made by `add_note` so `notes/code_links` is the tab's own
    /// build: `Decision: retries` (newest, links `[[Sourdough|bread]]` and
    /// `[[kludge:src/a.rs#run]]`), `Meeting notes` (work, links
    /// `[[Sourdough]]` on line 3), `Meeting agenda` (work/q4), `Sourdough`
    /// (kitchen), `daily` (templates).
    pub(crate) struct Fixture {
        dir: PathBuf,
        pub env: NotesEnv,
        embed: Arc<EmbeddingClient>,
    }

    impl Fixture {
        pub(crate) fn new() -> Self {
            use std::sync::atomic::{AtomicUsize, Ordering};
            static N: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "kludge-notes-cli-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::SeqCst)
            ));
            let _ = std::fs::remove_dir_all(&dir);
            let db = Arc::new(kludge_storage::SqliteStore::open(dir.join("kludge.db")).unwrap());
            let rt = crate::app::test_support::runtime();
            let embed = Arc::new(EmbeddingClient::with_fake_model(
                std::time::Duration::ZERO,
                std::time::Duration::ZERO,
            ));
            let f = Self {
                dir,
                env: NotesEnv {
                    kv: db.clone(),
                    vec: db.clone(),
                    rt: rt.clone(),
                    templates: "templates".into(),
                    embedder: Some(embed.clone()),
                    width: 80,
                    // 2026-10-09 12:00 UTC: the same local date in most zones.
                    now: 1_791_547_200,
                },
                embed: embed.clone(),
            };
            f.put(
                "n1",
                "Meeting notes",
                "Agenda for the week\n\nsee [[Sourdough]] for lunch",
                "work",
                300,
            );
            f.put("n2", "Meeting agenda", "quarterly planning", "work/q4", 200);
            f.put(
                "n3",
                "Sourdough",
                "feed the starter with rye flour",
                "kitchen",
                100,
            );
            f.put("n4", "daily", "## Plan for {{date}}", "templates", 50);
            let store = NoteStore::new(db.clone(), db, embed, rt);
            let req = NewNote {
                title: "Decision: retries".into(),
                template: None,
                links: vec!["kludge:src/a.rs#run".into()],
                tags: Vec::new(),
                category: None,
                body: Some("Retries are capped. See [[Sourdough|bread]]".into()),
            };
            add_note(&store, &req, &kludge_config::NotesConfig::default()).unwrap();
            f
        }

        /// One note row, embedded with the fixture's model.
        pub(crate) fn put(&self, id: &str, title: &str, body: &str, category: &str, at: i64) {
            let text = format!("{title}\n{body}");
            let e = self.embed.clone();
            let embedding = self
                .env
                .rt
                .block_on(async move { e.embed(&text).await })
                .unwrap();
            let payload = json!({
                "title": title, "body_md": body, "tags": [], "pinned": false,
                "attachments": [], "category": category,
                "created_at": at, "updated_at": at,
            });
            self.env
                .vec
                .upsert(
                    kludge_storage::NOTES_TABLE,
                    &[kludge_storage::VectorRow {
                        id: id.into(),
                        embedding,
                        payload,
                    }],
                )
                .unwrap();
        }

        pub(crate) fn run(&self, v: &[&str]) -> Out {
            run_verb(&self.env, &args(v))
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn titles(out: &Out) -> Vec<String> {
        out.value
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["title"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn search_takes_its_query_on_stdin() {
        use crate::stdin_query::tests::Piped;
        let p = |v: &[&str]| parse_verb(v[0], &args(&v[1..]));
        let mut cmd = p(&["search", "-", "--json"]).unwrap();
        stdin_query(&mut cmd, &mut Piped::new("rye flour\n")).unwrap();
        assert_eq!(
            cmd.verb,
            Verb::Search {
                query: "rye flour".into(),
                related: false,
                n: 20
            }
        );
        assert!(cmd.json);
        assert_eq!(
            p(&["search", "rye", "-"]).unwrap_err().0,
            crate::stdin_query::DASH_NOT_ALONE
        );
        let mut cmd = p(&["search", "-"]).unwrap();
        let out = stdin_query(&mut cmd, &mut Piped::new("\n")).unwrap_err();
        assert_eq!((out.code(), out.notes[0].as_str()), (2, crate::stdin_query::QUERY_EMPTY));
        // Other verbs never read stdin.
        let mut show = p(&["show", "-"]).unwrap();
        let mut input = Piped::new("x");
        stdin_query(&mut show, &mut input).unwrap();
        assert_eq!(input.reads, 0);
    }

    #[test]
    fn the_verbs_parse() {
        let p = |v: &[&str]| parse_verb(v[0], &args(&v[1..]));
        assert_eq!(
            p(&["ls", "--category", "work", "-n", "5", "--json"]).unwrap(),
            Cmd {
                verb: Verb::Ls {
                    category: Some("work".into()),
                    n: 5
                },
                json: true
            }
        );
        assert_eq!(
            p(&["show", "Meeting", "notes", "--raw"]).unwrap().verb,
            Verb::Show {
                title: "Meeting notes".into(),
                raw: true
            }
        );
        assert_eq!(
            p(&["search", "rye", "flour", "--related", "-n", "3"])
                .unwrap()
                .verb,
            Verb::Search {
                query: "rye flour".into(),
                related: true,
                n: 3
            }
        );
        assert_eq!(p(&["daily"]).unwrap().verb, Verb::Daily { raw: false });
        assert_eq!(
            p(&["links", "Sourdough"]).unwrap().verb,
            Verb::Links {
                title: "Sourdough".into()
            }
        );
        assert!(p(&["daily", "x"]).is_err());
        assert!(p(&["ls", "x"]).is_err());
        assert!(p(&["show"]).is_err());
        assert!(p(&["search", "--nope", "x"]).is_err());
        assert!(p(&["ls", "-n", "many"]).is_err());
        assert!(p(&["search", "x", "--related"]).unwrap().needs_config());
        assert!(!p(&["search", "x"]).unwrap().needs_config());
        assert!(p(&["daily"]).unwrap().needs_config());
        assert!(!p(&["ls"]).unwrap().needs_config());
    }

    /// Plan test (Notes): `notes ls` is newest first, `--category` keeps a
    /// category and the ones under it, `-n` caps.
    #[test]
    fn ls_order_and_category() {
        let f = Fixture::new();
        let out = f.run(&["ls", "--json"]);
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        assert_eq!(
            titles(&out),
            [
                "Decision: retries",
                "Meeting notes",
                "Meeting agenda",
                "Sourdough",
                "daily"
            ]
        );
        let out = f.run(&["ls", "--category", "Work"]);
        assert_eq!(titles(&out), ["Meeting notes", "Meeting agenda"]);
        let first = out.stdout.lines().next().unwrap();
        assert!(first.starts_with("Meeting notes   work  "), "{first}");
        assert_eq!(f.run(&["ls", "-n", "2"]).stdout.lines().count(), 2);
        let none = f.run(&["ls", "--category", "nope"]);
        assert_eq!((none.code(), none.stdout.as_str()), (0, ""));
        assert!(none.notes[0].contains("no notes in category `nope`"));
    }

    /// Plan test (Notes): `notes show` by exact, case-insensitive and
    /// prefix title (and by id); an ambiguous prefix exits 1 listing both;
    /// `--raw` is the stored markdown.
    #[test]
    fn show_by_title_case_prefix_and_raw() {
        let f = Fixture::new();
        for arg in ["Sourdough", "sourDOUGH", "Sour", "n3"] {
            let out = f.run(&["show", arg, "--json"]);
            assert_eq!(out.code(), 0, "{arg}: {:?}", out.notes);
            assert_eq!(out.value["id"], "n3", "{arg}");
        }
        let out = f.run(&["show", "Meeting", "notes"]);
        assert_eq!(out.code(), 0);
        assert!(out.stdout.starts_with("Meeting notes\n="), "{}", out.stdout);
        assert!(out.stdout.contains("see [[Sourdough]] for lunch"));
        let out = f.run(&["show", "Mee"]);
        assert_eq!(out.code(), 1);
        assert!(out.stdout.is_empty());
        let err = out.notes.join("\n");
        assert!(err.contains("`Mee` matches 2 notes"), "{err}");
        assert!(err.contains("Meeting agenda  (n2)") && err.contains("Meeting notes  (n1)"));
        assert_eq!(out.value["candidates"].as_array().unwrap().len(), 2);
        let raw = f.run(&["show", "Sourdough", "--raw"]);
        assert_eq!(raw.stdout, "feed the starter with rye flour\n");
        let none = f.run(&["show", "zzz"]);
        assert_eq!(none.code(), 1);
        assert!(none.notes[0].contains("no note `zzz`"));
    }

    /// Plan test (Notes): `notes search` finds a word from a body
    /// (`fts_notes`); `--related` ranks the nearest note first.
    #[test]
    fn search_full_text_and_related() {
        let f = Fixture::new();
        let out = f.run(&["search", "rye", "--json"]);
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        assert_eq!(titles(&out), ["Sourdough"]);
        let text = f.run(&["search", "rye"]).stdout;
        assert!(text.starts_with("Sourdough  "), "{text}");
        assert!(text.contains("[rye]"), "{text}");
        let none = f.run(&["search", "zzzz"]);
        assert_eq!((none.code(), none.stdout.as_str()), (0, ""));
        let rel = f.run(&[
            "search",
            "Sourdough\nfeed the starter with rye flour",
            "--related",
            "--json",
        ]);
        assert_eq!(rel.code(), 0, "{:?}", rel.notes);
        assert_eq!(titles(&rel)[0], "Sourdough");
        assert!(rel.value[0]["score"].as_f64().unwrap() > 0.99);
    }

    /// `--related` when the vector half fails - the notes another
    /// dimension, the embedder down, the table busy re-embedding: the
    /// full-text hits (any word), `"vectors": false` on each row, `text`
    /// in the score column, one `kludge: vectors unavailable: ...` line,
    /// exit 0; nothing on the text side either: exit 1.
    #[test]
    fn related_falls_back_to_the_text_hits() {
        let mut f = Fixture::new();
        let q = "how do I feed the rye starter";
        // Another dimension: the store's reason.
        f.env.embedder = Some(Arc::new(EmbeddingClient::with_fake_model_named(
            "bge-small-en-v1.5",
            3,
        )));
        let out = f.run(&["search", q, "--related", "--json"]);
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        assert_eq!(titles(&out)[0], "Sourdough");
        assert!(
            out.value
                .as_array()
                .unwrap()
                .iter()
                .all(|r| r["vectors"] == false)
        );
        assert_eq!(out.notes.len(), 1, "{:?}", out.notes);
        assert!(
            out.notes[0]
                .starts_with("kludge: vectors unavailable: sqlite search: `notes/items` holds ")
                && out.notes[0].ends_with("the query has 3; text matches only"),
            "{:?}",
            out.notes
        );
        let text = f.run(&["search", q, "--related"]);
        assert!(
            text.stdout.starts_with("text  Sourdough"),
            "{}",
            text.stdout
        );
        // The embedder down (disabled): its reason.
        f.env.embedder = Some(Arc::new(EmbeddingClient::new(
            kludge_config::EmbeddingsConfig {
                backend: kludge_config::EmbeddingBackend::Disabled,
                ..Default::default()
            },
        )));
        let out = f.run(&["search", q, "--related", "--json"]);
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        assert_eq!(titles(&out)[0], "Sourdough");
        assert!(
            out.notes[0].starts_with("kludge: vectors unavailable: ")
                && out.notes[0].ends_with("; text matches only"),
            "{:?}",
            out.notes
        );
        // The table busy re-embedding (the working model again).
        f.env.embedder = Some(f.embed.clone());
        f.env.vec.set_busy(
            kludge_storage::NOTES_TABLE,
            Some("re-embedding for bge-small-en-v1.5: 1/5".into()),
        );
        let out = f.run(&["search", q, "--related", "--json"]);
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        assert_eq!(titles(&out)[0], "Sourdough");
        assert_eq!(
            out.notes,
            vec![
                "kludge: vectors unavailable: re-embedding for bge-small-en-v1.5: 1/5; \
                 text matches only"
                    .to_string()
            ]
        );
        // Nothing the text side knows either: the failure, exit 1.
        let none = f.run(&["search", "zebra quokka", "--related"]);
        assert_eq!(none.code(), 1);
        assert_eq!(
            none.notes,
            vec![
                "notes search --related: re-embedding for bge-small-en-v1.5: 1/5; and nothing \
                 matches `zebra quokka` in the text"
                    .to_string()
            ]
        );
        f.env.vec.set_busy(kludge_storage::NOTES_TABLE, None);
    }

    /// Plan test (Notes): `notes links` lists a backlink with its line,
    /// and the code links a note makes.
    #[test]
    fn links_backlinks_and_code_links() {
        let f = Fixture::new();
        let out = f.run(&["links", "Sourdough"]);
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        assert_eq!(
            out.stdout,
            "back  Decision: retries  line 1  Retries are capped. See [[Sourdough|bread]]\n\
             back  Meeting notes      line 3  see [[Sourdough]] for lunch\n"
        );
        let out = f.run(&["links", "decision", "--json"]);
        assert_eq!(out.value["code_links"][0]["path"], "src/a.rs");
        assert_eq!(out.value["code_links"][0]["symbol"], "run");
        let text = f.run(&["links", "decision"]).stdout;
        assert!(text.contains("code  kludge:src/a.rs#run  line 4"), "{text}");
        let lonely = f.run(&["links", "Meeting agenda"]);
        assert_eq!((lonely.code(), lonely.stdout.as_str()), (0, ""));
    }

    /// `notes daily`: the `daily` template's text until today's note
    /// exists, then the note; neither -> exit 1.
    #[test]
    fn daily_is_the_template_then_the_note() {
        let mut f = Fixture::new();
        let today = kludge_tab_notes::cli::local_time(f.env.now)[..10].to_string();
        let out = f.run(&["daily", "--raw", "--json"]);
        assert_eq!(out.code(), 0, "{:?}", out.notes);
        assert_eq!(out.value["from_template"], true);
        assert_eq!(out.value["body_md"], format!("## Plan for {today}"));
        assert!(out.notes[0].contains("the `daily` template's text"));
        let out = f.run(&["daily"]);
        assert!(
            out.stdout.starts_with(&format!("{today}\n=")),
            "{}",
            out.stdout
        );
        f.put("d1", &today, "- ship the CLI", "Daily", 400);
        let out = f.run(&["daily", "--raw"]);
        assert_eq!(out.stdout, "- ship the CLI\n");
        assert!(out.notes.is_empty());
        f.env.templates = "none".into();
        f.env.now += 3 * 86_400;
        let out = f.run(&["daily"]);
        assert_eq!(out.code(), 1);
        assert!(
            out.notes[0].contains("no `daily` template"),
            "{:?}",
            out.notes
        );
    }
}
