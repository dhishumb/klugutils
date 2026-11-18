//! The Import curl form (3.11.0, plan `docs/plans/pluck-kludge.md`; under
//! HTTP since 3.18.0):
//! "the whole experience is a little goofy and tough to interpret". The
//! curl command (the newest one on the clipboard to start with), a
//! preview of what Kludge would make of it (`http import --curl -
//! --dry-run --json`, debounced, on a thread), then the collection, the
//! folder and the request's name, and `Ctrl+Enter` imports it there
//! (`--collection --folder --name --json`). The command goes on stdin,
//! never on the command line or in the log.
//!
//! What this Kludge's `http import` takes is asked once (`--help`;
//! 6.4.0 lists the flags): an older one (6.3.1) only imports into the
//! `curl` collection, under a name of its own, so the form then offers
//! only that. Either way the
//! panel then opens at the new request (`KludgeSource::jump_to`).
//!
//! 3.26.0 (Kludge 8.1.0, plan `docs/plans/pluck-flows-export-jira.md`):
//! "uploading a curl to this collection would just create entries for
//! flowname and not add anymore endpoints to collections" (the user). The
//! preview names the collection (`http import --curl - --collection <c>
//! --dry-run --json`, never `--entry`: it must not be passed blindly).
//! When Kludge says `kind: "entry"`, the curl matches a request of the
//! collection: the form asks for the flow's name instead of a folder and
//! a request name, filled with Kludge's (`entry`: the first value it
//! captured; empty when it captured none), and shows what matched, the
//! vars, the headers the flow keeps and those it drops. `Ctrl+Enter`
//! adds the flow (`--collection <c> --entry <name> --json`) and says
//! `added flow <name> to <request>`; a name taken in the collection
//! (exit 1, ``entry `x` exists in c``) offers `Ctrl+Enter` again to
//! replace it (`--replace`), or another name. `kind: "request"` imports
//! as before. Before 8.1.0 the form is as before.
//!
//! 3.28.0 (Kludge 8.3.1, plan `docs/plans/pluck-browser-jump-prs.md`):
//! "when importing from a curl from bruno it copies over the
//! authorization. that needs to not be part of our import since it comes
//! form our presets" (the user). Kludge 8.3.1 never imports a credential
//! (`Authorization`, `Proxy-Authorization`, `-u`, `--oauth2-bearer`, URL
//! userinfo): they are in the dry run's `dropped`, credentials first, and
//! `auth` is null. The preview says so (`left_out`): `Left out:
//! Authorization (your presets supply it)` when a credential is among
//! them, else `Left out: Cookie, X-Tenant`; nothing left out, no line.
//!
//! 3.31.2 (Kludge 8.5.0): "flow imports did not work at all … they just
//! created simple imports" (the user: the saved URL starts with
//! `{{CFAAS_HOST}}`, which the profile resolved, and the curls came from
//! other hosts; Kludge 8.5.0 now lets a leading `{{VAR}}` take any
//! origin). When the curl still is not a flow, the dry run's `near` says
//! which request was closest and why; the preview's first line is then
//! `Not a flow: nearest <path>: <why>` (`not_a_flow`).
//!
//! 3.33.1: "the import still did not work" (the user, choosing `cfaas`).
//! Opened straight from the panel, the form never asked `kludge
//! --version`, so it took Kludge for one without flows: the dry run went
//! without `--collection` and `Ctrl+Enter` imported a request (`--name`,
//! which skips Kludge's match). Seen with the real Kludge 8.5.0 on a
//! scratch store, never with the fake (its tests asked the version
//! first). The form now asks the version when it opens and waits for it
//! as it waits for `--help`, and `Ctrl+Enter` waits for the dry run of
//! what the form now holds before it imports a request.
//!
//! The text fields live here, with the preview and Kludge's refusals;
//! which field has the keyboard is the panel's.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::sources::Waker;
use crate::sources::kludge::parse::{self, About, CurlPreview, Imported};
use crate::sources::kludge::{
    IMPORT_TIMEOUT, Item, Kids, KludgeSource, LIST_TIMEOUT, Load, NEEDS_NEWER, Payload, Target,
    call, call_in,
};

/// The preview runs this long after the last change to the command.
pub const PREVIEW_DEBOUNCE: Duration = Duration::from_millis(400);
/// Suggestions listed under a field, at most.
pub const SUGGESTIONS: usize = 5;
/// What the form says when this Kludge cannot name things.
pub const OLDER: &str = "needs a newer Kludge to name the collection and request";

/// The preview's line when the curl is not a flow but nearly matched a
/// request (3.31.2, Kludge 8.5.0's `near`): `Not a flow: nearest
/// flows/cfaas/runFlow: segment 3: runFlwo is not runFlow`.
pub fn not_a_flow(near: Option<&parse::Near>) -> Option<String> {
    let n = near.filter(|n| !n.why.is_empty())?;
    Some(if n.path.is_empty() {
        format!("Not a flow: {}", n.why)
    } else {
        format!("Not a flow: nearest {}: {}", n.path, n.why)
    })
}

/// The headers Kludge 8.3.1 leaves out as credentials (the presets
/// supply them); any case.
pub const CREDENTIALS: [&str; 2] = ["Authorization", "Proxy-Authorization"];

/// The preview's line for a dry run's `dropped` (3.28.0): `Left out:
/// Authorization (your presets supply it)`, `Left out: Authorization,
/// X-Tenant (your presets supply Authorization)`, `Left out: Cookie`;
/// None when nothing was left out.
pub fn left_out(dropped: &[String]) -> Option<String> {
    if dropped.is_empty() {
        return None;
    }
    let creds: Vec<&str> = dropped
        .iter()
        .map(String::as_str)
        .filter(|d| CREDENTIALS.iter().any(|c| c.eq_ignore_ascii_case(d)))
        .collect();
    let all = dropped.join(", ");
    Some(match creds.len() {
        0 => format!("Left out: {all}"),
        _ if creds.len() == dropped.len() && creds.len() == 1 => {
            format!("Left out: {all} (your presets supply it)")
        }
        _ if creds.len() == dropped.len() => format!("Left out: {all} (your presets supply them)"),
        _ => format!("Left out: {all} (your presets supply {})", creds.join(", ")),
    })
}

/// The form's fields, top to bottom (the preview between the command
/// and the collection is read-only).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Field {
    Curl,
    Collection,
    Folder,
    Name,
    /// The flow's name (3.26.0: the curl matches a request).
    Flow,
}

impl Field {
    pub const ALL: [Field; 5] = [
        Field::Curl,
        Field::Collection,
        Field::Folder,
        Field::Name,
        Field::Flow,
    ];
    /// A request's import (and every one before Kludge 8.1.0).
    pub const REQUEST: [Field; 4] = [Field::Curl, Field::Collection, Field::Folder, Field::Name];
    /// A flow's (3.26.0).
    pub const FLOW: [Field; 3] = [Field::Curl, Field::Collection, Field::Flow];

    pub fn label(self) -> &'static str {
        match self {
            Field::Curl => "Curl command",
            Field::Collection => "Collection",
            Field::Folder => "Folder",
            Field::Name => "Request name",
            Field::Flow => "Flow name",
        }
    }

    /// The field a refusal is about.
    pub fn about(self) -> About {
        match self {
            Field::Curl => About::Curl,
            Field::Collection => About::Collection,
            Field::Folder => About::Folder,
            Field::Name => About::Name,
            Field::Flow => About::Flow,
        }
    }

    /// Single-line: Enter goes to the next field (the command takes
    /// newlines).
    pub fn single_line(self) -> bool {
        self != Field::Curl
    }

    /// Up and Down pick from its suggestions.
    pub fn suggests(self) -> bool {
        matches!(self, Field::Collection | Field::Folder)
    }
}

/// What this Kludge's `http import` takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Support {
    /// `--help` is on its way.
    Asking,
    /// `--collection`, `--folder`, `--name`, `--dry-run`, `--json`;
    /// `replace`: `--replace` too.
    Newer { replace: bool },
    /// Only `--curl -`, into `curl`.
    Older,
}

impl Support {
    pub fn newer(self) -> bool {
        matches!(self, Support::Newer { .. })
    }
}

/// The preview's state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Preview {
    /// No command typed yet.
    Empty,
    Waiting,
    Ready(Box<CurlPreview>),
    /// Kludge's message (not a curl command, a bad flag).
    Failed(String),
    /// An older Kludge: the method and URL Pluck reads itself.
    Local(String),
}

/// The form while it is open.
pub struct ImportForm {
    pub curl: String,
    pub collection: String,
    pub folder: String,
    pub name: String,
    /// The user typed the name; until then it is the preview's.
    pub name_typed: bool,
    /// The flow's name (3.26.0), and whether the user typed it.
    pub flow: String,
    pub flow_typed: bool,
    pub preview: Preview,
    /// The command (and, with Kludge 8.1.0, the collection) of the
    /// preview shown or on its way, its call's cancel flag, and the
    /// command as last seen (the debounce).
    previewed: Option<String>,
    preview_cancel: Option<Arc<AtomicBool>>,
    seen: String,
    /// Not driven yet: what it opened with is previewed at once.
    fresh: bool,
    changed: Instant,
    /// The preview call that counts (`Target::Form`).
    preview_seq: u64,
    /// Why the last import was refused, and what about.
    pub refused: Option<(About, String)>,
    /// The name was taken and Kludge takes `--replace`: the next
    /// Ctrl+Enter with the same collection, folder and name overwrites it.
    replace_for: Option<(String, String, String)>,
    /// An import is on its way (`seq`), or done.
    import_seq: Option<u64>,
    done: Option<Imported>,
}

impl ImportForm {
    fn new(curl: String, collection: String) -> ImportForm {
        ImportForm {
            seen: curl.clone(),
            curl,
            collection,
            folder: String::new(),
            name: String::new(),
            name_typed: false,
            flow: String::new(),
            flow_typed: false,
            preview: Preview::Empty,
            previewed: None,
            preview_cancel: None,
            fresh: true,
            // The first preview runs at once.
            changed: Instant::now() - PREVIEW_DEBOUNCE,
            preview_seq: 0,
            refused: None,
            replace_for: None,
            import_seq: None,
            done: None,
        }
    }

    pub fn text(&self, f: Field) -> &str {
        match f {
            Field::Curl => &self.curl,
            Field::Collection => &self.collection,
            Field::Folder => &self.folder,
            Field::Name => &self.name,
            Field::Flow => &self.flow,
        }
    }

    pub fn text_mut(&mut self, f: Field) -> &mut String {
        match f {
            Field::Curl => &mut self.curl,
            Field::Collection => &mut self.collection,
            Field::Folder => &mut self.folder,
            Field::Name => &mut self.name,
            Field::Flow => &mut self.flow,
        }
    }

    /// The preview says the curl matches a request of the collection: it
    /// is a flow on it (Kludge 8.1.0).
    pub fn is_flow(&self) -> bool {
        matches!(&self.preview, Preview::Ready(p) if p.is_flow())
    }

    /// The preview shown is Kludge's answer for the command and the
    /// collection the form holds now (3.33.1): not on its way, and not
    /// one for what was there before an edit.
    pub fn preview_current(&self) -> bool {
        let c = self.collection.trim();
        let key = if c.is_empty() || collection_problem(c).is_some() {
            self.curl.trim().to_string()
        } else {
            format!("{c}\n{}", self.curl.trim())
        };
        !matches!(self.preview, Preview::Waiting) && self.previewed.as_deref() == Some(key.as_str())
    }

    /// The fields shown: a flow's, or a request's.
    pub fn fields(&self) -> Vec<Field> {
        if self.is_flow() {
            Field::FLOW.to_vec()
        } else {
            Field::REQUEST.to_vec()
        }
    }

    /// The user changed field `f`: the name is theirs once they type it
    /// (an emptied one follows the preview again); a refusal goes, and
    /// with a new target the offer to replace.
    pub fn edited(&mut self, f: Field) {
        if f == Field::Name {
            self.name_typed = !self.name.trim().is_empty();
        }
        if f == Field::Flow {
            self.flow_typed = !self.flow.trim().is_empty();
        }
        if f != Field::Curl {
            self.replace_for = None;
        }
        self.refused = None;
    }

    pub fn importing(&self) -> bool {
        self.import_seq.is_some()
    }

    /// The refusal under field `f` (`About::Form`: under the form).
    pub fn refusal(&self, about: About) -> Option<&str> {
        match &self.refused {
            Some((a, msg)) if *a == about => Some(msg),
            _ => None,
        }
    }

    /// Ctrl+Enter again would replace the request that has this name.
    pub fn offers_replace(&self) -> bool {
        self.replace_for.as_ref() == Some(&self.target())
    }

    fn target(&self) -> (String, String, String) {
        if self.is_flow() {
            // A flow's name, never a folder (`/` can be in neither).
            return (
                self.collection.trim().to_string(),
                "/flow".into(),
                self.flow.trim().to_string(),
            );
        }
        (
            self.collection.trim().to_string(),
            clean_folder(&self.folder),
            self.name.trim().to_string(),
        )
    }
}

/// A folder as `--folder` takes it: `a/b`, each part trimmed, no slash at
/// the ends (Kludge 6.4.0 trims them too). Blank parts are dropped here;
/// `folder_problem` refuses them before an import.
pub fn clean_folder(f: &str) -> String {
    f.split('/')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("/")
}

/// Why Kludge would refuse this folder (6.4.0, exit 2: `--folder `a//b`:
/// an empty folder name`): a blank part between two others.
pub fn folder_problem(f: &str) -> Option<String> {
    let t = f.trim().trim_matches('/');
    t.split('/')
        .any(|p| p.trim().is_empty() && !t.trim().is_empty())
        .then(|| format!("`{}`: an empty folder name", f.trim()))
}

/// Why Kludge would refuse this collection name (6.4.0, exit 2:
/// `--collection `a/b`: a collection name has no /`).
pub fn collection_problem(c: &str) -> Option<String> {
    c.contains('/')
        .then(|| format!("`{}`: a collection name has no /", c.trim()))
}

/// Kludge matches collection and folder names ignoring case (6.4.0:
/// `--collection Shop` imports into `shop`).
pub fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// `http import --curl - --collection <c> [--folder <f>] --name <n>
/// --json [--replace]`.
pub fn import_args(collection: &str, folder: &str, name: &str, replace: bool) -> Vec<String> {
    let mut a: Vec<String> = ["http", "import", "--curl", "-", "--collection", collection]
        .iter()
        .map(|x| x.to_string())
        .collect();
    if !folder.is_empty() {
        a.extend(["--folder".to_string(), folder.to_string()]);
    }
    a.extend(["--name".to_string(), name.to_string(), "--json".to_string()]);
    if replace {
        a.push("--replace".into());
    }
    a
}

/// `http import --curl - --collection <c> --entry <name> --json
/// [--replace]` (Kludge 8.1.0): the curl becomes a flow on the request it
/// matches.
pub fn flow_args(collection: &str, name: &str, replace: bool) -> Vec<String> {
    let mut a: Vec<String> = [
        "http",
        "import",
        "--curl",
        "-",
        "--collection",
        collection,
        "--entry",
        name,
        "--json",
    ]
    .iter()
    .map(|x| x.to_string())
    .collect();
    if replace {
        a.push("--replace".into());
    }
    a
}

/// The dry run (`--json`): with Kludge 8.1.0 and a collection named,
/// `--collection <c>` (never `--entry`), so Kludge says whether the curl
/// matches one of its requests.
pub fn dry_run_args(collection: Option<&str>) -> Vec<String> {
    let mut a: Vec<String> = ["http", "import", "--curl", "-"]
        .iter()
        .map(|x| x.to_string())
        .collect();
    if let Some(c) = collection {
        a.extend(["--collection".to_string(), c.to_string()]);
    }
    a.extend(["--dry-run".to_string(), "--json".to_string()]);
    a
}

/// `options` that `typed` finds (any case): those starting with it,
/// then those holding it; never `typed` itself; at most `SUGGESTIONS`.
pub fn filter(options: &[String], typed: &str) -> Vec<String> {
    let t = typed.trim().to_lowercase();
    let mut starts = Vec::new();
    let mut holds = Vec::new();
    for o in options {
        let l = o.to_lowercase();
        if l == t {
            continue;
        }
        if l.starts_with(&t) {
            starts.push(o.clone());
        } else if l.contains(&t) {
            holds.push(o.clone());
        }
    }
    starts.extend(holds);
    starts.truncate(SUGGESTIONS);
    starts
}

impl KludgeSource {
    /// Open the form on `curl` (the clipboard's newest when None), the
    /// collection `collection` (the last one used) filled in. Asks what
    /// `http import` takes the first time, and lists HTTP for the
    /// suggestions.
    pub fn open_form(&mut self, curl: Option<String>, collection: &str, wake: &Waker) {
        self.close_form();
        let curl = curl.or_else(|| self.clip_curl.clone()).unwrap_or_default();
        self.form = Some(ImportForm::new(curl, collection.trim().to_string()));
        if self.support.is_none() {
            self.support = Some(Support::Asking);
            let args: Vec<String> = ["http", "import", "--help"]
                .iter()
                .map(|x| x.to_string())
                .collect();
            self.spawn(Target::Support, wake, move |r| {
                Payload::Support(match call(r, &args, LIST_TIMEOUT, None) {
                    Ok(o) => {
                        let help = format!("{}\n{}", o.text, o.stderr);
                        match parse::import_flags(&help) {
                            (true, replace) => Support::Newer { replace },
                            (false, _) => Support::Older,
                        }
                    }
                    // `unknown flag --help` (6.3.1), or no answer: the
                    // import every Kludge takes.
                    Err(_) => Support::Older,
                })
            });
        }
        // 3.33.1: whether a curl can be a flow is the version's to say.
        self.ask_version(wake);
        self.drive_form(wake);
    }

    pub fn form(&self) -> Option<&ImportForm> {
        self.form.as_ref()
    }

    pub fn form_mut(&mut self) -> Option<&mut ImportForm> {
        self.form.as_mut()
    }

    /// What `http import` takes (None before the form first opened).
    pub fn import_support(&self) -> Option<Support> {
        self.support
    }

    /// The form goes, and the command in it; a preview on its way is
    /// killed (an import on its way finishes, unseen).
    pub fn close_form(&mut self) {
        if let Some(f) = self.form.take()
            && let Some(c) = f.preview_cancel
        {
            c.store(true, Ordering::Relaxed);
        }
    }

    /// Each frame the form shows: take in answers, keep HTTP listed (the
    /// suggestions), and preview the command once typing pauses.
    pub fn drive_form(&mut self, wake: &Waker) {
        self.receive();
        if let Some(h) = self.find(&Item::Http) {
            self.ensure(h, wake);
        }
        let support = self.support;
        // Kludge 8.1.0: the dry run names the collection typed.
        let flows = self.export_ok() == Some(true);
        let version_wait = self.version_wait;
        let Some(f) = self.form.as_mut() else {
            return;
        };
        let c = f.collection.trim().to_string();
        let named = (flows && !c.is_empty() && collection_problem(&c).is_none()).then_some(c);
        let seen = match &named {
            Some(c) => format!("{c}\n{}", f.curl),
            None => f.curl.clone(),
        };
        if std::mem::take(&mut f.fresh) {
            f.seen = seen;
        } else if seen != f.seen {
            f.seen = seen;
            f.changed = Instant::now();
            let w = wake.clone();
            std::thread::spawn(move || {
                std::thread::sleep(PREVIEW_DEBOUNCE + Duration::from_millis(10));
                w();
            });
        }
        let cmd = f.curl.trim().to_string();
        if cmd.is_empty() {
            if let Some(c) = f.preview_cancel.take() {
                c.store(true, Ordering::Relaxed);
            }
            f.previewed = None;
            f.preview = Preview::Empty;
            return;
        }
        match support {
            None | Some(Support::Asking) => {
                f.preview = Preview::Waiting;
                return;
            }
            Some(Support::Older) => {
                f.preview = match parse::curl_command(&cmd) {
                    Some(c) => Preview::Local(parse::curl_target(c)),
                    None => Preview::Failed("the command starts with `curl`".into()),
                };
                return;
            }
            // 3.33.1: no dry run until the version says whether it may
            // name the collection.
            Some(Support::Newer { .. }) if version_wait => {
                f.preview = Preview::Waiting;
                return;
            }
            Some(Support::Newer { .. }) => {}
        }
        let key = match &named {
            Some(c) => format!("{c}\n{cmd}"),
            None => cmd.clone(),
        };
        if f.previewed.as_deref() == Some(key.as_str()) || f.changed.elapsed() < PREVIEW_DEBOUNCE {
            return;
        }
        if let Some(c) = f.preview_cancel.take() {
            c.store(true, Ordering::Relaxed);
        }
        let flag = Arc::new(AtomicBool::new(false));
        f.preview_cancel = Some(flag.clone());
        f.previewed = Some(key);
        f.preview = Preview::Waiting;
        self.form_seq += 1;
        let seq = self.form_seq;
        f.preview_seq = seq;
        let args = dry_run_args(named.as_deref());
        self.spawn(Target::Form(seq), wake, move |r| {
            let t = Instant::now();
            let (code, out) = r.run_in(&args, Some(cmd.as_bytes()), LIST_TIMEOUT, Some(&flag));
            say!(
                "kludge: http import --dry-run exit {} in {} ms",
                code.map_or("none".into(), |c| c.to_string()),
                t.elapsed().as_millis()
            );
            Payload::Preview(match out {
                Ok(o) => parse::curl_preview(&o.text),
                Err(crate::command::Failure::Exit(e)) if parse::old_import(&e) => {
                    Err(NEEDS_NEWER.into())
                }
                Err(crate::command::Failure::Exit(e)) => {
                    Err(parse::store_closed(&e).unwrap_or_else(|| parse::error_text(&e)))
                }
                Err(crate::command::Failure::Cancelled) => Err("cancelled".into()),
                Err(crate::command::Failure::TimedOut) => Err(format!(
                    "kludge http import --dry-run did not answer in {} s",
                    LIST_TIMEOUT.as_secs()
                )),
                Err(crate::command::Failure::Spawn(e)) => Err(format!("kludge: {e}")),
            })
        });
    }

    /// The collections HTTP lists (None while it loads).
    pub fn collections(&self) -> Option<Vec<String>> {
        let http = self.find(&Item::Http)?;
        if !matches!(self.nodes[http].kids, Kids::Lazy(Load::Ready { .. })) {
            return None;
        }
        Some(
            self.kids_of(http)?
                .iter()
                .filter(|&&c| matches!(self.nodes[c].item, Item::Folder { .. }))
                .map(|&c| self.nodes[c].text.clone())
                .collect(),
        )
    }

    /// Collection `collection`'s folders, as `a` and `a/b` (None while
    /// HTTP loads; empty for a new collection).
    pub fn folders(&self, collection: &str) -> Option<Vec<String>> {
        let http = self.find(&Item::Http)?;
        self.collections()?;
        let c = self.kids_of(http)?.iter().copied().find(|&c| {
            matches!(self.nodes[c].item, Item::Folder { .. })
                && same_name(&self.nodes[c].text, collection)
        });
        let mut out = Vec::new();
        if let Some(c) = c {
            self.folder_paths(c, "", &mut out);
        }
        Some(out)
    }

    fn folder_paths(&self, n: usize, above: &str, out: &mut Vec<String>) {
        for &c in self.kids_of(n).into_iter().flatten() {
            if matches!(self.nodes[c].item, Item::Folder { .. }) {
                let p = if above.is_empty() {
                    self.nodes[c].text.clone()
                } else {
                    format!("{above}/{}", self.nodes[c].text)
                };
                out.push(p.clone());
                self.folder_paths(c, &p, out);
            }
        }
    }

    /// What field `f` suggests for what is typed in it.
    pub fn suggestions(&self, f: Field) -> Vec<String> {
        let Some(form) = &self.form else {
            return Vec::new();
        };
        let options = match f {
            Field::Collection => self.collections(),
            Field::Folder => self.folders(form.collection.trim()),
            _ => None,
        };
        options.map_or_else(Vec::new, |o| filter(&o, form.text(f)))
    }

    /// The typed collection (or folder) is not there yet: the import
    /// makes it. False while HTTP loads or nothing is typed.
    pub fn is_new(&self, f: Field) -> bool {
        let Some(form) = &self.form else {
            return false;
        };
        let (typed, known) = match f {
            Field::Collection => (form.collection.trim().to_string(), self.collections()),
            Field::Folder => (
                clean_folder(&form.folder),
                self.folders(form.collection.trim()),
            ),
            _ => return false,
        };
        !typed.is_empty() && known.is_some_and(|k| !k.iter().any(|x| same_name(x, &typed)))
    }

    /// Ctrl+Enter: import what the form says. Err: the field to fix
    /// (what is missing is said under it).
    pub fn submit_form(&mut self, wake: &Waker) -> Result<(), Field> {
        self.receive();
        let support = self.support;
        // 3.26.0: Kludge 8.1.0 makes a curl that matches a request a flow.
        let flows = self.export_ok() == Some(true);
        let version_wait = self.version_wait;
        let Some(f) = self.form.as_mut() else {
            return Ok(());
        };
        if f.importing() {
            return Ok(());
        }
        let cmd = f.curl.trim().to_string();
        let missing = |f: &mut ImportForm, field: Field, msg: &str| {
            f.refused = Some((field.about(), msg.to_string()));
            Err(field)
        };
        if cmd.is_empty() {
            return missing(f, Field::Curl, "paste a curl command first");
        }
        let (args, newer) = match support {
            // 3.33.1: never a request while it is not known whether the
            // curl is a flow: the version, then the dry run of what the
            // form holds now.
            Some(Support::Newer { .. }) if version_wait => {
                return missing(
                    f,
                    Field::Curl,
                    "asking Kludge what it takes; Ctrl+Enter again",
                );
            }
            Some(Support::Newer { .. }) if flows && !f.preview_current() => {
                return missing(
                    f,
                    Field::Curl,
                    "checking whether it is a flow; Ctrl+Enter again",
                );
            }
            Some(Support::Newer { .. }) if flows && f.is_flow() => {
                if !f.flow_typed
                    && f.flow.trim().is_empty()
                    && let Preview::Ready(p) = &f.preview
                {
                    f.flow = p.entry.clone().unwrap_or_default();
                }
                let (c, _, name) = f.target();
                if c.is_empty() {
                    return missing(f, Field::Collection, "name the collection it goes in");
                }
                if name.is_empty() {
                    return missing(f, Field::Flow, "name the flow");
                }
                if name.chars().count() > 80 {
                    return missing(f, Field::Flow, "a flow's name is 80 characters at most");
                }
                // Kludge 8.1.0 takes `--replace` for a flow.
                let again = f.offers_replace();
                (flow_args(&c, &name, again), true)
            }
            Some(Support::Newer { replace }) => {
                if !f.name_typed
                    && f.name.trim().is_empty()
                    && let Preview::Ready(p) = &f.preview
                {
                    f.name = p.name.clone();
                }
                let (c, folder, name) = f.target();
                if c.is_empty() {
                    return missing(f, Field::Collection, "name the collection it goes in");
                }
                // What Kludge would refuse, said before it is asked.
                if let Some(p) = collection_problem(&c) {
                    return missing(f, Field::Collection, &p);
                }
                if let Some(p) = folder_problem(&f.folder) {
                    return missing(f, Field::Folder, &p);
                }
                if name.is_empty() {
                    return missing(f, Field::Name, "name the request");
                }
                let again = replace && f.offers_replace();
                (import_args(&c, &folder, &name, again), true)
            }
            Some(Support::Older) => (
                ["http", "import", "--curl", "-"]
                    .iter()
                    .map(|x| x.to_string())
                    .collect(),
                false,
            ),
            // Not known yet: wait for `--help` (a moment).
            None | Some(Support::Asking) => {
                return missing(
                    f,
                    Field::Curl,
                    "asking Kludge what it takes; Ctrl+Enter again",
                );
            }
        };
        f.refused = None;
        self.form_seq += 1;
        let seq = self.form_seq;
        f.import_seq = Some(seq);
        self.spawn(Target::Form(seq), wake, move |r| {
            // On stdin, never on the command line (it can hold a token).
            let out = call_in(r, &args, Some(cmd.as_bytes()), IMPORT_TIMEOUT);
            Payload::Import(out.and_then(|o| {
                if newer {
                    parse::imported(&o.text)
                } else {
                    parse::added_request(&o.stderr)
                        .ok_or_else(|| "Kludge did not say where it put the request".into())
                }
            }))
        });
        Ok(())
    }

    /// An import that went through (once): where the request is.
    pub fn take_imported(&mut self) -> Option<Imported> {
        self.receive();
        self.form.as_mut()?.done.take()
    }

    /// An answer for the form.
    pub(in crate::sources) fn form_done(&mut self, target: Target, payload: Payload) {
        match (target, payload) {
            (Target::Support, Payload::Support(s)) => {
                say!("kludge: http import takes {s:?}");
                self.support = Some(s);
            }
            (Target::Form(seq), Payload::Preview(r)) => {
                let Some(f) = self.form.as_mut().filter(|f| f.preview_seq == seq) else {
                    return;
                };
                f.preview_cancel = None;
                match r {
                    Ok(p) => {
                        if !f.name_typed {
                            f.name = p.name.clone();
                        }
                        // A flow: Kludge's name for it (none captured:
                        // empty, to be typed).
                        if p.is_flow() && !f.flow_typed {
                            f.flow = p.entry.clone().unwrap_or_default();
                        }
                        f.preview = Preview::Ready(Box::new(p));
                    }
                    // `--help` said more than the verb takes: the old way.
                    Err(e) if e == NEEDS_NEWER => {
                        self.support = Some(Support::Older);
                        f.previewed = None;
                    }
                    Err(e) => f.preview = Preview::Failed(e),
                }
            }
            (Target::Form(seq), Payload::Import(r)) => {
                let Some(f) = self.form.as_mut().filter(|f| f.import_seq == Some(seq)) else {
                    // The form closed meanwhile: HTTP lists it anyway.
                    if r.is_ok() {
                        self.reload_http();
                    }
                    return;
                };
                f.import_seq = None;
                match r {
                    Ok(imp) => {
                        say!("kludge: imported a curl command into {}", imp.collection);
                        f.replace_for = None;
                        f.done = Some(imp);
                        self.reload_http();
                    }
                    Err(e) if e == NEEDS_NEWER => {
                        self.support = Some(Support::Older);
                        f.refused = Some((
                            About::Form,
                            format!("{OLDER}; Ctrl+Enter imports into curl"),
                        ));
                    }
                    Err(e) => {
                        let about = parse::refusal_about(&e);
                        let replace =
                            matches!(self.support, Some(Support::Newer { replace: true }));
                        // A flow's name taken (Kludge 8.1.0 takes
                        // `--replace` for it): Ctrl+Enter again replaces.
                        let taken = (replace && parse::name_taken(&e))
                            || (f.is_flow() && parse::entry_taken(&e));
                        f.replace_for = taken.then(|| f.target());
                        f.refused = Some((about, e));
                    }
                }
            }
            _ => {}
        }
    }
}
