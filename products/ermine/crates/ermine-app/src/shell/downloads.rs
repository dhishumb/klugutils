//! Downloads: CEF's download handler feeds a list the shell owns; the `download-*`
//! commands act on it by index (1-based, as qutebrowser shows them) and the chrome draws it
//! as a bar at `downloads.position`. The "Save file to:" prompt follows
//! `downloads.location.*`.

use super::*;
use std::path::{Path, PathBuf};

/// `Download::open_after` for `prompt-open-download --pdfjs` (`Ctrl-P` in the prompt):
/// show the finished file in a new tab instead of running a program on it. Not a command
/// line anyone can type (it starts with NUL).
const VIEW_IN_TAB: &str = "\0view-in-tab";

/// The download location prompt's title starts with this (`prompt-fileselect-external`
/// answers only that prompt).
pub(super) const LOCATION_PROMPT: &str = "Save file to:";

/// How long a finished download's row stays in the bar: a success for
/// `downloads.bar.keep_finished` (4 s), a failure or cancellation this many times as
/// long, to be noticed. Only the row goes; the entry stays in the list for the
/// `download-*` commands (`download-retry` finds a failed one) until
/// `downloads.remove_finished` or `download-remove`/`download-clear` removes it.
const FAILED_FACTOR: u32 = 3;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DlState {
    /// Waiting for the location prompt.
    Pending,
    Running,
    Done,
    Canceled,
    Error(String),
}

pub struct Download {
    pub id: u32,
    /// Id of the browser that started it (from its progress reports; 0 before the first):
    /// CEF cancels a download when that browser closes, so its pane is not discarded.
    pub browser: i32,
    pub url: String,
    pub name: String,
    pub path: PathBuf,
    pub state: DlState,
    pub total: i64,
    pub received: i64,
    pub speed: i64,
    pub percent: i32,
    pub finished_at: Option<Instant>,
    /// A finished download's row leaves the bar at this time
    /// (`downloads.bar.keep_finished`, three times it for a failure); None once it has
    /// left (or while it runs: a running row shows unless it is `hidden`).
    bar_until: Option<Instant>,
    /// The user hid the bar while this one ran (`download-bar-toggle`, Escape, the ✕): it
    /// goes on without a row, counted in the statusbar, until it fails (its row comes
    /// back) or the bar is shown again.
    hidden: bool,
    /// The user canceled it (`download-cancel`, a dismissed location prompt): its end is
    /// no news, so a hidden one stays hidden.
    canceled_by_user: bool,
    /// The location callback while the prompt is open.
    before: Option<BeforeDownloadCallback>,
    /// CEF's control callback, from the latest update.
    control: Option<DownloadItemCallback>,
    /// Cancel at the next update (the prompt was dismissed).
    cancel_requested: bool,
    /// `prompt-open-download`: open with this command line once done ("" = dispatcher).
    open_after: Option<String>,
    /// Chosen explicitly (`:download --dest`, prompt answer); kept for `download-retry`.
    chosen_path: Option<PathBuf>,
}

impl Download {
    fn new(id: u32, browser: i32, url: String, name: String, path: PathBuf, total: i64) -> Self {
        Download {
            id,
            browser,
            url,
            name,
            path,
            state: DlState::Pending,
            total,
            received: 0,
            speed: 0,
            percent: -1,
            finished_at: None,
            bar_until: None,
            hidden: false,
            canceled_by_user: false,
            before: None,
            control: None,
            cancel_requested: false,
            open_after: None,
            chosen_path: None,
        }
    }

    pub(super) fn finished(&self) -> bool {
        matches!(
            self.state,
            DlState::Done | DlState::Canceled | DlState::Error(_)
        )
    }

    /// The download just finished (in its current state): stamp it and start its row's
    /// time in the bar, from now (a later finish restarts it): `keep` for a success,
    /// [`FAILED_FACTOR`] times it for a failure or cancellation. A failure, or a
    /// cancellation the user did not ask for (its tab closed), needs the user: a hidden
    /// row comes back for it.
    fn mark_finished(&mut self, now: Instant, keep: Duration) {
        self.finished_at = Some(now);
        let shown = if self.state == DlState::Done {
            keep
        } else {
            keep * FAILED_FACTOR
        };
        self.bar_until = Some(now + shown);
        if matches!(self.state, DlState::Error(_))
            || (self.state == DlState::Canceled && !self.canceled_by_user)
        {
            self.hidden = false;
        }
    }

    /// Whether its row is in the bar: running or waiting unless the bar was hidden,
    /// finished until its time is up or the user acted on it.
    fn in_bar(&self) -> bool {
        !self.hidden && (!self.finished() || self.bar_until.is_some())
    }

    /// Running or waiting with its row hidden: what the statusbar counts.
    fn hidden_running(&self) -> bool {
        self.hidden && !self.finished()
    }

    /// The user acted on it (opened it): its row leaves the bar now.
    fn leave_bar(&mut self) {
        self.bar_until = None;
    }
}

/// Take the finished rows whose time is up out of the bar; true when one left.
fn expire_bar(downloads: &mut [Download], now: Instant) -> bool {
    let mut changed = false;
    for d in downloads {
        if d.bar_until.is_some_and(|t| t <= now) {
            d.bar_until = None;
            changed = true;
        }
    }
    changed
}

/// When the next row leaves the bar. A hidden row's time runs too (a failure shows it
/// again), so it is counted.
fn bar_deadline(downloads: &[Download]) -> Option<Instant> {
    downloads.iter().filter_map(|d| d.bar_until).min()
}

/// `downloads.bar.keep_finished` (ms) as the time a done row stays: 0 to a day.
fn bar_keep_from(ms: i64) -> Duration {
    Duration::from_millis(ms.clamp(0, ermine_core::aging::MAX_AGE.as_millis() as i64) as u64)
}

/// Hide the bar (`download-bar-toggle`, Escape, the ✕): every row leaves it now; a
/// running download goes on without one. True when a row left.
fn hide_bar(downloads: &mut [Download]) -> bool {
    let mut changed = false;
    for d in downloads.iter_mut().filter(|d| d.in_bar()) {
        changed = true;
        if d.finished() {
            d.leave_bar();
        } else {
            d.hidden = true;
        }
    }
    changed
}

/// Show the hidden running rows again (`download-bar-toggle` on a hidden bar); how many.
fn show_hidden(downloads: &mut [Download]) -> usize {
    let mut n = 0;
    for d in downloads.iter_mut().filter(|d| d.hidden_running()) {
        d.hidden = false;
        n += 1;
    }
    n
}

/// The statusbar's word for the downloads that run with their rows hidden: `↓1 34%`
/// (their count, and how far they are together once every size is known); None when
/// there are none, so a hidden download is never out of sight.
fn hidden_indicator(downloads: &[Download]) -> Option<String> {
    let hidden: Vec<&Download> = downloads.iter().filter(|d| d.hidden_running()).collect();
    if hidden.is_empty() {
        return None;
    }
    let total: i64 = hidden.iter().map(|d| d.total).sum();
    let received: i64 = hidden.iter().map(|d| d.received.max(0)).sum();
    let known = hidden.iter().all(|d| d.total > 0);
    Some(if known && total > 0 {
        format!(
            "↓{} {}%",
            hidden.len(),
            (received * 100 / total).clamp(0, 100)
        )
    } else {
        format!("↓{}", hidden.len())
    })
}

/// Snapshot of a CEF `DownloadItem`, taken inside the callback.
pub struct DlUpdate {
    pub id: u32,
    /// The browser the download came from.
    pub browser: i32,
    pub url: String,
    pub name: String,
    pub path: String,
    pub in_progress: bool,
    pub complete: bool,
    pub canceled: bool,
    pub interrupted: Option<String>,
    pub total: i64,
    pub received: i64,
    pub speed: i64,
    pub percent: i32,
}

pub const DOWNLOAD_ROW_H: f32 = 18.0;

fn human_size(bytes: i64) -> String {
    if bytes < 0 {
        return "?".into();
    }
    let units = ["B", "k", "M", "G", "T"];
    let mut v = bytes as f64;
    let mut i = 0;
    while v >= 1024.0 && i < units.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{bytes}B")
    } else {
        format!("{v:.1}{}", units[i])
    }
}

fn human_time(secs: i64) -> String {
    if secs < 0 {
        return "?".into();
    }
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m{:02}s", secs / 60, secs % 60)
    } else {
        format!("{}h{:02}m", secs / 3600, (secs % 3600) / 60)
    }
}

impl Shell {
    // --- CEF callbacks (main thread) --------------------------------------------------------

    /// `on_before_download`: pick the destination, asking per `downloads.location.prompt`.
    pub(super) fn download_requested(
        &mut self,
        id: u32,
        url: String,
        suggested: String,
        cb: BeforeDownloadCallback,
    ) {
        // Chromium sanitizes the name already; this is the guarantee that it stays a plain
        // file name inside the chosen directory.
        let name = safe_filename(&suggested);
        let dest = self.pending_dests.remove(&url);
        let idx = match self.downloads.iter().position(|d| d.id == id) {
            Some(i) => {
                // A progress report may precede this callback, without the suggested name.
                self.downloads[i].name = name.clone();
                self.downloads[i].url = url.clone();
                i
            }
            None => {
                prune_downloads(&mut self.downloads, Instant::now());
                self.downloads.push(Download::new(
                    id,
                    0,
                    url.clone(),
                    name.clone(),
                    PathBuf::new(),
                    -1,
                ));
                self.downloads.len() - 1
            }
        };
        let dir = self.download_dir();
        if let Some(dest) = dest {
            let path = resolve_dest(&dest.to_string_lossy(), &dir, &name);
            return self.download_start_to(idx, path, cb);
        }
        if !self.core.config.get_bool("downloads.location.prompt") {
            let path = dir.join(&name);
            return self.download_start_to(idx, path, cb);
        }
        // Ask. The callback is parked on the entry so prompt-open-download can take it.
        self.downloads[idx].before = Some(cb);
        let suggestion = match self
            .core
            .config
            .get_string("downloads.location.suggestion")
            .as_str()
        {
            "filename" => name.clone(),
            "both" => dir.join(&name).to_string_lossy().into_owned(),
            _ => format!("{}/", dir.to_string_lossy().trim_end_matches('/')),
        };
        let dir_for_answer = dir.clone();
        self.ask(Prompt {
            title: format!("{LOCATION_PROMPT} ({name})"),
            kind: PromptKind::Text {
                default: suggestion,
                suggest: None,
                on_answer: Box::new(move |s, answer| {
                    let Some(i) = s.downloads.iter().position(|d| d.id == id) else {
                        return;
                    };
                    let Some(cb) = s.downloads[i].before.take() else {
                        return; // prompt-open-download already took it
                    };
                    match answer {
                        Some(text) if !text.trim().is_empty() => {
                            let path = resolve_dest(text.trim(), &dir_for_answer, &name);
                            if s.core.config.get_bool("downloads.location.remember")
                                && let Some(parent) = path.parent()
                            {
                                s.download_dir_remembered = Some(parent.to_path_buf());
                            }
                            s.downloads[i].chosen_path = Some(path.clone());
                            s.download_start_to(i, path, cb);
                        }
                        _ => {
                            // No way to refuse through this callback: continue into the
                            // cache and cancel at the first progress report.
                            let tmp = s.download_tmp_dir().join(&name);
                            let keep = s.bar_keep();
                            let d = &mut s.downloads[i];
                            d.path = tmp.clone();
                            d.cancel_requested = true;
                            d.canceled_by_user = true;
                            d.state = DlState::Canceled;
                            d.mark_finished(Instant::now(), keep);
                            cb.cont(Some(&CefString::from(tmp.to_string_lossy().as_ref())), 0);
                            s.schedule_download_cleanup();
                            s.refresh_downloads();
                        }
                    }
                }),
            },
        });
        self.refresh_downloads();
    }

    fn download_start_to(&mut self, idx: usize, path: PathBuf, cb: BeforeDownloadCallback) {
        if let Some(parent) = path.parent() {
            let _ = create_private_dir(parent);
        }
        let d = &mut self.downloads[idx];
        d.path = path.clone();
        d.state = DlState::Running;
        tracing::info!(id = d.id, url = d.url, "download to {}", path.display());
        cb.cont(Some(&CefString::from(path.to_string_lossy().as_ref())), 0);
        self.refresh_downloads();
    }

    /// `on_download_updated`: progress, completion, cancellation.
    pub(super) fn download_updated(&mut self, u: DlUpdate, cb: DownloadItemCallback) {
        let keep = self.bar_keep();
        let idx = match self.downloads.iter().position(|d| d.id == u.id) {
            Some(i) => i,
            None => {
                prune_downloads(&mut self.downloads, Instant::now());
                self.downloads.push(Download::new(
                    u.id,
                    u.browser,
                    u.url.clone(),
                    safe_filename(&u.name),
                    PathBuf::from(&u.path),
                    u.total,
                ));
                self.downloads.len() - 1
            }
        };
        let d = &mut self.downloads[idx];
        d.browser = u.browser;
        d.control = Some(cb.clone());
        if d.cancel_requested {
            d.cancel_requested = false;
            cb.cancel();
        }
        if !u.path.is_empty() && d.path.as_os_str().is_empty() {
            d.path = PathBuf::from(&u.path);
        }
        if d.name == "download" && !u.name.is_empty() {
            d.name = safe_filename(&u.name);
        }
        d.total = u.total;
        d.received = u.received;
        d.speed = u.speed;
        d.percent = u.percent;
        let was_finished = d.finished();
        if u.complete {
            d.state = DlState::Done;
        } else if u.canceled {
            if d.state != DlState::Canceled {
                d.state = DlState::Canceled;
            }
            let _ = std::fs::remove_file(&d.path);
        } else if let Some(reason) = &u.interrupted {
            d.state = DlState::Error(reason.clone());
        } else if u.in_progress && d.state == DlState::Pending {
            d.state = DlState::Running;
        }
        let now_finished = d.finished();
        if now_finished && !was_finished {
            d.mark_finished(Instant::now(), keep);
            tracing::info!(id = d.id, state = ?d.state, "download finished: {}", d.path.display());
            // Done with its row hidden: the statusbar's count drops, and says which.
            let done_hidden = d.state == DlState::Done && d.hidden && d.open_after.is_none();
            if done_hidden {
                let name = d.name.clone();
                self.info(format!("Downloaded {name}"));
            }
            let d = &mut self.downloads[idx];
            if d.state == DlState::Done
                && let Some(cmdline) = d.open_after.take()
            {
                // Opened for the user (`prompt-open-download`): nothing left to notice.
                d.leave_bar();
                let path = d.path.clone();
                if cmdline == VIEW_IN_TAB {
                    // `--pdfjs`: Chromium's own viewer shows the file (PDFs and more).
                    match url::Url::from_file_path(&path) {
                        Ok(url) => {
                            let pos = self.new_tab_index(false);
                            self.open_tab(url.as_str(), false, pos);
                        }
                        Err(()) => self.error(format!("Can't view {}", path.display())),
                    }
                } else {
                    self.open_download_file(&path, &cmdline, false);
                }
            }
            self.schedule_download_cleanup();
        }
        self.refresh_downloads();
    }

    // --- directories ------------------------------------------------------------------------

    /// `downloads.location.directory`, else the remembered directory, else `~/Downloads`.
    fn download_dir(&self) -> PathBuf {
        match self.core.config.get("downloads.location.directory") {
            Value::Str(s) if !s.is_empty() => PathBuf::from(crate::process::expand_user(&s)),
            _ => self.download_dir_remembered.clone().unwrap_or_else(|| {
                PathBuf::from(std::env::var("HOME").unwrap_or_default()).join("Downloads")
            }),
        }
    }

    fn download_tmp_dir(&self) -> PathBuf {
        let dir = crate::ermine_dir().join("cache").join("downloads");
        let _ = create_private_dir(&dir);
        dir
    }

    // --- commands ---------------------------------------------------------------------------

    pub(super) fn cmd_download(&mut self, inv: &Invocation) {
        let args = &inv.args;
        match inv.name.as_str() {
            "download" => {
                if args.flag("mhtml") {
                    return self.error("download --mhtml: not supported with CEF".into());
                }
                let url = match args.pos(0) {
                    Some(u) => self.fuzzy_url(u),
                    None => self.state.url.clone(),
                };
                if url.is_empty() {
                    return self.error("No URL to download".into());
                }
                if let Some(dest) = args.value("dest") {
                    self.pending_dests.insert(
                        Instant::now(),
                        url.clone(),
                        PathBuf::from(crate::process::expand_user(dest)),
                    );
                }
                self.start_download(&url);
            }
            "download-cancel" => {
                if args.flag("all") {
                    let ids: Vec<usize> = (0..self.downloads.len())
                        .filter(|&i| !self.downloads[i].finished())
                        .collect();
                    for i in ids {
                        self.cancel_download(i);
                    }
                    return;
                }
                let Some(i) = self.download_index(inv.count) else {
                    return;
                };
                if self.downloads[i].finished() {
                    return self.error(format!("Download {} is already done!", i + 1));
                }
                self.cancel_download(i);
            }
            "download-clear" => {
                self.downloads.retain(|d| !d.finished());
                self.refresh_downloads();
            }
            "download-delete" => {
                let Some(i) = self.download_index(inv.count) else {
                    return;
                };
                if self.downloads[i].state != DlState::Done {
                    return self.error(format!("Download {} is not done!", i + 1));
                }
                let path = self.downloads[i].path.clone();
                match std::fs::remove_file(&path) {
                    Ok(()) => {
                        self.downloads.remove(i);
                        self.info(format!("Deleted {}", path.display()));
                        self.refresh_downloads();
                    }
                    Err(e) => self.error(format!("Failed to delete {}: {e}", path.display())),
                }
            }
            "download-open" => {
                let Some(i) = self.download_index(inv.count) else {
                    return;
                };
                if self.downloads[i].state != DlState::Done {
                    return self.error(format!("Download {} is not done!", i + 1));
                }
                let path = self.downloads[i].path.clone();
                let cmdline = args.pos(0).unwrap_or("").to_string();
                self.downloads[i].leave_bar();
                self.refresh_downloads();
                self.open_download_file(&path, &cmdline, args.flag("dir"));
            }
            "download-remove" => {
                if args.flag("all") {
                    self.downloads.retain(|d| !d.finished());
                    self.refresh_downloads();
                    return;
                }
                let Some(i) = self.download_index(inv.count) else {
                    return;
                };
                if !self.downloads[i].finished() {
                    return self.error(format!("Download {} is not done!", i + 1));
                }
                self.downloads.remove(i);
                self.refresh_downloads();
            }
            "download-retry" => {
                let i = match inv.count {
                    Some(_) => match self.download_index(inv.count) {
                        Some(i) => i,
                        None => return,
                    },
                    None => match self
                        .downloads
                        .iter()
                        .rposition(|d| matches!(d.state, DlState::Error(_) | DlState::Canceled))
                    {
                        Some(i) => i,
                        None => return self.error("No failed downloads!".into()),
                    },
                };
                if !matches!(
                    self.downloads[i].state,
                    DlState::Error(_) | DlState::Canceled
                ) {
                    return self.error(format!("Download {} did not fail!", i + 1));
                }
                let d = self.downloads.remove(i);
                if let Some(p) = d.chosen_path {
                    self.pending_dests.insert(Instant::now(), d.url.clone(), p);
                }
                self.start_download(&d.url);
            }
            "download-bar-toggle" => {
                if args.flag("hide") || self.downloads.iter().any(Download::in_bar) {
                    self.downloads_hide();
                } else if show_hidden(&mut self.downloads) > 0 {
                    self.refresh_downloads();
                } else {
                    self.info("No download is running".into());
                }
            }
            "prompt-open-download" => {
                let cmdline = if args.flag("pdfjs") {
                    VIEW_IN_TAB.to_string()
                } else {
                    args.pos(0).unwrap_or("").to_string()
                };
                let Some(i) = self.downloads.iter().position(|d| d.before.is_some()) else {
                    return self.error("No download is being asked about".into());
                };
                let cb = self.downloads[i].before.take().unwrap();
                let tmp = self.download_tmp_dir().join(&self.downloads[i].name);
                self.downloads[i].open_after = Some(cmdline);
                // Dismiss the location prompt; its answer closure finds no callback and stops.
                if let Some(p) = self.active_prompt.take() {
                    self.finish_prompt(p, PromptAnswer::Cancel);
                }
                self.download_start_to(i, tmp, cb);
            }
            other => self.error(format!("{other}: not implemented yet")),
        }
    }

    /// Hint target `download` and `:download`: let CEF fetch `url`; the handler picks the
    /// destination.
    pub(super) fn start_download(&mut self, url: &str) {
        let Some(host) = self.host() else {
            return self.error("No tab to download from".into());
        };
        host.start_download(Some(&CefString::from(url)));
    }

    /// `count` is 1-based; without a count the last download.
    fn download_index(&mut self, count: Option<usize>) -> Option<usize> {
        if self.downloads.is_empty() {
            self.error("There's no download!".into());
            return None;
        }
        match count {
            None => Some(self.downloads.len() - 1),
            Some(c) if c >= 1 && c <= self.downloads.len() => Some(c - 1),
            Some(c) => {
                self.error(format!("There's no download {c}!"));
                None
            }
        }
    }

    fn cancel_download(&mut self, i: usize) {
        let keep = self.bar_keep();
        let d = &mut self.downloads[i];
        d.canceled_by_user = true;
        match &d.control {
            Some(cb) => {
                cb.cancel();
                d.state = DlState::Canceled;
                d.mark_finished(Instant::now(), keep);
            }
            None => d.cancel_requested = true,
        }
        self.schedule_download_cleanup();
        self.refresh_downloads();
    }

    /// Open a finished download: with `cmdline` (`{}` = the file), else
    /// `downloads.open_dispatcher`, else the platform opener.
    fn open_download_file(&mut self, path: &Path, cmdline: &str, dir: bool) {
        let target = if dir {
            path.parent().map(Path::to_path_buf).unwrap_or_default()
        } else {
            path.to_path_buf()
        };
        let target = target.to_string_lossy().into_owned();
        let cmdline = if cmdline.is_empty() {
            self.core.config.get_string("downloads.open_dispatcher")
        } else {
            cmdline.to_string()
        };
        let (cmd, args): (String, Vec<String>) = if cmdline.trim().is_empty() {
            let opener = if cfg!(target_os = "macos") {
                "open"
            } else {
                "xdg-open"
            };
            (opener.into(), vec![target])
        } else {
            let mut words = ermine_core::split::split(&cmdline, false);
            if words.is_empty() {
                return self.error("Empty command for download-open".into());
            }
            if words.iter().any(|w| w.contains("{}")) {
                for w in &mut words {
                    *w = w.replace("{}", &target);
                }
            } else {
                words.push(target);
            }
            let cmd = words.remove(0);
            (cmd, words)
        };
        if let Err(e) = crate::process::start_detached(&crate::process::expand_user(&cmd), &args) {
            self.error(format!("Error while opening download: {e}"));
        }
    }

    // --- bar + cleanup ----------------------------------------------------------------------

    /// `downloads.bar.keep_finished`: how long a done row stays in the bar, at most a day
    /// (the one-day rule; a larger value would also overflow the row's deadline).
    fn bar_keep(&self) -> Duration {
        let ms = self.core.config.get_int("downloads.bar.keep_finished");
        bar_keep_from(ms)
    }

    /// Hide the bar now (`download-bar-toggle`, Escape, the bar's ✕): its rows go, the
    /// running downloads go on and the statusbar counts them.
    pub(super) fn downloads_hide(&mut self) {
        if hide_bar(&mut self.downloads) {
            self.refresh_downloads();
        }
    }

    /// `downloads.remove_finished`: schedule the next removal (ms; -1 = never).
    fn schedule_download_cleanup(&mut self) {
        let ms = self.core.config.get_int("downloads.remove_finished");
        if ms < 0 {
            return;
        }
        let at = Instant::now() + Duration::from_millis(ms as u64);
        self.downloads_cleanup = Some(self.downloads_cleanup.map_or(at, |t| t.min(at)));
    }

    /// The next `downloads.remove_finished` sweep or row leaving the bar.
    pub(super) fn downloads_cleanup_deadline(&self) -> Option<Instant> {
        [self.downloads_cleanup, bar_deadline(&self.downloads)]
            .into_iter()
            .flatten()
            .min()
    }

    pub(super) fn download_tick(&mut self, now: Instant) {
        if expire_bar(&mut self.downloads, now) {
            self.refresh_downloads();
        }
        let Some(at) = self.downloads_cleanup else {
            return;
        };
        if at > now {
            return;
        }
        self.downloads_cleanup = None;
        let ms = self.core.config.get_int("downloads.remove_finished");
        if ms < 0 {
            return;
        }
        let ttl = Duration::from_millis(ms as u64);
        let before = self.downloads.len();
        self.downloads
            .retain(|d| !d.finished() || d.finished_at.is_none_or(|t| now - t < ttl));
        if self.downloads.iter().any(|d| d.finished()) {
            self.schedule_download_cleanup();
        }
        if self.downloads.len() != before {
            self.refresh_downloads();
        }
    }

    /// Mirror the list into the chrome state and re-lay-out the web view if the bar changed.
    /// Rows keep their list numbers (what the `download-*` counts mean), so the bar may
    /// skip numbers of downloads whose rows have left it.
    pub(super) fn refresh_downloads(&mut self) {
        let rows: Vec<ui::DownloadRow> = self
            .downloads
            .iter()
            .enumerate()
            .filter(|(_, d)| d.in_bar())
            .map(|(i, d)| {
                let (text, kind, progress) = match &d.state {
                    DlState::Pending => (
                        format!("{}: {} [waiting for location]", i + 1, d.name),
                        ui::DownloadKind::Running,
                        0.0,
                    ),
                    DlState::Running => {
                        let eta = if d.speed > 0 && d.total > 0 {
                            human_time((d.total - d.received) / d.speed)
                        } else {
                            "?".into()
                        };
                        let pct = if d.percent >= 0 {
                            format!("{:>2}%", d.percent)
                        } else {
                            " ?%".into()
                        };
                        (
                            format!(
                                "{}: {} [{:>8}/s|{:>6}|{}|{}/{}]",
                                i + 1,
                                d.name,
                                human_size(d.speed),
                                eta,
                                pct,
                                human_size(d.received),
                                human_size(d.total)
                            ),
                            ui::DownloadKind::Running,
                            if d.percent >= 0 {
                                d.percent as f32 / 100.0
                            } else {
                                0.0
                            },
                        )
                    }
                    DlState::Done => (
                        format!(
                            "{}: {} [done|{}] {}",
                            i + 1,
                            d.name,
                            human_size(d.total.max(d.received)),
                            d.path.display()
                        ),
                        ui::DownloadKind::Done,
                        1.0,
                    ),
                    DlState::Canceled => (
                        format!("{}: {} [canceled]", i + 1, d.name),
                        ui::DownloadKind::Error,
                        0.0,
                    ),
                    DlState::Error(reason) => (
                        format!("{}: {} [error: {reason}]", i + 1, d.name),
                        ui::DownloadKind::Error,
                        0.0,
                    ),
                };
                ui::DownloadRow {
                    text,
                    kind,
                    progress,
                }
            })
            .collect();
        let before = self.state.downloads_height;
        self.state.downloads_height = if rows.is_empty() {
            0.0
        } else {
            rows.len() as f32 * DOWNLOAD_ROW_H + 4.0
        };
        let hidden = self.downloads.iter().filter(|d| d.hidden_running()).count();
        let logged = (self.state.downloads_height, hidden);
        if logged != self.downloads_logged {
            // What tests/downloads_bar.py reads: when the bar's room or the statusbar's
            // count changed, without asking Ermine anything (which wakes it).
            self.downloads_logged = logged;
            tracing::debug!(
                "downloads bar: {} rows, {} px, {hidden} hidden running",
                rows.len(),
                self.state.downloads_height
            );
        }
        // Under `pane-fullscreen` the statusbar shows for it (`pane_fullscreen_statusbar`,
        // before the next frame).
        self.state.downloads_indicator = hidden_indicator(&self.downloads);
        self.state.downloads_top = self.core.config.get_string("downloads.position") != "bottom";
        self.state.download_colors = ui::DownloadColors {
            bar_bg: self.core.config.get_string("colors.downloads.bar.bg"),
            start_fg: self.core.config.get_string("colors.downloads.start.fg"),
            start_bg: self.core.config.get_string("colors.downloads.start.bg"),
            stop_fg: self.core.config.get_string("colors.downloads.stop.fg"),
            stop_bg: self.core.config.get_string("colors.downloads.stop.bg"),
            system_fg: self.core.config.get_string("colors.downloads.system.fg"),
            system_bg: self.core.config.get_string("colors.downloads.system.bg"),
            error_fg: self.core.config.get_string("colors.downloads.error.fg"),
            error_bg: self.core.config.get_string("colors.downloads.error.bg"),
        };
        self.state.downloads = rows;
        if self.state.downloads_height != before {
            self.relayout();
        }
        self.request_redraw();
    }
}

/// A server's suggested file name as a plain name that stays inside the directory it is
/// joined to: only the part after the last `/` or `\`, no NUL or other control
/// characters, no leading or trailing dots or spaces (so no `..`, no hidden dotfile),
/// at most 255 bytes with the extension kept; `download` when nothing is left.
fn safe_filename(suggested: &str) -> String {
    let base = suggested.rsplit(['/', '\\']).next().unwrap_or("");
    let clean: String = base.chars().filter(|c| !c.is_control()).collect();
    let clean = clean.trim_matches(|c: char| c == '.' || c.is_whitespace());
    if clean.is_empty() {
        return "download".into();
    }
    const MAX: usize = 255;
    if clean.len() <= MAX {
        return clean.to_string();
    }
    let ext = match clean.rsplit_once('.') {
        Some((_, ext)) if !ext.is_empty() && ext.len() <= 16 => {
            &clean[clean.len() - ext.len() - 1..]
        }
        _ => "",
    };
    let mut stem_end = MAX - ext.len();
    while !clean.is_char_boundary(stem_end) {
        stem_end -= 1;
    }
    format!("{}{ext}", &clean[..stem_end])
}

/// `create_dir_all` with 0700 for every directory it creates; existing ones keep their
/// mode (a user's `~/Downloads` is theirs to set).
fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

/// Turn a prompt answer or `--dest` into a full path: `~` expanded, relative to `dir`, a
/// directory (existing, or written with a trailing slash) gets `name` appended.
fn resolve_dest(text: &str, dir: &Path, name: &str) -> PathBuf {
    let expanded = crate::process::expand_user(text);
    let mut path = PathBuf::from(&expanded);
    if path.is_relative() {
        path = dir.join(path);
    }
    if expanded.ends_with('/') || path.is_dir() {
        path = path.join(name);
    }
    path
}

/// Finished downloads the list keeps at most (the oldest finished go first): the
/// `download-*` commands number them, and a day of downloading must not grow it without end.
pub(super) const MAX_FINISHED: usize = 200;

/// The one-day rule for the download list (`ermine_core::aging`), whatever
/// `downloads.remove_finished` says (its -1 keeps them only up to this): a finished
/// download leaves the list a day after it finished (its file stays where it is), and
/// past `MAX_FINISHED` finished ones the oldest leave. Running and waiting downloads
/// always stay. Whether any left.
pub(super) fn prune_downloads(list: &mut Vec<Download>, now: Instant) -> bool {
    let before = list.len();
    list.retain(|d| {
        !d.finished()
            || d.finished_at
                .is_none_or(|t| !ermine_core::aging::expired(t, now))
    });
    let mut finished: Vec<(Instant, usize)> = list
        .iter()
        .enumerate()
        .filter(|(_, d)| d.finished())
        .map(|(i, d)| (d.finished_at.unwrap_or(now), i))
        .collect();
    if finished.len() > MAX_FINISHED {
        finished.sort();
        let mut drop: Vec<usize> = finished[..finished.len() - MAX_FINISHED]
            .iter()
            .map(|(_, i)| *i)
            .collect();
        drop.sort_unstable();
        for i in drop.into_iter().rev() {
            list.remove(i);
        }
    }
    list.len() != before
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dl(id: u32) -> Download {
        let mut d = Download::new(
            id,
            1,
            format!("https://x/{id}"),
            format!("f{id}"),
            PathBuf::new(),
            10,
        );
        d.state = DlState::Running;
        d
    }

    /// `downloads.bar.keep_finished`'s default, and a failure's time.
    const DONE_IN_BAR: Duration = Duration::from_secs(4);
    const FAILED_IN_BAR: Duration = Duration::from_secs(12);

    #[test]
    fn the_setting_is_the_times() {
        assert_eq!(
            ermine_core::settings::default_value("downloads.bar.keep_finished"),
            Some(Value::Int(DONE_IN_BAR.as_millis() as i64))
        );
        assert_eq!(DONE_IN_BAR * FAILED_FACTOR, FAILED_IN_BAR);
        assert_eq!(bar_keep_from(4000), DONE_IN_BAR);
        // Out of range: no negative time, and never past a day (a huge value would
        // overflow the deadline).
        assert_eq!(bar_keep_from(-5), Duration::ZERO);
        assert_eq!(bar_keep_from(i64::MAX), ermine_core::aging::MAX_AGE);
        let mut d = dl(2);
        d.state = DlState::Error("x".into());
        d.mark_finished(Instant::now(), bar_keep_from(i64::MAX));
        // A shorter setting is shorter for both.
        let t0 = Instant::now();
        let mut d = dl(1);
        d.state = DlState::Error("x".into());
        d.mark_finished(t0, Duration::from_millis(500));
        assert_eq!(d.bar_until, Some(t0 + Duration::from_millis(1500)));
    }

    fn finish(d: &mut Download, state: DlState, now: Instant) {
        d.state = state;
        d.mark_finished(now, DONE_IN_BAR);
    }

    /// The list numbers of the rows in the bar.
    fn bar(list: &[Download]) -> Vec<u32> {
        list.iter().filter(|d| d.in_bar()).map(|d| d.id).collect()
    }

    #[test]
    fn running_rows_stay_in_the_bar() {
        let t0 = Instant::now();
        let mut list = vec![
            dl(1),
            Download::new(2, 0, String::new(), "p".into(), PathBuf::new(), -1),
        ];
        assert_eq!(bar_deadline(&list), None);
        assert!(!expire_bar(&mut list, t0 + Duration::from_secs(3600)));
        assert_eq!(bar(&list), [1, 2]);
    }

    #[test]
    fn success_leaves_the_bar_after_its_time() {
        let t0 = Instant::now();
        let mut list = vec![dl(1)];
        finish(&mut list[0], DlState::Done, t0);
        assert_eq!(bar_deadline(&list), Some(t0 + DONE_IN_BAR));
        assert!(!expire_bar(
            &mut list,
            t0 + DONE_IN_BAR - Duration::from_millis(1)
        ));
        assert_eq!(bar(&list), [1]);
        assert!(expire_bar(&mut list, t0 + DONE_IN_BAR));
        assert_eq!(bar(&list), [] as [u32; 0]);
        assert_eq!(bar_deadline(&list), None, "no wakeup left once it has gone");
        assert_eq!(list.len(), 1, "the entry stays in the list");
    }

    #[test]
    fn failure_and_cancel_stay_longer_and_stay_listed() {
        assert!(FAILED_IN_BAR > DONE_IN_BAR);
        let t0 = Instant::now();
        let mut list = vec![dl(1), dl(2)];
        finish(&mut list[0], DlState::Error("NETWORK_FAILED".into()), t0);
        finish(&mut list[1], DlState::Canceled, t0);
        assert!(!expire_bar(&mut list, t0 + DONE_IN_BAR));
        assert_eq!(bar(&list), [1, 2]);
        assert!(!expire_bar(
            &mut list,
            t0 + FAILED_IN_BAR - Duration::from_millis(1)
        ));
        assert!(expire_bar(&mut list, t0 + FAILED_IN_BAR));
        assert_eq!(bar(&list), [] as [u32; 0]);
        // Still there for `download-retry`, which looks for the last failed entry.
        assert!(
            list.iter()
                .any(|d| matches!(d.state, DlState::Error(_) | DlState::Canceled))
        );
    }

    #[test]
    fn a_later_finish_has_its_own_full_time() {
        let t0 = Instant::now();
        let mut list = vec![dl(1), dl(2), dl(3)];
        finish(&mut list[0], DlState::Done, t0);
        let t1 = t0 + Duration::from_secs(3);
        finish(&mut list[1], DlState::Done, t1);
        // The first one's time is up; the newer one shows on, as does the running one.
        assert!(expire_bar(&mut list, t0 + DONE_IN_BAR));
        assert_eq!(bar(&list), [2, 3]);
        assert_eq!(bar_deadline(&list), Some(t1 + DONE_IN_BAR));
        assert!(expire_bar(&mut list, t1 + DONE_IN_BAR));
        assert_eq!(bar(&list), [3]);
        // Marking the same entry finished again restarts its time from then.
        let t2 = t1 + Duration::from_secs(10);
        finish(&mut list[2], DlState::Canceled, t2);
        let t3 = t2 + Duration::from_secs(5);
        finish(&mut list[2], DlState::Error("x".into()), t3);
        assert!(!expire_bar(&mut list, t2 + FAILED_IN_BAR));
        assert_eq!(bar(&list), [3]);
        assert!(expire_bar(&mut list, t3 + FAILED_IN_BAR));
        assert_eq!(bar(&list), [] as [u32; 0]);
    }

    #[test]
    fn acting_on_a_row_takes_it_out_at_once() {
        let t0 = Instant::now();
        let mut list = vec![dl(1), dl(2)];
        finish(&mut list[0], DlState::Done, t0);
        finish(&mut list[1], DlState::Error("x".into()), t0);
        list[0].leave_bar();
        assert_eq!(bar(&list), [2]);
        assert_eq!(bar_deadline(&list), Some(t0 + FAILED_IN_BAR));
        // A running download cannot be taken out of the bar.
        let mut running = dl(3);
        running.leave_bar();
        assert!(running.in_bar());
    }

    /// Hiding the bar takes every row out at once, running ones included: the running
    /// download goes on (it stays in the list, running) and the statusbar counts it.
    #[test]
    fn hiding_takes_every_row_out_and_the_statusbar_counts_the_running() {
        let t0 = Instant::now();
        let mut list = vec![dl(1), dl(2), dl(3)];
        finish(&mut list[0], DlState::Done, t0);
        list[1].received = 3;
        assert_eq!(bar(&list), [1, 2, 3]);
        assert_eq!(hidden_indicator(&list), None);
        assert!(hide_bar(&mut list));
        assert_eq!(bar(&list), [] as [u32; 0], "the bar has no row");
        assert_eq!(list.len(), 3, "nothing left the list");
        assert!(list[1..].iter().all(|d| d.state == DlState::Running));
        // Two running, 3 of 20 bytes.
        assert_eq!(hidden_indicator(&list).as_deref(), Some("↓2 15%"));
        // A size not known yet: only the count.
        list[2].total = -1;
        assert_eq!(hidden_indicator(&list).as_deref(), Some("↓2"));
        // Hiding again changes nothing.
        assert!(!hide_bar(&mut list));
        // Progress does not bring a row back; the running ones never leave by time.
        list[1].received = 9;
        assert!(!expire_bar(&mut list, t0 + Duration::from_secs(3600)));
        assert_eq!(bar(&list), [] as [u32; 0]);
    }

    /// What needs the user brings the bar back: a failure (its own row), a cancellation
    /// nobody asked for, a new download (its own row only). A success or the user's own
    /// cancel does not; the statusbar's count drops.
    #[test]
    fn a_failure_or_a_new_download_brings_the_bar_back() {
        let t0 = Instant::now();
        let mut list = vec![dl(1), dl(2), dl(3), dl(4)];
        hide_bar(&mut list);
        assert_eq!(hidden_indicator(&list).as_deref(), Some("↓4 0%"));
        finish(&mut list[0], DlState::Done, t0);
        assert_eq!(bar(&list), [] as [u32; 0], "a success stays out of sight");
        list[1].canceled_by_user = true;
        finish(&mut list[1], DlState::Canceled, t0);
        assert_eq!(bar(&list), [] as [u32; 0], "the user's own cancel too");
        finish(&mut list[2], DlState::Error("NETWORK_FAILED".into()), t0);
        assert_eq!(bar(&list), [3], "a failure shows its row");
        assert_eq!(hidden_indicator(&list).as_deref(), Some("↓1 0%"));
        // ... for the failure's time, then it leaves by itself.
        assert!(expire_bar(&mut list, t0 + FAILED_IN_BAR));
        assert_eq!(bar(&list), [] as [u32; 0]);
        // A new download: its row, not the hidden one's.
        list.push(dl(5));
        assert_eq!(bar(&list), [5]);
        // A cancellation the user did not ask for (its tab closed) needs them too.
        finish(&mut list[3], DlState::Canceled, t0);
        assert_eq!(bar(&list), [4, 5]);
        assert_eq!(hidden_indicator(&list), None);
    }

    /// `download-bar-toggle` on a hidden bar shows the running rows again, and only them.
    #[test]
    fn showing_again_brings_back_the_running_rows() {
        let t0 = Instant::now();
        let mut list = vec![dl(1), dl(2)];
        finish(&mut list[0], DlState::Done, t0);
        hide_bar(&mut list);
        assert_eq!(show_hidden(&mut list), 1);
        assert_eq!(bar(&list), [2], "the done row stays gone");
        assert_eq!(hidden_indicator(&list), None);
        assert_eq!(show_hidden(&mut list), 0, "nothing more to show");
    }

    #[test]
    fn sizes_and_times() {
        assert_eq!(human_size(512), "512B");
        assert_eq!(human_size(2048), "2.0k");
        assert_eq!(human_size(-1), "?");
        assert_eq!(human_time(59), "59s");
        assert_eq!(human_time(61), "1m01s");
        assert_eq!(human_time(3700), "1h01m");
    }

    #[test]
    fn destinations() {
        let dir = Path::new("/dl");
        assert_eq!(resolve_dest("x.bin", dir, "n"), PathBuf::from("/dl/x.bin"));
        assert_eq!(
            resolve_dest("/abs/x.bin", dir, "n"),
            PathBuf::from("/abs/x.bin")
        );
        assert_eq!(resolve_dest("sub/", dir, "n"), PathBuf::from("/dl/sub/n"));
        assert_eq!(resolve_dest("/tmp", dir, "n"), PathBuf::from("/tmp/n"));
    }

    #[test]
    fn hostile_names_stay_inside() {
        let dir = Path::new("/dl");
        for (suggested, want) in [
            ("report.pdf", "report.pdf"),
            ("../../.ssh/authorized_keys", "authorized_keys"),
            ("/etc/passwd", "passwd"),
            ("..\\..\\evil.exe", "evil.exe"),
            ("a\0b.txt", "ab.txt"),
            ("line\nbreak.txt", "linebreak.txt"),
            ("..", "download"),
            (".", "download"),
            ("", "download"),
            ("dir/", "download"),
            (".bashrc", "bashrc"),
            ("  name.txt. ", "name.txt"),
            ("ünïcode – file.zip", "ünïcode – file.zip"),
        ] {
            let name = safe_filename(suggested);
            assert_eq!(name, want, "{suggested:?}");
            let path = resolve_dest(&format!("{}/", dir.display()), dir, &name);
            assert_eq!(path.parent(), Some(dir), "{suggested:?} -> {path:?}");
            assert_eq!(dir.join(&name).parent(), Some(dir), "{suggested:?}");
        }
        let long = format!("{}.tar.gz", "é".repeat(200));
        let name = safe_filename(&long);
        assert!(name.len() <= 255, "{}", name.len());
        assert!(name.ends_with(".gz"));
    }

    #[test]
    fn private_dirs() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("ermine-dl-test-{}", std::process::id()));
        let dir = base.join("a").join("b");
        create_private_dir(&dir).unwrap();
        for d in [&base, &base.join("a"), &dir] {
            let mode = std::fs::metadata(d).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "{}", d.display());
        }
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// The one-day rule: a finished download leaves the list a day after it finished,
    /// even with `downloads.remove_finished = -1`; a running one stays however old; past
    /// `MAX_FINISHED` the oldest finished go.
    #[test]
    fn finished_downloads_leave_after_a_day_and_the_list_is_bounded() {
        let t0 = Instant::now();
        let day = ermine_core::aging::MAX_AGE;
        let mut list = vec![dl(1), dl(2), dl(3)];
        finish(&mut list[0], DlState::Done, t0);
        finish(&mut list[1], DlState::Error("x".into()), t0 + day / 2);
        // list[2] keeps running.
        assert!(!prune_downloads(
            &mut list,
            t0 + day - Duration::from_secs(1)
        ));
        assert!(prune_downloads(&mut list, t0 + day));
        assert_eq!(list.iter().map(|d| d.id).collect::<Vec<_>>(), [2, 3]);
        assert!(prune_downloads(&mut list, t0 + 2 * day));
        assert_eq!(list.iter().map(|d| d.id).collect::<Vec<_>>(), [3]);

        let mut list = vec![dl(0)];
        for id in 1..=1000u32 {
            let mut d = dl(id);
            finish(
                &mut d,
                DlState::Done,
                t0 + Duration::from_secs(u64::from(id)),
            );
            prune_downloads(&mut list, t0);
            list.push(d);
        }
        prune_downloads(&mut list, t0);
        assert_eq!(list.iter().filter(|d| d.finished()).count(), MAX_FINISHED);
        assert_eq!(list[0].id, 0, "the running download stays");
        assert_eq!(
            list[1].id,
            1001 - MAX_FINISHED as u32,
            "the oldest finished went"
        );
        assert_eq!(list.last().unwrap().id, 1000);
    }
}
