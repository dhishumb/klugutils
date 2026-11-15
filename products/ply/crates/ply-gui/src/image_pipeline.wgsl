// Textured-quad shader for Kitty graphics protocol images. Mirrors the
// solid-quad shader's coord transform + sRGB handling so images sit on
// the same canvas without colour drift.

struct Uniforms {
    screen: vec2<f32>,
    // 1.0 when the surface is `Bgra8UnormSrgb`. The wgpu auto-encode
    // would otherwise eat our linear sample twice (once when wgpu writes
    // sRGB to the surface, once when the texture itself was uploaded as
    // sRGB). The texture is `Rgba8UnormSrgb`, so the sample comes back
    // already linearised; in the sRGB-surface case we have to undo that
    // (back to sRGB) so the auto-encode on write nets to identity. In
    // the plain-Unorm case we pass the linear sample through (the surface
    // expects already-sRGB-encoded 8-bit values; that's what an unmodified
    // PNG sample is once linear-decoded).
    apply_srgb: f32,
    _pad: f32,
};

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;

struct VsIn {
    @location(0) pos: vec2<f32>,
    @location(1) uv: vec2<f32>,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(in: VsIn) -> VsOut {
    var out: VsOut;
    let ndc_x = (in.pos.x / u.screen.x) * 2.0 - 1.0;
    let ndc_y = 1.0 - (in.pos.y / u.screen.y) * 2.0;
    out.clip = vec4<f32>(ndc_x, ndc_y, 0.0, 1.0);
    out.uv = in.uv;
    return out;
}

fn linear_to_srgb(c: f32) -> f32 {
    if (c <= 0.0031308) {
        return c * 12.92;
    }
    return 1.055 * pow(c, 1.0 / 2.4) - 0.055;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let s = textureSample(tex, samp, in.uv);
    if (u.apply_srgb >= 0.5) {
        // Texture is `Rgba8UnormSrgb` → sample is already linear. On an
        // sRGB surface wgpu will re-encode on write, so undo first.
        return vec4<f32>(linear_to_srgb(s.r), linear_to_srgb(s.g), linear_to_srgb(s.b), s.a);
    }
    return s;
}
