use arboard::Clipboard;
use std::thread;
use std::time::Duration;
use yoink_core::{Error, Result};

/// Copy `text` to the system clipboard. After `clear_after`, spawn a
/// detached thread that overwrites the clipboard with empty content if
/// it still contains our value.
///
/// Best-effort: macOS clipboard managers may persist history regardless.
pub fn copy_with_autoclear(text: &str, clear_after: Duration) -> Result<()> {
    let mut cb = Clipboard::new().map_err(|e| Error::Clipboard(e.to_string()))?;
    cb.set_text(text.to_string())
        .map_err(|e| Error::Clipboard(e.to_string()))?;

    let value = text.to_string();
    thread::spawn(move || {
        thread::sleep(clear_after);
        if let Ok(mut cb) = Clipboard::new() {
            if let Ok(current) = cb.get_text() {
                if current == value {
                    let _ = cb.set_text(String::new());
                }
            }
        }
    });
    Ok(())
}
