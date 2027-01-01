// Mandara patch 35: what both kinds of glass share (`shaders_lens.wgsl`,
// `shaders_pane.wgsl`; this is put before either): shape, slope and light.
//
// Glass is flat in the middle and falls away along its rim like a quarter of
// a circle. Light through that slope is bent inwards: the rim shows what lies
// further in, squeezed, and mirrored at the very edge.

// Rec. 709.
const LUMA = vec3<f32>(0.2126, 0.7152, 0.0722);
// Towards the light: above, a little from the left.
const LIGHT = vec2<f32>(-0.42, -0.9075);
// Looks at what is behind the rim for each pixel of it. They are spread over
// what the pixel takes in, and over the colours that part there.
const RIM_LOOKS: u32 = 6u;

fn sq(v: f32) -> f32 {
    return v * v;
}

fn corner(vertex_id: u32) -> vec2<f32> {
    return vec2<f32>(f32(vertex_id & 1u), 0.5 * f32(vertex_id & 2u));
}

// Distance to a rounded rectangle's edge (negative inside) and the edge's
// outward normal. Radii: tl, tr, br, bl.
fn rounded(offset: vec2<f32>, half_size: vec2<f32>, radii: vec4<f32>) -> vec3<f32> {
    let left = offset.x < 0.0;
    let r = select(select(radii.z, radii.w, left), select(radii.y, radii.x, left), offset.y < 0.0);
    let side = select(vec2<f32>(1.0), vec2<f32>(-1.0), offset < vec2<f32>(0.0));
    let a = abs(offset) - half_size + vec2<f32>(r);
    if (a.x > 0.0 && a.y > 0.0) {
        let l = max(length(a), 1e-4);
        return vec3<f32>(l - r, a / l * side);
    }
    if (a.x > a.y) {
        return vec3<f32>(a.x - r, side.x, 0.0);
    }
    return vec3<f32>(a.y - r, 0.0, side.y);
}

// Two outlines as one, and how much of it is `a`'s: a round fillet where
// their edges face each other, nothing where they run along one another.
fn join(a: vec3<f32>, b: vec3<f32>, radius: f32) -> vec4<f32> {
    let nearer = select(vec4<f32>(b, 0.0), vec4<f32>(a, 1.0), a.x <= b.x);
    let k = radius * clamp(1.0 - dot(a.yz, b.yz), 0.0, 1.0);
    let reach = max(vec2<f32>(k - a.x, k - b.x), vec2<f32>(0.0));
    if (k < 0.01 || reach.x <= 0.0 || reach.y <= 0.0) {
        return nearer;
    }
    let l = length(reach);
    let n = (a.yz * reach.x + b.yz * reach.y) / l;
    return vec4<f32>(min(nearer.x, k - l), n / max(length(n), 1e-4), reach.x / (reach.x + reach.y));
}

// How steep the slope is `depth` in from the edge: 0 on the flat, 1 at the
// very rim.
fn slope(depth: f32, width: f32) -> f32 {
    let v = clamp(1.0 - depth / max(width, 0.01), 0.0, 0.998);
    return 1.0 - sqrt(1.0 - v * v);
}

// Look `i` of RIM_LOOKS at the rim: where in the pixel (-0.5 to 0.5, along
// the normal) and which way its colour parts from green (-1 to 1). The two
// run in different orders, or the rim would show stripes.
fn rim_look(i: u32) -> vec2<f32> {
    let count = f32(RIM_LOOKS);
    return vec2<f32>((f32(i) + 0.5) / count - 0.5, 2.0 * (f32((i * 5u + 2u) % RIM_LOOKS) + 0.5) / count - 1.0);
}

// What of each colour a look with this hue carries.
fn hues(hue: f32, parts: bool) -> vec3<f32> {
    if (!parts) {
        return vec3<f32>(1.0);
    }
    return vec3<f32>(saturate(hue * 1.5 + 0.25), 1.0 - abs(hue) * 0.8, saturate(0.25 - hue * 1.5));
}

// `y` as it is until it nears `limit`, which it never passes.
fn knee(y: f32, limit: f32, sharp: f32) -> f32 {
    return y / pow(1.0 + pow(y / limit, sharp), 1.0 / sharp);
}

// Keeps a colour as bright as it is, and holds only what labels could not be
// read on. `band`: the darkest and the brightest there is, how sharply it
// bends there, and the strength of the colour. What is held loses its own
// colour to the one `around` it: a highlight is light in the glass, not a gray
// stain on it.
fn tone(rgb: vec3<f32>, around: vec3<f32>, band: vec4<f32>) -> vec3<f32> {
    let y = min(dot(rgb, LUMA), 1.0);
    var to = y;
    if (band.y < 1.0) {
        to = knee(to, band.y, band.z);
    }
    if (band.x > 0.0) {
        to = 1.0 - knee(1.0 - to, 1.0 - band.x, band.z);
    }
    // A darker colour keeps its share of colour, a brighter one all of it.
    let wide = dot(around, LUMA);
    let own = (rgb - vec3<f32>(y)) * min(1.0, to / max(y, 1e-3));
    // (As strong as that colour would be at this lightness.)
    let near = (around - vec3<f32>(wide)) * clamp(1.25 * to / max(wide, 1e-3), 1.25, 2.5);
    let lost = saturate(1.6 * max(y - to, 0.0) / max(y, 1e-3) + 1.2 * max(to - y, 0.0) / max(1.0 - y, 1e-3));
    let shown = clamp(vec3<f32>(to) + mix(own, near, lost) * band.w, vec3<f32>(0.0), vec3<f32>(1.0));
    // A strong colour weighs more (or less) than its gray: what the eye sees
    // has to stay in the band too.
    var held = shown;
    if (band.y < 1.0) {
        held *= min(1.0, sqrt(luminance(vec3<f32>(band.y)) / max(luminance(shown), 1e-4)));
    }
    if (band.x > 0.0) {
        held = mix(held, vec3<f32>(1.0), whiter(held, band.x));
    }
    return held;
}

// WCAG's luminance, its curve as a polynomial.
fn luminance(rgb: vec3<f32>) -> f32 {
    return dot(rgb * (rgb * (rgb * 0.305306 + 0.6821711) + 0.0125229), LUMA);
}

// How much white makes `rgb` weigh as much as the gray `low`, each channel by
// its square (a little less than WCAG, so never short of it).
fn whiter(rgb: vec3<f32>, low: f32) -> f32 {
    let white = vec3<f32>(1.0) - rgb;
    let a = dot(white * white, LUMA);
    let b = dot(rgb * white, LUMA);
    let short = low * low - dot(rgb * rgb, LUMA);
    return saturate((sqrt(max(b * b + a * short, 0.0)) - b) / max(a, 1e-4));
}

fn over(top: vec3<f32>, alpha: f32, below: vec4<f32>) -> vec4<f32> {
    let a = saturate(alpha);
    return vec4<f32>(top * a, a) + below * (1.0 - a);
}

// The glass's own colour, the shade in its slope and the light on its rim,
// over `below` (premultiplied). `px`: device pixels per logical one.
fn finish(below: vec4<f32>, n: vec2<f32>, depth: f32, steep: f32, tint: vec4<f32>, light: f32, shade: f32, px: f32) -> vec4<f32> {
    let facing = dot(n, LIGHT);
    let near = saturate(facing);
    let far = saturate(-facing);
    // Coloured glass is lighter over light, and thinner where it slopes away.
    let y = dot(below.rgb, LUMA);
    let coloured = clamp(tint.rgb * (0.88 + 0.24 * y) + vec3<f32>(0.04 * y), vec3<f32>(0.0), vec3<f32>(1.0));
    var out = over(coloured, tint.a * (1.0 - 0.3 * steep), below);
    // A fine dark line where neither light falls, and shade under the lit
    // edge: what gives the slope its depth.
    let contour = exp(-sq(depth / (0.85 * px)));
    let under_edge = exp(-sq((depth - 4.0 * px) / (3.6 * px)));
    out = over(vec3<f32>(0.0), shade * (0.26 * contour * (1.0 - sq(facing)) + 0.07 * under_edge * near + 0.10 * steep * (1.0 - near)), out);
    // Light: a crisp line on the rim, where it faces the light and again
    // across from it, where the body gathers it, and a soft one inside.
    let line = exp(-sq((depth - 0.8 * px) / (0.62 * px)));
    let halo = exp(-depth / (3.4 * px));
    let lit = near * sqrt(near) + 0.8 * far * far;
    // It takes on a little of what the glass shows.
    let shown = out.rgb / max(out.a, 1e-3);
    let ray = mix(vec3<f32>(1.0), clamp(shown * 1.6 + vec3<f32>(0.1), vec3<f32>(0.0), vec3<f32>(1.0)), 0.3);
    return over(ray, light * (line * (0.14 + 0.72 * lit) + halo * (0.03 + 0.20 * lit)), out);
}
