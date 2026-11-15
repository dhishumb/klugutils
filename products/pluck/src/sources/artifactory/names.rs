//! Python distribution file names (3.15.0): which deleted files belong to
//! the alias, and which package and version each one is.
//!
//! A source distribution is `<name>-<version>.tar.gz`, the name as the
//! project spells it (`xxx-xxxxxxx-pkg`, or with underscores since PEP
//! 625); a wheel is `<name>-<version>(-<build>)?-<py>-<abi>-<plat>.whl`,
//! its name with every run of `-`, `_` and `.` made one `_`. So names are
//! compared as PEP 503 normalises them (lowercase, each run of `-`, `_`
//! and `.` one `-`), and versions as PEP 440 normalises them (`1.0-1` is
//! `1.0.post1`, `1.0RC1` is `1.0rc1`), so a version's sdist and wheel
//! pair up however each was written.

use std::cmp::Ordering;

/// What kind of distribution a file is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Sdist,
    Wheel,
}

/// A distribution file, parsed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dist {
    /// PEP 503: `xxx-xxxxxxx-pkg`.
    pub name: String,
    /// The version as the file spells it (`1.0-1`).
    pub raw_version: String,
    pub version: Version,
    pub kind: Kind,
}

/// PEP 503's normal form of a project name: lowercase, each run of `-`,
/// `_` and `.` one `-`.
pub fn normalize_name(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut sep = false;
    for c in s.chars() {
        if matches!(c, '-' | '_' | '.') {
            sep = true;
            continue;
        }
        if sep && !out.is_empty() {
            out.push('-');
        }
        sep = false;
        out.extend(c.to_lowercase());
    }
    // A trailing separator is part of an alias (`xxx-xxxxxxx-`).
    if sep {
        out.push('-');
    }
    out
}

/// Config `artifactory_alias`: a comma-separated list of prefixes, each
/// normalised as a name is; blanks dropped.
pub fn aliases(config: &str) -> Vec<String> {
    let mut v: Vec<String> = config
        .split(',')
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .map(normalize_name)
        .collect();
    v.dedup();
    v
}

/// Whether a normalised project name starts with one of the aliases.
pub fn matches_alias(name: &str, aliases: &[String]) -> bool {
    aliases.iter().any(|a| name.starts_with(a.as_str()))
}

/// An AQL `$match` pattern for an alias: each `-`, `_` or `.` matches any
/// one character, then anything (`xxx?xxxxxxx?*`). Wider than the alias;
/// `matches_alias` decides.
pub fn aql_pattern(alias: &str) -> String {
    let mut p: String = alias
        .chars()
        .map(|c| if matches!(c, '-' | '_' | '.') { '?' } else { c })
        .collect();
    p.push('*');
    p
}

/// A file name parsed as a distribution: `.tar.gz` or `.whl` with a name
/// and a version PEP 440 accepts. None for anything else.
pub fn parse_file(file: &str) -> Option<Dist> {
    let low = file.to_ascii_lowercase();
    if low.ends_with(".whl") {
        let stem = &file[..file.len() - 4];
        let parts: Vec<&str> = stem.split('-').collect();
        // name-version[-build]-py-abi-plat
        if !(parts.len() == 5 || parts.len() == 6) || parts[0].is_empty() {
            return None;
        }
        let version = Version::parse(parts[1])?;
        return Some(Dist {
            name: normalize_name(parts[0]),
            raw_version: parts[1].to_string(),
            version,
            kind: Kind::Wheel,
        });
    }
    if low.ends_with(".tar.gz") {
        let stem = &file[..file.len() - 7];
        let parts: Vec<&str> = stem.split('-').collect();
        // The version is what follows the name: the first dash field from
        // which the rest reads as a version (a name's own fields rarely
        // start with a digit, and `2fa-tool-1.0` is not a version).
        for i in 1..parts.len() {
            let first = parts[i];
            let digit = first.starts_with(|c: char| c.is_ascii_digit())
                || (first.len() > 1
                    && first.starts_with(['v', 'V'])
                    && first[1..].starts_with(|c: char| c.is_ascii_digit()));
            if !digit {
                continue;
            }
            let raw = parts[i..].join("-");
            if let Some(version) = Version::parse(&raw) {
                let name = parts[..i].join("-");
                if name.is_empty() {
                    return None;
                }
                return Some(Dist {
                    name: normalize_name(&name),
                    raw_version: raw,
                    version,
                    kind: Kind::Sdist,
                });
            }
        }
    }
    None
}

/// A PEP 440 version: `[N!]N(.N)*[{a|b|rc}N][.postN][.devN][+local]`,
/// read leniently as PEP 440 allows (`v1.0`, `1.0-1`, `1.0.RC1`,
/// `1.0_post2`, `1.0-dev`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Version {
    pub epoch: u64,
    pub release: Vec<u64>,
    /// 0 a, 1 b, 2 rc.
    pub pre: Option<(u8, u64)>,
    pub post: Option<u64>,
    pub dev: Option<u64>,
    pub local: Option<String>,
}

struct Cursor<'a> {
    s: &'a [u8],
    at: usize,
}

impl Cursor<'_> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.at).copied()
    }
    fn digits(&mut self) -> Option<u64> {
        let start = self.at;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.at += 1;
        }
        if self.at == start {
            return None;
        }
        // An absurdly long number is not a version we can compare.
        std::str::from_utf8(&self.s[start..self.at])
            .ok()?
            .parse()
            .ok()
    }
    fn sep(&mut self) -> bool {
        if matches!(self.peek(), Some(b'-' | b'_' | b'.')) {
            self.at += 1;
            true
        } else {
            false
        }
    }
    /// The longest of `words` here (lowercase), consumed.
    fn word(&mut self, words: &[&str]) -> Option<usize> {
        let rest = &self.s[self.at..];
        let mut best: Option<usize> = None;
        for (i, w) in words.iter().enumerate() {
            let w = w.as_bytes();
            if rest.len() >= w.len()
                && rest[..w.len()].eq_ignore_ascii_case(w)
                && best.is_none_or(|b| words[b].len() < w.len())
            {
                best = Some(i);
            }
        }
        if let Some(b) = best {
            self.at += words[b].len();
        }
        best
    }
}

impl Version {
    pub fn parse(s: &str) -> Option<Version> {
        let s = s.trim();
        let mut c = Cursor {
            s: s.as_bytes(),
            at: 0,
        };
        if matches!(c.peek(), Some(b'v' | b'V')) {
            c.at += 1;
        }
        let mut epoch = 0;
        let save = c.at;
        if let Some(n) = c.digits() {
            if c.peek() == Some(b'!') {
                c.at += 1;
                epoch = n;
            } else {
                c.at = save;
            }
        }
        let mut release = vec![c.digits()?];
        loop {
            let save = c.at;
            if c.peek() == Some(b'.') {
                c.at += 1;
                if let Some(n) = c.digits() {
                    release.push(n);
                    continue;
                }
            }
            c.at = save;
            break;
        }
        // Pre-release: [-_.]?(a|b|c|rc|alpha|beta|pre|preview)[-_.]?N?
        let mut pre = None;
        let save = c.at;
        c.sep();
        let pre_words = ["a", "b", "c", "rc", "alpha", "beta", "pre", "preview"];
        match c.word(&pre_words) {
            Some(w) => {
                let kind = match pre_words[w] {
                    "a" | "alpha" => 0,
                    "b" | "beta" => 1,
                    _ => 2,
                };
                let save_n = c.at;
                c.sep();
                let n = match c.digits() {
                    Some(n) => n,
                    None => {
                        c.at = save_n;
                        0
                    }
                };
                pre = Some((kind, n));
            }
            None => c.at = save,
        }
        // Post-release: -N, or [-_.]?(post|rev|r)[-_.]?N?
        let mut post = None;
        let save = c.at;
        if c.peek() == Some(b'-') {
            c.at += 1;
            if let Some(n) = c.digits() {
                post = Some(n);
            } else {
                c.at = save;
            }
        }
        if post.is_none() {
            c.sep();
            if c.word(&["post", "rev", "r"]).is_some() {
                let save_n = c.at;
                c.sep();
                post = Some(c.digits().unwrap_or_else(|| {
                    c.at = save_n;
                    0
                }));
            } else {
                c.at = save;
            }
        }
        // Development release: [-_.]?dev[-_.]?N?
        let mut dev = None;
        let save = c.at;
        c.sep();
        if c.word(&["dev"]).is_some() {
            let save_n = c.at;
            c.sep();
            dev = Some(c.digits().unwrap_or_else(|| {
                c.at = save_n;
                0
            }));
        } else {
            c.at = save;
        }
        // Local: +[a-z0-9]+([-_.][a-z0-9]+)*
        let mut local = None;
        if c.peek() == Some(b'+') {
            c.at += 1;
            let rest = std::str::from_utf8(&c.s[c.at..]).ok()?;
            let segs: Vec<&str> = rest.split(['-', '_', '.']).collect();
            if segs
                .iter()
                .any(|p| p.is_empty() || !p.chars().all(|ch| ch.is_ascii_alphanumeric()))
            {
                return None;
            }
            local = Some(segs.join(".").to_ascii_lowercase());
            c.at = c.s.len();
        }
        (c.at == c.s.len()).then_some(Version {
            epoch,
            release,
            pre,
            post,
            dev,
            local,
        })
    }

    /// PEP 440's normal form: `1!2.0rc1.post3.dev4+ubuntu.1`.
    pub fn normalized(&self) -> String {
        let mut s = String::new();
        if self.epoch != 0 {
            s.push_str(&format!("{}!", self.epoch));
        }
        s.push_str(
            &self
                .release
                .iter()
                .map(u64::to_string)
                .collect::<Vec<_>>()
                .join("."),
        );
        if let Some((k, n)) = self.pre {
            s.push_str(["a", "b", "rc"][k as usize]);
            s.push_str(&n.to_string());
        }
        if let Some(n) = self.post {
            s.push_str(&format!(".post{n}"));
        }
        if let Some(n) = self.dev {
            s.push_str(&format!(".dev{n}"));
        }
        if let Some(l) = &self.local {
            s.push('+');
            s.push_str(l);
        }
        s
    }

    /// The release without its trailing zeros (`1.0.0` is `1`).
    fn release_key(&self) -> &[u64] {
        let mut n = self.release.len();
        while n > 1 && self.release[n - 1] == 0 {
            n -= 1;
        }
        &self.release[..n]
    }
}

impl Ord for Version {
    /// PEP 440's order: a dev release of a final comes before its
    /// pre-releases, a pre-release before the final, a post after it.
    fn cmp(&self, o: &Self) -> Ordering {
        let pre_key = |v: &Version| -> (i8, u64) {
            match (v.pre, v.post, v.dev) {
                (None, None, Some(_)) => (-1, 0),
                (Some((k, n)), _, _) => (k as i8, n),
                _ => (3, 0),
            }
        };
        let post_key = |v: &Version| v.post.map_or(-1, |n| n as i128);
        let dev_key = |v: &Version| v.dev.map_or((1, 0), |n| (0, n));
        self.epoch
            .cmp(&o.epoch)
            .then_with(|| self.release_key().cmp(o.release_key()))
            .then_with(|| pre_key(self).cmp(&pre_key(o)))
            .then_with(|| post_key(self).cmp(&post_key(o)))
            .then_with(|| dev_key(self).cmp(&dev_key(o)))
            .then_with(|| self.local.cmp(&o.local))
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap_or_else(|| panic!("{s} should parse"))
    }

    #[test]
    fn versions_read_and_normalise_as_pep_440_says() {
        for (raw, norm) in [
            ("1.2.3", "1.2.3"),
            ("v1.2.3", "1.2.3"),
            ("01.002.0", "1.2.0"),
            ("1!2.0", "1!2.0"),
            ("1.0a1", "1.0a1"),
            ("1.0.alpha.2", "1.0a2"),
            ("1.0-beta", "1.0b0"),
            ("1.0RC1", "1.0rc1"),
            ("1.0c3", "1.0rc3"),
            ("1.0.preview_4", "1.0rc4"),
            ("1.0-1", "1.0.post1"),
            ("1.0.post2", "1.0.post2"),
            ("1.0_rev3", "1.0.post3"),
            ("1.0-r", "1.0.post0"),
            ("1.0.dev0", "1.0.dev0"),
            ("1.0-dev", "1.0.dev0"),
            ("2.1.0rc2.post1.dev3", "2.1.0rc2.post1.dev3"),
            ("1.0+ubuntu-1", "1.0+ubuntu.1"),
            ("1.0+Local_Build.7", "1.0+local.build.7"),
            ("2024.11.5", "2024.11.5"),
        ] {
            assert_eq!(v(raw).normalized(), norm, "{raw}");
        }
        for bad in [
            "", "x1.0", "1.0.", "1..0", "1.0+", "1.0+a..b", "1.0 beta", "latest", "1.0-foo",
        ] {
            assert!(Version::parse(bad).is_none(), "{bad:?} is not a version");
        }
    }

    #[test]
    fn versions_order_as_pep_440_says() {
        let order = [
            "1.0.dev1",
            "1.0a1.dev1",
            "1.0a1",
            "1.0a2",
            "1.0b1",
            "1.0rc1",
            "1.0",
            "1.0+local",
            "1.0.post1.dev1",
            "1.0.post1",
            "1.0.1",
            "1.1",
            "2.0",
            "1!0.1",
        ];
        for w in order.windows(2) {
            assert!(v(w[0]) < v(w[1]), "{} < {}", w[0], w[1]);
        }
        assert_eq!(v("1.0").cmp(&v("1.0.0")), Ordering::Equal);
    }

    #[test]
    fn real_world_sdists_and_wheels_split_into_name_and_version() {
        let cases = [
            // The alias's own shapes.
            (
                "xxx-xxxxxxx-pkg-1.2.3.tar.gz",
                "xxx-xxxxxxx-pkg",
                "1.2.3",
                Kind::Sdist,
            ),
            (
                "xxx_xxxxxxx_pkg-1.2.3.tar.gz",
                "xxx-xxxxxxx-pkg",
                "1.2.3",
                Kind::Sdist,
            ),
            (
                "xxx_xxxxxxx_pkg-1.2.3-py3-none-any.whl",
                "xxx-xxxxxxx-pkg",
                "1.2.3",
                Kind::Wheel,
            ),
            (
                "XXX.Xxxxxxx-Data-Tools-0.4.0rc1.tar.gz",
                "xxx-xxxxxxx-data-tools",
                "0.4.0rc1",
                Kind::Sdist,
            ),
            // PyPI's own.
            ("requests-2.32.3.tar.gz", "requests", "2.32.3", Kind::Sdist),
            (
                "requests-2.32.3-py3-none-any.whl",
                "requests",
                "2.32.3",
                Kind::Wheel,
            ),
            (
                "numpy-2.1.3-cp312-cp312-macosx_14_0_arm64.whl",
                "numpy",
                "2.1.3",
                Kind::Wheel,
            ),
            (
                "typing_extensions-4.12.2-py3-none-any.whl",
                "typing-extensions",
                "4.12.2",
                Kind::Wheel,
            ),
            (
                "typing_extensions-4.12.2.tar.gz",
                "typing-extensions",
                "4.12.2",
                Kind::Sdist,
            ),
            (
                "zope.interface-7.1.1-cp311-cp311-manylinux_2_5_x86_64.manylinux1_x86_64.manylinux_2_17_x86_64.manylinux2014_x86_64.whl",
                "zope-interface",
                "7.1.1",
                Kind::Wheel,
            ),
            (
                "zope.interface-7.1.1.tar.gz",
                "zope-interface",
                "7.1.1",
                Kind::Sdist,
            ),
            (
                "Django-5.1.3-py3-none-any.whl",
                "django",
                "5.1.3",
                Kind::Wheel,
            ),
            ("django-5.1.3.tar.gz", "django", "5.1.3", Kind::Sdist),
            (
                "torch-2.5.1+cpu-cp311-cp311-linux_x86_64.whl",
                "torch",
                "2.5.1+cpu",
                Kind::Wheel,
            ),
            // A build tag (the sixth field).
            (
                "pkg_name-1.0-1-py3-none-any.whl",
                "pkg-name",
                "1.0",
                Kind::Wheel,
            ),
            (
                "pkg-name-1.0-1.tar.gz",
                "pkg-name",
                "1.0.post1",
                Kind::Sdist,
            ),
            (
                "python-dateutil-2.9.0.post0.tar.gz",
                "python-dateutil",
                "2.9.0.post0",
                Kind::Sdist,
            ),
            (
                "python_dateutil-2.9.0.post0-py2.py3-none-any.whl",
                "python-dateutil",
                "2.9.0.post0",
                Kind::Wheel,
            ),
            // A name field that starts with a digit is still the name.
            (
                "abc-2fa-tool-1.0.0.tar.gz",
                "abc-2fa-tool",
                "1.0.0",
                Kind::Sdist,
            ),
            (
                "proj-3d-viewer-v2.0.tar.gz",
                "proj-3d-viewer",
                "2.0",
                Kind::Sdist,
            ),
            (
                "pkg-1.0.dev20241105.tar.gz",
                "pkg",
                "1.0.dev20241105",
                Kind::Sdist,
            ),
            ("Pkg-1.0.TAR.GZ", "pkg", "1.0", Kind::Sdist),
        ];
        for (file, name, version, kind) in cases {
            let d = parse_file(file).unwrap_or_else(|| panic!("{file} should parse"));
            assert_eq!(
                (d.name.as_str(), d.version.normalized().as_str(), d.kind),
                (name, version, kind),
                "{file}"
            );
        }
        for not in [
            "xxx-xxxxxxx-pkg-1.2.3.zip",
            "xxx-xxxxxxx-pkg.tar.gz",
            "-1.0.tar.gz",
            "xxx_pkg-latest-py3-none-any.whl",
            "xxx_pkg-1.0-any.whl",
            "xxx-xxxxxxx-pkg-1.2.3.tar.gz.asc",
            "README.md",
            ".tar.gz",
        ] {
            assert!(parse_file(not).is_none(), "{not}");
        }
    }

    #[test]
    fn the_alias_matches_whatever_separators_and_case_a_file_uses() {
        let a = aliases(" xxx-xxxxxxx- , YYY_Team.,, ");
        assert_eq!(a, ["xxx-xxxxxxx-", "yyy-team-"]);
        for file in [
            "xxx-xxxxxxx-pkg-1.2.3.tar.gz",
            "xxx_xxxxxxx_pkg-1.2.3-py3-none-any.whl",
            "XXX.XXXXXXX.Pkg-1.2.3.tar.gz",
            "yyy_team_tool-0.1-py3-none-any.whl",
        ] {
            let d = parse_file(file).unwrap();
            assert!(matches_alias(&d.name, &a), "{file}");
        }
        for file in [
            "xxx-xxxxxxxpkg-1.0.tar.gz",
            "xxx-other-pkg-1.0.tar.gz",
            "requests-2.32.3.tar.gz",
        ] {
            let d = parse_file(file).unwrap();
            assert!(!matches_alias(&d.name, &a), "{file}");
        }
        assert_eq!(aql_pattern("xxx-xxxxxxx-"), "xxx?xxxxxxx?*");
        assert!(aliases(" , ").is_empty());
    }
}
