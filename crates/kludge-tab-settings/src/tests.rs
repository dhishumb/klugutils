use super::*;
use kludge_storage::{KvStore, StorageResult};
use ratatui::{Terminal, backend::TestBackend};
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Instant;

type Rows = BTreeMap<(String, Vec<u8>), Vec<u8>>;

/// In-memory `KvStore` — enough for the tab's logic.
#[derive(Default)]
struct MemKv(Mutex<Rows>);

impl KvStore for MemKv {
    fn get(&self, t: &str, k: &[u8]) -> StorageResult<Option<Vec<u8>>> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .get(&(t.to_string(), k.to_vec()))
            .cloned())
    }
    fn put(&self, t: &str, k: &[u8], v: &[u8]) -> StorageResult<()> {
        self.0
            .lock()
            .unwrap()
            .insert((t.to_string(), k.to_vec()), v.to_vec());
        Ok(())
    }
    fn delete(&self, t: &str, k: &[u8]) -> StorageResult<()> {
        self.0.lock().unwrap().remove(&(t.to_string(), k.to_vec()));
        Ok(())
    }
    fn iter(&self, t: &str, skip: usize, limit: usize) -> StorageResult<Vec<(Vec<u8>, Vec<u8>)>> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|((tt, _), _)| tt == t)
            .skip(skip)
            .take(limit)
            .map(|((_, k), v)| (k.clone(), v.clone()))
            .collect())
    }
    fn iter_keys(&self, t: &str, skip: usize, limit: usize) -> StorageResult<Vec<Vec<u8>>> {
        Ok(self
            .iter(t, skip, limit)?
            .into_iter()
            .map(|(k, _)| k)
            .collect())
    }
    fn len(&self, t: &str) -> StorageResult<usize> {
        Ok(self.iter(t, 0, usize::MAX)?.len())
    }
    fn clear(&self, t: &str) -> StorageResult<()> {
        self.0.lock().unwrap().retain(|(tt, _), _| tt != t);
        Ok(())
    }
    fn tables(&self) -> StorageResult<Vec<String>> {
        Ok(Vec::new())
    }
    fn flush(&self) -> StorageResult<()> {
        Ok(())
    }
}

#[derive(Clone, Default)]
struct MemClip(Arc<Mutex<String>>);

impl Clip for MemClip {
    fn get(&mut self) -> Result<String, String> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn set(&mut self, text: &str) -> Result<(), String> {
        *self.0.lock().unwrap() = text.to_string();
        Ok(())
    }
}

/// The shell's validator, minus the parsers only `kludge-core` has: the
/// real `Config` for config and profiles, TOML syntax for the rest.
fn validate(name: &str, text: &str) -> Result<(), String> {
    text.parse::<DocumentMut>().map_err(|e| e.to_string())?;
    match name {
        doc::CONFIG => kludge_config::Config::from_toml_str(text).map(|_| ()),
        n if n.starts_with(doc::PROFILE_PREFIX) => {
            kludge_config::Config::from_toml_str(text).map(|_| ())
        }
        _ => Ok(()),
    }
}

fn defaults(name: &str) -> &'static str {
    match name {
        doc::CONFIG => "# built-in\n[editor]\ntab_width = 4\n",
        _ => "",
    }
}

const SCHEMA: DocSchema = DocSchema {
    validate,
    default_text: defaults,
};

const DOC: &str = "# my config\n[editor]\n# width of a tab\ntab_width = 2 # spaces\nwrap = false\n\n[ui]\n# popups\noverlay_background = \"none\"\n";

struct Fx {
    tab: SettingsTab,
    store: ConfigStore,
    clip: MemClip,
}

fn fx_with(kv: KvHandle, text: Option<&str>) -> Fx {
    let store = ConfigStore::new(kv.clone());
    if let Some(t) = text {
        store.save(doc::CONFIG, t).unwrap();
    }
    let clip = MemClip::default();
    let mut tab = SettingsTab::with_clip(kv, SCHEMA, Box::new(clip.clone()));
    screen(&mut tab);
    settle(&mut tab);
    Fx { tab, store, clip }
}

fn fx(text: Option<&str>) -> Fx {
    fx_with(Arc::new(MemKv::default()), text)
}

fn settle(tab: &mut SettingsTab) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        tab.poll();
        if !tab.busy() || Instant::now() > deadline {
            return;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn screen(tab: &mut SettingsTab) -> String {
    let mut term = Terminal::new(TestBackend::new(100, 30)).unwrap();
    term.draw(|f| tab.render(f, f.area())).unwrap();
    let buf = term.backend().buffer().clone();
    (0..buf.area.height)
        .map(|y| {
            let row: String = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
            row.trim_end().to_string() + "\n"
        })
        .collect()
}

fn press(tab: &mut SettingsTab, code: KeyCode) {
    tab.handle_event(&Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
}

/// Type `s`: `\n` is Enter, `\x1b` is Esc.
fn keys(tab: &mut SettingsTab, s: &str) {
    for c in s.chars() {
        let code = match c {
            '\n' => KeyCode::Enter,
            '\x1b' => KeyCode::Esc,
            c => KeyCode::Char(c),
        };
        let mods = if c.is_ascii_uppercase() {
            KeyModifiers::SHIFT
        } else {
            KeyModifiers::NONE
        };
        tab.handle_event(&Event::Key(KeyEvent::new(code, mods)));
    }
}

fn row(tab: &SettingsTab) -> Row {
    tab.current_row().cloned().expect("a row under the cursor")
}

fn stored(f: &Fx) -> String {
    f.store.load(doc::CONFIG).unwrap().unwrap()
}

/// Plan test 8: editing `editor.tab_width` writes `4` typed as integer;
/// `a` under `[editor]` adds `foo = "bar"`; `d` removes it; comments
/// survive (byte compare outside the changed line).
#[test]
fn grid_edit_add_delete_keep_everything_else() {
    let mut f = fx(Some(DOC));
    assert_eq!(f.tab.current_text().as_deref(), Some(DOC));
    keys(&mut f.tab, "j");
    assert_eq!(row(&f.tab).label, "tab_width");
    keys(&mut f.tab, "\n");
    assert!(f.tab.captures_input(), "the inline editor owns the keys");
    keys(&mut f.tab, "cc4\n");
    assert!(!f.tab.captures_input(), "Enter applied and closed it");
    let r = row(&f.tab);
    assert_eq!(
        (r.label.as_str(), r.value.as_str(), r.ty),
        ("tab_width", "4", "int")
    );
    keys(&mut f.tab, "w");
    settle(&mut f.tab);
    let edited = DOC.replace("tab_width = 2 # spaces", "tab_width = 4 # spaces");
    assert_eq!(
        stored(&f),
        edited,
        "only the value changed; comments and layout kept"
    );
    let changed: Vec<(usize, &str)> = DOC
        .lines()
        .zip(stored(&f).lines().map(str::to_string).collect::<Vec<_>>())
        .enumerate()
        .filter(|(_, (a, b))| a != b)
        .map(|(i, (a, _))| (i, a))
        .collect();
    assert_eq!(changed, vec![(3, "tab_width = 2 # spaces")]);
    assert!(matches!(
        f.tab.take_pending_action(),
        Some(TabAction::ConfigChanged)
    ));
    assert_eq!(f.tab.status_text(), Some("saved config"));
    f.tab
        .config_changed(&Arc::new(kludge_config::Config::default()));
    assert_eq!(
        f.tab.status_text(),
        Some(
            "saved config | reloaded | live: leader, decorations, git repos, keymap; the rest on next open"
        )
    );

    // `a` under [editor]: key, then a TOML value.
    keys(&mut f.tab, "afoo\n\"bar\"\n");
    assert_eq!(grid::describe(&row(&f.tab).path), "editor.foo");
    keys(&mut f.tab, "w");
    settle(&mut f.tab);
    let added = edited.replace("wrap = false\n", "wrap = false\nfoo = \"bar\"\n");
    assert_eq!(stored(&f), added);

    // `d` removes it, after a confirm.
    keys(&mut f.tab, "d");
    assert!(f.tab.captures_input(), "the confirm owns the next key");
    keys(&mut f.tab, "y");
    keys(&mut f.tab, "w");
    settle(&mut f.tab);
    assert_eq!(stored(&f), edited);
    let history = f.store.history(doc::CONFIG).unwrap();
    assert_eq!(history.len(), 3, "each save kept the text it replaced");
    assert_eq!(history[2].text, DOC);
}

/// Plan test 9: an invalid document is rejected with its line number and
/// the row is unchanged.
#[test]
fn raw_mode_rejects_an_invalid_document_with_its_line() {
    let mut f = fx(Some(DOC));
    keys(&mut f.tab, "R");
    assert!(f.tab.captures_input());
    // Line 4 is `tab_width = 2 # spaces`.
    keys(&mut f.tab, ":4\ncctab_width = \"x\"\x1b:w\n");
    let status = f.tab.status_text().unwrap_or_default().to_string();
    assert!(status.starts_with("not saved: line 4: "), "{status}");
    assert!(status.contains("invalid type"), "{status}");
    assert!(!f.tab.busy(), "nothing was sent to the store");
    settle(&mut f.tab);
    assert_eq!(stored(&f), DOC, "the row is unchanged");
    assert!(f.tab.captures_input(), "still in raw mode, edit kept");
    let Mode::Raw { buffer, .. } = &f.tab.mode else {
        panic!("left raw mode");
    };
    assert!(buffer.has_unsaved_changes());
    assert!(buffer.text().contains("tab_width = \"x\""));

    // A syntax error names its line too.
    keys(&mut f.tab, "cc[editor\x1b:w\n");
    let status = f.tab.status_text().unwrap_or_default().to_string();
    assert!(status.starts_with("not saved: line 4: "), "{status}");

    // Fix it and `:wq`: saved, back on the grid.
    keys(&mut f.tab, "cctab_width = 3\x1b:wq\n");
    assert!(!f.tab.captures_input(), "back on the grid");
    settle(&mut f.tab);
    assert_eq!(
        stored(&f),
        DOC.replace("tab_width = 2 # spaces", "tab_width = 3")
    );
    assert!(matches!(
        f.tab.take_pending_action(),
        Some(TabAction::ConfigChanged)
    ));
    assert!(screen(&mut f.tab).contains("tab_width"));
}

#[test]
fn raw_mode_leaves_on_q_and_esc_when_clean_and_warns_when_dirty() {
    let mut f = fx(Some(DOC));
    keys(&mut f.tab, "R");
    keys(&mut f.tab, "q");
    assert!(!f.tab.captures_input(), "q leaves a clean buffer");
    keys(&mut f.tab, "R\x1b");
    assert!(!f.tab.captures_input(), "Esc too");
    keys(&mut f.tab, "Rx");
    keys(&mut f.tab, "q");
    assert!(f.tab.captures_input(), "a dirty buffer stays");
    keys(&mut f.tab, ":q!\n");
    assert!(!f.tab.captures_input());
    assert_eq!(f.tab.current_text().as_deref(), Some(DOC), "discarded");
}

#[test]
fn folding_a_table_hides_its_keys() {
    let mut f = fx(Some(DOC));
    assert!(screen(&mut f.tab).contains("tab_width"));
    keys(&mut f.tab, "zc");
    let s = screen(&mut f.tab);
    assert!(s.contains("+ [editor]"), "{s}");
    assert!(!s.contains("tab_width") && !s.contains("wrap"), "{s}");
    assert!(s.contains("overlay_background"), "{s}");
    keys(&mut f.tab, "zo");
    assert!(screen(&mut f.tab).contains("tab_width"));
    // `za` on a value folds the table it is in.
    keys(&mut f.tab, "jza");
    assert!(!screen(&mut f.tab).contains("tab_width"));
    assert_eq!(
        row(&f.tab).label,
        "[editor]",
        "the cursor moved to the header"
    );
}

#[test]
fn the_filter_matches_values() {
    let mut f = fx(Some(DOC));
    keys(&mut f.tab, "/NONE\n");
    let vis: Vec<String> = f
        .tab
        .visible()
        .into_iter()
        .map(|i| f.tab.loaded.as_ref().unwrap().rows[i].label.clone())
        .collect();
    assert_eq!(vis, vec!["[ui]", "overlay_background"]);
    assert!(screen(&mut f.tab).contains("filter: NONE"));
    press(&mut f.tab, KeyCode::Esc);
    assert_eq!(f.tab.visible().len(), 5, "Esc clears it");
}

#[test]
fn adding_an_array_stores_an_array() {
    let mut f = fx(Some(DOC));
    keys(&mut f.tab, "anums\n[1, 2]\n");
    let r = row(&f.tab);
    assert_eq!((r.value.as_str(), r.ty), ("[1, 2]", "arr"));
    keys(&mut f.tab, "w");
    settle(&mut f.tab);
    assert!(
        stored(&f).contains("wrap = false\nnums = [1, 2]\n"),
        "{}",
        stored(&f)
    );
    // Not TOML: kept as a string, and the status says so.
    keys(&mut f.tab, "aword\nhello there\n");
    let r = row(&f.tab);
    assert_eq!((r.value.as_str(), r.ty), ("\"hello there\"", "str"));
    assert!(f.tab.status_text().unwrap().contains("stored as a string"));
}

#[test]
fn big_y_yanks_the_document_byte_for_byte() {
    let mut f = fx(Some(DOC));
    keys(&mut f.tab, "Y");
    assert_eq!(*f.clip.0.lock().unwrap(), DOC);
    assert_eq!(*f.clip.0.lock().unwrap(), stored(&f));
}

#[test]
fn yank_and_paste_a_value() {
    let mut f = fx(Some(DOC));
    keys(&mut f.tab, "jy");
    assert_eq!(*f.clip.0.lock().unwrap(), "2");
    keys(&mut f.tab, "jjjy");
    assert_eq!(*f.clip.0.lock().unwrap(), "none", "a string yanks its text");
    *f.clip.0.lock().unwrap() = "8".into();
    keys(&mut f.tab, "kkkp");
    let r = row(&f.tab);
    assert_eq!(
        (r.label.as_str(), r.value.as_str(), r.ty),
        ("tab_width", "8", "int")
    );
    *f.clip.0.lock().unwrap() = "a\nb\n".into();
    keys(&mut f.tab, "p");
    assert!(f.tab.status_text().unwrap().contains("2 lines"));
    assert_eq!(row(&f.tab).value, "8", "a block is refused");
}

#[test]
fn history_restore_makes_a_new_history_entry() {
    let mut f = fx(Some(DOC));
    keys(&mut f.tab, "j\ncc9\nw");
    settle(&mut f.tab);
    assert_eq!(f.store.history(doc::CONFIG).unwrap().len(), 1);
    keys(&mut f.tab, "u");
    settle(&mut f.tab);
    let s = screen(&mut f.tab);
    assert!(s.contains("history: config"), "{s}");
    assert!(s.contains("+1 -1"), "{s}");
    assert!(
        s.contains("-tab_width = 9 # spaces") && s.contains("+tab_width = 2 # spaces"),
        "{s}"
    );
    keys(&mut f.tab, "\n");
    settle(&mut f.tab);
    assert_eq!(stored(&f), DOC, "restored");
    assert_eq!(
        f.store.history(doc::CONFIG).unwrap().len(),
        2,
        "the restore made an entry"
    );
    assert_eq!(f.tab.current_text().as_deref(), Some(DOC));
    assert!(matches!(
        f.tab.take_pending_action(),
        Some(TabAction::ConfigChanged)
    ));
    keys(&mut f.tab, "u");
    settle(&mut f.tab);
    press(&mut f.tab, KeyCode::Esc);
    assert!(!f.tab.captures_input(), "Esc leaves history");
}

#[test]
fn a_never_saved_document_shows_its_default_and_saves_nothing_until_edited() {
    let mut f = fx(None);
    assert_eq!(f.tab.current_text().as_deref(), Some(defaults(doc::CONFIG)));
    assert!(screen(&mut f.tab).contains("(built-in default)"));
    keys(&mut f.tab, "w");
    settle(&mut f.tab);
    assert_eq!(f.store.load(doc::CONFIG).unwrap(), None);
}

#[test]
fn the_tree_opens_documents_and_environment_placeholders() {
    let kv: KvHandle = Arc::new(MemKv::default());
    ConfigStore::new(kv.clone())
        .save("profile:work", "[editor]\ntab_width = 3\n")
        .unwrap();
    let mut f = fx_with(kv, Some(DOC));
    let s = screen(&mut f.tab);
    for want in [
        "Config",
        "keymaps",
        "profiles/",
        "work",
        "Environments",
        "sandbox",
    ] {
        assert!(s.contains(want), "{want}:\n{s}");
    }
    // h, then down to `work` (config keymaps debug rules work).
    keys(&mut f.tab, "hjjjjl");
    settle(&mut f.tab);
    assert_eq!(f.tab.loaded.as_ref().unwrap().name, "profile:work");
    keys(&mut f.tab, "hjl");
    let s = screen(&mut f.tab);
    assert!(s.contains("phase 3"), "{s}");
    assert!(f.tab.loaded.is_none());

    // Unsaved edits ask before another document opens.
    keys(&mut f.tab, "kl");
    settle(&mut f.tab);
    keys(&mut f.tab, "j\ncc7\n");
    keys(&mut f.tab, "hkl");
    assert!(f.tab.captures_input(), "confirm first");
    keys(&mut f.tab, "n");
    assert_eq!(f.tab.loaded.as_ref().unwrap().name, "profile:work");
}

#[test]
fn a_reload_elsewhere_refreshes_a_clean_grid() {
    let mut f = fx(Some(DOC));
    f.store
        .save(doc::CONFIG, "[editor]\ntab_width = 6\n")
        .unwrap();
    f.tab
        .config_changed(&Arc::new(kludge_config::Config::default()));
    settle(&mut f.tab);
    assert_eq!(
        f.tab.current_text().as_deref(),
        Some("[editor]\ntab_width = 6\n")
    );
}

#[test]
fn every_state_renders_ascii_only() {
    let mut f = fx(Some(DOC));
    let mut shots = vec![screen(&mut f.tab)];
    keys(&mut f.tab, "j\n");
    shots.push(screen(&mut f.tab));
    keys(&mut f.tab, "\x1ba");
    shots.push(screen(&mut f.tab));
    keys(&mut f.tab, "\x1bd");
    shots.push(screen(&mut f.tab));
    keys(&mut f.tab, "nR");
    shots.push(screen(&mut f.tab));
    keys(&mut f.tab, "q");
    keys(&mut f.tab, "gj\ncc5\nw");
    settle(&mut f.tab);
    keys(&mut f.tab, "u");
    settle(&mut f.tab);
    shots.push(screen(&mut f.tab));
    for s in &shots {
        assert!(
            s.chars()
                .all(|c| c.is_ascii() || ('\u{2500}'..='\u{259F}').contains(&c)),
            "{s}"
        );
    }
    if std::env::var_os("SETTINGS_DUMP").is_some() {
        for s in &shots {
            println!("{s}\n----");
        }
    }
}

fn lance(tag: &str) -> (KvHandle, tokio::runtime::Runtime, std::path::PathBuf) {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let dir = std::env::temp_dir().join(format!("kludge-settings-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let kv = kludge_storage::LanceStore::open(dir.join("lance"), rt.handle().clone()).unwrap();
    (Arc::new(kv), rt, dir)
}

/// A config the size the plan measures (~300 lines): the built-in
/// default's first 300 lines, cut at a table boundary.
fn big_config() -> String {
    let all = kludge_config::DEFAULT_TOML;
    let lines: Vec<&str> = all.lines().collect();
    let mut end = lines.len().min(300);
    while end < lines.len() && !lines[end].starts_with('[') {
        end += 1;
    }
    lines[..end].join("\n") + "\n"
}

/// Measurement: opening the tab on a ~300-line `config` (first render
/// -> store read on the worker -> parse -> rows -> the grid drawn).
/// Target under 20 ms. Run with
/// `cargo test --release -p kludge-tab-settings -- --ignored --nocapture measure_`.
#[test]
#[ignore]
fn measure_open_on_a_300_line_config() {
    let (kv, _rt, dir) = lance("open");
    let text = big_config();
    ConfigStore::new(kv.clone())
        .save(doc::CONFIG, &text)
        .unwrap();
    let mut samples = Vec::new();
    let mut read = Duration::ZERO;
    for _ in 0..20 {
        let mut tab = SettingsTab::with_clip(kv.clone(), SCHEMA, Box::new(MemClip::default()));
        let t0 = Instant::now();
        screen(&mut tab);
        while tab.loaded.is_none() {
            tab.poll();
            std::thread::yield_now();
        }
        let s = screen(&mut tab);
        samples.push(t0.elapsed());
        read = tab.last_open.unwrap_or_default();
        assert!(s.contains("[editor]") || s.contains("["), "{s}");
    }
    samples.sort();
    let lines = text.lines().count();
    println!(
        "open {lines}-line config: median {:?}, max {:?} (store read {:?})",
        samples[samples.len() / 2],
        samples[samples.len() - 1],
        read
    );
    assert!(samples[samples.len() / 2] < Duration::from_millis(20));
    let _ = std::fs::remove_dir_all(&dir);
}
