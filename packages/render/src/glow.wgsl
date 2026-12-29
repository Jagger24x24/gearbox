// The glow around bright parts of the picture, which the film brings back to the screen.

@group(0) @binding(0) var picture: texture_2d<f32>;
@group(0) @binding(1) var linear: sampler;
@group(0) @binding(2) var glow: texture_2d<f32>;

// Only what is brighter than white glows, and a little of what is almost white.
const GLOWS_FROM: f32 = 0.95;
const STRENGTH: f32 = 0.16;

struct At {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_all(@builtin(vertex_index) id: u32) -> At {
    let at = vec2<f32>(f32(id & 1u), f32(id >> 1u)) * 2.0;
    return At(vec4<f32>(at.x * 2.0 - 1.0, 1.0 - at.y * 2.0, 0.0, 1.0), at);
}

fn four(uv: vec2<f32>, apart: f32) -> vec3<f32> {
    let texel = apart / vec2<f32>(textureDimensions(picture));
    return 0.25 * (textureSampleLevel(picture, linear, uv + texel * vec2<f32>(-1.0, -1.0), 0.0).rgb
        + textureSampleLevel(picture, linear, uv + texel * vec2<f32>(1.0, -1.0), 0.0).rgb
        + textureSampleLevel(picture, linear, uv + texel * vec2<f32>(-1.0, 1.0), 0.0).rgb
        + textureSampleLevel(picture, linear, uv + texel, 0.0).rgb);
}

@fragment
fn fs_bright(i: At) -> @location(0) vec4<f32> {
    return vec4<f32>(max(four(i.uv, 1.0) - GLOWS_FROM, vec3<f32>(0.0)), 1.0);
}

@fragment
fn fs_smaller(i: At) -> @location(0) vec4<f32> {
    return vec4<f32>(four(i.uv, 1.0), 1.0);
}

// Added to the next larger one.
@fragment
fn fs_larger(i: At) -> @location(0) vec4<f32> {
    return vec4<f32>(0.5 * (four(i.uv, 1.0) + four(i.uv, 0.5)), 1.0);
}

@fragment
fn fs_finish(i: At) -> @location(0) vec4<f32> {
    let sharp = textureLoad(picture, vec2<i32>(i.clip.xy), 0);
    let around = textureSampleLevel(glow, linear, i.uv, 0.0).rgb;
    return vec4<f32>(min(sharp.rgb + around * STRENGTH, vec3<f32>(1.0)), sharp.a);
}
