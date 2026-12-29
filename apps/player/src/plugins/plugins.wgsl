struct Vertex {
    @location(0) place: vec2<f32>,
    // Where the texture is read, or where the gradient's shape is.
    @location(1) at: vec2<f32>,
    @location(2) inner: vec4<f32>,
    @location(3) outer: vec4<f32>,
    // Half the size of a gradient's box, its corners' radius and its blur.
    @location(4) shape: vec4<f32>,
    // 0 is a picture, 1 is the outline of a letter, 2 is a gradient.
    @location(5) paint: u32,
}

struct Pixel {
    @builtin(position) position: vec4<f32>,
    @location(0) at: vec2<f32>,
    @location(1) @interpolate(flat) outer: vec4<f32>,
    @location(2) @interpolate(flat) shape: vec4<f32>,
    @location(3) @interpolate(flat) paint: u32,
    @location(4) inner: vec4<f32>,
}

@group(0) @binding(0) var picture: texture_2d<f32>;
@group(0) @binding(1) var smooth_sampler: sampler;

@vertex
fn vertex(corner: Vertex) -> Pixel {
    return Pixel(
        vec4(corner.place.x * 2.0 - 1.0, 1.0 - corner.place.y * 2.0, 0.0, 1.0),
        corner.at, corner.outer, corner.shape, corner.paint, corner.inner,
    );
}

@fragment
fn fragment(pixel: Pixel) -> @location(0) vec4<f32> {
    let texel = textureSampleLevel(picture, smooth_sampler, pixel.at, 0.0);
    var color = pixel.inner;
    if pixel.paint == 0u {
        color *= texel;
    } else if pixel.paint == 1u {
        color.a *= texel.r;
    } else {
        // How far the pixel is from the box with round corners.
        let side = abs(pixel.at) - (pixel.shape.xy - vec2(pixel.shape.z));
        let distance = min(max(side.x, side.y), 0.0) + length(max(side, vec2(0.0))) - pixel.shape.z;
        let part = clamp(distance / pixel.shape.w + 0.5, 0.0, 1.0);
        color = mix(color, pixel.outer, part);
    }
    return vec4(color.rgb * color.a, color.a);
}

// The finished layer, laid over the picture of the race.
@vertex
fn whole_vertex(@builtin(vertex_index) number: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2(f32((number << 1u) & 2u), f32(number & 2u));
    return vec4(corner * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn whole_fragment(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(picture, vec2<i32>(position.xy), 0);
}
