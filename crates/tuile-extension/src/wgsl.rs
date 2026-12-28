// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The WGSL a pass is assembled with, the same text in every renderer: what
//! the engine hands every pass (`tuile_frame`, its helpers), and the
//! declarations made from the manifest, under the extension's own names.

use glam::DVec3;

use crate::{Clock, Light, Lit, Manifest, PassDecl, TextureSize, UniformLayout, View};

/// What the pass is handed for a line of sight that meets nothing, metres: a
/// thousand times the way to the Moon.
pub const FAR: f32 = 1.0e12;

/// `tuile_frame`, as the shader reads it: one eye's.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct FrameUniform {
    up: [f32; 3],
    eye_height_m: f32,
    north: [f32; 3],
    radius_meridian: f32,
    ray_corner: [f32; 3],
    radius_across: f32,
    ray_right: [f32; 3],
    shown_s: f32,
    ray_down: [f32; 3],
    quality: f32,
    to_sun: [f32; 3],
    frame: u32,
    to_moon: [f32; 3],
    eye: u32,
    sun: [f32; 3],
    width: f32,
    moon: [f32; 3],
    height: f32,
    sky: [f32; 3],
    unused: f32,
}

/// Which eye a pass is drawn for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drawn {
    /// The only one, or the left of two.
    First,
    Right,
}

impl FrameUniform {
    pub const BYTES: u32 = std::mem::size_of::<Self>() as u32;

    /// The uniform of `view`'s eye. `lit` is the light of a scene without a
    /// physical atmosphere; with one, the renderer's shader writes its own
    /// over it, and lifts the two directions as the air shows them.
    pub fn of(
        view: &View,
        drawn: Drawn,
        clock: &Clock,
        (light, lit): (Light, Lit),
        quality: f32,
    ) -> Self {
        let level = Level::at(view.eye);
        let [corner, right, down] = view.rays();
        let [width, height] = view.viewport.map(|side| side as f32);
        Self {
            up: small(level.up),
            eye_height_m: level.height as f32,
            north: small(level.north),
            radius_meridian: level.meridian as f32,
            ray_corner: small(corner),
            radius_across: level.across as f32,
            ray_right: small(right),
            shown_s: clock.shown_s as f32,
            ray_down: small(down),
            quality,
            to_sun: small(light.to_sun),
            frame: clock.frame,
            to_moon: small(light.to_moon),
            eye: u32::from(drawn == Drawn::Right),
            sun: lit.sun,
            width,
            moon: lit.moon,
            height,
            sky: lit.sky,
            unused: 0.0,
        }
    }
}

fn small(v: DVec3) -> [f32; 3] {
    v.as_vec3().to_array()
}

/// The ellipsoid under an eye (WGS 84): what `tuile_height` follows.
struct Level {
    up: DVec3,
    north: DVec3,
    height: f64,
    /// Its radii of curvature there, along the meridian and across it.
    meridian: f64,
    across: f64,
}

impl Level {
    fn at(eye: DVec3) -> Self {
        const A: f64 = 6_378_137.0;
        const E2: f64 = 6.694_379_990_14e-3;
        let p = eye.truncate().length();
        // The latitude by the fixed point it is of itself: from the ground
        // to a satellite, five turns are past a millimetre.
        let mut lat = eye.z.atan2(p * (1.0 - E2));
        let across_at = |lat: f64| A / (1.0 - E2 * lat.sin().powi(2)).sqrt();
        for _ in 0..5 {
            lat = (eye.z + E2 * across_at(lat) * lat.sin()).atan2(p);
        }
        let (sin, cos) = lat.sin_cos();
        let (lon_sin, lon_cos) = eye.y.atan2(eye.x).sin_cos();
        let across = across_at(lat);
        // Of the two ways to the height, the one that stays sound at the
        // poles and at the equator alike.
        let height = p * cos + eye.z * sin - A * A / across;
        Self {
            up: DVec3::new(cos * lon_cos, cos * lon_sin, sin),
            north: DVec3::new(-sin * lon_cos, -sin * lon_sin, cos),
            height,
            meridian: across.powi(3) * (1.0 - E2) / (A * A),
            across,
        }
    }
}

/// The uniform `tuile_frame_of_eye` ([`FrameUniform`]) at `group` and
/// `binding`, the variable `tuile_frame` the engine sets from it, the helpers
/// over that, and what makes a pass's result sound.
///
/// A variable, because the lights in it are worked out on the GPU: a renderer
/// sets it, then calls the pass.
pub fn prelude(group: u32, binding: u32) -> String {
    format!(
        "const TUILE_FAR: f32 = 1.0e12;\n\
         @group({group}) @binding({binding}) var<uniform> tuile_frame_of_eye: tuile_Frame;\n{}",
        include_str!("prelude.wgsl")
    )
}

/// One of the bindings a pass's own declarations take, in their order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bound {
    /// This many bytes, one buffer an eye.
    Uniform(u32),
    /// The texture of this index in `PassDecl::textures`.
    Texture(usize),
    /// And its sampler.
    Sampler(usize),
}

/// What `pass` binds beside `tuile_frame`, from `declarations`' first
/// binding on.
pub fn bound(pass: &PassDecl) -> Vec<Bound> {
    let bytes = UniformLayout::of(&pass.uniform).map_or(0, |layout| layout.bytes());
    let textures = (0..pass.textures.len()).flat_map(|i| [Bound::Texture(i), Bound::Sampler(i)]);
    (bytes > 0)
        .then_some(Bound::Uniform(bytes))
        .into_iter()
        .chain(textures)
        .collect()
}

/// The WGSL of `manifest`'s uniform (`{prefix}_uniform`), textures
/// (`{prefix}_{name}`) and samplers (`{prefix}_{name}_sampler`), at `group`
/// from `first` on.
pub fn declarations(manifest: &Manifest, group: u32, first: u32) -> String {
    let Some(pass) = &manifest.pass else {
        return String::new();
    };
    let prefix = &manifest.prefix;
    let mut out = match UniformLayout::of(&pass.uniform) {
        Ok(layout) if layout.bytes() > 0 => layout.wgsl(prefix),
        _ => String::new(),
    };
    for (binding, bound) in (first..).zip(bound(pass)) {
        let (var, name, kind) = match bound {
            Bound::Uniform(_) => (
                "var<uniform>",
                "uniform".to_owned(),
                format!("{prefix}_Uniform"),
            ),
            Bound::Texture(i) => {
                let kind = match pass.textures[i].size {
                    TextureSize::D2(_) => "texture_2d<f32>",
                    TextureSize::D3(_) => "texture_3d<f32>",
                };
                ("var", pass.textures[i].name.to_string(), kind.to_owned())
            }
            Bound::Sampler(i) => (
                "var",
                format!("{}_sampler", pass.textures[i].name),
                "sampler".to_owned(),
            ),
        };
        out += &format!("@group({group}) @binding({binding}) {var} {prefix}_{name}: {kind};\n");
    }
    out
}

/// A call of the pass, made sound: `coord`, `ray` and `distance` name what
/// it is handed.
pub fn call(pass: &PassDecl, coord: &str, ray: &str, distance: &str) -> String {
    let more = if pass.distance {
        format!(", {distance}")
    } else {
        String::new()
    };
    format!("tuile_sound({}({coord}, {ray}{more}))", pass.function)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `line` with every parenthesised group, innermost first, made one
    /// operand.
    fn flattened(line: &str) -> String {
        let mut line = line.to_string();
        while let Some(close) = line.find(')') {
            let Some(open) = line[..close].rfind('(') else {
                break;
            };
            line.replace_range(open..=close, "x");
        }
        line
    }

    /// WGSL has no precedence between a bitwise operator and any other
    /// binary one: `a * b ^ c` is refused by a browser's compiler, and naga
    /// says nothing of it (the profile check passes it). One such line in
    /// the prelude makes every pass's module invalid on the web, and with it
    /// the whole frame.
    #[test]
    fn the_prelude_never_mixes_a_bitwise_operator_unparenthesised() {
        for (n, line) in include_str!("prelude.wgsl").lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            let flat = flattened(code).replace("&&", " ").replace("||", " ");
            let bitwise = flat.contains('^') || flat.contains('&') || flat.contains('|');
            let other = [" * ", " + ", " - ", " / ", " % ", "<<", ">>"]
                .iter()
                .any(|op| flat.contains(op));
            assert!(
                !(bitwise && other),
                "prelude.wgsl line {}: a bitwise operator mixed without parentheses: {line}",
                n + 1
            );
        }
    }

    /// `Level` against the ellipsoid it is cut from: a point stated by its
    /// latitude and height is found at that height, from the sea bed to a
    /// satellite and from pole to equator.
    #[test]
    fn an_eyes_level_is_the_ellipsoids() {
        const A: f64 = 6_378_137.0;
        const E2: f64 = 6.694_379_990_14e-3;
        for lat in [-90.0f64, -45.0, 0.0, 0.001, 30.0, 89.99] {
            for height in [-5_000.0, 0.0, 8_800.0, 4.0e5, 3.6e7] {
                let (sin, cos) = lat.to_radians().sin_cos();
                let n = A / (1.0 - E2 * sin * sin).sqrt();
                let eye = DVec3::new(0.0, (n + height) * cos, (n * (1.0 - E2) + height) * sin);
                let level = Level::at(eye);
                assert!(
                    (level.height - height).abs() < 1e-3,
                    "{lat} {height}: {}",
                    level.height
                );
                assert!((level.up - DVec3::new(0.0, cos, sin)).length() < 1e-9);
                assert!(level.north.dot(level.up).abs() < 1e-12);
            }
        }
        // On the axis itself, where the latitude's cosine is no divisor.
        let pole = Level::at(DVec3::Z * (A * (1.0 - E2).sqrt() + 100.0));
        assert!((pole.height - 100.0).abs() < 1e-3, "{}", pole.height);
    }

    /// The shader's arithmetic for `tuile_height`, in its own precision.
    fn height(f: &FrameUniform, p: [f32; 3]) -> f32 {
        let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let over = dot(p, f.up);
        let along = dot(p, f.north);
        let across2 = (dot(p, p) - over * over - along * along).max(0.0);
        let raised = f.eye_height_m + over;
        raised
            + 0.5
                * (along * along / (f.radius_meridian + raised)
                    + across2 / (f.radius_across + raised))
    }

    /// The height of a place from its offset from the eye, in f32, is the
    /// ellipsoid's within metres three hundred kilometres away, whichever
    /// way.
    #[test]
    fn a_height_far_away_follows_the_earths_curve() {
        let place = |lat: f64, lon: f64, height: f64| {
            let (sin, cos) = lat.sin_cos();
            let n = 6_378_137.0 / (1.0 - 6.694_379_990_14e-3 * sin * sin).sqrt();
            let out = (n + height) * cos;
            DVec3::new(
                out * lon.cos(),
                out * lon.sin(),
                (n * (1.0 - 6.694_379_990_14e-3) + height) * sin,
            )
        };
        for lat in [0.0f64, 45.0, 80.0] {
            let lat = lat.to_radians();
            let eye = place(lat, 0.1, 4_000.0);
            let view = View {
                eye,
                axes: glam::DMat3::IDENTITY,
                sides: [-1.0, 1.0, -1.0, 1.0],
                viewport: [8, 8],
            };
            let clock = Clock::default();
            let frame = FrameUniform::of(&view, Drawn::First, &clock, Default::default(), 1.0);
            let far = 300_000.0 / 6_378_137.0;
            for (north, east) in [(1.0, 0.0), (0.0, 1.0), (-0.7, 0.7), (0.0, 0.001)] {
                let at = place(lat + north * far, 0.1 + east * far / lat.cos(), 1_600.0);
                let got = height(&frame, (at - eye).as_vec3().to_array());
                assert!((got - 1_600.0).abs() < 8.0, "{lat} {north} {east}: {got}");
            }
        }
    }
}
