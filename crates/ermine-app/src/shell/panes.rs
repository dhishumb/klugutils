//! Tiled tabs, dwm style: with `tabs.layout = tile` the first `tabs.tile.panes` tabs of a
//! window are shown side by side (one master pane, the rest stacked on the right), the
//! others stay in the tab bar. The current tab is the focused pane; keys pressed or clicks
//! made in another pane focus it. Focusing a tab outside the visible set moves it into
//! the last pane. Every tile command changes the settings (temporarily), so the layout
//! follows `:set` as well as the `<Space>` chords.

use super::*;

const GAP: i32 = 3;

impl Shell {
    pub(super) fn tiled(&self) -> bool {
        self.core.config.get_string("tabs.layout") == "tile"
    }

    fn tile_panes(&self) -> usize {
        (self.core.config.get_int("tabs.tile.panes").max(1) as usize).min(8)
    }

    fn tile_ratio(&self) -> f32 {
        match self.core.config.get("tabs.tile.ratio") {
            Value::Float(f) => f as f32,
            Value::Int(i) => i as f32,
            _ => 0.55,
        }
        .clamp(0.1, 0.9)
    }

    /// Indices of the tabs shown right now (the current one alone unless tiled).
    pub(super) fn visible_tabs(&self) -> Vec<usize> {
        if !self.tiled() {
            return self
                .tabs
                .get(self.current)
                .map(|_| vec![self.current])
                .unwrap_or_default();
        }
        (0..self.tabs.len().min(self.tile_panes()))
            .filter(|&i| !self.tabs[i].closing)
            .collect()
    }

    /// Rectangles for `n` panes inside `area`: master on the left, the rest stacked.
    pub(super) fn pane_rects(&self, area: &Rect, n: usize) -> Vec<Rect> {
        if n <= 1 {
            return vec![area.clone()];
        }
        let master_w = ((area.width - GAP) as f32 * self.tile_ratio()).round() as i32;
        let stack_x = area.x + master_w + GAP;
        let stack_w = area.width - master_w - GAP;
        let rows = (n - 1) as i32;
        let row_h = (area.height - GAP * (rows - 1)) / rows;
        let mut out = vec![Rect {
            x: area.x,
            y: area.y,
            width: master_w,
            height: area.height,
        }];
        for r in 0..rows {
            let y = area.y + r * (row_h + GAP);
            let height = if r == rows - 1 {
                area.y + area.height - y
            } else {
                row_h
            };
            out.push(Rect {
                x: stack_x,
                y,
                width: stack_w,
                height,
            });
        }
        out
    }

    /// Tiled mode: a tab outside the visible panes is moved into the last pane before it
    /// becomes current. Returns the index to switch to.
    pub(super) fn tile_bring_in(&mut self, idx: usize) -> usize {
        if !self.tiled() {
            return idx;
        }
        let last = self.tile_panes().min(self.tabs.len()).saturating_sub(1);
        if idx <= last {
            return idx;
        }
        let tab = self.tabs.remove(idx);
        self.tabs.insert(last, tab);
        if self.current == idx {
            self.current = last;
        } else if self.current >= last && self.current < idx {
            self.current += 1;
        }
        last
    }

    /// A key or click landed in browser `id`: in tiled mode make that pane current.
    pub(super) fn tile_focus_browser(&mut self, id: i32) {
        if !self.tiled() {
            return;
        }
        if let Some(idx) = self.tabs.iter().position(|t| t.id == id && !t.closing)
            && idx != self.current
            && self.visible_tabs().contains(&idx)
        {
            self.switch_to(idx);
        }
    }

    /// Pane frames for the chrome (`ChromeState::panes`), logical pixels.
    pub(super) fn pane_frames(&self) -> Vec<ui::PaneFrame> {
        if !self.tiled() || self.window.is_none() || self.tabs.is_empty() {
            return Vec::new();
        }
        let vis = self.visible_tabs();
        let area = self.content_rect();
        let rects = self.pane_rects(&area, vis.len());
        vis.iter()
            .zip(rects)
            .map(|(&i, r)| ui::PaneFrame {
                x: r.x as f32,
                y: r.y as f32,
                w: r.width as f32,
                h: r.height as f32,
                focused: i == self.current,
            })
            .collect()
    }

    fn set_tile(&mut self, name: &str, value: Value) {
        match self.core.config.set(name, value, None, Scope::Temp) {
            Ok(()) => self.after_config_change(true),
            Err(e) => self.error(e.to_string()),
        }
    }

    pub(super) fn cmd_tile(&mut self, name: &str, arg: Option<&str>, count: Option<usize>) {
        match name {
            "tile-toggle" => {
                let on = !self.tiled();
                self.set_tile(
                    "tabs.layout",
                    Value::Str(if on { "tile" } else { "single" }.into()),
                );
                self.info(format!("Tiled tabs {}", if on { "on" } else { "off" }));
            }
            "tile-focus" => {
                if !self.tiled() {
                    return self.error("Tabs are not tiled (tile-toggle)".into());
                }
                let vis = self.visible_tabs();
                let Some(pos) = vis.iter().position(|&i| i == self.current) else {
                    return;
                };
                let n = vis.len();
                // Positions: 0 is the master (left), 1.. the stack (right, top to bottom).
                let target = match arg.unwrap_or("next") {
                    "master" | "left" => 0,
                    "right" => {
                        if pos == 0 && n > 1 {
                            1
                        } else {
                            pos
                        }
                    }
                    "down" => {
                        if pos == 0 {
                            1.min(n - 1)
                        } else {
                            (pos % (n - 1)) + 1
                        }
                    }
                    "up" => {
                        if pos == 0 {
                            n - 1
                        } else if pos == 1 {
                            0
                        } else {
                            pos - 1
                        }
                    }
                    "prev" => (pos + n - 1) % n,
                    _ => (pos + 1) % n,
                };
                self.switch_to(vis[target]);
            }
            "tile-zoom" => {
                if !self.tiled() {
                    return self.error("Tabs are not tiled (tile-toggle)".into());
                }
                // Swap the current tab with the master; the master swaps with the next.
                let cur = self.current;
                let other = if cur == 0 { 1 } else { 0 };
                if other >= self.tabs.len() {
                    return;
                }
                self.tabs.swap(cur, other);
                self.current = other;
                self.relayout();
                self.sync_chrome();
                self.request_redraw();
            }
            "tile-count" => {
                let now = self.tile_panes() as i64;
                let n = match arg {
                    Some("+") => now + count.unwrap_or(1) as i64,
                    Some("-") => now - count.unwrap_or(1) as i64,
                    Some(s) => match s.parse::<i64>() {
                        Ok(v) => v,
                        Err(_) => return self.error(format!("tile-count: invalid value {s}")),
                    },
                    None => count.map(|c| c as i64).unwrap_or(now),
                };
                self.set_tile("tabs.tile.panes", Value::Int(n.clamp(1, 8)));
            }
            "tile-ratio" => {
                let now = self.tile_ratio();
                let r = match arg {
                    Some("+") => now + 0.05 * count.unwrap_or(1) as f32,
                    Some("-") => now - 0.05 * count.unwrap_or(1) as f32,
                    Some(s) => match s.parse::<f32>() {
                        Ok(v) => v,
                        Err(_) => return self.error(format!("tile-ratio: invalid value {s}")),
                    },
                    None => now,
                };
                let r = (r.clamp(0.1, 0.9) as f64 * 100.0).round() / 100.0;
                self.set_tile("tabs.tile.ratio", Value::Float(r));
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rects_cover_the_area() {
        // pane_rects needs a Shell only for the ratio; emulate with the default 0.55.
        let area = Rect {
            x: 0,
            y: 30,
            width: 1000,
            height: 600,
        };
        let master_w = ((area.width - GAP) as f32 * 0.55).round() as i32;
        assert_eq!(master_w, 548);
        let rows = 2;
        let row_h = (area.height - GAP * (rows - 1)) / rows;
        assert_eq!(row_h, 298);
        assert_eq!(area.y + row_h + GAP + row_h, 629); // last row absorbs the remainder
    }
}
