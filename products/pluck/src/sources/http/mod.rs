//! HTTP (3.18.0, plan `docs/plans/pluck-http.md`): "maybe http just needs
//! to move out of kludge and be an http tab on the main menu". Kludge's
//! HTTP verbs, their own entry on the panel's root, beside Kludge:
//!
//! ```text
//! HTTP
//!   Profile: local      the profile the HTTP verbs use (config
//!                       `http_profile`; `kludge_profile` until set)
//!   Collections         `http ls`: collections, folders, requests
//!   Token presets       `http presets`; Enter fetches one's token
//!   History             `http history --json`, newest first
//!   Providers           `http providers --json`: the runprovider bodies
//!   Flows               `http flows --json` (3.37.0, Kludge 8.9.0)
//!   Import curl         the form (`form.rs`)
//!   Import file…        `files.rs`
//!   Import from a link… `link.rs` (3.24.0): an OpenAPI or Swagger URL
//!   Export a collection… `export.rs` (3.26.0): Postman or curl; Hurl (3.27.0)
//!   Help                `kludge http --help`
//! ```
//!
//! It is the same tree as Kludge's (`kludge::KludgeSource`, built with
//! `Menu::Http`): the same CLI, the same calls on threads, logged as verb,
//! exit code and time, never their output. Present whenever `kludge` is
//! found. Kludge's own menu no longer lists HTTP.
//!
//! A send is `http send <path> -i --json` (3.18.0): the status line, the
//! headers one per line, then the body, as JSON pretty-printed and
//! coloured (`json.rs`) when the response says JSON or the body parses as
//! it, up to `PRETTY_CAP`; anything else as it came. Only what Kludge
//! returned is formatted: a header or JSON field whose name says secret
//! stays masked until `Ctrl+e` (`cli::secret_span`, per formatted line).
//! `Ctrl+c` copies the body as received, `Ctrl+j` the pretty form.
//!
//! Providers ("kludge runs adapt which is a very customized way of
//! running"): the names Kludge reads from Valkey (`[http.providers]`),
//! filtered as typed; Enter shows the body Kludge would fill (`providers
//! show --json`; 3.31.0: the form, below, and this is its `Ctrl+d`),
//! `Ctrl+Enter` sends the runprovider request with it
//! (`send … --provider <name>`). The runprovider request is the
//! collections' request whose URL ends in `runprovider`; with more than
//! one, the one picked is kept per profile (config `http_runprovider`).
//!
//! Edit and send (`edit.rs`, Kludge 7.3.0's `send --edit -`): a form over
//! the request's method, URL, headers and body; only what changed goes,
//! as a JSON patch on stdin; masked values stay masked and are never
//! sent back changed; nothing is saved to Kludge.
//!
//! 3.30.0 (plan `docs/plans/pluck-http-edit-in-place.md`): "when using
//! http once i get to the point where i see the request i am trying to
//! run, i cant edit it at run time" ... "i went to collections, opened a
//! request and pressed enter and then right before ctrl enter" (the
//! user). Enter on a request opens Edit and send itself (`ENTER_OPEN`);
//! Ctrl+Enter sends from it (nothing changed: `{}`, as saved). The
//! request as sent (`http show`: resolved, secrets masked, Ctrl+e shows
//! them) is `Ctrl+d` from the form (`AS_SENT_KEY`), and Esc goes back to
//! the form with what was typed in it. A flow and `As saved` open the
//! form the same way; Ctrl+Enter on any of them sends at once.
//! Ctrl+Shift+Enter and Shift+Enter still open the form. Before Kludge
//! 7.3.0, Enter is the request as sent, as it was.
//!
//! 3.31.0 (plan `docs/plans/pluck-provider-edit-save.md`): "kludge has
//! access to providers which i run through pluck. they work sort of
//! similarly as flows. the providers once saved are fetched from sqlite.
//! can it also get similar treatment where if i load a provider and edit
//! it. it can be saved if i choose to" (the user). Enter on a provider
//! opens Edit and send for the runprovider request, its body the
//! provider's (`providers show --json`), titled `provider-001 · body from
//! the saved entry` (or `the schema`); Ctrl+Enter sends `--provider
//! <name> --edit -` (left alone: `{}`, as Ctrl+Enter on the row). Ctrl+s
//! saves the body as the provider's entry (`http providers save <name>
//! -`, Kludge 8.4.0, `PROVIDER_SAVE`), the body on stdin; over an entry
//! that is there, the first Ctrl+s asks. Sending never saves. Ctrl+d is
//! the read view (the body Kludge would fill), `Esc` back to the form.
//!
//! Flows (3.26.0, Kludge 8.1.0, plan `docs/plans/pluck-flows-export-jira.md`):
//! "i have a collection to run workflows. the endpoints are two
//! excuteFlow/{{flowid}} and previewFlowid{{flowid}}. i need a way to
//! persist something like name of flow/ flowid, requestbody and headers.
//! ... selecting each of them would give me a list of flow names that i
//! have selected. selecting whatever would replace my FLOW_ID variable and
//! requestbody and append headers to token which comes from presets.
//! uploading a curl to this collection would just create entries for
//! flowname and not add anymore endpoints to collections." (the user).
//! Kludge keeps named entries beside a collection (vars, a body, extra
//! headers; never Authorization or Cookie); Pluck lists and sends them:
//!
//! - Entering a collection asks `http entries <collection> --json` once
//!   (per `http ls`, never per keypress). With any, each of its requests
//!   is a level (tag `flows`): Enter on it runs `http entries <path>
//!   --json`, Kludge's own rule for which apply (a var of its URL), and
//!   lists `As saved` (the request's send) then a row per flow, its vars
//!   dim (`FLOW_ID=1234`). A collection with none is as before; so is
//!   every collection before Kludge 8.1.0.
//! - A flow: Enter sends `http send <path> -i --json --entry <name>` (the
//!   run view and history as any send); Shift+Enter is Edit and send,
//!   filled from `http show <path> --entry <name> --json` and sent with
//!   `--entry <name> --edit -` (its Auth row as before); Ctrl+Backspace
//!   twice deletes it (`http entries delete <collection> <name> --json`).
//!   A masked value (`********`) stays masked: never `--reveal`.
//! - Import curl (`form.rs`) into a collection: when Kludge's dry run says
//!   the curl matches one of its requests, it becomes a flow on it.
//!
//! 3.37.0 (Kludge 8.9.0, plan `docs/plans/kludge-flows-section.md`):
//! Flows is a section of its own, like Providers: every collection's
//! flows (`http flows --json`), a flow that fills one request being that
//! request with the flow (`Item::Entry`), one that fills several a level
//! asking which (`Item::FlowTargets`, `http flows targets`). In
//! Collections only the requests a flow fills are levels; an imported
//! flow lands in Flows; `http flows delete` deletes. There is no Kludge
//! verb that saves an entry's body, so a flow has no `Ctrl+s`.
//!
//! Export a collection… (`export.rs`): "now that i have an import i need
//! export :)" (the user). `http export <c> --format postman|curl --out
//! <free name in ~/Downloads> --json`, never `--force`; the path copied.
//! 3.27.0: `--format hurl` (`<collection>.hurl`), Kludge 8.2.0; before
//! that the Hurl row is dim and says so.

pub mod edit;
pub mod export;
pub mod files;
pub mod form;
pub mod json;
pub mod jsonview;
pub mod link;
#[cfg(test)]
pub(crate) mod tests;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use serde::Deserialize;

use super::cli::{Bin, secret_span};
use super::kludge::{
    Built, CAP, DetailState, ERROR_ID, INFO_ID, Item, Kids, KludgeSource, LIST_TIMEOUT, Load, Menu,
    Op, Payload, QueryKind, RUN_ID, Target, call, lock, parse, read,
};
use super::{Span, Tone, Waker};
use crate::app::Row;

/// The root entry, the breadcrumb's first crumb.
pub const NAME: &str = "HTTP";
/// Rows of the top level (`top()`), for sizing the panel before it shows.
pub const TOP_ROWS: usize = 11;
/// Sends the History level lists.
pub const HISTORY_N: &str = "50";
/// The first Kludge whose `http send` takes `--edit -` (Edit and send).
pub const EDIT: (u32, u32, u32) = (7, 3, 0);
/// The first Kludge that opens one request in its HTTP tab (3.19.0):
/// `kludge --tab http --request <path> [--profile p]` (nothing sent or
/// saved; a path it does not find still opens the tab).
pub const OPEN_REQUEST: (u32, u32, u32) = (7, 4, 0);
/// What Open in Kludge says with an older Kludge (`kl http`: the tab).
pub const OPEN_OLDER: &str = "Kludge 7.4.0 opens the request itself";
/// The first Kludge that saves a provider's entry (3.31.0): `http
/// providers save <name> - [--json]`, the body on stdin.
pub const PROVIDER_SAVE: (u32, u32, u32) = (8, 4, 0);
/// The first Kludge with a Flows section (3.37.0): `http flows [--json]`,
/// `flows targets`, `flows delete`; a flow curl is always a flow.
pub const FLOWS_SECTION: (u32, u32, u32) = (8, 9, 0);
/// A request row's Enter (3.30.0): the form, ready to edit.
pub const ENTER_OPEN: &str = "Enter open (edit before sending)";
/// The key in Edit and send that shows the request as sent (3.30.0); Esc
/// (or the key again) comes back to the form.
pub const AS_SENT_KEY: &str = "d";
/// The key in a provider's form that saves its body (3.31.0).
pub const SAVE_KEY: &str = "s";
/// A body bigger than this is shown as it came, not formatted.
pub const PRETTY_CAP: usize = 2 * 1024 * 1024;
/// Most of a send's `--json` answer kept (Kludge cuts a body at 16 MB;
/// JSON escapes make it longer).
pub const SEND_JSON_CAP: usize = 48 * 1024 * 1024;
/// Kludge's own words when there is no runprovider request.
pub const NO_RUNPROVIDER: &str =
    "no runprovider request open or in a collection - make one first (POST {{BASE}}/runprovider)";

/// What HTTP's Help row says before `kludge http --help`: Pluck's keys.
pub const HELP: &str = "\
HTTP in Pluck (3.18.0): Kludge's HTTP verbs, the same kludge CLI.

  Collections    Enter: open the request, ready to edit (Kludge 7.3.0): auth,
                   method, URL, headers, body; Ctrl+Enter there sends it once
                   (nothing changed: as saved); nothing is saved to Kludge
                   Ctrl+d there: the request as sent (resolved, secrets
                   masked; Ctrl+e shows them); Esc: back to the form, as typed
                 Ctrl+Enter: send it at once (a collection or folder: run it)
                 Ctrl+Shift+Enter: the same form as Enter (before Kludge
                   7.3.0, Enter shows the request as sent)
                 Ctrl+c: copy as curl   Ctrl+t: copy its token   Ctrl+o: last send
                 Ctrl+Shift+e: open it in Kludge's HTTP tab (Kludge 7.4.0;
                   before, the tab), where the Ply place picker says
  A send         the status line, a header a line, the body (JSON pretty and
                 coloured; over 2 MB or not JSON: as it came)
                 Ctrl+c: copy the body as received   Ctrl+j: copy it pretty
                 Ctrl+e: show what is masked   Ctrl+k: stop it
                 opens compact (3.25.3); Ctrl+Shift+m: more room (kept for runs)
                 Ctrl+Shift+h: tuck it away, still running; Ctrl+Shift+h again,
                   from any app, brings it back as it was
  JSON           a send's body, a provider's, a history entry's (3.19.0):
                 Up Down PageUp PageDown Home End: the cursor line
                 Left: fold, or up to the parent (nothing to do: back)
                 Right: unfold, or down to the first child   Enter: fold or unfold
                 Ctrl+- fold all   Ctrl+= or Ctrl+0 unfold all
                 Ctrl+1 .. Ctrl+4: fold below that depth
                 Ctrl+f: find (Enter or Ctrl+g next, Shift+Enter or
                   Ctrl+Shift+g previous, Esc closes it); a match in a fold opens it
                 Ctrl+y: copy the value at the cursor   Ctrl+p: copy its jq path
                   (both always masked; a string copies unquoted)
                 Ctrl+Shift+e: the JSON (masked) in Kludge, read-only
  Token presets  Enter: fetch and show (hidden)   Ctrl+c: fetch and copy
  History        the last 50 sends; Enter: one, its secrets masked
  Providers      type to filter; Enter: open it, ready to edit (Kludge 7.3.0):
                   the runprovider request, its body the provider's (from the
                   saved entry, or the schema); Ctrl+Enter there sends it once
                   (nothing changed: as Kludge fills it); sending never saves
                   Ctrl+s there: save the body as the provider's entry (Kludge
                   8.4.0; over a saved entry, Ctrl+s again replaces it, Esc
                   keeps it); only the body is saved, never the method, URL,
                   headers or Auth
                   Ctrl+d there: the body Kludge would fill; Esc: back to the form
                 Ctrl+Enter: send the runprovider request with it at once
                   (--provider)
                 with more than one runprovider request, the first row picks it
  Flows          (Kludge 8.9.0) every collection's flows: name · collection ·
                   FLOWID. Enter: open the request it fills, ready to edit,
                   filled from the flow; a flow that fills several (executeFlow
                   and previewWorkflow) asks which first
                 Ctrl+Enter: send with it at once (--entry)
                 Ctrl+Backspace twice: delete it (http flows delete)
                 a body edited there is sent once, never saved to the flow
  Import curl    the form: the curl command you copied last, then where it goes
  Import file…   a Postman, Insomnia, OpenAPI, HAR or Bruno export
  Import from a link…  an OpenAPI or Swagger URL (http://localhost:8000/docs;
                 Kludge 7.7.0); a 401 or 403 offers the token presets or
                 Paste a token (hidden, sent on stdin, never saved)
  Export a collection…  (Kludge 8.1.0) a collection, then Postman
                 (.postman_collection.json), curl (.sh) or Hurl (.hurl;
                 3.27.0, Kludge 8.2.0): written to a free name in
                 ~/Downloads (flows.sh, then flows-2.sh …), never over a
                 file; the path is copied. Secrets are never written: they
                 stay {{NAME}}, and the footer says which to set
  Flows in Collections  (Kludge 8.1.0) a collection with flows (named entries:
                 vars, a body, extra headers) lists them under each request
                 they apply to (tag flows; Kludge 8.9.0: only the requests a
                 flow fills). Enter on the request: As saved, then each flow,
                 its vars dim (FLOW_ID=1234)
                 Enter: open it, ready to edit (filled from the flow)
                 Ctrl+Enter: send with it at once (--entry)
                 Ctrl+Backspace twice: delete it   As saved: no flow
                 Ctrl+Enter on the request still sends it as saved
  Import curl into a collection  (Kludge 8.1.0) a curl that matches one of its
                 requests becomes a flow on it: the form asks for its name
                 (Kludge's, the first value it captured), shows what matched,
                 the vars and headers it keeps and drops; a name taken offers
                 Ctrl+Enter again to replace it. Kludge 8.9.0: an executeFlow
                 or previewWorkflow curl is always a flow, and the panel
                 opens on it in Flows

  Profile        HTTP's own (config http_profile); http_hotkey opens HTTP
";

/// HTTP's entry: Kludge's tree with HTTP's menu.
pub type HttpSource = KludgeSource;

/// HTTP over the `kludge` CLI at `bin`.
pub fn new(bin: PathBuf) -> HttpSource {
    KludgeSource::with_menu(Arc::new(Bin(bin.clone())), bin, Menu::Http)
}

/// HTTP over `runner` (the tests' fake Kludge).
#[cfg(test)]
pub fn with_runner(runner: Arc<dyn super::cli::Runner>, bin: PathBuf) -> HttpSource {
    KludgeSource::with_menu(runner, bin, Menu::Http)
}

/// HTTP's top level.
pub(in crate::sources) fn top() -> Built {
    Built::group(
        NAME,
        "",
        Item::Top,
        vec![
            Built::lazy("Profile", "", Item::ProfileMenu),
            Built::lazy("Collections", "", Item::Http),
            Built::lazy("Token presets", "the profile's token presets", Item::Tokens),
            Built::lazy("History", "recent sends, newest first", Item::HttpHistory),
            Built::lazy(
                "Providers",
                "runprovider bodies from Valkey, sent with --provider",
                Item::Providers,
            ),
            Built::lazy(
                "Flows",
                "every collection's flows: FLOWID, body and headers for executeFlow / preview",
                Item::Flows,
            ),
            Built::leaf("Import curl", "", Item::ImportCurl),
            Built::query("Import file…", QueryKind::ImportFile),
            Built::query("Import from a link…", QueryKind::ImportLink),
            Built::lazy("Export a collection…", "", Item::Export),
            Built::help(Some("http")),
        ],
    )
}

/// `http history -n 50 --json`: a row per send, `200 GET collection/name`
/// (the URL when it was no saved request), when and how long as its hint.
pub fn history_rows(json: &str) -> Result<Vec<Built>, String> {
    #[derive(Deserialize)]
    struct Row {
        id: i64,
        #[serde(default)]
        time: String,
        #[serde(default)]
        method: String,
        #[serde(default)]
        url: String,
        #[serde(default)]
        status: u16,
        #[serde(default)]
        elapsed_ms: u64,
        #[serde(default)]
        request: Option<String>,
    }
    let rows: Vec<Row> = serde_json::from_str(json).map_err(|e| format!("http history: {e}"))?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let what = r.request.as_deref().unwrap_or(&r.url);
            let mut hint = format!("{} · {} ms", r.time, r.elapsed_ms);
            if r.request.is_some() {
                hint.push_str(&format!(" · {}", r.url));
            }
            Built::leaf(
                &format!("{} {} {what}", r.status, r.method),
                &hint,
                Item::History {
                    id: r.id.to_string(),
                },
            )
        })
        .collect())
}

/// `http providers --json`: the runprovider request row, then a row per
/// provider (a saved entry says so).
pub fn provider_rows(json: &str) -> Result<Vec<Built>, String> {
    #[derive(Deserialize)]
    struct Row {
        name: String,
        #[serde(default)]
        saved: bool,
    }
    let rows: Vec<Row> = serde_json::from_str(json).map_err(|e| format!("http providers: {e}"))?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let mut v = vec![Built::lazy(
        "Runprovider request",
        "",
        Item::RunproviderMenu,
    )];
    v.extend(rows.into_iter().map(|r| {
        Built::leaf(
            &r.name,
            "",
            Item::Provider {
                name: r.name.clone(),
                saved: r.saved,
            },
        )
    }));
    Ok(v)
}

/// Whether `url`'s last path segment is `runprovider` (any case; a
/// trailing `/`, the query and the fragment ignored), as Kludge decides.
pub fn is_runprovider(url: &str) -> bool {
    let path = url.trim().split(['?', '#']).next().unwrap_or("");
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .is_some_and(|s| s.eq_ignore_ascii_case("runprovider"))
}

/// A body (or a provider's) as the detail shows it: its pieces (cut at
/// `CAP`), what `Ctrl+c` and `Ctrl+j` copy, and whether a piece is
/// masked (the copy then skips the clipboard history).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Formatted {
    pub spans: Vec<Span>,
    pub truncated: bool,
    /// The body as Kludge gave it.
    pub raw: String,
    /// The body pretty-printed, when it is JSON.
    pub pretty: Option<String>,
    pub secret: bool,
    /// A send's status line (`HTTP 200 OK  12 ms  64 B`).
    pub status: Option<String>,
}

/// One line as pieces: the part `secret_span` finds masked, the rest as
/// `tone` says (`toned`: a formatted JSON line's pieces).
fn line_spans(pieces: &[(Tone, String)], out: &mut Vec<Span>) -> bool {
    let line: String = pieces.iter().map(|(_, t)| t.as_str()).collect();
    let secret = secret_span(&line);
    let mut at = 0;
    for (tone, t) in pieces {
        let (s, e) = (at, at + t.len());
        at = e;
        let piece = |a: usize, b: usize| Span::toned(&line[a..b], *tone);
        match &secret {
            Some(r) if r.start < e && r.end > s => {
                if r.start > s {
                    out.push(piece(s, r.start));
                }
                // The masked part goes once, where it starts.
                if r.start >= s {
                    out.push(Span::secret(&line[r.clone()]));
                }
                if r.end < e {
                    out.push(piece(r.end, e));
                }
            }
            _ => out.push(piece(s, e)),
        }
    }
    out.push(Span::plain("\n"));
    secret.is_some()
}

/// A body's pieces: pretty JSON (`json`: the response says JSON) when it
/// parses, up to `PRETTY_CAP`; else as it came, line by line.
pub fn body_spans(body: &str, json_said: bool, out: &mut Formatted) {
    out.raw = body.to_string();
    if body.is_empty() {
        out.spans.push(Span::dim("(no body)\n"));
        return;
    }
    let t = body.trim_start();
    let looks = json_said || t.starts_with('{') || t.starts_with('[');
    if looks && body.len() > PRETTY_CAP {
        out.spans.push(Span::dim(format!(
            "over {} MB: shown as it came, not formatted\n",
            PRETTY_CAP / (1024 * 1024)
        )));
    } else if looks && let Some(p) = json::pretty(body) {
        for line in &p.lines {
            out.secret |= line_spans(line, &mut out.spans);
        }
        out.pretty = Some(p.text());
        return;
    }
    for line in body.lines() {
        out.secret |= line_spans(&[(Tone::Text, line.to_string())], &mut out.spans);
    }
}

/// Most JSON strings holding JSON one view formats below its block.
pub const NESTED_MAX: usize = 20;
/// What a view formatted from a JSON string says above it.
pub const FROM_STRING: &str = "formatted from a JSON string";

/// Text another view shows, as JSON (3.21.0): "some of the json
/// formatting is missing on the cloud and other tabs that show json
/// results" (the user). An S3 object, a Valkey value, a DynamoDB item, a
/// DB value, a Kludge note, a clipboard item, a note: `body_spans`'s
/// pieces, pretty and coloured, its masks as a send's; None when it is
/// not one JSON object or array (or over `PRETTY_CAP`), and the view
/// shows it as before. A JSON string that holds JSON is formatted too,
/// with a dim line saying so: the whole value (`"{\"a\":1}"`), or a
/// string in it, below the block under its jq path (`NESTED_MAX` at
/// most, one level; a masked one never). `secret`: the whole value is
/// a secret (a revealed DB value): every piece is a secret span, shown
/// only revealed and masked in every copy the viewer makes.
pub fn json_text(text: &str, secret: bool) -> Option<Formatted> {
    let t = text.trim();
    if t.len() > PRETTY_CAP {
        return None;
    }
    let mut f = Formatted::default();
    match t.as_bytes().first()? {
        b'{' | b'[' => body_spans(t, true, &mut f),
        b'"' => {
            let inner = serde_json::from_str::<String>(t).ok()?;
            if !inner.trim_start().starts_with(['{', '[']) {
                return None;
            }
            f.spans.push(Span::dim(format!("{FROM_STRING}\n\n")));
            body_spans(inner.trim(), true, &mut f);
        }
        _ => return None,
    }
    f.pretty.as_ref()?;
    f.raw = text.to_string();
    nested(&mut f);
    if secret {
        for s in f.spans.iter_mut().filter(|s| !s.text.trim().is_empty()) {
            s.secret = true;
        }
        f.secret = true;
    }
    f.truncated = cap_spans(&mut f.spans);
    Some(f)
}

/// The strings in `f`'s block that hold a JSON object or array, each
/// formatted below it: a dim `.path: formatted from a JSON string` line,
/// then its block. A string masked on its line is skipped (its mask is
/// not JSON). One whose JSON has a secret in it (`"{\"password\":…}"`:
/// escaped, `secret_span` cannot see it on the string's line) is masked
/// on its line as a whole too.
fn nested(f: &mut Formatted) {
    let Some(doc) = jsonview::Doc::from_spans(&f.spans) else {
        return;
    };
    let (mut n, mut bytes) = (0, 0);
    let mut hide = std::collections::BTreeSet::new();
    for i in 0..doc.len() {
        if n == NESTED_MAX || bytes > PRETTY_CAP {
            break;
        }
        if doc.lines[i].kind != jsonview::Kind::Leaf {
            continue;
        }
        // Only a string's value can start with a bracket (`{}` and `[]`
        // are one line pretty: nothing to show).
        let Some(v) = doc
            .value(i)
            .filter(|v| v.trim_start().starts_with(['{', '[']))
        else {
            continue;
        };
        let mut g = Formatted::default();
        body_spans(v.trim(), true, &mut g);
        if g.pretty.as_ref().is_none_or(|p| !p.contains('\n')) {
            continue;
        }
        let path = doc.path(i).unwrap_or_default();
        f.spans
            .push(Span::dim(format!("\n{path}: {FROM_STRING}\n")));
        f.spans.extend(g.spans);
        if g.secret {
            hide.insert(i);
            f.secret = true;
        }
        n += 1;
        bytes += v.len();
    }
    // The strings to mask, by line: a piece's line is the newlines before
    // it (a block's pieces hold none).
    let mut line = 0;
    for s in f.spans.iter_mut() {
        if hide.contains(&line) && s.tone == Tone::Str {
            s.secret = true;
        }
        line += s.text.matches('\n').count();
    }
}

/// `spans` cut to `CAP` bytes of text; whether anything was cut.
fn cap_spans(spans: &mut Vec<Span>) -> bool {
    let mut total = 0;
    for (i, s) in spans.iter_mut().enumerate() {
        if total + s.text.len() > CAP {
            let mut end = CAP - total;
            while !s.text.is_char_boundary(end) {
                end -= 1;
            }
            s.text.truncate(end);
            spans.truncate(i + 1);
            return true;
        }
        total += s.text.len();
    }
    false
}

/// A send's view from `http send <path> -i --json`: the status line, the
/// headers, the body (`body_spans`), then what Kludge said on stderr
/// (`notes`: a provider's, checks, scripts), dim.
pub fn send_view(json: &str, notes: &str) -> Result<Formatted, String> {
    #[derive(Deserialize)]
    struct Sent {
        #[serde(default)]
        status: u16,
        #[serde(default)]
        status_text: String,
        #[serde(default)]
        elapsed_ms: u64,
        #[serde(default)]
        size_bytes: u64,
        #[serde(default)]
        headers: Vec<(String, String)>,
        #[serde(default)]
        body: String,
        #[serde(default)]
        truncated: bool,
    }
    let s: Sent = serde_json::from_str(json).map_err(|e| format!("http send: {e}"))?;
    let status = format!(
        "HTTP {} {}  {} ms  {} B",
        s.status, s.status_text, s.elapsed_ms, s.size_bytes
    );
    let mut f = Formatted {
        status: Some(status.clone()),
        ..Formatted::default()
    };
    f.spans.push(Span::plain(format!("{status}\n")));
    for (k, v) in &s.headers {
        f.secret |= line_spans(&[(Tone::Text, format!("{k}: {v}"))], &mut f.spans);
    }
    f.spans.push(Span::plain("\n"));
    let json_said = s.headers.iter().any(|(k, v)| {
        k.eq_ignore_ascii_case("content-type") && v.to_ascii_lowercase().contains("json")
    });
    body_spans(&s.body, json_said, &mut f);
    if s.truncated {
        f.spans
            .push(Span::dim("\nthe body was cut at Kludge's 16 MB limit\n"));
    }
    let said: Vec<&str> = notes
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && *l != status.trim())
        .collect();
    if !said.is_empty() {
        f.spans.push(Span::dim("\n"));
        for l in said {
            f.spans.push(Span::dim(format!("{l}\n")));
        }
    }
    f.truncated = cap_spans(&mut f.spans);
    Ok(f)
}

/// `http providers show <name> --json`: where the body comes from, dim,
/// then the body (`body_spans`).
pub fn provider_view(json: &str) -> Result<Formatted, String> {
    #[derive(Deserialize)]
    struct Shown {
        name: String,
        #[serde(default)]
        source: String,
        #[serde(default)]
        body: String,
    }
    let s: Shown = serde_json::from_str(json).map_err(|e| format!("http providers show: {e}"))?;
    let mut f = Formatted::default();
    f.spans.push(Span::dim(format!(
        "provider {} · body from {}\n\n",
        s.name,
        edit::source_words(&s.source)
    )));
    body_spans(&s.body, false, &mut f);
    f.truncated = cap_spans(&mut f.spans);
    Ok(f)
}

/// The copy of `f`'s body (`pretty`: its pretty form): the footer line.
pub fn copy_body(f: &Formatted, pretty: bool) -> String {
    let (text, what) = match (pretty, &f.pretty) {
        (true, Some(p)) => (p.as_str(), "the body (pretty)"),
        (true, None) => return "not JSON: nothing to pretty-print".into(),
        (false, _) => (f.raw.as_str(), "the body"),
    };
    match crate::paste::copy_text(text, !f.secret) {
        Ok(()) => format!("copied {what}"),
        Err(e) => e,
    }
}

impl KludgeSource {
    /// `Ctrl+Shift+e` on a request row or in its detail (3.19.0): Open in
    /// Kludge, in the place picker. With Kludge 7.4.0, the request itself
    /// in its HTTP tab, under HTTP's profile; before, the tab (`kl http`)
    /// and `OPEN_OLDER` to say.
    pub fn open_request(&self, id: u64) -> Option<(Op, Option<&'static str>)> {
        let n = self.node_index(id)?;
        let Item::Request { path } = &self.nodes[n].item else {
            return None;
        };
        let bin = self.bin.to_string_lossy().into_owned();
        if self.version.is_some_and(|v| v >= OPEN_REQUEST) {
            let mut argv = vec![
                bin,
                "--tab".into(),
                "http".into(),
                "--request".into(),
                path.clone(),
            ];
            argv.extend(self.pflag());
            Some((Op::Pick { argv, root: None }, None))
        } else {
            let argv = vec![bin, "http".into()];
            Some((Op::Pick { argv, root: None }, Some(OPEN_OLDER)))
        }
    }

    /// `Ctrl+Shift+e` in a JSON detail: `kludge <file>` in the place
    /// picker; `file` goes `outside::GRACE` after Kludge starts.
    pub fn open_file(&mut self, file: std::path::PathBuf) -> Op {
        let argv = vec![
            self.bin.to_string_lossy().into_owned(),
            file.to_string_lossy().into_owned(),
        ];
        self.set_scratch(Some(file));
        Op::Pick { argv, root: None }
    }

    /// `Ctrl+Shift+Enter` on a request row or in its detail: Edit and
    /// send (3.30.0: Enter does the same; this stays as an alias).
    pub fn ctrl_shift_enter(&self, id: u64) -> Option<Op> {
        let n = self.node_index(id)?;
        if matches!(self.nodes[n].item, Item::Request { .. }) {
            return Some(Op::EditSend(n));
        }
        // 3.26.0: a flow, `As saved` (as Shift+Enter there).
        self.shift_enter(id)
    }

    /// Config `http_runprovider` (the runprovider request picked, by
    /// profile).
    pub fn set_runprovider(&mut self, m: &std::collections::BTreeMap<String, String>) {
        self.runprovider = m.clone();
    }

    /// The key `http_runprovider` keeps this profile's pick under.
    pub fn profile_name(&self) -> String {
        self.effective_profile().unwrap_or("").to_string()
    }

    /// The collections' runprovider requests (`http ls` paths), None
    /// while they load.
    pub(in crate::sources) fn runprovider_candidates(&self) -> Option<Vec<String>> {
        let http = self.find(&Item::Http)?;
        if !matches!(self.nodes[http].kids, Kids::Lazy(Load::Ready { .. })) {
            return None;
        }
        let mut out = Vec::new();
        let mut stack = vec![http];
        while let Some(n) = stack.pop() {
            for &c in self.kids_of(n).into_iter().flatten().rev() {
                match &self.nodes[c].item {
                    Item::Request { path } if is_runprovider(&self.nodes[c].hint) => {
                        out.push(path.clone())
                    }
                    Item::Folder { .. } => stack.push(c),
                    _ => {}
                }
            }
        }
        out.sort();
        Some(out)
    }

    /// The runprovider request Providers sends: the one there is, or the
    /// one picked for this profile.
    pub fn runprovider_path(&self) -> Option<String> {
        let c = self.runprovider_candidates()?;
        match c.len() {
            0 => None,
            1 => c.into_iter().next(),
            _ => self
                .runprovider
                .get(&self.profile_name())
                .filter(|p| c.contains(p))
                .cloned(),
        }
    }

    /// Why Providers cannot send (no runprovider request, more than one).
    pub(in crate::sources) fn runprovider_why(&self) -> String {
        match self.runprovider_candidates() {
            None => "the collections are loading; again in a moment".into(),
            Some(c) if c.is_empty() => NO_RUNPROVIDER.into(),
            Some(c) => format!(
                "{} runprovider requests: pick one first (Providers › Runprovider request)",
                c.len()
            ),
        }
    }

    /// The Runprovider request row: its text and hint.
    pub(in crate::sources) fn runprovider_row(&self) -> (String, String) {
        let Some(c) = self.runprovider_candidates() else {
            return (
                "Runprovider request".into(),
                "loading the collections…".into(),
            );
        };
        match (c.len(), self.runprovider_path()) {
            (0, _) => (String::new(), NO_RUNPROVIDER.into()),
            (1, Some(p)) => (
                format!("Runprovider request: {p}"),
                "the one in your collections".into(),
            ),
            (n, Some(p)) => (
                format!("Runprovider request: {p}"),
                format!("{n} in your collections; Enter picks another"),
            ),
            (n, None) => (
                "Pick the runprovider request".into(),
                format!("{n} in your collections; the one picked is sent"),
            ),
        }
    }

    /// The runprovider requests as a level (once the collections are
    /// listed; until then they are asked for).
    pub(in crate::sources) fn runprovider_kids(&mut self, n: usize, wake: &Waker) {
        match self.runprovider_candidates() {
            Some(c) => {
                let kids = c
                    .iter()
                    .map(|p| Built::leaf(p, "", Item::Runprovider { path: p.clone() }))
                    .collect();
                let ids = self.insert_all(kids);
                self.nodes[n].kids = Kids::Lazy(Load::Ready {
                    kids: ids,
                    at: std::time::Instant::now(),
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

    /// `kludge --version`, asked once (what Edit and send needs).
    pub(in crate::sources) fn ask_version(&mut self, wake: &Waker) {
        if self.version_asked {
            return;
        }
        self.version_asked = true;
        self.version_wait = true;
        self.spawn(Target::Version, wake, |r| {
            let args = vec!["--version".to_string()];
            let v = call(r, &args, LIST_TIMEOUT, None)
                .ok()
                .and_then(|o| parse::version(&o.text));
            Payload::Version(v)
        });
    }

    /// What `kludge --version` said, as the tests want it.
    #[cfg(test)]
    pub fn set_version(&mut self, v: (u32, u32, u32)) {
        self.version = Some(v);
        self.version_asked = true;
    }

    /// What `kludge --version` said (the panel's tests).
    #[cfg(test)]
    pub fn version_known(&self) -> Option<(u32, u32, u32)> {
        self.version
    }

    /// Enter on a request opens Edit and send (3.30.0): HTTP's tree, and
    /// a Kludge that takes `--edit` (7.3.0). Otherwise Enter is the
    /// request as sent, as before. 3.31.0: a provider's too (otherwise
    /// its body).
    pub fn opens_editable(&self) -> bool {
        self.menu == Menu::Http && self.edit_refused().is_none()
    }

    /// Why Edit and send cannot run with this Kludge (None: it can).
    pub fn edit_refused(&self) -> Option<String> {
        let (a, b, c) = EDIT;
        match self.version {
            Some(v) if v >= EDIT => None,
            Some((x, y, z)) => Some(format!(
                "Edit and send needs Kludge {a}.{b}.{c} (this is {x}.{y}.{z})"
            )),
            None => Some(format!("Edit and send needs Kludge {a}.{b}.{c}")),
        }
    }

    /// `providers show <name> --json` into the detail of `id`.
    pub(in crate::sources) fn open_provider(&mut self, id: u64, name: String, wake: &Waker) {
        let mut args: Vec<String> = ["http", "providers", "show", &name, "--json"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        args.extend(self.pflag());
        self.details.insert(id, DetailState::Loading);
        self.spawn(Target::Detail(id), wake, move |r| {
            Payload::Formatted(
                call(r, &args, LIST_TIMEOUT, None)
                    .and_then(|o| read(&args, provider_view(&o.text))),
            )
        });
    }

    /// The formatted body the detail of `id` shows (a send's run view, a
    /// provider's body).
    pub(in crate::sources) fn formatted(&self, id: u64) -> Option<Formatted> {
        if id & ERROR_ID != 0 {
            return None;
        }
        if id & RUN_ID != 0 {
            let run = self.runs.get(&self.node_of(id)?.item)?;
            return lock(&run.out).send.clone();
        }
        match self.details.get(&id)? {
            DetailState::Formatted(f) => Some(f.clone()),
            _ => None,
        }
    }

    /// Whether the detail of `id` has a pretty form to copy (`Ctrl+j`).
    pub(in crate::sources) fn has_pretty(&self, id: u64) -> bool {
        if id & ERROR_ID != 0 {
            return false;
        }
        if id & RUN_ID != 0 {
            return self
                .node_of(id)
                .and_then(|n| self.runs.get(&n.item))
                .is_some_and(|r| {
                    lock(&r.out)
                        .send
                        .as_ref()
                        .is_some_and(|f| f.pretty.is_some())
                });
        }
        matches!(self.details.get(&id), Some(DetailState::Formatted(f)) if f.pretty.is_some())
    }
}

// ───────── 3.26.0: flows, named entries on a collection ─────────

/// An entry of `http entries --json` (Kludge 8.1.0): its name, the vars
/// it sets (`FLOW_ID=…`), the rest as Kludge keeps it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Flow {
    pub name: String,
    #[serde(default)]
    pub collection: Option<String>,
    #[serde(default)]
    pub request: Option<String>,
    #[serde(default)]
    pub vars: BTreeMap<String, String>,
    #[serde(default)]
    pub masked: bool,
}

impl Flow {
    /// `FLOW_ID=1234 REGION=us-east-1` (a masked value as Kludge gave it).
    pub fn vars_words(&self) -> String {
        self.vars
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

pub fn flows(json: &str) -> Result<Vec<Flow>, String> {
    serde_json::from_str(json).map_err(|e| format!("http entries: {e}"))
}

/// The level of request node `of` (`path`): `As saved`, then a row per
/// flow that applies to it, its vars dim beside its name.
pub fn flow_rows(of: usize, path: &str, json: &str) -> Result<Vec<Built>, String> {
    let collection = path.split('/').next().unwrap_or("").to_string();
    let mut v = vec![Built::leaf(
        "As saved",
        "send it without a flow",
        Item::AsSaved { of },
    )];
    v.extend(flows(json)?.into_iter().map(|f| {
        Built::leaf(
            &f.name,
            &f.vars_words(),
            Item::Entry {
                collection: f.collection.clone().unwrap_or_else(|| collection.clone()),
                path: path.to_string(),
                name: f.name.clone(),
            },
        )
    }));
    Ok(v)
}

/// What `Ctrl+Backspace` on a flow says first.
pub fn delete_again(name: &str) -> String {
    format!("Ctrl+Backspace again within 3 s to delete flow {name}")
}

impl KludgeSource {
    /// A collection's level was entered (or a level under it): which of
    /// its requests have flows, `http entries <collection> --json`, once
    /// per `http ls` (Kludge 8.1.0). Never per keypress.
    pub(in crate::sources) fn ask_flows(&mut self, path: &[usize], wake: &Waker) {
        if self.menu != Menu::Http || self.export_ok() != Some(true) || path.len() < 2 {
            return;
        }
        let in_http = self
            .resolve(&path[..1])
            .is_some_and(|h| self.nodes[h].item == Item::Http);
        let Some(Item::Folder { path: c }) = self
            .resolve(&path[..2])
            .filter(|_| in_http)
            .map(|n| self.nodes[n].item.clone())
        else {
            return;
        };
        if self.flows.contains_key(&c) {
            return;
        }
        self.flows.insert(c.clone(), None);
        // 3.37.0 (Kludge 8.9.0): which requests the flows fill, from
        // `http flows --json`'s targets; before, how many there are.
        if self.flows_ok() == Some(true) {
            let args: Vec<String> = ["http", "flows", "--json"]
                .iter()
                .map(|s| s.to_string())
                .collect();
            let col = c.clone();
            self.spawn(Target::Flows(c), wake, move |r| {
                Payload::Flows(
                    call(r, &args, LIST_TIMEOUT, None)
                        .and_then(|o| read(&args, flow_list(&o.text)))
                        .map(|v| FlowsOf::Targets(targets_in(&v, &col))),
                )
            });
            return;
        }
        let args: Vec<String> = ["http", "entries", &c, "--json"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        self.spawn(Target::Flows(c), wake, move |r| {
            Payload::Flows(
                call(r, &args, LIST_TIMEOUT, None)
                    .and_then(|o| read(&args, flows(&o.text)))
                    .map(|v| FlowsOf::Count(v.len())),
            )
        });
    }

    /// How many flows collection `c` has: with any, its requests open a
    /// level (Kludge says which flows apply to each); with none (or a
    /// failure, logged), it is as before. 3.37.0 (Kludge 8.9.0): only
    /// the requests the flows fill open a level.
    pub(in crate::sources) fn flows_known(&mut self, c: String, r: Result<FlowsOf, String>) {
        let (n, only) = match r {
            Ok(FlowsOf::Count(n)) => (n, None),
            Ok(FlowsOf::Targets(t)) => (t.len(), Some(t)),
            Err(e) => {
                say!("kludge: http flows {c}: {}", e.lines().next().unwrap_or(""));
                (0, None)
            }
        };
        self.flows.insert(c.clone(), Some(n));
        if n == 0 {
            return;
        }
        let Some(http) = self.find(&Item::Http) else {
            return;
        };
        let top = self.kids_of(http).cloned().unwrap_or_default();
        let mut stack: Vec<usize> = top
            .into_iter()
            .filter(|&k| matches!(&self.nodes[k].item, Item::Folder { path } if *path == c))
            .collect();
        while let Some(at) = stack.pop() {
            for k in self.kids_of(at).cloned().unwrap_or_default() {
                match &self.nodes[k].item {
                    Item::Folder { .. } => stack.push(k),
                    Item::Request { path }
                        if matches!(self.nodes[k].kids, Kids::Leaf)
                            && only.as_ref().is_none_or(|t| t.contains(path)) =>
                    {
                        self.nodes[k].kids = Kids::Lazy(Load::Idle);
                    }
                    _ => {}
                }
            }
        }
    }

    /// Whether row `id` is a saved request (also one with flows).
    pub fn is_request(&self, id: u64) -> bool {
        id & ERROR_ID == 0
            && self
                .node_of(id)
                .is_some_and(|n| matches!(n.item, Item::Request { .. }))
    }

    /// Whether request node `n` lists flows (a level of them).
    pub(in crate::sources) fn has_flows(&self, n: usize) -> bool {
        matches!(self.nodes[n].item, Item::Request { .. })
            && matches!(self.nodes[n].kids, Kids::Lazy(_))
    }

    /// Shift+Enter on a flow (3.26.0): Edit and send, filled from `http
    /// show <path> --entry <name> --json`; on `As saved`, the request's.
    /// 3.30.0: Enter does the same; this stays as an alias.
    pub fn shift_enter(&self, id: u64) -> Option<Op> {
        let n = self.node_index(id)?;
        match &self.nodes[n].item {
            Item::Entry { .. } => Some(Op::EditSend(n)),
            Item::AsSaved { of } => Some(Op::EditSend(*of)),
            _ => None,
        }
    }

    /// `Ctrl+Backspace` on a flow: a second press within `CONFIRM`
    /// deletes it (`http entries delete <collection> <name> --json`). The
    /// footer line.
    pub(in crate::sources) fn delete_flow(&mut self, id: u64, wake: &Waker) -> Option<String> {
        let (collection, path, name) = match self.node_of(id)?.item.clone() {
            Item::Entry {
                collection,
                path,
                name,
            } => (collection, path, name),
            Item::FlowTargets { collection, name } => (collection, String::new(), name),
            _ => return None,
        };
        if !self.confirm(format!("delete flow {collection} {name}")) {
            return Some(delete_again(&name));
        }
        // 3.37.0: `http flows delete` (Kludge 8.9.0); before, the entry's.
        let verb = if self.flows_ok() == Some(true) {
            ["http", "flows", "delete"]
        } else {
            ["http", "entries", "delete"]
        };
        let args: Vec<String> = verb
            .iter()
            .chain([&collection.as_str(), &name.as_str(), &"--json"])
            .map(|s| s.to_string())
            .collect();
        self.spawn(Target::Status, wake, move |r| {
            let status = match call(r, &args, LIST_TIMEOUT, None) {
                Ok(_) => format!("deleted flow {name}"),
                Err(e) => format!("{name}: {}", e.lines().next().unwrap_or("")),
            };
            Payload::FlowDeleted {
                collection,
                path,
                status,
            }
        });
        Some("deleting…".into())
    }

    /// A flow was deleted (or refused): the footer says so; the request
    /// lists its flows again and the collection is asked again.
    pub(in crate::sources) fn flow_deleted(
        &mut self,
        collection: String,
        path: String,
        status: String,
    ) {
        self.status.push(status);
        self.flows.remove(&collection);
        self.reload_flows();
        if let Some(n) = self.request_node(&path)
            && matches!(self.nodes[n].kids, Kids::Lazy(_))
        {
            self.nodes[n].kids = Kids::Lazy(Load::Idle);
        }
    }

    /// The node of request `path` in HTTP's tree as it is now (any depth
    /// of folders).
    pub(in crate::sources) fn request_node(&self, path: &str) -> Option<usize> {
        let mut stack = vec![self.find(&Item::Http)?];
        while let Some(at) = stack.pop() {
            for &k in self.kids_of(at).into_iter().flatten() {
                match &self.nodes[k].item {
                    Item::Request { path: p } if p == path => return Some(k),
                    Item::Folder { .. } => stack.push(k),
                    _ => {}
                }
            }
        }
        None
    }

    /// The footer's keys for a request that lists flows, a flow, `As
    /// saved` (None: another row).
    pub(in crate::sources) fn flow_keys(&self, n: usize) -> Option<Vec<String>> {
        let m = crate::platform::MOD_LABEL;
        let mut v = self.flow_keys_only(n)?;
        if self.runs.contains_key(&self.nodes[n].item) {
            v.push(format!("{m}o last send"));
        }
        Some(v)
    }

    fn flow_keys_only(&self, n: usize) -> Option<Vec<String>> {
        let m = crate::platform::MOD_LABEL;
        Some(match &self.nodes[n].item {
            Item::Request { path } if self.has_flows(n) => vec![
                "Enter its flows".into(),
                if super::kludge::costs_money(path) {
                    format!("{m}Enter send as saved (twice: costs money)")
                } else {
                    format!("{m}Enter send as saved")
                },
                format!("{m}Shift+Enter edit and send"),
                format!("{m}c copy curl"),
                format!("{m}Shift+e open in Kludge"),
            ],
            // 3.30.0: Enter opens it editable; Ctrl+Enter sends at once.
            Item::Entry { path, .. } => vec![
                ENTER_OPEN.into(),
                if super::kludge::costs_money(path) {
                    format!("{m}Enter send with it (twice: costs money)")
                } else {
                    format!("{m}Enter send with it")
                },
                format!("{m}Backspace delete"),
            ],
            Item::FlowTargets { .. } => vec![
                "Enter pick the request it fills".into(),
                format!("{m}Backspace delete"),
            ],
            Item::AsSaved { of } => vec![
                ENTER_OPEN.into(),
                match self.nodes.get(*of).map(|x| &x.item) {
                    Some(Item::Request { path }) if super::kludge::costs_money(path) => {
                        format!("{m}Enter send as saved (twice: costs money)")
                    }
                    _ => format!("{m}Enter send as saved"),
                },
            ],
            Item::ExportAs { .. } => vec!["Enter export it to ~/Downloads".into()],
            _ => return None,
        })
    }

    /// A row of a level that has none (the Export level before 8.1.0).
    pub(in crate::sources) fn export_rows(&self, n: usize) -> Option<Vec<Row>> {
        (self.nodes[n].item == Item::Export)
            .then(|| self.export_info())
            .flatten()
            .map(|r| vec![r])
    }
}

// ───────── 3.37.0: Flows, a section of its own (Kludge 8.9.0) ─────────

/// What a collection's flows say about its requests: how many there are
/// (`http entries <collection>`, Kludge 8.1.0), or (8.9.0) the requests
/// they fill (`http flows`' targets): only those open a level.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FlowsOf {
    Count(usize),
    Targets(Vec<String>),
}

/// One row of `http flows --json` (Kludge 8.9.0).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Listed {
    pub name: String,
    pub collection: String,
    #[serde(default)]
    pub flowid: Option<String>,
    #[serde(default)]
    pub targets: Vec<String>,
}

pub fn flow_list(json: &str) -> Result<Vec<Listed>, String> {
    serde_json::from_str(json).map_err(|e| format!("http flows: {e}"))
}

/// The requests of collection `c` that its flows fill, each once.
pub fn targets_in(list: &[Listed], c: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in list
        .iter()
        .filter(|f| f.collection == c)
        .flat_map(|f| &f.targets)
    {
        if !out.contains(t) {
            out.push(t.clone());
        }
    }
    out
}

/// `nightly-sync · flows · 1234` (the id left out when there is none).
pub fn flow_text(f: &Listed) -> String {
    match f.flowid.as_deref().filter(|id| !id.is_empty()) {
        Some(id) => format!("{} · {} · {id}", f.name, f.collection),
        None => format!("{} · {}", f.name, f.collection),
    }
}

/// Flows' level (`http flows --json`): a flow that fills one request is
/// that request with the flow (`Item::Entry`: Enter opens it editable,
/// filled from the flow); one that fills several is a level asking which
/// (`Item::FlowTargets`).
pub fn flow_list_rows(json: &str) -> Result<Vec<Built>, String> {
    Ok(flow_list(json)?
        .into_iter()
        .map(|f| {
            let text = flow_text(&f);
            match f.targets.as_slice() {
                [one] => Built::leaf(
                    &text,
                    one,
                    Item::Entry {
                        collection: f.collection.clone(),
                        path: one.clone(),
                        name: f.name.clone(),
                    },
                ),
                many => Built::lazy(
                    &text,
                    &if many.is_empty() {
                        "fills no request of its collection".to_string()
                    } else {
                        format!("fills {}: Enter asks which", many.len())
                    },
                    Item::FlowTargets {
                        collection: f.collection.clone(),
                        name: f.name.clone(),
                    },
                ),
            }
        })
        .collect())
}

/// A flow's level (`http flows targets <c> <name> --json`): a row per
/// request it fills, `METHOD url` dim; each is the request with the flow.
pub fn flow_target_rows(collection: &str, name: &str, json: &str) -> Result<Vec<Built>, String> {
    #[derive(Deserialize)]
    struct T {
        path: String,
        #[serde(default)]
        method: String,
        #[serde(default)]
        url: String,
    }
    let v: Vec<T> = serde_json::from_str(json).map_err(|e| format!("http flows targets: {e}"))?;
    Ok(v.into_iter()
        .map(|t| {
            Built::leaf(
                &t.path,
                &format!("{} {}", t.method, t.url),
                Item::Entry {
                    collection: collection.to_string(),
                    path: t.path.clone(),
                    name: name.to_string(),
                },
            )
        })
        .collect())
}

/// What Flows says with an older Kludge.
pub fn flows_older(v: Option<(u32, u32, u32)>) -> String {
    let (a, b, c) = FLOWS_SECTION;
    match v {
        Some((x, y, z)) => format!(
            "Flows needs Kludge {a}.{b}.{c} (this is {x}.{y}.{z}); a request's flows are under it in Collections"
        ),
        None => format!("Flows needs Kludge {a}.{b}.{c}"),
    }
}

impl KludgeSource {
    /// Whether this Kludge has the Flows section: Some(false) older, None
    /// not known yet.
    pub fn flows_ok(&self) -> Option<bool> {
        self.version.map(|v| v >= FLOWS_SECTION)
    }

    /// Flows' level: `http flows --json` (Kludge 8.9.0); before, it stays
    /// empty (`flows_rows` says why).
    pub(in crate::sources) fn flows_kids(&mut self, n: usize, wake: &Waker) {
        if self.flows_ok() != Some(true) {
            self.nodes[n].kids = Kids::Lazy(Load::Idle);
            return;
        }
        let args: Vec<String> = ["http", "flows", "--json"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        self.spawn(Target::Kids(n), wake, move |r| {
            Payload::Kids(
                call(r, &args, LIST_TIMEOUT, None)
                    .and_then(|o| read(&args, flow_list_rows(&o.text))),
            )
        });
    }

    /// Flows' rows when it has none of its own: what this Kludge needs,
    /// or that it is being asked.
    pub(in crate::sources) fn flows_rows(&self, n: usize) -> Option<Vec<Row>> {
        if self.nodes[n].item != Item::Flows {
            return None;
        }
        match self.flows_ok() {
            Some(true) => None,
            Some(false) => Some(vec![self.info(&flows_older(self.version), INFO_ID)]),
            None => Some(vec![self.info("asking Kludge what it is…", INFO_ID)]),
        }
    }

    /// Flows lists again (an import, a delete), also when a listing is on
    /// its way (its answer is dropped).
    pub(in crate::sources) fn reload_flows(&mut self) {
        let Some(f) = self.find(&Item::Flows) else {
            return;
        };
        match self.nodes[f].kids {
            Kids::Lazy(Load::Ready { .. } | Load::Failed(_)) => {
                self.nodes[f].kids = Kids::Lazy(Load::Idle);
            }
            Kids::Lazy(Load::Loading) => {
                self.stale.insert(f);
            }
            _ => {}
        }
    }

    /// Flows' index in the top level.
    pub fn flows_index(&self) -> Option<usize> {
        self.kids_of(0)?
            .iter()
            .position(|&c| self.nodes[c].item == Item::Flows)
    }

    /// Open the panel at flow `name` of `collection` in Flows once Flows
    /// is listed (`take_jump`, 3.37.0: a curl import's flow).
    pub fn jump_to_flow(&mut self, collection: String, name: String) {
        self.jump = None;
        self.jump_flow = Some((collection, name));
    }

    /// `take_jump` for a flow: Flows' index and the flow's row there (the
    /// first row when it is not listed). None while Flows loads.
    pub(in crate::sources) fn take_flow_jump(&mut self) -> Option<(Vec<usize>, usize)> {
        let (c, name) = self.jump_flow.clone()?;
        let top = self.kids_of(0)?;
        let at = top
            .iter()
            .position(|&k| self.nodes[k].item == Item::Flows)?;
        let flows = top[at];
        match &self.nodes[flows].kids {
            Kids::Lazy(Load::Ready { .. }) if !self.stale.contains(&flows) => {}
            Kids::Lazy(Load::Failed(_)) => {}
            _ => return None,
        }
        self.jump_flow = None;
        let row = self
            .kids_of(flows)
            .and_then(|kids| {
                kids.iter().position(|&k| match &self.nodes[k].item {
                    Item::Entry {
                        collection,
                        name: n,
                        ..
                    }
                    | Item::FlowTargets {
                        collection,
                        name: n,
                    } => *collection == c && *n == name,
                    _ => false,
                })
            })
            .unwrap_or(0);
        Some((vec![at], row))
    }
}
