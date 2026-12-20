//! egui chrome rendered with wgpu over the whole window. The CEF child view covers the middle.

use crate::shell::{STATUSBAR_H, TABBAR_H};
use egui_wgpu::{ScreenDescriptor, wgpu};
use ermine_core::modeman::KeyMode;
use std::sync::Arc;
use winit::{dpi::PhysicalSize, event::WindowEvent, window::Window};

/// What the tab bar shows for one tab.
#[derive(Clone, Debug, Default)]
pub struct TabLabel {
    pub title: String,
    pub loading: bool,
    pub pinned: bool,
    pub muted: bool,
    /// The focused pane is discarded (`tabs.discard.after`): the title is dimmed.
    pub discarded: bool,
    /// How many panes the tab has; more than one shows as ` ·N`.
    pub panes: usize,
    /// A private tab: `[private]` before its title.
    pub private: bool,
}

/// The completion menu as drawn: categories of rows (text, description, extra).
#[derive(Clone, Debug, Default)]
pub struct CompletionView {
    pub categories: Vec<(String, Vec<[String; 3]>)>,
    pub selected: Option<(usize, usize)>,
    /// `:keys`: the topic strip drawn as the panel's first row (empty: none).
    pub strip: Vec<(String, ermine_core::help::StripStyle)>,
    /// Logical pixels the panel takes above the statusbar.
    pub height: f32,
}

/// The key hint (qutebrowser's keyhint, laid out as Ply's and Kludge's): one row of the
/// keys that can follow the pending sequence, `ermine_core::keyhint::row`. It takes the
/// completion panel's place above the statusbar.
#[derive(Clone, Debug, Default)]
pub struct KeyHintView {
    /// The row's pieces, left to right, each drawn in its style's colour.
    pub segs: Vec<(String, ermine_core::keyhint::Style)>,
    /// How many pages the level has (the paging key turns them).
    pub pages: usize,
    /// Logical pixels the panel takes above the statusbar.
    pub height: f32,
}

/// Width of one character of the chrome's monospace 12 px font, logical pixels (Hack's
/// advance is 0.6 em; a little over, so a row never runs past the edge).
pub const MONO_CHAR_W: f32 = 7.3;

/// How many monospace cells a row of `width` logical pixels holds, margins taken off.
pub fn text_cells(width: f32) -> usize {
    (((width - 12.0) / MONO_CHAR_W).floor().max(0.0)) as usize
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DownloadKind {
    Running,
    Done,
    Error,
}

/// One row of the downloads bar.
#[derive(Clone, Debug)]
pub struct DownloadRow {
    pub text: String,
    pub kind: DownloadKind,
    /// 0..=1 for the progress background.
    pub progress: f32,
}

/// `colors.downloads.*` as configured (CSS-ish color strings).
#[derive(Clone, Debug, Default)]
pub struct DownloadColors {
    pub bar_bg: String,
    pub start_fg: String,
    pub start_bg: String,
    pub stop_fg: String,
    pub stop_bg: String,
    pub system_fg: String,
    pub system_bg: String,
    pub error_fg: String,
    pub error_bg: String,
}

/// Text and background of one element of the chrome.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pair {
    pub fg: egui::Color32,
    pub bg: egui::Color32,
}

/// A statusbar message's colours (`colors.messages.<level>.*`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MessageColors {
    pub fg: egui::Color32,
    pub bg: egui::Color32,
    pub border: egui::Color32,
}

/// How serious the statusbar message is: picks its `colors.messages.*`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MessageLevel {
    Error,
    Warning,
    #[default]
    Info,
}

/// Every colour the chrome draws, resolved from the config (`ermine_core::themes`) when it
/// changes, so a frame parses nothing.
#[derive(Clone, Debug)]
pub struct Palette {
    /// The statusbar is dark: egui's own strokes (separators, the text cursor) use its
    /// dark visuals, else its light ones.
    pub dark: bool,
    pub tabbar_bg: egui::Color32,
    /// `[odd, even]` (by tab number) for unselected, selected, pinned and pinned selected.
    pub tabs: [[Pair; 2]; 4],
    pub tab_discarded_fg: egui::Color32,
    pub status_normal: Pair,
    pub status_insert: Pair,
    pub status_passthrough: Pair,
    pub status_private: Pair,
    pub status_command: Pair,
    pub status_command_private: Pair,
    pub status_caret: Pair,
    pub status_caret_selection: Pair,
    pub url_loading: egui::Color32,
    pub url_http: egui::Color32,
    pub url_https: egui::Color32,
    pub caret_help_fg: egui::Color32,
    pub prompt: Pair,
    pub prompt_selected: Pair,
    /// `[y/n]` / `[Enter]` after a question.
    pub prompt_hint_fg: egui::Color32,
    /// The completion's three columns.
    pub completion_fg: [egui::Color32; 3],
    /// `[odd, even]` rows; the even colour also fills the panel.
    pub completion_bg: [egui::Color32; 2],
    /// Category headers (the keyhint sheet's title row too), and the label of the modes
    /// without colours of their own (hint, register, ...).
    pub category: Pair,
    /// `[top, bottom]`.
    pub category_border: [egui::Color32; 2],
    pub selected: Pair,
    pub selected_border: [egui::Color32; 2],
    pub completion_hover: egui::Color32,
    /// Error, warning, info.
    pub messages: [MessageColors; 3],
    pub keyhint: Pair,
    pub keyhint_suffix: egui::Color32,
    pub pane_focused: egui::Color32,
    pub pane_unfocused: egui::Color32,
    /// Behind the web view, where it does not cover the window yet; `None`: `CLEAR`.
    pub gap: Option<egui::Color32>,
}

fn color32(c: ermine_core::themes::Rgba) -> egui::Color32 {
    egui::Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3])
}

impl Palette {
    pub fn from_config(cfg: &ermine_core::config::Config) -> Self {
        use ermine_core::themes;
        let c = |key: &str| color32(themes::color(cfg, key));
        let pair = |fg: &str, bg: &str| Pair {
            fg: c(fg),
            bg: c(bg),
        };
        let tabs = |kind: &str| {
            [
                pair(
                    &format!("colors.tabs.{kind}odd.fg"),
                    &format!("colors.tabs.{kind}odd.bg"),
                ),
                pair(
                    &format!("colors.tabs.{kind}even.fg"),
                    &format!("colors.tabs.{kind}even.bg"),
                ),
            ]
        };
        let status = |mode: &str| {
            pair(
                &format!("colors.statusbar.{mode}.fg"),
                &format!("colors.statusbar.{mode}.bg"),
            )
        };
        let message = |level: &str| MessageColors {
            fg: c(&format!("colors.messages.{level}.fg")),
            bg: c(&format!("colors.messages.{level}.bg")),
            border: c(&format!("colors.messages.{level}.border")),
        };
        let fg = themes::colors(cfg, "colors.completion.fg");
        let column = |i: usize| color32(fg[i.min(fg.len() - 1)]);
        let x = &themes::active(cfg).extra;
        let extra = |s: &str| color32(themes::parse_color(s).unwrap_or([128, 128, 128, 255]));
        Self {
            dark: !themes::is_light(themes::color(cfg, "colors.statusbar.normal.bg")),
            tabbar_bg: c("colors.tabs.bar.bg"),
            tabs: [
                tabs(""),
                tabs("selected."),
                tabs("pinned."),
                tabs("pinned.selected."),
            ],
            tab_discarded_fg: extra(x.discarded),
            status_normal: status("normal"),
            status_insert: status("insert"),
            status_passthrough: status("passthrough"),
            status_private: status("private"),
            status_command: status("command"),
            status_command_private: status("command.private"),
            status_caret: status("caret"),
            status_caret_selection: status("caret.selection"),
            url_loading: c("colors.statusbar.url.fg"),
            url_http: c("colors.statusbar.url.success.http.fg"),
            url_https: c("colors.statusbar.url.success.https.fg"),
            caret_help_fg: extra(x.caret_help),
            prompt: pair("colors.prompts.fg", "colors.prompts.bg"),
            prompt_selected: pair("colors.prompts.selected.fg", "colors.prompts.selected.bg"),
            prompt_hint_fg: extra(x.prompt_hint),
            completion_fg: [column(0), column(1), column(2)],
            completion_bg: [
                c("colors.completion.odd.bg"),
                c("colors.completion.even.bg"),
            ],
            category: pair(
                "colors.completion.category.fg",
                "colors.completion.category.bg",
            ),
            category_border: [
                c("colors.completion.category.border.top"),
                c("colors.completion.category.border.bottom"),
            ],
            selected: pair(
                "colors.completion.item.selected.fg",
                "colors.completion.item.selected.bg",
            ),
            selected_border: [
                c("colors.completion.item.selected.border.top"),
                c("colors.completion.item.selected.border.bottom"),
            ],
            completion_hover: extra(x.hover),
            messages: [message("error"), message("warning"), message("info")],
            keyhint: pair("colors.keyhint.fg", "colors.keyhint.bg"),
            keyhint_suffix: c("colors.keyhint.suffix.fg"),
            pane_focused: extra(x.pane_focused),
            pane_unfocused: extra(x.pane_unfocused),
            gap: x.gap.map(extra),
        }
    }

    /// The statusbar's colours in `chrome`'s mode: the mode's own (`command.private` in a
    /// private tab), the prompt's while one asks, else `private` or `normal`.
    fn statusbar(&self, chrome: &ChromeState, prompting: bool) -> Pair {
        match chrome.mode {
            KeyMode::Command if chrome.private => self.status_command_private,
            KeyMode::Command => self.status_command,
            KeyMode::Insert => self.status_insert,
            KeyMode::Passthrough => self.status_passthrough,
            KeyMode::Caret if chrome.caret_selection != CaretSelection::Off => {
                self.status_caret_selection
            }
            KeyMode::Caret => self.status_caret,
            _ if prompting => self.prompt,
            _ if chrome.private => self.status_private,
            _ => self.status_normal,
        }
    }
}

impl Default for Palette {
    /// The `ermine` theme.
    fn default() -> Self {
        Self::from_config(&ermine_core::config::Config::new())
    }
}

/// What `pane-fullscreen` puts back when it ends.
#[derive(Clone, Copy, Debug)]
pub struct PaneFs {
    /// `Tab::id` of the tab it was turned on in.
    pub tab: u64,
    /// That tab's layout before.
    pub layout: ermine_core::panes::Layout,
    /// The window was fullscreen already (`window.fullscreen`, F11): it stays so.
    pub window_fullscreen: bool,
}

/// An active prompt, drawn in the statusbar (choices reuse the completion panel).
#[derive(Clone, Debug, Default)]
pub struct PromptView {
    pub title: String,
    /// Greyed in the empty answer field: what to type.
    pub hint: String,
    /// Text input is taken from `ChromeState::cmdline`.
    pub input: bool,
    pub password: bool,
    pub yesno: bool,
}

/// Readline-style edits of the command line (`rl-*` commands), applied by the chrome where
/// the text cursor lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CmdlineOp {
    BackwardChar,
    ForwardChar,
    BackwardWord,
    ForwardWord,
    BeginningOfLine,
    EndOfLine,
    DeleteChar,
    BackwardDeleteChar,
    KillLine,
    UnixLineDiscard,
    KillWord,
    BackwardKillWord,
    /// Delete back to the previous whitespace (`rl-unix-word-rubout`).
    UnixWordRubout,
    /// Delete back to the previous `/` or whitespace (`rl-filename-rubout`).
    FilenameRubout,
    Yank,
}

/// Apply `op` to `text` with the cursor at char index `cursor`; text killed goes to
/// `kill_ring`. Returns the new cursor. Position 0 holds the `:` prefix and is never
/// crossed or deleted.
pub fn apply_cmdline_op(
    text: &mut String,
    cursor: usize,
    op: CmdlineOp,
    kill_ring: &mut String,
) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let cur = cursor.min(n).max(1.min(n));
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let back_word = |from: usize| {
        let mut i = from;
        while i > 1 && !is_word(chars[i - 1]) {
            i -= 1;
        }
        while i > 1 && is_word(chars[i - 1]) {
            i -= 1;
        }
        i
    };
    let fwd_word = |from: usize| {
        let mut i = from;
        while i < n && !is_word(chars[i]) {
            i += 1;
        }
        while i < n && is_word(chars[i]) {
            i += 1;
        }
        i
    };
    let mut splice = |start: usize, end: usize| {
        let killed: String = chars[start..end].iter().collect();
        if !killed.is_empty() {
            *kill_ring = killed;
        }
        let mut out: String = chars[..start].iter().collect();
        out.extend(chars[end..].iter());
        *text = out;
        start
    };
    match op {
        CmdlineOp::BackwardChar => cur.saturating_sub(1).max(1.min(n)),
        CmdlineOp::ForwardChar => (cur + 1).min(n),
        CmdlineOp::BackwardWord => back_word(cur),
        CmdlineOp::ForwardWord => fwd_word(cur),
        CmdlineOp::BeginningOfLine => 1.min(n),
        CmdlineOp::EndOfLine => n,
        CmdlineOp::DeleteChar => {
            if cur < n {
                splice(cur, cur + 1)
            } else {
                cur
            }
        }
        CmdlineOp::BackwardDeleteChar => {
            if cur > 1 {
                splice(cur - 1, cur)
            } else {
                cur
            }
        }
        CmdlineOp::KillLine => splice(cur, n),
        CmdlineOp::UnixLineDiscard => splice(1.min(n), cur),
        CmdlineOp::KillWord => splice(cur, fwd_word(cur)),
        CmdlineOp::BackwardKillWord => splice(back_word(cur), cur),
        CmdlineOp::UnixWordRubout => {
            let mut i = cur;
            while i > 1 && chars[i - 1].is_whitespace() {
                i -= 1;
            }
            while i > 1 && !chars[i - 1].is_whitespace() {
                i -= 1;
            }
            splice(i, cur)
        }
        CmdlineOp::FilenameRubout => {
            let mut i = cur;
            while i > 1 && (chars[i - 1] == '/' || chars[i - 1].is_whitespace()) {
                i -= 1;
            }
            while i > 1 && chars[i - 1] != '/' && !chars[i - 1].is_whitespace() {
                i -= 1;
            }
            splice(i, cur)
        }
        CmdlineOp::Yank => {
            let ins: Vec<char> = kill_ring.chars().collect();
            let mut out: String = chars[..cur].iter().collect();
            out.extend(ins.iter());
            out.extend(chars[cur..].iter());
            *text = out;
            cur + ins.len()
        }
    }
}

/// A pane's frame (logical pixels) for the focus border.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaneFrame {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub focused: bool,
}

pub struct ChromeState {
    /// The current tab's panes to frame (empty for one pane or monocle).
    pub panes: Vec<PaneFrame>,
    /// `(focused, count)` of the current tab's panes in monocle, shown as `pane 2/3`.
    pub pane_position: Option<(usize, usize)>,
    /// A readline edit to apply to the command line on the next frame.
    pub cmdline_op: Option<CmdlineOp>,
    /// What the last kill put aside (`rl-yank`).
    pub kill_ring: String,
    pub prompt: Option<PromptView>,
    /// Shown above the statusbar in command mode when it has rows.
    pub completion: Option<CompletionView>,
    /// The keyhint sheet, in the completion panel's place (outside command/prompt modes).
    pub keyhint: Option<KeyHintView>,
    /// `pane-fullscreen` is on in this window (shell-owned; per window).
    pub pane_fs: Option<PaneFs>,
    /// The statusbar is drawn: always, except under `pane-fullscreen` while it has
    /// nothing to show (no command line, prompt or message).
    pub statusbar_shown: bool,
    /// Under `pane-fullscreen`: the message last seen and until when the statusbar shows
    /// for it (elsewhere a message stays until it is cleared).
    pub fs_message: Option<String>,
    pub fs_message_until: Option<std::time::Instant>,
    /// `tabs.show` decided the tab bar is visible now.
    pub tabbar_shown: bool,
    /// `tabs.position = bottom`: the tab bar sits above the statusbar.
    pub tabbar_bottom: bool,
    /// `tabs.show = switching`: the tab bar stays up until then after a tab switch
    /// (shell-owned; per window).
    pub tabbar_until: Option<std::time::Instant>,
    /// A redraw put off until the swapchain has a free image (`Gfx::not_before`).
    pub redraw_at: Option<std::time::Instant>,
    /// First row of the completion menu that is drawn (kept across frames).
    pub completion_scroll: usize,
    /// Set by the menu when a row was clicked; the shell applies it after rendering.
    pub clicked_item: Option<(usize, usize)>,
    /// Set by the command line when the user edited its text (not when the shell set it).
    pub cmdline_edited: bool,
    pub tabs: Vec<TabLabel>,
    pub current: usize,
    /// Set by the tab bar when a tab was clicked; the shell switches to it after rendering.
    pub clicked_tab: Option<usize>,
    pub title: String,
    pub url: String,
    pub loading: bool,
    pub cmdline: String,
    pub focus_cmdline: bool,
    pub message: Option<String>,
    pub message_level: MessageLevel,
    pub mode: KeyMode,
    /// Partially entered key chain (and count), shown at the right of the statusbar.
    pub keystring: String,
    /// The current tab is a private tab; shown in the statusbar.
    pub private: bool,
    pub win_id: u32,
    pub downloads: Vec<DownloadRow>,
    /// Logical pixels the downloads bar takes (0 when empty).
    pub downloads_height: f32,
    /// `downloads.position`: above the web view (else above the statusbar).
    pub downloads_top: bool,
    pub download_colors: DownloadColors,
    /// The downloads running with their rows hidden (`download-bar-toggle`), for the
    /// statusbar: `↓1 34%`; None when there are none.
    pub downloads_indicator: Option<String>,
    /// Set by the bar's ✕ when it was clicked; the shell hides the bar after rendering.
    pub downloads_dismissed: bool,
    /// Caret mode's selection (set by the shell from the page script's answers).
    pub caret_selection: CaretSelection,
}

/// Whether caret mode is selecting, as `src/js/caret.js` reports it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CaretSelection {
    #[default]
    Off,
    Chars,
    Lines,
}

impl CaretSelection {
    pub fn from_js(state: &str) -> Self {
        match state {
            "chars" => Self::Chars,
            "lines" => Self::Lines,
            _ => Self::Off,
        }
    }

    /// The mode indicator: qutebrowser's caret mode, with the selection it is making.
    pub fn mode_label(self) -> &'static str {
        match self {
            Self::Off => "-- CARET MODE --",
            Self::Chars => "-- CARET MODE (selection) --",
            Self::Lines => "-- CARET MODE (line selection) --",
        }
    }

    /// The keys that matter in this state (the defaults), next to the mode indicator.
    pub fn help(self) -> &'static str {
        match self {
            Self::Off => {
                "hjkl/arrows/w/b/e move · f jump · / search · v or Shift-arrows select · \
                 V select lines · Esc leave"
            }
            Self::Chars => {
                "hjkl/arrows/w/b/e extend · y copy · o other end · v stop selecting · Esc leave"
            }
            Self::Lines => {
                "j/k/arrows extend · y copy · o other end · V stop selecting · Esc leave"
            }
        }
    }
}

impl Default for ChromeState {
    fn default() -> Self {
        Self {
            prompt: None,
            panes: Vec::new(),
            pane_position: None,
            cmdline_op: None,
            kill_ring: String::new(),
            completion: None,
            keyhint: None,
            pane_fs: None,
            statusbar_shown: true,
            fs_message: None,
            fs_message_until: None,
            tabbar_shown: true,
            tabbar_bottom: false,
            tabbar_until: None,
            redraw_at: None,
            completion_scroll: 0,
            clicked_item: None,
            cmdline_edited: false,
            tabs: Vec::new(),
            current: 0,
            clicked_tab: None,
            title: String::new(),
            url: String::new(),
            loading: false,
            cmdline: String::new(),
            focus_cmdline: false,
            message: None,
            message_level: MessageLevel::Info,
            mode: KeyMode::Normal,
            keystring: String::new(),
            private: false,
            win_id: 1,
            downloads: Vec::new(),
            downloads_height: 0.0,
            downloads_top: true,
            download_colors: DownloadColors::default(),
            downloads_indicator: None,
            downloads_dismissed: false,
            caret_selection: CaretSelection::Off,
        }
    }
}

pub struct Gfx {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    renderer: egui_wgpu::Renderer,
    ctx: egui::Context,
    state: egui_winit::State,
    pub egui_requested_redraws: u32,
    pub event_requested_redraws: u32,
    /// When the last frame was presented, and the display's refresh interval.
    last_present: Option<std::time::Instant>,
    refresh: std::time::Duration,
    /// Whether egui's visuals are set dark (`Palette::dark`), once the first frame set them.
    dark: Option<bool>,
    /// What a frame starts from (`Palette::gap`).
    clear: wgpu::Color,
}

/// The renderer's own clear colour, the `ermine` theme's gap.
const CLEAR: wgpu::Color = wgpu::Color {
    r: 0.12,
    g: 0.12,
    b: 0.13,
    a: 1.0,
};

impl Gfx {
    pub fn new(window: Arc<Window>) -> Self {
        // With the window's display handle the GL backend can present on X11 (EGL's X11
        // platform); without one, wgpu's EGL path falls back to the surfaceless platform,
        // which cannot (Xvfb without a software Vulkan). Vulkan and Metal ignore the handle.
        // The handle-less instance stays as the fallback.
        let try_instance = |desc: wgpu::InstanceDescriptor| {
            let instance = wgpu::Instance::new(desc);
            let surface = instance
                .create_surface(window.clone())
                .map_err(|e| e.to_string())?;
            let adapter =
                pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                    compatible_surface: Some(&surface),
                    ..Default::default()
                }))
                .map_err(|e| e.to_string())?;
            Ok::<_, String>((surface, adapter))
        };
        let (surface, adapter) = try_instance(wgpu::InstanceDescriptor::new_with_display_handle(
            Box::new(window.clone()),
        ))
        .or_else(|e| {
            tracing::warn!("wgpu with the display handle: {e}; trying without");
            try_instance(wgpu::InstanceDescriptor::new_without_display_handle())
        })
        .expect("adapter");
        let info = adapter.get_info();
        tracing::info!("wgpu: {:?} {} ({})", info.backend, info.name, info.driver);
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .expect("device");
        let size = window.inner_size();
        let mut config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .expect("surface config");
        config.present_mode = wgpu::PresentMode::AutoVsync;
        // Two swapchain images instead of wgpu's three: the chrome redraws only on events,
        // so a third buffer buys no smoothness and costs a full-window image (15 MB for
        // 1200x800 points on a Retina display).
        config.desired_maximum_frame_latency = 1;
        surface.configure(&device, &config);

        let ctx = egui::Context::default();
        let state = egui_winit::State::new(
            ctx.clone(),
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            None,
            Some(device.limits().max_texture_dimension_2d as usize),
        );
        let renderer = egui_wgpu::Renderer::new(
            &device,
            config.format,
            egui_wgpu::RendererOptions {
                msaa_samples: 1,
                dithering: false,
                ..Default::default()
            },
        );
        Self {
            surface,
            device,
            queue,
            config,
            renderer,
            ctx,
            state,
            egui_requested_redraws: 0,
            event_requested_redraws: 0,
            last_present: None,
            refresh: refresh_interval(&window),
            dark: None,
            clear: CLEAR,
        }
    }

    /// When a frame can be drawn without waiting, if not now. With two swapchain images
    /// the one to draw into is free only once the last frame is on screen: a frame drawn
    /// within a refresh of the previous one blocked in `get_current_texture` until then,
    /// and the main thread with it (CEF's pump, keys, RPC: a burst of `js.eval` calls was
    /// answered one per 16 ms). The shell draws such a frame at this time instead.
    pub fn not_before(&self) -> Option<std::time::Instant> {
        let at = self.last_present? + self.refresh;
        (at > std::time::Instant::now()).then_some(at)
    }

    pub fn resize(&mut self, size: PhysicalSize<u32>) {
        if size.width == 0 || size.height == 0 {
            return;
        }
        // Fresh images: the resized chrome is drawn at once.
        self.last_present = None;
        self.config.width = size.width;
        self.config.height = size.height;
        self.surface.configure(&self.device, &self.config);
    }

    /// Returns true if egui consumed the event.
    pub fn on_window_event(&mut self, window: &Window, event: &WindowEvent) -> bool {
        let response = self.state.on_window_event(window, event);
        if response.repaint {
            self.event_requested_redraws += 1;
            tracing::trace!("egui-winit repaint for {}", event_kind(event));
            window.request_redraw();
        }
        response.consumed
    }

    /// Inject input events that did not come through winit (keys forwarded from the web view).
    pub fn push_events(&mut self, events: Vec<egui::Event>) {
        self.state.egui_input_mut().events.extend(events);
    }

    /// Lay out the chrome with the input that arrived since the last frame; `paint` shows
    /// the result. The shell may react to what the input changed and `rerun` first.
    pub fn run(
        &mut self,
        window: &Window,
        chrome: &mut ChromeState,
        pal: &Palette,
    ) -> egui::FullOutput {
        // egui's own strokes follow the theme, not the system's appearance (winit reports
        // that, and egui followed it): dark or light visuals by the statusbar's colour.
        if self.dark != Some(pal.dark) {
            self.dark = Some(pal.dark);
            self.ctx.set_theme(if pal.dark {
                egui::Theme::Dark
            } else {
                egui::Theme::Light
            });
        }
        self.clear = pal.gap.map_or(CLEAR, |c| {
            // The clear colour is linear; a non-sRGB surface stores it as given.
            let [r, g, b, a] = if self.config.format.is_srgb() {
                egui::Rgba::from(c).to_array()
            } else {
                c.to_normalized_gamma_f32()
            };
            wgpu::Color {
                r: r as f64,
                g: g as f64,
                b: b as f64,
                a: a as f64,
            }
        });
        let mut raw_input = self.state.take_egui_input(window);
        // The chrome is always "focused" from egui's point of view: on X11 the web view owns
        // keyboard focus and forwards command-line keys to us, and egui would otherwise drop
        // the text edit's focus whenever winit reports the window as unfocused.
        raw_input.focused = true;
        let mut out = self
            .ctx
            .run_ui(raw_input, |ui| draw_chrome(ui, chrome, pal));
        self.state
            .handle_platform_output(window, std::mem::take(&mut out.platform_output));
        out
    }

    /// Lay out again, without new input, for state the shell changed after `run` (the
    /// completion a command-line edit filtered): it shows in this frame instead of the
    /// next one. The earlier pass's texture changes are kept.
    pub fn rerun(
        &mut self,
        window: &Window,
        chrome: &mut ChromeState,
        pal: &Palette,
        earlier: egui::FullOutput,
    ) -> egui::FullOutput {
        let mut textures = earlier.textures_delta;
        let mut out = self.run(window, chrome, pal);
        textures.append(std::mem::take(&mut out.textures_delta));
        out.textures_delta = textures;
        out
    }

    pub fn paint(&mut self, window: &Window, mut full_output: egui::FullOutput) {
        let mut textures_delta = std::mem::take(&mut full_output.textures_delta);

        let pixels_per_point = full_output.pixels_per_point;
        let primitives = self.ctx.tessellate(full_output.shapes, pixels_per_point);
        for (id, deltas) in textures_delta.set.drain() {
            for delta in deltas {
                self.renderer
                    .update_texture(&self.device, &self.queue, id, &delta);
            }
        }
        let screen = ScreenDescriptor {
            size_in_pixels: [self.config.width, self.config.height],
            pixels_per_point,
        };
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("egui"),
            });
        let user_cmds = self.renderer.update_buffers(
            &self.device,
            &self.queue,
            &mut encoder,
            &primitives,
            &screen,
        );

        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f) => f,
            wgpu::CurrentSurfaceTexture::Suboptimal(f) => {
                self.surface.configure(&self.device, &self.config);
                f
            }
            other => {
                if !matches!(
                    other,
                    wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded
                ) {
                    tracing::warn!("surface unavailable: {other:?}; reconfiguring");
                    self.surface.configure(&self.device, &self.config);
                }
                // Skipping this frame; still honour the frees so egui's bookkeeping stays consistent.
                for id in textures_delta.free.drain() {
                    self.renderer.free_texture(&id);
                }
                return;
            }
        };
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        {
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("egui"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(self.clear),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            let mut pass = pass.forget_lifetime();
            self.renderer.render(&mut pass, &primitives, &screen);
        }
        for id in textures_delta.free.drain() {
            self.renderer.free_texture(&id);
        }
        self.queue.submit(
            user_cmds
                .into_iter()
                .chain(std::iter::once(encoder.finish())),
        );
        self.queue.present(frame);
        self.last_present = Some(std::time::Instant::now());

        if let Some(vp) = full_output.viewport_output.get(&egui::ViewportId::ROOT) {
            if vp.repaint_delay.is_zero() {
                self.egui_requested_redraws += 1;
                window.request_redraw();
            } else if !vp.repaint_delay.as_secs_f32().is_infinite() {
                tracing::trace!("egui repaint in {:?}", vp.repaint_delay);
            }
        }
    }
}

/// The refresh interval of the window's display (60 Hz when unknown).
fn refresh_interval(window: &Window) -> std::time::Duration {
    let mhz = window
        .current_monitor()
        .and_then(|m| m.refresh_rate_millihertz())
        .filter(|&mhz| mhz >= 20_000)
        .unwrap_or(60_000);
    std::time::Duration::from_micros(1_000_000_000 / mhz as u64)
}

fn draw_chrome(ui: &mut egui::Ui, chrome: &mut ChromeState, pal: &Palette) {
    // Pane borders show in the gaps between the native web views (which cover the rest).
    if !chrome.panes.is_empty() {
        let painter = ui.ctx().layer_painter(egui::LayerId::background());
        // Neighbours share the gap, so the focused pane is painted last to keep its colour.
        let (focused, others): (Vec<&PaneFrame>, Vec<_>) =
            chrome.panes.iter().partition(|p| p.focused);
        for p in others.into_iter().chain(focused) {
            let rect = egui::Rect::from_min_size(egui::pos2(p.x, p.y), egui::vec2(p.w, p.h));
            let color = if p.focused {
                pal.pane_focused
            } else {
                pal.pane_unfocused
            };
            painter.rect_stroke(
                rect,
                0.0,
                egui::Stroke::new(3.0, color),
                egui::StrokeKind::Outside,
            );
        }
    }
    let frame = |fill| {
        egui::Frame::NONE
            .fill(fill)
            .inner_margin(egui::Margin::symmetric(6, 3))
    };
    let prompt = chrome
        .prompt
        .clone()
        .filter(|_| matches!(chrome.mode, KeyMode::Prompt | KeyMode::Yesno));
    let status = pal.statusbar(chrome, prompt.is_some());
    // What is typed: the command line, a prompt's answer.
    let input_fg = if chrome.private {
        pal.status_command_private.fg
    } else {
        pal.status_command.fg
    };

    if chrome.tabbar_shown && !chrome.tabbar_bottom {
        draw_tabbar(
            ui,
            chrome,
            pal,
            egui::Panel::top("tabbar"),
            frame(pal.tabbar_bg),
        );
    }

    if chrome.downloads_top {
        draw_downloads(ui, chrome);
    }

    if chrome.statusbar_shown {
        egui::Panel::bottom("statusbar")
            .exact_size(STATUSBAR_H)
            .frame(frame(status.bg))
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    if let Some(p) = &prompt {
                        let title_color = pal.prompt.fg;
                        if p.input {
                            // At most 60% of the bar, so a long title (a URL) never squeezes
                            // the answer field out of sight. A question (yes/no, alert) keeps
                            // its whole title: it is all there is to read.
                            let max = ui.available_width() * 0.6;
                            ui.scope(|ui| {
                                ui.set_max_width(max);
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(&p.title).color(title_color),
                                    )
                                    .truncate(),
                                );
                            });
                        } else {
                            ui.colored_label(title_color, &p.title);
                        }
                        if p.yesno {
                            ui.colored_label(pal.prompt_hint_fg, "[y/n]");
                        } else if !p.input {
                            // Keys typed at a prompt without a text field (a choice's digits,
                            // the bookmark picker's label or filter), then what keys do.
                            if !chrome.cmdline.is_empty() {
                                ui.label(
                                    egui::RichText::new(&chrome.cmdline)
                                        .monospace()
                                        .color(input_fg),
                                );
                            }
                            // Not an alert's (yesno mode): its second line is the message's.
                            let hint = if p.hint.is_empty() || chrome.mode != KeyMode::Prompt {
                                "[Enter]"
                            } else {
                                &p.hint
                            };
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(hint).color(pal.prompt_hint_fg),
                                )
                                .truncate(),
                            );
                        }
                    }
                    if chrome.mode == KeyMode::Command || prompt.as_ref().is_some_and(|p| p.input) {
                        let edit = egui::TextEdit::singleline(&mut chrome.cmdline)
                            .frame(egui::Frame::NONE)
                            .desired_width(f32::INFINITY)
                            .text_color(input_fg)
                            .password(prompt.as_ref().is_some_and(|p| p.password))
                            .hint_text(prompt.as_ref().map_or("", |p| p.hint.as_str()))
                            .font(egui::TextStyle::Monospace);
                        let resp = ui.add(edit);
                        if resp.changed() {
                            chrome.cmdline_edited = true;
                        }
                        if let Some(op) = chrome.cmdline_op.take()
                            && let Some(mut st) = egui::TextEdit::load_state(ui.ctx(), resp.id)
                        {
                            let cursor: usize = st
                                .cursor
                                .char_range()
                                .map(|r| r.primary.index.into())
                                .unwrap_or_else(|| chrome.cmdline.chars().count());
                            let mut kill = std::mem::take(&mut chrome.kill_ring);
                            let new = apply_cmdline_op(&mut chrome.cmdline, cursor, op, &mut kill);
                            chrome.kill_ring = kill;
                            st.cursor.set_char_range(Some(egui::text::CCursorRange::one(
                                egui::text::CCursor::new(egui::text::CharIndex(new)),
                            )));
                            st.store(ui.ctx(), resp.id);
                            chrome.cmdline_edited = true;
                            resp.request_focus();
                        }
                        if chrome.focus_cmdline {
                            resp.request_focus();
                            chrome.focus_cmdline = false;
                            // Place the cursor at the end of the pre-filled text.
                            if let Some(mut st) = egui::TextEdit::load_state(ui.ctx(), resp.id) {
                                let end = egui::text::CCursor::new(chrome.cmdline.chars().count());
                                st.cursor
                                    .set_char_range(Some(egui::text::CCursorRange::one(end)));
                                st.store(ui.ctx(), resp.id);
                            }
                        }
                    } else if prompt.is_some() {
                        // Title and hint already drawn.
                    } else {
                        let mode_color = match chrome.mode {
                            KeyMode::Insert | KeyMode::Passthrough | KeyMode::Caret => status.fg,
                            _ => pal.category.fg,
                        };
                        if chrome.private {
                            ui.colored_label(pal.status_private.fg, "[private]");
                            ui.separator();
                        }
                        if chrome.mode == KeyMode::Caret {
                            ui.colored_label(mode_color, chrome.caret_selection.mode_label());
                            ui.label(
                                egui::RichText::new(chrome.caret_selection.help())
                                    .color(pal.caret_help_fg),
                            );
                            ui.separator();
                        } else if chrome.mode != KeyMode::Normal {
                            ui.colored_label(
                                mode_color,
                                format!("-- {} MODE --", chrome.mode.name().to_uppercase()),
                            );
                            ui.separator();
                        }
                        if let Some(msg) = &chrome.message {
                            draw_message(ui, &pal.messages[chrome.message_level as usize], msg);
                            ui.separator();
                        }
                        let url_color = if chrome.loading {
                            pal.url_loading
                        } else if chrome.url.starts_with("https://") {
                            pal.url_https
                        } else {
                            pal.url_http
                        };
                        let text = |s: &str, color| egui::RichText::new(s).monospace().color(color);
                        ui.label(text(&chrome.url, url_color));
                        let fg = pal.status_normal.fg;
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let tabs =
                                format!("[{}/{}]", chrome.current + 1, chrome.tabs.len().max(1));
                            ui.label(text(&tabs, fg));
                            ui.separator();
                            // Downloads running with the bar hidden: never out of sight.
                            if let Some(dl) = &chrome.downloads_indicator {
                                ui.label(text(dl, fg));
                                ui.separator();
                            }
                            if let Some((pane, count)) = chrome.pane_position {
                                ui.label(text(&format!("pane {pane}/{count}"), fg));
                                ui.separator();
                            }
                            ui.label(text(&chrome.keystring, fg));
                        });
                    }
                });
            });
    }

    // A bottom tab bar sits right above the statusbar (panels nest inward).
    if chrome.tabbar_shown && chrome.tabbar_bottom {
        draw_tabbar(
            ui,
            chrome,
            pal,
            egui::Panel::bottom("tabbar"),
            frame(pal.tabbar_bg),
        );
    }

    if !chrome.downloads_top {
        draw_downloads(ui, chrome);
    }

    let completion_shown = matches!(chrome.mode, KeyMode::Command | KeyMode::Prompt)
        && chrome.completion.as_ref().is_some_and(|v| v.height > 0.0);
    if !completion_shown
        && let Some(view) = chrome.keyhint.clone()
        && view.height > 0.0
    {
        draw_keyhint(ui, &view, pal);
    }

    // The completion menu sits above the statusbar (panels nest inward, so a second bottom
    // panel lands on top of the first). The web view is shrunk by the shell to make room.
    // Taken out while drawn (and put back below) rather than cloned: with the history
    // listed it holds thousands of rows, and cloning them cost a millisecond a frame.
    if matches!(chrome.mode, KeyMode::Command | KeyMode::Prompt)
        && let Some(view) = chrome.completion.take()
    {
        if view.height > 0.0 {
            draw_completion(ui, chrome, &view, pal);
        }
        chrome.completion = Some(view);
    }
}

/// The completion menu (`chrome.completion`, passed as `view`).
fn draw_completion(
    ui: &mut egui::Ui,
    chrome: &mut ChromeState,
    view: &CompletionView,
    pal: &Palette,
) {
    // A prompt's choices are drawn with `colors.prompts.selected.*`.
    let selection = if chrome.mode == KeyMode::Prompt {
        (pal.prompt_selected, [pal.prompt_selected.bg; 2])
    } else {
        (pal.selected, pal.selected_border)
    };
    let panel_bg = pal.completion_bg[1];
    egui::Panel::bottom("completion")
        .exact_size(view.height)
        .frame(egui::Frame::NONE.fill(panel_bg))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let width = ui.available_width();
            // Short first and last columns (keys, modes, folder names) give their room to
            // the description, which is what `:keys` and most lists are searched by.
            // In bytes: counting characters of every history row took longer.
            let longest = |col: usize| {
                view.categories
                    .iter()
                    .flat_map(|(_, rows)| rows.iter().map(move |r| r[col].len()))
                    .max()
                    .unwrap_or(0) as f32
            };
            let char_w = 7.3; // monospace 12 px
            let first = ((longest(0) + 2.0) * char_w).clamp(width * 0.12, width * 0.42);
            let last = ((longest(2) + 2.0) * char_w).clamp(width * 0.08, width * 0.20);
            let cols = [first, width - first - last, last];
            // Rows (category headers and items) in one list; scrolled by whole rows so
            // the selected item stays visible, and by the mouse wheel.
            let mut flat: Vec<(usize, Option<usize>)> = Vec::new();
            for (ci, (_, rows)) in view.categories.iter().enumerate() {
                flat.push((ci, None));
                for ri in 0..rows.len() {
                    flat.push((ci, Some(ri)));
                }
            }
            let mut visible = (view.height / COMPLETION_ROW_H).floor().max(1.0) as usize;
            if !view.strip.is_empty() {
                let (rect, _) = ui
                    .allocate_exact_size(egui::vec2(width, COMPLETION_ROW_H), egui::Sense::hover());
                ui.painter().rect_filled(rect, 0.0, pal.category.bg);
                let mut segs: Vec<(String, egui::Color32)> = Vec::new();
                for (text, style) in &view.strip {
                    let color = match style {
                        ermine_core::help::StripStyle::Selected => selection.0.fg,
                        ermine_core::help::StripStyle::Topic => pal.category.fg,
                        ermine_core::help::StripStyle::Empty
                        | ermine_core::help::StripStyle::Dim => pal.completion_fg[2],
                    };
                    segs.push((text.clone(), color));
                }
                let selected_bg = view
                    .strip
                    .iter()
                    .position(|(_, s)| *s == ermine_core::help::StripStyle::Selected);
                draw_segments(ui, rect, &segs, selected_bg.map(|i| (i, selection.0.bg)));
                visible = visible.saturating_sub(1).max(1);
            }
            let max_start = flat.len().saturating_sub(visible);
            let mut start = chrome.completion_scroll.min(max_start);
            if let Some(sel) = view.selected
                && let Some(idx) = flat.iter().position(|r| *r == (sel.0, Some(sel.1)))
            {
                if idx < start {
                    start = idx.saturating_sub(1); // keep the header above in view
                } else if idx >= start + visible {
                    start = idx + 1 - visible;
                }
            }
            let wheel = ui.input(|i| i.smooth_scroll_delta.y);
            if wheel != 0.0 && ui.rect_contains_pointer(ui.max_rect()) {
                let rows = (-wheel / COMPLETION_ROW_H).round() as i64;
                start = (start as i64 + rows).clamp(0, max_start as i64) as usize;
            }
            chrome.completion_scroll = start;
            for &(ci, ri) in flat.iter().skip(start).take(visible) {
                let (name, rows) = &view.categories[ci];
                let Some(ri) = ri else {
                    let (rect, _) = ui.allocate_exact_size(
                        egui::vec2(width, COMPLETION_ROW_H),
                        egui::Sense::hover(),
                    );
                    ui.painter().rect_filled(rect, 0.0, pal.category.bg);
                    edges(ui.painter(), rect, pal.category.bg, pal.category_border);
                    ui.painter().text(
                        rect.left_center() + egui::vec2(6.0, 0.0),
                        egui::Align2::LEFT_CENTER,
                        name,
                        egui::FontId::proportional(12.0),
                        pal.category.fg,
                    );
                    continue;
                };
                let row = &rows[ri];
                let selected = view.selected == Some((ci, ri));
                let (rect, resp) = ui
                    .allocate_exact_size(egui::vec2(width, COMPLETION_ROW_H), egui::Sense::click());
                let row_bg = pal.completion_bg[ri % 2];
                if selected {
                    ui.painter().rect_filled(rect, 0.0, selection.0.bg);
                    edges(ui.painter(), rect, selection.0.bg, selection.1);
                } else if resp.hovered() {
                    ui.painter().rect_filled(rect, 0.0, pal.completion_hover);
                } else if row_bg != panel_bg {
                    ui.painter().rect_filled(rect, 0.0, row_bg);
                }
                let mut colors = pal.completion_fg;
                if selected {
                    colors[0] = selection.0.fg;
                }
                let mut x = rect.left() + 6.0;
                for (col, text) in row.iter().enumerate() {
                    let clip = egui::Rect::from_min_max(
                        egui::pos2(x, rect.top()),
                        egui::pos2(x + cols[col] - 8.0, rect.bottom()),
                    );
                    ui.painter().with_clip_rect(clip).text(
                        egui::pos2(x, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        text,
                        egui::FontId::monospace(12.0),
                        colors[col],
                    );
                    x += cols[col];
                }
                if resp.clicked() {
                    chrome.clicked_item = Some((ci, ri));
                }
            }
        });
}

pub const COMPLETION_ROW_H: f32 = 18.0;

/// A row's top and bottom border lines, unless they are its own fill colour.
fn edges(
    painter: &egui::Painter,
    rect: egui::Rect,
    fill: egui::Color32,
    [top, bottom]: [egui::Color32; 2],
) {
    for (y, color) in [(rect.top() + 0.5, top), (rect.bottom() - 0.5, bottom)] {
        if color != fill {
            painter.hline(rect.x_range(), y, egui::Stroke::new(1.0, color));
        }
    }
}

/// The statusbar message in its level's colours; a background or border only when the
/// theme or the user gave it one.
fn draw_message(ui: &mut egui::Ui, c: &MessageColors, msg: &str) {
    if c.bg.a() == 0 && c.border.a() == 0 {
        ui.colored_label(c.fg, msg);
        return;
    }
    egui::Frame::NONE
        .fill(c.bg)
        .stroke(egui::Stroke::new(1.0, c.border))
        .corner_radius(3.0)
        .inner_margin(egui::Margin::symmetric(4, 0))
        .show(ui, |ui| ui.colored_label(c.fg, msg));
}

/// The tab bar, in `panel` (top or bottom, per `tabs.position`).
fn draw_tabbar(
    ui: &mut egui::Ui,
    chrome: &mut ChromeState,
    pal: &Palette,
    panel: egui::Panel,
    frame: egui::Frame,
) {
    panel.exact_size(TABBAR_H).frame(frame).show(ui, |ui| {
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (i, tab) in chrome.tabs.iter().enumerate() {
                let selected = i == chrome.current;
                let title = if tab.title.is_empty() {
                    if tab.loading {
                        "Loading…"
                    } else {
                        "(untitled)"
                    }
                } else {
                    &tab.title
                };
                let mut text = format!("{}: ", i + 1);
                if tab.pinned {
                    text.push_str("[P] ");
                }
                if tab.muted {
                    text.push_str("[M] ");
                }
                if tab.private {
                    text.push_str("[private] ");
                }
                text.push_str(&truncate(title, 32));
                if tab.panes > 1 {
                    text.push_str(&format!(" ·{}", tab.panes));
                }
                if tab.loading {
                    text.push_str(" …");
                }
                // qutebrowser's odd and even count from tab 1.
                let kind = selected as usize + 2 * tab.pinned as usize;
                let Pair { mut fg, bg } = pal.tabs[kind][i % 2];
                if tab.discarded && !selected {
                    fg = pal.tab_discarded_fg;
                }
                let resp = egui::Frame::NONE
                    .fill(bg)
                    .inner_margin(egui::Margin::symmetric(6, 1))
                    .corner_radius(3.0)
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(egui::RichText::new(text).color(fg))
                                .selectable(false)
                                .sense(egui::Sense::click()),
                        )
                    })
                    .inner;
                if resp.clicked() {
                    chrome.clicked_tab = Some(i);
                }
            }
        });
    });
}

/// Coloured pieces of one monospace row, left to right from the row's left margin;
/// `highlight` fills the piece at that index with a background.
fn draw_segments(
    ui: &egui::Ui,
    rect: egui::Rect,
    segs: &[(String, egui::Color32)],
    highlight: Option<(usize, egui::Color32)>,
) {
    let painter = ui.painter().with_clip_rect(rect);
    let font = egui::FontId::monospace(12.0);
    let mut x = rect.left() + 6.0;
    for (i, (text, color)) in segs.iter().enumerate() {
        let galley = painter.layout_no_wrap(text.clone(), font.clone(), *color);
        let w = galley.size().x;
        if let Some((at, bg)) = highlight
            && at == i
        {
            let r = egui::Rect::from_min_max(
                egui::pos2(x - 3.0, rect.top() + 1.0),
                egui::pos2(x + w + 3.0, rect.bottom() - 1.0),
            );
            painter.rect_filled(r, 2.0, bg);
        }
        let y = rect.center().y - galley.size().y / 2.0;
        painter.galley(egui::pos2(x, y), galley, *color);
        x += w;
    }
}

/// The key hint: one row (`ermine_core::keyhint::row`), the title and the keys in the
/// keyhint's accent, the words in its foreground, the page marker and tail dimmed.
fn draw_keyhint(ui: &mut egui::Ui, view: &KeyHintView, pal: &Palette) {
    use ermine_core::keyhint::Style;
    egui::Panel::bottom("completion")
        .exact_size(view.height)
        .frame(
            egui::Frame::NONE
                .fill(pal.keyhint.bg)
                .inner_margin(egui::Margin::symmetric(0, 2)),
        )
        .show(ui, |ui| {
            let area = ui.max_rect();
            let rect =
                egui::Rect::from_min_size(area.min, egui::vec2(area.width(), COMPLETION_ROW_H));
            let segs: Vec<(String, egui::Color32)> = view
                .segs
                .iter()
                .map(|(text, style)| {
                    let color = match style {
                        Style::Title => pal.category.fg,
                        Style::Key | Style::Group => pal.keyhint_suffix,
                        Style::Word => pal.keyhint.fg,
                        Style::Dim => pal.keyhint.fg.gamma_multiply(0.6),
                    };
                    (text.clone(), color)
                })
                .collect();
            draw_segments(ui, rect, &segs, None);
        });
}

fn truncate(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}

/// The downloads bar: one row per download, progress as the row background, and a ✕ at
/// the end of the first row that hides the bar (`download-bar-toggle`).
fn draw_downloads(ui: &mut egui::Ui, chrome: &mut ChromeState) {
    if chrome.downloads.is_empty() || chrome.downloads_height <= 0.0 {
        return;
    }
    let mut dismissed = false;
    let c = &chrome.download_colors;
    let bar_bg = parse_color(&c.bar_bg, egui::Color32::BLACK);
    let panel = if chrome.downloads_top {
        egui::Panel::top("downloads")
    } else {
        egui::Panel::bottom("downloads")
    };
    panel
        .exact_size(chrome.downloads_height)
        .frame(
            egui::Frame::NONE
                .fill(bar_bg)
                .inner_margin(egui::Margin::symmetric(4, 2)),
        )
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for (i, row) in chrome.downloads.iter().enumerate() {
                let (fg, bg) = match row.kind {
                    DownloadKind::Running => (
                        lerp_color(
                            parse_color(&c.start_fg, egui::Color32::WHITE),
                            parse_color(&c.stop_fg, egui::Color32::WHITE),
                            row.progress,
                        ),
                        lerp_color(
                            parse_color(&c.start_bg, egui::Color32::from_rgb(0, 0, 170)),
                            parse_color(&c.stop_bg, egui::Color32::from_rgb(0, 170, 0)),
                            row.progress,
                        ),
                    ),
                    DownloadKind::Done => (
                        parse_color(&c.system_fg, egui::Color32::WHITE),
                        parse_color(&c.system_bg, egui::Color32::from_rgb(0, 170, 0)),
                    ),
                    DownloadKind::Error => (
                        parse_color(&c.error_fg, egui::Color32::WHITE),
                        parse_color(&c.error_bg, egui::Color32::from_rgb(170, 0, 0)),
                    ),
                };
                let (rect, _) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), crate::shell::DOWNLOAD_ROW_H),
                    egui::Sense::hover(),
                );
                let painter = ui.painter();
                painter.rect_filled(rect, 0.0, bar_bg);
                let mut fill = rect;
                if row.kind == DownloadKind::Running {
                    fill.set_width(rect.width() * row.progress.clamp(0.0, 1.0));
                }
                painter.rect_filled(fill, 0.0, bg);
                painter.text(
                    rect.left_center() + egui::vec2(4.0, 0.0),
                    egui::Align2::LEFT_CENTER,
                    &row.text,
                    egui::TextStyle::Monospace.resolve(ui.style()),
                    fg,
                );
                if i == 0 && draw_bar_close(ui, rect, bar_bg, fg) {
                    dismissed = true;
                }
            }
        });
    if dismissed {
        chrome.downloads_dismissed = true;
    }
}

/// The ✕ at the right end of the downloads bar's first row `row`: two strokes on the
/// bar's background (no glyph, so no font needs it), brighter under the pointer. Whether
/// it was clicked.
fn draw_bar_close(ui: &egui::Ui, row: egui::Rect, bg: egui::Color32, fg: egui::Color32) -> bool {
    let side = row.height();
    let rect = egui::Rect::from_min_size(
        egui::pos2(row.right() - side, row.top()),
        egui::vec2(side, side),
    );
    let resp = ui
        .interact(
            rect,
            ui.scope_id().with("downloads-close"),
            egui::Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let painter = ui.painter();
    painter.rect_filled(rect, 0.0, bg);
    let color = if resp.hovered() {
        fg
    } else {
        fg.gamma_multiply(0.6)
    };
    let c = rect.center();
    let r = side * 0.22;
    let stroke = egui::Stroke::new(1.5, color);
    painter.line_segment([c + egui::vec2(-r, -r), c + egui::vec2(r, r)], stroke);
    painter.line_segment([c + egui::vec2(-r, r), c + egui::vec2(r, -r)], stroke);
    resp.clicked()
}

fn lerp_color(a: egui::Color32, b: egui::Color32, t: f32) -> egui::Color32 {
    let t = t.clamp(0.0, 1.0);
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    egui::Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

/// A qutebrowser colour string (`ermine_core::themes::parse_color`: `#rgb`, `#rrggbb`,
/// `rgb(...)`, SVG names, a gradient's first stop), opaque; `fallback` otherwise.
pub fn parse_color(s: &str, fallback: egui::Color32) -> egui::Color32 {
    match ermine_core::themes::parse_color(s) {
        Some([r, g, b, _]) => egui::Color32::from_rgb(r, g, b),
        None => fallback,
    }
}

/// A window event for a trace line: keys, IME text and dropped files by kind only (the
/// command line and the prompts, a password prompt among them, are typed here).
fn event_kind(event: &WindowEvent) -> String {
    match event {
        WindowEvent::KeyboardInput { .. } => "KeyboardInput".into(),
        WindowEvent::Ime(_) => "Ime".into(),
        WindowEvent::DroppedFile(_) | WindowEvent::HoveredFile(_) => "file".into(),
        other => format!("{other:?}"),
    }
}

#[cfg(test)]
mod cmdline_tests {
    use super::*;

    fn run(text: &str, cursor: usize, op: CmdlineOp) -> (String, usize, String) {
        let mut t = text.to_string();
        let mut k = String::new();
        let c = apply_cmdline_op(&mut t, cursor, op, &mut k);
        (t, c, k)
    }

    #[test]
    fn readline_ops() {
        assert_eq!(run(":open foo bar", 13, CmdlineOp::BackwardWord).1, 10);
        assert_eq!(run(":open foo bar", 1, CmdlineOp::ForwardWord).1, 5);
        assert_eq!(run(":open foo bar", 5, CmdlineOp::BackwardChar).1, 4);
        assert_eq!(run(":open", 1, CmdlineOp::BackwardChar).1, 1);
        assert_eq!(run(":open foo", 9, CmdlineOp::BeginningOfLine).1, 1);
        assert_eq!(run(":open foo", 1, CmdlineOp::EndOfLine).1, 9);
        assert_eq!(
            run(":open foo bar", 13, CmdlineOp::BackwardKillWord),
            (":open foo ".into(), 10, "bar".into())
        );
        assert_eq!(
            run(":open foo bar", 5, CmdlineOp::KillLine),
            (":open".into(), 5, " foo bar".into())
        );
        assert_eq!(
            run(":open foo bar", 9, CmdlineOp::UnixLineDiscard),
            (": bar".into(), 1, "open foo".into())
        );
        assert_eq!(
            run(":open a/b/c", 11, CmdlineOp::FilenameRubout).0,
            ":open a/b/"
        );
        assert_eq!(
            run(":open a/b/c", 11, CmdlineOp::UnixWordRubout).0,
            ":open "
        );
        assert_eq!(run(":ab", 2, CmdlineOp::DeleteChar).0, ":a");
        assert_eq!(run(":ab", 1, CmdlineOp::BackwardDeleteChar).0, ":ab");
        assert_eq!(run(":ab", 2, CmdlineOp::BackwardDeleteChar).0, ":b");
        let mut t = ":x".to_string();
        let mut k = "yank".to_string();
        assert_eq!(apply_cmdline_op(&mut t, 2, CmdlineOp::Yank, &mut k), 6);
        assert_eq!(t, ":xyank");
    }
}
