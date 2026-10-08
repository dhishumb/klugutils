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

fn synthesize_paste() -> Result<(), Box<dyn std::error::Error>> {
    let mut enigo = Enigo::new(&Settings::default())?;

    #[cfg(target_os = "macos")]
    let mod_key = Key::Meta;
    #[cfg(not(target_os = "macos"))]
    let mod_key = Key::Control;

    enigo.key(mod_key, Direction::Press)?;
    enigo.key(Key::Unicode('v'), Direction::Click)?;
    enigo.key(mod_key, Direction::Release)?;
    Ok(())
}
