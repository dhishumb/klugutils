//! `kludge notes import <dir> [--category-from-path] [--dry-run]` - a
//! folder of markdown (a OneNote export, an Obsidian vault) into the
//! Notes tab, with a per-file report. The import itself is
//! `kludge_tab_notes::import_dir` (the tab's `I` runs the same code).
//!
//! It writes the store directly, server or not: LanceDB takes concurrent
//! writers, and the notes need no server-side reload beyond the Notes
//! list's `R` (each session reads the table when it lists it). Embedding
//! uses `[router.embeddings]` here, in this process.

use std::path::PathBuf;
use std::sync::Arc;

use color_eyre::eyre::eyre;
use kludge_storage::LanceStore;
use kludge_tab_notes::{ImportOptions, NoteStore, import_dir};

/// Run `kludge notes <args>`.
pub fn run(rt: tokio::runtime::Handle, args: &[String]) -> color_eyre::Result<()> {
    match args.first().map(String::as_str) {
        None | Some("--help") | Some("-h") | Some("help") => {
            print_help();
            Ok(())
        }
        Some("import") => {
            let (dir, opts) = parse_import(&args[1..])?;
            import(rt, &dir, &opts)
        }
        Some(other) => {
            print_help();
            Err(eyre!("notes: unknown subcommand `{other}` - see above"))
        }
    }
}

fn import(
    rt: tokio::runtime::Handle,
    dir: &std::path::Path,
    opts: &ImportOptions,
) -> color_eyre::Result<()> {
    let (config, warning) = crate::config_cmd::cli_config(rt.clone())?;
    if let Some(w) = warning {
        eprintln!("kludge: {w}");
    }
    let lance =
        Arc::new(LanceStore::open_default(rt.clone()).map_err(|e| eyre!("lance open: {e}"))?);
    let embedder = Arc::new(kludge_agents::embeddings::EmbeddingClient::new(
        config.router.embeddings.clone(),
    ));
    let store = NoteStore::new(lance.clone(), lance, embedder, rt);
    let rep = import_dir(&store, dir, opts).map_err(|e| eyre!("notes import: {e}"))?;
    for l in rep.lines() {
        eprintln!("  {l}");
    }
    eprintln!("{}", rep.summary());
    if !opts.dry_run
        && crate::server::server_running()
        && !(rep.added.is_empty() && rep.updated.is_empty())
    {
        eprintln!("A server is running: R in the Notes list shows the new notes.");
    }
    Ok(())
}

/// `<dir> [--category-from-path] [--dry-run]`, the dir made absolute
/// against this process's cwd (the server's is not the user's).
fn parse_import(args: &[String]) -> color_eyre::Result<(PathBuf, ImportOptions)> {
    let mut dir = None;
    let mut opts = ImportOptions::default();
    for a in args {
        match a.as_str() {
            "--category-from-path" => opts.category_from_path = true,
            "--dry-run" | "-n" => opts.dry_run = true,
            s if s.starts_with('-') => return Err(eyre!("notes import: unknown flag `{s}`")),
            s if dir.is_none() => dir = Some(PathBuf::from(s)),
            s => return Err(eyre!("notes import: one folder only (also got `{s}`)")),
        }
    }
    let dir = dir.ok_or_else(|| eyre!("notes import: needs a folder"))?;
    let dir = if dir.is_absolute() {
        dir
    } else {
        std::env::current_dir()?.join(dir)
    };
    if !dir.is_dir() {
        return Err(eyre!("notes import: {} is not a folder", dir.display()));
    }
    Ok((dir, opts))
}

fn print_help() {
    eprintln!(
        "kludge notes - the Notes tab from the command line\n\
         \n\
         USAGE:\n  \
             kludge notes import <dir> [--category-from-path] [--dry-run]\n      \
                 Every .md / .markdown / .txt under <dir> (hidden entries skipped)\n      \
                 becomes a note: the title from front matter, else the first `# `\n      \
                 heading, else the file name; tags / category / pinned from front\n      \
                 matter (--category-from-path: a note without one takes its folder\n      \
                 path, a/b/c); images referenced by a relative path are attached;\n      \
                 [[links]] are kept; created / updated come from the file times.\n      \
                 A re-import updates the notes from the same files (never a second\n      \
                 copy) and skips unchanged ones. --dry-run reports, writes nothing.\n\
         \n\
         The report: `+` added, `~` updated, `-` skipped (with the reason), `!` a\n\
         warning (an image not found), then a summary line. The Notes list's `I`\n\
         runs the same import (with the category from the folder path)."
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_args_parse() {
        let dir = std::env::temp_dir();
        let d = dir.to_string_lossy().into_owned();
        let (p, o) =
            parse_import(&[d.clone(), "--category-from-path".into(), "--dry-run".into()]).unwrap();
        assert_eq!(p, dir);
        assert!(o.category_from_path && o.dry_run);
        let (_, o) = parse_import(std::slice::from_ref(&d)).unwrap();
        assert!(!o.category_from_path && !o.dry_run);
        assert!(parse_import(&[]).is_err());
        assert!(parse_import(&[d.clone(), "--bad".into()]).is_err());
        assert!(parse_import(&[d.clone(), d]).is_err());
        assert!(parse_import(&["/no/such/kludge/dir".into()]).is_err());
    }
}
