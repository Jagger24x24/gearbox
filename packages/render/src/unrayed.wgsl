// What scene.wgsl asks for where no rays are traced. rays.wgsl has the same functions.

// The brightest that the picture gets.
const FILM_LIMIT: f32 = 1.0;
// How rough surfaces are, next to the game's.
const POLISH: f32 = 1.0;
// Ice keeps the game's color.
const ICE_TINT: vec3<f32> = vec3<f32>(1.0);

// How much of the light around a surface arrives.
fn open_share(i: VOut) -> f32 {
    return in_corner(i);
}

// The light that comes back from what is next to a surface.
fn bounced(i: VOut) -> vec3<f32> {
    return vec3<f32>(0.0);
}

// How much of the sun reaches a surface in the picture.
fn seen_sunlight(i: VOut, n: vec3<f32>) -> f32 {
    return sunlight(i.world, n);
}

// What a surface mirrors along `ray`, in front of the `sky` there.
fn mirrored_scene(world: vec3<f32>, n: vec3<f32>, ray: vec3<f32>, roughness: f32, sky: vec3<f32>) -> vec3<f32> {
    return sky;
}

// The same for water, which finds what is in the picture without rays. The last part is how much is hit.
fn mirrored_in_water(world: vec3<f32>, n: vec3<f32>, ray: vec3<f32>) -> vec4<f32> {
    let hit = mirrored_picture(world, ray);
    return vec4<f32>(undevelop(hit.rgb), hit.a);
}
