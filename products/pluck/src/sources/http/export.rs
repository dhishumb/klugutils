//! Export a collection… (3.26.0, plan `docs/plans/pluck-flows-export-jira.md`):
//! "now that i have an import i need export :)" (the user). HTTP's top
//! row lists the collections (from `http ls`, nothing more asked), each
//! with two rows, Postman (`.postman_collection.json`) and curl (`.sh`).
//! Enter runs `kludge http export <c> --format postman|curl --out <path>
//! --json` (Kludge 8.1.0) on a thread, the collection and the path each
//! their own argument:
//!
//! - `<path>` is a free name in `~/Downloads`: `<collection>.postman_collection.json`,
//!   then `<collection>-2…`, `-3` and so on (`free_path`).
//! - Never `--force`. Should Kludge still say the file exists (another
//!   app took the name meanwhile), the next free name is tried once.
//! - The answer reads `exported N requests (M entries) to <path>`, and
//!   `left out: A, B (set them after importing)` when secrets were left
//!   out (Kludge writes a secret as `{{NAME}}` with no value). The path is
//!   copied, as any value Pluck copies (`paste::copy_text`).
//!
//! Before Kludge 8.1.0 the row says what it needs and runs nothing.
//!
//! 3.27.0: a third format, Hurl (`<collection>.hurl`, `--format hurl`),
//! the same call, the same free names, never `--force`, the same answer
//! (`format: "hurl"`) and line. It needs Kludge 8.2.0 (`HURL`): before
//! that its row is dim and says `Hurl needs Kludge 8.2.0 (this is
//! 8.1.0)`, and Enter on it runs nothing; Postman and curl still need
//! 8.1.0. Not `kl http hurl`, which is Kludge's per-request command.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::app::Row;
use crate::command::Failure;
use crate::sources::Waker;
use crate::sources::cli::{self, Runner, log_line, verb_of};
use crate::sources::kludge::{
    Built, INFO_ID, Item, Kids, KludgeSource, Load, Payload, Target, parse,
};

/// The first Kludge with `http export` (and flows: `http entries`,
/// `send --entry`, the curl import that matches a request).
pub const EXPORT: (u32, u32, u32) = (8, 1, 0);
/// The first Kludge with `http export --format hurl` (3.27.0).
pub const HURL: (u32, u32, u32) = (8, 2, 0);
/// `http export` writes a file: a big collection is waited for this long.
const EXPORT_TIMEOUT: Duration = Duration::from_secs(60);
/// Names tried in `~/Downloads` before giving up (`-2` … `-999`).
const MOST: u32 = 999;

/// The formats: `--format`, the row's words, the file's ending (3.27.0:
/// Hurl, after Postman and curl).
pub const FORMATS: [(&str, &str, &str); 3] = [
    ("postman", "Postman", ".postman_collection.json"),
    ("curl", "curl", ".sh"),
    ("hurl", "Hurl", ".hurl"),
];

/// The Kludge `format` needs: 8.2.0 for Hurl, else `EXPORT`.
pub fn needs(format: &str) -> (u32, u32, u32) {
    if format == "hurl" { HURL } else { EXPORT }
}

/// What the Hurl row says before Kludge 8.2.0 (3.27.0): `Hurl needs
/// Kludge 8.2.0 (this is 8.1.0)`.
pub fn hurl_older(have: Option<(u32, u32, u32)>) -> String {
    let (a, b, c) = HURL;
    match have {
        Some((x, y, z)) => format!("Hurl needs Kludge {a}.{b}.{c} (this is {x}.{y}.{z})"),
        None => format!("Hurl needs Kludge {a}.{b}.{c}"),
    }
}

/// What an older Kludge's row and level say: `Export needs Kludge 8.1.0
/// (this is 8.0.0)`, as 3.25.0's debug gate words it.
pub fn older(have: Option<(u32, u32, u32)>) -> String {
    let (a, b, c) = EXPORT;
    match have {
        Some((x, y, z)) => format!("Export needs Kludge {a}.{b}.{c} (this is {x}.{y}.{z})"),
        None => format!("Export needs Kludge {a}.{b}.{c}"),
    }
}

/// `http export --json`'s answer (Kludge 8.1.0).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Exported {
    #[serde(default)]
    pub collection: String,
    #[serde(default)]
    pub format: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub requests: u64,
    #[serde(default)]
    pub folders: u64,
    #[serde(default)]
    pub entries: u64,
    #[serde(default)]
    pub vars: Vec<String>,
    #[serde(default)]
    pub secrets_omitted: Vec<String>,
}

impl Exported {
    /// `exported 2 requests (2 entries) to <path>`, then `; left out: A,
    /// B (set them after importing)` when secrets were left out.
    pub fn line(&self) -> String {
        let mut s = format!(
            "exported {} {} ({} {}) to {}",
            self.requests,
            if self.requests == 1 {
                "request"
            } else {
                "requests"
            },
            self.entries,
            if self.entries == 1 {
                "entry"
            } else {
                "entries"
            },
            self.path
        );
        if !self.secrets_omitted.is_empty() {
            s.push_str(&format!(
                "; left out: {} (set them after importing)",
                self.secrets_omitted.join(", ")
            ));
        }
        s
    }
}

pub fn exported(json: &str) -> Result<Exported, String> {
    serde_json::from_str(json).map_err(|e| format!("http export: {e}"))
}

/// A collection's name as a file name: a `/`, `\`, `:` or control
/// character is `-`; empty (or dots only) is `collection`.
pub fn file_stem(collection: &str) -> String {
    let s: String = collection
        .trim()
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':') || c.is_control() {
                '-'
            } else {
                c
            }
        })
        .collect();
    if s.trim_matches('.').is_empty() {
        "collection".into()
    } else {
        s
    }
}

/// The `n`th name for `collection` in `ending` (1: none added, then
/// `-2`, `-3` …).
pub fn nth_name(collection: &str, ending: &str, n: u32) -> String {
    let stem = file_stem(collection);
    if n <= 1 {
        format!("{stem}{ending}")
    } else {
        format!("{stem}-{n}{ending}")
    }
}

/// The first name from the `from`th on that `taken` does not hold, in
/// `dir`, and its number. None past `MOST`.
pub fn free_path(
    dir: &Path,
    collection: &str,
    ending: &str,
    from: u32,
    taken: &dyn Fn(&Path) -> bool,
) -> Option<(PathBuf, u32)> {
    (from.max(1)..=MOST)
        .map(|n| (dir.join(nth_name(collection, ending, n)), n))
        .find(|(p, _)| !taken(p))
}

/// `http export <c> --format <f> --out <path> [--profile p] --json`: never
/// `--force`.
pub fn export_args(collection: &str, format: &str, out: &Path, profile: &[String]) -> Vec<String> {
    let mut a: Vec<String> = vec![
        "http".into(),
        "export".into(),
        collection.into(),
        "--format".into(),
        format.into(),
        "--out".into(),
        out.to_string_lossy().into_owned(),
    ];
    a.extend(profile.iter().cloned());
    a.push("--json".into());
    a
}

/// Kludge said the file is there (exit 1, `… exists (--force
/// overwrites)`): another app took the name since Pluck looked.
pub fn says_exists(stderr: &str) -> bool {
    parse::strip_ansi(stderr).lines().any(|l| {
        l.trim_end().ends_with("exists (--force overwrites)") || l.trim_end().ends_with(" exists")
    })
}

/// One `http export`: Ok, Err(true) the file exists, Err(false, line)
/// any other failure. Logged as verb, exit code and time.
fn export_once(r: &dyn Runner, args: &[String]) -> Result<Exported, (bool, String)> {
    let t = Instant::now();
    let (code, res) = r.run(args, EXPORT_TIMEOUT, None);
    let ms = t.elapsed().as_millis();
    let verb = verb_of(args);
    match (&res, code) {
        (Err(Failure::Exit(err)), Some(c)) => {
            say!("kludge: {verb} exit {c} in {ms} ms: {}", log_line(err))
        }
        (Err(Failure::Spawn(e)), _) => say!("kludge: {verb} did not start ({ms} ms): {e}"),
        (_, Some(c)) => say!("kludge: {verb} exit {c} in {ms} ms"),
        (_, None) => say!("kludge: {verb} did not finish ({ms} ms)"),
    }
    match res {
        Ok(o) => exported(&o.text).map_err(|e| (false, e)),
        Err(Failure::Exit(err)) if code == Some(1) && says_exists(&err) => {
            Err((true, cli::error_text(&err)))
        }
        Err(Failure::Exit(err)) => Err((
            false,
            cli::error_text(&err)
                .lines()
                .next()
                .unwrap_or("failed")
                .to_string(),
        )),
        Err(Failure::TimedOut) => Err((
            false,
            format!(
                "kludge {verb} did not answer in {} s",
                EXPORT_TIMEOUT.as_secs()
            ),
        )),
        Err(Failure::Cancelled) => Err((false, "cancelled".into())),
        Err(Failure::Spawn(e)) => Err((false, format!("kludge: {e}"))),
    }
}

/// The export of `collection` as `format` into `dir` (`~/Downloads`): a
/// free name, and the next one once should Kludge say it exists.
pub fn export_call(
    r: &dyn Runner,
    dir: &Path,
    collection: &str,
    format: &str,
    ending: &str,
    profile: &[String],
) -> Result<Exported, String> {
    let taken = |p: &Path| p.exists();
    let Some((path, n)) = free_path(dir, collection, ending, 1, &taken) else {
        return Err(format!(
            "no free name for {collection} in {}",
            dir.display()
        ));
    };
    match export_once(r, &export_args(collection, format, &path, profile)) {
        Ok(e) => Ok(e),
        Err((true, _)) => {
            // A race: the name was taken after Pluck looked. Once more.
            let (next, _) = free_path(dir, collection, ending, n + 1, &taken)
                .ok_or_else(|| format!("no free name for {collection} in {}", dir.display()))?;
            say!("kludge: http export: the name was taken meanwhile; the next one");
            export_once(r, &export_args(collection, format, &next, profile)).map_err(|(_, e)| e)
        }
        Err((false, e)) => Err(e),
    }
}

impl KludgeSource {
    /// Whether this Kludge exports and keeps flows: Some(false) older,
    /// None not known yet.
    pub(in crate::sources) fn export_ok(&self) -> Option<bool> {
        self.version.map(|v| v >= EXPORT)
    }

    /// Why `item` (a format's row) runs nothing on this Kludge (3.27.0:
    /// Hurl before 8.2.0): its dim line. None: it exports.
    pub(in crate::sources) fn export_gate(&self, item: &Item) -> Option<String> {
        match item {
            Item::ExportAs { format, .. } if self.version.is_some_and(|v| v < needs(format)) => {
                Some(hurl_older(self.version))
            }
            _ => None,
        }
    }

    /// The Export level: a row per collection, each with its formats
    /// (3.27.0: three, Hurl dim before 8.2.0) once the collections are
    /// listed; until then they are asked for. Before 8.1.0 it stays empty
    /// (`export_rows` says why).
    pub(in crate::sources) fn export_kids(&mut self, n: usize, wake: &Waker) {
        if self.export_ok() != Some(true) {
            self.nodes[n].kids = Kids::Lazy(Load::Idle);
            return;
        }
        match self.collections() {
            Some(list) => {
                let kids = list
                    .into_iter()
                    .map(|c| {
                        let formats = FORMATS
                            .iter()
                            .map(|&(format, words, ending)| {
                                Built::leaf(
                                    words,
                                    &format!("~/Downloads/{}", nth_name(&c, ending, 1)),
                                    Item::ExportAs {
                                        collection: c.clone(),
                                        format,
                                    },
                                )
                            })
                            .collect();
                        Built::group(
                            &c,
                            "Postman, curl or Hurl",
                            Item::ExportCollection {
                                collection: c.clone(),
                            },
                            formats,
                        )
                    })
                    .collect();
                let ids = self.insert_all(kids);
                self.nodes[n].kids = Kids::Lazy(Load::Ready {
                    kids: ids,
                    at: Instant::now(),
                });
            }
            None => {
                self.nodes[n].kids = Kids::Lazy(Load::Idle);
                if let Some(h) = self.find(&Item::Http) {
                    self.ensure(h, wake);
                }
            }
        }
    }

    /// The Export level's rows when it has none of its own: what this
    /// Kludge needs, or that it is being asked.
    pub(in crate::sources) fn export_info(&self) -> Option<Row> {
        match self.export_ok() {
            Some(true) => None,
            Some(false) => Some(self.info(&older(self.version), INFO_ID)),
            None => Some(self.info("asking Kludge what it is…", INFO_ID)),
        }
    }

    /// Enter on Postman, curl or Hurl: the export on a thread. The footer
    /// line.
    pub fn export(&mut self, n: usize, wake: &Waker) -> Option<String> {
        let Item::ExportAs { collection, format } = self.nodes.get(n)?.item.clone() else {
            return None;
        };
        if self.export_ok() != Some(true) {
            return Some(older(self.version));
        }
        if let Some(why) = self.export_gate(&self.nodes[n].item) {
            return Some(why);
        }
        let Some(home) = self.home.clone() else {
            return Some("no home folder: nowhere to put it".into());
        };
        let dir = home.join("Downloads");
        let ending = FORMATS
            .iter()
            .find(|f| f.0 == format)
            .map_or(".json", |f| f.2);
        let profile = self.pflag();
        let c = collection.clone();
        self.spawn(Target::Export, wake, move |r| Payload::Exported {
            node: n,
            got: export_call(r, &dir, &c, format, ending, &profile),
        });
        Some(format!("exporting {collection} ({format})…"))
    }

    /// What the export of row `n` said: the footer and the row's hint;
    /// the path copied.
    pub(in crate::sources) fn exported(&mut self, n: usize, got: Result<Exported, String>) {
        match got {
            Ok(e) => {
                let mut line = e.line();
                match (self.copier)(&e.path) {
                    Ok(()) => line.push_str(" · path copied"),
                    Err(err) => say!("kludge: http export: the path was not copied: {err}"),
                }
                if let Some(node) = self.nodes.get_mut(n) {
                    node.hint.clone_from(&line);
                }
                self.status.push(line);
            }
            Err(e) => {
                if let Some(node) = self.nodes.get_mut(n) {
                    node.hint.clone_from(&e);
                }
                self.status.push(e);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXPORT_JSON: &str = include_str!("../testdata/kludge-8.1-spec-http-export.json");
    /// 3.27.0: Kludge 8.2.0's `--format hurl` answer, as pinned (spec).
    const HURL_JSON: &str = include_str!("../testdata/kludge-8.2-spec-http-export-hurl.json");

    #[test]
    fn hurl_answers_in_the_same_shape_and_reads_as_the_same_line() {
        let e = exported(HURL_JSON).unwrap();
        assert_eq!(e.format, "hurl");
        assert_eq!(
            e.line(),
            "exported 2 requests (2 entries) to /Users/me/Downloads/flows.hurl; \
             left out: API_KEY, OKTA_TOKEN (set them after importing)"
        );
        assert_eq!(FORMATS[2], ("hurl", "Hurl", ".hurl"));
        assert_eq!(nth_name("flows", ".hurl", 1), "flows.hurl");
        assert_eq!(nth_name("flows", ".hurl", 3), "flows-3.hurl");
        assert_eq!(
            export_args("My API", "hurl", Path::new("/d/My API.hurl"), &[]),
            [
                "http",
                "export",
                "My API",
                "--format",
                "hurl",
                "--out",
                "/d/My API.hurl",
                "--json"
            ]
        );
        // Hurl needs 8.2.0; Postman and curl still 8.1.0.
        assert_eq!(needs("hurl"), (8, 2, 0));
        assert_eq!((needs("postman"), needs("curl")), ((8, 1, 0), (8, 1, 0)));
        assert_eq!(
            hurl_older(Some((8, 1, 0))),
            "Hurl needs Kludge 8.2.0 (this is 8.1.0)"
        );
    }

    #[test]
    fn the_answer_reads_as_one_line_with_what_was_left_out() {
        let e = exported(EXPORT_JSON).unwrap();
        assert_eq!(
            e.line(),
            "exported 2 requests (2 entries) to /Users/me/Downloads/flows.postman_collection.json; \
             left out: API_KEY, OKTA_TOKEN (set them after importing)"
        );
        let one = Exported {
            requests: 1,
            entries: 0,
            path: "/x/a.sh".into(),
            ..Exported::default()
        };
        assert_eq!(one.line(), "exported 1 request (0 entries) to /x/a.sh");
    }

    #[test]
    fn a_free_name_counts_up_from_the_plain_one() {
        let dir = Path::new("/d");
        let taken = |names: &'static [&'static str]| {
            move |p: &Path| names.iter().any(|n| p == Path::new("/d").join(n))
        };
        let none = taken(&[]);
        assert_eq!(
            free_path(dir, "flows", ".postman_collection.json", 1, &none),
            Some((PathBuf::from("/d/flows.postman_collection.json"), 1))
        );
        let two = taken(&["flows.sh", "flows-2.sh"]);
        assert_eq!(
            free_path(dir, "flows", ".sh", 1, &two),
            Some((PathBuf::from("/d/flows-3.sh"), 3))
        );
        // From a number on (the race's retry).
        assert_eq!(
            free_path(dir, "flows", ".sh", 4, &none),
            Some((PathBuf::from("/d/flows-4.sh"), 4))
        );
        assert_eq!(free_path(dir, "flows", ".sh", 1, &|_| true), None);
        assert_eq!(file_stem("a/b: c"), "a-b- c");
        assert_eq!(file_stem(".."), "collection");
        assert_eq!(
            export_args("My API", "curl", Path::new("/d/My API.sh"), &[]),
            [
                "http",
                "export",
                "My API",
                "--format",
                "curl",
                "--out",
                "/d/My API.sh",
                "--json"
            ]
        );
        assert!(says_exists(
            "kludge: http export: /d/flows.sh exists (--force overwrites)\n"
        ));
        assert!(!says_exists("kludge: http export: no collection `x`\n"));
    }
}
