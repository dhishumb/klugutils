//! The first message of an agent session: the story, where the code
//! is, the branch rules, the team's coding standards and whatever the
//! repo index knows that sounds related. Plain text; the agent reads
//! the repos itself from there.

use crate::model::{Story, StoryRepo};

use super::knowledge::Chunk;

/// The standards setting is a path to a file or the text itself.
pub fn standards_text(setting: &str) -> String {
    let s = setting.trim();
    if s.is_empty() {
        return String::new();
    }
    let p = std::path::PathBuf::from(crate::tui::views::sidebar::shellexpand_home(s));
    if p.is_file() {
        return std::fs::read_to_string(&p).unwrap_or_default();
    }
    s.to_string()
}

pub fn initial(story: &Story, repos: &[StoryRepo], standards: &str, chunks: &[Chunk]) -> String {
    let mut out = String::new();
    out.push_str(&format!("# {}: {}\n\n", story.key, story.summary));
    if let Some(u) = &story.url {
        out.push_str(&format!("Tracker: {u}\n"));
    }
    if let Some(t) = &story.issue_type {
        out.push_str(&format!("Type: {t}\n"));
    }
    out.push('\n');
    if story.description.trim().is_empty() {
        out.push_str("(no description)\n");
    } else {
        out.push_str(story.description.trim());
        out.push('\n');
    }
    out.push_str("\n## Where the code is\n\n");
    if repos.is_empty() {
        out.push_str("No repository was chosen; ask before touching files.\n");
    }
    for r in repos {
        match &r.branch {
            Some(b) => out.push_str(&format!(
                "- {} — {} (branch `{b}`, already checked out)\n",
                r.slug,
                r.root.display()
            )),
            None => out.push_str(&format!(
                "- {} — {} (no feature branch yet)\n",
                r.slug,
                r.root.display()
            )),
        }
    }
    out.push_str(
        "\n## Rules\n\n\
         - Work only on the feature branch of each repo above; never switch branches or push.\n\
         - Do not commit unless asked; leave the tree ready for review.\n\
         - Run the repo's own tests for what you change and report the result.\n\
         - Say what you changed, file by file, when you finish.\n",
    );
    if !standards.trim().is_empty() {
        out.push_str("\n## Coding standards\n\n");
        out.push_str(standards.trim());
        out.push('\n');
    }
    if !chunks.is_empty() {
        out.push_str(
            "\n## Possibly related code (from the repo index; verify before relying on it)\n",
        );
        for c in chunks {
            out.push_str(&format!(
                "\n### {}:{}-{}\n```\n{}\n```\n",
                c.path,
                c.start_line,
                c.end_line,
                c.content.trim_end()
            ));
        }
    }
    out.push_str(
        "\nStart by reading the relevant code, then outline a short plan before editing.\n",
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_has_every_section() {
        let mut s = Story::new("PAY-12");
        s.summary = "Add refunds".into();
        s.description = "Money back.".into();
        s.url = Some("https://j/browse/PAY-12".into());
        let repos = vec![StoryRepo {
            project_id: 1,
            slug: "api".into(),
            root: "/r/api".into(),
            branch: Some("feature/pay-12-add-refunds".into()),
        }];
        let chunks = vec![Chunk {
            path: "src/x.rs".into(),
            start_line: 1,
            end_line: 9,
            content: "fn x() {}".into(),
            score: 1.0,
        }];
        let p = initial(&s, &repos, "- rustfmt\n", &chunks);
        for want in [
            "# PAY-12: Add refunds",
            "Tracker: https://j/browse/PAY-12",
            "Money back.",
            "- api — /r/api (branch `feature/pay-12-add-refunds`",
            "## Coding standards\n\n- rustfmt",
            "### src/x.rs:1-9",
            "never switch branches",
        ] {
            assert!(p.contains(want), "missing {want:?} in:\n{p}");
        }
        let bare = initial(&Story::new("X-1"), &[], "", &[]);
        assert!(bare.contains("(no description)"));
        assert!(bare.contains("No repository was chosen"));
        assert!(!bare.contains("Coding standards"));
    }

    #[test]
    fn standards_setting_is_text_or_a_file() {
        assert_eq!(standards_text("  "), "");
        assert_eq!(standards_text("- be nice"), "- be nice");
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("STANDARDS.md");
        std::fs::write(&f, "# rules\n").unwrap();
        assert_eq!(standards_text(&f.display().to_string()), "# rules\n");
    }
}
