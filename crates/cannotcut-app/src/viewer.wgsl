// Draws one layer of the frame: a 4:2:0 picture, its luma and chroma in separate textures,
// turned into RGB here and laid over what is under it.

struct Uniforms {
    // Takes (Y, Cb, Cr, 1) as sampled to gamma-encoded RGB.
    to_rgb: mat4x4<f32>,
    // Where the picture's corners go in the frame (-1 to 1 across it, y up): a 2x2 matrix,
    // column by column.
    corner_columns: vec4<f32>,
    // xy: the offset after that. zw: the share of the viewer the frame covers once fitted.
    offset_and_frame: vec4<f32>,
    // x: how much of the layer is seen, 0 to 1. y: above zero when the target stores linear
    // light and encodes it again on write. z: above zero when what the picture leaves
    // see-through is to be seen anyway.
    opacity_and_target: vec4<f32>,
    // During a way in, the shape the layer shows in (see `Mask::seen`): x its number, 0 for
    // none; y how far it has grown; z its edge's softness; w the frame's width over its height.
    mask: vec4<f32>,
    // Its colour (see `Grade::uniforms`): contrast, the brightness's shift of luma, saturation,
    // and the shift of Cb.
    grade_color: vec4<f32>,
    // The shift of Cr, sharpening, vignette, and the blur's radius as a share of the height.
    grade_filters: vec4<f32>,
    // The picture's height over its width, and a pixel's width and height in texture units:
    // x, then y and z.
    picture: vec4<f32>,
    // xy: the way a one-way shape travels, in the frame's units. zw: where the frame's middle is
    // in the viewer (-1 to 1 across it, y up).
    mask_travel: vec4<f32>,
    // A colour (rgb) the layer's own go towards, and how far (a).
    wash: vec4<f32>,
    // Its shadows and lines (see `Style`), sizes as shares of the frame's height. The drop
    // shadow's colour (rgb) and opacity (a), none when off; then where it falls (xy, in the
    // frame's units), how much bigger it is (z) and how soft (w).
    shadow: vec4<f32>,
    shadow_shape: vec4<f32>,
    // The outline's and the inner line's colour and opacity.
    outline: vec4<f32>,
    inner_line: vec4<f32>,
    // The inner shadow's, as the drop shadow's.
    inner_shadow: vec4<f32>,
    inner_shadow_shape: vec4<f32>,
    // x: the outline's width; y: the inner line's; z: a distance field's pixel as a share of
    // the frame's height, 0 for a picture without one; w: a pixel of the viewer, the same way.
    widths: vec4<f32>,
    // xy: how far past its edges the layer is drawn, in the picture's units, to make room for
    // its shadows and lines; z: the frame's width over its height; w: above zero when it has
    // any.
    reach: vec4<f32>,
    // What works on RGB in its grade: see `finish`.
    grade_rgb: array<vec4<f32>, 47>,
    // A shape drawn here rather than read from a texture: xy, half its width and height in the
    // picture's pixels; z, above zero when there is one; w, how opaque its colour is.
    plate: vec4<f32>,
    // How round its corners are, clockwise from the top left (see `Plate::distance`).
    plate_round: vec4<f32>,
    // A shape that hides what is under it, whose cells' means `luma` then holds: x, 1 when they
    // run into each other, 2 for big pixels, 0 for no such shape; y, a cell's side as a share of
    // the frame's height; z, the frame's width over its height.
    hide: vec4<f32>,
    // Where in the picture (-1 to 1 across it, y up) is read what is seen at a point of it, for
    // one held steady: a 2x2 matrix, column by column, and an offset (xy); z is above zero when
    // it is bent too.
    steady_columns: vec4<f32>,
    steady_offset: vec4<f32>,
    // What is then taken off, for 17 places across and 10 down, two to each of these.
    bent: array<vec4<f32>, 85>,
}

@group(0) @binding(0) var<uniform> uniforms: Uniforms;
@group(0) @binding(1) var luma: texture_2d<f32>;
@group(0) @binding(2) var chroma: texture_2d<f32>;
@group(0) @binding(3) var smooth_sampler: sampler;
// How much of each pixel is seen: the picture's own size for words, one white texel otherwise.
@group(0) @binding(4) var alpha: texture_2d<f32>;

struct Corner {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    // Where in the frame, -1 to 1 across it, y up.
    @location(1) in_frame: vec2<f32>,
}

// Four corners of a triangle strip; the viewport is the viewer's area. A layer with shadows
// or lines is drawn past its edges, as far as they reach.
@vertex
fn vertex(@builtin(vertex_index) index: u32) -> Corner {
    let corner = vec2<f32>(f32(index & 1u), f32(index >> 1u));
    let across = (corner * 2.0 - 1.0) * (vec2<f32>(1.0) + uniforms.reach.xy);
    let columns = uniforms.corner_columns;
    let in_frame = vec2<f32>(columns.x, columns.y) * across.x
        + vec2<f32>(columns.z, columns.w) * across.y
        + uniforms.offset_and_frame.xy;
    var out: Corner;
    out.position = vec4<f32>(in_frame * uniforms.offset_and_frame.zw + uniforms.mask_travel.zw, 0.0, 1.0);
    out.uv = vec2<f32>((across.x + 1.0) / 2.0, (1.0 - across.y) / 2.0);
    out.in_frame = in_frame;
    return out;
}

// A point of the frame as shares of its height from its middle, steps across as long as up.
fn metric(p: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(p.x * uniforms.reach.z / 2.0, p.y / 2.0);
}

// The point of the picture (-1 to 1 across it, y up) placed at `p` of the frame.
fn picture_point(p: vec2<f32>) -> vec2<f32> {
    let c = uniforms.corner_columns;
    let determinant = c.x * c.w - c.z * c.y;
    let q = p - uniforms.offset_and_frame.xy;
    return vec2<f32>(c.w * q.x - c.z * q.y, c.x * q.y - c.y * q.x) / determinant;
}

fn placed(corner: vec2<f32>) -> vec2<f32> {
    let c = uniforms.corner_columns;
    return metric(vec2<f32>(c.x, c.y) * corner.x + vec2<f32>(c.z, c.w) * corner.y
        + uniforms.offset_and_frame.xy);
}

fn to_side(at: vec2<f32>, start: vec2<f32>, end: vec2<f32>) -> f32 {
    let along = end - start;
    let share = clamp(dot(at - start, along) / max(dot(along, along), 1e-12), 0.0, 1.0);
    return length(at - start - along * share);
}

// How far the point of the picture at `uv` is from the edge of the shape drawn on it, in the
// picture's pixels, negative inside: as `Plate::distance` works it.
fn plate_distance(uv: vec2<f32>) -> f32 {
    let at = (uv - 0.5) / uniforms.picture.yz;
    let half_size = uniforms.plate.xy;
    let round = uniforms.plate_round;
    let upper = select(round.y, round.x, at.x < 0.0);
    let lower = select(round.z, round.w, at.x < 0.0);
    let radius = select(lower, upper, at.y < 0.0) * min(half_size.x, half_size.y);
    let past = abs(at) - half_size + radius;
    return min(max(past.x, past.y), 0.0) + length(max(past, vec2<f32>(0.0))) - radius;
}

// How far `p` of the frame is from the edge of the layer's shape, in shares of the frame's
// height, negative inside: as `Shape::distance` works it for an export.
fn shape_distance(p: vec2<f32>) -> f32 {
    let a = placed(vec2<f32>(-1.0, -1.0));
    let b = placed(vec2<f32>(1.0, -1.0));
    let c = placed(vec2<f32>(1.0, 1.0));
    let d = placed(vec2<f32>(-1.0, 1.0));
    let at = metric(p);
    let nearest = min(min(to_side(at, a, b), to_side(at, b, c)), min(to_side(at, c, d), to_side(at, d, a)));
    let local = picture_point(p);
    let inside = abs(local.x) <= 1.0 && abs(local.y) <= 1.0;
    let rectangle = select(nearest, -nearest, inside);
    let field_pixel = uniforms.widths.z;
    if field_pixel <= 0.0 {
        return rectangle;
    }
    let uv = clamp(vec2<f32>((local.x + 1.0) / 2.0, (1.0 - local.y) / 2.0), vec2<f32>(0.0), vec2<f32>(1.0));
    var pixels = textureSampleLevel(alpha, smooth_sampler, uv, 0.0).g;
    if uniforms.plate.z > 0.0 {
        pixels = plate_distance(uv);
    }
    return max(pixels * field_pixel, rectangle);
}

// 0 below `low` to 1 above `high`, smoothly; a step where they meet.
fn soft(low: f32, high: f32, value: f32) -> f32 {
    if high <= low {
        return select(0.0, 1.0, value >= high);
    }
    return smoothstep(low, high, value);
}

// `color` at `amount` laid over `under`, both with their colour multiplied by how much is seen.
fn over(under: vec4<f32>, color: vec3<f32>, amount: f32) -> vec4<f32> {
    return vec4<f32>(color * amount + under.rgb * (1.0 - amount), amount + under.a * (1.0 - amount));
}

fn srgb_to_linear(encoded: vec3<f32>) -> vec3<f32> {
    let low = encoded / 12.92;
    let high = pow((encoded + 0.055) / 1.055, vec3<f32>(2.4));
    return select(high, low, encoded <= vec3<f32>(0.04045));
}

// What works on RGB in the clip's grade (see `Grade::rgb_uniforms` and `Grade::finish`): rows
// 0 and 1 the exposure, tones, hue (in turns) and vibrance; row 2 whether any of it, the bands,
// the wheels and the curves change the picture; rows 3 to 10 each band's hue, saturation and
// lightness; rows 11 to 13 how far lift, gamma and gain move red, green and blue; row 14 how
// many points each curve has; then each curve's points, eight rows each: where, to what, and
// the slope there.
fn linear_to_srgb(linear: vec3<f32>) -> vec3<f32> {
    let clamped = clamp(linear, vec3<f32>(0.0), vec3<f32>(1.0));
    let low = clamped * 12.92;
    let high = 1.055 * pow(clamped, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(high, low, clamped <= vec3<f32>(0.0031308));
}

fn luma709(color: vec3<f32>) -> f32 {
    return dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
}

fn hue_color(hue: f32) -> vec3<f32> {
    let at = fract(hue) * 6.0;
    return clamp(
        abs((vec3<f32>(at) + vec3<f32>(0.0, 4.0, 2.0)) % 6.0 - 3.0) - 1.0,
        vec3<f32>(0.0),
        vec3<f32>(1.0),
    );
}

fn to_hsl(color: vec3<f32>) -> vec3<f32> {
    let high = max(color.r, max(color.g, color.b));
    let low = min(color.r, min(color.g, color.b));
    let lightness = (high + low) / 2.0;
    let spread = high - low;
    if spread <= 1e-6 {
        return vec3<f32>(0.0, 0.0, lightness);
    }
    let saturation = min(spread / max(1.0 - abs(2.0 * lightness - 1.0), 1e-6), 1.0);
    var hue: f32;
    if high == color.r {
        let h = (color.g - color.b) / spread;
        hue = h - 6.0 * floor(h / 6.0);
    } else if high == color.g {
        hue = (color.b - color.r) / spread + 2.0;
    } else {
        hue = (color.r - color.g) / spread + 4.0;
    }
    return vec3<f32>(hue / 6.0, saturation, lightness);
}

fn from_hsl(hsl: vec3<f32>) -> vec3<f32> {
    let chroma = (1.0 - abs(2.0 * hsl.z - 1.0)) * hsl.y;
    return clamp((hue_color(hsl.x) - 0.5) * chroma + hsl.z, vec3<f32>(0.0), vec3<f32>(1.0));
}

fn smooth_rise(low: f32, high: f32, x: f32) -> f32 {
    let t = clamp((x - low) / (high - low), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

// What curve `index` makes of `value`, between its points, without overshooting.
fn curve_apply(index: i32, value: f32) -> f32 {
    let x = clamp(value, 0.0, 1.0);
    let count = i32(uniforms.grade_rgb[14][index]);
    let first = 15 + index * 8;
    var at = count - 2;
    for (var point = 0; point < count - 1; point++) {
        if x <= uniforms.grade_rgb[first + point + 1].x {
            at = point;
            break;
        }
    }
    let start = uniforms.grade_rgb[first + at];
    let end = uniforms.grade_rgb[first + at + 1];
    let width = max(end.x - start.x, 1e-6);
    let t = (x - start.x) / width;
    let t2 = t * t;
    let t3 = t2 * t;
    let made = (2.0 * t3 - 3.0 * t2 + 1.0) * start.y
        + (t3 - 2.0 * t2 + t) * width * start.z
        + (-2.0 * t3 + 3.0 * t2) * end.y
        + (t3 - t2) * width * end.z;
    return clamp(made, 0.0, 1.0);
}

fn finish(rgb: vec3<f32>) -> vec3<f32> {
    let g = uniforms.grade_rgb[0];
    let h = uniforms.grade_rgb[1];
    let flags = uniforms.grade_rgb[2];
    var color = clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    if g.x != 0.0 {
        color = linear_to_srgb(srgb_to_linear(color) * exp2(g.x));
    }
    if any(vec4<f32>(g.y, g.z, g.w, h.x) != vec4<f32>(0.0)) || h.y != 0.0 {
        let l = clamp(luma709(color), 0.0, 1.0);
        let weights = array<f32, 5>(
            1.0 - smooth_rise(0.0, 0.5, l),
            1.0 - min(abs(l - 0.5) * 2.0, 1.0),
            smooth_rise(0.5, 1.0, l),
            smooth_rise(0.75, 1.0, l),
            1.0 - smooth_rise(0.0, 0.25, l),
        );
        let shift = (g.y * weights[0] + g.z * weights[1] + g.w * weights[2] + h.x * weights[3]
            + h.y * weights[4]) * 0.25;
        color = clamp(color + shift, vec3<f32>(0.0), vec3<f32>(1.0));
    }
    if h.z != 0.0 || h.w != 0.0 || flags.y > 0.5 {
        var hsl = to_hsl(color);
        let original = hsl.y;
        hsl.x += h.z;
        hsl.y = clamp(hsl.y + h.w * hsl.y * (1.0 - hsl.y) * 2.0, 0.0, 1.0);
        if flags.y > 0.5 {
            var hues = array<f32, 9>(
                0.0, 30.0 / 360.0, 60.0 / 360.0, 120.0 / 360.0, 180.0 / 360.0, 240.0 / 360.0,
                270.0 / 360.0, 300.0 / 360.0, 1.0,
            );
            let hue = fract(hsl.x);
            var turn = 0.0;
            var stronger = 0.0;
            var lighter = 0.0;
            for (var band = 0; band < 8; band++) {
                let start = hues[band];
                let end = hues[band + 1];
                if hue >= start && hue < end {
                    let share = (hue - start) / (end - start);
                    let next = (band + 1) % 8;
                    let here = uniforms.grade_rgb[3 + band];
                    let there = uniforms.grade_rgb[3 + next];
                    turn = here.x * (1.0 - share) + there.x * share;
                    stronger = here.y * (1.0 - share) + there.y * share;
                    lighter = here.z * (1.0 - share) + there.z * share;
                }
            }
            hsl.x += turn * 30.0 / 360.0;
            hsl.y = clamp(hsl.y * (1.0 + stronger), 0.0, 1.0);
            hsl.z = clamp(hsl.z + lighter * 0.3 * original, 0.0, 1.0);
        }
        color = from_hsl(vec3<f32>(fract(hsl.x), hsl.y, hsl.z));
    }
    if flags.z > 0.5 {
        let lift = uniforms.grade_rgb[11].rgb;
        let gamma = uniforms.grade_rgb[12].rgb;
        let gain = uniforms.grade_rgb[13].rgb;
        color = color + lift * (1.0 - color);
        color = color * (1.0 + gain);
        color = pow(clamp(color, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0 / (1.0 + gamma));
    }
    if flags.w > 0.5 {
        color = vec3<f32>(
            curve_apply(1, curve_apply(0, color.r)),
            curve_apply(2, curve_apply(0, color.g)),
            curve_apply(3, curve_apply(0, color.b)),
        );
    }
    return clamp(color, vec3<f32>(0.0), vec3<f32>(1.0));
}

fn bent_at(place: i32) -> vec2<f32> {
    let two = uniforms.bent[place / 2];
    return select(two.xy, two.zw, place % 2 == 1);
}

// Where in the picture is read what is seen at `uv` of it.
fn steadied(uv: vec2<f32>) -> vec2<f32> {
    let at = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let columns = uniforms.steady_columns;
    var to = columns.xy * at.x + columns.zw * at.y + uniforms.steady_offset.xy;
    if uniforms.steady_offset.z > 0.5 {
        let last = vec2<f32>(16.0, 9.0);
        let place = clamp(vec2<f32>(to.x + 1.0, 1.0 - to.y) / 2.0 * last, vec2<f32>(0.0), last);
        let corner = min(floor(place), last - 1.0);
        let share = place - corner;
        let first = i32(corner.y) * 17 + i32(corner.x);
        let upper = mix(bent_at(first), bent_at(first + 1), share.x);
        let lower = mix(bent_at(first + 17), bent_at(first + 18), share.x);
        to -= mix(upper, lower, share.y);
    }
    return vec2<f32>((to.x + 1.0) / 2.0, (1.0 - to.y) / 2.0);
}

// Luma and chroma at `uv`, as stored.
fn yuv_at(seen: vec2<f32>) -> vec3<f32> {
    let uv = steadied(seen);
    let y = textureSampleLevel(luma, smooth_sampler, uv, 0.0).r;
    let cb_cr = textureSampleLevel(chroma, smooth_sampler, uv, 0.0).rg;
    return vec3<f32>(y, cb_cr);
}

const TAU: f32 = 6.2831853;

// The picture's own colours with the clip's colour and filters applied, as `Grade` and
// `FilmPicture::adjust` work them for an export: blur, sharpen, colour, vignette.
fn graded(uv: vec2<f32>) -> vec3<f32> {
    var yuv = yuv_at(uv);
    let filters = uniforms.grade_filters;
    if filters.w > 0.0 {
        // Soft: the middle and two rings round it, taken together.
        let reach = vec2<f32>(filters.w * uniforms.picture.x, filters.w);
        var sum = yuv;
        for (var i = 0; i < 8; i++) {
            let angle = f32(i) * TAU / 8.0;
            sum += yuv_at(uv + reach * vec2<f32>(cos(angle), sin(angle)));
            let between = angle + TAU / 16.0;
            sum += yuv_at(uv + 0.5 * reach * vec2<f32>(cos(between), sin(between)));
        }
        yuv = sum / 17.0;
    }
    if filters.y > 0.0 {
        let step = uniforms.picture.yz;
        let around = (yuv_at(uv + vec2<f32>(step.x, 0.0)).x + yuv_at(uv - vec2<f32>(step.x, 0.0)).x
            + yuv_at(uv + vec2<f32>(0.0, step.y)).x + yuv_at(uv - vec2<f32>(0.0, step.y)).x) / 4.0;
        yuv.x = clamp(yuv.x + filters.y * (yuv.x - around), 0.0, 1.0);
    }
    let color = uniforms.grade_color;
    let y = clamp((yuv.x - 0.5) * color.x + 0.5 + color.y, 0.0, 1.0);
    var chroma = (yuv.yz - 0.5) * color.z + vec2<f32>(color.w, filters.x);
    chroma = clamp(chroma + 0.5, vec2<f32>(0.0), vec2<f32>(1.0)) - 0.5;
    // Darker towards the corners: across the picture, -1 to 1 each way.
    var kept = 1.0;
    if filters.z > 0.0 {
        let out = length(uv * 2.0 - 1.0);
        kept = 1.0 - filters.z * smoothstep(0.35, 1.35, out);
    }
    return vec3<f32>(y * kept, chroma * kept + 0.5);
}

// How much of the layer the point `p` of the frame shows during a way in, 0 to 1: as
// `Mask::seen` works it for an export.
fn mask_seen(p: vec2<f32>) -> f32 {
    let mask = uniforms.mask;
    let shape = i32(mask.x + 0.5);
    if shape == 0 {
        return 1.0;
    }
    let aspect = mask.w;
    let along = dot(uniforms.mask_travel.xy, p);
    var reached = 0.0;
    switch shape {
        case 1: { reached = (along + 1.0) / 2.0; }
        case 2: { reached = length(vec2<f32>(p.x * aspect, p.y)) / length(vec2<f32>(aspect, 1.0)); }
        case 3: {
            let angle = atan2(p.x * aspect, p.y);
            reached = select(angle, angle + TAU, angle < 0.0) / TAU;
        }
        case 4: { reached = fract((along + 1.0) / 2.0 * 8.0); }
        case 5: { reached = (abs(p.x) + abs(p.y)) / 2.0; }
        case 6: { reached = abs(along); }
        default: {}
    }
    let soft = max(mask.z, 0.001);
    return clamp((mask.y * (1.0 + soft) - reached) / soft, 0.0, 1.0);
}

// The layer with its shadows and lines round it, in gamma-encoded RGB, and how much of it is
// seen there before its opacity: as `paint_style` works it for an export.
fn styled(p: vec2<f32>, uv: vec2<f32>, body: vec3<f32>, texture_seen: f32) -> vec4<f32> {
    let pixel = uniforms.widths.w;
    let here = shape_distance(p);
    // How much of the shape covers this point, its edge a pixel wide.
    let covered = clamp(0.5 - here / pixel, 0.0, 1.0);
    var made = vec4<f32>(0.0);
    let shadow = uniforms.shadow;
    if shadow.a > 0.0 {
        let shape = uniforms.shadow_shape;
        let away = shape_distance(p - shape.xy);
        let solid = 1.0 - soft(shape.z - shape.w / 2.0, shape.z + shape.w / 2.0 + pixel, away);
        made = over(made, shadow.rgb, shadow.a * solid);
    }
    let outline = uniforms.outline;
    if outline.a > 0.0 {
        let width = uniforms.widths.x;
        let within = 1.0 - soft(width - pixel / 2.0, width + pixel / 2.0, here);
        made = over(made, outline.rgb, outline.a * within * (1.0 - covered));
    }
    let inside_rectangle = all(uv >= vec2<f32>(0.0)) && all(uv <= vec2<f32>(1.0));
    let body_seen = select(0.0, texture_seen, inside_rectangle)
        * select(covered, 1.0, uniforms.widths.z > 0.0);
    made = over(made, body, body_seen);
    let inner_shadow = uniforms.inner_shadow;
    if inner_shadow.a > 0.0 {
        let shape = uniforms.inner_shadow_shape;
        let moved = shape_distance(p - shape.xy);
        let dark = soft(-shape.z - shape.w / 2.0, -shape.z + shape.w / 2.0 + pixel, moved);
        made = over(made, inner_shadow.rgb, inner_shadow.a * dark * covered);
    }
    let inner_line = uniforms.inner_line;
    if inner_line.a > 0.0 {
        let width = uniforms.widths.y;
        let near = soft(-width - pixel / 2.0, -width + pixel / 2.0, here);
        made = over(made, inner_line.rgb, inner_line.a * near * covered);
    }
    if made.a <= 0.0 {
        return vec4<f32>(0.0);
    }
    return vec4<f32>(made.rgb / made.a, made.a);
}

// How much of each of four cells in a row makes up a point between the middle two.
fn spline(share: f32) -> vec4<f32> {
    let rest = 1.0 - share;
    return vec4<f32>(
        rest * rest * rest,
        3.0 * share * share * share - 6.0 * share * share + 4.0,
        3.0 * rest * rest * rest - 6.0 * rest * rest + 4.0,
        share * share * share,
    ) / 6.0;
}

// What is under the point `p` of the frame, hidden: as `FilmPicture::hide` works it for an
// export.
fn hidden(p: vec2<f32>) -> vec3<f32> {
    let cells = vec2<f32>((p.x + 1.0) / 2.0 * uniforms.hide.z, (1.0 - p.y) / 2.0) / uniforms.hide.y;
    let last = vec2<i32>(textureDimensions(luma)) - 1;
    if uniforms.hide.x > 1.5 {
        return textureLoad(luma, clamp(vec2<i32>(floor(cells)), vec2<i32>(0), last), 0).rgb;
    }
    let before = floor(cells - 0.5);
    let share = cells - 0.5 - before;
    var across = spline(share.x);
    var down = spline(share.y);
    var sum = vec3<f32>(0.0);
    for (var row = 0; row < 4; row++) {
        for (var column = 0; column < 4; column++) {
            let cell = clamp(vec2<i32>(before) + vec2<i32>(column - 1, row - 1), vec2<i32>(0), last);
            sum += textureLoad(luma, cell, 0).rgb * across[column] * down[row];
        }
    }
    return sum;
}

@fragment
fn fragment(in: Corner) -> @location(0) vec4<f32> {
    // Sampled first: a texture is only sampled where every fragment around still runs.
    let uv = clamp(in.uv, vec2<f32>(0.0), vec2<f32>(1.0));
    let yuv = graded(uv);
    var sampled_seen = textureSampleLevel(alpha, smooth_sampler, steadied(uv), 0.0).r;
    // A pixel of the viewer in the picture's: a drawn shape's edge is as wide.
    let edge = max(length(fwidth(in.uv) / uniforms.picture.yz) * 0.7071, 1e-4);
    if uniforms.plate.z > 0.0 {
        sampled_seen = clamp(0.5 - plate_distance(uv) / edge, 0.0, 1.0) * uniforms.plate.w;
    }
    let texture_seen = select(sampled_seen, 1.0, uniforms.opacity_and_target.z > 0.0);
    var rgb = (uniforms.to_rgb * vec4<f32>(yuv, 1.0)).rgb;
    rgb = clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    if uniforms.grade_rgb[2].x > 0.5 {
        rgb = finish(rgb);
    }
    if uniforms.hide.x > 0.5 {
        rgb = hidden(in.in_frame);
    }
    var seen = texture_seen;
    if uniforms.reach.w > 0.0 {
        let made = styled(in.in_frame, in.uv, rgb, texture_seen);
        rgb = made.rgb;
        seen = made.a;
    }
    seen *= mask_seen(in.in_frame);
    if seen <= 0.0 {
        discard;
    }
    rgb = mix(rgb, uniforms.wash.rgb, uniforms.wash.a);
    if uniforms.opacity_and_target.y > 0.0 {
        rgb = srgb_to_linear(rgb);
    }
    return vec4<f32>(rgb, uniforms.opacity_and_target.x * seen);
}
