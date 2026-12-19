//! The peek (`crate::peek`) drawn the way a frame draws it: the panel's
//! quads (`peek_frame`), the replica's crop through the panes' own row
//! path (`walk_row`, then `RowShaper::shape`) and the card's text
//! (`peek_attrs`), rasterised on the CPU: no GPU, no window.
//!
//! `PLY_PEEK_DUMP=<dir> cargo test -p ply-gui --bins peek_pictures --
//! --nocapture` writes `peek-view.png` (a pane bigger than the peek,
//! cropped to its bottom left), `peek-send.png` (the send field open) and
//! `peek-picker.png`. Without the variable it does nothing.
//!
//! `PLY_PEEK_TIMING=1 cargo test -p ply-gui --release --bins
//! peek_frame_timing -- --nocapture` prints what a busy pane costs a
//! frame shown in its tab and shown in the peek.

use super::*;
use crate::peek::{self, Candidate, Crop, Field, Layout, Picker, View};

const SIZE: f32 = 15.0;
const LINE: f32 = 19.0;

/// A pane of 50 x 200 that printed 120 numbered lines, `L007` at the
/// left edge and `E007` at column 190, and sits at a prompt.
fn big_pane() -> ply_term::Term {
    let mut t = ply_term::Term::new(50, 200);
    for i in 0..120 {
        let line = format!(
            "\x1b[3{}mL{i:03}\x1b[0m {}\x1b[191GE{i:03}\r\n",
            i % 7 + 1,
            "· ".repeat(40)
        );
        t.feed(line.as_bytes());
    }
    t.feed(b"$ claude --resume");
    t
}

fn look(theme: &ThemeColors) -> RowLook<'_> {
    RowLook {
        theme,
        cell_width: 9.0,
        line_height: LINE,
        scale_factor: 1.0,
    }
}

/// A crop row's cells as `walk_row` hands them to the shaper, and the
/// quads it pushed.
fn crop_row(t: &ply_term::Term, c: &Crop, row: u16, theme: &ThemeColors) -> (RowText, Vec<Rect>) {
    let mut rects = Vec::new();
    let at = RowAt {
        row,
        cols: c.cols,
        x: 0.0,
        y: 0.0,
        cut_left: c.left > 0,
    };
    let (_, text) = walk_row(
        &|col| t.abs_cell(c.top + row as u64, c.left + col),
        at,
        look(theme),
        RowMarks::default(),
        true,
        &mut rects,
    );
    (text.expect("shape asked for"), rects)
}

fn crop_texts(t: &ply_term::Term, c: &Crop) -> Vec<String> {
    let theme = ThemeColors::default();
    (0..c.rows)
        .map(|r| crop_row(t, c, r, &theme).0.text)
        .collect()
}

#[test]
fn a_replica_bigger_than_the_peek_is_cropped_to_its_bottom_left_and_panning_moves_it() {
    let t = big_pane();
    let untouched = (t.size(), t.viewport_top_abs(), t.revision(), t.cursor());
    let l = peek::view_layout(120, 40, 50, 200);
    let screen = (l.screen.h, l.screen.w);
    let c = peek::crop(t.abs_rows(), t.size(), screen, 0, 0);
    assert!(c.cropped);
    let rows = crop_texts(&t, &c);
    assert_eq!(rows.len(), l.screen.h as usize);
    // The bottom: the prompt last, the newest output above it.
    let n = rows.len();
    assert!(rows[n - 1].starts_with("$ claude"), "{:?}", rows[n - 1]);
    assert!(rows[n - 2].starts_with("L119"), "{:?}", rows[n - 2]);
    // The left: every row is the screen's width, from column 0, and
    // the right edge's `E…` is cut off.
    assert!(rows.iter().all(|r| r.chars().count() == c.cols as usize));
    assert!(!rows.iter().any(|r| r.contains('E')));
    // The title says so.
    let card = peek::view_card(&View::new(PaneId(9)), None, &c, &l);
    assert!(card.text.lines().next().unwrap().ends_with("cropped"));

    // Panned to the right edge: the `E…` column, not the `L…` one.
    let right = peek::crop(t.abs_rows(), t.size(), screen, 0, u16::MAX);
    assert_eq!(right.left, 200 - l.screen.w);
    let rows = crop_texts(&t, &right);
    assert!(rows[n - 2].contains("E119"), "{:?}", rows[n - 2]);
    assert!(!rows.iter().any(|r| r.contains('L')));
    // Ten lines up: the bottom row is line 110.
    let up = peek::crop(t.abs_rows(), t.size(), screen, 10, 0);
    let rows = crop_texts(&t, &up);
    assert!(rows[n - 1].starts_with("L110"), "{:?}", rows[n - 1]);
    let card = peek::view_card(&View::new(PaneId(9)), None, &up, &l);
    assert!(card.text.lines().next().unwrap().ends_with("↑10 · cropped"));

    // Read, never moved: the pane's size, view, content and cursor.
    assert_eq!(
        (t.size(), t.viewport_top_abs(), t.revision(), t.cursor()),
        untouched
    );
}

#[test]
fn a_wide_character_cut_in_half_at_the_crops_edge_keeps_the_row_in_its_columns() {
    let mut t = ply_term::Term::new(2, 10);
    t.feed("a中bcdefg".as_bytes());
    // Column 2 is 中's right half.
    let c = peek::crop(t.abs_rows(), (2, 10), (2, 6), 1, 2);
    assert_eq!((c.left, c.cols), (2, 6));
    let theme = ThemeColors::default();
    let (row, _) = crop_row(&t, &c, 0, &theme);
    assert_eq!(row.cells.len(), 6, "{:?}", row.text);
    assert!(row.text.starts_with(" bcdef"), "{:?}", row.text);
}

// ---- Pictures.

struct Canvas {
    img: image::RgbImage,
}

impl Canvas {
    fn fill(&mut self, r: &Rect) {
        let a = r.alpha.clamp(0.0, 1.0);
        let (x0, y0) = (r.x.max(0.0) as u32, r.y.max(0.0) as u32);
        let x1 = ((r.x + r.w).max(0.0) as u32).min(self.img.width());
        let y1 = ((r.y + r.h).max(0.0) as u32).min(self.img.height());
        for y in y0..y1 {
            for x in x0..x1 {
                let p = self.img.get_pixel_mut(x, y);
                for i in 0..3 {
                    p.0[i] = (r.color[i] as f32 * a + p.0[i] as f32 * (1.0 - a)).round() as u8;
                }
            }
        }
    }

    /// Draw `buffer` with its top left at `(x, y)`, inside `clip`.
    fn text(
        &mut self,
        fs: &mut FontSystem,
        cache: &mut SwashCache,
        buffer: &Buffer,
        (x, y): (f32, f32),
        clip: [f32; 4],
        color: [u8; 3],
    ) {
        let img = &mut self.img;
        let color = Color::rgb(color[0], color[1], color[2]);
        buffer.draw(fs, cache, color, |gx, gy, w, h, c| {
            let a = c.a() as f32 / 255.0;
            for dy in 0..h as i32 {
                for dx in 0..w as i32 {
                    let (px, py) = (x as i32 + gx + dx, y as i32 + gy + dy);
                    let inside = (px as f32) >= clip[0]
                        && (px as f32) < clip[0] + clip[2]
                        && (py as f32) >= clip[1]
                        && (py as f32) < clip[1] + clip[3];
                    if !inside || px as u32 >= img.width() || py as u32 >= img.height() {
                        continue;
                    }
                    let p = img.get_pixel_mut(px as u32, py as u32);
                    for (i, v) in [c.r(), c.g(), c.b()].into_iter().enumerate() {
                        p.0[i] = (v as f32 * a + p.0[i] as f32 * (1.0 - a)).round() as u8;
                    }
                }
            }
        });
    }
}

/// What a frame needs to draw the peek on the CPU.
struct Painter {
    family: &'static str,
    fs: FontSystem,
    cache: SwashCache,
    cw: f32,
    theme: ThemeColors,
}

impl Painter {
    fn new() -> Self {
        let family = if family_usable("Iosevka") {
            "Iosevka"
        } else {
            "Menlo"
        };
        let fonts = font_db(family);
        prewarm_font_systems(family, italic_style(family));
        let mut fs = fonts.font_system();
        let cw = estimate_cell_width(&mut fs, SIZE, LINE, family);
        Painter {
            family,
            fs,
            cache: SwashCache::new(),
            cw,
            theme: ThemeColors::default(),
        }
    }

    fn px(&self, r: ply_mux::Rect) -> [f32; 4] {
        [
            r.x as f32 * self.cw,
            r.y as f32 * LINE,
            r.w as f32 * self.cw,
            r.h as f32 * LINE,
        ]
    }

    /// A grid of `grid` cells with something underneath (a pane's worth
    /// of dim lines) and the peek over it.
    fn paint(
        &mut self,
        grid: (u16, u16),
        layout: &Layout,
        card: &peek::Card,
        view: Option<(&ply_term::Term, &Crop)>,
    ) -> image::RgbImage {
        let w = (grid.0 as f32 * self.cw).ceil() as u32;
        let h = (grid.1 as f32 * LINE).ceil() as u32;
        let mut cv = Canvas {
            img: image::RgbImage::from_pixel(w, h, image::Rgb(self.theme.bg)),
        };
        // The pane under the peek, so the cut round the panel shows.
        let mut under = Buffer::new(&mut self.fs, Metrics::new(SIZE, LINE));
        under.set_size(&mut self.fs, Some(w as f32), Some(h as f32));
        let lines: Vec<String> = (0..grid.1)
            .map(|i| format!("~/src/ply $ cargo test -p ply-gui   # the pane you are in, line {i}"))
            .collect();
        under.set_text(
            &mut self.fs,
            &lines.join("\n"),
            Attrs::new().family(fam(self.family)),
            Shaping::Advanced,
        );
        under.shape_until_scroll(&mut self.fs, false);
        let panel = self.px(layout.panel);
        let dim = mix(self.theme.fg, self.theme.bg, 0.45);
        // Glyphs go round the panel, as `row_gaps` cuts them.
        for clip in [
            [0.0, 0.0, panel[0], h as f32],
            [panel[0] + panel[2], 0.0, w as f32, h as f32],
            [panel[0], 0.0, panel[2], panel[1]],
            [panel[0], panel[1] + panel[3], panel[2], h as f32],
        ] {
            cv.text(&mut self.fs, &mut self.cache, &under, (0.0, 0.0), clip, dim);
        }
        let screen = view.map(|_| self.px(layout.screen));
        for r in peek_frame(panel, screen, card.select_line, &self.theme, 1.0, LINE) {
            cv.fill(&r);
        }
        if let (Some((term, crop)), Some(s)) = (view, screen) {
            let shaper = RowShaper {
                family: self.family,
                slant: italic_style(self.family),
                default_color: self.theme.fg,
                cell_width: self.cw,
                font_size: SIZE,
                line_height: LINE,
                snap: true,
            };
            for row in 0..crop.rows {
                let mut rects = Vec::new();
                let at = RowAt {
                    row,
                    cols: crop.cols,
                    x: s[0],
                    y: s[1] + row as f32 * LINE,
                    cut_left: crop.left > 0,
                };
                let lk = RowLook {
                    theme: &self.theme,
                    cell_width: self.cw,
                    line_height: LINE,
                    scale_factor: 1.0,
                };
                let (_, text) = walk_row(
                    &|col| term.abs_cell(crop.top + row as u64, crop.left + col),
                    at,
                    lk,
                    RowMarks::default(),
                    true,
                    &mut rects,
                );
                for r in &rects {
                    cv.fill(r);
                }
                let t = text.unwrap();
                let mut buf = Buffer::new(&mut self.fs, Metrics::new(SIZE, LINE));
                buf.set_size(&mut self.fs, Some(s[2] * 4.0), None);
                shaper.shape(&mut self.fs, &mut buf, &t.text, &t.spans, &t.cells);
                let fg = self.theme.fg;
                cv.text(&mut self.fs, &mut self.cache, &buf, (s[0], at.y), s, fg);
            }
        }
        // The card.
        let base = Attrs::new().family(fam(self.family));
        let attrs = peek_attrs(&self.theme, base);
        let mut buf = Buffer::new(&mut self.fs, Metrics::new(SIZE, LINE));
        buf.set_size(
            &mut self.fs,
            Some(panel[2] - self.cw * 2.0 + 1.0),
            Some(panel[3]),
        );
        buf.set_wrap(&mut self.fs, glyphon::cosmic_text::Wrap::None);
        let spans = card
            .spans
            .iter()
            .map(|(r, k)| (&card.text[r.clone()], attrs[(*k as usize).min(7)]));
        set_rich_pinned(&mut buf, &mut self.fs, spans, base);
        buf.shape_until_scroll(&mut self.fs, false);
        let fg = self.theme.palette_fg;
        cv.text(
            &mut self.fs,
            &mut self.cache,
            &buf,
            (panel[0] + self.cw, panel[1]),
            panel,
            fg,
        );
        if let Some((line, byte)) = card.caret {
            let cx = caret_x(&buf, line, byte).unwrap_or(0.0);
            cv.fill(&Rect {
                x: panel[0] + self.cw + cx,
                y: panel[1] + line as f32 * LINE,
                w: 2.0,
                h: LINE,
                color: self.theme.border_active,
                alpha: 1.0,
            });
        }
        cv.img
    }
}

fn claude_pane() -> Candidate {
    Candidate {
        pane: PaneId(7),
        tab: 1,
        tab_name: "claude".into(),
        process: "claude".into(),
        title: "✳ Refactor the parser".into(),
        cwd: "~/src/klugutils".into(),
        mark: Some(ply_protocol::Mark::Attention),
        marked_at: None,
        active_at: None,
    }
}

#[test]
fn peek_pictures() {
    let Some(dir) = std::env::var_os("PLY_PEEK_DUMP") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut p = Painter::new();
    let grid = (150u16, 46u16);
    let term = big_pane();
    let (rows, cols) = term.size();
    let layout = peek::view_layout(grid.0, grid.1, rows, cols);
    let crop = peek::crop(
        term.abs_rows(),
        (rows, cols),
        (layout.screen.h, layout.screen.w),
        0,
        0,
    );
    let who = claude_pane();

    let view = View::new(who.pane);
    let card = peek::view_card(&view, Some(&who), &crop, &layout);
    let img = p.paint(grid, &layout, &card, Some((&term, &crop)));
    img.save(dir.join("peek-view.png")).unwrap();

    let mut sending = View::new(who.pane);
    sending.field = Some(Field {
        text: "yes, and add a test for the empty input".into(),
        cursor: 39,
    });
    let card = peek::view_card(&sending, Some(&who), &crop, &layout);
    let img = p.paint(grid, &layout, &card, Some((&term, &crop)));
    img.save(dir.join("peek-send.png")).unwrap();

    let mut others = vec![
        who.clone(),
        Candidate {
            pane: PaneId(3),
            tab: 2,
            tab_name: "build".into(),
            process: "cargo".into(),
            title: "cargo build --release".into(),
            mark: Some(ply_protocol::Mark::Failed),
            ..who.clone()
        },
        Candidate {
            pane: PaneId(4),
            tab: 3,
            tab_name: "logs".into(),
            process: "tail".into(),
            title: "tail -f plyd.log".into(),
            mark: None,
            ..who.clone()
        },
        Candidate {
            pane: PaneId(5),
            tab: 0,
            tab_name: "tab 1".into(),
            process: "zsh".into(),
            title: String::new(),
            mark: None,
            ..who.clone()
        },
    ];
    let t0 = std::time::Instant::now();
    others[0].marked_at = Some(t0);
    others[1].marked_at = Some(t0 + std::time::Duration::from_secs(1));
    let ordered = peek::order(others, None);
    let picker = Picker {
        query: Field::default(),
        selected: 1,
    };
    let rows = peek::filter(&ordered, "");
    let layout = peek::picker_layout(grid.0, grid.1, rows.len());
    let card = peek::picker_card(&picker, &rows, &layout);
    let img = p.paint(grid, &layout, &card, None);
    img.save(dir.join("peek-picker.png")).unwrap();
    println!("wrote peek-view.png, peek-send.png, peek-picker.png to {dir:?}");
}

// ---- Measurement.

/// A pane every row of which changed since the last frame: what a busy
/// program (a build, a Claude session streaming) costs.
fn busy_pane(rows: u16, cols: u16) -> ply_term::Term {
    let mut t = ply_term::Term::new(rows, cols);
    for i in 0..rows as usize * 3 {
        let line = format!(
            "\x1b[3{}m⏺ Update(src/render.rs) ⎿ {i} lines │ ✔ \x1b[1mdone\x1b[0m → {}",
            i % 7 + 1,
            "fn shape(&self) -> Result<()> { let x = 42; } ".repeat(5)
        );
        let line: String = line.chars().take(cols as usize + 20).collect();
        t.feed(format!("{line}\r\n").as_bytes());
    }
    t
}

/// Walk and shape every row `cell_at` gives, as a frame does when they
/// all changed. Microseconds.
fn frame_us<'c>(
    shaper: &RowShaper,
    fs: &mut FontSystem,
    rows: u16,
    cols: u16,
    cell_at: &dyn Fn(u16, u16) -> Option<&'c ply_term::Cell>,
    theme: &ThemeColors,
) -> u128 {
    let t = std::time::Instant::now();
    for row in 0..rows {
        let mut rects = Vec::new();
        let at = RowAt {
            row,
            cols,
            x: 0.0,
            y: 0.0,
            cut_left: false,
        };
        let (_, text) = walk_row(
            &|col| cell_at(row, col),
            at,
            look(theme),
            RowMarks::default(),
            true,
            &mut rects,
        );
        let text = text.unwrap();
        let mut buf = Buffer::new(fs, Metrics::new(SIZE, LINE));
        buf.set_size(fs, Some(cols as f32 * shaper.cell_width * 4.0), None);
        shaper.shape(fs, &mut buf, &text.text, &text.spans, &text.cells);
    }
    t.elapsed().as_micros()
}

#[test]
fn peek_frame_timing() {
    if std::env::var_os("PLY_PEEK_TIMING").is_none() {
        return;
    }
    let p = Painter::new();
    let mut fs = font_db(p.family).font_system();
    let shaper = RowShaper {
        family: p.family,
        slant: italic_style(p.family),
        default_color: p.theme.fg,
        cell_width: p.cw,
        font_size: SIZE,
        line_height: LINE,
        snap: true,
    };
    // A 60 x 220 window; the busy pane full size in its tab, and the
    // same pane in the peek over another tab's (unchanged, cached) one.
    let (rows, cols) = (60u16, 220u16);
    let term = busy_pane(rows, cols);
    let layout = peek::view_layout(cols, rows, rows, cols);
    let crop = peek::crop(
        term.abs_rows(),
        (rows, cols),
        (layout.screen.h, layout.screen.w),
        0,
        0,
    );
    let normal =
        |fs: &mut FontSystem| frame_us(&shaper, fs, rows, cols, &|r, c| term.cell(r, c), &p.theme);
    let peeked = |fs: &mut FontSystem| {
        frame_us(
            &shaper,
            fs,
            crop.rows,
            crop.cols,
            &|r, c| term.abs_cell(crop.top + r as u64, crop.left + c),
            &p.theme,
        )
    };
    // Warm the font picks, then the best of several runs each.
    normal(&mut fs);
    peeked(&mut fs);
    let best = |f: &dyn Fn(&mut FontSystem) -> u128, fs: &mut FontSystem| {
        (0..7).map(|_| f(fs)).min().unwrap()
    };
    let n = best(&normal, &mut fs);
    let k = best(&peeked, &mut fs);
    println!(
        "PLY_PEEK_TIMING normal_us={n} peek_us={k} rows={rows}x{cols} crop={}x{} frame_us=16667",
        crop.rows, crop.cols
    );
    assert!(
        k <= n + 16_667,
        "the peek costs more than a frame over the pane"
    );
}

/// 200 peeks opened, looked through and closed, as the window's frames
/// and keys go: the model, the crop's rows walked and shaped into row
/// buffers, a line sent, and everything dropped on close. Prints the
/// heap before and after; run alone by the test below, in a process of
/// its own so no other test's allocations count.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "run by two_hundred_peeks_leave_the_heap_where_it_was"]
fn peek_cycles_heap() {
    use crate::peek::{Key, Outcome, Peek};
    let p = Painter::new();
    let mut fs = font_db(p.family).font_system();
    let shaper = RowShaper {
        family: p.family,
        slant: italic_style(p.family),
        default_color: p.theme.fg,
        cell_width: p.cw,
        font_size: SIZE,
        line_height: LINE,
        snap: true,
    };
    let term = busy_pane(50, 200);
    let ordered = peek::order(vec![claude_pane()], None);
    let cycle = |fs: &mut FontSystem| {
        let mut pk = Peek::Pick(Picker::default());
        for k in [Key::Char('c'), Key::Char('l'), Key::Enter] {
            peek::key(&mut pk, k, &ordered, peek::Limits::default());
        }
        let Peek::Show(v) = &pk else { panic!("{pk:?}") };
        let layout = peek::view_layout(150, 46, 50, 200);
        let crop = peek::crop(
            term.abs_rows(),
            term.size(),
            (layout.screen.h, layout.screen.w),
            v.up,
            v.left,
        );
        let card = peek::view_card(v, ordered.first(), &crop, &layout);
        // The renderer's `peek_state`: a buffer per row.
        let mut state: Vec<Buffer> = Vec::new();
        for row in 0..crop.rows {
            let (t, _) = crop_row(&term, &crop, row, &p.theme);
            let mut buf = Buffer::new(fs, Metrics::new(SIZE, LINE));
            buf.set_size(fs, Some(crop.cols as f32 * p.cw * 4.0), None);
            shaper.shape(fs, &mut buf, &t.text, &t.spans, &t.cells);
            state.push(buf);
        }
        let lim = crop.limits;
        for k in [Key::Char('i'), Key::Char('y'), Key::Enter] {
            if let Outcome::Send { bytes, .. } = peek::key(&mut pk, k, &ordered, lim) {
                assert_eq!(bytes, b"y\r");
            }
        }
        assert_eq!(peek::key(&mut pk, Key::Esc, &ordered, lim), Outcome::Close);
        drop((state, card, pk));
    };
    // The first one settles the font picks and the shaper's caches.
    for _ in 0..3 {
        cycle(&mut fs);
    }
    let before = super::memory_tests::heap_in_use();
    for _ in 0..200 {
        cycle(&mut fs);
    }
    let after = super::memory_tests::heap_in_use();
    println!(
        "PLY_PEEK_CYCLES before_kb={} after_kb={} grew_kb={}",
        before / 1024,
        after / 1024,
        after.saturating_sub(before) / 1024
    );
}

#[cfg(target_os = "macos")]
#[test]
fn two_hundred_peeks_leave_the_heap_where_it_was() {
    let out = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "render::peek_tests::peek_cycles_heap",
            "--exact",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .output()
        .expect("run the measurement");
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text
        .lines()
        .find_map(|l| l.find("PLY_PEEK_CYCLES").map(|i| &l[i..]))
        .unwrap_or_else(|| {
            panic!(
                "no measurement: {text}\n{}",
                String::from_utf8_lossy(&out.stderr)
            )
        });
    eprintln!("{line}");
    let grew: f64 = line
        .split_whitespace()
        .find_map(|kv| kv.strip_prefix("grew_kb="))
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(|| panic!("no grew_kb in {line}"));
    // The allocator's own rounding moves by a few pages; a peek that kept
    // its rows (40 shaped buffers, hundreds of KB) per cycle would be
    // tens of MB here.
    assert!(grew < 256.0, "{line}");
}
