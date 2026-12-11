//! A project's make targets (7.1.0): "many use make files with commands;
//! those make files should be in the root. maybe the move is to show make
//! commands there and launch them through pluck". The project's root only
//! (never a sub-folder): `GNUmakefile`, `makefile`, `Makefile`, in GNU
//! make's own order, matched by exact name (a case-insensitive disk would
//! otherwise answer `makefile` for a `Makefile`).
//!
//! Its target names are read from the text, never by running `make`:
//!
//! - a rule line starts at column 0 (a line led by a tab or a space is a
//!   recipe or indented text, never a target, whatever `key: value` it
//!   holds); `name:`, `name: deps`, `a b: deps` (each name), `name::`;
//! - lines ending in `\` are joined first;
//! - skipped: comments, the lines of a `define … endef`, directives
//!   (`include`, `ifeq`, `ifdef`, `else`, `endif`, `export`, `override`,
//!   `vpath`, …), variable assignments (`X = y`, `X := y`, `X ::= y`,
//!   `X ?= y`, `X += y`, `X != y`), names starting with `.` (`.PHONY`,
//!   `.DEFAULT_GOAL`), pattern rules (a `%`), and names with a variable
//!   in them (`$(BUILD)/x`);
//! - a name is kept only when it is safe as one argument after `make`:
//!   `[A-Za-z0-9._/+-]`, not starting with `-` (anything else, a quote,
//!   `;`, `$`, a space, is left out);
//! - a trailing `## text` on the rule line is its description (the
//!   self-documenting `help` convention); the first rule of a name keeps
//!   its place, and a later rule of the same name gives it a description
//!   only when it had none;
//! - the names a `.PHONY:` line lists (any number of such lines) are
//!   marked `phony`;
//! - in file order, at most [`MAX_TARGETS`].
//!
//! A file over [`MAX_BYTES`], or one that does not read as UTF-8, is still
//! a Makefile with no targets: never an error for the project, and a
//! caller still knows the project has one. Pure filesystem, read only:
//! nothing is written into the project.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// The names looked for at the root, in GNU make's order.
pub const NAMES: [&str; 3] = ["GNUmakefile", "makefile", "Makefile"];
/// At most this many targets are listed.
pub const MAX_TARGETS: usize = 200;
/// A Makefile larger than this is not read (no targets).
pub const MAX_BYTES: u64 = 1024 * 1024;

/// One make target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub name: String,
    /// The rule line's trailing `## text`, trimmed; None when there is none.
    pub desc: Option<String>,
    /// Listed in a `.PHONY:` line.
    pub phony: bool,
}

/// A project's root Makefile and its targets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Makefile {
    /// The file (the root joined with the name found).
    pub file: PathBuf,
    /// Where `make` runs: the project's root.
    pub cwd: PathBuf,
    /// Empty when the file is too big or does not read.
    pub targets: Vec<Target>,
}

impl Makefile {
    /// The file's own name (`Makefile`, `makefile`, `GNUmakefile`).
    pub fn name(&self) -> String {
        self.file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}

/// The root's Makefile, by exact name, the first of [`NAMES`] that is a
/// file (a link to one counts).
pub fn find(root: &Path) -> Option<PathBuf> {
    let entries: HashSet<String> = std::fs::read_dir(root)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    NAMES
        .iter()
        .filter(|n| entries.contains(**n))
        .map(|n| root.join(n))
        .find(|p| p.is_file())
}

/// The root's Makefile and its targets; None when the root has none.
pub fn read(root: &Path) -> Option<Makefile> {
    let file = find(root)?;
    let big = std::fs::metadata(&file).map_or(true, |m| m.len() > MAX_BYTES);
    let targets = if big {
        Vec::new()
    } else {
        std::fs::read_to_string(&file)
            .map(|t| parse(&t))
            .unwrap_or_default()
    };
    Some(Makefile {
        file,
        cwd: root.to_path_buf(),
        targets,
    })
}

/// The directives a line may start with (never a rule).
const DIRECTIVES: &[&str] = &[
    "include", "-include", "sinclude", "ifeq", "ifneq", "ifdef", "ifndef", "else", "endif",
    "export", "unexport", "override", "private", "vpath", "undefine",
];

/// A name safe as one argument after `make`.
fn safe(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '+' | '-'))
}

/// The lines with `\` continuations joined (the backslash and newline
/// become one space).
fn logical_lines(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur: Option<String> = None;
    for raw in text.lines() {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        let (body, more) = match line.strip_suffix('\\') {
            Some(b) => (b, true),
            None => (line, false),
        };
        let joined = match cur.take() {
            Some(mut c) => {
                c.push(' ');
                c.push_str(body.trim_start());
                c
            }
            None => body.to_string(),
        };
        if more {
            cur = Some(joined);
        } else {
            out.push(joined);
        }
    }
    if let Some(c) = cur {
        out.push(c);
    }
    out
}

/// Where the rule's colon is in `code`, or None for a line that is no
/// rule (no colon, or an assignment: an `=` before the colon, or `:=`,
/// `::=`, `:::=`).
fn rule_colon(code: &str) -> Option<usize> {
    let colon = code.find(':')?;
    if code.find('=').is_some_and(|eq| eq < colon) {
        return None;
    }
    let after = code[colon..].trim_start_matches(':');
    if after.starts_with('=') {
        return None;
    }
    Some(colon)
}

/// The targets of a Makefile's text (module docs).
pub fn parse(text: &str) -> Vec<Target> {
    let mut targets: Vec<Target> = Vec::new();
    let mut phony: HashSet<String> = HashSet::new();
    let mut in_define = false;
    for line in logical_lines(text) {
        let trimmed = line.trim();
        let first = trimmed.split_whitespace().next().unwrap_or("");
        if in_define {
            if first == "endef" {
                in_define = false;
            }
            continue;
        }
        if line.starts_with('\t') {
            continue;
        }
        // `define X`, `override define X`, `export define X`.
        let mut words = trimmed.split_whitespace();
        let w1 = words.next().unwrap_or("");
        let w2 = words.next().unwrap_or("");
        if w1 == "define" || (matches!(w1, "override" | "export" | "private") && w2 == "define") {
            in_define = true;
            continue;
        }
        if line.starts_with(' ') || trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if DIRECTIVES.contains(&first) {
            continue;
        }
        let (code, desc) = match line.find('#') {
            Some(h) => {
                let comment = &line[h..];
                let desc = comment
                    .strip_prefix("##")
                    .map(|d| d.trim().to_string())
                    .filter(|d| !d.is_empty());
                (&line[..h], desc)
            }
            None => (line.as_str(), None),
        };
        let Some(colon) = rule_colon(code) else {
            continue;
        };
        let names = &code[..colon];
        let deps = code[colon..].trim_start_matches(':');
        for name in names.split_whitespace() {
            if name == ".PHONY" {
                // A target-specific assignment never follows `.PHONY:`.
                phony.extend(deps.split_whitespace().map(str::to_string));
                continue;
            }
            if name.starts_with('.') || name.contains('%') || name.contains('$') || !safe(name) {
                continue;
            }
            if let Some(t) = targets.iter_mut().find(|t| t.name == name) {
                if t.desc.is_none() {
                    t.desc.clone_from(&desc);
                }
            } else if targets.len() < MAX_TARGETS {
                targets.push(Target {
                    name: name.to_string(),
                    desc: desc.clone(),
                    phony: false,
                });
            }
        }
    }
    for t in &mut targets {
        t.phony = phony.contains(&t.name);
    }
    targets
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A work-shaped Makefile: a uv service with docker, a help target in
    /// the `##` convention, variables of every kind, a pattern rule, a
    /// define block, recipes holding `key: value` text.
    const WORK: &str = "\
# Service Makefile
.DEFAULT_GOAL := help
SHELL := /bin/bash
PORT ?= 8080
IMAGE = registry.example.com/team/orders-api
TAG != git rev-parse --short HEAD
EXTRA_FLAGS += --verbose
BUILD_DIR ::= build
export PYTHONPATH := src

.PHONY: install sync lint test \\
\trun docker-build help

define BANNER
fake: target
also-fake: dep ## not a target
endef

help: ## Show this help
\t@grep -E '^[a-zA-Z_-]+:.*?## .*$$' $(MAKEFILE_LIST) | sort

install: ## Install the dev environment
\tuv sync --all-extras
\t@echo \"port: $(PORT)\"

sync: install
\tuv sync

lint: ## Lint with ruff
\tuv run ruff check src tests

test: lint ## Run the tests
\tuv run pytest -q
\tcurl -H \"Content-Type: application/json\" http://localhost:$(PORT)/health

run: ## Run the API locally
\tuv run uvicorn orders.main:app --port $(PORT)
    indented: not-a-target

docker-build: ## Build the image
\tdocker build -t $(IMAGE):$(TAG) .

%.o: %.c
\tcc -c $< -o $@

$(BUILD_DIR)/app: src/main.c
\tcc -o $@ $<

clean dist-clean: ## Remove build output
\trm -rf $(BUILD_DIR)

run: PORT = 9090

ifeq ($(CI),true)
ci: test
else
local-only:
endif

bad;name: x
'quoted': x
-dash: x
";

    fn names(t: &[Target]) -> Vec<&str> {
        t.iter().map(|t| t.name.as_str()).collect()
    }

    #[test]
    fn a_work_makefile_gives_its_targets_in_order() {
        let t = parse(WORK);
        assert_eq!(
            names(&t),
            [
                "help",
                "install",
                "sync",
                "lint",
                "test",
                "run",
                "docker-build",
                "clean",
                "dist-clean",
                "ci",
                "local-only"
            ]
        );
        let get = |n: &str| t.iter().find(|x| x.name == n).unwrap();
        assert_eq!(get("help").desc.as_deref(), Some("Show this help"));
        assert_eq!(get("test").desc.as_deref(), Some("Run the tests"));
        assert_eq!(get("sync").desc, None);
        assert_eq!(get("clean").desc.as_deref(), Some("Remove build output"));
        assert_eq!(
            get("dist-clean").desc.as_deref(),
            Some("Remove build output")
        );
        // The continuation of `.PHONY` counts.
        for n in [
            "install",
            "sync",
            "lint",
            "test",
            "run",
            "docker-build",
            "help",
        ] {
            assert!(get(n).phony, "{n}");
        }
        assert!(!get("clean").phony);
        assert!(!get("ci").phony);
    }

    #[test]
    fn recipes_defines_variables_and_patterns_are_never_targets() {
        let t = parse(WORK);
        for not in [
            "fake",
            "also-fake",
            "Content-Type",
            "port",
            "indented",
            "SHELL",
            "PORT",
            "IMAGE",
            "TAG",
            "EXTRA_FLAGS",
            "BUILD_DIR",
            "PYTHONPATH",
            ".DEFAULT_GOAL",
            ".PHONY",
            "%.o",
            "app",
            "bad;name",
            "bad",
            "'quoted'",
            "-dash",
            "curl",
        ] {
            assert!(!names(&t).contains(&not), "{not} in {:?}", names(&t));
        }
        assert!(
            t.iter().all(|x| safe(&x.name)),
            "every name is one safe argv element"
        );
    }

    #[test]
    fn assignments_of_every_kind_are_skipped() {
        let t =
            parse("A = b:c\nB := x\nC ::= y\nD :::= z\nE ?= 1\nF += 2\nG != echo\nreal: ## yes\n");
        assert_eq!(names(&t), ["real"]);
    }

    #[test]
    fn double_colon_and_several_names_and_a_later_description() {
        let t = parse("a b:: c\nb: ## the b\nc:\nc: ## not first\n");
        assert_eq!(names(&t), ["a", "b", "c"]);
        assert_eq!(t[1].desc.as_deref(), Some("the b"), "a later ## fills it");
        assert_eq!(t[2].desc.as_deref(), Some("not first"));
        let empty = parse("x: ##   \n");
        assert_eq!(empty[0].desc, None, "an empty ## is no description");
    }

    #[test]
    fn a_continued_rule_line_is_one_line() {
        let t = parse("build: a \\\n  b \\\n  c ## built\n\techo\n");
        assert_eq!(names(&t), ["build"]);
        assert_eq!(t[0].desc.as_deref(), Some("built"));
    }

    #[test]
    fn at_most_max_targets() {
        let text: String = (0..MAX_TARGETS + 50).map(|i| format!("t{i}:\n")).collect();
        let t = parse(&text);
        assert_eq!(t.len(), MAX_TARGETS);
        assert_eq!(t[0].name, "t0");
        assert_eq!(t[MAX_TARGETS - 1].name, format!("t{}", MAX_TARGETS - 1));
    }

    #[test]
    fn find_takes_gnu_makes_order_and_the_root_only() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        assert_eq!(find(root), None, "none");
        assert_eq!(read(root), None);
        std::fs::create_dir(root.join("sub")).unwrap();
        std::fs::write(root.join("sub/Makefile"), "x:\n").unwrap();
        assert_eq!(find(root), None, "a sub-folder's is not the project's");
        std::fs::write(root.join("Makefile"), "big: ## B\n").unwrap();
        assert_eq!(find(root), Some(root.join("Makefile")));
        let m = read(root).unwrap();
        assert_eq!(m.name(), "Makefile");
        assert_eq!(m.cwd, root);
        assert_eq!(
            m.targets,
            [Target {
                name: "big".into(),
                desc: Some("B".into()),
                phony: false
            }]
        );
        std::fs::write(root.join("GNUmakefile"), "gnu:\n").unwrap();
        assert_eq!(find(root), Some(root.join("GNUmakefile")));
        assert_eq!(names(&read(root).unwrap().targets), ["gnu"]);
        // A folder of that name is no Makefile.
        let d2 = tempfile::tempdir().unwrap();
        std::fs::create_dir(d2.path().join("Makefile")).unwrap();
        assert_eq!(find(d2.path()), None);
    }

    #[test]
    fn a_huge_or_unreadable_file_is_a_makefile_with_no_targets() {
        let d = tempfile::tempdir().unwrap();
        let mut big = String::from("first:\n");
        while (big.len() as u64) <= MAX_BYTES {
            big.push_str("# padding padding padding padding padding padding\n");
        }
        std::fs::write(d.path().join("Makefile"), &big).unwrap();
        let m = read(d.path()).unwrap();
        assert!(m.targets.is_empty());
        std::fs::write(d.path().join("Makefile"), [0xff, 0xfe, b':', b'\n']).unwrap();
        let m = read(d.path()).unwrap();
        assert!(m.targets.is_empty(), "not UTF-8: no targets, no error");
    }
}
