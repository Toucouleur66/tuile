// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A host's passes over the picture (`tuile_extension`), called in `present`
//! once a pixel at the output's size: after the supersamples are averaged,
//! before the lens's glare, the exposure and the grade — so a medium lit as
//! the ground is lit is exposed with it — and under the host's overlays.
//! Each result is composed by the engine, `scene × (1 − a) + rgb`, in the
//! order of the registry.
//!
//! The distance a pass may read is the visibility raster's depth at the
//! pixel's middle sample (reverse-Z, infinite far: `near / depth` along the
//! view axis), [`tuile_extension::wgsl::FAR`] where no tile was drawn.

use glam::DVec3;
use tuile_extension::gpu::{PassFrame, Passes, Waiting};
use tuile_extension::wgsl::Drawn;
use tuile_extension::{Clock, Light, Lit, Refusal, Registry, View};
use tuile_film::{Eye, FrameCamera};

use crate::{FilmGpu, FilmGpuError, Shot};

/// The group `present` reads the passes at: 0 and 1 are its own, 2 the
/// instrument's (`linear`).
pub(crate) const GROUP: u32 = 3;

/// The film's own bindings in the passes' group: the visibility raster's
/// depth, and what turns it into a distance.
pub(crate) fn own_entries() -> Vec<wgpu::BindGroupLayoutEntry> {
    vec![
        wgpu::BindGroupLayoutEntry {
            binding: 1,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Depth,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        },
        wgpu::BindGroupLayoutEntry {
            binding: 2,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        },
    ]
}

/// `tuile_picture_passes(coord, scene)`, what `present` calls: the scene as
/// every pass leaves it. Without a pass, the scene itself.
pub(crate) fn wgsl(passes: &Passes) -> String {
    if passes.is_empty() {
        return "fn tuile_picture_passes(coord: vec2u, scene: vec3f) -> vec3f { return scene; }\n"
            .to_owned();
    }
    let mut composed = String::new();
    for i in 0..passes.len() {
        let call = passes.call(i, "coord", "tuile_ray(coord)", "tuile_distance");
        composed += &format!(
            "    {{\n        let tuile_drawn = {call};\n        tuile_scene = tuile_scene * (1.0 - tuile_drawn.a) + tuile_drawn.rgb;\n    }}\n"
        );
    }
    format!(
        "{}
@group({GROUP}) @binding(1) var tuile_film_depth: texture_depth_2d;
// x: the near plane, metres; yzw: the view's axis, unit, along the Earth's.
@group({GROUP}) @binding(2) var<uniform> tuile_film_eye: vec4f;

fn tuile_picture_passes(coord: vec2u, scene: vec3f) -> vec3f {{
    tuile_frame = tuile_frame_of_eye;
    let k = frame.size.z;
    let tuile_sample = coord * k + vec2u(k / 2u);
    var tuile_distance = TUILE_FAR;
    if (textureLoad(vis, tuile_sample, 0).x != 0u) {{
        let depth = textureLoad(tuile_film_depth, tuile_sample, 0);
        let along = dot(tuile_ray(coord), tuile_film_eye.yzw);
        if (depth > 0.0 && along > 0.0) {{
            tuile_distance = min(tuile_film_eye.x / (depth * along), TUILE_FAR);
        }}
    }}
    var tuile_scene = scene;
{composed}    return tuile_scene;
}}
",
        passes.wgsl()
    )
}

/// The eye `camera` draws from, at the picture's size: its sides as
/// tangents, read from its projection.
pub(crate) fn view_of(camera: &FrameCamera, viewport: [u32; 2]) -> View {
    let p = camera.projection.as_dmat4();
    let rows = camera.view.as_dmat4().transpose();
    let axis = |v: glam::DVec4| v.truncate().normalize_or_zero();
    let (sx, ox) = (p.x_axis.x, p.z_axis.x);
    let (sy, oy) = (p.y_axis.y, p.z_axis.y);
    View {
        eye: camera.eye,
        axes: glam::DMat3::from_cols(axis(rows.x_axis), axis(rows.y_axis), axis(rows.z_axis)),
        sides: [
            (ox - 1.0) / sx,
            (ox + 1.0) / sx,
            (oy - 1.0) / sy,
            (oy + 1.0) / sy,
        ],
        viewport,
    }
}

impl FilmGpu {
    /// A host's passes over the picture, the uses of `registry` in its
    /// order, each held to the shader profile; `present` is built again
    /// with them. An empty registry takes them away. What a use cannot be
    /// given — a pass outside the profile, an instance refused, shapes,
    /// which a film does not draw from an extension yet — is refused,
    /// naming the extension.
    pub fn set_picture_passes(&mut self, registry: &Registry) -> Result<(), Refusal> {
        let passes = Passes::of(
            &self.device,
            &self.queue,
            registry,
            GROUP,
            wgpu::ShaderStages::COMPUTE,
            own_entries(),
        )?;
        self.picture_passes_bg = passes.bind_group(
            &self.device,
            &[
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&self.targets.depth),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.picture_passes_eye.as_entire_binding(),
                },
            ],
        );
        self.pipelines.present = self.present_pipeline(&passes);
        self.picture_passes = passes;
        Ok(())
    }

    /// The scene's clock for the frames drawn from now on: what the
    /// passes are told of time. A film sets it before each frame.
    pub fn set_clock(&mut self, clock: Clock) {
        self.clock = clock;
    }

    /// Before `present`: each pass asked for the frame — once, by the
    /// frame's camera, the first eye of two asking for both — and what this
    /// eye reads written. A frame a pass is not ready for is not drawn: a
    /// film is exact.
    pub(crate) fn picture_passes_for(&mut self, shot: &Shot) -> Result<(), FilmGpuError> {
        if self.picture_passes.is_empty() {
            return Ok(());
        }
        let viewport = [self.settings.width, self.settings.height];
        let camera = view_of(&shot.frame, viewport);
        let drawn = view_of(&shot.camera, viewport);
        let light = Light {
            to_sun: self.lit.to_sun.as_dvec3().normalize_or_zero(),
            to_moon: self
                .light
                .illumination
                .moon
                .map_or(DVec3::ZERO, |m| m.to_moon_ecef.normalize_or_zero()),
        };
        let lit = Lit {
            sun: self.lit.sun.to_array(),
            moon: self
                .light
                .illumination
                .moon
                .map_or([0.0; 3], |m| m.moon_rgb),
            sky: self.lit.world.to_array(),
        };
        let frame = PassFrame {
            clock: self.clock,
            camera: &camera,
            eyes: None,
            light,
            lit,
            quality: 1.0,
            rows: None,
        };
        if shot.eye != Some(Eye::Right) {
            let waiting = self.picture_passes.frame(&frame).map_err(pass_refused)?;
            if let Some(Waiting { id, why }) = waiting.into_iter().next() {
                let refused = tuile_extension::Readiness::Waiting(why)
                    .in_a_film(&id, self.clock.frame)
                    .expect_err("waiting");
                return Err(pass_refused(refused));
            }
        }
        let side = match shot.eye {
            Some(Eye::Right) => Drawn::Right,
            _ => Drawn::First,
        };
        self.picture_passes
            .write_eye(&self.queue, &drawn, side, &frame);
        let axis = -shot.camera.view.row(2).truncate().normalize_or_zero();
        self.queue.write_buffer(
            &self.picture_passes_eye,
            0,
            bytemuck::cast_slice(&[shot.camera.near, axis.x, axis.y, axis.z]),
        );
        Ok(())
    }
}

fn pass_refused(why: Refusal) -> FilmGpuError {
    FilmGpuError::Pass(why.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An eye's view reads its projection's sides: the rays through the
    /// picture's corners are those the projection sends there, an eye of a
    /// pair (its window shifted) as well as the frame's.
    #[test]
    fn a_views_rays_meet_the_corners_its_projection_draws() {
        let view = tuile_film::BakedView {
            position: [6_378_137.0 + 1000.0, 0.0, 0.0],
            direction: [-1.0, 0.2, 0.1],
            up: [0.0, 0.0, 1.0],
            viewport_px: [64.0, 48.0],
            fovy_rad: 0.8,
        };
        let frame = FrameCamera::of(&view, 64.0 / 48.0);
        let pair = tuile_film::EyePair {
            baseline_m: 0.065,
            convergence_m: 50.0,
            window: 0.9,
            shift_ndc: 0.03,
        };
        for camera in [
            frame,
            frame.eye(&pair, Eye::Left),
            frame.eye(&pair, Eye::Right),
        ] {
            let seen = view_of(&camera, [64, 48]);
            let clip = camera.view_projection().as_dmat4();
            for (x, y, ndc) in [
                (-0.5, -0.5, [-1.0, 1.0]),
                (63.5, -0.5, [1.0, 1.0]),
                (-0.5, 47.5, [-1.0, -1.0]),
                (63.5, 47.5, [1.0, -1.0]),
            ] {
                let ray = seen.ray(x, y);
                let at = clip * ray.extend(0.0);
                let found = [at.x / at.w, at.y / at.w];
                for c in 0..2 {
                    assert!((found[c] - ndc[c]).abs() < 1e-4, "{found:?} for {ndc:?}");
                }
            }
        }
    }
}
