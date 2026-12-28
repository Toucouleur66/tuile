// What the engine hands every pass, of the eye that draws: set by the engine
// before a pass is called, and only read by it.
var<private> tuile_frame: tuile_Frame;

struct tuile_Frame {
    // The ellipsoid's vertical at the eye, unit, and the eye's height over it.
    up: vec3f,
    eye_height_m: f32,
    // Its north there, and its radii of curvature along the meridian and
    // across it.
    north: vec3f,
    radius_meridian: f32,
    ray_corner: vec3f,
    radius_across: f32,
    ray_right: vec3f,
    // Seconds of picture since the first one, for small phases only.
    shown_s: f32,
    ray_down: vec3f,
    quality: f32,
    // Unit, as the air shows them.
    to_sun: vec3f,
    frame: u32,
    to_moon: vec3f,
    // 0 for the only eye or the left one, 1 for the right.
    eye: u32,
    // The illuminance each gives, in the frame's scene units.
    sun: vec3f,
    width: f32,
    moon: vec3f,
    height: f32,
    sky: vec3f,
    unused: f32,
}

// The unit line of sight of the middle of a pixel.
fn tuile_ray(coord: vec2u) -> vec3f {
    let at = vec2f(coord) + 0.5;
    return normalize(tuile_frame.ray_corner + tuile_frame.ray_right * at.x + tuile_frame.ray_down * at.y);
}

// How high over the ellipsoid a point is, metres, from its offset from the
// eye: no large number is met on the way.
fn tuile_height(p: vec3f) -> f32 {
    let over = dot(p, tuile_frame.up);
    let along = dot(p, tuile_frame.north);
    let across2 = max(dot(p, p) - over * over - along * along, 0.0);
    let raised = tuile_frame.eye_height_m + over;
    return raised + 0.5 * (along * along / (tuile_frame.radius_meridian + raised)
        + across2 / (tuile_frame.radius_across + raised));
}

// Evenly spread over 0..1, of the pixel, the frame and a salt.
fn tuile_hash(coord: vec2u, salt: u32) -> f32 {
    var h = (coord.x * 1597334677u) ^ (coord.y * 3812015801u) ^ (tuile_frame.frame * 2912667907u) ^ (salt * 2798796415u);
    h = (h ^ (h >> 16u)) * 2246822519u;
    h = (h ^ (h >> 13u)) * 3266489917u;
    h = h ^ (h >> 16u);
    return f32(h >> 8u) / 16777216.0;
}

fn tuile_is_number(x: f32) -> bool {
    return (bitcast<u32>(x) & 0x7f800000u) != 0x7f800000u;
}

// A pass's result, or nothing where it is no number.
fn tuile_sound(v: vec4f) -> vec4f {
    let sound = tuile_is_number(v.r) && tuile_is_number(v.g) && tuile_is_number(v.b) && tuile_is_number(v.a);
    if (!sound) { return vec4f(0.0); }
    return vec4f(max(v.rgb, vec3f(0.0)), clamp(v.a, 0.0, 1.0));
}
