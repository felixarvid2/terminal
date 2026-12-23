// Everything in the window is a rectangle: a filled shape, a glyph from one
// of the two atlases, a shadow or a wave. The terminals' cells have shaders
// of their own further down.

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
};

@vertex
fn vs(in: In) -> Out {
    let pixel = clipped(in);
    var out: Out;
    out.position = in_window(pixel);
    out.at = pixel - in.rect.xy;
    out.size = in.rect.zw;
    out.uv = in.uv.xy + out.at / in.rect.zw * in.uv.zw;
    out.color = in.color;
    out.border = in.border;
    out.shape = in.shape;
    out.kind = in.kind;
    out.pixel = pixel;
    return out;
}

fn in_window(pixel: vec2<f32>) -> vec4<f32> {
    return vec4<f32>(pixel.x / screen.size.x * 2.0 - 1.0, 1.0 - pixel.y / screen.size.y * 2.0, 0.0, 1.0);
}

// The rectangle's corner, or that of the part of it that may be seen.
fn clipped(in: In) -> vec2<f32> {
    let corner = vec2<f32>(f32(in.i & 1u), f32(in.i >> 1u));
    return clamp(in.rect.xy + corner * in.rect.zw, in.clip.xy, max(in.clip.xy, in.clip.zw));
}

// Large even areas: the same as above with much less to do for each pixel.
struct Flat { @builtin(position) position: vec4<f32>, @location(0) @interpolate(flat) color: vec4<f32> };

@vertex
fn vs_flat(in: In) -> Flat {
    return Flat(in_window(clipped(in)), vec4<f32>(in.color.rgb * in.color.a, in.color.a));
}

@fragment
fn fs_flat(in: Flat) -> @location(0) vec4<f32> {
    return shown(in.color);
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
    let c = paint(in);
    // Colours are blended as they are, like every other program does. A
    // surface that only comes as sRGB converts back what this undoes.
    if in.kind == 5u {
        return c;
    }
    return shown(c);
}

fn shown(c: vec4<f32>) -> vec4<f32> {
    if screen.srgb > 0.5 && c.a > 0.0 {
        return vec4<f32>(to_linear(c.rgb / c.a) * c.a, c.a);
    }
    return c;
}

// A terminal: where it is, how large its cells are, its scale, the slot of
// its uppermost row, and how many there are.
struct Place { origin: vec2<f32>, cell: vec2<f32>, scale: f32, first: f32, rows: f32 };

@group(1) @binding(0) var<uniform> place: Place;

struct Cell {
    @builtin(vertex_index) i: u32,
    @location(0) at: vec2<u32>,
    @location(1) uv: vec4<u32>,
    @location(2) offset: vec2<i32>,
    @location(3) fg: vec4<f32>,
    @location(4) bg: vec4<f32>,
    @location(5) kind: u32,
};

struct CellOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) color: vec4<f32>,
    @location(2) @interpolate(flat) kind: u32,
};

fn on_screen(p: vec2<f32>) -> vec4<f32> {
    return in_window(place.origin + p * place.scale);
}

fn cell_corner(at: vec2<u32>) -> vec2<f32> {
    let rows = u32(place.rows);
    return vec2<f32>(f32(at.x), f32((at.y + rows - u32(place.first)) % rows)) * place.cell;
}

@vertex
fn cell_back(in: Cell) -> CellOut {
    let corner = vec2<f32>(f32(in.i & 1u), f32(in.i >> 1u));
    var out: CellOut;
    // Nothing to see: no size.
    let size = select(vec2<f32>(0.0), place.cell, in.bg.a > 0.0);
    out.position = on_screen(cell_corner(in.at) + corner * size);
    out.color = vec4<f32>(in.bg.rgb * in.bg.a, in.bg.a);
    return out;
}

@fragment
fn fs_back(in: CellOut) -> @location(0) vec4<f32> {
    return shown(in.color);
}

@vertex
fn cell_glyph(in: Cell) -> CellOut {
    let corner = vec2<f32>(f32(in.i & 1u), f32(in.i >> 1u));
    let size = select(vec2<f32>(0.0), vec2<f32>(in.uv.zw), in.kind != 0u);
    var out: CellOut;
    out.position = on_screen(cell_corner(in.at) + vec2<f32>(in.offset) + corner * size);
    out.uv = vec2<f32>(in.uv.xy) + corner * size;
    out.color = vec4<f32>(in.fg.rgb * in.fg.a, in.fg.a);
    out.kind = in.kind;
    return out;
}

@fragment
fn fs_glyph(in: CellOut) -> @location(0) vec4<f32> {
    if in.kind == 2u {
        let size = vec2<f32>(textureDimensions(color_atlas));
        return shown(textureSampleLevel(color_atlas, linear, in.uv / size, 0.0) * in.color.a);
    }
    let size = vec2<f32>(textureDimensions(mask_atlas));
    return shown(in.color * textureSampleLevel(mask_atlas, linear, in.uv / size, 0.0).r);
}

// The whole window, in one triangle.
@vertex
fn vs_all(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_nothing() -> @location(0) vec4<f32> {
    return vec4<f32>(0.0);
}

@group(1) @binding(0) var picture: texture_2d<f32>;

@fragment
fn fs_picture(in: Out) -> @location(0) vec4<f32> {
    return shown(textureSample(picture, linear, in.uv) * in.color.a);
}

@fragment
fn fs_copy(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(picture, vec2<i32>(at.xy), 0);
}
