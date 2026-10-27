//! The brief for an agent session: the story, where the code is, the
//! branch rules, the team's coding standards, whatever the repo index
//! knows that sounds related, and a plan section. [`initial`] is that
//! document (written to the story's plan file, see [`super::plan`]);
//! [`handover`] is the first message, which hands the agent the file
//! verbatim. Plain text; the agent reads the repos itself from there.

use crate::model::{Story, StoryRepo};

use super::{intake, knowledge::Chunk};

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
    let instructions = intake::instructions(&story.notes);
    if !instructions.is_empty() {
        out.push_str("\n## Instructions from the developer\n\n");
        for l in &instructions {
            out.push_str(&format!("- {l}\n"));
        }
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
    let answers = intake::answers(&story.notes);
    out.push_str("\n## Plan\n\n");
    if answers.is_empty() {
        out.push_str(
            "_Steps, files, checks. Fill this in before starting, or leave it: the agent \
             reads the code, proposes one here and waits for a yes._\n\n1. \n",
        );
    } else {
        for (h, a) in &answers {
            out.push_str(&format!("**{h}:** {a}\n\n"));
        }
        out.push_str(
            "_The outline above is the developer's. The steps are for the agent to \
             propose here and wait for a yes, unless they are filled in._\n\n1. \n",
        );
    }
    out
}

/// The first message: where the brief is and what to do with it, then
/// the brief itself as it is on disk (so edits made in the editor are
/// what the agent gets).
pub fn handover(key: &str, rel: &str, root: &std::path::Path, doc: &str) -> String {
    format!(
        "Your brief for {key} is `{rel}` at the root of {} (it follows, verbatim). \
         It is the source of truth. If its Plan section has no steps filled in, read \
         the code it points at, write them into that section (under the outline the \
         developer gave, if any) and wait for a yes before editing anything else; if \
         it has them, follow them. Keep the file current as you go.\n\n---\n\n{}",
        root.display(),
        doc.trim_end()
    )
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
        s.notes = "keep the schema\nuse the retry helper\n".into();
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
            "## Instructions from the developer\n\n- keep the schema\n- use the retry helper\n",
            "### src/x.rs:1-9",
            "never switch branches",
        ] {
            assert!(p.contains(want), "missing {want:?} in:\n{p}");
        }
        assert!(p.ends_with("## Plan\n\n_Steps, files, checks. Fill this in before starting, or leave it: the agent reads the code, proposes one here and waits for a yes._\n\n1. \n"), "{p}");
        let h = handover(
            "PAY-12",
            ".issei/PAY-12.md",
            std::path::Path::new("/r/api"),
            &p,
        );
        assert!(
            h.starts_with("Your brief for PAY-12 is `.issei/PAY-12.md` at the root of /r/api"),
            "{h}"
        );
        assert!(h.contains("wait for a yes"));
        assert!(h.ends_with("\n\n1."), "{h}");
        let bare = initial(&Story::new("X-1"), &[], "", &[]);
        assert!(bare.contains("(no description)"));
        assert!(bare.contains("No repository was chosen"));
        assert!(!bare.contains("Coding standards"));
        assert!(!bare.contains("Instructions"));
        // Answers to the planning questions outline the Plan section;
        // the free lines stay instructions.
        let mut s = Story::new("X-2");
        s.notes =
            "done when: the ledger shows it\nkeep the schema\nverify with: cargo test\n".into();
        let p = initial(&s, &[], "", &[]);
        assert!(
            p.contains("## Instructions from the developer\n\n- keep the schema\n"),
            "{p}"
        );
        assert!(!p.contains("- done when"), "{p}");
        assert!(
            p.contains("## Plan\n\n**Done when:** the ledger shows it\n\n**Verify with:** cargo test\n\n_The outline above"),
            "{p}"
        );
        assert!(p.ends_with("1. \n"), "{p}");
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
