//! Conflict markers in a work-tree file: parse the `<<<<<<< ours` /
//! `=======` / `>>>>>>> theirs` blocks, build the two texts the
//! conflicts review diffs (every block replaced by its ours lines, and
//! by its theirs lines), and rebuild the file with some blocks resolved.
//! Pure text in, text out; the async writers at the bottom run on the
//! tab's worker.

use std::path::Path;

/// How a block is resolved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    Ours,
    Theirs,
    /// Ours, then theirs.
    Both,
}

impl Pick {
    /// The word the footer uses.
    pub fn label(self) -> &'static str {
        match self {
            Pick::Ours => "ours",
            Pick::Theirs => "theirs",
            Pick::Both => "both",
        }
    }
}

/// One `<<<<<<<` .. `>>>>>>>` block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub ours_label: String,
    pub theirs_label: String,
    pub ours: Vec<String>,
    /// diff3's `|||||||` section (the merge base): in neither side, kept
    /// only so an unresolved block rebuilds as it was.
    pub base: Vec<String>,
    pub theirs: Vec<String>,
    /// The block has a `|||||||` line.
    diff3: bool,
    /// The block's lines as they stand, markers included.
    raw: Vec<String>,
}

/// A stretch of a parsed file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Part {
    /// Lines outside any block, copied through.
    Text(Vec<String>),
    Block(Block),
}

/// A file split into text and conflict blocks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Parsed {
    pub parts: Vec<Part>,
    trailing_newline: bool,
}

/// Where one block sits: its line range in the ours and theirs texts
/// (`(start, len)`, 0-based) and in the work-tree file (the `<<<<<<<`
/// line, the first theirs line, the line after `>>>>>>>`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub ours: (u32, u32),
    pub theirs: (u32, u32),
    pub at: u32,
    pub theirs_at: u32,
    pub end: u32,
}

/// What the review needs of a conflicted file besides its two texts:
/// the marker labels and every block's place.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Info {
    pub ours_label: String,
    pub theirs_label: String,
    pub spans: Vec<Span>,
}

impl Info {
    /// The section note: `ours: HEAD | theirs: origin/main`, or what is
    /// left to do once no block remains.
    pub fn note(&self) -> String {
        if self.spans.is_empty() {
            return "no conflicts left - s marks it resolved".into();
        }
        format!("ours: {} | theirs: {}", self.ours_label, self.theirs_label)
    }

    /// The work-tree line (0-based) of line `n` of the theirs text.
    pub fn worktree_line(&self, n: u32) -> u32 {
        let (mut text_end, mut wt_end) = (0u32, 0u32);
        for s in &self.spans {
            if n < s.theirs.0 {
                break;
            }
            if n < s.theirs.0 + s.theirs.1 {
                return s.theirs_at + (n - s.theirs.0);
            }
            text_end = s.theirs.0 + s.theirs.1;
            wt_end = s.end;
        }
        wt_end + n.saturating_sub(text_end)
    }

    /// The blocks a change run touches: `old` / `new` are the run's
    /// ranges in the ours / theirs texts. A block with ours lines
    /// matches when they intersect the old range; one without matches
    /// on its theirs lines, or (both sides empty) by position.
    pub fn blocks_in(&self, old: (u32, u32), new: (u32, u32)) -> Vec<usize> {
        let meets =
            |(a, al): (u32, u32), (b, bl): (u32, u32)| al > 0 && bl > 0 && a < b + bl && b < a + al;
        self.spans
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                if s.ours.1 > 0 {
                    meets(s.ours, old)
                } else if s.theirs.1 > 0 {
                    meets(s.theirs, new)
                } else {
                    s.ours.0 >= old.0 && s.ours.0 <= old.0 + old.1
                }
            })
            .map(|(i, _)| i)
            .collect()
    }
}

/// The two texts of a conflicted file and where its blocks went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sides {
    pub ours: String,
    pub theirs: String,
    pub info: Info,
}

/// The rest of a marker line after the marker (`<<<<<<< HEAD` ->
/// `HEAD`), or `None` when the line is not that marker: exactly seven
/// characters, then the end or a space (a CR before the newline kept
/// out).
fn marker<'a>(line: &'a str, m: &str) -> Option<&'a str> {
    let l = line.strip_suffix('\r').unwrap_or(line);
    let rest = l.strip_prefix(m)?;
    if rest.is_empty() {
        Some("")
    } else {
        rest.strip_prefix(' ')
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum In {
    Ours,
    Base,
    Theirs,
}

/// Split `text` into text runs and conflict blocks. A diff3 base
/// section (`|||||||` up to `=======`) is kept apart, in neither side.
/// A malformed block (no `=======` or `>>>>>>>`) ends at the next
/// `<<<<<<<` or the end of the file: the user sees something rather
/// than nothing.
pub fn parse(text: &str) -> Parsed {
    let mut lines: Vec<&str> = text.split('\n').collect();
    let trailing_newline = text.ends_with('\n');
    if trailing_newline || text.is_empty() {
        lines.pop();
    }
    let mut parts = Vec::new();
    let mut plain: Vec<String> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let Some(label) = marker(lines[i], "<<<<<<<") else {
            plain.push(lines[i].to_string());
            i += 1;
            continue;
        };
        if !plain.is_empty() {
            parts.push(Part::Text(std::mem::take(&mut plain)));
        }
        let mut b = Block {
            ours_label: label.to_string(),
            theirs_label: String::new(),
            ours: Vec::new(),
            base: Vec::new(),
            theirs: Vec::new(),
            diff3: false,
            raw: vec![lines[i].to_string()],
        };
        let mut at = In::Ours;
        i += 1;
        while i < lines.len() {
            let l = lines[i];
            if marker(l, "<<<<<<<").is_some() {
                break;
            }
            b.raw.push(l.to_string());
            i += 1;
            if at != In::Theirs && marker(l, "=======") == Some("") {
                at = In::Theirs;
                continue;
            }
            if at == In::Ours && marker(l, "|||||||").is_some() {
                at = In::Base;
                b.diff3 = true;
                continue;
            }
            if at == In::Theirs
                && let Some(lab) = marker(l, ">>>>>>>")
            {
                b.theirs_label = lab.to_string();
                break;
            }
            match at {
                In::Ours => b.ours.push(l.to_string()),
                In::Base => b.base.push(l.to_string()),
                In::Theirs => b.theirs.push(l.to_string()),
            }
        }
        parts.push(Part::Block(b));
    }
    if !plain.is_empty() {
        parts.push(Part::Text(plain));
    }
    Parsed {
        parts,
        trailing_newline,
    }
}

impl Parsed {
    /// Number of conflict blocks.
    pub fn blocks(&self) -> usize {
        self.parts
            .iter()
            .filter(|p| matches!(p, Part::Block(_)))
            .count()
    }

    fn join(&self, lines: Vec<&str>) -> String {
        let mut out = lines.join("\n");
        if self.trailing_newline && !lines.is_empty() {
            out.push('\n');
        }
        out
    }

    /// The file with block `k` resolved as `pick(k)` says; a block it
    /// answers `None` for stays as it was, markers included.
    pub fn rebuild(&self, pick: impl Fn(usize) -> Option<Pick>) -> String {
        let mut out: Vec<&str> = Vec::new();
        let mut k = 0;
        for p in &self.parts {
            match p {
                Part::Text(t) => out.extend(t.iter().map(String::as_str)),
                Part::Block(b) => {
                    match pick(k) {
                        Some(Pick::Ours) => out.extend(b.ours.iter().map(String::as_str)),
                        Some(Pick::Theirs) => out.extend(b.theirs.iter().map(String::as_str)),
                        Some(Pick::Both) => {
                            out.extend(b.ours.iter().map(String::as_str));
                            out.extend(b.theirs.iter().map(String::as_str));
                        }
                        None => out.extend(b.raw.iter().map(String::as_str)),
                    }
                    k += 1;
                }
            }
        }
        self.join(out)
    }

    /// The ours text (every block -> its ours lines), the theirs text
    /// (-> its theirs lines), the labels of the first block and every
    /// block's place in the three texts.
    pub fn sides(&self) -> Sides {
        let (mut ours, mut theirs): (Vec<&str>, Vec<&str>) = (Vec::new(), Vec::new());
        let mut info = Info::default();
        let mut wt = 0u32;
        for p in &self.parts {
            match p {
                Part::Text(t) => {
                    ours.extend(t.iter().map(String::as_str));
                    theirs.extend(t.iter().map(String::as_str));
                    wt += t.len() as u32;
                }
                Part::Block(b) => {
                    if info.spans.is_empty() {
                        info.ours_label = b.ours_label.clone();
                        info.theirs_label = b.theirs_label.clone();
                    }
                    // `<<<<<<<`, ours, the base section (marker included),
                    // `=======`: the theirs lines start after them.
                    let base = if b.diff3 { b.base.len() as u32 + 1 } else { 0 };
                    let theirs_at = wt + 1 + b.ours.len() as u32 + base + 1;
                    info.spans.push(Span {
                        ours: (ours.len() as u32, b.ours.len() as u32),
                        theirs: (theirs.len() as u32, b.theirs.len() as u32),
                        at: wt,
                        theirs_at,
                        end: wt + b.raw.len() as u32,
                    });
                    ours.extend(b.ours.iter().map(String::as_str));
                    theirs.extend(b.theirs.iter().map(String::as_str));
                    wt += b.raw.len() as u32;
                }
            }
        }
        Sides {
            ours: self.join(ours),
            theirs: self.join(theirs),
            info,
        }
    }
}

/// Which blocks a resolve applies to: these (in file order), or all.
pub type Which = Option<Vec<usize>>;

/// `r o` / `r t` / `r b` in the conflicts review: rewrite `path` with
/// the blocks `which` names resolved as `pick` (the rest kept as they
/// are). Nothing is staged. `expect` is the block count the review saw:
/// a file edited since is refused (`R` reloads it).
pub async fn resolve(
    repo: &Path,
    path: &str,
    which: Which,
    pick: Pick,
    expect: Option<usize>,
) -> Result<String, String> {
    let abs = repo.join(path);
    let text = tokio::fs::read_to_string(&abs)
        .await
        .map_err(|e| format!("read {path}: {e}"))?;
    let parsed = parse(&text);
    let n = parsed.blocks();
    if n == 0 {
        return Err(format!("no conflicts left in {path} - s marks it resolved"));
    }
    if expect.is_some_and(|e| e != n) {
        return Err(format!("{path} changed on disk - R reloads it"));
    }
    let chosen = |k: usize| which.as_ref().is_none_or(|w| w.contains(&k));
    let out = parsed.rebuild(|k| chosen(k).then_some(pick));
    tokio::fs::write(&abs, out.as_bytes())
        .await
        .map_err(|e| format!("write {path}: {e}"))?;
    let done = (0..n).filter(|&k| chosen(k)).count();
    let left = n - done;
    Ok(format!(
        "{path}: {done} block{} -> {}, {left} left",
        if done == 1 { "" } else { "s" },
        pick.label()
    ))
}

/// argv for `r u`: put the conflict markers back (`git checkout -m`).
pub fn unresolve_argv(path: &str) -> Vec<String> {
    crate::ops::argv(&["checkout", "-m", "--", path])
}

/// `r u`: restore `path`'s conflict markers.
pub async fn unresolve(repo: &Path, path: &str) -> Result<String, String> {
    crate::ops::run(repo, &unresolve_argv(path), &[]).await?;
    Ok(format!("{path}: conflict markers restored"))
}

/// `s` in the conflicts review: `git add` the file once no block is
/// left in it; with blocks left, says how many.
pub async fn mark_resolved(repo: &Path, path: &str) -> Result<String, String> {
    if let Ok(text) = tokio::fs::read_to_string(repo.join(path)).await {
        let n = parse(&text).blocks();
        if n > 0 {
            return Err(format!(
                "{n} conflict{} left in {path}",
                if n == 1 { "" } else { "s" }
            ));
        }
    }
    crate::ops::run(repo, &crate::ops::argv(&["add", "--", path]), &[]).await?;
    Ok(format!("{path} marked resolved"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: &str =
        "a\n<<<<<<< HEAD\nmine\n=======\ntheirs 1\ntheirs 2\n>>>>>>> origin/main\nz\n";

    #[test]
    fn parses_text_and_a_block_with_its_labels() {
        let p = parse(ONE);
        assert_eq!(p.blocks(), 1);
        assert_eq!(p.parts.len(), 3);
        let Part::Block(b) = &p.parts[1] else {
            panic!("{:?}", p.parts)
        };
        assert_eq!(b.ours_label, "HEAD");
        assert_eq!(b.theirs_label, "origin/main");
        assert_eq!(b.ours, ["mine"]);
        assert_eq!(b.theirs, ["theirs 1", "theirs 2"]);
        assert_eq!(p.parts[0], Part::Text(vec!["a".into()]));
        assert_eq!(p.parts[2], Part::Text(vec!["z".into()]));
    }

    #[test]
    fn rebuild_picks_ours_theirs_both_or_keeps_the_markers() {
        let p = parse(ONE);
        assert_eq!(p.rebuild(|_| Some(Pick::Ours)), "a\nmine\nz\n");
        assert_eq!(
            p.rebuild(|_| Some(Pick::Theirs)),
            "a\ntheirs 1\ntheirs 2\nz\n"
        );
        assert_eq!(
            p.rebuild(|_| Some(Pick::Both)),
            "a\nmine\ntheirs 1\ntheirs 2\nz\n"
        );
        assert_eq!(p.rebuild(|_| None), ONE, "unresolved: verbatim");
    }

    #[test]
    fn rebuild_resolves_only_the_blocks_picked() {
        let text =
            "<<<<<<< HEAD\na\n=======\nA\n>>>>>>> x\nmid\n<<<<<<< HEAD\nb\n=======\nB\n>>>>>>> x\n";
        let p = parse(text);
        assert_eq!(p.blocks(), 2);
        let out = p.rebuild(|k| (k == 1).then_some(Pick::Ours));
        assert_eq!(out, "<<<<<<< HEAD\na\n=======\nA\n>>>>>>> x\nmid\nb\n");
        assert_eq!(parse(&out).blocks(), 1);
    }

    #[test]
    fn ours_and_theirs_texts_and_block_ranges() {
        let text = "1\n<<<<<<< HEAD\no1\no2\n=======\nt1\n>>>>>>> b\n2\n3\n<<<<<<< HEAD\n=======\nt2\n>>>>>>> b\n4\n";
        let s = parse(text).sides();
        assert_eq!(s.ours, "1\no1\no2\n2\n3\n4\n");
        assert_eq!(s.theirs, "1\nt1\n2\n3\nt2\n4\n");
        assert_eq!(s.info.ours_label, "HEAD");
        assert_eq!(s.info.theirs_label, "b");
        assert_eq!(
            s.info.spans,
            [
                Span {
                    ours: (1, 2),
                    theirs: (1, 1),
                    at: 1,
                    theirs_at: 5,
                    end: 7
                },
                Span {
                    ours: (5, 0),
                    theirs: (4, 1),
                    at: 9,
                    theirs_at: 11,
                    end: 13
                },
            ]
        );
        // theirs line -> work-tree line: before, inside and after blocks.
        let wt = |n| s.info.worktree_line(n);
        assert_eq!(
            (wt(0), wt(1), wt(2), wt(3), wt(4), wt(5)),
            (0, 5, 7, 8, 11, 13)
        );
        // Which blocks a change run touches.
        assert_eq!(s.info.blocks_in((1, 2), (1, 1)), [0]);
        assert_eq!(s.info.blocks_in((5, 0), (4, 1)), [1], "empty ours: theirs");
        assert!(s.info.blocks_in((3, 1), (3, 0)).is_empty());
    }

    #[test]
    fn diff3_base_is_in_neither_side_and_survives_an_unresolved_rebuild() {
        let text = "<<<<<<< HEAD\nmine\n||||||| base\norig\n=======\nyours\n>>>>>>> x\n";
        let p = parse(text);
        let Part::Block(b) = &p.parts[0] else {
            panic!()
        };
        assert_eq!(
            (b.ours.clone(), b.base.clone()),
            (vec!["mine".into()], vec!["orig".into()])
        );
        let s = p.sides();
        assert_eq!((s.ours.as_str(), s.theirs.as_str()), ("mine\n", "yours\n"));
        assert_eq!(s.info.spans[0].theirs_at, 5);
        assert_eq!(p.rebuild(|_| Some(Pick::Ours)), "mine\n");
        assert_eq!(p.rebuild(|_| None), text);
    }

    #[test]
    fn crlf_missing_newline_and_malformed_blocks() {
        let p = parse("a\r\n<<<<<<< HEAD\r\nx\r\n=======\r\ny\r\n>>>>>>> t\r\n");
        assert_eq!(p.blocks(), 1);
        assert_eq!(p.rebuild(|_| Some(Pick::Theirs)), "a\r\ny\r\n");
        let p = parse("a\n<<<<<<< HEAD\nx\n=======\ny\n>>>>>>> t");
        assert_eq!(p.rebuild(|_| Some(Pick::Ours)), "a\nx");
        // Unclosed: ends at the next block.
        let p = parse("<<<<<<< HEAD\nx\n<<<<<<< HEAD\ny\n=======\nz\n>>>>>>> t\n");
        assert_eq!(p.blocks(), 2);
        // Not markers: eight characters, or text after `=======`.
        let p = parse("<<<<<<<< no\n======== no\n");
        assert_eq!(p.blocks(), 0);
        assert_eq!(parse("").rebuild(|_| None), "");
    }

    #[test]
    fn notes_name_the_labels_or_what_is_left() {
        assert_eq!(
            parse(ONE).sides().info.note(),
            "ours: HEAD | theirs: origin/main"
        );
        assert_eq!(
            parse("a\n").sides().info.note(),
            "no conflicts left - s marks it resolved"
        );
        assert_eq!(unresolve_argv("f.txt"), ["checkout", "-m", "--", "f.txt"]);
    }
}
