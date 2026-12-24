//! Pane marks (✓ done, ✗ failed, • wants you) where a window shows them:
//! the tab strip, the sidebar's rows, and the corner badge. Composition
//! is checked as text; `PLY_MARKS_DUMP=<dir> cargo test -p ply-gui --bins
//! marks_tests::pictures` also draws each to a PNG, through cosmic-text
//! on the CPU with the renderer's own composed text, spans, colours and
//! pills (the GPU path is not used: no window, no surface).

use super::*;
use ply_protocol::Mark;

fn strip_tabs() -> Vec<TabLabel> {
    [
        ("1", None),
        ("build", Some(Mark::Failed)),
        ("3", Some(Mark::Done)),
        ("claude", Some(Mark::Attention)),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (n, mark))| TabLabel {
        name: n.to_string(),
        active: i == 0,
        mark,
    })
    .collect()
}

fn window<'a>(tabs: &'a [TabLabel], marks: &'a [(String, Mark)]) -> WindowRender<'a> {
    WindowRender {
        session: Some("work"),
        tabs,
        sync: false,
        master: false,
        masters: 1,
        zoomed: false,
        diff_staged: None,
        key_mode: None,
        stack_bars: &[],
        notice: None,
        tab_popup: false,
        sticky_mode: false,
        sidebar: None,
        marks,
        toasts: &[],
    }
}

#[test]
fn a_marked_tab_carries_its_mark_inside_its_pill() {
    let tabs = strip_tabs();
    let st = compose_strip(&window(&tabs, &[]), "");
    assert_eq!(st.text, " work    Tab 1   build ✗   Tab 3 ✓   claude • ");
    // The pill of "build ✗" covers the mark, in columns (✗ is 3 bytes).
    let (build, _, _) = &st.tabs[1];
    assert_eq!(&st.text[build.clone()], "build ✗");
    assert_eq!(st.cols(build), (17, 7));
    // Tabs after a mark are placed by column, not byte.
    let (claude, _, _) = &st.tabs[3];
    assert_eq!(st.cols(claude), (37, 8));
    let chrome = Chrome {
        width: 1000.0,
        height: 700.0,
        padding: 8.0,
        padding_y: 8.0,
        cell: (10.0, 20.0),
        lights: 0.0,
        tab_bar: TabBar::Top,
        banner: 0.0,
    };
    let bounds = strip_tab_bounds(&st, &chrome, 8.0, 2.0);
    assert_eq!(bounds[3].1[0], 8.0 + 37.0 * 10.0 - TAB_PAD as f32 * 10.0);
    // Each mark is its own span, coloured by kind.
    let kind_of = |s: &str| {
        st.spans
            .iter()
            .find(|(r, _)| &st.text[r.clone()] == s)
            .map(|(_, k)| *k)
    };
    assert_eq!(
        (kind_of("✓"), kind_of("✗"), kind_of("•")),
        (Some(5), Some(6), Some(7))
    );
    // Spans cover every byte (glyphon drops what none covers).
    let covered: usize = st.spans.iter().map(|(r, _)| r.len()).sum();
    assert_eq!(covered, st.text.len());
}

fn marked_sidebar() -> (Vec<SidebarItem<'static>>, Vec<FootLine>) {
    fn leak(v: Vec<(String, Mark)>) -> &'static [(String, Mark)] {
        Box::leak(v.into_boxed_slice())
    }
    let one = |m: Mark| leak(vec![(crate::marks::symbol(m).to_string(), m)]);
    let item = |tab, name, current, process, running, marks| SidebarItem {
        tab,
        name,
        current,
        process,
        running,
        edit: None,
        marks,
        remote: false,
    };
    let items = vec![
        item(
            None,
            "work",
            true,
            "",
            true,
            leak(vec![("•".into(), Mark::Attention)]),
        ),
        item(Some(0), "", true, "zsh", true, &[][..]),
        item(
            Some(1),
            "claude",
            false,
            "claude",
            true,
            one(Mark::Attention),
        ),
        item(
            None,
            "builds",
            false,
            "",
            true,
            leak(vec![("✗".into(), Mark::Failed), ("2✓".into(), Mark::Done)]),
        ),
        item(Some(0), "release", false, "cargo", true, one(Mark::Failed)),
        item(Some(1), "", false, "zsh", true, one(Mark::Done)),
        item(Some(2), "docs", false, "zsh", true, one(Mark::Done)),
        item(None, "old", false, "", false, &[][..]),
    ];
    let foot = vec![FootLine::Text("work".into())];
    (items, foot)
}

#[test]
fn sidebar_rows_show_a_tabs_mark_and_a_sessions_count() {
    let (items, foot) = marked_sidebar();
    let sb = SidebarOverlay {
        title: "⌘T  tabs",
        query: None,
        items: &items,
        selected: 1,
        foot: &foot,
    };
    let (cols, _) = sidebar_want(&sb);
    let st = compose_sidebar(&sb, cols, 14);
    let lines: Vec<&str> = st.text.lines().collect();
    assert_eq!(lines[2], "work •");
    assert!(
        lines[4].starts_with("   2 claude •") && lines[4].ends_with("claude"),
        "{:?}",
        lines[4]
    );
    assert_eq!(lines[5].trim_end(), "builds ✗ 2✓");
    assert!(lines[6].starts_with("   1 release ✗"), "{:?}", lines[6]);
    assert!(lines[7].starts_with("   2 ✓"), "{:?}", lines[7]);
    // Rows are as wide as the panel: the program still right-aligned.
    for l in &lines[3..9] {
        assert!(l.chars().count() <= cols, "{l:?}");
    }
    assert_eq!(lines[6].chars().count(), cols);
    // A narrow panel cuts the name, never the mark.
    let narrow = compose_sidebar(&sb, 12, 14);
    let l: Vec<&str> = narrow.text.lines().collect();
    assert!(l[6].contains('✗') && l[6].contains('…'), "{:?}", l[6]);
}

#[test]
fn the_badge_counts_marks_whatever_the_bar() {
    let tabs = strip_tabs();
    let marks = vec![
        ("✗".to_string(), Mark::Failed),
        ("•".to_string(), Mark::Attention),
        ("2✓".to_string(), Mark::Done),
    ];
    let w = window(&tabs, &marks);
    for bar in [TabBar::Top, TabBar::Bottom, TabBar::Hidden, TabBar::Sidebar] {
        let (text, chips, m) = compose_badge(&w, bar).expect("marks show");
        assert_eq!(text, "✗ • 2✓");
        assert_eq!(chips, vec![(0..text.len(), false)]);
        assert_eq!(m.len(), 3);
        assert_eq!(&text[m[2].0.clone()], "2✓");
    }
    // With a sticky mode and the bar hidden, the marks come after it.
    let mut w = window(&tabs, &marks);
    w.key_mode = Some("resize");
    w.sticky_mode = true;
    let (text, _, _) = compose_badge(&w, TabBar::Hidden).unwrap();
    assert_eq!(text, "RESIZE   ✗ • 2✓");
    // No marks, no mode: nothing.
    assert!(compose_badge(&window(&tabs, &[]), TabBar::Top).is_none());
}

/// Text plus pills drawn on the CPU, for looking at.
struct Pic {
    img: image::RgbImage,
}

impl Pic {
    fn new(w: u32, h: u32, bg: [u8; 3]) -> Self {
        Self {
            img: image::RgbImage::from_pixel(w, h, image::Rgb(bg)),
        }
    }

    fn rects(&mut self, rects: &[Rect]) {
        for r in rects {
            for y in r.y.max(0.0) as u32..((r.y + r.h) as u32).min(self.img.height()) {
                for x in r.x.max(0.0) as u32..((r.x + r.w) as u32).min(self.img.width()) {
                    self.img.put_pixel(x, y, image::Rgb(r.color));
                }
            }
        }
    }

    /// `spans` of `text` in `attrs[kind]`, top left at (x, y).
    fn text(
        &mut self,
        fs: &mut FontSystem,
        cache: &mut SwashCache,
        metrics: Metrics,
        (x, y): (f32, f32),
        text: &str,
        spans: &[(std::ops::Range<usize>, Attrs)],
    ) {
        let mut buf = Buffer::new(fs, metrics);
        buf.set_size(
            fs,
            Some(self.img.width() as f32),
            Some(self.img.height() as f32),
        );
        buf.set_wrap(fs, glyphon::cosmic_text::Wrap::None);
        buf.set_rich_text(
            fs,
            spans.iter().map(|(r, a)| (&text[r.clone()], *a)),
            Attrs::new().family(Family::Monospace),
            Shaping::Advanced,
        );
        buf.shape_until_scroll(fs, false);
        let img = &mut self.img;
        buf.draw(fs, cache, Color::rgb(255, 255, 255), |gx, gy, w, h, c| {
            let a = c.a() as f32 / 255.0;
            for dy in 0..h as i32 {
                for dx in 0..w as i32 {
                    let (px, py) = (x as i32 + gx + dx, y as i32 + gy + dy);
                    if px < 0 || py < 0 || px >= img.width() as i32 || py >= img.height() as i32 {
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

fn rgb(c: [u8; 3]) -> Color {
    Color::rgb(c[0], c[1], c[2])
}

/// Not a check: writes `marks-strip.png`, `marks-sidebar.png` and
/// `marks-badge.png` when `PLY_MARKS_DUMP` names a directory.
#[test]
fn pictures() {
    let Some(dir) = std::env::var_os("PLY_MARKS_DUMP") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).unwrap();
    let theme = crate::palette::ThemeColors::default();
    let mut fs = FontSystem::new();
    let mut cache = SwashCache::new();
    let (size, lh) = (26.0, 34.0);
    let cw = estimate_cell_width(&mut fs, size, lh, "");
    let metrics = Metrics::new(size, lh);
    let base = Attrs::new().family(Family::Monospace);
    let col = |c: [u8; 3]| base.color(rgb(c));
    let mark = |which: u8| {
        base.color(rgb(mark_rgb(&theme, which)))
            .weight(Weight::BOLD)
    };
    let pad = 16.0;

    // The strip: pills as the renderer places them, then the text.
    let tabs = strip_tabs();
    let st = compose_strip(&window(&tabs, &[]), "    cargo build");
    let width = (st.text.chars().count() as f32 * cw + pad * 2.0).ceil() as u32;
    let mut pic = Pic::new(width, (lh + pad * 2.0) as u32, theme.bg);
    let inactive_bg = mix(theme.palette_fg, theme.palette_bg, 0.18);
    let mut rects = Vec::new();
    let pill = |rects: &mut Vec<Rect>, range: &std::ops::Range<usize>, color| {
        let (c, n) = st.cols(range);
        let x = pad + c as f32 * cw - TAB_PAD as f32 * cw;
        let w = n as f32 * cw + 2.0 * TAB_PAD as f32 * cw;
        push_pill(rects, x, pad, w, lh, 8.0, color);
    };
    if let Some(r) = &st.session {
        pill(&mut rects, r, theme.ansi[2]);
    }
    for (r, active, _) in &st.tabs {
        pill(
            &mut rects,
            r,
            if *active {
                theme.border_active
            } else {
                inactive_bg
            },
        );
    }
    pic.rects(&rects);
    let spans: Vec<_> = st
        .spans
        .iter()
        .map(|(r, k)| {
            let a = match k {
                0 => col(theme.palette_fg),
                1 => col(theme.bg),
                2 => base.color(Color::rgba(
                    theme.palette_fg[0],
                    theme.palette_fg[1],
                    theme.palette_fg[2],
                    0x80,
                )),
                5..=7 => mark(*k - 5),
                _ => base.color(Color::rgba(
                    theme.palette_fg[0],
                    theme.palette_fg[1],
                    theme.palette_fg[2],
                    0xc0,
                )),
            };
            (r.clone(), a)
        })
        .collect();
    pic.text(&mut fs, &mut cache, metrics, (pad, pad), &st.text, &spans);
    pic.img.save(dir.join("marks-strip.png")).unwrap();

    // The sidebar panel.
    let (items, foot) = marked_sidebar();
    let sb = SidebarOverlay {
        title: "⌘T  tabs",
        query: None,
        items: &items,
        selected: 1,
        foot: &foot,
    };
    let (cols, lines) = sidebar_want(&sb);
    let ss = compose_sidebar(&sb, cols, lines);
    let w = (cols as f32 * cw + pad * 2.0).ceil() as u32;
    let h = (lines as f32 * lh + pad * 2.0).ceil() as u32;
    let mut pic = Pic::new(w, h, theme.bg);
    if let Some(l) = ss.select_line {
        pic.rects(&[Rect {
            x: 0.0,
            y: pad + l as f32 * lh,
            w: w as f32,
            h: lh,
            color: sidebar_highlight(&theme),
            ..Default::default()
        }]);
    }
    let fg = theme.palette_fg;
    let attrs = [
        base.color(rgb(theme.border_active)).weight(Weight::BOLD),
        base.color(Color::rgba(fg[0], fg[1], fg[2], 0x80)),
        col(fg),
        base.color(rgb(theme.ansi[2])).weight(Weight::BOLD),
        mark(0),
        mark(1),
        mark(2),
    ];
    let spans: Vec<_> = ss
        .spans
        .iter()
        .map(|(r, k)| (r.clone(), attrs[(*k as usize).min(6)]))
        .collect();
    pic.text(&mut fs, &mut cache, metrics, (pad, pad), &ss.text, &spans);
    pic.img.save(dir.join("marks-sidebar.png")).unwrap();

    // The badge, bottom right of a hidden bar.
    let marks = vec![
        ("✗".to_string(), Mark::Failed),
        ("•".to_string(), Mark::Attention),
        ("2✓".to_string(), Mark::Done),
    ];
    let (text, chips, ms) = compose_badge(&window(&tabs, &marks), TabBar::Sidebar).unwrap();
    let n = text.chars().count() as f32;
    let mut pic = Pic::new(
        ((n + 2.0) * cw + pad * 2.0) as u32,
        (lh + pad * 2.0) as u32,
        theme.bg,
    );
    let mut rects = Vec::new();
    for (r, _) in &chips {
        let c = text[..r.start].chars().count() as f32;
        let k = text[r.clone()].chars().count() as f32;
        push_pill(
            &mut rects,
            pad + c * cw,
            pad,
            (k + 2.0) * cw,
            lh,
            8.0,
            inactive_bg,
        );
    }
    pic.rects(&rects);
    let mut spans = Vec::new();
    let mut at = 0;
    for (r, m) in &ms {
        if r.start > at {
            spans.push((at..r.start, col(theme.palette_fg).weight(Weight::BOLD)));
        }
        spans.push((r.clone(), mark(mark_kind(*m, 0))));
        at = r.end;
    }
    pic.text(&mut fs, &mut cache, metrics, (pad + cw, pad), &text, &spans);
    pic.img.save(dir.join("marks-badge.png")).unwrap();
}

use crate::sidebar::FootLine;
