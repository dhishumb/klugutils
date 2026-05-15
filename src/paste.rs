use std::time::Duration;

use clipboard_rs::{Clipboard, ClipboardContext};
use enigo::{Direction, Enigo, Key, Keyboard, Settings};

use crate::focus;

pub async fn paste_text(text: String) {
    // Give the popup hide a moment to be processed by the window server.
    tokio::time::sleep(Duration::from_millis(40)).await;

    // Re-activate whichever app had focus before the popup opened. Without
    // this, an unbundled binary launched from a terminal can have macOS
    // bounce focus back to the launching terminal instead of the user's real
    // target app.
    focus::restore_prev_app();
    tokio::time::sleep(Duration::from_millis(60)).await;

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

    tokio::time::sleep(Duration::from_millis(20)).await;

    if let Err(e) = synthesize_paste() {
        eprintln!(
            "hoarder: paste synth failed ({e}); text is on the clipboard, \
             use Cmd/Ctrl+V manually"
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
