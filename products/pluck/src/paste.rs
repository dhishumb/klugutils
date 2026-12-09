//! Put an item on the clipboard, hand focus back to whatever app had it
//! before the panel opened and — if `paste_on_select` is on and the OS
//! lets us — synthesize the paste chord there. Blocking; run it on a
//! thread.

use std::thread;
use std::time::Duration;

use clipboard_rs::ClipboardContent;
use clipboard_rs::common::RustImage;
use clipboard_rs::{Clipboard, ClipboardContext, RustImageData};
use enigo::{Direction, Enigo, Key, Keyboard, Settings};

use crate::store::{self, Fingerprint, Item, Kind};
use crate::{config, focus};

/// Run `f` on the system clipboard.
///
/// X11 (3.38.0): one context for the process's whole run. A clipboard-rs
/// context opens two X connections and a thread that serves the
/// selection, and that thread never ends, so a context per call leaked
/// both on every copy; and the selection lives only while its owner
/// does, so the one context is also what keeps a copy pasteable. Calls
/// are serialised: two reads on its one connection would take each
/// other's replies. Elsewhere a context per call, as before.
#[cfg(target_os = "linux")]
pub fn with_clipboard<R>(f: impl FnOnce(&ClipboardContext) -> R) -> Result<R, String> {
    use std::sync::Mutex;
    static CTX: Mutex<Option<ClipboardContext>> = Mutex::new(None);
    let mut slot = CTX.lock().unwrap_or_else(|p| p.into_inner());
    if slot.is_none() {
        *slot = Some(ClipboardContext::new().map_err(|e| format!("clipboard: {e:?}"))?);
    }
    match slot.as_ref() {
        Some(ctx) => Ok(f(ctx)),
        None => Err("clipboard: no context".into()),
    }
}

#[cfg(not(target_os = "linux"))]
pub fn with_clipboard<R>(f: impl FnOnce(&ClipboardContext) -> R) -> Result<R, String> {
    let ctx = ClipboardContext::new().map_err(|e| format!("clipboard: {e:?}"))?;
    Ok(f(&ctx))
}

/// The system clipboard as a `Board`: each call goes through
/// `with_clipboard`, so a secret held for 30 s never holds the clipboard
/// from the capture meanwhile.
pub(crate) struct System;

impl Board for System {
    fn text(&self) -> Option<String> {
        with_clipboard(|c| c.get_text().ok()).ok().flatten()
    }
    fn put(&self, text: &str) -> Result<(), String> {
        with_clipboard(|c| Board::put(c, text))?
    }
    fn put_secret(&self, text: &str) -> Result<(), String> {
        with_clipboard(|c| Board::put_secret(c, text))?
    }
    fn clear(&self) {
        let _ = with_clipboard(Board::clear);
    }
}

/// Paste any item: text as before; images via `set_image`, files as file
/// URLs via `set_files` (so pasting into Finder copies the files). For
/// images and files our own clipboard write is not recorded again; the
/// item moves to the front instead, as a re-copied text does.
pub fn paste_item(item: Item, restore_focus: bool) {
    if let Kind::Text(t) = &item.kind {
        paste_text(t.to_string(), restore_focus);
        return;
    }
    let synth = should_synthesize();
    hand_back_focus(restore_focus);
    if let Err(e) = put_on_clipboard(&item) {
        say!("clipboard write failed: {e}");
        return;
    }
    store::touch(item.id);
    if !synth {
        say!("item on the clipboard; paste with Cmd/Ctrl+v");
        return;
    }
    thread::sleep(Duration::from_millis(20));
    if let Err(e) = synthesize_paste() {
        say!("paste synth failed ({e}); the item is on the clipboard, use Cmd/Ctrl+v");
    }
}

/// Write `item` to the system clipboard with capture suppressed, so the
/// watcher does not record it a second time. Used by `paste_item` and by
/// the daemon for `pluck copy`. A no-op (Ok) in an isolated daemon.
pub fn put_on_clipboard(item: &Item) -> Result<(), String> {
    if store::isolated() {
        say!("isolated; not writing the system clipboard");
        return Ok(());
    }
    // The image is decoded before the clipboard is taken.
    let img = match &item.kind {
        Kind::Image { .. } => {
            let png = store::read_blob(&item.kind)?;
            let img = RustImageData::from_bytes(&png).map_err(|e| format!("decode image: {e}"))?;
            // The watcher sees the image re-encoded (clipboard-rs writes
            // and reads RGBA PNG); suppress that encoding, not ours.
            let canonical = img.to_png().map_err(|e| format!("encode image: {e}"))?;
            store::suppress_capture_of(Fingerprint::of_png(canonical.get_bytes()));
            Some(img)
        }
        _ => None,
    };
    with_clipboard(|ctx| match (&item.kind, img) {
        (Kind::Text(t), _) => {
            store::suppress_capture_of(Fingerprint::Text(t.to_string()));
            ctx.set_text(t.to_string())
        }
        (Kind::Image { .. }, Some(img)) => ctx.set_image(img),
        (Kind::Image { .. }, None) => Ok(()),
        (Kind::Files(files), _) => {
            store::suppress_capture_of(Fingerprint::Files(files.clone()));
            ctx.set_files(
                files
                    .iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect(),
            )
        }
    })?
    .map_err(|e| format!("clipboard write: {e:?}"))
}

/// Put `text` on the system clipboard (no paste, no focus change): the
/// launcher's `Ctrl+c` copies (3.7.0). With `history` off the clipboard
/// watcher is told to skip it (a token, a curl command with credentials
/// in it), so it never lands in Pluck's history. A no-op in an isolated
/// daemon, like `put_on_clipboard`.
/// The clipboard's text (the note editor's Control+v on macOS, where
/// egui only pastes on Command+v).
pub fn read_text() -> Option<String> {
    with_clipboard(|c| c.get_text().ok()).ok().flatten()
}

pub fn copy_text(text: &str, history: bool) -> Result<(), String> {
    if store::isolated() {
        say!("isolated; not writing the system clipboard");
        return Ok(());
    }
    if history {
        return with_clipboard(|ctx| ctx.set_text(text.to_string()))?
            .map_err(|e| format!("clipboard write: {e:?}"));
    }
    store::suppress_capture_of(Fingerprint::Text(text.to_string()));
    with_clipboard(|ctx| ctx.set(secret_contents(text)))?
        .map_err(|e| format!("clipboard write: {e:?}"))
}

/// The pasteboard types a secret is written with, beside its text
/// (nspasteboard.org): concealed (do not show or record it) and transient
/// (do not keep it), which other clipboard managers honour, and Pluck's
/// own type, which every Pluck daemon skips whatever its settings say.
/// 3.35.0: `paste_secret` and `copy_secret` (Passwords) use them too, as
/// `copy_text(_, false)` already did (it gains the transient type).
pub const SECRET_TYPES: [&str; 3] = [
    "org.nspasteboard.ConcealedType",
    "org.nspasteboard.TransientType",
    store::NO_HISTORY_TYPE,
];

/// `text` and the empty `SECRET_TYPES` markers, for one clipboard write.
pub fn secret_contents(text: &str) -> Vec<ClipboardContent> {
    let mut v = vec![ClipboardContent::Text(text.to_string())];
    v.extend(
        SECRET_TYPES
            .iter()
            .map(|t| ClipboardContent::Other((*t).to_string(), Vec::new())),
    );
    v
}

/// How long a secret stays on the clipboard waiting for the user's own
/// ⌘v when the paste keystroke is not synthesized.
pub const SECRET_LINGER: Duration = Duration::from_secs(30);
/// How often a lingering secret checks whether the clipboard changed.
const SECRET_TICK: Duration = Duration::from_millis(500);

/// The caller hides the panel (a viewport command, applied after the
/// current frame) and calls this on a worker thread. With `restore_focus`
/// the app that was frontmost before the panel opened is re-activated
/// first — that has to happen *after* the hide has been processed, or
/// Pluck is still the active app when the keystroke fires and the paste
/// goes nowhere.
pub fn paste_text(text: String, restore_focus: bool) {
    if store::isolated() {
        say!("isolated; not writing the system clipboard");
        return;
    }
    let text = store::tidy(text);
    let synth = should_synthesize();
    hand_back_focus(restore_focus);

    match with_clipboard(|ctx| ctx.set_text(text)) {
        Ok(Ok(())) => {}
        Ok(Err(e)) => {
            say!("clipboard set_text failed: {e:?}");
            return;
        }
        Err(e) => {
            say!("clipboard ctx init failed: {e}");
            return;
        }
    }

    if !synth {
        say!("item on the clipboard; paste with Cmd/Ctrl+v");
        return;
    }
    thread::sleep(Duration::from_millis(20));

    if let Err(e) = synthesize_paste() {
        say!(
            "paste synth failed ({e}); text is on the clipboard, \
             use Cmd/Ctrl+v manually. On macOS enable {} under System \
             Settings → Privacy & Security → Accessibility",
            crate::brand::APP_NAME
        );
    }
}

/// Paste a secret without leaving a trace: capture is suppressed for
/// the value, and whatever text was on the clipboard before is put back
/// (or the clipboard is cleared) once the target app has taken the paste.
/// Without the synthesized keystroke the secret waits on the clipboard
/// for the user's own ⌘v — until the clipboard changes or 30 s pass.
pub fn paste_secret(value: String, restore_focus: bool) {
    if store::isolated() {
        say!("isolated; not writing the system clipboard");
        return;
    }
    let synth = should_synthesize();
    hand_back_focus(restore_focus);

    if let Err(e) = with_clipboard(|_| ()) {
        say!("clipboard ctx init failed: {e}");
        return;
    }
    let paste = || synthesize_paste();
    let paste: Option<&dyn Fn() -> Result<(), String>> = synth.then_some(&paste);
    hold_secret(&System, &value, paste, SECRET_LINGER, SECRET_TICK);
}

/// A secret put on the clipboard for the user's own paste, with no focus
/// hand-back and no keystroke (3.35.0: Passwords' Open site, where the
/// focus is in the browser, maybe in its address bar). As `paste_secret`
/// without the keystroke: never in history, gone after `SECRET_LINGER` or
/// once something else is copied.
pub fn copy_secret(value: String) {
    if store::isolated() {
        say!("isolated; not writing the system clipboard");
        return;
    }
    match with_clipboard(|_| ()) {
        Ok(()) => hold_secret(&System, &value, None, SECRET_LINGER, SECRET_TICK),
        Err(e) => say!("clipboard ctx init failed: {e}"),
    }
}

/// Where a secret is held: the system clipboard, or a fake in tests.
pub(crate) trait Board {
    fn text(&self) -> Option<String>;
    /// Plain text (the clip that was there before, put back).
    fn put(&self, text: &str) -> Result<(), String>;
    /// A secret: the text with `SECRET_TYPES`.
    fn put_secret(&self, text: &str) -> Result<(), String>;
    fn clear(&self);
}

impl Board for ClipboardContext {
    fn text(&self) -> Option<String> {
        self.get_text().ok()
    }
    fn put(&self, text: &str) -> Result<(), String> {
        self.set_text(text.to_string())
            .map_err(|e| format!("clipboard set_text failed: {e:?}"))
    }
    fn put_secret(&self, text: &str) -> Result<(), String> {
        self.set(secret_contents(text))
            .map_err(|e| format!("clipboard write failed: {e:?}"))
    }
    fn clear(&self) {
        let _ = Clipboard::clear(self);
    }
}

/// `paste_secret`'s hold, on `board`: capture of `value` suppressed (the
/// watcher skips it, so history never has it), the value put with
/// `SECRET_TYPES` (other clipboard tools skip it too), then either
/// `paste` sent and the board restored once the target took it, or (no
/// `paste`) the value left for the user's own paste until the board
/// changes or `linger` passes (checked every `tick`). Restored means the
/// text that was there before (its capture suppressed too), or cleared.
pub(crate) fn hold_secret(
    board: &dyn Board,
    value: &str,
    paste: Option<&dyn Fn() -> Result<(), String>>,
    linger: Duration,
    tick: Duration,
) {
    let previous = board.text().filter(|t| !t.is_empty());

    store::suppress_capture_of(Fingerprint::Text(value.to_string()));
    if let Err(e) = board.put_secret(value) {
        say!("{e}");
        return;
    }
    match paste {
        Some(paste) => {
            thread::sleep(Duration::from_millis(20));
            if let Err(e) = paste() {
                say!("paste synth failed ({e}); secret is on the clipboard for 5 s");
                thread::sleep(Duration::from_millis(5000));
            } else {
                // Give the target app time to read the pasteboard.
                thread::sleep(Duration::from_millis(500));
            }
        }
        None => {
            say!(
                "secret on the clipboard; paste with Cmd/Ctrl+v (cleared after {} s)",
                linger.as_secs()
            );
            let deadline = std::time::Instant::now() + linger;
            while std::time::Instant::now() < deadline {
                thread::sleep(tick);
                if board.text().as_deref() != Some(value) {
                    // The user copied something else; nothing of ours is left.
                    return;
                }
            }
        }
    }
    match previous {
        Some(prev) => {
            // Already in history; don't let it bubble to the front again.
            store::suppress_capture_of(Fingerprint::Text(prev.clone()));
            let _ = board.put(&prev);
        }
        None => board.clear(),
    }
    say!("secret removed from the system clipboard");
}

/// Whether to send the paste keystroke: `paste_on_select` is on and, on
/// macOS, the Accessibility grant is in place. Without the grant the
/// keystroke is silently dropped by the OS, so fall back to copy + focus
/// hand-back (the panel footer tells the user to press ⌘v). Checked on
/// every paste, so granting access takes effect without a restart.
fn should_synthesize() -> bool {
    if !config::get().paste_on_select {
        return false;
    }
    if crate::platform::accessibility_trusted(false) {
        return true;
    }
    say!("accessibility not trusted; copying only (paste with Cmd+v)");
    false
}

/// Wait for the hide to land, re-activate the previous app (on the main
/// thread), and give the window server a moment to switch. Mirrors the
/// 1.x timing: 40 ms, activate, 60 ms.
/// Give focus back to the app that had it before the panel opened (with
/// `restore`), once the Enter that triggered it is released. Blocking;
/// never on the main thread.
pub fn hand_back_focus(restore: bool) {
    thread::sleep(Duration::from_millis(40));
    // The paste was triggered by Enter. If that key is still held when the
    // previous app becomes active, its key-repeat lands there as newlines.
    // Wait (bounded) for the release first.
    let deadline = std::time::Instant::now() + Duration::from_millis(600);
    while crate::platform::key_is_down(crate::platform::VK_RETURN)
        && std::time::Instant::now() < deadline
    {
        thread::sleep(Duration::from_millis(10));
    }
    if restore {
        crate::platform::on_main_thread(focus::restore_prev_app);
    }
    thread::sleep(Duration::from_millis(60));
}

fn synthesize_paste() -> Result<(), String> {
    synthesize_chord('v', in_terminal())
}

/// Send the OS copy keystroke (⌘c / Ctrl+c; Ctrl+Shift+c in a Linux
/// terminal, where Ctrl+c would interrupt) to the frontmost app. The
/// clipboard watcher then records the result like any other copy.
///
/// 3.47.0: one log line per press with what came of it (`CopyOutcome`),
/// so a press that sent nothing is told from one that sent the keystroke
/// to an app with nothing selected. The clipboard is never read here.
pub fn synthesize_copy() {
    let shift = in_terminal();
    let result = synthesize_chord('c', shift);
    // Asked only after a failure, and without the prompt: macOS shows no
    // dialog for `AXIsProcessTrustedWithOptions(prompt: false)`.
    report_copy(result, shift, || {
        crate::platform::accessibility_trusted(false)
    });
}

/// What a press of the copy key came to (3.47.0).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CopyOutcome {
    /// The keystroke went to the app in front (whether it had anything
    /// selected to copy is the app's business; the clipboard watcher
    /// records a copy as it records any).
    Sent,
    /// Not sent: no Accessibility grant (macOS).
    NotPermitted,
    /// Not sent, or not all of it: the reason.
    Failed(String),
}

impl CopyOutcome {
    /// `trusted` is asked only for a failure: a failure without the
    /// grant is that, anything else is the reason itself.
    pub fn of(result: Result<(), String>, trusted: impl FnOnce() -> bool) -> Self {
        match result {
            Ok(()) => Self::Sent,
            Err(_) if !trusted() => Self::NotPermitted,
            Err(e) => Self::Failed(e),
        }
    }

    /// The log line: the outcome and the keystroke, never what was copied.
    pub fn line(&self, shift: bool) -> String {
        let chord = copy_chord(shift);
        match self {
            Self::Sent => format!("copy key: {chord} sent to the app in front"),
            Self::NotPermitted => format!(
                "copy key: not permitted, {chord} not sent: {} has no Accessibility grant \
                 (System Settings, Privacy & Security, Accessibility)",
                crate::brand::APP_NAME
            ),
            Self::Failed(e) => format!("copy key: {chord} failed: {e}"),
        }
    }
}

/// The copy keystroke as the log names it: `Cmd+c` on macOS, `Ctrl+c`
/// elsewhere, `Ctrl+Shift+c` in a Linux terminal.
fn copy_chord(shift: bool) -> &'static str {
    match (cfg!(target_os = "macos"), shift) {
        (true, _) => "Cmd+c",
        (false, true) => "Ctrl+Shift+c",
        (false, false) => "Ctrl+c",
    }
}

/// Log a copy press's outcome, one line; returns it (tests).
fn report_copy(
    result: Result<(), String>,
    shift: bool,
    trusted: impl FnOnce() -> bool,
) -> CopyOutcome {
    let outcome = CopyOutcome::of(result, trusted);
    say!("{}", outcome.line(shift));
    outcome
}

/// The terminals whose paste is Ctrl+Shift+v (3.38.0, Linux), by
/// `WM_CLASS`: Ctrl+v there is a literal ^V, and Ctrl+c an interrupt.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub const TERMINALS: [&str; 4] = ["ply", "st", "alacritty", "kitty"];

/// Whether a window of `WM_CLASS` (instance, class) is one of `TERMINALS`:
/// the name itself or followed by `-` (`st-256color`), either part, any
/// case. Pure (tested).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn is_terminal(instance: &str, class: &str) -> bool {
    [instance, class].iter().any(|n| {
        let n = n.to_ascii_lowercase();
        TERMINALS
            .iter()
            .any(|t| n == *t || n.strip_prefix(t).is_some_and(|r| r.starts_with('-')))
    })
}

/// Whether the window the keystroke goes to is a terminal: the focused
/// one, else the one the panel came from. macOS: never (⌘v pastes
/// everywhere).
#[cfg(target_os = "linux")]
fn in_terminal() -> bool {
    let class = crate::x11::active_window()
        .and_then(crate::x11::window_class)
        .or_else(focus::prev_class);
    let yes = class.as_ref().is_some_and(|(i, c)| is_terminal(i, c));
    say!(
        "paste target: {} → {}",
        class.map_or("unknown".into(), |(i, c)| format!("{i} / {c}")),
        if yes { "Ctrl+Shift" } else { "Ctrl" }
    );
    yes
}

#[cfg(not(target_os = "linux"))]
fn in_terminal() -> bool {
    false
}

/// Press modifier(+Shift)+letter. Runs on the main thread (see
/// `platform::on_main_thread`); the caller's sleeps stay on the worker.
/// On X11 the keys the user still holds (the hotkey's Super) would join
/// the synthesized chord, so it waits for them first (at most 1 s).
fn synthesize_chord(letter: char, shift: bool) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        while crate::x11::modifiers_held() && std::time::Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
    }
    let mut result = Err("not run".to_string());
    crate::platform::on_main_thread(|| {
        result = (|| -> Result<(), Box<dyn std::error::Error>> {
            let mut enigo = Enigo::new(&Settings::default())?;

            #[cfg(target_os = "macos")]
            let mod_key = Key::Meta;
            #[cfg(not(target_os = "macos"))]
            let mod_key = Key::Control;

            enigo.key(mod_key, Direction::Press)?;
            if shift {
                enigo.key(Key::Shift, Direction::Press)?;
            }
            enigo.key(Key::Unicode(letter), Direction::Click)?;
            if shift {
                enigo.key(Key::Shift, Direction::Release)?;
            }
            enigo.key(mod_key, Direction::Release)?;
            Ok(())
        })()
        .map_err(|e| e.to_string());
    });
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminals_paste_with_ctrl_shift_v_by_wm_class() {
        for (i, c) in [
            ("st-256color", "St"),
            ("ply", "ply"),
            ("Alacritty", "Alacritty"),
            ("kitty", "kitty"),
            ("", "st"),
        ] {
            assert!(is_terminal(i, c), "{i} / {c}");
        }
        for (i, c) in [
            ("ermine", "Ermine"),
            ("steam", "Steam"),
            ("plywood", "Plywood"),
            ("", ""),
            ("Navigator", "firefox"),
        ] {
            assert!(!is_terminal(i, c), "{i} / {c}");
        }
    }

    /// 3.47.0 (plan `docs/plans/batch-1209.md`, P2): each copy press logs
    /// one line with its outcome, sent, not permitted or failed with the
    /// reason, and nothing else: the line is the whole of what is said,
    /// so no clipboard text can be in it (the path never reads the
    /// clipboard). The grant is asked only after a failure. No keystroke
    /// is sent here: the results are given.
    #[test]
    fn a_copy_press_logs_its_outcome_and_never_the_clipboard() {
        let chord = copy_chord(false);
        let lines = |o: &CopyOutcome| {
            crate::brand::said()
                .lines()
                .filter(|l| *l == o.line(false))
                .count()
        };
        // Sent: the grant is not asked.
        let sent = report_copy(Ok(()), false, || panic!("asked the grant after a send"));
        assert_eq!(sent, CopyOutcome::Sent);
        assert_eq!(
            sent.line(false),
            format!("copy key: {chord} sent to the app in front")
        );
        // Not permitted: a failure without the grant.
        let denied = report_copy(Err("NoPermission".into()), false, || false);
        assert_eq!(denied, CopyOutcome::NotPermitted);
        assert_eq!(
            denied.line(false),
            format!(
                "copy key: not permitted, {chord} not sent: {} has no Accessibility grant \
                 (System Settings, Privacy & Security, Accessibility)",
                crate::brand::APP_NAME
            )
        );
        // Failed: with the grant, the reason as given.
        let failed = report_copy(Err("failed creating event source".into()), false, || true);
        assert_eq!(
            failed,
            CopyOutcome::Failed("failed creating event source".into())
        );
        assert_eq!(
            failed.line(false),
            format!("copy key: {chord} failed: failed creating event source")
        );
        // One line each, in the log (no other test presses the copy key).
        for o in [&sent, &denied, &failed] {
            assert_eq!(lines(o), 1, "{}", o.line(false));
        }
        // The keystroke's name per platform and target.
        if cfg!(target_os = "macos") {
            assert_eq!(copy_chord(true), "Cmd+c");
            assert_eq!(chord, "Cmd+c");
        } else {
            assert_eq!(copy_chord(true), "Ctrl+Shift+c");
            assert_eq!(chord, "Ctrl+c");
        }
        for o in [&sent, &denied, &failed] {
            assert!(o.line(true).is_ascii(), "{}", o.line(true));
        }
    }

    use std::sync::Mutex;

    /// A clipboard in memory: what each write put, whether the capture
    /// would have skipped it right then (never in history), and whether it
    /// carried `SECRET_TYPES` (other clipboard tools skip it).
    #[derive(Default)]
    struct FakeBoard {
        now: Mutex<Option<String>>,
        puts: Mutex<Vec<(String, bool, bool)>>,
    }

    impl FakeBoard {
        fn write(&self, text: &str, secret: bool) -> Result<(), String> {
            self.puts.lock().unwrap().push((
                text.to_string(),
                store::capture_skips_text(text),
                secret,
            ));
            *self.now.lock().unwrap() = Some(text.to_string());
            Ok(())
        }
    }

    impl Board for FakeBoard {
        fn text(&self) -> Option<String> {
            self.now.lock().unwrap().clone()
        }
        fn put(&self, text: &str) -> Result<(), String> {
            self.write(text, false)
        }
        fn put_secret(&self, text: &str) -> Result<(), String> {
            self.write(text, true)
        }
        fn clear(&self) {
            *self.now.lock().unwrap() = None;
        }
    }

    const TICK: Duration = Duration::from_millis(5);

    /// 3.35.0: a secret goes out as its text plus the concealed, transient
    /// and no-history types, each empty, and Pluck's own capture skips a
    /// payload with any of them.
    #[test]
    fn a_secret_write_carries_the_concealed_transient_and_no_history_types() {
        let c = secret_contents("pw");
        assert!(matches!(&c[0], ClipboardContent::Text(t) if t == "pw"));
        let others: Vec<&str> = c[1..]
            .iter()
            .map(|x| match x {
                ClipboardContent::Other(t, data) => {
                    assert!(data.is_empty(), "markers carry nothing");
                    t.as_str()
                }
                _ => panic!("only markers after the text"),
            })
            .collect();
        assert_eq!(
            others,
            [
                "org.nspasteboard.ConcealedType",
                "org.nspasteboard.TransientType",
                store::NO_HISTORY_TYPE
            ]
        );
        assert!(others.iter().all(|t| store::is_sensitive_type(t, true)));
        assert!(store::is_sensitive_type(store::NO_HISTORY_TYPE, false));
    }

    /// One test: the suppression slot is process-wide.
    #[test]
    fn a_held_secret_never_reaches_history_and_leaves_after_its_linger() {
        // No keystroke: it waits `linger`, then the old text comes back.
        let b = FakeBoard::default();
        *b.now.lock().unwrap() = Some("old clip".into());
        let t = std::time::Instant::now();
        hold_secret(&b, "s3cret!", None, Duration::from_millis(80), TICK);
        assert!(
            t.elapsed() >= Duration::from_millis(80),
            "the clear timer ran"
        );
        assert_eq!(
            *b.puts.lock().unwrap(),
            [
                ("s3cret!".to_string(), true, true),
                ("old clip".to_string(), true, false)
            ],
            "the secret (concealed) and the restored clip (plain): both skipped by \
             the capture"
        );
        assert_eq!(b.text().as_deref(), Some("old clip"));

        // Nothing there before: cleared.
        let b = FakeBoard::default();
        hold_secret(&b, "s3cret!", None, Duration::from_millis(30), TICK);
        assert_eq!(b.text(), None);

        // The user copies something else meanwhile: left alone.
        let b = std::sync::Arc::new(FakeBoard::default());
        let b2 = b.clone();
        let copier = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            *b2.now.lock().unwrap() = Some("their own".into());
        });
        hold_secret(b.as_ref(), "s3cret!", None, Duration::from_secs(5), TICK);
        copier.join().unwrap();
        assert_eq!(b.text().as_deref(), Some("their own"));

        // With the keystroke: pasted, then restored at once.
        let b = FakeBoard::default();
        *b.now.lock().unwrap() = Some("old clip".into());
        let pasted = std::cell::Cell::new(false);
        let paste = || {
            pasted.set(true);
            Ok(())
        };
        hold_secret(&b, "s3cret!", Some(&paste), SECRET_LINGER, TICK);
        assert!(pasted.get());
        assert!(b.puts.lock().unwrap()[0].2, "pasted concealed too");
        assert_eq!(b.text().as_deref(), Some("old clip"));
        assert_eq!(SECRET_LINGER, Duration::from_secs(30));
    }

    /// `put_on_clipboard` suppresses the image as clipboard-rs will hand it
    /// back to the watcher: decoded, re-encoded as RGBA PNG. That only works
    /// if re-encoding what clipboard-rs wrote gives the same bytes again.
    #[test]
    fn clipboard_png_encoding_is_stable_so_suppression_matches() {
        // An RGB (no alpha) PNG with non-default compression: not what
        // clipboard-rs would produce itself.
        let img =
            image::RgbImage::from_fn(5, 3, |x, y| image::Rgb([x as u8 * 50, y as u8 * 80, 7]));
        let mut original = Vec::new();
        img.write_with_encoder(image::codecs::png::PngEncoder::new_with_quality(
            &mut original,
            image::codecs::png::CompressionType::Best,
            image::codecs::png::FilterType::Sub,
        ))
        .unwrap();

        let written = RustImageData::from_bytes(&original)
            .unwrap()
            .to_png()
            .unwrap();
        let read_back = RustImageData::from_bytes(written.get_bytes())
            .unwrap()
            .to_png()
            .unwrap();
        assert_ne!(
            written.get_bytes(),
            &original[..],
            "clipboard-rs re-encodes"
        );
        assert_eq!(
            Fingerprint::of_png(read_back.get_bytes()),
            Fingerprint::of_png(written.get_bytes()),
            "the watcher's fingerprint must equal the suppressed one"
        );
    }
}
