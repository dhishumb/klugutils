struct Uniforms {
    screen: vec2<f32>,
    // `apply_srgb` is 1.0 when the surface is sRGB-encoded (Bgra8UnormSrgb)
    // — we have to convert sRGB→linear ourselves so the GPU's auto-encode
    // gets us back to the configured RGB. 0.0 when the surface is plain
    // Bgra8Unorm — write the values straight through, the display already
    // expects sRGB-encoded bytes.
    apply_srgb: f32,
    _pad: f32,
};

@group(0) @binding(0) var<uniform> u: Uniforms;

struct VsIn {
    @location(0) pos: vec2<f32>,
    @location(1) color: vec4<f32>,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn vs_main(in: VsIn) -> VsOut {
    var out: VsOut;
    let ndc_x = (in.pos.x / u.screen.x) * 2.0 - 1.0;
    let ndc_y = 1.0 - (in.pos.y / u.screen.y) * 2.0;
    out.clip = vec4<f32>(ndc_x, ndc_y, 0.0, 1.0);
    out.color = in.color;
    return out;
}

// The surface is sRGB-encoded — values written here go through a linear→sRGB
// conversion before storage. Our vertex colors are already sRGB (8-bit
// terminal palette values), so we have to convert sRGB → linear *first* or
// every dark color gets brightened ~4× by the round-trip. This is why
// nvim's `Rgb(20,22,27)` background was rendering as medium gray-blue
// instead of near-black, and why the whole editor area looked "in
// selected mode" on top of a wrong canvas tone.
fn srgb_to_linear(c: f32) -> f32 {
    if (c <= 0.04045) {
        return c / 12.92;
    }
    return pow((c + 0.055) / 1.055, 2.4);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    if (u.apply_srgb >= 0.5) {
        return vec4<f32>(
            srgb_to_linear(in.color.r),
            srgb_to_linear(in.color.g),
            srgb_to_linear(in.color.b),
            in.color.a,
        );
    }
    return in.color;
}
