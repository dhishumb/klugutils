//! Chat templates, picked from the GGUF's own `tokenizer.chat_template`.
//!
//! Upstream renders that Jinja text with `minijinja` (aalpaca-core's
//! `template.rs`, 1,300 lines with its Python-compat shims). kludge runs
//! two template families, so this module reads the template only to tell
//! which family it is and how its switches behave, and writes the format
//! in code:
//!
//! - **Llama 3** (`<|start_header_id|>`): Llama 3.1 / 3.2 Instruct. BOS,
//!   then a system header that always carries `Cutting Knowledge Date:
//!   December 2023` and `Today Date: <date_string>` - the template's own
//!   default (`26 Jul 2024`), as a render with no `strftime_now` gives it,
//!   so a prompt never changes with the calendar - then the system
//!   message; every message's content is trimmed.
//! - **ChatML** (`<|im_start|>`): Qwen 2 / 2.5 (a default system message
//!   when the conversation has none, read from the template), Qwen 3 and
//!   Qwen3-2507. A template that mentions `<think>` gets, with thinking
//!   off, the empty `<think>\n\n</think>\n\n` block after the generation
//!   prompt (the model's own non-thinking switch: the Hugging Face Qwen 3
//!   template writes it for `enable_thinking = false`; Ollama's `qwen3`
//!   GGUFs open `<think>\n` instead, which is replaced) - upstream's
//!   `render_chat` rule. With thinking on, a template whose generation
//!   prompt opens `<think>` keeps it open.
//!
//! The renderings are byte-compared with upstream's Jinja rendering of
//! the real templates (llama3.2:3b, llama3.1:8b and qwen3:4b's, in
//! `template_fixtures/`) in this module's tests. Anything else renders as
//! `Plain` (`role: content` lines), which a chat model answers badly but
//! never refuses.

use std::fmt;

/// Who wrote a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    System,
    User,
    Assistant,
}

impl Role {
    fn as_str(self) -> &'static str {
        match self {
            Role::System => "system",
            Role::User => "user",
            Role::Assistant => "assistant",
        }
    }
}

/// One message of a conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatMessage {
    pub role: Role,
    pub content: String,
}

impl ChatMessage {
    /// A system message.
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: Role::System,
            content: content.into(),
        }
    }

    /// A user message.
    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: Role::User,
            content: content.into(),
        }
    }

    /// An assistant message (history).
    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            role: Role::Assistant,
            content: content.into(),
        }
    }
}

/// The template family a model's GGUF names, with its switches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatTemplate {
    /// Llama 3.x Instruct; `date`: the template's `date_string` default.
    Llama3 { date: String },
    /// ChatML (Qwen). `default_system`: the system message the template
    /// writes when the conversation has none (Qwen 2.5's "You are Qwen,
    /// ..."); `think_block`: the template mentions `<think>`, so a reply
    /// with thinking off opens with the empty block; `opens_think`: its
    /// generation prompt opens `<think>` (Ollama's Qwen 3).
    ChatMl {
        default_system: Option<String>,
        think_block: bool,
        opens_think: bool,
    },
    /// No template this module knows: `role: content` lines.
    Plain,
}

impl fmt::Display for ChatTemplate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ChatTemplate::Llama3 { .. } => write!(f, "llama3"),
            ChatTemplate::ChatMl {
                think_block: true, ..
            } => write!(f, "chatml (thinking model)"),
            ChatTemplate::ChatMl { .. } => write!(f, "chatml"),
            ChatTemplate::Plain => write!(f, "plain"),
        }
    }
}

/// The Llama 3 templates' `date_string` default.
const LLAMA3_DEFAULT_DATE: &str = "26 Jul 2024";
/// The literal Qwen 2 / 2.5 templates write the system message after.
const QWEN_DEFAULT_SYSTEM_PREFIX: &str = "'<|im_start|>system\\n";

impl ChatTemplate {
    /// The family of a GGUF's `tokenizer.chat_template` text (`None`: the
    /// GGUF carries none, and `arch` decides).
    pub fn detect(template: Option<&str>, arch: &str) -> Self {
        let Some(t) = template else {
            return match arch {
                "llama" => ChatTemplate::Llama3 {
                    date: LLAMA3_DEFAULT_DATE.into(),
                },
                "qwen2" | "qwen3" => ChatTemplate::ChatMl {
                    default_system: None,
                    think_block: false,
                    opens_think: false,
                },
                _ => ChatTemplate::Plain,
            };
        };
        if t.contains("<|start_header_id|>") {
            return ChatTemplate::Llama3 {
                date: llama3_date(t),
            };
        }
        if t.contains("<|im_start|>") {
            let gen_prompt = t.rfind("add_generation_prompt").map_or("", |i| &t[i..]);
            return ChatTemplate::ChatMl {
                default_system: default_system(t),
                think_block: t.contains("<think>"),
                opens_think: gen_prompt.contains("<think>") && !gen_prompt.contains("</think>"),
            };
        }
        ChatTemplate::Plain
    }

    /// Whether the model reasons before answering unless told not to.
    pub fn thinks(&self) -> bool {
        matches!(self, ChatTemplate::ChatMl { think_block: true, .. })
    }

    /// The prompt for `messages`, ending with the assistant's generation
    /// prompt. `think`: whether a thinking model may reason (kludge
    /// passes `false`). Message text is written as given: the caller
    /// protects control strings in it first ([`crate::Model`] does).
    pub fn render(&self, messages: &[ChatMessage], think: bool) -> String {
        match self {
            ChatTemplate::Llama3 { date } => render_llama3(messages, date),
            ChatTemplate::ChatMl {
                default_system,
                think_block,
                opens_think,
            } => {
                let mut out = render_chatml(messages, default_system.as_deref());
                if !think && *think_block {
                    out.push_str("<think>\n\n</think>\n\n");
                } else if think && *opens_think {
                    out.push_str("<think>\n");
                }
                out
            }
            ChatTemplate::Plain => render_plain(messages),
        }
    }

    /// The strings that end a reply besides the vocabulary's end tokens:
    /// the next turn's opener, should a model write it as text.
    pub fn stop_strings(&self) -> &'static [&'static str] {
        match self {
            ChatTemplate::Llama3 { .. } => &["<|eot_id|>", "<|start_header_id|>"],
            ChatTemplate::ChatMl { .. } => &["<|im_end|>", "<|im_start|>"],
            ChatTemplate::Plain => &["\nuser:", "\nsystem:"],
        }
    }
}

/// A Llama 3 template's `set date_string = "26 Jul 2024"` default.
fn llama3_date(t: &str) -> String {
    t.find("date_string = \"")
        .map(|i| &t[i + "date_string = \"".len()..])
        .and_then(|rest| rest.find('"').map(|j| rest[..j].to_string()))
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| LLAMA3_DEFAULT_DATE.to_string())
}

/// The default system message of a Qwen 2 / 2.5 template: the literal in
/// its `else` branch, `'<|im_start|>system\nYou are Qwen, ...<|im_end|>\n'`.
fn default_system(t: &str) -> Option<String> {
    let mut rest = t;
    while let Some(i) = rest.find(QWEN_DEFAULT_SYSTEM_PREFIX) {
        let after = &rest[i + QWEN_DEFAULT_SYSTEM_PREFIX.len()..];
        // `'<|im_start|>system\n' + messages[0]...` writes the
        // conversation's own system message: skip it.
        if let Some(end) = after.find("<|im_end|>") {
            let text = &after[..end];
            if !text.contains('\'') && !text.contains('{') && !text.is_empty() {
                return Some(text.to_string());
            }
        }
        rest = after;
    }
    None
}

fn render_llama3(messages: &[ChatMessage], date: &str) -> String {
    let (system, rest) = match messages.first() {
        Some(m) if m.role == Role::System => (m.content.trim(), &messages[1..]),
        _ => ("", messages),
    };
    let mut out = String::from("<|begin_of_text|><|start_header_id|>system<|end_header_id|>\n\n");
    out.push_str("Cutting Knowledge Date: December 2023\n");
    out.push_str(&format!("Today Date: {date}\n\n"));
    out.push_str(system);
    out.push_str("<|eot_id|>");
    for m in rest {
        out.push_str("<|start_header_id|>");
        out.push_str(m.role.as_str());
        out.push_str("<|end_header_id|>\n\n");
        out.push_str(m.content.trim());
        out.push_str("<|eot_id|>");
    }
    out.push_str("<|start_header_id|>assistant<|end_header_id|>\n\n");
    out
}

fn render_chatml(messages: &[ChatMessage], default_system: Option<&str>) -> String {
    let mut out = String::new();
    let has_system = messages.first().is_some_and(|m| m.role == Role::System);
    if !has_system {
        if let Some(s) = default_system {
            out.push_str("<|im_start|>system\n");
            out.push_str(s);
            out.push_str("<|im_end|>\n");
        }
    }
    for m in messages {
        out.push_str("<|im_start|>");
        out.push_str(m.role.as_str());
        out.push('\n');
        out.push_str(&m.content);
        out.push_str("<|im_end|>\n");
    }
    out.push_str("<|im_start|>assistant\n");
    out
}

fn render_plain(messages: &[ChatMessage]) -> String {
    let mut out = String::new();
    for m in messages {
        out.push_str(m.role.as_str());
        out.push_str(": ");
        out.push_str(&m.content);
        out.push('\n');
    }
    out.push_str("assistant: ");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn convo() -> Vec<ChatMessage> {
        vec![
            ChatMessage::system("You write git commit messages."),
            ChatMessage::user("Write a commit message for the staged change.\n\n  diff  "),
        ]
    }

    /// Upstream's minijinja rendering (aalpaca 6252f9b `aalpaca-core`
    /// `environment`, no `date_string`) of llama3.2:3b's and llama3.1:8b's
    /// own templates for [`convo`]; both render the same text.
    #[test]
    fn llama3_template_matches_its_reference() {
        let want = include_str!("template_fixtures/llama3.rendered");
        for tpl in [
            include_str!("template_fixtures/llama3.2.jinja"),
            include_str!("template_fixtures/llama3.1.jinja"),
        ] {
            let t = ChatTemplate::detect(Some(tpl), "llama");
            assert_eq!(
                t,
                ChatTemplate::Llama3 {
                    date: "26 Jul 2024".into()
                }
            );
            assert_eq!(t.render(&convo(), false), want);
            assert_eq!(t.render(&convo(), true), want, "no think switch");
        }
    }

    /// Upstream's rendering of qwen3:4b's template (Ollama's, which opens
    /// `<think>\n` in its generation prompt) with thinking off and on.
    #[test]
    fn qwen3_template_with_think_off_has_the_empty_think_block() {
        let tpl = include_str!("template_fixtures/qwen3.jinja");
        let t = ChatTemplate::detect(Some(tpl), "qwen3");
        assert_eq!(
            t,
            ChatTemplate::ChatMl {
                default_system: None,
                think_block: true,
                opens_think: true,
            }
        );
        let off = t.render(&convo(), false);
        assert_eq!(off, include_str!("template_fixtures/qwen3.think-off.rendered"));
        assert!(off.ends_with("<|im_start|>assistant\n<think>\n\n</think>\n\n"));
        let on = t.render(&convo(), true);
        assert_eq!(on, include_str!("template_fixtures/qwen3.think-on.rendered"));
    }

    #[test]
    fn a_qwen25_template_supplies_its_default_system_message() {
        let tpl = "{%- if messages[0]['role'] == 'system' %}\n        {{- '<|im_start|>system\\n' + messages[0]['content'] + '<|im_end|>\\n' }}\n    {%- else %}\n        {{- '<|im_start|>system\\nYou are Qwen, created by Alibaba Cloud. You are a helpful assistant.<|im_end|>\\n' }}\n    {%- endif %}\n{%- if add_generation_prompt %}\n    {{- '<|im_start|>assistant\\n' }}\n{%- endif %}";
        let t = ChatTemplate::detect(Some(tpl), "qwen2");
        assert_eq!(
            t,
            ChatTemplate::ChatMl {
                default_system: Some(
                    "You are Qwen, created by Alibaba Cloud. You are a helpful assistant.".into()
                ),
                think_block: false,
                opens_think: false,
            }
        );
        let r = t.render(&[ChatMessage::user("hi")], false);
        assert_eq!(
            r,
            "<|im_start|>system\nYou are Qwen, created by Alibaba Cloud. You are a helpful assistant.<|im_end|>\n<|im_start|>user\nhi<|im_end|>\n<|im_start|>assistant\n"
        );
    }

    #[test]
    fn no_template_falls_back_by_architecture() {
        assert!(matches!(
            ChatTemplate::detect(None, "llama"),
            ChatTemplate::Llama3 { .. }
        ));
        assert_eq!(ChatTemplate::detect(None, "gpt2"), ChatTemplate::Plain);
        assert_eq!(
            ChatTemplate::Plain.render(&[ChatMessage::user("hi")], false),
            "user: hi\nassistant: "
        );
    }
}
