//! Flows (8.9.0, plan `docs/plans/kludge-flows-section.md`): the entries
//! of `entries.rs` as a section of their own, like Providers. Storage is
//! the same `http/entries` row (no format change, no migration): a flow
//! is still one collection's, because that collection's variables and
//! requests are what it fills.
//!
//! - **Targets** ([`targets_of`]): the requests of the flow's collection
//!   it applies to ([`Entry::applies_to`]: a `{{VAR}}` of its vars in the
//!   URL) - in the user's cfaas collection `executeflow`
//!   (`executeFlow/{{FLOWID}}`) and `previewWorkflow`.
//! - **The list** ([`list`]): every flow of every collection, `kludge http
//!   flows --json` - `{name, collection, flowid, targets, saved_at}`.
//! - **Adopt** ([`adopt`]): requests saved with a flow id typed in
//!   (`executeFlow/<id>`, `previewWorkflow/<id>`; see
//!   `import::FLOW_TARGETS`) in a collection that also has the
//!   `{{FLOWID}}` request move into Flows - a store backup first, each
//!   flow saved, read back and compared, and only then the request
//!   deleted. A name already taken by a different flow is skipped and
//!   reported; a second run finds nothing.

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use kludge_storage::{KvStore, MASK, is_secret_key};
use serde::Serialize;

use crate::entries::{self, Entry};
use crate::import::{flow_literal, flow_template_var};
use crate::{Collection, SavedRequest};

/// One flow as `kludge http flows --json` lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FlowListed {
    pub name: String,
    pub collection: String,
    /// Its flow id (the `FLOWID` var, else its first var), masked when the
    /// var's name says secret; `None` with no vars.
    pub flowid: Option<String>,
    /// The requests it fills (`collection/folder/name`), tree order.
    pub targets: Vec<String>,
    pub saved_at: i64,
}

/// One request a flow fills (`kludge http flows targets --json`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FlowTarget {
    /// `collection/folder/name`, as `kludge http ls` prints it.
    pub path: String,
    pub name: String,
    pub method: String,
    /// The saved URL, `{{VAR}}`s kept.
    pub url: String,
}

/// The var holding `e`'s flow id: the one named `FLOWID` / `FLOW_ID` (any
/// case), else its first; with its value.
pub fn flowid_var(e: &Entry) -> Option<(&str, &str)> {
    e.vars
        .iter()
        .find(|(k, _)| k.replace('_', "").eq_ignore_ascii_case("flowid"))
        .or_else(|| e.vars.iter().next())
        .map(|(k, v)| (k.as_str(), v.as_str()))
}

/// `e`'s flow id as shown: [`flowid_var`]'s value, `MASK` when the var's
/// name says secret.
pub fn flowid(e: &Entry) -> Option<String> {
    flowid_var(e).map(|(k, v)| {
        if is_secret_key(k) && !v.is_empty() {
            MASK.to_string()
        } else {
            v.to_string()
        }
    })
}

/// The indexes of the requests of `c` that `e` fills, in tree order.
pub fn targets_of(c: &Collection, e: &Entry) -> Vec<usize> {
    crate::runner::requests_in_order(c, "")
        .into_iter()
        .filter(|&i| {
            let r = &c.requests[i];
            !r.method.eq_ignore_ascii_case("WS") && e.applies_to(r, &path_of(c, r))
        })
        .collect()
}

/// `collection/folder/name` of `r` in `c`.
pub fn path_of(c: &Collection, r: &SavedRequest) -> String {
    format!("{}/{}", c.name, crate::headless::request_rel(r))
}

/// Collection `name` of `all`: exact, then any case.
fn find_collection<'a>(all: &'a [Collection], name: &str) -> Option<&'a Collection> {
    let name = name.trim();
    all.iter()
        .find(|c| c.name == name)
        .or_else(|| all.iter().find(|c| c.name.eq_ignore_ascii_case(name)))
}

/// Whether request `r` of `c` has a flow that applies (Pluck's and the
/// tree's "a request with flows").
pub fn has_flows(flows: &[Entry], c: &Collection, r: &SavedRequest) -> bool {
    let path = path_of(c, r);
    flows
        .iter()
        .any(|e| e.collection == c.name && e.applies_to(r, &path))
}

/// Every flow of every collection (by collection, then name), with its
/// targets; `filter` keeps those whose name, collection or flow id holds
/// it (any case).
pub fn list(kv: &dyn KvStore, filter: &str) -> Vec<FlowListed> {
    let all = crate::load_collections(kv);
    let needle = filter.trim().to_lowercase();
    entries::load_all(kv)
        .into_iter()
        .map(|e| {
            let targets = find_collection(&all, &e.collection)
                .map(|c| {
                    targets_of(c, &e)
                        .into_iter()
                        .map(|i| path_of(c, &c.requests[i]))
                        .collect()
                })
                .unwrap_or_default();
            FlowListed {
                flowid: flowid(&e),
                name: e.name,
                collection: e.collection,
                targets,
                saved_at: e.saved_at,
            }
        })
        .filter(|f| {
            needle.is_empty()
                || f.name.to_lowercase().contains(&needle)
                || f.collection.to_lowercase().contains(&needle)
                || f.flowid
                    .as_deref()
                    .is_some_and(|id| id.to_lowercase().contains(&needle))
        })
        .collect()
}

/// `no flow `x` in c (there are: a, b)`.
fn no_flow(collection: &str, name: &str, all: &[Entry]) -> String {
    let names: Vec<&str> = all.iter().map(|e| e.name.as_str()).collect();
    format!(
        "no flow `{name}` in {collection} (there are: {})",
        if names.is_empty() {
            "none".to_string()
        } else {
            names.join(", ")
        }
    )
}

/// Flow `name` of collection `collection` (each exact, then any case)
/// and its collection; else one line why not.
pub fn find(kv: &dyn KvStore, collection: &str, name: &str) -> Result<(Collection, Entry), String> {
    let all = crate::load_collections(kv);
    let Some(c) = find_collection(&all, collection) else {
        return Err(format!("no collection `{}`", collection.trim()));
    };
    match entries::find(kv, &c.name, name) {
        Some(e) => Ok((c.clone(), e)),
        None => Err(no_flow(
            &c.name,
            name.trim(),
            &entries::load_for(kv, &c.name),
        )),
    }
}

/// `kludge http flows targets <collection> <name>`: the requests it fills.
pub fn targets(kv: &dyn KvStore, collection: &str, name: &str) -> Result<Vec<FlowTarget>, String> {
    let (c, e) = find(kv, collection, name)?;
    Ok(targets_of(&c, &e)
        .into_iter()
        .map(|i| {
            let r = &c.requests[i];
            FlowTarget {
                path: path_of(&c, r),
                name: r.name.clone(),
                method: r.method.clone(),
                url: r.url.clone(),
            }
        })
        .collect())
}

/// `kludge http flows show <collection> <name>`: the entry's JSON (as
/// `http entries --json` gives one, secrets masked unless `reveal`) plus
/// `flowid` and `targets`.
pub fn show(
    kv: &dyn KvStore,
    collection: &str,
    name: &str,
    reveal: bool,
) -> Result<serde_json::Value, String> {
    let (c, e) = find(kv, collection, name)?;
    let mut v = e.json(reveal);
    v["flowid"] = serde_json::json!(if reveal {
        flowid_var(&e).map(|(_, v)| v.to_string())
    } else {
        flowid(&e)
    });
    v["targets"] = serde_json::json!(
        targets_of(&c, &e)
            .into_iter()
            .map(|i| path_of(&c, &c.requests[i]))
            .collect::<Vec<_>>()
    );
    Ok(v)
}

// -- adopt ---------------------------------------------------------------------

/// One request [`adopt`] moves (or would, or skipped).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Adopted {
    /// The request saved with the id typed in (`collection/folder/name`).
    pub request: String,
    pub collection: String,
    /// The flow's name: the id.
    pub flow: String,
    pub flowid: String,
    /// The request the flow fills (`executeFlow/{{FLOWID}}`'s path).
    pub target: String,
    /// Why it was skipped (`skipped` rows only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

/// What [`adopt`] did (`kludge http flows adopt --json`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct AdoptReport {
    pub dry_run: bool,
    /// The store backup taken first (`None`: a dry run, or nothing to
    /// move).
    pub backup: Option<String>,
    /// Moved (a dry run: would move).
    pub moved: Vec<Adopted>,
    /// Left as requests, each with why.
    pub skipped: Vec<Adopted>,
}

impl AdoptReport {
    /// One line: `moved 3 requests into Flows (backup ...); skipped 1`.
    pub fn line(&self) -> String {
        let n = self.moved.len();
        let what = format!("{n} request{}", if n == 1 { "" } else { "s" });
        let mut s = if self.dry_run {
            format!("would move {what} into Flows")
        } else if n == 0 {
            "nothing to move: no request is a flow saved as a request".to_string()
        } else {
            format!("moved {what} into Flows")
        };
        if let Some(b) = &self.backup {
            s.push_str(&format!(" (backup {b})"));
        }
        if !self.skipped.is_empty() {
            s.push_str(&format!("; skipped {}", self.skipped.len()));
        }
        s
    }
}

/// A candidate: the request, the flow it becomes, and whether that flow
/// is there already (the same: only the request goes) or why it is
/// skipped.
struct Candidate {
    row: Adopted,
    /// Collection name and the request's folder and name.
    at: (String, String, String),
    entry: Entry,
    state: State,
}

enum State {
    New,
    Saved,
    Skip(String),
}

/// Whether `a` and `b` hold the same flow (vars, body, its kind, headers).
fn same_flow(a: &Entry, b: &Entry) -> bool {
    a.vars == b.vars && a.body == b.body && a.body_kind == b.body_kind && a.headers == b.headers
}

/// The requests of the store that are flows saved as requests: a URL
/// ending `<word>/<literal id>` in a collection that also has the
/// `<word>/{{VAR}}` request, in store and tree order.
fn candidates(kv: &dyn KvStore) -> Vec<Candidate> {
    let mut out = Vec::new();
    let mut claimed: BTreeMap<(String, String), Entry> = BTreeMap::new();
    for c in crate::load_collections(kv) {
        let order = crate::runner::requests_in_order(&c, "");
        let templates: Vec<(usize, &'static str, String)> = order
            .iter()
            .filter_map(|&i| flow_template_var(&c.requests[i].url).map(|(w, var)| (i, w, var)))
            .collect();
        if templates.is_empty() {
            continue;
        }
        let existing = entries::load_for(kv, &c.name);
        for &i in &order {
            let r = &c.requests[i];
            let Some((word, id)) = flow_literal(&r.url) else {
                continue;
            };
            let same_word: Vec<&(usize, &'static str, String)> =
                templates.iter().filter(|t| t.1 == word).collect();
            let Some(t) = same_word
                .iter()
                .find(|t| c.requests[t.0].method.eq_ignore_ascii_case(&r.method))
                .or(same_word.first())
            else {
                continue;
            };
            let (ti, var) = (t.0, t.2.clone());
            let template = &c.requests[ti];
            let vars: BTreeMap<String, String> = [(var, id.clone())].into();
            let held = crate::import::curl_import::what_a_flow_holds(&c, ti, r, &vars, Vec::new());
            let mut e = Entry::new(&c.name, &id);
            e.request = Some(path_of(&c, template));
            e.vars = vars;
            e.body = held.body;
            e.body_kind = held.body_kind;
            e.headers = held.headers;
            let row = Adopted {
                request: path_of(&c, r),
                collection: c.name.clone(),
                flow: id.clone(),
                flowid: id.clone(),
                target: path_of(&c, template),
                why: None,
            };
            let key = (c.name.clone(), id.to_lowercase());
            let state = if let Err(why) = entries::check_name(&id) {
                State::Skip(why)
            } else if let Some(old) = existing.iter().find(|x| x.name.eq_ignore_ascii_case(&id)) {
                if same_flow(old, &e) {
                    State::Saved
                } else {
                    State::Skip(format!(
                        "flow `{}` exists in {} with another body or headers - the request is kept",
                        old.name, c.name
                    ))
                }
            } else if let Some(first) = claimed.get(&key) {
                if same_flow(first, &e) {
                    State::Saved
                } else {
                    State::Skip(format!(
                        "another request makes flow `{id}` in {} with another body or headers - the request is kept",
                        c.name
                    ))
                }
            } else {
                claimed.insert(key, e.clone());
                State::New
            };
            out.push(Candidate {
                row,
                at: (c.name.clone(), r.folder.clone(), r.name.clone()),
                entry: e,
                state,
            });
        }
    }
    out
}

/// How many requests [`adopt`] would move (the TUI's Flows line).
pub fn adoptable(kv: &dyn KvStore) -> usize {
    candidates(kv)
        .iter()
        .filter(|c| !matches!(c.state, State::Skip(_)))
        .count()
}

/// A store backup: `tag` -> the backup's path, or why not.
pub type Backup = fn(&str) -> Result<String, String>;

/// The backup [`adopt`] takes in a process with no other given: installed
/// by the binary (`kludge-core`). None in this crate's tests.
static BACKUP: OnceLock<Backup> = OnceLock::new();

/// Install the store backup [`adopt`] runs first (the binary does, once).
pub fn install_backup(f: Backup) {
    let _ = BACKUP.set(f);
}

/// The installed backup, if any.
pub fn installed_backup() -> Option<Backup> {
    BACKUP.get().copied()
}

/// The backup's tag: `flows-<unix seconds>`.
pub fn backup_tag() -> String {
    format!(
        "flows-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    )
}

/// `kludge http flows adopt [--dry-run]` (module doc). `dry_run` reads
/// only. Otherwise, when anything moves: `backup()` first (an error stops
/// everything, nothing changed), then each flow saved, read back and
/// compared, and only the requests whose flow read back the same are
/// deleted (one collection row write each).
pub fn adopt(
    kv: &Arc<dyn KvStore>,
    dry_run: bool,
    backup: &dyn Fn() -> Result<String, String>,
) -> Result<AdoptReport, String> {
    let found = candidates(&**kv);
    let mut report = AdoptReport {
        dry_run,
        ..AdoptReport::default()
    };
    let (movable, skipped): (Vec<Candidate>, Vec<Candidate>) = found
        .into_iter()
        .partition(|c| !matches!(c.state, State::Skip(_)));
    for c in skipped {
        let State::Skip(why) = c.state else {
            continue;
        };
        report.skipped.push(Adopted {
            why: Some(why),
            ..c.row
        });
    }
    if dry_run || movable.is_empty() {
        report.moved = movable.into_iter().map(|c| c.row).collect();
        return Ok(report);
    }
    report.backup = Some(backup()?);
    let mut gone: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    for c in movable {
        if matches!(c.state, State::New)
            && let Err(why) = entries::save(&**kv, c.entry.clone(), false)
        {
            report.skipped.push(Adopted {
                why: Some(format!(
                    "the flow was not saved: {why} - the request is kept"
                )),
                ..c.row
            });
            continue;
        }
        match entries::find(&**kv, &c.entry.collection, &c.entry.name) {
            Some(back) if same_flow(&back, &c.entry) => {
                gone.entry(c.at.0.clone())
                    .or_default()
                    .push((c.at.1.clone(), c.at.2.clone()));
                report.moved.push(c.row);
            }
            _ => report.skipped.push(Adopted {
                why: Some("the flow read back differs - the request is kept".into()),
                ..c.row
            }),
        }
    }
    for (col, reqs) in gone {
        let all = crate::load_collections(&**kv);
        let Some(mut c) = all.into_iter().find(|c| c.name == col) else {
            continue;
        };
        c.requests
            .retain(|r| !reqs.iter().any(|(f, n)| *f == r.folder && *n == r.name));
        c.normalize();
        crate::import::save_row(&**kv, &c)?;
    }
    Ok(report)
}

#[cfg(test)]
#[path = "flows_tests.rs"]
mod tests;
