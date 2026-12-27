// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! How a host's shapes are drawn by the ground's own shader: those that
//! stand in the scene ([`tuile_overlay::OverlayDepth::Scene`]), the flat
//! ones that take its shadows ([`tuile_overlay::OverlayShadow`]), and the
//! depth of those that shade the ground, in the sun's maps.
//!
//! The ground's module and its groups, but for two: the shapes' own view
//! stands where the ground has its tile, and there is no material.

use crate::context::GpuContext;
use crate::host::TargetLayout;

/// The pipelines of a [`crate::TileRenderer`] that draw a host's shapes.
pub(crate) struct ShapePipelines {
    /// Lit by the scene: opaque, then translucent.
    lit: [wgpu::RenderPipeline; 2],
    /// Of a flat colour, shaded by the sun's maps: tested against the
    /// ground, then not, each opaque then translucent.
    shaded: [[wgpu::RenderPipeline; 2]; 2],
    /// Into a map of the sun.
    pub(crate) sun: wgpu::RenderPipeline,
}

/// What the shapes' pipelines are made of, the ground's.
pub(crate) struct ShapeStage<'a> {
    pub(crate) shader: &'a wgpu::ShaderModule,
    pub(crate) air: &'a wgpu::BindGroupLayout,
    pub(crate) target: TargetLayout,
    pub(crate) depth_format: wgpu::TextureFormat,
}

impl ShapePipelines {
    pub(crate) fn new(gpu: &GpuContext, stage: &ShapeStage<'_>) -> Self {
        let view = crate::world_overlay::shape_layout(gpu);
        let layout = gpu
            .device
            .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("tuile shapes"),
                bind_group_layouts: &[Some(&gpu.view_bgl), Some(&view), None, Some(stage.air)],
                immediate_size: 0,
            });
        let nearer = stage.target.direction.nearer();
        Self {
            lit: [false, true]
                .map(|clear| in_frame(gpu, stage, &layout, "fs_shape", nearer, clear)),
            shaded: [nearer, wgpu::CompareFunction::Always].map(|compare| {
                [false, true]
                    .map(|clear| in_frame(gpu, stage, &layout, "fs_shape_shaded", compare, clear))
            }),
            sun: into_sun_map(gpu, stage.shader, &view),
        }
    }

    pub(crate) fn lit(&self, translucent: bool) -> &wgpu::RenderPipeline {
        &self.lit[usize::from(translucent)]
    }

    pub(crate) fn shaded(&self, always: bool, translucent: bool) -> &wgpu::RenderPipeline {
        &self.shaded[usize::from(always)][usize::from(translucent)]
    }
}

/// A pipeline of the frame's own pass, through the fragment stage `entry`.
fn in_frame(
    gpu: &GpuContext,
    stage: &ShapeStage<'_>,
    layout: &wgpu::PipelineLayout,
    entry: &str,
    compare: wgpu::CompareFunction,
    translucent: bool,
) -> wgpu::RenderPipeline {
    let blend = if translucent {
        wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING
    } else {
        wgpu::BlendState::REPLACE
    };
    gpu.device
        .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("tuile shapes"),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module: stage.shader,
                entry_point: Some("vs_shape"),
                compilation_options: Default::default(),
                buffers: &[Some(crate::world_overlay::shape_vertices())],
            },
            primitive: either_winding(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: stage.depth_format,
                depth_write_enabled: Some(!translucent),
                depth_compare: Some(compare),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: stage.target.samples,
                ..Default::default()
            },
            fragment: Some(wgpu::FragmentState {
                module: stage.shader,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: stage.target.colour,
                    blend: Some(blend),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        })
}

/// The shapes' depth down the sun's rays, as the ground's is drawn.
fn into_sun_map(
    gpu: &GpuContext,
    shader: &wgpu::ShaderModule,
    view: &wgpu::BindGroupLayout,
) -> wgpu::RenderPipeline {
    let layout = gpu
        .device
        .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("tuile sun shapes"),
            bind_group_layouts: &[Some(&gpu.sun_bgl), Some(view)],
            immediate_size: 0,
        });
    gpu.device
        .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("tuile sun shapes"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("vs_shape_sun"),
                compilation_options: Default::default(),
                buffers: &[Some(crate::world_overlay::shape_vertices())],
            },
            primitive: either_winding(),
            depth_stencil: Some(crate::renderer::sun_map_depth()),
            multisample: Default::default(),
            fragment: None,
            multiview_mask: None,
            cache: None,
        })
}

/// A host's triangles are not consistently wound.
fn either_winding() -> wgpu::PrimitiveState {
    wgpu::PrimitiveState {
        cull_mode: None,
        ..Default::default()
    }
}
