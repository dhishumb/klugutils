//! `klug backups [list | delete [name...]]`: the archives `klug migrate`
//! made in `<root>/backups/migrate-<date>[-n]/`. Nothing removes them on
//! its own; delete asks about each one.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::util::{Result, date, dir_size, human, tilde};
use crate::{Ctx, flags};

pub struct Backup {
    pub name: String,
    pub path: PathBuf,
    pub bytes: u64,
    /// From the name (`migrate-2026-11-20`), else the folder's mtime.
    pub date: String,
    /// The archives inside (`issei.tar`, ...).
    pub files: Vec<String>,
}

pub fn dir(ctx: &Ctx) -> PathBuf {
    ctx.klug_home.join("backups")
}

/// The backups, oldest first. Only real folders count (a symlink is never
/// followed or deleted).
pub fn list(ctx: &Ctx) -> Result<Vec<Backup>> {
    let d = dir(ctx);
    let Ok(rd) = std::fs::read_dir(&d) else {
        return Ok(Vec::new());
    };
    let mut v = Vec::new();
    for e in rd.flatten() {
        let path = e.path();
        if !path.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            continue;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        let named = name
            .strip_prefix("migrate-")
            .map(|r| r.chars().take(10).collect::<String>())
            .filter(|d| d.len() == 10 && d.as_bytes()[4] == b'-' && d.as_bytes()[7] == b'-');
        let mtime = || {
            path.metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| date(d.as_secs() as i64))
                .unwrap_or_else(|| "?".to_string())
        };
        let mut files: Vec<String> = std::fs::read_dir(&path)
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        files.sort();
        v.push(Backup {
            bytes: dir_size(&path, &[]),
            date: named.unwrap_or_else(mtime),
            files,
            name,
            path,
        });
    }
    v.sort_by(|a, b| (&a.date, &a.name).cmp(&(&b.date, &b.name)));
    Ok(v)
}

fn line(b: &Backup) -> String {
    format!(
        "{}  {}  {}  ({})",
        b.name,
        human(b.bytes),
        b.date,
        if b.files.is_empty() {
            "empty".to_string()
        } else {
            b.files.join(" ")
        }
    )
}

pub fn command(ctx: &Ctx, out: &mut dyn Write, rest: &[String]) -> Result<i32> {
    let w = |e: std::io::Error| e.to_string();
    let (_, args) = flags(rest, &[])?;
    let all = list(ctx)?;
    match args.split_first() {
        None => show(ctx, out, &all),
        Some((cmd, names)) if cmd == "list" && names.is_empty() => show(ctx, out, &all),
        Some((cmd, names)) if cmd == "delete" => {
            let chosen: Vec<&Backup> = if names.is_empty() {
                all.iter().collect()
            } else {
                let mut v = Vec::new();
                for n in names {
                    match all.iter().find(|b| &b.name == n) {
                        Some(b) => v.push(b),
                        None => {
                            return Err(format!(
                                "no backup {n} in {}",
                                tilde(&dir(ctx), &ctx.home)
                            ));
                        }
                    }
                }
                v
            };
            if chosen.is_empty() {
                writeln!(out, "no backups").map_err(w)?;
                return Ok(0);
            }
            delete(ctx, out, &chosen)
        }
        _ => Err("usage: klug backups [list | delete [name...]]".to_string()),
    }
}

fn show(ctx: &Ctx, out: &mut dyn Write, all: &[Backup]) -> Result<i32> {
    let w = |e: std::io::Error| e.to_string();
    if all.is_empty() {
        writeln!(out, "no backups in {}", tilde(&dir(ctx), &ctx.home)).map_err(w)?;
        return Ok(0);
    }
    writeln!(out, "backups in {}:", tilde(&dir(ctx), &ctx.home)).map_err(w)?;
    for b in all {
        writeln!(out, "  {}", line(b)).map_err(w)?;
    }
    let total: u64 = all.iter().map(|b| b.bytes).sum();
    writeln!(
        out,
        "{} backups, {}; `klug backups delete` asks about each",
        all.len(),
        human(total)
    )
    .map_err(w)?;
    Ok(0)
}

/// Lists them, then asks about each: y deletes it, a deletes it and the
/// rest, anything else keeps it.
fn delete(ctx: &Ctx, out: &mut dyn Write, chosen: &[&Backup]) -> Result<i32> {
    let w = |e: std::io::Error| e.to_string();
    writeln!(out, "backups:").map_err(w)?;
    for b in chosen {
        writeln!(out, "  {}", line(b)).map_err(w)?;
    }
    let mut all = false;
    let mut removed = 0;
    for b in chosen {
        if !all {
            let a = ctx
                .ask(
                    out,
                    &format!(
                        "Delete {} ({}, {})? [y/N/a = this and all the rest] ",
                        b.name,
                        human(b.bytes),
                        b.date
                    ),
                )
                .map(|a| a.to_ascii_lowercase());
            match a.as_deref() {
                Some("y" | "yes") => {}
                Some("a" | "all") => all = true,
                None => {
                    writeln!(out, "no answer; kept the rest").map_err(w)?;
                    break;
                }
                _ => {
                    writeln!(out, "  kept {}", b.name).map_err(w)?;
                    continue;
                }
            }
        }
        remove(&b.path)?;
        removed += 1;
        writeln!(out, "  deleted {}", b.name).map_err(w)?;
    }
    writeln!(out, "{removed} of {} deleted", chosen.len()).map_err(w)?;
    Ok(0)
}

pub fn remove(path: &Path) -> Result<()> {
    // list() only returns real folders; check again right before.
    if !path.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return Err(format!("{} is not a folder; not deleted", path.display()));
    }
    std::fs::remove_dir_all(path).map_err(|e| format!("delete {}: {e}", path.display()))
}
