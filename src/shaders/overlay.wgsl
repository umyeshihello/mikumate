// Textured screen-space quad (speech bubble, hint) with premultiplied alpha.

struct Quad {
    rect: vec4<f32>,    // NDC: min x, min y, max x, max y
    opacity: vec4<f32>,
};

@group(0) @binding(0) var<uniform> quad: Quad;
@group(0) @binding(1) var tex: texture_2d<f32>;
@group(0) @binding(2) var samp: sampler;

struct VOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs(@builtin(vertex_index) i: u32) -> VOut {
    let corner = vec2<f32>(f32(i & 1u), f32((i >> 1u) & 1u));
    var out: VOut;
    out.clip = vec4<f32>(mix(quad.rect.xy, quad.rect.zw, corner), 0.0, 1.0);
    out.uv = vec2<f32>(corner.x, 1.0 - corner.y);
    return out;
}

@fragment
fn fs(in: VOut) -> @location(0) vec4<f32> {
    // The texture holds premultiplied sRGB-encoded bytes stored as linear (Rgba8Unorm).
    // Decode to linear for an sRGB target, keeping premultiplication.
    let p = textureSample(tex, samp, in.uv);
    var rgb = vec3<f32>(0.0);
    if (p.a > 0.0) {
        rgb = pow(p.rgb / p.a, vec3<f32>(2.2)) * p.a;
    }
    return vec4<f32>(rgb, p.a) * quad.opacity.x;
}
