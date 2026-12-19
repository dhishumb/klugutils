//! Rows drawn twice through the real row path (a `Term` fed the bytes,
//! `build_row_spans`, `RowShaper::shape`), once with the font picks
//! (`fallback`) and once the way cosmic-text did on its own, rasterised
//! on the CPU (no GPU, no window) and compared pixel for pixel.
//!
//! `PLY_FALLBACK_DUMP=<dir> cargo test -p ply-gui --bins
//! fallback_pictures -- --nocapture` writes one PNG per row (before on
//! the left, after on the right, a line per style) and `all.png`, and
//! prints a table of what changed. Without the variable it does nothing.

use super::*;

const ROWS: &[(&str, &str)] = &[
    ("ascii", "fn main() != -> => :: <= >= == |> 0Oo1lI"),
    ("box", "│ ─ ┌ ┐ └ ┘ ├ ┤ ▀ ▄ █ ░ ┌──┬──┐"),
    ("claude", "⏺ ✳ ◑ ❯ ⎿ ✔ ✗ ⚠ … ▌ Thinking…"),
    ("braille", "⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏ ⣾⣽⣻⢿⡿⣟⣯⣷"),
    (
        "nerd",
        "pl \u{e0a0} \u{e0b0} \u{e0b2} nf \u{f101} \u{f07b} \u{f113}",
    ),
    ("emoji", "😀 👨‍👩‍👧 🇯🇵 👍🏽 ☺\u{fe0e} ☺\u{fe0f} ✔\u{fe0f}"),
    ("cjk", "中文汉字 かなカナ 한국어"),
    // A row of RTL text only is laid out right-aligned in the row buffer
    // (4x the pane's width) and lands off screen, before and after.
    ("rtl", "مرحبا שלום"),
    ("rtl-mixed", "ls مرحبا שלום ok"),
    ("combining", "e\u{301} é नमस्ते क्षि"),
    ("wide", "a中b😀c한d"),
    ("unassigned", "x\u{0378}y\u{0378}z"),
];

const STYLES: &[(&str, &str)] = &[
    ("regular", ""),
    ("bold", "\x1b[1m"),
    ("italic", "\x1b[3m"),
    ("bold-italic", "\x1b[1;3m"),
];

const COLS: u16 = 48;
const SIZE: f32 = 28.0;
const LINE: f32 = 36.0;

/// One row as drawn: the picture, the shaped text and cells, and each
/// cell's glyphs as `(font, glyph, x)`.
struct Shot {
    img: image::RgbImage,
    text: String,
    cells: Vec<CellRange>,
    glyphs: Vec<Vec<(fontdb::ID, u16, f32)>>,
    off_grid: usize,
}

fn shoot(
    fs: &mut FontSystem,
    cache: &mut SwashCache,
    shaper: &RowShaper,
    (text, spans, cells): (&str, &[SpanEntry], &[CellRange]),
    old: bool,
    width: u32,
    theme: &palette::ThemeColors,
) -> Shot {
    OLD_FALLBACK.with(|c| c.set(old));
    let mut buffer = Buffer::new(fs, Metrics::new(SIZE, LINE));
    buffer.set_size(fs, Some(width as f32 * 4.0), None);
    shaper.shape(fs, &mut buffer, text, spans, cells);
    // The text and cells the buffer was shaped from (picks may replace).
    let row = shaper.pick_fonts(text, spans, cells);
    let (text, cells) = (row.text.to_string(), row.cells.to_vec());
    OLD_FALLBACK.with(|c| c.set(false));

    let mut glyphs = vec![Vec::new(); cells.len()];
    for run in buffer.layout_runs() {
        for g in run.glyphs {
            let i = cells.partition_point(|c| c.end as usize <= g.start);
            if let Some(v) = glyphs.get_mut(i) {
                v.push((g.font_id, g.glyph_id, g.x));
            }
        }
    }
    let off_grid = measure_misfits(&buffer, &cells, shaper.cell_width).len();
    let mut img = image::RgbImage::from_pixel(width, LINE as u32, image::Rgb(theme.bg));
    buffer.draw(fs, cache, Color::rgb(255, 255, 255), |gx, gy, w, h, c| {
        let a = c.a() as f32 / 255.0;
        for dy in 0..h as i32 {
            for dx in 0..w as i32 {
                let (px, py) = (gx + dx, gy + dy);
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
    Shot {
        img,
        text,
        cells,
        glyphs,
        off_grid,
    }
}

fn face_name(db: &fontdb::Database, id: fontdb::ID) -> String {
    db.face(id)
        .map(|f| f.post_script_name.clone())
        .unwrap_or_else(|| "?".into())
}

/// What happened to each cell whose drawing changed.
fn changes(db: &fontdb::Database, before: &Shot, after: &Shot, italic: bool) -> Vec<String> {
    let mut out = Vec::new();
    for (i, (b, a)) in before.glyphs.iter().zip(&after.glyphs).enumerate() {
        let ct = |s: &Shot| {
            let c = s.cells[i];
            s.text[c.start as usize..c.end as usize].to_string()
        };
        let (bt, at) = (ct(before), ct(after));
        let b_box = b.iter().any(|g| g.1 == 0);
        let a_box = a.iter().any(|g| g.1 == 0);
        let what = if at == "\u{FFFD}" && bt != at {
            if b_box {
                "box -> U+FFFD".to_string()
            } else {
                "LOSS: glyph -> U+FFFD".to_string()
            }
        } else if b_box && !a_box {
            "box -> glyph".to_string()
        } else if !b_box && a_box {
            "LOSS: glyph -> box".to_string()
        } else if b.iter().map(|g| g.0).ne(a.iter().map(|g| g.0)) {
            let (bf, af) = (b.first().map(|g| g.0), a.first().map(|g| g.0));
            let slant = |id: Option<fontdb::ID>| {
                id.and_then(|id| db.face(id))
                    .is_some_and(|f| f.style != fontdb::Style::Normal)
            };
            let name = |id: Option<fontdb::ID>| id.map_or("-".into(), |id| face_name(db, id));
            if italic && slant(bf) && !slant(af) {
                format!("upright instead of slanted ({} -> {})", name(bf), name(af))
            } else {
                format!("other face ({} -> {})", name(bf), name(af))
            }
        } else if b
            .iter()
            .zip(a)
            .any(|(x, y)| x.1 != y.1 || (x.2 - y.2).abs() > 0.5)
        {
            "same face, glyph or position differs".to_string()
        } else {
            continue;
        };
        out.push(format!("{bt:?} {what}"));
    }
    out
}

fn blit(dst: &mut image::RgbImage, src: &image::RgbImage, x: u32, y: u32) {
    for (sx, sy, p) in src.enumerate_pixels() {
        if x + sx < dst.width() && y + sy < dst.height() {
            dst.put_pixel(x + sx, y + sy, *p);
        }
    }
}

#[test]
fn fallback_pictures() {
    let Some(dir) = std::env::var_os("PLY_FALLBACK_DUMP") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).unwrap();
    let family = if family_usable("Iosevka") {
        "Iosevka"
    } else {
        "Menlo"
    };
    let fonts = font_db(family);
    let theme = palette::ThemeColors::default();
    let mut fs_old = fonts.font_system();
    let mut fs_new = fonts.font_system();
    let mut cache = SwashCache::new();
    let cell_width = estimate_cell_width(&mut fs_new, SIZE, LINE, family);
    let shaper = RowShaper {
        family,
        slant: italic_style(family),
        default_color: theme.fg,
        cell_width,
        font_size: SIZE,
        line_height: LINE,
        snap: true,
    };
    let width = (COLS as f32 * cell_width).ceil() as u32 + 8;
    let gap = 24;
    let label_w = 220;
    println!("family: {family}, cell width {cell_width:.2} px at {SIZE} px");
    println!(
        "{:<11} {:<12} {:<9} {:>5} {:>5}  changes",
        "row", "style", "pixels", "off-", "grid"
    );
    let mut sheets = Vec::new();
    let mut losses = 0;
    for (name, text) in ROWS {
        let h = STYLES.len() as u32 * (LINE as u32 + 6);
        let mut sheet =
            image::RgbImage::from_pixel(label_w + width * 2 + gap, h, image::Rgb([60, 60, 60]));
        for (si, (style, sgr)) in STYLES.iter().enumerate() {
            let mut term = ply_term::Term::new(1, COLS);
            term.feed(format!("{sgr}{text}").as_bytes());
            let (t, spans, cells) = build_row_spans(&term, 0, &theme);
            let row = (t.as_str(), spans.as_slice(), cells.as_slice());
            let before = shoot(&mut fs_old, &mut cache, &shaper, row, true, width, &theme);
            let after = shoot(&mut fs_new, &mut cache, &shaper, row, false, width, &theme);
            let same = before.img == after.img;
            let what = changes(&fonts.db, &before, &after, style.contains("italic"));
            losses += what.iter().filter(|w| w.contains("LOSS")).count();
            println!(
                "{:<11} {:<12} {:<9} {:>5} {:>5}  {}",
                name,
                style,
                if same { "identical" } else { "differs" },
                before.off_grid,
                after.off_grid,
                if what.is_empty() {
                    "-".to_string()
                } else {
                    what.join("; ")
                }
            );
            let y = si as u32 * (LINE as u32 + 6);
            let mut label =
                image::RgbImage::from_pixel(label_w, LINE as u32, image::Rgb([60, 60, 60]));
            draw_label(
                &mut fs_new,
                &mut cache,
                &mut label,
                &format!("{name} {style}"),
            );
            blit(&mut sheet, &label, 0, y);
            blit(&mut sheet, &before.img, label_w, y);
            blit(&mut sheet, &after.img, label_w + width + gap, y);
        }
        sheet.save(dir.join(format!("{name}.png"))).unwrap();
        sheets.push(sheet);
    }
    let total_h = sheets.iter().map(|s| s.height() + 8).sum();
    let mut all = image::RgbImage::from_pixel(sheets[0].width(), total_h, image::Rgb([30, 30, 30]));
    let mut y = 0;
    for s in &sheets {
        blit(&mut all, s, 0, y);
        y += s.height() + 8;
    }
    all.save(dir.join("all.png")).unwrap();
    println!("before (cosmic-text alone) left, after (picks) right; losses: {losses}");
    assert_eq!(losses, 0, "a glyph drawn before is gone after");
}

fn draw_label(fs: &mut FontSystem, cache: &mut SwashCache, img: &mut image::RgbImage, text: &str) {
    let mut buf = Buffer::new(fs, Metrics::new(18.0, LINE));
    buf.set_size(fs, Some(img.width() as f32), Some(LINE));
    buf.set_text(
        fs,
        text,
        Attrs::new().family(Family::Name("Menlo")),
        Shaping::Basic,
    );
    buf.shape_until_scroll(fs, false);
    buf.draw(fs, cache, Color::rgb(200, 200, 200), |gx, gy, w, h, c| {
        for dy in 0..h as i32 {
            for dx in 0..w as i32 {
                let (px, py) = (gx + dx + 6, gy + dy);
                if px >= 0
                    && py >= 0
                    && (px as u32) < img.width()
                    && (py as u32) < img.height()
                    && c.a() > 127
                {
                    img.put_pixel(px as u32, py as u32, image::Rgb([c.r(), c.g(), c.b()]));
                }
            }
        }
    });
}

/// Not a check: what `Renderer::sweep`'s daily rebuild costs, on a
/// headless GPU device (no window, no surface), and the first prepare
/// after it, which rasterises every glyph on screen into the new atlas.
/// `PLY_REBUILD_TIMING=1 cargo test -p ply-gui --release --bins
/// rebuild_timing -- --nocapture`.
#[test]
fn rebuild_timing() {
    if std::env::var_os("PLY_REBUILD_TIMING").is_none() {
        return;
    }
    use std::time::Instant;
    let family = if family_usable("Iosevka") {
        "Iosevka"
    } else {
        "Menlo"
    };
    let slant = italic_style(family);
    let fonts = font_db(family);
    prewarm_font_systems(family, slant);
    let instance = Instance::new(InstanceDescriptor::default());
    let adapter = pollster::block_on(instance.request_adapter(&RequestAdapterOptions::default()))
        .expect("a GPU adapter");
    let (device, queue) =
        pollster::block_on(adapter.request_device(&DeviceDescriptor::default(), None)).unwrap();
    let format = TextureFormat::Bgra8UnormSrgb;
    let cache = Cache::new(&device);
    let mut viewport = Viewport::new(&device, &cache);
    let (w, h) = (2560u32, 1440u32);
    viewport.update(
        &queue,
        Resolution {
            width: w,
            height: h,
        },
    );
    let mut fs = fonts.font_system();
    let mut swash = SwashCache::new();
    // A screenful: 80 rows of 180 columns of Claude-Code-ish text.
    let shaper = RowShaper {
        family,
        slant,
        default_color: [205, 214, 244],
        cell_width: 14.0,
        font_size: 28.0,
        line_height: 36.0,
        snap: true,
    };
    let theme = palette::ThemeColors::default();
    let mut buffers = Vec::new();
    for r in 0..80u16 {
        let mut term = ply_term::Term::new(1, 180);
        let line = format!(
            "\x1b[{}m⏺ Update(src/render.rs) ⎿ {r} lines │ ✔ done → next ── {}",
            if r % 3 == 0 { "1" } else { "0" },
            "fn shape(&self) -> Result<()> { let x = 42; } ".repeat(3)
        );
        term.feed(line.as_bytes());
        let (t, spans, cells) = build_row_spans(&term, 0, &theme);
        let mut b = Buffer::new(&mut fs, Metrics::new(28.0, 36.0));
        b.set_size(&mut fs, Some(180.0 * 14.0 * 4.0), None);
        shaper.shape(&mut fs, &mut b, &t, &spans, &cells);
        buffers.push(b);
    }
    let mut atlas = TextAtlas::with_color_mode(
        &device,
        &queue,
        &cache,
        format,
        glyphon::ColorMode::Accurate,
    );
    let mut tr = TextRenderer::new(&mut atlas, &device, MultisampleState::default(), None);
    tr.prepare(
        &device,
        &queue,
        &mut fs,
        &mut atlas,
        &viewport,
        areas(&buffers, w, h),
        &mut swash,
    )
    .unwrap();
    atlas.trim();
    let t = Instant::now();
    tr.prepare(
        &device,
        &queue,
        &mut fs,
        &mut atlas,
        &viewport,
        areas(&buffers, w, h),
        &mut swash,
    )
    .unwrap();
    let warm = t.elapsed();
    atlas.trim();

    let t = Instant::now();
    let mut main = fonts.font_system();
    warm_faces(&mut main, family, slant);
    let main_fs = t.elapsed();
    let t = Instant::now();
    renew_font_systems(family, slant);
    let workers = t.elapsed();
    let t = Instant::now();
    let mut atlas = TextAtlas::with_color_mode(
        &device,
        &queue,
        &cache,
        format,
        glyphon::ColorMode::Accurate,
    );
    let mut tr = TextRenderer::new(&mut atlas, &device, MultisampleState::default(), None);
    let _cursor = TextRenderer::new(&mut atlas, &device, MultisampleState::default(), None);
    let new_atlas = t.elapsed();
    let t = Instant::now();
    tr.prepare(
        &device,
        &queue,
        &mut main,
        &mut atlas,
        &viewport,
        areas(&buffers, w, h),
        &mut swash,
    )
    .unwrap();
    let first = t.elapsed();
    println!(
        "family {family}, {} worker(s): main FontSystem {main_fs:?}, workers renewed {workers:?}, \
         atlas + 2 renderers {new_atlas:?}, first prepare after (80x180 screen) {first:?}, \
         a warm prepare {warm:?}",
        rayon::current_num_threads()
    );
}

fn areas(buffers: &[Buffer], w: u32, h: u32) -> Vec<TextArea<'_>> {
    buffers
        .iter()
        .enumerate()
        .map(|(i, b)| TextArea {
            buffer: b,
            left: 0.0,
            top: i as f32 * 36.0,
            scale: 1.0,
            bounds: TextBounds {
                left: 0,
                top: 0,
                right: w as i32,
                bottom: h as i32,
            },
            default_color: Color::rgb(205, 214, 244),
            custom_glyphs: &[],
        })
        .collect()
}
