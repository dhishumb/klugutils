//! `klug identity create | show | retire`: the one signing certificate,
//! `klugutils-codesign`, and the per-product ones it replaces
//! (docs/plans/klug-migrate.md, Design 3). Everything goes through the probe,
//! so tests fake the keychain and never make a certificate.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;

use crate::keychain::Deleted;
use crate::layout;
use crate::manifest::Manifest;
use crate::registry::Registry;
use crate::util::{Result, tilde};
use crate::{Ctx, flags};

/// The script that makes the certificate (codesign-lib.sh's steps).
pub fn script(ctx: &Ctx) -> PathBuf {
    ctx.repo.join("tools/klug/scripts/identity-create.sh")
}

/// Whether `name` is a valid code-signing identity here.
pub fn exists(ctx: &Ctx, name: &str) -> Result<bool> {
    Ok(ctx
        .probe
        .identities()?
        .iter()
        .any(|(n, valid)| n == name && *valid))
}

/// Makes the one identity when it is missing (one password prompt).
pub fn ensure(ctx: &Ctx, out: &mut dyn Write, m: &Manifest) -> Result<()> {
    let name = m.identity();
    if exists(ctx, &name)? {
        let _ = writeln!(out, "  identity: {name} is there");
        return Ok(());
    }
    if layout::scratch(ctx) {
        return Err("KLUG_SCRATCH=1: klug makes no certificate for a scratch run".to_string());
    }
    let _ = writeln!(
        out,
        "  identity: creating {name} in your login keychain (macOS asks for your password once)"
    );
    let _ = out.flush();
    ctx.probe.create_identity(&name, &script(ctx))?;
    if !exists(ctx, &name)? {
        return Err(format!(
            "{name} was not created as a valid code-signing identity"
        ));
    }
    let _ = writeln!(out, "  identity: {name} created");
    Ok(())
}

/// Which installed binaries and apps each signer signs (by authority).
pub fn signers(ctx: &Ctx, m: &Manifest) -> Result<BTreeMap<String, Vec<String>>> {
    let reg = Registry::open_read(&ctx.klug_home)?;
    let (app_dir, _) = layout::app_dir(ctx, m, &reg);
    let mut by: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for n in m.names() {
        let t = m.get(&n)?;
        for p in t.binaries.iter().chain(&t.apps) {
            let path = layout::path(ctx, p, &app_dir);
            if !path.exists() {
                continue;
            }
            if let Some(sig) = ctx.probe.signature(&path) {
                by.entry(sig).or_default().push(tilde(&path, &ctx.home));
            }
        }
    }
    Ok(by)
}

pub fn command(ctx: &Ctx, out: &mut dyn Write, rest: &[String]) -> Result<i32> {
    let w = |e: std::io::Error| e.to_string();
    let (_, args) = flags(rest, &[])?;
    let m = Manifest::load(&ctx.repo)?;
    let name = m.identity();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["create"] => {
            if ctx.os != "macos" {
                writeln!(out, "klug identity: no code signing on {}", ctx.os).map_err(w)?;
                return Ok(0);
            }
            if layout::scratch(ctx) {
                writeln!(
                    out,
                    "klug identity: KLUG_SCRATCH=1: no certificate for a scratch run (installers sign ad hoc)"
                )
                .map_err(w)?;
                return Ok(1);
            }
            if exists(ctx, &name)? {
                writeln!(out, "{name} already exists").map_err(w)?;
            } else {
                ensure(ctx, out, &m)?;
            }
            // Design 7: codesign may use the key with no dialog. Asks the
            // password only when the key's partition list lacks codesign:.
            crate::grant::identity_key_step(ctx, out, &name);
            Ok(0)
        }
        ["show"] | [] => {
            let ids = ctx.probe.identities()?;
            let state = match ids.iter().find(|(n, _)| *n == name) {
                Some((_, true)) => "present, valid for code signing".to_string(),
                Some((_, false)) => {
                    "present but not trusted for code signing (`klug identity create` fixes it)"
                        .to_string()
                }
                None => "missing (`klug identity create` makes it)".to_string(),
            };
            writeln!(out, "{name}: {state}").map_err(w)?;
            let by = signers(ctx, &m)?;
            let olds: Vec<String> = m
                .old_identities()
                .into_iter()
                .filter(|o| ids.iter().any(|(n, _)| n == o))
                .collect();
            if olds.is_empty() {
                writeln!(out, "old per-product identities: none found").map_err(w)?;
            } else {
                writeln!(out, "old per-product identities found:").map_err(w)?;
                for o in &olds {
                    let using = by
                        .get(o)
                        .map(|v| format!("  (signs {})", v.join(", ")))
                        .unwrap_or_default();
                    writeln!(out, "  {o}{using}").map_err(w)?;
                }
            }
            if let Some(v) = by.get(&name) {
                writeln!(out, "signed with {name}: {}", v.join(", ")).map_err(w)?;
            }
            Ok(0)
        }
        ["retire"] => retire(ctx, out, &m),
        _ => Err("usage: klug identity create | show | retire".to_string()),
    }
}

/// Removes the old per-product identities, after a y/N. It refuses while
/// the one identity is missing or an old one still signs something
/// installed (that product's Keychain item would ask again, or it could
/// not be rebuilt the same way).
fn retire(ctx: &Ctx, out: &mut dyn Write, m: &Manifest) -> Result<i32> {
    let w = |e: std::io::Error| e.to_string();
    let name = m.identity();
    if !exists(ctx, &name)? {
        writeln!(
            out,
            "klug identity retire: {name} is missing; create it and migrate first"
        )
        .map_err(w)?;
        return Ok(1);
    }
    let ids = ctx.probe.identities()?;
    let olds: Vec<String> = m
        .old_identities()
        .into_iter()
        .filter(|o| ids.iter().any(|(n, _)| n == o))
        .collect();
    if olds.is_empty() {
        writeln!(
            out,
            "klug identity retire: no old identities found; nothing to do"
        )
        .map_err(w)?;
        return Ok(0);
    }
    let by = signers(ctx, m)?;
    let busy: Vec<(&String, &Vec<String>)> = olds
        .iter()
        .filter_map(|o| by.get(o).map(|v| (o, v)))
        .collect();
    if !busy.is_empty() {
        writeln!(
            out,
            "klug identity retire: still in use, so nothing is removed:"
        )
        .map_err(w)?;
        for (o, v) in busy {
            writeln!(out, "  {o} signs {}", v.join(", ")).map_err(w)?;
        }
        writeln!(
            out,
            "  `klug migrate` (or `klug update`) re-signs them with {name} first"
        )
        .map_err(w)?;
        return Ok(1);
    }
    writeln!(out, "old identities in your login keychain:").map_err(w)?;
    for o in &olds {
        writeln!(out, "  {o}").map_err(w)?;
    }
    writeln!(
        out,
        "Retire them only once every Mac you use has moved to {name}."
    )
    .map_err(w)?;
    if !ctx.confirm(out, &format!("Remove these {} identities?", olds.len())) {
        writeln!(out, "nothing removed").map_err(w)?;
        return Ok(0);
    }
    let left = remove(out, &olds, &name, &|o| ctx.probe.delete_identity(o))?;
    Ok(if left.is_empty() { 0 } else { 1 })
}

/// Removes each of the old identities `olds` (its private key and
/// certificate, dialogs off), saying what happened to each; never `keep`,
/// the one identity. `retire` and `klug cleanup` both remove through this.
/// Returns the ones not removed, with why.
pub fn remove(
    out: &mut dyn Write,
    olds: &[String],
    keep: &str,
    delete: &dyn Fn(&str) -> Deleted,
) -> Result<Vec<(String, Deleted)>> {
    let w = |e: std::io::Error| e.to_string();
    let mut left = Vec::new();
    for o in olds {
        let d = if o == keep {
            Deleted::Failed(format!("{keep} is the one identity; never removed"))
        } else {
            delete(o)
        };
        match &d {
            Deleted::Done => writeln!(out, "  removed {o}").map_err(w)?,
            Deleted::Refused(e) | Deleted::Failed(e) => {
                writeln!(out, "  could not remove {o}: {e}").map_err(w)?
            }
        }
        if d != Deleted::Done {
            left.push((o.clone(), d));
        }
    }
    Ok(left)
}
