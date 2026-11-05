//! `!design` and `!why` (K3, `docs/plans/kg-slice-3.md` sections 3 and
//! 4): the chat's two commands over the code graph.
//!
//! - `!design <question>` builds the neighbourhood of the question across
//!   every indexed repo on a worker (it embeds), packs it to `[chat]
//!   design_budget_tokens`, shows **only the counts** and waits for `y`
//!   on this view; `y` sends the question with the pack as the `design
//!   context` attachment and the design framing to `[chat] design_agent`
//!   (or the routed agent); when that turn finishes the view offers to
//!   save the answer as a decision note (`y` writes it on a worker
//!   through `ChatPane::note_writer`).
//! - `!why <symbol | path> [--explain]` resolves the symbol under the
//!   lock (store reads), then builds its card on a `kludge-chat-why`
//!   thread - `kludge kg why`'s card (`Index::why` / `Index::why_file`
//!   drawn by `kg_cmd::why_card` / `why_file_card`, the commits from
//!   `kg_cmd::commits_naming` / `commits_touching`), so the chat and the
//!   CLI cannot drift - merged in `tick`. `--explain` sends the card, the
//!   linked decisions and the code to the routed agent.
//!
//! Every piece of state here answers "which terminal asked", so it lives
//! on the view (`ViewKg`); the pane holds only the finished turns.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};

use crossterm::event::KeyCode;
use kludge_agents::index::Index;
use kludge_agents::router::MatchInput;
use kludge_kg::code_links;
use kludge_kg::{Packed, Symbol, est_tokens};
use kludge_storage::VectorStore;
use kludge_tab_api::Attachment;

use super::{ChatPane, ChatView, DESIGN_FRAMING, Entry, InFlightTurn, WHY_FRAMING};
use crate::kg_cmd::{self, WHY_NOTES, WHY_USES, parse_code_target, repo_label};

/// Longest title a saved decision takes from the question.
const DECISION_TITLE_CHARS: usize = 60;

/// This view's `!design` / `!why` state.
#[derive(Default)]
pub(super) struct ViewKg {
    /// The neighbourhood building on a worker.
    design_job: Option<DesignJob>,
    /// The counts shown, waiting for `y`.
    design_pending: Option<DesignPending>,
    /// The turn `y` sent, waiting for its answer.
    design_turn: Option<DesignTurn>,
    /// `design: save as decision note? y / n`.
    design_save: Option<DesignSave>,
    /// The note being written: its title, or the error.
    save_job: Option<Receiver<Result<String, String>>>,
    /// Cards building on `kludge-chat-why` threads.
    why_jobs: Vec<Receiver<WhyDone>>,
}

impl ViewKg {
    /// Work whose result will change the screen.
    pub(super) fn has_pending_work(&self) -> bool {
        self.design_job.is_some()
            || self.design_turn.is_some()
            || self.save_job.is_some()
            || !self.why_jobs.is_empty()
    }
}

/// What the design worker hands back.
struct DesignBuilt {
    packed: Packed,
    links: Vec<String>,
    /// The embed failed: text matches only, and why.
    vectors_unavailable: Option<String>,
}

struct DesignJob {
    question: String,
    rx: Receiver<Result<DesignBuilt, String>>,
}

struct DesignPending {
    question: String,
    packed: Packed,
    /// `repo:path#symbol` per symbol / file hit of the neighbourhood.
    links: Vec<String>,
}

struct DesignTurn {
    turn: u64,
    question: String,
    links: Vec<String>,
    repos: Vec<String>,
}

struct DesignSave {
    question: String,
    answer: String,
    links: Vec<String>,
    repos: Vec<String>,
}

/// The `design:` line shown before anything is sent: the pack's counts,
/// never its text.
pub(super) fn design_confirm_line(packed: &Packed) -> String {
    format!(
        "design: {} -> y to send, anything else cancels",
        packed.summary()
    )
}

/// `Decision: <question>`, the question on one line, cut at 60 chars.
fn decision_title(question: &str) -> String {
    let one: String = question.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut t: String = one.chars().take(DECISION_TITLE_CHARS).collect();
    if one.chars().count() > DECISION_TITLE_CHARS {
        t = t.trim_end().to_string();
    }
    format!("Decision: {t}")
}

/// The saved note's body: `## Context` (the question), `## Decision` (the
/// answer), `## Links` (one `[[repo:path#symbol]]` per line).
fn decision_body(question: &str, answer: &str, links: &[String]) -> String {
    let mut b = format!(
        "## Context\n{}\n\n## Decision\n{}\n",
        question.trim(),
        answer.trim()
    );
    if !links.is_empty() {
        b.push_str("\n## Links\n");
        for l in links {
            b.push_str(&format!("- [[{l}]]\n"));
        }
    }
    b
}

impl ChatPane {
    /// Set the decision-note writer (`notes_cmd::decision_writer`).
    #[cfg(feature = "tab-notes")]
    pub(crate) fn set_note_writer(&mut self, w: super::NoteWriter) {
        self.note_writer = Some(w);
    }

    /// Set the vector store `!why --explain` reads decision bodies from.
    pub(crate) fn set_notes_vec(&mut self, vec: Arc<dyn VectorStore>) {
        self.notes_vec = Some(vec);
    }

    /// `!design <question>`: the neighbourhood on a worker; the counts
    /// arrive in `tick`.
    pub(super) fn cmd_design(&mut self, rest: &[&str], view: &mut ChatView) {
        let question = rest.join(" ").trim().to_string();
        if question.is_empty() {
            self.transcript
                .push(Entry::Error("usage: !design <question>".into()));
            return;
        }
        if self.index.chunk_count() == 0 {
            self.transcript.push(Entry::Error(
                "design: no index yet - run !index first".into(),
            ));
            return;
        }
        if !self.embed.is_resident() {
            self.embed.begin_load();
        }
        let budget = self.config.chat.design_budget_tokens;
        let index = self.index.clone();
        let q = question.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("kludge-chat-design".into())
            .spawn(move || {
                let res = index
                    .neighbourhood(&q, &kludge_kg::NeighbourhoodOpts::default())
                    .map(|n| n.for_a_model())
                    .map(|n| DesignBuilt {
                        packed: n.pack(budget),
                        links: n.links(),
                        vectors_unavailable: n.vectors_unavailable.clone(),
                    });
                let _ = tx.send(res);
            });
        if let Err(e) = spawned {
            self.transcript
                .push(Entry::Error(format!("design: could not start: {e}")));
            return;
        }
        self.transcript.push(Entry::System(format!(
            "design: gathering the code graph around `{question}` ..."
        )));
        view.kg.design_job = Some(DesignJob { question, rx });
    }

    /// A pending `!design` confirm or save offer answers this key: `y`
    /// acts; any other key cancels it (`n` / `Esc` are then used up,
    /// other keys go on as usual); scrolling keeps it. Whether the key
    /// was used up.
    pub(super) fn kg_confirm_key(&mut self, code: KeyCode, view: &mut ChatView) -> bool {
        if !view.input.is_empty() {
            return false;
        }
        let scroll = matches!(
            code,
            KeyCode::Up
                | KeyCode::Down
                | KeyCode::PageUp
                | KeyCode::PageDown
                | KeyCode::Home
                | KeyCode::End
        );
        let consumed = matches!(code, KeyCode::Char('n') | KeyCode::Esc);
        if view.kg.design_pending.is_some() {
            if scroll {
                return false;
            }
            let Some(p) = view.kg.design_pending.take() else {
                return false;
            };
            if code == KeyCode::Char('y') {
                self.send_design(p, view);
                return true;
            }
            self.transcript
                .push(Entry::System("design: cancelled".into()));
            return consumed;
        }
        if view.kg.design_save.is_some() {
            if scroll {
                return false;
            }
            let Some(s) = view.kg.design_save.take() else {
                return false;
            };
            if code == KeyCode::Char('y') {
                self.save_design(s, view);
                return true;
            }
            self.transcript
                .push(Entry::System("design: not saved".into()));
            return consumed;
        }
        false
    }

    /// A command typed while a confirm waits cancels it.
    pub(super) fn kg_command_cancels(&mut self, view: &mut ChatView) {
        if view.kg.design_pending.take().is_some() {
            self.transcript
                .push(Entry::System("design: cancelled".into()));
        }
        if view.kg.design_save.take().is_some() {
            self.transcript
                .push(Entry::System("design: not saved".into()));
        }
    }

    /// Who answers a `!design` / `!why --explain` turn: `named` when set
    /// (it must be configured), else this view's pin, else the rules
    /// routing (never embeds). `(agent, why)`.
    fn kg_target(&mut self, named: &str, text: &str, view: &ChatView) -> Option<(String, String)> {
        let named = named.trim();
        if !named.is_empty() {
            if self.config.agent(named).is_none() {
                self.transcript.push(Entry::Error(format!(
                    "[chat] design_agent `{named}` is not a configured agent"
                )));
                return None;
            }
            return Some((named.to_string(), "[chat] design_agent".into()));
        }
        let input = MatchInput {
            prompt: text,
            tab_kind: None,
            extensions: Vec::new(),
        };
        let (targets, why) = self.pick_targets(&input, view, false);
        match targets.into_iter().next() {
            Some(a) => Some((a, why)),
            None => {
                self.transcript.push(Entry::Error(
                    "no agents configured - `kludge config edit` then !reload".into(),
                ));
                None
            }
        }
    }

    /// Send `text` to `agent` with one attachment and `framing` added to
    /// its system prompt; the turn id it is tracked by.
    fn send_framed(
        &mut self,
        agent: &str,
        why: &str,
        text: String,
        att: Attachment,
        framing: &'static str,
        view: &ChatView,
    ) -> Option<u64> {
        self.agents.set_ctx(view.ctx.clone());
        self.transcript.push(Entry::User(text.clone()));
        self.transcript
            .push(Entry::System(format!("router > {agent} ({why})")));
        if let Err(e) = self.agents.prompt_framed(
            agent,
            None,
            text.clone(),
            None,
            vec![att.clone()],
            Some(framing),
        ) {
            self.transcript.push(Entry::Error(format!("{agent}: {e}")));
            return None;
        }
        let turn = self.next_turn_id;
        self.next_turn_id += 1;
        let timeout_ms = self.config.agent(agent).map(|a| a.timeout_ms).unwrap_or(0);
        self.in_flight.insert(
            agent.to_string(),
            InFlightTurn {
                started: std::time::Instant::now(),
                timeout_ms,
                text,
                ctx: None,
                attachments: vec![att],
                rag: None,
                help: None,
                local_rag: None,
                help_sources: None,
                fallback_attempted: false,
                turn,
                framing: Some(framing),
            },
        );
        Some(turn)
    }

    /// `y` on the counts: the question goes out with the pack.
    fn send_design(&mut self, p: DesignPending, view: &mut ChatView) {
        let named = self.config.chat.design_agent.clone();
        let Some((agent, why)) = self.kg_target(&named, &p.question, view) else {
            return;
        };
        let repos: Vec<String> = p.packed.per_repo.iter().map(|(r, _)| r.clone()).collect();
        let att = Attachment::Text {
            label: "design context".into(),
            body: p.packed.text(),
        };
        if let Some(turn) =
            self.send_framed(&agent, &why, p.question.clone(), att, DESIGN_FRAMING, view)
        {
            view.kg.design_turn = Some(DesignTurn {
                turn,
                question: p.question,
                links: p.links,
                repos,
            });
        }
    }

    /// `y` on the save offer: the decision note, written on a worker.
    fn save_design(&mut self, s: DesignSave, view: &mut ChatView) {
        let Some(writer) = self.note_writer.clone() else {
            self.transcript
                .push(Entry::System("design: notes tab not built in".into()));
            return;
        };
        let title = decision_title(&s.question);
        let body = decision_body(&s.question, &s.answer, &s.links);
        let mut tags = vec!["decision".to_string()];
        for r in &s.repos {
            let t = format!("repo:{r}");
            if !tags.contains(&t) {
                tags.push(t);
            }
        }
        let cfg = self.config.notes.clone();
        let links = s.links;
        let t = title.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("kludge-chat-design-save".into())
            .spawn(move || {
                let _ = tx.send(writer(&t, &body, &links, &tags, &cfg).map(|_| t));
            });
        if let Err(e) = spawned {
            self.transcript
                .push(Entry::Error(format!("design: could not save: {e}")));
            return;
        }
        self.transcript
            .push(Entry::System(format!("design: saving `{title}` ...")));
        view.kg.save_job = Some(rx);
    }

    /// Merge this view's `!design` / `!why` results (the top of `tick`'s
    /// tail): the counts, the finished turn's save offer, the saved
    /// note, the cards.
    pub(super) fn drain_kg(&mut self, view: &mut ChatView) {
        if let Some(job) = view.kg.design_job.as_ref() {
            let res = match job.rx.try_recv() {
                Ok(r) => Some(r),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Err("the worker stopped".into())),
            };
            if let Some(res) = res
                && let Some(job) = view.kg.design_job.take()
            {
                if let Ok(DesignBuilt {
                    vectors_unavailable: Some(e),
                    ..
                }) = &res
                {
                    self.transcript.push(Entry::System(format!(
                        "design: {}",
                        kludge_kg::vectors_unavailable_line(e)
                    )));
                }
                match res {
                    Ok(b) if b.packed.sections.is_empty() => self.transcript.push(Entry::System(
                        "design: nothing in the index near that".into(),
                    )),
                    Ok(b) => {
                        self.transcript
                            .push(Entry::System(design_confirm_line(&b.packed)));
                        view.kg.design_pending = Some(DesignPending {
                            question: job.question,
                            packed: b.packed,
                            links: b.links,
                        });
                    }
                    Err(e) => self.transcript.push(Entry::Error(format!("design: {e}"))),
                }
            }
        }
        if let Some(t) = view.kg.design_turn.as_ref()
            && let Some(pos) = self.finished_turns.iter().position(|(id, _)| *id == t.turn)
        {
            let (_, answer) = self.finished_turns.remove(pos).unwrap_or_default();
            if let Some(t) = view.kg.design_turn.take()
                && let Some(answer) = answer.filter(|a| !a.trim().is_empty())
            {
                self.transcript
                    .push(Entry::System("design: save as decision note? y / n".into()));
                view.kg.design_save = Some(DesignSave {
                    question: t.question,
                    answer,
                    links: t.links,
                    repos: t.repos,
                });
            }
        }
        if let Some(rx) = view.kg.save_job.as_ref() {
            let res = match rx.try_recv() {
                Ok(r) => Some(r),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Err("the worker stopped".into())),
            };
            if let Some(res) = res {
                view.kg.save_job = None;
                match res {
                    Ok(title) => self.transcript.push(Entry::System(format!(
                        "design: saved decision note `{title}`"
                    ))),
                    Err(e) => self.transcript.push(Entry::Error(format!(
                        "design: could not save the note: {e}"
                    ))),
                }
            }
        }
        if !view.kg.why_jobs.is_empty() {
            let mut done: Vec<WhyDone> = Vec::new();
            view.kg.why_jobs.retain(|rx| match rx.try_recv() {
                Ok(d) => {
                    done.push(d);
                    false
                }
                Err(TryRecvError::Empty) => true,
                Err(TryRecvError::Disconnected) => false,
            });
            for d in done {
                for l in d.lines {
                    self.transcript.push(Entry::System(l));
                }
                if let Some(x) = d.explain {
                    self.send_why_explain(x, view);
                }
            }
        }
    }

    /// `!why <symbol | path> [--explain]`.
    pub(super) fn cmd_why(&mut self, rest: &[&str], view: &mut ChatView) {
        let explain = rest.contains(&"--explain");
        let target = rest
            .iter()
            .filter(|s| !s.starts_with("--"))
            .copied()
            .collect::<Vec<_>>()
            .join(" ");
        if target.trim().is_empty() {
            self.transcript.push(Entry::Error(
                "usage: !why <symbol | path | repo:path#qualname> [--explain]".into(),
            ));
            return;
        }
        // Store reads only: fine under the lock.
        let subject = match resolve_why(&self.index, &target, &view.ctx.cwd_buf()) {
            WhyResolved::One(s) => s,
            WhyResolved::Many(lines) => {
                for l in lines {
                    self.transcript.push(Entry::System(l));
                }
                return;
            }
            WhyResolved::None(msg) => {
                self.transcript.push(Entry::Error(msg));
                return;
            }
        };
        let budget = explain.then_some(self.config.chat.why_explain_budget_tokens);
        let (index, vec) = (self.index.clone(), self.notes_vec.clone());
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("kludge-chat-why".into())
            .spawn(move || {
                let done = build_why(&index, vec.as_deref(), &subject, budget);
                let _ = tx.send(done);
            });
        if let Err(e) = spawned {
            self.transcript
                .push(Entry::Error(format!("why: could not start: {e}")));
            return;
        }
        view.kg.why_jobs.push(rx);
    }

    /// `--explain`: the pack to the routed agent.
    fn send_why_explain(&mut self, x: WhyExplain, view: &mut ChatView) {
        if x.body.is_empty() {
            self.transcript.push(Entry::System(
                "why: the card alone passes [chat] why_explain_budget_tokens - not sent".into(),
            ));
            return;
        }
        let Some((agent, why)) = self.kg_target("", &x.question, view) else {
            return;
        };
        self.transcript
            .push(Entry::System(format!("why: {}", x.summary)));
        let att = Attachment::Text {
            label: "why context".into(),
            body: x.body,
        };
        let _ = self.send_framed(&agent, &why, x.question, att, WHY_FRAMING, view);
    }

    /// Arm `!design`'s confirm with `packed` (the glyph guard's screen).
    #[cfg(test)]
    pub(crate) fn arm_design_for_test(&mut self, view: &mut ChatView, packed: Packed) {
        self.transcript
            .push(Entry::System(design_confirm_line(&packed)));
        view.kg.design_pending = Some(DesignPending {
            question: "guard".into(),
            packed,
            links: Vec::new(),
        });
    }

    /// Push a card's lines (the glyph guard's screen).
    #[cfg(test)]
    pub(crate) fn push_lines_for_test(&mut self, lines: Vec<String>) {
        for l in lines {
            self.transcript.push(Entry::System(l));
        }
    }
}

/// What `!why` is about.
#[derive(Clone, Debug)]
pub(crate) enum WhySubject {
    Symbol(Symbol),
    /// A file: its root (canonical), repo-relative path and symbols.
    File {
        root: String,
        rel: String,
        symbols: Vec<Symbol>,
    },
}

enum WhyResolved {
    One(WhySubject),
    /// The candidates' lines.
    Many(Vec<String>),
    None(String),
}

/// The symbol (or file) `raw` names, from the index's tables.
fn resolve_why(index: &Index, raw: &str, cwd: &Path) -> WhyResolved {
    let (repo, head, sym) = parse_code_target(raw);
    let roots: Vec<String> = index
        .indexed_roots()
        .iter()
        .map(|r| r.display().to_string())
        .collect();
    let repo_root = match repo {
        Some(name) => match roots
            .iter()
            .find(|r| repo_label(r).eq_ignore_ascii_case(name))
        {
            Some(r) => Some(r.clone()),
            None => return WhyResolved::None(format!("why: no indexed repo named `{name}`")),
        },
        None => None,
    };
    let head = head.trim().trim_start_matches("./");
    let sym = sym.trim();
    if !sym.is_empty() {
        let q = if head.is_empty() {
            sym.to_string()
        } else {
            format!("{head}#{sym}")
        };
        return from_symbols(raw, index.symbol(repo_root.as_deref(), &q));
    }
    let looks_like_path = head.contains('/') || kludge_kg::lang_of(Path::new(head)).is_some();
    if looks_like_path {
        let in_roots: Vec<&String> = match &repo_root {
            Some(r) => vec![r],
            None => roots.iter().collect(),
        };
        let abs = if Path::new(head).is_absolute() {
            PathBuf::from(head)
        } else {
            cwd.join(head)
        };
        let abs = std::fs::canonicalize(&abs).unwrap_or(abs);
        for root in in_roots {
            let mut rels = vec![head.to_string()];
            if let Ok(r) = abs.strip_prefix(root) {
                rels.push(r.to_string_lossy().replace('\\', "/"));
            }
            for rel in rels {
                let symbols = index.symbols_in(root, &rel);
                if !symbols.is_empty() || Path::new(root).join(&rel).is_file() {
                    return WhyResolved::One(WhySubject::File {
                        root: root.clone(),
                        rel,
                        symbols,
                    });
                }
            }
        }
    }
    from_symbols(raw, index.symbol(repo_root.as_deref(), head))
}

fn from_symbols(raw: &str, found: Vec<Symbol>) -> WhyResolved {
    let mut uniq: Vec<Symbol> = Vec::new();
    for s in found {
        if !uniq
            .iter()
            .any(|u| u.repo == s.repo && u.path == s.path && u.qualname == s.qualname)
        {
            uniq.push(s);
        }
    }
    match uniq.len() {
        0 => WhyResolved::None(format!(
            "why: no symbol or indexed file named `{}`",
            raw.trim()
        )),
        1 => WhyResolved::One(WhySubject::Symbol(uniq.remove(0))),
        n => {
            let mut lines = vec![format!(
                "why: `{}` names {n} symbols - say which (!why repo:path#qualname):",
                raw.trim()
            )];
            for s in uniq.iter().take(20) {
                lines.push(format!(
                    "  {}  ({}, line {})",
                    code_links::link_text(repo_label(&s.repo), &s.path, &s.qualname),
                    s.kind.as_str(),
                    s.start
                ));
            }
            if n > 20 {
                lines.push(format!("  ... {} more", n - 20));
            }
            WhyResolved::Many(lines)
        }
    }
}

/// A finished card: its lines, and the `--explain` turn to send.
pub(crate) struct WhyDone {
    pub(crate) lines: Vec<String>,
    explain: Option<WhyExplain>,
}

struct WhyExplain {
    question: String,
    body: String,
    /// `N sections, ~T tokens (K left out)`.
    summary: String,
}

/// A card over sample data, drawn by the CLI's `why_card` (the glyph
/// guard's `chat:why` screen).
#[cfg(test)]
pub(crate) fn sample_why_card() -> Vec<String> {
    use kludge_kg::{Edge, NoteMention, NoteRef, SymbolId, SymbolKind, USES, WhyData};
    let root = "/r/api".to_string();
    let symbol = Symbol {
        repo: root.clone(),
        path: "app/users.py".into(),
        name: "find".into(),
        qualname: "UserRepo.find".into(),
        kind: SymbolKind::Method,
        start: 3,
        end: 6,
        signature: "def find(self, uid)".into(),
        doc: String::new(),
        depth: 2,
    };
    let id = SymbolId::of(&symbol);
    let edge = |src: SymbolId, dst: SymbolId, w| Edge {
        src,
        kind: USES.into(),
        dst,
        w,
    };
    let w = WhyData {
        decisions: vec![NoteRef {
            id: "n1".into(),
            title: "Decision: Client retries".into(),
            line: 10,
            repo: "api".into(),
            path: "app/users.py".into(),
            symbol: "UserRepo.find".into(),
        }],
        notes: vec![NoteMention {
            id: "n3".into(),
            title: "Onboarding checklist".into(),
        }],
        used_by: vec![edge(
            SymbolId {
                repo: root.clone(),
                path: "app/main.py".into(),
                qualname: "handler".into(),
            },
            id.clone(),
            2,
        )],
        uses: vec![edge(
            id,
            SymbolId {
                repo: "/r/web_lib".into(),
                path: "web_lib/http.py".into(),
                qualname: "Client.get".into(),
            },
            1,
        )],
        symbol,
    };
    let commits = Ok(vec![
        kg_cmd::Commit {
            sha: "a1b2c3d".into(),
            subject: "add find by id".into(),
            date: "2026-09-01".into(),
        },
        kg_cmd::Commit {
            sha: "9f8e7d6".into(),
            subject: "users repo".into(),
            date: "2026-08-20".into(),
        },
    ]);
    card_lines(&kg_cmd::why_card(&w, &commits).0)
}

/// A card's text as transcript lines: one per `\n` (no trailing empty
/// one), each char outside printable ASCII dropped, so a commit subject
/// or a note title cannot put a widened glyph on a transcript row.
fn card_lines(card: &str) -> Vec<String> {
    card.lines()
        .map(|l| {
            l.chars()
                .filter(|c| c.is_ascii() && !c.is_ascii_control())
                .collect()
        })
        .collect()
}

/// The source lines `start..=end` (1-based) of `root/rel`.
fn source_lines(root: &str, rel: &str, start: u32, end: u32) -> Option<String> {
    let text = std::fs::read_to_string(Path::new(root).join(rel)).ok()?;
    let from = start.saturating_sub(1) as usize;
    let take = (end.max(start) - start.min(end) + 1) as usize;
    let body: Vec<&str> = text.lines().skip(from).take(take).collect();
    (!body.is_empty()).then(|| body.join("\n"))
}

/// The card for `subject` (and, with `explain_budget`, the turn): the
/// CLI's (`Index::why` / `why_file`, `kg_cmd`'s renderers and `git log`).
/// Blocking: the `kludge-chat-why` thread.
pub(crate) fn build_why(
    index: &Index,
    vec: Option<&dyn VectorStore>,
    subject: &WhySubject,
    explain_budget: Option<usize>,
) -> WhyDone {
    let (root, rel, card, decided) = match subject {
        WhySubject::Symbol(s) => {
            let w = index.why(s, WHY_NOTES, WHY_USES);
            let commits = kg_cmd::commits_naming(Path::new(&s.repo), &s.name);
            let ids: Vec<String> = w.decisions.iter().map(|d| d.id.clone()).collect();
            (
                s.repo.clone(),
                s.path.clone(),
                kg_cmd::why_card(&w, &commits).0,
                ids,
            )
        }
        WhySubject::File { root, rel, symbols } => {
            let w = index.why_file(root, rel, symbols, WHY_NOTES, WHY_USES);
            let commits = kg_cmd::commits_touching(Path::new(root), rel);
            let ids: Vec<String> = w.decisions.iter().map(|d| d.id.clone()).collect();
            (
                root.clone(),
                rel.clone(),
                kg_cmd::why_file_card(&w, &commits),
                ids,
            )
        }
    };
    let lines = card_lines(&card);
    let repo = repo_label(&root).to_string();

    let explain = explain_budget.map(|budget| {
        let mut pieces: Vec<String> = vec![lines.join("\n")];
        // The linked decisions' bodies (the vector table's payloads).
        let payloads: HashMap<String, (String, String)> = if decided.is_empty() {
            HashMap::new()
        } else {
            vec.and_then(|v| v.list(kludge_storage::NOTES_TABLE, 100_000).ok())
                .unwrap_or_default()
                .into_iter()
                .map(|(id, p)| {
                    let s = |k: &str| p.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
                    (id, (s("title"), s("body_md")))
                })
                .collect()
        };
        let mut seen: Vec<&str> = Vec::new();
        for id in &decided {
            if seen.contains(&id.as_str()) {
                continue;
            }
            seen.push(id);
            if let Some((t, body)) = payloads.get(id) {
                pieces.push(format!(
                    "--- note: {t} ---\n{}",
                    kludge_kg::neighbourhood::cut_lines(body.trim_end())
                ));
            }
        }
        let code = match subject {
            WhySubject::Symbol(s) => source_lines(&root, &rel, s.start, s.end).map(|c| {
                format!(
                    "--- {repo}/{rel}:{}-{}  {} {} ---\n{}",
                    s.start,
                    s.end,
                    s.kind.as_str(),
                    s.qualname,
                    kludge_kg::neighbourhood::cut_lines(&c)
                )
            }),
            WhySubject::File { .. } => source_lines(&root, &rel, 1, u32::MAX / 2).map(|c| {
                format!(
                    "--- {repo}/{rel} ---\n{}",
                    kludge_kg::neighbourhood::cut_lines(&c)
                )
            }),
        };
        pieces.extend(code);
        let (body, sent, tokens) = pack_pieces(&pieces, budget);
        let left = pieces.len() - sent;
        let mut summary = format!(
            "{sent} section{}, ~{tokens} tokens",
            if sent == 1 { "" } else { "s" }
        );
        if left > 0 {
            summary.push_str(&format!(", {left} left out"));
        }
        let what = match subject {
            WhySubject::Symbol(s) => s.qualname.clone(),
            WhySubject::File { .. } => format!("{repo}/{rel}"),
        };
        WhyExplain {
            question: format!("why is {what} the way it is?"),
            body,
            summary,
        }
    });
    WhyDone { lines, explain }
}

/// `pieces` in order until the next would pass `budget` estimated tokens
/// (0 = no cap): `(text, how many, tokens)`.
fn pack_pieces(pieces: &[String], budget: usize) -> (String, usize, usize) {
    let mut out = String::new();
    let (mut n, mut tokens) = (0, 0);
    for p in pieces {
        let t = est_tokens(p) + 1;
        if budget > 0 && tokens + t > budget {
            break;
        }
        out.push_str(p);
        out.push_str("\n\n");
        tokens += t;
        n += 1;
    }
    (out, n, tokens)
}

#[cfg(test)]
mod tests;
