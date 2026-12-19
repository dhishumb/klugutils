//! Picking a story up: the flow from a story to a running agent, in
//! stages the Agent tab's chat walks through and shows.
//!
//! 1. **Repos.** issei asks which repos the story touches (one line
//!    each: a stored project, a directory, a git URL, or a note for the
//!    agent). A story with none gets a suggestion from a local model
//!    when one answers (`work::suggest`); an empty line accepts it.
//! 2. **The planning questions** (`work::intake::QUESTIONS`), every
//!    one needing an answer: an empty line asks the same one again.
//! 3. **The plan**: `.issei/<KEY>.md` in the first repo, written from
//!    the brief and shown (and edited) in the Agent tab.
//! 4. **The agent**, started by `s` on that plan as it is on disk.
//!
//! No git: the repos are worked in as they are (a branch is the user's
//! to make, through kludge's Git tab: the Story tab's `b`). Shared by
//! the story tab (`s`, `w`), the agent tab (`s`, `i`) and the stories
//! list (a story that just got its text). Nothing here blocks: the
//! suggestion, scans, clones and the brief run off the UI thread and
//! come back as messages.

use std::path::{Path, PathBuf};

use crate::{
    model::{Project, Story, StoryRepo, StoryState},
    tui::{
        event::UiSender,
        msg::Msg,
        workspace::{Shared, Workspace},
    },
    work::{
        AgentBackend, BriefPurpose, WorkEvent,
        acp::AgentSpec,
        intake::{self, Ref},
        knowledge::{self, Used},
        local::LocalSpec,
        plan, prompt,
        session::{AgentState, Stage},
        suggest,
    },
};

/// Where `s` (or a line in the chat) left the story.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// The chat is asking for repos or a planning answer.
    Intake,
    /// The plan file is being written; the Agent tab shows it when it is.
    Planning,
    /// The plan file is there; the agent has not started.
    Ready,
    /// The agent is starting.
    Started,
}

/// The one line the Agent tab shows between the plan and the agent.
pub const NOT_STARTED: &str = "the agent has not started — press s to start";

/// A line in the chat from issei, for the story's session when there
/// is one (the store keeps it), and the notice line either way.
fn say(ws: &mut Workspace, story_id: i64, text: impl Into<String>) {
    let text = text.into();
    let Workspace { agent, db, .. } = &mut *ws;
    if let Some(a) = agent.as_mut()
        && a.story_id == story_id
    {
        a.system(db, text.clone());
    }
    ws.notice(text);
}

fn story_by_id(ws: &Workspace, story_id: i64) -> Option<Story> {
    ws.stories.iter().find(|s| s.id == Some(story_id)).cloned()
}

/// issei's opening line for a story: what it has, what it needs.
pub(crate) fn opening(story: &Story) -> String {
    let mut s = String::new();
    if story.repos.is_empty() {
        s.push_str("Which repos does it touch? ");
    } else {
        let names: Vec<&str> = story.repos.iter().map(|r| r.slug.as_str()).collect();
        s.push_str(&format!("Repos so far: {}. More? ", names.join(", ")));
    }
    s.push_str(
        "Type a project name, a directory or a git URL, one per line; a directory issei \
         does not know is added to your projects. Anything else is an instruction for \
         the agent. An empty line moves on to four planning questions; then issei writes \
         the plan and shows it here.",
    );
    s
}

/// Ask question `i` in the chat (`again`: its answer was empty) and
/// remember which one is open.
fn ask(w: &mut Workspace, story_id: i64, i: usize, again: bool) {
    let q = &intake::QUESTIONS[i];
    let n = intake::QUESTIONS.len();
    let text = if again {
        format!(
            "This one needs an answer ({}). {} of {n}: {}",
            q.hint,
            i + 1,
            q.ask
        )
    } else if i == 0 {
        format!(
            "Four planning questions; each answer goes into the plan file. {} of {n}: {}",
            i + 1,
            q.ask
        )
    } else {
        format!("{} of {n}: {}", i + 1, q.ask)
    };
    say(w, story_id, text);
    if let Some(a) = w.agent.as_mut() {
        a.intake_q = Some(i);
    }
}

/// Keep `line` in the story's notes.
fn add_note(w: &mut Workspace, story_id: i64, line: &str) -> Result<(), String> {
    let notes = story_by_id(w, story_id)
        .map(|s| s.notes)
        .unwrap_or_default();
    let mut next = notes.trim_end().to_string();
    if !next.is_empty() {
        next.push('\n');
    }
    next.push_str(line.trim());
    next.push('\n');
    w.db.set_story_notes(story_id, &next)
        .map_err(|e| e.to_string())?;
    let _ = w.reload();
    Ok(())
}

/// The local model servers the settings name, for the suggestion.
fn servers(w: &Workspace) -> LocalSpec {
    let cfg = &w.cfg.work;
    LocalSpec {
        servers: cfg
            .local_servers
            .iter()
            .filter_map(|s| crate::work::local::parse_server(s))
            .collect(),
        model: cfg.local_model.clone(),
        roots: Vec::new(),
        auto_approve: false,
    }
}

/// Start the intake conversation for `story_id` in the chat. The
/// session keeps the story's transcript; a running agent on another
/// story is refused. A story with no repos gets a suggestion asked of
/// the local model (with an engine and stored projects).
pub(crate) fn begin(ws: &Shared, story_id: i64) -> Result<(), String> {
    let mut w = ws.borrow_mut();
    let story = story_by_id(&w, story_id).ok_or("no such story")?;
    if let Some(a) = &w.agent
        && a.alive
    {
        if a.story_id == story_id {
            return Err("the agent is already running on this story".into());
        }
        let other = story_by_id(&w, a.story_id)
            .map(|s| s.key)
            .unwrap_or_default();
        return Err(format!(
            "the agent is busy with {other}; stop it there first (x)"
        ));
    }
    if w.agent
        .as_ref()
        .is_some_and(|a| a.story_id == story_id && a.stage == Stage::Intake)
    {
        return Ok(());
    }
    let history =
        w.db.recent_turns(story_id, crate::work::session::CHAT_CAP)
            .unwrap_or_default();
    let mut state = AgentState::intake(story_id, history);
    let head = if story.summary.is_empty() {
        story.key.clone()
    } else {
        format!("{}: {}", story.key, story.summary)
    };
    state.system(&w.db, format!("{head}. {}", opening(&story)));
    w.agent = Some(state);
    w.notice(format!(
        "{}: which repos, then the planning questions",
        story.key
    ));
    if story.repos.is_empty() && !w.projects.is_empty() && w.engine.is_some() {
        let cands = suggest::candidates(&w.projects);
        let spec = servers(&w);
        if let Some(e) = &w.engine {
            e.suggest_repos(spec, story_id, suggest::story_text(&story), cands);
        }
    }
    Ok(())
}

/// The local model's suggestion came back: offered in the chat while
/// the story still has no repos and the chat still asks for them.
pub(crate) fn suggested(ws: &Shared, story_id: i64, result: &Result<Vec<String>, String>) {
    let mut w = ws.borrow_mut();
    let asking = w.agent.as_ref().is_some_and(|a| {
        a.story_id == story_id && a.stage == Stage::Intake && a.intake_q.is_none()
    }) && story_by_id(&w, story_id).is_some_and(|s| s.repos.is_empty());
    if !asking {
        tracing::debug!("repo suggestion for story {story_id} came after the repos");
        return;
    }
    match result {
        Ok(slugs) if !slugs.is_empty() => {
            if let Some(a) = w.agent.as_mut() {
                a.suggested = slugs.clone();
            }
            say(
                &mut w,
                story_id,
                format!(
                    "suggested: {} — Enter accepts, or type project names / dirs / URLs",
                    slugs.join(", ")
                ),
            );
        }
        Ok(_) => say(
            &mut w,
            story_id,
            "no repo suggestion: the local model named none of your projects; type project \
             names / dirs / URLs",
        ),
        Err(why) => say(
            &mut w,
            story_id,
            format!("no repo suggestion ({why}); type project names / dirs / URLs"),
        ),
    }
}

/// A story that just got its text and has no repos yet goes straight
/// to the chat: the Agent tab asks for its repos.
pub(crate) fn offer(ws: &Shared, tx: &UiSender<Msg>, story_id: i64) {
    let fresh = {
        let w = ws.borrow();
        story_by_id(&w, story_id).is_some_and(|s| s.repos.is_empty() && s.state == StoryState::New)
    };
    if !fresh {
        return;
    }
    {
        let mut w = ws.borrow_mut();
        if let Some(i) = w.stories.iter().position(|s| s.id == Some(story_id)) {
            w.select_story(i);
        }
    }
    match begin(ws, story_id) {
        Ok(()) => tx.app(Msg::PickUp(story_id)),
        Err(e) => ws.borrow_mut().error(e),
    }
}

/// `s`: whatever the story needs next. No repos → the chat asks for
/// them; an unanswered planning question → the chat asks it; no plan
/// file → it is written and shown; else the agent starts on it.
pub(crate) fn pick_up(ws: &Shared, tx: &UiSender<Msg>) -> Result<Step, String> {
    let story = ws.borrow().story().cloned().ok_or("no story selected")?;
    let story_id = story.id.ok_or("story has no id")?;
    if story.repos.is_empty() {
        begin(ws, story_id)?;
        return Ok(Step::Intake);
    }
    if let Some(i) = intake::first_missing(&story.notes) {
        begin(ws, story_id)?;
        let mut w = ws.borrow_mut();
        let open = w.agent.as_ref().and_then(|a| a.intake_q);
        ask(&mut w, story_id, i, open == Some(i));
        return Ok(Step::Intake);
    }
    if let Some(a) = ws.borrow_mut().agent.as_mut()
        && a.story_id == story_id
    {
        a.intake_q = None;
        a.suggested.clear();
    }
    if !plan::exists(&story.repos[0].root, &story.key) {
        return write_plan(ws, tx, story_id, false);
    }
    start_agent(ws)?;
    Ok(Step::Started)
}

/// One line typed in the chat while the session is in intake: an
/// answer to the open question, or a repo / note (empty = accept the
/// suggestion, or move on to the questions).
pub(crate) fn line(ws: &Shared, tx: &UiSender<Msg>, text: &str) -> Result<Step, String> {
    let text = text.trim();
    let (story_id, question) = {
        let w = ws.borrow();
        match w.agent.as_ref() {
            Some(a) if a.stage == Stage::Intake => (a.story_id, a.intake_q),
            _ => return Err("no story is being picked up (s starts)".into()),
        }
    };
    // A planning question is open: the line answers it (empty asks it
    // again), the next unanswered one is asked, and after the last the
    // plan is written.
    if let Some(i) = question {
        let mut w = ws.borrow_mut();
        if text.is_empty() {
            ask(&mut w, story_id, i, true);
            return Ok(Step::Intake);
        }
        {
            let Workspace { agent, db, .. } = &mut *w;
            if let Some(a) = agent.as_mut() {
                a.said(db, text);
            }
        }
        if let Err(e) = add_note(
            &mut w,
            story_id,
            &intake::answer_line(&intake::QUESTIONS[i], text),
        ) {
            say(&mut w, story_id, format!("error: {e}"));
            return Ok(Step::Intake);
        }
        let notes = story_by_id(&w, story_id)
            .map(|s| s.notes)
            .unwrap_or_default();
        if let Some(next) = intake::first_missing(&notes) {
            ask(&mut w, story_id, next, false);
            drop(w);
            tx.app(Msg::Reload);
            return Ok(Step::Intake);
        }
        if let Some(a) = w.agent.as_mut() {
            a.intake_q = None;
        }
        say(&mut w, story_id, "thanks; that is the outline of the plan.");
        drop(w);
        tx.app(Msg::Reload);
        return pick_up(ws, tx);
    }
    if text.is_empty() {
        let suggested = ws
            .borrow_mut()
            .agent
            .as_mut()
            .map(|a| std::mem::take(&mut a.suggested))
            .unwrap_or_default();
        if !suggested.is_empty() {
            let mut w = ws.borrow_mut();
            for slug in &suggested {
                let p = w.projects.iter().find(|p| &p.slug == slug).cloned();
                if let Some(p) = p {
                    added(&mut w, story_id, &p);
                }
            }
            drop(w);
            tx.app(Msg::Reload);
        }
        let story = story_by_id(&ws.borrow(), story_id).ok_or("no such story")?;
        if story.repos.is_empty() {
            return Err("no repos yet: a project name, a directory or a git URL".into());
        }
        return match intake::first_missing(&story.notes) {
            Some(i) => {
                ask(&mut ws.borrow_mut(), story_id, i, false);
                Ok(Step::Intake)
            }
            None => pick_up(ws, tx),
        };
    }
    let r = {
        let mut w = ws.borrow_mut();
        let Workspace { agent, db, .. } = &mut *w;
        if let Some(a) = agent.as_mut() {
            a.said(db, text);
            a.suggested.clear();
        }
        intake::classify(text, &w.projects)
    };
    match r {
        Ref::Project(pid) => {
            let mut w = ws.borrow_mut();
            let p = w.projects.iter().find(|p| p.id == Some(pid)).cloned();
            if let Some(p) = p {
                added(&mut w, story_id, &p);
            }
            drop(w);
            tx.app(Msg::Reload);
        }
        Ref::Path(p) => adopt_path(ws, tx, story_id, &p),
        Ref::Url(url) => {
            let into = clone_dir(ws);
            let mut w = ws.borrow_mut();
            match &w.engine {
                Some(e) => {
                    e.clone_repo(story_id, url.clone(), into.clone());
                    say(
                        &mut w,
                        story_id,
                        format!("cloning {url} into {}…", into.display()),
                    );
                }
                None => say(
                    &mut w,
                    story_id,
                    "error: no engine to clone with".to_string(),
                ),
            }
        }
        Ref::Note(n) => {
            let mut w = ws.borrow_mut();
            match add_note(&mut w, story_id, &n) {
                Ok(()) => say(&mut w, story_id, "noted for the agent.".to_string()),
                Err(e) => say(&mut w, story_id, format!("error: {e}")),
            }
            drop(w);
            tx.app(Msg::Reload);
        }
    }
    Ok(Step::Intake)
}

/// Add `p` to the story and say so in the chat.
fn added(w: &mut Workspace, story_id: i64, p: &Project) {
    match add_repo(w, story_id, p) {
        Ok(true) => {
            let note = coverage(w, &p.root);
            say(
                w,
                story_id,
                format!("{} ✓ {}{note}", p.slug, p.root.display()),
            )
        }
        Ok(false) => say(w, story_id, format!("{} is on the list already", p.slug)),
        Err(e) => say(w, story_id, format!("error: {e}")),
    }
}

/// "; kludge's index covers it" when it does (its related code goes
/// into the brief), nothing otherwise.
fn coverage(ws: &Workspace, root: &Path) -> &'static str {
    let covered = ws
        .kludge_roots
        .as_deref()
        .is_some_and(|roots| knowledge::covers_roots(roots, root));
    if covered {
        "; kludge's index covers it, related code goes into the brief"
    } else {
        ""
    }
}

/// Add `project` to the story's repos; `Ok(true)` when it was not
/// there yet.
pub(crate) fn add_repo(
    ws: &mut Workspace,
    story_id: i64,
    project: &Project,
) -> Result<bool, String> {
    let story = story_by_id(ws, story_id).ok_or("no such story")?;
    let pid = project.id.ok_or("project has no id")?;
    if story.repos.iter().any(|r| r.project_id == pid) {
        return Ok(false);
    }
    let mut repos = story.repos.clone();
    repos.push(StoryRepo {
        project_id: pid,
        slug: project.slug.clone(),
        root: project.root.clone(),
        branch: None,
    });
    ws.db
        .set_story_repos(story_id, &repos)
        .map_err(|e| e.to_string())?;
    let _ = ws.reload();
    Ok(true)
}

/// A directory for the story: a stored project is added as is; one
/// issei does not know is scanned off the UI thread and stored when
/// the scan comes back ([`scanned`]).
pub(crate) fn adopt_path(ws: &Shared, tx: &UiSender<Msg>, story_id: i64, path: &Path) {
    let mut w = ws.borrow_mut();
    if !path.is_dir() {
        say(
            &mut w,
            story_id,
            format!("error: {} is not a directory", path.display()),
        );
        return;
    }
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let known = w
        .projects
        .iter()
        .find(|p| p.root == path)
        .cloned()
        .or_else(|| w.db.project_by_root(&path).ok().flatten());
    if let Some(p) = known {
        added(&mut w, story_id, &p);
        drop(w);
        tx.app(Msg::Reload);
        return;
    }
    say(
        &mut w,
        story_id,
        format!("{}: not stored yet; scanning for apps…", path.display()),
    );
    let cfg = w.cfg.clone();
    let tx = tx.clone();
    std::thread::spawn(move || {
        let result = crate::detect::scan(&path, &cfg).map_err(|e| e.to_string());
        tx.app(Msg::Work(WorkEvent::Scanned {
            story_id,
            path,
            result,
        }));
    });
}

/// The scan of a directory came back: store it (its apps and samples
/// when there are any, a bare project otherwise) and add it to the
/// story.
pub(crate) fn scanned(
    ws: &Shared,
    tx: &UiSender<Msg>,
    story_id: i64,
    path: &Path,
    result: &Result<crate::detect::Draft, String>,
) {
    let mut w = ws.borrow_mut();
    let project: Result<Project, String> = match result {
        Ok(draft) if !draft.apps.is_empty() => {
            // Nothing is asked here, so no launch config is taken.
            let mut draft = draft.clone();
            for c in &mut draft.vscode {
                c.checked = false;
            }
            crate::onboard::onboard(&w.db, draft)
                .map(|(p, _)| p)
                .map_err(|e| e.to_string())
        }
        Ok(_) | Err(_) => {
            if let Err(e) = result {
                tracing::warn!("{}: scan: {e}", path.display());
            }
            let slug = w.db.free_slug(path).unwrap_or_else(|_| "repo".into());
            let mut p = Project {
                id: None,
                slug: slug.clone(),
                name: slug,
                root: path.to_path_buf(),
                apps: Vec::new(),
                added_at: crate::db::now(),
            };
            w.db.insert_project(&mut p)
                .map(|()| p)
                .map_err(|e| e.to_string())
        }
    };
    match project {
        Ok(p) => {
            let _ = w.reload();
            match add_repo(&mut w, story_id, &p) {
                Ok(_) => say(
                    &mut w,
                    story_id,
                    format!(
                        "{} added to your projects ({} app(s)) ✓ {}",
                        p.slug,
                        p.apps.len(),
                        p.root.display()
                    ),
                ),
                Err(e) => say(&mut w, story_id, format!("error: {e}")),
            }
        }
        Err(e) => say(
            &mut w,
            story_id,
            format!("error: {} could not be stored: {e}", path.display()),
        ),
    }
    drop(w);
    tx.app(Msg::Reload);
}

/// `git clone` came back: the new directory goes through
/// [`adopt_path`].
pub(crate) fn cloned(
    ws: &Shared,
    tx: &UiSender<Msg>,
    story_id: i64,
    url: &str,
    result: &Result<PathBuf, String>,
) {
    match result {
        Ok(p) => {
            {
                let mut w = ws.borrow_mut();
                say(&mut w, story_id, format!("cloned {url} → {}", p.display()));
            }
            adopt_path(ws, tx, story_id, p);
        }
        Err(e) => {
            let mut w = ws.borrow_mut();
            say(&mut w, story_id, format!("error: clone {url}: {e}"));
        }
    }
}

/// Where clones go: the setting, else the browser's start dir, else
/// the current directory.
pub(crate) fn clone_dir(ws: &Shared) -> PathBuf {
    let w = ws.borrow();
    let s = w.cfg.work.clone_dir.trim();
    if !s.is_empty() {
        return PathBuf::from(super::sidebar::shellexpand_home(s));
    }
    if !w.cfg.browse_dir.trim().is_empty() {
        return PathBuf::from(w.cfg.browse_dir.trim());
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// Write the plan file of `story_id` (`force` = over an existing one):
/// the brief is built off the UI thread (kludge's index asked by
/// vectors when its embedder answers) and comes back as `Brief`, which
/// [`plan_written`] writes; without an engine (tests) it is built here,
/// by terms. Either way the Agent tab shows the file once it is there
/// (`Msg::PlanReady`).
pub(crate) fn write_plan(
    ws: &Shared,
    tx: &UiSender<Msg>,
    story_id: i64,
    force: bool,
) -> Result<Step, String> {
    let (story, cfg, has_engine) = {
        let w = ws.borrow();
        (
            story_by_id(&w, story_id).ok_or("no such story")?,
            w.cfg.work.clone(),
            w.engine.is_some(),
        )
    };
    let Some(first) = story.repos.first() else {
        return Err("no repos yet (s asks for them): the plan file lives in the first one".into());
    };
    if !first.root.is_dir() {
        return Err(format!("{} is not a directory", first.root.display()));
    }
    if has_engine {
        let mut w = ws.borrow_mut();
        let covered = w.kludge_roots.as_deref().is_some_and(|roots| {
            story
                .repos
                .iter()
                .any(|r| knowledge::covers_roots(roots, &r.root))
        });
        say(
            &mut w,
            story_id,
            if covered {
                "writing the plan; asking kludge's index for related code…"
            } else {
                "writing the plan…"
            },
        );
        if let Some(e) = &w.engine {
            e.brief(cfg, story, BriefPurpose::Write { force });
        }
        return Ok(Step::Planning);
    }
    let doc = plan::document(&cfg, &story);
    plan_written(
        ws,
        tx,
        story_id,
        force,
        &doc,
        &Used::Terms("no engine".into()),
    );
    Ok(Step::Ready)
}

/// The brief came back: write the plan file (unless it is there and
/// `force` is off), mark the story prepared, and have the Agent tab
/// show it.
pub(crate) fn plan_written(
    ws: &Shared,
    tx: &UiSender<Msg>,
    story_id: i64,
    force: bool,
    doc: &str,
    used: &Used,
) {
    let mut w = ws.borrow_mut();
    let Some(story) = story_by_id(&w, story_id) else {
        return;
    };
    let Some(first) = story.repos.first() else {
        return;
    };
    let root = first.root.clone();
    let rel = plan::rel(&story.key);
    let written = if force {
        plan::write(&root, &story.key, doc).map(|_| true)
    } else {
        plan::ensure(&root, &story.key, || doc.to_string()).map(|(_, fresh)| fresh)
    };
    let fresh = match written {
        Ok(f) => f,
        Err(e) => {
            say(&mut w, story_id, format!("error: {e:#}"));
            return;
        }
    };
    if story.state == StoryState::New {
        let _ = w.db.set_story_state(story_id, StoryState::Prepared);
        let _ = w.reload();
    }
    let how = match used {
        Used::Vectors(e) if fresh => format!(" (related code by vectors: {e})"),
        Used::Kludge(b) if fresh => format!(" (related code from kludge: {b})"),
        _ => String::new(),
    };
    let alive = w
        .agent
        .as_ref()
        .is_some_and(|a| a.story_id == story_id && a.alive);
    if !alive {
        say(&mut w, story_id, NOT_STARTED);
    }
    w.notice(if fresh {
        format!("{rel} written in {}{how}; e edits it", first.slug)
    } else {
        format!("{rel} kept as you left it; e edits it")
    });
    drop(w);
    tx.app(Msg::PlanReady(story_id));
    tx.app(Msg::Reload);
}

/// Start the agent on the selected story, on its plan file as it is on
/// disk (written now, by terms, if it is missing).
pub(crate) fn start_agent(ws: &Shared) -> Result<(), String> {
    let story = {
        let w = ws.borrow();
        startable(&w)?
    };
    launch(ws, &story)
}

/// The selected story, when the agent can be started on it now.
fn startable(w: &Workspace) -> Result<Story, String> {
    let story = w.story().cloned().ok_or("no story selected")?;
    let story_id = story.id.ok_or("story has no id")?;
    if story.repos.is_empty() {
        return Err("no repos yet (s asks for them)".into());
    }
    if let Some(a) = &w.agent
        && a.alive
    {
        if a.story_id == story_id {
            return Err("the agent is already running on this story".into());
        }
        let other = story_by_id(w, a.story_id)
            .map(|s| s.key)
            .unwrap_or_default();
        return Err(format!(
            "the agent is busy with {other}; stop it there first (x)"
        ));
    }
    let cwd = &story.repos[0].root;
    if !cwd.is_dir() {
        return Err(format!("{} is not a directory", cwd.display()));
    }
    Ok(story)
}

/// The handover message from the plan file, the session (continuing
/// the story's transcript) and the agent child.
fn launch(ws: &Shared, story: &Story) -> Result<(), String> {
    let mut w = ws.borrow_mut();
    let story_id = story.id.unwrap_or_default();
    let cfg = w.cfg.work.clone();
    let backend = agent_backend(&cfg, &story.repos)?;
    let cwd = story.repos[0].root.clone();
    let rel = plan::rel(&story.key);
    let (path, fresh) = plan::ensure(&cwd, &story.key, || plan::document(&cfg, story))
        .map_err(|e| format!("{e:#}"))?;
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let first = prompt::handover(&story.key, &rel, &cwd, &text);
    let history =
        w.db.recent_turns(story_id, crate::work::session::CHAT_CAP)
            .unwrap_or_default();
    let mut state = AgentState::new(story_id, history);
    let how = if fresh {
        "written now"
    } else {
        "as you left it"
    };
    state.system(
        &w.db,
        format!(
            "starting {} in {}; the brief is {rel} ({how})",
            backend.describe(),
            cwd.display(),
        ),
    );
    let label = format!(
        "sent {}: {rel} ({how}: the story, {} repo(s), {}the rules, the plan section)",
        story.key,
        story.repos.len(),
        if intake::instructions(&story.notes).is_empty() {
            ""
        } else {
            "your instructions, "
        },
    );
    state.queued = Some((first, label));
    state.root = Some(cwd.clone());
    let handle = w.engine.as_ref().map(|e| e.start_agent(backend));
    state.handle = handle;
    state.alive = state.handle.is_some();
    w.agent = Some(state);
    let _ = w.db.set_story_state(story_id, StoryState::Working);
    let _ = w.reload();
    w.notice(format!("agent starting on {}…", story.key));
    Ok(())
}

/// The agent the settings ask for; `claude` is refused.
pub(crate) fn agent_backend(
    cfg: &crate::config::WorkConfig,
    repos: &[StoryRepo],
) -> Result<AgentBackend, String> {
    let roots: Vec<PathBuf> = repos.iter().map(|r| r.root.clone()).collect();
    let local = LocalSpec {
        servers: cfg
            .local_servers
            .iter()
            .filter_map(|s| crate::work::local::parse_server(s))
            .collect(),
        model: cfg.local_model.clone(),
        roots: roots.clone(),
        auto_approve: cfg.auto_approve,
    };
    let acp = || -> Result<AgentSpec, String> {
        if cfg.agent_command.is_empty() {
            return Err("no agent command (Settings → work: agent command)".into());
        }
        if cfg.agent_command[0]
            .rsplit('/')
            .next()
            .unwrap_or("")
            .starts_with("claude")
        {
            return Err("claude is not an option; set work: agent command to copilot --acp".into());
        }
        Ok(AgentSpec {
            command: cfg.agent_command.clone(),
            env: cfg.agent_env.clone(),
            cwd: roots.first().cloned().unwrap_or_else(|| PathBuf::from(".")),
            auto_approve: cfg.auto_approve,
        })
    };
    Ok(match cfg.agent.as_str() {
        "local" => {
            if local.servers.is_empty() {
                return Err("no local servers (Settings → work: local servers)".into());
            }
            AgentBackend::Local(local)
        }
        "acp" => AgentBackend::Acp(acp()?),
        _ => AgentBackend::Auto { local, acp: acp()? },
    })
}
