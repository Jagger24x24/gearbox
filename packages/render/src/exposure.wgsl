// Measures the finished picture as the game does, and moves the exposure towards what the mood wants.

struct Exposure {
    value: f32,
    // Whether a picture was measured before.
    started: f32,
};

struct Curve {
    // Pairs of average light and wanted brightness. The unused ones at the end repeat the last.
    keys: array<vec4<f32>, 16>,
    // The least and the most exposure, then how much of the way to go now.
    limits: vec4<f32>,
};

@group(0) @binding(0) var picture: texture_multisampled_2d<f32>;
@group(0) @binding(1) var<storage, read_write> exposure: Exposure;
@group(0) @binding(2) var<uniform> curve: Curve;

const GRID: vec2<i32> = vec2<i32>(64, 36);
const DARKEST: f32 = 1e-4;

// The light that `develop` in scene.wgsl turned into this color.
fn undevelop(color: vec3<f32>) -> vec3<f32> {
    let y = min(color, vec3<f32>(0.9999)) / 3.307 + 0.02 / 0.3;
    let a = 0.19 * (1.0 - y);
    let b = 0.055 - 0.5 * y;
    let c = 0.015 - 0.225 * y;
    return max((-b + sqrt(max(b * b - 4.0 * a * c, vec3<f32>(0.0)))) / (2.0 * a), vec3<f32>(0.0));
}

fn wanted_brightness(light: f32) -> f32 {
    var before = curve.keys[0];
    for (var k = 1; k < 16; k++) {
        let after = curve.keys[k];
        if (light < after.x) {
            return mix(before.y, after.y, clamp((light - before.x) / max(after.x - before.x, 1e-6), 0.0, 1.0));
        }
        before = after;
    }
    return before.y;
}

@compute @workgroup_size(1)
fn measure() {
    let size = vec2<i32>(textureDimensions(picture));
    var sum = 0.0;
    for (var y = 0; y < GRID.y; y++) {
        for (var x = 0; x < GRID.x; x++) {
            let at = (vec2<i32>(x, y) * 2 + 1) * size / (GRID * 2);
            let light = undevelop(min(textureLoad(picture, at, 0).rgb, vec3<f32>(1.0))) / exposure.value;
            sum += log2(max(dot(light, vec3<f32>(0.2126, 0.7152, 0.0722)), DARKEST));
        }
    }
    // An average of logarithms, on which small bright parts have little weight.
    let light = exp2(sum / f32(GRID.x * GRID.y));
    let wanted = clamp(wanted_brightness(light) / light, curve.limits.x, curve.limits.y);
    let share = select(1.0, curve.limits.z, exposure.started > 0.5);
    exposure.value = mix(exposure.value, wanted, share);
    exposure.started = 1.0;
}
