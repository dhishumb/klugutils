//! Phase-D decomposer.
//!
//! Builds a prompt that asks the planner agent to break a user
//! utterance into ordered, small steps. The planner is expected to
//! return a JSON `CoderPlan` inside `<coder-plan>...</coder-plan>`
//! tags; we parse it and hand a card to the chat pane for user
//! confirmation.
//!
//! Iterative execution of those steps is Phase E. Phase D ends at the
//! confirmation prompt.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::index::Hit;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CoderPlan {
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub steps: Vec<CoderStep>,
    #[serde(default)]
    pub confidence: f32,
    #[serde(skip)]
    pub author: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CoderStep {
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub intent: StepIntent,
    #[serde(default)]
    pub target_files: Vec<PathBuf>,
    #[serde(default)]
    pub hints: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StepIntent {
    Edit,
    Create,
    Investigate,
    Run,
    #[default]
    Other,
}

impl StepIntent {
    pub fn label(self) -> &'static str {
        match self {
            Self::Edit => "edit",
            Self::Create => "create",
            Self::Investigate => "investigate",
            Self::Run => "run",
            Self::Other => "other",
        }
    }
}

pub struct PromptInputs<'a> {
    pub utterance: &'a str,
    pub rules_block: &'a str,
    pub repo_root: &'a str,
    pub test_command: &'a [String],
    pub test_source: &'a str,
    pub planner: &'a str,
    pub coder: &'a str,
    pub reviewer: &'a str,
    /// The retrieved hits: the row labels, and the context itself when
    /// `context` is empty.
    pub hits: &'a [Hit],
    /// The retrieved context already packed to a budget (the code graph
    /// around the request: decisions, definitions, the repo layouts,
    /// chunks - `kludge_kg::Packed::text`). Sent in place of the per-hit
    /// snippets when non-empty.
    pub context: &'a str,
    /// The target repo's layout (its hub: package, entry points, the
    /// top-level entries). Empty when the repo has none yet.
    pub dir_map: &'a str,
    pub max_steps: usize,
    pub max_lines_per_hit: usize,
}

/// Build the planner-role user prompt. Self-contained — system prompt
/// + user prompt all bundled in `text`. The configured agent
/// `system_prompt` (if any) is concatenated by the agent layer
/// before this.
pub fn build_prompt(input: &PromptInputs<'_>) -> String {
    let mut out = String::new();
    out.push_str(
        "You are the planner for kludge's coding-agent loop. Your job is to take \
        a user request and break it into a small ordered sequence of focused \
        steps that a coding agent can execute one at a time.\n\n",
    );

    out.push_str("[user request]\n");
    out.push_str(input.utterance);
    out.push_str("\n\n");

    if !input.rules_block.trim().is_empty() {
        out.push_str("[active project rules]\n");
        out.push_str(input.rules_block);
        out.push_str("\n\n");
    }

    out.push_str("[detected workspace]\n");
    out.push_str(&format!("- repo root: {}\n", input.repo_root));
    if input.test_command.is_empty() {
        out.push_str("- test command: (none configured)\n");
    } else {
        out.push_str(&format!(
            "- test command: {} ({})\n",
            input.test_command.join(" "),
            input.test_source
        ));
    }
    out.push_str(&format!("- planner role: {}\n", input.planner));
    out.push_str(&format!("- coder role:   {}\n", input.coder));
    out.push_str(&format!("- reviewer role: {}\n", input.reviewer));
    out.push('\n');

    if !input.dir_map.trim().is_empty() {
        out.push_str("[repo layout - the target repo's hub, from !index]\n");
        out.push_str(input.dir_map);
        if !input.dir_map.ends_with('\n') {
            out.push('\n');
        }
        out.push('\n');
    }

    if !input.context.trim().is_empty() {
        out.push_str(&format!(
            "[retrieved context - the code graph around the request ({} match(es)): decisions, definitions, repo layouts, code]\n",
            input.hits.len()
        ));
        out.push_str(input.context);
        if !input.context.ends_with('\n') {
            out.push('\n');
        }
        out.push('\n');
    } else if !input.hits.is_empty() {
        out.push_str(&format!(
            "[retrieved context - top {} match(es), hybrid search]\n",
            input.hits.len()
        ));
        for h in input.hits {
            let body: String = h
                .snippet
                .lines()
                .take(input.max_lines_per_hit.max(1))
                .collect::<Vec<_>>()
                .join("\n");
            out.push_str(&hit_header(h));
            out.push_str(&body);
            if body.ends_with('\n') {
                // already terminated
            } else {
                out.push('\n');
            }
        }
        out.push('\n');
    }

    out.push_str("[output format]\n");
    out.push_str(
        "Respond with a brief plain-text reasoning paragraph (optional, keep it short), \
        then your plan as JSON wrapped in <coder-plan>...</coder-plan> tags:\n\n",
    );
    out.push_str(
        "<coder-plan>\n\
        {\n\
          \"summary\": \"one-line description of the overall change\",\n\
          \"confidence\": 0.0-1.0,\n\
          \"steps\": [\n\
            {\n\
              \"description\": \"what should happen, 1-2 sentences\",\n\
              \"intent\": \"edit\",\n\
              \"target_files\": [\"src/foo.rs\"],\n\
              \"hints\": [\"short tip for the coder, optional\"]\n\
            }\n\
          ]\n\
        }\n\
        </coder-plan>\n\n",
    );
    out.push_str("Constraints:\n");
    out.push_str(&format!(
        "- Up to {} steps. Fewer is better; combine related edits when sensible.\n",
        input.max_steps
    ));
    out.push_str(
        "- Each step should be small enough that one coding-agent prompt can produce it.\n\
        - intent must be one of: \"edit\", \"create\", \"investigate\", \"run\", \"other\".\n\
        - target_files must be repo-relative paths.\n\
        - If you can't determine target files, use intent \"investigate\" with no \
          target_files; the coder agent will look first.\n",
    );
    out
}

pub struct StepPromptInputs<'a> {
    pub step: &'a CoderStep,
    pub step_index: usize,
    pub total_steps: usize,
    pub utterance: &'a str,
    pub rules_block: &'a str,
    pub repo_root: &'a str,
    pub hits: &'a [Hit],
    /// The step's retrieved context packed to a budget; sent in place of
    /// the per-hit snippets when non-empty (see [`PromptInputs::context`]).
    pub context: &'a str,
    pub max_lines_per_hit: usize,
}

/// Build the coder-role user prompt for one step. Self-contained so
/// the agent layer's `system_prompt` (if any) is concatenated by the
/// agent layer, not by us.
pub fn build_step_prompt(input: &StepPromptInputs<'_>) -> String {
    let mut out = String::new();
    out.push_str(
        "You are the coder agent for kludge's coding-agent loop. Your job is \
        to implement one focused step from a larger plan.\n\n",
    );

    out.push_str(&format!(
        "[step {}/{}]\n",
        input.step_index + 1,
        input.total_steps
    ));
    out.push_str(&format!("intent:       {}\n", input.step.intent.label()));
    out.push_str(&format!("description:  {}\n", input.step.description));
    if !input.step.target_files.is_empty() {
        let targets = input
            .step
            .target_files
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(", ");
        out.push_str(&format!("target files: {targets}\n"));
    }
    if !input.step.hints.is_empty() {
        out.push_str("hints:\n");
        for h in &input.step.hints {
            out.push_str(&format!("  - {h}\n"));
        }
    }
    out.push('\n');

    out.push_str("[user request - overall task this step belongs to]\n");
    out.push_str(input.utterance);
    out.push_str("\n\n");

    if !input.rules_block.trim().is_empty() {
        out.push_str("[active project rules]\n");
        out.push_str(input.rules_block);
        out.push_str("\n\n");
    }

    out.push_str("[detected workspace]\n");
    out.push_str(&format!("- repo root: {}\n\n", input.repo_root));

    if !input.context.trim().is_empty() {
        out.push_str(&format!(
            "[focused context - the code graph around this step ({} match(es))]\n",
            input.hits.len()
        ));
        out.push_str(input.context);
        if !input.context.ends_with('\n') {
            out.push('\n');
        }
        out.push('\n');
    } else if !input.hits.is_empty() {
        out.push_str(&format!(
            "[focused context - top {} match(es), hybrid search]\n",
            input.hits.len()
        ));
        for h in input.hits {
            let body: String = h
                .snippet
                .lines()
                .take(input.max_lines_per_hit.max(1))
                .collect::<Vec<_>>()
                .join("\n");
            out.push_str(&hit_header(h));
            out.push_str(&body);
            if !body.ends_with('\n') {
                out.push('\n');
            }
        }
        out.push('\n');
    }

    out.push_str("[output format]\n");
    out.push_str(
        "Return your changes as JSON inside a `<plan>...</plan>` block, using \
        the kludge plan schema. For an edit step, include the full new content \
        for each target file. You may also include `kind: \"run\"` steps to \
        verify (`command: \"cargo check\"`, etc.). For investigation steps, use \
        `kind: \"read\"` or `kind: \"question\"` with no content. The user \
        confirms each entry before kludge writes anything.\n\n",
    );
    out.push_str(
        "<plan>\n\
        {\n\
          \"summary\": \"what this step changes\",\n\
          \"confidence\": 0.0-1.0,\n\
          \"steps\": [\n\
            {\n\
              \"kind\": \"edit\",\n\
              \"target\": \"src/foo.rs\",\n\
              \"description\": \"what changed in this file\",\n\
              \"content\": \"<full new content of src/foo.rs>\"\n\
            },\n\
            {\n\
              \"kind\": \"run\",\n\
              \"description\": \"verify\",\n\
              \"command\": \"cargo check\"\n\
            }\n\
          ]\n\
        }\n\
        </plan>\n",
    );
    out
}

pub struct RetryPromptInputs<'a> {
    pub step: &'a CoderStep,
    pub step_index: usize,
    pub total_steps: usize,
    pub utterance: &'a str,
    pub rules_block: &'a str,
    pub repo_root: &'a str,
    pub test_command: &'a [String],
    pub exit_code: i32,
    pub stdout: &'a str,
    pub stderr: &'a str,
    pub retries_used: usize,
    pub max_retries: usize,
}

pub fn build_retry_prompt(input: &RetryPromptInputs<'_>) -> String {
    let mut out = String::new();
    out.push_str(
        "Your previous attempt at this step left the test command failing. \
        Use the captured output below to figure out what's wrong, and respond \
        with a corrected `<plan>` that fixes it.\n\n",
    );
    out.push_str(&format!(
        "[step {}/{}]\n",
        input.step_index + 1,
        input.total_steps
    ));
    out.push_str(&format!("intent:       {}\n", input.step.intent.label()));
    out.push_str(&format!("description:  {}\n", input.step.description));
    if !input.step.target_files.is_empty() {
        let targets = input
            .step
            .target_files
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(", ");
        out.push_str(&format!("target files: {targets}\n"));
    }
    out.push('\n');

    out.push_str("[user request]\n");
    out.push_str(input.utterance);
    out.push_str("\n\n");

    if !input.rules_block.trim().is_empty() {
        out.push_str("[active project rules]\n");
        out.push_str(input.rules_block);
        out.push_str("\n\n");
    }

    out.push_str("[test command]\n");
    if input.test_command.is_empty() {
        out.push_str("(none)\n");
    } else {
        out.push_str(&format!("$ {}\n", input.test_command.join(" ")));
    }
    out.push_str(&format!("\n[exit] {}\n", input.exit_code));
    if !input.stdout.trim().is_empty() {
        out.push_str("\n[stdout]\n");
        out.push_str(&clamp_lines(input.stdout, 120));
        out.push('\n');
    }
    if !input.stderr.trim().is_empty() {
        out.push_str("\n[stderr]\n");
        out.push_str(&clamp_lines(input.stderr, 120));
        out.push('\n');
    }

    out.push_str(&format!(
        "\n[detected workspace]\n- repo root: {}\n",
        input.repo_root
    ));
    out.push_str(&format!(
        "\nThis is retry {} of {}. Reply with a corrected JSON plan inside \
        `<plan>...</plan>` that addresses the failure.\n",
        input.retries_used + 1,
        input.max_retries
    ));
    out
}

pub struct ReviewPromptInputs<'a> {
    pub step: &'a CoderStep,
    pub step_index: usize,
    pub total_steps: usize,
    pub utterance: &'a str,
    pub rules_block: &'a str,
    pub repo_root: &'a str,
    /// Each element is `(repo-relative path, current on-disk content)`.
    pub touched_files: &'a [(String, String)],
    pub max_lines_per_file: usize,
}

pub fn build_review_prompt(input: &ReviewPromptInputs<'_>) -> String {
    let mut out = String::new();
    out.push_str(
        "You are the reviewer for kludge's coding-agent loop. The coder just \
        finished a step. Skim the changed files, compare them to the project \
        rules, and write a short list of advisory notes the user should \
        consider. Be concise - bullet points, no fluff. Mark each note with \
        [info] / [warn] / [block] depending on severity. The user will not \
        re-run the step automatically; they'll re-prompt if anything looks \
        off.\n\n",
    );
    out.push_str(&format!(
        "[step {}/{}]\n",
        input.step_index + 1,
        input.total_steps
    ));
    out.push_str(&format!("intent:       {}\n", input.step.intent.label()));
    out.push_str(&format!("description:  {}\n\n", input.step.description));

    out.push_str("[user request]\n");
    out.push_str(input.utterance);
    out.push_str("\n\n");

    if !input.rules_block.trim().is_empty() {
        out.push_str("[active project rules]\n");
        out.push_str(input.rules_block);
        out.push_str("\n\n");
    }

    out.push_str(&format!(
        "[detected workspace]\n- repo root: {}\n\n",
        input.repo_root
    ));

    if input.touched_files.is_empty() {
        out.push_str("[changed files]\n(none - the step did not touch any files)\n");
    } else {
        out.push_str(&format!(
            "[changed files - {} file(s), capped to {} lines each]\n",
            input.touched_files.len(),
            input.max_lines_per_file
        ));
        for (path, content) in input.touched_files {
            let body: String = content
                .lines()
                .take(input.max_lines_per_file.max(1))
                .collect::<Vec<_>>()
                .join("\n");
            out.push_str(&format!("\n--- {} ---\n", path));
            out.push_str(&body);
            if !body.ends_with('\n') {
                out.push('\n');
            }
        }
    }

    out.push_str(
        "\n[output]\n\
        Plain text. Bullet points like:\n\
        - [warn] src/foo.rs:42 - `.unwrap()` in production path; propagate the error.\n\
        - [info] src/bar.rs - consider extracting the kv renderer.\n",
    );
    out
}

fn clamp_lines(text: &str, max_lines: usize) -> String {
    let lines: Vec<&str> = text.lines().take(max_lines).collect();
    if text.lines().count() > max_lines {
        format!("{}\n... (truncated)", lines.join("\n"))
    } else {
        lines.join("\n")
    }
}

/// Pull the JSON `CoderPlan` out of an agent's response. Looks for
/// `<coder-plan>...</coder-plan>` first; falls back to `<plan>...</plan>`
/// when the planner deviated from the strict tag.
pub fn extract_coder_plan(body: &str, author: &str) -> Option<CoderPlan> {
    for tag in ["<coder-plan>", "<plan>"] {
        if let Some(plan) = extract_block(body, tag, &tag.replace('<', "</")) {
            let mut plan = plan;
            plan.author = author.to_string();
            return Some(plan);
        }
    }
    None
}

fn extract_block(body: &str, open: &str, close: &str) -> Option<CoderPlan> {
    let lower = body.to_ascii_lowercase();
    let start = lower.find(open)?;
    let after = start + open.len();
    let close_rel = lower[after..].find(close)?;
    let raw = body.get(after..after + close_rel)?.trim();
    serde_json::from_str::<CoderPlan>(raw).ok()
}

/// A retrieved chunk's header line: `--- path :: start-end  kind
/// qualname (score s) ---`, the symbol only when the chunk has one.
fn hit_header(h: &Hit) -> String {
    let sym = h
        .symbol_label()
        .map(|l| format!("  {l}"))
        .unwrap_or_default();
    format!(
        "\n--- {} :: {}-{}{sym} (score {:.2}) ---\n",
        h.path, h.start_line, h.end_line, h.score
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit() -> Hit {
        Hit {
            repo_root: "/r/api".into(),
            path: "users.py".into(),
            start_line: 1,
            end_line: 2,
            score: 0.5,
            snippet: "def find():\n    raw snippet line\n".into(),
            symbol: Some("find".into()),
            kind: Some("function".into()),
            fused: 0.5,
            ..Default::default()
        }
    }

    /// A packed context replaces the per-hit snippets in both prompts;
    /// without one the snippets are sent as before.
    #[test]
    fn the_packed_context_replaces_the_per_hit_snippets() {
        let hits = [hit()];
        let plan = |context: &str| {
            build_prompt(&PromptInputs {
                utterance: "u",
                rules_block: "",
                repo_root: "/r/api",
                test_command: &[],
                test_source: "",
                planner: "p",
                coder: "c",
                reviewer: "r",
                hits: &hits,
                context,
                dir_map: "repo: api\npackage: api\n",
                max_steps: 3,
                max_lines_per_hit: 60,
            })
        };
        let packed = plan("--- definitions ---\ndef find()  api/users.py:1\n");
        assert!(packed.contains("the code graph around the request (1 match(es))"));
        assert!(packed.contains("--- definitions ---"));
        assert!(!packed.contains("raw snippet line"));
        assert!(packed.contains("[repo layout - the target repo's hub, from !index]\nrepo: api\n"));
        assert!(plan("").contains("raw snippet line"));
        let step = |context: &str| {
            build_step_prompt(&StepPromptInputs {
                step: &CoderStep::default(),
                step_index: 0,
                total_steps: 1,
                utterance: "u",
                rules_block: "",
                repo_root: "/r/api",
                hits: &hits,
                context,
                max_lines_per_hit: 60,
            })
        };
        assert!(!step("ctx body\n").contains("raw snippet line"));
        assert!(step("ctx body\n").contains("ctx body"));
        assert!(step("").contains("raw snippet line"));
    }
}
