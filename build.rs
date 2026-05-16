//! Generates Hoarder's icons at build time so we don't have to commit binary
//! PNG assets to the repo.
//!
//! Outputs:
//!   - `$OUT_DIR/tray.rgba`         — 64×64 raw RGBA bytes, monochrome
//!                                    template image, embedded in the binary
//!                                    via `include_bytes!`.
//!   - `target/icons/icon-{N}.png`  — 16/32/64/128/256/512/1024 px colored
//!                                    PNGs used by `scripts/bundle-app.sh`
//!                                    to build the `.icns` for `Hoarder.app`.
//!
//! Design: three stacked rounded bars (clipboard pile motif).
//!   - Tray version is black/alpha so macOS template tinting works in both
//!     light and dark menubars.
//!   - App-icon version sits on a 22%-rounded dark-navy square in macOS
//!     Big-Sur style with white bars.

use image::{ImageBuffer, Rgba, RgbaImage};
use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());

    // Tray icon — raw RGBA bytes for include_bytes!
    let tray = draw_tray(64);
    let tray_path = out_dir.join("tray.rgba");
    fs::write(&tray_path, tray.into_raw()).expect("write tray.rgba");

    // App icon PNGs at multiple sizes for the .app bundle. Put them in a stable
    // location so scripts/bundle-app.sh can find them without poking around
    // inside OUT_DIR's hash-suffixed path.
    //  OUT_DIR = <target>/<profile>/build/hoarder-<hash>/out
    //  ancestors: out (0), hoarder-hash (1), build (2), <profile> (3), <target> (4)
    let target_dir = out_dir
        .ancestors()
        .nth(4)
        .expect("OUT_DIR shape")
        .to_path_buf();
    let icon_dir = target_dir.join("icons");
    let _ = fs::create_dir_all(&icon_dir);
    for &sz in &[16u32, 32, 64, 128, 256, 512, 1024] {
        let img = draw_app(sz);
        img.save(icon_dir.join(format!("icon-{sz}.png")))
            .expect("save app icon");
    }
}

fn draw_tray(size: u32) -> RgbaImage {
    let mut img = ImageBuffer::from_pixel(size, size, Rgba([0, 0, 0, 0]));
    let s = size as i64;
    let bar_h = (s / 10).max(2);
    let bar_w = s * 5 / 8;
    let radius = bar_h / 3;
    let x = (s - bar_w) / 2;
    let center_y = s / 2;
    let gap = bar_h * 2;
    let y0 = center_y - gap - bar_h / 2;
    for i in 0..3 {
        let y = y0 + i * gap;
        let alpha = (255 - i * 35).max(140) as u8;
        fill_rounded_rect(&mut img, x, y, bar_w, bar_h, radius, Rgba([0, 0, 0, alpha]));
    }
    img
}

fn draw_app(size: u32) -> RgbaImage {
    let mut img = ImageBuffer::from_pixel(size, size, Rgba([0, 0, 0, 0]));
    let s = size as i64;
    // macOS Big Sur–style ~22% corner rounding on the icon background.
    let bg_radius = (s * 22 / 100).max(2);
    fill_rounded_rect(&mut img, 0, 0, s, s, bg_radius, Rgba([42, 48, 60, 255]));
    let bar_h = s / 10;
    let bar_w = s * 5 / 8;
    let radius = (bar_h / 3).max(1);
    let x = (s - bar_w) / 2;
    let center_y = s / 2;
    let gap = bar_h * 2;
    let y0 = center_y - gap - bar_h / 2;
    for i in 0..3 {
        let y = y0 + i * gap;
        let alpha = (255 - i * 35).max(180) as u8;
        fill_rounded_rect(
            &mut img,
            x,
            y,
            bar_w,
            bar_h,
            radius,
            Rgba([255, 255, 255, alpha]),
        );
    }
    img
}

fn fill_rounded_rect(
    img: &mut RgbaImage,
    x: i64,
    y: i64,
    w: i64,
    h: i64,
    r: i64,
    color: Rgba<u8>,
) {
    let r2 = r * r;
    for py in y..(y + h) {
        for px in x..(x + w) {
            if !inside_rounded(px, py, x, y, w, h, r, r2) {
                continue;
            }
            if px < 0 || py < 0 {
                continue;
            }
            let (ux, uy) = (px as u32, py as u32);
            if ux >= img.width() || uy >= img.height() {
                continue;
            }
            blend_pixel(img, ux, uy, color);
        }
    }
}

fn inside_rounded(px: i64, py: i64, x: i64, y: i64, w: i64, h: i64, r: i64, r2: i64) -> bool {
    let dx = px - x;
    let dy = py - y;
    if dx < r && dy < r {
        let cx = r - dx;
        let cy = r - dy;
        return cx * cx + cy * cy <= r2;
    }
    if dx >= w - r && dy < r {
        let cx = dx - (w - r) + 1;
        let cy = r - dy;
        return cx * cx + cy * cy <= r2;
    }
    if dx < r && dy >= h - r {
        let cx = r - dx;
        let cy = dy - (h - r) + 1;
        return cx * cx + cy * cy <= r2;
    }
    if dx >= w - r && dy >= h - r {
        let cx = dx - (w - r) + 1;
        let cy = dy - (h - r) + 1;
        return cx * cx + cy * cy <= r2;
    }
    true
}

fn blend_pixel(img: &mut RgbaImage, x: u32, y: u32, src: Rgba<u8>) {
    let dst = *img.get_pixel(x, y);
    let sa = src[3] as f32 / 255.0;
    let inv = 1.0 - sa;
    let r = (src[0] as f32 * sa + dst[0] as f32 * inv) as u8;
    let g = (src[1] as f32 * sa + dst[1] as f32 * inv) as u8;
    let b = (src[2] as f32 * sa + dst[2] as f32 * inv) as u8;
    let a = ((sa + (dst[3] as f32 / 255.0) * inv) * 255.0).min(255.0) as u8;
    img.put_pixel(x, y, Rgba([r, g, b, a]));
}
