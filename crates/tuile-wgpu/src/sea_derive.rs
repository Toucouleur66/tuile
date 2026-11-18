// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A tile's sea texture, derived on the GPU from its water mask and the
//! imagery it wears: `tuile_sea`'s two compute passes (`derive.wgsl`), the
//! pipelines made once per context and run again for a tile each time it
//! is dressed anew.
//!
//! Compute rather than a render pass on purpose: Apple's Metal driver leaks
//! in proportion to the render passes created (see `prepare::upload_texture`),
//! and a coast refining under the camera derives hundreds of tiles.

use std::sync::Arc;

use wgpu::util::DeviceExt;

use tuile_sea::{
    SeaDeriveParams, SeaNeighbour, DERIVE_BAKED_BINDING, DERIVE_IMAGERY_BINDING_0,
    DERIVE_MASK_BINDING, DERIVE_NEIGHBOUR_BINDING_0, DERIVE_OUT_BINDING, DERIVE_PARAMS_BINDING,
    DERIVE_SAMPLER_BINDING, DERIVE_TABLE_BINDING,
};

use crate::context::{GpuContext, GpuImagery};
use crate::prepare::ImageryPass;

/// The format of a tile's sea texture — the derived one's, the land texel's
/// and, on a device that cannot derive, the mask's: plain bytes, the colour
/// display-encoded (the shader decodes it), the alpha the depth ladder. Not
/// sRGB, which a storage texture cannot be.
pub(crate) const SEA_TEXTURE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

const WORKGROUP: u32 = 8;

/// The derivation's pipelines.
pub(crate) struct SeaDerive {
    bgl: wgpu::BindGroupLayout,
    bake: wgpu::ComputePipeline,
    derive: wgpu::ComputePipeline,
    slots: u32,
}

impl SeaDerive {
    /// For a device with compute and storage textures; `None` without
    /// (WebGL2), where a tile binds its mask alone and the sea keeps the
    /// mask's own shoreline.
    pub(crate) fn new(device: &wgpu::Device, slots: u32) -> Option<Self> {
        let limits = device.limits();
        if limits.max_compute_workgroup_size_x < WORKGROUP
            || limits.max_compute_workgroups_per_dimension == 0
            || limits.max_storage_textures_per_shader_stage == 0
        {
            return None;
        }
        let uniform = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let mut entries = vec![
            uniform(DERIVE_PARAMS_BINDING),
            wgpu::BindGroupLayoutEntry {
                binding: DERIVE_SAMPLER_BINDING,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            uniform(DERIVE_TABLE_BINDING),
            texture(DERIVE_MASK_BINDING),
            wgpu::BindGroupLayoutEntry {
                binding: DERIVE_OUT_BINDING,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::StorageTexture {
                    access: wgpu::StorageTextureAccess::WriteOnly,
                    format: SEA_TEXTURE_FORMAT,
                    view_dimension: wgpu::TextureViewDimension::D2,
                },
                count: None,
            },
            texture(DERIVE_BAKED_BINDING),
        ];
        entries.extend((0..4).map(|side| texture(DERIVE_NEIGHBOUR_BINDING_0 + side)));
        entries.extend((0..slots).map(|slot| texture(DERIVE_IMAGERY_BINDING_0 + slot)));
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tuile sea derive"),
            entries: &entries,
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tuile sea derive"),
            source: wgpu::ShaderSource::Wgsl(tuile_sea::derive_wgsl(0, slots).into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("tuile sea derive"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let pipeline = |entry| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&layout),
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        Some(Self {
            bgl,
            bake: pipeline("sea_bake"),
            derive: pipeline("sea_derive"),
            slots,
        })
    }

    /// Derives the sea texture of a tile `tile_metres` across, `side`
    /// texels a side, from its `mask` (`mask_side` texels a side), the
    /// imagery `passes` bind and the `neighbours`' masks lent past its
    /// west, east, north and south edges, and returns it with its view.
    /// Submitted before this returns: what binds it next draws the result.
    pub(crate) fn run(
        &self,
        gpu: &GpuContext,
        mask: &wgpu::TextureView,
        mask_side: u32,
        passes: &[ImageryPass],
        neighbours: [Option<(&wgpu::TextureView, SeaNeighbour)>; 4],
        side: u32,
        tile_metres: f32,
    ) -> (wgpu::Texture, wgpu::TextureView) {
        let texture = |label, usage| {
            gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: side,
                    height: side,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: SEA_TEXTURE_FORMAT,
                usage,
                view_formats: &[],
            })
        };
        let baked = texture(
            "tuile sea baked",
            wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        let out = texture(
            "tuile sea derived",
            wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
        );
        let baked_view = baked.create_view(&wgpu::TextureViewDescriptor::default());
        let out_view = out.create_view(&wgpu::TextureViewDescriptor::default());
        // With nothing to bind, one table of empty coverage: the bake then
        // writes the mask alone.
        let empty_table;
        let batches: Vec<(&wgpu::Buffer, &[Arc<GpuImagery>])> = if passes.is_empty() {
            empty_table = gpu
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("tuile sea derive, no imagery"),
                    contents: bytemuck::cast_slice(&tuile_core::raster::placement_table(
                        std::iter::empty(),
                        self.slots,
                    )),
                    usage: wgpu::BufferUsages::UNIFORM,
                });
            vec![(&empty_table, &[][..])]
        } else {
            passes.iter().map(|p| (&p.table, &p.textures[..])).collect()
        };
        let lent = neighbours.map(|n| n.map(|(_, where_)| where_));
        let params = |first: bool| {
            gpu.device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("tuile sea derive"),
                    contents: bytemuck::bytes_of(
                        &SeaDeriveParams::of(side, tile_metres, mask_side, first)
                            .with_neighbours(lent),
                    ),
                    usage: wgpu::BufferUsages::UNIFORM,
                })
        };
        let bind =
            |params: &wgpu::Buffer,
             table: &wgpu::Buffer,
             textures: &[Arc<GpuImagery>],
             out: &wgpu::TextureView,
             baked: &wgpu::TextureView| {
                let mut entries = vec![
                    wgpu::BindGroupEntry {
                        binding: DERIVE_PARAMS_BINDING,
                        resource: params.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: DERIVE_SAMPLER_BINDING,
                        resource: wgpu::BindingResource::Sampler(&gpu.sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: DERIVE_TABLE_BINDING,
                        resource: table.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: DERIVE_MASK_BINDING,
                        resource: wgpu::BindingResource::TextureView(mask),
                    },
                    wgpu::BindGroupEntry {
                        binding: DERIVE_OUT_BINDING,
                        resource: wgpu::BindingResource::TextureView(out),
                    },
                    wgpu::BindGroupEntry {
                        binding: DERIVE_BAKED_BINDING,
                        resource: wgpu::BindingResource::TextureView(baked),
                    },
                ];
                // A side with no neighbour binds the tile's own mask, unread:
                // the parameters say it was not lent.
                entries.extend(neighbours.iter().enumerate().map(|(side, n)| {
                    wgpu::BindGroupEntry {
                        binding: DERIVE_NEIGHBOUR_BINDING_0 + side as u32,
                        resource: wgpu::BindingResource::TextureView(
                            n.map(|(view, _)| view).unwrap_or(mask),
                        ),
                    }
                }));
                entries.extend((0..self.slots).map(|slot| {
                    wgpu::BindGroupEntry {
                        binding: DERIVE_IMAGERY_BINDING_0 + slot,
                        resource: wgpu::BindingResource::TextureView(
                            textures
                                .get(slot as usize)
                                .map(|t| &t.view)
                                .unwrap_or(&gpu.white_view),
                        ),
                    }
                }));
                gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("tuile sea derive"),
                    layout: &self.bgl,
                    entries: &entries,
                })
            };
        let groups = side.div_ceil(WORKGROUP);
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("tuile sea derive"),
            });
        // Kept until the encoder is finished: a bind group is used by name.
        let mut held = Vec::with_capacity(batches.len() + 1);
        for (index, (table, textures)) in batches.iter().enumerate() {
            let p = params(index == 0);
            let bg = bind(&p, table, textures, &baked_view, &gpu.white_view);
            {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("tuile sea bake"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&self.bake);
                pass.set_bind_group(0, &bg, &[]);
                pass.dispatch_workgroups(groups, groups, 1);
            }
            held.push((p, bg));
        }
        {
            let p = params(false);
            let bg = bind(&p, batches[0].0, &[], &out_view, &baked_view);
            {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("tuile sea derive"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&self.derive);
                pass.set_bind_group(0, &bg, &[]);
                pass.dispatch_workgroups(groups, groups, 1);
            }
            held.push((p, bg));
        }
        gpu.queue.submit([encoder.finish()]);
        drop(held);
        (out, out_view)
    }
}
