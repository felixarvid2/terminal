// Everything in the window is a rectangle: a filled shape, a glyph from one
// of the two atlases, a shadow or a wave. One draw call, back to front.

struct Screen { size: vec2<f32>, srgb: f32, pad: f32 };

@group(0) @binding(0) var<uniform> screen: Screen;
@group(0) @binding(1) var mask_atlas: texture_2d<f32>;
@group(0) @binding(2) var color_atlas: texture_2d<f32>;
@group(0) @binding(3) var linear: sampler;

struct In {
    @builtin(vertex_index) i: u32,
    @location(0) rect: vec4<f32>,
    @location(1) uv: vec4<f32>,
    @location(2) clip: vec4<f32>,
    @location(3) color: vec4<f32>,
    @location(4) border: vec4<f32>,
    @location(5) shape: vec2<f32>,
    @location(6) kind: u32,
};

struct Out {
    @builtin(position) position: vec4<f32>,
    @location(0) at: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) @interpolate(flat) size: vec2<f32>,
    @location(3) @interpolate(flat) color: vec4<f32>,
    @location(4) @interpolate(flat) border: vec4<f32>,
    @location(5) @interpolate(flat) shape: vec2<f32>,
    @location(6) @interpolate(flat) kind: u32,
    @location(7) pixel: vec2<f32>,
    @location(8) @interpolate(flat) clip: vec4<f32>,
};

@vertex
fn vs(in: In) -> Out {
    let corner = vec2<f32>(f32(in.i & 1u), f32(in.i >> 1u));
    let pixel = in.rect.xy + corner * in.rect.zw;
    var out: Out;
    out.position = vec4<f32>(pixel.x / screen.size.x * 2.0 - 1.0, 1.0 - pixel.y / screen.size.y * 2.0, 0.0, 1.0);
    out.at = corner * in.rect.zw;
    out.size = in.rect.zw;
    out.uv = in.uv.xy + corner * in.uv.zw;
    out.color = in.color;
    out.border = in.border;
    out.shape = in.shape;
    out.kind = in.kind;
    out.pixel = pixel;
    out.clip = in.clip;
    return out;
}

// Distance to a rounded rectangle, negative inside.
fn rounded(at: vec2<f32>, size: vec2<f32>, radius: f32) -> f32 {
    let q = abs(at - size * 0.5) - size * 0.5 + vec2<f32>(radius);
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - radius;
}

fn to_linear(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + 0.055) / 1.055, vec3<f32>(2.4)), c / 12.92, c <= vec3<f32>(0.04045));
}

fn paint(in: Out) -> vec4<f32> {
    let color = vec4<f32>(in.color.rgb * in.color.a, in.color.a);
    switch in.kind {
        case 1u: {
            let size = vec2<f32>(textureDimensions(mask_atlas));
            return color * textureSampleLevel(mask_atlas, linear, in.uv / size, 0.0).r;
        }
        case 2u: {
            let size = vec2<f32>(textureDimensions(color_atlas));
            return textureSampleLevel(color_atlas, linear, in.uv / size, 0.0) * in.color.a;
        }
        // A shadow: shape.x is the radius, shape.y how far it reaches.
        case 3u: {
            let d = rounded(in.at - vec2<f32>(in.shape.y), in.size - vec2<f32>(2.0 * in.shape.y), in.shape.x);
            let t = clamp(1.0 - d / in.shape.y, 0.0, 1.0);
            return color * t * t;
        }
        // A wavy line: shape.x is its thickness, shape.y the wave's length.
        case 4u: {
            let height = (in.size.y - in.shape.x) * 0.5;
            let phase = in.uv.x / in.shape.y * 6.2831853;
            let y = in.size.y * 0.5 + sin(phase) * height;
            let slope = cos(phase) * height * 6.2831853 / in.shape.y;
            let d = abs(in.at.y - y) / sqrt(1.0 + slope * slope) - in.shape.x * 0.5;
            return color * clamp(0.5 - d, 0.0, 1.0);
        }
        // The window's rounded corners: multiplies what is there (see gfx.rs).
        case 5u: {
            return vec4<f32>(clamp(0.5 - rounded(in.pixel, screen.size, in.shape.x), 0.0, 1.0));
        }
        default: {
            if in.shape.x <= 0.0 && in.shape.y <= 0.0 {
                return color;
            }
            let d = rounded(in.at, in.size, in.shape.x);
            let inside = clamp(0.5 - d, 0.0, 1.0);
            if in.shape.y <= 0.0 {
                return color * inside;
            }
            let border = vec4<f32>(in.border.rgb * in.border.a, in.border.a);
            let t = clamp(0.5 - (d + in.shape.y), 0.0, 1.0);
            return mix(border, color, t) * inside;
        }
    }
}

@fragment
fn fs(in: Out) -> @location(0) vec4<f32> {
    if any(in.pixel < in.clip.xy) || any(in.pixel >= in.clip.zw) {
        discard;
    }
    let c = paint(in);
    // Colours are blended as they are, like every other program does. A
    // surface that only comes as sRGB converts back what this undoes.
    if screen.srgb > 0.5 && c.a > 0.0 && in.kind != 5u {
        return vec4<f32>(to_linear(c.rgb / c.a) * c.a, c.a);
    }
    return c;
}
