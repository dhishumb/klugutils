//! The onboarding screens driven headlessly: the four-step overlay, the
//! Env tab's store grid, the Apps tab's summary, the master list in the
//! store tab, the launch view's env. Each frame is checked, and written
//! as a text picture to `$ISSEI_PICTURES_DIR/<name>.txt` when that is
//! set (for a person to look at before a merge).
//!
//! Secret values start with `fake-`; no frame may show one.

use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use issei::{
    config::Config,
    db::Db,
    detect,
    gitops::remote::{GhCli, fake::FakeGh},
    projenv::{self, Answers, Target},
    tui::{
        EventBus, KeyOutcome, Theme, View,
        msg::Msg,
        views::{
            area_run::RunArea, draft_review::DraftReview, env_grid::EnvGridView,
            project_detail::ProjectView, settings::SettingsView, sidebar::ProjectTab,
            store::StoreView,
        },
        workspace::{Shared, Workspace},
    },
};
use ratatui::{Terminal, backend::TestBackend};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn key(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
}

fn code(c: KeyCode) -> KeyEvent {
    KeyEvent::new(c, KeyModifiers::NONE)
}

fn type_str(v: &mut dyn View<Msg>, s: &str) {
    for c in s.chars() {
        v.on_key(key(c));
    }
}

/// Wait for the overlay's background lookup (a thread) to answer.
fn settle(v: &mut DraftReview) {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < until {
        if v.poll() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("the lookup never answered");
}

/// Every file under fixture `dir`, as `(prefix/rel, text)`.
fn repo_files(dir: &Path, prefix: &str) -> Vec<(String, String)> {
    fn walk(base: &Path, d: &Path, prefix: &str, out: &mut Vec<(String, String)>) {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(base, &p, prefix, out);
            } else {
                let rel = p.strip_prefix(base).unwrap().display().to_string();
                out.push((
                    format!("{prefix}/{rel}"),
                    std::fs::read_to_string(&p).unwrap(),
                ));
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, prefix, &mut out);
    out.sort();
    out
}

/// A fake `gh` serving `acme/gitops` with two projects named unlike
/// widget-api (`svc-a`, `svc-b`), so a pick list comes up.
fn fake_gh() -> FakeGh {
    let mut files = repo_files(&fixture("gitops/widget-api"), "apps/svc-a");
    files.extend(repo_files(&fixture("gitops/gadget-web"), "apps/svc-b"));
    let refs: Vec<(&str, &str)> = files
        .iter()
        .map(|(p, t)| (p.as_str(), t.as_str()))
        .collect();
    FakeGh::new().repo("acme", "gitops", &refs)
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let p = e.path();
        let dest = to.join(e.file_name());
        if p.is_dir() {
            copy_dir(&p, &dest);
        } else {
            std::fs::copy(&p, &dest).unwrap();
        }
    }
}

/// A frame as text, trailing spaces cut; saved as a picture when
/// `$ISSEI_PICTURES_DIR` is set.
fn picture(name: &str, view: &mut dyn View<Msg>, w: u16, h: u16) -> String {
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| view.render(f, f.area(), &Theme::default()))
        .unwrap();
    let buf = term.backend().buffer();
    let text = (0..h)
        .map(|y| {
            (0..w)
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect::<String>()
                .trim_end()
                .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !text.contains("fake-"),
        "{name}: a secret value is on screen"
    );
    if let Some(dir) = std::env::var_os("ISSEI_PICTURES_DIR") {
        let dir = PathBuf::from(dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("{name}.txt")), format!("{text}\n")).unwrap();
    }
    text
}

struct World {
    _tmp: tempfile::TempDir,
    tmp: PathBuf,
    ws: Shared,
}

/// A store, and a repo `widget-api` (node-single's apps) with a .env.
fn world() -> World {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().canonicalize().unwrap();
    let repo = path.join("widget-api");
    copy_dir(&fixture("node-single"), &repo);
    std::fs::write(
        repo.join(".env"),
        "WIDGET_API_TOKEN=fake-token-1\nSHARED_DB_PASSWORD=fake-pw-1\n",
    )
    .unwrap();
    let db = Db::open(&path.join("store")).unwrap();
    let ws = Workspace::with_db(db).unwrap().shared();
    World {
        _tmp: tmp,
        tmp: path,
        ws,
    }
}

/// Onboard `widget-api` from its gitops fixture (and `gadget-web` too
/// when `both`), then reload the workspace.
fn onboarded(w: &World, both: bool) {
    let cfg = Config::default();
    let mut ws = w.ws.borrow_mut();
    let draft = detect::scan(&w.tmp.join("widget-api"), &cfg).unwrap();
    projenv::onboard(
        &ws.db,
        &cfg,
        Target::New(draft),
        Answers {
            gitops: Some(fixture("gitops/widget-api")),
            ..Answers::default()
        },
    )
    .unwrap();
    if both {
        let repo = w.tmp.join("gadget-web");
        copy_dir(&fixture("node-single"), &repo);
        std::fs::write(repo.join(".env"), "SHARED_DB_PASSWORD=fake-pw-2\n").unwrap();
        let draft = detect::scan(&repo, &cfg).unwrap();
        projenv::onboard(
            &ws.db,
            &cfg,
            Target::New(draft),
            Answers {
                gitops: Some(fixture("gitops/gadget-web")),
                ..Answers::default()
            },
        )
        .unwrap();
    }
    ws.reload().unwrap();
    let i = ws
        .projects
        .iter()
        .position(|p| p.slug == "widget-api")
        .unwrap();
    ws.select_project(i);
}

#[test]
fn the_onboarding_overlay_asks_library_github_gitops_and_stores() {
    let w = world();
    let bus: EventBus<Msg> = EventBus::new();
    let draft = detect::scan(&w.tmp.join("widget-api"), &Config::default()).unwrap();
    let mut v = DraftReview::new(draft, w.ws.clone(), bus.sender());
    let text = picture("onboard-1-apps", &mut v, 120, 24);
    assert!(
        text.contains("1 apps") && text.contains("2 library?"),
        "{text}"
    );
    assert!(text.contains("web"), "{text}");

    v.on_key(code(KeyCode::Enter));
    let text = picture("onboard-2-library", &mut v, 120, 24);
    assert!(text.contains("Is widget-api a library?"), "{text}");

    v.on_key(key('n'));
    // The env file: the one found, Enter takes it.
    let text = picture("onboard-3-env-file", &mut v, 120, 24);
    assert!(text.contains("3 env file"), "{text}");
    assert!(text.contains("Its env file"), "{text}");
    assert!(text.contains("  .env"), "{text}");
    assert!(text.contains("none — no env file"), "{text}");
    v.on_key(code(KeyCode::Enter));
    let text = picture("onboard-4-github-none-found", &mut v, 120, 24);
    assert!(text.contains("No GitHub remote found"), "{text}");
    v.on_key(code(KeyCode::Enter));

    // A folder that is not a gitops project: nothing stored, the error
    // says what was looked for and which setting changes it, and the
    // typed text stays.
    let bad = w.tmp.join("not-gitops");
    std::fs::create_dir_all(&bad).unwrap();
    type_str(&mut v, &bad.display().to_string());
    assert!(matches!(
        v.on_key(code(KeyCode::Enter)),
        KeyOutcome::Consumed
    ));
    settle(&mut v);
    let text = picture("onboard-5-gitops-error", &mut v, 120, 30);
    assert!(text.contains("not stored:"), "{text}");
    assert!(text.contains("gitops-envs-folder"), "{text}");
    assert!(
        text.contains("leave it empty and press Enter to skip"),
        "{text}"
    );
    assert!(text.contains("not-gitops"), "the typed text stays: {text}");
    assert!(w.ws.borrow().db.list_projects().unwrap().is_empty());

    // The right folder: stored, and the Apps tab is next.
    v.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    type_str(&mut v, &fixture("gitops/widget-api").display().to_string());
    let text = picture("onboard-5-gitops", &mut v, 120, 24);
    assert!(
        text.contains("Gitops for this project: a folder, or the repo's URL (empty: none)"),
        "{text}"
    );
    assert!(matches!(
        v.on_key(code(KeyCode::Enter)),
        KeyOutcome::Consumed
    ));
    settle(&mut v);
    assert_eq!(v.take_goto(), Some(0));
    let ws = w.ws.borrow();
    let p = ws.db.get_project("widget-api").unwrap().unwrap();
    assert_eq!(ws.db.project_envs(p.id.unwrap()).unwrap().len(), 4);
    let n = ws.notice.clone().unwrap_or_default();
    assert!(
        n.starts_with(
            "onboarded `widget-api` · no GitHub · 4 environment(s): dit xq1 pac prod · 2 secret(s)"
        ),
        "{n}"
    );
}

/// Onboard widget-api with the overlay up to the gitops step (the env
/// file found taken, no GitHub).
fn to_gitops(w: &World) -> DraftReview {
    let bus: EventBus<Msg> = EventBus::new();
    let draft = detect::scan(&w.tmp.join("widget-api"), &Config::default()).unwrap();
    let mut v = DraftReview::new(draft, w.ws.clone(), bus.sender());
    v.on_key(code(KeyCode::Enter)); // apps
    v.on_key(key('n')); // not a library
    v.on_key(code(KeyCode::Enter)); // .env
    v.on_key(code(KeyCode::Enter)); // no GitHub
    v
}

#[test]
fn the_gitops_repo_s_url_is_read_through_gh_with_a_pick_list() {
    let w = world();
    w.ws.borrow_mut().gh = std::sync::Arc::new(fake_gh());
    let mut v = to_gitops(&w);
    // What the user did at work: the repo's URL, as the browser shows it.
    v.on_paste("https://github.com/acme/gitops/\n");
    v.on_key(code(KeyCode::Enter));
    let text = picture("onboard-gitops-reading", &mut v, 120, 30);
    assert!(
        text.contains("reading acme/gitops on github.com…"),
        "{text}"
    );
    assert!(text.contains("Esc stops waiting"), "{text}");
    settle(&mut v);
    // Neither folder is named widget-api: pick one.
    let text = picture("onboard-gitops-pick", &mut v, 120, 30);
    assert!(
        text.contains("Several folders in acme/gitops (main) hold values.yaml"),
        "{text}"
    );
    assert!(
        text.contains("apps/svc-a") && text.contains("apps/svc-b"),
        "{text}"
    );
    // Type to filter, then Enter.
    type_str(&mut v, "svc-a");
    let text = picture("onboard-gitops-pick-filtered", &mut v, 120, 30);
    assert!(!text.contains("apps/svc-b"), "{text}");
    v.on_key(code(KeyCode::Enter));
    settle(&mut v);
    assert_eq!(v.take_goto(), Some(0), "stored");
    let ws = w.ws.borrow();
    let p = ws.db.get_project("widget-api").unwrap().unwrap();
    let o = ws.db.onboarding(p.id.unwrap()).unwrap().unwrap();
    assert_eq!(o.gitops_path, None);
    assert_eq!(
        o.gitops_text().as_deref(),
        Some("https://github.com/acme/gitops#apps/svc-a")
    );
    assert_eq!(ws.db.project_envs(p.id.unwrap()).unwrap().len(), 4);
    let n = ws.notice.clone().unwrap_or_default();
    assert!(n.contains("4 environment(s)"), "{n}");
}

#[test]
fn a_wrong_gitops_answer_never_strands_the_user() {
    let w = world();
    // gh is not installed.
    w.ws.borrow_mut().gh = std::sync::Arc::new(GhCli { bin: None });
    let mut v = to_gitops(&w);
    type_str(&mut v, "acme/gitops");
    v.on_key(code(KeyCode::Enter));
    settle(&mut v);
    let text = picture("onboard-gitops-error-no-gh", &mut v, 120, 30);
    assert!(
        text.contains("gh (GitHub's command line) is not installed"),
        "{text}"
    );
    assert!(text.contains("local folder"), "{text}");
    assert!(
        text.contains("› acme/gitops"),
        "the typed text stays: {text}"
    );
    // GitLab: said plainly, the text kept.
    v.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    type_str(
        &mut v,
        "https://gitlab.example.test/acme/ops/-/tree/main/svc-a",
    );
    v.on_key(code(KeyCode::Enter));
    settle(&mut v);
    let text = picture("onboard-gitops-error-gitlab", &mut v, 120, 30);
    assert!(
        text.contains("only GitHub repos are read remotely"),
        "{text}"
    );
    // A file instead of a folder: its folder is used.
    v.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    v.on_paste(&format!(
        "'{}'\n",
        fixture("gitops/widget-api/values.yaml").display()
    ));
    // Esc while it looks stops waiting, the field as it was.
    v.on_key(code(KeyCode::Enter));
    v.on_key(code(KeyCode::Esc));
    let text = picture("onboard-gitops-after-esc", &mut v, 120, 30);
    assert!(text.contains("gitops/widget-api/values.yaml"), "{text}");
    assert!(text.contains("Enter onboard"), "{text}");
    v.on_key(code(KeyCode::Enter));
    settle(&mut v);
    assert_eq!(v.take_goto(), Some(0), "stored from the file's folder");
    let p = w.ws.borrow().db.get_project("widget-api").unwrap().unwrap();
    assert_eq!(
        w.ws.borrow()
            .db
            .onboarding(p.id.unwrap())
            .unwrap()
            .unwrap()
            .gitops_path,
        Some(fixture("gitops/widget-api").canonicalize().unwrap())
    );
}

#[test]
fn a_pasted_github_url_is_tidied_and_odd_keys_do_not_move_a_step() {
    let w = world();
    let bus: EventBus<Msg> = EventBus::new();
    let draft = detect::scan(&w.tmp.join("widget-api"), &Config::default()).unwrap();
    let mut v = DraftReview::new(draft, w.ws.clone(), bus.sender());
    v.on_key(code(KeyCode::Enter));
    // Keys that mean nothing on the library step leave it there.
    for c in ['x', '?', ' ', '1'] {
        v.on_key(key(c));
    }
    let text = picture("onboard-library-odd-keys", &mut v, 120, 24);
    assert!(text.contains("Is widget-api a library?"), "{text}");
    v.on_key(key('n'));
    v.on_key(code(KeyCode::Enter)); // .env
    v.on_paste("  \"https://github.com/acme/widget-api/\"\n");
    v.on_key(code(KeyCode::Enter));
    // Empty gitops: stored with none.
    assert!(matches!(
        v.on_key(code(KeyCode::Enter)),
        KeyOutcome::Goto(0)
    ));
    let ws = w.ws.borrow();
    let p = ws.db.get_project("widget-api").unwrap().unwrap();
    let o = ws.db.onboarding(p.id.unwrap()).unwrap().unwrap();
    assert_eq!(
        o.github.as_deref(),
        Some("https://github.com/acme/widget-api")
    );
}

#[test]
fn an_empty_gitops_answer_skips_it_for_now() {
    let w = world();
    let mut v = to_gitops(&w);
    type_str(&mut v, "/no/such/folder");
    v.on_key(code(KeyCode::Enter));
    settle(&mut v);
    let text = picture("onboard-gitops-error-missing", &mut v, 120, 30);
    assert!(text.contains("no such folder"), "{text}");
    v.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    assert!(matches!(
        v.on_key(code(KeyCode::Enter)),
        KeyOutcome::Goto(0)
    ));
    let ws = w.ws.borrow();
    let p = ws.db.get_project("widget-api").unwrap().unwrap();
    let o = ws.db.onboarding(p.id.unwrap()).unwrap().unwrap();
    assert!(o.gitops().is_none());
    assert_eq!(o.env_file, projenv::EnvFile::File(".env".into()));
}

#[test]
fn the_env_step_offers_every_env_file_a_typed_path_or_none() {
    let w = world();
    let repo = w.tmp.join("widget-api");
    std::fs::remove_file(repo.join(".env")).unwrap();
    std::fs::write(repo.join(".env.local"), "WIDGET_API_TOKEN=fake-local\n").unwrap();
    std::fs::create_dir_all(repo.join("config")).unwrap();
    std::fs::write(repo.join("config/dev.env"), "WIDGET_DEV_KEY=fake-dev\n").unwrap();
    std::fs::write(repo.join("my secrets.txt"), "WIDGET_ODD=fake-odd\n").unwrap();
    let bus: EventBus<Msg> = EventBus::new();
    let draft = detect::scan(&repo, &Config::default()).unwrap();
    // The apps step says the env file was found (no sample is needed).
    let mut v = DraftReview::new(draft, w.ws.clone(), bus.sender());
    v.on_key(code(KeyCode::Enter));
    v.on_key(key('n'));
    let text = picture("onboard-env-files", &mut v, 120, 30);
    assert!(text.contains("2 found"), "{text}");
    assert!(
        text.contains(".env.local") && text.contains("config/dev.env"),
        "{text}"
    );
    // A path that is not there: said, nothing lost.
    type_str(&mut v, "nope.env");
    v.on_key(code(KeyCode::Down));
    v.on_key(code(KeyCode::Enter));
    let text = picture("onboard-env-file-error", &mut v, 120, 30);
    assert!(text.contains("no such file"), "{text}");
    assert!(text.contains("› nope.env"), "{text}");
    // A pasted path with a space, quoted: taken.
    v.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    v.on_paste("\"my secrets.txt\"\n");
    v.on_key(code(KeyCode::Down));
    v.on_key(code(KeyCode::Enter));
    let text = picture("onboard-env-file-taken", &mut v, 120, 24);
    assert!(text.contains("No GitHub remote found"), "{text}");
    v.on_key(code(KeyCode::Esc));
    // Back on the env step: filter to the config one, Enter.
    v.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    type_str(&mut v, "dev");
    v.on_key(code(KeyCode::Enter));
    v.on_key(code(KeyCode::Enter)); // no GitHub
    type_str(&mut v, &fixture("gitops/widget-api").display().to_string());
    v.on_key(code(KeyCode::Enter));
    settle(&mut v);
    assert_eq!(v.take_goto(), Some(0));
    let ws = w.ws.borrow();
    let p = ws.db.get_project("widget-api").unwrap().unwrap();
    let o = ws.db.onboarding(p.id.unwrap()).unwrap().unwrap();
    assert_eq!(o.env_file, projenv::EnvFile::File("config/dev.env".into()));
    // The env file's secrets are the lower envs' (local, dit).
    let secrets: Vec<String> = ws
        .db
        .project_env_vars(p.id.unwrap(), "local")
        .unwrap()
        .into_iter()
        .filter(|s| s.origin == "dotenv")
        .map(|s| s.key)
        .collect();
    assert_eq!(secrets, vec!["WIDGET_DEV_KEY"]);
}

#[test]
fn a_folder_with_no_apps_is_a_library_on_enter() {
    let w = world();
    let bus: EventBus<Msg> = EventBus::new();
    let lib = w.tmp.join("tiny-lib");
    std::fs::create_dir_all(&lib).unwrap();
    let draft = detect::scan(&lib, &Config::default()).unwrap();
    let mut v = DraftReview::new(draft, w.ws.clone(), bus.sender());
    let text = picture("onboard-library-no-apps", &mut v, 120, 16);
    assert!(text.contains("no apps found"), "{text}");
    v.on_key(code(KeyCode::Enter));
    let text = picture("onboard-library-question", &mut v, 120, 20);
    assert!(text.contains("Enter = yes."), "{text}");
    assert!(matches!(
        v.on_key(code(KeyCode::Enter)),
        KeyOutcome::Goto(0)
    ));
    let ws = w.ws.borrow();
    let p = ws.db.get_project("tiny-lib").unwrap().unwrap();
    assert!(ws.db.onboarding(p.id.unwrap()).unwrap().unwrap().library);
}

#[test]
fn the_env_tab_shows_the_store_env_editable_with_secrets_masked() {
    let w = world();
    onboarded(&w, false);
    let bus: EventBus<Msg> = EventBus::new();
    let mut v = ProjectTab::new(
        w.ws.clone(),
        bus.sender(),
        Box::new(EnvGridView::new(w.ws.clone(), bus.sender())),
        false,
    );
    w.ws.borrow_mut().side.focus = false;
    let text = picture("env-tab-store-env", &mut v, 200, 30);
    assert!(
        text.contains("env in the store (launches use it; gitops is imported)"),
        "{text}"
    );
    assert!(text.contains("local (<- dit)"), "{text}");
    assert!(text.contains("WIDGET_HOST"), "{text}");
    assert!(text.contains("localhost"), "{text}");
    assert!(text.contains("••••••••"), "{text}");
    assert!(
        text.contains("local = dit with WIDGET_PORT, WIDGET_HOST local + 2 secrets"),
        "{text}"
    );
    // The keys people could not find are always on screen: the
    // grid's own table, at its foot.
    assert!(text.contains("i edit  / filter  a new key"), "{text}");
    assert!(text.contains("* reveal"), "{text}");
    // `i` edits the cell in place (Esc leaves it).
    v.on_key(key('i'));
    assert!(v.captures_input(), "editing");
    v.on_key(code(KeyCode::Esc));
    assert!(!v.captures_input());
    // `r` reads gitops again: what it did, in three counts.
    v.on_key(key('r'));
    let n = w.ws.borrow().notice.clone().unwrap_or_default();
    assert!(
        n.contains(
            "read from gitops again: 0 added, 0 updated, 0 differs (4 environment(s), 0 new secret(s))"
        ),
        "{n}"
    );
}

#[test]
fn the_apps_tab_says_how_the_project_was_onboarded() {
    let w = world();
    onboarded(&w, false);
    let bus: EventBus<Msg> = EventBus::new();
    let mut v = ProjectView::new(w.ws.clone(), bus.sender());
    let text = picture("apps-tab-onboarding-summary", &mut v, 140, 16);
    assert!(text.contains("GitHub none · gitops "), "{text}");
    assert!(
        text.contains("env from the store: local ← dit, dit, xq1, pac, prod · 2 secret(s)"),
        "{text}"
    );
}

#[test]
fn the_store_tab_lists_the_master_env_with_secrets_masked() {
    let w = world();
    onboarded(&w, true);
    let bus: EventBus<Msg> = EventBus::new();
    let mut v = StoreView::new(w.ws.clone(), bus.sender());
    // Down the tables list to master_env.
    let mut found = false;
    for _ in 0..30 {
        let text = picture("store-tab", &mut v, 160, 30);
        if text.contains("┌ master_env — ") {
            found = true;
            break;
        }
        v.on_key(key('j'));
    }
    assert!(found, "master_env is one of the store's tables");
    let text = picture("store-tab-master-env", &mut v, 160, 30);
    assert!(text.contains("SHARED_AUTH_URL"), "{text}");
    assert!(text.contains("common"), "{text}");
    assert!(text.contains("differs"), "{text}");
    assert!(text.contains("gadget-web,widget-api"), "{text}");
}

#[test]
fn the_run_tab_shows_the_store_env_in_use() {
    let w = world();
    onboarded(&w, false);
    let bus: EventBus<Msg> = EventBus::new();
    let mut v = RunArea::new(w.ws.clone(), bus.sender());
    v.on_key(code(KeyCode::Tab)); // the Apps section
    v.on_key(code(KeyCode::Enter));
    let text = picture("run-tab-store-env", &mut v, 180, 30);
    assert!(text.contains("pre-flight for "), "{text}");
    assert!(text.contains("(local, run)"), "{text}");
    assert!(
        text.contains("env: local = dit with WIDGET_PORT, WIDGET_HOST local + 2 secrets"),
        "{text}"
    );
}

#[test]
fn the_settings_tab_has_the_gitops_group() {
    let w = world();
    let bus: EventBus<Msg> = EventBus::new();
    let mut v = SettingsView::new(w.ws.clone(), bus.sender());
    // To the last gitops field; the view scrolls to the cursor.
    for _ in 0..27 {
        v.on_key(code(KeyCode::Down));
    }
    let text = picture("settings-gitops-group", &mut v, 160, 34);
    assert!(text.contains("gitops  (onboarding"), "{text}");
    assert!(
        text.contains("gitops: values key") && text.contains("environmentVars"),
        "{text}"
    );
    assert!(
        text.contains("gitops: dev env") && text.contains("dit"),
        "{text}"
    );
}

/// The bytes and the modified time of a file: unchanged = untouched.
fn stamp(p: &Path) -> (Vec<u8>, std::time::SystemTime) {
    (
        std::fs::read(p).unwrap(),
        std::fs::metadata(p).unwrap().modified().unwrap(),
    )
}

/// The frame line holding `s`.
fn line_with<'a>(text: &'a str, s: &str) -> &'a str {
    text.lines()
        .find(|l| l.contains(s))
        .unwrap_or_else(|| panic!("no line with {s}:\n{text}"))
}

#[test]
fn the_apps_step_lists_the_vscode_configs_and_stores_the_checked_ones() {
    let w = world();
    let repo = w.tmp.join("vscode-mono");
    copy_dir(&fixture("vscode-mono"), &repo);
    let launch = repo.join(".vscode/launch.json");
    let before = stamp(&launch);
    let bus: EventBus<Msg> = EventBus::new();
    let draft = detect::scan(&repo, &Config::default()).unwrap();
    assert_eq!(stamp(&launch), before, "detection reads only");
    let mut v = DraftReview::new(draft, w.ws.clone(), bus.sender());
    let text = picture("onboard-1-apps-vscode", &mut v, 120, 24);
    assert!(text.contains("found in .vscode/launch.json"), "{text}");
    assert!(!text.contains("issei: "), "issei's own entries: {text}");
    // Widget web runs the root app's program: it is that app's debug
    // setup (6.0.0), checked = taken; the others that can run are
    // checked; the rest say why not.
    let web = line_with(&text, "Widget web");
    assert!(web.contains("[x] Widget web"), "{text}");
    assert!(web.contains("debug setup of widget-web"), "{web}");
    let gadget = line_with(&text, "Gadget worker");
    assert!(gadget.contains("[x] Gadget worker"), "{text}");
    assert!(
        gadget.contains("debugpy service worker") && gadget.contains("python run.py --port 8211"),
        "{gadget}"
    );
    assert!(
        line_with(&text, "Sprocket tool").contains("[x] Sprocket tool"),
        "{text}"
    );
    let attach = line_with(&text, "Attach gadget");
    assert!(attach.contains(" -  Attach gadget"), "{attach}");
    assert!(attach.contains("attach only, nothing to run"), "{attach}");
    assert!(
        line_with(&text, "Current file").contains("needs the open file"),
        "{text}"
    );

    // Space on the first config unchecks it (not taken); on Sprocket tool unchecks
    // it; on a config that cannot run does nothing. `v` flips a role.
    v.on_key(code(KeyCode::Down)); // Widget web
    v.on_key(key(' '));
    v.on_key(code(KeyCode::Down)); // Gadget worker
    v.on_key(key('v'));
    let text = picture("onboard-1-apps-vscode-role", &mut v, 120, 24);
    assert!(
        line_with(&text, "Gadget worker").contains("debugpy task"),
        "{text}"
    );
    v.on_key(key('v'));
    v.on_key(code(KeyCode::Down)); // Sprocket tool
    v.on_key(key(' '));
    v.on_key(code(KeyCode::Down)); // Attach gadget
    v.on_key(key(' '));
    v.on_key(key('v'));
    v.on_key(code(KeyCode::Down)); // Current file
    v.on_key(key(' '));
    v.on_key(code(KeyCode::Down)); // stays on the last row
    let text = picture("onboard-1-apps-vscode-toggled", &mut v, 120, 24);
    assert!(
        line_with(&text, "Widget web").contains("[ ] Widget web"),
        "{text}"
    );
    assert!(
        line_with(&text, "Gadget worker").contains("debugpy service"),
        "{text}"
    );
    assert!(
        line_with(&text, "Sprocket tool").contains("[ ] Sprocket tool"),
        "{text}"
    );
    assert!(
        line_with(&text, "Attach gadget").contains(" -  Attach gadget"),
        "{text}"
    );
    assert!(
        line_with(&text, "Current file").contains(" -  Current file"),
        "{text}"
    );

    // On to the end: no env file, no GitHub, no gitops.
    v.on_key(code(KeyCode::Enter));
    v.on_key(key('n'));
    v.on_key(code(KeyCode::Enter));
    v.on_key(code(KeyCode::Enter));
    assert!(matches!(
        v.on_key(code(KeyCode::Enter)),
        KeyOutcome::Goto(0)
    ));
    let ws = w.ws.borrow();
    let notice = ws.notice.clone().unwrap_or_default();
    assert!(
        notice.contains("1 VS Code launch config(s) as apps"),
        "{notice}"
    );
    let p = ws.db.get_project("vscode-mono").unwrap().unwrap();
    let ids: Vec<&str> = p.apps.iter().map(|a| a.app_id.as_str()).collect();
    // One program is one app: Widget web never makes `widget-web-2`.
    assert_eq!(ids, vec!["widget-web", "gadget-worker"]);
    let web = p.apps.iter().find(|a| a.app_id == "widget-web").unwrap();
    assert_eq!(web.debug_from, None, "unchecked: its setup not taken");
    let g = p.apps.iter().find(|a| a.app_id == "gadget-worker").unwrap();
    assert_eq!(g.name, "Gadget worker");
    assert_eq!(g.dir, PathBuf::from("worker"));
    assert_eq!(g.run, vec!["python", "run.py", "--port", "8211"]);
    assert_eq!(g.debug_kind, issei::model::DebugKind::Debugpy);
    assert_eq!(g.default_port, Some(8211));
    assert_eq!(g.role, issei::model::AppRole::Service);
    // Its env: local has the values, the other envs the keys, blank.
    use issei::model::EnvName;
    let gid = g.id.unwrap();
    let get = |e: EnvName, k: &str| ws.db.env_get(gid, e, k).unwrap();
    assert_eq!(get(EnvName::Local, "GADGET_QUEUE").unwrap().value, "fast");
    let secret = get(EnvName::Local, "GADGET_SECRET_KEY").unwrap();
    assert_eq!(secret.value, "fake-gadget-secret");
    assert!(secret.secret);
    assert_eq!(get(EnvName::Dev, "GADGET_QUEUE").unwrap().value, "");
    drop(ws);
    // Untouched: the launch.json (bytes and mtime) and its folder.
    assert_eq!(stamp(&launch), before, "onboarding reads only");
    let names: Vec<_> = std::fs::read_dir(repo.join(".vscode"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert_eq!(names, vec![std::ffi::OsString::from("launch.json")]);
    let fixture_text = std::fs::read(fixture("vscode-mono/.vscode/launch.json")).unwrap();
    assert_eq!(before.0, fixture_text);
}

#[test]
fn with_no_launch_configs_the_apps_step_is_as_before_and_no_vscode_folder_is_made() {
    let w = world();
    let repo = w.tmp.join("widget-api");
    let bus: EventBus<Msg> = EventBus::new();
    let draft = detect::scan(&repo, &Config::default()).unwrap();
    assert!(draft.vscode.is_empty());
    let mut v = DraftReview::new(draft, w.ws.clone(), bus.sender());
    let text = picture("onboard-1-apps-no-vscode", &mut v, 120, 24);
    assert!(!text.contains("found in"), "{text}");
    let rows: Vec<&str> = text
        .lines()
        .filter(|l| l.contains("[x]") || l.contains("[ ]") || l.contains(" -  "))
        .collect();
    assert_eq!(rows.len(), 1, "{text}");
    assert!(rows[0].contains("[x] web"), "{text}");
    v.on_key(code(KeyCode::Enter));
    v.on_key(key('n'));
    v.on_key(code(KeyCode::Enter));
    v.on_key(code(KeyCode::Enter));
    assert!(matches!(
        v.on_key(code(KeyCode::Enter)),
        KeyOutcome::Goto(0)
    ));
    assert!(
        w.ws.borrow()
            .db
            .get_project("widget-api")
            .unwrap()
            .is_some()
    );
    assert!(!repo.join(".vscode").exists(), "onboarding made a .vscode");
}

#[test]
fn a_long_list_of_launch_configs_scrolls() {
    let w = world();
    let repo = w.tmp.join("many-configs");
    std::fs::create_dir_all(repo.join(".vscode")).unwrap();
    let configs: Vec<String> = (1..=40)
        .map(|i| {
            format!(
                r#"{{ "name": "Thing {i:02}", "type": "node", "request": "launch", "program": "t{i}.js" }}"#
            )
        })
        .collect();
    std::fs::write(
        repo.join(".vscode/launch.json"),
        format!("{{ \"configurations\": [{}] }}", configs.join(",")),
    )
    .unwrap();
    let bus: EventBus<Msg> = EventBus::new();
    let draft = detect::scan(&repo, &Config::default()).unwrap();
    assert_eq!(draft.vscode.len(), 40);
    let mut v = DraftReview::new(draft, w.ws.clone(), bus.sender());
    let text = picture("onboard-1-apps-many", &mut v, 120, 24);
    assert!(
        text.contains("Thing 01") && !text.contains("Thing 40"),
        "{text}"
    );
    v.on_key(code(KeyCode::End));
    v.on_key(key(' '));
    let text = picture("onboard-1-apps-many-end", &mut v, 120, 24);
    assert!(
        line_with(&text, "Thing 40").contains("[ ] Thing 40"),
        "{text}"
    );
}
