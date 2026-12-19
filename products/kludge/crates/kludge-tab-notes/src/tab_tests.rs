//! The Notes tab end to end over in-memory stores: links (the one under
//! the cursor, code links), the `[[` autocomplete, the Links section
//! (backlinks with lines, Related from a fake embedder), the graph, the
//! trash, templates and the daily note, the vault hook-up, and the `?`
//! help listing every new key.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use kludge_agents::embeddings::EmbeddingClient;
use kludge_tab_api::{Tab, TabAction};

use crate::links::{CodeHit, CodeLookup, find_symbol};
use crate::related::Related;
use crate::store::NoteStore;
use crate::test_support::{MemKv, MemVec};
use crate::{Mode, NotePayload, NotesTab, Pane};

struct Fx {
    tab: NotesTab,
    store: NoteStore,
    _rt: tokio::runtime::Runtime,
}

fn note(title: &str, body: &str, cat: Option<&str>) -> NotePayload {
    NotePayload {
        title: title.into(),
        body_md: body.into(),
        tags: Vec::new(),
        pinned: false,
        attachments: Vec::new(),
        category: cat.map(str::to_string),
        created_at: 1,
        updated_at: 1,
        source_path: None,
        conflict: false,
    }
}

fn fake_embedder() -> Arc<EmbeddingClient> {
    Arc::new(EmbeddingClient::with_fake_model(
        Duration::ZERO,
        Duration::ZERO,
    ))
}

/// A tab over `notes` (`(id, payload)`), seeded with a separate embedder
/// so the tab's own starts unloaded.
fn fx(notes: &[(&str, NotePayload)]) -> Fx {
    fx_with(notes, fake_embedder())
}

/// [`fx`] with the tab's own embedder (the seed still uses a fake one).
fn fx_with(notes: &[(&str, NotePayload)], embedder: Arc<EmbeddingClient>) -> Fx {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let kv = Arc::new(MemKv::default());
    let vec = Arc::new(MemVec::default());
    let seed = NoteStore::new(
        kv.clone(),
        vec.clone(),
        fake_embedder(),
        rt.handle().clone(),
    );
    for (id, p) in notes {
        seed.upsert(id, p).unwrap();
    }
    let store = NoteStore::new(
        kv.clone(),
        vec.clone(),
        embedder.clone(),
        rt.handle().clone(),
    );
    let tab = NotesTab::new(
        kv,
        vec,
        embedder,
        rt.handle().clone(),
        ratatui_image::picker::Picker::halfblocks(),
    );
    Fx {
        tab,
        store,
        _rt: rt,
    }
}

fn press(tab: &mut NotesTab, code: KeyCode) {
    tab.handle_event(&Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
}

fn keys(tab: &mut NotesTab, s: &str) {
    for c in s.chars() {
        let code = match c {
            '\n' => KeyCode::Enter,
            '\x1b' => KeyCode::Esc,
            c => KeyCode::Char(c),
        };
        press(tab, code);
    }
}

fn screen(tab: &mut NotesTab, w: u16, h: u16) -> String {
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
    term.draw(|fr| tab.render(fr, fr.area())).unwrap();
    let buf = term.backend().buffer().clone();
    (0..buf.area.height)
        .map(|y| {
            (0..buf.area.width)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
                + "\n"
        })
        .collect()
}

fn select(tab: &mut NotesTab, title: &str) {
    let id = tab
        .notes
        .iter()
        .find(|n| n.title == title)
        .map(|n| n.id.clone())
        .unwrap_or_else(|| panic!("no note {title}"));
    assert!(tab.select_note_id(&id));
}

fn focused_title(tab: &NotesTab) -> String {
    tab.detail
        .as_ref()
        .map(|d| d.title.clone())
        .unwrap_or_default()
}

/// Poll until `done`, a 60 s hang-catcher (the assertion is the state).
fn poll_until(tab: &mut NotesTab, what: &str, done: impl Fn(&NotesTab) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !done(tab) {
        assert!(Instant::now() < deadline, "never: {what}");
        tab.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
}

struct FakeCode {
    root: PathBuf,
}

impl CodeLookup for FakeCode {
    fn files(&self) -> Vec<String> {
        vec!["src/render.rs".into(), "src/main.rs".into()]
    }
    fn resolve_file(&self, target: &str) -> Option<PathBuf> {
        self.files()
            .into_iter()
            .find(|f| f == target || f.ends_with(&format!("/{target}")))
            .map(|f| self.root.join(f))
    }
    fn symbol_line(&self, _: &Path, symbol: &str) -> Option<u32> {
        find_symbol("// x\n\nfn draw_frame() {}\n", symbol)
    }
    fn related(&self, _: &[f32], _: usize) -> Vec<CodeHit> {
        vec![CodeHit {
            path: self.root.join("src/render.rs"),
            label: "src/render.rs".into(),
            start_line: 10,
            end_line: 40,
            score: 0.71,
            symbol: None,
            kind: None,
        }]
    }
}

fn three() -> Vec<(&'static str, NotePayload)> {
    vec![
        (
            "a",
            note(
                "Alpha",
                "intro line\nsee [[Beta]] and [[Gamma#Top|g]] here\ncode: [[render.rs#draw_frame]]\n",
                None,
            ),
        ),
        (
            "b",
            note("Beta", "# Top\nbeta body links [[Alpha]]\n", None),
        ),
        ("c", note("Gamma", "# Top\ngamma body\n", None)),
    ]
}

/// Plan test 4: `f` follows the link under the cursor (not the first);
/// `gf` the same; a heading jumps; a code link opens the Editor at the
/// symbol's line.
#[test]
fn f_follows_the_link_under_the_cursor() {
    let mut f = fx(&three());
    f.tab.set_code_lookup(Arc::new(FakeCode {
        root: PathBuf::from("/ws"),
    }));
    f.tab.raw = true;
    select(&mut f.tab, "Alpha");
    // From the list: the first link that resolves.
    press(&mut f.tab, KeyCode::Char('f'));
    assert_eq!(focused_title(&f.tab), "Beta");
    select(&mut f.tab, "Alpha");
    press(&mut f.tab, KeyCode::Char('l'));
    assert_eq!(f.tab.focus, Pane::Detail);
    // Line 2, on `[[Gamma#Top|g]]`.
    keys(&mut f.tab, "j");
    for _ in 0..20 {
        press(&mut f.tab, KeyCode::Char('l'));
    }
    press(&mut f.tab, KeyCode::Char('f'));
    assert_eq!(focused_title(&f.tab), "Gamma", "{:?}", f.tab.last_status);
    assert!(
        f.tab.last_status.as_deref().unwrap_or("").contains("# Top"),
        "{:?}",
        f.tab.last_status
    );
    // `gf` on the code link: the Editor at the symbol's line.
    select(&mut f.tab, "Alpha");
    f.tab.focus = Pane::Detail;
    keys(&mut f.tab, "jj");
    keys(&mut f.tab, "gf");
    match f.tab.take_pending_action() {
        Some(TabAction::OpenAt { path, line, col }) => {
            assert_eq!(path, PathBuf::from("/ws/src/render.rs"));
            assert_eq!((line, col), (Some(3), None));
        }
        other => panic!("expected OpenAt, got {}", other.is_some()),
    }
    // An unknown link says so and goes nowhere.
    let mut g = fx(&[("x", note("X", "[[Nope]]\n", None))]);
    press(&mut g.tab, KeyCode::Char('f'));
    assert_eq!(g.tab.last_status.as_deref(), Some("no note titled Nope"));
}

/// Plan test 4: `[[` in the editor offers note titles and files; Enter
/// completes and closes the link.
#[test]
fn autocomplete_completes_titles_and_files() {
    let mut f = fx(&three());
    f.tab.set_code_lookup(Arc::new(FakeCode {
        root: PathBuf::from("/ws"),
    }));
    // `n` offers (blank) and the built-in decision template.
    press(&mut f.tab, KeyCode::Char('n'));
    assert!(matches!(f.tab.mode, Mode::TemplatePick(_)));
    press(&mut f.tab, KeyCode::Enter);
    assert!(matches!(f.tab.mode, Mode::Editing(_)));
    keys(&mut f.tab, "Go");
    keys(&mut f.tab, "see [[Ga");
    let c = f.tab.complete.as_ref().expect("the popup is up");
    assert_eq!(c.items, vec!["Gamma"]);
    let s = screen(&mut f.tab, 100, 30);
    assert!(s.contains("[[Ga | Enter complete"), "{s}");
    press(&mut f.tab, KeyCode::Enter);
    assert!(f.tab.complete.is_none());
    let text = match &f.tab.mode {
        Mode::Editing(e) => e.buffer.text(),
        _ => panic!("still editing"),
    };
    assert!(text.contains("see [[Gamma]]"), "{text}");
    // Still in insert mode, after the link: typing goes on.
    keys(&mut f.tab, " x [[mai");
    assert_eq!(f.tab.complete.as_ref().unwrap().items, vec!["src/main.rs"]);
    press(&mut f.tab, KeyCode::Esc);
    assert!(f.tab.complete.is_none(), "Esc closes the list only");
    assert!(matches!(f.tab.mode, Mode::Editing(_)));
}

/// Plan test 5: the Links section lists each backlink with its line, and
/// Related (from a fake embedder, once `L` loaded it) with notes and code;
/// `Enter` opens.
#[test]
fn links_section_backlinks_and_related() {
    let mut f = fx(&three());
    f.tab.set_code_lookup(Arc::new(FakeCode {
        root: PathBuf::from("/ws"),
    }));
    select(&mut f.tab, "Beta");
    // Nothing loaded: Related waits for `L`.
    poll_until(&mut f.tab, "related idle", |t| t.related == Related::Idle);
    let s = screen(&mut f.tab, 120, 40);
    assert!(s.contains("<- backlinks (1)"), "{s}");
    assert!(
        s.contains("Alpha  L2: see [[Beta]] and [[Gamma#Top|g]] here"),
        "{s}"
    );
    assert!(
        s.contains("related: embedder idle - press L to load"),
        "{s}"
    );
    press(&mut f.tab, KeyCode::Char('L'));
    poll_until(&mut f.tab, "related ready", |t| {
        matches!(t.related, Related::Ready { .. })
    });
    let Related::Ready {
        notes, code, ms, ..
    } = f.tab.related.clone()
    else {
        unreachable!()
    };
    println!("related refresh: {ms} ms (fake model, in-memory store)");
    assert_eq!(notes.len(), 2, "the other two notes");
    assert!(notes.iter().all(|n| n.id != "b"), "never itself");
    assert_eq!(code.len(), 1);
    let s = screen(&mut f.tab, 120, 40);
    assert!(
        s.contains("related notes") && s.contains("related code"),
        "{s}"
    );
    assert!(s.contains("src/render.rs:10-40  71%"), "{s}");
    // `b`, then Enter on the backlink: Alpha at the linking line.
    press(&mut f.tab, KeyCode::Char('b'));
    assert_eq!(f.tab.focus, Pane::Links);
    press(&mut f.tab, KeyCode::Enter);
    assert_eq!(focused_title(&f.tab), "Alpha");
    assert_eq!(f.tab.focus, Pane::Detail);
    // The code row opens the Editor.
    select(&mut f.tab, "Beta");
    f.tab.related_for = Some("b".into());
    f.tab.related = Related::Ready {
        id: "b".into(),
        notes: Vec::new(),
        code: FakeCode {
            root: PathBuf::from("/ws"),
        }
        .related(&[], 1),
        ms: 0,
    };
    f.tab.focus = Pane::List;
    press(&mut f.tab, KeyCode::Char('b'));
    keys(&mut f.tab, "j\n");
    assert!(matches!(
        f.tab.take_pending_action(),
        Some(TabAction::OpenAt { line: Some(10), .. })
    ));
}

/// Plan test 5: the graph of a 3-note fixture through the tab: `G`, `/`
/// filters, `Enter` jumps.
#[test]
fn g_opens_the_graph_and_enter_jumps() {
    let mut f = fx(&three());
    select(&mut f.tab, "Alpha");
    press(&mut f.tab, KeyCode::Char('G'));
    let s = screen(&mut f.tab, 120, 40);
    assert!(s.contains("* Alpha  (out 3, in 1)"), "{s}");
    assert!(
        s.contains("# render.rs#draw_frame  (not in the index)"),
        "a code link is no note: {s}"
    );
    keys(&mut f.tab, "/gam\n");
    keys(&mut f.tab, "j\n");
    assert!(matches!(f.tab.mode, Mode::Browse));
    assert_eq!(focused_title(&f.tab), "Gamma");
}

/// Plan test 3: trash list / restore / purge, and the purge by age.
#[test]
fn trash_list_restore_and_purge() {
    let mut f = fx(&three());
    select(&mut f.tab, "Gamma");
    press(&mut f.tab, KeyCode::Char('d'));
    assert!(f.tab.notes.iter().all(|n| n.title != "Gamma"));
    assert!(
        f.tab
            .last_status
            .as_deref()
            .unwrap()
            .starts_with("trashed Gamma")
    );
    press(&mut f.tab, KeyCode::Char('T'));
    let s = screen(&mut f.tab, 120, 40);
    assert!(
        s.contains("trash (1)") && s.contains("Gamma  | trashed just now"),
        "{s}"
    );
    press(&mut f.tab, KeyCode::Char('r'));
    assert!(matches!(f.tab.mode, Mode::Browse));
    assert_eq!(focused_title(&f.tab), "Gamma", "restored and selected");
    // Purge for good.
    press(&mut f.tab, KeyCode::Char('d'));
    keys(&mut f.tab, "Tx");
    assert!(matches!(f.tab.mode, Mode::PurgeConfirm(_)));
    press(&mut f.tab, KeyCode::Char('y'));
    assert!(matches!(&f.tab.mode, Mode::Trash(v) if v.entries.is_empty()));
    press(&mut f.tab, KeyCode::Esc);
    // By age: 40 days old goes, 2 days old stays (trash_days = 30).
    let now = crate::now_secs();
    let beta = f.tab.details.get("b").cloned().unwrap();
    let alpha = f.tab.details.get("a").cloned().unwrap();
    f.store.trash("b", &beta, now - 40 * 86_400).unwrap();
    f.store.trash("a", &alpha, now - 2 * 86_400).unwrap();
    f.tab.purged = false;
    f.tab
        .apply_notes_config(&kludge_config::NotesConfig::default());
    let left: Vec<String> = f.store.trash_list().into_iter().map(|e| e.id).collect();
    assert_eq!(left, vec!["a"]);
    assert!(
        f.tab
            .last_status
            .as_deref()
            .unwrap()
            .starts_with("purged 1 note(s)")
    );
}

/// Plan test 5: `n` offers the templates (expanded); `<leader> d` opens
/// today's note from the `daily` template, and the saved one next time.
#[test]
fn templates_and_the_daily_note() {
    let mut f = fx(&[
        (
            "t1",
            note(
                "Meeting {{date}}",
                "# {{title}}\nat {{time}}\n",
                Some("templates"),
            ),
        ),
        (
            "t2",
            note("daily", "## Plan for {{date}}\n", Some("templates")),
        ),
    ]);
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    press(&mut f.tab, KeyCode::Char('n'));
    let s = screen(&mut f.tab, 100, 30);
    assert!(
        s.contains("(blank)") && s.contains("Meeting {{date}}"),
        "{s}"
    );
    // Sorted by category then recency; find the meeting template's row.
    let idx = match &f.tab.mode {
        Mode::TemplatePick(t) => t.ids.iter().position(|i| i == "t1").unwrap() + 1,
        _ => panic!("the picker"),
    };
    for _ in 0..idx {
        press(&mut f.tab, KeyCode::Char('j'));
    }
    press(&mut f.tab, KeyCode::Enter);
    let text = match &f.tab.mode {
        Mode::Editing(e) => e.buffer.text(),
        _ => panic!("the editor"),
    };
    assert!(
        text.starts_with(&format!("# Meeting {today}\nat ")),
        "{text}"
    );
    press(&mut f.tab, KeyCode::Esc);
    assert!(
        matches!(f.tab.mode, Mode::Browse),
        "untouched: closes, saves nothing"
    );
    // `n` then Enter on (blank): an empty note.
    keys(&mut f.tab, "n\n");
    assert!(matches!(&f.tab.mode, Mode::Editing(e) if e.buffer.text() == "# Untitled\n\n"));
    press(&mut f.tab, KeyCode::Esc);

    // `<leader> d` (the shell replays the leader, then `d`).
    keys(&mut f.tab, " d");
    let text = match &f.tab.mode {
        Mode::Editing(e) => e.buffer.text(),
        _ => panic!("the editor"),
    };
    assert_eq!(
        text,
        format!("---\ncategory: Daily\n---\n\n# {today}\n\n## Plan for {today}\n")
    );
    keys(&mut f.tab, "Gotoday\x1b");
    press(&mut f.tab, KeyCode::Esc);
    keys(&mut f.tab, ":wq\n");
    assert!(
        matches!(f.tab.mode, Mode::Browse),
        "{:?}",
        f.tab.last_status
    );
    let daily = f
        .tab
        .notes
        .iter()
        .find(|n| n.title == today)
        .expect("saved");
    assert_eq!(daily.category, "Daily");
    let id = daily.id.clone();
    select(&mut f.tab, "daily");
    keys(&mut f.tab, " d");
    assert!(
        matches!(&f.tab.mode, Mode::Editing(e) if e.note_id.as_deref() == Some(id.as_str())),
        "the existing one"
    );
    assert_eq!(f.tab.leader_rows(), vec![], "not while editing");
    press(&mut f.tab, KeyCode::Esc);
    assert_eq!(f.tab.leader_rows(), vec![("d", "daily note")]);
}

/// Plan test 2 / measurement: no vault, no worker; a vault set starts one
/// and a save writes the file.
#[test]
fn the_vault_starts_only_when_set_and_a_save_writes_the_file() {
    let mut f = fx(&three());
    f.tab
        .config_changed(&Arc::new(kludge_config::Config::default()));
    assert!(f.tab.vault.is_none(), "no vault set: no worker thread");
    let dir = std::env::temp_dir().join(format!("kludge-notes-tab-vault-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut cfg = kludge_config::Config::default();
    cfg.notes.vault = dir.display().to_string();
    f.tab.config_changed(&Arc::new(cfg));
    assert_eq!(f.tab.vault_root(), Some(dir.clone()));
    let deadline = Instant::now() + Duration::from_secs(60);
    while !dir.join("alpha.md").is_file() {
        assert!(Instant::now() < deadline, "the first pass never wrote");
        std::thread::sleep(Duration::from_millis(10));
    }
    select(&mut f.tab, "Beta");
    keys(&mut f.tab, "eGoappended\x1b");
    press(&mut f.tab, KeyCode::Esc);
    keys(&mut f.tab, ":wq\n");
    while !std::fs::read_to_string(dir.join("beta.md"))
        .unwrap_or_default()
        .contains("appended")
    {
        assert!(Instant::now() < deadline, "the save never reached the file");
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(f);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The `?` modal lists every new key: one section per table.
#[test]
fn help_lists_every_new_key() {
    let f = fx(&three());
    let all = help_text(&f.tab);
    for want in [
        "d Move the note to the trash at once, no confirm",
        "T The trash",
        "G The note's link graph",
        "b Focus the Links section",
        "L Load the embedder",
        "<leader> d Today's note",
        "I Import a folder",
        "f / gf Follow the [[link]] under the cursor",
        "[[ Typing [[ lists note titles",
        "r / Enter Restore",
        "x Delete it for good",
        "y Delete the trashed note for good",
        "/ Keep rows whose title holds the text",
        "Enter A new note from it",
        "P Pin / unpin the note",
        "E Write every note as <slug>.md",
        ":export <path> Write the text to a file",
        "a Then a digit: remove that image attachment",
        "[notes] vault",
        "[notes] trash_days",
        "{{date}}, {{time}}, {{title}}",
        "[[file.rs]] [[file.rs#symbol]] [[repo:path#symbol]]",
        "[[Title]] [[Title#Heading]] [[Title|alias]]",
    ] {
        assert!(all.contains(want), "help lacks `{want}`:\n{all}");
    }
    assert_eq!(f.tab.leader_rows(), vec![("d", "daily note")]);
}

/// Every key line of the tab's help, `key full` per line.
fn help_text(tab: &NotesTab) -> String {
    let mut all = String::new();
    for s in tab.help_sections() {
        for (k, d) in s.bindings {
            all.push_str(&format!("{k} {d}\n"));
        }
    }
    all
}

/// One source: the reference sections are the tables, every Here
/// section is one of them, the "most used" list is the browse table's
/// head - nothing written twice, no key twice in a table.
#[test]
fn the_help_is_derived_from_the_tables() {
    let mut f = fx(&three());
    let sections = f.tab.help_sections();
    let titles: Vec<&str> = sections.iter().map(|s| s.title).collect();
    let want: Vec<&str> = crate::NOTES_TABLES.iter().map(|t| t.title).collect();
    assert_eq!(titles, want);
    for t in crate::NOTES_TABLES {
        let sec = sections.iter().find(|s| s.title == t.title).unwrap();
        assert_eq!(sec.bindings, t.here_section().bindings, "{}", t.title);
        assert!(t.here.starts_with("Here: "), "{}", t.here);
        let mut keys: Vec<&str> = t.keys.iter().map(|(k, _, _)| *k).collect();
        keys.sort();
        let n = keys.len();
        keys.dedup();
        assert_eq!(keys.len(), n, "{} repeats a key", t.title);
    }
    let hints = f.tab.hints();
    assert!(!hints.is_empty() && hints.len() <= kludge_tab_api::MOST_USED);
    assert_eq!(hints, crate::NOTES_BROWSE.hints()[..hints.len()].to_vec());
    assert_eq!(f.tab.hint_row(), crate::NOTES_BROWSE.hints());
    // Each state's Here is its table.
    select(&mut f.tab, "Alpha");
    press(&mut f.tab, KeyCode::Char('l'));
    assert_eq!(f.tab.help_here().title, crate::NOTES_DETAIL.here);
    press(&mut f.tab, KeyCode::Esc);
    press(&mut f.tab, KeyCode::Char('/'));
    assert_eq!(f.tab.help_here().title, crate::NOTES_FILTER.here);
    press(&mut f.tab, KeyCode::Esc);
    press(&mut f.tab, KeyCode::Char('e'));
    assert_eq!(
        f.tab.help_here().bindings,
        crate::NOTES_EDIT.here_section().bindings
    );
}

/// The filters' Enter and Esc both leave the filter and drop it (the
/// help says so: `Enter / Esc` "the filter is not kept").
#[test]
fn the_filter_is_not_kept_after_enter() {
    let mut f = fx(&three());
    let n = f.tab.visible_notes().len();
    keys(&mut f.tab, "tzzz");
    assert_eq!(f.tab.visible_notes().len(), 0);
    press(&mut f.tab, KeyCode::Enter);
    assert!(matches!(f.tab.mode, Mode::Browse));
    assert_eq!(f.tab.visible_notes().len(), n);
}

/// `?` opens on the right Here table in each new state.
#[test]
fn each_new_state_has_a_here_table() {
    let mut f = fx(&three());
    select(&mut f.tab, "Alpha");
    let here = |t: &NotesTab| t.help_here().title;
    press(&mut f.tab, KeyCode::Char('b'));
    assert_eq!(here(&f.tab), "Here: links");
    press(&mut f.tab, KeyCode::Esc);
    press(&mut f.tab, KeyCode::Char('G'));
    assert_eq!(here(&f.tab), "Here: link graph");
    press(&mut f.tab, KeyCode::Esc);
    press(&mut f.tab, KeyCode::Char('T'));
    assert_eq!(here(&f.tab), "Here: trash");
    press(&mut f.tab, KeyCode::Esc);
    press(&mut f.tab, KeyCode::Char('I'));
    assert_eq!(here(&f.tab), "Here: path prompt");
    press(&mut f.tab, KeyCode::Esc);
    assert_eq!(here(&f.tab), "Here: browse");
}

/// `/` over the real store: full text over titles and bodies, ranked (a
/// title match first), a snippet on each row; without a text index (the
/// in-memory store) it stays a title substring filter.
#[test]
fn slash_is_full_text_over_the_store_with_snippets() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let dir = std::env::temp_dir().join(format!("kludge-notes-fts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let db = Arc::new(kludge_storage::SqliteStore::open(dir.join("kludge.db")).unwrap());
    let seed = NoteStore::new(db.clone(), db.clone(), fake_embedder(), rt.handle().clone());
    seed.upsert(
        "a",
        &note("Groceries", "milk, eggs and a sourdough loaf", None),
    )
    .unwrap();
    seed.upsert("b", &note("Sourdough starter", "feed it daily", None))
        .unwrap();
    seed.upsert("c", &note("Meeting", "the quarterly roadmap", None))
        .unwrap();
    let mut tab = NotesTab::new(
        db.clone(),
        db.clone(),
        fake_embedder(),
        rt.handle().clone(),
        ratatui_image::picker::Picker::halfblocks(),
    );
    keys(&mut tab, "/sourdo");
    let shown: Vec<String> = tab
        .visible_notes()
        .iter()
        .map(|n| n.title.clone())
        .collect();
    assert_eq!(
        shown,
        vec!["Sourdough starter", "Groceries"],
        "ranked, body words too"
    );
    let s = screen(&mut tab, 140, 12);
    assert!(s.contains("Notes | /sourdo (2 full-text)"), "{s}");
    assert!(s.contains("~ milk, eggs and a [sou"), "{s}");
    keys(&mut tab, " loaf");
    let shown: Vec<String> = tab
        .visible_notes()
        .iter()
        .map(|n| n.title.clone())
        .collect();
    assert_eq!(shown, vec!["Groceries"], "every word must match");
    press(&mut tab, KeyCode::Esc);
    assert_eq!(tab.visible_notes().len(), 3);
    assert!(tab.fts.is_none());
    drop(tab);
    let _ = std::fs::remove_dir_all(&dir);

    // No text index: a title substring filter, as before.
    let mut f = fx(&[
        ("x", note("Sourdough", "", None)),
        ("y", note("Other", "sourdough in the body", None)),
    ]);
    keys(&mut f.tab, "/sour");
    let shown: Vec<String> = f
        .tab
        .visible_notes()
        .iter()
        .map(|n| n.title.clone())
        .collect();
    assert_eq!(shown, vec!["Sourdough"]);
}

const LONG_SENTENCE: &str = "The quick brown fox jumps over the lazy dog while the editor \
     wraps this one long sentence across several screen rows so that every row of it \
     must be reachable with j and k instead of only from its start or its end.";

fn editing_cursor(tab: &NotesTab) -> (usize, usize) {
    match &tab.mode {
        Mode::Editing(e) => (e.buffer.editor.cursor.row, e.buffer.editor.cursor.col),
        _ => panic!("not editing"),
    }
}

/// The owner's report: `j` walks a wrapped paragraph row by row, so an
/// edit lands mid-sentence.
#[test]
fn j_reaches_the_middle_of_a_wrapped_paragraph() {
    let mut f = fx(&[("l", note("Long", LONG_SENTENCE, None))]);
    f.tab
        .set_registers(kludge_buffer::registers::Registers::in_memory());
    select(&mut f.tab, "Long");
    keys(&mut f.tab, "e");
    assert!(matches!(f.tab.mode, Mode::Editing(_)));
    // 60 wide: the editor's border leaves 58 text cells.
    screen(&mut f.tab, 60, 20);
    keys(&mut f.tab, "jj");
    assert_eq!(editing_cursor(&f.tab), (2, 0), "onto the paragraph");
    keys(&mut f.tab, "j");
    assert_eq!(editing_cursor(&f.tab), (2, 58), "its second screen row");
    keys(&mut f.tab, "iX");
    let text = match &f.tab.mode {
        Mode::Editing(e) => e.buffer.text(),
        _ => panic!("still editing"),
    };
    let line = text.lines().nth(2).unwrap();
    assert_eq!(line.find('X'), Some(58), "{line}");
    assert!(line.ends_with("its end."), "mid sentence: {line}");
}

/// The editor takes the whole tab body (no list beside it).
#[test]
fn the_editor_fills_the_tab_body() {
    let mut f = fx(&[
        ("l", note("Long", LONG_SENTENCE, None)),
        ("z", note("Zebra elsewhere", "other", None)),
    ]);
    select(&mut f.tab, "Long");
    keys(&mut f.tab, "e");
    assert!(matches!(f.tab.mode, Mode::Editing(_)));
    let s = screen(&mut f.tab, 60, 20);
    let rows: Vec<Vec<char>> = s.lines().map(|l| l.chars().collect()).collect();
    assert_eq!(rows[0][0], '┌', "{s}");
    assert_eq!(rows[0][59], '┐', "{s}");
    assert_eq!(rows[19][0], '└', "{s}");
    assert_eq!(rows[19][59], '┘', "{s}");
    assert!(!s.contains("Zebra"), "the list is hidden: {s}");
}

// -- K2: decisions, code links, hubs, the graph's code rows ---------------

fn code_link_rows(f: &Fx) -> Vec<kludge_tab_api::code_links::CodeLinkRow> {
    kludge_tab_api::code_links::rows_from(
        f.store
            .kv
            .iter(kludge_tab_api::code_links::TABLE, 0, usize::MAX)
            .unwrap(),
    )
}

fn code_link_gen(f: &Fx) -> u64 {
    kludge_tab_api::code_links::decode_gen(
        f.store
            .kv
            .get(
                kludge_tab_api::code_links::TABLE,
                kludge_tab_api::code_links::GEN_KEY,
            )
            .unwrap()
            .as_deref(),
    )
}

fn editor_text(tab: &NotesTab) -> String {
    match &tab.mode {
        Mode::Editing(e) => e.buffer.text(),
        _ => panic!("not editing"),
    }
}

/// `notes/code_links` follows a save and a trash; `_gen` moves only when
/// the rows change.
#[test]
fn code_links_follow_a_save_and_a_trash() {
    let mut f = fx(&[(
        "a",
        note(
            "Alpha",
            "x\nsee [[kludge:src/users.py#UserRepo.find]]\n",
            None,
        ),
    )]);
    let rows = code_link_rows(&f);
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (
            rows[0].repo.as_str(),
            rows[0].path.as_str(),
            rows[0].symbol.as_str()
        ),
        ("kludge", "src/users.py", "UserRepo.find")
    );
    assert_eq!(rows[0].refs[0].line, 2);
    let g = code_link_gen(&f);
    // A reload with nothing changed writes nothing.
    press(&mut f.tab, KeyCode::Char('R'));
    assert_eq!(code_link_gen(&f), g);
    // A new note with a file link.
    keys(&mut f.tab, "n\n");
    keys(&mut f.tab, "Goalso [[users.py]]\x1b");
    keys(&mut f.tab, ":wq\n");
    assert!(
        matches!(f.tab.mode, Mode::Browse),
        "{:?}",
        f.tab.last_status
    );
    assert_eq!(code_link_rows(&f).len(), 2);
    assert!(code_link_gen(&f) > g);
    // Trash Alpha: its row goes.
    select(&mut f.tab, "Alpha");
    press(&mut f.tab, KeyCode::Char('d'));
    let rows = code_link_rows(&f);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].path, "users.py");
}

/// `open_target`: `new:decision:..` opens the template filled in;
/// `note:<id>:<line>` shows that note at that line.
#[test]
fn open_target_makes_a_decision_and_opens_a_note_at_a_line() {
    let mut f = fx(&three());
    f.tab
        .open_target("new:decision:kludge:src/users.py#UserRepo.find");
    let text = editor_text(&f.tab);
    assert!(
        text.starts_with("---\ncategory: decisions\ntags: [decision, repo:kludge]\n---\n\n# Decision: UserRepo.find\n\n## Context\n"),
        "{text}"
    );
    assert!(
        text.contains("## Links\n- [[kludge:src/users.py#UserRepo.find]]"),
        "{text}"
    );
    // The cursor sits under `## Context`.
    let row = match &f.tab.mode {
        Mode::Editing(e) => e.buffer.editor.cursor.row,
        _ => unreachable!(),
    };
    assert_eq!(text.lines().nth(row - 1), Some("## Context"));
    // A second target while editing is refused, nothing lost.
    f.tab.open_target("note:a:2");
    assert!(matches!(f.tab.mode, Mode::Editing(_)));
    assert!(
        f.tab
            .last_status
            .as_deref()
            .unwrap()
            .contains("finish the note")
    );
    keys(&mut f.tab, "itrade-off\x1b");
    keys(&mut f.tab, ":wq\n");
    let saved = f
        .tab
        .details
        .values()
        .find(|p| p.title == "Decision: UserRepo.find")
        .expect("saved");
    assert_eq!(saved.tags, vec!["decision", "repo:kludge"]);
    assert_eq!(saved.category.as_deref(), Some("decisions"));
    // Its code link is in the table.
    assert!(
        code_link_rows(&f)
            .iter()
            .any(|r| r.symbol == "UserRepo.find" && r.repo == "kludge")
    );
    // `note:<id>:<line>`: Alpha's line 3 (the code link), in the detail.
    f.tab.raw = true;
    f.tab.open_target("note:a:3");
    assert_eq!(focused_title(&f.tab), "Alpha");
    assert_eq!(f.tab.focus, Pane::Detail);
    let cursor = f.tab.detail_front().map(|p| p.view.cursor);
    assert_eq!(cursor, Some(2));
    f.tab.open_target("note:nope:1");
    assert_eq!(f.tab.last_status.as_deref(), Some("no note nope"));
}

/// `n` offers the built-in decision template first; a user's own
/// `decision` template replaces it.
#[test]
fn n_offers_the_decision_template() {
    let mut f = fx(&three());
    press(&mut f.tab, KeyCode::Char('n'));
    let s = screen(&mut f.tab, 100, 30);
    assert!(
        s.contains("(blank)") && s.contains("decision (built-in)"),
        "{s}"
    );
    keys(&mut f.tab, "j\n");
    let text = editor_text(&f.tab);
    assert!(
        text.contains("tags: [decision]") && text.contains("# Decision: Untitled"),
        "{text}"
    );
    keys(&mut f.tab, ":q!\n");

    let mut f = fx(&[(
        "t",
        note(
            "decision",
            "# {{title}}\n\nWhy:\n{{links}}\n",
            Some("templates"),
        ),
    )]);
    press(&mut f.tab, KeyCode::Char('n'));
    let s = screen(&mut f.tab, 100, 30);
    assert!(!s.contains("decision (built-in)"), "{s}");
    keys(&mut f.tab, "j\n");
    let text = editor_text(&f.tab);
    assert!(
        text.contains("Why:") && text.contains("category: decisions"),
        "{text}"
    );
}

/// The graph through the tab: `#` and `@` rows, `1` / `2` / `3` set the
/// depth (claimed while the graph is up), `Enter` on `#` opens the Editor.
#[test]
fn the_graph_shows_code_and_hub_rows_and_takes_the_depth_keys() {
    let mut f = fx(&[
        (
            "d",
            note(
                "Decision: retry",
                "[[kludge:src/dap.rs#run_actor]] in [[repo: kludge]]",
                None,
            ),
        ),
        ("h", {
            let mut h = note("repo: kludge", "## Notes\n", Some("repos"));
            h.tags = vec!["repo:kludge".into(), "generated".into()];
            h
        }),
    ]);
    f.tab
        .set_code_lookup(Arc::new(crate::graph::tests::FakeIndex));
    // The hub is marked in the list.
    let s = screen(&mut f.tab, 120, 30);
    assert!(s.contains("@ [repos] repo: kludge"), "{s}");
    select(&mut f.tab, "Decision: retry");
    assert!(!f.tab.claims_digit_key('1'), "the list: digits jump tabs");
    press(&mut f.tab, KeyCode::Char('G'));
    assert!(f.tab.claims_digit_key('1') && f.tab.claims_digit_key('3'));
    assert!(!f.tab.claims_digit_key('4'));
    let s = screen(&mut f.tab, 120, 30);
    assert!(s.contains("graph | depth 2 (1-3)"), "{s}");
    assert!(
        s.contains("# kludge:src/dap.rs#run_actor  (line 40)"),
        "{s}"
    );
    assert!(s.contains("# kludge:src/dap.rs#spawn  (uses)"), "{s}");
    assert!(s.contains("@ repo: kludge  (out 0, in 1)"), "{s}");
    press(&mut f.tab, KeyCode::Char('1'));
    let s = screen(&mut f.tab, 120, 30);
    assert!(
        s.contains("graph | depth 1") && !s.contains("(uses)"),
        "{s}"
    );
    press(&mut f.tab, KeyCode::Char('2'));
    keys(&mut f.tab, "j\n");
    match f.tab.take_pending_action() {
        Some(TabAction::OpenAt { path, line, .. }) => {
            assert_eq!(path, PathBuf::from("/src/kludge/src/dap.rs"));
            assert_eq!(line, Some(40));
        }
        other => panic!("expected OpenAt, got {}", other.is_some()),
    }
    // Enter on the hub row selects it.
    keys(&mut f.tab, "jjj\n");
    assert!(matches!(f.tab.mode, Mode::Browse));
    assert_eq!(focused_title(&f.tab), "repo: kludge");
}

/// The `?` modal lists the K2 keys and forms.
#[test]
fn help_lists_the_k2_keys() {
    let f = fx(&three());
    let all = help_text(&f.tab);
    for want in [
        "[[repo:path#symbol]]",
        "[[file# After # on a code link",
        "decision Context / Options considered",
        "@ repo: <name>",
        "1 / 2 / 3 How many levels",
        "Enter A note: select it in the list; a # code row",
        "(blank), then decision, then each note",
    ] {
        assert!(all.contains(want), "help lacks `{want}`:\n{all}");
    }
}

/// A code lookup whose index knows two symbols of `src/dap.rs`.
struct SymbolsFake;

impl CodeLookup for SymbolsFake {
    fn files(&self) -> Vec<String> {
        vec!["src/dap.rs".into()]
    }
    fn resolve_file(&self, _: &str) -> Option<PathBuf> {
        None
    }
    fn symbol_line(&self, _: &Path, _: &str) -> Option<u32> {
        None
    }
    fn related(&self, _: &[f32], _: usize) -> Vec<CodeHit> {
        Vec::new()
    }
    fn file_symbols(&self, repo: Option<&str>, path: &str) -> Vec<String> {
        if repo == Some("kludge") && path == "src/dap.rs" {
            vec!["Manager".into(), "Manager.run_actor".into()]
        } else {
            Vec::new()
        }
    }
}

/// `[[repo:file#` in the editor lists the file's symbols from the index;
/// `Enter` completes the link.
#[test]
fn autocomplete_lists_a_files_symbols_after_the_hash() {
    let mut f = fx(&three());
    f.tab.set_code_lookup(Arc::new(SymbolsFake));
    keys(&mut f.tab, "n\n");
    keys(&mut f.tab, "Go[[kludge:src/dap.rs#run");
    let c = f.tab.complete.as_ref().expect("the popup is up");
    assert_eq!(c.items, vec!["kludge:src/dap.rs#Manager.run_actor"]);
    press(&mut f.tab, KeyCode::Enter);
    assert!(
        editor_text(&f.tab).contains("[[kludge:src/dap.rs#Manager.run_actor]]"),
        "{}",
        editor_text(&f.tab)
    );
}

/// An embedder whose every embed fails (the backend switched off).
fn failing_embedder() -> Arc<EmbeddingClient> {
    Arc::new(EmbeddingClient::new(kludge_config::EmbeddingsConfig {
        backend: kludge_config::EmbeddingBackend::Disabled,
        ..Default::default()
    }))
}

fn list_title(tab: &mut NotesTab) -> String {
    screen(tab, 140, 30)
        .lines()
        .find(|l| l.contains("Notes"))
        .unwrap_or("")
        .to_string()
}

fn search_done(tab: &NotesTab) -> bool {
    matches!(&tab.mode, Mode::Search(s) if !s.in_flight)
}

/// The root cause of "Notes `s` finds nothing": the title read `search
/// auth (0 hits)` from the first key typed - before any search ran - and
/// a failed search looked the same. Now an unrun query says Enter
/// searches, `j` / `k` are query text, and the hits arrive on Enter.
#[test]
fn a_typed_query_says_enter_searches_never_zero_hits() {
    let mut f = fx(&three());
    press(&mut f.tab, KeyCode::Char('s'));
    keys(&mut f.tab, "jk auth");
    // A chord is not text (a raw `\n` arrives as Ctrl+J).
    f.tab.handle_event(&Event::Key(KeyEvent::new(
        KeyCode::Char('j'),
        KeyModifiers::CONTROL,
    )));
    let title = list_title(&mut f.tab);
    assert!(title.contains("search jk auth (Enter searches)"), "{title}");
    assert!(!title.contains("0 hits"), "{title}");
    press(&mut f.tab, KeyCode::Enter);
    poll_until(&mut f.tab, "the search ran", search_done);
    let title = list_title(&mut f.tab);
    assert!(title.contains("search jk auth (3 hits)"), "{title}");
    // Editing the query again: not run yet.
    press(&mut f.tab, KeyCode::Backspace);
    let title = list_title(&mut f.tab);
    assert!(title.contains("(Enter searches)"), "{title}");
}

/// A failing embedder: the reason in the title and the status, not `(0
/// hits)`.
#[test]
fn s_with_a_failing_embedder_shows_the_reason() {
    let mut f = fx_with(&three(), failing_embedder());
    press(&mut f.tab, KeyCode::Char('s'));
    keys(&mut f.tab, "auth\n");
    poll_until(&mut f.tab, "the search failed", search_done);
    let title = list_title(&mut f.tab);
    assert!(
        title.contains("search auth (failed: embed failed - "),
        "{title}"
    );
    assert!(!title.contains("hits"), "{title}");
    assert_eq!(
        f.tab.last_status.as_deref(),
        Some("vector search failed: embed failed - embeddings disabled by config")
    );
}

/// A store whose notes were embedded at another dimension: the store's
/// error, both dimensions named, untruncated.
#[test]
fn s_over_a_store_at_another_dimension_names_both() {
    use kludge_storage::VectorStore;
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let store = Arc::new(kludge_storage::SqliteStore::open_in_memory().unwrap());
    store
        .upsert(
            crate::NOTES_TABLE,
            &[kludge_storage::VectorRow {
                id: "a".into(),
                embedding: vec![0.1, 0.2, 0.3],
                payload: serde_json::to_value(note("Alpha", "auth body", None)).unwrap(),
            }],
        )
        .unwrap();
    let embedder = fake_embedder();
    let dims = rt.block_on(embedder.embed("x")).unwrap().len();
    assert_ne!(dims, 3);
    let mut tab = NotesTab::new(
        store.clone(),
        store,
        embedder,
        rt.handle().clone(),
        ratatui_image::picker::Picker::halfblocks(),
    );
    press(&mut tab, KeyCode::Char('s'));
    keys(&mut tab, "auth\n");
    poll_until(&mut tab, "the search failed", search_done);
    let status = tab.last_status.clone().unwrap_or_default();
    assert!(
        status.contains(&format!("holds 3-dim embeddings, the query has {dims}")),
        "{status}"
    );
    let title = list_title(&mut tab);
    assert!(title.contains("(failed: "), "{title}");
}

/// A save whose embed fails keeps the editor open with the text, dirty,
/// and says so; nothing reaches the store.
#[test]
fn a_save_with_a_failing_embedder_keeps_the_editor_and_the_text() {
    let mut f = fx_with(&three(), failing_embedder());
    select(&mut f.tab, "Beta");
    keys(&mut f.tab, "eGoadded line\x1b");
    keys(&mut f.tab, ":wq\n");
    let Mode::Editing(e) = &f.tab.mode else {
        panic!("the editor closed: {:?}", f.tab.last_status);
    };
    assert!(
        e.buffer.text().contains("added line"),
        "{}",
        e.buffer.text()
    );
    assert_ne!(e.buffer.text(), e.buffer.original_text, "still dirty");
    assert_eq!(
        f.tab.last_status.as_deref(),
        Some("not saved: embed failed - embeddings disabled by config; text kept")
    );
    let stored = f.store.list();
    let (_, beta) = stored.iter().find(|(id, _)| id == "b").unwrap();
    assert!(!beta.body_md.contains("added line"));
    // `Esc` on the dirty buffer keeps it open too.
    press(&mut f.tab, KeyCode::Esc);
    assert!(matches!(f.tab.mode, Mode::Editing(_)));
}

/// The memory rule: the decoded-image cache holds at most
/// `IMAGE_CACHE_CAP` images (the newest kept) however many a note shows,
/// `shed_caches` (a detach, a day without input) empties it, and a
/// dropped image decodes again on its next draw.
#[test]
fn the_image_cache_is_bounded_and_shed_images_decode_again() {
    let mut f = fx(&[]);
    let mut png = Vec::new();
    image::DynamicImage::new_rgb8(2, 2)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    for i in 0..20 {
        f.tab
            .kv
            .put(crate::IMAGES_TABLE, format!("img{i}").as_bytes(), &png)
            .unwrap();
        assert!(f.tab.cached_image(&format!("img{i}")).is_some());
    }
    assert_eq!(f.tab.image_cache.len(), crate::IMAGE_CACHE_CAP);
    assert!(f.tab.image_cache.peek(&"img19".to_string()).is_some());
    assert!(f.tab.image_cache.peek(&"img0".to_string()).is_none());
    f.tab.shed_caches();
    assert!(f.tab.image_cache.is_empty());
    assert!(
        f.tab.cached_image("img0").is_some(),
        "decoded again from the store"
    );
}
