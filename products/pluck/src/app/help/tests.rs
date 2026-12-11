use super::*;

fn app() -> PluckApp {
    let mut app = PluckApp::for_test(Registry::with_tatami(None));
    app.visible = true;
    app.menu_note = false;
    app
}

fn key(k: Key, modifiers: Modifiers) -> egui::Event {
    egui::Event::Key {
        key: k,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

fn chord(k: Key) -> egui::Event {
    key(k, Modifiers::CTRL)
}

fn plain(k: Key) -> egui::Event {
    key(k, Modifiers::NONE)
}

/// One whole frame (`frame_ui`) on a `w` × `h` screen; what it painted, a
/// line per baseline, each text at its column (7 points a character): the
/// panel as drawn.
fn frame(
    app: &mut PluckApp,
    ctx: &egui::Context,
    events: Vec<egui::Event>,
    (w, h): (f32, f32),
) -> Vec<String> {
    app.cfg_gen = config::generation();
    app.snap_gen = store::generation();
    app.notes_gen = notes::generation();
    let mut out = ctx.run_ui(
        egui::RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, h))),
            ..Default::default()
        },
        |ui| app.frame_ui(ui),
    );
    out.textures_delta.clear();
    let mut texts: Vec<(f32, f32, String)> = Vec::new();
    fn walk(s: &egui::Shape, out: &mut Vec<(f32, f32, String)>) {
        match s {
            egui::Shape::Text(t) => {
                for row in &t.galley.rows {
                    let text = row.text();
                    if !text.trim().is_empty() {
                        // A right-aligned galley's rows start left of `pos`.
                        let x = t.pos.x + row.pos.x + t.galley.rect.min.x.min(0.0);
                        out.push((t.pos.y + row.pos.y, x, text));
                    }
                }
            }
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
            _ => {}
        }
    }
    for c in &out.shapes {
        walk(&c.shape, &mut texts);
    }
    texts.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let mut lines: Vec<(f32, Vec<(f32, String)>)> = Vec::new();
    for (y, x, t) in texts {
        match lines.last_mut() {
            Some((ly, l)) if (y - *ly).abs() < 4.0 => l.push((x, t)),
            _ => lines.push((y, vec![(x, t)])),
        }
    }
    lines
        .into_iter()
        .map(|(_, parts)| {
            let mut s = String::new();
            for (x, t) in parts {
                let at = (x.max(0.0) / 7.0).round() as usize;
                let len = s.chars().count();
                if at > len {
                    s.push_str(&" ".repeat(at - len));
                } else if !s.is_empty() {
                    s.push(' ');
                }
                s.push_str(&t);
            }
            s.trim_end().to_string()
        })
        .collect()
}

/// Wide: the topics are a column.
const SCREEN: (f32, f32) = (760.0, 3600.0);
/// Narrow: the topics are one line.
const NARROW: (f32, f32) = (400.0, 3600.0);

fn nav(app: &PluckApp) -> &HelpNav {
    &app.help.as_ref().unwrap().nav
}

/// The title of the topic chosen now (`Here: …` for Here).
fn topic_now(app: &PluckApp) -> String {
    let help = app.help_all();
    let v = nav(app).visible(&help);
    v.topics[v.topic.unwrap()].title.clone()
}

/// `Ctrl+/` opens it over the main menu on Here: Main menu, the topics a
/// column with their counts; `Ctrl+/` closes it, the main menu as it was.
#[test]
fn ctrl_slash_opens_on_here_and_closes_it() {
    let ctx = egui::Context::default();
    let mut app = app();
    app.query = "clip".into();
    frame(&mut app, &ctx, vec![chord(Key::Slash)], SCREEN);
    assert!(app.help.is_some());
    assert_eq!(nav(&app).here.as_deref(), Some(topic::MAIN));
    let shown = frame(&mut app, &ctx, vec![], SCREEN).join("\n");
    let help = app.help_all();
    let topics = help.topics(Some(topic::MAIN));
    assert_eq!(topics[0].title, "Here: Main menu");
    // Every topic, with its count, in the column (the first ones share
    // the keys' baselines: their counts land on another line of the
    // picture).
    for t in &topics {
        assert!(shown.contains(&t.title), "{} not in\n{shown}", t.title);
    }
    for t in &topics[2..] {
        let line = format!("{} {}", t.title, t.count);
        let spaced = shown.lines().any(|l| {
            l.find(&t.title).is_some_and(|i| {
                l[i + t.title.len()..]
                    .trim_start()
                    .starts_with(&t.count.to_string())
            })
        });
        assert!(spaced, "{line} not in\n{shown}");
    }
    // Here's keys are listed: the main menu's jump mode.
    assert!(shown.contains("jump mode: open the entry"), "{shown}");
    assert_eq!(app.query, "clip", "the view's search is kept");
    frame(&mut app, &ctx, vec![chord(Key::Slash)], SCREEN);
    assert!(app.help.is_none());
    assert_eq!(app.query, "clip");
    let drawn = frame(&mut app, &ctx, vec![], SCREEN).join("\n");
    assert!(!drawn.contains("Here: Main menu"), "{drawn}");
    assert!(drawn.contains("Clipboard"), "{drawn}");
}

/// Left / Right and Tab / Shift+Tab step through the topics and wrap;
/// Up / Down / End / Home move in the topic's keys.
#[test]
fn left_right_and_tab_switch_topic_and_wrap() {
    let ctx = egui::Context::default();
    let mut app = app();
    frame(&mut app, &ctx, vec![chord(Key::Slash)], SCREEN);
    let topics = app.help_all().topics(Some(topic::MAIN));
    let n = topics.len();
    assert!(n > 15, "{n} topics");
    assert_eq!(topic_now(&app), "Here: Main menu");
    frame(&mut app, &ctx, vec![plain(Key::ArrowRight)], SCREEN);
    assert_eq!(topic_now(&app), topics[1].title);
    frame(&mut app, &ctx, vec![plain(Key::Tab)], SCREEN);
    assert_eq!(topic_now(&app), topics[2].title);
    frame(
        &mut app,
        &ctx,
        vec![key(Key::Tab, Modifiers::SHIFT)],
        SCREEN,
    );
    frame(&mut app, &ctx, vec![plain(Key::ArrowLeft)], SCREEN);
    assert_eq!(topic_now(&app), "Here: Main menu");
    // Before the first: the last.
    frame(&mut app, &ctx, vec![plain(Key::ArrowLeft)], SCREEN);
    assert_eq!(topic_now(&app), topics[n - 1].title);
    frame(&mut app, &ctx, vec![plain(Key::ArrowRight)], SCREEN);
    assert_eq!(topic_now(&app), "Here: Main menu");
    // The keys of a topic: Down, End, Home.
    assert_eq!(nav(&app).row, 0);
    frame(&mut app, &ctx, vec![plain(Key::ArrowDown)], SCREEN);
    assert_eq!(nav(&app).row, 1);
    frame(&mut app, &ctx, vec![plain(Key::End)], SCREEN);
    assert_eq!(nav(&app).row, topics[0].count - 1);
    frame(&mut app, &ctx, vec![plain(Key::ArrowDown)], SCREEN);
    assert_eq!(nav(&app).row, topics[0].count - 1, "stays on the last");
    frame(&mut app, &ctx, vec![plain(Key::Home)], SCREEN);
    assert_eq!(nav(&app).row, 0);
    assert!(app.help.is_some(), "none of these closes it");
}

/// Typing filters across every topic, each hit naming its topic; a
/// second word narrows; nonsense leaves none; Left / Right drop the
/// filter; Esc clears, then closes.
#[test]
fn typing_filters_every_topic_and_esc_clears_then_closes() {
    let ctx = egui::Context::default();
    let mut app = app();
    frame(&mut app, &ctx, vec![chord(Key::Slash)], SCREEN);
    let all = app.help_shown().rows().len();
    frame(&mut app, &ctx, vec![], SCREEN);
    frame(
        &mut app,
        &ctx,
        vec![egui::Event::Text("copy".into())],
        SCREEN,
    );
    assert_eq!(app.help.as_ref().map(|h| h.query.as_str()), Some("copy"));
    let n1 = app.help_shown().rows().len();
    assert!(n1 > 2 && n1 < all, "{n1} of {all}");
    // The hits come from several topics; each is drawn with its topic.
    let drawn = frame(&mut app, &ctx, vec![], SCREEN).join("\n");
    let help = app.help_all();
    let v = nav(&app).visible(&help);
    assert_eq!(v.topic, None, "no one topic while filtering");
    assert_eq!(v.rows.len(), n1);
    let topics: std::collections::BTreeSet<&str> =
        v.rows.iter().map(|h| h.topic.as_str()).collect();
    assert!(topics.len() >= 3, "{topics:?}");
    for hit in v.rows.iter().take(6) {
        assert!(
            drawn
                .lines()
                .any(|l| l.contains(&hit.row.keys) && l.contains(&hit.topic)),
            "{} · {} not in\n{drawn}",
            hit.row.keys,
            hit.topic
        );
    }
    assert_eq!(
        app.footer_text(),
        format!("{n1} keys match   Esc clear   Up/Down move")
    );
    frame(
        &mut app,
        &ctx,
        vec![egui::Event::Text(" json".into())],
        SCREEN,
    );
    let n2 = app.help_shown().rows().len();
    assert!(n2 >= 1 && n2 < n1, "{n2} of {n1}");
    assert!(app.help_shown().render(100).contains("Ctrl+j"));
    frame(
        &mut app,
        &ctx,
        vec![egui::Event::Text(" zqxv".into())],
        SCREEN,
    );
    assert!(app.help_shown().is_empty());
    let drawn = frame(&mut app, &ctx, vec![], SCREEN).join("\n");
    assert!(drawn.contains("No keys match."), "{drawn}");
    frame(&mut app, &ctx, vec![plain(Key::Escape)], SCREEN);
    assert_eq!(app.help.as_ref().map(|h| h.query.as_str()), Some(""));
    assert_eq!(app.help_shown().rows().len(), all);
    assert_eq!(topic_now(&app), "Here: Main menu", "back where it was");
    // Right drops what was typed.
    frame(
        &mut app,
        &ctx,
        vec![egui::Event::Text("tuck".into())],
        SCREEN,
    );
    frame(&mut app, &ctx, vec![plain(Key::ArrowRight)], SCREEN);
    assert_eq!(app.help.as_ref().map(|h| h.query.as_str()), Some(""));
    frame(&mut app, &ctx, vec![plain(Key::Escape)], SCREEN);
    assert!(app.help.is_none(), "Esc with nothing typed closes it");
    assert!(app.visible, "and not the panel");
}

/// A narrow panel: the topics are one line above the keys, `‹ title
/// count ›   i/n`, and while filtering how many keys in how many topics.
#[test]
fn a_narrow_panel_has_the_topics_on_one_line() {
    let ctx = egui::Context::default();
    let mut app = app();
    frame(&mut app, &ctx, vec![chord(Key::Slash)], NARROW);
    let drawn = frame(&mut app, &ctx, vec![], NARROW).join("\n");
    let topics = app.help_all().topics(Some(topic::MAIN));
    let strip = format!(
        "‹ Here: Main menu  {} ›   1/{}",
        topics[0].count,
        topics.len()
    );
    assert!(drawn.contains(&strip), "{strip} not in\n{drawn}");
    assert!(
        !drawn
            .lines()
            .any(|l| l.trim_start().starts_with(topic::NOTE_EDITOR)),
        "no column\n{drawn}"
    );
    frame(&mut app, &ctx, vec![plain(Key::ArrowRight)], NARROW);
    let drawn = frame(&mut app, &ctx, vec![], NARROW).join("\n");
    let second = format!("‹ {}  {} ›   2/", topics[1].title, topics[1].count);
    assert!(drawn.contains(&second), "{second} not in\n{drawn}");
    frame(
        &mut app,
        &ctx,
        vec![egui::Event::Text("copy".into())],
        NARROW,
    );
    let drawn = frame(&mut app, &ctx, vec![], NARROW).join("\n");
    let n = app.help_shown().rows().len();
    assert!(drawn.contains(&format!("{n} keys in ")), "{drawn}");
}

/// The help opens on the view's own topic: a source's, a detail's, the
/// form's, the note editor's.
#[test]
fn the_help_opens_on_the_views_own_topic() {
    type Setup = Box<dyn Fn(&mut PluckApp)>;
    let cases: Vec<(&str, Setup, &str)> = vec![
        ("main menu", Box::new(|_| {}), topic::MAIN),
        (
            "clipboard",
            Box::new(|a| a.enter_view(View::open(SourceId::Clipboard, 0, false))),
            topic::CLIPBOARD,
        ),
        (
            "a clipboard item",
            Box::new(|a| {
                a.enter_view(View::open(SourceId::Clipboard, 0, false));
                a.detail = Some(OpenDetail {
                    source: SourceId::Clipboard,
                    id: 1,
                });
            }),
            topic::DETAIL,
        ),
        (
            "processes",
            Box::new(|a| a.enter_view(View::open(SourceId::Processes, 0, false))),
            topic::PROCESSES,
        ),
        (
            "Import curl",
            Box::new(|a| a.enter_view(View::ImportCurl)),
            topic::CURL_FORM,
        ),
        (
            "the note editor",
            Box::new(|a| {
                a.enter_view(View::Note {
                    id: None,
                    from: NoteFrom::Hotkey,
                })
            }),
            topic::NOTE_EDITOR,
        ),
    ];
    for (name, setup, want) in cases {
        let ctx = egui::Context::default();
        let mut app = app();
        setup(&mut app);
        frame(&mut app, &ctx, vec![], SCREEN);
        assert_eq!(app.help_here(), want, "{name}");
        app.open_help();
        frame(&mut app, &ctx, vec![], SCREEN);
        assert_eq!(topic_now(&app), format!("Here: {want}"), "{name}");
        let help = app.help_all();
        assert!(!nav(&app).visible(&help).rows.is_empty(), "{name}: no keys");
    }
}

/// The note editor keeps `Ctrl+/` for its editing keys sheet; then the
/// footer's tail says `Ctrl+/ close`.
#[test]
fn the_note_editor_keeps_ctrl_slash_for_its_keys_sheet() {
    let ctx = egui::Context::default();
    let mut app = app();
    app.enter_view(View::Note {
        id: None,
        from: NoteFrom::Hotkey,
    });
    frame(&mut app, &ctx, vec![chord(Key::Slash)], SCREEN);
    assert!(app.help.is_none());
    assert!(app.note.ed.keys);
    assert_eq!(app.help_tail().text(), "Ctrl+/ close");
    frame(&mut app, &ctx, vec![], SCREEN);
    assert_eq!(app.footer_drawn, "Esc close the keys  Ctrl+/ close");
}

/// The main menu's footer: its keys, then the help key.
#[test]
fn the_main_menus_footer_ends_with_the_help_key() {
    let ctx = egui::Context::default();
    let mut app = app();
    assert_eq!(
        app.view_footer_text(),
        "Enter open   Space jump keys   Ctrl+, settings   Esc"
    );
    frame(&mut app, &ctx, vec![], SCREEN);
    assert_eq!(
        app.footer_drawn,
        "Enter open  Space jump keys  Ctrl+, settings  Esc  Ctrl+/ keys"
    );
}

/// A plain-text picture of the help as the panel draws it, on Here,
/// filtered and narrow; with `KLUG_HELP_PICTURES` set, written to
/// `$KLUG_HELP_PICTURES/pluck.txt`, `pluck-filtered.txt` and
/// `pluck-narrow.txt`.
#[test]
fn a_picture_of_the_help() {
    let ctx = egui::Context::default();
    let mut app = app();
    app.enter_view(View::open(SourceId::Clipboard, 0, false));
    frame(&mut app, &ctx, vec![chord(Key::Slash)], SCREEN);
    frame(&mut app, &ctx, vec![], SCREEN);
    let whole = frame(&mut app, &ctx, vec![], SCREEN).join("\n") + "\n";
    assert!(whole.contains("Here: Clipboard"), "{whole}");
    assert!(whole.contains(topic::NOTE_EDITOR), "{whole}");
    frame(
        &mut app,
        &ctx,
        vec![egui::Event::Text("edit".into())],
        SCREEN,
    );
    frame(&mut app, &ctx, vec![], SCREEN);
    let filtered = frame(&mut app, &ctx, vec![], SCREEN).join("\n") + "\n";
    assert!(filtered.contains(topic::EDIT_SEND), "{filtered}");
    for keys in app.help_shown().rows().iter().map(|r| r.keys.clone()) {
        assert!(filtered.contains(&keys), "{keys} not drawn:\n{filtered}");
    }
    let ctx = egui::Context::default();
    let mut app = self::app();
    app.enter_view(View::open(SourceId::Clipboard, 0, false));
    frame(&mut app, &ctx, vec![chord(Key::Slash)], NARROW);
    frame(&mut app, &ctx, vec![], NARROW);
    let narrow = frame(&mut app, &ctx, vec![], NARROW).join("\n") + "\n";
    assert!(narrow.contains("‹ Here: Clipboard"), "{narrow}");
    if let Some(dir) = std::env::var_os("KLUG_HELP_PICTURES") {
        let dir = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("pluck.txt"), &whole).unwrap();
        std::fs::write(dir.join("pluck-filtered.txt"), &filtered).unwrap();
        std::fs::write(dir.join("pluck-narrow.txt"), &narrow).unwrap();
    }
}
