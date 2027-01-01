// Mandara patch 35: panes (`gpui::PaneSprite`), the glass whole surfaces are
// made of: bars, panels, cards on a stage.
//
// A pane shows a picture that lies behind the surface (the wallpaper): in the
// flat middle hazy, at the rim bent and clearer. Its shapes join like drops,
// so a bar and the panel it opened are one piece.
//
// The picture comes with its own smaller sizes beside it (`gpui::pane_level`),
// so any softness is a few looks, and nothing is blurred while drawing. Its
// own uniform block, a texture and a sampler. Shape and light are in
// `shaders_glass.wgsl`.

const MAX_SHAPES: u32 = 16u;
const LEVELS: u32 = 7u;

struct Shape {
    // Centre and half size (device px).
    rect: vec4<f32>,
    // Corner radii (tl, tr, br, bl).
    radii: vec4<f32>,
    // Its own colour: straight RGB and how much of it covers.
    tint: vec4<f32>,
    // Opacity, unused ×3.
    look: vec4<f32>,
}

struct Pane {
    // Frame viewport (device px), 1 / the texture's size.
    viewport: vec4<f32>,
    // Content mask: origin, size; its corner radii (tl, tr, br, bl).
    clip: vec4<f32>,
    clip_radii: vec4<f32>,
    // Where the picture lies: origin, size (device px).
    area: vec4<f32>,
    // The picture's sizes: origin, size (texels).
    levels: array<vec4<f32>, LEVELS>,
    // What is beside the picture (alpha 0: its own edge goes on).
    outside: vec4<f32>,
    // Width of the slope, how far it bends, colour split, reach of the join.
    optics: vec4<f32>,
    // Light, shade, device px per logical px, unused.
    look: vec4<f32>,
    // The brightness it gives the picture (`tone`).
    band: vec4<f32>,
    // How much of the haze covers the clear picture, the size the clear one
    // is taken from, the size of the haze, unused.
    frost: vec4<f32>,
    // Shapes, bands, unused ×2.
    counts: vec4<u32>,
    shapes: array<Shape, MAX_SHAPES>,
    // Rectangles to draw (min, max; device px), which don't overlap.
    bands: array<vec4<f32>, 32>,
}

@group(0) @binding(0) var<uniform> u: Pane;
@group(0) @binding(1) var t_picture: texture_2d<f32>;
@group(0) @binding(2) var s_linear: sampler;

@vertex
fn vs_pane(@builtin(vertex_index) vertex_id: u32, @builtin(instance_index) band: u32) -> @builtin(position) vec4<f32> {
    let rect = u.bands[band];
    let position = mix(rect.xy, rect.zw, corner(vertex_id));
    let device = position / u.viewport.xy * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    return vec4<f32>(device, 0.0, 1.0);
}

// ── shape ───────────────────────────────────────────────────────────────

struct Field {
    // Distance to the edge (negative inside) and its outward normal.
    edge: vec3<f32>,
    tint: vec4<f32>,
    opacity: f32,
}

fn field(p: vec2<f32>) -> Field {
    let first = u.shapes[0];
    var f = Field(rounded(p - first.rect.xy, first.rect.zw, first.radii), first.tint, first.look.x);
    let count = min(u.counts.x, MAX_SHAPES);
    for (var i = 1u; i < count; i++) {
        let s = u.shapes[i];
        let joined = join(f.edge, rounded(p - s.rect.xy, s.rect.zw, s.radii), u.optics.w);
        f = Field(joined.xyz, mix(s.tint, f.tint, joined.w), mix(s.look.x, f.opacity, joined.w));
    }
    return f;
}

// ── picture ─────────────────────────────────────────────────────────────

fn place(p: vec2<f32>) -> vec2<f32> {
    return (p - u.area.xy) / u.area.zw;
}

// One of the picture's sizes at `at`, in its own texels.
fn texel(level: vec4<f32>, at: vec2<f32>) -> vec3<f32> {
    let inside = clamp(at, vec2<f32>(0.5), level.zw - vec2<f32>(0.5));
    return textureSampleLevel(t_picture, s_linear, (level.xy + inside) * u.viewport.zw, 0.0).rgb;
}

fn clear_look(uv: vec2<f32>) -> vec3<f32> {
    let low = u32(u.frost.y);
    let a = u.levels[low];
    let part = fract(u.frost.y);
    let sharp = texel(a, uv * a.zw);
    if (part == 0.0) {
        return sharp;
    }
    let b = u.levels[min(low + 1u, LEVELS - 1u)];
    return mix(sharp, texel(b, uv * b.zw), part);
}

// A size so small that its texels would show: a cubic spline through them,
// in four looks.
fn spline(level: vec4<f32>, uv: vec2<f32>) -> vec3<f32> {
    let at = uv * level.zw - 0.5;
    let base = floor(at);
    let t = at - base;
    let s = 1.0 - t;
    let w0 = s * s * s / 6.0;
    let w1 = 2.0 / 3.0 - t * t * (1.0 - 0.5 * t);
    let w3 = t * t * t / 6.0;
    let first = w0 + w1;
    let last = 1.0 - first;
    let a = base - 0.5 + w1 / first;
    let b = base + 1.5 + w3 / last;
    return (texel(level, a) * first.x + texel(level, vec2<f32>(b.x, a.y)) * last.x) * first.y
        + (texel(level, vec2<f32>(a.x, b.y)) * first.x + texel(level, b) * last.x) * last.y;
}

fn haze(uv: vec2<f32>) -> vec3<f32> {
    let low = u32(u.frost.z);
    let part = fract(u.frost.z);
    let soft = spline(u.levels[low], uv);
    if (part < 0.02) {
        return soft;
    }
    return mix(soft, spline(u.levels[min(low + 1u, LEVELS - 1u)], uv), part);
}

// ── glass ───────────────────────────────────────────────────────────────

@fragment
fn fs_pane(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let p = position.xy;
    let mask = rounded(p - (u.clip.xy + u.clip.zw * 0.5), u.clip.zw * 0.5, u.clip_radii);
    let f = field(p);
    let cover = saturate(0.5 - f.edge.x) * saturate(0.5 - mask.x) * f.opacity;
    if (cover <= 0.0) {
        return vec4<f32>(0.0);
    }
    let n = f.edge.yz;
    let depth = max(-f.edge.x, 0.0);
    let steep = slope(depth, u.optics.x);
    let bend = u.optics.y;
    var hazy = u.frost.x;
    var rgb = vec3<f32>(0.0);
    if (steep > 0.0 && bend != 0.0) {
        let parts = u.optics.z > 0.0;
        var weights = vec3<f32>(0.0);
        for (var i = 0u; i < RIM_LOOKS; i++) {
            let look = rim_look(i);
            let reach = look.x + bend * slope(depth + look.x, u.optics.x) * (1.0 + u.optics.z * look.y);
            let weight = hues(look.y, parts);
            rgb += clear_look(place(p - n * reach)) * weight;
            weights += weight;
        }
        rgb /= weights;
        // The rim of thick glass stays clearer than its body.
        let t = saturate(depth / u.optics.x);
        hazy *= mix(0.3, 1.0, t * t * (3.0 - 2.0 * t));
    } else if (hazy < 1.0) {
        rgb = clear_look(place(p));
    }
    if (hazy > 0.0) {
        // (Too soft to show the bend: it only leans with it.)
        rgb = mix(rgb, haze(place(p - n * bend * steep * 0.4)), hazy);
    }
    let uv = place(p);
    // (Only where something is held does its surroundings' colour show.)
    var around = rgb;
    if (u.band.x > 0.0 || u.band.y < 1.0) {
        around = spline(u.levels[LEVELS - 1u], uv);
    }
    if (any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0))) {
        rgb = mix(rgb, u.outside.rgb, u.outside.a);
        around = rgb;
    }
    let lit = finish(vec4<f32>(tone(rgb, around, u.band), 1.0), n, depth, steep, f.tint, u.look.x, u.look.y, u.look.z);
    // Half a step of noise, so slow gradients never band.
    let noise = fract(52.9829189 * fract(dot(floor(p), vec2<f32>(0.06711056, 0.00583715)))) - 0.5;
    return vec4<f32>(saturate(lit.rgb + noise / 255.0) * cover, cover);
}
