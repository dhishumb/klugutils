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
}

/// The completion menu as drawn: categories of rows (text, description, extra).
#[derive(Clone, Debug, Default)]
pub struct CompletionView {
    pub categories: Vec<(String, Vec<[String; 3]>)>,
    pub selected: Option<(usize, usize)>,
    /// Logical pixels the panel takes above the statusbar.
    pub height: f32,
}

/// An active prompt, drawn in the statusbar (choices reuse the completion panel).
#[derive(Clone, Debug, Default)]
pub struct PromptView {
    pub title: String,
    /// Text input is taken from `ChromeState::cmdline`.
    pub input: bool,
    pub password: bool,
    pub yesno: bool,
}

pub struct ChromeState {
    pub prompt: Option<PromptView>,
    /// Shown above the statusbar in command mode when it has rows.
    pub completion: Option<CompletionView>,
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
    pub mode: KeyMode,
    /// Partially entered key chain (and count), shown at the right of the statusbar.
    pub keystring: String,
}

impl Default for ChromeState {
    fn default() -> Self {
        Self {
            prompt: None,
            completion: None,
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
            mode: KeyMode::Normal,
            keystring: String::new(),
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
}

impl Gfx {
    pub fn new(window: Arc<Window>) -> Self {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let surface = instance.create_surface(window.clone()).expect("surface");
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: Some(&surface),
            ..Default::default()
        }))
        .expect("adapter");
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .expect("device");
        let size = window.inner_size();
        let mut config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .expect("surface config");
        config.present_mode = wgpu::PresentMode::AutoVsync;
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
        }
    }

    pub fn resize(&mut self, size: PhysicalSize<u32>) {
        if size.width == 0 || size.height == 0 {
            return;
        }
        self.config.width = size.width;
        self.config.height = size.height;
        self.surface.configure(&self.device, &self.config);
    }

    /// Returns true if egui consumed the event.
    pub fn on_window_event(&mut self, window: &Window, event: &WindowEvent) -> bool {
        let response = self.state.on_window_event(window, event);
        if response.repaint {
            self.event_requested_redraws += 1;
            tracing::trace!("egui-winit repaint for {event:?}");
            window.request_redraw();
        }
        response.consumed
    }

    /// Inject input events that did not come through winit (keys forwarded from the web view).
    pub fn push_events(&mut self, events: Vec<egui::Event>) {
        self.state.egui_input_mut().events.extend(events);
    }

    pub fn render(&mut self, window: &Window, chrome: &mut ChromeState) {
        let mut raw_input = self.state.take_egui_input(window);
        // The chrome is always "focused" from egui's point of view: on X11 the web view owns
        // keyboard focus and forwards command-line keys to us, and egui would otherwise drop
        // the text edit's focus whenever winit reports the window as unfocused.
        raw_input.focused = true;

        let mut full_output = self.ctx.run_ui(raw_input, |ui| draw_chrome(ui, chrome));
        self.state
            .handle_platform_output(window, full_output.platform_output);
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
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.12,
                            g: 0.12,
                            b: 0.13,
                            a: 1.0,
                        }),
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

fn draw_chrome(ui: &mut egui::Ui, chrome: &mut ChromeState) {
    let bg = egui::Color32::from_rgb(30, 30, 33);
    let frame = egui::Frame::NONE
        .fill(bg)
        .inner_margin(egui::Margin::symmetric(6, 3));

    egui::Panel::top("tabbar")
        .exact_size(TABBAR_H)
        .frame(frame)
        .show(ui, |ui| {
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
                    text.push_str(&truncate(title, 32));
                    if tab.loading {
                        text.push_str(" …");
                    }
                    let (fg, bg) = if selected {
                        (
                            egui::Color32::from_rgb(240, 240, 240),
                            egui::Color32::from_rgb(70, 70, 76),
                        )
                    } else {
                        (
                            egui::Color32::from_rgb(170, 170, 170),
                            egui::Color32::TRANSPARENT,
                        )
                    };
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

    egui::Panel::bottom("statusbar")
        .exact_size(STATUSBAR_H)
        .frame(frame)
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                let prompt = chrome
                    .prompt
                    .clone()
                    .filter(|_| matches!(chrome.mode, KeyMode::Prompt | KeyMode::Yesno));
                if let Some(p) = &prompt {
                    ui.colored_label(egui::Color32::from_rgb(255, 200, 120), &p.title);
                    if p.yesno {
                        ui.colored_label(egui::Color32::from_rgb(200, 200, 200), "[y/n]");
                    } else if !p.input {
                        ui.colored_label(egui::Color32::from_rgb(200, 200, 200), "[Enter]");
                    }
                }
                if chrome.mode == KeyMode::Command || prompt.as_ref().is_some_and(|p| p.input) {
                    let edit = egui::TextEdit::singleline(&mut chrome.cmdline)
                        .frame(egui::Frame::NONE)
                        .desired_width(f32::INFINITY)
                        .text_color(egui::Color32::WHITE)
                        .password(prompt.as_ref().is_some_and(|p| p.password))
                        .font(egui::TextStyle::Monospace);
                    let resp = ui.add(edit);
                    if resp.changed() {
                        chrome.cmdline_edited = true;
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
                        KeyMode::Insert => egui::Color32::from_rgb(120, 200, 120),
                        KeyMode::Passthrough => egui::Color32::from_rgb(120, 160, 230),
                        KeyMode::Caret => egui::Color32::from_rgb(230, 160, 120),
                        _ => egui::Color32::from_rgb(200, 200, 120),
                    };
                    if chrome.mode != KeyMode::Normal {
                        ui.colored_label(
                            mode_color,
                            format!("-- {} MODE --", chrome.mode.name().to_uppercase()),
                        );
                        ui.separator();
                    }
                    if let Some(msg) = &chrome.message {
                        ui.colored_label(egui::Color32::from_rgb(255, 180, 80), msg);
                        ui.separator();
                    }
                    ui.monospace(&chrome.url);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.monospace(format!(
                            "[{}/{}]",
                            chrome.current + 1,
                            chrome.tabs.len().max(1)
                        ));
                        ui.separator();
                        ui.monospace(&chrome.keystring);
                    });
                }
            });
        });

    // The completion menu sits above the statusbar (panels nest inward, so a second bottom
    // panel lands on top of the first). The web view is shrunk by the shell to make room.
    if matches!(chrome.mode, KeyMode::Command | KeyMode::Prompt)
        && let Some(view) = chrome.completion.clone()
        && view.height > 0.0
    {
        egui::Panel::bottom("completion")
            .exact_size(view.height)
            .frame(egui::Frame::NONE.fill(egui::Color32::from_rgb(24, 24, 27)))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let width = ui.available_width();
                let cols = [width * 0.42, width * 0.38, width * 0.20];
                let mut shown_rows = 0.0;
                for (ci, (name, rows)) in view.categories.iter().enumerate() {
                    if shown_rows + COMPLETION_ROW_H > view.height {
                        break;
                    }
                    let (rect, _) = ui.allocate_exact_size(
                        egui::vec2(width, COMPLETION_ROW_H),
                        egui::Sense::hover(),
                    );
                    ui.painter()
                        .rect_filled(rect, 0.0, egui::Color32::from_rgb(45, 45, 52));
                    ui.painter().text(
                        rect.left_center() + egui::vec2(6.0, 0.0),
                        egui::Align2::LEFT_CENTER,
                        name,
                        egui::FontId::proportional(12.0),
                        egui::Color32::from_rgb(200, 200, 120),
                    );
                    shown_rows += COMPLETION_ROW_H;
                    for (ri, row) in rows.iter().enumerate() {
                        if shown_rows + COMPLETION_ROW_H > view.height {
                            break;
                        }
                        let selected = view.selected == Some((ci, ri));
                        let (rect, resp) = ui.allocate_exact_size(
                            egui::vec2(width, COMPLETION_ROW_H),
                            egui::Sense::click(),
                        );
                        if selected {
                            ui.painter().rect_filled(
                                rect,
                                0.0,
                                egui::Color32::from_rgb(70, 90, 130),
                            );
                        } else if resp.hovered() {
                            ui.painter().rect_filled(
                                rect,
                                0.0,
                                egui::Color32::from_rgb(36, 36, 42),
                            );
                        }
                        let colors = [
                            egui::Color32::from_rgb(235, 235, 235),
                            egui::Color32::from_rgb(170, 170, 170),
                            egui::Color32::from_rgb(140, 170, 200),
                        ];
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
                        shown_rows += COMPLETION_ROW_H;
                    }
                }
            });
    }
}

pub const COMPLETION_ROW_H: f32 = 18.0;

fn truncate(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}
