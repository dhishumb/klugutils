//! From what was typed at the gitops question to the project's folder:
//! a folder on disk (or a file in it), a clone of the named repo found
//! on disk, or the repo read through `gh` ([`super::remote`]). Then the
//! project's folder inside: the one named, the top when it holds the
//! values, the one named like the project, or a short list to pick from
//! ([`super::files::find_folder`]).
//!
//! Every failure is one line that says what to type instead; nothing
//! here stores anything. It may call `gh` (seconds), so the TUI runs it
//! on a thread.

use std::path::{Path, PathBuf};

use super::{
    Layout, Read,
    files::{self, Found},
    input::{self, Input, RepoRef},
    remote::{self, Gh},
};

/// What [`resolve`] needs to know about the project and the machine.
#[derive(Clone, Debug)]
pub struct Ctx {
    /// Where a relative path is looked for, in order.
    pub bases: Vec<PathBuf>,
    /// `org/repo`'s host: the project's GitHub's, else github.com.
    pub default_host: String,
    /// The project's names (slug, name, folder, GitHub repo name).
    pub names: Vec<String>,
    /// Folders whose sub-folders may be clones of the gitops repo (the
    /// project's parent, the stored projects' parents, the workspace
    /// folders).
    pub search_dirs: Vec<PathBuf>,
    pub layout: Layout,
}

/// One entry of a pick list: what is shown, and the text that names it
/// exactly (typed into the field, or passed as `--gitops`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub label: String,
    pub input: String,
}

/// Where the project's gitops is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Located {
    /// Nothing typed: no gitops (for now).
    Empty,
    /// A folder on disk; `repo` = the repo it is a clone of, when it was
    /// named by its URL.
    Local {
        dir: PathBuf,
        repo: Option<RepoRef>,
        notes: Vec<String>,
    },
    /// Read through `gh`: `repo.sub` is the project's folder, `read_ref`
    /// the branch read.
    Remote {
        repo: RepoRef,
        read: Read,
        read_ref: String,
    },
    /// Several folders could be it: one is to be picked (`where_`: the
    /// repo or folder they are in).
    Choose {
        where_: String,
        options: Vec<Choice>,
    },
}

/// What resolving `raw` is doing, for the "working" line.
pub fn working_on(raw: &str, ctx: &Ctx) -> String {
    match input::parse(raw, &ctx.bases, &ctx.default_host) {
        Ok(Input::Repo(r)) => format!("reading {} on {}…", r.slug(), r.host),
        Ok(Input::Folder(p)) => format!("looking in {}…", p.display()),
        _ => "looking…".into(),
    }
}

/// The remote URLs in a git config's `[remote "…"]` sections.
fn remote_urls(config: &str) -> Vec<String> {
    crate::projenv::remotes(config)
        .into_iter()
        .map(|(_, u)| u)
        .collect()
}

/// Whether the work tree at `dir` (its own `.git`, not a parent's) has a
/// remote that is `repo`.
fn is_clone_of(dir: &Path, repo: &RepoRef) -> bool {
    let dot = dir.join(".git");
    let config = if dot.is_dir() {
        dot.join("config")
    } else if dot.is_file() {
        match crate::work::git::dirs(dir) {
            Some(d) => d.common_dir.join("config"),
            None => return false,
        }
    } else {
        return false;
    };
    let Ok(text) = std::fs::read_to_string(config) else {
        return false;
    };
    remote_urls(&text)
        .iter()
        .filter_map(|u| input::parse_url(u).ok())
        .any(|r| r.key() == repo.key())
}

/// A clone of `repo` on disk: one of `dirs`, or a folder directly in
/// one, whose git remote is that repo (host, owner, name; any case,
/// with or without `.git`, any URL form).
pub fn find_clone(repo: &RepoRef, dirs: &[PathBuf]) -> Option<PathBuf> {
    let mut seen = std::collections::BTreeSet::new();
    for d in dirs {
        if !seen.insert(d.clone()) {
            continue;
        }
        if is_clone_of(d, repo) {
            return Some(d.clone());
        }
        let Ok(rd) = std::fs::read_dir(d) else {
            continue;
        };
        let mut kids: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .take(2000)
            .collect();
        kids.sort();
        if let Some(c) = kids.into_iter().find(|k| is_clone_of(k, repo)) {
            return Some(c);
        }
    }
    None
}

fn nothing_here(label: &str, layout: &Layout) -> String {
    format!(
        "found no folder holding {} (or {}/) in {label}, {} levels deep: enter the project's own folder (the one with {} and {}/<env>/), or leave it empty to skip for now. Named otherwise? issei settings set gitops-values-files <name> / gitops-envs-folder <name>",
        layout.files_text(),
        layout.envs_dir,
        files::SEARCH_DEPTH,
        layout.values_files.first().cloned().unwrap_or_default(),
        layout.envs_dir,
    )
}

/// A folder on disk (`repo`: the repo it is a clone of).
fn local(
    typed: &Path,
    repo: Option<RepoRef>,
    mut notes: Vec<String>,
    ctx: &Ctx,
) -> Result<Located, String> {
    let mut dir = typed.to_path_buf();
    if !dir.exists() {
        return Err(format!(
            "{}: no such folder (a relative path is taken from {}). For the gitops repo itself type its URL (https://github.com/<org>/<repo>) or <org>/<repo>; or leave it empty to skip for now",
            dir.display(),
            ctx.bases
                .first()
                .map(|b| b.display().to_string())
                .unwrap_or_else(|| ".".into())
        ));
    }
    if dir.is_file() {
        let parent = dir.parent().map(Path::to_path_buf).unwrap_or_default();
        notes.push(format!(
            "{} is a file: its folder {} is used",
            dir.display(),
            parent.display()
        ));
        dir = parent;
    }
    let dir = dir.canonicalize().unwrap_or(dir);
    let f = files::Local::new(&dir);
    match files::find_folder(&f, "", &ctx.names, &ctx.layout) {
        Found::Folder(rel) => Ok(Located::Local {
            dir: if rel.is_empty() { dir } else { dir.join(rel) },
            repo,
            notes,
        }),
        Found::Choose(options) => Ok(Located::Choose {
            where_: dir.display().to_string(),
            options: options
                .into_iter()
                .map(|rel| Choice {
                    input: dir.join(&rel).display().to_string(),
                    label: rel,
                })
                .collect(),
        }),
        Found::Nothing => Err(nothing_here(&dir.display().to_string(), &ctx.layout)),
    }
}

/// Resolve `raw` (what was typed) to the project's gitops.
pub fn resolve(raw: &str, ctx: &Ctx, gh: &dyn Gh) -> Result<Located, String> {
    let repo = match input::parse(raw, &ctx.bases, &ctx.default_host)? {
        Input::Empty => return Ok(Located::Empty),
        Input::Folder(p) => return local(&p, None, Vec::new(), ctx),
        Input::Repo(r) => r,
    };
    // A clone already on disk: read it, offline.
    if let Some(clone) = find_clone(&repo, &ctx.search_dirs) {
        let dir = if repo.sub.is_empty() {
            clone.clone()
        } else {
            clone.join(&repo.sub)
        };
        if !dir.is_dir() {
            return Err(format!(
                "no folder `{}` in your clone of {} at {}: check the path (or pull the clone), or leave it empty to skip for now",
                repo.sub,
                repo.slug(),
                clone.display()
            ));
        }
        let note = format!(
            "{} is read from your clone at {} (as it is on disk: pull it for the latest)",
            repo.slug(),
            clone.display()
        );
        return local(&dir, Some(repo), vec![note], ctx);
    }
    let files = remote::RemoteFiles::open(gh, &repo)?;
    let start = repo.sub.as_str();
    if !start.is_empty() && !files::Files::is_dir(&files, start) {
        return Err(format!(
            "no folder `{start}` in {} ({}); check the path after the repo, or leave it empty to skip for now",
            repo.slug(),
            files.r#ref
        ));
    }
    match files::find_folder(&files, start, &ctx.names, &ctx.layout) {
        Found::Folder(rel) => {
            let read =
                super::read_files(&files, &rel, &ctx.layout).map_err(|e| format!("{e:#}"))?;
            Ok(Located::Remote {
                repo: repo.at(&rel),
                read,
                read_ref: files.r#ref.clone(),
            })
        }
        Found::Choose(options) => Ok(Located::Choose {
            where_: format!("{} ({})", repo.slug(), files.r#ref),
            options: options
                .into_iter()
                .map(|rel| Choice {
                    input: repo.at(&rel).typed(),
                    label: rel,
                })
                .collect(),
        }),
        Found::Nothing => Err(nothing_here(
            &format!("{} ({})", repo.slug(), files.r#ref),
            &ctx.layout,
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::GitopsConfig;
    use crate::gitops::{LayoutOverride, remote::fake::FakeGh};

    fn ctx(base: &Path, names: &[&str], search: Vec<PathBuf>) -> Ctx {
        Ctx {
            bases: vec![base.to_path_buf()],
            default_host: "github.com".into(),
            names: names.iter().map(|s| s.to_string()).collect(),
            search_dirs: search,
            layout: Layout::new(&GitopsConfig::default(), &LayoutOverride::default()),
        }
    }

    fn write(root: &Path, rel: &str, text: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn ops_tree(root: &Path) {
        write(
            root,
            "apps/svc-a/values.yaml",
            "environmentVars: {A: base}\n",
        );
        write(
            root,
            "apps/svc-a/envs/dit/values.yaml",
            "environmentVars: {A: dit}\n",
        );
        write(
            root,
            "apps/svc-b/values.yaml",
            "environmentVars: {B: base}\n",
        );
        write(
            root,
            "apps/svc-b/envs/dit/values.yaml",
            "environmentVars: {B: dit}\n",
        );
    }

    #[test]
    fn a_local_repo_root_a_file_or_a_quoted_path_with_spaces_finds_the_folder() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().canonicalize().unwrap().join("my ops");
        ops_tree(&root);
        let c = ctx(t.path(), &["svc-a"], vec![]);
        let gh = FakeGh::new();
        let want = root.join("apps/svc-a");
        for typed in [
            root.display().to_string(),
            format!("\"{}\"\n", root.display()),
            format!("{}/", root.display()),
            root.display().to_string().replace(' ', "\\ "),
            want.join("values.yaml").display().to_string(),
        ] {
            match resolve(&typed, &c, &gh).unwrap() {
                Located::Local {
                    dir, repo: None, ..
                } => assert_eq!(dir, want, "{typed}"),
                other => panic!("{typed}: {other:?}"),
            }
        }
        // Not named like either: pick one, by its full path.
        let c = ctx(t.path(), &["other"], vec![]);
        match resolve(&root.display().to_string(), &c, &gh).unwrap() {
            Located::Choose { options, .. } => {
                assert_eq!(options.len(), 2);
                assert_eq!(options[0].label, "apps/svc-a");
                assert_eq!(options[0].input, want.display().to_string());
            }
            other => panic!("{other:?}"),
        }
        assert!(gh.calls().is_empty(), "a folder never calls gh");
    }

    #[test]
    fn a_missing_or_empty_folder_says_what_to_type_instead() {
        let t = tempfile::tempdir().unwrap();
        let c = ctx(t.path(), &["svc-a"], vec![]);
        let gh = FakeGh::new();
        let e = resolve("nope/not/here", &c, &gh).unwrap_err();
        assert!(e.contains("no such folder"), "{e}");
        assert!(e.contains("type its URL"), "{e}");
        assert!(e.contains("leave it empty to skip for now"), "{e}");
        std::fs::create_dir_all(t.path().join("empty")).unwrap();
        let e = resolve("empty", &c, &gh).unwrap_err();
        assert!(e.contains("found no folder holding values.yaml"), "{e}");
        assert_eq!(resolve("  ", &c, &gh).unwrap(), Located::Empty);
    }

    #[test]
    fn a_repo_url_prefers_a_clone_on_disk_and_never_calls_gh_then() {
        let t = tempfile::tempdir().unwrap();
        let work = t.path().canonicalize().unwrap();
        let clone = work.join("ops-clone");
        ops_tree(&clone);
        write(
            &clone,
            ".git/config",
            "[remote \"origin\"]\n\turl = git@github.com:Acme/GitOps.git\n",
        );
        let c = ctx(&work, &["svc_a"], vec![work.clone()]);
        let gh = FakeGh::new();
        match resolve("https://github.com/acme/gitops/", &c, &gh).unwrap() {
            Located::Local {
                dir,
                repo: Some(r),
                notes,
            } => {
                assert_eq!(dir, clone.join("apps/svc-a"));
                assert_eq!(r.slug(), "acme/gitops");
                assert!(notes[0].contains("read from your clone"), "{notes:?}");
            }
            other => panic!("{other:?}"),
        }
        // A sub-folder that the clone does not have.
        let e = resolve("https://github.com/acme/gitops#apps/nope", &c, &gh).unwrap_err();
        assert!(e.contains("no folder `apps/nope` in your clone"), "{e}");
        assert!(gh.calls().is_empty());
    }

    #[test]
    fn a_repo_with_no_clone_is_read_through_gh() {
        let t = tempfile::tempdir().unwrap();
        let files = [
            ("apps/svc-a/values.yaml", "environmentVars: {A: base}\n"),
            (
                "apps/svc-a/envs/dit/values.yaml",
                "environmentVars: {A: dit}\n",
            ),
            ("apps/svc-b/values.yaml", "environmentVars: {B: base}\n"),
            (
                "apps/svc-b/envs/dit/values.yaml",
                "environmentVars: {B: dit}\n",
            ),
        ];
        let gh = FakeGh::new().repo("acme", "gitops", &files);
        let c = ctx(t.path(), &["svc-a"], vec![t.path().to_path_buf()]);
        match resolve("acme/gitops", &c, &gh).unwrap() {
            Located::Remote {
                repo,
                read,
                read_ref,
            } => {
                assert_eq!(repo.sub, "apps/svc-a");
                assert_eq!(repo.r#ref, None);
                assert_eq!(read_ref, "main");
                assert_eq!(read.env("dit").unwrap().vars[0].1, "dit");
            }
            other => panic!("{other:?}"),
        }
        // Named like neither: the pick list, each naming its folder.
        let c = ctx(t.path(), &["web"], vec![]);
        match resolve("git@github.com:acme/gitops.git", &c, &gh).unwrap() {
            Located::Choose { where_, options } => {
                assert_eq!(where_, "acme/gitops (main)");
                assert_eq!(
                    options[1].input,
                    "https://github.com/acme/gitops#apps/svc-b"
                );
                // The choice resolves to that folder.
                let again = resolve(&options[1].input, &c, &gh).unwrap();
                assert!(
                    matches!(again, Located::Remote { ref repo, .. } if repo.sub == "apps/svc-b"),
                    "{again:?}"
                );
            }
            other => panic!("{other:?}"),
        }
        let e = resolve(
            "https://github.com/acme/gitops/tree/main/apps/nope",
            &c,
            &gh,
        )
        .unwrap_err();
        assert!(
            e.contains("no folder `apps/nope` in acme/gitops (main)"),
            "{e}"
        );
        let e = resolve("https://github.com/acme/other", &c, &gh).unwrap_err();
        assert!(e.contains("not found, or no access"), "{e}");
        let e = resolve("https://gitlab.com/acme/gitops", &c, &gh).unwrap_err();
        assert!(e.contains("only GitHub repos are read remotely"), "{e}");
    }
}
