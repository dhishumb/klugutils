//! Put text on the clipboard and synthesize the paste chord into whatever
//! app had focus before the popup opened. Blocking; run it on a thread.

use std::thread;
use std::time::Duration;

use clipboard_rs::{Clipboard, ClipboardContext};
use enigo::{Direction, Enigo, Key, Keyboard, Settings};

/// The caller hides the popup and hands focus back to the previous app
/// (both on the UI thread), then calls this on a worker thread. The sleep
/// gives the window server time to process both before the keystroke
/// lands.
pub fn paste_text(text: String) {
    thread::sleep(Duration::from_millis(100));

    match ClipboardContext::new() {
        Ok(ctx) => {
            if let Err(e) = ctx.set_text(text) {
                eprintln!("hoarder: clipboard set_text failed: {e:?}");
                return;
            }
        }
        Err(e) => {
            eprintln!("hoarder: clipboard ctx init failed: {e:?}");
            return;
        }
    }

    thread::sleep(Duration::from_millis(20));

    if let Err(e) = synthesize_paste() {
        eprintln!(
            "hoarder: paste synth failed ({e}); text is on the clipboard, \
             use Cmd/Ctrl+v manually"
        );
    }
}

/// Paste a secret without leaving a trace: capture is suppressed for
/// the value, and whatever text was on the clipboard before is put back
/// (or the clipboard is cleared) once the target app has taken the paste.
pub fn paste_secret(value: String) {
    thread::sleep(Duration::from_millis(100));

    let ctx = match ClipboardContext::new() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("hoarder: clipboard ctx init failed: {e:?}");
            return;
        }
    };
    let previous = ctx.get_text().ok().filter(|t| !t.is_empty());

    crate::clipboard::suppress_capture_of(&value);
    if let Err(e) = ctx.set_text(value) {
        eprintln!("hoarder: clipboard set_text failed: {e:?}");
        return;
    }
    thread::sleep(Duration::from_millis(20));
    if let Err(e) = synthesize_paste() {
        eprintln!("hoarder: paste synth failed ({e}); secret is on the clipboard for 5 s");
        thread::sleep(Duration::from_millis(5000));
    } else {
        // Give the target app time to read the pasteboard.
        thread::sleep(Duration::from_millis(500));
    }
    match previous {
        Some(prev) => {
            // Already in history; don't let it bubble to the front again.
            crate::clipboard::suppress_capture_of(&prev);
            let _ = ctx.set_text(prev);
        }
        None => {
            let _ = ctx.clear();
        }
    }
    eprintln!("hoarder: secret removed from the system clipboard");
}

fn synthesize_paste() -> Result<(), String> {
    synthesize_chord('v')
}

/// Send the OS copy keystroke (⌘c / Ctrl+c) to the frontmost app. The
/// clipboard watcher then records the result like any other copy.
pub fn synthesize_copy() {
    if let Err(e) = synthesize_chord('c') {
        eprintln!("hoarder: copy synth failed ({e}); check Accessibility permission");
    }
}

/// Press modifier+letter. Runs on the main thread (see
/// `platform::on_main_thread`); the caller's sleeps stay on the worker.
fn synthesize_chord(letter: char) -> Result<(), String> {
    let mut result = Err("not run".to_string());
    crate::platform::on_main_thread(|| {
        result = (|| -> Result<(), Box<dyn std::error::Error>> {
            let mut enigo = Enigo::new(&Settings::default())?;

            #[cfg(target_os = "macos")]
            let mod_key = Key::Meta;
            #[cfg(not(target_os = "macos"))]
            let mod_key = Key::Control;

            enigo.key(mod_key, Direction::Press)?;
            enigo.key(Key::Unicode(letter), Direction::Click)?;
            enigo.key(mod_key, Direction::Release)?;
            Ok(())
        })()
        .map_err(|e| e.to_string());
    });
    result
}
