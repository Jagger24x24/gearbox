@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(1) var image_sampler: sampler;
@group(1) @binding(0) var mask: texture_2d<f32>;
@group(1) @binding(1) var mask_sampler: sampler;

const COVERAGE: u32 = 0u;
const PICTURE: u32 = 1u;
const PREMULTIPLIED: u32 = 3u;
const RECOLORED: u32 = 4u;

struct Corner {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) @interpolate(flat) paint: u32,
    @location(3) mask_uv: vec2<f32>,
};

@vertex
fn vs(
    @location(0) position: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) mask_uv: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(4) paint: u32,
) -> Corner {
    var out: Corner;
    out.clip = vec4<f32>(position, 0.0, 1.0);
    out.uv = uv;
    out.mask_uv = mask_uv;
    out.color = color;
    out.paint = paint;
    return out;
}

/// The game mixes its interface in screen colors, not in amounts of light.
fn screen_color(light: vec3<f32>) -> vec3<f32> {
    let curve = 1.055 * pow(max(light, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(curve, light * 12.92, light <= vec3<f32>(0.0031308));
}

@fragment
fn fs(in: Corner) -> @location(0) vec4<f32> {
    let texel = textureSample(image, image_sampler, in.uv);
    let shown = screen_color(textureSample(mask, mask_sampler, in.mask_uv).rgb).r;
    let color = painted(in, texel);
    return vec4<f32>(color.rgb, color.a * shown);
}

fn painted(in: Corner, texel: vec4<f32>) -> vec4<f32> {
    if (in.paint == COVERAGE) {
        return vec4<f32>(in.color.rgb, in.color.a * texel.r);
    }
    if (in.paint == PICTURE) {
        return in.color * vec4<f32>(screen_color(texel.rgb), texel.a);
    }
    if (in.paint == PREMULTIPLIED) {
        return in.color * vec4<f32>(screen_color(texel.rgb / max(texel.a, 0.001)), texel.a);
    }
    if (in.paint == RECOLORED) {
        let own = screen_color(texel.rgb);
        return in.color * vec4<f32>(vec3<f32>(max(own.r, max(own.g, own.b))), texel.a);
    }
    return vec4<f32>(in.color.rgb, in.color.a * texel.a);
}
