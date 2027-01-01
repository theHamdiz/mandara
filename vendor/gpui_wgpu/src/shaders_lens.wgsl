// Mandara patch 35: glass (`gpui::LensSprite`) over what the frame has drawn
// so far.
//
// Before a run of lenses is drawn, the pixels under each are copied into one
// small texture (`lens.rs`), and softened there for frosted ones. A lens then
// shows its own copy: as it lies in the flat middle, bent inwards along the
// rounded slope of its rim. It writes finished pixels (no blending), as it
// already knows what was there; so glass over a see-through part of the
// window stays see-through.
//
// Vertex attributes, two uniforms, a texture and a sampler. Shape and light
// are in `shaders_glass.wgsl`.

struct GlobalParams {
    viewport_size: vec2<f32>,
    premultiplied_alpha: u32,
    pad: u32,
    path_texture_origin: vec2<f32>,
    path_texture_size: vec2<f32>,
}

struct EdgeFadeEntry {
    band: vec4<f32>,
    parent_meta: vec4<u32>,
}

const MAX_EDGE_FADES: u32 = 64u;

struct EdgeFadeTable {
    entries: array<EdgeFadeEntry, MAX_EDGE_FADES>,
}

@group(0) @binding(0) var<uniform> globals: GlobalParams;
@group(0) @binding(2) var<uniform> edge_fades: EdgeFadeTable;
@group(1) @binding(0) var t_under: texture_2d<f32>;
@group(1) @binding(1) var s_under: sampler;

struct Glass {
    // What to draw: min, max (device px).
    @location(0) area: vec4<f32>,
    // Content mask: centre, half size; its corner radii (tl, tr, br, bl).
    @location(1) @interpolate(flat) clip: vec4<f32>,
    @location(2) @interpolate(flat) clip_radii: vec4<f32>,
    // The glass: centre, half size; its corner radii.
    @location(3) @interpolate(flat) body: vec4<f32>,
    @location(4) @interpolate(flat) radii: vec4<f32>,
    // The second drop: centre, half size (0: none).
    @location(5) @interpolate(flat) drop: vec4<f32>,
    // Straight RGB, and how much of what is under it that covers.
    @location(6) @interpolate(flat) tint: vec4<f32>,
    // Width of the slope, how far it bends, reach of the join, colour split.
    @location(7) @interpolate(flat) optics: vec4<f32>,
    // Light, shade, unused, magnification.
    @location(8) @interpolate(flat) look: vec4<f32>,
    // Opacity, device px per logical px, softness (mip level), drop radius.
    @location(9) @interpolate(flat) more: vec4<f32>,
    // From the frame to the copy (px), edge fade id, unused.
    @location(10) @interpolate(flat) shift: vec4<f32>,
    // Where the copy is (px): min, max.
    @location(11) @interpolate(flat) copied: vec4<f32>,
    // The brightness it gives what is under it (`tone`).
    @location(12) @interpolate(flat) band: vec4<f32>,
}

struct GlassVarying {
    @builtin(position) position: vec4<f32>,
    @location(1) @interpolate(flat) clip: vec4<f32>,
    @location(2) @interpolate(flat) clip_radii: vec4<f32>,
    @location(3) @interpolate(flat) body: vec4<f32>,
    @location(4) @interpolate(flat) radii: vec4<f32>,
    @location(5) @interpolate(flat) drop: vec4<f32>,
    @location(6) @interpolate(flat) tint: vec4<f32>,
    @location(7) @interpolate(flat) optics: vec4<f32>,
    @location(8) @interpolate(flat) look: vec4<f32>,
    @location(9) @interpolate(flat) more: vec4<f32>,
    @location(10) @interpolate(flat) shift: vec4<f32>,
    @location(11) @interpolate(flat) copied: vec4<f32>,
    @location(12) @interpolate(flat) band: vec4<f32>,
}

@vertex
fn vs_lens(@builtin(vertex_index) vertex_id: u32, glass: Glass) -> GlassVarying {
    let position = mix(glass.area.xy, glass.area.zw, corner(vertex_id));
    let device = position / globals.viewport_size * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    return GlassVarying(vec4<f32>(device, 0.0, 1.0), glass.clip, glass.clip_radii, glass.body, glass.radii, glass.drop, glass.tint, glass.optics, glass.look, glass.more, glass.shift, glass.copied, glass.band);
}

// ── shape ───────────────────────────────────────────────────────────────

fn outline(p: vec2<f32>, g: GlassVarying) -> vec3<f32> {
    let body = rounded(p - g.body.xy, g.body.zw, g.radii);
    if (g.drop.z <= 0.0) {
        return body;
    }
    return join(body, rounded(p - g.drop.xy, g.drop.zw, vec4<f32>(g.more.w)), g.optics.z).xyz;
}

// What glass magnifies lies around the middle of the drop that `p` is in.
fn nearest_middle(p: vec2<f32>, g: GlassVarying) -> vec2<f32> {
    if (g.drop.z <= 0.0 || g.look.w == 1.0) {
        return g.body.xy;
    }
    let nearer = rounded(p - g.body.xy, g.body.zw, g.radii).x - rounded(p - g.drop.xy, g.drop.zw, vec4<f32>(g.more.w)).x;
    return mix(g.body.xy, g.drop.xy, smooth_ramp(0.5 + 0.5 * nearer / max(g.optics.z, 1.0)));
}

// ── clip ────────────────────────────────────────────────────────────────

fn smooth_ramp(t: f32) -> f32 {
    let x = saturate(t);
    return x * x * (3.0 - 2.0 * x);
}

fn edge_fade_alpha(position: vec2<f32>, fade_id: u32) -> f32 {
    var alpha = 1.0;
    var id = fade_id;
    for (var step = 0u; step < MAX_EDGE_FADES; step = step + 1u) {
        if (id == 0u || id >= MAX_EDGE_FADES) {
            break;
        }
        let entry = edge_fades.entries[id];
        let band = entry.band;
        let coord = select(position.x, position.y, band.y > 0.0 || band.w > 0.0);
        if (band.y != 0.0) {
            alpha *= smooth_ramp((coord - band.x) / abs(band.y));
        }
        if (band.w != 0.0) {
            alpha *= smooth_ramp((band.z - coord) / abs(band.w));
        }
        id = entry.parent_meta.x;
    }
    return alpha;
}

// How much of a pixel the glass covers.
fn coverage(p: vec2<f32>, d: f32, g: GlassVarying) -> f32 {
    let inside = saturate(0.5 - d) * saturate(0.5 - rounded(p - g.clip.xy, g.clip.zw, g.clip_radii).x);
    return inside * g.more.x * edge_fade_alpha(p, u32(g.shift.z));
}

// ── what is under it ────────────────────────────────────────────────────

fn under_at(p: vec2<f32>, blur: f32, g: GlassVarying) -> vec4<f32> {
    // A copy too narrow for the texels of a smaller size is read at one whose
    // texels fit, so none of its neighbour's get in.
    let extent = g.copied.zw - g.copied.xy;
    let level = min(blur, floor(log2(max(min(extent.x, extent.y), 1.0))));
    let keep = min(vec2<f32>(0.5 * exp2(ceil(level))), 0.5 * extent);
    let at = clamp(p + g.shift.xy, g.copied.xy + keep, g.copied.zw - keep);
    return textureSampleLevel(t_under, s_under, at / vec2<f32>(textureDimensions(t_under, 0)), level);
}

fn under(p: vec2<f32>, g: GlassVarying) -> vec4<f32> {
    let level = g.more.z;
    if (level <= 0.0) {
        return under_at(p, 0.0, g);
    }
    // Four turned taps hide the texels of the smaller copies.
    let r = exp2(level) * vec2<f32>(0.45, 0.2);
    return 0.25 * (under_at(p + r, level, g) + under_at(p - r, level, g) + under_at(p + vec2<f32>(-r.y, r.x), level, g) + under_at(p + vec2<f32>(r.y, -r.x), level, g));
}

// ── glass ───────────────────────────────────────────────────────────────

@fragment
fn fs_lens(g: GlassVarying) -> @location(0) vec4<f32> {
    let p = g.position.xy;
    let f = outline(p, g);
    let cover = coverage(p, f.x, g);
    if (cover <= 0.0) {
        discard;
    }
    let depth = max(-f.x, 0.0);
    let steep = slope(depth, g.optics.x);
    let middle = nearest_middle(p, g);
    let lies = middle + (p - middle) / g.look.w;
    var seen: vec4<f32>;
    if (steep > 0.0 && g.optics.y != 0.0) {
        // A pixel of the steep rim takes in several of what is under it, and
        // their colours part. The rim is clearer than the flat.
        let parts = g.optics.w > 0.0;
        let level = g.more.z * mix(0.5, 1.0, smooth_ramp(depth / g.optics.x));
        var sum = vec4<f32>(0.0);
        var weights = vec3<f32>(0.0);
        for (var i = 0u; i < RIM_LOOKS; i++) {
            let look = rim_look(i);
            let reach = look.x + g.optics.y * slope(depth + look.x, g.optics.x) * (1.0 + g.optics.w * look.y);
            let weight = hues(look.y, parts);
            sum += under_at(lies - f.yz * reach, level, g) * vec4<f32>(weight, 1.0);
            weights += weight;
        }
        seen = sum / vec4<f32>(weights, f32(RIM_LOOKS));
    } else {
        seen = under(lies, g);
    }
    // (Premultiplied: over a see-through part of the window only as much as
    // there is.)
    let through = seen.rgb / max(seen.a, 1e-3);
    seen = vec4<f32>(tone(through, through, g.band) * seen.a, seen.a);
    let glass = finish(seen, f.yz, depth, steep, g.tint, g.look.x, g.look.y, g.more.y);
    let beneath = textureLoad(t_under, vec2<i32>(floor(p + g.shift.xy)), 0);
    return mix(beneath, glass, cover);
}

// Where the frame can't be copied: the glass's colour and light alone,
// blended as usual.
@fragment
fn fs_plain(g: GlassVarying) -> @location(0) vec4<f32> {
    let p = g.position.xy;
    let f = outline(p, g);
    let depth = max(-f.x, 0.0);
    return finish(vec4<f32>(0.0), f.yz, depth, slope(depth, g.optics.x), g.tint, g.look.x, g.look.y, g.more.y) * coverage(p, f.x, g);
}

// ── softening ───────────────────────────────────────────────────────────

struct SoftVarying {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) keep: vec4<f32>,
}

// One copy, at half the size. `uv` is the same at every size.
@vertex
fn vs_soften(@builtin(vertex_index) vertex_id: u32, @location(0) uv: vec4<f32>) -> SoftVarying {
    // All of its last pixels, which half a copy may end in: the next size
    // and the glass read them too.
    let half_size = max(floor(vec2<f32>(textureDimensions(t_under, 0)) * 0.5), vec2<f32>(1.0));
    let end = ceil(uv.zw * half_size - 0.001) / half_size;
    let at = mix(uv.xy, end, corner(vertex_id));
    let inset = 0.5 / vec2<f32>(textureDimensions(t_under, 0));
    return SoftVarying(vec4<f32>(at * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0), at, vec4<f32>(uv.xy + inset, uv.zw - inset));
}

@fragment
fn fs_soften(in: SoftVarying) -> @location(0) vec4<f32> {
    let texel = 1.0 / vec2<f32>(textureDimensions(t_under, 0));
    var sum = vec4<f32>(0.0);
    for (var i = 0u; i < 4u; i++) {
        let side = corner(i) * 2.0 - 1.0;
        sum += textureSampleLevel(t_under, s_under, clamp(in.uv + side * texel, in.keep.xy, in.keep.zw), 0.0);
    }
    return sum * 0.25;
}
