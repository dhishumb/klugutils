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
    pub(super) fn finished(&self) -> bool {
        matches!(
            self.state,
            DlState::Done | DlState::Canceled | DlState::Error(_)
        )
    }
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
                self.downloads.push(Download {
                    id,
                    browser: 0,
                    url: url.clone(),
                    name: name.clone(),
                    path: PathBuf::new(),
                    state: DlState::Pending,
                    total: -1,
                    received: 0,
                    speed: 0,
                    percent: -1,
                    finished_at: None,
                    before: None,
                    control: None,
                    cancel_requested: false,
                    open_after: None,
                    chosen_path: None,
                });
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
                            s.downloads[i].path = tmp.clone();
                            s.downloads[i].cancel_requested = true;
                            s.downloads[i].state = DlState::Canceled;
                            cb.cont(Some(&CefString::from(tmp.to_string_lossy().as_ref())), 0);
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
        let idx = match self.downloads.iter().position(|d| d.id == u.id) {
            Some(i) => i,
            None => {
                self.downloads.push(Download {
                    id: u.id,
                    browser: u.browser,
                    url: u.url.clone(),
                    name: safe_filename(&u.name),
                    path: PathBuf::from(&u.path),
                    state: DlState::Pending,
                    total: u.total,
                    received: 0,
                    speed: 0,
                    percent: -1,
                    finished_at: None,
                    before: None,
                    control: None,
                    cancel_requested: false,
                    open_after: None,
                    chosen_path: None,
                });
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
            d.finished_at = Some(Instant::now());
            tracing::info!(id = d.id, state = ?d.state, "download finished: {}", d.path.display());
            if d.state == DlState::Done
                && let Some(cmdline) = d.open_after.take()
            {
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
                    self.pending_dests.insert(d.url.clone(), p);
                }
                self.start_download(&d.url);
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
        let d = &mut self.downloads[i];
        match &d.control {
            Some(cb) => {
                cb.cancel();
                d.state = DlState::Canceled;
                d.finished_at = Some(Instant::now());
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

    /// `downloads.remove_finished`: schedule the next removal (ms; -1 = never).
    fn schedule_download_cleanup(&mut self) {
        let ms = self.core.config.get_int("downloads.remove_finished");
        if ms < 0 {
            return;
        }
        let at = Instant::now() + Duration::from_millis(ms as u64);
        self.downloads_cleanup = Some(self.downloads_cleanup.map_or(at, |t| t.min(at)));
    }

    pub(super) fn downloads_cleanup_deadline(&self) -> Option<Instant> {
        self.downloads_cleanup
    }

    pub(super) fn download_tick(&mut self, now: Instant) {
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
    pub(super) fn refresh_downloads(&mut self) {
        let rows: Vec<ui::DownloadRow> = self
            .downloads
            .iter()
            .enumerate()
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
