// MToon 1.0 (VRMC_materials_mtoon) for one directional light plus ambient, following
// three-vrm's MToonMaterial: toon shading between the lit and shade colours, rim
// (matcap + parametric), emissive, UV animation, and the back-face outline pass. Also
// renders unlit (KHR_materials_unlit) and plain glTF materials (simple Lambert).
// Output is premultiplied alpha for the transparent overlay window.

struct Frame {
    view_proj: mat4x4<f32>,
    view: mat4x4<f32>,
    light_dir: vec4<f32>,   // xyz: towards the light
    light_color: vec4<f32>,
    ambient: vec4<f32>,
    viewport: vec4<f32>,    // width, height (px), unused, unused
};

struct Material {
    color: vec4<f32>,          // rgb, opacity
    shade: vec4<f32>,          // shade rgb, shading shift
    emissive: vec4<f32>,       // rgb * intensity, alpha cutoff
    matcap: vec4<f32>,         // rgb, shading toony
    rim: vec4<f32>,            // parametric rim rgb, rim lighting mix
    rim_params: vec4<f32>,     // fresnel power, lift, gi equalization, shading-shift texture scale
    outline: vec4<f32>,        // rgb, lighting mix
    params: vec4<f32>,         // outline width, width mode (0 none, 1 world, 2 screen), shading (0 mtoon, 1 unlit, 2 standard), alpha mode (0 opaque, 1 mask, 2 blend)
    uv_anim: vec4<f32>,        // scroll x offset, scroll y offset, rotation phase, has normal map
    normal_scale: vec4<f32>,   // xy
    // Texture transforms, two rows per slot: map, shade, shift, normal, emissive, matcap, rim, outline width, uv mask.
    uv_xform: array<vec4<f32>, 18>,
};

struct Draw {
    palette: u32,
    outline: u32,
    pad0: u32,
    pad1: u32,
};

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var<storage, read> joints: array<mat4x4<f32>>;

@group(1) @binding(0) var<uniform> mat: Material;
@group(1) @binding(1) var t_map: texture_2d<f32>;
@group(1) @binding(2) var s_map: sampler;
@group(1) @binding(3) var t_shade: texture_2d<f32>;
@group(1) @binding(4) var s_shade: sampler;
@group(1) @binding(5) var t_shift: texture_2d<f32>;
@group(1) @binding(6) var s_shift: sampler;
@group(1) @binding(7) var t_normal: texture_2d<f32>;
@group(1) @binding(8) var s_normal: sampler;
@group(1) @binding(9) var t_emissive: texture_2d<f32>;
@group(1) @binding(10) var s_emissive: sampler;
@group(1) @binding(11) var t_matcap: texture_2d<f32>;
@group(1) @binding(12) var s_matcap: sampler;
@group(1) @binding(13) var t_rim: texture_2d<f32>;
@group(1) @binding(14) var s_rim: sampler;
@group(1) @binding(15) var t_outline: texture_2d<f32>;
@group(1) @binding(16) var s_outline: sampler;
@group(1) @binding(17) var t_mask: texture_2d<f32>;
@group(1) @binding(18) var s_mask: sampler;

@group(2) @binding(0) var<uniform> draw: Draw;

struct VIn {
    @location(0) pos: vec3<f32>,
    @location(1) nrm: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) j: vec4<u32>,
    @location(4) w: vec4<f32>,
};

struct VOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) nrm: vec3<f32>,
    @location(2) uv: vec2<f32>,
};

fn xf(slot: u32, uv: vec2<f32>) -> vec2<f32> {
    let p = vec3<f32>(uv, 1.0);
    return vec2<f32>(dot(mat.uv_xform[slot * 2u].xyz, p), dot(mat.uv_xform[slot * 2u + 1u].xyz, p));
}

fn skin(v: VIn) -> mat4x4<f32> {
    let o = draw.palette;
    return joints[o + v.j.x] * v.w.x + joints[o + v.j.y] * v.w.y + joints[o + v.j.z] * v.w.z + joints[o + v.j.w] * v.w.w;
}

@vertex
fn vs_main(v: VIn) -> VOut {
    let m = skin(v);
    let wp = m * vec4<f32>(v.pos, 1.0);
    var out: VOut;
    out.world = wp.xyz;
    out.nrm = normalize((m * vec4<f32>(v.nrm, 0.0)).xyz);
    out.uv = v.uv;
    out.clip = frame.view_proj * wp;
    if (draw.outline == 1u) {
        let width = mat.params.x * textureSampleLevel(t_outline, s_outline, xf(7u, v.uv), 0.0).g;
        if (mat.params.y < 1.5) {
            // worldCoordinates
            out.world = wp.xyz + out.nrm * width;
            out.clip = frame.view_proj * vec4<f32>(out.world, 1.0);
        } else {
            // screenCoordinates
            let cn = (frame.view_proj * vec4<f32>(out.nrm, 0.0)).xy;
            var pn = normalize(cn + vec2<f32>(1e-6, 0.0));
            pn.x *= frame.viewport.y / frame.viewport.x;
            out.clip = vec4<f32>(out.clip.xy + 2.0 * width * pn * out.clip.w, out.clip.zw);
        }
        out.clip.z += 1e-6 * out.clip.w;
    }
    return out;
}

fn linearstep(a: f32, b: f32, t: f32) -> f32 {
    return clamp((t - a) / (b - a), 0.0, 1.0);
}

// three.js perturbNormal2Arb: normal mapping without tangents.
fn perturb(p: vec3<f32>, n: vec3<f32>, uv: vec2<f32>, map_n: vec3<f32>, face: f32) -> vec3<f32> {
    let q0 = dpdx(p);
    let q1 = dpdy(p);
    let st0 = dpdx(uv);
    let st1 = dpdy(uv);
    let q1perp = cross(q1, n);
    let q0perp = cross(n, q0);
    let t = q1perp * st0.x + q0perp * st1.x;
    let b = q1perp * st0.y + q0perp * st1.y;
    let det = max(dot(t, t), dot(b, b));
    let s = select(face * inverseSqrt(det), 0.0, det == 0.0);
    return normalize(t * (map_n.x * s) + b * (map_n.y * s) + n * map_n.z);
}

@fragment
fn fs_main(in: VOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    // UV animation (rotation around the centre, then scroll), masked.
    let mask = textureSample(t_mask, s_mask, xf(8u, in.uv)).b;
    let c = cos(mat.uv_anim.z * mask);
    let s = sin(mat.uv_anim.z * mask);
    let d = in.uv - vec2<f32>(0.5);
    var uv = vec2<f32>(c * d.x + s * d.y, -s * d.x + c * d.y) + vec2<f32>(0.5);
    uv = uv + mat.uv_anim.xy * mask;

    // Sample everything up front (uniform control flow for derivatives).
    let base_tex = textureSample(t_map, s_map, xf(0u, uv));
    let shade_tex = textureSample(t_shade, s_shade, xf(1u, uv)).rgb;
    let shift_tex = textureSample(t_shift, s_shift, xf(2u, uv)).r;
    let normal_tex = textureSample(t_normal, s_normal, xf(3u, uv)).xyz;
    let emissive_tex = textureSample(t_emissive, s_emissive, xf(4u, uv)).rgb;
    let rim_tex = textureSample(t_rim, s_rim, xf(6u, uv)).rgb;

    // Back faces of double-sided materials use the flipped normal; outlines keep the
    // outward normal (three flips it twice for the back-side outline material).
    let face = select(select(-1.0, 1.0, front), 1.0, draw.outline == 1u);
    var n = normalize(in.nrm) * face;
    if (mat.uv_anim.w > 0.5) {
        let mn = vec3<f32>((normal_tex.xy * 2.0 - 1.0) * mat.normal_scale.xy, normal_tex.z * 2.0 - 1.0);
        n = perturb(in.world, n, uv, mn, face);
    }
    let vn = normalize((frame.view * vec4<f32>(n, 0.0)).xyz);
    let matcap_tex = textureSample(t_matcap, s_matcap, xf(5u, vec2<f32>(0.5) + 0.5 * vec2<f32>(vn.x, -vn.y))).rgb;

    let base = mat.color * base_tex;
    var alpha = base.a;
    if (mat.params.w < 0.5) {
        alpha = 1.0;
    } else if (mat.params.w < 1.5) {
        if (alpha < mat.emissive.w) {
            discard;
        }
        alpha = 1.0;
    }

    let light = frame.light_color.rgb;
    let ambient = frame.ambient.rgb;
    var col: vec3<f32>;
    if (mat.params.z > 1.5) {
        // glTF PBR, approximated.
        col = base.rgb * (ambient + light * max(dot(n, frame.light_dir.xyz), 0.0));
    } else if (mat.params.z > 0.5) {
        col = base.rgb;
    } else {
        let shift = mat.shade.w + shift_tex * mat.rim_params.w;
        let toony = mat.matcap.w;
        let shading = linearstep(-1.0 + toony, 1.0 - toony, dot(n, frame.light_dir.xyz) + shift);
        let shade = mat.shade.rgb * shade_tex;
        let direct = mix(shade, base.rgb, shading) * light;
        let indirect = ambient * base.rgb;
        var rim = mat.matcap.rgb * matcap_tex;
        let fresnel = 1.0 - dot(vn, vec3<f32>(0.0, 0.0, 1.0)) + mat.rim_params.y;
        rim += pow(clamp(fresnel, 0.0, 1.0), mat.rim_params.x) * mat.rim.rgb;
        rim *= rim_tex;
        rim *= mix(vec3<f32>(1.0), light + ambient, mat.rim.w);
        col = direct + indirect + rim;
    }
    col += mat.emissive.rgb * emissive_tex;
    if (draw.outline == 1u) {
        col = mat.outline.rgb * mix(vec3<f32>(1.0), col, mat.outline.w);
    }
    return vec4<f32>(col * alpha, alpha);
}

// Hit-test patch: only coverage matters.
@fragment
fn fs_alpha(in: VOut) -> @location(0) vec4<f32> {
    let base = mat.color * textureSample(t_map, s_map, xf(0u, in.uv));
    var alpha = base.a;
    if (mat.params.w < 0.5) {
        alpha = 1.0;
    } else if (mat.params.w < 1.5) {
        if (alpha < mat.emissive.w) {
            discard;
        }
        alpha = 1.0;
    }
    return vec4<f32>(alpha, alpha, alpha, alpha);
}
