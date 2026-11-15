//! `klug sync <t> <tag>`: pulls a tenant's newer tag into the mirror.

use std::io::Write;

use crate::Ctx;
use crate::live::git;
use crate::manifest::{Manifest, set_tag};
use crate::util::Result;

pub fn sync(ctx: &Ctx, out: &mut dyn Write, name: &str, tag: &str) -> Result<i32> {
    let w = |e: std::io::Error| e.to_string();
    let m = Manifest::load(&ctx.repo)?;
    let t = m.get(name)?;
    let dirty = git(ctx, &["status", "--porcelain"])?;
    if !dirty.is_empty() {
        writeln!(
            out,
            "klug sync: the working tree has changes; commit or stash them first:\n{dirty}"
        )
        .map_err(w)?;
        return Ok(1);
    }
    let prefix = format!("products/{name}");
    writeln!(
        out,
        "git subtree pull --prefix {prefix} {} {tag}",
        t.upstream
    )
    .map_err(w)?;
    let mut cmd = std::process::Command::new("git");
    cmd.current_dir(&ctx.repo)
        .args([
            "subtree",
            "pull",
            "--prefix",
            &prefix,
            &t.upstream,
            tag,
            "-m",
            &format!("klug sync {name} {tag}"),
        ])
        // The mirror guard (scripts/hooks/pre-commit) lets this through.
        .env("KLUG_SYNC", "1");
    ctx.child_env(&mut cmd);
    let o = cmd.output().map_err(|e| format!("git subtree: {e}"))?;
    out.write_all(&o.stdout).map_err(w)?;
    out.write_all(&o.stderr).map_err(w)?;
    if !o.status.success() {
        writeln!(
            out,
            "klug sync: git subtree pull failed; klug.toml is unchanged"
        )
        .map_err(w)?;
        return Ok(1);
    }
    if t.tag != tag {
        let path = ctx.repo.join("klug.toml");
        let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        std::fs::write(&path, set_tag(&text, name, tag)?).map_err(|e| e.to_string())?;
        // Committed by path, so nothing else is swept in.
        git(
            ctx,
            &[
                "commit",
                "-m",
                &format!("klug.toml: {name} pinned at {tag}"),
                "--",
                "klug.toml",
            ],
        )?;
        writeln!(out, "klug.toml: {name} {} -> {tag}", t.tag).map_err(w)?;
    }
    writeln!(out, "klug sync: {name} at {tag}").map_err(w)?;
    Ok(0)
}
