//! Fetching and diffing for the review view: the file listing (one
//! `git diff --raw --numstat` call), blob / work-tree texts, the
//! in-process `similar` diff, syntax colour, and the unified patches
//! that stage a hunk or a line selection. Everything here runs on the
//! tab's worker; the UI only merges the results in `poll`.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use super::ReviewTarget;
use super::model::{BlobKey, FileDiff, FileEntry, Highlight, Lru, Run, Side, Tag};
use crate::git::cmd as gitcmd;

/// The empty tree: the "parent" of a root commit.
pub const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
/// Entries each cache holds.
pub const CACHE_CAP: usize = 64;
/// Sides bigger than this are shown uncoloured.
pub const HIGHLIGHT_MAX_BYTES: usize = 512 * 1024;

/// A fetched file list, plus the viewed marks when they were loaded
/// from the store and the resolved `(base, head)` for a PR.
#[derive(Debug)]
pub struct Listing {
    pub files: Vec<FileEntry>,
    pub viewed: Option<HashSet<String>>,
    pub range: Option<(String, String)>,
}

/// Per-tab caches shared with the worker: diffs by `(old, new)` blob
/// key and highlights by blob key, 64 entries each (LRU).
pub struct Caches {
    pub diffs: Mutex<Lru<(BlobKey, BlobKey), Arc<FileDiff>>>,
    pub hl: Mutex<Lru<BlobKey, Arc<Highlight>>>,
}

impl Caches {
    /// Empty caches of [`CACHE_CAP`] entries.
    pub fn new() -> Self {
        Self {
            diffs: Mutex::new(Lru::new(CACHE_CAP)),
            hl: Mutex::new(Lru::new(CACHE_CAP)),
        }
    }

    /// Drop every cached diff and highlight (rebuilt on next use).
    pub fn clear(&self) {
        self.diffs.lock().unwrap_or_else(|e| e.into_inner()).clear();
        self.hl.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
}

impl Default for Caches {
    fn default() -> Self {
        Self::new()
    }
}

/// `(added, deleted, binary, path, old path)` from one numstat line.
pub type NumstatLine = (Option<u32>, Option<u32>, bool, String, Option<String>);

/// One `numstat` line: `(added, deleted, binary, path, old path)`.
/// Binary files report `-\t-`; renames spell the path `old => new`
/// or `dir/{old => new}/rest`.
pub fn parse_numstat_line(line: &str) -> Option<NumstatLine> {
    let mut it = line.splitn(3, '\t');
    let a = it.next()?;
    let d = it.next()?;
    let p = it.next()?;
    let binary = a == "-" && d == "-";
    let (added, deleted) = if binary {
        (None, None)
    } else {
        (Some(a.parse().ok()?), Some(d.parse().ok()?))
    };
    let (old, new) = split_rename(p);
    Some((added, deleted, binary, new, old))
}

fn split_rename(p: &str) -> (Option<String>, String) {
    if let (Some(l), Some(r)) = (p.find('{'), p.rfind('}'))
        && l < r
        && let Some((a, b)) = p[l + 1..r].split_once(" => ")
    {
        let (pre, post) = (&p[..l], &p[r + 1..]);
        let join = |mid: &str| format!("{pre}{mid}{post}").replace("//", "/");
        return (Some(join(a)), join(b));
    }
    match p.split_once(" => ") {
        Some((a, b)) => (Some(a.to_string()), b.to_string()),
        None => (None, p.to_string()),
    }
}

fn is_zero_oid(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b == b'0')
}

/// Parse `git diff --raw --numstat` output into entries. Raw lines
/// (`:old new oid oid STATUS\tpath[\tpath]`) carry status and blob ids;
/// numstat lines follow in the same order and carry the counts.
pub fn parse_listing(text: &str) -> Vec<FileEntry> {
    let mut out: Vec<FileEntry> = Vec::new();
    let mut counts = Vec::new();
    for line in text.lines() {
        if let Some(raw) = line.strip_prefix(':') {
            let mut parts = raw.split('\t');
            let meta: Vec<&str> = parts.next().unwrap_or("").split_whitespace().collect();
            if meta.len() < 5 {
                continue;
            }
            let status = meta[4].chars().next().unwrap_or('M');
            let paths: Vec<&str> = parts.collect();
            let (old_path, path) = match (status, paths.as_slice()) {
                ('R' | 'C', [a, b, ..]) => (Some(a.to_string()), b.to_string()),
                (_, [a, ..]) => (None, a.to_string()),
                _ => continue,
            };
            let old = if is_zero_oid(meta[2]) || status == 'A' {
                Side::Empty
            } else {
                Side::Blob(meta[2].to_string())
            };
            let new = if status == 'D' {
                Side::Empty
            } else if is_zero_oid(meta[3]) {
                Side::Worktree(path.clone())
            } else {
                Side::Blob(meta[3].to_string())
            };
            out.push(FileEntry {
                status,
                path,
                old_path,
                added: None,
                deleted: None,
                binary: false,
                old,
                new,
                old_mode: meta[0].to_string(),
                new_mode: meta[1].to_string(),
            });
        } else if let Some(c) = parse_numstat_line(line) {
            counts.push(c);
        }
    }
    let raw_len = out.len();
    for (i, (a, d, bin, path, old)) in counts.into_iter().enumerate() {
        let slot = if i < raw_len && out[i].path == path {
            Some(i)
        } else {
            out.iter().position(|e| e.path == path)
        };
        match slot {
            Some(j) => {
                out[j].added = a;
                out[j].deleted = d;
                out[j].binary = bin;
            }
            None if raw_len == 0 => out.push(FileEntry {
                status: if old.is_some() { 'R' } else { 'M' },
                path,
                old_path: old,
                added: a,
                deleted: d,
                binary: bin,
                old: Side::Empty,
                new: Side::Empty,
                old_mode: "100644".into(),
                new_mode: "100644".into(),
            }),
            None => {}
        }
    }
    out
}

/// The revision arguments `git diff` needs to list `target`.
pub async fn listing_args(repo: &Path, target: &ReviewTarget) -> Vec<String> {
    match target {
        ReviewTarget::Worktree { staged: false } => Vec::new(),
        ReviewTarget::Worktree { staged: true } => vec!["--cached".into()],
        ReviewTarget::Commit(sha) => {
            let parent = format!("{sha}^");
            let base = if gitcmd::rev_ok(repo, &parent).await {
                parent
            } else {
                EMPTY_TREE.into()
            };
            vec![base, sha.clone()]
        }
        ReviewTarget::Range { base, head, .. } => vec![base.clone(), head.clone()],
        ReviewTarget::Stash(i) => vec![format!("stash@{{{i}}}^1"), format!("stash@{{{i}}}")],
        // Listed by `conflict_list`, not `git diff --raw`.
        ReviewTarget::Conflicts => Vec::new(),
    }
}

/// The conflicts review's entry for `path`: status `U`, both sides the
/// work-tree file (ours / theirs), counts from its blocks (`+theirs
/// -ours` lines; unknown when it can't be read).
pub async fn conflict_entry(repo: &Path, path: &str) -> FileEntry {
    let counts = tokio::fs::read(repo.join(path)).await.ok().map(|b| {
        let p = crate::conflict::parse(&String::from_utf8_lossy(&b));
        p.parts
            .iter()
            .fold((0u32, 0u32), |(a, d), part| match part {
                crate::conflict::Part::Block(b) => {
                    (a + b.theirs.len() as u32, d + b.ours.len() as u32)
                }
                crate::conflict::Part::Text(_) => (a, d),
            })
    });
    FileEntry {
        status: 'U',
        path: path.to_string(),
        old_path: None,
        added: counts.map(|c| c.0),
        deleted: counts.map(|c| c.1),
        binary: false,
        old: Side::Conflict {
            path: path.to_string(),
            theirs: false,
        },
        new: Side::Conflict {
            path: path.to_string(),
            theirs: true,
        },
        old_mode: "100644".into(),
        new_mode: "100644".into(),
    }
}

/// The unmerged files (`git diff --name-only --diff-filter=U`), each a
/// [`conflict_entry`].
async fn conflict_list(repo: &Path) -> Result<Vec<FileEntry>, String> {
    let out = crate::ops::run(
        repo,
        &crate::ops::argv(&[
            "-c",
            "core.quotePath=false",
            "diff",
            "--name-only",
            "--diff-filter=U",
        ]),
        &[],
    )
    .await?;
    let mut seen = HashSet::new();
    let mut files = Vec::new();
    for path in out.lines().filter(|l| !l.is_empty()) {
        if seen.insert(path) {
            files.push(conflict_entry(repo, path).await);
        }
    }
    Ok(files)
}

/// List the files `target` changes. Unstaged work-tree reviews also
/// list untracked files (counted once diffed).
pub async fn list(repo: &Path, target: &ReviewTarget) -> Result<Vec<FileEntry>, String> {
    if *target == ReviewTarget::Conflicts {
        return conflict_list(repo).await;
    }
    let args = listing_args(repo, target).await;
    let mut files = parse_listing(&gitcmd::numstat(repo, &args).await?);
    if matches!(target, ReviewTarget::Worktree { staged: false }) {
        for path in gitcmd::untracked(repo).await? {
            files.push(FileEntry {
                status: '?',
                new: Side::Worktree(path.clone()),
                path,
                old_path: None,
                added: None,
                deleted: None,
                binary: false,
                old: Side::Empty,
                old_mode: "000000".into(),
                new_mode: "100644".into(),
            });
        }
    }
    Ok(files)
}

/// Re-list one file of a work-tree target (after staging changed its
/// index blob). `None` when it no longer differs.
pub async fn relist(
    repo: &Path,
    target: &ReviewTarget,
    entry: &FileEntry,
) -> Result<Option<FileEntry>, String> {
    let mut args = listing_args(repo, target).await;
    args.push("--".into());
    args.push(entry.path.clone());
    let mut files = parse_listing(&gitcmd::numstat(repo, &args).await?);
    if files.is_empty() && entry.status == '?' {
        return Ok(Some(entry.clone()));
    }
    Ok(files.drain(..).find(|e| e.path == entry.path))
}

/// A work-tree file's `(mtime in ns, length)`; zeros when it is gone.
async fn work_meta(repo: &Path, p: &str) -> (u128, u64) {
    match tokio::fs::metadata(repo.join(p)).await {
        Ok(m) => (
            m.modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos()),
            m.len(),
        ),
        Err(_) => (0, 0),
    }
}

async fn blob_key(repo: &Path, side: &Side) -> BlobKey {
    match side {
        Side::Empty => BlobKey::Empty,
        Side::Blob(o) => BlobKey::Oid(o.clone()),
        Side::Worktree(p) => {
            let (mtime_ns, len) = work_meta(repo, p).await;
            BlobKey::Work {
                path: p.clone(),
                mtime_ns,
                len,
            }
        }
        Side::Conflict { path, theirs } => {
            let (mtime_ns, len) = work_meta(repo, path).await;
            BlobKey::Conflict {
                path: path.clone(),
                mtime_ns,
                len,
                theirs: *theirs,
            }
        }
    }
}

/// A conflicted file's diff: ours (old) vs theirs (new), built from the
/// work-tree file's blocks. Never cached: the file is read each time,
/// so a resolve or a hand edit shows at once.
fn conflict_diff(bytes: &[u8]) -> FileDiff {
    if looks_binary(bytes) {
        return FileDiff::binary();
    }
    let sides = crate::conflict::parse(&String::from_utf8_lossy(bytes)).sides();
    let mut d = FileDiff::compute(Arc::from(sides.ours), Arc::from(sides.theirs));
    d.conflict = Some(Arc::new(sides.info));
    d
}

fn looks_binary(b: &[u8]) -> bool {
    b[..b.len().min(8000)].contains(&0)
}

/// Diff the given files (uncoloured; see [`highlight`]). Hits in the
/// diff cache skip the fetch; misses read every blob in one
/// `git cat-file --batch` and diff on a blocking thread.
pub async fn load_diffs(
    repo: PathBuf,
    jobs: Vec<(usize, FileEntry)>,
    caches: Arc<Caches>,
) -> Vec<(usize, Result<Arc<FileDiff>, String>)> {
    let mut out = Vec::new();
    let mut misses = Vec::new();
    let mut conflicts = Vec::new();
    for (idx, e) in jobs {
        if e.binary {
            out.push((idx, Ok(Arc::new(FileDiff::binary()))));
            continue;
        }
        if let Side::Conflict { path, .. } = &e.old {
            conflicts.push((idx, path.clone()));
            continue;
        }
        let key = (blob_key(&repo, &e.old).await, blob_key(&repo, &e.new).await);
        let hit = caches
            .diffs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&key);
        match hit {
            Some(d) => out.push((idx, Ok(d))),
            None => misses.push((idx, e, key)),
        }
    }
    for (idx, path) in conflicts {
        let r = match tokio::fs::read(repo.join(&path)).await {
            Ok(b) => tokio::task::spawn_blocking(move || Arc::new(conflict_diff(&b)))
                .await
                .map_err(|e| format!("diff {path}: {e}")),
            Err(err) => Err(format!("read {path}: {err}")),
        };
        out.push((idx, r));
    }
    if misses.is_empty() {
        return out;
    }
    let mut oids = Vec::new();
    for (_, e, _) in &misses {
        for s in [&e.old, &e.new] {
            if let Side::Blob(o) = s {
                oids.push(o.clone());
            }
        }
    }
    let blobs = match gitcmd::show_blobs(&repo, &oids).await {
        Ok(b) => b,
        Err(err) => {
            out.extend(misses.into_iter().map(|(i, _, _)| (i, Err(err.clone()))));
            return out;
        }
    };
    let mut blobs = blobs.into_iter();
    let mut texts = Vec::new();
    for (idx, e, key) in misses {
        let mut pair = Vec::with_capacity(2);
        for s in [&e.old, &e.new] {
            pair.push(match s {
                Side::Empty => Ok(Vec::new()),
                Side::Blob(o) => blobs
                    .next()
                    .flatten()
                    .ok_or_else(|| format!("missing blob {o}")),
                Side::Worktree(p) => tokio::fs::read(repo.join(p))
                    .await
                    .map_err(|err| format!("read {p}: {err}")),
                // Diffed by `conflict_diff` before the cache.
                Side::Conflict { path, .. } => Err(format!("{path}: a conflict side")),
            });
        }
        let new = pair.pop().expect("two sides");
        let old = pair.pop().expect("two sides");
        texts.push((idx, key, old, new));
    }
    let computed = tokio::task::spawn_blocking(move || {
        texts
            .into_iter()
            .map(|(idx, key, old, new)| {
                let r = match (old, new) {
                    (Ok(a), Ok(b)) => {
                        let d = if looks_binary(&a) || looks_binary(&b) {
                            FileDiff::binary()
                        } else {
                            FileDiff::compute(
                                Arc::from(String::from_utf8_lossy(&a).as_ref()),
                                Arc::from(String::from_utf8_lossy(&b).as_ref()),
                            )
                        };
                        Ok((key, Arc::new(d)))
                    }
                    (Err(e), _) | (_, Err(e)) => Err(e),
                };
                (idx, r)
            })
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    let mut cache = caches.diffs.lock().unwrap_or_else(|p| p.into_inner());
    for (idx, r) in computed {
        match r {
            Ok((key, d)) => {
                cache.put(key, d.clone());
                out.push((idx, Ok(d)));
            }
            Err(e) => out.push((idx, Err(e))),
        }
    }
    out
}

/// Colour already-computed diffs: each side highlighted once per blob
/// (cached), then the diff cache entry is replaced by the coloured one.
pub async fn highlight(
    repo: PathBuf,
    jobs: Vec<(usize, FileEntry, Arc<FileDiff>)>,
    caches: Arc<Caches>,
) -> Vec<(usize, Result<Arc<FileDiff>, String>)> {
    let mut keyed = Vec::new();
    for (idx, e, d) in jobs {
        let key = (blob_key(&repo, &e.old).await, blob_key(&repo, &e.new).await);
        keyed.push((idx, e, d, key));
    }
    tokio::task::spawn_blocking(move || {
        keyed
            .into_iter()
            .map(|(idx, e, d, key)| {
                let side =
                    |k: &BlobKey, t: &super::model::Text, path: &str| -> Option<Arc<Highlight>> {
                        if t.src.len() > HIGHLIGHT_MAX_BYTES || t.is_empty() {
                            return None;
                        }
                        if let Some(h) = caches.hl.lock().unwrap_or_else(|p| p.into_inner()).get(k)
                        {
                            return Some(h);
                        }
                        let h = Arc::new(Highlight::build(t, path));
                        caches
                            .hl
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .put(k.clone(), h.clone());
                        Some(h)
                    };
                let old_path = e.old_path.as_deref().unwrap_or(&e.path);
                let oh = side(&key.0, &d.old, old_path);
                let nh = side(&key.1, &d.new, &e.path);
                let colored = Arc::new(d.with_highlight(oh, nh));
                caches
                    .diffs
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .put(key, colored.clone());
                (idx, Ok(colored))
            })
            .collect()
    })
    .await
    .unwrap_or_default()
}

/// A row picked for a partial stage: `(run, tag, k)` as in `RowKind::Line`.
pub type RowSel = HashSet<(usize, Tag, u32)>;

/// A unified patch for hunk `h` of `d`, or for just the rows in `sel`
/// within it. Forward patches apply to the index as the old side
/// (`git apply --cached`); `reverse` ones are built against the new
/// side for `git apply --cached --reverse` (unstaging). Unselected
/// removals become context going forward and vanish in reverse;
/// unselected additions do the opposite.
pub fn hunk_patch(
    e: &FileEntry,
    d: &FileDiff,
    h: usize,
    sel: Option<&RowSel>,
    reverse: bool,
) -> Result<String, String> {
    if d.binary || e.binary {
        return Err("binary file - stage it from the Status pane".into());
    }
    if e.old_path.is_some() {
        return Err("renamed file - stage it from the Status pane".into());
    }
    let hunk = d.hunks.get(h).ok_or("no hunk under the cursor")?;
    let pick = |run: usize, tag: Tag, k: u32| sel.is_none_or(|s| s.contains(&(run, tag, k)));
    // (prefix, text, missing newline)
    let mut body: Vec<(char, &str, bool)> = Vec::new();
    let ctx_old = |o: u32| (' ', d.old.raw(o), d.old.missing_newline(o));
    if let Some(Run::Equal { old, len, .. }) = hunk.first_run.checked_sub(1).map(|p| d.runs[p]) {
        let c = len.min(super::model::CONTEXT);
        for o in old + len - c..old + len {
            body.push(ctx_old(o));
        }
    }
    let mut changed = false;
    for ri in hunk.first_run..=hunk.last_run {
        match d.runs[ri] {
            Run::Equal { old, len, .. } => {
                for o in old..old + len {
                    body.push(ctx_old(o));
                }
            }
            Run::Change {
                old,
                old_len,
                new,
                new_len,
            } => {
                // A partial selection interleaves the pairs (removed k,
                // added k) so a staged `b -> B` lands where `b` was, not
                // after the unselected lines kept as context.
                let order: Vec<(Tag, u32)> = if sel.is_some() {
                    (0..old_len.max(new_len))
                        .flat_map(|k| [(Tag::Del, k), (Tag::Add, k)])
                        .filter(|&(t, k)| {
                            if t == Tag::Del {
                                k < old_len
                            } else {
                                k < new_len
                            }
                        })
                        .collect()
                } else {
                    (0..old_len)
                        .map(|k| (Tag::Del, k))
                        .chain((0..new_len).map(|k| (Tag::Add, k)))
                        .collect()
                };
                for (tag, k) in order {
                    let (line, prefix, keep_as_ctx) = if tag == Tag::Del {
                        (
                            (d.old.raw(old + k), d.old.missing_newline(old + k)),
                            '-',
                            !reverse,
                        )
                    } else {
                        (
                            (d.new.raw(new + k), d.new.missing_newline(new + k)),
                            '+',
                            reverse,
                        )
                    };
                    if pick(ri, tag, k) {
                        changed = true;
                        body.push((prefix, line.0, line.1));
                    } else if keep_as_ctx {
                        body.push((' ', line.0, line.1));
                    }
                }
            }
        }
    }
    if let Some(Run::Equal { old, len, .. }) = d.runs.get(hunk.last_run + 1).copied() {
        for o in old..old + len.min(super::model::CONTEXT) {
            body.push(ctx_old(o));
        }
    }
    if !changed {
        return Err("nothing selected to stage".into());
    }
    let old_len = body.iter().filter(|l| l.0 != '+').count() as u32;
    let new_len = body.iter().filter(|l| l.0 != '-').count() as u32;
    // One hunk applied alone: both sides start where the side being
    // patched (index = old going forward, new in reverse) has it.
    let start = if reverse {
        hunk.new_start
    } else {
        hunk.old_start
    };
    let num = |len: u32| if len == 0 { start } else { start + 1 };
    let (a, b) = (
        if matches!(e.old, Side::Empty) {
            "/dev/null".to_string()
        } else {
            format!("a/{}", e.path)
        },
        if matches!(e.new, Side::Empty) {
            "/dev/null".to_string()
        } else {
            format!("b/{}", e.path)
        },
    );
    let mut p = format!("diff --git a/{0} b/{0}\n", e.path);
    if matches!(e.old, Side::Empty) {
        p.push_str(&format!("new file mode {}\n", e.new_mode));
    } else if matches!(e.new, Side::Empty) {
        p.push_str(&format!("deleted file mode {}\n", e.old_mode));
    }
    p.push_str(&format!("--- {a}\n+++ {b}\n"));
    p.push_str(&format!(
        "@@ -{},{} +{},{} @@\n",
        num(old_len),
        old_len,
        num(new_len),
        new_len
    ));
    for (c, text, missing) in body {
        p.push(c);
        p.push_str(text);
        if missing {
            p.push_str("\n\\ No newline at end of file\n");
        }
    }
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::review::model::{Document, RowKind};

    // 4. Numstat -> file list.
    #[test]
    fn numstat_lines_parse_counts_binary_and_renames() {
        assert_eq!(
            parse_numstat_line("3\t1\tsrc/a.rs"),
            Some((Some(3), Some(1), false, "src/a.rs".into(), None))
        );
        assert_eq!(
            parse_numstat_line("-\t-\timg.png"),
            Some((None, None, true, "img.png".into(), None))
        );
        assert_eq!(
            parse_numstat_line("2\t0\tsrc/{old.rs => new.rs}"),
            Some((
                Some(2),
                Some(0),
                false,
                "src/new.rs".into(),
                Some("src/old.rs".into())
            ))
        );
        assert_eq!(
            parse_numstat_line("0\t0\ta.txt => b.txt"),
            Some((
                Some(0),
                Some(0),
                false,
                "b.txt".into(),
                Some("a.txt".into())
            ))
        );
    }

    #[test]
    fn raw_plus_numstat_listing_builds_entries() {
        let oid = |c: char| c.to_string().repeat(40);
        let z = oid('0');
        let text = format!(
            ":100644 100644 {a} {b} M\tsrc/a.rs\n\
             :000000 100644 {z} {c} A\timg.png\n\
             :100644 100644 {d} {e} R090\tsrc/old.rs\tsrc/new.rs\n\
             :100644 100644 {f} {z} M\twork.txt\n\
             3\t1\tsrc/a.rs\n\
             -\t-\timg.png\n\
             2\t0\tsrc/{{old.rs => new.rs}}\n\
             1\t1\twork.txt\n",
            a = oid('a'),
            b = oid('b'),
            c = oid('c'),
            d = oid('d'),
            e = oid('e'),
            f = oid('f'),
        );
        let l = parse_listing(&text);
        assert_eq!(l.len(), 4);
        assert_eq!(
            (l[0].status, l[0].added, l[0].deleted),
            ('M', Some(3), Some(1))
        );
        assert_eq!(l[0].old, Side::Blob(oid('a')));
        assert!(l[1].binary && l[1].old == Side::Empty);
        assert_eq!(l[2].status, 'R');
        assert_eq!(l[2].path, "src/new.rs");
        assert_eq!(l[2].old_path.as_deref(), Some("src/old.rs"));
        assert_eq!(l[2].added, Some(2));
        assert_eq!(l[3].new, Side::Worktree("work.txt".into()));
    }

    // 5. Staging patches, applied in a real repo.
    fn git(dir: &Path, args: &[&str]) -> Option<String> {
        let out = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    }

    fn apply(dir: &Path, patch: &str, extra: &[&str]) -> bool {
        use std::io::Write;
        let mut c = std::process::Command::new("git")
            .args(["apply", "--cached"])
            .args(extra)
            .current_dir(dir)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        c.stdin.take().unwrap().write_all(patch.as_bytes()).unwrap();
        c.wait().unwrap().success()
    }

    fn lines(n: u32, changed: &[u32]) -> String {
        (1..=n)
            .map(|i| {
                if changed.contains(&i) {
                    format!("new {i}\n")
                } else {
                    format!("line {i}\n")
                }
            })
            .collect()
    }

    fn entry(path: &str) -> FileEntry {
        FileEntry {
            status: 'M',
            path: path.into(),
            old_path: None,
            added: None,
            deleted: None,
            binary: false,
            old: Side::Blob("x".into()),
            new: Side::Worktree(path.into()),
            old_mode: "100644".into(),
            new_mode: "100644".into(),
        }
    }

    #[test]
    fn hunk_two_of_three_stages_alone_and_reverses() {
        let dir = std::env::temp_dir().join(format!("kludge-review-patch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        if git(&dir, &["init", "-q"]).is_none() {
            return; // no git: skip
        }
        let old = lines(100, &[]);
        let new = lines(100, &[10, 50, 90]);
        std::fs::write(dir.join("f.txt"), &old).unwrap();
        git(&dir, &["add", "f.txt"]).unwrap();
        git(&dir, &["commit", "-q", "-m", "base"]).unwrap();
        std::fs::write(dir.join("f.txt"), &new).unwrap();

        let d = FileDiff::compute(Arc::from(old.as_str()), Arc::from(new.as_str()));
        assert_eq!(d.hunks.len(), 3);
        let e = entry("f.txt");
        let p = hunk_patch(&e, &d, 1, None, false).unwrap();
        assert!(apply(&dir, &p, &["--check"]), "patch:\n{p}");
        assert!(apply(&dir, &p, &[]));
        let staged = git(&dir, &["diff", "--cached", "-U0"]).unwrap();
        assert!(staged.contains("+new 50"), "{staged}");
        assert!(
            !staged.contains("new 10") && !staged.contains("new 90"),
            "{staged}"
        );

        // Unstage it again from the staged (HEAD vs index) diff.
        let index = git(&dir, &["show", ":f.txt"]).unwrap();
        let sd = FileDiff::compute(Arc::from(old.as_str()), Arc::from(index.as_str()));
        let rp = hunk_patch(&e, &sd, 0, None, true).unwrap();
        assert!(apply(&dir, &rp, &["--reverse", "--check"]), "patch:\n{rp}");
        assert!(apply(&dir, &rp, &["--reverse"]));
        assert_eq!(git(&dir, &["diff", "--cached"]).unwrap(), "");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_two_line_selection_touches_only_those_lines() {
        let dir = std::env::temp_dir().join(format!("kludge-review-sel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        if git(&dir, &["init", "-q"]).is_none() {
            return;
        }
        let old = "a\nb\nc\nd\ne\n";
        let new = "a\nB\nC\nD\ne\n";
        std::fs::write(dir.join("f.txt"), old).unwrap();
        git(&dir, &["add", "f.txt"]).unwrap();
        git(&dir, &["commit", "-q", "-m", "base"]).unwrap();
        std::fs::write(dir.join("f.txt"), new).unwrap();
        let d = FileDiff::compute(Arc::from(old), Arc::from(new));
        // Select the removal and the addition of the first changed line (b -> B).
        let mut doc = Document::new(vec![entry("f.txt")]);
        doc.sections[0].set_diff(Arc::new(FileDiff::compute(Arc::from(old), Arc::from(new))));
        let mut sel = RowSel::new();
        for r in 0..doc.sections[0].rows() {
            if let RowKind::Line {
                tag,
                run,
                k,
                old,
                new,
            } = doc.sections[0].row(r)
            {
                let first =
                    (tag == Tag::Del && old == Some(1)) || (tag == Tag::Add && new == Some(1));
                if first {
                    sel.insert((run, tag, k));
                }
            }
        }
        assert_eq!(sel.len(), 2);
        let p = hunk_patch(&entry("f.txt"), &d, 0, Some(&sel), false).unwrap();
        assert!(apply(&dir, &p, &[]), "patch:\n{p}");
        assert_eq!(git(&dir, &["show", ":f.txt"]).unwrap(), "a\nB\nc\nd\ne\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_newline_patch_applies() {
        let dir = std::env::temp_dir().join(format!("kludge-review-nonl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        if git(&dir, &["init", "-q"]).is_none() {
            return;
        }
        std::fs::write(dir.join("f.txt"), "a\nb").unwrap();
        git(&dir, &["add", "f.txt"]).unwrap();
        git(&dir, &["commit", "-q", "-m", "base"]).unwrap();
        std::fs::write(dir.join("f.txt"), "a\nc\n").unwrap();
        let d = FileDiff::compute(Arc::from("a\nb"), Arc::from("a\nc\n"));
        let p = hunk_patch(&entry("f.txt"), &d, 0, None, false).unwrap();
        assert!(apply(&dir, &p, &[]), "patch:\n{p}");
        assert_eq!(git(&dir, &["show", ":f.txt"]).unwrap(), "a\nc\n");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
