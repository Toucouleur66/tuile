// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A host's passes over the picture (`tuile_extension`), in the viewer: each
//! a full-screen draw inside the frame's pass, its result composed by the
//! blend, `scene × (1 − a) + rgb` (premultiplied), in the order of the
//! registry. A host draws them after the scene — the ground with its air,
//! the sea, the sky, the tilesets, the overlays tested against the ground —
//! and before what is over the air: they veil the world, never a readout.
//!
//! A pass that reads the distance is refused here, naming it: the viewer's
//! scene distance target is not built yet (`docs/explorations/extensions.md`
//! section 4.6), and a pass is never left out in silence. The film runs it.

use tuile_extension::gpu::{PassFrame, Passes, Waiting};
use tuile_extension::wgsl::Drawn;
use tuile_extension::{Refusal, Registry};

use crate::context::{GpuContext, DEPTH_FORMAT, SAMPLES};

/// The passes, their group and a pipeline each.
pub struct PicturePasses {
    passes: Passes,
    bind: Option<wgpu::BindGroup>,
    pipelines: Vec<wgpu::RenderPipeline>,
}

impl PicturePasses {
    /// None: what the viewer draws until a host gives it some.
    pub fn none() -> Self {
        Self {
            passes: Passes::none(0, wgpu::ShaderStages::FRAGMENT),
            bind: None,
            pipelines: Vec::new(),
        }
    }

    /// The uses of `registry`, drawn into the frame's multisampled target of
    /// `target_format` (its depth [`DEPTH_FORMAT`], [`SAMPLES`] samples),
    /// each held to the shader profile. What cannot be drawn is refused,
    /// naming the extension.
    pub fn new(
        gpu: &GpuContext,
        target_format: wgpu::TextureFormat,
        registry: &Registry,
    ) -> Result<Self, Refusal> {
        let passes = Passes::of(
            &gpu.device,
            &gpu.queue,
            registry,
            0,
            wgpu::ShaderStages::FRAGMENT,
            Vec::new(),
        )?;
        if let Some(i) = (0..passes.len()).find(|i| passes.reads_distance(*i)) {
            return Err(Refusal(format!(
                "extension `{}`: its pass reads the distance, and the viewer has no scene distance to give it yet",
                passes.id(i)
            )));
        }
        let Some(group) = passes.layout() else {
            return Ok(Self::none());
        };
        let module = gpu
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("tuile picture passes"),
                source: wgpu::ShaderSource::Wgsl(wgsl(&passes).into()),
            });
        let layout = gpu
            .device
            .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("tuile picture passes"),
                bind_group_layouts: &[Some(group)],
                immediate_size: 0,
            });
        let pipelines = (0..passes.len())
            .map(|i| {
                let entry = format!("tuile_picture_{i}");
                gpu.device
                    .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                        label: Some(passes.id(i)),
                        layout: Some(&layout),
                        vertex: wgpu::VertexState {
                            module: &module,
                            entry_point: Some("tuile_picture_vs"),
                            compilation_options: Default::default(),
                            buffers: &[],
                        },
                        primitive: wgpu::PrimitiveState::default(),
                        // In the frame's pass, whose attachment it shares:
                        // tested against nothing, writing nothing.
                        depth_stencil: Some(wgpu::DepthStencilState {
                            format: DEPTH_FORMAT,
                            depth_write_enabled: Some(false),
                            depth_compare: Some(wgpu::CompareFunction::Always),
                            stencil: Default::default(),
                            bias: Default::default(),
                        }),
                        multisample: wgpu::MultisampleState {
                            count: SAMPLES,
                            ..Default::default()
                        },
                        fragment: Some(wgpu::FragmentState {
                            module: &module,
                            entry_point: Some(&entry),
                            compilation_options: Default::default(),
                            targets: &[Some(wgpu::ColorTargetState {
                                format: target_format,
                                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                                write_mask: wgpu::ColorWrites::ALL,
                            })],
                        }),
                        multiview_mask: None,
                        cache: None,
                    })
            })
            .collect();
        Ok(Self {
            bind: passes.bind_group(&gpu.device, &[]),
            passes,
            pipelines,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.passes.is_empty()
    }

    /// Asks each pass for the frame, once, and writes what the frame's eye
    /// reads. A pass not ready keeps what it last drew, or is not drawn
    /// while it never was; the uses waiting are returned, for the viewer to
    /// say so.
    pub fn frame(
        &mut self,
        gpu: &GpuContext,
        frame: &PassFrame<'_>,
    ) -> Result<Vec<Waiting>, Refusal> {
        let waiting = self.passes.frame(frame)?;
        self.passes
            .write_eye(&gpu.queue, frame.camera, Drawn::First, frame);
        Ok(waiting)
    }

    /// Draws every pass that has been ready, in order, inside the frame's
    /// pass.
    pub fn render(&self, pass: &mut wgpu::RenderPass<'_>) {
        let Some(bind) = &self.bind else {
            return;
        };
        for (i, pipeline) in self.pipelines.iter().enumerate() {
            if !self.passes.drawn(i) {
                continue;
            }
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, bind, &[]);
            pass.draw(0..3, 0..1);
        }
    }
}

/// The passes' module: their WGSL, a full-screen triangle, and a fragment
/// entry each, `tuile_picture_{i}`.
fn wgsl(passes: &Passes) -> String {
    let mut out = passes.wgsl();
    out += "
@vertex
fn tuile_picture_vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let at = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4f(at * 2.0 - 1.0, 0.0, 1.0);
}
";
    for i in 0..passes.len() {
        let call = passes.call(i, "coord", "tuile_ray(coord)", "TUILE_FAR");
        out += &format!(
            "
@fragment
fn tuile_picture_{i}(@builtin(position) at: vec4f) -> @location(0) vec4f {{
    tuile_frame = tuile_frame_of_eye;
    let coord = vec2u(at.xy);
    return {call};
}}
"
        );
    }
    out
}
