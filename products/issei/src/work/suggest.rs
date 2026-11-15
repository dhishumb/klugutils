//! Which stored projects a story touches, asked of a local model
//! server (aalpaca, Ollama: the same wire as [`super::local`]) when the
//! pick-up has no repos for it yet. The model is sent the story's text
//! and, per stored project, its slug, name, root directory name and its
//! apps' ids and kinds (no paths, no env values, nothing else), and
//! answers a JSON array of slugs. Only slugs that exist are kept; the
//! chat offers them for the user to accept or replace. The model drafts
//! nothing else. No server, or an answer that names none of the
//! projects, is no suggestion: said in one plain line, never an error.

use std::time::Duration;

use serde::Serialize;
use serde_json::{Value, json};

use super::local::{self, LocalSpec};
use crate::model::{Project, Story};

/// The most slugs a suggestion keeps.
pub const MAX: usize = 5;
/// The story text sent is cut here (chars).
const STORY_CAP: usize = 8000;
/// One answer may take this long (a model may have to load first).
const TIMEOUT: Duration = Duration::from_secs(90);

/// A stored project as the model sees it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Candidate {
    pub slug: String,
    pub name: String,
    /// The root directory's name (not its path).
    pub dir: String,
    pub apps: Vec<CandidateApp>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CandidateApp {
    pub id: String,
    pub kind: String,
}

/// The candidates: every stored project.
pub fn candidates(projects: &[Project]) -> Vec<Candidate> {
    projects
        .iter()
        .map(|p| Candidate {
            slug: p.slug.clone(),
            name: p.name.clone(),
            dir: p
                .root
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            apps: p
                .apps
                .iter()
                .map(|a| CandidateApp {
                    id: a.app_id.clone(),
                    kind: serde_json::to_value(a.kind)
                        .ok()
                        .and_then(|v| v.as_str().map(String::from))
                        .unwrap_or_default(),
                })
                .collect(),
        })
        .collect()
}

/// The story as sent: `KEY: summary`, then the description, cut at
/// [`STORY_CAP`] chars.
pub fn story_text(story: &Story) -> String {
    let mut t = format!("{}: {}", story.key, story.summary);
    if !story.description.trim().is_empty() {
        t.push_str("\n\n");
        t.push_str(story.description.trim());
    }
    if t.chars().count() > STORY_CAP {
        t = t.chars().take(STORY_CAP).collect();
    }
    t
}

/// The marker the system message carries (`issei fake ollama` answers
/// it with a slug array).
pub const MARKER: &str = "JSON array of project slugs";

/// The two messages: the instruction, and the story with the projects.
pub fn messages(story: &str, cands: &[Candidate]) -> Value {
    let system = format!(
        "You match a work story to the code projects it touches. Answer with a {MARKER} \
         taken from the list, most likely first, at most {MAX}; answer [] when none fits. \
         Answer with the array only: no prose, no other names."
    );
    let projects = serde_json::to_string(cands).unwrap_or_else(|_| "[]".into());
    let user = format!("Story:\n{story}\n\nProjects (JSON):\n{projects}\n");
    json!([
        {"role": "system", "content": system},
        {"role": "user", "content": user},
    ])
}

/// The slugs in a model's answer that are candidates, in its order,
/// once each, at most [`MAX`]. A thinking model's `<think>` block is
/// skipped; the last JSON array of strings in the text is the answer
/// (an object with one array field is read too).
pub fn parse(answer: &str, cands: &[Candidate]) -> Vec<String> {
    let text = match answer.rfind("</think>") {
        Some(i) => &answer[i + "</think>".len()..],
        None => answer,
    };
    let mut found: Option<Vec<String>> = None;
    for (i, c) in text.char_indices() {
        if c != '[' {
            continue;
        }
        let mut de = serde_json::Deserializer::from_str(&text[i..]).into_iter::<Vec<Value>>();
        if let Some(Ok(v)) = de.next() {
            let names: Vec<String> = v
                .iter()
                .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
                .collect();
            if names.len() == v.len() {
                found = Some(names);
            }
        }
    }
    if found.is_none()
        && let Some(i) = text.find('{')
        && let Some(Ok(Value::Object(m))) = serde_json::Deserializer::from_str(&text[i..])
            .into_iter::<Value>()
            .next()
    {
        found = m.values().find_map(|v| {
            v.as_array().map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
                    .collect()
            })
        });
    }
    let mut out: Vec<String> = Vec::new();
    for n in found.unwrap_or_default() {
        if let Some(c) = cands.iter().find(|c| c.slug.eq_ignore_ascii_case(&n))
            && !out.contains(&c.slug)
        {
            out.push(c.slug.clone());
        }
        if out.len() == MAX {
            break;
        }
    }
    out
}

/// Ask the first local server that answers. `Ok` = the suggested slugs
/// (maybe none); `Err` = one plain line for the chat (the detail goes
/// to the log).
pub async fn ask(
    servers: &LocalSpec,
    story: &str,
    cands: &[Candidate],
) -> Result<Vec<String>, String> {
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(2))
        .build()
        .map_err(|e| e.to_string())?;
    let picked = local::probe(&client, servers).await.map_err(|why| {
        tracing::info!("repo suggestion: {why}");
        "no local model answered".to_string()
    })?;
    let body = json!({
        "model": picked.model,
        "messages": messages(story, cands),
        "stream": false,
        "options": {"temperature": 0},
    });
    let resp = client
        .post(format!("{}/api/chat", picked.url))
        .timeout(TIMEOUT)
        .json(&body)
        .send()
        .await
        .map_err(|e| {
            tracing::info!("repo suggestion: {}: {e}", picked.server);
            format!("{} did not answer", picked.label())
        })?;
    if !resp.status().is_success() {
        tracing::info!("repo suggestion: {} HTTP {}", picked.server, resp.status());
        return Err(format!("{} could not answer", picked.label()));
    }
    let text = resp.text().await.map_err(|e| {
        tracing::info!("repo suggestion: {}: {e}", picked.server);
        format!("{} did not answer", picked.label())
    })?;
    Ok(parse(&content(&text), cands))
}

/// The message text of a chat reply: one JSON object, or a stream of
/// them (one per line) whose pieces are joined.
fn content(body: &str) -> String {
    let mut out = String::new();
    for line in body.lines() {
        if let Ok(v) = serde_json::from_str::<Value>(line.trim())
            && let Some(c) = v["message"]["content"].as_str()
        {
            out.push_str(c);
        }
    }
    if out.is_empty()
        && let Ok(v) = serde_json::from_str::<Value>(body)
        && let Some(c) = v["message"]["content"].as_str()
    {
        out.push_str(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cands() -> Vec<Candidate> {
        ["apiserver", "web", "billing"]
            .iter()
            .map(|s| Candidate {
                slug: s.to_string(),
                name: s.to_string(),
                dir: s.to_string(),
                apps: vec![],
            })
            .collect()
    }

    #[test]
    fn only_known_slugs_are_kept_in_order_once() {
        let c = cands();
        assert_eq!(
            parse(r#"["web", "apiserver"]"#, &c),
            vec!["web", "apiserver"]
        );
        assert_eq!(
            parse(r#"Sure: ["Web", "ghost", "web", "billing"]"#, &c),
            vec!["web", "billing"]
        );
        assert_eq!(
            parse("<think>maybe [\"billing\"]</think>\n[\"apiserver\"]", &c),
            vec!["apiserver"]
        );
        assert_eq!(parse(r#"{"slugs": ["billing"]}"#, &c), vec!["billing"]);
        assert!(parse("[]", &c).is_empty());
        assert!(parse("I don't know", &c).is_empty());
        assert!(parse("[1, 2]", &c).is_empty());
    }

    #[test]
    fn the_prompt_carries_the_story_and_the_projects_only() {
        let mut s = Story::new("DEMO-1");
        s.summary = "Palindromes".into();
        s.description = "POST /text/palindrome".into();
        let t = story_text(&s);
        assert_eq!(t, "DEMO-1: Palindromes\n\nPOST /text/palindrome");
        let m = messages(&t, &cands());
        assert!(m[0]["content"].as_str().unwrap().contains(MARKER));
        let user = m[1]["content"].as_str().unwrap();
        assert!(user.contains("POST /text/palindrome"));
        assert!(
            user.contains(r#"{"slug":"apiserver","name":"apiserver","dir":"apiserver","apps":[]}"#)
        );
        let mut long = Story::new("X-1");
        long.description = "x".repeat(STORY_CAP * 2);
        assert_eq!(story_text(&long).chars().count(), STORY_CAP);
    }

    #[test]
    fn a_reply_is_one_object_or_a_stream() {
        assert_eq!(content(r#"{"message":{"content":"[\"a\"]"}}"#), "[\"a\"]");
        assert_eq!(
            content(
                "{\"message\":{\"content\":\"[\\\"a\"}}\n{\"message\":{\"content\":\"\\\"]\"}}\n"
            ),
            "[\"a\"]"
        );
    }
}
