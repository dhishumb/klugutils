//! What `gf` and `gx` read under the cursor: a file path (with an
//! optional `:line[:col]`) and a URL. Pure; the host resolves the path
//! (the buffer's directory, then the project root) and runs the opener.

/// A file name under the cursor, as typed: `src/a.rs:12:5` is
/// `{ path: "src/a.rs", line: Some(12), col: Some(5) }` (1-based).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileTarget {
    pub path: String,
    pub line: Option<usize>,
    pub col: Option<usize>,
}

/// vim's `isfname`, roughly: what a file name can be made of.
fn is_fname(c: char) -> bool {
    c.is_alphanumeric() || "/._-~+@=,%#$:\\".contains(c)
}

/// The run of `pred` chars around `col` in `row` (the cursor on one;
/// else the first run starting after it, as vim's `gf` does).
fn run_at(row: &[char], col: usize, pred: impl Fn(char) -> bool) -> Option<(usize, usize)> {
    let col = col.min(row.len());
    let at = (col..row.len()).find(|&i| pred(row[i]))?;
    let mut s = at;
    while s > 0 && pred(row[s - 1]) {
        s -= 1;
    }
    let mut e = at;
    while e < row.len() && pred(row[e]) {
        e += 1;
    }
    Some((s, e))
}

/// The file name under (or after) the cursor in `row`, with a trailing
/// `:line` / `:line:col` split off and trailing punctuation dropped.
#[must_use]
pub fn file_target(row: &[char], col: usize) -> Option<FileTarget> {
    let (s, e) = run_at(row, col, is_fname)?;
    let mut text: String = row[s..e].iter().collect();
    // `a.rs,` / `a.rs.` / `(a.rs):` read as `a.rs`.
    while text.ends_with(['.', ',', ':', ';']) {
        text.pop();
    }
    let mut nums: Vec<usize> = Vec::new();
    let mut path = text.as_str();
    // At most two `:N` suffixes, the last first.
    while nums.len() < 2 {
        let Some((head, tail)) = path.rsplit_once(':') else {
            break;
        };
        match tail.parse::<usize>() {
            Ok(n) if !head.is_empty() => {
                nums.push(n);
                path = head;
            }
            _ => break,
        }
    }
    nums.reverse();
    let path = path.trim_start_matches("file://").to_string();
    if path.is_empty() || path.chars().all(|c| "./~".contains(c)) {
        return None;
    }
    Some(FileTarget {
        path,
        line: nums.first().copied(),
        col: nums.get(1).copied(),
    })
}

/// The URL under (or after) the cursor in `row`: `http://`, `https://`
/// or `file://` up to whitespace or a closing quote / bracket, trailing
/// punctuation dropped.
#[must_use]
pub fn url_at(row: &[char], col: usize) -> Option<String> {
    let word = |c: char| !c.is_whitespace() && !"\"'<>`".contains(c);
    let (s, e) = run_at(row, col, word)?;
    let text: String = row[s..e].iter().collect();
    let start = ["https://", "http://", "file://"]
        .iter()
        .filter_map(|p| text.find(p))
        .min()?;
    let mut url = text[start..].to_string();
    // A URL in markdown `(...)` / prose: drop what closes around it.
    while let Some(last) = url.chars().last() {
        let unbalanced = match last {
            ')' => url.matches('(').count() < url.matches(')').count(),
            ']' => url.matches('[').count() < url.matches(']').count(),
            '}' => url.matches('{').count() < url.matches('}').count(),
            '.' | ',' | ';' | ':' | '!' | '?' => true,
            _ => false,
        };
        if !unbalanced {
            break;
        }
        url.pop();
    }
    (url.len() > url.find("://")? + 3).then_some(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    fn ft(s: &str, col: usize) -> Option<FileTarget> {
        file_target(&chars(s), col)
    }

    #[test]
    fn a_path_with_and_without_a_position() {
        let t = ft("see src/main.rs:12:5 for it", 6).unwrap();
        assert_eq!(
            t,
            FileTarget {
                path: "src/main.rs".into(),
                line: Some(12),
                col: Some(5)
            }
        );
        let t = ft("import ./util.py", 9).unwrap();
        assert_eq!((t.path.as_str(), t.line, t.col), ("./util.py", None, None));
        let t = ft("  at /tmp/x.log:7.", 6).unwrap();
        assert_eq!((t.path.as_str(), t.line), ("/tmp/x.log", Some(7)));
        // The cursor before the name: the first one after it.
        let t = ft("load('conf/app.yaml')", 0).unwrap();
        assert_eq!(t.path, "load");
        let t = ft("load('conf/app.yaml')", 5).unwrap();
        assert_eq!(t.path, "conf/app.yaml");
        assert!(ft("   ", 0).is_none());
        assert!(ft("a .. b", 2).is_none(), "dots alone are no file");
        let t = ft("file:///etc/hosts", 3).unwrap();
        assert_eq!(t.path, "/etc/hosts");
    }

    #[test]
    fn urls_drop_the_punctuation_around_them() {
        let u = |s: &str, c: usize| url_at(&chars(s), c);
        assert_eq!(
            u("see https://example.com/a?b=1.", 6).as_deref(),
            Some("https://example.com/a?b=1")
        );
        assert_eq!(
            u("[docs](https://x.dev/p_(q))", 10).as_deref(),
            Some("https://x.dev/p_(q)")
        );
        assert_eq!(
            u("url = \"http://h:8080/x\"", 8).as_deref(),
            Some("http://h:8080/x")
        );
        assert_eq!(u("no url here", 0), None);
        assert_eq!(u("https://", 0), None, "a scheme alone is no URL");
    }
}
