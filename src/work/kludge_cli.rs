//! Kludge's store, read through kludge's own CLI. Kludge 7.x encrypts
//! `kludge.db` under its own Keychain key, which issei must never hold
//! or read, so everything issei wants from it (the indexed roots, the
//! related code for a brief, the `[[agents]]` of its config) is asked
//! of the `kludge` binary: `kg roots --json`, `kg search - … --json`
//! (the query on stdin, never argv) and `config export config`. Each
//! reads the store directly (no server needed) and, run headless as
//! issei runs it, never prompts the Keychain: a build kludge's Keychain
//! does not allow yet exits 1 with one line, which issei shows.
//!
//! The one place that spawns kludge. A kludge older than 7 left a
//! plaintext `kludge.db`, which [`Source::File`] still reads in place;
//! an encrypted file with no `kludge` on `PATH` is [`Source::Encrypted`]
//! and is said so, never opened.

use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use anyhow::Context;

use super::knowledge::Chunk;
use crate::config::WorkConfig;

/// The default *work: kludge command*.
pub const DEFAULT: &str = "kludge";
/// The bound on one call: kludge's own headless Keychain bound is 5 s,
/// its bundled embedder's first load up to 2 s.
pub const TIMEOUT: Duration = Duration::from_secs(10);

/// Where kludge's store is read from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// kludge's CLI (the binary found on `PATH`) and the store it reads.
    Cli {
        command: Vec<String>,
        binary: PathBuf,
        store: PathBuf,
    },
    /// A plaintext `kludge.db` (kludge < 7), read in place.
    File(PathBuf),
    /// An encrypted `kludge.db` and no `kludge` to ask.
    Encrypted(PathBuf),
    /// No store and no kludge.
    None,
}

impl Source {
    /// What the settings say: the CLI when its binary is there, else the
    /// file by its form.
    pub fn from(cfg: &WorkConfig) -> Self {
        // `ISSEI_KLUDGE_COMMAND` (tests: the fake, or a name that is not
        // there so no test reaches the user's kludge) beats the setting.
        let command = match std::env::var("ISSEI_KLUDGE_COMMAND") {
            Ok(v) if !v.trim().is_empty() => crate::model::shell_split(&v),
            _ if cfg.kludge_command.is_empty() => vec![DEFAULT.to_string()],
            _ => cfg.kludge_command.clone(),
        };
        Self::resolve(cfg, command)
    }

    /// [`from`](Self::from) with the command decided.
    pub fn resolve(cfg: &WorkConfig, command: Vec<String>) -> Self {
        let store = super::knowledge::kludge_db_path(&cfg.kludge_db);
        if let Ok(binary) = which::which(&command[0]) {
            return Source::Cli {
                command,
                binary,
                store,
            };
        }
        if !store.is_file() {
            return Source::None;
        }
        match is_plaintext(&store) {
            Ok(true) => Source::File(store),
            _ => Source::Encrypted(store),
        }
    }

    /// The store's path, when there is one.
    pub fn store(&self) -> Option<&Path> {
        match self {
            Source::Cli { store, .. } | Source::File(store) | Source::Encrypted(store) => {
                Some(store)
            }
            Source::None => None,
        }
    }

    /// One phrase for a message: `kludge (/opt/homebrew/bin/kludge)`,
    /// `kludge's plaintext store (…)`, …
    pub fn describe(&self) -> String {
        match self {
            Source::Cli { binary, .. } => format!("kludge ({})", binary.display()),
            Source::File(p) => format!("kludge's plaintext store ({}; kludge < 7)", p.display()),
            Source::Encrypted(p) => format!(
                "kludge's store at {} is encrypted (kludge 7.x); read through kludge, which is not on PATH",
                p.display()
            ),
            Source::None => "no kludge".into(),
        }
    }
}

/// Whether `path` is a plain SQLite file (an encrypted one has no
/// readable header).
pub fn is_plaintext(path: &Path) -> anyhow::Result<bool> {
    let mut f = std::fs::File::open(path)?;
    let mut head = [0u8; 16];
    let n = f.read(&mut head)?;
    Ok(n >= 16 && &head[..16] == b"SQLite format 3\0")
}

/// Run `command args…` with `stdin` (when given) on its stdin, bounded
/// by [`TIMEOUT`]; stdout on success, kludge's first stderr line as the
/// error otherwise. Never a terminal on stdin: kludge then reads
/// headless and never prompts.
pub fn run(command: &[String], args: &[&str], stdin: Option<&str>) -> anyhow::Result<String> {
    let (program, head) = command.split_first().context("empty kludge command")?;
    let mut child = Command::new(program)
        .args(head)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_remove("KLUDGE_CONFIG_PATH")
        .spawn()
        .with_context(|| format!("run {program}"))?;
    // The query goes on stdin and the pipe closes: a terminal there
    // makes kludge exit 2.
    if let Some(mut si) = child.stdin.take() {
        if let Some(text) = stdin {
            let _ = si.write_all(text.as_bytes());
        }
        drop(si);
    }
    let out = child.stdout.take().map(|mut o| {
        std::thread::spawn(move || {
            let mut s = String::new();
            let _ = o.read_to_string(&mut s);
            s
        })
    });
    let err = child.stderr.take().map(|mut e| {
        std::thread::spawn(move || {
            let mut s = String::new();
            let _ = e.read_to_string(&mut s);
            s
        })
    });
    let started = Instant::now();
    let status = loop {
        if let Some(st) = child.try_wait()? {
            break st;
        }
        if started.elapsed() > TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!(
                "{program} {} did not answer within {} s",
                args.join(" "),
                TIMEOUT.as_secs()
            );
        }
        std::thread::sleep(Duration::from_millis(15));
    };
    let stdout = out.and_then(|t| t.join().ok()).unwrap_or_default();
    let stderr = err.and_then(|t| t.join().ok()).unwrap_or_default();
    if !status.success() {
        let line = stderr
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("no message");
        anyhow::bail!("{line}");
    }
    Ok(stdout)
}

#[derive(serde::Deserialize)]
struct Root {
    root: PathBuf,
    #[serde(default)]
    indexed: bool,
}

/// `kg roots --json`: the roots kludge has indexed (the unindexed ones
/// it merely knows are left out).
pub fn roots(command: &[String]) -> anyhow::Result<Vec<PathBuf>> {
    let text = run(command, &["kg", "roots", "--json"], None)?;
    let roots: Vec<Root> = serde_json::from_str(text.trim()).context("kg roots --json")?;
    Ok(roots
        .into_iter()
        .filter(|r| r.indexed)
        .map(|r| r.root)
        .collect())
}

#[derive(serde::Deserialize)]
struct Hit {
    #[serde(default)]
    path: String,
    #[serde(default)]
    start: u32,
    #[serde(default)]
    end: u32,
    #[serde(default)]
    snippet: String,
    #[serde(default)]
    score: f32,
}

/// `kg search - --repo <root> --k <k> --json`, the query on stdin: the
/// best `k` windows of `root` for it (kludge's hybrid search; text
/// matches alone when its embedder is not there).
pub fn search(
    command: &[String],
    root: &Path,
    query: &str,
    k: usize,
) -> anyhow::Result<Vec<Chunk>> {
    let root_s = root.display().to_string();
    let k_s = k.max(1).to_string();
    let text = run(
        command,
        &[
            "kg", "search", "-", "--repo", &root_s, "--k", &k_s, "--json",
        ],
        Some(query),
    )?;
    let hits: Vec<Hit> = serde_json::from_str(text.trim()).context("kg search --json")?;
    Ok(hits
        .into_iter()
        .map(|h| Chunk {
            path: h.path,
            start_line: h.start,
            end_line: h.end,
            content: h.snippet,
            score: h.score,
        })
        .collect())
}

/// `config export config`: kludge's config as TOML. It can hold secrets
/// (an API key, agent env values): the caller parses the fields it
/// needs and never stores or logs the text.
pub fn config_text(command: &[String]) -> anyhow::Result<String> {
    run(command, &["config", "export", "config"], None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_source_follows_the_command_then_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().join("plain.db");
        drop(rusqlite::Connection::open(&plain).unwrap());
        // An empty SQLite file has no header yet: write one row's worth.
        let c = rusqlite::Connection::open(&plain).unwrap();
        c.execute_batch("CREATE TABLE t (x); INSERT INTO t VALUES (1);")
            .unwrap();
        drop(c);
        let enc = dir.path().join("enc.db");
        std::fs::write(&enc, [0xe5u8; 64]).unwrap();
        let none = dir.path().join("none.db");
        let cfg = |db: &Path| WorkConfig {
            kludge_db: db.display().to_string(),
            ..WorkConfig::default()
        };
        let from = |cmd: &str, db: &Path| Source::resolve(&cfg(db), vec![cmd.to_string()]);
        assert!(is_plaintext(&plain).unwrap());
        assert!(!is_plaintext(&enc).unwrap());
        assert_eq!(
            from("issei-no-such-kludge", &plain),
            Source::File(plain.clone())
        );
        assert_eq!(
            from("issei-no-such-kludge", &enc),
            Source::Encrypted(enc.clone())
        );
        assert_eq!(from("issei-no-such-kludge", &none), Source::None);
        // A binary that exists wins whatever the file is.
        let s = from("sh", &enc);
        assert!(
            matches!(s, Source::Cli { ref store, .. } if store == &enc),
            "{s:?}"
        );
        assert!(
            Source::Encrypted(enc.clone())
                .describe()
                .contains("encrypted (kludge 7.x)")
        );
        // A failing command is its first stderr line; a slow one is cut.
        let err = run(
            &["sh".into(), "-c".into(), "echo nope >&2; exit 1".into()],
            &[],
            None,
        )
        .unwrap_err()
        .to_string();
        assert_eq!(err, "nope");
        let out = run(&["cat".into()], &[], Some("the query")).unwrap();
        assert_eq!(out, "the query");
    }
}
