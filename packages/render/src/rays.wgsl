// Light that is traced through the scene: soft shadows of the sun, the light and the shade that things
// give each other, and what shiny surfaces mirror. See rays.rs.

// See `Thing` in rays.rs.
struct Thing {
    // Where its vertices and its indices begin.
    vertices: u32,
    indices: u32,
    // Its picture among the small ones.
    picture: u32,
    kind: u32,
    tint: vec4<f32>,
    // The corner and the size of its patch in the lightmap.
    light: vec4<f32>,
};

// See `Uniform` in rays.rs.
struct Rays {
    // The place at depth 1 of the picture's top left corner, and the ways along its width and height.
    corner: vec4<f32>,
    across: vec4<f32>,
    down: vec4<f32>,
    // The number of the picture, and its size.
    number: vec4<f32>,
};

@group(1) @binding(0) var fixed_scene: acceleration_structure;
@group(1) @binding(1) var moving_scene: acceleration_structure;
@group(1) @binding(2) var<storage, read> fixed_things: array<Thing>;
@group(1) @binding(3) var<storage, read> moving_things: array<Thing>;
@group(1) @binding(4) var<storage, read> all_vertices: array<u32>;
@group(1) @binding(5) var<storage, read> all_indices: array<u32>;
@group(1) @binding(6) var small_pictures: texture_2d_array<f32>;
// The light from next to a surface, and the share of the other light that arrives.
@group(1) @binding(7) var traced_light: texture_2d<f32>;
// The share of the sun, and the depth.
@group(1) @binding(8) var traced_sun: texture_2d<f32>;
@group(1) @binding(9) var<uniform> rays: Rays;
@group(1) @binding(10) var ray_depth: texture_2d<f32>;
@group(1) @binding(11) var samp_small: sampler;

// See `Kind` in rays.rs.
const PLAIN: u32 = 0u;
const TERRAIN: u32 = 1u;
const GROUND: u32 = 2u;
const SCREEN: u32 = 3u;
const CUSTOM: u32 = 4u;
const SHINY: u32 = 5u;

// One pixel in this many is traced, both ways.
const TRACED_EVERY: i32 = 2;
// The film goes on above white, so that bright places can glow.
const FILM_LIMIT: f32 = 4.0;
// How rough surfaces are, next to the game's, so that more of the mirrors shows.
const POLISH: f32 = 0.6;
// Ice is bluer than in the game, as mirrors make it look like a road.
const ICE_TINT: vec3<f32> = vec3<f32>(0.38, 0.68, 1.0);
// How far things give each other light and shade, in metres.
const NEARBY: f32 = 10.0;
// How far off the middle of the sun a ray can go. Larger than the real sun, which has almost sharp shadows.
const SUN_SIZE: f32 = 0.009;
const FARTHEST: f32 = 20000.0;
// Rougher surfaces than the last one only mirror the sky.
const CLEAR_MIRROR: f32 = 0.25;
const BLURRED_MIRROR: f32 = 0.5;
const VERTEX_WORDS: u32 = 8u;

struct Hit {
    far: f32,
    corners: vec3<u32>,
    shares: vec3<f32>,
    // The normal of the triangle, and that of the smooth surface that it stands for.
    face: vec3<f32>,
    normal: vec3<f32>,
    uv: vec2<f32>,
    color: vec4<f32>,
    light: vec2<f32>,
    thing: Thing,
};

fn vertex_part(vertex: u32, part: u32) -> u32 {
    return all_vertices[vertex * VERTEX_WORDS + part];
}

fn uv_at(vertex: u32) -> vec2<f32> {
    return vec2<f32>(bitcast<f32>(vertex_part(vertex, 5u)), bitcast<f32>(vertex_part(vertex, 6u)));
}

fn position_at(vertex: u32) -> vec3<f32> {
    return vec3<f32>(bitcast<f32>(vertex_part(vertex, 0u)), bitcast<f32>(vertex_part(vertex, 1u)), bitcast<f32>(vertex_part(vertex, 2u)));
}

fn corners_of(thing: Thing, triangle: u32) -> vec3<u32> {
    let first = thing.indices + triangle * 3u;
    return vec3<u32>(all_indices[first], all_indices[first + 1u], all_indices[first + 2u]) + thing.vertices;
}

// Whether a picture with holes is solid where a ray meets it.
fn is_solid(thing: Thing, triangle: u32, at: vec2<f32>) -> bool {
    let c = corners_of(thing, triangle);
    let uv = uv_at(c.x) * (1.0 - at.x - at.y) + uv_at(c.y) * at.x + uv_at(c.z) * at.y;
    return textureSampleLevel(small_pictures, samp_small, uv, thing.picture, 0.0).a > 0.5;
}

fn blocked_by_fixed(start: vec3<f32>, ray: vec3<f32>, far: f32) -> bool {
    var query: ray_query;
    rayQueryInitialize(&query, fixed_scene, RayDesc(RAY_FLAG_TERMINATE_ON_FIRST_HIT, 0xffu, 0.0, far, start, ray));
    while (rayQueryProceed(&query)) {
        let met = rayQueryGetCandidateIntersection(&query);
        if (is_solid(fixed_things[met.instance_custom_data], met.primitive_index, met.barycentrics)) {
            rayQueryConfirmIntersection(&query);
        }
    }
    return rayQueryGetCommittedIntersection(&query).kind != RAY_QUERY_INTERSECTION_NONE;
}

fn blocked_by_moving(start: vec3<f32>, ray: vec3<f32>, far: f32) -> bool {
    var query: ray_query;
    rayQueryInitialize(&query, moving_scene, RayDesc(RAY_FLAG_TERMINATE_ON_FIRST_HIT, 0xffu, 0.0, far, start, ray));
    while (rayQueryProceed(&query)) {
        let met = rayQueryGetCandidateIntersection(&query);
        if (is_solid(moving_things[met.instance_custom_data], met.primitive_index, met.barycentrics)) {
            rayQueryConfirmIntersection(&query);
        }
    }
    return rayQueryGetCommittedIntersection(&query).kind != RAY_QUERY_INTERSECTION_NONE;
}

// Whether anything is between `start`, which is from the map's corner, and a distance along `ray`.
fn is_blocked(start: vec3<f32>, ray: vec3<f32>, far: f32) -> bool {
    return blocked_by_moving(start, ray, far) || blocked_by_fixed(start, ray, far);
}

fn describe(thing: Thing, met: RayIntersection) -> Hit {
    var hit: Hit;
    hit.far = met.t;
    hit.thing = thing;
    let c = corners_of(thing, met.primitive_index);
    let shares = vec3<f32>(1.0 - met.barycentrics.x - met.barycentrics.y, met.barycentrics);
    hit.corners = c;
    hit.shares = shares;
    hit.uv = uv_at(c.x) * shares.x + uv_at(c.y) * shares.y + uv_at(c.z) * shares.z;
    hit.color = unpack4x8unorm(vertex_part(c.x, 4u)) * shares.x + unpack4x8unorm(vertex_part(c.y, 4u)) * shares.y
        + unpack4x8unorm(vertex_part(c.z, 4u)) * shares.z;
    hit.light = unpack2x16unorm(vertex_part(c.x, 7u)) * shares.x + unpack2x16unorm(vertex_part(c.y, 7u)) * shares.y
        + unpack2x16unorm(vertex_part(c.z, 7u)) * shares.z;
    let n = unpack4x8snorm(vertex_part(c.x, 3u)).xyz * shares.x + unpack4x8snorm(vertex_part(c.y, 3u)).xyz * shares.y
        + unpack4x8snorm(vertex_part(c.z, 3u)).xyz * shares.z;
    let a = position_at(c.x);
    let face = cross(position_at(c.y) - a, position_at(c.z) - a);
    hit.face = normalize(met.object_to_world * vec4<f32>(face, 0.0));
    hit.normal = select(hit.face, normalize(met.object_to_world * vec4<f32>(n, 0.0)), dot(n, n) > 0.01);
    return hit;
}

// The first thing along a ray. Nothing is hit where `far` stays below 0.
fn first_hit(flags: u32, start: vec3<f32>, ray: vec3<f32>, far: f32) -> Hit {
    var hit: Hit;
    hit.far = -1.0;
    var reach = far;
    var query: ray_query;
    rayQueryInitialize(&query, moving_scene, RayDesc(flags, 0xffu, 0.0, far, start, ray));
    while (rayQueryProceed(&query)) {
        let met = rayQueryGetCandidateIntersection(&query);
        if (is_solid(moving_things[met.instance_custom_data], met.primitive_index, met.barycentrics)) {
            rayQueryConfirmIntersection(&query);
        }
    }
    let moving = rayQueryGetCommittedIntersection(&query);
    if (moving.kind != RAY_QUERY_INTERSECTION_NONE) {
        reach = moving.t;
    }
    var fixed_query: ray_query;
    rayQueryInitialize(&fixed_query, fixed_scene, RayDesc(flags, 0xffu, 0.0, reach, start, ray));
    while (rayQueryProceed(&fixed_query)) {
        let met = rayQueryGetCandidateIntersection(&fixed_query);
        if (is_solid(fixed_things[met.instance_custom_data], met.primitive_index, met.barycentrics)) {
            rayQueryConfirmIntersection(&fixed_query);
        }
    }
    let still = rayQueryGetCommittedIntersection(&fixed_query);
    if (still.kind != RAY_QUERY_INTERSECTION_NONE) {
        return describe(fixed_things[still.instance_custom_data], still);
    }
    if (moving.kind != RAY_QUERY_INTERSECTION_NONE) {
        return describe(moving_things[moving.instance_custom_data], moving);
    }
    return hit;
}

// The color of what a ray hit, and how much it shines on its own.
fn hit_texel(hit: Hit, at: vec3<f32>, level: f32) -> vec4<f32> {
    var uv = hit.uv;
    var picture = hit.thing.picture;
    if (hit.thing.kind == TERRAIN || hit.thing.kind == GROUND) {
        let n = abs(hit.normal);
        uv = select(select(at.xy, at.zy, n.x > n.z), at.xz, n.y > 0.6) / GROUND_TILE;
        if (hit.thing.kind == TERRAIN) {
            // The first of the layers, as in `fs_terrain`.
            let layers = vec2<u32>(uv_at(hit.corners.x));
            picture += select(layers.x, layers.y, n.y > 0.6) & 31u;
        } else {
            picture += select(0u, 1u, n.y > 0.6);
        }
    }
    return textureSampleLevel(small_pictures, samp_small, uv, picture, level);
}

// The light that comes back along a ray from what it hit.
fn light_of(hit: Hit, start: vec3<f32>, ray: vec3<f32>, level: f32, with_lamps: bool) -> vec3<f32> {
    let at = start + ray * hit.far;
    let world = at - g.origin.xyz;
    let n = select(hit.normal, -hit.normal, dot(hit.normal, ray) > 0.0);
    let texel = hit_texel(hit, at, level);
    var base = to_linear(hit.color.rgb * hit.thing.tint.rgb) * texel.rgb;
    if (hit.thing.kind == TERRAIN) {
        base = to_linear(hit.thing.tint.rgb) * texel.rgb;
    }
    if (hit.thing.kind == CUSTOM) {
        base = to_linear(hit.thing.tint.rgb) * max(texel.r, max(texel.g, texel.b));
    }
    let marks_ice = hit.thing.kind == PLAIN || hit.thing.kind == SHINY;
    if ((marks_ice && hit.thing.tint.a >= ICE) || (hit.thing.kind == CUSTOM && hit.thing.tint.a < 0.0)) {
        base *= ICE_TINT;
    }
    var around: vec3<f32>;
    if (hit.thing.light.z > 0.0) {
        let place = hit.thing.light.xy + hit.light * hit.thing.light.zw;
        around = baked_light(place, 0, mood.lightmap.x) + baked_light(place, 1, mood.lightmap.y);
    } else {
        around = light_around(world, n);
        if (with_lamps) {
            around += lamplight(world, n);
        } else {
            around += passed_on_from_lamps(world, n);
        }
    }
    let facing = max(dot(n, mood.to_light.xyz), 0.0);
    var sun = 0.0;
    if (facing > 0.0) {
        sun = facing * sunlight(world, n);
    }
    var light = base * (around + mood.light.rgb * sun) * under_clouds(world);
    if (hit.thing.kind == SCREEN) {
        light = mix(light, hit.thing.tint.a * texel.rgb / max(exposure, 0.01), texel.a);
    }
    if (hit.thing.kind == SHINY) {
        let share = mirrored_share(0.2, max(dot(n, -ray), 0.0));
        let back = reflect(ray, n);
        light = light * (1.0 - share) + share * mirrored_sky(normalize(vec3<f32>(back.x, abs(back.y), back.z)), 2.0);
    }
    return light;
}

// What a surface mirrors along `ray`, in front of the `sky` there.
fn mirrored_scene(world: vec3<f32>, n: vec3<f32>, ray: vec3<f32>, roughness: f32, sky: vec3<f32>) -> vec3<f32> {
    let share = 1.0 - smoothstep(CLEAR_MIRROR, BLURRED_MIRROR, roughness);
    if (share <= 0.0) {
        return sky;
    }
    let start = world + g.origin.xyz + n * ray_offset(world);
    // Without leaves, whose holes take a third of the time of a whole picture.
    let hit = first_hit(RAY_FLAG_CULL_NO_OPAQUE, start, ray, FARTHEST);
    if (hit.far < 0.0) {
        return sky;
    }
    // A rough mirror shows far things less clearly.
    let level = clamp(log2(1.0 + hit.far * (0.02 + roughness * 0.6)), 0.0, 6.0);
    let light = in_fog(start + ray * hit.far - g.origin.xyz, light_of(hit, start, ray, level, true));
    return mix(sky, light, share);
}

fn mirrored_in_water(world: vec3<f32>, n: vec3<f32>, ray: vec3<f32>) -> vec4<f32> {
    let start = world + g.origin.xyz + n * ray_offset(world);
    let hit = first_hit(RAY_FLAG_NONE, start, ray, FARTHEST);
    if (hit.far < 0.0) {
        return vec4<f32>(0.0);
    }
    let level = clamp(log2(1.0 + hit.far * 0.05), 0.0, 6.0);
    return vec4<f32>(in_fog(start + ray * hit.far - g.origin.xyz, light_of(hit, start, ray, level, true)), 1.0);
}

// How far off a surface its rays begin, so that they don't meet it again.
fn ray_offset(world: vec3<f32>) -> f32 {
    return 0.012 + 0.0012 * length(world);
}

// The traced light of the nearest traced pixels that show the same surface.
// The share of the sun is below 0 where none does.
struct Traced {
    light: vec4<f32>,
    sun: f32,
};

fn traced_at(i: VOut) -> Traced {
    let depth = 1.0 / i.clip.w;
    let most_off = 0.05 + 0.03 * depth;
    let at = (i.clip.xy - 0.5) / f32(TRACED_EVERY);
    let corner = floor(at);
    let part = at - corner;
    let last = vec2<i32>(textureDimensions(traced_sun)) - 1;
    var light = vec4<f32>(0.0);
    var sun = 0.0;
    var weights = 0.0;
    for (var k = 0; k < 4; k++) {
        let step = vec2<f32>(f32(k & 1), f32(k >> 1));
        let there = clamp(vec2<i32>(corner + step), vec2<i32>(0), last);
        let near = textureLoad(traced_sun, there, 0);
        let share = mix(1.0 - part, part, step) + 0.01;
        let weight = share.x * share.y * max(1.0 - abs(near.g - depth) / most_off, 0.0);
        light += weight * textureLoad(traced_light, there, 0);
        sun += weight * near.r;
        weights += weight;
    }
    if (weights < 0.00001) {
        return Traced(vec4<f32>(0.0, 0.0, 0.0, 1.0), -1.0);
    }
    return Traced(light / weights, sun / weights);
}

fn open_share(i: VOut) -> f32 {
    return traced_at(i).light.a;
}

fn bounced(i: VOut) -> vec3<f32> {
    return traced_at(i).light.rgb;
}

fn seen_sunlight(i: VOut, n: vec3<f32>) -> f32 {
    let sun = traced_at(i).sun;
    if (sun < 0.0) {
        return sunlight(i.world, n);
    }
    return sun;
}

// Even noise that a blur removes best (Jimenez), in four that have nothing to do with each other. Over
// the pictures they go evenly through all values together (Roberts).
fn noise(pixel: vec2<f32>) -> vec4<f32> {
    let ways = mat4x2<f32>(pixel, pixel.yx + 47.0, vec2<f32>(-pixel.x, pixel.y) + 13.0, vec2<f32>(-pixel.y, pixel.x) + 71.0);
    let still = fract(52.9829189 * fract(vec2<f32>(0.06711056, 0.00583715) * ways));
    return fract(still + rays.number.x * vec4<f32>(0.85667488, 0.73389186, 0.62870672, 0.53859726));
}

struct Seen {
    // From the eye.
    at: vec3<f32>,
    n: vec3<f32>,
    // The side of the triangle.
    face: vec3<f32>,
};

// The surface in a pixel. The depth alone is not exact, as ground is drawn a little behind itself for roads
// to win over it.
fn seen_surface(pixel: vec2<i32>, depth: f32) -> Seen {
    let share = (vec2<f32>(pixel) + 0.5) / vec2<f32>(textureDimensions(ray_depth));
    let to_depth = rays.corner.xyz + rays.across.xyz * share.x + rays.down.xyz * share.y;
    let far = length(to_depth);
    let ray = to_depth / far;
    let hit = first_hit(RAY_FLAG_NONE, g.origin.xyz, ray, depth * far * 1.1 + 1.0);
    if (hit.far < 0.0 || abs(hit.far - depth * far) > 0.1 + 0.1 * depth * far) {
        return Seen(to_depth * depth, -ray, -ray);
    }
    let face = select(hit.face, -hit.face, dot(hit.face, ray) > 0.0);
    return Seen(ray * hit.far, select(hit.normal, -hit.normal, dot(hit.normal, face) < 0.0), face);
}

// Two directions beside `n` (Duff and others).
fn beside(n: vec3<f32>) -> mat2x3<f32> {
    let side = select(-1.0, 1.0, n.z >= 0.0);
    let a = -1.0 / (side + n.z);
    let b = n.x * n.y * a;
    return mat2x3<f32>(vec3<f32>(1.0 + side * n.x * n.x * a, side * b, -side * n.x), vec3<f32>(b, side + n.y * n.y * a, -n.y));
}

struct TraceOut {
    @location(0) light: vec4<f32>,
    // The sun, the depth, and the normal in one number.
    @location(1) sun: vec4<f32>,
};

// A direction as a number that a texture keeps exactly.
fn packed_direction(n: vec3<f32>) -> f32 {
    var flat = n.xz / (abs(n.x) + abs(n.y) + abs(n.z));
    if (n.y < 0.0) {
        flat = (1.0 - abs(flat.yx)) * select(vec2<f32>(-1.0), vec2<f32>(1.0), flat >= vec2<f32>(0.0));
    }
    let steps = floor((flat * 0.5 + 0.5) * 1023.0 + 0.5);
    return steps.x * 1024.0 + steps.y;
}

@vertex
fn vs_trace(@builtin(vertex_index) id: u32) -> @builtin(position) vec4<f32> {
    let at = vec2<f32>(f32(id & 1u), f32(id >> 1u));
    return vec4<f32>(at * 4.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_trace(@builtin(position) at: vec4<f32>) -> TraceOut {
    let pixel = vec2<i32>(at.xy) * TRACED_EVERY;
    let depth = textureLoad(ray_depth, pixel, 0).r;
    var o: TraceOut;
    o.light = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    o.sun = vec4<f32>(1.0, depth, 0.0, 0.0);
    if (depth > 5000.0) {
        return o;
    }
    let seen = seen_surface(pixel, depth);
    let n = seen.n;
    o.sun.b = packed_direction(n);
    let start = seen.at + g.origin.xyz + seen.face * ray_offset(seen.at);

    let chance = noise(at.xy);
    let to_sun = mood.to_light.xyz;
    if (dot(n, to_sun) < -0.1) {
        o.sun.r = 0.0;
    } else {
        let turn = chance.x * 2.0 * PI;
        let off = SUN_SIZE * sqrt(chance.y);
        let ray = normalize(to_sun + beside(to_sun) * (vec2<f32>(cos(turn), sin(turn)) * off));
        o.sun.r = select(1.0, 0.0, is_blocked(start, ray, FARTHEST));
    }

    // More of the light comes from straight above a surface.
    let turn = chance.z * 2.0 * PI;
    let height = chance.w;
    let ray = normalize(beside(n) * (vec2<f32>(cos(turn), sin(turn)) * sqrt(height)) + n * sqrt(max(1.0 - height, 0.001)));
    let hit = first_hit(RAY_FLAG_NONE, start, ray, NEARBY);
    if (hit.far >= 0.0) {
        let near = 1.0 - hit.far / NEARBY;
        let share = near * near;
        // Single bright rays would leave spots.
        let light = min(light_of(hit, start, ray, 3.0, false), vec3<f32>(3.0 / max(exposure, 0.01)));
        o.light = vec4<f32>(light * share, 1.0 - share);
    }
    return o;
}
