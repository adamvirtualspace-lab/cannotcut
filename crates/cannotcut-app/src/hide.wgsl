// What a shape that blurs, or shows in big pixels, what is under it needs: the picture so far
// averaged in cells, and that picture put into the window. The shape itself is drawn by
// `viewer.wgsl` from those cells.

struct Uniforms {
    // Where the frame is in the picture so far, in its pixels: left, top, width, height.
    frame: vec4<f32>,
    // xy: a cell's sides, in the same pixels. z: above zero when the picture gives linear light.
    // For putting it into the window, xy is where its corner goes there.
    cell: vec4<f32>,
}

@group(0) @binding(0) var<uniform> uniforms: Uniforms;
@group(0) @binding(1) var picture: texture_2d<f32>;

// One triangle over all of the target.
@vertex
fn everywhere(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
}

fn encoded(linear: vec3<f32>) -> vec3<f32> {
    let low = linear * 12.92;
    let high = 1.055 * pow(linear, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(high, low, linear <= vec3<f32>(0.0031308));
}

// At most this many samples each way in a cell.
const MOST: f32 = 32.0;

@fragment
fn average(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let size = vec2<f32>(textureDimensions(picture));
    let frame_end = uniforms.frame.xy + uniforms.frame.zw;
    // Only what is in the frame, and in sight.
    let low = max(uniforms.frame.xy, vec2<f32>(0.0));
    let high = max(min(frame_end, size), low);
    let start = uniforms.frame.xy + floor(position.xy) * uniforms.cell.xy;
    let first = clamp(start, low, high);
    let last = clamp(start + uniforms.cell.xy, low, high);
    let count = clamp(ceil(last - first), vec2<f32>(1.0), vec2<f32>(MOST));
    var sum = vec3<f32>(0.0);
    for (var row = 0.0; row < count.y; row += 1.0) {
        for (var column = 0.0; column < count.x; column += 1.0) {
            let at = first + (vec2<f32>(column, row) + 0.5) / count * (last - first);
            let pixel = clamp(at, vec2<f32>(0.0), size - 1.0);
            let color = textureLoad(picture, vec2<i32>(pixel), 0).rgb;
            sum += select(color, encoded(color), uniforms.cell.z > 0.0);
        }
    }
    return vec4<f32>(sum / (count.x * count.y), 1.0);
}

@fragment
fn put(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return vec4<f32>(textureLoad(picture, vec2<i32>(floor(position.xy) - uniforms.cell.xy), 0).rgb, 1.0);
}
