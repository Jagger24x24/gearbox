// Turns a few noisy rays into even light: first from the pictures before, then from the neighbors.

// See `Uniform` in rays.rs.
struct Rays {
    corner: vec4<f32>,
    across: vec4<f32>,
    down: vec4<f32>,
    number: vec4<f32>,
    // From a place in this picture to the one before, and how far the eye moved since then.
    before: mat4x4<f32>,
    moved: vec4<f32>,
};

@group(0) @binding(0) var<uniform> rays: Rays;
@group(0) @binding(1) var light: texture_2d<f32>;
// The share of the sun, the depth, the normal, and how many pictures are in it.
@group(0) @binding(2) var sun: texture_2d<f32>;
@group(0) @binding(3) var light_before: texture_2d<f32>;
@group(0) @binding(4) var sun_before: texture_2d<f32>;
@group(0) @binding(5) var<uniform> stride: vec4<i32>;

// As in rays.wgsl.
const TRACED_EVERY: i32 = 2;
const MOST_LIGHT: f32 = 24.0;
const MOST_SUN: f32 = 12.0;
const NOTHING: f32 = 5000.0;

struct Out {
    @location(0) light: vec4<f32>,
    @location(1) sun: vec4<f32>,
};

@vertex
fn vs_all(@builtin(vertex_index) id: u32) -> @builtin(position) vec4<f32> {
    let at = vec2<f32>(f32(id & 1u), f32(id >> 1u));
    return vec4<f32>(at * 4.0 - 1.0, 0.0, 1.0);
}

fn last_pixel() -> vec2<i32> {
    return vec2<i32>(textureDimensions(sun)) - 1;
}

fn place(pixel: vec2<i32>, depth: f32) -> vec3<f32> {
    let share = (vec2<f32>(pixel * TRACED_EVERY) + 0.5) / rays.number.yz;
    return (rays.corner.xyz + rays.across.xyz * share.x + rays.down.xyz * share.y) * depth;
}

fn direction(number: f32) -> vec3<f32> {
    let flat = vec2<f32>(floor(number / 1024.0), number % 1024.0) / 1023.0 * 2.0 - 1.0;
    let up = 1.0 - abs(flat.x) - abs(flat.y);
    let below = max(-up, 0.0);
    return normalize(vec3<f32>(flat.x - select(-below, below, flat.x >= 0.0), up,
        flat.y - select(-below, below, flat.y >= 0.0)));
}

@fragment
fn fs_gather(@builtin(position) at: vec4<f32>) -> Out {
    let pixel = vec2<i32>(at.xy);
    let new_light = textureLoad(light, pixel, 0);
    let new_sun = textureLoad(sun, pixel, 0);
    var o: Out;
    o.light = new_light;
    o.sun = vec4<f32>(new_sun.rgb, 1.0);
    if (new_sun.g > NOTHING) {
        return o;
    }
    let here = place(pixel, new_sun.g);
    let clip = rays.before * vec4<f32>(here + rays.moved.xyz, 1.0);
    let size = vec2<f32>(textureDimensions(sun));
    let old = ((clip.xy / clip.w * vec2<f32>(0.5, -0.5) + 0.5) * rays.number.yz - 0.5) / f32(TRACED_EVERY);
    if (clip.w <= 0.0 || any(old < vec2<f32>(-0.5)) || any(old > size - 0.5)) {
        return o;
    }
    let corner = floor(old);
    let part = old - corner;
    let n = direction(new_sun.b);
    var old_light = vec4<f32>(0.0);
    var old_sun = vec2<f32>(0.0);
    var weights = 0.0;
    for (var k = 0; k < 4; k++) {
        let step = vec2<f32>(f32(k & 1), f32(k >> 1));
        let there = clamp(vec2<i32>(corner + step), vec2<i32>(0), last_pixel());
        let seen = textureLoad(sun_before, there, 0);
        let same = abs(seen.g - clip.w) < 0.02 + 0.04 * clip.w && dot(direction(seen.b), n) > 0.7;
        let weight = mix(1.0 - part.x, part.x, step.x) * mix(1.0 - part.y, part.y, step.y);
        if (same) {
            old_light += weight * textureLoad(light_before, there, 0);
            old_sun += weight * seen.ra;
            weights += weight;
        }
    }
    if (weights < 0.05 || !(old_light.a >= 0.0 && old_sun.x >= 0.0)) {
        return o;
    }
    old_light /= weights;
    old_sun /= weights;

    // What moved left its light behind, which the neighbors no longer have.
    var sum = vec4<f32>(0.0);
    var squares = vec4<f32>(0.0);
    var sun_sum = 0.0;
    var taken = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            // Every other pixel, to see farther with fewer.
            let there = clamp(pixel + vec2<i32>(x, y) * 2, vec2<i32>(0), last_pixel());
            let near = textureLoad(light, there, 0);
            sum += near;
            squares += near * near;
            sun_sum += textureLoad(sun, there, 0).r;
            taken += 1.0;
        }
    }
    let mean = sum / taken;
    let spread = sqrt(max(squares / taken - mean * mean, vec4<f32>(0.0)));
    old_light = clamp(old_light, mean - spread * 1.5, mean + spread * 1.5);
    let sun_mean = sun_sum / taken;
    let sun_spread = sqrt(max(sun_mean - sun_mean * sun_mean, 0.0)) * 0.8;
    let kept_sun = clamp(old_sun.x, sun_mean - sun_spread, sun_mean + sun_spread);

    let count = min(old_sun.y + 1.0, MOST_LIGHT);
    o.light = mix(old_light, new_light, 1.0 / count);
    o.sun.r = mix(kept_sun, new_sun.r, 1.0 / min(count, MOST_SUN));
    o.sun.a = count;
    return o;
}

// One step of a blur that keeps to a surface, with holes that grow with every step (Dammertz and others).
@fragment
fn fs_blur(@builtin(position) at: vec4<f32>) -> Out {
    let pixel = vec2<i32>(at.xy);
    let own_light = textureLoad(light, pixel, 0);
    let own_sun = textureLoad(sun, pixel, 0);
    var o: Out;
    o.light = own_light;
    o.sun = own_sun;
    if (own_sun.g > NOTHING) {
        return o;
    }
    let here = place(pixel, own_sun.g);
    let n = direction(own_sun.b);
    // Shadows are sharp next to what casts them, so only their finest noise goes.
    let blurs_sun = stride.x <= 2;
    var light_sum = own_light;
    var light_weights = 1.0;
    var sun_sum = own_sun.r;
    var sun_weights = 1.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            if (x == 0 && y == 0) {
                continue;
            }
            let there = pixel + vec2<i32>(x, y) * stride.x;
            if (any(there < vec2<i32>(0)) || any(there > last_pixel())) {
                continue;
            }
            let near_sun = textureLoad(sun, there, 0);
            let off = abs(dot(n, place(there, near_sun.g) - here));
            let turned = max(dot(direction(near_sun.b), n), 0.0);
            let corner = select(1.0, 0.7, x != 0 && y != 0);
            let weight = corner * exp(-off / (0.01 + 0.004 * own_sun.g)) * pow(turned, 16.0);
            light_sum += weight * textureLoad(light, there, 0);
            light_weights += weight;
            let sun_weight = weight * exp(-3.0 * abs(near_sun.r - own_sun.r));
            sun_sum += sun_weight * near_sun.r;
            sun_weights += sun_weight;
        }
    }
    o.light = light_sum / light_weights;
    if (blurs_sun) {
        o.sun.r = sun_sum / sun_weights;
    }
    return o;
}
