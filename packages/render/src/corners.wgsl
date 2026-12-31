// How much light reaches corners, from the depth of the picture alone: horizon-based ambient occlusion
// (Bavoil and Sainz), with the settings of the game.

struct Eye {
    // The place at depth 1 of the picture's top left corner, and the ways along its width and height.
    corner: vec4<f32>,
    across: vec4<f32>,
    down: vec4<f32>,
    // One divided by the depth is the first times the value in the depth buffer, plus the second.
    depth: vec4<f32>,
};

@group(0) @binding(0) var<uniform> eye: Eye;
@group(0) @binding(1) var raw_depth: texture_depth_multisampled_2d;
// The depth, or the share of the light and the depth.
@group(0) @binding(2) var seen: texture_2d<f32>;

// How far away things darken a corner, in metres.
const RADIUS: f32 = 1.5;
const BIAS: f32 = 0.1;
const FAR_STRENGTH: f32 = 1.0;
const NEAR_STRENGTH: f32 = 0.5;
const EXPONENT: f32 = 1.5;
const DIRECTIONS: i32 = 8;
const STEPS: i32 = 4;
const BLUR_RADIUS: i32 = 4;
// How much a difference of the depth matters to the blur.
const SHARPNESS: f32 = 40.0;
const NOTHING: f32 = 1e6;

@vertex
fn vs_all(@builtin(vertex_index) id: u32) -> @builtin(position) vec4<f32> {
    let at = vec2<f32>(f32(id & 1u), f32(id >> 1u));
    return vec4<f32>(at * 4.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_depth(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let nearness = eye.depth.x * textureLoad(raw_depth, vec2<i32>(at.xy), 0) + eye.depth.y;
    return vec4<f32>(select(1.0 / nearness, NOTHING, nearness < 1.0 / NOTHING), 0.0, 0.0, 0.0);
}

fn place(pixel: vec2<i32>) -> vec3<f32> {
    let size = vec2<i32>(textureDimensions(seen));
    let inside = clamp(pixel, vec2<i32>(0), size - 1);
    let share = (vec2<f32>(inside) + 0.5) / vec2<f32>(size);
    let ray = eye.corner.xyz + eye.across.xyz * share.x + eye.down.xyz * share.y;
    return ray * textureLoad(seen, inside, 0).r;
}

// The way to the neighbor that lies on the same surface.
fn shorter(a: vec3<f32>, b: vec3<f32>) -> vec3<f32> {
    return select(b, a, dot(a, a) < dot(b, b));
}

fn hidden_by(from_here: vec3<f32>, n: vec3<f32>) -> f32 {
    let squared = dot(from_here, from_here);
    let height = dot(n, from_here) * inverseSqrt(max(squared, 1e-8));
    return clamp(height - BIAS, 0.0, 1.0) * clamp(1.0 - squared / (RADIUS * RADIUS), 0.0, 1.0);
}

@fragment
fn fs_corners(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(at.xy);
    let depth = textureLoad(seen, pixel, 0).r;
    let height = f32(textureDimensions(seen).y);
    let radius = RADIUS * height / length(eye.down.xyz) / depth;
    if (radius < 1.0) {
        return vec4<f32>(1.0, depth, 0.0, 0.0);
    }
    let here = place(pixel);
    let right = shorter(place(pixel + vec2<i32>(1, 0)) - here, here - place(pixel - vec2<i32>(1, 0)));
    let below = shorter(place(pixel + vec2<i32>(0, 1)) - here, here - place(pixel - vec2<i32>(0, 1)));
    var n = normalize(cross(right, below));
    n = select(n, -n, dot(n, here) > 0.0);
    // Neighbors look in other directions, and the blur brings them together.
    let turn = f32((pixel.x * 5 + pixel.y * 3) & 15) / 16.0;
    let start = f32((pixel.x * 3 + pixel.y * 7) & 15) / 16.0;
    let step = radius / f32(STEPS + 1);
    var near = 0.0;
    var far = 0.0;
    for (var d = 0; d < DIRECTIONS; d++) {
        let angle = (f32(d) + turn) * 6.2831853 / f32(DIRECTIONS);
        let way = vec2<f32>(cos(angle), sin(angle));
        for (var s = 0; s < STEPS; s++) {
            let reach = 1.0 + (start + f32(s)) * step;
            let hidden = hidden_by(place(pixel + vec2<i32>(round(way * reach))) - here, n);
            if (s == 0) {
                near += hidden;
            } else {
                far += hidden;
            }
        }
    }
    let strength = 2.0 / (1.0 - BIAS) / f32(DIRECTIONS * STEPS);
    let hidden = (near * NEAR_STRENGTH + far * FAR_STRENGTH) * strength;
    return vec4<f32>(clamp(1.0 - hidden, 0.0, 1.0), depth, 0.0, 0.0);
}

// All of the light, with the depth.
@fragment
fn fs_open(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    return vec4<f32>(1.0, textureLoad(seen, vec2<i32>(at.xy), 0).r, 0.0, 0.0);
}

fn blurred(at: vec2<f32>, way: vec2<i32>) -> vec2<f32> {
    let pixel = vec2<i32>(at);
    let last = vec2<i32>(textureDimensions(seen)) - 1;
    let here = textureLoad(seen, pixel, 0).rg;
    var sum = here.r;
    var weights = 1.0;
    for (var side = -1; side <= 1; side += 2) {
        // Along a slope the depth changes evenly, which is no edge.
        let next = textureLoad(seen, clamp(pixel + side * way, vec2<i32>(0), last), 0).g;
        let slope = next - here.g;
        for (var k = 1; k <= BLUR_RADIUS; k++) {
            let there = textureLoad(seen, clamp(pixel + side * k * way, vec2<i32>(0), last), 0).rg;
            let off = (there.g - here.g - slope * f32(k)) / here.g * SHARPNESS;
            let weight = exp2(-f32(k * k) / 8.0 - off * off);
            sum += weight * there.r;
            weights += weight;
        }
    }
    return vec2<f32>(sum / weights, here.g);
}

@fragment
fn fs_blur_across(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    return vec4<f32>(blurred(at.xy, vec2<i32>(1, 0)), 0.0, 0.0);
}

@fragment
fn fs_blur_down(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let light = blurred(at.xy, vec2<i32>(0, 1));
    return vec4<f32>(pow(light.r, EXPONENT), light.g, 0.0, 0.0);
}
