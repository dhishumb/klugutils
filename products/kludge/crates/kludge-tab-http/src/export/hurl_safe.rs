//! A collection as a [hurl](https://hurl.dev) file (`kludge http export
//! --format hurl`), written from the safe copy ([`super::safe::Safe`]): no
//! secret value, `{{KEY}}` kept (hurl's template syntax is kludge's).
//!
//! ```hurl
//! # kludge http export: flows (hurl), 2026-11-12 20:15 UTC
//! # Variables: hurl --variable BASE=https://api.example.com --variable FLOW_ID=... --secret JWT_TOKEN=... file.hurl
//! #   --secret: a value the export left out; --variable: the rest (a known plain value shown)
//!
//! # flows/runs/executeFlow
//! POST {{BASE}}/executeFlow/{{FLOW_ID}}
//! Authorization: Bearer {{JWT_TOKEN}}
//! ...
//!
//! # flows/runs/executeFlow - entry nightly
//! POST {{BASE}}/executeFlow/{{FLOW_ID_nightly}}
//! ...
//! [Options]
//! variable: FLOW_ID_nightly=1234
//! ```
//!
//! Each request is written from its send job (`HttpTab::job_for` over the
//! safe copy: inheritance, path params, scripts and checks as a send has
//! them) through `hurl.rs`'s entry writer in its safe mode
//! ([`super::hurl::write_blocks`]), so a credential is the safe copy's
//! `{{NAME}}` and no `kludge_token`-style variable is written. Tree order;
//! each request is followed by one block per entry that applies to it
//! (the 8.1 applies-to rule): the entry's body and headers applied, its
//! non-secret vars in that block's `[Options]` as `variable:` lines.
//!
//! **Why an entry's vars are renamed** (`FLOW_ID` -> `FLOW_ID_nightly`):
//! hurl keeps a variable an `[Options]` line sets for every later request
//! of the file (measured with hurl 8.1: after `variable: FLOW_ID=1234` the
//! next request's `{{FLOW_ID}}` was 1234, not the `--variable` given), so
//! an entry setting `FLOW_ID` itself would change every request after it.
//! A name of its own per entry keeps the other blocks on the caller's
//! value. A secret entry var is never written (it stays a `--secret`).
//! The request's own `vars:pre-request` are substituted in place, as the
//! curl script does (an `[Options]` line would leak the same way).

use std::collections::{BTreeMap, BTreeSet};

use kludge_storage::is_secret_key;

use super::hurl::{Block, write_blocks};
use super::safe::{Safe, plain_vars};
use crate::{HttpTab, KvPair, WorkingState};

/// The file and the names `--json` reports.
pub struct HurlExport {
    pub text: String,
    /// Every variable the file reads or defines (sorted, unique).
    pub vars: BTreeSet<String>,
    /// The names whose value was left out (sorted, unique).
    pub secrets_omitted: BTreeSet<String>,
}

/// `name` as a part of a hurl variable name: `[A-Za-z0-9_-]` kept, the
/// rest `_`, never empty.
fn slug(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let s = s.trim_matches('_').to_string();
    if s.is_empty() { "entry".into() } else { s }
}

/// Every text of `s` that is sent, through `apply_vars` over `map`.
fn substitute(s: &mut WorkingState, map: &BTreeMap<String, String>) {
    if map.is_empty() {
        return;
    }
    let sub = |t: &mut String| *t = crate::apply_vars(t, map);
    sub(&mut s.url);
    for p in s
        .params
        .iter_mut()
        .chain(s.headers.iter_mut())
        .chain(s.body_form.iter_mut())
    {
        sub(&mut p.key);
        sub(&mut p.value);
    }
    for m in &mut s.body_multipart {
        sub(&mut m.value);
    }
    sub(&mut s.body);
    sub(&mut s.body_variables);
    let a = &mut s.auth;
    for t in [
        &mut a.bearer_token,
        &mut a.basic_username,
        &mut a.basic_password,
        &mut a.api_key_name,
        &mut a.api_key_value,
        &mut a.ntlm_domain,
        &mut a.aws_access_key_id,
        &mut a.aws_secret_access_key,
        &mut a.aws_session_token,
    ] {
        sub(t);
    }
}

/// Every text of `s` [`substitute`] rewrites, joined.
fn texts(s: &WorkingState) -> String {
    let mut out = vec![s.url.as_str(), s.body.as_str(), s.body_variables.as_str()];
    for p in s
        .params
        .iter()
        .chain(s.headers.iter())
        .chain(s.body_form.iter())
    {
        out.push(&p.key);
        out.push(&p.value);
    }
    out.extend(s.body_multipart.iter().map(|m| m.value.as_str()));
    let a = &s.auth;
    out.extend([
        a.bearer_token.as_str(),
        a.basic_username.as_str(),
        a.basic_password.as_str(),
        a.api_key_name.as_str(),
        a.api_key_value.as_str(),
        a.ntlm_domain.as_str(),
        a.aws_access_key_id.as_str(),
        a.aws_secret_access_key.as_str(),
        a.aws_session_token.as_str(),
    ]);
    out.join("\n")
}

/// A value as a shell word in the head's comment: bare when plain, else
/// single-quoted; `...` for one that is not a literal (a `{{KEY}}`, a line
/// break).
fn shell_value(v: &str) -> String {
    if v.contains("{{") || v.chars().any(|c| c.is_control()) {
        return "...".into();
    }
    if !v.is_empty()
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-./:@%+=,".contains(c))
    {
        v.to_string()
    } else {
        format!("'{}'", v.replace('\'', "'\\''"))
    }
}

impl HttpTab {
    /// Collection `col` of this (headless) tab as hurl, written from
    /// `safe`, dated `now` (Unix seconds). `self.collections[col]` must be
    /// the safe copy (`export_collection_headless` swaps it in), so every
    /// job is built from it and holds no secret.
    pub(crate) fn hurl_export(&self, col: usize, safe: &Safe, now: i64) -> HurlExport {
        let c = &safe.collection;
        // Entry var names: `<VAR>_<entry>`, unique across the file.
        let mut taken: BTreeSet<String> = safe.vars();
        let mut renamed: BTreeMap<(String, String), String> = BTreeMap::new();
        let mut blocks: Vec<Block> = Vec::new();
        for i in crate::runner::requests_in_order(c, "") {
            let r = &c.requests[i];
            if r.method.eq_ignore_ascii_case("WS") {
                continue;
            }
            let path = format!("{}/{}", c.name, crate::headless::request_rel(r));
            // `vars:pre-request`: substituted (over an entry's too).
            let own: BTreeMap<String, String> = r
                .vars_pre
                .iter()
                .filter(|p| p.enabled && !p.key.is_empty() && !p.value.is_empty())
                .map(|p| (p.key.clone(), p.value.clone()))
                .collect();
            let job_of = |r: &crate::SavedRequest| {
                let mut r = r.clone();
                r.vars_pre.clear();
                let mut job = self.job_for(Some(col), &r);
                substitute(&mut job.state, &own);
                job
            };
            blocks.push(Block {
                title: super::curl_sh::one_line(&path),
                job: job_of(r),
                options: Vec::new(),
            });
            for e in safe.entries.iter().filter(|e| e.applies_to(r, &path)) {
                let mut applied = r.clone();
                e.apply_to(&mut applied);
                let mut job = job_of(&applied);
                let mut rename: BTreeMap<String, String> = BTreeMap::new();
                let mut values: Vec<(String, String)> = Vec::new();
                for (k, v) in plain_vars(e) {
                    if own.contains_key(&k) {
                        continue;
                    }
                    let name = renamed
                        .entry((e.name.clone(), k.clone()))
                        .or_insert_with(|| {
                            let base = format!("{k}_{}", slug(&e.name));
                            let mut n = base.clone();
                            let mut i = 2;
                            while !taken.insert(n.clone()) {
                                n = format!("{base}_{i}");
                                i += 1;
                            }
                            n
                        })
                        .clone();
                    rename.insert(k, format!("{{{{{name}}}}}"));
                    values.push((name, v));
                }
                substitute(&mut job.state, &rename);
                let sent = texts(&job.state);
                // Only the vars this block reads.
                let options: Vec<(String, String)> = values
                    .into_iter()
                    .filter(|(n, _)| sent.contains(&format!("{{{{{n}}}}}")))
                    .collect();
                blocks.push(Block {
                    title: super::curl_sh::one_line(&format!("{path} - entry {}", e.name)),
                    job,
                    options,
                });
            }
        }
        let w = write_blocks(&blocks);
        // Known plain values: the collection's, its folders' and the
        // profile's (curl's defaults).
        let mut known: BTreeMap<String, String> = BTreeMap::new();
        let mut put = |rows: &[KvPair]| {
            for v in rows.iter().filter(|v| v.enabled && !v.key.is_empty()) {
                if v.secret || is_secret_key(&v.key) || v.value.is_empty() {
                    continue;
                }
                known.insert(v.key.clone(), v.value.clone());
            }
        };
        put(&c.vars);
        for s in c.folder_settings.values() {
            put(&s.vars);
        }
        put(&safe.profile);
        let secret = |n: &str| safe.secrets_omitted.contains(n) || is_secret_key(n);
        let mut args: Vec<String> = w
            .reads
            .iter()
            .filter(|n| !secret(n))
            .map(|n| {
                let v = known.get(n).map(|v| shell_value(v));
                format!("--variable {n}={}", v.as_deref().unwrap_or("..."))
            })
            .collect();
        args.extend(
            w.reads
                .iter()
                .filter(|n| secret(n))
                .map(|n| format!("--secret {n}=...")),
        );
        let mut text = format!(
            "# kludge http export: {} (hurl), {}\n",
            super::curl_sh::one_line(&c.name),
            super::utc_stamp(now)
        );
        if args.is_empty() {
            text.push_str("# Variables: none\n");
        } else {
            text.push_str(&format!("# Variables: hurl {} file.hurl\n", args.join(" ")));
            text.push_str(
                "#   --secret: a value the export left out; --variable: the rest (a known plain value shown)\n",
            );
        }
        // What has no hurl form (a script, SigV4, a name hurl refuses):
        // in the file, since the export's stderr is its one line.
        for warn in &w.warnings {
            text.push_str(&format!("# warning: {}\n", super::curl_sh::one_line(warn)));
        }
        text.push('\n');
        text.push_str(&w.body);
        let mut vars: BTreeSet<String> = w.reads.into_iter().collect();
        vars.extend(w.captures);
        vars.extend(
            blocks
                .iter()
                .flat_map(|b| b.options.iter().map(|(k, _)| k.clone())),
        );
        vars.retain(|v| !v.is_empty());
        HurlExport {
            text,
            vars,
            secrets_omitted: safe.secrets_omitted.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_and_shell_values() {
        assert_eq!(slug("nightly"), "nightly");
        assert_eq!(slug("night run #2"), "night_run__2");
        assert_eq!(slug("..."), "entry");
        assert_eq!(shell_value("https://h.test/api"), "https://h.test/api");
        assert_eq!(shell_value("a b"), "'a b'");
        assert_eq!(shell_value("it's"), "'it'\\''s'");
        assert_eq!(shell_value("{{BASE}}/v2"), "...");
        assert_eq!(shell_value(""), "''");
    }
}
