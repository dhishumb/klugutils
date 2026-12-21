//! What `klug install` would do, in order, and why.

use std::collections::{BTreeMap, BTreeSet};

use crate::Ctx;
use crate::live::Info;
use crate::manifest::Manifest;
use crate::registry::Registry;
use crate::util::{Result, satisfies, tag_version};

#[derive(Debug, Clone)]
pub struct Step {
    pub tenant: String,
    /// Whether it is installed now (the `upgrade` command runs).
    pub upgrade: bool,
    pub from: Option<String>,
    pub to: String,
    pub reasons: Vec<String>,
}

#[derive(Default)]
pub struct Plan {
    pub steps: Vec<Step>,
    /// Tenants looked at and left alone, with why.
    pub current: Vec<(String, String)>,
    pub warnings: Vec<String>,
    /// Plain facts about the plan, nothing wrong and nothing to do (a
    /// product klug.toml selects by default that this machine never
    /// chose): shown as `note:`, never as a warning.
    pub notes: Vec<String>,
    /// Left out by the precheck (src/precheck.rs): what its build needs
    /// and this machine lacks, before anything is built.
    pub blocked: Vec<crate::precheck::Short>,
    /// Left alone: its files are still in its old folder and
    /// `<root>/data/<t>` is not there (moving them ended with the
    /// `last-migrate` tag; src/migrate.rs). (name, the old folders)
    pub unmoved: Vec<(String, Vec<std::path::PathBuf>)>,
    /// Facts gathered on the way, for `install` to reuse.
    pub info: BTreeMap<String, Info>,
}

fn short(tree: &str) -> &str {
    &tree[..tree.len().min(10)]
}

/// Why a tenant needs installing, or None (with a note) when it doesn't.
fn reason(info: &Info, pin: &str) -> std::result::Result<String, String> {
    let Some(installed) = &info.installed else {
        return Ok(match info.row.as_ref().map(|r| r.state.as_str()) {
            Some("failed") => "not installed; its last install failed".to_string(),
            _ => "not installed".to_string(),
        });
    };
    let row = info.row.as_ref();
    if row.is_some_and(|r| r.state == "failed") {
        return Ok(format!("its last install failed (installed {installed})"));
    }
    if row.is_some_and(|r| r.state == "waiting") {
        return Ok(format!(
            "its installer asked to wait last time (installed {installed}); trying again"
        ));
    }
    if !info.recorded() {
        let by_klug = row.is_some_and(|r| r.installed_version.is_some());
        let what = if by_klug {
            "changed outside klug"
        } else {
            "installed outside klug"
        };
        return if installed == pin {
            Err(format!(
                "{what} at the pin: `klug adopt {}` records it",
                info.name
            ))
        } else {
            Ok(format!("{what}: {installed}, pin {pin}"))
        };
    }
    match info.changed() {
        Some(true) => {
            let from = row.and_then(|r| r.installed_tree.as_deref()).unwrap_or("");
            Ok(format!(
                "tree changed ({} -> {})",
                short(from),
                short(&info.tree)
            ))
        }
        _ if installed != pin => Ok(format!("installed {installed}, pin {pin}")),
        _ => Err("current".to_string()),
    }
}

/// Builds the plan for `only` (every selected tenant when empty).
pub fn make(ctx: &Ctx, m: &Manifest, reg: &Registry, only: &[String]) -> Result<Plan> {
    let mut plan = Plan::default();
    for name in m.names() {
        let t = m.get(&name)?;
        plan.info
            .insert(name.clone(), Info::gather(ctx, reg, &name, t)?);
    }
    let candidates: Vec<String> = if only.is_empty() {
        m.names()
            .into_iter()
            .filter(|n| plan.info[n].selected)
            .collect()
    } else {
        for n in only {
            let t = m.get(n)?;
            if !t.allowed_on(&ctx.os) {
                return Err(format!(
                    "{n} is not for {} (platforms in klug.toml)",
                    ctx.os
                ));
            }
        }
        only.to_vec()
    };

    let mut chosen: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for n in &candidates {
        if let Some(olds) = crate::migrate::unmoved(ctx, n) {
            plan.unmoved.push((n.clone(), olds));
            continue;
        }
        let pin = m.get(n)?.pin().to_string();
        match reason(&plan.info[n], &pin) {
            Ok(r) => {
                chosen.insert(n.clone(), vec![r]);
            }
            Err(note) => plan.current.push((n.clone(), note)),
        }
    }

    // Requirements: a selected tenant that falls short joins the plan; one
    // that isn't selected is a warning (every tenant copes without the others).
    let mut queue: Vec<String> = chosen.keys().cloned().collect();
    while let Some(n) = queue.pop() {
        let t = m.get(&n)?;
        for (dep, req) in &t.requires {
            let dt = m.get(dep)?;
            if chosen.contains_key(dep) {
                if !satisfies(dt.pin(), req)? {
                    plan.warnings.push(format!(
                        "{n} requires {dep} {req}, but {dep}'s pin is {}",
                        dt.tag
                    ));
                }
                continue;
            }
            let di = &plan.info[dep];
            let have = di.installed.clone();
            if let Some(v) = &have
                && satisfies(v, req)?
            {
                continue;
            }
            if crate::migrate::unmoved(ctx, dep).is_some() {
                plan.warnings.push(format!(
                    "{n} requires {dep} {req}, whose files are still in its old folder; {dep} is left alone"
                ));
                continue;
            }
            let have_text = have
                .map(|v| format!("installed {v}"))
                .unwrap_or_else(|| "not installed".to_string());
            if !di.selected {
                plan.warnings.push(format!(
                    "{n} requires {dep} {req} ({have_text}); {dep} is not selected here, so it is left alone"
                ));
            } else if !satisfies(dt.pin(), req)? {
                plan.warnings.push(format!(
                    "{n} requires {dep} {req} ({have_text}), but {dep}'s pin is {}",
                    dt.tag
                ));
            } else {
                chosen.insert(
                    dep.clone(),
                    vec![format!("required by {n} ({dep} {req}; {have_text})")],
                );
                plan.current.retain(|(c, _)| c != dep);
                queue.push(dep.clone());
            }
        }
    }

    for n in order(m, &chosen.keys().cloned().collect())? {
        let info = &plan.info[&n];
        plan.steps.push(Step {
            tenant: n.clone(),
            upgrade: info.installed.is_some(),
            from: info.installed.clone(),
            to: tag_version(&m.get(&n)?.tag).to_string(),
            reasons: chosen.remove(&n).unwrap_or_default(),
        });
    }
    Ok(plan)
}

/// A topological order of `set` by `requires`, ties broken by `order`.
pub fn order(m: &Manifest, set: &BTreeSet<String>) -> Result<Vec<String>> {
    let mut left: BTreeSet<String> = set.clone();
    let mut out = Vec::new();
    while !left.is_empty() {
        let ready = left
            .iter()
            .filter(|n| {
                m.tenant[*n]
                    .requires
                    .keys()
                    .all(|d| !left.contains(d) || *d == **n)
            })
            .min_by_key(|n| (m.rank(n), (*n).clone()))
            .cloned();
        match ready {
            Some(n) => {
                left.remove(&n);
                out.push(n);
            }
            None => {
                return Err(format!(
                    "klug.toml: `requires` has a cycle among {}",
                    left.into_iter().collect::<Vec<_>>().join(", ")
                ));
            }
        }
    }
    Ok(out)
}
