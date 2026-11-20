//! Generates Pluck's app icon at build time so we don't have to commit
//! binary PNG assets to the repo. (There is no tray icon since 2.8.0.)
//!
//! Outputs:
//!   - `target/icons/icon-{N}.png` — 16/32/64/128/256/512/1024 px colored
//!     PNGs used by `scripts/bundle-app.sh` to build the `.icns` for
//!     `Pluck.app`.
//!
//! Design: one amber guitar pick (a rounded Reuleaux triangle, point
//! down) on a 22%-rounded deep-indigo square, macOS Big Sur style: the
//! single thing you pluck. Edges are anti-aliased from a signed distance.

use image::{ImageBuffer, Rgba, RgbaImage};
use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());

    // App icon PNGs at multiple sizes for the .app bundle. Put them in a stable
    // location so scripts/bundle-app.sh can find them without poking around
    // inside OUT_DIR's hash-suffixed path.
    //  OUT_DIR = <target>/<profile>/build/pluck-<hash>/out   (Cargo before 1.100)
    //  OUT_DIR = <target>/<profile>/build/pluck/<hash>/out   (Cargo 1.100's layout)
    // so the target dir is two above the `build` folder, at whichever depth.
    let target_dir = out_dir
        .ancestors()
        .find(|p| p.file_name().is_some_and(|n| n == "build"))
        .and_then(|build| build.parent()?.parent())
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

fn draw_app(size: u32) -> RgbaImage {
    let mut img = ImageBuffer::from_pixel(size, size, Rgba([0, 0, 0, 0]));
    let s = size as i64;
    // macOS Big Sur–style ~22% corner rounding on the icon background.
    let bg_radius = (s * 22 / 100).max(2);
    fill_rounded_rect(&mut img, 0, 0, s, s, bg_radius, Rgba([36, 32, 66, 255]));
    // The pick: a Reuleaux triangle pointing down (the intersection of
    // three discs, each centred on a vertex of an equilateral triangle
    // with the side as radius), shrunk by `round` and grown back by it so
    // the corners are round. Unit coordinates; the distance to the shape
    // gives the edge coverage (anti-aliasing).
    let side = 0.60;
    let round = 0.075;
    let h = side * 3f64.sqrt() / 2.0;
    // Vertically centred: the top bulge rises side - h above the top edge.
    let y0 = 0.5 - (h - (side - h)) / 2.0;
    let verts = [
        (0.5 - side / 2.0, y0),
        (0.5 + side / 2.0, y0),
        (0.5, y0 + h),
    ];
    let pick = DiscIntersection::new(verts, side - round);
    let px_size = 1.0 / size as f64;
    for py in 0..size {
        for px in 0..size {
            let p = ((px as f64 + 0.5) * px_size, (py as f64 + 0.5) * px_size);
            let d = pick.distance(p) - round;
            let coverage = (0.5 - d / px_size).clamp(0.0, 1.0);
            if coverage > 0.0 {
                let a = (255.0 * coverage).round() as u8;
                blend_pixel(&mut img, px, py, Rgba([255, 190, 64, a]));
            }
        }
    }
    img
}

type P = (f64, f64);

fn dist(a: P, b: P) -> f64 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}

/// The intersection of three discs of radius `r` (a convex shape), with
/// an exact outside distance: the nearest point is on one arc or at one
/// of the three corners where two arcs meet.
struct DiscIntersection {
    centres: [P; 3],
    r: f64,
    corners: Vec<P>,
}

impl DiscIntersection {
    fn new(centres: [P; 3], r: f64) -> Self {
        let mut s = DiscIntersection {
            centres,
            r,
            corners: Vec::new(),
        };
        for i in 0..3 {
            for j in (i + 1)..3 {
                let (a, b) = (centres[i], centres[j]);
                let d = dist(a, b);
                let m = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
                let off = (r * r - d * d / 4.0).max(0.0).sqrt();
                let n = (-(b.1 - a.1) / d, (b.0 - a.0) / d);
                for sign in [-1.0, 1.0] {
                    let c = (m.0 + sign * off * n.0, m.1 + sign * off * n.1);
                    if s.inside(c, 1e-9) {
                        s.corners.push(c);
                    }
                }
            }
        }
        s
    }

    fn inside(&self, p: P, eps: f64) -> bool {
        self.centres.iter().all(|c| dist(p, *c) <= self.r + eps)
    }

    fn distance(&self, p: P) -> f64 {
        if self.inside(p, 0.0) {
            return 0.0;
        }
        let mut best = f64::MAX;
        for c in &self.centres {
            let d = dist(p, *c);
            if d > self.r {
                let q = (
                    c.0 + (p.0 - c.0) * self.r / d,
                    c.1 + (p.1 - c.1) * self.r / d,
                );
                if self.inside(q, 1e-9) {
                    best = best.min(d - self.r);
                }
            }
        }
        for k in &self.corners {
            best = best.min(dist(p, *k));
        }
        best
    }
}

fn fill_rounded_rect(img: &mut RgbaImage, x: i64, y: i64, w: i64, h: i64, r: i64, color: Rgba<u8>) {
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

// Plain geometry; a struct for the rect would only rename the arguments.
#[allow(clippy::too_many_arguments)]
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
