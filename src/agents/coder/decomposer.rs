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

use crate::agents::index::Hit;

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
    pub hits: &'a [Hit],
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

    if !input.hits.is_empty() {
        out.push_str(&format!(
            "[retrieved context — top {} match(es) by cosine similarity]\n",
            input.hits.len()
        ));
        for h in input.hits {
            let body: String = h
                .snippet
                .lines()
                .take(input.max_lines_per_hit.max(1))
                .collect::<Vec<_>>()
                .join("\n");
            out.push_str(&format!(
                "\n--- {} :: {}-{} (score {:.2}) ---\n",
                h.path, h.start_line, h.end_line, h.score
            ));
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
