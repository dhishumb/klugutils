// Per-pyre-session chat history.
//
// Each turn lands as one JSON line in `~/.pyre/ai_history/<session>.jsonl`.
// On REPL startup we load the file (if it exists) so a fresh `⌘i` pane
// resumes the conversation the user had last time. Append-only — we
// never rewrite the file, so a crash mid-write loses at most the
// in-flight turn, not the whole history.
//
// Scope is intentionally pyre-session (not per-pane): the user said
// "one window per session is ok but it should persist history per
// session", and the toggle on `⌘i` is already one-AI-pane-per-window.
// Opening / closing the sidecar resumes the same thread.

use anyhow::{Context, Result};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::Message;

/// Strip out characters that would break a filename or escape the
/// `ai_history/` directory. Sessions are user-named — they can contain
/// `/`, `..`, `\`, spaces — and our path is `dir.join(name + ".jsonl")`,
/// so the join itself enforces the parent dir, but a `name = "../foo"`
/// would still escape. Keep things ASCII-alnum + a handful of safe
/// punctuation; everything else collapses to `_`.
fn sanitise(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
            out.push(c);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        out.push_str("default");
    }
    out
}

/// Resolve the history file for a given pyre session name. `$HOME`
/// fallback to `/tmp` so we never panic, but anything sensible should
/// have `$HOME` set.
pub fn path_for(session: &str) -> PathBuf {
    let home = std::env::var_os("HOME").unwrap_or_else(|| "/tmp".into());
    PathBuf::from(home)
        .join(".pyre/ai_history")
        .join(format!("{}.jsonl", sanitise(session)))
}

/// Load existing history. Missing file → empty Vec; malformed lines
/// are dropped with a warn-level log rather than failing the whole
/// load (a truncated final line after a crash shouldn't brick the
/// next session).
pub fn load(path: &Path) -> Vec<Message> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (idx, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<Message>(line) {
            Ok(m) => out.push(m),
            Err(e) => {
                tracing::warn!(line = idx, error = %e, "skip malformed history line");
            }
        }
    }
    out
}

/// Append one turn. Best-effort — we log on failure but don't propagate
/// the error to the REPL, because a non-writable home directory
/// shouldn't kill the chat. Creates the parent directory lazily.
pub fn append(path: &Path, msg: &Message) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("open {} for append", path.display()))?;
    let line = serde_json::to_string(msg).context("serialise message")?;
    f.write_all(line.as_bytes())?;
    f.write_all(b"\n")?;
    Ok(())
}

/// Drop the history file. Used by `:reset` to truly forget — without
/// this, restart would resurrect the cleared conversation.
pub fn clear(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e).with_context(|| format!("remove {}", path.display())),
    }
}

/// `Persist` carries the resolved path + a "should we write?" flag.
/// Disabling persistence (no `PYRE_AI_SESSION` set, or
/// `--no-history` flag) keeps the REPL fully in-memory.
#[derive(Debug, Clone)]
pub struct Persist {
    pub path: PathBuf,
    pub enabled: bool,
}

impl Persist {
    pub fn enabled(session: &str) -> Self {
        Self {
            path: path_for(session),
            enabled: true,
        }
    }
    pub fn disabled() -> Self {
        Self {
            path: PathBuf::new(),
            enabled: false,
        }
    }
    pub fn append(&self, msg: &Message) {
        if !self.enabled {
            return;
        }
        if let Err(e) = append(&self.path, msg) {
            tracing::warn!(error = %e, "append ai history");
        }
    }
    pub fn clear(&self) {
        if !self.enabled {
            return;
        }
        if let Err(e) = clear(&self.path) {
            tracing::warn!(error = %e, "clear ai history");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitise_drops_unsafe_chars() {
        assert_eq!(sanitise("default"), "default");
        // `.` is a legal filename char so it survives; the path
        // separator that would actually escape becomes `_`.
        assert_eq!(sanitise("../foo"), ".._foo");
        assert_eq!(sanitise("name with spaces"), "name_with_spaces");
        assert_eq!(sanitise(""), "default");
        assert_eq!(sanitise("session-1.2"), "session-1.2");
    }

    #[test]
    fn round_trip_appends_and_loads() {
        let dir = tempdir();
        let path = dir.join("history.jsonl");
        append(&path, &Message::user("hi")).unwrap();
        append(&path, &Message::assistant("hello")).unwrap();
        let loaded = load(&path);
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].role, "user");
        assert_eq!(loaded[0].content, "hi");
        assert_eq!(loaded[1].role, "assistant");
        assert_eq!(loaded[1].content, "hello");
    }

    fn tempdir() -> PathBuf {
        let p = std::env::temp_dir().join(format!("pyre-ai-test-{}", std::process::id()));
        std::fs::create_dir_all(&p).unwrap();
        p
    }
}
