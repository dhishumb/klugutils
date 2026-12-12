use super::*;
use kludge_storage::{EnvStore, KvStore, Section, StorageResult};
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

/// Type `s`: `\n` is Enter, `\x1b` is Esc, `\t` is Tab, `\x08` is
/// Backspace.
fn keys(tab: &mut SettingsTab, s: &str) {
    for c in s.chars() {
        let code = match c {
            '\n' => KeyCode::Enter,
            '\x1b' => KeyCode::Esc,
            '\t' => KeyCode::Tab,
            '\x08' => KeyCode::Backspace,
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
    assert!(f.tab.captures_input(), "the edit form owns the keys");
    keys(&mut f.tab, "\x084\n");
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

    // `a` under [editor]: key, Tab, a TOML value.
    keys(&mut f.tab, "afoo\t\"bar\"\n");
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
    keys(&mut f.tab, "anums\t[1, 2]\n");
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
    keys(&mut f.tab, "aword\thello there\n");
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
    keys(&mut f.tab, "j\n\x089\nw");
    settle(&mut f.tab);
    assert_eq!(f.store.history(doc::CONFIG).unwrap().len(), 1);
    keys(&mut f.tab, "u");
    settle(&mut f.tab);
    let s = screen(&mut f.tab);
    assert!(s.contains("history: config"), "{s}");
    // A list, nothing typed: the shell's leader chords apply here.
    assert!(f.tab.captures_input() && f.tab.allows_leader());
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

/// A saved document may list fewer keys than the built-in default (a save
/// is never rewritten), so its title points at the full list.
#[test]
fn a_saved_document_points_at_the_full_default() {
    let mut f = fx(Some(DOC));
    let s = screen(&mut f.tab);
    assert!(
        s.contains("every key: kludge config export --defaults "),
        "{s}"
    );
    assert!(!s.contains("(built-in default)"), "{s}");
    assert_eq!(
        defaults_hint(doc::KEYMAPS),
        " | every key: kludge config export --defaults keymaps"
    );
    assert_eq!(
        defaults_hint("profile:work"),
        " | every key: kludge config export --defaults"
    );
    let mut g = fx(None);
    assert!(!screen(&mut g.tab).contains("every key:"));
}

#[test]
fn the_tree_opens_documents_and_environments() {
    let kv: KvHandle = Arc::new(MemKv::default());
    ConfigStore::new(kv.clone())
        .save("profile:work", "[editor]\ntab_width = 3\n")
        .unwrap();
    EnvStore::new(kv.clone()).seed_defaults().unwrap();
    let mut f = fx_with(kv, Some(DOC));
    let s = screen(&mut f.tab);
    for want in [
        "Config",
        "keymaps",
        "Overlays",
        "overlay:work",
        "Profiles",
        "sandbox",
    ] {
        assert!(s.contains(want), "{want}:\n{s}");
    }
    assert!(
        !s.contains("Environments") && !s.contains("profile:work"),
        "{s}"
    );
    // h, then down to `work` (config keymaps debug rules work).
    keys(&mut f.tab, "hjjjjl");
    settle(&mut f.tab);
    assert_eq!(f.tab.loaded.as_ref().unwrap().name, "profile:work");
    keys(&mut f.tab, "hjl");
    settle(&mut f.tab);
    let s = screen(&mut f.tab);
    assert!(s.contains("profile: local"), "{s}");
    assert!(f.tab.loaded.is_none());
    assert_eq!(f.tab.env.as_ref().unwrap().name, "local");

    // Unsaved edits ask before another document opens.
    keys(&mut f.tab, "hkl");
    settle(&mut f.tab);
    assert!(
        screen(&mut f.tab).contains("overlay:work"),
        "the grid names the overlay"
    );
    keys(&mut f.tab, "j\n\x087\n");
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
    keys(&mut f.tab, "gj\n\x085\nw");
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

fn real_store(tag: &str) -> (KvHandle, tokio::runtime::Runtime, std::path::PathBuf) {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let dir = std::env::temp_dir().join(format!("kludge-settings-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let kv = kludge_storage::SqliteStore::open(dir.join("kludge.db")).unwrap();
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
    let (kv, _rt, dir) = real_store("open");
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

/// Item 3: `a` opens a compact two-field form (at most 5 rows) that
/// says where the property goes; typing / Tab / Enter add the row; Esc
/// leaves the document unchanged. `A` and `Enter` use one-field forms.
#[test]
fn the_add_form_is_compact_and_esc_changes_nothing() {
    let mut f = fx(Some(DOC));
    keys(&mut f.tab, "j");
    keys(&mut f.tab, "a");
    let s = screen(&mut f.tab);
    assert!(s.contains("add property under [editor]"), "{s}");
    assert!(s.contains("key   [") && s.contains("value ["), "{s}");
    assert!(s.contains("Enter add   Tab next field   Esc cancel"), "{s}");
    let Mode::Form { form, .. } = &f.tab.mode else {
        panic!("a opens the form");
    };
    let r = form.rect(Rect::new(0, 0, 76, 29));
    assert!(r.height <= 5, "{r:?}");
    // The form's rows on screen: title border .. bottom border.
    let top = s
        .lines()
        .position(|l| l.contains("add property under"))
        .unwrap();
    let bottom = s
        .lines()
        .skip(top + 1)
        .position(|l| l.contains("Esc cancel"))
        .unwrap();
    assert!(bottom + 3 <= 5, "the popup is 4-5 rows, not a buffer");
    keys(&mut f.tab, "indent\t8");
    keys(&mut f.tab, "\x1b");
    assert!(!f.tab.captures_input());
    assert_eq!(f.tab.current_text().as_deref(), Some(DOC), "Esc: unchanged");

    keys(&mut f.tab, "aindent\t8\n");
    assert_eq!(grid::describe(&row(&f.tab).path), "editor.indent");
    assert_eq!(row(&f.tab).ty, "int");

    // `Enter` on a value: prefilled, one field.
    keys(&mut f.tab, "gj\n");
    let s = screen(&mut f.tab);
    assert!(s.contains("edit editor.tab_width"), "{s}");
    let Mode::Form { form, .. } = &f.tab.mode else {
        panic!("Enter opens the form");
    };
    assert_eq!(form.value(0), "2");
    keys(&mut f.tab, "\x1b");
    // `A`: one field.
    keys(&mut f.tab, "A");
    let Mode::Form { form, .. } = &f.tab.mode else {
        panic!("A opens the form");
    };
    assert_eq!(form.rect(Rect::new(0, 0, 76, 29)).height, 4);
    keys(&mut f.tab, "extra.inner\n");
    assert!(f.tab.current_text().unwrap().contains("[extra.inner]"));
}

// -- profiles (plan phase 3; two parts since v3.11) ---------------------------

const SECRET: &str = "s3cr3t-Value-42";

/// A tab with the five seeded profiles, `dev` holding a plain http var
/// and an http secret, opened on `dev` with the grid focused (cursor on
/// the `[http]` header).
fn env_fx() -> Fx {
    let kv: KvHandle = Arc::new(MemKv::default());
    let env = EnvStore::new(kv.clone());
    env.seed_defaults().unwrap();
    // These tests are about the grid's parts: start the seeded profiles
    // without their empty cloud keys (`kludge-storage` tests those).
    for mut p in env.load_all().unwrap() {
        p.env.clear();
        env.save(&p).unwrap();
    }
    let mut dev = env.load("dev").unwrap().unwrap();
    dev.set(Section::Http, "BASE_URL", "http://dev.example");
    dev.set(Section::Http, "API_TOKEN", SECRET);
    env.save(&dev).unwrap();
    let mut f = fx_with(kv, Some(DOC));
    f.tab.open_env("dev");
    f.tab.focus = Focus::Grid;
    settle(&mut f.tab);
    assert_eq!(f.tab.env.as_ref().map(|d| d.name.as_str()), Some("dev"));
    f
}

fn env_store(f: &Fx) -> EnvStore {
    f.tab.env_store.clone()
}

fn work_var(f: &Fx, key: &str) -> Option<String> {
    f.tab
        .env
        .as_ref()
        .and_then(|d| d.work.lookup(key))
        .map(|v| v.value.clone())
}

fn work_secret(f: &Fx, s: Section, key: &str) -> bool {
    f.tab
        .env
        .as_ref()
        .and_then(|d| d.work.get(s, key))
        .is_some_and(|v| v.secret)
}

fn no_secret(s: &str) {
    assert!(!s.contains(SECRET), "the secret is on screen:\n{s}");
}

/// Plan test 12: a secret renders as `********`; `v` reveals and hides;
/// `y` copies the real value; the status line never shows it.
#[test]
fn secrets_are_masked_revealed_and_yanked_real() {
    let mut f = env_fx();
    let s = screen(&mut f.tab);
    assert!(s.contains("API_TOKEN") && s.contains("********"), "{s}");
    assert!(
        s.contains("[secret]") && s.contains("http://dev.example"),
        "{s}"
    );
    assert!(s.contains("- [http]") && s.contains("- [env]"), "{s}");
    no_secret(&s);
    assert!(
        work_secret(&f, Section::Http, "API_TOKEN"),
        "flagged by name"
    );
    keys(&mut f.tab, "jj");
    keys(&mut f.tab, "y");
    assert_eq!(*f.clip.0.lock().unwrap(), SECRET, "y copies the real value");
    no_secret(&screen(&mut f.tab));
    keys(&mut f.tab, "v");
    let s = screen(&mut f.tab);
    assert!(s.contains(SECRET) && s.contains("[secret, shown]"), "{s}");
    keys(&mut f.tab, "v");
    no_secret(&screen(&mut f.tab));
    // Editing a hidden secret starts empty; Esc keeps the stored value.
    keys(&mut f.tab, "\n");
    no_secret(&screen(&mut f.tab));
    keys(&mut f.tab, "\x1b\x1b");
    assert_eq!(work_var(&f, "API_TOKEN").as_deref(), Some(SECRET));
    assert!(!f.tab.env.as_ref().unwrap().dirty());
    // ... and Enter sets a new one without drawing it anywhere.
    keys(&mut f.tab, "\nrotated");
    assert!(!screen(&mut f.tab).contains("rotated"), "typed as *s");
    keys(&mut f.tab, "\n");
    assert_eq!(work_var(&f, "API_TOKEN").as_deref(), Some("rotated"));
    let s = screen(&mut f.tab);
    assert!(!s.contains("rotated"), "{s}");
    assert!(f.tab.status_text().unwrap().contains("API_TOKEN set"));
}

/// Plan test 14: three pasted `.env` lines add three vars, one replacing
/// an existing key (reported); `V` over two then `y` yanks two lines;
/// raw `:w` with `NOEQUALS` on a line saves nothing; a masked secret is
/// written back unchanged unless replaced.
#[test]
fn blocks_paste_range_yank_and_raw_mode() {
    let mut f = env_fx();
    *f.clip.0.lock().unwrap() =
        "# from a teammate\nBASE_URL=http://new\nDB_URL=postgres://x\nexport DB_PASSWORD='pw'\n"
            .into();
    keys(&mut f.tab, "p");
    assert_eq!(f.tab.status_text(), Some("added 2, replaced 1 | w to save"));
    let d = f.tab.env.as_ref().unwrap();
    assert_eq!(d.work.http.len(), 4, "into the cursor's part");
    assert_eq!(work_var(&f, "BASE_URL").as_deref(), Some("http://new"));
    assert!(work_secret(&f, Section::Http, "DB_PASSWORD"));
    // A single line pastes into the current value.
    *f.clip.0.lock().unwrap() = "http://single\n".into();
    keys(&mut f.tab, "gjp");
    assert_eq!(work_var(&f, "BASE_URL").as_deref(), Some("http://single"));
    // A bad block changes nothing.
    *f.clip.0.lock().unwrap() = "A=1\nnope\n".into();
    keys(&mut f.tab, "p");
    assert!(f.tab.status_text().unwrap().contains("line 2"));
    assert!(work_var(&f, "A").is_none());

    // V over two vars, y: two KEY=value lines (real values).
    keys(&mut f.tab, "gjVjy");
    assert_eq!(
        *f.clip.0.lock().unwrap(),
        format!("BASE_URL=http://single\nAPI_TOKEN={SECRET}\n")
    );
    assert!(
        f.tab.env.as_ref().unwrap().anchor.is_none(),
        "the range ends"
    );
    keys(&mut f.tab, "w");
    settle(&mut f.tab);
    assert_eq!(env_store(&f).load("dev").unwrap().unwrap().http.len(), 4);

    // Raw mode: both parts under markers, secrets masked; a bad line
    // saves nothing.
    keys(&mut f.tab, "R");
    let s = screen(&mut f.tab);
    assert!(s.contains("# [http]") && s.contains("# [env]"), "{s}");
    assert!(s.contains("API_TOKEN=********"), "{s}");
    no_secret(&s);
    assert!(!s.contains("DB_PASSWORD=pw"), "{s}");
    let before = env_store(&f).load("dev").unwrap().unwrap();
    // Line 4 (DB_URL) becomes NOEQUALS.
    keys(&mut f.tab, "ggjjjccNOEQUALS\x1b:w\n");
    assert!(f.tab.captures_input(), "still in raw mode");
    let st = f.tab.status_text().unwrap().to_string();
    assert!(st.contains("not saved") && st.contains("line 4"), "{st}");
    settle(&mut f.tab);
    assert_eq!(
        env_store(&f).load("dev").unwrap().unwrap(),
        before,
        "nothing saved"
    );
    // Fix it (DB_URL back), change BASE_URL, leave both secrets masked,
    // add an env var under the [env] marker.
    keys(
        &mut f.tab,
        "ggjjjccDB_URL=postgres://y\x1bggjccBASE_URL=http://raw\x1bGoRUST_LOG=debug\x1b:w\n",
    );
    settle(&mut f.tab);
    let st = f.tab.status_text().unwrap().to_string();
    assert!(
        st.contains("added 1, changed 2") && st.contains("unchanged 2"),
        "{st}"
    );
    let after = env_store(&f).load("dev").unwrap().unwrap();
    let h = Section::Http;
    assert_eq!(
        after.get(h, "API_TOKEN").unwrap().value,
        SECRET,
        "masked = kept"
    );
    assert_eq!(after.get(h, "DB_PASSWORD").unwrap().value, "pw");
    assert_eq!(after.get(h, "BASE_URL").unwrap().value, "http://raw");
    assert_eq!(after.get(Section::Env, "RUST_LOG").unwrap().value, "debug");
    // Replacing the mask stores the new value.
    keys(&mut f.tab, "ggjjccAPI_TOKEN=typed-over\x1b:wq\n");
    settle(&mut f.tab);
    assert!(!f.tab.captures_input(), ":wq went back to the grid");
    assert_eq!(
        env_store(&f)
            .load("dev")
            .unwrap()
            .unwrap()
            .get(h, "API_TOKEN")
            .unwrap()
            .value,
        "typed-over"
    );
    assert!(
        env_store(&f).history("dev").unwrap().len() >= 3,
        "saves kept history"
    );
}

/// Masked secrets survive a raw `:w` that doesn't touch them, even when
/// the rest of the text is rewritten; a line after `# [env]` lands in env.
#[test]
fn raw_write_keeps_stored_secrets_behind_masks() {
    let mut f = env_fx();
    keys(&mut f.tab, "R");
    keys(&mut f.tab, "GoNEW=1\x1b:wq\n");
    settle(&mut f.tab);
    let p = env_store(&f).load("dev").unwrap().unwrap();
    assert_eq!(p.get(Section::Http, "API_TOKEN").unwrap().value, SECRET);
    assert_eq!(p.get(Section::Env, "NEW").unwrap().value, "1");
    assert!(p.get(Section::Http, "API_TOKEN").unwrap().secret);
}

/// `c` on a `V` range copies those vars into the same part of the picked
/// profile.
#[test]
fn range_copy_to_another_profile() {
    let mut f = env_fx();
    keys(&mut f.tab, "jVjc");
    assert!(screen(&mut f.tab).contains("copy 2 vars (same part) to"));
    // The picker lists the others: local qa prod sandbox -> qa.
    keys(&mut f.tab, "j\n");
    settle(&mut f.tab);
    assert_eq!(
        f.tab.status_text(),
        Some("copied 2 vars to qa: added 2, replaced 0")
    );
    let qa = env_store(&f).load("qa").unwrap().unwrap();
    let h = Section::Http;
    assert_eq!(qa.get(h, "API_TOKEN").unwrap().value, SECRET);
    assert!(
        qa.get(h, "API_TOKEN").unwrap().secret,
        "a copied secret stays secret"
    );
    assert_eq!(qa.get(h, "BASE_URL").unwrap().value, "http://dev.example");
    assert!(qa.env.is_empty(), "same part only");
}

/// `E` (all) then `I` round-trips a profile through a `.env` file; a
/// plain file imports into `env` by default.
#[test]
fn export_then_import_round_trips() {
    let mut f = env_fx();
    let dir = std::env::temp_dir().join(format!("kludge-settings-env-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("dev.env");
    let _ = std::fs::remove_file(&file);
    // The form starts with `dev.env` / `env`; an absolute path, part all.
    keys(&mut f.tab, "E");
    for _ in 0.."dev.env".len() {
        press(&mut f.tab, KeyCode::Backspace);
    }
    keys(
        &mut f.tab,
        &format!("{}\t\x08\x08\x08all\n", file.display()),
    );
    settle(&mut f.tab);
    assert!(
        f.tab
            .status_text()
            .unwrap()
            .starts_with("exported 2 vars to"),
        "{:?}",
        f.tab.status_text()
    );
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        text.contains(&format!("API_TOKEN={SECRET}")) && text.starts_with("# [http]\n"),
        "E writes real values: {text}"
    );

    // Into `qa`: confirm with counts, then w.
    f.tab.open_env("qa");
    settle(&mut f.tab);
    keys(&mut f.tab, &format!("I{}\n", file.display()));
    settle(&mut f.tab);
    assert!(f.tab.captures_input(), "confirm first");
    let s = screen(&mut f.tab);
    assert!(
        s.contains("added 2, replaced 0") && s.contains("[http]"),
        "{s}"
    );
    keys(&mut f.tab, "yw");
    settle(&mut f.tab);
    let dev = env_store(&f).load("dev").unwrap().unwrap();
    let qa = env_store(&f).load("qa").unwrap().unwrap();
    assert_eq!(qa.http, dev.http, "round trip, secret flags included");

    // A plain file (no markers, no `http` in its name) goes to env.
    let plain = dir.join("local.env");
    std::fs::write(&plain, "RUST_LOG=info\n").unwrap();
    keys(&mut f.tab, &format!("I{}\n", plain.display()));
    settle(&mut f.tab);
    keys(&mut f.tab, "y");
    assert_eq!(
        f.tab
            .env
            .as_ref()
            .unwrap()
            .work
            .get(Section::Env, "RUST_LOG")
            .unwrap()
            .value,
        "info"
    );
    // Relative paths need the session's directory.
    keys(&mut f.tab, "Irelative.env\n");
    assert!(f.tab.status_text().unwrap().contains("absolute path"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// `s` asks the shell for this session's profile; `profile_changed`
/// marks it.
#[test]
fn s_sets_the_session_profile() {
    let mut f = env_fx();
    keys(&mut f.tab, "s");
    match f.tab.take_pending_action() {
        Some(TabAction::SetProfile(n)) => assert_eq!(n, "dev"),
        _ => panic!("s posts SetProfile"),
    }
    f.tab.profile_changed("dev");
    let s = screen(&mut f.tab);
    assert!(s.contains("active here") && s.contains("dev *"), "{s}");
    assert_eq!(
        f.tab.status_text(),
        Some("profile:dev is active in this session")
    );
}

/// `a` adds (secret by name, typed hidden), `d` on a range deletes after
/// a confirm, `S` toggles secret, `n` / `C` / `D` manage profiles.
#[test]
fn add_delete_secret_and_profile_ops() {
    let mut f = env_fx();
    keys(&mut f.tab, "aDB_PASSWORD\thunter2");
    let s = screen(&mut f.tab);
    assert!(s.contains("add var under [http]"), "{s}");
    assert!(s.contains("*******") && !s.contains("hunter2"), "{s}");
    keys(&mut f.tab, "\n");
    assert!(work_secret(&f, Section::Http, "DB_PASSWORD"));
    keys(&mut f.tab, "gjS");
    assert!(work_secret(&f, Section::Http, "BASE_URL"));
    keys(&mut f.tab, "S");
    assert!(!work_secret(&f, Section::Http, "BASE_URL"));
    keys(&mut f.tab, "Vjd");
    assert!(screen(&mut f.tab).contains("delete 2 vars (BASE_URL, API_TOKEN)?"));
    keys(&mut f.tab, "y");
    assert_eq!(f.tab.env.as_ref().unwrap().work.http.len(), 1);
    // `a` on the [env] header adds to env.
    keys(&mut f.tab, "GaRUST_LOG\tdebug\n");
    assert_eq!(f.tab.env.as_ref().unwrap().work.env.len(), 1);
    keys(&mut f.tab, "w");
    settle(&mut f.tab);
    let dev = env_store(&f).load("dev").unwrap().unwrap();
    assert_eq!((dev.http.len(), dev.env.len()), (1, 1));

    keys(&mut f.tab, "C");
    for _ in 0.."dev-copy".len() {
        press(&mut f.tab, KeyCode::Backspace);
    }
    keys(&mut f.tab, "dev2\n");
    settle(&mut f.tab);
    assert_eq!(f.tab.env.as_ref().unwrap().name, "dev2");
    let dev2 = env_store(&f).load("dev2").unwrap().unwrap();
    assert_eq!(
        (dev2.http.len(), dev2.env.len()),
        (1, 1 + kludge_storage::CLOUD_SEED_KEYS.len()),
        "clone copies both parts, and gets the empty cloud keys it lacked"
    );
    assert_eq!(dev2.get(Section::Env, "RUST_LOG").unwrap().value, "debug");
    assert!(screen(&mut f.tab).contains("dev2"));
    // `n` names are lowercase and carry the cloud keys, empty.
    keys(&mut f.tab, "nScratch\n");
    settle(&mut f.tab);
    assert_eq!(f.tab.env.as_ref().unwrap().name, "scratch");
    let scratch = env_store(&f).load("scratch").unwrap().unwrap();
    assert_eq!(scratch.env.len(), kludge_storage::CLOUD_SEED_KEYS.len());
    assert!(scratch.env.iter().all(|v| v.value.is_empty()));
    keys(&mut f.tab, "Dy");
    settle(&mut f.tab);
    assert!(env_store(&f).load("scratch").unwrap().is_none());
    assert!(
        !f.tab.env_names.contains(&"scratch".to_string()),
        "gone from the tree"
    );
    keys(&mut f.tab, "nbad/name\n");
    assert!(f.tab.status_text().unwrap().contains("bad profile name"));
    assert!(f.tab.captures_input(), "the name form stays open");
    keys(&mut f.tab, "\x1b");
}

/// A key added in the grid (`a`, then `w`) is added, empty, to every
/// other profile but `shared`, as a placeholder with its secret flag; the
/// status says where. There the grid draws it `(unset)`, dimmed; `Enter`
/// then `Enter` (left empty) makes it an ordinary empty value.
#[test]
fn a_key_added_in_the_grid_reaches_every_other_profile_empty() {
    let mut f = env_fx();
    let store = env_store(&f);
    store
        .save(&kludge_storage::EnvProfile::new(
            kludge_storage::SHARED_PROFILE,
        ))
        .unwrap();
    keys(&mut f.tab, "aDB_PASSWORD\thunter2\n");
    keys(&mut f.tab, "w");
    settle(&mut f.tab);
    let status = f.tab.status_text().unwrap_or_default().to_string();
    assert!(
        status.contains("new keys also added, empty, to local, qa, prod, sandbox"),
        "{status}"
    );
    assert!(!status.contains("hunter2"));
    for name in ["local", "qa", "prod", "sandbox"] {
        let p = store.load(name).unwrap().unwrap();
        let v = p.get(Section::Http, "DB_PASSWORD").expect(name);
        assert!(v.placeholder && v.value.is_empty() && v.secret, "{name}");
    }
    let shared = store.load(kludge_storage::SHARED_PROFILE).unwrap().unwrap();
    assert!(shared.get(Section::Http, "DB_PASSWORD").is_none());

    f.tab.open_env("qa");
    f.tab.focus = Focus::Grid;
    settle(&mut f.tab);
    let s = screen(&mut f.tab);
    assert!(s.contains("DB_PASSWORD") && s.contains("(unset)"), "{s}");
    assert_eq!(work_var(&f, "DB_PASSWORD"), None, "no value yet");
    keys(&mut f.tab, "gj\n\nw");
    settle(&mut f.tab);
    let qa = store.load("qa").unwrap().unwrap();
    let v = qa.get(Section::Http, "DB_PASSWORD").unwrap();
    assert!(
        !v.placeholder && v.value.is_empty(),
        "a deliberate empty now"
    );
    assert!(!screen(&mut f.tab).contains("(unset)"));
}

/// Another writer's save reaches a clean profile grid; history lists the
/// versions with every secret masked and restores one.
#[test]
fn follows_other_writers_and_restores_history() {
    let mut f = env_fx();
    let store = env_store(&f);
    let mut p = store.load("dev").unwrap().unwrap();
    p.set(Section::Env, "FROM_ELSEWHERE", "1");
    store.save(&p).unwrap();
    settle(&mut f.tab);
    f.tab.poll();
    settle(&mut f.tab);
    assert_eq!(work_var(&f, "FROM_ELSEWHERE").as_deref(), Some("1"));
    keys(&mut f.tab, "u");
    settle(&mut f.tab);
    let s = screen(&mut f.tab);
    assert!(s.contains("history: profile dev"), "{s}");
    no_secret(&s);
    keys(&mut f.tab, "\n");
    settle(&mut f.tab);
    assert!(
        work_var(&f, "FROM_ELSEWHERE").is_none(),
        "restored the older version"
    );
    assert_eq!(f.tab.status_text(), Some("restored profile dev"));
}

/// Every profile state is ASCII and shows no secret text.
#[test]
fn every_env_state_is_ascii_and_secret_free() {
    let mut f = env_fx();
    let mut shots = vec![screen(&mut f.tab)];
    keys(&mut f.tab, "jVj");
    shots.push(screen(&mut f.tab));
    keys(&mut f.tab, "c");
    shots.push(screen(&mut f.tab));
    keys(&mut f.tab, "\x1b\n");
    shots.push(screen(&mut f.tab));
    keys(&mut f.tab, "\x1bd");
    shots.push(screen(&mut f.tab));
    keys(&mut f.tab, "nR");
    shots.push(screen(&mut f.tab));
    keys(&mut f.tab, "q");
    keys(&mut f.tab, "I");
    shots.push(screen(&mut f.tab));
    keys(&mut f.tab, "\x1ba");
    shots.push(screen(&mut f.tab));
    keys(&mut f.tab, "\x1bu");
    settle(&mut f.tab);
    shots.push(screen(&mut f.tab));
    keys(&mut f.tab, "\x1b");
    for s in &shots {
        no_secret(s);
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

fn ascii_only(s: &str) {
    assert!(
        s.chars()
            .all(|c| c.is_ascii() || ('\u{2500}'..='\u{259F}').contains(&c)),
        "{s}"
    );
}

/// `y` on a table row yanks the table (and sub-tables) as TOML with its
/// header; `p` there merges a fragment - keys overwrite, new ones are
/// added - and leaves the grid dirty until `w`; a fragment that doesn't
/// parse is refused with its line.
#[test]
fn y_on_a_table_yanks_it_and_p_merges_a_fragment() {
    let mut f = fx(Some(DOC));
    assert_eq!(row(&f.tab).label, "[editor]");
    keys(&mut f.tab, "y");
    let y = f.clip.0.lock().unwrap().clone();
    // The header's own comment (the document's first) comes with it.
    assert!(y.starts_with("# my config\n[editor]\n"), "{y}");
    assert!(
        y.contains("tab_width = 2 # spaces") && !y.contains("[ui]"),
        "{y}"
    );
    assert!(
        f.tab
            .status_text()
            .unwrap()
            .starts_with("yanked [editor] as TOML")
    );

    *f.clip.0.lock().unwrap() = "tab_width = 8\nnew_key = \"n\"\n".into();
    keys(&mut f.tab, "p");
    assert_eq!(
        f.tab.status_text(),
        Some("pasted: 2 keys (1 replaced) under [editor] | w to save")
    );
    assert!(f.tab.loaded.as_ref().unwrap().dirty);
    assert_eq!(stored(&f), DOC, "nothing saved before w");
    let s = screen(&mut f.tab);
    assert!(s.contains("config [+]") && s.contains("new_key"), "{s}");
    ascii_only(&s);

    // Not TOML: refused, with the line; the document is as it was.
    let before = f.tab.current_text().unwrap();
    *f.clip.0.lock().unwrap() = "ok = 1\nbad = = 2\n".into();
    keys(&mut f.tab, "p");
    let st = f.tab.status_text().unwrap();
    assert!(st.starts_with("p: not pasted: line 2:"), "{st}");
    assert_eq!(f.tab.current_text().unwrap(), before);

    // The yanked table pasted back (rooted) lands on itself.
    *f.clip.0.lock().unwrap() = y.replace("wrap = false", "wrap = true");
    keys(&mut f.tab, "p");
    assert!(
        f.tab
            .status_text()
            .unwrap()
            .starts_with("pasted: 2 keys (2 replaced)")
    );
    keys(&mut f.tab, "w");
    settle(&mut f.tab);
    let saved = stored(&f);
    assert!(saved.contains("tab_width = 2 # spaces"), "{saved}");
    assert!(
        saved.contains("wrap = true") && saved.contains("new_key = \"n\""),
        "{saved}"
    );
    assert!(
        saved.contains("# width of a tab") && saved.contains("[ui]\n# popups"),
        "{saved}"
    );
    assert!(!saved.contains("[editor.editor]"), "{saved}");
}

/// `P` replaces the whole document from the clipboard: an invalid one is
/// refused by the real parser with its line; a valid one asks (with the
/// line delta) and, on `y`, saves with history; anything else cancels.
#[test]
fn big_p_replaces_the_document_after_validation() {
    let mut f = fx(Some(DOC));
    let history = || f.store.history(doc::CONFIG).unwrap().len();
    let h0 = history();
    *f.clip.0.lock().unwrap() = "[editor]\n\ntab_width = \"x\"\n".into();
    keys(&mut f.tab, "P");
    let st = f.tab.status_text().unwrap().to_string();
    assert!(st.starts_with("P: not replaced: line 3:"), "{st}");
    assert!(matches!(f.tab.mode, Mode::Grid));

    let next = "# moved here\n[editor]\ntab_width = 3\n";
    *f.clip.0.lock().unwrap() = next.into();
    keys(&mut f.tab, "P");
    let s = screen(&mut f.tab);
    assert!(s.contains("replace `config` with the clipboard"), "{s}");
    assert!(s.contains("(3 lines: +2") && s.contains("-8)? y/n"), "{s}");
    ascii_only(&s);
    keys(&mut f.tab, "n");
    assert_eq!(f.tab.status_text(), Some("cancelled"));
    assert_eq!(stored(&f), DOC);

    keys(&mut f.tab, "Py");
    settle(&mut f.tab);
    assert_eq!(stored(&f), next);
    assert_eq!(
        f.store.history(doc::CONFIG).unwrap().len(),
        h0 + 1,
        "history kept"
    );
    assert_eq!(f.tab.current_text().unwrap(), next);
    assert!(!f.tab.loaded.as_ref().unwrap().dirty);
    // The same text again: nothing to do.
    keys(&mut f.tab, "P");
    assert!(f.tab.status_text().unwrap().contains("already"));
    assert!(matches!(f.tab.mode, Mode::Grid));
}

/// Profiles: `Y` yanks the whole profile as marked `.env` text (real
/// values, never shown); `P` replaces both parts from such text after a
/// confirm with counts, saved with history; a bad line is refused.
#[test]
fn big_y_and_p_on_a_profile() {
    let mut f = env_fx();
    keys(&mut f.tab, "Y");
    assert_eq!(
        *f.clip.0.lock().unwrap(),
        format!("# [http]\nBASE_URL=http://dev.example\nAPI_TOKEN={SECRET}\n")
    );
    let st = f.tab.status_text().unwrap().to_string();
    assert!(st.contains("1 secret(s) with real values"), "{st}");
    no_secret(&st);
    no_secret(&screen(&mut f.tab));

    *f.clip.0.lock().unwrap() = "A=1\nNOEQUALS\n".into();
    keys(&mut f.tab, "P");
    let st = f.tab.status_text().unwrap().to_string();
    assert!(st.starts_with("P: not replaced: line 2"), "{st}");

    let env = env_store(&f);
    let h0 = env.history("dev").unwrap().len();
    *f.clip.0.lock().unwrap() = "# [http]\nBASE_URL=http://b\n# [env]\nRUST_LOG=debug\n".into();
    keys(&mut f.tab, "P");
    let s = screen(&mut f.tab);
    assert!(
        s.contains("http 1, env") && s.contains("(added 1, changed 1, unchanged 0, removed 1)"),
        "{s}"
    );
    no_secret(&s);
    ascii_only(&s);
    keys(&mut f.tab, "y");
    settle(&mut f.tab);
    let dev = env.load("dev").unwrap().unwrap();
    assert_eq!(dev.http.len(), 1);
    assert_eq!(
        dev.get(Section::Http, "BASE_URL").unwrap().value,
        "http://b"
    );
    assert_eq!(dev.get(Section::Env, "RUST_LOG").unwrap().value, "debug");
    assert!(dev.get(Section::Http, "API_TOKEN").is_none());
    assert_eq!(env.history("dev").unwrap().len(), h0 + 1, "history kept");
    // The existing `V` + `y` block yank is unchanged.
    keys(&mut f.tab, "gjVjy");
    assert_eq!(*f.clip.0.lock().unwrap(), "BASE_URL=http://b\n");
}

/// A terminal paste (`Event::Paste`, not the clipboard): `KEY=value`
/// lines on the env grid merge like `p`, the clipboard is untouched, and
/// raw `.env` mode inserts the whole text into its buffer.
#[test]
fn a_terminal_paste_merges_on_the_grid_and_lands_whole_in_raw_mode() {
    let mut f = env_fx();
    f.tab.handle_event(&Event::Paste(
        "BASE_URL=http://pasted\r\nNEW_ONE=1\n".into(),
    ));
    assert_eq!(f.tab.status_text(), Some("added 1, replaced 1 | w to save"));
    assert_eq!(work_var(&f, "BASE_URL").as_deref(), Some("http://pasted"));
    assert_eq!(work_var(&f, "NEW_ONE").as_deref(), Some("1"));
    assert_eq!(*f.clip.0.lock().unwrap(), "", "the clipboard is not used");
    // Raw mode: the paste goes into the buffer at the cursor, lines intact.
    keys(&mut f.tab, "wR");
    settle(&mut f.tab);
    f.tab
        .handle_event(&Event::Paste("RAW_A=1\nRAW_B=2\n".into()));
    let Mode::EnvRaw { buffer, .. } = &f.tab.mode else {
        panic!("raw mode")
    };
    let text = buffer.text();
    assert!(text.contains("RAW_A=1\nRAW_B=2\n"), "{text}");
}

fn raw_text(f: &Fx) -> String {
    match &f.tab.mode {
        Mode::Raw { buffer } | Mode::EnvRaw { buffer, .. } => buffer.text(),
        _ => panic!("not in a raw mode"),
    }
}

/// A terminal paste in raw `.env` mode undoes with `u`: the host hands
/// `u` to the buffer (the grid's `u` is history) and the paste is one
/// undo step.
#[test]
fn a_paste_in_raw_env_mode_undoes_with_u() {
    let mut f = env_fx();
    keys(&mut f.tab, "R");
    settle(&mut f.tab);
    let before = raw_text(&f);
    f.tab.handle_event(&Event::Paste("value".into()));
    assert_ne!(raw_text(&f), before, "the paste landed");
    keys(&mut f.tab, "u");
    assert_eq!(raw_text(&f), before, "u undid the paste");
    assert!(matches!(f.tab.mode, Mode::EnvRaw { .. }), "still raw");
    // And from insert mode too: Esc, then u.
    keys(&mut f.tab, "A");
    f.tab.handle_event(&Event::Paste("tail".into()));
    keys(&mut f.tab, "\x1bu");
    assert_eq!(raw_text(&f), before);
}

/// The same through raw TOML mode.
#[test]
fn a_paste_in_raw_toml_mode_undoes_with_u() {
    let mut f = fx(Some(DOC));
    keys(&mut f.tab, "R");
    let before = raw_text(&f);
    f.tab.handle_event(&Event::Paste("# pasted\n".into()));
    assert!(raw_text(&f).contains("# pasted"));
    keys(&mut f.tab, "u");
    assert_eq!(raw_text(&f), before);
}

/// The real terminal cursor: none on the grid (nothing typed), in the
/// focused field of a form popup, on the typed cell in raw insert mode,
/// and none again in raw normal mode (edtui's block cell stands in).
#[test]
fn the_terminal_cursor_follows_what_is_typed() {
    let cur =
        |f: &mut Fx| kludge_tab_api::cursor::cursor_of(100, 30, |fr| f.tab.render(fr, fr.area()));
    let mut f = fx(Some(DOC));
    assert_eq!(cur(&mut f), None, "the grid shows no cursor");
    // `/` filter: after the typed text.
    keys(&mut f.tab, "/ab");
    let (x, y) = cur(&mut f).expect("filter cursor");
    let mut term = Terminal::new(TestBackend::new(100, 30)).unwrap();
    term.draw(|fr| f.tab.render(fr, fr.area())).unwrap();
    let buf = term.backend().buffer().clone();
    assert_eq!(buf[(x - 1, y)].symbol(), "b", "right after `ab`");
    keys(&mut f.tab, "\x1b\x1b");
    // A form popup (`a`: add a property): the cursor is in its field.
    keys(&mut f.tab, "a");
    assert!(matches!(f.tab.mode, Mode::Form { .. }), "a opens the form");
    let (x, y) = cur(&mut f).expect("form cursor");
    let mut term = Terminal::new(TestBackend::new(100, 30)).unwrap();
    term.draw(|fr| f.tab.render(fr, fr.area())).unwrap();
    let buf = term.backend().buffer().clone();
    let row: String = (0..100).map(|i| buf[(i, y)].symbol()).collect();
    assert!(row.contains('['), "on a field row: {row}");
    assert_eq!(
        buf[(x - 1, y)].symbol(),
        "[",
        "an empty field: just inside `[`"
    );
    keys(&mut f.tab, "\x1b");
    // Raw mode: normal has no terminal cursor, insert has one.
    keys(&mut f.tab, "R");
    assert_eq!(cur(&mut f), None, "normal mode keeps the block cell");
    keys(&mut f.tab, "ixy");
    let (x, y) = cur(&mut f).expect("insert cursor");
    let mut term = Terminal::new(TestBackend::new(100, 30)).unwrap();
    term.draw(|fr| f.tab.render(fr, fr.area())).unwrap();
    let buf = term.backend().buffer().clone();
    assert_eq!(buf[(x - 1, y)].symbol(), "y", "after the typed `xy`");
    // The shell suppressing the cursor (chat focused) hides it.
    let hidden = kludge_tab_api::cursor::cursor_of(100, 30, |fr| {
        kludge_tab_api::without_cursor(true, || f.tab.render(fr, fr.area()))
    });
    assert_eq!(hidden, None);
}

/// A config whose `[http.providers] security_context` is a ~200 KB JSON in
/// a multi-line literal string (how the owner pastes it).
fn config_with_context() -> (String, String) {
    let entries: Vec<String> = (0..4700)
        .map(|i| format!("{{\"id\":{i},\"role\":\"entitlement-{i:05}-read\"}}"))
        .collect();
    let json = format!("{{\"user\":\"u1\",\"entitlements\":[{}]}}", entries.join(","));
    let text =
        format!("{DOC}\n[http.providers]\nurl = \"u\"\nsecurity_context = '''\n{json}'''\n");
    (text, json)
}

/// The 200 KB security context parses with the real config parser, opens
/// in the grid and is drawn cut with `...` (never whole).
#[test]
fn a_200_kb_security_context_opens_in_the_grid_cut() {
    let (text, json) = config_with_context();
    assert!(json.len() > 200_000, "{}", json.len());
    let cfg = kludge_config::Config::from_toml_str(&text).unwrap();
    assert_eq!(cfg.0.http.providers.security_context, json);
    let mut f = fx(Some(&text));
    let s = screen(&mut f.tab);
    let line = s
        .lines()
        .find(|l| l.contains("security_context"))
        .unwrap_or_else(|| panic!("{s}"));
    assert!(line.contains("..."), "{line}");
    assert!(line.chars().count() <= 100, "{line}");
    assert!(!s.contains("entitlement-04699"), "never drawn whole");
}

/// Measurement: the 200 KB security context - `Config::from_toml_str`,
/// and the Settings tab opening on it (store read -> parse -> rows ->
/// the grid drawn), then one more render. Run with
/// `cargo test --release -p kludge-tab-settings -- --ignored --nocapture measure_`.
#[test]
#[ignore]
fn measure_a_200_kb_security_context() {
    let (text, json) = config_with_context();
    let mut parse = Vec::new();
    for _ in 0..20 {
        let t0 = Instant::now();
        let c = kludge_config::Config::from_toml_str(&text).unwrap();
        parse.push(t0.elapsed());
        assert_eq!(c.0.http.providers.security_context.len(), json.len());
    }
    let (kv, _rt, dir) = real_store("ctx");
    ConfigStore::new(kv.clone())
        .save(doc::CONFIG, &text)
        .unwrap();
    let (mut open, mut render) = (Vec::new(), Vec::new());
    for _ in 0..20 {
        let mut tab = SettingsTab::with_clip(kv.clone(), SCHEMA, Box::new(MemClip::default()));
        let t0 = Instant::now();
        screen(&mut tab);
        while tab.loaded.is_none() {
            tab.poll();
            std::thread::yield_now();
        }
        let s = screen(&mut tab);
        open.push(t0.elapsed());
        assert!(s.contains("security_context"), "{s}");
        let t1 = Instant::now();
        screen(&mut tab);
        render.push(t1.elapsed());
    }
    for v in [&mut parse, &mut open, &mut render] {
        v.sort();
    }
    let m = |v: &Vec<Duration>| (v[v.len() / 2], v[v.len() - 1]);
    println!(
        "security_context {} bytes: Config parse median/max {:?}, Settings open {:?}, grid render {:?}",
        json.len(),
        m(&parse),
        m(&open),
        m(&render)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The chat context names a config row; a secret one's value is never in
/// it (an embedder `api_key`, a header token, a value holding a JWT).
#[test]
fn a_secret_rows_value_stays_out_of_the_chat_context() {
    let key = |k: &str| vec![grid::Seg::Key("router".into()), grid::Seg::Key(k.into())];
    assert!(row_is_secret(&key("api_key"), "\"sk-fake-1\""));
    assert!(row_is_secret(&key("Authorization"), "\"Bearer t-fake\""));
    assert!(row_is_secret(
        &key("note"),
        "\"eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.c2ln\""
    ));
    assert!(
        !row_is_secret(&key("api_key"), "\"\""),
        "empty hides nothing"
    );
    assert!(!row_is_secret(&key("tab_width"), "4"));
    assert!(!row_is_secret(&key("token_url"), "\"https://auth/token\""));
}

/// One source: one section per table, each state's Here section is its
/// table, the profile grid's table starts with the shared grid rows, no
/// key twice in a table.
#[test]
fn the_help_is_derived_from_the_tables() {
    let mut f = fx(Some(DOC));
    let titles: Vec<&str> = f.tab.help_sections().iter().map(|s| s.title).collect();
    let want: Vec<&str> = SETTINGS_TABLES.iter().map(|t| t.title).collect();
    assert_eq!(titles, want);
    for t in SETTINGS_TABLES {
        let mut keys: Vec<&str> = t.keys.iter().map(|(k, _, _)| *k).collect();
        keys.sort();
        let n = keys.len();
        keys.dedup();
        assert_eq!(keys.len(), n, "{} repeats a key", t.title);
        for (k, _, d) in t.keys {
            assert!(!d.contains("tab bar"), "{k}: {d}");
        }
    }
    assert_eq!(f.tab.hints(), SETTINGS_GRID.hints());
    let here = |t: &SettingsTab| t.help_here().title;
    assert_eq!(here(&f.tab), SETTINGS_GRID.here);
    keys(&mut f.tab, "/");
    assert_eq!(here(&f.tab), SETTINGS_FILTER.here);
    press(&mut f.tab, KeyCode::Esc);
    keys(&mut f.tab, "R");
    assert_eq!(here(&f.tab), SETTINGS_RAW.here);
    keys(&mut f.tab, "q");
    keys(&mut f.tab, "h");
    assert_eq!(here(&f.tab), SETTINGS_TREE.here);
    let f = env_fx();
    assert_eq!(f.tab.help_here().title, SETTINGS_PROFILE.here);
    assert_eq!(
        SETTINGS_PROFILE.keys[0].0, "j / k  g / G",
        "the shared grid rows first"
    );
    assert!(SETTINGS_PROFILE.keys.iter().any(|(k, _, _)| *k == "s"));
}
