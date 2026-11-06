//! Picking a story up: the flow from a fetched story to a running
//! agent, driven from the Agent tab's chat. issei asks for the repos
//! and any instructions (one line each: a stored project, a directory,
//! a git URL, or a note), stores a directory it does not know as a
//! project, clones a URL, puts every repo on its feature branch, and
//! starts the configured agent on the plan file. Shared by the story
//! tab (`s`), the agent tab (`s`, `i`) and the stories list (a fetch
//! that just landed).
//!
//! Nothing here blocks: scans and clones run off the UI thread and
//! come back as messages that the story view hands to [`scanned`] /
//! [`cloned`]; branches come back as `Prepared`.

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
        git,
        intake::{self, Ref},
        knowledge::{self, Used},
        local::LocalSpec,
        plan, prompt,
        session::{AgentState, Stage},
    },
};

/// What `s` (or an empty line in the chat) did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// The chat is asking for repos and instructions.
    Intake,
    /// Branches are being cut; the agent starts when they are done.
    Preparing,
    /// The agent is starting.
    Started,
}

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
pub(crate) fn opening(story: &Story, agent: &str) -> String {
    let mut s = String::new();
    if story.repos.is_empty() {
        s.push_str("Which repos does it touch? ");
    } else {
        let names: Vec<String> = story
            .repos
            .iter()
            .map(|r| match &r.branch {
                Some(b) => format!("{} ({b})", r.slug),
                None => r.slug.clone(),
            })
            .collect();
        s.push_str(&format!("Repos so far: {}. More? ", names.join(", ")));
    }
    s.push_str(
        "Type a project name, a directory or a git URL, one per line; a directory issei \
         does not know is added to your projects. Anything else is an instruction for \
         the agent. ",
    );
    s.push_str(&format!(
        "An empty line moves on to a few planning questions; s skips them, puts the repos \
         on their branches and starts {agent}."
    ));
    s
}

/// Ask question `i` in the chat and remember which one is open.
fn ask(w: &mut Workspace, story_id: i64, i: usize) {
    let q = &intake::QUESTIONS[i];
    let n = intake::QUESTIONS.len();
    let text = if i == 0 {
        format!(
            "A few planning questions; each answer goes into the plan file and an empty \
             line skips one. {} of {n}: {}",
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

/// Start the intake conversation for `story_id` in the chat. The
/// session keeps the story's transcript; a running agent on another
/// story is refused.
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
    let history = w.db.list_turns(story_id).unwrap_or_default();
    let mut state = AgentState::intake(story_id, history);
    let agent = agent_backend(&w.cfg.work, &story.repos)
        .map(|b| b.describe())
        .unwrap_or_else(|_| "the agent".into());
    let head = if story.summary.is_empty() {
        story.key.clone()
    } else {
        format!("{}: {}", story.key, story.summary)
    };
    state.system(&w.db, format!("{head}. {}", opening(&story, &agent)));
    w.agent = Some(state);
    w.notice(format!("{}: repos and instructions, then s", story.key));
    Ok(())
}

/// `s`: whatever the story needs next. No repos → the chat asks for
/// them; repos without branches → branches are cut and the agent
/// starts after; else the agent starts now.
pub(crate) fn pick_up(ws: &Shared) -> Result<Step, String> {
    let (story, preparing) = {
        let w = ws.borrow();
        let s = w.story().cloned().ok_or("no story selected")?;
        let id = s.id.ok_or("story has no id")?;
        (s, w.preparing.iter().any(|(i, _)| *i == id))
    };
    let story_id = story.id.unwrap_or_default();
    if story.repos.is_empty() {
        begin(ws, story_id)?;
        return Ok(Step::Intake);
    }
    if let Some(a) = ws.borrow_mut().agent.as_mut()
        && a.story_id == story_id
    {
        a.intake_q = None;
    }
    if preparing {
        return Err("still putting the repos on their branches…".into());
    }
    if story.repos.iter().any(|r| r.branch.is_none()) {
        begin(ws, story_id)?;
        let n = prepare_branches(ws)?;
        let mut w = ws.borrow_mut();
        w.autostart = Some(story_id);
        say(
            &mut w,
            story_id,
            format!("putting {n} repo(s) on their branches; the agent starts when they are."),
        );
        return Ok(Step::Preparing);
    }
    start_agent(ws)?;
    Ok(Step::Started)
}

/// One line typed in the chat while the session is in intake. Empty
/// = done (see [`pick_up`]).
pub(crate) fn line(ws: &Shared, tx: &UiSender<Msg>, text: &str) -> Result<Step, String> {
    let text = text.trim();
    let (story_id, question) = {
        let w = ws.borrow();
        match w.agent.as_ref() {
            Some(a) if a.stage == Stage::Intake => (a.story_id, a.intake_q),
            _ => return Err("no story is being picked up (s starts)".into()),
        }
    };
    // A planning question is open: the line answers it (empty skips),
    // the next one is asked, and after the last the agent starts.
    if let Some(i) = question {
        let mut w = ws.borrow_mut();
        if !text.is_empty() {
            let Workspace { agent, db, .. } = &mut *w;
            if let Some(a) = agent.as_mut() {
                a.said(db, text);
            }
            if let Err(e) = add_note(
                &mut w,
                story_id,
                &intake::answer_line(&intake::QUESTIONS[i], text),
            ) {
                say(&mut w, story_id, format!("error: {e}"));
            }
        }
        if i + 1 < intake::QUESTIONS.len() {
            ask(&mut w, story_id, i + 1);
            drop(w);
            tx.app(Msg::Reload);
            return Ok(Step::Intake);
        }
        if let Some(a) = w.agent.as_mut() {
            a.intake_q = None;
        }
        say(
            &mut w,
            story_id,
            "thanks; that is the outline of the plan.".to_string(),
        );
        drop(w);
        tx.app(Msg::Reload);
        return pick_up(ws);
    }
    if text.is_empty() {
        let has_repos = ws
            .borrow()
            .stories
            .iter()
            .find(|s| s.id == Some(story_id))
            .is_some_and(|s| !s.repos.is_empty());
        if !has_repos {
            return Err("no repos yet: a project name, a directory or a git URL".into());
        }
        let mut w = ws.borrow_mut();
        ask(&mut w, story_id, 0);
        return Ok(Step::Intake);
    }
    let r = {
        let mut w = ws.borrow_mut();
        let Workspace { agent, db, .. } = &mut *w;
        if let Some(a) = agent.as_mut() {
            a.said(db, text);
        }
        intake::classify(text, &w.projects)
    };
    match r {
        Ref::Project(pid) => {
            let mut w = ws.borrow_mut();
            let p = w.projects.iter().find(|p| p.id == Some(pid)).cloned();
            if let Some(p) = p {
                match add_repo(&mut w, story_id, &p) {
                    Ok(true) => {
                        let note = coverage(&w, &p.root);
                        say(
                            &mut w,
                            story_id,
                            format!("{} ✓ {}{note}", p.slug, p.root.display()),
                        )
                    }
                    Ok(false) => say(
                        &mut w,
                        story_id,
                        format!("{} is on the list already", p.slug),
                    ),
                    Err(e) => say(&mut w, story_id, format!("error: {e}")),
                }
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
        match add_repo(&mut w, story_id, &p) {
            Ok(true) => {
                let note = coverage(&w, &p.root);
                say(
                    &mut w,
                    story_id,
                    format!("{} ✓ {}{note}", p.slug, p.root.display()),
                )
            }
            Ok(false) => say(
                &mut w,
                story_id,
                format!("{} is on the list already", p.slug),
            ),
            Err(e) => say(&mut w, story_id, format!("error: {e}")),
        }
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
        Ok(draft) if !draft.apps.is_empty() => crate::onboard::onboard(&w.db, draft.clone())
            .map(|(p, _)| p)
            .map_err(|e| e.to_string()),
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

/// `b`: every repo of the selected story onto its branch (those not
/// on one yet). The number started.
pub(crate) fn prepare_branches(ws: &Shared) -> Result<usize, String> {
    let mut w = ws.borrow_mut();
    let story = w.story().cloned().ok_or("no story selected")?;
    if story.repos.is_empty() {
        return Err("no repos chosen yet (s asks for them)".into());
    }
    let story_id = story.id.unwrap_or_default();
    if w.preparing.iter().any(|(id, _)| *id == story_id) {
        return Err("still preparing…".into());
    }
    let tpl = w.cfg.work.branch_template.clone();
    let base = w.cfg.work.base_branch.trim().to_string();
    let base = (!base.is_empty()).then_some(base);
    let mut n = 0;
    for r in story.repos.iter().filter(|r| r.branch.is_none()) {
        let branch = git::branch_name(
            &tpl,
            &story.key,
            &story.summary,
            story.issue_type.as_deref(),
        );
        if let Some(e) = &w.engine {
            e.prepare_repo(story_id, r.slug.clone(), &r.root, base.clone(), branch);
            w.preparing.push((story_id, r.slug.clone()));
            n += 1;
        }
    }
    if n == 0 && w.engine.is_none() {
        return Err("no engine to run git with".into());
    }
    w.notice(format!("preparing {n} repo(s)…"));
    Ok(n)
}

/// A repo is on its branch (or not): record it; when every repo of
/// the story is, mark the story prepared and, if `s` asked for it,
/// start the agent.
pub(crate) fn prepared(
    ws: &Shared,
    tx: &UiSender<Msg>,
    story_id: i64,
    slug: &str,
    branch: &str,
    result: &Result<(), String>,
) {
    let start = {
        let mut w = ws.borrow_mut();
        w.preparing
            .retain(|(id, s)| !(*id == story_id && s == slug));
        let Some(story) = story_by_id(&w, story_id) else {
            return;
        };
        match result {
            Ok(()) => {
                if let Some(r) = story.repos.iter().find(|r| r.slug == slug) {
                    let _ = w.db.set_story_branch(story_id, r.project_id, Some(branch));
                }
                say(&mut w, story_id, format!("{slug} is on {branch}"));
            }
            Err(e) => {
                say(&mut w, story_id, format!("error: {slug}: {e}"));
                if w.autostart == Some(story_id) {
                    w.autostart = None;
                    say(
                        &mut w,
                        story_id,
                        "the agent was not started; fix the repo and press s".to_string(),
                    );
                }
            }
        }
        let _ = w.reload();
        let done = !w.preparing.iter().any(|(id, _)| *id == story_id);
        let all_on_branch = story_by_id(&w, story_id)
            .filter(|s| !s.repos.is_empty() && s.repos.iter().all(|r| r.branch.is_some()))
            .map(|s| (s.key.clone(), s.state));
        let mut start = false;
        if done && let Some((key, state)) = all_on_branch {
            if state == StoryState::New {
                let _ = w.db.set_story_state(story_id, StoryState::Prepared);
                let _ = w.reload();
            }
            say(
                &mut w,
                story_id,
                format!("{key}: every repo is on its branch"),
            );
            start = w.autostart.take() == Some(story_id);
        }
        start
    };
    if start && let Err(e) = start_agent(ws) {
        let mut w = ws.borrow_mut();
        say(&mut w, story_id, format!("error: {e}"));
    }
    tx.app(Msg::Reload);
}

/// Start the agent on the selected story: the brief is built off the
/// UI thread (kludge's index asked by vectors when its embedder
/// answers) and comes back as `Brief`, which [`briefed`] turns into
/// the plan file and the running agent. Without an engine (tests) the
/// brief is built here, by terms.
pub(crate) fn start_agent(ws: &Shared) -> Result<(), String> {
    let story = {
        let w = ws.borrow();
        startable(&w)?
    };
    let story_id = story.id.unwrap_or_default();
    let cfg = ws.borrow().cfg.work.clone();
    let has_engine = ws.borrow().engine.is_some();
    if has_engine {
        let mut w = ws.borrow_mut();
        if w.agent.as_ref().is_none_or(|a| a.story_id != story_id) {
            let history = w.db.list_turns(story_id).unwrap_or_default();
            w.agent = Some(AgentState::intake(story_id, history));
        }
        let covered = w.kludge_roots.as_deref().is_some_and(|roots| {
            story
                .repos
                .iter()
                .any(|r| knowledge::covers_roots(roots, &r.root))
        });
        let what = if covered {
            "building the brief; asking kludge's index for related code…"
        } else {
            "building the brief…"
        };
        say(&mut w, story_id, what.to_string());
        if let Some(e) = &w.engine {
            e.brief(cfg, story, BriefPurpose::Start);
        }
        return Ok(());
    }
    let doc = plan::document(&cfg, &story);
    launch(ws, &story, doc, None)
}

/// The brief came back: for `Start`, the plan file and the agent.
/// (`Write` is the story tab's.)
pub(crate) fn briefed(ws: &Shared, story_id: i64, doc: &str, used: &Used) {
    let story = {
        let w = ws.borrow();
        match startable(&w) {
            Ok(s) if s.id == Some(story_id) => s,
            Ok(_) => return,
            Err(e) => {
                drop(w);
                let mut w = ws.borrow_mut();
                say(&mut w, story_id, format!("error: {e}"));
                return;
            }
        }
    };
    if let Err(e) = launch(ws, &story, doc.to_string(), Some(used)) {
        let mut w = ws.borrow_mut();
        say(&mut w, story_id, format!("error: {e}"));
    }
}

/// The selected story, when the agent can be started on it now.
fn startable(w: &Workspace) -> Result<Story, String> {
    let story = w.story().cloned().ok_or("no story selected")?;
    let story_id = story.id.ok_or("story has no id")?;
    if story.repos.is_empty() {
        return Err("no repos yet (s asks for them)".into());
    }
    if let Some(r) = story.repos.iter().find(|r| r.branch.is_none()) {
        return Err(format!(
            "{} has no feature branch yet (s cuts them)",
            r.slug
        ));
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

/// The plan file from `doc` when it is not there yet, the handover
/// message, the session (continuing the story's transcript) and the
/// agent child.
fn launch(ws: &Shared, story: &Story, doc: String, used: Option<&Used>) -> Result<(), String> {
    let mut w = ws.borrow_mut();
    let story_id = story.id.unwrap_or_default();
    let cfg = w.cfg.work.clone();
    let backend = agent_backend(&cfg, &story.repos)?;
    let cwd = story.repos[0].root.clone();
    let rel = plan::rel(&story.key);
    let (path, fresh) = plan::ensure(&cwd, &story.key, || doc).map_err(|e| format!("{e:#}"))?;
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let first = prompt::handover(&story.key, &rel, &cwd, &text);
    let history = w.db.list_turns(story_id).unwrap_or_default();
    let mut state = AgentState::new(story_id, history);
    let context = match used {
        Some(Used::Vectors(e)) if fresh => format!("; related code by vectors ({e})"),
        Some(Used::Terms(why)) if fresh => format!("; related code by terms ({why})"),
        Some(Used::Kludge(b)) if fresh => format!("; related code from kludge ({b})"),
        _ => String::new(),
    };
    state.system(
        &w.db,
        format!(
            "starting {} in {}; the brief is {rel} ({}){context}",
            backend.describe(),
            cwd.display(),
            if fresh {
                "written now"
            } else {
                "as you left it"
            }
        ),
    );
    let label = format!(
        "sent {}: {rel} ({}: the story, {} repo(s), {}the rules, the plan section)",
        story.key,
        if fresh {
            "written now"
        } else {
            "as you left it"
        },
        story.repos.len(),
        if story.notes.trim().is_empty() {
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
