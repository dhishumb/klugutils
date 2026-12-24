//! Screenshot tour: the real app shell (`app.rs`) and its widgets
//! (`earwig-ui`), driven headlessly with egui_kittest and rendered with
//! wgpu to PNG files a reviewer can open. Clicks and typing go through the
//! same input path as a real window, and the assertions check that they
//! work (sorting, filtering, selection, pause/clear, tabs, flame zoom,
//! opening and exporting a session).
//!
//! ```sh
//! cargo test -p earwig --test ui_tour -- --nocapture
//! ```
//!
//! Writes `target/ui-tour/*.png` (and `assertions.txt`). Nothing is
//! compared against stored images. The data is fixed (see `support`), no
//! process is attached and nothing touches the network. The "HTTPS proxy
//! for my shells" scenes start the shared proxy in this process with a
//! temporary state directory and CA (removed afterwards), and pose a
//! `sleep` child as a proxy run by another earwig.

mod support;

use std::path::{Path, PathBuf};

use earwig::app::tour::Shell;
use earwig_core::{AppCategory, Session, SessionExport};
use earwig_ui::shell_proxy::TOGGLE_LABEL;
use earwig_ui::{ListenerPicker, ProfileTab, SessionView, ShellProxyState, Tab};
use egui::accesskit::Role;
use egui::{Key, Modifiers, PointerButton, Pos2, Rect, Theme, Vec2};
use egui_kittest::kittest::{AccessKitNode, NodeT, Queryable};
use egui_kittest::{Harness, Node};

type H = Harness<'static, Shell>;

fn out_dir() -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-tour");
    std::fs::create_dir_all(dir.join("data")).unwrap();
    dir.canonicalize().unwrap()
}

/// Remove the pictures of an earlier run.
fn clean(dir: &Path) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        if e.path().extension().is_some_and(|x| x == "png") {
            std::fs::remove_file(e.path()).unwrap();
        }
    }
}

/// One theme at one window size.
struct Pass {
    theme: Theme,
    size: Vec2,
    tag: String,
    dir: PathBuf,
    /// Screenshot only the scenes in `SMALL` (the small-window pass).
    small: bool,
    files: Vec<String>,
    checks: Vec<String>,
    /// Layout problems seen while driving the UI (not failures).
    findings: Vec<String>,
}

/// Scenes also shot at the small window size, to expose overflow.
const SMALL: &[&str] = &[
    "01-shell-empty",
    "02-shell-listeners",
    "02b-shell-run-decrypt",
    "06-traffic-full",
    "06b-traffic-scrolled-right",
    "06c-traffic-columns-menu",
    "07-traffic-http-selected",
    "07b-traffic-grpc-selected",
    "07c-traffic-h2-selected",
    "09-connections-sorted-filtered-selected",
    "11-logs-search-selected",
    "14-profile-functions",
    "17-profile-flame",
    "19-profile-heap",
    "20-profile-heap-leaks-allocsites",
    "21-traffic-reduced",
    "21b-traffic-proxy",
    "40-aws-calls",
    "41-aws-call-details",
    "43-aws-encrypted",
    "21c-traffic-decrypted-selected",
    "24-exited-logs",
    "26-empty-traffic",
    "32-shells-not-installed",
    "32b-shells-installed-off",
    "33-shells-running",
    "33c-shells-running-folded",
    "34-shells-elsewhere",
    "40-side-default",
    "40b-side-names-package",
    "41-side-group-expanded",
    "43-side-filter",
    "45-side-session-open",
    "47-side-only-system",
    "60-traffic-live-selected",
    "62-traffic-summary",
    "63-proxy-only-tabs",
    "64-aws-status-hover",
];

impl Pass {
    fn new(theme: Theme, w: f32, h: f32, small: bool) -> Pass {
        let t = match theme {
            Theme::Dark => "dark",
            Theme::Light => "light",
        };
        Pass {
            theme,
            size: Vec2::new(w, h),
            tag: format!("{t}-{w}x{h}"),
            dir: out_dir(),
            small,
            files: Vec::new(),
            checks: Vec::new(),
            findings: Vec::new(),
        }
    }

    fn harness(&self, shell: Shell) -> H {
        let mut h = Harness::builder()
            .with_size(self.size)
            .with_theme(self.theme)
            .with_max_steps(16)
            .wgpu()
            .build_eframe(move |_| shell);
        h.run_ok();
        h
    }

    /// Render the current frame (pointer removed, so no hover effects or
    /// tooltips) to `<name>-<theme>-<size>.png`.
    fn shot(&mut self, h: &mut H, name: &str) {
        if self.small && !SMALL.contains(&name) {
            return;
        }
        h.remove_cursor();
        settle(h);
        self.save(h, name);
    }

    /// Render with the pointer where it is (for tooltips).
    fn shot_hover(&mut self, h: &mut H, name: &str) {
        if self.small && !SMALL.contains(&name) {
            return;
        }
        self.save(h, name);
    }

    fn save(&mut self, h: &mut H, name: &str) {
        let img = h.render().expect("render with wgpu");
        let file = format!("{name}-{}.png", self.tag);
        img.save(self.dir.join(&file)).unwrap();
        self.files.push(file);
    }

    fn finding(&mut self, what: String) {
        let line = format!("FINDING [{}] {what}", self.tag);
        println!("{line}");
        self.findings.push(line);
    }

    /// Every column of a table can be reached: headers past the right
    /// edge come into view by scrolling sideways (and the table scrolls
    /// back). Columns that needed the scroll are noted.
    fn columns_reachable(&mut self, h: &mut H, table: &str, headers: &[&str]) {
        let mut scrolled = Vec::new();
        let mut hidden = Vec::new();
        for c in headers {
            // A low-priority column hidden to fit a narrow window: the
            // Columns menu says how many and brings it back.
            if !has_label(h, c) {
                self.check(
                    &format!("{table}: '{c}' is hidden to fit, and the Columns menu says so"),
                    has_label_starting(h, "Columns (") && has_label_containing(h, " hidden)"),
                );
                hidden.push(*c);
                continue;
            }
            let r = h.get_by_label(c).rect();
            if r.right() <= self.size.x && r.left() >= 0.0 {
                continue;
            }
            h.get_by_label(c).scroll_to_me();
            settle(h);
            let r = h.get_by_label(c).rect();
            self.check(
                &format!("{table}: scrolling sideways brings '{c}' into view"),
                r.left() >= 0.0 && r.right() <= self.size.x,
            );
            scrolled.push(*c);
        }
        if let Some(first) = headers.first() {
            h.get_by_label(first).scroll_to_me();
            settle(h);
        }
        if !scrolled.is_empty() {
            self.finding(format!(
                "{table}: {} reached by scrolling sideways at {:.0} px",
                scrolled.join(", "),
                self.size.x
            ));
        }
        if !hidden.is_empty() {
            println!(
                "note [{}] {table}: {} hidden to fit at {:.0} px (Columns menu)",
                self.tag,
                hidden.join(", "),
                self.size.x
            );
        }
    }

    /// Whether the widget labelled `label` is fully inside the window, so
    /// a click can reach it.
    #[track_caller]
    fn reachable(&mut self, h: &H, label: &str) {
        let r = h.get_by_label(label).rect();
        self.check(
            &format!("{label:?} is inside the window without scrolling"),
            r.left() >= 0.0 && r.right() <= self.size.x && r.bottom() <= self.size.y,
        );
    }

    #[track_caller]
    fn check(&mut self, what: &str, ok: bool) {
        assert!(ok, "[{}] FAILED: {what}", self.tag);
        let line = format!("ok   [{}] {what}", self.tag);
        println!("{line}");
        self.checks.push(line);
    }
}

fn settle(h: &mut H) {
    h.run_ok();
    h.run_steps(2);
}

// ------------------------------------------------------------ queries

/// A node's text: AccessKit keeps a `Label`'s text in its value.
fn text(n: &AccessKitNode<'_>) -> Option<String> {
    if n.role() == Role::Label {
        n.value()
    } else {
        n.label()
    }
}

fn label_of(n: &Node<'_>) -> String {
    text(&n.accesskit_node()).unwrap_or_default()
}

fn has_label(h: &H, label: &str) -> bool {
    h.query_all_by_label(label).next().is_some()
}

/// Any node whose label or value contains `part` (combo boxes keep the
/// selected text in their value).
fn has_text(h: &H, part: &str) -> bool {
    let part = part.to_string();
    h.query_all_by(move |n| {
        n.label().is_some_and(|l| l.contains(&part)) || n.value().is_some_and(|v| v.contains(&part))
    })
    .next()
    .is_some()
}

fn has_label_starting(h: &H, prefix: &str) -> bool {
    let prefix = prefix.to_string();
    h.query_all_by(move |n| text(n).is_some_and(|t| t.starts_with(&prefix)))
        .next()
        .is_some()
}

fn has_label_containing(h: &H, part: &str) -> bool {
    h.query_all_by_label_contains(part).next().is_some()
}

/// The single node whose label starts with `prefix`.
fn starting<'a>(h: &'a H, prefix: &'a str) -> Node<'a> {
    let all: Vec<Node<'a>> = h
        .query_all_by(move |n| text(n).is_some_and(|l| l.starts_with(prefix)))
        .collect();
    assert_eq!(all.len(), 1, "one node labelled {prefix:?}...: {all:?}");
    all[0]
}

/// Click the widget labelled `label`, scrolling it into view first (the
/// listener list is short in a small window).
fn click(h: &mut H, label: &str) {
    h.get_by_label(label).scroll_to_me();
    settle(h);
    h.get_by_label(label).click();
    settle(h);
}

fn click_starting(h: &mut H, prefix: &str) {
    starting(h, prefix).click();
    settle(h);
}

/// Click the widget labelled `label` that is on the same row as the one
/// labelled `anchor` (for labels used twice, like the two "Clear"s).
fn click_beside(h: &mut H, label: &str, anchor: &str) {
    let a = h.get_by_label(anchor).rect();
    let r = h
        .query_all_by_label(label)
        .filter(|n| (n.rect().center().y - a.center().y).abs() < 8.0)
        .min_by(|x, y| {
            (x.rect().center().x - a.center().x)
                .abs()
                .total_cmp(&(y.rect().center().x - a.center().x).abs())
        })
        .unwrap_or_else(|| panic!("no {label:?} beside {anchor:?}"))
        .rect();
    pointer_click(h, r.center());
}

fn is_enabled(h: &H, label: &str) -> bool {
    !h.get_by_label(label).accesskit_node().is_disabled()
}

/// "N of M <noun>" from a table's toolbar.
fn status(h: &H, noun: &str) -> (usize, usize) {
    let suffix = format!(" {noun}");
    let n = h
        .query_all_by(move |n| {
            text(n).is_some_and(|l| {
                let head = l.split(" · ").next().unwrap_or("");
                head.ends_with(&suffix) && head.contains(" of ")
            })
        })
        .next()
        .unwrap_or_else(|| {
            let labels: Vec<String> = h
                .query_all_by(|n| text(n).is_some())
                .map(|n| format!("{:?} {:?}", n.accesskit_node().role(), label_of(&n)))
                .collect();
            panic!("no status line for {noun} in {labels:#?}")
        });
    let l = label_of(&n);
    let mut words = l.split_whitespace();
    let shown = words.next().unwrap().parse().unwrap();
    words.next();
    let total = words.next().unwrap().parse().unwrap();
    (shown, total)
}

fn inputs(h: &H) -> Vec<Node<'_>> {
    h.query_all_by_role(Role::TextInput).collect()
}

/// The text box right under the widget labelled `label` (a column's
/// filter under its header, the listener filter under "Listening").
fn input_below<'a>(h: &'a H, label: &str) -> Node<'a> {
    let r = h.get_by_label(label).rect();
    inputs(h)
        .into_iter()
        .filter(|i| {
            let ir = i.rect();
            ir.top() >= r.bottom() - 2.0 && ir.left() <= r.center().x && ir.right() >= r.left()
        })
        .min_by(|a, b| a.rect().top().total_cmp(&b.rect().top()))
        .unwrap_or_else(|| panic!("no text box under {label:?}"))
}

/// The text box on the same row as `label`, nearest to its right.
fn input_right_of<'a>(h: &'a H, label: &str) -> Node<'a> {
    let r = h.get_by_label(label).rect();
    inputs(h)
        .into_iter()
        .filter(|i| (i.rect().center().y - r.center().y).abs() < 8.0 && i.rect().left() > r.left())
        .min_by(|a, b| a.rect().left().total_cmp(&b.rect().left()))
        .unwrap_or_else(|| panic!("no text box right of {label:?}"))
}

/// The text box on the same row as `label`, nearest to its left.
fn input_left_of<'a>(h: &'a H, label: &str) -> Node<'a> {
    let r = h.get_by_label(label).rect();
    inputs(h)
        .into_iter()
        .filter(|i| (i.rect().center().y - r.center().y).abs() < 8.0 && i.rect().right() < r.left())
        .max_by(|a, b| a.rect().left().total_cmp(&b.rect().left()))
        .unwrap_or_else(|| panic!("no text box left of {label:?}"))
}

/// Click a text box, select what is in it and type `text` over it.
fn type_into(h: &mut H, pick: impl Fn(&H) -> Rect, text: &str) {
    let r = pick(h);
    pointer_click(h, r.center());
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    settle(h);
    if text.is_empty() {
        h.key_press(Key::Backspace);
    } else {
        h.event(egui::Event::Text(text.to_string()));
    }
    settle(h);
}

fn pointer_click(h: &mut H, pos: Pos2) {
    h.event(egui::Event::PointerMoved(pos));
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::default(),
        });
    }
    settle(h);
}

/// Click a table row by a cell whose text matches: the middle one of the
/// matching cells on screen (the top row can sit half under the header),
/// near the cell's left edge (long cells reach past the window).
fn click_row(h: &mut H, matches: impl Fn(&str) -> bool + 'static) {
    let mut cells: Vec<Rect> = h
        .query_all_by(move |n| n.role() == Role::Label && text(n).is_some_and(|t| matches(&t)))
        .map(|n| n.rect())
        .collect();
    assert!(!cells.is_empty(), "no matching row on screen");
    cells.sort_by(|a, b| a.top().total_cmp(&b.top()));
    let r = cells[cells.len() / 2];
    pointer_click(h, r.left_center() + Vec2::new(10.0, 0.0));
}

/// Cell texts of the column under the header `header`, top to bottom.
fn column(h: &H, header: &str) -> Vec<String> {
    let hr = h.get_by_label(header).rect();
    let mut cells: Vec<(f32, String)> = h
        .query_all_by(move |n| n.role() == Role::Label)
        .filter(|n| {
            let r = n.rect();
            (r.left() - hr.left()).abs() < 6.0 && r.top() > hr.bottom() + 20.0
        })
        .map(|n| (n.rect().top(), label_of(&n)))
        .collect();
    cells.sort_by(|a, b| a.0.total_cmp(&b.0));
    cells.into_iter().map(|c| c.1).collect()
}

fn numbers(cells: &[String]) -> Vec<u64> {
    cells.iter().filter_map(|c| c.parse().ok()).collect()
}

// --------------------------------------------------------------- data

fn view(e: SessionExport) -> SessionView {
    SessionView::new(Session::open_export(e))
}

fn sessions() -> Vec<SessionView> {
    vec![
        view(support::api_session()),
        view(support::node_session()),
        view(support::exited_session()),
        view(support::empty_session()),
        view(support::proxied_session()),
    ]
}

// ------------------------------------------------------------- scenes

/// The shell with nothing open: no listeners, then listeners, filtering,
/// selection, the run box, the open-export box (error, then a real file).
fn shell_scenes(p: &mut Pass) {
    let mut h = p.harness(Shell::new(
        ListenerPicker::with_listeners(vec![]),
        support::reduced_caps(),
        vec![],
        0,
    ));
    p.check(
        "empty shell: nothing-listening placeholder shown",
        has_label(&h, "Nothing is listening on a local TCP port."),
    );
    p.check(
        "empty shell: no Open button until something is selected",
        !has_label_starting(&h, "Open 0") && !has_label_starting(&h, "Open 1"),
    );
    p.shot(&mut h, "01-shell-empty");
    h.get_by_label_contains("reduced mode: no packet capture")
        .hover();
    h.run_steps(30);
    p.check(
        "hovering the capabilities line shows the feature list",
        has_label_containing(&h, "\u{D7} packet capture"),
    );
    p.shot_hover(&mut h, "01b-shell-empty-caps-tooltip");

    let specs = support::listener_specs();
    let n = specs.len();
    let mut h = p.harness(Shell::new(
        ListenerPicker::with_listeners(support::listeners()),
        support::reduced_caps(),
        vec![],
        0,
    ));
    let counts: usize = ["Your projects", "Developer tools", "Apps", "System"]
        .iter()
        .map(|g| group_count(&h, g))
        .sum();
    p.check(
        &format!("the groups' counts add up to all {n} processes"),
        counts == n,
    );
    p.check(
        "a process with two ports is one card with both",
        has_label(&h, "orders-api :8080 :9100"),
    );
    cmd_click(&mut h, "orders-api :8080 :9100");
    p.check(
        "\u{2318}-clicking a card selects it: 'Open 1 process' appears, nothing opens",
        has_label(&h, "Open 1 process") && h.state().sessions().is_empty(),
    );
    p.shot(&mut h, "02-shell-listeners");
    type_into(&mut h, |h| input_below(h, "Listening").rect(), "node");
    let shown = cards_shown(&h);
    p.check(
        &format!("typing 'node' in the filter leaves {shown} cards"),
        shown > 0 && shown < n,
    );
    cmd_click(&mut h, "web :5173");
    p.check(
        "selection survives filtering: 'Open 2 processes', one hidden by the filter",
        has_label(&h, "Open 2 processes") && has_label_containing(&h, "1 hidden by the filter"),
    );
    p.shot(&mut h, "03-shell-listeners-filtered");
    click_beside(&mut h, "Clear", "Open 2 processes");
    p.check(
        "Clear empties the selection",
        !has_label_starting(&h, "Open 2") && h.state().picker().selected_pids().is_empty(),
    );
    type_into(&mut h, |h| input_below(h, "Listening").rect(), "");

    // The run box with "Decrypt HTTPS" ticked.
    p.check(
        "the run box starts folded",
        !has_label(&h, "Run") && h.state().tool_open().is_none(),
    );
    click(&mut h, "Run a command");
    type_into(
        &mut h,
        |h| input_left_of(h, "Run").rect(),
        "node sync.js --once",
    );
    click(&mut h, "Decrypt HTTPS (launch through proxy)");
    p.check(
        "the run box's 'Decrypt HTTPS' ticks",
        h.state().picker().decrypt_https(),
    );
    p.shot(&mut h, "02b-shell-run-decrypt");
    click(&mut h, "Decrypt HTTPS (launch through proxy)");
    type_into(&mut h, |h| input_left_of(h, "Run").rect(), "");

    // Open an exported session: a bad path, then a real export file.
    click(&mut h, "Open an exported session");
    p.check(
        "one tool section open at a time: opening the export box folds the run box",
        h.state().tool_open() == Some("Open an exported session") && !has_label(&h, "Run"),
    );
    let missing = p.dir.join("data/no-such-file.json");
    type_into(
        &mut h,
        |h| input_left_of(h, "Open").rect(),
        missing.to_str().unwrap(),
    );
    click(&mut h, "Open");
    p.check(
        "opening a missing file shows an error, no tab",
        h.state()
            .error()
            .is_some_and(|e| e.contains("no-such-file.json"))
            && h.state().sessions().is_empty(),
    );
    p.shot(&mut h, "04-shell-open-error");
    let file = p.dir.join("data/earwig-orders-api-81189.json");
    support::api_session().save(&file).unwrap();
    type_into(
        &mut h,
        |h| input_left_of(h, "Open").rect(),
        file.to_str().unwrap(),
    );
    click(&mut h, "Open");
    p.check(
        "opening an export adds a tab on its Whole program tab",
        h.state().error().is_none()
            && h.state().sessions().len() == 1
            && h.state().sessions()[0].tab == Tab::Profile,
    );
    p.shot(&mut h, "05-shell-opened-export");
}

/// A temporary directory, removed on drop (with any CA made in it).
struct TourTmp(PathBuf);

impl TourTmp {
    fn new(name: &str) -> TourTmp {
        let p = std::env::temp_dir().join(format!("earwig-tour-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        TourTmp(p)
    }
}

impl Drop for TourTmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// "HTTPS proxy for my shells": not set up (Install), set up and off,
/// toggled on (a real shared proxy in this process, temporary
/// directories), toggled off, remembered on at the next launch, running
/// in another process (unticking asks it to stop), and Remove. Every rc
/// file is in a temporary home.
fn shell_proxy_scenes(p: &mut Pass) {
    use earwig_core::proxy::shared::{SharedProxyState, state_path, write_state_file};
    use earwig_ui::shell_proxy::{INSTALL_LABEL, REMOVE_LABEL};
    let tmp = TourTmp::new(&format!("shells-{}", p.tag));
    let state = tmp.0.join("state");
    let ca = tmp.0.join("ca");
    let home = tmp.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let zshrc = home.join(".zshrc");
    let original = "export EDITOR=vim\n";
    std::fs::write(&zshrc, original).unwrap();
    let shell = |login: &str| {
        Shell::new(
            ListenerPicker::with_listeners(support::listeners()),
            support::reduced_caps(),
            vec![],
            0,
        )
        .with_shell_proxy(
            state.clone(),
            ca.clone(),
            home.clone(),
            Some(login.to_string()),
        )
    };
    let mut h = p.harness(shell("/bin/zsh"));
    p.check(
        "shells: the section starts folded, with no status while off",
        !has_label(&h, TOGGLE_LABEL),
    );
    click(&mut h, "Shell proxy");
    p.check(
        "shells: the toggle is off at start",
        matches!(h.state().shell_proxy(), ShellProxyState::Off { note: None })
            && h.get_by_label(TOGGLE_LABEL).accesskit_node().toggled()
                == Some(egui::accesskit::Toggled::False),
    );
    p.check(
        "shells: not set up yet, said plainly, with Install naming ~/.zshrc",
        !h.state().shell_integration().installed()
            && has_label_starting(&h, "Shells are not set up")
            && has_label(&h, INSTALL_LABEL)
            && has_label(&h, "adds a block to ~/.zshrc"),
    );
    p.reachable(&h, TOGGLE_LABEL);
    p.reachable(&h, INSTALL_LABEL);
    p.check(
        "shells: the run and export sections are still above it",
        h.get_by_label("Run a command").rect().bottom()
            <= h.get_by_label("Shell proxy").rect().top()
            && h.get_by_label("Open an exported session").rect().bottom()
                <= h.get_by_label(TOGGLE_LABEL).rect().top(),
    );
    p.shot(&mut h, "32-shells-not-installed");

    click(&mut h, INSTALL_LABEL);
    let text = std::fs::read_to_string(&zshrc).unwrap();
    let init = state.join("shell-init.zsh");
    p.check(
        "shells: Install adds one marked block to the temporary ~/.zshrc, keeping the rest, and the code it loads",
        text.starts_with(original)
            && text.matches("# >>> earwig shell integration >>>").count() == 1
            && text.contains(&format!(". '{}'", init.display()))
            && std::fs::read_to_string(&init)
                .is_ok_and(|c| c.starts_with("# earwig shell integration for zsh")),
    );
    p.check(
        "shells: the panel says which file it changed, and that shells follow",
        h.state().shell_integration().installed()
            && has_label_starting(&h, "Added the earwig block to ~/.zshrc")
            && has_label(&h, "Shells follow it: set up in ~/.zshrc")
            && has_label(&h, REMOVE_LABEL),
    );
    p.shot(&mut h, "32b-shells-installed-off");

    click(&mut h, TOGGLE_LABEL);
    let running = matches!(h.state().shell_proxy(), ShellProxyState::Running { .. });
    p.check(
        "shells: toggling on starts the shared proxy, writes the state file and is remembered",
        running && state_path(&state).exists() && h.state().shell_proxy_wanted(),
    );
    p.check(
        "shells: its traffic opens as a tab, shown",
        h.state().sessions().len() == 1
            && h.state().active() == 0
            && h.state().sessions()[0].title() == "HTTPS proxy for shells (earwig window)",
    );
    p.check(
        "shells: the panel says where it runs",
        has_label_starting(&h, "Running on 127.0.0.1:"),
    );
    p.check(
        "shells: the proxy tab has a Process column for its clients",
        has_label(&h, "Process"),
    );
    p.shot(&mut h, "33-shells-running");
    click(&mut h, "Shell proxy");
    p.check(
        "shells: folded while running, the proxy keeps running (status line under the header)",
        h.state().tool_open().is_none()
            && matches!(h.state().shell_proxy(), ShellProxyState::Running { .. }),
    );
    p.shot(&mut h, "33c-shells-running-folded");
    click(&mut h, "Shell proxy");

    click(&mut h, TOGGLE_LABEL);
    p.check(
        "shells: toggling off stops it, removes the state file at once and is remembered off",
        matches!(h.state().shell_proxy(), ShellProxyState::Off { .. })
            && !state_path(&state).exists()
            && !h.state().shell_proxy_wanted(),
    );
    // The session's `exited` event arrives from its wait thread.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !has_label_containing(&h, "proxy stopped") && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
        settle(&mut h);
    }
    p.check(
        "shells: the tab stays, ended ('proxy stopped')",
        h.state().sessions().len() == 1
            && !h.state().sessions()[0].session().is_running()
            && has_label_containing(&h, "proxy stopped"),
    );
    p.shot(&mut h, "33b-shells-stopped");
    // Quitting stops it but keeps it remembered on.
    click(&mut h, TOGGLE_LABEL);
    h.state_mut().stop_shell_proxy();
    p.check(
        "shells: quitting removes the state file and keeps the toggle remembered on",
        !state_path(&state).exists() && h.state().shell_proxy_wanted(),
    );
    drop(h);
    // The next launch turns it on again, its tab not brought forward.
    let mut h = p.harness(shell("/bin/zsh"));
    h.state_mut().restore_shell_proxy(true);
    settle(&mut h);
    p.check(
        "shells: remembered on, a new launch starts it again",
        matches!(h.state().shell_proxy(), ShellProxyState::Running { .. })
            && state_path(&state).exists(),
    );
    h.state_mut().stop_shell_proxy();
    drop(h);

    // Another earwig runs it: a live process and an accepting port.
    let mut other = std::process::Command::new("/bin/sleep")
        .arg("60")
        .spawn()
        .unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    write_state_file(
        &state,
        &SharedProxyState::new(
            addr,
            other.id(),
            ca.join("earwig-ca.pem"),
            ca.join("earwig-ca-bundle.pem"),
            "earwig proxy on",
        ),
    )
    .unwrap();
    let mut h = p.harness(shell("/bin/zsh"));
    click(&mut h, "Shell proxy");
    p.check(
        "shells: a proxy run elsewhere is shown as on, and can be turned off here",
        matches!(h.state().shell_proxy(), ShellProxyState::Elsewhere { pid, .. } if *pid == other.id())
            && has_label_containing(&h, &format!("pid {}", other.id()))
            && is_enabled(&h, TOGGLE_LABEL),
    );
    p.shot(&mut h, "34-shells-elsewhere");
    click(&mut h, TOGGLE_LABEL);
    p.check(
        "shells: unticking asks its owner to stop (this stand-in never does: said so)",
        h.state().sessions().is_empty()
            && state_path(&state).exists()
            && state.join("shared-proxy.stop").exists()
            && has_label_containing(&h, "it has not yet"),
    );
    drop(h);
    let _ = other.kill();
    let _ = other.wait();
    drop(listener);
    let _ = std::fs::remove_file(state_path(&state));
    let _ = std::fs::remove_file(state.join("shared-proxy.stop"));

    // Remove: the file is as it was.
    let mut h = p.harness(shell("/bin/zsh"));
    click(&mut h, "Shell proxy");
    click(&mut h, REMOVE_LABEL);
    p.check(
        "shells: Remove takes the block out, the file is byte-identical, and Install is back",
        std::fs::read_to_string(&zshrc).unwrap() == original
            && !init.exists()
            && has_label_starting(&h, "Removed the earwig block from ~/.zshrc")
            && has_label(&h, INSTALL_LABEL),
    );
    drop(h);

    if p.small {
        return;
    }
    // A login shell earwig cannot set up.
    let mut h = p.harness(shell("/opt/homebrew/bin/fish"));
    click(&mut h, "Shell proxy");
    if !has_label(&h, "Copy") {
        click(&mut h, "Details");
    }
    p.check(
        "shells: an unsupported login shell is named, with zsh's line",
        has_label(
            &h,
            "Your login shell is fish: earwig sets up zsh and bash only.",
        ) && has_label(&h, "eval \"$(earwig shell-init zsh --default-on)\""),
    );
    p.shot(&mut h, "35-shells-fish");
    let mut h = p.harness(shell("/bin/bash"));
    click(&mut h, "Shell proxy");
    if !has_label(&h, "Copy") {
        click(&mut h, "Details");
    }
    p.check(
        "shells: bash gets ~/.bashrc",
        has_label(&h, "eval \"$(earwig shell-init bash --default-on)\"")
            && has_label(&h, "adds a block to ~/.bashrc"),
    );
    drop(h);
}

/// Four sessions: full-mode API, reduced-mode node, an exited command and
/// one with no data yet.
fn session_scenes(p: &mut Pass) {
    let mut h = p.harness(Shell::new(
        ListenerPicker::with_listeners(support::listeners()),
        support::reduced_caps(),
        sessions(),
        0,
    ));

    // --- Traffic (full mode)
    p.check(
        "full-mode session opens on Traffic",
        h.state().sessions()[0].tab == Tab::Traffic,
    );
    p.check(
        "a session exported while running reopens as recorded, not exited",
        has_label_starting(&h, "orders-api (81189) · recorded")
            && has_label_containing(&h, "recorded session (exported 09:56)")
            && !has_label_containing(&h, "process exited"),
    );
    let (shown, total) = status(&h, "flows");
    p.check(
        &format!("traffic table shows {shown} of {total} flows"),
        total == support::api_session().flows.len() && shown == total,
    );
    p.shot(&mut h, "06-traffic-full");
    let traffic_cols = [
        "Time",
        "Kind",
        "Host",
        "Request",
        "Status",
        "Service",
        "Bytes in",
        "Bytes out",
        "Duration",
    ];
    // Status is not the column given up when the window is narrow.
    p.reachable(&h, "Status");
    if p.small {
        p.check(
            "narrow window: the essential Traffic columns fit without scrolling sideways",
            ["Time", "Request", "Status"].iter().all(|c| {
                let r = h.get_by_label(c).rect();
                r.left() >= 0.0 && r.right() <= p.size.x
            }) && has_label_starting(&h, "Columns ("),
        );
    }
    p.columns_reachable(&mut h, "Traffic", &traffic_cols);
    click_row(&mut h, |t| t == "GET /api/orders/1042");
    p.check(
        "clicking an HTTP row opens the details on Headers: General, response, request",
        has_label(&h, "General")
            && has_label_containing(&h, "Response Headers")
            && has_label_containing(&h, "Request Headers"),
    );
    p.shot(&mut h, "07-traffic-http-selected");
    p.check(
        "the details pane starts inside the window",
        h.get_by_label("General").rect().top() < p.size.y - 40.0,
    );
    click_row(&mut h, |t| t == "GET /api/orders/1042");

    // gRPC and HTTP/2 over cleartext h2c.
    type_into(
        &mut h,
        |h| input_right_of(h, "Search").rect(),
        "inventory.internal",
    );
    let (found, _) = status(&h, "flows");
    p.check(
        &format!("search 'inventory.internal' finds the {found} h2c flows"),
        found == 3,
    );
    click_row(&mut h, |t| t == "gRPC inventory.v1.Inventory/Reserve");
    p.check(
        "a gRPC row's Headers show its status and stream",
        has_label(&h, "gRPC Status")
            && has_label(&h, "0 OK")
            && has_label_containing(&h, "HTTP/2 stream 1"),
    );
    click(&mut h, "Payload");
    p.check(
        "its Payload shows the request messages, decoded without the .proto",
        has_label_containing(&h, "Decoded without the .proto")
            && has_label_containing(&h, "\"TEA-GREEN-250\""),
    );
    click(&mut h, "Headers");
    p.check(
        "the failed gRPC call's status reads NOT_FOUND in its row",
        has_label(&h, "NOT_FOUND"),
    );
    p.shot(&mut h, "07b-traffic-grpc-selected");
    click_row(&mut h, |t| t == "GET /healthz?verbose=1");
    p.check(
        "an HTTP/2 row shows its stream and pseudo-headers",
        has_label_containing(&h, "HTTP/2 stream 5")
            && has_label(&h, ":authority")
            && has_label(&h, "inventory.internal:50051"),
    );
    p.shot(&mut h, "07c-traffic-h2-selected");
    click_row(&mut h, |t| t == "GET /healthz?verbose=1");
    type_into(&mut h, |h| input_right_of(h, "Search").rect(), "");

    click(&mut h, "Status");
    p.check(
        "clicking 'Status' sorts: header shows \u{23F6}",
        has_label(&h, "Status \u{23F6}"),
    );
    // The view jumps to the top of the new order (the table was following
    // the newest rows at the bottom).
    let up = numbers(&column(&h, "Status \u{23F6}"));
    p.check(
        &format!("status ascending from the top ({} numeric cells)", up.len()),
        up.len() > 5 && up.windows(2).all(|w| w[0] <= w[1]) && up[0] < 300,
    );
    click(&mut h, "Status \u{23F6}");
    let down = numbers(&column(&h, "Status \u{23F7}"));
    p.check(
        &format!(
            "second click: status descending ({} numeric cells)",
            down.len()
        ),
        down.len() > 5 && down.windows(2).all(|w| w[0] >= w[1]) && down[0] >= 500,
    );
    click(&mut h, "Arrival order");
    p.check(
        "'Arrival order' removes the sort",
        has_label(&h, "Status") && !has_label(&h, "Arrival order"),
    );

    // --- Connections
    click_starting(&mut h, "Connections (");
    p.check(
        "clicking the Connections tab switches to it",
        h.state().sessions()[0].tab == Tab::Connections,
    );
    p.shot(&mut h, "08-connections");
    p.columns_reachable(
        &mut h,
        "Connections",
        &[
            "Time",
            "Host",
            "Port",
            "Proto",
            "Service",
            "State",
            "Bytes in",
            "Bytes out",
            "Duration",
        ],
    );
    p.reachable(&h, "Port");
    click(&mut h, "Port");
    let up = numbers(&column(&h, "Port \u{23F6}"));
    p.check(
        &format!("'Port' click sorts ascending ({} rows read)", up.len()),
        up.len() > 5 && up.windows(2).all(|w| w[0] <= w[1]),
    );
    click(&mut h, "Port \u{23F6}");
    let down = numbers(&column(&h, "Port \u{23F7}"));
    p.check(
        "second 'Port' click sorts descending",
        down.len() > 5 && down.windows(2).all(|w| w[0] >= w[1]) && down[0] > *up.first().unwrap(),
    );
    let (before, total) = status(&h, "connections");
    type_into(&mut h, |h| input_below(h, "Host").rect(), "amazonaws");
    let (after, _) = status(&h, "connections");
    p.check(
        &format!("Host filter 'amazonaws': {before} -> {after} of {total} connections"),
        after > 0 && after < before,
    );
    let hosts = column(&h, "Host");
    p.check(
        "every visible host matches the filter",
        !hosts.is_empty() && hosts.iter().all(|c| c.contains("amazonaws")),
    );
    click_row(&mut h, |t| t.contains("amazonaws.com ("));
    p.check(
        "clicking a connection shows its details",
        has_label_containing(&h, "first seen"),
    );
    p.shot(&mut h, "09-connections-sorted-filtered-selected");

    // --- Logs
    click_starting(&mut h, "Logs (");
    p.check(
        "Logs tab: all 320 lines",
        status(&h, "log lines") == (320, 320),
    );
    p.shot(&mut h, "10-logs");
    type_into(&mut h, |h| input_right_of(h, "Search").rect(), "export");
    let (found, _) = status(&h, "log lines");
    p.check(
        &format!("search 'export' narrows logs to {found}"),
        found > 0 && found < 320,
    );
    p.check(
        "a multi-line message's row says how many lines follow",
        has_label_containing(&h, "export.rs:212:31:  (+5 lines)"),
    );
    click_row(&mut h, |t| t.starts_with("export failed"));
    p.check(
        "selecting the multi-line error opens its details",
        has_label_containing(&h, "ERROR [orders_api::reports] via orders-api.log (Json)"),
    );
    p.check(
        "the details show the message with its line breaks, then the raw line",
        has_label_containing(
            &h,
            "212:31:\ncalled `Option::unwrap()` on a `None` value\nstack backtrace:",
        ) && has_label_containing(&h, "raw line:"),
    );
    p.shot(&mut h, "11-logs-search-selected");
    p.check(
        "a recorded session's tables have no Pause or Follow (nothing new arrives)",
        !has_label(&h, "Pause") && !has_label(&h, "Follow") && has_label(&h, "Clear"),
    );
    type_into(&mut h, |h| input_right_of(h, "Search").rect(), "");
    click_beside(&mut h, "Clear", "Search");
    p.check(
        "Clear empties the log table and says so",
        status(&h, "log lines") == (0, 0)
            && has_label_containing(&h, "All log lines are cleared")
            && has_label_starting(&h, "Logs (0)"),
    );
    p.shot(&mut h, "13-logs-cleared");
    click(&mut h, "Show cleared");
    p.check(
        "Clear is not destructive: 'Show cleared' brings all 320 back",
        status(&h, "log lines") == (320, 320),
    );

    // --- Profile
    click_starting(&mut h, "Whole program (");
    p.check(
        "Whole program tab shows the latest of 2 windows",
        has_text(&h, "window 2 of 2"),
    );
    p.check(
        "recorded session: profiling controls say not running",
        has_label(&h, "process not running: showing what was recorded")
            && !has_label(&h, "Capture")
            && !has_label(&h, "Poll heap"),
    );
    p.check(
        "the summary says '(2 threads)'",
        has_text(&h, "(2 threads)"),
    );
    p.check(
        "profile tables have no streaming controls",
        !has_label(&h, "Pause") && !has_label(&h, "Follow") && !has_label(&h, "Arrival order"),
    );
    p.shot(&mut h, "14-profile-functions");
    click(&mut h, "Modules");
    p.check(
        "Modules sub-tab",
        h.state().sessions()[0].profile().tab == ProfileTab::Modules,
    );
    p.shot(&mut h, "15-profile-modules");
    click(&mut h, "Call tree");
    p.shot(&mut h, "16-profile-calltree");
    click(&mut h, "Flame graph");
    p.check(
        "flame graph starts unzoomed (Zoom out disabled)",
        !is_enabled(&h, "Zoom out"),
    );
    p.shot(&mut h, "17-profile-flame");
    // The caption names the zoomed-in box: "<function>  ·  <n> samples".
    let caption = |h: &H| {
        h.query_all_by(|n| text(n).is_some_and(|t| t.contains("  ·  ") && t.ends_with(" samples")))
            .map(|n| label_of(&n))
            .next()
            .unwrap_or_default()
    };
    let before = caption(&h);
    let zr = h.get_by_label("Zoom out").rect();
    pointer_click(
        &mut h,
        Pos2::new(zr.left() + 120.0, zr.bottom() + 3.0 + 18.0 * 2.5),
    );
    let after = caption(&h);
    p.check(
        &format!(
            "clicking a flame box zooms: '{}' -> '{}'",
            before.split("  ·").next().unwrap_or(""),
            after.split("  ·").next().unwrap_or("")
        ),
        after != before && is_enabled(&h, "Zoom out"),
    );
    p.shot(&mut h, "18-profile-flame-zoomed");
    click(&mut h, "Reset zoom");
    p.check("Reset zoom restores the root", caption(&h) == before);
    click(&mut h, "Heap");
    p.check("Heap sub-tab: 20 snapshots", has_label(&h, "20 snapshots"));
    p.shot(&mut h, "19-profile-heap");
    h.get_by_label_contains("Allocation sites at")
        .scroll_to_me();
    settle(&mut h);
    p.shot(&mut h, "20-profile-heap-leaks-allocsites");

    // --- Reduced-mode node session
    click_starting(&mut h, "node (5151) ·");
    p.check(
        "clicking a session tab activates it",
        h.state().active() == 1,
    );
    p.check(
        "reduced-mode session opens on Connections",
        h.state().sessions()[1].tab == Tab::Connections,
    );
    click(&mut h, "Traffic");
    p.check(
        "reduced-mode Traffic shows the capture banner",
        has_label(
            &h,
            "No packet capture: earwig cannot read this app's traffic directly.",
        ),
    );
    p.check(
        "reduced-mode Traffic lists the polled connections",
        status(&h, "flows").1 == support::node_session().connections.len(),
    );
    p.check(
        "reduced-mode Traffic leaves out the always-empty Request and Status columns",
        !has_label(&h, "Request") && !has_label(&h, "Status") && has_label(&h, "Bytes in"),
    );
    p.shot(&mut h, "21-traffic-reduced");
    click_starting(&mut h, "Whole program (");
    p.shot(&mut h, "22-node-profile-functions");
    click(&mut h, "Flame graph");
    p.shot(&mut h, "23-node-profile-flame");

    // --- Exited session
    click(&mut h, "worker (90411) · recorded");
    p.check(
        "exited session says how it ended",
        has_label_containing(&h, "exited with code 101"),
    );
    click_starting(&mut h, "Logs (");
    let levels = column(&h, "Level");
    p.check(
        &format!("the panic and its continuation lines are errors ({levels:?})"),
        levels.iter().filter(|l| *l == "ERROR").count() == 3
            && !levels.iter().any(|l| l == "NOTICE"),
    );
    p.shot(&mut h, "24-exited-logs");
    click_starting(&mut h, "Whole program");
    p.shot(&mut h, "25-exited-profile");

    // --- A session with no data yet
    click_starting(&mut h, "postgres (6262) ·");
    click(&mut h, "Traffic");
    p.shot(&mut h, "26-empty-traffic");
    p.check(
        "empty reduced Traffic says nothing was recorded",
        has_label(&h, "No flows were recorded in this session."),
    );
    click_starting(&mut h, "Connections (");
    p.check(
        "empty session: 0 of 0 connections, and a message instead of bare headers",
        status(&h, "connections") == (0, 0)
            && has_label(&h, "No connections were recorded in this session."),
    );
    p.shot(&mut h, "27-empty-connections");
    click_starting(&mut h, "Logs (");
    p.shot(&mut h, "28-empty-logs");
    click(&mut h, "Whole program");
    p.check(
        "empty recorded profile does not offer Capture",
        has_label(&h, "No profile was recorded in this session."),
    );
    p.shot(&mut h, "29-empty-profile");
    click(&mut h, "Heap");
    p.check(
        "empty recorded heap does not offer Poll heap",
        has_label(&h, "No heap snapshots were recorded in this session."),
    );
    p.shot(&mut h, "30-empty-profile-heap");

    // --- Launched with "Decrypt HTTPS": the proxy's traffic and status.
    click_starting(&mut h, "sync (7070) ·");
    click(&mut h, "Traffic (5)");
    p.check(
        "proxy session: the header shows the proxy's status",
        has_label_containing(&h, "HTTPS decryption on (127.0.0.1:18443): 3 decrypted, 1 passed through, refused by pinned.example.com"),
    );
    p.check(
        "proxy session: Traffic lists the proxied flows",
        status(&h, "flows") == (5, 5),
    );
    p.shot(&mut h, "21b-traffic-proxy");
    click_row(&mut h, |t| t == "POST /");
    p.check(
        "a decrypted flow says so and shows credentials redacted",
        has_label(&h, "earwig's HTTPS proxy (decrypted)")
            && has_label_containing(
                &h,
                "AWS4-HMAC-SHA256 Credential=[redacted, 18 chars]/20261218/us-east-1/sts/aws4_request",
            )
            && {
                // The token's value, in its row of the headers grid.
                let name = h.get_by_label("X-Amz-Security-Token").rect();
                h.query_all_by_label_contains("[redacted").any(|v| {
                    v.rect().left() > name.right()
                        && (v.rect().center().y - name.center().y).abs() < 4.0
                        && label_of(&v).starts_with("[redacted")
                })
            }
            && !has_label_containing(&h, "ASIAEXAMPLE")
            && !has_label_containing(&h, "Signature=5d672d79"),
    );
    p.shot(&mut h, "21c-traffic-decrypted-selected");
    click_row(&mut h, |t| t == "POST /");

    // --- Close the empty session's tab.
    let tab = starting(&h, "postgres (6262) ·").rect();
    let x = h
        .query_all_by_role_and_label(Role::Button, "x")
        .filter(|b| {
            b.rect().left() > tab.right() && (b.rect().center().y - tab.center().y).abs() < 8.0
        })
        .min_by(|a, b| a.rect().left().total_cmp(&b.rect().left()))
        .unwrap()
        .rect();
    pointer_click(&mut h, x.center());
    p.check(
        "the tab's x closes it",
        h.state().sessions().len() == 4 && !has_label_containing(&h, "postgres (6262)"),
    );

    // --- Export from a session header to a file.
    click_starting(&mut h, "orders-api (81189) ·");
    let out = p.dir.join(format!("data/exported-{}.json", p.tag));
    let _ = std::fs::remove_file(&out);
    type_into(
        &mut h,
        |h| {
            h.query_by(|n| {
                n.role() == Role::TextInput
                    && n.value()
                        .is_some_and(|v| v.ends_with("earwig-orders-api-81189.json"))
            })
            .expect("the export path box")
            .rect()
        },
        out.to_str().unwrap(),
    );
    click(&mut h, "Export");
    let saved = Session::load(&out).map(|s| s.connections(&Default::default()).len());
    p.check(
        &format!("Export writes a loadable file ({saved:?} connections)"),
        has_label_containing(&h, "saved ")
            && saved.is_ok_and(|n| n == support::api_session().connections.len()),
    );
    p.check(
        "the export result has its own line under the header",
        {
            let saved = starting(&h, "saved ").rect();
            let cmd = h
                .get_by_label(
                    "target/debug/orders-api --config config/dev.toml --listen 0.0.0.0:8080 --log-format json",
                )
                .rect();
            saved.top() >= cmd.bottom()
        },
    );
    p.shot(&mut h, "31-session-exported");
}

/// The AWS tab: a decrypted agent worker's calls (summary, errors,
/// throttling and the retry, details), then a session without the
/// proxy, where AWS shows only as encrypted connections.
fn aws_scenes(p: &mut Pass) {
    let mut h = p.harness(Shell::new(
        ListenerPicker::with_listeners(support::listeners()),
        support::reduced_caps(),
        vec![view(support::aws_session()), view(support::node_session())],
        0,
    ));
    let n = support::aws_session().flows.len();
    click(&mut h, &format!("AWS ({n})"));
    p.check(
        "AWS tab lists every AWS call of the session",
        status(&h, "AWS calls") == (n, n),
    );
    p.check(
        "AWS summary counts errors, throttling and retries",
        has_label_starting(&h, "10 calls · 4 errors · 1 throttled · 1 retry"),
    );
    p.check(
        "AWS summary lists each service and operation",
        has_label(&h, "Bedrock Runtime")
            && has_label(&h, "Tokens in/out")
            && has_label(&h, "412 / 96"),
    );
    p.shot(&mut h, "40-aws-calls");
    // The grid's headers repeat the table's: hide it to read the columns.
    click(&mut h, "By operation");
    let ops = column(&h, "Operation");
    p.check(
        &format!("AWS rows name the operation ({ops:?})"),
        [
            "GetCallerIdentity",
            "Query",
            "Converse",
            "PutItem",
            "GetObject",
            "SendMessage",
            "Invoke",
        ]
        .iter()
        .all(|o| ops.iter().any(|c| c == o)),
    );
    let st = column(&h, "Status");
    p.check(
        &format!("AWS status shows the error code ({st:?})"),
        st.iter().any(|c| c == "400 throttled")
            && st.iter().any(|c| c == "400 ConditionalCheckFailed")
            && st.iter().any(|c| c == "404 NoSuchKey"),
    );
    click(&mut h, "By operation");
    click_row(&mut h, |t| t == "Converse");
    let d = label_of(&h.get_by_label_contains("── AWS "));
    p.check(
        "AWS details: model, tokens, request id, then the exchange, redacted",
        d.contains("── AWS Bedrock Runtime Converse ──")
            && d.contains("us.anthropic.claude-haiku-4-5-20251001-v1:0")
            && d.contains("input tokens    412")
            && d.contains("request id")
            && d.contains("── request ──")
            && d.contains(
                "Credential=[redacted, 20 chars]/20261218/us-east-1/bedrock/aws4_request",
            )
            && !d.contains("AKIAIOSFODNN7EXAMPLE"),
    );
    p.shot(&mut h, "41-aws-call-details");
    click_row(&mut h, |t| t == "Converse");
    type_into(&mut h, |h| input_right_of(h, "Search").rect(), "throttled");
    p.check(
        "searching \"throttled\" finds the throttled write",
        status(&h, "AWS calls") == (1, n),
    );
    p.shot(&mut h, "42-aws-search-throttled");

    // Reduced mode without the proxy: AWS connections, encrypted.
    click_starting(&mut h, "node (5151) ·");
    click_starting(&mut h, "AWS (");
    p.check(
        "without the proxy, AWS calls are encrypted connections with a hint",
        has_label_containing(&h, "Encrypted connections: only the service and region")
            && has_label_starting(&h, "23 encrypted connections · ")
            && has_label(&h, "(encrypted)"),
    );
    p.shot(&mut h, "43-aws-encrypted");
}

/// A Traffic row for `POST <path>` with a JSON body, answered `status`.
fn posted(id: u64, ts: u64, path: &str, body: &str, status: u16) -> earwig_core::Flow {
    let http = earwig_core::HttpMessage {
        is_request: true,
        method: Some("POST".into()),
        path: Some(path.into()),
        version: "HTTP/1.1".into(),
        headers: vec![("Content-Type".into(), "application/json".into())],
        body_len: Some(body.len() as u64),
        body_preview: Some(body.into()),
        complete: true,
        ts_ms: ts,
        ..Default::default()
    };
    let response = earwig_core::HttpMessage {
        status: Some(status),
        version: "HTTP/1.1".into(),
        body_len: Some(2),
        body_preview: Some("{}".into()),
        complete: true,
        ts_ms: ts + 40,
        ..Default::default()
    };
    earwig_core::Flow {
        id,
        ts_ms: ts,
        kind: earwig_core::FlowKind::Http,
        direction: earwig_core::Direction::Inbound,
        local: "127.0.0.1:8080".parse().unwrap(),
        remote: format!("127.0.0.1:{}", 50_000 + id).parse().unwrap(),
        host: Some("localhost".into()),
        bytes_in: body.len() as u64 + 120,
        bytes_out: 160,
        end_ms: Some(ts + 40),
        http: Some(http),
        response: Some(response),
        ..Default::default()
    }
}

/// An agent server whose every request is `POST /invocations` (the bodies
/// seen on podman's gvproxy), plus JSON-RPC and GraphQL calls.
fn invocations_session() -> SessionExport {
    let mut e = support::api_session();
    e.info.process.pid = 8181;
    e.info.process.name = "agent-api".into();
    e.info.session = format!("8181-{}", support::BASE);
    e.connections.clear();
    e.logs.clear();
    e.profiles.clear();
    e.heap.clear();
    e.overview = None;
    let b = support::BASE;
    let bodies: [(&str, &str, u16); 9] = [
        (
            "/invocations",
            r#"{"input":{"x":2,"y":3},"context":false}"#,
            200,
        ),
        (
            "/invocations",
            r#"{"input":{"x":"two"},"context":false}"#,
            500,
        ),
        (
            "/invocations",
            r#"{"utterance":"what is 2 + 3","context":true}"#,
            200,
        ),
        (
            "/invocations",
            r#"{"requestId":"fsreq-earwig-async-1797657815","utterance":"a sentence about otters, please","input":{"topic":"otters"},"context":true}"#,
            202,
        ),
        (
            "/invocations",
            r#"{"requestId":"fsreq-earwig-async-1797657815","context":true}"#,
            200,
        ),
        (
            "/mcp",
            r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"get_weather","arguments":{"city":"Oslo"}}}"#,
            200,
        ),
        (
            "/mcp",
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            200,
        ),
        (
            "/graphql",
            r#"{"query":"mutation CreateOrder($sku: String!) { createOrder(sku: $sku) { id } }","variables":{"sku":"TEA"}}"#,
            200,
        ),
        (
            "/invocations",
            r#"{"action":"approve","password":"hunter2"}"#,
            200,
        ),
    ];
    e.flows = bodies
        .iter()
        .enumerate()
        .map(|(i, (path, body, st))| posted(i as u64 + 1, b + i as u64 * 1_500, path, body, *st))
        .collect();
    e
}

/// Tables: live controls (Pause, Follow, and selecting a row stops
/// Follow), the Summary column, narrow windows (columns hidden to fit,
/// the Columns menu, the scroll bar pinned when scrolling sideways), the
/// full AWS error code on hover, and a proxy-only session's tabs.
fn table_scenes(p: &mut Pass) {
    // A live session: the export's data, still "running".
    let mut proxy_only = support::proxied_session();
    proxy_only.info.process.pid = 0;
    proxy_only.info.process.name = "HTTPS proxy".into();
    proxy_only.info.process.command = String::new();
    proxy_only.info.session = format!("0-{}", support::BASE);
    proxy_only.connections.clear();
    let mut h = p.harness(Shell::new(
        ListenerPicker::with_listeners(support::listeners()),
        support::full_caps(),
        vec![
            SessionView::new(Session::open_demo(support::api_session())),
            view(invocations_session()),
            view(proxy_only),
            view(support::aws_session()),
        ],
        0,
    ));
    if !h.state().sessions()[0].tab.eq(&Tab::Traffic) {
        click_starting(&mut h, "Traffic (");
    }
    let follow = |h: &H| h.get_by_label("Follow").accesskit_node().toggled();
    use egui::accesskit::Toggled;
    p.check(
        "a live table offers Pause and Follow, Follow on",
        has_label(&h, "Pause") && follow(&h) == Some(Toggled::True),
    );
    click_row(&mut h, |t| t == "GET /api/orders/1042");
    p.check(
        "selecting a row turns Follow off, so the row stays in view",
        follow(&h) == Some(Toggled::False)
            && h.state().sessions()[0].traffic_table().selected().is_some()
            && !h.state().sessions()[0].traffic_table().is_following(),
    );
    p.shot(&mut h, "60-traffic-live-selected");
    click_row(&mut h, |t| t == "GET /api/orders/1042");
    p.check(
        "deselecting the row turns Follow back on",
        follow(&h) == Some(Toggled::True),
    );
    click(&mut h, "Pause");
    p.check(
        "Pause turns into Resume and the status says paused",
        has_label(&h, "Resume") && has_label_containing(&h, "paused, 0 waiting"),
    );
    click(&mut h, "Resume");

    // Narrow: low-priority columns hide; the Columns menu brings one back
    // and the table scrolls sideways with its scroll bar in view.
    if p.small {
        let hidden = h.state().sessions()[0].traffic_table().auto_hidden().len();
        p.check(
            &format!("900 px: {hidden} low-priority Traffic columns hidden to fit"),
            hidden > 0 && has_label(&h, &format!("Columns ({hidden} hidden)")),
        );
        click(&mut h, &format!("Columns ({hidden} hidden)"));
        p.shot(&mut h, "06c-traffic-columns-menu");
        click(&mut h, "Bytes in (hidden to fit)");
        h.key_press(Key::Escape);
        settle(&mut h);
        p.check(
            "ticking a hidden column in the Columns menu shows it",
            has_label(&h, "Bytes in"),
        );
        // Every column on: more than fits, so the table scrolls sideways.
        for _ in 0..8 {
            let Some(menu) = h
                .query_all_by(|n| text(n).is_some_and(|t| t.starts_with("Columns (")))
                .next()
                .map(|n| label_of(&n))
            else {
                break;
            };
            click(&mut h, &menu);
            let item = h
                .query_all_by(|n| text(n).is_some_and(|t| t.ends_with(" (hidden to fit)")))
                .next()
                .map(|n| label_of(&n));
            match item {
                Some(i) => click(&mut h, &i),
                None => {
                    h.key_press(Key::Escape);
                    settle(&mut h);
                    break;
                }
            }
            h.key_press(Key::Escape);
            settle(&mut h);
        }
        h.get_by_label("Bytes in").scroll_to_me();
        settle(&mut h);
        let bar = h.state().sessions()[0].traffic_table().pinned_scrollbar();
        p.check(
            &format!("scrolled sideways, the vertical scroll bar stays at the window's right edge ({bar:?})"),
            bar.is_some_and(|b| b.right() <= p.size.x && b.right() > p.size.x - 40.0),
        );
        p.shot(&mut h, "06b-traffic-scrolled-right");
        h.get_by_label("Time").scroll_to_me();
        settle(&mut h);
    }

    // The Summary column: rows that all read `POST /invocations`.
    click_starting(&mut h, "agent-api (8181)");
    p.check(
        "a recorded session shows no Pause or Follow",
        !has_label(&h, "Pause") && !has_label(&h, "Follow"),
    );
    let sums = column(&h, "Summary");
    p.check(
        &format!("Summary tells the same-path rows apart ({sums:?})"),
        [
            "input={x=2 y=3} context=false",
            "utterance=\"what is 2 + 3\"",
            "tools/call get_weather",
            "initialize",
            "mutation CreateOrder",
            "action=approve",
        ]
        .iter()
        .all(|w| sums.iter().any(|c| c == w))
            && !sums.iter().any(|c| c.contains("hunter2")),
    );
    type_into(&mut h, |h| input_right_of(h, "Search").rect(), "otters");
    p.check(
        "the search finds a row by its summary",
        status(&h, "flows").0 == 1,
    );
    type_into(&mut h, |h| input_right_of(h, "Search").rect(), "");
    click(&mut h, "Summary");
    let sorted = column(&h, "Summary \u{23F6}");
    p.check(
        "Summary sorts",
        sorted.len() > 3
            && sorted
                .windows(2)
                .all(|w| w[0].to_lowercase() <= w[1].to_lowercase()),
    );
    p.shot(&mut h, "62-traffic-summary");

    // A proxy-only session: only Traffic (and AWS).
    click_starting(&mut h, "HTTPS proxy");
    p.check(
        "a proxy-only session has no Connections, Logs or Whole program tab",
        has_label_starting(&h, "Traffic (")
            && !has_label_starting(&h, "Connections (")
            && !has_label_starting(&h, "Logs (")
            && !has_label_starting(&h, "Whole program"),
    );
    p.shot(&mut h, "63-proxy-only-tabs");

    // AWS: the full error code fits at 1400 px, and shows on hover.
    click_starting(&mut h, "python3.12 (4242)");
    click_starting(&mut h, "AWS (");
    click(&mut h, "By operation");
    if !p.small {
        let st = h.get_by_label("Status").rect().left();
        let next = h.get_by_label("Duration").rect().left();
        p.check(
            &format!(
                "1400 px: the AWS Status column fits `400 ConditionalCheckFailed` ({:.0} px)",
                next - st
            ),
            next - st >= 190.0,
        );
    }
    let cell = h
        .query_all_by(|n| {
            n.role() == Role::Label && text(n).as_deref() == Some("400 ConditionalCheckFailed")
        })
        .next()
        .expect("the ConditionalCheckFailed row")
        .rect();
    h.event(egui::Event::PointerMoved(
        cell.left_center() + Vec2::new(8.0, 0.0),
    ));
    for _ in 0..6 {
        h.run_ok();
        std::thread::sleep(std::time::Duration::from_millis(120));
    }
    p.check(
        "hovering the status shows the full code and message",
        has_label_containing(
            &h,
            "ConditionalCheckFailedException: The conditional request failed",
        ),
    );
    p.shot_hover(&mut h, "64-aws-status-hover");
}

#[test]
fn ui_tour() {
    // Times in the tables are local time: show them in UTC so the pictures
    // are the same on every machine. Set before any thread reads it.
    // SAFETY: the tour is the only test in this binary; nothing else is
    // running yet.
    unsafe { std::env::set_var("TZ", "UTC") };
    clean(&out_dir());
    let mut all_files = Vec::new();
    let mut all_checks = Vec::new();
    let mut all_findings = Vec::new();
    for (theme, w, h, small) in [
        (Theme::Dark, 1400.0, 900.0, false),
        (Theme::Light, 1400.0, 900.0, false),
        (Theme::Dark, 900.0, 600.0, true),
    ] {
        let mut p = Pass::new(theme, w, h, small);
        shell_scenes(&mut p);
        side_panel_scenes(&mut p);
        shell_proxy_scenes(&mut p);
        session_scenes(&mut p);
        aws_scenes(&mut p);
        table_scenes(&mut p);
        all_files.append(&mut p.files);
        all_checks.append(&mut p.checks);
        all_findings.append(&mut p.findings);
    }
    // The AWS tab also light and small (its table is wide).
    let mut p = Pass::new(Theme::Light, 900.0, 600.0, true);
    aws_scenes(&mut p);
    all_files.append(&mut p.files);
    all_checks.append(&mut p.checks);
    all_findings.append(&mut p.findings);
    let dir = out_dir();
    all_checks.extend(all_findings.iter().cloned());
    std::fs::write(dir.join("assertions.txt"), all_checks.join("\n") + "\n").unwrap();
    println!(
        "\n{} screenshots, {} passed checks, {} layout findings in {}",
        all_files.len(),
        all_checks.len() - all_findings.len(),
        all_findings.len(),
        dir.display()
    );
}

// ------------------------------------------------- side panel (listeners)

/// The count in a group's header, "Developer tools (11)".
fn group_count(h: &H, group: &str) -> usize {
    let prefix = format!("{group} (");
    h.query_all_by(move |n| text(n).is_some_and(|t| t.starts_with(&prefix)))
        .next()
        .map(|n| label_of(&n))
        .and_then(|l| {
            l.rsplit('(')
                .next()
                .and_then(|x| x.trim_end_matches(')').parse().ok())
        })
        .unwrap_or_else(|| panic!("no header for {group:?}"))
}

/// A card's accessible name is its title and ports ("apiserver :8000").
fn is_card_label(l: &str) -> bool {
    l.split(' ')
        .any(|w| w.len() > 1 && w.starts_with(':') && w[1..].parse::<u16>().is_ok())
        && !l.starts_with("select ")
}

/// Cards on screen.
fn cards_shown(h: &H) -> usize {
    h.query_all_by(|n| n.role() == Role::Button && n.label().is_some_and(|l| is_card_label(&l)))
        .count()
}

/// ⌘-click the widget labelled `label` (scrolled into view first).
fn cmd_click(h: &mut H, label: &str) {
    h.get_by_label(label).scroll_to_me();
    settle(h);
    h.get_by_label(label).click_modifiers(Modifiers::COMMAND);
    settle(h);
}

fn top_of(h: &H, label: &str) -> f32 {
    h.get_by_label(label).rect().top()
}

/// Children posing as listening processes of a project, so clicking their
/// cards attaches real sessions. Killed on drop (with the harness first).
struct Workers(Vec<std::process::Child>);

impl Workers {
    fn spawn(n: usize) -> Workers {
        Workers(
            (0..n)
                .map(|_| {
                    std::process::Command::new("/bin/sleep")
                        .arg("120")
                        .spawn()
                        .unwrap()
                })
                .collect(),
        )
    }

    fn listeners(&self) -> Vec<earwig_core::Listener> {
        self.0
            .iter()
            .enumerate()
            .flat_map(|(i, c)| {
                let bin = format!("worker-{}", (b'a' + i as u8) as char);
                support::Spec::new(
                    c.id(),
                    &[18_001 + i as u16],
                    "worker",
                    &format!("target/debug/{bin} --queue jobs"),
                )
                .exe(&format!("/Users/dev/shop/worker/target/debug/{bin}"))
                .cwd("/Users/dev/shop/worker")
                .started(1 + i as u64)
                .listeners()
            })
            .collect()
    }
}

impl Drop for Workers {
    fn drop(&mut self) {
        for c in &mut self.0 {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

/// The side panel: groups, folding, tooltip, filter, selection, sessions
/// already open, new listeners, empty states, a long list, a narrow panel.
fn side_panel_scenes(p: &mut Pass) {
    let shell = |l: Vec<earwig_core::Listener>| {
        Shell::new(
            ListenerPicker::with_listeners(l),
            support::reduced_caps(),
            vec![],
            0,
        )
    };
    let mut h = p.harness(shell(support::listeners()));
    p.check(
        "your projects come first, unfolded",
        has_label(&h, "apiserver :8000")
            && top_of(&h, "Your projects (6)") < top_of(&h, "Developer tools (11)"),
    );
    p.check(
        "the apiserver venv python is the project 'apiserver'; Rust binaries are theirs",
        has_label(&h, "apiserver :8000")
            && has_label(&h, "signalsreport :7880")
            && has_label(&h, "stocks :7890"),
    );
    p.check(
        "your projects: most recently started on top",
        top_of(&h, "apiserver :8000") < top_of(&h, "web :5173")
            && top_of(&h, "web :5173") < top_of(&h, "orders-api :8080 :9100")
            && top_of(&h, "orders-api :8080 :9100") < top_of(&h, "stocks :7890"),
    );
    p.check(
        "tools, apps and system start folded, with counts",
        !has_label(&h, "ollama :11434")
            && group_count(&h, "Developer tools") == 11
            && group_count(&h, "Apps") == 2
            && group_count(&h, "System") == 2,
    );
    p.check(
        "no command lines in the list (they are in the tooltip)",
        !has_label_containing(&h, "--log-format") && !has_label_containing(&h, "-mtu 1500"),
    );
    let side_w = h.get_by_label("Your projects (6)").rect().right();
    p.check(
        "a very long project name stays inside its card",
        h.query_all_by(|n| {
            n.label()
                .is_some_and(|l| l.starts_with("customer-onboarding"))
        })
        .all(|n| n.rect().right() <= side_w + 1.0),
    );
    p.shot(&mut h, "40-side-default");

    // Names: Package. Projects are called what their manifest says; the
    // ones without a manifest name keep their folder.
    p.check(
        "names: Folder is the default",
        h.state().naming() == earwig_core::ProjectNaming::Folder,
    );
    click(&mut h, earwig_ui::picker::NAME_BY_PACKAGE);
    p.check(
        "names: by package, apiserver is api-server and web is @shop/storefront; stocks keeps its folder",
        h.state().naming() == earwig_core::ProjectNaming::Package
            && has_label(&h, "api-server :8000")
            && has_label(&h, "@shop/storefront :5173")
            && has_label(&h, "orders-api :8080 :9100")
            && has_label(&h, "stocks :7890")
            && !has_label(&h, "apiserver :8000"),
    );
    p.reachable(&h, earwig_ui::picker::NAME_BY_PACKAGE);
    p.reachable(&h, earwig_ui::picker::NAME_BY_FOLDER);
    // The filter finds a project by either name.
    h.state_mut().picker_mut().set_filter("apiserver");
    settle(&mut h);
    p.check(
        "names: the filter still matches the folder name",
        has_label(&h, "api-server :8000"),
    );
    h.state_mut().picker_mut().set_filter("");
    p.shot(&mut h, "40b-side-names-package");
    click(&mut h, earwig_ui::picker::NAME_BY_FOLDER);
    p.check(
        "names: back to folders",
        has_label(&h, "apiserver :8000") && has_label(&h, "web :5173"),
    );

    // Unfold the tools; the four claude processes are one row.
    click(&mut h, "Developer tools (11)");
    p.check(
        "clicking a group's header unfolds it",
        has_label(&h, "ollama :11434") && has_label(&h, "gvproxy :8888 :59401"),
    );
    p.check(
        "four identical claude processes are one row",
        has_label(&h, "claude \u{D7}4") && !has_label(&h, "claude :49483"),
    );
    click(&mut h, "claude \u{D7}4");
    p.check(
        "the claude row unfolds into its four processes",
        [
            "claude :49483",
            "claude :51461",
            "claude :54818",
            "claude :65192",
        ]
        .iter()
        .all(|l| has_label(&h, l)),
    );
    p.check(
        "the unfolded group is remembered as such",
        !h.state()
            .picker()
            .collapsed_groups()
            .contains(&AppCategory::Tool),
    );
    p.shot(&mut h, "41-side-group-expanded");
    click(&mut h, "claude \u{D7}4");
    click(&mut h, "Developer tools (11)");
    p.check(
        "clicking the header again folds it",
        !has_label(&h, "ollama :11434")
            && h.state()
                .picker()
                .collapsed_groups()
                .contains(&AppCategory::Tool),
    );

    // The tooltip has what the card leaves out.
    h.get_by_label("apiserver :8000").hover();
    h.run_steps(30);
    p.check(
        "hovering a card shows its command line, project and pid",
        has_label_containing(&h, ".venv/bin/python3 server.py")
            && has_label_containing(&h, "source/python/apiserver")
            && has_label_starting(&h, "75435"),
    );
    p.shot_hover(&mut h, "42-side-hover-tooltip");
    h.remove_cursor();
    settle(&mut h);

    // Filtering unfolds the groups and hides what does not match.
    type_into(&mut h, |h| input_below(h, "Listening").rect(), "podman");
    p.check(
        "filtering 'podman' shows gvproxy, vfkit and Podman Desktop from the folded tools",
        has_label(&h, "gvproxy :8888 :59401")
            && has_label(&h, "vfkit :62541")
            && has_label(&h, "Podman Desktop :44000")
            && !has_label(&h, "apiserver :8000")
            && cards_shown(&h) == 3,
    );
    p.shot(&mut h, "43-side-filter");
    type_into(&mut h, |h| input_below(h, "Listening").rect(), "claude");
    p.check(
        "while filtering, siblings show one by one",
        cards_shown(&h) == 4 && has_label(&h, "claude :49483"),
    );
    type_into(&mut h, |h| input_below(h, "Listening").rect(), "zzz");
    p.check(
        "no match says so",
        has_label_containing(&h, "Nothing matches") && cards_shown(&h) == 0,
    );
    p.shot(&mut h, "43b-side-filter-no-match");
    click(&mut h, "\u{D7}");
    p.check(
        "the filter's \u{D7} clears it",
        h.state().picker().filter().is_empty() && has_label(&h, "apiserver :8000"),
    );

    // Selecting several.
    cmd_click(&mut h, "apiserver :8000");
    cmd_click(&mut h, "web :5173");
    p.check(
        "\u{2318}-clicking two cards offers 'Open 2 processes'",
        has_label(&h, "Open 2 processes") && h.state().sessions().is_empty(),
    );
    p.shot(&mut h, "44-side-multiselect");
    cmd_click(&mut h, "web :5173");
    p.check(
        "\u{2318}-clicking again unselects",
        has_label(&h, "Open 1 process"),
    );
    click_beside(&mut h, "Clear", "Open 1 process");
    drop(h);

    // A listener that appears while the window is open.
    let all = support::listeners();
    let without_web: Vec<_> = all.iter().filter(|l| l.port != 5173).cloned().collect();
    let mut h = p.harness(shell(without_web));
    h.state_mut().picker_mut().set_listeners(all);
    settle(&mut h);
    p.check(
        "a listener that appears is marked new (and only it)",
        h.state().picker().is_new(9020) && !h.state().picker().is_new(75435),
    );
    p.shot(&mut h, "46-side-new");
    drop(h);

    // Only macOS and an app listen.
    let mut h = p.harness(shell(support::system_only_listeners()));
    p.check(
        "none of your projects: the panel says so and how to start one",
        has_label(&h, "No projects of yours are listening.")
            && has_label(&h, "Start your app, or run one below.")
            && group_count(&h, "System") == 2,
    );
    p.shot(&mut h, "47-side-only-system");
    drop(h);

    // A long list scrolls and stays quick.
    let mut h = p.harness(shell(support::many_listeners(48)));
    let t = std::time::Instant::now();
    h.run_steps(10);
    let per_frame = t.elapsed() / 10;
    p.check(
        &format!("66 processes: a frame takes {per_frame:?} (under 50 ms)"),
        per_frame < std::time::Duration::from_millis(50),
    );
    cmd_click(&mut h, "svc-00 :10000");
    p.check(
        "the bottom of a long list is reachable by scrolling",
        has_label(&h, "Open 1 process"),
    );
    p.shot(&mut h, "49-side-many");
    drop(h);

    // Real sessions: single click opens and shows; a second click shows
    // the same tab; ⌘-click several and Open N.
    let workers = Workers::spawn(3);
    let mut l = support::listeners();
    l.extend(workers.listeners());
    let mut h = p.harness(shell(l));
    cmd_click(&mut h, "worker :18002");
    cmd_click(&mut h, "worker :18003");
    click(&mut h, "Open 2 processes");
    p.check(
        "Open 2 processes opens two sessions",
        h.state().sessions().len() == 2 && h.state().picker().selected_pids().is_empty(),
    );
    click(&mut h, "worker :18001");
    let pid1 = workers.0[0].id();
    p.check(
        "a single click on a card opens its session and shows it",
        h.state().sessions().len() == 3
            && h.state().sessions()[h.state().active()].session().pid() == pid1,
    );
    h.state_mut().set_active(0);
    settle(&mut h);
    click(&mut h, "worker :18001");
    p.check(
        "clicking a listener that is open already shows its tab, no duplicate",
        h.state().sessions().len() == 3
            && h.state().sessions()[h.state().active()].session().pid() == pid1,
    );
    p.shot(&mut h, "45-side-session-open");
    drop(h);
    drop(workers);

    // The narrowest side panel (220 px).
    if !p.small {
        let size = Vec2::new(846.0, 600.0);
        let mut h = Harness::builder()
            .with_size(size)
            .with_theme(p.theme)
            .with_max_steps(16)
            .wgpu()
            .build_eframe(|_| shell(support::listeners()));
        h.run_ok();
        let w = h.get_by_label("Your projects (6)").rect().right();
        p.check(
            &format!("narrow panel: the list is {w:.0} px wide and every card fits"),
            w <= 222.0
                && h.query_all_by(|n| {
                    n.role() == Role::Button && n.label().is_some_and(|l| is_card_label(&l))
                })
                .all(|n| n.rect().right() <= w + 1.0),
        );
        click(&mut h, "Developer tools (11)");
        p.shot(&mut h, "50-side-narrow-220");
    }
}
