// Draws a picture in another size: smaller for the small ones that rays look at, larger to fill the window.

@group(0) @binding(0) var picture: texture_2d<f32>;
@group(0) @binding(1) var linear: sampler;

struct At {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_all(@builtin(vertex_index) id: u32) -> At {
    let at = vec2<f32>(f32(id & 1u), f32(id >> 1u)) * 2.0;
    return At(vec4<f32>(at.x * 2.0 - 1.0, 1.0 - at.y * 2.0, 0.0, 1.0), at);
}

@fragment
fn fs_copy(i: At) -> @location(0) vec4<f32> {
    return textureSample(picture, linear, i.uv);
}
