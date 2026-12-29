// Browsers refuse slopes and textures that only some pixels ask for. Here the others never use them.
diagnostic(off, derivative_uniformity);

struct Globals {
    view_proj: mat4x4<f32>,
    inverse_vp: mat4x4<f32>,
    eye: vec4<f32>,
    light: vec4<f32>,
    fog: vec4<f32>,
    sky: vec4<f32>,
    origin: vec4<f32>,
};

struct Inst {
    m: mat4x4<f32>,
    tint: vec4<f32>,
    // The corner and the size of its patch in the lightmap.
    light: vec4<f32>,
};

@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var<storage, read> store: array<Inst>;
@group(0) @binding(2) var<storage, read> ids: array<u32>;
// The share of the light around that reaches what is in the picture, and its depth. See corners.wgsl.
@group(0) @binding(3) var corners: texture_2d<f32>;
// The picture before there is water in it.
@group(0) @binding(4) var below_water: texture_2d<f32>;
@group(0) @binding(5) var<storage, read> trodden: array<u32>;
@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;
// How rough a surface is, and how metallic.
@group(1) @binding(2) var surface: texture_2d<f32>;
// How far its bumps lean along the picture, and up it.
@group(1) @binding(3) var bumps: texture_2d<f32>;
// What lies over the world and shades a surface, such as the stripes of mown grass. Then how often it
// repeats in a metre along each axis as it is turned, and how far it is moved.
@group(1) @binding(4) var pattern: texture_2d<f32>;
@group(1) @binding(5) var<uniform> pattern_laid: vec4<f32>;
@group(1) @binding(0) var ground: texture_2d_array<f32>;

// The light of the map's time of day. See `Uniform` in mood.rs.
struct Mood {
    cascades: array<mat4x4<f32>, 3>,
    texels: vec4<f32>,
    to_light: vec4<f32>,
    light: vec4<f32>,
    ambient: vec4<f32>,
    bounce: vec4<f32>,
    fog: vec4<f32>,
    more: vec4<f32>,
    // The corner, the size of a square and the squares along each side.
    lamps: vec4<f32>,
    fog_color: vec4<f32>,
    air: array<vec4<f32>, 2>,
    // See `CloudLight` in mood.rs.
    cloud_dark: vec4<f32>,
    cloud_bright: vec4<f32>,
    sunny_side: vec4<f32>,
    far_side: vec4<f32>,
    cloud_fog: vec4<f32>,
    cloud_sky: vec4<f32>,
    // See `Shade` in mood.rs.
    shade_dark: vec4<f32>,
    shade_bright: vec4<f32>,
    // Where the first point of `open_sky` is and the distance between two, then how many there are.
    open_corner: vec4<f32>,
    open_size: vec4<f32>,
    // The same for `lit_walls`.
    lit_corner: vec4<f32>,
    lit_size: vec4<f32>,
    // The light of the brightest texels of the lightmap's two pictures.
    lightmap: vec4<f32>,
    // See `AirPlace` in mood.rs.
    air_corner: vec4<f32>,
    air_step: vec4<f32>,
    air_size: vec4<f32>,
    air_scales: vec4<f32>,
    // The light of the stadium's baked surroundings, from straight below to straight above.
    surroundings: array<vec4<f32>, 6>,
    // See `WaterLight` in mood.rs.
    waves: vec4<f32>,
    water_depth: vec4<f32>,
    water_clear: vec4<f32>,
    caustics: array<vec4<f32>, 2>,
    water_glow: array<vec4<f32>, 16>,
};

// See `Entry` in lamps.rs.
struct Lamp {
    position: vec4<f32>,
    direction: vec4<f32>,
    color: vec4<f32>,
    // Where the distances it sees begin in `lamp_squares`, how many are along a side.
    sight: vec4<u32>,
    // See `Falloff` in lamp.rs.
    falloff: vec4<f32>,
};

@group(2) @binding(0) var<uniform> mood: Mood;
@group(2) @binding(1) var sky_picture: texture_2d<f32>;
@group(2) @binding(2) var sky_sampler: sampler;
@group(2) @binding(3) var cloud_shapes: texture_2d<f32>;
@group(2) @binding(4) var shadow_maps: texture_depth_2d_array;
@group(2) @binding(5) var shadow_sampler: sampler_comparison;
@group(2) @binding(6) var<storage, read> lamps: array<Lamp>;
@group(2) @binding(7) var<storage, read> lamp_squares: array<u32>;
// Written by exposure.wgsl.
@group(2) @binding(8) var<storage, read> exposure: f32;
@group(2) @binding(9) var<storage, read> puffs: array<Puff>;
@group(2) @binding(10) var cloud_shade: texture_2d<f32>;
@group(2) @binding(11) var open_sky: texture_3d<f32>;
@group(2) @binding(12) var sunlit_surfaces: texture_3d<f32>;
@group(2) @binding(13) var lit_walls: texture_3d<f32>;
@group(2) @binding(14) var lightmap: texture_2d_array<f32>;
@group(2) @binding(15) var air: texture_3d<f32>;
// See `CloudMirror` in cloud_mirror.rs.
@group(2) @binding(16) var mirrored_clouds: texture_2d<f32>;
@group(2) @binding(17) var caustics: texture_2d<f32>;

// See `RawPuff` in clouds.rs.
struct Puff {
    position: vec3<f32>,
    height: f32,
    center: vec3<f32>,
    shape: f32,
    reach: vec3<f32>,
    aspect: f32,
};

// The brightest that the game lets a pixel of the sky be.
const BRIGHTEST: f32 = 16375.0;
const PI: f32 = 3.14159265;
const SHADOW_SIZE: f32 = 2048.0;
// How much slower light is in water, squared.
const IN_WATER: f32 = 0.564474;
// How smooth water is, to the fourth power.
const SMOOTH_WATER: f32 = 0.000041;
// The size of the sun's disc: the cosine and the sine of the angle to its edge.
const SUN_DISC: vec2<f32> = vec2<f32>(0.999989, 0.004712);

fn has_mood() -> bool {
    return mood.to_light.w > 0.5;
}

struct VIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec4<f32>,
    @location(2) color: vec4<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) light: vec2<f32>,
};

struct VOut {
    @builtin(position) @invariant clip: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) normal: vec4<f32>,
    @location(2) world: vec3<f32>,
    @location(3) uv: vec2<f32>,
    // The place in the lightmap, then 1, or -1 for what moves and is lit by the air, or 0 for neither.
    @location(4) light: vec3<f32>,
};

fn to_linear(c: vec3<f32>) -> vec3<f32> {
    return pow(c, vec3<f32>(2.2));
}

@vertex
fn vs_mesh(v: VIn, @builtin(instance_index) ii: u32) -> VOut {
    let inst = store[ids[ii]];
    let m = inst.m;
    let a = m * vec4<f32>(v.pos, 1.0);
    let w = vec4<f32>(a.xyz - g.origin.xyz, 1.0);
    var o: VOut;
    o.clip = g.view_proj * w;
    o.color = vec4<f32>(to_linear(v.color.rgb * inst.tint.rgb), v.color.a * inst.tint.a);
    o.normal = vec4<f32>((m * vec4<f32>(v.normal.xyz, 0.0)).xyz, v.normal.w);
    o.world = w.xyz;
    o.uv = v.uv;
    o.light = vec3<f32>(inst.light.xy + v.light * inst.light.zw, sign(inst.light.z));
    return o;
}

@fragment
fn fs_shadow_cutout(i: VOut) {
    if (textureSample(tex, samp, i.uv).a < 0.5) {
        discard;
    }
}

// How much of the sun reaches a point.
fn sunlight(world: vec3<f32>, n: vec3<f32>) -> f32 {
    if (mood.texels.w < 0.5) {
        return 1.0;
    }
    for (var c = 0; c < 3; c++) {
        let at = mood.cascades[c] * vec4<f32>(world + n * mood.texels[c] * 1.8, 1.0);
        let edge = max(abs(at.x), abs(at.y));
        if (edge > 0.99) {
            continue;
        }
        let uv = at.xy * vec2<f32>(0.5, -0.5) + 0.5;
        var lit = 0.0;
        for (var x = -1; x <= 1; x++) {
            for (var y = -1; y <= 1; y++) {
                let near = uv + vec2<f32>(f32(x), f32(y)) / SHADOW_SIZE;
                lit += textureSampleCompareLevel(shadow_maps, shadow_sampler, near, c, at.z);
            }
        }
        lit /= 9.0;
        // The farthest shadows fade out instead of ending in a line.
        return select(lit, mix(lit, 1.0, smoothstep(0.8, 0.99, edge)), c == 2);
    }
    return 1.0;
}

// How much light the drifting clouds leave. Half gray in their pattern changes nothing.
fn under_clouds(world: vec3<f32>) -> vec3<f32> {
    return past_clouds(textureSampleLevel(cloud_shade, samp, in_cloud_shade(world), 0.0).r);
}

fn in_cloud_shade(world: vec3<f32>) -> vec2<f32> {
    let at = (world.xz + g.origin.xz) * mood.shade_dark.w;
    return at + vec2<f32>(fract(g.fog.w * mood.shade_bright.w), 0.0);
}

fn past_clouds(shade: f32) -> vec3<f32> {
    let part = 2.0 * shade;
    let below = mix(mood.shade_dark.rgb, vec3<f32>(1.0), min(part, 1.0));
    return mix(below, mood.shade_bright.rgb, max(part - 1.0, 0.0));
}

// The picture goes from the sun to the opposite side, and the other half mirrors it.
fn sky_at(ray: vec3<f32>, level: f32) -> vec3<f32> {
    let from_sun = abs(atan2(ray.x, ray.z) - mood.ambient.w);
    let u = min(from_sun, 2.0 * PI - from_sun) / PI;
    let elevation = asin(clamp(ray.y, -1.0, 1.0));
    let v = select(1.0 - 2.0 * max(elevation, 0.0) / PI, 0.5 - elevation / PI, mood.bounce.w > 0.5);
    // Under the horizon the picture ends, so its last row turns into even haze.
    let haze = select(6.0 * smoothstep(0.03, -0.01, ray.y), 0.0, mood.bounce.w > 0.5);
    let at = vec2<f32>(u, min(v, 0.985));
    return textureSampleLevel(sky_picture, sky_sampler, at, max(level, haze)).rgb * mood.more.w;
}

// The film curve that the picture ends with: `Preset3`, which every mood of the game names. It is
// Hable's formula, scaled so that a light of ln 2 comes out at half brightness.
fn develop(light: vec3<f32>) -> vec3<f32> {
    let x = light * exposure;
    let curve = (x * (0.19 * x + 0.055) + 0.015) / (x * (0.19 * x + 0.5) + 0.225) - 0.02 / 0.3;
    return clamp(curve * 3.307, vec3<f32>(0.0), vec3<f32>(FILM_LIMIT));
}

// The light that `develop` makes a color of.
fn undevelop(color: vec3<f32>) -> vec3<f32> {
    let curve = color / 3.307 + 0.02 / 0.3;
    let a = 0.19 * (1.0 - curve);
    let b = 0.055 - 0.5 * curve;
    let c = 0.015 - 0.225 * curve;
    return max((sqrt(max(b * b - 4.0 * a * c, vec3<f32>(0.0))) - b) / (2.0 * a), vec3<f32>(0.0)) / exposure;
}

// The direction at a place of the square in which a lamp's sight is kept. See `direction` in sight.rs.
fn sight_direction(place: vec2<f32>) -> vec3<f32> {
    let flat = place * 2.0 - 1.0;
    let up = 1.0 - abs(flat.x) - abs(flat.y);
    let below = max(-up, 0.0);
    return normalize(vec3<f32>(flat.x - select(-below, below, flat.x >= 0.0), up,
        flat.y - select(-below, below, flat.y >= 0.0)));
}

// How much of a lamp's light arrives at `offset` from it, on a surface with the normal `n`. Each of
// the four nearest directions asks whether the lamp sees the plane of the surface there.
fn arrives(sight: vec2<u32>, offset: vec3<f32>, n: vec3<f32>) -> f32 {
    let side = f32(sight.y);
    if (sight.y == 0u) {
        return 1.0;
    }
    let around = offset / (abs(offset.x) + abs(offset.y) + abs(offset.z));
    let folded = (1.0 - abs(around.zx)) * select(vec2<f32>(-1.0), vec2<f32>(1.0), around.xz >= vec2<f32>(0.0));
    let place = (select(folded, around.xz, around.y >= 0.0) * 0.5 + 0.5) * side - 0.5;
    let corner = floor(place);
    let part = place - corner;
    let plane = dot(offset, n);
    let far = length(offset);
    var seen = 0.0;
    for (var k = 0; k < 4; k++) {
        let step = vec2<f32>(f32(k & 1), f32(k >> 1));
        let texel = clamp(corner + step, vec2<f32>(0.0), vec2<f32>(side - 1.0));
        let toward = dot(sight_direction((texel + 0.5) / side), n);
        // Beside the edge of the plane, the distance to it means nothing.
        let wanted = select(far, clamp(plane / toward, 0.0, far * 1.5), plane * toward > 0.0);
        let distance = bitcast<f32>(lamp_squares[sight.x + u32(texel.y * side + texel.x)]);
        let weight = mix(1.0 - part.x, part.x, step.x) * mix(1.0 - part.y, part.y, step.y);
        seen += select(0.0, weight, distance > wanted * 0.97 - 0.4);
    }
    return seen;
}

// The share of the light of a lamp that a white surface scatters towards the eye.
const SCATTERED: f32 = 0.3183;

// What the lamps of the map give to a surface.
fn lamplight(world: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    let side = i32(mood.lamps.w);
    let at = world + g.origin.xyz;
    let square = vec2<i32>(floor((at.xz - mood.lamps.xy) / max(mood.lamps.z, 1.0)));
    if (side == 0 || any(square < vec2<i32>(0)) || any(square >= vec2<i32>(side))) {
        return vec3<f32>(0.0);
    }
    let entry = u32(square.y * side + square.x) * 2u;
    let first = lamp_squares[entry];
    var light = vec3<f32>(0.0);
    for (var k = first; k < first + lamp_squares[entry + 1u]; k++) {
        let lamp = lamps[lamp_squares[k]];
        let away = lamp.position.xyz - at;
        let far = length(away);
        let to_lamp = away / max(far, 0.01);
        let share = far / lamp.position.w;
        let weaker = lamp.falloff.x + share * (lamp.falloff.y + share * lamp.falloff.z);
        let fade = select(0.0, max(1.0 / weaker + lamp.falloff.w, 0.0), share < 1.0);
        let cone = smoothstep(lamp.direction.w, lamp.color.w, dot(-to_lamp, lamp.direction.xyz));
        let strength = fade * cone * max(dot(n, to_lamp), 0.0);
        if (strength > 0.001) {
            light += lamp.color.rgb * (strength * arrives(lamp.sight.xy, -away, n));
        }
    }
    return light * SCATTERED + passed_on_from_lamps(world, n);
}

// The light of lamps that comes back from what is around. See lit_walls.rs.
fn passed_on_from_lamps(world: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    let at = world + g.origin.xyz + n * mood.lit_corner.w;
    let place = ((at - mood.lit_corner.xyz) / mood.lit_corner.w + 0.5) / max(mood.lit_size.xyz, vec3<f32>(1.0));
    if (mood.lit_size.x <= 0.0 || any(place < vec3<f32>(0.0)) || any(place > vec3<f32>(1.0))) {
        return vec3<f32>(0.0);
    }
    return textureSampleLevel(lit_walls, sky_sampler, place, 0.0).rgb;
}

// How much light surfaces under the sun pass on to others, against the light the sky gives on top of
// the mood's own. Measured in the game on maps of two environments.
const PASSED_ON: f32 = 0.3;
// The same for what faces the ground, from pictures of start arches on two maps.
const PASSED_ON_BELOW: f32 = 3.0;

// The light that reaches a surface from one side, from the sky and from what the sun shines on.
// See open_sky.rs.
fn light_from(world: vec3<f32>, n: vec3<f32>, towards: vec3<f32>) -> vec3<f32> {
    let open = 0.5 + 0.5 * towards.y;
    if (all(mood.bounce.rgb == vec3<f32>(0.0))) {
        // Indoors, as the game does it.
        return mood.ambient.rgb * (0.1 + 0.9 * open);
    }
    var sky = open;
    var sunlit = (1.0 - open) * max(mood.to_light.y, 0.0);
    // The same share for the ground below.
    var sky_on_ground = 1.0;
    // Points behind a wall would make it dark, so look one step away from it.
    let at = world + g.origin.xyz + n * mood.open_corner.w;
    let place = ((at - mood.open_corner.xyz) / mood.open_corner.w + 0.5) / max(mood.open_size.xyz, vec3<f32>(1.0));
    if (mood.open_size.x > 0.0 && all(place >= vec3<f32>(0.0)) && all(place <= vec3<f32>(1.0))) {
        let from_sky = textureSampleLevel(open_sky, sky_sampler, place, 0.0);
        let from_sunlit = textureSampleLevel(sunlit_surfaces, sky_sampler, place, 0.0);
        sky = open * share_of_sky(from_sky.a + dot(from_sky.rgb * 2.0 - 1.0, towards), open);
        sky_on_ground = share_of_sky(from_sky.a + from_sky.g * 2.0 - 1.0, 1.0);
        sunlit = max(from_sunlit.a + dot(from_sunlit.rgb * 2.0 - 1.0, towards), 0.0);
    }
    // What faces the ground gets far more of what comes back from it.
    let down = max(-towards.y, 0.0);
    let passed_on = mix(PASSED_ON, PASSED_ON_BELOW, down);
    // Ground in the shade passes on what it gets from the sky.
    let from_shade = (mood.ambient.rgb + mood.bounce.rgb) * (PASSED_ON * down * sky_on_ground);
    return mood.ambient.rgb * sky + mood.bounce.rgb * (sky + passed_on * sunlit) + from_shade;
}

// How much of the light of the open sky reaches a surface that sees `seen` of the `open` part of it.
// Light goes from wall to wall many times, so only places that see little of the sky are dark.
fn share_of_sky(seen: f32, open: f32) -> f32 {
    let hidden = clamp(1.0 - max(seen, 0.0) / max(open, 0.01), 0.0, 1.0);
    return 1.0 - hidden * hidden * hidden;
}

fn light_around(world: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    return light_from(world, n, n);
}

// The light that the game computed for a place. Its pictures keep the square root of it.
fn baked_light(place: vec2<f32>, layer: i32, brightest: f32) -> vec3<f32> {
    let root = textureSampleLevel(lightmap, sky_sampler, place, layer, 0.0).rgb;
    return root * root * brightest;
}

// The share of the light around that corners of the picture leave for a surface. The game takes it from
// everything but the sun.
fn in_corner(i: VOut) -> f32 {
    let seen = textureLoad(corners, min(vec2<u32>(i.clip.xy), textureDimensions(corners) - 1u), 0).rg;
    let depth = 1.0 / i.clip.w;
    // What was not there yet when they were found, like glass, is not in them.
    return select(1.0, seen.r, abs(seen.g - depth) < 0.05 + 0.03 * depth);
}

const UP: vec3<f32> = vec3<f32>(0.0, 1.0, 0.0);

// The game takes one light for a whole car, of which sides get less than the roof.
fn car_share(n: vec3<f32>) -> f32 {
    return 0.55 + 0.45 * n.y;
}

// The sides of cars also mirror less than the roof.
fn facing_share(i: VOut, n: vec3<f32>) -> f32 {
    return select(1.0, car_share(n), moves(i));
}

// All light that arrives at a surface, except straight from the sun.
fn arriving(i: VOut, n: vec3<f32>) -> vec3<f32> {
    if (i.light.z > 0.5) {
        return baked_light(i.light.xy, 0, mood.lightmap.x) + baked_light(i.light.xy, 1, mood.lightmap.y);
    }
    if (!moves(i)) {
        return light_around(i.world, n) + lamplight(i.world, n);
    }
    return light_in_air(i.world, n, car_share(n));
}

// The light around something that floats or moves in the air, which gets `share` of it.
fn light_in_air(world: vec3<f32>, n: vec3<f32>, share: f32) -> vec3<f32> {
    let from_air = air_light(world, UP);
    if (from_air.a > 0.99) {
        return share * from_air.rgb;
    }
    let around = share * AROUND_CARS * light_around(world, UP) + lamplight(world, n);
    return mix(around, share * from_air.rgb, from_air.a);
}

// How much more of the light around cars scatter than the ground does, as measured in the game.
const AROUND_CARS: f32 = 1.4;

// Cars and whatever else moves have no light of their own in the map.
fn moves(i: VOut) -> bool {
    return i.light.z < -0.5;
}

// What a surface mirrors along a ray that goes down. As in the game, cars don't mirror the ground, but
// the sky at the horizon.
fn below(i: VOut, ray: vec3<f32>, level: f32) -> vec3<f32> {
    if (moves(i)) {
        return mirrored_sky(normalize(vec3<f32>(ray.x, 0.0, ray.z) + vec3<f32>(0.0, 0.001, 0.0)), level);
    }
    return mood.bounce.rgb;
}

// One of the grids of the light in the air, at a place counted in points.
fn air_grid(place: vec3<f32>, grid: f32) -> vec4<f32> {
    let depth = clamp(place.z, 0.5, mood.air_size.z - 0.5) + grid * mood.air_size.z;
    let whole = mood.air_size.xyz * vec3<f32>(1.0, 1.0, 3.0);
    return textureSampleLevel(air, sky_sampler, vec3<f32>(place.xy, depth) / whole, 0.0);
}

// How far from a surface to look for its light, in metres.
const AIR_BESIDE: f32 = 4.0;

// The light in the air beside a surface, and how much is known about it. See air_light.rs.
fn air_light(world: vec3<f32>, n: vec3<f32>) -> vec4<f32> {
    let at = world + g.origin.xyz + n * AIR_BESIDE;
    let place = (at - mood.air_corner.xyz) / max(mood.air_step.xyz, vec3<f32>(1.0)) + 0.5;
    let inside = min(place, mood.air_size.xyz - place);
    // Nothing is known beyond the last points.
    let known = clamp(2.0 * min(inside.x, min(inside.y, inside.z)), 0.0, 1.0);
    if (mood.air_size.x < 1.0 || known <= 0.0) {
        return vec4<f32>(0.0);
    }
    // Points in walls are empty, so they only thin out the others.
    let around = air_grid(place, 0.0);
    if (around.a < 0.05) {
        return vec4<f32>(0.0);
    }
    let upward = 2.0 * air_grid(place, 1.0).rgb - around.a;
    let light = around.rgb * mood.air_scales.x + upward * n.y * mood.air_scales.y
        + air_grid(place, 2.0).rgb * mood.air_scales.z;
    return vec4<f32>(max(light / around.a, vec3<f32>(0.0)), known * min(around.a * 4.0, 1.0));
}

// The normal on the side of a surface that the eye sees. On coarse car bodies a smoothed normal can lean
// away from the eye while the face itself does not, so there the face decides.
fn on_seen_side(i: VOut, n: vec3<f32>) -> vec3<f32> {
    let view = g.eye.xyz - i.world;
    let face = cross(dpdx(i.world), dpdy(i.world));
    let seen = select(view, face * sign(dot(face, view)), moves(i));
    return select(n, -n, dot(n, seen) < 0.0);
}

fn shade(i: VOut, base: vec3<f32>) -> vec3<f32> {
    return shade_kept(i, base, vec3<f32>(1.0), vec3<f32>(1.0));
}

// The same on a surface that mirrors a part of the light, which leaves these shares of the light around
// it and of the sun to scatter.
fn shade_kept(i: VOut, base: vec3<f32>, kept_around: vec3<f32>, kept_sun: vec3<f32>) -> vec3<f32> {
    if (i.normal.w < -0.5) {
        return select(base, base / max(exposure, 0.01), has_mood());
    }
    var n: vec3<f32>;
    if (i.normal.w > 0.5) {
        n = normalize(i.normal.xyz);
    } else {
        n = normalize(cross(dpdx(i.world), dpdy(i.world)));
    }
    n = on_seen_side(i, n);
    let key = max(dot(n, g.light.xyz), 0.0);
    let sky = 0.5 + 0.5 * n.y;
    if (has_mood()) {
        let sun = max(dot(n, mood.to_light.xyz) - mood.more.z * max(n.y, 0.0), 0.0);
        let direct = select(0.0, sun * seen_sunlight(i, n), sun > 0.0);
        let around = open_share(i) * arriving(i, n) + bounced(i);
        return base * under_clouds(i.world) * (kept_around * around + kept_sun * mood.light.rgb * direct);
    }
    return base * (0.22 + 0.16 * sky + 0.72 * key) * g.light.w;
}

// Add the air between a surface and the eye, and develop the picture.
// The light of a surface and of the air in front of it, for the film.
fn in_fog(world: vec3<f32>, light: vec3<f32>) -> vec3<f32> {
    let d = length(world - g.eye.xyz);
    let ramp = pow(clamp((d - mood.fog.x) / (mood.fog.y - mood.fog.x), 0.0, 1.0), mood.fog.z);
    let amount = 1.0 - (1.0 - mood.fog.w * ramp) * exp(-mood.more.x * d);
    return mix(light, mood.fog_color.rgb, amount);
}

fn fog(i: VOut, c: vec3<f32>) -> vec3<f32> {
    if (has_mood()) {
        return develop(in_fog(i.world, c));
    }
    let d = length(i.world - g.eye.xyz);
    let f = clamp((d - g.fog.x) / (g.fog.y - g.fog.x), 0.0, g.fog.z);
    return mix(c, g.sky.rgb, f);
}

struct SkyOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) ray: vec3<f32>,
};

@vertex
fn vs_sky(@builtin(vertex_index) id: u32) -> SkyOut {
    let xy = vec2<f32>(f32((id << 1u) & 2u), f32(id & 2u)) * 2.0 - 1.0;
    var o: SkyOut;
    o.clip = vec4<f32>(xy, 0.0, 1.0);
    o.ray = (g.inverse_vp * o.clip).xyz;
    return o;
}

fn daylight(ray: vec3<f32>) -> vec3<f32> {
    let height = sqrt(clamp(ray.y, 0.0, 1.0));
    let sun = max(0.0, dot(ray, g.light.xyz));
    return mix(g.sky.rgb, vec3<f32>(0.055, 0.26, 0.65), height)
        + vec3<f32>(1.0, 0.88, 0.64) * (0.16 * pow(sun, 10.0) + 1.4 * pow(sun, 900.0));
}

@fragment
fn fs_sky(i: SkyOut) -> @location(0) vec4<f32> {
    let ray = normalize(i.ray);
    if (!has_mood()) {
        return vec4<f32>(daylight(ray), 1.0);
    }
    return vec4<f32>(develop(hazy_sky(sky_light(ray))), 1.0);
}

fn hazy_sky(light: vec3<f32>) -> vec3<f32> {
    return mix(light, mood.fog_color.rgb, mood.more.y);
}

fn sky_light(ray: vec3<f32>) -> vec3<f32> {
    // The game adds the sun and the light in the air around it to the picture.
    let towards = max(dot(ray, mood.to_light.xyz), 0.0);
    let disc = mood.fog_color.w * pow(towards, mood.fog_color.w);
    var color = sky_at(ray, 0.0) + min(mood.light.rgb * disc, vec3<f32>(BRIGHTEST));
    for (var layer = 0; layer < 2; layer++) {
        color += mood.air[layer].rgb * pow(towards, mood.air[layer].w);
    }
    return color;
}

struct SkySpriteOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) ray: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) light: f32,
};

// A star or the moon. See `RawSkySprite` in night.rs.
@vertex
fn vs_sky_sprite(@builtin(vertex_index) corner: u32, @location(0) place: vec4<f32>, @location(1) light: f32) -> SkySpriteOut {
    let side = vec2<f32>(f32(corner % 2u), f32((corner + 1u) / 3u % 2u)) - 0.5;
    let right = normalize(cross(place.xyz, vec3<f32>(0.0, 1.0, 0.0)));
    let up = cross(right, place.xyz);
    var o: SkySpriteOut;
    o.ray = place.xyz + (right * side.x + up * side.y) * place.w;
    o.clip = g.view_proj * vec4<f32>(o.ray, 0.0);
    // Behind everything else.
    o.clip.z = 0.0;
    o.uv = vec2<f32>(side.x, -side.y) + 0.5;
    o.light = light;
    return o;
}

// The film curve has to see the sprite and the sky together, so this draws the sky once more.
@fragment
fn fs_sky_sprite(i: SkySpriteOut) -> @location(0) vec4<f32> {
    let texel = textureSample(tex, samp, i.uv);
    let light = sky_light(normalize(i.ray)) + texel.rgb * texel.a * i.light;
    return vec4<f32>(develop(hazy_sky(light)), 1.0);
}

struct CloudOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) at: vec2<f32>,
    @location(1) world: vec3<f32>,
    // How much of it faces the sun.
    @location(2) sunny: f32,
};

@vertex
fn vs_cloud(@builtin(vertex_index) corner: u32, @builtin(instance_index) id: u32) -> CloudOut {
    let puff = puffs[id];
    let side = vec2<f32>(f32(corner % 2u), f32((corner + 1u) / 3u % 2u)) - 0.5;
    let away = normalize(puff.position);
    let right = normalize(cross(away, vec3<f32>(0.0, 1.0, 0.0)));
    let up = cross(right, away);
    var o: CloudOut;
    o.world = puff.position + (right * side.x * puff.aspect + up * side.y) * puff.height;
    o.clip = g.view_proj * vec4<f32>(o.world, 1.0);
    // Behind everything else.
    o.clip.z = 0.0;
    let cell = vec2<f32>(puff.shape % 4.0, floor(puff.shape / 4.0));
    o.at = (vec2<f32>(side.x, -side.y) + 0.5 + cell) / 4.0;
    let within = (o.world - puff.center) / puff.reach;
    o.sunny = clamp(dot(within, mood.to_light.xyz) * 0.5 + 0.5, 0.0, 1.0);
    return o;
}

fn glow(angle: f32, curve: vec4<f32>) -> f32 {
    return mix(curve.y, curve.w, clamp((angle - curve.x) / (curve.z - curve.x), 0.0, 1.0));
}

// The light of a white cloud, of which the share `sunny` faces the sun.
fn cloud_light(ray: vec3<f32>, sunny: f32) -> vec3<f32> {
    let angle = dot(ray, mood.to_light.xyz);
    let sun = mix(glow(angle, mood.far_side), glow(angle, mood.sunny_side), sunny);
    let lit = mood.cloud_sky.rgb + mood.light.rgb * sun;
    let own = mix(mood.cloud_dark.rgb, mood.cloud_bright.rgb, sunny);
    return select(own, lit, mood.cloud_sky.w > 0.5);
}

// The sky with its clouds, for what mirrors it. `level` is the mip of the sky's picture.
fn mirrored_sky(ray: vec3<f32>, level: f32) -> vec3<f32> {
    let sky = sky_at(ray, level);
    let at = vec2<f32>(atan2(ray.x, ray.z) / (2.0 * PI) + 0.5, asin(clamp(ray.y, 0.0, 1.0)) * 2.0 / PI);
    // The sky's picture only goes half way around.
    let finer = f32(textureDimensions(sky_picture).x) * 2.0 / f32(textureDimensions(mirrored_clouds).x);
    let clouds = textureSampleLevel(mirrored_clouds, sky_sampler, at, max(level - log2(finer), 0.0));
    let covered = max(clouds.a, 0.001);
    let light = clouds.r * cloud_light(ray, clouds.g / covered);
    let fog = mood.cloud_fog.z * clouds.b / covered;
    return sky * (1.0 - clouds.a) + mix(light, mood.fog_color.rgb * clouds.a, fog);
}

@fragment
fn fs_cloud(i: CloudOut) -> @location(0) vec4<f32> {
    let texel = textureSample(cloud_shapes, sky_sampler, i.at);
    let ray = normalize(i.world);
    let color = texel.rgb * cloud_light(ray, i.sunny);
    let ramp = pow(clamp(length(i.world.xz) / mood.cloud_fog.x, 0.0, 1.0), mood.cloud_fog.y);
    let clear = (1.0 - mood.cloud_fog.z * ramp) * (1.0 - mood.more.y);
    return vec4<f32>(develop(mix(mood.fog_color.rgb, color, clear)), texel.a);
}

// What share of the light around a surface mirrors, most of all at low angles (Karis' fit).
fn mirrored_share(roughness: f32, facing: f32) -> f32 {
    let share = mirrored_shares(roughness, facing);
    return 0.04 * share.x + share.y;
}

// The same as a part that takes the color of the surface, and one that does not.
fn mirrored_shares(roughness: f32, facing: f32) -> vec2<f32> {
    let r = roughness * vec4<f32>(-1.0, -0.0275, -0.572, 0.022) + vec4<f32>(1.0, 0.0425, 1.04, -0.04);
    let edge = min(r.x * r.x, exp2(-9.28 * facing)) * r.x + r.y;
    return vec2<f32>(r.z - 1.04 * edge, r.w + 1.04 * edge);
}

// The sun in a surface that is not perfectly smooth (GGX), against the light it scatters.
fn sun_glint(view: vec3<f32>, n: vec3<f32>, roughness: f32) -> f32 {
    return colored_glint(view, n, roughness, vec3<f32>(0.04)).x;
}

// The same on a surface that mirrors `color` when seen from straight above.
fn colored_glint(view: vec3<f32>, n: vec3<f32>, roughness: f32, color: vec3<f32>) -> vec3<f32> {
    let half_way = normalize(view + mood.to_light.xyz);
    let a = max(roughness * roughness, 0.01);
    let across = max(dot(n, half_way), 0.0);
    let spread = across * across * (a * a - 1.0) + 1.0;
    let fresnel = mirrored_sun(view, half_way, roughness, color);
    // The bumps of a rough surface hide each other from a low sun and a low eye. This is the game's
    // own formula (Schlick), which hides more of them than the exact one.
    let to_sun = max(dot(n, mood.to_light.xyz), 0.0);
    let to_eye = max(dot(n, view), 0.0);
    let k = (roughness + 1.0) * (roughness + 1.0) / 8.0;
    let hidden = (to_sun * (1.0 - k) + k) * (to_eye * (1.0 - k) + k);
    return a * a / (spread * spread) * fresnel * 0.25 / hidden * to_sun;
}

// Only the painted parts have a clear coat over the skin. In corners only the share `open` of the light
// around arrives.
fn clear_coat(i: VOut, paint: vec3<f32>, roughness: f32, open: f32) -> vec4<f32> {
    let view = normalize(-i.world);
    let n = normalize(i.normal.xyz);
    let reflected = reflect(-view, n);
    let facing = clamp(abs(dot(view, n)), 0.0, 1.0);
    if (has_mood()) {
        let level = 9.0 * roughness;
        let sky = mix(below(i, reflected, level), mirrored_sky(reflected, level), smoothstep(-0.06, 0.08, reflected.y));
        let around = mirrored_scene(i.world, n, reflected, roughness, open_share(i) * facing_share(i, n) * sky);
        let sun = sun_glint(view, n, roughness) * seen_sunlight(i, n);
        let share = mirrored_share(roughness, facing);
        let coat = under_clouds(i.world) * (open * share * around + mood.light.rgb * sun);
        let lit = (1.0 - share) * surface_light(i, paint, open) + coat;
        return vec4<f32>(fog(i, lit), 1.0);
    }
    let env = mix(vec3<f32>(0.035, 0.045, 0.06), daylight(reflected), smoothstep(-0.06, 0.08, reflected.y));
    let glint = pow(max(dot(reflected, g.light.xyz), 0.0), 90.0);
    let color = shade(i, paint) + env * (0.09 + 0.5 * pow(1.0 - facing, 4.0)) + vec3<f32>(glint);
    return vec4<f32>(fog(i, color), 1.0);
}

@fragment
fn fs_paint(i: VOut) -> @location(0) vec4<f32> {
    // Paint without a coat over it looks like any other surface.
    if (has_mood() && i.color.a <= 0.0) {
        return surface_color(i, vec4<f32>(textureSample(tex, samp, i.uv).rgb * i.color.rgb, 1.0));
    }
    return clear_coat(i, textureSample(tex, samp, i.uv).rgb * i.color.rgb, i.color.a, 1.0);
}

// Bodywork in the picked color, in the shade of its corners.
@fragment
fn fs_recolored(i: VOut) -> @location(0) vec4<f32> {
    let paint = i.color.rgb;
    let shade = textureSample(tex, samp, i.uv);
    if (has_mood()) {
        return clear_coat(i, paint, shade.a, shade.r * shade.r);
    }
    return clear_coat(i, paint * shade.rgb, shade.a, 1.0);
}

// A surface that shines where the texture's alpha says so, as bright by day as by night.
@fragment
fn fs_screen(i: VOut) -> @location(0) vec4<f32> {
    let texel = textureSample(tex, samp, i.uv);
    let shine = select(texel.rgb, i.color.a * texel.rgb / max(exposure, 0.01), has_mood());
    return vec4<f32>(fog(i, mix(shade(i, i.color.rgb * texel.rgb), shine, texel.a)), 1.0);
}

// The driver's suit, with its creases, which shines where the texture's alpha says so.
@fragment
fn fs_suit(i: VOut) -> @location(0) vec4<f32> {
    let texel = textureSample(tex, samp, i.uv);
    let shine = select(texel.rgb, i.color.a * texel.rgb / max(exposure, 0.01), has_mood());
    return vec4<f32>(fog(i, mix(surface_light(i, i.color.rgb * texel.rgb, 1.0), shine, texel.a)), 1.0);
}

// Metal has no color of its own, and mirrors what is around it. The texture's alpha is the shade in corners,
// which the game squares.
@fragment
fn fs_metal(i: VOut) -> @location(0) vec4<f32> {
    let texel = textureSample(tex, samp, i.uv);
    let base = i.color.rgb * texel.rgb;
    if (has_mood()) {
        return vec4<f32>(fog(i, surface_light(i, base, texel.a * texel.a)), 1.0);
    }
    let metal = textureSample(surface, samp, i.uv).g;
    let view = normalize(-i.world);
    let n = on_seen_side(i, normalize(i.normal.xyz));
    let mirrored = reflect(-view, n);
    let up = smoothstep(-0.3, 0.3, mirrored.y);
    let around = mix(vec3<f32>(0.035, 0.045, 0.06), daylight(mirrored), up);
    let color = texel.a * (shade(i, base * (1.0 - metal)) + base * around * metal);
    return vec4<f32>(fog(i, color), 1.0);
}

// The normal of a surface with its bumps, from how the picture lies on it (Schüler).
fn bumped(i: VOut, view: vec3<f32>) -> vec3<f32> {
    let lean = (textureSample(bumps, samp, i.uv).rg * 255.0 - 128.0) / 127.0;
    let across = dpdx(i.world);
    let down = dpdy(i.world);
    let along = vec2<f32>(dpdx(i.uv.x), dpdy(i.uv.x));
    let under = vec2<f32>(dpdx(i.uv.y), dpdy(i.uv.y));
    let n = on_seen_side(i, normalize(i.normal.xyz));
    let by_across = cross(down, n);
    let by_down = cross(n, across);
    let turn = sign(dot(across, by_across));
    let right = by_across * along.x + by_down * along.y;
    let below = by_across * under.x + by_down * under.y;
    let size = max(dot(right, right), dot(below, below));
    if (size < 1e-20) {
        return n;
    }
    let slope = (right * lean.x - below * lean.y) * turn * inverseSqrt(size);
    let leaning = normalize(slope + n * sqrt(max(1.0 - dot(lean, lean), 0.01)));
    // Bumps that lean away from the eye are hidden by others.
    return normalize(leaning + view * max(0.02 - dot(leaning, view), 0.0));
}

// How much brighter the pattern makes a place.
fn patterned(world: vec3<f32>) -> vec3<f32> {
    let at = world.xz + g.origin.xz;
    let turned = vec2<f32>(dot(at, pattern_laid.xy * vec2<f32>(1.0, -1.0)), dot(at, pattern_laid.yx));
    let shade = 2.0 * textureSample(pattern, samp, turned + pattern_laid.zw).rgb;
    return select(vec3<f32>(1.0), shade, any(pattern_laid.xy != vec2<f32>(0.0)));
}

fn mesh_color(plain: VOut) -> vec4<f32> {
    let texel = textureSample(tex, samp, plain.uv) * vec4<f32>(patterned(plain.world), 1.0);
    let tint = select(vec3<f32>(1.0), ICE_TINT, plain.color.a >= ICE);
    return surface_color(plain, vec4<f32>(tint * plain.color.rgb * texel.rgb, plain.color.a * texel.a));
}

fn surface_color(plain: VOut, seen: vec4<f32>) -> vec4<f32> {
    let blades = select(vec3<f32>(0.0), patterned(plain.world) * lit_blades(plain), abs(plain.color.a - STADIUM_GRASS) < 0.5);
    return vec4<f32>(fog(plain, surface_light(plain, seen.rgb, 1.0) + blades), seen.a);
}

// The light that comes from a surface. In corners only the share `open` of the light around arrives.
fn surface_light(plain: VOut, base: vec3<f32>, open: f32) -> vec3<f32> {
    return light_off(plain, base, open, textureSample(surface, samp, plain.uv).rg);
}

// The same from one that is this rough and metallic.
fn light_off(plain: VOut, base: vec3<f32>, open: f32, rough: vec2<f32>) -> vec3<f32> {
    var i = plain;
    let leaning = bumped(i, normalize(-i.world));
    if (i.normal.w > 0.5) {
        i.normal = vec4<f32>(leaning, i.normal.w);
    }
    // Metal scatters nothing, and mirrors its own color.
    let roughness = max(rough.r * POLISH, 0.1);
    let color = mix(vec3<f32>(0.04), base, rough.g);
    let kept = kept_shares(i, roughness, color);
    let scattered = shade_kept(i, base * (1.0 - rough.g), open * kept.around, kept.sun);
    return scattered + sheen(i, roughness, color, open);
}

// The opacity that marks the field of the stadium. See `is_stadium_grass` in visual.rs.
const STADIUM_GRASS: f32 = 2.0;
// The one that marks ice. See `ICE` in visual.rs.
const ICE: f32 = 3.0;
// The light of the floodlights in its blades, and the slopes of the view between which it grows.
// Fitted to the game.
const FLOODLIT_BLADES: vec3<f32> = vec3<f32>(0.0056, 0.0083, 0.0016);
const BLADE_SLOPES: vec2<f32> = vec2<f32>(1.4, 16.0);

// Only then does the sky show less than all of its light.
fn is_stadium_night() -> bool {
    return has_mood() && mood.more.w < 1.0;
}

// At night, the floodlights shine on the sides of the blades. The flatter the view, the more of those show.
fn lit_blades(i: VOut) -> vec3<f32> {
    if (!is_stadium_night()) {
        return vec3<f32>(0.0);
    }
    let slope = length(i.world.xz) / max(abs(i.world.y), 0.01);
    return FLOODLIT_BLADES * (clamp(slope, BLADE_SLOPES.x, BLADE_SLOPES.y) - BLADE_SLOPES.x);
}

struct Kept {
    around: vec3<f32>,
    sun: vec3<f32>,
};

// What a surface does not mirror of the light around it and of the sun, and so can scatter.
fn kept_shares(i: VOut, roughness: f32, color: vec3<f32>) -> Kept {
    if (!has_mood() || i.normal.w < 0.5) {
        return Kept(vec3<f32>(1.0), vec3<f32>(1.0));
    }
    let view = normalize(-i.world);
    let share = mirrored_shares(roughness, abs(dot(normalize(i.normal.xyz), view)));
    let half_way = normalize(view + mood.to_light.xyz);
    return Kept(1.0 - (color * share.x + share.y), 1.0 - mirrored_sun(view, half_way, roughness, color));
}

// The share of the sun that the bumps facing `half_way` mirror (Schlick).
fn mirrored_sun(view: vec3<f32>, half_way: vec3<f32>, roughness: f32, color: vec3<f32>) -> vec3<f32> {
    return color + (1.0 - color) * pow(1.0 - max(dot(half_way, view), 0.0), 5.0);
}

// How bright the horizon is in rough parts of cars, against the sky above. Fitted to the game.
const HORIZON_ON_CARS: f32 = 0.5;

// What a surface mirrors of the sun and of the share `open` of the sky.
fn sheen(i: VOut, roughness: f32, color: vec3<f32>, open: f32) -> vec3<f32> {
    if (!has_mood() || i.normal.w < 0.5) {
        return vec3<f32>(0.0);
    }
    let view = normalize(-i.world);
    let n = on_seen_side(i, normalize(i.normal.xyz));
    let mirrored = reflect(-view, n);
    let up = smoothstep(-0.3, 0.3, mirrored.y);
    let sky = mix(below(i, mirrored, 9.0 * roughness), mirrored_sky(mirrored, 9.0 * roughness), up);
    // The game only looks up what smooth surfaces mirror. Rough ones mirror the even light from there.
    let around_car = mix(HORIZON_ON_CARS, 1.0, up) * light_from(i.world, UP, UP);
    let even = select(light_from(i.world, n, mirrored), around_car, moves(i));
    let far = open_share(i) * facing_share(i, n) * mix(sky, even, smoothstep(0.2, 0.4, roughness));
    let around = mirrored_scene(i.world, n, mirrored, roughness, far);
    var sun = vec3<f32>(0.0);
    if (dot(n, mood.to_light.xyz) > 0.0) {
        // A low sun is as much weaker here as in the light on flat ground.
        let strength = 1.0 - mood.more.z / mood.to_light.y;
        sun = strength * mood.light.rgb * colored_glint(view, n, roughness, color) * seen_sunlight(i, n);
    }
    let share = mirrored_shares(roughness, dot(n, view));
    return under_clouds(i.world) * ((color * share.x + share.y) * open * around + sun);
}

@fragment
fn fs_mesh(i: VOut) -> @location(0) vec4<f32> {
    return mesh_color(i);
}

// The game's materials for items that players make. Their picture lies over the world, and the item's
// color takes the place of its green. The rest of the picture only gets that color's brightness.
@fragment
fn fs_custom(plain: VOut) -> @location(0) vec4<f32> {
    var i = plain;
    let at = (i.world + g.origin.xyz) * abs(i.color.a);
    let sides = ground_point(i.world, i.normal.xyz, 1.0).sides;
    i.uv = select(select(at.xy, at.zy, sides.x > sides.z), at.xz, sides.y > 0.5);
    let texel = textureSample(tex, samp, i.uv).rgb;
    let green = max(texel.g - (texel.r + texel.b) / 2.0, 0.0);
    let gray = (texel - vec3<f32>(0.0, green, 0.0)) * dot(i.color.rgb, vec3<f32>(1.0 / 3.0));
    // Ice repeats a negative number of times. See `ICE` in visual.rs.
    let tint = select(vec3<f32>(1.0), ICE_TINT, i.color.a < 0.0);
    return surface_color(i, vec4<f32>(tint * min(gray + green * i.color.rgb, vec3<f32>(1.0)), 1.0));
}

// The opacity that marks milky glass, which mirrors in its own color. See `MILKY_GLASS` in visual.rs.
const MILKY_GLASS: f32 = 2.0;
// The light of the floodlights in it at night. Fitted to the game.
const FLOODLIT_ROOF: vec3<f32> = vec3<f32>(0.13, 0.16, 0.10);

// The light of the stadium around the track that comes along `ray`.
fn surroundings(ray: vec3<f32>) -> vec3<f32> {
    let height = clamp((ray.y + 1.0) * 3.0 - 0.5, 0.0, 5.0);
    let lower = min(u32(height), 4u);
    return mix(mood.surroundings[lower].rgb, mood.surroundings[lower + 1u].rgb, height - f32(lower));
}

fn milky_glass(i: VOut) -> vec4<f32> {
    let texel = textureSample(tex, samp, i.uv);
    let view = normalize(-i.world);
    let n = normalize(i.normal.xyz);
    // As in the game, the back mirrors like glass seen along its surface: everything, and without its color.
    let share = mirrored_shares(0.1, max(dot(n, view), 0.0));
    let mirrored = surroundings(reflect(-view, n)) * (i.color.rgb * texel.rgb * share.x + share.y);
    let floodlit = select(vec3<f32>(0.0), FLOODLIT_ROOF, is_stadium_night());
    return vec4<f32>(fog(i, mirrored + floodlit), texel.a);
}

const GLASS_ROUGHNESS: f32 = 0.1;

// Glass and water mirror the sky, most of all at low angles.
@fragment
fn fs_glass(i: VOut) -> @location(0) vec4<f32> {
    if (has_mood() && i.color.a >= MILKY_GLASS) {
        return milky_glass(i);
    }
    if (!has_mood() || i.normal.w < 0.5) {
        return mesh_color(i);
    }
    let texel = i.color * textureSample(tex, samp, i.uv);
    let view = normalize(-i.world);
    let n = on_seen_side(i, normalize(i.normal.xyz));
    let reflected = reflect(-view, n);
    let share = mirrored_share(GLASS_ROUGHNESS, max(dot(view, n), 0.0));
    let level = 9.0 * GLASS_ROUGHNESS;
    let sky = mix(below(i, reflected, level), mirrored_sky(reflected, level), smoothstep(-0.06, 0.08, reflected.y));
    let around = mirrored_scene(i.world, n, reflected, GLASS_ROUGHNESS, sky);
    // The light of both is added up before the film sees it.
    let opacity = max(texel.a, share);
    let light = shade(i, texel.rgb) * texel.a + around * share;
    return vec4<f32>(fog(i, light / max(opacity, 0.01)), opacity);
}

// How the picture of the waves leans at a place, from the heights next to it.
fn wave_lean(at: vec2<f32>) -> vec3<f32> {
    let size = vec2<f32>(textureDimensions(tex));
    let across = max(length(dpdx(at) * size), length(dpdy(at) * size));
    let level = max(log2(across), 0.0);
    let wide = exp2(floor(level));
    let texel = wide / size;
    let east = textureSampleLevel(tex, samp, at + vec2<f32>(texel.x, 0.0), level).r;
    let west = textureSampleLevel(tex, samp, at - vec2<f32>(texel.x, 0.0), level).r;
    let south = textureSampleLevel(tex, samp, at + vec2<f32>(0.0, texel.y), level).r;
    let north = textureSampleLevel(tex, samp, at - vec2<f32>(0.0, texel.y), level).r;
    let steep = 2.0 * mood.water_clear.w / wide * vec2<f32>(west - east, south - north);
    return normalize(vec3<f32>(steep.x, 4.0, steep.y));
}

// Two copies of the waves that slide over each other.
fn waves_at(at: vec2<f32>) -> vec3<f32> {
    let slid = g.fog.w * mood.waves.x;
    let place = at * mood.waves.y;
    let n = normalize(wave_lean(place - slid * vec2<f32>(0.636945, -0.44875)) + wave_lean(place + slid));
    return normalize(n * vec3<f32>(mood.waves.z, 1.0, mood.waves.z));
}

// The disc of the sun in water (GGX).
fn sun_in_water(view: vec3<f32>, n: vec3<f32>) -> f32 {
    let sun = mood.to_light.xyz;
    let mirrored = reflect(-view, n);
    let along = dot(sun, mirrored);
    var ray = mirrored;
    if (along < SUN_DISC.x) {
        ray = normalize(sun * SUN_DISC.x + normalize(mirrored - along * sun) * SUN_DISC.y);
    }
    let half_way = normalize(view + ray);
    let to_eye = abs(dot(n, view)) + 0.00001;
    let to_sun = max(dot(n, ray), 0.0);
    let across = max(dot(n, half_way), 0.0);
    let spread = across * across * (SMOOTH_WATER - 1.0) + 1.0;
    let fresnel = 0.04 + 0.96 * pow(1.0 - max(dot(view, half_way), 0.0), 5.0);
    let hidden = to_eye / (to_eye * 0.8542 + 0.1458) * to_sun / (to_sun * 0.8542 + 0.1458);
    let share = fresnel * hidden * SMOOTH_WATER / (spread * spread) / max(4.0 * to_eye * to_sun, 0.001);
    return share * max(dot(n, sun), 0.0);
}

// What the water adds at a depth, then how much it hides of what is below. The depth is a part of the deepest.
fn water_glow(depth: f32) -> vec4<f32> {
    let at = depth * 15.0;
    let above = u32(at);
    return mix(mood.water_glow[above], mood.water_glow[min(above + 1u, 15u)], fract(at));
}

fn water_part(metres: f32) -> f32 {
    return clamp(metres * mood.water_depth.x, 0.0, 1.0);
}

// The share of light that is left after a part of the deepest water.
fn water_leaves(depth: f32) -> vec3<f32> {
    let curved = depth + depth * depth - depth * depth * depth;
    let counted = select(depth, curved, mood.water_depth.z > 0.5) * mood.water_depth.y;
    return pow(mood.water_clear.rgb, vec3<f32>(counted));
}

// The light that comes up through `metres` of water.
fn through_water(light: vec3<f32>, metres: f32) -> vec3<f32> {
    let depth = water_part(metres);
    let glow = water_glow(depth);
    return light * water_leaves(depth) * (1.0 - glow.a) + glow.rgb;
}

// A place in the picture that is in water.
struct InWater {
    // From the eye.
    at: vec3<f32>,
    normal: vec3<f32>,
    // Where it is in the pictures of the caustics, and which mip of them fits.
    net: vec2<f32>,
    level: f32,
};

// Asks the neighboring pixels, so every pixel has to.
fn in_water(place: vec2<f32>) -> InWater {
    let far = g.inverse_vp * vec4<f32>(place * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
    let ray = far.xyz / (g.view_proj * vec4<f32>(far.xyz, 0.0)).w;
    var o: InWater;
    o.at = ray * depth_at(place);
    let n = normalize(cross(dpdx(o.at), dpdy(o.at)));
    o.normal = select(n, -n, dot(n, o.at) > 0.0);
    let world = o.at + g.origin.xyz;
    o.net = vec2<f32>(dot(world, mood.caustics[0].xyz), dot(world, mood.caustics[1].xyz));
    let step = max(length(dpdx(o.net)), length(dpdy(o.net)));
    o.level = log2(max(step * f32(textureDimensions(caustics).x) / 4.0, 1.0));
    return o;
}

fn caustic_picture(net: vec2<f32>, number: u32, level: f32) -> f32 {
    let corner = vec2<f32>(f32(number % 4u), f32(number / 4u));
    return textureSampleLevel(caustics, sky_sampler, (fract(net) + corner) / 4.0, level).r;
}

// How much brighter than the sun alone the waves make a place below them.
fn caustic_light(p: InWater, below_surface: f32) -> f32 {
    let time = fract(g.fog.w * mood.caustics[1].w) * 16.0;
    let number = u32(time) % 16u;
    let first = caustic_picture(p.net, number, p.level);
    let next = caustic_picture(p.net, (number + 1u) % 16u, p.level);
    let bright = mix(first, next, fract(time));
    let grown = clamp(below_surface * 2.5, 0.0, 1.0);
    return bright * bright * mood.caustics[0].w * grown * grown;
}

// The light of a place under a `surface` this far above the eye, through `metres` of water that the sun
// lights as well. `light` is what it would have in the dry.
fn from_water(p: InWater, light: vec3<f32>, surface: f32, metres: f32) -> vec3<f32> {
    let depth = water_part(metres);
    let glow = water_glow(depth);
    let below_surface = max(surface - p.at.y, 0.0);
    // What fills the picture has no material, whose sampler repeats.
    let shade = textureSampleLevel(cloud_shade, sky_sampler, fract(in_cloud_shade(p.at)), 0.0).r;
    let clouds = past_clouds(shade);
    let facing = max(dot(p.normal, mood.to_light.xyz), 0.0);
    let sun = clouds * mood.light.rgb * facing * sunlight(p.at, p.normal);
    let around = clouds * light_around(p.at, p.normal);
    let reaching = sun * water_leaves(water_part(below_surface / max(mood.to_light.y, 0.000001)));
    let scattered = reaching * (1.0 - glow.a * glow.a);
    let lit = around + reaching + scattered * caustic_light(p, below_surface);
    let wet = light * lit / max(around + sun, vec3<f32>(0.0001));
    return wet * water_leaves(depth) * (1.0 - glow.a) + glow.rgb * (scattered + clouds * mood.ambient.rgb);
}

// Everything around an eye in the water.
@fragment
fn fs_under_water(i: SkyOut) -> @location(0) vec4<f32> {
    let place = i.clip.xy / vec2<f32>(textureDimensions(corners));
    let p = in_water(place);
    let light = undevelop(textureSampleLevel(below_water, sky_sampler, place, 0.0).rgb);
    return vec4<f32>(develop(from_water(p, light, g.origin.w, length(p.at))), 1.0);
}

// How far the picture's place `at` is from the eye, along the way it looks.
fn depth_at(at: vec2<f32>) -> f32 {
    let size = vec2<f32>(textureDimensions(corners));
    return textureLoad(corners, vec2<u32>(clamp(at * size, vec2<f32>(0.0), size - 1.0)), 0).g;
}

// Where a point is in the picture, and how far away.
fn in_picture(point: vec3<f32>) -> vec3<f32> {
    let clip = g.view_proj * vec4<f32>(point, 1.0);
    return vec3<f32>(clip.xy / clip.w * vec2<f32>(0.5, -0.5) + 0.5, clip.w);
}

// What a ray from the water hits, as far as it is in the picture. The last part is how much of it is.
fn mirrored_picture(start: vec3<f32>, ray: vec3<f32>) -> vec4<f32> {
    var before = 0.0;
    var reach = 0.4;
    for (var step = 0; step < 22; step++) {
        let seen = in_picture(start + ray * reach);
        if (seen.z <= 0.1 || any(seen.xy < vec2<f32>(0.0)) || any(seen.xy > vec2<f32>(1.0))) {
            break;
        }
        let behind = seen.z - depth_at(seen.xy);
        // A ray that is far behind something passes it.
        if (behind > 0.0 && behind < 1.0 + (reach - before) * 1.5) {
            var near = before;
            var far = reach;
            for (var half = 0; half < 5; half++) {
                let middle = (near + far) * 0.5;
                let here = in_picture(start + ray * middle);
                if (here.z > depth_at(here.xy)) { far = middle; } else { near = middle; }
            }
            let hit = in_picture(start + ray * far).xy;
            let edge = min(min(hit.x, 1.0 - hit.x), hit.y);
            return vec4<f32>(textureSampleLevel(below_water, sky_sampler, hit, 0.0).rgb, smoothstep(0.0, 0.06, edge));
        }
        before = reach;
        reach *= 1.32;
    }
    return vec4<f32>(0.0);
}

// Waves that mirror what is around, over water that hides more the deeper it is.
@fragment
fn fs_water(i: VOut) -> @location(0) vec4<f32> {
    if (!has_mood()) {
        return vec4<f32>(fog(i, shade(i, i.color.rgb)), i.color.a);
    }
    let far = length(i.world);
    let view = -i.world / max(far, 0.01);
    let is_above = view.y > 0.0;
    let waves = waves_at(i.world.xz + g.origin.xz);
    let n = select(-waves, waves, is_above);
    let facing = clamp(dot(view, n), 0.0, 1.0);

    // What is below, bent by the waves.
    let surface = 1.0 / i.clip.w;
    let straight = i.clip.xy / vec2<f32>(textureDimensions(corners));
    let bent = normalize(vec3<f32>(waves.x, 0.0, waves.z) * mood.waves.w - view);
    var place = in_picture(bent * far).xy;
    if (any(place != clamp(place, vec2<f32>(0.0), vec2<f32>(1.0))) || depth_at(place) < surface) {
        place = straight;
    }
    var below = undevelop(textureSampleLevel(below_water, sky_sampler, place, 0.0).rgb);
    let floor = in_water(place);

    let reflected = reflect(-view, n);
    let up = normalize(vec3<f32>(reflected.x, abs(reflected.y), reflected.z));
    var mirrored = in_fog(i.world, mirrored_sky(up, 0.0));
    var share = mirrored_share(0.08, facing);
    if (is_above) {
        let hit = mirrored_in_water(i.world, UP, reflected);
        let sun = mood.light.rgb * sun_in_water(view, n) * sunlight(i.world, vec3<f32>(0.0, 1.0, 0.0));
        mirrored = mix(mirrored, hit.rgb, hit.a) + min(sun, vec3<f32>(BRIGHTEST));
        let straight_way = max(depth_at(place) - surface, 0.0) * far / surface;
        let steepness = sqrt(1.0 - IN_WATER * (1.0 - view.y * view.y));
        let bent_way = straight_way * view.y / steepness;
        let way = select(straight_way, bent_way, mood.water_depth.w > 0.5);
        below = from_water(floor, below, i.world.y, way);
    } else {
        // From below, the surface mirrors everything at a flat angle.
        share = pow(clamp((1.0 - facing) * 1.512859, 0.0, 1.0), 4.0);
    }
    let light = mix(below, mirrored, share);
    return vec4<f32>(develop(select(through_water(light, far), light, is_above)), 1.0);
}

@fragment
fn fs_cutout(i: VOut) -> @location(0) vec4<f32> {
    let t = textureSample(tex, samp, i.uv);
    let shades = patterned(i.world);
    if (t.a < 0.5) {
        discard;
    }
    return vec4<f32>(fog(i, shade(i, i.color.rgb * t.rgb * shades)), 1.0);
}

// The grass of the stadium has the color and the shine of the ground under it, which has no map for that.
const GROUND_ROUGH: vec2<f32> = vec2<f32>(161.0 / 255.0, 0.0);

@fragment
fn fs_blades(i: VOut) -> @location(0) vec4<f32> {
    let at = i.world + g.origin.xyz;
    let color = textureSample(tex, samp, at.xz / GROUND_TILE).rgb;
    let blade = textureSample(surface, samp, i.uv).a;
    let shades = patterned(i.world);
    if (blade < 0.5 || is_trodden(at)) {
        discard;
    }
    let light = light_off(i, i.color.rgb * color * shades, 1.0, GROUND_ROUGH);
    return vec4<f32>(fog(i, light + shades * lit_blades(i)), 1.0);
}

// The squares of ground that cars drove over, and how far from the car's bottom plants are flattened.
// See trodden.rs.
const TRODDEN_SQUARES: i32 = 2048;
const TRODDEN_SQUARE: f32 = 0.25;
const FLATTENED: vec2<f32> = vec2<f32>(-0.5, 1.0);

fn is_trodden(at: vec3<f32>) -> bool {
    let square = vec2<i32>(floor(at.xz / TRODDEN_SQUARE));
    // Both work for negative numbers, too.
    let place = square & vec2<i32>(TRODDEN_SQUARES - 1);
    let repeat = vec2<u32>((square >> vec2<u32>(11u)) & vec2<i32>(0xff));
    let trod = trodden[place.y * TRODDEN_SQUARES + place.x];
    let rise = at.y - (f32(trod >> 16u) / 16.0 - 2048.0);
    return (trod & 0xffffu) == ((repeat.x << 8u) | repeat.y) && rise > FLATTENED.x && rise < FLATTENED.y;
}

// The largest offset of a plant's corner, and how far plants are seen. See plants.rs and models.rs.
const FARTHEST_CORNER: f32 = 16.0;
const PLANTS_RANGE: f32 = 160.0;

@vertex
fn vs_plants(v: VIn, @builtin(instance_index) ii: u32) -> VOut {
    let inst = store[ids[ii]];
    let ground = (inst.m * vec4<f32>(v.pos, 1.0)).xyz;
    let foot = ground - g.origin.xyz;
    let up = normalize((inst.m * vec4<f32>(v.normal.xyz, 0.0)).xyz);
    let to_eye = g.eye.xyz - foot;
    let far = length(to_eye) / PLANTS_RANGE;
    // The first ones vanish at a third of the range, and the last ones at its end.
    let gone_at = 1.0 - v.normal.w * 0.7;
    let grown = select(1.0 - smoothstep(gone_at * 0.8, gone_at, far), 0.0, is_trodden(ground));
    let bytes = v.color * 255.0;
    let share = (bytes.xz * 256.0 + bytes.yw) / 65535.0;
    let corner = (share * 2.0 - 1.0) * FARTHEST_CORNER * grown;
    // Above, a plant would be turned to nowhere.
    let right = normalize(cross(up, to_eye) + vec3<f32>(1e-4, 0.0, 0.0));
    let w = foot + right * corner.x + up * corner.y;
    var o: VOut;
    o.clip = g.view_proj * vec4<f32>(w, 1.0);
    o.color = vec4<f32>(to_linear(inst.tint.rgb), 1.0);
    o.normal = vec4<f32>(up, 1.0);
    o.world = w;
    o.uv = v.uv;
    o.light = vec3<f32>(inst.light.xy + v.light * inst.light.zw, sign(inst.light.z));
    return o;
}

@fragment
fn fs_plants(i: VOut) -> @location(0) vec4<f32> {
    let texel = textureSample(tex, samp, i.uv);
    if (texel.a < 0.4) {
        discard;
    }
    return vec4<f32>(fog(i, shade(i, i.color.rgb * texel.rgb)), 1.0);
}

// Ground textures repeat over the world, not over each block.
const GROUND_TILE: f32 = 32.0;

struct GroundPoint {
    at: vec3<f32>,
    dx: vec3<f32>,
    dy: vec3<f32>,
    // How much is seen along x, y and z.
    sides: vec3<f32>,
};

// `size` is the share of the usual repeats.
fn ground_point(world: vec3<f32>, normal: vec3<f32>, size: f32) -> GroundPoint {
    var p: GroundPoint;
    let tile = GROUND_TILE / size;
    p.at = (world + g.origin.xyz) / tile;
    p.dx = dpdx(world) / tile;
    p.dy = dpdy(world) / tile;
    let n = abs(normalize(normal));
    let top = smoothstep(0.6, 0.8, n.y);
    let across = pow(n.xz, vec2<f32>(4.0));
    let side = (1.0 - top) * across / max(across.x + across.y, 1e-5);
    p.sides = vec3<f32>(side.x, top, side.y);
    return p;
}

// A wide picture colors the ground from above. The gray in its middle changes nothing.
const BROAD_TILE: f32 = 512.0;

fn broad_color(p: GroundPoint, layer: u32) -> vec3<f32> {
    let s = GROUND_TILE / BROAD_TILE;
    let texel = textureSampleGrad(ground, samp, p.at.xz * s, layer, p.dx.xz * s, p.dy.xz * s).rgb;
    // Between a product of light and one of screen colors, which is closest to a video of the game.
    return 3.0 * pow(texel, vec3<f32>(0.73));
}

// `broad` is one more than the wide layer, or 0.
fn ground_color(p: GroundPoint, side: u32, top: u32, broad: u32) -> vec3<f32> {
    var color = vec3<f32>(0.0);
    if (p.sides.x > 0.0) {
        let turn = vec2<f32>(1.0, -1.0);
        color += p.sides.x * textureSampleGrad(ground, samp, p.at.zy * turn, side, p.dx.zy * turn, p.dy.zy * turn).rgb;
    }
    if (p.sides.y > 0.0) {
        var seen = textureSampleGrad(ground, samp, p.at.xz, top, p.dx.xz, p.dy.xz).rgb;
        if (broad > 0u) {
            seen *= broad_color(p, broad - 1u);
        }
        color += p.sides.y * seen;
    }
    if (p.sides.z > 0.0) {
        let turn = vec2<f32>(1.0, -1.0);
        color += p.sides.z * textureSampleGrad(ground, samp, p.at.xy * turn, side, p.dx.xy * turn, p.dy.xy * turn).rgb;
    }
    return color;
}

struct TerrainOut {
    @builtin(position) @invariant clip: vec4<f32>,
    @location(0) weights: vec3<f32>,
    @location(1) normal: vec4<f32>,
    @location(2) world: vec3<f32>,
    @location(3) tint: vec3<f32>,
    // Three layer numbers of five bits, for the side and for the top. Then three bits each for the wide one.
    @location(4) @interpolate(flat) layers: vec2<u32>,
};

@vertex
fn vs_terrain(v: VIn, @builtin(instance_index) ii: u32) -> TerrainOut {
    let inst = store[ids[ii]];
    let w = (inst.m * vec4<f32>(v.pos, 1.0)).xyz - g.origin.xyz;
    var o: TerrainOut;
    o.clip = g.view_proj * vec4<f32>(w, 1.0);
    o.weights = v.color.rgb;
    o.normal = vec4<f32>((inst.m * vec4<f32>(v.normal.xyz, 0.0)).xyz, v.normal.w);
    o.world = w;
    o.tint = to_linear(inst.tint.rgb);
    o.layers = vec2<u32>(v.uv);
    return o;
}

@fragment
fn fs_terrain(t: TerrainOut) -> @location(0) vec4<f32> {
    let p = ground_point(t.world, t.normal.xyz, 1.0);
    var base = vec3<f32>(0.0);
    for (var k = 0u; k < 3u; k++) {
        if (t.weights[k] > 0.004) {
            let layer = (t.layers >> vec2<u32>(5u * k)) & vec2<u32>(31u);
            let broad = (t.layers.y >> (15u + 3u * k)) & 7u;
            base += t.weights[k] * ground_color(p, layer.x, layer.y, broad);
        }
    }
    var i: VOut;
    i.clip = t.clip;
    i.normal = t.normal;
    i.world = t.world;
    return vec4<f32>(fog(i, shade(i, base * t.tint)), 1.0);
}

@fragment
fn fs_projected(i: VOut) -> @location(0) vec4<f32> {
    // The third layer, where there is one, is the wide one.
    let broad = select(0u, 3u, textureNumLayers(ground) > 2u);
    let base = i.color.rgb * ground_color(ground_point(i.world, i.normal.xyz, i.color.a), 0u, 1u, broad);
    return vec4<f32>(fog(i, shade(i, base)), 1.0);
}

// The last layer lies over the ground where it is not transparent.
@fragment
fn fs_overlaid(i: VOut) -> @location(0) vec4<f32> {
    let over = textureSample(ground, samp, i.uv, textureNumLayers(ground) - 1u);
    let broad = select(0u, 3u, textureNumLayers(ground) > 3u);
    let below = ground_color(ground_point(i.world, i.normal.xyz, i.color.a), 0u, 1u, broad);
    let base = i.color.rgb * mix(below, over.rgb, over.a);
    return vec4<f32>(fog(i, shade(i, base)), 1.0);
}

// Glowing sheets vanish far away, and close by, where they would tint the whole picture.
fn light_fade(i: VOut) -> f32 {
    let d = length(i.world - g.eye.xyz);
    return (1.0 - clamp((d - g.fog.x) / (g.fog.y - g.fog.x), 0.0, 1.0)) * smoothstep(8.0, 25.0, d);
}

@fragment
fn fs_holo(i: VOut) -> @location(0) vec4<f32> {
    let t = textureSample(tex, samp, i.uv).rgb;
    let rim = smoothstep(0.45, 0.95, max(t.r, max(t.g, t.b)));
    var n: vec3<f32>;
    if (i.normal.w > 0.5) {
        n = normalize(i.normal.xyz);
    } else {
        n = normalize(cross(dpdx(i.world), dpdy(i.world)));
    }
    let v = normalize(g.eye.xyz - i.world);
    let fresnel = pow(1.0 - abs(dot(n, v)), 3.0);
    let y = i.world.y + g.origin.y;
    let scan = 0.78 + 0.22 * sin(y * 7.0 - g.fog.w * 1.6);
    let a = i.color.a * (0.07 + 0.55 * rim + 0.30 * fresnel) * scan * light_fade(i);
    return vec4<f32>(i.color.rgb, a);
}

@fragment
fn fs_glow(i: VOut) -> @location(0) vec4<f32> {
    let t = textureSample(tex, samp, i.uv).rgb;
    return vec4<f32>(i.color.rgb * t, i.color.a * light_fade(i));
}

// Smoke is thin enough for light to reach it from everywhere.
@fragment
fn fs_ghost(i: VOut) -> @location(0) vec4<f32> {
    return vec4<f32>(mesh_color(i).rgb, i.color.a);
}

// How much a polished floor mirrors of the room and of what stands on it, set by eye.
const FLOOR_ROOM: f32 = 0.17;
const FLOOR_MIRROR: f32 = 0.25;
// How much of the light around it scatters, next to all of the lamp's.
const FLOOR_AROUND: f32 = 0.2;
// How far apart the points are that make its mirror dull, in shares of the height of the view.
const FLOOR_BLUR: f32 = 0.004;

@fragment
fn fs_floor(i: VOut) -> @location(0) vec4<f32> {
    let size = vec2<f32>(textureDimensions(tex));
    let at = i.clip.xy / size;
    var seen = vec4<f32>(0.0);
    var weights = 0.0;
    for (var x = -2; x <= 2; x++) {
        for (var y = -2; y <= 2; y++) {
            let step = vec2<f32>(f32(x), f32(y));
            let weight = exp(-0.4 * dot(step, step));
            let place = vec2<f32>(at.x, 1.0 - at.y) + step * FLOOR_BLUR * vec2<f32>(size.y / size.x, 1.0);
            seen += weight * textureSampleLevel(tex, samp, place, 0.0);
            weights += weight;
        }
    }
    seen /= weights;
    let room = sky_at(reflect(normalize(i.world), vec3<f32>(0.0, 1.0, 0.0)), 5.0);
    let scattered = shade_kept(i, i.color.rgb, vec3<f32>(FLOOR_AROUND), vec3<f32>(1.0));
    // What stands on the floor hides the room behind it.
    let color = develop(scattered + (1.0 - seen.a) * FLOOR_ROOM * room);
    return vec4<f32>(color + FLOOR_MIRROR * seen.rgb, 1.0);
}

@fragment
fn fs_fog(i: VOut) -> @location(0) vec4<f32> {
    let t = textureSample(tex, samp, i.uv);
    var light = vec3<f32>(g.light.w * 0.8);
    if (has_mood()) {
        light = mood.bounce.rgb + mood.ambient.rgb * 0.7 + mood.light.rgb * 0.35;
    }
    return vec4<f32>(fog(i, t.rgb * (light + i.color.rgb)), i.color.a * t.a);
}

// The nearest to the eye that smoke comes, in metres.
const SMOKE_NEAREST: f32 = 0.06;

struct SmokeOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) world: vec3<f32>,
    @location(2) uv: vec2<f32>,
    // The way to the sun, along the card to the right, down it, and towards the eye.
    @location(3) @interpolate(flat) to_sun: vec3<f32>,
    // How deep the puff is, in metres.
    @location(4) @interpolate(flat) depth: f32,
};

// A puff is as deep as half its height, so its card stands that much nearer to the eye.
@vertex
fn vs_smoke(v: VIn, @builtin(instance_index) ii: u32) -> SmokeOut {
    let inst = store[ids[ii]];
    let world = (inst.m * vec4<f32>(v.pos, 1.0)).xyz - g.origin.xyz;
    let away = max((g.view_proj * vec4<f32>(world, 1.0)).w, SMOKE_NEAREST);
    var o: SmokeOut;
    o.depth = 0.5 * length(inst.m[1].xyz);
    let nearer = max(away - o.depth, min(SMOKE_NEAREST, away)) / away;
    o.world = mix(g.eye.xyz, world, nearer);
    o.clip = g.view_proj * vec4<f32>(o.world, 1.0);
    o.color = vec4<f32>(to_linear(v.color.rgb * inst.tint.rgb), v.color.a * inst.tint.a);
    o.uv = v.uv;
    let right = normalize(inst.m[0].xyz);
    let up = normalize(inst.m[1].xyz);
    o.to_sun = vec3<f32>(dot(mood.to_light.xyz, right), -dot(mood.to_light.xyz, up), dot(mood.to_light.xyz, cross(right, up)));
    return o;
}

// How much of the sun a puff scatters to the eye. Its second picture has it lit from the top, the right,
// the left and the bottom. Without one it scatters everything.
fn scattered_sun(i: SmokeOut) -> f32 {
    let lit = textureSample(surface, samp, i.uv);
    if (textureDimensions(surface).x < 4u) {
        return 1.0;
    }
    let across = select(lit.b, lit.g, i.to_sun.x > 0.0);
    let along = select(lit.r, lit.a, i.to_sun.y > 0.0);
    let mean = dot(lit, vec4<f32>(0.25));
    let through = pow(mean, 0.625);
    let thin = (1.0 - through) * (1.0 - through);
    let front = clamp(0.5 * thin * thin + 0.25, 0.0, 1.0);
    return dot(abs(i.to_sun), vec3<f32>(across, along, select(through, front, i.to_sun.z > 0.0)));
}

// How much of a puff is in front of what is behind it.
fn in_front(i: SmokeOut) -> f32 {
    if (textureDimensions(corners).x < 2u) {
        return 1.0;
    }
    let behind = textureLoad(corners, min(vec2<u32>(i.clip.xy), textureDimensions(corners) - 1u), 0).g;
    return clamp((behind - 1.0 / i.clip.w) / max(i.depth, 0.001), 0.0, 1.0);
}

@fragment
fn fs_smoke(i: SmokeOut) -> @location(0) vec4<f32> {
    let t = textureSample(tex, samp, i.uv);
    let scattered = scattered_sun(i);
    let alpha = i.color.a * t.a * in_front(i);
    if (!has_mood()) {
        return vec4<f32>(i.color.rgb * t.rgb * g.light.w * 0.8, alpha);
    }
    // Its own shade only dims the light around it.
    let sun = mood.light.rgb * scattered * sunlight(i.world, vec3<f32>(0.0));
    let light = sun + i.color.rgb * light_in_air(i.world, UP, 1.0);
    return vec4<f32>(develop(in_fog(i.world, t.rgb * light)), alpha);
}

@fragment
fn fs_flame(i: VOut) -> @location(0) vec4<f32> {
    let light = i.color.rgb * textureSample(tex, samp, i.uv).rgb * i.color.a;
    let brightness = clamp(max(light.r, max(light.g, light.b)), 0.0, 1.0);
    let white_hot = vec3<f32>(0.6 * smoothstep(0.5, 1.0, brightness));
    return vec4<f32>(light * 1.3 + white_hot, brightness * 0.8);
}

// One kind of a car's lamps, or the one for a gear, whose number is in the normal. See car_lights.rs.
@fragment
fn fs_lamps(i: VOut) -> @location(0) vec4<f32> {
    let texel = textureSample(tex, samp, i.uv);
    let gear = round((1.0 - i.normal.w) * 127.0);
    let is_on = round(texel.a * 7.96875) * 8.0 + gear == round(i.color.a);
    return vec4<f32>(texel.rgb * i.color.rgb * f32(is_on), 1.0);
}

struct LIn {
    @location(0) pos: vec3<f32>,
    @location(1) color: vec4<f32>,
};

struct LOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn vs_line(v: LIn) -> LOut {
    var o: LOut;
    o.clip = g.view_proj * vec4<f32>(v.pos - g.origin.xyz, 1.0);
    o.color = vec4<f32>(to_linear(v.color.rgb), v.color.a);
    return o;
}

@fragment
fn fs_line(i: LOut) -> @location(0) vec4<f32> {
    return i.color;
}
